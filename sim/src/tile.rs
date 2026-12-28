//! Tiles: where the world has fluid that is not at rest in a body.
//!
//! A tile is 32 x 32 columns. A column can have several spans of open space,
//! so a tile holds one or more [`Sheet`]s, each with at most one span a column.
//! Neighbouring spans that share a sheet are stepped by the row kernels. The
//! few that do not (a cave's mouth, a fork) are joined by [`Link`]s.

use crate::fluid::FluidId;
use crate::grid::{Cell, Grid, Joint, Land};
use crate::kernel::{CELLS, Flow, Gap, Ints, N, at};
use crate::terrain::{CellRect, Columns, Span, Terrain};
use crate::units::SOLID;

/// A tile's position, in tiles.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TileKey {
    pub land: Land,
    pub x: i32,
    pub y: i32,
}

impl TileKey {
    /// The tile holding a cell.
    pub fn of(cell: Cell) -> Self {
        Self {
            land: cell.land,
            x: cell.x.div_euclid(N as i32),
            y: cell.y.div_euclid(N as i32),
        }
    }

    /// The tile holding a cell, and the column of it that it is.
    pub(crate) fn holding(cell: Cell) -> (Self, [usize; 2]) {
        let place = |index: i32| index.rem_euclid(N as i32) as usize + 1;
        (Self::of(cell), [place(cell.x), place(cell.y)])
    }

    /// The tile's first cell.
    pub fn origin(self) -> [i32; 2] {
        [self.x * N as i32, self.y * N as i32]
    }

    pub fn write(self, out: &mut Vec<u8>) {
        let parts = [self.land.number(), self.x.cast_unsigned(), self.y.cast_unsigned()];
        parts.iter().for_each(|part| out.extend(part.to_le_bytes()));
    }

    /// Reads a key and leaves what follows it in `bytes`.
    pub fn read(bytes: &mut &[u8]) -> Option<Self> {
        let mut word = || {
            let (word, rest) = bytes.split_first_chunk()?;
            *bytes = rest;
            Some(u32::from_le_bytes(*word))
        };
        Some(Self {
            land: Land::of_number(word()?)?,
            x: word()?.cast_signed(),
            y: word()?.cast_signed(),
        })
    }

    /// The tile's columns.
    pub(crate) fn cells(self) -> impl Iterator<Item = Cell> {
        let area = CellRect {
            land: self.land,
            min: self.origin(),
            size: [N as u32; 2],
        };
        area.cells()
    }

    /// The tile and the ring of columns around it.
    pub(crate) fn ringed(self) -> CellRect {
        let [x, y] = self.origin();
        CellRect {
            land: self.land,
            min: [x - 1, y - 1],
            size: [N as u32 + 2; 2],
        }
    }
}

/// A side of a tile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Left,
    Right,
    Near,
    Far,
}

impl Edge {
    pub const ALL: [Self; 4] = [Self::Left, Self::Right, Self::Near, Self::Far];

    pub fn step(self) -> [i32; 2] {
        match self {
            Self::Left => [-1, 0],
            Self::Right => [1, 0],
            Self::Near => [0, -1],
            Self::Far => [0, 1],
        }
    }

    pub fn opposite(self) -> Self {
        match self {
            Self::Left => Self::Right,
            Self::Right => Self::Left,
            Self::Near => Self::Far,
            Self::Far => Self::Near,
        }
    }

    /// The cell beyond this side of a cell.
    pub(crate) fn beyond_from(self, cell: usize) -> usize {
        cell + self.beyond(1) - self.inside(1)
    }

    /// The own column at `row` (1 to `N`) along this side.
    pub(crate) fn inside(self, row: usize) -> usize {
        match self {
            Self::Left => at(1, row),
            Self::Right => at(N, row),
            Self::Near => at(row, 1),
            Self::Far => at(row, N),
        }
    }

