//! The working window: a tile and its halo gathered into flat arrays, and the
//! helpers every phase reads it through (KERNEL.md section 8).

use super::*;

/// A thread's working window: a tile and its halo, `W = T + 2 HALO` on a
/// side, row-major.
#[derive(Clone, Debug)]
pub(super) struct Window {
    pub(super) w: usize,
    /// Dense floors (`W^2`).
    pub(super) fl: Vec<i32>,
    /// Segments (`W^2` dense, then general, then the sink): head, amount,
    /// amount in transit (Q16), capacity and slot stiffness, outflow, and
    /// the net of general links (phase E).
    pub(super) hd: Vec<i32>,
    pub(super) v: Vec<i32>,
    pub(super) t: Vec<i32>,
    pub(super) cap: Vec<i32>,
    pub(super) kk: Vec<i32>,
    pub(super) out: Vec<i64>,
    pub(super) net: Vec<i64>,
    /// Links (`W^2` x, `W^2` y, then general, then the empty slot): old
    /// velocity, remainder and flux; new velocity (phase B), raw then
    /// limited flux and remainder (phases C and D2).
    pub(super) c: Vec<i64>,
    pub(super) r: Vec<i32>,
    pub(super) f: Vec<i32>,
    pub(super) nc: Vec<i64>,
    pub(super) ff: Vec<i32>,
    pub(super) fr: Vec<i32>,
    /// Component mode (`step_comp`): the window's substances (ascending)
    /// and whether each is a liquid; lanes are those plus the energy
    /// remainder lane `rho`, last.
    pub(super) pal: Vec<SubstanceId>,
    pub(super) liq: Vec<bool>,
    /// Per lane and segment: amount, outflow, net; per lane and link: old
    /// remainder, raw then limited flux, new remainder.
    pub(super) la: Vec<i32>,
    pub(super) lo: Vec<i64>,
    pub(super) ln: Vec<i64>,
    pub(super) lr: Vec<i32>,
    pub(super) lf: Vec<i32>,
    pub(super) lfr: Vec<i32>,
    /// Per segment: energy parts, friction factor, reciprocal of the
    /// volume (`(0, 0)` until formed), energy net from `eps F`, and
    /// whether an inflow came at another `eps`.
    pub(super) eps: Vec<u64>,
    pub(super) rho: Vec<u64>,
    pub(super) fric: Vec<u64>,
    pub(super) rec: Vec<(u64, i32)>,
    pub(super) enet: Vec<i128>,
    pub(super) emix: Vec<bool>,
    /// Per lane: its substance's friction factor.
    pub(super) lfric: Vec<u64>,
    /// Window lane of each substance of the tile at neighbour slot `i`
    /// (as [`Tile::nb`]): `map[map_at[i].0..map_at[i].0 + map_at[i].1]`.
    pub(super) map: Vec<usize>,
    pub(super) map_at: [(usize, usize); 9],
    /// Per link: amount in transit (Q16, the liquids' sum) and phase C's
    /// share.
    pub(super) tq: Vec<i32>,
    pub(super) sh: Vec<Share>,
    /// Per link stepped in component mode: its endpoints and its
    /// neighbours along its axis (`BACK`, `FWD`), for the hand-on of
    /// stranded remainders; `done` marks the links phase C ran on. The
    /// dense part holds the grid's values by position, set once
    /// ([`grid_link`]); a tile's patches and general links overwrite their
    /// entries and the patches are restored after the hand-on.
    pub(super) ab: Vec<(u32, u32)>,
    pub(super) nbk: Vec<[u32; 2]>,
    pub(super) done: Vec<bool>,
    /// The possible givers of a hand-on, `(link, lane)`, recorded by phase
    /// C in the order it forms the fluxes: a nonzero old remainder whose
    /// upwind segment (by the remainder's sign) holds none of the lane.
    pub(super) give: Vec<(u32, u32)>,
    /// Phase C's per-link values every lane of a grid row reads, a row at
    /// a time: the share's `x0` (0 when still or dry), `phi` (0 when
    /// still or dry), the upwind volume, whether the upwind end is `a`,
    /// and whether the link keeps its remainders (not dry).
    pub(super) rx0: Vec<i64>,
    pub(super) rphi: Vec<u64>,
    pub(super) rvup: Vec<i32>,
    pub(super) rup: Vec<bool>,
    pub(super) rkeep: Vec<bool>,
    /// Per grid link: the energy with the volume flux, `eps_src F`
    /// (phase D2, signed as the flux).
    pub(super) fe: Vec<i64>,
    /// Per tile segment: the new volume, the liquids' sum, and whether a
    /// liquid lane was limited (phase E).
    pub(super) vacc: Vec<i64>,
    pub(super) lim: Vec<bool>,
    /// The process pass's segment and its copy before the step (used on
    /// the first window only).
    pub(super) lanes: Lanes,
    pub(super) before: Lanes,
}

