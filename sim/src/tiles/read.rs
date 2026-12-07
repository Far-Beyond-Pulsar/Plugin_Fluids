//! Reads of a set: segments, links, contents, totals, the ledger check,
//! snapshots and the state hash.

use super::*;

impl TileSet {
    pub(super) fn locate(&self, i: usize, j: usize) -> (usize, usize) {
        assert!(i < self.nx && j < self.ny);
        let t = self.tile;
        ((j / t) * self.ntx + i / t, (j % t) * t + i % t)
    }

    /// Segments of column `(i, j)`.
    pub fn segments(&self, i: usize, j: usize) -> usize {
        let (ti, q) = self.locate(i, j);
        let tile = &self.tiles[ti];
        if tile.floor[q] != WALL {
            1
        } else {
            (tile.gcol[q + 1] - tile.gcol[q]) as usize
        }
    }

    /// (tile, dense slot or general index with `GEN`) of segment `k` of
    /// column `(i, j)`.
    pub(super) fn seg_ref(&self, i: usize, j: usize, k: usize) -> (usize, u32) {
        let (ti, q) = self.locate(i, j);
        let tile = &self.tiles[ti];
        if tile.floor[q] != WALL {
            assert_eq!(k, 0);
            (ti, q as u32)
        } else {
            let g = tile.gcol[q] as usize + k;
            assert!(g < tile.gcol[q + 1] as usize, "no segment {k} in column ({i}, {j})");
            (ti, GEN | g as u32)
        }
    }

    /// (tile, tile-local segment index) of segment `k` of column `(i, j)`
    /// ([`Comp`]'s indexing).
    pub(super) fn seg_loc(&self, i: usize, j: usize, k: usize) -> (usize, usize) {
        let (ti, s) = self.seg_ref(i, j, k);
        let t2 = self.tile * self.tile;
        (
            ti,
            if s & GEN == 0 {
                s as usize
            } else {
                t2 + (s & !GEN) as usize
            },
        )
    }

    /// (amount, remainder, shape) of segment `k` of column `(i, j)`: the
    /// liquid volume and its base remainder (the liquids' sum on a mixed
    /// tile).
    pub(super) fn seg(&self, i: usize, j: usize, k: usize) -> (i32, u64, Shape) {
        let (ti, s) = self.seg_ref(i, j, k);
        let (_, ls) = self.seg_loc(i, j, k);
        let tile = &self.tiles[ti];
        let rem = |r: &Vec<u64>, x: usize| r.get(x).copied().unwrap_or(0);
        let (v, mut r, shape) = if s & GEN == 0 {
            let q = s as usize;
            let shape = Shape {
                floor: tile.floor[q],
                ceil: OPEN,
                cap: OPEN,
                k: 0,
            };
            (tile.state.v[q], rem(&tile.rem, q), shape)
        } else {
            let g = (s & !GEN) as usize;
            (tile.state.gv[g], rem(&tile.grem, g), tile.gseg[g])
        };
        if tile.state.class == Class::Mixed && self.consts.level > 0 {
            let (ns_t, _) = counts(tile, self.tile);
            let c = &tile.state.comp;
            r = (0..c.pal.len())
                .filter(|&p| self.table.get(c.pal[p]).phase == Phase::Liquid)
                .map(|p| c.rem[p * ns_t + ls])
                .sum();
        }
        (v, r, shape)
    }

    /// Amount of segment `k` of column `(i, j)` in level units.
    pub fn amount(&self, i: usize, j: usize, k: usize) -> i64 {
        i64::from(self.seg(i, j, k).0)
    }

    /// Remainder of segment `k` of column `(i, j)` in base units, under
    /// one level unit.
    pub fn remainder(&self, i: usize, j: usize, k: usize) -> u64 {
        self.seg(i, j, k).1
    }

    /// Amount of segment `k` of column `(i, j)` in base units: level units
    /// times `4^L` plus the remainder.
    pub fn amount_base(&self, i: usize, j: usize, k: usize) -> i128 {
        let (v, rem, _) = self.seg(i, j, k);
        levels::join(v, rem, self.consts.level)
    }

    // ---- contents (SUBSTANCES.md section 7) ----