    /// The halo column beyond it.
    pub(crate) fn beyond(self, row: usize) -> usize {
        match self {
            Self::Left => at(0, row),
            Self::Right => at(N + 1, row),
            Self::Near => at(row, 0),
            Self::Far => at(row, N + 1),
        }
    }

    /// The face between the two, in the flux array [`Self::is_x`] names.
    pub(crate) fn face(self, row: usize) -> usize {
        match self {
            Self::Left | Self::Near => self.inside(row),
            Self::Right | Self::Far => self.beyond(row),
        }
    }

    pub(crate) fn is_x(self) -> bool {
        matches!(self, Self::Left | Self::Right)
    }

    /// A positive flux leaves the tile through this side.
    pub(crate) fn outward(self) -> i32 {
        match self {
            Self::Left | Self::Near => -1,
            Self::Right | Self::Far => 1,
        }
    }
}

/// No sheet on the other side.
pub(crate) const NONE: u8 = u8::MAX;
/// The most sheets a tile holds. Spans beyond it are taken as solid.
const MAX_SHEETS: usize = 64;

/// Another fluid mixed into a sheet: how much of each column's depth it is.
#[derive(Clone)]
pub(crate) struct Carried {
    pub fluid: FluidId,
    pub depth: Box<Ints>,
}

/// One layer of a tile: at most one span in each column.
pub struct Sheet {
    pub(crate) floor: Box<Ints>,
    pub(crate) ceiling: Box<Ints>,
    /// Everything in the column, `carried` included.
    pub(crate) depth: Box<Ints>,
    /// The fluid of what is not `carried`.
    pub(crate) fluid: FluidId,
    pub(crate) carried: Vec<Carried>,
    /// How deep solids stand in each column ([`crate::World::displace`]): the
    /// surface is that much higher than the fluid alone would reach.
    pub(crate) sunk: Option<Box<Ints>>,
    pub(crate) roofed: bool,
    /// The sheet each edge column meets in the next tile, or [`NONE`].
    pub(crate) meets: [[u8; N]; 4],
    /// Present while the tile is awake.
    pub(crate) flow: Option<Box<Flow>>,
}

impl Sheet {
    pub(crate) fn empty(fluid: FluidId) -> Self {
        Self {
            floor: Box::new([SOLID; CELLS]),
            ceiling: Box::new([SOLID; CELLS]),
            depth: Box::new([0; CELLS]),
            fluid,
            carried: Vec::new(),
            sunk: None,
            roofed: false,
            meets: [[NONE; N]; 4],
            flow: None,
        }
    }

    pub(crate) fn span(&self, cell: usize) -> Option<Span> {
        (self.floor[cell] != SOLID).then(|| Span {
            floor: self.floor[cell],
            ceiling: self.ceiling[cell],
        })
    }

    pub(crate) fn flow(&self) -> &Flow {
        self.flow.as_ref().expect("an awake sheet has a flow")
    }

    pub(crate) fn flow_mut(&mut self) -> &mut Flow {
        self.flow.as_mut().expect("an awake sheet has a flow")
    }

    /// Gives it a flow, at rest if it has none, that knows the surface as it
    /// is now.
    pub(crate) fn start(&mut self) {
        let mut flow = self.flow.take().unwrap_or_else(Flow::still);
        for (cell, surface) in flow.surface.iter_mut().enumerate() {
            *surface = self.top(cell);
        }
        self.flow = Some(flow);
    }

    /// The opening between two columns of the sheet's arrays.
    pub(crate) fn gap(&self, a: usize, b: usize) -> Gap {
        Gap::between(self.floor[a], self.ceiling[a], self.floor[b], self.ceiling[b])
    }

    /// How deep solids stand in a column.
    pub(crate) fn sunk(&self, cell: usize) -> i32 {
        self.sunk.as_ref().map_or(0, |sunk| sunk[cell])
    }

