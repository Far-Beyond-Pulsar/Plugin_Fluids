//! The edit API: amounts, contents, sources, heat and velocities written
//! between steps, each booked in the ledger. Every write reaches a tile
//! through [`TileSet::edit_tile`], which queues the tile's window for the
//! next step (KERNEL.md section 10).

use super::*;

impl TileSet {
    /// A hand-over: adds `d` base units (negative: removes) of the
    /// segment's liquid at its energy per unit to segment `k` of column
    /// `(i, j)`, carrying whole level units into its amount, and books the
    /// volume, mass and energy in the ledger. On a mixed tile the liquid
    /// must be named: use [`Self::add_mass`]. Between steps only.
    pub fn add_base(&mut self, i: usize, j: usize, k: usize, d: i128) {
        let level = self.consts.level;
        let (ti, s) = self.seg_ref(i, j, k);
        match self.tiles[ti].state.class {
            Class::Uniform { s: id, eps } => {
                let (v, rem) = levels::add((self.seg(i, j, k).0, self.seg(i, j, k).1), level, d);
                let tile = self.edit_tile(ti);
                let (vs, rs) = if s & GEN == 0 {
                    (&mut tile.state.v[s as usize], tile.rem.get_mut(s as usize))
                } else {
                    let g = (s & !GEN) as usize;
                    (&mut tile.state.gv[g], tile.grem.get_mut(g))
                };
                *vs = v;
                match rs {
                    Some(r) => *r = rem,
                    None => assert_eq!(rem, 0),
                }
                let sub = self.table.get(id);
                let m = d * i128::from(sub.mass_per_unit);
                self.ledger.boundary += d;
                self.ledger.mass_boundary += m;
                self.ledger.energy_boundary +=
                    ((d * i128::from(eps)) << energy::EPS_SHIFT) + m * i128::from(sub.energy);
            }
            Class::Heat { s: id } => {
                let (ti, ls) = self.seg_loc(i, j, k);
                let eps = self.tiles[ti].state.comp.eps[ls];
                self.with_lanes(i, j, k, |l, table| {
                    let sub = table.get(id);
                    let m = (d.unsigned_abs() * u128::from(sub.mass_per_unit)) as i128;
                    let e = (d.unsigned_abs() * u128::from(eps)) << energy::EPS_SHIFT;
                    if d >= 0 {
                        l.put(table, id, m as u128);
                        l.energy += e;
                        Booked {
                            mass: m,
                            energy: e as i128 + m * i128::from(sub.energy),
                        }
                    } else {
                        l.take(table, id, m as u128);
                        l.energy -= e.min(l.energy);
                        Booked {
                            mass: -m,
                            energy: -(e as i128) - m * i128::from(sub.energy),
                        }
                    }
                });
            }
            Class::Empty => {
                let f = self.fill;
                self.with_lanes(i, j, k, |l, table| {
                    let sub = table.get(f.s);
                    let m = (d.unsigned_abs() * u128::from(sub.mass_per_unit)) as i128;
                    let e = (d.unsigned_abs() * u128::from(f.eps)) << energy::EPS_SHIFT;
                    assert!(d >= 0, "removing from an empty segment");
                    l.put(table, f.s, m as u128);
                    l.energy += e;
                    Booked {
                        mass: m,
                        energy: e as i128 + m * i128::from(sub.energy),
                    }
                });
            }
            Class::Mixed => panic!("a hand-over into a mixed tile names its substance (add_mass)"),
        }
    }

    /// Replaces the contents of segment `k` of column `(i, j)`, booking the
    /// difference (an authored state, a gameplay edit). Between steps only.
    pub fn set_cell(&mut self, i: usize, j: usize, k: usize, cell: &Cell) {
        self.set_cells(&[((i, j, k), cell.clone())]);
    }

