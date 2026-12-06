//! A cell's contents (SUBSTANCES.md section 4): the mass of a few
//! substances and one sensible energy. A cell is a column segment today, a
//! gas cell or a graph node later; the kernel that moves it owns its
//! volume, this owns what the volume is made of.

use crate::substance::{Compiled, Phase, SubstanceId};
use crate::wide::{U256, mul_div};

/// Slots held inline: four 16-byte slots are one 64-byte cache line, and
/// cover the mixes the design names (air, vapour, cloud water, rain; air,
/// fuel, smoke, steam). A fifth substance spills to the cell's extension.
pub const INLINE_SLOTS: usize = 4;

/// One substance in a cell: `amount` whole units and `frac` mass quanta
/// below one unit, so its mass is `amount x mass_per_unit + frac` quanta,
/// exactly, with `0 <= frac < mass_per_unit`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Slot {
    pub id: SubstanceId,
    pub frac: u32,
    pub amount: i64,
}

impl Slot {
    pub fn mass(&self, mpu: u64) -> u128 {
        self.amount as u128 * u128::from(mpu) + u128::from(self.frac)
    }

    fn set_mass(&mut self, m: u128, mpu: u64) {
        let mpu = u128::from(mpu);
        self.amount = i64::try_from(m / mpu).expect("slot amount beyond i64");
        self.frac = (m % mpu) as u32;
    }

    fn is_empty(&self) -> bool {
        self.amount == 0 && self.frac == 0
    }
}

/// What a cell holds beyond its inline slots: further slots and the
/// fractional progress of rate-limited processes. Allocated only when used.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Ext {
    /// Slots past the inline ones, ascending by id.
    pub slots: Vec<Slot>,
    /// (process, remainder): the fraction of an extent a rate-limited
    /// process has earned and not yet delivered (SUBSTANCES.md 6.3).
    pub rems: Vec<(u16, u64)>,
}

/// A cell's contents. Slots are kept ascending by substance id, inline
/// first, so the layout is a function of the contents alone.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Cell {
    inline: [Slot; INLINE_SLOTS],
    n: u8,
    pub(crate) ext: Option<Box<Ext>>,
    /// Sensible energy, in energy quanta (2^-18 mJ). Never negative.
    pub energy: u128,
}

/// What an operation added to (positive) or removed from (negative) the
/// domain: the ledgers change by exactly this.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Booked {
    /// Mass quanta.
    pub mass: i128,
    /// Energy quanta (sensible plus content).
    pub energy: i128,
}

impl core::ops::AddAssign for Booked {
    fn add_assign(&mut self, o: Self) {
        self.mass += o.mass;
        self.energy += o.energy;
    }
}

