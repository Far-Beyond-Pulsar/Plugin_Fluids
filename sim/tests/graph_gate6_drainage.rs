//! Graph gate 6: the drainage builder.
//!
//! 1. A tilted plane: no depression, every fill equals its height, every
//!    cell drains one step down the slope and the accumulation of the cell
//!    `i` steps from the top of its row is `i + 1` cells.
//! 2. A cone with a crater: the rim is a ring at 42 m and the outside falls
//!    away to outlets at the edge. The crater is one lake filled to 42 m; its
//!    cells are exactly the crater's, its storage relation holds exactly
//!    `sum area (42 m - h)` at 42 m, and its spill sits at 42 m. A notch cut
//!    through the rim, then filled back, then a bump inside: after each
//!    edit the incremental update equals a full build of the edited terrain
//!    (every field, every node, every link), and the water moved keeps the
//!    total to the unit.
//! 3. Nested depressions: two pits under a 10 m rim, parted by a 7 m ridge:
//!    two lakes, one saddle between them at 7 m with the ridge's crest
//!    width, a spill at 10 m, and a hierarchy of one merge at 7 m.
//! 4. One outlet per cell: on every terrain here, following the flow
//!    receivers from any cell reaches exactly one outlet, without a cycle.
//! 5. Twenty random edits on a noisy terrain with pits and flats (pits dug,
//!    mounds raised, flats made): each incremental update equals a full
//!    build and keeps the total.

mod graph_util;
use fluids_sim::drainage::{DOWNSTREAM, Key, NO, SADDLE, SEA, SPILL, is_lake, is_reach};
use fluids_sim::{Drainage, DrainageSpec, Terrain};
use graph_util::*;
use std::collections::BTreeMap;

const CELL: f64 = 10.0;

fn spec() -> DrainageSpec {
    DrainageSpec {
        sea_level: d(0.0),
        channel_area: (area(CELL * CELL) * 30) as u64,
        reach_length: dl(200.0),
        width_area: area(1e6) as u64,
        width: dl(10.0),
        manning: manning(0.035),
    }
}

/// Every cell reaches an outlet through its receivers in at most `n` steps.
fn one_outlet_each(t: &Terrain, dr: &Drainage) {
    let n = t.len();
    for c in 0..n as u32 {
        let mut x = c;
        let mut steps = 0;
        while dr.parent[x as usize] != NO {
            x = dr.parent[x as usize];
            steps += 1;
            assert!(steps <= n, "cell {c} cycles");
        }
        assert!(t.outlet[x as usize], "cell {c} ends at {x}, not an outlet");
    }
}

#[test]
fn tilted_plane() {
    let (nx, ny) = (50, 20);
    let t = Terrain::grid(
        nx,
        ny,
        dl(CELL),
        |i, _| d(0.5 * (nx - 1 - i) as f64 + 1.0),
        |i, _| i == nx - 1,
    );
    let dr = Drainage::build(&t, spec());
    for j in 0..ny {
        for i in 0..nx {
            let c = j * nx + i;
            assert_eq!(dr.fill[c], t.height[c]);
            assert_eq!(dr.acc_cells[c] as usize, i + 1, "accumulation at ({i}, {j})");
            if i + 1 < nx {
                assert_eq!(dr.parent[c] as usize, c + 1);
            }
        }
    }
    one_outlet_each(&t, &dr);
    assert!(dr.nodes.keys().all(|&k| !is_lake(k)), "a plane has no lake");
    let reaches = dr.nodes.keys().filter(|&&k| is_reach(k)).count();
    // Each row is a channel from 30 cells on: 19 cells of 10 m, 200 m
    // reaches, so one reach a row.
    assert_eq!(reaches, ny);
    assert!(dr.links.keys().all(|k| k.2 == DOWNSTREAM && k.1 == SEA));
    eprintln!(
        "gate 6 plane: {}x{} cells, fill = height, accumulation i + 1, {reaches} reaches, each into the sea",
        nx, ny
    );
}

fn crater_height(i: usize, j: usize) -> i32 {
    let (x, y) = ((i as f64 + 0.5) * CELL - 320.0, (j as f64 + 0.5) * CELL - 320.0);
    let r = (x * x + y * y).sqrt();
    let rim = 150.0;
    if r >= rim {
        d(40.0 - 0.1 * (r - rim))
    } else if r >= rim - 25.0 {
        d(42.0)
    } else {
        d(20.0 + 0.1 * r)
    }
}

fn apply(amounts: &mut BTreeMap<Key, i128>, u: &fluids_sim::drainage::Update) {
    for k in &u.removed {
        amounts.remove(k);
    }
    for (k, v) in &u.added {
        amounts.insert(*k, *v);
    }
    for (k, v) in &u.delta {
        *amounts.entry(*k).or_default() += v;
    }
}

