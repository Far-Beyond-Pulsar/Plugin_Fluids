//! Substance gate 3: transport of components through the real tile step
//! (SUBSTANCES.md section 5).
//!
//! 1. Identical segments stay bit-identical: five equal rows of a mixed
//!    dam break (dye, a warm patch, a carried gas) in tiles of 7, so each
//!    row meets tile edges at other places, give the same cells in every
//!    row after every step.
//! 2. A uniform mixture stays uniform: water and dye 1:1 (equal densities,
//!    so equal units, an even number in every segment) in a dam break and
//!    a sloshing basin. Each lane moves `a phi + r` with the same `a`,
//!    `phi` and `r`, is limited against the same amount and applied the
//!    same, so by induction the two lanes are equal in every segment
//!    after every step. A 3:7 mixture's largest departure from 0.3 is
//!    reported, not asserted.
//! 3. A tracer in a uniform translation: a flat frictionless channel with
//!    every link at one transport velocity `c_t` holds `x0 = V c_t` on
//!    every link, so `phi = c_t` exactly and every link moves the same
//!    flux; the depth and velocity stay uniform (checked) away from the
//!    ends, more than `t` cells from each at step `t`. A carried gas
//!    (outside the volume, so the flow is the kernel's) on a background
//!    of 1000 units with a box of 10^6 units then follows the exact
//!    upwind scheme `a' = (1 - phi) a + phi a_(i-1)`: with the remainders
//!    `r` in `[0, 1)`, `a^T - exact^T = sum_n K^(T-1-n) D (r^n -
//!    r^(n+1))`, which summed by parts is at most `B(T) = 2 (1 + sum_(m <
//!    T-1) phi TV(b_m))`, `b_m` the binomial weights of `m` upwind steps.
//!    It is checked in every cell after every step, which also bounds the
//!    tracer to `[min, max]` of its start widened by `B(T)`; the front
//!    (where it crosses half the box) is reported against the exact one.
//! 4. A dilute tracer advances at the flow speed: a few units in one cell
//!    move `a phi < 1` a step, through their remainders. The mass-weighted
//!    position moves `sum_l F_l = phi A T + R(0) - R(T)` cells times `A`,
//!    `R` the remainders' total, which the hand-on of stranded remainders
//!    keeps (none clears in a uniform translation: the downwind cell of a
//!    link whose upwind just emptied holds the units that left). So the
//!    centroid trails `phi T` by at least 0 and under `L / A` cells, `L`
//!    the links that can hold a remainder: those out of the support and
//!    out of the cell behind it.
//! 5. A warm inflow into a cold basin: warm water added at one end of a
//!    closed basin of cold water for a while, then left to flow. The
//!    basin's heat-capacity-weighted temperature `10^6 E / HC` is the
//!    exact mixture `(m0 c T0 + m_in c T_in) / ((m0 + m_in) c)` to the
//!    sources' rounding (each source rounds its energy down by under a
//!    quantum), and every segment's temperature stays in `[T0, T_in]`.

mod common;
use std::f64::consts::PI;

use common::*;
use fluids_sim::substance::{Phase, SubstanceId, Table};
use fluids_sim::{Fluid, GridSpec, LevelConsts, SegmentSpec, TileSet};

/// Frictionless water and a carried gas tracer.
fn tracer_fluid() -> Fluid {
    let mut water = row("water", Phase::Liquid, 1_000_000, 4_186_000, 0);
    water.chezy = 0;
    let tb = Table {
        substances: vec![water, row("exhaust", Phase::Gas, 1977, 844_000, 0)],
        ..Default::default()
    };
    fluid_of(&tb, "water", 293_150)
}

/// Frictionless water and dye, equal but for their names.
fn mixture_fluid() -> Fluid {
    let mut water = row("water", Phase::Liquid, 1_000_000, 4_186_000, 0);
    water.chezy = 0;
    let mut dye = water.clone();
    dye.name = "dye".into();
    let tb = Table {
        substances: vec![water, dye],
        ..Default::default()
    };
    fluid_of(&tb, "water", 293_150)
}

/// Units of `id` in segment `(i, j, 0)`.
fn units(c: &TileSet, id: SubstanceId, i: usize, j: usize) -> i64 {
    (mass_in(&c.cell(i, j, 0), id) / u128::from(c.table.get(id).mass_per_unit)) as i64
}