impl Cell {
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of occupied slots.
    pub fn len(&self) -> usize {
        self.n as usize + self.ext.as_ref().map_or(0, |e| e.slots.len())
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Slot `i` in ascending id order.
    pub fn slot(&self, i: usize) -> &Slot {
        if i < self.n as usize {
            &self.inline[i]
        } else {
            &self.ext.as_ref().unwrap().slots[i - self.n as usize]
        }
    }

    fn slot_mut(&mut self, i: usize) -> &mut Slot {
        if i < self.n as usize {
            &mut self.inline[i]
        } else {
            &mut self.ext.as_mut().unwrap().slots[i - self.n as usize]
        }
    }

    /// The slots in ascending id order.
    pub fn slots(&self) -> impl Iterator<Item = &Slot> {
        self.inline[..self.n as usize]
            .iter()
            .chain(self.ext.iter().flat_map(|e| e.slots.iter()))
    }

    /// Index of `id`, or where it would be inserted.
    pub fn find(&self, id: SubstanceId) -> Result<usize, usize> {
        let n = self.n as usize;
        match self.inline[..n].binary_search_by_key(&id, |s| s.id) {
            Ok(i) => Ok(i),
            Err(i) if i < n || n < INLINE_SLOTS => Err(i),
            Err(_) => match &self.ext {
                None => Err(n),
                Some(e) => e
                    .slots
                    .binary_search_by_key(&id, |s| s.id)
                    .map(|i| i + n)
                    .map_err(|i| i + n),
            },
        }
    }

    fn insert(&mut self, at: usize, s: Slot) {
        let n = self.n as usize;
        if n < INLINE_SLOTS {
            self.inline.copy_within(at..n, at + 1);
            self.inline[at] = s;
            self.n += 1;
            return;
        }
        let ext = self.ext.get_or_insert_with(Default::default);
        if at >= n {
            ext.slots.insert(at - n, s);
        } else {
            ext.slots.insert(0, self.inline[n - 1]);
            self.inline.copy_within(at..n - 1, at + 1);
            self.inline[at] = s;
        }
    }

    fn remove(&mut self, at: usize) {
        let n = self.n as usize;
        if at >= n {
            self.ext.as_mut().unwrap().slots.remove(at - n);
        } else {
            self.inline.copy_within(at + 1..n, at);
            match self.ext.as_mut().filter(|e| !e.slots.is_empty()) {
                Some(e) => self.inline[n - 1] = e.slots.remove(0),
                None => {
                    self.inline[n - 1] = Slot::default();
                    self.n -= 1;
                }
            }
        }
        self.trim_ext();
    }

    pub(crate) fn trim_ext(&mut self) {
        if self
            .ext
            .as_ref()
            .is_some_and(|e| e.slots.is_empty() && e.rems.is_empty())
        {
            self.ext = None;
        }
    }

    /// Mass quanta of `id` held.
    pub fn mass_of(&self, table: &Compiled, id: SubstanceId) -> u128 {
        self.find(id)
            .map_or(0, |i| self.slot(i).mass(table.get(id).mass_per_unit))
    }

    /// Adds `m` mass quanta of `id` (no energy: see `add_mass` for a source).
    /// Returns the change in whole units.
    pub(crate) fn put(&mut self, table: &Compiled, id: SubstanceId, m: u128) -> i64 {
        if m == 0 {
            return 0;
        }
        let mpu = table.get(id).mass_per_unit;
        match self.find(id) {
            Ok(i) => {
                let s = self.slot_mut(i);
                let before = s.amount;
                let total = s.mass(mpu) + m;
                s.set_mass(total, mpu);
                s.amount - before
            }
            Err(i) => {
                let mut s = Slot {
                    id,
                    ..Default::default()
                };
                s.set_mass(m, mpu);
                self.insert(i, s);
                s.amount
            }
        }
    }

    /// Takes `m <= mass_of(id)` quanta of `id`. Returns the change in whole
    /// units (negative or zero).
    pub(crate) fn take(&mut self, table: &Compiled, id: SubstanceId, m: u128) -> i64 {
        if m == 0 {
            return 0;
        }
        let mpu = table.get(id).mass_per_unit;
        let i = self.find(id).expect("taking a substance the cell does not hold");
        let s = self.slot_mut(i);
        let before = s.amount;
        let have = s.mass(mpu);
        assert!(m <= have, "taking more than the slot holds");
        s.set_mass(have - m, mpu);
        let d = s.amount - before;
        if s.is_empty() {
            self.remove(i);
        }
        d
    }

    /// Adds whole units of `id` (transport).
    pub(crate) fn put_units(&mut self, id: SubstanceId, units: i64) {
        if units == 0 {
            return;
        }
        match self.find(id) {
            Ok(i) => self.slot_mut(i).amount += units,
            Err(i) => self.insert(
                i,
                Slot {
                    id,
                    frac: 0,
                    amount: units,
                },
            ),
        }
    }

    /// Removes whole units of the slot at index `i` (transport; the slot
    /// holds at least `units`). Does not remove an emptied slot: the
    /// caller does once it has finished indexing.
    pub(crate) fn take_units_at(&mut self, i: usize, units: i64) {
        let s = self.slot_mut(i);
        debug_assert!(units <= s.amount);
        s.amount -= units;
    }

    /// Removes emptied slots.
    pub(crate) fn compact(&mut self) {
        let mut i = 0;
        while i < self.len() {
            if self.slot(i).is_empty() {
                self.remove(i);
            } else {
                i += 1;
            }
        }
    }

    // ---- views ----

    /// Total mass, quanta.
    pub fn mass(&self, table: &Compiled) -> u128 {
        self.slots().map(|s| s.mass(table.get(s.id).mass_per_unit)).sum()
    }

    /// Whole units of the slots of `phase` (a column segment's volume is
    /// that of its liquid slots).
    pub fn units_of_phase(&self, table: &Compiled, phase: Phase) -> i64 {
        self.slots()
            .filter(|s| table.get(s.id).phase == phase)
            .map(|s| s.amount)
            .sum()
    }

    /// Heat capacity, in 10^-3 energy quanta a kelvin (= mass quanta x
    /// mJ/(kg K)): `energy = heat_capacity x T_mK / 10^6`.
    pub fn heat_capacity(&self, table: &Compiled) -> u128 {
        self.slots()
            .map(|s| {
                let sub = table.get(s.id);
                s.mass(sub.mass_per_unit) * u128::from(sub.heat_capacity)
            })
            .sum()
    }

    /// Temperature in mK, rounded down; `None` for an empty cell.
    pub fn temperature_mk(&self, table: &Compiled) -> Option<u64> {
        let hc = self.heat_capacity(table);
        (hc > 0).then(|| {
            let (q, _) = mul_div(self.energy, 1_000_000, hc);
            u64::try_from(q).unwrap_or(u64::MAX)
        })
    }

    /// Energy content of the substances held (sum of mass x energy).
    pub fn content_energy(&self, table: &Compiled) -> i128 {
        self.slots()
            .map(|s| {
                let sub = table.get(s.id);
                s.mass(sub.mass_per_unit) as i128 * i128::from(sub.energy)
            })
            .sum()
    }

    /// Total energy for the ledger: sensible plus content.
    pub fn total_energy(&self, table: &Compiled) -> i128 {
        self.energy as i128 + self.content_energy(table)
    }

    /// Tags of the substances present, one bit each.
    pub fn tags(&self, table: &Compiled) -> u128 {
        self.slots().fold(0, |m, s| m | table.get(s.id).tags)
    }

    /// Mass quanta of the substances carrying tag bit `tag`.
    pub fn mass_with_tag(&self, table: &Compiled, tag: u32) -> u128 {
        let bit = 1u128 << tag;
        self.slots()
            .filter(|s| table.get(s.id).tags & bit != 0)
            .map(|s| s.mass(table.get(s.id).mass_per_unit))
            .sum()
    }

    /// `(id, mass quanta)` of each substance, ascending by id.
    pub fn composition<'a>(&'a self, table: &'a Compiled) -> impl Iterator<Item = (SubstanceId, u128)> + 'a {
        self.slots().map(|s| (s.id, s.mass(table.get(s.id).mass_per_unit)))
    }

    // ---- sources and heat (gameplay calls, FluidSource) ----

    /// Adds `m` quanta of `id` at temperature `t_mk`: its sensible energy
    /// `floor(m c T / 10^6)` comes with it. Returns what was booked;
    /// `.1` is the change in whole units.
    pub fn add_mass(&mut self, table: &Compiled, id: SubstanceId, m: u128, t_mk: u32) -> (Booked, i64) {
        let sub = table.get(id);
        let e = mul_div(m * u128::from(sub.heat_capacity), u128::from(t_mk), 1_000_000).0;
        let units = self.put(table, id, m);
        self.energy += e;
        let booked = Booked {
            mass: m as i128,
            energy: e as i128 + m as i128 * i128::from(sub.energy),
        };
        (booked, units)
    }

    /// Removes up to `m` quanta of `id` with their share of the sensible
    /// energy (`floor(E x removed heat capacity / heat capacity)`).
    pub fn remove_mass(&mut self, table: &Compiled, id: SubstanceId, m: u128) -> (Booked, i64) {
        let m = m.min(self.mass_of(table, id));
        if m == 0 {
            return (Booked::default(), 0);
        }
        let sub = table.get(id);
        let hc = self.heat_capacity(table);
        let e = mul_div(self.energy, m * u128::from(sub.heat_capacity), hc).0;
        let units = self.take(table, id, m);
        self.energy -= e;
        let booked = Booked {
            mass: -(m as i128),
            energy: -(e as i128) - m as i128 * i128::from(sub.energy),
        };
        (booked, units)
    }

    /// Adds `de` energy quanta (negative removes, down to zero sensible
    /// energy). Returns what was booked.
    pub fn add_energy(&mut self, de: i128) -> Booked {
        let before = self.energy as i128;
        let after = (before + de).max(0);
        self.energy = after as u128;
        Booked {
            mass: 0,
            energy: after - before,
        }
    }

    /// Holds the cell at `t_mk` (a boundary temperature): its energy
    /// becomes `floor(heat_capacity x T / 10^6)`. Returns what was booked.
    pub fn set_temperature(&mut self, table: &Compiled, t_mk: u32) -> Booked {
        let e = mul_div(self.heat_capacity(table), u128::from(t_mk), 1_000_000).0;
        let d = e as i128 - self.energy as i128;
        self.energy = e;
        Booked { mass: 0, energy: d }
    }
}

/// A tile at rest thermally with one substance (SUBSTANCES.md 4.4): no
/// per-cell substance state at all. Every mass quantum holds `specific`
/// energy quanta (J/kg) of sensible heat, so a cell's energy is its mass
/// times it, exactly, and transport moves nothing but the kernel's amount.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Uniform {
    pub substance: SubstanceId,
    /// Sensible energy per mass quantum (energy quanta, = J/kg).
    pub specific: u64,
}

