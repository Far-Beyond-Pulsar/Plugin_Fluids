//! The arithmetic of one step over one sheet: 32 x 32 columns and a halo.
//!
//! Depths are integers and velocities are `f32`. A face's flux is an integer
//! number of depth units, taken from one column and given to the other, so
//! whatever the velocities do the amount is exact. The scheme is the staggered
//! shallow-water one: velocities live on faces, depths in cells.
//!
//! Each function reads only what the function before it wrote, so the order in
//! which sheets are visited cannot change the result. `KERNEL.md` derives the
//! scheme and its limits.

use crate::tile::Carried;
use crate::units::{DEPTH_PER_METRE, DEPTH_UNIT, SOLID};

/// Columns along a sheet's side.
pub const N: usize = 32;
/// Cells from one row to the next: the sheet, its halo and the far face.
pub const STRIDE: usize = N + 4;
/// Rows: the sheet, its halo and the far face.
pub const ROWS: usize = N + 3;
/// Cells of an array.
pub const CELLS: usize = STRIDE * ROWS;

/// Metres a second squared, over the plane.
pub const GRAVITY: f64 = 9.81;
/// The share of a column the limiter leaves in it: more than the rounding of
/// four `f32` products can add up to, so no column goes below zero.
const KEEP: f32 = 1.0e-6;
/// The highest head a full column shows above its ceiling, in depth units.
const HEAD_LIMIT: f32 = (1000.0 * DEPTH_PER_METRE) as f32;

pub type Ints = [i32; CELLS];
pub type Floats = [f32; CELLS];

/// The array position of column `(i, j)`; the sheet's own run from 1 to `N`.
#[inline]
pub const fn at(i: usize, j: usize) -> usize {
    j * STRIDE + i
}

/// What a moving sheet holds besides its columns. Face `x[i, j]` lies between
/// columns `i - 1` and `i`, face `y[i, j]` between rows `j - 1` and `j`.
#[derive(Clone)]
pub struct Flow {
    /// The surface, or the head of a full column.
    pub surface: Ints,
    /// Depth as the flow sees it: never more than the step's depth limit.
    pub reach: Floats,
    pub vx: Box<Floats>,
    pub vy: Box<Floats>,
    pub next_vx: Box<Floats>,
    pub next_vy: Box<Floats>,
    /// Depth units through each face in the last step.
    pub qx: Ints,
    pub qy: Ints,
    /// What each column was asked to give this step.
    pub asked: Ints,
    /// The part of it the column can give.
    pub share: Floats,
    /// White water, 0 to 1. For whoever draws it: nothing moves by it.
    pub foam: Box<Floats>,
    pub next_foam: Box<Floats>,
    /// What fell on each column through links since the foam last moved: the
    /// drop times the flux, both in depth units.
    pub landed: Floats,
}

impl Flow {
    pub fn still() -> Box<Self> {
        Box::new(Self {
            surface: [0; CELLS],
            reach: [0.0; CELLS],
            vx: Box::new([0.0; CELLS]),
            vy: Box::new([0.0; CELLS]),
            next_vx: Box::new([0.0; CELLS]),
            next_vy: Box::new([0.0; CELLS]),
            qx: [0; CELLS],
            qy: [0; CELLS],
            asked: [0; CELLS],
            share: [1.0; CELLS],
            foam: Box::new([0.0; CELLS]),
            next_foam: Box::new([0.0; CELLS]),
            landed: [0.0; CELLS],
        })
    }

    /// How much higher the surface of a column stands than before the last
    /// step.
    pub fn rise(&self, cell: usize, top: i32, ceiling: i32) -> i32 {
        top - self.surface[cell].min(ceiling)
    }

    /// [`Self::rise`] and [`Self::velocity`] of every column whose top is not
    /// `dry`.
    pub fn motion(&self, tops: &Ints, ceiling: &Ints, dry: i32, rise: &mut Ints, flow: &mut [[f32; 2]; CELLS]) {
        for j in 1..=N {
            let k = at(1, j);
            let (top, ceiling, surface) = (
                row::<_, N>(tops, k),
                row::<_, N>(ceiling, k),
                row::<_, N>(&self.surface, k),
            );
            let rise = row_mut::<_, N>(rise, k);
            for i in 0..N {
                let risen = top[i].wrapping_sub(surface[i].min(ceiling[i]));
                rise[i] = if top[i] == dry { 0 } else { risen };
            }
            let (left, right) = (row::<_, N>(&self.vx, k), row::<_, N>(&self.vx, k + 1));
            let (near, far) = (row::<_, N>(&self.vy, k), row::<_, N>(&self.vy, k + STRIDE));
            let flow = row_mut::<_, N>(flow, k);
            for i in 0..N {
                let moves = if top[i] == dry { 0.0 } else { 0.5 };
                flow[i] = [moves * (left[i] + right[i]), moves * (near[i] + far[i])];
            }
        }
    }

