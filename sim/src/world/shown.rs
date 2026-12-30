//! What a sea's own surface has to show of what was done to it.
//!
//! Whoever draws a sea draws all of it, far beyond what the world has of it.
//! So the water that is still part of its surface is not in the triangles of
//! [`World::patches`]: [`World::changes`] tells, column by column, how much
//! higher or lower the sea is there, and where there is none.

use std::collections::BTreeMap;

use super::World;
use super::surface::{Column, Layer, Point, View};
use crate::body::{Body, BodyId, BodySpec};
use crate::grid::{Cell, Frame};
use crate::kernel::{CELLS, N, STRIDE, at};
use crate::tile::{Edge, Sheet, Tile, TileKey};
use crate::units::{SOLID, depth, metres};

/// Metres that water may stand over or under a sea's level and still be its
/// surface. Beyond that it falls into the sea, or the sea into it.
const SAME_SURFACE: f64 = 2.0;
/// Metres that the surface ends under lower ground that it reaches.
const UNDER_GROUND: f64 = 0.05;
/// How high above a sea it is dry, where everything in a column is.
const ALL_DRY: f32 = 1.0e3;

/// The sea at the middle of a column.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SeaPoint {
    /// Metres from the origin of the [`Frame`], along its axes: the surface.
    pub at: [f32; 3],
    /// Metres a second the surface rose in the last step.
    pub rise: f32,
    /// White water, 0 to 1.
    pub foam: f32,
    /// None of the sea's surface is here, but air or other water.
    pub hole: bool,
    /// Under this height, in metres from the sea's level, the column is not in
    /// the sea but dry: a room below its bed. None where nothing says so.
    pub dry_under: Option<f32>,
}

/// A sea over one square and the columns around it.
#[derive(Clone, Debug, PartialEq)]
pub struct SeaChange {
    pub sea: BodyId,
    /// [`Self::SIDE`] a row, from the columns before the square's first to
    /// those after its last.
    pub points: Vec<SeaPoint>,
}

impl SeaChange {
    pub const SIDE: usize = N + 2;
}

/// What is in a column, as a sea's surface has it.
#[derive(Clone, Copy)]
enum Found {
    /// A square that nothing happened in, or no column at all.
    Nothing,
    Ground,
    Hole,
    Sea(Point),
}

/// The columns of a square in which a layer's water is the sea's surface, a bit
/// each, a row a word.
pub(super) type Rows = [u64; N + 2];

impl World {
    /// The sea over a square, if it has one.
    pub(super) fn sea_over(&self, key: TileKey) -> Option<(BodyId, &Body)> {
        let mut seas = self.seas.ids().iter().map(|id| (*id, self.sea(*id)));
        seas.find(|(_, sea)| self.grid.may_meet(&sea.spec.area, 0)(key))
    }

