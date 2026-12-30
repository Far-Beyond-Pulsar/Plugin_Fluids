//! A world as it is kept: what of it is not as its bodies were made.
//!
//! A [`Saved`] is taken with [`World::saved`] and put in an empty world with
//! [`World::restore`]. It holds a square of 32 x 32 columns or nothing, so a
//! lake nobody touched is not in it, however large, and a host can keep each
//! square by itself. Amounts are kept to the last unit. Motion and the floors
//! are kept to what a player could see: the ground is there again before the
//! fluid is.
//!
//! [`World::saved`]: crate::World::saved
//! [`World::restore`]: crate::World::restore

use std::collections::BTreeMap;
use std::sync::Arc;

use crate::air::{BrickKey, SavedBrick};
use crate::area::Area;
use crate::body::{BodyId, BodySpec, Rest, Stage, Supply};
use crate::contents::Contents;
use crate::fluid::FluidId;
use crate::grid::{Ball, BallId, Land};
use crate::kernel::N;
use crate::tile::TileKey;
use crate::units::{Amount, CellSize, HEIGHT_LIMIT, metres};
use crate::world::DryPlaces;

/// The columns of a square.
pub(crate) const COLUMNS: usize = N * N;
/// Depth units in a step of a saved floor: 8 mm. It only says which span of
/// a column the fluid is in.
const FLOOR_STEP: i32 = 1 << 10;
/// Steps of a saved speed in a metre per second.
const SPEED_STEPS: f32 = 256.0;
/// Metres. A body is read with no box wider or farther out than this.
const FARTHEST: f64 = 1.0e7;
const WIDEST: f64 = 2.0e5;
/// Marks a saved square that says where it was dry.
const HAS_DRY: u8 = 8;
/// The most parts one mixture is read with.
const MOST_FLUIDS: usize = 64;

/// Everything that is not as the bodies of a world were made.
#[derive(Clone, Debug, PartialEq)]
pub struct Saved {
    pub cell: CellSize,
    /// The balls some of it is on.
    pub balls: BTreeMap<BallId, Ball>,
    pub bodies: BTreeMap<BodyId, SavedBody>,
    pub squares: BTreeMap<TileKey, SavedSquare>,
    /// The air with gas or fire in it.
    pub bricks: BTreeMap<BrickKey, SavedBrick>,
}

/// A body that is not as it was made. Its id is the one it had: squares name
/// it by that.
#[derive(Clone, Debug, PartialEq)]
pub struct SavedBody {
    pub spec: BodySpec,
    /// It came from fluid that settled, and nobody made it.
    pub found: bool,
    pub(crate) contents: Contents,
    pub(crate) level: i32,
    /// How deep it is, so that its level is known before its ground is.
    pub(crate) stage: Stage,
    /// The squares it never filled, for their ground was not known.
    pub(crate) unfilled: Vec<TileKey>,
}

/// How a body stands: what it is, and its level, without its squares.
#[derive(Clone, Debug, PartialEq)]
pub struct Standing {
    pub spec: BodySpec,
    /// It came from fluid that settled, and nobody made it.
    pub found: bool,
    pub(crate) level: i32,
    pub(crate) contents: Contents,
}

/// What a square of the world holds.
#[derive(Clone, Debug, PartialEq)]
pub struct SavedSquare {
    pub(crate) kind: Kind,
    /// Where the seas were not in it before its ground was changed, or water
    /// ran in. None: the ground says so.
    pub(crate) dry: Option<Arc<DryPlaces>>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Kind {
    /// Nothing, where a body once filled it.
    Dry,
    Rest(Rest),
    Tile(SavedTile),
    /// What the bodies there made of it.
    AsMade,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SavedTile {
    pub awake: bool,
    pub home: Option<BodyId>,
    pub layers: Vec<SavedLayer>,
}

/// The columns of a sheet, row by row without the ring around them.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SavedLayer {
    pub fluid: FluidId,
    /// In steps of 8 mm, and zero for a column that is not kept.
    floor: Box<[i32; COLUMNS]>,
    pub depth: Box<[i32; COLUMNS]>,
    pub carried: Vec<(FluidId, Box<[i32; COLUMNS]>)>,
    pub motion: Option<Box<Motion>>,
}

/// How a layer moves: the speeds through each column's left and near face, and
/// its foam.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Motion {
    vx: [i16; COLUMNS],
    vy: [i16; COLUMNS],
    foam: [u8; COLUMNS],
}

impl SavedLayer {
    pub fn new(fluid: FluidId) -> Self {
        Self {
            fluid,
            floor: Box::new([0; COLUMNS]),
            depth: Box::new([0; COLUMNS]),
            carried: Vec::new(),
            motion: None,
        }
    }

