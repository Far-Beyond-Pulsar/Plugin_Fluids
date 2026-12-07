//! A thin film on a high column that drains at the kernel's slow tail.
//!
//! The scene is step 3b's first gate 3 scene: a lake at 0.9 m poured over
//! rough ground at level 2, dye and heat poured into seven wet columns.
//! The pour's waves leave a film of a few units on a column whose floor is
//! above the lake. Its links are moving and owe almost the whole film in
//! their remainders, so the film's effective head (its depth plus its
//! amount in transit) is a few Q16 counts, and both gravity and the share
//! scale with that head.
//!
//! The test prints, for every link of the film, the integers its momentum
//! and its share read and produce, reproduces the step's velocity and
//! remainders from them through `kernel::momentum_keep`, `kernel::share`,
//! `components::phi` and `kernel::carry`, and then samples the film over a
//! long run. It asserts only that the reproduction is exact. Whether and
//! when the film drains is a kernel property (KERNEL.md), so the test is
//! ignored in the suite.

mod common;
use common::*;
use fluids_sim::graph::Contents;
use fluids_sim::handover::materialise;
use fluids_sim::kernel::{self, LinkIn, Share, Side};
use fluids_sim::units::{OPEN, R_SHIFT, T_SHIFT};
use fluids_sim::{
    Booked, Fluid, Graph, GraphSpec, GridSpec, Lanes, LevelConsts, LinkView, NodeSpec, Phase, SegmentSpec, Storage,
    SubstanceId, TileSet, components, fixed::Recip, levels,
};

type Seg = (usize, usize, usize);

/// Gate 7's ground: `nx x ny` dry open columns over floors in `[0, 1.2]` m.
fn ground(level: u32, nx: usize, ny: usize, t: usize, fluid: &Fluid) -> (TileSet, Vec<Seg>, Storage) {
    let mut columns = vec![];
    let mut floors = vec![];
    for j in 0..ny {
        for i in 0..nx {
            let f = delta(
                0.2 + 0.6 * ((i as f64 * 0.7).sin() * (j as f64 * 0.5).cos()) + 0.4 * hash01(i as u64, j as u64, 3),
            );
            columns.push(vec![SegmentSpec::open(f, 0)]);
            floors.push(f);
        }
    }
    let k = LevelConsts::new(level, 1);
    let tiles = TileSet::with_tile(&GridSpec { nx, ny, columns }, k, fluid, t);
    let cols: Vec<Seg> = (0..ny).flat_map(|j| (0..nx).map(move |i| (i, j, 0))).collect();
    let area = levels::unit(level) as i64;
    let storage = Storage::from_cells(floors.iter().map(|&f| (f, area)));
    (tiles, cols, storage)
}

/// The step 3b gate 3 scene before its first step.
fn scene() -> (Fluid, TileSet) {
    let fluid = fluid_of(&sample_table(), "water", 293_150);
    let (w, dye) = (fluid.table.id("water").unwrap(), fluid.table.id("dye").unwrap());
    let (mut tiles, cols, storage) = ground(2, 16, 16, 8, &fluid);
    let z = storage.bottom().unwrap();
    let v = (storage.volume_floor(i64::from(z + delta(0.9)) << 16) + 5) as u128;
    let mpu = u128::from(fluid.table.get(w).mass_per_unit);
    let mut l = Lanes::from_cell(&cell_of(&[(w, v * mpu)], 0), &fluid.table, vec![]);
    l.set_temperature(&fluid.table, 293_150);
    let contents = Contents::Cell(l.cell(&fluid.table));
    let mut g = Graph::new(
        GraphSpec::default(),
        &fluid,
        vec![NodeSpec::with_contents(storage, contents)],
        &[],
    );
    materialise(&mut g, 0, &mut tiles, &cols);
    let mut booked = Booked::default();
    let wet: Vec<Seg> = cols
        .iter()
        .copied()
        .filter(|&(i, j, k)| tiles.amount(i, j, k) > 0)
        .collect();
    for (n, &(i, j, k)) in wet.iter().step_by(wet.len() / 7).take(7).enumerate() {
        if n < 4 {
            booked += tiles.add_mass(i, j, k, dye, 40_000_000_017 + n as u128, 303_150);
        } else {
            booked += tiles.add_energy(i, j, k, 9_876_543_210_123 + n as i128);
        }
    }
    assert!(tiles.ledger_holds() && booked.mass > 0);
    (fluid, tiles)
}

