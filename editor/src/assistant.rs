//! What an assistant and other tools need to read and write `.fluid` files
//! ([`AssetFormat`]): how one is laid out, and what is wrong with one.

use fluids_component::fluids::file::{EXTENSION, is_file};
use fluids_component::fluids::{self, Burns, FluidFile};
use plugin_editor_api::{AssetEditor, AssetFile, AssetFormat, AssetProblem, CheckedAsset, DocumentId, ProblemLevel};
use serde_json::{Map, Value, json};

use crate::document::{self, Document};

/// The format, for the plugin's registrations.
pub fn format(origin: &'static str) -> AssetFormat {
    AssetFormat {
        origin,
        extension: EXTENSION,
        title: "Fluid",
        summary: "A liquid or gas of the game's own: how it flows, looks and burns.",
        describe,
        check,
        editor: Some(AssetEditor::of::<Document>()),
    }
}

/// Every field, with what it means.
const MEANINGS: &[(&str, &str)] = &[
    ("version", "Of the file's layout. Leave it out."),
    ("gas", "true fills the air instead of lying on the ground."),
    ("density", "Kilograms a cubic metre: water 1000, air 1.2."),
    (
        "viscosity",
        "Of a liquid, how thick it is, in m^2/s: water 0.000001, honey 0.01, lava 1.",
    ),
    (
        "glide",
        "Of a liquid, how freely it runs over the ground: 40 as water does, less is slower.",
    ),
    (
        "dries",
        "Of a liquid, how fast it dries up in a level where fluids do: 1 as water does, 0 never.",
    ),
    (
        "warmth",
        "Of a gas, how many degrees warmer than the air it comes: it rises while it is warm.",
    ),
    ("burns", "How it burns. Left out, it does not."),
    (
        "burns.into",
        "The gas it becomes: a name from `every_game_has`, or the path of a .fluid file.",
    ),
    ("burns.makes", "Cubic metres of that gas for each of this fluid."),
    (
        "burns.rate",
        "Of a liquid, metres of depth that burn away a second. Of a gas, cubic metres a second in each that is full of it.",
    ),
    ("burns.spreads", "Metres a second a fire goes on to what is beside it."),
    ("burns.flame", "The light its flame gives: [red, green, blue], linear."),
    ("look", "What it looks like."),
    ("look.color", "The light it throws back: [red, green, blue], linear."),
    (
        "look.extinction",
        "How much of the light of each colour it stops a metre: [red, green, blue]. A gas goes by their mean.",
    ),
    ("look.foam", "How much foam a liquid makes."),
    ("look.ripples", "How much a liquid ripples."),
    (
        "look.glow",
        "The light it gives by itself, in every metre of it: [red, green, blue].",
    ),
    (
        "look.crust",
        "How much of its glow a crust on a liquid keeps: dark plates with bright cracks between them.",
    ),
    ("look.wisps", "How torn a gas is into wisps."),
    (
        "tags",
        "A list of words the game asks for, such as \"drinkable\" or \"toxic\".",
    ),
    ("values", "Numbers and texts of the game's own, by their names."),
];

/// As it is written, so that 0.1 is not 0.10000000149.
fn json_of(fluid: &FluidFile) -> Value {
    serde_json::from_str(&document::text(fluid)).unwrap_or_default()
}

fn describe() -> String {
    let defaults = json_of(&FluidFile {
        burns: Some(Burns::default()),
        ..FluidFile::default()
    });
    let ranges = FluidFile::ranges();
    let mut file = Map::new();
    for (name, meaning) in MEANINGS {
        let mut field = json!({ "is": meaning });
        let default = match name.split_once('.') {
            Some((part, name)) => &defaults[part][name],
            None => &defaults[*name],
        };
        if !default.is_object() {
            field["default"] = default.clone();
        }
        if let Some((_, from, to)) = ranges.iter().find(|(what, ..)| what == name) {
            field["range"] = json!([from, to]);
        }
        file.insert((*name).to_owned(), field);
    }
    let like = |name: &str| fluids::built_in_fluid(name).map(|fluid| json_of(&fluid));
    json!({
        "file": file,
        "every_game_has": fluids::built_in_names(),
        "oil": like("oil"),
        "smoke": like("smoke"),
        "notes": "A name with a dot is a field of an object: `look.foam` is { \"look\": { \"foam\": 1 } }. \
                  The fluid is called what its file is, which must not be a name from `every_game_has`. \
                  A field that is left out is as water has it. An unknown field is refused.",
        "example": {
            "density": 1100,
            "viscosity": 0.02,
            "dries": 0,
            "look": { "color": [0.1, 0.8, 0.2], "extinction": [6, 1, 5], "foam": 0 },
            "tags": ["toxic"],
            "values": { "hurts": 4 }
        }
    })
    .to_string()
}

