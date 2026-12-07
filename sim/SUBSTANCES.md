# Substances and heat

This is the exact integer account of what a segment holds, in mass and in
energy, and how the column kernel's step moves, converts and reacts it
(`fluids.md` sections 3.2 and 3.7, phase f1). The kernel (`KERNEL.md`)
moves a volume. Here that volume is the sum of liquid components, every
substance and the energy are components, and the kernel's own flux, limit
and apply phases move each of them.

Modules:

| Module | What |
|---|---|
| `substance` | The table (rows, transitions, reactions), its validation and compiled form |
| `components` | The kernel's phases C to E for components: the fraction `phi`, a component's flux, a link's friction from its segments, a segment's energy after apply |
| `energy` | Energy as a component: energy level units, `eps V + rho`, `erem`, join and split |
| `tiles` | The tile classes, the step in component mode (`step_comp`), class settling, the process pass, the contents API |
| `lanes` | A segment's components as processes and sources see them (`Lanes`) |
| `cell` | `Cell`, the exchange form (tests, gameplay, a contents edit); `Booked` |
| `process` | Transitions, decay and reactions in one segment (`react`) |
| `wide` | 256-bit intermediates |

Gates: `tests/subst_*.rs`, `tests/friction.rs`, and gate 5's component
scene in `tests/gate5_order.rs`. Cost: `examples/throughput.rs` (heat,
mixed 2 and mixed 4 scenes).

No code names a substance. The tests and the example build their own
tables.

## 1. Requirements

| Requirement | Value | Where it bites |
|---|---|---|
| Finest cell | 0.25 m columns, 2^-18 m^3 base unit (`UNITS.md`) | resolution of mass and energy |
| Coarsest column | level 17 (32.8 km), 11 km deep: 2^61.4 base units | widths |
| Largest reservoirs | Earth's ocean 1.335e18 m^3; Earth's atmosphere 5.15e18 kg | ledger widths |
| Temperatures | cryogenic to lava (1500 K) and flame (3500 K) | temperature width |
| Tick | 1/60 s, `n` substeps a tick per level | rate units |
| Liquids keep unit heights | a liquid's amount is the kernel's volume | mass unit |
| Same bits everywhere | integer only, authored values exact | units of the table |
| One substance costs nothing | a tile of one liquid at one temperature is the kernel, bit for bit | classes |
| Gameplay and designers | substances, transitions, reactions as rows; tags as bit tests | the table |
| Cost | follows the components present and the changed segments, not the table or the world | layout |

## 2. Units

### 2.1 Mass: the quantum `m_q = 2^-18 g` (3.81 ug)

Mass is the conserved quantity across substances. Volume cannot be: water
to vapour changes volume by a factor of 1,600.

Every substance's base unit is an integer number of mass quanta, its
`mass_per_unit`:

| Phase | Base unit | `mass_per_unit` |
|---|---|---|
| Liquid | 2^-18 m^3, the kernel's base unit | its density in g/m^3 |
| Gas | 2^-18 m^3 at the reference state (273.15 K, 101325 Pa) | its reference density in g/m^3 |
| Aerosol | authored | `aerosol_unit_quanta` (at least 1) |

The liquid row follows from the kernel: 2^-18 m^3 of a liquid of density
`rho` g/m^3 weighs `rho x 2^-18` g, which is `rho` quanta. So the kernel
keeps its unit heights for any liquid, density is an integer property of
the row, and mixed liquids add their units to the kernel's amount.

A gas's amount is a partial volume at the reference state, proportional to
moles (Avogadro), so a segment's pressure is `p_ref x (T / T_ref) x (sum
of gas amounts) x 2^-18 m^3 / V_cell` when phase f5 needs it. A gas and an
aerosol are carried: they move with the liquid volume's flux and are
outside the volume (section 5).

An aerosol's mass is the quantity of interest, so its unit is authored. A
unit of 256 quanta (1 mg) resolves smoke at 0.1 mg/m^3 in a 0.25 m cell
only through the mass under a unit (`frac`, section 4.1).

Width: `density_g_m3` and `aerosol_unit_quanta` are `u32` (osmium is
2.26e7 g/m^3).

### 2.2 Energy: the quantum `E_q = m_q x 1 J/kg = 2^-18 mJ` (3.81 nJ)

A segment holds its sensible (thermal) energy `E` as an integer count of
`E_q`. Temperature is a view of it, never state.

The quantum makes a specific energy in J/kg a count of `E_q` per mass
quantum, exactly. An authored energy content `h` (J/kg) is then the energy
of one quantum of that substance with no rounding, and a transition's or
reaction's energy is a difference of integers.

Heat capacity is authored as `c` in mJ/(kg K). A segment's heat capacity
is `HC = sum(mass_i x c_i)`, an exact integer, and

```
E = HC x T_mK / 10^6        T_mK = floor(10^6 E / HC)   (the view)
```

| Option for `E_q` | Ledger of Earth's ocean at 300 K | Resolution | Authored values |
|---|---|---|---|
| `m_q x 1 mJ/(kg K) x 1 mK` (3.8e-15 J) | 2^138: does not fit `i128` | far finer than needed | exact |
| 1 uJ, or a power of two near it | 2^111 | 4e-9 K in a 0.25 m water cell | `h` per quantum rounded |
| **`m_q x 1 J/kg` (3.8e-9 J)** | **2^119** | **2.4e-7 K a quantum in a water unit** | **`h` exact in J/kg, `c` exact** |

### 2.3 Energy content `h` (J/kg, `i64`, `|h| <= 2^28`)

Each substance has an energy content per kg at 0 K: latent and chemical
energy. Latent heats and reaction heats are differences of these (8.2).
2^28 J/kg is above every chemical fuel (hydrogen 1.42e8).

### 2.4 Temperature: mK, authored `u32` under 2^23 (8389 K)

Thresholds and source temperatures are authored in mK. 2^23 mK covers
flames with room. The view returns `u64` mK, so a segment may be hotter
than any authored threshold.

### 2.5 Rates: parts per 2^24 a second (`u32`)

A first-order rate constant `k` is authored as `k x 2^24` per second, at
most one e-fold a tick (`60 x 2^24`). A level steps `S = 60 n / 2^L` times
a second, so one step's progress is `mass x k_q / D` with `D = 60 n
2^(24 - L)` (`units::rate_den`), computed with its remainder (6.3).

### 2.6 Other row values

| Field | Unit | Why |
|---|---|---|
| `chezy` | m^(1/2)/s, `u32`; 0 is frictionless | the substance's Chezy coefficient (5.4, `KERNEL.md` section 7) |
| `diffusion_mm2_s` | mm^2/s | carried; diffusion is not built (5.8) |
| `optics` | opaque bytes | carried for presenters, not interpreted |
| `tags` | names, interned | a segment's tag set is one `u128`: "anything `toxic` here" is a bit test |

## 3. Widths

Energy in the step is counted in **energy level units** (ELU) of `2^(16 +
2L)` energy quanta at level `L`, so one ELU per level unit of liquid is
`2^16` quanta per base unit at every level (`energy.rs`).

| Quantity | Type | Bound | Gate |
|---|---|---|---|
| A substance's unit heat `mass_per_unit x c` | validated | under 2^43 (twice water's 4.18e12) | 6 |
| `eps`, energy per level unit of liquid, in `2^16` quanta a base unit | `u64` | `2^43 x 2^23 / 10^6 / 2^16` = 2^30.07 | 7 |
| `eps V + rho` | ELU, `u64`, `u64` | `eps V` under 2^60.1 for `V` under 2^30 level units; refused past 2^62 | 7 |
| `erem`: energy under one ELU and the energy of the base remainders | `u128` quanta | under 2^82 at level 17 | 7 |
| Energy flux with the volume `eps F` | `u64` a link | at most the source's `eps V`, under 2^62 (below) | 7 |
| A segment's net of `eps F`, `enet` | `i128` | its links' terms, up to 2^62 each: can pass 2^63 (below) | |
| The new energy `E'` and its split `E' / V'` | `i128` sum, `u64` division | `E'` checked in `[0, 2^62]` before the division | 7 |
| A lane's amount | `i32` level units | the kernel's (`apply` refuses past `i32`) | |
| A lane's base remainder (level > 0) | `u64` | under `4^L` base units | |
| A lane's mass under a base unit `frac` | `u32` | `< mass_per_unit < 2^32` | 1 |
| A lane's link remainder | `i32`, Q30 | under 2^30; two summed by the hand-on under 2^31 | 3 |
| A lane's mass | `u128` | `2^30 x 4^17 x 2^32` = 2^96 | 7 |
| A lane's heat capacity | `u128` | 2^107 at level 17; 64 lanes' sum under 2^113 | 7 |
| A segment's energy in quanta | `u128` | 2^62 ELU at level 17 is 2^112 | 7 |
| `10^6 E` against `HC x T` | `U256` | exact comparison, any operands | |
| Rate progress `mass x k_q + rem` | `u128` | under 2^127 at level 17 with 4096 substeps | 7 |
| Reaction energy `extent x release` | `i128` | `<= mass x |h|` under 2^124 | 7 |
| Mass and energy ledgers | `i128` | ocean mass 2^99, sensible energy 2^119, content under 2^127 | 7 |

**The energy in the step, proved.** Every segment in a component window
has `eps V + rho <= 2^62` ELU: Heat and Mixed segments get `eps` and `rho`
only from `energy::split` and `components::energy`, which refuse anything
past it, and a Uniform tile, which keeps one `eps` while edits change its
amounts, is checked as each segment enters the window (`tiles::comp`).
Then:

- **`eps F` is a 64-bit product.** A link's volume flux is the sum of its
  liquid lanes' fluxes, each limited against that lane's amount in the
  source (`kernel::limit`), and the liquid lanes sum to the source's
  volume, so `|F| <= V_src` and `eps_src |F| <= eps_src V_src <= 2^62`.
  This needs no bound on `eps` itself: `eps` is energy per unit of liquid,
  and a segment holding little liquid and a hot carried gas may have a
  large one (`eps <= 2^62 / V`). The bound `eps < 2^30.1` above holds only
  for liquids under 2^23 mK and is not used.
- **`enet` can pass 64 bits.** What leaves a segment with its volume is
  at most `eps V <= 2^62`, but what enters comes from up to four grid
  neighbours and any general links, each bringing up to its own `eps V`,
  2^62. Four sources reach 2^64. So the terms are 64-bit products summed
  in 128 bits (two instructions an add).
- **The split is a 64-bit division.** `E' = eps V + rho + enet + gnet` is
  checked against `[0, 2^62]` before it is split, so `E' / V'` and its
  remainder are `u64` operations. The crate's reciprocal
  (`fixed::Recip`) is not used: its mantissa has 31 bits, and the
  quotient here has up to 62, so it would need a correction loop to be
  exact; the hardware division is exact in one instruction.

