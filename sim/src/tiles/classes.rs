//! Tile classes: settling a tile to the class its contents need, the
//! Mixed form, and the process pass (SUBSTANCES.md sections 4 and 6).

use super::*;

/// A segment's liquid volume (base units), mass (quanta) and energy
/// (sensible plus content, quanta) in the Mixed form, `v` its kernel
/// amount.
pub(super) fn seg_totals(c: &Comp, ns_t: usize, ls: usize, v: i32, level: u32, table: &Compiled) -> (i128, i128, i128) {
    let mut vol = 0i128;
    let mut mass = 0i128;
    let mut content = 0i128;
    for (p, &id) in c.pal.iter().enumerate() {
        let sub = table.get(id);
        let rem = if level > 0 { c.rem[p * ns_t + ls] } else { 0 };
        let units = levels::join(c.a[p * ns_t + ls], rem, level);
        if sub.phase == Phase::Liquid {
            vol += units;
        }
        let m = units * i128::from(sub.mass_per_unit) + i128::from(c.frac[p * ns_t + ls]);
        mass += m;
        content += m * i128::from(sub.energy);
    }
    let e = energy::join(c.eps[ls], v, c.rho[ls], c.erem[ls], level) as i128;
    (vol, mass, e + content)
}

/// Settles a tile written in the Mixed form (`st.comp` with any lanes) to
/// its class (SUBSTANCES.md 4.3): the lanes present stay; one liquid alone
/// is Heat, and Uniform when every segment's energy is one `eps` times its
/// units times `2^16` (by value, whatever its parts) and no link carries an
/// energy remainder; nothing at all is Empty. Past level 0 it writes the
/// tile's base remainders (dense into `rem.0`, general into `rem.1`) where
/// the class keeps them: the liquid's in the kernel's place (Uniform,
/// Heat), zeros when the lanes keep them; it returns whether it wrote
/// them. Arrays are cleared and compacted in place, so a tile's storage
/// keeps its capacity from step to step.
pub(super) fn settle(
    st: &mut TileState,
    (ns_t, nl_t): (usize, usize),
    t: usize,
    level: u32,
    table: &Compiled,
    rem: (&mut [u64], &mut [u64]),
) -> bool {
    let c = &mut st.comp;
    let pl = c.pal.len();
    let lane_present = |c: &Comp, p: usize| {
        c.a[p * ns_t..(p + 1) * ns_t].iter().any(|&x| x != 0)
            || c.frac[p * ns_t..(p + 1) * ns_t].iter().any(|&x| x != 0)
            || (level > 0 && c.rem[p * ns_t..(p + 1) * ns_t].iter().any(|&x| x != 0))
            || c.lr[p * nl_t..(p + 1) * nl_t].iter().any(|&x| x != 0)
    };
    // Compact the lanes in place: lane `p` present moves to `q <= p`.
    let mut q = 0;
    for p in 0..pl {
        if !lane_present(c, p) {
            continue;
        }
        if q < p {
            c.a.copy_within(p * ns_t..(p + 1) * ns_t, q * ns_t);
            c.frac.copy_within(p * ns_t..(p + 1) * ns_t, q * ns_t);
            if level > 0 {
                c.rem.copy_within(p * ns_t..(p + 1) * ns_t, q * ns_t);
            }
            c.lr.copy_within(p * nl_t..(p + 1) * nl_t, q * nl_t);
            c.pal[q] = c.pal[p];
        }
        q += 1;
    }
    c.pal.truncate(q);
    c.a.truncate(q * ns_t);
    c.frac.truncate(q * ns_t);
    if level > 0 {
        c.rem.truncate(q * ns_t);
    }
    c.lr.truncate(q * nl_t);
    let energy_left = c.rho.iter().any(|&x| x != 0) || c.erem.iter().any(|&x| x != 0) || c.er.iter().any(|&x| x != 0);
    let t2 = t * t;
    let (rd, rg) = rem;
    let zeros = |rd: &mut [u64], rg: &mut [u64]| {
        rd.fill(0);
        rg.fill(0);
        level > 0
    };
    if c.pal.is_empty() && !energy_left {
        st.class = Class::Empty;
        c.clear();
        return zeros(rd, rg);
    }
    let one_liquid = c.pal.len() == 1
        && table.get(c.pal[0]).phase == Phase::Liquid
        && c.frac.iter().all(|&x| x == 0)
        && c.prem.is_empty();
    if !one_liquid {
        st.class = Class::Mixed;
        return zeros(rd, rg);
    }
    // One liquid: its remainders move to the kernel's arrays.
    let s = c.pal[0];
    st.rx.copy_from_slice(&c.lr[..t2]);
    st.ry.copy_from_slice(&c.lr[t2..2 * t2]);
    st.gr.copy_from_slice(&c.lr[2 * t2..]);
    if level > 0 {
        rd.copy_from_slice(&c.rem[..t2]);
        rg.copy_from_slice(&c.rem[t2..]);
    }
    let r = |ls: usize| {
        if level == 0 {
            0
        } else if ls < t2 {
            rd[ls]
        } else {
            rg[ls - t2]
        }
    };
    // Uniform: no energy remainder on a link, and every segment's energy
    // `eps` times its units (`V 4^L + rem`) times `2^16` for one `eps`
    // (a dry segment none). The test reads the energy's value, not its
    // parts: past level 0 `energy::split` puts the energy of the units
    // under a level unit into `eps V + rho` once it passes one ELU, so a
    // uniform segment's parts need not be `(eps, 0, eps rem 2^16)`.
    let mut eps0: Option<u64> = None;
    let mut uniform = c.er.iter().all(|&x| x == 0);
    if uniform {
        for ls in 0..ns_t {
            let v = if ls < t2 { st.v[ls] } else { st.gv[ls - t2] };
            let units = ((v as u128) << (2 * level)) + u128::from(r(ls));
            let e = energy::join(c.eps[ls], v, c.rho[ls], c.erem[ls], level);
            let per = units << energy::EPS_SHIFT;
            // One division a wet segment; the product checks it is exact.
            let eps = if units == 0 {
                (e == 0).then_some(None)
            } else {
                let q = e / per;
                (q * per == e).then(|| u64::try_from(q).ok()).flatten().map(Some)
            };
            match (eps, eps0) {
                (Some(None), _) => {}
                (Some(Some(x)), None) => eps0 = Some(x),
                (Some(Some(x)), Some(y)) if x == y => {}
                _ => {
                    uniform = false;
                    break;
                }
            }
        }
    }
    if let (true, Some(eps)) = (uniform, eps0) {
        st.class = Class::Uniform { s, eps };
        c.clear();
        return level > 0;
    }
    st.class = Class::Heat { s };
    c.pal.clear();
    c.a.clear();
    c.lr.clear();
    c.frac.clear();
    c.rem.clear();
    level > 0
}

