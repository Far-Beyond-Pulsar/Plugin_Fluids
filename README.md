# Plugin_Fluids

Fluids (water, air, clouds, smoke) as one conserved state: substances, the integer solvers, the gameplay components and the renderer feature that shows them.

`pulsar.fluids` ("Fluids") is a plugin of
[Pulsar-Native](https://github.com/Far-Beyond-Pulsar/Pulsar-Native), the engine and editor that renders with
[Helio](https://github.com/Far-Beyond-Pulsar/Helio). Pulsar-Native will vendor this repository as a git submodule
at `plugins/vendor/fluids`.

The design and its phases are in Helio's
[`docs/architecture/fluids.md`](https://github.com/Far-Beyond-Pulsar/Helio/blob/main/docs/architecture/fluids.md).

## State

Phase f1 is in progress. What is here:

| Crate | Path | What |
|---|---|---|
| `fluids_sim` | `sim/` | The authoritative solvers: pure integer Rust with no dependency. Today the column kernel for liquids with its friction (`sim/KERNEL.md`, `sim/UNITS.md`), the substances it moves as components (`sim/SUBSTANCES.md`) and their gates |

The plugin's descriptor, root crate, components and feature are not here yet.

## Substances and heat

`fluids_sim` also says what the kernel's volume is made of and how hot it
is, exactly, in integers (`sim/SUBSTANCES.md`):

| Module | What |
|---|---|
| `kernel` | The column kernel's phases for one link and one segment: heads, momentum with semi-implicit friction, share and carry, outflow, limit, apply |
| `tiles` | The tile set: storage per tile class (empty, uniform, heat, mixed), the step (`step_dense` for one liquid at one energy, `step_comp` for components), class changes, the process pass, the contents API and the ledgers. Modules: `build` (columns into tiles, window graphs), `schedule` (which tiles a step visits: exact skipping; the step over a tile list, threads, buffer swap), `step` (one tile: dense or component), `window` (a tile's window and the gathers into it), `dense` (the one-liquid step), `comp` (the component step, by position), `classes` (settle, Mixed form, process pass), `edit` (writes between steps, each waking its tile's window), `read` (reads, totals, state hash) |
| `components` | Phases C to E for components: the fraction `phi`, a component's flux, a link's friction factor, a segment's energy |
| `energy` | Energy as a component: energy level units, `eps V + rho` |
| `lanes` | A segment's components as processes and sources see them |
| `cell` | The exchange form of a segment's contents (`Cell`, `Part`) and `Booked` |
| `process` | Transitions, decay and reactions in one segment (`react`) |
| `substance` | The substance table (rows, transitions, reactions), its validation and compiled form |
| `levels`, `units` | The hand-over of amounts between levels; the integer units and a level's step constants |
| `fixed`, `wide` | Rounding shifts, reciprocals, wide comparisons; 256-bit intermediates |

Gates: `sim/tests/subst_*.rs` (classes, ledgers, processes, transport,
validation, widths), `sim/tests/friction.rs`, and the kernel gates
`gate*.rs`, `widths.rs`, `remainders.rs`, `state_hash.rs`; the component
path's recorded hashes `state_hash_components.rs`, the hand-on across
tile edges through general links `hand_on_general.rs`, a step without
allocations `allocations.rs`, no float token under `src/` `no_floats.rs`,
and sleep (`skip.rs`: skipping gives the same bits, rest costs no tile
step, the wake bound). Cost per class:
`cargo run --release --example throughput` (water, heat, mixed with 2 and
4 components).

## Build and test

`fluids_sim` builds alone:

```
cd sim
cargo test --release
cargo run --release --example throughput
```
