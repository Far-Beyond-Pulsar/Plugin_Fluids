//! One segment's components as processes and sources see them
//! (SUBSTANCES.md sections 6 and 7): each substance's amount in base units
//! and the mass under one unit, the segment's sensible energy, and the
//! remainders of its processes. The tile gathers a segment into `Lanes`,
//! a process or source changes it, and the tile writes it back, with the
//! liquid volume change going into the kernel's amount exactly.

use core::cmp::Ordering;

use crate::cell::{Booked, Cell, Part};
use crate::substance::{Compiled, Phase, SubstanceId};
use crate::wide::{U256, mul_div};

/// One substance of a segment: `units` base units (2^-18 m^3, or the
/// substance's own unit) and `frac` mass quanta under one unit, so its
/// mass is `units x mass_per_unit + frac`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lane {
    pub id: SubstanceId,
    pub units: u128,
    pub frac: u64,
}

/// A segment's components: lanes in ascending id, sensible energy in
/// quanta, process remainders `(process, remainder)` in ascending process.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Lanes {
    pub lanes: Vec<Lane>,
    pub energy: u128,
    pub rems: Vec<(u16, u64)>,
}

impl Lanes {
    fn mass_at(&self, table: &Compiled, i: usize) -> u128 {
        let l = &self.lanes[i];
        l.units * u128::from(table.get(l.id).mass_per_unit) + u128::from(l.frac)
    }

    /// The liquid volume in base units: the units of the liquid lanes. The
    /// one rule a volume is derived from masses by (a tile's segment, a
    /// graph node's amount); mass under one unit (`frac`) is not volume.
    pub fn liquid_units(&self, table: &Compiled) -> i128 {
        self.lanes
            .iter()
            .filter(|x| table.get(x.id).phase == Phase::Liquid)
            .map(|x| x.units as i128)
            .sum()
    }

    /// Whether no substance is present.
    pub fn is_empty(&self) -> bool {
        self.lanes.iter().all(|l| l.units == 0 && l.frac == 0)
    }

    /// Mass quanta of `id`.
    pub fn mass_of(&self, table: &Compiled, id: SubstanceId) -> u128 {
        match self.lanes.binary_search_by_key(&id, |l| l.id) {
            Ok(i) => self.mass_at(table, i),
            Err(_) => 0,
        }
    }

    /// Heat capacity, in 10^-3 energy quanta a kelvin (mass quanta times
    /// mJ/(kg K)): `energy = heat_capacity x T_mK / 10^6`.
    pub fn heat_capacity(&self, table: &Compiled) -> u128 {
        (0..self.lanes.len())
            .map(|i| self.mass_at(table, i) * u128::from(table.get(self.lanes[i].id).heat_capacity))
            .sum()
    }

    /// Temperature in mK, rounded down; `None` with no mass.
    pub fn temperature_mk(&self, table: &Compiled) -> Option<u64> {
        let hc = self.heat_capacity(table);
        (hc > 0).then(|| u64::try_from(mul_div(self.energy, 1_000_000, hc).0).unwrap_or(u64::MAX))
    }

    /// Energy content of the substances held (mass times energy).
    pub fn content_energy(&self, table: &Compiled) -> i128 {
        (0..self.lanes.len())
            .map(|i| self.mass_at(table, i) as i128 * i128::from(table.get(self.lanes[i].id).energy))
            .sum()
    }

    /// Tags of the substances present.
    pub fn tags(&self, table: &Compiled) -> u128 {
        self.lanes
            .iter()
            .filter(|l| l.units != 0 || l.frac != 0)
            .fold(0, |m, l| m | table.get(l.id).tags)
    }

    /// The remainder of process `p` (SUBSTANCES.md 6.3).
    pub fn rem(&self, p: u16) -> u64 {
        self.rems.iter().find(|r| r.0 == p).map_or(0, |r| r.1)
    }

    pub fn set_rem(&mut self, p: u16, v: u64) {
        match self.rems.binary_search_by_key(&p, |r| r.0) {
            Ok(i) if v == 0 => {
                self.rems.remove(i);
            }
            Ok(i) => self.rems[i].1 = v,
            Err(i) if v != 0 => self.rems.insert(i, (p, v)),
            Err(_) => {}
        }
    }

