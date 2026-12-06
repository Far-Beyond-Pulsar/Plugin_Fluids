//! Integer helpers shared by the kernels. Every rounding here is symmetric
//! under negation, so a mirrored grid steps to the mirrored state, and none
//! branches on the sign (a moving flow's signs are not predictable). Every
//! product on the kernel's path is at most 64 bits wide (KERNEL.md section
//! 9); the 128-bit arithmetic here is for constants built once a level.

/// `x / 2^s` rounded to nearest, halves away from zero. `1 <= s < 64`.
///
/// For `x < 0` this is `-floor((-x + h) / 2^s) = floor((x + h - 1) / 2^s)`
/// with `h = 2^(s-1)`: one bias and an arithmetic shift.
#[inline(always)]
pub fn shr_round(x: i64, s: u32) -> i64 {
    (x + (1i64 << (s - 1)) + (x >> 63)) >> s
}

/// `x / 2^s` truncated toward zero. `s < 64`.
#[inline(always)]
pub fn shr_trunc(x: i64, s: u32) -> i64 {
    (x + ((x >> 63) & ((1i64 << s) - 1))) >> s
}

/// `a b` as `(high, low)` 64-bit words, from four 32 x 32 -> 64 products
/// (the form a 32-bit GPU mirror computes).
#[inline(always)]
pub fn mul_wide(a: u64, b: u64) -> (u64, u64) {
    const M: u64 = 0xFFFF_FFFF;
    let (a1, a0) = (a >> 32, a & M);
    let (b1, b0) = (b >> 32, b & M);
    let (p00, p01, p10, p11) = (a0 * b0, a0 * b1, a1 * b0, a1 * b1);
    let mid = (p00 >> 32) + (p01 & M) + (p10 & M);
    (p11 + (p01 >> 32) + (p10 >> 32) + (mid >> 32), (p00 & M) | (mid << 32))
}

/// `a b < c d`, exactly, for any 64-bit operands.
#[inline(always)]
pub fn mul_less(a: u64, b: u64, c: u64, d: u64) -> bool {
    mul_wide(a, b) < mul_wide(c, d)
}

/// Number of significant bits of `x` (0 for 0).
#[inline]
pub fn bits_u128(x: u128) -> u32 {
    128 - x.leading_zeros()
}

/// Seeds for [`recip_below`]: entry `i` is `floor(2^39 / (257 + i))`, at
/// most `2^62 / dn` for every `dn` in `[(256 + i) 2^23, (257 + i) 2^23)`,
/// and within 1/257 of it.
const RECIP_SEED: [u32; 256] = {
    let mut t = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        t[i] = ((1u64 << 39) / (257 + i as u64)) as u32;
        i += 1;
    }
    t
};

/// A reciprocal from below without a division and without a product past
/// 64 bits (KERNEL.md section 9, "Reciprocals"): for `dn` in
/// `[2^31, 2^32)`, `y` with `2^62 / dn - 3 < y <= 2^62 / dn`.
///
/// Newton's step `y' = y + y e / 2^62`, `e = 2^62 - dn y`, stays at or
/// below `2^62 / dn` and squares the relative error: from the seed's 1/257
/// to 2^-16 to 2^-32. `e` is under 2^55 after the seed and under 2^47 after
/// one step, so `e >> 23` and then `e >> 15` fit 32 bits and every product
/// is `u32 x u32`. Each truncation is from below.
#[inline(always)]
pub fn recip_below(dn: u64) -> u64 {
    debug_assert!((1u64 << 31..1u64 << 32).contains(&dn));
    let mut y = u64::from(RECIP_SEED[((dn >> 23) & 0xFF) as usize]);
    let e = (1u64 << 62) - dn * y;
    y += (y * (e >> 23)) >> 39;
    let e = (1u64 << 62) - dn * y;
    y += (y * (e >> 15)) >> 47;
    y
}

/// A reciprocal of `x` in `[1, 2^63)`: `1 / x ~= m / 2^(62 + e)`, with `x`
/// normalised to `xn = x >> e` (or `x << -e`) in `[2^31, 2^32)` and
/// `m = recip_below(xn)` in `(2^30, 2^31]`.
#[derive(Clone, Copy, Debug)]
pub struct Recip {
    pub m: u64,
    pub e: i32,
}

