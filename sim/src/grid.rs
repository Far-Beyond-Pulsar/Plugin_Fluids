//! Where the columns of ground are: over a plane, and all the way round balls.
//!
//! A column of the plane stands upright. Those of a ball run out from its
//! middle, and are laid out on the six faces of a cube around it, each cut by
//! equal angles. A square at a face's side has the next face's square beside
//! it, whose rows may run the other way: a [`Joint`] says how the two meet.
//!
//! The faces are turned so that a right or far side always meets a left or
//! near one, as on the plane. The world owns every face between two squares
//! by that rule, so nothing else has to know where a cube's edge is.
//!
//! A cell near a face's side is narrower than one in its middle, by up to 1.4
//! times one way ([`Grid::stretch`]): the step knows, so waves cross it at
//! their own speed. An amount does not: the same depth over any cell is the
//! same amount.

use std::collections::BTreeMap;
use std::f64::consts::{FRAC_PI_2, FRAC_PI_4};

use crate::kernel::N;
use crate::tile::{Edge, TileKey};
use crate::units::CellSize;

/// A ball of a world, by any number under [`BallId::END`]: whoever makes it
/// gives one that is the same in the next game and on every machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BallId(pub u32);

impl BallId {
    pub const END: u32 = 1 << 29;
}

/// Ground with a grid of its own: the plane, or a face of a ball.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Land(u32);

const FACES: u32 = 6;

impl Land {
    pub const PLANE: Self = Self(0);

    /// One of the six faces of a ball.
    pub fn face(ball: BallId, face: u8) -> Self {
        debug_assert!(u32::from(face) < FACES && ball.0 < BallId::END);
        Self(1 + ball.0 * FACES + u32::from(face))
    }

    /// The ball and which of its faces this is. None for the plane.
    pub fn on_ball(self) -> Option<(BallId, u8)> {
        let index = self.0.checked_sub(1)?;
        Some((BallId(index / FACES), (index % FACES) as u8))
    }

    /// The way out of its ball in the middle of a face, and the ways its two
    /// axes run there, in the ball's own frame. None for the plane.
    pub fn axes(self) -> Option<[[f64; 3]; 3]> {
        self.on_ball().map(|(_, face)| AXES[usize::from(face)])
    }

    /// A number for it, to write down.
    pub fn number(self) -> u32 {
        self.0
    }

    /// The one with a number, if there is one.
    pub fn of_number(number: u32) -> Option<Self> {
        (number <= BallId::END * FACES).then_some(Self(number))
    }
}

/// A point over some ground: metres along its two axes, and its height. On a
/// ball that is a face's, from its corner ([`Ball::spot`]).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Spot {
    pub land: Land,
    pub at: [f64; 3],
}

impl From<[f64; 3]> for Spot {
    /// Over the plane.
    fn from(at: [f64; 3]) -> Self {
        Self { land: Land::PLANE, at }
    }
}

/// A column of ground.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Cell {
    pub land: Land,
    pub x: i32,
    pub y: i32,
}

impl From<[i32; 2]> for Cell {
    /// On the plane.
    fn from([x, y]: [i32; 2]) -> Self {
        Self {
            land: Land::PLANE,
            x,
            y,
        }
    }
}

/// How a square meets the one beyond a side: the side of that one, and
/// whether its rows run the other way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Joint {
    /// The side it is beyond.
    from: Edge,
    pub side: Edge,
    pub turned: bool,
}

impl Joint {
    pub fn plain(from: Edge) -> Self {
        Self {
            from,
            side: from.opposite(),
            turned: false,
        }
    }

    /// The next square's row that meets `row`.
    pub fn row(self, row: usize) -> usize {
        if self.turned { N + 1 - row } else { row }
    }

    /// The column of the next square that meets `row` of this one.
    pub fn inside(self, row: usize) -> usize {
        self.side.inside(self.row(row))
    }

    /// The face between the two, as the next square has it.
    pub fn face(self, row: usize) -> usize {
        self.side.face(self.row(row))
    }

    /// The next square's column `(i, j)` that is this one's `[i, j]` beyond
    /// the side. Along it, either may be one past an end.
    pub fn column(self, [i, j]: [usize; 2]) -> [usize; 2] {
        const END: usize = N + 1;
        let (deep, along) = match self.from {
            Edge::Left => (1 - i, j),
            Edge::Right => (i - N, j),
            Edge::Near => (1 - j, i),
            Edge::Far => (j - N, i),
        };
        let along = if self.turned { END - along } else { along };
        match self.side {
            Edge::Left => [deep, along],
            Edge::Right => [END - deep, along],
            Edge::Near => [along, deep],
            Edge::Far => [along, END - deep],
        }
    }

