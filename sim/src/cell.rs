//! A mixed cell's contents (SUBSTANCES.md section 4): the mass of a few
//! substances, one sensible energy, and the remainders the transport
//! carries from step to step. A cell is a column segment today, a gas cell
//! or a graph node later; the kernel that moves it owns its volume, this
//! owns what the volume is made of.
//!
//! The arithmetic is written once, on [`View`]: mutable borrows of one
//! cell's slot block, energy, remainders and extension, wherever they are
//! stored. A [`MixedTile`](crate::tile::MixedTile) holds those as arrays and
//! hands out views; [`Cell`] holds one of each and is the exchange form
//! (tests, sources, class changes). Neither has arithmetic of its own.

use crate::substance::{Compiled, Phase, SubstanceId};
use crate::wide::{U256, mul_div};

/// Slots held inline: four slots fit one 64-byte block, and cover the
/// mixes the design names (air, vapour, cloud water, rain; air, fuel,
/// smoke, steam). A fifth substance spills to the cell's extension.
pub const INLINE_SLOTS: usize = 4;

/// Fraction bits of a carried transport remainder (`lambda`): Q48 units.
pub const LAMBDA_SHIFT: u32 = 48;

/// Remainder rows inline: one a slot, then one for energy.
pub const LAMBDA_ROWS: usize = INLINE_SLOTS + 1;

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

    pub fn is_empty(&self) -> bool {
        self.amount == 0 && self.frac == 0
    }
}

/// The inline slots of one cell as arrays, one 64-byte line: amounts,
/// fractions, ids, count. Occupied slots are `0..n`, ascending by id.
#[repr(C, align(64))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SlotBlock {
    pub amount: [i64; INLINE_SLOTS],
    pub frac: [u32; INLINE_SLOTS],
    pub id: [SubstanceId; INLINE_SLOTS],
    pub n: u8,
}

impl SlotBlock {
    #[inline]
    fn get(&self, i: usize) -> Slot {
        Slot {
            id: self.id[i],
            frac: self.frac[i],
            amount: self.amount[i],
        }
    }

    #[inline]
    fn set(&mut self, i: usize, s: Slot) {
        self.id[i] = s.id;
        self.frac[i] = s.frac;
        self.amount[i] = s.amount;
    }
}

/// What a cell holds beyond its inline slots: further slots with their
/// remainder rows, and the fractional progress of rate-limited processes.
/// Allocated only when used.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Ext {
    /// Slots past the inline ones, ascending by id.
    pub slots: Vec<Slot>,
    /// Their transport remainders, one row of `faces` a slot.
    pub lambda: Vec<i64>,
    /// (process, remainder): the fraction of an extent a rate-limited
    /// process has earned and not yet delivered (SUBSTANCES.md 6.3).
    pub rems: Vec<(u16, u64)>,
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

/// Read-only access to one cell's contents.
#[derive(Clone, Copy, Debug)]
pub struct Peek<'a> {
    block: &'a SlotBlock,
    /// Sensible energy, in energy quanta (2^-18 mJ).
    pub energy: u128,
    ext: Option<&'a Ext>,
}

impl<'a> Peek<'a> {
    /// Number of slots, ghosts (emptied slots kept for their remainders)
    /// included.
    pub fn len(&self) -> usize {
        self.block.n as usize + self.ext.map_or(0, |e| e.slots.len())
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Slot `i` in ascending id order.
    pub fn slot(&self, i: usize) -> Slot {
        let n = self.block.n as usize;
        if i < n {
            self.block.get(i)
        } else {
            self.ext.expect("slot index past the cell").slots[i - n]
        }
    }

    /// The slots in ascending id order.
    pub fn slots(self) -> impl Iterator<Item = Slot> + 'a {
        let block = self.block;
        (0..block.n as usize)
            .map(move |i| block.get(i))
            .chain(self.ext.into_iter().flat_map(|e| e.slots.iter().copied()))
    }

    /// Index of `id`, or where it would be inserted.
    pub fn find(&self, id: SubstanceId) -> Result<usize, usize> {
        let n = self.block.n as usize;
        match self.block.id[..n].binary_search(&id) {
            Ok(i) => Ok(i),
            Err(i) if i < n || n < INLINE_SLOTS => Err(i),
            Err(_) => match self.ext {
                None => Err(n),
                Some(e) => e
                    .slots
                    .binary_search_by_key(&id, |s| s.id)
                    .map(|i| i + n)
                    .map_err(|i| i + n),
            },
        }
    }