    /// What a column gives through its four faces in the step.
    pub fn given(&self, cell: usize) -> i32 {
        let (left, right) = (-self.qx[cell], self.qx[cell + 1]);
        let (near, far) = (-self.qy[cell], self.qy[cell + STRIDE]);
        left.max(0) + right.max(0) + near.max(0) + far.max(0)
    }

    /// The flow in a column, in metres a second.
    pub fn velocity(&self, cell: usize) -> [f32; 2] {
        [
            0.5 * (self.vx[cell] + self.vx[cell + 1]),
            0.5 * (self.vy[cell] + self.vy[cell + STRIDE]),
        ]
    }
}

/// A step's constants for one fluid on one grid.
#[derive(Clone, Copy, Debug)]
pub struct Step {
    /// Seconds over metres of cell.
    pub courant: f32,
    /// Velocity gained from a drop of one depth unit.
    pub push: f32,
    /// Deepest flow the step resolves, in depth units. Long waves over deeper
    /// water travel as if it were this deep; levels are unaffected.
    pub reach: f32,
    /// Ground drag: `dt g / chezy^2`, over a depth in depth units.
    pub drag: f32,
    /// Viscous drag: `3 dt nu`, over a depth in depth units squared.
    pub thick: f32,
    /// Extra decay of slow water that nothing drives, per step.
    pub settle: f32,
    /// Below this speed (m/s) the extra decay acts.
    pub settle_below: f32,
    /// How much of its foam a column keeps over [`FOAM_EVERY`] steps.
    pub foam_kept: f32,
    /// The drop, in depth units, from which water lands rather than runs.
    pub fall: f32,
    /// Foam made for each depth unit of flux that falls one, and where flows
    /// meet by a whole cell.
    pub foam_landing: f32,
    pub foam_meeting: f32,
    /// The share of a cell that they meet by over [`FOAM_EVERY`] steps
    /// without making any.
    pub meeting: f32,
}

/// Foam is only looked at, and changes over seconds: it moves once in so many
/// steps, by what the last of them did.
pub const FOAM_EVERY: u32 = 2;
/// The share of its foam that fluid loses in a second.
const FOAM_LOST: f64 = 0.4;
/// Foam made by a cubic metre that lands on a square metre from one metre up:
/// a hand's breadth of water covers its foot white.
const FOAM_LANDING: f64 = 20.0;
/// Cells' widths that falling fluid drops from one column to the next.
pub const FALL: f64 = 1.5;
/// Foam made where the flow into a column would fill it from the sides once,
/// and how many times a second it may without any: a front that breaks and a
/// hydraulic jump make foam, a pond that sways does not.
const FOAM_MEETING: f64 = 1.2;
const MEETING: f64 = 1.5;
/// Less foam than this is none.
const FOAM_LEAST: f32 = 1.0 / 256.0;

impl Step {
    pub fn new(dt: f64, cell: f64, g: f64, chezy: f32, viscosity: f32, settle: f32) -> Self {
        let chezy = f64::from(chezy).max(1.0e-3);
        // A wave crosses half a cell a step at most: g D (dt / cell)^2 = 1/4.
        let reach = 0.25 * cell * cell / (g * dt * dt);
        Self {
            courant: (dt / cell) as f32,
            push: (g * dt / cell * DEPTH_UNIT) as f32,
            reach: (reach * DEPTH_PER_METRE).min(f64::from(1 << 30)) as f32,
            drag: (dt * g / (chezy * chezy) * DEPTH_PER_METRE) as f32,
            thick: (3.0 * dt * f64::from(viscosity) * DEPTH_PER_METRE * DEPTH_PER_METRE) as f32,
            settle: 1.0 / (1.0 + dt as f32 * settle),
            settle_below: 0.15,
            foam_kept: (1.0 - dt * f64::from(FOAM_EVERY) * FOAM_LOST) as f32,
            fall: (FALL * cell * DEPTH_PER_METRE) as f32,
            foam_landing: (FOAM_LANDING * DEPTH_UNIT * DEPTH_UNIT) as f32,
            foam_meeting: FOAM_MEETING as f32,
            meeting: (MEETING * dt * f64::from(FOAM_EVERY)) as f32,
        }
    }