    /// A direction along the next square's axes, along this one's.
    pub fn direction(self, [a, b]: [f32; 2]) -> [f32; 2] {
        match (self.turned, self.from.is_x()) {
            (false, _) => [a, b],
            (true, true) => [b, -a],
            (true, false) => [-b, a],
        }
    }

    /// [`Self::direction`] of whole numbers.
    pub fn climb(self, [a, b]: [i32; 2]) -> [i32; 2] {
        match (self.turned, self.from.is_x()) {
            (false, _) => [a, b],
            (true, true) => [b, -a],
            (true, false) => [-b, a],
        }
    }
}

type Vector = [f64; 3];

fn dot(a: Vector, b: Vector) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// Each face's way out, and those its two axes run. Seen from outside, the
/// second axis is to the right of the first, as the plane's are in the
/// engine's.
const AXES: [[Vector; 3]; 6] = [
    [[1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, 1.0, 0.0]],
    [[0.0, 0.0, 1.0], [-1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
    [[0.0, 1.0, 0.0], [-1.0, 0.0, 0.0], [0.0, 0.0, -1.0]],
    [[-1.0, 0.0, 0.0], [0.0, -1.0, 0.0], [0.0, 0.0, -1.0]],
    [[0.0, 0.0, -1.0], [0.0, -1.0, 0.0], [1.0, 0.0, 0.0]],
    [[0.0, -1.0, 0.0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]],
];

/// The face beyond a side, and how the two meet. The faces go round in steps:
/// an even one has the next to its right and the one after beyond it, an odd
/// one the other way round.
fn next_face(face: u8, from: Edge) -> (u8, Joint) {
    let even = face.is_multiple_of(2);
    let (step, side, turned) = match (from, even) {
        (Edge::Right, true) => (1, Edge::Left, false),
        (Edge::Far, true) => (2, Edge::Left, true),
        (Edge::Left, true) => (4, Edge::Far, true),
        (Edge::Near, true) => (5, Edge::Far, false),
        (Edge::Right, false) => (2, Edge::Near, true),
        (Edge::Far, false) => (1, Edge::Near, false),
        (Edge::Left, false) => (5, Edge::Right, false),
        (Edge::Near, false) => (4, Edge::Right, true),
    };
    ((face + step) % 6, Joint { from, side, turned })
}

/// A ball with ground all the way round it. Points of it are in its own
/// frame, its middle at zero, in metres.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ball {
    /// Metres from its middle to height zero.
    pub radius: f64,
    /// How strongly it pulls there, in metres a second squared.
    pub gravity: f64,
    /// Metres of a column at height zero in the middle of a face, as amounts
    /// and places have it.
    cell: f64,
    /// Squares along a face's side.
    squares: i32,
}

impl Ball {
    /// The columns are as near to `cell` as whole squares round it allow.
    pub fn new(radius: f64, gravity: f64, cell: CellSize) -> Self {
        let square = cell.metres() * N as f64;
        Self {
            radius,
            gravity,
            cell: cell.metres(),
            squares: ((radius * FRAC_PI_2 / square).round() as i32).max(1),
        }
    }

    /// The same ball with columns of another size, no wider than its own. Its
    /// places are the same. A [`crate::Terrain`] is asked for either.
    pub fn with_cell(&self, cell: CellSize) -> Self {
        let cell = cell.metres();
        Self {
            cell,
            squares: self.squares * (self.cell / cell) as i32,
            ..*self
        }
    }

    /// Columns along a face's side.
    fn cells(&self) -> f64 {
        f64::from(self.squares) * N as f64
    }

    /// The angle a column spans. The middle of a face is an eighth of a turn
    /// from its sides, the first columns begin at one.
    pub fn angle(&self) -> f64 {
        FRAC_PI_2 / self.cells()
    }

    /// What a column in the middle of a face really spans, for each metre of
    /// its size.
    fn real(&self) -> f64 {
        self.radius * self.angle() / self.cell
    }

    /// Where a point of its frame is on its ground.
    pub fn spot(&self, id: BallId, point: [f64; 3]) -> Spot {
        let along = |axes: &[Vector; 3]| axes.map(|axis| dot(axis, point));
        let (face, [out, a, b]) = (0u8..)
            .zip(AXES.iter().map(along))
            .max_by(|(_, a), (_, b)| a[0].total_cmp(&b[0]))
            .expect("six faces");
        // On a side it is still in the last column.
        let last = (self.cells() * self.cell).next_down();
        let place = |side: f64| ((side.atan2(out) + FRAC_PI_4) / self.angle() * self.cell).clamp(0.0, last);
        Spot {
            land: Land::face(id, face),
            at: [place(a), place(b), dot(point, point).sqrt() - self.radius],
        }
    }

    /// The point of its frame a spot of it is at.
    pub fn point(&self, spot: Spot) -> [f64; 3] {
        let face = spot.land.on_ball().map_or(0, |(_, face)| face);
        let way = self.way(face, [0, 1].map(|axis| spot.at[axis] / self.cell));
        way.map(|part| part * (self.radius + spot.at[2]))
    }

    /// Where a box is on its ground: its middle, and how far it reaches from
    /// there along the ground's two axes and up. `sides` go from its middle
    /// to its sides, all in the ball's frame.
    pub fn box_at(&self, id: BallId, middle: [f64; 3], sides: [[f64; 3]; 3]) -> (Spot, [f64; 3]) {
        let spot = self.spot(id, middle);
        let reach = self
            .ways(spot.land, middle)
            .map(|way| sides.iter().map(|side| dot(*side, way).abs()).sum());
        (spot, reach)
    }

    /// How places along a face's two axes and up change with a point of the
    /// ball's frame, there.
    fn ways(&self, land: Land, point: [f64; 3]) -> [Vector; 3] {
        let [out, a, b] = land.axes().expect("a face of a ball");
        let far = dot(point, point).sqrt().max(f64::MIN_POSITIVE);
        // An angle grows across the way to its axis.
        let across = |axis: Vector| {
            let [deep, side] = [dot(point, out), dot(point, axis)];
            let places = self.cell / self.angle() / (deep * deep + side * side).max(f64::MIN_POSITIVE);
            [0, 1, 2].map(|k| (axis[k] * deep - out[k] * side) * places)
        };
        [across(a), across(b), point.map(|part| part / far)]
    }

    /// Where a point of its frame is on one of its faces, though it may be a
    /// little past the face's side.
    pub fn place_on(&self, land: Land, point: [f64; 3]) -> [f64; 3] {
        let [out, a, b] = land.axes().expect("a face of a ball").map(|axis| dot(axis, point));
        let place = |side: f64| (side.atan2(out) + FRAC_PI_4) / self.angle() * self.cell;
        [place(a), place(b), dot(point, point).sqrt() - self.radius]
    }

    /// What goes from a point of its frame to one beside it, along the axes
    /// of the ground there and up.
    pub fn turn_on(&self, land: Land, point: [f64; 3], by: [f64; 3]) -> [f64; 3] {
        self.ways(land, point).map(|way| dot(way, by))
    }

    /// The way out at a place on a face, in columns from its corner.
    fn way(&self, face: u8, place: [f64; 2]) -> Vector {
        let [out, a, b] = AXES[usize::from(face)];
        let [x, y] = place.map(|along| (along * self.angle() - FRAC_PI_4).tan());
        let length = (1.0 + x * x + y * y).sqrt();
        [0, 1, 2].map(|axis| (out[axis] + a[axis] * x + b[axis] * y) / length)
    }

    /// The way out in the middle of a column. One past a face's side is the
    /// column of the next face there.
    pub fn way_of(&self, cell: Cell) -> [f64; 3] {
        let cell = self.column(cell).unwrap_or(cell);
        let face = cell.land.on_ball().map_or(0, |(_, face)| face);
        self.way(face, [cell.x, cell.y].map(|index| f64::from(index) + 0.5))
    }

    /// The way out in the middle of a square.
    pub(crate) fn way_to(&self, key: TileKey) -> [f64; 3] {
        let face = key.land.on_ball().map_or(0, |(_, face)| face);
        self.way(face, [key.x, key.y].map(|index| (f64::from(index) + 0.5) * N as f64))
    }

    /// The way out in the middle of a column, and how far and which way the
    /// next ones along its two axes are at height zero, in metres.
    fn lie(&self, cell: Cell) -> (Vector, [Vector; 2]) {
        let face = cell.land.on_ball().map_or(0, |(_, face)| face);
        let [out, a, b] = AXES[usize::from(face)];
        let [x, y] = [cell.x, cell.y].map(|index| ((f64::from(index) + 0.5) * self.angle() - FRAC_PI_4).tan());
        let length = (1.0 + x * x + y * y).sqrt();
        let way = [0, 1, 2].map(|k| (out[k] + a[k] * x + b[k] * y) / length);
        let sides = [(a, x), (b, y)].map(|(axis, side)| {
            let far = self.radius * self.angle() * (1.0 + side * side) / length;
            let up = dot(axis, way);
            [0, 1, 2].map(|k| (axis[k] - way[k] * up) * far)
        });
        (way, sides)
    }

    /// Something that runs along the axes of the ground at a spot, such as
    /// [`crate::Sample::velocity`], in the ball's frame.
    pub fn along(&self, spot: Spot, [a, b]: [f64; 2]) -> [f64; 3] {
        let [x, y] = [spot.at[0], spot.at[1]].map(|along| (along / self.cell).floor() as i32);
        let (_, sides) = self.lie(Cell { land: spot.land, x, y });
        let [x, y] = sides.map(|side| side.map(|part| part / dot(side, side).sqrt()));
        [0, 1, 2].map(|k| x[k] * a + y[k] * b)
    }

    /// Metres a column spans in the middle of a face, as places have it.
    pub fn cell(&self) -> f64 {
        self.cell
    }

    /// An upright frame over a point of the ball: the middle of a square.
    pub(crate) fn frame(&self, key: TileKey) -> Frame {
        let [x, y] = key.origin().map(|first| first + N as i32 / 2);
        let (up, [side, _]) = self.lie(Cell { land: key.land, x, y });
        let long = dot(side, side).sqrt();
        let side = side.map(|part| part / long);
        // Turned as a face's own axes are.
        let other = [
            side[1] * up[2] - side[2] * up[1],
            side[2] * up[0] - side[0] * up[2],
            side[0] * up[1] - side[1] * up[0],
        ];
        Frame {
            origin: up.map(|part| part * self.radius),
            axes: [side, other, up],
        }
    }

    /// The column that `cell`, up to a face past the sides of its own, is.
    /// None past a corner, where there is none.
    pub fn column(&self, cell: Cell) -> Option<Cell> {
        let cells = self.squares * N as i32;
        let (ball, face) = cell.land.on_ball()?;
        let [x, y] = [cell.x, cell.y].map(|index| (0..cells).contains(&index));
        let (from, deep, along) = match (x, y) {
            (true, true) => return Some(cell),
            (false, false) => return None,
            (false, _) if cell.x < 0 => (Edge::Left, -1 - cell.x, cell.y),
            (false, _) => (Edge::Right, cell.x - cells, cell.y),
            _ if cell.y < 0 => (Edge::Near, -1 - cell.y, cell.x),
            _ => (Edge::Far, cell.y - cells, cell.x),
        };
        let (face, joint) = next_face(face, from);
        let along = if joint.turned { cells - 1 - along } else { along };
        let [x, y] = match joint.side {
            Edge::Left => [deep, along],
            Edge::Right => [cells - 1 - deep, along],
            Edge::Near => [along, deep],
            Edge::Far => [along, cells - 1 - deep],
        };
        let land = Land::face(ball, face);
        (deep < cells).then_some(Cell { land, x, y })
    }

    /// [`Self::column`], and past a corner the one beside it.
    pub fn nearest_column(&self, cell: Cell) -> Cell {
        let last = self.squares * N as i32 - 1;
        let beside = Cell {
            x: cell.x.clamp(0, last),
            ..cell
        };
        let inside = Cell {
            y: cell.y.clamp(0, last),
            ..beside
        };
        let found = self.column(cell).or_else(|| self.column(beside));
        found.unwrap_or(inside)
    }

    fn beyond(&self, key: TileKey, from: Edge) -> (TileKey, Joint) {
        let next = moved(key, from);
        let inside = |index: i32| (0..self.squares).contains(&index);
        let Some((ball, face)) = key.land.on_ball().filter(|_| !(inside(next.x) && inside(next.y))) else {
            return (next, Joint::plain(from));
        };
        let (face, joint) = next_face(face, from);
        let last = self.squares - 1;
        let along = if from.is_x() { key.y } else { key.x };
        let along = if joint.turned { last - along } else { along };
        let [x, y] = match joint.side {
            Edge::Left => [0, along],
            Edge::Right => [last, along],
            Edge::Near => [along, 0],
            Edge::Far => [along, last],
        };
        let land = Land::face(ball, face);
        (TileKey { land, x, y }, joint)
    }

    /// How wide the columns of a square are between their faces, along its two
    /// axes, for each metre of their size.
    fn stretch(&self, key: TileKey) -> [f32; 2] {
        let middle = [key.x, key.y].map(|index| (f64::from(index) + 0.5) * N as f64);
        let [x, y] = middle.map(|along| (along * self.angle() - FRAC_PI_4).tan());
        let across = 1.0 + x * x + y * y;
        [x, y].map(|side| (((1.0 + side * side) / across).sqrt() * self.real()) as f32)
    }
}

/// Where a surface is drawn from: a point, and the ways its two level axes and
/// its height run. In the plane's axes, or in a ball's frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    pub origin: [f64; 3],
    pub axes: [[f64; 3]; 3],
}

