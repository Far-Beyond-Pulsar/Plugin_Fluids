//! The column arithmetic (KERNEL.md section 2): what one segment and one
//! link compute in a step. It is defined once, here. The tile step
//! (`tiles.rs`) calls it for dense links, whose inputs it finds by
//! position, and for general links, whose inputs it finds through index
//! tables.
//!
//! A segment's shape enters in two places only: [`head`] (its pressure head
//! for an amount) and [`Side::rise`] / [`Side::fall`] (how far one unit added
//! or removed moves that head). The phases read a segment through these, so
//! a segment whose storage is a table rather than a prism changes these
//! functions and nothing else.

use crate::fixed::{bits_u128, norm32, recip_below, shr_round, shr_round64, shr_trunc};
use crate::units::{C_MAX, C_SHIFT, HEIGHT_LIMIT, LevelConsts, OPEN};

/// Phase A: the pressure head of one segment. A free surface is
/// `floor + V`; a full segment's head rises `K` a unit above capacity (the
/// slot, KERNEL.md section 6), saturating at `HEIGHT_LIMIT`.
#[inline(always)]
pub fn head(floor: i64, ceil: i64, cap: i64, k: i64, v: i64) -> i64 {
    if cap == OPEN || v <= cap {
        floor + v
    } else {
        ceil.saturating_add((v - cap).saturating_mul(k)).min(HEIGHT_LIMIT)
    }
}

/// One segment as phases B and C read it.
#[derive(Clone, Copy, Debug)]
pub struct Side {
    pub head: i64,
    pub amount: i64,
    /// `ceiling - floor`, or `OPEN`.
    pub cap: i64,
    /// Slot stiffness (0 for an open segment).
    pub k: i64,
    /// Amount in transit, Q20 (KERNEL.md sections 5 and 9): the sum of
    /// [`transit_part`] of the remainders on the links into it minus those
    /// on the links out of it.
    pub transit: i64,
}

impl Side {
    /// An open segment (every dense column): no ceiling, no slot.
    #[inline(always)]
    pub fn open(floor: i64, amount: i64, transit: i64) -> Self {
        Self {
            head: floor + amount,
            amount,
            cap: OPEN,
            k: 0,
            transit,
        }
    }

    /// Head rise from adding one unit: `K` once full, else 1.
    #[inline(always)]
    pub fn rise(&self) -> i64 {
        if self.cap != OPEN && self.amount >= self.cap {
            self.k
        } else {
            1
        }
    }

    /// Head fall from removing one unit: `K` above the crown, else 1.
    #[inline(always)]
    pub fn fall(&self) -> i64 {
        if self.cap != OPEN && self.amount > self.cap {
            self.k
        } else {
            1
        }
    }

    /// Head in transit, Q20: the amount in transit times the head rise,
    /// saturating as a slot head does.
    #[inline(always)]
    fn transit_head(&self) -> i64 {
        self.transit.saturating_mul(self.rise())
    }
}

/// One link's share of its endpoints' amounts in transit: its remainder
/// (Q60) rounded to Q20. Its rounding error is under 2^-21 of a unit.
#[inline(always)]
pub fn transit_part(r: i64) -> i64 {
    shr_round64(r, C_SHIFT - 20)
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
    pub zf: i64,
    pub zc: i64,
    pub a: Side,
    pub b: Side,
    /// The link's velocity (Q60), remainder (Q60) and last flux.
    pub c: i64,
    pub r: i64,
    pub flux: i64,
    pub nf: [i64; 6],
    pub nc: [i64; 4],
}

