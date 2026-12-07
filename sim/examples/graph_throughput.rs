//! Graph gate 10: scale, measured. `cargo run --release --example
//! graph_throughput`. One core unless a schedule says otherwise.
//!
//! 1. A river network of 2^20 reaches (a binary tree of 2 km reaches
//!    draining to the sea, a continent's network at 2 km), moving: link
//!    steps a second, the cost of a base step that falls on every link,
//!    the same step in slices, and bytes a node and a link.
//! 2. The same network at rest: what a day of base steps costs.
//! 3. Drainage on a 1024 x 1024 terrain (value noise with pits): cells a
//!    second for the full build, the cost of a 5 x 5 edit, bytes a cell.

use fluids_sim::Fluid;
use fluids_sim::graph::{FULL_OPENING, GraphSchedule, GraphSpec, Kinematic, LinkSpec, NodeSpec};
use fluids_sim::substance::{Phase, SubstanceRow, Table};
use fluids_sim::{Drainage, DrainageSpec, Graph, Storage, Terrain};
use std::sync::Arc;
use std::time::Instant;

const DELTA: f64 = 1.0 / 16384.0;
const UNIT: f64 = 1.0 / 262_144.0;
fn d(m: f64) -> i32 {
    (m / DELTA).round() as i32
}
fn dl(m: f64) -> i64 {
    (m / DELTA).round() as i64
}
fn area(m2: f64) -> i64 {
    (m2 * 16.0).round() as i64
}

fn hash01(i: u64, j: u64) -> f64 {
    let mut v = i.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ j.wrapping_mul(0xC2B2_AE3D_27D4_EB4F);
    v ^= v >> 31;
    v = v.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    v ^= v >> 29;
    (v >> 11) as f64 / (1u64 << 53) as f64
}

/// Water at 20 C, the nodes' fill.
fn fluid() -> Fluid {
    let table = Table {
        substances: vec![SubstanceRow {
            name: "water".into(),
            phase: Phase::Liquid,
            density_g_m3: 1_000_000,
            aerosol_unit_quanta: 0,
            chezy: 0,
            diffusion_mm2_s: 0,
            heat_capacity_mj_kg_k: 4_181_300,
            energy_j_kg: 0,
            decay: None,
            optics: vec![],
            tags: vec![],
        }],
        ..Default::default()
    };
    Fluid {
        table: Arc::new(table.compile().unwrap()),
        fill: 0,
        temperature_mk: 293_150,
    }
}

/// Node 0 is the sea; node `i >= 1` drains to `i / 2` (node 1 to the sea).
fn network(levels: u32, moving: bool) -> Graph {
    let n = 1usize << levels;
    let depth = |i: usize| (usize::BITS - i.leading_zeros()) as f64;
    let (w, len) = (20.0, 2000.0);
    let mut nodes = Vec::with_capacity(n);
    let mut sea = NodeSpec::new(Storage::prism(d(-100.0), area(1e12)), (1e12 * 100.0 / UNIT) as i128);
    sea.kinematic = Some(Kinematic::Held);
    nodes.push(sea);
    for i in 1..n {
        let bed = 0.5 * depth(i);
        let h = if moving { 1.0 + hash01(i as u64, 1) } else { 30.0 - bed };
        let s = Storage::prism(d(bed), area(w * len));
        let v = s.volume_at(d(bed + h));
        let mut node = NodeSpec::new(s, v);
        node.approach_width = dl(w);
        nodes.push(node);
    }
    let links: Vec<LinkSpec> = (1..n)
        .map(|i| LinkSpec {
            a: i as u32,
            b: (i / 2) as u32,
            floor: d(0.5 * depth(i)),
            ceiling: None,
            width: dl(w),
            length: dl(len),
            manning: (0.035 * 65536.0) as u32,
            opening: FULL_OPENING,
        })
        .collect();
    Graph::new(GraphSpec::default(), &fluid(), nodes, &links)
}

