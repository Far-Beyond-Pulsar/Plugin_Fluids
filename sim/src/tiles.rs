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
//!
//! In the window, segments and links each live in one flat index space:
//! dense columns at their position `q`, then general segments, then a sink
//! slot a scatter outside its region writes to; dense `x` links at `q`,
//! dense `y` links at `W^2 + q`, then general links, then a slot that reads
//! as no link. No phase checks a tag.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::kernel::{
    self, LinkIn, NC_BACK, NC_DOWN, NC_FWD, NC_UP, NF_A_HI, NF_A_LO, NF_B_HI, NF_B_LO, NF_BACK, NF_FWD, Side,
};
use crate::levels;
use crate::substance::{Compiled, SubstanceId};
use crate::units::{HEIGHT_LIMIT, LevelConsts, OPEN};

/// Columns on a tile's side (KERNEL.md section 8, "Tile size").
pub const TILE: usize = 32;
/// The step's dependency radius in columns (KERNEL.md section 8, "Halo"):
/// a tile's new state reads the old state at most this far outside it.
pub const HALO: usize = 3;
/// The floor of a column that is not dense, in the dense arrays: a wall.
const WALL: i32 = HEIGHT_LIMIT;

/// One segment of a column as authored: heights in delta, amount in level
/// units (one delta of depth over the level's cell).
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

/// Exact amount ledger in base units (2^-18 m^3): the total changes only
/// by what boundaries book.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ledger {
    /// Total at construction.
    pub initial: i128,
    /// Net amount reservoirs and hand-overs added (negative: removed).
    pub boundary: i128,
}

/// What one step did on one tile, for the next step (sleep and wake) to
/// read. Computed while the tile writes its links.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TileSummary {
    /// A link the tile owns moved a nonzero flux.
    pub moved: bool,
    /// The largest `|c|` (Q62) on a link the tile owns.
    pub max_speed: u64,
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
    /// Velocity (Q62 Courant), remainder (Q30 level units), last flux.
    pub c: i64,
    pub r: i64,
    pub flux: i64,
}

const NONE: u32 = u32::MAX;
/// Tag of a general segment in a tile's segment reference (else a dense
/// slot). Used only when building and for reservoirs, never in a phase.
const GEN: u32 = 1 << 31;

/// A segment's shape: heights in delta, the slot stiffness.
#[derive(Clone, Copy, Debug)]
struct Shape {
    floor: i32,
    ceil: i32,
    cap: i32,
    k: i32,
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

/// What fills a set at construction: one substance of the table at one
/// temperature.
#[derive(Clone, Debug)]
pub struct Fluid {
    pub table: Arc<Compiled>,
    pub fill: SubstanceId,
    pub temperature_mk: u32,
}

/// What a tile holds, and so how it is stored and stepped.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Class {
    /// Nothing.
    #[default]
    Empty,
    /// One liquid at one energy per unit everywhere: nothing per segment
    /// beyond the kernel's amounts.
    Uniform { s: SubstanceId, eps: u64 },
}

/// A tile's mutable state (one of its two buffers).
#[derive(Clone, Debug, Default)]
struct TileState {
    class: Class,
    /// Dense amounts (0 where the column is not dense).
    v: Vec<i32>,
    /// Dense links on each column's `+x` and `+y` faces: velocity (Q62),
    /// remainder (Q30), last flux.
    cx: Vec<i64>,
    rx: Vec<i32>,
    fx: Vec<i32>,
    cy: Vec<i64>,
    ry: Vec<i32>,
    fy: Vec<i32>,
    /// General segments' amounts and general links' state.
    gv: Vec<i32>,
    gc: Vec<i64>,
    gr: Vec<i32>,
    gf: Vec<i32>,
}

