//! Building a set: columns into tiles, links and their neighbours, and each
//! tile's window graph.

use super::*;

/// The general part of a tile's window: general segments and links within
/// the halo, the dense links whose neighbours are general, and which items
/// each phase visits. Static until the structure changes. Every reference
/// is an index in the window's flat segment or link space.
#[derive(Clone, Debug, Default)]
pub(super) struct WinGraph {
    /// Window general segment `i` (index `W^2 + i`): (tile, index) of its
    /// state, its shape.
    pub(super) seg_src: Vec<(u32, u32)>,
    pub(super) seg: Vec<Shape>,
    /// Window general link `i` (index `2 W^2 + i`): (tile, index) of its
    /// state, endpoints, opening.
    pub(super) link_src: Vec<(u32, u32)>,
    pub(super) link_ab: Vec<(u32, u32)>,
    pub(super) link_z: Vec<(i32, i32)>,
    /// Phase A: every window general link, with its endpoints restricted to
    /// the transit region (else the sink).
    pub(super) transit: Vec<(u32, u32, u32)>,
    /// Phases B and C: general links touching the outflow region, with
    /// their neighbours (`BACK, FWD, DOWN, UP, A_LO, A_HI, B_LO, B_HI`) and
    /// their endpoints restricted to the outflow region.
    pub(super) raw: Vec<(u32, [u32; 8], (u32, u32))>,
    /// Wall slots (dense link indices with no dense link) that phase B
    /// reads as a general link: (slot, general link index).
    pub(super) proxies: Vec<(u32, u32)>,
    /// Dense links that read a slot holding something other than their
    /// neighbour, with their neighbours.
    pub(super) patches: Vec<(u32, [u32; 8])>,
    /// Phases D2 and E: general links touching the tile, with endpoints
    /// restricted to the tile.
    pub(super) lim: Vec<(u32, (u32, u32))>,
    /// General links and segments the tile owns: (window general index,
    /// tile index).
    pub(super) own_links: Vec<(u32, u32)>,
    pub(super) own_segs: Vec<(u32, u32)>,
}

/// A segment while building: delta and level units.
#[derive(Clone, Copy, Debug)]
pub(super) struct SegB {
    pub(super) shape: Shape,
    pub(super) amount: i32,
    pub(super) fixed: bool,
}

/// A link while building.
#[derive(Clone, Copy, Debug)]
pub(super) struct LinkB {
    pub(super) a: u32,
    pub(super) b: u32,
    /// Column of `a` (row-major).
    pub(super) col: usize,
    pub(super) axis: u8,
    pub(super) ka: u16,
    pub(super) kb: u16,
    pub(super) zf: i32,
    pub(super) zc: i32,
    pub(super) dense: bool,
}

