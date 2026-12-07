//! Integer units of the column kernel (derivation: `UNITS.md`).
//!
//! Heights are `i32` counts of delta = 2^-14 m at every level. At level `L`
//! an amount is counted in level units, one delta of depth over the
//! level's cell (`4^L` base units of 2^-18 m^3), so a free surface is
//! `floor + amount` and every head, floor and amount is an `i32` count of
//! delta. A column keeps the part of its amount under one level unit as a
//! remainder in base units (`levels.rs`). A level steps
//! `dt = 2^L / (60 n)` s, so the Courant number of a speed does not depend
//! on the level.

use crate::substance::Rate;

/// log2 of the height quantum in metres: delta = 2^-14 m (0.061 mm).
pub const HEIGHT_SHIFT: u32 = 14;
/// Finest column cell side in metres is 2^-FINEST_CELL_SHIFT (0.25 m).
pub const FINEST_CELL_SHIFT: u32 = 2;
/// Coarsest column level: 0.25 m x 2^17 = 32.8 km (UNITS.md, "Levels").
pub const MAX_LEVEL: u32 = 17;
/// Largest substep count a level step (UNITS.md, "Gravity").
pub const MAX_SUBSTEPS: u32 = 4096;
/// Fraction bits of a stored velocity (the accumulator): Courant, Q62.
pub const C_SHIFT: u32 = 62;
/// Fraction bits of the transport velocity, the accumulator's high word.
pub const CT_SHIFT: u32 = 30;
/// Fraction bits of a flux remainder (an amount in level units).
pub const R_SHIFT: u32 = 30;
/// Fraction bits of an amount in transit.
pub const T_SHIFT: u32 = 16;
/// Courant number 1 (one cell a step).
pub const C_ONE: i64 = 1 << C_SHIFT;
/// Velocity clamp |c| <= 1/2 (KERNEL.md, "Stability bound").
pub const C_MAX: i64 = C_ONE >> 1;
/// Largest magnitude of any floor, ceiling or head, in delta (65.5 km).
/// Differences of two heads and depths in an opening then fit `i32`.
pub const HEIGHT_LIMIT: i32 = (1 << 30) - 1;
/// Open segment ceiling.
pub const OPEN: i32 = i32::MAX;

/// Standard gravity as a rational: 980665 / 100000 m/s^2.
const G_NUM: u128 = 980_665;
const G_DEN: u128 = 100_000;
/// Ticks a second (`pulsar_core::TickMode`'s fixed 1/60 s).
pub const TICKS_PER_SECOND: u32 = 60;

/// Fraction bits of a substance's friction factor `g / C^2`
/// ([`friction_factor`]).
pub const FRICTION_SHIFT: u32 = 40;

/// A Chezy coefficient `chezy` (m^(1/2)/s) as the friction factor
/// `floor(2^40 g / C^2)` a substance row carries (KERNEL.md section 7); 0
/// for 0 (frictionless). At most `2^40 g` = 2^43.3 (C = 1); at C = 40 it
/// is 2^32.6, a relative step of 2^-32.6.
pub fn friction_factor(chezy: u32) -> u64 {
    if chezy == 0 {
        return 0;
    }
    let c2 = u128::from(chezy) * u128::from(chezy);
    ((G_NUM << FRICTION_SHIFT) / (G_DEN * c2)) as u64
}

/// The settle drag's two settings (KERNEL.md section 7, "The settle
/// drag"), authored in integer physical units: while a link is moving,
/// slower than `speed_um_s` (micrometres a second) and not driven (not
/// accelerated in its direction of motion), its velocity is also divided
/// by `1 + rate dt`, `rate` in parts per 2^24 a second (SUBSTANCES.md 2.5).
/// Zero in either is off, the default. The crate ships no values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settle {
    pub speed_um_s: u32,
    pub rate: Rate,
}

impl Settle {
    /// The drag off.
    pub const OFF: Self = Self {
        speed_um_s: 0,
        rate: Rate(0),
    };
}

impl Default for Settle {
    fn default() -> Self {
        Self::OFF
    }
}

/// One level's step constants, derived from the level and its substeps in
/// integer arithmetic only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LevelConsts {
    pub level: u32,
    /// Substeps: a step is `dt = 2^L / (60 n)` s.
    pub substeps: u32,
    /// Gravity: a head difference of one delta changes the velocity by
    /// `g62` (Q62 Courant): `G = g dt^2 delta / dx^2 = g 2^-14 / (225 n^2)`.
    pub g62: i64,
    /// `ceil(2^62 / g62)`: a head difference of this many delta changes the
    /// velocity by at least one Courant, which the clamp saturates.
    pub g_sat: u64,
    /// The settle drag as authored ([`Settle`]), and per level: the speed
    /// as a transport velocity (Q30, at most 2^38.2) and `Lambda = rate dt`
    /// (Q32, at most 2^51.1); both 0 when the drag is off
    /// ([`Self::with_settle`]).
    pub settle: Settle,
    pub settle_ct: u64,
    pub settle_lambda: u64,
}

