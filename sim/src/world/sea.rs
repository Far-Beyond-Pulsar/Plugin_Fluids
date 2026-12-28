//! Seas: endless bodies too large to look at ([`Supply::Sea`]). A lake that
//! keeps its level is one whose area ends.
//!
//! A sea is a level and an area. Its water is in every column there that has
//! ground below the level, and nobody walks over them: a square is looked at
//! when something comes to it (a place, a solid, a tile beside it), rests in
//! the world from then on like any body's, and is let go when nothing was
//! there for a while and it is as it was.
//!
//! So a square that was not looked at is one that nothing happened in, and
//! holds what the ground says. An edit of the ground is something that
//! happens, and the only one that does not leave fluid behind to tell of it:
//! [`World::dug`] finds out what it opened.
//!
//! Where a sea's area ends over ground below its level it would run out for
//! ever. [`World::rim`] and [`World::side_at`] tell before it is made.
//!
//! [`Supply::Sea`]: crate::Supply::Sea

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};

use super::{Hull, World};
use crate::area::Area;
use crate::body::{Body, BodyId, BodySpec};
use crate::grid::Cell;
use crate::kernel::{N, at};
use crate::terrain::{Columns, Span, Terrain};
use crate::tile::{Edge, Tile, TileKey};
use crate::units::{Amount, depth};

/// Steps after which squares nothing came to since are let go.
const KEPT_FOR: u64 = 512;
/// The most squares an edit is looked at in: some two hundred metres each way.
const MOST_DUG: usize = 256;
/// The most squares a sea that ends somewhere may be in: four kilometres each
/// way. A larger one is not looked at for where it ends.
pub const LARGEST_LAKE: usize = 1 << 16;

/// What of the seas of a world was looked at. Their wet squares are at rest in
/// the world.
#[derive(Default)]
pub(super) struct Seas {
    ids: Vec<BodyId>,
    /// Squares of a sea's area that have none of it.
    dry: HashSet<TileKey>,
    /// Squares beside a tile that were not looked at yet, or whose ground was
    /// not known.
    due: BTreeSet<TileKey>,
    /// Squares something came to since the last time any were let go.
    used: HashSet<TileKey>,
}

impl Seas {
    pub fn ids(&self) -> &[BodyId] {
        &self.ids
    }

    pub fn retain(&mut self, keep: impl Fn(&TileKey) -> bool) {
        self.dry.retain(&keep);
        self.due.retain(&keep);
        self.used.retain(&keep);
    }

    /// A tile was made between these squares.
    pub fn look_beside(&mut self, squares: [TileKey; 4]) {
        if !self.ids.is_empty() {
            self.due.extend(squares);
        }
    }

    pub fn forget(&mut self, id: BodyId) {
        self.ids.retain(|sea| *sea != id);
        if self.ids.is_empty() {
            *self = Self::default();
        }
    }
}

/// What is where the area of a body ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    /// Ground, as high as the body or higher: it stays in.
    Shore,
    /// Ground below its level: it runs out.
    Open,
    /// No ground at all.
    Nothing,
}

impl World {
    /// The squares that a side of an area goes through, or None when the area
    /// is in more than `most`.
    pub fn rim(&self, area: &Area, most: usize) -> Option<Vec<TileKey>> {
        let holds = self.grid.holds(area);
        let mut squares = self.grid.squares(area, 0, most)?;
        // An area has no dents: it has all of a square whose corners it has.
        squares.retain(|key| {
            let ringed = key.ringed();
            let last = (N + 2) * (N + 2) - 1;
            let corners = [0, N + 1, last - N - 1, last];
            !corners
                .into_iter()
                .all(|corner| ringed.cells().nth(corner).is_some_and(&holds))
        });
        Some(squares)
    }