/// Each link's neighbour links (KERNEL.md section 2, phase B), in the order
/// `BACK, FWD, DOWN, UP, A_LO, A_HI, B_LO, B_HI`. For an x-link: `BACK`
/// enters `a` along x, `FWD` leaves `b` along x, `DOWN`/`UP` are the
/// parallel x-links one row down/up, and the cross links are the y-links on
/// `a`'s and `b`'s low and high faces. A y-link swaps the axes. Where a face
/// has several links, each is the one whose opening overlaps the link's
/// most (ties to the first in the canonical order); `NONE` without a
/// positive overlap.
pub(super) fn neighbours(
    links: &[LinkB],
    faces: &[[Vec<u32>; 4]],
    col_start: &[u32],
    nx: usize,
    ny: usize,
) -> Vec<[u32; 8]> {
    // Overlaps in i64: an open opening reaches OPEN = i32::MAX, and floors
    // may be negative.
    let overlap = |l: u32, lo: i32, hi: i32| -> i64 {
        let l = &links[l as usize];
        i64::from(l.zc.min(hi)) - i64::from(l.zf.max(lo))
    };
    let best = |cands: &mut dyn Iterator<Item = u32>, lo: i32, hi: i32| -> u32 {
        let mut pick = NONE;
        let mut most = 0i64;
        for l in cands {
            let o = overlap(l, lo, hi);
            if o > most {
                most = o;
                pick = l;
            }
        }
        pick
    };
    links
        .iter()
        .map(|l| {
            let (a, b) = (l.a as usize, l.b as usize);
            let axis = l.axis as usize;
            let cross = 1 - axis;
            let (lo, hi) = (l.zf, l.zc);
            let mut n = [NONE; 8];
            n[0] = best(&mut faces[a][2 * axis].iter().copied(), lo, hi);
            n[1] = best(&mut faces[b][2 * axis + 1].iter().copied(), lo, hi);
            n[4] = best(&mut faces[a][2 * cross].iter().copied(), lo, hi);
            n[5] = best(&mut faces[a][2 * cross + 1].iter().copied(), lo, hi);
            n[6] = best(&mut faces[b][2 * cross].iter().copied(), lo, hi);
            n[7] = best(&mut faces[b][2 * cross + 1].iter().copied(), lo, hi);
            let (ia, ja) = ((l.col % nx) as i64, (l.col / nx) as i64);
            for (slot, step) in [(2usize, -1i64), (3, 1)] {
                let (ni, nj) = if axis == 0 { (ia, ja + step) } else { (ia + step, ja) };
                if ni < 0 || nj < 0 || ni >= nx as i64 || nj >= ny as i64 {
                    continue;
                }
                let kn = nj as usize * nx + ni as usize;
                let mut cands =
                    (col_start[kn]..col_start[kn + 1]).flat_map(|s| faces[s as usize][2 * axis + 1].iter().copied());
                n[slot] = best(&mut cands, lo, hi);
            }
            n
        })
        .collect()
}

/// What building a tile's window graph reads.
pub(super) struct Build<'a> {
    pub(super) t: usize,
    pub(super) nx: usize,
    pub(super) ny: usize,
    pub(super) segs: &'a [SegB],
    pub(super) col_start: &'a [u32],
    pub(super) seg_col: &'a [usize],
    pub(super) dense: &'a [bool],
    pub(super) links: &'a [LinkB],
    pub(super) faces: &'a [[Vec<u32>; 4]],
    pub(super) nb: &'a [[u32; 8]],
    pub(super) seg_ref: &'a [(u32, u32)],
    pub(super) link_ref: &'a [(u32, u32)],
}

