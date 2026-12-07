//! The substance table (SUBSTANCES.md sections 2, 3 and 8): a project's
//! substances, transitions and reactions, authored in integer SI sub-units,
//! validated and compiled once. No code names a substance: every row is data.

use std::collections::HashMap;

/// One mass quantum is 2^-18 g (3.81 ug). A liquid's amount unit is
/// 2^-18 m^3, so its mass per unit is its density in g/m^3.
pub const MASS_QUANTUM_SHIFT: u32 = 18;
/// Rates are authored in parts per 2^24 a second.
pub const RATE_SHIFT: u32 = 24;
/// Fastest rate: one e-fold a tick (60 a second): `60 x 2^24`.
pub const MAX_RATE: u32 = 60 << RATE_SHIFT;
/// Hottest authored temperature, mK: 2^23 mK = 8389 K (SUBSTANCES.md 2.4).
pub const MAX_TEMPERATURE_MK: u32 = 1 << 23;
/// Largest specific energy content, J/kg: 2^28 = 2.7e8 (above every
/// chemical fuel; hydrogen is 1.42e8).
pub const MAX_ENERGY_J_KG: i64 = 1 << 28;
/// Mass per unit times heat capacity stays under 2^43, twice water's
/// (4.18e12), so a base unit at the hottest temperature holds under
/// `2^43 x 2^23 / 10^6` = 2^46.1 energy quanta and a segment's energy per
/// level unit (`eps`, SUBSTANCES.md 3) is under 2^30.1.
pub const MAX_UNIT_HEAT: u128 = 1 << 43;
/// Distinct tags a table may intern: a cell's tag set is one `u128`.
pub const MAX_TAGS: usize = 128;
/// Substances a table may hold: a slot names one by a `u16`.
pub const MAX_SUBSTANCES: usize = u16::MAX as usize;

/// A substance id: its index in the compiled table.
pub type SubstanceId = u16;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "lowercase")
)]
pub enum Phase {
    /// Occupies volume in a column: its amount unit is 2^-18 m^3.
    Liquid,
    /// Its amount unit is 2^-18 m^3 at the reference state (273.15 K,
    /// 101325 Pa), a partial volume, proportional to moles.
    Gas,
    /// Particles carried by a liquid or a gas; its amount counts mass only.
    Aerosol,
}

/// A rate, in parts per 2^24 a second (a first-order rate constant).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize), serde(transparent))]
pub struct Rate(pub u32);

