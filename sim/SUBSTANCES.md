# Substances and heat

This is the exact integer account of what a cell holds, in mass and in
energy, and the integer operations that move, convert and react it
(`fluids.md` sections 3.2 and 3.7, phase f1 step 1). The column kernel
(`KERNEL.md`) moves one volume `amount` per segment and knows nothing of what
the fluid is. This layer says what that volume is made of and how hot it is.

Modules: `src/substance.rs` (the table, validation, compile), `src/cell.rs`
(a cell's contents, views, sources, heat), `src/transport.rs` (moving
contents with the kernel's fluxes, diffusion), `src/tile.rs` (the storage
classes of a tile and the heat class's arithmetic), `src/round.rs` (rounding
with carried remainders), `src/process.rs` (transitions, decay, reactions),
`src/wide.rs` (256-bit intermediates, division by a reciprocal). Gates:
`tests/subst_gate*.rs`. Cost: `examples/substances_cost.rs`.

No code names a substance. The tests and the example build their own tables.

## 1. Requirements

| Requirement | Value | Where it bites |
|---|---|---|
| Finest cell | 0.25 m columns, 2^-18 m^3 amount unit (`UNITS.md`) | resolution of mass and energy |
| Coarsest column | level 17 (32.8 km), 11 km deep: 2^61.4 units | cell widths |
| Largest reservoirs | Earth's ocean 1.335e18 m^3; Earth's atmosphere 5.15e18 kg | ledger widths |
| Temperatures | cryogenic to lava (1500 K) and flame (3500 K) | temperature width |
| Tick | 1/60 s, `n` substeps a tick per level | rate units |
| Liquids keep unit heights | a liquid's amount is the kernel's volume | mass unit |
| Same bits everywhere | integer only, authored values exact | units of the table |
| Gameplay and designers | substances, transitions, reactions as rows; tags as bit tests | the table |
| Cost | follows occupied slots and changed cells, not the table or the world | the layout |

## 2. Units

### 2.1 Mass: the quantum `m_q = 2^-18 g` (3.81 ug)

Mass is the conserved quantity across substances. Volume cannot be: water
to vapour changes volume by a factor of 1,600.

Every substance's amount unit is an integer number of mass quanta, its
`mass_per_unit`:

| Phase | Amount unit | `mass_per_unit` |
|---|---|---|
| Liquid | 2^-18 m^3, the kernel's unit | its density in g/m^3 |
| Gas | 2^-18 m^3 at the reference state (273.15 K, 101325 Pa) | its reference density in g/m^3 |
| Aerosol | authored | `aerosol_unit_quanta` (at least 1) |

The liquid row follows from the kernel: 2^-18 m^3 of a liquid of density
`rho` g/m^3 weighs `rho x 2^-18` g, which is `rho` quanta. So the column
kernel keeps its unit heights for any liquid, and density is an integer
property of the row. A liquid of any density occupies the same volume per
unit, so mixed liquids in one segment add their units to the kernel's
amount.