    /// Mass quanta of `id` held.
    pub fn mass_of(&self, table: &Compiled, id: SubstanceId) -> u128 {
        self.find(id)
            .map_or(0, |i| self.slot(i).mass(table.get(id).mass_per_unit))
    }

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

    /// Tags of the substances present (ghosts hold none), one bit each.
    pub fn tags(&self, table: &Compiled) -> u128 {
        self.slots()
            .filter(|s| !s.is_empty())
            .fold(0, |m, s| m | table.get(s.id).tags)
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
    pub fn composition(self, table: &'a Compiled) -> impl Iterator<Item = (SubstanceId, u128)> + 'a {
        self.slots().map(move |s| (s.id, s.mass(table.get(s.id).mass_per_unit)))
    }

    /// The carried remainder of process `p` (SUBSTANCES.md 6.3).
    pub fn rem(&self, p: u16) -> u64 {
        self.ext
            .and_then(|e| e.rems.iter().find(|r| r.0 == p))
            .map_or(0, |r| r.1)
    }
}

/// Mutable access to one cell's contents, wherever they are stored. All
/// the mixed-class arithmetic is written on this type.
#[derive(Debug)]
pub struct View<'a> {
    pub(crate) block: &'a mut SlotBlock,
    /// Sensible energy, in energy quanta (2^-18 mJ). Never negative.
    pub energy: &'a mut u128,
    /// `LAMBDA_ROWS` rows of `faces` carried transport remainders (Q48):
    /// one row an inline slot, then the energy row.
    pub(crate) lambda: &'a mut [i64],
    pub(crate) ext: &'a mut Option<Box<Ext>>,
    /// Remainder rows dropped through this view because the cell had no
    /// room to keep them (SUBSTANCES.md 6.1, "Emptied slots"). Each may
    /// shift that substance's carried total by under one unit a link.
    pub evicted: u32,
}

impl<'a> View<'a> {
    /// A view over storage the caller holds. `lambda` has `LAMBDA_ROWS x
    /// faces` entries and an extension's `lambda` has `faces` a slot.
    pub fn new(
        block: &'a mut SlotBlock,
        energy: &'a mut u128,
        lambda: &'a mut [i64],
        ext: &'a mut Option<Box<Ext>>,
    ) -> Self {
        debug_assert_eq!(lambda.len() % LAMBDA_ROWS, 0);
        Self {
            block,
            energy,
            lambda,
            ext,
            evicted: 0,
        }
    }

    pub fn peek(&self) -> Peek<'_> {
        Peek {
            block: self.block,
            energy: *self.energy,
            ext: self.ext.as_deref(),
        }
    }

    /// Links the remainders are kept for.
    pub fn faces(&self) -> usize {
        self.lambda.len() / LAMBDA_ROWS
    }

