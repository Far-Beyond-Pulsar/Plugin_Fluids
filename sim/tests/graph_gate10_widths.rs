//! Graph gate 10 (widths): Earth-scale values fit the graph's integer
//! types, asserted on the real arithmetic. Run it in a debug build too:
//! overflow checks are on there, so a width that does not fit panics.
//!
//! The extremes: the world ocean (3.6e14 m^2, 1.33e18 m^3), heights from
//! the Mariana trench to Everest (-11 km to 8.8 km), the Amazon's discharge
//! (2e5 m^3/s) at the base step and at the coarsest rate (2^24 base
//! steps), and a drainage terrain of planet-sized cells summing the Earth's
//! surface. Each is put through the code path that holds it: storage
//! relations (level, volume, marginal, rise), a graph step with the ocean as
//! a node and the Amazon as a link, the outflow limiter's 256-bit division,
//! accumulation.

mod graph_util;
use fluids_sim::graph::{FULL_OPENING, GraphSpec, LinkSpec, NodeSpec};
use fluids_sim::storage::{LEVEL_LIMIT, LEVEL_SHIFT};
use fluids_sim::{Drainage, DrainageSpec, Graph, Storage, Terrain};
use graph_util::*;

const OCEAN_AREA: f64 = 3.61e14;
const OCEAN_VOLUME: f64 = 1.335e18;
const EARTH_AREA: f64 = 5.1e14;

#[test]
fn earth_scale_widths() {
    // The ocean as a basin: 4096 cells of the ocean's area, floors from the
    // trench to the shelf.
    let cell = OCEAN_AREA / 4096.0;
    let ocean = Storage::from_cells((0..4096u64).map(|i| (d(-11_000.0 + 10_800.0 * hash01(i, 1, 2)), area(cell))));
    let full = ocean.volume_at(0);
    let full_m3 = full as f64 * UNIT;
    // Random floors between the trench and the shelf: the ocean's volume to
    // within a factor of a few.
    assert!(
        full_m3 > OCEAN_VOLUME / 2.0 && full_m3 < 4.0 * OCEAN_VOLUME,
        "ocean volume {full_m3:e}"
    );
    assert!(
        full > i128::from(i64::MAX),
        "the ocean does not fit i64 units: amounts are i128"
    );
    // Level and volume at the extremes, Galois: V(level(v)) <= v.
    for v in [0i128, 1, full / 3, full, full + units(OCEAN_AREA * 8_800.0)] {
        let l = ocean.level(v);
        assert!(l.abs() < LEVEL_LIMIT);
        assert!(ocean.volume_floor(l) <= v);
        let _ = ocean.marginal(v);
        let _ = ocean.rise(v);
    }
    // Everest's height in Q16 delta fits i64 with room; i32 delta holds
    // +-131 km.
    let everest = i64::from(d(8_848.0)) << LEVEL_SHIFT;
    assert!(everest < LEVEL_LIMIT >> 10);
    assert!(f64::from(i32::MAX) * DELTA > 131_000.0);

    // A graph: the ocean, a continental lake (Caspian: 3.7e11 m^2,
    // 7.8e13 m^3), the Amazon's channel into the ocean, a source of the
    // Amazon's discharge into the lake.
    let caspian = Storage::prism(d(-1_025.0), area(3.71e11));
    let lake_v = units(7.82e13);
    let nodes = vec![NodeSpec::new(ocean.clone(), full), NodeSpec::new(caspian, lake_v)];
    let link = LinkSpec {
        a: 1,
        b: 0,
        floor: d(-30.0),
        ceiling: None,
        width: dl(10_000.0),
        length: dl(50_000.0),
        manning: manning(0.03),
        opening: FULL_OPENING,
    };
    for max_rate in [0u8, 24] {
        let mut g = Graph::new(
            GraphSpec {
                substep_shift: 0,
                max_rate,
            },
            &fluid(),
            nodes.clone(),
            &[link],
        );
        let q = discharge(&g, 2.0e5);
        // Q32 units a base step at 1/60 s: 2e5 / 60 * 2^18 * 2^32 = 3.75e18,
        // 41% of i64; its flux at the coarsest rate, q 2^24, needs i128.
        assert!(q > i128::from(i64::MAX) / 4);
        assert!((q << 24) > i128::from(i64::MAX) && (q << 24) < i128::MAX >> 8);
        g.add_source(1, q, 0);
        for _ in 0..2_000 {
            step(&mut g);
        }
        let flow = q_m3s(&g, 0);
        assert!(flow.is_finite());
        eprintln!(
            "gate 10 widths: ocean {:.3e} m^3 ({full} units, {:.1}x i64), Amazon {:.0} m^3/s = {q} Q32 units a base step; max rate {max_rate}: link at rate {}, {flow:.3e} m^3/s after 2000 steps, ledger exact",
            full_m3,
            full as f64 / i64::MAX as f64,
            2.0e5,
            g.rate[0]
        );
    }

    // Accumulation of the Earth's surface in u64 area units: 1024 x 1024
    // cells of the Earth's area, the sum asserted exactly on a strip.
    let earth_cell = EARTH_AREA / (1024.0 * 1024.0);
    let side = dl(earth_cell.sqrt());
    let nx = 4096;
    let t = Terrain::grid(nx, 1, side, |i, _| d(1.0 + i as f64), |i, _| i == 0);
    let dr = Drainage::build(
        &t,
        DrainageSpec {
            sea_level: 0,
            channel_area: u64::MAX,
            reach_length: i64::MAX,
            width_area: 1,
            width: 1,
            manning: 0,
        },
    );
    assert_eq!(dr.acc_area[0], t.area.iter().map(|&a| a as u64).sum::<u64>());
    let earth_units = (EARTH_AREA * 16.0) as u64;
    assert!(
        earth_units < u64::MAX / 1000,
        "the Earth's area in u64 area units with room"
    );
    eprintln!(
        "gate 10 widths: Earth's surface {earth_units} area units ({:.1e} of u64); cell side {:.1} km = {side} delta",
        earth_units as f64 / u64::MAX as f64,
        earth_cell.sqrt() / 1000.0
    );
}
