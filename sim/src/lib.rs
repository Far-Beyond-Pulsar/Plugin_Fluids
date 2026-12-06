//! Exact integer fluid state and its kernels (`fluids.md`, section 3).
//!
//! This crate holds the liquid column kernel (phase f1 step 2) and the tiles
//! it steps (`tiles.rs`), and the hand-over of amounts between levels
//! (`levels.rs`): integer
//! amounts moved as integer fluxes, so a domain's total never drifts and
//! the state is the same bits on every machine and for any thread count.
//! `UNITS.md` derives the units; `KERNEL.md` derives the scheme.
//!
//! No float type or float arithmetic appears in this library: the crate
//! denies `clippy::float_arithmetic`, and `tests/no_floats.rs` rejects any
//! `f32`/`f64` token in `src/`.

#![deny(clippy::float_arithmetic, clippy::float_cmp, clippy::cast_precision_loss)]

pub mod fixed;
pub mod kernel;
pub mod levels;
pub mod tiles;
pub mod units;

pub use tiles::{GridSpec, Ledger, LinkId, LinkView, Schedule, SegmentSpec, TileSet, TileSummary};
pub use units::LevelConsts;
