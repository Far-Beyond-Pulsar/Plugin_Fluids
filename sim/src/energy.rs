//! Energy as a component of a segment (SUBSTANCES.md section 3).
//!
//! A segment's sensible energy is counted in energy level units (ELU) of
//! `2^(16 + 2L)` energy quanta (2^-18 mJ) at level `L`, so one ELU per
//! level unit of liquid is `2^16` quanta per base unit at every level. The
//! step holds it as `E = eps V + rho` ELU: `eps` is the energy per level
//! unit of the segment's liquid volume `V`, and `0 <= rho < V` the rest
//! (`eps = 0`, `rho = E` when `V = 0`). What is under one ELU, and the
//! energy of the amount the kernel keeps as a base-unit remainder, is
//! `erem` quanta, which the step does not touch.

use crate::substance::Substance;

/// Quanta per base unit in one `eps`: `2^16`.
pub const EPS_SHIFT: u32 = 16;

/// Energy quanta in one ELU at `level`: `2^(16 + 2L)`.
pub fn elu_shift(level: u32) -> u32 {
    EPS_SHIFT + 2 * level
}

/// The `eps` of `sub` at `t_mk` millikelvin: its sensible energy a base
/// unit, `unit_heat T / 10^6` quanta, over `2^16`, rounded down.
pub fn eps_at(sub: &Substance, t_mk: u32) -> u64 {
    ((sub.unit_heat() * u128::from(t_mk)) / (1_000_000u128 << EPS_SHIFT)) as u64
}

/// Largest energy a segment's step part `eps V + rho` may hold, in ELU:
/// `eps V` and every energy flux `eps F` are then 64-bit products. With a
/// unit heat under 2^43 and temperatures under 2^23 mK, `eps` is under
/// 2^30.1 (SUBSTANCES.md section 3), so a segment reaches it only past
/// 2^31.9 level units, beyond the kernel's amounts.
pub const MAX_ELU: u128 = 1 << 62;

/// A segment's energy in quanta from its parts.
#[inline]
pub fn join(eps: u64, v: i32, rho: u64, erem: u128, level: u32) -> u128 {
    ((u128::from(eps) * v as u128 + u128::from(rho)) << elu_shift(level)) + erem
}

/// A segment's energy in quanta as `(eps, rho, erem)` for a liquid
/// volume `v`: whole ELU split into `eps v + rho`, `0 <= rho < v` (all in
/// `rho` when `v = 0`), the rest under one ELU in `erem`. Refuses a
/// segment past [`MAX_ELU`].
#[inline]
pub fn split(e: u128, v: i32, level: u32) -> (u64, u64, u128) {
    let sh = elu_shift(level);
    let lu = e >> sh;
    assert!(lu <= MAX_ELU, "a segment's energy passed 2^62 ELU");
    let erem = e & ((1u128 << sh) - 1);
    if v > 0 {
        ((lu / v as u128) as u64, (lu % v as u128) as u64, erem)
    } else {
        (0, lu as u64, erem)
    }
}
