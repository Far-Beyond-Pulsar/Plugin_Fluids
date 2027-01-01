//! The fluid world as whatever floats or swims asks for it
//! ([`pulsar_liquids`]): it names neither this plugin nor its components.

use std::sync::Arc;

use fluids_sim::{Area, Footprint, Sample, Spot, World as FluidWorld};
use glam::DVec3;
use pulsar_liquids::{Liquid, Liquids, LiveLiquid, Pool, Solid, Wet};
use pulsar_scene_model::attachments::ComponentOwner;
use pulsar_scenedb::{Entity, World};

use crate::globes::Globes;
use crate::session::FluidLink;
use crate::simulation::Shared;

/// Where there is fluid at all. Asking it takes no lock that a step holds, so
/// what is nowhere near fluid never waits for one.
#[derive(Default)]
pub(crate) struct Squares {
    wet: Option<Footprint>,
    seas: Vec<Sea>,
    /// Which world they are of, and its revision then.
    seen: Option<(u32, u64)>,
}

/// A sea of the fluid world: it is under its level all over its area.
pub(crate) struct Sea {
    /// Whose it is.
    pub object: Entity,
    pub area: Area,
    pub level: f64,
}

impl Squares {
    /// The squares of `world`, which was made `made` times and has these seas,
    /// if fluid may have moved since these.
    pub fn since(&self, made: u32, world: &FluidWorld, seas: impl Iterator<Item = Sea>) -> Option<Self> {
        let now = (made, world.revision());
        (self.seen != Some(now)).then(|| Self {
            wet: Some(world.footprint()),
            seas: seas.collect(),
            seen: Some(now),
        })
    }

    /// Whether any may be within `reach` of a point.
    fn is_near(&self, p: DVec3, reach: f64, globes: &Globes) -> bool {
        let Some(wet) = &self.wet else { return false };
        let spot = globes.spot(p);
        let mut seas = self.seas.iter();
        seas.any(|sea| spot.at[2] - reach < sea.level && wet.is_by(&sea.area, spot, reach))
            || wet.is_in(&globes.around(p, reach))
    }
}

/// What `sample` found at `p`. Its floor is that of the column it is in, so on
/// a slope a point in the fluid may be a little under it.
fn wet(object: Entity, sample: &Sample, spot: Spot, world: &FluidWorld, globes: &Globes) -> Option<Wet> {
    let room = spot.at[2] - sample.floor;
    if room < -world.settings().cell.metres() {
        return None;
    }
    let fluid = world.fluids().get(sample.fluid)?;
    Some(Wet {
        object,
        liquid: Liquid::named(&fluid.name),
        depth: sample.under,
        room: room.max(0.0),
        up: globes.up(spot),
        flow: globes.along(spot, sample.velocity),
        density: f64::from(fluid.density),
    })
}

/// A session's fluid world, and the object it is known by.
struct Live {
    object: Entity,
    shared: Arc<Shared>,
    /// Where the planets were when it was asked for. Points are told in the
    /// world, and what reads them on another thread has them as it was then.
    globes: Arc<Globes>,
}

impl LiveLiquid for Live {
    fn is_near(&self, p: DVec3, reach: f64) -> bool {
        // A point is somewhere too.
        self.shared
            .squares(|squares| squares.is_near(p, reach.max(0.01), &self.globes))
    }

    fn read(&self, points: &[DVec3], out: &mut [Option<Wet>]) {
        let globes = &self.globes;
        self.shared.look(|world| {
            for (&p, out) in points.iter().zip(out) {
                let spot = globes.spot(p);
                let sample = world.sample(spot);
                if let Some(wet) = sample.and_then(|sample| wet(self.object, &sample, spot, world, globes)) {
                    *out = Some(wet);
                }
            }
        });
    }

    fn has(&self, pool: &Pool) -> bool {
        let is_it = |sea: &Sea| sea.object == pool.object;
        self.shared.squares(|squares| squares.seas.iter().any(is_it))
    }

    fn make_room(&self, solids: Vec<Solid>) {
        self.shared.set_solids(solids);
    }
}

/// The fluid worlds in play in `world`: one, known by the first object with a
/// fluid component or a sea.
pub fn liquids(world: &World, liquids: &mut Liquids) {
    let links = world.query::<&FluidLink>();
    let first = links.min_by_key(|(on, _)| on.bits());
    if let Some((on, link)) = first {
        liquids.live.push(Arc::new(Live {
            object: world.get::<ComponentOwner>(on).map_or(on, ComponentOwner::entity),
            shared: link.shared().clone(),
            globes: link.shared().globes(),
        }));
    }
}