impl Frame {
    /// Upright over a point of the plane.
    pub fn over(origin: [f64; 3]) -> Self {
        Self {
            origin,
            axes: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        }
    }
}

/// How the columns of a square of a ball and the ring around it lie, for
/// whoever draws them.
pub(crate) struct Lie {
    radius: f64,
    frame: Frame,
    /// The way out of each column, and the steps to the next ones.
    columns: Vec<(Vector, [Vector; 2])>,
}

impl Lie {
    /// The columns around a place, and how near it is to the later ones.
    fn around([i, j]: [f64; 2]) -> [(usize, f64); 2] {
        [i, j].map(|along| {
            let first = along.floor().clamp(0.0, N as f64);
            (first as usize, along - first)
        })
    }

    fn column(&self, i: usize, j: usize) -> &(Vector, [Vector; 2]) {
        &self.columns[j * (N + 2) + i]
    }

    /// A point over a place in columns, at a height, in the frame.
    pub fn point(&self, place: [f64; 2], height: f64) -> Vector {
        let [(i, x), (j, y)] = Self::around(place);
        let parts = [
            (self.column(i, j), (1.0 - x) * (1.0 - y)),
            (self.column(i + 1, j), x * (1.0 - y)),
            (self.column(i, j + 1), (1.0 - x) * y),
            (self.column(i + 1, j + 1), x * y),
        ];
        let point = [0, 1, 2].map(|k| {
            let way: f64 = parts.iter().map(|((way, _), part)| way[k] * part).sum();
            way * (self.radius + height) - self.frame.origin[k]
        });
        self.frame.axes.map(|axis| dot(axis, point))
    }