/// The general part of a tile's window: general segments and links within
/// the halo, the dense links whose neighbours are general, and which items
/// each phase visits. Static until the structure changes. Every reference
/// is an index in the window's flat segment or link space.
#[derive(Clone, Debug, Default)]
struct WinGraph {
    /// Window general segment `i` (index `W^2 + i`): (tile, index) of its
    /// state, its shape.
    seg_src: Vec<(u32, u32)>,
    seg: Vec<Shape>,
    /// Window general link `i` (index `2 W^2 + i`): (tile, index) of its
    /// state, endpoints, opening.
    link_src: Vec<(u32, u32)>,
    link_ab: Vec<(u32, u32)>,
    link_z: Vec<(i32, i32)>,
    /// Phase A: every window general link, with its endpoints restricted to
    /// the transit region (else the sink).
    transit: Vec<(u32, u32, u32)>,
    /// Phases B and C: general links touching the outflow region, with
    /// their neighbours (`BACK, FWD, DOWN, UP, A_LO, A_HI, B_LO, B_HI`) and
    /// their endpoints restricted to the outflow region.
    raw: Vec<(u32, [u32; 8], (u32, u32))>,
    /// Wall slots (dense link indices with no dense link) that phase B
    /// reads as a general link: (slot, general link index).
    proxies: Vec<(u32, u32)>,
    /// Dense links that read a slot holding something other than their
    /// neighbour, with their neighbours.
    patches: Vec<(u32, [u32; 8])>,
    /// Phases D2 and E: general links touching the tile, with endpoints
    /// restricted to the tile.
    lim: Vec<(u32, (u32, u32))>,
    /// General links and segments the tile owns: (window general index,
    /// tile index).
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
    /// Dense floors in delta; `WALL` where the column is not dense.
    floor: Vec<i32>,
    /// General segments of column `q`: `gseg[gcol[q]..gcol[q + 1]]`.
    gcol: Vec<u32>,
    gseg: Vec<Shape>,
    /// General links whose `a` is column `q`: `glink[lcol[q]..lcol[q + 1]]`.
    lcol: Vec<u32>,
    glink: Vec<GLink>,
    /// Reservoirs: (segment reference, prescribed amount).
    fixed: Vec<(u32, i32)>,
    /// Remainders in base units, under one level unit (UNITS.md,
    /// "Remainders"): dense columns and general segments. Empty at level 0.
    /// The step does not read or write them.
    rem: Vec<u64>,
    grem: Vec<u64>,
    win: WinGraph,
    state: TileState,
    spare: TileState,
    pub summary: TileSummary,
}

/// One level's tiles.
#[derive(Clone, Debug)]
pub struct TileSet {
    pub consts: LevelConsts,
    pub table: Arc<Compiled>,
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
    /// Dense floors (`W^2`).
    fl: Vec<i32>,
    /// Segments (`W^2` dense, then general, then the sink): head, amount,
    /// amount in transit (Q16), capacity and slot stiffness, outflow, and
    /// the net of general links (phase E).
    hd: Vec<i32>,
    v: Vec<i32>,
    t: Vec<i32>,
    cap: Vec<i32>,
    kk: Vec<i32>,
    out: Vec<i64>,
    net: Vec<i64>,
    /// Links (`W^2` x, `W^2` y, then general, then the empty slot): old
    /// velocity, remainder and flux; new velocity (phase B), raw then
    /// limited flux and remainder (phases C and D2).
    c: Vec<i64>,
    r: Vec<i32>,
    f: Vec<i32>,
    nc: Vec<i64>,
    ff: Vec<i32>,
    fr: Vec<i32>,
}

