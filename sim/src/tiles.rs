//! Tiles of columns and the fused tile step (KERNEL.md section 8).
//!
//! One `TileSet` is one level's columns over a plane chart, stored in square
//! tiles of `T x T` columns. A tile is the unit that is allocated, stepped,
//! put to sleep and handed to a thread.
//!
//! - A column with one open segment is *dense*: its floor and amount, and
//!   the state of the links on its `+x` and `+y` faces, sit in the tile's
//!   arrays at the column's position. A dense link is found by position.
//! - Every other column (a cave under an overhang, a closed chamber,
//!   stacked segments) is *general*: its segments, and every link on a face
//!   that touches it, are in the tile's lists, joined through index tables.
//!   A general column reads as a wall in the dense arrays.
//!
//! A step reads only the previous state. Each tile gathers its columns and
//! a halo of [`HALO`] columns from its neighbours into a window, runs every
//! phase over the window, and writes its own columns' new state into a
//! spare buffer. Tiles never write what another tile reads, so any tile
//! order and any thread count give the same bits.

use std::collections::{HashMap, HashSet};

use crate::kernel::{
    self, LinkIn, NC_BACK, NC_DOWN, NC_FWD, NC_UP, NF_A_HI, NF_A_LO, NF_B_HI, NF_B_LO, NF_BACK, NF_FWD, Side,
};
use crate::units::{C_SHIFT, HEIGHT_LIMIT, LevelConsts, OPEN};

/// Columns on a tile's side (KERNEL.md section 8, "Tile size").
pub const TILE: usize = 32;
/// The step's dependency radius in columns (KERNEL.md section 8, "Halo"):
/// a tile's new state reads the old state at most this far outside it.
pub const HALO: usize = 3;

/// One segment of a column as authored: heights in delta, amount in units.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SegmentSpec {
    pub floor: i32,
    /// `None`: open to the sky.
    pub ceiling: Option<i32>,
    pub amount: i64,
    /// A reservoir: its amount is restored after every step and the
    /// difference booked in the ledger (a fixed-level boundary).
    pub fixed: bool,
}

impl SegmentSpec {
    pub fn open(floor: i32, amount: i64) -> Self {
        Self {
            floor,
            ceiling: None,
            amount,
            fixed: false,
        }
    }
}

/// A grid of columns, row-major (`j * nx + i`), each a list of segments
/// ordered bottom to top, not overlapping. A column with no segment is a
/// wall.
#[derive(Clone, Debug)]
pub struct GridSpec {
    pub nx: usize,
    pub ny: usize,
    pub columns: Vec<Vec<SegmentSpec>>,
}

/// Exact amount ledger: the total changes only by what boundaries book.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ledger {
    /// Total at construction.
    pub initial: i128,
    /// Net amount reservoirs added (negative: removed).
    pub boundary: i128,
}

/// What one step did on one tile, for the next step (sleep and wake) to
/// read. Computed while the tile writes its links.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TileSummary {
    /// A link the tile owns moved a nonzero flux.
    pub moved: bool,
    /// The largest `|c|` (Q60) on a link the tile owns.
    pub max_speed: u64,
    /// `sum 2 h_bar (c^2 >> 60)` over the tile's links, saturating: twice
    /// the kinetic energy in `G` times amount units (the rest rule compares
    /// one link's `h_bar c^2` with `G band`).
    pub kinetic: u128,
}

/// How a step visits its tiles. Every schedule gives the same bits.
#[derive(Clone, Copy, Debug)]
pub enum Schedule<'a> {
    Sequential,
    /// Tiles in this order (a permutation of the tile indices).
    Order(&'a [u32]),
    /// Tiles split into this many contiguous runs, one thread each.
    Threads(usize),
}

/// A link of the set, for readers and tests.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkId {
    /// The dense link on the `+x` (axis 0) or `+y` (axis 1) face of a
    /// tile's column.
    Dense { tile: u32, q: u32, axis: u8 },
    /// A general link of a tile.
    General { tile: u32, index: u32 },
}

/// A link's endpoints and state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LinkView {
    pub id: LinkId,
    /// Column `(i, j)` and segment index of each side; `a` is on the minus
    /// side.
    pub a: (usize, usize, usize),
    pub b: (usize, usize, usize),
    pub axis: u8,
    pub c: i64,
    pub r: i64,
    pub flux: i64,
}

const NONE: u32 = u32::MAX;
/// Tag of a general segment in a segment reference (else a dense slot).
const GEN: u32 = 1 << 31;
/// A segment reference a scatter skips (outside the region it feeds).
const SINK: u32 = u32::MAX;
/// Link references in a window: a tag in the top two bits.
const LX: u32 = 0;
const LY: u32 = 1;
const LG: u32 = 2;
const LNONE: u32 = u32::MAX;

#[inline(always)]
fn lref(tag: u32, i: usize) -> u32 {
    tag << 30 | i as u32
}

/// A general segment's shape (level units).
#[derive(Clone, Copy, Debug)]
struct Shape {
    floor: i64,
    ceil: i64,
    cap: i64,
    k: i64,
}

#[derive(Clone, Copy, Debug)]
struct GSeg {
    shape: Shape,
}

#[derive(Clone, Copy, Debug)]
struct GLink {
    /// The tile-local column of `a`.
    col: u32,
    axis: u8,
    /// Segment indices within the two columns.
    ka: u16,
    kb: u16,
}

/// A tile's mutable state (one of its two buffers).
#[derive(Clone, Debug, Default)]
struct TileState {
    /// Dense amounts (0 where the column is not dense).
    v: Vec<i64>,
    /// Dense links on each column's `+x` and `+y` faces: velocity (Q60),
    /// remainder (Q60), last flux.
    cx: Vec<i64>,
    rx: Vec<i64>,
    fx: Vec<i64>,
    cy: Vec<i64>,
    ry: Vec<i64>,
    fy: Vec<i64>,
    /// General segments' amounts and general links' state.
    gv: Vec<i64>,
    gc: Vec<i64>,
    gr: Vec<i64>,
    gf: Vec<i64>,
}

/// The general part of a tile's window: general segments and links within
/// the halo, the dense links whose neighbours are general, and which items
/// each phase visits. Static until the structure changes.
#[derive(Clone, Debug, Default)]
struct WinGraph {
    /// Window general segment `i`: (tile, index) of its state, its shape.
    seg_src: Vec<(u32, u32)>,
    seg: Vec<Shape>,
    /// Window general link `i`: (tile, index) of its state, endpoints
    /// (segment references), opening.
    link_src: Vec<(u32, u32)>,
    link_ab: Vec<(u32, u32)>,
    link_z: Vec<(i64, i64)>,
    /// Phase A: every window general link, with its endpoints restricted to
    /// the transit region.
    transit: Vec<(u32, u32, u32)>,
    /// Phases B and C: general links touching the outflow region, with
    /// their neighbours (`BACK, FWD, DOWN, UP, A_LO, A_HI, B_LO, B_HI`) and
    /// their endpoints restricted to the outflow region.
    raw: Vec<(u32, [u32; 8], (u32, u32))>,
    /// Wall slots (dense link references with no dense link) that phase B
    /// reads as a general link: (slot, window general link).
    proxies: Vec<(u32, u32)>,
    /// Dense links (link references) that read a slot holding something
    /// other than their neighbour, with their neighbours.
    patches: Vec<(u32, [u32; 8])>,
    /// Phases D2 and E: general links touching the tile, with endpoints
    /// restricted to the tile.
    lim: Vec<(u32, (u32, u32))>,
    /// General links and segments the tile owns: (window index, tile index).
    own_links: Vec<(u32, u32)>,
    own_segs: Vec<(u32, u32)>,
}

