//! A game's own fluid: a `.fluid` file of its project.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

/// What such a file is called after its name.
pub const EXTENSION: &str = "fluid";
const VERSION: u32 = 1;

/// Whether a text names a fluid by its file.
pub fn is_file(text: &str) -> bool {
    Path::new(text.trim())
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case(EXTENSION))
}

/// Everything there is to say of a fluid. Its name is the file's. What a file
/// does not say is as water has it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FluidFile {
    pub version: u32,
    /// It fills the air instead of lying on the ground.
    pub gas: bool,
    /// Kilograms a cubic metre: water 1000, air 1.2.
    pub density: f32,
    /// Of a liquid, how thick it is, in m^2/s: water 0.000001, honey 0.01,
    /// lava 1.
    pub viscosity: f32,
    /// Of a liquid, how freely it runs over the ground: 40 as water does, less
    /// is slower.
    pub glide: f32,
    /// Of a liquid, how fast it dries up in a level whose rules say that fluids
    /// do: 1 as water does, 0 never.
    pub dries: f32,
    /// Of a gas, how many degrees warmer than the air it comes from a port or
    /// a fire: it rises for as long as it is warm.
    pub warmth: f32,
    /// How it burns, if it does.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub burns: Option<Burns>,
    pub look: Look,
    /// Words the game asks for: "drinkable", "toxic".
    pub tags: Vec<String>,
    /// Numbers and texts of the game's own, by their names: what a collector
    /// gets of it, how much it heals.
    pub values: BTreeMap<String, Value>,
}

/// How a fluid burns.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Burns {
    /// The gas it becomes: a name, or the file of one of the game's own.
    pub into: String,
    /// Cubic metres of that for each of this one.
    pub makes: f32,
    /// Of a liquid, the metres of depth that burn away in a second. Of a gas,
    /// the cubic metres in a second in each that is full of it.
    pub rate: f32,
    /// Metres a second a fire goes on to what is beside it.
    pub spreads: f32,
    /// The light its flame gives.
    pub flame: [f32; 3],
}

/// What a fluid looks like.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Look {
    /// The light it throws back, 0 to 1: of a liquid out of its depth, of a gas
    /// from every point of it.
    pub color: [f32; 3],
    /// How much of the light of each colour it stops a metre. A gas stops them
    /// alike, by the mean of the three.
    pub extinction: [f32; 3],
    /// How much foam a liquid makes, 0 to 1.
    pub foam: f32,
    /// How much a liquid ripples, 0 to 1.
    pub ripples: f32,
    /// The light it gives by itself, in every metre of it. A liquid is as
    /// bright out of its depth as this over its extinction.
    pub glow: [f32; 3],
    /// How much of its glow a crust on a liquid keeps, 0 to 1: dark plates
    /// with bright cracks between them, which break up where it flows.
    pub crust: f32,
    /// How torn a gas is into wisps finer than it is worked out, 0 to 1.
    pub wisps: f32,
}

/// One of the game's own.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Value {
    Number(f64),
    Text(String),
}

/// The light a flame gives in a metre of it: across one it is as bright as a
/// white wall in the sun.
pub const FLAME: [f32; 3] = [14.0, 4.5, 0.8];

impl Default for Look {
    fn default() -> Self {
        Self {
            color: [0.0, 0.05, 0.08],
            extinction: [0.42, 0.075, 0.048],
            foam: 1.0,
            ripples: 0.3,
            glow: [0.0; 3],
            crust: 0.0,
            wisps: 0.7,
        }
    }
}

impl Default for Burns {
    /// As oil does.
    fn default() -> Self {
        Self {
            into: "smoke".into(),
            makes: 1500.0,
            rate: 1.0e-4,
            spreads: 0.3,
            flame: FLAME,
        }
    }
}

impl Default for FluidFile {
    fn default() -> Self {
        Self {
            version: VERSION,
            gas: false,
            density: 1000.0,
            viscosity: 1.0e-6,
            glide: 40.0,
            dries: 1.0,
            warmth: 0.0,
            burns: None,
            look: Look::default(),
            tags: Vec::new(),
            values: BTreeMap::new(),
        }
    }
}

impl FluidFile {
    pub fn parse(text: &str) -> Result<Self, String> {
        let file: Self = serde_json::from_str(text).map_err(|error| error.to_string())?;
        if file.version > VERSION {
            return Err(format!("it is of a newer engine (version {})", file.version));
        }
        file.check()?;
        Ok(file)
    }

