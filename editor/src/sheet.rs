//! A fluid file as its form shows it: in measures a person thinks in, one
//! property for each thing there is to change.

use engine_class_derive::engine_class;
use fluids_component::fluids::{Burns, FluidFile, FluidName};
use pulsar_reflection::EngineClass as _;
use serde_json::Value;

/// What water's viscosity is, in m^2/s: the form counts in these.
const WATER: f32 = 1.0e-6;

#[engine_class(no_register, clone, debug, serialize, deserialize)]
#[derive(PartialEq)]
#[category("Flow")]
#[category("Look")]
#[category("Fire")]
#[category("Game")]
pub struct FluidSheet {
    /// It fills the air instead of lying on the ground.
    #[property(category = "Flow", label = "Gas")]
    pub gas: bool,
    /// Kilograms a cubic metre.
    #[property(category = "Flow", label = "Density (kg/m³)")]
    pub density: f32,
    #[property(category = "Flow", label = "Thickness (Water Is 1)")]
    pub thickness: f32,
    #[property(category = "Flow", label = "Glide (Water Is 40)")]
    pub glide: f32,
    /// In a level whose rules say that fluids dry up.
    #[property(category = "Flow", label = "Drying (Water Is 1)")]
    pub dries: f32,
    /// Degrees over the air around it.
    #[property(category = "Flow", label = "Warmer Than Air (°C)")]
    pub warmth: f32,

    #[property(category = "Look", label = "Color")]
    pub color: [f32; 4],
    /// Of red, green and blue.
    #[property(category = "Look", label = "Light Stopped Per Metre")]
    pub extinction: [f32; 3],
    #[property(category = "Look", label = "Foam")]
    pub foam: f32,
    #[property(category = "Look", label = "Ripples")]
    pub ripples: f32,
    /// 0 is as even as fog.
    #[property(category = "Look", label = "Wisps")]
    pub wisps: f32,
    #[property(category = "Look", label = "Glow Color")]
    pub glow_color: [f32; 4],
    #[property(category = "Look", label = "Glow Brightness")]
    pub glow: f32,
    /// How much of the glow dark plates keep.
    #[property(category = "Look", label = "Crust")]
    pub crust: f32,

    #[property(category = "Fire", label = "Burns")]
    pub burns: bool,
    #[property(category = "Fire", label = "Burns To")]
    pub into: FluidName,
    /// Cubic metres for each of this one.
    #[property(category = "Fire", label = "Gas Made (m³ Per m³)")]
    pub makes: f32,
    #[property(category = "Fire", label = "Burned Depth (mm/s)")]
    pub burned_depth: f32,
    #[property(category = "Fire", label = "Burned Share (%/s)")]
    pub burned_share: f32,
    #[property(category = "Fire", label = "Spreads (m/s)")]
    pub spreads: f32,
    #[property(category = "Fire", label = "Flame Color")]
    pub flame_color: [f32; 4],
    #[property(category = "Fire", label = "Flame Brightness")]
    pub flame: f32,

    /// The words the game asks for, with commas between them.
    #[property(category = "Game", label = "Tags")]
    pub tags: String,
}

impl Default for FluidSheet {
    fn default() -> Self {
        Self::of(&FluidFile::default())
    }
}

/// `value` without what sums in 32 bits add to it.
fn tidy(value: f32) -> f32 {
    format!("{value:.4e}").parse().unwrap_or(value)
}

/// Does to `file` what makes `now` of `before`.
fn change(file: &mut Value, before: &Value, now: &Value) {
    if before == now {
        return;
    }
    let (Value::Object(file), Value::Object(before), Value::Object(now)) = (&mut *file, before, now) else {
        *file = now.clone();
        return;
    };
    file.retain(|key, _| now.contains_key(key) || !before.contains_key(key));
    for (key, now) in now {
        match (file.get_mut(key), before.get(key)) {
            (Some(part), Some(before)) => change(part, before, now),
            _ => drop(file.insert(key.clone(), now.clone())),
        }
    }
}

/// A light as its colour and how bright it is.
fn light(of: [f32; 3]) -> ([f32; 4], f32) {
    let most = of.into_iter().fold(0.0, f32::max);
    if most <= 0.0 {
        return ([1.0; 4], 0.0);
    }
    let [r, g, b] = of.map(|part| tidy(part / most));
    ([r, g, b, 1.0], tidy(most))
}

