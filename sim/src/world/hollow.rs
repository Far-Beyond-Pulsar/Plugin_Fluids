//! Which places under a sea have none of its water, as the world begins.
//!
//! A sea is in every column of its area whose ground is below its level and
//! open to the sky. Under other ground it is where it can run to: a place
//! there is the sea's when a way leads from it to such a column through open
//! space, all of it below the level. A cave without one is dry, and so is one
//! whose mouth is on land, or that lies behind a sill above the level.
//!
//! That is found when something first comes to a cave, by going along it from
//! square to square ([`Search`]) until the sea is met or the cave ends. What
//! was found is kept for every square on the way. It costs as much as the cave
//! is long, and nothing where there is none.
//!
//! It is about the ground as the world began with it. Where the ground is dug
//! or filled in ([`World::dug`]), or water ran into a dry cave, [`Hollows`]
//! notes what the square was before, and a search goes by that: a cave that
//! was opened is dry behind the opening until the water gets there.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use super::World;
use crate::body::{BodyId, BodySpec};
use crate::grid::{Cell, Grid, Spot};
use crate::kernel::{N, STRIDE};
use crate::saved::{Reader, Writer};
use crate::terrain::{Columns, Span, Terrain};
use crate::tile::{Edge, TileKey};
use crate::units::{HEIGHT_LIMIT, SOLID, depth};

/// The squares of a cave past which it is taken to be open to the sea
/// somewhere: about a square kilometre of them.
const LARGEST_CAVE: usize = 4096;
/// Squares that are searched in a step.
const A_STEP: usize = 64;
/// Those of them whose ground is read in it. To read it takes far longer than
/// all else, so where somebody reads it beside the steps ([`World::ahead`])
/// none of it is.
const READ_A_STEP: usize = 1;
/// Squares around who looks that are first looked at in a step.
const SEEN_A_STEP: usize = 32;
/// The same for squares that somebody asked about.
const ASKED_A_STEP: usize = 8;
/// Steps after which a square that nobody asked about any more is forgotten, or
/// sooner, when so many others were asked about.
const ASKED_FOR: u32 = 10_000;
const MOST_ASKED: usize = 1024;

/// The places of a square under a sea's level that the sea is not in.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct DryPlaces(Vec<(u16, Span)>);

impl DryPlaces {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Those of a column, from 1 to `N` along both axes.
    fn of(&self, [i, j]: [usize; 2]) -> impl Iterator<Item = Span> {
        let column = column(i, j);
        let first = self.0.partition_point(|(other, _)| *other < column);
        let its = self.0[first..].iter().take_while(move |(other, _)| *other == column);
        its.map(|(_, span)| *span)
    }

    /// Whether open space in a column is one of them.
    pub fn has(&self, at: [usize; 2], span: Span) -> bool {
        self.of(at).any(|dry| dry.meets(span))
    }

    /// Whether a height in a column is in one, or at most `slack` under its
    /// floor.
    pub fn holds(&self, at: [usize; 2], height: i32, slack: i32) -> bool {
        self.of(at)
            .any(|dry| dry.floor <= height.saturating_add(slack) && height < dry.ceiling)
    }

    pub fn write(&self, out: &mut Writer) {
        out.count(self.0.len());
        // A floor and a height are near those of the column before.
        let (mut column, mut floor) = (0, 0);
        for (next, span) in &self.0 {
            out.count(usize::from(next - column));
            out.number(i64::from(span.floor) - floor);
            out.count(if span.is_open() {
                0
            } else {
                (span.ceiling - span.floor) as usize
            });
            (column, floor) = (*next, i64::from(span.floor));
        }
    }

