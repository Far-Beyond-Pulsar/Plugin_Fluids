//! What a brick of air has room for: which of its cells are open, into how
//! many parts walls cut each, and through what the parts meet.
//!
//! A cell is a metre wide, and a wall is thinner than that. So a cell is cut
//! into 4 x 4 x 4 smaller ones, a bit each, and the open bits that hang
//! together are a [`Pocket`]. Two rooms with a wall between them share cells
//! and no pocket, and a hole a quarter of a metre wide is one that gas goes
//! through as slowly as it should.

use crate::grid::{Grid, Land};
use crate::kernel::N;
use crate::terrain::{Block, CellRect, Columns, Pane, Terrain};
use crate::tile::{Edge, TileKey};
use crate::units::{CellSize, depth};

/// Cells along a side of a brick.
pub const CELLS: usize = 8;
/// Smaller cells along a side of a cell.
const PARTS: usize = 4;
/// Metres of a smaller cell: the columns bricks are read with.
pub const PART: f64 = 0.25;
pub const COLUMN: CellSize = CellSize::Quarter;
/// Metres of a brick.
pub const BRICK: f64 = CELLS as f64;
/// An open part of a cell with fewer bits is a crack, and filled in.
const LEAST: u32 = 2;

const _: () = assert!(CELLS * PARTS == N, "a brick stands on a square of its own columns");

/// Where a brick is: the square of quarter metre columns it stands on, and
/// how many bricks over height zero.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BrickKey {
    pub square: TileKey,
    pub floor: i32,
}

/// The six ways out of a cell: the four sides, then up and down.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Way {
    Side(Edge),
    Up,
    Down,
}

impl Way {
    pub const ALL: [Self; 6] = [
        Self::Side(Edge::Left),
        Self::Side(Edge::Right),
        Self::Side(Edge::Near),
        Self::Side(Edge::Far),
        Self::Down,
        Self::Up,
    ];

    /// Its place in [`Self::ALL`]. The one after an even place is across.
    pub fn index(self) -> usize {
        match self {
            Self::Side(Edge::Left) => 0,
            Self::Side(Edge::Right) => 1,
            Self::Side(Edge::Near) => 2,
            Self::Side(Edge::Far) => 3,
            Self::Down => 4,
            Self::Up => 5,
        }
    }

    pub fn axis(self) -> usize {
        self.index() / 2
    }

    /// Whether what goes this way goes along the axis: each face is that of
    /// the cell it is this way out of.
    pub fn is_ahead(self) -> bool {
        self.index() % 2 == 1
    }

    pub fn across(self) -> Self {
        Self::ALL[self.index() ^ 1]
    }

    /// The cell beside `cell` of the same brick, if it is in it.
    pub fn from(self, cell: usize) -> Option<usize> {
        let step = [1, CELLS, CELLS * CELLS][self.axis()];
        let place = cell / step % CELLS;
        match self.is_ahead() {
            true => (place + 1 < CELLS).then_some(cell + step),
            false => (place > 0).then(|| cell - step),
        }
    }

    /// The bits of a pocket on this side of its cell, as 4 x 4: along the
    /// side and up, or along both axes.
    pub fn face(self, bits: u64) -> u16 {
        let along = |first: usize, step: usize| {
            (0..PARTS).fold(0u16, |face, z| {
                (0..PARTS).fold(face, |face, along| {
                    let bit = first + step * along + PARTS * PARTS * z;
                    face | ((bits >> bit & 1) as u16) << (along + PARTS * z)
                })
            })
        };
        match self {
            Self::Side(Edge::Left) => along(0, PARTS),
            Self::Side(Edge::Right) => along(PARTS - 1, PARTS),
            Self::Side(Edge::Near) => along(0, 1),
            Self::Side(Edge::Far) => along(PARTS * (PARTS - 1), 1),
            Self::Down => bits as u16,
            Self::Up => (bits >> 48) as u16,
        }
    }
}

/// A side's face with its rows the other way round.
pub(super) fn turned(face: u16) -> u16 {
    (0..PARTS * PARTS).fold(0, |out, bit| {
        let (along, up) = (bit % PARTS, bit / PARTS);
        out | (face >> bit & 1) << (PARTS - 1 - along + PARTS * up)
    })
}

