//! Gates 2 to 7 of step 3b (GRAPH.md section 11): a node holds what a
//! segment holds, and handing a whole node over to the columns of its
//! region and back is exact.
//!
//! - Round trips: one liquid, two liquids, a liquid with an aerosol and a
//!   dry aerosol, at different temperatures, at levels 0, 8 and 17, with
//!   amounts under one level unit: materialise then fold back restores the
//!   node bit for bit, and the world's ledger holds across both.
//! - Conservation through a change: dye and heat poured into the columns,
//!   stepped to rest, folded back: the node holds what it held plus what
//!   was booked, as integers.
//! - A static world costs no step; a kinematic node follows its level
//!   function and books the change; columns materialised from a node at
//!   rest stay at rest bit for bit.
//! - Refusals: links between nodes whose contents differ, a partial cover,
//!   a reservoir in a node's region.
//! - Removing and merging held and level nodes: contents and ledger exact,
//!   or refused where the combination has no meaning.

mod common;
use common::*;
use fluids_sim::graph::{Contents, Kinematic, LevelFn, NodeFluid};
use fluids_sim::handover::{fold_back, ledger_holds, materialise};
use fluids_sim::levels;
use fluids_sim::{
    Booked, Cell, Fluid, Graph, GraphSpec, GridSpec, Lanes, LevelConsts, LinkSpec, NodeSpec, SegmentSpec, Storage,
    SubstanceId, TileSet,
};
use std::sync::Arc;

type Seg = (usize, usize, usize);

/// A world of `nx x ny` dry open columns at level `level` over rough
/// ground (floors in `[0, 1.2]` m), in tiles of `t`, and a graph of one node
/// whose region is every column. Returns the set, the columns and the
/// region's relation.
fn ground(level: u32, nx: usize, ny: usize, t: usize, fluid: &Fluid) -> (TileSet, Vec<Seg>, Storage) {
    let mut columns = vec![];
    let mut floors = vec![];
    for j in 0..ny {
        for i in 0..nx {
            let f = delta(
                0.2 + 0.6 * ((i as f64 * 0.7).sin() * (j as f64 * 0.5).cos()) + 0.4 * hash01(i as u64, j as u64, 3),
            );
            columns.push(vec![SegmentSpec::open(f, 0)]);
            floors.push(f);
        }
    }
    let k = LevelConsts::new(level, 1);
    let tiles = TileSet::with_tile(&GridSpec { nx, ny, columns }, k, fluid, t);
    let cols: Vec<Seg> = (0..ny).flat_map(|j| (0..nx).map(move |i| (i, j, 0))).collect();
    let area = levels::unit(level) as i64;
    let storage = Storage::from_cells(floors.iter().map(|&f| (f, area)));
    (tiles, cols, storage)
}

fn graph_of(fluid: &Fluid, storage: Storage, contents: Contents) -> Graph {
    Graph::new(
        GraphSpec::default(),
        fluid,
        vec![NodeSpec::with_contents(storage, contents)],
        &[],
    )
}

/// Contents of `parts` at `t_mk` plus `odd` energy quanta (energy that is
/// no whole number of quanta a unit).
fn at_temperature(fluid: &Fluid, parts: &[(SubstanceId, u128)], t_mk: u32, odd: u128) -> Cell {
    let mut l = Lanes::from_cell(&cell_of(parts, 0), &fluid.table, vec![]);
    l.set_temperature(&fluid.table, t_mk);
    l.energy += odd;
    l.cell(&fluid.table)
}

fn id(fluid: &Fluid, name: &str) -> SubstanceId {
    fluid.table.id(name).unwrap()
}

fn mpu(fluid: &Fluid, name: &str) -> u128 {
    u128::from(fluid.table.get(id(fluid, name)).mass_per_unit)
}