#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
pub struct Decay {
    pub rate: Rate,
    /// The product, or `None`: the mass leaves the domain (a sink, booked).
    #[cfg_attr(feature = "serde", serde(default, skip_serializing_if = "Option::is_none"))]
    pub into: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
pub struct SubstanceRow {
    pub name: String,
    pub phase: Phase,
    /// g/m^3: a liquid's density; a gas's density at the reference state;
    /// an aerosol's particle material (for settling, later phases).
    pub density_g_m3: u32,
    /// Aerosols only: mass quanta per amount unit (liquids and gases: 0,
    /// their unit's mass is their density).
    #[cfg_attr(feature = "serde", serde(default, skip_serializing_if = "is_zero"))]
    pub aerosol_unit_quanta: u32,
    /// Friction class for the column solver: a Chezy coefficient, m^(1/2)/s.
    pub chezy: u32,
    /// Diffusion (mixing) coefficient, mm^2/s.
    pub diffusion_mm2_s: u32,
    /// Specific heat capacity, mJ/(kg K).
    pub heat_capacity_mj_kg_k: u32,
    /// Specific energy content at 0 K, J/kg (latent and chemical energy).
    /// Transition and reaction energies are differences of these.
    pub energy_j_kg: i64,
    #[cfg_attr(feature = "serde", serde(default, skip_serializing_if = "Option::is_none"))]
    pub decay: Option<Decay>,
    /// Presenter data, carried and not interpreted here.
    #[cfg_attr(feature = "serde", serde(default, skip_serializing_if = "Vec::is_empty"))]
    pub optics: Vec<u8>,
    #[cfg_attr(feature = "serde", serde(default, skip_serializing_if = "Vec::is_empty"))]
    pub tags: Vec<String>,
}

/// Serialisation leaves out a zero aerosol unit (every row that is not an
/// aerosol); reading defaults it to zero.
#[cfg(feature = "serde")]
fn is_zero(value: &u32) -> bool {
    *value == 0
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "lowercase")
)]
pub enum When {
    /// Runs while the cell is hotter than this, mK.
    Above(u32),
    /// Runs while the cell is colder than this, mK.
    Below(u32),
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
pub struct TransitionRow {
    pub name: String,
    pub from: String,
    pub to: String,
    pub when: When,
    /// A kinetic cap (first order in `from`); `None`: only the energy the
    /// cell has past the threshold limits it.
    #[cfg_attr(feature = "serde", serde(default, skip_serializing_if = "Option::is_none"))]
    pub rate: Option<Rate>,
    /// Optional check: the latent heat at the threshold, J/kg, that the
    /// substances' energies must give to within 1 J/kg.
    #[cfg_attr(feature = "serde", serde(default, skip_serializing_if = "Option::is_none"))]
    pub latent_j_kg: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
pub struct ReactionRow {
    pub name: String,
    /// (substance, mass parts) consumed per extent.
    pub reactants: Vec<(String, u32)>,
    /// (substance, mass parts) produced per extent.
    pub products: Vec<(String, u32)>,
    /// First order in the first reactant.
    pub rate: Rate,
    /// Runs only at or above this temperature, mK.
    #[cfg_attr(feature = "serde", serde(default, skip_serializing_if = "Option::is_none"))]
    pub min_temperature_mk: Option<u32>,
    /// Runs only where a substance with this tag is present.
    #[cfg_attr(feature = "serde", serde(default, skip_serializing_if = "Option::is_none"))]
    pub requires_tag: Option<String>,
    /// Optional check: heat released per kg of reactants, J/kg (exact).
    #[cfg_attr(feature = "serde", serde(default, skip_serializing_if = "Option::is_none"))]
    pub energy_j_kg: Option<i64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
pub struct Table {
    #[cfg_attr(feature = "serde", serde(default, skip_serializing_if = "Vec::is_empty"))]
    pub substances: Vec<SubstanceRow>,
    #[cfg_attr(feature = "serde", serde(default, skip_serializing_if = "Vec::is_empty"))]
    pub transitions: Vec<TransitionRow>,
    #[cfg_attr(feature = "serde", serde(default, skip_serializing_if = "Vec::is_empty"))]
    pub reactions: Vec<ReactionRow>,
}

/// A row of a [`Table`], by kind and position in its list.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RowRef {
    /// `substances[i]`.
    Substance(usize),
    /// The decay of `substances[i]`.
    Decay(usize),
    /// `transitions[i]`.
    Transition(usize),
    /// `reactions[i]`.
    Reaction(usize),
    /// A limit of the whole table (tags, substances, processes).
    Table,
}

/// A refused row: which rows and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TableError {
    /// Every row the error is about, in table order: one row for most
    /// errors, every row sharing the name for a duplicate name, every
    /// process row of a cycle.
    pub rows: Vec<RowRef>,
    /// The row as a person reads it (its name, `X (decay)`, `substance #i`
    /// for an unnamed substance, `table`).
    pub row: String,
    pub reason: String,
}

/// A compiled substance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Substance {
    pub name: String,
    pub phase: Phase,
    /// Mass quanta per amount unit.
    pub mass_per_unit: u64,
    /// mJ/(kg K): a quantum heated 1 K takes `heat_capacity / 1000`
    /// energy quanta.
    pub heat_capacity: u64,
    /// Energy quanta per mass quantum (= J/kg).
    pub energy: i64,
    pub chezy: u32,
    /// The friction factor `floor(2^40 g / C^2)` of `chezy`
    /// ([`crate::units::friction_factor`]); 0: frictionless.
    pub friction: u64,
    pub diffusion_mm2_s: u32,
    pub tags: u128,
    pub optics: Vec<u8>,
}