/// Phase B: a link's new Courant velocity and the remainder it keeps.
#[inline(always)]
pub fn momentum(l: &LinkIn, k: &LevelConsts) -> (i64, i64) {
    let (zf, zc) = (l.zf, l.zc);
    // Hydrostatic reconstruction against the opening's floor.
    let pa = l.a.head.max(zf);
    let pb = l.b.head.max(zf);
    if pa == zf && pb == zf {
        // A dry opening: nothing to move, nothing owed.
        return (0, 0);
    }
    let ha = pa.min(zc) - zf;
    let hb = pb.min(zc) - zf;
    let h2 = ha + hb; // 2 h_bar
    // Heads lie within +-2^62 (UNITS.md), so their difference fits i64.
    let dp = pb - pa;
    let c0 = l.c;

    // Gravity: c -= G dP, rounded to nearest, with the heads' amounts in
    // transit (above the opening floor) at 2^-20 of a unit.
    let fa = if l.a.head > zf { l.a.transit_head() } else { 0 };
    let fb = if l.b.head > zf { l.b.transit_head() } else { 0 };
    let df = fb.saturating_sub(fa);
    let gm = i128::from(k.g_mul);
    let g = i128::from(dp) * gm + shr_round(i128::from(df) * gm, 20);
    let mut c1 = i128::from(c0) - shr_round(g, k.g_shift);

    // Momentum-conservative advection: c += sum w_k (c_k - c), weights
    // m_k / max(sum m, 2 h_bar) (a convex combination).
    // Fluxes are under 2^62 in magnitude (UNITS.md), so a pair's sum fits.
    let (fl, nf) = (l.flux, &l.nf);
    let m = [
        (nf[NF_BACK] + fl).max(0) as u64,
        (-(fl + nf[NF_FWD])).max(0) as u64,
        (nf[NF_A_LO] + nf[NF_B_LO]).max(0) as u64,
        (-(nf[NF_A_HI] + nf[NF_B_HI])).max(0) as u64,
    ];
    let sum_m = m.iter().map(|&x| u128::from(x)).sum::<u128>();
    if sum_m > 0 {
        let d = sum_m.max(h2 as u128);
        // Normalise the denominator to [2^31, 2^32), every m_k with it
        // (m_k <= d, so each stays under 2^32); one reciprocal from below.
        let b = bits_u128(d);
        let (up, down) = if b >= 32 { (0, b - 32) } else { (32 - b, 0) };
        let recip = recip_below(((d >> down) as u64) << up);
        let mut acc = 0i128;
        for (mk, ck) in m.iter().zip(l.nc) {
            // (m << up >> down) recip <= 2^62: the weight is at most 2^30.
            let w = (((mk >> down) << up) * recip) >> 32; // Q30
            acc += i128::from(w) * i128::from(ck - c0);
        }
        c1 += shr_trunc(acc, 30);
    }

    // The velocity clamp, then Chezy friction (which only shrinks |c|).
    let mut c1 = c1.clamp(-i128::from(C_MAX), i128::from(C_MAX)) as i64;
    if let Some(fr) = k.friction
        && c1 != 0
    {
        let dec = friction(c1.unsigned_abs(), h2.max(1) as u64, fr) as i64;
        c1 = if c1 > 0 { c1 - dec } else { c1 + dec };
    }

    // Static rule (KERNEL.md section 5): when no one-unit transfer across
    // the link lowers the potential and the face's kinetic energy is under
    // the cheaper transfer's band, the face is at rest.
    // A transfer from a to b is downhill only if 2 (Pa - Pb) > band_ab.
    let band_ab = l.a.fall() + l.b.rise();
    let band_ba = l.b.fall() + l.a.rise();
    // The first test bounds |dp| so the doubled comparisons cannot overflow.
    if dp.abs() <= band_ab.max(band_ba)
        && -2 * dp <= band_ab
        && 2 * dp <= band_ba
        && below_band_energy(c1, h2, band_ab.min(band_ba) as u64, k)
    {
        return (0, 0);
    }
    (c1, l.r)
}

/// The Chezy decrement of `|c| = mag` on a link with `2 h_bar = h2`:
/// `ceil(2 (c^2 >> 60) Kf / h2)` computed with `Kf`'s and `1 / h2`'s 32-bit
/// mantissas (under the exact value by a relative 2^-28 at most, KERNEL.md section 9), at least one
/// count and never past zero.
#[inline(always)]
fn friction(mag: u64, h2: u64, (fm, fe): (u64, i32)) -> u64 {
    let sq = ((u128::from(mag) * u128::from(mag)) >> C_SHIFT) as u64; // <= 2^58
    // h2 ~ hn 2^eh with hn in [2^31, 2^32); 1 / hn ~ rh / 2^62.
    let b = 64 - h2.leading_zeros();
    let eh = b as i32 - 32;
    let hn = if eh <= 0 { h2 << -eh } else { h2 >> eh };
    let rh = recip_below(hn); // (2^30, 2^31]
    // sq fm rh < 2^58 2^32 2^31, split so every product is u64 x u64.
    let p = u128::from(sq) * u128::from(fm);
    let q = ((u128::from((p >> 32) as u64) * u128::from(rh)) << 32) + u128::from((p as u64 & 0xFFFF_FFFF) * rh);
    // dec = 2 sq (fm / 2^fe) (rh / 2^(62 + eh)) = q / 2^s; s >= 1 since
    // fe >= -29 and eh >= -31.
    let s = fe + eh + 61;
    let dec = if s >= 128 {
        u128::from(q > 0)
    } else {
        (q >> s) + u128::from(q & ((1u128 << s) - 1) != 0)
    };
    dec.clamp(1, u128::from(mag)) as u64
}

