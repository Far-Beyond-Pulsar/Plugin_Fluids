//! Substance gate 3, dilute: a tracer at about 1e-4 of the mixture moves
//! with a flux of a few units a step.
//!
//! The channel: a ring of `n` cells of `V = 2^14` liquid units each, the
//! first `k` holding 2 units of dye (1.2e-4 of the mixture), every cell
//! sending `F = 3` units to the right a step, so every volume stays `V`
//! and exact linear upwind (`a' = a (1 - nu) + a_up nu`, `nu = F / V`)
//! is the reference. A dye share is `2 x 3 / 2^14 = 3.7e-4` units a step:
//! rounding each step on its own never moves it. With the carried
//! remainders it must move at the flux's speed.
//!
//! Derivations (SUBSTANCES.md 6.1). For the dye row of cell `i` and its
//! right link, each step `Y = q + lambda - lambda'` exactly, with `q` the
//! share `a_i F / V` to within `2^-48` (one floor in Q48) and `|lambda|
//! < 1`. A row starts at zero when dye first reaches a cell and is kept
//! (a ghost row) when the dye leaves, so the remainders telescope over
//! the whole run: the units that crossed link `i` differ from the summed
//! shares by `-lambda_i(t)`, under one unit. No row is evicted here (four
//! inline slots, two substances): the test asserts it.
//!
//! - **Centroid.** Units crossing link `i` raise the first moment by one
//!   each, and the shares sum over cells to `M F / V` a step whatever the
//!   distribution, as in exact upwind. So
//!   `|moment_t - moment_0 - t M nu| < R + t n 2^-48`, `R` the number of
//!   cells with a dye row, and the centroid is within `(R + t n 2^-48) / M`
//!   cells of the exact `c_0 + t nu`.
//! - **Front.** Let `W_j` be the dye past link `j`. Upwind gives
//!   `W' = W + nu (W_up - W) + (lambda - lambda')`. So the error against
//!   exact upwind is
//!   `e_t = -lambda_t + sum_s (A^(t-1-s) - A^(t-s)) lambda_s` with `A` the
//!   upwind operator (`lambda_0 = 0`), and
//!   `|e_t| < 1 + sum_{k=0}^{t-2} ||A^k (I - A)||_inf`. The norm sum is
//!   computed from `A`'s kernel; it grows like `sqrt(nu t)`, not like `t`.

// Rows, links and their remainders are indexed together by link.
#![allow(clippy::needless_range_loop)]

mod subst;
use fluids_sim::{Cell, Phase};
use subst::*;

#[test]
#[cfg_attr(debug_assertions, ignore = "60,000 steps: run with --release")]
fn a_dilute_tracer_moves_at_the_flux_speed() {
    let t = compiled();
    let (n, k, v, flux, dye_units) = (96usize, 20usize, 1i64 << 14, 3i64, 2i64);
    let (water, dye) = (t.id("water").unwrap(), t.id("dye").unwrap());
    let cells: Vec<Cell> = (0..n)
        .map(|i| {
            let mut c = Cell::new();
            let d = if i < k { dye_units } else { 0 };
            c.add_mass(&t, water, (v - d) as u128 * 1_000_000, 290_000);
            if d > 0 {
                c.add_mass(&t, dye, d as u128 * 1_000_000, 290_000);
            }
            c
        })
        .collect();
    let mut ring = Ring::new(cells, Phase::Liquid);
    let units = |c: &Cell| c.find(dye).map_or(0, |j| c.slot(j).amount);
    let m_total = (k as i64 * dye_units) as f64;
    let nu = flux as f64 / v as f64;
    let moment = |r: &Ring| (0..n).map(|i| i as f64 * units(&r.cells[i]) as f64).sum::<f64>();
    let m0 = moment(&ring);

    // Exact upwind (no wrap within the run: checked below) and the kernel
    // u_k = A^k (I - A) delta, whose l1 norms bound the front error.
    let mut exact: Vec<f64> = (0..n).map(|i| if i < k { dye_units as f64 } else { 0.0 }).collect();
    let mut u = vec![0.0f64; 400];
    u[0] = nu;
    u[1] = -nu;
    let mut s_norm = 0.0f64;

    let steps = 60_000;
    let f = [0i64, flux];
    let (mut worst_front, mut worst_centroid, mut worst_front_bound) = (0.0f64, 0.0f64, 0.0f64);
    let mut rows = 0usize;
    for s in 1..=steps {
        let fs = vec![f; n];
        ring.step(&t, &fs);
        let prev = exact.clone();
        for i in 0..n {
            exact[i] = prev[i] * (1.0 - nu) + prev[(i + n - 1) % n] * nu;
        }
        // ||A^(s-2) (I - A)|| joins the sum once s >= 2.
        if s >= 2 {
            s_norm += u.iter().map(|x| x.abs()).sum::<f64>();
            for j in (1..u.len()).rev() {
                u[j] = u[j] * (1.0 - nu) + u[j - 1] * nu;
            }
            u[0] *= 1.0 - nu;
        }
        if s % 500 == 0 || s == steps {
            assert_eq!(
                (0..n).map(|i| units(&ring.cells[i])).sum::<i64>(),
                k as i64 * dye_units,
                "dye is exact"
            );
            // Centroid.
            rows = ring.cells.iter().filter(|c| c.find(dye).is_ok()).count();
            let cbound = (rows as f64 + s as f64 * n as f64 * 2f64.powi(-48)) / m_total;
            let got = (moment(&ring) - m0) / m_total;
            let want = s as f64 * nu;
            assert!(
                (got - want).abs() < cbound,
                "step {s}: centroid moved {got} cells against {want} (bound {cbound})"
            );
            worst_centroid = worst_centroid.max((got - want).abs());
            // Front: dye past every link against exact upwind.
            let bound = 1.0 + s_norm;
            let (mut w, mut we) = (0.0f64, 0.0f64);
            for j in (0..n - 1).rev() {
                w += units(&ring.cells[j + 1]) as f64;
                we += exact[j + 1];
                let e = (w - we).abs();
                assert!(
                    e < bound,
                    "step {s}: {e} units past link {j} from exact upwind (bound {bound})"
                );
                worst_front = worst_front.max(e);
            }
            worst_front_bound = bound;
        }
    }
    // The exact solution has not wrapped: its mass past cell n - 8 is nil.
    assert!(exact[n - 8..].iter().sum::<f64>() < 1e-12);
    assert_eq!(ring.scratch.relaxed, 0, "no rounding relaxed");
    assert_eq!(ring.scratch.evicted + ring.evicted, 0, "no remainder row evicted");
    let moved = (moment(&ring) - m0) / m_total;
    eprintln!(
        "gate 3 dilute: dye 1.2e-4 of the mixture, share {:.1e} units a step; after {steps} steps the centroid moved {moved:.4} cells against nu t = {:.4} (largest gap {worst_centroid:.4}, bound {:.4} from {rows} dye rows); dye past each link within {worst_front:.3} units of exact upwind (bound {worst_front_bound:.3} = 1 + {s_norm:.3}); no rounding relaxed, no row evicted",
        dye_units as f64 * nu,
        steps as f64 * nu,
        rows as f64 / m_total,
    );
}

