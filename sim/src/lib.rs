//! The fluid world of `pulsar.fluids`: how much fluid is where, how it flows,
//! and how gameplay moves it.
//!
//! Amounts are exact integers that only ever move. Motion is `f32`. Fluid at
//! rest is a [`World::add_body`] shape and one amount; tiles of columns exist
//! only where something disturbed it. The crate has no dependency and no
//! engine type: it runs the same on a server without a GPU.
//!
//! Start at [`World`]. `KERNEL.md` derives the step and its limits.

mod air;
mod area;
mod body;
mod contents;
mod fluid;
mod grid;
mod kernel;
mod mix;
mod saved;
mod terrain;
mod tile;
mod units;
mod world;

pub use air::{
    AirSample, AirSettings, AirStats, AirValues, BRICK_CELLS, BRICK_POINTS, BrickKey, BrickView, Door, Filled,
    SavedBrick, Winds,
};
pub use area::Area;
pub use body::{BodyId, BodySpec, Supply};
pub use contents::Contents;
pub use fluid::{Burning, Fluid, FluidId, Fluids};
pub use grid::{Ball, BallId, Cell, Frame, Land, Spot};
pub use kernel::N as TILE_CELLS;
pub use saved::{Saved, SavedBody, SavedSquare, Standing};
pub use terrain::{Block, CellRect, Columns, GroundChange, HeightField, Pane, Span, Terrain, for_each_centre};
pub use tile::TileKey;
pub use units::{Amount, CellSize, SOLID, depth, metres};
pub use world::{
    Ahead, ContainerId, End, Fire, FirePlace, Footprint, Hull, HullColumn, LARGEST_LAKE, Ledger, Patch, Place, PortId,
    Sample, SeaChange, SeaPoint, Settings, Side, Stamp, Stats, Style, TileView, Vertex, WetColumn, World,
};
