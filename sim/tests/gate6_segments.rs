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
//!    - rest is reached (every velocity and flux zero) by the bound below,
//!      and the state is then bit-identical for 10,000 more steps;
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
//!    above it, slosh until rest. The total is the same integer after every
//!    step, no amount goes negative, every link is at rest by the bound
//!    below, and the state is then bit-identical for 10,000 more steps.
//!
//! The rest bound. In Courant units a step, semi-implicit Chezy friction
//! (KERNEL.md section 7) takes `c' = c* / (1 + kappa |c_old|)` with
//! `kappa = Kf / h_bar` (`Kf = r 2^(L - 28)` per delta of depth, `r` the
//! substance's friction factor), so it removes
//! `kappa c* |c_old| / (1 + kappa |c_old|)` a step. The kernel computes
//! that from below by at most a fraction `eps` of it while `|c_old| >=
//! c_th` and rounds the decrement up. `eps` (`common::friction_shortfall`)
//! is the sum of `tau`'s losses (four normalisations of `3 x 2^-31`, one
//! count of its Q32, one count of the transport velocity) and the series
//! factor's shortfall (`t + 2^32 t^5` counts of `W`). Near the threshold
//! `tau` is small: in the basins `tau = kappa c_th` is about 21 counts of
//! Q32, so `eps` is about 1/21 there; in the chamber about 1/250. (The
//! bound before the series form took `eps = 2^-13` from the transport
//! velocity alone, which left out `tau`'s own count and the reciprocal
//! form's two counts of `W`.) The static rule (KERNEL.md section 5) zeroes a face
//! whose heads are within its band and whose energy `h_bar c^2 / 2G` is
//! under half the band, that is `|c| < c_th = sqrt(G band / h_bar)`.
//! Both get worse as `h_bar` grows and the band shrinks, so over every link
//! `kappa >= Kf / h_max` and `c_th >= sqrt(2 G / h_max)` with `h_max` the
//! deepest opening and 2 the smallest band (two open sides). The factor
//! `kappa / (1 + kappa A)` grows with `kappa`, so the smallest `kappa`
//! bounds it from below too.
//!
//! Friction alone takes a link's velocity amplitude `A` (the peak of an
//! oscillation, or a steady speed, at most `C_MAX` = 1/2) down by
//! `dA/dn <= -(1 - eps) beta kappa A^2 / (1 + kappa / 2)`, with `beta = 1`
//! for a steady flow and `beta = <|sin|^3> = 4 / (3 pi)` for a sinusoidal
//! one. So `1 / A_n > (1 - eps) beta kappa n / (1 + kappa / 2)` whatever
//! the start: after
//! `N = 3 pi (1 + kappa / 2) / (4 kappa c_th (1 - eps))` steps every
//! amplitude is under `c_th`. The total energy (potential plus kinetic) is
//! then under half the smallest band on every face, so no one-unit transfer
//! lowers the potential and every face meets the static rule: the state is
//! at rest by step `N`. Advection, the outflow limiter and the truncation of
//! the transport velocity only take energy out, so they shorten the time
//! and never lengthen it. The assertions use `N` from the run's constants.
//! Against the explicit decrement the semi-implicit law replaced (`kappa
//! c^2`, at least one count), the bound gains the factor
//! `(1 + kappa / 2) / (1 - eps)`, about 1.05 here.
//!
//! What the measured times show. Both scenes rest three to four orders of
//! magnitude under `N` (chamber 12,114 of 3.99e7, basins 213,744 of
//! 1.03e9; 11,657 and 195,051 with the reciprocal form of the factor alone,
//! 19,056 and 198,665 with the explicit decrement),
//! for two reasons the bound leaves out. It takes the worst link
//! everywhere, while a link between full segments has a band of `2K` (`K`
//! 9 and 45 here), so its `c_th` is `sqrt(K)` larger, and its opening is a
//! segment's height, not the deepest head. And friction is not the main
//! loss: the chamber's last motion is a circulation around a ring of full
//! segments whose neighbours already rest, and the momentum-conservative
//! advection (KERNEL.md section 2) relaxes such a face toward its resting
//! neighbours by `h_up / (2 h_bar)`, a half, of the difference a step, a
//! linear decay.

