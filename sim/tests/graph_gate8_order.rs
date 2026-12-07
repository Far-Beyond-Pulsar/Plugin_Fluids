//! Graph gate 8: the result does not depend on the order links and nodes
//! are visited or on the thread count.
//!
//! A random graph far from rest (every storage kind, pressurised pipes,
//! weirs, rough and smooth links, very short stiff links, nearly empty
//! nodes with many links, reservoirs and sources) runs the same number of
//! base steps sequentially, in shuffled orders, and on 2, 3 and 4 threads.
//! It also runs every base step in slices of a few laws a call
//! (`step_slice`). The whole state must be bit-identical at every
//! checkpoint, and the run
//! must reach every branch of the law (limited outflow, stiff links, the
//! critical cap, stops by the rest rule) so the claim covers them.

mod graph_util;
use fluids_sim::graph::{FULL_OPENING, GraphSchedule, GraphSpec, Kinematic, LinkSpec, NodeSpec};
use fluids_sim::{Graph, Storage};
use graph_util::*;

fn graph() -> Graph {
    let n = 3000u64;
    let mut nodes = Vec::new();
    for i in 0..n {
        let h = |s: u64| hash01(i, s, 21);
        let kind = (h(0) * 5.0) as usize;
        let (storage, amount) = match kind {
            0 => {
                let s = Storage::prism(d(h(1) * 3.0), area(0.5 + 30.0 * h(2)));
                let v = s.volume_at(d(h(1) * 3.0 + 4.0 * h(3)));
                (s, v)
            }
            1 => {
                let s = Storage::from_cells(
                    (0..12).map(|c| (d(4.0 * hash01(i, c, 22)), area(1.0 + 50.0 * hash01(i, c, 23)))),
                );
                let v = s.volume_at(d(1.0 + 5.0 * h(3)));
                (s, v)
            }
            2 => {
                let s = Storage::closed_prism(d(h(1)), d(3.0 + h(2)), area(1.0 + 4.0 * h(3)), 3);
                let cap = s.crown().unwrap().v;
                (s, cap + (h(4) * 4000.0) as i128)
            }
            3 => (Storage::prism(d(h(1) * 2.0), area(0.2 + h(2))), (h(3) * 50.0) as i128),
            _ => (
                Storage::prism(d(h(1) * 6.0), area(5.0 + 10.0 * h(2))),
                units(h(3) * 20.0),
            ),
        };
        let mut s = NodeSpec::new(storage, amount);
        s.approach_width = if h(5) < 0.5 { dl(1.0 + 3.0 * h(6)) } else { 0 };
        s.kinematic = (h(7) < 0.03).then_some(Kinematic::Held);
        nodes.push(s);
    }
    let mut links = Vec::new();
    for i in 0..n {
        for k in 0..3u64 {
            let j = (hash01(i, k, 24) * n as f64) as u64;
            if j == i {
                continue;
            }
            let h = |s: u64| hash01(i * 3 + k, s, 25);
            let (na, nb) = (&nodes[i as usize].storage, &nodes[j as usize].storage);
            let floor = d(3.0 * h(0));
            let ceiling = (h(1) < 0.3).then(|| d(3.5 + 2.0 * h(2)));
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
            let stiff = h(3) < 0.1;
            links.push(LinkSpec {
                a: i as u32,
                b: j as u32,
                floor,
                ceiling,
                width: dl(0.1 + 4.0 * h(4)),
                length: if stiff { dl(0.01) } else { dl(0.5 + 30.0 * h(5)) },
                manning: if h(6) < 0.6 { manning(0.01 + 0.05 * h(7)) } else { 0 },
                opening: if h(8) < 0.1 { FULL_OPENING / 3 } else { FULL_OPENING },
            });
        }
    }
    let mut g = Graph::new(
        GraphSpec {
            substep_shift: 2,
            max_rate: 12,
        },
        &fluid(),
        nodes,
        &links,
    );
    for s in 0..6u32 {
        let q = discharge(&g, 0.3 * f64::from(s + 1));
        g.add_source(s * 37, q, s as u8);
    }
    let q = discharge(&g, -0.5);
    g.add_source(11, q, 3);
    g
}

fn state(g: &Graph) -> impl PartialEq + std::fmt::Debug {
    (
        snapshot(g),
        g.ledger.boundary,
        g.stats.link_steps,
        g.sources.iter().map(|s| (s.acc, s.delivered)).collect::<Vec<_>>(),
    )
}

#[test]
fn order_and_threads_change_no_bit() {
    let schedules = [
        GraphSchedule::Sequential,
        GraphSchedule::Shuffled(1),
        GraphSchedule::Shuffled(0xDEAD_BEEF),
        GraphSchedule::Threads(2),
        GraphSchedule::Threads(3),
        GraphSchedule::Threads(4),
    ];
    let mut runs: Vec<Graph> = schedules.iter().map(|_| graph()).collect();
    let checkpoints = 6;
    let chunk = 500;
    let mut secs = vec![0.0; schedules.len()];
    // The same steps in slices of a few laws a call (a step spread over
    // frame ticks).
    let budgets = [1usize, 7, 100];
    let mut sliced: Vec<Graph> = budgets.iter().map(|_| graph()).collect();
    let mut slice_secs = 0.0;
    for c in 0..checkpoints {
        for ((g, &s), t) in runs.iter_mut().zip(&schedules).zip(secs.iter_mut()) {
            let t0 = std::time::Instant::now();
            g.advance_with(chunk, s);
            *t += t0.elapsed().as_secs_f64();
            assert!(g.ledger_holds(), "ledger under {s:?} at checkpoint {c}");
        }
        for (g, &b) in sliced.iter_mut().zip(&budgets) {
            let t0 = std::time::Instant::now();
            for _ in 0..chunk {
                while !g.step_slice(b) {}
            }
            slice_secs += t0.elapsed().as_secs_f64();
        }
        let first = state(&runs[0]);
        for (g, b) in sliced.iter().zip(&budgets) {
            assert_eq!(state(g), first, "slices of {b} laws differ at checkpoint {c}");
        }
        for (g, s) in runs.iter().zip(&schedules).skip(1) {
            assert_eq!(state(g), first, "{s:?} differs at checkpoint {c}");
        }
    }
    let st = runs[0].stats;
    eprintln!(
        "gate 8: {} nodes, {} links, {} base steps under 6 schedules (sequential, 2 shuffles, 2/3/4 threads), and in slices of 1, 7 and 100 laws a call, bit-identical at {checkpoints} checkpoints; {} link steps, limited {}, stiff {}, critical {}, stopped {}; seconds per schedule {:.2?}, sliced runs {slice_secs:.2}",
        runs[0].n_nodes(),
        runs[0].n_links(),
        st.base_steps,
        st.link_steps,
        st.limited,
        st.stiff,
        st.critical,
        st.stopped,
        secs
    );
    assert!(
        st.limited > 0 && st.stiff > 0 && st.critical > 0 && st.stopped > 0,
        "a branch was not reached"
    );
}
