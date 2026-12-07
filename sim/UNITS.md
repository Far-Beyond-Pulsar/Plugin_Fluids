# Integer units of the column kernel

Every quantity the liquid kernel holds or computes is an integer. This file
derives the units and widths from the requirements, gives each stored
quantity and each intermediate on the step's path its width and bound, and
states each quantity's truncation error. `src/units.rs` holds the constants
and `src/levels.rs` the remainders; their tests check the bounds stated
here. KERNEL.md section 9 derives the formulations that keep the
intermediates narrow.

## Requirements

| Requirement | Value |
|---|---|
| Finest column cell | 0.25 m |
| Coarsest column cell | tens of km (the planet's graph takes over above that) |
| Depth resolution at the finest cell | 0.1 mm or better |
| Deepest column | 11 km (the Challenger Deep is 10.9 km) |
| A planet's ocean total | Earth: 1.335e18 m^3 |
| Tick | the engine's fixed 1/60 s (`pulsar_core::TickMode`) |
| Same bits on every machine | integer arithmetic only, no floats in a kernel module |
| A step's path | 32-bit stored state, no product past 64 bits, so a GPU with 32-bit integers can run the same arithmetic |

## Heights: `i32` counts of delta = 2^-14 m

Heights (bed, floor, ceiling, head) are `i32` counts of
`delta = 2^-14 m = 0.061 mm` at every level. 2^-13 m (0.122 mm) would miss
the 0.1 mm requirement, so 2^-14 is the coarsest power of two that meets it.
A power of two keeps level changes to shifts.

The kernel's range is `|z| <= HEIGHT_LIMIT = 2^30 - 1` delta, 65.5 km about
the chart's datum. Then the difference of two heads and the depth of any
opening fit `i32` (under 2^31), and the sum of two depths fits `i64`. Earth's
relief is -11 km to +8.8 km about its reference radius, so a planet whose
chart datum is at that radius needs a sixth of the range.
`LevelConsts::height` refuses a height outside it, and the builder refuses a
floor, ceiling or initial head at the limit. A full segment's slot head
saturates at the limit (`kernel::head`), so nothing wraps.

Truncation: an authored height is rounded to the nearest delta, at most
delta/2 = 0.031 mm.

## Amounts: level units, `i32`, and a remainder in base units

The **base unit** is the finest column's area times one delta:
`(0.25 m)^2 x 2^-14 m = 2^-18 m^3 = 3.8 mL`. Totals, ledgers and hand-overs
count base units, so a coarse column's amount is the sum of its children's,
exactly (`fluids.md` section 3.5).

At level `L` the kernel counts a segment's amount `V` in **level units**: one
delta of depth over the level's cell, `4^L` base units. A free surface is
then `floor + V` and every head, floor, depth and amount on the step's path
is an `i32` count of delta. `V` is an `i32`: 2^31 delta is 131 km of depth,
twelve times the deepest column, at every level.

The part of a segment's amount under one level unit is its **remainder**
`rem`, `0 <= rem < 4^L` base units, so the amount is exactly
`V 4^L + rem`. The tile keeps it per dense column and per general segment
(`Tile::rem`, `Tile::grem`, `u64`: `4^17 = 2^34` at the coarsest level), and
not at level 0, where a level unit is a base unit. The step moves whole level
units and never reads or writes `rem`, so the step's ledger identity holds in
level units and the remainder adds a constant. A hand-over is defined on
base units (`levels.rs`):

- `split(a, L)` writes `a` base units as `(V, rem)`, `join` reads them back;
- `add((V, rem), L, d)` adds `d` base units, carrying whole level units into
  `V`;
- `coarsen` writes four segments of level `L` as one of level `L + 1`, the
  exact sum;
- `refine` shares one segment of level `L + 1` among four of level `L` in
  proportion to weights, each child within one base unit of its share and
  the shares summing exactly.

Each is pure and exact: the base units over the segments a hand-over touches
are the same before and after (`levels::tests`). `TileSet::add_base` adds
base units to one segment and books them in the ledger.

Truncation: none. An amount moves only as an integer flux that leaves one
segment and enters another, and a hand-over moves base units exactly.

## Totals: `i128` in base units

Earth's ocean is 1.335e18 m^3 = 2^78.2 base units. `i128` holds 2^48 of
them. Ledgers, domain totals (`TileSet::total`) and graph nodes are `i128`
base units. The largest column, `i32::MAX` level units at level 17, is
2^65 base units. The kernel never multiplies a total.

## Time and the level's step

A level steps `n` substeps in `2^L` ticks: `dt = 2^L / (60 n)` s, exactly.
The cell is `dx = 2^(L - 2)` m, so `dt / dx = 1 / (15 n)` at every level.
The Courant number of a speed, and so `G` below, does not depend on the
level, and a coarse level steps once for each of its finer level's `2^L`
ticks. `n` is at most `MAX_SUBSTEPS = 4096`. There are no fractional
seconds; the step count is a `u64`.

## Velocity: a Q62 accumulator and a Q30 transport velocity

A link carries the Courant number `c = u dt / dx`, a fraction of a cell a
step, as `c 2^62` in an `i64` (the accumulator). The clamp keeps
`|c| <= 1/2 = 2^61` (KERNEL.md section 4). The **transport velocity**
`c_t = trunc(c / 2^32)`, Q30, at most 2^29, is what the flux, friction and
the rest rule read. Gravity and advection add to the accumulator.

**Gravity.** A head difference of one delta changes `c` by
`G = g dt^2 delta / dx^2 = 9.80665 x 2^-14 / (225 n^2)`, stored as
`g62 = round(G 2^62)` (`LevelConsts::g62`):

| `n` | `g62` | bits |
|---|---|---|
| 1 | 1.227e13 | 43.5 |
| 4 | 7.668e11 | 39.5 |
| 64 | 2.995e9 | 31.5 |
| 4096 | 731,237 | 19.5 |

Its rounding is at most half a count, a relative 6.8e-7 at `n = 4096` and
4e-14 at `n = 1`.

**Why the accumulator is wider than the transport velocity.** In Q30,
`G 2^30 = 2856 / n^2` counts a delta, and a force rounds to zero below half
a count: Q30 alone resolves head differences only down to `n^2 / 5712`
delta, 1.8e-4 delta at `n = 1`, 0.18 delta at `n = 32`, 0.72 delta at
`n = 64` and 2900 delta at `n = 4096`. The amounts in transit (KERNEL.md
section 5) correct heads by fractions of a delta, so past a few dozen
substeps Q30 would lose them, and at the largest `n` whole slopes. In Q62,
one transit quantum (2^-16 delta) of head is `g62 / 2^16` counts, at least
11 at `n = 4096`: every force the heads resolve is resolved, at every level
and substep (`units::tests::gravity_widths_hold_at_every_level_and_substep`).
The accumulator is the one 64-bit stored quantity of a link. Small forces
accumulate in its low word until they show in `c_t`.

Resolution: `c` to 2^-62 of a cell a step; `c_t` to 2^-30, which is
1.4e-8 m/s at level 0 with `n = 1`.

Truncation: gravity is rounded to the nearest count (symmetric), advection
truncated toward zero (dissipative), friction's decrement rounded up and
clamped to `[1, |c|]` (KERNEL.md section 7).

## Friction constant

Chezy friction (KERNEL.md section 7) is `c' = c* / (1 + kappa |c_old|)`
with `kappa = Kf / h_bar`, `h_bar` in delta and `Kf = g 2^(L + 12) / C^2`
per delta of depth (`C` in m^(1/2)/s): 25.1 at level 0 and 3.29e6 at level
17 for `C = 40`. `C` belongs to a substance: its row carries the friction
factor `r = floor(2^40 g / C^2)` (`units::friction_factor`, a `u64`, at
most 2^43.3 at `C = 1`, 2^32.6 at `C = 40`), and a link gets
`Kf = r 2^(L - 28)` as a 32-bit mantissa and a shift (`LevelConsts::kf`),
relative precision 2^-31. The factor of a segment with several liquids is
their volume-weighted mean (`SUBSTANCES.md` section 5.4).

## Settle drag constants

The settle drag (KERNEL.md section 7) has two settings of the tile set
(`units::Settle`), both `u32`, in integer physical units:
- the speed `u_s` in micrometres a second;
- the rate `R` in parts per 2^24 a second.

`LevelConsts::with_settle` converts them per level in `u128`:
- `settle_ct = ceil(speed 2^30 / (15 n 10^6))`, the speed as a Q30
  transport velocity (`u dt / dx = u / (15 n)` Courant at every level),
  under 2^38.2;
- `settle_lambda = floor(rate 2^(L + 8) / (60 n))`, `Lambda = R dt` in
  Q32, under 2^51.1 (`u32::MAX` at level 17 and one substep), from below
  by under one count.

Zero in either setting makes both zero, the drag off.

## Components

A segment's substances and its energy are components the step moves with
the volume's flux (`SUBSTANCES.md` section 5). Their units and widths per
level are in `SUBSTANCES.md` sections 3 and 4: a lane's amount is in the
level's units (`i32`) with its own base remainder (`u64`) and mass under a
unit (`u32`), its link remainder is Q30 (`i32`), and the energy is `eps V +
rho` energy level units of `2^(16 + 2L)` energy quanta plus a remainder in
quanta (`u64`, `u64`, `u128`).

## Flux and its remainder

A link's flux a step is `X = h_up c_t + r` in Q30 level units: `h_up` the
upwind depth in the opening (under 2^31 delta), `c_t` at most 2^29, and the
remainder `r`, `|r| < 2^30`, carried from the last step. Then `X` is under
2^61, the integer flux `F = trunc(X / 2^30)` is at most 2^30 + 2 level units
(an `i32`), and `r' = X - F 2^30` stays on the link (an `i32`). The delivered
total never differs from the exact time integral by a unit or more. The
smallest flux carried is 2^-30 of a level unit a step. The remainder is a
debt of less than one unit, not mass: dropping it (on a dry face, a limited
face or a face at rest) changes no total.

## Widths on the step's path

Every product on a step's path is at most 64 bits wide, and every
intermediate is bounded where its inputs are built: heights by
`HEIGHT_LIMIT` (the builder and `LevelConsts::height`), amounts by `i32`
(the builder and `kernel::apply`, which refuse more), velocities by the
clamp. Nothing relies on wrapping; release and debug (overflow checks)
builds run the same gates.

| Quantity | Operands | Bound | Width |
|---|---|---|---|
| Head `ceiling + (V - cap) K` | `V - cap < 2^31`, `K < 2^31` | 2^62, saturated at `HEIGHT_LIMIT` | `i64`, stored `i32` |
| Depth in an opening, head difference | two heights | under 2^31 | `i32` |
| `2 h_bar` | two depths | under 2^32 | `i64` |
| A link's share of transit `round(r / 2^14)` | `r < 2^30` | 2^16 | `i32` |
| A segment's transit (Q16) | its links' shares | 2^18 for up to four links a side | `i32` |
| Transit head `transit x rise` | 2^18, `K < 2^31` | 2^49 | `i64` |
| Gravity input `dP 2^16 + dT` | 2^47, 2^50 | under 2^51 | `i64` |
| Gravity `whole g62`, `whole <= g_sat` | | `g_sat g62 < 2^62 + g62` | `u64` |
| Gravity `frac g62`, `frac < 2^16` | | 2^59.5 | `u64` |
| Reciprocal `recip_below` | normalised `D_n < 2^32`, seed and steps `< 2^32` | | `u32 x u32` products |
| Advection weight `m_n y` | `m_n < 2^32`, `y <= 2^31` | 2^63, then `>> 30`: Q32, at most 2^32 | `u64` |
| Advection term `w (c_k - c) >> 32` | Q32, `(c_k - c) >> 32 <= 2^30` | 2^62; four sum to 2^62 | `i64` |
| Accumulator `c + adv - gravity` | `C_MAX`, 2^62 | under 2^63 | `i64` |
| Friction `p = Kf_m c_t,old` | 2^32 x 2^29 | 2^61, then normalised to 32 bits | `u64` |
| Friction `p_n y` (reciprocal of `2 h_bar`) | 2^32 x 2^31 | 2^63, then shifted to Q32 `tau`, saturating at 2^62 | `u64` |
| Friction `W`, series (`tau < 2^25`): `x q` three times | `x < 2^25`, `q <= x` | 2^50, then `>> 32` | `u64` |
| Friction `W = tau_n y`, reciprocal of `2^32 + tau` (`tau >= 2^25`) | 2^32 x 2^31 | 2^63, then `>> 30`: Q32, at most 2^32 | `u64` |
| Friction decrement `hi W + ceil(lo W / 2^32)` | `|c*| < 2^61` in halves 2^29, 2^32; `W <= 2^32` | under 2^64 | `u64` |
| Friction and settle drag `tau + Lambda` | `tau <= 2^62`, `Lambda < 2^51.1` | under 2^63, saturated at 2^62 | `u64` |
| Component `phi` (`x0_n` times the reciprocal of `V`) | 2^32 x 2^31 | 2^63, then shifted to Q30, at most 2^30 | `u64` |
| Component flux `a phi + r` | 2^31 x 2^30, 2^31 | under 2^62 | `i64` |
| Energy with the volume `eps F` | 2^30.1 x (2^30 + 2) | 2^60.1, summed in `i128` | `i128` |
| Rest rule `2 h2 c_t^2` vs `band g62` | 2^33 x 2^58, 2^32 x 2^44 | 2^91 | two 64-bit words from `u32 x u32` products (`fixed::mul_less`) |
| Flux `h_up c_t + r` | 2^31 x 2^29, 2^30 | under 2^61 | `i64` |
| Flux transit `frac c_t >> 16` | 2^18 x 2^29 | 2^47 | `i64` |
| Integer flux, remainder | | 2^30 + 2, 2^30 | `i32` |
| Outflow sums | fluxes of 2^30 + 2 | 2^33 for four | `i64` |
| Limiter `F V / O` | 2^30 + 2, 2^31 | under 2^62 | `i64` |
| New amount `V + net` | | refused past `i32::MAX` | `i64`, stored `i32` |
| Slot stiffness `2^60 / (g62 h)` | | clamped to `[1, i32::MAX]` | `u128`, built once |
| Ledger, totals, hand-overs | | 2^127 | `i128` |

## Error summary

| Quantity | Stored as | Error |
|---|---|---|
| Amount, totals | `i32` level units plus a base-unit remainder; `i128` base units | none; exact |
| Depth | amount over the cell | none at the state's resolution (delta) |
| Bed, floor, ceiling | `i32` delta | at most delta/2 when authored |
| Velocity | Q62 Courant accumulator, Q30 transport | gravity rounded to 2^-63 a step with `G` to 6.8e-7 relative at most; advection weights under exact by at most 2^-28 relative, the update truncated toward zero; friction's `tau` under exact by four normalisations and a count, its factor `W` within `(-0.134, 1.0001)` counts of the exact quotient by the series while `tau < 2^-7`, else under it by up to `2 + 3 tau / 2^31` counts by the reciprocal, the settle drag's `Lambda` added to `tau` from below by under one count, the decrement then rounded up (the steady velocity within 1.3e-6 relative at level 0, 2.8e-8 at level 8, 1e-8 at level 17: KERNEL.md section 7) |
| Amount in transit | Q16 | under 2^-17 of a unit a link |
| Delivered flux | integer, with a Q30 remainder | under one unit at any time, against the exact time integral of `h c_t` |
| Time | step count | none |