    pub fn len(&self) -> usize {
        self.peek().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn slot(&self, i: usize) -> Slot {
        self.peek().slot(i)
    }

    fn set_slot(&mut self, i: usize, s: Slot) {
        let n = self.block.n as usize;
        if i < n {
            self.block.set(i, s);
        } else {
            self.ext.as_mut().unwrap().slots[i - n] = s;
        }
    }

    /// The remainder row of slot `i`.
    pub(crate) fn lambda_row(&mut self, i: usize) -> &mut [i64] {
        let (n, w) = (self.block.n as usize, self.faces());
        if i < n {
            &mut self.lambda[i * w..(i + 1) * w]
        } else {
            let j = i - n;
            &mut self.ext.as_mut().unwrap().lambda[j * w..(j + 1) * w]
        }
    }

    /// The energy remainder row.
    pub(crate) fn energy_lambda(&mut self) -> &mut [i64] {
        let w = self.faces();
        &mut self.lambda[INLINE_SLOTS * w..]
    }

    fn insert(&mut self, at: usize, s: Slot) {
        let (n, w) = (self.block.n as usize, self.faces());
        if n < INLINE_SLOTS {
            for i in (at..n).rev() {
                let t = self.block.get(i);
                self.block.set(i + 1, t);
            }
            self.block.set(at, s);
            self.lambda.copy_within(at * w..n * w, (at + 1) * w);
            self.lambda[at * w..(at + 1) * w].fill(0);
            self.block.n += 1;
            return;
        }
        let ext = self.ext.get_or_insert_with(Default::default);
        if at >= n {
            let j = at - n;
            ext.slots.insert(j, s);
            ext.lambda.splice(j * w..j * w, core::iter::repeat_n(0, w));
        } else {
            // The last inline slot moves to the front of the extension.
            ext.slots.insert(0, self.block.get(n - 1));
            ext.lambda.splice(0..0, self.lambda[(n - 1) * w..n * w].iter().copied());
            for i in (at..n - 1).rev() {
                let t = self.block.get(i);
                self.block.set(i + 1, t);
            }
            self.block.set(at, s);
            self.lambda.copy_within(at * w..(n - 1) * w, (at + 1) * w);
            self.lambda[at * w..(at + 1) * w].fill(0);
        }
    }

    fn remove(&mut self, at: usize) {
        let (n, w) = (self.block.n as usize, self.faces());
        if at >= n {
            let e = self.ext.as_mut().unwrap();
            let j = at - n;
            e.slots.remove(j);
            e.lambda.drain(j * w..(j + 1) * w);
        } else {
            for i in at..n - 1 {
                let t = self.block.get(i + 1);
                self.block.set(i, t);
            }
            self.lambda.copy_within((at + 1) * w..n * w, at * w);
            match self.ext.as_mut().filter(|e| !e.slots.is_empty()) {
                Some(e) => {
                    self.block.set(n - 1, e.slots.remove(0));
                    for (d, s) in self.lambda[(n - 1) * w..n * w].iter_mut().zip(e.lambda.drain(0..w)) {
                        *d = s;
                    }
                }
                None => {
                    self.block.set(n - 1, Slot::default());
                    self.lambda[(n - 1) * w..n * w].fill(0);
                    self.block.n -= 1;
                }
            }
        }
        self.trim_ext();
    }

    /// Slot `at` has emptied. With its remainders all zero it is removed.
    /// Otherwise an inline slot stays as a ghost (no mass, its remainders
    /// kept), so a link that gave this substance more or less than its
    /// share settles the difference when the substance returns: the bound
    /// on what each link has carried holds across the substance's visits
    /// (SUBSTANCES.md 6.1). An emptied slot in the extension is evicted.
    fn settle(&mut self, at: usize, table: &Compiled) {
        if self.faces() == 0 || self.lambda_row(at).iter().all(|&l| l == 0) {
            self.remove(at);
        } else if at >= self.block.n as usize {
            self.evict(at, table);
        }
    }

    /// Removes slot `at` (empty) and moves its remainders to the largest
    /// remaining slot of the same phase, so each link's remainders over the
    /// carrier rows still sum to zero; with no such slot they are dropped
    /// (a row's own remainders sum to zero). Counted in `evicted`.
    fn evict(&mut self, at: usize, table: &Compiled) {
        let w = self.faces();
        if w > 0 {
            let phase = table.get(self.slot(at).id).phase;
            let target = (0..self.len())
                .filter(|&j| j != at && table.get(self.slot(j).id).phase == phase)
                .max_by(|&a, &b| self.slot(a).amount.cmp(&self.slot(b).amount).then(b.cmp(&a)));
            if let Some(t) = target {
                for f in 0..w {
                    let s = self.lambda_row(at)[f];
                    self.lambda_row(t)[f] += s;
                }
            }
            self.evicted += 1;
        }
        self.remove(at);
    }

    /// Where `id` goes: its slot, or the insertion point once a ghost has
    /// made room when the inline slots are full.
    fn place(&mut self, id: SubstanceId, table: &Compiled) -> Result<usize, usize> {
        let found = self.peek().find(id);
        if found.is_ok() || (self.block.n as usize) < INLINE_SLOTS {
            return found;
        }
        match (0..INLINE_SLOTS).find(|&j| self.slot(j).is_empty()) {
            Some(g) => {
                self.evict(g, table);
                self.peek().find(id)
            }
            None => found,
        }
    }

    /// Evicts every ghost (before a class change: the one-substance class
    /// keeps no rows). Returns how many.
    pub fn drop_ghosts(&mut self, table: &Compiled) -> u32 {
        let before = self.evicted;
        let mut i = 0;
        while i < self.len() {
            if self.slot(i).is_empty() {
                self.evict(i, table);
            } else {
                i += 1;
            }
        }
        self.evicted - before
    }

    pub(crate) fn trim_ext(&mut self) {
        if self
            .ext
            .as_ref()
            .is_some_and(|e| e.slots.is_empty() && e.rems.is_empty())
        {
            *self.ext = None;
        }
    }

    /// Adds `m` mass quanta of `id` (no energy: see `add_mass` for a source).
    /// Returns the change in whole units.
    pub(crate) fn put(&mut self, table: &Compiled, id: SubstanceId, m: u128) -> i64 {
        if m == 0 {
            return 0;
        }
        let mpu = table.get(id).mass_per_unit;
        match self.place(id, table) {
            Ok(i) => {
                let mut s = self.slot(i);
                let before = s.amount;
                s.set_mass(s.mass(mpu) + m, mpu);
                self.set_slot(i, s);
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
        let i = self.peek().find(id).expect("taking a substance the cell does not hold");
        let mut s = self.slot(i);
        let before = s.amount;
        let have = s.mass(mpu);
        assert!(m <= have, "taking more than the slot holds");
        s.set_mass(have - m, mpu);
        self.set_slot(i, s);
        if s.is_empty() {
            self.settle(i, table);
        }
        s.amount - before
    }

    /// Adds whole units of `id` (transport).
    pub(crate) fn put_units(&mut self, table: &Compiled, id: SubstanceId, units: i64) {
        if units == 0 {
            return;
        }
        match self.place(id, table) {
            Ok(i) => {
                let n = self.block.n as usize;
                if i < n {
                    self.block.amount[i] += units;
                } else {
                    self.ext.as_mut().unwrap().slots[i - n].amount += units;
                }
            }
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
        let n = self.block.n as usize;
        let a = if i < n {
            &mut self.block.amount[i]
        } else {
            &mut self.ext.as_mut().unwrap().slots[i - n].amount
        };
        debug_assert!(units <= *a);
        *a -= units;
    }

    /// Settles emptied slots (removed, kept as ghosts, or evicted).
    pub(crate) fn compact(&mut self, table: &Compiled) {
        let mut i = 0;
        while i < self.len() {
            let n = self.len();
            if self.slot(i).is_empty() {
                self.settle(i, table);
            }
            if self.len() == n {
                i += 1;
            }
        }
    }

    /// Sets the carried remainder of process `p`.
    pub(crate) fn set_rem(&mut self, p: u16, v: u64) {
        if v == 0 {
            if let Some(e) = self.ext.as_mut() {
                e.rems.retain(|r| r.0 != p);
            }
            self.trim_ext();
            return;
        }
        let e = self.ext.get_or_insert_with(Default::default);
        match e.rems.binary_search_by_key(&p, |r| r.0) {
            Ok(i) => e.rems[i].1 = v,
            Err(i) => e.rems.insert(i, (p, v)),
        }
    }

    /// Keeps only the process remainders `keep` accepts.
    pub(crate) fn retain_rems(&mut self, keep: impl Fn(u16) -> bool) {
        if let Some(e) = self.ext.as_mut() {
            e.rems.retain(|r| keep(r.0));
        }
        self.trim_ext();
    }

    // ---- sources and heat (gameplay calls, FluidSource) ----

    /// Adds `m` quanta of `id` at temperature `t_mk`: its sensible energy
    /// `floor(m c T / 10^6)` comes with it. Returns what was booked;
    /// `.1` is the change in whole units.
    pub fn add_mass(&mut self, table: &Compiled, id: SubstanceId, m: u128, t_mk: u32) -> (Booked, i64) {
        let sub = table.get(id);
        let e = mul_div(m * u128::from(sub.heat_capacity), u128::from(t_mk), 1_000_000).0;
        let units = self.put(table, id, m);
        *self.energy += e;
        let booked = Booked {
            mass: m as i128,
            energy: e as i128 + m as i128 * i128::from(sub.energy),
        };
        (booked, units)
    }

    /// Removes up to `m` quanta of `id` with their share of the sensible
    /// energy (`floor(E x removed heat capacity / heat capacity)`).
    pub fn remove_mass(&mut self, table: &Compiled, id: SubstanceId, m: u128) -> (Booked, i64) {
        let m = m.min(self.peek().mass_of(table, id));
        if m == 0 {
            return (Booked::default(), 0);
        }
        let sub = table.get(id);
        let hc = self.peek().heat_capacity(table);
        let e = mul_div(*self.energy, m * u128::from(sub.heat_capacity), hc).0;
        let units = self.take(table, id, m);
        *self.energy -= e;
        let booked = Booked {
            mass: -(m as i128),
            energy: -(e as i128) - m as i128 * i128::from(sub.energy),
        };
        (booked, units)
    }

    /// Adds `de` energy quanta (negative removes, down to zero sensible
    /// energy). Returns what was booked.
    pub fn add_energy(&mut self, de: i128) -> Booked {
        let before = *self.energy as i128;
        let after = (before + de).max(0);
        *self.energy = after as u128;
        Booked {
            mass: 0,
            energy: after - before,
        }
    }

    /// Holds the cell at `t_mk` (a boundary temperature): its energy
    /// becomes `floor(heat_capacity x T / 10^6)`. Returns what was booked.
    pub fn set_temperature(&mut self, table: &Compiled, t_mk: u32) -> Booked {
        let e = mul_div(self.peek().heat_capacity(table), u128::from(t_mk), 1_000_000).0;
        let d = e as i128 - *self.energy as i128;
        *self.energy = e;
        Booked { mass: 0, energy: d }
    }
}

/// One mixed cell held on its own: the exchange form between classes and
/// the form tests and sources build. It is storage only; every operation
/// runs on its [`View`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Cell {
    block: SlotBlock,
    /// Sensible energy, in energy quanta (2^-18 mJ). Never negative.
    pub energy: u128,
    lambda: Vec<i64>,
    ext: Option<Box<Ext>>,
}

impl Cell {
    pub fn new() -> Self {
        Self::default()
    }

    /// The cell's view, keeping the remainders for the links it has.
    pub fn view(&mut self) -> View<'_> {
        View {
            block: &mut self.block,
            energy: &mut self.energy,
            lambda: &mut self.lambda,
            ext: &mut self.ext,
            evicted: 0,
        }
    }

    /// The cell's view with remainders for `faces` links. A cell given a
    /// different number of links starts its remainders at zero.
    pub fn view_faces(&mut self, faces: usize) -> View<'_> {
        if self.lambda.len() != LAMBDA_ROWS * faces {
            self.lambda.clear();
            self.lambda.resize(LAMBDA_ROWS * faces, 0);
            if let Some(e) = self.ext.as_mut() {
                e.lambda.clear();
                e.lambda.resize(e.slots.len() * faces, 0);
            }
        }
        self.view()
    }

    pub fn peek(&self) -> Peek<'_> {
        Peek {
            block: &self.block,
            energy: self.energy,
            ext: self.ext.as_deref(),
        }
    }