The gas row is a choice, made for phase f5. A gas's amount is then a partial
volume at the reference state, which is proportional to moles (Avogadro). A
cell's pressure is `p_ref x (T / T_ref) x (sum of gas amounts) x 2^-18 m^3 /
V_cell`, one sum over slots with no molar mass. Its unit also keeps a coarse
atmosphere column in range: 10,330 kg/m^2 of air at 1292 g/m^3 is 8.0 km of
reference volume, which is under 2^62 units at level 17, the same bound the
kernel's liquid amounts have (gate 7).

An aerosol's mass is the quantity of interest, and its particle density
does not set a volume, so its unit is authored. A unit of 256 quanta (1 mg)
resolves smoke at 0.1 mg/m^3 in a 0.25 m cell (`0.0156 m^3`, 1.6 ug) only
through `frac` (below); a unit of 1 quantum resolves 3.8 ug.

Width: `density_g_m3` and `aerosol_unit_quanta` are `u32` (osmium is
2.26e7 g/m^3; the type holds 4.29e9). A slot's mass is
`amount (i64, < 2^63) x mass_per_unit (< 2^32) + frac`, under 2^95: `u128`.

### 2.2 Energy: the quantum `E_q = m_q x 1 J/kg = 2^-18 mJ` (3.81 nJ)

A cell holds its sensible (thermal) energy `E` as an integer count of
`E_q`. Temperature is a view of it, never state.

The quantum is chosen so that a specific energy in J/kg is a count of `E_q`
per mass quantum, exactly. An authored energy content `h` (J/kg) is then the
energy of one quantum of that substance with no rounding, and a transition's
or reaction's energy is a difference of integers.

Heat capacity is authored as `c` in mJ/(kg K). A cell's heat capacity is
`HC = sum(mass_i x c_i)` (quanta x mJ/(kg K)), an exact integer. Since one
quantum at 1 mJ/(kg K) heated by 1 K takes `10^-3 E_q`:

```
E = HC x T_mK / 10^6        T_mK = 10^6 E / HC  (rounded down: the view)
```

No heat capacity is rounded: `c` enters `HC` as authored.

| Option for `E_q` | Ledger of Earth's ocean at 300 K | Resolution | Authored values |
|---|---|---|---|
| `m_q x 1 mJ/(kg K) x 1 mK` (3.8e-15 J) | 2^138: does not fit `i128` | far finer than needed | exact |
| 1 uJ, or a power of two near it | 2^111 | a 0.25 m water cell: 4e-9 K | `h` per quantum rounded (1.05 J/kg steps) |
| **`m_q x 1 J/kg` (3.8e-9 J)** | **2^119** | **a water unit (3.8 g): 2.4e-7 K a quantum** | **`h` exact in J/kg, `c` exact** |

Width: the ledger is `i128`. The ocean's sensible energy at 300 K is 2^119
quanta (gate 7), 256 oceans of headroom. A cell's `E` is a `u128`: the
coarsest column at the hottest authored temperature holds 2^106.4.

### 2.3 Energy content `h` (J/kg, `i64`, `|h| <= 2^28`)

Each substance has an energy content per kg at 0 K: latent and chemical
energy. Latent heats and reaction heats are differences of these (2.5).
`2^28` J/kg = 2.7e8 J/kg is above every chemical fuel (hydrogen 1.42e8). The
bound keeps `mass x h` under 2^127 for an ocean of the most energetic
substance (gate 7).

### 2.4 Temperature: mK, authored `u32` under `2^23` (8389 K)

Thresholds and source temperatures are authored in mK. 2^23 mK covers
flames (oxyacetylene 3500 K) with room, and keeps `HC x T` of the coarsest
column under 2^127 (gate 7). The view returns `u64` mK, so a cell may be
hotter than any authored threshold.

### 2.5 Rates: parts per 2^24 a second (`u32`)

A first-order rate constant `k` is authored as `k x 2^24` per second. The
slowest is 6e-8 /s (an e-fold in 194 days), the fastest allowed is one
e-fold a tick, `60 x 2^24` (validation refuses faster: the explicit step
would overshoot). A level steps `S = 60 n` times a second, so one step's
progress is `mass x k_q / (2^24 S)`, an exact rational, computed with its
remainder (section 6.3).

### 2.6 Other row values

| Field | Unit | Why |
|---|---|---|
| `chezy` | m^(1/2)/s | the column kernel's friction class (`LevelConsts`) |
| `diffusion_mm2_s` | mm^2/s, `u32` | 1 mm^2/s resolves turbulent mixing (0.01 to 1 m^2/s); molecular diffusion in liquids (1e-3 mm^2/s) rounds to none, which at 0.25 m cells it is (a 6e7 s crossing) |
| `optics` | opaque bytes | carried for presenters, not interpreted, no float |
| `tags` | names, interned | a cell's tag set is one `u128`: "anything `toxic` here" is a bit test |

## 3. Widths and intermediate products

| Quantity | Type | Bound | Gate |
|---|---|---|---|
| Slot amount | `i64` | the kernel's (< 2^62 per segment) | |
| Slot `frac` | `u32` | `< mass_per_unit < 2^32` | 1 |
| Slot mass | `u128` | `< 2^95` | 7 |
| `mass_per_unit x c` | validated | `< 2^60` | 6 |
| A slot's heat capacity | `u128` | `< 2^62 x 2^60 = 2^122`; a cell's sum fits for 64 slots | 7 |
| Cell energy `E` | `u128` | coarsest column at 8389 K: 2^106.4 | 7 |
| `10^6 E` against `HC x T` | `U256` | exact comparison, any operands | |
| Energy split `E x hc_l / HC` | `U256` product; a word-by-word reciprocal division when `HC < 2^64` (or, with one heat a unit in the cell, the units), else Knuth's algorithm D | quotient `<= E` | 3 |
| Carried remainder, mixed class | `i64`, Q48 | `|lambda| < 2` units, so `< 2^50` | 3 |
| Carried remainder, heat class | `i32`, Q30 | `|lambda| < 2` quanta, so `< 2^31` | 8 |
| Heat class `eps` (energy a unit) | `u64` | `unit_heat x T / 10^6 < 2^60 x 2^23 / 10^6 < 2^64` | 8 |
| Heat class `rho` (energy over `V eps`) | `u32` or `u64` | `rho < V` base units (see 4.5) | 8 |
| Rate progress `mass x k_q + rem` | `u128` | `< 2^95 x 2^30 + 2^62 < 2^127` | 7 |
| Reaction energy `extent x release` | `i128` | `<= mass x |h| < 2^123` | 7 |
| Mass ledger | `i128` | ocean 2^99 | 7 |
| Energy ledger | `i128` | ocean sensible 2^119, content `< 2^127` | 7 |

Every wide path computes the same exact quotient as the narrow one, so the
result does not depend on which path ran (`wide.rs`, unit-tested against
`u128` where both apply and against `q d + r = n, r < d` where they do not).
Division by a value that is fixed for a segment's step (its units `V`, its
heat capacity) uses a reciprocal (Moller and Granlund 2011, `wide::Recip`):
a table lookup and three Newton steps to build (about 9 ns), two
multiplications and at most two corrections a quotient (about 3 ns), no
division instruction, exact.

## 4. A cell's state

### 4.1 Slots

A slot is `{ id: u16, frac: u32, amount: i64 }`, 16 bytes. Its mass is
`amount x mass_per_unit + frac` quanta, exactly, with `0 <= frac <
mass_per_unit`. `amount` is what transport moves (whole units, as the kernel
moves them). `frac` is the part of a unit that conversions leave: a
transition between liquids of different densities, or a reaction's product,
gives a mass that need not divide into whole units. It stays in the cell,
bounded below one unit a slot. It is mass: the ledgers count it.

A liquid slot's `frac` holds mass without volume: under one unit (3.8 mL)
a substance. When it reaches a unit, the unit joins `amount`, and the
process step reports the change in volume (`Effect::carrier_delta`) for the
kernel's amount.

### 4.2 A segment's mixed state

```
SlotBlock { amount: [i64; 4], frac: [u32; 4], id: [u16; 4], n: u8 }   64 bytes, align 64
energy: u128                                                          16 bytes
lambda: [i64; 5 x links]   carried remainders, Q48 (6.1)              8 x 5 x links bytes
ext: Option<Box<Ext>>      a fifth slot onward, and process rems       8 bytes
Ext { slots: Vec<Slot>, lambda: Vec<i64>, rems: Vec<(u16, u64)> }      heap, when used
```

The four inline slots are one 64-byte line, laid out by field. The
remainder rows are one a slot (four inline) and one for the energy. A slot
in `ext` keeps its row in `ext.lambda`.

Slots are kept ascending by substance id, so the slots' layout is a function
of the cell's contents and the remainders it carries.

**Slot count: four inline.** They cover the mixes the design names: air,
vapour, cloud water and rain in an atmosphere layer; air, fuel, smoke and
steam in a burning room; water and two tracers in a river.

**A fifth substance** spills into `ext.slots`: widening, exact, paid only
by the cell that needs it. No rule merges or drops a substance, so no mass
is lost or invented when one more arrives.

**Ghost rows.** A slot emptied by transport whose remainder row is not zero
stays as a slot with no mass (a ghost), so the debt or credit of its
rounding survives until the substance comes back (6.1). Ghosts are not
contents: `tags`, `composition`, the ledgers and the class tests ignore
them. A ghost gives way when a slot is needed (`View::place`) or before a
class change (`View::drop_ghosts`): its row is added to the row of the
largest slot of the same phase, so the cell's total remainder is kept, and
the eviction is counted (`View::evicted`, `SplitScratch::evicted`, the
return of `receive`, `Effect::evicted`). Gate 1 (seven substances through
four inline slots) evicts 239 rows in 6000 operations; the dilute gate
evicts none.

**The arithmetic sees one form.** `View` is a segment's slots, energy,
remainders and extension, borrowed from wherever they are stored. Every
operation (`split_outflow`, `receive`, `react`, the sources) takes a
`View`. `Cell` owns the same fields and is the exchange form: class
changes, tests, a cell built by gameplay. `Cell::view()` is the only way it
computes, so there is no second arithmetic path. `Peek` is the read-only
form (temperature, composition, tags).

### 4.3 Global ids instead of a tile palette

The direction asked for a tile palette mapping slots to table rows, as
voxel pages map materials.

| Option | Bytes for the id | Overflow | Transport between tiles |
|---|---|---|---|
| Tile palette, 4-bit index (16 a tile) | 0.5 a slot | a 17th substance in a tile needs a re-layout or a refusal | packets remapped at every tile edge |
| Tile palette, 8-bit index | 1 a slot | 256th substance in a 1024-cell tile (up to 4096 slots) | remapped |
| **Global `u16` id** | **2 a slot** | **none: 65535 substances a table** | **none** |

A voxel page stores only the material id per voxel, so a palette shrinks its
payload by 4x. Here a slot's payload is 14 bytes; a palette would save one or
1.5 bytes of 16 (under 10 %), and add an overflow class and a remap at every
tile edge. The palette's other use, per-tile constants, is served by the
compiled table (`Compiled::get`, an indexed array). So slots hold global ids.

### 4.4 Storage classes

A tile holds its segments in one of three classes, as arrays (`tile.rs`).
The kernel calls the same functions for the dense layout's positional
neighbours and for general links (8).

| Class | Per segment | Bytes a segment, four links | Transport arithmetic |
|---|---|---|---|
| Uniform: one substance, one energy a unit | nothing | 0 | none: the kernel's amount is the state |
| Heat: one substance, energy varying | `eps: u64`, `rho: u32` or `u64`, `lambda: [i32; links]` | 28 (`rho: u32`), 32 (`rho: u64`) | `heat_split`, `heat_apply` (4.5) |
| Mixed: several substances | `SlotBlock`, `energy: u128`, `lambda: [i64; 5 x links]`, ext pointer | 248, plus the extension when used | `split_outflow`, `receive`, `react` on a `View` (6.1) |

**Uniform.** `Uniform { substance, eps }`: every segment holds `V` units of
one substance with energy exactly `V x eps` (`eps` in energy quanta a
unit, `Uniform::at` rounds `unit_heat x T / 10^6` to nearest once). Moving
amount between two segments moves exactly the mass and energy that go with
it. A face leaving the tile is `Uniform::face(units)`: a heat face at the
tile's `eps`.

### 4.5 The heat class

A segment holding `V` base units has energy `V x eps + rho` with
`0 <= rho < V`: an energy a unit and what is over. This is exact for any
energy (a division at the class change, none on the step).

**Phase 1, `heat_split(eps, rho, V, fluxes, lambda, out, sc)`.** Link `l`
sends `F_l` units at the sender's `eps` and `extra_l` quanta of `rho`.
`extra_l` is the carried rounding (6.1) of the exact share
`rho F_l / V` plus `lambda_l` (Q30). The segment keeps `rho - sum extra`.
A face carries `{units, eps, extra}`, so phase 2 reads no neighbour state.

- `rho = 0` (a segment at one temperature with nothing over): every share
  is zero, nothing is rounded, and the faces are written from the fluxes.
- `V < 2^32` and at most eight links: one reciprocal of `V` (about 9 ns),
  each share `rho P_l / V` (cumulative `P`) one reciprocal step in Q30
  (`i64`), cumulative floors (6.1).
- Otherwise the general row rounding in `Fine` values.

**Phase 2, `heat_apply(eps, rho, V', sent, received)`.** The new energy
is `V eps + rho - sum sent + sum received` and the new units `V'`:

```
num = rho - sum extra_sent + sum F_in (eps_in - eps) + sum extra_in
energy = V' eps + num
```

If `0 <= num < V'` (every arrival at the segment's own `eps`, as in a tile
at one temperature), `rho = num` and nothing is divided. Otherwise
`eps += floor(num / V')`, `rho = num mod V'`: one 64-bit division (`i128`
only when `num` does not fit `i64`). An emptied segment (`V' = 0`) keeps
its energy in `rho`, as a mixed cell keeps energy with no mass.

**Widths.** `rho < V` in base units. At level `L` the kernel counts a
segment as `V_L` level units (`i32`, one level unit is `4^L` base units)
plus a remainder under `4^L` base units, so `V < 2^31 x 4^L + 4^L`. `rho`
fits `u32` at level 0 always, and at level `L >= 1` only while
`V_L < 2^(32 - 2L)`; a tile whose deepest segment passes that uses
`rho: u64`. The narrow split path is chosen per segment by value (`V <
2^32`), so the results never depend on the width.

**Level units do not help the heat class.** The kernel's fluxes at level
`L` are multiples of `4^L` base units, but the segment's own units are
`V_L 4^L + rem` and `rem` is part of the fully mixed segment: it holds
energy at the same `eps`. The shares `rho F 4^L / (V_L 4^L + rem)` have no
common factor unless `rem = 0`. Counting the heat state in level units
would make `rem` a pocket that does not mix, a second state with its own
energy, which no requirement asks for. What level units do give: a face's
`units` is `F 4^L`, so a face could carry `F` (`i32`) instead of `u64`,
4 bytes a face in the exchange buffer, not in the segment.

### 4.6 Class changes

All exact in mass and energy (gate 8, `class_changes_are_exact`):

| Change | When | How |
|---|---|---|
| Uniform to heat | a face of another `eps` arrives, a heat call | `HeatTile::from_uniform`: `eps` each, `rho = 0` |
| Heat to uniform | every `eps` equal, every `rho = 0` | `HeatTile::to_uniform` |
| Heat to mixed | another substance arrives, or a process could run (`HeatTile::needs_mixed`: a decay, a single-substance reaction, a transition whose threshold is passed, compared exactly) | `HeatTile::cell(i, V)`: the cell holds `V` units and energy `V eps + rho`; the energy remainders move from Q30 to Q48 exactly |
| Mixed to heat | the cell holds the tile's substance alone, whole units, no extension | `HeatTile::set_from_cell`: one division; the energy remainders keep their top 30 fraction bits (a carried remainder is bookkeeping of rounding, not energy; dropping its low bits moves no energy) |
| A face across a class edge | | `HeatFace::packet` and `HeatFace::from_packet`, exact |

`View::drop_ghosts` runs before a mixed segment is tested for the heat
class, so a ghost row does not keep a segment mixed.

## 5. The table

### 5.1 Rows

| Row | Fields |
|---|---|
| Substance | name, phase, density (g/m^3), aerosol unit, Chezy, diffusion, heat capacity (mJ/(kg K)), energy content (J/kg), decay (rate, product or none), optics, tags |
| Transition | name, from, to, `Above(T)` or `Below(T)` in mK, optional rate cap, optional latent heat (a check) |
| Reaction | name, reactants and products as (substance, mass parts), rate, optional minimum temperature, optional required tag, optional energy (a check) |

Reaction proportions are in mass parts, integers. A methane flame is `fuel
16, oxygen 64 -> carbon dioxide 44, steam 36`.

### 5.2 Energies are a state function

The direction had each transition and reaction row author its energy, with
validation rejecting a cycle that would run without energy.

| Option | A transition or reaction energy | Perpetual heat from a cycle |
|---|---|---|
| Each row authors its energy | as authored | possible: needs a consistency check over every cycle of the row graph, which for reactions (hyperedges) is a rational linear system |
| **Each substance authors its energy content `h`** | **derived: `sum nu h (reactants) - sum nu h (products)` per extent; latent heat at `T` is `(h_to - h_from) + (c_to - c_from) T`** | **impossible by construction: energy is a state function (Hess's law)** |

So energy content is a substance property, as standard enthalpies of
formation are in chemistry tables, and a designer writes "fuel holds
5e7 J/kg" once. A row may state the energy it expects (`latent_j_kg`,
`energy_j_kg`); validation refuses the row if the substances' energies
disagree (by 1 J/kg or more for a latent heat; exactly for a reaction).

The sample tables derive vapour's content from the latent heat at boiling:
`h_v = L - (c_v - c_l) T_b` = 2,257,000 + 2,176,000 x 373.15 / 1000 =
3,068,974 J/kg (rounded to the J/kg).

### 5.3 Validation

`Table::compile` refuses, naming the row and the reason (gate 6):

| Class | Reason given |
|---|---|
| A name that resolves to nothing | `unknown substance 'X'`, `unknown tag 'X'` |
| Duplicate or empty substance names | `duplicate substance name`, `empty name` |
| A reaction whose mass does not balance | `mass does not balance: reactants 80 parts, products 79 parts` |
| Zero mass parts, an empty side, a substance twice on one side | as named |
| A unit that breaks a ledger | zero density, zero heat capacity (temperature undefined), an aerosol without a unit, a liquid or gas with one, `mass_per_unit x c >= 2^60`, `|h| > 2^28` |
| A rate of zero or faster than one e-fold a tick | as named |
| A threshold above 2^23 mK | as named |
| A transition that runs without energy | `Above` must take heat at its threshold (`L > 0`), `Below` must give it (`L < 0`). Otherwise the transition heats or cools the cell further past its threshold and runs on with nothing put in |
| A cycle that runs without energy | a set of transitions, decays and reactions, all able to run at one temperature, that leads back to where it started: mass would cycle for ever. The active set is constant between consecutive thresholds, so each threshold and each gap is tested once, `O(rows x thresholds)`. Tag conditions are taken as met (the safe side). Example: boil above 373.15 K with condense below 380 K |
| A stated energy that disagrees | as in 5.2 |
| Over 128 distinct tags, 65535 substances or processes | as named |

Every error is reported at once, not only the first.

### 5.4 Compiled form

A process list in priority order: decays (substance order), transitions,
reactions (row order). For each substance, the processes keyed on it (a
transition's source, a reaction's first reactant). A cell's process step
looks up only the substances it holds, so its cost follows occupied slots,
not the table's size.

## 6. Operations

All are pure functions of their arguments. None keeps hidden state, so any
visiting order and any thread count give the same bits.

### 6.1 Transport

```rust
split_outflow(v: View, table, carrier: Phase, fluxes: &[i64], out: &mut [Packet], scratch)
receive(v: View, table, packet: &Packet) -> u32   // rows evicted
```

Phase 1, per segment: `fluxes[l] >= 0` are the units of the carrier phase
leaving over each of its links, in the segment's own link order (fixed by
geometry, not by visiting order), with `sum <= V`, the carrier units held.
The kernel's outflow limiter already guarantees that sum. It writes one
packet a link and leaves the segment holding the rest. Phase 2, per
segment: add every packet arriving. A link carries at most one packet a
step (its flux has one sign), so packet storage is one a link.

