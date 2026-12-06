//! The integer column step (KERNEL.md section 2).
//!
//! A step is five phases, each a pure function of the arrays the previous
//! phase wrote: heads (per segment), momentum (per link), raw flux (per
//! link), outflow (per segment), limited flux (per link), apply (per
//! segment). Any visiting order and any thread count give the same bits.

use crate::columns::{BACK, CROSS_A_HI, CROSS_A_LO, CROSS_B_HI, CROSS_B_LO, Columns, DOWN, FWD, UP};
use crate::fixed::{bits_u128, shr_round, shr_trunc};
use crate::units::{C_MAX, C_SHIFT, HEIGHT_LIMIT, LevelConsts, OPEN};

/// How a step visits its items. Every schedule gives the same bits.
#[derive(Clone, Copy, Debug)]
pub enum Schedule<'a> {
    Sequential,
    /// Links and segments in the given orders (each a permutation).
    Order {
        links: &'a [u32],
        segments: &'a [u32],
    },
    /// Items split into this many contiguous ranges, one thread each.
    Threads(usize),
}

/// Phase A: the pressure head of one segment. A free surface is
/// `floor + V`; a full segment's head rises `K` a unit above capacity (the
/// slot, KERNEL.md section 6), saturating at `HEIGHT_LIMIT`.
#[inline]
pub fn head(floor: i64, ceil: i64, cap: i64, k: i64, v: i64) -> i64 {
    if cap == OPEN || v <= cap {
        floor + v
    } else {
        ceil.saturating_add((v - cap).saturating_mul(k)).min(HEIGHT_LIMIT)
    }
}

/// Phase A, second half: the amount a segment has in transit, Q60. A link's
/// remainder `r` is the fraction of a unit its exact flux has moved from
/// `a` to `b` beyond the integer delivered, so a segment's effective amount
/// is `V + (sum of r into it - sum of r out of it) / 2^60` (KERNEL.md
/// section 5, "Amounts in transit"). Returns that sum and the head it adds
/// (`K` times it above the crown).
#[inline]
fn in_transit(seg_link: &[u32], r: &[i64], v: i64, cap: i64, k: i64) -> (i128, i128) {
    let mut f = 0i128;
    for &e in seg_link {
        let x = i128::from(r[(e >> 1) as usize]);
        if e & 1 == 1 { f += x } else { f -= x }
    }
    let full = cap != OPEN && v >= cap;
    (f, if full { f * i128::from(k) } else { f })
}

/// Phase B inputs.
struct Momentum<'a> {
    consts: LevelConsts,
    link_a: &'a [u32],
    link_b: &'a [u32],
    zf: &'a [i64],
    zc: &'a [i64],
    nb: &'a [[u32; 8]],
    head: &'a [i64],
    /// Phase A: (amount in transit, head in transit), Q60.
    transit: &'a [(i128, i128)],
    amount: &'a [i64],
    cap: &'a [i64],
    slot_k: &'a [i64],
    c: &'a [i64],
    r: &'a [i64],
    flux: &'a [i64],
}

