//! What is solid in the level, as the fluid world asks for it.
//!
//! The fluid world's axes are the ground's two and then height; the engine's
//! height is Y. Only [`to_sim`] and [`to_world`] know that. On a planet
//! ([`crate::globes`]) both have the planet's own frame, and height is out of
//! its middle: its ground is its own source's, and the others say what they
//! have standing there.

use std::collections::BTreeMap;
use std::sync::Arc;

use fluids_sim::{
    Area, Ball, Block, Cell, CellRect, CellSize, Columns, Door, GroundChange, Land, Pane, SOLID, Span, Spot, Terrain,
    depth, metres,
};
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

/// The level's solid things, joined.
#[derive(Clone, Default)]
pub struct Ground {
    /// Those that are no planet, and which of their changes were heard.
    sources: Vec<(Arc<dyn SolidSource>, u64)>,
    globes: Arc<Globes>,
    /// Which changes of each planet's own ground were heard, in their order.
    heard: Vec<u64>,
    /// Sources came or went since the last [`Self::changes`].
    replaced: bool,
    /// The scene said what is solid in it. Before, no wall is known.
    is_told: bool,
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
            self.is_told = true;
        }
        let globes = &self.globes;
        let is_globe =
            |source: &Arc<dyn SolidSource>| globes.all().iter().any(|globe| Arc::ptr_eq(&globe.source, source));
        self.sources.retain(|(source, _)| !is_globe(source));
    }

    /// Where the ground changed since the last call.
    pub fn changes(&mut self, cell: CellSize) -> Vec<GroundChange> {
        let mut regions = Vec::new();
        for (source, cursor) in &mut self.sources {
            *cursor = source.changes(*cursor, &mut regions);
        }
        let everywhere = std::mem::take(&mut self.replaced) || regions.contains(&Region::EVERYWHERE);
        let mut changes = Vec::new();
        if everywhere {
            changes.push(Area::PLANE.into());
        } else {
            changes.extend(joined(&regions).iter().map(|region| flat(region, cell)));
        }
        for (globe, cursor) in self.globes.all().iter().zip(&mut self.heard) {
            let mut own = Vec::new();
            *cursor = globe.source.block_changes(*cursor, &mut own);
            if everywhere || own.contains(&Region::EVERYWHERE) {
                changes.push(Area::whole(globe.id).into());
                continue;
            }
            own.extend(regions.iter().map(|region| globe.place.around(region)));
            changes.extend(joined(&own).iter().filter_map(|region| round(region, globe, cell)));
        }
        changes
    }

    /// A rectangle of columns on a planet, and what of them.
    fn columns_of(&self, globe: &Globe, area: CellRect, cell: CellSize, what: What, out: &mut Columns) -> bool {
        // Gas has narrower columns than what lies on the ground.
        let ball = globe.ball.with_cell(cell);
        // Those past a face's side are the next face's, and a face at a time
        // is asked for.
        let cells: Vec<Cell> = area.cells().map(|cell| ball.nearest_column(cell)).collect();
        let mut faces: BTreeMap<Land, Face> = BTreeMap::new();
        for cell in &cells {
            faces.entry(cell.land).or_insert_with(|| Face::at(*cell)).hold(*cell);
        }
        for face in faces.values_mut() {
            let area = face.area(&ball);
            let mut solids = SolidColumns::default();
            let others =
                |(source, _): &(Arc<dyn SolidSource>, u64)| source.columns_around(&globe.place, &area, &mut solids);
            let known =
                self.is_told && self.sources.iter().all(others) && globe.source.round_columns(&area, &mut solids);
            if !known || solids.is_empty() {
                return false;
            }
            if let What::Open = what {
                let metres_of = |index: i32| f64::from(index) * ball.cell();
                let block = Block {
                    land: face.land,
                    min: [metres_of(face.min[0]), metres_of(face.min[1]), -DEEP],
                    max: [metres_of(face.max[0] + 1), metres_of(face.max[1] + 1), DEEP],
                };
                self.stand_panes(&block, cell, |column, [low, high]| {
                    let [x, y] = column;
                    let land = face.land;
                    if let Some(index) = face.index(Cell { land, x, y }) {
                        solids.add(index, low + ball.radius, high + ball.radius);
                    }
                });
            }
            what.of(&mut solids, area.len(), ball.radius, &mut face.columns);
        }
        for cell in cells {
            out.push(faces[&cell.land].column(cell).iter().copied());
        }
        true
    }
}