/// One tile of `T x T` columns.
#[derive(Clone, Debug)]
pub struct Tile {
    /// Tile coordinates: columns `[tx T, (tx + 1) T) x [ty T, (ty + 1) T)`.
    pub tx: i64,
    pub ty: i64,
    /// Neighbour tiles at offsets `(dx, dy)` in `-1..=1`, index
    /// `(dx + 1) + 3 (dy + 1)` (4 is the tile itself); `NONE` if absent.
    nb: [u32; 9],
    /// Dense floors in level units; `HEIGHT_LIMIT` where the column is not
    /// dense (a wall to the dense links).
    floor: Vec<i64>,
    /// General segments of column `q`: `gseg[gcol[q]..gcol[q + 1]]`.
    gcol: Vec<u32>,
    gseg: Vec<GSeg>,
    /// General links whose `a` is column `q`: `glink[lcol[q]..lcol[q + 1]]`.
    lcol: Vec<u32>,
    glink: Vec<GLink>,
    /// Reservoirs: (segment reference, prescribed amount).
    fixed: Vec<(u32, i64)>,
    win: WinGraph,
    state: TileState,
    spare: TileState,
    pub summary: TileSummary,
}

/// One level's tiles.
#[derive(Clone, Debug)]
pub struct TileSet {
    pub consts: LevelConsts,
    pub nx: usize,
    pub ny: usize,
    /// Columns on a tile's side.
    pub tile: usize,
    ntx: usize,
    pub tiles: Vec<Tile>,
    pub ledger: Ledger,
    pub steps: u64,
    /// Segment-steps on which the outflow limiter scaled a segment's fluxes.
    pub limited_segments: u64,
    scratch: Vec<Window>,
}

/// A thread's working window: a tile and its halo, `W = T + 2 HALO` on a
/// side, row-major.
#[derive(Clone, Debug)]
struct Window {
    w: usize,
    fl: Vec<i64>,
    v: Vec<i64>,
    /// Phase A: amounts in transit, Q20.
    t: Vec<i64>,
    /// Phase D1: outflow.
    out: Vec<i128>,
    cx: Vec<i64>,
    rx: Vec<i64>,
    fx: Vec<i64>,
    cy: Vec<i64>,
    ry: Vec<i64>,
    fy: Vec<i64>,
    /// Phase B: new velocities.
    ncx: Vec<i64>,
    ncy: Vec<i64>,
    /// Phase C: raw flux and remainder; phase D2 limits them in place.
    ffx: Vec<i64>,
    frx: Vec<i64>,
    ffy: Vec<i64>,
    fry: Vec<i64>,
    gv: Vec<i64>,
    gp: Vec<i64>,
    gt: Vec<i64>,
    gout: Vec<i128>,
    gnet: Vec<i64>,
    gc: Vec<i64>,
    gr: Vec<i64>,
    gf: Vec<i64>,
    gnc: Vec<i64>,
    gff: Vec<i64>,
    gfr: Vec<i64>,
}

impl Window {
    fn new(t: usize) -> Self {
        let w = t + 2 * HALO;
        let n = w * w;
        Self {
            w,
            fl: vec![0; n],
            v: vec![0; n],
            t: vec![0; n],
            out: vec![0; n],
            cx: vec![0; n],
            rx: vec![0; n],
            fx: vec![0; n],
            cy: vec![0; n],
            ry: vec![0; n],
            fy: vec![0; n],
            ncx: vec![0; n],
            ncy: vec![0; n],
            ffx: vec![0; n],
            frx: vec![0; n],
            ffy: vec![0; n],
            fry: vec![0; n],
            gv: vec![],
            gp: vec![],
            gt: vec![],
            gout: vec![],
            gnet: vec![],
            gc: vec![],
            gr: vec![],
            gf: vec![],
            gnc: vec![],
            gff: vec![],
            gfr: vec![],
        }
    }

    /// A segment as the phases read it.
    #[inline(always)]
    fn side(&self, g: &WinGraph, s: u32) -> Side {
        if s & GEN == 0 {
            let q = s as usize;
            Side::open(self.fl[q], self.v[q], self.t[q])
        } else {
            let i = (s & !GEN) as usize;
            let sh = &g.seg[i];
            Side {
                head: self.gp[i],
                amount: self.gv[i],
                cap: sh.cap,
                k: sh.k,
                transit: self.gt[i],
            }
        }
    }

    /// A link's old (velocity, flux); zero for no link.
    #[inline(always)]
    fn old(&self, l: u32) -> (i64, i64) {
        if l == LNONE {
            return (0, 0);
        }
        let i = (l & ((1 << 30) - 1)) as usize;
        match l >> 30 {
            LX => (self.cx[i], self.fx[i]),
            LY => (self.cy[i], self.fy[i]),
            _ => (self.gc[i], self.gf[i]),
        }
    }

    /// Phase B and C inputs of a link with explicit neighbours.
    #[inline(always)]
    fn link_in(&self, g: &WinGraph, ab: (u32, u32), z: (i64, i64), own: (i64, i64, i64), nb: &[u32; 8]) -> LinkIn {
        let o = nb.map(|l| self.old(l));
        // nb: BACK, FWD, DOWN, UP, A_LO, A_HI, B_LO, B_HI.
        let mut nf = [0; 6];
        nf[NF_BACK] = o[0].1;
        nf[NF_FWD] = o[1].1;
        nf[NF_A_LO] = o[4].1;
        nf[NF_A_HI] = o[5].1;
        nf[NF_B_LO] = o[6].1;
        nf[NF_B_HI] = o[7].1;
        let mut nc = [0; 4];
        nc[NC_BACK] = o[0].0;
        nc[NC_FWD] = o[1].0;
        nc[NC_DOWN] = o[2].0;
        nc[NC_UP] = o[3].0;
        LinkIn {
            zf: z.0,
            zc: z.1,
            a: self.side(g, ab.0),
            b: self.side(g, ab.1),
            c: own.0,
            r: own.1,
            flux: own.2,
            nf,
            nc,
        }
    }
}

#[inline(always)]
fn add_seg<T: std::ops::AddAssign>(dense: &mut [T], general: &mut [T], s: u32, x: T) {
    if s == SINK {
    } else if s & GEN != 0 {
        general[(s & !GEN) as usize] += x;
    } else {
        dense[s as usize] += x;
    }
}