Gate 7 (`tests/subst_widths.rs`) computes every bound from the
constants, and steps 11 km of a liquid with a unit heat just under 2^43 at
the hottest temperature beside water at 1 mK and a dry column, with a
carried gas of the largest energy content, at level 0 and level 17, in
debug (every operation checked) and release: the ledgers stay exact and
every temperature stays in range.

## 4. A segment's state

### 4.1 Components

A segment's contents are its **components**: one lane a substance, and the
energy.

- A lane holds its amount in the level's units (`a`, `i32`), its base
  remainder at level `L > 0` (`rem`, under `4^L` base units, `u64`), and
  the mass under one base unit (`frac`, `u32`). Its mass is
  `(a 4^L + rem) mass_per_unit + frac` quanta, exactly. A lane also keeps
  one flux remainder a link (Q30, `i32`).
- `frac` is the part of a base unit that conversions leave: a transition
  between liquids of different densities, or a reaction's product. It is
  mass, counted in the ledgers, and does not move with the flow.
- The **volume** is the sum of the liquid lanes' amounts: the kernel's
  amount `V`. Gases and aerosols are carried: they move with the volume's
  flux and are not in `V`. Each liquid lane's base remainder is under one
  level unit, so a mixed segment's head leaves out under one level unit a
  liquid lane, as the kernel's head leaves out its own remainder.

### 4.2 Energy as a component

A segment's sensible energy is `E = (eps V + rho) ELU + erem`:

- `eps` is the energy per level unit of the segment's liquid volume;
- `0 <= rho < V` is the rest in whole ELU (`eps = 0` and `rho` all of it
  when `V = 0`);
- `erem` is what is under one ELU, plus the energy of the base remainders,
  in quanta. The step does not touch it.

So a segment at one temperature has `rho = 0` and moves no division: the
energy that leaves with `F` units of volume is `eps F` ELU exactly. The
`rho` part is a component of its own (the last lane), moved at the same
fraction as every substance (5.5).

### 4.3 Classes

A tile holds its segments in one of four classes. The class says what is
stored beyond the kernel's own arrays, and so how the tile is stepped:

| Class | What it holds | Per segment, beyond the kernel | Per link |
|---|---|---|---|
| Empty | nothing | 0 | 0 |
| Uniform `{s, eps}` | one liquid at one energy per base unit everywhere: a segment's energy is `eps (V 4^L + rem) 2^16` quanta | 0 | 0 |
| Heat `{s}` | one liquid, energy per segment: the kernel's amounts and remainders are the liquid's | `eps`, `rho` (`u64` each), `erem` (`u128`): 32 bytes | energy remainder (`i32`): 4 bytes |
| Mixed | several substances, or one that is not a liquid, or mass under a unit, or a process remainder | per lane `a` (`i32`), `frac` (`u32`), `rem` (`u64`, level > 0): 8 or 16 bytes; the energy as Heat: 32 bytes; process remainders, 16 bytes each, only while a process carries one | per lane 4 bytes; the energy's 4 bytes |

With two links a dense column (`+x`, `+y`), a dense segment costs 40 bytes
in a Heat tile and `40 + 16 p` (level 0) or `40 + 24 p` bytes (level `L >
0`) with `p` lanes in a Mixed tile. A 32 x 32 tile at level 0: 40 KiB as Heat,
72 KiB with two lanes, 104 KiB with four. The kernel's arrays (36
bytes a dense column) are the same in every class; in a Mixed tile its
link remainders are zero, the lanes hold them.

`TileSet::component_bytes` reports the total, and `class_counts` the
tiles in each class.

**Global ids, no tile palette.** A Mixed tile's lanes are its substances
by global `u16` id, ascending: the tile's palette is its lane list, no
index remaps, and a 17th or 300th substance in a tile is one more lane.

### 4.4 Settling: the class follows the contents

`step_comp` writes a tile in the Mixed form, and `settle` (`tiles/classes.rs`)
then picks the class from what is there, in this order:

1. A lane with no amount, no `frac`, no base remainder and no link
   remainder anywhere in the tile is dropped (the lanes stay ascending).
2. No lane and no energy: Empty.
3. Anything but one liquid with no `frac` and no process remainder: Mixed.
4. One liquid: its link remainders and base remainders move to the
   kernel's arrays. Uniform if every wet segment has the same `eps`, no
   `rho`, no energy link remainder, and an `erem` that is the base
   remainder's energy at that `eps`; otherwise Heat.

Every change is a move of the same integers between arrays, so no class
change moves a quantum of mass or energy (`tests/subst_classes.rs`
writes every segment back through the exchange form and sees no bit
change). Uniform, Heat and Empty go to the Mixed form (`to_mixed`) only
when a window needs it (4.5), a process can run (6.1), or a source or a
contents edit touches the tile (6.4).

### 4.5 Links between classes

A tile's step reads its window: the tile and a halo of three columns into
its eight neighbours. If every tile of the window is Empty or the same
Uniform (and any reservoir restores that substance at that `eps`), the
window runs the kernel's arrays alone (`step_dense`): it is the kernel,
bit for bit, with the substance's friction. Any other window runs
`step_comp`: each neighbour's segments are read as lanes (a Uniform
tile's liquid is a lane of the kernel's amount at its `eps`, a Heat
tile's adds its `eps` and `rho`, a Mixed tile's lanes map onto the
window's lane list), the same phases run on every lane, and the tile is
written Mixed and settled. So a link between tiles of two classes is the
same link as any other, and a tile beside a mixture runs in component mode
only while its window holds more than one class.

## 5. Transport: components through the kernel's phases

### 5.1 The fraction a link moves

Phase C finds a link's upwind segment and its share `x0 = h_up* c_t` (Q30
level units, with the amount in transit, `kernel::share`). A link that
moves `x0` out of a segment holding the liquid volume `V` moves the
fraction