    /// A segment's components as processes and sources see them.
    pub(super) fn lanes_at(&self, ti: usize, ls: usize) -> Lanes {
        let tile = &self.tiles[ti];
        let t2 = self.tile * self.tile;
        let level = self.consts.level;
        let v = if ls < t2 {
            tile.state.v[ls]
        } else {
            tile.state.gv[ls - t2]
        };
        let base_rem = if level > 0 {
            if ls < t2 { tile.rem[ls] } else { tile.grem[ls - t2] }
        } else {
            0
        };
        let units = |a: i32, r: u64| levels::join(a, r, level) as u128;
        match tile.state.class {
            Class::Empty => Lanes::default(),
            Class::Uniform { s, eps } => Lanes {
                lanes: vec![Lane {
                    id: s,
                    units: units(v, base_rem),
                    frac: 0,
                }],
                energy: (u128::from(eps) * units(v, base_rem)) << energy::EPS_SHIFT,
                rems: vec![],
            },
            Class::Heat { s } => {
                let c = &tile.state.comp;
                Lanes {
                    lanes: vec![Lane {
                        id: s,
                        units: units(v, base_rem),
                        frac: 0,
                    }],
                    energy: energy::join(c.eps[ls], v, c.rho[ls], c.erem[ls], level),
                    rems: vec![],
                }
            }
            Class::Mixed => {
                let (ns_t, _) = counts(tile, self.tile);
                let c = &tile.state.comp;
                Lanes {
                    lanes: (0..c.pal.len())
                        .map(|p| Lane {
                            id: c.pal[p],
                            units: units(c.a[p * ns_t + ls], if level > 0 { c.rem[p * ns_t + ls] } else { 0 }),
                            frac: u64::from(c.frac[p * ns_t + ls]),
                        })
                        .collect(),
                    energy: energy::join(c.eps[ls], v, c.rho[ls], c.erem[ls], level),
                    rems: c
                        .prem
                        .iter()
                        .filter(|x| x.0 as usize == ls)
                        .map(|x| (x.1, x.2))
                        .collect(),
                }
            }
        }
    }

    /// The contents of segment `k` of column `(i, j)`.
    pub fn cell(&self, i: usize, j: usize, k: usize) -> Cell {
        let (ti, ls) = self.seg_loc(i, j, k);
        self.lanes_at(ti, ls).cell(&self.table)
    }

    /// The temperature of segment `k` of column `(i, j)` in mK (rounded
    /// down), `None` when it holds no mass.
    pub fn temperature_mk(&self, i: usize, j: usize, k: usize) -> Option<u64> {
        let (ti, ls) = self.seg_loc(i, j, k);
        self.lanes_at(ti, ls).temperature_mk(&self.table)
    }

    /// Tiles in each class: (empty, uniform, heat, mixed).
    pub fn class_counts(&self) -> (usize, usize, usize, usize) {
        let mut n = (0, 0, 0, 0);
        for tile in &self.tiles {
            match tile.state.class {
                Class::Empty => n.0 += 1,
                Class::Uniform { .. } => n.1 += 1,
                Class::Heat { .. } => n.2 += 1,
                Class::Mixed => n.3 += 1,
            }
        }
        n
    }

    /// Bytes of component state the tiles hold beyond the kernel's arrays
    /// (one buffer).
    pub fn component_bytes(&self) -> usize {
        self.tiles
            .iter()
            .map(|tile| {
                let c = &tile.state.comp;
                2 * c.pal.len()
                    + 4 * (c.a.len() + c.frac.len() + c.lr.len() + c.er.len())
                    + 8 * (c.rem.len() + c.eps.len() + c.rho.len())
                    + 16 * c.erem.len()
                    + 16 * c.prem.len()
            })
            .sum()
    }

    /// Pressure head of segment `k` of column `(i, j)` in delta.
    pub fn head(&self, i: usize, j: usize, k: usize) -> i64 {
        let (v, _, s) = self.seg(i, j, k);
        i64::from(kernel::head(s.floor, s.ceil, s.cap, s.k, v))
    }

    /// `ceiling - floor` of a segment, or `OPEN`.
    pub fn cap(&self, i: usize, j: usize, k: usize) -> i64 {
        i64::from(self.seg(i, j, k).2.cap)
    }

    /// Slot stiffness of a segment (0 if open).
    pub fn slot_k(&self, i: usize, j: usize, k: usize) -> i64 {
        i64::from(self.seg(i, j, k).2.k)
    }

