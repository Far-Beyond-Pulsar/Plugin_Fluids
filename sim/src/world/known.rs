//! The ground the world was told of: a square's columns are asked for once.
//!
//! Asking is what costs. Behind a [`Terrain`] may be caves, edits and the
//! meshes of a level, and a square is read again and again: water that comes
//! to it makes a tile, that rests, and the next wave makes another. So what
//! was read is kept until [`World::terrain_changed`] or [`World::dug`] says
//! that it is another, and then only the columns there are asked for again:
//! an edit costs what it changed, however much water stands around it.
//!
//! What nothing read for a while goes. It is not in the accounts, and to ask
//! again gives the same.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use super::{Hull, HullColumn, World};
use crate::area::Area;
use crate::fluid::FluidId;
use crate::grid::{Cell, Grid, Land};
use crate::kernel::N;
use crate::terrain::{CellRect, Columns, Terrain};
use crate::tile::{Tile, TileKey};

/// A square and the ring around it, in columns.
const WIDE: usize = N + 2;
/// The most squares in one of the two halves of [`Known`], some 15 kB each.
const MOST: usize = 512;
/// How far around a solid the ground is read before it gets there, in columns.
const NEAR: i32 = N as i32 / 4;

/// Columns of a square and its ring, from the first to the last of each axis.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Part {
    first: [usize; 2],
    last: [usize; 2],
}

impl Part {
    fn all() -> Self {
        Self {
            first: [0; 2],
            last: [WIDE - 1; 2],
        }
    }

    fn holding(index: usize) -> Self {
        let place = [index % WIDE, index / WIDE];
        Self {
            first: place,
            last: place,
        }
    }

    fn with(self, other: Self) -> Self {
        Self {
            first: [0, 1].map(|axis| self.first[axis].min(other.first[axis])),
            last: [0, 1].map(|axis| self.last[axis].max(other.last[axis])),
        }
    }

    /// The columns of `key` that it is.
    fn of(self, key: TileKey) -> CellRect {
        let all = key.ringed();
        CellRect {
            land: all.land,
            min: [0, 1].map(|axis| all.min[axis] + self.first[axis] as i32),
            size: [0, 1].map(|axis| (self.last[axis] - self.first[axis] + 1) as u32),
        }
    }

    /// Which of its columns one of the square's is.
    fn index(self, index: usize) -> Option<usize> {
        let place = [index % WIDE, index / WIDE];
        let is_in = (0..2).all(|axis| (self.first[axis]..=self.last[axis]).contains(&place[axis]));
        let wide = self.last[0] - self.first[0] + 1;
        is_in.then(|| (place[1] - self.first[1]) * wide + place[0] - self.first[0])
    }
}

struct Square {
    columns: Arc<Columns>,
    /// Those that changed since they were read.
    stale: Option<Part>,
}

/// The squares read lately. When `now` is full it becomes `before`, and what
/// was in that and not read since goes.
#[derive(Default)]
struct Squares {
    now: HashMap<TileKey, Square>,
    before: HashMap<TileKey, Square>,
    /// Times the ground changed.
    changes: u64,
    /// Those whose ground was not there when it was asked for since then.
    missing: HashSet<TileKey>,
    /// Somebody reads the ground ahead of the steps.
    is_ahead: bool,
}

/// What of the ground was read.
#[derive(Default)]
pub(super) struct Known(Mutex<Squares>);