/// An open part of a cell that hangs together.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Pocket {
    pub cell: u16,
    pub bits: u64,
}

impl Pocket {
    /// Where the lowest corner of its middle smaller cell is, in metres from
    /// the brick's.
    pub fn middle(self) -> [f32; 3] {
        let cell = usize::from(self.cell);
        let corner = [cell % CELLS, cell / CELLS % CELLS, cell / CELLS / CELLS];
        let mut sum = [0u32; 3];
        for bit in (0..64).filter(|bit| self.bits >> bit & 1 == 1) {
            [0, 2, 4]
                .iter()
                .zip(&mut sum)
                .for_each(|(shift, sum)| *sum += bit >> shift & 3);
        }
        let count = self.bits.count_ones() as f32;
        [0, 1, 2].map(|k| corner[k] as f32 + sum[k] as f32 / count * PART as f32)
    }

    /// Cubic metres of it.
    pub fn volume(self) -> f32 {
        self.bits.count_ones() as f32 / 64.0
    }

    /// The narrowest it is across an axis, in bits. A hole in a wall inside
    /// of a cell is that wide.
    pub fn throat(self, axis: usize) -> u32 {
        let (layer, step) = match axis {
            0 => (0x1111_1111_1111_1111u64, 1),
            1 => (0x000f_000f_000f_000f, 4),
            _ => (0xffff, 16),
        };
        let wide = (0..PARTS).map(|index| (self.bits & layer << (index * step)).count_ones());
        wide.min().unwrap_or(0)
    }
}

/// The open space of a brick.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Shape {
    /// By cell, x fastest, then y.
    pub pockets: Vec<Pocket>,
    /// Where each cell's pockets start, and their end.
    first: Vec<u16>,
    /// Of each pocket, whether nothing solid is over most of it.
    sky: Vec<bool>,
}

impl Shape {
    /// What is open in a brick, less what moves and stands there (`doors`).
    /// None while the ground there is not known.
    pub fn read(terrain: &dyn Terrain, key: BrickKey, doors: &[Door]) -> Option<Self> {
        let area = CellRect {
            land: key.square.land,
            min: key.square.origin(),
            size: [N as u32; 2],
        };
        let mut solids = Columns::default();
        if !terrain.solids(area, COLUMN, &mut solids) {
            return None;
        }
        let mut open = [u64::MAX; CELLS * CELLS * CELLS];
        // Which of a cell's columns something solid is over, a bit each.
        let mut roofed = [0u16; CELLS * CELLS * CELLS];
        let bottom = i64::from(key.floor) * N as i64;
        for column in 0..N * N {
            let (i, j) = (column % N, column / N);
            let mut top = i64::MIN;
            for span in solids.column(column) {
                let [low, high] = heights(span.floor, span.ceiling).map(|part| part - bottom);
                top = top.max(high);
                for part in low.max(0)..high.min(N as i64) {
                    shut(&mut open, [i, j, part as usize]);
                }
            }
            let under = j / PARTS * CELLS + i / PARTS;
            for layer in 0..CELLS {
                let middle = (layer * PARTS + PARTS / 2) as i64;
                if top > middle {
                    roofed[layer * CELLS * CELLS + under] |= 1 << (j % PARTS * PARTS + i % PARTS);
                }
            }
        }
        let block = block(key);
        let mut panes = Vec::new();
        terrain.panes(&block, PART, &mut panes);
        for door in doors.iter().filter(|door| door.meets(&block)) {
            panes.push(door.pane());
            door.fill(&block, |part| shut(&mut open, part));
        }
        for pane in &panes {
            cut(pane, &block, |part| shut(&mut open, part));
        }
        Some(Self::of(&open, &roofed))
    }

    fn of(open: &[u64; CELLS * CELLS * CELLS], roofed: &[u16; CELLS * CELLS * CELLS]) -> Self {
        let (mut pockets, mut first, mut sky) = (Vec::new(), vec![0], Vec::new());
        for ((cell, &bits), roofed) in (0u16..).zip(open).zip(roofed) {
            let mut left = bits;
            while left != 0 {
                let bits = together(left);
                left &= !bits;
                if bits.count_ones() >= LEAST {
                    pockets.push(Pocket { cell, bits });
                    // A wall between a room and the street is in one cell
                    // with both.
                    let over = (0..PARTS).fold(0, |all, layer| all | (bits >> (layer * 16)) as u16);
                    sky.push((over & roofed).count_ones() * 2 <= over.count_ones());
                }
            }
            first.push(pockets.len() as u16);
        }
        Self { pockets, first, sky }
    }

