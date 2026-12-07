//! Graph gate 3: two tanks and a pipe.
//!
//! Tanks of plan areas `A1`, `A2` joined by a full pipe of cross-section
//! `a` and length `L` form a U-tube. With `x = eta1 - eta2` and `Q` the
//! pipe's discharge, `dx/dt = -c1 Q` (`c1 = 1/A1 + 1/A2`) and
//! `dQ/dt = (g a / L) x - g n^2 Q|Q| / (a R^(4/3))`, so
//!
//! `x'' + w^2 x + gamma x'|x'| = 0`, `w^2 = g a c1 / L`,
//! `gamma = g n^2 / (a R^(4/3) c1)`.
//!
//! 1. Frictionless. The scheme is forward-backward (the momentum sees the
//!    levels before the flux it then moves), whose discrete solution is a
//!    sampled sinusoid with `sin(w_d dt / 2) = w dt / 2`. The period from
//!    zero crossings (linear interpolation) must match `2 pi / w_d` within
//!    the interpolation error of a sampled sinusoid, at most `theta^2 / 8`
//!    of a step a crossing (`theta = w_d dt`), over `N - 1` half periods,
//!    plus the levels' Q16 rounding against the amplitude; and the analytic
//!    `2 pi / w` within that plus the discrete offset.
//!    The rate the graph picks is derived too: `k dt^2 <= B / 2` with
//!    `k = g a / L` and `B = min(A1, A2)` (each tank has one link).
//! 2. Manning friction. Averaging over a cycle (energy loss
//!    `gamma |x'|^3`, `<|sin|^3> = 4 / (3 pi)`) gives
//!    `A(t) = A0 / (1 + (4 / (3 pi)) gamma w A0 t)`, so `1 / A` is linear in
//!    time with slope `(4 / (3 pi)) gamma w`. The averaging neglects terms of
//!    relative order `gamma A0` (the amplitude change over a cycle against
//!    the amplitude), and the semi-implicit friction is first order in the
//!    step, relative `w dt`. The measured slope must match within their sum.
//! 3. Overdamped, to rest. A narrow rough pipe drains the higher tank: with
//!    quadratic friction `x' = -c sqrt(x)` arrives in finite time. The graph
//!    must stop (every link scheduled off), and the levels must be within
//!    the rest band of the level the total gives, `eta = total / (A1 + A2)`:
//!    the heads differ by at most the band (the larger of one height quantum
//!    and the tanks' one-unit level steps plus a Q16 count each), so each
//!    tank is within it of `eta` (GRAPH.md section 6).

mod graph_util;
use fluids_sim::Graph;
use fluids_sim::Storage;
use fluids_sim::graph::{FULL_OPENING, GraphSpec, LinkSpec, NodeSpec};
use graph_util::*;
use std::f64::consts::PI;

struct Case {
    a1: f64,
    a2: f64,
    side: f64,
    len: f64,
    n: f64,
    h1: f64,
    h2: f64,
}

fn build(c: &Case, spec: GraphSpec) -> Graph {
    let nodes = vec![
        NodeSpec::new(Storage::prism(0, area(c.a1)), units(c.a1 * c.h1)),
        NodeSpec::new(Storage::prism(0, area(c.a2)), units(c.a2 * c.h2)),
    ];
    let link = LinkSpec {
        a: 0,
        b: 1,
        floor: 0,
        ceiling: Some(d(c.side)),
        width: dl(c.side),
        length: dl(c.len),
        manning: manning(c.n),
        opening: FULL_OPENING,
    };
    Graph::new(spec, &fluid(), nodes, &[link])
}

/// Runs and returns the samples `(t, x)` at the link's steps.
fn samples(g: &mut Graph, secs: f64) -> Vec<(f64, f64)> {
    let dt0 = base_dt(g);
    let end = g.now + (secs / dt0) as u64;
    let mut out = vec![(0.0, level_m(g, 0) - level_m(g, 1))];
    while g.now < end {
        let due = g.next_due().expect("the pipe keeps moving");
        advance_to(g, due + 1);
        out.push((g.now as f64 * dt0, level_m(g, 0) - level_m(g, 1)));
    }
    out
}

