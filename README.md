# Plugin_Fluids

Fluids (water, fog, clouds, smoke) behind one interface: the fluid world, the gameplay components and what shows them.

`pulsar.fluids` ("Fluids") is a plugin of
[Pulsar-Native](https://github.com/Far-Beyond-Pulsar/Pulsar-Native), the engine and editor that renders with
[Helio](https://github.com/Far-Beyond-Pulsar/Helio). Pulsar-Native will vendor this repository as a git submodule
at `plugins/vendor/fluids`.

## Design

Every fluid is a rest shape plus the difference from it. A pond nobody touched
is a level and an amount, and costs nothing. Where a player digs, pours or
pumps, the world makes tiles of columns that flow, and folds them back when
they settle. Every interaction is one operation, `World::transfer`: move an
exact amount between two ends and return what really moved.

## State

Phase F1 (pond and bucket) is in progress. What is here:

| Crate | Path | What |
|---|---|---|
| `fluids_sim` | `sim/` | The fluid world: ponds at rest, flow over any ground with caves, digging, soaking, buckets, pumps, springs, mixtures. No dependency, no GPU. `sim/KERNEL.md` |

The plugin's descriptor, root crate, components and drawing are not here yet.

## Build and test

`fluids_sim` builds alone:

```
cd sim
cargo test --release
cargo run --release --example throughput
```