    /// The free surface of a column, or its ceiling when it is full.
    pub(crate) fn top(&self, cell: usize) -> i32 {
        self.floor[cell]
            .saturating_add(self.depth[cell] + self.sunk(cell))
            .min(self.ceiling[cell])
    }

    pub(crate) fn carried_mut(&mut self, fluid: FluidId) -> &mut Ints {
        debug_assert_ne!(fluid, self.fluid);
        let at = match self.carried.iter().position(|c| c.fluid == fluid) {
            Some(at) => at,
            None => {
                self.carried.push(Carried {
                    fluid,
                    depth: Box::new([0; CELLS]),
                });
                self.carried.len() - 1
            }
        };
        &mut self.carried[at].depth
    }

    /// Adds depth of a fluid to a column.
    pub(crate) fn pour(&mut self, cell: usize, fluid: FluidId, depth: i32) {
        if depth == 0 {
            return;
        }
        self.depth[cell] += depth;
        if fluid != self.fluid {
            self.carried_mut(fluid)[cell] += depth;
        }
    }

    /// Takes up to `depth` from a column, each fluid in proportion.
    pub(crate) fn draw(&mut self, cell: usize, depth: i32, mut taken: impl FnMut(FluidId, i32)) -> i32 {
        let mut left = i64::from(self.depth[cell]);
        let drawn = i64::from(depth).clamp(0, left);
        let mut want = drawn;
        for carried in &mut self.carried {
            let held = i64::from(carried.depth[cell]);
            let part = crate::mix::split(want, held, left);
            carried.depth[cell] -= part as i32;
            taken(carried.fluid, part as i32);
            want -= part;
            left -= held;
        }
        taken(self.fluid, want as i32);
        self.depth[cell] -= drawn as i32;
        drawn as i32
    }

    /// Takes a depth of its own from each fluid in a column that is open above,
    /// less where it holds others too, and tells what went.
    pub(crate) fn dry(&mut self, cell: usize, depth: impl Fn(FluidId) -> i32, mut taken: impl FnMut(FluidId, i32)) {
        let all = self.depth[cell];
        if all == 0 || self.top(cell) >= self.ceiling[cell] {
            return;
        }
        let share = |fluid, held: i32| {
            let part = i64::from(depth(fluid)) * i64::from(held);
            // Rounded up: the last of a fluid goes too.
            ((part + i64::from(all) - 1) / i64::from(all)).min(i64::from(held)) as i32
        };
        let mut own = all;
        for carried in &mut self.carried {
            let held = carried.depth[cell];
            own -= held;
            let part = share(carried.fluid, held);
            carried.depth[cell] -= part;
            self.depth[cell] -= part;
            taken(carried.fluid, part);
        }
        let part = share(self.fluid, own);
        self.depth[cell] -= part;
        taken(self.fluid, part);
    }

    pub(crate) fn is_dry(&self) -> bool {
        self.depth.iter().all(|&h| h == 0)
    }
}

/// One end of a [`Link`]: a sheet and a column of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LinkEnd {
    pub sheet: u8,
    pub cell: u16,
}

/// A face between spans that no pair of sheets covers.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Link {
    pub a: LinkEnd,
    pub b: LinkEnd,
    pub gap: Gap,
    pub speed: f32,
    pub flux: i32,
}

impl Link {
    fn new(a: (LinkEnd, Span), b: (LinkEnd, Span)) -> Self {
        let gap = Gap::between(a.1.floor, a.1.ceiling, b.1.floor, b.1.ceiling);
        Self {
            a: a.0,
            b: b.0,
            gap,
            speed: 0.0,
            flux: 0,
        }
    }
}

/// What lies beyond a side of a tile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Around {
    /// Nothing the world knows of: dry ground, or a body at rest.
    Ground,
    /// Another tile, by its slot.
    Tile(u32),
}

