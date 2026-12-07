//! 256-bit intermediates for the substance and heat arithmetic
//! (SUBSTANCES.md section 3). A segment's heat capacity
//! times a temperature, or its energy times a part's heat capacity, can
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

    /// `(self / d, self % d)` with the quotient known to fit 128 bits
    /// (`self.hi < d`). `d > 0`.
    pub fn div_rem(self, d: u128) -> (u128, u128) {
        assert!(d > 0);
        if self.hi == 0 {
            return (self.lo / d, self.lo % d);
        }
        assert!(self.hi < d, "quotient does not fit 128 bits");
        const M: u128 = u64::MAX as u128;
        if d >> 64 == 0 {
            // A one-word divisor: two word steps, each a 128-by-64 division
            // whose quotient fits a word (the running remainder is below d).
            let n1 = (self.hi << 64) | (self.lo >> 64);
            let (q1, r1) = (n1 / d, n1 % d);
            let n0 = (r1 << 64) | (self.lo & M);
            return ((q1 << 64) | (n0 / d), n0 % d);
        }
        // A two-word divisor: Knuth's algorithm D in base 2^64 (TAOCP vol.
        // 2, 4.3.1). Normalise so the divisor's top bit is set, then two
        // quotient words, each estimated from the top words and corrected
        // at most twice.
        let s = d.leading_zeros();
        let dn = d << s;
        let (nh, nl) = if s == 0 {
            (self.hi, self.lo)
        } else {
            ((self.hi << s) | (self.lo >> (128 - s)), self.lo << s)
        };
        let (q1, r) = div_word(nh, (nl >> 64) as u64, dn);
        let (q0, r) = div_word(r, nl as u64, dn);
        ((u128::from(q1) << 64) | u128::from(q0), r >> s)
    }
}

/// One step of algorithm D: `(r 2^64 + next) / dn` and its remainder, for a
/// normalised two-word `dn` (top bit set) and `r < dn`, so the quotient fits
/// a word. The estimate from the top two words over the top divisor word is
/// at most two too large (Knuth, theorem 4.3.1 B).
#[inline]
fn div_word(r: u128, next: u64, dn: u128) -> (u64, u128) {
    let d1 = (dn >> 64) as u64;
    let mut q = if (r >> 64) as u64 >= d1 {
        u64::MAX
    } else {
        (r / u128::from(d1)) as u64
    };
    let num = U256 {
        hi: r >> 64,
        lo: (r << 64) | u128::from(next),
    };
    let mut p = U256::mul(u128::from(q), dn);
    while p > num {
        q -= 1;
        p = p.minus(U256::from_u128(dn));
    }
    (q, num.minus(p).lo)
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
        // Random operands of every width: the identity and r < d fix the
        // quotient and remainder uniquely.
        let mut x = 0x2545_F491_4F6C_DD1Du64;
        let mut next = || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        };
        let wide = |next: &mut dyn FnMut() -> u64| {
            let v = (u128::from(next()) << 64) | u128::from(next());
            v >> (next() % 128)
        };
        for _ in 0..20_000 {
            let (a, b, d) = (wide(&mut next), wide(&mut next), wide(&mut next).max(1));
            let p = U256::mul(a, b);
            if p.hi < d {
                let (q, r) = p.div_rem(d);
                assert!(r < d);
                assert_eq!(U256::mul(q, d).plus(U256::from_u128(r)), p, "{a} {b} {d}");
            }
            // The quotient's edge: the largest product below d 2^128.
            let top = U256 { hi: d - 1, lo: a };
            let (q, r) = top.div_rem(d);
            assert!(r < d);
            assert_eq!(U256::mul(q, d).plus(U256::from_u128(r)), top);
        }
    }
}
