//! The fluids a level can hold: those every game has ([`builtin`]), and the
//! game's own, each a `.fluid` file of its project ([`file`]).
//!
//! A component, a script or another fluid names one: "lava", or
//! `fluids/slime.fluid`. A file is read when something first names it, and
//! again when it changed. After that its name alone will do: "slime".
//!
//! A fluid's id is its place in the list of this program, which only grows.
//! Whatever leaves the program (a save, a message to a player) names it by its
//! [`reference`].

mod builtin;
pub mod file;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::sync::atomic::{AtomicU64, Ordering};

use fluids_sim::{Burning, Fluid, FluidId, Fluids};
use helio_water_api::SurfaceLook;
use parking_lot::RwLock;
use pulsar_liquids::Liquid;
use pulsar_scenedb::World;

pub use file::{Burns, FluidFile, Look, Value};

pulsar_world_registry::asset_path_type! {
    /// What a component names a fluid by: "water", or the `.fluid` file of one
    /// of the game's own.
    pub FluidName, editor = elsewhere, extensions = ["fluid"]
}

/// The fluid a component starts with.
pub const DEFAULT: &str = "water";
const WATER: FluidId = FluidId(0);
/// What stands for whatever gas there is, where one is asked for by name.
pub const AIR: &str = "air";

/// Fluids of a game's own there may be.
const MOST: usize = 500;

static LIST: LazyLock<RwLock<List>> = LazyLock::new(|| RwLock::new(List::new()));
/// Grows with every fluid that is new or another than it was.
static CHANGES: AtomicU64 = AtomicU64::new(0);
/// Grows when one that was there may look another way.
static LOOKS: AtomicU64 = AtomicU64::new(0);

/// A fluid, but for how it flows.
struct Known {
    /// What it is called in a script: "slime".
    name: String,
    /// Where its file is, and what names it in the project.
    file: Option<(PathBuf, String)>,
    says: FluidFile,
}

struct List {
    flows: Fluids,
    known: Vec<Known>,
    /// The project the names below are of.
    project: Option<String>,
    /// What files were called by, and what came of it.
    asked: HashMap<String, Result<FluidId, String>>,
}

/// Fluids every game has: they are first in every list.
pub(crate) fn built_in() -> usize {
    static COUNT: LazyLock<usize> = LazyLock::new(|| builtin::all().len());
    *COUNT
}

/// The names of the engine's own.
pub fn built_in_names() -> Vec<String> {
    builtin::all().into_iter().map(|(name, _)| name.to_owned()).collect()
}

/// The engine's own of this name, in any case.
pub fn built_in_fluid(name: &str) -> Option<FluidFile> {
    let mut all = builtin::all().into_iter();
    let is_it = |own: &str| own.eq_ignore_ascii_case(name.trim());
    all.find(|(own, _)| is_it(own)).map(|(_, says)| says)
}

fn flow(name: &str, says: &FluidFile, burns: Option<Burning>) -> Fluid {
    Fluid {
        name: name.into(),
        density: says.density,
        viscosity: says.viscosity,
        chezy: says.glide,
        is_gas: says.gas,
        warmth: says.warmth,
        dries: if says.gas { 0.0 } else { says.dries },
        burns,
    }
}

impl List {
    fn new() -> Self {
        let mut list = Self {
            flows: Fluids::new(Vec::new()),
            known: Vec::new(),
            project: None,
            asked: HashMap::new(),
        };
        for (name, says) in builtin::all() {
            list.add(name.into(), None, says);
        }
        for id in 0..list.known.len() {
            list.light(FluidId(id as u16));
        }
        list
    }

    fn add(&mut self, name: String, file: Option<(PathBuf, String)>, says: FluidFile) -> FluidId {
        let id = self.flows.push(flow(&name, &says, None));
        self.known.push(Known { name, file, says });
        id
    }