/// The dense links of one axis over `[x0, x1) x [y0, y1)` of the window:
/// phases B and C, inputs found by position (KERNEL.md section 8). `Y`
/// selects the axis; `along` and `cross` are the strides along and across
/// it.
#[inline(always)]
fn dense_links<const Y: bool>(win: &mut Window, k: &LevelConsts, (x0, x1): (usize, usize), (y0, y1): (usize, usize)) {
    let w = win.w;
    let (along, cross) = if Y { (w, 1) } else { (1, w) };
    let Window {
        fl,
        v,
        t,
        cx,
        rx,
        fx,
        cy,
        ry,
        fy,
        ncx,
        ncy,
        ffx,
        frx,
        ffy,
        fry,
        ..
    } = win;
    let (c_al, r_al, f_al, f_cr) = if Y {
        (&*cy, &*ry, &*fy, &*fx)
    } else {
        (&*cx, &*rx, &*fx, &*fy)
    };
    let (nc, ff, fr) = if Y { (ncy, ffy, fry) } else { (ncx, ffx, frx) };
    for y in y0..y1 {
        for q in y * w + x0..y * w + x1 {
            let b = q + along;
            let zf = fl[q].max(fl[b]);
            let sa = Side::open(fl[q], v[q], t[q]);
            let sb = Side::open(fl[b], v[b], t[b]);
            let mut nf = [0; 6];
            nf[NF_BACK] = f_al[q - along];
            nf[NF_FWD] = f_al[b];
            nf[NF_A_LO] = f_cr[q - cross];
            nf[NF_B_LO] = f_cr[b - cross];
            nf[NF_A_HI] = f_cr[q];
            nf[NF_B_HI] = f_cr[b];
            let mut ncv = [0; 4];
            ncv[NC_BACK] = c_al[q - along];
            ncv[NC_FWD] = c_al[b];
            ncv[NC_DOWN] = c_al[q - cross];
            ncv[NC_UP] = c_al[q + cross];
            let inp = LinkIn {
                zf,
                zc: OPEN,
                a: sa,
                b: sb,
                c: c_al[q],
                r: r_al[q],
                flux: f_al[q],
                nf,
                nc: ncv,
            };
            let (c, r) = kernel::momentum(&inp, k);
            let (f, r) = kernel::flux(zf, OPEN, &sa, &sb, c, r);
            nc[q] = c;
            ff[q] = f;
            fr[q] = r;
        }
    }
}

/// `2 h_bar` of a link (the reconstructed depths in its opening).
#[inline(always)]
fn h2(zf: i64, zc: i64, pa: i64, pb: i64) -> i64 {
    (pa.max(zf).min(zc) - zf) + (pb.max(zf).min(zc) - zf)
}

/// Adds one owned link's new state to a tile's summary.
#[inline(always)]
fn summarise(s: &mut TileSummary, c: i64, f: i64, h2: i64) {
    s.moved |= f != 0;
    let m = c.unsigned_abs();
    s.max_speed = s.max_speed.max(m);
    if m != 0 {
        let sq = (u128::from(m) * u128::from(m)) >> C_SHIFT;
        s.kinetic = s.kinetic.saturating_add(sq.saturating_mul(h2.max(0) as u128));
    }
}

/// What one tile's step booked.
#[derive(Clone, Copy, Debug, Default)]
struct TileResult {
    limited: u64,
    boundary: i128,
}

/// Copies a tile and its halo of the old state into the window. Columns
/// outside every tile read as walls.
fn gather(tiles: &[Tile], tile: &Tile, t: usize, win: &mut Window) {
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
        for (dx, wx0, lx0, n) in [
            (0usize, 0usize, t - HALO, HALO),
            (1, HALO, 0, t),
            (2, HALO + t, 0, HALO),
        ] {
            let nb = tile.nb[dx + 3 * dy];
            let d = wy * w + wx0;
            if nb == NONE {
                win.fl[d..d + n].fill(HEIGHT_LIMIT);
                for a in [
                    &mut win.v,
                    &mut win.cx,
                    &mut win.rx,
                    &mut win.fx,
                    &mut win.cy,
                    &mut win.ry,
                    &mut win.fy,
                ] {
                    a[d..d + n].fill(0);
                }
            } else {
                let src = &tiles[nb as usize];
                let s = ly as usize * t + lx0;
                let st = &src.state;
                win.fl[d..d + n].copy_from_slice(&src.floor[s..s + n]);
                win.v[d..d + n].copy_from_slice(&st.v[s..s + n]);
                win.cx[d..d + n].copy_from_slice(&st.cx[s..s + n]);
                win.rx[d..d + n].copy_from_slice(&st.rx[s..s + n]);
                win.fx[d..d + n].copy_from_slice(&st.fx[s..s + n]);
                win.cy[d..d + n].copy_from_slice(&st.cy[s..s + n]);
                win.ry[d..d + n].copy_from_slice(&st.ry[s..s + n]);
                win.fy[d..d + n].copy_from_slice(&st.fy[s..s + n]);
            }
        }
    }
}

