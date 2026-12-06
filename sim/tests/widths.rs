//! Widths at the ends of the range (UNITS.md, "Widths on the step's path").
//! At level 0 and at the coarsest level, with the most substeps the step
//! policy gives an 11 km column, a scene at the edges of every bound:
//! - an 11 km ocean on floors one delta above `-HEIGHT_LIMIT`, its links
//!   kicked to the clamp velocity, beside a dry drop on the same floor;
//! - a full cave 1 m high on the same floor (`K` = 23,500), which the
//!   ocean pressurises by thousands of units over its capacity (a slot head
//!   saturating at `HEIGHT_LIMIT` is
//!   `kernel::tests::heads_and_gravity_saturate`: a stable flow does not
//!   drive a head past the highest head around it, and a stiffer slot
//!   rests against the ocean by the static rule);
//! - a lake whose surface is one delta under `HEIGHT_LIMIT`, beside the
//!   ocean's open column 131 km below it.
//!
//! Expected: no arithmetic overflows (run in debug, where Rust checks every
//! operation, as well as in release), the ledger holds after every step,
//! no amount goes negative, and the step's bits do not depend on the
//! thread count. At level 0 the ocean pressurises the cave.
//!
//! At level 17 it does not, and that is a known defect of the explicit
//! friction, not of the widths: on the cave's 1 m opening a 32.8 km cell
//! has `kappa = Kf / h_bar` = 200 a Courant, gravity gives the link
//! `c` = 0.09 a step, and the explicit Chezy decrement `kappa c^2` = 1.7 is
//! more than `c`, so the clamp that keeps friction from reversing a flow
//! sets `c` to zero every step. The steady flow is `sqrt(G dP / kappa)` =
//! 0.021. A semi-implicit decrement (`c / (1 + kappa |c_old|)`, Bates et
//! al. 2010) reaches it at any `kappa`; KERNEL.md section 7 hands it to the
//! friction law's change.

mod common;
use common::*;
use fluids_sim::units::{C_MAX, HEIGHT_LIMIT, MAX_LEVEL};
use fluids_sim::{GridSpec, LevelConsts, Schedule, SegmentSpec, TileSet};

fn scene(level: u32) -> TileSet {
    // 11 km at (|u| + sqrt(g h)) dt / dx <= 1/2: sqrt(g 11 km) = 328 m/s and
    // dt / dx = 1 / (15 n) at every level, so n >= 44.
    let k = LevelConsts::new(level, 64, Some(40));
    let deep = -HEIGHT_LIMIT + 1;
    let ocean = i64::from(delta(11_000.0));
    let roof = deep + delta(1.0);
    let (nx, ny) = (12usize, 4usize);
    let mut columns = Vec::new();
    for _ in 0..ny {
        for i in 0..nx {
            columns.push(match i {
                0..4 => vec![SegmentSpec::open(deep, ocean)],
                4 | 5 => vec![SegmentSpec::open(deep, 0)],
                6 => vec![
                    SegmentSpec {
                        floor: deep,
                        ceiling: Some(roof),
                        amount: i64::from(roof - deep),
                        fixed: false,
                    },
                    SegmentSpec::open(roof, 0),
                ],
                _ => vec![SegmentSpec::open(HEIGHT_LIMIT - 1001, 1000)],
            });
        }
    }
    let mut c = TileSet::with_tile(&GridSpec { nx, ny, columns }, k, 4);
    for l in c.links() {
        if l.a.0 < 4 {
            c.set_velocity(l.id, C_MAX);
        }
    }
    c
}

#[test]
fn the_ends_of_every_range_step_without_overflow() {
    for level in [0, MAX_LEVEL] {
        let mut a = scene(level);
        let mut b = scene(level);
        let total = a.total();
        let mut cave_top = i64::MIN;
        for _ in 0..300 {
            step(&mut a);
            b.step_with(Schedule::Threads(3));
            assert_eq!(snapshot(&a), snapshot(&b), "level {level}, step {}", a.steps);
            assert_eq!(a.total(), total);
            assert!(a.snapshot().0.iter().all(|&v| v >= 0));
            cave_top = cave_top.max(a.head(6, 0, 0));
        }
        let moving = a.links().iter().filter(|l| l.flux != 0).count();
        eprintln!(
            "widths, level {level}: 300 steps, total {total} base units unchanged, cave head up to {} delta above its ceiling, {moving} links moving",
            cave_top - i64::from(-HEIGHT_LIMIT + 1 + delta(1.0))
        );
        if level == 0 {
            assert!(
                cave_top > i64::from(-HEIGHT_LIMIT + 1 + delta(1.0)),
                "the ocean must pressurise the cave"
            );
        }
    }
}
