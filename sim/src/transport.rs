//! Moving a mixed cell's contents with the kernel's fluxes (SUBSTANCES.md
//! section 6.1).
//!
//! A step is two phases, as the kernel's are. Phase 1, per segment:
//! [`split_outflow`] turns the integer fluxes leaving it into one packet a
//! link (whole units of each substance and an energy) and keeps the rest.
//! Phase 2, per segment: [`receive`] adds the packets arriving. Each phase
//! writes only its own segment and reads only the previous phase's output,
//! and phase 2 is integer addition into slots kept in id order, so any
//! visiting order and thread count give the same bits.
//!
//! The split rounds the proportional matrix `x[s][l] = a_s F_l / V` (one
//! column a link and a last column for what stays) plus the remainder
//! `lambda[s][l]` each entry carried from the last step
//! ([`crate::round`]): every entry is the floor or the ceiling of its value,
//! rows sum to the slots' amounts and columns to the fluxes, exactly, and
//! the new remainder is what was not delivered. So over any span of steps
//! each substance has left over each link its exact proportional share to
//! within one unit, however small that share is a step: a dilute substance
//! moves with the flow. Energy is split the same way by heat capacity.

// Rows, links and their remainders are indexed together by link.
#![allow(clippy::needless_range_loop)]

use crate::cell::{LAMBDA_SHIFT, Peek, View, scale};
use crate::round::{Fine, RoundScratch, round_block, round_row};
use crate::substance::{Compiled, Phase, SubstanceId};
use crate::wide::{Recip, U256, mul_div};

const S: u32 = LAMBDA_SHIFT;

/// Items a packet holds inline, as a cell holds its slots.
pub const INLINE_ITEMS: usize = 4;

/// What one link carries in one step: whole units of each substance,
/// ascending by id with no zero entries, and a sensible energy. Up to
/// [`INLINE_ITEMS`] items are stored in the packet itself, so writing and
/// reading packets touches no heap in the common case.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Packet {
    n: u8,
    inline: [(SubstanceId, i64); INLINE_ITEMS],
    more: Vec<(SubstanceId, i64)>,
    /// Sensible energy quanta.
    pub energy: u128,
}

impl Packet {
    pub fn clear(&mut self) {
        self.n = 0;
        self.more.clear();
        self.energy = 0;
    }

    /// (substance, whole units), ascending by id.
    pub fn items(&self) -> impl Iterator<Item = &(SubstanceId, i64)> {
        self.inline[..self.n as usize].iter().chain(self.more.iter())
    }

    pub fn push(&mut self, item: (SubstanceId, i64)) {
        if (self.n as usize) < INLINE_ITEMS {
            self.inline[self.n as usize] = item;
            self.n += 1;
        } else {
            self.more.push(item);
        }
    }

    /// Whole units of `phase` carried (a liquid packet's volume).
    pub fn units_of_phase(&self, table: &Compiled, phase: Phase) -> i64 {
        self.items()
            .filter(|x| table.get(x.0).phase == phase)
            .map(|x| x.1)
            .sum()
    }
}

/// Reused buffers for [`split_outflow`]; a step allocates nothing once warm.
#[derive(Clone, Debug, Default)]
pub struct SplitScratch {
    prefix: Vec<u64>,
    carriers: Vec<usize>,
    q: Vec<Fine>,
    x: Vec<Fine>,
    block: Vec<Fine>,
    y: Vec<i64>,
    yr: Vec<i128>,
    row_t: Vec<i64>,
    col_t: Vec<i64>,
    allowed: Vec<bool>,
    hc: Vec<u128>,
    round: RoundScratch,
    /// Roundings that could not keep every remainder under one unit and
    /// relaxed (SUBSTANCES.md 6.1). The gates assert none.
    pub relaxed: u64,
    /// Ghost remainder rows evicted for room (SUBSTANCES.md 6.1).
    pub evicted: u64,
}

/// The exact share `a P / V` as a whole part and a Q48 fraction, without a
/// division (`a P < V 2^64`).
#[inline]
fn share(a: u64, p: u64, rv: &Recip) -> Fine {
    if p == 0 || a == 0 {
        return Fine::ZERO;
    }
    let (q, r) = rv.div_rem(u128::from(a) * u128::from(p));
    let f = if r == 0 { 0 } else { rv.div_rem(u128::from(r) << S).0 };
    Fine { w: i128::from(q), f }
}

