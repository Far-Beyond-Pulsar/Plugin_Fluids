//! The settle drag (KERNEL.md section 7, "The settle drag"):
//! `c' = c* / (1 + kappa |c_old| + lambda)`, `lambda = Lambda = R dt` while
//! `0 < |c_old| < u_s` and the link is not driven (`c*` of `c_old`'s sign
//! and larger), else 0. Gates 6, 7 and 10 of the momentum round. Gates 5,
//! 8 and 9 run the existing tests with the drag on (`gate1_lake_at_rest.rs`,
//! `gate5_order.rs`, `friction.rs`, `skip.rs`).
//!
//! Expected values, derived before the runs:
//!
//! 1. Coasting (gate 6). A link with equal heads and no fluxes has
//!    `c* = c_old`: not driven, so below `u_s` the drag acts on every
//!    step. The kernel gives `|c*| - ceil(|c*| W(x) / 2^32)` with
//!    `x = tau + Lambda` in Q32, within the factor's error of the exact
//!    `|c*| / (1 + x)` ([`law`]), until the static rule zeroes the face
//!    once `2 h2 c_t^2 < 2 g62`.
//!    - The step of rest is the exact law's, within one step.
//!    - Frictionless at `Lambda = 1/60` (rate `2^(24 - L)`), every input
//!      is in Courant and delta, the same at every level, so the velocity
//!      sequence is the same bits at levels 0, 8 and 17.
//!    - At `|c_t| = settle_ct` the drag is off; one count under, it acts.
//!    - At `c_old = 0`, and on a link driven by a head behind it, no drag:
//!      the same bits as off. Held back by a head against it, the drag acts
//!      on the decelerated `c*` by the law.
//! 2. Above `u_s` (gate 6). A channel at Chezy's normal velocity: every
//!    link further than `3 t + 4` from the ends has the same bits on and
//!    off after `t` steps.
//! 3. Driven links (replacing the two-speed band). With heads held behind
//!    the flow, `c* = c_old + G'` with `G' > 0` on every step, so the drag
//!    never acts, from rest through the slow range to Chezy's steady state
//!    and in its limit cycle: the same bits as off at levels 0, 8 and 17,
//!    on slopes 1e-4, 1e-3 and 1.46e-3, and for a 1 cm film at level 17
//!    with `kappa u_s > 1`, whose friction map is decreasing.
//! 4. A steady slow river. At any steady state with friction, `c' =
//!    c_old` and friction removed at least one count, so `|c*| > |c_old|`:
//!    a steady state of the drag-off law is one of the drag-on law. A
//!    uniform river under `u_s` keeps the same bits.
//! 5. Rest (gate 7). The drag acts on a mode's decelerating steps only.
//!    For one standing mode of the forward-backward step the condition is
//!    the same at every link (the velocity is one shape times one number),
//!    so the mode's 2 x 2 map with the switch is exact for it
//!    ([`mode_rest_steps`]). To first order in `Lambda / omega` the energy
//!    falls at half the full drag's rate; the map gives 2.01 times the
//!    steps at `Lambda / omega = 0.01`, 2.11 at 0.25 and 2.19 at 0.5.
//!    - The frictionless slosh rests by the map's step from its amplitude.
//!    - The basins rest by `N1 + N2`, `N1` friction's bound to `u_s`
//!      ([`amplitude_bound`]), `N2` the slowest (Helmholtz) mode's map
//!      steps from `u_s`; and within `N2 + pi / omega` of the last step
//!      with a link at or above `u_s`. That takes the slowest mode as the
//!      last motion, as the drag-on-every-step derivation did.
//! 6. A lasting source (gate 10). Each link oscillates at the source's
//!    period (32 steps) from at most `u_s` (asserted every 16th step), so
//!    it falls under `c_th` within the map's steps `N2` for that `omega`,
//!    while waves travel at most `sqrt(g H)`: `D = sqrt(g H) dt / dx N2`
//!    columns. The awake tiles meet the region within `D + 3` of the
//!    source, and one tile around, the same tiles in a world of `N` tiles
//!    and one of `16 N`, translated.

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

                // c_old = 0 under a head difference of 64 delta: motion
                // from rest is acceleration, so no drag: the same bits.
                let l = link(&k, hd + 64, hd, 0, chezy);
                assert_eq!(momentum_keep(&l, &k), momentum_keep(&l, &off), "L{level}: c_old = 0");
                // Driven (64 delta behind it) at one count under u_s: no
                // drag. Held back (64 delta against it): the drag acts, by
                // the law on the decelerated c* (frictionless, where c* is
                // the drag-off result).
                let cs = ((k.settle_ct - 1) << 32) as i64;
                let l = link(&k, hd + 64, hd, cs, chezy);
                assert_eq!(momentum_keep(&l, &k), momentum_keep(&l, &off), "L{level}: driven");
                let l = link(&k, hd, hd + 64, cs, chezy);
                let ((c_on, _), (c_off, _)) = (momentum_keep(&l, &k), momentum_keep(&l, &off));
                assert!(c_off > 0 && c_off < cs && c_on != c_off, "L{level}: held back");
                if chezy == 0 {
                    let (lo, hi) = law(c_off as u64, lam as f64, lam as f64);
                    assert!(
                        (c_on as f64) > lo && (c_on as f64) <= hi,
                        "L{level} held back: {c_on} not in ({lo}, {hi}] (off {c_off})"
                    );
                }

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

