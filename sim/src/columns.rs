//! Columns of segments and the links between them (KERNEL.md section 1).
//!
//! One `Columns` is one level's grid of columns over a plane chart: a set
//! of tiles at one level, as the kernel steps it. Tiles, sleep and the
//! hierarchy are the next step's; the kernel only needs segments and links.

use crate::units::{C_SHIFT, LevelConsts, OPEN};

/// One segment of a column as authored: heights in delta, amount in units.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SegmentSpec {
    pub floor: i32,
    /// `None`: open to the sky.
    pub ceiling: Option<i32>,
    pub amount: i64,
    /// A reservoir: its amount is restored after every step and the
    /// difference booked in the ledger (a fixed-level boundary).
    pub fixed: bool,
}

impl SegmentSpec {
    pub fn open(floor: i32, amount: i64) -> Self {
        Self {
            floor,
            ceiling: None,
            amount,
            fixed: false,
        }
    }
}

/// A grid of columns, row-major (`j * nx + i`), each a list of segments
/// ordered bottom to top, not overlapping.
#[derive(Clone, Debug)]
pub struct GridSpec {
    pub nx: usize,
    pub ny: usize,
    pub columns: Vec<Vec<SegmentSpec>>,
}

/// Exact amount ledger: the total changes only by what boundaries book.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ledger {
    /// Total at construction.
    pub initial: i128,
    /// Net amount reservoirs added (negative: removed).
    pub boundary: i128,
}

/// Index of the neighbour links in `Columns::nb` (KERNEL.md section 2,
/// phase B). For an x-link: `BACK` enters `a` along x, `FWD` leaves `b` along
/// x, `DOWN`/`UP` are the parallel x-links one row down/up, and the four
/// `CROSS_*` are the y-links on `a`'s and `b`'s low and high y faces. A
/// y-link swaps the axes.
pub const BACK: usize = 0;
pub const FWD: usize = 1;
pub const DOWN: usize = 2;
pub const UP: usize = 3;
pub const CROSS_A_LO: usize = 4;
pub const CROSS_A_HI: usize = 5;
pub const CROSS_B_LO: usize = 6;
pub const CROSS_B_HI: usize = 7;