    /// Replaces the contents of many segments at once (a hand-over between
    /// a graph node and its columns), booking the difference; returns the
    /// liquid volume (base units) and the mass and energy (sensible plus
    /// content) it booked. Each tile written is put in the Mixed form once,
    /// written, and settled once to the class its contents need (one liquid
    /// at one energy a unit is Uniform), and its window is queued. A
    /// segment's process remainders are kept. Between steps only.
    pub fn set_cells(&mut self, writes: &[((usize, usize, usize), Cell)]) -> (i128, Booked) {
        let (t, level) = (self.tile, self.consts.level);
        let table = self.table.clone();
        let mut by_tile: Vec<(usize, usize, &Cell)> = writes
            .iter()
            .map(|&((i, j, k), ref c)| {
                let (ti, ls) = self.seg_loc(i, j, k);
                (ti, ls, c)
            })
            .collect();
        by_tile.sort_by_key(|x| (x.0, x.1));
        assert!(
            by_tile.windows(2).all(|w| (w[0].0, w[0].1) != (w[1].0, w[1].1)),
            "a segment is written twice"
        );
        let (mut vol, mut booked) = (0i128, Booked::default());
        let mut a = 0;
        while a < by_tile.len() {
            let ti = by_tile[a].0;
            let b = a + by_tile[a..].iter().take_while(|x| x.0 == ti).count();
            let tile = self.edit_tile(ti);
            to_mixed(tile, t, level);
            for &(_, ls, cell) in &by_tile[a..b] {
                let mut l = lanes_of(tile, t, ls, level);
                let before = (
                    l.liquid_units(&table),
                    l.cell(&table).parts.iter().map(|p| p.mass as i128).sum::<i128>(),
                    l.energy as i128 + l.content_energy(&table),
                );
                l = Lanes::from_cell(cell, &table, std::mem::take(&mut l.rems));
                vol += l.liquid_units(&table) - before.0;
                booked += Booked {
                    mass: cell.parts.iter().map(|p| p.mass as i128).sum::<i128>() - before.1,
                    energy: l.energy as i128 + l.content_energy(&table) - before.2,
                };
                put_lanes(tile, t, ls, level, &l, &table);
            }
            settle_tile(tile, t, level, &table);
            a = b;
        }
        self.ledger.boundary += vol;
        self.ledger.mass_boundary += booked.mass;
        self.ledger.energy_boundary += booked.energy;
        (vol, booked)
    }

    /// Adds `m` quanta of `id` at `t_mk` to a segment (a source).
    pub fn add_mass(&mut self, i: usize, j: usize, k: usize, id: SubstanceId, m: u128, t_mk: u32) -> Booked {
        self.with_lanes(i, j, k, |l, table| l.add_mass(table, id, m, t_mk))
    }

    /// Removes up to `m` quanta of `id` from a segment with their share of
    /// its sensible energy (a sink).
    pub fn remove_mass(&mut self, i: usize, j: usize, k: usize, id: SubstanceId, m: u128) -> Booked {
        self.with_lanes(i, j, k, |l, table| l.remove_mass(table, id, m))
    }

    /// Adds `de` energy quanta to a segment (negative removes, down to
    /// zero).
    pub fn add_energy(&mut self, i: usize, j: usize, k: usize, de: i128) -> Booked {
        self.with_lanes(i, j, k, |l, _| l.add_energy(de))
    }

    /// Holds a segment at `t_mk` (a boundary temperature).
    pub fn set_temperature(&mut self, i: usize, j: usize, k: usize, t_mk: u32) -> Booked {
        self.with_lanes(i, j, k, |l, table| l.set_temperature(table, t_mk))
    }

    /// Runs `f` on a segment's components and writes them back, booking
    /// what `f` returns and the liquid volume it changed. The tile is
    /// written in the Mixed form and settled again.
    pub(super) fn with_lanes(
        &mut self,
        i: usize,
        j: usize,
        k: usize,
        f: impl FnOnce(&mut Lanes, &Compiled) -> Booked,
    ) -> Booked {
        let (ti, ls) = self.seg_loc(i, j, k);
        let (t, level) = (self.tile, self.consts.level);
        let table = self.table.clone();
        let tile = self.edit_tile(ti);
        to_mixed(tile, t, level);
        let mut l = lanes_of(tile, t, ls, level);
        let v0 = l.liquid_units(&table);
        let booked = f(&mut l, &table);
        let v1 = l.liquid_units(&table);
        put_lanes(tile, t, ls, level, &l, &table);
        settle_tile(tile, t, level, &table);
        self.ledger.boundary += v1 - v0;
        self.ledger.mass_boundary += booked.mass;
        self.ledger.energy_boundary += booked.energy;
        booked
    }

    /// Sets a link's velocity (Q62), for tests that start a flow.
    pub fn set_velocity(&mut self, id: LinkId, c: i64) {
        match id {
            LinkId::Dense { tile, q, axis } => {
                let st = &mut self.edit_tile(tile as usize).state;
                if axis == 0 {
                    st.cx[q as usize] = c
                } else {
                    st.cy[q as usize] = c
                }
            }
            LinkId::General { tile, index } => self.edit_tile(tile as usize).state.gc[index as usize] = c,
        }
    }
}