    pub fn read(from: &mut Reader) -> Option<Self> {
        let count = from.count(usize::from(u16::MAX))?;
        let mut places = Vec::new();
        let (mut column, mut floor) = (0usize, 0i64);
        let limit = i64::from(HEIGHT_LIMIT);
        for _ in 0..count {
            column += from.count(N * N - 1)?;
            floor = floor.checked_add(from.number()?)?;
            let tall = from.count(2 * HEIGHT_LIMIT as usize)? as i64;
            if column >= N * N || floor.abs() > limit || floor + tall > limit {
                return None;
            }
            let ceiling = if tall == 0 { SOLID } else { (floor + tall) as i32 };
            places.push((
                column as u16,
                Span {
                    floor: floor as i32,
                    ceiling,
                },
            ));
        }
        Some(Self(places))
    }
}

fn column(i: usize, j: usize) -> u16 {
    ((j - 1) * N + i - 1) as u16
}

/// What a square was before the ground there changed or water ran in.
pub(super) struct Kept {
    pub dry: Arc<DryPlaces>,
    /// The ground says something else by now, or the water does. Otherwise it
    /// is only kept while the water is not as it was made.
    pub edited: bool,
    /// Unlike that of any other.
    pub made: u64,
}

/// A square with dry places near who looks at the world.
pub(super) struct Seen {
    pub columns: Arc<Columns>,
    pub made: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Unknown,
    Wet,
    Dry,
}

/// The squares nothing is in that somebody asked about ([`World::sample`]), who
/// is told of the sea until it is known better.
#[derive(Default)]
struct Asked {
    /// Lately, and in the while before that.
    now: HashSet<TileKey>,
    before: HashSet<TileKey>,
    /// Those of them that are to be looked at.
    unseen: VecDeque<TileKey>,
    steps: u32,
}

impl Asked {
    fn has(&self, key: &TileKey) -> bool {
        self.now.contains(key) || self.before.contains(key)
    }

    fn note(&mut self, key: TileKey) {
        if self.now.insert(key) && !self.before.contains(&key) {
            self.unseen.push_back(key);
        }
        if self.now.len() >= MOST_ASKED {
            self.forget_old();
        }
    }

    fn forget_old(&mut self) {
        self.steps = 0;
        self.before = std::mem::take(&mut self.now);
        let before = &self.before;
        self.unseen.retain(|key| before.contains(key));
    }

    fn retain(&mut self, keep: impl Fn(&TileKey) -> bool) {
        self.now.retain(&keep);
        self.before.retain(&keep);
        self.unseen.retain(&keep);
    }

    fn begin_step(&mut self) {
        self.steps += 1;
        if self.steps > ASKED_FOR {
            self.forget_old();
        }
    }
}

pub(super) struct Hollows {
    /// What was found of each [`Parts::groups`] of a square.
    states: HashMap<(BodyId, TileKey), Box<[State]>>,
    /// The dry places of the squares in use that have any.
    found: HashMap<TileKey, Arc<DryPlaces>>,
    kept: BTreeMap<TileKey, Kept>,
    search: Option<Search>,
    /// Squares whose cave goes on into ground that is not known yet.
    blocked: HashSet<TileKey>,
    /// Squares that may be searched yet in this step.
    left: usize,
    /// Those whose ground may be read for that.
    reads: usize,
    /// From which squares the world is looked at.
    eyes: Vec<TileKey>,
    /// The squares around them, nearest first, and up to which they were
    /// looked at.
    near: Vec<TileKey>,
    unseen: Vec<TileKey>,
    seen: BTreeMap<TileKey, Seen>,
    /// Whoever asks only reads the world.
    asked: Mutex<Asked>,
}

impl Default for Hollows {
    fn default() -> Self {
        Self {
            states: HashMap::new(),
            found: HashMap::new(),
            kept: BTreeMap::new(),
            search: None,
            blocked: HashSet::new(),
            left: A_STEP,
            reads: READ_A_STEP,
            eyes: Vec::new(),
            near: Vec::new(),
            unseen: Vec::new(),
            seen: BTreeMap::new(),
            asked: Mutex::default(),
        }
    }
}

impl Hollows {
    pub fn dry(&self, key: TileKey) -> Option<&Arc<DryPlaces>> {
        let kept = self.kept.get(&key).map(|kept| &kept.dry);
        kept.or_else(|| self.found.get(&key)).filter(|dry| !dry.is_empty())
    }

