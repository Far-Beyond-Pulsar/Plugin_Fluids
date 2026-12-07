//! Chezy friction reaches the normal velocity (KERNEL.md section 7) at
//! levels 0, 8 and 17.
//!
//! Steady uniform flow under a surface slope `S` has `g S = g u^2 / (C^2
//! h)`: `u = C sqrt(h S)`. In the kernel's units a step adds `G' = dP g62`
//! (Q62 Courant, `dP` delta of head over the link) and the semi-implicit
//! friction divides by `1 + kappa |c_old|`; at a fixed point `c = (c +
//! G') / (1 + kappa c)`, that is `kappa c^2 = G'`, the same balance.
//!
//! 1. One link iterated from rest with its heads held: it settles at
//!    `c* = sqrt(G' / kappa)` within `eps_c`, derived from the integer
//!    path: the five 32-bit normalisations in `tau` and `W` (the friction
//!    factor's, `p`'s, the reciprocals of `2 h_bar` and `1 + tau`, `tau`'s
//!    own) each lose under `3 x 2^-31` relative, the Q32 truncations of
//!    `tau` and `W` one count each, `tau`'s shift to the exponent of the
//!    reciprocal of `2^32 + tau` (two counts while `tau` is under one,
//!    the reason level 0 is the loosest), the transport velocity `c_old` one
//!    count of `2^-30`, and the decrement's rounding up two counts of
//!    `c`; `kappa c^2 = G'` halves each relative error in `c`. Against
//!    the physical `C sqrt(h S)` the bound adds half the relative
//!    rounding of `g62` and of the friction factor `r`.
//! 2. A sloped channel in the real tile step, every link started at the
//!    integer fixed point: its interior keeps the velocity to the same
//!    bound for the run (the uniform state is the single link's: equal
//!    neighbours add no advection, equal fluxes keep the depth), with the
//!    friction factor taken from the segments' contents per link.

mod common;
use common::*;
use fluids_sim::kernel::{LinkIn, SERIES_LIMIT, Side, decrement, factor, factor_recip, factor_series, momentum_keep};
use fluids_sim::units::{C_ONE, friction_factor};
use fluids_sim::{GridSpec, LevelConsts, SegmentSpec, Settle, TileSet};

const CHEZY: u32 = 40;

/// `(level, substeps, depth m, slope)` of the three cases.
const CASES: [(u32, u32, f64, f64); 3] = [(0, 1, 0.5, 1e-3), (8, 1, 2.0, 1e-3), (17, 1, 10.0, 1e-4)];

/// The physical normal velocity in Courant (cells a step) for a face depth
/// of `h2 / 2` delta and a head difference `dp` delta over one cell.
fn physical(k: &LevelConsts, h2: i64, dp: i64) -> f64 {
    let (h, s) = (h2 as f64 / 2.0 * DELTA, dp as f64 * DELTA / dx(k.level));
    f64::from(CHEZY) * (h * s).sqrt() * dt(k) / dx(k.level)
}

/// The relative error of the factor `W` the kernel forms for `tau` (both
/// Q32) and of `tau` itself, as the bound's `path` sums them: `series`
/// chooses the form. The reciprocal form: five normalisations (the friction
/// factor's, `p`'s, the reciprocals of `2 h_bar` and `1 + tau`, `tau`'s own)
/// of `3 x 2^-31` each, one count of `tau`, `tau`'s shift to the exponent of
/// the reciprocal of `2^32 + tau`, one count of `W`. The series form: four
/// normalisations (no reciprocal of `1 + tau`), one count of `tau`, and the
/// series' `max(1 + t^2, t + 2^32 t^5) = 1 + t^2` counts of `W`
/// (`t = tau / 2^32 < 2^-7`), which hold every truncation after `tau`.
fn factor_path(tau_q32: f64, series: bool) -> f64 {
    let w_q32 = tau_q32 / (1.0 + tau_q32 / 2f64.powi(32));
    if series {
        let t = tau_q32 / 2f64.powi(32);
        4.0 * 3.0 * 2f64.powi(-31) + 1.0 / tau_q32 + (1.0 + t * t) / w_q32
    } else {
        let e = (2f64.powi(32) + tau_q32).log2().floor() + 1.0;
        let norm = 2f64.powf(e - 32.0) / tau_q32;
        5.0 * 3.0 * 2f64.powi(-31) + 1.0 / tau_q32 + norm + 1.0 / w_q32
    }
}

