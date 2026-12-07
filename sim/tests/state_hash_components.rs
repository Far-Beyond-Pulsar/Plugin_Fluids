//! The component path keeps its bits: hashes of the whole stored state
//! (`TileSet::state_hash`: classes, the kernel's arrays, base remainders,
//! every lane and lane remainder, `eps`, `rho`, `erem`, energy and process
//! remainders, the ledger) recorded at commit 240cff4, before the
//! component step was restructured.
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
            "cb557dc3c59d4d3b",
            "0ff9b79191a4c6c9",
            "912aa9810ea17a1d",
            "e858ff7503d392b4",
        ],
    );
    check(
        "mixed 2",
        throughput_waves(64, 32, 2),
        200,
        50,
        &[
            "c9e2ab082dc5a4c7",
            "3e61bb1352489109",
            "686d29f7788a2da5",
            "3d6afdeaeb3a381b",
        ],
    );
    check(
        "mixed 4",
        throughput_waves(64, 32, 4),
        200,
        50,
        &[
            "98f0543f2621219c",
            "1f782495e6f221ab",
            "70f821d7eaded84a",
            "f8e6b8222a9e8977",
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
        &["90f793832e3c2a61", "f55b71bc4993a3d7", "0686397a4fb1daac"],
    );
    check(
        "gate 5 mixed l2",
        gate5_mixed(LevelConsts::new(2, 2), 7),
        300,
        100,
        &["12df00ead1fb6d05", "e1bec526b53eb8dd", "cfbc60d30b5c45ce"],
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
            "d84c011961d1a619",
            "6c7716d014ce2f2f",
            "adbcda6a86b335a9",
            "f1d5c8d2b0d94134",
        ],
    );
}