#[test]
fn u_tube_frictionless() {
    let c = Case {
        a1: 4.0,
        a2: 2.0,
        side: 0.3,
        len: 20.0,
        n: 0.0,
        h1: 2.0,
        h2: 1.0,
    };
    let mut g = build(&c, GraphSpec::default());
    let a = c.side * c.side;
    let c1 = 1.0 / c.a1 + 1.0 / c.a2;
    let w = (G * a * c1 / c.len).sqrt();
    // Rate: the largest 2^r / 60 s with (g a / L) dt^2 <= min(A1, A2) / 2.
    let dt_max = (c.a1.min(c.a2) / 2.0 / (G * a / c.len)).sqrt();
    let rate = (dt_max * 60.0).log2().floor() as u8;
    let s = samples(&mut g, 12.0 * 2.0 * PI / w);
    assert_eq!(g.rate[0], rate, "the derived rate");
    let dt = f64::from(1u32 << rate) / 60.0;
    let wd = 2.0 * (w * dt / 2.0).asin() / dt;
    let mut cross = vec![];
    for p in s.windows(2) {
        let ((t0, x0), (t1, x1)) = (p[0], p[1]);
        if (x0 > 0.0) != (x1 > 0.0) {
            cross.push(t0 + (t1 - t0) * x0 / (x0 - x1));
        }
    }
    let nc = cross.len();
    let t_meas = 2.0 * (cross[nc - 1] - cross[0]) / (nc - 1) as f64;
    let (t_disc, t_cont) = (2.0 * PI / wd, 2.0 * PI / w);
    let theta = wd * dt;
    let interp = 2.0 * (theta * theta / 8.0) * dt / ((nc - 1) as f64 * t_disc / 2.0);
    let quant = 2.0 * DELTA / 65536.0 / (c.h1 - c.h2);
    let budget = interp + quant;
    let rel_d = (t_meas - t_disc).abs() / t_disc;
    let rel_c = (t_meas - t_cont).abs() / t_cont;
    let off = (t_disc - t_cont).abs() / t_cont;
    // Amplitude. Started from rest with a half kick, the samples are
    // exactly `x_n = A cos(n theta)`: no sample exceeds `A`, and the
    // largest sample of each half period is within half a step of the
    // crest, so at least `A cos(theta / 2)`. The state's rounding moves a
    // level by at most one unit's level step in each tank plus the Q16
    // count of each level.
    let a0 = c.h1 - c.h2;
    let e = 2.0 * (UNIT / c.a1 + UNIT / c.a2 + DELTA / 65536.0);
    let top = s.iter().map(|p| p.1.abs()).fold(0.0, f64::max);
    let mut low = f64::MAX;
    for p in s.windows(3) {
        let (y0, y1, y2) = (p[0].1.abs(), p[1].1.abs(), p[2].1.abs());
        if y1 >= y0 && y1 >= y2 {
            low = low.min(y1);
        }
    }
    let floor = a0 * (theta / 2.0).cos();
    eprintln!(
        "gate 3 U-tube: rate {rate} (dt {dt:.3} s, w dt {:.3}); period analytic {t_cont:.4} s, discrete {t_disc:.4} s, measured {t_meas:.4} s over {nc} crossings; vs discrete {rel_d:.2e} (budget {budget:.2e}), vs analytic {rel_c:.2e} (budget {:.2e}); samples peak between {low:.6} and {top:.6} m, bounds {floor:.6} and {a0:.6} m (+- {e:.1e})",
        w * dt,
        budget + off,
    );
    assert!(rel_d <= budget, "period off the scheme's dispersion relation");
    assert!(rel_c <= budget + off, "period off the analytic period");
    assert!(top <= a0 + e, "the scheme gained energy");
    assert!(low >= floor - e, "the scheme lost energy");
}

