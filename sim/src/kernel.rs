//! The column arithmetic (KERNEL.md section 2): what one segment and one
//! link compute in a step. It is defined once, here. The tile step
//! (`tiles::dense`) calls it for dense links, whose inputs it finds by
//! position, and for general links, whose inputs it finds through index
//! tables.
//!
//! A segment's shape enters in two places only: [`head`] (its pressure head
//! for an amount) and [`Side::rise`] / [`Side::fall`] (how far one unit added
//! or removed moves that head). The phases read a segment through these, so
//! a segment whose storage is a table rather than a prism changes these
//! functions and nothing else.
//!
//! Every product here is at most 64 bits wide (KERNEL.md section 9). Phase
//! C, D and E ([`flux`], [`outflow`], [`limit`]) are functions of one
//! amount-like quantity, the link's transport velocity and one remainder.

use crate::fixed::{Recip, mul_less, shr_round, shr_trunc};
use crate::units::{C_MAX, C_SHIFT, CT_SHIFT, HEIGHT_LIMIT, LevelConsts, OPEN, R_SHIFT, T_SHIFT};

/// Phase A: the pressure head of one segment, in delta. A free surface is
/// `floor + V`; a full segment's head rises `K` a unit above capacity (the
/// slot, KERNEL.md section 6). Both saturate at `HEIGHT_LIMIT`.
#[inline(always)]
pub fn head(floor: i32, ceil: i32, cap: i32, k: i32, v: i32) -> i32 {
    let h = if cap == OPEN || v <= cap {
        i64::from(floor) + i64::from(v)
    } else {
        i64::from(ceil) + i64::from(v - cap) * i64::from(k)
    };
    h.min(i64::from(HEIGHT_LIMIT)) as i32
}

/// The head of an open segment: [`head`] with no ceiling.
#[inline(always)]
pub fn open_head(floor: i32, v: i32) -> i32 {
    (i64::from(floor) + i64::from(v)).min(i64::from(HEIGHT_LIMIT)) as i32
}

/// The transport velocity (Q30): the stored velocity (Q62) truncated toward
/// zero to its high word. The flux, friction and the rest rule read it.
#[inline(always)]
pub fn transport(c: i64) -> i64 {
    shr_trunc(c, C_SHIFT - CT_SHIFT)
}

/// One segment as phases B and C read it.
#[derive(Clone, Copy, Debug)]
pub struct Side {
    pub head: i32,
    pub amount: i32,
    /// `ceiling - floor`, or `OPEN`.
    pub cap: i32,
    /// Slot stiffness (0 for an open segment).
    pub k: i32,
    /// Amount in transit (Q16, KERNEL.md sections 5 and 9): the sum of
    /// [`transit_part`] of the remainders on the links into it minus those
    /// on the links out of it.
    pub transit: i32,
}

impl Side {
    /// An open segment (every dense column): no ceiling, no slot. Its
    /// amount is read only through `rise` and `fall`, which are 1.
    #[inline(always)]
    pub fn open(head: i32, transit: i32) -> Self {
        Self {
            head,
            amount: 0,
            cap: OPEN,
            k: 0,
            transit,
        }
    }

    /// Head rise from adding one unit: `K` once full, else 1.
    #[inline(always)]
    pub fn rise(&self) -> i64 {
        if self.cap != OPEN && self.amount >= self.cap {
            i64::from(self.k)
        } else {
            1
        }
    }

    /// Head fall from removing one unit: `K` above the crown, else 1.
    #[inline(always)]
    pub fn fall(&self) -> i64 {
        if self.cap != OPEN && self.amount > self.cap {
            i64::from(self.k)
        } else {
            1
        }
    }

    /// Head in transit, Q16: the amount in transit times the head rise.
    /// At most `2^18 x 2^31`.
    #[inline(always)]
    fn transit_head(&self) -> i64 {
        i64::from(self.transit) * self.rise()
    }
}

/// One link's share of its endpoints' amounts in transit: its remainder
/// (Q30) rounded to Q16, at most 2^16 in magnitude. Its rounding error is
/// under 2^-17 of a unit.
#[inline(always)]
pub fn transit_part(r: i32) -> i32 {
    shr_round(i64::from(r), R_SHIFT - T_SHIFT) as i32
}

