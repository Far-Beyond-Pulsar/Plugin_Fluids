//! The light a liquid gives its surroundings by itself, as lava does: discs
//! that lie in its surface and shine up ([`helio_light_api::LiveLight`]).

use std::collections::BTreeMap;

use fluids_sim::{Ball, BallId, BrickKey, Frame, Land, Patch, Spot, TileKey};
use glam::{DVec3, Vec3};
use helio_light_api::LiveLight;

use crate::fluids;
use crate::smoke::{BRICK, Cube};

/// The most lights all flames together give, and all liquids. Where there are
/// more of them, those near each other are one.
pub(crate) const MOST: usize = 32;
/// Blocks across which they may become one.
const WIDEST: i32 = 64;
/// Candela of what lights nothing.
const DIMMEST: f32 = 0.05;
/// Metres a disc lies over the surface: a ripple does not shade it.
const OVER: f64 = 0.05;

/// What glows in one place, and can be one with what glows beside it.
pub(crate) trait Shines: Clone + Default {
    fn add(&mut self, other: &Self);
    /// The middle of it, along its ground's axes and up.
    fn middle(&self) -> [f64; 3];
    fn light(&self) -> LiveLight;
}

/// The lights that what glows in these blocks gives: a few, however much of it
/// there is.
pub(crate) fn in_few<S: Shines>(all: &BTreeMap<BrickKey, S>) -> impl Iterator<Item = (Cube, Spot, LiveLight)> + use<S> {
    let mut side = 1;
    let few = loop {
        let mut few: BTreeMap<Cube, S> = BTreeMap::new();
        for (key, one) in all {
            few.entry(Cube::of(*key, side)).or_default().add(one);
        }
        if few.len() <= MOST || side >= WIDEST {
            break few;
        }
        side *= 2;
    };
    let lights = few.into_iter().map(|(cube, one)| {
        let land = cube.land();
        (cube, Spot { land, at: one.middle() }, one.light())
    });
    lights.filter(|(_, _, light)| light.intensity.iter().any(|part| *part > DIMMEST))
}

/// A part of a liquid's surface that glows.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Pool {
    /// The candela it gives straight up.
    light: Vec3,
    /// Square metres of it.
    area: f64,
    /// Where they are, by area, along their ground's axes and up.
    places: DVec3,
}

impl Shines for Pool {
    fn add(&mut self, other: &Self) {
        self.light += other.light;
        self.area += other.area;
        self.places += other.places;
    }

    fn middle(&self) -> [f64; 3] {
        (self.places / self.area + DVec3::Z * OVER).to_array()
    }

    fn light(&self) -> LiveLight {
        LiveLight {
            intensity: self.light.to_array(),
            radius: (self.area / std::f64::consts::PI).sqrt() as f32,
            is_surface: true,
        }
    }
}

/// What glows of a square's surface, by the block it is in. The surface is
/// drawn in `frame`, which is a ball's if there is one.
pub(crate) fn pools(patches: &[Patch], frame: &Frame, ball: Option<(BallId, &Ball)>) -> Vec<(BrickKey, Pool)> {
    let mut pools: BTreeMap<BrickKey, Pool> = BTreeMap::new();
    for patch in patches {
        let look = fluids::surface_look(patch.fluid);
        if look.glow == [0.0; 3] {
            continue;
        }
        let corner = |index: u32| {
            let vertex = &patch.vertices[index as usize];
            let shines = look.shines(vertex.depth.max(0.0), vertex.flow);
            (Vec3::from(vertex.at).as_dvec3(), Vec3::from(shines))
        };
        for triangle in &patch.triangles {
            let [(a, by_a), (b, by_b), (c, by_c)] = triangle.map(corner);
            // As it is seen from straight above.
            let area = 0.5 * (b - a).truncate().perp_dot((c - a).truncate()).abs();
            if area <= 0.0 {
                continue;
            }
            let spot = spot_of((a + b + c) / 3.0, frame, ball);
            let [x, y, floor] = spot.at.map(|along| (along / BRICK).floor() as i32);
            let square = TileKey { land: spot.land, x, y };
            pools.entry(BrickKey { square, floor }).or_default().add(&Pool {
                light: (by_a + by_b + by_c) / 3.0 * area as f32,
                area,
                places: DVec3::from(spot.at) * area,
            });
        }
    }
    pools.into_iter().collect()
}

