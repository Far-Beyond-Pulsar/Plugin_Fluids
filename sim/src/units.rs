//! Integer units of the column kernel (derivation: `UNITS.md`).
//!
//! Heights are `i32` counts of [`DELTA`] = 2^-14 m. Amounts are `i64` counts
//! of the finest column's area (0.25 m)^2 times one delta = 2^-18 m^3.
//! Inside the kernel every height of level `L` is in that level's amount
//! units (`delta / 4^L`), so a free surface is `floor + amount`.

use crate::fixed::{bits_u128, mantissa, norm32};

/// log2 of the height quantum in metres: delta = 2^-14 m (0.061 mm).
pub const HEIGHT_SHIFT: u32 = 14;
/// Finest column cell side in metres is 2^-FINEST_CELL_SHIFT (0.25 m).
pub const FINEST_CELL_SHIFT: u32 = 2;
/// Coarsest column level: 0.25 m x 2^17 = 32.8 km. An 11 km column at
/// level 18 would overflow `i64` (UNITS.md, "Amount").
pub const MAX_LEVEL: u32 = 17;
/// Fraction bits of a Courant velocity.
pub const C_SHIFT: u32 = 60;
/// Courant number 1 (one cell a step).
pub const C_ONE: i64 = 1 << C_SHIFT;
/// Velocity clamp |c| <= 1/2 (KERNEL.md, "Stability bound").
pub const C_MAX: i64 = C_ONE >> 1;
/// Largest magnitude of any level height or head (UNITS.md, "Surface height").
pub const HEIGHT_LIMIT: i64 = 1 << 62;
/// Open segment ceiling.
pub const OPEN: i64 = i64::MAX;

/// Standard gravity as a rational: 980665 / 100000 m/s^2.
const G_NUM: u128 = 980_665;
const G_DEN: u128 = 100_000;
/// Ticks a second (`pulsar_core::TickMode`'s fixed 1/60 s).
pub const TICKS_PER_SECOND: u32 = 60;

/// One level's step constants, derived from the level, its substeps a tick
/// and the bed roughness, in integer arithmetic only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LevelConsts {
    pub level: u32,
    /// Substeps a 1/60 s tick: `dt = 1 / (60 n)` s.
    pub substeps: u32,
    /// Gravity: a head difference of `dP` units changes the Courant
    /// velocity by `dP * g_mul / 2^g_shift` (Q60).
    pub g_mul: i64,
    pub g_shift: u32,
    /// `g_mul` as a 32-bit mantissa and exponent, for the rest rule's energy
    /// comparison (KERNEL.md section 5).
    pub g_norm: (u64, i32),
    /// Chezy friction `Kf = m / 2^e` per level unit of depth, `m` a 32-bit
    /// mantissa in `[2^31, 2^32)`: `dc = -Kf c|c| / h_bar` (KERNEL.md
    /// section 9, "Friction"), or none.
    pub friction: Option<(u64, i32)>,
}

impl LevelConsts {
    /// Constants for `level` stepped `substeps` times a tick, with an
    /// optional Chezy coefficient `chezy` in m^(1/2)/s.
    ///
    /// Gravity in Q60 per amount unit (UNITS.md, "Gravity constant"):
    /// `g dt^2 (delta / 4^L) / dx^2 * 2^60 = g 2^(50 - 4L) / (3600 n^2)`.
    /// Chezy (KERNEL.md section 7): `dc = -(g dx / (C^2 h)) c|c|` with `h` in
    /// metres; with `h` in level units, `g 2^(3L + 12) / C^2` over `h`.
    pub fn new(level: u32, substeps: u32, chezy: Option<u32>) -> Self {
        assert!(level <= MAX_LEVEL, "level {level} is coarser than the column limit");
        assert!(substeps >= 1);
        let tps = u128::from(TICKS_PER_SECOND);
        let n2 = u128::from(substeps) * u128::from(substeps);
        let (g_mul, g_shift) = mantissa(G_NUM, 50 - 4 * level as i32, G_DEN * tps * tps * n2);
        assert!((1..=126).contains(&g_shift), "gravity shift {g_shift}");
        let friction = chezy.map(|c| {
            assert!(c > 0);
            let c2 = u128::from(c) * u128::from(c);
            let (m, s) = mantissa(G_NUM, 3 * level as i32 + 12, G_DEN * c2);
            assert!((1..=126).contains(&s), "friction shift {s}");
            // The top 32 bits of the 62-bit mantissa: relative error 2^-31.
            ((m as u64) >> 30, s - 30)
        });
        Self {
            level,
            substeps,
            g_mul,
            g_shift: g_shift as u32,
            g_norm: norm32(g_mul as u128),
            friction,
        }
    }

    /// Amount units in one delta of depth at this level: 4^L.
    pub fn units_per_delta(&self) -> i64 {
        1i64 << (2 * self.level)
    }

    /// A height in delta as this level's units, refusing heights outside
    /// the level's range (UNITS.md, "Surface height").
    pub fn height(&self, z: i32) -> i64 {
        let h = i64::from(z) << (2 * self.level);
        assert!(
            h.abs() < HEIGHT_LIMIT,
            "height {z} delta is outside level {}'s range",
            self.level
        );
        h
    }

