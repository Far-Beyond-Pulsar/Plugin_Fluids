//! Graph gate 2: a graph at rest has zero flux, bit for bit.
//!
//! A random graph mixes every kind of storage relation: open prisms, tables
//! built from random cells (lake basins), closed tanks partly full, closed
//! tanks pressurised exactly at the common level, and dry nodes whose bottom
//! is above it. Links have random floors (some above the level), some have
//! ceilings below it (pressurised pipes), some have friction.
//!
//! Expected (GRAPH.md section 6): every wet node holds `V(eta)` at the
//! common level `eta` (an integer height, so `V` is an integer and the
//! node's Q16 level is exactly `eta`); every dry node's bottom is at or
//! above `eta`, and every link's floor is at least both bottoms. So both
//! reconstructed heads of every link are `max(eta, floor)` and the gravity
//! term is zero exactly. With every link forced awake on every step, the
//! state must stay bit-identical for 10,000 steps, every flux zero.

mod graph_util;
use fluids_sim::graph::{FULL_OPENING, GraphSpec, LinkSpec, NodeSpec};
use fluids_sim::{Graph, Storage};
use graph_util::*;

#[test]
fn a_graph_at_one_level_is_at_rest() {
    let eta = d(3.0);
    let n = 120u64;
    let mut nodes = Vec::new();
    let mut kinds = [0usize; 5];
    for i in 0..n {
        let h = |s: u64| hash01(i, s, 7);
        let kind = (h(0) * 5.0) as usize;
        kinds[kind] += 1;
        let (storage, amount) = match kind {
            0 => {
                let s = Storage::prism(d(h(1) * 2.5), area(0.5 + 50.0 * h(2)));
                let v = s.volume_at(eta);
                (s, v)
            }
            1 => {
                // A basin from 20 random cells, some above the level.
                let s = Storage::from_cells(
                    (0..20).map(|c| (d(4.0 * hash01(i, c, 9)), area(1.0 + 99.0 * hash01(i, c, 10)))),
                );
                let v = s.volume_at(eta);
                (s, v)
            }
            2 => {
                // A closed tank, crown above the level.
                let s = Storage::closed_prism(d(h(1)), d(4.0 + h(2)), area(2.0 + 5.0 * h(3)), 3);
                let v = s.volume_at(eta);
                (s, v)
            }
            3 => {
                // A closed tank pressurised to exactly the level: its crown
                // `m K` delta below it, holding `cap + m`.
                let k = 1 + (h(2) * 7.0) as i64;
                let m = 1 + (h(3) * 50.0) as i64;
                let crown = eta - (m * k) as i32;
                let s = Storage::closed_prism(crown - d(1.0), crown, area(1.0 + h(4)), k);
                let cap = s.crown().unwrap().v;
                assert_eq!(s.level(cap + i128::from(m)), i64::from(eta) << 16);
                (s, cap + i128::from(m))
            }
            _ => (Storage::prism(eta + d(h(1) * 2.0), area(1.0 + 10.0 * h(2))), 0),
        };
        nodes.push(NodeSpec::new(storage, amount));
    }
    let mut links = Vec::new();
    for i in 0..n {
        for k in 0..3u64 {
            let j = (hash01(i, k, 11) * n as f64) as u64;
            if j == i {
                continue;
            }
            let h = |s: u64| hash01(i * 3 + k, s, 13);
            let floor = d(4.0 * h(0));
            let ceiling = (h(1) < 0.3).then(|| d(4.5 + h(2)));
            // The opening is capped at a closed node's crown and raised to
            // both bottoms; keep only links that still have an opening.
            let (na, nb) = (&nodes[i as usize].storage, &nodes[j as usize].storage);
            let lo = floor.max(na.bottom().unwrap()).max(nb.bottom().unwrap());
            let hi = [na.crown(), nb.crown()]
                .iter()
                .flatten()
                .map(|c| c.z)
                .chain(ceiling)
                .min()
                .unwrap_or(i32::MAX);
            if hi <= lo {
                continue;
            }
            links.push(LinkSpec {
                a: i as u32,
                b: j as u32,
                floor,
                ceiling,
                width: dl(0.1 + 3.0 * h(3)),
                length: dl(0.5 + 20.0 * h(4)),
                manning: if h(5) < 0.5 { manning(0.03) } else { 0 },
                opening: FULL_OPENING,
            });
        }
    }
    let mut g = Graph::new(GraphSpec::default(), &fluid(), nodes, &links);
    for l in 0..g.n_links() {
        assert_eq!(g.force(l), 0, "link {l} feels a force at rest");
    }
    let start = snapshot(&g);
    for s in 0..10_000 {
        g.wake_all();
        step(&mut g);
        assert_eq!(snapshot(&g).0, start.0, "amounts moved at step {s}");
        assert!(g.q.iter().all(|&q| q == 0) && g.r.iter().all(|&r| r == 0));
    }
    eprintln!(
        "gate 2: {} nodes (prisms {}, basins {}, closed {}, pressurised {}, dry {}), {} links; 10,000 steps, every link evaluated {} times in all, zero flux, amounts bit-identical",
        g.n_nodes(),
        kinds[0],
        kinds[1],
        kinds[2],
        kinds[3],
        kinds[4],
        g.n_links(),
        g.stats.link_steps
    );
    assert!(kinds.iter().all(|&k| k > 0));
}
