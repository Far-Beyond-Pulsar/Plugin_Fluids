//! The graph kernel: nodes that hold amounts, links that carry discharge
//! between them (GRAPH.md sections 3 to 8).
//!
//! A node has a storage relation (`storage.rs`): a tank, a lake basin, an
//! ocean basin, a river reach. A link has geometry (floor, ceiling, width,
//! length, Manning's n, an opening gameplay sets) and one state: its
//! discharge `q` in amount units a base step (Q32) and a flux remainder.
//! The law is the local inertial formulation (Bates, Horritt and Fewtrell
//! 2010), momentum with gravity and semi-implicit friction and no advection,
//! with the critical-flow cap on free-surface links and the outflow limiter.
//!
//! Each link steps at its own rate, a power of two of the base step. A base
//! step visits only the links due then: every phase is a pure function of
//! the state before the step, and every reduction is an integer sum, so the
//! visiting order and the thread count change no bit.
//!
//! A node holds what a column segment holds (GRAPH.md section 2a): the mass
//! of each substance and the sensible energy, a [`Cell`]. Its contents are
//! the one authority; the amount its relation reads (the volume of its
//! liquid parts) and whether it is one liquid at one energy a unit are
//! derived from them, cached, and written only with them. Links carry
//! amounts only: they move fluid between nodes of one liquid at one energy
//! a unit and refuse any other pair (section 4a).

use crate::cell::{Booked, Cell, Part};
use crate::energy;
use crate::handover::{add_contents, split_contents};
use crate::lanes::Lanes;
use crate::scaled::{Scaled, mul_div_floor};
use crate::storage::{LEVEL_SHIFT, Storage, TRANSIT_SHIFT};
use crate::substance::{self, Compiled, SubstanceId};
use crate::tiles::{Fluid, Ledger};
use crate::units::TICKS_PER_SECOND;
use std::collections::BTreeMap;
use std::fmt;
use std::ops::{Add, Div, Mul};
use std::sync::Arc;

/// Fraction bits of a discharge (amount units a base step).
pub const Q_SHIFT: u32 = 32;
/// A link's opening when fully open (Q16).
pub const FULL_OPENING: u32 = 1 << 16;
/// A link's ceiling when it has none.
pub const NO_CEILING: i32 = i32::MAX;
/// Not scheduled.
pub const UNSCHEDULED: u64 = u64::MAX;
/// The rest head (Q16 delta): one height quantum. Heads closer than this
/// are level to every reader of the water (columns, surfaces, queries), and
/// below it quadratic friction decays only as `1/t` (section 6, "Rest").
pub const REST_HEAD: i64 = 1 << LEVEL_SHIFT;

const G_NUM: u128 = 980_665;
const G_DEN: u128 = 100_000;

/// How the graph's time is cut.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GraphSpec {
    /// The base step is the 1/60 s tick over `2^substep_shift`.
    pub substep_shift: u32,
    /// The slowest rate: a link steps at most every `2^max_rate` base steps.
    pub max_rate: u8,
}

impl Default for GraphSpec {
    fn default() -> Self {
        Self {
            substep_shift: 0,
            max_rate: 24,
        }
    }
}

/// A level (Q16 delta) as an integer function of the base step: a tide, a
/// river stage, a scripted flood. The crate ships no model; the caller
/// gives the function.
#[derive(Clone)]
pub struct LevelFn(pub Arc<dyn Fn(u64) -> i64 + Send + Sync>);

impl fmt::Debug for LevelFn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("LevelFn")
    }
}

/// A node whose contents a definition sets, not the graph's step (GRAPH.md
/// section 2a). Both kinds hold the node at a target and book the
/// difference in the ledger as a reservoir, at the node's composition and
/// temperature; they differ in where the target comes from.
#[derive(Clone, Debug)]
pub enum Kinematic {
    /// Held at the contents it was built with: after every step that
    /// changed it they are restored (a sea, a reservoir at a fixed level).
    Held,
    /// Its level follows a function of the base step: after every base step
    /// its amount is the amount below `f(now)` (`Storage::volume_floor`), of
    /// its own liquid at its own energy a unit (the graph's fill when it is
    /// empty). Costs one evaluation a base step.
    Level(LevelFn),
}

/// What a node starts with.
#[derive(Clone, Debug)]
pub enum Contents {
    /// This many units (2^-18 m^3) of the graph's fill at its temperature.
    Fill(i128),
    /// Any contents: masses by substance and the sensible energy.
    Cell(Cell),
}

#[derive(Clone, Debug)]
pub struct NodeSpec {
    pub storage: Storage,
    pub contents: Contents,
    /// Width (delta) of the channel water approaches a link through, for
    /// the approach velocity head; 0 for a pool (a lake, a tank).
    pub approach_width: i64,
    /// `None`: dynamic (links, sources, edits and hand-overs change it). A
    /// dynamic node nothing changes is static: its links rest and it costs
    /// no step.
    pub kinematic: Option<Kinematic>,
}

impl NodeSpec {
    /// `amount` units of the graph's fill.
    pub fn new(storage: Storage, amount: i128) -> Self {
        Self::with_contents(storage, Contents::Fill(amount))
    }

    pub fn with_contents(storage: Storage, contents: Contents) -> Self {
        Self {
            storage,
            contents,
            approach_width: 0,
            kinematic: None,
        }
    }
}

/// What a node holds, as links and definitions need it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NodeFluid {
    /// Nothing: no mass and no energy.
    #[default]
    Empty,
    /// One liquid, a whole number of units, at `eps` `2^16` energy quanta
    /// a unit (a tile's `Uniform` class): `F` units move `F mass_per_unit`
    /// mass quanta and `F eps 2^16` energy quanta, exactly.
    One { s: SubstanceId, eps: u64 },
    /// Anything else: several substances, a carried one, mass under a unit,
    /// or energy that is not a whole number of quanta a unit.
    Mixed,
}

/// The definition a node is held to.
#[derive(Clone, Debug)]
enum Hold {
    Held(Cell),
    Level(LevelFn),
}

/// The panic of a link that would move fluid between nodes whose contents
/// differ (GRAPH.md section 4a).
const REFUSED: &str = "a graph link carries amounts only";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LinkSpec {
    pub a: u32,
    pub b: u32,
    /// Sill or invert (delta). Raised to both nodes' bottoms if below them.
    pub floor: i32,
    /// Soffit (delta) of a closed opening (a pipe, a door, a culvert).
    pub ceiling: Option<i32>,
    /// Width (delta).
    pub width: i64,
    /// Length (delta) between the nodes' centres.
    pub length: i64,
    /// Manning's n in Q16 s/m^(1/3); 0 for none.
    pub manning: u32,
    /// Q16 share of the width that is open (a valve, a gate).
    pub opening: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GraphStats {
    pub base_steps: u64,
    pub link_steps: u64,
    /// Node visits of the steps' phases (each node a due link touches,
    /// once a step).
    pub node_steps: u64,
    /// Node-steps on which the outflow limiter scaled a node's fluxes.
    pub limited: u64,
    /// Link-steps whose gravity was capped to the finest rate's budget.
    pub stiff: u64,
    /// Link-steps whose discharge the critical-flow cap bounded.
    pub critical: u64,
    /// Link-steps that came to rest by the static rule.
    pub stopped: u64,
}

/// A boundary source: adds (or, negative, drains) `rate` units a base step
/// (Q32), delivered every `2^period_shift` base steps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Source {
    pub node: u32,
    pub rate: i128,
    pub period_shift: u8,
    pub acc: i128,
    pub next: u64,
    pub delivered: i128,
}

/// How a step visits its items. Every schedule gives the same bits.
#[derive(Clone, Copy, Debug)]
pub enum GraphSchedule {
    Sequential,
    /// Items in an order shuffled by this seed, different every step.
    Shuffled(u64),
    /// Items split into this many contiguous ranges, one thread each.
    Threads(usize),
}

/// One link's result of phase B.
#[derive(Clone, Copy, Debug, Default)]
struct Law {
    q: i128,
    f: i128,
    r: i64,
    rate: u8,
    deliver: u8,
    stiff: bool,
    critical: bool,
    stopped: bool,
}

/// The phases of a base step (`Graph::work`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Mark,
    Levels,
    Laws,
    Outs,
    Limits,
    Apply,
    Links,
    Nodes,
    Wake,
    Done,
}

/// A base step in progress.
#[derive(Clone, Debug)]
struct Pending {
    k: u64,
    bucket: Vec<u32>,
    touched: Vec<u32>,
    sources_due: bool,
    schedule: GraphSchedule,
    phase: Phase,
    /// Items of the current phase done.
    i: usize,
    laws: Vec<Law>,
    lims: Vec<(i128, bool)>,
    /// Each touched node's new amount and what it holds after the apply.
    newv: Vec<(i128, NodeFluid)>,
    changed: Vec<u32>,
    limited: u64,
}

#[derive(Clone, Debug, Default)]
struct Scratch {
    eta: Vec<i64>,
    node_mark: Vec<u64>,
    link_mark: Vec<u64>,
    raw: Vec<i128>,
    out: Vec<i128>,
    lim: Vec<i128>,
}

