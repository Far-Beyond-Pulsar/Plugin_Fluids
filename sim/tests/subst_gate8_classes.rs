//! Substance gate 8: the storage classes (SUBSTANCES.md 4.4 and 6.1).
//!
//! - **Heat class, exact.** A ring of one-substance segments under random
//!   fluxes: each segment's energy is `V eps + rho` with `rho < V`, and the
//!   ring's energy is the same integer after every step.
//! - **Heat class, carried.** Link `l` of segment `i` carries `F eps +
//!   extra`, `extra` the rounding of `F rho / V` plus the link's carried
//!   remainder. Exactly as for substances, the extras a link has carried
//!   differ from the summed exact shares `F rho / V` by the remainder at the
//!   end (under one quantum) plus the Q30 floors of the shares (under
//!   `2^-30` a step).
//! - **One temperature, no work.** A ring at one energy a unit keeps
//!   `rho = 0` everywhere and never reaches the division.
//! - **Order.** Phase 1 writes only the segment's faces and remainders,
//!   phase 2 only its own `eps` and `rho` from faces: any visiting order
//!   gives the same bits.
//! - **Class changes.** Uniform to heat to mixed and back keep mass,
//!   energy and the carried energy remainders exactly.
//! - **One arithmetic.** A mixed tile and a set of cells under the same
//!   fluxes stay bit-identical: both run the same functions on views.

mod subst;
use fluids_sim::cell::Uniform;
use fluids_sim::tile::{HeatFace, HeatScratch, HeatTile, MixedTile};
use fluids_sim::transport::{Packet, SplitScratch, receive, split_outflow};
use fluids_sim::{Cell, Compiled, Phase};
use subst::*;

/// A ring of heat segments; link order (left, right), as `Ring`.
struct HeatRing {
    tile: HeatTile<u32>,
    v: Vec<u64>,
    faces: Vec<[HeatFace; 2]>,
    sc: HeatScratch,
}

impl HeatRing {
    fn step(&mut self, f: &[[u64; 2]], order: &[usize]) {
        for &i in order {
            let mut out = [HeatFace::default(); 2];
            self.tile.split(i, self.v[i], &f[i], &mut out, &mut self.sc);
            self.faces[i] = out;
        }
        let n = self.v.len();
        for &i in order {
            let recv = [self.faces[(i + n - 1) % n][1], self.faces[(i + 1) % n][0]];
            let v_new = self.v[i] - f[i][0] - f[i][1] + recv[0].units + recv[1].units;
            self.tile.apply(i, v_new, &self.faces[i], &recv);
        }
        for (i, v) in self.v.iter_mut().enumerate() {
            *v = *v - f[i][0] - f[i][1] + f[(i + n - 1) % n][1] + f[(i + 1) % n][0];
        }
    }

    fn energy(&self) -> u128 {
        (0..self.v.len()).map(|i| self.tile.energy(i, self.v[i])).sum()
    }
}

fn heat_ring(t: &Compiled, n: usize, rng: &mut Lcg) -> HeatRing {
    let w = t.id("water").unwrap();
    let mut tile = HeatTile::<u32>::new(w, 2);
    let mut v = vec![];
    for _ in 0..n {
        let units = 1000 + rng.below(1 << 20);
        let u = Uniform::at(t, w, 280_000 + rng.below(100_000) as u32);
        tile.push(u.eps, rng.below(units));
        v.push(units);
    }
    HeatRing {
        tile,
        v,
        faces: vec![[HeatFace::default(); 2]; n],
        sc: HeatScratch::default(),
    }
}