    /// Whether a column has fluid, or some on its way in: a face belongs to
    /// the column behind it, dry or not.
    pub fn keeps(&self, column: usize) -> bool {
        let moves = |motion: &Motion| (motion.vx[column], motion.vy[column]) != (0, 0);
        self.depth[column] > 0 || self.motion.as_deref().is_some_and(moves)
    }

    pub fn set_floor(&mut self, column: usize, floor: i32) {
        self.floor[column] = floor.div_euclid(FLOOR_STEP);
    }

    /// About where a column's floor was: at it, or up to a step below.
    pub fn floor(&self, column: usize) -> i32 {
        self.floor[column].saturating_mul(FLOOR_STEP)
    }

    /// Whether `floor` is the one a column was saved with.
    pub fn stands_on(&self, column: usize, floor: i32) -> bool {
        self.floor[column] == floor.div_euclid(FLOOR_STEP)
    }
}

impl Motion {
    pub fn still() -> Box<Self> {
        Box::new(Self {
            vx: [0; COLUMNS],
            vy: [0; COLUMNS],
            foam: [0; COLUMNS],
        })
    }

    pub fn set(&mut self, column: usize, [vx, vy, foam]: [f32; 3]) {
        let speed = |v: f32| (v * SPEED_STEPS).round() as i16;
        self.vx[column] = speed(vx);
        self.vy[column] = speed(vy);
        self.foam[column] = (foam * 255.0).round() as u8;
    }

    pub fn get(&self, column: usize) -> [f32; 3] {
        [
            f32::from(self.vx[column]) / SPEED_STEPS,
            f32::from(self.vy[column]) / SPEED_STEPS,
            f32::from(self.foam[column]) / 255.0,
        ]
    }
}

impl SavedTile {
    /// The depth units it holds of each fluid.
    pub fn for_each_fluid(&self, mut visit: impl FnMut(FluidId, i64)) {
        let sum = |depth: &[i32; COLUMNS]| depth.iter().map(|&h| i64::from(h)).sum::<i64>();
        for layer in &self.layers {
            let mut own = sum(&layer.depth);
            for (fluid, depth) in &layer.carried {
                own -= sum(depth);
                visit(*fluid, sum(depth));
            }
            visit(layer.fluid, own);
        }
    }
}

impl SavedSquare {
    /// The body whose resting water it is, or whose water it returns to.
    pub fn body(&self) -> Option<BodyId> {
        match &self.kind {
            Kind::Dry | Kind::AsMade => None,
            Kind::Rest(rest) => Some(rest.body),
            Kind::Tile(tile) => tile.home,
        }
    }

    /// Whether it was in motion.
    pub fn moves(&self) -> bool {
        matches!(&self.kind, Kind::Tile(tile) if tile.awake)
    }

    /// Gives it to a body of another world, in place of the one it had.
    pub fn keep_in(&mut self, id: BodyId) {
        match &mut self.kind {
            Kind::Dry | Kind::AsMade => {}
            Kind::Rest(rest) => rest.body = id,
            Kind::Tile(tile) => tile.home = Some(id),
        }
    }

    /// Names every fluid in it anew: a fluid is a place in a list, and the
    /// list may be another by now.
    pub fn rename(&mut self, name: impl Fn(FluidId) -> FluidId) {
        if let Kind::Tile(tile) = &mut self.kind {
            for layer in &mut tile.layers {
                layer.fluid = name(layer.fluid);
                // Two that are one now are one part of the column.
                let mut carried: Vec<(FluidId, Box<[i32; COLUMNS]>)> = Vec::new();
                for (fluid, depth) in std::mem::take(&mut layer.carried) {
                    let fluid = name(fluid);
                    if fluid == layer.fluid {
                        continue;
                    }
                    match carried.iter_mut().find(|other| other.0 == fluid) {
                        Some((_, sum)) => sum.iter_mut().zip(depth.iter()).for_each(|(a, b)| *a += b),
                        None => carried.push((fluid, depth)),
                    }
                }
                layer.carried = carried;
            }
        }
    }

    pub fn write(&self, out: &mut Vec<u8>) {
        let mut out = Writer(out);
        let kind = match &self.kind {
            Kind::Dry => 0,
            Kind::Rest(_) => 1,
            Kind::Tile(tile) => 2 + u8::from(tile.awake),
            Kind::AsMade => 4,
        };
        out.byte(kind | if self.dry.is_some() { HAS_DRY } else { 0 });
        if let Some(dry) = &self.dry {
            dry.write(&mut out);
        }
        match &self.kind {
            Kind::Dry | Kind::AsMade => {}
            Kind::Rest(rest) => {
                rest.write(&mut out);
            }
            Kind::Tile(tile) => {
                out.count(tile.home.map_or(0, |home| home.0 as usize + 1));
                out.count(tile.layers.len());
                for layer in &tile.layers {
                    layer.write(&mut out);
                }
            }
        }
    }