#[derive(Clone, Debug)]
pub struct Graph {
    pub spec: GraphSpec,
    /// Base steps taken.
    pub now: u64,
    /// The substance table and the fill (`Contents::Fill`, sources and
    /// edits into an empty node): its substance and energy a unit.
    table: Arc<Compiled>,
    fill: (SubstanceId, u64),
    // Nodes.
    pub storage: Vec<Storage>,
    /// What each node holds: the authority. `amount` and `fluid` are
    /// derived from it and written only with it (`set_contents`, `shift`).
    contents: Vec<Cell>,
    /// The volume of the liquid parts in units, as a tile derives a
    /// segment's (`Lanes::liquid_units`).
    amount: Vec<i128>,
    fluid: Vec<NodeFluid>,
    /// The node's fluid is in the columns of its region (`handover`): it
    /// holds nothing and its links rest.
    materialised: Vec<bool>,
    /// The definition a node is held to; boxed, so a dynamic node pays one
    /// pointer.
    hold: Vec<Option<Box<Hold>>>,
    /// Nodes whose level follows a function, evaluated every base step.
    level_nodes: Vec<u32>,
    pub approach_width: Vec<i64>,
    pub node_alive: Vec<bool>,
    /// Links of a node, each `link << 1 | side` (side 1: the node is `b`).
    pub node_links: Vec<Vec<u32>>,
    // Links.
    pub link_a: Vec<u32>,
    pub link_b: Vec<u32>,
    pub floor: Vec<i32>,
    pub ceiling: Vec<i32>,
    pub width: Vec<i64>,
    pub length: Vec<i64>,
    pub manning: Vec<u32>,
    pub opening: Vec<u32>,
    pub link_alive: Vec<bool>,
    /// Discharge, amount units a base step, Q32, positive from `a` to `b`.
    pub q: Vec<i128>,
    /// Flux remainder, Q32: the fraction of a unit the exact flux has moved
    /// beyond the integer delivered.
    pub r: Vec<i64>,
    /// Rate: the link's law (its discharge) steps every `2^rate` base
    /// steps.
    pub rate: Vec<u8>,
    /// Delivery rate: the link moves water every `2^deliver` base steps,
    /// `deliver <= rate`, at the discharge of its last law step: the finest
    /// rate of the moving links that share a node with it (section 5,
    /// "Delivery").
    pub deliver: Vec<u8>,
    /// Base step of the link's next step, or `UNSCHEDULED` (at rest).
    pub next: Vec<u64>,
    /// Gravity coefficient: `dq = 2^rate gravity h dEta` (Q16 heights).
    gravity: Vec<Scaled>,
    /// Stability budget: the smaller share of plan area (units per delta)
    /// of the link's two nodes at or above its floor (section 5).
    budget: Vec<Scaled>,
    calendar: BTreeMap<u64, Vec<u32>>,
    pub sources: Vec<Source>,
    /// Volume, mass and energy (sensible plus content) at construction and
    /// what boundaries (sources, reservoirs, edits, hand-overs) booked; the
    /// tile set's type, so a world's ledger is the two summed.
    pub ledger: Ledger,
    pub stats: GraphStats,
    consts: Consts,
    scratch: Scratch,
    pending: Option<Pending>,
}

/// Constants of the law that depend only on the base step.
#[derive(Clone, Copy, Debug)]
struct Consts {
    /// `g 2^-10 / (3600 4^S)`: gravity per (width / length).
    grav: Scaled,
    /// `2^25 3600 4^S / g`: the rate test (section 5).
    rate: Scaled,
    /// `g 2^-40`: friction.
    phi: Scaled,
    /// `sqrt(g) 2^-9 / (60 2^S)`: the critical cap.
    crit: Scaled,
    /// `(60 2^S 2^-6)^2 2^30 / (2 g)`: velocity head from discharge.
    vhead: Scaled,
}

impl Consts {
    fn new(s: u32) -> Self {
        let g = Scaled::ratio(G_NUM, G_DEN);
        let tps = u128::from(TICKS_PER_SECOND);
        let base = Scaled::from_u128(tps << s); // base steps a second
        let base2 = base.mul(base);
        Self {
            grav: g.mul(Scaled::pow2(-10)).div(base2),
            rate: Scaled::pow2(25).mul(base2).div(g),
            phi: g.mul(Scaled::pow2(-40)),
            crit: g.sqrt().mul(Scaled::pow2(-9)).div(base),
            vhead: base
                .mul(Scaled::pow2(-6))
                .mul(base.mul(Scaled::pow2(-6)))
                .mul(Scaled::pow2(30))
                .div(g.mul(Scaled::from_u128(2))),
        }
    }
}

fn signed(neg: bool, mag: u128) -> i128 {
    let m = mag.min(i128::MAX as u128) as i128;
    if neg { -m } else { m }
}

/// Runs `f` over `items`, in the schedule's way; the result is aligned with
/// `items`.
/// Items a worker thread takes at least (see `par_map`).
const MIN_PER_WORKER: usize = 512;

fn par_map<T: Send + Default + Clone, F: Fn(u32) -> T + Sync>(items: &[u32], threads: usize, f: F) -> Vec<T> {
    let mut out = vec![T::default(); items.len()];
    // A worker costs a thread spawn (tens of microseconds) against a law's
    // fraction of a microsecond: one worker per `MIN_PER_WORKER` items.
    let threads = threads.min(items.len() / MIN_PER_WORKER).max(1);
    if threads > 1 {
        let chunk = items.len().div_ceil(threads);
        let f = &f;
        std::thread::scope(|s| {
            for (part, its) in out.chunks_mut(chunk).zip(items.chunks(chunk)) {
                // The laws recurse nowhere: a small stack keeps the commit
                // charge of short-lived workers low.
                std::thread::Builder::new()
                    .stack_size(256 << 10)
                    .spawn_scoped(s, move || {
                        for (o, &i) in part.iter_mut().zip(its) {
                            *o = f(i);
                        }
                    })
                    .expect("spawn a graph worker");
            }
        });
    } else {
        for (o, &i) in out.iter_mut().zip(items) {
            *o = f(i);
        }
    }
    out
}

/// A deterministic shuffle.
fn shuffle(v: &mut [u32], seed: u64) {
    let mut s = seed | 1;
    for i in (1..v.len()).rev() {
        s = s
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        v.swap(i, (s >> 33) as usize % (i + 1));
    }
}

impl Graph {
    /// A graph of `nodes` joined by `links`; `fluid` gives the substance
    /// table and the fill. Refuses a link between nodes whose contents
    /// differ (section 4a).
    pub fn new(spec: GraphSpec, fluid: &Fluid, nodes: Vec<NodeSpec>, links: &[LinkSpec]) -> Self {
        assert!(spec.substep_shift <= 16 && spec.max_rate <= 40);
        let fill = fluid.table.get(fluid.fill);
        assert!(fill.phase == substance::Phase::Liquid, "a graph's fill is a liquid");
        let mut g = Self {
            spec,
            now: 0,
            table: fluid.table.clone(),
            fill: (fluid.fill, energy::eps_at(fill, fluid.temperature_mk)),
            storage: vec![],
            contents: vec![],
            amount: vec![],
            fluid: vec![],
            materialised: vec![],
            hold: vec![],
            level_nodes: vec![],
            approach_width: vec![],
            node_alive: vec![],
            node_links: vec![],
            link_a: vec![],
            link_b: vec![],
            floor: vec![],
            ceiling: vec![],
            width: vec![],
            length: vec![],
            manning: vec![],
            opening: vec![],
            link_alive: vec![],
            q: vec![],
            r: vec![],
            rate: vec![],
            deliver: vec![],
            next: vec![],
            gravity: vec![],
            budget: vec![],
            calendar: BTreeMap::new(),
            sources: vec![],
            ledger: Ledger::default(),
            stats: GraphStats::default(),
            consts: Consts::new(spec.substep_shift),
            scratch: Scratch::default(),
            pending: None,
        };
        for n in nodes {
            g.push_node(n);
        }
        for l in links {
            g.push_link(*l);
        }
        for l in 0..g.link_a.len() {
            g.refresh_budget(l);
        }
        g.ledger.initial = g.total();
        g.ledger.mass_initial = g.mass();
        g.ledger.energy_initial = g.energy();
        g.wake_all();
        g
    }

    /// Adds a node as specified. A node whose level follows a function
    /// starts at the amount below its level at the current base step.
    fn push_node(&mut self, n: NodeSpec) -> u32 {
        assert!(!n.storage.is_empty(), "a node needs a region");
        let cell = match n.contents {
            Contents::Fill(a) => self.fill_cell(a),
            Contents::Cell(c) => {
                assert!(
                    c.parts.windows(2).all(|w| w[0].id < w[1].id) && c.parts.iter().all(|p| p.mass > 0),
                    "a node's parts ascend by substance and none is empty"
                );
                c
            }
        };
        let id = self.storage.len() as u32;
        self.storage.push(n.storage);
        self.contents.push(Cell::default());
        self.amount.push(0);
        self.fluid.push(NodeFluid::Empty);
        self.materialised.push(false);
        self.set_contents(id as usize, cell);
        self.hold.push(match n.kinematic {
            None => None,
            Some(Kinematic::Held) => Some(Box::new(Hold::Held(self.contents[id as usize].clone()))),
            Some(Kinematic::Level(f)) => {
                self.level_nodes.push(id);
                Some(Box::new(Hold::Level(f)))
            }
        });
        self.approach_width.push(n.approach_width);
        self.node_alive.push(true);
        self.node_links.push(vec![]);
        if let Some(Hold::Level(f)) = self.hold[id as usize].as_deref() {
            let target = self.storage[id as usize].volume_floor((f.0)(self.now));
            let d = target - self.amount[id as usize];
            let (s, eps) = self.one_or_fill(id as usize, "a kinematic node");
            self.shift(id as usize, d, s, eps);
        }
        id
    }