    fn sides(&self, place: [f64; 2]) -> (Vector, [Vector; 2]) {
        let [i, j] = place.map(|along| along.round().clamp(0.0, (N + 1) as f64) as usize);
        *self.column(i, j)
    }

    /// The frame's two level axes laid down where `up` is up, as they lie after
    /// going there straight over the ball ([`crate::Vertex`]).
    fn level(&self, up: Vector) -> [Vector; 2] {
        let [a, b, top] = self.frame.axes;
        let near = 1.0 + dot(top, up);
        // Right across the ball any way there will do.
        if near < 1.0e-9 {
            return [a, b.map(|part| -part)];
        }
        [a, b].map(|axis| {
            let lean = dot(axis, up) / near;
            [0, 1, 2].map(|k| axis[k] - (top[k] + up[k]) * lean)
        })
    }

    /// Something that runs along the square's axes, along the frame's as they
    /// lie there.
    pub fn direction(&self, place: [f64; 2], along: [f32; 2]) -> [f32; 2] {
        let (up, sides) = self.sides(place);
        let ways = sides.map(|side| {
            let long = dot(side, side).sqrt();
            side.map(|part| part / long)
        });
        self.level(up).map(|axis| {
            let part = |k: usize| dot(axis, ways[k]) * f64::from(along[k]);
            (part(0) + part(1)) as f32
        })
    }

