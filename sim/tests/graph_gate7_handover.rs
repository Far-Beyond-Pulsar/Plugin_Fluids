//! Graph gate 7: hand-overs between a node and columns.
//!
//! 1. Materialise: columns covering part of a lake take their share at the
//!    lake's level. Every unit is accounted for; each column's surface is
//!    within one unit's level step of the lake's level, below it; the lake
//!    keeps the rest under its relation minus the covered region, its level
//!    at or above the old one by at most the columns' roundings.
//! 2. Fold back restores the node bit for bit: amount and relation.
//! 3. A full cover leaves the node nothing; the columns hold all of it.
//! 4. A reach's flux into edge columns and a tile's edge outflow into a node
//!    sum exactly, in both directions; shares follow the weights within one
//!    unit.
//! 5. The edge level of columns is the level of their summed relation.

mod graph_util;
use fluids_sim::drainage::is_lake;
use fluids_sim::handover::{Cover, edge_into_node, edge_level, fold_back, materialise, reach_into_edge};
use fluids_sim::storage::LEVEL_SHIFT;
use fluids_sim::{Drainage, DrainageSpec, Storage, Terrain};
use graph_util::*;

fn crater() -> (Terrain, Storage, Vec<u32>) {
    let n = 48;
    let t = Terrain::grid(
        n,
        n,
        dl(10.0),
        |i, j| {
            let (x, y) = ((i as f64 + 0.5) * 10.0 - 240.0, (j as f64 + 0.5) * 10.0 - 240.0);
            let r = (x * x + y * y).sqrt();
            if r >= 150.0 {
                d(40.0 - 0.1 * (r - 150.0))
            } else if r >= 125.0 {
                d(42.0)
            } else {
                d(20.0 + 0.1 * r + 0.37 * hash01(i as u64, j as u64, 3))
            }
        },
        |i, j| i == 0 || j == 0 || i == n - 1 || j == n - 1,
    );
    let dr = Drainage::build(
        &t,
        DrainageSpec {
            sea_level: 0,
            channel_area: u64::MAX,
            reach_length: dl(200.0),
            width_area: 1,
            width: 1,
            manning: 0,
        },
    );
    let (_, lake) = dr.nodes.iter().find(|(k, _)| is_lake(**k)).unwrap();
    (t, lake.storage.clone(), lake.cells.clone())
}

#[test]
fn materialise_and_fold_back() {
    let (t, storage, cells) = crater();
    let cover = |cs: &[u32]| -> Vec<Cover> {
        cs.iter()
            .map(|&c| Cover {
                floor: t.height[c as usize],
                area: t.area[c as usize],
            })
            .collect()
    };
    for &level in &[30.0, 36.5, 41.9] {
        let v = storage.volume_at(d(level)) + 12_345;
        let eta = storage.level(v);
        // Part: every third cell.
        let part: Vec<u32> = cells.iter().copied().step_by(3).collect();
        let cv = cover(&part);
        let m = materialise(v, &storage, &cv);
        let sum: i128 = m.amounts.iter().map(|&a| i128::from(a)).sum::<i128>() + m.node_amount;
        assert_eq!(sum, v, "materialise keeps every unit");
        let mut worst = 0i64;
        for (c, &a) in cv.iter().zip(&m.amounts) {
            if a == 0 {
                assert!(i64::from(c.floor) << LEVEL_SHIFT >= eta - (1 << LEVEL_SHIFT) / c.area.max(1) - 1);
                continue;
            }
            // Column surface (Q16) = floor + a / area.
            let surf =
                (i64::from(c.floor) << LEVEL_SHIFT) + ((i128::from(a) << LEVEL_SHIFT) / i128::from(c.area)) as i64;
            let step = (1i64 << LEVEL_SHIFT) / c.area + 1;
            assert!(
                surf <= eta && eta - surf <= step,
                "column surface {surf} vs level {eta}"
            );
            worst = worst.max(eta - surf);
        }
        let new_eta = m.node_storage.level(m.node_amount);
        let rest_area = m.node_storage.area_at(d(level)).max(1);
        let bound = (cv.len() as i64 * (1 << LEVEL_SHIFT)) / rest_area + 1;
        assert!(
            new_eta >= eta && new_eta - eta <= bound,
            "node level {new_eta} vs {eta} (bound {bound})"
        );
        let (back_v, back_s) = fold_back(m.node_amount, &m.node_storage, &cv, &m.amounts);
        assert_eq!(back_v, v);
        assert_eq!(back_s, storage, "fold back restores the relation");
        // Full cover.
        let full = cover(&cells);
        let mf = materialise(v, &storage, &full);
        assert_eq!(mf.node_amount, 0);
        assert!(mf.node_storage.is_empty());
        assert_eq!(mf.amounts.iter().map(|&a| i128::from(a)).sum::<i128>(), v);
        let (bv, bs) = fold_back(mf.node_amount, &mf.node_storage, &full, &mf.amounts);
        assert_eq!((bv, &bs), (v, &storage));
        eprintln!(
            "gate 7 materialise at {level} m: {} of {} cells, every unit kept, columns within {:.2e} m below the level, lake level up {:.2e} m (bound {:.2e}); fold back exact; full cover exact",
            part.len(),
            cells.len(),
            worst as f64 / 65536.0 * DELTA,
            (new_eta - eta) as f64 / 65536.0 * DELTA,
            bound as f64 / 65536.0 * DELTA
        );
    }
}

#[test]
fn edges() {
    for flux in [0i64, 1, 7, 1_000_003, -999_999, i64::from(i32::MAX)] {
        let w: Vec<u64> = (0..13).map(|i| 1 + (hash01(i, flux as u64, 5) * 1e6) as u64).collect();
        let parts = reach_into_edge(flux, &w);
        assert_eq!(parts.iter().sum::<i64>(), flux);
        let total: u64 = w.iter().sum();
        for (p, &wi) in parts.iter().zip(&w) {
            let exact = flux as f64 * wi as f64 / total as f64;
            assert!((*p as f64 - exact).abs() < 1.0 + 1e-9, "share {p} vs {exact}");
        }
        assert_eq!(edge_into_node(&parts), i128::from(flux));
    }
    // Zero weights: equal shares.
    assert_eq!(reach_into_edge(10, &[0, 0, 0]), vec![4, 3, 3]);
    // Edge level: equal floors give floor + sum a / sum area.
    let cols = [
        Cover {
            floor: d(5.0),
            area: 1600,
        },
        Cover {
            floor: d(5.0),
            area: 1600,
        },
    ];
    let lv = edge_level(&cols, &[3200 * 100, 0]);
    assert_eq!(lv, (i64::from(d(5.0)) << LEVEL_SHIFT) + (100 << LEVEL_SHIFT));
    eprintln!(
        "gate 7 edges: reach into edge and edge into node sum exactly, shares within one unit; edge level of the summed relation"
    );
}