    /// The constants for the faces along each axis of columns that are this
    /// many times as wide.
    pub fn stretched(&self, [x, y]: [f32; 2]) -> [Self; 2] {
        let reach = self.reach * x.min(y).powi(2);
        [x, y].map(|wide| Self {
            courant: self.courant / wide,
            push: self.push / wide,
            reach,
            ..*self
        })
    }

    /// The head a full column of height `room` gains from one unit too many:
    /// the stiffest the step carries (its waves cross half a cell a step).
    fn stiffness(&self, room: f32) -> f32 {
        (self.reach / room).max(1.0)
    }

    /// The surface of a column holding `depth`, or its head when it is full.
    pub fn head(&self, floor: i32, ceiling: i32, depth: i32) -> i32 {
        let room = ceiling.wrapping_sub(floor);
        if floor == SOLID || ceiling == SOLID || depth <= room {
            return floor.saturating_add(depth);
        }
        let extra = depth.wrapping_sub(room) as f32 * self.stiffness(room as f32);
        ceiling.saturating_add(extra.min(HEAD_LIMIT) as i32)
    }

    /// The depth at which a column stands at `head`: [`Self::head`] undone.
    pub fn depth_at(&self, floor: i32, ceiling: i32, head: i32) -> i32 {
        if floor == SOLID || head <= floor {
            return 0;
        }
        if ceiling == SOLID || head <= ceiling {
            return head - floor;
        }
        let room = ceiling - floor;
        room + ((head - ceiling) as f32 / self.stiffness(room as f32)).ceil() as i32
    }

    /// A face's new velocity between two surfaces, without advection. Links
    /// between sheets use it; the rows below are this expression in place.
    pub fn face(&self, gap: Gap, a: i32, b: i32, speed: f32) -> f32 {
        let opening = gap.wet(a.max(b));
        if opening <= 0.0 {
            return 0.0;
        }
        self.brake(speed, speed + self.push * gap.drop(a, b) as f32, opening)
    }

    /// The velocity from `a` to `b` of a face that a wave leaves by, into fluid
    /// that stands at `b` without end: a wave's crest moves with it by its
    /// height times the root of gravity over the depth, and none comes back.
    pub fn away(&self, gap: Gap, a: i32, b: i32) -> f32 {
        let opening = gap.wet(a.max(b)).max(1.0);
        let speed = gap.drop(a, b) as f32 * (self.push / self.courant / opening).sqrt();
        let limit = 0.5 / self.courant;
        speed.clamp(-limit, limit)
    }

    /// Whether every column stands within `most` of `level`, and moves no more
    /// than a wave that high does.
    pub fn is_calm(&self, floor: &Ints, depth: &Ints, flow: &Flow, level: i32, most: i32) -> bool {
        // The height of a wave is what it moves by times this and the root of
        // the depth: [`Self::away`] the other way round.
        let height = self.courant / self.push;
        let most_speed = (most as f32).powi(2) / height;
        (1..=N).all(|j| {
            let k = at(1, j);
            let (floor, depth) = (row::<_, N>(floor, k), row::<_, N>(depth, k));
            let (vx, vy) = (row::<_, N>(&flow.vx, k), row::<_, N>(&flow.vy, k));
            (0..N).fold(true, |calm, i| {
                let off = floor[i].wrapping_add(depth[i]).wrapping_sub(level);
                let speed = (vx[i] * vx[i] + vy[i] * vy[i]) * depth[i] as f32;
                calm & ((depth[i] == 0) | ((off.unsigned_abs() <= most as u32) & (speed <= most_speed)))
            })
        })
    }

    /// The flux of a face, in depth units a step.
    pub fn flux(&self, gap: Gap, a: i32, b: i32, speed: f32) -> i32 {
        let depth = gap.wet(if speed > 0.0 { a } else { b });
        whole(depth.min(self.reach) * speed * self.courant)
    }