    /// Finds what a fluid burns to, which may be one that is new, or itself.
    fn light(&mut self, id: FluidId) {
        let Known { name, says, .. } = &self.known[usize::from(id.0)];
        let (name, says) = (name.clone(), says.clone());
        let burns = says.burns.as_ref().and_then(|burns| {
            let into = self.find(&burns.into).and_then(|into| {
                let is_gas = self.flows.is_gas(into);
                is_gas.then_some(into).ok_or(format!("{} is no gas", burns.into))
            });
            let into = into.inspect_err(|error| tracing::error!("the fluid {name} does not burn: {error}"));
            Some(Burning {
                into: into.ok()?,
                makes: burns.makes,
                rate: burns.rate,
                spreads: burns.spreads,
            })
        });
        self.flows.set(id, flow(&name, &says, burns));
    }

    /// The fluid a text names.
    fn find(&mut self, text: &str) -> Result<FluidId, String> {
        let text = text.trim();
        if file::is_file(text) {
            if let Some(known) = self.asked.get(text) {
                return known.clone();
            }
            let found = self
                .read(text)
                .map_err(|error| format!("the fluid \"{text}\" can not be used: {error}"));
            self.asked.insert(text.into(), found.clone());
            return found;
        }
        self.called(text)
            .ok_or_else(|| format!("no fluid is called \"{text}\""))
    }

    /// One of every game, or of this one if its file was read.
    fn called(&self, name: &str) -> Option<FluidId> {
        let is_it = |known: &Known| {
            let here = known.file.as_ref().is_none_or(|(file, _)| self.is_of_project(file));
            here && known.name.eq_ignore_ascii_case(name)
        };
        self.known.iter().position(is_it).map(|id| FluidId(id as u16))
    }

    fn is_of_project(&self, file: &Path) -> bool {
        self.project.as_ref().is_none_or(|project| file.starts_with(project))
    }

    fn read(&mut self, text: &str) -> Result<FluidId, String> {
        let (path, reference) = place(self.project.as_deref(), text).ok_or("there is no such file in the project")?;
        let same = |known: &Known| known.file.as_ref().is_some_and(|(file, _)| *file == path);
        if let Some(id) = self.known.iter().position(same) {
            return Ok(FluidId(id as u16));
        }
        let says = open(&path)?;
        let name = path.file_stem().unwrap_or_default().to_string_lossy().to_lowercase();
        if name.is_empty() || name == AIR {
            return Err(format!("a fluid can not be called \"{name}\""));
        }
        if let Some(other) = self.called(&name) {
            let other = self.known[usize::from(other.0)].file.as_ref();
            let other = other.map_or("every game has".into(), |(_, reference)| format!("is {reference}"));
            return Err(format!("another fluid of this name {other}"));
        }
        if self.known.len() >= built_in() + MOST {
            return Err(format!("there are {MOST} others"));
        }
        let id = self.add(name, Some((path, reference.clone())), says);
        // It may burn to itself, or to one that burns to it.
        self.asked.insert(text.into(), Ok(id));
        self.asked.insert(reference, Ok(id));
        self.light(id);
        CHANGES.fetch_add(1, Ordering::AcqRel);
        Ok(id)
    }

    /// Takes in what the files say now.
    fn read_again(&mut self) {
        self.asked.clear();
        let mut changed = Vec::new();
        for (id, known) in self.known.iter_mut().enumerate() {
            let Some((path, reference)) = &known.file else { continue };
            match open(path) {
                Ok(says) if says == known.says => {}
                Ok(says) if says.gas != known.says.gas => {
                    tracing::error!("{reference} is a gas or a liquid for as long as the program runs");
                }
                Ok(says) => {
                    known.says = says;
                    changed.push(FluidId(id as u16));
                }
                Err(error) => tracing::error!("{reference} stays as it was: {error}"),
            }
        }
        for id in &changed {
            self.light(*id);
        }
        if !changed.is_empty() {
            CHANGES.fetch_add(1, Ordering::AcqRel);
            LOOKS.fetch_add(1, Ordering::AcqRel);
        }
    }
}

