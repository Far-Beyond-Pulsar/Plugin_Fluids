# Substances and heat

This is the exact integer account of what a cell holds, in mass and in
energy, and the integer operations that move, convert and react it
(`fluids.md` sections 3.2 and 3.7, phase f1 step 1). The column kernel
(`KERNEL.md`) moves one volume `amount` per segment and knows nothing of what
the fluid is. This layer says what that volume is made of and how hot it is.

Modules: `src/substance.rs` (the table, validation, compile), `src/cell.rs`
(a cell's contents, views, sources, heat), `src/transport.rs` (moving
contents with the kernel's fluxes, diffusion), `src/process.rs`
(transitions, decay, reactions), `src/wide.rs` (256-bit intermediates). Gates:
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
| Energy split `E x hc_l / HC` | `U256` when past 128 bits | quotient `<= E` | 3 |
| Rate progress `mass x k_q + rem` | `u128` | `< 2^95 x 2^30 + 2^62 < 2^127` | 7 |
| Reaction energy `extent x release` | `i128` | `<= mass x |h| < 2^123` | 7 |
| Mass ledger | `i128` | ocean 2^99 | 7 |
| Energy ledger | `i128` | ocean sensible 2^119, content `< 2^127` | 7 |

Every 256-bit path is taken only when the operands do not fit 128 bits, so
the result does not depend on which path ran (`wide.rs`, unit-tested
against `u128` where both apply).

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

### 4.2 The cell

```
Cell { inline: [Slot; 4], n: u8, ext: Option<Box<Ext>>, energy: u128 }   96 bytes
Ext  { slots: Vec<Slot>, rems: Vec<(u16, u64)> }                         heap, when used
```

Slots are kept ascending by substance id, the first four inline, so a
cell's layout is a function of its contents alone (two schedules that reach
the same contents reach the same bytes; gate 3 compares cells with `==`).

**Slot count: four inline.** Four 16-byte slots are one 64-byte cache line.
They cover the mixes the design names: air, vapour, cloud water and rain in
an atmosphere layer; air, fuel, smoke and steam in a burning room; water and
two tracers in a river.

**A fifth substance** spills into `ext.slots`: widening, exact, paid only
by the cell that needs it (8 bytes a cell for the pointer, a heap block when
used). No rule merges or drops a substance, so no mass is lost or invented
when one more arrives.

**Bytes.** 96 a mixed cell; a 32 x 32 tile of mixed cells is 96 KiB. A tile
in the uniform state (4.4) is 0 bytes a cell.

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

### 4.4 The uniform state: one substance at rest thermally