/// Writes a tile in the Mixed form (a no-op if it is): its liquid's
/// amounts, base remainders and link remainders move into a lane, a
/// Uniform tile's energy into per-segment parts.
pub(super) fn to_mixed(tile: &mut Tile, t: usize, level: u32) {
    let (ns_t, nl_t) = counts(tile, t);
    let t2 = t * t;
    let st = &mut tile.state;
    let (s, eps_u) = match st.class {
        Class::Mixed => return,
        Class::Empty => {
            let c = &mut st.comp;
            c.clear();
            c.eps.resize(ns_t, 0);
            c.rho.resize(ns_t, 0);
            c.erem.resize(ns_t, 0);
            c.er.resize(nl_t, 0);
            st.class = Class::Mixed;
            return;
        }
        Class::Uniform { s, eps } => (s, Some(eps)),
        Class::Heat { s } => (s, None),
    };
    // Arrays are refilled in place, keeping their capacity.
    let c = &mut st.comp;
    c.pal.clear();
    c.pal.push(s);
    c.a.clear();
    c.a.extend(st.v.iter().chain(&st.gv));
    c.frac.clear();
    c.frac.resize(ns_t, 0);
    c.lr.clear();
    c.lr.extend(st.rx.iter().chain(&st.ry).chain(&st.gr));
    st.rx.fill(0);
    st.ry.fill(0);
    st.gr.fill(0);
    c.rem.clear();
    if level > 0 {
        c.rem.extend(tile.rem.iter().chain(&tile.grem));
        tile.rem.fill(0);
        tile.grem.fill(0);
    }
    if let Some(eps) = eps_u {
        c.eps.clear();
        c.eps.resize(ns_t, eps);
        c.rho.clear();
        c.rho.resize(ns_t, 0);
        c.erem.clear();
        c.erem.extend(
            (0..ns_t)
                .map(|ls| (u128::from(eps) * u128::from(c.rem.get(ls).copied().unwrap_or(0))) << energy::EPS_SHIFT),
        );
        c.er.clear();
        c.er.resize(nl_t, 0);
    }
    debug_assert_eq!(c.a.len(), t2 + tile.gseg.len());
    st.class = Class::Mixed;
}

