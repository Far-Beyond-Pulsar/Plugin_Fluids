//! The settle drag (KERNEL.md section 7, "The settle drag"):
//! `c' = c* / (1 + kappa |c_old| + lambda)`, `lambda = Lambda = R dt` while
//! `|c_old| < u_s`, else 0. Gates 6, 7 and 10 of the momentum round. Gates 5,
//! 8 and 9 run the existing tests with the drag on (`gate1_lake_at_rest.rs`,
//! `gate5_order.rs`, `friction.rs`, `skip.rs`).
//!
//! Expected values, derived before the runs:
//!
//! 1. The law (gate 6). A link with equal heads and no fluxes has
//!    `c* = c_old`. Below `u_s` the kernel gives `|c*| - ceil(|c*| W(x)
//!    / 2^32)` with `x = tau + Lambda` in Q32. That is within the factor's
//!    error of the exact `|c*| / (1 + x)` ([`law`]), until the static rule
//!    zeroes the face once `2 h2 c_t^2 < 2 g62`.
//!    - The step of rest is the exact law's, within one step. The
//!      accumulated error is far under the factor `1 + Lambda` that one
//!      step changes.
//!    - Frictionless at `Lambda = 1/60` (rate `2^(24 - L)`), every input
//!      is in Courant and delta, the same at every level. So the velocity
//!      sequence is the same bits at levels 0, 8 and 17.
//!    - At `|c_t| = settle_ct` the drag is off, which gives the same bits
//!      as with it off. One count under, it acts.
//!    - At `c_old = 0` it acts and friction does not: `x = Lambda`.
//! 2. Above `u_s` (gate 6). A channel at Chezy's normal velocity
//!    (0.89 m/s against 30 mm/s) has no slow link until its ends' disturbance
//!    arrives. A difference between drag on and off starts at a slow link
//!    and spreads three columns a step (the halo). After `t` steps every
//!    link further than `3 t + 4` from the ends has the same bits.
//! 3. The band. With heads held, the steady speeds are the high branch's
//!    `c_h = sqrt(G' / kappa)` (valid at or above `u_s`) and the low
//!    branch's root of `kappa c^2 + Lambda c = G'` (valid under `u_s`).
//!    - When `c_l < u_s <= c_h`, a link started from rest settles at
//!      `c_l`; started on the high branch it stays at `c_h`.
//!    - Neither branch maps out of itself while `kappa u_s <= 1`. The
//!      low map `(c + G') / (1 + kappa c + Lambda)` is increasing
//!      (`kappa G' <= tau_s^2 + tau_s Lambda < 1 + Lambda`) and its value
//!      at `u_s` is at most `u_s`. The high map is increasing or stays
//!      above `1 / kappa >= u_s`.
//!    - So the link never alternates.
//! 4. Rest (gate 7). Once every link is under `u_s` the drag acts on all
//!    of them. For the forward-backward step a linear mode's matrix then
//!    has determinant `1 / (1 + Lambda)`. While `Lambda / 2` is under the
//!    slowest mode's `omega` a step (underdamped), its amplitude falls by
//!    `(1 + Lambda)^(-1/2)` a step, exactly. Friction and the static rule
//!    only take energy out.
//!    - An amplitude `A` falls under the static rule's `c_th` by
//!      `N2 = 2 ln(A / c_th) / ln(1 + Lambda)` steps.
//!    - Friction alone takes every amplitude under `u_s` by `N1`
//!      ([`amplitude_bound`]).
//!    - So rest comes by `N1 + N2`. After the last step with a link at or
//!      above `u_s` the amplitude is at most `u_s` once the velocity has
//!      peaked, within half the slowest period. So rest comes within
//!      `N2 + pi / omega` of that step.
//! 5. A lasting source (gate 10). Waves from a source travel at most
//!    `sqrt(g H)`, and the step's group velocity is no faster. They are
//!    under `u_s` (asserted), so they fall under `c_th` within `N2` steps,
//!    `D = sqrt(g H) dt / dx N2` columns.
//!    - The awake tiles are those meeting the region within `D + 3` of
//!      the source, and one tile around.
//!    - In a world of `N` tiles and one of `16 N`, the same tiles step,
//!      translated, for the whole run.

