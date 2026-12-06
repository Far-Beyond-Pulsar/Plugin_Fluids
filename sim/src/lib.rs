//! Exact integer fluid state and its kernels (`fluids.md`, section 3).
//!
//! This crate holds the liquid column kernel (phase f1 step 2): integer
//! amounts moved as integer fluxes, so a domain's total never drifts and
//! the state is the same bits on every machine and for any thread count.
//! `UNITS.md` derives the units; `KERNEL.md` derives the scheme.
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
pub mod substance;
pub mod transport;
pub mod units;
pub mod wide;

pub use cell::{Booked, Cell, Slot, Uniform};
pub use columns::{Columns, GridSpec, Ledger, SegmentSpec};
pub use kernel::Schedule;
pub use process::{Effect, react};
pub use substance::{Compiled, Phase, Rate, SubstanceId, Table, TableError};
pub use transport::{Packet, SplitScratch, receive, split_outflow};
pub use units::LevelConsts;
