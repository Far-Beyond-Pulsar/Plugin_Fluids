//! Substance gate 3: transport.
//!
//! Derivations (SUBSTANCES.md section 6.1):
//!
//! - **Shares.** The split is a controlled rounding of `x[s][l] = a_s F_l / V`
//!   (plus a stay column `a_s (V - O) / V`): every entry is the floor or the
//!   ceiling of its exact value, rows sum to `a_s` and columns to `F_l`. So
//!   a packet's carrier units are exactly `F_l`, each substance is within
//!   one unit of proportional (`|y V - a F| < V`), and the stay column is
//!   never negative. Energy is split the same way by heat capacity: within
//!   one quantum of `E hc_l / HC`.
//! - **Uniform flow.** Identical cells with identical fluxes compute
//!   identical splits, so a uniform mixture stays bit-identical.
//! - **Any flux pattern.** Write a cell's concentration of a substance as
//!   `p + d` around the uniform `p`. After a step,
//!   `a' = p V' + d (V - O) + sum d_src F + e`, where `e` is the rounding of
//!   the stay entry (under 1) and of each arriving packet's entry (under 1
//!   each). So `|d'| <= max|d| + (1 + n_in) / V'`: the deviation grows at
//!   most `3 / V_min` a step on a ring. This is the rigorous bound; the test
//!   checks it every step and reports the measured deviation beside it.
//! - **Tracer front.** In a channel with the same flux `F < V` through every
//!   cell, upwind transport moves a tracer at most one cell a step: after `t`
//!   steps none is past `k + t`. Against exact linear upwind (`a' = a (1 -
//!   nu) + a_up nu`, `nu = F / V`), the error `eps` obeys
//!   `eps' = eps (1 - nu) + eps_up nu + e` with `|e| < 2` units, so
//!   `|eps| < 2 t` units.
//! - **Order.** Phase 1 writes only its own cell and packets; phase 2 adds
//!   packets into slots kept in id order. So visiting orders and thread
//!   counts give the same bits.

mod subst;
use fluids_sim::transport::{Packet, SplitScratch, receive, split_outflow};
use fluids_sim::wide::U256;
use fluids_sim::{Cell, Compiled, Phase};
use subst::*;

fn mix(t: &Compiled, water: i64, dye: i64, smoke: u128, temp: u32) -> Cell {
    let mut c = Cell::new();
    c.add_mass(t, t.id("water").unwrap(), water as u128 * 1_000_000, temp);
    if dye > 0 {
        c.add_mass(t, t.id("dye").unwrap(), dye as u128 * 1_000_000, temp);
    }
    if smoke > 0 {
        c.add_mass(t, t.id("smoke").unwrap(), smoke, temp + 5000);
    }
    c
}

#[test]
fn every_share_is_within_one_unit_of_proportional() {
    let t = compiled();
    let mut rng = Lcg(77);
    let mut sc = SplitScratch::default();
    let mut out: Vec<Packet> = vec![Packet::default(); 6];
    let mut checked = 0u64;
    for _ in 0..20_000 {
        let mut c = mix(
            &t,
            1 + rng.below(100_000) as i64,
            rng.below(50_000) as i64,
            u128::from(rng.below(10_000_000)),
            280_000 + rng.below(100_000) as u32,
        );
        if rng.below(3) == 0 {
            c.add_mass(&t, t.id("vapour").unwrap(), u128::from(rng.below(1 << 30)), 300_000);
        }
        let before = c.clone();
        let v = c.units_of_phase(&t, Phase::Liquid);
        let nl = 1 + rng.below(6) as usize;
        let mut f = vec![0i64; nl];
        let mut left = rng.below(v as u64 + 1) as i64;
        for fl in f.iter_mut().take(nl - 1) {
            *fl = rng.below(left as u64 + 1) as i64;
            left -= *fl;
        }
        f[nl - 1] = left;
        let o: i64 = f.iter().sum();
        split_outflow(c.view_faces(nl), &t, Phase::Liquid, &f, &mut out, &mut sc);
        let hc = before.heat_capacity(&t);
        for (l, p) in out[..nl].iter().enumerate() {
            assert_eq!(
                p.units_of_phase(&t, Phase::Liquid),
                f[l],
                "a packet carries its flux exactly"
            );
            for &(id, y) in p.items() {
                let a = before.slot(before.find(id).unwrap()).amount;
                let (yv, af) = (i128::from(y) * i128::from(v), i128::from(a) * i128::from(f[l]));
                assert!(
                    (yv - af).abs() < i128::from(v),
                    "share {y} of {a} on flux {} of {v}",
                    f[l]
                );
                checked += 1;
            }
            let hcl: u128 = p.items().map(|&(id, u)| u as u128 * t.get(id).unit_heat()).sum();
            // |e_l HC - E hc_l| < HC, exactly.
            let (lhs, rhs) = (U256::mul(p.energy, hc), U256::mul(before.energy, hcl));
            let diff = if lhs > rhs { lhs.minus(rhs) } else { rhs.minus(lhs) };
            assert!(diff < U256::from_u128(hc), "energy within one quantum");
        }
        // The cell keeps exactly what did not leave.
        assert_eq!(c.units_of_phase(&t, Phase::Liquid), v - o);
        let mut back = c.clone();
        for p in &out[..nl] {
            receive(back.view(), &t, p);
        }
        assert_eq!(back.mass(&t), before.mass(&t));
        assert_eq!(back.energy, before.energy);
    }
    eprintln!("gate 3: {checked} shares within one unit of proportional, every packet exactly its flux");
}

