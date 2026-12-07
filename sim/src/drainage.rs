//! Drainage: a graph from terrain (GRAPH.md section 9).
//!
//! Input: a terrain as an abstract cell complex (cells with a height, an
//! area and neighbours with face widths and centre distances; a plane grid
//! or a cube-sphere face is the same to the builder) and a sea level.
//! Output: the drainage contract as plain data: the sea, lake nodes
//! (one a leaf depression) with their storage relations, reaches along
//! channels, and the links between them (saddles between lakes, each
//! depression's spill, each reach's downstream link).
//!
//! Every value is a pure function of the terrain, so the same terrain gives
//! the same graph on every machine. The incremental update recomputes only
//! what an edit can affect and moves the amounts so the total is unchanged.

use crate::scaled::isqrt;
use crate::storage::{LEVEL_SHIFT, Storage};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap, VecDeque};

/// A spill being gathered: width, the first crossing, its distance, the path.
type Spill = (i64, (u32, u32), i64, Vec<u32>);

/// No cell.
pub const NO: u32 = u32::MAX;
/// A node's key: `kind << 32 | seed cell`.
pub type Key = u64;
pub const SEA: Key = 0;
pub const NO_KEY: Key = u64::MAX;
const LAKE: u64 = 1 << 32;
const REACH: u64 = 2 << 32;

pub fn lake_key(pit: u32) -> Key {
    LAKE | u64::from(pit)
}

pub fn reach_key(head: u32) -> Key {
    REACH | u64::from(head)
}

pub fn is_lake(k: Key) -> bool {
    k != NO_KEY && k >> 32 == 1
}

pub fn is_reach(k: Key) -> bool {
    k != NO_KEY && k >> 32 == 2
}

/// A link's key: from, to, kind (0 saddle, `from < to`; 1 spill; 2 reach).
pub type LinkKey = (Key, Key, u8);
pub const SADDLE: u8 = 0;
pub const SPILL: u8 = 1;
pub const DOWNSTREAM: u8 = 2;

/// A terrain as a cell complex. Heights in delta, areas in units per delta
/// (1/16 m^2), widths and distances in delta.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Terrain {
    pub height: Vec<i32>,
    pub area: Vec<i64>,
    /// Neighbours of cell `c`: `nb[nb_start[c]..nb_start[c + 1]]`.
    pub nb_start: Vec<u32>,
    pub nb: Vec<u32>,
    pub face: Vec<i64>,
    pub dist: Vec<i64>,
    /// Cells where water leaves the domain (a plane's edge, a planet's
    /// ocean seeds).
    pub outlet: Vec<bool>,
}

impl Terrain {
    /// A plane grid of square cells of side `cell` delta, 4 neighbours.
    pub fn grid(
        nx: usize,
        ny: usize,
        cell: i64,
        height: impl Fn(usize, usize) -> i32,
        outlet: impl Fn(usize, usize) -> bool,
    ) -> Self {
        let n = nx * ny;
        let area = i64::try_from((i128::from(cell) * i128::from(cell)) >> 24)
            .unwrap()
            .max(1);
        let mut t = Terrain {
            height: Vec::with_capacity(n),
            area: vec![area; n],
            nb_start: vec![0],
            nb: vec![],
            face: vec![],
            dist: vec![],
            outlet: Vec::with_capacity(n),
        };
        for j in 0..ny {
            for i in 0..nx {
                t.height.push(height(i, j));
                t.outlet.push(outlet(i, j));
                for (di, dj) in [(0i64, -1i64), (-1, 0), (1, 0), (0, 1)] {
                    let (a, b) = (i as i64 + di, j as i64 + dj);
                    if a >= 0 && b >= 0 && (a as usize) < nx && (b as usize) < ny {
                        t.nb.push((b as usize * nx + a as usize) as u32);
                        t.face.push(cell);
                        t.dist.push(cell);
                    }
                }
                t.nb_start.push(t.nb.len() as u32);
            }
        }
        t
    }

    pub fn len(&self) -> usize {
        self.height.len()
    }

    pub fn is_empty(&self) -> bool {
        self.height.is_empty()
    }

    #[inline]
    fn range(&self, c: u32) -> std::ops::Range<usize> {
        self.nb_start[c as usize] as usize..self.nb_start[c as usize + 1] as usize
    }