    /// What is at the side of a body's area in one square, None while the
    /// ground there is not known.
    pub fn side_at(&self, spec: &BodySpec, key: TileKey, terrain: &dyn Terrain) -> Option<Side> {
        let mut columns = Columns::default();
        if !terrain.columns(key.ringed(), self.settings.cell, &mut columns) {
            return None;
        }
        let (level, bottom) = (depth(spec.level), depth(spec.bottom));
        let within: Vec<bool> = key.ringed().cells().map(self.grid.holds(&spec.area)).collect();
        let mut side = Side::Shore;
        for index in (0..within.len()).filter(|&index| within[index]) {
            let (i, j) = (index % (N + 2), index / (N + 2));
            if !(1..=N).contains(&i) || !(1..=N).contains(&j) {
                continue;
            }
            let mut beside = [index - 1, index + 1, index - N - 2, index + N + 2]
                .into_iter()
                .filter(|&beside| !within[beside])
                .peekable();
            if beside.peek().is_none() {
                continue;
            }
            if columns.column(index).is_empty() {
                return Some(Side::Nothing);
            }
            let filled = |span: &&Span| span.floor < level && span.ceiling > bottom;
            let runs_to = |beside: usize| {
                columns.column(index).iter().filter(filled).any(|span| {
                    let mut beyond = columns.column(beside).iter().filter(|beyond| beyond.meets(*span));
                    beyond.any(|beyond| beyond.floor.max(span.floor).saturating_add(self.limits.spill) < level)
                })
            };
            if beside.any(runs_to) {
                side = Side::Open;
            }
        }
        Some(side)
    }

    pub(super) fn add_sea(&mut self, id: BodyId, area: &Area) {
        self.touch();
        self.seas.ids.push(id);
        self.seas.dry.clear();
        let within = self.grid.may_meet(area, 1);
        let tiles = self.by_key.keys().filter(|key| within(**key));
        let beside = tiles.flat_map(|key| Edge::ALL.map(|edge| self.grid.neighbour(*key, edge)));
        self.seas.due.extend(beside);
    }

    pub(super) fn sea(&self, id: BodyId) -> &Body {
        self.body(id).expect("a sea is taken off the list with its body")
    }

    /// Whether what is in a square is in the world, and not only in a sea's
    /// shape.
    pub(super) fn is_looked_at(&self, key: TileKey) -> bool {
        self.rests.contains_key(&key)
            || self.by_key.contains_key(&key)
            || self.seas.dry.contains(&key)
            || self.changed.contains(&key)
            || self.coming.contains_key(&key)
    }

    fn is_beside_a_tile(&self, key: TileKey) -> bool {
        let is_tile = |edge| self.by_key.contains_key(&self.grid.neighbour(key, edge));
        Edge::ALL.into_iter().any(is_tile)
    }

    /// Puts what a sea has in a square in the world. Returns whether that is
    /// known.
    pub(super) fn look(&mut self, key: TileKey, terrain: &dyn Terrain) -> bool {
        if self.seas.ids.is_empty() || self.is_looked_at(key) || !self.grid.has(key) {
            return true;
        }
        for id in self.seas.ids.clone() {
            let spec = self.sea(id).spec.clone();
            if !self.grid.may_meet(&spec.area, 0)(key) {
                continue;
            }
            match self.fill(id, &spec, key, terrain) {
                Some(filled) if filled.units > 0 => {
                    self.rest_square(key, filled.rest.made_so());
                    return true;
                }
                Some(_) => {}
                None => return false,
            }
        }
        self.seas.dry.insert(key);
        true
    }

    /// Looks at squares something comes to.
    pub(super) fn look_at(&mut self, keys: impl IntoIterator<Item = TileKey>, terrain: &dyn Terrain) {
        if self.seas.ids.is_empty() {
            return;
        }
        for key in keys {
            // Columns come a row of a square at a time.
            if self.seas.used.insert(key) || !self.is_looked_at(key) {
                self.look(key, terrain);
            }
        }
    }

    /// Looks at the squares under a solid, and beside it, if it is down in a
    /// sea.
    pub(super) fn look_under(&mut self, hull: &Hull, terrain: &dyn Terrain) {
        let top = self.seas.ids.iter().map(|id| self.sea(*id).level).max();
        let Some(top) = top else { return };
        let bottoms = hull.columns.iter().filter(|column| depth(column.bottom) < top);
        let cells = bottoms.flat_map(|column| {
            let beside = Edge::ALL.map(|edge| step(column.cell, edge));
            beside.into_iter().chain([column.cell])
        });
        let squares: BTreeSet<TileKey> = cells
            .filter_map(|cell| self.grid.column(cell))
            .map(TileKey::of)
            .collect();
        self.look_at(squares, terrain);
    }