/// What is wrong with the gas that `fluid`, the file `file`, burns to.
fn burns_wrong(file: &AssetFile, name: &str, fluid: &FluidFile, burns: &Burns) -> Option<String> {
    let into = burns.into.trim();
    let itself = || fluid.gas;
    let is_gas = if is_file(into) {
        let project = file.project.to_string_lossy();
        let Some((path, _)) = fluids::place(Some(&project), into) else {
            return Some(format!(
                "There is no file \"{into}\" in the project, so it does not burn."
            ));
        };
        if DocumentId::for_path(&path) == DocumentId::for_path(&file.path) {
            itself()
        } else {
            let text = engine_fs::virtual_fs::read_to_string(&path).map_err(|error| error.to_string());
            match text.and_then(|text| FluidFile::parse(&text)) {
                Ok(other) => other.gas,
                Err(why) => return Some(format!("\"{into}\" can not be used ({why}), so it does not burn.")),
            }
        }
    } else if let Some(own) = fluids::built_in_fluid(into) {
        own.gas
    } else if into.eq_ignore_ascii_case(name) {
        itself()
    } else {
        return Some(format!(
            "No game has a fluid called \"{into}\" from the start. Name one of the game's own by its file."
        ));
    };
    (!is_gas).then(|| format!("\"{into}\" is no gas, so it does not burn."))
}

fn check(file: &AssetFile, text: &str) -> Result<CheckedAsset, String> {
    let fluid = FluidFile::parse(text)?;
    let name = file.path.file_stem().unwrap_or_default().to_string_lossy();
    let mut problems = Vec::new();
    if name.eq_ignore_ascii_case(fluids::AIR) || fluids::built_in_fluid(&name).is_some() {
        problems.push(AssetProblem {
            level: ProblemLevel::Error,
            at: String::new(),
            message: format!("Every game has \"{name}\", so this file is never used. Give it another name."),
        });
    }
    let burns = fluid.burns.as_ref();
    if let Some(message) = burns.and_then(|burns| burns_wrong(file, &name, &fluid, burns)) {
        problems.push(AssetProblem {
            level: ProblemLevel::Warning,
            at: "/burns/into".to_owned(),
            message,
        });
    }
    Ok(CheckedAsset {
        text: document::text(&fluid),
        problems,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(project: &std::path::Path, relative: &str) -> AssetFile {
        AssetFile {
            project: project.to_owned(),
            path: project.join(relative),
            relative: relative.to_owned(),
        }
    }

    fn slime(value: &Value) -> Result<CheckedAsset, String> {
        check(
            &file(std::path::Path::new("no_project"), "slime.fluid"),
            &value.to_string(),
        )
    }

    #[test]
    fn the_example_works_and_every_field_is_described() {
        let layout: Value = serde_json::from_str(&describe()).unwrap();
        for example in ["example", "oil", "smoke"] {
            let checked = slime(&layout[example]).unwrap();
            assert!(checked.problems.is_empty(), "{example}: {:?}", checked.problems);
        }
        let every = json_of(&FluidFile {
            burns: Some(Burns::default()),
            ..FluidFile::default()
        });
        let mut names: Vec<String> = Vec::new();
        for (name, value) in every.as_object().unwrap() {
            names.push(name.clone());
            let parts = value.as_object().filter(|_| name != "values");
            names.extend(parts.into_iter().flatten().map(|(part, _)| format!("{name}.{part}")));
        }
        names.sort();
        let mut described: Vec<_> = MEANINGS.iter().map(|(name, _)| (*name).to_owned()).collect();
        described.sort();
        assert_eq!(names, described);
        for (name, ..) in FluidFile::ranges() {
            assert!(layout["file"][name]["range"].is_array(), "{name}");
            assert!(!layout["file"][name]["default"].is_null(), "{name}");
        }
    }

    #[test]
    fn a_wrong_file_is_refused_with_the_reason() {
        for (value, part) in [
            (json!({ "wetness": 1 }), "wetness"),
            (json!({ "look": { "shine": 1 } }), "shine"),
            (json!({ "density": 0 }), "density"),
            (json!({ "version": 99 }), "newer"),
        ] {
            let why = slime(&value).unwrap_err();
            assert!(why.contains(part), "{why}");
        }
    }

    #[test]
    fn what_it_burns_to_and_what_it_is_called_are_looked_at() {
        let project = tempfile::tempdir().unwrap();
        let write = |name: &str, text: &str| {
            engine_fs::virtual_fs::write_file(&project.path().join(name), text.as_bytes()).unwrap();
        };
        write("reek.fluid", r#"{ "gas": true, "density": 1.5 }"#);
        write("goo.fluid", "{}");
        let burns = |gas: bool, into: &str| {
            let text = json!({ "gas": gas, "burns": { "into": into } }).to_string();
            let checked = check(&file(project.path(), "slime.fluid"), &text).unwrap();
            assert!(checked.works());
            checked
                .problems
                .into_iter()
                .map(|problem| problem.message)
                .collect::<Vec<_>>()
        };
        for fine in ["reek.fluid", "smoke", "Steam"] {
            assert_eq!(burns(false, fine), [""; 0], "{fine}");
        }
        assert_eq!(burns(true, "slime"), [""; 0], "to itself");
        for (into, part) in [
            ("goo.fluid", "no gas"),
            ("water", "no gas"),
            ("slime", "no gas"),
            ("none.fluid", "no file"),
            ("reek", "by its file"),
        ] {
            let said = burns(false, into);
            assert!(said.len() == 1 && said[0].contains(part), "{into}: {said:?}");
        }

        let water = check(&file(project.path(), "Water.fluid"), "{}").unwrap();
        assert!(!water.works());
    }
}