    /// The pockets of a cell.
    pub fn of_cell(&self, cell: usize) -> std::ops::Range<usize> {
        usize::from(self.first[cell])..usize::from(self.first[cell + 1])
    }

    /// Whether nothing solid is over a pocket.
    pub fn is_under_sky(&self, pocket: usize) -> bool {
        self.sky[pocket]
    }

    /// Whether nothing solid is over most of what is open in the brick.
    pub fn is_open(&self) -> bool {
        self.sky.iter().filter(|sky| **sky).count() * 2 > self.sky.len()
    }

    /// Whether there is nothing solid in it, or over it.
    pub fn is_free(&self) -> bool {
        self.pockets.len() == CELLS * CELLS * CELLS
            && self.pockets.iter().all(|pocket| pocket.bits == u64::MAX)
            && self.sky.iter().all(|sky| *sky)
    }

    /// The pocket of a cell that holds a bit of it, else its largest.
    pub fn pocket_at(&self, cell: usize, bit: usize) -> Option<usize> {
        let mut all = self.of_cell(cell);
        let holding = all.clone().find(|&index| self.pockets[index].bits >> bit & 1 == 1);
        holding.or_else(|| {
            all.next()?;
            let bits = |index: &usize| self.pockets[*index].bits.count_ones();
            self.of_cell(cell).max_by_key(bits)
        })
    }
}

/// The smaller cells whose middles are between two heights, from the first to
/// the end. What is thinner than one of them fills the one it is in.
fn heights(low: i32, high: i32) -> [i64; 2] {
    let part = i64::from(depth(PART));
    let above = |height: i64| (height - part / 2 + part - 1).div_euclid(part);
    let [low, high] = [low, high].map(i64::from);
    let [first, end] = [low, high].map(above);
    if first == end {
        let middle = ((low + high) / 2).div_euclid(part);
        return [middle, middle + 1];
    }
    [first, end]
}

fn shut(open: &mut [u64], part: [usize; 3]) {
    let [x, y, z] = part.map(|index| index / PARTS);
    let [i, j, k] = part.map(|index| index % PARTS);
    open[(z * CELLS + y) * CELLS + x] &= !(1 << (i + PARTS * (j + PARTS * k)));
}

/// The bits that hang together with the lowest one.
fn together(bits: u64) -> u64 {
    let mut found = bits.isolate_lowest_one();
    loop {
        let x = (found & 0x7777_7777_7777_7777) << 1 | (found & 0xeeee_eeee_eeee_eeee) >> 1;
        let y = (found & 0x0fff_0fff_0fff_0fff) << 4 | (found & 0xfff0_fff0_fff0_fff0) >> 4;
        let grown = (found | x | y | found << 16 | found >> 16) & bits;
        if grown == found {
            return found;
        }
        found = grown;
    }
}

/// Where a brick is over its ground.
pub(super) fn block(key: BrickKey) -> Block {
    let [x, y] = key.square.origin().map(|first| f64::from(first) * PART);
    let min = [x, y, f64::from(key.floor) * BRICK];
    Block {
        land: key.square.land,
        min,
        max: min.map(|low| low + BRICK),
    }
}

