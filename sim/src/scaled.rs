//! Positive numbers as an integer mantissa times a power of two, for the
//! coefficients of the graph's laws (GRAPH.md section 4, "Arithmetic").
//!
//! The state (amounts, discharges, remainders) is fixed point and exact.
//! The laws' coefficients (friction, the critical-flow cap, step-rate
//! selection, the stop threshold) multiply, divide and take roots of
//! quantities spanning forty orders of magnitude, which no single fixed
//! point holds. `Scaled` keeps a 64-bit mantissa in `[2^63, 2^64)` and an
//! exponent. Every operation truncates toward zero, so a result is a pure
//! function of its inputs: the same bits on every machine. Relative error is
//! under `2^-62` an operation (`2^-41` for a cube root). Signs are handled
//! by the caller on magnitudes, so every law is symmetric under reversing a
//! link.

use std::cmp::Ordering;
use std::ops::{Add, Div, Mul};

const TOP: u64 = 1 << 63;

/// `m * 2^e`; zero is `m == 0`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Scaled {
    m: u64,
    e: i32,
}

#[inline]
fn bits(x: u128) -> i32 {
    128 - x.leading_zeros() as i32
}

impl Scaled {
    pub const ZERO: Scaled = Scaled { m: 0, e: 0 };
    pub const ONE: Scaled = Scaled { m: TOP, e: -63 };

    /// `x`, truncated to 64 significant bits.
    pub fn from_u128(x: u128) -> Self {
        if x == 0 {
            return Self::ZERO;
        }
        let b = bits(x);
        if b >= 64 {
            Self {
                m: (x >> (b - 64)) as u64,
                e: b - 64,
            }
        } else {
            Self {
                m: (x << (64 - b)) as u64,
                e: b - 64,
            }
        }
    }

    pub fn from_i(x: i128) -> Self {
        Self::from_u128(x.unsigned_abs())
    }

    /// `2^k`.
    pub fn pow2(k: i32) -> Self {
        Self { m: TOP, e: k - 63 }
    }

    /// `n / d`.
    pub fn ratio(n: u128, d: u128) -> Self {
        Self::from_u128(n).div(Self::from_u128(d))
    }

    pub fn is_zero(self) -> bool {
        self.m == 0
    }

    fn product(self, o: Self) -> Self {
        if self.m == 0 || o.m == 0 {
            return Self::ZERO;
        }
        let p = u128::from(self.m) * u128::from(o.m);
        let b = bits(p);
        Self {
            m: (p >> (b - 64)) as u64,
            e: self.e + o.e + b - 64,
        }
    }

    fn quotient(self, o: Self) -> Self {
        assert!(o.m != 0, "Scaled division by zero");
        if self.m == 0 {
            return Self::ZERO;
        }
        let q = (u128::from(self.m) << 64) / u128::from(o.m);
        let s = Self::from_u128(q);
        Self {
            m: s.m,
            e: s.e + self.e - o.e - 64,
        }
    }

    fn sum(self, o: Self) -> Self {
        if self.m == 0 {
            return o;
        }
        if o.m == 0 {
            return self;
        }
        let (hi, lo) = if self.e >= o.e { (self, o) } else { (o, self) };
        let d = (hi.e - lo.e) as u32;
        let lo_m = if d >= 64 { 0 } else { lo.m >> d };
        let s = Self::from_u128(u128::from(hi.m) + u128::from(lo_m));
        Self { m: s.m, e: s.e + hi.e }
    }

    /// Square root, truncated.
    pub fn sqrt(self) -> Self {
        if self.m == 0 {
            return Self::ZERO;
        }
        // m 2^e = (m 2^s) 2^(e - s) with e - s even.
        let s: i32 = if (self.e - 64).rem_euclid(2) == 0 { 64 } else { 63 };
        let x = u128::from(self.m) << s;
        let r = isqrt(x);
        let out = Self::from_u128(r);
        Self {
            m: out.m,
            e: out.e + (self.e - s) / 2,
        }
    }

    /// Cube root, truncated (relative error under `2^-41`).
    pub fn cbrt(self) -> Self {
        if self.m == 0 {
            return Self::ZERO;
        }
        let s: i32 = [62, 63, 64]
            .into_iter()
            .find(|s| (self.e - s).rem_euclid(3) == 0)
            .unwrap();
        let x = u128::from(self.m) << s;
        let r = icbrt(x);
        let out = Self::from_u128(r);
        Self {
            m: out.m,
            e: out.e + (self.e - s) / 3,
        }
    }

    /// `floor(log2(self))`; `self` must be non-zero.
    pub fn floor_log2(self) -> i32 {
        assert!(self.m != 0);
        self.e + 63
    }

    /// The integer part, saturating at `u128::MAX`.
    pub fn trunc(self) -> u128 {
        if self.m == 0 {
            return 0;
        }
        if self.e >= 0 {
            if self.e > 64 {
                u128::MAX
            } else {
                u128::from(self.m) << self.e
            }
        } else if self.e <= -64 {
            0
        } else {
            u128::from(self.m >> (-self.e))
        }
    }

