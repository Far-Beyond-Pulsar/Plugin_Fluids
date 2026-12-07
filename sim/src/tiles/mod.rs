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
//!
//! Modules: `build` (columns into tiles, links, each tile's window graph),
//! `schedule` (the step over a list of tiles, threads, the buffer swap),
//! `step` (one tile's step: dense or component), `window` (the gathered
//! window and its readers), `dense` (the kernel's phases on one liquid),
//! `comp` (the phases on components), `classes` (settling, the Mixed form,
//! the process pass), `edit` (writes between steps) and `read` (reads,
//! totals, snapshots, the state hash).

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
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

mod build;
mod classes;
mod comp;
mod dense;
mod edit;
mod read;
mod schedule;
mod step;
mod window;

use build::WinGraph;
use classes::*;
use comp::*;
use dense::*;
use schedule::Activity;
pub use schedule::Quiesce;
use step::*;
use window::*;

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
#[derive(Clone, Debug, Default, PartialEq, Eq)]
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

/// A tile's mutable state (one of its two buffers). Two buffers are equal
/// exactly when they hold the same integers, so stepping either gives the
/// same result (`schedule`, change detection).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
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
    /// Which tiles the next step visits, and the quiesce policy (KERNEL.md
    /// section 10).
    activity: Activity,
}

/// One listed tile's step: its new state, summary and result.
#[derive(Clone, Debug, Default)]
struct Work {
    ti: u32,
    st: TileState,
    sum: TileSummary,
    res: TileResult,
    /// The step changed the tile's state or booked something.
    changed: bool,
}
