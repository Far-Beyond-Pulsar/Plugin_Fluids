//! The fluid components (`pulsar.fluids`) and the session that runs their
//! world beside the game.
//!
//! - [`body`], [`port`], [`container`], [`sensor`], [`fire`]: what a level is built
//!   from and what scripts call.
//! - [`session`]: the game thread's side. A play session has one fluid world
//!   while any fluid component or sea is in play; each frame it hands over what
//!   changed.
//! - [`rules`]: how the level says its fluids behave.
//! - [`simulation`]: the fluid world with everything the level put in it, on
//!   its own thread and clock.
//! - `seas`: the seas that others put in the level, which it takes over.
//! - [`globes`]: the planets of the level, where fluid goes all the way round.
//! - [`ground`]: what is solid in the level, as that world asks for it.
//! - [`liquids`]: the fluid as whatever floats or swims asks for it.
//! - [`hulls`]: what floats or stands in it, by the columns it covers.
//! - [`picture`]: its surface as triangles, which the water plugin draws.
//! - [`kept`]: what of it a saved game keeps.
//! - [`online`]: what a server tells its players of it.
//! - [`at_rest`]: what a body looks like while its level is edited.
//! - [`findings`]: what the Problems panel says of the components.
//! - [`events`]: what the components tell scripts.
//!
//! The crate registers nothing: the plugin's root (`fluids_plugin`) does.

pub mod at_rest;
pub mod body;
pub mod container;
pub mod events;
pub mod findings;
pub mod fire;
pub mod fluids;
pub mod globes;
pub mod ground;
pub mod hulls;
pub mod kept;
mod lights;
pub mod liquids;
pub mod online;
#[cfg(feature = "editor")]
mod picker;
pub mod picture;
pub mod port;
pub mod rules;
mod seas;
pub mod sensor;
pub mod session;
pub mod simulation;
pub mod smoke;

pub use body::FluidBodyComponent;
pub use container::FluidContainerComponent;
pub use fire::FluidFireComponent;
pub use kept::FluidStateComponent;
pub use port::{FluidPortComponent, FluidPortKind};
pub use sensor::FluidSensorComponent;
