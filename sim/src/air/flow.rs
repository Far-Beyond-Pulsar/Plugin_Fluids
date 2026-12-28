//! One step of the air in the bricks that are awake: what drives it, the
//! pressure that keeps it from piling up, and what it carries.
//!
//! The bricks' pockets are laid one after the other, and what joins two is a
//! [`Link`]. Air itself has no account. It is what a pocket holds besides the
//! gases, and it comes and goes through every way out that no brick is
//! behind.

use crate::fluid::{FluidId, Fluids};
use crate::units::AMOUNT_PER_M3;

/// Not a pocket: the air around the bricks.
pub(super) const OUTSIDE: u32 = u32::MAX;

/// Kilograms in a cubic metre of plain air.
pub(super) const AIR: f32 = 1.2;
/// Kelvin of air that nothing warmed.
const OUTDOORS: f32 = 293.0;

/// Two pockets that meet, `b` ahead of `a` along the axis. One of them may be
/// [`OUTSIDE`].
#[derive(Clone, Copy, Debug)]
pub(super) struct Link {
    pub a: u32,
    pub b: u32,
    pub axis: u8,
    /// Square metres they share.
    pub area: f32,
}

/// Rules of the flow.
#[derive(Clone, Copy, Debug)]
pub(super) struct Rules {
    pub dt: f32,
    /// How much of its warmth air loses in a step in the open, and beside a
    /// wall.
    pub cools: [f32; 2],
    /// Square metres a second that still air mixes over, and what a metre a
    /// second adds.
    pub mixes: [f32; 2],
    /// How much a link of its whole area and one of no area slow the flow
    /// through them, as parts of its own pressure.
    pub drag: [f32; 2],
    /// Per second.
    pub settle: f32,
    /// Seconds until open air has the wind's speed.
    pub follows: f32,
}

/// A solve ends when what is left moves less air than this into or out of a
/// pocket, in cubic metres a second, or less than this part of the most it had
/// to move.
const LEFT: f32 = 3.0e-4;
const LEFT_OF: f32 = 2.0e-3;
/// Looks at the pressure a step takes at most.
const MOST_ROUNDS: u32 = 48;
/// Of its volume, how much a pocket gives for a pressure of one. Not much: it
/// is what lets a shut room take gas at all.
const GIVES: f32 = 2.0e-5;
/// The most of a pocket's volume that leaves it in a step.
const MOST_LEAVES: f64 = 0.9;

/// The pockets of a step, laid out flat.
#[derive(Default)]
pub(super) struct Net {
    pub links: Vec<Link>,
    /// Cubic metres of each pocket.
    pub volume: Vec<f32>,
    /// How strongly the ground pulls there, in metres a second squared.
    pub pull: Vec<f32>,
    pub is_open: Vec<bool>,
    /// The wind along its brick's axes, metres a second.
    pub wind: Vec<[f32; 2]>,
    /// The link each pocket has ahead of it and behind it along each axis,
    /// to look one further.
    pub beside: Vec<[u32; 6]>,

    /// Metres a second through each link, ahead.
    pub speed: Vec<f32>,
    pub pressure: Vec<f32>,
    /// Kelvin over the air outside.
    pub warmth: Vec<f32>,
    /// Cubic metres of gas each was given since the last step.
    pub swell: Vec<f32>,
    /// Amount units of each gas.
    pub gases: Vec<(FluidId, Vec<i64>)>,

    /// Units of each gas, by its place in `gases`, that would leave through a
    /// way out with no brick behind it: link, gas, units.
    pub leaving: Vec<(u32, u8, i64)>,
    /// What went over each link in the step, as a part of a pocket that is
    /// full of it: how much there is still going on.
    pub rounds: u32,
    lift: Vec<f32>,
    give: Vec<f32>,
    work: Work,
}

#[derive(Default)]
struct Work {
    left: Vec<f32>,
    way: Vec<f32>,
    along: Vec<f32>,
    scaled: Vec<f32>,
    scale: Vec<f32>,
    slack: Vec<f32>,
    ends: Vec<(u32, u32, f32)>,
    out: Vec<f64>,
    moves: Vec<f64>,
    carried: Vec<f32>,
}