/// A dense link slot's hand-on entries by position (`l < 2 W^2`): whether
/// phase C runs on it in component mode (the regions of
/// [`step_comp`](super::comp::step_comp)), its endpoints, and its
/// neighbours back and forward along its axis, as [`slots_read`] gives
/// them.
pub(super) fn grid_link(l: usize, w: usize) -> (bool, (u32, u32), [u32; 2]) {
    let n = w * w;
    let (axis, q) = if l < n { (0u8, l) } else { (1u8, l - n) };
    let (x, y) = (q % w, q / w);
    let h = HALO;
    let t = w - 2 * h;
    let done = if axis == 0 {
        (h - 1..h + t + 1).contains(&y) && (h - 2..h + t + 1).contains(&x)
    } else {
        (h - 2..h + t + 1).contains(&y) && (h - 1..h + t + 1).contains(&x)
    };
    let along = if axis == 0 { 1 } else { w };
    if !done {
        return (false, (q as u32, q as u32), [NONE; 2]);
    }
    let s = slots_read(q, axis, w);
    (true, (q as u32, (q + along) as u32), [s[0], s[1]])
}

impl Window {
    pub(super) fn new(t: usize) -> Self {
        let w = t + 2 * HALO;
        let n = w * w;
        Self {
            w,
            fl: vec![0; n],
            hd: vec![0; n],
            v: vec![0; n],
            t: vec![0; n],
            cap: vec![OPEN; n],
            kk: vec![0; n],
            out: vec![0; n],
            net: vec![0; n],
            c: vec![0; 2 * n],
            r: vec![0; 2 * n],
            f: vec![0; 2 * n],
            nc: vec![0; 2 * n],
            ff: vec![0; 2 * n],
            fr: vec![0; 2 * n],
            pal: vec![],
            liq: vec![],
            la: vec![],
            lo: vec![],
            ln: vec![],
            lr: vec![],
            lf: vec![],
            lfr: vec![],
            eps: vec![],
            rho: vec![],
            fric: vec![],
            rec: vec![],
            enet: vec![],
            emix: vec![],
            lfric: vec![],
            map: vec![],
            map_at: [(0, 0); 9],
            tq: vec![],
            sh: vec![],
            ab: (0..2 * n).map(|l| grid_link(l, w).1).collect(),
            nbk: (0..2 * n).map(|l| grid_link(l, w).2).collect(),
            done: (0..2 * n).map(|l| grid_link(l, w).0).collect(),
            give: vec![],
            rx0: vec![0; w],
            rphi: vec![0; w],
            rvup: vec![0; w],
            rup: vec![false; w],
            rkeep: vec![false; w],
            fe: vec![0; 2 * n],
            vacc: vec![0; t * t],
            lim: vec![false; t * t],
            lanes: Lanes::default(),
            before: Lanes::default(),
        }
    }