impl Uniform {
    /// The uniform state of `id` at `t_mk`, rounded to the nearest J/kg
    /// (`c T / 10^6`).
    pub fn at(table: &Compiled, id: SubstanceId, t_mk: u32) -> Self {
        let c = u128::from(table.get(id).heat_capacity);
        let specific = ((c * u128::from(t_mk) + 500_000) / 1_000_000) as u64;
        Self {
            substance: id,
            specific,
        }
    }

    /// Temperature in mK, rounded down.
    pub fn temperature_mk(&self, table: &Compiled) -> u64 {
        (u128::from(self.specific) * 1_000_000 / u128::from(table.get(self.substance).heat_capacity)) as u64
    }

    /// The explicit cell a segment of `amount` units becomes when something
    /// first changes it: the same mass and the same energy, exactly.
    pub fn cell(&self, table: &Compiled, amount: i64) -> Cell {
        let mut c = Cell::new();
        c.put_units(self.substance, amount);
        c.energy = c.mass(table) * u128::from(self.specific);
        c
    }

    /// Mass and total energy of a segment of `amount` units, for the
    /// ledgers, without expanding it.
    pub fn ledger(&self, table: &Compiled, amount: i64) -> (u128, i128) {
        let sub = table.get(self.substance);
        let m = amount as u128 * u128::from(sub.mass_per_unit);
        (
            m,
            (m * u128::from(self.specific)) as i128 + m as i128 * i128::from(sub.energy),
        )
    }
}

/// The mass and energy ledgers of a set of cells.
pub fn ledger(table: &Compiled, cells: &[Cell]) -> (i128, i128) {
    cells.iter().fold((0, 0), |(m, e), c| {
        (m + c.mass(table) as i128, e + c.total_energy(table))
    })
}

/// `floor(a b / d)` for the widths the heat arithmetic reaches.
pub(crate) fn scale(a: u128, b: u128, d: u128) -> u128 {
    mul_div(a, b, d).0
}

/// `1e6 x energy` against `heat_capacity x T`: the sign of `T_cell - T`.
pub(crate) fn hotter_than(energy: u128, hc: u128, t_mk: u32) -> core::cmp::Ordering {
    U256::mul(energy, 1_000_000).cmp(&U256::mul(hc, u128::from(t_mk)))
}