    pub fn kept(&self, key: TileKey) -> Option<&Kept> {
        self.kept.get(&key)
    }

    pub fn all_kept(&self) -> impl Iterator<Item = (&TileKey, &Kept)> {
        self.kept.iter()
    }

    pub fn seen(&self) -> &BTreeMap<TileKey, Seen> {
        &self.seen
    }

    pub fn retain(&mut self, keep: impl Fn(&TileKey) -> bool) {
        self.forget();
        self.found.retain(|key, _| keep(key));
        self.kept.retain(|key, _| keep(key));
        self.seen.retain(|key, _| keep(key));
        self.near.retain(&keep);
        self.unseen.retain(&keep);
        self.eyes.clear();
        self.asked().retain(&keep);
    }

    fn asked(&self) -> MutexGuard<'_, Asked> {
        self.asked.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Somebody asks what is in a square that nothing is in: the next steps
    /// look at it.
    pub fn ask(&self, key: TileKey) {
        self.asked().note(key);
    }

    /// Keeps what is known of the squares in use, and of what was changed.
    pub fn leave(&mut self, is_used: impl Fn(&TileKey) -> bool) {
        let asked = self.asked.get_mut().unwrap_or_else(PoisonError::into_inner);
        self.found
            .retain(|key, _| self.seen.contains_key(key) || asked.has(key) || is_used(key));
        if self.states.len() > 4 * LARGEST_CAVE {
            self.states.clear();
        }
    }

    /// Searches anew from now on: the ground or the seas are others.
    pub fn forget(&mut self) {
        self.states.clear();
        self.blocked.clear();
        self.search = None;
        self.unseen.clone_from(&self.near);
        self.unseen.reverse();
        *self.asked() = Asked::default();
    }

    /// [`Self::forget`], when an area is in what is known of any cave.
    pub fn forget_in(&mut self, meets: impl Fn(&TileKey) -> bool) {
        self.found.retain(|key, _| !meets(key));
        self.asked().retain(|key| !meets(key));
        let in_search = |search: &Search| search.squares.keys().any(&meets);
        if !self.blocked.is_empty()
            || self.states.keys().any(|(_, key)| meets(key))
            || self.search.as_ref().is_some_and(in_search)
            || self.near.iter().any(&meets)
        {
            self.forget();
        }
    }

    /// The squares the next steps read, the first first: where the search goes
    /// on, and those that come into sight or that somebody asked about.
    pub fn ahead(&self) -> impl Iterator<Item = TileKey> {
        let asked: Vec<TileKey> = self.asked().unseen.iter().take(ASKED_A_STEP).copied().collect();
        let front = self.search.iter().flat_map(|search| &search.front);
        let unseen = self.unseen.iter().rev().take(SEEN_A_STEP).copied();
        front.take(A_STEP).map(|(key, _)| *key).chain(unseen).chain(asked)
    }

    pub fn begin_step(&mut self) {
        (self.left, self.reads) = (A_STEP, READ_A_STEP);
        self.asked().begin_step();
    }
}

/// The open space of a square under a level, in groups that hang together
/// there.
struct Parts {
    /// By column, from the lowest, each with its group.
    spans: Vec<(u16, Span, u16)>,
    /// Whether each group has a column in which the sea has its surface.
    groups: Vec<bool>,
    /// Those that go on in the ground beyond each side, by row.
    sides: [Vec<(usize, Span, u16)>; 4],
}