    // ---------------------------------------------------------------
    // Contents (section 2a). Every write of a node's contents goes through
    // `set_contents` or `shift`, which derive the amount and the fluid with
    // them, so neither can be set on its own.

    /// `a` units of the fill.
    fn fill_cell(&self, a: i128) -> Cell {
        assert!(a >= 0, "a negative amount");
        let (s, eps) = self.fill;
        let a = a as u128;
        Cell {
            parts: if a > 0 {
                vec![Part {
                    id: s,
                    mass: a * u128::from(self.table.get(s).mass_per_unit),
                }]
            } else {
                vec![]
            },
            energy: (a * u128::from(eps)) << energy::EPS_SHIFT,
        }
    }

    /// The amount (liquid units, as a tile derives a segment's volume) and
    /// the fluid of contents `c`.
    fn derive(&self, c: &Cell) -> (i128, NodeFluid) {
        let t = &*self.table;
        let v = Lanes::from_cell(c, t, vec![]).liquid_units(t);
        let fluid = match &c.parts[..] {
            [] if c.energy == 0 => NodeFluid::Empty,
            [p] if t.get(p.id).phase == substance::Phase::Liquid
                && p.mass.is_multiple_of(u128::from(t.get(p.id).mass_per_unit)) =>
            {
                let per = (v as u128) << energy::EPS_SHIFT;
                match u64::try_from(c.energy / per) {
                    Ok(eps) if c.energy.is_multiple_of(per) => NodeFluid::One { s: p.id, eps },
                    _ => NodeFluid::Mixed,
                }
            }
            _ => NodeFluid::Mixed,
        };
        (v, fluid)
    }

    /// Replaces node `n`'s contents, deriving its amount and fluid.
    fn set_contents(&mut self, n: usize, c: Cell) {
        (self.amount[n], self.fluid[n]) = self.derive(&c);
        self.contents[n] = c;
    }

    /// Adds `d` units (negative: removes) of liquid `s` at `eps` to node
    /// `n`, which is empty or holds that fluid; returns what it booked
    /// (mass, and energy with the content energy).
    fn shift(&mut self, n: usize, d: i128, s: SubstanceId, eps: u64) -> Booked {
        if d == 0 {
            return Booked::default();
        }
        debug_assert!(matches!(self.fluid[n], NodeFluid::Empty) || self.fluid[n] == NodeFluid::One { s, eps });
        let sub = self.table.get(s);
        let dm = d * i128::from(sub.mass_per_unit);
        let de = (d * i128::from(eps)) << energy::EPS_SHIFT;
        let c = &mut self.contents[n];
        match c.parts.binary_search_by_key(&s, |p| p.id) {
            Ok(i) => {
                let m = c.parts[i].mass as i128 + dm;
                assert!(m >= 0, "a node gave more than it held");
                if m == 0 {
                    c.parts.remove(i);
                } else {
                    c.parts[i].mass = m as u128;
                }
            }
            Err(i) => {
                assert!(dm > 0, "a node gave more than it held");
                c.parts.insert(
                    i,
                    Part {
                        id: s,
                        mass: dm as u128,
                    },
                );
            }
        }
        c.energy = u128::try_from(c.energy as i128 + de).expect("a node's energy below zero");
        self.amount[n] += d;
        self.fluid[n] = if self.amount[n] == 0 {
            NodeFluid::Empty
        } else {
            NodeFluid::One { s, eps }
        };
        debug_assert_eq!(self.derive(&self.contents[n]), (self.amount[n], self.fluid[n]));
        Booked {
            mass: dm,
            energy: de + dm * i128::from(sub.energy),
        }
    }

    /// The liquid and energy a unit a node gives or takes amounts of: its
    /// own when it is one liquid, the fill when it is empty. Refuses a
    /// node with other contents, naming `what` needs it.
    fn one_or_fill(&self, n: usize, what: &str) -> (SubstanceId, u64) {
        match self.fluid[n] {
            NodeFluid::Empty => self.fill,
            NodeFluid::One { s, eps } => (s, eps),
            NodeFluid::Mixed => {
                panic!("{what} moves amounts of one liquid at one energy a unit; node {n} holds other contents")
            }
        }
    }

    /// Volume, mass and energy (sensible plus content) of contents `c`.
    pub fn cell_totals(&self, c: &Cell) -> (i128, Booked) {
        (self.derive(c).0, self.mass_energy(c))
    }

    /// Mass, and energy with content, of contents `c`.
    fn mass_energy(&self, c: &Cell) -> Booked {
        let t = &*self.table;
        let mass: i128 = c.parts.iter().map(|p| p.mass as i128).sum();
        let content: i128 = c
            .parts
            .iter()
            .map(|p| p.mass as i128 * i128::from(t.get(p.id).energy))
            .sum();
        Booked {
            mass,
            energy: c.energy as i128 + content,
        }
    }

    /// Books a change of volume `v` and `b` at the boundary.
    fn book(&mut self, v: i128, b: Booked) {
        self.ledger.boundary += v;
        self.ledger.mass_boundary += b.mass;
        self.ledger.energy_boundary += b.energy;
    }

    /// Restores a held node to its definition's contents, booking the
    /// difference.
    fn restore(&mut self, n: usize) {
        let Some(Hold::Held(c0)) = self.hold[n].as_deref() else {
            return;
        };
        if *c0 == self.contents[n] {
            return;
        }
        let (b1, b0) = (self.mass_energy(c0), self.mass_energy(&self.contents[n]));
        let c0 = c0.clone();
        let v0 = self.amount[n];
        self.set_contents(n, c0);
        self.book(
            self.amount[n] - v0,
            Booked {
                mass: b1.mass - b0.mass,
                energy: b1.energy - b0.energy,
            },
        );
    }

    /// Sets every node whose level follows a function to the amount below
    /// its level at base step `now`, booking the change at its own fluid.
    fn apply_levels(&mut self) {
        for i in 0..self.level_nodes.len() {
            let n = self.level_nodes[i] as usize;
            if !self.node_alive[n] {
                continue;
            }
            let Some(Hold::Level(f)) = self.hold[n].as_deref() else {
                unreachable!()
            };
            let target = self.storage[n].volume_floor((f.0)(self.now));
            let d = target - self.amount[n];
            if d != 0 {
                let (s, eps) = self.one_or_fill(n, "a kinematic node");
                let b = self.shift(n, d, s, eps);
                self.book(d, b);
                self.wake_node(n, self.now);
            }
        }
    }

    /// The table the graph's contents are counted in.
    pub fn table(&self) -> &Arc<Compiled> {
        &self.table
    }

    /// Node `n`'s contents.
    pub fn contents(&self, n: usize) -> &Cell {
        &self.contents[n]
    }

    /// Node `n`'s amount: the volume of its liquid parts in units.
    pub fn amount(&self, n: usize) -> i128 {
        self.amount[n]
    }

    /// Every node's amount.
    pub fn amounts(&self) -> &[i128] {
        &self.amount
    }

    /// What node `n` holds, as links see it.
    pub fn fluid(&self, n: usize) -> NodeFluid {
        self.fluid[n]
    }

    /// Whether node `n`'s fluid is in the columns of its region.
    pub fn is_materialised(&self, n: usize) -> bool {
        self.materialised[n]
    }

    /// Whether two nodes' contents may share a link: both one liquid at
    /// the same energy a unit, or either empty.
    fn compatible(a: NodeFluid, b: NodeFluid) -> bool {
        match (a, b) {
            (NodeFluid::Mixed, _) | (_, NodeFluid::Mixed) => false,
            (NodeFluid::One { .. }, NodeFluid::One { .. }) => a == b,
            _ => true,
        }
    }

    fn refuse(&self, l: usize) -> ! {
        let (a, b) = (self.link_a[l] as usize, self.link_b[l] as usize);
        panic!(
            "{REFUSED}: link {l} joins nodes {a} ({:?}) and {b} ({:?}), whose contents differ (substance, mixture or energy a unit); links move components from f3",
            self.fluid[a], self.fluid[b]
        )
    }

    fn push_link(&mut self, s: LinkSpec) -> u32 {
        let (a, b) = (s.a as usize, s.b as usize);
        assert!(a != b && self.node_alive[a] && self.node_alive[b]);
        assert!(s.width > 0 && s.length > 0 && s.opening <= FULL_OPENING);
        let bottom = self.storage[a].bottom().unwrap().max(self.storage[b].bottom().unwrap());
        let floor = s.floor.max(bottom);
        // A link into a closed body opens below its crown.
        let mut ceiling = s.ceiling.unwrap_or(NO_CEILING);
        for n in [a, b] {
            if let Some(c) = self.storage[n].crown() {
                ceiling = ceiling.min(c.z);
            }
        }
        assert!(ceiling > floor, "a link's opening must have height");
        let id = self.link_a.len() as u32;
        if !Self::compatible(self.fluid[a], self.fluid[b]) {
            panic!(
                "{REFUSED}: a link between nodes {a} ({:?}) and {b} ({:?}), whose contents differ (substance, mixture or energy a unit), is refused; links move components from f3",
                self.fluid[a], self.fluid[b]
            );
        }
        self.link_a.push(s.a);
        self.link_b.push(s.b);
        self.floor.push(floor);
        self.ceiling.push(ceiling);
        self.width.push(s.width);
        self.length.push(s.length);
        self.manning.push(s.manning);
        self.opening.push(s.opening);
        self.link_alive.push(true);
        self.q.push(0);
        self.r.push(0);
        self.rate.push(0);
        self.deliver.push(0);
        self.next.push(UNSCHEDULED);
        self.gravity.push(Scaled::ZERO);
        self.budget.push(Scaled::ZERO);
        self.node_links[a].push(id << 1);
        self.node_links[b].push(id << 1 | 1);
        self.refresh_gravity(id as usize);
        id
    }