/// Neighbour fluxes of a link, in [`LinkIn::nf`]: the same-axis link into
/// `a`, the one out of `b`, then the cross-axis links on `a`'s and `b`'s low
/// side, then on their high side.
pub const NF_BACK: usize = 0;
pub const NF_FWD: usize = 1;
pub const NF_A_LO: usize = 2;
pub const NF_B_LO: usize = 3;
pub const NF_A_HI: usize = 4;
pub const NF_B_HI: usize = 5;
/// Neighbour velocities, in [`LinkIn::nc`]: back, forward, and the parallel
/// links one row down and up.
pub const NC_BACK: usize = 0;
pub const NC_FWD: usize = 1;
pub const NC_DOWN: usize = 2;
pub const NC_UP: usize = 3;

/// Everything one link's momentum reads (phase B).
#[derive(Clone, Copy, Debug)]
pub struct LinkIn {
    /// The opening `[zf, zc)`.
    pub zf: i32,
    pub zc: i32,
    pub a: Side,
    pub b: Side,
    /// The link's velocity (Q62), remainder (Q30) and last flux.
    pub c: i64,
    pub r: i32,
    pub flux: i32,
    pub nf: [i32; 6],
    pub nc: [i64; 4],
    /// Chezy friction of the link, `Kf = m / 2^e` per delta of depth
    /// ([`LevelConsts::kf`]); `m = 0` for none.
    pub kf: (u64, i32),
}

/// Gravity's change of the velocity for a head difference `x` (Q16 delta):
/// `G x` in Q62, rounded once, saturated at one Courant (2^62), symmetric
/// under negation. Two products: the whole delta (at most `g_sat`) and the
/// fraction (under 2^16), each against `g62` (KERNEL.md section 9).
#[inline(always)]
pub fn gravity(x: i64, k: &LevelConsts) -> i64 {
    let s = x >> 63;
    let ax = ((x ^ s) - s) as u64;
    let whole = (ax >> T_SHIFT).min(k.g_sat);
    let frac = ax & ((1 << T_SHIFT) - 1);
    let g = k.g62 as u64;
    let gx = (whole * g + ((frac * g + (1 << (T_SHIFT - 1))) >> T_SHIFT)).min(1 << 62) as i64;
    (gx ^ s) - s
}

/// Phase B: a link's new velocity (Q62) and the remainder it keeps.
#[inline(always)]
pub fn momentum(l: &LinkIn, k: &LevelConsts) -> (i64, i32) {
    let (c, keep) = momentum_keep(l, k);
    (c, if keep { l.r } else { 0 })
}