impl Parts {
    fn of(grid: &Grid, spec: &BodySpec, key: TileKey, columns: &Columns) -> Self {
        let (level, bottom) = (depth(spec.level), depth(spec.bottom));
        let ends = spec.area.ends();
        let within: Vec<bool> = if ends {
            key.cells().map(grid.holds(&spec.area)).collect()
        } else {
            vec![true; N * N]
        };
        let mut spans: Vec<(u16, Span, u16)> = Vec::new();
        let mut firsts = [0usize; N * N + 1];
        for (index, is_in) in within.into_iter().enumerate() {
            let (i, j) = (index % N + 1, index / N + 1);
            let its = columns.column(j * (N + 2) + i).iter();
            let filled = its.filter(|span| is_in && span.floor < level && span.ceiling > bottom);
            spans.extend(filled.map(|span| (index as u16, *span, 0)));
            firsts[index + 1] = spans.len();
        }
        // Each points at one before it that it hangs together with.
        let mut to: Vec<usize> = (0..spans.len()).collect();
        fn root(to: &mut [usize], mut of: usize) -> usize {
            while to[of] != of {
                to[of] = to[to[of]];
                of = to[of];
            }
            of
        }
        for own in 0..spans.len() {
            let index = usize::from(spans[own].0);
            let left = (!index.is_multiple_of(N)).then(|| index - 1);
            for beside in [left, index.checked_sub(N)].into_iter().flatten() {
                for other in firsts[beside]..firsts[beside + 1] {
                    if spans[own].1.meets(spans[other].1) {
                        let (a, b) = (root(&mut to, own), root(&mut to, other));
                        to[a.max(b)] = a.min(b);
                    }
                }
            }
        }
        let mut groups: Vec<bool> = Vec::new();
        for own in 0..spans.len() {
            let first = root(&mut to, own);
            if first == own {
                spans[own].2 = groups.len() as u16;
                groups.push(false);
            } else {
                spans[own].2 = spans[first].2;
            }
            let span = spans[own].1;
            // A lake may be placed in a cave: it is where its surface is.
            groups[usize::from(spans[own].2)] |= span.is_open() || ends && span.ceiling > level;
        }
        let mut parts = Self {
            spans,
            groups,
            sides: Default::default(),
        };
        parts.sides = Edge::ALL.map(|edge| {
            let mut side = Vec::new();
            for row in 1..=N {
                let [i, j] = place(edge.beyond(row));
                let beyond = columns.column(j * (N + 2) + i);
                let its = parts.column(place(edge.inside(row))).iter();
                let on = its.filter(|(_, span, _)| beyond.iter().any(|other| other.meets(*span)));
                side.extend(on.map(|(_, span, group)| (row, *span, *group)));
            }
            side
        });
        parts
    }

    /// Those of a column, from 1 to `N` along both axes.
    fn column(&self, [i, j]: [usize; 2]) -> &[(u16, Span, u16)] {
        let column = column(i, j);
        let first = self.spans.partition_point(|(other, ..)| *other < column);
        let count = self.spans[first..].partition_point(|(other, ..)| *other == column);
        &self.spans[first..first + count]
    }
}

/// The column of a cell of a tile's arrays.
fn place(cell: usize) -> [usize; 2] {
    [cell % STRIDE, cell / STRIDE]
}

/// Where a search goes on into a square: columns and what it comes from.
type Entries = Vec<([usize; 2], Span)>;

/// The way along a cave, to find whether it is open to a sea.
struct Search {
    sea: BodyId,
    from: TileKey,
    front: VecDeque<(TileKey, Entries)>,
    /// The squares it was in, and which of their groups it reached.
    squares: HashMap<TileKey, (Parts, Vec<bool>)>,
}

/// How a search went.
enum Went {
    ToItsEnd,
    /// It goes on in the next step.
    Later,
    /// It came to unknown ground, and is given up until that is known.
    NoFarther,
}

/// The ground of some squares before it changed.
pub(super) type Before = HashMap<TileKey, Arc<Columns>>;

impl World {
    /// The seas that may be in a square.
    fn seas_at(&self, key: TileKey) -> Vec<BodyId> {
        let ids = self.seas.ids().iter().copied();
        ids.filter(|id| self.grid.may_meet(&self.sea(*id).spec.area, 0)(key))
            .collect()
    }

