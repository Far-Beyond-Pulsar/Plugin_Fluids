# Integer units of the column kernel

Every quantity the liquid kernel holds or computes is an integer. This file
derives the units and widths from the requirements, says which width each
intermediate product uses, and states each quantity's truncation error.
`src/units.rs` holds the constants; its tests check the bounds stated here.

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

## Height: the quantum delta = 2^-14 m

Heights (bed, floor, ceiling) are `i32` counts of `delta = 2^-14 m =
0.061 mm`. 2^-13 m (0.122 mm) would miss the 0.1 mm requirement, so 2^-14 is
the coarsest power of two that meets it. A power of two keeps level changes
to shifts. `i32` covers +-2^31 delta = +-131 km, which holds any terrain
relative to a chart's datum (Earth's relief is -11 km to +8.8 km).

Truncation: an authored height is rounded to the nearest delta, so the
error is at most delta/2 = 0.031 mm.

## Amount: one unit = (0.25 m)^2 x delta = 2^-18 m^3 = 3.8 mL

A column's amount is an `i64` count of the finest column's area times one
height quantum. Every level uses the same unit, so a coarse column's amount
is the sum of its children's amounts, exactly. That sum is what
the hierarchy's hand-overs rely on (`fluids.md` section 3.5).

A column at level `L` has sides of `0.25 x 2^L m` and area `4^L` finest
cells. One delta of depth there is `4^L` units, so its depth resolution is
`delta / 4^L`. Depth is always the exact amount divided by `4^L`: the
amount is the state, and depth is a view of it.

Width. The deepest column, 11 km = 1.80e8 delta = 2^27.43 delta, holds
`2^(27.43 + 2L)` units at level `L`. `i64` holds 2^63, so:

| Level | Cell | Full 11 km column | Fits `i64` |
|---|---|---|---|
| 0 | 0.25 m | 2^27.4 | yes |
| 10 | 256 m | 2^47.4 | yes |
| 15 | 8.2 km | 2^57.4 | yes |
| 17 | 32.8 km | 2^61.4 | yes, 3x headroom |
| 18 | 65.5 km | 2^63.4 | **no** |

Level 17 (32.8 km) is the coarsest column level, which is "tens of km". Coarser
than that is the graph's job (`fluids.md` 3.5), and the graph holds its
node totals in `i128`.

Truncation: none. An amount moves only as an integer flux that leaves one
segment and enters another, so the total of a closed domain is the same
integer after every step.

## Totals: `i128`

Earth's ocean is 1.335e18 m^3 = 3.5e23 units = 2^78.2. `i64` (2^63) cannot
hold it, and `i128` (2^127) holds 2^48 of them. Ledgers, domain totals and
graph nodes are `i128`. The kernel never multiplies a total.

## Surface height inside the kernel: `i64` in amount units of the level

At level `L` the kernel measures every height in that level's amount units,
`delta / 4^L`, so a free surface is `floor x 4^L + amount`. The units
match, so the surface carries the amount's full resolution and lake-at-rest
comparisons are exact. The builder converts a level's `i32` heights once.

Width: every level height (floor, ceiling, head) is kept under 2^62 in
magnitude, so the difference of any two fits `i64`. `|z| x 4^L < 2^62`: up to
level 15, any `i32` height fits (`2^31 x 2^30 = 2^61`). At level 16, heights
must stay within +-65 km of the chart's datum, and at level 17 within
+-16.4 km. The bound is on positions, not on depth: a column from -11 km to
0 has `|z| = 11 km` and head 0. The builder refuses heights outside these
bounds, and a full segment's slot head saturates at 2^62, so nothing wraps.
A planet keeps its chart datum at the reference radius, so Earth needs
+-11 km.

## Velocity: the Courant number `c = u dt / dx` in Q60, `i64`

A face carries `c = u dt / dx`, a dimensionless fraction of a cell a step,
stored as `c x 2^60`. Storing the Courant number instead of a velocity
removes `dt` and `dx` from the flux. A face moves
`h_up x c` units a step, which is one multiply.

- Range: the stability limit clamps `|c|` to 1/2 = 2^59 (KERNEL.md, "Stability").
- Resolution: 2^-60 of a cell a step. At level 0 with `dt = 1/60 s` that is
  1.3e-17 m/s.
