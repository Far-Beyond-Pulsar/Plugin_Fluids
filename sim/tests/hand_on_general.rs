//! The hand-on of stranded remainders (SUBSTANCES.md 5.3) through general
//! links, across tile edges, gives the same bits at every tile size.
//!
//! Derivation (SUBSTANCES.md 5.3, "Which windows see a hand-on"): a
//! hand-on from link `l` to link `m` through their shared segment `d`
//! changes a value a tile writes only when `d` is within one column of the
//! tile, and every link on such a segment (dense, patched or general) is
//! one phase C runs on in that tile's window. So every window that writes
//! a value a hand-on changes evaluates that hand-on, on the same inputs.
//!
//! Scene: a 48 x 6 channel at level 0. Columns 10 to 39 are caves: a
//! closed chamber 0.3 m high on the bed, under a slab, and an open segment
//! above it from 0.4 m. Water stands 1 m deep left of the caves and 0.2 m
//! right of them, so the chambers carry a pressurised flow through general
//! links (a chamber column is general), past tile edges at multiples of 4,
//! 7 and 32 (the flow rocks back and forth: the domain is closed). A few
//! units of dye sit in the chambers at columns 27 and 28 and in the
//! basin: dilute, so it moves by its link remainders and the hand-on.
//! Expected: the state and every segment's contents are
//! bit-identical in tiles of 4, 7 and 32 after every step, and dye reaches
//! the chambers past column 32.

mod common;
use common::*;
use fluids_sim::{GridSpec, LevelConsts, SegmentSpec, TileSet};

const NX: usize = 48;
const NY: usize = 6;

fn scene(t: usize) -> TileSet {
    let f = fluid_of(&sample_table(), "water", 293_150);
    let dye = f.table.id("dye").unwrap();
    let mut columns = vec![];
    for _j in 0..NY {
        for i in 0..NX {
            let level = if i < 10 { delta(1.0) } else { delta(0.2) };
            if (10..40).contains(&i) {
                let ceil = delta(0.3);
                let top = delta(0.4);
                columns.push(vec![
                    SegmentSpec {
                        floor: 0,
                        ceiling: Some(ceil),
                        amount: i64::from(ceil),
                        fixed: false,
                    },
                    SegmentSpec::open(top, i64::from((level - top).max(0))),
                ]);
            } else {
                columns.push(vec![SegmentSpec::open(0, i64::from(level))]);
            }
        }
    }
    let mut c = TileSet::with_tile(
        &GridSpec {
            nx: NX,
            ny: NY,
            columns,
        },
        LevelConsts::new(0, 2),
        &f,
        t,
    );
    // A unit of a 1 t/m^3 liquid at level 0 is 10^6 quanta.
    for j in 0..NY {
        c.add_mass(8, j, 0, dye, 3_000_000, 293_150);
        c.add_mass(27, j, 0, dye, 5_000_000, 293_150);
        c.add_mass(28, j, 0, dye, 1_000_000, 293_150);
    }
    c
}

#[test]
fn dilute_dye_through_cave_links_is_the_same_at_every_tile_size() {
    let sizes = [4usize, 7, 32];
    let mut runs: Vec<TileSet> = sizes.iter().map(|&t| scene(t)).collect();
    let dye = runs[0].table.id("dye").unwrap();
    let steps = if cfg!(debug_assertions) { 600 } else { 1500 };
    let mut far = 0u128;
    for s in 1..=steps {
        for c in runs.iter_mut() {
            step(c);
        }
        let (want, want_cells) = (snapshot(&runs[0]), cells(&runs[0]));
        for (c, &t) in runs.iter().zip(&sizes).skip(1) {
            assert_eq!(snapshot(c), want, "tiles of {t} differ at step {s}");
            assert_eq!(cells(c), want_cells, "tiles of {t}: contents differ at step {s}");
        }
        far = far.max(
            (33..40)
                .flat_map(|i| (0..NY).map(move |j| (i, j)))
                .map(|(i, j)| mass_in(&runs[0].cell(i, j, 0), dye))
                .sum(),
        );
    }
    let total = mass_of(&runs[0], dye);
    eprintln!(
        "hand-on through general links: {steps} steps in tiles of 4, 7 and 32 bit-identical; dye {} units in all, at most {} units in the chambers past column 32",
        total as f64 / 1e6,
        far as f64 / 1e6
    );
    assert!(
        far > 0,
        "the dye must cross the tile edge at column 32 through the chambers"
    );
}