**The requirement.** For every cell, link and substance, what has left over
the link, summed over any span of steps, equals the sum of its exact
proportional shares `a_s F_l / V` to within a bound of order one unit,
however long the flow runs and however small the share. Mass stays exact,
no slot gives more than it holds, and the bits do not depend on visiting
order or thread count.

| Option | Time integral per link | Exact columns (packet = flux) | Never over-draws | Cost |
|---|---|---|---|---|
| Round each step, nothing carried (round 1) | error grows: a share under a unit can wait forever (a 1e-4 tracer in a few units a step never leaves until it is the larger share) | yes | yes | lowest |
| Fixed-point amounts (a substance in Q`k` of a unit) | error `2^-k` a step, so it grows with time | yes | yes | `k` more bits a slot, the kernel's units stop being whole |
| Exact rational remainders (`r / V`) | exact | yes | yes | the denominator `V` changes every step: not representable |
| **A: a carried remainder per slot and link, rounded jointly** | **under one unit, any span** | **yes** | **yes** | **8 bytes a slot and link; one small flow problem a step** |
| B: carried remainders, each row rounded alone, carriers fixed up after | under one unit for ride-along rows; the fix-up breaks it for carriers | after the fix-up | yes | as A |

A is the kernel's own rule (KERNEL.md carries a flux remainder `r`) applied
to every entry of the split.