    /// Finds the dry places under the seas in a square. None while that is not
    /// known: its ground is not, or the search goes on in the next step.
    pub(super) fn find_dry(&mut self, key: TileKey, before: &Before, terrain: &dyn Terrain) -> Option<Arc<DryPlaces>> {
        if let Some(kept) = self.hollows.kept.get(&key) {
            return Some(kept.dry.clone());
        }
        if self.hollows.blocked.contains(&key) {
            return None;
        }
        let columns = match before.get(&key) {
            Some(columns) => columns.clone(),
            None => self.ground(key, terrain)?,
        };
        let (mut dry, mut wet) = (Vec::new(), Vec::new());
        for sea in self.seas_at(key) {
            let parts = Parts::of(&self.grid, &self.sea(sea).spec, key, &columns);
            for group in 0..parts.groups.len() {
                let is_dry = !parts.groups[group] && !self.is_open(sea, key, (&parts, group), before, terrain)?;
                let to = if is_dry { &mut dry } else { &mut wet };
                let its = parts.spans.iter().filter(|(.., of)| usize::from(*of) == group);
                to.extend(its.map(|(column, span, _)| (*column, *span)));
            }
        }
        // Of two seas one place, it is dry where neither is.
        dry.retain(|place| !wet.contains(place));
        dry.sort_unstable_by_key(|(column, span)| (*column, span.floor));
        dry.dedup();
        let dry = Arc::new(DryPlaces(dry));
        if dry.is_empty() {
            self.hollows.found.remove(&key);
        } else {
            self.hollows.found.insert(key, dry.clone());
        }
        Some(dry)
    }

    /// Whether a group of a square's open space is open to a sea.
    fn is_open(
        &mut self,
        sea: BodyId,
        key: TileKey,
        (parts, group): (&Parts, usize),
        before: &Before,
        terrain: &dyn Terrain,
    ) -> Option<bool> {
        loop {
            let states = self.hollows.states.get(&(sea, key));
            match states.and_then(|states| states.get(group)) {
                Some(State::Wet) => return Some(true),
                Some(State::Dry) => return Some(false),
                Some(State::Unknown) | None => {}
            }
            let (search, is_own) = match self.hollows.search.take() {
                Some(search) => (search, false),
                None => {
                    let spans = parts.spans.iter().filter(|(.., of)| usize::from(*of) == group);
                    let entries = spans.map(|(column, span, _)| {
                        let column = usize::from(*column);
                        ([column % N + 1, column / N + 1], *span)
                    });
                    let search = Search {
                        sea,
                        from: key,
                        front: VecDeque::from([(key, entries.take(1).collect())]),
                        squares: HashMap::new(),
                    };
                    (search, true)
                }
            };
            let from = search.from;
            match self.go_on(search, before, terrain) {
                Went::ToItsEnd => {}
                Went::NoFarther if !is_own && from != key => {}
                Went::NoFarther | Went::Later => return None,
            }
        }
    }

    /// Whether the ground of a square is at hand or may be read in this step.
    fn may_read(&mut self, key: TileKey) -> bool {
        self.known.may_ask(key, &mut self.hollows.reads)
    }

    /// Goes on with a search as far as this step may.
    fn go_on(&mut self, mut search: Search, before: &Before, terrain: &dyn Terrain) -> Went {
        let Some(spec) = self.body(search.sea).map(|body| body.spec.clone()) else {
            return Went::ToItsEnd;
        };
        let state = loop {
            let Some((key, entries)) = search.front.pop_front() else {
                break State::Dry;
            };
            if !search.squares.contains_key(&key) {
                if self.hollows.left == 0 || !(before.contains_key(&key) || self.may_read(key)) {
                    search.front.push_front((key, entries));
                    self.hollows.search = Some(search);
                    return Went::Later;
                }
                self.hollows.left -= 1;
                let columns = before.get(&key).cloned().or_else(|| self.ground(key, terrain));
                let Some(columns) = columns else {
                    self.hollows.blocked.insert(search.from);
                    return Went::NoFarther;
                };
                let parts = Parts::of(&self.grid, &spec, key, &columns);
                let reached = vec![false; parts.groups.len()];
                search.squares.insert(key, (parts, reached));
            }
            if search.squares.len() > LARGEST_CAVE {
                break State::Wet;
            }
            if let Some(state) = self.enter_cave(&mut search, key, &entries) {
                break state;
            }
        };
        for (key, (_, reached)) in search.squares {
            if self.hollows.kept.contains_key(&key) {
                continue;
            }
            let states = self.hollows.states.entry((search.sea, key));
            let states = states.or_insert_with(|| vec![State::Unknown; reached.len()].into());
            for (known, _) in states.iter_mut().zip(reached).filter(|(_, reached)| *reached) {
                *known = state;
            }
        }
        Went::ToItsEnd
    }