    /// How a surface that climbs so many metres from one column to the next
    /// along the square's axes climbs along the frame's as they lie there, for
    /// each metre.
    pub fn slope(&self, place: [f64; 2], climb: [f64; 2]) -> [f32; 2] {
        let (up, sides) = self.sides(place);
        let axes = self.level(up);
        // The slope that climbs so much along both sides.
        let [a, b] = sides.map(|side| axes.map(|axis| dot(axis, side)));
        let area = a[0] * b[1] - a[1] * b[0];
        [
            ((climb[0] * b[1] - climb[1] * a[1]) / area) as f32,
            ((climb[1] * a[0] - climb[0] * b[0]) / area) as f32,
        ]
    }
}

/// The square beside one on the same ground.
fn moved(key: TileKey, edge: Edge) -> TileKey {
    let [dx, dy] = edge.step();
    TileKey {
        x: key.x + dx,
        y: key.y + dy,
        ..key
    }
}

/// All the ground of a world.
#[derive(Clone, Debug)]
pub(crate) struct Grid {
    pub cell: CellSize,
    pub balls: BTreeMap<BallId, Ball>,
}

impl Grid {
    pub fn ball(&self, land: Land) -> Option<&Ball> {
        let (ball, _) = land.on_ball()?;
        self.balls.get(&ball)
    }

