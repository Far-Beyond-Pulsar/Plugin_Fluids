//! Frictionless scenes step to the same bits as before the component
//! model and the semi-implicit friction: the state hashes recorded on the
//! kernel at commit 9598ba8 (the dense path and the general path at levels
//! 0, 1 and 3, dam breaks and sloshing basins). A one-substance tile is
//! the kernel exactly.

mod common;
use common::*;
use fluids_sim::units::{C_MAX, OPEN};
use fluids_sim::{Fluid, GridSpec, LevelConsts, SegmentSpec, TileSet};

/// FNV-1a over the snapshot (amounts, velocities, remainders, fluxes).
fn fnv(c: &TileSet) -> u64 {
    let (a, b, r, f) = c.snapshot();
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for v in a.iter().chain(&b).chain(&r).chain(&f) {
        for byte in v.to_le_bytes() {
            h ^= u64::from(byte);
            h = h.wrapping_mul(0x100_0000_01b3);
        }
    }
    h
}

/// Gate 5's scene: dense and general columns, caves, a reservoir edge,
/// thin films, ledges, and every 13th wet open segment kicked outward at
/// the clamp.
pub fn mixed_scene(k: LevelConsts, fluid: &Fluid) -> TileSet {
    let (nx, ny) = (40usize, 32usize);
    let mut columns = Vec::new();
    for j in 0..ny {
        for i in 0..nx {
            let bed = delta(0.2 * hash01(i as u64, j as u64, 3) + if (i / 5 + j / 4) % 6 == 0 { 0.9 } else { 0.0 });
            let level = if i < nx / 3 { delta(1.2) } else { delta(0.3) };
            let wet = |floor: i32| (i64::from(level - floor)).max(0);
            if i % 9 == 4 && j % 9 == 4 && i > nx / 2 {
                columns.push(vec![SegmentSpec::open(delta(2.0), amount_for_depth(0.3))]);
            } else if i == nx - 1 {
                columns.push(vec![SegmentSpec {
                    floor: bed,
                    ceiling: None,
                    amount: wet(bed),
                    fixed: true,
                }]);
            } else if (i * 7 + j * 3) % 11 == 0 {
                let ceiling = bed + delta(0.4);
                columns.push(vec![
                    SegmentSpec {
                        floor: bed,
                        ceiling: Some(ceiling),
                        amount: wet(bed).min(i64::from(ceiling - bed)),
                        fixed: false,
                    },
                    SegmentSpec::open(ceiling + delta(0.1), wet(ceiling + delta(0.1))),
                ]);
            } else {
                let a = wet(bed);
                columns.push(vec![SegmentSpec::open(
                    bed,
                    if a == 0 && (i + j) % 3 == 0 { 2 } else { a },
                )]);
            }
        }
    }
    let mut c = TileSet::new(&GridSpec { nx, ny, columns }, k, fluid);
    let links = c.links();
    for &s in c.segment_ids().iter().step_by(13) {
        let (i, j, kk) = s;
        if c.amount(i, j, kk) == 0 || c.cap(i, j, kk) != i64::from(OPEN) {
            continue;
        }
        for l in &links {
            if l.a == s {
                c.set_velocity(l.id, C_MAX);
            } else if l.b == s {
                c.set_velocity(l.id, -C_MAX);
            }
        }
    }
    c
}

fn hashes(mut c: TileSet, steps: u64, every: u64) -> Vec<String> {
    let mut out = vec![];
    for s in 1..=steps {
        step(&mut c);
        if s % every == 0 {
            out.push(format!("{:016x}", fnv(&c)));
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
fn frictionless_scenes_keep_their_bits() {
    let w = water(0);
    check(
        "mixed_frictionless",
        mixed_scene(LevelConsts::new(0, 2), &w),
        400,
        100,
        &["0377d5cadfc8abe7", "cf172b72d3af33e8", "2f3fd8ff1619fcbb", "c16effa9a98c94b7"],
    );
    for level in [0u32, 3] {
        check(
            &format!("mixed_frictionless_l{level}_n4"),
            mixed_scene(LevelConsts::new(level, 4), &w),
            300,
            100,
            &["d278209032d372b2", "de7a8e0db2497197", "6fba301824d09f2f"],
        );
    }
    let k = LevelConsts::new(1, 4);
    check(
        "stoker_l1",
        channel(k, &w, 200, |_| 0.0, |x| if x < 50.0 { 1.0 } else { 0.1 }),
        900,
        300,
        &["030c5a71d4b6e5f0", "33dde03cd3342c11", "0ae3742e47092380"],
    );
    check(
        "ritter_l1",
        channel(k, &w, 200, |_| 0.0, |x| if x < 50.0 { 1.0 } else { 0.0 }),
        900,
        300,
        &["52e28fc9587dc1ee", "60442eb92e874505", "81b4cad482ba8011"],
    );
    let pi = std::f64::consts::PI;
    check(
        "slosh_res",
        channel(LevelConsts::new(0, 1), &w, 128, |_| 0.0, |x| 2.0 + 0.01 * (pi * x / 32.0).cos()),
        3000,
        1000,
        &["1462a2c9903c59a3", "c8fd83088b432668", "ccdaf710d1257acf"],
    );
    check(
        "slosh_lin",
        channel(LevelConsts::new(0, 2), &w, 128, |_| 0.0, |x| 20.0 + 0.25 * (pi * x / 32.0).cos()),
        3000,
        1000,
        &["c5a0c59cf97ad096", "3c2643b8082ff3c4", "b6b903cd65a21a2b"],
    );
}
