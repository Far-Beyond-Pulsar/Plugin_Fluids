//! Remainders (UNITS.md, "Amounts"). At level 3 a segment's amount is `V`
//! level units of 64 base units plus a remainder under one level unit.
//! Hand-overs add and remove base units between steps (`add_base`), and the
//! level steps in between.
//!
//! Expected, exactly: after every hand-over and every step the total in
//! base units is the initial total plus what the hand-overs booked, the
//! ledger holds, every remainder is under `4^L`, and a step changes no
//! remainder (it moves whole level units only).

mod common;
use common::*;
use fluids_sim::{GridSpec, LevelConsts, SegmentSpec, TileSet};

#[test]
fn hand_overs_and_steps_keep_the_ledger_exact() {
    let level = 3;
    let k = LevelConsts::new(level, 4);
    let (nx, ny) = (24usize, 10usize);
    let mut columns = Vec::new();
    for j in 0..ny {
        for i in 0..nx {
            let bed = delta(0.2 * hash01(i as u64, j as u64, 1));
            let level_m = if i < nx / 2 { 1.5 } else { 0.5 };
            let wet = i64::from((delta(level_m) - bed).max(0));
            columns.push(if (i + 2 * j) % 7 == 0 {
                vec![
                    SegmentSpec {
                        floor: bed,
                        ceiling: Some(bed + delta(0.3)),
                        amount: wet.min(i64::from(delta(0.3))),
                        fixed: false,
                    },
                    SegmentSpec::open(bed + delta(0.4), (wet - i64::from(delta(0.4))).max(0)),
                ]
            } else {
                vec![SegmentSpec::open(bed, wet)]
            });
        }
    }
    let mut c = TileSet::with_tile(&GridSpec { nx, ny, columns }, k, &water(40), 8);
    let unit = k.base_per_unit();
    let ids = c.segment_ids();
    let start = c.total();
    let mut booked = 0i128;
    let mut s = 0x2545_F491_4F6C_DD1Du64;
    let mut next = || {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        s
    };
    let rems = |c: &TileSet| ids.iter().map(|&(i, j, kk)| c.remainder(i, j, kk)).collect::<Vec<_>>();
    for round in 0..200 {
        for _ in 0..20 {
            let (i, j, kk) = ids[(next() % ids.len() as u64) as usize];
            // Up to three level units either way, never below zero.
            let d = (next() % (6 * unit)) as i128 - 3 * unit as i128;
            let d = d.max(-c.amount_base(i, j, kk));
            c.add_base(i, j, kk, d);
            booked += d;
            assert!(c.remainder(i, j, kk) < unit);
        }
        assert_eq!(c.total(), start + booked, "round {round}");
        let sum: i128 = ids.iter().map(|&(i, j, kk)| c.amount_base(i, j, kk)).sum();
        assert_eq!(sum, c.total());
        let before = rems(&c);
        step(&mut c);
        assert_eq!(rems(&c), before, "a step changed a remainder");
        assert_eq!(c.total(), start + booked);
    }
    let held = rems(&c).iter().filter(|&&r| r != 0).count();
    let moving = c.links().iter().filter(|l| l.flux != 0).count();
    eprintln!(
        "remainders, level {level}: 200 rounds of 20 hand-overs and a step, {booked} base units booked, total exact; {held} of {} segments hold a remainder, {moving} links moving",
        ids.len()
    );
    assert!(held > 0 && moving > 0);
}
