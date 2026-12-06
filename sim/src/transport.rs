//! Moving contents with the kernel's fluxes (SUBSTANCES.md section 6.1).
//!
//! A step is two phases, as the kernel's are. Phase 1, per segment:
//! [`split_outflow`] turns the integer fluxes leaving it into one packet a
//! link (whole units of each substance and an energy) and keeps the rest.
//! Phase 2, per segment: [`receive`] adds the packets arriving. Each phase
//! writes only its own segment and reads only the previous phase's output,
//! and phase 2 is integer addition into slots kept in id order, so any
//! visiting order and thread count give the same bits.
//!
//! The split is a controlled rounding (Bacharach 1966; Cox 1987) of the
//! proportional matrix `x[s][l] = a_s F_l / V` with one column per outgoing
//! link and a last column for what stays: every entry is `floor(x)` or
//! `ceil(x)`, every row sums to the slot's amount and every column to its
//! flux, exactly. So a packet carries exactly `F_l` units, differs from
//! the source's proportions by less than one unit a substance, and no slot
//! gives more than it holds (the stay column is never negative).

use crate::cell::{Cell, scale};
use crate::substance::{Compiled, Phase, SubstanceId};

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

    fn push(&mut self, item: (SubstanceId, i64)) {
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
    y: Vec<i64>,
    rho: Vec<u128>,
    up: Vec<bool>,
    row_def: Vec<i64>,
    col_def: Vec<i64>,
    order: Vec<u32>,
    hc: Vec<u128>,
    e: Vec<u128>,
    er: Vec<u128>,
    prev: Vec<u32>,
    rows: Vec<usize>,
    yc: Vec<i64>,
    queue: Vec<usize>,
    /// Augmenting paths the controlled rounding needed (a diagnostic).
    pub augmented: u64,
}

/// Phase 1. `fluxes[l]` (>= 0, in the segment's own link order, which is
/// fixed by geometry) are the units of `carrier` leaving over each link;
/// their sum is at most the cell's `carrier` units. Slots of other phases
/// ride along in the same proportion. Writes one packet a link into `out`
/// and leaves the cell holding what stays.
pub fn split_outflow(
    cell: &mut Cell,
    table: &Compiled,
    carrier: Phase,
    fluxes: &[i64],
    out: &mut [Packet],
    sc: &mut SplitScratch,
) {
    let nl = fluxes.len();
    assert!(out.len() >= nl);
    for p in out[..nl].iter_mut() {
        p.clear();
    }
    let o: i64 = fluxes.iter().sum();
    if o == 0 {
        return;
    }
    let v = cell.units_of_phase(table, carrier);
    assert!(
        fluxes.iter().all(|&f| f >= 0) && o <= v,
        "outflow {o} beyond the {v} units held"
    );
    let hc_before = cell.heat_capacity(table);
    let m = nl + 1; // columns: links, then stay
    let ns = cell.len();
    let col = |l: usize| if l < nl { fluxes[l] } else { v - o };

    // Carrier rows: controlled rounding with exact row and column sums.
    let mut rows = core::mem::take(&mut sc.rows);
    rows.clear();
    rows.extend((0..ns).filter(|&i| table.get(cell.slot(i).id).phase == carrier));
    if rows.len() == 1 {
        // One carrier: its row is the columns themselves, exactly.
        sc.y.clear();
        sc.y.extend((0..m).map(&col));
    } else {
        controlled_round(cell, &rows, v, m, col, sc);
    }
    // Emit in slot order (ascending id), so packets need no sort.
    // The carrier matrix moves to `yc` so `y` is free for ride-along rows;
    // both buffers keep their capacity across calls.
    core::mem::swap(&mut sc.y, &mut sc.yc);
    let carrier_rows = core::mem::take(&mut sc.yc);
    let mut r = 0;
    for i in 0..ns {
        if r < rows.len() && rows[r] == i {
            emit(cell, i, nl, out, &carrier_rows[r * m..(r + 1) * m]);
            r += 1;
        } else {
            // A ride-along row, apportioned on its own (largest remainder).
            apportion(cell.slot(i).amount, v, m, col, sc);
            emit(cell, i, nl, out, &sc.y);
        }
    }
    sc.yc = carrier_rows;
    sc.rows = rows;

    // Energy follows heat capacity: link l takes E x hc_l / HC, largest
    // remainders settle the sum, the cell keeps the rest.
    let e = cell.energy;
    if e > 0 && hc_before > 0 {
        sc.hc.clear();
        for p in out[..nl].iter() {
            let hc: u128 = p
                .items()
                .map(|&(id, u)| {
                    let s = table.get(id);
                    u as u128 * s.unit_heat()
                })
                .sum();
            sc.hc.push(hc);
        }
        let hc_out: u128 = sc.hc.iter().sum();
        sc.hc.push(hc_before - hc_out);
        sc.e.clear();
        sc.er.clear();
        let mut given = 0u128;
        for &h in &sc.hc {
            let (q, r) = mul_div_fast(e, h, hc_before);
            sc.e.push(q);
            sc.er.push(r);
            given += q;
        }
        let mut left = e - given; // < m
        sc.order.clear();
        sc.order.extend(0..m as u32);
        let er = &sc.er;
        sc.order
            .sort_unstable_by(|&a, &b| er[b as usize].cmp(&er[a as usize]).then(a.cmp(&b)));
        for &j in &sc.order {
            if left == 0 {
                break;
            }
            if sc.er[j as usize] > 0 {
                sc.e[j as usize] += 1;
                left -= 1;
            }
        }
        debug_assert_eq!(left, 0);
        for (p, &e) in out[..nl].iter_mut().zip(&sc.e) {
            p.energy = e;
        }
        cell.energy = sc.e[nl];
    }
    cell.compact();
}