    fn refresh_gravity(&mut self, l: usize) {
        self.gravity[l] = self
            .w_eff(l)
            .div(Scaled::from_i(i128::from(self.length[l])))
            .mul(self.consts.grav);
    }

    /// The node's share of plan area at or above the link's floor.
    fn share(&self, n: usize, l: usize) -> Scaled {
        let deg = self.node_links[n].len().max(1) as u128;
        self.storage[n].min_area_from(self.floor[l]).div(Scaled::from_u128(deg))
    }

    fn refresh_budget(&mut self, l: usize) {
        let (a, b) = (self.link_a[l] as usize, self.link_b[l] as usize);
        self.budget[l] = self.share(a, l).min(self.share(b, l));
    }

    fn refresh_node(&mut self, n: usize) {
        for i in 0..self.node_links[n].len() {
            let l = (self.node_links[n][i] >> 1) as usize;
            self.refresh_budget(l);
        }
    }

    /// Effective width (delta) of a link: width times opening.
    fn w_eff(&self, l: usize) -> Scaled {
        Scaled::from_i(i128::from(self.width[l]))
            .mul(Scaled::from_u128(u128::from(self.opening[l])))
            .mul(Scaled::pow2(-16))
    }

    pub fn n_nodes(&self) -> usize {
        self.storage.len()
    }

    pub fn n_links(&self) -> usize {
        self.link_a.len()
    }

    /// Exact total amount (liquid volume, units).
    pub fn total(&self) -> i128 {
        self.amount
            .iter()
            .zip(&self.node_alive)
            .filter(|p| *p.1)
            .map(|p| *p.0)
            .sum()
    }

    /// The live nodes' contents' totals: mass, and energy with content.
    fn totals(&self) -> Booked {
        let mut b = Booked::default();
        for (c, &alive) in self.contents.iter().zip(&self.node_alive) {
            if alive {
                b += self.mass_energy(c);
            }
        }
        b
    }

    /// Exact total mass in quanta.
    pub fn mass(&self) -> i128 {
        self.totals().mass
    }

    /// Exact total energy (sensible plus content) in quanta.
    pub fn energy(&self) -> i128 {
        self.totals().energy
    }

    /// The ledger identities: volume, mass and energy each equal their
    /// initial totals plus what boundaries booked.
    pub fn ledger_holds(&self) -> bool {
        let l = &self.ledger;
        let b = self.totals();
        self.total() == l.initial + l.boundary
            && b.mass == l.mass_initial + l.mass_boundary
            && b.energy == l.energy_initial + l.energy_boundary
    }

    /// The base step's length as `1 / (60 2^S)` s: base steps a second.
    pub fn base_steps_per_second(&self) -> u64 {
        u64::from(TICKS_PER_SECOND) << self.spec.substep_shift
    }

    /// A discharge of `num / den` m^3/s as amount units a base step, Q32.
    pub fn discharge(&self, num: u128, den: u128) -> i128 {
        // m^3/s * 2^18 units/m^3 / (60 2^S) * 2^32.
        (Scaled::ratio(num, den)
            .mul(Scaled::pow2(50))
            .div(Scaled::from_u128(u128::from(self.base_steps_per_second()))))
        .trunc() as i128
    }

    /// Level of a node (Q16 delta).
    pub fn level(&self, n: usize) -> i64 {
        self.storage[n].level(self.amount[n])
    }

    /// Links that are scheduled (moving, or woken by a change).
    pub fn awake(&self) -> usize {
        self.next
            .iter()
            .zip(&self.link_alive)
            .filter(|p| *p.1 && *p.0 != UNSCHEDULED)
            .count()
    }

    /// Bytes the graph holds a node and a link, on average (state, geometry,
    /// adjacency, relations; scratch excluded).
    pub fn bytes(&self) -> (usize, usize) {
        let n = self.storage.len().max(1);
        let l = self.link_a.len().max(1);
        use std::mem::size_of;
        // Contents (a part list and the energy), the derived amount and
        // fluid, the hold, the flags and the approach width.
        let fixed = size_of::<Cell>()
            + size_of::<i128>()
            + size_of::<NodeFluid>()
            + size_of::<Option<Box<Hold>>>()
            + size_of::<i64>()
            + 2;
        let node: usize = self.storage.iter().map(|s| s.bytes()).sum::<usize>()
            + self.node_links.iter().map(|v| 24 + 4 * v.capacity()).sum::<usize>()
            + self
                .contents
                .iter()
                .map(|c| size_of::<Part>() * c.parts.capacity())
                .sum::<usize>()
            + self
                .hold
                .iter()
                .flatten()
                .map(|h| {
                    size_of::<Hold>()
                        + match &**h {
                            Hold::Held(c) => size_of::<Part>() * c.parts.capacity(),
                            Hold::Level(_) => 0,
                        }
                })
                .sum::<usize>()
            + n * fixed;
        let link = l * (4 * 2 + 4 * 2 + 8 * 2 + 4 * 2 + 1 + 16 + 8 + 1 + 1 + 8 + 16 * 2)
            + self.calendar.values().map(|v| 8 * v.capacity()).sum::<usize>();
        (node / n, link / l)
    }

    // ---------------------------------------------------------------
    // Scheduling.

    /// Schedules link `l` at the first base step at or after `t0` that is a
    /// multiple of `2^rate`. Every link of a rate steps at the same base
    /// steps and the rates nest (section 5, "Synchronous rates").
    fn schedule(&mut self, l: usize, t0: u64) {
        let p = 1u64 << self.deliver[l];
        let t = t0.next_multiple_of(p);
        self.next[l] = t;
        self.calendar.entry(t).or_default().push(l as u32);
    }

    /// Wakes resting link `l` from base step `t0` at the rate the current
    /// levels need, so an oscillation starts at its stable step instead of
    /// ramping up to it (section 5, "Waking").
    /// A link with a materialised end rests until the node is folded back
    /// (its water is in columns; step 3c links columns and nodes).
    fn wake(&mut self, l: usize, t0: u64) {
        let (a, b) = (self.link_a[l] as usize, self.link_b[l] as usize);
        if self.materialised[a] || self.materialised[b] {
            return;
        }
        if self.q[l] == 0 && self.r[l] == 0 {
            let (ea, eb) = (
                self.storage[a].level(self.amount[a]),
                self.storage[b].level(self.amount[b]),
            );
            if let Some(hq) = self.head(l, ea, eb) {
                self.rate[l] = self.graded(l, self.need_rate(l, hq).0);
            }
            // A resting link's first step is a law step.
            self.deliver[l] = self.rate[l];
        }
        self.schedule(l, t0);
    }

    /// The finest rate among the moving links that share a node with `l`.
    /// A link is moving when it carries discharge or a remainder; a link
    /// just woken is not, so this reads only state committed before a step
    /// and the result does not depend on the order links are woken.
    fn neighbour_rate(&self, l: usize) -> Option<u8> {
        let mut out: Option<u8> = None;
        for n in [self.link_a[l] as usize, self.link_b[l] as usize] {
            for &e in &self.node_links[n] {
                let m = (e >> 1) as usize;
                if m != l && self.link_alive[m] && (self.q[m] != 0 || self.r[m] != 0) {
                    out = Some(out.map_or(self.rate[m], |r| r.min(self.rate[m])));
                }
            }
        }
        out
    }

    /// Rate grading (section 5): a link steps at most one level coarser
    /// than the finest moving link that shares a node with it.
    fn graded(&self, l: usize, need: u8) -> u8 {
        self.neighbour_rate(l).map_or(need, |r| need.min(r + 1))
    }

    /// Wakes the resting links of node `n` from base step `t0`.
    fn wake_node(&mut self, n: usize, t0: u64) {
        for i in 0..self.node_links[n].len() {
            let l = (self.node_links[n][i] >> 1) as usize;
            if self.link_alive[l] && self.next[l] == UNSCHEDULED && self.opening[l] > 0 {
                self.wake(l, t0);
            }
        }
    }

    /// Wakes every link (a fresh graph, or a test that wants every link
    /// evaluated).
    pub fn wake_all(&mut self) {
        self.idle();
        let t = self.now;
        for l in 0..self.link_a.len() {
            if self.link_alive[l] && self.next[l] == UNSCHEDULED && self.opening[l] > 0 {
                self.wake(l, t);
            }
        }
    }

    /// The water depth over link `l`'s floor (Q16 delta, capped at its
    /// ceiling) for end levels `ea`, `eb`: the hydrostatic reconstruction's
    /// head. `None` when the opening is dry.
    fn head(&self, l: usize, ea: i64, eb: i64) -> Option<i64> {
        let zf = i64::from(self.floor[l]) << LEVEL_SHIFT;
        let zc = if self.ceiling[l] == NO_CEILING {
            i64::MAX
        } else {
            i64::from(self.ceiling[l]) << LEVEL_SHIFT
        };
        let hq = ea.max(eb).max(zf).min(zc) - zf;
        (hq > 0).then_some(hq)
    }

