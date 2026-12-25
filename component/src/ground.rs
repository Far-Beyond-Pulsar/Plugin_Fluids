//! What is solid in the level, as the fluid world asks for it.
//!
//! The fluid world's axes are the ground's two and then height; the engine's
//! height is Y. Only [`to_sim`] and [`to_world`] know that. On a planet
//! ([`crate::globes`]) both have the planet's own frame, and height is out of
//! its middle: its ground is its own source's, and the others say what they
//! have standing there.

use std::collections::BTreeMap;
use std::sync::Arc;

use fluids_sim::{Area, Ball, Cell, CellRect, CellSize, Columns, Land, SOLID, Span, Terrain, depth, metres};
use glam::DVec3;
use pulsar_solids::round::{FACES, RoundArea};
use pulsar_solids::{ColumnArea, PlacedSource, Region, SolidColumns, SolidSource};

use crate::globes::{Globe, Globes};

/// A point of the engine's in the fluid world's axes, or back.
pub fn to_sim([x, y, z]: [f64; 3]) -> [f64; 3] {
    [x, z, y]
}

/// A point of the fluid world's in the engine's axes.
pub fn to_world(point: [f64; 3]) -> [f64; 3] {
    to_sim(point)
}

/// One source, as [`pulsar_solids::sources`] gives it.
pub type Source = (&'static str, PlacedSource);

/// Whether two lists name the same sources.
pub fn same(a: &[Source], b: &[Source]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|((name, a), (other, b))| name == other && a.id == b.id && Arc::ptr_eq(&a.source, &b.source))
}

/// A change of the ground.
#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    pub area: Area,
    /// Between which heights it was dug or filled in. None where all of it is
    /// other ground: it was not known before, or it moved.
    pub heights: Option<[f64; 2]>,
}

impl From<Area> for Change {
    fn from(area: Area) -> Self {
        Self { area, heights: None }
    }
}

/// The level's solid things, joined.
#[derive(Default)]
pub struct Ground {
    /// Those that are no planet, and which of their changes were heard.
    sources: Vec<(Arc<dyn SolidSource>, u64)>,
    globes: Arc<Globes>,
    /// Which changes of each planet's own ground were heard, in their order.
    heard: Vec<u64>,
    /// Sources came or went since the last [`Self::changes`].
    replaced: bool,
}

impl Ground {
    pub fn globes(&self) -> &Arc<Globes> {
        &self.globes
    }

    /// The scene's solid things from now on, and which of them are planets.
    pub fn set(&mut self, sources: Option<Vec<Source>>, globes: Option<Arc<Globes>>) {
        if let Some(globes) = globes {
            let before = |globe: &Globe| {
                let mut known = self.globes.all().iter().zip(&self.heard);
                let is_it = |old: &Globe| {
                    (old.id, old.ball) == (globe.id, globe.ball) && Arc::ptr_eq(&old.source, &globe.source)
                };
                known.find(|(old, _)| is_it(old)).map_or(0, |(_, heard)| *heard)
            };
            self.heard = globes.all().iter().map(before).collect();
            self.globes = globes;
        }
        if let Some(sources) = sources {
            self.sources = sources.into_iter().map(|(_, placed)| (placed.source, 0)).collect();
            self.replaced = true;
        }
        let globes = &self.globes;
        let is_globe =
            |source: &Arc<dyn SolidSource>| globes.all().iter().any(|globe| Arc::ptr_eq(&globe.source, source));
        self.sources.retain(|(source, _)| !is_globe(source));
    }

    /// Where the ground changed since the last call.
    pub fn changes(&mut self, cell: CellSize) -> Vec<Change> {
        let mut regions = Vec::new();
        for (source, cursor) in &mut self.sources {
            *cursor = source.changes(*cursor, &mut regions);
        }
        let everywhere = std::mem::take(&mut self.replaced) || regions.contains(&Region::EVERYWHERE);
        let mut changes = Vec::new();
        if everywhere {
            changes.push(Area::PLANE.into());
        } else {
            changes.extend(regions.iter().map(|region| flat(region, cell)));
        }
        for (globe, cursor) in self.globes.all().iter().zip(&mut self.heard) {
            let mut own = Vec::new();
            *cursor = globe.source.block_changes(*cursor, &mut own);
            if everywhere || own.contains(&Region::EVERYWHERE) {
                changes.push(Area::whole(globe.id).into());
                continue;
            }
            own.extend(regions.iter().map(|region| globe.place.around(region)));
            changes.extend(own.iter().filter_map(|region| round(region, globe)));
        }
        changes
    }

