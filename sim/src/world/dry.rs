//! Drying: what the air takes from open fluid.

use super::{SOAK_EVERY, World};
use crate::body::BodyId;
use crate::contents::Contents;
use crate::fluid::FluidId;
use crate::kernel::{N, at};
use crate::units::{Amount, DEPTH_PER_METRE};

/// Depth units that go at once: an eighth of a millimetre. Every pond is
/// drawn, and told to players, again when it falls.
const WORTH: f64 = 16.0;

impl World {
    /// Takes what is due from everything that lies in the open. It looks at all
    /// of it, once in the time that an eighth of a millimetre takes to dry.
    pub(super) fn dry(&mut self) {
        let rate = self.settings.dry.max(0.0);
        if rate == 0.0 {
            return;
        }
        self.drying += rate * DEPTH_PER_METRE / f64::from(self.settings.steps_per_second.max(1));
        if self.drying < WORTH || !self.taken.is_multiple_of(SOAK_EVERY) {
            return;
        }
        let due = self.drying.trunc();
        self.drying -= due;
        let fluids = self.fluids.iter();
        let depths: Vec<i32> = fluids
            .map(|(_, fluid)| (due * f64::from(fluid.dries.max(0.0))).round() as i32)
            .collect();
        let depth = |fluid: FluidId| depths[usize::from(fluid.0)];
        let mut dried = Contents::default();
        for slot in 0..self.tiles.len() {
            self.dry_tile(slot, depth, &mut dried);
        }
        for index in 0..self.bodies.len() {
            self.dry_body(BodyId(index as u32), depth, &mut dried);
        }
        if !dried.is_empty() {
            self.touch();
            self.ledger.dried.add_all(&dried);
        }
    }

    fn dry_tile(&mut self, slot: usize, depth: impl Fn(FluidId) -> i32, dried: &mut Contents) {
        let per_depth = self.limits.amount_per_depth;
        let Some(tile) = &mut self.tiles[slot] else { return };
        let mut units = Contents::default();
        for sheet in &mut tile.sheets {
            for (i, j) in (1..=N).flat_map(|j| (1..=N).map(move |i| (i, j))) {
                sheet.dry(at(i, j), &depth, |fluid, part| {
                    units.add(fluid, Amount(i64::from(part)))
                });
            }
        }
        if units.is_empty() {
            return;
        }
        for (fluid, units) in units.parts() {
            dried.add(fluid, Amount(units.0 * per_depth));
        }
        tile.revision += 1;
        if tile.awake {
            return;
        }
        let (key, is_dry) = (tile.key, tile.is_dry());
        self.stirred.insert(key);
        if is_dry {
            // It goes as one does that ran dry.
            self.wake(slot as u32);
        }
    }

    fn dry_body(&mut self, id: BodyId, depth: impl Fn(FluidId) -> i32, dried: &mut Contents) {
        let per_depth = self.limits.amount_per_depth;
        let Some(body) = self.body_mut(id).filter(|body| !body.spec.is_endless()) else {
            return;
        };
        let all = i128::from(body.contents.total().0);
        let columns = body.wet_columns() * per_depth;
        for (fluid, held) in body.contents.clone().parts() {
            let part = i128::from(depth(fluid)) * i128::from(columns) * i128::from(held.0) / all;
            let part = Amount((part as i64).min(held.0));
            body.contents.add(fluid, -part);
            dried.add(fluid, part);
        }
        if body.found && body.contents.is_empty() {
            self.remove_body(id);
        }
    }
}