    /// Reads a square and leaves what follows it in `bytes`. None when they
    /// are not one.
    pub fn read(bytes: &mut &[u8]) -> Option<Self> {
        let mut from = Reader(bytes);
        let first = from.byte()?;
        let dry = match first & HAS_DRY {
            0 => None,
            _ => Some(Arc::new(DryPlaces::read(&mut from)?)),
        };
        let kind = match first & !HAS_DRY {
            0 => Kind::Dry,
            1 => Kind::Rest(Rest::read(&mut from)?),
            kind @ (2 | 3) => {
                let home = from.count(u32::MAX as usize)?;
                let layers = from.count(usize::from(crate::tile::NONE))?;
                Kind::Tile(SavedTile {
                    awake: kind == 3,
                    home: home.checked_sub(1).map(|id| BodyId(id as u32)),
                    layers: (0..layers)
                        .map(|_| SavedLayer::read(&mut from))
                        .collect::<Option<_>>()?,
                })
            }
            4 => Kind::AsMade,
            _ => return None,
        };
        Some(Self { kind, dry })
    }
}

impl SavedLayer {
    fn write(&self, out: &mut Writer) {
        out.count(usize::from(self.fluid.0));
        for row in 0..N {
            let kept = (0..N).filter(|i| self.keeps(row * N + i));
            out.word(kept.fold(0, |mask, i| mask | 1 << i));
        }
        // A floor is near the one before, and a depth is what reaches the
        // same surface.
        let (mut floor, mut surface) = (0, 0);
        for column in (0..COLUMNS).filter(|&c| self.keeps(c)) {
            out.number(i64::from(self.floor[column]) - floor);
            floor = i64::from(self.floor[column]);
            let bed = floor * i64::from(FLOOR_STEP);
            out.number(i64::from(self.depth[column]) - (surface - bed));
            surface = bed + i64::from(self.depth[column]);
        }
        out.count(self.carried.len());
        for (fluid, depth) in &self.carried {
            out.count(usize::from(fluid.0));
            for column in (0..COLUMNS).filter(|&c| self.keeps(c)) {
                out.number(i64::from(depth[column]));
            }
        }
        out.byte(u8::from(self.motion.is_some()));
        if let Some(motion) = &self.motion {
            for speeds in [&motion.vx, &motion.vy] {
                let mut before = 0;
                for &speed in speeds {
                    out.number(i64::from(speed) - before);
                    before = i64::from(speed);
                }
            }
            motion.foam.iter().for_each(|&foam| out.byte(foam));
        }
    }

    fn read(from: &mut Reader) -> Option<Self> {
        let mut layer = Self::new(from.fluid()?);
        let mut kept = [0; N];
        for row in &mut kept {
            *row = from.word()?;
        }
        let is_kept = |column: usize| kept[column / N] >> (column % N) & 1 == 1;
        let (mut floor, mut surface) = (0i64, 0i64);
        for column in (0..COLUMNS).filter(|&c| is_kept(c)) {
            floor = floor.checked_add(from.number()?)?;
            let bed = floor.checked_mul(i64::from(FLOOR_STEP))?;
            let depth = from.number()?.checked_add(surface.checked_sub(bed)?)?;
            surface = bed.checked_add(depth)?;
            let limit = i64::from(HEIGHT_LIMIT);
            if bed.abs() > limit || !(0..=2 * limit).contains(&depth) {
                return None;
            }
            layer.floor[column] = floor as i32;
            layer.depth[column] = i32::try_from(depth).ok()?;
        }
        let mut left = layer.depth.clone();
        for _ in 0..from.count(MOST_FLUIDS)? {
            let fluid = from.fluid()?;
            let known = |other: &(FluidId, _)| other.0 == fluid;
            if fluid == layer.fluid || layer.carried.iter().any(known) {
                return None;
            }
            let mut depth = Box::new([0; COLUMNS]);
            for column in (0..COLUMNS).filter(|&c| is_kept(c)) {
                depth[column] = i32::try_from(from.number()?).ok()?;
                if !(0..=left[column]).contains(&depth[column]) {
                    return None;
                }
                left[column] -= depth[column];
            }
            layer.carried.push((fluid, depth));
        }
        if from.byte()? == 1 {
            let mut motion = Motion::still();
            for speeds in [&mut motion.vx, &mut motion.vy] {
                let mut before = 0i64;
                for speed in speeds {
                    before = before.checked_add(from.number()?)?;
                    *speed = i16::try_from(before).ok()?;
                }
            }
            for foam in &mut motion.foam {
                *foam = from.byte()?;
            }
            layer.motion = Some(motion);
        }
        Some(layer)
    }
}