```
phi = x0 / V            (Q30, at most 1)
```

of every component of that segment (`components::phi`). When `x0 = V c_t`
(the opening's floor is the segment's floor, its surface is below the
crown and nothing is in transit) `phi` is exactly `|c_t|`. Otherwise it
comes from the segment's reciprocal (`fixed::Recip`), formed on first use
and shared by every link out of the segment: one reciprocal a segment, not
a link. `phi` is taken from below, within `2^-29` of the quotient
(`components::tests::phi_is_the_quotient_from_below`).

### 5.2 Flux, limit and apply

For each component `s` of the upwind segment (`components::flux`):

```
X_s = a_s phi + r_s        (Q30)
F_s = trunc(X_s / 2^30)
r_s' = X_s - F_s 2^30
```

A liquid that is its segment's whole volume (`a_s = V`) moves `x0`
itself, so a liquid alone moves the kernel's flux exactly. Each component
is limited against its own amount by the kernel's limiter (`kernel::limit`
on that lane's outflow) and applied by `kernel::apply`. The volume flux of
a link is the sum of its liquid lanes' fluxes, and the new volume the sum
of the liquid lanes' new amounts. The velocity's phases read the volume
flux, as for one liquid.

### 5.3 Remainders, and what happens when a component's last unit leaves

A lane's remainder on a link is progress of less than one unit, not mass.
Three rules decide its fate:

- **Rest and dry openings.** A link at rest or over a dry opening keeps or
  clears all of its remainders together, as the kernel does
  (`kernel::momentum_keep`).
- **The hand-on.** When a component's last unit has left a segment, the
  remainder on the link it left by belongs to the units that crossed. On
  the next step, a link whose remainder's upwind segment holds none of the
  component (while that segment is wet, and while the link does not now
  move the other way) passes the remainder to the next link along the axis
  (`tiles::comp::hand_on`), if that link moves the same way out of the downwind
  segment, which holds the component, and names this link as its
  neighbour back. The giver's new remainder is zero; the receiver adds the
  remainder to its `X_s`. A giver has no units upwind, so its flux is zero;
  a receiver has units upwind, so it is never a giver of the same
  component in the same step: the hand-on does not depend on the order of
  the links. A liquid alone never gives (an empty upwind is a dry one), so
  a one-liquid tile keeps the kernel's bits.
- **Both ends empty.** A lane's remainder clears when neither end of the
  link holds the component. This is what lets a tile settle back to one
  liquid once a tracer has passed.

Why the hand-on: without it, each link a dilute component crosses keeps
the leftover of its last unit, and those leftovers add up behind the
component. A single unit then moved one cell every `ceil(1 / phi)` steps,
at 0.25 of the cell a step for a flow of 0.3. With it the total of the
remainders is kept, and the mass-weighted position advances by `phi` a
step to within the remainders on the links its upwind segments feed
(5.7).

**The hand-on follows the axis.** The receiver is the next link along the
same axis (`nbk`, the link's advection neighbour), never a link that turns.
Where the flow turns, the next link along the axis does not move out of
the downwind segment the same way, so a remainder there has no receiver.
It stays on its link, and it clears under the third rule once both ends
hold none of the component. What is lost is progress of less than one
unit, never mass: the units themselves have already crossed.

**Only the possible givers are visited.** Phase C records a link and
lane when its old remainder is nonzero and the upwind segment by the
remainder's sign holds none of the lane (`Window::give`). Both inputs are
the old state, which nothing in phase C changes, so every giver is in the
list; a patch is recorded once, by the grid pass. The hand-on then tests
the rest (the share, the downwind amount, the receiver) for those only.
The list holds at most one entry a link and lane and is sized with the
lanes, so a step still allocates nothing.

**Which windows see a hand-on.** A hand-on on link `l` into link `m` out of
the downwind segment `d` changes a value the tile writes only if `d` is
within one column of the tile: `m`'s flux changes `d` and the segment
past `m`, and `l`'s new remainder is written only for links the tile owns.
Every link touching such a segment is computed in the window. For grid
links the window's ranges are x links at `x` in `[H - 2, H + T]` and y
links at `y` in `[H - 1, H + T]` (and the transpose); patches lie inside
those ranges and are computed again with their neighbours given
explicitly; a general link runs when the smaller distance of its two ends
to the tile is at most 1. So `l`, `m` and the test that `m` names `l` as
its neighbour back see the same old state in every window that writes `d`,
whatever the tile size. `tests/hand_on_general.rs` checks it: dilute dye
carried through cave segments (general links) across tile edges gives
the same bits with tiles of 4, 7 and 32 columns over 1500 steps.

**A dilute substance around a bend.** Take a tracer of `A` units in a flow
that turns once. Each link where the tail crosses and where the next link
along the axis does not carry it on keeps a remainder `r < 1` unit, and
that progress is lost when the link clears. A remainder `r` on a link is
`r` units of the component one cell short of where they would have been.
So the bend shifts the mass-weighted position back by at most `n / A`
cells, where `n` is the number of such links the tail crosses (one per
streamline that turns, at most the width of the tail in cells). This is a
real lag. It is bounded for one bend and does not grow with time while the
flow runs straight. It adds up over bends: a tracer in a vortex loses up
to `n / A` cells a turn, so over many turns it trails the water that
carries it. For a dense component (`A` large) it is negligible; for a
trace of a few units it is a fraction of a cell a bend.

The rule that removes it, proposed and not built: when the next link along
the axis is not a receiver, hand the remainder to the outgoing link of `d`
that moves the most of that component this step, on any axis, ties broken
by the canonical link order. That link is moving the component out of
`d`, so it is never a giver in the same step, and carry is a sum, so the
result still does not depend on the order of the links. The window would
need `d`'s outgoing links on both axes, which lie inside the ranges above
for `d` within one column of the tile, so the halo does not grow. Then
only a remainder whose downwind segment moves none of the component out
clears, and that is the component coming to rest.

### 5.4 Friction of a mixture

A substance's Chezy coefficient gives its friction factor `r = floor(2^40
g / C^2)`. A segment's factor is the volume-weighted mean of its liquids'
factors (the only liquid's exactly), and a link's the mean of its two
segments' factors, or the wet side's when one side holds no liquid
(`components::link_friction`). The link passes it to the momentum phase as
`Kf` (`KERNEL.md` section 7).

Why the volume-weighted mean: Chezy's `g / C^2` is the bed shear per unit
of `u^2`, and a fully mixed segment is one fluid whose shear is the sum of
its parts' in proportion to their share of the depth. A carried gas or
aerosol has no share of the depth.

### 5.5 Energy

Energy leaves a segment in two parts: `eps_up F` ELU with the volume, where
`F` is the link's volume flux and `eps_up` its upwind segment's, exactly;
and the `rho` component at the fraction `phi`, with its own remainder (a
lane). Phase E then has `E' = eps V + rho + enet + gnet`, where `enet`
nets the `eps F` terms and `gnet` the `rho` component
(`components::energy`):

- every inflow at the segment's own `eps`, and the new `rho` in `[0, V')`:
  `eps` stays and `rho' = rho + gnet`, no division;
- otherwise one division splits `E'` into `eps' V' + rho'`.

A segment's energy and its liquid leave at the same fraction, so a basin
fed by warm water ends at the mixture temperature to the sources'
rounding (5.7).

### 5.6 One substance is the kernel

A tile of one liquid at one temperature runs `step_dense`, the kernel's
code with no component in it. The frictionless scenes of the kernel's
state-hash test give the hashes of 9598ba8, before components existed
(`tests/state_hash.rs`). A Heat tile runs `step_comp`, and its volume is
the kernel's bit for bit: the liquid is the whole volume, so it moves
`x0` itself, is limited against the kernel's amount and never hands on
(`tests/subst_classes.rs`, 300 steps of gate 5's scene with every segment
at its own temperature against the same scene Uniform).

### 5.7 What the transport gates show

`tests/subst_transport.rs`:

| Gate | Expected | Measured |
|---|---|---|
| Five equal rows of a mixed dam break, tiles of 7 | every row bit-identical after every step | 400 steps, identical |
| Water and dye 1:1 (equal densities, an even amount in every segment): dam break, sloshing basin | equal in every segment after every step, by induction: same `a`, `phi`, `r`, limit and apply | 900 and 3000 steps, equal |
| Water and dye 7:3 (reported) | | dye fraction within 1.6e-3 of 0.3 (dam break, the dry front) and 4.5e-5 (slosh) |
| A gas tracer (10^6 units on 1000) in a uniform translation at `phi` = 0.3 | within `B(T) = 2 (1 + sum_(m < T-1) phi TV(b_m))` of exact upwind in every cell, every step | 2.0 units against `B(600)` = 52.0; front 939.4334 against 939.4334 |
| Dilute tracers (1 to 50 units in one cell) at `phi` 0.07, 0.3, 0.45 | the centroid trails `phi T` by `[0, L / A)` cells, `L` the links that can hold a remainder | lags 0.29 to 1.0 cells against bounds 0.52 to 2.0 |
| A warm inflow into a cold basin | the mean temperature `10^6 E / HC` is the exact mixture to the rounding of the fill and the sources; every segment within `[T0, T_in]` | 305137.684 mK against 305137.687 (bound 0.007 mK) |

The bound `B(T)`: with remainders in `[0, 1)`, `a^T - exact^T = sum_n
K^(T-1-n) D (r^n - r^(n+1))`, `K` the exact upwind step and `D` the
difference across a link, which summed by parts is at most `2 max|r| (1 +
sum_(m <= T-2) ||K^m (I - K)||)`, and `||K^m (I - K)|| = phi TV(b_m)` with
`b_m` the binomial weights of `m` upwind steps.

### 5.8 Diffusion: not built

Diffusion as an exchange of equal carrier fractions across a link (each
side sends `beta` of each of its components) moves every component by
`beta (a_s,a - a_s,b)`, Fick's law. In this component model each lane
truncates on its own, so the volumes the two sides send are sums of
truncations and differ by up to the number of liquid lanes: the exchange
moves net volume. A lake at rest with a concentration gradient would then
change its heads and start to flow, which gate 1 forbids. Keeping the
exchange volume-exact needs one lane to absorb the difference (the
carrier-block rounding the first substance round had, with its cost), or a
joint rounding of each link's lanes against a zero sum. No gate of this
phase needs diffusion, and the upwind scheme's own mixing at these cell
sizes (`u dx (1 - phi) / 2`, 0.09 m^2/s at 1 m/s on 0.25 m cells) is of
the order of turbulent mixing. So it is left out, with the joint rounding
as the way to add it.

## 6. Processes after the step

### 6.1 Where they run

After the step has applied every component, `TileSet::react` runs the
processes on the listed tiles (6.2 and 6.3). A Uniform or
Heat tile is checked without being expanded (`may_run`: a transition whose
threshold is passed, compared exactly; a single-reactant reaction; a
decay). A tile whose processes can run is written in the Mixed form, each
segment's components gathered into `Lanes`, `process::react` run on them,
written back and the tile settled. A liquid that a process makes or
destroys changes the kernel's amount exactly and is booked as converted
volume. Each segment is a pure function of itself, so the order does not
matter.

### 6.2 Transitions

```rust
react(cell: &mut Lanes, table: &Compiled, d: u128) -> Effect
```

A transition `from -> to` runs while the segment is above (or below) its
threshold `T`. It is the enthalpy method of the Stefan problem: the energy
past the threshold converts mass, and the temperature stays at the
threshold until the source substance is gone. Let `L = 10^6 (h_to -
h_from) + (c_to - c_from) T` be one quantum's latent heat at `T`, in micro
energy quanta (validation makes `L > 0` for `Above`, `L < 0` for
`Below`). The extent is

```
x = min( floor((10^6 E - HC T) / L),   energy past the threshold
         rate cap (6.3), if any,
         mass of `from` )
```

and the segment loses `x (h_to - h_from)` sensible energy. Converting `x`
lowers `10^6 E - HC T` by exactly `x L`, so after the step the segment is
at `T` to within `L / HC` mK, and the converted mass up to any step is a
closed form (gate 4, `tests/subst_processes.rs`, checks it equals the
prediction every step through the tile step: boiling from step 2496 to
19312 against `m L / P` = 16815.96 steps, held at 373150 mK, the vapour
exactly the water's mass).

A decay is a transition with no temperature condition and a rate: into a
product, or into nothing (a sink, which books its mass, its share of the
sensible energy and its content energy out of the ledgers).

### 6.3 Reactions, and where rate remainders live

A reaction runs while the segment is at or above its minimum temperature,
a substance with its required tag is present, and every reactant can
supply a whole extent. One extent consumes `nu_i` quanta of each reactant
and makes `nu_j` of each product (equal totals, by validation). The rate
is first order in the first reactant (the key), capped by availability:

```
e = min( floor((floor(m_key / nu_key) k_q + rem) / D),   rem' carried
         min_i floor(m_i / nu_i),
         E / |release|  if it takes heat )
```

and the segment gains `e x release` sensible energy, exactly.

| Option for the rate law | Analytic curve | Depends on cell size | Limiting reactant |
|---|---|---|---|
| Mass action, `k [A][B]` | second order | yes | natural |
| **First order in a key reactant, capped by the others** | **`m_key (1 - k dt)^t` exactly, while the others last** | **no** | **stops when one can no longer supply an extent** |

The rate's fraction is carried per segment and process (`Comp::prem` in a
Mixed tile, `Lanes::rems` while it runs). With it the delivered total
trails the exact sum by under one extent, and the mass follows `m_0 (1 -
k dt)^t` to within `3 nu_key - 1` quanta (gate 5 measures 0.857 quanta for
`nu = 1` through the tile step). A remainder lapses when its process
cannot run. It is progress, not mass.

| Remainder | Where | Bound | Mass or energy? |
|---|---|---|---|
| Mass under a base unit | lane `frac` | `< mass_per_unit` | mass, counted |
| A lane's flux progress | lane link remainder (5.3) | under one unit | neither |
| A rate's sub-extent progress | `prem`, per segment and active process | `< D` | neither |
| Energy under one ELU, and of the base remainders | `erem` | (3) | energy, counted |

Within a segment, processes run once each in table order, each seeing
what the previous left. An earlier row takes a shared reactant first.

### 6.4 Sources and heat (gameplay calls)

`TileSet` methods, between steps:

| Call | Does | Books |
|---|---|---|
| `add_mass(i, j, k, id, m, T)` | adds `m` quanta with sensible energy `floor(m c T / 10^6)` | `+m`, that energy plus `m h` |
| `remove_mass(i, j, k, id, m)` | removes up to `m` with its share `floor(E m c / HC)` | the negatives |
| `add_energy(i, j, k, dE)` | adds or removes energy, not below zero | what changed |
| `set_temperature(i, j, k, T)` | holds the segment at `T`: `E = floor(HC T / 10^6)` | the difference |
| `set_cell(i, j, k, &cell)` | replaces the contents (an authored state, an edit) | the difference |

Each returns what it booked and adds it to the ledgers. A source that
changes the liquid volume changes the kernel's amount exactly.

### 6.5 Views