    /// Rate (section 5): the slowest power of two whose step keeps
    /// `k dt^2 <= B / 2`, `k = g W h / L`, for head `hq`. Below rate 0 the
    /// link is stiff and gravity is scaled by the returned cap.
    fn need_rate(&self, l: usize, hq: i64) -> (u8, Option<Scaled>) {
        let x = self.budget[l]
            .mul(Scaled::from_i(i128::from(self.length[l])))
            .mul(self.consts.rate)
            .div(self.w_eff(l).mul(Scaled::from_i(i128::from(hq))));
        if x < Scaled::ONE {
            (0u8, Some(x))
        } else {
            ((x.floor_log2() / 2).min(i32::from(self.spec.max_rate)) as u8, None)
        }
    }

    // ---------------------------------------------------------------
    // The law.

    /// One unit moved from `a` to `b` lowers the potential energy: the
    /// centre of `a`'s top unit is above the centre of the unit `b` would
    /// receive (section 6).
    fn downhill(&self, a: usize, b: usize) -> bool {
        let va = self.amount[a];
        va >= 1 && self.storage[a].marginal(va - 1) > self.storage[b].marginal(self.amount[b])
    }

    /// The rest band of a link in Q16 counts: half the larger one-unit
    /// level step across it, rounded up, plus one count for the levels'
    /// rounding, and at least the rest head (section 6).
    fn band(&self, a: usize, b: usize) -> u128 {
        let (va, vb) = (self.amount[a], self.amount[b]);
        let (sa, sb) = (&self.storage[a], &self.storage[b]);
        let down = |s: &Storage, v: i128| if v >= 1 { s.rise(v - 1) } else { 0 };
        let ab = down(sa, va) + sb.rise(vb);
        let ba = down(sb, vb) + sa.rise(va);
        ((ab.max(ba) as u128).div_ceil(2) + 1).max(REST_HEAD as u128)
    }

    /// Effective level of a node: its amount plus the fractions in transit
    /// on its links (section 4).
    fn eff_level(&self, n: usize) -> i64 {
        let mut t = 0i128;
        for &e in &self.node_links[n] {
            let l = (e >> 1) as usize;
            if self.link_alive[l] {
                let x = i128::from(self.r[l]);
                if e & 1 == 1 { t += x } else { t -= x }
            }
        }
        // r is Q32 of a unit, the transit fraction of `level_eff`.
        const _: () = assert!(Q_SHIFT == TRANSIT_SHIFT);
        self.storage[n].level_eff(self.amount[n], t)
    }

    /// Velocity head (Q16 delta) of water approaching a link from node `n`
    /// at discharge `q`.
    fn velocity_head(&self, n: usize, q: i128, eta: i64) -> u128 {
        let w = self.approach_width[n];
        let depth = i128::from(eta) - (i128::from(self.storage[n].bottom().unwrap()) << LEVEL_SHIFT);
        if w <= 0 || depth <= 0 || q == 0 {
            return 0;
        }
        // u = |q| 60 2^S 2^-6 / (w depth); head = u^2 2^30 / (2g).
        let u = Scaled::from_i(q).div(Scaled::from_i(i128::from(w)).mul(Scaled::from_i(depth)));
        u.mul(u).mul(self.consts.vhead).trunc()
    }

    /// Phase B: link `l`'s new discharge, flux and remainder at base step
    /// `k`, from the levels `eta` (section 4).
    fn law(&self, l: usize, k: u64, eta: &[i64]) -> Law {
        let rate0 = self.rate[l];
        if k & ((1u64 << rate0) - 1) != 0 {
            // A delivery step between law steps: the discharge holds.
            return Self::flux(self.q[l], self.r[l], rate0, self.deliver[l]);
        }
        let rest = Law {
            rate: rate0,
            ..Law::default()
        };
        if self.opening[l] == 0 {
            return rest;
        }
        let (a, b) = (self.link_a[l] as usize, self.link_b[l] as usize);
        let (q0, r0) = (self.q[l], self.r[l]);
        let zf = i64::from(self.floor[l]) << LEVEL_SHIFT;
        let zc = if self.ceiling[l] == NO_CEILING {
            i64::MAX
        } else {
            i64::from(self.ceiling[l]) << LEVEL_SHIFT
        };
        // Hydrostatic reconstruction against the opening's floor.
        let (ea, eb) = (eta[a].max(zf), eta[b].max(zf));
        // Still (section 6): no one-unit transfer across the link lowers the
        // energy, or the heads differ by less than the height quantum.
        let still = (!self.downhill(a, b) && !self.downhill(b, a)) || (ea - eb).abs() < REST_HEAD;
        if q0 == 0 && r0 == 0 && still {
            // A link at rest stays at rest until it is no longer still.
            return rest;
        }
        let top = ea.max(eb);
        let hq = top.min(zc) - zf;
        if hq <= 0 {
            // A dry opening: nothing moves, nothing is owed.
            return Law {
                stopped: q0 != 0,
                ..rest
            };
        }
        let w = self.w_eff(l);
        let h = Scaled::from_i(i128::from(hq));

        // The rate drops at once to what the state needs and rises one
        // level at a time, only at a step aligned to the coarser grid.
        let (need, cap) = self.need_rate(l, hq);
        let need = self.graded(l, need);
        let rate = if need < rate0 {
            need
        } else if need > rate0 && k & ((2u64 << rate0) - 1) == 0 {
            rate0 + 1
        } else {
            rate0
        };
        let gam = cap.map_or(self.gravity[l], |c| self.gravity[l].mul(c));

        // The momentum's interval runs from the middle of the previous
        // flux interval to the middle of this one: `(2^rate0 + 2^rate) / 2`
        // base steps (section 5, "Changing rate"). Counted in half steps.
        // From rest the discharge at the start is zero and the first flux
        // interval's discharge sits half a step in: a half kick, the
        // leapfrog start.
        let halves = if q0 == 0 && r0 == 0 {
            1u128 << rate
        } else {
            (1u128 << rate0) + (1u128 << rate)
        };
        // Gravity: dq = -gam h dEta over that interval.
        let deta = i128::from(eb) - i128::from(ea);
        let grav = gam.mul_trunc(hq as u128 * deta.unsigned_abs() * halves) >> 1;
        let mut qn = q0 - signed(deta < 0, grav);

        // Manning friction, semi-implicit (Bates et al. 2010):
        // q' = (q - gravity) / (1 + g dt n^2 |q| / (A R^(4/3))).
        if self.manning[l] > 0 && q0 != 0 && qn != 0 {
            let hd = h.mul(Scaled::pow2(-(LEVEL_SHIFT as i32)));
            let pressurised = top >= zc;
            let wet = if pressurised {
                w.add(hd).mul(Scaled::from_u128(2))
            } else {
                w.add(hd.mul(Scaled::from_u128(2)))
            };
            let rr = w.mul(hd).div(wet);
            let r13 = rr.mul(Scaled::pow2(-14)).cbrt();
            let n = Scaled::from_u128(u128::from(self.manning[l]));
            let phi = self
                .consts
                .phi
                .mul(Scaled::from_u128(halves).mul(Scaled::pow2(-1)))
                .mul(n.mul(n))
                .mul(Scaled::from_i(q0))
                .div(w.mul(hd).mul(rr).mul(r13));
            let mag = Scaled::from_i(qn).div(Scaled::ONE.add(phi)).trunc();
            qn = signed(qn < 0, mag);
        }

        // Critical flow (section 4): a free-surface opening passes at most
        // the critical discharge of the upstream energy above its floor.
        let mut critical = false;
        if qn != 0 {
            let up = if qn > 0 { a } else { b };
            let eu = eta[up];
            if eu < zc {
                let e = i128::from(eu) - i128::from(zf) + self.velocity_head(up, q0, eu) as i128;
                let qc = if e <= 0 {
                    0
                } else {
                    let e23 = Scaled::from_i(2 * e).div(Scaled::from_u128(3));
                    self.consts.crit.mul(w).mul(e23.mul(e23).mul(e23).sqrt()).trunc()
                };
                if qn.unsigned_abs() > qc {
                    qn = signed(qn < 0, qc);
                    critical = true;
                }
            }
        }

        // Static rule (section 6): a link stops when no one-unit transfer
        // is downhill and its discharge is under one step of gravity across
        // the rest band.
        if still {
            let q_band = gam.mul_trunc(hq as u128 * self.band(a, b) * halves) >> 1;
            if qn.unsigned_abs() <= q_band {
                return Law {
                    rate,
                    stiff: cap.is_some(),
                    stopped: true,
                    ..Law::default()
                };
            }
        }

        // Delivery (section 5): the finest rate among the moving links that
        // share a node with this one, so a node between a fine and a coarse
        // link receives and gives at the same base steps.
        let deliver = self.neighbour_rate(l).map_or(rate, |r| rate.min(r));
        Law {
            stiff: cap.is_some(),
            critical,
            ..Self::flux(qn, r0, rate, deliver)
        }
    }

