//! Storage classes of a tile (SUBSTANCES.md section 4.4). A tile's
//! segments are held as arrays in one of three classes, chosen by what the
//! tile holds, and each class has its own transport arithmetic:
//!
//! - [`Uniform`]: one substance at one energy per unit. Nothing per
//!   segment; the kernel's amount is the whole state.
//! - [`HeatTile`]: one substance, energy varying. Per segment an energy per
//!   unit `eps`, a remainder `rho < V` (energy `V eps + rho`, exactly) and
//!   one carried remainder a link. The substance id is the tile's.
//! - [`MixedTile`]: several substances. Per segment a 64-byte slot block,
//!   an energy, the carried remainders and an extension pointer.
//!
//! Class changes are exact (same mass, same energy) and go through
//! [`Cell`], the exchange form.
//!
//! # What the kernel's tile step calls
//!
//! The kernel limits outflow (KERNEL.md phase D2), then for each segment
//! with the fluxes leaving it in the segment's fixed link order (the dense
//! layout's four positional faces, or a general segment's `seg_link`
//! order; the same functions serve both):
//!
//! | Class | Phase 1 (fluxes known, before apply) | Phase 2 (apply) |
//! |---|---|---|
//! | Uniform | nothing; a face leaving the tile is [`Uniform::face`] | nothing |
//! | Heat | [`heat_split`]`(eps, rho, V, fluxes, lambda, out, sc)` | [`heat_apply`]`(eps, rho, V', sent, received)` |
//! | Mixed | [`split_outflow`](crate::transport::split_outflow)`(tile.view(i), ..)` | [`receive`](crate::transport::receive)`(tile.view(i), packet)` each |
//!
//! A heat face carries the sender's `eps`, so phase 2 reads no neighbour
//! state, and the kernel needs no second buffer.

// Rows, links and their remainders are indexed together by link.
#![allow(clippy::needless_range_loop)]

use crate::cell::{Cell, Ext, LAMBDA_ROWS, LAMBDA_SHIFT, SlotBlock, Uniform, View, hotter_than};
use crate::round::{Fine, RoundScratch, round_row};
use crate::substance::{Compiled, Condition, ProcessKind, SubstanceId};
use crate::transport::Packet;
use crate::wide::Recip;
use core::cmp::Ordering;

/// Fraction bits of the heat class's carried remainders: Q30 in an `i32`,
/// which holds a remainder under two energy quanta.
pub const HEAT_SHIFT: u32 = 30;

/// What one link carries out of a heat segment in one step: `units` of the
/// tile's substance at the sender's `eps` energy quanta a unit, plus
/// `extra` quanta of the sender's remainder. Energy `units x eps + extra`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HeatFace {
    pub units: u64,
    pub eps: u64,
    pub extra: u64,
}

impl HeatFace {
    pub fn energy(&self) -> u128 {
        u128::from(self.units) * u128::from(self.eps) + u128::from(self.extra)
    }

    /// The same face as a mixed packet (into a mixed tile): exact.
    pub fn packet(&self, substance: SubstanceId) -> Packet {
        let mut p = Packet::default();
        if self.units > 0 {
            p.push((substance, self.units as i64));
        }
        p.energy = self.energy();
        p
    }

    /// A mixed packet of `substance` alone as a heat face (into a heat
    /// tile): exact. `None` if it carries anything else. A division, at
    /// class boundaries only.
    pub fn from_packet(p: &Packet, substance: SubstanceId) -> Option<HeatFace> {
        let mut units = 0u64;
        for &(id, u) in p.items() {
            if id != substance {
                return None;
            }
            units += u as u64;
        }
        if units == 0 {
            return u64::try_from(p.energy)
                .ok()
                .map(|extra| HeatFace { units, eps: 0, extra });
        }
        let eps = u64::try_from(p.energy / u128::from(units)).ok()?;
        let extra = (p.energy % u128::from(units)) as u64;
        Some(HeatFace { units, eps, extra })
    }
}

impl Uniform {
    /// A face leaving a uniform tile.
    pub fn face(&self, units: u64) -> HeatFace {
        HeatFace {
            units,
            eps: self.eps,
            extra: 0,
        }
    }
}