    /// Looks at the squares beside tiles that were made since the last step.
    pub(super) fn look_around(&mut self, terrain: &dyn Terrain) {
        for key in std::mem::take(&mut self.seas.due) {
            if !self.look(key, terrain) && self.is_beside_a_tile(key) {
                self.seas.due.insert(key);
            }
        }
    }

    /// Lets the squares go that nothing came to for a while, and that are as
    /// the sea was made.
    pub(super) fn leave_sea(&mut self) {
        if self.seas.ids.is_empty() || !self.taken.is_multiple_of(KEPT_FOR) {
            return;
        }
        let used = std::mem::take(&mut self.seas.used);
        for id in self.seas.ids.clone() {
            let squares = self.sea(id).squares.iter().copied();
            let left = squares.filter(|key| {
                let as_made = self.rests.get(key).is_some_and(|rest| rest.as_made);
                as_made && !used.contains(key) && !self.is_beside_a_tile(*key)
            });
            self.let_go(id, left.collect());
        }
        let mut dry = std::mem::take(&mut self.seas.dry);
        dry.retain(|key| used.contains(key) || self.is_beside_a_tile(*key));
        self.seas.dry = dry;
    }

    /// Takes squares that are as the sea was made out of the world. The sea
    /// has what is in them all the same.
    fn let_go(&mut self, id: BodyId, squares: HashSet<TileKey>) {
        if squares.is_empty() {
            return;
        }
        self.touch();
        squares.iter().for_each(|key| {
            self.rests.remove(key);
        });
        let body = self.body_mut(id).expect("a sea in use");
        body.squares.retain(|key| !squares.contains(key));
    }

    /// Forgets that there was none of a sea in a square.
    pub(super) fn forget_look(&mut self, key: TileKey) {
        self.seas.dry.remove(&key);
        if !self.seas.ids.is_empty() && self.is_beside_a_tile(key) {
            self.seas.due.insert(key);
        }
    }

    /// Lets lakes out over their sides, where the ground of an area no longer
    /// holds them. The ground beside a lake is none of its own, so nothing
    /// else finds that out.
    pub(super) fn open_shores(&mut self, area: &Area, terrain: &dyn Terrain) {
        for id in self.seas.ids.clone() {
            let spec = self.sea(id).spec.clone();
            let ends = {
                let (meets, whole) = (self.grid.may_meet(&spec.area, 1), self.grid.holds(&spec.area));
                let ends = |key: &TileKey| meets(*key) && !key.ringed().cells().all(&whole);
                match self.grid.squares(area, 1, MOST_DUG) {
                    Some(squares) => squares.into_iter().filter(ends).collect(),
                    None => {
                        let rim = self.rim(&spec.area, LARGEST_LAKE).unwrap_or_default();
                        rim.into_iter().filter(self.reads(area)).collect::<Vec<_>>()
                    }
                }
            };
            for key in ends {
                let is_at_rest = !self.by_key.contains_key(&key) && self.look(key, terrain);
                let is_its = self.rests.get(&key).is_some_and(|rest| rest.body == id);
                if is_at_rest && is_its && self.side_at(&spec, key, terrain) == Some(Side::Open) {
                    self.enter(key, spec.fluid, terrain);
                }
            }
        }
    }

    /// Lets go of what was only looked at in an area whose ground is another
    /// now.
    pub(super) fn look_again(&mut self, area: &Area) {
        for id in self.seas.ids.clone() {
            let as_made = |key: &TileKey| self.rests.get(key).is_some_and(|rest| rest.as_made);
            let squares = self.sea(id).squares.iter().copied().filter(as_made);
            let left: HashSet<TileKey> = squares.filter(self.reads(area)).collect();
            self.let_go(id, left.clone());
            left.into_iter().for_each(|key| self.forget_look(key));
        }
        let dry: Vec<TileKey> = self.seas.dry.iter().copied().filter(self.reads(area)).collect();
        dry.into_iter().for_each(|key| self.forget_look(key));
    }

