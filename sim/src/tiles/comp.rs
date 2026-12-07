//! The component step: the kernel's phases with every amount a sum of
//! lanes (SUBSTANCES.md section 5).

use super::*;

/// Writes the window lane of each of a tile's substances (its palette for
/// Mixed, its liquid for Uniform and Heat) at the end of `map`, and
/// returns where they start and how many.
fn lane_map(pal: &[SubstanceId], st: &TileState, map: &mut Vec<usize>) -> (usize, usize) {
    let ids: &[SubstanceId] = match &st.class {
        Class::Uniform { s, .. } | Class::Heat { s } => std::slice::from_ref(s),
        Class::Mixed => &st.comp.pal,
        Class::Empty => &[],
    };
    let start = map.len();
    map.extend(ids.iter().map(|id| pal.binary_search(id).unwrap()));
    (start, ids.len())
}

/// The neighbour slot of tile `tix` in `tile.nb`.
#[inline(always)]
fn nb_slot(tile: &Tile, tix: u32) -> usize {
    tile.nb.iter().position(|&x| x == tix).unwrap()
}

/// Copies one segment's components from its source tile (local index
/// `ls`) into window segment `s`; `map` is the source's lanes in the
/// window.
#[inline(always)]
fn seg_in(win: &mut Window, src: &Tile, t: usize, map: &[usize], ls: usize, s: usize) {
    let (ns_w, pl) = (win.v.len(), win.pal.len());
    let st = &src.state;
    match st.class {
        Class::Empty => {}
        Class::Uniform { eps, .. } => {
            // Heat and Mixed segments were split under 2^62 ELU; a Uniform
            // tile keeps one eps while edits change its amounts, so its
            // segments are checked as they enter (SUBSTANCES.md section 3).
            assert!(
                u128::from(eps) * win.v[s] as u128 <= energy::MAX_ELU,
                "a segment's energy passed 2^62 ELU"
            );
            win.la[map[0] * ns_w + s] = win.v[s];
            win.eps[s] = eps;
        }
        Class::Heat { .. } => {
            win.la[map[0] * ns_w + s] = win.v[s];
            win.eps[s] = st.comp.eps[ls];
            win.rho[s] = st.comp.rho[ls];
        }
        Class::Mixed => {
            let ns_t = counts(src, t).0;
            for (p, &wl) in map.iter().enumerate() {
                win.la[wl * ns_w + s] = st.comp.a[p * ns_t + ls];
            }
            win.eps[s] = st.comp.eps[ls];
            win.rho[s] = st.comp.rho[ls];
        }
    }
    win.la[pl * ns_w + s] = win.rho[s].min(i32::MAX as u64) as i32;
}

/// Copies one link's lane remainders from its source tile (local index
/// `ll`) into window link `l`.
#[inline(always)]
fn link_in(win: &mut Window, src: &Tile, t: usize, map: &[usize], ll: usize, l: usize) {
    let (nl_w, pl) = (win.c.len(), win.pal.len());
    let st = &src.state;
    match st.class {
        Class::Empty => {}
        Class::Uniform { .. } => win.lr[map[0] * nl_w + l] = win.r[l],
        Class::Heat { .. } => {
            win.lr[map[0] * nl_w + l] = win.r[l];
            win.lr[pl * nl_w + l] = st.comp.er[ll];
        }
        Class::Mixed => {
            let nl_t = counts(src, t).1;
            for (p, &wl) in map.iter().enumerate() {
                win.lr[wl * nl_w + l] = st.comp.lr[p * nl_t + ll];
            }
            win.lr[pl * nl_w + l] = st.comp.er[ll];
        }
    }
}

