//! Graph gate 5: a lake fills to its spill level, then sits at the weir
//! head.
//!
//! A bowl of 400 cells of 10 m (a paraboloid, 0 to 10 m) is one lake node,
//! its storage relation built from its cells. A spill link 20 m wide, its
//! floor 6 m up, drains it into a reservoir held below the floor. A source
//! of 50 m^3/s fills it.
//!
//! 1. Until the lake holds `V(6 m)` nothing may leave: every unit the
//!    source delivered is in the lake, bit for bit, and the reservoir
//!    receives nothing.
//! 2. Then it spills. At steady state the spill passes critical flow over
//!    a broad crest with no approach velocity (the node's approach width is
//!    zero, a pool): `Q = W sqrt(g) (2H/3)^(3/2)`, so the lake sits at
//!    `6 m + H`, `H = 1.5 (Q / (W sqrt g))^(2/3)`.

mod graph_util;
use fluids_sim::graph::{FULL_OPENING, GraphSpec, Kinematic, LinkSpec, NodeSpec};
use fluids_sim::{Graph, Storage};
use graph_util::*;

const Q: f64 = 50.0;
const WEIR: f64 = 20.0;
const SPILL: f64 = 6.0;

#[test]
fn lake_fills_then_sits_at_the_weir_head() {
    let cells = (0..400).map(|i| {
        let (x, y) = ((i % 20) as f64 * 10.0 - 95.0, (i / 20) as f64 * 10.0 - 95.0);
        (d(0.0005 * (x * x + y * y)), area(100.0))
    });
    let bowl = Storage::from_cells(cells);
    let full = bowl.volume_at(d(SPILL));
    let lake_area = bowl.area_at(d(SPILL + 1.0)) as f64 / 16.0;
    let mut sea = NodeSpec::new(Storage::prism(d(-20.0), area(1e6)), units(1e6 * 10.0));
    sea.kinematic = Some(Kinematic::Held);
    let link = LinkSpec {
        a: 0,
        b: 1,
        floor: d(SPILL),
        ceiling: None,
        width: dl(WEIR),
        length: dl(10.0),
        manning: 0,
        opening: FULL_OPENING,
    };
    let mut g = Graph::new(
        GraphSpec::default(),
        &fluid(),
        vec![NodeSpec::new(bowl, 0), sea],
        &[link],
    );
    let q = discharge(&g, Q);
    g.add_source(0, q, 6);

    // Filling: every unit delivered is in the lake until it holds V(spill).
    let mut checks = 0u64;
    while g.amount(0) < full {
        run_seconds(&mut g, 10.0);
        let delivered = g.sources[0].delivered;
        if g.amount(0) <= full {
            assert_eq!(g.amount(0), delivered, "water left before the lake was full");
            assert_eq!(g.ledger.boundary, delivered, "the reservoir received water early");
            checks += 1;
        }
    }
    let fill_s = g.now as f64 * base_dt(&g);
    let want_fill = full as f64 * UNIT / Q;

    // Spilling: settle to a micrometre an hour, then read the level as the
    // link reads it.
    let mut hours = 0;
    loop {
        let before = level_m(&g, 0);
        run_aligned(&mut g, 3600.0);
        hours += 1;
        if (level_m(&g, 0) - before).abs() <= 1e-6 {
            break;
        }
        assert!(hours < 200, "no steady state");
    }
    let head = 1.5 * (Q / (WEIR * G.sqrt())).powf(2.0 / 3.0);
    let got = level_m(&g, 0) - SPILL;
    let tol = UNIT / lake_area + DELTA / 65536.0 + 1e-6;
    eprintln!(
        "gate 5: filled V(spill) {:.1} m^3 in {fill_s:.0} s (at Q {want_fill:.0} s), {checks} checks with every delivered unit in the lake; steady after {hours} h at head {got:.7} m, weir law {head:.7} m, off {:.2e} m (budget {tol:.1e}); link rate {}, critical steps {}",
        full as f64 * UNIT,
        (got - head).abs(),
        g.rate[0],
        g.stats.critical
    );
    assert!(checks > 10);
    assert!((got - head).abs() <= tol, "lake not at the weir head");
}