**Carried remainders.** Each slot keeps one remainder `lambda` a link, in
Q48 (`i64`); the stay's is implicit, minus their sum, so a row's remainders
sum to zero. The value of an entry is `X = share + lambda`. The integer it
moves is `floor(X)` or `ceil(X)` and never negative, and its new remainder
is `X - Y`. So over any span of steps what the entry moved is the sum of its
shares plus the remainder at the start minus the remainder at the end.
Shares are exact to Q48 (a truncation of under `2^-48` a step).

**Rounding a row (`round::round_row`).** Link `j` takes
`floor(C_j) - floor(C_{j-1})` of the running sum `C` of the link values,
zero for a link with no flux; the stay takes the rest. Each link's new
remainder is under one unit. If the stay would go negative (nearly all of a
row leaving with large remainders), the row falls back to floors and the
largest fractions with every entry, the stay included, non-negative. Ride
rows (slots of another phase carried along) and the energy row use it.

**Rounding the carrier block (`round::round_block`).** The carrier slots'
rows must also sum, per column, to the link's flux, so a packet carries
exactly `F_l` carrier units. The largest carrier slot is the absorbing row:
its shares are the column totals minus the other rows' shares, so the
column sums of the shares are exact, and its row stays non-negative. The
block of values `X` is then rounded with both margins exact: floors, the
missing units on the largest fractions first, and any that greedy placement
cannot place routed along augmenting paths (rows to columns, a bipartite
flow), every entry still a floor or a ceiling of its value. A lone carrier
slot is the fluxes themselves, and its remainders are zero (each column of
remainders sums to zero over the carrier rows), so no rounding runs.

