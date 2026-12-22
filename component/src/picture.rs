//! The fluid world's surface, made ready to draw on the fluid thread.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use fluids_sim::{FluidId, Patch, Stamp, Style, TileKey, Vertex, World};
use helio_water_api::{LiveSurface, SurfaceVertex};

use crate::fluids;
use crate::ground::to_world;

/// Every fluid's surface, around one point.
#[derive(Clone, Debug, Default)]
pub struct Picture {
    /// In the engine's axes.
    pub origin: [f64; 3],
    pub surfaces: BTreeMap<u16, LiveSurface>,
    /// The game time at which the next step is due. Until then the surface
    /// glides to where it is pictured.
    pub until: f64,
}

/// In the engine's axes.
fn vertex(vertex: &Vertex) -> SurfaceVertex {
    let [x, y, height] = vertex.at;
    let mut drawn = SurfaceVertex::new([x, height, y], vertex.depth).flowing(vertex.flow, vertex.slope);
    (drawn.rise, drawn.foam) = (vertex.rise, vertex.foam);
    drawn
}

/// Keeps the triangles of the squares that did not change.
#[derive(Default)]
pub(crate) struct Painter {
    pub style: Style,
    /// In the fluid world's axes. It stays, or every square would change.
    origin: Option<[f64; 3]>,
    /// The world's revision when it was last looked at.
    seen: Option<u64>,
    squares: HashMap<TileKey, (Stamp, Vec<Patch>)>,
}

impl Painter {
    pub fn new(style: Style) -> Self {
        Self {
            style,
            ..Self::default()
        }
    }

    /// The world as it is `now`, in game time, if that is not as it was.
    pub fn paint(&mut self, world: &World, now: f64) -> Option<Picture> {
        if self.seen == Some(world.revision()) {
            return None;
        }
        profiling::profile_scope!("Fluids::Surface");
        self.seen = Some(world.revision());
        let mut keys: Vec<TileKey> = world.squares_in_use().collect();
        keys.sort_unstable();
        let Some(first) = keys.first() else {
            self.squares.clear();
            return Some(Picture::default());
        };
        let origin = *self.origin.get_or_insert_with(|| {
            let [x, y] = first
                .origin()
                .map(|cell| f64::from(cell) * world.settings().cell.metres());
            [x, y, 0.0]
        });
        let mut old = std::mem::take(&mut self.squares);
        for key in &keys {
            let stamp = world.stamp(*key);
            let square = old
                .remove(key)
                .filter(|(before, _)| *before == stamp)
                .unwrap_or_else(|| (stamp, world.patches(*key, origin, self.style)));
            self.squares.insert(*key, square);
        }

        let mut meshes: BTreeMap<u16, (Vec<SurfaceVertex>, Vec<u32>)> = BTreeMap::new();
        for patch in keys.iter().flat_map(|key| &self.squares[key].1) {
            let (vertices, indices) = meshes.entry(patch.fluid.0).or_default();
            let first = vertices.len() as u32;
            vertices.extend(patch.vertices.iter().map(vertex));
            // The engine's axes are the other way round.
            indices.extend(
                patch
                    .triangles
                    .iter()
                    .flat_map(|&[a, b, c]| [a, c, b])
                    .map(|index| first + index),
            );
        }
        let surfaces = meshes.into_iter().map(|(fluid, (vertices, indices))| {
            let surface = LiveSurface {
                vertices: Arc::from(vertices),
                indices: Arc::from(indices),
                look: fluids::look(FluidId(fluid)),
                behind: 0.0,
            };
            (fluid, surface)
        });
        Some(Picture {
            origin: to_world(origin),
            surfaces: surfaces.collect(),
            until: now + world.until_next_step(),
        })
    }
}
