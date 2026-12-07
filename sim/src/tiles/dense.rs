//! The dense step: the kernel's phases over a window of one liquid at one
//! energy (KERNEL.md section 8).

use super::*;

/// The dense links of one axis over `[x0, x1) x [y0, y1)` of the window:
/// phases B and C, inputs found by position (KERNEL.md section 8). `Y`
/// selects the axis; `along` and `cross` are the strides along and across
/// it.
#[inline(always)]
pub(super) fn dense_links<const Y: bool>(
    win: &mut Window,
    k: &LevelConsts,
    kf: (u64, i32),
    (x0, x1): (usize, usize),
    (y0, y1): (usize, usize),
) {
    let w = win.w;
    let n = w * w;
    let (along, cross) = if Y { (w, 1) } else { (1, w) };
    let Window {
        fl,
        hd,
        t,
        c,
        r,
        f,
        nc,
        ff,
        fr,
        ..
    } = win;
    let (own, other) = if Y { (n, 0) } else { (0, n) };
    let (c_al, r_al, f_al) = (&c[own..own + n], &r[own..own + n], &f[own..own + n]);
    let f_cr = &f[other..other + n];
    let (nc, ff, fr) = (&mut nc[own..own + n], &mut ff[own..own + n], &mut fr[own..own + n]);
    let len = x1 - x0;
    for y in y0..y1 {
        // Link q joins a = q and b = q + along.
        let q0 = y * w + x0;
        let b0 = q0 + along;
        let (fla, flb, hda, hdb, ta, tb) = (
            run(fl, q0, len),
            run(fl, b0, len),
            run(hd, q0, len),
            run(hd, b0, len),
            run(t, q0, len),
            run(t, b0, len),
        );
        let (f_back, f_own, f_fwd) = (run(f_al, q0 - along, len), run(f_al, q0, len), run(f_al, b0, len));
        let (f_alo, f_blo, f_ahi, f_bhi) = (
            run(f_cr, q0 - cross, len),
            run(f_cr, b0 - cross, len),
            run(f_cr, q0, len),
            run(f_cr, b0, len),
        );
        let (c_back, c_own, c_fwd, c_down, c_up) = (
            run(c_al, q0 - along, len),
            run(c_al, q0, len),
            run(c_al, b0, len),
            run(c_al, q0 - cross, len),
            run(c_al, q0 + cross, len),
        );
        let r_own = run(r_al, q0, len);
        let (nc, ff, fr) = (run_mut(nc, q0, len), run_mut(ff, q0, len), run_mut(fr, q0, len));
        for i in 0..len {
            let zf = fla[i].max(flb[i]);
            let sa = Side::open(hda[i], ta[i]);
            let sb = Side::open(hdb[i], tb[i]);
            let mut nf = [0; 6];
            nf[NF_BACK] = f_back[i];
            nf[NF_FWD] = f_fwd[i];
            nf[NF_A_LO] = f_alo[i];
            nf[NF_B_LO] = f_blo[i];
            nf[NF_A_HI] = f_ahi[i];
            nf[NF_B_HI] = f_bhi[i];
            let mut ncv = [0; 4];
            ncv[NC_BACK] = c_back[i];
            ncv[NC_FWD] = c_fwd[i];
            ncv[NC_DOWN] = c_down[i];
            ncv[NC_UP] = c_up[i];
            let inp = LinkIn {
                zf,
                zc: OPEN,
                a: sa,
                b: sb,
                c: c_own[i],
                r: r_own[i],
                flux: f_own[i],
                nf,
                nc: ncv,
                kf,
            };
            let (cn, rn) = kernel::momentum(&inp, k);
            let (fnew, rn) = kernel::flux(zf, OPEN, &sa, &sb, cn, rn);
            nc[i] = cn;
            ff[i] = fnew;
            fr[i] = rn;
        }
    }
}