#[test]
fn crater_lake_and_incremental_edits() {
    let n = 64;
    let mut t = Terrain::grid(n, n, dl(CELL), crater_height, |i, j| {
        i == 0 || j == 0 || i == n - 1 || j == n - 1
    });
    let mut dr = Drainage::build(&t, spec());
    one_outlet_each(&t, &dr);
    let lakes: Vec<Key> = dr.nodes.keys().copied().filter(|&k| is_lake(k)).collect();
    assert_eq!(lakes.len(), 1, "one crater lake");
    let lake = &dr.nodes[&lakes[0]];
    let rim = d(42.0);
    let inside: Vec<u32> = (0..t.len() as u32)
        .filter(|&c| {
            t.height[c as usize] < rim && {
                let (i, j) = (c as usize % n, c as usize / n);
                let (x, y) = ((i as f64 + 0.5) * CELL - 320.0, (j as f64 + 0.5) * CELL - 320.0);
                (x * x + y * y).sqrt() < 125.0
            }
        })
        .collect();
    assert_eq!(lake.cells, inside, "the lake is the crater");
    assert!(inside.iter().all(|&c| dr.fill[c as usize] == rim));
    let exact: i128 = inside
        .iter()
        .map(|&c| i128::from(rim - t.height[c as usize]) * i128::from(t.area[c as usize]))
        .sum();
    assert_eq!(lake.storage.volume_at(rim), exact, "crater volume");
    let spills: Vec<_> = dr
        .links
        .iter()
        .filter(|(k, _)| k.0 == lakes[0] && k.2 == SPILL)
        .collect();
    assert!(!spills.is_empty() && spills.iter().all(|(_, l)| l.floor == rim));
    eprintln!(
        "gate 6 crater: {} lake cells, V(42 m) {:.1} m^3 exact, {} spill link(s) at 42 m, {} nodes, {} links",
        inside.len(),
        exact as f64 * UNIT,
        spills.len(),
        dr.nodes.len(),
        dr.links.len()
    );

    // Water: the lake full to 41 m, every reach and the sea with some.
    let mut amounts: BTreeMap<Key, i128> = BTreeMap::new();
    for (&k, node) in &dr.nodes {
        let v = if is_lake(k) {
            node.storage.volume_at(d(41.0))
        } else {
            units(1000.0) + k as i128 % 977
        };
        amounts.insert(k, v);
    }
    let total: i128 = amounts.values().sum();

    // Edits: a notch through the rim to 30 m; the notch filled back; a
    // bump in the crater floor.
    let c0 = (n / 2) * n;
    let notch: Vec<u32> = (0..n as u32)
        .map(|i| c0 as u32 + i)
        .filter(|&c| t.height[c as usize] == rim)
        .collect();
    let bump: Vec<u32> = vec![(n / 2 * n + n / 2 + 3) as u32, (n / 2 * n + n / 2 + 4) as u32];
    let edits: Vec<(&str, Vec<(u32, i32)>)> = vec![
        ("notch", notch.iter().map(|&c| (c, d(30.0))).collect()),
        ("refill", notch.iter().map(|&c| (c, rim)).collect()),
        ("bump", bump.iter().map(|&c| (c, d(39.0))).collect()),
    ];
    for (name, edit) in edits {
        let old: Vec<(u32, i32)> = edit.iter().map(|&(c, _)| (c, t.height[c as usize])).collect();
        for &(c, h) in &edit {
            t.height[c as usize] = h;
        }
        let u = dr.update(&t, &old, &amounts);
        apply(&mut amounts, &u);
        let full = Drainage::build(&t, spec());
        let diff = |a: &[u32], b: &[u32]| -> Vec<(usize, u32, u32)> {
            a.iter()
                .zip(b)
                .enumerate()
                .filter(|(_, (x, y))| x != y)
                .map(|(i, (x, y))| (i, *x, *y))
                .collect()
        };
        let pd = diff(&dr.parent, &full.parent);
        if !pd.is_empty() {
            for &(c, a, b) in pd.iter().take(10) {
                eprintln!(
                    "cell {c} ({}, {}): h {} fill {} / {}; incremental parent {a}, full {b}; nb fills {:?}",
                    c % n,
                    c / n,
                    t.height[c],
                    dr.fill[c],
                    full.fill[c],
                    [c.wrapping_sub(n), c - 1, c + 1, c + n]
                        .iter()
                        .map(|&x| (x, full.fill[x], t.height[x]))
                        .collect::<Vec<_>>()
                );
            }
            panic!("{} receivers differ", pd.len());
        }
        assert_eq!(dr.fill, full.fill, "{name}: fill");
        assert_eq!(dr.parent, full.parent, "{name}: receivers");
        assert_eq!(dr.acc_area, full.acc_area, "{name}: accumulation");
        assert_eq!(dr.leaf, full.leaf, "{name}: leaves");
        assert_eq!(dr.owner, full.owner, "{name}: owners");
        assert_eq!(dr.nodes, full.nodes, "{name}: nodes");
        assert_eq!(dr.links, full.links, "{name}: links");
        assert_eq!(dr, full, "{name}: indexes");
        let keys: Vec<Key> = amounts.keys().copied().collect();
        assert_eq!(
            keys,
            dr.nodes.keys().copied().collect::<Vec<_>>(),
            "{name}: amounts for every node"
        );
        assert_eq!(amounts.values().sum::<i128>(), total, "{name}: total");
        one_outlet_each(&t, &dr);
        eprintln!(
            "gate 6 edit {name}: {} cells edited, {} refilled, {} recomputed of {}; {} nodes removed, {} (re)built, {} adjusted; equal to a full build; total unchanged",
            edit.len(),
            u.refilled,
            u.dirty,
            t.len(),
            u.removed.len(),
            u.added.len(),
            u.delta.len()
        );
    }
}