    fn is_in_sea(&self, sea: &Body, key: TileKey) -> impl Fn(usize) -> bool + use<'_> {
        let holds = self.grid.holds(&sea.spec.area);
        let [x, y] = key.origin();
        move |cell| {
            let [i, j] = [cell % STRIDE, cell / STRIDE].map(|index| index as i32 - 1);
            let cell = Cell {
                land: key.land,
                x: x + i,
                y: y + j,
            };
            self.grid.column(cell).is_some_and(&holds)
        }
    }

    /// Whether a tile has a dry place under the level of a sea there that
    /// nothing else tells of. Of one that is open to the sky the picture has to
    /// know from far away, and of one under other ground a square at rest says
    /// so if it was there before ([`super::hollow`]).
    pub(super) fn has_a_hole(&self, tile: &Tile) -> bool {
        let Some((_, sea)) = self.sea_over(tile.key) else {
            return false;
        };
        let is_in_sea = self.is_in_sea(sea, tile.key);
        let dry = self.hollows.dry(tile.key);
        let mut own = (1..=N).flat_map(|j| (1..=N).map(move |i| at(i, j)));
        own.any(|cell| {
            let mut sheets = tile.sheets.iter();
            let is_told = |sheet: &Sheet| {
                let span = sheet.span(cell).filter(|span| !span.is_open());
                span.is_some_and(|span| dry.is_some_and(|dry| dry.has([cell % STRIDE, cell / STRIDE], span)))
            };
            let is_hole = |sheet: &Sheet| sheet.depth[cell] == 0 && sheet.floor[cell] < sea.level && !is_told(sheet);
            sheets.any(is_hole) && is_in_sea(cell)
        })
    }

    /// The columns whose water in this layer is the surface of a sea, which its
    /// own picture shows.
    pub(super) fn of_sea(&self, key: TileKey, layer: Layer<'_>, view: &View) -> Rows {
        let mut rows = [0; N + 2];
        let sheet = match layer {
            Layer::Rest(rest) if self.body(rest.body).is_some_and(|body| body.spec.is_sea()) => {
                return [u64::MAX; N + 2];
            }
            Layer::Rest(_) => return rows,
            Layer::Sheet(tile, sheet) => &tile.sheets[sheet],
        };
        let Some((_, sea)) = self.sea_over(key) else {
            return rows;
        };
        let is_in_sea = self.is_in_sea(sea, key);
        for cell in cells() {
            let is_its = is_surface(sea.level, view.column(cell), sheet.ceiling[cell]);
            if is_its && is_in_sea(cell) {
                rows[cell / STRIDE] |= 1 << (cell % STRIDE);
            }
        }
        rows
    }

    /// What there is to show of the sea in a square, in `frame` as
    /// [`Self::patches`]. None where it is as it was made.
    pub fn changes(&self, key: TileKey, frame: &Frame) -> Option<SeaChange> {
        let (id, sea) = self.sea_over(key)?;
        let made;
        let tile = match self.by_key.get(&key) {
            Some(&slot) => self.tile(slot),
            None => {
                made = self.as_seen(key, &sea.spec)?;
                &made
            }
        };
        let is_in_sea = self.is_in_sea(sea, key);
        let mut found = [Found::Nothing; CELLS];
        // The highest floor of the sea, and whether anything lower is wet or dry.
        let mut bed = [i32::MIN; CELLS];
        let mut below = [[false; 2]; CELLS];
        for sheet in 0..tile.sheets.len() {
            let layer = Layer::Sheet(tile, sheet);
            let view = self.view(key, layer);
            for cell in cells().filter(|&cell| is_in_sea(cell)) {
                let (column, ceiling) = (view.column(cell), tile.sheets[sheet].ceiling[cell]);
                if column.floor == SOLID {
                    if matches!(found[cell], Found::Nothing) {
                        found[cell] = Found::Ground;
                    }
                    continue;
                }
                let holds_level = column.floor < sea.level && ceiling > sea.level;
                if is_surface(sea.level, column, ceiling) {
                    found[cell] = Found::Sea(Point::on(column));
                    bed[cell] = column.floor;
                } else if holds_level && !matches!(found[cell], Found::Sea(_)) {
                    found[cell] = Found::Hole;
                } else if matches!(found[cell], Found::Nothing) {
                    found[cell] = Found::Ground;
                }
                if column.floor < sea.level && !is_surface(sea.level, column, ceiling) {
                    below[cell][usize::from(column.is_wet())] = true;
                }
            }
        }
        let dry = dry_under(&found, &bed, &below, sea.level);
        let mut mesh = self.mesh(key, Layer::Sheet(tile, 0), frame);
        let points = cells().map(|cell| {
            let place = [cell % STRIDE, cell / STRIDE].map(|index| index as f64);
            let still = Point {
                height: sea.level,
                ..Point::default()
            };
            let point = match found[cell] {
                Found::Sea(point) => point,
                Found::Ground => self.reaches(tile, &found, cell).unwrap_or(still),
                Found::Nothing | Found::Hole => still,
            };
            let vertex = mesh.vertex(place, point);
            let vertex = mesh.patch.vertices[vertex as usize];
            SeaPoint {
                at: vertex.at,
                rise: vertex.rise,
                foam: vertex.foam,
                hole: matches!(found[cell], Found::Hole),
                dry_under: dry[cell],
            }
        });
        Some(SeaChange {
            sea: id,
            points: points.collect(),
        })
    }

    /// The squares that [`Self::patches`] or [`Self::changes`] may have
    /// something of.
    pub fn squares_to_show(&self) -> impl Iterator<Item = TileKey> + '_ {
        let is_in_use = |key: &TileKey| self.by_key.contains_key(key) || self.rests.contains_key(key);
        let seen = self.hollows.seen().keys().copied();
        self.squares_in_use().chain(seen.filter(move |key| !is_in_use(key)))
    }

    /// What a square that nothing happened in would be as a tile, if it has
    /// dry places and somebody looks at it.
    fn as_seen(&self, key: TileKey, spec: &BodySpec) -> Option<Tile> {
        let seen = self.hollows.seen().get(&key)?;
        let dry = self.hollows.dry(key)?;
        let mut tile = Tile::over(&self.grid, key, &seen.columns, spec.fluid);
        Edge::ALL.into_iter().for_each(|edge| tile.meet_ground(edge));
        self.pour_sea(&mut tile, spec, dry);
        // The ring is as wet as what it goes on from.
        let level = depth(spec.level);
        let [step, _] = self.consts(&tile, spec.fluid);
        for sheet in &mut tile.sheets {
            for (edge, row) in Edge::ALL
                .into_iter()
                .flat_map(|edge| (1..=N).map(move |row| (edge, row)))
            {
                let (own, halo) = (edge.inside(row), edge.beyond(row));
                let is_sea = sheet.floor[own] >= level && sheet.ceiling[halo] == SOLID;
                if sheet.floor[halo] < level && (is_sea || sheet.depth[own] > 0) {
                    sheet.depth[halo] = step.depth_at(sheet.floor[halo], sheet.ceiling[halo], level);
                }
            }
        }
        Some(tile)
    }

    /// The surface where it goes on into the ground of a column: as high as
    /// beside it, or under the ground where that is lower.
    fn reaches(&self, tile: &Tile, found: &[Found; CELLS], cell: usize) -> Option<Point> {
        let around = beside(cell).filter_map(|other| match found[other] {
            Found::Sea(point) => Some(point),
            _ => None,
        });
        let surface = Point::mean(around)?;
        let floors = tile.sheets.iter().map(|sheet| sheet.floor[cell]);
        let highest = floors.filter(|&floor| floor != SOLID).max();
        Some(match highest.filter(|&floor| floor < surface.height) {
            Some(floor) => Point {
                height: floor - depth(UNDER_GROUND),
                ..surface.now()
            },
            None => surface,
        })
    }
}

