//! The storage relation: how much a body holds below each level, exactly
//! (GRAPH.md section 2).
//!
//! One owner for the concept, used by the graph's nodes (a tank, a lake
//! basin, an ocean basin, a river reach) and meant for coarse column
//! segments (the subgrid relation built from the floors of the level below,
//! so a lake has the same level at every resolution). It knows nothing of
//! either user.
//!
//! The relation is piecewise linear in the level with integer areas:
//! `V(z) = v_k + a_k (z - z_k)` on `[z_k, z_(k+1))`, heights in delta
//! (2^-14 m), amounts in units (2^-18 m^3), areas in units per delta (one
//! area unit is 1/16 m^2). Because every breakpoint and area is an integer,
//! `V` is an integer at every integer height, and the sum of two relations
//! is again one of them, exactly: a parent's relation is the sum of its
//! children's. A prism is one segment. A closed body (a room, a hull, a
//! tank with a lid) ends at a crown, above which its head rises `K` delta a
//! unit (the Preissmann slot of `KERNEL.md` section 6).
//!
//! Levels are Q16 counts of delta (2^-30 m). `level` is the floor of the
//! exact level, `volume_floor` the floor of the exact amount below a level;
//! the two form a Galois pair: `volume_floor(level(v)) <= v` and
//! `level(volume_floor(l)) <= l`.

use crate::scaled::Scaled;
use std::cmp::Ordering;

/// Fraction bits of a level.
pub const LEVEL_SHIFT: u32 = 16;
/// Saturation of a closed body's slot head (Q16 delta).
pub const LEVEL_LIMIT: i64 = 1 << 62;
/// Fraction bits of an amount in transit (`level_eff`).
pub const TRANSIT_SHIFT: u32 = 32;

/// One linear piece: from height `z` up, area `area`; `v` is the amount
/// held below `z`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Seg {
    pub z: i32,
    pub area: i64,
    pub v: i128,
}

/// The top of a closed body: its height, the amount it holds full, and the
/// slot stiffness (delta of head a unit above capacity).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Crown {
    pub z: i32,
    pub v: i128,
    pub k: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Storage {
    segs: Vec<Seg>,
    crown: Option<Crown>,
}

/// The height of the centre of one unit of amount: `int + num / den` delta,
/// `0 <= num < den`. The rest rule compares these (section 6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Marginal {
    pub int: i128,
    pub num: i128,
    pub den: i128,
}

impl PartialOrd for Marginal {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}

impl Ord for Marginal {
    fn cmp(&self, o: &Self) -> Ordering {
        // num < den < 2^58 on both sides, so the cross products fit i128.
        self.int
            .cmp(&o.int)
            .then_with(|| (self.num * o.den).cmp(&(o.num * self.den)))
    }
}

impl Storage {
    /// An open prism: floor and area (units per delta, at least 1).
    pub fn prism(floor: i32, area: i64) -> Self {
        Self::from_steps(&[(floor, area)])
    }

    /// A closed prism: full at `ceiling`, then a slot of stiffness `k`.
    pub fn closed_prism(floor: i32, ceiling: i32, area: i64, k: i64) -> Self {
        Self::prism(floor, area).with_crown(ceiling, k)
    }

    /// From an area step function: the area is `a_k` from `z_k` up to the
    /// next step. Heights strictly increasing, areas at least 1.
    pub fn from_steps(steps: &[(i32, i64)]) -> Self {
        let mut segs: Vec<Seg> = Vec::with_capacity(steps.len());
        for &(z, a) in steps {
            assert!(a >= 1, "a storage area must be at least one unit per delta");
            let v = match segs.last() {
                None => 0,
                Some(p) => {
                    assert!(z > p.z, "storage steps must rise");
                    p.v + i128::from(p.area) * i128::from(z - p.z)
                }
            };
            if segs.last().is_some_and(|p| p.area == a) {
                continue;
            }
            segs.push(Seg { z, area: a, v });
        }
        Self { segs, crown: None }
    }

    /// The relation of a set of cells (or child columns): each holds
    /// `area (z - floor)` above its floor. Exactly the sum of the cells'
    /// prisms.
    pub fn from_cells(cells: impl IntoIterator<Item = (i32, i64)>) -> Self {
        let mut c: Vec<(i32, i64)> = cells.into_iter().filter(|&(_, a)| a > 0).collect();
        c.sort_unstable();
        let mut steps: Vec<(i32, i64)> = Vec::with_capacity(c.len());
        let mut total = 0i64;
        for (z, a) in c {
            total += a;
            match steps.last_mut() {
                Some(s) if s.0 == z => s.1 = total,
                _ => steps.push((z, total)),
            }
        }
        Self::from_steps(&steps)
    }