impl Net {
    pub fn len(&self) -> usize {
        self.volume.len()
    }

    /// What of a pocket is this gas, from 0 to 1. More where it was pressed in.
    fn part(&self, gas: usize, pocket: usize) -> f32 {
        (self.gases[gas].1[pocket] as f64 / AMOUNT_PER_M3) as f32 / self.volume[pocket]
    }

    pub fn step(&mut self, rules: &Rules, fluids: &Fluids) {
        self.weigh(fluids);
        self.drive(rules);
        self.press(rules);
        self.carry(rules);
        self.cool(rules);
        self.swell.fill(0.0);
    }

    /// How strongly each pocket is pushed up, in metres a second squared: a
    /// warm one is lighter than the air around it, and one of heavy gas is not.
    fn weigh(&mut self, fluids: &Fluids) {
        self.lift.clear();
        self.lift.resize(self.len(), 0.0);
        for (gas, (fluid, _)) in self.gases.iter().enumerate() {
            let heavier = fluids.get(*fluid).map_or(0.0, |fluid| fluid.density - AIR) / AIR;
            for pocket in 0..self.volume.len() {
                self.lift[pocket] += heavier * self.part(gas, pocket).min(1.0);
            }
        }
        for ((lift, warmth), pull) in self.lift.iter_mut().zip(&self.warmth).zip(&self.pull) {
            let weight = (1.0 + *lift) * OUTDOORS / (OUTDOORS + warmth.max(-100.0));
            *lift = (1.0 - weight) * pull;
        }
    }

    /// What the pull, the wind and the walls do to the speeds.
    fn drive(&mut self, rules: &Rules) {
        self.give.clear();
        for (link, speed) in self.links.iter().zip(&mut self.speed) {
            let ends = [link.a, link.b].map(|end| (end != OUTSIDE).then_some(end as usize));
            let mean = |of: &dyn Fn(usize) -> f32| {
                let [a, b] = ends.map(|end| end.map(of));
                match (a, b) {
                    (Some(a), Some(b)) => 0.5 * (a + b),
                    (one, other) => 0.5 * one.or(other).unwrap_or(0.0),
                }
            };
            let mut driven = *speed;
            if link.axis == 2 {
                driven += rules.dt * mean(&|end| self.lift[end]);
            } else if ends.iter().flatten().all(|&end| self.is_open[end]) {
                let wind = ends
                    .iter()
                    .flatten()
                    .next()
                    .map_or(0.0, |&end| self.wind[end][usize::from(link.axis)]);
                driven += (wind - driven) * (rules.dt / rules.follows).min(1.0);
            }
            let [free, tight] = rules.drag;
            let drag = 0.5 * (free + (tight - free) * (1.0 - link.area)) * driven.abs();
            let give = 1.0 / (1.0 + rules.dt * (drag + rules.settle));
            *speed = driven;
            self.give.push(give);
        }
    }