/// Metres over and under a planet's ground at which something thin may stand.
const DEEP: f64 = 2000.0;

/// What of a column is asked for.
#[derive(Clone, Copy)]
enum What {
    Open,
    Solid,
}

impl What {
    /// The spans of `count` columns, as heights over `zero`.
    fn of(self, solids: &mut SolidColumns, count: usize, zero: f64, out: &mut Columns) {
        match self {
            Self::Open => solids.open(count, |open| {
                out.push(open.iter().map(|span| open_span(span.map(|height| height - zero))));
            }),
            Self::Solid => {
                let mut spans: Vec<Span> = Vec::new();
                solids.solid(count, |solids| {
                    spans.clear();
                    for solid in solids {
                        let [floor, ceiling] = [solid.bottom, solid.top].map(|height| depth(height - zero));
                        match spans.last_mut() {
                            // One stands on the other.
                            Some(below) if below.ceiling >= floor => below.ceiling = below.ceiling.max(ceiling),
                            _ => spans.push(Span { floor, ceiling }),
                        }
                    }
                    out.push(spans.iter().copied());
                });
            }
        }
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

    fn column(&self, cell: Cell) -> &[Span] {
        self.columns.column(self.index(cell).expect("one that was asked for"))
    }

    /// Which of the area's columns one of the face's is.
    fn index(&self, Cell { x, y, .. }: Cell) -> Option<usize> {
        let is_in = [x, y]
            .into_iter()
            .enumerate()
            .all(|(axis, index)| (self.min[axis]..=self.max[axis]).contains(&index));
        if !is_in {
            return None;
        }
        let (size, mut wide, mut place) = (self.size(), 0, [0; 2]);
        for (axis, index) in [x, y].into_iter().enumerate() {
            let (along, back) = self.lies[axis];
            let from = if back { self.max[axis] } else { self.min[axis] };
            place[along] = index.abs_diff(from) as usize;
            if along == 0 {
                wide = size[axis] as usize;
            }
        }
        Some(place[1] * wide + place[0])
    }
}

/// Changes that lie together as one, where that takes in little that did not
/// change: a source may tell of one edit in a hundred pieces, and each costs
/// a look at the fluid around it.
fn joined(regions: &[Region]) -> Vec<Region> {
    let volume = |region: &Region| (region.max - region.min).max(DVec3::ZERO).element_product();
    let mut all: Vec<Region> = Vec::new();
    for &(mut region) in regions {
        // What it was joined with may now reach others.
        while let Some((n, both)) = all.iter().enumerate().find_map(|(n, other)| {
            let both = Region {
                min: region.min.min(other.min),
                max: region.max.max(other.max),
            };
            let apart = volume(&region) + volume(other);
            (apart.is_finite() && volume(&both) <= apart).then_some((n, both))
        }) {
            all.swap_remove(n);
            region = both;
        }
        all.push(region);
    }
    all
}

fn flat(region: &Region, cell: CellSize) -> GroundChange {
    // A thin one may be between two columns.
    let [min, max] = [region.min - cell.metres(), region.max + cell.metres()];
    GroundChange {
        area: Area::Flat {
            min: [min.x, min.z],
            max: [max.x, max.z],
        },
        heights: Some([region.min.y, region.max.y]),
    }
}

/// A change of a planet in a region of its frame. None when that is farther
/// from its ground than columns reach.
fn round(region: &Region, globe: &Globe, cell: CellSize) -> Option<GroundChange> {
    let half = (region.max - region.min).length() * 0.5;
    let middle = (region.max + region.min) * 0.5;
    let reaches = middle.length() - half < globe.ball.radius + metres(i32::MAX);
    let nearest = DVec3::ZERO.clamp(region.min, region.max);
    let farthest = region.min.abs().max(region.max.abs());
    reaches.then(|| GroundChange {
        // A thin one may be between two columns.
        area: globe.around(middle, half + cell.metres()),
        heights: Some([nearest, farthest].map(|point| point.length() - globe.ball.radius)),
    })
}

impl Ground {
    /// A rectangle of columns, and what of them. False while something of it
    /// is still loading.
    fn read(&self, area: CellRect, cell: CellSize, what: What, out: &mut Columns) -> bool {
        if let Some((ball, _)) = area.land.on_ball() {
            return self
                .globes
                .get(ball)
                .is_some_and(|globe| self.columns_of(globe, area, cell, what, out));
        }
        let width = cell.metres();
        let first = area.min;
        let area = ColumnArea {
            min: area.min.map(|index| f64::from(index) * width),
            cell: width,
            size: area.size,
        };
        let mut solids = SolidColumns::default();
        let mut sources = self.sources.iter();
        let known = self.is_told
            && sources.all(|(source, _)| source.columns(&area, &mut solids))
            // Nothing can rest where nothing is solid, and what will be may
            // still be loading: a liquid waits for it. A gas needs no ground.
            && (matches!(what, What::Solid) || !solids.is_empty());
        if known && matches!(what, What::Open) {
            let [w, h] = area.size.map(|size| size as i32);
            let far = |axis: usize, count: i32| area.min[axis] + f64::from(count) * width;
            let block = Block {
                land: Land::PLANE,
                min: [far(0, 0), far(1, 0), f64::NEG_INFINITY],
                max: [far(0, w), far(1, h), f64::INFINITY],
            };
            self.stand_panes(&block, cell, |column, [low, high]| {
                let [x, y] = [0, 1].map(|axis| column[axis] - first[axis]);
                if (0..w).contains(&x) && (0..h).contains(&y) {
                    solids.add((y * w + x) as usize, low, high);
                }
            });
        }
        if known {
            what.of(&mut solids, area.len(), 0.0, out);
        }
        known
    }

