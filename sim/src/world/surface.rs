//! The free surface of the fluid as triangles, for whoever draws it.
//!
//! The corners of the triangles are the middles of the columns, where the
//! world knows the surface. A triangle that reaches a dry column goes on
//! level into higher ground, so that the shore is where the two meet, and
//! down to lower ground, so that a front ends on it.
//!
//! Where the ground drops by more than [`FALL`] the surface ends at the lip,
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
use crate::kernel::{CELLS, FALL, Floats, Ints, N, STRIDE, at};
use crate::tile::{Around, Edge, LinkEnd, NONE, Tile, TileKey};
use crate::units::{SOLID, depth, metres};

/// No fluid in a column.
const DRY: i32 = i32::MIN;
/// Metres that quads of level water overlap the ones beside them, whose
/// corners do not meet theirs.
const OVERLAP: f64 = 0.02;
/// Parts of a falling sheet from its lip to its foot.
const FALLING: usize = 4;
const GRAVITY: f64 = 9.81;
/// Metres a second at which even the slowest water leaves a lip.
const SLOWEST: f64 = 0.4;
/// Columns that a sheet's foot is in front of its lip: off the wall, and still
/// over the column it falls on.
const LEAST_OUT: f64 = 0.2;
const MOST_OUT: f64 = 0.9;
/// The foam of water as it begins to fall: streaks. Over how many metres it
/// turns white.
const STREAKED: f32 = 0.55;
const BREAKS_UP: f64 = 2.0;

/// The foam of water that has fallen some metres.
pub(super) fn whitened(fallen: f64) -> f32 {
    1.0 - (1.0 - STREAKED) * (-fallen / BREAKS_UP).exp() as f32
}

/// A corner of the surface's triangles, and how the fluid moves there.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vertex {
    /// Metres from the point the world was asked to draw around: along the
    /// ground's axes, then height.
    pub at: [f32; 3],
    /// In metres; of a falling sheet, that of the water at its lip.
    pub depth: f32,
    /// Metres a second along the ground.
    pub flow: [f32; 2],
    /// Metres the surface climbs for each metre along the ground, taken over
    /// the columns around this one: smoother than the triangles are.
    pub slope: [f32; 2],
    /// Metres a second the surface rose in the last step: that long before
    /// now it was that much lower.
    pub rise: f32,
    /// White water, 0 to 1: where it falls and lands, and where flows meet.
    pub foam: f32,
}

/// The surface of one layer of fluid over one square.
#[derive(Clone, Debug, PartialEq)]
pub struct Patch {
    pub fluid: FluidId,
    pub vertices: Vec<Vertex>,
    /// Three corners a triangle, counterclockwise from above.
    pub triangles: Vec<[u32; 3]>,
}