/// Reused buffers for [`heat_split`].
#[derive(Clone, Debug, Default)]
pub struct HeatScratch {
    x: Vec<Fine>,
    allowed: Vec<bool>,
    y: Vec<i128>,
    round: RoundScratch,
    /// Roundings that relaxed (SUBSTANCES.md 6.1); the gates assert none.
    pub relaxed: u64,
}

/// `rho P / V` as a whole part and a Q30 fraction, without a division.
#[inline]
fn share(rho: u64, p: u64, rv: &Recip) -> Fine {
    if p == 0 {
        return Fine::ZERO;
    }
    let (q, r) = rv.div_rem(u128::from(rho) * u128::from(p));
    let f = if r == 0 {
        0
    } else {
        rv.div_rem(u128::from(r) << HEAT_SHIFT).0
    };
    Fine { w: i128::from(q), f }
}

/// Phase 1 for one heat segment holding `v` units at `eps` a unit plus
/// `rho < v` quanta. `fluxes` (sum at most `v`) are the units leaving
/// over each link. Each face carries `F eps` (its units at the sender's
/// energy a unit) plus a share of `rho` rounded with the link's carried
/// remainder `lambda` (Q30), so over any span of steps each link has
/// carried its exact share of the segment's energy to within one quantum.
/// Nothing in the segment changes but `lambda`; [`heat_apply`] settles it.
///
/// Cost: with `rho = 0` (a segment at one temperature with its
/// neighbours) no arithmetic past writing the faces. Otherwise a
/// reciprocal of `V` (no division) and two multiplications a link.
pub fn heat_split(
    eps: u64,
    rho: u64,
    v: u64,
    fluxes: &[u64],
    lambda: &mut [i32],
    out: &mut [HeatFace],
    sc: &mut HeatScratch,
) {
    let nf = fluxes.len();
    debug_assert_eq!(lambda.len(), nf);
    for (o, &f) in out[..nf].iter_mut().zip(fluxes) {
        *o = HeatFace {
            units: f,
            eps,
            extra: 0,
        };
    }
    if rho == 0 {
        // Every value is a remainder alone; the row sums to zero, so every
        // entry rounds to zero and the remainders stand.
        return;
    }
    let o: u64 = fluxes.iter().sum();
    if o == 0 {
        return;
    }
    debug_assert!(o <= v && rho < v);
    let rv = Recip::new(v);
    if v < 1 << 32 && nf <= MAX_FAST_LINKS && split_narrow(rho, fluxes, lambda, out, &rv) {
        return;
    }
    sc.x.clear();
    sc.allowed.clear();
    let (mut p, mut before, mut stay_l) = (0u64, Fine::ZERO, 0i64);
    for f in 0..nf {
        p += fluxes[f];
        let g = share(rho, p, &rv);
        sc.x.push(g.minus(before, HEAT_SHIFT).add_lambda(i64::from(lambda[f]), HEAT_SHIFT));
        sc.allowed.push(fluxes[f] > 0);
        stay_l += i64::from(lambda[f]);
        before = g;
    }
    sc.x.push(
        Fine::whole(i128::from(rho))
            .minus(before, HEAT_SHIFT)
            .add_lambda(-stay_l, HEAT_SHIFT),
    );
    sc.allowed.push(true);
    if !round_row(
        &sc.x,
        &sc.allowed,
        i128::from(rho),
        HEAT_SHIFT,
        &mut sc.y,
        &mut sc.round,
    ) {
        sc.relaxed += 1;
    }
    for f in 0..nf {
        out[f].extra = sc.y[f] as u64;
        lambda[f] = i32::try_from(sc.x[f].residual(sc.y[f], HEAT_SHIFT)).expect("heat remainder past two quanta");
    }
}

/// Links the narrow heat split handles on the stack.
const MAX_FAST_LINKS: usize = 8;

