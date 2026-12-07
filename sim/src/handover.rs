//! Hand-overs between a graph node and the columns that cover part of it
//! (GRAPH.md section 10). Pure functions on amounts: every unit that leaves
//! one side enters the other.

use crate::storage::{LEVEL_SHIFT, Storage};
use crate::wide::mul_div;

/// One column covering part of a node: its floor (delta) and plan area
/// (units per delta; `4^L` at column level `L`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cover {
    pub floor: i32,
    pub area: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Materialised {
    /// Each column's amount.
    pub amounts: Vec<i64>,
    /// What the node keeps.
    pub node_amount: i128,
    /// The node's relation without the covered region.
    pub node_storage: Storage,
}

/// The covered region's relation: the columns' prisms summed.
pub fn covered(columns: &[Cover]) -> Storage {
    Storage::from_cells(columns.iter().map(|c| (c.floor, c.area)))
}

/// Fills the columns from the node so each surface is at the node's level.
///
/// Each column takes `floor(area (eta - floor))` (its exact share at the
/// node's level, rounded down), so its surface is within one unit of the
/// level. The node keeps the rest, and its relation loses the covered
/// region, so its level is unchanged to within those roundings. If the
/// columns cover the whole node, the rounding remainder goes to the columns
/// by largest dropped fraction, ties to the lower index (Hamilton's rule).
/// The covered region must be a part of the node's (its relation must
/// subtract); otherwise this panics.
pub fn materialise(node_amount: i128, storage: &Storage, columns: &[Cover]) -> Materialised {
    let eta = i128::from(storage.level(node_amount));
    let rest = storage
        .sub(&covered(columns))
        .expect("the columns must cover a part of the node's region");
    // Each column's exact share at the level, Q16.
    let exact: Vec<u128> = columns
        .iter()
        .map(|c| ((eta - (i128::from(c.floor) << LEVEL_SHIFT)).max(0) * i128::from(c.area)) as u128)
        .collect();
    let mut amounts: Vec<i64> = exact
        .iter()
        .map(|&x| i64::try_from(x >> LEVEL_SHIFT).expect("a column amount fits i64 (UNITS.md)"))
        .collect();
    let taken: i128 = amounts.iter().map(|&a| i128::from(a)).sum();
    assert!(taken <= node_amount);
    if rest.is_empty() && node_amount > 0 {
        // A whole cover: the node's amount by the exact shares.
        for (a, x) in amounts.iter_mut().zip(apportion(node_amount as u128, &exact)) {
            *a = x as i64;
        }
        return Materialised {
            amounts,
            node_amount: 0,
            node_storage: rest,
        };
    }
    Materialised {
        amounts,
        node_amount: node_amount - taken,
        node_storage: rest,
    }
}

/// Returns the columns to the node: amounts add, relations add. A round
/// trip through `materialise` restores the node exactly.
pub fn fold_back(node_amount: i128, storage: &Storage, columns: &[Cover], amounts: &[i64]) -> (i128, Storage) {
    assert_eq!(columns.len(), amounts.len());
    let sum: i128 = amounts.iter().map(|&a| i128::from(a)).sum();
    (node_amount + sum, storage.add(&covered(columns)))
}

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
/// levels (`levels::refine`), a node's amount over the columns that cover
/// it ([`materialise`]) and a reach's flux over the faces of a tile edge
/// ([`reach_into_edge`]).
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

/// A reach's flux this step delivered into the columns at a tile edge,
/// shared by each edge face's conveyance weight (`flow depth x face
/// width`, the tile's to give).
pub fn reach_into_edge(flux: i64, weights: &[u64]) -> Vec<i64> {
    let w: Vec<u128> = weights.iter().map(|&x| u128::from(x)).collect();
    apportion(u128::from(flux.unsigned_abs()), &w)
        .into_iter()
        .map(|x| if flux < 0 { -(x as i64) } else { x as i64 })
        .collect()
}

/// A tile's outflow across a domain edge this step, into the node beyond:
/// the faces' integer fluxes summed.
pub fn edge_into_node(face_fluxes: &[i64]) -> i128 {
    face_fluxes.iter().map(|&f| i128::from(f)).sum()
}

/// The level (Q16) a set of edge columns presents to a graph link as one
/// node: the level of their summed relation at their summed amount.
pub fn edge_level(columns: &[Cover], amounts: &[i64]) -> i64 {
    let s = covered(columns);
    s.level(amounts.iter().map(|&a| i128::from(a)).sum())
}
