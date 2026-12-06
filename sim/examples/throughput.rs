//! Gate 7: column-steps a second on one core, in release.
//!
//! `cargo run --release --example throughput`. Three states of a 512 x 512
//! single-segment grid at level 0 (0.25 m cells), one substep a tick:
//! - moving: a wet dam break over a rough bed with friction, every link
//!   carrying flux (the kernel's full cost);
//! - at rest: a lake at rest (what a tile costs before step 3 puts it to
//!   sleep);
//! - caves: the moving state with every 4th column a cave under a slab
//!   (two segments, more links a column).

use fluids_sim::{Columns, GridSpec, LevelConsts, SegmentSpec};
use std::time::Instant;

const N: usize = 512;

fn grid(moving: bool, caves: bool) -> Columns {
    let k = LevelConsts::new(0, 1, Some(40));
    let d = |m: f64| (m * 16384.0).round() as i32;
    let mut columns = Vec::with_capacity(N * N);
    for j in 0..N {
        for i in 0..N {
            let h = ((i * 7919 + j * 104_729) % 1000) as f64 / 1000.0;
            let bed = d(0.1 * h);
            let level = if moving && i < N / 2 { d(1.0) } else { d(0.4) };
            let wet = |f: i32| i64::from((level - f).max(0));
            if caves && (i + j) % 4 == 0 {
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
    Columns::new(&GridSpec { nx: N, ny: N, columns }, k)
}

fn measure(name: &str, mut c: Columns, steps: u32) {
    for _ in 0..20 {
        c.step();
    }
    let t = Instant::now();
    for _ in 0..steps {
        c.step();
    }
    let s = t.elapsed().as_secs_f64();
    assert!(c.ledger_holds());
    let moving = c.flux.iter().filter(|&&f| f != 0).count();
    let rate = (N * N) as f64 * f64::from(steps) / s;
    println!(
        "{name:8}: {} segments, {} links ({moving} moving), {steps} steps in {s:.3} s: {:.1} M column-steps/s ({:.1} ns a column-step)",
        c.n_segments(),
        c.n_links,
        rate / 1e6,
        1e9 / rate
    );
}

fn main() {
    measure("moving", grid(true, false), 200);
    measure("at rest", grid(false, false), 200);
    measure("caves", grid(true, true), 200);
}