    /// The carried remainders: inline rows and the energy row
    /// (`LAMBDA_ROWS x faces`), then the extension's rows.
    pub fn remainders(&self) -> impl Iterator<Item = i64> + '_ {
        self.lambda
            .iter()
            .copied()
            .chain(self.ext.iter().flat_map(|e| e.lambda.iter().copied()))
    }

    /// The remainder row of slot `i` (empty when the cell has no links).
    pub fn lambda_of(&self, i: usize) -> &[i64] {
        let w = self.lambda.len() / LAMBDA_ROWS;
        let n = self.block.n as usize;
        if i < n {
            &self.lambda[i * w..(i + 1) * w]
        } else {
            let j = i - n;
            &self.ext.as_ref().unwrap().lambda[j * w..(j + 1) * w]
        }
    }

    /// The energy remainder row.
    pub fn energy_lambda_of(&self) -> &[i64] {
        let w = self.lambda.len() / LAMBDA_ROWS;
        &self.lambda[INLINE_SLOTS * w..]
    }

    // Read-only shorthands through the peek.

    pub fn len(&self) -> usize {
        self.peek().len()
    }

    pub fn is_empty(&self) -> bool {
        self.peek().is_empty()
    }

    pub fn slot(&self, i: usize) -> Slot {
        self.peek().slot(i)
    }

    pub fn find(&self, id: SubstanceId) -> Result<usize, usize> {
        self.peek().find(id)
    }

    pub fn slots(&self) -> impl Iterator<Item = Slot> + '_ {
        self.peek().slots()
    }

    pub fn mass(&self, table: &Compiled) -> u128 {
        self.peek().mass(table)
    }

    pub fn mass_of(&self, table: &Compiled, id: SubstanceId) -> u128 {
        self.peek().mass_of(table, id)
    }

    pub fn units_of_phase(&self, table: &Compiled, phase: Phase) -> i64 {
        self.peek().units_of_phase(table, phase)
    }

    pub fn heat_capacity(&self, table: &Compiled) -> u128 {
        self.peek().heat_capacity(table)
    }

    pub fn temperature_mk(&self, table: &Compiled) -> Option<u64> {
        self.peek().temperature_mk(table)
    }

    pub fn total_energy(&self, table: &Compiled) -> i128 {
        self.peek().total_energy(table)
    }

    // Mutating shorthands through the view.

    pub fn add_mass(&mut self, table: &Compiled, id: SubstanceId, m: u128, t_mk: u32) -> (Booked, i64) {
        self.view().add_mass(table, id, m, t_mk)
    }

    pub fn remove_mass(&mut self, table: &Compiled, id: SubstanceId, m: u128) -> (Booked, i64) {
        self.view().remove_mass(table, id, m)
    }

    pub fn add_energy(&mut self, de: i128) -> Booked {
        self.view().add_energy(de)
    }

    pub fn set_temperature(&mut self, table: &Compiled, t_mk: u32) -> Booked {
        self.view().set_temperature(table, t_mk)
    }

    /// Whole units of `id` into a cell with no links (class changes; no
    /// energy).
    pub(crate) fn put_whole(&mut self, id: SubstanceId, units: i64) {
        debug_assert!(self.lambda.is_empty() && self.is_empty());
        if units != 0 {
            self.block.set(
                0,
                Slot {
                    id,
                    frac: 0,
                    amount: units,
                },
            );
            self.block.n = 1;
        }
    }

    pub(crate) fn into_parts(self) -> (SlotBlock, u128, Vec<i64>, Option<Box<Ext>>) {
        (self.block, self.energy, self.lambda, self.ext)
    }

    pub(crate) fn from_parts(block: SlotBlock, energy: u128, lambda: Vec<i64>, ext: Option<Box<Ext>>) -> Self {
        Self {
            block,
            energy,
            lambda,
            ext,
        }
    }

    /// Whether the extension is allocated (slots past four, or process
    /// remainders).
    pub fn has_ext(&self) -> bool {
        self.ext.is_some()
    }
}