mod common;
use common::*;
use fluids_sim::kernel::{LinkIn, SERIES_LIMIT, Side, momentum_keep, transport};
use fluids_sim::units::{C_ONE, friction_factor};
use fluids_sim::{GridSpec, LevelConsts, SegmentSpec, Settle, TileSet};
use std::f64::consts::PI;

/// Runs in debug builds are cut to a tenth of their steps.
fn steps(n: u64) -> u64 {
    if cfg!(debug_assertions) { n.div_ceil(10) } else { n }
}

const Q32: f64 = 4_294_967_296.0;

/// A link between two open segments with heads `ha` and `hb` (delta) over
/// a floor at 0, velocity `c`, water of Chezy `chezy` (0: frictionless).
fn link(k: &LevelConsts, ha: i64, hb: i64, c: i64, chezy: u32) -> LinkIn {
    LinkIn {
        zf: 0,
        zc: i32::MAX,
        a: Side::open(ha as i32, 0),
        b: Side::open(hb as i32, 0),
        c,
        r: 0,
        flux: 0,
        nf: [0; 6],
        nc: [0; 4],
        kf: if chezy == 0 {
            (0, 0)
        } else {
            k.kf(friction_factor(chezy))
        },
    }
}

/// `W = x / (1 + x)` in counts of Q32, `x` in Q32.
fn w_exact(x: f64) -> f64 {
    Q32 * x / (Q32 + x)
}

/// The most the reciprocal form of the factor is under the exact `W` at
/// `x` (counts). With `D = 2^32 + x` and `e` the reciprocal's shift,
/// `D >> e = 2^(32 - e) + x >> e` exactly, so the normalised quotient is
/// under `x / D` by less than `2^64 2^e / (D (D - 2^e))` counts. The
/// reciprocal is under `2^62 / (D >> e)` by less than 4, which takes
/// `4 (x >> e) / 2^30`. The final shift takes under one more.
fn recip_short(x: u64) -> f64 {
    let d = (1u64 << 32) + x;
    let e = 32 - d.leading_zeros() as i32;
    let (df, p) = (d as f64, 2f64.powi(e));
    2f64.powi(64) * p / (df * (df - p)) + 4.0 * (x >> e) as f64 / 2f64.powi(30) + 1.0
}

/// The range of `W_exact(x) - factor(x)` in counts at `x` (KERNEL.md section
/// 7): the series `(-(1 + t^2), t + 2^32 t^5)`, the reciprocal `[0,
/// recip_short]`.
fn factor_dev(x: u64) -> (f64, f64) {
    if x < SERIES_LIMIT {
        let t = x as f64 / Q32;
        (-(1.0 + t * t), t + Q32 * t.powi(5))
    } else {
        (0.0, recip_short(x))
    }
}

/// The open interval `(lo, hi]` holding the kernel's `|c'|` (counts) for
/// `|c*| = mag` when the kernel's `x` (Q32) lies in `[x_lo, x_hi]` and the
/// exact one is `x_hi`. `c' - c_e = mag (W_e - W_k) / 2^32 - f`, `f` in
/// `[0, 1)` (the decrement rounds up), and `W_e - W_k` is the exact
/// factor's change over `[x_lo, x_hi]` plus the form's error. Widened by
/// 4 counts for the f64 arithmetic (values under 2^54).
fn law(mag: u64, x_lo: f64, x_hi: f64) -> (f64, f64) {
    let m = mag as f64;
    let c_e = m * Q32 / (Q32 + x_hi);
    let (a, b) = (factor_dev(x_lo.floor() as u64), factor_dev(x_hi.floor() as u64));
    let (dlo, dhi) = (a.0.min(b.0), a.1.max(b.1));
    let first = w_exact(x_hi) - w_exact(x_lo);
    (c_e + m / Q32 * dlo - 1.0 - 4.0, c_e + m / Q32 * (first + dhi) + 4.0)
}

/// The exact `tau` (Q32) the kernel forms from below for the link `l` at
/// the transport velocity `ct`: `8 Kf c_t / h2`.
fn tau_exact(l: &LinkIn, ct: u64, h2: i64) -> f64 {
    let (fm, fe) = l.kf;
    8.0 * fm as f64 * ct as f64 / (2f64.powi(fe) * h2 as f64)
}