#[test]
fn u_tube_manning_decay() {
    let c = Case {
        a1: 4.0,
        a2: 2.0,
        side: 0.3,
        len: 20.0,
        n: 0.01,
        h1: 1.55,
        h2: 1.45,
    };
    // A fine base step so the time error is small against the averaging's.
    let spec = GraphSpec {
        substep_shift: 0,
        max_rate: 2,
    };
    let mut g = build(&c, spec);
    let a = c.side * c.side;
    let c1 = 1.0 / c.a1 + 1.0 / c.a2;
    let w = (G * a * c1 / c.len).sqrt();
    let r = a / (4.0 * c.side);
    let gamma = G * c.n * c.n / (a * r.powf(4.0 / 3.0) * c1);
    let a0 = c.h1 - c.h2;
    let periods = 10.0;
    let s = samples(&mut g, periods * 2.0 * PI / w);
    // Peaks of |x| per half period.
    let mut peaks: Vec<(f64, f64)> = vec![];
    for p in s.windows(3) {
        let (y0, y1, y2) = (p[0].1.abs(), p[1].1.abs(), p[2].1.abs());
        if y1 > y0 && y1 >= y2 && y1 > 1e-4 {
            peaks.push((p[1].0, y1));
        }
    }
    // Least squares of 1/A against t.
    let n = peaks.len() as f64;
    let (st, sy) = peaks.iter().fold((0.0, 0.0), |a, p| (a.0 + p.0, a.1 + 1.0 / p.1));
    let (mt, my) = (st / n, sy / n);
    let (sxy, sxx) = peaks.iter().fold((0.0, 0.0), |a, p| {
        (a.0 + (p.0 - mt) * (1.0 / p.1 - my), a.1 + (p.0 - mt).powi(2))
    });
    let slope = sxy / sxx;
    let want = 4.0 / (3.0 * PI) * gamma * w;
    let dt = f64::from(1u32 << g.rate[0]) / 60.0;
    let budget = gamma * a0 + w * dt;
    let rel = (slope - want).abs() / want;
    eprintln!(
        "gate 3 Manning: gamma {gamma:.4} /m, w {w:.4} /s, gamma A0 {:.3}, w dt {:.4}; 1/A slope measured {slope:.5}, averaged law {want:.5}: {rel:.2e} (budget {budget:.2e}); {} peaks, last {:.4} m",
        gamma * a0,
        w * dt,
        peaks.len(),
        peaks.last().unwrap().1
    );
    assert!(peaks.len() >= 10);
    assert!(rel <= budget, "decay off the averaged Manning law");
}

#[test]
fn u_tube_overdamped_comes_to_rest() {
    let c = Case {
        a1: 4.0,
        a2: 2.0,
        side: 0.05,
        len: 10.0,
        n: 0.02,
        h1: 2.0,
        h2: 1.0,
    };
    let mut g = build(&c, GraphSpec::default());
    let mut secs = 0.0;
    while g.awake() > 0 {
        run_seconds(&mut g, 600.0);
        secs += 600.0;
        assert!(secs < 400_000.0, "no rest after {secs} s");
    }
    let total = g.total();
    let eta = total as f64 * UNIT / (c.a1 + c.a2);
    let band = |a: f64| DELTA / (16.0 * a) + DELTA / 65536.0;
    let (e1, e2) = (level_m(&g, 0), level_m(&g, 1));
    eprintln!(
        "gate 3 rest: at rest after {secs} s ({} link steps, {} stopped by the rule); levels {e1:.7} m and {e2:.7} m, the total's level {eta:.7} m; off by {:.2e} and {:.2e} m (unit bands {:.2e}, {:.2e}, rest head {:.2e})",
        g.stats.link_steps,
        g.stats.stopped,
        (e1 - eta).abs(),
        (e2 - eta).abs(),
        band(c.a1),
        band(c.a2),
        DELTA
    );
    let rest = DELTA.max(band(c.a1) + band(c.a2));
    assert!((e1 - eta).abs() <= rest);
    assert!((e2 - eta).abs() <= rest);
    // At rest it costs nothing: a day of base steps does no link step.
    let before = g.stats.link_steps;
    run_seconds(&mut g, 86_400.0);
    assert_eq!(g.stats.link_steps, before);
}
