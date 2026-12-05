//! The integer column step (KERNEL.md section 2).
//!
//! A step is five phases, each a pure function of the arrays the previous
//! phase wrote: heads (per segment), momentum (per link), raw flux (per
//! link), outflow (per segment), limited flux (per link), apply (per
//! segment). Any visiting order and any thread count give the same bits.

use crate::columns::{BACK, CROSS_A_HI, CROSS_A_LO, CROSS_B_HI, CROSS_B_LO, Columns, DOWN, FWD, UP};
use crate::fixed::{bits_u64, bits_u128, shr_round, shr_trunc};
use crate::units::{C_MAX, C_SHIFT, HEIGHT_LIMIT, LevelConsts, OPEN};

/// How a step visits its items. Every schedule gives the same bits.
#[derive(Clone, Copy, Debug)]
pub enum Schedule<'a> {
    Sequential,
    /// Links and segments in the given orders (each a permutation).
    Order { links: &'a [u32], segments: &'a [u32] },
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

/// Phase B inputs.
struct Momentum<'a> {
    consts: LevelConsts,
    link_a: &'a [u32],
    link_b: &'a [u32],
    zf: &'a [i64],
    zc: &'a [i64],
    nb: &'a [[u32; 8]],
    head: &'a [i64],
    c: &'a [i64],
    r: &'a [i64],
    flux: &'a [i64],
}

impl Momentum<'_> {
    /// New Courant velocity and the remainder it keeps.
    #[inline]
    fn link(&self, l: usize) -> (i64, i64) {
        let (zf, zc) = (self.zf[l], self.zc[l]);
        // Hydrostatic reconstruction against the opening's floor.
        let pa = self.head[self.link_a[l] as usize].max(zf);
        let pb = self.head[self.link_b[l] as usize].max(zf);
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

        // Gravity: c -= G dP, rounded to nearest.
        let mut c1 = i128::from(c0) - shr_round(dp * i128::from(k.g_mul), k.g_shift);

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

        // Chezy friction: |c| shrinks by (c|c| Kf / h_bar), rounded up and
        // never past zero.
        if let Some((fm, fs)) = k.friction
            && c1 != 0
        {
            let mag = c1.unsigned_abs();
            let sq = (mag * mag) >> C_SHIFT; // Q60 of c^2, <= 2^58
            // sq Kf / h_bar = 2 sq Kf / h2, Kf = fm / 2^fs (fs >= 1).
            let num = (sq * fm as u128) >> (fs - 1);
            let h2u = h2.max(1) as u128;
            let dec = num.div_ceil(h2u).max(1).min(mag);
            c1 = if c1 > 0 { c1 - dec as i128 } else { c1 + dec as i128 };
        }

        let c1 = c1.clamp(-i128::from(C_MAX), i128::from(C_MAX)) as i64;

        // Static rule (KERNEL.md section 5): no single-unit transfer lowers
        // the potential at |dP| <= 1; below one quantum of kinetic energy
        // the face is at rest.
        if dp.abs() <= 1 && below_energy_quantum(c1, h2, k) {
            return (0, 0);
        }
        (c1, self.r[l])
    }
}

/// `h_bar c^2 < 2 G`, i.e. `h2 c^2 < 4 G`: the face's kinetic energy is
/// under one unit lifted one unit. With `G = g_mul / 2^(s + 60)` and `c` in
/// Q60: `h2 c_q^2 2^s < 4 g_mul 2^60`.
#[inline]
fn below_energy_quantum(c: i64, h2: i64, k: &LevelConsts) -> bool {
    if c == 0 || h2 <= 0 {
        return true;
    }
    let c2 = u128::from(c.unsigned_abs()) * u128::from(c.unsigned_abs());
    let rhs = (k.g_mul as u128) << 62; // 4 g_mul 2^60 < 2^124
    let lb = bits_u64(h2 as u64) + bits_u128(c2) + k.g_shift;
    if lb > 126 {
        // h2 c^2 2^s >= 2^(lb - 3) >= 2^124 > rhs.
        return false;
    }
    ((h2 as u128) * c2) << k.g_shift < rhs
}

/// Phase C inputs.
struct Flux<'a> {
    link_a: &'a [u32],
    link_b: &'a [u32],
    zf: &'a [i64],
    zc: &'a [i64],
    head: &'a [i64],
    /// Phase B's (velocity, remainder).
    mom: &'a [(i64, i64)],
}

impl Flux<'_> {
    /// Raw flux (positive from `a` to `b`) and remainder:
    /// `X = h_up c + r`, `F = trunc(X / 2^60)`, `r' = X - F 2^60`.
    #[inline]
    fn link(&self, l: usize) -> (i64, i64) {
        let (c, r) = self.mom[l];
        if c == 0 {
            // |r| < 2^60: nothing whole is owed.
            return (0, r);
        }
        let up = if c > 0 { self.link_a[l] } else { self.link_b[l] } as usize;
        let (zf, zc) = (self.zf[l], self.zc[l]);
        let h_up = self.head[up].max(zf).min(zc) - zf;
        if h_up == 0 {
            return (0, 0);
        }
        let x = i128::from(h_up) * i128::from(c) + i128::from(r);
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
            run(&mut sc.head[..ns], so, th, |s| head(floor[s], ceil[s], cap[s], slot_k[s], amount[s]));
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