impl LevelConsts {
    /// Constants for `level` stepped `substeps` times in `2^L` ticks.
    ///
    /// Gravity (UNITS.md, "Gravity"): `dt / dx = 4 / (60 n) = 1 / (15 n)` at
    /// every level, so `G 2^62 = 980665 2^48 / (100000 225 n^2)`, rounded.
    pub fn new(level: u32, substeps: u32) -> Self {
        assert!(level <= MAX_LEVEL, "level {level} is coarser than the column limit");
        assert!((1..=MAX_SUBSTEPS).contains(&substeps), "substeps {substeps}");
        let n2 = u128::from(substeps) * u128::from(substeps);
        let den = G_DEN * 225 * n2;
        let g62 = ((G_NUM << 48) + den / 2) / den;
        Self {
            level,
            substeps,
            g62: g62 as i64,
            g_sat: (1u128 << 62).div_ceil(g62) as u64,
            settle: Settle::default(),
            settle_ct: 0,
            settle_lambda: 0,
        }
    }

    /// These constants with the settle drag `s`, converted to this level
    /// (KERNEL.md section 7): the speed as a transport velocity,
    /// `settle_ct = ceil(speed 2^30 / (15 n 10^6))` in Q30 (`u dt / dx =
    /// u / (15 n)` Courant at every level), so `|c_t| < settle_ct` exactly
    /// when `|c_t|` is under the speed; and `settle_lambda = floor(rate
    /// 2^(L + 8) / (60 n))`, `Lambda = rate dt` in Q32 with `dt = 2^L / (60
    /// n)` s and the rate in parts per 2^24 a second. Both 0 when either
    /// setting is 0.
    pub fn with_settle(self, s: Settle) -> Self {
        let on = s.speed_um_s != 0 && s.rate.0 != 0;
        let n = u128::from(self.substeps);
        let ct = (u128::from(s.speed_um_s) << CT_SHIFT).div_ceil(15 * n * 1_000_000);
        let lambda = (u128::from(s.rate.0) << (self.level + 8)) / (u128::from(TICKS_PER_SECOND) * n);
        Self {
            settle: s,
            settle_ct: if on { ct as u64 } else { 0 },
            settle_lambda: if on { lambda as u64 } else { 0 },
            ..self
        }
    }

    /// The Chezy friction of a link whose friction factor is `r`
    /// ([`friction_factor`]) as the kernel reads it: `Kf = m / 2^e` per
    /// delta of depth, `m` in `[2^31, 2^32)`, or `(0, 0)` for none.
    ///
    /// Chezy (KERNEL.md section 7): `dc = -(g dx / (C^2 h)) c|c|` with `h`
    /// in metres; with `h` in delta and `dx = 2^(L - 2)` m, `Kf` is
    /// `(g / C^2) 2^(L + 12)` = `r 2^(L - 28)`. Normalising `r` to 32 bits
    /// drops at most 2^-31 of it.
    #[inline(always)]
    pub fn kf(&self, r: u64) -> (u64, i32) {
        if r == 0 {
            return (0, 0);
        }
        let sh = 32 - r.leading_zeros() as i32;
        let m = if sh >= 0 { r >> sh } else { r << -sh };
        (m, 28 - self.level as i32 - sh)
    }

    /// Base units (2^-18 m^3) in one level unit: 4^L.
    pub fn base_per_unit(&self) -> u64 {
        1u64 << (2 * self.level)
    }

    /// A height in delta, refusing heights outside the kernel's range
    /// (UNITS.md, "Heights").
    pub fn height(&self, z: i32) -> i32 {
        assert!(
            z.unsigned_abs() <= HEIGHT_LIMIT as u32,
            "height {z} delta is outside the kernel's range"
        );
        z
    }

    /// Slot stiffness of a full segment of height `h` delta: the head rises
    /// `K` delta a level unit above capacity, with `K = floor(1 / (4 G h))`
    /// so the slot's wave Courant number is at most 1/2 (KERNEL.md section
    /// 6). At least 1, at most `i32::MAX`.
    pub fn slot_k(&self, h: i32) -> i32 {
        assert!(h > 0);
        // 1 / (4 G h) with G = g62 / 2^62.
        let k = (1u128 << 60) / (self.g62 as u128 * h as u128);
        k.clamp(1, i32::MAX as u128) as i32
    }
}

