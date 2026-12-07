//! Scheduling: which tiles a step visits (exact skipping and the quiesce
//! policy, KERNEL.md section 10), the step over a list of tiles on one or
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

/// The quiesce policy (KERNEL.md section 10): a tile that has been calm for
/// `steps` consecutive steps of its own, with every stepped tile of its
/// window too, has the velocities and last fluxes of the links it owns set
/// to zero, and sleeps. Calm: on every link the tile owns, the head
/// difference after reconstruction (as phase B sees it) is under `head`
/// delta and `|c|` is under `speed` (Q62 Courant). `head` must exceed the
/// static band a state at rest can hold (section 10 derives it). Off by
/// default; the crate ships no thresholds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Quiesce {
    pub head: i32,
    pub speed: u64,
    pub steps: u32,
}

/// Which tiles the next step visits, and the policy's state. Per-tile
/// arrays are indexed only for tiles a step visits or an edit touches.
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
    policy: Option<Quiesce>,
    /// Consecutive calm steps of each tile (the policy's counter).
    calm: Vec<u32>,
    /// In the window of a tile quiesced since the tile was last stepped:
    /// it may hold a state its window would change, so it is stepped
    /// whenever a tile it shares a link with is.
    held: Vec<bool>,
    n_held: usize,
    /// Scratch: stepped by the current step and not yet calm for `steps`
    /// steps (false everywhere between steps).
    unready: Vec<bool>,
    /// The tiles the last step visited, ascending, and how many it
    /// quiesced; tile steps since the set was made.
    stepped: Vec<u32>,
    quiesced: usize,
    total: u64,
    /// Scratch: each listed tile's base remainders before the step (only
    /// with processes past level 0), and its calm flag.
    rems: Vec<u64>,
    rem_at: Vec<usize>,
    flags: Vec<bool>,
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

    /// Queues every held tile that shares a link with a queued tile, from
    /// `from` on in the queue, transitively.
    fn close(&mut self, tiles: &[Tile], from: usize) {
        if self.n_held == 0 {
            return;
        }
        let mut i = from;
        while i < self.queue.len() {
            let nb = tiles[self.queue[i] as usize].nb;
            for &n in &[nb[1], nb[3], nb[5], nb[7]] {
                if n != NONE && self.held[n as usize] && !self.queued[n as usize] {
                    self.queued[n as usize] = true;
                    self.queue.push(n);
                }
            }
            i += 1;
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

/// Floor and head of segment `k` of tile-local column `q` of `tile`.
fn floor_head(tile: &Tile, q: usize, k: usize) -> (i32, i32) {
    if tile.floor[q] != WALL {
        (tile.floor[q], kernel::open_head(tile.floor[q], tile.state.v[q]))
    } else {
        let g = tile.gcol[q] as usize + k;
        let s = tile.gseg[g];
        (s.floor, kernel::head(s.floor, s.ceil, s.cap, s.k, tile.state.gv[g]))
    }
}

/// The head difference phase B reconstructs on a link (KERNEL.md section
/// 2), in magnitude.
fn link_dp((fa, pa): (i32, i32), (fb, pb): (i32, i32)) -> i64 {
    let zf = fa.max(fb);
    (i64::from(pb.max(zf)) - i64::from(pa.max(zf))).abs()
}

/// Whether every link tile `ti` owns is under the policy's thresholds,
/// read from the state after the step.
fn calm(tiles: &[Tile], ti: usize, t: usize, p: Quiesce) -> bool {
    let tile = &tiles[ti];
    let st = &tile.state;
    let ok = |c: i64, dp: i64| c.unsigned_abs() < p.speed && dp < i64::from(p.head);
    let (px, py) = (tile.nb[5], tile.nb[7]);
    for y in 0..t {
        for x in 0..t {
            let q = y * t + x;
            if tile.floor[q] == WALL {
                continue;
            }
            let a = floor_head(tile, q, 0);
            let east = if x + 1 < t {
                Some((tile, q + 1))
            } else {
                (px != NONE).then(|| (&tiles[px as usize], y * t))
            };
            let north = if y + 1 < t {
                Some((tile, q + t))
            } else {
                (py != NONE).then(|| (&tiles[py as usize], x))
            };
            for (b, c) in [(east, st.cx[q]), (north, st.cy[q])] {
                if let Some((bt, bq)) = b
                    && bt.floor[bq] != WALL
                    && !ok(c, link_dp(a, floor_head(bt, bq, 0)))
                {
                    return false;
                }
            }
        }
    }
    for (gi, l) in tile.glink.iter().enumerate() {
        let q = l.col as usize;
        let (x, y) = (q % t, q / t);
        let (bt, bq) = match (l.axis, x + 1 < t, y + 1 < t) {
            (0, true, _) => (tile, q + 1),
            (0, false, _) => (&tiles[px as usize], y * t),
            (_, _, true) => (tile, q + t),
            (_, _, false) => (&tiles[py as usize], x),
        };
        let a = floor_head(tile, q, usize::from(l.ka));
        let b = floor_head(bt, bq, usize::from(l.kb));
        if !ok(st.gc[gi], link_dp(a, b)) {
            return false;
        }
    }
    true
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

    /// Sets the quiesce policy (`None`: off, the default). Counters are kept.
    pub fn set_quiesce(&mut self, policy: Option<Quiesce>) {
        self.activity.policy = policy;
    }

    /// The tiles the last step visited, ascending (with skipping on).
    pub fn stepped(&self) -> &[u32] {
        &self.activity.stepped
    }

    /// Tiles the next step visits (with skipping on).
    pub fn awake(&self) -> usize {
        self.activity.queue.len()
    }

    /// Tiles the last step quiesced.
    pub fn quiesced(&self) -> usize {
        self.activity.quiesced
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
        a.calm.resize(n, 0);
        a.held.resize(n, false);
        a.unready.resize(n, false);
        a.inputs = Some((self.consts, self.table.clone()));
        for ti in 0..n {
            if holds_anything(&self.tiles[ti], self.fill) {
                a.wake_window(&self.tiles, ti);
            }
        }
        a.close(&self.tiles, 0);
    }

    /// Tile `ti` for an edit: its window is queued for the next step and
    /// its policy counter restarts. Every write between steps goes through
    /// here.
    pub(super) fn edit_tile(&mut self, ti: usize) -> &mut Tile {
        let a = &mut self.activity;
        if !a.every {
            let from = a.queue.len();
            a.wake_window(&self.tiles, ti);
            a.close(&self.tiles, from);
            a.calm[ti] = 0;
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
            self.track(&mut work[..n]);
        }
        self.activity.total += n as u64;
        self.work = work;
        self.steps += 1;
    }

    /// After a step with skipping on: the listed tiles leave the queue, the
    /// policy acts, and the windows of the tiles that changed join it.
    fn track(&mut self, work: &mut [Work]) {
        let t = self.tile;
        let a = &mut self.activity;
        for w in work.iter() {
            let ti = w.ti as usize;
            a.queued[ti] = false;
            if a.held[ti] {
                a.held[ti] = false;
                a.n_held -= 1;
            }
        }
        let queued = &a.queued;
        a.queue.retain(|&ti| queued[ti as usize]);
        a.quiesced = 0;
        if let Some(p) = a.policy {
            // Every decision reads the state after the step, before any
            // tile is quiesced, so it does not depend on the order.
            // A tile is ready when it has been calm for `steps` steps. One
            // is quiesced only with every stepped tile of its window ready,
            // so a region is quiesced together and a calm tile beside a
            // moving one keeps stepping freely (an island, as rigid-body
            // solvers put islands to sleep).
            for w in work.iter() {
                let ti = w.ti as usize;
                let calm_now = calm(&self.tiles, ti, t, p);
                a.calm[ti] = if calm_now { a.calm[ti].saturating_add(1) } else { 0 };
                a.unready[ti] = a.calm[ti] < p.steps;
            }
            a.flags.clear();
            a.flags.extend(work.iter().map(|w| {
                let tile = &self.tiles[w.ti as usize];
                tile.nb.iter().all(|&nb| nb == NONE || !a.unready[nb as usize])
            }));
            for w in work.iter() {
                a.unready[w.ti as usize] = false;
            }
            for (w, &ready) in work.iter_mut().zip(&a.flags) {
                let ti = w.ti as usize;
                if w.changed && ready {
                    let tile = &mut self.tiles[ti];
                    let st = &mut tile.state;
                    for x in [&mut st.cx, &mut st.cy, &mut st.gc] {
                        x.fill(0);
                    }
                    for x in [&mut st.fx, &mut st.fy, &mut st.gf] {
                        x.fill(0);
                    }
                    tile.summary = TileSummary::default();
                    w.changed = false;
                    a.quiesced += 1;
                    // The tile's window no longer holds what it was
                    // stepped against: hold all of it.
                    for &nb in &tile.nb {
                        if nb != NONE && !a.held[nb as usize] {
                            a.held[nb as usize] = true;
                            a.n_held += 1;
                        }
                    }
                }
            }
        }
        for w in work.iter().filter(|w| w.changed) {
            a.wake_window(&self.tiles, w.ti as usize);
        }
        // Tiles queued before this step may now border a tile the policy
        // just held.
        a.close(&self.tiles, 0);
    }
}

/// Whether a tile's step did anything beyond leaving its state as it was:
/// a flux moved (so the tile is not at rest, KERNEL.md section 10) or a
/// boundary booked something.
fn changed(sum: &TileSummary, res: &TileResult) -> bool {
    sum.moved || res.boundary != 0 || res.booked != Booked::default()
}