    /// Floor of segment `k` of column `(i, j)` in delta.
    pub fn floor(&self, i: usize, j: usize, k: usize) -> i32 {
        self.seg(i, j, k).2.floor
    }

    /// Whether segment `k` of column `(i, j)` is a reservoir: its amount is
    /// prescribed and restored after every step.
    pub fn is_reservoir(&self, i: usize, j: usize, k: usize) -> bool {
        let (ti, r) = self.seg_ref(i, j, k);
        self.tiles[ti].fixed.iter().any(|&(s, _)| s == r)
    }

    /// Whether every link touching a listed segment is at rest: no
    /// velocity, no last flux, and no remainder of volume, of any lane or
    /// of energy. A hand-over that folds the segments back needs it, so no
    /// kinetic energy and no fraction in transit is lost. Visits only the
    /// listed columns and their `-x` and `-y` neighbours.
    pub fn links_at_rest(&self, segments: &[(usize, usize, usize)]) -> bool {
        let listed: HashSet<(usize, usize, usize)> = segments.iter().copied().collect();
        let mut cols: Vec<(usize, usize)> = vec![];
        for &(i, j, _) in segments {
            cols.push((i, j));
            if i > 0 {
                cols.push((i - 1, j));
            }
            if j > 0 {
                cols.push((i, j - 1));
            }
        }
        cols.sort_unstable();
        cols.dedup();
        let mut views = vec![];
        for (i, j) in cols {
            views.clear();
            self.column_links(i, j, &mut views);
            for (v, ll) in &views {
                if (listed.contains(&v.a) || listed.contains(&v.b)) && !self.link_rests(v, *ll) {
                    return false;
                }
            }
        }
        true
    }

    /// Link `v` (tile-local link index `ll`) has no velocity, flux or
    /// remainder in any lane or of energy.
    fn link_rests(&self, v: &LinkView, ll: usize) -> bool {
        if v.c != 0 || v.flux != 0 || v.r != 0 {
            return false;
        }
        let ti = match v.id {
            LinkId::Dense { tile, .. } | LinkId::General { tile, .. } => tile as usize,
        };
        let tile = &self.tiles[ti];
        let (_, nl_t) = counts(tile, self.tile);
        let c = &tile.state.comp;
        let lanes = match tile.state.class {
            Class::Mixed => (0..c.pal.len()).all(|p| c.lr[p * nl_t + ll] == 0),
            _ => true,
        };
        let energy = match tile.state.class {
            Class::Mixed | Class::Heat { .. } => c.er.get(ll).is_none_or(|&x| x == 0),
            _ => true,
        };
        lanes && energy
    }

    /// Every segment as `(i, j, k)`, columns row-major, bottom to top.
    pub fn segment_ids(&self) -> Vec<(usize, usize, usize)> {
        let mut v = vec![];
        for j in 0..self.ny {
            for i in 0..self.nx {
                for k in 0..self.segments(i, j) {
                    v.push((i, j, k));
                }
            }
        }
        v
    }

    pub fn n_segments(&self) -> usize {
        (0..self.ny)
            .map(|j| (0..self.nx).map(|i| self.segments(i, j)).sum::<usize>())
            .sum()
    }

    /// Every link in the canonical order (column `a` row-major, axis, then
    /// segment pairs), which does not depend on the tile size.
    pub fn links(&self) -> Vec<LinkView> {
        let mut v = vec![];
        let mut col = vec![];
        for j in 0..self.ny {
            for i in 0..self.nx {
                col.clear();
                self.column_links(i, j, &mut col);
                v.extend(col.iter().map(|x| x.0));
            }
        }
        v
    }