/// The kernel's `x` lies in `[tau (1 - 12 x 2^-31) - 1, tau] + Lambda`.
fn x_range(tau: f64, lam: u64) -> (f64, f64) {
    (
        (tau * (1.0 - 12.0 * 2f64.powi(-31)) - 1.0).max(0.0) + lam as f64,
        tau + lam as f64,
    )
}

#[test]
fn below_the_settle_speed_the_velocity_decays_by_the_law() {
    let hd = i64::from(delta(1.0));
    let h2 = 2 * hd;
    let mut same_lambda: Vec<(u32, Vec<i64>)> = vec![];
    for level in [0u32, 8, 17] {
        let mut rates = vec![1u32 << 24];
        if level > 0 {
            rates.push(1 << (24 - level));
        }
        for &rate in &rates {
            for chezy in [0u32, 40] {
                let off = LevelConsts::new(level, 1);
                let k = off.with_settle(settle(rate));
                let lam = k.settle_lambda;
                let g62 = k.g62 as f64;
                let below = |v: f64| {
                    let ct = (v.max(0.0) / Q32).floor();
                    2.0 * h2 as f64 * ct * ct < 2.0 * g62
                };

                // The threshold: at settle_ct the drag is off, one count
                // under it acts.
                for (ct, on) in [(k.settle_ct, false), (k.settle_ct - 1, true)] {
                    let l = link(&k, hd, hd, (ct << 32) as i64, chezy);
                    let (a, b) = (momentum_keep(&l, &k), momentum_keep(&l, &off));
                    assert_eq!(a != b, on, "L{level} rate {rate} chezy {chezy}: c_t {ct}");
                }

                // c_old = 0 under a head difference of 64 delta: the drag
                // acts, friction does not.
                let l = link(&k, hd + 64, hd, 0, chezy);
                let ((c_on, _), (c_off, _)) = (momentum_keep(&l, &k), momentum_keep(&l, &off));
                let (lo, hi) = law(c_off as u64, lam as f64, lam as f64);
                assert!(
                    (c_on as f64) > lo && (c_on as f64) <= hi,
                    "L{level} c_old = 0: {c_on} not in ({lo}, {hi}] (off {c_off})"
                );

                // From one count under u_s to rest.
                let c0 = ((k.settle_ct - 1) << 32) as i64;
                let mut c = c0;
                let mut seq = vec![];
                let mut worst = 0f64;
                let rest = loop {
                    let l = link(&k, hd, hd, c, chezy);
                    let (c1, keep) = momentum_keep(&l, &k);
                    let mag = c.unsigned_abs();
                    let tau = if chezy == 0 {
                        0.0
                    } else {
                        tau_exact(&l, transport(c).unsigned_abs(), h2)
                    };
                    let (x_lo, x_hi) = x_range(tau, lam);
                    let (lo, hi) = law(mag, x_lo, x_hi);
                    seq.push(c1);
                    if !keep {
                        assert_eq!(c1, 0);
                        assert!(below(lo), "L{level}: rested at {} above c_th", seq.len());
                        break seq.len() as u64;
                    }
                    assert!(
                        (c1 as f64) > lo && (c1 as f64) <= hi,
                        "L{level} rate {rate} chezy {chezy} step {}: {c1} not in ({lo}, {hi}]",
                        seq.len()
                    );
                    let c_e = mag as f64 * Q32 / (Q32 + x_hi);
                    worst = worst.max((c1 as f64 - c_e).abs() / c_e);
                    c = c1;
                };
                // The exact law's step of rest.
                let mut v = c0 as f64;
                let mut n_exact = 0u64;
                loop {
                    let ct = (v / Q32).floor() as u64;
                    let tau = if chezy == 0 {
                        0.0
                    } else {
                        tau_exact(&link(&k, hd, hd, 0, chezy), ct, h2)
                    };
                    v = v * Q32 / (Q32 + tau + lam as f64);
                    n_exact += 1;
                    if below(v) {
                        break;
                    }
                }
                assert!(
                    rest.abs_diff(n_exact) <= 1,
                    "L{level} rate {rate} chezy {chezy}: rest at {rest}, the exact law's {n_exact}"
                );
                eprintln!(
                    "settle law L{level} rate {rate} (Lambda {:.6e}, R dt {:.6e}) chezy {chezy}: rest after {rest} steps (exact law {n_exact}); every step within the derived interval, worst {worst:.2e} of the exact quotient",
                    lam as f64 / Q32,
                    f64::from(rate) / 2f64.powi(24) * dt(&k)
                );
                if chezy == 0 && rate == 1 << (24 - level) {
                    same_lambda.push((level, seq));
                }
            }
        }
    }
    assert_eq!(same_lambda.len(), 3);
    for (level, seq) in &same_lambda[1..] {
        assert_eq!(seq, &same_lambda[0].1, "L{level}: Lambda 1/60 differs from level 0");
    }
    eprintln!(
        "settle law: frictionless at Lambda 1/60, the same {} velocities at levels 0, 8 and 17",
        same_lambda[0].1.len()
    );
}