/// Settles a tile in the Mixed form ([`settle`]) and puts its base
/// remainders where its class keeps them.
pub(super) fn settle_tile(tile: &mut Tile, t: usize, level: u32, table: &Compiled) {
    let n = counts(tile, t);
    settle(&mut tile.state, n, t, level, table, (&mut tile.rem, &mut tile.grem));
}

/// Segment `ls` of a tile in the Mixed form as [`Lanes`].
pub(super) fn lanes_of(tile: &Tile, t: usize, ls: usize, level: u32) -> Lanes {
    let mut l = Lanes::default();
    lanes_into(tile, t, ls, level, &mut l);
    l
}

/// [`lanes_of`] into `l`, reusing its storage.
pub(super) fn lanes_into(tile: &Tile, t: usize, ls: usize, level: u32, l: &mut Lanes) {
    let (ns_t, _) = counts(tile, t);
    let t2 = t * t;
    let st = &tile.state;
    let c = &st.comp;
    let v = if ls < t2 { st.v[ls] } else { st.gv[ls - t2] };
    l.lanes.clear();
    l.lanes.extend((0..c.pal.len()).map(|p| Lane {
        id: c.pal[p],
        units: levels::join(
            c.a[p * ns_t + ls],
            if level > 0 { c.rem[p * ns_t + ls] } else { 0 },
            level,
        ) as u128,
        frac: u64::from(c.frac[p * ns_t + ls]),
    }));
    l.energy = energy::join(c.eps[ls], v, c.rho[ls], c.erem[ls], level);
    l.rems.clear();
    l.rems
        .extend(c.prem.iter().filter(|x| x.0 as usize == ls).map(|x| (x.1, x.2)));
}

/// Writes [`Lanes`] back to segment `ls` of a tile in the Mixed form,
/// adding lanes for new substances; the kernel's amount becomes the
/// liquids' sum, and the energy is split for it.
pub(super) fn put_lanes(tile: &mut Tile, t: usize, ls: usize, level: u32, l: &Lanes, table: &Compiled) {
    let (ns_t, nl_t) = counts(tile, t);
    let t2 = t * t;
    let st = &mut tile.state;
    let c = &mut st.comp;
    for lane in &l.lanes {
        if let Err(p) = c.pal.binary_search(&lane.id) {
            c.pal.insert(p, lane.id);
            c.a.splice(p * ns_t..p * ns_t, std::iter::repeat_n(0, ns_t));
            c.frac.splice(p * ns_t..p * ns_t, std::iter::repeat_n(0, ns_t));
            if level > 0 {
                c.rem.splice(p * ns_t..p * ns_t, std::iter::repeat_n(0, ns_t));
            }
            c.lr.splice(p * nl_t..p * nl_t, std::iter::repeat_n(0, nl_t));
        }
    }
    let mut v = 0i64;
    for p in 0..c.pal.len() {
        let lane = l.lanes.iter().find(|x| x.id == c.pal[p]);
        let (units, frac) = lane.map_or((0, 0), |x| (x.units, x.frac));
        let a = units >> (2 * level);
        let a = i32::try_from(a).expect("an amount passed 2^31 level units");
        c.a[p * ns_t + ls] = a;
        c.frac[p * ns_t + ls] = u32::try_from(frac).expect("a mass fraction past its unit");
        if level > 0 {
            c.rem[p * ns_t + ls] = (units & ((1u128 << (2 * level)) - 1)) as u64;
        }
        if table.get(c.pal[p]).phase == Phase::Liquid {
            v += i64::from(a);
        }
    }
    let v = kernel::apply(0, v);
    if ls < t2 {
        st.v[ls] = v;
    } else {
        st.gv[ls - t2] = v;
    }
    (c.eps[ls], c.rho[ls], c.erem[ls]) = energy::split(l.energy, v, level);
    c.prem.retain(|x| x.0 as usize != ls);
    c.prem.extend(l.rems.iter().map(|&(p, r)| (ls as u32, p, r)));
    c.prem.sort_unstable();
}