    /// Calls `stand` with the columns that a wall or a window thinner than one
    /// stands in: their middles may miss it.
    fn stand_panes(&self, block: &Block, cell: CellSize, mut stand: impl FnMut([i32; 2], [f64; 2])) {
        let mut panes = Vec::new();
        self.panes(block, cell.metres(), &mut panes);
        for pane in panes {
            pane.columns(cell.metres(), &mut stand);
        }
    }

    /// A box over some ground, as a box of the world that holds it.
    fn region(&self, block: &Block) -> Option<Region> {
        let Some((ball, _)) = block.land.on_ball() else {
            return Some(Region {
                min: to_world(block.min).into(),
                max: to_world(block.max).into(),
            });
        };
        let globe = self.globes.get(ball)?;
        let corner = |index: usize| {
            let at = [0, 1, 2].map(|axis| [block.min, block.max][index >> axis & 1][axis]);
            let point = globe.ball.point(Spot { land: block.land, at });
            globe.place.to_world(point.into())
        };
        let first = corner(0);
        let around = Region { min: first, max: first };
        Some((1..8).map(corner).fold(around, |around, at| Region {
            min: around.min.min(at),
            max: around.max.max(at),
        }))
    }

    /// Whether the ground under the middle of an area is there: what of it is
    /// solid is known then, as far as a level tells.
    pub fn is_under(&self, area: &Area, cell: CellSize) -> bool {
        let Area::Flat { min, max } = area else {
            // A planet is its own ground.
            return true;
        };
        let middle = [0, 1].map(|axis| (min[axis] + max[axis]) * 0.5 / cell.metres());
        let one = CellRect {
            land: Land::PLANE,
            min: middle.map(|index| index.floor() as i32),
            size: [1; 2],
        };
        self.columns(one, cell, &mut Columns::default())
    }

