//! The fluid world as whatever floats or swims asks for it
//! ([`pulsar_liquids`]): it names neither this plugin nor its components.

use std::sync::Arc;

use fluids_sim::{Footprint, Sample, Spot, World as FluidWorld};
use glam::DVec3;
use pulsar_liquids::{Liquid, Liquids, LiveLiquid, Solid, Wet};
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
    /// Which world they are of, and its revision then.
    seen: Option<(u32, u64)>,
}

impl Squares {
    /// The squares of `world`, which was made `made` times, if fluid may have
    /// moved since these.
    pub fn since(&self, made: u32, world: &FluidWorld) -> Option<Self> {
        let now = (made, world.revision());
        (self.seen != Some(now)).then(|| Self {
            wet: Some(world.footprint()),
            seen: Some(now),
        })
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
}

impl LiveLiquid for Live {
    fn is_near(&self, p: DVec3, reach: f64) -> bool {
        // A point is somewhere too.
        let area = self.shared.globes().around(p, reach.max(0.01));
        self.shared
            .squares(|squares| squares.wet.as_ref().is_some_and(|wet| wet.is_in(&area)))
    }

    fn read(&self, points: &[DVec3], out: &mut [Option<Wet>]) {
        let globes = self.shared.globes();
        self.shared.look(|world| {
            for (&p, out) in points.iter().zip(out) {
                let spot = globes.spot(p);
                let sample = world.sample(spot);
                if let Some(wet) = sample.and_then(|sample| wet(self.object, &sample, spot, world, &globes)) {
                    *out = Some(wet);
                }
            }
        });
    }

    fn make_room(&self, solids: Vec<Solid>) {
        self.shared.set_solids(solids);
    }
}

/// The fluid worlds in play in `world`: one, known by the first object with a
/// fluid component.
pub fn liquids(world: &World, liquids: &mut Liquids) {
    let links = world.query::<(&FluidLink, &ComponentOwner)>();
    let first = links.min_by_key(|(instance, _)| instance.bits());
    if let Some((_, (link, owner))) = first {
        liquids.live.push(Arc::new(Live {
            object: owner.entity(),
            shared: link.shared().clone(),
        }));
    }
}