    /// Whether there is ground at a square.
    pub fn has(&self, key: TileKey) -> bool {
        let inside = |ball: &Ball| [key.x, key.y].iter().all(|index| (0..ball.squares).contains(index));
        key.land == Land::PLANE || self.ball(key.land).is_some_and(inside)
    }

    /// How the columns of a square and its ring lie, seen from a frame. None on
    /// the plane, where it is a matter of adding.
    pub fn lie(&self, key: TileKey, frame: &Frame) -> Option<Lie> {
        let ball = self.ball(key.land)?;
        let last = ball.squares * N as i32 - 1;
        let columns = key.ringed().cells().map(|cell| {
            // Past a cube's corner is the column beside it once more.
            let mut own = cell;
            if ball.column(cell).is_none() {
                own.x = cell.x.clamp(0, last);
            }
            let there = ball.column(own).expect("a column past one side at most");
            let (way, sides) = ball.lie(there);
            let edge = match (own.x, own.y) {
                (..0, _) => Edge::Left,
                (_, ..0) => Edge::Near,
                (x, _) if x > last => Edge::Right,
                (_, y) if y > last => Edge::Far,
                _ => return (way, sides),
            };
            let (_, joint) = self.beyond(key, edge);
            let [a, b] = sides;
            let back = |side: Vector| side.map(|part| -part);
            let sides = match (joint.turned, edge.is_x()) {
                (false, _) => [a, b],
                (true, true) => [b, back(a)],
                (true, false) => [back(b), a],
            };
            (way, sides)
        });
        Some(Lie {
            radius: ball.radius,
            frame: *frame,
            columns: columns.collect(),
        })
    }

    /// The square beyond a side of one, and how they meet.
    pub fn beyond(&self, key: TileKey, edge: Edge) -> (TileKey, Joint) {
        match self.ball(key.land) {
            Some(ball) => ball.beyond(key, edge),
            None => (moved(key, edge), Joint::plain(edge)),
        }
    }

    pub fn neighbour(&self, key: TileKey, edge: Edge) -> TileKey {
        self.beyond(key, edge).0
    }

    /// The column at `cell`, which may be past its face's sides. None where
    /// there is no ground.
    pub fn column(&self, cell: Cell) -> Option<Cell> {
        if cell.land == Land::PLANE {
            return Some(cell);
        }
        self.ball(cell.land)?.column(cell)
    }

