//! Scheduling: the step over a list of tiles on one or more threads, the
//! swap of each tile's state and spare buffer, and the process pass after.

use super::*;

impl TileSet {
    /// One step of every tile.
    pub fn step(&mut self) {
        self.step_with(Schedule::Sequential);
    }

    /// One step of every tile in a given schedule. The result does not
    /// depend on it.
    pub fn step_with(&mut self, schedule: Schedule) {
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
    }

    /// One step of the listed tiles on `threads` threads. A tile not listed
    /// keeps its state, and its neighbours read that state. The list must
    /// hold every tile whose state can change, which includes every tile
    /// with a moving link on its edge (the caller's sleep and wake, step 3);
    /// the ledger holds only then.
    ///
    /// On one thread a step allocates nothing once the per-tile work and
    /// each tile's arrays have reached their sizes (a lane list grows only
    /// when a new substance enters a tile); more threads spawn scoped
    /// threads each step.
    pub fn step_tiles(&mut self, tiles: &[u32], threads: usize) {
        let n = tiles.len();
        let threads = threads.clamp(1, n.max(1));
        let mut work = std::mem::take(&mut self.work);
        if work.len() < n {
            work.resize_with(n, Work::default);
        }
        for (w, &i) in work.iter_mut().zip(tiles) {
            w.ti = i;
            w.st = std::mem::take(&mut self.tiles[i as usize].spare);
            w.sum = TileSummary::default();
            w.res.clear();
        }
        while self.scratch.len() < threads {
            self.scratch.push(Window::new(self.tile));
        }
        let (all, k, t, table, fill) = (&self.tiles, &self.consts, self.tile, &*self.table, self.fill);
        let run = |w: &mut Work, win: &mut Window| {
            step_tile(
                all,
                w.ti as usize,
                t,
                k,
                table,
                fill,
                win,
                &mut w.st,
                &mut w.sum,
                &mut w.res,
            )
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
                tile.rem.copy_from_slice(&r.rem[..t2]);
                tile.grem.copy_from_slice(&r.rem[t2..]);
            }
            self.limited_segments += r.limited;
            self.ledger.boundary += r.boundary;
            self.ledger.mass_boundary += r.booked.mass;
            self.ledger.energy_boundary += r.booked.energy;
        }
        self.work = work;
        self.react(tiles);
        self.steps += 1;
    }
}