#[test]
fn identical_rows_stay_bit_identical() {
    let tb = sample_table();
    let f = fluid_of(&tb, "water", 293_150);
    let id = |n: &str| f.table.id(n).unwrap();
    let (nx, ny) = (60usize, 5usize);
    let columns = (0..ny)
        .flat_map(|_| {
            (0..nx).map(|i| {
                vec![SegmentSpec::open(
                    0,
                    if i < 20 { delta(1.0) } else { delta(0.3) }.into(),
                )]
            })
        })
        .collect();
    let mut c = TileSet::with_tile(&GridSpec { nx, ny, columns }, LevelConsts::new(0, 2), &f, 7);
    for j in 0..ny {
        for i in 0..nx {
            let x = c.cell(i, j, 0);
            let m = x.parts[0].mass;
            if (5..15).contains(&i) {
                c.set_cell(i, j, 0, &cell_of(&[(id("water"), m / 2), (id("dye"), m / 2)], x.energy));
            }
            if (25..30).contains(&i) {
                c.set_temperature(i, j, 0, 330_000);
                c.add_mass(i, j, 0, id("exhaust"), 1 << 36, 330_000);
            }
        }
    }
    for _ in 0..400 {
        step(&mut c);
        for i in 0..nx {
            let want = c.cell(i, 0, 0);
            for j in 1..ny {
                assert_eq!(c.cell(i, j, 0), want, "step {}: ({i}, {j}) differs from row 0", c.steps);
            }
        }
    }
    eprintln!(
        "gate 3: {ny} equal rows of a mixed dam break in tiles of 7, 400 steps, every row bit-identical; classes {:?}",
        c.class_counts()
    );
}

/// Every segment of `c` to water and dye in `num : den - num` units,
/// rounding each segment's amount down to whole parts.
fn mix(c: &mut TileSet, nx: usize, num: i64, den: i64) {
    let t = c.table.clone();
    let (w, d) = (t.id("water").unwrap(), t.id("dye").unwrap());
    let mpu = u128::from(t.get(w).mass_per_unit);
    for i in 0..nx {
        let a = c.amount(i, 0, 0) / den * den;
        let parts = [
            (w, (a - a / den * num) as u128 * mpu),
            (d, (a / den * num) as u128 * mpu),
        ];
        c.set_cell(i, 0, 0, &cell_of(&parts, 0));
        c.set_temperature(i, 0, 0, 293_150);
    }
}

#[test]
fn a_uniform_mixture_stays_uniform() {
    let f = mixture_fluid();
    let (w, d) = (f.table.id("water").unwrap(), f.table.id("dye").unwrap());
    let k1 = LevelConsts::new(1, 4);
    let k0 = LevelConsts::new(0, 2);
    let scenes: [(&str, TileSet, usize, usize); 2] = [
        (
            "dam break",
            channel(k1, &f, 200, |_| 0.0, |x| if x < 50.0 { 1.0 } else { 0.1 }),
            200,
            900,
        ),
        (
            "slosh",
            channel(k0, &f, 128, |_| 0.0, |x| 2.0 + 0.25 * (PI * x / 32.0).cos()),
            128,
            3000,
        ),
    ];
    for (name, base, nx, steps) in scenes {
        for (num, den) in [(1i64, 2i64), (3, 10)] {
            let mut c = base.clone();
            mix(&mut c, nx, num, den);
            let mut worst = 0f64;
            for _ in 0..steps {
                step(&mut c);
                for i in 0..nx {
                    let (aw, ad) = (units(&c, w, i, 0), units(&c, d, i, 0));
                    if num * 2 == den {
                        assert_eq!(aw, ad, "{name}: step {} cell {i}", c.steps);
                    } else if aw + ad > 0 {
                        worst = worst.max((ad as f64 / (aw + ad) as f64 - num as f64 / den as f64).abs());
                    }
                }
            }
            if num * 2 == den {
                eprintln!("gate 3: {name}, water and dye 1:1, {steps} steps: equal in every segment after every step");
            } else {
                eprintln!(
                    "gate 3: {name}, water and dye 7:3, {steps} steps: dye fraction at most {worst:.2e} from 0.3 (measured)"
                );
            }
        }
    }
}

/// A flat closed channel of `n` columns `h` delta deep, every link at the
/// transport velocity `ct` (Q30 Courant), in tiles of 16.
fn translation(f: &Fluid, n: usize, h: i32, ct: i64) -> TileSet {
    let columns = (0..n).map(|_| vec![SegmentSpec::open(0, i64::from(h))]).collect();
    let mut c = TileSet::with_tile(&GridSpec { nx: n, ny: 1, columns }, LevelConsts::new(0, 1), f, 16);
    for l in c.links() {
        c.set_velocity(l.id, ct << 32);
    }
    c
}

