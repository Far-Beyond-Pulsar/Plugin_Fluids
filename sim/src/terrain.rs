//! What the fluid world asks of the ground: for a rectangle of columns, the
//! vertical spans of open space in each, from the lowest up.
//!
//! A heightfield answers one open span a column. A cave, a bridge or a floor
//! of a building adds spans. Whoever owns solids (voxels, meshes) implements
//! [`Terrain`]; the fluid world never knows which.

use crate::area::Area;
use crate::grid::{Cell, Land};
use crate::units::{CellSize, HEIGHT_LIMIT, SOLID, depth};

/// Open space in a column between a floor and a ceiling, in depth units.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub floor: i32,
    /// [`SOLID`] when nothing is above.
    pub ceiling: i32,
}

impl Span {
    /// A span with nothing above it.
    pub fn open(floor: i32) -> Self {
        Self { floor, ceiling: SOLID }
    }

    pub fn is_open(self) -> bool {
        self.ceiling == SOLID
    }

    pub(crate) fn meets(self, other: Self) -> bool {
        self.floor.max(other.floor) < self.ceiling.min(other.ceiling)
    }
}

/// A rectangle of columns, in cells: from `min`, `size` cells along each axis.
/// On a face of a ball it may reach past the sides ([`crate::Ball::way_of`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellRect {
    pub land: Land,
    pub min: [i32; 2],
    pub size: [u32; 2],
}

impl CellRect {
    /// The rectangle's columns, in the order [`Columns`] takes them.
    pub fn cells(self) -> impl Iterator<Item = Cell> {
        let [w, h] = self.size.map(|size| size as i32);
        (0..h).flat_map(move |j| {
            (0..w).map(move |i| Cell {
                land: self.land,
                x: self.min[0] + i,
                y: self.min[1] + j,
            })
        })
    }
}

/// The spans of a rectangle's columns, row by row (x fastest).
#[derive(Clone, Debug, Default)]
pub struct Columns {
    spans: Vec<Span>,
    ends: Vec<u32>,
}

impl Columns {
    pub fn clear(&mut self) {
        self.spans.clear();
        self.ends.clear();
    }

    /// Adds the next column's spans, lowest first and apart from each other.
    /// Spans with no height are left out. No span means solid.
    pub fn push(&mut self, spans: impl IntoIterator<Item = Span>) {
        let start = self.spans.len();
        for span in spans {
            let span = Span {
                floor: span.floor.clamp(-HEIGHT_LIMIT, HEIGHT_LIMIT),
                ceiling: if span.is_open() {
                    SOLID
                } else {
                    span.ceiling.min(HEIGHT_LIMIT)
                },
            };
            if span.floor < span.ceiling {
                debug_assert!(
                    self.spans[start..]
                        .last()
                        .is_none_or(|below| below.ceiling < span.floor)
                );
                self.spans.push(span);
            }
        }
        self.ends.push(self.spans.len() as u32);
    }

    /// The number of columns added.
    pub fn len(&self) -> usize {
        self.ends.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ends.is_empty()
    }

    pub fn column(&self, index: usize) -> &[Span] {
        let start = if index == 0 { 0 } else { self.ends[index - 1] as usize };
        &self.spans[start..self.ends[index] as usize]
    }
}

/// A change of the ground.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GroundChange {
    pub area: Area,
    /// Between which heights it was dug or filled in. None where all of it is
    /// other ground: it was not known before, or it moved.
    pub heights: Option<[f64; 2]>,
}

impl From<Area> for GroundChange {
    fn from(area: Area) -> Self {
        Self { area, heights: None }
    }
}

/// The solids fluid rests on and runs around.
pub trait Terrain {
    /// Fills `out` with every column of `area`, or returns false when the
    /// ground there is not known yet. Fluid does not enter unknown ground;
    /// call `World::terrain_changed` once it is known, and whenever what it
    /// answered is no longer so: a world asks once and keeps the answer.
    fn columns(&self, area: CellRect, cell: CellSize, out: &mut Columns) -> bool;

    /// Fills `out` with what is solid in every column of `area`, as
    /// [`Self::columns`] does with what is open: gas goes under a floor that
    /// has nothing below it, where no liquid rests. Unless a ground says
    /// otherwise, there is no such place.
    fn solids(&self, area: CellRect, cell: CellSize, out: &mut Columns) -> bool {
        let mut open = Columns::default();
        if !self.columns(area, cell, &mut open) {
            return false;
        }
        for index in 0..open.len() {
            let spans = open.column(index);
            let floors = spans.iter().map(|span| span.floor).chain([SOLID]);
            let ceilings = [-HEIGHT_LIMIT].into_iter().chain(spans.iter().map(|span| span.ceiling));
            let between = ceilings.zip(floors).map(|(floor, ceiling)| Span { floor, ceiling });
            // Over open space there is nothing more.
            out.push(between.filter(|solid| solid.floor != SOLID));
        }
        true
    }

    /// Adds what stands in a box of the ground, stays where it is and is
    /// thinner than `width`: columns that far apart may miss it.
    fn panes(&self, _around: &Block, _width: f64, _out: &mut Vec<Pane>) {}
}

/// A box over some ground: metres along its two axes and its height, as in a
/// [`crate::Spot`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Block {
    pub land: Land,
    pub min: [f64; 3],
    pub max: [f64; 3],
}

