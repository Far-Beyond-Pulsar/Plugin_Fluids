//! Fire: a fluid that burns and the air over it become smoke and heat.
//!
//! A fire is at a square metre of a liquid's surface, or in a cubic metre of
//! a gas. It takes fuel, makes the gas its fluid says ([`Burning`]), warm,
//! and goes over to what burns beside it. The air does the rest: warm smoke
//! rises, fresh air comes in under it, and where none does the smoke puts the
//! fire out.
//!
//! What burnt and what came of it are both in the [`Ledger`], so the accounts
//! stay exact though one fluid became another.
//!
//! [`Ledger`]: super::Ledger

use std::collections::BTreeMap;

use super::World;
use super::moves::Place;
use crate::air::{BRICK_CELLS, BrickKey};
use crate::contents::Contents;
use crate::fluid::{Burning, FluidId};
use crate::grid::{Cell, Land, Spot};
use crate::terrain::Terrain;
use crate::tile::TileKey;
use crate::units::{AMOUNT_PER_M3, Amount};

/// The part of the air that is something else where a fire has nothing left
/// to breathe.
const CHOKES: f32 = 0.35;
/// How fast a fire grows to its full size where there is air, and dies where
/// there is none or nothing to burn, a second.
const GROWS: f32 = 0.5;
const DIES: f32 = 1.0;
/// Depth units of its square a fire takes at once, at least.
const LEAST: i64 = 4;

/// A cubic metre of the world, by its corner in metres.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FirePlace {
    pub land: Land,
    pub at: [i32; 3],
}

impl FirePlace {
    fn holding(spot: Spot) -> Self {
        Self {
            land: spot.land,
            at: spot.at.map(|along| along.floor() as i32),
        }
    }

    /// The brick of air it is in.
    pub(crate) fn brick(self) -> BrickKey {
        let side = BRICK_CELLS as i32;
        let [x, y, floor] = self.at.map(|corner| corner.div_euclid(side));
        BrickKey {
            square: TileKey { land: self.land, x, y },
            floor,
        }
    }

    pub fn middle(self) -> Spot {
        Spot {
            land: self.land,
            at: self.at.map(|corner| f64::from(corner) + 0.5),
        }
    }
}

/// A fire of a world.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fire {
    /// What burns.
    pub fuel: FluidId,
    /// From 0 to 1, how much of its square burns.
    pub strength: f32,
    /// Metres: the surface it burns on, or the middle of the gas.
    pub height: f64,
    /// Amount units of fuel due and not burnt yet.
    owed: f64,
    /// The part of what is there that is fuel, when it was last looked at.
    share: f64,
    /// How far on its way to the places beside it, up to 1.
    reach: f32,
}

impl Fire {
    /// One as it is kept, its strength in steps of a 255th: how it goes on it
    /// finds out.
    pub(crate) fn kept(fuel: FluidId, height: f64, strength: f32) -> Self {
        Self {
            fuel,
            strength: (strength.clamp(0.0, 1.0) * 255.0).round() / 255.0,
            height,
            owed: 0.0,
            share: 1.0,
            reach: 0.0,
        }
    }
}

#[derive(Default)]
pub(super) struct Fires {
    pub burning: BTreeMap<FirePlace, Fire>,
}

impl World {
    /// Lights what burns within `radius` of a point. Whether anything did.
    pub fn ignite(&mut self, at: impl Into<Spot>, radius: f64, terrain: &dyn Terrain) -> bool {
        let spot: Spot = at.into();
        let steps = radius.clamp(0.0, 32.0).floor() as i32;
        let mut lit = false;
        for y in -steps..=steps {
            for x in -steps..=steps {
                if f64::from(x * x + y * y) <= radius * radius || (x, y) == (0, 0) {
                    let [a, b, height] = spot.at;
                    let at = [a + f64::from(x), b + f64::from(y), height];
                    lit |= self.light(Spot { at, ..spot }, terrain);
                }
            }
        }
        lit
    }

    /// Puts out every fire within `radius` of a point.
    pub fn put_out(&mut self, at: impl Into<Spot>, radius: f64) {
        let spot: Spot = at.into();
        self.fires.burning.retain(|place, fire| {
            let [x, y, _] = place.middle().at;
            let off = [x - spot.at[0], y - spot.at[1], fire.height - spot.at[2]];
            place.land != spot.land || off.iter().map(|off| off * off).sum::<f64>() > radius.max(0.71).powi(2)
        });
    }