/// The heat split where a segment holds under 2^32 units (levels 0 to 2):
/// every value is one `i64` in Q30 (`rho P 2^30 / V < 2^62`), one
/// reciprocal multiplication a link, and the cumulative rounding of
/// [`round_row`] on the stack. Returns false (having changed nothing)
/// when that rounding would leave the stay negative, so the general path
/// runs.
#[inline]
fn split_narrow(rho: u64, fluxes: &[u64], lambda: &mut [i32], out: &mut [HeatFace], rv: &Recip) -> bool {
    let nf = fluxes.len();
    let mut x = [0i64; MAX_FAST_LINKS];
    let mut y = [0i64; MAX_FAST_LINKS];
    let (mut p, mut prev) = (0u64, 0i64);
    let (mut c, mut fl_prev, mut taken) = (0i64, 0i64, 0i64);
    for f in 0..nf {
        let l = i64::from(lambda[f]);
        if fluxes[f] == 0 {
            // No share and no unit: the remainder stands.
            x[f] = l;
            continue;
        }
        p += fluxes[f];
        let g = rv.div_rem(u128::from(rho * p) << HEAT_SHIFT).0 as i64;
        x[f] = g - prev + l;
        prev = g;
        c += x[f];
        let fl = c >> HEAT_SHIFT;
        y[f] = (fl - fl_prev).max(0);
        fl_prev = fl;
        taken += y[f];
    }
    if taken > rho as i64 {
        return false;
    }
    for f in 0..nf {
        out[f].extra = y[f] as u64;
        lambda[f] = (x[f] - (y[f] << HEAT_SHIFT)) as i32;
    }
    true
}

/// Phase 2 for one heat segment: `v_new` units after the kernel's apply,
/// `sent` its own outgoing faces from phase 1 and `received` the faces
/// arriving. Its energy becomes, exactly,
/// `(V - O) eps + rho - sum sent.extra + sum received energy`
/// `= v_new eps + num` with
/// `num = rho - sum sent.extra + sum F_in (eps_in - eps) + extra_in`; `num` is split into whole units of `eps` and a new
/// remainder. A segment at the temperature of what arrives has
/// `0 <= num < v_new` and does no division; otherwise one 64-bit
/// division. An emptied segment (`v_new = 0`) keeps its remainder as
/// energy with no mass.
pub fn heat_apply(eps: &mut u64, rho: &mut u64, v_new: u64, sent: &[HeatFace], received: &[HeatFace]) {
    let e = i128::from(*eps);
    let mut num = i128::from(*rho);
    for s in sent {
        num -= i128::from(s.extra);
    }
    for r in received {
        num += i128::from(r.units) * (i128::from(r.eps) - e) + i128::from(r.extra);
    }
    debug_assert!(num >= 0 || v_new > 0, "a segment's energy went negative");
    if v_new == 0 {
        *rho = u64::try_from(num).expect("massless energy past 64 bits");
        return;
    }
    if num >= 0 && num < i128::from(v_new) {
        *rho = num as u64;
        return;
    }
    let (d, r) = match (i64::try_from(num), i64::try_from(v_new)) {
        (Ok(n), Ok(v)) => (i128::from(n.div_euclid(v)), n.rem_euclid(v) as u64),
        _ => (
            num.div_euclid(i128::from(v_new)),
            num.rem_euclid(i128::from(v_new)) as u64,
        ),
    };
    *eps = u64::try_from(e + d).expect("energy per unit out of range");
    *rho = r;
}

/// The width a heat tile stores `rho` in: `u32` where a level's segments
/// hold under 2^32 units (levels 0 to 2, UNITS.md), else `u64`.
pub trait RhoWord: Copy + Default + Eq + core::fmt::Debug {
    fn get(self) -> u64;
    fn put(v: u64) -> Self;
}

impl RhoWord for u32 {
    fn get(self) -> u64 {
        u64::from(self)
    }
    fn put(v: u64) -> Self {
        u32::try_from(v).expect("a remainder past this level's width")
    }
}

impl RhoWord for u64 {
    fn get(self) -> u64 {
        self
    }
    fn put(v: u64) -> Self {
        v
    }
}

/// A tile of one substance whose energy varies: arrays of `eps` (energy
/// quanta a unit), `rho` (quanta below a unit's worth, `< V`) and `faces`
/// carried remainders a segment. The amounts are the kernel's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeatTile<R: RhoWord> {
    pub substance: SubstanceId,
    pub faces: usize,
    pub eps: Vec<u64>,
    pub rho: Vec<R>,
    pub lambda: Vec<i32>,
}

impl<R: RhoWord> HeatTile<R> {
    pub fn new(substance: SubstanceId, faces: usize) -> Self {
        Self {
            substance,
            faces,
            eps: vec![],
            rho: vec![],
            lambda: vec![],
        }
    }