**Relaxing.** Floors and ceilings with exact sums can be infeasible when an
entry's value is negative (a link given more than its share last step now
has a share smaller than that excess). Then the row lowers the entries
owed the least, and the block rounds its shares without the remainders
(Bacharach 1966: always feasible). The remainders stay under two units, and
`SplitScratch::relaxed` counts it. Every gate asserts zero relaxations; it
is not proved impossible.

**Bounds, per substance per cell:**

| What | Bound |
|---|---|
| A link's moved amount of a substance against the sum of its exact shares, any span from when the remainder was zero | `< 1` unit, plus `2^-48` a step |
| The same, any span | `< 2` units (two remainders) |
| A cell's amount of a substance against what exact shares would have left in it | `< links` units (the stay's remainder is minus the links') |
| A packet's carrier units | exactly the flux |
| Energy a link, against `E hc_l / HC` summed | `< 1` quantum, plus `2^-48` a step |

**Concentration.** Write a cell's concentration of a substance as `p + d`
around a uniform `p`. What the cell gives is proportional to what it holds,
plus the change of its remainders, so at a steady flux `O` its excess obeys
`D' = D (1 - O/V) + (L_t - L_{t+1})`, where `L` is the sum of the
remainders touching the cell, `|L| < links + n_in`. Summing by parts with
the decreasing weights `(1 - O/V)^k`, `|D| < 2 (links + n_in)`: the
concentration error stays under `2 (links + n_in) / V` and does not grow,
however small `O` is (without remainders it was `(1 + n_in) / O`).
Gate 3 checks the looser per-step bound `(1 + n_in) / V'` every step and
measured 6.8e-6 over 3000 random-flux steps (8.6e-6 without remainders),
against 2.3e-2.