`cell` (the exchange form: mass a substance, ascending, and the sensible
energy), `temperature_mk` (`floor(10^6 E / HC)`), `amount` and
`remainder` (the liquid volume and the liquid lanes' base remainders),
`mass`, `energy`, `class_counts`, `component_bytes`.

## 7. The ledgers

```
volume = sum over segments of the liquid base units                         i128
mass   = sum over segments and lanes of (units x mass_per_unit + frac)      i128
energy = sum over segments of (E + sum over lanes mass x h)                 i128
```

Each equals its initial value plus what reservoirs, sources, sinks and
processes booked (`Ledger`: `boundary` and `converted` volume, mass and
energy bookings), as single integers, after every step and every edit
(`TileSet::ledger_holds`, asserted after every step of every gate). Gates
1 and 2 (`tests/subst_ledgers.rs`) run 3000 steps of gate 5's scene at
level 2 with about 7500 random edits (sources of every substance at any
temperature, sinks, heat in and out, held temperatures, replaced contents,
fuel and oxygen that burn), with boiling, condensing, burning and smoke
decaying into nothing.

- Transport moves whole units of each lane and energy between segments.
- A transition or reaction moves mass between lanes of one segment with
  equal mass on both sides, and changes `E` by exactly minus the content
  energy it creates.
- A sink, a source, a reservoir's restore and a contents edit return what
  they booked.

Remainders of any kind are not mass or energy and are in no ledger.

**What the energy ledger does not count.** The kinetic energy of the flow,
its potential energy in gravity, and their dissipation by friction into
heat. At 1 m/s the kinetic energy is 0.5 J/kg against water's 1.2e6 J/kg
of sensible heat at 300 K. Counting it means the kernel books, per link
and step, the energy friction and the limiter remove; it is listed in
section 10.

## 8. The table

### 8.1 Rows

| Row | Fields |
|---|---|
| Substance | name, phase, density (g/m^3), aerosol unit, Chezy, diffusion, heat capacity (mJ/(kg K)), energy content (J/kg), decay (rate, product or none), optics, tags |
| Transition | name, from, to, `Above(T)` or `Below(T)` in mK, optional rate cap, optional latent heat (a check) |
| Reaction | name, reactants and products as (substance, mass parts), rate, optional minimum temperature, optional required tag, optional energy (a check) |

Reaction proportions are in mass parts, integers.

### 8.2 Energies are a state function

| Option | A transition or reaction energy | Perpetual heat from a cycle |
|---|---|---|
| Each row authors its energy | as authored | possible: needs a consistency check over every cycle of the row graph |
| **Each substance authors its energy content `h`** | **derived: `sum nu h (reactants) - sum nu h (products)` an extent; latent heat at `T` is `(h_to - h_from) + (c_to - c_from) T`** | **impossible by construction (Hess's law)** |

A row may state the energy it expects (`latent_j_kg`, `energy_j_kg`);
validation refuses the row if the substances' energies disagree.

### 8.3 Validation

`Table::compile` refuses, naming the row and the reason, every error at
once (gate 6, `tests/subst_validation.rs`). Each `TableError` also
references the rows it is about by kind and position (`RowRef`: a
substance, a substance's decay, a transition, a reaction, or the whole
table), so a host maps an error to where the row was authored without
reading its text. A duplicate name is one error referencing every row that
shares it; a cycle references every process row on it:

| Class | Reason given |
|---|---|
| A name that resolves to nothing | `unknown substance 'X'`, `unknown tag 'X'` |
| Duplicate or empty substance names | `duplicate substance name`, `empty name` |
| A reaction whose mass does not balance | `mass does not balance: reactants 5 parts, products 4 parts` |
| Zero mass parts, an empty side, a substance twice on one side | as named |
| A unit that breaks a ledger | zero density, zero heat capacity, an aerosol without a unit, a liquid or gas with one, `mass_per_unit x c >= 2^43`, `|h| > 2^28` |
| A rate of zero or faster than one e-fold a tick | as named |
| A threshold above 2^23 mK | as named |
| A transition that runs without energy | `Above` must take heat at its threshold, `Below` must give it |
| A cycle that runs without energy | processes all able to run at one temperature that lead back to where they started; tested once a threshold and once a gap |
| A stated energy that disagrees | as in 8.2 |
| Over 128 distinct tags, 65535 substances or processes | as named |

### 8.4 Compiled form

A process list in priority order: decays (substance order), transitions,
reactions (row order). For each substance, the processes keyed on it. A
segment's process step looks up only the substances it holds, so its cost
follows its lanes, not the table's size. Each substance carries its
`mass_per_unit`, its unit heat and its friction factor.

## 9. Cost (gate 9, measured)

`cargo run --release --example throughput` steps a 512 x 512 grid at level
0 in tiles of 32 for 200 steps after 20 to warm up. Besides the kernel's
four single-liquid scenes it runs the waves (every link moving) three more
ways: **heat** (every segment at its own temperature: 256 Heat tiles),
**mixed 2** (water and dye in varying parts: 256 Mixed tiles, two lanes
and the energy) and **mixed 4** (water, dye and brine in varying parts and
a carried gas: four lanes and the energy). The classes do not change
during a run.

The runner `gate7-components.ps1` (beside `ab-results.txt` in the
baseline folder) runs the kernel before components (9598ba8, `A`) and this
build (`C`) in turn, five rounds, each process pinned to as many cores as
threads, and records the machine's load before and after every run
(`ab-components.txt`). The machine is shared: loads were 22 to 69% at one
thread and 60 to 96% at four. Medians over the rounds, with the range:

| Scene | Threads | A, ns a column-step | C, ns a column-step | C / A | C / A paired by round |
|---|---|---|---|---|---|
| moving | 1 | 74.9 (65.5 to 103.4) | 89.3 (77.4 to 99.1) | 1.19 | 1.16 (0.86 to 1.51) |
| at rest | 1 | 83.5 (63.9 to 117.5) | 82.5 (72.9 to 104.4) | 0.99 | 1.14 (0.62 to 1.29) |
| caves | 1 | 353.5 (287.8 to 422.0) | 353.8 (287.2 to 529.8) | 1.00 | 1.00 (0.81 to 1.26) |
| waves | 1 | 123.5 (105.7 to 137.1) | 152.6 (131.2 to 190.1) | 1.24 | 1.23 (1.11 to 1.80) |
| moving | 4 | 63.5 (47.6 to 105.6) | 63.0 (49.9 to 92.1) | 0.99 | 0.89 (0.60 to 1.67) |
| at rest | 4 | 60.9 (50.4 to 68.9) | 55.8 (38.0 to 119.0) | 0.92 | 0.87 (0.57 to 2.10) |
| caves | 4 | 233.6 (203.4 to 297.8) | 214.8 (157.5 to 253.0) | 0.92 | 0.95 (0.53 to 1.04) |
| waves | 4 | 82.7 (64.9 to 98.2) | 75.4 (68.0 to 152.4) | 0.91 | 1.05 (0.69 to 2.35) |
| heat | 1 | | 541.8 (462.9 to 669.3) | | |
| mixed 2 | 1 | | 666.7 (583.5 to 776.0) | | |
| mixed 4 | 1 | | 855.1 (718.6 to 1891.8) | | |
| heat | 4 | | 351.9 (247.1 to 575.1) | | |
| mixed 2 | 4 | | 515.2 (286.2 to 680.9) | | |
| mixed 4 | 4 | | 695.3 (434.2 to 703.3) | | |

A single liquid runs `step_dense`, the kernel's arrays. At rest and in
the caves it costs what it did. Where every link moves (waves, and the
moving front) one thread is slower by a paired median of 16 to 23%, and
every waves round was slower: that is the semi-implicit friction, which
forms the reciprocal of `1 + tau` on each moving link where the explicit
law it replaced had none (9.2 measures it). At four threads, where the step waits on memory,
the difference is inside the noise. No other single-liquid work changed.

A component's cost a link, the step's time over the links (523,264) and
the quantities moved (the liquid lanes, a carried gas and the energy: 2,
3 and 5):

| Scene | 1 thread | over the waves | 4 threads | over the waves |
|---|---|---|---|---|
| heat (2 quantities) | 136 ns | 97 ns | 88 ns | 69 ns |
| mixed 2 (3) | 111 ns | 86 ns | 86 ns | 73 ns |
| mixed 4 (5) | 86 ns | 70 ns | 70 ns | 62 ns |

**Profile.** `prof_patch.py` (baseline folder) adds a timer at each phase
of `step_comp` to a copy of the crate; one pinned thread at a load of 7%
(`prof-components.txt`), ns a column-step:

| Phase | heat | mixed 2 | mixed 4 |
|---|---|---|---|
| window load, lane list, clearing | 17.0 | 21.3 | 24.1 |
| gather the lanes | 47.6 | 72.8 | 85.7 |
| friction of the contents | 12.4 | 16.6 | 21.2 |
| A: heads, amounts in transit | 10.1 | 13.7 | 17.3 |
| B and C: momentum, phi, every lane's flux, hand-on | 202.3 | 234.0 | 261.9 |
| D1: every lane's outflow | 3.7 | 6.1 | 9.3 |
| D2: every lane's limit, the energy | 42.8 | 61.1 | 92.1 |
| E: apply, write the Mixed form | 43.2 | 53.2 | 68.9 |
| settle | 1.1 | 0.6 | 0.7 |
| whole tile step | 381.3 | 480.8 | 583.1 |

The single-liquid waves took 124.5 ns in the same run. Phases B and C
dominate, and grow by about 15 ns a lane: momentum is the kernel's, but
`comp_link` reads its neighbours by explicit index rather than by
position, keeps the endpoints and the next links for the hand-on, and
forms `phi` (its reciprocal once for each upwind segment, kept in the
window). The gather and the
write grow with the lanes, as they must. Each tile's window is
`(T + 6)^2` columns for `T^2` written, so at `T = 32` every phase before
D2 does 1.41 times the tile's work; the dense path pays the same. What
would cut the component path most is a dense form of `comp_link` (the
kernel's positional neighbours, the lanes in the inner loop) and gathering
only the lanes a tile's window holds; neither changes a result. Both are
built now (9.1); the numbers above are the before column.

### 9.1 The component step by position (23a6652)

Phases B and C of the component step now run over the grid links by
position (`tiles::comp::comp_links`, the same ranges as `dense_links`),
with patches and general links computed again through `comp_link`. The
gather copies each source tile's lane rows in runs, only for the lanes
the window holds. Every recorded state hash is unchanged
(`tests/state_hash_components.rs`, recorded at 240cff4 before the change).

**Expected, written before measuring**
(`expected-cost-53d6b9e.txt` in the baseline folder). From the profile
above: the single-liquid waves cost 124.5 ns, and each added quantity
cost about 51 ns (the mixed 2 to mixed 4 differences, halved: gather
6.5, friction 2.3, A 1.8, B and C 14.0, D1 1.6, D2 15.5, E 7.9, the lane
list 1.4). With about 15 ns fixed for a component window, the expected
costs were 124.5 + 51 x quantities + 15: heat about 240 ns, mixed 2
about 290 and mixed 4 about 395.

**Measured.** The machine stayed at 60 to 100% load from another build for
the whole session, so no quiet run was possible. Two measurements were
made, both interleaved and pinned:

- Wall time, five rounds of the kept 240cff4 build (`B`,
  `throughput-new-f159faf.exe`) against this one (`C`)
  (`ab-cost-53d6b9e.txt`). Medians in ns a column-step, and `C / B`
  paired by round:

| Scene | Threads | Before (`B`) | After (`C`) | After / before, paired |
|---|---|---|---|---|
| heat | 1 | 1434.0 (900.3 to 1661.5) | 1172.3 (608.3 to 1229.7) | 0.77 (0.42 to 0.84) |
| mixed 2 | 1 | 1767.4 (900.3 to 1942.8) | 1496.6 (510.8 to 1556.9) | 0.83 (0.57 to 0.94) |
| mixed 4 | 1 | 2420.7 (1121.9 to 2586.6) | 2116.4 (1278.9 to 2200.8) | 0.91 (0.82 to 1.14) |
| heat | 4 | 294.0 (254.7 to 506.0) | 230.2 (188.7 to 292.3) | 0.84 (0.57 to 0.90) |
| mixed 2 | 4 | 334.4 (301.2 to 638.1) | 318.7 (246.8 to 393.2) | 0.82 (0.53 to 1.17) |
| mixed 4 | 4 | 482.5 (430.2 to 651.9) | 432.5 (313.8 to 588.6) | 0.75 (0.72 to 1.01) |

- The thread's own CPU cycles (`QueryThreadCycleTime`), which do not count
  time the thread is switched out, per phase, three rounds of the 240cff4
  step (`O`) and this one (`N`) with the same timers (`prof_patch2.py`,
  `prof_cycles.py`; `prof-cycles.txt`). Medians in cycles a column-step:

| Phase | heat O | heat N | mixed 2 O | mixed 2 N | mixed 4 O | mixed 4 N |
|---|---|---|---|---|---|---|
| window load, lane list | 197 | 152 | 230 | 167 | 258 | 198 |
| gather the lanes | 346 | 176 | 536 | 311 | 622 | 429 |
| friction of the contents | 87 | 81 | 110 | 97 | 135 | 120 |
| A | 79 | 81 | 101 | 98 | 119 | 119 |
| B and C, hand-on | 1189 | 1012 | 1390 | 1143 | 1573 | 1385 |
| D1 | 40 | 40 | 54 | 52 | 75 | 75 |
| D2 | 280 | 320 | 403 | 414 | 598 | 625 |
| E | 271 | 273 | 332 | 318 | 437 | 440 |
| settle | 27 | 21 | 25 | 19 | 26 | 20 |
| whole tile step | 2543 | 2184 | 3240 | 2646 | 3837 | 3436 |
| after / before | | 0.86 | | 0.82 | | 0.90 |

The single-liquid waves took 660 (O) and 596 (N) cycles in the same runs.
Both measurements agree: the step is 10 to 25% cheaper, not the 37% (heat)
to 32% (mixed 4) the estimate gave. Applying each phase's cycle ratio to
the quiet profile above gives heat about 330 ns, mixed 2 about 400 and
mixed 4 about 520, against 240, 290 and 395 expected.

**The gap, by profile.** A finer timer split phase B and C and timed the
dense step's phases (`prof_split.py`, `prof-split.txt`, three rounds,
cycles a column-step):

| Part | dense waves | heat | mixed 2 | mixed 4 |
|---|---|---|---|---|
| load and A | 112 | | | |
| grid links, B and C | 501 | 844 | 997 | 1303 |
| patches and general links | 15 | 13 | 14 | 15 |
| hand-on | | 101 | 133 | 204 |

- **B and C grid links.** The gather halved as expected, but the grid
  links cost `501 + 153 x quantities` cycles (844, 997, 1303 for 2, 3 and
  5): the positional form removed the index tables (the part independent
  of the lanes is now 538 cycles against the dense 501, which carries the
  link friction and `phi`), but each quantity's flux costs 153 cycles a
  column, about 26 ns at the dense step's rate, against the 14 ns the old
  differences gave: 12 ns a quantity above the estimate, the largest
  part of the gap. The lane loop does three amount reads, a branch on `Share`,
  the liquid test and the empty test, and two writes per link and lane,
  through indexed slices with bounds checks; the dense loop reads row
  slices with none. It still does one link's lanes in the inner loop
  rather than one lane's links, so nothing in it vectorises.
- **The hand-on** sweeps every window link and lane once more: 101 to 204
  cycles, 17 to 35 ns, which the estimate left out.
- **D2 and E** did not change in this round and stay at their old cost,
  which the estimate split per quantity only. Each moving link also
  multiplies the source's `eps` by the volume flux in 128 bits, and each
  segment whose inflow came at another `eps` splits its energy with a
  128-bit division (`components::energy`). In the heat scene every
  segment has its own temperature, so every segment divides: D2 and E
  cost about 570 cycles in heat, about 30 ns more than the estimate's
  share.

The gap was closed in round six (9.3).

**Allocations.** A warm step allocates nothing. Every array the step uses
is a window's, a tile's own (kept with its capacity when the class
changes: `Comp::clear`, `settle` compacting in place, `to_mixed` refilling
in place) or the set's per-tile work (`Work` in `tiles::schedule`), all
reused from step to step; `settle` writes the stranded remainders into
the tile result's reused buffer instead of returning a new one.
`tests/allocations.rs` counts every allocation and reallocation on the
stepping thread with a counting global allocator:

- the waves at 64 x 64 in tiles of 32 as the dense step, as Heat tiles and
  with 2 and 4 components: zero over 20 warm steps, each;
- gate 5's mixed scene at level 2 (class changes, reservoirs, caves,
  burning, vapour, decay): steps 4 to 23 make 12 allocations in all (at
  most 3 in one step), and steps 424 to 443 make none.

The one case that allocates is a lane list growing: a substance entering
a tile, or a process remainder appearing in a segment, for the first
time. The capacity then stays, so the count falls to zero once a scene
has run.

### 9.2 What the semi-implicit friction costs

The waves were 16 to 23% slower at one thread after components (the
table above). To find out how much of that is friction, the kernel before
components (9598ba8, `A`) and this build (`C`) were each built with a
switch that runs the same moving and waves scenes without friction
(`F` and `G`: no Chezy factor in 9598ba8, water at Chezy 0 here). A
scratch build of this one also replaced only the factor
`W = tau / (1 + tau)` by `W = tau` (`R`, timing only: it is not the same
result), so that it forms `tau` and the decrement but no reciprocal. Each
run counts the stepping thread's CPU cycles; five interleaved pinned
rounds of all five (`ab-friction-cycles.txt`; wall time was too noisy on
this machine, `ab-friction.txt`). Medians in cycles a column-step, and
ratios paired by round:

| Scene | `A` | `F` | `C` | `G` | `R` | `A / F` | `C / G` | `G / F` | `C / A` |
|---|---|---|---|---|---|---|---|---|---|
| moving | 352 | 357 | 405 | 333 | 378 | 1.02 | 1.07 | 1.03 | 1.12 |
| waves | 496 | 486 | 677 | 447 | 537 | 1.16 | 1.54 | 0.96 | 1.26 |

In the moving scene few links move (89,549 of 523,264) and friction
barely shows. In the waves every link moves. The explicit law cost about
16% of its step (paired), about 70 cycles a column; the semi-implicit one
costs 54%, 230 cycles. Without friction this build is no slower than the
kernel before components (`G / F` 0.96, 0.78 to 1.16). So the waves'
difference is the friction.

The reciprocal of `1 + tau` is 140 of those 230 cycles (`C - R`), about
70 a moving link, as there are two links a column; forming `tau` and the
decrement is 90 (`R - G`), close to what the whole explicit law cost. The
reciprocal is a table read and two Newton steps, four dependent
multiplies, and it sits in each link's chain from the new velocity to the
rest rule and the share, so its latency adds to every moving link. The
option on the table for the vector momentum round,
`W = tau - tau^2 + tau^3` in Q32 while `tau < 2^-8`, needs no reciprocal
there; that round decides the form, and this one does not change it.

### 9.3 Round six: the energy in 64 bits, the givers' list, lanes as rows

Three changes, none of which changes a result (every recorded state hash
is unchanged):

- **The energy in 64 bits** (3df614f). `eps F` is a 64-bit product, the
  terms of `enet` are summed in 128 bits, and `E'` is split with one
  64-bit division after its range check (section 3).
- **The hand-on visits the givers phase C recorded** (0049b67), not every
  window link and lane (5.3).
- **Lanes as rows** (44c5f15). Phase C first computes a grid row's
  per-link values every lane shares (momentum, `x0`, `phi`, the upwind
  side and volume, whether the link keeps its remainders) into row
  buffers of the window, then runs each lane over the row
  (`lane_flux_row`, the flux of 5.2 without branches). D1 sums the
  outflows over row slices; D2 limits each lane over a row and forms the
  energy with the volume flux over it (`limit_rows`), then gathers each
  tile segment's nets from its four links; E applies each lane a row at a
  time (`kernel::apply_row`). Patches and general links keep the scalar
  path. Each row form is held to its scalar form on the same inputs:
  `tiles::comp::tests::lane_flux_row_is_the_link_flux` against
  `components::flux`, `tiles::comp::tests::limit_rows_is_the_link_limit`
  against `kernel::limit` and the 128-bit `eps F`, and
  `kernel::tests::apply_row_is_apply` against `kernel::apply`; the energy
  by `components::tests::energy_in_64_bits_is_the_128_bit_value` against
  a 128-bit form at and around `2^62`.

**Expected, written before measuring** (`expected-cost-round6.txt` in the
baseline folder), from the split profile of 9.1, cycles a column-step:

| Scene | Before | Energy | Hand-on | Rows | Expected |
|---|---|---|---|---|---|
| heat | 2010 | -50 | -90 | -420 | 1450 |
| mixed 2 | 2604 | -10 | -120 | -638 | 1836 |
| mixed 4 | 3747 | -10 | -190 | -1055 | 2492 |

**A measurement that compared one build with itself.** The first cycle
runs of this round showed the rows no faster than the hand-on alone. The
script that builds each commit's copy extracted it with `git archive`,
which gives the files their commit time, into a target directory the
copies shared; when only the example was patched, cargo found the
library's sources older than the library already there and kept it. The
cycle builds of those runs held one library. The profile builds patch the
library and were compiled, and they disagreed. The script now touches the
copy and cleans the package before each build; every exe below was built
that way.

**Measured.** The stepping thread's cycles (`QueryThreadCycleTime`), steps
20 to 70 of the throughput scenes, one pinned thread, five interleaved
rounds of `fa40363` (`B`), 3df614f (`E`), 0049b67 (`H`) and 44c5f15 (`L`)
(`r6c-cycles.txt`). The machine was at 33 to 100% load from other
builds. Medians in cycles a column-step, and ratios paired by round:

| Scene | B | E | H | L | E / B | H / E | L / H | L / B |
|---|---|---|---|---|---|---|---|---|
| waves (dense, unchanged) | 650 | 646 | 630 | 618 | 0.97 | 0.98 | 0.98 (0.90 to 1.08) | 0.93 |
| heat | 2230 | 2107 | 2048 | 1480 | 0.97 | 0.97 | 0.72 (0.61 to 0.93) | 0.65 |
| mixed 2 | 2647 | 2633 | 2491 | 1815 | 1.03 | 0.90 | 0.73 (0.63 to 0.99) | 0.67 |
| mixed 4 | 3588 | 3523 | 2962 | 2291 | 0.98 | 0.89 | 0.70 (0.65 to 0.98) | 0.64 |

The waves step is the same code in all four, so its spread (0.90 to 1.08)
is the noise of a run. The rows are faster than the hand-on alone on every
scene and in every round. Heat ends at 1480 cycles against 1450 expected,
mixed 2 at 1815 against 1836, mixed 4 at 2291 against 2492. A Heat tile
now costs 2.40 dense steps (1480 / 618 in the same run), against 3.43
before (2230 / 650).

**By phase.** Six interleaved rounds of the same three commits with the
phase timers (`prof_patch2.py`, `prof_split.py`; `r6b-prof.txt`), medians
in cycles a column-step. The timers add their own cost, so the totals run
above the table above:

| Phase | heat B | heat H | heat L | mixed 2 B | mixed 2 H | mixed 2 L | mixed 4 B | mixed 4 H | mixed 4 L |
|---|---|---|---|---|---|---|---|---|---|
| load, lane list | 166 | 168 | 130 | 190 | 179 | 135 | 229 | 178 | 123 |
| gather | 187 | 189 | 172 | 331 | 322 | 288 | 480 | 401 | 339 |
| friction | 85 | 92 | 83 | 104 | 103 | 93 | 133 | 116 | 104 |
| A | 86 | 90 | 82 | 108 | 104 | 94 | 132 | 118 | 105 |
| B and C, x links | 511 | 516 | 407 | 568 | 558 | 409 | 705 | 600 | 421 |
| B and C, y links | 480 | 488 | 389 | 541 | 535 | 396 | 706 | 593 | 412 |
| hand-on | 120 | 14 | 13 | 151 | 13 | 12 | 221 | 13 | 11 |
| D1 | 41 | 41 | 30 | 54 | 52 | 36 | 82 | 69 | 46 |
| D2 | 341 | 343 | 140 | 452 | 436 | 165 | 741 | 612 | 216 |
| E | 292 | 293 | 168 | 348 | 339 | 186 | 514 | 422 | 200 |
| whole tile step | 2388 | 2317 | 1685 | 2923 | 2716 | 1878 | 4022 | 3190 | 2039 |

No phase grew from `H` to `L`; every paired difference of a phase the rows
changed is below zero in every round. The hand-on fell by 107, 137 and 208 cycles (90, 120 and 190 expected) to
11 to 14: in these scenes almost no link and lane can give.
D2 fell most (200 to 380 cycles): the link-major form limited each link's
lanes and scattered each lane's net to both ends; the rows limit a lane's
row and gather each segment's nets from four row slices. The phase B and C
part independent of the lanes is about 400 cycles an axis; each quantity
now adds about 5 cycles an axis there, against about 28 before.

**What vectorised.** From the assembly of `step_comp` (`--emit asm`, the
release profile, and again with one codegen unit; the SSE2 baseline), loops
mapped to source lines through their line records:

- `lane_flux_row`, both axes: packed, two links a vector (`pmuludq` for
  `a_up phi`, `pcmpeqd` and `pcmpgtd` with `pand` and `pandn` for the
  selects), no calls and no bounds checks in the loop.
- D1's outflow over a row, D2's gather of each lane's net, `apply_row`, and
  the summary of the written links: packed.
- The limit in `limit_rows`: scalar. `kernel::limit` divides when a source
  gives more than it holds; the loop has no bounds checks.
- The gather of `enet` (128-bit) and E's sum of the volume and the limited
  test over the liquid lanes: scalar (SSE2 has no 64-bit compare). Fusing
  that sum into the apply loop, or the energy pass of `limit_rows` into
  the energy lane's limit loop, would save an estimated 1 to 3 cycles a
  column-step, far below the run's noise, so neither was done.

Moving the limit and energy loops of `limit_rows` into two functions of
their own, for the tests, made the step about 5% slower (four rounds,
paired 1.05 to 1.06 on every component scene, waves 0.98): the compiler
laid out the limit loop differently. They stay in `limit_rows`, and the
test runs `limit_rows` on a window instead.

The flux computes both of its paths (the whole share and `a_up phi`) for
every link; that is what lets it run two links a vector.

### 9.4 What the series form of the factor saves

The momentum round's first part (098fcf7) forms `W` from the series
`x - x^2 + x^3 - x^4` while `tau < 2^-7` (KERNEL.md section 7). In the
waves, every moving link is under the limit (`tau` about 6e-5).
Expected before measuring (`expected-cost-momentum-p1.txt`):
- The series removes the reciprocal's 140 cycles a column (section 9.2)
  and adds about 15 a link, about 110 a column-step.
- Waves: about 0.84 of the baseline.
- Heat: about 0.95.
- Moving: about 0.95.

The baseline is 79de7bb, the commit before. Each build ran only the
moving, waves and Heat scenes, with skipping off. The runs counted the
stepping thread's cycles at one thread, in five interleaved pinned rounds
(`ab-momentum-p1-cycles.txt`). Medians in cycles a column-step, with the
range over rounds, and the paired ratio `new / baseline`:

| Scene | 79de7bb | 098fcf7 | Ratio, median (range) | Saved, median (range) |
|---|---|---|---|---|
| moving | 310 (249-345) | 305 (238-319) | 0.955 (0.838-1.028) | 12 (-9 to 48) |
| waves | 540 (453-564) | 473 (388-497) | 0.881 (0.839-0.908) | 54 (50 to 91) |
| Heat | 1243 (1006-1291) | 1135 (996-1209) | 0.936 (0.840-1.052) | 82 (-52 to 189) |

The machine was busy: the load beside the runs was 11 to 70 %, and one
build's own rounds spread by up to 25 %.
- Waves: the saving shows in every round. It is about half of what was
  expected: 54 cycles a column-step, about 27 a moving link, where 55
  were expected.
- Moving and Heat: their medians are near the expected ratio, but the
  ranges cross 1. The rounds do not resolve the saving there.

**Why half.** The expectation took section 9.2's 140 cycles for the
reciprocal and about 30 for the series. Neither held on this baseline. A
scratch build of 098fcf7 whose factor returns `x` (`R`, no factor at
all, timing only) separates the two, and a counting build gives the
share of links on each path:
- Every factor in the moving, waves and Heat scenes took the series: 0
  of 131.8 million in the waves on the reciprocal path, the largest `x`
  5.6e-5 (2.5e-4 in the moving scene), far under the limit `2^-7`. So
  no link of the waves paid the reciprocal in 098fcf7.
- Five interleaved pinned rounds of `A` (79de7bb), `B` (098fcf7) and `R`
  (`ab-momentum-p2b-cycles.txt`, the load beside the runs 6 to 79 %),
  medians in cycles a column-step and the paired difference's median
  (range):

| Scene | `A` | `B` | `R` | `A - R`, the reciprocal | `B - R`, the series | `A - B` |
|---|---|---|---|---|---|---|
| moving | 266 | 255 | 225 | 23 (10 to 45) | 8 (1 to 37) | 11 (2 to 32) |
| waves | 473 | 442 | 345 | 82 (59 to 128) | 40 (2 to 97) | 41 (31 to 64) |
| Heat | 1175 | 1021 | 887 | 120 (85 to 307) | 44 (34 to 134) | 74 (41 to 173) |

- The reciprocal path costs 82 cycles a column-step in the waves now,
  not 140. Section 9.2's 140 was `C - R` on the build after components,
  whose waves took 677 cycles. Commits since (exact tile skipping, the
  component step's rounds) shortened the rest of the step to 540 (473
  here). The difference shows that less of the reciprocal's latency is
  exposed on this build; which other work now overlaps it was not traced
  (no asm or profile was read). The 140 was that build's figure, not a
  fixed cost of the form.
- The series costs about 40 a column-step, 20 a link: three dependent
  multiply, shift and subtract steps (about 15 cycles of latency) and the
  compare with the limit, nearly all on the link's chain from the new
  velocity to the rest rule and the share.
- So the saving is `82 - 40` = 42 in this run (31 to 64 over its rounds),
  and the earlier run's 54 lies in that range. Nothing in it is a defect:
  the expectation used a stale figure for the reciprocal and a low one
  for the series. No change follows.

### 9.5 What the settle drag costs

The momentum round's second part (35a76e7) adds the settle drag (KERNEL.md
section 7): `Lambda` while `0 < |c_old| < u_s` and the link is not driven.