    /// Takes `m` quanta of `id` (at most what it holds).
    pub fn take(&mut self, table: &Compiled, id: SubstanceId, m: u128) {
        let i = self
            .lanes
            .binary_search_by_key(&id, |l| l.id)
            .expect("taking a substance not present");
        let mpu = u128::from(table.get(id).mass_per_unit);
        let left = self.mass_at(table, i) - m;
        self.lanes[i].units = left / mpu;
        self.lanes[i].frac = (left % mpu) as u64;
    }

    /// Puts `m` quanta of `id`.
    pub fn put(&mut self, table: &Compiled, id: SubstanceId, m: u128) {
        let i = match self.lanes.binary_search_by_key(&id, |l| l.id) {
            Ok(i) => i,
            Err(i) => {
                self.lanes.insert(i, Lane { id, units: 0, frac: 0 });
                i
            }
        };
        let mpu = u128::from(table.get(id).mass_per_unit);
        let total = self.mass_at(table, i) + m;
        self.lanes[i].units = total / mpu;
        self.lanes[i].frac = (total % mpu) as u64;
    }

    // ---- sources and heat (gameplay calls) ----

    /// Adds `m` quanta of `id` at `t_mk`: its sensible energy
    /// `floor(m c T / 10^6)` comes with it.
    pub fn add_mass(&mut self, table: &Compiled, id: SubstanceId, m: u128, t_mk: u32) -> Booked {
        let sub = table.get(id);
        let e = mul_div(m * u128::from(sub.heat_capacity), u128::from(t_mk), 1_000_000).0;
        self.put(table, id, m);
        self.energy += e;
        Booked {
            mass: m as i128,
            energy: e as i128 + m as i128 * i128::from(sub.energy),
        }
    }

    /// Removes up to `m` quanta of `id` with their share of the sensible
    /// energy, `floor(E x removed heat capacity / heat capacity)`.
    pub fn remove_mass(&mut self, table: &Compiled, id: SubstanceId, m: u128) -> Booked {
        let m = m.min(self.mass_of(table, id));
        if m == 0 {
            return Booked::default();
        }
        let sub = table.get(id);
        let e = mul_div(
            self.energy,
            m * u128::from(sub.heat_capacity),
            self.heat_capacity(table),
        )
        .0;
        self.take(table, id, m);
        self.energy -= e;
        Booked {
            mass: -(m as i128),
            energy: -(e as i128) - m as i128 * i128::from(sub.energy),
        }
    }

    /// Adds `de` energy quanta (negative removes, down to zero).
    pub fn add_energy(&mut self, de: i128) -> Booked {
        let before = self.energy as i128;
        let after = (before + de).max(0);
        self.energy = after as u128;
        Booked {
            mass: 0,
            energy: after - before,
        }
    }

    /// Holds the segment at `t_mk`: its energy becomes
    /// `floor(heat_capacity x T / 10^6)`.
    pub fn set_temperature(&mut self, table: &Compiled, t_mk: u32) -> Booked {
        let e = mul_div(self.heat_capacity(table), u128::from(t_mk), 1_000_000).0;
        let d = e as i128 - self.energy as i128;
        self.energy = e;
        Booked { mass: 0, energy: d }
    }

    /// The exchange form.
    pub fn cell(&self, table: &Compiled) -> Cell {
        Cell {
            parts: (0..self.lanes.len())
                .map(|i| Part {
                    id: self.lanes[i].id,
                    mass: self.mass_at(table, i),
                })
                .filter(|p| p.mass != 0)
                .collect(),
            energy: self.energy,
        }
    }

    /// From the exchange form, keeping these process remainders.
    pub fn from_cell(cell: &Cell, table: &Compiled, rems: Vec<(u16, u64)>) -> Self {
        let mut l = Self {
            lanes: vec![],
            energy: cell.energy,
            rems,
        };
        for p in &cell.parts {
            l.put(table, p.id, p.mass);
        }
        l
    }
}

/// `1e6 x energy` against `heat_capacity x T`: the sign of `T_cell - T`.
pub(crate) fn hotter_than(energy: u128, hc: u128, t_mk: u32) -> Ordering {
    U256::mul(energy, 1_000_000).cmp(&U256::mul(hc, u128::from(t_mk)))
}