#[test]
fn above_the_settle_speed_the_drag_changes_no_bit() {
    let k = LevelConsts::new(0, 1);
    let (hd, dp) = (delta(0.5), (1e-3 * dx(0) / DELTA).round() as i32);
    let cols = 1000usize;
    let columns = (0..cols)
        .map(|i| vec![SegmentSpec::open((cols - 1 - i) as i32 * dp, i64::from(hd))])
        .collect();
    let f = water(40);
    let mut off = TileSet::with_tile(
        &GridSpec {
            nx: cols,
            ny: 1,
            columns,
        },
        k,
        &f,
        32,
    );
    // Every link at the integer normal velocity (as in friction.rs).
    let mut l = LinkIn {
        zf: dp,
        zc: i32::MAX,
        a: Side::open(dp + hd, 0),
        b: Side::open(hd, 0),
        c: 0,
        r: 0,
        flux: 0,
        nf: [0; 6],
        nc: [0; 4],
        kf: k.kf(f.table.get(f.fill).friction),
    };
    for _ in 0..200_000 {
        l.c = momentum_keep(&l, &k).0;
    }
    for v in off.links() {
        off.set_velocity(v.id, l.c);
    }
    let mut on = off.clone();
    on.set_settle(settle(1 << 24));
    let mut unset = off.clone();
    unset.set_settle(Settle::default());
    let ct_s = on.consts.settle_ct as i64;
    assert!(transport(l.c) >= 10 * ct_s);
    let n = 100usize;
    let (mut slow, mut differ) = (0usize, 0usize);
    for t in 1..=n {
        step(&mut off);
        step(&mut on);
        step(&mut unset);
        assert_eq!(
            unset.state_hash(),
            off.state_hash(),
            "Settle::default() differs at step {t}"
        );
        let (lo, ln) = (off.links(), on.links());
        let m = 3 * t + 4;
        for (x, y) in lo.iter().zip(&ln) {
            slow += usize::from(transport(y.c).abs() < ct_s);
            differ += usize::from((x.c, x.r, x.flux) != (y.c, y.r, y.flux));
            if x.a.0 > m && x.b.0 + m < cols {
                assert_eq!((x.c, x.r, x.flux), (y.c, y.r, y.flux), "link {:?} at step {t}", x.a);
                assert!(transport(x.c).abs() >= ct_s, "interior link {:?} slow at step {t}", x.a);
            }
        }
        for i in m..cols - m {
            assert_eq!(off.amount(i, 0, 0), on.amount(i, 0, 0), "column {i} at step {t}");
        }
    }
    eprintln!(
        "settle above u_s: {cols} columns at {:.4} m/s, {n} steps: every link further than 3t + 4 from the ends the same bits with the drag on and off; {slow} slow link-steps and {differ} differing link-steps near the ends; Settle::default() the same bits as never set",
        l.c as f64 / C_ONE as f64 * dx(0) / dt(&k)
    );
}