    /// Finds the pressure under which as much air goes into every pocket as
    /// out of it, and lets it act.
    fn press(&mut self, rules: &Rules) {
        let count = self.len();
        let Self {
            links,
            speed,
            give,
            pressure,
            swell,
            volume,
            work,
            ..
        } = self;
        let Work {
            left,
            way,
            along,
            scaled,
            scale,
            slack,
            ends,
            ..
        } = work;
        // The air outside is one pocket more, whose pressure stays zero.
        for list in [&mut *left, &mut *along, &mut *way, &mut *scaled] {
            list.clear();
            list.resize(count + 1, 0.0);
        }
        pressure.push(0.0);
        slack.clear();
        slack.extend(volume.iter().map(|volume| volume * GIVES));
        scale.clone_from(slack);
        scale.push(0.0);
        ends.clear();
        let place = |end: u32| end.min(count as u32);
        for ((link, give), speed) in links.iter().zip(give.iter()).zip(speed.iter_mut()) {
            let (a, b) = (place(link.a), place(link.b));
            // How strongly a difference of pressure drives the link's air.
            let eased = link.area * give * rules.dt;
            ends.push((a, b, eased));
            *speed *= give;
            let through = *speed * link.area;
            for (end, sign) in [(a, -1.0), (b, 1.0)] {
                left[end as usize] += sign * through;
                scale[end as usize] += eased;
            }
        }
        for ((left, scale), swell) in left.iter_mut().zip(scale.iter_mut()).zip(swell.iter()) {
            *left += swell / rules.dt;
            *scale = 1.0 / *scale;
        }
        (left[count], scale[count]) = (0.0, 0.0);
        let most = left.iter().fold(0.0f32, |most, left| most.max(left.abs()));
        let least = LEFT.max(most * LEFT_OF);
        let apply = |from: &[f32], to: &mut [f32]| {
            for ((to, from), slack) in to.iter_mut().zip(from).zip(slack.iter()) {
                *to = from * slack;
            }
            for &(a, b, eased) in ends.iter() {
                let flow = eased * (from[a as usize] - from[b as usize]);
                to[a as usize] += flow;
                to[b as usize] -= flow;
            }
            to[count] = 0.0;
        };
        // It starts from the last step's.
        apply(pressure, along);
        left.iter_mut()
            .zip(along.iter())
            .for_each(|(left, along)| *left -= along);
        times(left, scale, scaled);
        way.clone_from(scaled);
        let mut worth = dot(left, scaled);
        self.rounds = 0;
        while self.rounds < MOST_ROUNDS && left.iter().any(|left| left.abs() > least) {
            self.rounds += 1;
            apply(way, along);
            let far = (worth / dot(way, along).max(f64::MIN_POSITIVE)) as f32;
            for ((pressure, left), (way, along)) in pressure
                .iter_mut()
                .zip(left.iter_mut())
                .zip(way.iter().zip(along.iter()))
            {
                *pressure += far * way;
                *left -= far * along;
            }
            times(left, scale, scaled);
            let now = dot(left, scaled);
            let more = (now / worth.max(f64::MIN_POSITIVE)) as f32;
            worth = now;
            way.iter_mut()
                .zip(scaled.iter())
                .for_each(|(way, scaled)| *way = scaled + more * *way);
        }
        for (((a, b, _), speed), give) in ends.iter().zip(speed.iter_mut()).zip(give.iter()) {
            *speed += give * rules.dt * (pressure[*a as usize] - pressure[*b as usize]);
        }
        pressure.pop();
    }

    /// Moves the gases and the warmth with the air. A gas moves in whole
    /// units, and no pocket gives more of one than it has.
    fn carry(&mut self, rules: &Rules) {
        self.leaving.clear();
        let mut work = std::mem::take(&mut self.work);
        for gas in 0..self.gases.len() {
            work.carried.clear();
            work.carried
                .extend((0..self.len()).map(|pocket| self.part(gas, pocket)));
            self.moves(rules, &mut work, AMOUNT_PER_M3, |net, pocket| {
                net.gases[gas].1[pocket] as f64
            });
            for (index, (link, units)) in self.links.iter().zip(&work.moves).enumerate() {
                // Down to a whole one, whichever way it goes.
                let units = *units as i64;
                if units == 0 {
                    continue;
                }
                let held = &mut self.gases[gas].1;
                match (link.a, link.b) {
                    (OUTSIDE, _) | (_, OUTSIDE) => self.leaving.push((index as u32, gas as u8, units.abs())),
                    (a, b) => {
                        held[a as usize] -= units;
                        held[b as usize] += units;
                    }
                }
            }
        }
        work.carried.clone_from(&self.warmth);
        self.moves(rules, &mut work, 1.0, |net, pocket| {
            f64::from(net.warmth[pocket].abs() * net.volume[pocket])
        });
        for (link, moved) in self.links.iter().zip(&work.moves) {
            for (end, sign) in [(link.a, -1.0), (link.b, 1.0)] {
                if end != OUTSIDE {
                    self.warmth[end as usize] += sign * *moved as f32 / self.volume[end as usize];
                }
            }
        }
        self.work = work;
    }

