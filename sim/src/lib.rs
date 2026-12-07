//! Exact integer fluid state and its kernels (`fluids.md`, section 3).
//!
//! This crate holds the liquid column kernel (phase f1 step 2) and the tiles
//! it steps (`tiles.rs`), the hand-over of amounts between levels
//! (`levels.rs`), and substances and heat (phase f1 step 1, `SUBSTANCES.md`).
//! `UNITS.md` derives the units; `KERNEL.md` derives the scheme.
//!
//! No float type or float arithmetic appears in this library: the crate
//! denies `clippy::float_arithmetic`, and `tests/no_floats.rs` rejects any
//! `f32`/`f64` token in `src/`.

#![deny(clippy::float_arithmetic, clippy::float_cmp, clippy::cast_precision_loss)]

pub mod cell;
pub mod energy;
pub mod fixed;
pub mod kernel;
pub mod levels;
pub mod process;
pub mod round;
pub mod substance;
pub mod tile;
pub mod tiles;
pub mod transport;
pub mod units;
pub mod wide;

pub use cell::{Booked, Cell, Peek, Slot, SlotBlock, Uniform, View};
pub use process::{Effect, react};
pub use substance::{Compiled, Phase, Rate, SubstanceId, Table, TableError};
pub use tile::{HeatFace, HeatScratch, HeatTile, MixedTile, heat_apply, heat_split};
pub use tiles::{Fluid, GridSpec, Ledger, LinkId, LinkView, Schedule, SegmentSpec, TileSet, TileSummary};
pub use transport::{Packet, SplitScratch, receive, split_outflow};
pub use units::LevelConsts;
