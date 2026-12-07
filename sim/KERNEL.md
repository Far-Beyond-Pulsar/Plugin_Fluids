# The integer column kernel

This kernel steps liquids in columns. It is `fluids.md` section 3.3's
"Columns" row and phase f1 step 2. This file derives what the kernel computes,
its stability bound, what integer truncation does to it, how flux
quantisation is handled, and the design of segments. The derivation came
before the tests. The tests assert the properties derived here, and each
test states its expected value's derivation.

Units are in `UNITS.md`. Below, every height is in delta (2^-14 m) and every
amount in the level's units (one delta of depth over a cell of the level),
so a segment's depth is its amount. The part of an amount under one level
unit is the segment's remainder in base units, which the step does not
touch (`UNITS.md`, "Amounts").

## 1. State

The layout is a column, a segment, then a link.

- **Segment**: a vertical interval of one column, `floor < ceiling`, holding
  an amount `V >= 0`. An open segment has no ceiling. A heightfield column is
  one open segment. A cave under an overhang is a second segment above or
  below it.
- **Link**: a face between two horizontally adjacent columns, joining
  segment `a` on its minus side to segment `b` on its plus side, wherever
  their intervals overlap. Its opening is `[zf, zc)` with
  `zf = max(floor_a, floor_b)` and `zc = min(ceil_a, ceil_b)`. A link carries:
  - a Courant velocity `c` (Q62 accumulator, positive from `a` to `b`),
    whose transport velocity `c_t = trunc(c / 2^32)` (Q30) the flux,
    friction and the static rule read;
  - a flux remainder `r` (Q30 level units);
  - the last step's integer flux `F`.

A flat heightfield grid is the special case of one segment a column and
one link a face. A closed wall is no link. A reservoir (fixed level) is a
segment whose amount is reset to its prescribed value after every step,
with the difference booked in the ledger.

## 2. The scheme

This is the conservative staggered scheme of Stelling and Duinmeijer (2003),
the bulk solver of Jeschke and Wojtan (2023, appendix A), in Courant units.
It adds Audusse et al.'s (2004) hydrostatic reconstruction at every link and
replaces Chentanez and Müller's (2010) overshoot clamps with an exact outflow
limiter. One step reads the old state and writes the new one. It has three
phases, and each phase reads only the outputs of the phase before it:

**Phase A, the pressure head of each segment.**

```
P = floor + V                          if V <= cap = ceiling - floor (free surface)
P = ceiling + (V - cap) * K            if V >  cap (full: the slot, section 6)
```

**Phase B, momentum at each link.** Reconstruct the head on each side of
the opening (Audusse):

```
Pa* = max(P_a, zf)      Pb* = max(P_b, zf)
ha* = min(Pa*, zc) - zf hb* = min(Pb*, zc) - zf        (flow depths in the opening)
dP  = Pb* - Pa*
```

Then:

```
c' = c - G dP                                       (gravity: G = g dt^2 / dx^2 per unit)
       + sum_k w_k (c_k - c)                        (momentum-conservative advection)
```

then the clamp `|c'| <= 1/2`, semi-implicit Chezy friction (section 7,
which only shrinks `|c'|`) and the static rule (section 5). Gravity's heads
include the amounts in transit (section 5).

Advection is Stelling and Duinmeijer's momentum-conservative form. Its
continuous form is

```
h du/dt + d(q u)/dx - u dq/dx = 0
```

Evaluated at the face, with upwind `u` at cell centres and cell-centre
fluxes `q_i = (q_{i-1/2} + q_{i+1/2}) / 2`, this gives, for a face with
`a` behind and `b` ahead:

```
du/dt = [ max(q_a, 0) (u_back - u) + max(-q_b, 0) (u_fwd - u) ] / (h dx)
```

The same holds across the face's row in the cross direction. In Courant
units, with fluxes `F` in amount a step, the weights are
`w_k = m_k / (2 h_bar)`, where:

- `m_back = max(F_back + F, 0)`;
- `m_fwd = max(-(F + F_fwd), 0)`;
- `m_down = max(F^y` of the two cross faces on the low side, summed`, 0)`;
- `m_up` is the same on the high side, negated;
- `h_bar = (ha* + hb*) / 2`.

The neighbour links are the same-axis link into `a`, the link out of `b`,
and the parallel links one row down and up. Where a column has several
segments, each is the link with the largest opening overlap. A missing
neighbour (a wall) reads as zero.

**Phase C, flux at each link.** The upwind segment is `a` if `c' > 0`,
otherwise `b`:

```
X = h_up* c_t' + r          (i64, Q30)
F = trunc(X / 2^30)         (integer amount, toward zero)
r' = X - F 2^30
```

Phase C is two functions: `kernel::share` finds the upwind side and the
link's share `x0 = h_up* c_t'` (Q30, with the amount in transit), and
`kernel::carry` adds a remainder and splits the result into the integer
flux and the new remainder. `kernel::flux` is the two together. Phases C
and D (`carry`, `kernel::outflow`, `kernel::limit`, `kernel::apply`) are
functions of one amount, one outflow and one remainder, so every conserved
component of a segment (each substance and its energy) runs through the
same functions with its own amount and remainder: a link moves the
fraction `phi = x0 / V_up` of each (`SUBSTANCES.md` section 5).

**Phase D, outflow limit and apply.** Each segment sums its outgoing raw
fluxes `O`. If `O > V`, every outgoing flux of that segment becomes
`floor(F V / O)` and its remainder is cleared, so the sum is at most `V`.
Then `V' = V - outflow + inflow`.

Every phase is a pure function of the previous phase's arrays. Each link's
flux is one integer, subtracted from `a` and added to `b`, and phase D
gathers it with integer addition, which is associative. The step runs over
square tiles, each a pure function of the old state of the tile and a halo
around it (section 8). So the result does not depend on the order of links,
segments or tiles, on the tile size, or on the number of threads (gate 5).