A tile holding one substance at one temperature is `Uniform { substance,
specific }`: `specific` is the sensible energy per mass quantum (`E_q` per
quantum, which is J/kg), `c T / 10^6` rounded once when the state is made.
It stores nothing per cell. A segment's mass is the kernel's amount times
`mass_per_unit`, and its energy is mass times `specific`, both exact. Moving
amount between two segments of such a tile moves exactly the mass and energy
that go with it, so transport costs nothing beyond the kernel's own step.
The first change to a cell other than moving the same mixture (a source, a
heat call, a different substance or energy arriving at the tile's edge)
expands the tile: `Uniform::cell(amount)` gives each segment the explicit
cell with the same mass and energy, exactly.

This is the common case the cost target is about (section 9): it adds no
bytes and no work to the column kernel.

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
split_outflow(cell: &mut Cell, table, carrier: Phase, fluxes: &[i64], out: &mut [Packet], scratch)
receive(cell: &mut Cell, packet: &Packet)
```

Phase 1, per segment: `fluxes[l] >= 0` are the units of the carrier phase
leaving over each of its links, in the segment's own link order (fixed by
geometry, not by visiting order), with `sum <= V`, the carrier units held.
The kernel's outflow limiter already guarantees that sum. It writes one
packet a link and leaves the cell holding the rest. Phase 2, per segment:
add every packet arriving. A link carries at most one packet a step (its
flux has one sign), so packet storage is one a link.

**The split.** Take the matrix `x[s][l] = a_s F_l / V` over the carrier
slots, with a last column `a_s (V - O) / V` for what stays. Its rows sum to
`a_s` and its columns to `F_l` and `V - O`, all integers. A controlled
rounding (Bacharach 1966; Cox 1987) rounds every entry to its floor or its
ceiling and keeps every row and column sum. It always exists. It is found
by flooring, placing the missing units on non-integer entries largest
remainder first, and routing any that greedy placement cannot place along
augmenting paths of the bipartite graph (rows to columns). The matrix is
`slots x (links + 1)`, at most 4 x 9 inline. Then:

- A packet carries exactly `F_l` carrier units: the kernel's volume is
  matched exactly.
- Each substance in a packet is within one unit of proportional.
- The stay column is a sum of non-negative entries: no slot gives more than
  it holds, for any link order.

Slots of other phases (a gas or an aerosol carried by a liquid) ride along:
each row is apportioned on its own over the same columns (floors, then
largest remainders), so it sums to `a_s` exactly. With one carrier slot the
matrix is the fluxes themselves and no rounding runs.

Energy follows heat capacity: link `l` takes `E x hc_l / HC`, rounded the
same way, and the cell keeps the rest. The cell is at one temperature, so
this moves the sensible heat of what leaves, to within one quantum.

| Option for the split | Exact rows and columns | Never over-draws | Per-entry error | Cost |
|---|---|---|---|---|
| Floor per link, largest remainder per link | columns only | no: two links can each take the same slot's last unit | < 1 | lowest |
| Cumulative floors (2D prefix differences of `floor(S_s P_l / V)`) | yes | no: entries can be negative (`V = 5`, slot interval 2 to 3, flux interval 2 to 3: `1 - 1 - 1 + 0 = -1`) | < 2 | low |
| Sequential largest remainder over links | yes | yes | grows with the link's position | low |
| **Controlled rounding** | **yes** | **yes** | **< 1** | **a small flow problem, `O(k m)` with rare augmenting paths** |
| Carrying a remainder per link and substance (as the kernel carries `r`) | yes | yes | cumulative error < 1 per link | 8 bytes x slots a link, and slot-to-remainder bookkeeping across tiles |

**What the split's rounding does to a mixture.** Write a cell's
concentration of a substance as `p + d` around a uniform `p`. After a step
`a' = p V' + d (V - O) + sum d_src F_in + e`, where `e` is the rounding of
the stay entry (under 1) and of each arriving entry (under 1 each). So
`|d'| <= max|d| + (1 + n_in) / V'`: the deviation grows by at most
`(1 + n_in) / V'` a step (gate 3 checks this every step). It does not grow
in practice, because what a cell gives is proportional to what it holds:
at a steady flux `O`, a cell's excess `D` obeys `D' = D (1 - O/V) + e`, so
`|D| <= |e| V / O`. The concentration error is under `(1 + n_in) / O`, the
resolution of a packet of `O` units. Gate 3 measured 8.6e-6 over 3000
random-flux steps, against the rigorous 2.3e-2. Identical cells under
identical fluxes stay bit-identical.

The rounding is not carried, unlike the kernel's flux remainder. A
substance whose share of a slow flux is under a unit can wait in its cell
until its concentration rises (a 10 % tracer in a flux of one unit a step
does not leave until it is the larger share). The bound above holds. If a
use needs the time integral of each substance's flux exact (a dye front in
a creeping flow), the last row of the options table is the change: a
remainder per link and substance.

### 6.2 Transitions

```rust
react(cell: &mut Cell, table, steps_per_second: u32, carrier: Phase) -> Effect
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

The tile step calls these per segment and per link; nothing else is needed:

| Phase of the kernel's step | Substance call | The tile step hands it |
|---|---|---|
| after the outflow limit (phase D2), before apply | `split_outflow` per segment with a mixed cell | the cell; its outgoing limited fluxes in its fixed link order (positive out, 0 for a link it receives on); the carrier phase (liquid); one packet slot per link |
| apply (phase E) | `receive` per segment, for each link it receives on | the cell and the link's packet |
| after apply | `react` per segment with a mixed cell | the cell, `60 x substeps`, the carrier phase; it adds `Effect::carrier_delta` to the segment's amount and books `Effect::booked` |
| a diffusion substep, if the level asks for one | `split_outflow` with `exchange_volume` on every link both ways, then `receive` | two packets a link |
| between steps | source and heat calls | |

The invariant the tile step keeps: a segment's kernel `amount` equals its
cell's liquid units. A uniform tile skips all of it, and expands (4.4) when
a packet of another mixture or temperature crosses into it, or a call
touches it.

## 9. Cost (gate 9, measured)

`cargo run --release --example substances_cost`, one core, a 128 x 128
grid of cells with four outgoing links each, on a machine at 33 % load from
other work:

| Case | ns a cell-step |
|---|---|
| Uniform tile (one substance at rest thermally) | 0: no per-cell state or work |
| Process step, no process keyed on what the cell holds | 14 |
| Transition (water boiling, held at its threshold) | 87 |
| Reaction (fuel burning) | 219 |
| Transport, 1 slot (split 260 + receive) | 389 |
| Transport, 2 slots | 911 |
| Transport, 4 slots | 1492 |

Bytes: 96 a mixed cell, 0 a uniform one.

The kernel's target is 20 ns a column-step. For the common case, one
substance at rest thermally, substances add nothing: the uniform state has
no per-cell state and transport moves only the kernel's amount (4.4). A
mixed cell costs 20 to 75 times a column-step today. That is acceptable
only because mixed cells are where something is happening (a plume, a dye
front, a fire), and it is the next thing to cut. Read from the code (not yet
profiled): the split's energy path does five 128-bit divisions (one a
column) and the rounding sorts its remainders. A uniform-temperature
packet's energy is `specific x mass` with no division; a split of one
carrier plus ride-along rows needs no flow; and a dense per-tile layout
(slots of a tile in arrays, as the kernel's rewrite does for columns) removes
the per-cell indirection. Each is a change inside `transport.rs` with the
same results.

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