/// The file a text names, relative to the project or its `assets` folder, and
/// how the project names it.
pub fn place(project: Option<&str>, text: &str) -> Option<(PathBuf, String)> {
    let path = Path::new(text);
    let there = match project.map(Path::new) {
        Some(project) if !path.is_absolute() => vec![project.join(path), project.join("assets").join(path)],
        _ => vec![path.to_path_buf()],
    };
    let file = there.into_iter().find(|path| engine_fs::virtual_fs::is_file(path))?;
    let inside = project.and_then(|project| file.strip_prefix(project).ok());
    let reference = inside.unwrap_or(&file).to_string_lossy().replace('\\', "/");
    Some((file, reference))
}

fn open(path: &Path) -> Result<FluidFile, String> {
    let bytes = engine_fs::virtual_fs::read_file(path).map_err(|error| error.to_string())?;
    let text = String::from_utf8(bytes).map_err(|_| "it is not a text file")?;
    FluidFile::parse(&text)
}

/// A file of the project changed: a fluid that is one takes it in, also in a
/// game that runs.
pub fn asset_changed(_world: &mut World, path: &Path) -> usize {
    let is_ours = file::is_file(&path.to_string_lossy());
    if is_ours {
        LIST.write().read_again();
    }
    usize::from(is_ours)
}

/// Reads of the fluid with this id.
fn of_known<R>(id: FluidId, read: impl FnOnce(&Known) -> R) -> Option<R> {
    LIST.read().known.get(usize::from(id.0)).map(read)
}

/// Every fluid there is so far, and how each one flows.
pub fn all() -> Fluids {
    LIST.read().flows.clone()
}

/// Another number whenever [`all`] is another.
pub(crate) fn changes() -> u64 {
    CHANGES.load(Ordering::Acquire)
}

/// Another number whenever a fluid may look another way than it did.
pub(crate) fn looks() -> u64 {
    LOOKS.load(Ordering::Acquire)
}

/// The fluid called this, in any case, or whose file this is.
pub fn named(text: &str) -> Result<FluidId, String> {
    let project = engine_state::get_project_path();
    {
        let list = LIST.read();
        if list.project == project {
            let known = list.asked.get(text).cloned();
            if let Some(known) = known.or_else(|| list.called(text.trim()).map(Ok)) {
                return known;
            }
        }
    }
    let mut list = LIST.write();
    if list.project != project {
        list.project = project;
        list.asked.clear();
    }
    list.find(text)
}

/// The gases called `name`: one, any of them ([`AIR`]), or none when it is
/// not a gas.
pub fn gas(name: &str) -> Option<Option<FluidId>> {
    if name.trim().eq_ignore_ascii_case(AIR) {
        return Some(None);
    }
    named(name).ok().filter(|id| is_gas(*id)).map(Some)
}

/// Whether it fills the air instead of lying on the ground.
pub fn is_gas(id: FluidId) -> bool {
    LIST.read().flows.is_gas(id)
}

/// The fluid that is a liquid of the engine's, if it is one of these.
pub fn of(liquid: Liquid) -> Option<FluidId> {
    let list = LIST.read();
    let is_it = |known: &Known| Liquid::named(&known.name) == liquid;
    list.known.iter().position(is_it).map(|id| FluidId(id as u16))
}

/// A fluid's name.
pub fn name(id: FluidId) -> String {
    of_known(id, |known| known.name.clone()).unwrap_or_default()
}

/// What names a fluid in a save and to other machines: where its file is in
/// the project, or its name when every game has it.
pub fn reference(id: FluidId) -> String {
    let reference = |known: &Known| match &known.file {
        Some((_, reference)) => reference.clone(),
        None => known.name.clone(),
    };
    of_known(id, reference).unwrap_or_default()
}

/// The [`reference`]s of all of them, by their ids.
pub fn references() -> Vec<String> {
    let count = LIST.read().known.len();
    (0..count).map(|id| reference(FluidId(id as u16))).collect()
}