/// Fills the smaller cells a pane goes through, one thick: no way through
/// their sides is left from one side of it to the other.
fn cut(pane: &Pane, block: &Block, mut fill: impl FnMut([usize; 3])) {
    // In smaller cells from the brick's corner.
    let corners = pane
        .0
        .map(|corner| [0, 1, 2].map(|k| (corner[k] - block.min[k]) / PART));
    let [a, b] = [[0, 2], [1, 3]].map(|[from, to]| [0, 1, 2].map(|k| corners[to][k] - corners[from][k]));
    let normal = [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ];
    let through = (0..3).max_by(|&i, &j| f64::abs(normal[i]).total_cmp(&normal[j].abs()));
    let through = through.expect("three axes");
    if normal[through].abs() < 1.0e-9 {
        return;
    }
    let [u, v] = [(through + 1) % 3, (through + 2) % 3];
    let flat = corners.map(|corner| [corner[u], corner[v]]);
    let reach = |axis: usize| {
        let along = flat.map(|corner| corner[axis]);
        let low = along.iter().copied().fold(f64::INFINITY, f64::min);
        let high = along.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        (low - 1.0).max(0.0) as usize..(high + 1.0).clamp(0.0, N as f64) as usize
    };
    let round = normal[through].signum();
    let holds = |point: [f64; 2]| {
        (0..4).all(|index| {
            let (from, to) = (flat[index], flat[(index + 1) % 4]);
            let side = [to[0] - from[0], to[1] - from[1]];
            let long = side[0].hypot(side[1]);
            let off = side[0] * (point[1] - from[1]) - side[1] * (point[0] - from[0]);
            // Its rim reaches half a smaller cell further, to what holds it.
            off * round >= -0.5 * long
        })
    };
    for i in reach(0) {
        for j in reach(1) {
            let point = [i as f64 + 0.5, j as f64 + 0.5];
            if !holds(point) {
                continue;
            }
            let climb = normal[u] * (point[0] - flat[0][0]) + normal[v] * (point[1] - flat[0][1]);
            let at = (corners[0][through] - climb / normal[through]).floor();
            if (0.0..N as f64).contains(&at) {
                let mut part = [0; 3];
                (part[u], part[v], part[through]) = (i, j, at as usize);
                fill(part);
            }
        }
    }
}

/// Something solid that moves and is in the way of gas: a door, a lift. A box
/// over some ground.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Door {
    pub land: Land,
    pub middle: [f64; 3],
    /// From its middle to the middle of a face, one for each of its three
    /// directions.
    pub half: [[f64; 3]; 3],
}

impl Door {
    fn reach(&self) -> [f64; 3] {
        [0, 1, 2].map(|k| self.half.iter().map(|half| half[k].abs()).sum())
    }

    pub(super) fn meets(&self, block: &Block) -> bool {
        let reach = self.reach();
        let over = |k: usize| {
            let far = reach[k] + PART;
            self.middle[k] + far > block.min[k] && self.middle[k] - far < block.max[k]
        };
        self.land == block.land && (0..3).all(over)
    }

    /// The middle of it, along its two longer directions.
    fn pane(&self) -> Pane {
        let long = |half: &[f64; 3]| half.iter().map(|part| part * part).sum::<f64>();
        let mut half = self.half;
        half.sort_by(|a, b| long(b).total_cmp(&long(a)));
        let [a, b, _] = half;
        Pane(
            [[-1.0, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0]]
                .map(|[along, up]| [0, 1, 2].map(|k| self.middle[k] + a[k] * along + b[k] * up)),
        )
    }

    /// The smaller cells whose middles are in it.
    fn fill(&self, block: &Block, mut fill: impl FnMut([usize; 3])) {
        let reach = self.reach();
        let [x, y, z] = [0, 1, 2].map(|k| {
            let part = |at: f64| ((at - block.min[k]) / PART).clamp(0.0, N as f64) as usize;
            part(self.middle[k] - reach[k])..part(self.middle[k] + reach[k] + PART)
        });
        let holds = |part: [usize; 3]| {
            let off = [0, 1, 2].map(|k| block.min[k] + (part[k] as f64 + 0.5) * PART - self.middle[k]);
            self.half.iter().all(|half| {
                let dot = |other: &[f64; 3]| (0..3).map(|k| half[k] * other[k]).sum::<f64>();
                dot(&off).abs() <= dot(half)
            })
        };
        for k in z {
            for j in y.clone() {
                for i in x.clone() {
                    if holds([i, j, k]) {
                        fill([i, j, k]);
                    }
                }
            }
        }
    }
}