pub struct Tile {
    pub(crate) key: TileKey,
    /// The tile's place beyond each side, and how the two meet there.
    pub(crate) beside: [(TileKey, Joint); 4],
    /// How wide its columns are ([`Grid::stretch`]).
    pub(crate) stretch: [f32; 2],
    pub(crate) sheets: Vec<Sheet>,
    /// Links between two sheets of this tile.
    pub(crate) links: Vec<Link>,
    /// Links to the left and the near tile; end `a` is in that tile.
    pub(crate) edge_links: [Vec<Link>; 2],
    pub(crate) around: [Around; 4],
    /// The ground's spans in the ring around the tile, a side at a time.
    pub(crate) ring: [Columns; 4],
    pub(crate) awake: bool,
    /// Steps in a row without a flux worth stepping.
    pub(crate) quiet: u32,
    /// Steps it was no more than the swell of the endless body it is in.
    pub(crate) calm: u32,
    /// The largest flux of the last step.
    pub(crate) largest: i32,
    /// The body this tile returns to when it settles.
    pub(crate) home: Option<crate::body::BodyId>,
    /// Grows whenever the tile's fluid or ground changed.
    pub(crate) revision: u64,
}

impl Tile {
    /// A dry tile over the ground, or `None` while the ground is unknown.
    pub(crate) fn on(terrain: &dyn Terrain, grid: &Grid, key: TileKey, fluid: FluidId) -> Option<Self> {
        let mut columns = Columns::default();
        let known = grid.has(key) && terrain.columns(key.ringed(), grid.cell, &mut columns);
        known.then(|| Self::from_columns(grid, key, &columns, fluid))
    }

    fn from_columns(grid: &Grid, key: TileKey, columns: &Columns, fluid: FluidId) -> Self {
        let width = N + 2;
        assert_eq!(columns.len(), width * width, "a tile's columns and the ring around it");
        let ring = Edge::ALL.map(|edge| {
            let mut side = Columns::default();
            for row in 1..=N {
                let (i, j) = match edge {
                    Edge::Left => (0, row),
                    Edge::Right => (N + 1, row),
                    Edge::Near => (row, 0),
                    Edge::Far => (row, N + 1),
                };
                side.push(columns.column(j * width + i).iter().copied());
            }
            side
        });
        let (sheets, links) = layers(columns, fluid);
        Self {
            key,
            beside: Edge::ALL.map(|edge| grid.beyond(key, edge)),
            stretch: grid.stretch(key),
            sheets,
            links,
            edge_links: [Vec::new(), Vec::new()],
            around: [Around::Ground; 4],
            ring,
            awake: false,
            quiet: 0,
            calm: 0,
            largest: 0,
            home: None,
            revision: 0,
        }
    }

    /// Meets the ground's own spans beyond a side with no tile: the halo gets
    /// their floors and ceilings, and holds nothing.
    pub(crate) fn meet_ground(&mut self, edge: Edge) {
        self.around[edge as usize] = Around::Ground;
        if let Some(side) = edge.link_side() {
            self.edge_links[side].clear();
        }
        for sheet in &mut self.sheets {
            sheet.meets[edge as usize] = [NONE; N];
            for row in 1..=N {
                let (cell, halo) = (edge.inside(row), edge.beyond(row));
                let beyond = sheet.span(cell).and_then(|own| {
                    self.ring[edge as usize]
                        .column(row - 1)
                        .iter()
                        .find(|other| own.meets(**other))
                });
                sheet.floor[halo] = beyond.map_or(SOLID, |span| span.floor);
                sheet.ceiling[halo] = beyond.map_or(SOLID, |span| span.ceiling);
            }
        }
    }

    /// How the tile meets the one beyond a side.
    pub(crate) fn joint(&self, edge: Edge) -> Joint {
        self.beside[edge as usize].1
    }