/// The step of a window with components (SUBSTANCES.md section 5): the
/// kernel's phases with every amount a sum of lanes, through
/// [`components`]. Grid links are found by position, as in the dense
/// step, with the lanes in the inner loop; patches and general links go
/// through their index tables. Written in the Mixed form with the
/// window's lanes, then settled to the tile's class. Every array it uses
/// is the window's or the tile's own, reused from step to step.
#[allow(clippy::too_many_arguments)]
pub(super) fn step_comp(
    tiles: &[Tile],
    ti: usize,
    t: usize,
    k: &LevelConsts,
    table: &Compiled,
    fill: Fill,
    win: &mut Window,
    out: &mut TileState,
    summary: &mut TileSummary,
    res: &mut TileResult,
) {
    let tile = &tiles[ti];
    let g = &tile.win;
    let w = win.w;
    let n = w * w;
    let h = HALO;
    load(tiles, tile, t, win);
    let (ns_w, nl_w) = (win.v.len(), win.c.len());

    // The window's lanes: every substance of its tiles (and the reservoirs'
    // fill), then the energy remainder lane.
    win.pal.clear();
    for &nb in &tile.nb {
        if nb == NONE {
            continue;
        }
        let st = &tiles[nb as usize].state;
        match st.class {
            Class::Uniform { s, .. } | Class::Heat { s } => win.pal.push(s),
            Class::Mixed => win.pal.extend_from_slice(&st.comp.pal),
            Class::Empty => {}
        }
    }
    if !tile.fixed.is_empty() {
        win.pal.push(fill.s);
    }
    win.pal.sort_unstable();
    win.pal.dedup();
    let pl = win.pal.len();
    let np = pl + 1;
    win.liq.clear();
    win.liq
        .extend(win.pal.iter().map(|&id| table.get(id).phase == Phase::Liquid));
    win.lfric.clear();
    win.lfric.extend(win.pal.iter().map(|&id| table.get(id).friction));
    for (a, len) in [(&mut win.la, np * ns_w), (&mut win.lr, np * nl_w)] {
        a.clear();
        a.resize(len, 0);
    }
    // Raw and limited fluxes are written on every link phase C runs on
    // before any phase reads them.
    win.lf.resize(np * nl_w, 0);
    win.lfr.resize(np * nl_w, 0);
    for a in [&mut win.lo, &mut win.ln] {
        a.clear();
        a.resize(np * ns_w, 0);
    }
    for a in [&mut win.eps, &mut win.rho, &mut win.fric] {
        a.clear();
        a.resize(ns_w, 0);
    }
    win.rec.clear();
    win.rec.resize(ns_w, (0, 0));
    win.enet.clear();
    win.enet.resize(ns_w, 0);
    win.emix.clear();
    win.emix.resize(ns_w, false);
    win.tq.clear();
    win.tq.resize(nl_w, 0);
    // A share is read only on links phase C ran on.
    win.sh.resize(nl_w, Share::Dry);
    // The general part of the hand-on entries; the grid's are by position.
    win.ab.truncate(2 * n);
    win.ab.resize(nl_w, (0, 0));
    win.nbk.truncate(2 * n);
    win.nbk.resize(nl_w, [NONE; 2]);
    win.done.truncate(2 * n);
    win.done.resize(nl_w, false);
    // At most one entry a link and lane: sized once, as the lanes are.
    win.give.clear();
    win.give.reserve(np * nl_w);

    // Gather the lanes. A Uniform or Heat tile's liquid is the kernel's
    // amount and link remainder, already in the window.
    win.map.clear();
    for i in 0..9 {
        let nb = tile.nb[i];
        win.map_at[i] = if nb == NONE {
            (0, 0)
        } else {
            lane_map(&win.pal, &tiles[nb as usize].state, &mut win.map)
        };
    }
    let map = std::mem::take(&mut win.map);
    let map_at = win.map_at;
    let lanes_of = |slot: usize| {
        let (s0, len) = map_at[slot];
        s0..s0 + len
    };
    // Dense positions by runs: the left halo, the tile's own columns and
    // the right halo of each window row, each from one source tile.
    for wy in 0..w {
        let gy = wy as isize - h as isize;
        let (dy, ly) = if gy < 0 {
            (0, (gy + t as isize) as usize)
        } else if gy >= t as isize {
            (2, (gy - t as isize) as usize)
        } else {
            (1, gy as usize)
        };
        for (dx, wx0, lx0, len) in [(0, 0, t - h, h), (1, h, 0, t), (2, h + t, 0, h)] {
            let slot = dx + 3 * dy;
            let nb = tile.nb[slot];
            if nb == NONE {
                continue;
            }
            let src = &tiles[nb as usize];
            let m = &map[lanes_of(slot)];
            for i in 0..len {
                let (q, lq) = (wy * w + wx0 + i, ly * t + lx0 + i);
                if src.floor[lq] == WALL {
                    continue;
                }
                seg_in(win, src, t, m, lq, q);
                link_in(win, src, t, m, lq, q);
                link_in(win, src, t, m, t * t + lq, n + q);
            }
        }
    }
    for (i, &(st, si)) in g.seg_src.iter().enumerate() {
        let src = &tiles[st as usize];
        let m = &map[lanes_of(nb_slot(tile, st))];
        seg_in(win, src, t, m, t * t + si as usize, n + i);
    }
    for (i, &(st, si)) in g.link_src.iter().enumerate() {
        let src = &tiles[st as usize];
        let m = &map[lanes_of(nb_slot(tile, st))];
        link_in(win, src, t, m, 2 * t * t + si as usize, 2 * n + i);
    }
    let old_map = lanes_of(4);
    win.map = map;

    // Friction of each segment's contents: the volume-weighted mean of its
    // liquids' factors (SUBSTANCES.md 5.4).
    for s in 0..ns_w - 1 {
        let v = win.v[s];
        if v == 0 {
            continue;
        }
        let mut sum = 0u128;
        let mut only = None;
        for p in 0..pl {
            let a = win.la[p * ns_w + s];
            if win.liq[p] && a != 0 {
                let r = win.lfric[p];
                only = if a == v { Some(r) } else { None };
                sum += a as u128 * u128::from(r);
            }
        }
        win.fric[s] = only.unwrap_or((sum / v as u128) as u64);
    }

    // A: heads and amounts in transit (the liquids' sum on each link).
    for l in 0..nl_w {
        let mut q = 0;
        for p in 0..pl {
            if win.liq[p] {
                q += kernel::transit_part(win.lr[p * nl_w + l]);
            }
        }
        win.tq[l] = q;
    }
    for y in h - 2..h + t + 2 {
        for x in h - 2..h + t + 2 {
            let q = y * w + x;
            win.hd[q] = kernel::open_head(win.fl[q], win.v[q]);
            win.t[q] = win.tq[q - 1] - win.tq[q] + win.tq[n + q - w] - win.tq[n + q];
        }
    }
    for &(l, a, b) in &g.transit {
        let r = win.tq[2 * n + l as usize];
        win.t[a as usize] -= r;
        win.t[b as usize] += r;
    }

    // B and C: momentum, share and every lane's raw flux; grid links by
    // position, then patches and general links through their tables.
    comp_links::<false>(win, k, (h - 2, h + t + 1), (h - 1, h + t + 1));
    comp_links::<true>(win, k, (h - 1, h + t + 1), (h - 2, h + t + 1));
    for (l, nb) in &g.patches {
        let l = *l as usize;
        let (q, b) = if l >= n { (l - n, l - n + w) } else { (l, l + 1) };
        let zf = win.fl[q].max(win.fl[b]);
        comp_link(win, k, l, (q as u32, b as u32), (zf, OPEN), nb);
    }
    for (i, nb, _) in &g.raw {
        let i = *i as usize;
        comp_link(win, k, 2 * n + i, g.link_ab[i], g.link_z[i], nb);
    }
    hand_on(win);
    // The patches' hand-on entries back to the grid's.
    for &(l, _) in &g.patches {
        let l = l as usize;
        let (d, ab, nbk) = grid_link(l, w);
        (win.done[l], win.ab[l], win.nbk[l]) = (d, ab, nbk);
    }

    // D1: every lane's outflow from the segments within 1 of the tile.
    for p in 0..np {
        let (lf, lo) = (&win.lf[p * nl_w..(p + 1) * nl_w], &mut win.lo[p * ns_w..(p + 1) * ns_w]);
        for y in h - 1..h + t + 1 {
            for x in h - 1..h + t + 1 {
                let q = y * w + x;
                lo[q] = kernel::outflow(lf[q]).0
                    + kernel::outflow(lf[q - 1]).1
                    + kernel::outflow(lf[n + q]).0
                    + kernel::outflow(lf[n + q - w]).1;
            }
        }
        for (i, _, (a, b)) in &g.raw {
            let (oa, ob) = kernel::outflow(lf[2 * n + *i as usize]);
            lo[*a as usize] += oa;
            lo[*b as usize] += ob;
        }
    }

    // D2: every lane limited against its own amount, on the links touching
    // the tile; the volume flux is the liquids' sum. The limit reads the
    // true endpoints `(a, b)`, the net the endpoints restricted to the tile
    // (else the sink) `(ra, rb)`.
    let mut limit_link = |l: usize, (a, b): (usize, usize), (ra, rb): (usize, usize)| {
        let mut f = 0i32;
        for p in 0..np {
            let (li, ai, bi) = (p * nl_w + l, p * ns_w + a, p * ns_w + b);
            (win.lf[li], win.lfr[li]) = kernel::limit(
                (win.lf[li], win.lfr[li]),
                (win.lo[ai], win.la[ai]),
                (win.lo[bi], win.la[bi]),
            );
            if p < pl && win.liq[p] {
                f += win.lf[li];
            }
            win.ln[p * ns_w + ra] -= i64::from(win.lf[li]);
            win.ln[p * ns_w + rb] += i64::from(win.lf[li]);
        }
        win.ff[l] = f;
        // Energy with the volume, at the source's eps: a 64-bit product,
        // as `|f|` is at most the source's volume and `eps V <= 2^62`.
        if f != 0 {
            let ((src, dst), (rs, rd)) = if f > 0 { ((a, b), (ra, rb)) } else { ((b, a), (rb, ra)) };
            let e = i128::from(win.eps[src] * u64::from(f.unsigned_abs()));
            win.enet[rs] -= e;
            win.enet[rd] += e;
            win.emix[rd] |= win.eps[src] != win.eps[dst];
        }
    };
    for y in h..h + t {
        for x in h - 1..h + t {
            let q = y * w + x;
            limit_link(q, (q, q + 1), (q, q + 1));
        }
    }
    for y in h - 1..h + t {
        for x in h..h + t {
            let q = y * w + x;
            limit_link(n + q, (q, q + w), (q, q + w));
        }
    }
    for &(i, (a, b)) in &g.lim {
        let (ta, tb) = g.link_ab[i as usize];
        limit_link(2 * n + i as usize, (ta as usize, tb as usize), (a as usize, b as usize));
    }

    // E: apply every lane and the energy, and write the tile in the Mixed
    // form with the window's lanes.
    let (ns_t, nl_t) = counts(tile, t);
    let level = k.level;
    let old = &tile.state;
    let old_map = &win.map[old_map];
    let c = &mut out.comp;
    c.pal.clone_from(&win.pal);
    c.a.clear();
    c.a.resize(pl * ns_t, 0);
    c.frac.clear();
    c.frac.resize(pl * ns_t, 0);
    c.rem.clear();
    if level > 0 {
        c.rem.resize(pl * ns_t, 0);
    }
    c.lr.clear();
    c.lr.resize(pl * nl_t, 0);
    c.eps.clear();
    c.eps.resize(ns_t, 0);
    c.rho.clear();
    c.rho.resize(ns_t, 0);
    c.er.clear();
    c.er.resize(nl_t, 0);
    c.erem.clear();
    c.erem.resize(ns_t, 0);
    c.prem.clear();
    // What the step does not touch: remainders, fractions, erem and
    // process remainders, from the tile's old state.
    match old.class {
        Class::Empty => {}
        Class::Uniform { eps, .. } => {
            if level > 0 {
                let rems = tile.rem.iter().chain(&tile.grem);
                for (ls, &r) in rems.enumerate() {
                    c.rem[old_map[0] * ns_t + ls] = r;
                    c.erem[ls] = (u128::from(eps) * u128::from(r)) << energy::EPS_SHIFT;
                }
            }
        }
        Class::Heat { .. } => {
            if level > 0 {
                for (ls, &r) in tile.rem.iter().chain(&tile.grem).enumerate() {
                    c.rem[old_map[0] * ns_t + ls] = r;
                }
            }
            c.erem.copy_from_slice(&old.comp.erem);
        }
        Class::Mixed => {
            for (p, &wl) in old_map.iter().enumerate() {
                c.frac[wl * ns_t..(wl + 1) * ns_t].copy_from_slice(&old.comp.frac[p * ns_t..(p + 1) * ns_t]);
                if level > 0 {
                    c.rem[wl * ns_t..(wl + 1) * ns_t].copy_from_slice(&old.comp.rem[p * ns_t..(p + 1) * ns_t]);
                }
            }
            c.erem.copy_from_slice(&old.comp.erem);
            c.prem.clone_from(&old.comp.prem);
        }
    }
    *summary = TileSummary::default();
    let mut apply = |s: usize, ls: usize, res: &mut TileResult| -> i32 {
        let mut v_new = 0i64;
        let mut limited = false;
        for p in 0..pl {
            let a = kernel::apply(win.la[p * ns_w + s], win.ln[p * ns_w + s]);
            debug_assert!(a >= 0);
            c.a[p * ns_t + ls] = a;
            if win.liq[p] {
                v_new += i64::from(a);
                limited |= win.lo[p * ns_w + s] > i64::from(win.la[p * ns_w + s]);
            }
        }
        let v_new = kernel::apply(0, v_new);
        res.limited += u64::from(limited);
        let (eps, rho) = components::energy(
            win.eps[s],
            win.v[s],
            win.rho[s],
            v_new,
            win.enet[s],
            win.ln[pl * ns_w + s],
            win.emix[s],
        );
        (c.eps[ls], c.rho[ls]) = (eps, rho);
        v_new
    };
    for ly in 0..t {
        for lx in 0..t {
            let (q, lq) = ((ly + h) * w + lx + h, ly * t + lx);
            if tile.floor[lq] == WALL {
                out.v[lq] = 0;
                continue;
            }
            out.v[lq] = apply(q, lq, res);
        }
    }
    for &(wi, li) in &g.own_segs {
        out.gv[li as usize] = apply(n + wi as usize, t * t + li as usize, res);
    }
    let mut link_out = |l: usize, ll: usize, out_c: &mut i64, out_f: &mut i32| {
        *out_c = win.nc[l];
        *out_f = win.ff[l];
        for p in 0..pl {
            c.lr[p * nl_t + ll] = win.lfr[p * nl_w + l];
        }
        c.er[ll] = win.lfr[pl * nl_w + l];
        summarise(summary, win.nc[l], win.ff[l]);
    };
    for ly in 0..t {
        for lx in 0..t {
            let (q, lq) = ((ly + h) * w + lx + h, ly * t + lx);
            link_out(q, lq, &mut out.cx[lq], &mut out.fx[lq]);
            link_out(n + q, t * t + lq, &mut out.cy[lq], &mut out.fy[lq]);
        }
    }
    for &(wi, li) in &g.own_links {
        let li = li as usize;
        link_out(2 * n + wi as usize, 2 * t * t + li, &mut out.gc[li], &mut out.gf[li]);
    }
    out.rx.fill(0);
    out.ry.fill(0);
    out.gr.fill(0);
    out.class = Class::Mixed;

    // Reservoirs: back to the fill alone at its eps, booking the change.
    let fl = win.pal.binary_search(&fill.s).ok();
    for &(sref, v) in &tile.fixed {
        let (ls, kv) = if sref & GEN != 0 {
            let gi = (sref & !GEN) as usize;
            (t * t + gi, &mut out.gv[gi])
        } else {
            (sref as usize, &mut out.v[sref as usize])
        };
        let before = seg_totals(&out.comp, ns_t, ls, *kv, level, table);
        res.boundary -= before.0;
        let c = &mut out.comp;
        for p in 0..pl {
            c.a[p * ns_t + ls] = 0;
            c.frac[p * ns_t + ls] = 0;
            if level > 0 && Some(p) != fl {
                c.rem[p * ns_t + ls] = 0;
            }
        }
        let fl = fl.expect("the fill is a lane of a window with reservoirs");
        c.a[fl * ns_t + ls] = v;
        let r = if level > 0 { c.rem[fl * ns_t + ls] } else { 0 };
        (c.eps[ls], c.rho[ls]) = (fill.eps, 0);
        c.erem[ls] = (u128::from(fill.eps) * u128::from(r)) << energy::EPS_SHIFT;
        *kv = v;
        let after = seg_totals(&out.comp, ns_t, ls, v, level, table);
        res.boundary += after.0;
        res.booked += Booked {
            mass: after.1 - before.1,
            energy: after.2 - before.2,
        };
    }
    res.rem.resize(ns_t, 0);
    let (rd, rg) = res.rem.split_at_mut(t * t);
    res.has_rem = settle(out, (ns_t, nl_t), t, level, table, (rd, rg));
}