    /// Goes into a square of a cave. Returns what the cave is once that is
    /// sure.
    fn enter_cave(&self, search: &mut Search, key: TileKey, entries: &Entries) -> Option<State> {
        let kept = self.hollows.kept.get(&key);
        let states = self.hollows.states.get(&(search.sea, key));
        let (parts, reached) = search.squares.get_mut(&key).expect("one that was read");
        let mut new = Vec::new();
        for (at, from) in entries {
            for (_, span, group) in parts.column(*at).iter().filter(|(_, span, _)| span.meets(*from)) {
                let group = usize::from(*group);
                match kept {
                    // What was dug, or was dry before the water came, is no
                    // way to the sea.
                    Some(kept) if kept.dry.has(*at, *span) => continue,
                    Some(_) => return Some(State::Wet),
                    None => {}
                }
                if parts.groups[group] {
                    reached[group] = true;
                    return Some(State::Wet);
                }
                if let Some(state @ (State::Wet | State::Dry)) = states.and_then(|states| states.get(group)) {
                    return Some(*state);
                }
                if !std::mem::replace(&mut reached[group], true) {
                    new.push(group);
                }
            }
        }
        for edge in Edge::ALL {
            let mut entries = Vec::new();
            let (next, joint) = self.grid.beyond(key, edge);
            for (row, span, group) in &parts.sides[edge as usize] {
                if new.contains(&usize::from(*group)) {
                    entries.push((place(joint.inside(*row)), *span));
                }
            }
            if !entries.is_empty() && self.grid.has(next) {
                search.front.push_back((next, entries));
            }
        }
        None
    }

    /// Puts what a sea has in a square in the world, however long the way along
    /// its caves is.
    pub(super) fn look_now(&mut self, key: TileKey, terrain: &dyn Terrain) {
        let left = (self.hollows.left, self.hollows.reads);
        (self.hollows.left, self.hollows.reads) = (usize::MAX, usize::MAX);
        self.look(key, terrain);
        (self.hollows.left, self.hollows.reads) = left;
    }

    /// [`Self::find_dry`] whatever it takes, of the ground as it was before an
    /// edit. Nothing where that is not known.
    pub(super) fn find_dry_now(&mut self, key: TileKey, before: &Before, terrain: &dyn Terrain) -> Arc<DryPlaces> {
        let left = (self.hollows.left, self.hollows.reads);
        let search = self.hollows.search.take();
        (self.hollows.left, self.hollows.reads) = (usize::MAX, usize::MAX);
        let dry = self.find_dry(key, before, terrain);
        (self.hollows.left, self.hollows.reads) = left;
        // One under way may have been in what is dug now.
        self.hollows.search = search.filter(|search| before.keys().all(|key| !search.squares.contains_key(key)));
        dry.unwrap_or_default()
    }

    /// Notes what a square was, from now on whatever its ground says.
    pub(super) fn keep_dry(&mut self, key: TileKey, dry: DryPlaces) {
        let made = self.touch();
        self.stirred.insert(key);
        for sea in self.seas.ids().to_vec() {
            self.hollows.states.remove(&(sea, key));
        }
        self.hollows.found.remove(&key);
        let kept = Kept {
            dry: Arc::new(dry),
            edited: true,
            made,
        };
        self.hollows.kept.insert(key, kept);
        self.look_from_afar_again(key);
    }