/// The pockets of the brick beyond a side of this one meet its own: calls
/// `meet` with each pair, its own first, and the face they share.
pub(super) fn meeting(
    grid: &Grid,
    key: BrickKey,
    way: Way,
    own: &Shape,
    other: &Shape,
    mut meet: impl FnMut(usize, usize, u16),
) {
    for place in 0..CELLS * CELLS {
        let (along, up) = (place % CELLS, place / CELLS);
        let (cell, beyond, back, turns) = match way {
            Way::Side(edge) => {
                let (_, joint) = grid.beyond(key.square, edge);
                let there = if joint.turned { CELLS - 1 - along } else { along };
                (
                    at_side(edge, along, up),
                    at_side(joint.side, there, up),
                    Way::Side(joint.side),
                    joint.turned,
                )
            }
            Way::Up => (place + CELLS * CELLS * (CELLS - 1), place, Way::Down, false),
            Way::Down => (place, place + CELLS * CELLS * (CELLS - 1), Way::Up, false),
        };
        for a in own.of_cell(cell) {
            let face = way.face(own.pockets[a].bits);
            for b in other.of_cell(beyond) {
                let theirs = back.face(other.pockets[b].bits);
                let shared = face & if turns { turned(theirs) } else { theirs };
                if shared != 0 {
                    meet(a, b, shared);
                }
            }
        }
    }
}

/// The cell at a side of a brick.
fn at_side(edge: Edge, along: usize, up: usize) -> usize {
    let [x, y] = match edge {
        Edge::Left => [0, along],
        Edge::Right => [CELLS - 1, along],
        Edge::Near => [along, 0],
        Edge::Far => [along, CELLS - 1],
    };
    (up * CELLS + y) * CELLS + x
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_hangs_together_is_one_pocket() {
        // A wall over the whole cell but one bit of it.
        let wall = 0x2222_2222_2222_2222u64;
        assert_eq!(together(!wall), 0x1111_1111_1111_1111);
        let holed = !wall | 1 << 21;
        assert_eq!(together(holed), holed);
        let pocket = Pocket { cell: 0, bits: holed };
        assert_eq!(pocket.throat(0), 1);
        assert_eq!(pocket.throat(1), 12);
        assert_eq!(together(u64::MAX), u64::MAX);
    }

    #[test]
    fn a_face_is_the_other_ones_mirror() {
        let bits = 0x0123_4567_89ab_cdefu64;
        let opposite = |way: Way| {
            let step = [1, 4, 16][way.axis()] * 3;
            let moved = if way.is_ahead() { bits >> step } else { bits << step };
            (way.face(bits), way.across().face(moved))
        };
        for way in Way::ALL {
            let (own, theirs) = opposite(way);
            assert_eq!(own, theirs, "{way:?}");
        }
        assert_eq!(turned(0b0001_0011_0111_1111), 0b1000_1100_1110_1111);
    }

    #[test]
    fn a_pane_at_any_angle_shuts() {
        let key = BrickKey {
            square: TileKey {
                land: Land::PLANE,
                x: 0,
                y: 0,
            },
            floor: 0,
        };
        for turn in 0..90 {
            let (sin, cos) = (f64::from(turn) * 0.07 + 0.01).sin_cos();
            let corner = |along: f64, z: f64| [4.03 + cos * along, 3.98 + sin * along, z];
            let pane = Pane([
                corner(-9.0, -1.0),
                corner(9.0, -1.0),
                corner(9.0, 9.0),
                corner(-9.0, 9.0),
            ]);
            let mut open = [u64::MAX; CELLS * CELLS * CELLS];
            cut(&pane, &block(key), |part| shut(&mut open, part));
            let shape = Shape::of(&open, &[0; CELLS * CELLS * CELLS]);
            // Every step between two open parts stays on one side.
            let side = |index: usize, bit: usize| {
                let cell = [index % CELLS, index / CELLS % CELLS];
                let part = [bit % 4, bit / 4 % 4];
                let [x, y] = [0, 1].map(|k| cell[k] as f64 + (part[k] as f64 + 0.5) * PART);
                (y - 3.98) * cos - (x - 4.03) * sin
            };
            for pocket in &shape.pockets {
                let bits = (0..64).filter(|bit| pocket.bits >> bit & 1 == 1);
                let sides: Vec<f64> = bits.map(|bit| side(usize::from(pocket.cell), bit)).collect();
                let one = sides.iter().all(|side| *side > 0.0) || sides.iter().all(|side| *side < 0.0);
                assert!(one, "turned by {turn}: a pocket is on both sides");
            }
        }
    }
}
