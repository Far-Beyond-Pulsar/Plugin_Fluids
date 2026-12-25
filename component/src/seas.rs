//! The seas of a level: water that lies still and keeps its level, without end,
//! round one of its planets or in a lake, whoever placed it.
//!
//! Every [`Pool`] is one. The fluid world takes it over
//! ([`fluids_sim::Supply::Sea`]), so that a canal dug to it fills, a mine under
//! it stays dry and a boat makes waves. Until then, and where it does not know
//! the liquid, the pool answers for itself.
//!
//! A lake ends at the sides of its box. With ground below its level there it
//! would run out as soon as something touched it, and what lies still of a sea
//! makes up for what ran out: a flood for ever. So the fluid world has a lake
//! only from when it knows that ground holds it all around ([`Shores`]).

use fluids_sim::{Area, BodySpec, Side, Supply, Terrain, TileKey, World as Fluid};
use glam::DVec3;
use pulsar_liquids::{Liquids, Pool, Surface};
use pulsar_scenedb::{Entity, World};

use crate::globes::{Globe, Globes};
use crate::session::Not;
use crate::{body, fluids};

/// Metres under its surface one without a floor reaches.
const DEEP: f64 = 10_000.0;
/// How far from a planet's middle, in metres, water round it may have its own.
const SAME_MIDDLE: f64 = 0.01;

/// The most squares a lake may be in: four kilometres each way.
const LARGEST_LAKE: usize = 1 << 16;
/// How many of them are looked at in a step.
const LOOKED_AT: usize = 4;

/// The seas of `world` that the fluid world can take over, each by the object
/// it is on.
pub(crate) fn seas(world: &World, globes: &Globes) -> Vec<(Entity, Result<BodySpec, Not>)> {
    let pools = Liquids::placed(world).still;
    pools
        .iter()
        .filter_map(|pool| Some((pool.object, spec(pool, globes)?)))
        .collect()
}

/// Whether `world` has any.
pub(crate) fn are_in(world: &World) -> bool {
    let pools = Liquids::placed(world).still;
    pools.iter().any(|pool| fluids::of(pool.liquid).is_some())
}

/// A pool as the fluid world has it. None when it can not.
fn spec(pool: &Pool, globes: &Globes) -> Option<Result<BodySpec, Not>> {
    let fluid = fluids::of(pool.liquid)?;
    if pool.flow != DVec3::ZERO {
        return None;
    }
    let globe = match pool.surface {
        Surface::Flat(_) => None,
        Surface::Round { centre, .. } => {
            let is_its = |globe: &&Globe| globe.place.position.distance(centre) < SAME_MIDDLE;
            match globes.all().iter().find(is_its) {
                Some(globe) => Some(globe),
                None => return globes.is_coming(centre).then_some(Err(Not::Yet)),
            }
        }
    };
    let level = match (pool.surface, globe) {
        (Surface::Round { radius, .. }, Some(globe)) => radius - globe.ball.radius,
        (Surface::Round { radius, .. }, None) => radius,
        (Surface::Flat(height), _) => height,
    };
    let (area, bottom) = match (&pool.basin, globe) {
        (Some(basin), _) => {
            let axes = [DVec3::X, DVec3::Z].map(|axis| basin.rotation * axis);
            let half = [basin.half.x, basin.half.z];
            let (area, middle) = body::around(globe, basin.middle, axes, half).ok()?;
            (area, middle - basin.half.y)
        }
        (None, Some(globe)) => (Area::whole(globe.id), level - DEEP),
        (None, None) => (Area::PLANE, level - DEEP),
    };
    Some(Ok(BodySpec {
        fluid,
        area,
        bottom,
        level,
        supply: Supply::Sea,
    }))
}

/// Whether a body is a lake: a sea that ends somewhere.
fn is_lake(spec: &BodySpec) -> bool {
    let ends = match spec.area {
        Area::Flat { min, max } => min.into_iter().chain(max).any(f64::is_finite),
        Area::Round { half, .. } => half.into_iter().any(f64::is_finite),
    };
    spec.supply == Supply::Sea && ends
}

/// What is known of the ground at the sides of a lake.
pub(crate) enum Shores {
    /// It holds the lake, but for these squares, which were not looked at.
    Left(Vec<TileKey>),
    /// It does not, or there is none, or too much of it.
    Open,
}

impl Shores {
    /// Those to look at before the fluid world has a body. None when it may
    /// have it right away.
    pub fn of(spec: &BodySpec, world: &Fluid) -> Option<Self> {
        is_lake(spec).then(|| match world.rim(&spec.area, LARGEST_LAKE) {
            Some(squares) => Self::Left(squares),
            None => Self::Open,
        })
    }

    /// Looks at some more of them. Returns whether they are known to hold the
    /// lake.
    pub fn look(&mut self, spec: &BodySpec, world: &Fluid, ground: &dyn Terrain) -> bool {
        let Self::Left(squares) = self else { return false };
        for _ in 0..LOOKED_AT {
            let Some(key) = squares.pop() else { break };
            match world.side_at(spec, key, ground) {
                Some(Side::Shore) => {}
                Some(Side::Open | Side::Nothing) => {
                    *self = Self::Open;
                    return false;
                }
                None => {
                    // Others may be known by now.
                    squares.insert(0, key);
                    break;
                }
            }
        }
        squares.is_empty()
    }
}