#[test]
fn a_held_slope_has_two_steady_speeds_and_never_alternates() {
    let off = LevelConsts::new(0, 1);
    let k = off.with_settle(settle(4 << 24));
    let (hd, dp) = (i64::from(delta(1.0)), 6i64);
    let h2 = 2 * hd + dp;
    let l0 = link(&k, hd + dp, hd, 0, 40);
    let (fm, fe) = l0.kf;
    let kappa = fm as f64 / 2f64.powi(fe) / (h2 as f64 / 2.0);
    let gp = (dp * k.g62) as f64 / C_ONE as f64;
    let lam = k.settle_lambda as f64 / Q32;
    let u = k.settle_ct as f64 / 2f64.powi(30);
    let c_hi = (gp / kappa).sqrt();
    let c_lo = (-lam + (lam * lam + 4.0 * kappa * gp).sqrt()) / (2.0 * kappa);
    assert!(c_lo < u && u <= c_hi, "not in the band: {c_lo} {u} {c_hi}");
    assert!(kappa * u <= 1.0);
    let ct_s = k.settle_ct as i64;

    // From rest: the low branch, never at or above u_s.
    let mut c = 0i64;
    let (mut n, mut still) = (0u64, 0);
    while still < 1000 && n < 2_000_000 {
        let c1 = momentum_keep(&LinkIn { c, ..l0 }, &k).0;
        assert!(c1 >= 0 && transport(c1) < ct_s, "left the low branch at step {n}: {c1}");
        still = if c1 == c { still + 1 } else { 0 };
        c = c1;
        n += 1;
    }
    let c_meas = c as f64 / C_ONE as f64;
    // The fixed point's bound: x's error (tau's four normalisations, its
    // count and the transport velocity's count), the factor's error, the
    // decrement's count and G''s, relative to x and W.
    let x_q = (kappa * c_meas + lam) * Q32;
    let tau_q = kappa * c_meas * Q32;
    let ct = c_meas * 2f64.powi(30);
    let (dl, dh) = factor_dev(x_q as u64);
    let w_q = w_exact(x_q);
    let eps = (12.0 * 2f64.powi(-31) * tau_q + 1.0 + tau_q / ct) / x_q
        + (1.0 + x_q / Q32) * dl.abs().max(dh) / w_q
        + 2.0 / (gp * C_ONE as f64)
        + 2.0 / (c_meas * C_ONE as f64);
    let off_lo = (c_meas - c_lo).abs() / c_lo;
    assert!(
        off_lo <= eps,
        "low branch {c_meas} vs {c_lo}: {off_lo:e}, bound {eps:e}"
    );

    // From the high branch: the drag-off fixed point, then the same bits
    // with the drag on.
    let mut c = 0i64;
    for _ in 0..200_000 {
        c = momentum_keep(&LinkIn { c, ..l0 }, &off).0;
    }
    for s in 0..100_000 {
        let (a, b) = (
            momentum_keep(&LinkIn { c, ..l0 }, &k),
            momentum_keep(&LinkIn { c, ..l0 }, &off),
        );
        assert_eq!(a, b, "high branch, step {s}");
        assert!(transport(a.0) >= ct_s);
        c = a.0;
    }
    let ms = |v: f64| v * dx(0) / dt(&k);
    eprintln!(
        "settle band: slope {:.2e}, 1 m: from rest the low branch {:.6} m/s after {n} steps (derived {:.6}, off {off_lo:.1e}, bound {eps:.1e}); the high branch stays at {:.4} m/s (derived {:.4}), the same bits as the drag off; u_s {:.3} m/s, kappa u_s {:.1e}",
        dp as f64 * DELTA / dx(0),
        ms(c_meas),
        ms(c_lo),
        ms(c as f64 / C_ONE as f64),
        ms(c_hi),
        ms(u),
        kappa * u
    );
}