/// The rate denominator of a step, `2^24` times its steps a second:
/// `60 n 2^(24 - L)`, an integer at every level (processes, SUBSTANCES.md
/// 6.3).
pub fn rate_den(consts: &LevelConsts) -> u128 {
    (u128::from(TICKS_PER_SECOND) * u128::from(consts.substeps)) << (crate::substance::RATE_SHIFT - consts.level)
}

/// Seconds a step of `consts` as a rational `(2^L, 60 n)`.
pub fn step_seconds(consts: &LevelConsts) -> (u64, u64) {
    (
        1u64 << consts.level,
        u64::from(TICKS_PER_SECOND) * u64::from(consts.substeps),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// G at one substep: g dt^2 delta / dx^2 = 9.80665 / 225 * 2^-14 =
    /// 2.6602e-6 Courant a delta, at every level.
    #[test]
    fn gravity_constant_matches_its_definition() {
        for level in [0, 9, MAX_LEVEL] {
            for n in [1u32, 3, 64, MAX_SUBSTEPS] {
                let k = LevelConsts::new(level, n);
                let den = 22_500_000u128 * u128::from(n) * u128::from(n);
                let exact2 = 980_665u128 << 49; // 2 G 2^62 den
                let got2 = 2 * (k.g62 as u128) * den;
                assert!(got2.abs_diff(exact2) <= den, "level {level} n {n}");
                assert_eq!(k.g62, LevelConsts::new(0, n).g62);
                assert!(u128::from(k.g_sat) * k.g62 as u128 >= 1 << 62);
                assert!(u128::from(k.g_sat - 1) * (k.g62 as u128) < 1 << 62);
            }
        }
    }

    /// Every bound UNITS.md states for gravity, at one substep (the largest
    /// G) and at `MAX_SUBSTEPS` (the smallest), at level 0 and at the
    /// coarsest level:
    /// - `g_sat g62` fits 63 bits, so the saturated product cannot wrap;
    /// - a transit quantum (2^-16 delta) of head moves the accumulator by
    ///   at least 8 counts, so every force the heads resolve is resolved;
    /// - the fraction product `(2^16 - 1) g62` fits 63 bits.
    #[test]
    fn gravity_widths_hold_at_every_level_and_substep() {
        for level in [0, MAX_LEVEL] {
            for n in [1, MAX_SUBSTEPS] {
                let k = LevelConsts::new(level, n);
                let g = k.g62 as u128;
                assert!(u128::from(k.g_sat) * g + g < 1 << 63);
                assert!(g >> T_SHIFT >= 8, "n {n}: {g}");
                assert!(((1u128 << T_SHIFT) - 1) * g < 1 << 63);
                // The largest head difference with transit: |dP| < 2^31 delta,
                // transit 2^18 a column times K <= 2^31.
                let x_max = (1u128 << (31 + T_SHIFT)) + (1u128 << (18 + 31)) * 2;
                assert!(x_max < 1 << 63);
            }
        }
    }

    /// Heights: any authored `i32` within +-HEIGHT_LIMIT; a difference of two
    /// heads and a depth in an opening fit `i32`; two depths fit `i64`.
    #[test]
    fn heights_respect_the_range() {
        let k = LevelConsts::new(17, 1);
        assert_eq!(k.height(11_000 << HEIGHT_SHIFT), 11_000 << HEIGHT_SHIFT);
        k.height(HEIGHT_LIMIT);
        k.height(-HEIGHT_LIMIT);
        assert!(std::panic::catch_unwind(|| LevelConsts::new(0, 1).height(HEIGHT_LIMIT + 1)).is_err());
        assert!(2 * i64::from(HEIGHT_LIMIT) <= i64::from(i32::MAX));
        // An 11 km column in level units at every level: 2^27.4 delta.
        assert!((11_000i64 << HEIGHT_SHIFT) < i64::from(HEIGHT_LIMIT));
    }

    /// Velocities: the clamp in the accumulator, its high word in 32 bits,
    /// and the flux `h c_t + r` in 64 bits for the deepest opening.
    #[test]
    fn velocity_and_flux_widths() {
        assert_eq!(C_MAX >> (C_SHIFT - CT_SHIFT), 1 << 29);
        // c0 + advection (in [-C_MAX, C_MAX]) minus gravity (<= 2^62).
        assert!(i128::from(C_MAX) + (1i128 << 62) <= i128::from(i64::MAX));
        let h_max = 2 * i64::from(HEIGHT_LIMIT);
        let x = h_max as i128 * (1i128 << 29) + (1i128 << 31) + (1i128 << R_SHIFT);
        assert!(x < 1i128 << 61);
        // A flux: at most 2^30 + 2 level units, so an outflow of four fits i64
        // and a flux fits i32.
        assert!((x >> R_SHIFT) + 1 < 1i128 << 31);
        assert!(4 * ((x >> R_SHIFT) + 1) < 1i128 << 63);
    }

    /// Remainders: `4^L` base units in a level unit fit `u64` with room for
    /// the largest column (`i32::MAX` level units) in an `i128`.
    #[test]
    fn base_units_fit() {
        let top = LevelConsts::new(MAX_LEVEL, 1).base_per_unit();
        assert_eq!(top, 1 << 34);
        assert!((i32::MAX as i128) * top as i128 + top as i128 <= 1i128 << 66);
        // Earth's ocean, 1.335e18 m^3 = 2^78.2 base units, in an i128 ledger.
        let ocean = 1_335_000_000_000_000_000i128 << 18;
        assert!(ocean < i128::MAX >> 40);
    }

    /// The friction factor and its kernel form: `r = floor(2^40 g / C^2)`,
    /// and `Kf = m / 2^e = r 2^(L - 28)` within 2^-31 of `r` from below,
    /// at the finest and coarsest levels, for the roughest and smoothest
    /// rows.
    #[test]
    fn friction_factor_and_its_mantissa() {
        assert_eq!(friction_factor(0), 0);
        for c in [1u32, 40, 90, 10_000] {
            let r = u128::from(friction_factor(c));
            let d = G_DEN * u128::from(c) * u128::from(c);
            assert!(r * d <= G_NUM << FRICTION_SHIFT && (r + 1) * d > G_NUM << FRICTION_SHIFT);
            for level in [0, 8, MAX_LEVEL] {
                let (m, e) = LevelConsts::new(level, 1).kf(r as u64);
                assert!((1u64 << 31..1u64 << 32).contains(&m));
                // Kf 2^(28 - L) = m 2^(28 - L - e) = m 2^sh.
                let sh = 28 - level as i32 - e;
                let back = if sh >= 0 {
                    u128::from(m) << sh
                } else {
                    u128::from(m) >> -sh
                };
                assert!(back <= r && (r - back) << 31 <= r, "C {c} level {level}");
            }
        }
    }

    /// The settle drag per level: the speed's transport velocity is the
    /// smallest `c_t` at or above `speed / (15 n)` Courant, `Lambda` is
    /// `rate dt` in Q32 from below by under one count, both 0 when either
    /// setting is 0, and the widest values (`u32::MAX` each, level 17, one
    /// substep) fit the widths the kernel assumes (2^38.2 and 2^51.1).
    #[test]
    fn settle_constants_match_their_definition() {
        for (level, n) in [(0, 1u32), (8, 3), (MAX_LEVEL, 1), (MAX_LEVEL, MAX_SUBSTEPS)] {
            for (speed, rate) in [(1u32, 1u32), (30_000, 1 << 22), (u32::MAX, u32::MAX)] {
                let k = LevelConsts::new(level, n).with_settle(Settle {
                    speed_um_s: speed,
                    rate: Rate(rate),
                });
                let d = 15 * u128::from(n) * 1_000_000;
                let ct = u128::from(k.settle_ct);
                assert!(ct * d >= u128::from(speed) << 30 && (ct - 1) * d < u128::from(speed) << 30);
                let l = u128::from(k.settle_lambda);
                let num = u128::from(rate) << (level + 8);
                let den = 60 * u128::from(n);
                assert!(l * den <= num && (l + 1) * den > num);
                assert!(ct < 1 << 39 && l < 1 << 52);
            }
            let k = LevelConsts::new(level, n);
            for s in [
                Settle {
                    speed_um_s: 5,
                    rate: Rate(0),
                },
                Settle {
                    speed_um_s: 0,
                    rate: Rate(5),
                },
            ] {
                let w = k.with_settle(s);
                assert_eq!((w.settle_ct, w.settle_lambda), (0, 0));
            }
        }
    }

    #[test]
    fn slot_courant_is_at_most_a_half() {
        for (level, n, h) in [(0, 1, 1i32 << 13), (0, 4, 1 << 14), (2, 2, 1 << 16), (17, 64, 1 << 27)] {
            let k = LevelConsts::new(level, n);
            let kk = k.slot_k(h);
            assert!(kk >= 1);
            // G K h <= 1/4: g62 K h <= 2^60, and K + 1 would exceed it.
            let lhs = (k.g62 as u128) * (kk as u128) * (h as u128);
            assert!(lhs <= 1u128 << 60, "level {level}");
            if kk > 1 {
                let next = (k.g62 as u128) * (kk as u128 + 1) * (h as u128);
                assert!(next > 1u128 << 60, "level {level}");
            }
        }
        // The thinnest segment at the most substeps saturates at i32::MAX.
        assert_eq!(LevelConsts::new(0, MAX_SUBSTEPS).slot_k(1), i32::MAX);
    }
}
