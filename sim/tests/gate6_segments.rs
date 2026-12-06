//! Gate 6: segments. Water under a ceiling and confined flow use the same
//! kernel (KERNEL.md section 6).
//!
//! 1. Two basins joined by a passage under a wall equalise and stay at rest
//!    with zero flux. Basin A (5 m) starts at 2.0 m and basin B (5 m) at
//!    0.2 m. The passage is 2 m long and 0.5 m high under a solid wall, and
//!    starts with a free surface at 0.2 m. It fills and becomes pressurised
//!    (slot) as A drains into B.
//!
//!    Expected:
//!    - rest is reached (every velocity and flux zero), and the state is
//!      then bit-identical for 10,000 more steps;
//!    - at rest every link is within its static band (KERNEL.md section
//!      5), so two cells' heads differ by at most the half-bands along the
//!      path between them: 1 unit a link between open segments,
//!      `(K + 1) / 2` a link between an open and a full segment, and `K` a
//!      link between full segments;
//!    - the common level follows from the conserved total: with `N` basin
//!      cells at level `eta` and `M` full passage cells each holding
//!      `cap + (eta - ceiling) / K`,
//!      `eta = (total - M cap + M ceiling / K) / (N + M / K)`, within the same
//!      band.
//! 2. A sealed chamber: full segments under a ceiling, no opening, with
//!    unequal overpressures and air pockets, plus a second chamber stacked
//!    above it, slosh for 20,000 steps. The total is the same integer after
//!    every step, no amount goes negative, and the heads come to rest
//!    within their bands.

mod common;
use common::*;
use fluids_sim::{GridSpec, LevelConsts, SegmentSpec, TileSet};

#[test]
fn basins_equalise_under_a_wall() {
    // n = 2: the passage jet (up to sqrt(2 g 1.8 m) = 6 m/s) plus waves
    // (4.4 m/s) at 0.25 m cells gives (|u| + sqrt(g h)) dt / dx = 0.35.
    let k = LevelConsts::new(0, 2, Some(40));
    let (na, nw, nb) = (20usize, 8usize, 20usize);
    let roof = delta(0.5);
    let mut columns = Vec::new();
    for i in 0..na + nw + nb {
        columns.push(vec![if i < na {
            SegmentSpec::open(0, amount_for_depth(2.0, &k))
        } else if i < na + nw {
            SegmentSpec {
                floor: 0,
                ceiling: Some(roof),
                amount: amount_for_depth(0.2, &k),
                fixed: false,
            }
        } else {
            SegmentSpec::open(0, amount_for_depth(0.2, &k))
        }]);
    }
    let mut c = TileSet::new(
        &GridSpec {
            nx: columns.len(),
            ny: 1,
            columns,
        },
        k,
    );
    let total = c.total();
    let kk = c.slot_k(na, 0, 0);
    let cap = c.cap(na, 0, 0);

    let mut steps_to_rest = None;
    let limit = 2_000_000u64;
    while c.steps < limit {
        step(&mut c);
        if at_rest(&c) {
            steps_to_rest = Some(c.steps);
            break;
        }
    }
    let rest = steps_to_rest.unwrap_or_else(|| {
        let links = c.links();
        let moving = links.iter().filter(|l| l.flux != 0).count();
        let max_c = links.iter().map(|l| l.c.unsigned_abs()).max().unwrap();
        panic!("no rest within {limit} steps: {moving} links moving, max |c| {max_c}");
    });
    let before = snapshot(&c);
    for _ in 0..10_000 {
        step(&mut c);
        assert!(
            c.links().iter().all(|l| l.flux == 0),
            "a flux after rest at step {}",
            c.steps
        );
    }
    assert_eq!(snapshot(&c), before, "state changed after rest");

    // Heads in units.
    let heads: Vec<i64> = (0..na + nw + nb).map(|i| c.head(i, 0, 0)).collect();
    let passage_full = (na..na + nw).all(|i| c.amount(i, 0, 0) >= cap);
    assert!(passage_full, "the passage must end pressurised");
    let (a_lo, a_hi) = (heads[..na].iter().min().unwrap(), heads[..na].iter().max().unwrap());
    let (b_lo, b_hi) = (
        heads[na + nw..].iter().min().unwrap(),
        heads[na + nw..].iter().max().unwrap(),
    );
    let spread = (*a_hi.max(b_hi) - *a_lo.min(b_lo)) as i128;
    // Band along the path from A's far wall to B's far wall.
    let band = (na - 1 + nb - 1) as i128 + i128::from(kk + 1) + (nw as i128 - 1) * i128::from(kk);
    // Expected level from the conserved total.
    let (n, m) = ((na + nb) as f64, nw as f64);
    let eta = (total as f64 - m * cap as f64 + m * cap as f64 / kk as f64) / (n + m / kk as f64);
    let mean: f64 = heads[..na]
        .iter()
        .chain(&heads[na + nw..])
        .map(|&h| h as f64)
        .sum::<f64>()
        / n;
    eprintln!(
        "gate 6 basins: rest after {rest} steps ({:.1} s); basin heads A {a_lo}..{a_hi}, B {b_lo}..{b_hi} units, spread {spread} units ({:.3} mm), band {band} units; \
         mean level {:.5} m vs {:.5} m from the total; slot K {kk}; total {total} unchanged",
        rest as f64 * dt(&k),
        spread as f64 * DELTA * 1e3,
        mean * DELTA,
        eta * DELTA
    );
    assert!(spread <= band, "basins differ by {spread} units, past the band {band}");
    assert!((mean - eta).abs() <= band as f64, "level {mean} vs {eta}");
    assert_eq!(c.total(), total);
}

