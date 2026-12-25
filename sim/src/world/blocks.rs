//! The surface as blocks: a flat top over every column, at heights that are
//! whole steps, and upright sides down to lower water or ground.

use super::World;
use super::surface::{Layer, Mesh, Patch, Point, View, whitened};
use crate::grid::Frame;
use crate::kernel::{CELLS, N, STRIDE, at};
use crate::tile::{Edge, TileKey};
use crate::units::{CellSize, depth, metres};

/// Steps of height in a column's width: water in a world of blocks stands
/// at eighths of one.
const STEPS: f64 = 8.0;
/// The part of a step that the surface may be over one and still show as it:
/// a level that is meant to be a whole step does not flicker.
const SPARE: f64 = 0.1;
/// Metres that large tops overlap the ones beside them, whose corners do not
/// meet theirs.
const OVERLAP: f64 = 0.005;

/// Metres that falling water is in front of the face it falls along, which is
/// upright and at the edge of a column too: in one plane they would flicker.
const OFF_THE_WALL: f64 = 0.02;

/// Heights in whole steps.
#[derive(Clone, Copy)]
struct Steps {
    step: i64,
    spare: i64,
}

impl Steps {
    fn of(cell: CellSize) -> Self {
        let step = cell.metres() / STEPS;
        Self {
            step: i64::from(depth(step)),
            spare: i64::from(depth(step * SPARE)),
        }
    }

    fn up(self, height: i32) -> i32 {
        ((i64::from(height) - self.spare).div_euclid(self.step) * self.step + self.step) as i32
    }
}

impl World {
    pub(super) fn blocks(&self, key: TileKey, layer: Layer<'_>, frame: &Frame) -> Patch {
        let view = self.view(key, layer);
        let steps = Steps::of(self.settings.cell);
        let mut mesh = self.mesh(key, layer, frame);
        let own = || (1..=N).flat_map(|j| (1..=N).map(move |i| at(i, j)));
        let mut top = [i32::MIN; CELLS];
        let of_sea = self.of_sea(key, layer, &view);
        let is_own = |cell: usize| view.column(cell).is_wet() && of_sea[cell / STRIDE] >> (cell % STRIDE) & 1 == 0;
        for cell in own().filter(|&cell| is_own(cell)) {
            top[cell] = steps.up(view.top[cell]);
        }

        let still = |cell: usize| view.flow[cell] == [0.0; 2] && view.foam[cell] == 0.0;
        let mut drawn = [false; CELLS];
        for cell in own() {
            if drawn[cell] || top[cell] == i32::MIN {
                continue;
            }
            // The largest part of still water around it that is as high.
            let same = |other: usize| !drawn[other] && top[other] == top[cell] && still(other);
            let (i, j) = (cell % STRIDE, cell / STRIDE);
            let (mut wide, mut long) = (1, 1);
            if still(cell) {
                let ends = |first: usize| first..=N.min(first + mesh.widest - 1);
                wide = ends(i).take_while(|&i| same(at(i, j))).count();
                long = ends(j).take_while(|&j| (i..i + wide).all(|i| same(at(i, j)))).count();
            }
            for j in j..j + long {
                drawn[at(i, j)..at(i + wide, j)].fill(true);
            }
            let over = if wide * long > 1 { OVERLAP / mesh.cell } else { 0.0 };
            let point = Point {
                height: top[cell],
                depth: top[cell] - view.floor[cell],
                ..Point::on(view.column(cell))
            }
            .now();
            let corner = |side: [usize; 2]| {
                [(i, wide, side[0]), (j, long, side[1])]
                    .map(|(first, size, end)| first as f64 - 0.5 - over + end as f64 * (size as f64 + 2.0 * over))
            };
            let corners = [[0, 0], [1, 0], [0, 1], [1, 1]].map(|side| mesh.vertex(corner(side), point));
            mesh.split(corners, [0; 4]);
        }

        for cell in own().filter(|&cell| top[cell] != i32::MIN) {
            for edge in Edge::ALL {
                let beside = edge.beyond_from(cell);
                let next = view.column(beside);
                let level = if next.is_wet() { steps.up(next.top) } else { next.floor };
                mesh.side(&view, cell, edge, top[cell], level);
            }
        }
        // Where another layer goes on beyond a face, down to it.
        if let Layer::Sheet(tile, sheet) = layer {
            self.for_each_link(tile, |end, beyond, column| {
                let cell = usize::from(end.cell);
                let edge = Edge::ALL.into_iter().find(|edge| edge.beyond_from(cell) == beyond);
                if let (true, Some(edge)) = (usize::from(end.sheet) == sheet && top[cell] != i32::MIN, edge) {
                    let level = if column.is_wet() {
                        steps.up(column.top)
                    } else {
                        column.floor
                    };
                    mesh.side(&view, cell, edge, top[cell], level);
                }
            });
        }
        mesh.patch
    }
}

impl Mesh {
    /// The side of a column of water that stands higher than what is beyond
    /// its `edge`. One that falls far whitens on its way down, and is as thick
    /// as the column; behind a mere step is all the water that is under the
    /// top beside it.
    fn side(&mut self, view: &View, cell: usize, edge: Edge, top: i32, level: i32) {
        if level >= top {
            return;
        }
        let place = [cell % STRIDE, cell / STRIDE].map(|index| index as f64);
        let out = edge.step().map(|step| f64::from(step) * 0.5);
        let along = [-out[1], out[0]];
        let column = Point::on(view.column(cell)).now();
        let falls = i64::from(top) - i64::from(level) > self.step;
        let off = if falls { OFF_THE_WALL / self.cell } else { 0.0 };
        let mut pair = |height: i32, off: f64| {
            [-1.0, 1.0].map(|side| {
                let point = Point {
                    height,
                    foam: if falls {
                        column.foam.max(whitened(metres(top - height)))
                    } else {
                        column.foam
                    },
                    depth: if falls {
                        depth(self.cell)
                    } else {
                        top - view.floor[cell]
                    },
                    ..column
                };
                let to = out.map(|part| part * (1.0 + 2.0 * off));
                self.vertex([0, 1].map(|axis| place[axis] + to[axis] + side * along[axis]), point)
            })
        };
        let (lip, foot) = (pair(top, off), pair(level, off));
        let edge = falls.then(|| pair(top, 0.0));
        self.split([lip[0], lip[1], foot[0], foot[1]], [0; 4]);
        if let Some(edge) = edge {
            self.split([edge[0], edge[1], lip[0], lip[1]], [0; 4]);
        }
    }
}
