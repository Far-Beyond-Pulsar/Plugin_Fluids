//! The free surface of the fluid as triangles, for whoever draws it.
//!
//! The corners of the triangles are the middles of the columns, where the
//! world knows the surface. A triangle that reaches a dry column goes on
//! level into higher ground, so that the shore is where the two meet, and
//! down to lower ground, so that a front ends on it.
//!
//! Where the ground drops by more than [`STEP`] the surface ends at the lip,
//! which is halfway between two columns, and a sheet falls from there. The
//! water in a cave and in front of its mouth are in two layers that meet at
//! the same halfway line.
//!
//! A square's triangles span from its columns to the next ones to the right
//! and beyond. Those to the left and nearer are its own only where no square
//! there draws them.

use std::collections::BTreeMap;

use super::World;
use crate::body::Rest;
use crate::fluid::FluidId;
use crate::kernel::{CELLS, Ints, N, STRIDE, at};
use crate::tile::{Around, Edge, LinkEnd, NONE, Tile, TileKey};
use crate::units::{SOLID, depth, metres};

/// No fluid in a column.
const DRY: i32 = i32::MIN;
/// Metres that quads of level water overlap the ones beside them, whose
/// corners do not meet theirs.
const OVERLAP: f64 = 0.02;
/// Columns' widths that the ground drops by from one to the next where water
/// falls rather than runs: steeper than about 56 degrees.
const STEP: f64 = 1.5;
/// How far a falling sheet leaves the wall for each metre it falls, and at
/// most, in columns.
const LEAVE: f64 = 0.1;
const LEAVE_MOST: f64 = 0.25;

