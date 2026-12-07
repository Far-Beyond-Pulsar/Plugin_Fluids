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
use fluids_sim::kernel::{LinkIn, Side, momentum_keep};
use fluids_sim::units::{C_ONE, friction_factor};
use fluids_sim::{GridSpec, LevelConsts, SegmentSpec, TileSet};

const CHEZY: u32 = 40;

/// `(level, substeps, depth m, slope)` of the three cases.
const CASES: [(u32, u32, f64, f64); 3] = [(0, 1, 0.5, 1e-3), (8, 1, 2.0, 1e-3), (17, 1, 10.0, 1e-4)];

/// The physical normal velocity in Courant (cells a step) for a face depth
/// of `h2 / 2` delta and a head difference `dp` delta over one cell.
fn physical(k: &LevelConsts, h2: i64, dp: i64) -> f64 {
    let (h, s) = (h2 as f64 / 2.0 * DELTA, dp as f64 * DELTA / dx(k.level));
    f64::from(CHEZY) * (h * s).sqrt() * dt(k) / dx(k.level)
}

/// The integer fixed point `sqrt(G' / kappa)` (Courant) and its bound:
/// `eps_c` from the integer path and the constants' rounding against the
/// physical value.
fn fixed_point(k: &LevelConsts, h2: i64, dp: i64, c: f64) -> (f64, f64, f64) {
    let r = friction_factor(CHEZY);
    let (fm, fe) = k.kf(r);
    // kappa per Courant: Kf / h_bar with Kf = fm / 2^fe per delta.
    let kappa = fm as f64 / 2f64.powi(fe) / (h2 as f64 / 2.0);
    let gp = (dp * k.g62) as f64 / C_ONE as f64;
    let cs = (gp / kappa).sqrt();
    let ct = c * 2f64.powi(30);
    let tau_q32 = kappa * c * 2f64.powi(32);
    let w_q32 = tau_q32 / (1.0 + kappa * c);
    // tau shifted to the exponent of 2^32 + tau's reciprocal before W.
    let e = (2f64.powi(32) + tau_q32).log2().floor() + 1.0;
    let norm = 2f64.powf(e - 32.0) / tau_q32;
    let path = 5.0 * 3.0 * 2f64.powi(-31) + 1.0 / tau_q32 + norm + 1.0 / w_q32 + 1.0 / ct + 2.0 / (gp * C_ONE as f64);
    let eps_c = path / 2.0 + 2.0 / (c * C_ONE as f64);
    // The constants: g62 rounded to nearest, r floored, Kf normalised.
    let g_exact = G * 2f64.powi(48) / (225.0 * f64::from(k.substeps).powi(2));
    let r_exact = G * 2f64.powi(40) / f64::from(CHEZY * CHEZY);
    let consts = ((k.g62 as f64 - g_exact).abs() / g_exact + (r_exact - r as f64) / r_exact + 2f64.powi(-31)) / 2.0;
    (cs, eps_c, eps_c + consts)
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
        let (cs, eps_c, eps) = fixed_point(&k, h2, dp, c);
        let (dfix, dphys) = ((c - cs).abs() / cs, (c - want).abs() / want);
        eprintln!(
            "friction L{level}: c = {c:.9e} Courant ({:.6} m/s) after {steps} steps; fixed point {cs:.9e} (off {dfix:.2e}, bound {eps_c:.2e}); physical C sqrt(h S) {want:.9e} (off {dphys:.2e}, bound {eps:.2e}){}",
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
        let (_, _, eps) = fixed_point(&k, h2, i64::from(dp), cfix);
        eprintln!(
            "friction channel L{level}: {cols} columns, {steps} steps, interior within {worst:.2e} of C sqrt(h S) = {want:.6e} Courant (bound {eps:.2e})"
        );
        assert!(worst <= eps, "L{level}: {worst:e}, bound {eps:e}");
    }
}