/// Phase B: a link's new velocity (Q62), and whether the link keeps its
/// remainders (false at rest and over a dry opening). A link moving
/// several components keeps or clears all of their remainders together.
#[inline(always)]
pub fn momentum_keep(l: &LinkIn, k: &LevelConsts) -> (i64, bool) {
    let (zf, zc) = (l.zf, l.zc);
    // Hydrostatic reconstruction against the opening's floor.
    let pa = l.a.head.max(zf);
    let pb = l.b.head.max(zf);
    if pa == zf && pb == zf {
        // A dry opening: nothing to move, nothing owed.
        return (0, false);
    }
    // Heads lie within +-HEIGHT_LIMIT, so depths and differences fit i32;
    // their sums are taken in i64.
    let ha = i64::from(pa.min(zc)) - i64::from(zf);
    let hb = i64::from(pb.min(zc)) - i64::from(zf);
    let h2 = ha + hb; // 2 h_bar
    let dp = i64::from(pb) - i64::from(pa);
    let c0 = l.c;

    // Gravity with the heads' amounts in transit (above the opening floor).
    let fa = if l.a.head > zf { l.a.transit_head() } else { 0 };
    let fb = if l.b.head > zf { l.b.transit_head() } else { 0 };
    let g = gravity((dp << T_SHIFT) + (fb - fa), k);

    // The reciprocal of 2 h_bar: friction's, and advection's when the
    // neighbour fluxes are under 2 h_bar (KERNEL.md section 9). Formed once,
    // when either needs it.
    let mut rh: Option<Recip> = None;

    // Momentum-conservative advection: c += sum w_k (c_k - c), weights
    // m_k / max(sum m, 2 h_bar) (a convex combination). Fluxes are at most
    // 2^30 + 2 (UNITS.md), so a pair's sum fits i64 with room.
    let (fl, nf) = (i64::from(l.flux), &l.nf);
    let m = [
        (i64::from(nf[NF_BACK]) + fl).max(0) as u64,
        (-(fl + i64::from(nf[NF_FWD]))).max(0) as u64,
        (i64::from(nf[NF_A_LO]) + i64::from(nf[NF_B_LO])).max(0) as u64,
        (-(i64::from(nf[NF_A_HI]) + i64::from(nf[NF_B_HI]))).max(0) as u64,
    ];
    let sum_m = m[0] + m[1] + m[2] + m[3];
    let mut acc = 0i64;
    if sum_m > 0 {
        let r = if sum_m <= h2 as u64 {
            *rh.insert(Recip::of(h2 as u64))
        } else {
            Recip::of(sum_m)
        };
        for (mk, ck) in m.iter().zip(l.nc) {
            // m_k <= the normalised denominator, so the weight is at most
            // 2^32 (Q32), and the weights sum to at most 2^32.
            let w = ((r.norm(*mk) * r.m) >> 30) as i64;
            // The difference's high word, toward zero: each term moves c
            // toward c_k by at most the exact amount.
            acc += w * shr_trunc(ck - c0, C_SHIFT - CT_SHIFT);
        }
    }
    // c0 + acc is a convex combination of velocities under C_MAX, so
    // subtracting gravity (at most 2^62) stays inside i64.
    let mut c1 = (c0 + acc - g).clamp(-C_MAX, C_MAX);

    // Semi-implicit Chezy friction and the settle drag (KERNEL.md section
    // 7): c1 / (1 + tau + lambda), which only shrinks |c|. Friction acts
    // while the old velocity is not zero. The drag acts on a link that is
    // moving, under the settle speed, and not driven: not accelerated in
    // its direction of motion (c1 of c0's sign and larger). Never with the
    // drag off, where `settle_ct` is 0.
    let old = transport(c0).unsigned_abs();
    let driven = (c1 ^ c0) >= 0 && c1.unsigned_abs() > c0.unsigned_abs();
    let lambda = if c0 != 0 && old < k.settle_ct && !driven {
        k.settle_lambda
    } else {
        0
    };
    let fric = l.kf.0 != 0 && old != 0;
    if c1 != 0 && (fric || lambda != 0) {
        let tau = if fric {
            tau(old, rh.unwrap_or_else(|| Recip::of(h2 as u64)), l.kf)
        } else {
            0
        };
        // tau <= 2^62 and lambda < 2^52: the sum saturates at 2^62.
        let dec = decrement(c1.unsigned_abs(), (tau + lambda).min(1 << 62)) as i64;
        // c1 - sign(c1) dec, with no branch on the sign.
        let s = c1 >> 63;
        c1 -= (dec ^ s) - s;
    }

    // Static rule (KERNEL.md section 5): when no one-unit transfer across
    // the link lowers the potential and the face's kinetic energy is under
    // the cheaper transfer's band, the face is at rest.
    // A transfer from a to b is downhill only if 2 (Pa - Pb) > band_ab.
    let band_ab = l.a.fall() + l.b.rise();
    let band_ba = l.b.fall() + l.a.rise();
    if -2 * dp <= band_ab && 2 * dp <= band_ba && below_band_energy(c1, h2, band_ab.min(band_ba), k) {
        return (0, false);
    }
    (c1, true)
}

