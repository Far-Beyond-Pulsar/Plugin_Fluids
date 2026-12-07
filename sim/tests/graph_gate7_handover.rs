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
//! - Refusals: links between nodes whose contents differ, a partial cover.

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
    // Every column under at least 0.6 m: a film stranded on a dry top by
    // the pour's waves would drain only at the kernel's slow tail (a
    // velocity remainder of 14 Q30 a step on a 2-unit film, about 7.7e7
    // steps a unit), which is the momentum round's to settle, not this
    // gate's to wait for.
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