    /// Joins two tiles, `behind` to the left of or nearer than `self`.
    /// Spans that meet are paired, each with at most one on the other side;
    /// what is left over is linked.
    pub(crate) fn join(&mut self, slot: u32, behind: &mut Self, behind_slot: u32, edge: Edge) {
        debug_assert!(matches!(edge, Edge::Left | Edge::Near));
        let joint = self.joint(edge);
        let back = joint.side;
        self.around[edge as usize] = Around::Tile(behind_slot);
        behind.around[back as usize] = Around::Tile(slot);
        for (tile, side) in [(&mut *self, edge), (&mut *behind, back)] {
            for sheet in &mut tile.sheets {
                sheet.meets[side as usize] = [NONE; N];
            }
        }
        let mut links = Vec::new();
        for row in 1..=N {
            let (own, other) = (edge.inside(row), joint.inside(row));
            for b in 0..self.sheets.len() {
                let Some(span) = self.sheets[b].span(own) else { continue };
                // Same-numbered sheets first: open ground meets open ground.
                let count = behind.sheets.len();
                let order = std::iter::once(b).chain((0..count).filter(|a| *a != b));
                for a in order.filter(|a| *a < count) {
                    let Some(beyond) = behind.sheets[a].span(other).filter(|beyond| beyond.meets(span)) else {
                        continue;
                    };
                    let (near, far) = (
                        self.sheets[b].meets[edge as usize][row - 1],
                        behind.sheets[a].meets[back as usize][joint.row(row) - 1],
                    );
                    if near == NONE && far == NONE {
                        self.sheets[b].meets[edge as usize][row - 1] = a as u8;
                        behind.sheets[a].meets[back as usize][joint.row(row) - 1] = b as u8;
                    } else {
                        links.push(Link::new(
                            (
                                LinkEnd {
                                    sheet: a as u8,
                                    cell: other as u16,
                                },
                                beyond,
                            ),
                            (
                                LinkEnd {
                                    sheet: b as u8,
                                    cell: own as u16,
                                },
                                span,
                            ),
                        ));
                    }
                }
            }
        }
        self.edge_links[edge.link_side().expect("left or near")] = links;
        halo(self, behind, edge);
        halo(behind, self, back);
    }

    /// The depth units in the tile of each fluid.
    pub(crate) fn for_each_fluid(&self, mut visit: impl FnMut(FluidId, i64)) {
        for sheet in &self.sheets {
            let mut rest: i64 = sheet.depth.iter().map(|&h| i64::from(h)).sum();
            for carried in &sheet.carried {
                let part: i64 = carried.depth.iter().map(|&h| i64::from(h)).sum();
                rest -= part;
                visit(carried.fluid, part);
            }
            visit(sheet.fluid, rest);
        }
    }

    pub(crate) fn is_dry(&self) -> bool {
        self.sheets.iter().all(Sheet::is_dry)
    }
}

impl Edge {
    /// The position in [`Tile::edge_links`] of the links across this side.
    pub(crate) fn link_side(self) -> Option<usize> {
        match self {
            Self::Left => Some(0),
            Self::Near => Some(1),
            Self::Right | Self::Far => None,
        }
    }
}

/// Copies the floors and ceilings `tile` meets across `edge` into its halo.
fn halo(tile: &mut Tile, across: &Tile, edge: Edge) {
    let joint = tile.joint(edge);
    for sheet in &mut tile.sheets {
        for row in 1..=N {
            let met = sheet.meets[edge as usize][row - 1];
            let span = across
                .sheets
                .get(usize::from(met))
                .and_then(|other| other.span(joint.inside(row)));
            sheet.floor[edge.beyond(row)] = span.map_or(SOLID, |span| span.floor);
            sheet.ceiling[edge.beyond(row)] = span.map_or(SOLID, |span| span.ceiling);
        }
    }
}

