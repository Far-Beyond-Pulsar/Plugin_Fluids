# Plugin_Fluids

`pulsar.fluids`: fluids (water, air, clouds, smoke) as one conserved state: substances, the integer solvers, the gameplay components and the renderer feature that shows them.
Pulsar-Native vendors this repository at `plugins/vendor/fluids`. The crates
(`fluids_plugin` at the root, `fluids_component` in `component/`, `fluids_sim`
in `sim/`) are members of Pulsar-Native's workspace; `fluids_sim` also builds
alone in a clone of this repository that leaves out the root `Cargo.toml`
(README, "`fluids_sim` alone"). `README.md` describes what each owns and the
substance table's format.

## Required for every agent

Before reading, designing, editing, reviewing or briefing any change here,
load the **`helio-architecture`** skill. Its single source is Helio's
[`.agents/skills/helio-architecture/SKILL.md`](https://github.com/Far-Beyond-Pulsar/Helio/blob/main/.agents/skills/helio-architecture/SKILL.md); in a Pulsar-Native
checkout it is at `crates/renderer/helio/.agents/skills/helio-architecture/SKILL.md`.
That applies to bug fixes, perf work, tests and small changes too.

Follow the skill's steps in order and end with its report section (Design,
AAA comparison, Deleted, Verified). Anything you brief (a subagent, another
session or another agent) must load the skill too. The skill is the single
source of these rules: this file only points to it, so change the skill
rather than copying rules here.

## Docs

| File | What |
|---|---|
| [Helio `docs/architecture/fluids.md`](https://github.com/Far-Beyond-Pulsar/Helio/blob/main/docs/architecture/fluids.md) | The fluid system's design, its phases and "As built" notes |
| `sim/KERNEL.md`, `sim/UNITS.md`, `sim/SUBSTANCES.md` | The column kernel's derivation and friction, the integer units, the substances and energy as the kernel's components |
| `sim/GRAPH.md` | The graph tier: storage relations, what a node holds and the kinds of definition, the link law and what a link moves, rates, the drainage builder, the whole-node hand-over with columns |
| Pulsar-Native `AGENTS.md`, `.agents/PLUGIN_SYSTEM.md`, `.agents/CRATES.md` | Plugin descriptors, the installed set, submodule pins |

## Rules of `fluids_sim`

- Integer only: no float token in the library (`sim/tests/no_floats.rs`).
- No engine type and no dependency, except `serde` behind the optional
  feature `serde` (the row derives the substance table's file format reads).
- A step's result does not depend on visiting order or thread count, nor on
  which tiles sleep: a sleeping tile holds what stepping it would give
  (`sim/KERNEL.md` section 10). Every write between steps goes through
  `TileSet::edit_tile`, which wakes the tile's window. No scheduling
  policy puts a moving tile to sleep: the slow tail belongs to the
  friction law (`sim/KERNEL.md` section 10, "The slow tail", says what
  such a policy cost when it was built and removed).
- Tests assert properties derived from the scheme, with the derivation in the test's header.

## Rules of the plugin

- Only the root crate registers, every registration with `origin`
  (`src/runtime.rs`, and `src/editor.rs` behind `editor`).
- The substance file format reads `fluids_sim`'s row structs; it never
  declares rows of its own. A format change raises
  `fluids_component::format::FORMAT_VERSION` and adds one migration step.
- Ids are positions in the merged table (files in sorted path order). Saved
  state saves names beside ids and remaps by name on load.
- Every table problem is a finding naming its file and row; none is dropped
  or logged instead.

## Key commands

```
# in a Pulsar-Native checkout
cargo test -p fluids_component -p fluids_plugin
cargo test -p fluids_sim --release
# in a clone of this repository, root manifest left out (README, "`fluids_sim` alone")
git sparse-checkout set --no-cone '/*' '!/Cargo.toml'
cd sim && cargo test --release
```
