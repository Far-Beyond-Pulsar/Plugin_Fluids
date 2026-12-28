//! The planets of a level: where fluid goes all the way round.
//!
//! What pulls toward its own middle ([`pulsar_gravity::Well`]) and is ground
//! all round ([`pulsar_solids::SolidSource::ball`]) is a ball of the fluid
//! world. A place belongs to the planet that pulls there, and to the level
//! where none does. On a ball the fluid world has every place in the planet's
//! own frame, so a planet may move and turn and takes its lakes along.

use std::sync::Arc;

use fluids_sim::{Area, Ball, BallId, Settings, Spot};
use glam::DVec3;
use pulsar_gravity::Gravity;
use pulsar_scene_model::world_ext::SceneWorldExt;
use pulsar_scenedb::{Entity, World};
use pulsar_solids::{Placement, Region, SolidSource};

use crate::ground::{Source, to_sim, to_world};

/// FNV-1a: a number that is the same in the next game and on every machine.
pub(crate) fn hash(bytes: impl IntoIterator<Item = u8>) -> u64 {
    bytes.into_iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// A planet of the level.
#[derive(Clone)]
pub struct Globe {
    pub id: BallId,
    pub ball: Ball,
    /// Where it is now.
    pub place: Placement,
    object: Entity,
    /// Its own ground.
    pub source: Arc<dyn SolidSource>,
}

impl PartialEq for Globe {
    fn eq(&self, other: &Self) -> bool {
        let same = (self.id, self.ball, self.place, self.object) == (other.id, other.ball, other.place, other.object);
        same && Arc::ptr_eq(&self.source, &other.source)
    }
}

impl Globe {
    /// The ground under or over what is within `reach` metres of a point of
    /// its frame.
    pub fn around(&self, middle: DVec3, reach: f64) -> Area {
        let far = middle.length();
        let is_beside = reach < far;
        if !is_beside {
            return Area::whole(self.id);
        }
        let out = middle / far;
        Area::Round {
            ball: self.id,
            middle: out.to_array(),
            along: out.any_orthonormal_vector().to_array(),
            half: [(reach / far).asin() * self.ball.radius; 2],
        }
    }

    /// Where a point of the world is on it.
    fn spot(&self, p: DVec3) -> Spot {
        self.ball.spot(self.id, self.place.to_local(p).to_array())
    }
}

/// The planets of a level, as they are in one frame.
#[derive(Clone, Default, PartialEq)]
pub struct Globes {
    gravity: Gravity,
    all: Vec<Globe>,
    /// The places of planets that are still being made.
    coming: Vec<Region>,
}

impl Globes {
    /// Those of a scene with these solid things. `level` is how it pulls where
    /// no planet does.
    pub fn of(world: &World, level: DVec3, sources: impl FnOnce() -> Vec<Source>) -> Self {
        let mut globes = Self {
            gravity: Gravity {
                level,
                wells: pulsar_gravity::wells(world),
            },
            ..Self::default()
        };
        if globes.gravity.wells.is_empty() {
            return globes;
        }
        for (_, placed) in sources() {
            let Some(object) = placed.of.map(|owner| owner.object) else {
                continue;
            };
            let Some(well) = globes.gravity.wells.iter().find(|well| well.object == object) else {
                continue;
            };
            let there = placed.source.ball().zip(placed.source.frame());
            let Some((ball, place)) = there.filter(|(ball, _)| ball.radius >= 1.0) else {
                globes.coming.extend(placed.source.coming());
                continue;
            };
            // One of a script has no name, and is never saved.
            let name = world.stable_id_of(object).map(str::to_owned);
            let name = hash(name.unwrap_or_else(|| object.bits().to_string()).into_bytes());
            let globe = Globe {
                id: BallId((name ^ name >> 32) as u32 % BallId::END),
                ball: Ball::new(ball.radius, well.pull, Settings::default().cell),
                place,
                object,
                source: placed.source,
            };
            // By a chance of one in 10^8 for two planets.
            if globes.get(globe.id).is_some() {
                static ONCE: std::sync::Once = std::sync::Once::new();
                ONCE.call_once(|| tracing::error!("two planets have one number: give one of them another id"));
                continue;
            }
            globes.all.push(globe);
        }
        globes
    }

    pub fn all(&self) -> &[Globe] {
        &self.all
    }

    pub fn get(&self, id: BallId) -> Option<&Globe> {
        self.all.iter().find(|globe| globe.id == id)
    }

    /// The planet that pulls at a point. None where the level does.
    pub fn over(&self, p: DVec3) -> Option<&Globe> {
        let puller = self.gravity.puller(p)?;
        self.all.iter().find(|globe| globe.object == puller.object)
    }

    /// Whether a point may turn out to be on a planet that is being made.
    pub fn is_coming(&self, p: DVec3) -> bool {
        let holds = |region: &Region| region.holds(&Region { min: p, max: p });
        self.over(p).is_none() && self.coming.iter().any(holds)
    }

    /// Where a point of the world is, as the fluid world has it.
    pub fn spot(&self, p: DVec3) -> Spot {
        match self.over(p) {
            Some(globe) => globe.spot(p),
            None => to_sim(p.to_array()).into(),
        }
    }

    /// The ground under or over what is within `reach` metres of a point.
    pub fn around(&self, p: DVec3, reach: f64) -> Area {
        match self.over(p) {
            Some(globe) => globe.around(globe.place.to_local(p), reach),
            None => Area::Flat {
                min: [p.x - reach, p.z - reach],
                max: [p.x + reach, p.z + reach],
            },
        }
    }

    fn below(&self, spot: Spot) -> Option<&Globe> {
        self.get(spot.land.on_ball()?.0)
    }

    /// Which way is up over a spot.
    pub fn up(&self, spot: Spot) -> DVec3 {
        self.below(spot).map_or(DVec3::Y, |globe| {
            let out = DVec3::from_array(globe.ball.point(spot));
            globe.place.rotation * out.normalize_or(DVec3::Y)
        })
    }

    /// Something that runs along the ground's axes at a spot, in the world's.
    pub fn along(&self, spot: Spot, along: [f32; 2]) -> DVec3 {
        let [x, y] = along.map(f64::from);
        match self.below(spot) {
            Some(globe) => globe.place.rotation * DVec3::from_array(globe.ball.along(spot, [x, y])),
            None => DVec3::from_array(to_world([x, y, 0.0])),
        }
    }

    /// Where a box along the world's axes is: its middle, and how far it
    /// reaches from there along the ground's axes and up.
    pub fn box_at(&self, middle: DVec3, half: DVec3) -> (Spot, [f64; 3]) {
        let Some(globe) = self.over(middle) else {
            return (to_sim(middle.to_array()).into(), to_sim(half.to_array()));
        };
        let back = globe.place.rotation.inverse();
        let sides = [DVec3::X * half.x, DVec3::Y * half.y, DVec3::Z * half.z];
        let sides = sides.map(|side| (back * side).to_array());
        let middle = globe.place.to_local(middle);
        globe.ball.box_at(globe.id, middle.to_array(), sides)
    }
}
