//! Exact integer fluid state and its kernels (`fluids.md`, section 3).
//!
//! `UNITS.md` derives the units, `KERNEL.md` the column kernel and its
//! friction, `SUBSTANCES.md` the substances, the energy and how the
//! kernel's phases move them as components, `GRAPH.md` the graph tier.
//! Modules:
//!
//! - `kernel`: the column kernel's phases for one link and one segment
//!   (heads, momentum with semi-implicit friction, share and carry, outflow,
//!   limit, apply).
//! - `tiles`: the tile set: storage, the step over tiles (`step_dense` for a
//!   window of one liquid at one energy, `step_comp` for components), the
//!   tile classes and their settling, the process pass, the contents API
//!   and the ledgers. Its modules: `build`, `schedule`, `step`, `window`,
//!   `dense`, `comp`, `classes`, `edit`, `read`.
//! - `components`: the kernel's phases C to E for components: the fraction
//!   `phi`, a component's flux, a link's friction, a segment's energy.
//! - `energy`: energy as a component (energy level units, `eps V + rho`).
//! - `lanes`: a segment's components as processes and sources see them.
//! - `cell`: the exchange form of a segment's contents, and `Booked`.
//! - `process`: transitions, decay and reactions in one segment.
//! - `substance`: the substance table, its validation and compiled form.
//! - `levels`: amounts across levels (split, join, refine, coarsen).
//! - `storage`: a node's storage relation (level from amount), `GRAPH.md`.
//! - `graph`: the graph tier: nodes that hold contents (masses by
//!   substance and energy, the amount derived) under a storage relation,
//!   joined by local inertial links, stepped at power-of-two rates; static,
//!   held and level-function definitions.
//! - `drainage`: the builder of a terrain's drainage graph and its edits.
//! - `handover`: a whole node's contents into the columns of its region
//!   and back (materialise, fold back), and `apportion`, the one
//!   largest-remainder rule.
//! - `scaled`: scaled integers and exact `a b / c` for the graph tier.
//! - `units`: the integer units and a level's step constants.
//! - `fixed`: rounding shifts, reciprocals and wide comparisons.
//! - `wide`: 256-bit intermediates.
//!
//! No float type or float arithmetic appears in this library: the crate
//! denies `clippy::float_arithmetic`, and `tests/no_floats.rs` rejects any
//! `f32`/`f64` token in `src/`.

#![deny(clippy::float_arithmetic, clippy::float_cmp, clippy::cast_precision_loss)]

pub mod cell;
pub mod components;
pub mod drainage;
pub mod energy;
pub mod fixed;
pub mod graph;
pub mod handover;
pub mod kernel;
pub mod lanes;
pub mod levels;
pub mod process;
pub mod scaled;
pub mod storage;
pub mod substance;
pub mod tiles;
pub mod units;
pub mod wide;

pub use cell::{Booked, Cell, Part};
pub use drainage::{Drainage, DrainageSpec, Terrain};
pub use graph::{Contents, Graph, GraphSchedule, GraphSpec, Kinematic, LevelFn, LinkSpec, NodeFluid, NodeSpec};
pub use lanes::{Lane, Lanes};
pub use process::{Effect, react};
pub use storage::Storage;
pub use substance::{Compiled, Phase, Rate, SubstanceId, Table, TableError};
pub use tiles::{Fluid, GridSpec, Ledger, LinkId, LinkView, Schedule, SegmentSpec, TileSet, TileSummary};
pub use units::{LevelConsts, Settle};
