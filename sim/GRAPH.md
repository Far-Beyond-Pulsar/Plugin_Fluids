# The graph tier: nodes, links and drainage

This file derives the graph discretisation of the fluid system's
authoritative tier (`docs/architecture/fluids.md` section 3.3, the
"Graph" row) and its drainage builder. It covers the storage relation
nodes and coarse column segments share, the link law and its option
table, rates and activity, rest, edits, the drainage builder, the
hand-overs to columns, the widths at Earth scale and the gates. The
derivations came before the tests; each test states where its expected
value comes from.

Code: `src/storage.rs` (the relation), `src/scaled.rs` (coefficient
arithmetic), `src/graph.rs` (the kernel), `src/drainage.rs` (the builder),
`src/handover.rs` (hand-overs). Tests: `tests/graph_gate*.rs`. Scale:
`examples/graph_throughput.rs`. Units are those of `UNITS.md`: heights in
delta (2^-14 m), amounts in units (2^-18 m^3). No float appears in the
library.

## 1. What the graph is

A **node** is a body of fluid with a storage relation: a tank, a room, a
lake basin, an ocean basin, a river reach. It holds what a column segment
holds, the mass of each substance and the sensible energy (section 2a),
and its amount, the liquid volume its relation reads, is derived from
those.
A **link** joins two nodes through an opening: a channel, a pipe, a weir
crest, a culvert, a door, a valve. It has geometry (floor, optional
ceiling, width, length, Manning's n, an opening fraction gameplay sets)
and one dynamic state, its discharge.

Columns resolve water where it is seen and touched. The graph carries it
everywhere else: rivers between tiles, lakes nobody looks at, the ocean,
pipe networks, sealed rooms. Hand-overs (section 11) move a node's
contents into columns and back without losing a quantum.

## 2. The storage relation (one owner, two users)

`storage.rs` owns how much a body holds below each level. It knows
neither user. The graph's nodes use it now. Coarse column segments will
use it for subgrid bathymetry (Casulli 2009; CaMa-Flood's unit-catchment
storage): a coarse segment's relation is built from the floors of the
level below, so a lake has the same level at every resolution.

**Definition.** `V(z)` is piecewise linear with integer breakpoints and
integer areas: `V(z) = v_k + a_k (z - z_k)` on `[z_k, z_(k+1))`, `a_k >= 1`
units per delta (one area unit is 1/16 m^2). Because every breakpoint and
area is an integer, `V` is an integer at every integer height.

- **Prism.** One piece: `V(z) = a (z - floor)`. The trivial case.
- **From cells.** A set of cells (or child columns) with floors `f_i` and
  areas `a_i` holds `sum a_i max(z - f_i, 0)`. Sorting the floors gives
  the area step function. This is exact: no sampling, no fitting.
- **Composition.** The area step function of two regions together is the
  sum of theirs, so `V_(P) = sum V_(child)` exactly, and a region without a
  part of it is the difference (`sub` refuses a result that is not a
  relation). The hand-over's cover check (section 11) relies on this.
- **Closed bodies.** A crown at `z_c` holding `v_c` closes the relation;
  above it the head rises `K` delta a unit (the Preissmann slot of
  `KERNEL.md` section 6).

**Inverse pair.** `level(v)` is the floor of the exact level (Q16 delta),
`volume_floor(l)` the floor of the exact amount below `l`. They form a
Galois pair: `volume_floor(level(v)) <= v` and `level(volume_floor(l)) <=
l`, both monotone. `level_eff(v, t)` adds a transit fraction `t / 2^32`
(section 4).

**Marginal and rise.** `marginal(v)` is the exact height of the centre of
the unit `[v, v + 1)` as `int + num / den`; two marginals compare
exactly. `rise(v)` is the one-unit level step, `ceil(2^16 / a)` counts on a
piece of area `a`, `K 2^16` in a slot. The rest rule (section 6) needs
only these two, so it holds for any relation. For a prism of one area the
rule reduces to the column kernel's `|dP| <= 1`; for a full segment it is
the kernel's slot step `K`.

**Cost.** `level` is a binary search over the pieces (by amount) and one
`i128` division; `volume_floor` a binary search by height and one
multiply. A coarse segment over 4 children has at most 4 pieces (two
searches of depth 2), over 16 children at most 16 (depth 4).

**Bytes.** A piece is `{z: i32, area: i64, v: i128}`, 32 bytes with
alignment; the relation's header (a `Vec` and an optional crown) is 80
bytes. A table of 4 children's floors is at most 128 bytes of pieces, of
16 children at most 512. A column segment can store a compact form
(`z: i32, area: i32, v: i64`, 16 bytes a piece: 64 and 256 bytes) because
a segment's amount fits `i64` (`UNITS.md`); the functions are the same.

**Rest rule for a general relation.** A one-unit transfer from `a` to `b`
lowers the energy iff the centre of `a`'s top unit is above the centre of
the unit `b` would receive: `marginal_a(V_a - 1) > marginal_b(V_b)`. Each
side's level changes by the relation's `rise` at its amount, not by a
fixed `1/a`. Section 6 builds the graph's rest rule on this.

## 2a. What a node holds

A node holds what a column segment holds: the mass of each substance in
mass quanta and the sensible energy in energy quanta, a `Cell` (the tiles'
exchange form, `SUBSTANCES.md` section 7). The contents are the one
authority. A node's **amount**, the integer its storage relation reads, is
the volume of its liquid parts in base units, derived from the contents by
the rule a tile derives a segment's volume by (`Lanes::liquid_units`: each
liquid's mass over its unit mass, the mass under one unit not counted),
and cached with them. Every write of a node's contents goes through
`set_contents` or `shift`, which set the amount and the node's fluid with
them, and neither field is public: the amount cannot be set on its own.

**The node's fluid** (`NodeFluid`), also derived and cached: `Empty`,
`One { s, eps }` (one liquid, a whole number of units, at `eps 2^16`
energy quanta a unit: a tile's `Uniform` class) or `Mixed` (anything
else). Links and amount edits need it (section 4a).

**The fill.** `Graph::new` takes the tile set's `Fluid`: the substance
table both tiers count in (one table a world; `materialise` checks the
pointer) and the fill, the liquid and temperature that `Contents::Fill`,
sources and edits into an empty node use. `NodeSpec::new(storage,
amount)` is `amount` units of the fill.

**Three kinds of definition, one mechanism.** A definition (an authored
pool, a lake, the ocean) is a node.

- **Dynamic** (`kinematic: None`): links, sources, edits and hand-overs
  change it. A dynamic node nothing changes is **static**: its links rest,
  no step visits it, and it costs nothing (section 7; gate 4 runs 10,000
  ticks with no node, link or tile visited).
- **Held** (`Kinematic::Held`): held at the contents it was built with.
  After a step's commit changes it, its contents are restored and the
  difference in volume, mass and energy is booked in the ledger: a sea, a
  reservoir at a fixed level.
- **Level** (`Kinematic::Level(f)`): its level is `f(now)`, an integer
  function of the base step the caller gives (the crate ships no tide
  model). After every base step its amount is `volume_floor(f(now))` of
  its own liquid at its own energy a unit (the fill when it is empty), and
  the change is booked at that composition and temperature. It costs one
  evaluation a base step, and while one exists every base step is due
  (`next_due`, `advance`). On a prism of `2^16` units a delta its level is
  `f` exactly (gate 5).

A definition is not materialised, split or merged with another level
function; a source into it delivers nothing.

## 3. Choosing the link law

A link must carry rivers (subcritical, backwater from lakes and dams),
lakes and their spills, tidal and storm flows into estuaries, pipes and
culverts (pressurised), weirs and gates, and dam breaks, on networks of
any shape, at a cost that scales with what moves.

| Option | What it is | Cost | Where it breaks |
|---|---|---|---|
| Level-pool routing | Each node a reservoir; outflow a function of its own level (Modified Puls) | Lowest; explicit | No backwater, no flow reversal, no two-way coupling between nodes. A lake cannot raise the river behind it. |
| Kinematic wave | Friction slope equals bed slope | Low | No backwater, no reversal, nothing on flat or adverse slopes; lakes and estuaries impossible. |
| Muskingum-Cunge | Diffusive-wave routing with parameters from geometry | Low | One-directional, needs a bed slope, no backwater beyond the parameterisation, no pressurised links. |
| Diffusive wave | Momentum without inertia: `Q` from the water-surface slope | Low per step | Backwater and reversal yes. Explicit stability needs `dt ~ dx^2`, and it fails as the slope goes to zero (lakes, estuaries): the step collapses or a limiter is needed. |
| **Local inertial** (Bates, Horritt and Fewtrell 2010; CaMa-Flood, Yamazaki et al. 2013) | Momentum with local acceleration, gravity and friction, without convective acceleration | Low per step, explicit, `dt ~ dx / sqrt(gh)` | Drops the advection term: supercritical flow and hydraulic jumps are not resolved; Froude numbers above about 0.5 lose accuracy. The critical-flow cap bounds the error at controls. |
| Dynamic wave (full Saint-Venant, explicit) | All terms | Higher per step | Needs upwinding or Riemann fluxes and a Courant limit on `u + c`; on a graph of storage nodes the advection term's geometry (where the momentum goes at a junction) is ill-defined. |
| Implicit (Preissmann four-point, HEC-RAS, SWMM's dynamic wave, Casulli's semi-implicit) | Saint-Venant or local inertial solved implicitly | Large steps; a sparse solve a step | A global solve: not local, not activity-driven, not bit-identical across thread counts without a fixed iteration count; large steps smear the transients gameplay sees (a breach, a gate). |

**Conclusion: local inertial.** It is the cheapest law with backwater,
reversal, lakes and pressurised flow in one code path; it is explicit and
local, so it steps link by link, activity-driven and order-independent;
it is what large-scale models (LISFLOOD-FP, CaMa-Flood) use for exactly
this tier. Its weakness, supercritical flow, is where the columns take
over: a steep reach that matters is materialised into columns. The
implicit option belongs with a later coarse stepper if one is ever
needed; it would replace the law, not the relation, activity or ledger.

## 4. The link law

State: discharge `q` in amount units a base step (Q32, `i128`) and a flux
remainder `r` (Q32 of a unit, `i64`). Geometry: floor `z_f`, ceiling
`z_c` (or none), width `W`, length `L`, Manning's `n` (Q16), opening
`o` (Q16 of the width).

**Reconstruction** (Audusse et al. 2004, as the kernel). The floor is
raised to both nodes' bottoms and the ceiling capped at their crowns when
the link is made. Each step: `e_a = max(eta_a, z_f)`, `e_b = max(eta_b,
z_f)`, the head `h = min(max(e_a, e_b), z_c) - z_f` (the flow depth over
the floor, at most the opening's height). A lake at rest has `e_a = e_b`
and zero force bit for bit, whatever the floor.

**Momentum** over the interval `T` (section 5):

```
q*  = q - g (W o) h (e_b - e_a) / L * T                       gravity
q'  = q* / (1 + g n^2 |q| T / (A R^(4/3)))                    friction, semi-implicit
```

`A = W h`, `R = W h / (W + 2h)` for a free surface and
`W h / (2 (W + h))` for a pressurised opening. The friction factor is at
least 1 and uses the old `|q|`, so it only shrinks `|q*|` and never
reverses it: friction is unconditionally stable (Bates et al. 2010).

**Controls.** One law covers them through geometry:

- a **sill** or **weir** is a floor above the nodes' bottoms; when the
  downstream head is below the crest, the critical-flow cap below makes
  it a broad-crested weir;
- an **orifice** or **culvert** is a ceiling; a head above it gives the
  pressurised radius and no cap;
- a **valve** or **gate** is the opening fraction; zero closes the link
  (its discharge and remainder go to zero; the remainder is a debt under
  one unit, not mass).

**Critical-flow cap.** A free-surface opening passes at most the critical
discharge for the upstream energy above its floor:
`Q_c = W o sqrt(g) (2E/3)^(3/2)`, `E = e_up - z_f + u^2 / 2g`, the
approach velocity from the upstream node's approach width (zero for a
pool). The local inertial law without advection would otherwise
overestimate flow at a control.

**Flux.** `X = q' 2^d + r`, `F = trunc(X / 2^32)`, `r' = X - F 2^32`, with
`2^d` the delivery interval (section 5). The remainder carries every
fraction, so the water moved over many steps is the exact integral of
`q` to within one unit.

**Outflow limit** (as the kernel). A node whose outgoing fluxes `O`
exceed its amount `V` scales each to `floor(F V / O)` (a 256-bit product)
and clears their remainders. No node goes negative.

**Transit levels** (as the kernel). A node's level includes the
remainders on its links: `level_eff(V, sum r)`. A remainder is water
owed, and a level that ignored it would see a difference that is not
there.

**Arithmetic.** State and fluxes are exact integers. The coefficients
(friction, the cap's root, rate selection, the stop threshold) span forty
orders of magnitude, which no fixed point holds; they use `Scaled`, a
64-bit mantissa and an exponent, every operation truncating toward zero.
A result is a pure function of its inputs on every machine; the relative
error is under `2^-62` an operation (`2^-41` for a cube root). Signs are
handled on magnitudes, so every law is symmetric under reversing a link.

**Where this coincides with the column kernel.** The flux with its carried
remainder (the kernel's phase C), the outflow limiter `floor(F V / O)`
with remainders cleared (phase D), the apply as an integer gather, the
hydrostatic reconstruction against the opening's floor and roof, and
levels with amounts in transit. The graph's code is its own; these are
the same rules. Where it differs: the state is a discharge, not a Courant
velocity; there is no advection term; friction is Manning, not Chezy; the
critical-flow cap replaces the Courant clamp; the rest rule is the general
relation's (section 6).

## 4a. What a link moves

A link carries an amount. It moves contents exactly only between nodes of
the same fluid: when the giver is `One { s, eps }` and the receiver holds
the same or nothing, `F` units are `F mass_per_unit(s)` mass quanta and
`F eps 2^16` energy quanta, so masses and energy follow the amount
without a remainder and the totals stay exact. A mixture, or two liquids
at different energies a unit, would need each component's share of the
flux and the energy flux (the kernel's component rule, `SUBSTANCES.md`
section 5), which the graph does not have until f3. So every other pair is
refused with a panic whose message starts "a graph link carries amounts
only": when the link is built (`Graph::new`, `add_link`), and in a step's
apply phase when a link would move fluid of a node whose contents changed
since (`put_contents`, a fold back of columns a second substance was
poured into). The check runs on the commit thread, not in a worker, so the
message is the same under every schedule. `transfer` and `put`, `take`
and sources move amounts in the node's own fluid under the same rule. The
refusals are temporary: f3 gives links the component rule, and they go.

## 5. Rates

**Base step.** `1 / (60 2^S)` s: the 1/60 s tick, cut `2^S` times
(`GraphSpec::substep_shift`, normally 0).

**Stability.** Linearised about rest, a link couples its two nodes like a
spring: `k = g W h / L` (the link's stiffness in area units), node areas
`A_a`, `A_b`. Leapfrog (forward-backward) is stable for
`k dt^2 (1/A_a + 1/A_b) < 4`. On a graph, Gershgorin's theorem bounds the
largest frequency by the rows: a node of degree `deg` stays stable if
each of its links keeps `k dt^2 <= (A / deg) / 2`. A link's budget
`B = min over its ends of (the smallest area at or above its floor) /
deg`; its rate is the largest `r` with `k (2^r dt_0)^2 <= B / 2`. This
leaves `omega dt <= 1`, a factor of two in `dt^2` from the neutral limit,
and bounds the phase error by `(omega dt)^2 / 24`. When even the base step
is too long (`r < 0`, a stiff link: a short pipe into a small tank),
gravity is scaled down by the shortfall and the link is marked stiff: its
response is slower than physical, never unstable.

**Synchronous rates.** A link at rate `r` steps at the base steps that are
multiples of `2^r`. Every link of a rate steps together, and the rates
nest. A staggered phase per link (to spread work over ticks) was built
first and measured wrong: a node fed by one link and drained by another at
a different phase holds a sawtooth of one interval's flow, and in a river
at normal depth that biased every depth by up to `Q dt / A` (0.13 m of
1.86 m in gate 4). Spreading the work is the host's job (below).

**Delivery.** A link's law steps every `2^rate`; it moves water every
`2^d`, `d` the finest rate among the moving links that share a node with
it, at the discharge of its last law step. A node between a fine and a
coarse link then receives and gives at the same base steps; without this
the weir of gate 4 sat 0.14 m off its law.

**Grading.** A link steps at most one level coarser than the finest
moving link that shares a node with it, the grading rule of local time
stepping (Osher and Sanders 1983; Krivodonova 2010). Without it, a coarse
link sampling a node that a fine link sets oscillating feeds energy into
that oscillation: three tanks on a pipe (rate 10) and a channel (rate 7)
held a limit cycle of 0.2 mm forever, and with the rule they rest in 29
hours. Multirate stability is shown by the gates, not proven.

**Changing rate.** The rate drops at once to what the state needs and
rises one level at a time, only at a base step aligned to the coarser
grid. The momentum's interval runs from the middle of the previous flux
interval to the middle of this one, `T = (2^r0 + 2^r) / 2` base steps (the
staggered variable-step leapfrog). A link starting from rest takes a half
kick, `T = 2^r / 2` (the leapfrog start), and a woken link starts at the
rate its levels need. With these the frictionless U-tube of gate 3
samples `A cos(n theta)` exactly: no gain, no loss.

**A slice a tick.** Because the rates are synchronous, the base step at
a multiple of a large power of two falls on every link at that rate or
finer: on a planet, the step every 136 s may fall on a million links. A
step is a sequence of phases (mark, levels, laws, outflow, limits, apply,
commit links, commit nodes, wake), each a map over its items that reads
only the previous phase's outputs and the state before the step. So
`step_slice(budget)` does at most `budget` items a call, in order, and
the result is bit-identical to `step` for any budget (gate 8). A host
runs the graph as a task with a per-tick budget and presents the last
committed state; the step every 136 s is then spread over as many ticks
as its budget needs. The average cost is what the budget must cover:
`sum over rates of links_r / 2^r` laws a base step.

**Threads.** `GraphSchedule::Threads(t)` splits each phase's items into
contiguous ranges, one scoped thread each, with at least 512 items a
worker (a spawn costs tens of microseconds, a law about two). It exists to
prove thread independence. In the engine the phases are data-parallel maps
the host's task system runs; this crate has no dependency and owns no
pool.

## 6. Rest

**Still.** A link is still when no one-unit transfer across it lowers the
energy (the relation's rest rule, section 2), or its reconstructed heads
differ by less than one height quantum (`REST_HEAD`, one delta). Heads
closer than a delta are level to every reader (columns, surfaces,
queries); and below it quadratic friction decays only as `1/t`, so
without the quantum a tank pair took simulated months to stop.

**Rest.** A link with `q = r = 0` that is still stays at rest without
computing anything. A moving link stops (`q` and `r` set to zero) when it
is still and its new discharge is within one interval of gravity over the
rest band, `|q'| <= g W h b T / L`, `b` the larger of `REST_HEAD` and half
the larger one-unit level step across the link plus a count. Stopping
removes kinetic energy, never adds it. A link at rest within the band
stays at rest under the stability condition above, so the rule cannot
start an oscillation.

**Bit-exact rest.** A graph whose wet nodes hold exactly `V(eta)` at one
level, every dry node and every floor at or above it, has `e_a = e_b` on
every link and zero gravity bit for bit (gate 2). **A rest state for
every total:** every moving link loses energy to friction or reaches the
band; when every link is still the graph is at rest, whatever the total.

## 7. Activity

A **calendar** (an ordered map from base step to the links due) holds
every scheduled link. A base step takes its bucket and does nothing else;
`advance` jumps over base steps with nothing due. A link is scheduled
while it moves; when it stops it leaves the calendar.

**Waking.** When a node's amount changes (a step, a source, an edit), its
resting links are scheduled. **Proof that this visits everything that
could change:** a link at rest (`q = r = 0`) evaluates to rest or to motion
as a function of its two nodes' amounts alone (the levels, the marginals
and the band read nothing else; the transit sum is zero for a link at
rest and the other links' remainders only enter through levels that their
own steps change). Its nodes' amounts change only through a step's apply,
a source or an edit, and each of those wakes every resting link of the
node it changes. So a link not in the calendar would evaluate to rest:
skipping it is exact, not an approximation (gate 3's day at rest does no
link step; gate 2 forces every link awake for 10,000 steps and nothing
changes). A woken link's rate reads only links that were moving before the
step, so the wake order changes no bit. A link with a materialised end
does not wake: the node's fluid is in columns (section 11). The
`node_steps` counter counts the nodes a base step's phases visit (each
node a due link touches, once a step); with nothing due it stays put
(gate 4 of step 3b).

## 8. Properties

- **Conservation.** Every flux is one integer, subtracted from one node and
  added to the other, with its mass and energy (section 4a). Sources,
  definitions, edits and hand-overs book what crosses the boundary in the
  ledger (the tile set's `Ledger` type): volume, mass and energy each
  equal their initial total plus what was booked, after every step and
  every edit (every gate checks it). A world's ledger is the graph's and
  the tile set's summed (`handover::ledger_holds`).
- **Positivity.** The outflow limit keeps every amount at or above zero.
- **Order and thread independence.** Phases A (levels), B (laws), C
  (outgoing sums), D (limits), E (apply) are pure maps of the previous
  phase's arrays with integer sums; the commit writes each link and node
  once; waking reads only committed state. Shuffled orders, 2 to 4
  threads and slices give the same bits (gate 8).
- **Pressurised closed nodes.** A closed node's slot gives a head above its
  crown; links under ceilings take the pressurised radius and no cap. A
  sealed tank pressurised to a lake's level is at rest with it (gate 2).

## 9. Change while running

Every edit keeps the ledger and wakes what it can move: `add_node` (its
contents booked), `add_link` (a breach), `remove_link` (its remainder is a
debt under a unit), `set_opening` (a valve), `remove_node(n, into)` (its
contents and sources go to `into`; a held `into` is restored to its
definition and the difference booked), `split` (a causeway: the parts'
relations must sum to the node's; both keep the old level within a unit,
and the contents are shared by `split_contents` with the parts' volumes
as weights), `merge` (relations and contents add; a held node makes the
merged node held at the sum), `put`, `take` and `transfer` (amounts of the
node's own fluid), `put_contents` (any contents: a second substance,
heat), and the hand-overs `hand_out` and `hand_in` (section 11). Edits on
a materialised node panic. A node a definition sets is not split; a node
whose level follows a function is not merged and takes no other node's
contents in `remove_node`: its contents are its function's amount of its
own liquid, so what arrived would be taken back at the boundary by the
next step, or, of another liquid or energy, make a mixture the function
cannot set. Any node may itself be removed. No edit may run while a
sliced step is in progress.

## 10. Drainage builder

**Input.** A terrain as a cell complex (height, area, neighbours with face
widths and centre distances, outlet flags) and a sea level. A plane grid
and a cube-sphere face are the same to the builder.

**Fill** (Barnes, Lehman and Mulla 2014, priority-flood): each cell's fill
is the lowest level at which its water reaches an outlet. `O(N log N)`.

**Receivers.** A pure function of the fill: the lowest neighbour with a
lower fill (ties by index). On a flat (connected cells of equal fill) every
cell's receiver is the neighbour one step nearer the flat's exits
(breadth-first distance, ties by index). A flat is recomputed whole, since
a new exit changes every distance on it.

**Accumulation.** Kahn's order over the receiver forest: cells and area.

**Classes.** Sea: an outlet or a fill at or below the sea level.
Depression: fill above height. Channel: neither, with accumulated area
above a threshold.

**Depression hierarchy.** Each depression cell's leaf is the pit its
steepest descent on the raw heights reaches. A lake node is a leaf's
cells, its relation built from them (exact). Lakes that touch get a
saddle link at their lowest pass, its width the crest's. Each lake's spill
links leave where receivers leave the depression, floor at the fill. The
hierarchy (which lakes merge at which level) is Kruskal over the saddles.

**Reaches** are walked downstream from channel heads (cells with no or
several channel children) and split at a maximum length; width from
hydraulic geometry `W = W_ref sqrt(A / A_ref)`, storage a prism. Each
reach links downstream to the first owned cell's node. The sea is one
node over every sea cell.

**Determinism.** Ordered containers and index tie-breaks only: the same
terrain gives the same graph on every machine.

**Incremental.** For an edit of cells `R`:

1. Refill: invalidate `R` and the cells draining through it with fill at
   most the edit's highest height; re-flood them from their boundary; then
   lower outward from them while the fill drops (a lowered cell can drain
   its neighbours).
2. Receivers of the cells whose fill changed and their neighbours (whole
   flats).
3. Accumulation along the old and new downstream paths of every changed
   receiver. Only cells whose receiver or accumulation changed go on: a
   cell on the path with the same accumulation keeps its class, its
   children and its reach's width.
4. Leaves of every depression component touching those cells.
5. Nodes: the old owners of those cells are rebuilt, with a closure (a
   rebuilt node that claims another node's cell makes that node rebuilt
   too). Links whose path crossed a dirty cell are relinked. The sea's
   relation changes by the cells that join or leave it, by add and sub.
6. Water: each rebuilt node's amount is split into per-cell parcels at its
   level (old heights for edited cells), and each parcel goes to its
   cell's new owner, or downstream to the first owned cell. The total is
   unchanged to the unit.

The result equals a full build of the edited terrain, field for field
(gate 6). Cost: proportional to the cells whose fill, receiver or
accumulation changes plus the nodes that own them. An edit inside a lake
rebuilds that lake alone; a pit dug on a slope rebuilds the reaches whose
accumulation it changes, down to the sea.

## 11. Hand-overs

`handover.rs` moves a node's fluid into the columns of its region and back.
Step 3b covers a node whole: every column of the region is materialised,
or none. A node covered in part (the boundary link between columns and a
node) is step 3c.

| Function | What it does |
|---|---|
| `materialise(g, n, tiles, columns)` | The node's contents into its columns, well mixed. The node keeps nothing and is marked materialised. |
| `fold_back(g, n, tiles, columns)` | What the columns hold back into the node, whatever class their tiles became; the columns are emptied. |
| `split_contents(cell, table, weights)` | Contents shared over parts by volume weights (the columns, or the two sides of `Graph::split`). |
| `apportion(total, weights)` | Hamilton's rule: the one rule a conserved integer is shared by (also `levels::refine`). |
| `ledger_holds(g, tiles)` | The world's ledger: the graph's and the tile set's summed. |

**The cover.** The columns are open segments of the tile set, each listed
once, and the relation of their floors at the level's cell area
(`Storage::from_cells`, `4^L` units a delta) must equal the node's
relation. Anything else panics ("a partial cover is refused"). A
reservoir column (a segment whose amount the step restores) panics too
("is a reservoir"): what a hand-over put in or took out would be undone by
the next step, and that pairing is not verified. So the
node's region and its columns hold the same volume below every level, and
a column's share of the node's volume is its volume below the node's
level.

**Materialise.** Each column's weight is its exact volume below the
node's exact level, `(z_k - f) a_k + v - v_k` on the relation's piece `k`
that holds the amount `v` (the same factor `4^L / a_k` scales every
weight, so it drops). It is not the level rounded to Q16: a rounded level
can put two columns two units apart. `split_contents` then shares:

- the liquid volume by the weights (`apportion`), then each liquid in turn
  by what is left of every column's volume, the last liquid taking the
  rest, so each column's liquids sum to its volume and each liquid's
  parts to the node's;
- carried substances (gases, aerosols) by the columns' volumes, or by the
  weights when there is no liquid (equal shares for a dry node, whose
  weights are all zero); mass under one unit by the same weights as its
  substance's units;
- the energy by the columns' heat capacities, so every column is at the
  node's temperature within one energy quantum. One liquid at one energy
  a unit gives each column exactly its units times that energy.

The columns are written through `TileSet::set_cells`, which puts each tile
in the Mixed form once, writes its segments and settles it once, so a
tile takes the class its contents need (one liquid at one energy a unit
is Uniform), and queues the tile's window (KERNEL.md section 10). The
graph books what left the node and the tile set what arrived: the same
integers with opposite signs, so the world's ledger does not move.

**Where the fluid is.** A materialised node is marked, not emptied of its
relation: its contents are empty (its amount is zero) and the tiles are
the one place its fluid is. Its relation stays, because the relation is
the region's geometry, which fold back and the cover check need. Its links
rest while it is materialised (`wake` skips them) and edits on it panic.
`hand_out` refuses a node a definition sets, a node a source feeds and a
node with a link that moves or owes a remainder.

**Rest is kept.** Every wet column's units are within one of its exact
share, so its amount in level units is `floor(eta) - f` or one more, and
its head is `floor(eta)` or `floor(eta) + 1`, with `eta` the node's exact
level in delta. Two heads differ by at most one, which with zero velocity
and zero remainder is the kernel's rest rule (`KERNEL.md` section 5): no
link moves. Gate 6 checks the bound and 1,000 steps without a changed bit.

**Fold back.** Only columns at rest fold back: every link touching a
listed segment has zero velocity, zero last flux, and zero remainder of
volume, of every lane and of energy (`TileSet::links_at_rest`). Then the
columns' contents add (masses by substance, the energy; base remainders
and the energy under one unit are in those integers) and the node takes
the sum. Nothing is lost, because at rest there is no kinetic energy and
no fraction in transit. A rule that folded back moving water would lose
its kinetic energy (`1/2 m u^2`, which the kernel does not hold as
energy) and the link remainders; refusing is exact, so it is the rule.
The columns are emptied through `set_cells`: their tiles are Empty, hold
no component arrays, and sleep after one step.

**A round trip** (materialise, then fold back with nothing between)
restores the node bit for bit: every mass, the energy, the amount and the
relation (gate 2).

**Cost.** Both directions are `O(columns)` with one sort of the writes by
tile; `links_at_rest` visits the listed columns and their `-x` and `-y`
neighbours only. Nothing is per step.

## 12. Widths at Earth scale

| Quantity | Extreme | Type | Room |
|---|---|---|---|
| Height (delta) | Mariana -11 km, Everest 8.8 km | `i32` | +-131 km |
| Level (Q16 delta) | 8.8 km = 9.4e12 | `i64` | 2^62 |
| Amount | world ocean 1.34e18 m^3 = 3.5e23 units | `i128` | `i64` overflows 38,000 times over |
| Area | world ocean 3.6e14 m^2 = 5.8e15 units/delta | `i64` | 9.2e18 |
| Accumulated area | Earth 5.1e14 m^2 = 8.2e15 | `u64` | 1.8e19 |
| Discharge | Amazon 2e5 m^3/s = 3.75e18 Q32 units a base step (41% of `i64`) | `i128` | its flux at rate 24, 6.3e25, needs `i128` |
| Gravity product `h dEta T` | `2^43 2^43 2^25` | `u128` | 2^128 |
| Outflow limit `F V` | both up to 2^90 | 256-bit | exact |
| A node's mass | world ocean of water: 3.5e23 units at 1e6 quanta a unit = 3.5e29 quanta | `u128` (`Cell`) | 3.4e38 |
| A node's energy | the same at 20 C: 1.2e9 quanta a unit, 4.3e32 quanta | `u128` (`Cell`) | 3.4e38 |

Gate 10's widths test runs these values through the code paths that hold
them, in debug (overflow checks on) and release.

## 13. Gates

Each gate's numbers are in its test's output (`--nocapture`). Release
build, this machine.

1. **Ledger after every step**: every gate checks `total = initial +
   boundary` after each step and each edit.
2. **Rest** (`graph_gate2_rest`): 120 nodes of five storage kinds
   (prisms, basins from cells, closed tanks, closed tanks pressurised to
   the level, dry nodes), 306 links with random floors, ceilings and
   friction; zero force on every link; 10,000 steps with every link forced
   awake, 2.3 million law evaluations, amounts bit-identical, every flux
   zero.
3. **Two tanks and a pipe** (`graph_gate3_tanks`): frictionless U-tube,
   rate 8 as derived (`omega dt` 0.776), period 33.6311 s against the
   scheme's dispersion relation 33.6296 s (4.3e-5, budget 1.7e-3) and the
   analytic 34.5368 s (2.6e-2 within the discrete offset 2.8e-2); samples
   peak between `A cos(theta/2)` and `A` exactly (0.9304 to 1.0000 m).
   Manning decay: `1/A` slope 0.03543 against the averaged law 0.03547
   (9.7e-4, budget 5.8e-2). Overdamped: rest after 2400 s within the rest
   band of the total's level; a further hour of base steps does no link
   step.
4. **River** (`graph_gate4_river`): 30 reaches of 1 km, `S0` 5e-4, `n`
   0.03 (as held in Q16), 100 m^3/s: normal depth 1.86063 m held within
   5.1e-7 m; every link's discharge within 6.3e-7; outflow equals inflow
   to 9.5e-8 over 6 h. Kinematic front 100 to 110 m^3/s: midpoint speed
   1.7880 m/s against the shock speed 1.7729 (8.5e-3, budget 5.8e-2 from
   the celerity spread and the sampling). A 3 m weir: the level at the dam
   matches the weir law with approach velocity to 9.7e-8 m; the M1 curve
   upstream is within the implicit-Euler bound at every reach (worst 7.6
   cm of 2.1 m at reach 14, bound 33 cm).
5. **Lake** (`graph_gate5_lake`): a 400-cell bowl filled at 50 m^3/s;
   every delivered unit is in the lake until it holds `V(spill)` (224
   checks); then it sits 1.2908557 m over the crest against the weir law's
   1.2908557 m (1.8e-10 m).
6. **Drainage** (`graph_gate6_drainage`): tilted plane (fill = height,
   accumulation `i + 1`, one reach a row); cone with a crater (one lake of
   exactly the crater's cells, `V(42 m)` exact, spills at 42 m); a notch,
   its refill and a bump inside, each incremental update equal to a full
   build field for field with the total unchanged (the bump rebuilds the
   lake alone, 484 cells); nested depressions (two lakes, a saddle at 7 m
   with the ridge's 160 m crest, spills at 10 m, one merge at 7 m); twenty
   random edits on a noisy 64 x 64 terrain, each equal to a full build with
   the total unchanged (280 cells recomputed an edit on average); one outlet
   per cell on every terrain.
7. **Contents and hand-overs** (`graph_gate7_handover`, step 3b; every
   expected value derived before the run):
   - Round trips: one liquid at the fill's energy (an amount with an odd
     remainder, and an amount under one level unit), one liquid at 280 K,
     water and dye at 30 C with mass under a unit and odd energy, water
     carrying smoke at 50 C, and dry smoke at 60 C, each at levels 0, 8 and
     17 over a 12 x 10 rough ground: materialise then fold back restores
     the contents, the amount, the fluid and the relation bit for bit, the
     world's ledger holds after each, the one-liquid columns are Uniform
     (8 tiles, none Heat or Mixed) and the tiles are Empty after the fold.
   - Conservation through a change: a 16 x 16 lake at level 2, dye (4
     pours, 160,000,000,074 quanta) and heat (3 columns) through the edit
     API, stepped to rest (96,684 steps), folded back: water mass equal,
     dye equal to the pours, mass and energy equal to the node's before
     plus what the edits booked, as integers.
   - Rest: a 32 x 24 lake materialised over rough ground at level 2: all
     428 wet heads at `floor(eta)` (the derived bound allows `floor(eta)`
     or one more), every tile Uniform, 1,000 steps with no bit changed.
     Then, with the graph's static and held nodes at rest and the tiles
     asleep, 10,000 ticks visit 0 nodes, 0 links and 0 tiles.
   - Kinematic: a triangle tide between 1 m and 1.5 m on a prism of `2^16`
     units a delta feeding a basin: after each of 3,000 base steps the
     level is `f(now)` exactly and the booked volume, mass and energy
     equal the change (`d`, `d 10^6`, `d eps 2^16`); the basin holds what
     was booked (29,483,584 units).
   - Links: two tanks of one fluid move mass and energy with the amount
     for 2,000 steps; a link between water and dye, between water at 20 C
     and 30 C, and a step that would move a mixture panic ("a graph link
     carries amounts only"); a partial cover panics ("a partial cover is
     refused"), and so does a reservoir in the region, in materialise and
     in fold back ("is a reservoir").
   - Edits of held and level nodes: removing a held node or a level node
     into a dynamic one moves the contents exactly and books nothing;
     removing a node into a held one restores the held node to its
     definition and books the removed contents out (volume, mass and
     energy exact); merging a held node that is off its definition with a
     dynamic one holds the sum of the definition and the other's contents
     and books the difference back; two held nodes merge to the sum with
     nothing booked. Removing into a level node and merging a level node
     either way panic.
8. **Order and threads** (`graph_gate8_order`): a 3000-node, 8387-link
   graph far from rest, 3000 base steps (3.1 million link steps a run)
   under sequential, two shuffled orders, 2, 3 and 4 threads, and slices of
   1, 7 and 100 items: bit-identical at six checkpoints, with the limiter
   (33,898), stiff links (1.3 million), the critical cap (1.9 million) and
   the rest rule (397 stops) all reached.
9. **Change while running** (`graph_gate9_edits`): 14 edits mid-run, the
   ledger after each; totals unchanged by internal edits; a closed valve
   carries nothing; the graph rests after the source stops.
10. **Scale** (`examples/graph_throughput.rs`, and `graph_gate10_widths`
    for widths): see section 14.
11. **No floats** (`tests/no_floats.rs`): no float token in `src/`.

## 14. Scale, measured

`examples/graph_throughput.rs`, release, one core of this machine (4
cores, shared with other builds, so timings varied by up to 2.5x between
the two runs; both are given) unless stated.

| What | Measured |
|---|---|
| River network | 2^20 nodes, 2^20 - 1 links (2 km reaches, a binary tree to the sea), built in 1.2 s |
| Bytes | 282 a node (relation, adjacency, contents of one part, derived amount and fluid, flags; 209 before a node held contents), 115 a link (geometry, state, calendar) |
| Moving | 4.6e5 to 5.8e5 link steps a second (4.55e5 with contents, the slowest base step 2.66 s, within the earlier runs' spread); rates 13 and 14 (136 s and 273 s law steps) |
| A base step on every link | 2.2 to 2.7 s on one core, 0.9 to 2.2 s on 2 threads, 0.56 to 1.6 s on 4 |
| The same step in slices | 472 slices of 20,000 items, the slowest 48 to 119 ms |
| At rest | a day of base steps (5,184,000) in 1.3 ms, no link step |
| Drainage, 1024 x 1024 cells | 2.2 to 3.3 s (3.2e5 to 4.7e5 cells a second); 5626 nodes (3608 lakes), 7024 links; 32 bytes a cell |
| Drainage edit, a 5 x 5 pit dug 20 m | 280 ms: 54,603 cells recomputed, 222 nodes rebuilt (the reaches whose accumulation changes, to the sea) |

What scales with what: a base step costs the links due at it, and nothing
when none is due; at rest a graph costs nothing. A planet's network at
rate 13 averages `2^20 / 2^13 = 128` laws a base step: about 0.25 ms a
tick on one core, spread by slices. Bytes go as nodes plus links plus
relation pieces. Drainage costs `O(N log N)` to build and, for an edit,
the cells and nodes whose fill, receiver or accumulation it changes.

## 15. What this does not do

- Links carry one liquid at one energy a unit; a link that would move a
  mixture or fluids at different energies a unit panics (section 4a). f3
  gives links the kernel's component rule.
- A node is handed over whole; a node covered in part by columns (the
  boundary link) is step 3c.

- Supercritical flow and hydraulic jumps (no advection; section 3).
- Approach velocity at a pool's spill (a lake's approach width is zero).
- A spill's crest width is taken at the saddle height only.
- Reaches are prisms: no floodplain storage relation yet (the relation
  supports it; the builder does not make one).
- The drainage builder is sequential. Barnes (2016) tiled parallel
  priority-flood is the scalable path for a planet's terrain.
- Multirate stability is gated, not proven.
- Quadratic friction has a `1/t` tail; rest is defined to the height
  quantum (section 6).
- The threads schedule spawns scoped threads a phase; the engine runs the
  phases on its task system.