/// Iterates a link with its heads held, the drag on (`k`) and off (`off`)
/// side by side, from rest until the velocity has not changed for a
/// thousand steps or for two million steps (a limit cycle at the fixed
/// point). Asserts the same bits every step; returns the steps, the steps
/// spent moving under `u_s`, the final velocity and how often the drag-off
/// iterate crossed the final value (alternation around the fixed point).
fn held(l0: LinkIn, k: &LevelConsts, off: &LevelConsts, what: &str) -> (u64, u64, i64, u64) {
    let (mut c, mut n, mut slow, mut still) = (0i64, 0u64, 0u64, 0);
    let mut seq = vec![];
    while still < 1000 && n < 2_000_000 {
        let l = LinkIn { c, ..l0 };
        let (a, b) = (momentum_keep(&l, k), momentum_keep(&l, off));
        assert_eq!(a, b, "{what}: differs at step {n}");
        slow += u64::from(c != 0 && (transport(c).unsigned_abs()) < k.settle_ct);
        still = if a.0 == c { still + 1 } else { 0 };
        c = a.0;
        if n < 100_000 {
            seq.push(c);
        }
        n += 1;
    }
    let cross = seq
        .windows(2)
        .filter(|w| (w[0] - c).signum() * (w[1] - c).signum() < 0)
        .count() as u64;
    (n, slow, c, cross)
}

#[test]
fn a_driven_link_never_takes_the_drag() {
    // Slopes at 1 m depth: a step's forcing in the direction of motion is
    // positive on every step, so |c*| > |c_old| and the drag never acts,
    // from rest to Chezy's steady state.
    let hd = i64::from(delta(1.0));
    let ms = |k: &LevelConsts, c: i64| c as f64 / C_ONE as f64 * dx(k.level) / dt(k);
    for level in [0u32, 8, 17] {
        let off = LevelConsts::new(level, 1);
        let k = off.with_settle(settle(4 << 24));
        for slope in [1e-4, 1e-3, 1.46e-3] {
            let dp = (slope * dx(level) / DELTA).round() as i64;
            if dp == 0 {
                eprintln!("settle driven L{level} slope {slope:e}: under one delta a cell, not representable");
                continue;
            }
            let what = format!("L{level} slope {slope:e}");
            let (n, slow, c, cross) = held(link(&k, hd + dp, hd, 0, 40), &k, &off, &what);
            // From rest the first step's velocity is G' (no friction at
            // c_old = 0): the link moves under u_s for a while exactly when
            // that is under u_s (g S dt under 30 mm/s).
            // In i128: `dp g62` passes i64 at level 17 (the kernel clamps
            // the velocity, and the clamp is above u_s).
            let first = ((i128::from(dp) * i128::from(k.g62)) >> 32).unsigned_abs();
            assert_eq!(slow > 0, first < u128::from(k.settle_ct), "{what}: slow steps {slow}");
            eprintln!(
                "settle driven {what}: the same bits as the drag off for {n} steps from rest, {slow} of them moving under u_s; ends at {:.5} m/s; {cross} crossings of it",
                ms(&k, c)
            );
        }
    }
    // The shallow coarse case: a 1 cm film draining off a ledge at level
    // 17 (the friction test's sloped geometry), kappa u_s > 1, where the
    // friction map is decreasing and its iterate alternates around the
    // fixed point. Its forcing is still positive on every step.
    let off = LevelConsts::new(17, 1);
    let k = off.with_settle(settle(4 << 24));
    let (hd, dp) = (delta(0.01), (1e-4 * dx(17) / DELTA).round() as i32);
    let l0 = LinkIn {
        zf: dp,
        zc: i32::MAX,
        a: Side::open(dp + hd, 0),
        b: Side::open(hd, 0),
        c: 0,
        r: 0,
        flux: 0,
        nf: [0; 6],
        nc: [0; 4],
        kf: k.kf(friction_factor(40)),
    };
    let (fm, fe) = l0.kf;
    let kappa = fm as f64 / 2f64.powi(fe) / (f64::from(hd) / 2.0);
    let ku = kappa * k.settle_ct as f64 / 2f64.powi(30);
    assert!(ku > 1.0, "not the shallow case: kappa u_s {ku}");
    let (n, slow, c, cross) = held(l0, &k, &off, "L17 film");
    eprintln!(
        "settle driven L17 1 cm film, kappa u_s {ku:.1}: the same bits as the drag off for {n} steps from rest, {slow} of them moving under u_s; ends at {:.5} m/s; {cross} crossings of it",
        ms(&k, c)
    );
}