/// Materialise then fold back, checking the node, the class the columns
/// take, the world's ledger and that the tiles are freed.
fn round_trip(level: u32, contents: impl Fn(&Storage) -> Contents, uniform: bool) {
    let fluid = fluid_of(&sample_table(), "water", 293_150);
    let (mut tiles, cols, storage) = ground(level, 12, 10, 4, &fluid);
    let contents = contents(&storage);
    let mut g = graph_of(&fluid, storage.clone(), contents);
    let before = (g.contents(0).clone(), g.amount(0), g.fluid(0));
    assert!(ledger_holds(&g, &tiles));
    materialise(&mut g, 0, &mut tiles, &cols);
    assert!(g.is_materialised(0));
    assert_eq!((g.contents(0), g.amount(0)), (&Cell::default(), 0));
    assert!(ledger_holds(&g, &tiles), "ledger after materialise");
    let (_, u, h, m) = tiles.class_counts();
    eprintln!(
        "gate 2: level {level}, node {:?}, tiles {:?}",
        before.2,
        tiles.class_counts()
    );
    if uniform {
        assert!(
            u > 0 && h == 0 && m == 0,
            "one liquid at one energy stays Uniform: {:?}",
            tiles.class_counts()
        );
    }
    assert_eq!(
        cells(&tiles)
            .iter()
            .fold(Cell::default(), |a, c| fluids_sim::handover::add_contents(&a, c)),
        before.0,
        "the columns hold the node's contents"
    );
    fold_back(&mut g, 0, &mut tiles, &cols);
    assert_eq!(
        (g.contents(0).clone(), g.amount(0), g.fluid(0)),
        before,
        "a round trip restores the node"
    );
    assert_eq!(g.storage[0], storage);
    assert!(ledger_holds(&g, &tiles), "ledger after fold back");
    let (e, u, h, m) = tiles.class_counts();
    assert_eq!((u, h, m), (0, 0, 0), "the tiles are freed ({e} empty)");
    assert!(cells(&tiles).iter().all(|c| *c == Cell::default()));
}

/// The node's amount for a level `m` metres over the lowest floor, plus
/// `odd` base units (a remainder under one level unit at any level).
fn volume_at(s: &Storage, m: f64, odd: i128) -> i128 {
    let z = s.bottom().unwrap();
    s.volume_floor(i64::from(z + delta(m)) << 16) + odd
}

#[test]
fn gate2_round_trips_are_exact() {
    let fluid = fluid_of(&sample_table(), "water", 293_150);
    let (w, dye, smoke) = (id(&fluid, "water"), id(&fluid, "dye"), id(&fluid, "smoke"));
    let (mw, md) = (mpu(&fluid, "water"), mpu(&fluid, "dye"));
    for level in [0u32, 8, 17] {
        let unit = levels::unit(level) as i128;
        // One liquid at the fill's temperature, the remainder odd.
        round_trip(level, |s| Contents::Fill(volume_at(s, 0.7, unit / 3 + 7)), true);
        // A node whose whole amount is under one level unit.
        round_trip(level, |_| Contents::Fill(unit / 2 + 5), true);
        // One liquid at another temperature.
        round_trip(
            level,
            |s| {
                let v = volume_at(s, 0.5, 11) as u128;
                Contents::Cell(at_temperature(&fluid, &[(w, v * mw)], 280_000, 0))
            },
            false,
        );
        // Two liquids at 30 C with mass under a unit and odd energy.
        round_trip(
            level,
            |s| {
                let (a, b) = (volume_at(s, 0.4, 3) as u128, volume_at(s, 0.1, 1) as u128);
                Contents::Cell(at_temperature(
                    &fluid,
                    &[(w, a * mw + 5), (dye, b * md + 3)],
                    303_150,
                    12_345,
                ))
            },
            false,
        );
        // A liquid carrying an aerosol at 50 C.
        round_trip(
            level,
            |s| {
                let a = volume_at(s, 0.4, 3) as u128;
                Contents::Cell(at_temperature(&fluid, &[(w, a * mw), (smoke, 1_000_003)], 323_150, 77))
            },
            false,
        );
        // A dry aerosol (no liquid: equal shares) at 60 C.
        round_trip(
            level,
            |_| Contents::Cell(at_temperature(&fluid, &[(smoke, 99_999_989)], 333_150, 5)),
            false,
        );
    }
}