    /// The water a discharge `q` moves over one delivery interval:
    /// `X = q 2^deliver + r`, `F = trunc(X / 2^32)`, the remainder carried.
    fn flux(q: i128, r0: i64, rate: u8, deliver: u8) -> Law {
        let x = (q << deliver) + i128::from(r0);
        let f = if x >= 0 { x >> Q_SHIFT } else { -((-x) >> Q_SHIFT) };
        Law {
            q,
            f,
            r: (x - (f << Q_SHIFT)) as i64,
            rate,
            deliver,
            ..Law::default()
        }
    }

    /// The gravity term of link `l` at rate 0 from the current levels
    /// (amount units a base step, Q32): what a lake at rest must make zero,
    /// bit for bit (gate 2).
    pub fn force(&self, l: usize) -> i128 {
        let (a, b) = (self.link_a[l] as usize, self.link_b[l] as usize);
        let zf = i64::from(self.floor[l]) << LEVEL_SHIFT;
        let zc = if self.ceiling[l] == NO_CEILING {
            i64::MAX
        } else {
            i64::from(self.ceiling[l]) << LEVEL_SHIFT
        };
        let (ea, eb) = (self.eff_level(a).max(zf), self.eff_level(b).max(zf));
        let hq = ea.max(eb).min(zc) - zf;
        if hq <= 0 {
            return 0;
        }
        let deta = i128::from(eb) - i128::from(ea);
        signed(deta < 0, self.gravity[l].mul_trunc(hq as u128 * deta.unsigned_abs()))
    }

    // ---------------------------------------------------------------
    // The step.

    pub fn step(&mut self) {
        self.step_with(GraphSchedule::Sequential);
    }

    /// One base step.
    pub fn step_with(&mut self, schedule: GraphSchedule) {
        assert!(self.pending.is_none(), "a sliced step is in progress");
        let threads = match schedule {
            GraphSchedule::Threads(t) => t.max(1),
            _ => 1,
        };
        if let Some(mut p) = self.begin(schedule) {
            let done = self.work(&mut p, usize::MAX, threads);
            debug_assert!(done);
        }
    }

    /// One base step in slices: does at most `budget` items of the step's
    /// phases a call (a link's law, a node's level, a commit), and returns
    /// whether the step completed. Every phase reads only the outputs of the
    /// phase before it and the state before the step, so the result is
    /// bit-identical to `step` for any budget. A host spreads a base step
    /// that falls on many links over several frame ticks this way (section
    /// 5, "A slice a tick"). No edit may run while a step is in progress.
    pub fn step_slice(&mut self, budget: usize) -> bool {
        let mut p = match self.pending.take() {
            Some(p) => p,
            None => match self.begin(GraphSchedule::Sequential) {
                Some(p) => p,
                None => return true,
            },
        };
        if self.work(&mut p, budget.max(1), 1) {
            true
        } else {
            self.pending = Some(p);
            false
        }
    }

    /// Whether a sliced step is in progress.
    pub fn in_step(&self) -> bool {
        self.pending.is_some()
    }

    fn idle(&self) {
        assert!(
            self.pending.is_none(),
            "the graph is edited while a sliced step is in progress"
        );
    }