impl Build<'_> {
    /// The window position of column `c`, if it is in the window of tile
    /// `(tx, ty)`, and its distance from the tile (Chebyshev, in columns).
    pub(super) fn place(&self, c: usize, tx: i64, ty: i64) -> Option<(usize, usize)> {
        let (t, h) = (self.t as i64, HALO as i64);
        let w = t + 2 * h;
        let wx = (c % self.nx) as i64 - (tx * t - h);
        let wy = (c / self.nx) as i64 - (ty * t - h);
        if wx < 0 || wy < 0 || wx >= w || wy >= w {
            return None;
        }
        let d = |x: i64| (h - x).max(x - (h + t - 1)).max(0);
        Some(((wy * w + wx) as usize, d(wx).max(d(wy)) as usize))
    }

    pub(super) fn window(&self, tx: i64, ty: i64) -> WinGraph {
        let mut g = WinGraph::default();
        let (t, h) = (self.t as i64, HALO as i64);
        let w = (t + 2 * h) as usize;
        let n = w * w;
        // Columns of the window inside the grid.
        let mut cols = vec![];
        for wy in 0..w as i64 {
            for wx in 0..w as i64 {
                let (i, j) = (tx * t - h + wx, ty * t - h + wy);
                if i >= 0 && j >= 0 && (i as usize) < self.nx && (j as usize) < self.ny {
                    cols.push(j as usize * self.nx + i as usize);
                }
            }
        }
        let general = |c: usize| !self.dense[c] && self.col_start[c + 1] > self.col_start[c];
        if !cols.iter().any(|&c| general(c)) {
            return g;
        }
        // Segment indices in the window.
        let mut wseg: HashMap<u32, u32> = HashMap::new();
        for &c in &cols {
            let (q, _) = self.place(c, tx, ty).unwrap();
            for s in self.col_start[c]..self.col_start[c + 1] {
                let r = if self.dense[c] {
                    q as u32
                } else {
                    let i = g.seg.len();
                    let (st, si) = self.seg_ref[s as usize];
                    g.seg_src.push((st, si & !GEN));
                    g.seg.push(self.segs[s as usize].shape);
                    (n + i) as u32
                };
                wseg.insert(s, r);
            }
        }
        let sink = (n + g.seg.len()) as u32;
        // Links with both ends in the window.
        let mut wlink: HashMap<u32, u32> = HashMap::new();
        let mut glinks = vec![];
        for &c in &cols {
            for s in self.col_start[c]..self.col_start[c + 1] {
                for face in [1usize, 3] {
                    for &id in &self.faces[s as usize][face] {
                        let l = &self.links[id as usize];
                        if self.place(self.seg_col[l.b as usize], tx, ty).is_none() {
                            continue;
                        }
                        let (q, _) = self.place(c, tx, ty).unwrap();
                        let r = if l.dense {
                            (if l.axis == 0 { q } else { n + q }) as u32
                        } else {
                            let i = g.link_src.len();
                            g.link_src.push(self.link_ref[id as usize]);
                            g.link_ab.push((wseg[&l.a], wseg[&l.b]));
                            g.link_z.push((l.zf, l.zc));
                            glinks.push(id);
                            (2 * n + i) as u32
                        };
                        wlink.insert(id, r);
                    }
                }
            }
        }
        let empty = (2 * n + g.link_src.len()) as u32;
        let resolve = |nb: &[u32; 8]| -> [u32; 8] {
            nb.map(|id| {
                if id == NONE {
                    empty
                } else {
                    *wlink.get(&id).expect("a neighbour outside the window")
                }
            })
        };
        // A segment index restricted to the columns within `r` of the tile.
        let within = |s: u32, r: usize| -> u32 {
            let c = self.seg_col[s as usize];
            match self.place(c, tx, ty) {
                Some((_, d)) if d <= r => wseg[&s],
                _ => sink,
            }
        };
        let dist = |s: u32| self.place(self.seg_col[s as usize], tx, ty).map_or(usize::MAX, |p| p.1);
        for (i, &id) in glinks.iter().enumerate() {
            let l = &self.links[id as usize];
            let (da, db) = (dist(l.a), dist(l.b));
            g.transit.push((i as u32, within(l.a, 2), within(l.b, 2)));
            if da.min(db) <= 1 {
                g.raw.push((
                    i as u32,
                    resolve(&self.nb[id as usize]),
                    (within(l.a, 1), within(l.b, 1)),
                ));
            }
            if da.min(db) == 0 {
                g.lim.push((i as u32, (within(l.a, 0), within(l.b, 0))));
            }
            if da == 0 {
                g.own_links.push((i as u32, self.link_ref[id as usize].1));
            }
        }
        for (&s, &r) in &wseg {
            if r as usize >= n && dist(s) == 0 {
                g.own_segs.push((r - n as u32, self.seg_ref[s as usize].1 & !GEN));
            }
        }
        g.own_segs.sort_unstable();
        // The dense links of phases B and C read their neighbours by
        // position. A neighbour slot with no dense link (a wall slot: one end
        // is general or void) reads zero, or the general link written into
        // it as a proxy. A slot gets a proxy when every dense link reading it
        // chose that same general link; a dense link that reads any slot
        // holding something other than its choice is a patch.
        let (lo, hi) = (h as usize, (h + t) as usize);
        let dense_refs: HashSet<u32> = wlink.values().copied().filter(|&r| (r as usize) < 2 * n).collect();
        let mut readers: Vec<(u32, [u32; 8], [u32; 8])> = vec![];
        let mut wants: HashMap<u32, Vec<u32>> = HashMap::new();
        for &c in &cols {
            if !self.dense[c] {
                continue;
            }
            let s = self.col_start[c];
            let (q, _) = self.place(c, tx, ty).unwrap();
            let (wx, wy) = (q % w, q / w);
            for face in [1usize, 3] {
                for &id in &self.faces[s as usize][face] {
                    let l = &self.links[id as usize];
                    if !l.dense {
                        continue;
                    }
                    let inside = if l.axis == 0 {
                        (lo - 2..=hi).contains(&wx) && (lo - 1..=hi).contains(&wy)
                    } else {
                        (lo - 1..=hi).contains(&wx) && (lo - 2..=hi).contains(&wy)
                    };
                    if !inside {
                        continue;
                    }
                    let nbs = resolve(&self.nb[id as usize]);
                    let slots = slots_read(q, l.axis, w);
                    for (&slot, &want) in slots.iter().zip(&nbs) {
                        if dense_refs.contains(&slot) {
                            debug_assert_eq!(want, slot, "a dense neighbour off its position");
                        } else {
                            wants.entry(slot).or_default().push(want);
                        }
                    }
                    readers.push((wlink[&id], slots, nbs));
                }
            }
        }
        let mut content: HashMap<u32, u32> = HashMap::new();
        for (&slot, ws) in &wants {
            if ws[0] != empty && ws.iter().all(|&x| x == ws[0]) {
                content.insert(slot, ws[0]);
                g.proxies.push((slot, ws[0]));
            }
        }
        g.proxies.sort_unstable();
        for (r, slots, nbs) in readers {
            let reads_wrong = slots
                .iter()
                .zip(&nbs)
                .any(|(slot, &want)| !dense_refs.contains(slot) && content.get(slot).copied().unwrap_or(empty) != want);
            if reads_wrong {
                g.patches.push((r, nbs));
            }
        }
        g.patches.sort_unstable();
        g
    }
}

