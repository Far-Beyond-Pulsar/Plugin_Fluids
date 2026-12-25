//! The seas of a level: water without end that lies in it or goes round one of
//! its planets, whoever placed it.
//!
//! A [`Pool`] without a basin is one. The fluid world takes it over
//! ([`fluids_sim::Supply::Sea`]), so that a canal dug to it fills, a mine under
//! it stays dry and a boat makes waves. Until then, and where it does not know
//! the liquid, the pool answers for itself.

use fluids_sim::{Area, BodySpec, Supply};
use glam::DVec3;
use pulsar_liquids::{Liquids, Pool, Surface};
use pulsar_scenedb::{Entity, World};

use crate::fluids;
use crate::globes::Globes;
use crate::session::Not;

/// Metres under its surface a sea reaches.
const DEEP: f64 = 10_000.0;
/// How far from a planet's middle, in metres, water round it may have its own.
const SAME_MIDDLE: f64 = 0.01;

/// The seas of `world` that the fluid world can take over, each by the object
/// it is on.
pub(crate) fn seas(world: &World, globes: &Globes) -> Vec<(Entity, Result<BodySpec, Not>)> {
    let pools = Liquids::placed(world).still;
    let seas = pools.iter().filter(|pool| pool.basin.is_none());
    seas.filter_map(|pool| Some((pool.object, spec(pool, globes)?)))
        .collect()
}

/// Whether `world` has any.
pub(crate) fn are_in(world: &World) -> bool {
    let pools = Liquids::placed(world).still;
    pools
        .iter()
        .any(|pool| pool.basin.is_none() && fluids::of(pool.liquid).is_some())
}

/// A pool as the fluid world has it. None when it can not.
fn spec(pool: &Pool, globes: &Globes) -> Option<Result<BodySpec, Not>> {
    let fluid = fluids::of(pool.liquid)?;
    if pool.flow != DVec3::ZERO {
        return None;
    }
    let (area, level) = match pool.surface {
        Surface::Flat(height) => (Area::PLANE, height),
        Surface::Round { centre, radius } => {
            let is_its = |place: DVec3| place.distance(centre) < SAME_MIDDLE;
            match globes.all().iter().find(|globe| is_its(globe.place.position)) {
                Some(globe) => (Area::whole(globe.id), radius - globe.ball.radius),
                None => return globes.is_coming(centre).then_some(Err(Not::Yet)),
            }
        }
    };
    Some(Ok(BodySpec {
        fluid,
        area,
        bottom: level - DEEP,
        level,
        supply: Supply::Sea,
    }))
}
