//! 256-bit intermediates for the substance and heat arithmetic
//! (SUBSTANCES.md section 3, "Intermediate widths"). A cell's heat capacity
//! times a temperature, or its energy times a packet's heat capacity, can
//! pass 2^128 at the coarsest level; these helpers keep those products
//! exact. Every fast path is taken only when the operands fit 128 bits, so
//! the result never depends on which path ran.

use core::cmp::Ordering;

/// An unsigned 256-bit integer, `hi * 2^128 + lo`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct U256 {
    pub hi: u128,
    pub lo: u128,
}

impl U256 {
    pub const ZERO: U256 = U256 { hi: 0, lo: 0 };

    pub fn from_u128(x: u128) -> Self {
        Self { hi: 0, lo: x }
    }

    /// The exact product of two `u128`.
    pub fn mul(a: u128, b: u128) -> Self {
        if (a >> 64) == 0 && (b >> 64) == 0 {
            return Self::from_u128(a * b);
        }
        let (a1, a0) = (a >> 64, a & u128::from(u64::MAX));
        let (b1, b0) = (b >> 64, b & u128::from(u64::MAX));
        let p00 = a0 * b0;
        let p01 = a0 * b1;
        let p10 = a1 * b0;
        let p11 = a1 * b1;
        // Middle column: p01 + p10 + (p00 >> 64), carried into hi.
        let (mid, c1) = p01.overflowing_add(p10);
        let (mid, c2) = mid.overflowing_add(p00 >> 64);
        let lo = (mid << 64) | (p00 & u128::from(u64::MAX));
        let hi = p11 + (mid >> 64) + ((u128::from(c1) + u128::from(c2)) << 64);
        Self { hi, lo }
    }

    pub fn plus(self, o: Self) -> Self {
        let (lo, c) = self.lo.overflowing_add(o.lo);
        Self {
            hi: self.hi + o.hi + u128::from(c),
            lo,
        }
    }

    /// `self - o`; `self >= o`.
    pub fn minus(self, o: Self) -> Self {
        let (lo, b) = self.lo.overflowing_sub(o.lo);
        Self {
            hi: self.hi - o.hi - u128::from(b),
            lo,
        }
    }

    pub fn is_zero(self) -> bool {
        self.hi == 0 && self.lo == 0
    }

    /// `(self / d, self % d)` with the quotient known to fit 128 bits
    /// (`self.hi < d`). `d > 0`.
    pub fn div_rem(self, d: u128) -> (u128, u128) {
        assert!(d > 0);
        if self.hi == 0 {
            return (self.lo / d, self.lo % d);
        }
        assert!(self.hi < d, "quotient does not fit 128 bits");
        // Restoring division, one bit at a time: rare (operands past 2^128).
        let mut rem = self.hi;
        let mut q = 0u128;
        for i in (0..128).rev() {
            let top = rem >> 127;
            rem = (rem << 1) | ((self.lo >> i) & 1);
            q <<= 1;
            if top == 1 || rem >= d {
                rem = rem.wrapping_sub(d);
                q |= 1;
            }
        }
        (q, rem)
    }
}

impl PartialOrd for U256 {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}

impl Ord for U256 {
    fn cmp(&self, o: &Self) -> Ordering {
        self.hi.cmp(&o.hi).then(self.lo.cmp(&o.lo))
    }
}

/// `(a * b / d, a * b % d)`, the quotient known to fit 128 bits.
#[inline]
pub fn mul_div(a: u128, b: u128, d: u128) -> (u128, u128) {
    if let Some(p) = a.checked_mul(b) {
        return (p / d, p % d);
    }
    U256::mul(a, b).div_rem(d)
}

/// Compares `a * b` with `c * d` exactly.
#[inline]
pub fn cmp_products(a: u128, b: u128, c: u128, d: u128) -> Ordering {
    U256::mul(a, b).cmp(&U256::mul(c, d))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The products and quotients against `u128` where they fit, and the
    /// identity `q d + r = a b` where they do not.
    #[test]
    fn products_and_quotients_are_exact() {
        let xs = [
            0u128,
            1,
            3,
            u64::MAX as u128,
            (u64::MAX as u128) + 7,
            1 << 100,
            u128::MAX >> 1,
            u128::MAX,
        ];
        for &a in &xs {
            for &b in &xs {
                let p = U256::mul(a, b);
                if let Some(q) = a.checked_mul(b) {
                    assert_eq!(p, U256::from_u128(q));
                }
                for d in [1u128, 7, 1 << 64, u128::MAX] {
                    if p.hi < d {
                        let (q, r) = p.div_rem(d);
                        assert!(r < d);
                        assert_eq!(U256::mul(q, d).plus(U256::from_u128(r)), p);
                    }
                }
            }
        }
        assert_eq!(cmp_products(u128::MAX, 2, u128::MAX, 3), Ordering::Less);
        assert_eq!(cmp_products(1 << 127, 4, 1 << 126, 8), Ordering::Equal);
    }
}