/// `(p / d, p % d)` with one division, in 64 bits when both fit (the
/// common case: amounts and fluxes under 2^32).
#[inline]
fn qr(p: u128, d: u128) -> (u128, u128) {
    if (p | d) >> 64 == 0 {
        let (p, d) = (p as u64, d as u64);
        let q = p / d;
        (u128::from(q), u128::from(p - q * d))
    } else {
        let q = p / d;
        (q, p - q * d)
    }
}

/// `(a b / d, a b % d)`: [`qr`] when `a b` fits 128 bits, else 256-bit.
#[inline]
fn mul_div_fast(a: u128, b: u128, d: u128) -> (u128, u128) {
    match a.checked_mul(b) {
        Some(p) => qr(p, d),
        None => crate::wide::mul_div(a, b, d),
    }
}

/// Writes row `vals` (one entry a column) of slot `i` into the packets and
/// takes it from the slot.
fn emit(cell: &mut Cell, i: usize, nl: usize, out: &mut [Packet], vals: &[i64]) {
    let id = cell.slot(i).id;
    let mut taken = 0;
    for l in 0..nl {
        if vals[l] > 0 {
            out[l].push((id, vals[l]));
            taken += vals[l];
        }
    }
    cell.take_units_at(i, taken);
}

/// One row `a` over columns weighted `col(l) / v`: floors, then the
/// largest remainders (ties to the lower column) until the row sums to `a`.
fn apportion(a: i64, v: i64, m: usize, col: impl Fn(usize) -> i64, sc: &mut SplitScratch) {
    sc.y.clear();
    sc.rho.clear();
    let mut sum = 0;
    for l in 0..m {
        let (q, r) = qr(a as u128 * col(l) as u128, v as u128);
        sc.y.push(q as i64);
        sc.rho.push(r);
        sum += sc.y[l];
    }
    let mut left = a - sum;
    sc.order.clear();
    sc.order.extend(0..m as u32);
    let rho = &sc.rho;
    sc.order
        .sort_unstable_by(|&x, &y| rho[y as usize].cmp(&rho[x as usize]).then(x.cmp(&y)));
    for &l in &sc.order {
        if left == 0 {
            break;
        }
        sc.y[l as usize] += 1;
        left -= 1;
    }
}

