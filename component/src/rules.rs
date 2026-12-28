//! How the fluids of a level behave: what its World Settings say.
//!
//! A level says only what is not as [`Rules::default`] has it. They may be
//! others while it plays: the fluid world then goes on by those, and is made
//! again only when its columns get another width.

use fluids_sim::{CellSize, Settings, Style};
use pulsar_component_lifecycle::SessionScope;
use serde_json::Value;

/// On or off: fluids are shown as blocks.
pub const BLOCKS: &str = "fluids_as_blocks";
/// Metres a column is wide: 0.25, 0.5, 1 or 2.
pub const CELL: &str = "fluids_cell";
/// Steps in a second of play.
pub const STEPS: &str = "fluids_steps";
/// On or off: fluids flow. Off, they lie where they were placed.
pub const FLOW: &str = "fluids_flow";
/// On or off: a body keeps its level whatever is taken or added.
pub const ENDLESS: &str = "fluids_endless";
/// Millimetres that dry up in an hour of play.
pub const DRY: &str = "fluids_dry";
/// Millimetres a minute that a puddle soaks into the ground.
pub const SOAK: &str = "fluids_soak";
/// How many times as much it rains as the clouds say.
pub const RAIN: &str = "fluids_rain";
/// On or off: a saved game keeps where fluid went.
pub const SAVED: &str = "fluids_saved";

/// Steps in a second there can be.
const STEPS_FROM: f64 = 5.0;
const STEPS_TO: f64 = 120.0;

#[derive(Clone, Debug, PartialEq)]
pub struct Rules {
    pub style: Style,
    /// What the fluid world goes by.
    pub world: Settings,
    pub endless: bool,
    pub rain: f64,
    pub saved: bool,
}

impl Default for Rules {
    fn default() -> Self {
        Self {
            style: Style::Smooth,
            world: Settings::default(),
            endless: false,
            rain: 1.0,
            saved: true,
        }
    }
}

impl Rules {
    /// Those of the level that is in play.
    pub fn of(scope: &SessionScope) -> Self {
        let is_on = |key, default| scope.setting(key).and_then(Value::as_bool).unwrap_or(default);
        let number = |key| {
            let value = scope.setting(key).and_then(Value::as_f64);
            value.filter(|value| value.is_finite()).map(|value| value.max(0.0))
        };
        let own = Self::default();
        let flows = is_on(FLOW, own.world.flows);
        Self {
            style: if is_on(BLOCKS, false) { Style::Blocks } else { own.style },
            world: Settings {
                flows,
                cell: number(CELL).map_or(own.world.cell, CellSize::nearest),
                steps_per_second: number(STEPS).map_or(own.world.steps_per_second, |steps| {
                    steps.clamp(STEPS_FROM, STEPS_TO).round() as u32
                }),
                dry: number(DRY).map_or(own.world.dry, |dry| dry / 1000.0 / 3600.0),
                soak: number(SOAK).map_or(own.world.soak, |soak| soak / 1000.0 / 60.0),
                ..own.world
            },
            // What lies still does not run out either.
            endless: is_on(ENDLESS, own.endless) || !flows,
            rain: number(RAIN).unwrap_or(own.rain),
            saved: is_on(SAVED, own.saved),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(settings: Value) -> Rules {
        let mut scope = SessionScope::default();
        scope.set_settings(settings);
        Rules::of(&scope)
    }

    #[test]
    fn a_level_says_what_is_not_as_every_level_has_it() {
        assert_eq!(of(serde_json::json!({})), Rules::default());
        // As the editor shows it.
        assert_eq!(
            of(serde_json::json!({ (SOAK): 12.0, (STEPS): 30, (CELL): 0.5 })),
            Rules::default()
        );
        let rules = of(serde_json::json!({ (CELL): 1.1, (DRY): 3.6, (STEPS): 1000, (RAIN): -2, (FLOW): false }));
        assert_eq!(rules.world.cell, CellSize::One);
        assert_eq!(rules.world.steps_per_second, 120);
        assert!((rules.world.dry - 1.0e-6).abs() < 1.0e-15);
        assert_eq!((rules.rain, rules.world.flows, rules.endless), (0.0, false, true));
    }
}
