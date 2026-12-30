//! A part of the ground: what a body stands on, or where the ground changed.

use std::collections::BTreeSet;

use crate::grid::{Ball, BallId, Cell, Grid, Land, Spot};
use crate::kernel::N;
use crate::tile::{Edge, TileKey};

/// A part of the ground, in metres.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Area {
    /// Of the plane, between two corners.
    Flat { min: [f64; 2], max: [f64; 2] },
    /// Of a ball: as far as `half` each way from its middle, in the ball's own
    /// frame. A ball is all of it when that is as long as half the way round.
    Round {
        ball: BallId,
        /// The way out of the ball there, of unit length.
        middle: [f64; 3],
        /// The way its first side runs, of unit length and level there.
        along: [f64; 3],
        half: [f64; 2],
    },
}

/// How far from the plane's origin ground is looked at, in cells.
const EDGE: f64 = (1 << 30) as f64;

impl Area {
    pub(crate) const NOWHERE: Self = Self::Flat {
        min: [0.0; 2],
        max: [0.0; 2],
    };
    /// All of the plane.
    pub const PLANE: Self = Self::Flat {
        min: [f64::NEG_INFINITY; 2],
        max: [f64::INFINITY; 2],
    };

    /// Whether it ends somewhere: it is not all of the plane or of a ball.
    pub fn ends(&self) -> bool {
        match self {
            Self::Flat { min, max } => min.iter().chain(max).any(|side| side.is_finite()),
            Self::Round { half, .. } => half.iter().any(|half| half.is_finite()),
        }
    }

    /// The ball it is on.
    pub fn ball(&self) -> Option<BallId> {
        match self {
            Self::Flat { .. } => None,
            Self::Round { ball, .. } => Some(*ball),
        }
    }

    /// All of a ball.
    pub fn whole(ball: BallId) -> Self {
        Self::Round {
            ball,
            middle: [1.0, 0.0, 0.0],
            along: [0.0, 1.0, 0.0],
            half: [f64::INFINITY; 2],
        }
    }
}

/// The part of a ball that an [`Area::Round`] is.
struct Round<'a> {
    ball: &'a Ball,
    axes: [[f64; 3]; 3],
    half: [f64; 2],
}

impl Round<'_> {
    /// How far a place is from the middle along both sides, in metres: along
    /// the first as on a circle of longitude counts, along the second to it.
    fn place(&self, way: [f64; 3]) -> [f64; 2] {
        let [out, a, b] = self.axes.map(|axis| (0..3).map(|k| axis[k] * way[k]).sum::<f64>());
        [a.atan2(out), b.clamp(-1.0, 1.0).asin()].map(|angle| angle * self.ball.radius)
    }

    fn holds(&self, way: [f64; 3]) -> bool {
        let place = self.place(way);
        (0..2).all(|axis| place[axis].abs() <= self.half[axis])
    }

    /// Whether anything of a ball within `reach` metres of a place may be in
    /// it.
    fn may_reach(&self, way: [f64; 3], reach: f64) -> bool {
        let [a, b] = self.place(way);
        if b.abs() > self.half[1] + reach {
            return false;
        }
        // Circles of longitude are nearer to one another far from the middle.
        let narrow = ((b.abs() + reach) / self.ball.radius).cos();
        narrow <= 0.05 || a.abs() <= self.half[0] + reach / narrow
    }
}

