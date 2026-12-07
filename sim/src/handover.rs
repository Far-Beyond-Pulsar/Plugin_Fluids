//! Hand-overs between a graph node and the columns of a tile set
//! (GRAPH.md section 11), and the rule every hand-over shares a conserved
//! integer by ([`apportion`]).
//!
//! A node holds what a column segment holds: the mass of each substance and
//! the sensible energy (`Cell`). Step 3b covers a node whole: every column
//! of its region is materialised, or none.
//!
//! - [`materialise`] moves a node's contents into the columns of its region,
//!   well mixed: each column gets the node's composition and temperature,
//!   every part split by [`split_contents`], and the node keeps nothing and
//!   is marked materialised (the tiles are then the one place its fluid is).
//! - [`fold_back`] moves what the columns hold back into the node, whatever
//!   class their tiles became, and frees the columns. The columns must be at
//!   rest, so no kinetic energy is lost.
//!
//! Every quantity that leaves one side enters the other: the graph books the
//! hand-over in its ledger and the tile set the opposite, so the world's
//! ledger ([`ledger_holds`]) does not move.

use crate::cell::{Cell, Part};
use crate::graph::Graph;
use crate::lanes::Lanes;
use crate::substance::{Compiled, Phase};
use crate::tiles::TileSet;
use crate::units::OPEN;
use crate::wide::mul_div;
use crate::{Storage, levels};
use std::sync::Arc;

/// Splits `total` by `weights` (Hamilton's rule, largest remainder): each
/// part gets `floor(total w_i / W)`, `W` the sum of the weights, and the
/// units left, fewer than the parts with a nonzero fraction, go one each to
/// the largest fractions, ties to the lower index. With every weight zero
/// the weights count as equal. The parts sum to `total` exactly, each is
/// within one unit of its exact share, and a part whose exact share is an
/// integer gets exactly it. Products are 256-bit, so the result is exact
/// for any `u128` total and weights whose sum fits `u128`.
///
/// The one rule by which a conserved integer is shared: refinement between
/// levels (`levels::refine`), a node's contents over its columns and a
/// node split in two ([`split_contents`]).
pub fn apportion(total: u128, weights: &[u128]) -> Vec<u128> {
    let n = weights.len();
    if n == 0 {
        assert_eq!(total, 0, "a total apportioned over no parts");
        return vec![];
    }
    let sum = weights
        .iter()
        .try_fold(0u128, |s, &w| s.checked_add(w))
        .expect("the weights' sum fits u128");
    let weight = |i: usize| if sum == 0 { 1 } else { weights[i] };
    let den = if sum == 0 { n as u128 } else { sum };
    let mut out = Vec::with_capacity(n);
    let mut frac = Vec::with_capacity(n);
    for i in 0..n {
        let (q, r) = mul_div(total, weight(i), den);
        out.push(q);
        frac.push(r);
    }
    // The fractions are `r / den`: fewer than `n` units are left, and only
    // parts with a nonzero fraction receive one.
    let left = total - out.iter().sum::<u128>();
    if left > 0 {
        let mut order: Vec<usize> = (0..n).collect();
        order.sort_by(|&i, &j| frac[j].cmp(&frac[i]).then(i.cmp(&j)));
        for &i in order.iter().take(left as usize) {
            out[i] += 1;
        }
    }
    out
}

