//! The editor of a game's own fluids, `.fluid` files.
//!
//! | Module | What |
//! |---|---|
//! | [`sheet`] | a file as its form shows it, in measures a person thinks in |
//! | `document` | the file being edited: undo, saving, changes made elsewhere |
//! | `panel` | the tab a file opens in |
//!
//! It registers nothing itself: the plugin's root crate does (feature
//! `editor`).

rust_i18n::i18n!("locales", fallback = "en");

mod document;
mod panel;
mod provider;
pub mod sheet;
#[cfg(test)]
mod tests;

pub use provider::{FluidFilesProvider, PROVIDER};