Expected before measuring (`expected-cost-momentum-p2b.txt`):
- Off: the speed compare is false (`settle_ct` 0); with the driven test
  and the select, at most 3 to 5 cycles a link, so 1.01 to 1.02 against
  part 1 (098fcf7), under the rounds' noise.
- On, at 30 mm/s and a quarter a second: `Lambda` is under the series
  limit at level 0, so no link changes form. It adds the add on the
  dragged links. A link leaving rest takes no drag, so no factor is added
  there. About 1.00 to 1.01 against off.

The on build evolves a different state (its decelerating slow links slow
down), so its ratio is a cost estimate, not an A/B of one state: 521,941
links move at the end of the waves against 521,807.

The same five rounds as section 9.4 (`ab-momentum-p2b-cycles.txt`). Each
library was rebuilt from its own tree after `cargo clean -p fluids_sim`,
and every exe differs from the others (md5). Medians in cycles a
column-step, and the paired ratio's median (range):

| Scene | 098fcf7 | off | on | off / 098fcf7 | on / off |
|---|---|---|---|---|---|
| moving | 255 | 228 | 274 | 1.013 (0.861-1.096) | 0.981 (0.945-1.588) |
| waves | 442 | 453 | 463 | 1.018 (0.860-1.390) | 0.998 (0.916-1.236) |
| Heat | 1021 | 1116 | 1118 | 0.984 (0.906-1.424) | 0.977 (0.887-1.038) |