/// The exact energy share `E H / HC` as a whole part and a Q48 fraction.
/// Without a division when `HC < 2^64` and the product fits; else 256-bit.
#[inline]
fn energy_share(e: u128, h: u128, hc: u128, rhc: Option<&Recip>) -> Fine {
    if h == 0 || e == 0 {
        return Fine::ZERO;
    }
    if let Some(r) = rhc {
        // Long division by words of the 256-bit product: one reciprocal
        // step a word, from the top (the quotient is at most `e`).
        let p = U256::mul(e, h);
        let (mut q, mut rem) = (0u128, 0u64);
        let words = [(p.hi >> 64) as u64, p.hi as u64, (p.lo >> 64) as u64, p.lo as u64];
        let first = if p.hi == 0 { 2 } else { 0 };
        for &word in &words[first..] {
            let (d, m) = r.div_rem((u128::from(rem) << 64) | u128::from(word));
            q = (q << 64) | u128::from(d);
            rem = m;
        }
        let f = if rem == 0 { 0 } else { r.div_rem(u128::from(rem) << S).0 };
        return Fine {
            w: i128::try_from(q).expect("energy share beyond i128"),
            f,
        };
    }
    let (q, rem) = mul_div(e, h, hc);
    let f = mul_div(rem, 1 << S, hc).0 as u64;
    Fine {
        w: i128::try_from(q).expect("energy share beyond i128"),
        f,
    }
}