/// The fluid a [`reference`] is of. One there no longer is comes back as
/// water, so that its amount is not lost.
pub fn known(reference: &str) -> FluidId {
    named(reference).unwrap_or_else(|error| {
        tracing::error!("{error}: it is water now");
        WATER
    })
}

/// What a fluid looks like.
pub fn look(id: FluidId) -> Look {
    of_known(id, |known| known.says.look).unwrap_or_default()
}

/// What a liquid's surface looks like.
pub fn surface_look(id: FluidId) -> SurfaceLook {
    let Look {
        color,
        extinction,
        foam,
        ripples,
        glow,
        crust,
        ..
    } = look(id);
    SurfaceLook {
        color,
        extinction,
        foam,
        ripples,
        glow,
        crust,
    }
}

/// The light the flame of a fluid that burns gives in a metre of it.
pub fn flame(id: FluidId) -> [f32; 3] {
    let flame = of_known(id, |known| known.says.burns.as_ref().map(|burns| burns.flame));
    flame.flatten().unwrap_or(file::FLAME)
}

/// Whether it is the fluid called this, or the game has this tag on it.
pub fn is(id: FluidId, name_or_tag: &str) -> bool {
    let is_it = |own: &String| own.trim().eq_ignore_ascii_case(name_or_tag.trim());
    let says = |known: &Known| is_it(&known.name) || known.says.tags.iter().any(is_it);
    of_known(id, says).unwrap_or(false) || named(name_or_tag) == Ok(id)
}

/// The fluids of a list of names, files and tags with commas between them.
/// None when it is empty: that is every fluid.
pub fn those(list: &str) -> Option<Vec<FluidId>> {
    let words: Vec<&str> = list.split(',').map(str::trim).filter(|word| !word.is_empty()).collect();
    if words.is_empty() {
        return None;
    }
    // A file of the game's own may be new.
    let named: Vec<FluidId> = words.iter().filter_map(|word| named(word).ok()).collect();
    let tagged = |known: &Known| {
        let mut tags = known.says.tags.iter().map(|tag| tag.trim());
        tags.any(|tag| words.iter().any(|word| word.eq_ignore_ascii_case(tag)))
    };
    let list = LIST.read();
    let all = list
        .known
        .iter()
        .enumerate()
        .map(|(id, known)| (FluidId(id as u16), known));
    Some(
        all.filter(|(id, known)| named.contains(id) || tagged(known))
            .map(|(id, _)| id)
            .collect(),
    )
}

fn value(id: Option<FluidId>, name: &str) -> Option<Value> {
    of_known(id?, |known| known.says.values.get(name.trim()).cloned()).flatten()
}

/// The number the game has of a fluid under this name, or 0.
pub fn number(id: Option<FluidId>, name: &str) -> f64 {
    match value(id, name) {
        Some(Value::Number(number)) => number,
        _ => 0.0,
    }
}