    /// The flux a face settles at, in depth units a step, when only drag holds
    /// back a standing drop: what would pass if a shut face opened.
    pub fn steady_flux(&self, gap: Gap, a: i32, b: i32) -> f32 {
        let opening = gap.wet(a.max(b));
        if opening <= 0.0 {
            return 0.0;
        }
        let drop = gap.drop(a, b).unsigned_abs() as f32;
        // `push drop = u (drag u + thick / depth) / depth`, solved for `u`.
        let (square, linear, pull) = (self.drag.max(1.0e-12), self.thick / opening, self.push * drop * opening);
        let speed = 2.0 * pull / (linear + (linear * linear + 4.0 * square * pull).sqrt()).max(f32::MIN_POSITIVE);
        opening.min(self.reach) * (speed * self.courant).min(0.5)
    }

    #[inline(always)]
    fn brake(&self, old: f32, new: f32, depth: f32) -> f32 {
        let depth = depth.max(1.0);
        let slowed = new / (1.0 + (self.drag * old.abs() + self.thick / depth) / depth);
        // Water that is slow and already slowing has nothing driving it.
        let idle = (slowed.abs() <= old.abs()) & (slowed * old > 0.0) & (old.abs() < self.settle_below);
        let settled = if idle { slowed * self.settle } else { slowed };
        let limit = 0.5 / self.courant;
        settled.max(-limit).min(limit)
    }
}

/// `yes` or `no` by a mask. An `if` between two loaded values becomes a choice
/// of address, and the loop around it is then not vectorised.
#[inline(always)]
fn pick(when: bool, yes: i32, no: i32) -> i32 {
    let mask = -i32::from(when);
    (yes & mask) | (no & !mask)
}

/// Rounds a flux toward zero. A plain cast also tests for values an `i32`
/// cannot hold, which doubles the cost of the flux loops.
#[inline(always)]
fn whole(flux: f32) -> i32 {
    debug_assert!(flux.abs() < i32::MAX as f32, "a flux out of range: {flux}");
    // SAFETY: a speed is held to `0.5 / courant` by `max` and `min`, which
    // also turn a NaN into a bound, and a depth to `Step::reach`, itself held
    // to 2^30. So a flux is a number under 2^29, and a share of it is less.
    unsafe { flux.to_int_unchecked() }
}

/// The opening between two neighbouring spans: from the higher floor to the
/// lower ceiling.
#[derive(Clone, Copy, Debug)]
pub struct Gap {
    bed: i32,
    roof: i32,
}

impl Gap {
    pub fn between(floor_a: i32, ceiling_a: i32, floor_b: i32, ceiling_b: i32) -> Self {
        let bed = floor_a.max(floor_b);
        Self {
            bed,
            roof: ceiling_a.min(ceiling_b).max(bed),
        }
    }

    /// How much of the gap a surface fills.
    #[inline(always)]
    fn wet(self, surface: i32) -> f32 {
        surface.clamp(self.bed, self.roof).wrapping_sub(self.bed) as f32
    }

    /// How far the surface `a` stands above `b` over the bed: zero for still
    /// water over any ground.
    #[inline(always)]
    pub fn drop(self, a: i32, b: i32) -> i32 {
        a.max(self.bed).wrapping_sub(b.max(self.bed))
    }
}

/// `len` values of `array` from `start`, as a fixed-size window: one bounds
/// check a row, none in the loop.
#[inline(always)]
fn row<T, const LEN: usize>(array: &[T; CELLS], start: usize) -> &[T; LEN] {
    array[start..start + LEN].try_into().expect("a window of LEN")
}

#[inline(always)]
fn row_mut<T, const LEN: usize>(array: &mut [T; CELLS], start: usize) -> &mut [T; LEN] {
    (&mut array[start..start + LEN]).try_into().expect("a window of LEN")
}