    /// Goes by what the ground says of a square again.
    pub(super) fn forget_dry(&mut self, key: TileKey) {
        for sea in self.seas.ids().to_vec() {
            self.hollows.states.remove(&(sea, key));
        }
        self.hollows.found.remove(&key);
        self.hollows.kept.remove(&key);
        self.look_from_afar_again(key);
    }

    /// The water of a square is not as it was made any more: while it is not,
    /// what it was is kept.
    pub(super) fn keep_as_found(&mut self, key: TileKey) {
        if let Some(dry) = self.hollows.found.remove(&key) {
            let made = self.touch();
            let kept = Kept {
                dry,
                edited: false,
                made,
            };
            self.hollows.kept.insert(key, kept);
        }
    }

    /// The water of a square is as it was made again.
    pub(super) fn is_as_found(&mut self, key: TileKey) {
        if self.hollows.kept.get(&key).is_some_and(|kept| !kept.edited) {
            let kept = self.hollows.kept.remove(&key).expect("looked for");
            self.hollows.found.insert(key, kept.dry);
        }
    }

    fn look_from_afar_again(&mut self, key: TileKey) {
        self.hollows.seen.remove(&key);
        if self.hollows.near.contains(&key) && !self.hollows.unseen.contains(&key) {
            self.hollows.unseen.push(key);
        }
    }

    /// Says from where the world is looked at. Dry places under the seas within
    /// `reach` metres of there are in [`Self::changes`] from the next steps on.
    pub fn see(&mut self, from: &[Spot], reach: f64) {
        let size = self.settings.cell.metres();
        let is_low = |spot: &&Spot| {
            let mut seas = self.seas.ids().iter().map(|id| &self.sea(*id).spec);
            seas.any(|sea| spot.at[2] - reach < sea.level)
        };
        let middles = from.iter().filter(is_low).filter_map(|spot| {
            let [x, y] = [0, 1].map(|axis| (spot.at[axis] / size).floor() as i32);
            self.grid.column(Cell { land: spot.land, x, y })
        });
        let middles: Vec<Cell> = middles.collect();
        let mut eyes: Vec<TileKey> = middles.iter().map(|cell| TileKey::of(*cell)).collect();
        eyes.sort_unstable();
        eyes.dedup();
        if eyes == self.hollows.eyes {
            return;
        }
        let far = (reach / (size * N as f64)).ceil() as i32;
        let mut near = Vec::new();
        for eye in &eyes {
            let [x, y] = eye.origin();
            for (dx, dy) in (-far..=far).flat_map(|dx| (-far..=far).map(move |dy| (dx, dy))) {
                let away = dx * dx + dy * dy;
                let cell = Cell {
                    land: eye.land,
                    x: x + dx * N as i32,
                    y: y + dy * N as i32,
                };
                if away <= far * far
                    && let Some(cell) = self.grid.column(cell)
                {
                    near.push((away, TileKey::of(cell)));
                }
            }
        }
        near.sort_unstable();
        let mut known = HashSet::new();
        near.retain(|(_, key)| known.insert(*key) && !self.seas_at(*key).is_empty());
        let near: Vec<TileKey> = near.into_iter().map(|(_, key)| key).collect();
        let hollows = &mut self.hollows;
        let old: HashSet<TileKey> = std::mem::take(&mut hollows.near).into_iter().collect();
        let left: HashSet<TileKey> = std::mem::take(&mut hollows.unseen).into_iter().collect();
        // The nearest is the last.
        let unseen = near.iter().rev().filter(|key| !old.contains(key) || left.contains(key));
        hollows.unseen = unseen.copied().collect();
        let before = hollows.seen.len();
        hollows.seen.retain(|key, _| known.contains(key));
        let is_less = hollows.seen.len() < before;
        (hollows.near, hollows.eyes) = (near, eyes);
        if is_less {
            self.touch();
        }
    }

