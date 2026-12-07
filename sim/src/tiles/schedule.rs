//! Scheduling: which tiles a step visits (exact skipping, KERNEL.md
//! section 10), the step over a list of tiles on one or
//! more threads, the swap of each tile's state and spare buffer, and the
//! process pass after.
//!
//! A tile's step is a pure function of its window (the tile and its eight
//! neighbours before the step). So when no tile of a window changed in the
//! last step and nothing was written to any of them since, stepping the
//! window's tile gives the state it already has, and it is not stepped. The
//! set keeps the tiles the next step visits in a queue: the windows of the
//! tiles the last step changed, and of the tiles an edit touched since.

use super::*;

/// Which tiles the next step visits. The per-tile array is indexed only
/// for tiles a step visits or an edit touches.
#[derive(Clone, Debug, Default)]
pub(super) struct Activity {
    /// Every tile is stepped (skipping off), as before step 3.
    every: bool,
    /// The step's inputs beyond the tiles when the queue was seeded: a
    /// change to either wakes every tile.
    inputs: Option<(LevelConsts, Arc<Compiled>)>,
    /// The tiles the next step visits, each once (`queued`).
    queue: Vec<u32>,
    queued: Vec<bool>,
    /// The tiles the last step visited, ascending; tile steps since the
    /// set was made.
    stepped: Vec<u32>,
    total: u64,
    /// Scratch: each listed tile's base remainders before the step (only
    /// with processes past level 0).
    rems: Vec<u64>,
    rem_at: Vec<usize>,
}

impl Activity {
    /// Queues tile `ti`'s window.
    fn wake_window(&mut self, tiles: &[Tile], ti: usize) {
        for &nb in &tiles[ti].nb {
            if nb != NONE && !self.queued[nb as usize] {
                self.queued[nb as usize] = true;
                self.queue.push(nb);
            }
        }
    }
}

/// Whether a tile holds anything a step could change: a state that is not
/// all zeros in the set's fill class, or a reservoir. A tile that holds
/// nothing in a window that holds nothing is a fixed point of the step.
fn holds_anything(tile: &Tile, fill: Fill) -> bool {
    let st = &tile.state;
    let nz32 = |a: &[i32]| a.iter().any(|&x| x != 0);
    let nz64 = |a: &[i64]| a.iter().any(|&x| x != 0);
    st.class
        != Class::Uniform {
            s: fill.s,
            eps: fill.eps,
        }
        || !tile.fixed.is_empty()
        || st.comp != Comp::default()
        || [&st.v, &st.rx, &st.fx, &st.ry, &st.fy, &st.gv, &st.gr, &st.gf]
            .iter()
            .any(|a| nz32(a))
        || [&st.cx, &st.cy, &st.gc].iter().any(|a| nz64(a))
        || tile.rem.iter().chain(&tile.grem).any(|&x| x != 0)
}

impl TileSet {
    /// One step of every tile that can change (every tile with skipping
    /// off).
    pub fn step(&mut self) {
        self.step_with(Schedule::Sequential);
    }

    /// One step in a given schedule. The result does not depend on it.
    /// With skipping on, `Sequential` and `Threads` visit the queued tiles
    /// in ascending order and `Order` visits them in its order (a test
    /// schedule: filtering it costs one pass over every tile).
    pub fn step_with(&mut self, schedule: Schedule) {
        if self.activity.every {
            let all = std::mem::take(&mut self.all);
            match schedule {
                Schedule::Sequential => self.step_tiles(&all, 1),
                Schedule::Order(o) => {
                    assert_eq!(o.len(), self.tiles.len());
                    self.step_tiles(o, 1)
                }
                Schedule::Threads(n) => self.step_tiles(&all, n.max(1)),
            }
            self.all = all;
            return;
        }
        let a = &mut self.activity;
        let same = a
            .inputs
            .as_ref()
            .is_some_and(|(k, tb)| *k == self.consts && Arc::ptr_eq(tb, &self.table));
        if !same {
            self.wake_all();
        }
        let a = &mut self.activity;
        let mut list = std::mem::take(&mut a.stepped);
        list.clear();
        let threads = match schedule {
            Schedule::Order(o) => {
                assert_eq!(o.len(), self.tiles.len());
                list.extend(o.iter().filter(|&&ti| a.queued[ti as usize]));
                1
            }
            Schedule::Sequential | Schedule::Threads(_) => {
                list.extend_from_slice(&a.queue);
                list.sort_unstable();
                if let Schedule::Threads(n) = schedule {
                    n.max(1)
                } else {
                    1
                }
            }
        };
        self.step_tiles(&list, threads);
        list.sort_unstable();
        self.activity.stepped = list;
    }