    /// Face width and distance between neighbours `c` and `n`.
    fn edge(&self, c: u32, n: u32) -> (i64, i64) {
        let i = self.range(c).find(|&i| self.nb[i] == n).expect("not neighbours");
        (self.face[i], self.dist[i])
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DrainageSpec {
    pub sea_level: i32,
    /// Accumulated area (units per delta) at which a cell is a channel.
    pub channel_area: u64,
    /// Longest reach (delta).
    pub reach_length: i64,
    /// Hydraulic geometry: a channel draining `width_area` is `width` delta
    /// wide; width goes as the square root of drained area.
    pub width_area: u64,
    pub width: i64,
    pub manning: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DrainNode {
    /// The node's cells (lake region or reach channel), ascending; empty
    /// for the sea, whose cells are the ones `owner` marks.
    pub cells: Vec<u32>,
    pub storage: Storage,
    pub approach_width: i64,
    /// A reach's downstream cell; a lake's pit.
    pub last: u32,
    /// A reach's length (delta).
    pub length: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DrainLink {
    pub floor: i32,
    pub width: i64,
    pub length: i64,
    pub manning: u32,
    /// Cells from the source's edge to the target's first cell.
    pub path: Vec<u32>,
}

/// What an incremental update did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Update {
    /// Nodes removed (their amounts moved to `added` and `delta`).
    pub removed: Vec<Key>,
    /// Nodes added with their amounts.
    pub added: BTreeMap<Key, i128>,
    /// Amount changes of nodes that stayed.
    pub delta: BTreeMap<Key, i128>,
    /// Cells whose fill level changed.
    pub refilled: usize,
    /// Cells whose derived data was recomputed.
    pub dirty: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Drainage {
    pub spec: DrainageSpec,
    /// Priority-flood fill level of each cell; `i32::MAX` where no outlet
    /// is reachable (a closed basin).
    pub fill: Vec<i32>,
    /// Flow receiver on the filled surface, `NO` at outlets.
    pub parent: Vec<u32>,
    pub acc_cells: Vec<u32>,
    pub acc_area: Vec<u64>,
    /// Leaf depression (its pit) of each depression cell, `NO` otherwise.
    pub leaf: Vec<u32>,
    pub owner: Vec<Key>,
    pub nodes: BTreeMap<Key, DrainNode>,
    pub links: BTreeMap<LinkKey, DrainLink>,
    by_node: BTreeMap<Key, BTreeSet<LinkKey>>,
    by_cell: BTreeMap<u32, BTreeSet<LinkKey>>,
}

impl Drainage {
    // ---------------------------------------------------------------
    // Per-cell predicates.

    pub fn is_sea(&self, t: &Terrain, c: u32) -> bool {
        t.outlet[c as usize] || self.fill[c as usize] <= self.spec.sea_level
    }

    pub fn is_depression(&self, t: &Terrain, c: u32) -> bool {
        !self.is_sea(t, c) && self.fill[c as usize] > t.height[c as usize]
    }

    pub fn is_channel(&self, t: &Terrain, c: u32) -> bool {
        !self.is_sea(t, c) && !self.is_depression(t, c) && self.acc_area[c as usize] >= self.spec.channel_area
    }

    fn channel_children(&self, t: &Terrain, c: u32) -> usize {
        t.range(c)
            .filter(|&i| {
                let n = t.nb[i];
                self.parent[n as usize] == c && self.is_channel(t, n)
            })
            .count()
    }

    fn is_head(&self, t: &Terrain, c: u32) -> bool {
        self.is_channel(t, c) && self.channel_children(t, c) != 1
    }

    fn is_pit(&self, t: &Terrain, c: u32) -> bool {
        self.is_depression(t, c) && self.leaf[c as usize] == c
    }

    /// Steepest descent on the raw heights, ties by index.
    fn receiver(&self, t: &Terrain, c: u32) -> u32 {
        let mut best = (t.height[c as usize], c);
        for i in t.range(c) {
            let n = t.nb[i];
            let k = (t.height[n as usize], n);
            if k < best {
                best = k;
            }
        }
        if best.1 == c { NO } else { best.1 }
    }

    // ---------------------------------------------------------------
    // The full build.

    pub fn build(t: &Terrain, spec: DrainageSpec) -> Self {
        let n = t.len();
        let mut d = Drainage {
            spec,
            fill: flood(t),
            parent: vec![NO; n],
            acc_cells: vec![0; n],
            acc_area: vec![0; n],
            leaf: vec![NO; n],
            owner: vec![NO_KEY; n],
            nodes: BTreeMap::new(),
            links: BTreeMap::new(),
            by_node: BTreeMap::new(),
            by_cell: BTreeMap::new(),
        };
        let all: Vec<u32> = (0..n as u32).collect();
        d.parents_for(t, &all);
        d.acc_for(t, &all);
        let comps = d.leaves_for(t, &all);
        let mut x: BTreeSet<u32> = all.into_iter().collect();
        x.extend(comps);
        d.rebuild(t, &x, &BTreeMap::new(), &BTreeMap::new());
        d
    }

    /// Parents of the cells `s` (and of every cell of a flat any of them
    /// is on). Returns the cells whose parent changed, with the old parent.
    fn parents_for(&mut self, t: &Terrain, s: &[u32]) -> Vec<(u32, u32)> {
        let mut done: BTreeSet<u32> = BTreeSet::new();
        let mut out = Vec::with_capacity(s.len());
        for &c in s {
            if done.contains(&c) {
                continue;
            }
            if !self.on_flat(t, c) {
                let p = self.lower(t, c).unwrap_or(NO);
                if p != self.parent[c as usize] {
                    out.push((c, self.parent[c as usize]));
                }
                self.parent[c as usize] = p;
                done.insert(c);
                continue;
            }
            // A flat: every cell of equal fill connected to `c`, recomputed
            // whole even when `c` has a lower neighbour, because a change of
            // any of its exits changes every distance on it.
            let f = self.fill[c as usize];
            let mut flat = vec![c];
            let mut seen: BTreeSet<u32> = BTreeSet::from([c]);
            let mut i = 0;
            while i < flat.len() {
                let x = flat[i];
                i += 1;
                for k in t.range(x) {
                    let n = t.nb[k];
                    if self.fill[n as usize] == f && seen.insert(n) {
                        flat.push(n);
                    }
                }
            }
            flat.sort_unstable();
            // Distances from the flat's exits (outlets, or cells with a
            // lower neighbour), breadth first.
            let mut dist: BTreeMap<u32, u32> = BTreeMap::new();
            let mut q = VecDeque::new();
            for &x in &flat {
                if t.outlet[x as usize] || self.lower(t, x).is_some() {
                    dist.insert(x, 0);
                    q.push_back(x);
                }
            }
            while let Some(x) = q.pop_front() {
                let dx = dist[&x];
                for k in t.range(x) {
                    let n = t.nb[k];
                    if self.fill[n as usize] == f && !dist.contains_key(&n) {
                        dist.insert(n, dx + 1);
                        q.push_back(n);
                    }
                }
            }
            for &x in &flat {
                let p = match dist.get(&x) {
                    None => NO,
                    Some(0) => self.lower(t, x).unwrap_or(NO),
                    Some(&dx) => t
                        .range(x)
                        .map(|k| t.nb[k])
                        .filter(|n| self.fill[*n as usize] == f && dist.get(n) == Some(&(dx - 1)))
                        .min()
                        .unwrap(),
                };
                if p != self.parent[x as usize] {
                    out.push((x, self.parent[x as usize]));
                }
                self.parent[x as usize] = p;
                done.insert(x);
            }
        }
        out
    }

    /// The lowest neighbour with a lower fill, ties by index.
    fn lower(&self, t: &Terrain, c: u32) -> Option<u32> {
        let f = self.fill[c as usize];
        t.range(c)
            .map(|k| t.nb[k])
            .filter(|&n| self.fill[n as usize] < f)
            .min_by_key(|&n| (self.fill[n as usize], n))
    }

    fn on_flat(&self, t: &Terrain, c: u32) -> bool {
        let f = self.fill[c as usize];
        t.range(c)
            .any(|k| self.fill[t.nb[k] as usize] == f && !t.outlet[t.nb[k] as usize])
    }

    /// Accumulation of the cells `u`, a set closed downstream (every parent
    /// of a cell of `u` whose accumulation can change is in `u`).
    fn acc_for(&mut self, t: &Terrain, u: &[u32]) {
        let inu: BTreeSet<u32> = u.iter().copied().collect();
        let mut indeg: BTreeMap<u32, u32> = BTreeMap::new();
        for &c in u {
            self.acc_cells[c as usize] = 1;
            self.acc_area[c as usize] = t.area[c as usize] as u64;
            indeg.insert(c, 0);
        }
        for &c in u {
            for k in t.range(c) {
                let n = t.nb[k];
                if self.parent[n as usize] == c {
                    if inu.contains(&n) {
                        *indeg.get_mut(&c).unwrap() += 1;
                    } else {
                        self.acc_cells[c as usize] += self.acc_cells[n as usize];
                        self.acc_area[c as usize] += self.acc_area[n as usize];
                    }
                }
            }
        }
        let mut stack: Vec<u32> = u.iter().copied().filter(|c| indeg[c] == 0).collect();
        while let Some(c) = stack.pop() {
            let p = self.parent[c as usize];
            if p != NO && inu.contains(&p) {
                self.acc_cells[p as usize] += self.acc_cells[c as usize];
                self.acc_area[p as usize] += self.acc_area[c as usize];
                let e = indeg.get_mut(&p).unwrap();
                *e -= 1;
                if *e == 0 {
                    stack.push(p);
                }
            }
        }
    }

    /// Leaf labels of every depression component touching `s` (and `NO` for
    /// the cells of `s` that are not depressions). Returns the components'
    /// cells.
    fn leaves_for(&mut self, t: &Terrain, s: &[u32]) -> Vec<u32> {
        let mut seen: BTreeSet<u32> = BTreeSet::new();
        let mut cells = vec![];
        for &c in s {
            if !self.is_depression(t, c) {
                self.leaf[c as usize] = NO;
                continue;
            }
            if seen.contains(&c) {
                continue;
            }
            let mut comp = vec![c];
            seen.insert(c);
            let mut i = 0;
            while i < comp.len() {
                let x = comp[i];
                i += 1;
                for k in t.range(x) {
                    let n = t.nb[k];
                    if self.is_depression(t, n) && seen.insert(n) {
                        comp.push(n);
                    }
                }
            }
            comp.sort_unstable_by_key(|&x| (t.height[x as usize], x));
            for &x in &comp {
                let r = self.receiver(t, x);
                self.leaf[x as usize] = if r == NO { x } else { self.leaf[r as usize] };
            }
            cells.extend(comp);
        }
        cells
    }

    // ---------------------------------------------------------------
    // Nodes.

    /// A lake from its pit: the depression cells draining to it.
    fn gather_lake(&self, t: &Terrain, pit: u32) -> DrainNode {
        let mut cells = vec![pit];
        let mut seen = BTreeSet::from([pit]);
        let mut i = 0;
        while i < cells.len() {
            let x = cells[i];
            i += 1;
            for k in t.range(x) {
                let n = t.nb[k];
                if self.leaf[n as usize] == pit && self.is_depression(t, n) && seen.insert(n) {
                    cells.push(n);
                }
            }
        }
        cells.sort_unstable();
        let storage = Storage::from_cells(cells.iter().map(|&c| (t.height[c as usize], t.area[c as usize])));
        DrainNode {
            cells,
            storage,
            approach_width: 0,
            last: pit,
            length: 0,
        }
    }

    fn step_length(&self, t: &Terrain, c: u32) -> i64 {
        let p = self.parent[c as usize];
        if p == NO { 1 } else { t.edge(c, p).1 }
    }

    /// A reach from its head, walked downstream; returns the next reach's
    /// head when the walk stopped at the length limit.
    fn walk_reach(&self, t: &Terrain, head: u32) -> (DrainNode, Option<u32>) {
        let mut cells = vec![head];
        let mut len = self.step_length(t, head);
        let mut cur = head;
        let mut cont = None;
        loop {
            let p = self.parent[cur as usize];
            if p == NO || !self.is_channel(t, p) || self.channel_children(t, p) != 1 {
                break;
            }
            if len >= self.spec.reach_length {
                cont = Some(p);
                break;
            }
            cells.push(p);
            len += self.step_length(t, p);
            cur = p;
        }
        let last = cur;
        let s = &self.spec;
        let w2 = u128::from(s.width.unsigned_abs()) * u128::from(s.width.unsigned_abs());
        let width =
            (isqrt(w2 * u128::from(self.acc_area[last as usize]) / u128::from(s.width_area.max(1))) as i64).max(1);
        let area = (((i128::from(width) * i128::from(len)) >> 24) as i64).max(1);
        cells.sort_unstable();
        (
            DrainNode {
                cells,
                storage: Storage::prism(t.height[last as usize], area),
                approach_width: width,
                last,
                length: len,
            },
            cont,
        )
    }

    /// The first owned cell downstream of `c` (inclusive), and the path.
    fn target(&self, c: u32, owner: &[Key]) -> (Key, Vec<u32>) {
        let mut path = vec![];
        let mut x = c;
        loop {
            path.push(x);
            if owner[x as usize] != NO_KEY {
                return (owner[x as usize], path);
            }
            x = self.parent[x as usize];
            if x == NO {
                return (NO_KEY, path);
            }
        }
    }

    // ---------------------------------------------------------------
    // Links.

    fn insert_link(&mut self, k: LinkKey, l: DrainLink) {
        for &c in &l.path {
            self.by_cell.entry(c).or_default().insert(k);
        }
        self.by_node.entry(k.0).or_default().insert(k);
        self.by_node.entry(k.1).or_default().insert(k);
        self.links.insert(k, l);
    }

    fn remove_link(&mut self, k: LinkKey) {
        if let Some(l) = self.links.remove(&k) {
            for c in l.path {
                if let Some(s) = self.by_cell.get_mut(&c) {
                    s.remove(&k);
                    if s.is_empty() {
                        self.by_cell.remove(&c);
                    }
                }
            }
            for n in [k.0, k.1] {
                if let Some(s) = self.by_node.get_mut(&n) {
                    s.remove(&k);
                    if s.is_empty() {
                        self.by_node.remove(&n);
                    }
                }
            }
        }
    }

    /// Every link of node `key` as a pure function of the cells: a lake's
    /// saddles and spills, a reach's downstream link.
    fn node_links(&self, t: &Terrain, key: Key) -> Vec<(LinkKey, DrainLink)> {
        let node = &self.nodes[&key];
        let m = self.spec.manning;
        let mut out = vec![];
        if is_lake(key) {
            // Saddles: per other leaf, the lowest pass, the crest's width.
            let mut sad: BTreeMap<Key, (i32, i64, (u32, u32), i64)> = BTreeMap::new();
            // Spills: per target, through cells whose parent leaves the
            // depression.
            let mut spill: BTreeMap<Key, Spill> = BTreeMap::new();
            for &c in &node.cells {
                for k in t.range(c) {
                    let n = t.nb[k];
                    if self.is_depression(t, n) && self.leaf[n as usize] != node.last {
                        let other = lake_key(self.leaf[n as usize]);
                        let pass = t.height[c as usize].max(t.height[n as usize]);
                        let pair = (c.min(n), c.max(n));
                        let e = sad.entry(other).or_insert((pass, 0, pair, t.dist[k]));
                        if pass < e.0 {
                            *e = (pass, 0, pair, t.dist[k]);
                        }
                        if pass == e.0 {
                            e.1 += t.face[k];
                            if pair < e.2 {
                                e.2 = pair;
                                e.3 = t.dist[k];
                            }
                        }
                    }
                }
                let p = self.parent[c as usize];
                if p != NO && !self.is_depression(t, p) {
                    let (tk, path) = self.target(p, &self.owner);
                    if tk == NO_KEY || tk == key {
                        continue;
                    }
                    let (w, dist) = t.edge(c, p);
                    let e = spill.entry(tk).or_insert((0, (c, p), dist, path.clone()));
                    e.0 += w;
                    if (c, p) < e.1 {
                        e.1 = (c, p);
                        e.2 = dist;
                        e.3 = path;
                    }
                }
            }
            for (other, (pass, w, _, dist)) in sad {
                let k = (key.min(other), key.max(other), SADDLE);
                out.push((
                    k,
                    DrainLink {
                        floor: pass,
                        width: w,
                        length: dist,
                        manning: m,
                        path: vec![],
                    },
                ));
            }
            let fill = self.fill[node.last as usize];
            for (tk, (w, _, dist, path)) in spill {
                out.push((
                    (key, tk, SPILL),
                    DrainLink {
                        floor: fill,
                        width: w,
                        length: dist,
                        manning: m,
                        path,
                    },
                ));
            }
        } else if is_reach(key) {
            let p = self.parent[node.last as usize];
            if p != NO {
                let (tk, path) = self.target(p, &self.owner);
                if tk != NO_KEY && tk != key {
                    let half = |l: i64| (l / 2).max(1);
                    let length = match self.nodes.get(&tk) {
                        Some(n) if is_reach(tk) => half(node.length) + half(n.length),
                        _ => half(node.length),
                    };
                    out.push((
                        (key, tk, DOWNSTREAM),
                        DrainLink {
                            floor: t.height[node.last as usize],
                            width: node.approach_width,
                            length,
                            manning: m,
                            path,
                        },
                    ));
                }
            }
        }
        out
    }

    /// Recomputes every link of `key` (and drops its old ones).
    fn relink(&mut self, t: &Terrain, key: Key) {
        let old: Vec<LinkKey> = self
            .by_node
            .get(&key)
            .map(|s| s.iter().copied().filter(|k| k.0 == key || k.2 == SADDLE).collect())
            .unwrap_or_default();
        for k in old {
            self.remove_link(k);
        }
        if !self.nodes.contains_key(&key) {
            return;
        }
        for (k, l) in self.node_links(t, key) {
            if k.2 == SADDLE && self.links.contains_key(&k) {
                continue;
            }
            self.insert_link(k, l);
        }
    }

    // ---------------------------------------------------------------
    // Rebuilding the nodes of a dirty region.

    /// Rebuilds the nodes that cells `x` can affect, moves their amounts
    /// (`amounts`, by key) cell by cell, and relinks. `old_h` holds the
    /// heights the edited cells had.
    fn rebuild(
        &mut self,
        t: &Terrain,
        x: &BTreeSet<u32>,
        old_h: &BTreeMap<u32, i32>,
        amounts: &BTreeMap<Key, i128>,
    ) -> Update {
        let mut affected: BTreeSet<Key> = BTreeSet::new();
        let mut scanned: BTreeSet<u32> = BTreeSet::new();
        let mut seeds: BTreeSet<u32> = BTreeSet::new();
        let mut pending: Vec<u32> = x.iter().copied().collect();
        let mut built: BTreeMap<Key, DrainNode>;
        loop {
            // Scan pending cells: their old owners are affected, their seeds
            // are rebuilt.
            while let Some(c) = pending.pop() {
                if !scanned.insert(c) {
                    continue;
                }
                let o = self.owner[c as usize];
                if o != NO_KEY && o != SEA && affected.insert(o) {
                    pending.extend(self.nodes[&o].cells.iter().copied());
                }
                if self.is_pit(t, c) || self.is_head(t, c) {
                    seeds.insert(c);
                }
            }
            // Build from the seeds; reach walks add continuation heads.
            built = BTreeMap::new();
            let mut work: Vec<u32> = seeds.iter().copied().collect();
            let mut claimed: BTreeSet<u32> = BTreeSet::new();
            while let Some(s) = work.pop() {
                if self.is_pit(t, s) {
                    if let std::collections::btree_map::Entry::Vacant(e) = built.entry(lake_key(s)) {
                        let n = self.gather_lake(t, s);
                        claimed.extend(n.cells.iter().copied());
                        e.insert(n);
                    }
                } else if self.is_channel(t, s)
                    && let std::collections::btree_map::Entry::Vacant(e) = built.entry(reach_key(s))
                {
                    let (n, cont) = self.walk_reach(t, s);
                    claimed.extend(n.cells.iter().copied());
                    e.insert(n);
                    if let Some(h) = cont {
                        work.push(h);
                    }
                }
            }
            // Closure: a built node's cells owned by an unaffected node make
            // that node affected; a scanned channel or depression cell no
            // built node claims belongs to a reach whose head is upstream.
            for n in built.values() {
                for &c in &n.cells {
                    if !scanned.contains(&c) {
                        pending.push(c);
                    }
                }
            }
            for &c in &scanned {
                if claimed.contains(&c) {
                    continue;
                }
                if self.is_channel(t, c) {
                    let mut cur = c;
                    loop {
                        let kids: Vec<u32> = t
                            .range(cur)
                            .map(|k| t.nb[k])
                            .filter(|&n| self.parent[n as usize] == cur && self.is_channel(t, n))
                            .collect();
                        if kids.len() != 1 {
                            break;
                        }
                        cur = kids[0];
                    }
                    if !scanned.contains(&cur) {
                        pending.push(cur);
                    }
                    seeds.insert(cur);
                    // The cells between are in some old reach.
                    let mut y = cur;
                    while y != c {
                        if !scanned.contains(&y) {
                            pending.push(y);
                        }
                        y = self.parent[y as usize];
                    }
                } else if self.is_depression(t, c) {
                    seeds.insert(self.leaf[c as usize]);
                    pending.push(self.leaf[c as usize]);
                }
            }
            if pending.iter().all(|c| scanned.contains(c)) {
                let unclaimed = scanned
                    .iter()
                    .any(|&c| !claimed.contains(&c) && (self.is_channel(t, c) || self.is_depression(t, c)));
                if !unclaimed {
                    break;
                }
            }
        }

        // Parcels: each affected node's water, cell by cell, at its level
        // (old heights for edited cells); the rounding remainder on its seed.
        let h_of = |c: u32| old_h.get(&c).copied().unwrap_or(t.height[c as usize]);
        let mut parcels: BTreeMap<u32, i128> = BTreeMap::new();
        for &k in &affected {
            let v = amounts.get(&k).copied().unwrap_or(0);
            if v == 0 {
                continue;
            }
            let n = &self.nodes[&k];
            if is_lake(k) {
                let eta = i128::from(n.storage.level(v));
                let mut sum = 0;
                for &c in &n.cells {
                    let p = ((eta - (i128::from(h_of(c)) << LEVEL_SHIFT)).max(0) * i128::from(t.area[c as usize]))
                        >> LEVEL_SHIFT;
                    let p = p.min(v - sum);
                    sum += p;
                    *parcels.entry(c).or_default() += p;
                }
                *parcels.entry(n.last).or_default() += v - sum;
            } else {
                *parcels.entry(n.last).or_default() += v;
            }
        }
        // The sea: cells that leave it take their water; cells that join
        // it bring theirs (through the parcels above).
        let sea_old = self.nodes.get(&SEA).cloned();
        let sea_amount = amounts.get(&SEA).copied().unwrap_or(0);
        let sea_eta = sea_old.as_ref().map(|s| i128::from(s.storage.level(sea_amount)));
        let (mut sea_add, mut sea_sub) = (vec![], vec![]);
        let mut sea_leaving = 0i128;
        for &c in &scanned {
            let was = self.owner[c as usize] == SEA;
            let is = self.is_sea(t, c);
            if was && (!is || old_h.contains_key(&c)) {
                sea_sub.push((h_of(c), t.area[c as usize]));
                if !is && let Some(eta) = sea_eta {
                    let p = ((eta - (i128::from(h_of(c)) << LEVEL_SHIFT)).max(0) * i128::from(t.area[c as usize]))
                        >> LEVEL_SHIFT;
                    let p = p.min(sea_amount - sea_leaving);
                    sea_leaving += p;
                    *parcels.entry(c).or_default() += p;
                }
            }
            if is && (!was || old_h.contains_key(&c)) {
                sea_add.push((t.height[c as usize], t.area[c as usize]));
            }
        }

        // Remove the affected nodes; insert the built ones.
        let mut relink: BTreeSet<Key> = BTreeSet::new();
        for &k in &affected {
            let ks: Vec<LinkKey> = self
                .by_node
                .get(&k)
                .map(|s| s.iter().copied().collect())
                .unwrap_or_default();
            for lk in ks {
                relink.insert(lk.0);
                relink.insert(lk.1);
                self.remove_link(lk);
            }
            let n = self.nodes.remove(&k).unwrap();
            for c in n.cells {
                if self.owner[c as usize] == k {
                    self.owner[c as usize] = NO_KEY;
                }
            }
        }
        for &c in &scanned {
            if self.owner[c as usize] == SEA && !self.is_sea(t, c) {
                self.owner[c as usize] = NO_KEY;
            }
            if self.is_sea(t, c) {
                self.owner[c as usize] = SEA;
            }
        }
        if !sea_add.is_empty() || !sea_sub.is_empty() {
            let base = sea_old.map(|s| s.storage).unwrap_or_default();
            let s = base
                .sub(&Storage::from_cells(sea_sub))
                .expect("sea cells leave the sea's relation")
                .add(&Storage::from_cells(sea_add));
            if s.is_empty() {
                self.nodes.remove(&SEA);
            } else {
                self.nodes.insert(
                    SEA,
                    DrainNode {
                        cells: vec![],
                        storage: s,
                        approach_width: 0,
                        last: NO,
                        length: 0,
                    },
                );
            }
            relink.insert(SEA);
        }
        let mut update = Update {
            removed: affected.iter().copied().filter(|k| !built.contains_key(k)).collect(),
            ..Update::default()
        };
        for (k, n) in &built {
            for &c in &n.cells {
                self.owner[c as usize] = *k;
            }
            relink.insert(*k);
        }
        let built_keys: BTreeSet<Key> = built.keys().copied().collect();
        for (k, n) in built {
            self.nodes.insert(k, n);
        }
        // Links whose path crossed a dirty cell.
        for &c in &scanned {
            if let Some(s) = self.by_cell.get(&c) {
                relink.extend(s.iter().map(|k| k.0));
            }
        }
        for k in relink {
            self.relink(t, k);
        }

        // Amounts: each parcel to its cell's new owner, downstream if the
        // cell has none.
        let mut new_amount: BTreeMap<Key, i128> = built_keys.iter().map(|&k| (k, 0)).collect();
        if sea_leaving != 0 {
            *update.delta.entry(SEA).or_default() -= sea_leaving;
        }
        for (c, p) in parcels {
            let (k, _) = self.target(c, &self.owner);
            assert!(k != NO_KEY, "a parcel at cell {c} has nowhere to go");
            if built_keys.contains(&k) {
                *new_amount.get_mut(&k).unwrap() += p;
            } else {
                *update.delta.entry(k).or_default() += p;
            }
        }
        update.delta.retain(|_, v| *v != 0);
        update.added = new_amount;
        update.dirty = scanned.len();
        update
    }

    // ---------------------------------------------------------------
    // The incremental update.

    /// Applies an edit: `t` is the terrain after it, `edited` the cells
    /// whose heights changed with their old heights. Recomputes the fill
    /// where it can change, the derived data where that can change, and the
    /// nodes those cells belong to. `amounts` are the nodes' amounts before
    /// the edit; the update says where they went.
    pub fn update(&mut self, t: &Terrain, edited: &[(u32, i32)], amounts: &BTreeMap<Key, i128>) -> Update {
        let r: Vec<u32> = edited.iter().map(|e| e.0).collect();
        let old_h: BTreeMap<u32, i32> = edited.iter().copied().collect();
        let hi = edited
            .iter()
            .map(|&(c, h)| h.max(t.height[c as usize]))
            .max()
            .unwrap_or(0);
        let changed = self.refill(t, &r, hi);
        let mut delta: BTreeSet<u32> = changed.iter().copied().collect();
        delta.extend(r.iter().copied());
        // Parents near the change.
        let mut p0: BTreeSet<u32> = delta.clone();
        for &c in &delta {
            p0.extend(t.range(c).map(|k| t.nb[k]));
        }
        let p0: Vec<u32> = p0.into_iter().collect();
        let mut pchg: BTreeSet<u32> = delta.clone();
        let mut olds: Vec<u32> = vec![];
        for (c, old) in self.parents_for(t, &p0) {
            pchg.insert(c);
            olds.push(old);
        }
        // Accumulation: downstream of every changed parent, old and new.
        let mut u: BTreeSet<u32> = BTreeSet::new();
        let mut walk: Vec<u32> = pchg.iter().copied().chain(olds).collect();
        while let Some(c) = walk.pop() {
            if c == NO || !u.insert(c) {
                continue;
            }
            walk.push(self.parent[c as usize]);
        }
        let uv: Vec<u32> = u.iter().copied().collect();
        let old_acc: Vec<(u32, u64)> = uv.iter().map(|&c| (c, self.acc_area[c as usize])).collect();
        self.acc_for(t, &uv);
        // Derived data changes only where a receiver or an accumulation
        // changed: a cell on the downstream path whose accumulation is the
        // same keeps its class, its children and its reach's width.
        let mut x: BTreeSet<u32> = pchg.clone();
        x.extend(
            old_acc
                .into_iter()
                .filter(|&(c, a)| self.acc_area[c as usize] != a)
                .map(|(c, _)| c),
        );
        // Leaves of the depressions touching any of it (new and old).
        let xv: Vec<u32> = x.iter().copied().collect();
        let mut touch: Vec<u32> = xv.clone();
        for &c in &xv {
            touch.extend(t.range(c).map(|k| t.nb[k]));
        }
        let comps = self.leaves_for(t, &touch);
        x.extend(comps);
        for &c in &touch {
            if !self.is_depression(t, c) {
                self.leaf[c as usize] = NO;
            }
        }
        let mut upd = self.rebuild(t, &x, &old_h, amounts);
        upd.refilled = changed.len();
        upd
    }

    /// Recomputes the fill where raising or lowering the cells `r` can
    /// change it (section 9); returns the cells whose fill changed.
    fn refill(&mut self, t: &Terrain, r: &[u32], hi: i32) -> Vec<u32> {
        // Cells whose fill may rise: `r`, and the cells draining through
        // `r` on the old filled surface whose fill is at most `hi`.
        let mut inv: BTreeSet<u32> = r.iter().copied().collect();
        let mut q: Vec<u32> = r.to_vec();
        while let Some(c) = q.pop() {
            for k in t.range(c) {
                let n = t.nb[k];
                if self.parent[n as usize] == c && self.fill[n as usize] <= hi && inv.insert(n) {
                    q.push(n);
                }
            }
        }
        let before: BTreeMap<u32, i32> = inv.iter().map(|&c| (c, self.fill[c as usize])).collect();
        let mut changed_low: BTreeMap<u32, i32> = BTreeMap::new();
        for &c in &inv {
            self.fill[c as usize] = i32::MAX;
        }
        let mut heap = BinaryHeap::new();
        for &c in &inv {
            if t.outlet[c as usize] {
                self.fill[c as usize] = t.height[c as usize];
                heap.push(Reverse((self.fill[c as usize], c)));
            }
            for k in t.range(c) {
                let n = t.nb[k];
                if !inv.contains(&n) && self.fill[n as usize] != i32::MAX {
                    heap.push(Reverse((self.fill[n as usize], n)));
                }
            }
        }
        while let Some(Reverse((f, c))) = heap.pop() {
            if f > self.fill[c as usize] {
                continue;
            }
            for k in t.range(c) {
                let m = t.nb[k];
                if inv.contains(&m) {
                    let cand = f.max(t.height[m as usize]);
                    if cand < self.fill[m as usize] {
                        self.fill[m as usize] = cand;
                        heap.push(Reverse((cand, m)));
                    }
                }
            }
        }
        // Lowering: from the refilled cells outward, while it lowers.
        let mut heap: BinaryHeap<Reverse<(i32, u32)>> = inv
            .iter()
            .filter(|&&c| self.fill[c as usize] != i32::MAX)
            .map(|&c| Reverse((self.fill[c as usize], c)))
            .collect();
        while let Some(Reverse((f, c))) = heap.pop() {
            if f > self.fill[c as usize] {
                continue;
            }
            for k in t.range(c) {
                let m = t.nb[k];
                let cand = f.max(t.height[m as usize]);
                if cand < self.fill[m as usize] && !t.outlet[m as usize] {
                    changed_low.entry(m).or_insert(self.fill[m as usize]);
                    self.fill[m as usize] = cand;
                    heap.push(Reverse((cand, m)));
                }
            }
        }
        let mut out: BTreeSet<u32> = BTreeSet::new();
        for (c, f) in before {
            if self.fill[c as usize] != f {
                out.insert(c);
            }
        }
        for (c, f) in changed_low {
            if self.fill[c as usize] != f {
                out.insert(c);
            }
        }
        out.into_iter().collect()
    }

    // ---------------------------------------------------------------
    // Readers.

    /// The depression hierarchy: lakes merged in order of their saddles
    /// (Kruskal), as `(leaf a's root, leaf b's root, merge level)`.
    pub fn hierarchy(&self) -> Vec<(Key, Key, i32)> {
        let mut sad: Vec<(i32, Key, Key)> = self
            .links
            .iter()
            .filter(|(k, _)| k.2 == SADDLE)
            .map(|(k, l)| (l.floor, k.0, k.1))
            .collect();
        sad.sort_unstable();
        let mut root: BTreeMap<Key, Key> = BTreeMap::new();
        fn find(root: &mut BTreeMap<Key, Key>, k: Key) -> Key {
            let p = *root.get(&k).unwrap_or(&k);
            if p == k {
                return k;
            }
            let r = find(root, p);
            root.insert(k, r);
            r
        }
        let mut out = vec![];
        for (f, a, b) in sad {
            let (ra, rb) = (find(&mut root, a), find(&mut root, b));
            if ra != rb {
                let (lo, hi) = (ra.min(rb), ra.max(rb));
                root.insert(hi, lo);
                out.push((lo, hi, f));
            }
        }
        out
    }

    /// The fluid graph of this drainage: one node a drainage node (in key
    /// order, with `amounts` of `fluid`'s fill), one link a drainage link.
    /// The sea is held at its amount when `sea_fixed`.
    pub fn graph(
        &self,
        spec: crate::graph::GraphSpec,
        fluid: &crate::tiles::Fluid,
        amounts: &BTreeMap<Key, i128>,
        sea_fixed: bool,
    ) -> (crate::graph::Graph, Vec<Key>) {
        use crate::graph::{Contents, FULL_OPENING, Graph, Kinematic, LinkSpec, NodeSpec};
        let keys: Vec<Key> = self.nodes.keys().copied().collect();
        let index: BTreeMap<Key, u32> = keys.iter().enumerate().map(|(i, &k)| (k, i as u32)).collect();
        let nodes = keys
            .iter()
            .map(|k| {
                let n = &self.nodes[k];
                NodeSpec {
                    storage: n.storage.clone(),
                    contents: Contents::Fill(amounts.get(k).copied().unwrap_or(0)),
                    approach_width: n.approach_width,
                    kinematic: (*k == SEA && sea_fixed).then_some(Kinematic::Held),
                }
            })
            .collect();
        let links: Vec<LinkSpec> = self
            .links
            .iter()
            .map(|(k, l)| LinkSpec {
                a: index[&k.0],
                b: index[&k.1],
                floor: l.floor,
                ceiling: None,
                width: l.width.max(1),
                length: l.length.max(1),
                manning: l.manning,
                opening: FULL_OPENING,
            })
            .collect();
        (Graph::new(spec, fluid, nodes, &links), keys)
    }
}

/// Priority-flood (Barnes, Lehman and Mulla 2014) from the outlets: each
/// cell's fill is the lowest level at which water from it can reach an
/// outlet, `max(h, min over neighbours)`; `i32::MAX` with no outlet.
pub fn flood(t: &Terrain) -> Vec<i32> {
    let n = t.len();
    let mut fill = vec![i32::MAX; n];
    let mut heap = BinaryHeap::new();
    for (c, f) in fill.iter_mut().enumerate() {
        if t.outlet[c] {
            *f = t.height[c];
            heap.push(Reverse((*f, c as u32)));
        }
    }
    while let Some(Reverse((f, c))) = heap.pop() {
        if f > fill[c as usize] {
            continue;
        }
        for k in t.range(c) {
            let m = t.nb[k];
            let cand = f.max(t.height[m as usize]);
            if cand < fill[m as usize] {
                fill[m as usize] = cand;
                heap.push(Reverse((cand, m)));
            }
        }
    }
    fill
}
