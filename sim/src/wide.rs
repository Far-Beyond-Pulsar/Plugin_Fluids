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

/// Compares `a * b` with `c * d` exactly.
#[inline]
pub fn cmp_products(a: u128, b: u128, c: u128, d: u128) -> Ordering {
    U256::mul(a, b).cmp(&U256::mul(c, d))
}

/// Division by an invariant 64-bit divisor with no division instruction
/// (Moller and Granlund, "Improved division by invariant integers", IEEE
/// TC 2011, algorithms 2 and 4). Building it costs a table lookup and three
/// Newton steps; each [`Recip::div_rem`] is two multiplications and at most
/// two corrections. The results are exact: the reciprocal only replaces the
/// division, it does not round.
#[derive(Clone, Copy, Debug)]
pub struct Recip {
    /// The divisor shifted so its top bit is set.
    dn: u64,
    shift: u32,
    /// `floor((2^128 - 1) / dn) - 2^64`.
    v: u64,
}

/// `floor((2^19 - 3 x 2^8) / d9)` for `d9` in `[256, 512)`.
const RECIP_TABLE: [u16; 256] = {
    let mut t = [0u16; 256];
    let mut i = 0;
    while i < 256 {
        t[i] = (523_520 / (i as u32 + 256)) as u16;
        i += 1;
    }
    t
};

impl Recip {
    /// `d > 0`.
    pub fn new(d: u64) -> Self {
        assert!(d > 0, "division by zero");
        let shift = d.leading_zeros();
        let dn = d << shift;
        Self {
            dn,
            shift,
            v: reciprocal_word(dn),
        }
    }

    /// The divisor.
    pub fn divisor(&self) -> u64 {
        self.dn >> self.shift
    }

    /// `(n / d, n % d)` for `n < d x 2^64` (the quotient fits 64 bits).
    #[inline]
    pub fn div_rem(&self, n: u128) -> (u64, u64) {
        debug_assert!(n >> 64 < u128::from(self.dn >> self.shift), "quotient past 64 bits");
        let n = n << self.shift;
        let (u1, u0) = ((n >> 64) as u64, n as u64);
        let q = (u128::from(self.v) * u128::from(u1)).wrapping_add(n);
        let mut q1 = ((q >> 64) as u64).wrapping_add(1);
        let q0 = q as u64;
        let mut r = u0.wrapping_sub(q1.wrapping_mul(self.dn));
        if r > q0 {
            q1 = q1.wrapping_sub(1);
            r = r.wrapping_add(self.dn);
        }
        if r >= self.dn {
            q1 += 1;
            r -= self.dn;
        }
        (q1, r >> self.shift)
    }
}

/// Algorithm 2 of Moller and Granlund: `floor((2^128 - 1) / d) - 2^64` for
/// a normalised `d`, from an 11-bit table value and Newton steps.
fn reciprocal_word(d: u64) -> u64 {
    let d0 = d & 1;
    let d9 = d >> 55;
    let d40 = (d >> 24) + 1;
    let d63 = (d >> 1) + d0;
    let v0 = u64::from(RECIP_TABLE[(d9 - 256) as usize]);
    let v1 = (v0 << 11) - ((v0 * v0 * d40) >> 40) - 1;
    let v2 = (v1 << 13) + ((v1 * ((1u64 << 60) - v1 * d40)) >> 47);
    let e = ((v2 >> 1) & 0u64.wrapping_sub(d0)).wrapping_sub(v2.wrapping_mul(d63));
    let v3 = (v2 << 31).wrapping_add(((u128::from(v2) * u128::from(e)) >> 65) as u64);
    let hi = ((u128::from(v3) + 1) * u128::from(d)) >> 64;
    v3.wrapping_sub(hi as u64).wrapping_sub(d)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The reciprocal against its definition and every quotient against
    /// `u128` division, for edge and random divisors.
    #[test]
    fn reciprocal_division_is_exact() {
        let mut x = 0x9E37_79B9_7F4A_7C15u64;
        let mut next = || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        };
        let mut ds = vec![
            1u64,
            2,
            3,
            7,
            255,
            256,
            1 << 32,
            (1 << 32) - 1,
            u64::MAX,
            u64::MAX - 1,
            1 << 63,
        ];
        for _ in 0..2000 {
            let s = next() % 64;
            ds.push((next() >> s).max(1));
        }
        for &d in &ds {
            let r = Recip::new(d);
            let dn = d << d.leading_zeros();
            assert_eq!(
                u128::from(r.v),
                u128::MAX / u128::from(dn) - (1u128 << 64),
                "reciprocal of {d}"
            );
            for k in 0..50 {
                let hi = if k == 0 { d - 1 } else { next() % d };
                let n = (u128::from(hi) << 64) | u128::from(next());
                let n = if k == 1 { u128::from(next() % d) } else { n };
                let (q, rem) = r.div_rem(n);
                assert_eq!(u128::from(q), n / u128::from(d));
                assert_eq!(u128::from(rem), n % u128::from(d));
            }
        }
    }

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
        assert_eq!(cmp_products(u128::MAX, 2, u128::MAX, 3), Ordering::Less);
        assert_eq!(cmp_products(1 << 127, 4, 1 << 126, 8), Ordering::Equal);
    }
}