impl Known {
    fn squares(&self) -> MutexGuard<'_, Squares> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The columns of a square and the ring around it. None while the ground
    /// there is not known.
    fn columns(&self, key: TileKey, grid: &Grid, terrain: &dyn Terrain) -> Option<Arc<Columns>> {
        let (old, part, changes) = {
            let mut squares = self.squares();
            let Squares {
                now, before, changes, ..
            } = &mut *squares;
            if let Some(square) = before.remove(&key) {
                now.insert(key, square);
            }
            let square = now.get(&key);
            match square {
                Some(Square { columns, stale: None }) => return Some(columns.clone()),
                Some(Square {
                    columns,
                    stale: Some(part),
                }) => (Some(columns.clone()), *part, *changes),
                None => (None, Part::all(), *changes),
            }
        };
        // Others may read meanwhile.
        let mut read = Columns::default();
        if !terrain.columns(part.of(key), grid.cell, &mut read) {
            let mut squares = self.squares();
            squares.now.remove(&key);
            squares.missing.insert(key);
            return None;
        }
        let columns = Arc::new(match old {
            None => read,
            Some(old) => {
                let mut columns = Columns::default();
                for index in 0..WIDE * WIDE {
                    let spans = part
                        .index(index)
                        .map_or_else(|| old.column(index), |new| read.column(new));
                    columns.push(spans.iter().copied());
                }
                columns
            }
        });
        let mut squares = self.squares();
        squares.missing.remove(&key);
        // What was read while the ground changed may be of before.
        if squares.changes == changes {
            if squares.now.len() >= MOST {
                squares.before = std::mem::take(&mut squares.now);
            }
            let square = Square {
                columns: columns.clone(),
                stale: None,
            };
            squares.now.insert(key, square);
        }
        Some(columns)
    }

    /// The columns of a square as they were read, if they did not change since.
    fn at_hand(&self, key: TileKey) -> Option<Arc<Columns>> {
        let squares = self.squares();
        let square = squares.now.get(&key).or_else(|| squares.before.get(&key))?;
        square.stale.is_none().then(|| square.columns.clone())
    }

    /// Whether a step may ask for the ground of a square that can wait: it is
    /// at hand, or was not there when it was last asked for, which costs
    /// nothing. While somebody reads ahead of the steps, others are left to
    /// them; else a step may read one if it is among the first `reads`.
    pub(super) fn may_ask(&self, key: TileKey, reads: &mut usize) -> bool {
        if self.has(key) {
            return true;
        }
        let squares = self.squares();
        if squares.missing.contains(&key) {
            return true;
        }
        let may = *reads == usize::MAX || !squares.is_ahead && *reads > 0;
        if may && *reads < usize::MAX {
            *reads -= 1;
        }
        may
    }

    fn has(&self, key: TileKey) -> bool {
        self.at_hand(key).is_some()
    }

    /// The ground of an area is another now.
    pub fn changed(&self, area: &Area, grid: &Grid) {
        let holds = grid.holds(area);
        let meets = grid.may_meet(area, 1);
        let mut keep = |key: &TileKey, square: &mut Square| {
            if !meets(*key) {
                return true;
            }
            let cells = key.ringed().cells().enumerate();
            // At a cube's corner the ring has one that is no column: nothing
            // runs there.
            let within = cells.filter(|(_, cell)| grid.column(*cell).is_some_and(&holds));
            let part = within.map(|(index, _)| Part::holding(index)).reduce(Part::with);
            square.stale = [square.stale, part].into_iter().flatten().reduce(Part::with);
            // To put together what is nearly all new saves nothing.
            square
                .stale
                .is_none_or(|part| part.of(*key).cells().count() * 2 < WIDE * WIDE)
        };
        let mut squares = self.squares();
        squares.changes += 1;
        squares.missing.clear();
        squares.now.retain(&mut keep);
        squares.before.retain(&mut keep);
    }

    pub fn retain(&self, keep: impl Fn(Land) -> bool) {
        let mut squares = self.squares();
        squares.changes += 1;
        squares.missing.clear();
        squares.now.retain(|key, _| keep(key.land));
        squares.before.retain(|key, _| keep(key.land));
    }
}

/// Squares whose ground the next step will ask for ([`World::ahead`]).
pub struct Ahead {
    squares: Vec<TileKey>,
    /// Those that can wait, the first first.
    later: Vec<TileKey>,
    grid: Grid,
    known: Arc<Known>,
}