/// The integer fixed point `sqrt(G' / kappa)` (Courant) and its bounds:
/// `eps_c` from the integer path and the constants' rounding against the
/// physical value, with the form the kernel uses at that `tau`; and the
/// same bound with the reciprocal form (the bound before the series form).
fn fixed_point(k: &LevelConsts, h2: i64, dp: i64, c: f64) -> (f64, f64, f64, f64) {
    let r = friction_factor(CHEZY);
    let (fm, fe) = k.kf(r);
    // kappa per Courant: Kf / h_bar with Kf = fm / 2^fe per delta.
    let kappa = fm as f64 / 2f64.powi(fe) / (h2 as f64 / 2.0);
    let gp = (dp * k.g62) as f64 / C_ONE as f64;
    let cs = (gp / kappa).sqrt();
    let ct = c * 2f64.powi(30);
    let tau_q32 = kappa * c * 2f64.powi(32);
    let rest = 1.0 / ct + 2.0 / (gp * C_ONE as f64);
    let eps = |series: bool| (factor_path(tau_q32, series) + rest) / 2.0 + 2.0 / (c * C_ONE as f64);
    let eps_c = eps(tau_q32 < SERIES_LIMIT as f64);
    // The constants: g62 rounded to nearest, r floored, Kf normalised.
    let g_exact = G * 2f64.powi(48) / (225.0 * f64::from(k.substeps).powi(2));
    let r_exact = G * 2f64.powi(40) / f64::from(CHEZY * CHEZY);
    let consts = ((k.g62 as f64 - g_exact).abs() / g_exact + (r_exact - r as f64) / r_exact + 2f64.powi(-31)) / 2.0;
    (cs, eps_c, eps_c + consts, eps(false) + consts)
}

#[test]
fn one_link_settles_at_the_normal_velocity() {
    for (level, n, h, s) in CASES {
        let k = LevelConsts::new(level, n);
        let hd = i64::from(delta(h));
        let dp = (s * dx(level) / DELTA).round() as i64;
        let side = |head: i64| Side::open(head as i32, 0);
        let r = friction_factor(CHEZY);
        let mut l = LinkIn {
            zf: 0,
            zc: i32::MAX,
            a: side(hd + dp),
            b: side(hd),
            c: 0,
            r: 0,
            flux: 0,
            nf: [0; 6],
            nc: [0; 4],
            kf: k.kf(r),
        };
        let h2 = 2 * hd + dp;
        let want = physical(&k, h2, dp);
        let mut steps = 0u64;
        let mut lo = f64::MAX;
        let mut hi = 0f64;
        // Until the velocity has stopped changing for a thousand steps.
        let mut still = 0;
        while still < 1000 {
            let (c, keep) = momentum_keep(&l, &k);
            assert!(keep);
            still = if c == l.c { still + 1 } else { 0 };
            if steps > 2_000_000 {
                // A limit cycle: record its range instead.
                lo = lo.min(c as f64);
                hi = hi.max(c as f64);
                if steps > 2_001_000 {
                    break;
                }
            }
            l.c = c;
            steps += 1;
        }
        let c = l.c as f64 / C_ONE as f64;
        let (cs, eps_c, eps, eps_old) = fixed_point(&k, h2, dp, c);
        let (dfix, dphys) = ((c - cs).abs() / cs, (c - want).abs() / want);
        eprintln!(
            "friction L{level}: tau {:.3e}; c = {c:.9e} Courant ({:.6} m/s) after {steps} steps; fixed point {cs:.9e} (off {dfix:.2e}, bound {eps_c:.2e}); physical C sqrt(h S) {want:.9e} (off {dphys:.2e}, bound {eps:.2e}, the reciprocal form's {eps_old:.2e}){}",
            l.kf.0 as f64 / 2f64.powi(l.kf.1) / (h2 as f64 / 2.0) * c,
            c * dx(level) / dt(&k),
            if hi > 0.0 {
                format!("; cycle over {} counts", hi - lo)
            } else {
                String::new()
            }
        );
        assert!(
            dfix <= eps_c,
            "L{level}: {dfix:e} from the fixed point, bound {eps_c:e}"
        );
        assert!(dphys <= eps, "L{level}: {dphys:e} from C sqrt(h S), bound {eps:e}");
    }
}