#[test]
fn gate3_conservation_through_a_change() {
    let fluid = fluid_of(&sample_table(), "water", 293_150);
    let (w, dye) = (id(&fluid, "water"), id(&fluid, "dye"));
    let (mut tiles, cols, storage) = ground(2, 16, 16, 8, &fluid);
    // Every column under at least 0.6 m: at 0.9 m the pour's waves strand
    // a 2-unit film on a high column whose links owe it in remainders and
    // never rest (KERNEL.md section 5, "A film the remainders owe";
    // tests/thin_film_drain.rs), which is the momentum round's to settle,
    // not this gate's to wait for.
    let v = volume_at(&storage, 2.2, 5) as u128;
    let mut g = graph_of(
        &fluid,
        storage,
        Contents::Cell(at_temperature(&fluid, &[(w, v * mpu(&fluid, "water"))], 293_150, 0)),
    );
    let before = g.contents(0).clone();
    materialise(&mut g, 0, &mut tiles, &cols);
    // Dye into four wet columns, heat into three others.
    let mut booked = Booked::default();
    let mut dye_in = 0u128;
    let wet: Vec<Seg> = cols
        .iter()
        .copied()
        .filter(|&(i, j, k)| tiles.amount(i, j, k) > 0)
        .collect();
    for (n, &(i, j, k)) in wet.iter().step_by(wet.len() / 7).take(7).enumerate() {
        if n < 4 {
            let m = 40_000_000_017 + n as u128;
            booked += tiles.add_mass(i, j, k, dye, m, 303_150);
            dye_in += m;
        } else {
            booked += tiles.add_energy(i, j, k, 9_876_543_210_123 + n as i128);
        }
    }
    assert!(ledger_holds(&g, &tiles));
    // The pour moves nothing until the first step reads it.
    let mut steps = 0u64;
    loop {
        step(&mut tiles);
        assert!(ledger_holds(&g, &tiles));
        steps += 1;
        if at_rest(&tiles) && tiles.links_at_rest(&cols) {
            break;
        }
        assert!(steps < 2_000_000, "no rest");
    }
    assert!(steps > 1, "the pour moved water");
    eprintln!("gate 3: rest after {steps} steps; dye {dye_in} quanta, booked {booked:?}");
    fold_back(&mut g, 0, &mut tiles, &cols);
    let after = g.contents(0).clone();
    assert_eq!(mass_in(&after, w), mass_in(&before, w), "water");
    assert_eq!(mass_in(&after, dye), dye_in, "dye");
    let (_, b0) = g.cell_totals(&before);
    let (_, b1) = g.cell_totals(&after);
    assert_eq!(b1.mass, b0.mass + booked.mass, "mass");
    assert_eq!(b1.energy, b0.energy + booked.energy, "energy");
    assert!(ledger_holds(&g, &tiles));
}