- Off and on: every median is within the expectation and every range
  crosses 1. The rounds do not resolve the drag's cost, which is what a
  few cycles a link predicts.
- The first law (155e709) measured on at 1.043 of off in the waves (1.028
  to 1.163). That law also took the drag, so a factor and a decrement,
  on every link leaving rest, and dragged driven links. The present
  condition removes both, and the excess is not seen here. It was not
  traced further, since the law it belonged to is gone.

## 10. What this does not do

- **Diffusion** (5.8).
- **A hand-on around a bend.** The hand-on follows the axis (5.3). A
  remainder where the flow turns stays on its link and clears when both
  ends hold none of the component: progress under one unit is lost, never
  mass. A trace of `A` units lags by at most `n / A` cells a bend, and the
  lag adds up over turns. The rule that removes it is in 5.3.
- **Density-driven flow** (oil over water, a salt wedge). A segment is
  fully mixed. Each lane knows its density, so a segment's mean density
  and its buoyancy terms are a sum over lanes when the kernel takes them
  (f5). Immiscible layers are separate segments in a column.
- **Compressible gas, pressure, pressure thresholds** (f5). A gas amount is
  a partial volume at the reference state, so pressure is one sum (2.1).
- **A carried component in a dry segment** does not move: with no liquid
  there is no carrier (the link is dry). A gas that flows on its own is an
  air domain's (f5).
- **Heat conduction** between segments without mass exchange.
- **Manning's depth dependence** of friction (`KERNEL.md` section 10).
- **Flow energy** in the energy ledger (section 7).

## 11. What this replaced

The first substance rounds moved a segment's contents as packets split
after the kernel's flux: a `View` over a 64-byte slot block with carried
remainders in Q48, a carrier block rounded jointly so packets summed to the
flux (augmenting paths when greedy placement failed), ghost rows that kept
an emptied slot's remainder and their evictions, a heat class with its own
split and apply, and diffusion through the packets. Each substance there
was a second transport beside the kernel's. Now the kernel's phases move
every component, so those paths are gone: `transport.rs`, `round.rs`,
`tile.rs`, the slot block and `View`, ghost rows and evictions, and their
gates and cost example. `Cell` remains only as the exchange form.