fn main() {
    let levels = 20;
    let t0 = Instant::now();
    let mut g = network(levels, true);
    let build = t0.elapsed().as_secs_f64();
    let (bn, bl) = g.bytes();
    eprintln!(
        "network: {} nodes, {} links, built in {build:.2} s; {bn} B a node, {bl} B a link; a storage relation's header {} B, a piece {} B",
        g.n_nodes(),
        g.n_links(),
        std::mem::size_of::<Storage>(),
        std::mem::size_of::<fluids_sim::storage::Seg>()
    );
    // Moving: law steps every 2^rate base steps, all links together.
    let mut steps = 0;
    let mut worst: f64 = 0.0;
    let t0 = Instant::now();
    let before = g.stats.link_steps;
    while steps < 12 {
        let due = g.next_due().unwrap();
        g.advance(due - g.now);
        let s0 = Instant::now();
        g.step();
        worst = worst.max(s0.elapsed().as_secs_f64());
        steps += 1;
    }
    let secs = t0.elapsed().as_secs_f64();
    let ls = g.stats.link_steps - before;
    eprintln!(
        "moving: {ls} link steps in {secs:.2} s: {:.2e} link steps a second; rates {:?}; the slowest base step {worst:.3} s",
        ls as f64 / secs,
        {
            let mut r = g.rate.clone();
            r.sort_unstable();
            r.dedup();
            r
        }
    );
    // The same base step in slices.
    let due = g.next_due().unwrap();
    g.advance(due - g.now);
    let budget = 20_000;
    let mut slices = 0;
    let mut slice_worst: f64 = 0.0;
    loop {
        let s0 = Instant::now();
        let done = g.step_slice(budget);
        slice_worst = slice_worst.max(s0.elapsed().as_secs_f64());
        slices += 1;
        if done {
            break;
        }
    }
    eprintln!(
        "sliced: one base step on every link in {slices} slices of {budget} laws; the slowest slice {:.2} ms (the commit slice included)",
        slice_worst * 1e3
    );
    for threads in [2usize, 4] {
        let due = g.next_due().unwrap();
        g.advance(due - g.now);
        let s0 = Instant::now();
        g.step_with(GraphSchedule::Threads(threads));
        eprintln!(
            "threads {threads}: a base step on every link {:.3} s",
            s0.elapsed().as_secs_f64()
        );
    }

    // At rest: every reach full to 30 m, the sea below. Nothing is still
    // at first (reaches spill toward the sea); a lake network at one level
    // is what rest costs.
    let mut r = network(levels, false);
    // Close the outlet so the network is a lake at one level.
    r.set_opening(0, 0);
    r.wake_all();
    let mut evaluated = 0;
    while r.awake() > 0 && evaluated < 4 {
        let due = r.next_due().unwrap();
        r.advance(due - r.now);
        r.step();
        evaluated += 1;
    }
    let day = 86_400 * r.base_steps_per_second();
    let before = r.stats.link_steps;
    let s0 = Instant::now();
    r.advance(day);
    eprintln!(
        "at rest: {} links awake; a day of base steps ({day}) in {:.3} ms, {} link steps",
        r.awake(),
        s0.elapsed().as_secs_f64() * 1e3,
        r.stats.link_steps - before
    );

    // Drainage on 1024 x 1024 cells of 30 m: value noise over a tilt, with
    // pits.
    let n = 1024;
    let noise = |i: usize, j: usize| {
        let mut h = 0.0;
        let mut amp = 40.0;
        let mut f = 1.0 / 128.0;
        for o in 0..6u64 {
            let (x, y) = (i as f64 * f, j as f64 * f);
            let (xi, yi) = (x.floor(), y.floor());
            let (tx, ty) = (x - xi, y - yi);
            let c = |a: f64, b: f64| hash01((a as u64) * 7919 + o, b as u64);
            let top = c(xi, yi) * (1.0 - tx) + c(xi + 1.0, yi) * tx;
            let bot = c(xi, yi + 1.0) * (1.0 - tx) + c(xi + 1.0, yi + 1.0) * tx;
            h += amp * (top * (1.0 - ty) + bot * ty);
            amp *= 0.5;
            f *= 2.0;
        }
        d(h + 0.02 * (i + j) as f64)
    };
    let t = Terrain::grid(n, n, dl(30.0), noise, |i, j| i == 0 || j == 0);
    let spec = DrainageSpec {
        sea_level: d(5.0),
        channel_area: area(30.0 * 30.0 * 200.0) as u64,
        reach_length: dl(2_000.0),
        width_area: area(1e8) as u64,
        width: dl(30.0),
        manning: (0.035 * 65536.0) as u32,
    };
    let s0 = Instant::now();
    let mut dr = Drainage::build(&t, spec);
    let secs = s0.elapsed().as_secs_f64();
    let lakes = dr.nodes.keys().filter(|&&k| fluids_sim::drainage::is_lake(k)).count();
    eprintln!(
        "drainage: {} cells in {secs:.2} s ({:.2e} cells a second); {} nodes ({lakes} lakes), {} links; per-cell arrays {} B a cell",
        t.len(),
        t.len() as f64 / secs,
        dr.nodes.len(),
        dr.links.len(),
        4 + 4 + 4 + 8 + 4 + 8
    );
    // A 5 x 5 edit mid-map: a pit dug 20 m.
    let mut t2 = t.clone();
    let mut edit = vec![];
    for j in 500..505 {
        for i in 500..505 {
            let c = (j * n + i) as u32;
            edit.push((c, t2.height[c as usize]));
            t2.height[c as usize] -= d(20.0);
        }
    }
    let amounts = dr.nodes.keys().map(|&k| (k, 0i128)).collect();
    let s0 = Instant::now();
    let u = dr.update(&t2, &edit, &amounts);
    eprintln!(
        "drainage edit 5 x 5: {:.2} ms, {} cells refilled, {} recomputed, {} nodes rebuilt",
        s0.elapsed().as_secs_f64() * 1e3,
        u.refilled,
        u.dirty,
        u.added.len()
    );
}
