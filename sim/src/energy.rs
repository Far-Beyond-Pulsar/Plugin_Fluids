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