#[test]
fn nested_depressions() {
    let (nx, ny) = (41, 20);
    let h = |i: usize, j: usize| {
        if i == 0 || j == 0 || i == nx - 1 || j == ny - 1 {
            return d(0.0);
        }
        if i == 1 || j == 1 || i == nx - 2 || j == ny - 2 {
            return d(10.0);
        }
        if i == 20 {
            return d(7.0);
        }
        let (pi, pit) = if i < 20 { (10.0, 1.0) } else { (30.0, 2.0) };
        d(pit + 0.05 * ((i as f64 - pi).abs() + (j as f64 - 10.0).abs()))
    };
    let t = Terrain::grid(nx, ny, dl(CELL), h, |i, j| {
        i == 0 || j == 0 || i == nx - 1 || j == ny - 1
    });
    let dr = Drainage::build(&t, spec());
    one_outlet_each(&t, &dr);
    let lakes: Vec<Key> = dr.nodes.keys().copied().filter(|&k| is_lake(k)).collect();
    assert_eq!(lakes.len(), 2);
    let saddles: Vec<_> = dr.links.iter().filter(|(k, _)| k.2 == SADDLE).collect();
    assert_eq!(saddles.len(), 1);
    let (_, s) = saddles[0];
    assert_eq!(s.floor, d(7.0));
    assert_eq!(s.width, dl(CELL) * (ny as i64 - 4), "the crest is the ridge");
    let spill_floors: Vec<i32> = dr
        .links
        .iter()
        .filter(|(k, _)| k.2 == SPILL)
        .map(|(_, l)| l.floor)
        .collect();
    assert!(!spill_floors.is_empty() && spill_floors.iter().all(|&f| f == d(10.0)));
    let hier = dr.hierarchy();
    assert_eq!(hier, vec![(lakes[0], lakes[1], d(7.0))]);
    eprintln!(
        "gate 6 nested: 2 lakes, saddle at 7 m ({:.0} m crest), {} spill(s) at 10 m, hierarchy {:?}",
        s.width as f64 * DELTA,
        spill_floors.len(),
        hier.iter().map(|x| x.2 as f64 * DELTA).collect::<Vec<_>>()
    );
}

#[test]
fn random_edits_equal_full_builds() {
    // Value noise with pits and flats, 64 x 64; twenty random edits (pits
    // dug, mounds raised, flats made), each checked against a full build.
    let n = 64;
    let mut t = Terrain::grid(
        n,
        n,
        dl(CELL),
        |i, j| {
            d(
                (8.0 * hash01(i as u64 / 4, j as u64 / 4, 31) + 2.0 * hash01(i as u64, j as u64, 32)).floor() * 0.5
                    + 0.02 * (i + j) as f64,
            )
        },
        |i, j| i == 0 || j == 0,
    );
    let mut dr = Drainage::build(&t, spec());
    let mut amounts: BTreeMap<Key, i128> = dr
        .nodes
        .iter()
        .map(|(&k, nd)| {
            (
                k,
                if is_lake(k) {
                    nd.storage.volume_at(nd.storage.bottom().unwrap() + d(0.3))
                } else {
                    units(10.0)
                },
            )
        })
        .collect();
    let total: i128 = amounts.values().sum();
    let mut recomputed = 0;
    for e in 0..20u64 {
        let (ci, cj) = (
            1 + (hash01(e, 1, 33) * (n - 3) as f64) as usize,
            1 + (hash01(e, 2, 33) * (n - 3) as f64) as usize,
        );
        let dh = d(4.0 * hash01(e, 3, 33) - 2.0);
        let mut old = vec![];
        for j in cj..(cj + 2).min(n) {
            for i in ci..(ci + 2).min(n) {
                let c = (j * n + i) as u32;
                old.push((c, t.height[c as usize]));
                t.height[c as usize] = if e % 5 == 4 { d(3.0) } else { t.height[c as usize] + dh };
            }
        }
        let u = dr.update(&t, &old, &amounts);
        apply(&mut amounts, &u);
        recomputed += u.dirty;
        let full = Drainage::build(&t, spec());
        assert_eq!(dr, full, "edit {e}: incremental differs from a full build");
        assert_eq!(
            amounts.keys().copied().collect::<Vec<_>>(),
            dr.nodes.keys().copied().collect::<Vec<_>>()
        );
        assert_eq!(amounts.values().sum::<i128>(), total, "edit {e}: total");
        one_outlet_each(&t, &dr);
    }
    eprintln!(
        "gate 6 random edits: 20 edits of 2 x 2 cells on 64 x 64, each equal to a full build, total unchanged; {:.0} cells recomputed an edit on average",
        recomputed as f64 / 20.0
    );
}