/// Compiles a function twice, for the build's own target and for AVX2, and
/// picks at run time. Neither build fuses multiply and add, so both give the
/// same bits.
macro_rules! vectorised {
    ($(#[$doc:meta])* $vis:vis fn $name:ident($($arg:ident: $ty:ty),* $(,)?) $(-> $out:ty)? $body:block) => {
        $(#[$doc])*
        $vis fn $name($($arg: $ty),*) $(-> $out)? {
            #[inline(always)]
            fn body($($arg: $ty),*) $(-> $out)? $body
            #[cfg(target_arch = "x86_64")]
            {
                #[target_feature(enable = "avx2")]
                fn avx2($($arg: $ty),*) $(-> $out)? { body($($arg),*) }
                if std::arch::is_x86_feature_detected!("avx2") {
                    // SAFETY: the processor has AVX2, checked on the line above.
                    return unsafe { avx2($($arg),*) };
                }
            }
            body($($arg),*)
        }
    };
}

vectorised! {
/// Surfaces and depths of the sheet's own columns. `roofed` says whether any
/// column has a ceiling.
pub fn surfaces(step: &Step, floor: &Ints, ceiling: &Ints, depth: &Ints, roofed: bool, flow: &mut Flow) {
    for j in 1..=N {
        let k = at(1, j);
        let (b, h) = (row::<_, N>(floor, k), row::<_, N>(depth, k));
        let surface = row_mut::<_, N>(&mut flow.surface, k);
        for i in 0..N {
            surface[i] = b[i].wrapping_add(h[i]);
        }
        let reach = row_mut::<_, N>(&mut flow.reach, k);
        for i in 0..N {
            reach[i] = (h[i] as f32).min(step.reach);
        }
        if roofed {
            let top = row::<_, N>(ceiling, k);
            let surface = row_mut::<_, N>(&mut flow.surface, k);
            // Few rows have a full column: look before the slower part.
            let mut full = false;
            for i in 0..N {
                full |= surface[i] > top[i];
            }
            if full {
                for i in 0..N {
                    surface[i] = step.head(b[i], top[i], h[i]);
                }
            }
        }
    }
}
}

/// The share of the last change that a solid's columns look ahead in water as
/// deep as [`Step::reach`]: half would be the most.
const AHEAD: f32 = 0.4;

/// Adds how deep solids stand in the columns to their surfaces.
///
/// A solid stands as deep as the fluid around it, which is the fluid it just
/// pushed away: a step late, that would feed its own waves for ever. So its
/// columns push with the surface they are about to have, a step of the last
/// change ahead. That slows only how fast a column fills and empties, and lets
/// a current through as it is.
///
/// As a viscosity it is `g D dt`. With `a = 8 g D (dt / cell)^2`, the most a
/// wave of two cells turns in a step, squared, the step carries both while
/// `a + 2 a s < 4`, `s` the share of the change it looks ahead. [`Step::reach`]
/// holds `a` to 2, so all of the change would be too much from two thirds of
/// that depth on. `a s` is held to 2 [`AHEAD`] instead.
pub fn raise(step: &Step, sunk: &Ints, flow: &mut Flow) {
    let Flow {
        surface, reach, qx, qy, ..
    } = flow;
    for j in 1..=N {
        for k in at(1, j)..at(1, j) + N {
            if sunk[k] > 0 {
                let filled = qx[k] - qx[k + 1] + qy[k] - qy[k + STRIDE];
                let deep = (reach[k] + sunk[k] as f32).max(1.0);
                let ahead = filled as f32 * (AHEAD * step.reach / deep).min(1.0);
                surface[k] = surface[k].saturating_add(sunk[k] + ahead as i32);
            }
        }
    }
}

vectorised! {
/// New velocities of every face of the sheet, near and far edges included:
/// advection, the push of the surface's slope, drag.
pub fn velocities(steps: &[Step; 2], floor: &Ints, ceiling: &Ints, flow: &mut Flow) {
    let [x, y] = steps;
    let Flow { surface, reach, vx, vy, next_vx, next_vy, qx, qy, .. } = flow;
    for j in 1..=N {
        face_row::<1, STRIDE, { N + 1 }>(x, floor, ceiling, surface, reach, vx, qx, qy, next_vx, at(1, j));
    }
    for j in 1..=N + 1 {
        face_row::<STRIDE, 1, N>(y, floor, ceiling, surface, reach, vy, qy, qx, next_vy, at(1, j));
    }
}
}

/// One row of faces. `BACK` steps to the column behind a face, `SIDE` along it.
#[inline(always)]
#[allow(
    clippy::too_many_arguments,
    reason = "the inputs of one stencil; a struct would only rename them"
)]
fn face_row<const BACK: usize, const SIDE: usize, const LEN: usize>(
    step: &Step,
    floor: &Ints,
    ceiling: &Ints,
    surface: &Ints,
    reach: &Floats,
    speed: &Floats,
    along: &Ints,
    across: &Ints,
    next: &mut Floats,
    k: usize,
) {
    let (ea, eb) = (row::<_, LEN>(surface, k - BACK), row::<_, LEN>(surface, k));
    let (ba, bb) = (row::<_, LEN>(floor, k - BACK), row::<_, LEN>(floor, k));
    let (ca, cb) = (row::<_, LEN>(ceiling, k - BACK), row::<_, LEN>(ceiling, k));
    let (ha, hb) = (row::<_, LEN>(reach, k - BACK), row::<_, LEN>(reach, k));
    let u = row::<_, LEN>(speed, k);
    let (u_back, u_fore) = (row::<_, LEN>(speed, k - BACK), row::<_, LEN>(speed, k + BACK));
    let (u_near, u_far) = (row::<_, LEN>(speed, k - SIDE), row::<_, LEN>(speed, k + SIDE));
    let (q_back, q, q_fore) = (
        row::<_, LEN>(along, k - BACK),
        row::<_, LEN>(along, k),
        row::<_, LEN>(along, k + BACK),
    );
    let (near_a, near_b) = (row::<_, LEN>(across, k - BACK), row::<_, LEN>(across, k));
    let (far_a, far_b) = (row::<_, LEN>(across, k - BACK + SIDE), row::<_, LEN>(across, k + SIDE));
    let out = row_mut::<_, LEN>(next, k);
    for i in 0..LEN {
        let bed = ba[i].max(bb[i]);
        let roof = ca[i].min(cb[i]).max(bed);
        let opening = ea[i].max(eb[i]).max(bed).min(roof).wrapping_sub(bed) as f32;
        // Momentum carried by the last step's fluxes, from upwind. The fluxes
        // are in depth units a step, so `dt / cell` is already in them.
        let depth = (0.5 * (ha[i] + hb[i])).max(1.0);
        let q0 = q[i] as f32;
        let from_back = (0.5 * (q_back[i] as f32 + q0)).max(0.0);
        let from_fore = (0.5 * (q0 + q_fore[i] as f32)).min(0.0);
        let from_near = (0.5 * (near_a[i] as f32 + near_b[i] as f32)).max(0.0);
        let from_far = (0.5 * (far_a[i] as f32 + far_b[i] as f32)).min(0.0);
        let carried = (from_back * (u[i] - u_back[i])
            + from_fore * (u_fore[i] - u[i])
            + from_near * (u[i] - u_near[i])
            + from_far * (u_far[i] - u[i]))
            / depth;
        // The slope against the face's own floor: zero for still water over
        // any ground.
        let drop = ea[i].max(bed).wrapping_sub(eb[i].max(bed)) as f32;
        let speed = step.brake(u[i], u[i] - carried + step.push * drop, opening);
        out[i] = if opening > 0.0 { speed } else { 0.0 };
    }
}

