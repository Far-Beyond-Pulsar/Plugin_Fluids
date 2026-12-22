//! How a flux of mixed fluid splits into its parts.
//!
//! Columns hold one depth and, where fluids mixed, how much of it each other
//! fluid is. The kernels move the depth; this moves the parts with it, in
//! proportion, with integers that add up. Tiles of one fluid never come here.

use crate::fluid::FluidId;
use crate::kernel::{N, STRIDE, at};
use crate::tile::Sheet;

/// The part of `want` that one fluid gives, when `held` of `left` is that
/// fluid: `want held / left`, rounded down.
///
/// Splitting a flux fluid by fluid, with `want` and `left` reduced by what the
/// fluids before gave and held, never asks a fluid for more than it has:
/// with `want <= left`, the rest `want - floor(want held / left)` is
/// `ceil(want (left - held) / left)`, and that is at most `left - held`.
pub(crate) fn split(want: i64, held: i64, left: i64) -> i64 {
    if want <= 0 || held <= 0 || left <= 0 {
        return 0;
    }
    (i128::from(want) * i128::from(held) / i128::from(left)) as i64
}

/// Where a flux goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Way {
    /// Another column of the same sheet.
    Column(usize),
    /// Out of the sheet, through the side and row of an edge column.
    Edge(crate::tile::Edge, usize),
    /// Through a link, by its number among those the sheet gives to.
    Link(usize),
}

/// Takes from the sheet's mixed fluids what its fluxes carry away, and hands
/// each part to `carry` with where it goes. The sheet's own fluid is what is
/// left of a flux, and is handed on like the others.
///
/// Call it before the depths move: it reads them as they were.
pub(crate) fn depart(sheet: &mut Sheet, links: &[(usize, i32)], mut carry: impl FnMut(Way, FluidId, i32)) {
    use crate::tile::Edge;
    let flow = sheet.flow.take().expect("an awake sheet has a flow");
    for j in 1..=N {
        for i in 1..=N {
            let cell = at(i, j);
            if sheet.depth[cell] == 0 {
                continue;
            }
            let mut left = i64::from(sheet.depth[cell]);
            let mut give = |way: Way, flux: i32| {
                if flux <= 0 {
                    return;
                }
                let (mut want, mut of) = (i64::from(flux), left);
                for carried in &mut sheet.carried {
                    let held = i64::from(carried.depth[cell]);
                    let part = split(want, held, of);
                    carried.depth[cell] -= part as i32;
                    if part > 0 {
                        carry(way, carried.fluid, part as i32);
                    }
                    want -= part;
                    of -= held;
                }
                if want > 0 {
                    carry(way, sheet.fluid, want as i32);
                }
                left -= i64::from(flux);
            };
            let way = |edge: Edge, at_edge: bool, row: usize, beside: usize| {
                if at_edge {
                    Way::Edge(edge, row)
                } else {
                    Way::Column(beside)
                }
            };
            give(way(Edge::Left, i == 1, j, cell - 1), -flow.qx[cell]);
            give(way(Edge::Right, i == N, j, cell + 1), flow.qx[cell + 1]);
            give(way(Edge::Near, j == 1, i, cell.wrapping_sub(STRIDE)), -flow.qy[cell]);
            give(way(Edge::Far, j == N, i, cell + STRIDE), flow.qy[cell + STRIDE]);
            for (number, (from, flux)) in links.iter().enumerate() {
                if *from == cell {
                    give(Way::Link(number), *flux);
                }
            }
        }
    }
    sheet.flow = Some(flow);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_split_never_overdraws_any_part() {
        for left in 1..40 {
            for held in 0..=left {
                for want in 0..=left {
                    let part = split(want, held, left);
                    assert!(part <= held && want - part <= left - held, "{want} of {held}/{left}");
                }
            }
        }
    }
}