/// Columns materialised from a node at rest are at rest (gate 6), and a
/// world of static nodes and sleeping tiles costs no step (gate 4).
#[test]
fn gate4_and_6_rest_costs_nothing() {
    let fluid = fluid_of(&sample_table(), "water", 293_150);
    let level = 2;
    let (mut tiles, cols, storage) = ground(level, 32, 24, 8, &fluid);
    let v = volume_at(&storage, 0.8, 3);
    // Node 0: the lake. Nodes 1 to 3: tanks at one level, a held sea.
    let tank = Storage::prism(0, 1 << 16);
    let mut sea = NodeSpec::new(tank.clone(), 5 << 16);
    sea.kinematic = Some(Kinematic::Held);
    let nodes = vec![
        NodeSpec::new(storage, v),
        NodeSpec::new(tank.clone(), 5 << 16),
        NodeSpec::new(tank.clone(), 5 << 16),
        sea,
    ];
    let link = |a, b| LinkSpec {
        a,
        b,
        floor: delta(0.1),
        ceiling: None,
        width: i64::from(delta(1.0)),
        length: i64::from(delta(10.0)),
        manning: 0,
        opening: fluids_sim::graph::FULL_OPENING,
    };
    let mut g = Graph::new(GraphSpec::default(), &fluid, nodes, &[link(1, 2), link(2, 3)]);
    // The exact level: the heads within {floor(eta), floor(eta) + 1}.
    let s = &g.storage[0];
    let seg = s.segs()[s.segs().partition_point(|x| x.v <= v) - 1];
    let lam_floor = i128::from(seg.z) + (v - seg.v).div_euclid(i128::from(seg.area));
    materialise(&mut g, 0, &mut tiles, &cols);
    let mut at = [0usize; 2];
    for &(i, j, k) in &cols {
        if tiles.amount(i, j, k) > 0 || tiles.remainder(i, j, k) > 0 {
            let h = i128::from(tiles.head(i, j, k));
            assert!(
                h == lam_floor || h == lam_floor + 1,
                "head {h} against floor(eta) {lam_floor}"
            );
            at[(h - lam_floor) as usize] += 1;
        }
    }
    eprintln!(
        "gate 6: {} columns, {} wet: {} heads at floor(eta), {} at floor(eta) + 1; classes {:?}",
        cols.len(),
        at[0] + at[1],
        at[0],
        at[1],
        tiles.class_counts()
    );
    let s0 = snapshot(&tiles);
    for _ in 0..1000 {
        step(&mut tiles);
        assert!(at_rest(&tiles), "a link moved");
    }
    assert_eq!(snapshot(&tiles), s0, "1,000 steps change no bit");
    // Gate 4: let the graph's woken links step to rest, then 10,000 ticks.
    while g.awake() > 0 {
        g.step();
    }
    step(&mut tiles);
    assert_eq!(tiles.awake(), 0, "the lake's tiles sleep");
    let (ns, ls, ts) = (g.stats.node_steps, g.stats.link_steps, tiles.tile_steps());
    for _ in 0..10_000 {
        g.advance(1);
        step(&mut tiles);
    }
    let visited = (
        g.stats.node_steps - ns,
        g.stats.link_steps - ls,
        tiles.tile_steps() - ts,
    );
    eprintln!("gate 4: before the ticks {ns} node, {ls} link, {ts} tile steps; during 10,000 ticks {visited:?}");
    assert_eq!(visited, (0, 0, 0), "a static world visits no node, link or tile");
    assert!(ledger_holds(&g, &tiles));
}

#[test]
fn gate5_kinematic_level() {
    let fluid = fluid_of(&sample_table(), "water", 293_150);
    // A prism of 2^16 units a delta: its level is the volume in Q16 exactly.
    let prism = Storage::prism(0, 1 << 16);
    // A tide: a triangle wave between 1 m and 1.5 m, period 600 base steps.
    let lo = i64::from(delta(1.0)) << 16;
    let amp = i64::from(delta(0.5)) << 16;
    let f = move |t: u64| {
        let p = (t % 600) as i64;
        let x = if p < 300 { p } else { 600 - p };
        lo + amp * x / 300
    };
    let mut tide = NodeSpec::new(prism.clone(), 0);
    tide.kinematic = Some(Kinematic::Level(LevelFn(Arc::new(f))));
    let basin = NodeSpec::new(Storage::prism(delta(0.5), 1 << 14), 0);
    let link = LinkSpec {
        a: 0,
        b: 1,
        floor: delta(0.5),
        ceiling: None,
        width: i64::from(delta(2.0)),
        length: i64::from(delta(20.0)),
        manning: fluids_sim::graph::FULL_OPENING / 64,
        opening: fluids_sim::graph::FULL_OPENING,
    };
    let mut g = Graph::new(GraphSpec::default(), &fluid, vec![tide, basin], &[link]);
    let w = id(&fluid, "water");
    let mpu = i128::from(fluid.table.get(w).mass_per_unit);
    let NodeFluid::One { eps, .. } = g.fluid(0) else {
        panic!("the tide is water")
    };
    assert_eq!(g.level(0), f(0));
    let mut moved = 0i128;
    for _ in 0..3000 {
        let (v0, b0, m0, e0) = (
            g.amount(0),
            g.ledger.boundary,
            g.ledger.mass_boundary,
            g.ledger.energy_boundary,
        );
        let basin0 = g.amount(1);
        g.step();
        moved += g.amount(1) - basin0;
        assert_eq!(g.level(0), f(g.now), "the level is the function's value");
        // What the step booked is the reservoir's change: the tide's change
        // plus what its link moved out of it.
        let d = g.ledger.boundary - b0;
        assert_eq!(d, g.amount(0) - v0 + (g.amount(1) - basin0));
        assert_eq!(g.ledger.mass_boundary - m0, d * mpu);
        assert_eq!(g.ledger.energy_boundary - e0, (d * i128::from(eps)) << 16);
        assert!(g.ledger_holds());
    }
    assert!(moved > 0, "the tide filled the basin");
    eprintln!(
        "gate 5: 3000 base steps, level = f(now) after each; booked volume {} mass {} energy {}; the basin holds {}",
        g.ledger.boundary,
        g.ledger.mass_boundary,
        g.ledger.energy_boundary,
        g.amount(1)
    );
}