**Energy** follows heat capacity: link `l` takes `E x hc_l / HC` with its own
carried remainder a link, rounded by `round_row`, and the cell keeps the
rest. When every massive slot has one heat a unit (one substance, or
several with equal `mass_per_unit x c`), it cancels exactly and the shares
are `E u_l / U` in units, a one-word divisor: four or five reciprocal
steps a link instead of a 256-by-128-bit division.

**The dilute gate.** A dye at 1.2e-4 of the mixture (share 3.7e-4 units a
step) in a ring of 96 cells with a flux of 3 units a step moved its
centroid 11.225 cells in 60000 steps against `nu t` = 10.986 (largest gap
0.347, bound 1.05 from the cells holding a dye row), and the dye past each
link stayed within 1.316 units of exact upwind transport of the same
fluxes (bound 5.956, from the kernel's iteration). Without ghost rows (4.2)
an emptied slot forgave its remainder and the centroid ran 21 % ahead.

### 6.2 Transitions

```rust
react(v: View, table, steps_per_second: u32, carrier: Phase) -> Effect
```

A transition `from -> to` runs while the cell is above (or below) its
threshold `T`. It is the enthalpy method of the Stefan problem: the energy
past the threshold converts mass, and the temperature stays at the
threshold until the source substance is gone. Let `L = 10^6 (h_to - h_from)
+ (c_to - c_from) T` be one quantum's latent heat at `T`, in micro energy
quanta (validation makes `L > 0` for `Above`, `L < 0` for `Below`). The
extent is

```
x = min( floor((10^6 E - HC T) / L),   energy past the threshold
         rate cap (6.3), if any,
         mass of `from` )
```

and the cell loses `x (h_to - h_from)` sensible energy. Converting `x`
lowers `10^6 E - HC T` by exactly `x L` (the content energy moves, and the
heat capacity changes by `x (c_to - c_from)`), so after the step the cell is
at `T` to within `L / HC` mK, and the converted mass up to any step is a
closed form (gate 4 checks it equals the prediction every step). Mass
converts quantum for quantum: the product holds exactly the mass that went
in.

A decay is a transition with no temperature condition and a rate: into a
product, or into nothing (a sink, which books its mass, its share of the
sensible energy and its content energy out of the ledgers).

### 6.3 Reactions, and where rate remainders live

A reaction runs while the cell is at or above its minimum temperature, a
substance with its required tag is present, and every reactant can supply a
whole extent. One extent consumes `nu_i` quanta of each reactant and makes
`nu_j` of each product (equal totals, by validation). The rate is first
order in the first reactant (the key), capped by availability:

```
e = min( floor((floor(m_key / nu_key) k_q + rem) / (2^24 S)),   rem' carried
         min_i floor(m_i / nu_i),
         E / |release|  if it takes heat )
```

and the cell gains `e x release` sensible energy, exactly.

| Option for the rate law | Analytic curve | Depends on cell size | Limiting reactant |
|---|---|---|---|
| Mass action, `k [A][B]` | second order | yes: concentrations per volume differ by level | natural |
| **First order in a key reactant, capped by the others** | **`m_key (1 - k dt)^t` exactly, while the others last** | **no** | **stops when one can no longer supply an extent** |

The rate's fraction is carried: `rem < 2^24 S`, a `u64`, kept in the cell's
extension per active process (`Ext::rems`, sorted by process). Without it a
process whose step is under one extent never runs: smoke at 10 mg/m^3 in a
0.25 m cell decaying at 0.01 /s gives 0.007 quanta a step. With it the
delivered total trails the exact sum by under one extent, and the mass
follows `m_0 (1 - k dt)^t` to within `3 nu_key - 1` quanta (summation by
parts: the carried fractions telescope; gate 5 measures 0.857 quanta for
`nu = 1`). A remainder lapses when its process cannot run (its key gone, its
condition false). It is progress below one extent, not mass, so no ledger
changes. The transition rate cap carries its remainder the same way.

**Where every remainder lives:**

| Remainder | Where | Bound | Is it mass or energy? |
|---|---|---|---|
| Sub-unit mass of a conversion | slot `frac` | `< mass_per_unit` | mass, counted |
| A rate's sub-extent progress | `Ext::rems`, per active process | `< 2^24 S` of an extent | neither |
| Energy below one quantum in a transition | stays in `E` | `< L` micro quanta | energy, counted |
| The split's rounding | not carried | `< 1` unit an entry | neither (mass is exact) |

Within a cell, processes run once each in priority order, each seeing what
the previous left (5.4). An earlier row takes a shared reactant first. This
is deterministic and needs no limiter. A simultaneous evaluation with a
limiter (as the kernel's outflow limiter) would remove the priority, at the
cost of a second pass; no requirement asks for it yet.

### 6.4 Diffusion

Diffusion is an exchange of equal volumes. Across a link each side sends
`q = beta x min(w_a, w_b)` units of its own mixture (through `split_outflow`
with `q` as the flux), with `beta = D dt / dx^2` in Q32
(`diffusion_beta`), capped at `1 / links` so a cell's exchanges total at
most its volume. The volumes cancel exactly, so the kernel's amounts do
not change, and each substance moves by `q (c_a - c_b)`: Fick's law with a
face depth `min(w_a, w_b)`. Heat moves with the exchanged mass.

One mixture diffusivity a link (`cell_diffusivity`: the volume-weighted
mean of the two cells' substances). Separate coefficients per substance with
exact volume neutrality need a counter-flux model (Maxwell-Stefan), which no
requirement asks for. The exchange volume is truncated: a link whose
`beta w` is under one unit exchanges nothing.

### 6.5 Sources and heat (gameplay calls)

| Call | Does | Books |
|---|---|---|
| `add_mass(id, m, T)` | adds `m` quanta with sensible energy `floor(m c T / 10^6)` | `+m`, that energy plus `m h` |
| `remove_mass(id, m)` | removes up to `m` with its share of `E` | the negatives |
| `add_energy(dE)` | adds or removes energy, not below zero | what changed |
| `set_temperature(T)` | holds the cell at `T`: `E = floor(HC T / 10^6)` (a boundary temperature) | the difference |

Each returns what it booked, so a `FluidSource` counts exactly what it moved.

### 6.6 Views

`temperature_mk` (`floor(10^6 E / HC)`), `mass`, `mass_of(id)`,
`composition` (id and mass, ascending), `tags` (one `u128`), `mass_with_tag`,
`units_of_phase`, `heat_capacity`, `total_energy`. Each is a sum over the
occupied slots.

## 7. The ledgers

```
mass   = sum over cells of sum over slots (amount x mass_per_unit + frac)          i128
energy = sum over cells of (E + sum over slots mass x h)                            i128
```

Both equal their initial values plus what sources, sinks and boundary
temperatures booked, as single integers, after every operation (gates 1
and 2, every operation of a 6000-operation random sequence, debug and
release):

- transport moves whole units and an energy from one cell to another;
- a transition or reaction moves mass quanta between slots of one cell with
  equal mass on both sides, and changes `E` by exactly minus the content
  energy it creates;
- a sink and every source call return what they booked.

**Per class.** A uniform tile's ledger is `sum V x mass_per_unit` and
`sum V x eps` plus content energy (`Uniform::ledger`); a heat tile's is
`sum V x mass_per_unit` and `sum (V eps + rho)` plus content energy
(`HeatTile::ledger`); a mixed tile's is the sum over its views
(`MixedTile::ledger`). Carried remainders are not energy or mass and are in
no ledger: they record rounding already applied. Gate 8 checks the heat
class's energy every step and the class changes in both directions.

**What the energy ledger does not count.** The kinetic energy of the flow,
its potential energy in gravity, and their dissipation by friction into
heat. At 1 m/s the kinetic energy is 0.5 J/kg against water's 1.2e6 J/kg of
sensible heat at 300 K (4e-7). Water falling 100 m and stopping would warm
by 0.23 K; here it does not. That is acceptable for gameplay and for every
presenter. Counting it means the kernel books, per link and step, the
energy its friction and its limiter remove (from its Q60 velocities and
amounts) and the tile step adds it to the two cells' `E`. It is a kernel
change, listed in section 10.

## 8. Wiring into the column kernel's tile step

The tile step calls these per segment, with the fluxes leaving the segment
in its fixed link order (the dense layout's four positional faces, or a
general segment's link list: the same functions serve both). At level `L`
the kernel hands fluxes as `F x 4^L` base units (`i64`, `u64` for the heat
class).

| Phase of the kernel's step | Uniform | Heat | Mixed |
|---|---|---|---|
| after the outflow limit (phase D2), before apply | nothing; a face leaving the tile is `Uniform::face(units)` | `heat_split(eps, rho, V, fluxes, lambda, out, sc)` | `split_outflow(tile.view(i), table, carrier, fluxes, out, sc)` |
| apply (phase E) | nothing | `heat_apply(eps, rho, V', sent, received)` | `receive(tile.view(i), table, packet)` for each link it receives on |
| after apply | | `HeatTile::needs_mixed` (exact; usually false) | `react(tile.view(i), table, 60 x substeps, carrier)`: adds `Effect::carrier_delta` to the segment's amount, books `Effect::booked` |
| a diffusion substep, if the level asks for one | nothing | | `split_outflow` with `exchange_volume` on every link both ways, then `receive` |
| between steps | source and heat calls change the class (4.6) | | source and heat calls on the view |

A heat face carries the sender's `eps`, so phase 2 reads no neighbour state
and the kernel needs no second buffer for it.

The invariant the tile step keeps: a segment's `V_L x 4^L + rem` (the
kernel's level units and its remainder) equals its cell's liquid base
units.

## 9. Cost (gate 9, measured)

`cargo run --release --example substances_cost`, pinned to one core
(affinity mask 0x10), three runs, machine load 29 %, 62 % and 57 % from
other work. A grid of segments with four outgoing links each, on a torus;
32 x 32 stays in the core's L2, 128 x 128 streams from L3. Median (lowest
to highest) in ns a segment-step:

| Class and case | 32 x 32 | 128 x 128 |
|---|---|---|
| Uniform | 0 | 0 |
| Heat, one temperature (`rho = 0`): split + apply | 48.6 (47.8 to 55.6): 11.3 + 37.3 | 47.1 (45.0 to 54.7): 11.2 + 36.0 |
| Heat, temperature varying | 97.3 (87.7 to 104.3): 54.3 + 42.9 | 91.2 (89.3 to 125.7): 49.7 + 43.0 |
| Mixed, 1 slot: split + receive | 425 (413 to 640) | 642 (494 to 668): 478 + 163 |
| Mixed, 2 slots | 1122 (988 to 1287) | 1135 (1119 to 1249): 965 + 180 |
| Mixed, 4 slots | 2161 (1806 to 2290) | 2205 (2090 to 2257): 1862 + 308 |
| Process step, none keyed | | 34 (25 to 42) |
| Transition (water boiling at its threshold) | | 139 (122 to 149) |
| Reaction (fuel burning) | | 244 (238 to 258) |

The apply figures include the benchmark's gather of the four arriving faces
and its sum of the new units, which the kernel's own apply already does.

**Bytes a segment** (four links): uniform 0; heat 28 (`rho: u32`) or 32
(`rho: u64`); mixed 248 (64 slot block, 16 energy, 160 remainders, 8
extension pointer) plus the extension when used. A 32 x 32 tile: 0, 28 KiB
or 32 KiB, 248 KiB.

**Before this round** (one `Cell` a segment, nothing carried; the same
grid, pinned, five runs at 45 to 90 % load): transport 1 slot split 254 +
receive 105, 2 slots 664 + 120, 4 slots 1543 + 224. The energy split was
150 to 180 ns of it (five 128-bit divisions); the controlled rounding about
390 ns a slot past the first. Every segment that was not uniform paid the
mixed cost, so a heat-varying segment cost about 360 ns and now costs 91.

**Where the time goes now.**

- Heat, one temperature: the split writes four faces from the fluxes
  (`rho = 0` skips every share). The apply sums `F_in (eps_in - eps)` and
  the extras in `i128` and finds `0 <= num < V'`: no division. Measured
  alone in a hot loop: apply 22 to 25 ns, split 9 to 16 ns, under 80 to
  90 % load.
- Heat, varying: one reciprocal of `V` a segment (about 9 ns), four
  reciprocal steps (about 3 ns each), cumulative floors, and in apply one
  64-bit division.
- Mixed: the slope is about 520 ns a slot (128 x 128, 1 to 4 slots). A slot
  costs two reciprocal steps a link for its share, the carried value, its
  place in the carrier block (sorted by fraction, augmenting paths when
  greedy fails) or its row rounding, and its emission into packets; the
  energy row costs one reciprocal step a word a link. The step from one
  slot to two is the carrier block starting (a lone carrier needs none).

**Against the 20 ns target.** The heat class at one temperature is about
47 ns, the varying case about 91 ns: missed. What remains: the reciprocal
of `V` built per segment (9 ns), 24-byte faces, the `i128` sums in apply,
and the gather. What is needed: the kernel's tile step computing `V`'s
reciprocal once and handing it in (or reusing one it already has), faces of
16 bytes (`units` is the kernel's flux, so the face need not carry it), and
the heat apply fused into the kernel's apply loop so the gather is paid
once. The mixed class is 10 to 100 times a column-step, paid only where a
mixture is (a plume, a dye front, a fire); the exact carried rounding
roughly doubled its cost against round 1.

## 10. What this does not do

- **Density-driven flow** (oil over water, a salt wedge). The kernel moves
  one volume per segment and a segment is fully mixed. Each slot knows its
  density (`mass_per_unit`), so a segment's mean density and its buoyancy
  terms are a sum over slots when the kernel takes them (f5). Immiscible
  layers are separate segments in a column, which the kernel already has.
- **Compressible gas, pressure, pressure thresholds** (f5). A gas amount is
  a partial volume at the reference state, so pressure is
  `p_ref (T / T_ref) sum(amounts) / V_cell`, one sum (2.1). A transition at
  a pressure threshold is a new `When` variant once a domain reports
  pressure.
- **Per-substance friction.** The kernel takes one Chezy coefficient a
  level. A segment's friction from its contents (each row has `chezy`)
  needs a per-link friction in the kernel.
- **Heat conduction** between cells without mass exchange. Diffusion moves
  heat with exchanged mass; a conductivity per substance is a separate
  exchange of energy alone, the same two-phase shape.
- **Flow energy** in the energy ledger (section 7).
