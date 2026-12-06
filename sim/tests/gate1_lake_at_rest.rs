//! Gate 1: a lake at rest over a rough bed, with dry islands, submerged
//! caves (full segments under a ceiling) and a reservoir edge, stays at
//! rest: every flux is exactly zero after every step and the state is
//! bit-identical after 10,000 steps.
//!
//! Expected value (KERNEL.md section 3, "Lake at rest"): every wet open
//! segment has head `eta`, every dry one a floor above `eta`. Hydrostatic
//! reconstruction against the opening floor makes `dP = 0` on every link
//! between open segments, exactly. A full cave segment holds
//! `cap + round((eta - ceiling) / K)` units, so its head is within `K / 2`
//! of `eta`, inside the static band `(K + 1) / 2` of its links
//! (KERNEL.md section 5), and a face at rest within its band stays at rest.
//! So every velocity stays 0, every flux 0, and the amounts never change.

mod common;
use common::*;
use fluids_sim::{GridSpec, LevelConsts, SegmentSpec, TileSet};

fn rough_lake(level: u32, nx: usize, ny: usize) -> (TileSet, usize, usize) {
    let k = LevelConsts::new(level, 1, Some(40));
    let eta = delta(1.0);
    let upd = k.units_per_delta();
    let mut columns = Vec::new();
    let (mut islands, mut caves) = (0, 0);
    for j in 0..ny {
        for i in 0..nx {
            let (x, y) = (i as f64 / nx as f64, j as f64 / ny as f64);
            // Smooth hills reaching 1.5 m plus +-0.15 m of per-cell roughness.
            let hills = 0.75 + 0.75 * ((x * 9.0).sin() * (y * 7.0).cos());
            let bed = delta(hills.min(1.55) * 0.9 + 0.3 * (hash01(i as u64, j as u64, 7) - 0.5));
            let wet = |floor: i32| (i64::from(eta - floor) * upd).max(0);
            // Reservoir column on the left edge, at the lake level.
            if i == 0 {
                let floor = bed.min(eta - delta(0.5));
                columns.push(vec![SegmentSpec {
                    floor,
                    ceiling: None,
                    amount: wet(floor),
                    fixed: true,
                }]);
                continue;
            }
            if bed > eta {
                islands += 1;
            }
            // Every 7th cell (where deep enough) is a cave: a 0.3 m void
            // under a 0.2 m slab, with open water (or air) above the slab.
            if (i * 31 + j * 17) % 7 == 0 && bed + delta(0.5) < eta {
                caves += 1;
                let ceiling = bed + delta(0.3);
                let cap = i64::from(ceiling - bed) * upd;
                let kk = k.slot_k(cap);
                let over = (i64::from(eta - ceiling) * upd + kk / 2) / kk;
                let slab = ceiling + delta(0.2);
                columns.push(vec![
                    SegmentSpec {
                        floor: bed,
                        ceiling: Some(ceiling),
                        amount: cap + over,
                        fixed: false,
                    },
                    SegmentSpec::open(slab, wet(slab)),
                ]);
                continue;
            }
            columns.push(vec![SegmentSpec::open(bed, wet(bed))]);
        }
    }
    (TileSet::new(&GridSpec { nx, ny, columns }, k), islands, caves)
}

fn check_rest(level: u32, nx: usize, ny: usize) {
    let (mut c, islands, caves) = rough_lake(level, nx, ny);
    assert!(islands > 50, "the bed must have dry islands: {islands}");
    assert!(caves > 50, "the lake must have submerged caves: {caves}");
    let dry = c
        .segment_ids()
        .iter()
        .filter(|&&(i, j, k)| c.amount(i, j, k) == 0)
        .count();
    assert!(dry > 0);
    let before = snapshot(&c);
    for _ in 0..10_000 {
        step(&mut c);
        let links = c.links();
        assert!(
            links.iter().all(|l| l.flux == 0),
            "level {level}: a flux moved at step {}",
            c.steps
        );
        assert!(
            links.iter().all(|l| l.c == 0),
            "level {level}: a velocity at step {}",
            c.steps
        );
    }
    assert_eq!(snapshot(&c), before, "level {level}: state changed");
    assert_eq!(c.ledger.boundary, 0);
    eprintln!(
        "gate 1, level {level}: {nx}x{ny}, {} segments, {} links, {islands} island cells, {caves} caves: 10000 steps, all fluxes 0, bit-identical",
        c.n_segments(),
        c.n_links()
    );
}

#[test]
fn lake_at_rest_level_0() {
    check_rest(0, 96, 64);
}

#[test]
fn lake_at_rest_level_3() {
    check_rest(3, 64, 48);
}
