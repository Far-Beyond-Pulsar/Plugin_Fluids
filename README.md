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
| `fluids_sim` | `sim/` | The authoritative solvers: pure integer Rust with no dependency. Today the column kernel for liquids (`sim/KERNEL.md`, `sim/UNITS.md`) and its gates |

The plugin's descriptor, root crate, components and feature are not here yet.

## Substances and heat

`fluids_sim` also says what the kernel's volume is made of and how hot it
is, exactly, in integers (`sim/SUBSTANCES.md`):

| Module | What |
|---|---|
| `substance` | The substance table (rows, transitions, reactions), its validation and compiled form |
| `cell` | A segment's mixed contents: the 64-byte slot block, the energy, the carried remainders; `View` (what every operation takes), `Cell` (the exchange form), `Peek` (reads), `Uniform` |
| `tile` | A tile's storage classes as arrays: uniform (nothing a segment), heat (one substance, energy varying: `heat_split`, `heat_apply`), mixed (`MixedTile`); exact class changes |
| `transport` | Moving a mixture with the kernel's fluxes (`split_outflow`, `receive`), diffusion |
| `round` | Rounding with a carried remainder per entry: every substance's time integral over a link stays within one unit of its exact share |
| `process` | Transitions, decay and reactions in a segment (`react`) |
| `wide` | 256-bit intermediates and division by a reciprocal |

Gates: `sim/tests/subst_gate*.rs`. Cost per class:
`cargo run --release --example substances_cost`.

## Build and test

`fluids_sim` builds alone:

```
cd sim
cargo test --release
cargo run --release --example throughput
```