    /// Every fire and where it is.
    pub fn fires(&self) -> impl Iterator<Item = (FirePlace, &Fire)> {
        self.fires.burning.iter().map(|(place, fire)| (*place, fire))
    }

    /// Lights the square metre a point is over, or the gas it is in.
    fn light(&mut self, spot: Spot, terrain: &dyn Terrain) -> bool {
        let Some((place, fire)) = self.fuel_at(spot, terrain) else {
            return false;
        };
        self.fires.burning.entry(place).or_insert(fire);
        true
    }

    /// The fire there would be at a point, if anything burns there.
    fn fuel_at(&mut self, spot: Spot, terrain: &dyn Terrain) -> Option<(FirePlace, Fire)> {
        let new = |fuel, height, share| Fire {
            share,
            ..Fire::kept(fuel, height, 0.1)
        };
        let place = FirePlace::holding(spot);
        // On a ball the metres past a face's side are another face's.
        let cell = self.settings.cell.metres();
        let column = [spot.at[0], spot.at[1]].map(|along| (along / cell).floor() as i32);
        let [x, y] = column;
        self.grid
            .column(Cell { land: spot.land, x, y })
            .filter(|own| own.land == spot.land)?;
        if let Some(sample) = self.air_at(spot) {
            let burns = |(fluid, part): &&(FluidId, f32)| *part > 0.02 && self.burning(*fluid).is_some();
            if let Some(&(fuel, part)) = sample.parts.iter().find(burns) {
                return Some((place, new(fuel, place.middle().at[2], f64::from(part))));
            }
        }
        // It lies on the ground, or on something that does.
        let sample = self.sample(spot)?;
        if !(-1.0..=1.5).contains(&-sample.under) {
            return None;
        }
        let middle = place.middle().at;
        let at = Spot {
            at: [middle[0], middle[1], sample.surface],
            ..spot
        };
        // What is in it shows when some of it is taken, and put back.
        let look = Amount(LEAST * 4 * self.limits.amount_per_depth);
        let here = Place { at, radius: 0.6 };
        let mixture = self.take_at(here, look, terrain);
        let total = mixture.total();
        let fuel = mixture.parts().find(|(fluid, _)| self.burning(*fluid).is_some());
        self.put_back(here, mixture, terrain);
        let (fuel, amount) = fuel?;
        let share = amount.0 as f64 / total.0 as f64;
        (share > 0.05).then(|| (FirePlace::holding(at), new(fuel, sample.surface, share)))
    }

    fn burning(&self, fluid: FluidId) -> Option<&Burning> {
        self.fluids.get(fluid)?.burns.as_ref()
    }

    fn put_back(&mut self, place: Place, contents: Contents, terrain: &dyn Terrain) {
        if contents.is_empty() {
            return;
        }
        let lost = self.give_at(place, contents, terrain);
        self.ledger.buried.add_all(&lost);
    }