    /// Slot stiffness of a full segment of height `h` units: the head rises
    /// `K` units a unit of amount above capacity, with
    /// `K = floor(1 / (4 G h))` so the slot's wave Courant number is at most
    /// 1/2 (KERNEL.md section 6). At least 1.
    pub fn slot_k(&self, h: i64) -> i64 {
        assert!(h > 0);
        // 1 / (4 G h) with G = g_mul / 2^(g_shift + 60): 2^(g_shift + 58) / (g_mul h).
        let e = self.g_shift + 58;
        let d = (self.g_mul as u128) * (h as u128);
        // K is capped at 2^40: one unit above the crown then raises the head
        // by 2^40 units, far past any head a stepped flow reaches; the head
        // itself saturates at HEIGHT_LIMIT.
        const K_CAP: u128 = 1 << 40;
        let k = if e <= 126 {
            (1u128 << e) / d
        } else if bits_u128((1u128 << 126) / d) + (e - 126) > 41 {
            K_CAP
        } else {
            ((1u128 << 126) / d) << (e - 126)
        };
        k.clamp(1, K_CAP) as i64
    }
}

/// Seconds a step of `consts` as a rational `(1, 60 n)`.
pub fn step_seconds(consts: &LevelConsts) -> (u32, u32) {
    (1, TICKS_PER_SECOND * consts.substeps)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// G at level 0, one substep: g dt^2 delta / dx^2 = 9.80665 / 3600 *
    /// 2^-14 / 2^-4 = 2.6602e-6 Courant a unit, i.e. 2.6602e-6 * 2^60 in Q60.
    #[test]
    fn gravity_constant_matches_its_definition() {
        let k = LevelConsts::new(0, 1, None);
        // g_mul = floor(980665 2^(50 + s) / 3.6e8).
        let lhs = (k.g_mul as u128) * 360_000_000;
        let rhs = 980_665u128 << (50 + k.g_shift);
        assert!(lhs <= rhs && rhs - lhs < 360_000_000);
    }

    /// At every level, stepped as the step policy steps an 11 km or a 1 m
    /// deep column (`(|u| + sqrt(g h)) dt / dx <= 1/2` with `|u| <=
    /// sqrt(g h)`: `dt = 1/(60 n) <= dx / (4 sqrt(g h))`, so
    /// `n = ceil(4 sqrt(g h) / (60 dx)) = ceil(16 sqrt(g h) / 60 / 2^L)`), one
    /// delta of head moves the Courant velocity by at least one Q60 count:
    /// no level is blind to a one-delta slope.
    #[test]
    fn every_level_has_a_representable_gravity() {
        // 16 sqrt(g h) / 60 for h = 11 km (328.4 m/s: 87.6) and 1 m (3.13
        // m/s: 0.84), rounded up.
        for speed_q in [88u64, 1] {
            for level in 0..=MAX_LEVEL {
                let n = speed_q.div_ceil(1 << level).max(1) as u32;
                let k = LevelConsts::new(level, n, Some(40));
                assert!(k.g_mul >= 1 << 61 && k.g_mul < 1 << 62);
                assert!(k.g_shift <= 126);
                let per_delta = ((k.units_per_delta() as i128) * k.g_mul as i128) >> k.g_shift;
                assert!(per_delta >= 1, "level {level} n {n}: {per_delta}");
            }
        }
    }

    #[test]
    fn heights_respect_the_level_range() {
        let k = LevelConsts::new(17, 1, None);
        assert_eq!(k.height(11_000 << HEIGHT_SHIFT), (11_000i64 << 14) << 34);
        assert!(std::panic::catch_unwind(|| LevelConsts::new(17, 1, None).height(20_000 << 14)).is_err());
        let k = LevelConsts::new(15, 1, None);
        k.height(i32::MAX);
        k.height(i32::MIN + 1);
    }

    /// A full 11 km column fits an i64 at level 17 (UNITS.md table), and
    /// an Earth ocean fits an i128 total.
    #[test]
    fn widths_hold_the_largest_quantities() {
        let deepest: i64 = 11_000 << HEIGHT_SHIFT;
        let at17 = (deepest as i128) << 34;
        assert!(at17 < i64::MAX as i128);
        assert!(((deepest as i128) << 36) > i64::MAX as i128);
        // 1.335e18 m^3 in 2^-18 m^3 units.
        let ocean = 1_335_000_000_000_000_000i128 << 18;
        assert!(ocean < i128::MAX >> 40);
    }

    #[test]
    fn slot_courant_is_at_most_a_half() {
        for (level, n, h) in [(0, 1, 1i64 << 13), (0, 4, 1 << 14), (2, 2, 1 << 20)] {
            let k = LevelConsts::new(level, n, None);
            let kk = k.slot_k(h);
            assert!(kk > 1);
            // G K h <= 1/4: g_mul K h <= 2^(s + 58), and K + 1 would exceed it.
            assert!(k.g_shift + 58 <= 126);
            let lhs = (k.g_mul as u128) * (kk as u128) * (h as u128);
            assert!(lhs <= 1u128 << (k.g_shift + 58), "level {level}");
            let next = (k.g_mul as u128) * (kk as u128 + 1) * (h as u128);
            assert!(next > 1u128 << (k.g_shift + 58), "level {level}");
        }
        // A level whose 2^(s + 58) passes 127 bits saturates at the cap.
        let k = LevelConsts::new(17, 1, None);
        assert_eq!(k.slot_k(1 << 40), 1 << 40);
    }
}