impl SavedBody {
    /// What it holds at rest.
    pub fn contents(&self) -> &Contents {
        &self.contents
    }

    fn standing(&self) -> Standing {
        Standing {
            spec: self.spec.clone(),
            found: self.found,
            level: self.level,
            contents: self.contents.clone(),
        }
    }

    /// See [`SavedSquare::rename`].
    pub fn rename(&mut self, name: impl Fn(FluidId) -> FluidId) {
        let mut standing = self.standing();
        standing.rename(name);
        Standing {
            spec: self.spec,
            contents: self.contents,
            ..
        } = standing;
    }

    pub fn write(&self, out: &mut Vec<u8>) {
        self.standing().write(out);
        let mut out = Writer(out);
        self.stage.write(&mut out);
        out.count(self.unfilled.len());
        for key in &self.unfilled {
            if matches!(self.spec.area, Area::Round { .. }) {
                out.count(key.land.number() as usize);
            }
            out.number(i64::from(key.x));
            out.number(i64::from(key.y));
        }
    }

    /// Reads a body and leaves what follows it in `bytes`. None when they are
    /// not one.
    pub fn read(bytes: &mut &[u8]) -> Option<Self> {
        let Standing {
            spec,
            found,
            level,
            contents,
        } = Standing::read(bytes)?;
        let mut from = Reader(bytes);
        let stage = Stage::read(&mut from)?;
        let unfilled = (0..from.count(from.0.len())?)
            .map(|_| {
                let land = match spec.area {
                    Area::Flat { .. } => Land::PLANE,
                    Area::Round { .. } => Land::of_number(from.count(u32::MAX as usize)? as u32)?,
                };
                let mut index = || i32::try_from(from.number()?).ok();
                Some(TileKey {
                    land,
                    x: index()?,
                    y: index()?,
                })
            })
            .collect::<Option<_>>()?;
        Some(Self {
            spec,
            found,
            contents,
            level,
            stage,
            unfilled,
        })
    }
}

impl Standing {
    /// Metres its level is from another's.
    pub fn off(&self, other: &Self) -> f64 {
        metres((self.level - other.level).abs())
    }

    /// Whether it is of the same fluids as another, whatever the amounts.
    pub fn is_alike(&self, other: &Self) -> bool {
        self.contents
            .parts()
            .map(|part| part.0)
            .eq(other.contents.parts().map(|part| part.0))
    }

    /// See [`SavedSquare::rename`].
    pub fn rename(&mut self, name: impl Fn(FluidId) -> FluidId) {
        self.spec.fluid = name(self.spec.fluid);
        let mut contents = Contents::default();
        for (fluid, amount) in self.contents.parts() {
            contents.add(name(fluid), amount);
        }
        self.contents = contents;
    }

    pub fn write(&self, out: &mut Vec<u8>) {
        let mut out = Writer(out);
        let spec = &self.spec;
        let round = matches!(spec.area, Area::Round { .. });
        out.byte(
            u8::from(self.found)
                | u8::from(spec.supply == Supply::Endless) << 1
                | u8::from(round) << 2
                | u8::from(spec.is_sea()) << 3,
        );
        out.count(usize::from(spec.fluid.0));
        let mut metres = |parts: &[f64]| parts.iter().for_each(|part| out.0.extend(part.to_le_bytes()));
        match &spec.area {
            Area::Flat { min, max } => [min, max].into_iter().for_each(|corner| metres(corner)),
            Area::Round {
                middle, along, half, ..
            } => {
                [middle, along].into_iter().for_each(|way| metres(way));
                metres(half);
            }
        }
        metres(&[spec.bottom, spec.level]);
        if let Area::Round { ball, .. } = spec.area {
            out.count(ball.0 as usize);
        }
        out.number(i64::from(self.level));
        out.count(self.contents.parts().count());
        for (fluid, amount) in self.contents.parts() {
            out.count(usize::from(fluid.0));
            out.number(amount.0);
        }
    }