/// Whether what is in a column, under this ceiling, is the surface of a sea.
fn is_surface(level: i32, column: Column, ceiling: i32) -> bool {
    column.is_wet() && ceiling > level && i64::from(column.top.abs_diff(level)) <= i64::from(depth(SAME_SURFACE))
}

/// A square's columns and the ring around them.
fn cells() -> impl Iterator<Item = usize> {
    (0..SeaChange::SIDE).flat_map(|j| (0..SeaChange::SIDE).map(move |i| at(i, j)))
}

/// The columns around one, corners included.
fn beside(cell: usize) -> impl Iterator<Item = usize> {
    let (i, j) = ((cell % STRIDE) as i32, (cell / STRIDE) as i32);
    let steps = (-1..=1).flat_map(|y| (-1..=1).map(move |x| (x, y)));
    let inside = |index: i32| (0..SeaChange::SIDE as i32).contains(&index);
    steps
        .filter(move |&(x, y)| (x, y) != (0, 0) && inside(i + x) && inside(j + y))
        .map(move |(x, y)| at((i + x) as usize, (j + y) as usize))
}

/// Under which height each column is dry ([`SeaPoint::dry_under`]). The walls
/// of a room are as dry as it is: whoever looks from close to one is in it.
fn dry_under(found: &[Found; CELLS], bed: &[i32; CELLS], below: &[[bool; 2]; CELLS], level: i32) -> Vec<Option<f32>> {
    let own = |cell: usize| match (found[cell], below[cell]) {
        (_, [_, true]) | (_, [false, false]) => None,
        (Found::Sea(_), _) => Some((metres(bed[cell]) - metres(level)) as f32),
        _ => Some(ALL_DRY),
    };
    let is_wall = |cell: usize| !matches!(found[cell], Found::Nothing) && below[cell] == [false; 2];
    let known: BTreeMap<usize, f32> = cells().filter_map(|cell| Some((cell, own(cell)?))).collect();
    let beside_dry = |cell: usize| {
        beside(cell)
            .filter_map(|other| known.get(&other).copied())
            .reduce(f32::max)
    };
    let of = |cell: usize| {
        known.get(&cell).copied().or_else(|| {
            let dry = beside_dry(cell).filter(|_| is_wall(cell))?;
            // Under the sea a wall is no higher than the bed.
            Some(match found[cell] {
                Found::Sea(_) => dry.min((metres(bed[cell]) - metres(level)) as f32),
                _ => dry,
            })
        })
    };
    let mut dry = vec![None; CELLS];
    cells().for_each(|cell| dry[cell] = of(cell));
    dry
}