/// Something flat and solid: a window, a closed door, a fence. Its corners
/// are in the order they come round it, where a [`Block`] has its own. A
/// triangle has its last one twice.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pane(pub [[f64; 3]; 4]);

impl Pane {
    /// The columns, `cell` metres wide, that keep a liquid from flowing
    /// through it: calls `visit` with each, and between which heights it
    /// stands there. They touch at least by their corners, and liquid goes
    /// over sides.
    pub fn columns(&self, cell: f64, mut visit: impl FnMut([i32; 2], [f64; 2])) {
        let corners = &self.0;
        let far = |axis: usize| {
            let along = corners.iter().map(|corner| corner[axis]);
            let ends = along.clone().fold(f64::MAX, f64::min)..along.fold(f64::MIN, f64::max);
            [ends.start, ends.end]
        };
        let ends = [far(0), far(1)];
        let long = usize::from(ends[1][1] - ends[1][0] > ends[0][1] - ends[0][0]);
        let across = 1 - long;
        let index = |metres: f64| (metres / cell).floor() as i32;
        let [first, last] = ends[long].map(index);
        for along in first..=last {
            let from = f64::from(along) * cell;
            // What of it is in this row of columns.
            let (mut heights, mut sum, mut count) = ([f64::MAX, f64::MIN], 0.0, 0.0);
            let mut meet = |at: [f64; 3]| {
                heights = [heights[0].min(at[2]), heights[1].max(at[2])];
                sum += at[across];
                count += 1.0;
            };
            for (a, b) in corners.iter().zip(corners.iter().cycle().skip(1)) {
                if (from..=from + cell).contains(&a[long]) {
                    meet(*a);
                }
                for side in [from, from + cell] {
                    let part = (side - a[long]) / (b[long] - a[long]);
                    if (0.0..=1.0).contains(&part) {
                        meet([0, 1, 2].map(|axis| a[axis] + (b[axis] - a[axis]) * part));
                    }
                }
            }
            if heights[0] < heights[1] {
                let mut column = [along; 2];
                column[across] = index(sum / count);
                visit(column, heights);
            }
        }
    }
}

/// A terrain with one open span a column, from a height in metres at a
/// position in metres.
pub struct HeightField<F>(pub F);

impl<F: Fn(f64, f64) -> f64> Terrain for HeightField<F> {
    fn columns(&self, area: CellRect, cell: CellSize, out: &mut Columns) -> bool {
        for_each_centre(area, cell, |x, y| out.push([Span::open(depth((self.0)(x, y)))]));
        true
    }
}

/// Calls `visit` with the centre of each column of `area`, a part of the plane,
/// in the order [`Columns`] takes them.
pub fn for_each_centre(area: CellRect, cell: CellSize, mut visit: impl FnMut(f64, f64)) {
    let middle = |index: i32| (f64::from(index) + 0.5) * cell.metres();
    area.cells().for_each(|cell| visit(middle(cell.x), middle(cell.y)));
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    fn columns(pane: Pane) -> BTreeMap<[i32; 2], [f64; 2]> {
        let mut found = BTreeMap::new();
        pane.columns(0.5, |column, heights| assert!(found.insert(column, heights).is_none()));
        found
    }

    fn wall(from: [f64; 2], to: [f64; 2]) -> Pane {
        let at = |[x, y]: [f64; 2], z| [x, y, z];
        Pane([at(from, 0.0), at(to, 0.0), at(to, 3.0), at(from, 3.0)])
    }

    /// Whichever way it runs, one side is not reached from the other.
    #[test]
    fn nothing_flows_through_a_wall() {
        for to in [[10.0, 0.3], [10.0, 4.0], [7.0, 7.1], [-3.0, 10.0], [0.2, 10.0]] {
            let found = columns(wall([0.0, 0.0], to));
            assert!(found.values().all(|heights| *heights == [0.0, 3.0]), "{found:?}");
            let side = |[x, y]: [i32; 2]| {
                let [x, y] = [x, y].map(|index| (f64::from(index) + 0.5) * 0.5);
                x * to[1] - y * to[0] > 0.0
            };
            // Away from its ends, columns side by side on its two sides have
            // it between them.
            let long = to[0].hypot(to[1]);
            for (x, y) in (-20..30).flat_map(|x| (-20..30).map(move |y| (x, y))) {
                let along = (f64::from(x) * to[0] + f64::from(y) * to[1]) * 0.5 / long;
                if !(1.0..long - 1.0).contains(&along) {
                    continue;
                }
                for beside in [[x + 1, y], [x, y + 1]] {
                    let stands = found.contains_key(&[x, y]) || found.contains_key(&beside);
                    assert!(stands || side([x, y]) == side(beside), "{to:?}: {x} {y} {beside:?}");
                }
            }
        }
    }

    /// The part of a wall over a door is a triangle or two of its mesh.
    #[test]
    fn a_triangle_stands_where_it_is() {
        let corner = [2.0, 0.1, 3.0];
        let found = columns(Pane([[0.0, 0.1, 1.0], [2.0, 0.1, 1.0], corner, corner]));
        assert_eq!(found[&[0, 0]], [1.0, 1.5]);
        assert_eq!(found[&[3, 0]], [1.0, 3.0]);
    }
}