/// Rounds `x[r][l] = a_r col(l) / v` over the carrier rows so that every
/// row sums to `a_r` and every column to `col(l)` (their totals are both
/// `v`). Floors first; then the units each row and column still lacks are
/// placed on non-integer entries, largest remainder first, and any that
/// greedy placement cannot place are routed by augmenting paths (a
/// bipartite flow, which Bacharach's theorem guarantees exists).
fn controlled_round(cell: &Cell, rows: &[usize], v: i64, m: usize, col: impl Fn(usize) -> i64, sc: &mut SplitScratch) {
    let k = rows.len();
    sc.y.clear();
    sc.rho.clear();
    sc.up.clear();
    sc.row_def.clear();
    sc.col_def.clear();
    sc.col_def.extend((0..m).map(&col));
    for &i in rows {
        let a = cell.slot(i).amount;
        let mut sum = 0;
        for l in 0..m {
            let (q, r) = qr(a as u128 * col(l) as u128, v as u128);
            let y = q as i64;
            sc.y.push(y);
            sc.rho.push(r);
            sc.up.push(false);
            sum += y;
            sc.col_def[l] -= y;
        }
        sc.row_def.push(a - sum);
    }
    // Greedy: largest remainders first, ties by (row, column).
    sc.order.clear();
    sc.order.extend((0..(k * m) as u32).filter(|&j| sc.rho[j as usize] > 0));
    let rho = &sc.rho;
    sc.order
        .sort_unstable_by(|&a, &b| rho[b as usize].cmp(&rho[a as usize]).then(a.cmp(&b)));
    for &j in &sc.order {
        let (r, l) = (j as usize / m, j as usize % m);
        if sc.row_def[r] > 0 && sc.col_def[l] > 0 {
            sc.up[j as usize] = true;
            sc.row_def[r] -= 1;
            sc.col_def[l] -= 1;
        }
    }
    // Augmenting paths for what greedy left: from a row lacking a unit,
    // along a raisable entry to a column, back along a raised entry to a
    // row, until a column lacking a unit is reached.
    while let Some(r0) = sc.row_def.iter().position(|&d| d > 0) {
        // BFS over nodes: rows 0..k, columns k..k+m.
        let nn = k + m;
        sc.prev.clear();
        sc.prev.resize(nn, u32::MAX);
        sc.augmented += 1;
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
                for l in 0..m {
                    let j = u * m + l;
                    if sc.rho[j] > 0 && !sc.up[j] && sc.prev[k + l] == u32::MAX {
                        sc.prev[k + l] = u as u32;
                        if sc.col_def[l] > 0 {
                            end = Some(k + l);
                            break;
                        }
                        queue.push(k + l);
                    }
                }
            } else {
                let l = u - k;
                for r in 0..k {
                    let j = r * m + l;
                    if sc.up[j] && sc.prev[r] == u32::MAX {
                        sc.prev[r] = u as u32;
                        queue.push(r);
                    }
                }
            }
        }
        sc.queue = queue;
        let mut node = end.expect("controlled rounding has no augmenting path (cannot happen)");
        sc.col_def[node - k] -= 1;
        sc.row_def[r0] -= 1;
        while node != r0 {
            let p = sc.prev[node] as usize;
            if node >= k {
                let j = p * m + (node - k);
                sc.up[j] = true;
            } else {
                let j = node * m + (p - k);
                sc.up[j] = false;
            }
            node = p;
        }
    }
    debug_assert!(sc.col_def.iter().all(|&d| d == 0));
    for j in 0..k * m {
        if sc.up[j] {
            sc.y[j] += 1;
        }
    }
}

/// Phase 2: a packet arriving. Adds its units and energy.
pub fn receive(cell: &mut Cell, packet: &Packet) {
    for &(id, u) in packet.items() {
        cell.put_units(id, u);
    }
    cell.energy += packet.energy;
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
pub fn cell_diffusivity(cell: &Cell, table: &Compiled, carrier: Phase) -> u32 {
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
