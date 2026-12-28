//! The units: depths, amounts and cell sizes.
//!
//! A depth or a height is an `i32` count of [`DEPTH_UNIT`] (2^-17 m, 7.6
//! micrometres), so heights reach 11 km either side of the world's zero. An
//! [`Amount`] is a count of 2^-21 m^3 (0.48 millilitres). A cell's size is a
//! power of two of metres, so one depth unit over one cell is a whole number of
//! amount units, and moving water between a column and an account never rounds.

use std::fmt;
use std::iter::Sum;
use std::ops::{Add, AddAssign, Neg, Sub, SubAssign};

/// Depth units in a metre.
pub const DEPTH_PER_METRE: f64 = 131_072.0;
/// Metres in a depth unit.
pub const DEPTH_UNIT: f64 = 1.0 / DEPTH_PER_METRE;
/// Amount units in a cubic metre.
pub const AMOUNT_PER_M3: f64 = 2_097_152.0;

/// The floor of a column with no room for fluid, and the ceiling of an open one.
pub const SOLID: i32 = i32::MAX;
/// The highest height a floor, ceiling or surface may have (11.4 km). Two
/// neighbouring surfaces differ by less than 16 km, so their drop fits an `i32`.
pub const HEIGHT_LIMIT: i32 = 1_500_000_000;

/// Metres to depth units, held inside [`HEIGHT_LIMIT`].
pub fn depth(metres: f64) -> i32 {
    let limit = f64::from(HEIGHT_LIMIT);
    (metres * DEPTH_PER_METRE).round().clamp(-limit, limit) as i32
}

/// Depth units to metres.
pub fn metres(depth: i32) -> f64 {
    f64::from(depth) * DEPTH_UNIT
}

/// An exact amount of fluid. Amounts are only moved, never recomputed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Amount(pub i64);

impl Amount {
    pub const ZERO: Self = Self(0);
    pub const MAX: Self = Self(i64::MAX);

    /// The amount nearest to a volume in cubic metres.
    pub fn from_m3(volume: f64) -> Self {
        Self((volume * AMOUNT_PER_M3).round() as i64)
    }

    /// The amount nearest to a volume in litres.
    pub fn from_litres(litres: f64) -> Self {
        Self::from_m3(litres / 1000.0)
    }

    pub fn m3(self) -> f64 {
        self.0 as f64 / AMOUNT_PER_M3
    }

    pub fn litres(self) -> f64 {
        self.m3() * 1000.0
    }

    pub fn is_zero(self) -> bool {
        self.0 == 0
    }
}

impl fmt::Display for Amount {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:.3} L", self.litres())
    }
}

impl Add for Amount {
    type Output = Self;
    fn add(self, other: Self) -> Self {
        Self(self.0 + other.0)
    }
}

impl Sub for Amount {
    type Output = Self;
    fn sub(self, other: Self) -> Self {
        Self(self.0 - other.0)
    }
}

impl Neg for Amount {
    type Output = Self;
    fn neg(self) -> Self {
        Self(-self.0)
    }
}

impl AddAssign for Amount {
    fn add_assign(&mut self, other: Self) {
        self.0 += other.0;
    }
}

impl SubAssign for Amount {
    fn sub_assign(&mut self, other: Self) {
        self.0 -= other.0;
    }
}

impl Sum for Amount {
    fn sum<I: Iterator<Item = Self>>(iter: I) -> Self {
        Self(iter.map(|a| a.0).sum())
    }
}

/// The width of a column. One size serves a whole world.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CellSize {
    Quarter,
    #[default]
    Half,
    One,
    Two,
}

impl CellSize {
    pub const ALL: [Self; 4] = [Self::Quarter, Self::Half, Self::One, Self::Two];

    /// The size nearest to a width in metres.
    pub fn nearest(metres: f64) -> Self {
        let off = |size: &Self| (size.metres() - metres).abs();
        let nearest = Self::ALL.into_iter().min_by(|a, b| off(a).total_cmp(&off(b)));
        nearest.unwrap_or_default()
    }

    pub fn metres(self) -> f64 {
        match self {
            Self::Quarter => 0.25,
            Self::Half => 0.5,
            Self::One => 1.0,
            Self::Two => 2.0,
        }
    }

    /// Amount units in one depth unit over one cell.
    pub fn amount_per_depth(self) -> i64 {
        match self {
            Self::Quarter => 1,
            Self::Half => 4,
            Self::One => 16,
            Self::Two => 64,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_depth_unit_over_a_cell_is_a_whole_amount() {
        for cell in CellSize::ALL {
            let volume = cell.metres() * cell.metres() * DEPTH_UNIT;
            assert_eq!(volume * AMOUNT_PER_M3, cell.amount_per_depth() as f64);
        }
    }

    #[test]
    fn heights_stay_inside_the_range() {
        assert_eq!(depth(1.0), 131_072);
        assert_eq!(depth(1e9), HEIGHT_LIMIT);
        assert_eq!(depth(-1e9), -HEIGHT_LIMIT);
        assert!(metres(HEIGHT_LIMIT) > 11_000.0);
    }
}
