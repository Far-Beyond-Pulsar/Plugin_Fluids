//! Where a liquid will come to rest, from the ground alone: what the Fluid
//! mode previews while a level is edited. It reads one height per column and
//! moves no fluid, so it says where the shore will be and where a liquid gets
//! out, not how long that takes. A wall thinner than a column can be missed.
//!
//! A [`Grid`] holds the ground: heights in metres, `f64::NEG_INFINITY` where a
//! column has none.

use std::cmp::Ordering;
use std::collections::BinaryHeap;

/// Heights of the ground over a rectangle of columns, x fastest.
pub struct Grid {
    pub size: [usize; 2],
    pub ground: Vec<f64>,
}

/// Two neighbouring columns: the one that holds liquid and the one past the
/// line between them. Either may lie outside the grid, hence signed.
pub type Edge = ([isize; 2], [isize; 2]);

#[derive(Debug, Default, PartialEq)]
pub struct Pool {
    /// The height of the surface.
    pub level: f64,
    /// Columns under the surface, x fastest.
    pub wet: Vec<bool>,
    /// The sides of the wet area that hold.
    pub shore: Vec<Edge>,
    /// The sides over which the liquid gets out.
    pub leaks: Vec<Edge>,
}

const SIDES: [[isize; 2]; 4] = [[-1, 0], [1, 0], [0, -1], [0, 1]];

impl Grid {
    fn place(&self, index: usize) -> [isize; 2] {
        [(index % self.size[0]) as isize, (index / self.size[0]) as isize]
    }

    fn index(&self, [x, z]: [isize; 2]) -> Option<usize> {
        let [wide, long] = self.size.map(|side| side as isize);
        ((0..wide).contains(&x) && (0..long).contains(&z)).then(|| (z * wide + x) as usize)
    }

    fn sides(&self, index: usize) -> impl Iterator<Item = ([isize; 2], Option<usize>)> {
        let [x, z] = self.place(index);
        SIDES.into_iter().map(move |[dx, dz]| {
            let there = [x + dx, z + dz];
            (there, self.index(there))
        })
    }

    /// A body standing at `level`, `depth` deep, over the columns `inside`
    /// its box: it lies wherever the ground there is under it, and gets out
    /// where ground beside it, past the box, is lower than its surface.
    pub fn body(&self, level: f64, depth: f64, inside: impl Fn([isize; 2]) -> bool) -> Pool {
        let wet: Vec<bool> = (0..self.ground.len())
            .map(|index| {
                let ground = self.ground[index];
                inside(self.place(index)) && ground < level && ground >= level - depth
            })
            .collect();
        let mut pool = Pool {
            level,
            wet,
            ..Pool::default()
        };
        for index in (0..self.ground.len()).filter(|index| pool.wet[*index]) {
            let here = self.place(index);
            for (there, other) in self.sides(index) {
                let Some(other) = other else {
                    pool.leaks.push((here, there));
                    continue;
                };
                if pool.wet[other] {
                    continue;
                }
                let ground = self.ground[other];
                let lower = ground < level;
                // Nothing under it: it falls, inside the box as outside.
                if lower && (!inside(there) || ground == f64::NEG_INFINITY) {
                    pool.leaks.push((here, there));
                } else {
                    pool.shore.push((here, there));
                }
            }
        }
        pool
    }