impl Grid {
    fn round(&self, area: &Area) -> Option<Round<'_>> {
        let Area::Round {
            ball,
            middle: m,
            along: a,
            half,
        } = *area
        else {
            return None;
        };
        let other = [
            m[1] * a[2] - m[2] * a[1],
            m[2] * a[0] - m[0] * a[2],
            m[0] * a[1] - m[1] * a[0],
        ];
        Some(Round {
            ball: self.ball(Land::face(ball, 0))?,
            axes: [m, a, other],
            half,
        })
    }

    /// Whether a column of the grid is in an area.
    pub fn holds(&self, area: &Area) -> impl Fn(Cell) -> bool + use<'_> {
        let (area, round) = (*area, self.round(area));
        let size = self.cell.metres();
        move |cell| match (&area, &round) {
            (Area::Flat { min, max }, _) => {
                let place = [cell.x, cell.y].map(|index| (f64::from(index) + 0.5) * size);
                cell.land == Land::PLANE && (0..2).all(|axis| (min[axis]..max[axis]).contains(&place[axis]))
            }
            (Area::Round { ball, .. }, Some(round)) => {
                cell.land.on_ball().is_some_and(|(on, _)| on == *ball) && round.holds(round.ball.way_of(cell))
            }
            (Area::Round { .. }, None) => false,
        }
    }

    /// Whether a square may have a column in an area, or one up to `ring`
    /// cells beside it: it can say yes where there is none.
    pub fn may_meet(&self, area: &Area, ring: i32) -> impl Fn(TileKey) -> bool + use<'_> {
        let (area, round) = (*area, self.round(area));
        let flat = self.flat_range(&area, ring);
        // From a square's middle to its corner, and the ring.
        let reach = (f64::from(ring) + N as f64 / 2.0) * std::f64::consts::SQRT_2 * self.cell.metres() * 1.01;
        move |key| match (&area, &round) {
            (Area::Flat { .. }, _) => flat.is_some_and(|(first, last)| {
                key.land == Land::PLANE && (first.x..=last.x).contains(&key.x) && (first.y..=last.y).contains(&key.y)
            }),
            (Area::Round { ball, .. }, Some(round)) => {
                key.land.on_ball().is_some_and(|(on, _)| on == *ball) && round.may_reach(round.ball.way_to(key), reach)
            }
            (Area::Round { .. }, None) => false,
        }
    }

    /// The first and the last square of a flat area.
    fn flat_range(&self, area: &Area, ring: i32) -> Option<(TileKey, TileKey)> {
        let Area::Flat { min, max } = area else { return None };
        let cell = self.cell.metres();
        let index = |metres: f64| (metres / cell).clamp(-EDGE, EDGE);
        let [x, y] = min.map(|metres| index(metres).floor() as i32 - ring);
        let [right, far] = max.map(|metres| index(metres).ceil() as i32 - 1 + ring);
        let of = |x: i32, y: i32| TileKey::of(Cell::from([x, y]));
        (x <= right && y <= far && min != max).then(|| (of(x, y), of(right, far)))
    }

    /// The squares an area may have columns in, or None when there are more
    /// than `most`.
    pub fn squares(&self, area: &Area, ring: i32, most: usize) -> Option<Vec<TileKey>> {
        if let Some((first, last)) = self.flat_range(area, ring) {
            let along = |first: i32, last: i32| u64::from(last.abs_diff(first)) + 1;
            let count = along(first.x, last.x) * along(first.y, last.y);
            let row = |y: i32| (first.x..=last.x).map(move |x| TileKey { x, y, ..first });
            return (count <= most as u64).then(|| (first.y..=last.y).flat_map(row).collect());
        }
        let Area::Round { ball: id, middle, .. } = *area else {
            return Some(Vec::new());
        };
        let Some(ball) = self.ball(Land::face(id, 0)) else {
            return Some(Vec::new());
        };
        let meets = self.may_meet(area, ring);
        let Spot { land, at } = ball.spot(id, middle);
        let [x, y] = [at[0], at[1]].map(|along| (along / self.cell.metres()).floor() as i32);
        // From the one in its middle on, as far as they are in it.
        let start = self.column(Cell { land, x, y }).map(TileKey::of);
        let mut found: BTreeSet<TileKey> = start.into_iter().collect();
        let mut look: Vec<TileKey> = found.iter().copied().collect();
        while let Some(key) = look.pop() {
            for edge in Edge::ALL {
                let next = self.neighbour(key, edge);
                if meets(next) && found.insert(next) {
                    if found.len() > most {
                        return None;
                    }
                    look.push(next);
                }
            }
        }
        Some(found.into_iter().collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::units::CellSize;

    const ID: BallId = BallId(0);

    fn grid(radius: f64) -> Grid {
        let cell = CellSize::Half;
        Grid {
            cell,
            balls: [(ID, Ball::new(radius, 9.81, cell))].into(),
        }
    }

    /// Around a place where three faces meet, and one on a side.
    #[test]
    fn a_round_area_is_as_large_as_it_says_wherever_it_is() {
        let grid = grid(400.0);
        let ball = grid.ball(Land::face(ID, 0)).unwrap();
        for middle in [[1.0, 0.0, 0.0], [1.0, 1.0, 1.0], [0.0, 1.0, -1.0], [-1.0, -1.0, 1.0]] {
            let length = f64::sqrt(middle.iter().map(|part| part * part).sum());
            let middle = middle.map(|part| part / length);
            // Level there: across it and a way none of them runs.
            let [a, b, c] = [0.3, -0.5, 0.8];
            let along = [
                middle[1] * c - middle[2] * b,
                middle[2] * a - middle[0] * c,
                middle[0] * b - middle[1] * a,
            ];
            let length = f64::sqrt(along.iter().map(|part| part * part).sum());
            let along = along.map(|part| part / length);
            let area = Area::Round {
                ball: ID,
                middle,
                along,
                half: [30.0, 12.0],
            };
            let holds = grid.holds(&area);
            let squares = grid.squares(&area, 0, usize::MAX).unwrap();
            let count = |keys: &[TileKey]| {
                let cells = keys.iter().copied().flat_map(TileKey::cells);
                cells.filter(|&cell| holds(cell)).count()
            };
            let all: Vec<TileKey> = (0..6)
                .flat_map(|face| {
                    let last = grid.neighbour(
                        TileKey {
                            land: Land::face(ID, (face + 5) % 6),
                            x: 0,
                            y: 0,
                        },
                        Edge::Left,
                    );
                    let side = last.x.max(last.y) + 1;
                    (0..side * side).map(move |n| TileKey {
                        land: Land::face(ID, face),
                        x: n % side,
                        y: n / side,
                    })
                })
                .collect();
            assert_eq!(count(&squares), count(&all), "{middle:?}: a square is missing");
            // Columns are up to 1.4 times smaller away from a face's middle.
            let ground = 4.0 * 30.0 * 12.0 / 0.25;
            let share = count(&squares) as f64 / ground;
            assert!((0.97..1.45).contains(&share), "{middle:?}: {share}");
            assert!(ball.radius > 0.0);
        }
    }

    #[test]
    fn a_flat_area_has_the_squares_it_touches() {
        let grid = grid(50.0);
        let area = Area::Flat {
            min: [-0.1, 0.0],
            max: [16.0, 16.1],
        };
        assert_eq!(grid.squares(&area, 0, usize::MAX).unwrap().len(), 4);
        assert_eq!(grid.squares(&area, 1, usize::MAX).unwrap().len(), 9);
        assert_eq!(grid.squares(&Area::NOWHERE, 1, usize::MAX), Some(Vec::new()));
        assert!(grid.squares(&Area::PLANE, 0, 1 << 20).is_none());
    }

    #[test]
    fn all_of_a_ball_is_every_square_of_it() {
        let grid = grid(50.0);
        let squares = grid.squares(&Area::whole(ID), 0, usize::MAX).unwrap();
        // 50 m is 78.5 m to a side: five squares of 16 m.
        assert_eq!(squares.len(), 6 * 25);
        assert!(grid.squares(&Area::whole(ID), 0, 100).is_none());
        let holds = grid.holds(&Area::whole(ID));
        assert!(squares.iter().all(|key| holds(Cell {
            land: key.land,
            x: key.x * N as i32,
            y: key.y * N as i32
        })));
    }
}