/// Phases B and C of one link in component mode: its velocity, its share
/// and fraction `phi`, and every lane's raw flux.
pub(super) fn comp_link(win: &mut Window, k: &LevelConsts, l: usize, ab: (u32, u32), z: (i32, i32), nb: &[u32; 8]) {
    let (ns_w, nl_w) = (win.v.len(), win.c.len());
    let (a, b) = (ab.0 as usize, ab.1 as usize);
    let r = components::link_friction((win.fric[a], win.v[a]), (win.fric[b], win.v[b]));
    let inp = win.link_in(ab, z, l, nb, k.kf(r));
    let (c, keep) = kernel::momentum_keep(&inp, k);
    win.nc[l] = c;
    let sh = if keep {
        kernel::share(z.0, z.1, &inp.a, &inp.b, c)
    } else {
        Share::Dry
    };
    let (up, phi) = match sh {
        Share::Move { x0, up_a } => {
            let u = if up_a { a } else { b };
            (u, components::phi(x0, win.v[u], c, &mut win.rec[u]))
        }
        _ => (a, 0),
    };
    win.sh[l] = sh;
    win.ab[l] = ab;
    win.nbk[l] = [nb[0], nb[1]];
    win.done[l] = true;
    let pl = win.pal.len();
    let v_up = win.v[up];
    // A patch is a grid link, recorded as a possible giver by
    // `comp_links`; only general links are recorded here.
    let record = l >= 2 * (win.w * win.w);
    for p in 0..=pl {
        let (aa, bb) = (win.la[p * ns_w + a], win.la[p * ns_w + b]);
        let liquid = p < pl && win.liq[p];
        let a_up = win.la[p * ns_w + up];
        let li = p * nl_w + l;
        let r = win.lr[li];
        (win.lf[li], win.lfr[li]) = components::flux(sh, phi, a_up, v_up, liquid, aa == 0 && bb == 0, r);
        if record && r != 0 && (if r > 0 { aa } else { bb }) == 0 {
            win.give.push((l as u32, p as u32));
        }
    }
}