impl TileSet {
    /// The columns of `spec` in tiles of [`TILE`], filled with `fluid`.
    pub fn new(spec: &GridSpec, consts: LevelConsts, fluid: &Fluid) -> Self {
        Self::with_tile(spec, consts, fluid, TILE)
    }

    /// The columns of `spec` in tiles of `t` columns a side. The state after
    /// any number of steps does not depend on `t` (gate 5).
    ///
    /// Refuses heights outside `+-HEIGHT_LIMIT` (a dense floor of exactly
    /// `HEIGHT_LIMIT` is the wall marker and is refused too), amounts past
    /// `i32`, and an initial head past `HEIGHT_LIMIT` (UNITS.md, "Heights").
    pub fn with_tile(spec: &GridSpec, consts: LevelConsts, fluid: &Fluid, t: usize) -> Self {
        assert!(t >= HALO, "a tile must be at least the halo ({HALO}) wide");
        assert_eq!(spec.columns.len(), spec.nx * spec.ny);
        let (nx, ny) = (spec.nx, spec.ny);
        let (ntx, nty) = (nx.div_ceil(t), ny.div_ceil(t));

        let mut segs: Vec<SegB> = vec![];
        let mut col_start = vec![0u32];
        for (c, col) in spec.columns.iter().enumerate() {
            let mut top = i32::MIN;
            for s in col {
                let f = consts.height(s.floor);
                assert!(f < HEIGHT_LIMIT, "column {c}: a floor at the height limit");
                let ce = s.ceiling.map_or(OPEN, |z| consts.height(z));
                assert!(f >= top && ce > f, "column {c}: segments must be ordered and non-empty");
                let amount = i32::try_from(s.amount).expect("an amount past 2^31 level units");
                assert!(amount >= 0);
                top = ce;
                let cap = if ce == OPEN { OPEN } else { ce - f };
                let k = if ce == OPEN { 0 } else { consts.slot_k(cap) };
                assert!(
                    i64::from(kernel::head(f, ce, cap, k, amount)) < i64::from(HEIGHT_LIMIT),
                    "column {c}: a head at the height limit"
                );
                segs.push(SegB {
                    shape: Shape {
                        floor: f,
                        ceil: ce,
                        cap,
                        k,
                    },
                    amount,
                    fixed: s.fixed,
                });
            }
            col_start.push(segs.len() as u32);
        }
        let n_cols = nx * ny;
        let dense: Vec<bool> = (0..n_cols)
            .map(|c| col_start[c + 1] - col_start[c] == 1 && segs[col_start[c] as usize].shape.ceil == OPEN)
            .collect();
        let seg_col: Vec<usize> = (0..n_cols)
            .flat_map(|c| std::iter::repeat_n(c, (col_start[c + 1] - col_start[c]) as usize))
            .collect();

        // Links wherever two adjacent columns' segments overlap, in the
        // canonical order: column `a` row-major, axis, then segment pairs.
        let mut links: Vec<LinkB> = vec![];
        let mut faces: Vec<[Vec<u32>; 4]> = vec![Default::default(); segs.len()];
        for j in 0..ny {
            for i in 0..nx {
                for (axis, (ii, jj)) in [(0u8, (i + 1, j)), (1u8, (i, j + 1))] {
                    if ii >= nx || jj >= ny {
                        continue;
                    }
                    let (ca, cb) = (j * nx + i, jj * nx + ii);
                    for sa in col_start[ca]..col_start[ca + 1] {
                        for sb in col_start[cb]..col_start[cb + 1] {
                            let (pa, pb) = (segs[sa as usize].shape, segs[sb as usize].shape);
                            let (lo, hi) = (pa.floor.max(pb.floor), pa.ceil.min(pb.ceil));
                            if hi > lo {
                                let id = links.len() as u32;
                                links.push(LinkB {
                                    a: sa,
                                    b: sb,
                                    col: ca,
                                    axis,
                                    ka: (sa - col_start[ca]) as u16,
                                    kb: (sb - col_start[cb]) as u16,
                                    zf: lo,
                                    zc: hi,
                                    dense: dense[ca] && dense[cb],
                                });
                                faces[sa as usize][2 * axis as usize + 1].push(id);
                                faces[sb as usize][2 * axis as usize].push(id);
                            }
                        }
                    }
                }
            }
        }
        let nb = neighbours(&links, &faces, &col_start, nx, ny);

        // Tiles.
        let with_rem = consts.level > 0;
        let fill = Fill {
            s: fluid.fill,
            eps: energy::eps_at(fluid.table.get(fluid.fill), fluid.temperature_mk),
        };
        let mut tiles: Vec<Tile> = (0..ntx * nty)
            .map(|ti| {
                let (tx, ty) = ((ti % ntx) as i64, (ti / ntx) as i64);
                let mut nbs = [NONE; 9];
                for dy in -1..=1i64 {
                    for dx in -1..=1i64 {
                        let (x, y) = (tx + dx, ty + dy);
                        if x >= 0 && y >= 0 && (x as usize) < ntx && (y as usize) < nty {
                            nbs[(dx + 1 + 3 * (dy + 1)) as usize] = (y as usize * ntx + x as usize) as u32;
                        }
                    }
                }
                let st = TileState {
                    class: Class::Uniform {
                        s: fill.s,
                        eps: fill.eps,
                    },
                    v: vec![0; t * t],
                    cx: vec![0; t * t],
                    rx: vec![0; t * t],
                    fx: vec![0; t * t],
                    cy: vec![0; t * t],
                    ry: vec![0; t * t],
                    fy: vec![0; t * t],
                    ..Default::default()
                };
                Tile {
                    tx,
                    ty,
                    nb: nbs,
                    floor: vec![WALL; t * t],
                    gcol: vec![0; t * t + 1],
                    gseg: vec![],
                    lcol: vec![0; t * t + 1],
                    glink: vec![],
                    fixed: vec![],
                    rem: if with_rem { vec![0; t * t] } else { vec![] },
                    grem: vec![],
                    win: WinGraph::default(),
                    spare: st.clone(),
                    state: st,
                    summary: TileSummary::default(),
                }
            })
            .collect();
        let locate = |c: usize| -> (usize, usize) {
            let (i, j) = (c % nx, c / nx);
            ((j / t) * ntx + i / t, (j % t) * t + i % t)
        };
        // Segment references: the tile and the dense slot or general index.
        let mut seg_ref = vec![(0u32, 0u32); segs.len()];
        for c in 0..n_cols {
            let (ti, q) = locate(c);
            let tile = &mut tiles[ti];
            for s in col_start[c]..col_start[c + 1] {
                let sb = segs[s as usize];
                let r = if dense[c] {
                    tile.floor[q] = sb.shape.floor;
                    tile.state.v[q] = sb.amount;
                    q as u32
                } else {
                    let gi = tile.gseg.len() as u32;
                    tile.gseg.push(sb.shape);
                    tile.state.gv.push(sb.amount);
                    if with_rem {
                        tile.grem.push(0);
                    }
                    tile.gcol[q + 1] += 1;
                    GEN | gi
                };
                if sb.fixed {
                    tile.fixed.push((r, sb.amount));
                }
                seg_ref[s as usize] = (ti as u32, r);
            }
        }
        // Link references: (tile, dense slot or general index, dense).
        let mut link_ref = vec![(0u32, 0u32); links.len()];
        for (id, l) in links.iter().enumerate() {
            let (ti, q) = locate(l.col);
            link_ref[id] = if l.dense {
                (ti as u32, q as u32)
            } else {
                let tile = &mut tiles[ti];
                let gi = tile.glink.len();
                tile.glink.push(GLink {
                    col: q as u32,
                    axis: l.axis,
                    ka: l.ka,
                    kb: l.kb,
                });
                tile.lcol[q + 1] += 1;
                (ti as u32, gi as u32)
            };
        }
        for tile in &mut tiles {
            for q in 0..t * t {
                tile.gcol[q + 1] += tile.gcol[q];
                tile.lcol[q + 1] += tile.lcol[q];
            }
            let ng = tile.glink.len();
            for a in [&mut tile.state.gr, &mut tile.state.gf] {
                *a = vec![0; ng];
            }
            tile.state.gc = vec![0; ng];
            tile.spare.gv = tile.state.gv.clone();
            tile.spare.gc = vec![0; ng];
            tile.spare.gr = vec![0; ng];
            tile.spare.gf = vec![0; ng];
        }

        // Each tile's window graph.
        let build = Build {
            t,
            nx,
            ny,
            segs: &segs,
            col_start: &col_start,
            seg_col: &seg_col,
            dense: &dense,
            links: &links,
            faces: &faces,
            nb: &nb,
            seg_ref: &seg_ref,
            link_ref: &link_ref,
        };
        for tile in &mut tiles {
            tile.win = build.window(tile.tx, tile.ty);
        }

        let mut set = Self {
            consts,
            table: fluid.table.clone(),
            fill,
            nx,
            ny,
            tile: t,
            ntx,
            tiles,
            ledger: Ledger::default(),
            steps: 0,
            limited_segments: 0,
            scratch: vec![],
            all: (0..ntx as u32 * nty as u32).collect(),
            work: vec![],
            activity: Activity::default(),
        };
        set.wake_all();
        set.ledger.initial = set.total();
        set.ledger.mass_initial = set.mass();
        set.ledger.energy_initial = set.energy();
        set
    }
}
