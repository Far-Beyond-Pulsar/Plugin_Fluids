//! Exact integer fluid state and its kernels (`fluids.md`, section 3).
//!
//! Two parts, one rule: integer quantities moved as integer amounts, so a
//! domain's totals never drift and the state is the same bits on every
//! machine, in any visiting order and for any thread count.
//!
//! - **The column kernel** (phase f1 step 2): liquid amounts moved between
//!   column segments as integer fluxes. `UNITS.md` derives the units and
//!   `KERNEL.md` the scheme. Modules `units`, `fixed`, `columns`, `kernel`.
//! - **Substances and heat** (phase f1 step 1): what the moved amount is
//!   made of and how hot it is. `SUBSTANCES.md` derives it. Modules:
//!   - `substance`: the substance table as data (no code names a
//!     substance), its validation and compiled form;
//!   - `cell`: a mixed cell's contents and the one place their arithmetic
//!     is written ([`cell::View`]), the exchange form [`Cell`] and the
//!     [`Uniform`] class;
//!   - `tile`: the storage classes as arrays (uniform, one substance with
//!     heat, mixed), their transport for the heat class, the exact class
//!     changes and the calls the kernel's tile step makes;
//!   - `transport`: the mixed split over links and the receive;
//!   - `round`: rounding with remainders carried per link, so a dilute
//!     substance and a small energy share move with the flow;
//!   - `process`: transitions, decay and reactions in a cell;
//!   - `wide`: 256-bit intermediates and division by an invariant divisor.
//!
//! No float type or float arithmetic appears in this library: the crate
//! denies `clippy::float_arithmetic`, and `tests/no_floats.rs` rejects any
//! `f32`/`f64` token in `src/`.

#![deny(clippy::float_arithmetic, clippy::float_cmp, clippy::cast_precision_loss)]

pub mod cell;
pub mod columns;
pub mod fixed;
pub mod kernel;
pub mod process;
pub mod round;
pub mod substance;
pub mod tile;
pub mod transport;
pub mod units;
pub mod wide;

pub use cell::{Booked, Cell, Peek, Slot, SlotBlock, Uniform, View};
pub use columns::{Columns, GridSpec, Ledger, SegmentSpec};
pub use kernel::Schedule;
pub use process::{Effect, react};
pub use substance::{Compiled, Phase, Rate, SubstanceId, Table, TableError};
pub use tile::{HeatFace, HeatScratch, HeatTile, MixedTile, heat_apply, heat_split};
pub use transport::{Packet, SplitScratch, receive, split_outflow};
pub use units::LevelConsts;
