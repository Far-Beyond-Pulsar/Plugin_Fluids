//! Rounding with carried remainders (SUBSTANCES.md section 6.1).
//!
//! Every split in this crate (substances over links, energy over links,
//! the heat class's remainder over links) has the same shape: a row of
//! exact shares that sums to an integer, a remainder `lambda` carried per
//! entry from the last step, and integers to choose. The entry's value is
//! `X = share + lambda`; the integer chosen is `floor(X)` or `ceil(X)`,
//! never negative; the new remainder is `X - Y`. So what an entry has
//! received over any span of steps differs from the sum of its exact shares
//! by the remainder at the end minus the one at the start: under one unit,
//! however long the flow runs and however small the share.
//!
//! A carrier block (several rows that also share column totals, the
//! link fluxes) is rounded the same way with both margins exact.
//!
//! Choosing floors and ceilings with exact sums can be infeasible when
//! entries are forced to zero (`X` below zero: a link that was given more
//! than its share has a new share smaller than that excess). Then the
//! rounding relaxes: the row lowers the entries whose remainder is smallest
//! (the new remainder is under two units), and a block rounds its shares
//! without the remainders (Bacharach: always feasible), so the remainders
//! stay under two units. The caller counts relaxations.

// Rows, links and their remainders are indexed together by link.
#![allow(clippy::needless_range_loop)]

use core::cmp::Ordering;

/// A non-negative exact value `w + f / 2^s` (or a share plus a remainder,
/// which may be negative): whole part and a fraction in `[0, 2^s)`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Fine {
    pub w: i128,
    pub f: u64,
}

impl Fine {
    pub const ZERO: Fine = Fine { w: 0, f: 0 };

    pub fn whole(w: i128) -> Self {
        Self { w, f: 0 }
    }

    /// `self - o`.
    #[inline]
    pub fn minus(self, o: Fine, s: u32) -> Fine {
        let (f, borrow) = if self.f >= o.f {
            (self.f - o.f, 0)
        } else {
            (self.f + (1u64 << s) - o.f, 1)
        };
        Fine {
            w: self.w - o.w - borrow,
            f,
        }
    }

    /// `self + o`.
    #[inline]
    pub fn plus(self, o: Fine, s: u32) -> Fine {
        let t = self.f + o.f;
        Fine {
            w: self.w + o.w + i128::from(t >> s),
            f: t & ((1u64 << s) - 1),
        }
    }

    /// `self + lambda / 2^s`.
    #[inline]
    pub fn add_lambda(self, lambda: i64, s: u32) -> Fine {
        let t = self.f as i64 + lambda; // |lambda| < 2^(s + 2), f < 2^s
        Fine {
            w: self.w + i128::from(t >> s),
            f: (t & ((1i64 << s) - 1)) as u64,
        }
    }

    /// The remainder `(self - y) x 2^s` an entry keeps once `y` is chosen.
    #[inline]
    pub fn residual(self, y: i128, s: u32) -> i64 {
        let r = ((self.w - y) << s) + i128::from(self.f);
        i64::try_from(r).expect("a carried remainder beyond its bound")
    }

    fn cmp_after(self, y: i128, o: Fine, yo: i128) -> Ordering {
        (self.w - y).cmp(&(o.w - yo)).then(self.f.cmp(&o.f))
    }
}

/// Scratch for [`round_row`] and [`round_block`].
#[derive(Clone, Debug, Default)]
pub struct RoundScratch {
    order: Vec<u32>,
    up: Vec<bool>,
    row_def: Vec<i64>,
    col_def: Vec<i64>,
    prev: Vec<u32>,
    queue: Vec<usize>,
}

/// Rounds one row whose last entry is what stays: each link entry `j`
/// takes the difference of the floors of the running sum of the link
/// values, so it is `floor(x[j])` or `ceil(x[j])` (zero where that would be
/// negative, and zero where `allowed[j]` is false: a link with no flux,
/// whose value is its remainder alone), and the stay takes the rest, so the
/// row sums to `target` (`= sum x`). Values are in Q`s`. Every link's new remainder is under
/// one unit; the stay's is minus their sum. When the stay would go
/// negative (nearly all of a row leaving with large remainders) the row is
/// rounded instead by floors and largest fractions with every entry, the
/// stay included, at least zero, and returns false if even that had to
/// relax (see the module note).
pub fn round_row(x: &[Fine], allowed: &[bool], target: i128, s: u32, y: &mut Vec<i128>, sc: &mut RoundScratch) -> bool {
    let nf = x.len() - 1;
    y.clear();
    let (mut c, mut fl_prev, mut taken) = (Fine::ZERO, 0i128, 0i128);
    for (j, xj) in x[..nf].iter().enumerate() {
        if !allowed[j] {
            y.push(0);
            continue;
        }
        c = c.plus(*xj, s);
        let yj = (c.w - fl_prev).max(0);
        fl_prev = c.w;
        taken += yj;
        y.push(yj);
    }
    if taken <= target {
        y.push(target - taken);
        return true;
    }
    round_row_by_fraction(x, allowed, target, y, sc)
}