fn two_tanks(a: Contents, b: Contents) -> Graph {
    let fluid = fluid_of(&sample_table(), "water", 293_150);
    let tank = Storage::prism(0, 1 << 16);
    Graph::new(
        GraphSpec::default(),
        &fluid,
        vec![
            NodeSpec::with_contents(tank.clone(), a),
            NodeSpec::with_contents(tank, b),
        ],
        &[LinkSpec {
            a: 0,
            b: 1,
            floor: 0,
            ceiling: None,
            width: i64::from(delta(1.0)),
            length: i64::from(delta(5.0)),
            manning: 0,
            opening: fluids_sim::graph::FULL_OPENING,
        }],
    )
}

#[test]
#[should_panic(expected = "carries amounts only")]
fn gate7_refuses_a_link_between_substances() {
    let fluid = fluid_of(&sample_table(), "water", 293_150);
    let dye = id(&fluid, "dye");
    two_tanks(
        Contents::Fill(3 << 16),
        Contents::Cell(at_temperature(
            &fluid,
            &[(dye, (3u128 << 16) * mpu(&fluid, "dye"))],
            293_150,
            0,
        )),
    );
}

#[test]
#[should_panic(expected = "carries amounts only")]
fn gate7_refuses_a_link_between_temperatures() {
    let fluid = fluid_of(&sample_table(), "water", 293_150);
    let w = id(&fluid, "water");
    two_tanks(
        Contents::Fill(3 << 16),
        Contents::Cell(at_temperature(
            &fluid,
            &[(w, (3u128 << 16) * mpu(&fluid, "water"))],
            303_150,
            0,
        )),
    );
}

#[test]
#[should_panic(expected = "carries amounts only")]
fn gate7_refuses_to_move_a_mixture() {
    let fluid = fluid_of(&sample_table(), "water", 293_150);
    let dye = id(&fluid, "dye");
    let mut g = two_tanks(Contents::Fill(5 << 16), Contents::Fill(1 << 16));
    g.put_contents(0, &cell_of(&[(dye, 1_000_000_000)], 0));
    for _ in 0..100 {
        g.step();
    }
}

#[test]
fn gate7_moves_one_fluid_exactly() {
    let mut g = two_tanks(Contents::Fill(5 << 16), Contents::Fill(1 << 16));
    let total = g.contents(0).energy + g.contents(1).energy;
    for _ in 0..2000 {
        g.step();
        assert!(g.ledger_holds());
        assert_eq!(g.contents(0).energy + g.contents(1).energy, total);
        assert_eq!(g.fluid(0), g.fluid(1));
    }
    assert!(g.amount(0) < 5 << 16);
}

#[test]
#[should_panic(expected = "a partial cover is refused")]
fn gate7_refuses_a_partial_cover() {
    let fluid = fluid_of(&sample_table(), "water", 293_150);
    let (mut tiles, cols, storage) = ground(0, 8, 8, 4, &fluid);
    let v = volume_at(&storage, 0.5, 0);
    let mut g = graph_of(&fluid, storage, Contents::Fill(v));
    materialise(&mut g, 0, &mut tiles, &cols[1..]);
}

// ---- Refusals and edits of held and level nodes (step 3b review) ----

/// A world whose column (2, 3) is a reservoir; otherwise [`ground`]'s.
fn ground_with_reservoir(level: u32, fluid: &Fluid) -> (TileSet, Vec<Seg>, Storage) {
    let (_, cols, storage) = ground(level, 8, 8, 4, fluid);
    let (plain, _, _) = ground(level, 8, 8, 4, fluid);
    let columns = cols
        .iter()
        .map(|&(i, j, k)| {
            let mut s = SegmentSpec::open(plain.floor(i, j, k), 0);
            s.fixed = (i, j) == (2, 3);
            vec![s]
        })
        .collect();
    let tiles = TileSet::with_tile(
        &GridSpec { nx: 8, ny: 8, columns },
        LevelConsts::new(level, 1),
        fluid,
        4,
    );
    assert!(tiles.is_reservoir(2, 3, 0) && !tiles.is_reservoir(3, 3, 0));
    (tiles, cols, storage)
}