    /// Whether a square reads the ground of an area.
    fn reads(&self, area: &Area) -> impl Fn(&TileKey) -> bool + use<'_> {
        let meets = self.grid.may_meet(area, 1);
        move |key| meets(*key)
    }

    /// The sea that has fluid in a column of a square nobody looked at, if its
    /// ground is as deep.
    pub(super) fn unseen_sea(&self, key: TileKey, [i, j]: [usize; 2]) -> Option<&Body> {
        if self.is_looked_at(key) {
            return None;
        }
        let [x, y] = key.origin();
        let cell = Cell {
            land: key.land,
            x: x + i as i32 - 1,
            y: y + j as i32 - 1,
        };
        let seas = self.seas.ids.iter().map(|id| self.sea(*id));
        seas.into_iter().find(|sea| self.grid.holds(&sea.spec.area)(cell))
    }

    /// Takes depth units out of a sea, which is not less for it.
    pub(super) fn give_from(&mut self, id: BodyId, units: i64) {
        let amount = Amount(units * self.limits.amount_per_depth);
        if let Some(body) = self.body_mut(id) {
            body.contents.add(body.spec.fluid, -amount);
        }
    }

    /// Finds what an edit of the ground opened below the seas in the squares
    /// nothing else happened in, and leaves it dry. Returns those that are in
    /// the world for it.
    pub(super) fn dig(&mut self, area: &Area, heights: [f64; 2], terrain: &dyn Terrain) -> HashSet<TileKey> {
        let mut known = HashSet::new();
        // What was measured in metres is a little off.
        let near = self.limits.wake;
        let [low, high] = [depth(heights[0]) - near, depth(heights[1]) + near];
        for id in self.seas.ids.clone() {
            let (spec, level) = (self.sea(id).spec.clone(), self.sea(id).level);
            if low >= level {
                continue;
            }
            let Some(mut squares) = self.grid.squares(area, 0, MOST_DUG) else {
                self.look_again(area);
                return known;
            };
            squares.retain(|key| {
                let untouched = match self.rests.get(key) {
                    Some(rest) => rest.body == id && rest.as_made,
                    None => self.seas.dry.contains(key) || !self.is_looked_at(*key),
                };
                untouched && self.grid.may_meet(&spec.area, 0)(*key)
            });
            let edit = Edit {
                area: *area,
                low,
                high,
                level,
            };
            let was_wet = self.sound(&squares, &spec, &edit, terrain);
            for key in squares {
                if self.open(key, id, &edit, &was_wet, terrain) {
                    known.insert(key);
                }
            }
        }
        known
    }

    /// Whether the sea was in the columns of some squares before an edit. Of
    /// one it was dug or filled in from bottom to top nothing tells any more:
    /// it was as the nearest that is sure.
    fn sound(&self, squares: &[TileKey], spec: &BodySpec, edit: &Edit, terrain: &dyn Terrain) -> HashMap<Cell, bool> {
        let (in_sea, in_edit) = (self.grid.holds(&spec.area), self.grid.holds(&edit.area));
        let mut wet = HashMap::new();
        let mut unsure = HashSet::new();
        let mut sure = VecDeque::new();
        for key in squares {
            let mut columns = Columns::default();
            if !terrain.columns(key.ringed(), self.settings.cell, &mut columns) {
                continue;
            }
            for (index, cell) in key.ringed().cells().enumerate() {
                let Some(cell) = self.grid.column(cell).filter(|cell| in_sea(*cell)) else {
                    continue;
                };
                if wet.contains_key(&cell) {
                    continue;
                }
                let top = columns.column(index).last().filter(|top| top.is_open());
                let is_wet = top.is_some_and(|top| top.floor < edit.level);
                let was = self.was_wet(cell).or_else(|| {
                    let of_before = !in_edit(cell) || is_wet && top.is_some_and(|top| !edit.made(top));
                    of_before.then_some(is_wet)
                });
                match was {
                    Some(was) => {
                        wet.insert(cell, was);
                        unsure.remove(&cell);
                        sure.push_back(cell);
                    }
                    None => {
                        unsure.insert(cell);
                    }
                }
            }
        }
        while let Some(cell) = sure.pop_front() {
            for beside in Edge::ALL.map(|edge| self.grid.column(step(cell, edge))) {
                if let Some(beside) = beside.filter(|beside| unsure.remove(beside)) {
                    wet.insert(beside, wet[&cell]);
                    sure.push_back(beside);
                }
            }
        }
        wet
    }

    /// Whether there was fluid in a column, as far as the world has it.
    fn was_wet(&self, cell: Cell) -> Option<bool> {
        let (key, [i, j]) = TileKey::holding(cell);
        if let Some(rest) = self.rests.get(&key) {
            return Some(rest.floor(i, j).is_some());
        }
        if let Some(&slot) = self.by_key.get(&key) {
            return Some(self.tile(slot).sheets[0].depth[at(i, j)] > 0);
        }
        self.is_looked_at(key).then_some(false)
    }

    /// The spans of a tile below a sea that were there before an edit, and
    /// whether there are others.
    fn old_and_new(
        &self,
        tile: &Tile,
        spec: &BodySpec,
        edit: &Edit,
        was_wet: &HashMap<Cell, bool>,
    ) -> (Vec<Place>, bool) {
        let bottom = depth(spec.bottom);
        let (in_sea, in_edit) = (self.grid.holds(&spec.area), self.grid.holds(&edit.area));
        let (mut old, mut opened) = (Vec::new(), false);
        for (index, cell) in tile.key.cells().enumerate().filter(|(_, cell)| in_sea(*cell)) {
            let place = at(index % N + 1, index / N + 1);
            let spans = tile.sheets.iter().map(|sheet| sheet.span(place));
            for (sheet, span) in spans.enumerate() {
                let Some(span) = span.filter(|span| span.floor < edit.level && span.ceiling > bottom) else {
                    continue;
                };
                let was_there = if span.is_open() {
                    was_wet.get(&cell).copied().unwrap_or(true)
                } else {
                    !(in_edit(cell) && edit.made(&span))
                };
                if was_there {
                    old.push((sheet, place, span));
                } else {
                    opened = true;
                }
            }
        }
        (old, opened)
    }

    /// Makes a tile of a square with something in it that an edit opened, and
    /// fills what was the sea's before. Returns whether there is such a thing:
    /// else the square is as the ground says it is.
    fn open(
        &mut self,
        key: TileKey,
        id: BodyId,
        edit: &Edit,
        was_wet: &HashMap<Cell, bool>,
        terrain: &dyn Terrain,
    ) -> bool {
        let spec = self.sea(id).spec.clone();
        let Some(mut tile) = Tile::on(terrain, &self.grid, key, spec.fluid) else {
            return false;
        };
        let (full, opened) = self.old_and_new(&tile, &spec, edit, was_wet);
        if self.rests.contains_key(&key) {
            self.let_go(id, HashSet::from([key]));
        }
        self.forget_look(key);
        if !opened {
            return false;
        }
        let [step, _] = self.consts(&tile, spec.fluid);
        let mut units = 0;
        for (sheet, place, span) in full {
            let deep = step.depth_at(span.floor, span.ceiling, edit.level);
            tile.sheets[sheet].pour(place, spec.fluid, deep);
            units += i64::from(deep);
        }
        tile.home = Some(id);
        self.meet(spec.fluid);
        self.changed.insert(key);
        self.give_from(id, units);
        if let Some(body) = self.body_mut(id) {
            body.as_made = None;
        }
        let slot = self.insert(tile);
        self.wake(slot);
        true
    }
}

/// A span of a tile: its sheet, its column and its heights.
type Place = (usize, usize, Span);

/// A change of the ground between two heights, as a sea sees it.
struct Edit {
    area: Area,
    low: i32,
    high: i32,
    level: i32,
}

impl Edit {
    /// Whether all of a span that is below the sea's level may be new.
    fn made(&self, span: &Span) -> bool {
        span.floor >= self.low && span.ceiling.min(self.level) <= self.high
    }
}

fn step(cell: Cell, edge: Edge) -> Cell {
    let [x, y] = edge.step();
    Cell {
        x: cell.x + x,
        y: cell.y + y,
        ..cell
    }
}
