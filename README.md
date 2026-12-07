# Plugin_Fluids

Fluids (water, air, clouds, smoke) as one conserved state: substances, the integer solvers, the gameplay components and the renderer feature that shows them.

`pulsar.fluids` ("Fluids") is a plugin of
[Pulsar-Native](https://github.com/Far-Beyond-Pulsar/Pulsar-Native), the engine and editor that renders with
[Helio](https://github.com/Far-Beyond-Pulsar/Helio). Pulsar-Native vendors this repository as a git submodule
at `plugins/vendor/fluids`.

The design and its phases are in Helio's
[`docs/architecture/fluids.md`](https://github.com/Far-Beyond-Pulsar/Helio/blob/main/docs/architecture/fluids.md).

## What it owns

| Crate | Path | What |
|---|---|---|
| `fluids_plugin` | `./` (`src/`) | The plugin's root crate: the one place it registers everything it contributes (`src/runtime.rs`; `src/editor.rs` with the `editor` feature). Its integration tests are in `tests/`. |
| `fluids_component` | `component/` | The substance table as a project asset: the file format and its version seam, the union of a project's files, the table's problems as findings |
| `fluids_sim` | `sim/` | The authoritative solvers: pure integer Rust, no engine type. The column kernel for liquids with its friction (`sim/KERNEL.md`, `sim/UNITS.md`), the substances it moves as components (`sim/SUBSTANCES.md`), the graph tier for water away from where columns run (`sim/GRAPH.md`) and their gates |

- **Root crate** `fluids_plugin` registers, with its `origin`:
  - the plugin's read-only folder `plugins/Fluids/`, which serves the shipped substance table;
  - the asset-change kind for `*.substances.toml`, so the project watcher publishes their updates;
  - the plugin's project setting `include_shipped_substances`;
  - with `editor`: the plugin's icon and the substance table's findings source.

  A game links it without `editor`; the editor links it with. Other plugins never depend on it.
- **Requires**: nothing. **Provides**: no contract yet. The components, the field contract and the renderer feature come with later phases.

## The substance table

A substance table is one or more files named `<anything>.substances.toml`, anywhere in a project or in an
enabled plugin's folder. The rows are `fluids_sim::substance`'s own structs (`SubstanceRow`, `TransitionRow`,
`ReactionRow`), read with their serde derives (feature `serde` of `fluids_sim`); the format has no row
struct of its own.

```toml
version = 1

[[substances]]
name = "water"
phase = "liquid"
density_g_m3 = 999_975
chezy = 40
diffusion_mm2_s = 0
heat_capacity_mj_kg_k = 4_181_300
energy_j_kg = 0
tags = ["wet"]

[[transitions]]
name = "boil"
from = "water"
to = "water vapour"
when = { above = 373_124 }
latent_j_kg = 2_256_400
```

Units and the meaning of each field are in `sim/SUBSTANCES.md`. Every value is an integer, so a table means
the same on every machine.

- **Format version.** Every file states `version`. A file of an older version is migrated by the steps in
  `fluids_component::format::MIGRATIONS` (step `n` takes version `n` to `n + 1`); a newer, missing or
  non-integer version is refused. An unknown key in a row or at the top of a file is refused.
- **One table.** The table is the union of every substance file, in sorted path order. That order sets the
  ids: substance `i` of the merged list is id `i`. A name defined more than once, in one file or in several,
  is one error naming every row that defines it and their files.
- **Saved state.** Ids are positions in that order, so adding a file can move them. Anything saved with
  substance ids saves the table's names in id order beside them, and a load maps the saved ids to the
  current table by name.
- **The shipped table.** `assets/substances/default.substances.toml` is served read-only at
  `plugins/Fluids/substances/default.substances.toml`: water, water vapour, dry air and smoke, with
  boiling and condensing. Each value names its source. Ice is not shipped yet: the simulation has no solid
  phase yet, and ice carried as an aerosol would leave the liquid's volume, so a freezing pond would lose its
  depth. A project's own files add to the shipped table.
  To replace it, copy it into the project, change the copy, and turn off the project setting
  **Include the shipped substances** (`include_shipped_substances` in the plugin's settings). With the
  setting on, a copy defines every shipped name twice and the table reports one duplicate for each name.
- **Problems.** Every parse and compile error is a Problems-panel finding (Project, error) that names the
  file or files and the row (`Substance 'water': duplicate substance name`) and opens the file. The editor
  reloads the table when a substance file changes, when the plugin set changes or when the setting changes,
  and a fixed problem's finding goes away on that reload.
- **Opening a file.** `.substances.toml` files open in the editor's TOML editor.

## Build and test

The plugin's crates are members of Pulsar-Native's workspace: their dependencies are `workspace = true`. It
builds inside a Pulsar-Native checkout:

```bash
git clone --recursive https://github.com/Far-Beyond-Pulsar/Pulsar-Native
cd Pulsar-Native
cargo check --tests -p fluids_sim -p fluids_component -p fluids_plugin --features fluids_plugin/editor
cargo test -p fluids_component -p fluids_plugin
cargo test -p fluids_sim --release
```

### `fluids_sim` alone, without Pulsar-Native

The simulation's suite must run from a clone of this repository with no Pulsar-Native around it, and these
exact commands must keep working (there is no CI here yet, so they are the check):

```bash
git clone --no-checkout https://github.com/Far-Beyond-Pulsar/Plugin_Fluids
cd Plugin_Fluids
git sparse-checkout set --no-cone '/*' '!/Cargo.toml'
git checkout <branch>
cd sim
cargo test --release
cargo run --release --example throughput
```

The sparse checkout leaves out the plugin's root manifest. `fluids_sim` has no `[workspace]` of its own,
so cargo looks above `sim/` for a workspace root; it reads the root manifest, whose `workspace = true`
dependencies resolve only inside Pulsar-Native, and stops with "failed to find a workspace root". The crate
cannot declare its own `[workspace]` instead: Pulsar's workspace lists the plugin's root crate
(`plugins/vendor/fluids`) as a member, cargo counts every crate under a member's directory as a member
too (an `exclude` does not override that), and a member that is its own workspace root is the error
"multiple workspace roots found". The root crate stays at the plugin's directory, because every Pulsar
plugin's root crate is the package beside its `pulsar-plugin.toml`. `sim/Cargo.lock` is the lock of these
standalone builds.

### `fluids_sim` modules

| Module | What |
|---|---|
| `kernel` | The column kernel's phases for one link and one segment: heads, momentum with semi-implicit friction and the settle drag, share and carry, outflow, limit, apply |
| `tiles` | The tile set: storage per tile class (empty, uniform, heat, mixed), the step (`step_dense` for one liquid at one energy, `step_comp` for components), class changes, the process pass, the contents API and the ledgers. Modules: `build` (columns into tiles, window graphs), `schedule` (which tiles a step visits: exact skipping; the step over a tile list, threads, buffer swap), `step` (one tile: dense or component), `window` (a tile's window and the gathers into it), `dense` (the one-liquid step), `comp` (the component step, by position), `classes` (settle, Mixed form, process pass), `edit` (writes between steps, each waking its tile's window), `read` (reads, totals, state hash) |
| `components` | Phases C to E for components: the fraction `phi`, a component's flux, a link's friction factor, a segment's energy |
| `energy` | Energy as a component: energy level units, `eps V + rho` |
| `lanes` | A segment's components as processes and sources see them, and the one rule a liquid volume is derived from masses by (`liquid_units`, also a graph node's amount) |
| `cell` | The exchange form of a segment's contents (`Cell`, `Part`) and `Booked` |
| `process` | Transitions, decay and reactions in one segment (`react`) |
| `substance` | The substance table (rows, transitions, reactions), its validation and compiled form |
| `levels`, `units` | Amounts across levels (split, join, refine by `apportion`, coarsen); the integer units, a level's step constants and the settle drag's settings (`Settle`) |
| `fixed`, `wide` | Rounding shifts, reciprocals, wide comparisons; 256-bit intermediates |
| `storage`, `graph` | A node's storage relation (level from amount); the graph tier: nodes that hold contents (masses by substance and energy, the amount derived from them), static, held or following a level function, joined by local inertial links that carry one fluid, stepped at power-of-two rates (`sim/GRAPH.md`) |
| `drainage`, `handover`, `scaled` | The builder of a terrain's drainage graph and its edits; a whole node's contents into the columns of its region and back (materialise, fold back, exact) and `apportion`, the one largest-remainder rule; scaled integers and exact `a b / c` for the graph tier |

Gates: `sim/tests/subst_*.rs` (classes, ledgers, processes, transport,
validation, widths), `sim/tests/friction.rs`, the settle drag `settle.rs`, and the kernel gates
`gate*.rs`, `widths.rs`, `remainders.rs`, `state_hash.rs`; the component
path's recorded hashes `state_hash_components.rs`, the hand-on across
tile edges through general links `hand_on_general.rs`, a step without
allocations `allocations.rs`, no float token under `src/` `no_floats.rs`,
and sleep (`skip.rs`: skipping gives the same bits, rest costs no tile
step, the wake bound). Cost per class:
`cargo run --release --example throughput` (water, heat, mixed with 2 and
4 components).