    /// `trunc(self * x)`.
    pub fn mul_trunc(self, x: u128) -> u128 {
        Self::from_u128(x).mul(self).trunc()
    }
}

impl Mul for Scaled {
    type Output = Self;
    fn mul(self, o: Self) -> Self {
        self.product(o)
    }
}

impl Div for Scaled {
    type Output = Self;
    fn div(self, o: Self) -> Self {
        self.quotient(o)
    }
}

impl Add for Scaled {
    type Output = Self;
    fn add(self, o: Self) -> Self {
        self.sum(o)
    }
}

impl PartialOrd for Scaled {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}

impl Ord for Scaled {
    fn cmp(&self, o: &Self) -> Ordering {
        match (self.m == 0, o.m == 0) {
            (true, true) => Ordering::Equal,
            (true, false) => Ordering::Less,
            (false, true) => Ordering::Greater,
            _ => self.e.cmp(&o.e).then(self.m.cmp(&o.m)),
        }
    }
}

/// `floor(sqrt(x))`.
pub fn isqrt(x: u128) -> u128 {
    if x < 2 {
        return x;
    }
    let mut r = 1u128 << ((bits(x) + 1) / 2);
    loop {
        let y = (r + x / r) / 2;
        if y >= r {
            return r;
        }
        r = y;
    }
}

/// `floor(cbrt(x))`.
pub fn icbrt(x: u128) -> u128 {
    let (mut lo, mut hi) = (0u128, 1u128 << 43);
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        let cube = mid.checked_mul(mid).and_then(|s| s.checked_mul(mid));
        if cube.is_some_and(|c| c <= x) {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    lo
}

/// `floor(a * b / d)` exactly, through a 256-bit product. `d > 0` and the
/// quotient must fit `u128`.
pub fn mul_div_floor(a: u128, b: u128, d: u128) -> u128 {
    assert!(d > 0);
    if let Some(p) = a.checked_mul(b) {
        return p / d;
    }
    // 256-bit product as four 64-bit limbs, then long division by bits.
    let (a0, a1) = (a as u64 as u128, a >> 64);
    let (b0, b1) = (b as u64 as u128, b >> 64);
    let p00 = a0 * b0;
    let p01 = a0 * b1;
    let p10 = a1 * b0;
    let p11 = a1 * b1;
    let mid = (p00 >> 64) + (p01 as u64 as u128) + (p10 as u64 as u128);
    let lo = (p00 as u64 as u128) | (mid << 64);
    let hi = p11 + (p01 >> 64) + (p10 >> 64) + (mid >> 64);
    let mut rem: u128 = 0;
    let mut q: u128 = 0;
    for i in (0..256).rev() {
        let bit = if i >= 128 { (hi >> (i - 128)) & 1 } else { (lo >> i) & 1 };
        let carry = rem >> 127;
        rem = (rem << 1) | bit;
        if carry == 1 || rem >= d {
            rem = rem.wrapping_sub(d);
            if i < 128 {
                q |= 1 << i;
            } else {
                panic!("mul_div_floor: quotient overflows u128");
            }
        }
    }
    q
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roots_and_products() {
        assert_eq!(isqrt(0), 0);
        assert_eq!(isqrt(99), 9);
        assert_eq!(isqrt(u128::MAX), (1u128 << 64) - 1);
        assert_eq!(icbrt(26), 2);
        assert_eq!(icbrt(27), 3);
        assert_eq!(Scaled::from_u128(81).sqrt().trunc(), 9);
        assert_eq!(Scaled::from_u128(1 << 60).cbrt().trunc(), 1 << 20);
        assert_eq!(Scaled::from_u128(3).mul(Scaled::from_u128(5)).trunc(), 15);
        assert_eq!(Scaled::ratio(15, 4).trunc(), 3);
        assert_eq!(
            Scaled::ratio(1, 3).add(Scaled::ratio(2, 3)).mul_trunc(1 << 40) >> 30,
            1023
        );
        assert!(Scaled::ratio(1, 3) < Scaled::ratio(1, 2));
        assert_eq!(Scaled::pow2(-3).floor_log2(), -3);
    }

    #[test]
    fn wide_division() {
        assert_eq!(mul_div_floor(7, 9, 4), 15);
        // Products past 128 bits.
        assert_eq!(mul_div_floor(1 << 126, 6, 4), 3 << 125);
        assert_eq!(mul_div_floor(u128::MAX, u128::MAX, u128::MAX), u128::MAX);
        assert_eq!(mul_div_floor((1 << 100) + 1, 1 << 100, 1 << 101), 1 << 99);
        assert_eq!(mul_div_floor((1 << 100) + 3, 1 << 100, 1 << 99), (1 << 101) + 6);
    }
}