    /// How wide the columns of a square are along its axes, for each metre of
    /// their size.
    pub fn stretch(&self, key: TileKey) -> [f32; 2] {
        self.ball(key.land).map_or([1.0; 2], |ball| ball.stretch(key))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: BallId = BallId(3);

    fn ball() -> Ball {
        Ball::new(120.0, 9.81, CellSize::Quarter)
    }

    fn apart(a: Vector, b: Vector) -> f64 {
        [0, 1, 2]
            .map(|axis| (a[axis] - b[axis]).powi(2))
            .iter()
            .sum::<f64>()
            .sqrt()
    }

    #[test]
    fn a_spot_and_its_point_are_one_another() {
        let ball = ball();
        for n in 0..3000 {
            let n = f64::from(n);
            let point = [(n * 0.7).sin() * 90.0, (n * 1.3).cos() * 140.0, (n * 2.1).sin() * 110.0];
            let spot = ball.spot(ID, point);
            assert!(apart(ball.point(spot), point) < 1.0e-9, "{point:?} is {spot:?}");
            let side = ball.cells() * ball.cell;
            assert!(spot.at[..2].iter().all(|along| (0.0..side).contains(along)), "{spot:?}");
        }
    }

    /// Its corners are where it says it reaches, as far as a small box is flat.
    #[test]
    fn a_box_reaches_as_far_as_its_corners() {
        let ball = ball();
        for n in 0..200 {
            let n = f64::from(n);
            let way = [(n * 0.7).sin(), (n * 1.3).cos(), (n * 2.1).sin()];
            let far = dot(way, way).sqrt();
            let middle = way.map(|part| part / far * 121.0);
            let sides = [[0.2, 0.0, 0.0], [0.0, 0.1, 0.05], [0.0, -0.1, 0.2]];
            let (spot, reach) = ball.box_at(ID, middle, sides);
            let mut most = [0.0f64; 3];
            for corner in 0..8 {
                let sign = |side: usize| if corner >> side & 1 == 1 { 1.0 } else { -1.0 };
                let to_it = |k: usize| (0..3).map(|side| sides[side][k] * sign(side)).sum::<f64>();
                let there = ball.spot(ID, [0, 1, 2].map(|k| middle[k] + to_it(k)));
                for (most, (at, middle)) in most.iter_mut().zip(there.at.iter().zip(&spot.at)) {
                    *most = most.max((at - middle).abs());
                }
                if there.land != spot.land {
                    most = reach;
                    break;
                }
            }
            for axis in 0..3 {
                assert!((most[axis] - reach[axis]).abs() < 4.0e-3, "{n}: {most:?} {reach:?}");
            }
        }
    }

    #[test]
    fn the_axes_turn_as_the_planes_do() {
        for [out, a, b] in AXES {
            let cross = [
                a[1] * b[2] - a[2] * b[1],
                a[2] * b[0] - a[0] * b[2],
                a[0] * b[1] - a[1] * b[0],
            ];
            assert!(apart(cross, out.map(|part| -part)) < 1.0e-12);
        }
    }

    /// Every pair of squares meets at one line of columns, on the same rows,
    /// and a right or far side always at a left or near one.
    #[test]
    fn squares_meet_all_the_way_round() {
        let ball = ball();
        let grid = Grid {
            cell: CellSize::Quarter,
            balls: BTreeMap::from([(ID, ball)]),
        };
        let of = |key: TileKey, [i, j]: [usize; 2]| Cell {
            land: key.land,
            x: key.x * N as i32 + i as i32 - 1,
            y: key.y * N as i32 + j as i32 - 1,
        };
        let last = ball.squares - 1;
        let width = ball.radius * ball.angle();
        for face in 0..6 {
            for (x, y) in (0..ball.squares).flat_map(|y| (0..ball.squares).map(move |x| (x, y))) {
                let inner = (1..last).contains(&x) && (1..last).contains(&y);
                if inner && (x, y) != (1, 1) {
                    continue;
                }
                let land = Land::face(ID, face);
                let key = TileKey { land, x, y };
                for edge in Edge::ALL {
                    let (next, joint) = grid.beyond(key, edge);
                    assert_eq!(edge.link_side().is_some(), joint.side.link_side().is_none());
                    let (back, other) = grid.beyond(next, joint.side);
                    assert_eq!((back, other.side, other.turned), (key, edge, joint.turned));
                    for row in 1..=N {
                        let beyond = match edge {
                            Edge::Left => [0, row],
                            Edge::Right => [N + 1, row],
                            Edge::Near => [row, 0],
                            Edge::Far => [row, N + 1],
                        };
                        let own = [0, 1].map(|axis| beyond[axis].clamp(1, N));
                        let across = joint.column(beyond);
                        assert_eq!(crate::kernel::at(across[0], across[1]), joint.inside(row));
                        // The same column, by its number past the side.
                        assert_eq!(grid.column(of(key, beyond)), Some(of(next, across)));
                        let gap = apart(ball.way_of(of(key, own)), ball.way_of(of(next, across))) * ball.radius;
                        assert!(
                            (0.7 * width..1.01 * width).contains(&gap),
                            "{key:?} {edge:?} {row}: {gap}"
                        );
                    }
                }
            }
        }
    }

    /// A vector told along the next square's axes is the same one along ours.
    #[test]
    fn a_direction_keeps_its_way_over_a_side() {
        for face in 0..6 {
            for edge in Edge::ALL {
                let (next, joint) = next_face(face, edge);
                let [out, a, b] = AXES[usize::from(face)];
                let [_, c, d] = AXES[usize::from(next)];
                // Where the two meet, the way across is out of one face and
                // into the next.
                let step = edge.step().map(f64::from);
                let across: Vector = [0, 1, 2].map(|k| step[0] * a[k] + step[1] * b[k]);
                let lay = |v: Vector| -> Vector {
                    // Turns the way across to the way down the next face.
                    let (up, along) = (dot(v, out), dot(v, across));
                    [0, 1, 2].map(|k| v[k] - up * out[k] - along * across[k] - along * out[k] + up * across[k])
                };
                for own in [[1.0f32, 0.0], [0.0, 1.0]] {
                    let world: Vector = [0, 1, 2].map(|k| f64::from(own[0]) * a[k] + f64::from(own[1]) * b[k]);
                    let laid = lay(world);
                    let theirs = [dot(laid, c) as f32, dot(laid, d) as f32];
                    assert_eq!(joint.direction(theirs), own, "{face} {edge:?}");
                }
            }
        }
    }

    /// Seen from a frame far away: level is level, and a climb and a flow are
    /// what they are along its axes as they lie there.
    #[test]
    fn a_slope_is_told_along_the_frames_axes_laid_down_there() {
        let grid = Grid {
            cell: CellSize::Quarter,
            balls: BTreeMap::from([(ID, ball())]),
        };
        let square = |face: u8, x: i32| TileKey {
            land: Land::face(ID, face),
            x,
            y: 3,
        };
        let frame = grid.ball(square(1, 9).land).unwrap().frame(square(1, 9));
        for (face, x) in [(1, 9), (1, 0), (2, 5), (0, 12), (4, 7)] {
            let lie = grid.lie(square(face, x), &frame).unwrap();
            let place = [7.0, 20.0];
            assert_eq!(lie.slope(place, [0.0; 2]), [0.0; 2]);
            let (up, sides) = lie.sides(place);
            let axes = lie.level(up);
            for axis in axes {
                assert!(dot(axis, up).abs() < 1.0e-12 && (dot(axis, axis) - 1.0).abs() < 1.0e-12);
            }
            assert!(dot(axes[0], axes[1]).abs() < 1.0e-12);
            let rise = [0.3, -0.2, 0.7];
            let slope = lie.slope(place, sides.map(|side| dot(rise, side)));
            for (told, axis) in slope.iter().zip(axes) {
                assert!((f64::from(*told) - dot(rise, axis)).abs() < 1.0e-6, "{face}, {x}");
            }
            let along = lie.direction(place, [2.0, 0.0]);
            let speed = f64::from(along[0]).hypot(f64::from(along[1]));
            assert!((speed - 2.0).abs() < 1.0e-6, "{face}, {x}: {along:?}");
        }
    }

    #[test]
    fn columns_are_as_wide_as_the_step_thinks() {
        let ball = ball();
        for (x, y) in [
            (0, 0),
            (ball.squares / 2, 0),
            (ball.squares / 2, ball.squares / 2),
            (3, 9),
        ] {
            let key = TileKey {
                land: Land::face(ID, 2),
                x,
                y,
            };
            let at = |i: f64, j: f64| {
                let place = [f64::from(x) * N as f64 + i, f64::from(y) * N as f64 + j];
                ball.way(2, place).map(|part| part * ball.radius)
            };
            let middle = N as f64 / 2.0;
            let sub = |a: Vector, b: Vector| -> Vector { [0, 1, 2].map(|k| a[k] - b[k]) };
            let (a, b) = (
                sub(at(middle + 0.5, middle), at(middle - 0.5, middle)),
                sub(at(middle, middle + 0.5), at(middle, middle - 0.5)),
            );
            // The width between two faces is the area over the side.
            let area = (dot(a, a) * dot(b, b) - dot(a, b).powi(2)).sqrt();
            let real = [area / dot(b, b).sqrt(), area / dot(a, a).sqrt()].map(|width| width / ball.cell);
            for (real, thought) in real.iter().zip(ball.stretch(key)) {
                assert!((real - f64::from(thought)).abs() < 2.0e-3, "{key:?}: {real} {thought}");
            }
        }
    }
}