/// One tile's step: a pure function of the old state of the tile and its
/// halo, written into `out` (the tile's spare buffer). KERNEL.md section 8
/// gives the region each phase covers.
fn step_tile(
    tiles: &[Tile],
    ti: usize,
    t: usize,
    k: &LevelConsts,
    win: &mut Window,
    out: &mut TileState,
    summary: &mut TileSummary,
) -> TileResult {
    let tile = &tiles[ti];
    let g = &tile.win;
    let w = win.w;
    let h = HALO;
    gather(tiles, tile, t, win);
    let (ns, nl) = (g.seg.len(), g.link_src.len());
    for a in [&mut win.gv, &mut win.gp, &mut win.gnet, &mut win.gt] {
        a.clear();
        a.resize(ns, 0);
    }
    win.gout.clear();
    win.gout.resize(ns, 0);
    for a in [
        &mut win.gc,
        &mut win.gr,
        &mut win.gf,
        &mut win.gnc,
        &mut win.gff,
        &mut win.gfr,
    ] {
        a.clear();
        a.resize(nl, 0);
    }
    for (i, &(st, si)) in g.seg_src.iter().enumerate() {
        let v = tiles[st as usize].state.gv[si as usize];
        let sh = &g.seg[i];
        win.gv[i] = v;
        win.gp[i] = kernel::head(sh.floor, sh.ceil, sh.cap, sh.k, v);
    }
    for (i, &(st, si)) in g.link_src.iter().enumerate() {
        let s = &tiles[st as usize].state;
        let si = si as usize;
        (win.gc[i], win.gr[i], win.gf[i]) = (s.gc[si], s.gr[si], s.gf[si]);
    }
    // Proxies: a wall slot's old velocity and flux are read only as a
    // neighbour's (its own link is dry, and no phase reads its remainder).
    for &(slot, l) in &g.proxies {
        let q = (slot & ((1 << 30) - 1)) as usize;
        let (c, f) = (win.gc[l as usize], win.gf[l as usize]);
        if slot >> 30 == LY {
            (win.cy[q], win.fy[q]) = (c, f);
        } else {
            (win.cx[q], win.fx[q]) = (c, f);
        }
    }

    // A: amounts in transit, over the columns within 2 of the tile.
    for y in h - 2..h + t + 2 {
        for q in y * w + h - 2..y * w + h + t + 2 {
            win.t[q] = kernel::transit_part(win.rx[q - 1]) - kernel::transit_part(win.rx[q])
                + kernel::transit_part(win.ry[q - w])
                - kernel::transit_part(win.ry[q]);
        }
    }
    for &(l, a, b) in &g.transit {
        let r = kernel::transit_part(win.gr[l as usize]);
        add_seg(&mut win.t, &mut win.gt, a, -r);
        add_seg(&mut win.t, &mut win.gt, b, r);
    }

    // B and C: momentum and raw flux of every link touching a column within
    // 1 of the tile.
    dense_links::<false>(win, k, (h - 2, h + t + 1), (h - 1, h + t + 1));
    dense_links::<true>(win, k, (h - 1, h + t + 1), (h - 2, h + t + 1));
    for (l, nb) in &g.patches {
        let q = (l & ((1 << 30) - 1)) as usize;
        let (b, own) = if l >> 30 == LY {
            (q + w, (win.cy[q], win.ry[q], win.fy[q]))
        } else {
            (q + 1, (win.cx[q], win.rx[q], win.fx[q]))
        };
        let zf = win.fl[q].max(win.fl[b]);
        let inp = win.link_in(g, (q as u32, b as u32), (zf, OPEN), own, nb);
        let (c, r) = kernel::momentum(&inp, k);
        let (f, r) = kernel::flux(zf, OPEN, &inp.a, &inp.b, c, r);
        if l >> 30 == LY {
            (win.ncy[q], win.ffy[q], win.fry[q]) = (c, f, r);
        } else {
            (win.ncx[q], win.ffx[q], win.frx[q]) = (c, f, r);
        }
    }
    for (l, nb, _) in &g.raw {
        let l = *l as usize;
        let (z, ab) = (g.link_z[l], g.link_ab[l]);
        let inp = win.link_in(g, ab, z, (win.gc[l], win.gr[l], win.gf[l]), nb);
        let (c, r) = kernel::momentum(&inp, k);
        let (f, r) = kernel::flux(z.0, z.1, &inp.a, &inp.b, c, r);
        (win.gnc[l], win.gff[l], win.gfr[l]) = (c, f, r);
    }

    // D1: outflow of every segment within 1 of the tile.
    for y in h - 1..h + t + 1 {
        for q in y * w + h - 1..y * w + h + t + 1 {
            let o = kernel::outflow(win.ffx[q]).0
                + kernel::outflow(win.ffx[q - 1]).1
                + kernel::outflow(win.ffy[q]).0
                + kernel::outflow(win.ffy[q - w]).1;
            win.out[q] = o;
        }
    }
    for (l, _, (a, b)) in &g.raw {
        let (oa, ob) = kernel::outflow(win.gff[*l as usize]);
        add_seg(&mut win.out, &mut win.gout, *a, oa);
        add_seg(&mut win.out, &mut win.gout, *b, ob);
    }

    // D2: limited flux of every link touching the tile, in place.
    for y in h..h + t {
        for q in y * w + h - 1..y * w + h + t {
            let lim = kernel::limit(
                (win.ffx[q], win.frx[q]),
                (win.out[q], win.v[q]),
                (win.out[q + 1], win.v[q + 1]),
            );
            (win.ffx[q], win.frx[q]) = lim;
        }
    }
    for y in h - 1..h + t {
        for q in y * w + h..y * w + h + t {
            let lim = kernel::limit(
                (win.ffy[q], win.fry[q]),
                (win.out[q], win.v[q]),
                (win.out[q + w], win.v[q + w]),
            );
            (win.ffy[q], win.fry[q]) = lim;
        }
    }
    let gseg_out = |win: &Window, s: u32| -> (i128, i64) {
        if s & GEN != 0 {
            let i = (s & !GEN) as usize;
            (win.gout[i], win.gv[i])
        } else {
            (win.out[s as usize], win.v[s as usize])
        }
    };
    for (l, _) in &g.lim {
        let l = *l as usize;
        let (a, b) = g.link_ab[l];
        let lim = kernel::limit((win.gff[l], win.gfr[l]), gseg_out(win, a), gseg_out(win, b));
        (win.gff[l], win.gfr[l]) = lim;
    }

    // E: apply, and write the tile's new state.
    let mut res = TileResult::default();
    *summary = TileSummary::default();
    for ly in 0..t {
        let y = ly + h;
        for lx in 0..t {
            let q = y * w + lx + h;
            let i = ly * t + lx;
            out.v[i] = win.v[q] - win.ffx[q] + win.ffx[q - 1] - win.ffy[q] + win.ffy[q - w];
            if win.out[q] > i128::from(win.v[q]) {
                res.limited += 1;
            }
            (out.cx[i], out.fx[i], out.rx[i]) = (win.ncx[q], win.ffx[q], win.frx[q]);
            (out.cy[i], out.fy[i], out.ry[i]) = (win.ncy[q], win.ffy[q], win.fry[q]);
            if win.ncx[q] != 0 || win.ncy[q] != 0 || win.ffx[q] != 0 || win.ffy[q] != 0 {
                let pa = win.fl[q] + win.v[q];
                for (b, c, f) in [(q + 1, win.ncx[q], win.ffx[q]), (q + w, win.ncy[q], win.ffy[q])] {
                    let zf = win.fl[q].max(win.fl[b]);
                    summarise(summary, c, f, h2(zf, OPEN, pa, win.fl[b] + win.v[b]));
                }
            }
        }
    }
    for (l, (a, b)) in &g.lim {
        let f = win.gff[*l as usize];
        for (s, d) in [(*a, -f), (*b, f)] {
            if s == SINK {
            } else if s & GEN != 0 {
                win.gnet[(s & !GEN) as usize] += d;
            } else {
                let q = s as usize;
                out.v[(q / w - h) * t + q % w - h] += d;
            }
        }
    }
    for &(wi, li) in &g.own_segs {
        let (wi, li) = (wi as usize, li as usize);
        out.gv[li] = win.gv[wi] + win.gnet[wi];
        if win.gout[wi] > i128::from(win.gv[wi]) {
            res.limited += 1;
        }
    }
    for &(wi, li) in &g.own_links {
        let (wi, li) = (wi as usize, li as usize);
        (out.gc[li], out.gf[li], out.gr[li]) = (win.gnc[wi], win.gff[wi], win.gfr[wi]);
        let (a, b) = g.link_ab[wi];
        let z = g.link_z[wi];
        let (pa, pb) = (win.side(g, a).head, win.side(g, b).head);
        summarise(summary, win.gnc[wi], win.gff[wi], h2(z.0, z.1, pa, pb));
    }

    // Reservoirs: restore and book.
    for &(s, v) in &tile.fixed {
        let cur = if s & GEN != 0 {
            &mut out.gv[(s & !GEN) as usize]
        } else {
            &mut out.v[s as usize]
        };
        res.boundary += i128::from(v) - i128::from(*cur);
        *cur = v;
    }
    res
}

/// A segment while building: level units.
#[derive(Clone, Copy, Debug)]
struct SegB {
    shape: Shape,
    amount: i64,
    fixed: bool,
}

/// A link while building.
#[derive(Clone, Copy, Debug)]
struct LinkB {
    a: u32,
    b: u32,
    /// Column of `a` (row-major).
    col: usize,
    axis: u8,
    ka: u16,
    kb: u16,
    zf: i64,
    zc: i64,
    dense: bool,
}