fn liquid(fluid: &Fluid, s: SubstanceId) -> bool {
    fluid.table.get(s).phase == Phase::Liquid
}

/// A link's share of its endpoints' amounts in transit (Q16): the liquid
/// lanes' `transit_part`, as the step's phase A sums them.
fn tq(fluid: &Fluid, tiles: &TileSet, l: &LinkView) -> i32 {
    tiles
        .link_lanes(l)
        .iter()
        .filter(|(s, _)| liquid(fluid, *s))
        .map(|&(_, r)| kernel::transit_part(r))
        .sum()
}

/// A segment's amount in transit (Q16): links in minus links out.
fn transit(fluid: &Fluid, tiles: &TileSet, links: &[LinkView], s: Seg) -> i32 {
    let mut t = 0;
    for l in links {
        if l.b == s {
            t += tq(fluid, tiles, l);
        } else if l.a == s {
            t -= tq(fluid, tiles, l);
        }
    }
    t
}

/// A segment's friction factor: the liquids' factors weighted by amount,
/// or the one liquid's when it is the whole volume (the step's phase A).
fn seg_friction(fluid: &Fluid, tiles: &TileSet, s: Seg) -> (u64, i32) {
    let v = tiles.amount(s.0, s.1, s.2) as i32;
    let mut sum = 0u128;
    let mut only = None;
    for (id, a) in tiles.segment_lanes(s.0, s.1, s.2) {
        if liquid(fluid, id) && a != 0 {
            let r = fluid.table.get(id).friction;
            only = if a == v { Some(r) } else { None };
            sum += a as u128 * u128::from(r);
        }
    }
    let f = if v == 0 {
        0
    } else {
        only.unwrap_or((sum / v as u128) as u64)
    };
    (f, v)
}

/// The kernel's `tau` (Q32) of semi-implicit friction, as
/// `kernel::friction` forms it: `8 Kf c_t / h2`.
fn tau_q32(old: u64, h2: i64, (fm, fe): (u64, i32)) -> u64 {
    let rh = Recip::of(h2 as u64);
    let p = fm * old;
    let es = (64 - p.leading_zeros()).saturating_sub(32);
    let q = (p >> es) * rh.m;
    let s = 59 + fe + rh.e - es as i32;
    if s <= 0 {
        if (q.leading_zeros() as i32) < 2 - s {
            1u64 << 62
        } else {
            q << -s
        }
    } else if s >= 64 {
        0
    } else {
        q >> s
    }
}

/// What one link's step reads and produces, reproduced from the state.
struct Predicted {
    c: i64,
    lanes: Vec<(SubstanceId, i32)>,
}