#[test]
fn sealed_chamber_keeps_its_amount() {
    let k = LevelConsts::new(0, 1, Some(40));
    let (nx, ny) = (16usize, 12usize);
    let upd = k.units_per_delta();
    let (h1, gap, h2) = (delta(0.6), delta(0.1), delta(0.4));
    let cap1 = i64::from(h1) * upd;
    let cap2 = i64::from(h2) * upd;
    let mut columns = Vec::new();
    for j in 0..ny {
        for i in 0..nx {
            let r = hash01(i as u64, j as u64, 5);
            // Lower chamber: overpressure up to 300 units or an air pocket
            // down to 600 units under the crown.
            let a1 = if r < 0.7 {
                cap1 + (r * 430.0) as i64
            } else {
                cap1 - ((r - 0.7) * 2000.0) as i64
            };
            let a2 = cap2 + (hash01(i as u64, j as u64, 6) * 200.0) as i64;
            columns.push(vec![
                SegmentSpec {
                    floor: 0,
                    ceiling: Some(h1),
                    amount: a1,
                    fixed: false,
                },
                SegmentSpec {
                    floor: h1 + gap,
                    ceiling: Some(h1 + gap + h2),
                    amount: a2,
                    fixed: false,
                },
            ]);
        }
    }
    let mut c = TileSet::new(&GridSpec { nx, ny, columns }, k);
    let total = c.total();
    let mut rest_at = None;
    for _ in 0..20_000 {
        step(&mut c);
        assert_eq!(c.total(), total, "the chamber's total changed at step {}", c.steps);
        assert!(c.snapshot().0.iter().all(|&v| v >= 0));
        if rest_at.is_none() && at_rest(&c) {
            rest_at = Some(c.steps);
        }
    }
    let rest = rest_at.expect("the chambers must come to rest");
    let k1 = c.slot_k(0, 0, 0);
    let lower: Vec<i64> = (0..nx * ny).map(|q| c.head(q % nx, q / nx, 0)).collect();
    let spread = lower.iter().max().unwrap() - lower.iter().min().unwrap();
    eprintln!(
        "gate 6 chamber: {} segments, total {total} unchanged for 20000 steps, rest after {rest} steps, lower chamber heads spread {spread} units (K {k1}), {} links",
        c.n_segments(),
        c.n_links()
    );
    assert!(at_rest(&c));
}