impl Ahead {
    /// Reads their ground, for the world they are of to find it: what the next
    /// step needs, and then as much of what the search for caves waits for as
    /// `there_is_time`.
    pub fn read(&self, terrain: &dyn Terrain, mut there_is_time: impl FnMut() -> bool) {
        self.known.squares().is_ahead = true;
        let later = self.later.iter().take_while(|_| there_is_time());
        for key in self.squares.iter().chain(later) {
            self.known.columns(*key, &self.grid, terrain);
        }
    }
}

impl World {
    /// The ground of a square and of the ring around it, row by row. None
    /// while it is not known.
    pub(super) fn ground(&self, key: TileKey, terrain: &dyn Terrain) -> Option<Arc<Columns>> {
        self.known.columns(key, &self.grid, terrain)
    }

    /// [`Self::ground`], if it was read lately.
    pub(super) fn ground_at_hand(&self, key: TileKey) -> Option<Arc<Columns>> {
        self.known.at_hand(key)
    }

    /// A tile over the ground of a square, with nothing in it. None while the
    /// ground is not known.
    pub(super) fn tile_over(&self, key: TileKey, fluid: FluidId, terrain: &dyn Terrain) -> Option<Tile> {
        let columns = self.grid.has(key).then(|| self.ground(key, terrain))??;
        Some(Tile::over(&self.grid, key, &columns, fluid))
    }