#[test]
fn the_basins_rest_by_the_derived_step() {
    let (mut c, (na, nw, nb)) = basins(fluids_sim::tiles::TILE);
    c.set_settle(settle(1 << 22));
    let k = c.consts;
    let total = c.total();
    let u = k.settle_ct as f64 / 2f64.powi(30);
    let lam = k.settle_lambda as f64 / Q32;
    // The slowest mode: the basins exchanging water through the full
    // passage (a Helmholtz resonator, per unit width), at the common level.
    let (sa, sb, lp, ap) = (na as f64 * dx(0), nb as f64 * dx(0), nw as f64 * dx(0), 0.5);
    let omega = (G * ap / lp * (1.0 / sa + 1.0 / sb)).sqrt() * dt(&k);
    assert!(lam / 2.0 < omega, "overdamped: Lambda {lam}, omega {omega}");
    let n2 = |h: i64| (2.0 * (u / rest_speed(&k, h)).ln() / (1.0 + lam).ln()).ceil() as u64;
    let bound = |h: i64| amplitude_bound(&k, h, u) + n2(h);
    let deepest = |c: &TileSet| (0..na + nw + nb).map(|i| c.head(i, 0, 0)).max().unwrap();
    let mut h_max = deepest(&c);
    let (mut last_fast, mut rest) = (0u64, None);
    while c.steps < bound(h_max) {
        step(&mut c);
        h_max = h_max.max(deepest(&c));
        let links = c.links();
        if links.iter().any(|l| transport(l.c).unsigned_abs() >= k.settle_ct) {
            last_fast = c.steps;
        }
        if at_rest(&c) {
            rest = Some(c.steps);
            break;
        }
    }
    let rest = rest.unwrap_or_else(|| panic!("no rest by {}", bound(h_max)));
    let before = snapshot(&c);
    for _ in 0..10_000 {
        step(&mut c);
        assert!(at_rest(&c), "moved after rest at step {}", c.steps);
    }
    assert_eq!(snapshot(&c), before);
    assert_eq!(c.total(), total);
    let tail = n2(h_max) + (PI / omega).ceil() as u64;
    eprintln!(
        "settle gate 7 basins: rest after {rest} steps (213,744 without the drag), bound N1 + N2 = {} + {}; last link at or above u_s at step {last_fast}, rest {} steps later (bound N2 + pi / omega = {tail}); Lambda {lam:.3e}, omega {omega:.3e} a step",
        amplitude_bound(&k, h_max, u),
        n2(h_max),
        rest - last_fast
    );
    assert!(
        rest - last_fast <= tail,
        "rest {} steps after the last fast link, bound {tail}",
        rest - last_fast
    );
}

#[test]
fn a_frictionless_slosh_rests_by_the_derived_step() {
    let k = LevelConsts::new(0, 1);
    let (basin, depth, amp) = (32.0, 2.0, 0.01);
    let n = (basin / dx(0)) as usize;
    let make = || channel(k, &water(0), n, |_| 0.0, |x| depth + amp * (PI * x / basin).cos());
    let mut c = make();
    c.set_settle(settle(1 << 22));
    let kk = c.consts;
    let u = kk.settle_ct as f64 / 2f64.powi(30);
    let lam = kk.settle_lambda as f64 / Q32;
    // The fundamental's velocity amplitude (Courant) and frequency a step.
    let a0 = amp / depth * (G * depth).sqrt() * dt(&k) / dx(0);
    let omega = PI * (G * depth).sqrt() / basin * dt(&k);
    assert!(a0 < u && lam / 2.0 < omega);
    let h_max = i64::from(delta(depth + amp));
    let n2 = (2.0 * (a0 / rest_speed(&kk, h_max)).ln() / (1.0 + lam).ln()).ceil() as u64;
    let ct_s = kk.settle_ct as i64;
    loop {
        step(&mut c);
        assert!(c.links().iter().all(|l| transport(l.c).abs() < ct_s));
        if at_rest(&c) {
            break;
        }
        assert!(c.steps < n2, "not at rest by N2 = {n2}");
    }
    let rest = c.steps;
    let mut free = make();
    for _ in 0..10 * n2 {
        step(&mut free);
    }
    let moving = free.links().iter().filter(|l| l.c != 0).count();
    eprintln!(
        "settle gate 7 slosh: frictionless 32 m basin, 1 cm seiche ({:.4} m/s against u_s {:.3}): rest after {rest} steps, N2 = {n2}; without the drag {moving} links still moving after {} steps",
        a0 * dx(0) / dt(&k),
        u * dx(0) / dt(&k),
        10 * n2
    );
    assert!(moving > 0, "the slosh rested without the drag");
}

