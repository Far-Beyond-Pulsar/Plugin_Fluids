//! What the fluid world asks of the ground: for a rectangle of columns, the
//! vertical spans of open space in each, from the lowest up.
//!
//! A heightfield answers one open span a column. A cave, a bridge or a floor
//! of a building adds spans. Whoever owns solids (voxels, meshes) implements
//! [`Terrain`]; the fluid world never knows which.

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
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellRect {
    pub min: [i32; 2],
    pub size: [u32; 2],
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

/// The solids fluid rests on and runs around.
pub trait Terrain {
    /// Fills `out` with every column of `area`, or returns false when the
    /// ground there is not known yet. Fluid does not enter unknown ground;
    /// call `World::terrain_changed` once it is known.
    fn columns(&self, area: CellRect, cell: CellSize, out: &mut Columns) -> bool;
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

/// Calls `visit` with the centre of each column of `area`, in the order
/// [`Columns`] takes them.
pub fn for_each_centre(area: CellRect, cell: CellSize, mut visit: impl FnMut(f64, f64)) {
    let size = cell.metres();
    for j in 0..area.size[1] {
        for i in 0..area.size[0] {
            let x = (f64::from(area.min[0]) + f64::from(i) + 0.5) * size;
            let y = (f64::from(area.min[1]) + f64::from(j) + 0.5) * size;
            visit(x, y);
        }
    }
}