/// The friction term `tau = kappa |c_old|` of the semi-implicit Chezy law
/// (Bates, Horritt and Fewtrell 2010), `kappa = Kf / h_bar`, in Q32,
/// saturating at 2^62. `old` is `|c_old|` as a transport velocity (Q30),
/// `rh` the reciprocal of `h2 = 2 h_bar`. With `c_t = c 2^30`, `tau` in Q32
/// is `8 Kf c_t / h2`. Every product is at most 64 bits (KERNEL.md section
/// 9) and every truncation is from below.
#[inline(always)]
fn tau(old: u64, rh: Recip, (fm, fe): (u64, i32)) -> u64 {
    let p = fm * old; // < 2^32 x 2^29
    let es = (64 - p.leading_zeros()).saturating_sub(32);
    let q = (p >> es) * rh.m; // < 2^32 x 2^31
    // tau = 8 (p / 2^fe) (rh.m / 2^(62 + rh.e)) = q 2^(es + 3 - 62 - fe - rh.e).
    let s = 59 + fe + rh.e - es as i32;
    if s <= 0 {
        if (q.leading_zeros() as i32) < 2 - s {
            1u64 << 62
        } else {
            q << -s
        }
    } else if s >= 64 {
        0
    } else {
        q >> s
    }
}

/// The decrement of `|c| = mag` (Q62) under `c' = c / (1 + x)`, `x` in
/// Q32: `ceil(mag W / 2^32)` with `W = x / (1 + x)` ([`factor`]), formed
/// from the two 32-bit halves of `mag` (under 2^61), clamped to `[1, mag]`:
/// at least one count and never past zero. `x = 0` (a `tau` under one
/// count) takes one count.
#[inline(always)]
pub fn decrement(mag: u64, x: u64) -> u64 {
    if x == 0 {
        return 1;
    }
    let w = factor(x);
    let (hi, lo) = (mag >> 32, mag & 0xFFFF_FFFF);
    let dec = hi * w + ((lo * w + 0xFFFF_FFFF) >> 32);
    dec.clamp(1, mag)
}

/// `x` (Q32) under which [`factor`] uses the series: `2^-7`. The series
/// `x - x^2 + x^3 - x^4` omits `x^5 / (1 + x)`, under one count of Q32
/// exactly while `x < 2^-6.4`; `2^-7` is the largest power of two below
/// (KERNEL.md section 7).
pub const SERIES_LIMIT: u64 = 1 << 25;

/// `W = x / (1 + x)` in Q32 for `x` in Q32, `0 < x <= 2^63 - 2^33`: the
/// series while `x < SERIES_LIMIT`, the reciprocal at and above it. Two
/// evaluations of one function, each within its derived error (KERNEL.md
/// section 7).
#[inline(always)]
pub fn factor(x: u64) -> u64 {
    if x < SERIES_LIMIT {
        factor_series(x)
    } else {
        factor_recip(x)
    }
}

/// `W = x / (1 + x)` from the alternating series in Horner form,
/// `x (1 - x (1 - x (1 - x)))`, as three products of `x` (under 2^25) by a
/// value under 2^25, each truncated: within `(-(t + 2^32 t^5), 1 + t^2)`
/// counts of the exact quotient, `t = x / 2^32` (KERNEL.md section 7).
/// `x < SERIES_LIMIT`.
#[inline(always)]
pub fn factor_series(x: u64) -> u64 {
    debug_assert!(x < SERIES_LIMIT);
    let q = x - ((x * x) >> 32);
    let q = x - ((x * q) >> 32);
    x - ((x * q) >> 32)
}

/// `W = x / (1 + x)` from the reciprocal of `2^32 + x`, `x` normalised
/// with the denominator as the advection weights are: at most 2^32 and
/// never above the exact quotient. Below 2^32 it is within `2 + 3 x /
/// 2^31` counts of it (KERNEL.md section 7).
#[inline(always)]
pub fn factor_recip(x: u64) -> u64 {
    let r = Recip::of((1u64 << 32) + x);
    (r.norm(x) * r.m) >> 30
}

/// `h_bar c^2 < G band`: the face's kinetic energy (`h_bar c^2 / 2G` in g
/// unit^2) is under `band / 2`. With `c = c_t / 2^30` and `G = g62 / 2^62`:
/// `2 h2 c_t^2 < band g62`, compared exactly in 64-bit words.
#[inline(always)]
fn below_band_energy(c: i64, h2: i64, band: i64, k: &LevelConsts) -> bool {
    let ct = transport(c).unsigned_abs();
    mul_less(2 * h2 as u64, ct * ct, band as u64, k.g62 as u64)
}