    /// The links whose minus side is column `(i, j)`, in the canonical
    /// order, each with its tile-local link index.
    fn column_links(&self, i: usize, j: usize, v: &mut Vec<(LinkView, usize)>) {
        let (ti, q) = self.locate(i, j);
        let tile = &self.tiles[ti];
        let t2 = self.tile * self.tile;
        for axis in 0..2u8 {
            let (ii, jj) = if axis == 0 { (i + 1, j) } else { (i, j + 1) };
            if ii >= self.nx || jj >= self.ny {
                continue;
            }
            let (tb, qb) = self.locate(ii, jj);
            if tile.floor[q] != WALL && self.tiles[tb].floor[qb] != WALL {
                let st = &tile.state;
                let ll = if axis == 0 { q } else { t2 + q };
                let (c, r, flux) = if axis == 0 {
                    (st.cx[q], self.link_rem(tile, ll, st.rx[q]), st.fx[q])
                } else {
                    (st.cy[q], self.link_rem(tile, ll, st.ry[q]), st.fy[q])
                };
                v.push((
                    LinkView {
                        id: LinkId::Dense {
                            tile: ti as u32,
                            q: q as u32,
                            axis,
                        },
                        a: (i, j, 0),
                        b: (ii, jj, 0),
                        axis,
                        c,
                        r,
                        flux: flux.into(),
                    },
                    ll,
                ));
            }
            for g in tile.lcol[q] as usize..tile.lcol[q + 1] as usize {
                let l = tile.glink[g];
                if l.axis != axis {
                    continue;
                }
                debug_assert_eq!(l.col as usize, q);
                let ll = 2 * t2 + g;
                v.push((
                    LinkView {
                        id: LinkId::General {
                            tile: ti as u32,
                            index: g as u32,
                        },
                        a: (i, j, l.ka as usize),
                        b: (ii, jj, l.kb as usize),
                        axis,
                        c: tile.state.gc[g],
                        r: self.link_rem(tile, ll, tile.state.gr[g]),
                        flux: tile.state.gf[g].into(),
                    },
                    ll,
                ));
            }
        }
    }

    /// A link's volume remainder (Q30): the kernel's own on a single
    /// substance tile, the liquid lanes' sum on a mixed one (as [`Self::seg`]
    /// sums segment remainders).
    pub(super) fn link_rem(&self, tile: &Tile, ll: usize, own: i32) -> i64 {
        if tile.state.class != Class::Mixed {
            return own.into();
        }
        let (_, nl_t) = counts(tile, self.tile);
        let c = &tile.state.comp;
        (0..c.pal.len())
            .filter(|&p| self.table.get(c.pal[p]).phase == Phase::Liquid)
            .map(|p| i64::from(c.lr[p * nl_t + ll]))
            .sum()
    }

    /// Each lane of segment `k` of column `(i, j)` with its amount in
    /// level units: the palette's lanes on a mixed tile, else the tile's
    /// one substance with the segment's amount. Empty when the segment's
    /// tile holds nothing.
    pub fn segment_lanes(&self, i: usize, j: usize, k: usize) -> Vec<(SubstanceId, i32)> {
        let (ti, ls) = self.seg_loc(i, j, k);
        let tile = &self.tiles[ti];
        let v = self.seg(i, j, k).0;
        match tile.state.class {
            Class::Empty => vec![],
            Class::Uniform { s, .. } | Class::Heat { s } => vec![(s, v)],
            Class::Mixed => {
                let (ns_t, _) = counts(tile, self.tile);
                let c = &tile.state.comp;
                (0..c.pal.len()).map(|p| (c.pal[p], c.a[p * ns_t + ls])).collect()
            }
        }
    }

    /// Each lane's volume remainder (Q30) on link `v`, in the order of
    /// [`Self::segment_lanes`]: the palette's lanes on a mixed tile, else
    /// the kernel's one remainder.
    pub fn link_lanes(&self, v: &LinkView) -> Vec<(SubstanceId, i32)> {
        let t2 = self.tile * self.tile;
        let (ti, ll, own) = match v.id {
            LinkId::Dense { tile, q, axis } => {
                let st = &self.tiles[tile as usize].state;
                let q = q as usize;
                if axis == 0 {
                    (tile as usize, q, st.rx[q])
                } else {
                    (tile as usize, t2 + q, st.ry[q])
                }
            }
            LinkId::General { tile, index } => (
                tile as usize,
                2 * t2 + index as usize,
                self.tiles[tile as usize].state.gr[index as usize],
            ),
        };
        let tile = &self.tiles[ti];
        match tile.state.class {
            Class::Empty => vec![],
            Class::Uniform { s, .. } | Class::Heat { s } => vec![(s, own)],
            Class::Mixed => {
                let (_, nl_t) = counts(tile, self.tile);
                let c = &tile.state.comp;
                (0..c.pal.len()).map(|p| (c.pal[p], c.lr[p * nl_t + ll])).collect()
            }
        }
    }

