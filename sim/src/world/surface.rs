//! The free surface of the fluid as triangles, for whoever draws it.
//!
//! The corners of the triangles are the middles of the columns, where the
//! world knows the surface. A triangle that reaches a dry column goes on
//! level into higher ground, so that the shore is where the two meet, and
//! down to lower ground, so that a front ends on it.
//!
//! A square's triangles span from its columns to the next ones to the right
//! and beyond. Those to the left and nearer are its own only where no square
//! there draws them.

use super::World;
use crate::body::Rest;
use crate::fluid::FluidId;
use crate::kernel::{CELLS, Ints, N, STRIDE, at};
use crate::tile::{Around, Edge, NONE, Tile, TileKey};
use crate::units::{SOLID, metres};

/// No fluid in a column.
const DRY: i32 = i32::MIN;
/// Metres that quads of level water overlap the ones beside them, whose
/// corners do not meet theirs.
const OVERLAP: f64 = 0.02;

/// The surface of one layer of fluid over one square.
#[derive(Clone, Debug, PartialEq)]
pub struct Patch {
    pub fluid: FluidId,
    /// Metres from the point the world was asked to draw around: along the
    /// ground's axes, then height. Then the depth.
    pub vertices: Vec<[f32; 4]>,
    /// Three corners a triangle, counterclockwise from above.
    pub triangles: Vec<[u32; 3]>,
}

/// What a square's patches were made from: the same while they are.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stamp([u64; 9]);