impl TileSet {
    /// The columns of `spec` in tiles of [`TILE`].
    pub fn new(spec: &GridSpec, consts: LevelConsts) -> Self {
        Self::with_tile(spec, consts, TILE)
    }

    /// The columns of `spec` in tiles of `t` columns a side. The state after
    /// any number of steps does not depend on `t` (gate 5).
    pub fn with_tile(spec: &GridSpec, consts: LevelConsts, t: usize) -> Self {
        assert!(t >= HALO, "a tile must be at least the halo ({HALO}) wide");
        assert_eq!(spec.columns.len(), spec.nx * spec.ny);
        let (nx, ny) = (spec.nx, spec.ny);
        let (ntx, nty) = (nx.div_ceil(t), ny.div_ceil(t));

        // Segments in level units.
        let mut segs: Vec<SegB> = vec![];
        let mut col_start = vec![0u32];
        for (c, col) in spec.columns.iter().enumerate() {
            let mut top = i64::MIN;
            for s in col {
                let f = consts.height(s.floor);
                let ce = s.ceiling.map_or(OPEN, |z| consts.height(z));
                assert!(f >= top && ce > f, "column {c}: segments must be ordered and non-empty");
                assert!(s.amount >= 0);
                top = ce;
                let cap = if ce == OPEN { OPEN } else { ce - f };
                segs.push(SegB {
                    shape: Shape {
                        floor: f,
                        ceil: ce,
                        cap,
                        k: if ce == OPEN { 0 } else { consts.slot_k(cap) },
                    },
                    amount: s.amount,
                    fixed: s.fixed,
                });
            }
            col_start.push(segs.len() as u32);
        }
        let n_cols = nx * ny;
        let dense: Vec<bool> = (0..n_cols)
            .map(|c| col_start[c + 1] - col_start[c] == 1 && segs[col_start[c] as usize].shape.ceil == OPEN)
            .collect();
        let seg_col: Vec<usize> = (0..n_cols)
            .flat_map(|c| std::iter::repeat_n(c, (col_start[c + 1] - col_start[c]) as usize))
            .collect();

        // Links wherever two adjacent columns' segments overlap, in the
        // canonical order: column `a` row-major, axis, then segment pairs.
        let mut links: Vec<LinkB> = vec![];
        let mut faces: Vec<[Vec<u32>; 4]> = vec![Default::default(); segs.len()];
        for j in 0..ny {
            for i in 0..nx {
                for (axis, (ii, jj)) in [(0u8, (i + 1, j)), (1u8, (i, j + 1))] {
                    if ii >= nx || jj >= ny {
                        continue;
                    }
                    let (ca, cb) = (j * nx + i, jj * nx + ii);
                    for sa in col_start[ca]..col_start[ca + 1] {
                        for sb in col_start[cb]..col_start[cb + 1] {
                            let (pa, pb) = (segs[sa as usize].shape, segs[sb as usize].shape);
                            let (lo, hi) = (pa.floor.max(pb.floor), pa.ceil.min(pb.ceil));
                            if hi > lo {
                                let id = links.len() as u32;
                                links.push(LinkB {
                                    a: sa,
                                    b: sb,
                                    col: ca,
                                    axis,
                                    ka: (sa - col_start[ca]) as u16,
                                    kb: (sb - col_start[cb]) as u16,
                                    zf: lo,
                                    zc: hi,
                                    dense: dense[ca] && dense[cb],
                                });
                                faces[sa as usize][2 * axis as usize + 1].push(id);
                                faces[sb as usize][2 * axis as usize].push(id);
                            }
                        }
                    }
                }
            }
        }
        let nb = neighbours(&links, &faces, &col_start, nx, ny);

        // Tiles.
        let blank = |n: usize| vec![0i64; n];
        let mut tiles: Vec<Tile> = (0..ntx * nty)
            .map(|ti| {
                let (tx, ty) = ((ti % ntx) as i64, (ti / ntx) as i64);
                let mut nbs = [NONE; 9];
                for dy in -1..=1i64 {
                    for dx in -1..=1i64 {
                        let (x, y) = (tx + dx, ty + dy);
                        if x >= 0 && y >= 0 && (x as usize) < ntx && (y as usize) < nty {
                            nbs[(dx + 1 + 3 * (dy + 1)) as usize] = (y as usize * ntx + x as usize) as u32;
                        }
                    }
                }
                let st = TileState {
                    v: blank(t * t),
                    cx: blank(t * t),
                    rx: blank(t * t),
                    fx: blank(t * t),
                    cy: blank(t * t),
                    ry: blank(t * t),
                    fy: blank(t * t),
                    ..Default::default()
                };
                Tile {
                    tx,
                    ty,
                    nb: nbs,
                    floor: vec![HEIGHT_LIMIT; t * t],
                    gcol: vec![0; t * t + 1],
                    gseg: vec![],
                    lcol: vec![0; t * t + 1],
                    glink: vec![],
                    fixed: vec![],
                    win: WinGraph::default(),
                    spare: st.clone(),
                    state: st,
                    summary: TileSummary::default(),
                }
            })
            .collect();
        let locate = |c: usize| -> (usize, usize) {
            let (i, j) = (c % nx, c / nx);
            ((j / t) * ntx + i / t, (j % t) * t + i % t)
        };
        // Segment references: the tile and the dense slot or general index.
        let mut seg_ref = vec![(0u32, 0u32); segs.len()];
        for c in 0..n_cols {
            let (ti, q) = locate(c);
            let tile = &mut tiles[ti];
            for s in col_start[c]..col_start[c + 1] {
                let sb = segs[s as usize];
                let r = if dense[c] {
                    tile.floor[q] = sb.shape.floor;
                    tile.state.v[q] = sb.amount;
                    q as u32
                } else {
                    let gi = tile.gseg.len() as u32;
                    tile.gseg.push(GSeg { shape: sb.shape });
                    tile.state.gv.push(sb.amount);
                    tile.gcol[q + 1] += 1;
                    GEN | gi
                };
                if sb.fixed {
                    tile.fixed.push((r, sb.amount));
                }
                seg_ref[s as usize] = (ti as u32, r);
            }
        }
        // Link references: dense links are found by position.
        let mut link_ref = vec![(0u32, 0u32); links.len()];
        for (id, l) in links.iter().enumerate() {
            let (ti, q) = locate(l.col);
            link_ref[id] = if l.dense {
                (ti as u32, lref(if l.axis == 0 { LX } else { LY }, q))
            } else {
                let tile = &mut tiles[ti];
                let gi = tile.glink.len();
                tile.glink.push(GLink {
                    col: q as u32,
                    axis: l.axis,
                    ka: l.ka,
                    kb: l.kb,
                });
                tile.lcol[q + 1] += 1;
                (ti as u32, lref(LG, gi))
            };
        }
        for tile in &mut tiles {
            for q in 0..t * t {
                tile.gcol[q + 1] += tile.gcol[q];
                tile.lcol[q + 1] += tile.lcol[q];
            }
            let ng = tile.glink.len();
            for a in [&mut tile.state.gc, &mut tile.state.gr, &mut tile.state.gf] {
                *a = vec![0; ng];
            }
            tile.spare.gv = tile.state.gv.clone();
            tile.spare.gc = vec![0; ng];
            tile.spare.gr = vec![0; ng];
            tile.spare.gf = vec![0; ng];
        }

        // Each tile's window graph.
        let build = Build {
            t,
            nx,
            ny,
            segs: &segs,
            col_start: &col_start,
            seg_col: &seg_col,
            dense: &dense,
            links: &links,
            faces: &faces,
            nb: &nb,
            seg_ref: &seg_ref,
            link_ref: &link_ref,
        };
        for tile in &mut tiles {
            tile.win = build.window(tile.tx, tile.ty);
        }

        let mut set = Self {
            consts,
            nx,
            ny,
            tile: t,
            ntx,
            tiles,
            ledger: Ledger::default(),
            steps: 0,
            limited_segments: 0,
            scratch: vec![],
        };
        set.ledger.initial = set.total();
        set
    }

