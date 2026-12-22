//! What is solid in the level, as the fluid world asks for it.
//!
//! The fluid world's axes are the ground's two and then height; the engine's
//! height is Y. Only [`to_sim`] and [`to_world`] know that.

use std::sync::Arc;

use fluids_sim::{CellRect, CellSize, Columns, SOLID, Span, Terrain, depth};
use pulsar_solids::{ColumnArea, PlacedSource, Region, SolidColumns, SolidSource};

/// A point of the engine's in the fluid world's axes, or back.
pub fn to_sim([x, y, z]: [f64; 3]) -> [f64; 3] {
    [x, z, y]
}

/// A point of the fluid world's in the engine's axes.
pub fn to_world(point: [f64; 3]) -> [f64; 3] {
    to_sim(point)
}

/// How far from the origin the ground is looked at, in cells.
const EDGE: i32 = 1 << 30;

/// Every cell there can be.
const EVERYWHERE: CellRect = CellRect {
    min: [-EDGE; 2],
    size: [2 * EDGE as u32 - 1; 2],
};

/// One source, as [`pulsar_solids::sources`] gives it.
pub type Source = (&'static str, PlacedSource);

/// Whether two lists name the same sources.
pub fn same(a: &[Source], b: &[Source]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|((name, a), (other, b))| name == other && a.id == b.id && Arc::ptr_eq(&a.source, &b.source))
}

/// The level's solid things, joined.
#[derive(Default)]
pub struct Ground {
    sources: Vec<(Arc<dyn SolidSource>, u64)>,
    /// Sources came or went since the last [`Self::changes`].
    replaced: bool,
}

impl Ground {
    pub fn set_sources(&mut self, sources: Vec<Source>) {
        self.sources = sources.into_iter().map(|(_, placed)| (placed.source, 0)).collect();
        self.replaced = true;
    }

    /// The areas whose ground changed since the last call.
    pub fn changes(&mut self, cell: CellSize) -> Vec<CellRect> {
        let mut regions = Vec::new();
        for (source, cursor) in &mut self.sources {
            *cursor = source.changes(*cursor, &mut regions);
        }
        if std::mem::take(&mut self.replaced) || regions.contains(&Region::EVERYWHERE) {
            return vec![EVERYWHERE];
        }
        regions.iter().map(|region| cells(region, cell)).collect()
    }
}

fn cells(region: &Region, cell: CellSize) -> CellRect {
    let edge = f64::from(EDGE);
    let index = |metres: f64| (metres / cell.metres()).floor().clamp(-edge, edge - 2.0) as i32;
    let min = [index(region.min.x), index(region.min.z)];
    let max = [index(region.max.x), index(region.max.z)];
    CellRect {
        min,
        size: [0, 1].map(|axis| (max[axis] - min[axis]).max(0) as u32 + 1),
    }
}

impl Terrain for Ground {
    fn columns(&self, area: CellRect, cell: CellSize, out: &mut Columns) -> bool {
        let width = cell.metres();
        let area = ColumnArea {
            min: area.min.map(|index| f64::from(index) * width),
            cell: width,
            size: area.size,
        };
        let mut solids = SolidColumns::default();
        // Nothing can rest where nothing is solid, and what will be may still
        // be loading: the fluid waits for it.
        let known = self
            .sources
            .iter()
            .all(|(source, _)| source.columns(&area, &mut solids))
            && !solids.is_empty();
        if known {
            solids.open(area.len(), |open| {
                out.push(open.iter().map(|&[floor, ceiling]| Span {
                    floor: depth(floor),
                    ceiling: if ceiling == f64::INFINITY {
                        SOLID
                    } else {
                        depth(ceiling)
                    },
                }));
            });
        }
        known
    }
}
