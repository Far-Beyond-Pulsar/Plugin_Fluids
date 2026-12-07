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

use crate::cell::{Booked, Cell};
use crate::components;
use crate::energy;
use crate::kernel::{
    self, LinkIn, NC_BACK, NC_DOWN, NC_FWD, NC_UP, NF_A_HI, NF_A_LO, NF_B_HI, NF_B_LO, NF_BACK, NF_FWD, Share, Side,
};
use crate::lanes::{Lane, Lanes};
use crate::levels;
use crate::process;
use crate::substance::{Compiled, Phase, SubstanceId};
use crate::units::{HEIGHT_LIMIT, LevelConsts, OPEN, R_SHIFT};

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
    /// Liquid volume at construction, base units.
    pub initial: i128,
    /// Net liquid volume reservoirs, hand-overs and sources added
    /// (negative: removed).
    pub boundary: i128,
    /// Net liquid volume processes made (a liquid becoming a gas removes
    /// it; the volume of a reaction's products differs from its
    /// reactants').
    pub converted: i128,
    /// Mass (quanta) at construction and net mass booked at boundaries
    /// (reservoirs, sources, sinks).
    pub mass_initial: i128,
    pub mass_boundary: i128,
    /// Total energy (sensible plus content, quanta) at construction and
    /// net energy booked at boundaries.
    pub energy_initial: i128,
    pub energy_boundary: i128,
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

/// What a tile holds, and so how it is stored and stepped
/// (SUBSTANCES.md section 4).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Class {
    /// Nothing.
    #[default]
    Empty,
    /// One liquid at one energy per unit everywhere: nothing per segment
    /// beyond the kernel's amounts. A segment's energy is
    /// `eps (V 4^L + rem) 2^16` quanta.
    Uniform { s: SubstanceId, eps: u64 },
    /// One liquid, energy per segment: the kernel's amounts, remainders and
    /// link remainders are the liquid's; [`Comp`] holds the energy.
    Heat { s: SubstanceId },
    /// Several substances, or one that is not a liquid: every substance a
    /// lane of [`Comp`], the kernel's amount their liquid volume.
    Mixed,
}

/// A tile's component state beyond the kernel's arrays. Segments are
/// indexed as the tile's dense columns `q` then `T^2 +` its general
/// segments; links as its `+x` links `q`, `+y` links `T^2 + q`, then
/// `2 T^2 +` its general links. Lanes are lane-major (`lane * count +
/// index`).
#[derive(Clone, Debug, Default)]
struct Comp {
    /// Mixed: the substances, ascending, one lane each.
    pal: Vec<SubstanceId>,
    /// Mixed, per lane and segment: amount (level units), remainder (base
    /// units, level > 0) and mass under one base unit (quanta).
    a: Vec<i32>,
    rem: Vec<u64>,
    frac: Vec<u32>,
    /// Mixed, per lane and link: flux remainder (Q30).
    lr: Vec<i32>,
    /// Heat and Mixed, per segment: energy as `eps V + rho` ELU and `erem`
    /// quanta (`energy.rs`); per link: the energy remainder (Q30 ELU).
    eps: Vec<u64>,
    rho: Vec<u64>,
    erem: Vec<u128>,
    er: Vec<i32>,
    /// Mixed: process remainders `(segment, process, remainder)`, sorted.
    prem: Vec<(u32, u16, u64)>,
}

impl Comp {
    /// Empties every array, keeping its capacity.
    fn clear(&mut self) {
        self.pal.clear();
        self.a.clear();
        self.rem.clear();
        self.frac.clear();
        self.lr.clear();
        self.eps.clear();
        self.rho.clear();
        self.erem.clear();
        self.er.clear();
        self.prem.clear();
    }
}

/// The substance and energy reservoirs restore.
#[derive(Clone, Copy, Debug)]
struct Fill {
    s: SubstanceId,
    eps: u64,
}

/// A tile's mutable state (one of its two buffers).
#[derive(Clone, Debug, Default)]
struct TileState {
    class: Class,
    comp: Comp,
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
    fill: Fill,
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
    /// Every tile in order (the sequential schedule), and the per-tile work
    /// of a step, both reused.
    all: Vec<u32>,
    work: Vec<Work>,
}