/// A node's contents shared over parts (columns, or the two sides of a
/// split) by volume weights: what each part's share of the node's liquid
/// volume is in proportion to (its volume at the node's level, for
/// columns).
///
/// - The liquid volume is apportioned by `weights` first. Then the liquids
///   in turn, each apportioned by what is left of every part's volume, the
///   last taking the rest: so each part's liquids sum to its volume exactly
///   and each liquid's parts to the node's, with every share within the
///   number of liquids of its exact one (one liquid: exactly the volume's).
/// - Carried substances (gases, aerosols) follow the parts' volumes; with no
///   liquid they follow `weights` (equal shares when those are all zero).
///   Each substance's mass under one unit (`frac`) follows the same weights
///   as its units.
/// - The energy is apportioned by the parts' heat capacities, so every part
///   is at the node's temperature to within one energy quantum. A node of
///   one liquid at one energy a unit gives each part exactly its units
///   times that energy: the class stays one liquid at one energy.
///
/// Every substance's mass and the energy sum to the node's exactly.
pub fn split_contents(cell: &Cell, table: &Compiled, weights: &[u128]) -> Vec<Cell> {
    let n = weights.len();
    let lanes = Lanes::from_cell(cell, table, vec![]);
    let liquid = |id| table.get(id).phase == Phase::Liquid;
    let total: u128 = lanes.liquid_units(table) as u128;
    let vol = apportion(total, weights);
    // Units and mass under a unit, per lane and part.
    let mut units: Vec<Vec<u128>> = Vec::with_capacity(lanes.lanes.len());
    let mut fracs: Vec<Vec<u128>> = Vec::with_capacity(lanes.lanes.len());
    let mut left = vol.clone();
    let mut liquids_left = lanes.lanes.iter().filter(|l| liquid(l.id)).count();
    for l in &lanes.lanes {
        if liquid(l.id) {
            liquids_left -= 1;
            let u = if liquids_left == 0 {
                std::mem::take(&mut left)
            } else {
                apportion(l.units, &left)
            };
            for (r, x) in left.iter_mut().zip(&u) {
                *r -= x;
            }
            fracs.push(apportion(u128::from(l.frac), &vol));
            units.push(u);
        } else {
            let w: &[u128] = if total > 0 { &vol } else { weights };
            units.push(apportion(l.units, w));
            fracs.push(apportion(u128::from(l.frac), w));
        }
    }
    debug_assert!(left.iter().all(|&x| x == 0));
    let mut out: Vec<Cell> = (0..n)
        .map(|c| Cell {
            parts: lanes
                .lanes
                .iter()
                .enumerate()
                .map(|(p, l)| Part {
                    id: l.id,
                    mass: units[p][c] * u128::from(table.get(l.id).mass_per_unit) + fracs[p][c],
                })
                .filter(|p| p.mass != 0)
                .collect(),
            energy: 0,
        })
        .collect();
    let hc: Vec<u128> = out
        .iter()
        .map(|c| {
            c.parts
                .iter()
                .map(|p| p.mass * u128::from(table.get(p.id).heat_capacity))
                .sum()
        })
        .collect();
    for (c, e) in out.iter_mut().zip(apportion(cell.energy, &hc)) {
        c.energy = e;
    }
    out
}

/// The sum of contents: masses by substance add, energies add.
pub fn add_contents(a: &Cell, b: &Cell) -> Cell {
    let mut parts = a.parts.clone();
    for p in &b.parts {
        match parts.binary_search_by_key(&p.id, |x| x.id) {
            Ok(i) => parts[i].mass += p.mass,
            Err(i) => parts.insert(i, *p),
        }
    }
    parts.retain(|p| p.mass != 0);
    Cell {
        parts,
        energy: a.energy + b.energy,
    }
}

/// The relation of a node's columns and each column's volume weight at the
/// node's amount `v`: proportional to its exact volume below the node's
/// exact level (not the level rounded to Q16), so a column's share puts its
/// surface at that level to within one unit. Refuses a cover whose relation
/// is not the node's (a partial cover, step 3c's boundary link) and a
/// column that is not an open segment.
fn region_weights(storage: &Storage, tiles: &TileSet, columns: &[(usize, usize, usize)], v: i128) -> Vec<u128> {
    let area = i64::try_from(levels::unit(tiles.consts.level)).expect("a column area fits i64");
    let mut floors = Vec::with_capacity(columns.len());
    let mut seen = std::collections::HashSet::with_capacity(columns.len());
    for &(i, j, k) in columns {
        assert!(seen.insert((i, j, k)), "column ({i}, {j}, {k}) is listed twice");
        assert_eq!(
            tiles.cap(i, j, k),
            i64::from(OPEN),
            "column ({i}, {j}, {k}) of a node's region must be an open segment"
        );
        assert!(
            !tiles.is_reservoir(i, j, k),
            "column ({i}, {j}, {k}) is a reservoir: its amount is prescribed and restored every step,              so a hand-over into it or out of it is refused (not verified)"
        );
        floors.push(tiles.floor(i, j, k));
    }
    let cover = Storage::from_cells(floors.iter().map(|&f| (f, area)));
    assert!(
        cover == *storage,
        "a partial cover is refused: the columns' relation must be the node's (step 3b hands a node over whole)"
    );
    if v == 0 {
        return vec![0; columns.len()];
    }
    // The piece holding `v`: the exact level is `z_k + (v - v_k) / a_k`, and
    // a column of area `4^L` holds `4^L (level - floor)` below it, which is
    // `4^L / a_k` times `(z_k - floor) a_k + v - v_k`. The weights sum to
    // `n_k v`, `n_k` the columns under the piece.
    let segs = storage.segs();
    let s = segs[segs.partition_point(|s| s.v <= v).max(1) - 1];
    floors
        .iter()
        .map(|&f| {
            if f > s.z {
                0
            } else {
                (i128::from(s.z - f) * i128::from(s.area) + v - s.v) as u128
            }
        })
        .collect()
}