/// Phase 1. `fluxes[l]` (>= 0, in the segment's own link order, which is
/// fixed by geometry) are the units of `carrier` leaving over each link;
/// their sum is at most the cell's `carrier` units. Slots of other phases
/// ride along in the same proportion. Writes one packet a link into `out`
/// and leaves the cell holding what stays. The view keeps remainders for
/// exactly `fluxes.len()` links.
pub fn split_outflow(
    mut v: View<'_>,
    table: &Compiled,
    carrier: Phase,
    fluxes: &[i64],
    out: &mut [Packet],
    sc: &mut SplitScratch,
) {
    let nf = fluxes.len();
    assert_eq!(v.faces(), nf, "a view keeps remainders for each of its links");
    assert!(out.len() >= nf);
    for p in out[..nf].iter_mut() {
        p.clear();
    }
    let o: i64 = fluxes.iter().sum();
    if o == 0 {
        // Nothing leaves: every value is its remainder alone, every
        // entry rounds to zero and the remainders stand.
        return;
    }
    let (vol, hc_before, ns) = {
        let pk = v.peek();
        (pk.units_of_phase(table, carrier), pk.heat_capacity(table), pk.len())
    };
    assert!(
        fluxes.iter().all(|&f| f >= 0) && o <= vol,
        "outflow {o} beyond the {vol} units held"
    );
    // Total units before the split when every massive slot has one heat a
    // unit (the energy split's divisor then fits a word).
    let common_heat = {
        let pk = v.peek();
        let mut c = 0u128;
        let mut units = 0u128;
        let mut one = true;
        for s in pk.slots().filter(|s| s.amount > 0) {
            let h = table.get(s.id).unit_heat();
            one &= c == 0 || c == h;
            c = h;
            units += s.amount as u128;
        }
        if one && units > 0 { Some(units) } else { None }
    };
    let m = nf + 1; // columns: links, then stay
    let rv = Recip::new(vol as u64);
    sc.prefix.clear();
    let mut acc = 0u64;
    for &f in fluxes {
        acc += f as u64;
        sc.prefix.push(acc);
    }

    // Exact shares of every row, cumulative so a row sums exactly. A lone
    // carrier row is the columns themselves (its remainders are zero: each
    // link's sum over the carrier rows), so it needs none.
    sc.carriers.clear();
    for i in 0..ns {
        if table.get(v.slot(i).id).phase == carrier {
            sc.carriers.push(i);
        }
    }
    let lone = sc.carriers.len() == 1;
    sc.q.clear();
    sc.x.clear();
    for i in 0..ns {
        if lone && sc.carriers[0] == i {
            sc.q.extend(core::iter::repeat_n(Fine::ZERO, m));
            sc.x.extend(core::iter::repeat_n(Fine::ZERO, m));
            continue;
        }
        let a = v.slot(i).amount as u64;
        let mut before = Fine::ZERO;
        let lam = v.lambda_row(i);
        let mut stay = 0i64;
        for f in 0..nf {
            let g = share(a, sc.prefix[f], &rv);
            let q = g.minus(before, S);
            sc.q.push(q);
            sc.x.push(q.add_lambda(lam[f], S));
            stay += lam[f];
            before = g;
        }
        let q = Fine::whole(a as i128).minus(before, S);
        sc.q.push(q);
        sc.x.push(q.add_lambda(-stay, S));
    }
    sc.col_t.clear();
    sc.col_t.extend_from_slice(fluxes);
    sc.col_t.push(vol - o);
    sc.y.clear();
    if lone {
        debug_assert!(v.lambda_row(sc.carriers[0]).iter().all(|&l| l == 0));
        sc.y.extend_from_slice(&sc.col_t);
    } else {
        // The largest carrier row absorbs the columns' floors, so each
        // column of shares sums to its flux exactly (and the row stays
        // non-negative); its values are its shares plus its remainders.
        let abs = *sc
            .carriers
            .iter()
            .max_by(|&&a, &&b| v.slot(a).amount.cmp(&v.slot(b).amount).then(b.cmp(&a)))
            .expect("a cell with outflow holds its carrier");
        let lam = v.lambda_row(abs);
        let mut stay = 0i64;
        for c in 0..m {
            let mut t = Fine::whole(sc.col_t[c] as i128);
            for &r in sc.carriers.iter().filter(|&&r| r != abs) {
                t = t.minus(sc.q[r * m + c], S);
            }
            sc.q[abs * m + c] = t;
            let l = if c < nf {
                stay += lam[c];
                lam[c]
            } else {
                -stay
            };
            sc.x[abs * m + c] = t.add_lambda(l, S);
        }
        // Carrier block: both margins exact.
        sc.block.clear();
        sc.row_t.clear();
        for &r in &sc.carriers {
            sc.block.extend_from_slice(&sc.x[r * m..(r + 1) * m]);
            sc.row_t.push(v.slot(r).amount);
        }
        if !round_block(&sc.block, m, &sc.row_t, &sc.col_t, &mut sc.y, &mut sc.round) {
            sc.relaxed += 1;
            sc.block.clear();
            for &r in &sc.carriers {
                sc.block.extend_from_slice(&sc.q[r * m..(r + 1) * m]);
            }
            let ok = round_block(&sc.block, m, &sc.row_t, &sc.col_t, &mut sc.y, &mut sc.round);
            assert!(ok, "proportional shares always round (Bacharach)");
        }
    }
    let carrier_y = core::mem::take(&mut sc.y);

    // Every row in slot order (ascending id), so packets need no sort.
    sc.allowed.clear();
    sc.allowed.extend(fluxes.iter().map(|&f| f > 0));
    sc.allowed.push(true);
    let mut cr = 0;
    for i in 0..ns {
        let xs = &sc.x[i * m..(i + 1) * m];
        if cr < sc.carriers.len() && sc.carriers[cr] == i {
            let ys = &carrier_y[cr * m..(cr + 1) * m];
            cr += 1;
            if lone {
                emit_exact(&mut v, i, out, ys);
            } else {
                emit(&mut v, i, out, xs, ys.iter().map(|&y| i128::from(y)));
            }
        } else {
            // A ride-along row: its own row total, no column constraint.
            let a = v.slot(i).amount;
            if !round_row(xs, &sc.allowed, i128::from(a), S, &mut sc.yr, &mut sc.round) {
                sc.relaxed += 1;
            }
            emit(&mut v, i, out, xs, sc.yr.iter().copied());
        }
    }
    sc.y = carrier_y;

    // Energy follows heat capacity, with its own carried remainder a link.
    let e = *v.energy;
    if e > 0 && hc_before > 0 {
        assert!(e < 1 << 127, "sensible energy beyond i128");
        sc.hc.clear();
        let mut h_out = 0u128;
        // When every massive slot has the same heat a unit, it cancels from
        // `E H / HC` exactly and the shares follow units: a one-word divisor.
        let common = common_heat.is_some();
        let hc_before = common_heat.unwrap_or(hc_before);
        for p in out[..nf].iter() {
            let hc: u128 = p
                .items()
                .map(|&(id, u)| u as u128 * if common { 1 } else { table.get(id).unit_heat() })
                .sum();
            sc.hc.push(hc);
            h_out += hc;
        }
        let rhc = u64::try_from(hc_before).ok().map(Recip::new);
        let lam = v.energy_lambda();
        sc.x.clear();
        sc.allowed.clear();
        let (mut cum, mut before, mut stay_l) = (0u128, Fine::ZERO, 0i64);
        for f in 0..nf {
            cum += sc.hc[f];
            let g = energy_share(e, cum, hc_before, rhc.as_ref());
            sc.x.push(g.minus(before, S).add_lambda(lam[f], S));
            sc.allowed.push(sc.hc[f] > 0);
            stay_l += lam[f];
            before = g;
        }
        debug_assert!(h_out <= hc_before);
        sc.x.push(Fine::whole(e as i128).minus(before, S).add_lambda(-stay_l, S));
        sc.allowed.push(true);
        if !round_row(&sc.x, &sc.allowed, e as i128, S, &mut sc.yr, &mut sc.round) {
            sc.relaxed += 1;
        }
        for f in 0..nf {
            out[f].energy = sc.yr[f] as u128;
            lam[f] = sc.x[f].residual(sc.yr[f], S);
        }
        *v.energy = sc.yr[nf] as u128;
    }
    v.compact(table);
    sc.evicted += u64::from(v.evicted);
}