- Why Q60. Gravity adds `G x dP` a step, where `G = g dt^2 (delta/4^L) /
  dx^2` is the Courant change from one amount unit of head. `G` falls as
  `16^-L x n^-2` for `n` substeps a tick. At level 0, `n = 1`,
  `G = 2.66e-6`. At level 17, where `dt` grows with `dx`, it is about
  1e-26 a unit, and one delta of head (`4^17` units) gives `2^34 x G`.
  In Q60, that is still about 170 counts. Q30 would round it to zero, and
  coarse levels would feel no gravity from a small slope.

Truncation: each step rounds the gravity increment to the nearest count
(error at most 2^-61) and truncates the advection increment toward zero
(error under 2^-60). Both are symmetric under reflection of the grid.

## Gravity constant: a mantissa and a shift

`G` in Q60 is `980665 x 2^(50 - 4L) / (3.6e8 x n^2)` per amount unit
(`g = 9.80665`, `dt = 1/(60 n)`, `delta = 2^-14`, `dx = 2^(L-2)`). It is
computed once per level, in `u128` integer arithmetic, as `Gm / 2^Gs` with
`Gm` in `[2^61, 2^62)`, a relative precision of 2^-61. The increment is
`(dP x Gm) >> Gs` in `i128`. `|dP| < 2^63` and `Gm < 2^62` give a product
under 2^125.

## Time

There are no fractional seconds. A level steps `n` substeps a tick of 1/60
s, so `dt = 1/(60 n) s` exactly, and the step count is a `u64`. The step
policy chooses `n` per level from the Courant limit (KERNEL.md).

## Flux and its remainder

A face's flux a step is an `i64` amount, at most `h_up / 2` by the
Courant clamp. Its exact value `h_up x c + r` is an `i128`, at most
2^63 x 2^59 + 2^60 < 2^123. The integer part moves, and the fraction `r`
(Q60, `|r| < 2^60`) stays on the face for the next step. The delivered
total therefore never differs from the exact time integral by a unit or
more. The remainder is a debt of less than one unit, not mass: dropping it
(on a dry face, a limited face or a face at rest) changes no total.

## Intermediate widths

KERNEL.md section 9 derives the formulations behind these.

| Product | Operands | Width |
|---|---|---|
| Flux `h_up x c + r` | 2^63, 2^59, 2^60 | `i128` |
| Transit in the flux `frac x c` | Q20 transit, 2^59 | `i128`, truncated by 2^20 |
| A link's share of transit `round(r / 2^40)` | 2^60 | `i64` (at most 2^20) |
| Gravity `dP x Gm` and `dT x Gm` | 2^63, 2^62 | `i128` |
| Advection weight `m_n x y` | `m_n < 2^32`, `y <= 2^31` | `u64` (Q30 after `>> 32`, at most 2^30) |
| Advection `w x (c_k - c)`, four terms | Q30, 2^60 | `i128` (2^93) |
| Reciprocal `recip_below` | `D_n < 2^32`, `y < 2^32` | `u64`, one `u128` high product |
| Friction `c x abs(c)`, then `>> 60` | 2^59 each | `u128`, then `u64` (2^58) |
| Friction `(c^2 >> 60) x Kf_m x y` | 2^58, 2^32, 2^31 | `u64 x u64` products into `u128` |
| Outflow sums | four fluxes of up to 2^62 | `i128` |
| Outflow limiter `F x V` | 2^62, 2^63 | `i128` |
| Slot head `(V - cap) x K` | | `i64`, saturating |
| Ledger sums | | `i128` |

## Error summary

| Quantity | Stored as | Error |
|---|---|---|
| Amount, totals | `i64`, `i128` units | none; exact |
| Depth | amount / 4^L | none at the state's resolution (`delta / 4^L`) |
| Bed, floor, ceiling | `i32` delta | at most delta/2 when authored |
| Velocity | Q60 Courant | at most 2^-61 a step from gravity; advection under 2^-60, with weights under exact by at most 2^-28 relative; friction under exact by at most 2^-28 relative, then rounded up |
| Amount in transit | Q20 | under 2^-21 of a unit a link |
| Delivered flux | integer, with a Q60 remainder | under one unit at any time, against the exact time integral of `h c` |
| Time | step count | none |