    /// Turns skipping on (the default) or off. Off, every step visits every
    /// tile, as before step 3. Turning it on queues every tile that holds
    /// anything, with its window.
    pub fn set_skipping(&mut self, on: bool) {
        self.activity.every = !on;
        if on {
            self.wake_all();
        }
    }

    /// Sets the settle drag (KERNEL.md section 7): the level's constants
    /// with `s` converted to this level. Like any change of the level's
    /// constants it queues every tile that holds anything at the next step.
    /// `Settle::default()` turns it off, with the same bits as never set.
    pub fn set_settle(&mut self, s: crate::units::Settle) {
        self.consts = self.consts.with_settle(s);
    }

    /// The tiles the last step visited, ascending (with skipping on).
    pub fn stepped(&self) -> &[u32] {
        &self.activity.stepped
    }

    /// Tiles the next step visits (with skipping on).
    pub fn awake(&self) -> usize {
        self.activity.queue.len()
    }

    /// Tile steps since the set was made.
    pub fn tile_steps(&self) -> u64 {
        self.activity.total
    }

    /// Queues every tile that holds anything with its window, and records
    /// the step's inputs. Costs one pass over every tile: at construction,
    /// when skipping is turned on and when the level's constants or the
    /// table change.
    pub(super) fn wake_all(&mut self) {
        let n = self.tiles.len();
        let a = &mut self.activity;
        a.queue.clear();
        a.queued.clear();
        a.queued.resize(n, false);
        a.inputs = Some((self.consts, self.table.clone()));
        for ti in 0..n {
            if holds_anything(&self.tiles[ti], self.fill) {
                a.wake_window(&self.tiles, ti);
            }
        }
    }

    /// Tile `ti` for an edit: its window is queued for the next step.
    /// Every write between steps goes through here.
    pub(super) fn edit_tile(&mut self, ti: usize) -> &mut Tile {
        let a = &mut self.activity;
        if !a.every {
            a.wake_window(&self.tiles, ti);
        }
        &mut self.tiles[ti]
    }

