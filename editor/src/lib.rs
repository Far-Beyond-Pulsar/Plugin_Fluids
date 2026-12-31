//! The editor of a game's own fluids, `.fluid` files, and what the level
//! editor gets for placing them.
//!
//! | Module | What |
//! |---|---|
//! | [`sheet`] | a file as its form shows it, in measures a person thinks in |
//! | `document` | the file being edited: undo, saving, changes made elsewhere |
//! | `panel` | the tab a file opens in |
//! | [`mode`] | the Fluid tool mode: outlines, drag handles and the preview |
//! | [`settle`] | where a liquid comes to rest, from the ground's heights |
//! | [`assistant`] | what the asset tools need to read and write a file |
//! | [`level_editor`] | the Create menu's entries, named by [`labels`] |
//!
//! It registers nothing itself: the plugin's root crate does (feature
//! `editor`).

rust_i18n::i18n!("locales", fallback = "en");

pub mod assistant;
mod document;
pub mod labels;
pub mod level_editor;
pub mod mode;
mod panel;
mod provider;
pub mod settle;
pub mod sheet;
#[cfg(test)]
mod tests;

pub use provider::{FluidFilesProvider, PROVIDER};