    pub fn n_links(&self) -> usize {
        self.links().len()
    }

    /// Exact liquid volume in base units: level units times `4^L` plus the
    /// remainders.
    pub fn total(&self) -> i128 {
        let l = 2 * self.consts.level;
        (0..self.tiles.len())
            .map(|ti| {
                let t = &self.tiles[ti];
                let units: i128 = t.state.v.iter().chain(&t.state.gv).map(|&v| i128::from(v)).sum();
                let rems: i128 = if t.state.class == Class::Mixed {
                    let (ns_t, _) = counts(t, self.tile);
                    let c = &t.state.comp;
                    (0..c.pal.len())
                        .filter(|&p| self.table.get(c.pal[p]).phase == Phase::Liquid)
                        .flat_map(|p| c.rem.get(p * ns_t..(p + 1) * ns_t).unwrap_or(&[]))
                        .map(|&r| i128::from(r))
                        .sum()
                } else {
                    t.rem.iter().chain(&t.grem).map(|&r| i128::from(r)).sum()
                };
                (units << l) + rems
            })
            .sum()
    }

    /// A tile's mass and total energy (sensible plus content), in quanta.
    pub(super) fn tile_totals(&self, ti: usize) -> (i128, i128) {
        let tile = &self.tiles[ti];
        let level = self.consts.level;
        let t2 = self.tile * self.tile;
        let (ns_t, _) = counts(tile, self.tile);
        let units = || -> i128 {
            let v: i128 = tile.state.v.iter().chain(&tile.state.gv).map(|&v| i128::from(v)).sum();
            (v << (2 * level)) + tile.rem.iter().chain(&tile.grem).map(|&r| i128::from(r)).sum::<i128>()
        };
        let v_at = |ls: usize| {
            if ls < t2 {
                tile.state.v[ls]
            } else {
                tile.state.gv[ls - t2]
            }
        };
        let c = &tile.state.comp;
        let sensible = || -> i128 {
            (0..ns_t)
                .map(|ls| energy::join(c.eps[ls], v_at(ls), c.rho[ls], c.erem[ls], level) as i128)
                .sum()
        };
        match tile.state.class {
            Class::Empty => (0, 0),
            Class::Uniform { s, eps } => {
                let sub = self.table.get(s);
                let u = units();
                let m = u * i128::from(sub.mass_per_unit);
                (
                    m,
                    ((u * i128::from(eps)) << energy::EPS_SHIFT) + m * i128::from(sub.energy),
                )
            }
            Class::Heat { s } => {
                let sub = self.table.get(s);
                let m = units() * i128::from(sub.mass_per_unit);
                (m, sensible() + m * i128::from(sub.energy))
            }
            Class::Mixed => {
                let (mut m, mut content) = (0i128, 0i128);
                for (p, &id) in c.pal.iter().enumerate() {
                    let sub = self.table.get(id);
                    let a: i128 = c.a[p * ns_t..(p + 1) * ns_t].iter().map(|&x| i128::from(x)).sum();
                    let r: i128 = c
                        .rem
                        .get(p * ns_t..(p + 1) * ns_t)
                        .unwrap_or(&[])
                        .iter()
                        .map(|&x| i128::from(x))
                        .sum();
                    let f: i128 = c.frac[p * ns_t..(p + 1) * ns_t].iter().map(|&x| i128::from(x)).sum();
                    let lm = ((a << (2 * level)) + r) * i128::from(sub.mass_per_unit) + f;
                    m += lm;
                    content += lm * i128::from(sub.energy);
                }
                (m, sensible() + content)
            }
        }
    }

    /// Exact total mass in quanta.
    pub fn mass(&self) -> i128 {
        (0..self.tiles.len()).map(|ti| self.tile_totals(ti).0).sum()
    }

    /// Exact total energy (sensible plus content) in quanta.
    pub fn energy(&self) -> i128 {
        (0..self.tiles.len()).map(|ti| self.tile_totals(ti).1).sum()
    }