vectorised! {
/// The depth units each face would carry, from the upwind column.
pub fn fluxes(steps: &[Step; 2], floor: &Ints, ceiling: &Ints, flow: &mut Flow) {
    let [x, y] = steps;
    let Flow { surface, next_vx, next_vy, qx, qy, .. } = flow;
    for j in 1..=N {
        flux_row::<1, { N + 1 }>(x, floor, ceiling, surface, next_vx, qx, at(1, j));
    }
    for j in 1..=N + 1 {
        flux_row::<STRIDE, N>(y, floor, ceiling, surface, next_vy, qy, at(1, j));
    }
}
}

#[inline(always)]
fn flux_row<const BACK: usize, const LEN: usize>(
    step: &Step,
    floor: &Ints,
    ceiling: &Ints,
    surface: &Ints,
    speed: &Floats,
    flux: &mut Ints,
    k: usize,
) {
    let (ea, eb) = (row::<_, LEN>(surface, k - BACK), row::<_, LEN>(surface, k));
    let (ba, bb) = (row::<_, LEN>(floor, k - BACK), row::<_, LEN>(floor, k));
    let (ca, cb) = (row::<_, LEN>(ceiling, k - BACK), row::<_, LEN>(ceiling, k));
    let u = row::<_, LEN>(speed, k);
    let out = row_mut::<_, LEN>(flux, k);
    for i in 0..LEN {
        let bed = ba[i].max(bb[i]);
        let roof = ca[i].min(cb[i]).max(bed);
        let depth = pick(u[i] > 0.0, ea[i], eb[i]).max(bed).min(roof).wrapping_sub(bed) as f32;
        out[i] = whole(depth.min(step.reach) * u[i] * step.courant);
    }
}