mod common;
use common::*;
use fluids_sim::{GridSpec, LevelConsts, SegmentSpec, TileSet};

#[test]
fn basins_equalise_under_a_wall() {
    // n = 2: the passage jet (up to sqrt(2 g 1.8 m) = 6 m/s) plus waves
    // (4.4 m/s) at 0.25 m cells gives (|u| + sqrt(g h)) dt / dx = 0.35.
    let (mut c, (na, nw, nb)) = basins(fluids_sim::tiles::TILE);
    let k = c.consts;
    let total = c.total();
    let kk = c.slot_k(na, 0, 0);
    let cap = c.cap(na, 0, 0);

    // Every floor is 0, so no opening is deeper than the highest head
    // reached over the run (a passage head counts its slot pressure, which
    // only makes the bound larger).
    let deepest = |c: &TileSet| (0..na + nw + nb).map(|i| c.head(i, 0, 0)).max().unwrap();
    let mut h_max = deepest(&c);
    let mut steps_to_rest = None;
    while c.steps < rest_bound(&k, h_max) {
        step(&mut c);
        h_max = h_max.max(deepest(&c));
        if at_rest(&c) {
            steps_to_rest = Some(c.steps);
            break;
        }
    }
    let bound = rest_bound(&k, h_max);
    let rest = steps_to_rest.unwrap_or_else(|| {
        let links = c.links();
        let moving = links.iter().filter(|l| l.flux != 0).count();
        let max_c = links.iter().map(|l| l.c.unsigned_abs()).max().unwrap();
        panic!("no rest by the bound {bound}: {moving} links moving, max |c| {max_c}");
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
        "gate 6 basins: rest after {rest} steps ({:.1} s), bound {bound} (h_max {h_max} delta, ratio {:.2e}); basin heads A {a_lo}..{a_hi}, B {b_lo}..{b_hi} units, spread {spread} units ({:.3} mm), band {band} units; \
         mean level {:.5} m vs {:.5} m from the total; slot K {kk}; total {total} unchanged",
        rest as f64 * dt(&k),
        rest as f64 / bound as f64,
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
    let k = LevelConsts::new(0, 1);
    let (nx, ny) = (16usize, 12usize);
    let (h1, gap, h2) = (delta(0.6), delta(0.1), delta(0.4));
    let cap1 = i64::from(h1);
    let cap2 = i64::from(h2);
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
    let mut c = TileSet::new(&GridSpec { nx, ny, columns }, k, &water(40));
    let total = c.total();
    // No head reaches past a ceiling's depth into an opening: the deepest
    // opening is the lower chamber's height.
    let bound = rest_bound(&k, i64::from(h1.max(h2)));
    let mut rest_at = None;
    while c.steps < bound {
        step(&mut c);
        assert_eq!(c.total(), total, "the chamber's total changed at step {}", c.steps);
        assert!(c.snapshot().0.iter().all(|&v| v >= 0));
        if at_rest(&c) {
            rest_at = Some(c.steps);
            break;
        }
    }
    let rest = rest_at.unwrap_or_else(|| panic!("the chambers must come to rest by the bound {bound}"));
    let before = snapshot(&c);
    for _ in 0..10_000 {
        step(&mut c);
        assert!(at_rest(&c), "a flux after rest at step {}", c.steps);
    }
    assert_eq!(snapshot(&c), before, "state changed after rest");
    assert_eq!(c.total(), total);
    let k1 = c.slot_k(0, 0, 0);
    let lower: Vec<i64> = (0..nx * ny).map(|q| c.head(q % nx, q / nx, 0)).collect();
    let spread = lower.iter().max().unwrap() - lower.iter().min().unwrap();
    eprintln!(
        "gate 6 chamber: {} segments, {} links, total {total} unchanged, rest after {rest} steps, bound {bound} (ratio {:.2e}), lower chamber heads spread {spread} units (K {k1})",
        c.n_segments(),
        c.n_links(),
        rest as f64 / bound as f64
    );
}