    /// One step of every tile.
    pub fn step(&mut self) {
        self.step_with(Schedule::Sequential);
    }

    /// One step of every tile in a given schedule. The result does not
    /// depend on it.
    pub fn step_with(&mut self, schedule: Schedule) {
        let all: Vec<u32>;
        let (order, threads) = match schedule {
            Schedule::Sequential => {
                all = (0..self.tiles.len() as u32).collect();
                (&all[..], 1)
            }
            Schedule::Order(o) => {
                assert_eq!(o.len(), self.tiles.len());
                (o, 1)
            }
            Schedule::Threads(n) => {
                all = (0..self.tiles.len() as u32).collect();
                (&all[..], n.max(1))
            }
        };
        self.step_tiles(order, threads);
    }

    /// One step of the listed tiles on `threads` threads. A tile not listed
    /// keeps its state, and its neighbours read that state. The list must
    /// hold every tile whose state can change, which includes every tile
    /// with a moving link on its edge (the caller's sleep and wake, step 3);
    /// the ledger holds only then.
    pub fn step_tiles(&mut self, tiles: &[u32], threads: usize) {
        let n = tiles.len();
        let threads = threads.clamp(1, n.max(1));
        let mut outs: Vec<(u32, TileState, TileSummary)> = tiles
            .iter()
            .map(|&i| {
                (
                    i,
                    std::mem::take(&mut self.tiles[i as usize].spare),
                    TileSummary::default(),
                )
            })
            .collect();
        while self.scratch.len() < threads {
            self.scratch.push(Window::new(self.tile));
        }
        let mut results = vec![TileResult::default(); n];
        let (all, k, t) = (&self.tiles, &self.consts, self.tile);
        if threads == 1 {
            let win = &mut self.scratch[0];
            for ((ti, st, sum), res) in outs.iter_mut().zip(results.iter_mut()) {
                *res = step_tile(all, *ti as usize, t, k, win, st, sum);
            }
        } else {
            let chunk = n.div_ceil(threads);
            std::thread::scope(|s| {
                for ((o, r), win) in outs
                    .chunks_mut(chunk)
                    .zip(results.chunks_mut(chunk))
                    .zip(self.scratch.iter_mut())
                {
                    s.spawn(move || {
                        for ((ti, st, sum), res) in o.iter_mut().zip(r.iter_mut()) {
                            *res = step_tile(all, *ti as usize, t, k, win, st, sum);
                        }
                    });
                }
            });
        }
        for (ti, st, sum) in outs {
            let tile = &mut self.tiles[ti as usize];
            tile.spare = std::mem::replace(&mut tile.state, st);
            tile.summary = sum;
        }
        for r in results {
            self.limited_segments += r.limited;
            self.ledger.boundary += r.boundary;
        }
        self.steps += 1;
    }

    fn locate(&self, i: usize, j: usize) -> (usize, usize) {
        assert!(i < self.nx && j < self.ny);
        let t = self.tile;
        ((j / t) * self.ntx + i / t, (j % t) * t + i % t)
    }

    /// Segments of column `(i, j)`.
    pub fn segments(&self, i: usize, j: usize) -> usize {
        let (ti, q) = self.locate(i, j);
        let tile = &self.tiles[ti];
        if tile.floor[q] != HEIGHT_LIMIT {
            1
        } else {
            (tile.gcol[q + 1] - tile.gcol[q]) as usize
        }
    }

    /// (amount, shape) of segment `k` of column `(i, j)`.
    fn seg(&self, i: usize, j: usize, k: usize) -> (i64, Shape) {
        let (ti, q) = self.locate(i, j);
        let tile = &self.tiles[ti];
        if tile.floor[q] != HEIGHT_LIMIT {
            assert_eq!(k, 0);
            let shape = Shape {
                floor: tile.floor[q],
                ceil: OPEN,
                cap: OPEN,
                k: 0,
            };
            (tile.state.v[q], shape)
        } else {
            let g = tile.gcol[q] as usize + k;
            assert!(g < tile.gcol[q + 1] as usize, "no segment {k} in column ({i}, {j})");
            (tile.state.gv[g], tile.gseg[g].shape)
        }
    }

    /// Amount of segment `k` of column `(i, j)`.
    pub fn amount(&self, i: usize, j: usize, k: usize) -> i64 {
        self.seg(i, j, k).0
    }

    /// Pressure head of segment `k` of column `(i, j)` in level units.
    pub fn head(&self, i: usize, j: usize, k: usize) -> i64 {
        let (v, s) = self.seg(i, j, k);
        kernel::head(s.floor, s.ceil, s.cap, s.k, v)
    }

    /// `ceiling - floor` of a segment, or `OPEN`.
    pub fn cap(&self, i: usize, j: usize, k: usize) -> i64 {
        self.seg(i, j, k).1.cap
    }

    /// Slot stiffness of a segment (0 if open).
    pub fn slot_k(&self, i: usize, j: usize, k: usize) -> i64 {
        self.seg(i, j, k).1.k
    }

    /// Every segment as `(i, j, k)`, columns row-major, bottom to top.
    pub fn segment_ids(&self) -> Vec<(usize, usize, usize)> {
        let mut v = vec![];
        for j in 0..self.ny {
            for i in 0..self.nx {
                for k in 0..self.segments(i, j) {
                    v.push((i, j, k));
                }
            }
        }
        v
    }

    pub fn n_segments(&self) -> usize {
        (0..self.ny)
            .map(|j| (0..self.nx).map(|i| self.segments(i, j)).sum::<usize>())
            .sum()
    }