    /// A rectangle of columns on a planet.
    fn columns_of(&self, globe: &Globe, area: CellRect, out: &mut Columns) -> bool {
        // Those past a face's side are the next face's, and a face at a time
        // is asked for.
        let cells: Vec<Cell> = area.cells().map(|cell| globe.ball.nearest_column(cell)).collect();
        let mut faces: BTreeMap<Land, Face> = BTreeMap::new();
        for cell in &cells {
            faces.entry(cell.land).or_insert_with(|| Face::at(*cell)).hold(*cell);
        }
        for face in faces.values_mut() {
            let area = face.area(&globe.ball);
            let mut solids = SolidColumns::default();
            let others =
                |(source, _): &(Arc<dyn SolidSource>, u64)| source.columns_around(&globe.place, &area, &mut solids);
            let known = self.sources.iter().all(others) && globe.source.round_columns(&area, &mut solids);
            if !known || solids.is_empty() {
                return false;
            }
            solids.open(area.len(), |open| {
                face.columns.push(
                    open.iter()
                        .map(|span| open_span(span.map(|far| far - globe.ball.radius))),
                );
            });
        }
        for cell in cells {
            out.push(faces[&cell.land].column(cell).iter().copied());
        }
        true
    }
}

fn open_span([floor, ceiling]: [f64; 2]) -> Span {
    let ceiling = if ceiling == f64::INFINITY {
        SOLID
    } else {
        depth(ceiling)
    };
    Span {
        floor: depth(floor),
        ceiling,
    }
}

/// A rectangle of columns on one face of a planet.
struct Face {
    land: Land,
    min: [i32; 2],
    max: [i32; 2],
    /// As [`Self::area`] has them.
    columns: Columns,
    /// Which axis of the area each of the face's is, and whether it runs the
    /// other way.
    lies: [(usize, bool); 2],
}

impl Face {
    fn at(Cell { land, x, y }: Cell) -> Self {
        Self {
            land,
            min: [x, y],
            max: [x, y],
            columns: Columns::default(),
            lies: [(0, false), (1, false)],
        }
    }

    fn hold(&mut self, Cell { x, y, .. }: Cell) {
        self.min = [self.min[0].min(x), self.min[1].min(y)];
        self.max = [self.max[0].max(x), self.max[1].max(y)];
    }

    fn size(&self) -> [u32; 2] {
        [0, 1].map(|axis| self.max[axis].abs_diff(self.min[axis]) + 1)
    }

    /// The columns as [`pulsar_solids::round`] counts them: its faces are the
    /// same, and their axes run other ways.
    fn area(&mut self, ball: &Ball) -> RoundArea {
        let [out, own @ ..] = self.land.axes().expect("a face of a ball").map(DVec3::from_array);
        let is_it = |face: &[DVec3; 3]| face[0].dot(out) > 0.5;
        let face = FACES.iter().position(is_it).expect("six faces");
        let [_, theirs @ ..] = FACES[face];
        self.lies = own.map(|axis| {
            let along = usize::from(theirs[0].dot(axis).abs() < 0.5);
            (along, theirs[along].dot(axis) < 0.0)
        });
        let cell = ball.angle();
        let size = self.size();
        let mut area = RoundArea {
            face: face as u8,
            min: [0.0; 2],
            cell,
            size: [0; 2],
        };
        for (axis, (along, back)) in self.lies.into_iter().enumerate() {
            let [first, end] =
                [self.min[axis], self.max[axis] + 1].map(|index| f64::from(index) * cell - RoundArea::EDGE);
            area.min[along] = if back { -end } else { first };
            area.size[along] = size[axis];
        }
        area
    }

    fn column(&self, Cell { x, y, .. }: Cell) -> &[Span] {
        let (size, mut wide, mut place) = (self.size(), 0, [0; 2]);
        for (axis, index) in [x, y].into_iter().enumerate() {
            let (along, back) = self.lies[axis];
            let from = if back { self.max[axis] } else { self.min[axis] };
            place[along] = index.abs_diff(from) as usize;
            if along == 0 {
                wide = size[axis] as usize;
            }
        }
        self.columns.column(place[1] * wide + place[0])
    }
}

fn flat(region: &Region, cell: CellSize) -> Change {
    // A thin one may be between two columns.
    let [min, max] = [region.min - cell.metres(), region.max + cell.metres()];
    Change {
        area: Area::Flat {
            min: [min.x, min.z],
            max: [max.x, max.z],
        },
        heights: Some([region.min.y, region.max.y]),
    }
}

/// A change of a planet in a region of its frame. None when that is farther
/// from its ground than columns reach.
fn round(region: &Region, globe: &Globe) -> Option<Change> {
    let half = (region.max - region.min).length() * 0.5;
    let middle = (region.max + region.min) * 0.5;
    let reaches = middle.length() - half < globe.ball.radius + metres(i32::MAX);
    let nearest = DVec3::ZERO.clamp(region.min, region.max);
    let farthest = region.min.abs().max(region.max.abs());
    reaches.then(|| Change {
        // A thin one may be between two columns.
        area: globe.around(middle, half + globe.ball.cell()),
        heights: Some([nearest, farthest].map(|point| point.length() - globe.ball.radius)),
    })
}

impl Terrain for Ground {
    fn columns(&self, area: CellRect, cell: CellSize, out: &mut Columns) -> bool {
        if let Some((ball, _)) = area.land.on_ball() {
            return self
                .globes
                .get(ball)
                .is_some_and(|globe| self.columns_of(globe, area, out));
        }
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
            solids.open(area.len(), |open| out.push(open.iter().copied().map(open_span)));
        }
        known
    }
}