/// `h_bar c^2 < G band`, i.e. `h2 c^2 < 2 G band`: the face's kinetic
/// energy (`h_bar c^2 / 2G` in g unit^2) is under `band / 2`. With
/// `G = g_mul / 2^(s + 60)` and `c` in Q60: `h2 c_q^2 2^s < band g_mul 2^61`.
/// Compared on 32-bit mantissas (relative precision 2^-31).
#[inline(always)]
fn below_band_energy(c: i64, h2: i64, band: u64, k: &LevelConsts) -> bool {
    if c == 0 || h2 <= 0 {
        return true;
    }
    let (m1, e1) = norm32(u128::from(h2 as u64));
    let mag = c.unsigned_abs();
    let (m2, e2) = norm32(u128::from(mag) * u128::from(mag));
    let (m3, e3) = norm32(u128::from(band));
    let (m4, e4) = k.g_norm;
    less_scaled(
        u128::from(m1) * u128::from(m2),
        e1 + e2 + k.g_shift as i32,
        u128::from(m3) * u128::from(m4),
        e3 + e4 + 61,
    )
}

/// `m1 2^e1 < m2 2^e2` for `m` under 2^64.
#[inline(always)]
fn less_scaled(m1: u128, e1: i32, m2: u128, e2: i32) -> bool {
    if m1 == 0 {
        return m2 > 0;
    }
    if m2 == 0 {
        return false;
    }
    let (b1, b2) = (bits_u128(m1) as i32 + e1, bits_u128(m2) as i32 + e2);
    if b1 != b2 {
        return b1 < b2;
    }
    // Same magnitude: align to 64 significant bits.
    let a1 = m1 << (64 - bits_u128(m1));
    let a2 = m2 << (64 - bits_u128(m2));
    a1 < a2
}

/// Phase C: raw flux (positive from `a` to `b`) and remainder:
/// `X = h_up c + r`, `F = trunc(X / 2^60)`, `r' = X - F 2^60`, with the
/// upwind depth including its amount in transit while its surface is
/// inside the opening.
#[inline(always)]
pub fn flux(zf: i64, zc: i64, a: &Side, b: &Side, c: i64, r: i64) -> (i64, i64) {
    if c == 0 {
        // |r| < 2^60: nothing whole is owed.
        return (0, r);
    }
    let up = if c > 0 { a } else { b };
    let p = up.head;
    let h_up = p.max(zf).min(zc) - zf;
    if h_up == 0 {
        return (0, 0);
    }
    let frac = if p < zc { up.transit } else { 0 };
    let x = i128::from(h_up) * i128::from(c) + shr_trunc(i128::from(frac) * i128::from(c), 20) + i128::from(r);
    let f = shr_trunc(x, C_SHIFT);
    (f as i64, (x - (f << C_SHIFT)) as i64)
}

/// Phase D1: what a raw flux adds to the outflow of its source (`a` if
/// positive, `b` if negative), as `(to a, to b)`.
#[inline(always)]
pub fn outflow(f: i64) -> (i128, i128) {
    let m = i128::from(f.unsigned_abs());
    if f > 0 { (m, 0) } else { (0, m) }
}

/// Phase D2: a link's flux after its source's outflow limit. A source
/// giving more than it holds scales each outgoing flux to `floor(F V / O)`
/// and clears its remainders, so it gives at most `V`. `a` and `b` are the
/// endpoints' (outflow, amount).
#[inline(always)]
pub fn limit((f, r): (i64, i64), a: (i128, i64), b: (i128, i64)) -> (i64, i64) {
    if f == 0 {
        return (0, r);
    }
    let (o, v) = if f > 0 { a } else { b };
    let v = i128::from(v);
    if o <= v {
        return (f, r);
    }
    let mag = (i128::from(f.unsigned_abs()) * v / o) as i64;
    (if f > 0 { mag } else { -mag }, 0)
}