vectorised! {
/// What the fluxes ask of each column.
pub fn asked(flow: &mut Flow) {
    let Flow { qx, qy, asked, .. } = flow;
    for j in 1..=N {
        let k = at(1, j);
        let (left, right) = (row::<_, N>(qx, k), row::<_, N>(qx, k + 1));
        let (near, far) = (row::<_, N>(qy, k), row::<_, N>(qy, k + STRIDE));
        let out = row_mut::<_, N>(asked, k);
        for i in 0..N {
            out[i] = (-left[i]).max(0) + right[i].max(0) + (-near[i]).max(0) + far[i].max(0);
        }
    }
}
}

vectorised! {
/// The part of what was asked that each column holds.
pub fn shares(depth: &Ints, flow: &mut Flow) {
    let Flow { asked, share, .. } = flow;
    for j in 1..=N {
        let k = at(1, j);
        let (h, ask) = (row::<_, N>(depth, k), row::<_, N>(asked, k));
        let out = row_mut::<_, N>(share, k);
        for i in 0..N {
            out[i] = (h[i] as f32 * (1.0 - KEEP) / (ask[i] as f32).max(1.0)).min(1.0);
        }
    }
}
}

/// A flux cut to its giver's share.
#[inline(always)]
pub fn cut(flux: i32, share_behind: f32, share_ahead: f32) -> i32 {
    let share = f32::from_bits(pick(flux > 0, share_behind.to_bits() as i32, share_ahead.to_bits() as i32) as u32);
    let cut = whole(flux as f32 * share);
    // A full share leaves the integer alone: `f32` would round a large one.
    if share < 1.0 { cut } else { flux }
}

vectorised! {
/// Cuts every flux to what its giver holds.
pub fn limit(flow: &mut Flow) {
    let Flow { qx, qy, share, .. } = flow;
    for j in 1..=N {
        let k = at(1, j);
        let (behind, ahead) = (row::<_, { N + 1 }>(share, k - 1), row::<_, { N + 1 }>(share, k));
        let flux = row_mut::<_, { N + 1 }>(qx, k);
        for i in 0..=N {
            flux[i] = cut(flux[i], behind[i], ahead[i]);
        }
    }
    for j in 1..=N + 1 {
        let k = at(1, j);
        let (behind, ahead) = (row::<_, N>(share, k - STRIDE), row::<_, N>(share, k));
        let flux = row_mut::<_, N>(qy, k);
        for i in 0..N {
            flux[i] = cut(flux[i], behind[i], ahead[i]);
        }
    }
}
}

vectorised! {
/// Moves the fluxes between the columns, and returns the largest one.
pub fn apply(depth: &mut Ints, flow: &mut Flow) -> i32 {
    let Flow { qx, qy, .. } = flow;
    let mut largest = 0;
    for j in 1..=N {
        let k = at(1, j);
        let (left, right) = (row::<_, N>(qx, k), row::<_, N>(qx, k + 1));
        let (near, far) = (row::<_, N>(qy, k), row::<_, N>(qy, k + STRIDE));
        let h = row_mut::<_, N>(depth, k);
        for i in 0..N {
            h[i] += left[i] - right[i] + near[i] - far[i];
        }
        for i in 0..N {
            largest = largest.max(left[i].abs()).max(right[i].abs()).max(near[i].abs()).max(far[i].abs());
        }
    }
    std::mem::swap(&mut flow.vx, &mut flow.next_vx);
    std::mem::swap(&mut flow.vy, &mut flow.next_vy);
    largest
}
}

