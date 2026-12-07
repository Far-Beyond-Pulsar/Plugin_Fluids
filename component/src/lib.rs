//! The Fluids plugin's component crate (`pulsar.fluids`). Today it holds the
//! substance table as the plugin's first asset; the components, their
//! methods and events and the service that steps the world come with phase
//! f1 step 5.
//!
//! - [`format`]: the substance file (`*.substances.toml`): `fluids_sim`'s
//!   rows under a format version, its migrations, errors that name the row.
//! - [`project`]: a project's table, the union of its substance files in
//!   path order compiled once, with every problem naming its files and row.
//! - [`findings`]: those problems as findings of the Problems panel.
//! - [`settings`]: the project setting that includes or leaves out the
//!   shipped table.
//! - [`live`]: the open project's table as the editor checks it (the
//!   plugin's `FindingSource`).
//!
//! The crate registers nothing: the plugin's root (`fluids_plugin`) does.

pub mod findings;
pub mod format;
pub mod live;
pub mod project;
pub mod settings;