/// The kernel's step over the dense arrays and index tables (KERNEL.md
/// section 8 gives the region each phase covers), for a window of one
/// class `class` (uniform or empty).
#[allow(clippy::too_many_arguments)]
pub(super) fn step_dense(
    tiles: &[Tile],
    ti: usize,
    t: usize,
    k: &LevelConsts,
    table: &Compiled,
    class: Class,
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
    let kf = match class {
        Class::Uniform { s, .. } => k.kf(table.get(s).friction),
        _ => (0, 0),
    };
    out.class = class;
    out.comp.clear();
    load(tiles, tile, t, win);

    // A: heads and amounts in transit, over the columns within 2 of the tile.
    let len = t + 4;
    for y in h - 2..h + t + 2 {
        let q0 = y * w + h - 2;
        let (fl, v) = (run(&win.fl, q0, len), run(&win.v, q0, len));
        let (r_w, r_e, r_s, r_n) = (
            run(&win.r, q0 - 1, len),
            run(&win.r, q0, len),
            run(&win.r, n + q0 - w, len),
            run(&win.r, n + q0, len),
        );
        let (hd, tr) = (run_mut(&mut win.hd, q0, len), run_mut(&mut win.t, q0, len));
        for i in 0..len {
            hd[i] = kernel::open_head(fl[i], v[i]);
            tr[i] = kernel::transit_part(r_w[i]) - kernel::transit_part(r_e[i]) + kernel::transit_part(r_s[i])
                - kernel::transit_part(r_n[i]);
        }
    }
    for &(l, a, b) in &g.transit {
        let r = kernel::transit_part(win.r[2 * n + l as usize]);
        win.t[a as usize] -= r;
        win.t[b as usize] += r;
    }

    // B and C: momentum and raw flux of every link touching a column within
    // 1 of the tile.
    dense_links::<false>(win, k, kf, (h - 2, h + t + 1), (h - 1, h + t + 1));
    dense_links::<true>(win, k, kf, (h - 1, h + t + 1), (h - 2, h + t + 1));
    for (l, nb) in &g.patches {
        let l = *l as usize;
        let (q, b) = if l >= n { (l - n, l - n + w) } else { (l, l + 1) };
        let zf = win.fl[q].max(win.fl[b]);
        let inp = win.link_in((q as u32, b as u32), (zf, OPEN), l, nb, kf);
        let (c, r) = kernel::momentum(&inp, k);
        let (f, r) = kernel::flux(zf, OPEN, &inp.a, &inp.b, c, r);
        (win.nc[l], win.ff[l], win.fr[l]) = (c, f, r);
    }
    for (i, nb, _) in &g.raw {
        let i = *i as usize;
        let (z, ab, l) = (g.link_z[i], g.link_ab[i], 2 * n + i);
        let inp = win.link_in(ab, z, l, nb, kf);
        let (c, r) = kernel::momentum(&inp, k);
        let (f, r) = kernel::flux(z.0, z.1, &inp.a, &inp.b, c, r);
        (win.nc[l], win.ff[l], win.fr[l]) = (c, f, r);
    }

    // D1: outflow of every segment within 1 of the tile.
    let len = t + 2;
    for y in h - 1..h + t + 1 {
        let q0 = y * w + h - 1;
        let (f_e, f_w, f_n, f_s) = (
            run(&win.ff, q0, len),
            run(&win.ff, q0 - 1, len),
            run(&win.ff, n + q0, len),
            run(&win.ff, n + q0 - w, len),
        );
        let out = run_mut(&mut win.out, q0, len);
        for i in 0..len {
            out[i] = kernel::outflow(f_e[i]).0
                + kernel::outflow(f_w[i]).1
                + kernel::outflow(f_n[i]).0
                + kernel::outflow(f_s[i]).1;
        }
    }
    for (i, _, (a, b)) in &g.raw {
        let (oa, ob) = kernel::outflow(win.ff[2 * n + *i as usize]);
        win.out[*a as usize] += oa;
        win.out[*b as usize] += ob;
    }

    // D2: limited flux of every link touching the tile, in place.
    for (y_rows, x_first, len, l_off, along) in [(h..h + t, h - 1, t + 1, 0, 1), (h - 1..h + t, h, t, n, w)] {
        for y in y_rows {
            let q0 = y * w + x_first;
            let (oa, va, ob, vb) = (
                run(&win.out, q0, len),
                run(&win.v, q0, len),
                run(&win.out, q0 + along, len),
                run(&win.v, q0 + along, len),
            );
            let (ff, fr) = (
                run_mut(&mut win.ff, l_off + q0, len),
                run_mut(&mut win.fr, l_off + q0, len),
            );
            for i in 0..len {
                (ff[i], fr[i]) = kernel::limit((ff[i], fr[i]), (oa[i], va[i]), (ob[i], vb[i]));
            }
        }
    }
    for (i, _) in &g.lim {
        let (i, l) = (*i as usize, 2 * n + *i as usize);
        let (a, b) = g.link_ab[i];
        let (a, b) = (a as usize, b as usize);
        let lim = kernel::limit((win.ff[l], win.fr[l]), (win.out[a], win.v[a]), (win.out[b], win.v[b]));
        (win.ff[l], win.fr[l]) = lim;
    }

    // E: apply, and write the tile's new state.
    *summary = TileSummary::default();
    let general = !g.lim.is_empty();
    if general {
        for y in h..h + t {
            win.net[y * w + h..y * w + h + t].fill(0);
        }
        for (i, (a, b)) in &g.lim {
            let f = i64::from(win.ff[2 * n + *i as usize]);
            win.net[*a as usize] -= f;
            win.net[*b as usize] += f;
        }
    }
    for ly in 0..t {
        let q0 = (ly + h) * w + h;
        let (v, o, nt) = (run(&win.v, q0, t), run(&win.out, q0, t), run(&win.net, q0, t));
        let (f_e, f_w, f_n, f_s) = (
            run(&win.ff, q0, t),
            run(&win.ff, q0 - 1, t),
            run(&win.ff, n + q0, t),
            run(&win.ff, n + q0 - w, t),
        );
        let (cx, cy, rx, ry) = (
            run(&win.nc, q0, t),
            run(&win.nc, n + q0, t),
            run(&win.fr, q0, t),
            run(&win.fr, n + q0, t),
        );
        let i0 = ly * t;
        let (ov, ocx, ofx, orx) = (
            run_mut(&mut out.v, i0, t),
            run_mut(&mut out.cx, i0, t),
            run_mut(&mut out.fx, i0, t),
            run_mut(&mut out.rx, i0, t),
        );
        ocx.copy_from_slice(cx);
        ofx.copy_from_slice(f_e);
        orx.copy_from_slice(rx);
        run_mut(&mut out.cy, i0, t).copy_from_slice(cy);
        run_mut(&mut out.fy, i0, t).copy_from_slice(f_n);
        run_mut(&mut out.ry, i0, t).copy_from_slice(ry);
        for i in 0..t {
            let mut d = i64::from(f_w[i]) - i64::from(f_e[i]) + i64::from(f_s[i]) - i64::from(f_n[i]);
            if general {
                d += nt[i];
            }
            ov[i] = kernel::apply(v[i], d);
            res.limited += u64::from(o[i] > i64::from(v[i]));
            summarise(summary, cx[i], f_e[i]);
            summarise(summary, cy[i], f_n[i]);
        }
    }
    for &(wi, li) in &g.own_segs {
        let (s, li) = (n + wi as usize, li as usize);
        out.gv[li] = kernel::apply(win.v[s], win.net[s]);
        if win.out[s] > i64::from(win.v[s]) {
            res.limited += 1;
        }
    }
    for &(wi, li) in &g.own_links {
        let (wi, li) = (wi as usize, li as usize);
        let l = 2 * n + wi;
        (out.gc[li], out.gf[li], out.gr[li]) = (win.nc[l], win.ff[l], win.fr[l]);
        summarise(summary, win.nc[l], win.ff[l]);
    }

    // Reservoirs: restore and book, in base units, with the mass and
    // energy of what they added (they restore the window's own contents).
    for &(s, v) in &tile.fixed {
        let cur = if s & GEN != 0 {
            &mut out.gv[(s & !GEN) as usize]
        } else {
            &mut out.v[s as usize]
        };
        let d = (i128::from(v) - i128::from(*cur)) << (2 * k.level);
        res.boundary += d;
        if let Class::Uniform { s, eps } = class {
            let sub = table.get(s);
            let m = d * i128::from(sub.mass_per_unit);
            res.booked += Booked {
                mass: m,
                energy: ((d * i128::from(eps)) << energy::EPS_SHIFT) + m * i128::from(sub.energy),
            };
        }
        *cur = v;
    }
}
