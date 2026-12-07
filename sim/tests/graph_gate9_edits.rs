//! Graph gate 9: changes while running.
//!
//! Tanks joined by pipes and channels run with a source; between runs the
//! graph is edited: a breach (a link added), a valve throttled and closed,
//! a link removed, a node added with water from outside, a node split by a
//! causeway, two nodes merged, a node removed into another, water put,
//! taken and pumped. After every edit and every step the ledger holds
//! (the total equals the initial amount plus what crossed the boundary);
//! an edit that moves no water across the boundary leaves the total
//! unchanged at the instant it is made; a closed valve carries nothing; a
//! split keeps both parts at the old level within one unit's level step.
//! At the end, with the source off, the graph comes to rest.

mod graph_util;
use fluids_sim::graph::{FULL_OPENING, GraphSpec, LinkSpec, NodeSpec};
use fluids_sim::{Graph, Storage};
use graph_util::*;

fn pipe(a: u32, b: u32, floor: f64, side: f64, len: f64) -> LinkSpec {
    LinkSpec {
        a,
        b,
        floor: d(floor),
        ceiling: Some(d(floor + side)),
        width: dl(side),
        length: dl(len),
        manning: manning(0.015),
        opening: FULL_OPENING,
    }
}

fn channel(a: u32, b: u32, floor: f64, width: f64, len: f64) -> LinkSpec {
    LinkSpec {
        a,
        b,
        floor: d(floor),
        ceiling: None,
        width: dl(width),
        length: dl(len),
        manning: manning(0.03),
        opening: FULL_OPENING,
    }
}

fn check(g: &Graph, what: &str) {
    assert!(g.ledger_holds(), "{what}: ledger");
}

#[test]
fn edits_keep_the_ledger() {
    let nodes = vec![
        NodeSpec::new(Storage::prism(0, area(200.0)), units(200.0 * 3.0)),
        NodeSpec::new(Storage::prism(d(0.5), area(150.0)), units(150.0 * 1.0)),
        NodeSpec::new(Storage::prism(d(-1.0), area(300.0)), units(300.0 * 2.0)),
        NodeSpec::new(Storage::closed_prism(d(-2.0), d(1.0), area(20.0), 4), units(20.0 * 3.0)),
    ];
    let links = vec![
        channel(0, 1, 1.0, 2.0, 30.0),
        pipe(1, 2, 0.5, 0.4, 50.0),
        pipe(2, 3, -0.8, 0.3, 20.0),
    ];
    let mut g = Graph::new(GraphSpec::default(), &fluid(), nodes, &links);
    let q = discharge(&g, 2.0);
    g.add_source(0, q, 4);
    let mut edits = 0;

    run_seconds(&mut g, 300.0);
    // A breach between 0 and 2.
    let t = g.total();
    let breach = g.add_link(channel(0, 2, 1.5, 1.0, 40.0));
    assert_eq!(g.total(), t);
    check(&g, "breach");
    edits += 1;
    run_seconds(&mut g, 300.0);

    // Throttle, then close the valve on link 0.
    g.set_opening(0, FULL_OPENING / 4);
    check(&g, "throttle");
    run_seconds(&mut g, 120.0);
    g.set_opening(0, 0);
    check(&g, "close");
    edits += 2;
    for _ in 0..200 {
        let due = g.next_due().unwrap();
        advance_to(&mut g, due + 1);
        assert_eq!((g.q[0], g.r[0]), (0, 0), "a closed valve carries nothing");
    }
    g.set_opening(0, FULL_OPENING);
    edits += 1;

    // Remove the breach.
    let t = g.total();
    g.remove_link(breach);
    assert_eq!(g.total(), t);
    check(&g, "remove link");
    edits += 1;
    run_seconds(&mut g, 300.0);

    // A node added with water from outside, linked in.
    let b0 = g.ledger.boundary;
    let extra = units(50.0 * 2.0);
    let n4 = g.add_node(NodeSpec::new(Storage::prism(d(0.2), area(50.0)), extra));
    assert_eq!(g.ledger.boundary, b0 + extra);
    g.add_link(channel(n4, 2, 0.4, 1.0, 25.0));
    check(&g, "add node");
    edits += 2;
    run_seconds(&mut g, 300.0);

    // A causeway splits node 2 (300 m^2) into 120 + 180 m^2; the breach
    // side's links go to the new part.
    let t = g.total();
    let level = g.level(2);
    let second = g.split(
        2,
        Storage::prism(d(-1.0), area(120.0)),
        Storage::prism(d(-1.0), area(180.0)),
        |l| l == 2,
    );
    assert_eq!(g.total(), t, "split keeps the total");
    let step = |a: f64| ((UNIT / a) / DELTA * 65536.0).ceil() as i64 + 1;
    assert!((g.level(2) - level).abs() <= step(120.0));
    assert!((g.level(second as usize) - level).abs() <= step(180.0));
    g.add_link(channel(2, second, -0.5, 0.5, 10.0));
    check(&g, "split");
    edits += 2;
    run_seconds(&mut g, 300.0);

    // Merge node 1 into node 0 (the wall between them removed).
    let t = g.total();
    g.merge(0, 1);
    assert_eq!(g.total(), t, "merge keeps the total");
    check(&g, "merge");
    edits += 1;
    run_seconds(&mut g, 300.0);

    // Remove the added node into node 0.
    let t = g.total();
    g.remove_node(n4, 0);
    assert_eq!(g.total(), t, "remove node keeps the total");
    check(&g, "remove node");
    edits += 1;
    run_seconds(&mut g, 300.0);

    // Put, take, pump.
    g.put(3, units(5.0));
    let took = g.take(0, units(30.0));
    assert_eq!(took, units(30.0));
    let t = g.total();
    let moved = g.transfer(second, 0, units(10.0));
    assert_eq!(g.total(), t);
    assert!(moved > 0);
    check(&g, "put take pump");
    edits += 3;

    // Source off: the graph must come to rest.
    g.sources[0].rate = 0;
    let mut secs = 0.0;
    while g.awake() > 0 {
        run_seconds(&mut g, 600.0);
        secs += 600.0;
        if secs >= 2.0e6 {
            for l in 0..g.n_links() {
                if g.link_alive[l] {
                    eprintln!(
                        "link {l} {}->{} q {} r {} rate {} deliver {} next {} levels {} {} amounts {} {} floor {} ceil {}",
                        g.link_a[l],
                        g.link_b[l],
                        g.q[l],
                        g.r[l],
                        g.rate[l],
                        g.deliver[l],
                        g.next[l],
                        g.level(g.link_a[l] as usize),
                        g.level(g.link_b[l] as usize),
                        g.amount(g.link_a[l] as usize),
                        g.amount(g.link_b[l] as usize),
                        g.floor[l],
                        g.ceiling[l]
                    );
                }
            }
            panic!("no rest after the edits");
        }
    }
    check(&g, "rest");
    let before = g.stats.link_steps;
    run_seconds(&mut g, 3600.0);
    assert_eq!(g.stats.link_steps, before, "at rest nothing steps");
    eprintln!(
        "gate 9: {edits} edits while running (breach, throttle, close, reopen, remove link, add node, link it, split, link the parts, merge, remove node, put, take, pump); ledger held after each edit and each step; at rest {secs:.0} s after the source stopped; {} link steps in all",
        g.stats.link_steps
    );
}
