//! Hand-overs between a graph node and the columns that cover part of it
//! (GRAPH.md section 10). Pure functions on amounts: every unit that leaves
//! one side enters the other.

use crate::storage::{LEVEL_SHIFT, Storage};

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
    let mut fracs = Vec::with_capacity(columns.len());
    let amounts: Vec<i64> = columns
        .iter()
        .map(|c| {
            let x = (eta - (i128::from(c.floor) << LEVEL_SHIFT)).max(0) * i128::from(c.area);
            fracs.push(x & ((1 << LEVEL_SHIFT) - 1));
            i64::try_from(x >> LEVEL_SHIFT).expect("a column amount fits i64 (UNITS.md)")
        })
        .collect();
    let taken: i128 = amounts.iter().map(|&a| i128::from(a)).sum();
    assert!(taken <= node_amount);
    let mut out = Materialised {
        amounts,
        node_amount: node_amount - taken,
        node_storage: rest,
    };
    if out.node_storage.is_empty() && out.node_amount > 0 {
        let extra = largest_remainder(out.node_amount, &fracs);
        for (a, e) in out.amounts.iter_mut().zip(extra) {
            *a += e as i64;
        }
        out.node_amount = 0;
    }
    out
}

/// Returns the columns to the node: amounts add, relations add. A round
/// trip through `materialise` restores the node exactly.
pub fn fold_back(node_amount: i128, storage: &Storage, columns: &[Cover], amounts: &[i64]) -> (i128, Storage) {
    assert_eq!(columns.len(), amounts.len());
    let sum: i128 = amounts.iter().map(|&a| i128::from(a)).sum();
    (node_amount + sum, storage.add(&covered(columns)))
}

/// Splits `total` units by weights: each gets `floor(total w / W)`, the
/// remainder one unit each by largest dropped fraction, ties to the lower
/// index. The parts sum to `total` exactly.
pub fn split_by_weight(total: i64, weights: &[u64]) -> Vec<i64> {
    let sum: u128 = weights.iter().map(|&w| u128::from(w)).sum();
    if weights.is_empty() {
        assert_eq!(total, 0);
        return vec![];
    }
    let neg = total < 0;
    let t = u128::from(total.unsigned_abs());
    let (base, fr): (Vec<u128>, Vec<i128>) = if sum == 0 {
        // No weight: equal shares.
        let n = weights.len() as u128;
        (vec![t / n; weights.len()], vec![0; weights.len()])
    } else {
        weights
            .iter()
            .map(|&w| {
                let x = t * u128::from(w);
                (x / sum, (x % sum) as i128)
            })
            .unzip()
    };
    let left = t - base.iter().sum::<u128>();
    let extra = largest_remainder(left as i128, &fr);
    base.iter()
        .zip(extra)
        .map(|(&b, e)| {
            let v = (b + e as u128) as i64;
            if neg { -v } else { v }
        })
        .collect()
}

/// `left` units, one each to the largest fractions first (ties to the lower
/// index), cycling if `left` exceeds the count.
fn largest_remainder(left: i128, fracs: &[i128]) -> Vec<i128> {
    let n = fracs.len();
    let mut out = vec![0i128; n];
    if n == 0 || left <= 0 {
        return out;
    }
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|&i, &j| fracs[j].cmp(&fracs[i]).then(i.cmp(&j)));
    let each = left / n as i128;
    let rem = (left % n as i128) as usize;
    for (rank, &i) in order.iter().enumerate() {
        out[i] = each + i128::from(rank < rem);
    }
    out
}

/// A reach's flux this step delivered into the columns at a tile edge,
/// shared by each edge face's conveyance weight (`flow depth x face
/// width`, the tile's to give).
pub fn reach_into_edge(flux: i64, weights: &[u64]) -> Vec<i64> {
    split_by_weight(flux, weights)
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