#[test]
fn heat_class_is_exact_and_carries_each_link_share() {
    let t = compiled();
    let mut rng = Lcg(31);
    let n = 48;
    let mut ring = heat_ring(&t, n, &mut rng);
    let e0 = ring.energy();
    let order: Vec<usize> = (0..n).collect();
    // Per link: extras carried and the exact shares summed (f64, test only).
    let mut carried = vec![[0.0f64; 2]; n];
    let mut owed = vec![[0.0f64; 2]; n];
    let mut worst = 0.0f64;
    let steps = 20_000;
    for _ in 0..steps {
        let f: Vec<[u64; 2]> = (0..n)
            .map(|i| {
                let r = random_out(&mut rng, ring.v[i] as i64 / 2);
                [r[0] as u64, r[1] as u64]
            })
            .collect();
        for i in 0..n {
            let rho = u64::from(ring.tile.rho[i]) as f64;
            for l in 0..2 {
                owed[i][l] += f[i][l] as f64 * rho / ring.v[i] as f64;
            }
        }
        ring.step(&f, &order);
        for i in 0..n {
            assert!(u64::from(ring.tile.rho[i]) < ring.v[i].max(1), "rho below V");
            for l in 0..2 {
                carried[i][l] += ring.faces[i][l].extra as f64;
                worst = worst.max((carried[i][l] - owed[i][l]).abs());
            }
        }
        assert_eq!(ring.energy(), e0, "heat class energy is exact");
    }
    // The reference sums are f64: each addition rounds by at most half an
    // ulp of the running sum, so they are within steps x max_sum x 2^-53.
    let max_sum = owed.iter().flatten().fold(0.0f64, |m, &x| m.max(x));
    let float = steps as f64 * max_sum * 2f64.powi(-52);
    let bound = 1.0 + steps as f64 * 2f64.powi(-30) + float;
    assert!(
        worst < bound,
        "a link's carried energy is {worst} quanta from its shares (bound {bound})"
    );
    assert_eq!(ring.sc.relaxed, 0);
    eprintln!(
        "gate 8: heat class, {n} segments, {steps} random-flux steps: energy exact every step; each link's carried remainder energy within {worst:.6} quanta of its exact shares (bound {bound:.6}: 1, plus {:.1e} of Q30 floors, plus {float:.1e} of f64 reference); no rounding relaxed",
        steps as f64 * 2f64.powi(-30)
    );
}

#[test]
fn one_temperature_keeps_no_remainder() {
    let t = compiled();
    let w = t.id("water").unwrap();
    let u = Uniform::at(&t, w, 293_150);
    let n = 32;
    let mut ring = HeatRing {
        tile: HeatTile::from_uniform(&u, 2, n),
        v: (0..n as u64).map(|i| 5000 + 17 * i).collect(),
        faces: vec![[HeatFace::default(); 2]; n],
        sc: HeatScratch::default(),
    };
    let mut rng = Lcg(4);
    let order: Vec<usize> = (0..n).collect();
    for _ in 0..1000 {
        let f: Vec<[u64; 2]> = (0..n)
            .map(|i| {
                let r = random_out(&mut rng, ring.v[i] as i64 / 2);
                [r[0] as u64, r[1] as u64]
            })
            .collect();
        ring.step(&f, &order);
    }
    assert!(ring.tile.rho.iter().all(|&r| r == 0));
    assert!(ring.tile.eps.iter().all(|&e| e == u.eps));
    assert_eq!(ring.tile.to_uniform(), Some(u));
}

#[test]
fn heat_class_order_does_not_change_a_bit() {
    let t = compiled();
    let n = 40;
    let base = heat_ring(&t, n, &mut Lcg(8));
    let mut a = HeatRing {
        tile: base.tile.clone(),
        v: base.v.clone(),
        faces: base.faces.clone(),
        sc: HeatScratch::default(),
    };
    let mut b = base;
    let mut rng = Lcg(9);
    let fwd: Vec<usize> = (0..n).collect();
    let rev: Vec<usize> = (0..n).rev().collect();
    for _ in 0..2000 {
        let f: Vec<[u64; 2]> = (0..n)
            .map(|i| {
                let r = random_out(&mut rng, a.v[i] as i64);
                [r[0] as u64, r[1] as u64]
            })
            .collect();
        a.step(&f, &fwd);
        b.step(&f, &rev);
        assert_eq!(a.tile, b.tile);
    }
}