    /// How much of what fills `work.carried` goes over each link, `scale` for
    /// a cubic metre that is full of it. `held` is what a pocket has.
    fn moves(&self, rules: &Rules, work: &mut Work, scale: f64, held: impl Fn(&Self, usize) -> f64) {
        let Work {
            carried, moves, out, ..
        } = work;
        out.clear();
        out.resize(self.len(), 0.0);
        moves.clear();
        let at = |end: u32| if end == OUTSIDE { 0.0 } else { carried[end as usize] };
        for (link, speed) in self.links.iter().zip(&self.speed) {
            let (from, to) = if *speed >= 0.0 {
                (link.a, link.b)
            } else {
                (link.b, link.a)
            };
            let (here, there) = (at(from), at(to));
            // What the face holds, between the two: closer to the next pocket
            // where the one before says that it is a slope and not a peak.
            let mut face = here;
            if from != OUTSIDE {
                let ahead = usize::from(*speed >= 0.0);
                let behind = self.beside[from as usize][usize::from(link.axis) * 2 + 1 - ahead];
                let (up, down) = (here - at_or(carried, behind, here), there - here);
                if up * down > 0.0 {
                    let steep = 2.0 * up * down / (up + down);
                    face += 0.5 * steep * (1.0 - speed.abs() * rules.dt).max(0.0);
                }
            }
            let [still, stirred] = rules.mixes;
            let mixed = ((still + stirred * speed.abs()) * rules.dt).min(0.15);
            let flow = f64::from(link.area) * f64::from(face * speed * rules.dt + mixed * (at(link.a) - at(link.b)));
            let moved = flow * scale;
            moves.push(moved);
            let giver = if moved >= 0.0 { link.a } else { link.b };
            if giver != OUTSIDE {
                out[giver as usize] += moved.abs();
            }
        }
        for (pocket, out) in out.iter_mut().enumerate() {
            let most = held(self, pocket).max(0.0) * MOST_LEAVES;
            *out = if *out > most { most / *out } else { 1.0 };
        }
        for (link, moved) in self.links.iter().zip(moves.iter_mut()) {
            let giver = if *moved >= 0.0 { link.a } else { link.b };
            if giver != OUTSIDE {
                *moved *= out[giver as usize];
            }
        }
    }

    fn cool(&mut self, rules: &Rules) {
        for ((warmth, volume), beside) in self.warmth.iter_mut().zip(&self.volume).zip(&self.beside) {
            let ways = beside.iter().filter(|way| **way != NOTHING).count();
            let walled = *volume < 1.0 || ways < 6;
            *warmth *= 1.0 - rules.cools[usize::from(walled)];
        }
    }
}

fn times(a: &[f32], b: &[f32], out: &mut [f32]) {
    out.iter_mut()
        .zip(a.iter().zip(b))
        .for_each(|(out, (a, b))| *out = a * b);
}

/// Eight sums side by side: one alone would wait for itself.
fn dot(a: &[f32], b: &[f32]) -> f64 {
    let mut sums = [0.0f64; 8];
    let (a, b) = (a.chunks(256), b.chunks(256));
    for (a, b) in a.zip(b) {
        let mut near = [0.0f32; 8];
        for (a, b) in a.chunks(8).zip(b.chunks(8)) {
            near.iter_mut()
                .zip(a.iter().zip(b))
                .for_each(|(sum, (a, b))| *sum += a * b);
        }
        sums.iter_mut()
            .zip(near)
            .for_each(|(sum, near)| *sum += f64::from(near));
    }
    sums.iter().sum()
}

/// No pocket and no way out: a wall.
pub(super) const NOTHING: u32 = u32::MAX - 1;

fn at_or(carried: &[f32], pocket: u32, or: f32) -> f32 {
    match pocket {
        NOTHING => or,
        OUTSIDE => 0.0,
        pocket => carried[pocket as usize],
    }
}
