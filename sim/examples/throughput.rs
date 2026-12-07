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
//!   flux (the target's "moving single-segment columns");
//! - heat: the waves with every segment at its own temperature (Heat
//!   tiles: the energy is a component);
//! - mixed 2: the waves with water and dye in every segment in varying
//!   parts (two components and the energy);
//! - mixed 4: the waves with water, dye and brine in varying parts and a
//!   carried gas (four components and the energy).
//!
//! Each scene runs twice: with every tile stepped (skipping off, the cost
//! of a column-step) and with skipping on (KERNEL.md section 10), where the
//! rate counts every column of the world, stepped or not, and the tile
//! steps a step are reported. On the waves every tile changes every step,
//! so the difference between the two is the cost of change detection.
//!
//! Pin the process to as many cores as threads when measuring.

use fluids_sim::substance::{Phase, SubstanceRow, Table};
use fluids_sim::{Cell, Fluid, GridSpec, LevelConsts, Part, Schedule, SegmentSpec, TileSet};
use std::sync::Arc;
use std::time::Instant;

fn row(name: &str, phase: Phase, density: u32, chezy: u32) -> SubstanceRow {
    SubstanceRow {
        name: name.into(),
        phase,
        density_g_m3: density,
        aerosol_unit_quanta: 0,
        chezy,
        diffusion_mm2_s: 0,
        heat_capacity_mj_kg_k: 4_181_300,
        energy_j_kg: 0,
        decay: None,
        optics: vec![],
        tags: vec![],
    }
}

/// Water (Chezy 40) at 20 C, with dye, brine and a gas for the mixed
/// scenes (no processes).
fn water() -> Fluid {
    let table = Table {
        substances: vec![
            row("water", Phase::Liquid, 1_000_000, 40),
            row("dye", Phase::Liquid, 1_000_000, 40),
            row("brine", Phase::Liquid, 1_200_000, 25),
            row("gas", Phase::Gas, 1977, 40),
        ],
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

/// Deterministic hash noise in [0, 1000).
fn noise(i: usize, j: usize, s: usize) -> u128 {
    ((i * 7919 + j * 104_729 + s * 15_485_863) % 1000) as u128
}

/// The waves with components: `lanes` 1 sets a temperature a segment
/// (Heat), 2 adds dye, 4 adds dye, brine and a gas.
fn components(lanes: usize) -> TileSet {
    let mut c = grid(Scene::Waves);
    for j in 0..N {
        for i in 0..N {
            let x = c.cell(i, j, 0);
            if lanes == 1 {
                c.set_temperature(i, j, 0, 283_150 + 20 * noise(i, j, 1) as u32);
                continue;
            }
            let m = x.parts[0].mass;
            let mut parts = vec![];
            let f = noise(i, j, 2);
            if lanes == 2 {
                parts.push(Part {
                    id: 0,
                    mass: m * (1000 - f) / 1000,
                });
                parts.push(Part {
                    id: 1,
                    mass: m * f / 1000,
                });
            } else {
                let g = noise(i, j, 3) * (1000 - f) / 1000;
                parts.push(Part {
                    id: 0,
                    mass: m * (1000 - f - g) / 1000,
                });
                parts.push(Part {
                    id: 1,
                    mass: m * f / 1000,
                });
                parts.push(Part {
                    id: 2,
                    mass: m * g / 1000,
                });
                parts.push(Part { id: 3, mass: m / 1000 });
            }
            parts.retain(|p| p.mass > 0);
            c.set_cell(
                i,
                j,
                0,
                &Cell {
                    parts,
                    energy: x.energy,
                },
            );
        }
    }
    c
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

fn measure(name: &str, mut c: TileSet, steps: u32, threads: usize, skip: bool) {
    c.set_skipping(skip);
    let classes = c.class_counts();
    let sched = Schedule::Threads(threads);
    for _ in 0..20 {
        c.step_with(sched);
    }
    let tiles0 = c.tile_steps();
    let t = Instant::now();
    for _ in 0..steps {
        c.step_with(sched);
    }
    let s = t.elapsed().as_secs_f64();
    let per_step = (c.tile_steps() - tiles0) as f64 / f64::from(steps);
    assert!(c.ledger_holds());
    let links = c.links();
    let moving = links.iter().filter(|l| l.flux != 0).count();
    let rate = (N * N) as f64 * f64::from(steps) / s;
    println!(
        "{name:8} {} {threads} thread(s): {per_step:.1} of {} tiles a step, {} segments, {} links ({moving} moving), {steps} steps in {s:.3} s: {:.1} M column-steps/s ({:.1} ns a column-step); tile classes (empty, uniform, heat, mixed) {classes:?} at the start, {:?} at the end",
        if skip { "skip" } else { "all " },
        c.tiles.len(),
        c.n_segments(),
        links.len(),
        rate / 1e6,
        1e9 / rate,
        c.class_counts()
    );
}

fn main() {
    let threads: Vec<usize> = std::env::args()
        .skip(1)
        .map(|a| a.parse().expect("thread count"))
        .collect();
    let threads = if threads.is_empty() { vec![1, 2, 4] } else { threads };
    for &n in &threads {
        for skip in [false, true] {
            measure("moving", grid(Scene::Moving), 200, n, skip);
            measure("at rest", grid(Scene::Rest), 200, n, skip);
            measure("caves", grid(Scene::Caves), 200, n, skip);
            measure("waves", grid(Scene::Waves), 200, n, skip);
            measure("heat", components(1), 200, n, skip);
            measure("mixed 2", components(2), 200, n, skip);
            measure("mixed 4", components(4), 200, n, skip);
        }
    }
}