/// A channel of `cols` columns on a bed of `dp` delta a cell, `hd` delta
/// deep, Chezy 40, in tiles of 32, every link at the single link's integer
/// fixed point (as in friction.rs).
fn uniform_channel(k: LevelConsts, cols: usize, hd: i32, dp: i32) -> (TileSet, i64) {
    let columns = (0..cols)
        .map(|i| vec![SegmentSpec::open((cols - 1 - i) as i32 * dp, i64::from(hd))])
        .collect();
    let f = water(40);
    let mut c = TileSet::with_tile(
        &GridSpec {
            nx: cols,
            ny: 1,
            columns,
        },
        k,
        &f,
        32,
    );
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
    for v in c.links() {
        c.set_velocity(v.id, l.c);
    }
    (c, l.c)
}

#[test]
fn a_steady_slow_river_is_not_slowed() {
    // Uniform rivers under 30 mm/s in their steady state: 0.1 m deep at
    // level 8 (4 delta a 64 m cell, S = 3.8e-6) and 0.5 m deep at level 17
    // (537 delta a 32 km cell, S = 1.0e-6). Friction removes at least one
    // count a step, so at the steady state |c*| > |c_old| and the drag
    // does not act: the interior (further than 3t + 4 from the ends) has
    // the same bits with the drag on and off. Level 0 cannot hold such a
    // river: its slope quantum, one delta in 0.25 m, gives a Chezy speed
    // under 30 mm/s only in films under 2.3 mm.
    for (level, h, dp) in [(8u32, 0.1, 4i32), (17, 0.5, 537)] {
        let k = LevelConsts::new(level, 1);
        let cols = 400usize;
        let (mut off, c0) = uniform_channel(k, cols, delta(h), dp);
        let mut on = off.clone();
        on.set_settle(settle(4 << 24));
        let ct_s = on.consts.settle_ct as i64;
        assert!(transport(c0) > 0 && transport(c0) < ct_s, "L{level}: not under u_s");
        for t in 1..=100usize {
            step(&mut off);
            step(&mut on);
            let m = 3 * t + 4;
            for (x, y) in off.links().iter().zip(&on.links()) {
                if x.a.0 > m && x.b.0 + m < cols {
                    assert_eq!(
                        (x.c, x.r, x.flux),
                        (y.c, y.r, y.flux),
                        "L{level} link {:?} at step {t}",
                        x.a
                    );
                    assert!(transport(x.c).abs() < ct_s);
                }
            }
        }
        eprintln!(
            "settle slow river L{level}: {h} m deep at {:.4} m/s (u_s 0.030), {cols} columns, 100 steps: the interior the same bits with the drag on and off",
            c0 as f64 / C_ONE as f64 * dx(level) / dt(&k)
        );
    }
}