#[test]
fn uniform_flow_keeps_a_uniform_mixture_bit_identical() {
    let t = compiled();
    let cells: Vec<Cell> = (0..32).map(|_| mix(&t, 30_011, 10_007, 123_457, 290_000)).collect();
    let mut ring = Ring::new(cells, Phase::Liquid);
    let f = vec![[1_234i64, 7_771]; 32];
    for _ in 0..500 {
        ring.step(&t, &f);
        assert!(ring.cells.iter().all(|c| *c == ring.cells[0]));
    }
}

#[test]
fn any_flux_pattern_keeps_a_mixture_uniform_within_the_bound() {
    let t = compiled();
    let n = 64;
    // Dye is exactly a quarter of the liquid in every cell.
    let cells: Vec<Cell> = (0..n).map(|_| mix(&t, 3 << 18, 1 << 18, 0, 290_000)).collect();
    let mut ring = Ring::new(cells, Phase::Liquid);
    let dye = t.id("dye").unwrap();
    let mut rng = Lcg(5);
    let mut bound = 0.0f64;
    let mut worst = 0.0f64;
    for _ in 0..3000 {
        // Outflows of at most half a cell, so volumes stay of the same order.
        let f: Vec<[i64; 2]> = (0..n).map(|i| random_out(&mut rng, ring.volume(&t, i) / 2)).collect();
        ring.step(&t, &f);
        let vmin = (0..n).map(|i| ring.volume(&t, i)).min().unwrap() as f64;
        bound += 3.0 / vmin;
        for c in &ring.cells {
            let a = c.slot(c.find(dye).unwrap()).amount as f64;
            let d = (a / c.units_of_phase(&t, Phase::Liquid) as f64 - 0.25).abs();
            assert!(d <= bound, "deviation {d} past the bound {bound}");
            worst = worst.max(d);
        }
    }
    eprintln!(
        "gate 3: uniform mixture under random fluxes, 3000 steps: deviation {worst:.3e} against the bound {bound:.3e}; {} roundings relaxed",
        ring.scratch.relaxed
    );
}