impl Momentum<'_> {
    /// New Courant velocity and the remainder it keeps.
    #[inline]
    fn link(&self, l: usize) -> (i64, i64) {
        let (zf, zc) = (self.zf[l], self.zc[l]);
        let (a, b) = (self.link_a[l] as usize, self.link_b[l] as usize);
        // Hydrostatic reconstruction against the opening's floor.
        let pa = self.head[a].max(zf);
        let pb = self.head[b].max(zf);
        if pa == zf && pb == zf {
            // A dry opening: nothing to move, nothing owed.
            return (0, 0);
        }
        let ha = pa.min(zc) - zf;
        let hb = pb.min(zc) - zf;
        let h2 = ha + hb; // 2 h_bar
        let dp = i128::from(pb) - i128::from(pa);
        let c0 = self.c[l];
        let k = &self.consts;

        // Gravity: c -= G dP, rounded to nearest, with the heads' amounts in
        // transit (above the opening floor) at 2^-20 of a unit.
        let fa = if self.head[a] > zf { self.transit[a].1 } else { 0 };
        let fb = if self.head[b] > zf { self.transit[b].1 } else { 0 };
        let df = shr_round(fb - fa, C_SHIFT - 20);
        let g = dp * i128::from(k.g_mul) + shr_round(df * i128::from(k.g_mul), 20);
        let mut c1 = i128::from(c0) - shr_round(g, k.g_shift);

        // Momentum-conservative advection: c += sum w_k (c_k - c), weights
        // m_k / max(sum m, 2 h_bar) (a convex combination).
        let f = self.flux;
        let n = &self.nb[l];
        let fl = i128::from(f[l]);
        let m = [
            (i128::from(f[n[BACK] as usize]) + fl).max(0),
            (-(fl + i128::from(f[n[FWD] as usize]))).max(0),
            (i128::from(f[n[CROSS_A_LO] as usize]) + i128::from(f[n[CROSS_B_LO] as usize])).max(0),
            (-(i128::from(f[n[CROSS_A_HI] as usize]) + i128::from(f[n[CROSS_B_HI] as usize]))).max(0),
        ];
        let sum_m = m[0] + m[1] + m[2] + m[3];
        if sum_m > 0 {
            let d = sum_m.max(i128::from(h2)) as u128;
            // Normalise the denominator to 32 bits; one reciprocal.
            let sh = bits_u128(d).saturating_sub(32);
            let dn = (d >> sh) as u64;
            let recip = (1u64 << 62) / dn;
            let targets = [n[BACK], n[FWD], n[DOWN], n[UP]];
            let mut acc = 0i128;
            for (mk, t) in m.iter().zip(targets) {
                if *mk > 0 {
                    // (m >> sh) <= dn < 2^32 and recip <= 2^62 / dn: product <= 2^62.
                    let w = (((*mk as u128 >> sh) as u64) * recip) >> 32; // Q30
                    acc += i128::from(w) * (i128::from(self.c[t as usize]) - i128::from(c0));
                }
            }
            c1 += shr_trunc(acc, 30);
        }

        // The velocity clamp, then Chezy friction: |c| shrinks by
        // (c|c| Kf / h_bar), rounded up and never past zero.
        let mut c1 = c1.clamp(-i128::from(C_MAX), i128::from(C_MAX)) as i64;
        if let Some((fm, fs)) = k.friction
            && c1 != 0
        {
            let mag = u128::from(c1.unsigned_abs());
            let sq = (mag * mag) >> C_SHIFT; // Q60 of c^2, <= 2^58
            // sq Kf / h_bar = 2 sq Kf / h2, Kf = fm / 2^fs (fs >= 1).
            let num = (sq * fm as u128) >> (fs - 1);
            let h2u = h2.max(1) as u128;
            let dec = num.div_ceil(h2u).max(1).min(mag) as i64;
            c1 = if c1 > 0 { c1 - dec } else { c1 + dec };
        }

        // Static rule (KERNEL.md section 5): when no one-unit transfer
        // across the link lowers the potential and the face's kinetic
        // energy is under the cheaper transfer's band, the face is at rest.
        if dp.abs() <= i128::from(2 * k_max(self.slot_k, self.link_a[l], self.link_b[l])) + 1 {
            let (a, b) = (self.link_a[l] as usize, self.link_b[l] as usize);
            let (va, vb) = (self.amount[a], self.amount[b]);
            let (ca, cb) = (self.cap[a], self.cap[b]);
            let (ka, kb) = (self.slot_k[a], self.slot_k[b]);
            let up = |v: i64, cap: i64, kk: i64| if cap != OPEN && v >= cap { kk } else { 1 };
            let down = |v: i64, cap: i64, kk: i64| if cap != OPEN && v > cap { kk } else { 1 };
            let band_ab = i128::from(down(va, ca, ka) + up(vb, cb, kb));
            let band_ba = i128::from(down(vb, cb, kb) + up(va, ca, ka));
            // dp = Pb - Pa.
            if -2 * dp <= band_ab && 2 * dp <= band_ba && below_band_energy(c1, h2, band_ab.min(band_ba) as u64, k) {
                return (0, 0);
            }
        }
        (c1, self.r[l])
    }
}

/// The larger slot stiffness of a link's two segments (0 for open ones):
/// a cheap bound that skips the static test for any `|dP|` past every band.
#[inline]
fn k_max(slot_k: &[i64], a: u32, b: u32) -> i64 {
    slot_k[a as usize].max(slot_k[b as usize]).max(1)
}