/// Print one link's inputs and reproduce its velocity and lane remainders
/// for the next step. Every link of the set has zero flux (asserted by
/// the caller), so the neighbour fluxes and advection are zero.
fn link_report(fluid: &Fluid, tiles: &TileSet, links: &[LinkView], l: &LinkView, k: &LevelConsts) -> Predicted {
    let (a, b) = (l.a, l.b);
    let (fa_, fb_) = (tiles.floor(a.0, a.1, a.2), tiles.floor(b.0, b.1, b.2));
    let zf = fa_.max(fb_);
    let (ha_, hb_) = (tiles.head(a.0, a.1, a.2) as i32, tiles.head(b.0, b.1, b.2) as i32);
    let (va, vb) = (tiles.amount(a.0, a.1, a.2) as i32, tiles.amount(b.0, b.1, b.2) as i32);
    let (ta, tb) = (transit(fluid, tiles, links, a), transit(fluid, tiles, links, b));
    let (fra, frb) = (seg_friction(fluid, tiles, a), seg_friction(fluid, tiles, b));
    let kf = k.kf(components::link_friction(fra, frb));
    let inp = LinkIn {
        zf,
        zc: OPEN,
        a: Side::open(ha_, ta),
        b: Side::open(hb_, tb),
        c: l.c,
        r: 0,
        flux: 0,
        nf: [0; 6],
        nc: [0; 4],
        kf,
    };
    let pa = ha_.max(zf);
    let pb = hb_.max(zf);
    let h2 = i64::from(pa - zf) + i64::from(pb - zf);
    let dp = i64::from(pb) - i64::from(pa);
    let fa = if ha_ > zf { i64::from(ta) } else { 0 };
    let fb = if hb_ > zf { i64::from(tb) } else { 0 };
    let gx = (dp << T_SHIFT) + fb - fa;
    let g = kernel::gravity(gx, k);
    let (c1, keep) = kernel::momentum_keep(&inp, k);
    let (c_nf, _) = kernel::momentum_keep(&LinkIn { kf: (0, 0), ..inp }, k);
    let ct0 = kernel::transport(l.c);
    let tau = if ct0 != 0 && h2 > 0 {
        tau_q32(ct0.unsigned_abs(), h2, kf)
    } else {
        0
    };
    let branch = if pa == zf && pb == zf {
        "dry"
    } else if !keep {
        "static rule"
    } else {
        "move"
    };
    let sh = if keep {
        kernel::share(zf, OPEN, &inp.a, &inp.b, c1)
    } else {
        Share::Dry
    };
    let lanes_r = tiles.link_lanes(l);
    eprintln!(
        "  link {:?}->{:?}: floors {fa_} {fb_}, zf {zf}; heads {ha_} {hb_}; amounts {va} {vb}; transits (Q16) {ta} {tb}",
        a, b
    );
    eprintln!(
        "    h2 {h2}, dp {dp}, gravity arg (dp<<16)+fb-fa = {gx}, g {g}; c {} (transport {ct0}) -> c' {c1} (transport {})",
        l.c,
        kernel::transport(c1)
    );
    eprintln!(
        "    Kf (m, e) {:?} from segment factors {:?} {:?}; tau (Q32) {tau}; friction decrement {}; momentum branch: {branch}",
        kf,
        fra,
        frb,
        c_nf.unsigned_abs() as i64 - c1.unsigned_abs() as i64
    );
    let mut lanes = vec![];
    match sh {
        Share::Move { x0, up_a } => {
            let up = if up_a { a } else { b };
            let v_up = if up_a { va } else { vb };
            let mut rec = (0u64, 0i32);
            let phi = components::phi(x0, v_up, c1, &mut rec);
            let up_lanes = tiles.segment_lanes(up.0, up.1, up.2);
            let la = tiles.segment_lanes(a.0, a.1, a.2);
            let lb = tiles.segment_lanes(b.0, b.1, b.2);
            eprintln!("    share: move, x0 {x0} (Q30) out of {up:?}, phi {phi} (Q30)");
            for (p, &(s, r)) in lanes_r.iter().enumerate() {
                let a_up = up_lanes.get(p).map_or(0, |x| x.1);
                let empty = la.get(p).map_or(0, |x| x.1) == 0 && lb.get(p).map_or(0, |x| x.1) == 0;
                let (f, r1) = components::flux(sh, phi, a_up, v_up, liquid(fluid, s), empty, r);
                eprintln!(
                    "    lane {:?}: a_up {a_up}, remainder {r} -> flux {f}, remainder {r1} (x {})",
                    fluid.table.get(s).name,
                    i64::from(r1) - i64::from(r) + (i64::from(f) << R_SHIFT)
                );
                lanes.push((s, r1));
            }
        }
        other => {
            eprintln!("    share: {other:?}");
            for &(s, r) in &lanes_r {
                lanes.push((s, if other == Share::Still { r } else { 0 }));
            }
        }
    }
    Predicted { c: c1, lanes }
}

/// The deepest film: a wet segment whose floor is above every wet
/// neighbour's head.
fn find_film(tiles: &TileSet, links: &[LinkView]) -> Option<Seg> {
    let mut best = None;
    for s in tiles.segment_ids() {
        let v = tiles.amount(s.0, s.1, s.2);
        if v == 0 || v > 16 {
            continue;
        }
        let fl = i64::from(tiles.floor(s.0, s.1, s.2));
        let mut n = 0;
        let ok = links.iter().filter(|l| l.a == s || l.b == s).all(|l| {
            let o = if l.a == s { l.b } else { l.a };
            n += 1;
            tiles.head(o.0, o.1, o.2) < fl || tiles.amount(o.0, o.1, o.2) == 0
        });
        if ok && n > 0 && best.is_none_or(|b: Seg| tiles.amount(b.0, b.1, b.2) < v) {
            best = Some(s);
        }
    }
    best
}