/// The bound per link and substance under random fluxes: for every cell,
/// link and substance, the units carried over the run differ from the
/// summed exact shares (`a F / V` for liquids, the same proportion for the
/// aerosol riding along) by the final remainder, under one unit (plus the
/// Q48 floors, under `2^-48` a step).
#[test]
fn every_link_carries_each_substance_share_to_within_one_unit() {
    let t = compiled();
    let mut rng = Lcg(21);
    let n = 16;
    let ids = [t.id("water").unwrap(), t.id("dye").unwrap(), t.id("smoke").unwrap()];
    let cells: Vec<Cell> = (0..n)
        .map(|_| {
            let mut c = Cell::new();
            c.add_mass(&t, ids[0], u128::from(5000 + rng.below(60_000)) * 1_000_000, 290_000);
            c.add_mass(&t, ids[1], u128::from(rng.below(40)) * 1_000_000, 290_000);
            c.add_mass(&t, ids[2], u128::from(rng.below(30)) * 256, 290_000);
            c
        })
        .collect();
    let mut ring = Ring::new(cells, Phase::Liquid);
    let mut carried = vec![[[0.0f64; 3]; 2]; n];
    let mut owed = vec![[[0.0f64; 3]; 2]; n];
    let steps = 5000;
    for _ in 0..steps {
        let f: Vec<[i64; 2]> = (0..n).map(|i| random_out(&mut rng, ring.volume(&t, i) / 3)).collect();
        for i in 0..n {
            let v = ring.volume(&t, i) as f64;
            let c = &ring.cells[i];
            for (k, &id) in ids.iter().enumerate() {
                let a = c.find(id).map_or(0, |j| c.slot(j).amount) as f64;
                for l in 0..2 {
                    owed[i][l][k] += a * f[i][l] as f64 / v;
                }
            }
            ring.split(&t, i, f[i]);
            for l in 0..2 {
                for &(id, u) in ring.packets[i][l].items() {
                    let k = ids.iter().position(|&x| x == id).unwrap();
                    carried[i][l][k] += u as f64;
                }
            }
        }
        ring.gather(&t);
    }
    assert_eq!(ring.scratch.relaxed, 0);
    assert_eq!(ring.scratch.evicted + ring.evicted, 0);
    // f64 reference sums: within steps x max_sum x 2^-53 (half an ulp an
    // addition).
    let max_sum = owed.iter().flatten().flatten().fold(0.0f64, |m, &x| m.max(x));
    let float = steps as f64 * max_sum * 2f64.powi(-52);
    let bound = 1.0 + steps as f64 * 2f64.powi(-47) + float;
    let mut worst = 0.0f64;
    for i in 0..n {
        for l in 0..2 {
            for k in 0..3 {
                let e = (carried[i][l][k] - owed[i][l][k]).abs();
                assert!(e < bound, "cell {i} link {l} substance {k}: {e} units from its shares");
                worst = worst.max(e);
            }
        }
    }
    eprintln!(
        "gate 3 per link: {n} cells, {steps} random-flux steps, water, dye and smoke: every link carried each substance within {worst:.6} units of its summed exact shares (bound {bound:.6}, of which {float:.1e} the f64 reference)"
    );
}