/// `h_bar c^2 < G band`, i.e. `h2 c^2 < 2 G band`: the face's kinetic
/// energy (`h_bar c^2 / 2G` in g unit^2) is under `band / 2`. With
/// `G = g_mul / 2^(s + 60)` and `c` in Q60: `h2 c_q^2 2^s < band g_mul 2^61`.
/// Compared on 32-bit mantissas (relative precision 2^-31).
#[inline]
fn below_band_energy(c: i64, h2: i64, band: u64, k: &LevelConsts) -> bool {
    if c == 0 || h2 <= 0 {
        return true;
    }
    let (m1, e1) = norm32(u128::from(h2 as u64));
    let (m2, e2) = norm32(u128::from(c.unsigned_abs()) * u128::from(c.unsigned_abs()));
    let (m3, e3) = norm32(u128::from(band));
    let (m4, e4) = norm32(k.g_mul as u128);
    less_scaled(
        u128::from(m1) * u128::from(m2),
        e1 + e2 + k.g_shift as i32,
        u128::from(m3) * u128::from(m4),
        e3 + e4 + 61,
    )
}

/// `x` as `m 2^e` with `m` under 2^32.
#[inline]
fn norm32(x: u128) -> (u64, i32) {
    let b = bits_u128(x);
    if b <= 32 {
        (x as u64, 0)
    } else {
        ((x >> (b - 32)) as u64, (b - 32) as i32)
    }
}

/// `m1 2^e1 < m2 2^e2` for `m` under 2^64.
#[inline]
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

/// Phase C inputs.
struct Flux<'a> {
    link_a: &'a [u32],
    link_b: &'a [u32],
    zf: &'a [i64],
    zc: &'a [i64],
    head: &'a [i64],
    transit: &'a [(i128, i128)],
    /// Phase B's (velocity, remainder).
    mom: &'a [(i64, i64)],
}

impl Flux<'_> {
    /// Raw flux (positive from `a` to `b`) and remainder:
    /// `X = h_up c + r`, `F = trunc(X / 2^60)`, `r' = X - F 2^60`, with the
    /// upwind depth including its amount in transit while its surface is
    /// inside the opening.
    #[inline]
    fn link(&self, l: usize) -> (i64, i64) {
        let (c, r) = self.mom[l];
        if c == 0 {
            // |r| < 2^60: nothing whole is owed.
            return (0, r);
        }
        let up = if c > 0 { self.link_a[l] } else { self.link_b[l] } as usize;
        let (zf, zc) = (self.zf[l], self.zc[l]);
        let p = self.head[up];
        let h_up = p.max(zf).min(zc) - zf;
        if h_up == 0 {
            return (0, 0);
        }
        let frac = if p < zc { self.transit[up].0 } else { 0 };
        let x = i128::from(h_up) * i128::from(c) + shr_trunc(frac * i128::from(c), C_SHIFT) + i128::from(r);
        let f = shr_trunc(x, C_SHIFT);
        let rem = x - (f << C_SHIFT);
        (f as i64, rem as i64)
    }
}

/// Phase D1: a segment's outgoing raw flux.
#[inline]
fn outflow(seg_link: &[u32], raw: &[(i64, i64)]) -> i128 {
    let mut o = 0i128;
    for &e in seg_link {
        let f = raw[(e >> 1) as usize].0;
        let is_b = e & 1 == 1;
        if (!is_b && f > 0) || (is_b && f < 0) {
            o += i128::from(f.unsigned_abs());
        }
    }
    o
}

/// Phase D2: a link's flux after its source's outflow limit: a source
/// giving more than it holds scales each outgoing flux to `floor(F V / O)`
/// and clears its remainders, so it gives at most `V`.
#[inline]
fn limit(l: usize, link_a: &[u32], link_b: &[u32], raw: &[(i64, i64)], out: &[i128], amount: &[i64]) -> (i64, i64) {
    let (f, r) = raw[l];
    if f == 0 {
        return (0, r);
    }
    let src = if f > 0 { link_a[l] } else { link_b[l] } as usize;
    let (o, v) = (out[src], i128::from(amount[src]));
    if o <= v {
        return (f, r);
    }
    let mag = i128::from(f.unsigned_abs()) * v / o;
    (if f > 0 { mag as i64 } else { -(mag as i64) }, 0)
}

/// Phase E: a segment's new amount.
#[inline]
fn apply(v: i64, seg_link: &[u32], lim: &[(i64, i64)]) -> i64 {
    let mut net = 0i64;
    for &e in seg_link {
        let f = lim[(e >> 1) as usize].0;
        if e & 1 == 1 { net += f } else { net -= f }
    }
    v + net
}