    /// Sizes the general parts for `ns` segments and `nl` links (plus the
    /// sink and the empty slot), keeping the dense parts.
    pub(super) fn size(&mut self, ns: usize, nl: usize) {
        let n = self.w * self.w;
        for a in [&mut self.hd, &mut self.v, &mut self.t, &mut self.cap, &mut self.kk] {
            a.resize(n + ns + 1, 0);
        }
        for a in [&mut self.out, &mut self.net] {
            a.resize(n + ns + 1, 0);
        }
        for a in [&mut self.r, &mut self.f, &mut self.ff, &mut self.fr] {
            a.resize(2 * n + nl + 1, 0);
        }
        for a in [&mut self.c, &mut self.nc] {
            a.resize(2 * n + nl + 1, 0);
        }
        // The empty link slot reads as no link; the sink starts empty.
        self.c[2 * n + nl] = 0;
        self.f[2 * n + nl] = 0;
        let sink = n + ns;
        (self.t[sink], self.out[sink], self.net[sink]) = (0, 0, 0);
    }

    /// A segment as the phases read it.
    #[inline(always)]
    pub(super) fn side(&self, s: u32) -> Side {
        let s = s as usize;
        Side {
            head: self.hd[s],
            amount: self.v[s],
            cap: self.cap[s],
            k: self.kk[s],
            transit: self.t[s],
        }
    }

    /// Phase B and C inputs of a link with explicit neighbours.
    #[inline(always)]
    pub(super) fn link_in(&self, ab: (u32, u32), z: (i32, i32), own: usize, nb: &[u32; 8], kf: (u64, i32)) -> LinkIn {
        // nb: BACK, FWD, DOWN, UP, A_LO, A_HI, B_LO, B_HI.
        let f = |i: usize| self.f[nb[i] as usize];
        let c = |i: usize| self.c[nb[i] as usize];
        let mut nf = [0; 6];
        nf[NF_BACK] = f(0);
        nf[NF_FWD] = f(1);
        nf[NF_A_LO] = f(4);
        nf[NF_A_HI] = f(5);
        nf[NF_B_LO] = f(6);
        nf[NF_B_HI] = f(7);
        let mut nc = [0; 4];
        nc[NC_BACK] = c(0);
        nc[NC_FWD] = c(1);
        nc[NC_DOWN] = c(2);
        nc[NC_UP] = c(3);
        LinkIn {
            zf: z.0,
            zc: z.1,
            a: self.side(ab.0),
            b: self.side(ab.1),
            c: self.c[own],
            r: self.r[own],
            flux: self.f[own],
            nf,
            nc,
            kf,
        }
    }
}

/// `len` items of `s` from `start`: the phases read the window a row at a
/// time through slices of one length, so the loop over a row indexes every
/// slice with the same bound and carries no bounds check.
#[inline(always)]
pub(super) fn run<T>(s: &[T], start: usize, len: usize) -> &[T] {
    &s[start..start + len]
}

#[inline(always)]
pub(super) fn run_mut<T>(s: &mut [T], start: usize, len: usize) -> &mut [T] {
    &mut s[start..start + len]
}

/// Copies a tile and its halo of the old state into the window's dense
/// parts. Columns outside every tile read as walls.
pub(super) fn gather(tiles: &[Tile], tile: &Tile, t: usize, win: &mut Window) {
    let w = win.w;
    let h = HALO as isize;
    let ti = t as isize;
    for wy in 0..w {
        let gy = wy as isize - h;
        let (dy, ly) = if gy < 0 {
            (0, gy + ti)
        } else if gy >= ti {
            (2, gy - ti)
        } else {
            (1, gy)
        };
        let ly = ly as usize;
        // The halo runs have the constant length HALO, so their copies are
        // a few moves rather than calls.
        gather_run(tiles, tile.nb[3 * dy], win, wy * w, ly * t + t - HALO, HALO);
        gather_run(tiles, tile.nb[1 + 3 * dy], win, wy * w + HALO, ly * t, t);
        gather_run(tiles, tile.nb[2 + 3 * dy], win, wy * w + HALO + t, ly * t, HALO);
    }
}

