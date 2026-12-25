//! The fluid world as whatever floats or swims asks for it
//! ([`pulsar_liquids`]): it names neither this plugin nor its components.

use std::collections::HashSet;
use std::sync::Arc;

use fluids_sim::{CellSize, Fluids, Sample, TILE_CELLS, TileKey, World as FluidWorld};
use glam::DVec3;
use pulsar_liquids::{Liquid, Liquids, LiveLiquid, Solid, Wet};
use pulsar_scene_model::attachments::ComponentOwner;
use pulsar_scenedb::{Entity, World};

use crate::ground::{to_sim, to_world};
use crate::session::FluidLink;
use crate::simulation::Shared;

/// The squares of ground with fluid on them. Asking them takes no lock that a
/// step holds, so what is nowhere near fluid never waits for one.
#[derive(Default)]
pub(crate) struct Squares {
    wet: HashSet<TileKey>,
    /// Which world they are of, and its revision then.
    seen: Option<(u32, u64)>,
    cell: f64,
}

impl Squares {
    /// The squares of `world`, which was made `made` times, if fluid may have
    /// moved since these.
    pub fn since(&self, made: u32, world: &FluidWorld) -> Option<Self> {
        let now = (made, world.revision());
        (self.seen != Some(now)).then(|| Self {
            wet: world.squares_in_use().collect(),
            seen: Some(now),
            cell: world.settings().cell.metres(),
        })
    }

    fn any_within(&self, p: DVec3, reach: f64) -> bool {
        if self.wet.is_empty() {
            return false;
        }
        let [x, y, _] = to_sim(p.to_array());
        let square = self.cell * f64::from(TILE_CELLS as u32);
        // A cast stops at the ends of its range.
        let index = |metres: f64| (metres / square).floor() as i32;
        let (from, to) = ([x - reach, y - reach].map(index), [x + reach, y + reach].map(index));
        let is_in = |key: &TileKey| (from[0]..=to[0]).contains(&key.x) && (from[1]..=to[1]).contains(&key.y);
        let across = |axis: usize| i64::from(to[axis]) - i64::from(from[axis]) + 1;
        if across(0).saturating_mul(across(1)) > self.wet.len() as i64 {
            return self.wet.iter().any(is_in);
        }
        (from[1]..=to[1]).any(|y| (from[0]..=to[0]).any(|x| self.wet.contains(&TileKey { x, y })))
    }
}

/// What `sample` found at `p`. Its floor is that of the column it is in, so on
/// a slope a point in the fluid may be a little under it.
fn wet(object: Entity, sample: &Sample, p: DVec3, fluids: &Fluids, cell: CellSize) -> Option<Wet> {
    let room = p.y - sample.floor;
    if room < -cell.metres() {
        return None;
    }
    let fluid = fluids.get(sample.fluid)?;
    let [x, y] = sample.velocity.map(f64::from);
    Some(Wet {
        object,
        liquid: Liquid::named(&fluid.name),
        depth: sample.under,
        room: room.max(0.0),
        up: DVec3::Y,
        flow: DVec3::from_array(to_world([x, y, 0.0])),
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
        self.shared.squares(|squares| squares.any_within(p, reach))
    }

    fn read(&self, points: &[DVec3], out: &mut [Option<Wet>]) {
        self.shared.look(|world| {
            let (fluids, cell) = (world.fluids(), world.settings().cell);
            for (&p, out) in points.iter().zip(out) {
                let sample = world.sample(to_sim(p.to_array()));
                if let Some(wet) = sample.and_then(|sample| wet(self.object, &sample, p, fluids, cell)) {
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
