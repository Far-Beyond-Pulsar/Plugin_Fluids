# Plugin_Fluids

`pulsar.fluids`: fluids (water, air, clouds, smoke) as one conserved state: substances, the integer solvers, the gameplay components and the renderer feature that shows them.
Pulsar-Native will vendor this repository at `plugins/vendor/fluids`. Until the
plugin's root crate lands, only `sim/` (`fluids_sim`) is here, and it builds alone.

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
| Pulsar-Native `AGENTS.md`, `.agents/PLUGIN_SYSTEM.md`, `.agents/CRATES.md` | Plugin descriptors, the installed set, submodule pins |

## Rules of `fluids_sim`

- Integer only: no float token in the library (`sim/tests/no_floats.rs`).
- No dependency, no engine type.
- A step's result does not depend on visiting order or thread count, nor on
  which tiles sleep: a sleeping tile holds what stepping it would give
  (`sim/KERNEL.md` section 10). Every write between steps goes through
  `TileSet::edit_tile`, which wakes the tile's window. No scheduling
  policy puts a moving tile to sleep: the slow tail belongs to the
  friction law (`sim/KERNEL.md` section 10, "The slow tail", says what
  such a policy cost when it was built and removed).
- Tests assert properties derived from the scheme, with the derivation in the test's header.

## Key commands

```
cd sim && cargo test --release
```
