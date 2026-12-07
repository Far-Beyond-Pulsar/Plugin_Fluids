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

## Build and test

`fluids_sim` builds alone:

```
cd sim
cargo test --release
cargo run --release --example throughput
```