fn lit([r, g, b, _]: [f32; 4], brightness: f32) -> [f32; 3] {
    [r, g, b].map(|part| part * brightness)
}

impl FluidSheet {
    pub fn of(file: &FluidFile) -> Self {
        let burns = file.burns.clone().unwrap_or_default();
        let (glow_color, glow) = light(file.look.glow);
        let (flame_color, flame) = light(burns.flame);
        let [r, g, b] = file.look.color;
        Self {
            gas: file.gas,
            density: file.density,
            thickness: tidy(file.viscosity / WATER),
            glide: file.glide,
            dries: file.dries,
            warmth: file.warmth,
            color: [r, g, b, 1.0],
            extinction: file.look.extinction,
            foam: file.look.foam,
            ripples: file.look.ripples,
            wisps: file.look.wisps,
            crust: file.look.crust,
            glow_color,
            glow,
            burns: file.burns.is_some(),
            into: burns.into.into(),
            makes: burns.makes,
            burned_depth: tidy(burns.rate * 1000.0),
            burned_share: tidy(burns.rate * 100.0),
            spreads: burns.spreads,
            flame_color,
            flame,
            tags: file.tags.join(", "),
        }
    }

    /// Whether it has a property at all: a gas has no foam.
    pub fn shows(&self, property: &str) -> bool {
        match property {
            "thickness" | "glide" | "dries" | "foam" | "ripples" | "crust" => !self.gas,
            "warmth" | "wisps" => self.gas,
            "burned_depth" => self.burns && !self.gas,
            "burned_share" => self.burns && self.gas,
            "into" | "makes" | "spreads" | "flame_color" | "flame" => self.burns,
            _ => true,
        }
    }

    /// The name of the property that differs from `before`.
    pub fn changed_since(&self, before: &Self) -> &'static str {
        let json = |sheet: &Self| serde_json::to_value(sheet).unwrap_or_default();
        let (now, before) = (json(self), json(before));
        let changed = self.get_properties().into_iter().map(|property| property.name);
        changed
            .into_iter()
            .find(|name| now[*name] != before[*name])
            .unwrap_or_default()
    }

    fn write(&self, file: &mut FluidFile) {
        let [r, g, b, _] = self.color;
        file.gas = self.gas;
        file.density = self.density;
        file.viscosity = self.thickness * WATER;
        file.glide = self.glide;
        file.dries = self.dries;
        file.warmth = self.warmth;
        file.look.color = [r, g, b];
        file.look.extinction = self.extinction;
        file.look.foam = self.foam;
        file.look.ripples = self.ripples;
        file.look.wisps = self.wisps;
        file.look.crust = self.crust;
        file.look.glow = lit(self.glow_color, self.glow);
        file.burns = self.burns.then(|| Burns {
            into: self.into.to_string(),
            makes: self.makes,
            rate: if self.gas {
                self.burned_share / 100.0
            } else {
                self.burned_depth / 1000.0
            },
            spreads: self.spreads,
            flame: lit(self.flame_color, self.flame),
        });
        let tags = self.tags.split(',').map(str::trim).filter(|tag| !tag.is_empty());
        file.tags = tags.map(str::to_owned).collect();
    }

    /// Does to `file` what was done to the sheet `before` to make this one.
    /// What nobody changed stays as it was written, to the last digit.
    pub fn apply(&self, before: &Self, file: &mut FluidFile) {
        let mut now = self.clone();
        // A colour picked for a light that is off turns it on.
        if now.glow_color != before.glow_color && now.glow == 0.0 {
            now.glow = 1.0;
        }
        if now.flame_color != before.flame_color && now.flame == 0.0 {
            now.flame = 1.0;
        }
        let written = |sheet: &Self| {
            let mut file = file.clone();
            sheet.write(&mut file);
            file.hold_within_limits();
            serde_json::to_value(file).unwrap_or_default()
        };
        let mut next = serde_json::to_value(&*file).unwrap_or_default();
        change(&mut next, &written(before), &written(&now));
        match serde_json::from_value(next) {
            Ok(next) => *file = next,
            Err(error) => tracing::warn!("fluids: an edit does not apply: {error}"),
        }
    }

    /// Whether the same is shown for both: a number that was typed is not
    /// replaced by the nearest one the file can hold.
    pub fn looks_as(&self, other: &Self) -> bool {
        fn alike(a: &Value, b: &Value) -> bool {
            match (a, b) {
                (Value::Object(a), Value::Object(b)) => {
                    a.iter().all(|(key, a)| b.get(key).is_some_and(|b| alike(a, b)))
                }
                (Value::Array(a), Value::Array(b)) => a.iter().zip(b).all(|(a, b)| alike(a, b)),
                (Value::Number(a), Value::Number(b)) => {
                    let (a, b) = (a.as_f64().unwrap_or(0.0), b.as_f64().unwrap_or(0.0));
                    (a - b).abs() <= 1.0e-3 * a.abs().max(b.abs())
                }
                (a, b) => a == b,
            }
        }
        let json = |sheet: &Self| {
            let mut json = serde_json::to_value(sheet).unwrap_or_default();
            if let Value::Object(properties) = &mut json {
                properties.retain(|name, _| self.shows(name));
            }
            json
        };
        alike(&json(self), &json(other))
    }
}