/// Materialises node `n` into the columns of its region (segments of
/// `tiles`), which must cover it whole and hold nothing. Every column gets
/// the node's composition and temperature ([`split_contents`] by its volume
/// at the node's exact level); the tiles are written through the set's edit
/// API (their windows wake) in the class the contents need. The node keeps
/// nothing and is marked materialised. The graph books what left it and the
/// tile set what arrived, the same integers.
///
/// Refuses a partial cover, a column that holds anything, a node that is
/// kinematic, fed by a source or has a link that is not at rest, and a
/// table that is not the tile set's.
pub fn materialise(g: &mut Graph, n: u32, tiles: &mut TileSet, columns: &[(usize, usize, usize)]) {
    assert!(Arc::ptr_eq(g.table(), &tiles.table), "a world has one substance table");
    let nu = n as usize;
    let weights = region_weights(&g.storage[nu], tiles, columns, g.amount(nu));
    for &(i, j, k) in columns {
        assert!(
            tiles.cell(i, j, k) == Cell::default(),
            "column ({i}, {j}, {k}) already holds fluid"
        );
    }
    let cell = g.hand_out(n);
    let parts = split_contents(&cell, &tiles.table, &weights);
    let writes: Vec<((usize, usize, usize), Cell)> = columns.iter().copied().zip(parts).collect();
    let (vol, booked) = tiles.set_cells(&writes);
    let (v, b) = g.cell_totals(&cell);
    assert_eq!((vol, booked), (v, b), "a hand-over moves every quantity");
}

/// Folds the columns of node `n`'s region back into it: what they hold adds
/// to the node (masses by substance, the energy, base remainders and the
/// energy under one unit included), whatever class their tiles became, and
/// the columns are emptied, so their tiles hold nothing and sleep after one
/// step. The columns must be at rest: every link touching them with no
/// velocity, flux or remainder, so no kinetic energy is lost and the fold is
/// exact. Refuses a node that is not materialised, a partial cover and
/// columns that are not at rest.
pub fn fold_back(g: &mut Graph, n: u32, tiles: &mut TileSet, columns: &[(usize, usize, usize)]) {
    assert!(Arc::ptr_eq(g.table(), &tiles.table), "a world has one substance table");
    let nu = n as usize;
    assert!(g.is_materialised(nu), "node {n} is not materialised");
    region_weights(&g.storage[nu], tiles, columns, 0);
    assert!(
        tiles.links_at_rest(columns),
        "fold back needs the columns at rest: a link touching them moves or owes a remainder"
    );
    let mut cell = Cell::default();
    let mut writes = Vec::with_capacity(columns.len());
    for &(i, j, k) in columns {
        cell = add_contents(&cell, &tiles.cell(i, j, k));
        writes.push(((i, j, k), Cell::default()));
    }
    let (vol, booked) = tiles.set_cells(&writes);
    let (v, b) = g.cell_totals(&cell);
    assert_eq!(
        (-vol, -booked.mass, -booked.energy),
        (v, b.mass, b.energy),
        "a hand-over moves every quantity"
    );
    g.hand_in(n, cell);
}

/// The world's ledger: the graph's and the tile set's together. A hand-over
/// books the same integers on both sides with opposite signs, so the sum
/// holds across it as each side's does across a step.
pub fn ledger_holds(g: &Graph, tiles: &TileSet) -> bool {
    let (a, b) = (&g.ledger, &tiles.ledger);
    g.total() + tiles.total() == a.initial + a.boundary + a.converted + b.initial + b.boundary + b.converted
        && g.mass() + tiles.mass() == a.mass_initial + a.mass_boundary + b.mass_initial + b.mass_boundary
        && g.energy() + tiles.energy() == a.energy_initial + a.energy_boundary + b.energy_initial + b.energy_boundary
}