#[test]
#[should_panic(expected = "column (2, 3, 0) is a reservoir")]
fn gate7_refuses_to_materialise_into_a_reservoir() {
    let fluid = fluid_of(&sample_table(), "water", 293_150);
    let (mut tiles, cols, storage) = ground_with_reservoir(2, &fluid);
    let v = volume_at(&storage, 0.5, 0);
    let mut g = graph_of(&fluid, storage, Contents::Fill(v));
    materialise(&mut g, 0, &mut tiles, &cols);
}

#[test]
#[should_panic(expected = "column (2, 3, 0) is a reservoir")]
fn gate7_refuses_to_fold_back_from_a_reservoir() {
    let fluid = fluid_of(&sample_table(), "water", 293_150);
    let (mut tiles, cols, storage) = ground(2, 8, 8, 4, &fluid);
    let v = volume_at(&storage, 0.5, 0);
    let mut g = graph_of(&fluid, storage, Contents::Fill(v));
    materialise(&mut g, 0, &mut tiles, &cols);
    // The same region with a reservoir in it: the fold is refused before
    // anything is read or moved.
    let (mut other, _, _) = ground_with_reservoir(2, &fluid);
    fold_back(&mut g, 0, &mut other, &cols);
}

/// Three tanks with no links: 0 and 1 of the given contents and kinds,
/// 2 dynamic water. Every node a prism of 2^16 units a delta.
fn tanks(a: (Contents, Option<Kinematic>), b: (Contents, Option<Kinematic>)) -> Graph {
    let fluid = fluid_of(&sample_table(), "water", 293_150);
    let tank = Storage::prism(0, 1 << 16);
    let node = |(c, k): (Contents, Option<Kinematic>)| {
        let mut n = NodeSpec::with_contents(tank.clone(), c);
        n.kinematic = k;
        n
    };
    Graph::new(
        GraphSpec::default(),
        &fluid,
        vec![node(a), node(b), node((Contents::Fill(2 << 16), None))],
        &[],
    )
}

fn level_at(units: i64) -> Option<Kinematic> {
    Some(Kinematic::Level(LevelFn(Arc::new(move |_| units << 16))))
}

/// Dye at 30 C: another substance at another energy a unit.
fn dye_cell(units: u128) -> Cell {
    let fluid = fluid_of(&sample_table(), "water", 293_150);
    let dye = id(&fluid, "dye");
    at_temperature(&fluid, &[(dye, (units << 16) * mpu(&fluid, "dye"))], 303_150, 7)
}

/// What the ledger has booked: (volume, mass, energy).
fn booked(g: &Graph) -> (i128, i128, i128) {
    (g.ledger.boundary, g.ledger.mass_boundary, g.ledger.energy_boundary)
}

#[test]
fn gate7_remove_a_held_node() {
    // A held node removed into a dynamic one: its contents move, nothing is
    // booked, and the node it went into is not held.
    let mut g = tanks(
        (Contents::Fill(5 << 16), None),
        (Contents::Fill(3 << 16), Some(Kinematic::Held)),
    );
    g.put_contents(1, &dye_cell(1));
    let (c0, c1, b0) = (g.contents(0).clone(), g.contents(1).clone(), booked(&g));
    g.remove_node(1, 0);
    assert_eq!(*g.contents(0), fluids_sim::handover::add_contents(&c0, &c1));
    assert_eq!(booked(&g), b0, "a move between nodes books nothing");
    assert!(g.ledger_holds());
    // The held node's contents were its definition plus the dye; the node
    // 0 now holds both and is dynamic: a hand-out takes it.
    let out = g.hand_out(0);
    assert_eq!(out, fluids_sim::handover::add_contents(&c0, &c1));
}