/// What phase C finds on a link before any remainder is added.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Share {
    /// No transport velocity: nothing whole moves, every remainder stays.
    Still,
    /// The upwind side is dry within the opening: nothing moves and every
    /// remainder is cleared.
    Dry,
    /// The link carries `x0 = h_up c_t` (Q30, signed, the upwind depth
    /// including its amount in transit while its surface is inside the
    /// opening) out of `a` if `up_a`, else out of `b`.
    Move { x0: i64, up_a: bool },
}

/// Phase C, first half: the link's share of its upwind segment.
#[inline(always)]
pub fn share(zf: i32, zc: i32, a: &Side, b: &Side, c: i64) -> Share {
    let ct = transport(c);
    if ct == 0 {
        return Share::Still;
    }
    let up = if c > 0 { a } else { b };
    let p = up.head;
    let h_up = i64::from(p.max(zf).min(zc)) - i64::from(zf);
    if h_up == 0 {
        return Share::Dry;
    }
    let frac = if p < zc { i64::from(up.transit) } else { 0 };
    Share::Move {
        x0: h_up * ct + shr_trunc(frac * ct, T_SHIFT),
        up_a: c > 0,
    }
}

/// Phase C, second half: a component's flux and remainder from its share
/// `x` (Q30, signed) and its remainder `r`: `X = x + r`, `F = trunc(X / 2^30)`,
/// `r' = X - F 2^30`.
#[inline(always)]
pub fn carry(x: i64, r: i32) -> (i32, i32) {
    let x = x + i64::from(r);
    let f = shr_trunc(x, R_SHIFT);
    (f as i32, (x - (f << R_SHIFT)) as i32)
}

/// Phase C: raw flux (positive from `a` to `b`) and remainder of a link
/// that moves one component, the whole amount: [`share`] then [`carry`].
#[inline(always)]
pub fn flux(zf: i32, zc: i32, a: &Side, b: &Side, c: i64, r: i32) -> (i32, i32) {
    match share(zf, zc, a, b, c) {
        Share::Still => (0, r),
        Share::Dry => (0, 0),
        Share::Move { x0, .. } => carry(x0, r),
    }
}

/// Phase D1: what a raw flux adds to the outflow of its source (`a` if
/// positive, `b` if negative), as `(to a, to b)`.
#[inline(always)]
pub fn outflow(f: i32) -> (i64, i64) {
    let m = i64::from(f.unsigned_abs());
    if f > 0 { (m, 0) } else { (0, m) }
}

/// Phase D2: a link's flux after its source's outflow limit. A source
/// giving more than it holds scales each outgoing flux to `floor(F V / O)`
/// and clears its remainders, so it gives at most `V`. `a` and `b` are the
/// endpoints' (outflow, amount).
#[inline(always)]
pub fn limit((f, r): (i32, i32), a: (i64, i32), b: (i64, i32)) -> (i32, i32) {
    if f == 0 {
        return (0, r);
    }
    let (o, v) = if f > 0 { a } else { b };
    let v = i64::from(v);
    if o <= v {
        return (f, r);
    }
    // |F| <= 2^30 + 2 and V < 2^31: the product fits 63 bits.
    let mag = (i64::from(f.unsigned_abs()) * v / o) as i32;
    (if f > 0 { mag } else { -mag }, 0)
}

/// Phase E: a segment's new amount from its old amount and the net of its
/// limited fluxes (at most four outgoing, each at most `V`'s share, and
/// inflows). Refuses an amount past `i32` (131 km of depth): the domain
/// would have left the kernel's range (UNITS.md, "Amounts").
#[inline(always)]
pub fn apply(v: i32, net: i64) -> i32 {
    let n = i64::from(v) + net;
    assert!(n <= i64::from(i32::MAX), "an amount passed 2^31 level units");
    n as i32
}