    /// Every link in the canonical order (column `a` row-major, axis, then
    /// segment pairs), which does not depend on the tile size.
    pub fn links(&self) -> Vec<LinkView> {
        let mut v = vec![];
        for j in 0..self.ny {
            for i in 0..self.nx {
                let (ti, q) = self.locate(i, j);
                let tile = &self.tiles[ti];
                for axis in 0..2u8 {
                    let (ii, jj) = if axis == 0 { (i + 1, j) } else { (i, j + 1) };
                    if ii >= self.nx || jj >= self.ny {
                        continue;
                    }
                    let (tb, qb) = self.locate(ii, jj);
                    if tile.floor[q] != HEIGHT_LIMIT && self.tiles[tb].floor[qb] != HEIGHT_LIMIT {
                        let st = &tile.state;
                        let (c, r, flux) = if axis == 0 {
                            (st.cx[q], st.rx[q], st.fx[q])
                        } else {
                            (st.cy[q], st.ry[q], st.fy[q])
                        };
                        v.push(LinkView {
                            id: LinkId::Dense {
                                tile: ti as u32,
                                q: q as u32,
                                axis,
                            },
                            a: (i, j, 0),
                            b: (ii, jj, 0),
                            axis,
                            c,
                            r,
                            flux,
                        });
                    }
                    for g in tile.lcol[q] as usize..tile.lcol[q + 1] as usize {
                        let l = tile.glink[g];
                        if l.axis != axis {
                            continue;
                        }
                        debug_assert_eq!(l.col as usize, q);
                        v.push(LinkView {
                            id: LinkId::General {
                                tile: ti as u32,
                                index: g as u32,
                            },
                            a: (i, j, l.ka as usize),
                            b: (ii, jj, l.kb as usize),
                            axis,
                            c: tile.state.gc[g],
                            r: tile.state.gr[g],
                            flux: tile.state.gf[g],
                        });
                    }
                }
            }
        }
        v
    }

    pub fn n_links(&self) -> usize {
        self.links().len()
    }

    /// Sets a link's velocity (Q60), for tests that start a flow.
    pub fn set_velocity(&mut self, id: LinkId, c: i64) {
        match id {
            LinkId::Dense { tile, q, axis } => {
                let st = &mut self.tiles[tile as usize].state;
                if axis == 0 {
                    st.cx[q as usize] = c
                } else {
                    st.cy[q as usize] = c
                }
            }
            LinkId::General { tile, index } => self.tiles[tile as usize].state.gc[index as usize] = c,
        }
    }

    /// Exact total amount.
    pub fn total(&self) -> i128 {
        self.tiles
            .iter()
            .map(|t| {
                t.state
                    .v
                    .iter()
                    .chain(&t.state.gv)
                    .map(|&v| i128::from(v))
                    .sum::<i128>()
            })
            .sum()
    }

    /// The ledger identity: the total equals the initial total plus what
    /// boundaries booked.
    pub fn ledger_holds(&self) -> bool {
        self.total() == self.ledger.initial + self.ledger.boundary
    }

    /// The whole state in the canonical order: amounts (segments row-major,
    /// bottom to top), then each link's velocity, remainder and flux.
    pub fn snapshot(&self) -> (Vec<i64>, Vec<i64>, Vec<i64>, Vec<i64>) {
        let amounts = self
            .segment_ids()
            .iter()
            .map(|&(i, j, k)| self.amount(i, j, k))
            .collect();
        let links = self.links();
        (
            amounts,
            links.iter().map(|l| l.c).collect(),
            links.iter().map(|l| l.r).collect(),
            links.iter().map(|l| l.flux).collect(),
        )
    }

    /// Courant number 1 in Q60, for readers converting `c`.
    pub const C_ONE: i64 = 1 << C_SHIFT;
}

/// Each link's neighbour links (KERNEL.md section 2, phase B), in the order
/// `BACK, FWD, DOWN, UP, A_LO, A_HI, B_LO, B_HI`. For an x-link: `BACK`
/// enters `a` along x, `FWD` leaves `b` along x, `DOWN`/`UP` are the
/// parallel x-links one row down/up, and the cross links are the y-links on
/// `a`'s and `b`'s low and high faces. A y-link swaps the axes. Where a face
/// has several links, each is the one whose opening overlaps the link's
/// most (ties to the first in the canonical order); `NONE` without a
/// positive overlap.
fn neighbours(links: &[LinkB], faces: &[[Vec<u32>; 4]], col_start: &[u32], nx: usize, ny: usize) -> Vec<[u32; 8]> {
    // Overlaps in i128: an open opening reaches OPEN = i64::MAX, and floors
    // may be negative.
    let overlap = |l: u32, lo: i64, hi: i64| -> i128 {
        let l = &links[l as usize];
        i128::from(l.zc.min(hi)) - i128::from(l.zf.max(lo))
    };
    let best = |cands: &mut dyn Iterator<Item = u32>, lo: i64, hi: i64| -> u32 {
        let mut pick = NONE;
        let mut most = 0i128;
        for l in cands {
            let o = overlap(l, lo, hi);
            if o > most {
                most = o;
                pick = l;
            }
        }
        pick
    };
    links
        .iter()
        .map(|l| {
            let (a, b) = (l.a as usize, l.b as usize);
            let axis = l.axis as usize;
            let cross = 1 - axis;
            let (lo, hi) = (l.zf, l.zc);
            let mut n = [NONE; 8];
            n[0] = best(&mut faces[a][2 * axis].iter().copied(), lo, hi);
            n[1] = best(&mut faces[b][2 * axis + 1].iter().copied(), lo, hi);
            n[4] = best(&mut faces[a][2 * cross].iter().copied(), lo, hi);
            n[5] = best(&mut faces[a][2 * cross + 1].iter().copied(), lo, hi);
            n[6] = best(&mut faces[b][2 * cross].iter().copied(), lo, hi);
            n[7] = best(&mut faces[b][2 * cross + 1].iter().copied(), lo, hi);
            let (ia, ja) = ((l.col % nx) as i64, (l.col / nx) as i64);
            for (slot, step) in [(2usize, -1i64), (3, 1)] {
                let (ni, nj) = if axis == 0 { (ia, ja + step) } else { (ia + step, ja) };
                if ni < 0 || nj < 0 || ni >= nx as i64 || nj >= ny as i64 {
                    continue;
                }
                let kn = nj as usize * nx + ni as usize;
                let mut cands =
                    (col_start[kn]..col_start[kn + 1]).flat_map(|s| faces[s as usize][2 * axis + 1].iter().copied());
                n[slot] = best(&mut cands, lo, hi);
            }
            n
        })
        .collect()
}

/// What building a tile's window graph reads.
struct Build<'a> {
    t: usize,
    nx: usize,
    ny: usize,
    segs: &'a [SegB],
    col_start: &'a [u32],
    seg_col: &'a [usize],
    dense: &'a [bool],
    links: &'a [LinkB],
    faces: &'a [[Vec<u32>; 4]],
    nb: &'a [[u32; 8]],
    seg_ref: &'a [(u32, u32)],
    link_ref: &'a [(u32, u32)],
}