/// Sorts a tile's spans into sheets, and links the neighbours that ended up in
/// different ones.
///
/// Every column's open span goes to the first sheet. The rest are gathered by
/// following neighbours that meet, a whole cave at a time, and each gathering
/// goes to the first sheet with those columns free, so a cave under a hill
/// costs one more sheet however it winds.
fn layers(columns: &Columns, fluid: FluidId) -> (Vec<Sheet>, Vec<Link>) {
    let width = N + 2;
    let column = |cell: [usize; 2]| columns.column(cell[1] * width + cell[0]);
    let mut home: Vec<Vec<u8>> = (0..width * width).map(|_| Vec::new()).collect();
    let mut sheets = vec![Sheet::empty(fluid)];
    let put = |sheets: &mut Vec<Sheet>, sheet: usize, [i, j]: [usize; 2], span: Span| {
        let sheet = &mut sheets[sheet];
        sheet.floor[at(i, j)] = span.floor;
        sheet.ceiling[at(i, j)] = span.ceiling;
        sheet.roofed |= !span.is_open();
    };
    let own = || (1..=N).flat_map(|j| (1..=N).map(move |i| [i, j]));
    for [i, j] in own() {
        let spans = column([i, j]);
        home[j * width + i] = vec![NONE; spans.len()];
        if let Some(top) = spans.last().filter(|span| span.is_open()) {
            home[j * width + i][spans.len() - 1] = 0;
            put(&mut sheets, 0, [i, j], *top);
        }
    }
    let neighbours = |[i, j]: [usize; 2]| {
        [[i - 1, j], [i + 1, j], [i, j - 1], [i, j + 1]]
            .into_iter()
            .filter(|c| (1..=N).contains(&c[0]) && (1..=N).contains(&c[1]))
    };
    for start in own() {
        for first in 0..column(start).len() {
            if home[start[1] * width + start[0]][first] != NONE {
                continue;
            }
            let mut taken = [false; CELLS];
            taken[at(start[0], start[1])] = true;
            let mut cave = vec![(start, first)];
            let mut next = 0;
            while let Some(&(cell, index)) = cave.get(next) {
                next += 1;
                let span = column(cell)[index];
                for beside in neighbours(cell) {
                    if taken[at(beside[0], beside[1])] {
                        continue;
                    }
                    let free = (0..column(beside).len())
                        .find(|&k| home[beside[1] * width + beside[0]][k] == NONE && column(beside)[k].meets(span));
                    if let Some(k) = free {
                        taken[at(beside[0], beside[1])] = true;
                        cave.push((beside, k));
                    }
                }
            }
            let fits = |sheet: &Sheet| cave.iter().all(|([i, j], _)| sheet.floor[at(*i, *j)] == SOLID);
            let sheet = match sheets.iter().position(fits) {
                Some(sheet) => sheet,
                None if sheets.len() < MAX_SHEETS => {
                    sheets.push(Sheet::empty(fluid));
                    sheets.len() - 1
                }
                None => continue,
            };
            for (cell, index) in cave {
                home[cell[1] * width + cell[0]][index] = sheet as u8;
                put(&mut sheets, sheet, cell, column(cell)[index]);
            }
        }
    }
    let mut links = Vec::new();
    for [i, j] in own() {
        for beside in [[i + 1, j], [i, j + 1]] {
            if beside[0] > N || beside[1] > N {
                continue;
            }
            for (a, span) in column([i, j]).iter().enumerate() {
                for (b, other) in column(beside).iter().enumerate() {
                    let (from, to) = (home[j * width + i][a], home[beside[1] * width + beside[0]][b]);
                    if from != to && from != NONE && to != NONE && span.meets(*other) {
                        links.push(Link::new(
                            (
                                LinkEnd {
                                    sheet: from,
                                    cell: at(i, j) as u16,
                                },
                                *span,
                            ),
                            (
                                LinkEnd {
                                    sheet: to,
                                    cell: at(beside[0], beside[1]) as u16,
                                },
                                *other,
                            ),
                        ));
                    }
                }
            }
        }
    }
    (sheets, links)
}