/// A tile at one temperature with one substance (SUBSTANCES.md 4.4): no
/// per-segment state at all. Every unit holds `eps` energy quanta of
/// sensible heat, so a segment's energy is its amount times it, exactly,
/// and transport moves nothing but the kernel's amount.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Uniform {
    pub substance: SubstanceId,
    /// Sensible energy per unit (energy quanta).
    pub eps: u64,
}

impl Uniform {
    /// The uniform state of `id` at `t_mk`: `unit_heat x T / 10^6` energy
    /// quanta a unit, rounded to nearest.
    pub fn at(table: &Compiled, id: SubstanceId, t_mk: u32) -> Self {
        let uh = table.get(id).unit_heat();
        let eps = (U256::mul(uh, u128::from(t_mk)).plus(U256::from_u128(500_000)))
            .div_rem(1_000_000)
            .0;
        Self {
            substance: id,
            eps: u64::try_from(eps).expect("energy per unit beyond 64 bits"),
        }
    }

    /// Temperature in mK, rounded down.
    pub fn temperature_mk(&self, table: &Compiled) -> u64 {
        mul_div(u128::from(self.eps), 1_000_000, table.get(self.substance).unit_heat()).0 as u64
    }

    /// The explicit cell a segment of `amount` units becomes: the same
    /// mass and the same energy, exactly.
    pub fn cell(&self, amount: i64) -> Cell {
        let mut c = Cell::new();
        c.put_whole(self.substance, amount);
        c.energy = amount as u128 * u128::from(self.eps);
        c
    }

    /// Mass and total energy of a segment of `amount` units, for the
    /// ledgers, without expanding it.
    pub fn ledger(&self, table: &Compiled, amount: i64) -> (u128, i128) {
        let sub = table.get(self.substance);
        let m = amount as u128 * u128::from(sub.mass_per_unit);
        (
            m,
            (amount as u128 * u128::from(self.eps)) as i128 + m as i128 * i128::from(sub.energy),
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
