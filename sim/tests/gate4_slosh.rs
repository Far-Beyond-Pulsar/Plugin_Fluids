//! Gate 4: the period of a sloshing basin against the analytic shallow-water
//! period.
//!
//! A closed basin of length `L` and depth `H` with surface
//! `H + a cos(pi x / L)` oscillates in its fundamental mode with period
//! `T = 2 L / sqrt(g H)`. The scheme, linearised, is forward–backward on a
//! staggered grid, whose dispersion relation is
//! `sin(omega dt / 2) = nu sin(k dx / 2)`, `nu = sqrt(g H) dt / dx`
//! (KERNEL.md section 3). With `k = pi / L` that gives the discrete period
//! `T_d`, which differs from `T` by about `(k dx)^2 (1 - nu^2) / 24`.
//!
//! Error budget for the measured period (from zero crossings of the
//! surface at the wall cell, timed by linear interpolation between steps):
//! - quantisation: the read surface is an integer number of units, within
//!   one unit of the effective surface, so a crossing time is uncertain by
//!   `1 / (a_units omega)`. Over `N` crossings spanning `(N - 1) T / 2` the
//!   relative period error is `2 / (a_units omega) * 2 / ((N - 1) T)`;
//! - nonlinearity: the frequency correction of a finite-amplitude standing
//!   wave is second order, `(a / H)^2`;
//! - the static rule (KERNEL.md section 5), where it can fire. Faces whose
//!   slope is under one unit (`i < N^2 / (a_units pi^2)` faces from each
//!   wall) stick at each turning point until the surface beside them has
//!   moved by up to two units. That takes
//!   `t_f = sqrt(2 * 2 / (a_units omega^2))`. At most the fraction
//!   `f = 2 N / (a_units pi^2)` of the basin is delayed by at most `t_f` per
//!   half period, so the relative period error is at most `2 f t_f / T`.
//!
//! The first case is chosen so the static rule provably cannot fire. Every
//! face's slope at a turning point is at least two units, and every face's
//! speed at mid-swing is above the rest threshold
//! `u = delta sqrt(2 g / h)`. So the linear budget applies with nothing
//! added. The second case (a 1 cm seiche, 164 units) is in the static
//! rule's range and carries its term.

mod common;
use common::*;
use fluids_sim::LevelConsts;
use std::f64::consts::PI;

struct Slosh {
    t_cont: f64,
    t_disc: f64,
    t_meas: f64,
    crossings: usize,
    amp_last: f64,
}

fn slosh(basin: f64, depth: f64, amp: f64, substeps: u32, periods: f64) -> Slosh {
    let k = LevelConsts::new(0, substeps);
    let h = dx(0);
    let n = (basin / h) as usize;
    let mut c = channel(k, &water(0), n, |_| 0.0, |x| depth + amp * (PI * x / basin).cos());
    let step_s = dt(&k);
    let t_cont = 2.0 * basin / (G * depth).sqrt();
    let nu = (G * depth).sqrt() * step_s / h;
    assert!(
        (G * depth).sqrt() * step_s / h + amp * (G / depth).sqrt() * step_s / h <= 0.5,
        "step policy"
    );
    let omega_d = 2.0 / step_s * (nu * (PI / basin * h / 2.0).sin()).asin();
    let t_disc = 2.0 * PI / omega_d;
    let steps = (periods * t_cont / step_s) as u64;
    let mut crossings = Vec::new();
    let mut prev = depth_m(&c, 0) - depth;
    let mut amp_last = 0.0f64;
    for s in 1..=steps {
        step(&mut c);
        let e = depth_m(&c, 0) - depth;
        if (prev > 0.0) != (e > 0.0) && e != prev {
            crossings.push((s as f64 - 1.0 + prev / (prev - e)) * step_s);
        }
        if s as f64 * step_s > (periods - 1.0) * t_cont {
            amp_last = amp_last.max(e.abs());
        }
        prev = e;
    }
    let nc = crossings.len();
    assert!(nc >= 10, "too few crossings: {nc}");
    Slosh {
        t_cont,
        t_disc,
        t_meas: 2.0 * (crossings[nc - 1] - crossings[0]) / (nc - 1) as f64,
        crossings: nc,
        amp_last,
    }
}

fn check(name: &str, basin: f64, depth: f64, amp: f64, substeps: u32, with_static: bool) {
    let s = slosh(basin, depth, amp, substeps, 8.0);
    let n = basin / dx(0);
    let a_units = amp / DELTA;
    let omega = 2.0 * PI / s.t_cont;
    let quant = 2.0 / (a_units * omega) * 2.0 / ((s.crossings - 1) as f64 * s.t_cont);
    let nonlin = (amp / depth).powi(2);
    let stiction = if with_static {
        let f = 2.0 * n / (a_units * PI * PI);
        let t_f = (4.0 / (a_units * omega * omega)).sqrt();
        2.0 * f * t_f / s.t_cont
    } else {
        // The static rule cannot fire: every face's slope at a turning point
        // is at least two units (the first face's is `a_units pi^2 / N^2`)...
        let first_slope = a_units * PI * PI / (n * n);
        assert!(first_slope >= 2.0, "{name}: first face slope {first_slope} units");
        // ...and every face at mid-swing moves faster than the rest
        // threshold `delta sqrt(2 g / h)` (the first face's speed is
        // `(a / H) sqrt(g H) sin(pi / N)`).
        let u_first = amp / depth * (G * depth).sqrt() * (PI / n).sin();
        assert!(
            u_first > DELTA * (2.0 * G / depth).sqrt(),
            "{name}: first face {u_first} m/s"
        );
        0.0
    };
    let budget = quant + nonlin + stiction;
    let rel_d = (s.t_meas - s.t_disc).abs() / s.t_cont;
    let rel_c = (s.t_meas - s.t_cont).abs() / s.t_cont;
    let disc_off = (s.t_disc - s.t_cont).abs() / s.t_cont;
    eprintln!(
        "gate 4 {name}: T analytic {:.5} s, discrete {:.5} s, measured {:.5} s ({} crossings); \
         error vs discrete {rel_d:.2e} (budget {budget:.2e}: quantisation {quant:.1e}, nonlinear {nonlin:.1e}, static {stiction:.1e}), \
         vs analytic {rel_c:.2e} (budget {:.2e}); amplitude after 8 periods {:.4} m of {amp} m",
        s.t_cont,
        s.t_disc,
        s.t_meas,
        s.crossings,
        budget + disc_off,
        s.amp_last
    );
    assert!(rel_d <= budget, "{name}: period off the scheme's dispersion relation");
    assert!(rel_c <= budget + disc_off, "{name}: period off the analytic period");
}

/// 32 m basin, 20 m deep, 0.25 m seiche (a/H = 1.25 %; the first face's
/// slope needs a >= 2 N^2 delta / pi^2 = 0.203 m), 0.25 m cells, two
/// substeps (nu = 0.47): outside the static rule's range.
#[test]
fn sloshing_period_linear() {
    check("linear", 32.0, 20.0, 0.25, 2, false);
}

/// 32 m basin, 2 m deep, 1 cm seiche (164 units): the static rule acts at
/// the turning points near the walls.
#[test]
fn sloshing_period_at_the_resolution() {
    check("resolution", 32.0, 2.0, 0.01, 1, true);
}