    /// Takes the links due at the current base step. With nothing due,
    /// applies the sources due and ends the step.
    fn begin(&mut self, schedule: GraphSchedule) -> Option<Pending> {
        let k = self.now;
        let mut bucket = self.calendar.remove(&k).unwrap_or_default();
        bucket.retain(|&l| self.link_alive[l as usize] && self.next[l as usize] == k);
        let sources_due = self.sources.iter().any(|s| s.next == k);
        self.stats.base_steps += 1;
        if bucket.is_empty() {
            if sources_due {
                self.apply_sources(k);
            }
            self.now = k + 1;
            self.apply_levels();
            return None;
        }
        if let GraphSchedule::Shuffled(seed) = schedule {
            shuffle(&mut bucket, seed ^ k.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        }
        let sc = &mut self.scratch;
        let (nn, nl) = (self.storage.len(), self.link_a.len());
        sc.eta.resize(nn, 0);
        sc.node_mark.resize(nn, UNSCHEDULED);
        sc.out.resize(nn, 0);
        sc.link_mark.resize(nl, UNSCHEDULED);
        sc.raw.resize(nl, 0);
        sc.lim.resize(nl, 0);
        Some(Pending {
            k,
            touched: Vec::with_capacity(bucket.len() * 2),
            laws: Vec::with_capacity(bucket.len()),
            lims: Vec::with_capacity(bucket.len()),
            bucket,
            sources_due,
            schedule,
            phase: Phase::Mark,
            i: 0,
            newv: Vec::new(),
            changed: Vec::new(),
            limited: 0,
        })
    }

    /// Does up to `budget` items of a step's phases; returns whether the
    /// step completed. The phases, in order, each over its items:
    ///
    /// - mark (links): the links due and their nodes;
    /// - A, levels (nodes): effective levels;
    /// - B, laws (links): discharge, flux, remainder (section 4);
    /// - C, outflow (nodes): each node's outgoing flux;
    /// - D, limits (links): `floor(F V / O)` where a node gives more than it
    ///   holds;
    /// - E, apply (nodes): the new amounts;
    /// - commit links, commit nodes (held nodes restored), then wake the
    ///   resting links of every node that changed. Waking reads both ends'
    ///   amounts and the moving links' rates, so it runs after every commit
    ///   and the result does not depend on order.
    fn work(&mut self, p: &mut Pending, mut budget: usize, threads: usize) -> bool {
        let k = p.k;
        let mut sc = std::mem::take(&mut self.scratch);
        let done = loop {
            if p.phase == Phase::Done {
                break true;
            }
            if budget == 0 {
                break false;
            }
            let len = match p.phase {
                Phase::Mark | Phase::Laws | Phase::Limits | Phase::Links => p.bucket.len(),
                Phase::Levels | Phase::Outs | Phase::Apply | Phase::Nodes => p.touched.len(),
                Phase::Wake => p.changed.len(),
                Phase::Done => 0,
            };
            let n = (len - p.i).min(budget);
            let r = p.i..p.i + n;
            match p.phase {
                Phase::Mark => {
                    for &l in &p.bucket[r] {
                        sc.link_mark[l as usize] = k;
                        for x in [self.link_a[l as usize], self.link_b[l as usize]] {
                            if sc.node_mark[x as usize] != k {
                                sc.node_mark[x as usize] = k;
                                p.touched.push(x);
                                self.stats.node_steps += 1;
                            }
                        }
                    }
                }
                Phase::Levels => {
                    let e = par_map(&p.touched[r.clone()], threads, |x| self.eff_level(x as usize));
                    for (&x, e) in p.touched[r].iter().zip(e) {
                        sc.eta[x as usize] = e;
                    }
                }
                Phase::Laws => {
                    let laws = {
                        let eta = &sc.eta;
                        par_map(&p.bucket[r.clone()], threads, |l| self.law(l as usize, k, eta))
                    };
                    for (&l, law) in p.bucket[r].iter().zip(&laws) {
                        sc.raw[l as usize] = law.f;
                    }
                    p.laws.extend(laws);
                }
                Phase::Outs => {
                    let outs = {
                        let (raw, mark) = (&sc.raw, &sc.link_mark);
                        par_map(&p.touched[r.clone()], threads, |x| {
                            let mut o = 0i128;
                            for &e in &self.node_links[x as usize] {
                                let l = (e >> 1) as usize;
                                if mark[l] == k {
                                    let f = raw[l];
                                    if (e & 1 == 0 && f > 0) || (e & 1 == 1 && f < 0) {
                                        o += f.abs();
                                    }
                                }
                            }
                            o
                        })
                    };
                    for (&x, o) in p.touched[r].iter().zip(outs) {
                        sc.out[x as usize] = o;
                        if o > self.amount[x as usize] {
                            p.limited += 1;
                        }
                    }
                }
                Phase::Limits => {
                    let lims = {
                        let (raw, out) = (&sc.raw, &sc.out);
                        par_map(&p.bucket[r.clone()], threads, |l| {
                            let l = l as usize;
                            let f = raw[l];
                            if f == 0 {
                                return (0i128, false);
                            }
                            let src = if f > 0 { self.link_a[l] } else { self.link_b[l] } as usize;
                            let (o, v) = (out[src], self.amount[src]);
                            if o <= v {
                                (f, false)
                            } else {
                                let m = mul_div_floor(f.unsigned_abs(), v as u128, o as u128);
                                (signed(f < 0, m), true)
                            }
                        })
                    };
                    for (&l, &(f, _)) in p.bucket[r].iter().zip(&lims) {
                        sc.lim[l as usize] = f;
                    }
                    p.lims.extend(lims);
                }
                Phase::Apply => {
                    let newv = {
                        let (lim, mark) = (&sc.lim, &sc.link_mark);
                        par_map(&p.touched[r], threads, |x| self.apply_node(x as usize, k, lim, mark))
                    };
                    for &(v, fl, refused) in &newv {
                        if let Some(l) = refused {
                            self.refuse(l);
                        }
                        p.newv.push((v, fl));
                    }
                }
                Phase::Links => {
                    for i in r {
                        let (l, law, cut) = (p.bucket[i] as usize, p.laws[i], p.lims[i].1);
                        self.q[l] = law.q;
                        self.r[l] = if cut { 0 } else { law.r };
                        self.rate[l] = law.rate;
                        self.deliver[l] = law.deliver;
                        self.stats.link_steps += 1;
                        self.stats.stiff += u64::from(law.stiff);
                        self.stats.critical += u64::from(law.critical);
                        self.stats.stopped += u64::from(law.stopped);
                        if self.q[l] != 0 || self.r[l] != 0 {
                            self.schedule(l, k + 1);
                        } else {
                            self.next[l] = UNSCHEDULED;
                        }
                    }
                }
                Phase::Nodes => {
                    for i in r {
                        let x = p.touched[i] as usize;
                        let (v, fl) = p.newv[i];
                        let v0 = self.amount[x];
                        if let NodeFluid::One { s, eps } = fl {
                            // A link moves contents, not a boundary: nothing
                            // is booked.
                            self.shift(x, v - v0, s, eps);
                        }
                        debug_assert_eq!(self.amount[x], v);
                        self.restore(x);
                        if self.amount[x] != v0 {
                            p.changed.push(x as u32);
                        }
                    }
                }
                Phase::Wake => {
                    for i in r {
                        self.wake_node(p.changed[i] as usize, k + 1);
                    }
                }
                Phase::Done => {}
            }
            p.i += n;
            budget -= n;
            if p.i == len {
                p.i = 0;
                p.phase = match p.phase {
                    Phase::Mark => {
                        if let GraphSchedule::Shuffled(seed) = p.schedule {
                            shuffle(&mut p.touched, seed.rotate_left(17) ^ k);
                        }
                        Phase::Levels
                    }
                    Phase::Levels => Phase::Laws,
                    Phase::Laws => Phase::Outs,
                    Phase::Outs => Phase::Limits,
                    Phase::Limits => Phase::Apply,
                    Phase::Apply => Phase::Links,
                    Phase::Links => Phase::Nodes,
                    Phase::Nodes => Phase::Wake,
                    Phase::Wake | Phase::Done => {
                        self.stats.limited += p.limited;
                        if p.sources_due {
                            self.apply_sources(k);
                        }
                        self.now = k + 1;
                        self.apply_levels();
                        Phase::Done
                    }
                };
            }
        };
        self.scratch = sc;
        done
    }

    /// Phase E for node `x`: its new amount, the fluid every amount a link
    /// moved through it is of, and a link that would move fluid between
    /// nodes whose contents differ (refused by the caller, outside the
    /// workers). A node gives only one liquid at one energy a unit, and
    /// takes only that or into an empty node, so every link moves `F` units
    /// as `F mass_per_unit` mass quanta and `F eps 2^16` energy quanta.
    fn apply_node(&self, x: usize, k: u64, lim: &[i128], mark: &[u64]) -> (i128, NodeFluid, Option<usize>) {
        let mut v = self.amount[x];
        let mut fl = NodeFluid::Empty;
        for &e in &self.node_links[x] {
            let l = (e >> 1) as usize;
            if mark[l] != k || lim[l] == 0 {
                continue;
            }
            let f = if e & 1 == 1 { lim[l] } else { -lim[l] };
            v += f;
            let giver = if lim[l] > 0 { self.link_a[l] } else { self.link_b[l] } as usize;
            let other = (self.link_a[l] + self.link_b[l]) as usize - x;
            let moved = self.fluid[giver];
            let ok = matches!(moved, NodeFluid::One { .. })
                && Self::compatible(self.fluid[x], moved)
                && Self::compatible(self.fluid[other], moved)
                && (fl == NodeFluid::Empty || fl == moved);
            if !ok {
                return (v, fl, Some(l));
            }
            fl = moved;
        }
        (v, fl, None)
    }

    fn apply_sources(&mut self, k: u64) {
        for i in 0..self.sources.len() {
            let s = self.sources[i];
            if s.next != k || !self.node_alive[s.node as usize] {
                continue;
            }
            let n = s.node as usize;
            let x = (s.rate << s.period_shift) + s.acc;
            let f = if x >= 0 { x >> Q_SHIFT } else { -((-x) >> Q_SHIFT) };
            let mut acc = x - (f << Q_SHIFT);
            let mut d = f;
            if d < 0 && -d > self.amount[n] {
                d = -self.amount[n];
                acc = 0;
            }
            // A definition sets its node: a source into it delivers nothing.
            if d != 0 && self.hold[n].is_none() {
                let (sub, eps) = self.one_or_fill(n, "a source");
                let b = self.shift(n, d, sub, eps);
                self.book(d, b);
                self.wake_node(n, k + 1);
            } else {
                d = 0;
            }
            let src = &mut self.sources[i];
            src.acc = acc;
            src.delivered += d;
            src.next = k + (1u64 << s.period_shift);
        }
    }

    /// The next base step at which a link, a source or a level function is
    /// due.
    pub fn next_due(&self) -> Option<u64> {
        if !self.level_nodes.is_empty() {
            return Some(self.now);
        }
        let l = self.calendar.keys().next().copied();
        let s = self.sources.iter().map(|s| s.next).min();
        match (l, s) {
            (Some(a), Some(b)) => Some(a.min(b).max(self.now)),
            (a, b) => a.or(b).map(|x| x.max(self.now)),
        }
    }

    /// Advances `n` base steps, jumping over steps where nothing is due.
    pub fn advance(&mut self, n: u64) {
        self.advance_with(n, GraphSchedule::Sequential);
    }

    pub fn advance_with(&mut self, n: u64, schedule: GraphSchedule) {
        self.idle();
        let end = self.now + n;
        while self.now < end {
            let next_link = self.calendar.keys().next().copied().unwrap_or(u64::MAX);
            let next_src = self.sources.iter().map(|s| s.next).min().unwrap_or(u64::MAX);
            let due = if self.level_nodes.is_empty() {
                next_link.min(next_src).max(self.now)
            } else {
                self.now
            };
            if due >= end {
                self.now = end;
                break;
            }
            self.now = due;
            self.step_with(schedule);
        }
    }

    // ---------------------------------------------------------------
    // Gameplay and edits (section 8). Every change keeps the total or books
    // it in the ledger, and wakes what it can move.

    /// Adds a source; `rate` from `discharge`.
    pub fn add_source(&mut self, node: u32, rate: i128, period_shift: u8) -> usize {
        self.idle();
        self.unmaterialised(node as usize, "a source");
        let p = 1u64 << period_shift;
        let next = self.now.div_ceil(p) * p;
        self.sources.push(Source {
            node,
            rate,
            period_shift,
            acc: 0,
            next,
            delivered: 0,
        });
        self.sources.len() - 1
    }

    /// Refuses an edit of a node whose fluid is in columns.
    fn unmaterialised(&self, n: usize, what: &str) {
        assert!(
            !self.materialised[n],
            "{what} on node {n}, which is materialised: its fluid is in columns"
        );
    }

    /// Puts `amount` units into a node from outside, of its own liquid at its
    /// own energy a unit (the fill when it is empty); booked.
    pub fn put(&mut self, n: u32, amount: i128) {
        self.idle();
        assert!(amount >= 0);
        let n = n as usize;
        self.unmaterialised(n, "put");
        let (s, eps) = self.one_or_fill(n, "put");
        let b = self.shift(n, amount, s, eps);
        self.book(amount, b);
        self.wake_node(n, self.now);
    }

    /// Puts any contents into a node from outside (a second substance, heat;
    /// booked); returns what it booked. A node that then holds a mixture
    /// refuses to move amounts over its links until f3 (section 4a).
    pub fn put_contents(&mut self, n: u32, c: &Cell) -> Booked {
        self.idle();
        let n = n as usize;
        self.unmaterialised(n, "put_contents");
        let v0 = self.amount[n];
        let sum = add_contents(&self.contents[n], c);
        self.set_contents(n, sum);
        let b = self.mass_energy(c);
        self.book(self.amount[n] - v0, b);
        self.wake_node(n, self.now);
        b
    }

    /// Takes up to `amount` units of a node's liquid (booked); returns what
    /// it took.
    pub fn take(&mut self, n: u32, amount: i128) -> i128 {
        self.idle();
        let n = n as usize;
        self.unmaterialised(n, "take");
        let t = amount.clamp(0, self.amount[n]);
        if t > 0 {
            let (s, eps) = self.one_or_fill(n, "take");
            let b = self.shift(n, -t, s, eps);
            self.book(-t, b);
        }
        self.wake_node(n, self.now);
        t
    }

    /// Pumps up to `amount` units from one node to another; nothing is
    /// booked. Both must hold, or the receiver be empty of, the same liquid
    /// at the same energy a unit. Returns what moved.
    pub fn transfer(&mut self, from: u32, to: u32, amount: i128) -> i128 {
        self.idle();
        let (f, t) = (from as usize, to as usize);
        self.unmaterialised(f, "transfer");
        self.unmaterialised(t, "transfer");
        let x = amount.clamp(0, self.amount[f]);
        if x > 0 {
            let (s, eps) = self.one_or_fill(f, "transfer");
            assert!(
                Self::compatible(self.fluid[t], NodeFluid::One { s, eps }),
                "{REFUSED}: a transfer from node {f} ({:?}) into node {t} ({:?}), whose contents differ",
                self.fluid[f],
                self.fluid[t]
            );
            self.shift(f, -x, s, eps);
            self.shift(t, x, s, eps);
        }
        self.wake_node(f, self.now);
        self.wake_node(t, self.now);
        x
    }

    /// Sets a link's opening (a valve, a gate, a door): Q16 of its width.
    pub fn set_opening(&mut self, l: u32, opening: u32) {
        self.idle();
        let l = l as usize;
        assert!(opening <= FULL_OPENING);
        self.opening[l] = opening;
        self.refresh_gravity(l);
        if opening == 0 {
            // A closed valve holds no discharge; the remainder is a debt
            // under one unit and is dropped.
            self.q[l] = 0;
            self.r[l] = 0;
        } else if self.next[l] == UNSCHEDULED {
            self.wake(l, self.now);
        }
    }

    /// Adds a node (a tank built, a basin a new dam makes). An amount it
    /// starts with comes from outside and is booked.
    pub fn add_node(&mut self, spec: NodeSpec) -> u32 {
        self.idle();
        let id = self.push_node(spec);
        let n = id as usize;
        let b = self.mass_energy(&self.contents[n]);
        self.book(self.amount[n], b);
        id
    }

    /// Adds a link (a breach, a pipe laid, a door cut).
    pub fn add_link(&mut self, spec: LinkSpec) -> u32 {
        self.idle();
        let id = self.push_link(spec);
        self.refresh_node(spec.a as usize);
        self.refresh_node(spec.b as usize);
        self.wake(id as usize, self.now);
        id
    }

    /// Removes a link (a dam closes a channel). Its remainder is a debt
    /// under one unit, not mass, so the total is unchanged.
    pub fn remove_link(&mut self, l: u32) {
        self.idle();
        let lu = l as usize;
        if !self.link_alive[lu] {
            return;
        }
        self.link_alive[lu] = false;
        self.next[lu] = UNSCHEDULED;
        self.q[lu] = 0;
        self.r[lu] = 0;
        for n in [self.link_a[lu], self.link_b[lu]] {
            let n = n as usize;
            self.node_links[n].retain(|&e| e >> 1 != l);
            self.refresh_node(n);
            self.wake_node(n, self.now);
        }
    }

    /// Sources into a node that goes away feed the node that takes its water.
    fn retarget_sources(&mut self, from: u32, to: u32) {
        for s in &mut self.sources {
            if s.node == from {
                s.node = to;
            }
        }
    }

    /// Removes a node, its contents moving into `into` (masses and energy
    /// add), its links removed. A node `into` a definition holds is
    /// restored to it, booking the difference. Refuses `into` a node whose
    /// level follows a function: its contents are its function's amount of
    /// its own liquid, so what arrives would be taken back at the boundary
    /// by the next step, or, of another liquid or energy, make a mixture
    /// the function cannot set. A node of any kind may be removed.
    pub fn remove_node(&mut self, n: u32, into: u32) {
        self.idle();
        let (nu, iu) = (n as usize, into as usize);
        assert!(n != into && self.node_alive[iu]);
        self.unmaterialised(nu, "remove_node");
        self.unmaterialised(iu, "remove_node");
        assert!(
            !matches!(self.hold[iu].as_deref(), Some(Hold::Level(_))),
            "a node whose level follows a function takes no other node's contents"
        );
        let links: Vec<u32> = self.node_links[nu].iter().map(|e| e >> 1).collect();
        for l in links {
            self.remove_link(l);
        }
        let c = std::mem::take(&mut self.contents[nu]);
        self.set_contents(nu, Cell::default());
        let sum = add_contents(&self.contents[iu], &c);
        self.set_contents(iu, sum);
        self.restore(iu);
        self.hold[nu] = None;
        self.level_nodes.retain(|&x| x != n);
        self.node_alive[nu] = false;
        self.retarget_sources(n, into);
        self.wake_node(iu, self.now);
    }

    /// Splits node `n` into two regions whose relations sum to its own (a
    /// causeway across a lake). Both keep the level `n` had; the second
    /// takes the rest of the amount. `to_second(link)` says which links
    /// move to the second node. Returns the second node.
    pub fn split(&mut self, n: u32, first: Storage, second: Storage, to_second: impl Fn(u32) -> bool) -> u32 {
        self.idle();
        let nu = n as usize;
        assert_eq!(
            first.add(&second),
            self.storage[nu],
            "a split's parts must sum to the node"
        );
        self.unmaterialised(nu, "split");
        assert!(self.hold[nu].is_none(), "a node a definition sets is not split");
        let level = self.level(nu);
        let v = self.amount[nu];
        let v1 = first.volume_floor(level).min(v);
        let mut parts = split_contents(&self.contents[nu], &self.table, &[v1 as u128, (v - v1) as u128]).into_iter();
        let (c1, c2) = (parts.next().unwrap(), parts.next().unwrap());
        let id = self.push_node(NodeSpec {
            storage: second,
            contents: Contents::Cell(c2),
            approach_width: self.approach_width[nu],
            kinematic: None,
        });
        self.set_contents(nu, c1);
        debug_assert_eq!(self.amount[nu], v1);
        self.storage[nu] = first;
        let moving: Vec<u32> = self.node_links[nu]
            .iter()
            .copied()
            .filter(|&e| to_second(e >> 1))
            .collect();
        self.node_links[nu].retain(|&e| !to_second(e >> 1));
        for e in moving {
            let l = (e >> 1) as usize;
            if e & 1 == 1 {
                self.link_b[l] = id;
            } else {
                self.link_a[l] = id;
            }
            self.node_links[id as usize].push(e);
        }
        self.refresh_node(nu);
        self.refresh_node(id as usize);
        self.wake_node(nu, self.now);
        self.wake_node(id as usize, self.now);
        id
    }

    /// Merges node `b` into node `a` (a wall between two tanks removed):
    /// the relations and contents add; links between them go. A held node
    /// merged makes the merged node held at the sum of the two nodes'
    /// definitions (or contents, for a dynamic one).
    pub fn merge(&mut self, a: u32, b: u32) {
        self.idle();
        let (au, bu) = (a as usize, b as usize);
        self.unmaterialised(au, "merge");
        self.unmaterialised(bu, "merge");
        let levelled = |h: &Option<Box<Hold>>| matches!(h.as_deref(), Some(Hold::Level(_)));
        assert!(
            !levelled(&self.hold[au]) && !levelled(&self.hold[bu]),
            "a node whose level follows a function is not merged"
        );
        let between: Vec<u32> = self.node_links[au]
            .iter()
            .map(|e| e >> 1)
            .filter(|&l| {
                let (x, y) = (self.link_a[l as usize], self.link_b[l as usize]);
                (x == a && y == b) || (x == b && y == a)
            })
            .collect();
        for l in between {
            self.remove_link(l);
        }
        self.storage[au] = self.storage[au].add(&self.storage[bu]);
        let held = |g: &Self, n: usize| match g.hold[n].as_deref() {
            Some(Hold::Held(c)) => c.clone(),
            _ => g.contents[n].clone(),
        };
        let hold = (self.hold[au].is_some() || self.hold[bu].is_some())
            .then(|| Box::new(Hold::Held(add_contents(&held(self, au), &held(self, bu)))));
        let cb = std::mem::take(&mut self.contents[bu]);
        self.set_contents(bu, Cell::default());
        let sum = add_contents(&self.contents[au], &cb);
        self.set_contents(au, sum);
        self.hold[bu] = None;
        self.hold[au] = hold;
        self.restore(au);
        let moving = std::mem::take(&mut self.node_links[bu]);
        for e in moving {
            let l = (e >> 1) as usize;
            if e & 1 == 1 {
                self.link_b[l] = a;
            } else {
                self.link_a[l] = a;
            }
            self.node_links[au].push(e);
        }
        self.node_alive[bu] = false;
        self.retarget_sources(b, a);
        self.refresh_node(au);
        self.wake_node(au, self.now);
    }

    // ---------------------------------------------------------------
    // Hand-overs (section 11; `handover::materialise`, `fold_back`).

    /// Hands node `n`'s contents out to the caller, which puts them in the
    /// columns of its region: the node keeps nothing, is marked
    /// materialised, and its links rest until it is folded back. Books what
    /// left. Refuses a node a definition sets, one fed by a source and one
    /// with a link that moves or owes a remainder.
    pub fn hand_out(&mut self, n: u32) -> Cell {
        self.idle();
        let nu = n as usize;
        assert!(self.node_alive[nu], "node {n} is not alive");
        self.unmaterialised(nu, "hand_out");
        assert!(
            self.hold[nu].is_none(),
            "node {n} is set by a definition (kinematic) and is not materialised"
        );
        assert!(
            self.sources.iter().all(|s| s.node != n),
            "node {n} is fed by a source and is not materialised"
        );
        for i in 0..self.node_links[nu].len() {
            let l = (self.node_links[nu][i] >> 1) as usize;
            assert!(
                self.q[l] == 0 && self.r[l] == 0,
                "node {n} is not at rest: link {l} moves or owes a remainder"
            );
            // A link woken by a change that has not stepped yet.
            self.next[l] = UNSCHEDULED;
        }
        let c = std::mem::take(&mut self.contents[nu]);
        let (v, b) = self.cell_totals(&c);
        self.set_contents(nu, Cell::default());
        self.materialised[nu] = true;
        self.book(
            -v,
            Booked {
                mass: -b.mass,
                energy: -b.energy,
            },
        );
        c
    }

    /// Takes contents back into materialised node `n` (from the columns of
    /// its region); books what arrived and wakes its links.
    pub fn hand_in(&mut self, n: u32, c: Cell) {
        self.idle();
        let nu = n as usize;
        assert!(self.materialised[nu], "node {n} is not materialised");
        let (v, b) = self.cell_totals(&c);
        self.set_contents(nu, c);
        self.materialised[nu] = false;
        self.book(v, b);
        self.wake_node(nu, self.now);
    }
}