/// The text the game has of a fluid under this name, or none.
pub fn text(id: Option<FluidId>, name: &str) -> String {
    match value(id, name) {
        Some(Value::Text(text)) => text,
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flow_of(id: FluidId) -> Fluid {
        all().get(id).unwrap().clone()
    }

    /// One test, for the program has one project at a time.
    #[test]
    fn a_games_own_fluids_are_files_of_its_project() {
        let project = tempfile::tempdir().unwrap();
        let write = |file: &str, text: &str| {
            let path = project.path().join(file);
            engine_fs::virtual_fs::create_dir_all(path.parent().unwrap()).unwrap();
            engine_fs::virtual_fs::write_file(&path, text.as_bytes()).unwrap();
        };
        let green = r#""look": { "color": [0.1, 0.8, 0.2], "glow": [0, 2, 0] }"#;
        write(
            "assets/fluids/Slime.fluid",
            &format!(
                r#"{{ "viscosity": 0.02, "burns": {{ "into": "fluids/reek.fluid" }}, {green},
                     "tags": ["toxic"], "values": {{ "hurts": 4, "gives": "Goo" }} }}"#
            ),
        );
        // Each burns to the other.
        write(
            "assets/fluids/reek.fluid",
            r#"{ "gas": true, "density": 1.5, "burns": { "into": "reek", "flame": [0, 0, 9] } }"#,
        );
        write("fluids/water.fluid", "{}");
        write("fluids/rock.fluid", r#"{ "density": 1e9 }"#);
        engine_state::EngineContext::new().set_global();
        engine_state::set_project_path(project.path().to_string_lossy().into_owned());

        assert!(named("slime").is_err(), "nothing named its file yet");
        let before = changes();
        let slime = named("fluids/Slime.fluid").unwrap();
        assert_ne!(changes(), before);
        assert_eq!(named("SLIME"), Ok(slime));
        assert_eq!(named("assets/fluids/Slime.fluid"), Ok(slime));
        assert_eq!(
            (name(slime), reference(slime)),
            ("slime".into(), "assets/fluids/Slime.fluid".into())
        );
        assert_eq!(known(&reference(slime)), slime);
        assert_eq!(references()[usize::from(slime.0)], reference(slime));
        assert_eq!(look(slime).glow, [0.0, 2.0, 0.0]);
        assert_eq!(
            (number(Some(slime), "hurts"), text(Some(slime), "gives")),
            (4.0, "Goo".into())
        );
        assert_eq!(
            (number(Some(slime), "gives"), text(None, "gives")),
            (0.0, String::new())
        );
        assert!(is(slime, "Toxic") && is(slime, "slime") && !is(slime, "water"));

        // What it burns to came with it.
        let reek = named("reek").unwrap();
        assert!(is_gas(reek) && !is_gas(slime));
        assert_eq!(flow_of(slime).burns.map(|burns| burns.into), Some(reek));
        assert_eq!(flow_of(reek).burns.map(|burns| burns.into), Some(reek));
        assert_eq!(flame(reek), [0.0, 0.0, 9.0]);

        for (text, part) in [
            ("fluids/water.fluid", "every game has"),
            ("fluids/rock.fluid", "density"),
            ("fluids/none.fluid", "no such file"),
        ] {
            let error = named(text).unwrap_err();
            assert!(error.contains(part), "{error}");
        }

        // Changed while a game runs: it flows another way, and stays a liquid.
        let looked = looks();
        write("assets/fluids/Slime.fluid", r#"{ "viscosity": 0.5 }"#);
        let mut world = World::new();
        assert_eq!(asset_changed(&mut world, Path::new("Slime.fluid")), 1);
        assert_eq!(flow_of(slime).viscosity, 0.5);
        assert_eq!(flow_of(slime).burns, None);
        assert_ne!(looks(), looked);
        write("assets/fluids/Slime.fluid", r#"{ "gas": true }"#);
        asset_changed(&mut world, Path::new("Slime.fluid"));
        assert!(!is_gas(slime));
        write("fluids/rock.fluid", r#"{ "density": 2000 }"#);
        asset_changed(&mut world, Path::new("rock.fluid"));
        let rock = named("fluids/rock.fluid");
        assert!(rock.is_ok(), "it is asked for again");

        // Another project knows nothing of it.
        let other = tempfile::tempdir().unwrap();
        engine_state::set_project_path(other.path().to_string_lossy().into_owned());
        assert!(named("slime").is_err() && named("fluids/Slime.fluid").is_err());
        assert_eq!(named("lava"), Ok(FluidId(3)));
    }

    #[test]
    fn every_game_has_its_fluids_in_one_order() {
        let names = [
            "water", "oil", "honey", "lava", "smoke", "steam", "poison", "methane", "fog",
        ];
        for (id, text) in names.into_iter().enumerate() {
            assert_eq!(named(text), Ok(FluidId(id as u16)));
        }
        assert_eq!(built_in(), names.len());
        assert_eq!(flow_of(FluidId(1)).burns.map(|burns| burns.into), Some(FluidId(4)));
    }
}