impl World {
    /// The squares with fluid in them.
    pub fn squares_in_use(&self) -> impl Iterator<Item = TileKey> + '_ {
        self.by_key.keys().chain(self.rests.keys()).copied()
    }

    pub fn stamp(&self, key: TileKey) -> Stamp {
        Stamp(std::array::from_fn(|index| {
            let key = TileKey {
                x: key.x + index as i32 % 3 - 1,
                y: key.y + index as i32 / 3 - 1,
            };
            if let Some(&slot) = self.by_key.get(&key) {
                self.tile(slot).revision
            } else if let Some(rest) = self.rests.get(&key) {
                rest.made << 32 | u64::from(self.level_of(rest) as u32)
            } else {
                0
            }
        }))
    }

    /// The surface in a square, around the point `origin`.
    pub fn patches(&self, key: TileKey, origin: [f64; 3]) -> Vec<Patch> {
        // A dry layer too: it draws the shores of the squares after it.
        let layers: Vec<_> = match self.by_key.get(&key) {
            Some(&slot) => {
                let tile = self.tile(slot);
                (0..tile.sheets.len()).map(|sheet| Layer::Sheet(tile, sheet)).collect()
            }
            None => self.rests.get(&key).map(Layer::Rest).into_iter().collect(),
        };
        layers
            .into_iter()
            .map(|layer| self.patch(key, layer, origin))
            .filter(|patch| !patch.triangles.is_empty())
            .collect()
    }

    fn level_of(&self, rest: &Rest) -> i32 {
        self.body(rest.body).map_or(DRY, |body| body.level)
    }

    /// What `layer` of the square at `key` goes on as beyond `edge`.
    fn beyond<'a>(&'a self, key: TileKey, layer: Layer<'a>, edge: Edge, row: usize) -> Option<Layer<'a>> {
        let next = key.neighbour(edge);
        match layer {
            Layer::Sheet(tile, sheet) => match tile.around[edge as usize] {
                Around::Tile(slot) => {
                    let met = tile.sheets[sheet].meets[edge as usize][row - 1];
                    (met != NONE).then(|| Layer::Sheet(self.tile(slot), usize::from(met)))
                }
                // Only open water rests, and it is in the first sheet.
                Around::Ground if sheet == 0 => self.rests.get(&next).map(Layer::Rest),
                Around::Ground => None,
            },
            Layer::Rest(_) => match self.by_key.get(&next) {
                Some(&slot) => Some(Layer::Sheet(self.tile(slot), 0)),
                None => self.rests.get(&next).map(Layer::Rest),
            },
        }
    }

    fn column(&self, layer: Layer<'_>, i: usize, j: usize) -> Column {
        match layer {
            Layer::Sheet(tile, sheet) => {
                let (sheet, cell) = (&tile.sheets[sheet], at(i, j));
                Column {
                    floor: sheet.floor[cell],
                    top: if sheet.depth[cell] > 0 { sheet.top(cell) } else { DRY },
                }
            }
            Layer::Rest(rest) => {
                let level = self.level_of(rest);
                match rest.floor(i, j).filter(|&floor| floor < level) {
                    Some(floor) => Column { floor, top: level },
                    None => Column { floor: SOLID, top: DRY },
                }
            }
        }
    }

    /// A layer's columns and the ring around them.
    fn view(&self, key: TileKey, layer: Layer<'_>) -> View {
        let mut view = View {
            floor: Box::new([SOLID; CELLS]),
            top: Box::new([DRY; CELLS]),
            wet: [0; N + 2],
            level: [0; N + 2],
            drawn: Box::new([false; CELLS]),
        };
        match layer {
            Layer::Sheet(tile, sheet) => {
                let sheet = &tile.sheets[sheet];
                // With the ground around it, where no square is.
                view.floor.copy_from_slice(&sheet.floor[..]);
                let columns = sheet.depth.iter().zip(&sheet.floor[..]).zip(&sheet.ceiling[..]);
                for (top, ((&depth, &floor), &ceiling)) in view.top.iter_mut().zip(columns) {
                    let surface = floor.saturating_add(depth).min(ceiling);
                    *top = if depth > 0 { surface } else { DRY };
                }
            }
            Layer::Rest(_) => {
                for (i, j) in (1..=N).flat_map(|j| (1..=N).map(move |i| (i, j))) {
                    view.set(at(i, j), self.column(layer, i, j));
                }
                view.level[1..=N].fill(((1 << N) - 1) << 1);
            }
        }
        let mut ring = |[i, j]: [usize; 2], next: Layer<'_>, [x, y]: [usize; 2]| {
            view.set(at(i, j), self.column(next, x, y));
            view.drawn[at(i, j)] = true;
            if let (Layer::Rest(own), Layer::Rest(next)) = (layer, next)
                && own.body == next.body
            {
                view.level[j] |= 1 << i;
            }
        };
        const END: usize = N + 1;
        for row in 1..=N {
            for (edge, own, across) in [
                (Edge::Left, [0, row], [N, row]),
                (Edge::Right, [END, row], [1, row]),
                (Edge::Near, [row, 0], [row, N]),
                (Edge::Far, [row, END], [row, 1]),
            ] {
                if let Some(next) = self.beyond(key, layer, edge, row) {
                    ring(own, next, across);
                }
            }
        }
        for (x, i, across_i) in [(Edge::Left, 0, N), (Edge::Right, END, 1)] {
            for (y, j, across_j) in [(Edge::Near, 0, N), (Edge::Far, END, 1)] {
                let around = |first: Edge, row: usize, then: Edge, along: usize| {
                    let side = self.beyond(key, layer, first, row)?;
                    self.beyond(key.neighbour(first), side, then, along)
                };
                let (last_i, last_j) = (i.clamp(1, N), j.clamp(1, N));
                if let Some(next) = around(x, last_j, y, across_i).or_else(|| around(y, last_i, x, across_j)) {
                    ring([i, j], next, [across_i, across_j]);
                }
            }
        }
        for j in 0..N + 2 {
            let row = &view.top[at(0, j)..=at(END, j)];
            view.wet[j] = (0..)
                .zip(row)
                .fold(0, |bits, (i, &top)| bits | u64::from(top != DRY) << i);
            view.level[j] &= view.wet[j];
        }
        view
    }

    fn patch(&self, key: TileKey, layer: Layer<'_>, origin: [f64; 3]) -> Patch {
        let view = self.view(key, layer);
        let cell = self.settings.cell.metres();
        let first = key.origin();
        let mut mesh = Mesh {
            // The middle of column (0, 0), outside the square.
            corner: [0, 1].map(|axis| (f64::from(first[axis]) - 0.5) * cell - origin[axis]),
            cell,
            height: origin[2],
            shared: Box::new([u32::MAX; CELLS]),
            patch: Patch {
                fluid: match layer {
                    Layer::Sheet(tile, sheet) => tile.sheets[sheet].fluid,
                    Layer::Rest(rest) => self
                        .body(rest.body)
                        .map_or(FluidId(0), |body| body.contents.main().unwrap_or(body.spec.fluid)),
                },
                vertices: Vec::new(),
                triangles: Vec::new(),
            },
        };
        let level = quads_within(&view.level);
        let mut left = level;
        let wet = quads_within(&view.wet);
        for j in 0..=N {
            let either = view.wet[j] | view.wet[j + 1];
            let mut any = (either | either >> 1) & QUADS;
            any &= !level[j];
            while left[j] != 0 {
                let i = left[j].trailing_zeros() as usize;
                mesh.level(&view, [i, j], largest(&mut left, i, j));
            }
            while any != 0 {
                let i = any.trailing_zeros() as usize;
                any &= any - 1;
                if i > 0 && j > 0 && wet[j] >> i & 1 == 1 {
                    mesh.water(&view, i, j);
                } else if !view.is_drawn_elsewhere(i, j) {
                    mesh.shore(&view, i, j);
                }
            }
        }
        mesh.patch
    }
}

