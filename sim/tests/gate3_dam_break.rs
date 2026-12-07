//! Gate 3: dam breaks against Stoker's (wet bed) and Ritter's (dry bed)
//! solutions at three resolutions (levels 0, 1, 2: 0.25, 0.5, 1 m cells).
//!
//! Expected values:
//! - The scheme is first-order, conservative and upwind. For solutions
//!   with discontinuities the L1 error of such schemes converges at least
//!   as dx^(1/2) (Kuznetsov's bound for monotone conservative schemes) and
//!   at most as dx: the observed order over the three resolutions must be
//!   at least 1/2, and each refinement must reduce the error.
//! - The front: a front displaced by `e` adds at least `e * h_level` to the
//!   L1 error, where `h_level` is the depth at which the front is measured.
//!   So the front's position error is at most `L1 / h_level` plus the half
//!   cell a cell-centred reading can place it in, and its speed error is
//!   that divided by `t`. Stoker's shock is read at the middle of its jump,
//!   `(h_m + h_r) / 2` with `h_level = h_m - h_r`; Ritter's front at 5 % of
//!   `h0`.
//! - Substeps keep the Courant number of the fastest characteristic
//!   (`|u| + sqrt(g h)`, at most `2 sqrt(g h0)` at Ritter's front) the same
//!   at every resolution (KERNEL.md section 4). A level's step is
//!   `2^L / (60 n)` s on cells of `2^(L - 2)` m, so `dt / dx = 1 / (15 n)` at
//!   every level and n = 4 at all three.

mod common;
use common::*;
use fluids_sim::LevelConsts;

const LENGTH: f64 = 100.0;
const DAM: f64 = 50.0;
const H0: f64 = 1.0;
const T_END: f64 = 4.0;

/// Stoker's middle state for h_l over h_r: (h_m, u_m, shock speed).
fn stoker_middle(hl: f64, hr: f64) -> (f64, f64, f64) {
    let cl = (G * hl).sqrt();
    let f = |hm: f64| 2.0 * (cl - (G * hm).sqrt()) - (hm - hr) * (G * (hm + hr) / (2.0 * hm * hr)).sqrt();
    let (mut lo, mut hi) = (hr, hl);
    for _ in 0..200 {
        let mid = 0.5 * (lo + hi);
        if f(mid) > 0.0 { lo = mid } else { hi = mid }
    }
    let hm = 0.5 * (lo + hi);
    let um = 2.0 * (cl - (G * hm).sqrt());
    (hm, um, um * hm / (hm - hr))
}

/// Exact depth at x, t for a dam at DAM between H0 and hr (hr = 0: Ritter).
fn exact(x: f64, t: f64, hr: f64) -> f64 {
    let cl = (G * H0).sqrt();
    let xi = (x - DAM) / t;
    if xi <= -cl {
        return H0;
    }
    let raref = |xi: f64| (2.0 * cl - xi).powi(2) / (9.0 * G);
    if hr == 0.0 {
        return if xi < 2.0 * cl { raref(xi) } else { 0.0 };
    }
    let (hm, um, s) = stoker_middle(H0, hr);
    let cm = (G * hm).sqrt();
    if xi <= um - cm {
        raref(xi)
    } else if xi < s {
        hm
    } else {
        hr
    }
}

struct Run {
    dx: f64,
    l1: f64,
    front: f64,
    front_exact: f64,
}

fn run(level: u32, substeps: u32, hr: f64, front_level: f64) -> Run {
    let k = LevelConsts::new(level, substeps);
    let h = dx(level);
    let n = (LENGTH / h) as usize;
    let mut c = channel(k, &water(0), n, |_| 0.0, |x| if x < DAM { H0 } else { hr });
    let steps = (T_END / dt(&k)).round() as u64;
    for _ in 0..steps {
        step(&mut c);
    }
    let t = c.steps as f64 * dt(&k);
    assert!((t - T_END).abs() < 1e-9);
    // L1 against the exact cell average (32 samples a cell).
    let mut l1 = 0.0;
    for i in 0..n {
        let avg: f64 = (0..32)
            .map(|q| exact((i as f64 + (q as f64 + 0.5) / 32.0) * h, t, hr))
            .sum::<f64>()
            / 32.0;
        l1 += (depth_m(&c, i) - avg).abs() * h;
    }
    // Front: the last crossing of front_level from the right, interpolated
    // between cell centres.
    let d: Vec<f64> = (0..n).map(|i| depth_m(&c, i)).collect();
    let mut front = f64::NAN;
    for i in (0..n - 1).rev() {
        if d[i] >= front_level && d[i + 1] < front_level {
            let f = (d[i] - front_level) / (d[i] - d[i + 1]);
            front = (i as f64 + 0.5 + f) * h;
            break;
        }
    }
    let front_exact = if hr == 0.0 {
        DAM + t * (2.0 * (G * H0).sqrt() - 3.0 * (G * front_level).sqrt())
    } else {
        DAM + t * stoker_middle(H0, hr).2
    };
    Run {
        dx: h,
        l1,
        front,
        front_exact,
    }
}

fn check(name: &str, hr: f64, front_level: f64, h_level: f64) {
    let runs: Vec<Run> = [(2, 4), (1, 4), (0, 4)]
        .iter()
        .map(|&(l, n)| run(l, n, hr, front_level))
        .collect();
    for (i, r) in runs.iter().enumerate() {
        let order = if i > 0 {
            (runs[i - 1].l1 / r.l1).log2()
        } else {
            f64::NAN
        };
        let speed_err = (r.front - r.front_exact) / T_END;
        let allowed = (r.l1 / h_level + r.dx / 2.0) / T_END;
        eprintln!(
            "gate 3 {name}: dx {:.2} m  L1 {:.5} m^2  order {:.3}  front {:.3} m (exact {:.3})  speed error {:+.4} m/s (allowed {:.4})",
            r.dx, r.l1, order, r.front, r.front_exact, speed_err, allowed
        );
        assert!(
            speed_err.abs() <= allowed,
            "{name} dx {}: front speed error {speed_err} > {allowed}",
            r.dx
        );
        if i > 0 {
            assert!(r.l1 < runs[i - 1].l1, "{name}: refinement did not reduce the L1 error");
        }
    }
    let order = (runs[0].l1 / runs[2].l1).log2() / 2.0;
    eprintln!("gate 3 {name}: order over 1 m -> 0.25 m: {order:.3}");
    assert!(order >= 0.5, "{name}: L1 order {order} under Kuznetsov's 1/2");
}

#[test]
fn stoker_wet_bed() {
    let hr = 0.1;
    let (hm, um, s) = stoker_middle(H0, hr);
    eprintln!("Stoker h_m {hm:.5} m, u_m {um:.5} m/s, shock {s:.5} m/s");
    check("Stoker", hr, 0.5 * (hm + hr), hm - hr);
}

#[test]
fn ritter_dry_bed() {
    check("Ritter", 0.0, 0.05 * H0, 0.05 * H0);
}
