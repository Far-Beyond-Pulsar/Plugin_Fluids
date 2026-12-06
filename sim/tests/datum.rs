//! The chart's datum is arbitrary: lowering every height (floors and
//! ceilings) by the same amount gives the same amounts, velocities,
//! remainders and fluxes after every step.
//!
//! Expected (KERNEL.md section 2): the scheme reads heights only through
//! differences (`dP`, depths in an opening, `h_up`) and comparisons with the
//! opening (`max`, `min` against `zf` and `zc`), and an open ceiling stays
//! open. Each of these is unchanged by a common shift, so the state is
//! bit-identical. The advection neighbours are chosen by the overlap of
//! openings, which a shift does not change either: this is what failed
//! before, when an open overlap was `OPEN - zf` in 64 bits and overflowed
//! for floors below the datum.
//!
//! The scene has caves (full segments), dry islands, a ledge and a dam
//! break, so every head branch is reached, with the floors 5 m below the
//! datum in the shifted copy (the unshifted floors are 0 to 1.1 m).

mod common;
use common::*;
use fluids_sim::{GridSpec, LevelConsts, SegmentSpec, TileSet};

fn scene(shift: i32) -> TileSet {
    let (nx, ny) = (24usize, 20usize);
    let k = LevelConsts::new(0, 2, Some(40));
    let upd = k.units_per_delta();
    let mut columns = Vec::new();
    for j in 0..ny {
        for i in 0..nx {
            let bed = delta(0.2 * hash01(i as u64, j as u64, 9) + if (i / 4 + j / 3) % 5 == 0 { 0.9 } else { 0.0 });
            let level = if i < nx / 3 { delta(1.2) } else { delta(0.3) };
            let wet = |floor: i32| (i64::from(level - floor) * upd).max(0);
            if i == 17 && j == 10 {
                columns.push(vec![SegmentSpec::open(delta(2.0) + shift, amount_for_depth(0.3, &k))]);
            } else if (i * 5 + j * 3) % 7 == 0 {
                let ceiling = bed + delta(0.4);
                columns.push(vec![
                    SegmentSpec {
                        floor: bed + shift,
                        ceiling: Some(ceiling + shift),
                        amount: wet(bed).min(i64::from(ceiling - bed) * upd),
                        fixed: false,
                    },
                    SegmentSpec::open(ceiling + delta(0.1) + shift, wet(ceiling + delta(0.1))),
                ]);
            } else {
                columns.push(vec![SegmentSpec::open(bed + shift, wet(bed))]);
            }
        }
    }
    TileSet::with_tile(&GridSpec { nx, ny, columns }, k, 8)
}

#[test]
fn lowering_the_datum_changes_no_bit() {
    let mut a = scene(0);
    let mut b = scene(delta(-5.0));
    for _ in 0..300 {
        step(&mut a);
        step(&mut b);
        assert_eq!(snapshot(&a), snapshot(&b), "differs at step {}", a.steps);
    }
    let moving = a.links().iter().filter(|l| l.flux != 0).count();
    eprintln!("datum: 300 steps, floors 5 m lower, bit-identical; {moving} links moving at the end");
    assert!(moving > 100);
}