/// [`apply`] over a row: `out[i] = apply(v[i], net[i])`, with the refusal
/// tested once on the row's largest new amount, so the loop has no exit
/// and the compiler can vectorise it. The same values and the same
/// refusal as [`apply`].
#[inline(always)]
pub fn apply_row(v: &[i32], net: &[i64], out: &mut [i32]) {
    let len = out.len();
    let (v, net) = (&v[..len], &net[..len]);
    let mut hi = i64::MIN;
    for i in 0..len {
        let n = i64::from(v[i]) + net[i];
        hi = hi.max(n);
        out[i] = n as i32;
    }
    assert!(hi <= i64::from(i32::MAX), "an amount passed 2^31 level units");
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The ends of `head` and `gravity`: a slot head saturates at
    /// `HEIGHT_LIMIT` at the stiffest slot and the largest amount, and
    /// gravity for the largest head difference is the rounded product
    /// `G x`, saturated at one Courant, symmetric under negation, at the
    /// fewest and the most substeps.
    #[test]
    fn heads_and_gravity_saturate() {
        let top = HEIGHT_LIMIT - 2;
        assert_eq!(head(top - 1, top, 1, i32::MAX, i32::MAX), HEIGHT_LIMIT);
        assert_eq!(head(top - 1, top, 1, i32::MAX, 2), HEIGHT_LIMIT);
        assert_eq!(head(-HEIGHT_LIMIT, -HEIGHT_LIMIT + 1, 1, 1 << 30, 2), 2);
        assert_eq!(open_head(HEIGHT_LIMIT - 1, i32::MAX), HEIGHT_LIMIT);
        for n in [1, crate::units::MAX_SUBSTEPS] {
            let k = LevelConsts::new(0, n);
            // |dP| < 2^31 delta in Q16, plus the widest transit head: the
            // rounded product, saturated at one Courant (at n = 1; at
            // n = 4096 it is 2^52.8).
            let x = (1i64 << (31 + T_SHIFT)) + (1i64 << 49);
            let exact = ((x as u128 * k.g62 as u128 + (1 << 15)) >> 16).min(1 << 62) as i64;
            assert_eq!(gravity(x, &k), exact);
            assert_eq!(gravity(-x, &k), -exact);
            assert_eq!(exact == 1 << 62, n == 1);
            assert_eq!(gravity(1, &k), -gravity(-1, &k));
        }
    }

    /// [`apply_row`] equals [`apply`] on every element of a row, and
    /// refuses exactly the rows where `apply` refuses an element: rows of
    /// zero and largest amounts with nets that land on, under and one past
    /// `i32::MAX`.
    #[test]
    fn apply_row_is_apply() {
        let mut s = 0xdead_beef_cafe_f00du64;
        let mut next = || {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            s
        };
        for round in 0..8_000 {
            let len = 1 + (next() % 40) as usize;
            let mut v = vec![0i32; len];
            let mut net = vec![0i64; len];
            for i in 0..len {
                v[i] = match next() % 4 {
                    0 => 0,
                    1 => i32::MAX,
                    _ => (next() >> 33) as i32,
                };
                let room = i64::from(i32::MAX) - i64::from(v[i]);
                net[i] = match next() % 5 {
                    0 => room,
                    1 => -i64::from(v[i]),
                    2 => -((next() % (u64::from(v[i] as u32) + 1)) as i64),
                    _ => (next() % (room as u64 + 1)) as i64,
                };
            }
            // One row in sixty-four has an element one past the largest amount.
            if round % 64 == 0 {
                let i = (next() % len as u64) as usize;
                net[i] = i64::from(i32::MAX) - i64::from(v[i]) + 1;
            }
            let scalar =
                std::panic::catch_unwind(|| v.iter().zip(&net).map(|(&a, &n)| apply(a, n)).collect::<Vec<_>>());
            let mut out = vec![0i32; len];
            let row = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| apply_row(&v, &net, &mut out)));
            match scalar {
                Ok(want) => {
                    assert!(row.is_ok());
                    assert_eq!(out, want);
                }
                Err(_) => assert!(row.is_err() && round % 64 == 0),
            }
        }
    }
}
