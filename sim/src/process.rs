//! Transitions, decay and reactions in one cell for one step
//! (SUBSTANCES.md sections 6.2 and 6.3). A pure function of the cell and
//! the step rate: cells may be visited in any order on any thread.
//!
//! Within a cell, the processes keyed on the substances present at the
//! start of the step run once each in table order, each seeing the state
//! the previous one left. Table order is priority: an earlier row takes a
//! shared reactant first.

use crate::cell::{Booked, Cell, Ext, hotter_than};
use crate::substance::{Compiled, Condition, Phase, ProcessKind, RATE_SHIFT};
use crate::wide::{U256, mul_div};
use core::cmp::Ordering;

/// What a cell's process step changed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Effect {
    /// Change in whole units of the domain's carrier phase: the tile step
    /// adds it to the kernel's segment amount.
    pub carrier_delta: i64,
    /// Mass and energy that left the domain (decay into nothing).
    pub booked: Booked,
    /// Processes that delivered a non-zero extent (for events).
    pub ran: u32,
}

/// The rate denominator of a step: `2^24 x steps a second`.
fn rate_den(steps_per_second: u32) -> u128 {
    u128::from(steps_per_second) << RATE_SHIFT
}

/// First-order progress with its carried fraction: `base x rate / D`
/// extents, the remainder kept for the next step, so the delivered total
/// never trails the exact sum by an extent or more.
fn progress(base: u128, rate: u32, rem: u64, d: u128) -> (u128, u64) {
    // base < 2^96, rate <= 60 x 2^24 < 2^30, rem < D < 2^62: under 2^127.
    let x = base * u128::from(rate) + u128::from(rem);
    (x / d, (x % d) as u64)
}

fn get_rem(cell: &Cell, p: u16) -> u64 {
    cell.ext
        .as_ref()
        .and_then(|e| e.rems.iter().find(|r| r.0 == p))
        .map_or(0, |r| r.1)
}

fn set_rem(cell: &mut Cell, p: u16, v: u64) {
    if v == 0 {
        if let Some(e) = cell.ext.as_mut() {
            e.rems.retain(|r| r.0 != p);
        }
        cell.trim_ext();
        return;
    }
    let e = cell.ext.get_or_insert_with(|| Box::new(Ext::default()));
    match e.rems.binary_search_by_key(&p, |r| r.0) {
        Ok(i) => e.rems[i].1 = v,
        Err(i) => e.rems.insert(i, (p, v)),
    }
}