/// A flat lake 1 m deep, `n x n` columns in tiles of `t`, Chezy 40, level
/// 0, one substep.
fn flat_lake(n: usize, t: usize) -> TileSet {
    let columns = vec![vec![SegmentSpec::open(0, amount_for_depth(1.0))]; n * n];
    TileSet::with_tile(
        &GridSpec { nx: n, ny: n, columns },
        LevelConsts::new(0, 1),
        &water(40),
        t,
    )
}

/// The tiles the last step visited, as `(tx, ty)` less `shift`, sorted.
fn tiles_of(c: &TileSet, shift: i64) -> Vec<(i64, i64)> {
    let mut v: Vec<(i64, i64)> = c
        .stepped()
        .iter()
        .map(|&ti| (c.tiles[ti as usize].tx - shift, c.tiles[ti as usize].ty - shift))
        .collect();
    v.sort_unstable();
    v
}

#[test]
fn a_lasting_source_wakes_a_bounded_region() {
    let t = 8usize;
    let (sn, bn) = (128usize, 512usize);
    let (si, bi) = (sn / 2, bn / 2);
    let shift = ((bi - si) / t) as i64;
    let s = settle(4 << 24);
    let mut small = flat_lake(sn, t);
    let mut big = flat_lake(bn, t);
    let mut free = flat_lake(sn, t);
    for c in [&mut small, &mut big, &mut free] {
        step(c);
        assert_eq!(c.awake(), 0);
    }
    // Setting the drag wakes every tile that holds anything, once.
    for c in [&mut small, &mut big] {
        c.set_settle(s);
        step(c);
        assert_eq!(c.stepped().len(), c.tiles.len());
        assert_eq!(c.awake(), 0, "a lake at rest stays asleep with the drag on");
    }
    let k = small.consts;
    let u = k.settle_ct as f64 / 2f64.powi(30);
    let lam = k.settle_lambda as f64 / Q32;
    let h_max = i64::from(delta(1.0)) + 32;
    let n2 = 2.0 * (u / rest_speed(&k, h_max)).ln() / (1.0 + lam).ln();
    let d = G.sqrt() * dt(&k) / dx(0) * n2;
    let r = d.ceil() as i64 + 3;
    // Tiles meeting the columns within r of the source, and one around.
    let (x0, x1) = (
        (si as i64 - r).div_euclid(t as i64) - 1,
        (si as i64 + r).div_euclid(t as i64) + 1,
    );
    let ct_s = k.settle_ct as i64;
    let n = steps(10_000);
    let (mut most, mut most_free, mut reach_free) = (0usize, 0usize, 0i64);
    let src = (si / t) as i64;
    for st in 0..n {
        if st % 16 == 0 {
            let d = if (st / 16) % 2 == 0 { 32 } else { -32 };
            small.add_base(si, si, 0, d);
            big.add_base(bi, bi, 0, d);
            free.add_base(si, si, 0, d);
        }
        step(&mut small);
        step(&mut big);
        let a = tiles_of(&small, 0);
        assert_eq!(
            a,
            tiles_of(&big, shift),
            "step {}: the tiles stepped differ",
            small.steps
        );
        for &(x, y) in &a {
            assert!(
                (x0..=x1).contains(&x) && (x0..=x1).contains(&y),
                "tile ({x}, {y}) stepped at step {}, outside D = {d:.1} columns",
                small.steps
            );
        }
        most = most.max(a.len());
        assert!(
            small.links().iter().all(|l| transport(l.c).abs() < ct_s),
            "a link at or above u_s at step {}",
            small.steps
        );
        step(&mut free);
        let f = tiles_of(&free, 0);
        most_free = most_free.max(f.len());
        for &(x, y) in &f {
            reach_free = reach_free.max((x - src).abs().max((y - src).abs()));
        }
    }
    eprintln!(
        "settle gate 10: a source of +-32 units every 16 steps in {} and {} tiles: {n} steps, the same tiles (translated) every step, at most {most}, all within tiles {x0}..={x1} (D = {d:.1} columns, N2 = {n2:.0}); every link under u_s; without the drag at most {most_free} tiles, up to {reach_free} tiles from the source's",
        small.tiles.len(),
        big.tiles.len()
    );
}
