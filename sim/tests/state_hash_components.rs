//! The component path keeps its bits: hashes of the whole stored state
//! (`TileSet::state_hash`: classes, the kernel's arrays, base remainders,
//! every lane and lane remainder, `eps`, `rho`, `erem`, energy and process
//! remainders, the ledger) recorded at commit 240cff4, before the
//! component step was restructured, and recorded again when friction's
//! factor took its series form (KERNEL.md section 7): every scene here has
//! friction (the tables' liquids have Chezy 40 or 25) and every one moves
//! links with `tau` under the series limit, so every hash changed then.
//! The frictionless scenes of `state_hash.rs` did not change.
//!
//! Scenes: the throughput example's waves at 64 x 64 as Heat tiles and
//! with 2 and 4 components (brine brings its own friction factor); gate
//! 5's mixed scene at level 0 and level 2 (classes change, processes run,
//! base remainders, reservoirs, caves); and gate 5's scene of water with
//! Chezy 40 at level 2 (the dense step with semi-implicit friction).

mod common;
use common::*;
use fluids_sim::{LevelConsts, TileSet};

fn hashes(mut c: TileSet, steps: u64, every: u64) -> Vec<String> {
    let mut out = vec![];
    for s in 1..=steps {
        step(&mut c);
        if s % every == 0 {
            out.push(format!("{:016x}", c.state_hash()));
        }
    }
    out
}

fn check(name: &str, c: TileSet, steps: u64, every: u64, want: &[&str]) {
    let got = hashes(c, steps, every);
    eprintln!("state hash {name}: {}", got.join(" "));
    assert_eq!(got, want, "{name}");
}

#[test]
fn throughput_scenes_keep_their_bits() {
    check(
        "heat",
        throughput_waves(64, 32, 1),
        200,
        50,
        &[
            "cc1e05707b622b0a",
            "0544c809e67a8b5e",
            "5429784c667e11be",
            "9cceaaab251bbf2d",
        ],
    );
    check(
        "mixed 2",
        throughput_waves(64, 32, 2),
        200,
        50,
        &[
            "63b81e03e4fcf2ec",
            "ead5c228dbf62fc8",
            "95e64ceb99410c77",
            "d62a8b5671d40e7e",
        ],
    );
    check(
        "mixed 4",
        throughput_waves(64, 32, 4),
        200,
        50,
        &[
            "e31a89424cccbe96",
            "80fe1d8998df0e3c",
            "e23806296c988dce",
            "d4ffcb9af2add64b",
        ],
    );
}

#[test]
fn gate5_mixed_keeps_its_bits() {
    check(
        "gate 5 mixed l0",
        gate5_mixed(LevelConsts::new(0, 2), 16),
        300,
        100,
        &["ea8b5db4d010d5c4", "b32e56516aafa078", "f743f6d86c083517"],
    );
    check(
        "gate 5 mixed l2",
        gate5_mixed(LevelConsts::new(2, 2), 7),
        300,
        100,
        &["015e480851943ae3", "a7ad25a9c62a2c1a", "d4ba554ecd0a29d7"],
    );
}

#[test]
fn friction_keeps_its_bits() {
    check(
        "gate 5 chezy 40 l2",
        gate5_scene(LevelConsts::new(2, 2), &water(40), 16),
        400,
        100,
        &[
            "2502cfaf8720c0a2",
            "ea7c39fd4dae7602",
            "6711d7e1b2ff6005",
            "e9b4578aa53220b4",
        ],
    );
}