/// Asserts the flow is the uniform translation more than `t` cells from
/// either end at step `t`; returns that range.
fn uniform(c: &TileSet, n: usize, h: i32, ct: i64) -> std::ops::Range<usize> {
    let t = c.steps as usize;
    let links = c.links();
    let flux = links[t + 2].flux;
    for (i, l) in links.iter().enumerate().take(n - t - 2).skip(t + 2) {
        assert_eq!(c.amount(i, 0, 0), i64::from(h), "step {t}: cell {i}");
        assert_eq!((l.c, l.flux), (ct << 32, flux), "step {t}: link {i}");
    }
    t + 3..n - t - 3
}

/// The exact upwind step.
fn upwind(a: &[f64], phi: f64) -> Vec<f64> {
    (0..a.len())
        .map(|i| (1.0 - phi) * a[i] + if i > 0 { phi * a[i - 1] } else { 0.0 })
        .collect()
}

/// `B(T)` for every `T` up to `steps`.
fn bounds(phi: f64, steps: usize) -> Vec<f64> {
    let mut b = vec![1.0f64];
    let mut sum = 0.0;
    let mut out = vec![2.0, 2.0];
    for _ in 1..steps {
        sum += phi * 2.0 * b.iter().cloned().fold(0.0, f64::max);
        out.push(2.0 * (1.0 + sum));
        let mut nb = vec![0.0; b.len() + 1];
        for (j, &x) in b.iter().enumerate() {
            nb[j] += (1.0 - phi) * x;
            nb[j + 1] += phi * x;
        }
        b = nb;
    }
    out
}

/// The position where `a` first falls below `half` past `from`, linear
/// between cells.
fn front(a: &[f64], from: usize, half: f64) -> f64 {
    (from..a.len() - 1)
        .find(|&i| a[i] >= half && a[i + 1] < half)
        .map_or(f64::NAN, |i| i as f64 + (a[i] - half) / (a[i] - a[i + 1]))
}

#[test]
fn a_tracer_follows_exact_upwind_in_a_uniform_translation() {
    let f = tracer_fluid();
    let gas = f.table.id("exhaust").unwrap();
    let (n, steps) = (1600usize, 600usize);
    let h = delta(0.25);
    let ct: i64 = 322_122_547; // 0.3 a step
    let phi = ct as f64 / (1u64 << 30) as f64;
    let mut c = translation(&f, n, h, ct);
    let mpu = u128::from(c.table.get(gas).mass_per_unit);
    let (bg, top) = (1000u128, 1_000_000u128);
    let mut exact = vec![0.0; n];
    for (i, e) in exact.iter_mut().enumerate() {
        let a = if (700..760).contains(&i) { top } else { bg };
        c.add_mass(i, 0, 0, gas, a * mpu, 293_150);
        *e = a as f64;
    }
    let b = bounds(phi, steps);
    let mut worst = 0f64;
    let mut worst_ratio = 0f64;
    let mut fronts = (0.0, 0.0);
    for (t, &bt) in b.iter().enumerate().skip(1) {
        step(&mut c);
        exact = upwind(&exact, phi);
        let range = uniform(&c, n, h, ct);
        let a: Vec<f64> = (0..n).map(|i| units(&c, gas, i, 0) as f64).collect();
        for i in range.clone() {
            let e = (a[i] - exact[i]).abs();
            assert!(
                e <= bt,
                "step {t} cell {i}: {} against exact {}, bound {}",
                a[i],
                exact[i],
                bt
            );
            assert!(a[i] >= bg as f64 - bt && a[i] <= top as f64 + bt);
            worst = worst.max(e);
            worst_ratio = worst_ratio.max(e / bt);
        }
        if t == steps {
            let half = (bg + top) as f64 / 2.0;
            fronts = (
                front(&a, range.start + 100, half),
                front(&exact, range.start + 100, half),
            );
        }
    }
    eprintln!(
        "gate 3: tracer box of 10^6 units on 1000 in a uniform translation at phi = 0.3, {steps} steps: within {worst:.3} units of exact upwind in every cell (bound B(T) = {:.2} at the end; at most {:.3} of the bound); front at {:.4} against exact {:.4} cells",
        b[steps], worst_ratio, fronts.0, fronts.1
    );
}

