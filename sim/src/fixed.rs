//! Integer helpers shared by the kernels. Every rounding here is symmetric
//! under negation, so a mirrored grid steps to the mirrored state.

/// `x / 2^s` rounded to nearest, halves away from zero. `s >= 1`.
#[inline]
pub fn shr_round(x: i128, s: u32) -> i128 {
    let half = 1i128 << (s - 1);
    if x >= 0 {
        (x + half) >> s
    } else {
        -((half - x) >> s)
    }
}

/// `x / 2^s` truncated toward zero.
#[inline]
pub fn shr_trunc(x: i128, s: u32) -> i128 {
    if x >= 0 { x >> s } else { -((-x) >> s) }
}

/// Number of significant bits of `x` (0 for 0).
#[inline]
pub fn bits_u128(x: u128) -> u32 {
    128 - x.leading_zeros()
}

/// Number of significant bits of `x` (0 for 0).
#[inline]
pub fn bits_u64(x: u64) -> u32 {
    64 - x.leading_zeros()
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