impl Recip {
    #[inline(always)]
    pub fn of(x: u64) -> Self {
        debug_assert!(x > 0);
        let e = 32 - x.leading_zeros() as i32;
        Self {
            m: recip_below(Self::shift(x, e)),
            e,
        }
    }

    /// `x` normalised by the same shift as the reciprocal's argument.
    #[inline(always)]
    pub fn norm(&self, x: u64) -> u64 {
        Self::shift(x, self.e)
    }

    #[inline(always)]
    fn shift(x: u64, e: i32) -> u64 {
        if e >= 0 { x >> e } else { x << -e }
    }
}

/// `floor(n * 2^e / d)` as a mantissa `m` in `[2^61, 2^62)` and a shift
/// `s` with `n 2^e / d ~= m / 2^s` (`m` exact to the floor). `n, d > 0`,
/// `n < 2^64`, `d < 2^64`. `e` may be negative. Built once a level.
pub fn mantissa(n: u128, e: i32, d: u128) -> (i64, i32) {
    // Bring n 2^t / d near 2^61 by bit lengths, then fix up.
    let mut t = (61 + bits_u128(d) as i32 - bits_u128(n) as i32 - 1).max(0);
    loop {
        let q = shifted_div(n, t, d);
        if q >= 1u128 << 62 {
            t -= 1;
        } else if q < 1u128 << 61 {
            t += 1;
        } else {
            return (q as i64, t - e);
        }
    }
}

/// `floor(n * 2^t / d)` for `t` possibly negative; `n 2^t` must fit 127 bits.
fn shifted_div(n: u128, t: i32, d: u128) -> u128 {
    if t >= 0 {
        (n << t as u32) / d
    } else {
        n / (d << (-t) as u32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounding_is_symmetric_and_matches_its_definition() {
        for x in -5000i64..5000 {
            for s in 1..8u32 {
                assert_eq!(shr_round(-x, s), -shr_round(x, s));
                assert_eq!(shr_trunc(-x, s), -shr_trunc(x, s));
                let d = 1i64 << s;
                let half_away = if x >= 0 { (x + d / 2) / d } else { -((-x + d / 2) / d) };
                assert_eq!(shr_round(x, s), half_away, "{x} {s}");
                assert_eq!(shr_trunc(x, s), x / d);
            }
        }
        let big = (1i64 << 61) + 12_345;
        assert_eq!(shr_trunc(-big, 32), -(big >> 32));
    }

    /// `recip_below` is at most the quotient and within 3 of it: every `dn`
    /// near the ends of the range and of each seed bucket, and a million
    /// pseudo-random values.
    #[test]
    fn recip_below_is_within_three_from_below() {
        let check = |d: u64| {
            let (y, q) = (recip_below(d), (1u64 << 62) / d);
            assert!(y <= q && q - y <= 3, "d = {d}: {y} vs {q}");
        };
        for i in 0..=256u64 {
            for off in -300i64..300 {
                let d = (((256 + i) << 23) as i64 + off).clamp(1 << 31, (1i64 << 32) - 1);
                check(d as u64);
            }
        }
        let mut s = 0x9E37_79B9_7F4A_7C15u64;
        for _ in 0..1_000_000 {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            check((s >> 32) | (1 << 31));
        }
    }

    #[test]
    fn wide_products_are_exact() {
        let mut s = 0x2545_F491_4F6C_DD1Du64;
        let mut next = || {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            s
        };
        for _ in 0..200_000 {
            let (a, b, c, d) = (next(), next() >> (next() % 64), next(), next() >> (next() % 64));
            let p = u128::from(a) * u128::from(b);
            assert_eq!(mul_wide(a, b), ((p >> 64) as u64, p as u64));
            assert_eq!(mul_less(a, b, c, d), p < u128::from(c) * u128::from(d));
        }
        assert_eq!(mul_wide(u64::MAX, u64::MAX), (u64::MAX - 1, 1));
    }

    #[test]
    fn mantissa_is_normalised_and_exact() {
        let (m, s) = mantissa(3, 0, 1);
        assert!((1i64 << 61..1i64 << 62).contains(&m));
        assert_eq!(m, 3i64 << (s as u32));
        let (m, s) = mantissa(980_665, -18, 360_000_000);
        let back = (m as u128) * 360_000_000;
        let want = 980_665u128 << (s as u32 - 18);
        assert!(back <= want && want - back < 360_000_000);
    }
}