#[test]
fn a_dilute_tracer_advances_at_the_flow_speed() {
    let f = tracer_fluid();
    let gas = f.table.id("exhaust").unwrap();
    let (n, steps) = (1600usize, 600usize);
    let h = delta(0.25);
    for (ct, amount) in [
        (322_122_547i64, 7u128),
        (322_122_547, 1),
        (322_122_547, 50),
        (75_161_927, 7),
        (483_183_820, 3),
    ] {
        let phi = ct as f64 / (1u64 << 30) as f64;
        let mut c = translation(&f, n, h, ct);
        let mpu = u128::from(c.table.get(gas).mass_per_unit);
        c.add_mass(700, 0, 0, gas, amount * mpu, 293_150);
        for _ in 0..steps {
            step(&mut c);
        }
        let range = uniform(&c, n, h, ct);
        let a: Vec<i64> = (0..n).map(|i| units(&c, gas, i, 0)).collect();
        let held: Vec<usize> = (0..n).filter(|&i| a[i] > 0).collect();
        let (lo, hi) = (held[0], *held.last().unwrap());
        assert!(range.contains(&lo) && range.contains(&hi));
        let total: i64 = a.iter().sum();
        assert_eq!(total as u128, amount);
        let moved = a
            .iter()
            .enumerate()
            .map(|(i, &x)| (i as f64 - 700.0) * x as f64)
            .sum::<f64>()
            / total as f64;
        let lag = phi * steps as f64 - moved;
        let l = (hi - lo + 2) as f64;
        assert!(
            lag >= -1e-9 && lag < l / total as f64,
            "phi {phi}, {amount} units: lag {lag}, bound {}",
            l / total as f64
        );
        eprintln!(
            "gate 3: dilute {amount} units at phi = {phi:.3}: centroid moved {moved:.3} cells in {steps} steps against {:.3} (lag {lag:.3}, bound {:.3})",
            phi * steps as f64,
            l / total as f64
        );
    }
}

#[test]
fn a_warm_inflow_mixes_to_the_exact_temperature() {
    let f = fluid_of(&sample_table(), "water", 283_150);
    let w = f.table.id("water").unwrap();
    let k = LevelConsts::new(0, 2);
    let (nx, ny) = (24usize, 8usize);
    let columns = (0..nx * ny)
        .map(|_| vec![SegmentSpec::open(0, i64::from(delta(0.5)))])
        .collect();
    let mut c = TileSet::with_tile(&GridSpec { nx, ny, columns }, k, &f, 8);
    let e0 = c.energy();
    let m0: u128 = c
        .segment_ids()
        .iter()
        .map(|&(i, j, s)| mass_in(&c.cell(i, j, s), w))
        .sum();
    let (t0, t_in) = (283_150u128, 323_150u128);
    let dm: u128 = 400 * 1_000_000; // 400 units a step
    let mut sources = 0u128;
    for s in 0..1500 {
        if s < 600 {
            for j in 0..ny {
                c.add_mass(0, j, 0, w, dm, t_in as u32);
                sources += 1;
            }
        }
        step(&mut c);
        for (i, j, k) in c.segment_ids() {
            let t = u128::from(c.temperature_mk(i, j, k).unwrap());
            assert!(t + 1 >= t0 && t <= t_in, "({i}, {j}): {t} mK");
        }
    }
    let m_in = dm * sources;
    let cw = u128::from(f.table.get(w).heat_capacity);
    let hc = (m0 + m_in) * cw;
    let e = c.energy() as u128;
    assert_eq!(c.energy() - e0, c.ledger.energy_boundary);
    // Exact sensible energy of the mixture against what the set holds:
    // the fill rounds each segment's energy a level unit down to whole
    // `eps` (under 2^16 quanta a unit), each source down by under a
    // quantum.
    let want = (m0 * cw * t0 + m_in * cw * t_in) as f64 / 1e6;
    let short = want - e as f64;
    let fill_units: i64 = c.segment_ids().len() as i64 * i64::from(delta(0.5));
    let allowed = (fill_units as f64) * 65536.0 + sources as f64 + 1.0;
    assert!(
        short >= -1.0 && short <= allowed,
        "energy short by {short} quanta, allowed {allowed}"
    );
    let mean = 1e6 * e as f64 / hc as f64;
    let exact = (m0 * t0 + m_in * t_in) as f64 / (m0 + m_in) as f64;
    assert!((mean - exact).abs() <= allowed * 1e6 / hc as f64 + 1e-6);
    eprintln!(
        "gate 3: warm inflow ({} kg at {t_in} mK into {} kg at {t0} mK): mean temperature {mean:.6} mK against the exact mixture {exact:.6} mK (bound {:.6} mK from the rounding); every segment within [T0, T_in]",
        (m_in as f64) / 1000.0 / (1u64 << 18) as f64,
        (m0 as f64) / 1000.0 / (1u64 << 18) as f64,
        allowed * 1e6 / hc as f64
    );
}