    /// What is solid and moves near some boxes, as gas runs into it.
    pub fn doors(&self, blocks: impl IntoIterator<Item = Block>) -> Vec<Door> {
        // One question for each ground: it is asked again every step.
        let mut regions: BTreeMap<Land, Region> = BTreeMap::new();
        for block in blocks {
            let Some(region) = self.region(&block) else { continue };
            let all = regions.entry(block.land).or_insert(region);
            all.min = all.min.min(region.min);
            all.max = all.max.max(region.max);
        }
        let mut doors = Vec::new();
        for (land, region) in regions {
            let mut movers = Vec::new();
            for (source, _) in &self.sources {
                source.movers(&region, &mut movers);
            }
            let globe = land.on_ball().map(|(ball, _)| self.globes.get(ball));
            doors.extend(movers.iter().map(|mover| match globe.flatten() {
                None => Door {
                    land,
                    middle: to_sim(mover.centre.to_array()),
                    half: mover.half.map(|half| to_sim(half.as_dvec3().to_array())),
                },
                Some(globe) => {
                    let middle = globe.place.to_local(mover.centre).to_array();
                    let back = globe.place.rotation.inverse();
                    let half = mover.half.map(|half| (back * half.as_dvec3()).to_array());
                    Door {
                        land,
                        middle: globe.ball.place_on(land, middle),
                        half: half.map(|half| globe.ball.turn_on(land, middle, half)),
                    }
                }
            }));
        }
        // On a planet that turns, a shut door is not in the very same place in
        // each frame, and is no other door.
        let near = |metres: f64| (metres * 256.0).round() / 256.0;
        for door in &mut doors {
            door.middle = door.middle.map(near);
            door.half = door.half.map(|half| half.map(near));
        }
        doors
    }
}

impl Terrain for Ground {
    fn columns(&self, area: CellRect, cell: CellSize, out: &mut Columns) -> bool {
        self.read(area, cell, What::Open, out)
    }

    fn solids(&self, area: CellRect, cell: CellSize, out: &mut Columns) -> bool {
        self.read(area, cell, What::Solid, out)
    }

    fn panes(&self, around: &Block, width: f64, out: &mut Vec<Pane>) {
        let Some(region) = self.region(around) else { return };
        let mut panels = Vec::new();
        for (source, _) in &self.sources {
            source.panels(&region, width as f32, &mut panels);
        }
        let globe = around.land.on_ball().and_then(|(ball, _)| self.globes.get(ball));
        out.extend(panels.iter().map(|panel| {
            Pane(panel.corners.map(|corner| {
                match globe {
                    None => to_sim(corner.to_array()),
                    Some(globe) => globe
                        .ball
                        .place_on(around.land, globe.place.to_local(corner).to_array()),
                }
            }))
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A trench told in pieces is a few changes, and holds every piece; what
    /// is apart stays apart, and what has no end is not joined.
    #[test]
    fn changes_that_lie_together_are_one() {
        let piece = |x: f64, y: f64| Region::around(DVec3::new(x, y, 0.0), DVec3::splat(4.0));
        let mut pieces: Vec<Region> = (0..100).map(|n| piece(f64::from(n % 10), f64::from(n / 10))).collect();
        pieces.push(piece(100.0, 0.0));
        let whole = joined(&pieces);
        assert_eq!(whole.len(), 2, "{whole:?}");
        assert!(pieces.iter().all(|piece| whole.iter().any(|all| all.holds(piece))));
        let deep = Region {
            min: DVec3::new(0.0, f64::NEG_INFINITY, 0.0),
            ..piece(0.0, 0.0)
        };
        assert_eq!(joined(&[deep, piece(50.0, 0.0), Region::EVERYWHERE]).len(), 3);
    }
}
