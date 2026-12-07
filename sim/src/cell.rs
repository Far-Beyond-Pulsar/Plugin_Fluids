//! A segment's contents in exchange form (SUBSTANCES.md section 4): the
//! mass of each substance and one sensible energy. Tests, gameplay and
//! class changes read and write a segment through it; it is data only.
//! The step moves contents as components in the tile's own storage
//! (`tiles.rs`), and processes and sources work on [`Lanes`](crate::lanes::Lanes).

use crate::substance::SubstanceId;

/// One substance's mass in a cell, in mass quanta (2^-18 g).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Part {
    pub id: SubstanceId,
    pub mass: u128,
}

/// A cell's contents: parts in ascending id, none empty, and sensible
/// energy in energy quanta (2^-18 mJ).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Cell {
    pub parts: Vec<Part>,
    pub energy: u128,
}

/// Mass and total energy (sensible plus content) that crossed a boundary
/// of the domain: a source, a sink, a reservoir.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Booked {
    pub mass: i128,
    pub energy: i128,
}

impl core::ops::AddAssign for Booked {
    fn add_assign(&mut self, o: Self) {
        self.mass += o.mass;
        self.energy += o.energy;
    }
}