    /// Where a steady spring over the column `from` ends up: it runs downhill,
    /// then fills that hollow until it spills over its lowest rim.
    pub fn spring(&self, from: [isize; 2]) -> (Vec<[isize; 2]>, Pool) {
        let mut pool = Pool {
            wet: vec![false; self.ground.len()],
            ..Pool::default()
        };
        let Some(mut at) = self.index(from) else {
            return (Vec::new(), pool);
        };
        let mut way = vec![from];
        while self.ground[at].is_finite() {
            let lower = self
                .sides(at)
                .filter_map(|(there, other)| Some((there, other?)))
                .filter(|(_, other)| self.ground[*other] < self.ground[at])
                .min_by(|a, b| self.ground[a.1].total_cmp(&self.ground[b.1]));
            let Some((there, other)) = lower else { break };
            way.push(there);
            at = other;
        }
        pool.level = self.ground[at];
        // Falls out of the world, or starts inside something solid.
        if !pool.level.is_finite() {
            return (way, pool);
        }
        let mut seen = vec![false; self.ground.len()];
        let mut taken = Vec::new();
        let mut frontier = BinaryHeap::from([Low(self.ground[at], at)]);
        seen[at] = true;
        let mut spilled = false;
        while let Some(Low(ground, index)) = frontier.pop() {
            // Lower than a rim already passed: the liquid runs on down there.
            if ground < pool.level {
                spilled = true;
                break;
            }
            pool.level = ground;
            taken.push(index);
            for (_, other) in self.sides(index) {
                match other {
                    Some(other) if !seen[other] => {
                        seen[other] = true;
                        frontier.push(Low(self.ground[other], other));
                    }
                    Some(_) => {}
                    None => spilled = true,
                }
            }
            if spilled {
                break;
            }
        }
        for index in taken {
            pool.wet[index] = self.ground[index] < pool.level;
        }
        for index in (0..self.ground.len()).filter(|index| pool.wet[*index]) {
            let here = self.place(index);
            for (there, other) in self.sides(index) {
                let Some(other) = other else {
                    pool.leaks.push((here, there));
                    continue;
                };
                if pool.wet[other] {
                    continue;
                }
                // The rim it goes over: level with the surface, with lower
                // ground past it.
                let over = spilled
                    && self.ground[other] <= pool.level
                    && self
                        .sides(other)
                        .any(|(_, past)| past.is_none_or(|past| !pool.wet[past] && self.ground[past] < pool.level));
                if over {
                    pool.leaks.push((here, there));
                } else {
                    pool.shore.push((here, there));
                }
            }
        }
        (way, pool)
    }
}

/// A column in a queue that gives the lowest first.
struct Low(f64, usize);

impl PartialEq for Low {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Low {}

impl PartialOrd for Low {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Low {
    fn cmp(&self, other: &Self) -> Ordering {
        other.0.total_cmp(&self.0).then(other.1.cmp(&self.1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 7 × 7 columns at height 0 with a ring of wall `high` round the middle
    /// 3 × 3.
    fn basin(high: f64) -> Grid {
        let ground = (0..49)
            .map(|index| {
                let (x, z) = (index % 7, index / 7);
                let ring = |v: i32| v == 1 || v == 5;
                let within = |v: i32| (1..=5).contains(&v);
                if within(x) && within(z) && (ring(x) || ring(z)) {
                    high
                } else {
                    0.0
                }
            })
            .collect();
        Grid { size: [7, 7], ground }
    }

    fn inner([x, z]: [isize; 2]) -> bool {
        (1..=5).contains(&x) && (1..=5).contains(&z)
    }

    fn wet(pool: &Pool) -> usize {
        pool.wet.iter().filter(|wet| **wet).count()
    }

    #[test]
    fn a_body_in_a_basin_holds() {
        let pool = basin(2.0).body(1.0, 10.0, inner);
        assert_eq!(wet(&pool), 9);
        assert!(pool.leaks.is_empty());
        assert_eq!(pool.shore.len(), 12);
    }

    #[test]
    fn a_body_leaks_through_a_gap_in_the_wall() {
        let mut grid = basin(2.0);
        grid.ground[3 * 7 + 5] = 0.0;
        let pool = grid.body(1.0, 10.0, inner);
        assert_eq!(pool.leaks, vec![([5, 3], [6, 3])]);
    }

    #[test]
    fn ground_deeper_than_the_box_stays_dry() {
        assert_eq!(wet(&basin(2.0).body(1.0, 0.5, inner)), 0);
    }

    #[test]
    fn a_spring_fills_its_basin_to_the_rim() {
        let (way, pool) = basin(2.0).spring([3, 3]);
        assert_eq!(way, vec![[3, 3]]);
        assert_eq!(pool.level, 2.0);
        assert_eq!(wet(&pool), 9);
        assert!(!pool.leaks.is_empty());
    }

    #[test]
    fn a_spring_on_a_wall_runs_down_first() {
        let (way, pool) = basin(2.0).spring([1, 3]);
        assert_eq!(way.len(), 2);
        assert!(pool.level <= 2.0);
    }

    #[test]
    fn a_spring_on_open_flat_ground_spreads_away() {
        let grid = Grid {
            size: [5, 5],
            ground: vec![0.0; 25],
        };
        let (_, pool) = grid.spring([2, 2]);
        assert_eq!(wet(&pool), 0);
    }
}