    /// Closes an open relation at `z` (above its bottom) with slot `k`.
    pub fn with_crown(mut self, z: i32, k: i64) -> Self {
        assert!(self.crown.is_none() && k >= 1);
        let bottom = self.bottom().expect("a closed body needs a region");
        assert!(z > bottom);
        let v = self.volume_floor(i64::from(z) << LEVEL_SHIFT);
        self.segs.retain(|s| s.z < z);
        self.crown = Some(Crown { z, v, k });
        self
    }

    pub fn is_empty(&self) -> bool {
        self.segs.is_empty()
    }

    pub fn segs(&self) -> &[Seg] {
        &self.segs
    }

    pub fn crown(&self) -> Option<Crown> {
        self.crown
    }

    /// Lowest height that can hold water.
    pub fn bottom(&self) -> Option<i32> {
        self.segs.first().map(|s| s.z)
    }

    /// Bytes this relation occupies (header and pieces).
    pub fn bytes(&self) -> usize {
        std::mem::size_of::<Self>() + self.segs.capacity() * std::mem::size_of::<Seg>()
    }

    /// The piece holding the unit `[v, v + 1)` (or the amount `v`).
    #[inline]
    fn seg_of_amount(&self, v: i128) -> &Seg {
        let i = self.segs.partition_point(|s| s.v <= v);
        &self.segs[i.max(1) - 1]
    }

    /// Level (Q16, floor) of amount `v`.
    pub fn level(&self, v: i128) -> i64 {
        self.level_eff(v, 0)
    }

    /// Level (Q16, floor) of amount `v + transit / 2^32`: the amount with
    /// the fractions in transit on the body's links (GRAPH.md section 4).
    pub fn level_eff(&self, v: i128, transit: i128) -> i64 {
        assert!(!self.segs.is_empty(), "level of an empty relation");
        let x = ((v << TRANSIT_SHIFT) + transit).max(0);
        if let Some(c) = self.crown
            && x >= c.v << TRANSIT_SHIFT
        {
            let over = x - (c.v << TRANSIT_SHIFT);
            let head = (i128::from(c.z) << LEVEL_SHIFT)
                .saturating_add(over.saturating_mul(i128::from(c.k)) >> (TRANSIT_SHIFT - LEVEL_SHIFT));
            return head.min(i128::from(LEVEL_LIMIT)) as i64;
        }
        let s = self.seg_of_amount(x >> TRANSIT_SHIFT);
        let f = x - (s.v << TRANSIT_SHIFT);
        let lvl = (i128::from(s.z) << LEVEL_SHIFT) + f / (i128::from(s.area) << (TRANSIT_SHIFT - LEVEL_SHIFT));
        lvl.min(i128::from(LEVEL_LIMIT)) as i64
    }

    /// The amount held below level `l` (Q16), floored. For a closed body
    /// above its crown, the amount whose slot head is `l`.
    pub fn volume_floor(&self, l: i64) -> i128 {
        let Some(first) = self.segs.first() else { return 0 };
        let l = i128::from(l);
        if l <= i128::from(first.z) << LEVEL_SHIFT {
            return 0;
        }
        if let Some(c) = self.crown
            && l >= i128::from(c.z) << LEVEL_SHIFT
        {
            return c.v + (l - (i128::from(c.z) << LEVEL_SHIFT)) / (i128::from(c.k) << LEVEL_SHIFT);
        }
        let i = self.segs.partition_point(|s| (i128::from(s.z) << LEVEL_SHIFT) <= l);
        let s = &self.segs[i - 1];
        s.v + ((i128::from(s.area) * (l - (i128::from(s.z) << LEVEL_SHIFT))) >> LEVEL_SHIFT)
    }

    /// The amount held below the integer height `z`, exactly.
    pub fn volume_at(&self, z: i32) -> i128 {
        self.volume_floor(i64::from(z) << LEVEL_SHIFT)
    }

    /// Plan area (units per delta) at height `z`; zero below the bottom.
    pub fn area_at(&self, z: i32) -> i64 {
        let i = self.segs.partition_point(|s| s.z <= z);
        if i == 0 { 0 } else { self.segs[i - 1].area }
    }

    /// The height of the centre of the unit `[v, v + 1)` (section 6).
    pub fn marginal(&self, v: i128) -> Marginal {
        if let Some(c) = self.crown
            && v >= c.v
        {
            let n = (2 * (v - c.v) + 1) * i128::from(c.k);
            return Marginal {
                int: i128::from(c.z) + n / 2,
                num: n % 2,
                den: 2,
            };
        }
        let s = self.seg_of_amount(v);
        let n = 2 * (v - s.v) + 1;
        let d = 2 * i128::from(s.area);
        Marginal {
            int: i128::from(s.z) + n / d,
            num: n % d,
            den: d,
        }
    }