/// The quads of a row, a bit each: from the ring's first column to the last
/// of the square's own.
const QUADS: u64 = (1 << (N + 1)) - 1;

/// The square's own quads whose four corners are all among `columns`.
fn quads_within(columns: &[u64; N + 2]) -> [u64; N + 1] {
    std::array::from_fn(|j| {
        let both = columns[j] & columns[j + 1];
        if j == 0 { 0 } else { both & both >> 1 & QUADS & !1 }
    })
}

/// Fluid that a square draws as one sheet of triangles.
#[derive(Clone, Copy)]
enum Layer<'a> {
    Sheet(&'a Tile, usize),
    Rest(&'a Rest),
}

#[derive(Clone, Copy)]
struct Column {
    floor: i32,
    top: i32,
}

/// A square's own columns and the ring around them.
struct View {
    floor: Box<Ints>,
    /// The surface, or [`DRY`].
    top: Box<Ints>,
    /// One bit a column, a row a word.
    wet: [u64; N + 2],
    /// The wet columns at rest in the square's own body, the same way.
    level: [u64; N + 2],
    /// Columns of the ring that are in another square.
    drawn: Box<[bool; CELLS]>,
}

/// The columns at the corners of the quad from `(i, j)`.
fn corners(i: usize, j: usize) -> [usize; 4] {
    [at(i, j), at(i + 1, j), at(i, j + 1), at(i + 1, j + 1)]
}

impl View {
    fn set(&mut self, cell: usize, column: Column) {
        self.floor[cell] = column.floor;
        self.top[cell] = column.top;
    }

    /// Whether the quad from `(i, j)` is another square's. The first of the
    /// squares at its corners has it, nearer ones first and then left ones.
    fn is_drawn_elsewhere(&self, i: usize, j: usize) -> bool {
        let [near_left, near_right, far_left, _] = corners(i, j);
        match (i, j) {
            (0, 0) => self.drawn[near_left] || self.drawn[near_right] || self.drawn[far_left],
            (_, 0) => self.drawn[near_left] || self.drawn[near_right],
            (0, N) => self.drawn[near_left],
            (0, _) => self.drawn[near_left] || self.drawn[far_left],
            _ => false,
        }
    }
}

/// Takes the largest rectangle of set bits from `(i, j)` on, widest first,
/// and returns its size.
fn largest(rows: &mut [u64; N + 1], i: usize, j: usize) -> [usize; 2] {
    let width = (rows[j] >> i).trailing_ones() as usize;
    let bits = ((1u64 << width) - 1) << i;
    let height = rows[j..].iter().take_while(|&&row| row & bits == bits).count();
    for row in &mut rows[j..j + height] {
        *row &= !bits;
    }
    [width, height]
}

struct Mesh {
    corner: [f64; 2],
    cell: f64,
    height: f64,
    /// The vertex of each wet column that has one.
    shared: Box<[u32; CELLS]>,
    patch: Patch,
}

impl Mesh {
    /// A vertex at a place in columns.
    fn vertex(&mut self, [i, j]: [f64; 2], top: i32, depth: i32) -> u32 {
        self.patch.vertices.push([
            (self.corner[0] + i * self.cell) as f32,
            (self.corner[1] + j * self.cell) as f32,
            (metres(top) - self.height) as f32,
            metres(depth) as f32,
        ]);
        self.patch.vertices.len() as u32 - 1
    }

    /// The vertex of a wet column, one for every quad at it.
    fn wet(&mut self, view: &View, cell: usize) -> u32 {
        if self.shared[cell] == u32::MAX {
            let place = [cell % STRIDE, cell / STRIDE].map(|index| index as f64);
            self.shared[cell] = self.vertex(place, view.top[cell], view.top[cell] - view.floor[cell]);
        }
        self.shared[cell]
    }

    /// Water at rest over `size` quads.
    fn level(&mut self, view: &View, first: [usize; 2], size: [usize; 2]) {
        let over = OVERLAP / self.cell;
        let vertices = [[0, 0], [1, 0], [0, 1], [1, 1]].map(|side: [usize; 2]| {
            let column = [0, 1].map(|axis| first[axis] + side[axis] * size[axis]);
            let place = [0, 1].map(|axis| column[axis] as f64 + if side[axis] == 0 { -over } else { over });
            let cell = at(column[0], column[1]);
            self.vertex(place, view.top[cell], view.top[cell] - view.floor[cell])
        });
        self.split(vertices, [0; 4]);
    }

    /// A quad with fluid at every corner.
    fn water(&mut self, view: &View, i: usize, j: usize) {
        let cells = corners(i, j);
        let vertices = cells.map(|cell| self.wet(view, cell));
        self.split(vertices, cells.map(|cell| view.top[cell]));
    }

    /// A quad with fluid at some corners: level into higher ground, and down
    /// to lower.
    fn shore(&mut self, view: &View, i: usize, j: usize) {
        let cells = corners(i, j);
        let wet = || cells.iter().map(|&cell| view.top[cell]).filter(|&top| top != DRY);
        let surface = (wet().map(i64::from).sum::<i64>() / wet().count() as i64) as i32;
        let mut tops = [surface; 4];
        let vertices = [0, 1, 2, 3].map(|corner| {
            let cell = cells[corner];
            if view.top[cell] == DRY {
                tops[corner] = view.floor[cell].min(surface);
                let place = [i + corner % 2, j + corner / 2].map(|index| index as f64);
                self.vertex(place, tops[corner], 0)
            } else {
                tops[corner] = view.top[cell];
                self.wet(view, cell)
            }
        });
        self.split(vertices, tops);
    }

    /// Two triangles, along the diagonal that bends less.
    fn split(&mut self, [a, b, c, d]: [u32; 4], tops: [i32; 4]) {
        let triangles = if tops[0].abs_diff(tops[3]) <= tops[1].abs_diff(tops[2]) {
            [[a, b, d], [a, d, c]]
        } else {
            [[a, b, c], [b, d, c]]
        };
        self.patch.triangles.extend(triangles);
    }
}