/// Phases B and C of the grid links of one axis over `[x0, x1) x [y0, y1)`
/// of the window, inputs found by position as in [`dense_links`]: the
/// velocity, the share and `phi`, and every lane's raw flux. A dense
/// position is an open segment (no ceiling), so its side is
/// [`Side::open`]. The same arithmetic as [`comp_link`] on the slots
/// [`slots_read`] names; a tile's patches are recomputed through
/// [`comp_link`] after.
#[inline(always)]
fn comp_links<const Y: bool>(win: &mut Window, k: &LevelConsts, (x0, x1): (usize, usize), (y0, y1): (usize, usize)) {
    let w = win.w;
    let n = w * w;
    let (ns_w, nl_w) = (win.v.len(), win.c.len());
    let pl = win.pal.len();
    let (along, cross) = if Y { (w, 1) } else { (1, w) };
    let (own, other) = if Y { (n, 0) } else { (0, n) };
    let Window {
        fl,
        hd,
        v,
        t,
        c,
        r,
        f,
        nc,
        liq,
        la,
        lr,
        lf,
        lfr,
        fric,
        rec,
        sh,
        give,
        ..
    } = win;
    let len = x1 - x0;
    for y in y0..y1 {
        let q0 = y * w + x0;
        let b0 = q0 + along;
        for i in 0..len {
            let (a, b) = (q0 + i, b0 + i);
            let l = own + a;
            let zf = fl[a].max(fl[b]);
            let sa = Side::open(hd[a], t[a]);
            let sb = Side::open(hd[b], t[b]);
            let mut nf = [0; 6];
            nf[NF_BACK] = f[own + a - along];
            nf[NF_FWD] = f[own + b];
            nf[NF_A_LO] = f[other + a - cross];
            nf[NF_A_HI] = f[other + a];
            nf[NF_B_LO] = f[other + b - cross];
            nf[NF_B_HI] = f[other + b];
            let mut ncv = [0; 4];
            ncv[NC_BACK] = c[own + a - along];
            ncv[NC_FWD] = c[own + b];
            ncv[NC_DOWN] = c[own + a - cross];
            ncv[NC_UP] = c[own + a + cross];
            let kf = k.kf(components::link_friction((fric[a], v[a]), (fric[b], v[b])));
            let inp = LinkIn {
                zf,
                zc: OPEN,
                a: sa,
                b: sb,
                c: c[l],
                r: r[l],
                flux: f[l],
                nf,
                nc: ncv,
                kf,
            };
            let (cn, keep) = kernel::momentum_keep(&inp, k);
            nc[l] = cn;
            let s = if keep {
                kernel::share(zf, OPEN, &sa, &sb, cn)
            } else {
                Share::Dry
            };
            let (up, phi) = match s {
                Share::Move { x0, up_a } => {
                    let u = if up_a { a } else { b };
                    (u, components::phi(x0, v[u], cn, &mut rec[u]))
                }
                _ => (a, 0),
            };
            sh[l] = s;
            let v_up = v[up];
            for p in 0..=pl {
                let (aa, bb) = (la[p * ns_w + a], la[p * ns_w + b]);
                let liquid = p < pl && liq[p];
                let a_up = la[p * ns_w + up];
                let li = p * nl_w + l;
                let r = lr[li];
                (lf[li], lfr[li]) = components::flux(s, phi, a_up, v_up, liquid, aa == 0 && bb == 0, r);
                if r != 0 && (if r > 0 { aa } else { bb }) == 0 {
                    give.push((l as u32, p as u32));
                }
            }
        }
    }
}

