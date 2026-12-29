//! The air of the world: what of its fluids are gases, and where they are.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use super::World;
use super::fire::Fire;
use crate::air::{AirSample, AirStats, AirValues, BrickKey, BrickView, Door, Filled, SavedBrick, Winds};
use crate::area::Area;
use crate::contents::Contents;
use crate::fluid::FluidId;
use crate::grid::Spot;
use crate::terrain::Terrain;
use crate::units::Amount;

impl World {
    /// What is in the air at a point. None where no gas is near: plain air.
    pub fn air_at(&self, at: impl Into<Spot>) -> Option<AirSample> {
        self.air.sample(at.into())
    }

    /// The air that holds gas, a brick at a time.
    pub fn air(&self) -> impl Iterator<Item = BrickView<'_>> {
        self.air.views()
    }

    /// All the gas there is in the air.
    pub fn air_contents(&self) -> Contents {
        self.air.contents()
    }

    pub fn air_stats(&self) -> AirStats {
        self.air.stats()
    }

    /// Grows whenever gas may have moved.
    pub fn air_revision(&self) -> u64 {
        self.air.revision()
    }

    /// `V` numbers of what is to be seen in each brick of air, whatever they
    /// mean: `of` a gas where the air is all that, of the `flame` of what
    /// burns, and of the way the air `moves`, in metres a second.
    pub fn air_values<const V: usize>(
        &self,
        of: impl Fn(FluidId) -> [f32; V],
        flame: impl Fn(FluidId) -> [f32; V],
        moves: impl Fn([f32; 3]) -> [f32; V],
    ) -> HashMap<BrickKey, AirValues<V>> {
        let keys = self.air.views().map(|brick| brick.key());
        let mut values: HashMap<BrickKey, AirValues<V>> = keys
            .filter_map(|key| Some((key, self.air.values(key, &of, &moves)?)))
            .collect();
        for (place, fire) in self.fires() {
            let [x, y, _] = place.middle().at;
            let at = [x, y, fire.height + 0.01];
            let flame = flame(fire.fuel);
            for (key, pocket, part) in self.air.flame(Spot { at, land: place.land }) {
                if let Some(values) = values.get_mut(&key) {
                    values.add(pocket, &flame, part * fire.strength);
                }
            }
        }
        values
    }

    /// Those values at the [`crate::BRICK_POINTS`] points along each side of a
    /// brick, x fastest, then y.
    pub fn air_points<const V: usize>(
        &self,
        key: BrickKey,
        values: &HashMap<BrickKey, AirValues<V>>,
    ) -> Option<Vec<[f32; V]>> {
        self.air.points(key, values)
    }

    /// The bricks beside one: the four sides, then under and over it.
    pub fn air_beside(&self, key: BrickKey) -> [BrickKey; 6] {
        self.air.beside(key)
    }

    /// The wind in the open from now on. It is asked for in every brick with
    /// gas, each time the air steps.
    pub fn set_winds(&mut self, winds: Winds) {
        self.air.set_winds(winds);
    }

    /// What is solid and moves, as it is now: doors, lifts. Gas goes round it,
    /// and out where one opened.
    pub fn set_doors(&mut self, doors: Vec<Door>, terrain: &dyn Terrain) {
        self.air.set_doors(doors, terrain);
        self.note_air();
    }

    /// The bricks of air with gas or fire in them, each with a number that is
    /// another whenever it changed.
    pub fn changed_bricks(&self) -> BTreeMap<BrickKey, u64> {
        let mut changed: BTreeMap<BrickKey, u64> = self.air.changed().collect();
        for (place, _) in self.fires() {
            changed.entry(place.brick()).or_insert(self.taken);
        }
        changed
    }

    /// Those of them in which something goes on.
    pub fn stirred_bricks(&self) -> BTreeSet<BrickKey> {
        let awake = self
            .air
            .changed()
            .map(|(key, _)| key)
            .filter(|key| self.air.is_awake(*key));
        awake.chain(self.fires().map(|(place, _)| place.brick())).collect()
    }

    /// What a brick of air holds.
    pub fn saved_brick(&self, key: BrickKey) -> SavedBrick {
        let mut saved = self.air.saved(key);
        let of_it = self.fires().filter(|(place, _)| place.brick() == key);
        saved.fires = of_it
            .map(|(place, fire)| (place, Fire::kept(fire.fuel, fire.height, fire.strength)))
            .collect();
        saved
    }

    /// Makes a brick of air hold what it did in another world. The difference
    /// is entered in the ledger as given.
    pub fn put_brick(&mut self, key: BrickKey, mut saved: SavedBrick, terrain: &dyn Terrain) {
        if key
            .square
            .land
            .on_ball()
            .is_some_and(|(ball, _)| self.ball(ball).is_none())
        {
            return;
        }
        let fluids = self.fluids.clone();
        saved.keep(|fluid| fluids.is_gas(fluid).then_some(fluid));
        self.fires.burning.retain(|place, _| place.brick() != key);
        let burn = |(_, fire): &(_, Fire)| fluids.get(fire.fuel).is_some_and(|fuel| fuel.burns.is_some());
        self.fires.burning.extend(saved.fires.drain(..).filter(burn));
        self.ledger.given.add_all(&saved.contents());
        for (fluid, amount) in self.air.put(key, saved, terrain).parts() {
            self.ledger.given.add(fluid, -amount);
        }
        self.note_air();
    }

    /// Fills the open air over an area, between two heights in metres, with a
    /// gas given from outside: a bank of fog, a room of poison.
    pub fn fill_air(&mut self, area: &Area, heights: [f64; 2], gas: FluidId, terrain: &dyn Terrain) -> Filled {
        let Some(fluid) = self.fluids.get(gas).filter(|fluid| fluid.is_gas) else {
            return Filled::With(Amount::ZERO);
        };
        let filled = self.air.fill(area, heights, gas, fluid.warmth, terrain);
        if let Filled::With(amount) = filled {
            self.ledger.given.add(gas, amount);
            self.touch();
        }
        filled
    }

    pub(super) fn step_air(&mut self, terrain: &dyn Terrain) {
        let dt = 1.0 / f64::from(self.settings.steps_per_second.max(1));
        let is_needed = !self.fires.burning.is_empty();
        if self.air.advance(dt, is_needed, &self.fluids, terrain) {
            self.burn(self.air.dt() as f32, terrain);
        }
        self.note_air();
    }

    /// Enters what left the air in the ledger.
    pub(super) fn note_air(&mut self) {
        let thinned = std::mem::take(&mut self.air.thinned);
        self.ledger.thinned.add_all(&thinned);
        let buried = std::mem::take(&mut self.air.buried);
        self.ledger.buried.add_all(&buried);
    }
}