#[test]
fn a_sloped_channel_keeps_the_normal_velocity() {
    let tb = sample_table();
    let f = fluid_of(&tb, "water", 293_150);
    for (level, n, h, s) in CASES {
        let k = LevelConsts::new(level, n);
        let hd = delta(h);
        let dp = (s * dx(level) / DELTA).round() as i32;
        let cols = 400usize;
        let columns = (0..cols)
            .map(|i| {
                let bed = (cols - 1 - i) as i32 * dp;
                vec![SegmentSpec::open(bed, i64::from(hd))]
            })
            .collect();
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
        // A link's opening floor is the higher bed: depths h and h - dP,
        // a face depth of h - dP / 2.
        let h2 = 2 * i64::from(hd) - i64::from(dp);
        let want = physical(&k, h2, i64::from(dp));
        // Start at the integer fixed point: iterate one link as above.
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
        let steps = 100;
        let mut worst = 0f64;
        for t in 1..=steps {
            step(&mut c);
            // The interior: further than t cells from either end.
            for v in c.links().iter().filter(|v| v.a.0 > t + 2 && v.b.0 + t + 2 < cols) {
                let x = v.c as f64 / C_ONE as f64;
                worst = worst.max((x - want).abs() / want);
            }
        }
        let cfix = l.c as f64 / C_ONE as f64;
        let (_, _, eps, eps_old) = fixed_point(&k, h2, i64::from(dp), cfix);
        eprintln!(
            "friction channel L{level}: {cols} columns, {steps} steps, interior within {worst:.2e} of C sqrt(h S) = {want:.6e} Courant (bound {eps:.2e}, the reciprocal form's {eps_old:.2e})"
        );
        assert!(worst <= eps, "L{level}: {worst:e}, bound {eps:e}");
        assert!(eps <= eps_old, "L{level}: the bound grew");
    }
}

/// `floor(2^64 x / (2^32 + x))`: the exact factor `W = x / (1 + x)` (both
/// Q32) in units of `2^-32` of a count, from below by under one unit.
fn exact_w(x: u64) -> i128 {
    ((u128::from(x) << 64) / ((1u128 << 32) + u128::from(x))) as i128
}

/// A xorshift sequence.
fn xorshift(s: &mut u64) -> u64 {
    *s ^= *s << 13;
    *s ^= *s >> 7;
    *s ^= *s << 17;
    *s
}

/// Gate 3 of the momentum round: the two forms of `W = tau / (1 + tau)`
/// (KERNEL.md section 7), against the exact quotient in 128 bits, in units
/// of `2^-32` of a count (`d = 2^32 W - exact_w`, so `d - 1 < 2^32 (W -
/// W_e) <= d`), `t = x / 2^32`:
///
/// - series (`x < 2^25`): `W - W_e` in `(-(t + 2^32 t^5), 1 + t^2)` counts;
/// - reciprocal (`x < 2^32`): `W - W_e` in `(-(2 + 3 x / 2^31), 0]`;
/// - so at one `x` under `T = 2^25` the series exceeds the reciprocal by
///   an integer in `[0, 3]` (`3 + 2^-14 + 3 / 64` at `T`, minus `0.134`);
/// - the decrement `ceil(mag W / 2^32)`, clamped to `[1, mag]`, is within
///   `(-mag (t + 2^32 t^5) / 2^32, mag (1 + t^2) / 2^32 + 1)` counts of the
///   exact `mag x / (2^32 + x)`, at least 1 and at most `mag`.
///
/// Every `x` within `2^20` of `T`, and a million pseudo-random `(mag, x)`.
#[test]
fn the_two_forms_of_the_factor_agree() {
    let t = SERIES_LIMIT;
    let (mut s_lo, mut s_hi, mut r_lo, mut d_hi) = (0i128, 0i128, 0i128, 0u64);
    for x in t - (1 << 20)..t + (1 << 20) {
        let e = exact_w(x);
        let x128 = i128::from(x);
        let r = i128::from(factor_recip(x)) << 32;
        assert!(
            r - e <= 0 && r - e > -((2i128 << 32) + 6 * x128),
            "recip x {x}: {}",
            r - e
        );
        r_lo = r_lo.min(r - e);
        if x < t {
            let sv = factor_series(x);
            let d = (i128::from(sv) << 32) - e;
            let x5 = (x128.pow(5) >> 96) + 1;
            assert!(d > -(x128 + x5), "series x {x}: {d}");
            assert!(d <= (1i128 << 32) + 1 + ((x128 * x128) >> 32), "series x {x}: {d}");
            assert_eq!(factor(x), sv);
            let diff = sv as i64 - factor_recip(x) as i64;
            assert!((0..=3).contains(&diff), "x {x}: series - reciprocal {diff}");
            d_hi = d_hi.max(diff as u64);
            (s_lo, s_hi) = (s_lo.min(d), s_hi.max(d));
        } else {
            assert_eq!(factor(x), factor_recip(x));
        }
    }
    let mut s = 0x9E37_79B9_7F4A_7C15u64;
    let (mut m_lo, mut m_hi) = (0f64, 0f64);
    for _ in 0..1_000_000 {
        let x = xorshift(&mut s) % (t - 1) + 1;
        let mag = xorshift(&mut s) >> (3 + xorshift(&mut s) % 61);
        if mag == 0 {
            continue;
        }
        let dec = decrement(mag, x);
        assert!((1..=mag).contains(&dec), "mag {mag} x {x}: {dec}");
        let (m, x128) = (u128::from(mag), u128::from(x));
        let exact = ((m * x128) << 32) / ((1u128 << 32) + x128);
        let dd = (i128::from(dec) << 32) - exact as i128;
        let lo = ((m * x128) >> 32) + ((m * (x128.pow(5) >> 64)) >> 64) + 2;
        let hi = m + ((m * x128 * x128) >> 64) + (1u128 << 32) + 2;
        assert!(dd > -(lo as i128) && dd <= hi as i128, "mag {mag} x {x}: {dd}");
        let units = (m >> 32).max(1) as f64;
        m_lo = m_lo.min(dd as f64 / units / 2f64.powi(32));
        m_hi = m_hi.max(dd as f64 / units / 2f64.powi(32));
    }
    let c = |v: i128| v as f64 / 2f64.powi(32);
    eprintln!(
        "factor forms: series - exact in [{:.4}, {:.4}] counts below 2^-7 (derived (-0.134, 1.0001)); reciprocal - exact down to {:.4} (derived above -2.05 at T); series - reciprocal at most {d_hi} counts (derived 3); decrement - exact in [{m_lo:.3e}, {m_hi:.3e}] counts a 2^32 of mag",
        c(s_lo),
        c(s_hi),
        c(r_lo)
    );
}