/// The surface of one layer of fluid over one square.
#[derive(Clone, Debug, PartialEq)]
pub struct Patch {
    pub fluid: FluidId,
    /// Metres from the point the world was asked to draw around: along the
    /// ground's axes, then height. Then the depth; of a falling sheet, that
    /// of the water at its lip.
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
        let mut dry = Vec::new();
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
                    continue;
                }
                // The squares beside it know the ground there.
                for (first, row, cell) in [(x, last_j, at(across_i, j)), (y, last_i, at(i, across_j))] {
                    if let Some(Layer::Sheet(tile, sheet)) = self.beyond(key, layer, first, row) {
                        dry.push((at(i, j), tile.sheets[sheet].floor[cell]));
                        break;
                    }
                }
            }
        }
        for (cell, floor) in dry {
            view.set(cell, Column { floor, top: DRY });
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
            step: i64::from(depth(STEP * cell)),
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
        let mouths = match layer {
            Layer::Sheet(tile, sheet) => self.mouths(tile, sheet),
            Layer::Rest(_) => BTreeMap::new(),
        };
        let mut apart = [0u64; N + 1];
        for (&[j, i], across) in &mouths {
            apart[j] |= 1 << i;
            mesh.parts(&view, i, j, across);
        }
        let level = quads_within(&view.level);
        let mut left = level;
        let wet = quads_within(&view.wet);
        for j in 0..=N {
            let either = view.wet[j] | view.wet[j + 1];
            let mut any = (either | either >> 1) & QUADS;
            any &= !(level[j] | apart[j]);
            while left[j] != 0 {
                let i = left[j].trailing_zeros() as usize;
                mesh.level(&view, [i, j], largest(&mut left, i, j));
            }
            while any != 0 {
                let i = any.trailing_zeros() as usize;
                any &= any - 1;
                let own = i > 0 && j > 0 && wet[j] >> i & 1 == 1;
                if !own && view.is_drawn_elsewhere(i, j) {
                    continue;
                }
                if mesh.may_fall(&view, i, j) {
                    mesh.parts(&view, i, j, &[None; 4]);
                } else if own {
                    mesh.water(&view, i, j);
                } else {
                    mesh.shore(&view, i, j);
                }
            }
        }
        mesh.patch
    }

    /// The quads of a sheet, by row, that a link to another sheet crosses,
    /// with the columns it leads to at their corners.
    fn mouths(&self, tile: &Tile, sheet: usize) -> BTreeMap<[usize; 2], [Option<Column>; 4]> {
        let mut quads = BTreeMap::<[usize; 2], [Option<Column>; 4]>::new();
        // Along a row or across them; the quads on both sides of the face.
        let mut meet = |own: usize, other: usize, column: Column| {
            let (first, beside) = (own.min(other), if own.abs_diff(other) == 1 { STRIDE } else { 1 });
            for quad in [Some(first), first.checked_sub(beside)].into_iter().flatten() {
                let (i, j) = (quad % STRIDE, quad / STRIDE);
                if i > N || j > N {
                    continue;
                }
                if let Some(corner) = corners(i, j).iter().position(|&cell| cell == other) {
                    quads.entry([j, i]).or_default()[corner] = Some(column);
                }
            }
        };
        self.for_each_link(tile, |own, other, column| {
            if usize::from(own.sheet) == sheet {
                meet(own.cell.into(), other, column);
            }
        });
        // In the ring, the links along this square's side.
        for edge in Edge::ALL {
            let Around::Tile(slot) = tile.around[edge as usize] else {
                continue;
            };
            let meets = &tile.sheets[sheet].meets[edge as usize];
            if meets.iter().all(|&met| met == NONE) {
                continue;
            }
            let (from, to) = (edge.opposite().inside(1), edge.beyond(1));
            self.for_each_link(self.tile(slot), |own, other, column| {
                let cell = usize::from(own.cell);
                let row = if edge.is_x() { cell / STRIDE } else { cell % STRIDE };
                let along = if edge.is_x() { 1 } else { STRIDE };
                if edge.opposite().inside(row) == cell && cell.abs_diff(other) != along && meets[row - 1] == own.sheet {
                    meet(cell + to - from, other + to - from, column);
                }
            });
        }
        quads
    }

    /// Every link at a tile's columns: its end there, the cell beyond the
    /// face, which may be in the ring, and the column that it leads to.
    fn for_each_link(&self, tile: &Tile, mut visit: impl FnMut(LinkEnd, usize, Column)) {
        let column = |tile: &Tile, end: LinkEnd| {
            let cell = usize::from(end.cell);
            self.column(Layer::Sheet(tile, end.sheet.into()), cell % STRIDE, cell / STRIDE)
        };
        for link in &tile.links {
            visit(link.a, link.b.cell.into(), column(tile, link.b));
            visit(link.b, link.a.cell.into(), column(tile, link.a));
        }
        // Links to the next tiles are in the one to the right or beyond.
        for (edge, side, step) in [(Edge::Left, 0, 1), (Edge::Near, 1, STRIDE)] {
            if let Around::Tile(slot) = tile.around[edge as usize] {
                let behind = self.tile(slot);
                for link in &tile.edge_links[side] {
                    visit(link.b, usize::from(link.b.cell) - step, column(behind, link.a));
                }
            }
            if let Around::Tile(slot) = tile.around[edge.opposite() as usize] {
                let next = self.tile(slot);
                for link in &next.edge_links[side] {
                    visit(link.a, usize::from(link.a.cell) + step, column(next, link.b));
                }
            }
        }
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

impl Column {
    fn is_wet(self) -> bool {
        self.top != DRY
    }

    /// Where something falling on the column lands.
    fn level(self) -> i32 {
        if self.is_wet() { self.top } else { self.floor }
    }

    fn depth(self) -> i32 {
        if self.is_wet() { self.top - self.floor } else { 0 }
    }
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
    /// [`STEP`] in depth units.
    step: i64,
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

    /// Whether water may fall somewhere in a quad. Looks at the quad as a
    /// whole, so it can say yes where no two neighbours are that far apart.
    fn may_fall(&self, view: &View, i: usize, j: usize) -> bool {
        let (mut high, mut low) = (i32::MIN, i32::MAX);
        for cell in corners(i, j) {
            let (floor, top) = (view.floor[cell], view.top[cell]);
            if top == DRY {
                low = low.min(floor);
            } else {
                high = high.max(floor);
                low = low.min(top);
            }
        }
        i64::from(high) - i64::from(low) > self.step
    }

    fn falls(&self, from: Column, to: Column) -> bool {
        from.is_wet() && i64::from(from.floor) - i64::from(to.level()) > self.step
    }

    /// A quad in which water falls, or that two layers share: every corner
    /// has the quarter next to it. `across` are the corners in another layer,
    /// which draws them.
    fn parts(&mut self, view: &View, i: usize, j: usize, across: &[Option<Column>; 4]) {
        // Counterclockwise, each corner next to the one before.
        const PLACES: [[usize; 2]; 4] = [[0, 0], [1, 0], [1, 1], [0, 1]];
        let cells = PLACES.map(|[x, y]| at(i + x, j + y));
        let across = [across[0], across[1], across[3], across[2]];
        let columns: [Column; 4] = std::array::from_fn(|k| {
            across[k].unwrap_or(Column {
                floor: view.floor[cells[k]],
                top: view.top[cells[k]],
            })
        });
        let own = |k: usize| across[k].is_none();
        let place = |k: usize| PLACES[k].map(|side| side as f64);

        // Water that is one surface has one number.
        let mut surface_of = [0, 1, 2, 3];
        for _ in 0..2 {
            for k in 0..4 {
                let next = (k + 1) % 4;
                let (a, b) = (columns[k], columns[next]);
                if a.is_wet() && b.is_wet() && !self.falls(a, b) && !self.falls(b, a) {
                    let one = surface_of[k].min(surface_of[next]);
                    (surface_of[k], surface_of[next]) = (one, one);
                }
            }
        }
        let mean = |heights: &[Option<i32>; 4]| {
            let (sum, count) = heights
                .iter()
                .flatten()
                .fold((0, 0), |(sum, count), &height| (sum + i64::from(height), count + 1));
            (count > 0).then(|| (sum / count) as i32)
        };
        let mut middles = columns.map(Column::level);
        for surface in 0..4 {
            let within = |k: usize| columns[k].is_wet() && surface_of[k] == surface;
            let wet: [Option<i32>; 4] = std::array::from_fn(|k| within(k).then(|| columns[k].top));
            let Some(level) = mean(&wet) else { continue };
            // It goes on into higher ground, and down to lower ground.
            let heights: [Option<i32>; 4] = std::array::from_fn(|k| {
                wet[k].or_else(|| {
                    let reached = [(k + 1) % 4, (k + 3) % 4]
                        .into_iter()
                        .any(|beside| within(beside) && own(beside) && !self.falls(columns[beside], columns[k]));
                    reached.then(|| columns[k].floor.min(level))
                })
            });
            let middle = mean(&heights).expect("a surface with a wet corner");
            for k in (0..4).filter(|&k| within(k)) {
                middles[k] = middle;
            }
            let depth = |k: usize| if within(k) { columns[k].depth() } else { 0 };
            let halfway = |k: usize, other: usize| {
                let (a, b) = (columns[k], columns[other]);
                match heights[other] {
                    Some(height) if !self.falls(a, b) && !self.falls(b, a) => {
                        let height = (i64::from(heights[k].unwrap_or(height)) + i64::from(height)) / 2;
                        (height as i32, depth(k).midpoint(depth(other)))
                    }
                    _ => (heights[k].unwrap_or(level), depth(k)),
                }
            };
            let quarters: Vec<_> = (0..4)
                .filter(|&k| heights[k].is_some() && (own(k) || !within(k)))
                .map(|k| (k, halfway(k, (k + 1) % 4), halfway(k, (k + 3) % 4)))
                .collect();
            for (k, after, before) in quarters {
                let height = heights[k].expect("it is drawn");
                let [x, y] = place(k);
                let side = |other: usize| {
                    let [u, v] = place(other);
                    [i as f64 + (x + u) / 2.0, j as f64 + (y + v) / 2.0]
                };
                let corner = if within(k) {
                    self.wet(view, cells[k])
                } else {
                    self.vertex([i as f64 + x, j as f64 + y], height, 0)
                };
                let after = self.vertex(side((k + 1) % 4), after.0, after.1);
                let centre = self.vertex([i as f64 + 0.5, j as f64 + 0.5], middle, columns[k].depth());
                let before = self.vertex(side((k + 3) % 4), before.0, before.1);
                self.patch
                    .triangles
                    .extend([[corner, after, centre], [corner, centre, before]]);
            }
        }

        // What falls from each corner to those beside it.
        let away = |from: usize, to: usize| {
            let (a, b) = (place(from), place(to));
            [b[0] - a[0], b[1] - a[1]]
        };
        let falling: Vec<(usize, usize)> = (0..4)
            .flat_map(|k| [(k, (k + 1) % 4), (k, (k + 3) % 4)])
            .filter(|&(from, to)| self.falls(columns[from], columns[to]))
            .collect();
        // Where two sheets meet they leave the wall together.
        let both = falling.iter().fold([0.0f64; 2], |sum, &(from, to)| {
            let way = away(from, to);
            [0, 1].map(|axis| (sum[axis] + way[axis]).clamp(-1.0, 1.0))
        });
        for (from, to) in falling {
            if !own(from) {
                continue;
            }
            let (way, start) = (away(from, to), place(from));
            let centre = [i as f64 + 0.5, j as f64 + 0.5];
            let lip = [0, 1].map(|axis| [i, j][axis] as f64 + start[axis] + way[axis] / 2.0);
            let depth = columns[from].depth();
            let ends = [
                (lip, way, columns[from].top, columns[to].level()),
                (centre, both, middles[from], middles[to]),
            ];
            let [side, middle] = ends.map(|(place, way, top, bottom)| {
                let bottom = bottom.min(top);
                let out = (metres(top - bottom) * LEAVE / self.cell).min(LEAVE_MOST);
                let foot = [0, 1].map(|axis| place[axis] + way[axis] * out);
                [self.vertex(place, top, depth), self.vertex(foot, bottom, depth)]
            });
            // Counterclockwise from above, where the foot is in front.
            let along = [centre[0] - lip[0], centre[1] - lip[1]];
            let sheet = if way[0] * along[1] - way[1] * along[0] > 0.0 {
                [[side[0], side[1], middle[1]], [side[0], middle[1], middle[0]]]
            } else {
                [[side[0], middle[1], side[1]], [side[0], middle[0], middle[1]]]
            };
            self.patch.triangles.extend(sheet);
        }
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