    /// One step of the listed tiles on `threads` threads. A tile not listed
    /// keeps its state, and its neighbours read that state. The list must
    /// hold every tile whose state can change ([`Self::step_with`] lists the
    /// queue); the ledger holds only then. With skipping on, the listed
    /// tiles leave the queue and the windows of those that changed join it.
    ///
    /// On one thread a step allocates nothing once the per-tile work and
    /// each tile's arrays have reached their sizes (a lane list grows only
    /// when a new substance enters a tile); more threads spawn scoped
    /// threads each step.
    pub fn step_tiles(&mut self, tiles: &[u32], threads: usize) {
        let n = tiles.len();
        let threads = threads.clamp(1, n.max(1));
        let track = !self.activity.every;
        // With processes the pass after the transport can change a tile,
        // so the comparison waits for it.
        let late = track && !self.table.processes.is_empty();
        let mut work = std::mem::take(&mut self.work);
        if work.len() < n {
            work.resize_with(n, Work::default);
        }
        let a = &mut self.activity;
        a.rems.clear();
        a.rem_at.clear();
        for (w, &i) in work.iter_mut().zip(tiles) {
            let tile = &mut self.tiles[i as usize];
            w.ti = i;
            w.st = std::mem::take(&mut tile.spare);
            w.sum = TileSummary::default();
            w.res.clear();
            w.changed = false;
            if late && self.consts.level > 0 {
                a.rem_at.push(a.rems.len());
                a.rems.extend_from_slice(&tile.rem);
                a.rems.extend_from_slice(&tile.grem);
            }
        }
        while self.scratch.len() < threads {
            self.scratch.push(Window::new(self.tile));
        }
        let (all, k, t, table, fill) = (&self.tiles, &self.consts, self.tile, &*self.table, self.fill);
        let run = |w: &mut Work, win: &mut Window| {
            let ti = w.ti as usize;
            step_tile(all, ti, t, k, table, fill, win, &mut w.st, &mut w.sum, &mut w.res);
            if track && !late {
                w.changed = changed(&w.sum, &w.res) || w.st != all[ti].state;
            }
        };
        if threads == 1 {
            let win = &mut self.scratch[0];
            for w in &mut work[..n] {
                run(w, win);
            }
        } else {
            let chunk = n.div_ceil(threads);
            std::thread::scope(|s| {
                for (o, win) in work[..n].chunks_mut(chunk).zip(self.scratch.iter_mut()) {
                    s.spawn(move || {
                        for w in o {
                            run(w, win);
                        }
                    });
                }
            });
        }
        let t2 = self.tile * self.tile;
        for w in &mut work[..n] {
            let tile = &mut self.tiles[w.ti as usize];
            tile.spare = std::mem::replace(&mut tile.state, std::mem::take(&mut w.st));
            tile.summary = w.sum;
            let r = &w.res;
            if r.has_rem {
                if track && !late {
                    w.changed |= tile.rem[..] != r.rem[..t2] || tile.grem[..] != r.rem[t2..];
                }
                tile.rem.copy_from_slice(&r.rem[..t2]);
                tile.grem.copy_from_slice(&r.rem[t2..]);
            }
            self.limited_segments += r.limited;
            self.ledger.boundary += r.boundary;
            self.ledger.mass_boundary += r.booked.mass;
            self.ledger.energy_boundary += r.booked.energy;
        }
        self.react(tiles);
        if track {
            if late {
                let a = &self.activity;
                for (x, w) in work[..n].iter_mut().enumerate() {
                    let tile = &self.tiles[w.ti as usize];
                    let rem_moved = a.rem_at.get(x).is_some_and(|&o| {
                        let (d, g) = (tile.rem.len(), tile.grem.len());
                        a.rems[o..o + d] != tile.rem[..] || a.rems[o + d..o + d + g] != tile.grem[..]
                    });
                    w.changed = changed(&w.sum, &w.res) || rem_moved || tile.state != tile.spare;
                }
            }
            self.track(&work[..n]);
        }
        self.activity.total += n as u64;
        self.work = work;
        self.steps += 1;
    }

    /// After a step with skipping on: the listed tiles leave the queue and
    /// the windows of the tiles that changed join it.
    fn track(&mut self, work: &[Work]) {
        let a = &mut self.activity;
        for w in work {
            a.queued[w.ti as usize] = false;
        }
        let queued = &a.queued;
        a.queue.retain(|&ti| queued[ti as usize]);
        for w in work.iter().filter(|w| w.changed) {
            a.wake_window(&self.tiles, w.ti as usize);
        }
    }
}

/// Whether a tile's step did anything beyond leaving its state as it was:
/// a flux moved (so the tile is not at rest, KERNEL.md section 10), a
/// boundary booked something, or the outflow limiter scaled a segment (the
/// step adds that to `limited_segments`, so a tile whose step counts one
/// must be stepped again to count it again).
fn changed(sum: &TileSummary, res: &TileResult) -> bool {
    sum.moved || res.boundary != 0 || res.booked != Booked::default() || res.limited != 0
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each of the step's outputs beside the tile's state marks it changed.
    #[test]
    fn every_output_beside_the_state_marks_a_change() {
        let none = (TileSummary::default(), TileResult::default());
        assert!(!changed(&none.0, &none.1));
        let moved = TileSummary {
            moved: true,
            ..Default::default()
        };
        assert!(changed(&moved, &none.1));
        let r = TileResult {
            boundary: 1,
            ..Default::default()
        };
        assert!(changed(&none.0, &r));
        let mut r = TileResult::default();
        r.booked.mass = 1;
        assert!(changed(&none.0, &r));
        let r = TileResult {
            limited: 1,
            ..Default::default()
        };
        assert!(
            changed(&none.0, &r),
            "a limited segment is counted on every step it happens"
        );
    }
}
