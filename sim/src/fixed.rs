//! Integer helpers shared by the kernels. Every rounding here is symmetric
//! under negation, so a mirrored grid steps to the mirrored state, and
//! none branches on the sign (a moving flow's signs are not predictable).

/// `x / 2^s` rounded to nearest, halves away from zero. `1 <= s < 128`.
///
/// For `x < 0` this is `-floor((-x + h) / 2^s) = floor((x + h - 1) / 2^s)`
/// with `h = 2^(s-1)`: one bias and an arithmetic shift.
#[inline(always)]
pub fn shr_round(x: i128, s: u32) -> i128 {
    (x + (1i128 << (s - 1)) + (x >> 127)) >> s
}

/// `x / 2^s` truncated toward zero. `s < 128`.
#[inline(always)]
pub fn shr_trunc(x: i128, s: u32) -> i128 {
    (x + ((x >> 127) & ((1i128 << s) - 1))) >> s
}

/// [`shr_round`] on 64 bits. `1 <= s < 64`.
#[inline(always)]
pub fn shr_round64(x: i64, s: u32) -> i64 {
    (x + (1i64 << (s - 1)) + (x >> 63)) >> s
}

/// Number of significant bits of `x` (0 for 0).
#[inline]
pub fn bits_u128(x: u128) -> u32 {
    128 - x.leading_zeros()
}

/// `x` as `m 2^e` with `m` under 2^32 (the leading 32 bits, truncated).
#[inline]
pub fn norm32(x: u128) -> (u64, i32) {
    let b = bits_u128(x);
    if b <= 32 {
        (x as u64, 0)
    } else {
        ((x >> (b - 32)) as u64, (b - 32) as i32)
    }
}

/// Seeds for [`recip_below`]: entry `i` is `floor(2^40 / (257 + i))`, at
/// most `2^63 / dn` for every `dn` in `[(256 + i) 2^23, (257 + i) 2^23)`,
/// and within 2^-8 of it.
const RECIP_SEED: [u32; 256] = {
    let mut t = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        t[i] = ((1u64 << 40) / (257 + i as u64)) as u32;
        i += 1;
    }
    t
};

/// A reciprocal from below without a division (KERNEL.md section 9,
/// "Reciprocals"): for `dn` in `[2^31, 2^32)`, `y` with
/// `2^62 / dn - 3 < y <= 2^62 / dn`.
///
/// Newton's step `y' = y (2 - dn y)` stays below `1 / dn` from below and
/// squares the relative error: from the seed's 2^-8 to 2^-16 to 2^-32, plus
/// one count of truncation a step. So `2^63 / dn - y < 2^32 (2^-32 + 2^-31)`,
/// under 4, and halving gives the bound.
#[inline(always)]
pub fn recip_below(dn: u64) -> u64 {
    debug_assert!((1u64 << 31..1u64 << 32).contains(&dn));
    let mut y = u64::from(RECIP_SEED[((dn >> 23) & 0xFF) as usize]);
    for _ in 0..2 {
        // e = 2^63 - dn y >= 0 because y <= 2^63 / dn; dn y < 2^64.
        let e = (1u64 << 63) - dn * y;
        y += ((u128::from(y) * u128::from(e)) >> 63) as u64;
    }
    y >> 1
}

/// `floor(n * 2^e / d)` as a mantissa `m` in `[2^61, 2^62)` and a shift
/// `s` with `n 2^e / d ~= m / 2^s` (`m` exact to the floor). `n, d > 0`,
/// `n < 2^64`, `d < 2^64`. `e` may be negative.
pub fn mantissa(n: u128, e: i32, d: u128) -> (i64, i32) {
    // Find t with floor(n 2^t / d) in [2^61, 2^62); then s = t - e.
    let mut t: i32 = 0;
    // Bring n 2^t / d near 2^61 by bit lengths, then fix up.
    let guess = 61 + bits_u128(d) as i32 - bits_u128(n) as i32;
    t = t.max(guess - 1);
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
    fn rounding_is_symmetric() {
        for x in -5000i128..5000 {
            for s in 1..8 {
                assert_eq!(shr_round(-x, s), -shr_round(x, s));
                assert_eq!(shr_trunc(-x, s), -shr_trunc(x, s));
            }
        }
        assert_eq!(shr_round(3, 1), 2);
        assert_eq!(shr_round(-3, 1), -2);
        assert_eq!(shr_trunc(-3, 1), -1);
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
    fn rounding_matches_its_definition() {
        for x in -5000i128..5000 {
            for s in 1..8u32 {
                let d = 1i128 << s;
                let half_away = if x >= 0 { (x + d / 2) / d } else { -((-x + d / 2) / d) };
                assert_eq!(shr_round(x, s), half_away, "{x} {s}");
                assert_eq!(shr_round64(x as i64, s), half_away as i64);
                assert_eq!(shr_trunc(x, s), x / d);
            }
        }
        let big = (1i128 << 100) + 12_345;
        assert_eq!(shr_trunc(-big, 60), -(big >> 60));
        assert_eq!(shr_round(-big, 100), -1);
    }

    #[test]
    fn mantissa_is_normalised_and_exact() {
        let (m, s) = mantissa(3, 0, 1);
        assert!((1i64 << 61..1i64 << 62).contains(&m));
        assert_eq!(m, 3i64 << (s as u32));
        let (m, s) = mantissa(980_665, -18, 360_000_000);
        // m / 2^s should equal 980665 2^-18 / 3.6e8 to 2^-61 relative.
        let back = (m as u128) * 360_000_000;
        let want = 980_665u128 << (s as u32 - 18);
        assert!(back <= want && want - back < 360_000_000);
    }
}