    /// The ledger identities: the liquid volume, the mass and the energy
    /// each equal their initial totals plus what boundaries booked (and,
    /// for the volume, what processes converted).
    pub fn ledger_holds(&self) -> bool {
        let l = &self.ledger;
        let (m, e) = (0..self.tiles.len()).fold((0, 0), |(m, e), ti| {
            let (a, b) = self.tile_totals(ti);
            (m + a, e + b)
        });
        self.total() == l.initial + l.boundary + l.converted
            && m == l.mass_initial + l.mass_boundary
            && e == l.energy_initial + l.energy_boundary
    }

    /// The whole state in the canonical order: amounts (segments row-major,
    /// bottom to top), then each link's velocity, remainder and flux.
    pub fn snapshot(&self) -> (Vec<i64>, Vec<i64>, Vec<i64>, Vec<i64>) {
        let amounts = self
            .segment_ids()
            .iter()
            .map(|&(i, j, k)| self.amount(i, j, k))
            .collect();
        let links = self.links();
        (
            amounts,
            links.iter().map(|l| l.c).collect(),
            links.iter().map(|l| l.r).collect(),
            links.iter().map(|l| l.flux).collect(),
        )
    }

    /// FNV-1a over the whole stored state, tile by tile: the class, the
    /// kernel's arrays, the base remainders, and every component array a
    /// class holds (lanes, lane remainders, `eps`, `rho`, `erem`, energy
    /// remainders, process remainders), over the entries in use; then the
    /// ledger. Two sets hash equal exactly when their tiles store the same
    /// integers; the bit-identity gates compare it.
    pub fn state_hash(&self) -> u64 {
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        let mut put = |bytes: &[u8]| {
            for &b in bytes {
                h ^= u64::from(b);
                h = h.wrapping_mul(0x100_0000_01b3);
            }
        };
        let t = self.tile;
        for tile in &self.tiles {
            let st = &tile.state;
            let (ns, nl) = counts(tile, t);
            match st.class {
                Class::Empty => put(&[0]),
                Class::Uniform { s, eps } => {
                    put(&[1]);
                    put(&s.to_le_bytes());
                    put(&eps.to_le_bytes());
                }
                Class::Heat { s } => {
                    put(&[2]);
                    put(&s.to_le_bytes());
                }
                Class::Mixed => put(&[3]),
            }
            for x in st.v.iter().chain(&st.rx).chain(&st.fx).chain(&st.ry).chain(&st.fy) {
                put(&x.to_le_bytes());
            }
            for x in st.gv.iter().chain(&st.gr).chain(&st.gf) {
                put(&x.to_le_bytes());
            }
            for x in st.cx.iter().chain(&st.cy).chain(&st.gc) {
                put(&x.to_le_bytes());
            }
            for x in tile.rem.iter().chain(&tile.grem) {
                put(&x.to_le_bytes());
            }
            let c = &st.comp;
            let energy = |put: &mut dyn FnMut(&[u8])| {
                for i in 0..ns {
                    put(&c.eps[i].to_le_bytes());
                    put(&c.rho[i].to_le_bytes());
                    put(&c.erem[i].to_le_bytes());
                }
                for x in &c.er[..nl] {
                    put(&x.to_le_bytes());
                }
            };
            match st.class {
                Class::Heat { .. } => energy(&mut put),
                Class::Mixed => {
                    let p = c.pal.len();
                    for x in &c.pal {
                        put(&x.to_le_bytes());
                    }
                    for x in &c.a[..p * ns] {
                        put(&x.to_le_bytes());
                    }
                    for x in &c.frac[..p * ns] {
                        put(&x.to_le_bytes());
                    }
                    if self.consts.level > 0 {
                        for x in &c.rem[..p * ns] {
                            put(&x.to_le_bytes());
                        }
                    }
                    for x in &c.lr[..p * nl] {
                        put(&x.to_le_bytes());
                    }
                    energy(&mut put);
                    for &(s, pr, r) in &c.prem {
                        put(&s.to_le_bytes());
                        put(&pr.to_le_bytes());
                        put(&r.to_le_bytes());
                    }
                }
                _ => {}
            }
        }
        let l = &self.ledger;
        for x in [
            l.initial,
            l.boundary,
            l.converted,
            l.mass_initial,
            l.mass_boundary,
            l.energy_initial,
            l.energy_boundary,
        ] {
            put(&x.to_le_bytes());
        }
        put(&self.limited_segments.to_le_bytes());
        put(&self.steps.to_le_bytes());
        h
    }
}