/// The steps by which one standing mode of the forward-backward step,
/// `b* = b + p a`, `b' = b* / (1 + lambda)`, `a' = a - q b'` with `p = q =
/// 2 sin(omega / 2)`, falls from the amplitude `a0` (velocity, in units of
/// the static rule's `c_th`) under one, the amplitude being `sqrt(H / q)`
/// of the step's invariant `H = q b^2 + p a^2 + p q a b`. `lambda` is
/// `Lambda` on the steps the kernel's condition holds (moving, under `u`,
/// not driven), or on every moving step under `u` when `switch` is off
/// (the drag before the condition).
fn mode_rest_steps(omega: f64, lam: f64, a0: f64, u: f64, switch: bool) -> u64 {
    let p = 2.0 * (omega / 2.0).sin();
    let (mut a, mut b, mut n) = (a0, 0.0f64, 0u64);
    loop {
        let mut bs = b + p * a;
        let driven = bs * b > 0.0 && bs.abs() > b.abs();
        if b != 0.0 && b.abs() < u && !(switch && driven) {
            bs /= 1.0 + lam;
        }
        b = bs;
        a -= p * b;
        n += 1;
        if ((p * b * b + p * a * a + p * p * a * b).max(0.0) / p).sqrt() < 1.0 {
            return n;
        }
    }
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
    // From an amplitude of u_s: the slowest mode under the condition.
    let n2 = |h: i64| {
        let r = u / rest_speed(&k, h);
        mode_rest_steps(omega, lam, r, r * (1.0 + 1e-9), true)
    };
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
        "settle gate 7 basins: rest after {rest} steps (213,744 without the drag, 26,102 with the drag on every slow link), bound N1 + N2 = {} + {}; last link at or above u_s at step {last_fast}, rest {} steps later (bound N2 + pi / omega = {tail}; N2 with the drag on every slow link {}); Lambda {lam:.3e}, omega {omega:.3e} a step",
        amplitude_bound(&k, h_max, u),
        n2(h_max),
        rest - last_fast,
        {
            let r = u / rest_speed(&k, h_max);
            mode_rest_steps(omega, lam, r, r * (1.0 + 1e-9), false)
        }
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
    // The fundamental's velocity amplitude (Courant) and its frequency a
    // step from the step's dispersion relation (gate 4).
    let a0 = amp / depth * (G * depth).sqrt() * dt(&k) / dx(0);
    let nu = (G * depth).sqrt() * dt(&k) / dx(0);
    let omega = 2.0 * (nu * (PI / n as f64 / 2.0).sin()).asin();
    assert!(a0 < u && lam / 2.0 < omega);
    let h_max = i64::from(delta(depth + amp));
    let cth = rest_speed(&kk, h_max);
    let n2 = mode_rest_steps(omega, lam, a0 / cth, u / cth, true);
    let n2_full = mode_rest_steps(omega, lam, a0 / cth, u / cth, false);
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
        "settle gate 7 slosh: frictionless 32 m basin, 1 cm seiche ({:.4} m/s against u_s {:.3}): rest after {rest} steps, N2 = {n2} (with the drag on every slow link {n2_full}, Lambda / omega {:.3}); without the drag {moving} links still moving after {} steps",
        a0 * dx(0) / dt(&k),
        u * dx(0) / dt(&k),
        lam / omega,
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
    let (sn, bn) = (256usize, 1024usize);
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
    // Each link oscillates at the source's period, 32 steps, from at most
    // u_s: it falls under c_th within the mode's steps under the
    // condition, while the wave travels sqrt(g H) dt / dx columns a step.
    let r = u / rest_speed(&k, h_max);
    let n2 = mode_rest_steps(2.0 * PI / 32.0, lam, r, r * (1.0 + 1e-9), true) as f64;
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
        if st % 16 == 15 {
            assert!(
                small.links().iter().all(|l| transport(l.c).abs() < ct_s),
                "a link at or above u_s at step {}",
                small.steps
            );
        }
        step(&mut free);
        let f = tiles_of(&free, 0);
        most_free = most_free.max(f.len());
        for &(x, y) in &f {
            reach_free = reach_free.max((x - src).abs().max((y - src).abs()));
        }
    }
    eprintln!(
        "settle gate 10: a source of +-32 units every 16 steps in {} and {} tiles: {n} steps, the same tiles (translated) every step, at most {most}, all within tiles {x0}..={x1} (D = {d:.1} columns, N2 = {n2:.0}); every link under u_s (every 16th step); without the drag at most {most_free} tiles, up to {reach_free} tiles from the source's",
        small.tiles.len(),
        big.tiles.len()
    );
}