/// Where a point of a surface is on its ground.
fn spot_of(at: DVec3, frame: &Frame, ball: Option<(BallId, &Ball)>) -> Spot {
    let along = frame.axes.iter().zip(at.to_array());
    let along = along.map(|(axis, along)| DVec3::from(*axis) * along);
    let point = (DVec3::from(frame.origin) + along.sum::<DVec3>()).to_array();
    match ball {
        Some((id, ball)) => ball.spot(id, point),
        None => Spot {
            land: Land::PLANE,
            at: point,
        },
    }
}

#[cfg(test)]
mod tests {
    use fluids_sim::{FluidId, Vertex};
    use helio_water_api::SurfaceLook;

    use super::*;

    /// A level square of `side` metres, `depth` metres of fluid, from the
    /// frame's origin.
    fn level(fluid: &str, side: f32, depth: f32) -> Patch {
        let corner = |x: f32, y: f32| Vertex {
            at: [x * side, y * side, 1.0],
            depth,
            ..Vertex::default()
        };
        Patch {
            fluid: fluids::named(fluid).unwrap(),
            vertices: vec![corner(0.0, 0.0), corner(1.0, 0.0), corner(1.0, 1.0), corner(0.0, 1.0)],
            triangles: vec![[0, 1, 2], [0, 2, 3]],
        }
    }

    fn lights(pools: Vec<(BrickKey, Pool)>) -> Vec<(Spot, LiveLight)> {
        let pools: BTreeMap<_, _> = pools.into_iter().collect();
        in_few(&pools).map(|(_, spot, light)| (spot, light)).collect()
    }

    #[test]
    fn a_pool_of_lava_is_a_disc_as_large_and_bright_as_it() {
        let frame = Frame::over([16.0, -8.0, 40.0]);
        let one = |fluid: &str, depth: f32| lights(pools(&[level(fluid, 4.0, depth)], &frame, None));
        let lava = fluids::surface_look(FluidId(3));
        // As much of it is cracks in its crust.
        let open = 1.0 - lava.crust * (1.0 - SurfaceLook::CRACKS);
        let deep = one("lava", 1.0);
        let [(spot, light)] = deep[..] else { panic!("{deep:?}") };
        assert!(light.is_surface);
        assert!((DVec3::from(spot.at) - DVec3::new(18.0, -6.0, 41.0 + OVER)).length() < 1.0e-3);
        assert!((light.radius.powi(2) * std::f32::consts::PI - 16.0).abs() < 1.0e-3);
        for part in 0..3 {
            // Nothing comes up from the bottom of it.
            let shines = open * lava.glow[part] / lava.extinction[part] * 16.0;
            assert!((light.intensity[part] / shines - 1.0).abs() < 1.0e-3);
        }
        // A film gives what is in it.
        let thin = one("lava", 1.0e-3)[0].1;
        let expected = open * lava.glow[0] * 1.0e-3 * 16.0;
        assert!((thin.intensity[0] / expected - 1.0).abs() < 0.03, "{thin:?}");
        assert!(one("water", 1.0).is_empty());
    }

    #[test]
    fn a_wide_lake_of_lava_is_a_few_discs_with_all_of_its_light() {
        let mut all = Vec::new();
        for at in 0..400 {
            let [x, y] = [at % 20, at / 20].map(|index| f64::from(index) * 8.0);
            all.extend(pools(&[level("lava", 8.0, 1.0)], &Frame::over([x, y, 0.0]), None));
        }
        let all = lights(all);
        assert!(all.len() <= MOST && all.len() > 4, "{}", all.len());
        let area: f32 = all.iter().map(|(_, light)| light.radius.powi(2)).sum::<f32>() * std::f32::consts::PI;
        assert!((area / (160.0 * 160.0) - 1.0).abs() < 1.0e-3, "{area}");
    }
}