vectorised! {
/// Splits what each column gives through its four faces among the fluids it
/// holds, in proportion: takes each part from `carried` and adds it to that
/// fluid's `gained`, at the column it goes to. What leaves the tile lands in
/// the halo. Reads the depths from before the step.
///
/// The faces and the fluids take turns, each from what those before left, so
/// that no part is ever more than there is: with `want <= of`, a part between
/// `want - (of - held)` and `min(want, held)` leaves enough for the rest.
pub(crate) fn parts(depth: &Ints, flow: &Flow, carried: &mut [Carried], gained: &mut [Ints]) {
    for j in 1..=N {
        let k = at(1, j);
        let mut any = 0;
        for carried in carried.iter() {
            any = row::<_, N>(&carried.depth, k).iter().fold(any, |any, held| any | held);
        }
        if any == 0 {
            continue;
        }
        let out = |flux: &[i32; N], outward: i32| -> [i32; N] { std::array::from_fn(|i| (outward * flux[i]).max(0)) };
        let faces = [
            (k - 1, out(row(&flow.qx, k), -1)),
            (k + 1, out(row(&flow.qx, k + 1), 1)),
            (k - STRIDE, out(row(&flow.qy, k), -1)),
            (k + STRIDE, out(row(&flow.qy, k + STRIDE), 1)),
        ];
        let mut before = *row::<_, N>(depth, k);
        for (beside, mut want) in faces {
            let mut of = before;
            for i in 0..N {
                before[i] -= want[i];
            }
            for (carried, gained) in carried.iter_mut().zip(gained.iter_mut()) {
                let held = row_mut::<_, N>(&mut carried.depth, k);
                let gained = row_mut::<_, N>(gained, beside);
                for i in 0..N {
                    let share = f64::from(want[i]) * f64::from(held[i]) / f64::from(of[i].max(1));
                    let share = share.max(0.0).min(f64::from(want[i]));
                    // SAFETY: between zero and an `i32`, by the line above.
                    let part = unsafe { share.to_int_unchecked::<i32>() };
                    let part = part.max(want[i] - (of[i] - held[i])).min(want[i]).min(held[i]);
                    want[i] -= part;
                    of[i] -= held[i];
                    held[i] -= part;
                    gained[i] += part;
                }
            }
        }
    }
}
}

vectorised! {
/// Carries the foam along with the flow, lets it fade, and makes more where
/// fluid lands and where flows meet. Reads the surfaces from before the step.
/// Call it every [`FOAM_EVERY`] steps.
pub fn foam(step: &Step, floor: &Ints, depth: &Ints, flow: &mut Flow) {
    let Flow { surface, vx, vy, qx, qy, foam, next_foam, landed, .. } = flow;
    let steps = FOAM_EVERY as f32;
    for j in 1..=N {
        let k = at(1, j);
        let (here, own, bed) = (row::<_, N>(foam, k), row::<_, N>(surface, k), row::<_, N>(floor, k));
        let mut comes = [0.0f32; N];
        let mut brings = [0.0f32; N];
        let mut made = [0.0f32; N];
        // By face: the speed and the flux into the column.
        let mut side = |beside: usize, speed: &[f32; N], flux: &[i32; N], into: f32| {
            let (foam, top, ground) = (
                row::<_, N>(foam, beside),
                row::<_, N>(surface, beside),
                row::<_, N>(floor, beside),
            );
            for i in 0..N {
                // At most half a cell a step.
                let speed = steps * into * speed[i] * step.courant;
                let come = speed.max(0.0);
                comes[i] += come;
                brings[i] += come * (foam[i] - here[i]);
                made[i] += step.foam_meeting * speed;
                let falls = ground[i].wrapping_sub(own[i].max(bed[i])) as f32 > step.fall;
                let drop = top[i].wrapping_sub(own[i]) as f32;
                let lands = steps * (into * flux[i] as f32).max(0.0) * drop * step.foam_landing;
                made[i] += if falls && ground[i] != SOLID { lands } else { 0.0 };
            }
        };
        side(k - 1, row(vx, k), row(qx, k), 1.0);
        side(k + 1, row(vx, k + 1), row(qx, k + 1), -1.0);
        side(k - STRIDE, row(vy, k), row(qy, k), 1.0);
        side(k + STRIDE, row(vy, k + STRIDE), row(qy, k + STRIDE), -1.0);
        let (wet, landed) = (row::<_, N>(depth, k), row_mut::<_, N>(landed, k));
        let out = row_mut::<_, N>(next_foam, k);
        for i in 0..N {
            let old = (here[i] + brings[i] / comes[i].max(1.0)) * step.foam_kept;
            let new = made[i] - step.foam_meeting * step.meeting + landed[i] * step.foam_landing;
            let foam = (old + new.max(0.0)).min(1.0);
            out[i] = if wet[i] > 0 && foam > FOAM_LEAST { foam } else { 0.0 };
            landed[i] = 0.0;
        }
    }
    std::mem::swap(&mut flow.foam, &mut flow.next_foam);
}
}