    /// Level rise (Q16, rounded up) from adding the unit `[v, v + 1)`: the
    /// relation's step, `1 / a` delta on a piece of area `a`, `K` in a slot.
    pub fn rise(&self, v: i128) -> i128 {
        if let Some(c) = self.crown
            && v >= c.v
        {
            return i128::from(c.k) << LEVEL_SHIFT;
        }
        let a = i128::from(self.seg_of_amount(v).area);
        ((1i128 << LEVEL_SHIFT) + a - 1) / a
    }

    /// The smallest plan area (units per delta) at or above height `z`; a
    /// slot counts as `1 / K`.
    pub fn min_area_from(&self, z: i32) -> Scaled {
        let i = self.segs.partition_point(|s| s.z <= z).max(1) - 1;
        let mut m = self.segs[i..]
            .iter()
            .map(|s| s.area)
            .min()
            .map_or(Scaled::ZERO, |a| Scaled::from_i(i128::from(a)));
        if let Some(c) = self.crown {
            m = Scaled::ratio(1, c.k as u128);
        }
        m
    }

    /// The area step function as `(z, area)`, with zero below the bottom.
    fn steps(&self) -> Vec<(i32, i64)> {
        self.segs.iter().map(|s| (s.z, s.area)).collect()
    }

    /// Combines two open relations' area step functions with `op`.
    fn combine(&self, o: &Self, op: impl Fn(i64, i64) -> i64) -> Option<Self> {
        assert!(self.crown.is_none() && o.crown.is_none(), "only open relations add");
        let (a, b) = (self.steps(), o.steps());
        let mut zs: Vec<i32> = a.iter().chain(b.iter()).map(|s| s.0).collect();
        zs.sort_unstable();
        zs.dedup();
        let at = |st: &[(i32, i64)], z: i32| {
            let i = st.partition_point(|s| s.0 <= z);
            if i == 0 { 0 } else { st[i - 1].1 }
        };
        let mut steps = Vec::with_capacity(zs.len());
        let mut started = false;
        for z in zs {
            let area = op(at(&a, z), at(&b, z));
            if area < 0 {
                return None;
            }
            if area == 0 {
                if started {
                    // A region that stops holding water above some height
                    // is not a relation.
                    return None;
                }
                continue;
            }
            started = true;
            steps.push((z, area));
        }
        Some(Self::from_steps(&steps))
    }

    /// The relation of both regions together: `V = V_self + V_o`, exactly.
    pub fn add(&self, o: &Self) -> Self {
        if self.is_empty() {
            return o.clone();
        }
        if o.is_empty() {
            return self.clone();
        }
        self.combine(o, |x, y| x + y).unwrap()
    }

    /// The relation of `self`'s region without `o`'s, if `o` is a part of
    /// it (`V_self - V_o` is again a relation).
    pub fn sub(&self, o: &Self) -> Option<Self> {
        if o.is_empty() {
            return Some(self.clone());
        }
        self.combine(o, |x, y| x - y)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prism_level_and_volume() {
        let s = Storage::prism(100, 16);
        assert_eq!(s.level(0), 100 << 16);
        assert_eq!(s.level(16), 101 << 16);
        assert_eq!(s.level(8), (100 << 16) + (1 << 15));
        assert_eq!(s.volume_at(101), 16);
        assert_eq!(s.volume_floor(s.level(23)), 23);
    }

    #[test]
    fn cells_sum_and_difference() {
        let a = Storage::from_cells([(0, 4), (10, 4)]);
        let b = Storage::from_cells([(5, 2)]);
        let ab = Storage::from_cells([(0, 4), (10, 4), (5, 2)]);
        assert_eq!(a.add(&b), ab);
        assert_eq!(ab.sub(&b).unwrap(), a);
        for z in -5..40 {
            assert_eq!(ab.volume_at(z), a.volume_at(z) + b.volume_at(z));
        }
        // Removing more than the region holds at some height is refused.
        assert!(a.sub(&Storage::from_cells([(-5, 1)])).is_none());
        assert!(a.sub(&Storage::from_cells([(0, 5)])).is_none());
    }

    #[test]
    fn closed_slot() {
        let s = Storage::closed_prism(0, 10, 4, 7);
        assert_eq!(s.crown().unwrap().v, 40);
        assert_eq!(s.level(40), 10 << 16);
        assert_eq!(s.level(42), (10 + 14) << 16);
        assert_eq!(s.volume_floor(s.level(42)), 42);
        assert_eq!(s.rise(41), 7 << 16);
    }

    #[test]
    fn marginal_order() {
        let s = Storage::prism(0, 3);
        // Units are centred at 1/6, 1/2, 5/6 delta.
        assert!(s.marginal(0) < s.marginal(1));
        assert_eq!(s.marginal(1), Marginal { int: 0, num: 3, den: 6 });
        assert_eq!(s.marginal(3), Marginal { int: 1, num: 1, den: 6 });
    }
}
