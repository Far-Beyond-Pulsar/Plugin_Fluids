//! How a flux of mixed fluid splits into its parts.
//!
//! Columns hold one depth and, where fluids mixed, how much of it each other
//! fluid is. The kernels move the depth; this moves the parts with it, in
//! proportion, with integers that add up. Tiles of one fluid never come here.

use crate::fluid::FluidId;
use crate::kernel::{self, CELLS, Ints, N};
use crate::tile::{Edge, Sheet};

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
    // A column's units fit; a body's may not, and 128 bits divide slowly.
    match want.checked_mul(held) {
        Some(product) => product / left,
        None => (i128::from(want) * i128::from(held) / i128::from(left)) as i64,
    }
}

/// Where a flux that leaves the sheet's own grid goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Way {
    /// Out of the sheet, through the side and row of an edge column.
    Edge(Edge, usize),
    /// Through a link, by its number among those the sheet gives to.
    Link(usize),
}

/// Moves the parts of the sheet's mixed fluids that its fluxes carry from
/// column to column, and hands each part that leaves the grid to `carry` with
/// where it goes. The sheet's own fluid is what is left of a flux: it is
/// handed on like the others, and inside the sheet nothing has to say it.
///
/// `links` are the columns the sheet gives through links from, with the flux.
/// `gained` is room to work in, all zero before and after.
///
/// Call it before the depths move: it reads them as they were.
pub(crate) fn depart(
    sheet: &mut Sheet,
    links: &[(usize, i32)],
    gained: &mut Vec<Ints>,
    mut carry: impl FnMut(Way, FluidId, i32),
) {
    let flow = sheet.flow.as_ref().expect("an awake sheet has a flow");
    if gained.len() < sheet.carried.len() {
        gained.resize(sheet.carried.len(), [0; CELLS]);
    }
    if !sheet.carried.is_empty() {
        kernel::parts(&sheet.depth, flow, &mut sheet.carried, gained);
    }
    for edge in Edge::ALL {
        let through = if edge.is_x() { &flow.qx } else { &flow.qy };
        for row in 1..=N {
            let mut own = through[edge.face(row)] * edge.outward();
            if own <= 0 {
                continue;
            }
            for (carried, gained) in sheet.carried.iter().zip(&mut *gained) {
                let part = std::mem::take(&mut gained[edge.beyond(row)]);
                if part > 0 {
                    carry(Way::Edge(edge, row), carried.fluid, part);
                }
                own -= part;
            }
            if own > 0 {
                carry(Way::Edge(edge, row), sheet.fluid, own);
            }
        }
    }
    // A column gives through its faces first, then through its links in turn.
    let mut by_column: Vec<usize> = (0..links.len()).collect();
    by_column.sort_by_key(|&number| links[number].0);
    let (mut last, mut left) = (0, 0);
    for number in by_column {
        let (cell, flux) = links[number];
        if cell != last {
            last = cell;
            left = i64::from(sheet.depth[cell] - flow.given(cell));
        }
        let (mut want, mut of) = (i64::from(flux), left);
        left -= want;
        for carried in &mut sheet.carried {
            let held = i64::from(carried.depth[cell]);
            let part = split(want, held, of);
            carried.depth[cell] -= part as i32;
            if part > 0 {
                carry(Way::Link(number), carried.fluid, part as i32);
            }
            want -= part;
            of -= held;
        }
        if want > 0 {
            carry(Way::Link(number), sheet.fluid, want as i32);
        }
    }
    for (carried, gained) in sheet.carried.iter_mut().zip(gained) {
        for (held, gained) in carried.depth.iter_mut().zip(gained) {
            *held += std::mem::take(gained);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kernel::at;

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

    /// Three fluids in every column, and a flux through every face: what
    /// comes, goes and stays adds up to the unit, fluid by fluid, no column
    /// owes any, and each fluid gives its share.
    #[test]
    fn fluxes_split_into_shares_that_add_up() {
        let mut sheet = Sheet::empty(FluidId(0));
        sheet.start();
        for j in 1..=N {
            for i in 1..=N {
                let depth = 40_000 + 1_000 * ((7 * i + 5 * j) % 11) as i32;
                sheet.depth[at(i, j)] = depth;
                sheet.carried_mut(FluidId(1))[at(i, j)] = depth / 4;
                sheet.carried_mut(FluidId(2))[at(i, j)] = depth / 2;
            }
        }
        let flow = sheet.flow.as_mut().unwrap();
        for a in 1..=N {
            for b in 1..=N + 1 {
                let flux = 900 + ((3 * a + b) % 7) as i32;
                flow.qx[at(b, a)] = if (a + b) % 3 == 0 { -flux } else { flux };
                flow.qy[at(a, b)] = if (a * b) % 4 == 0 { -flux } else { flux };
            }
        }
        let held = |sheet: &Sheet| {
            let sum = |carried: &crate::tile::Carried| carried.depth.iter().map(|&h| i64::from(h)).sum::<i64>();
            [sum(&sheet.carried[0]), sum(&sheet.carried[1])]
        };
        let links = [(at(3, 3), 2_000), (at(9, 9), 500), (at(3, 3), 4_000)];
        let before = held(&sheet);
        let (mut left, mut linked, mut gained) = ([0i64; 3], [[0; 3]; 3], Vec::new());
        depart(&mut sheet, &links, &mut gained, |way, fluid, part| {
            let fluid = usize::from(fluid.0);
            left[fluid] += i64::from(part);
            if let Way::Link(number) = way {
                linked[number][fluid] += part;
            }
        });
        let after = held(&sheet);
        assert_eq!([before[0] - after[0], before[1] - after[1]], [left[1], left[2]]);
        assert!(gained.iter().flatten().all(|&units| units == 0));
        assert!(sheet.carried.iter().all(|c| c.depth.iter().all(|&held| held >= 0)));
        for ((_, flux), parts) in links.iter().zip(linked) {
            assert_eq!(parts.iter().sum::<i32>(), *flux);
            // Each split before it moved the shares by a unit at most.
            assert!(
                (parts[1] - flux / 4).abs() <= 2 && (parts[2] - flux / 2).abs() <= 2,
                "{parts:?}"
            );
        }
        let through = left.iter().sum::<i64>();
        assert!(
            (left[1] - through / 4).abs() <= 200 && (left[2] - through / 2).abs() <= 200,
            "{left:?}"
        );
    }
}