/// Phase C, last: remainders stranded by the units they were progress
/// for (SUBSTANCES.md 5.3). A link's remainder of a component whose
/// upwind segment (by the remainder's sign) holds none of it, while that
/// segment is wet and the link does not now move the other way, belongs
/// to the units that already crossed: it passes to the next link along
/// the axis, when that link moves the same way out of the downwind
/// segment, which holds the component, and names this link as its
/// neighbour back. Otherwise it stays (and clears once neither endpoint
/// holds the component). The total of the remainders is kept, so a
/// component's mass-weighted position advances by `phi` a step to within
/// the remainders on the links its upwind segments feed.
///
/// A link that gives has no units upwind, so its flux is zero and its new
/// remainder was its old one; a link that receives has units upwind, so
/// it never gives the same component in the same step, and the hand-on
/// does not depend on the order of the links. A component that is its
/// segments' whole volume never gives (an empty upwind is a dry one), so
/// a one-liquid tile keeps the kernel's bits.
///
/// It visits only the possible givers phase C recorded (`Window::give`),
/// in the order phase C formed them. A link and lane can give only with a
/// nonzero old remainder whose upwind segment holds none of the lane;
/// that is the record's test, on inputs nothing in phase C changes, so
/// every giver is in the list, and each once (a patch is recorded by the
/// grid pass only). The rest of the test runs here, after the patches and
/// general links have their shares.
pub(super) fn hand_on(win: &mut Window) {
    let (ns_w, nl_w) = (win.v.len(), win.c.len());
    let give = std::mem::take(&mut win.give);
    for &(l, p) in &give {
        let (l, p) = (l as usize, p as usize);
        if !win.done[l] {
            continue;
        }
        let (a, b) = (win.ab[l].0 as usize, win.ab[l].1 as usize);
        let still = match win.sh[l] {
            Share::Still => None,
            Share::Move { up_a, .. } => Some(up_a),
            Share::Dry => continue,
        };
        let r = win.lr[p * nl_w + l];
        let pos = r > 0;
        if r == 0 || still.is_some_and(|up_a| up_a != pos) {
            continue;
        }
        let (u, d) = if pos { (a, b) } else { (b, a) };
        if win.la[p * ns_w + u] != 0 || win.v[u] == 0 || win.la[p * ns_w + d] == 0 {
            continue;
        }
        let m = win.nbk[l][usize::from(pos)];
        if m == NONE || !win.done[m as usize] {
            continue;
        }
        let m = m as usize;
        if win.nbk[m][usize::from(!pos)] as usize != l {
            continue;
        }
        let Share::Move { up_a, .. } = win.sh[m] else {
            continue;
        };
        let um = if up_a { win.ab[m].0 } else { win.ab[m].1 } as usize;
        if up_a != pos || um != d {
            continue;
        }
        win.lfr[p * nl_w + l] = 0;
        let i = p * nl_w + m;
        (win.lf[i], win.lfr[i]) = kernel::carry((i64::from(win.lf[i]) << R_SHIFT) + i64::from(win.lfr[i]), r);
    }
    win.give = give;
}