impl Substance {
    /// Heat capacity of one amount unit, in units of 10^-3 energy quanta a
    /// kelvin (the cell's `heat_capacity` unit).
    pub fn unit_heat(&self) -> u128 {
        u128::from(self.mass_per_unit) * u128::from(self.heat_capacity)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Condition {
    Above(u32),
    Below(u32),
    Always,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProcessKind {
    /// Mass of `from` becomes `to` (or leaves, when `to` is `None`).
    Transition {
        from: SubstanceId,
        to: Option<SubstanceId>,
        when: Condition,
        rate: Option<u32>,
        /// `10^6 (h_to - h_from) + (c_to - c_from) T`: a quantum's latent
        /// heat at the threshold in micro energy quanta (0 for `Always`).
        latent_micro: i128,
    },
    Reaction {
        reactants: Vec<(SubstanceId, u64)>,
        products: Vec<(SubstanceId, u64)>,
        rate: u32,
        min_temperature_mk: Option<u32>,
        requires_tags: u128,
        /// Energy quanta released per extent (negative: absorbed).
        release: i128,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Process {
    pub name: String,
    pub kind: ProcessKind,
}

impl Process {
    /// The substance whose presence makes the process worth evaluating.
    pub fn key(&self) -> SubstanceId {
        match &self.kind {
            ProcessKind::Transition { from, .. } => *from,
            ProcessKind::Reaction { reactants, .. } => reactants[0].0,
        }
    }
}

/// A validated table. Process order is priority within a cell: decays (in
/// substance order), then transitions, then reactions, each in row order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Compiled {
    pub substances: Vec<Substance>,
    pub processes: Vec<Process>,
    /// Per substance, the processes keyed on it, ascending.
    pub keyed: Vec<Vec<u16>>,
    pub tags: Vec<String>,
}

impl Compiled {
    pub fn id(&self, name: &str) -> Option<SubstanceId> {
        self.substances
            .iter()
            .position(|s| s.name == name)
            .map(|i| i as SubstanceId)
    }

    pub fn tag(&self, name: &str) -> Option<u32> {
        self.tags.iter().position(|t| t == name).map(|i| i as u32)
    }

    pub fn get(&self, id: SubstanceId) -> &Substance {
        &self.substances[id as usize]
    }
}

fn err(at: RowRef, row: &str, reason: impl Into<String>) -> TableError {
    TableError {
        rows: vec![at],
        row: row.to_string(),
        reason: reason.into(),
    }
}

fn check_rate(at: RowRef, row: &str, r: Rate, errors: &mut Vec<TableError>) {
    if r.0 == 0 {
        errors.push(err(at, row, "rate is zero"));
    } else if r.0 > MAX_RATE {
        errors.push(err(
            at,
            row,
            format!("rate {} is faster than one e-fold a tick ({MAX_RATE})", r.0),
        ));
    }
}

impl Table {
    /// Validates and compiles. Every refused row is reported with its reason.
    pub fn compile(&self) -> Result<Compiled, Vec<TableError>> {
        let mut errors = Vec::new();
        let mut names: HashMap<&str, SubstanceId> = HashMap::new();
        if self.substances.len() > MAX_SUBSTANCES {
            errors.push(err(
                RowRef::Table,
                "table",
                format!("more than {MAX_SUBSTANCES} substances"),
            ));
        }
        let mut tags: Vec<String> = Vec::new();
        let mut substances = Vec::new();
        // Each name's rows, for one duplicate error a name naming them all.
        let mut sharing: HashMap<&str, Vec<RowRef>> = HashMap::new();
        for (i, s) in self.substances.iter().enumerate() {
            let row = s.name.as_str();
            let at = RowRef::Substance(i);
            if row.is_empty() {
                errors.push(err(at, &format!("substance #{i}"), "empty name"));
            } else {
                sharing.entry(row).or_default().push(at);
                names.entry(row).or_insert(i as SubstanceId);
            }
            if s.density_g_m3 == 0 {
                errors.push(err(at, row, "density is zero"));
            }
            if s.heat_capacity_mj_kg_k == 0 {
                errors.push(err(at, row, "heat capacity is zero: temperature would be undefined"));
            }
            let mpu = match s.phase {
                Phase::Liquid | Phase::Gas => {
                    if s.aerosol_unit_quanta != 0 {
                        errors.push(err(
                            at,
                            row,
                            "only an aerosol sets its unit; a liquid's or gas's unit is its density",
                        ));
                    }
                    u64::from(s.density_g_m3)
                }
                Phase::Aerosol => {
                    if s.aerosol_unit_quanta == 0 {
                        errors.push(err(at, row, "an aerosol needs a unit of at least one mass quantum"));
                    }
                    u64::from(s.aerosol_unit_quanta)
                }
            };
            if u128::from(mpu) * u128::from(s.heat_capacity_mj_kg_k) >= MAX_UNIT_HEAT {
                errors.push(err(at, row, "mass per unit times heat capacity reaches 2^43"));
            }
            if s.energy_j_kg.abs() > MAX_ENERGY_J_KG {
                errors.push(err(at, row, format!("energy content beyond +-{MAX_ENERGY_J_KG} J/kg")));
            }
            let mut mask = 0u128;
            for t in &s.tags {
                let bit = match tags.iter().position(|x| x == t) {
                    Some(b) => b,
                    None => {
                        tags.push(t.clone());
                        tags.len() - 1
                    }
                };
                if bit < MAX_TAGS {
                    mask |= 1u128 << bit;
                }
            }
            substances.push(Substance {
                name: s.name.clone(),
                phase: s.phase,
                mass_per_unit: mpu,
                heat_capacity: u64::from(s.heat_capacity_mj_kg_k),
                energy: s.energy_j_kg,
                chezy: s.chezy,
                friction: crate::units::friction_factor(s.chezy),
                diffusion_mm2_s: s.diffusion_mm2_s,
                tags: mask,
                optics: s.optics.clone(),
            });
        }
        for (i, s) in self.substances.iter().enumerate() {
            if let Some(rows) = sharing.get(s.name.as_str())
                && rows.len() > 1
                && rows[0] == RowRef::Substance(i)
            {
                errors.push(TableError {
                    rows: rows.clone(),
                    row: s.name.clone(),
                    reason: "duplicate substance name".into(),
                });
            }
        }
        if tags.len() > MAX_TAGS {
            errors.push(err(
                RowRef::Table,
                "table",
                format!("{} distinct tags; at most {MAX_TAGS}", tags.len()),
            ));
        }
        let lookup = |at: RowRef, row: &str, name: &str, errors: &mut Vec<TableError>| -> Option<SubstanceId> {
            let id = names.get(name).copied();
            if id.is_none() {
                errors.push(err(at, row, format!("unknown substance '{name}'")));
            }
            id
        };

        let mut processes = Vec::new();
        // The row each process was compiled from.
        let mut process_rows: Vec<RowRef> = Vec::new();
        // Decays.
        for (i, s) in self.substances.iter().enumerate() {
            let Some(d) = &s.decay else { continue };
            let row = format!("{} (decay)", s.name);
            let at = RowRef::Decay(i);
            check_rate(at, &row, d.rate, &mut errors);
            let to = match &d.into {
                None => None,
                Some(n) => {
                    let id = lookup(at, &row, n, &mut errors);
                    if id.is_some() && n == &s.name {
                        errors.push(err(at, &row, "decays into itself"));
                    }
                    id
                }
            };
            if let (Some(&from), true) = (names.get(s.name.as_str()), d.into.is_none() || to.is_some()) {
                process_rows.push(at);
                processes.push(Process {
                    name: row,
                    kind: ProcessKind::Transition {
                        from,
                        to,
                        when: Condition::Always,
                        rate: Some(d.rate.0),
                        latent_micro: 0,
                    },
                });
            }
        }
        // Transitions.
        for (i, t) in self.transitions.iter().enumerate() {
            let row = t.name.as_str();
            let at = RowRef::Transition(i);
            let from = lookup(at, row, &t.from, &mut errors);
            let to = lookup(at, row, &t.to, &mut errors);
            if let Some(r) = t.rate {
                check_rate(at, row, r, &mut errors);
            }
            let th = match t.when {
                When::Above(x) | When::Below(x) => x,
            };
            if th > MAX_TEMPERATURE_MK {
                errors.push(err(at, row, format!("threshold {th} mK beyond {MAX_TEMPERATURE_MK}")));
            }
            let (Some(from), Some(to)) = (from, to) else { continue };
            if from == to {
                errors.push(err(at, row, "a transition from a substance to itself"));
                continue;
            }
            let (sf, st) = (&substances[from as usize], &substances[to as usize]);
            let latent_micro = 1_000_000i128 * (i128::from(st.energy) - i128::from(sf.energy))
                + (i128::from(st.heat_capacity) - i128::from(sf.heat_capacity)) * i128::from(th);
            match t.when {
                When::Above(_) if latent_micro <= 0 => errors.push(err(
                    at,
                    row,
                    "runs without energy: above its threshold it releases heat, which keeps it running",
                )),
                When::Below(_) if latent_micro >= 0 => errors.push(err(
                    at,
                    row,
                    "runs without energy: below its threshold it takes heat, which keeps it running",
                )),
                _ => {}
            }
            if let Some(l) = t.latent_j_kg
                && (1_000_000 * i128::from(l) - latent_micro).abs() >= 1_000_000
            {
                errors.push(err(
                    at,
                    row,
                    format!(
                        "latent heat {l} J/kg disagrees with the substances' energies, which give {} uJ/kg",
                        latent_micro
                    ),
                ));
            }
            process_rows.push(at);
            processes.push(Process {
                name: t.name.clone(),
                kind: ProcessKind::Transition {
                    from,
                    to: Some(to),
                    when: match t.when {
                        When::Above(x) => Condition::Above(x),
                        When::Below(x) => Condition::Below(x),
                    },
                    rate: t.rate.map(|r| r.0),
                    latent_micro,
                },
            });
        }
        // Reactions.
        for (i, r) in self.reactions.iter().enumerate() {
            let row = r.name.as_str();
            let at = RowRef::Reaction(i);
            check_rate(at, row, r.rate, &mut errors);
            if r.reactants.is_empty() || r.products.is_empty() {
                errors.push(err(at, row, "a reaction needs reactants and products"));
                continue;
            }
            let side = |list: &[(String, u32)], errors: &mut Vec<TableError>| -> Option<Vec<(SubstanceId, u64)>> {
                let mut out: Vec<(SubstanceId, u64)> = Vec::new();
                let mut ok = true;
                for (n, nu) in list {
                    if *nu == 0 {
                        errors.push(err(at, row, format!("'{n}' has zero mass parts")));
                        ok = false;
                    }
                    match lookup(at, row, n, errors) {
                        Some(id) if out.iter().any(|(x, _)| *x == id) => {
                            errors.push(err(at, row, format!("'{n}' appears twice on one side")));
                            ok = false;
                        }
                        Some(id) => out.push((id, u64::from(*nu))),
                        None => ok = false,
                    }
                }
                ok.then_some(out)
            };
            let reac = side(&r.reactants, &mut errors);
            let prod = side(&r.products, &mut errors);
            let tag = match &r.requires_tag {
                None => Some(0u128),
                Some(t) => match tags.iter().position(|x| x == t) {
                    Some(b) if b < MAX_TAGS => Some(1u128 << b),
                    _ => {
                        errors.push(err(at, row, format!("unknown tag '{t}'")));
                        None
                    }
                },
            };
            if let Some(t) = r.min_temperature_mk
                && t > MAX_TEMPERATURE_MK
            {
                errors.push(err(at, row, format!("threshold {t} mK beyond {MAX_TEMPERATURE_MK}")));
            }
            let (Some(reac), Some(prod), Some(tag)) = (reac, prod, tag) else {
                continue;
            };
            let mr: u64 = reac.iter().map(|x| x.1).sum();
            let mp: u64 = prod.iter().map(|x| x.1).sum();
            if mr != mp {
                errors.push(err(
                    at,
                    row,
                    format!("mass does not balance: reactants {mr} parts, products {mp} parts"),
                ));
                continue;
            }
            let h = |l: &[(SubstanceId, u64)]| -> i128 {
                l.iter()
                    .map(|&(id, nu)| i128::from(nu) * i128::from(substances[id as usize].energy))
                    .sum()
            };
            let release = h(&reac) - h(&prod);
            if let Some(q) = r.energy_j_kg
                && i128::from(q) * i128::from(mr) != release
            {
                errors.push(err(
                    at,
                    row,
                    format!(
                        "releases {q} J/kg by its row but {release} energy quanta per {mr} parts by the substances' energies"
                    ),
                ));
            }
            process_rows.push(at);
            processes.push(Process {
                name: r.name.clone(),
                kind: ProcessKind::Reaction {
                    reactants: reac,
                    products: prod,
                    rate: r.rate.0,
                    min_temperature_mk: r.min_temperature_mk,
                    requires_tags: tag,
                    release,
                },
            });
        }
        if processes.len() > usize::from(u16::MAX) {
            errors.push(err(RowRef::Table, "table", "more than 65535 processes"));
        }
        if errors.is_empty() {
            find_cycles(&processes, &process_rows, &mut errors);
        }
        if !errors.is_empty() {
            return Err(errors);
        }
        let mut keyed = vec![Vec::new(); substances.len()];
        for (i, p) in processes.iter().enumerate() {
            keyed[p.key() as usize].push(i as u16);
        }
        Ok(Compiled {
            substances,
            processes,
            keyed,
            tags,
        })
    }
}

/// Refuses a set of processes that can all run at one temperature and lead
/// back to where they started: mass would cycle for ever without any
/// energy put in (SUBSTANCES.md 8.3). The active set is constant between
/// consecutive thresholds, so each threshold and each gap between them is
/// tested once. Tag conditions are taken as met (the conservative side).
/// `rows[i]` is the row process `i` was compiled from.
fn find_cycles(processes: &[Process], rows: &[RowRef], errors: &mut Vec<TableError>) {
    let mut ths: Vec<u32> = Vec::new();
    for p in processes {
        match &p.kind {
            ProcessKind::Transition { when, .. } => {
                if let Condition::Above(t) | Condition::Below(t) = when {
                    ths.push(*t);
                }
            }
            ProcessKind::Reaction { min_temperature_mk, .. } => ths.extend(min_temperature_mk),
        }
    }
    ths.sort_unstable();
    ths.dedup();
    // Test temperatures in 2x mK so gaps have an integer midpoint.
    let mut probes: Vec<u64> = vec![0];
    for (i, &t) in ths.iter().enumerate() {
        probes.push(2 * u64::from(t));
        let next = ths
            .get(i + 1)
            .map_or(2 * u64::from(t) + 2, |&n| u64::from(t) + u64::from(n));
        probes.push(next.max(2 * u64::from(t) + 1));
    }
    let n_sub = processes
        .iter()
        .flat_map(|p| match &p.kind {
            ProcessKind::Transition { from, to, .. } => vec![*from, to.unwrap_or(*from)],
            ProcessKind::Reaction {
                reactants, products, ..
            } => reactants.iter().chain(products).map(|x| x.0).collect(),
        })
        .max()
        .map_or(0, |m| m as usize + 1);
    let mut reported: Vec<Vec<usize>> = Vec::new();
    for t2 in probes {
        let active = |p: &Process| -> bool {
            match &p.kind {
                ProcessKind::Transition { when, .. } => match when {
                    Condition::Above(t) => t2 > 2 * u64::from(*t),
                    Condition::Below(t) => t2 < 2 * u64::from(*t),
                    Condition::Always => true,
                },
                ProcessKind::Reaction { min_temperature_mk, .. } => {
                    min_temperature_mk.is_none_or(|t| t2 >= 2 * u64::from(t))
                }
            }
        };
        // Edges substance -> substance, labelled by process.
        let mut adj: Vec<Vec<(usize, usize)>> = vec![Vec::new(); n_sub];
        for (pi, p) in processes.iter().enumerate() {
            if !active(p) {
                continue;
            }
            match &p.kind {
                ProcessKind::Transition { from, to: Some(to), .. } => adj[*from as usize].push((*to as usize, pi)),
                ProcessKind::Transition { .. } => {}
                ProcessKind::Reaction {
                    reactants, products, ..
                } => {
                    for r in reactants {
                        for q in products {
                            if r.0 != q.0 {
                                adj[r.0 as usize].push((q.0 as usize, pi));
                            }
                        }
                    }
                }
            }
        }
        if let Some(cycle) = cycle_in(&adj) {
            let mut key = cycle.clone();
            key.sort_unstable();
            if !reported.contains(&key) {
                let names: Vec<&str> = cycle.iter().map(|&i| processes[i].name.as_str()).collect();
                let mut at: Vec<RowRef> = cycle.iter().map(|&i| rows[i]).collect();
                at.sort_unstable();
                at.dedup();
                errors.push(TableError {
                    rows: at,
                    row: names[0].to_string(),
                    reason: format!(
                        "rows {} form a cycle that runs without energy at {} mK",
                        names.join(" -> "),
                        t2 / 2
                    ),
                });
                reported.push(key);
            }
        }
    }
}

/// A directed cycle, as the processes on its edges, if the graph has one.
fn cycle_in(adj: &[Vec<(usize, usize)>]) -> Option<Vec<usize>> {
    // Iterative DFS with colours; parent edge kept to rebuild the cycle.
    let n = adj.len();
    let mut colour = vec![0u8; n];
    let mut via: Vec<(usize, usize)> = vec![(usize::MAX, usize::MAX); n];
    for root in 0..n {
        if colour[root] != 0 {
            continue;
        }
        let mut stack: Vec<(usize, usize)> = vec![(root, 0)];
        colour[root] = 1;
        while let Some(&mut (u, ref mut next)) = stack.last_mut() {
            if *next < adj[u].len() {
                let (v, p) = adj[u][*next];
                *next += 1;
                if colour[v] == 1 {
                    // Back edge u -> v: the cycle is v .. u -> v.
                    let mut procs = vec![p];
                    let mut w = u;
                    while w != v {
                        let (prev, pp) = via[w];
                        procs.push(pp);
                        w = prev;
                    }
                    procs.reverse();
                    return Some(procs);
                }
                if colour[v] == 0 {
                    colour[v] = 1;
                    via[v] = (u, p);
                    stack.push((v, 0));
                }
            } else {
                colour[u] = 2;
                stack.pop();
            }
        }
    }
    None
}
