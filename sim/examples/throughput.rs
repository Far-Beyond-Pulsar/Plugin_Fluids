//! Gate 7: column-steps a second, in release.
//!
//! `cargo run --release --example throughput [threads...]` (default: 1 2 4).
//! Four states of a 512 x 512 grid at level 0 (0.25 m cells), one substep a
//! tick, in tiles of `TILE`:
//! - moving: a wet dam break over a rough bed with friction (the front
//!   reaches a sixth of the links in the measured steps);
//! - at rest: a lake at rest (what a tile costs before step 3 puts it to
//!   sleep);
//! - caves: the moving state with every 4th column a cave under a slab
//!   (two segments, more links a column);
//! - waves: a 1 m deep basin under a standing wave, every link carrying
//!   flux (the target's "moving single-segment columns").
//!
//! Pin the process to as many cores as threads when measuring.

use fluids_sim::substance::{Phase, SubstanceRow, Table};
use fluids_sim::{Fluid, GridSpec, LevelConsts, Schedule, SegmentSpec, TileSet};
use std::sync::Arc;
use std::time::Instant;

/// Water (Chezy 40) at 20 C.
fn water() -> Fluid {
    let row = SubstanceRow {
        name: "water".into(),
        phase: Phase::Liquid,
        density_g_m3: 1_000_000,
        aerosol_unit_quanta: 0,
        chezy: 40,
        diffusion_mm2_s: 0,
        heat_capacity_mj_kg_k: 4_181_300,
        energy_j_kg: 0,
        decay: None,
        optics: vec![],
        tags: vec![],
    };
    let table = Table {
        substances: vec![row],
        ..Default::default()
    };
    Fluid {
        table: Arc::new(table.compile().unwrap()),
        fill: 0,
        temperature_mk: 293_150,
    }
}

const N: usize = 512;

#[derive(Clone, Copy, PartialEq)]
enum Scene {
    Moving,
    Rest,
    Caves,
    Waves,
}

fn grid(scene: Scene) -> TileSet {
    let k = LevelConsts::new(0, 1);
    let d = |m: f64| (m * 16384.0).round() as i32;
    let mut columns = Vec::with_capacity(N * N);
    for j in 0..N {
        for i in 0..N {
            let h = ((i * 7919 + j * 104_729) % 1000) as f64 / 1000.0;
            let bed = d(0.1 * h);
            let level = match scene {
                Scene::Moving | Scene::Caves if i < N / 2 => d(1.0),
                Scene::Waves => {
                    let (x, y) = (i as f64 / 16.0, j as f64 / 16.0);
                    d(1.0 + 0.2 * (x * std::f64::consts::PI).cos() * (y * std::f64::consts::PI).cos())
                }
                _ => d(0.4),
            };
            let wet = |f: i32| i64::from((level - f).max(0));
            if scene == Scene::Caves && (i + j) % 4 == 0 {
                let ceil = bed + d(0.2);
                columns.push(vec![
                    SegmentSpec {
                        floor: bed,
                        ceiling: Some(ceil),
                        amount: i64::from(ceil - bed),
                        fixed: false,
                    },
                    SegmentSpec::open(ceil + d(0.05), wet(ceil + d(0.05))),
                ]);
            } else {
                columns.push(vec![SegmentSpec::open(bed, wet(bed))]);
            }
        }
    }
    TileSet::new(&GridSpec { nx: N, ny: N, columns }, k, &water())
}

fn measure(name: &str, mut c: TileSet, steps: u32, threads: usize) {
    let sched = Schedule::Threads(threads);
    for _ in 0..20 {
        c.step_with(sched);
    }
    let t = Instant::now();
    for _ in 0..steps {
        c.step_with(sched);
    }
    let s = t.elapsed().as_secs_f64();
    assert!(c.ledger_holds());
    let links = c.links();
    let moving = links.iter().filter(|l| l.flux != 0).count();
    let rate = (N * N) as f64 * f64::from(steps) / s;
    println!(
        "{name:8} {threads} thread(s): {} segments, {} links ({moving} moving), {steps} steps in {s:.3} s: {:.1} M column-steps/s ({:.1} ns a column-step)",
        c.n_segments(),
        links.len(),
        rate / 1e6,
        1e9 / rate
    );
}

fn main() {
    let threads: Vec<usize> = std::env::args()
        .skip(1)
        .map(|a| a.parse().expect("thread count"))
        .collect();
    let threads = if threads.is_empty() { vec![1, 2, 4] } else { threads };
    for &n in &threads {
        measure("moving", grid(Scene::Moving), 200, n);
        measure("at rest", grid(Scene::Rest), 200, n);
        measure("caves", grid(Scene::Caves), 200, n);
        measure("waves", grid(Scene::Waves), 200, n);
    }
}
