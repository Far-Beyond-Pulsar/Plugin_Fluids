//! Graph gate 4: a river of reaches.
//!
//! Thirty reaches of a wide channel, each a prism `W x L` (50 m by 1 km),
//! the bed falling `S0 L` a reach (`S0 = 5e-4`), Manning `n = 0.03`, a
//! source of `Q` at the top and a reservoir at the bottom held at normal
//! depth. Each link's floor is the upper reach's bed (the reconstruction
//! raises it to both bottoms), so its head is the upper reach's depth.
//!
//! 1. Normal depth. The link law's steady state is gravity equal to
//!    friction: `Q = W h R^(2/3) sqrt(dEta / L) / n` with `h` the upper
//!    depth. With every depth at `h_n` and `dEta = S0 L` this is Manning's
//!    normal depth exactly, so uniform flow at `h_n` is the discrete steady
//!    state. Starting at `h_n` at rest, the river must settle to it, and the
//!    outflow into the reservoir must equal the inflow.
//! 2. Kinematic celerity. A step of the inflow from 100 to 110 m^3/s
//!    travels down as a kinematic front at `dQ / (W dh)` between the two
//!    normal depths (the shock speed of the kinematic wave; diffusion
//!    widens the front but moves its midpoint at that speed). Its midpoint
//!    must pass reach 5 and reach 25 at that speed, within the spread of the
//!    kinematic celerity `dQ/dA` between the two depths plus the sampling
//!    and step resolution.
//! 3. Backwater behind a dam. The link out of reach 20 is replaced by a
//!    weir 3 m above its bed. The weir passes critical flow:
//!    `Q = W sqrt(g) (2E/3)^(3/2)`, `E` the head over the crest plus the
//!    approach velocity head. Upstream, the local inertial law's steady
//!    state is `dEta/dx = -S_f(h)`, an M1 curve without the advection term
//!    (GRAPH.md section 3). The scheme's discrete steady state is an
//!    implicit Euler step of that equation, the friction at each link taken
//!    at the upper depth; its error against the integrated curve is at most
//!    the variation of `S_f` over each reach times `L`, summed from the dam.

mod graph_util;
use fluids_sim::Graph;
use fluids_sim::Storage;
use fluids_sim::graph::{FULL_OPENING, GraphSpec, Kinematic, LinkSpec, NodeSpec};
use graph_util::*;

const W: f64 = 50.0;
const L: f64 = 1000.0;
const S0: f64 = 5e-4;
const N: f64 = 0.03;

/// Manning's n as the graph holds it (Q16): 0.03 is not a Q16 number, and
/// its rounding moves the normal depth by 2.4e-5 relative.
fn n_q() -> f64 {
    f64::from(manning(N)) / 65536.0
}
const REACHES: usize = 30;
const Q1: f64 = 100.0;
const Q2: f64 = 110.0;

fn bed(i: usize) -> f64 {
    20.0 + (REACHES - i) as f64 * S0 * L
}

/// Manning discharge at depth `h` and friction slope `s`.
fn manning_q(h: f64, s: f64) -> f64 {
    let r = W * h / (W + 2.0 * h);
    W * h * r.powf(2.0 / 3.0) * s.sqrt() / n_q()
}

/// Friction slope at depth `h` for discharge `q`.
fn sf(h: f64, q: f64) -> f64 {
    let r = W * h / (W + 2.0 * h);
    (q * n_q() / (W * h * r.powf(2.0 / 3.0))).powi(2)
}

fn normal_depth(q: f64) -> f64 {
    let (mut lo, mut hi) = (1e-3, 50.0);
    for _ in 0..200 {
        let m = 0.5 * (lo + hi);
        if manning_q(m, S0) < q { lo = m } else { hi = m }
    }
    0.5 * (lo + hi)
}

fn reach_link(a: usize, floor: f64) -> LinkSpec {
    LinkSpec {
        a: a as u32,
        b: a as u32 + 1,
        floor: d(floor),
        ceiling: None,
        width: dl(W),
        length: dl(L),
        manning: manning(N),
        opening: FULL_OPENING,
    }
}

