# Plugin_Fluids

`pulsar.fluids`: fluids (water, air, clouds, smoke) as one conserved state: the fluid world, the gameplay components and the renderer feature that shows them.
Pulsar-Native vendors this repository at `plugins/vendor/fluids`. `sim/` (`fluids_sim`) also builds alone;
the rest builds only inside a Pulsar-Native checkout (see `README.md`).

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
| `README.md` | The design in short, and what is built |
| `sim/KERNEL.md` | What a step computes, why amounts are exact, limits, measurements |
| Pulsar-Native `AGENTS.md`, `.agents/PLUGIN_SYSTEM.md`, `.agents/CRATES.md` | Plugin descriptors, the installed set, submodule pins |

## Rules of `fluids_sim`

- Amounts are integers that only move. Every new operation keeps `World::balance` at zero, and its test says so.
- Motion is `f32`. Nothing may depend on two machines agreeing to the last bit.
- No dependency, no engine type: the ground comes in through `Terrain`.
- A step costs what moves, never what exists. Nothing walks every body or tile each step for work.
- A phase of the step reads only what the phases before it wrote.
- Tests assert behaviour or an exact solution, with bounds that say where they come from.

## Rules of the plugin

- Only `fluids_component::simulation` touches the `World`, under one lock that is let go between steps.
- Every component is a `Thing` that says what it puts there. The game thread compares and sends differences; it keeps no other state.
- What is solid comes from `pulsar_solids`. Name no kind of ground.

## Key commands

```
just test-crate fluids_plugin                     from the Pulsar-Native root
cargo test -p installed_plugins --test fluids     from the Pulsar-Native root
cd sim && cargo test --release
cd sim && cargo run --release --example throughput
```