/// One step of every process keyed on what the cell holds. `carrier` is
/// the phase whose units are the domain's volume (liquid for columns).
pub fn react(cell: &mut Cell, table: &Compiled, steps_per_second: u32, carrier: Phase) -> Effect {
    let mut fx = Effect::default();
    if cell.is_empty() {
        return fx;
    }
    // The processes to run, ascending: keyed on substances present now.
    let mut list = [0u16; 32];
    let mut n = 0usize;
    let mut spill: Vec<u16> = Vec::new();
    for s in cell.slots() {
        for &p in &table.keyed[s.id as usize] {
            if n < list.len() {
                list[n] = p;
                n += 1;
            } else {
                spill.push(p);
            }
        }
    }
    let mut procs: Vec<u16>;
    let run: &mut [u16] = if spill.is_empty() {
        &mut list[..n]
    } else {
        procs = list[..n].to_vec();
        procs.extend(spill);
        &mut procs
    };
    run.sort_unstable();
    // Remainders of processes not in this step's list lapse: their key is
    // gone, and a remainder is progress, not mass.
    if let Some(e) = cell.ext.as_mut() {
        e.rems.retain(|r| run.binary_search(&r.0).is_ok());
    }
    cell.trim_ext();
    let d = rate_den(steps_per_second);
    let delta = |table: &Compiled, id, units: i64| if table.get(id).phase == carrier { units } else { 0 };

    for &p in run.iter() {
        let proc = &table.processes[p as usize];
        match &proc.kind {
            ProcessKind::Transition {
                from,
                to,
                when,
                rate,
                latent_micro,
            } => {
                let m = cell.mass_of(table, *from);
                if m == 0 {
                    set_rem(cell, p, 0);
                    continue;
                }
                let hc = cell.heat_capacity(table);
                // Energy limit: the extent that brings the cell to the
                // threshold, `(10^6 E - HC T) / latent`.
                let mut x = m;
                match *when {
                    Condition::Above(t) => {
                        if hotter_than(cell.energy, hc, t) != Ordering::Greater {
                            set_rem(cell, p, 0);
                            continue;
                        }
                        let num = U256::mul(cell.energy, 1_000_000).minus(U256::mul(hc, u128::from(t)));
                        x = x.min(div_capped(num, *latent_micro as u128, m));
                    }
                    Condition::Below(t) => {
                        if hotter_than(cell.energy, hc, t) != Ordering::Less {
                            set_rem(cell, p, 0);
                            continue;
                        }
                        let num = U256::mul(hc, u128::from(t)).minus(U256::mul(cell.energy, 1_000_000));
                        x = x.min(div_capped(num, (-*latent_micro) as u128, m));
                    }
                    Condition::Always => {}
                }
                if let Some(r) = rate {
                    let (q, rem) = progress(m, *r, get_rem(cell, p), d);
                    set_rem(cell, p, rem);
                    x = x.min(q);
                }
                let src = table.get(*from);
                match to {
                    Some(to) => {
                        // Content energy moves from E: an endothermic step
                        // cannot take more than E holds.
                        let dst = table.get(*to);
                        let dh = i128::from(dst.energy) - i128::from(src.energy);
                        if dh > 0 {
                            x = x.min(cell.energy / dh as u128);
                        }
                        if x == 0 {
                            continue;
                        }
                        let u1 = cell.take(table, *from, x);
                        let u2 = cell.put(table, *to, x);
                        fx.carrier_delta += delta(table, *from, u1) + delta(table, *to, u2);
                        cell.energy = (cell.energy as i128 - x as i128 * dh) as u128;
                    }
                    None => {
                        if x == 0 {
                            continue;
                        }
                        // A sink: the mass leaves with its share of the
                        // sensible energy and its content energy.
                        let share = mul_div(cell.energy, x * u128::from(src.heat_capacity), hc).0;
                        let u1 = cell.take(table, *from, x);
                        fx.carrier_delta += delta(table, *from, u1);
                        cell.energy -= share;
                        fx.booked += Booked {
                            mass: -(x as i128),
                            energy: -(share as i128) - x as i128 * i128::from(src.energy),
                        };
                    }
                }
                fx.ran += 1;
            }
            ProcessKind::Reaction {
                reactants,
                products,
                rate,
                min_temperature_mk,
                requires_tags,
                release,
            } => {
                let hc = cell.heat_capacity(table);
                let warm = min_temperature_mk.is_none_or(|t| hotter_than(cell.energy, hc, t) != Ordering::Less);
                let tagged = *requires_tags == 0 || cell.tags(table) & requires_tags != 0;
                // Availability: whole extents each reactant can supply.
                let avail = reactants
                    .iter()
                    .map(|&(id, nu)| cell.mass_of(table, id) / u128::from(nu))
                    .min()
                    .unwrap_or(0);
                if !warm || !tagged || avail == 0 {
                    set_rem(cell, p, 0);
                    continue;
                }
                let (k, nu_k) = reactants[0];
                let base = cell.mass_of(table, k) / u128::from(nu_k);
                let (q, rem) = progress(base, *rate, get_rem(cell, p), d);
                set_rem(cell, p, rem);
                let mut e = q.min(avail);
                if *release < 0 {
                    e = e.min(cell.energy / (-*release) as u128);
                }
                if e == 0 {
                    continue;
                }
                for &(id, nu) in reactants {
                    let u = cell.take(table, id, e * u128::from(nu));
                    fx.carrier_delta += delta(table, id, u);
                }
                for &(id, nu) in products {
                    let u = cell.put(table, id, e * u128::from(nu));
                    fx.carrier_delta += delta(table, id, u);
                }
                cell.energy = (cell.energy as i128 + e as i128 * *release) as u128;
                fx.ran += 1;
            }
        }
    }
    fx
}

/// `min(floor(num / den), cap)`.
fn div_capped(num: U256, den: u128, cap: u128) -> u128 {
    if num.hi >= den {
        return cap;
    }
    num.div_rem(den).0.min(cap)
}