#[test]
#[ignore = "kernel property, see KERNEL.md"]
fn thin_film_drains_at_the_kernel_tail() {
    let (fluid, mut tiles) = scene();
    let k = tiles.consts;
    eprintln!(
        "level {}, substeps {}, g62 {}, water friction {} (Chezy 40)",
        k.level,
        k.substeps,
        k.g62,
        fluid.table.get(fluid.table.id("water").unwrap()).friction
    );
    for _ in 0..60_000 {
        step(&mut tiles);
    }
    let links = tiles.links();
    let film = find_film(&tiles, &links).unwrap_or_else(|| {
        for s in tiles.segment_ids() {
            let v = tiles.amount(s.0, s.1, s.2);
            if v > 0 && v <= 16 {
                let nb: Vec<(i64, i64)> = links
                    .iter()
                    .filter(|l| l.a == s || l.b == s)
                    .map(|l| {
                        let o = if l.a == s { l.b } else { l.a };
                        (i64::from(tiles.floor(o.0, o.1, o.2)), tiles.head(o.0, o.1, o.2))
                    })
                    .collect();
                eprintln!(
                    "small {s:?}: floor {}, amount {v}, neighbours (floor, head) {nb:?}",
                    tiles.floor(s.0, s.1, s.2)
                );
            }
        }
        panic!("no film over the lake after {} steps", tiles.steps)
    });
    let fl = |t: &TileSet| {
        t.links()
            .into_iter()
            .filter(|l| l.a == film || l.b == film)
            .collect::<Vec<_>>()
    };
    eprintln!(
        "film {film:?} after {} steps: floor {}, amount {}, lanes {:?}; tiles {:?}",
        tiles.steps,
        tiles.floor(film.0, film.1, film.2),
        tiles.amount(film.0, film.1, film.2),
        tiles.segment_lanes(film.0, film.1, film.2),
        tiles.class_counts()
    );

    // Ten consecutive steps, each reproduced from the state before it.
    for n in 0..10 {
        let links = tiles.links();
        assert!(links.iter().all(|l| l.flux == 0), "every flux is zero");
        let ft = transit(&fluid, &tiles, &links, film);
        eprintln!(
            "step {}: film transit {ft} (Q16), effective head {} (Q16)",
            tiles.steps,
            (tiles.amount(film.0, film.1, film.2) << T_SHIFT) + i64::from(ft)
        );
        let mine = fl(&tiles);
        let pred: Vec<Predicted> = mine
            .iter()
            .map(|l| link_report(&fluid, &tiles, &links, l, &k))
            .collect();
        let before: Vec<Vec<(SubstanceId, i32)>> = mine.iter().map(|l| tiles.link_lanes(l)).collect();
        step(&mut tiles);
        for ((l, p), r0) in fl(&tiles).iter().zip(&pred).zip(&before) {
            let got = tiles.link_lanes(l);
            let d: Vec<i64> = got
                .iter()
                .zip(r0)
                .map(|(x, y)| i64::from(x.1) - i64::from(y.1))
                .collect();
            eprintln!("    measured: c {} , lane remainders {got:?}, change {d:?}", l.c);
            assert_eq!(l.c, p.c, "velocity reproduced (step {n})");
            assert_eq!(got, p.lanes, "lane remainders reproduced (step {n})");
        }
    }

    // The long run: the film's effective head, each link's velocity and
    // remainders, sampled until the film's amount changes.
    let v0 = tiles.amount(film.0, film.1, film.2);
    let mut next = tiles.steps;
    while tiles.steps < 1_000_000 {
        if tiles.steps >= next {
            let links = tiles.links();
            let ft = transit(&fluid, &tiles, &links, film);
            let mine = fl(&tiles);
            let row: Vec<String> = mine
                .iter()
                .map(|l| format!("c {} ct {} r {:?}", l.c, kernel::transport(l.c), tiles.link_lanes(l)))
                .collect();
            eprintln!(
                "sample {}: amount {}, transit {ft}, effective head {}; {}",
                tiles.steps,
                tiles.amount(film.0, film.1, film.2),
                (tiles.amount(film.0, film.1, film.2) << T_SHIFT) + i64::from(ft),
                row.join(" | ")
            );
            next = if next < 200_000 { next + 20_000 } else { next * 2 };
        }
        step(&mut tiles);
        if tiles.amount(film.0, film.1, film.2) != v0 {
            eprintln!(
                "the film's amount changed at step {}: {} -> {}",
                tiles.steps,
                v0,
                tiles.amount(film.0, film.1, film.2)
            );
            break;
        }
    }
    // Where the film stalls: the same report once more.
    let links = tiles.links();
    eprintln!("after {} steps:", tiles.steps);
    for l in fl(&tiles) {
        link_report(&fluid, &tiles, &links, &l, &k);
    }
}