/// Whether a process keyed on liquid `s` can run in a segment of `s` alone
/// with energy `e` and heat capacity `hc` (any common scale): a decay, a
/// transition past its threshold, or a reaction with `s` its only reactant
/// whose temperature and tag conditions hold.
pub(super) fn may_run(table: &Compiled, s: SubstanceId, e: u128, hc: u128) -> bool {
    use crate::lanes::hotter_than;
    use crate::substance::{Condition, ProcessKind};
    use core::cmp::Ordering;
    table.keyed[s as usize]
        .iter()
        .any(|&p| match &table.processes[p as usize].kind {
            ProcessKind::Transition { when, .. } => match *when {
                Condition::Always => true,
                Condition::Above(t) => hotter_than(e, hc, t) == Ordering::Greater,
                Condition::Below(t) => hotter_than(e, hc, t) == Ordering::Less,
            },
            ProcessKind::Reaction {
                reactants,
                min_temperature_mk,
                requires_tags,
                ..
            } => {
                reactants.len() == 1
                    && min_temperature_mk.is_none_or(|t| hotter_than(e, hc, t) != Ordering::Less)
                    && (*requires_tags == 0 || table.get(s).tags & requires_tags != 0)
            }
        })
}

impl TileSet {
    /// The process step (SUBSTANCES.md 6), after the transport has been
    /// applied, on the listed tiles: every segment whose substances key a
    /// process that can run. A Uniform or Heat tile is checked without
    /// being expanded; one whose processes can run is written in the Mixed
    /// form, stepped and settled. A pure function of each segment, so the
    /// order does not matter.
    pub(super) fn react(&mut self, list: &[u32]) {
        let table = self.table.clone();
        if table.processes.is_empty() {
            return;
        }
        let (t, level) = (self.tile, self.consts.level);
        let d = crate::units::rate_den(&self.consts);
        // A segment's lanes and their copy before the step, in the first
        // window's reused storage.
        let win = &mut self.scratch[0];
        let (l, before) = (&mut win.lanes, &mut win.before);
        for &ti in list {
            let tile = &mut self.tiles[ti as usize];
            let (ns_t, _) = counts(tile, t);
            let t2 = t * t;
            let may = match tile.state.class {
                Class::Empty => false,
                Class::Uniform { s, eps } => may_run(
                    &table,
                    s,
                    u128::from(eps) << energy::EPS_SHIFT,
                    table.get(s).unit_heat(),
                ),
                Class::Heat { s } => {
                    !table.keyed[s as usize].is_empty()
                        && (0..ns_t).any(|ls| {
                            let v = if ls < t2 {
                                tile.state.v[ls]
                            } else {
                                tile.state.gv[ls - t2]
                            };
                            let r = if level > 0 {
                                if ls < t2 { tile.rem[ls] } else { tile.grem[ls - t2] }
                            } else {
                                0
                            };
                            let units = levels::join(v, r, level) as u128;
                            let c = &tile.state.comp;
                            units > 0
                                && may_run(
                                    &table,
                                    s,
                                    energy::join(c.eps[ls], v, c.rho[ls], c.erem[ls], level),
                                    units * table.get(s).unit_heat(),
                                )
                        })
                }
                Class::Mixed => tile.state.comp.pal.iter().any(|&s| !table.keyed[s as usize].is_empty()),
            };
            if !may {
                continue;
            }
            to_mixed(tile, t, level);
            for ls in 0..ns_t {
                lanes_into(tile, t, ls, level, l);
                if l.is_empty() {
                    continue;
                }
                // Field by field: a derived clone_from would reallocate.
                before.lanes.clone_from(&l.lanes);
                before.energy = l.energy;
                before.rems.clone_from(&l.rems);
                let v0 = l.liquid_units(&table);
                let fx = process::react(l, &table, d);
                if l != before {
                    self.ledger.converted += l.liquid_units(&table) - v0;
                    self.ledger.mass_boundary += fx.booked.mass;
                    self.ledger.energy_boundary += fx.booked.energy;
                    put_lanes(tile, t, ls, level, l, &table);
                }
            }
            settle_tile(tile, t, level, &table);
        }
    }
}