/// One run of `len` window columns from `d`, from tile `nb` at `s`.
#[inline(always)]
pub(super) fn gather_run(tiles: &[Tile], nb: u32, win: &mut Window, d: usize, s: usize, len: usize) {
    let n = win.w * win.w;
    let (x, y) = (d..d + len, n + d..n + d + len);
    if nb == NONE {
        win.fl[x.clone()].fill(WALL);
        win.v[x.clone()].fill(0);
        win.c[x.clone()].fill(0);
        win.c[y.clone()].fill(0);
        for a in [&mut win.r, &mut win.f] {
            a[x.clone()].fill(0);
            a[y.clone()].fill(0);
        }
    } else {
        let src = &tiles[nb as usize];
        let st = &src.state;
        win.fl[x.clone()].copy_from_slice(&src.floor[s..s + len]);
        win.v[x.clone()].copy_from_slice(&st.v[s..s + len]);
        win.c[x.clone()].copy_from_slice(&st.cx[s..s + len]);
        win.r[x.clone()].copy_from_slice(&st.rx[s..s + len]);
        win.f[x].copy_from_slice(&st.fx[s..s + len]);
        win.c[y.clone()].copy_from_slice(&st.cy[s..s + len]);
        win.r[y.clone()].copy_from_slice(&st.ry[s..s + len]);
        win.f[y].copy_from_slice(&st.fy[s..s + len]);
    }
}

/// Phase A's inputs common to both modes: the window's dense arrays, its
/// general segments (amount, head, shape) and links (old state), and the
/// proxies.
pub(super) fn load(tiles: &[Tile], tile: &Tile, t: usize, win: &mut Window) {
    let g = &tile.win;
    let n = win.w * win.w;
    win.size(g.seg.len(), g.link_src.len());
    gather(tiles, tile, t, win);
    for (i, (&(st, si), sh)) in g.seg_src.iter().zip(&g.seg).enumerate() {
        let v = tiles[st as usize].state.gv[si as usize];
        let s = n + i;
        win.v[s] = v;
        win.hd[s] = kernel::head(sh.floor, sh.ceil, sh.cap, sh.k, v);
        win.cap[s] = sh.cap;
        win.kk[s] = sh.k;
        win.t[s] = 0;
        win.out[s] = 0;
        win.net[s] = 0;
    }
    for (i, &(st, si)) in g.link_src.iter().enumerate() {
        let s = &tiles[st as usize].state;
        let (si, l) = (si as usize, 2 * n + i);
        (win.c[l], win.r[l], win.f[l]) = (s.gc[si], s.gr[si], s.gf[si]);
    }
    // Proxies: a wall slot's old velocity and flux are read only as a
    // neighbour's (its own link is dry, and no phase reads its remainder).
    for &(slot, l) in &g.proxies {
        (win.c[slot as usize], win.f[slot as usize]) = (win.c[l as usize], win.f[l as usize]);
    }
}

/// A tile's segment and link counts in its own indexing ([`Comp`]).
pub(super) fn counts(tile: &Tile, t: usize) -> (usize, usize) {
    (t * t + tile.gseg.len(), 2 * t * t + tile.glink.len())
}

/// The link slots a dense link at window column `q` on `axis` reads in
/// phase B by position, in neighbour order (`BACK, FWD, DOWN, UP, A_LO,
/// A_HI, B_LO, B_HI`, as in [`dense_links`]).
pub(super) fn slots_read(q: usize, axis: u8, w: usize) -> [u32; 8] {
    let n = w * w;
    let (along, cross, own, other) = if axis == 0 { (1, w, 0, n) } else { (w, 1, n, 0) };
    let b = q + along;
    [
        own + q - along,
        own + b,
        own + q - cross,
        own + q + cross,
        other + q - cross,
        other + q,
        other + b - cross,
        other + b,
    ]
    .map(|x| x as u32)
}