impl Build<'_> {
    /// The window position of column `c`, if it is in the window of tile
    /// `(tx, ty)`, and its distance from the tile (Chebyshev, in columns).
    fn place(&self, c: usize, tx: i64, ty: i64) -> Option<(usize, usize)> {
        let (t, h) = (self.t as i64, HALO as i64);
        let w = t + 2 * h;
        let wx = (c % self.nx) as i64 - (tx * t - h);
        let wy = (c / self.nx) as i64 - (ty * t - h);
        if wx < 0 || wy < 0 || wx >= w || wy >= w {
            return None;
        }
        let d = |x: i64| (h - x).max(x - (h + t - 1)).max(0);
        Some(((wy * w + wx) as usize, d(wx).max(d(wy)) as usize))
    }

    fn window(&self, tx: i64, ty: i64) -> WinGraph {
        let mut g = WinGraph::default();
        let (t, h) = (self.t as i64, HALO as i64);
        let w = (t + 2 * h) as usize;
        // Columns of the window inside the grid.
        let mut cols = vec![];
        for wy in 0..w as i64 {
            for wx in 0..w as i64 {
                let (i, j) = (tx * t - h + wx, ty * t - h + wy);
                if i >= 0 && j >= 0 && (i as usize) < self.nx && (j as usize) < self.ny {
                    cols.push(j as usize * self.nx + i as usize);
                }
            }
        }
        let general = |c: usize| !self.dense[c] && self.col_start[c + 1] > self.col_start[c];
        if !cols.iter().any(|&c| general(c)) {
            return g;
        }
        // Segment references in the window.
        let mut wseg: HashMap<u32, u32> = HashMap::new();
        for &c in &cols {
            let (q, _) = self.place(c, tx, ty).unwrap();
            for s in self.col_start[c]..self.col_start[c + 1] {
                let r = if self.dense[c] {
                    q as u32
                } else {
                    let i = g.seg.len() as u32;
                    let (st, si) = self.seg_ref[s as usize];
                    g.seg_src.push((st, si & !GEN));
                    g.seg.push(self.segs[s as usize].shape);
                    GEN | i
                };
                wseg.insert(s, r);
            }
        }
        // Links with both ends in the window.
        let mut wlink: HashMap<u32, u32> = HashMap::new();
        let mut glinks = vec![];
        for &c in &cols {
            for s in self.col_start[c]..self.col_start[c + 1] {
                for face in [1usize, 3] {
                    for &id in &self.faces[s as usize][face] {
                        let l = &self.links[id as usize];
                        if self.place(self.seg_col[l.b as usize], tx, ty).is_none() {
                            continue;
                        }
                        let (q, _) = self.place(c, tx, ty).unwrap();
                        let r = if l.dense {
                            lref(if l.axis == 0 { LX } else { LY }, q)
                        } else {
                            let i = g.link_src.len();
                            let (st, sr) = self.link_ref[id as usize];
                            g.link_src.push((st, sr & ((1 << 30) - 1)));
                            g.link_ab.push((wseg[&l.a], wseg[&l.b]));
                            g.link_z.push((l.zf, l.zc));
                            glinks.push(id);
                            lref(LG, i)
                        };
                        wlink.insert(id, r);
                    }
                }
            }
        }
        let resolve = |n: &[u32; 8]| -> [u32; 8] {
            n.map(|id| {
                if id == NONE {
                    LNONE
                } else {
                    *wlink.get(&id).expect("a neighbour outside the window")
                }
            })
        };
        // A segment reference restricted to the columns within `r` of the tile.
        let within = |s: u32, r: usize| -> u32 {
            let c = self.seg_col[s as usize];
            match self.place(c, tx, ty) {
                Some((_, d)) if d <= r => wseg[&s],
                _ => SINK,
            }
        };
        let dist = |s: u32| self.place(self.seg_col[s as usize], tx, ty).map_or(usize::MAX, |p| p.1);
        for (i, &id) in glinks.iter().enumerate() {
            let l = &self.links[id as usize];
            let (da, db) = (dist(l.a), dist(l.b));
            g.transit.push((i as u32, within(l.a, 2), within(l.b, 2)));
            if da.min(db) <= 1 {
                g.raw.push((
                    i as u32,
                    resolve(&self.nb[id as usize]),
                    (within(l.a, 1), within(l.b, 1)),
                ));
            }
            if da.min(db) == 0 {
                g.lim.push((i as u32, (within(l.a, 0), within(l.b, 0))));
            }
            if da == 0 {
                g.own_links
                    .push((i as u32, self.link_ref[id as usize].1 & ((1 << 30) - 1)));
            }
        }
        for (&s, &r) in &wseg {
            if r & GEN != 0 && dist(s) == 0 {
                g.own_segs.push((r & !GEN, self.seg_ref[s as usize].1 & !GEN));
            }
        }
        g.own_segs.sort_unstable();
        // The dense links of phases B and C read their neighbours by
        // position. A neighbour slot with no dense link (a wall slot: one end
        // is general or void) reads zero, or the general link written into
        // it as a proxy. A slot gets a proxy when every dense link reading it
        // chose that same general link; a dense link that reads any slot
        // holding something other than its choice is a patch.
        let (lo, hi) = (h as usize, (h + t) as usize);
        let dense_refs: HashSet<u32> = wlink.values().copied().filter(|r| r >> 30 != LG).collect();
        let mut readers: Vec<(u32, [u32; 8], [u32; 8])> = vec![];
        let mut wants: HashMap<u32, Vec<u32>> = HashMap::new();
        for &c in &cols {
            if !self.dense[c] {
                continue;
            }
            let s = self.col_start[c];
            let (q, _) = self.place(c, tx, ty).unwrap();
            let (wx, wy) = (q % w, q / w);
            for face in [1usize, 3] {
                for &id in &self.faces[s as usize][face] {
                    let l = &self.links[id as usize];
                    if !l.dense {
                        continue;
                    }
                    let inside = if l.axis == 0 {
                        (lo - 2..=hi).contains(&wx) && (lo - 1..=hi).contains(&wy)
                    } else {
                        (lo - 1..=hi).contains(&wx) && (lo - 2..=hi).contains(&wy)
                    };
                    if !inside {
                        continue;
                    }
                    let n = resolve(&self.nb[id as usize]);
                    let slots = slots_read(q, l.axis, w);
                    for (&slot, &want) in slots.iter().zip(&n) {
                        if dense_refs.contains(&slot) {
                            debug_assert_eq!(want, slot, "a dense neighbour off its position");
                        } else {
                            wants.entry(slot).or_default().push(want);
                        }
                    }
                    readers.push((wlink[&id], slots, n));
                }
            }
        }
        let mut content: HashMap<u32, u32> = HashMap::new();
        for (&slot, ws) in &wants {
            if ws[0] != LNONE && ws.iter().all(|&x| x == ws[0]) {
                content.insert(slot, ws[0]);
                g.proxies.push((slot, ws[0] & ((1 << 30) - 1)));
            }
        }
        g.proxies.sort_unstable();
        for (r, slots, n) in readers {
            let reads_wrong = slots
                .iter()
                .zip(&n)
                .any(|(slot, &want)| !dense_refs.contains(slot) && content.get(slot).copied().unwrap_or(LNONE) != want);
            if reads_wrong {
                g.patches.push((r, n));
            }
        }
        g.patches.sort_unstable();
        g
    }
}

/// The link slots a dense link at window column `q` on `axis` reads in
/// phase B by position, in neighbour order (`BACK, FWD, DOWN, UP, A_LO,
/// A_HI, B_LO, B_HI`, as in [`dense_links`]).
fn slots_read(q: usize, axis: u8, w: usize) -> [u32; 8] {
    let (along, cross, own, other) = if axis == 0 { (1, w, LX, LY) } else { (w, 1, LY, LX) };
    let b = q + along;
    [
        lref(own, q - along),
        lref(own, b),
        lref(own, q - cross),
        lref(own, q + cross),
        lref(other, q - cross),
        lref(other, q),
        lref(other, b - cross),
        lref(other, b),
    ]
}