/// Runs `f` for every item, writing `out[i] = f(i)`, in the schedule's order.
fn run<T: Send, F: Fn(usize) -> T + Sync>(out: &mut [T], order: Option<&[u32]>, threads: usize, f: F) {
    if let Some(order) = order {
        for &i in order {
            out[i as usize] = f(i as usize);
        }
    } else if threads > 1 && out.len() > 1 {
        let chunk = out.len().div_ceil(threads);
        let f = &f;
        std::thread::scope(|s| {
            for (ci, part) in out.chunks_mut(chunk).enumerate() {
                s.spawn(move || {
                    for (j, o) in part.iter_mut().enumerate() {
                        *o = f(ci * chunk + j);
                    }
                });
            }
        });
    } else {
        for (i, o) in out.iter_mut().enumerate() {
            *o = f(i);
        }
    }
}

impl Columns {
    /// One step.
    pub fn step(&mut self) {
        self.step_with(Schedule::Sequential);
    }

    /// One step in a given schedule. The result does not depend on it.
    pub fn step_with(&mut self, schedule: Schedule) {
        let (lo, so, th) = match schedule {
            Schedule::Sequential => (None, None, 1),
            Schedule::Order { links, segments } => {
                assert_eq!(links.len(), self.n_links);
                assert_eq!(segments.len(), self.n_segments());
                (Some(links), Some(segments), 1)
            }
            Schedule::Threads(t) => (None, None, t.max(1)),
        };
        let nl = self.n_links;
        let ns = self.n_segments();
        let sc = &mut self.scratch;

        // A: heads.
        {
            let (floor, ceil, cap, slot_k, amount) = (&self.floor, &self.ceil, &self.cap, &self.slot_k, &self.amount);
            run(&mut sc.head[..ns], so, th, |s| {
                head(floor[s], ceil[s], cap[s], slot_k[s], amount[s])
            });
            let (start, links, r) = (&self.seg_link_start, &self.seg_link, &self.r);
            run(&mut sc.transit[..ns], so, th, |s| {
                in_transit(
                    &links[start[s] as usize..start[s + 1] as usize],
                    r,
                    amount[s],
                    cap[s],
                    slot_k[s],
                )
            });
        }
        // B: momentum.
        {
            let m = Momentum {
                consts: self.consts,
                link_a: &self.link_a,
                link_b: &self.link_b,
                zf: &self.zf,
                zc: &self.zc,
                nb: &self.nb,
                head: &sc.head,
                transit: &sc.transit,
                amount: &self.amount,
                cap: &self.cap,
                slot_k: &self.slot_k,
                c: &self.c,
                r: &self.r,
                flux: &self.flux,
            };
            run(&mut sc.mom[..nl], lo, th, |l| m.link(l));
        }
        // C: raw flux.
        {
            let fx = Flux {
                link_a: &self.link_a,
                link_b: &self.link_b,
                zf: &self.zf,
                zc: &self.zc,
                head: &sc.head,
                transit: &sc.transit,
                mom: &sc.mom,
            };
            run(&mut sc.raw[..nl], lo, th, |l| fx.link(l));
        }
        // D1: outflow per segment.
        {
            let (start, links, raw) = (&self.seg_link_start, &self.seg_link, &sc.raw);
            run(&mut sc.out[..ns], so, th, |s| {
                outflow(&links[start[s] as usize..start[s + 1] as usize], raw)
            });
        }
        self.limited_segments += sc.out[..ns]
            .iter()
            .zip(&self.amount)
            .filter(|&(o, &v)| *o > i128::from(v))
            .count() as u64;
        // D2: limited flux per link.
        {
            let (a, b, raw, out, amount) = (&self.link_a, &self.link_b, &sc.raw, &sc.out, &self.amount);
            run(&mut sc.lim[..nl], lo, th, |l| limit(l, a, b, raw, out, amount));
        }
        // E: apply per segment.
        {
            let (start, links, lim, amount) = (&self.seg_link_start, &self.seg_link, &sc.lim, &self.amount);
            run(&mut sc.amount_new[..ns], so, th, |s| {
                apply(amount[s], &links[start[s] as usize..start[s + 1] as usize], lim)
            });
        }
        std::mem::swap(&mut self.amount, &mut sc.amount_new);
        // New link state (the sentinel at `nl` stays zero).
        for l in 0..nl {
            self.c[l] = sc.mom[l].0;
            (self.flux[l], self.r[l]) = sc.lim[l];
        }
        // Reservoirs: restore and book.
        for &(s, v) in &self.fixed {
            let s = s as usize;
            self.ledger.boundary += i128::from(v) - i128::from(self.amount[s]);
            self.amount[s] = v;
        }
        self.steps += 1;
    }
}