    /// The files a file with these bytes names: a gas of the game's own that it
    /// burns to.
    pub fn needs(bytes: &[u8]) -> Vec<String> {
        let file: Option<Self> = serde_json::from_slice(bytes).ok();
        let into = file.and_then(|file| Some(file.burns?.into));
        into.into_iter().filter(|into| is_file(into)).collect()
    }

    /// Every number of it, with its name and how far it goes: the simulation
    /// counts on it.
    fn limits(&mut self) -> Vec<(&'static str, &mut f32, f32, f32)> {
        let Look {
            color,
            extinction,
            foam,
            ripples,
            glow,
            crust,
            wisps,
        } = &mut self.look;
        let mut all = vec![
            ("density", &mut self.density, 0.01, 30_000.0),
            ("viscosity", &mut self.viscosity, 0.0, 1.0e4),
            ("glide", &mut self.glide, 0.1, 200.0),
            ("dries", &mut self.dries, 0.0, 1000.0),
            ("warmth", &mut self.warmth, -200.0, 3_000.0),
            ("look.foam", foam, 0.0, 1.0),
            ("look.ripples", ripples, 0.0, 1.0),
            ("look.crust", crust, 0.0, 1.0),
            ("look.wisps", wisps, 0.0, 1.0),
        ];
        all.extend(color.iter_mut().map(|part| ("look.color", part, 0.0, 1.0)));
        all.extend(extinction.iter_mut().map(|part| ("look.extinction", part, 0.0, 1.0e4)));
        all.extend(glow.iter_mut().map(|part| ("look.glow", part, 0.0, 1.0e6)));
        if let Some(burns) = &mut self.burns {
            all.push(("burns.makes", &mut burns.makes, 0.0, 1.0e4));
            all.push(("burns.rate", &mut burns.rate, 0.0, 10.0));
            all.push(("burns.spreads", &mut burns.spreads, 0.0, 20.0));
            all.extend(burns.flame.iter_mut().map(|part| ("burns.flame", part, 0.0, 1.0e6)));
        }
        all
    }

    /// How far each number of a file goes: its name, from and to.
    pub fn ranges() -> Vec<(&'static str, f32, f32)> {
        let mut every = Self {
            burns: Some(Burns::default()),
            ..Self::default()
        };
        let mut ranges: Vec<_> = every
            .limits()
            .into_iter()
            .map(|(what, _, from, to)| (what, from, to))
            .collect();
        // A colour has one for each of its parts.
        ranges.dedup_by_key(|(what, ..)| *what);
        ranges
    }

    /// Says what no fluid can be.
    fn check(&self) -> Result<(), String> {
        for (what, value, from, to) in self.clone().limits() {
            if !(from..=to).contains(value) {
                return Err(format!("{what} is {value}: it goes from {from} to {to}"));
            }
        }
        Ok(())
    }

    /// Brings every number to where it can be: what is typed in the editor.
    pub fn hold_within_limits(&mut self) {
        for (_, value, from, to) in self.limits() {
            *value = if value.is_nan() { from } else { value.clamp(from, to) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_says_only_what_is_not_as_water_has_it() {
        let slime = r#"{ "viscosity": 0.02, "tags": ["toxic"], "values": { "hurts": 4, "gives": "Goo" } }"#;
        let slime = FluidFile::parse(slime).unwrap();
        assert_eq!((slime.density, slime.viscosity), (1000.0, 0.02));
        assert_eq!(slime.values["hurts"], Value::Number(4.0));
        assert_eq!(slime.values["gives"], Value::Text("Goo".into()));
        let text = serde_json::to_string(&slime).unwrap();
        assert_eq!(FluidFile::parse(&text).unwrap(), slime);
    }

    #[test]
    fn what_no_fluid_can_be_is_said() {
        for (text, part) in [
            (r#"{ "density": 0 }"#, "density"),
            (r#"{ "burns": { "rate": -1 } }"#, "burns.rate"),
            (r#"{ "look": { "color": [2, 0, 0] } }"#, "look.color"),
            (r#"{ "wetness": 1 }"#, "wetness"),
            (r#"{ "version": 9 }"#, "newer"),
        ] {
            let error = FluidFile::parse(text).unwrap_err();
            assert!(error.contains(part), "{error}");
        }
        let mut typed = FluidFile {
            density: 0.0,
            glide: f32::NAN,
            ..FluidFile::default()
        };
        typed.hold_within_limits();
        assert_eq!((typed.density, typed.glide), (0.01, 0.1));
        typed.check().unwrap();
    }
}