/// The river at normal depth for `Q1`, at rest, with its source.
fn river() -> (Graph, f64) {
    let hn = normal_depth(Q1);
    let mut nodes = Vec::new();
    for i in 0..REACHES {
        let mut n = NodeSpec::new(Storage::prism(d(bed(i)), area(W * L)), units(W * L * hn));
        n.approach_width = dl(W);
        nodes.push(n);
    }
    // The reservoir: a wide basin held at normal depth over the next bed.
    let sea_area = 1e8;
    let sea_bottom = bed(REACHES) - 10.0;
    let mut sea = NodeSpec::new(
        Storage::prism(d(sea_bottom), area(sea_area)),
        units(sea_area * (bed(REACHES) + hn - sea_bottom)),
    );
    sea.kinematic = Some(Kinematic::Held);
    nodes.push(sea);
    let links: Vec<_> = (0..REACHES).map(|i| reach_link(i, bed(i))).collect();
    let mut g = Graph::new(GraphSpec::default(), &fluid(), nodes, &links);
    let q = discharge(&g, Q1);
    g.add_source(0, q, 6);
    (g, hn)
}

fn depth(g: &Graph, i: usize) -> f64 {
    level_m(g, i) - bed(i)
}

/// Runs until no depth changes by more than `eps` metres in an hour.
fn settle(g: &mut Graph, eps: f64, max_hours: u32) -> u32 {
    for h in 1..=max_hours {
        let before: Vec<f64> = (0..REACHES).map(|i| depth(g, i)).collect();
        run_aligned(g, 3600.0);
        let moved = (0..REACHES)
            .map(|i| (depth(g, i) - before[i]).abs())
            .fold(0.0, f64::max);
        if moved <= eps {
            return h;
        }
    }
    panic!("no steady state in {max_hours} h");
}

/// Outflow into the reservoir and inflow over `secs`, in m^3.
fn flows_over(g: &mut Graph, secs: f64) -> (f64, f64, f64) {
    let (d0, b0, v0) = (g.sources[0].delivered, g.ledger.boundary, g.total() - g.amount(REACHES));
    run_aligned(g, secs);
    let (d1, b1, v1) = (g.sources[0].delivered, g.ledger.boundary, g.total() - g.amount(REACHES));
    let inflow = (d1 - d0) as f64 * UNIT;
    // The boundary is the source in minus what the reservoir's hold took.
    let outflow = ((d1 - d0) - (b1 - b0)) as f64 * UNIT;
    (inflow, outflow, (v1 - v0) as f64 * UNIT)
}

#[test]
fn river_normal_depth_and_kinematic_front() {
    let (mut g, hn) = river();
    // Steady: depths still by a micrometre an hour.
    let hours = settle(&mut g, 1e-6, 96);
    let worst = (0..REACHES).map(|i| (depth(&g, i) - hn).abs()).fold(0.0, f64::max);
    let qs: Vec<f64> = (0..REACHES).map(|l| q_m3s(&g, l)).collect();
    let qworst = qs.iter().map(|q| (q - Q1).abs() / Q1).fold(0.0, f64::max);
    let (inflow, outflow, stored) = flows_over(&mut g, 6.0 * 3600.0);
    let rate = g.rate[10];
    let dt = f64::from(1u32 << rate) / 60.0;
    eprintln!(
        "gate 4 normal depth: h_n {hn:.5} m; steady after {hours} h; worst depth off {worst:.2e} m, worst link discharge off {qworst:.2e}; over 6 h inflow {inflow:.1} m^3, outflow {outflow:.1} m^3 ({:.2e}), stored {stored:.2} m^3; link rate {rate} (dt {dt:.1} s)",
        (outflow - inflow).abs() / inflow
    );
    // The steady state is uniform flow at h_n: the depth's only error is
    // the level rounding (one unit over a reach plus a Q16 count) and the
    // hour's residual drift the settle allows.
    let tol = UNIT / (W * L) * 16.0 + DELTA / 65536.0 + 1e-6;
    assert!(worst <= tol, "depth {worst} off normal depth");
    // Outflow equals inflow to the storage change the residual drift
    // allows: the river's area times 6 h of a micrometre an hour.
    let drift = W * L * REACHES as f64 * 6.0 * 1e-6;
    assert!(
        (outflow - inflow).abs() <= drift + 1.0,
        "outflow {outflow} vs inflow {inflow}"
    );
    assert!((outflow - inflow + stored).abs() < 1e-6, "ledger identity");

    // The kinematic front.
    let h2 = normal_depth(Q2);
    let hmid = 0.5 * (hn + h2);
    g.sources[0].rate = discharge(&g, Q2);
    let t0 = g.now as f64 * base_dt(&g);
    let (mut prev, mut cross) = ((t0, depth(&g, 5), depth(&g, 25)), [None, None]);
    let sample = 60.0;
    while cross[1].is_none() {
        run_seconds(&mut g, sample);
        let now = (g.now as f64 * base_dt(&g), depth(&g, 5), depth(&g, 25));
        for (k, (a, b)) in [(prev.1, now.1), (prev.2, now.2)].into_iter().enumerate() {
            if cross[k].is_none() && a < hmid && b >= hmid {
                cross[k] = Some(prev.0 + (now.0 - prev.0) * (hmid - a) / (b - a));
            }
        }
        prev = now;
        assert!(now.0 - t0 < 86_400.0, "no front");
    }
    let travel = cross[1].unwrap() - cross[0].unwrap();
    let speed = 20.0 * L / travel;
    let shock = (Q2 - Q1) / (W * (h2 - hn));
    let celerity = |h: f64| {
        let e = 1e-6;
        (manning_q(h + e, S0) - manning_q(h - e, S0)) / (2.0 * e * W)
    };
    let (c1, c2) = (celerity(hn), celerity(h2));
    let dt = f64::from(1u32 << g.rate[10]) / 60.0;
    let budget = (c2 - c1).abs() / shock + 2.0 * (sample + dt) / travel;
    let rel = (speed - shock).abs() / shock;
    eprintln!(
        "gate 4 front: depths {hn:.4} -> {h2:.4} m; midpoint speed {speed:.4} m/s over 20 km, shock speed {shock:.4} m/s, celerity {c1:.4}..{c2:.4} m/s; off {rel:.2e} (budget {budget:.2e})"
    );
    assert!(rel <= budget, "front speed off the kinematic wave");
}