    /// Reads one and leaves what follows it in `bytes`. None when they are not
    /// one.
    pub fn read(bytes: &mut &[u8]) -> Option<Self> {
        let mut from = Reader(bytes);
        let flags = from.byte()?;
        let fluid = from.fluid()?;
        let supply = match (flags & 2 != 0, flags & 8 != 0) {
            (false, false) => Supply::Own,
            (true, false) => Supply::Endless,
            (false, true) => Supply::Sea,
            (true, true) => return None,
        };
        let is_sea = supply == Supply::Sea;
        let mut number = || Some(f64::from_le_bytes(from.bytes()?)).filter(|value| !value.is_nan());
        // A sea has no end, and nobody walks over all of it.
        let mut end = || number().filter(|value| is_sea || value.abs() <= FARTHEST);
        let mut area = if flags & 4 == 0 {
            let [x0, y0, x1, y1] = [end()?, end()?, end()?, end()?];
            if !is_sea && (x1 - x0).max(y1 - y0) > WIDEST {
                return None;
            }
            Area::Flat {
                min: [x0, y0],
                max: [x1, y1],
            }
        } else {
            let middle = [end()?, end()?, end()?];
            let along = [end()?, end()?, end()?];
            let half = [end()?, end()?];
            let is_way = |way: [f64; 3]| (way.iter().map(|part| part * part).sum::<f64>() - 1.0).abs() < 1.0e-6;
            if (!is_sea && half[0].max(half[1]) > WIDEST / 2.0) || !is_way(middle) || !is_way(along) {
                return None;
            }
            Area::Round {
                ball: BallId(0),
                middle,
                along,
                half,
            }
        };
        let mut metres = || number().filter(|value| value.abs() <= FARTHEST);
        let (bottom, level) = (metres()?, metres()?);
        if let Area::Round { ball, .. } = &mut area {
            *ball = BallId(from.count(BallId::END as usize - 1)? as u32);
        }
        let spec = BodySpec {
            fluid,
            area,
            bottom,
            level,
            supply,
        };
        let level = i32::try_from(from.number()?).ok()?;
        let mut contents = Contents::default();
        for _ in 0..from.count(MOST_FLUIDS)? {
            let (fluid, amount) = (from.fluid()?, Amount(from.number()?));
            // Only an endless body can owe.
            if amount.0 < 0 && !spec.is_endless() {
                return None;
            }
            contents.add(fluid, amount);
        }
        (level.abs() <= HEIGHT_LIMIT).then_some(Self {
            spec,
            found: flags & 1 != 0,
            level,
            contents,
        })
    }
}

/// Writes numbers, small ones in few bytes.
pub(crate) struct Writer<'a>(pub &'a mut Vec<u8>);

impl Writer<'_> {
    pub fn byte(&mut self, byte: u8) {
        self.0.push(byte);
    }

    pub fn word(&mut self, word: u32) {
        self.0.extend(word.to_le_bytes());
    }

    pub fn count(&mut self, count: usize) {
        self.unsigned(count as u64);
    }

    fn unsigned(&mut self, mut left: u64) {
        while left >= 0x80 {
            self.0.push(left as u8 | 0x80);
            left >>= 7;
        }
        self.0.push(left as u8);
    }

    pub fn number(&mut self, number: i64) {
        self.unsigned(((number << 1) ^ (number >> 63)) as u64);
    }
}

/// Reads what a [`Writer`] wrote, and None from anything else.
pub(crate) struct Reader<'a, 'b>(pub &'a mut &'b [u8]);

impl Reader<'_, '_> {
    pub fn bytes<const LEN: usize>(&mut self) -> Option<[u8; LEN]> {
        let (first, rest) = self.0.split_first_chunk::<LEN>()?;
        *self.0 = rest;
        Some(*first)
    }

    pub fn byte(&mut self) -> Option<u8> {
        self.bytes::<1>().map(|[byte]| byte)
    }

    pub fn word(&mut self) -> Option<u32> {
        self.bytes().map(u32::from_le_bytes)
    }

    fn unsigned(&mut self) -> Option<u64> {
        let mut value = 0u64;
        for shift in (0..64).step_by(7) {
            let byte = self.byte()?;
            value |= u64::from(byte & 0x7f) << shift;
            if byte < 0x80 {
                return Some(value);
            }
        }
        None
    }

    /// A count of at most `most`.
    pub fn count(&mut self, most: usize) -> Option<usize> {
        usize::try_from(self.unsigned()?).ok().filter(|count| *count <= most)
    }

    pub fn number(&mut self) -> Option<i64> {
        let value = self.unsigned()?;
        Some((value >> 1) as i64 ^ -((value & 1) as i64))
    }

    pub fn fluid(&mut self) -> Option<FluidId> {
        self.count(usize::from(u16::MAX)).map(|id| FluidId(id as u16))
    }
}