    /// `n` segments of a uniform tile: `eps` each, nothing over. Exact.
    pub fn from_uniform(u: &Uniform, faces: usize, n: usize) -> Self {
        Self {
            substance: u.substance,
            faces,
            eps: vec![u.eps; n],
            rho: vec![R::default(); n],
            lambda: vec![0; n * faces],
        }
    }

    /// The uniform tile this is, when every segment holds the same energy
    /// a unit and nothing over. Exact; the carried remainders (bookkeeping
    /// of rounding, not energy) are dropped.
    pub fn to_uniform(&self) -> Option<Uniform> {
        let e = *self.eps.first()?;
        (self.eps.iter().all(|&x| x == e) && self.rho.iter().all(|r| r.get() == 0)).then_some(Uniform {
            substance: self.substance,
            eps: e,
        })
    }

    pub fn len(&self) -> usize {
        self.eps.len()
    }

    pub fn is_empty(&self) -> bool {
        self.eps.is_empty()
    }

    pub fn push(&mut self, eps: u64, rho: u64) {
        self.eps.push(eps);
        self.rho.push(R::put(rho));
        self.lambda.extend(core::iter::repeat_n(0, self.faces));
    }

    /// Phase 1 for segment `i` holding `v` units.
    pub fn split(&mut self, i: usize, v: u64, fluxes: &[u64], out: &mut [HeatFace], sc: &mut HeatScratch) {
        let w = self.faces;
        heat_split(
            self.eps[i],
            self.rho[i].get(),
            v,
            fluxes,
            &mut self.lambda[i * w..(i + 1) * w],
            out,
            sc,
        );
    }

    /// Phase 2 for segment `i`, now holding `v_new` units.
    pub fn apply(&mut self, i: usize, v_new: u64, sent: &[HeatFace], received: &[HeatFace]) {
        let mut rho = self.rho[i].get();
        heat_apply(&mut self.eps[i], &mut rho, v_new, sent, received);
        self.rho[i] = R::put(rho);
    }

    /// Sensible energy of segment `i` holding `v` units.
    pub fn energy(&self, i: usize, v: u64) -> u128 {
        u128::from(v) * u128::from(self.eps[i]) + u128::from(self.rho[i].get())
    }

    /// Segment `i` (holding `v` units) as a mixed cell: the same mass, the
    /// same energy and the same carried energy remainders (Q30 to Q48).
    pub fn cell(&self, i: usize, v: u64) -> Cell {
        let mut c = Cell::new();
        c.put_whole(self.substance, v as i64);
        c.energy = self.energy(i, v);
        let w = self.faces;
        let mut view = c.view_faces(w);
        for (d, &s) in view.energy_lambda().iter_mut().zip(&self.lambda[i * w..(i + 1) * w]) {
            *d = i64::from(s) << (LAMBDA_SHIFT - HEAT_SHIFT);
        }
        c
    }

    /// Makes segment `i` hold `cell`, if the cell is this tile's substance
    /// alone in whole units with nothing in its extension. Exact in mass
    /// and energy (one division, at the class change); the carried energy
    /// remainders keep their top 30 fraction bits. Returns the cell's
    /// units, or `None` (and changes nothing) when the cell needs the
    /// mixed class.
    pub fn set_from_cell(&mut self, i: usize, cell: &Cell) -> Option<u64> {
        if cell.has_ext() || cell.len() > 1 {
            return None;
        }
        let v = match cell.len() {
            0 => 0,
            _ => {
                let s = cell.slot(0);
                if s.id != self.substance || s.frac != 0 {
                    return None;
                }
                s.amount as u64
            }
        };
        let e = cell.energy;
        let (eps, rho) = if v == 0 {
            (0, u64::try_from(e).ok()?)
        } else {
            (u64::try_from(e / u128::from(v)).ok()?, (e % u128::from(v)) as u64)
        };
        let w = self.faces;
        let el = cell.energy_lambda_of();
        let mut lam = [0i32; 16];
        assert!(w <= lam.len(), "more than 16 links on a segment");
        for f in 0..w {
            let l = el.get(f).copied().unwrap_or(0) >> (LAMBDA_SHIFT - HEAT_SHIFT);
            lam[f] = i32::try_from(l).ok()?;
        }
        self.eps[i] = eps;
        self.rho[i] = R::put(rho);
        self.lambda[i * w..(i + 1) * w].copy_from_slice(&lam[..w]);
        Some(v)
    }