    /// Looks at the squares that came into sight, and at those that somebody
    /// asked about.
    pub(super) fn look_about(&mut self, terrain: &dyn Terrain) {
        let mut later = Vec::new();
        for _ in 0..SEEN_A_STEP {
            let Some(key) = self.hollows.unseen.pop() else { break };
            if !self.may_read(key) {
                later.push(key);
                continue;
            }
            let dry = self.find_dry(key, &Before::default(), terrain);
            match dry.and_then(|dry| Some((dry, self.ground(key, terrain)?))) {
                Some((dry, columns)) => {
                    if !dry.is_empty() {
                        let made = self.touch();
                        self.hollows.seen.insert(key, Seen { columns, made });
                    }
                }
                None => later.push(key),
            }
        }
        // Others may be known by now.
        later.reverse();
        self.hollows.unseen.splice(0..0, later);

        let mut asked = self.hollows.asked();
        let most = asked.unseen.len().min(ASKED_A_STEP);
        let due: Vec<TileKey> = asked.unseen.drain(..most).collect();
        drop(asked);
        for key in due {
            if !self.may_read(key) || self.find_dry(key, &Before::default(), terrain).is_none() {
                self.hollows.asked().unseen.push_back(key);
            }
        }
    }

    /// The dry places of a square after an edit, by what it was before, and
    /// whether any of it is under other ground. `was_wet` tells of what was
    /// not known.
    pub(super) fn dry_after(
        &self,
        key: TileKey,
        spec: &BodySpec,
        old: &DryPlaces,
        was_there: impl Fn(Cell, Span) -> bool,
        terrain: &dyn Terrain,
    ) -> Option<(DryPlaces, bool)> {
        let columns = self.ground(key, terrain)?;
        let parts = Parts::of(&self.grid, spec, key, &columns);
        let [x, y] = key.origin();
        let is_dry = |(index, span, _): &&(u16, Span, u16)| {
            let (i, j) = (usize::from(*index) % N, usize::from(*index) / N);
            let cell = Cell {
                land: key.land,
                x: x + i as i32,
                y: y + j as i32,
            };
            old.has([i + 1, j + 1], *span) || !was_there(cell, *span)
        };
        let dry = parts
            .spans
            .iter()
            .filter(is_dry)
            .map(|(index, span, _)| (*index, *span));
        let has_roof = parts.spans.iter().any(|(_, span, _)| !span.is_open());
        Some((DryPlaces(dry.collect()), has_roof))
    }

    /// Whether water stands open to a dry place in a square, or beside it.
    pub(super) fn leaks(
        &mut self,
        key: TileKey,
        spec: &BodySpec,
        dry: &DryPlaces,
        before: &Before,
        terrain: &dyn Terrain,
    ) -> bool {
        let Some(columns) = self.ground(key, terrain) else {
            return false;
        };
        let parts = Parts::of(&self.grid, spec, key, &columns);
        for (index, span, _) in &parts.spans {
            let [i, j] = [usize::from(*index) % N + 1, usize::from(*index) / N + 1];
            let own = dry.has([i, j], *span);
            let differs = |at: [usize; 2]| {
                let mut met = parts.column(at).iter().filter(|(_, other, _)| other.meets(*span));
                met.any(|(_, other, _)| dry.has(at, *other) != own)
            };
            if i < N && differs([i + 1, j]) || j < N && differs([i, j + 1]) {
                return true;
            }
        }
        for edge in Edge::ALL {
            let (next, joint) = self.grid.beyond(key, edge);
            let side = &parts.sides[edge as usize];
            if side.is_empty() || !self.grid.has(next) {
                continue;
            }
            let theirs = self.find_dry_now(next, before, terrain);
            let Some(columns) = self.ground(next, terrain) else {
                continue;
            };
            let beyond = Parts::of(&self.grid, spec, next, &columns);
            for (row, span, _) in side {
                let own = dry.has(place(edge.inside(*row)), *span);
                let at = place(joint.inside(*row));
                let mut met = beyond.column(at).iter().filter(|(_, other, _)| other.meets(*span));
                if met.any(|(_, other, _)| theirs.has(at, *other) != own) {
                    return true;
                }
            }
        }
        false
    }
}