#[derive(Clone, Debug)]
pub struct Columns {
    pub consts: LevelConsts,
    pub nx: usize,
    pub ny: usize,
    /// Segments of column `k` are `col_start[k]..col_start[k + 1]`.
    pub col_start: Vec<u32>,
    pub seg_col: Vec<u32>,
    /// Level units (delta x 4^L).
    pub floor: Vec<i64>,
    pub ceil: Vec<i64>,
    /// `ceil - floor`, or `OPEN`.
    pub cap: Vec<i64>,
    pub slot_k: Vec<i64>,
    pub amount: Vec<i64>,
    /// Reservoirs: (segment, prescribed amount).
    pub fixed: Vec<(u32, i64)>,
    /// Links of segment `s`: `seg_link[seg_link_start[s]..seg_link_start[s + 1]]`,
    /// each `link << 1 | side` with side 1 when `s` is the link's `b`.
    pub seg_link_start: Vec<u32>,
    pub seg_link: Vec<u32>,
    /// Links. Index `n_links` is the sentinel "no link": zero velocity and flux.
    pub n_links: usize,
    pub link_a: Vec<u32>,
    pub link_b: Vec<u32>,
    /// 0: x, 1: y.
    pub link_axis: Vec<u8>,
    pub zf: Vec<i64>,
    pub zc: Vec<i64>,
    pub nb: Vec<[u32; 8]>,
    /// Courant velocity, Q60 (length `n_links + 1`).
    pub c: Vec<i64>,
    /// Flux remainder, Q60.
    pub r: Vec<i64>,
    /// Last step's flux, amount a step, positive from `a` to `b` (length
    /// `n_links + 1`).
    pub flux: Vec<i64>,
    pub ledger: Ledger,
    pub steps: u64,
    /// Segment-steps on which the outflow limiter scaled a segment's fluxes.
    pub limited_segments: u64,
    pub(crate) scratch: Scratch,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Scratch {
    pub head: Vec<i64>,
    /// Phase A: (amount in transit, head in transit), Q60.
    pub transit: Vec<(i128, i128)>,
    /// Phase B: (velocity, remainder) per link.
    pub mom: Vec<(i64, i64)>,
    /// Phase C: (raw flux, remainder).
    pub raw: Vec<(i64, i64)>,
    pub out: Vec<i128>,
    /// Phase D2: (flux, remainder).
    pub lim: Vec<(i64, i64)>,
    pub amount_new: Vec<i64>,
}

impl Columns {
    pub fn new(spec: &GridSpec, consts: LevelConsts) -> Self {
        assert_eq!(spec.columns.len(), spec.nx * spec.ny);
        let (nx, ny) = (spec.nx, spec.ny);
        let mut col_start = vec![0u32];
        let (mut seg_col, mut floor, mut ceil, mut cap, mut slot_k, mut amount, mut fixed) =
            (vec![], vec![], vec![], vec![], vec![], vec![], vec![]);
        for (k, col) in spec.columns.iter().enumerate() {
            let mut top = i64::MIN;
            for s in col {
                let f = consts.height(s.floor);
                let c = s.ceiling.map_or(OPEN, |c| consts.height(c));
                assert!(f >= top && c > f, "column {k}: segments must be ordered and non-empty");
                assert!(s.amount >= 0);
                top = c;
                let id = floor.len() as u32;
                seg_col.push(k as u32);
                floor.push(f);
                ceil.push(c);
                cap.push(if c == OPEN { OPEN } else { c - f });
                slot_k.push(if c == OPEN { 0 } else { consts.slot_k(c - f) });
                amount.push(s.amount);
                if s.fixed {
                    fixed.push((id, s.amount));
                }
            }
            col_start.push(floor.len() as u32);
        }
        let n_segs = floor.len();

        // Links wherever two adjacent columns' segments overlap.
        let (mut link_a, mut link_b, mut link_axis, mut zf, mut zc) = (vec![], vec![], vec![], vec![], vec![]);
        // Per segment: links on its -x, +x, -y, +y faces.
        let mut faces: Vec<[Vec<u32>; 4]> = vec![Default::default(); n_segs];
        for j in 0..ny {
            for i in 0..nx {
                for (axis, (ii, jj)) in [(0u8, (i + 1, j)), (1u8, (i, j + 1))] {
                    if ii >= nx || jj >= ny {
                        continue;
                    }
                    let (ka, kb) = (j * nx + i, jj * nx + ii);
                    for sa in col_start[ka]..col_start[ka + 1] {
                        for sb in col_start[kb]..col_start[kb + 1] {
                            let (sa, sb) = (sa as usize, sb as usize);
                            let lo = floor[sa].max(floor[sb]);
                            let hi = ceil[sa].min(ceil[sb]);
                            if hi > lo {
                                let id = link_a.len() as u32;
                                link_a.push(sa as u32);
                                link_b.push(sb as u32);
                                link_axis.push(axis);
                                zf.push(lo);
                                zc.push(hi);
                                faces[sa][2 * axis as usize + 1].push(id);
                                faces[sb][2 * axis as usize].push(id);
                            }
                        }
                    }
                }
            }
        }
        let n_links = link_a.len();
        let none = n_links as u32;
        let overlap = |l: u32, lo: i64, hi: i64| -> i64 {
            let l = l as usize;
            zc[l].min(hi) - zf[l].max(lo)
        };
        // The candidate whose opening overlaps [lo, hi) most; ties to the
        // lowest index; none without a positive overlap.
        let best = |cands: &mut dyn Iterator<Item = u32>, lo: i64, hi: i64| -> u32 {
            let mut pick = none;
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
        let mut nb = Vec::with_capacity(n_links);
        for l in 0..n_links {
            let (a, b) = (link_a[l] as usize, link_b[l] as usize);
            let axis = link_axis[l] as usize;
            let cross = 1 - axis;
            let (lo, hi) = (zf[l], zc[l]);
            let mut n = [none; 8];
            n[BACK] = best(&mut faces[a][2 * axis].iter().copied(), lo, hi);
            n[FWD] = best(&mut faces[b][2 * axis + 1].iter().copied(), lo, hi);
            n[CROSS_A_LO] = best(&mut faces[a][2 * cross].iter().copied(), lo, hi);
            n[CROSS_A_HI] = best(&mut faces[a][2 * cross + 1].iter().copied(), lo, hi);
            n[CROSS_B_LO] = best(&mut faces[b][2 * cross].iter().copied(), lo, hi);
            n[CROSS_B_HI] = best(&mut faces[b][2 * cross + 1].iter().copied(), lo, hi);
            // Parallel links one row down/up: links of the same axis leaving
            // segments of the column next to `a` across the cross axis.
            let ka = seg_col[a] as usize;
            let (ia, ja) = (ka % nx, ka / nx);
            for (slot, step) in [(DOWN, -1i64), (UP, 1)] {
                let (ni, nj) = if axis == 0 {
                    (ia as i64, ja as i64 + step)
                } else {
                    (ia as i64 + step, ja as i64)
                };
                if ni < 0 || nj < 0 || ni >= nx as i64 || nj >= ny as i64 {
                    continue;
                }
                let kn = nj as usize * nx + ni as usize;
                let mut cands =
                    (col_start[kn]..col_start[kn + 1]).flat_map(|s| faces[s as usize][2 * axis + 1].iter().copied());
                n[slot] = best(&mut cands, lo, hi);
            }
            nb.push(n);
        }

        let mut seg_link_start = vec![0u32];
        let mut seg_link = vec![];
        for f in &faces {
            for (side, ls) in f.iter().enumerate() {
                // faces[.][even] are links where the segment is `b`.
                let is_b = (side % 2 == 0) as u32;
                for &l in ls {
                    seg_link.push(l << 1 | is_b);
                }
            }
            seg_link_start.push(seg_link.len() as u32);
        }

        let initial = amount.iter().map(|&v| i128::from(v)).sum();
        let scratch = Scratch {
            head: vec![0; n_segs],
            transit: vec![(0, 0); n_segs],
            mom: vec![(0, 0); n_links],
            raw: vec![(0, 0); n_links],
            out: vec![0; n_segs],
            lim: vec![(0, 0); n_links],
            amount_new: vec![0; n_segs],
        };
        Self {
            consts,
            nx,
            ny,
            col_start,
            seg_col,
            floor,
            ceil,
            cap,
            slot_k,
            amount,
            fixed,
            seg_link_start,
            seg_link,
            n_links,
            link_a,
            link_b,
            link_axis,
            zf,
            zc,
            nb,
            c: vec![0; n_links + 1],
            r: vec![0; n_links + 1],
            flux: vec![0; n_links + 1],
            ledger: Ledger { initial, boundary: 0 },
            steps: 0,
            limited_segments: 0,
            scratch,
        }
    }

    pub fn n_segments(&self) -> usize {
        self.floor.len()
    }

    /// Exact total amount.
    pub fn total(&self) -> i128 {
        self.amount.iter().map(|&v| i128::from(v)).sum()
    }

    /// The ledger identity: the total equals the initial total plus what
    /// boundaries booked.
    pub fn ledger_holds(&self) -> bool {
        self.total() == self.ledger.initial + self.ledger.boundary
    }

    /// Pressure head of segment `s` in level units (KERNEL.md, phase A).
    pub fn head(&self, s: usize) -> i64 {
        crate::kernel::head(self.floor[s], self.ceil[s], self.cap[s], self.slot_k[s], self.amount[s])
    }

    /// The first segment of column (i, j).
    pub fn segment(&self, i: usize, j: usize, k: usize) -> usize {
        let col = j * self.nx + i;
        let s = self.col_start[col] as usize + k;
        assert!(s < self.col_start[col + 1] as usize);
        s
    }

    /// Courant number 1 in Q60, for readers converting `c`.
    pub const C_ONE: i64 = 1 << C_SHIFT;
}