    /// The squares whose ground the next step will ask for and that nobody
    /// read yet, if there are any: those beside fluid that moves, those
    /// `hulls` are over or near, and where a cave under a sea goes on. To read
    /// a square may take longer than a step, and it can be done while others
    /// have the world.
    pub fn ahead(&self, hulls: &[Hull]) -> Option<Ahead> {
        let mut squares: BTreeSet<TileKey> = self.seas.due().collect();
        if !self.seas.ids().is_empty() {
            for hull in hulls {
                let mut lands: BTreeMap<Land, [[i32; 2]; 2]> = BTreeMap::new();
                for HullColumn { cell, .. } in &hull.columns {
                    let at = [cell.x, cell.y];
                    let [low, high] = lands.entry(cell.land).or_insert([at; 2]);
                    *low = [0, 1].map(|axis| low[axis].min(at[axis]));
                    *high = [0, 1].map(|axis| high[axis].max(at[axis]));
                }
                for (land, [low, high]) in lands {
                    let ends = [0, 1].map(|axis| [low[axis] - NEAR, high[axis] + NEAR]);
                    let along = |[low, high]: [i32; 2]| (low..high).step_by(N).chain([high]);
                    let cells = along(ends[0]).flat_map(|x| along(ends[1]).map(move |y| Cell { land, x, y }));
                    squares.extend(cells.filter_map(|cell| self.grid.column(cell)).map(TileKey::of));
                }
            }
        }
        let is_new = |key: &TileKey| self.grid.has(*key) && !self.known.has(*key);
        squares.retain(is_new);
        let caves = self.hollows.ahead().filter(is_new);
        let later: Vec<TileKey> = caves.filter(|key| !squares.contains(key)).collect();
        (!squares.is_empty() || !later.is_empty()).then(|| Ahead {
            squares: squares.into_iter().collect(),
            later,
            grid: self.grid.clone(),
            known: self.known.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell as Count, RefCell};

    use super::*;
    use crate::grid::{Ball, BallId};
    use crate::terrain::Span;
    use crate::units::CellSize;
    use crate::world::Settings;
    use crate::{Fluid, Fluids};

    const ID: BallId = BallId(3);
    const RADIUS: f64 = 60.0;

    /// A ball dug at some places, that counts the columns it is asked for.
    struct Dug {
        ball: Ball,
        pits: RefCell<Vec<([f64; 3], f64)>>,
        asked: Count<usize>,
    }

    impl Terrain for Dug {
        fn columns(&self, area: CellRect, _: CellSize, out: &mut Columns) -> bool {
            for cell in area.cells() {
                let way = self.ball.way_of(cell);
                let near = |middle: &[f64; 3]| {
                    let along = (0..3).map(|k| middle[k] * way[k]).sum::<f64>();
                    along.clamp(-1.0, 1.0).acos() * RADIUS
                };
                let pits = self.pits.borrow();
                let deep = pits.iter().filter(|(middle, reach)| near(middle) < *reach).count() as i32;
                out.push([Span::open(-deep)]);
                self.asked.set(self.asked.get() + 1);
            }
            true
        }
    }

    /// All the way round a small ball, over the sides and corners of its
    /// faces: what is kept is what the ground says, and an edit asks for no
    /// more than is around it.
    #[test]
    fn what_is_kept_is_as_the_ground_is_after_every_edit() {
        let mut world = World::new(Settings::default(), Fluids::new(vec![Fluid::water()]));
        world.set_ball(ID, RADIUS, 9.81);
        let ball = *world.ball(ID).unwrap();
        let ground = Dug {
            ball,
            pits: RefCell::default(),
            asked: Count::new(0),
        };
        let all = world.grid.squares(&Area::whole(ID), 0, usize::MAX).unwrap();
        assert!(all.len() < MOST, "{}", all.len());
        let read = |world: &World| {
            all.iter()
                .map(|key| world.ground(*key, &ground).unwrap())
                .collect::<Vec<_>>()
        };
        read(&world);
        assert_eq!(ground.asked.take(), all.len() * WIDE * WIDE);
        let mut most = 0;
        for n in 0..60 {
            let [a, b] = [f64::from(n) * 2.4, 1.0 - f64::from(n) / 30.0];
            let flat = (1.0 - b * b).sqrt();
            let middle = match n % 3 {
                // A corner of the cube, a side, and anywhere.
                0 => [1.0, 1.0, f64::from(n % 2) * 2.0 - 1.0].map(|part| part / 3f64.sqrt()),
                1 => [0.8, 0.0, 0.6],
                _ => [a.cos() * flat, a.sin() * flat, b],
            };
            ground.pits.borrow_mut().push((middle, 1.5));
            let along = [-middle[1], middle[0], 0.0];
            let long = along.iter().map(|part| part * part).sum::<f64>().sqrt();
            let area = Area::Round {
                ball: ID,
                middle,
                along: along.map(|part| part / long),
                half: [2.0; 2],
            };
            world.known.changed(&area, &world.grid);
            let kept = read(&world);
            most = most.max(ground.asked.get());
            for (key, kept) in all.iter().zip(kept) {
                let mut now = Columns::default();
                assert!(ground.columns(key.ringed(), CellSize::Half, &mut now));
                let is_one = key.ringed().cells().map(|cell| world.grid.column(cell).is_some());
                for (index, _) in is_one.enumerate().filter(|(_, is_one)| *is_one) {
                    assert_eq!(kept.column(index), now.column(index), "{n}: {key:?} {index}");
                }
            }
            ground.asked.set(0);
        }
        // 4 m each way in columns that are down to 0.35 m wide, and all of it
        // again in the ring of up to two more squares.
        assert!(most < 3 * 13 * 13, "an edit of 4 m asked for {most} columns");
    }

    #[test]
    fn what_nothing_reads_goes() {
        let world = World::new(Settings::default(), Fluids::new(vec![Fluid::water()]));
        let ground = crate::HeightField(|_, _| 0.0);
        let key = |x: i32| TileKey::of(Cell::from([x * N as i32, 0]));
        for x in 0..3 * MOST as i32 {
            world.ground(key(x), &ground);
            world.ground(key(0), &ground);
        }
        let squares = world.known.0.lock().unwrap();
        assert!(squares.now.len() + squares.before.len() <= 2 * MOST);
        let is_kept = |x: i32| squares.now.contains_key(&key(x)) || squares.before.contains_key(&key(x));
        assert!(is_kept(0) && !is_kept(1));
    }
}