/// The colour of `file` in front of something white, `metres` of it.
pub fn seen_through(file: &FluidFile, metres: f32) -> [f32; 3] {
    let look = &file.look;
    std::array::from_fn(|part| {
        let mut stops = look.extinction[part];
        let mut gives = look.color[part];
        if file.gas {
            stops = look.extinction.iter().sum::<f32>() / 3.0;
        }
        gives += look.glow[part] / stops.max(1.0e-6);
        if !file.gas {
            // In and out again.
            stops *= 2.0;
        }
        let left = (-stops * metres).exp();
        (left + gives * (1.0 - left)).clamp(0.0, 1.0)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_edit_changes_what_it_is_of_and_nothing_else() {
        let odd = r#"{ "viscosity": 1.2345678e-5, "gas": true, "look": { "glow": [0.123456, 0.2, 0.3] },
            "burns": { "rate": 0.0123456 }, "values": { "heals": 3 } }"#;
        let before = FluidFile::parse(odd).unwrap();
        let shown = FluidSheet::of(&before);
        let mut file = before.clone();
        shown.apply(&shown, &mut file);
        assert_eq!(file, before);
        let edited = FluidSheet {
            density: 0.0,
            tags: "hot, , toxic ".into(),
            ..shown.clone()
        };
        edited.apply(&shown, &mut file);
        let expected = FluidFile {
            density: 0.01,
            tags: vec!["hot".into(), "toxic".into()],
            ..before
        };
        assert_eq!(file, expected);
        // Also where the file had more digits than are shown.
        let thick = FluidSheet {
            thickness: 20.0,
            ..edited.clone()
        };
        thick.apply(&edited, &mut file);
        assert!((file.viscosity - 2.0e-5).abs() < 1.0e-9);
    }

    #[test]
    fn the_form_counts_in_its_own_measures() {
        let mut file = FluidFile::default();
        let water = FluidSheet::of(&file);
        assert_eq!(water.thickness, 1.0);
        let oil = FluidSheet {
            thickness: 50.0,
            burns: true,
            burned_depth: 0.2,
            ..water.clone()
        };
        oil.apply(&water, &mut file);
        assert!((file.viscosity - 5.0e-5).abs() < 1.0e-9);
        assert!((file.burns.as_ref().unwrap().rate - 2.0e-4).abs() < 1.0e-9);
        assert!(FluidSheet::of(&file).looks_as(&oil));
    }

    #[test]
    fn a_colour_turns_a_light_on() {
        let mut file = FluidFile {
            gas: true,
            ..FluidFile::default()
        };
        let dark = FluidSheet::of(&file);
        let red = FluidSheet {
            glow_color: [1.0, 0.0, 0.0, 1.0],
            ..dark.clone()
        };
        red.apply(&dark, &mut file);
        assert_eq!(file.look.glow, [1.0, 0.0, 0.0]);
        let lit = FluidSheet::of(&file);
        FluidSheet {
            glow: 0.0,
            ..lit.clone()
        }
        .apply(&lit, &mut file);
        assert_eq!(file.look.glow, [0.0; 3]);
    }

    #[test]
    fn deep_water_shows_its_own_colour() {
        let water = FluidFile::default();
        assert!(seen_through(&water, 0.01)[0] > 0.98);
        let deep = seen_through(&water, 100.0);
        for (seen, own) in deep.into_iter().zip(water.look.color) {
            assert!((seen - own).abs() < 0.001);
        }
    }
}
