//! The kernel's phases C to E for a segment's components (SUBSTANCES.md
//! section 5). A link that moves `x0 = h_up c_t` (Q30) out of a segment
//! holding the liquid volume `V` moves the fraction `phi = x0 / V` of each
//! component: `X_s = a_s phi + r_s`, `F_s = trunc(X_s)`, `r_s' = X_s - F_s`,
//! each with its own remainder. Volume is the sum of the liquid
//! components, so the volume flux is the sum of their fluxes; each
//! component is limited against its own amount and applied on its own.
//! Energy moves as two parts: `eps_up F` with the volume, exactly, and a
//! component `rho` at the same fraction.
//!
//! A liquid that is the whole volume of its upwind segment moves `x0`
//! itself, so a one-liquid tile steps exactly as the kernel.

use crate::fixed::Recip;
use crate::kernel::{Share, carry, transport};

/// `phi = |x0| / V` in Q30, from below, at most 2^30. Exactly `|c_t|`
/// when `x0 = V c_t` (the opening's floor is the segment's floor, its
/// surface is below the crown and nothing is in transit); otherwise from
/// the segment's reciprocal `rec`, formed on first use and shared by its
/// links (`rec.0 == 0`: not yet formed). `x0` is normalised to 32 bits,
/// so `phi` is within `2^-29` of the quotient, relative.
#[inline]
pub fn phi(x0: i64, v: i32, c: i64, rec: &mut (u64, i32)) -> u64 {
    let ct = transport(c);
    if x0 == i64::from(v) * ct {
        return ct.unsigned_abs();
    }
    if rec.0 == 0 {
        let r = Recip::of(v as u64);
        *rec = (r.m, r.e);
    }
    let ax = x0.unsigned_abs();
    let es = (64 - ax.leading_zeros()).saturating_sub(32);
    let p = (ax >> es) * rec.0; // < 2^32 x 2^31
    // phi = ax / V (ax is Q30) = p 2^(es - 62 - e) = p >> (62 + e - es).
    let s = 62 + rec.1 - es as i32;
    let q = if s >= 0 {
        p >> s
    } else if (p.leading_zeros() as i32) < 1 - s {
        1 << 30
    } else {
        p << -s
    };
    q.min(1 << 30)
}

/// A component's raw flux and remainder on a link (phase C). `a_up` is the
/// component's amount in the upwind segment and `v_up` that segment's
/// liquid volume; `liquid` whether the component counts in the volume;
/// `empty` whether neither endpoint holds the component, which clears its
/// remainder (less than a unit of progress, never mass).
#[inline]
pub fn flux(sh: Share, phi: u64, a_up: i32, v_up: i32, liquid: bool, empty: bool, r: i32) -> (i32, i32) {
    if empty {
        return (0, 0);
    }
    match sh {
        Share::Still => (0, r),
        Share::Dry => (0, 0),
        Share::Move { x0, .. } => {
            let x = if liquid && a_up == v_up {
                x0
            } else {
                let m = i64::from(a_up) * phi as i64; // < 2^31 x 2^30
                if x0 < 0 { -m } else { m }
            };
            carry(x, r)
        }
    }
}

/// A link's friction factor from its segments' (SUBSTANCES.md 5.4): the
/// mean of the two, or the wet side's when one holds no liquid.
#[inline]
pub fn link_friction((ra, va): (u64, i32), (rb, vb): (u64, i32)) -> u64 {
    if va == 0 {
        rb
    } else if vb == 0 {
        ra
    } else {
        (ra >> 1) + (rb >> 1) + (ra & rb & 1)
    }
}

/// Phase E for a segment's energy: `E' = eps V + rho + enet + gnet` ELU,
/// with `enet` the net of `eps F` over its links (each at its source's
/// `eps`) and `gnet` the net of its `rho` component. When every inflow
/// came at the segment's own `eps` and the new `rho` stays in
/// `[0, V')`, `eps` is unchanged; otherwise one division splits `E'`.
/// Returns `(eps', rho')`.
///
/// Widths (SUBSTANCES.md section 3): `eps V + rho <= 2^62`, so `eps V` is
/// a 64-bit product; `enet` is a sum of up to one `2^62` term a link and
/// is summed in 128 bits; `E'` is then checked against `[0, 2^62]`, so the
/// split is a 64-bit division (the crate's reciprocal has a 31-bit
/// mantissa and is not exact for a 62-bit quotient).
#[inline]
pub fn energy(eps: u64, v: i32, rho: u64, v_new: i32, enet: i128, gnet: i64, mixed_in: bool) -> (u64, u64) {
    if !mixed_in && v_new > 0 {
        let num = rho as i64 + gnet;
        if num >= 0 && num < i64::from(v_new) {
            return (eps, num as u64);
        }
    }
    let e = i128::from(eps * v as u64) + i128::from(rho) + enet + i128::from(gnet);
    assert!(
        (0..=crate::energy::MAX_ELU as i128).contains(&e),
        "a segment's energy left [0, 2^62] ELU"
    );
    let e = e as u64;
    if v_new > 0 {
        (e / v_new as u64, e % v_new as u64)
    } else {
        (0, e)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `phi` is `floor(|x0| / V)` (Q30) from below, within `2^-29` of it
    /// relative and never above it, and exactly `|c_t|` when `x0 = V c_t`.
    #[test]
    fn phi_is_the_quotient_from_below() {
        let mut s = 0x1234_5678_9abc_def0u64;
        let mut next = || {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            s
        };
        for _ in 0..200_000 {
            let v = ((next() >> (33 + next() % 31)) as i32).max(1);
            let ct = (next() >> 34) as i64; // up to 2^30
            let c = ct << 32;
            // A share a little off V c_t, as transit makes it.
            let x0 = (i64::from(v) * ct + (next() % 1000) as i64).min(i64::from(v) << 30);
            let exact = (x0 as u128 / v as u128) as u64;
            let mut rec = (0, 0);
            let q = phi(x0, v, c, &mut rec);
            if x0 == i64::from(v) * ct {
                assert_eq!(q, ct as u64);
            } else {
                assert!(
                    q <= exact && exact - q <= (exact >> 29) + 1,
                    "x0 {x0} v {v}: {q} against {exact}"
                );
            }
            let neg = phi(-x0, v, -c, &mut rec);
            assert_eq!(neg, q);
        }
    }
}