#[test]
fn class_changes_are_exact() {
    let t = compiled();
    let w = t.id("water").unwrap();
    let u = Uniform::at(&t, w, 300_000);
    let amounts = [0u64, 1, 7, 4096, 1 << 30];
    let mut heat = HeatTile::<u32>::from_uniform(&u, 4, amounts.len());
    // Make the segments differ: rho and remainders. An empty segment's
    // energy a unit is zero (it holds no units to have one).
    heat.eps[0] = 0;
    for (i, &v) in amounts.iter().enumerate() {
        heat.rho[i] = (v / 3) as u32;
        for f in 0..4 {
            heat.lambda[i * 4 + f] = (i as i32 * 977 - f as i32 * 1301) << 10;
        }
    }
    let ledger = heat.ledger(&t, &amounts);
    let mut mixed = MixedTile::new(4);
    for (i, &v) in amounts.iter().enumerate() {
        let c = heat.cell(i, v);
        assert_eq!(c.mass(&t), u128::from(v) * 1_000_000);
        assert_eq!(c.energy, heat.energy(i, v));
        mixed.push(c);
    }
    assert_eq!(mixed.ledger(&t), ledger, "heat to mixed keeps the ledgers");
    let mut back = HeatTile::<u32>::new(w, 4);
    for (i, &v) in amounts.iter().enumerate() {
        back.push(0, 0);
        assert_eq!(back.set_from_cell(i, &mixed.cell(i)), Some(v));
    }
    assert_eq!(
        back, heat,
        "mixed to heat returns the same segments, remainders included"
    );
    // Uniform to cell and back.
    let c = u.cell(1234);
    assert_eq!(c.energy, 1234 * u128::from(u.eps));
    assert_eq!(u.ledger(&t, 1234), (c.mass(&t), c.total_energy(&t)));
    // A second substance needs the mixed class.
    let mut c2 = heat.cell(3, 4096);
    c2.add_mass(&t, t.id("dye").unwrap(), 1_000_000, 300_000);
    assert_eq!(back.set_from_cell(3, &c2), None);
    // Faces across a class boundary are exact both ways.
    let face = HeatFace {
        units: 77,
        eps: u.eps,
        extra: 5,
    };
    let p = face.packet(w);
    assert_eq!(p.energy, 77 * u128::from(u.eps) + 5);
    let back_face = HeatFace::from_packet(&p, w).unwrap();
    assert_eq!(back_face.energy(), p.energy);
}

#[test]
fn a_mixed_tile_runs_the_same_arithmetic_as_cells() {
    let t = compiled();
    let mut rng = Lcg(12);
    let n = 16;
    let cells: Vec<Cell> = (0..n)
        .map(|_| {
            let mut c = Cell::new();
            c.add_mass(
                &t,
                t.id("water").unwrap(),
                u128::from(1000 + rng.below(40_000)) * 1_000_000,
                290_000,
            );
            c.add_mass(
                &t,
                t.id("dye").unwrap(),
                u128::from(rng.below(3000)) * 1_000_000,
                300_000,
            );
            c.add_mass(&t, t.id("smoke").unwrap(), u128::from(rng.below(1 << 20)), 300_000);
            c
        })
        .collect();
    let mut ring = Ring::new(cells.clone(), Phase::Liquid);
    let mut tile = MixedTile::new(2);
    for c in cells {
        tile.push(c);
    }
    let mut packets: Vec<[Packet; 2]> = (0..n).map(|_| Default::default()).collect();
    let mut sc = SplitScratch::default();
    for _ in 0..500 {
        let f: Vec<[i64; 2]> = (0..n).map(|i| random_out(&mut rng, ring.volume(&t, i))).collect();
        ring.step(&t, &f);
        for i in 0..n {
            split_outflow(tile.view(i), &t, Phase::Liquid, &f[i], &mut packets[i], &mut sc);
        }
        for i in 0..n {
            receive(tile.view(i), &t, &packets[(i + n - 1) % n][1]);
            receive(tile.view(i), &t, &packets[(i + 1) % n][0]);
        }
        for i in 0..n {
            assert_eq!(tile.cell(i), ring.cells[i]);
        }
    }
}