impl Window {
    fn new(t: usize) -> Self {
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
        }
    }

    /// Sizes the general parts for `ns` segments and `nl` links (plus the
    /// sink and the empty slot), keeping the dense parts.
    fn size(&mut self, ns: usize, nl: usize) {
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
    fn side(&self, s: u32) -> Side {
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
    fn link_in(&self, ab: (u32, u32), z: (i32, i32), own: usize, nb: &[u32; 8], kf: (u64, i32)) -> LinkIn {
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
fn run<T>(s: &[T], start: usize, len: usize) -> &[T] {
    &s[start..start + len]
}

#[inline(always)]
fn run_mut<T>(s: &mut [T], start: usize, len: usize) -> &mut [T] {
    &mut s[start..start + len]
}

/// The dense links of one axis over `[x0, x1) x [y0, y1)` of the window:
/// phases B and C, inputs found by position (KERNEL.md section 8). `Y`
/// selects the axis; `along` and `cross` are the strides along and across
/// it.
#[inline(always)]
fn dense_links<const Y: bool>(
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

/// Adds one owned link's new state to a tile's summary.
#[inline(always)]
fn summarise(s: &mut TileSummary, c: i64, f: i32) {
    s.moved |= f != 0;
    s.max_speed = s.max_speed.max(c.unsigned_abs());
}

/// What one tile's step booked.
#[derive(Clone, Copy, Debug, Default)]
struct TileResult {
    limited: u64,
    boundary: i128,
}

/// Copies a tile and its halo of the old state into the window's dense
/// parts. Columns outside every tile read as walls.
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
fn gather_run(tiles: &[Tile], nb: u32, win: &mut Window, d: usize, s: usize, len: usize) {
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

/// One tile's step: a pure function of the old state of the tile and its
/// halo, written into `out` (the tile's spare buffer). KERNEL.md section 8
/// gives the region each phase covers.
fn step_tile(
    tiles: &[Tile],
    ti: usize,
    t: usize,
    k: &LevelConsts,
    table: &Compiled,
    win: &mut Window,
    out: &mut TileState,
    summary: &mut TileSummary,
) -> TileResult {
    let tile = &tiles[ti];
    let g = &tile.win;
    let w = win.w;
    let n = w * w;
    let h = HALO;
    let (ns, nl) = (g.seg.len(), g.link_src.len());
    // The window's contents: one liquid at one energy everywhere it holds
    // anything runs the kernel as it is.
    let mut class = Class::Empty;
    for &nb in &tile.nb {
        if nb == NONE {
            continue;
        }
        match (class, tiles[nb as usize].state.class) {
            (_, Class::Empty) => {}
            (Class::Empty, c) => class = c,
            (a, b) => assert_eq!(a, b, "component windows are not built yet"),
        }
    }
    let kf = match class {
        Class::Uniform { s, .. } => k.kf(table.get(s).friction),
        Class::Empty => (0, 0),
    };
    out.class = class;
    win.size(ns, nl);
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
    let mut res = TileResult::default();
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

    // Reservoirs: restore and book, in base units.
    for &(s, v) in &tile.fixed {
        let cur = if s & GEN != 0 {
            &mut out.gv[(s & !GEN) as usize]
        } else {
            &mut out.v[s as usize]
        };
        res.boundary += (i128::from(v) - i128::from(*cur)) << (2 * k.level);
        *cur = v;
    }
    res
}

/// A segment while building: delta and level units.
#[derive(Clone, Copy, Debug)]
struct SegB {
    shape: Shape,
    amount: i32,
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
    zf: i32,
    zc: i32,
    dense: bool,
}

impl TileSet {
    /// The columns of `spec` in tiles of [`TILE`], filled with `fluid`.
    pub fn new(spec: &GridSpec, consts: LevelConsts, fluid: &Fluid) -> Self {
        Self::with_tile(spec, consts, fluid, TILE)
    }

    /// The columns of `spec` in tiles of `t` columns a side. The state after
    /// any number of steps does not depend on `t` (gate 5).
    ///
    /// Refuses heights outside `+-HEIGHT_LIMIT` (a dense floor of exactly
    /// `HEIGHT_LIMIT` is the wall marker and is refused too), amounts past
    /// `i32`, and an initial head past `HEIGHT_LIMIT` (UNITS.md, "Heights").
    pub fn with_tile(spec: &GridSpec, consts: LevelConsts, fluid: &Fluid, t: usize) -> Self {
        assert!(t >= HALO, "a tile must be at least the halo ({HALO}) wide");
        assert_eq!(spec.columns.len(), spec.nx * spec.ny);
        let (nx, ny) = (spec.nx, spec.ny);
        let (ntx, nty) = (nx.div_ceil(t), ny.div_ceil(t));

        let mut segs: Vec<SegB> = vec![];
        let mut col_start = vec![0u32];
        for (c, col) in spec.columns.iter().enumerate() {
            let mut top = i32::MIN;
            for s in col {
                let f = consts.height(s.floor);
                assert!(f < HEIGHT_LIMIT, "column {c}: a floor at the height limit");
                let ce = s.ceiling.map_or(OPEN, |z| consts.height(z));
                assert!(f >= top && ce > f, "column {c}: segments must be ordered and non-empty");
                let amount = i32::try_from(s.amount).expect("an amount past 2^31 level units");
                assert!(amount >= 0);
                top = ce;
                let cap = if ce == OPEN { OPEN } else { ce - f };
                let k = if ce == OPEN { 0 } else { consts.slot_k(cap) };
                assert!(
                    i64::from(kernel::head(f, ce, cap, k, amount)) < i64::from(HEIGHT_LIMIT),
                    "column {c}: a head at the height limit"
                );
                segs.push(SegB {
                    shape: Shape {
                        floor: f,
                        ceil: ce,
                        cap,
                        k,
                    },
                    amount,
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
        let with_rem = consts.level > 0;
        let fill = Class::Uniform {
            s: fluid.fill,
            eps: crate::energy::eps_at(fluid.table.get(fluid.fill), fluid.temperature_mk),
        };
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
                    class: fill,
                    v: vec![0; t * t],
                    cx: vec![0; t * t],
                    rx: vec![0; t * t],
                    fx: vec![0; t * t],
                    cy: vec![0; t * t],
                    ry: vec![0; t * t],
                    fy: vec![0; t * t],
                    ..Default::default()
                };
                Tile {
                    tx,
                    ty,
                    nb: nbs,
                    floor: vec![WALL; t * t],
                    gcol: vec![0; t * t + 1],
                    gseg: vec![],
                    lcol: vec![0; t * t + 1],
                    glink: vec![],
                    fixed: vec![],
                    rem: if with_rem { vec![0; t * t] } else { vec![] },
                    grem: vec![],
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
                    tile.gseg.push(sb.shape);
                    tile.state.gv.push(sb.amount);
                    if with_rem {
                        tile.grem.push(0);
                    }
                    tile.gcol[q + 1] += 1;
                    GEN | gi
                };
                if sb.fixed {
                    tile.fixed.push((r, sb.amount));
                }
                seg_ref[s as usize] = (ti as u32, r);
            }
        }
        // Link references: (tile, dense slot or general index, dense).
        let mut link_ref = vec![(0u32, 0u32); links.len()];
        for (id, l) in links.iter().enumerate() {
            let (ti, q) = locate(l.col);
            link_ref[id] = if l.dense {
                (ti as u32, q as u32)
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
                (ti as u32, gi as u32)
            };
        }
        for tile in &mut tiles {
            for q in 0..t * t {
                tile.gcol[q + 1] += tile.gcol[q];
                tile.lcol[q + 1] += tile.lcol[q];
            }
            let ng = tile.glink.len();
            for a in [&mut tile.state.gr, &mut tile.state.gf] {
                *a = vec![0; ng];
            }
            tile.state.gc = vec![0; ng];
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
            table: fluid.table.clone(),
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
        let (all, k, t, table) = (&self.tiles, &self.consts, self.tile, &*self.table);
        if threads == 1 {
            let win = &mut self.scratch[0];
            for ((ti, st, sum), res) in outs.iter_mut().zip(results.iter_mut()) {
                *res = step_tile(all, *ti as usize, t, k, table, win, st, sum);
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
                            *res = step_tile(all, *ti as usize, t, k, table, win, st, sum);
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
        if tile.floor[q] != WALL {
            1
        } else {
            (tile.gcol[q + 1] - tile.gcol[q]) as usize
        }
    }

    /// (tile, dense slot or general index with `GEN`) of segment `k` of
    /// column `(i, j)`.
    fn seg_ref(&self, i: usize, j: usize, k: usize) -> (usize, u32) {
        let (ti, q) = self.locate(i, j);
        let tile = &self.tiles[ti];
        if tile.floor[q] != WALL {
            assert_eq!(k, 0);
            (ti, q as u32)
        } else {
            let g = tile.gcol[q] as usize + k;
            assert!(g < tile.gcol[q + 1] as usize, "no segment {k} in column ({i}, {j})");
            (ti, GEN | g as u32)
        }
    }

    /// (amount, remainder, shape) of segment `k` of column `(i, j)`.
    fn seg(&self, i: usize, j: usize, k: usize) -> (i32, u64, Shape) {
        let (ti, s) = self.seg_ref(i, j, k);
        let tile = &self.tiles[ti];
        let rem = |r: &Vec<u64>, x: usize| r.get(x).copied().unwrap_or(0);
        if s & GEN == 0 {
            let q = s as usize;
            let shape = Shape {
                floor: tile.floor[q],
                ceil: OPEN,
                cap: OPEN,
                k: 0,
            };
            (tile.state.v[q], rem(&tile.rem, q), shape)
        } else {
            let g = (s & !GEN) as usize;
            (tile.state.gv[g], rem(&tile.grem, g), tile.gseg[g])
        }
    }

    /// Amount of segment `k` of column `(i, j)` in level units.
    pub fn amount(&self, i: usize, j: usize, k: usize) -> i64 {
        i64::from(self.seg(i, j, k).0)
    }

    /// Remainder of segment `k` of column `(i, j)` in base units, under
    /// one level unit.
    pub fn remainder(&self, i: usize, j: usize, k: usize) -> u64 {
        self.seg(i, j, k).1
    }

    /// Amount of segment `k` of column `(i, j)` in base units: level units
    /// times `4^L` plus the remainder.
    pub fn amount_base(&self, i: usize, j: usize, k: usize) -> i128 {
        let (v, rem, _) = self.seg(i, j, k);
        levels::join(v, rem, self.consts.level)
    }

    /// A hand-over: adds `d` base units (negative: removes) to segment `k`
    /// of column `(i, j)`, carrying whole level units into its amount, and
    /// books it in the ledger. Between steps only.
    pub fn add_base(&mut self, i: usize, j: usize, k: usize, d: i128) {
        let level = self.consts.level;
        let (ti, s) = self.seg_ref(i, j, k);
        let (v, rem) = levels::add((self.seg(i, j, k).0, self.seg(i, j, k).1), level, d);
        let tile = &mut self.tiles[ti];
        let (vs, rs) = if s & GEN == 0 {
            (&mut tile.state.v[s as usize], tile.rem.get_mut(s as usize))
        } else {
            let g = (s & !GEN) as usize;
            (&mut tile.state.gv[g], tile.grem.get_mut(g))
        };
        *vs = v;
        match rs {
            Some(r) => *r = rem,
            None => assert_eq!(rem, 0),
        }
        self.ledger.boundary += d;
    }

    /// Pressure head of segment `k` of column `(i, j)` in delta.
    pub fn head(&self, i: usize, j: usize, k: usize) -> i64 {
        let (v, _, s) = self.seg(i, j, k);
        i64::from(kernel::head(s.floor, s.ceil, s.cap, s.k, v))
    }

    /// `ceiling - floor` of a segment, or `OPEN`.
    pub fn cap(&self, i: usize, j: usize, k: usize) -> i64 {
        i64::from(self.seg(i, j, k).2.cap)
    }

    /// Slot stiffness of a segment (0 if open).
    pub fn slot_k(&self, i: usize, j: usize, k: usize) -> i64 {
        i64::from(self.seg(i, j, k).2.k)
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
                    if tile.floor[q] != WALL && self.tiles[tb].floor[qb] != WALL {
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
                            r: r.into(),
                            flux: flux.into(),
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
                            r: tile.state.gr[g].into(),
                            flux: tile.state.gf[g].into(),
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

    /// Sets a link's velocity (Q62), for tests that start a flow.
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

    /// Exact total amount in base units: level units times `4^L` plus the
    /// remainders.
    pub fn total(&self) -> i128 {
        let l = 2 * self.consts.level;
        self.tiles
            .iter()
            .map(|t| {
                let units: i128 = t.state.v.iter().chain(&t.state.gv).map(|&v| i128::from(v)).sum();
                let rems: i128 = t.rem.iter().chain(&t.grem).map(|&r| i128::from(r)).sum();
                (units << l) + rems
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
    // Overlaps in i64: an open opening reaches OPEN = i32::MAX, and floors
    // may be negative.
    let overlap = |l: u32, lo: i32, hi: i32| -> i64 {
        let l = &links[l as usize];
        i64::from(l.zc.min(hi)) - i64::from(l.zf.max(lo))
    };
    let best = |cands: &mut dyn Iterator<Item = u32>, lo: i32, hi: i32| -> u32 {
        let mut pick = NONE;
        let mut most = 0i64;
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
        let n = w * w;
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
        // Segment indices in the window.
        let mut wseg: HashMap<u32, u32> = HashMap::new();
        for &c in &cols {
            let (q, _) = self.place(c, tx, ty).unwrap();
            for s in self.col_start[c]..self.col_start[c + 1] {
                let r = if self.dense[c] {
                    q as u32
                } else {
                    let i = g.seg.len();
                    let (st, si) = self.seg_ref[s as usize];
                    g.seg_src.push((st, si & !GEN));
                    g.seg.push(self.segs[s as usize].shape);
                    (n + i) as u32
                };
                wseg.insert(s, r);
            }
        }
        let sink = (n + g.seg.len()) as u32;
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
                            (if l.axis == 0 { q } else { n + q }) as u32
                        } else {
                            let i = g.link_src.len();
                            g.link_src.push(self.link_ref[id as usize]);
                            g.link_ab.push((wseg[&l.a], wseg[&l.b]));
                            g.link_z.push((l.zf, l.zc));
                            glinks.push(id);
                            (2 * n + i) as u32
                        };
                        wlink.insert(id, r);
                    }
                }
            }
        }
        let empty = (2 * n + g.link_src.len()) as u32;
        let resolve = |nb: &[u32; 8]| -> [u32; 8] {
            nb.map(|id| {
                if id == NONE {
                    empty
                } else {
                    *wlink.get(&id).expect("a neighbour outside the window")
                }
            })
        };
        // A segment index restricted to the columns within `r` of the tile.
        let within = |s: u32, r: usize| -> u32 {
            let c = self.seg_col[s as usize];
            match self.place(c, tx, ty) {
                Some((_, d)) if d <= r => wseg[&s],
                _ => sink,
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
                g.own_links.push((i as u32, self.link_ref[id as usize].1));
            }
        }
        for (&s, &r) in &wseg {
            if r as usize >= n && dist(s) == 0 {
                g.own_segs.push((r - n as u32, self.seg_ref[s as usize].1 & !GEN));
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
        let dense_refs: HashSet<u32> = wlink.values().copied().filter(|&r| (r as usize) < 2 * n).collect();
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
                    let nbs = resolve(&self.nb[id as usize]);
                    let slots = slots_read(q, l.axis, w);
                    for (&slot, &want) in slots.iter().zip(&nbs) {
                        if dense_refs.contains(&slot) {
                            debug_assert_eq!(want, slot, "a dense neighbour off its position");
                        } else {
                            wants.entry(slot).or_default().push(want);
                        }
                    }
                    readers.push((wlink[&id], slots, nbs));
                }
            }
        }
        let mut content: HashMap<u32, u32> = HashMap::new();
        for (&slot, ws) in &wants {
            if ws[0] != empty && ws.iter().all(|&x| x == ws[0]) {
                content.insert(slot, ws[0]);
                g.proxies.push((slot, ws[0]));
            }
        }
        g.proxies.sort_unstable();
        for (r, slots, nbs) in readers {
            let reads_wrong = slots
                .iter()
                .zip(&nbs)
                .any(|(slot, &want)| !dense_refs.contains(slot) && content.get(slot).copied().unwrap_or(empty) != want);
            if reads_wrong {
                g.patches.push((r, nbs));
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