/// The fallback of [`round_row`]: floors, then the largest fractions (ties
/// to the lower index), every entry at least zero.
fn round_row_by_fraction(x: &[Fine], allowed: &[bool], target: i128, y: &mut Vec<i128>, sc: &mut RoundScratch) -> bool {
    y.clear();
    let mut sum = 0i128;
    for (j, xj) in x.iter().enumerate() {
        let lo = if allowed[j] { xj.w.max(0) } else { 0 };
        y.push(lo);
        sum += lo;
    }
    let mut def = target - sum;
    if def >= 0 {
        sc.order.clear();
        sc.order.extend(
            (0..x.len() as u32).filter(|&j| allowed[j as usize] && x[j as usize].w >= 0 && x[j as usize].f > 0),
        );
        if def as usize <= sc.order.len() {
            if def > 0 {
                sc.order
                    .sort_unstable_by(|&a, &b| x[b as usize].f.cmp(&x[a as usize].f).then(a.cmp(&b)));
                for &j in &sc.order[..def as usize] {
                    y[j as usize] += 1;
                }
            }
            return true;
        }
        // More units than fractional entries: raise the allowed entries
        // owed the most.
        while def > 0 {
            let j = (0..x.len())
                .filter(|&j| allowed[j])
                .max_by(|&a, &b| x[a].cmp_after(y[a], x[b], y[b]).then(b.cmp(&a)))
                .expect("a row with no allowed entry");
            y[j] += 1;
            def -= 1;
        }
        return false;
    }
    // Forced zeros took more than the row holds: lower the entries owed
    // the least.
    while def < 0 {
        let j = (0..x.len())
            .filter(|&j| y[j] > 0)
            .min_by(|&a, &b| x[a].cmp_after(y[a], x[b], y[b]).then(a.cmp(&b)))
            .expect("a row summing past its target has a positive entry");
        y[j] -= 1;
        def += 1;
    }
    false
}

/// Rounds a block of `rows` rows by `m` columns (row-major `x`) so that
/// each row sums to `row_t[r]` and each column to `col_t[c]`, every entry
/// `floor(x)` or `ceil(x)` and at least zero. Greedy placement by largest
/// fraction, then augmenting paths for what greedy cannot place (a
/// bipartite flow). Returns false when no such rounding exists (the caller
/// relaxes); `y` is then unspecified.
pub fn round_block(
    x: &[Fine],
    m: usize,
    row_t: &[i64],
    col_t: &[i64],
    y: &mut Vec<i64>,
    sc: &mut RoundScratch,
) -> bool {
    let k = row_t.len();
    debug_assert_eq!(x.len(), k * m);
    y.clear();
    sc.up.clear();
    sc.row_def.clear();
    sc.col_def.clear();
    sc.col_def.extend_from_slice(col_t);
    for r in 0..k {
        let mut sum = 0;
        for c in 0..m {
            let lo = x[r * m + c].w.max(0) as i64;
            y.push(lo);
            sc.up.push(false);
            sum += lo;
            sc.col_def[c] -= lo;
        }
        sc.row_def.push(row_t[r] - sum);
    }
    if sc.row_def.iter().chain(sc.col_def.iter()).any(|&d| d < 0) {
        return false;
    }
    let raisable = |j: usize| x[j].w >= 0 && x[j].f > 0;
    sc.order.clear();
    sc.order.extend((0..(k * m) as u32).filter(|&j| raisable(j as usize)));
    sc.order
        .sort_unstable_by(|&a, &b| x[b as usize].f.cmp(&x[a as usize].f).then(a.cmp(&b)));
    for &j in &sc.order {
        let (r, c) = (j as usize / m, j as usize % m);
        if sc.row_def[r] > 0 && sc.col_def[c] > 0 {
            sc.up[j as usize] = true;
            sc.row_def[r] -= 1;
            sc.col_def[c] -= 1;
        }
    }
    // Augmenting paths: from a row lacking a unit, along a raisable entry
    // to a column, back along a raised entry to a row, until a column
    // lacking a unit is reached.
    while let Some(r0) = sc.row_def.iter().position(|&d| d > 0) {
        let nn = k + m;
        sc.prev.clear();
        sc.prev.resize(nn, u32::MAX);
        let mut queue = core::mem::take(&mut sc.queue);
        queue.clear();
        queue.push(r0);
        sc.prev[r0] = r0 as u32;
        let mut end = None;
        let mut qi = 0;
        while qi < queue.len() && end.is_none() {
            let u = queue[qi];
            qi += 1;
            if u < k {
                for c in 0..m {
                    let j = u * m + c;
                    if raisable(j) && !sc.up[j] && sc.prev[k + c] == u32::MAX {
                        sc.prev[k + c] = u as u32;
                        if sc.col_def[c] > 0 {
                            end = Some(k + c);
                            break;
                        }
                        queue.push(k + c);
                    }
                }
            } else {
                let c = u - k;
                for r in 0..k {
                    let j = r * m + c;
                    if sc.up[j] && sc.prev[r] == u32::MAX {
                        sc.prev[r] = u as u32;
                        queue.push(r);
                    }
                }
            }
        }
        sc.queue = queue;
        let Some(mut node) = end else {
            return false;
        };
        sc.col_def[node - k] -= 1;
        sc.row_def[r0] -= 1;
        while node != r0 {
            let p = sc.prev[node] as usize;
            if node >= k {
                sc.up[p * m + (node - k)] = true;
            } else {
                sc.up[node * m + (p - k)] = false;
            }
            node = p;
        }
    }
    if sc.col_def.iter().any(|&d| d != 0) {
        return false;
    }
    for j in 0..k * m {
        if sc.up[j] {
            y[j] += 1;
        }
    }
    true
}