    /// Whether a process keyed on the substance could run in segment `i`
    /// (holding `v` units), so the segment must become mixed first: a
    /// decay, a reaction of this substance alone, or a transition whose
    /// threshold the segment's temperature has passed (exact).
    pub fn needs_mixed(&self, table: &Compiled, i: usize, v: u64) -> bool {
        let id = self.substance;
        let hc = u128::from(v) * table.get(id).unit_heat();
        let e = self.energy(i, v);
        table.keyed[id as usize]
            .iter()
            .any(|&p| match &table.processes[p as usize].kind {
                ProcessKind::Transition { when, .. } => match *when {
                    Condition::Always => v > 0,
                    Condition::Above(t) => v > 0 && hotter_than(e, hc, t) == Ordering::Greater,
                    Condition::Below(t) => v > 0 && hotter_than(e, hc, t) == Ordering::Less,
                },
                ProcessKind::Reaction { reactants, .. } => v > 0 && reactants.iter().all(|r| r.0 == id),
            })
    }

    /// Mass and total energy of the tile, given each segment's units.
    pub fn ledger(&self, table: &Compiled, amounts: &[u64]) -> (i128, i128) {
        let sub = table.get(self.substance);
        let (mut m, mut e) = (0i128, 0i128);
        for (i, &v) in amounts.iter().enumerate() {
            let mass = u128::from(v) * u128::from(sub.mass_per_unit);
            m += mass as i128;
            e += self.energy(i, v) as i128 + mass as i128 * i128::from(sub.energy);
        }
        (m, e)
    }

    /// Bytes a segment costs.
    pub fn bytes_per_segment(&self) -> usize {
        8 + core::mem::size_of::<R>() + 4 * self.faces
    }
}

/// A tile of mixtures: per segment a slot block, an energy, `LAMBDA_ROWS x
/// faces` carried remainders and an extension pointer, each as an array.
/// [`MixedTile::view`] hands one segment to the shared arithmetic.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MixedTile {
    pub faces: usize,
    blocks: Vec<SlotBlock>,
    energy: Vec<u128>,
    lambda: Vec<i64>,
    ext: Vec<Option<Box<Ext>>>,
}

impl MixedTile {
    pub fn new(faces: usize) -> Self {
        Self {
            faces,
            ..Default::default()
        }
    }

    pub fn len(&self) -> usize {
        self.blocks.len()
    }

    pub fn is_empty(&self) -> bool {
        self.blocks.is_empty()
    }

    /// Segment `i`'s contents.
    pub fn view(&mut self, i: usize) -> View<'_> {
        let w = LAMBDA_ROWS * self.faces;
        View::new(
            &mut self.blocks[i],
            &mut self.energy[i],
            &mut self.lambda[i * w..(i + 1) * w],
            &mut self.ext[i],
        )
    }

    /// Appends a segment holding `cell` (exact; a cell kept for another
    /// number of links starts its remainders at zero).
    pub fn push(&mut self, mut cell: Cell) {
        cell.view_faces(self.faces);
        let (block, energy, lambda, ext) = cell.into_parts();
        self.blocks.push(block);
        self.energy.push(energy);
        self.lambda.extend(lambda);
        self.ext.push(ext);
    }

    /// Segment `i` as a cell (exact).
    pub fn cell(&self, i: usize) -> Cell {
        let w = LAMBDA_ROWS * self.faces;
        Cell::from_parts(
            self.blocks[i],
            self.energy[i],
            self.lambda[i * w..(i + 1) * w].to_vec(),
            self.ext[i].clone(),
        )
    }

    /// Mass and total energy of the tile.
    pub fn ledger(&self, table: &Compiled) -> (i128, i128) {
        (0..self.len()).fold((0, 0), |(m, e), i| {
            let c = self.cell(i);
            (m + c.mass(table) as i128, e + c.total_energy(table))
        })
    }

    /// Bytes a segment costs, extension not counted.
    pub fn bytes_per_segment(&self) -> usize {
        core::mem::size_of::<SlotBlock>() + 16 + 8 * LAMBDA_ROWS * self.faces + core::mem::size_of::<Option<Box<Ext>>>()
    }
}