#[test]
fn a_tracer_front_moves_with_the_flux() {
    let t = compiled();
    let (n, k, v, flux) = (400usize, 40usize, 1i64 << 16, 20_000i64);
    let dye = t.id("dye").unwrap();
    let cells: Vec<Cell> = (0..n)
        .map(|i| {
            if i < k {
                mix(&t, 0, v, 0, 290_000)
            } else {
                mix(&t, v, 0, 0, 290_000)
            }
        })
        .collect();
    let mut ring = Ring::new(cells, Phase::Liquid);
    // Exact linear upwind for comparison.
    let nu = flux as f64 / v as f64;
    let mut exact: Vec<f64> = (0..n).map(|i| if i < k { v as f64 } else { 0.0 }).collect();
    let f = vec![[0i64, flux]; n];
    let steps = 300;
    let mut worst = 0.0f64;
    for s in 1..=steps {
        ring.step(&t, &f);
        let prev = exact.clone();
        for i in 0..n {
            exact[i] = prev[i] * (1.0 - nu) + prev[(i + n - 1) % n] * nu;
        }
        for (i, c) in ring.cells.iter().enumerate() {
            let a = c.find(dye).map_or(0, |j| c.slot(j).amount);
            if i >= k + s {
                assert_eq!(a, 0, "dye at cell {i} after {s} steps: faster than upwind");
            }
            let e = (a as f64 - exact[i]).abs();
            assert!(e < 2.0 * s as f64, "cell {i} step {s}: {e} units from exact upwind");
            worst = worst.max(e);
        }
    }
    let total: f64 = (0..n)
        .map(|i| ring.cells[i].find(dye).map_or(0, |j| ring.cells[i].slot(j).amount) as f64)
        .sum();
    let centroid: f64 = (0..n)
        .map(|i| i as f64 * ring.cells[i].find(dye).map_or(0, |j| ring.cells[i].slot(j).amount) as f64)
        .sum::<f64>()
        / total;
    // Exact upwind moves the centroid nu cells a step. The integer state's
    // centroid differs by sum eps_i (i - c) / M, with |eps_i| < 2t and
    // eps_i = 0 past the front.
    let expect = (k as f64 - 1.0) / 2.0 + nu * steps as f64;
    let cbound: f64 = (0..k + steps)
        .map(|i| 2.0 * steps as f64 * (i as f64 - expect).abs())
        .sum::<f64>()
        / total;
    eprintln!(
        "gate 3: tracer after {steps} steps at nu = {nu:.4}: centroid {centroid:.4} cells against {expect:.4} (bound {cbound:.3}); largest error against exact upwind {worst:.1} units of {v} (bound {} units)",
        2 * steps
    );
    assert!((centroid - expect).abs() < cbound);
}

/// Phase 1 for cells `range` with a scratch of its own.
fn split_range(t: &Compiled, cells: &mut [Cell], packets: &mut [[Packet; 2]], flux: &[[i64; 2]]) {
    let mut sc = SplitScratch::default();
    for ((c, p), f) in cells.iter_mut().zip(packets.iter_mut()).zip(flux) {
        split_outflow(c.view_faces(2), t, Phase::Liquid, f, p, &mut sc);
    }
}

#[test]
fn visiting_order_and_threads_do_not_change_a_bit() {
    let t = compiled();
    let n = 96;
    let mut rng = Lcg(9);
    let base: Vec<Cell> = (0..n)
        .map(|_| {
            mix(
                &t,
                1000 + rng.below(50_000) as i64,
                rng.below(20_000) as i64,
                u128::from(rng.below(5_000_000)),
                280_000 + rng.below(50_000) as u32,
            )
        })
        .collect();
    let mut flux_rng = Lcg(10);
    let mut runs: Vec<Ring> = (0..4).map(|_| Ring::new(base.clone(), Phase::Liquid)).collect();
    for _ in 0..300 {
        let f: Vec<[i64; 2]> = (0..n)
            .map(|i| random_out(&mut flux_rng, runs[0].volume(&t, i)))
            .collect();
        // 0: in order. 1: reversed. 2: a shuffled order. 3: four threads.
        for i in 0..n {
            runs[0].split(&t, i, f[i]);
            runs[1].split(&t, n - 1 - i, f[n - 1 - i]);
        }
        let mut order: Vec<usize> = (0..n).collect();
        for i in (1..n).rev() {
            order.swap(i, flux_rng.below(i as u64 + 1) as usize);
        }
        for &i in &order {
            runs[2].split(&t, i, f[i]);
        }
        {
            let r = &mut runs[3];
            let chunk = n / 4;
            std::thread::scope(|s| {
                for ((cells, packets), flux) in r
                    .cells
                    .chunks_mut(chunk)
                    .zip(r.packets.chunks_mut(chunk))
                    .zip(f.chunks(chunk))
                {
                    let t = &t;
                    s.spawn(move || split_range(t, cells, packets, flux));
                }
            });
        }
        for r in runs.iter_mut() {
            r.gather(&t);
        }
        for r in &runs[1..] {
            assert_eq!(r.cells, runs[0].cells);
        }
    }
}