/// How the surface is drawn. The fluid is the same.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Style {
    /// One smooth surface through the middles of the columns, and sheets
    /// where it falls.
    #[default]
    Smooth,
    /// A block of water on every column, as high as whole steps.
    Blocks,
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
    pub fn patches(&self, key: TileKey, origin: [f64; 3], style: Style) -> Vec<Patch> {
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
            .map(|layer| match style {
                Style::Smooth => self.patch(key, layer, origin),
                Style::Blocks => self.blocks(key, layer, origin),
            })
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
                if sheet.depth[cell] == 0 {
                    return Column::dry(sheet.floor[cell]);
                }
                let (top, flow) = (sheet.top(cell), sheet.flow.as_deref());
                Column {
                    floor: sheet.floor[cell],
                    top,
                    rise: flow.map_or(0, |flow| flow.rise(cell, top, sheet.ceiling[cell])),
                    flow: flow.map_or([0.0; 2], |flow| flow.velocity(cell)),
                    foam: flow.map_or(0.0, |flow| flow.foam[cell]),
                }
            }
            Layer::Rest(rest) => {
                let level = self.level_of(rest);
                match rest.floor(i, j).filter(|&floor| floor < level) {
                    Some(floor) => Column {
                        top: level,
                        ..Column::dry(floor)
                    },
                    None => Column::dry(SOLID),
                }
            }
        }
    }

    /// How the surface climbs at a wet column of a layer, from the columns
    /// beside it, whichever squares those are in.
    fn slope(&self, key: TileKey, layer: Layer<'_>, i: usize, j: usize) -> [i32; 2] {
        let top = |edge: Edge| {
            let [x, y] = [0, 1].map(|axis| [i, j][axis].wrapping_add_signed(edge.step()[axis] as isize));
            let column = if (1..=N).contains(&x) && (1..=N).contains(&y) {
                self.column(layer, x, y)
            } else {
                let next = self.beyond(key, layer, edge, if edge.is_x() { j } else { i })?;
                let around = |k: usize| (k + N - 1) % N + 1;
                self.column(next, around(x), around(y))
            };
            Some(column.top)
        };
        let [left, right, near, far] = Edge::ALL.map(|edge| top(edge).unwrap_or(DRY));
        let own = self.column(layer, i, j).top;
        let step = self.fall();
        [climb(left, own, right, step), climb(near, own, far, step)]
    }

    /// [`FALL`] in depth units.
    fn fall(&self) -> i64 {
        i64::from(depth(FALL * self.settings.cell.metres()))
    }

    /// A layer's columns and the ring around them.
    pub(super) fn view(&self, key: TileKey, layer: Layer<'_>) -> View {
        let mut view = View {
            floor: Box::new([SOLID; CELLS]),
            top: Box::new([DRY; CELLS]),
            rise: Box::new([0; CELLS]),
            flow: Box::new([[0.0; 2]; CELLS]),
            foam: Box::new([0.0; CELLS]),
            slope: [[0; 2]; CELLS],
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
                if let Some(flow) = &sheet.flow {
                    flow.motion(&view.top, &sheet.ceiling, DRY, &mut view.rise, &mut view.flow);
                    view.foam.copy_from_slice(&flow.foam[..]);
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
            let column = self.column(next, x, y);
            view.set(at(i, j), column);
            view.drawn[at(i, j)] = true;
            if column.is_wet() && matches!((layer, next), (Layer::Sheet(..), _) | (_, Layer::Sheet(..))) {
                let beside = |k: usize| (k > N) as i32 - (k == 0) as i32;
                let key = TileKey {
                    x: key.x + beside(i),
                    y: key.y + beside(j),
                };
                view.slope[at(i, j)] = self.slope(key, next, x, y);
            }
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
            view.set(cell, Column::dry(floor));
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

    /// No triangles yet.
    pub(super) fn mesh(&self, key: TileKey, layer: Layer<'_>, origin: [f64; 3]) -> Mesh {
        let cell = self.settings.cell.metres();
        let first = key.origin();
        Mesh {
            // The middle of column (0, 0), outside the square.
            corner: [0, 1].map(|axis| (f64::from(first[axis]) - 0.5) * cell - origin[axis]),
            cell,
            step: self.fall(),
            per_second: f64::from(self.settings.steps_per_second),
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
        }
    }

    fn patch(&self, key: TileKey, layer: Layer<'_>, origin: [f64; 3]) -> Patch {
        let view = self.view(key, layer);
        let mut mesh = self.mesh(key, layer, origin);
        let wet: u32 = view.wet.iter().map(|row| row.count_ones()).sum();
        let level: u32 = view.level.iter().map(|row| row.count_ones()).sum();
        mesh.patch.vertices.reserve((wet - level) as usize);
        mesh.patch.triangles.reserve(2 * (wet - level) as usize);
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
    pub(super) fn for_each_link(&self, tile: &Tile, mut visit: impl FnMut(LinkEnd, usize, Column)) {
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
pub(super) enum Layer<'a> {
    Sheet(&'a Tile, usize),
    Rest(&'a Rest),
}

#[derive(Clone, Copy)]
pub(super) struct Column {
    pub(super) floor: i32,
    pub(super) top: i32,
    /// How much higher the surface is than before the last step.
    rise: i32,
    flow: [f32; 2],
    foam: f32,
}

/// How the surface climbs from one column to the next at `own`, from those
/// `before` and `after` it that are the same water.
fn climb(before: i32, own: i32, after: i32, step: i64) -> i32 {
    let same = |other: i32| other != DRY && i64::from(own.abs_diff(other)) <= step;
    match (same(before), same(after)) {
        (true, true) => (after - before) / 2,
        (true, false) => own - before,
        (false, true) => after - own,
        (false, false) => 0,
    }
}

impl Column {
    fn dry(floor: i32) -> Self {
        Self {
            floor,
            top: DRY,
            rise: 0,
            flow: [0.0; 2],
            foam: 0.0,
        }
    }

    pub(super) fn is_wet(self) -> bool {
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
pub(super) struct View {
    pub(super) floor: Box<Ints>,
    /// The surface, or [`DRY`].
    pub(super) top: Box<Ints>,
    rise: Box<Ints>,
    pub(super) flow: Box<[[f32; 2]; CELLS]>,
    pub(super) foam: Box<Floats>,
    /// Of the wet columns of the ring, which reaches no further.
    slope: [[i32; 2]; CELLS],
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
        self.rise[cell] = column.rise;
        self.flow[cell] = column.flow;
        self.foam[cell] = column.foam;
    }

    pub(super) fn column(&self, cell: usize) -> Column {
        Column {
            floor: self.floor[cell],
            top: self.top[cell],
            rise: self.rise[cell],
            flow: self.flow[cell],
            foam: self.foam[cell],
        }
    }

    fn slope(&self, cell: usize, step: i64) -> [i32; 2] {
        let (i, j) = (cell % STRIDE, cell / STRIDE);
        if i == 0 || j == 0 || i > N || j > N {
            return self.slope[cell];
        }
        [1, STRIDE].map(|beside| climb(self.top[cell - beside], self.top[cell], self.top[cell + beside], step))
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

pub(super) struct Mesh {
    corner: [f64; 2],
    pub(super) cell: f64,
    /// [`FALL`] in depth units.
    pub(super) step: i64,
    /// Steps.
    per_second: f64,
    height: f64,
    /// The vertex of each wet column that has one.
    shared: Box<[u32; CELLS]>,
    pub(super) patch: Patch,
}

/// A point of the surface: what a vertex tells, in the world's own units.
#[derive(Clone, Copy, Default)]
pub(super) struct Point {
    pub(super) height: i32,
    pub(super) depth: i32,
    pub(super) rise: i32,
    pub(super) flow: [f32; 2],
    pub(super) foam: f32,
}

impl Point {
    /// The top of a column, or its dry ground.
    pub(super) fn on(column: Column) -> Self {
        Self {
            height: column.level(),
            depth: column.depth(),
            rise: column.rise,
            flow: column.flow,
            foam: column.foam,
        }
    }

    /// Dry ground under a surface, or that surface where the ground is higher.
    fn shore(self, floor: i32) -> Self {
        Self {
            height: floor.min(self.height),
            depth: 0,
            rise: if floor < self.height { 0 } else { self.rise },
            ..self
        }
    }

    /// Without what a step moves it by: it does not glide.
    pub(super) fn now(self) -> Self {
        Self { rise: 0, ..self }
    }

    fn at_depth(self, depth: i32) -> Self {
        Self { depth, ..self }
    }

    fn mean(points: impl Iterator<Item = Self>) -> Option<Self> {
        let (mut sums, mut flow, mut foam, mut count) = ([0i64; 3], [0.0; 2], 0.0, 0);
        for point in points {
            for (sum, part) in sums.iter_mut().zip([point.height, point.depth, point.rise]) {
                *sum += i64::from(part);
            }
            flow = [0, 1].map(|axis| flow[axis] + point.flow[axis]);
            foam += point.foam;
            count += 1;
        }
        let [height, depth, rise] = sums.map(|sum| (sum / count.max(1)) as i32);
        (count > 0).then(|| Self {
            height,
            depth,
            rise,
            flow: flow.map(|sum| sum / count as f32),
            foam: foam / count as f32,
        })
    }
}

impl Mesh {
    /// A vertex at a place in columns.
    pub(super) fn vertex(&mut self, [i, j]: [f64; 2], level: Point) -> u32 {
        self.patch.vertices.push(Vertex {
            at: [
                (self.corner[0] + i * self.cell) as f32,
                (self.corner[1] + j * self.cell) as f32,
                (metres(level.height) - self.height) as f32,
            ],
            depth: metres(level.depth) as f32,
            flow: level.flow,
            slope: [0.0; 2],
            rise: (metres(level.rise) * self.per_second) as f32,
            foam: level.foam,
        });
        self.patch.vertices.len() as u32 - 1
    }

    /// The vertex of a wet column, one for every quad at it.
    fn wet(&mut self, view: &View, cell: usize) -> u32 {
        if self.shared[cell] == u32::MAX {
            let place = [cell % STRIDE, cell / STRIDE].map(|index| index as f64);
            let vertex = self.vertex(place, Point::on(view.column(cell)));
            let slope = view.slope(cell, self.step);
            self.patch.vertices[vertex as usize].slope = slope.map(|climb| (metres(climb) / self.cell) as f32);
            self.shared[cell] = vertex;
        }
        self.shared[cell]
    }

    /// Water at rest over `size` quads.
    fn level(&mut self, view: &View, first: [usize; 2], size: [usize; 2]) {
        let over = OVERLAP / self.cell;
        let vertices = [[0, 0], [1, 0], [0, 1], [1, 1]].map(|side: [usize; 2]| {
            let column = [0, 1].map(|axis| first[axis] + side[axis] * size[axis]);
            let place = [0, 1].map(|axis| column[axis] as f64 + if side[axis] == 0 { -over } else { over });
            self.vertex(place, Point::on(view.column(at(column[0], column[1]))))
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
        let wet = cells
            .iter()
            .map(|&cell| view.column(cell))
            .filter(|column| column.is_wet());
        let surface = Point::mean(wet.map(Point::on)).expect("a wet corner");
        let mut tops = [surface.height; 4];
        let vertices = [0, 1, 2, 3].map(|corner| {
            let cell = cells[corner];
            if view.top[cell] == DRY {
                let end = surface.shore(view.floor[cell]);
                tops[corner] = end.height;
                let place = [i + corner % 2, j + corner / 2].map(|index| index as f64);
                self.vertex(place, end)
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
        let columns: [Column; 4] = std::array::from_fn(|k| across[k].unwrap_or(view.column(cells[k])));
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
        let mean = |points: &[Option<Point>; 4]| Point::mean(points.iter().flatten().copied());
        let mut middles = columns.map(Point::on);
        for surface in 0..4 {
            let within = |k: usize| columns[k].is_wet() && surface_of[k] == surface;
            let wet: [Option<Point>; 4] = std::array::from_fn(|k| within(k).then(|| Point::on(columns[k])));
            let Some(level) = mean(&wet) else { continue };
            // It goes on into higher ground, and down to lower ground.
            let points: [Option<Point>; 4] = std::array::from_fn(|k| {
                wet[k].or_else(|| {
                    let reached = [(k + 1) % 4, (k + 3) % 4]
                        .into_iter()
                        .any(|beside| within(beside) && own(beside) && !self.falls(columns[beside], columns[k]));
                    reached.then(|| level.shore(columns[k].floor))
                })
            });
            let middle = mean(&points).expect("a surface with a wet corner");
            for k in (0..4).filter(|&k| within(k)) {
                middles[k] = middle;
            }
            let halfway = |k: usize, other: usize| {
                let (a, b) = (columns[k], columns[other]);
                let own = points[k].unwrap_or(level);
                match points[other] {
                    Some(point) if !self.falls(a, b) && !self.falls(b, a) => {
                        Point::mean([own, point].into_iter()).expect("two points")
                    }
                    _ => own,
                }
            };
            let quarters: Vec<_> = (0..4)
                .filter(|&k| points[k].is_some() && (own(k) || !within(k)))
                .map(|k| (k, halfway(k, (k + 1) % 4), halfway(k, (k + 3) % 4)))
                .collect();
            for (k, after, before) in quarters {
                let point = points[k].expect("it is drawn");
                let [x, y] = place(k);
                let side = |other: usize| {
                    let [u, v] = place(other);
                    [i as f64 + (x + u) / 2.0, j as f64 + (y + v) / 2.0]
                };
                let corner = if within(k) {
                    self.wet(view, cells[k])
                } else {
                    self.vertex([i as f64 + x, j as f64 + y], point)
                };
                let after = self.vertex(side((k + 1) % 4), after);
                let centre = self.vertex([i as f64 + 0.5, j as f64 + 0.5], middle.at_depth(columns[k].depth()));
                let before = self.vertex(side((k + 3) % 4), before);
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
        let alone = falling.len() == 1;
        for (from, to) in falling {
            if !own(from) {
                continue;
            }
            let (way, start) = (away(from, to), place(from));
            let centre = [i as f64 + 0.5, j as f64 + 0.5];
            let lip = [0, 1].map(|axis| [i, j][axis] as f64 + start[axis] + way[axis] / 2.0);
            let depth = columns[from].depth();
            let side = self.fallen(lip, way, Point::on(columns[from]), Point::on(columns[to]));
            let middle = self.fallen(centre, both, middles[from].at_depth(depth), middles[to]);
            // Counterclockwise from above, where the foot is in front.
            let along = [centre[0] - lip[0], centre[1] - lip[1]];
            let forward = way[0] * along[1] - way[1] * along[0] > 0.0;
            let mut strip = |a: &[u32], b: &[u32]| {
                for (a, b) in a.windows(2).zip(b.windows(2)) {
                    self.patch.triangles.extend(if forward {
                        [[a[0], a[1], b[1]], [a[0], b[1], b[0]]]
                    } else {
                        [[a[0], b[1], a[1]], [a[0], b[0], b[1]]]
                    });
                }
            };
            let ([front, back], [middle_front, middle_back]) = (&side, &middle);
            strip(front, middle_front);
            strip(back, middle_back);
            // Beside it nothing falls: its own side shows.
            if alone {
                strip(middle_front, middle_back);
            }
        }
    }

    /// The edges of a sheet that falls from `top` to `bottom` at a place, in
    /// front and behind. Water leaves the lip as fast as it ran there and as
    /// thick as it is deep, and grows thinner as it falls faster.
    fn fallen(&mut self, place: [f64; 2], way: [f64; 2], top: Point, bottom: Point) -> [[u32; FALLING + 1]; 2] {
        let bottom = if bottom.height < top.height { bottom } else { top };
        let drop = metres(top.height - bottom.height);
        let speed = (f64::from(top.flow[0]) * way[0] + f64::from(top.flow[1]) * way[1]).max(SLOWEST);
        let out = (speed * (2.0 * drop / GRAVITY).sqrt()).clamp(self.cell * LEAST_OUT, self.cell * MOST_OUT);
        let thickness = metres(top.depth);
        let mut edges = [[0; FALLING + 1]; 2];
        for part in 0..=FALLING {
            // By time: an arc that bends most at the lip.
            let time = part as f64 / FALLING as f64;
            let (fallen, gone) = (drop * time * time, out * time);
            let thin = thickness * speed / (speed * speed + 2.0 * GRAVITY * fallen).sqrt();
            // Behind, it leaves the ground at the lip.
            let under = thickness * (1.0 - time).powi(2);
            let behind = (thin * (1.0 - (1.0 - time).powi(2))).min(gone);
            let mix = |a: f32, b: f32| a + (b - a) * time as f32;
            let vertex = Vertex {
                at: [0.0, 0.0, (metres(top.height) - self.height - fallen) as f32],
                depth: thin as f32,
                flow: way.map(|along| (along * speed) as f32),
                slope: way.map(|along| (-2.0 * drop * time / out * along) as f32),
                rise: (mix(metres(top.rise) as f32, metres(bottom.rise) as f32) * self.per_second as f32),
                foam: top.foam.max(whitened(fallen)),
            };
            for (edge, (back, down)) in edges.iter_mut().zip([(0.0, 0.0), (behind, under)]) {
                let [x, y] = [0, 1].map(|axis| self.corner[axis] + place[axis] * self.cell + way[axis] * (gone - back));
                edge[part] = self.patch.vertices.len() as u32;
                let height = (vertex.at[2] - down as f32).max((metres(bottom.height) - self.height) as f32);
                self.patch.vertices.push(Vertex {
                    at: [x as f32, y as f32, height],
                    ..vertex
                });
            }
        }
        edges
    }

    /// Two triangles, along the diagonal that bends less.
    pub(super) fn split(&mut self, [a, b, c, d]: [u32; 4], tops: [i32; 4]) {
        let triangles = if tops[0].abs_diff(tops[3]) <= tops[1].abs_diff(tops[2]) {
            [[a, b, d], [a, d, c]]
        } else {
            [[a, b, c], [b, d, c]]
        };
        self.patch.triangles.extend(triangles);
    }
}