Each quantity is defined in one place in `src/kernel.rs`, which both storage
paths of section 8 call. A segment's head is `kernel::head`; its head change
from adding or removing one unit is `Side::rise` and `Side::fall`. The
head of the amount in transit and the static rule's bands go only through
`rise` and `fall`, so a segment with another storage relation (a coarse
level's table, step 3) changes those three and nothing else.

## 3. Properties derived from the scheme

**Exact conservation.** A link's flux `F` is one integer: `V_a` loses it
and `V_b` gains it. A reservoir's correction goes to the ledger. So
`sum V + boundary ledger` is invariant (gate 2).

**Positivity.** Phase D makes outgoing fluxes total at most `V`, so
`V' >= 0` for any `dt`.

**Lake at rest (well balanced), gate 1.** Take a state with every wet
segment at the same `P = eta`, every dry segment's floor at or above `eta`,
`c = 0`, `r = 0` and `F = 0`. Consider every link:

- Both sides wet: `Pa* = Pb* = eta`.
- One side dry with its floor above `eta`: then `zf >= that floor > eta`, so
  `Pa* = Pb* = zf`.
- Both sides dry: `Pa* = Pb* = zf`.

So `dP = 0` exactly, being integers. Advection is zero because every
`m_k = 0`. Friction is zero at `c = 0`. So `c' = 0`, `X = 0`, `F = 0`, and the
state is a fixed point bit for bit. A cell-centred scheme without
reconstruction would see `P_dry - P_wet = floor - eta` at an island's shore
and push water uphill. Reconstruction against the opening's floor `zf` is
what removes it.

**Gravity waves.** Linearised about depth `H` (`F = H c`), the
continuity–momentum pair is forward–backward on a C-grid:
`V' = V - H (c'_{i+1/2} - c'_{i-1/2})`, `c' = c - G (V_{i+1} - V_i)`. Its
dispersion relation is

```
sin(omega dt / 2) = nu sin(k dx / 2),   nu = sqrt(G H) = sqrt(g H) dt / dx
```

It is neutrally stable for `nu <= 1` in 1D and for `nu sqrt(2) <= 1` in 2D.
Gate 4 checks the sloshing period against this relation, and against the
continuous `T = 2 L / sqrt(g H)` to within the relation's offset
`(k dx)^2 (1 - nu^2) / 24`.

## 4. Stability bound

- **Waves**: `sqrt(g h) dt / dx <= 1/sqrt(2)` (2D forward–backward).
- **Advection**: `c'_adv = (1 - sum w) c + sum w_k c_k`. If `sum m_k > 2 h_bar`,
  the weights are divided by `sum m_k` instead, so `sum w <= 1` always. The
  update is then a convex combination, which cannot create a new extremum of
  `c`: monotone, unconditionally.
- **Velocity**: `|c| <= 1/2`. Upwind transport needs `|cx| + |cy| <= 1`. The
  clamp is a guard; the step policy keeps a correctly stepped flow
  under it.
- **Positivity**: unconditional, from the outflow limiter. A flow stepped
  by the policy below gives at most `4 nu h < h` a step, so the limiter
  never acts on it. It guards against steps the policy did not choose,
  and against velocities set from outside (gate 5 reaches it with cells
  kicked outward at the clamp on all four faces).

**Step policy** (the caller's, per level): choose substeps `n` so that
`(|u| + sqrt(g h)) dt / dx <= 1/2` over the awake columns. This covers both
the wave bound and the clamp, since at a dry front (Ritter) `u = 2 sqrt(g h0)`
and `sqrt(g h) = 0`. The tests choose `n` this way.

## 5. Integer truncation and flux quantisation

Truncation sources, and what each does:

1. **Gravity increment** rounded to the nearest Q62 count, symmetric. Error
   at most 2^-63 of a cell a step; `G` itself is rounded to a relative
   6.8e-7 at most (`UNITS.md`, "Velocity").
2. **Advection increment** truncated toward zero. Under 1 count a step.
   Toward zero is dissipative, never amplifying.
3. **Flux** truncated to an integer, with the fraction carried in `r`.

Without (3)'s remainder, a face whose `h c` stays below one unit a step
would move nothing for ever, even with momentum. Take a 1 mm film at
level 0 (16 units): it needs `c >= 1/16`, which is 3.75 m/s with
`dt = 1/240 s`, before a single unit moves. The water would be "sticky".
With the remainder the delivered flux is the time integral of `h c` to
within one unit, at any velocity.

**Amounts in transit.** The remainder bounds the *cumulative* flux error,
but that alone is not enough. Suppose the heads the momentum sees were the
integer amounts. Each step, every face's delivered flux would differ from
`h c` by up to one unit. Each segment's surface would then carry a
bounded, broadband error that changes every step, forcing every mode of a
scheme that is neutrally stable (forward–backward, section 3).

Bounded random forcing of an undamped oscillator grows its amplitude as
the square root of time. The grid-scale modes, which nothing damps at low
velocity, random-walk. This was measured: in the sloshing basin of gate 4
(2 m deep, 1 cm seiche, 0.25 m cells), grid noise reached about 50 units
(3 mm) in 2000 steps, and the basin's energy grew by 60 %. Turning the
static rule off did not change it. Its cause is the quantised heads, not
the rule.

The remainder is exactly the fraction of a unit the exact flux has
already moved past the integer delivered. So a segment's effective amount is

```
V_eff = V + (sum of r on links into it - sum of r on links out of it) / 2^30
```

Phase A computes it. Gravity uses the effective heads, with the fraction
at 2^-16 of a unit (`K` times it above a crown). The flux uses the effective
upwind depth while the surface is inside the opening. Then
`V_eff' = V_eff - sum h_eff c` exactly, so the effective state follows the
real-valued scheme to the velocity's rounding. The integer amounts
stay the authoritative, exactly conserved state. Each differs from its
effective value by less than one unit per link, and the in-transit
fractions sum to zero over the domain. With every remainder zero (a lake at
rest), `V_eff = V` and section 3's fixed point is unchanged.

**Rest and the residual slope.** Amounts are integers, so two cells of a
lake cannot hold equal levels unless their total divides evenly. An exact
gravity force would then never stop: an odd unit rocks between two cells
for ever, the fluxes are never zero, and a tile could never sleep. The
discrete potential energy settles it. Moving the top unit of a column at
`P_h` onto a neighbour at `P_l` changes the potential by
`(P_l + 1/2) - (P_h - 1/2) = 1 - dP` (in `g` times unit squared). So a
transfer lowers the energy only if `dP > 1`, and at `|dP| <= 1` no single
transfer can.

The general form covers full segments. Let `s+` be the head rise from
adding one unit to a segment: 1 for a free surface, `K` for a full one.
Let `s-` be the head fall from removing one: `K` above the crown, 1 at or
below it. Moving one unit from `a` to `b` changes the potential by
`(Pb - Pa) + (sa- + sb+) / 2`. That transfer is downhill only if
`2 (Pa - Pb) > sa- + sb+`. The reverse is downhill only if
`2 (Pb - Pa) > sb- + sa+`. For two free surfaces both bands are 2, which is
`|dP| <= 1`.

The rule (phase B, "static"): if neither transfer is downhill, and the
face's kinetic energy after the step is below the smaller band's energy
`band_min / 2` (one unit across the cheaper half-band), then `c' = 0` and
`r' = 0`. In Courant units that energy condition is
`h_bar c'^2 < G band_min`; for two free surfaces, `h_bar c'^2 < 2 G`.

- A face at rest with `|dP| <= 1` stays at rest. It would gain `c' = G`,
  and `h_bar G^2 < 2 G` holds whenever `nu^2 = G h_bar < 2`, which the step
  policy always gives.
- A moving face keeps the exact force at every `dP`. A seiche of 4 units a
  face is not damped by a dead band.
- Every state with all `|dP| <= 1` is at rest, so a rest state exists for
  any total. Two basins that equalise can hold zero flux (gate 6).

The residual this can leave is at most one unit of head a face, one delta.
That is a slope of `delta / dx_L = 2^-12 / 2^L` (0.24 mm a metre at the
0.25 m level, 0.12 mm a metre at 0.5 m). A surface tilted by 2.4e-4 rad turns a
reflection by 0.03 degrees, under the eye's acuity at any distance. The
presentation tier draws its own surface over the cells in any case. A
smooth tilt larger than this can freeze only if every face of it is under
one unit at the moment its velocity is under the energy quantum. A flow is
stopped only below `u = delta_L sqrt(2 g / h)`: 0.27 mm/s at 1 m depth at
level 0.

The tests do not assume a tilt never forms. Gate 6 measures the residual
spread of two equalised basins and reports it against this bound.

**Every state comes to rest, by a bound.** No state moves for ever:
semi-implicit Chezy friction (section 7) takes `kappa c* |c_old| / (1 +
kappa |c_old|)` a step (`kappa = Kf / h_bar`), computed from below by at
most a fraction `eps` of it and rounded up to at least one count while
`c != 0`, and advection and the limiter only remove energy. `eps` at a
speed `c` is `tau`'s loss (four normalisations of `3 x 2^-31`, one count
of `tau`'s Q32, one count of `c_t`) plus the series factor's shortfall
(`t + 2^32 t^5` counts of `W`, section 7), with `tau = kappa c`; it falls
as `c` grows, so its value at the threshold holds above it. Near the
threshold `tau` is a few counts: about 11 to 21 in gate 6's basins, so
`eps` is 0.05 to 0.09 there. Friction alone brings any amplitude under
`c_th = sqrt(G band / h_bar)`, the static rule's threshold, within
`N = 3 pi (1 + kappa / 2) / (4 kappa c_th (1 - eps))` steps whatever the
start (an oscillation's amplitude obeys `dA/dn <= -(1 - eps) (4 / 3 pi)
kappa A^2 / (1 + kappa / 2)` with `A <= 1/2`), and then every face meets
the rule. With the worst link (`h_bar` the deepest opening, band 2) this
is the bound gate 6 asserts: 3.99e7 steps for its sealed chamber and
1.03e9 for its basins, against 12,114 and 213,744 measured (11,657 and
195,051 with the reciprocal form of the factor, 19,056 and 198,665 with
the explicit decrement). The bound before the series form took `eps =
2^-13` from `c_t`'s truncation alone and left out `tau`'s own count and
the reciprocal form's counts of `W`, which near the threshold were 5 to
20 % of the decrement; the measured times were far under either bound.
The margin is the
advection, which relaxes a face toward resting neighbours by
`h_up / (2 h_bar)` of the difference a step (the chamber's last motion is a
ring of full segments circulating against resting ones), and the larger
band (`2K`) of faces between full segments. So the rule needs no change:
the first kernel's chamber failure (no rest in 20,000 steps) was a window
too short for that ring, not a state that never rests.

**A film the remainders owe (measured; open, the momentum round's).** The
bound above assumes gravity stops forcing a face whose amplitude friction
has brought down. A film breaks that. `tests/thin_film_drain.rs` (ignored
in the suite) rebuilds the scene and reproduces ten consecutive steps of
every link bit for bit through `momentum_keep`, `share`, `phi` and `carry`.
The scene: level 2, one substep, a lake poured over rough ground. After
60,000 steps a column with floor 9,491 holds 2 units (1 water, 1 dye) above
a lake whose head is 9,080. Three wet links leave it, each with opening
floor 9,491, `h2 = 2` and `|dp| = 2`. Its links' lane remainders already owe
it 130,723 Q16 of its 131,072. Gravity and the share both read the effective
head `e = 2 x 2^16 + transit`, which is 349 Q16, not the depth.

- The share is `x0 = h_up c_t + trunc(transit c_t / 2^16)`, which is
  `ceil(e c_t / 2^16)` to one count. At `c_t = 12,878` that gives 69.
  `phi = x0 / V` gives 34, and each lane moves 34 Q30 a link a step.
- `e` falls one Q16 count for every 2^14 Q30 the six lane-links gain, so
  `de/dn = -6 phi / 2^14`. The film's flow and its head decay together,
  e-folding in about `2^31 / (6 c_t)` steps. Measured `e`: 349, 192, 121,
  85, 65, 51, 43, 36 at 20,000-step intervals, then 31 from step 400,000
  on.
- A whole unit leaves only when one lane's remainder on one link reaches
  2^30. The nearest (dye toward the -y side) is at -820,400,182, which is
  253,341,642 short. Everything the film can still pay before `e` reaches
  0 is `e 2^14` = 5,718,016 Q30 over all lanes and links. No lane can get
  there, so no unit ever leaves.
- At `e = 31`, `c_t = 3,801`: `x0 = 2` and `phi(2, V = 2) = 0`, because the
  reciprocal is taken from below. Every lane then moves 0 and the
  remainders freeze. Gravity's `G e` (5,803,095,431 Q62) balances friction
  where the transport velocity crosses 3,801 and 3,800. So `c` stays near
  `3,801 x 2^32` for ever: -0.36 counts a step on average, measured over
  3.2 million steps.
- The static rule reads the integer heads (`2 |dp| = 4 > band 2`), so it
  never applies. The film's links move for ever, carry nothing, and keep
  four tiles awake.

So step 3b's "one unit per 7.7e7 steps" was wrong: it divided 2^30 by a
rate that decays to zero. The film does not drain at all. The law's rate is
the measured rate step by step. What is open is the rule, not the
arithmetic: the static rule ignores the amount in transit, which the
gravity and share terms do read. The film's 2 units are owed in fractions
spread over 3 links x 2 lanes, each below one unit.

**Rest with the settle drag.** With the drag on (section 7), the bound
has two parts:
- Friction alone takes every amplitude under the settle speed `u_s` by
  the bound above with `c_th` replaced by `u_s`, `N1`.
- From there every link is under `u_s`. A linear mode is dragged on its
  decelerating steps, so its amplitude falls by about `(1 +
  Lambda)^(-1/4)` a step, half the rate of a drag on every step. `N2` is
  the step count of the mode's exact 2 x 2 map with that switch
  (section 7, "Oscillations") from `u_s` to `c_th`.

So rest comes by `N1 + N2`. After the last step with a link at or above
`u_s`, rest comes within `N2 + pi / omega`: the amplitude is at most `u_s`
once the velocity has peaked, within half the slowest period.

`tests/settle.rs` measures:
- Gate 6's basins at 30 mm/s and a quarter a second (`Lambda = 2.1e-3`,
  the slowest mode's `omega = 8.3e-3` a step) rest at step 34,922, against
  213,744 without the drag:
  - bound `N1 + N2` = 4,788,755 + 10,552 (a drag on every slow step
    would give `N2` = 5,129);
  - the last fast link is at step 32,692, rest 2,230 steps later
    (bound 10,933).
- A frictionless 32 m basin with a 1 cm seiche (22 mm/s, under `u_s`
  from the start, `Lambda / omega` = 0.575) rests at step 3,704 (`N2` =
  5,074; 2,361 with the drag on every slow step). Without the drag it
  still moves after 50,740 steps.

`N1` stays loose for the reasons given above. `N2` is an upper count: the
measured rests come sooner, since the static rule and friction also act
and the modes the drag leaves behind are not all the slowest one.

**Stiction at turning points.** The rule is local, so it cannot tell a
region that is flat to one unit at the turning point of a resolved wave
from a region at rest. At each turning point of a seiche, the faces near
an antinode whose slope is under one unit stop. They move again when the
surface beside them has changed by two units. That lengthens the period
by at most `2 f t_f / T`, where:

- `f = 2 N / (a_units pi^2)` is the stopped fraction;
- `t_f = sqrt(4 / (a_units omega^2))` is the longest stop.

Gate 4 measured a period long by 3.8e-4 for a 1 cm (164-unit) seiche at
0.25 m cells. With every slope at least two units (0.25 m on 20 m), it
matched the scheme's dispersion relation to 5.7e-5. The effect is one unit
of the state's resolution, and it shrinks as `1/4^L` with the level's
unit.

**Full segments at rest.** A full segment's head moves in steps of `K`, so
a link touching one rests within `(K + 1) / 2`, and a link between two full
segments within `K`. Two basins joined by a full passage of `M` links can
therefore rest with levels differing by up to
`(K + 1) / 2 + (M - 1) K + (K + 1) / 2`. With `K = 45` (a 0.5 m passage at
level 0, `n = 2`) that is 2.7 mm a link. The slot's head resolution is
`K`: a wider slot (smaller `K`) resolves heads more finely but stores more
water above the crown and carries slower pressure waves. The derived `K` is
the stiffest slot the step can carry. Gate 6 reports the measured
difference against this bound.

## 6. Segments: a full segment's pressure head

A segment under a ceiling that is full no longer has a free surface. Its
pressure is set by the water around it (a submerged passage under a wall),
not by its own amount. Water is incompressible, so the head of a full
region is a Lagrange multiplier of `V <= cap`. Four ways to get it:

| Option | How | Cost | Breaks |
|---|---|---|---|
| Pressure Poisson / projection over each confined region | Solve for the head that keeps every full segment at `cap` | A global implicit solve each step, over regions that merge and split | Not local, not cheap. Exact integer solves need iteration to convergence, so bit-identical results across thread counts need a fixed iteration order and count. |
| Semi-implicit subgrid (Casulli 2009, Casulli and Stelling 2011) | A mildly nonlinear system in the heads, `V(head)` capped at `cap`, solved by nested Newton | One sparse solve a step, large `dt` | The best published treatment of free and pressurised flow in one model, and implicit. It needs a linear solver in the kernel and gives up locality. It belongs with a later implicit coarse-level stepper, not the explicit tile kernel. |
| Two-component pressure (Vasconcelos et al. 2006) | Like a slot, but lets a full conduit's head fall below its crown (sub-atmospheric) | Local, explicit | Needs an elastic pipe-wall model for the negative branch. A siphon is the case it adds. |
| **Preissmann slot** | A narrow vertical slot above the ceiling: amount above `cap` raises the head by `K` per unit | Local, explicit: it is the same kernel | Pressure waves travel at a finite speed set by the slot, not at the speed of sound. No sub-atmospheric heads. |

**Choice: the slot, its width derived from the step's Courant limit.** It is
the only option that keeps the tile kernel local, explicit and integer, with
the order independence of section 2. A full segment is then just a segment
whose head rises steeply with amount. The links, fluxes, ledger and
reconstruction are unchanged. A cell joined to the world by a passage, as
in gate 6, has the same code path as a lake.

**Slot width.** Linearised, a full segment of height `H` with head
`P = ceiling + K (V - cap)` carries waves at `a^2 = g K H` (in the units
above, Courant `sqrt(G K H)`). The slot is set to the step's Courant target,
`K = floor(1 / (4 G H))`, so `sqrt(G K H) <= 1/2`. This is the stiffest slot
the explicit step can carry. A wider slot (smaller `K`) would store more
water above the crown and give slower, less accurate pressure transients for
no gain. A narrower slot would be unstable. `K` follows from `G` and `H`
and is not tuned.

**Error.** The steady state is exact: at rest, heads are equal across every
link (`|dP| <= 1`), full or not, so two basins under a wall reach the
level they would with a rigid pipe. The water stored above the crown is
`(head - ceiling) / K` units a full segment. It is counted in the amount
and so in the total, and the presentation draws the segment as full.
Transients are wrong in one way: a pressure change crosses a confined
region at `dx / (2 dt)` instead of the speed of sound, so a long pipe
responds `L / (dx/(2dt))` late. A siphon (head below the crown) is not
represented. A full segment that loses amount becomes a free surface
with an air pocket at its top.

**Links under a ceiling.** The opening `[zf, zc)` bounds the flow depth:
`h* = min(P*, zc) - zf`. A passage whose upstream head is above its roof
flows with its full height. Reconstruction uses `zf` as for an open link.
A pressurised passage at rest between two basins at the same level has
`Pa* = Pb*` and zero force, as an open face does.

## 7. Friction

**Law.** Chezy, `du/dt = -g u |u| / (C^2 h)`, with `C` a property of each
substance (its table row's `chezy`; 0 is frictionless). A row carries it as
the friction factor `r = floor(2^40 g / C^2)` (`units::friction_factor`:
2^32.6 at `C = 40`). A segment's factor is the volume-weighted mean of its
liquids' factors (the only liquid's exactly), and a link's is the mean of
its two segments', or the wet side's when one holds no liquid
(`components::link_friction`). A one-substance tile uses its substance's
factor. The link gets it as `Kf = r 2^(L - 28)` per delta of depth, a
32-bit mantissa and a shift (`LevelConsts::kf`, under 2^-31 lost).

**Form: semi-implicit** (Bates, Horritt and Fewtrell 2010, the LISFLOOD-FP
form):

```
c' = c* / (1 + kappa |c_old|)        kappa = Kf / h_bar
```

with `c*` the velocity after gravity, advection and the clamp, and `c_old`
the link's velocity at the start of the step. The explicit decrement
`kappa c |c|` it replaced exceeds `|c|` once `kappa |c| > 1`. `Kf` grows as
`2^L`, so a 1 m opening at level 17 has `kappa` = 200 a Courant; the clamp
that kept the explicit decrement from reversing the flow then set `c` to
zero every step, and the level-17 cave of `tests/widths.rs` never filled.
The semi-implicit form only shrinks `|c|`, never reverses it, and at a
fixed point `c = (c + G') / (1 + kappa c)` gives `kappa c^2 = G'`: the
Chezy steady state, at any `kappa`. Where `kappa |c|` is small it equals
the explicit form to first order. A fully implicit `c' (1 + kappa |c'|) =
c*` needs a square root a link, and an exponential decay an integer
exponential; both have the same fixed point, so the division is kept.

**Integer form** (`kernel::friction`). With `c_t = c / 2^32` (Q30),
`tau = kappa |c_old|` in Q32 is `8 Kf c_t,old / (2 h_bar)`:

- `p = Kf_m c_t,old` (under 2^32 x 2^29), normalised to 32 bits;
- times the reciprocal of `2 h_bar` (`fixed::Recip`, the one advection
  shares; under 2^31), a `u64`;
- shifted to Q32, saturating at 2^62.

Then the factor `W = tau / (1 + tau)` in Q32 (`kernel::factor`), and the
decrement is `ceil(|c*| W / 2^32)`, formed from the two 32-bit halves of
`|c*|` (under 2^61), clamped to `[1, |c*|]` (`kernel::decrement`). Every
product is at most 64 bits. No friction acts while `c_old` is zero (`tau`
is zero); a `tau` under one count takes one count of `c`.

**The factor: two evaluations of one function.** `W` is formed one of two
ways, chosen by the size of `tau` alone:

- `tau < T = 2^-7` (Q32 `2^25`, `kernel::SERIES_LIMIT`): the alternating
  series `W = tau - tau^2 + tau^3 - tau^4` in Horner form,
  `q1 = x - x^2`, `q2 = x - x q1`, `W = x - x q2` with `x = tau` in Q32 and
  each product `x q` (both under 2^25) truncated to Q32
  (`kernel::factor_series`). Three products, no reciprocal.
- `tau >= T`: `tau` normalised with `2^32 + tau` and multiplied by that
  sum's reciprocal (`fixed::Recip`), as before (`kernel::factor_recip`).

*Term count and `T`.* With `k` terms the first omitted term is
`t^(k+1) / (1 + t)` (`t = tau`), under one count of Q32 while
`t^(k+1) < 2^-32`: `t < 2^-10.7` for two terms, `2^-8` for three, `2^-6.4`
for four, `2^-5.3` for five. `T` is the largest power of two under that.
Each term costs one dependent multiply, a shift and a subtract (about 5
cycles); the reciprocal it replaces costs about 70 cycles a link (section
"Cost"). Four terms cost one multiply more than three and cover twice the
`tau`. With `C = 40`, `tau = Kf |c| / h_bar` is about `2^(L - 13.3) u /
(n h)` for a speed `u` in m/s over a depth `h` in m (`Kf = 2^(L + 4.65)`
per delta): the friction test's links have `tau` = 1.8e-4 at level 0
(0.5 m, 0.88 m/s), 2.3e-2 at level 8 (2 m, 1.8 m/s) and 1.6 at level 17
(10 m, 1.36 m/s). So a typical moving link takes the series at levels 0 to
about 6 (a 1 m/s flow in 1 m of water) and the reciprocal at coarse levels,
where `tau` grows as `2^L`; slow flows take the series at every level.
Four terms are built.

*The series' error.* Write `Q1 = x - x^2 / 2^32`, `Q2 = x - t Q1` and
`S = x - t Q2 = 2^32 (t - t^2 + t^3 - t^4)`. The first truncation puts
`q1` in `[Q1, Q1 + 1)`; the second puts `q2 - Q2` in `(-t, 1)` (it removes
`t (q1 - Q1) < t` and loses under one count); the third puts `W - S` in
`(-t, 1 + t^2)`. The series' remainder is `S - W_exact = -2^32 t^5 / (1 +
t)`, in `(-2^32 t^5, 0]`. So the series form lies within `(-(t + 2^32
t^5), 1 + t^2)` counts of the exact quotient: under `-0.134` and `1.0001`
counts below `T`, mostly above it. Measured over every `x` within 2^20 of
`T`: -0.124 to 0.887 counts.

*The reciprocal's error, and the two forms at `T`.* For `tau < 2^32` the
reciprocal form normalises `2^32 + tau` and `tau` by one bit, which drops
`tau`'s low bit from both (under one count of `W`), the reciprocal is
within 3 counts in `2^31` from below (`3 tau / 2^31` counts of `W`), and
the product is truncated (one count): it is never above the exact quotient
and within `2 + 3 tau / 2^31` counts under it. At one `tau` under `T` the
series exceeds the reciprocal by an integer from 0 to 3 counts (`3 + 2^-14
+ 3 / 64` at `T`, less the series' `-0.134`); measured at most 2. That is
`9e-8` of `W` at `T`. `tests/friction.rs`
(`the_two_forms_of_the_factor_agree`) checks both forms against the exact
quotient in 128 bits over every `tau` within 2^20 of `T`, and the
decrement against `|c*| tau / (1 + tau)` for a million pseudo-random
`(|c*|, tau)` under `T`: within `(-|c*| (t + 2^32 t^5), |c*| (1 + t^2) +
2^32)` in counts of `2^-32` of a count of `c`, at least one count and at
most `|c*|`.

**Properties.** The law's properties hold for either form and do not
depend on how close `W` is: the decrement is formed from `|c*|` and
clamped to `[1, |c*|]`, so friction only shrinks `|c|`, takes at least one
count, and never reverses a flow; it is applied as `c* - sign(c*) dec`
with the sign as a mask, not a branch, and every input is a magnitude, so
a mirrored link steps to the negated velocity bit for bit
(`friction_is_mirror_symmetric`); its fixed point is Chezy's within the
bound below. The two forms meet at `T` without a gap larger than 3 counts,
so the factor is not monotone in `tau` across `T` by at most 2 counts; the
law needs no monotonicity there.

**Error.** `tau` is under exact by its 32-bit normalisations (`Kf`, `p`,
the reciprocal of `2 h_bar` and `tau`'s own, each under `3 x 2^-31`
relative), one count of `tau` in Q32 and one count of `c_t,old` (Q30).
With the series form `W` is then within `1 + t^2` counts of the quotient
of that `tau`. With the reciprocal form it adds a fifth normalisation (the
reciprocal of `1 + tau`), one count of `W` and two counts of `tau` from its
shift to the exponent of the reciprocal of `2^32 + tau` while `tau` is
under one. The decrement's rounding up adds two counts of `c`.
`kappa c^2 = G'` halves each relative error in the steady velocity. The
constants add half of `g62`'s rounding and of `r`'s. `tests/friction.rs`
derives this bound from the run's integers with the form the run uses and
measures, against `C sqrt(h S)`:

| Level | Case | Form | One link from rest | Bound | Sloped channel, tile step | Bound | Bound, reciprocal form |
|---|---|---|---|---|---|---|---|
| 0 | 0.5 m, S = 1e-3 | series | 1.39e-7 | 1.30e-6 | 5.18e-7 | 1.30e-6 | 2.59e-6 |
| 8 | 2 m, S = 1e-3 | reciprocal | 1.18e-8 | 2.75e-8 | 1.26e-8 | 2.75e-8 | 2.75e-8 |
| 17 | 10 m, S = 1e-4 | reciprocal | 5.18e-9 | 9.17e-9 | 6.80e-9 | 1.03e-8 | 1.03e-8 |

At level 0 the series halved the bound (2.59e-6 to 1.30e-6: `tau`'s two
shift counts and the reciprocal's count of `W` are gone) and the
measured errors fell from 1.16e-6 and 1.81e-6. Levels 8 and 17 use the
reciprocal and are unchanged, bit for bit.

Level 0's bound is the loosest: `tau` there is 1.8e-4 a step, so its Q32
count is 7.7e5. The channel test starts every link at the integer fixed
point and checks the interior (further than `t` cells from either end at
step `t`) for 100 steps: equal neighbours add no advection and equal
fluxes keep the depth, so the interior is the single link's iteration
through the real tile step, with the factor taken from the segments'
contents.

**Rest.** Section 3 derives the step by which every state rests under this
form; gate 6 asserts it.

**The settle drag.** The law with the settle drag is

```
c' = c* / (1 + kappa |c_old| + lambda)
lambda = Lambda   while 0 < |c_old| < u_s and the link is not driven
lambda = 0        otherwise
driven: c* has c_old's sign and |c*| > |c_old|
```

with `c*` the velocity after gravity, advection and the clamp, before
friction.

*What it is for.* The drag removes residual motion. That is a link
coasting with no driving head, or against one: the decelerating half of an
oscillation, or a current left in flat water. A link the head drives is
never touched. That covers a river from rest, a steady slow river, and a
film draining down a slope. Gravity adds in the direction of motion before
friction removes, so `|c*| > |c_old|` on every step of such a link, at any
speed and from rest.

*The condition before this one.* The first law built took `lambda =
Lambda` at every speed under `u_s`, `c_old = 0` included. A flow from rest
then settled at `g S / R` whenever that was under `u_s`. At `u_s` = 30
mm/s that froze every slope under 0.31 % at `R` = 1/s, and under 1.2 % at
4/s, which includes lowland rivers (slopes 1e-4 to 1e-3). It also had a
second fixed point above `u_s` (a two-speed band). Both are gone. A
driven link only ever sees the drag-off law, so under steady forcing
there is one fixed point, Chezy's.

*Settings.* The settle speed `u_s` and the rate `R` (`Lambda = R dt`)
belong to the tile set (`units::Settle { speed_um_s, rate }`,
`TileSet::set_settle`):
- the speed is in micrometres a second;
- the rate is in parts per 2^24 a second, as every rate is
  (`SUBSTANCES.md` 2.5);
- the crate ships no values: zero in either setting is off, the
  default;
- off, the law is the one above with `lambda = 0`, bit for bit.

They are not a substance's. The drag is how the set ends motion a
presenter cannot show, and it is the same for every liquid. Like any
change of the level's constants, setting it queues every tile that holds
anything at the next step (section 10).

*Per level* (`LevelConsts::with_settle`, beside the other constants, in
integers):
- The speed becomes a transport velocity. `u_s dt / dx = u_s / (15 n)`
  Courant at every level, so `settle_ct = ceil(speed 2^30 / (15 n 10^6))`
  in Q30, and `|c_t| < u_s` exactly when `|c_t| < settle_ct`.
- `Lambda = R dt = rate 2^L / (2^24 60 n)`, so `settle_lambda =
  floor(rate 2^(L + 8) / (60 n))` in Q32.

At one substep and a rate of one a second, `Lambda` is 1/60 at level 0,
4.3 at level 8 and 2,185 at level 17. It passes one at coarse levels,
where one step is minutes long. The form is a division, stable for any
`Lambda`: it only shrinks `|c|`.

*Integer form.* The test is exact on the Q62 values:
`(c* ^ c_old) >= 0 && |c*| > |c_old|` is "driven". Together with `c_old !=
0` and `|c_t,old| < settle_ct` it selects `Lambda` or 0.
`x = tau + Lambda` (Q32, saturating at 2^62) goes through the factor and
the decrement of friction: `c' = c* - sign(c*) ceil(|c*| W(x) / 2^32)`.
Nothing else changes. Every input is the link's own state before the
step, so the drag is a pure function of the window. It is symmetric
under negation, since the test compares signs and magnitudes.

It costs, a link:
- the speed compare and a select when off;
- the compare of `c*` with `c_old` when on;
- an add and a minimum on the links it acts on.

A frictionless liquid (`kappa = 0`) takes `x = Lambda`.

At coarse levels `x` passes 2^32 (`Lambda` over one). There the
reciprocal form's error is no longer the one in section "Error".
`D = 2^32 + x`, normalised by its shift `e`, is exactly `2^(32 - e) +
(x >> e)`. So the form is never above the exact quotient, and under it
by less than `2^64 2^e / (D (D - 2^e)) + 4 (x >> e) / 2^30 + 1` counts,
at most 15. Relative to the result `c* / (1 + x)` that is `15 (1 + x) /
2^32`: under 8e-6 at `Lambda` = 2,185.

*At `c_old = 0`.* No drag acts: any motion from rest is acceleration.
A restart is damped from its first decelerating step.

*Properties.*
- **No flow is reversed.** The drag only shrinks `|c|` and never reverses
  a flow. A mirrored link gives the negated result:
  `friction_is_mirror_symmetric` runs with the drag on, through a
  deceleration and a reversal.
- **Absent above `u_s`, at rest and on a driven link.** In those cases
  the result is the same bits as with the drag off.
- **Steady states are kept.** At a steady state with friction, `c' =
  c_old` and friction removed at least one count (the decrement is at
  least 1), so `|c*| = |c_old| + dec > |c_old|`: the link is driven. So
  every steady state of the drag-off law is one of the drag-on law,
  uniform or not. Under steady forcing the condition cannot alternate:
  - with any positive forcing in the direction of motion it is false on
    every step;
  - with none (`c* = c_old`), it is true on every step;
  - against the motion, it is true until the flow reverses, then false.
- **Coasting decays geometrically.** A coasting link (`c* = c_old`)
  decays as `c_old / (1 + Lambda)^k` (plus friction) to the static rule.

*Oscillations.* A linear standing mode is dragged on its decelerating
steps only. For one mode of the forward-backward step the condition is
the same at every link: the velocity is one shape times one number, and
the drag divides that number. So the mode's 2 x 2 map with the switch,
`b* = b + p a`, `b' = b* / (1 + lambda)`, `a' = a - q b'`, is exact for
it.
- **The rate.** The energy falls at half the full drag's rate, to first
  order in `Lambda / omega`. The decelerating steps are half of each
  period, and `c^2` is symmetric about the peak. So the amplitude falls
  by about `(1 + Lambda)^(-1/4)` a step.
- **The map's step counts**, against the drag on every slow step: 2.01
  times at `Lambda / omega = 0.01`, 2.03 at 0.1, 2.11 at 0.25, 2.19 at
  0.5 and 2.27 at 1. The damping shortens the decelerating quarter, so
  the ratio grows.
- **The steps to rest.** Tests use the map's step count from an
  amplitude `A` to the static rule's `c_th`, in place of `N2 = 2 ln(A /
  c_th) / ln(1 + Lambda)`.

*What it gives up.* These are stated here so that a plugin choosing the
settings knows them.

- **Driven flow is never slowed.** That includes the steady speed under
  `u_s`: a river at 1e-4 or 1e-3 from rest, a slow uniform river, and a
  film on a slope all keep the drag-off bits for the whole run.
- **What is still slowed** is motion that decelerates while under
  `u_s`:
  - Oscillations under `u_s` decay at about half the full drag's rate,
    as above.
  - A current with no driving head decays as `(1 + Lambda)^-k`.
  - A flow whose forcing drops (an inflow that stops, a river whose
    head falls) is slowed on each decelerating step while under `u_s`.
    It cannot be held below its new steady speed. Below that speed the
    link is driven again, so the drag stops. It only speeds the approach
    from above.
  - A non-uniform flow whose advection makes `|c*| < |c_old|` (a river
    widening and slowing downstream) is not slowed in its steady state.
    There friction's decrement keeps `|c*| > |c_old|`, as above. While
    it settles from above, it is slowed by at most `Lambda |c|` a step.
  - A frictionless liquid has no steady flow under `u_s` except at zero
    forcing, which is coasting, so it is slowed.
- **Fast waves.** A wave of velocity amplitude `A > u_s` passes through
  `|c| < u_s` twice a period. The drag acts on its decelerating side of
  the zero crossing only, before the velocity reverses. With `Lambda <<
  1` it loses `4 R u_s^3 / (3 A^3 omega)` of its energy a period (`omega`
  in rad/s), half of the earlier law's.
- **Overdamped reversals.** With `Lambda >= 1` the drag is overdamped on
  those steps. A wave decelerating through `u_s` is cut almost to rest
  on its first dragged step, then driven again by the head. A gentle
  swell at a coarse level loses most of its energy each half period.
- **Shallow films at coarse levels** (`kappa u_s > 1`: `kappa` grows as
  `2^L / h`). Friction's own map is decreasing there, and its iterate
  alternates around Chezy's speed. The forcing is still positive on
  every step, so the drag never acts and nothing alternates because of
  it. Tested: a 1 cm film at level 17, `kappa u_s` = 80, with 25
  crossings of its fixed point, keeps the drag-off bits.

*Gates* (`tests/settle.rs`; gates 1, 5 and mirror symmetry run again with
the drag on in `gate1_lake_at_rest.rs`, `gate5_order.rs`, `friction.rs` and
`skip.rs`):

| Gate | Expected (derived) | Measured (release) |
|---|---|---|
| Off is off | every hash recorded before the drag unchanged; `Settle::default()` the same bits as never set | both |
| Threshold | `|c_t| = settle_ct` the same bits as off, one count under it different, coasting | both, at levels 0, 8 and 17, Chezy 0 and 40 |
| Coasting below `u_s` | every step within the factor's derived interval of `|c*| / (1 + tau + Lambda)`; rest within one step of the exact law's; frictionless at `Lambda` = 1/60 the same bits at levels 0, 8 and 17 | within the interval every step, worst 3.3e-9 of the quotient; rest at the exact law's step in every case (285, 283, 102, 3 and 1 steps); the same 285 velocities at every level |
| `c_old = 0`; driven; held back | the same bits as off; the same bits; the drag by the law on the decelerated `c*` | all three, at every level, `Lambda` from 1/60 to 2,185 |
| Above `u_s` | a channel at 0.88 m/s: every link further than `3 t + 4` from the ends the same bits, drag on and off | equal for 100 steps over 1,000 columns |
| Driven from rest | slopes 1e-4, 1e-3, 1.46e-3 at 1 m, levels 0, 8, 17 (1e-4 is under one delta a cell at level 0), and a 1 cm film at level 17: the same bits as off every step to Chezy's steady state or two million steps; moving under `u_s` exactly when `g S dt` is | all equal, including 187 and 125 steps under `u_s` at level 0 and the film's 1,039 |
| A steady slow river | uniform, under `u_s`, at the integer fixed point (level 8: 0.1 m, 24.7 mm/s; level 17: 0.5 m, 27.8 mm/s): the interior the same bits | equal for 100 steps |
| Rest | section 3 | section 3 |
| Lake at rest, ledger, mirror, order | as without the drag | gate 1 bit-identical for 10,000 steps at levels 0 and 3; the ledger after every step of every test; mirror symmetry through coasting and a reversal at levels 0, 8 and 17; gate 5's one-liquid and mixed scenes bit-identical over every tile size, order and thread count |
| Skipping | the same bits | gate 1 of `skip.rs` with the drag: every scene, tile size and schedule |
| A lasting source | section 10 | section 10 |

**Cost.** The semi-implicit form with the reciprocal of `2^32 + tau` took
the waves scene (every link moving) from 123.5 to 152.6 ns a column-step
against the explicit law; the reciprocal was 140 of friction's 230 cycles
a column (`SUBSTANCES.md` section 9.2). The series form replaces it with
three dependent multiplies wherever `tau < T`. The reciprocal of `2 h_bar`
is shared with advection. Measured (`SUBSTANCES.md` section 9.4, five
interleaved rounds of cycle counts, one thread): the waves take 0.88 of
the baseline's cycles (0.84 to 0.91 over the rounds), 54 cycles a
column-step saved, about half of the 110 expected. Every link of the
waves takes the series; the reciprocal path costs about 82 cycles a
column-step on this baseline, not 140, and the series about 40
(`SUBSTANCES.md` section 9.4). The settle drag (`SUBSTANCES.md` section
9.5): off against part 1 and on against off, every median within the
expected 1.00 to 1.02 and every range across 1, so the cost is under the
rounds' noise.

## 8. Tiles

The step runs over square tiles of `T x T` columns (`tiles::TILE`). A tile
is the unit that step 3 allocates, frees, puts to sleep and hands to
threads. The step takes a list of awake tiles (`TileSet::step_tiles`).

**Storage.** A tile keeps two buffers of its state, the old and the new, and
the floors of its columns. A column whose only segment is open is dense: its
amount and the velocity, remainder and flux of the links on its `+x` and
`+y` faces sit in plain arrays indexed by the column, and its neighbours are
found by position. Every other column (several segments, a ceiling, a
reservoir, no segment) is general: its segments and links sit in index
tables. A general or void column reads as a wall in the dense arrays (floor
`HEIGHT_LIMIT`, amount 0), so a positional link that touches one is dry and
moves nothing. Both kinds of column live in the same tile and are stepped
by the same kernel functions.

A link belongs to the column on its minus side. A tile therefore owns the
links on the `+x` and `+y` faces of its columns, including those that cross
into the next tile.

**The window.** A tile's step is a pure function of the old state of the
tile and of the columns within `H = 3` of it (`tiles::HALO`). It gathers
that state into a window of `W = T + 2H` columns a side, runs the phases on
shrinking regions of it, and writes only its own columns and links into its
new buffer. Columns within `r` means those at Chebyshev distance `r` or less
from the tile:

| Phase | Computes | Over | Reads |
|---|---|---|---|
| A, transit | amounts in transit | columns within 2 | remainders of links touching them (within 3) |
| B, C, momentum and flux | new velocity, raw flux, remainder | links touching a column within 1 | heads and transit of both ends (within 2); neighbour links' old velocity and flux (within 3) |
| D1, outflow | each segment's outgoing raw flux | columns within 1 | raw fluxes of links touching them |
| D2, limit | limited flux | links touching the tile | outflow and amount of both ends (within 1) |
| E, apply | new amounts and link state | the tile | limited fluxes of links touching the tile |

Each region is exactly what the next phase reads, so `H = 3` is the
smallest halo for which every value a tile writes is computed inside its
window. A value near a tile edge (a link's flux across it, a neighbour's
outflow) is computed by each tile that needs it, from the same old state by
the same functions, so every copy has the same bits. No tile reads another
tile's new buffer, and no tile writes anything but its own. The result is
therefore independent of the tile size, the order of tiles and the number of
threads, which gate 5 checks with tiles of 4, 7, 16, 32 and 40 columns,
listed, reversed and shuffled orders, and 1 to 4 threads, bit for bit after
every step, on a scene whose flow crosses tile edges and corners.

**General columns in the window.** Each tile builds, once, a window graph:
the general segments and links within the halo, each with the region of each
phase it falls in, and its advection neighbours as references (a dense link
by position, a general link by index). Its general links run through the
same `kernel::momentum`, `kernel::flux`, `kernel::outflow` and
`kernel::limit` as the dense ones. A dense link reads its neighbours by
position. Where a neighbour is a general link, the slot it reads holds
nothing (one end of that slot is general). If every dense link reading that
slot chose the same general link, the window writes that link's old velocity
and flux into the slot (a proxy) before phase B. The slot's own link is dry,
and no phase reads its remainder, so the proxy changes nothing else. A dense
link that would read a slot holding something other than its chosen
neighbour is a patch: it is computed again with its neighbours given
explicitly. In the throughput example's caves (a cave every fourth
column), no patches remain. The component step (`SUBSTANCES.md` section
5) uses the same scheme: its grid links run by position over the same
ranges (`tiles::comp`), and its patches and general links run again with
their neighbours given explicitly.

**Tile size.** The window holds, per column, the floor, head, amount,
transit, capacity and slot stiffness (4 bytes each), the outflow and the
general net (8 each), and for two links the old velocity (8), remainder and
flux (4 each) and the new ones (16): 104 bytes, of which the dense phases
sweep 88 (capacity, stiffness and net are read only through general
items). The window should stay in the core's L2 cache while the phases
sweep it. With 256 KiB, the smallest L2 per core among current x86 and Arm
desktop cores, `(T + 6)^2 x 104 <= 262144` gives `T <= 44`. `T = 32` is the
largest power of two below it, so a tile of level `L + 1` covers 2 x 2
tiles of level `L` exactly (step 3). Its window is 38 x 38 columns, 150 KB
(the first kernel's 136 bytes a column took 192 KiB).

The phases run over the window a row at a time, through slices of one
length per row (`tiles::window::run`), so the loops carry no bounds checks.

The halo costs recomputation. Phases B and C compute `2 (T + 3)(T + 2)`
links for the tile's `2 T^2`, 16 % more at `T = 32`; phase A `(T + 4)^2 / T^2`,
27 % more of its two subtractions; phase D1 13 % more. Larger tiles lower
this but leave L2. The tile's resident state is 76 bytes a column: the
amount (4), two velocities (8 each) and two remainders and fluxes (4 each)
in two buffers, and the floor (4); above level 0 the remainder adds 8. A
step reads the old buffer with its halo (40 bytes a column, 1.41 times for
the halo) and writes the new one (36 bytes).

**Threads.** `Schedule::Threads(n)` splits the list of tiles into `n`
contiguous runs, each with its own window, and swaps each tile's buffers
when every tile is done. Any `n` gives the same bits (gate 5).

**Per-tile summary.** Phase E records, for each tile, whether any flux moved
and the largest `|c|` over its links (`TileSummary`), for the step policy.
A tile is at rest exactly when no flux moved and the largest `|c|` is
zero. Which tiles a step visits does not read the summary alone: it
compares the tile's two buffers (section 10).

## 9. Widths

`UNITS.md` gives every stored width and every intermediate's bound
("Widths on the step's path"). This section covers the formulations that
keep each product at most 64 bits wide, which is also the form a GPU with
32-bit integers can run.

**Rounding without branches.** A moving flow's signs are not predictable,
so every rounding is a bias and an arithmetic shift. Halves away from zero
is `(x + 2^(s-1) + (x >> 63)) >> s` (the sign word adds `-1` for a negative
`x`). Truncation toward zero is `(x + ((x >> 63) & (2^s - 1))) >> s`.
Both are symmetric under negation, which a mirrored grid needs.

**Amounts in transit: Q16 in `i32`.** A link's share is its remainder
rounded to Q16, `round(r / 2^14)`, at most 2^16 in magnitude with an error
under 2^-17 of a unit. A segment's amount in transit is the sum of its
links' shares. Summing rounded shares instead of rounding the sum makes each
link's contribution a function of that link alone, so two tiles that each
compute a segment's transit get the same bits. Its head is the amount times
`Side::rise`, at most 2^49, in `i64`.

**Gravity: two products against `g62`.** The force is `G x` for `x` the
head difference in Q16 (whole delta and the transit fraction). It is
computed in sign and magnitude: the whole part, capped at `g_sat`
(the head difference that already gives one Courant, which the clamp
saturates), times `g62`, plus the 16-bit fraction times `g62` rounded once.
`g_sat g62 < 2^62 + g62` and `2^16 g62 < 2^60`, so both are `u64` products
and the result is `round(G x)` exactly, saturated at 2^62
(`kernel::tests::heads_and_gravity_saturate`). The first kernel needed an
`i128` product here.

**The accumulator and the transport velocity.** Gravity and advection add
to the Q62 accumulator, which resolves a transit quantum of head at every
substep count (`UNITS.md`, "Velocity"). The flux, friction and the static
rule read its high word `c_t` (Q30, at most 2^29), so every product with a
velocity is 32 x 32 bits.

**Reciprocals.** The advection weights divide by `D = max(sum m_k, 2 h_bar)`
and friction by `2 h_bar`. Both use `fixed::Recip`: `D` is normalised to
`D_n` in `[2^31, 2^32)`, a 256-entry table gives `2^62 / D_n` from below to
1/257, and two Newton steps `y' = y + y e / 2^62`, `e = 2^62 - D_n y`,
square the error. After the seed `e` is under 2^55 and after one step under
2^47, so `e >> 23` and then `e >> 15` fit 32 bits and every product is
`u32 x u32`. Newton's step from below stays below and each step truncates,
so `2^62 / D_n - 3 < y <= 2^62 / D_n`
(`fixed::tests::recip_below_is_within_three_from_below` checks every bucket
edge and a million random `D_n`). No division.

**One reciprocal a link.** When `sum m_k <= 2 h_bar` (every flow the step
policy chooses: a neighbour's flux is at most `h c` with `|c| <= 1/2`),
advection's denominator is `2 h_bar`, friction's, and the link forms one
reciprocal for both. Otherwise advection forms its own.

**Advection weights.** With `m_n` the normalised `m_k` (under 2^32),
`w_k = m_n y >> 30` is Q32, at most 2^32, and the weights sum to at most
2^32: the update stays a convex combination, and section 4's monotonicity
is kept exactly. Each weight is under its exact value by at most 2^-28
relative. The update `sum w_k trunc((c_k - c) / 2^32)` is Q32 times Q30
(each term at most 2^62, the sum at most 2^62), truncated toward zero
(dissipative).

**Friction.** Section 7: `Kf_m c_t,old` (`u32 x u29`) normalised to 32
bits, times the reciprocal of `2 h_bar` (`u32 x u31`); `W` from the series
while `tau < 2^25` in Q32 (three products of `tau` by a value at most
`tau`, `u25 x u25`, under 2^50) or from the reciprocal of `2^32 + tau`
(`u32 x u31`); the decrement from the two
halves of `|c*|` against `W` (`u32 x u33` at most, under 2^64). The
decrement is rounded up and clamped to `[1, |c*|]`, so friction never
reverses a flow. The settle drag adds `Lambda` (Q32, under 2^51.1: a
`u32` rate at level 17 and one substep) to `tau` (at most 2^62) in a
`u64`, saturating at 2^62, which `factor` takes (it accepts up to `2^63 -
2^33`). Its speed `settle_ct` (Q30, under 2^38.2) is compared with the
transport velocity's magnitude, both `u64`. Both are formed once a level
in `u128` (`LevelConsts::with_settle`).

**Static rule.** `2 h2 c_t^2 < band g62` is compared exactly: each side is
two 64-bit words formed from four `u32 x u32` products (`fixed::mul_wide`),
so the rule decides on the exact energies. It runs only on faces whose
heads are already within their band.

**Flux, outflow, limiter, apply.** `h_up c_t + r` is under 2^61 and the
transit term `frac c_t >> 16` under 2^47 (`i64`). The integer flux is at
most 2^30 + 2 and the remainder under 2^30 (`i32` each). Outflow sums are
`i64`, the limiter's `F V / O` is under 2^62 and divides only on the steps
it acts, and `apply` refuses an amount past `i32`. `kernel::apply_row` is
`apply` over a row of segments, with the refusal tested once on the row's
largest new amount, so its loop has no exit and vectorises (the component
step applies each lane a row at a time with it); `kernel::tests::
apply_row_is_apply` holds it to `apply`, the refusal included.

**What stays wide.** Only what is built once a level (`g62`, `Kf`, the
slot stiffness, in `u128`) and the ledgers and hand-overs (`i128` base
units). No product on a step's path is past 64 bits.

**Vectorisation.** The phase loops over rows are branch-light and free of
bounds checks; the momentum loop is not vectorised by the compiler (its
reciprocal table lookup, normalising shifts and the static rule's
condition keep it scalar). Compiling the same step for x86-64-v3 (AVX2,
BMI2, LZCNT) and choosing it at run time measured no change, so it is not
kept. A hand-written four-lane form is possible because every product is
`u32 x u32` (`vpmuludq`, four lanes of AVX2), and is the route to a higher
rate a core; it is not built.

## 10. Sleep: exact skipping

A tile that would not change is not stepped (`tiles::schedule`). That is
exact: the result is the result of stepping every tile, bit for bit. There
is no policy that puts a moving tile to sleep ("The slow tail" below says
why).

**Why skipping is exact.** A tile's step is a pure function of its window:
the state of the tile and of its eight neighbours before the step (the
halo of section 8 reaches at most one tile, since `T >= H`), and the
set's fixed inputs (floors, shapes, reservoirs, the level's constants,
the table). Call a tile *changed* by a step when the step's output differs
from its input in any bit (amounts, velocities, flux remainders, fluxes,
the lanes, their remainders, the energy parts, the process remainders,
the class, the base remainders), or a flux moved on a link it owns, or a
reservoir booked something, or the outflow limiter scaled one of its
segments. The next step visits the union of the windows
of the tiles the last step changed and of the tiles an edit touched since,
in ascending order. Claim: every tile `T` left out holds `step(W(T))`,
the state stepping it would give.

- The set starts with the windows of the tiles that hold anything (a
  nonzero value in any array, a class other than the fill's, a
  reservoir). A tile left out then has a window that holds nothing, all
  in the fill's class: every opening is dry, so every velocity, remainder
  and flux stays zero (section 3), and the step maps it to itself.
- Suppose `T` is left out of step `n + 1`. No tile of `W(T)` changed in
  step `n` and none was touched, so `W(T)` before step `n + 1` is `W(T)`
  before step `n`. If `T` was stepped in step `n`, it did not change, so
  its state is `step(W(T))`. If it was not, it held `step(W(T))` before
  step `n` by induction, and still does.

Conservation needs one more thing. A link across the border of a stepped
tile `N` and a skipped tile `Q` is computed by `N` and applied to `N`'s
column only. Every input of that link lies in `Q`'s window, which did not
change, and the link's owner did not move a flux in the last step (else
it changed and `Q`, in its window, would be stepped). So `N` computes the
zero flux `Q` would. Gate 5 of `tests/skip.rs` holds the total after every
step through sleep, wake and edits.

**What a step writes, and what sees it.** With processes in the table the
comparison runs after the process pass, against the state before the
step; otherwise in the tile's thread right after its step.

| Written by the step | Covered by |
|---|---|
| Amounts, link velocities, flux remainders and last fluxes, dense and general (`v`, `cx`, `rx`, `fx`, `cy`, `ry`, `fy`, `gv`, `gc`, `gr`, `gf`) | `TileState` equality |
| The class and the component arrays: lanes, their remainders and quanta, lane flux remainders, energy parts and link energy remainders, process remainders (`class`, `comp.*`), including `settle`'s class changes in the step and in the process pass, and `to_mixed` | `TileState` equality (after the process pass when there is one) |
| Base remainders (`rem`, `grem`), written by the step when the class moves them (`has_rem`) and by the process pass's `put_lanes` | compared with the old values: from the step's result, or from a copy taken before the step when processes run past level 0 (level 0 has none) |
| Reservoir restores (amounts) | `TileState` equality; what they book: `boundary` and `booked` nonzero |
| The ledger: `boundary`, `mass_boundary`, `energy_boundary` from the step | `boundary` and `booked` nonzero |
| The ledger from the process pass: `converted`, `mass_boundary`, `energy_boundary` | written only when a segment's lanes changed (`l != before`), and then `put_lanes` writes them to the state or the base remainders, both compared |
| `limited_segments` (a count the state hash includes) | `limited` nonzero. A step can scale every outflow of a segment to zero (`floor(F V / O) = 0` for each, `V < O`) and leave its state as it was; without this condition a sleeping tile would stop counting it |
| `TileSummary` (`moved`, `max_speed`) | `moved` is a condition; `max_speed` is a function of the velocities written, so a tile that did not change would write the same |
| The spare buffer, the per-tile work, the window scratch | read by no step (scratch) |

The step reads nothing else: the step count, the ledger and the summary
are not inputs. `src/tiles/schedule.rs` tests each condition beside the
state.

**What it costs.** Change detection compares the tile's new buffer with
its old one (`TileState` equality, then the base remainders), which stops
at the first difference: a few bytes for a tile that moves, 36 bytes a
dense column (37 KiB a tile of 32) for one that does not, about 1 % of
its step. It runs in the tile's thread. Building the next queue costs nine
marks a changed tile and a sort of the queue. A step of a set with
nothing awake visits no tile and no per-tile array.

**Writers.** Every write between steps reaches a tile through
`TileSet::edit_tile`, which queues the tile's window
(`tests/skip.rs::every_edit_wakes_its_tile` applies each entry point to a
sleeping set and compares the bits with a set that steps every tile). A
change of the level's constants (`TileSet::set_settle` included) or of the
table (public fields) is seen at the next step and queues every tile that
holds anything.
`set_skipping(false)` steps every tile, as before; gate 1 needs it (the
reference it compares against) and the throughput example uses it.

**Order.** The queue is sorted, so the list is the same for any order of
the previous step, and the result does not depend on the list's order
anyway (section 8). `Schedule::Order` visits the queued tiles in its
order; filtering it costs a pass over every tile, which is why it is a
test schedule.

**The wake bound.** A column's new state reads columns within `H = 3`
(section 8), so after `k` steps the columns an edit changed lie within
`3 k` of it, and the tiles of step `k` lie within one tile of the region
within `3 (k - 1)`. A disturbance is then local in cost as in effect, and
the tiles sleep again when the state rests, which section 3 bounds.

**The slow tail.** Friction is Chezy's, quadratic, so an oscillation's
amplitude decays as `1 / n` (section 3) and a basin can slosh by a few
units for a long time: gate 6's two basins rest exactly after 213,744
steps, with seiches of 10 to 20 units under `5e-4` Courant from step
100,000. Every tile of such a body stays awake until then. Step 3a built a
policy to end that tail by scheduling (`Quiesce { head, speed, steps }`:
a tile calm for `steps` steps had its velocities and fluxes set to zero
and slept) and removed it. The findings, measured, so that nobody builds
one again:

- As first specified it never slept, and it broke the ledger: holding only
  the quiesced tile was not enough, since its neighbours had been stepped
  against velocities that were now zero, and a stepped neighbour applied a
  flux on a shared link to its own column alone.
- Holding the quiesced tile's whole window, with every held tile queued
  whenever a tile beside it was (transitively), kept the ledger, but after
  an edit beside a quiesced region 21 tiles were stepped on every step for
  hundreds of thousands of steps with no amount changing.
- Making it sleep needed islands (a tile quiesced only with every stepped
  tile of its window ready). Then a quiesced region wakes as a whole while
  anything beside it moves: in a connected body with one persistent
  disturbance nothing stays asleep, so the cost follows the size of the
  body, not what moves, which is the case the policy was for.
- Its `head` threshold has to exceed the static band a state at rest can
  hold across the stiffest slot (section 5): 897 to 1,098 delta (5 to 7
  cm) in the gate scenes. A lower one left a tile beside a cave never
  calm. So a quiesced tile may hold differences a presenter can show.
- The cause of all four: a quiesced state is not a fixed point of the step,
  so it can be held only by forcing.

The slow tail is a property of the friction law, not of scheduling, and
it ends with the settle drag, built in the kernel (section 7).
- It is not linear friction at every speed. A linear term strong enough
  to settle a lake in seconds would exceed Chezy's rate at river speeds
  and slow rivers.
- Flows above the settle speed are untouched, bit for bit, and so is any
  link the head drives, at any speed. Coasting and decelerating motion
  under it is slowed (section 7, "What it gives up").
- Small oscillations decay exponentially down to the kernel's own rest
  rule.
  So a rested state is an exact fixed point, and exact skipping puts it
  to sleep with no threshold, island or held set. A far field under the
  rest band stays asleep beside a moving region.
- The drag is local to a link and a pure function of the state before
  the step and the level's constants, so skipping stays exact.

Measured with the drag at 30 mm/s and a quarter a second:
- The basins sleep at step 34,922 instead of 213,744.
- A lasting source (`settle.rs`, gate 10) wakes a bounded region. On a 1
  m flat lake the source adds or removes 32 units every 16 steps, with
  `R` = 4/s.
  - Derived: the waves fall under `c_th` within `N2` = 333 steps (the
    mode map of section 7 at the source's frequency, `2 pi / 32` a step),
    so within `D = sqrt(g H) dt / dx N2` = 69.5 columns.
  - Over 10,000 steps the tiles stepped lie within tiles 5 to 26 of the
    256-column world (the region within `D + 3`, and one tile around).
  - They are the same tiles, translated, as in a 1,024-column world (16
    times as many tiles): at most 30 tiles. Every link stays under `u_s`
    (checked every 16th step).
  - Without the drag, up to 82 tiles step, reaching 5 tiles from the
    source. The quantisation, not the friction, stops that run's waves.

**Gates** (`tests/skip.rs`):

| Gate | Expected (derived) | Measured (release) |
|---|---|---|
| 1. Same bits, skipping on and off | equal state hashes every step (section 10's induction); the basins asleep at exact rest | equal for gate 5's one-liquid and mixed scenes, the dam break, the slosh and the basins (to exact rest and on: 196,000 steps, 214,700 since the series factor; with the settle drag on, 35,900), tiles of 4, 7 and 32, four schedules each, with the drag off and on; tile steps 35-70 % of all in the dam break, 85.1 / 89.3 / 99.6 % in the basins (to 214,700 steps; 91.6 / 97.1 / 99.5 % to 196,000 before the series factor) |
| 2. Rest costs nothing | one step of every tile that holds anything, then 0 | every scene (Heat tiles included): one step each, then 0 tile steps for 10,000 steps |
| 3. Cost follows what is awake | a translated scene steps the translated tiles | the same translated tiles for all 67 steps |
| 4. Wake bound, sleep again | tiles of step `k` within one tile of `3 (k - 1)` columns; asleep by section 3's bound | bound held every step; asleep after 4,462 steps (bound 174,816,711; 4,511 and 171,859,241 before the series factor); at most 39 of 48 tiles |
| 5. Ledger through sleep and wake | total equals the ledger every step | held through rounds of 284, 6,774, 2, 1,363, 9,794 and 2 steps (284, 648, 2, 93,407, 998 and 2 before the series factor) |
| Every writer wakes | bits equal to stepping every tile after each entry point | equal |

## 11. What this kernel does not do (later steps)

- **Definitions, levels, the hierarchy**: the rest of step 3. Tiles sleep
  (section 10); they are not yet freed into a definition, and a tile set
  is one level.
- **Solids answering floors and ceilings**: step 4. The tests build segments
  by hand.
- **Manning's depth dependence** (`C = h^(1/6) / n`): the law is Chezy
  with a constant `C` a substance (section 7). A depth-dependent `C` needs
  an integer root a link.
- **Coriolis, wind stress, metric terms of a cube-sphere chart**: f3/f4.
- **Sub-atmospheric pressure in full segments**: not represented (section 6).
