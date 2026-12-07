//! One tile's step: the dispatch between the dense step and the component
//! step, and what a tile's step books.

use super::*;

/// Adds one owned link's new state to a tile's summary.
#[inline(always)]
pub(super) fn summarise(s: &mut TileSummary, c: i64, f: i32) {
    s.moved |= f != 0;
    s.max_speed = s.max_speed.max(c.unsigned_abs());
}

/// What one tile's step booked.
#[derive(Clone, Debug, Default)]
pub(super) struct TileResult {
    pub(super) limited: u64,
    pub(super) boundary: i128,
    pub(super) booked: Booked,
    /// The tile's new base remainders (dense, then general) when its class
    /// moved them between the kernel's arrays and its lanes (`has_rem`).
    /// The buffer is reused from step to step.
    pub(super) rem: Vec<u64>,
    pub(super) has_rem: bool,
}

impl TileResult {
    /// Ready for the next tile, keeping the buffer.
    pub(super) fn clear(&mut self) {
        self.limited = 0;
        self.boundary = 0;
        self.booked = Booked::default();
        self.has_rem = false;
    }
}

/// One tile's step: a pure function of the old state of the tile and its
/// halo, written into `out` (the tile's spare buffer). A window that
/// holds one liquid at one energy wherever it holds anything (and whose
/// reservoirs restore that) runs the kernel's arrays only; any other runs
/// the same phases on components (`step_comp`).
#[allow(clippy::too_many_arguments)]
pub(super) fn step_tile(
    tiles: &[Tile],
    ti: usize,
    t: usize,
    k: &LevelConsts,
    table: &Compiled,
    fill: Fill,
    win: &mut Window,
    out: &mut TileState,
    summary: &mut TileSummary,
    res: &mut TileResult,
) {
    let tile = &tiles[ti];
    let mut class = Some(Class::Empty);
    for &nb in &tile.nb {
        if nb == NONE {
            continue;
        }
        class = match (class, tiles[nb as usize].state.class) {
            (c, Class::Empty) => c,
            (Some(Class::Empty), c @ Class::Uniform { .. }) => Some(c),
            (Some(a), b) if a == b => Some(a),
            _ => None,
        };
    }
    let restores = |c: Class| {
        c == Class::Uniform {
            s: fill.s,
            eps: fill.eps,
        }
    };
    match class {
        Some(c) if tile.fixed.is_empty() || restores(c) => {
            step_dense(tiles, ti, t, k, table, c, win, out, summary, res)
        }
        _ => step_comp(tiles, ti, t, k, table, fill, win, out, summary, res),
    }
}