    /// Burns for `dt` seconds.
    pub(super) fn burn(&mut self, dt: f32, terrain: &dyn Terrain) {
        if self.fires.burning.is_empty() {
            return;
        }
        let mut lights = Vec::new();
        for (place, mut fire) in std::mem::take(&mut self.fires.burning) {
            let Some(burning) = self.burning(fire.fuel).cloned() else {
                continue;
            };
            let is_gas = self.fluids.is_gas(fire.fuel);
            let [x, y, _] = place.middle().at;
            let over = |height: f64| Spot {
                land: place.land,
                at: [x, y, height],
            };
            // It breathes the air it is in, over a surface.
            let air = self.air_at(over(fire.height + if is_gas { 0.0 } else { 0.3 }));
            let parts = air.map(|air| air.parts).unwrap_or_default();
            let part_of = |fluid| {
                parts
                    .iter()
                    .find(|(own, _)| *own == fluid)
                    .map_or(0.0, |(_, part)| *part)
            };
            let other: f32 =
                parts.iter().map(|(_, part)| part).sum::<f32>() - if is_gas { part_of(fire.fuel) } else { 0.0 };
            let breath = (1.0 - other / CHOKES).clamp(0.0, 1.0);
            let lives = breath > 0.05 && fire.share > 0.02;
            fire.strength =
                (fire.strength + if lives { GROWS } else { -DIES } * dt * if is_gas { 6.0 } else { 1.0 }).min(1.0);
            // A gas is gone sooner than its flame gets to the next metre.
            let passes = is_gas && fire.reach < 1.0;
            fire.strength = fire.strength.max(if passes { 0.0 } else { -1.0 });
            if fire.strength <= 0.0 && !passes {
                continue;
            }
            let burns = f64::from(burning.rate * fire.strength * breath * dt) * AMOUNT_PER_M3;
            if is_gas {
                let part = part_of(fire.fuel);
                fire.share = f64::from(part);
                // No more than there is air for.
                let most = f64::from(part.min((1.0 - part - other).max(0.0) * 0.1)) * AMOUNT_PER_M3;
                let amount = Amount(burns.min(most) as i64);
                let taken = self.air.take(over(fire.height), 0.0, Some(fire.fuel), amount);
                self.turn(&taken, fire.fuel, &burning, over(fire.height), terrain);
            } else {
                fire.owed += burns;
                let columns = (1.0 / self.settings.cell.metres()).powi(2).max(1.0) as i64;
                let least = LEAST * columns * self.limits.amount_per_depth;
                if fire.owed >= least as f64 {
                    let here = Place {
                        at: over(fire.height),
                        radius: 0.6,
                    };
                    let scoop = Amount((fire.owed / fire.share.max(0.05)) as i64);
                    let mut taken = self.take_at(here, scoop, terrain);
                    let (all, fuel) = (taken.total(), taken.amount(fire.fuel));
                    fire.share = if all.is_zero() {
                        0.0
                    } else {
                        fuel.0 as f64 / all.0 as f64
                    };
                    taken.add(fire.fuel, -fuel);
                    self.put_back(here, taken, terrain);
                    self.turn(
                        &Contents::of(fire.fuel, fuel),
                        fire.fuel,
                        &burning,
                        over(fire.height + 0.5),
                        terrain,
                    );
                    fire.owed = (fire.owed - fuel.0 as f64).clamp(0.0, least as f64);
                    if let Some(sample) = self.sample(over(fire.height + 0.2)) {
                        fire.height = sample.surface;
                    }
                }
            }
            let was = fire.reach;
            fire.reach += burning.spreads * dt * if is_gas { 1.0 } else { fire.strength * breath };
            if was < 1.0 && fire.reach >= 1.0 {
                // A pool may have run on to where there was nothing before.
                fire.reach = if is_gas { 1.0 } else { 0.0 };
                let ways: &[[i32; 3]] = match is_gas {
                    true => &[[1, 0, 0], [-1, 0, 0], [0, 1, 0], [0, -1, 0], [0, 0, 1], [0, 0, -1]],
                    false => &[[1, 0, 0], [-1, 0, 0], [0, 1, 0], [0, -1, 0]],
                };
                for way in ways {
                    let [dx, dy, dz] = way.map(f64::from);
                    let z = fire.height + if is_gas { dz } else { 0.2 };
                    lights.push(self.spot_beside(over(z), [dx, dy]));
                }
            }
            let at = FirePlace::holding(over(fire.height));
            self.fires.burning.entry(at).or_insert(fire);
        }
        for spot in lights.into_iter().flatten() {
            if !self.fires.burning.contains_key(&FirePlace::holding(spot)) {
                self.light(spot, terrain);
            }
        }
        self.note_air();
    }

    /// A spot some metres beside another, over a face's side too.
    fn spot_beside(&self, spot: Spot, [dx, dy]: [f64; 2]) -> Option<Spot> {
        let at = [spot.at[0] + dx, spot.at[1] + dy, spot.at[2]];
        let Some(ball) = self.grid.ball(spot.land) else {
            return Some(Spot { at, ..spot });
        };
        let cell = ball.cell();
        let [x, y] = [at[0], at[1]].map(|along| (along / cell).floor() as i32);
        let own = self.grid.column(Cell { land: spot.land, x, y })?;
        let [a, b] = [own.x, own.y].map(|index| (f64::from(index) + 0.5) * cell);
        Some(Spot {
            land: own.land,
            at: [a, b, at[2]],
        })
    }

    /// Turns fuel that was taken into what it burns to.
    fn turn(&mut self, burnt: &Contents, fuel: FluidId, burning: &Burning, spot: Spot, terrain: &dyn Terrain) {
        let burnt = burnt.amount(fuel);
        if burnt.is_zero() {
            return;
        }
        self.touch();
        self.ledger.burnt.add(fuel, burnt);
        let made = Contents::of(burning.into, Amount((burnt.0 as f64 * f64::from(burning.makes)) as i64));
        self.ledger.made.add_all(&made);
        let warmth = self.fluids.get(burning.into).map_or(0.0, |fluid| fluid.warmth);
        let left = self.air.give(spot, 0.0, made, warmth, terrain);
        self.ledger.thinned.add_all(&left);
    }
}