/// The law is odd in the velocity: the mirrored link (sides swapped, every
/// velocity and flux negated) gives the negated velocity, bit for bit, with
/// friction at the series and the reciprocal forms, and with the settle
/// drag (KERNEL.md section 7) off and on (it reads `|c_old|` and compares
/// `|c*|` with it). The head drives the link for 1,000 steps, is level for
/// 4,000, then turns against it for 1,000. Level, the link coasts and
/// friction slows it under the settle speed, where the drag acts (at level
/// 8, Chezy's `c / (1 + kappa c t)` takes about 2,500 steps from 1.8 m/s to
/// 30 mm/s); turned, the flow reverses. A reversal alone may not show the
/// drag: at level 8 one step's head term is larger than the settle speed,
/// so the reversing link is never both under it and decelerating.
#[test]
fn friction_is_mirror_symmetric() {
    for ((level, n, h, s), drag) in CASES.into_iter().flat_map(|c| [(c, Settle::OFF), (c, settle(1 << 24))]) {
        let k = LevelConsts::new(level, n).with_settle(drag);
        let hd = i64::from(delta(h));
        let dp = (s * dx(level) / DELTA).round() as i64;
        let r = friction_factor(CHEZY);
        let mut c = 0i64;
        let mut dragged = 0;
        for step in 0..6000 {
            let (ha, hb) = match step {
                0..1000 => (hd + dp, hd),
                1000..5000 => (hd, hd),
                _ => (hd, hd + dp),
            };
            let l = LinkIn {
                zf: 0,
                zc: i32::MAX,
                a: Side::open(ha as i32, 0),
                b: Side::open(hb as i32, 0),
                c,
                r: 0,
                flux: 0,
                nf: [0; 6],
                nc: [0; 4],
                kf: k.kf(r),
            };
            let m = LinkIn {
                a: l.b,
                b: l.a,
                c: -c,
                ..l
            };
            let (x, y) = (momentum_keep(&l, &k), momentum_keep(&m, &k));
            assert_eq!((x.0, x.1), (-y.0, y.1), "L{level} {drag:?} step {step}");
            dragged += usize::from(x != momentum_keep(&l, &LevelConsts::new(level, n)));
            c = x.0;
        }
        assert_eq!(dragged > 0, drag != Settle::OFF, "L{level}: the drag must act when on");
    }
}