/// One listed tile's step: its new state, summary and result.
#[derive(Clone, Debug, Default)]
struct Work {
    ti: u32,
    st: TileState,
    sum: TileSummary,
    res: TileResult,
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
    /// Component mode (`step_comp`): the window's substances (ascending)
    /// and whether each is a liquid; lanes are those plus the energy
    /// remainder lane `rho`, last.
    pal: Vec<SubstanceId>,
    liq: Vec<bool>,
    /// Per lane and segment: amount, outflow, net; per lane and link: old
    /// remainder, raw then limited flux, new remainder.
    la: Vec<i32>,
    lo: Vec<i64>,
    ln: Vec<i64>,
    lr: Vec<i32>,
    lf: Vec<i32>,
    lfr: Vec<i32>,
    /// Per segment: energy parts, friction factor, reciprocal of the
    /// volume (`(0, 0)` until formed), energy net from `eps F`, and
    /// whether an inflow came at another `eps`.
    eps: Vec<u64>,
    rho: Vec<u64>,
    fric: Vec<u64>,
    rec: Vec<(u64, i32)>,
    enet: Vec<i128>,
    emix: Vec<bool>,
    /// Per link: amount in transit (Q16, the liquids' sum), phase C's
    /// share, and its fraction `phi` (Q30).
    tq: Vec<i32>,
    sh: Vec<Share>,
    phi: Vec<u64>,
    /// Per link stepped in component mode: its endpoints and its
    /// neighbours along its axis (`BACK`, `FWD`), for the hand-on of
    /// stranded remainders; `done` marks the links phase C ran on.
    ab: Vec<(u32, u32)>,
    nbk: Vec<[u32; 2]>,
    done: Vec<bool>,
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
            tq: vec![],
            sh: vec![],
            phi: vec![],
            ab: vec![],
            nbk: vec![],
            done: vec![],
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
#[derive(Clone, Debug, Default)]
struct TileResult {
    limited: u64,
    boundary: i128,
    booked: Booked,
    /// The tile's new base remainders (dense, then general) when its class
    /// moved them between the kernel's arrays and its lanes (`has_rem`).
    /// The buffer is reused from step to step.
    rem: Vec<u64>,
    has_rem: bool,
}

impl TileResult {
    /// Ready for the next tile, keeping the buffer.
    fn clear(&mut self) {
        self.limited = 0;
        self.boundary = 0;
        self.booked = Booked::default();
        self.has_rem = false;
    }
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
/// halo, written into `out` (the tile's spare buffer). A window that
/// holds one liquid at one energy wherever it holds anything (and whose
/// reservoirs restore that) runs the kernel's arrays only; any other runs
/// the same phases on components (`step_comp`).
#[allow(clippy::too_many_arguments)]
fn step_tile(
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
    let mut class = Some(Class::Empty);
    for &nb in &tile.nb {
        if nb == NONE {
            continue;
        }
        class = match (class, tiles[nb as usize].state.class) {
            (c, Class::Empty) => c,
            (Some(Class::Empty), c @ Class::Uniform { .. }) => Some(c),
            (Some(a), b) if a == b => Some(a),
            _ => None,
        };
    }
    let restores = |c: Class| {
        c == Class::Uniform {
            s: fill.s,
            eps: fill.eps,
        }
    };
    match class {
        Some(c) if tile.fixed.is_empty() || restores(c) => step_dense(tiles, ti, t, k, table, c, win, out, summary, res),
        _ => step_comp(tiles, ti, t, k, table, fill, win, out, summary, res),
    }
}

/// Phase A's inputs common to both modes: the window's dense arrays, its
/// general segments (amount, head, shape) and links (old state), and the
/// proxies.
fn load(tiles: &[Tile], tile: &Tile, t: usize, win: &mut Window) {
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

/// The kernel's step over the dense arrays and index tables (KERNEL.md
/// section 8 gives the region each phase covers), for a window of one
/// class `class` (uniform or empty).
#[allow(clippy::too_many_arguments)]
fn step_dense(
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

/// Calls `f(window position, source tile, tile-local column)` for every
/// dense position of a tile's window (`NONE` outside every tile).
fn sources(tile: &Tile, t: usize, w: usize, mut f: impl FnMut(usize, u32, usize)) {
    let h = HALO as isize;
    let ti = t as isize;
    let side = |g: isize| -> (usize, usize) {
        if g < 0 {
            (0, (g + ti) as usize)
        } else if g >= ti {
            (2, (g - ti) as usize)
        } else {
            (1, g as usize)
        }
    };
    for wy in 0..w {
        let (dy, ly) = side(wy as isize - h);
        for wx in 0..w {
            let (dx, lx) = side(wx as isize - h);
            f(wy * w + wx, tile.nb[dx + 3 * dy], ly * t + lx);
        }
    }
}

/// Window lane of each of a tile's substances (its palette for Mixed, its
/// liquid for Uniform and Heat).
fn lane_map(pal: &[SubstanceId], st: &TileState) -> Vec<usize> {
    let ids: &[SubstanceId] = match &st.class {
        Class::Uniform { s, .. } | Class::Heat { s } => std::slice::from_ref(s),
        Class::Mixed => &st.comp.pal,
        Class::Empty => &[],
    };
    ids.iter().map(|id| pal.binary_search(id).unwrap()).collect()
}

/// A tile's segment and link counts in its own indexing ([`Comp`]).
fn counts(tile: &Tile, t: usize) -> (usize, usize) {
    (t * t + tile.gseg.len(), 2 * t * t + tile.glink.len())
}

/// A link the limit visits: its index, its endpoints, and its endpoints
/// restricted to the tile (else the sink).
type Touching = (usize, (usize, usize), (usize, usize));

/// The step of a window with components (SUBSTANCES.md section 5): the
/// kernel's phases with every amount a sum of lanes, through
/// [`components`]. Written in the Mixed form with the window's lanes,
/// then settled to the tile's class.
#[allow(clippy::too_many_arguments)]
fn step_comp(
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
    for (a, len) in [(&mut win.la, np * ns_w), (&mut win.lr, np * nl_w)] {
        a.clear();
        a.resize(len, 0);
    }
    for (a, len) in [(&mut win.lf, np * nl_w), (&mut win.lfr, np * nl_w)] {
        a.clear();
        a.resize(len, 0);
    }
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
    win.sh.clear();
    win.sh.resize(nl_w, Share::Dry);
    win.phi.clear();
    win.phi.resize(nl_w, 0);
    win.ab.clear();
    win.ab.resize(nl_w, (0, 0));
    win.nbk.clear();
    win.nbk.resize(nl_w, [NONE; 2]);
    win.done.clear();
    win.done.resize(nl_w, false);

    // Gather the lanes. A Uniform or Heat tile's liquid is the kernel's
    // amount and link remainder, already in the window.
    let maps: Vec<Vec<usize>> = tile
        .nb
        .iter()
        .map(|&nb| {
            if nb == NONE {
                vec![]
            } else {
                lane_map(&win.pal, &tiles[nb as usize].state)
            }
        })
        .collect();
    let seg_in = |win: &mut Window, src: &Tile, map: &[usize], ls: usize, s: usize| {
        let st = &src.state;
        let (ns_t, _) = counts(src, t);
        match st.class {
            Class::Empty => {}
            Class::Uniform { eps, .. } => {
                win.la[map[0] * ns_w + s] = win.v[s];
                win.eps[s] = eps;
            }
            Class::Heat { .. } => {
                win.la[map[0] * ns_w + s] = win.v[s];
                win.eps[s] = st.comp.eps[ls];
                win.rho[s] = st.comp.rho[ls];
            }
            Class::Mixed => {
                for (p, &wl) in map.iter().enumerate() {
                    win.la[wl * ns_w + s] = st.comp.a[p * ns_t + ls];
                }
                win.eps[s] = st.comp.eps[ls];
                win.rho[s] = st.comp.rho[ls];
            }
        }
        win.la[pl * ns_w + s] = win.rho[s].min(i32::MAX as u64) as i32;
    };
    let link_in = |win: &mut Window, src: &Tile, map: &[usize], ll: usize, l: usize| {
        let st = &src.state;
        let (_, nl_t) = counts(src, t);
        match st.class {
            Class::Empty => {}
            Class::Uniform { .. } => win.lr[map[0] * nl_w + l] = win.r[l],
            Class::Heat { .. } => {
                win.lr[map[0] * nl_w + l] = win.r[l];
                win.lr[pl * nl_w + l] = st.comp.er[ll];
            }
            Class::Mixed => {
                for (p, &wl) in map.iter().enumerate() {
                    win.lr[wl * nl_w + l] = st.comp.lr[p * nl_t + ll];
                }
                win.lr[pl * nl_w + l] = st.comp.er[ll];
            }
        }
    };
    let nb_slot = |tix: u32| tile.nb.iter().position(|&x| x == tix).unwrap();
    let mut dense_src = vec![];
    sources(tile, t, w, |q, nb, lq| dense_src.push((q, nb, lq)));
    for &(q, nb, lq) in &dense_src {
        if nb == NONE {
            continue;
        }
        let src = &tiles[nb as usize];
        if src.floor[lq] == WALL {
            continue;
        }
        let map = &maps[nb_slot(nb)];
        seg_in(win, src, map, lq, q);
        link_in(win, src, map, lq, q);
        link_in(win, src, map, t * t + lq, n + q);
    }
    for (i, &(st, si)) in g.seg_src.iter().enumerate() {
        let src = &tiles[st as usize];
        seg_in(win, src, &maps[nb_slot(st)], t * t + si as usize, n + i);
    }
    for (i, &(st, si)) in g.link_src.iter().enumerate() {
        let src = &tiles[st as usize];
        link_in(win, src, &maps[nb_slot(st)], 2 * t * t + si as usize, 2 * n + i);
    }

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
                let r = table.get(win.pal[p]).friction;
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

    // B and C: momentum, share and every lane's raw flux.
    for y in h - 1..h + t + 1 {
        for x in h - 2..h + t + 1 {
            let q = y * w + x;
            let zf = win.fl[q].max(win.fl[q + 1]);
            comp_link(
                win,
                k,
                table,
                q,
                (q as u32, (q + 1) as u32),
                (zf, OPEN),
                &slots_read(q, 0, w),
            );
        }
    }
    for y in h - 2..h + t + 1 {
        for x in h - 1..h + t + 1 {
            let q = y * w + x;
            let zf = win.fl[q].max(win.fl[q + w]);
            comp_link(
                win,
                k,
                table,
                n + q,
                (q as u32, (q + w) as u32),
                (zf, OPEN),
                &slots_read(q, 1, w),
            );
        }
    }
    for (l, nb) in &g.patches {
        let l = *l as usize;
        let (q, b) = if l >= n { (l - n, l - n + w) } else { (l, l + 1) };
        let zf = win.fl[q].max(win.fl[b]);
        comp_link(win, k, table, l, (q as u32, b as u32), (zf, OPEN), nb);
    }
    for (i, nb, _) in &g.raw {
        let i = *i as usize;
        comp_link(win, k, table, 2 * n + i, g.link_ab[i], g.link_z[i], nb);
    }
    hand_on(win);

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
    // the tile; the volume flux is the liquids' sum.
    // Each link: (index, endpoints, endpoints restricted to the tile, else
    // the sink). The limit reads the true endpoints, the net the tile's.
    let mut touching: Vec<Touching> = Vec::with_capacity(2 * (t + 1) * t + g.lim.len());
    for y in h..h + t {
        for x in h - 1..h + t {
            let q = y * w + x;
            touching.push((q, (q, q + 1), (q, q + 1)));
        }
    }
    for y in h - 1..h + t {
        for x in h..h + t {
            let q = y * w + x;
            touching.push((n + q, (q, q + w), (q, q + w)));
        }
    }
    for (i, (a, b)) in &g.lim {
        let (ta, tb) = g.link_ab[*i as usize];
        touching.push((
            2 * n + *i as usize,
            (ta as usize, tb as usize),
            (*a as usize, *b as usize),
        ));
    }
    for &(l, (a, b), (ra, rb)) in &touching {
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
        // Energy with the volume, at the source's eps.
        if f != 0 {
            let ((src, dst), (rs, rd)) = if f > 0 { ((a, b), (ra, rb)) } else { ((b, a), (rb, ra)) };
            let e = i128::from(win.eps[src]) * i128::from(f.unsigned_abs());
            win.enet[rs] -= e;
            win.enet[rd] += e;
            win.emix[rd] |= win.eps[src] != win.eps[dst];
        }
    }

    // E: apply every lane and the energy, and write the tile in the Mixed
    // form with the window's lanes.
    let (ns_t, nl_t) = counts(tile, t);
    let level = k.level;
    let old = &tile.state;
    let old_map = &maps[4];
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
fn comp_link(
    win: &mut Window,
    k: &LevelConsts,
    _table: &Compiled,
    l: usize,
    ab: (u32, u32),
    z: (i32, i32),
    nb: &[u32; 8],
) {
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
    win.phi[l] = phi;
    win.ab[l] = ab;
    win.nbk[l] = [nb[0], nb[1]];
    win.done[l] = true;
    let pl = win.pal.len();
    let v_up = win.v[up];
    for p in 0..=pl {
        let (aa, bb) = (win.la[p * ns_w + a], win.la[p * ns_w + b]);
        let liquid = p < pl && win.liq[p];
        let a_up = win.la[p * ns_w + up];
        let li = p * nl_w + l;
        (win.lf[li], win.lfr[li]) = components::flux(sh, phi, a_up, v_up, liquid, aa == 0 && bb == 0, win.lr[li]);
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
fn hand_on(win: &mut Window) {
    let (ns_w, nl_w) = (win.v.len(), win.c.len());
    let np = win.pal.len() + 1;
    for l in 0..nl_w {
        if !win.done[l] {
            continue;
        }
        let (a, b) = (win.ab[l].0 as usize, win.ab[l].1 as usize);
        let still = match win.sh[l] {
            Share::Still => None,
            Share::Move { up_a, .. } => Some(up_a),
            Share::Dry => continue,
        };
        for p in 0..np {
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
    }
}

/// A segment's liquid volume (base units), mass (quanta) and energy
/// (sensible plus content, quanta) in the Mixed form, `v` its kernel
/// amount.
fn seg_totals(c: &Comp, ns_t: usize, ls: usize, v: i32, level: u32, table: &Compiled) -> (i128, i128, i128) {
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
/// is Heat, and Uniform when every wet segment has the same `eps` and no
/// energy remainder; nothing at all is Empty. Past level 0 it writes the
/// tile's base remainders (dense into `rem.0`, general into `rem.1`) where
/// the class keeps them: the liquid's in the kernel's place (Uniform,
/// Heat), zeros when the lanes keep them; it returns whether it wrote
/// them. Arrays are cleared and compacted in place, so a tile's storage
/// keeps its capacity from step to step.
fn settle(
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
    // Uniform: every wet segment at one eps, no rho, no energy remainder
    // on a link, and erem the remainder's share at that eps.
    let mut eps0 = None;
    let mut uniform = c.er.iter().all(|&x| x == 0) && c.rho.iter().all(|&x| x == 0);
    if uniform {
        for ls in 0..ns_t {
            let v = if ls < t2 { st.v[ls] } else { st.gv[ls - t2] };
            if v > 0 {
                match eps0 {
                    None => eps0 = Some(c.eps[ls]),
                    Some(e) if e != c.eps[ls] => {
                        uniform = false;
                        break;
                    }
                    _ => {}
                }
            }
        }
    }
    if let (true, Some(eps)) = (uniform, eps0)
        && (0..ns_t).all(|ls| c.erem[ls] == (u128::from(eps) * u128::from(r(ls))) << energy::EPS_SHIFT)
    {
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
fn to_mixed(tile: &mut Tile, t: usize, level: u32) {
    let (ns_t, nl_t) = counts(tile, t);
    let t2 = t * t;
    let st = &mut tile.state;
    let (s, eps_u) = match st.class {
        Class::Mixed => return,
        Class::Empty => {
            st.comp = Comp {
                eps: vec![0; ns_t],
                rho: vec![0; ns_t],
                erem: vec![0; ns_t],
                er: vec![0; nl_t],
                ..Default::default()
            };
            st.class = Class::Mixed;
            return;
        }
        Class::Uniform { s, eps } => (s, Some(eps)),
        Class::Heat { s } => (s, None),
    };
    let c = &mut st.comp;
    c.pal = vec![s];
    c.a = st.v.iter().chain(&st.gv).copied().collect();
    c.frac = vec![0; ns_t];
    c.lr = st.rx.iter().chain(&st.ry).chain(&st.gr).copied().collect();
    st.rx.fill(0);
    st.ry.fill(0);
    st.gr.fill(0);
    if level > 0 {
        c.rem = tile.rem.iter().chain(&tile.grem).copied().collect();
        tile.rem.fill(0);
        tile.grem.fill(0);
    }
    if let Some(eps) = eps_u {
        c.eps = vec![eps; ns_t];
        c.rho = vec![0; ns_t];
        c.erem = (0..ns_t)
            .map(|ls| (u128::from(eps) * u128::from(c.rem.get(ls).copied().unwrap_or(0))) << energy::EPS_SHIFT)
            .collect();
        c.er = vec![0; nl_t];
    }
    debug_assert_eq!(c.a.len(), t2 + tile.gseg.len());
    st.class = Class::Mixed;
}

/// Settles a tile in the Mixed form ([`settle`]) and puts its base
/// remainders where its class keeps them.
fn settle_tile(tile: &mut Tile, t: usize, level: u32, table: &Compiled) {
    let n = counts(tile, t);
    settle(&mut tile.state, n, t, level, table, (&mut tile.rem, &mut tile.grem));
}

/// Segment `ls` of a tile in the Mixed form as [`Lanes`].
fn lanes_of(tile: &Tile, t: usize, ls: usize, level: u32) -> Lanes {
    let (ns_t, _) = counts(tile, t);
    let t2 = t * t;
    let st = &tile.state;
    let c = &st.comp;
    let v = if ls < t2 { st.v[ls] } else { st.gv[ls - t2] };
    Lanes {
        lanes: (0..c.pal.len())
            .map(|p| Lane {
                id: c.pal[p],
                units: levels::join(
                    c.a[p * ns_t + ls],
                    if level > 0 { c.rem[p * ns_t + ls] } else { 0 },
                    level,
                ) as u128,
                frac: u64::from(c.frac[p * ns_t + ls]),
            })
            .collect(),
        energy: energy::join(c.eps[ls], v, c.rho[ls], c.erem[ls], level),
        rems: c
            .prem
            .iter()
            .filter(|x| x.0 as usize == ls)
            .map(|x| (x.1, x.2))
            .collect(),
    }
}

/// Writes [`Lanes`] back to segment `ls` of a tile in the Mixed form,
/// adding lanes for new substances; the kernel's amount becomes the
/// liquids' sum, and the energy is split for it.
fn put_lanes(tile: &mut Tile, t: usize, ls: usize, level: u32, l: &Lanes, table: &Compiled) {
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

/// The liquid volume of [`Lanes`] in base units.
fn liquid_units(l: &Lanes, table: &Compiled) -> i128 {
    l.lanes
        .iter()
        .filter(|x| table.get(x.id).phase == Phase::Liquid)
        .map(|x| x.units as i128)
        .sum()
}

/// Whether a process keyed on liquid `s` can run in a segment of `s` alone
/// with energy `e` and heat capacity `hc` (any common scale): a decay, a
/// transition past its threshold, or a reaction with `s` its only reactant
/// whose temperature and tag conditions hold.
fn may_run(table: &Compiled, s: SubstanceId, e: u128, hc: u128) -> bool {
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
        let fill = Fill {
            s: fluid.fill,
            eps: energy::eps_at(fluid.table.get(fluid.fill), fluid.temperature_mk),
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
                    class: Class::Uniform {
                        s: fill.s,
                        eps: fill.eps,
                    },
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
            fill,
            nx,
            ny,
            tile: t,
            ntx,
            tiles,
            ledger: Ledger::default(),
            steps: 0,
            limited_segments: 0,
            scratch: vec![],
            all: (0..ntx as u32 * nty as u32).collect(),
            work: vec![],
        };
        set.ledger.initial = set.total();
        set.ledger.mass_initial = set.mass();
        set.ledger.energy_initial = set.energy();
        set
    }

    /// One step of every tile.
    pub fn step(&mut self) {
        self.step_with(Schedule::Sequential);
    }

    /// One step of every tile in a given schedule. The result does not
    /// depend on it.
    pub fn step_with(&mut self, schedule: Schedule) {
        let all = std::mem::take(&mut self.all);
        match schedule {
            Schedule::Sequential => self.step_tiles(&all, 1),
            Schedule::Order(o) => {
                assert_eq!(o.len(), self.tiles.len());
                self.step_tiles(o, 1)
            }
            Schedule::Threads(n) => self.step_tiles(&all, n.max(1)),
        }
        self.all = all;
    }

    /// One step of the listed tiles on `threads` threads. A tile not listed
    /// keeps its state, and its neighbours read that state. The list must
    /// hold every tile whose state can change, which includes every tile
    /// with a moving link on its edge (the caller's sleep and wake, step 3);
    /// the ledger holds only then.
    ///
    /// On one thread a step allocates nothing once the per-tile work and
    /// each tile's arrays have reached their sizes (a lane list grows only
    /// when a new substance enters a tile); more threads spawn scoped
    /// threads each step.
    pub fn step_tiles(&mut self, tiles: &[u32], threads: usize) {
        let n = tiles.len();
        let threads = threads.clamp(1, n.max(1));
        let mut work = std::mem::take(&mut self.work);
        if work.len() < n {
            work.resize_with(n, Work::default);
        }
        for (w, &i) in work.iter_mut().zip(tiles) {
            w.ti = i;
            w.st = std::mem::take(&mut self.tiles[i as usize].spare);
            w.sum = TileSummary::default();
            w.res.clear();
        }
        while self.scratch.len() < threads {
            self.scratch.push(Window::new(self.tile));
        }
        let (all, k, t, table, fill) = (&self.tiles, &self.consts, self.tile, &*self.table, self.fill);
        let run = |w: &mut Work, win: &mut Window| step_tile(all, w.ti as usize, t, k, table, fill, win, &mut w.st, &mut w.sum, &mut w.res);
        if threads == 1 {
            let win = &mut self.scratch[0];
            for w in &mut work[..n] {
                run(w, win);
            }
        } else {
            let chunk = n.div_ceil(threads);
            std::thread::scope(|s| {
                for (o, win) in work[..n].chunks_mut(chunk).zip(self.scratch.iter_mut()) {
                    s.spawn(move || {
                        for w in o {
                            run(w, win);
                        }
                    });
                }
            });
        }
        let t2 = self.tile * self.tile;
        for w in &mut work[..n] {
            let tile = &mut self.tiles[w.ti as usize];
            tile.spare = std::mem::replace(&mut tile.state, std::mem::take(&mut w.st));
            tile.summary = w.sum;
            let r = &w.res;
            if r.has_rem {
                tile.rem.copy_from_slice(&r.rem[..t2]);
                tile.grem.copy_from_slice(&r.rem[t2..]);
            }
            self.limited_segments += r.limited;
            self.ledger.boundary += r.boundary;
            self.ledger.mass_boundary += r.booked.mass;
            self.ledger.energy_boundary += r.booked.energy;
        }
        self.work = work;
        self.react(tiles);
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

    /// (tile, tile-local segment index) of segment `k` of column `(i, j)`
    /// ([`Comp`]'s indexing).
    fn seg_loc(&self, i: usize, j: usize, k: usize) -> (usize, usize) {
        let (ti, s) = self.seg_ref(i, j, k);
        let t2 = self.tile * self.tile;
        (
            ti,
            if s & GEN == 0 {
                s as usize
            } else {
                t2 + (s & !GEN) as usize
            },
        )
    }

    /// (amount, remainder, shape) of segment `k` of column `(i, j)`: the
    /// liquid volume and its base remainder (the liquids' sum on a mixed
    /// tile).
    fn seg(&self, i: usize, j: usize, k: usize) -> (i32, u64, Shape) {
        let (ti, s) = self.seg_ref(i, j, k);
        let (_, ls) = self.seg_loc(i, j, k);
        let tile = &self.tiles[ti];
        let rem = |r: &Vec<u64>, x: usize| r.get(x).copied().unwrap_or(0);
        let (v, mut r, shape) = if s & GEN == 0 {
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
        };
        if tile.state.class == Class::Mixed && self.consts.level > 0 {
            let (ns_t, _) = counts(tile, self.tile);
            let c = &tile.state.comp;
            r = (0..c.pal.len())
                .filter(|&p| self.table.get(c.pal[p]).phase == Phase::Liquid)
                .map(|p| c.rem[p * ns_t + ls])
                .sum();
        }
        (v, r, shape)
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

    /// A hand-over: adds `d` base units (negative: removes) of the
    /// segment's liquid at its energy per unit to segment `k` of column
    /// `(i, j)`, carrying whole level units into its amount, and books the
    /// volume, mass and energy in the ledger. On a mixed tile the liquid
    /// must be named: use [`Self::add_mass`]. Between steps only.
    pub fn add_base(&mut self, i: usize, j: usize, k: usize, d: i128) {
        let level = self.consts.level;
        let (ti, s) = self.seg_ref(i, j, k);
        match self.tiles[ti].state.class {
            Class::Uniform { s: id, eps } => {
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
                let sub = self.table.get(id);
                let m = d * i128::from(sub.mass_per_unit);
                self.ledger.boundary += d;
                self.ledger.mass_boundary += m;
                self.ledger.energy_boundary +=
                    ((d * i128::from(eps)) << energy::EPS_SHIFT) + m * i128::from(sub.energy);
            }
            Class::Heat { s: id } => {
                let (ti, ls) = self.seg_loc(i, j, k);
                let eps = self.tiles[ti].state.comp.eps[ls];
                self.with_lanes(i, j, k, |l, table| {
                    let sub = table.get(id);
                    let m = (d.unsigned_abs() * u128::from(sub.mass_per_unit)) as i128;
                    let e = (d.unsigned_abs() * u128::from(eps)) << energy::EPS_SHIFT;
                    if d >= 0 {
                        l.put(table, id, m as u128);
                        l.energy += e;
                        Booked {
                            mass: m,
                            energy: e as i128 + m * i128::from(sub.energy),
                        }
                    } else {
                        l.take(table, id, m as u128);
                        l.energy -= e.min(l.energy);
                        Booked {
                            mass: -m,
                            energy: -(e as i128) - m * i128::from(sub.energy),
                        }
                    }
                });
            }
            Class::Empty => {
                let f = self.fill;
                self.with_lanes(i, j, k, |l, table| {
                    let sub = table.get(f.s);
                    let m = (d.unsigned_abs() * u128::from(sub.mass_per_unit)) as i128;
                    let e = (d.unsigned_abs() * u128::from(f.eps)) << energy::EPS_SHIFT;
                    assert!(d >= 0, "removing from an empty segment");
                    l.put(table, f.s, m as u128);
                    l.energy += e;
                    Booked {
                        mass: m,
                        energy: e as i128 + m * i128::from(sub.energy),
                    }
                });
            }
            Class::Mixed => panic!("a hand-over into a mixed tile names its substance (add_mass)"),
        }
    }

    // ---- contents (SUBSTANCES.md section 7) ----

    /// A segment's components as processes and sources see them.
    fn lanes_at(&self, ti: usize, ls: usize) -> Lanes {
        let tile = &self.tiles[ti];
        let t2 = self.tile * self.tile;
        let level = self.consts.level;
        let v = if ls < t2 {
            tile.state.v[ls]
        } else {
            tile.state.gv[ls - t2]
        };
        let base_rem = if level > 0 {
            if ls < t2 { tile.rem[ls] } else { tile.grem[ls - t2] }
        } else {
            0
        };
        let units = |a: i32, r: u64| levels::join(a, r, level) as u128;
        match tile.state.class {
            Class::Empty => Lanes::default(),
            Class::Uniform { s, eps } => Lanes {
                lanes: vec![Lane {
                    id: s,
                    units: units(v, base_rem),
                    frac: 0,
                }],
                energy: (u128::from(eps) * units(v, base_rem)) << energy::EPS_SHIFT,
                rems: vec![],
            },
            Class::Heat { s } => {
                let c = &tile.state.comp;
                Lanes {
                    lanes: vec![Lane {
                        id: s,
                        units: units(v, base_rem),
                        frac: 0,
                    }],
                    energy: energy::join(c.eps[ls], v, c.rho[ls], c.erem[ls], level),
                    rems: vec![],
                }
            }
            Class::Mixed => {
                let (ns_t, _) = counts(tile, self.tile);
                let c = &tile.state.comp;
                Lanes {
                    lanes: (0..c.pal.len())
                        .map(|p| Lane {
                            id: c.pal[p],
                            units: units(c.a[p * ns_t + ls], if level > 0 { c.rem[p * ns_t + ls] } else { 0 }),
                            frac: u64::from(c.frac[p * ns_t + ls]),
                        })
                        .collect(),
                    energy: energy::join(c.eps[ls], v, c.rho[ls], c.erem[ls], level),
                    rems: c
                        .prem
                        .iter()
                        .filter(|x| x.0 as usize == ls)
                        .map(|x| (x.1, x.2))
                        .collect(),
                }
            }
        }
    }

    /// The contents of segment `k` of column `(i, j)`.
    pub fn cell(&self, i: usize, j: usize, k: usize) -> Cell {
        let (ti, ls) = self.seg_loc(i, j, k);
        self.lanes_at(ti, ls).cell(&self.table)
    }

    /// The temperature of segment `k` of column `(i, j)` in mK (rounded
    /// down), `None` when it holds no mass.
    pub fn temperature_mk(&self, i: usize, j: usize, k: usize) -> Option<u64> {
        let (ti, ls) = self.seg_loc(i, j, k);
        self.lanes_at(ti, ls).temperature_mk(&self.table)
    }

    /// Replaces the contents of segment `k` of column `(i, j)`, booking the
    /// difference (an authored state, a gameplay edit). Between steps only.
    pub fn set_cell(&mut self, i: usize, j: usize, k: usize, cell: &Cell) {
        self.with_lanes(i, j, k, |l, table| {
            let before = Booked {
                mass: l.cell(table).parts.iter().map(|p| p.mass as i128).sum(),
                energy: l.energy as i128 + l.content_energy(table),
            };
            *l = Lanes::from_cell(cell, table, std::mem::take(&mut l.rems));
            Booked {
                mass: cell.parts.iter().map(|p| p.mass as i128).sum::<i128>() - before.mass,
                energy: l.energy as i128 + l.content_energy(table) - before.energy,
            }
        });
    }

    /// Adds `m` quanta of `id` at `t_mk` to a segment (a source).
    pub fn add_mass(&mut self, i: usize, j: usize, k: usize, id: SubstanceId, m: u128, t_mk: u32) -> Booked {
        self.with_lanes(i, j, k, |l, table| l.add_mass(table, id, m, t_mk))
    }

    /// Removes up to `m` quanta of `id` from a segment with their share of
    /// its sensible energy (a sink).
    pub fn remove_mass(&mut self, i: usize, j: usize, k: usize, id: SubstanceId, m: u128) -> Booked {
        self.with_lanes(i, j, k, |l, table| l.remove_mass(table, id, m))
    }

    /// Adds `de` energy quanta to a segment (negative removes, down to
    /// zero).
    pub fn add_energy(&mut self, i: usize, j: usize, k: usize, de: i128) -> Booked {
        self.with_lanes(i, j, k, |l, _| l.add_energy(de))
    }

    /// Holds a segment at `t_mk` (a boundary temperature).
    pub fn set_temperature(&mut self, i: usize, j: usize, k: usize, t_mk: u32) -> Booked {
        self.with_lanes(i, j, k, |l, table| l.set_temperature(table, t_mk))
    }

    /// Runs `f` on a segment's components and writes them back, booking
    /// what `f` returns and the liquid volume it changed. The tile is
    /// written in the Mixed form and settled again.
    fn with_lanes(&mut self, i: usize, j: usize, k: usize, f: impl FnOnce(&mut Lanes, &Compiled) -> Booked) -> Booked {
        let (ti, ls) = self.seg_loc(i, j, k);
        let (t, level) = (self.tile, self.consts.level);
        let table = self.table.clone();
        let tile = &mut self.tiles[ti];
        to_mixed(tile, t, level);
        let mut l = lanes_of(tile, t, ls, level);
        let v0 = liquid_units(&l, &table);
        let booked = f(&mut l, &table);
        let v1 = liquid_units(&l, &table);
        put_lanes(tile, t, ls, level, &l, &table);
        settle_tile(tile, t, level, &table);
        self.ledger.boundary += v1 - v0;
        self.ledger.mass_boundary += booked.mass;
        self.ledger.energy_boundary += booked.energy;
        booked
    }

    /// The process step (SUBSTANCES.md 6), after the transport has been
    /// applied, on the listed tiles: every segment whose substances key a
    /// process that can run. A Uniform or Heat tile is checked without
    /// being expanded; one whose processes can run is written in the Mixed
    /// form, stepped and settled. A pure function of each segment, so the
    /// order does not matter.
    fn react(&mut self, list: &[u32]) {
        let table = self.table.clone();
        if table.processes.is_empty() {
            return;
        }
        let (t, level) = (self.tile, self.consts.level);
        let d = crate::units::rate_den(&self.consts);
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
                let mut l = lanes_of(tile, t, ls, level);
                if l.is_empty() {
                    continue;
                }
                let before = l.clone();
                let v0 = liquid_units(&l, &table);
                let fx = process::react(&mut l, &table, d);
                if l != before {
                    self.ledger.converted += liquid_units(&l, &table) - v0;
                    self.ledger.mass_boundary += fx.booked.mass;
                    self.ledger.energy_boundary += fx.booked.energy;
                    put_lanes(tile, t, ls, level, &l, &table);
                }
            }
            settle_tile(tile, t, level, &table);
        }
    }

    /// Tiles in each class: (empty, uniform, heat, mixed).
    pub fn class_counts(&self) -> (usize, usize, usize, usize) {
        let mut n = (0, 0, 0, 0);
        for tile in &self.tiles {
            match tile.state.class {
                Class::Empty => n.0 += 1,
                Class::Uniform { .. } => n.1 += 1,
                Class::Heat { .. } => n.2 += 1,
                Class::Mixed => n.3 += 1,
            }
        }
        n
    }

    /// Bytes of component state the tiles hold beyond the kernel's arrays
    /// (one buffer).
    pub fn component_bytes(&self) -> usize {
        self.tiles
            .iter()
            .map(|tile| {
                let c = &tile.state.comp;
                2 * c.pal.len()
                    + 4 * (c.a.len() + c.frac.len() + c.lr.len() + c.er.len())
                    + 8 * (c.rem.len() + c.eps.len() + c.rho.len())
                    + 16 * c.erem.len()
                    + 16 * c.prem.len()
            })
            .sum()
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
                        let t2 = self.tile * self.tile;
                        let (c, r, flux) = if axis == 0 {
                            (st.cx[q], self.link_rem(tile, q, st.rx[q]), st.fx[q])
                        } else {
                            (st.cy[q], self.link_rem(tile, t2 + q, st.ry[q]), st.fy[q])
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
                            r: self.link_rem(tile, 2 * self.tile * self.tile + g, tile.state.gr[g]),
                            flux: tile.state.gf[g].into(),
                        });
                    }
                }
            }
        }
        v
    }

    /// A link's volume remainder (Q30): the kernel's own on a single
    /// substance tile, the liquid lanes' sum on a mixed one (as [`Self::seg`]
    /// sums segment remainders).
    fn link_rem(&self, tile: &Tile, ll: usize, own: i32) -> i64 {
        if tile.state.class != Class::Mixed {
            return own.into();
        }
        let (_, nl_t) = counts(tile, self.tile);
        let c = &tile.state.comp;
        (0..c.pal.len())
            .filter(|&p| self.table.get(c.pal[p]).phase == Phase::Liquid)
            .map(|p| i64::from(c.lr[p * nl_t + ll]))
            .sum()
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

    /// Exact liquid volume in base units: level units times `4^L` plus the
    /// remainders.
    pub fn total(&self) -> i128 {
        let l = 2 * self.consts.level;
        (0..self.tiles.len())
            .map(|ti| {
                let t = &self.tiles[ti];
                let units: i128 = t.state.v.iter().chain(&t.state.gv).map(|&v| i128::from(v)).sum();
                let rems: i128 = if t.state.class == Class::Mixed {
                    let (ns_t, _) = counts(t, self.tile);
                    let c = &t.state.comp;
                    (0..c.pal.len())
                        .filter(|&p| self.table.get(c.pal[p]).phase == Phase::Liquid)
                        .flat_map(|p| c.rem.get(p * ns_t..(p + 1) * ns_t).unwrap_or(&[]))
                        .map(|&r| i128::from(r))
                        .sum()
                } else {
                    t.rem.iter().chain(&t.grem).map(|&r| i128::from(r)).sum()
                };
                (units << l) + rems
            })
            .sum()
    }

    /// A tile's mass and total energy (sensible plus content), in quanta.
    fn tile_totals(&self, ti: usize) -> (i128, i128) {
        let tile = &self.tiles[ti];
        let level = self.consts.level;
        let t2 = self.tile * self.tile;
        let (ns_t, _) = counts(tile, self.tile);
        let units = || -> i128 {
            let v: i128 = tile.state.v.iter().chain(&tile.state.gv).map(|&v| i128::from(v)).sum();
            (v << (2 * level)) + tile.rem.iter().chain(&tile.grem).map(|&r| i128::from(r)).sum::<i128>()
        };
        let v_at = |ls: usize| {
            if ls < t2 {
                tile.state.v[ls]
            } else {
                tile.state.gv[ls - t2]
            }
        };
        let c = &tile.state.comp;
        let sensible = || -> i128 {
            (0..ns_t)
                .map(|ls| energy::join(c.eps[ls], v_at(ls), c.rho[ls], c.erem[ls], level) as i128)
                .sum()
        };
        match tile.state.class {
            Class::Empty => (0, 0),
            Class::Uniform { s, eps } => {
                let sub = self.table.get(s);
                let u = units();
                let m = u * i128::from(sub.mass_per_unit);
                (
                    m,
                    ((u * i128::from(eps)) << energy::EPS_SHIFT) + m * i128::from(sub.energy),
                )
            }
            Class::Heat { s } => {
                let sub = self.table.get(s);
                let m = units() * i128::from(sub.mass_per_unit);
                (m, sensible() + m * i128::from(sub.energy))
            }
            Class::Mixed => {
                let (mut m, mut content) = (0i128, 0i128);
                for (p, &id) in c.pal.iter().enumerate() {
                    let sub = self.table.get(id);
                    let a: i128 = c.a[p * ns_t..(p + 1) * ns_t].iter().map(|&x| i128::from(x)).sum();
                    let r: i128 = c
                        .rem
                        .get(p * ns_t..(p + 1) * ns_t)
                        .unwrap_or(&[])
                        .iter()
                        .map(|&x| i128::from(x))
                        .sum();
                    let f: i128 = c.frac[p * ns_t..(p + 1) * ns_t].iter().map(|&x| i128::from(x)).sum();
                    let lm = ((a << (2 * level)) + r) * i128::from(sub.mass_per_unit) + f;
                    m += lm;
                    content += lm * i128::from(sub.energy);
                }
                (m, sensible() + content)
            }
        }
    }

    /// Exact total mass in quanta.
    pub fn mass(&self) -> i128 {
        (0..self.tiles.len()).map(|ti| self.tile_totals(ti).0).sum()
    }

    /// Exact total energy (sensible plus content) in quanta.
    pub fn energy(&self) -> i128 {
        (0..self.tiles.len()).map(|ti| self.tile_totals(ti).1).sum()
    }

    /// The ledger identities: the liquid volume, the mass and the energy
    /// each equal their initial totals plus what boundaries booked (and,
    /// for the volume, what processes converted).
    pub fn ledger_holds(&self) -> bool {
        let l = &self.ledger;
        let (m, e) = (0..self.tiles.len()).fold((0, 0), |(m, e), ti| {
            let (a, b) = self.tile_totals(ti);
            (m + a, e + b)
        });
        self.total() == l.initial + l.boundary + l.converted
            && m == l.mass_initial + l.mass_boundary
            && e == l.energy_initial + l.energy_boundary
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

    /// FNV-1a over the whole stored state, tile by tile: the class, the
    /// kernel's arrays, the base remainders, and every component array a
    /// class holds (lanes, lane remainders, `eps`, `rho`, `erem`, energy
    /// remainders, process remainders), over the entries in use; then the
    /// ledger. Two sets hash equal exactly when their tiles store the same
    /// integers; the bit-identity gates compare it.
    pub fn state_hash(&self) -> u64 {
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        let mut put = |bytes: &[u8]| {
            for &b in bytes {
                h ^= u64::from(b);
                h = h.wrapping_mul(0x100_0000_01b3);
            }
        };
        let t = self.tile;
        for tile in &self.tiles {
            let st = &tile.state;
            let (ns, nl) = counts(tile, t);
            match st.class {
                Class::Empty => put(&[0]),
                Class::Uniform { s, eps } => {
                    put(&[1]);
                    put(&s.to_le_bytes());
                    put(&eps.to_le_bytes());
                }
                Class::Heat { s } => {
                    put(&[2]);
                    put(&s.to_le_bytes());
                }
                Class::Mixed => put(&[3]),
            }
            for x in st.v.iter().chain(&st.rx).chain(&st.fx).chain(&st.ry).chain(&st.fy) {
                put(&x.to_le_bytes());
            }
            for x in st.gv.iter().chain(&st.gr).chain(&st.gf) {
                put(&x.to_le_bytes());
            }
            for x in st.cx.iter().chain(&st.cy).chain(&st.gc) {
                put(&x.to_le_bytes());
            }
            for x in tile.rem.iter().chain(&tile.grem) {
                put(&x.to_le_bytes());
            }
            let c = &st.comp;
            let energy = |put: &mut dyn FnMut(&[u8])| {
                for i in 0..ns {
                    put(&c.eps[i].to_le_bytes());
                    put(&c.rho[i].to_le_bytes());
                    put(&c.erem[i].to_le_bytes());
                }
                for x in &c.er[..nl] {
                    put(&x.to_le_bytes());
                }
            };
            match st.class {
                Class::Heat { .. } => energy(&mut put),
                Class::Mixed => {
                    let p = c.pal.len();
                    for x in &c.pal {
                        put(&x.to_le_bytes());
                    }
                    for x in &c.a[..p * ns] {
                        put(&x.to_le_bytes());
                    }
                    for x in &c.frac[..p * ns] {
                        put(&x.to_le_bytes());
                    }
                    if self.consts.level > 0 {
                        for x in &c.rem[..p * ns] {
                            put(&x.to_le_bytes());
                        }
                    }
                    for x in &c.lr[..p * nl] {
                        put(&x.to_le_bytes());
                    }
                    energy(&mut put);
                    for &(s, pr, r) in &c.prem {
                        put(&s.to_le_bytes());
                        put(&pr.to_le_bytes());
                        put(&r.to_le_bytes());
                    }
                }
                _ => {}
            }
        }
        let l = &self.ledger;
        for x in [
            l.initial,
            l.boundary,
            l.converted,
            l.mass_initial,
            l.mass_boundary,
            l.energy_initial,
            l.energy_boundary,
        ] {
            put(&x.to_le_bytes());
        }
        put(&self.limited_segments.to_le_bytes());
        put(&self.steps.to_le_bytes());
        h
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