#[test]
fn river_backwater_behind_a_weir() {
    let (mut g, hn) = river();
    settle(&mut g, 1e-6, 96);
    // A weir 3 m high replaces the link out of reach 20.
    let dam = 20;
    let crest = bed(dam) + 3.0;
    g.remove_link(dam as u32);
    let mut weir = reach_link(dam, crest);
    weir.manning = 0;
    g.add_link(weir);
    let hours = settle(&mut g, 1e-6, 240);
    // The weir: E = 1.5 (Q / (W sqrt g))^(2/3); H = E - u^2 / 2g with the
    // approach velocity at reach 20's depth.
    let e = 1.5 * (Q1 / (W * G.sqrt())).powf(2.0 / 3.0);
    let mut head = e;
    for _ in 0..100 {
        let u = Q1 / (W * (crest - bed(dam) + head));
        head = e - u * u / (2.0 * G);
    }
    let eta_dam = crest + head;
    let got = level_m(&g, dam);
    // Q is integral over the weir's head; its error is the steady state's
    // residual drift and the level rounding.
    let weir_tol = UNIT / (W * L) * 16.0 + DELTA / 65536.0 + 1e-6;
    eprintln!(
        "gate 4 weir: steady after {hours} h; level at the dam {got:.6} m, weir law {eta_dam:.6} m (head {head:.5} m), off {:.2e} m (budget {weir_tol:.1e}); weir link critical steps {}",
        (got - eta_dam).abs(),
        g.stats.critical
    );
    assert!((got - eta_dam).abs() <= weir_tol, "weir head");
    // The M1 curve of dEta/dx = -S_f(h), integrated upstream from the
    // scheme's own level at the dam (RK4, 1 m steps).
    let mut eta = got;
    let mut x = 0.0;
    let mut worst: f64 = 0.0;
    let mut budget = 0.0;
    let mut report = String::new();
    for i in (dam.saturating_sub(10)..dam).rev() {
        let sf_start = sf(eta - (bed(dam) + (x / L) * S0 * L), Q1);
        // Integrate from x to x + L going upstream; bed rises S0 per metre.
        let f = |xx: f64, e: f64| sf(e - (bed(dam) + xx * S0), Q1);
        let steps = 1000;
        let hstep = L / steps as f64;
        for _ in 0..steps {
            let k1 = f(x, eta);
            let k2 = f(x + hstep / 2.0, eta + hstep / 2.0 * k1);
            let k3 = f(x + hstep / 2.0, eta + hstep / 2.0 * k2);
            let k4 = f(x + hstep, eta + hstep * k3);
            eta += hstep / 6.0 * (k1 + 2.0 * k2 + 2.0 * k3 + k4);
            x += hstep;
        }
        let sf_end = f(x, eta);
        budget += L * (sf_start - sf_end).abs();
        let mine = level_m(&g, i);
        let off = (mine - eta).abs();
        worst = worst.max(off - budget);
        report += &format!(
            " r{i} {:.3}/{:.3} m (off {off:.1e}, budget {budget:.1e});",
            mine - bed(i),
            eta - bed(i)
        );
        assert!(
            off <= budget + weir_tol,
            "reach {i}: level {mine} vs M1 {eta}, budget {budget}"
        );
    }
    eprintln!("gate 4 backwater: normal depth {hn:.4} m; depth scheme/M1:{report}");
}