#[test]
fn gate7_remove_into_a_held_node() {
    // A dynamic node removed into a held one: the held node is restored to
    // its definition and the removed contents leave at the boundary.
    let mut g = tanks(
        (Contents::Fill(5 << 16), Some(Kinematic::Held)),
        (Contents::Fill(1 << 16), None),
    );
    g.put_contents(1, &dye_cell(2));
    let (def, c1, b0) = (g.contents(0).clone(), g.contents(1).clone(), booked(&g));
    let (v1, t1) = g.cell_totals(&c1);
    g.remove_node(1, 0);
    assert_eq!(*g.contents(0), def, "the held node keeps its definition");
    assert_eq!(
        booked(&g),
        (b0.0 - v1, b0.1 - t1.mass, b0.2 - t1.energy),
        "the removed contents are booked out"
    );
    assert!(g.ledger_holds());
}

#[test]
fn gate7_remove_a_level_node() {
    // A level node removed into a dynamic one: its contents move and it no
    // longer sets anything; the steps after it change no node.
    let mut g = tanks((Contents::Fill(5 << 16), None), (Contents::Fill(0), level_at(3)));
    g.step();
    assert_eq!(g.amount(1), 3 << 16, "the level node follows its function");
    let (c0, c1, b0) = (g.contents(0).clone(), g.contents(1).clone(), booked(&g));
    g.remove_node(1, 0);
    let sum = fluids_sim::handover::add_contents(&c0, &c1);
    assert_eq!(*g.contents(0), sum);
    assert_eq!(booked(&g), b0);
    for _ in 0..10 {
        g.step();
    }
    assert_eq!(*g.contents(0), sum, "no function sets the node it went into");
    assert_eq!(booked(&g), b0);
    assert!(g.ledger_holds());
}

#[test]
#[should_panic(expected = "takes no other node's contents")]
fn gate7_refuses_to_remove_into_a_level_node() {
    let mut g = tanks((Contents::Fill(0), level_at(3)), (Contents::Fill(1 << 16), None));
    g.step();
    g.remove_node(1, 0);
}

#[test]
fn gate7_merge_held_nodes() {
    // A held node off its definition (dye put in, which no link has
    // restored) merged with a dynamic one: the merged node is held at the
    // definition plus the dynamic node's contents, and the dye leaves at
    // the boundary.
    let mut g = tanks(
        (Contents::Fill(5 << 16), Some(Kinematic::Held)),
        (Contents::Fill(1 << 16), None),
    );
    let def = g.contents(0).clone();
    let b0 = booked(&g);
    g.put_contents(0, &dye_cell(1));
    assert_ne!(booked(&g), b0);
    let c1 = g.contents(1).clone();
    g.merge(0, 1);
    let sum = fluids_sim::handover::add_contents(&def, &c1);
    assert_eq!(*g.contents(0), sum, "held at its definition plus the other's contents");
    assert_eq!(g.storage[0], Storage::prism(0, 2 << 16));
    assert_eq!(booked(&g), b0, "the dye put in is booked back out");
    assert!(g.ledger_holds());

    // Two held nodes: the merged node is held at the sum of the
    // definitions, which is what they hold, so nothing is booked.
    let mut g = tanks(
        (Contents::Fill(5 << 16), Some(Kinematic::Held)),
        (Contents::Fill(3 << 16), Some(Kinematic::Held)),
    );
    let (c0, c1, b0) = (g.contents(0).clone(), g.contents(1).clone(), booked(&g));
    g.merge(0, 1);
    assert_eq!(*g.contents(0), fluids_sim::handover::add_contents(&c0, &c1));
    assert_eq!(booked(&g), b0);
    assert!(g.ledger_holds());
}

#[test]
#[should_panic(expected = "a node whose level follows a function is not merged")]
fn gate7_refuses_to_merge_into_a_level_node() {
    let mut g = tanks((Contents::Fill(0), level_at(3)), (Contents::Fill(1 << 16), None));
    g.merge(0, 1);
}

#[test]
#[should_panic(expected = "a node whose level follows a function is not merged")]
fn gate7_refuses_to_merge_a_level_node() {
    let mut g = tanks((Contents::Fill(1 << 16), None), (Contents::Fill(0), level_at(3)));
    g.merge(0, 1);
}