/// Writes row `ys` (one entry a column, the stay last) of slot `i` into the
/// packets, takes it from the slot and keeps each link's new remainder.
fn emit(v: &mut View<'_>, i: usize, out: &mut [Packet], xs: &[Fine], ys: impl Iterator<Item = i128>) {
    let id = v.slot(i).id;
    let nf = xs.len() - 1;
    let mut taken = 0i64;
    let lam = v.lambda_row(i);
    for (f, y) in ys.take(nf).enumerate() {
        lam[f] = xs[f].residual(y, S);
        if y > 0 {
            out[f].push((id, y as i64));
            taken += y as i64;
        }
    }
    v.take_units_at(i, taken);
}

/// Writes the lone carrier row (the fluxes themselves) of slot `i`; its
/// remainders stay zero.
fn emit_exact(v: &mut View<'_>, i: usize, out: &mut [Packet], ys: &[i64]) {
    let id = v.slot(i).id;
    let nf = ys.len() - 1;
    let mut taken = 0i64;
    for f in 0..nf {
        if ys[f] > 0 {
            out[f].push((id, ys[f]));
            taken += ys[f];
        }
    }
    v.take_units_at(i, taken);
}

/// Phase 2: a packet arriving. Adds its units and energy. Returns the
/// ghost remainder rows evicted to make room (usually none).
pub fn receive(mut v: View<'_>, table: &Compiled, packet: &Packet) -> u32 {
    for &(id, u) in packet.items() {
        v.put_units(table, id, u);
    }
    *v.energy += packet.energy;
    v.evicted
}

/// Diffusion (SUBSTANCES.md 6.4) is an exchange of equal volumes: across a
/// link each side sends `exchange_volume` units of its own mixture through
/// [`split_outflow`], so the volumes cancel exactly and each substance
/// moves by `q (c_a - c_b)`, Fick's law with face depth `min(w_a, w_b)`.
///
/// `beta` is `D dt / dx^2` in Q32, at most `2^32 / links` so a cell's
/// exchanges total at most its volume.
pub fn diffusion_beta(d_mm2_s: u32, level: u32, substeps: u32, links: u32) -> u64 {
    // D [mm^2/s] 1e-6 dt / dx^2, dt = 1 / (60 n), dx = 2^(L - 2) m:
    // 16 D / (6e7 n 4^L), in Q32.
    let num = u128::from(d_mm2_s) << (32 + 4);
    let den = (60_000_000u128 * u128::from(substeps)) << (2 * level);
    let cap = (1u128 << 32) / u128::from(links.max(1));
    (num / den).min(cap) as u64
}

/// Units each side of a link sends in one diffusion step.
pub fn exchange_volume(beta: u64, w_a: i64, w_b: i64) -> i64 {
    ((u128::from(beta) * w_a.min(w_b).max(0) as u128) >> 32) as i64
}

/// The mixture diffusivity of a cell: the volume-weighted mean of its
/// carrier slots' coefficients, mm^2/s (rounded down).
pub fn cell_diffusivity(cell: Peek<'_>, table: &Compiled, carrier: Phase) -> u32 {
    let (mut num, mut den) = (0u128, 0u128);
    for s in cell.slots() {
        let sub = table.get(s.id);
        if sub.phase == carrier {
            num += s.amount as u128 * u128::from(sub.diffusion_mm2_s);
            den += s.amount as u128;
        }
    }
    if den == 0 { 0 } else { scale(num, 1, den) as u32 }
}
