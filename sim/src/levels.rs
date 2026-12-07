//! Amounts across levels (UNITS.md, "Remainders and hand-overs").
//!
//! At level `L` the kernel counts a segment's amount `V` in level units of
//! `4^L` base units (2^-18 m^3). The part of the amount under one level
//! unit is the segment's remainder `rem`, `0 <= rem < 4^L`, in base units:
//! the amount is `V 4^L + rem` exactly. The kernel's step moves whole level
//! units and never touches `rem`. A hand-over (between levels here; with
//! another discretisation in step 3) is defined on base units: it adds
//! base units to a segment, and whole level units carry into `V`.
//!
//! Every function here is pure and exact: the sum of base units over the
//! segments a hand-over touches is the same before and after.

use crate::units::MAX_LEVEL;

/// Base units in one level unit of `level`: 4^L.
#[inline]
pub fn unit(level: u32) -> u64 {
    assert!(level <= MAX_LEVEL);
    1u64 << (2 * level)
}

/// A segment's amount in base units: `v 4^L + rem`.
#[inline]
pub fn join(v: i32, rem: u64, level: u32) -> i128 {
    debug_assert!(rem < unit(level));
    (i128::from(v) << (2 * level)) + i128::from(rem)
}

/// Base units as `(V, rem)` at `level`: `V = floor(a / 4^L)`,
/// `rem = a mod 4^L`. Refuses a negative amount and a `V` past `i32`.
#[inline]
pub fn split(a: i128, level: u32) -> (i32, u64) {
    assert!(a >= 0, "a negative amount");
    let v = a >> (2 * level);
    assert!(v <= i128::from(i32::MAX), "an amount past 2^31 level units");
    (v as i32, (a & ((1i128 << (2 * level)) - 1)) as u64)
}

/// Adds `d` base units (negative: removes) to a segment holding `(v, rem)`
/// at `level`; whole level units carry into `V`.
#[inline]
pub fn add((v, rem): (i32, u64), level: u32, d: i128) -> (i32, u64) {
    split(join(v, rem, level) + d, level)
}

/// Four segments of level `level` as one segment of level `level + 1`:
/// the coarse amount is the sum of its children's, exactly.
pub fn coarsen(children: [(i32, u64); 4], level: u32) -> (i32, u64) {
    let sum: i128 = children.iter().map(|&(v, r)| join(v, r, level)).sum();
    split(sum, level + 1)
}

/// One segment of level `level + 1` as four segments of level `level`,
/// shared in proportion to `weights` (equal shares if every weight is 0).
///
/// Each child gets `floor(S w_i / W)` base units of the parent's `S`; the
/// few units left (fewer than four) go one each to the children with the
/// largest fractional shares, ties to the lower index. So the children's
/// amounts sum to `S` exactly and each is within one base unit of its
/// proportional share. Step 3 chooses the weights (the children's storage
/// at the parent's level).
pub fn refine(parent: (i32, u64), level: u32, weights: [u32; 4]) -> [(i32, u64); 4] {
    let s = join(parent.0, parent.1, level + 1);
    let w = if weights.iter().all(|&x| x == 0) {
        [1; 4]
    } else {
        weights
    };
    let total: i128 = w.iter().map(|&x| i128::from(x)).sum();
    let mut share = [0i128; 4];
    let mut frac = [0i128; 4];
    for i in 0..4 {
        // S < 2^66 and w < 2^32: the product fits an i128.
        let p = s * i128::from(w[i]);
        share[i] = p / total;
        frac[i] = p % total;
    }
    let left = s - share.iter().sum::<i128>();
    let mut order = [0usize, 1, 2, 3];
    order.sort_by(|&a, &b| frac[b].cmp(&frac[a]).then(a.cmp(&b)));
    for &i in order.iter().take(left as usize) {
        share[i] += 1;
    }
    share.map(|a| split(a, level))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rng(seed: u64) -> impl FnMut() -> u64 {
        let mut s = seed;
        move || {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            s
        }
    }

    #[test]
    fn split_and_join_are_inverse_and_rem_stays_in_range() {
        let mut next = rng(7);
        for level in 0..=MAX_LEVEL {
            for _ in 0..2000 {
                let a = i128::from(next() >> 1) % (i128::from(i32::MAX) << (2 * level));
                let (v, rem) = split(a, level);
                assert!(rem < unit(level));
                assert_eq!(join(v, rem, level), a);
            }
        }
        assert_eq!(split(5, 0), (5, 0));
        assert_eq!(split(17, 1), (4, 1));
    }

    #[test]
    fn adding_carries_whole_units() {
        let mut next = rng(11);
        for level in [1u32, 5, MAX_LEVEL] {
            let mut seg = (1000i32, 0u64);
            let mut total = join(seg.0, seg.1, level);
            for _ in 0..5000 {
                let d = (next() % (3 * unit(level))) as i128 - unit(level) as i128;
                if total + d < 0 {
                    continue;
                }
                seg = add(seg, level, d);
                total += d;
                assert!(seg.1 < unit(level));
                assert_eq!(join(seg.0, seg.1, level), total);
            }
        }
    }

    /// The ledger in base units is exact across a hand-over between two
    /// levels in both directions: coarsening sums the children, refining
    /// shares the parent with every base unit accounted for, each child
    /// within one unit of its proportional share, and refining then
    /// coarsening returns the parent bit for bit.
    #[test]
    fn hand_overs_between_levels_are_exact() {
        let mut next = rng(3);
        for level in 0..MAX_LEVEL {
            for _ in 0..2000 {
                let children: [(i32, u64); 4] =
                    std::array::from_fn(|_| ((next() % (1 << 28)) as i32, next() % unit(level)));
                let sum: i128 = children.iter().map(|&(v, r)| join(v, r, level)).sum();
                let parent = coarsen(children, level);
                assert!(parent.1 < unit(level + 1));
                assert_eq!(join(parent.0, parent.1, level + 1), sum);

                let weights: [u32; 4] =
                    std::array::from_fn(|_| ((next() >> 32) as u32).checked_shr((next() % 33) as u32).unwrap_or(0));
                let kids = refine(parent, level, weights);
                let back: i128 = kids.iter().map(|&(v, r)| join(v, r, level)).sum();
                assert_eq!(back, sum);
                let w = if weights.iter().all(|&x| x == 0) {
                    [1; 4]
                } else {
                    weights
                };
                let wt: i128 = w.iter().map(|&x| i128::from(x)).sum();
                for (kid, &wi) in kids.iter().zip(&w) {
                    assert!(kid.1 < unit(level));
                    let exact = sum * i128::from(wi);
                    let got = join(kid.0, kid.1, level) * wt;
                    assert!((got - exact).abs() < wt, "a child off its share by a unit or more");
                }
                assert_eq!(coarsen(kids, level), parent);
            }
        }
    }

    #[test]
    fn refusals() {
        assert!(std::panic::catch_unwind(|| split(-1, 3)).is_err());
        assert!(std::panic::catch_unwind(|| split(i128::from(i32::MAX) + 1, 0)).is_err());
        assert!(std::panic::catch_unwind(|| add((0, 3), 1, -4)).is_err());
    }
}
