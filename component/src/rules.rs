//! How the fluids of a level behave: what its World Settings say.
//!
//! A level says only what is not as [`Rules::default`] has it. They may be
//! others while it plays: the fluid world then goes on by those, and is made
//! again only when its columns get another width.

use fluids_sim::{CellSize, Settings, Style};
use pulsar_component_lifecycle::SessionScope;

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
    /// Those of the level that is in play. What no fluid world can go by is
    /// told to `problems`, with what goes instead.
    pub fn of(scope: &SessionScope, problems: &mut Vec<String>) -> Self {
        let mut said = Said { scope, problems };
        let own = Self::default();
        let flows = said.is_on(FLOW, own.world.flows);
        Self {
            style: if said.is_on(BLOCKS, false) {
                Style::Blocks
            } else {
                own.style
            },
            world: Settings {
                flows,
                cell: said.cell().unwrap_or(own.world.cell),
                steps_per_second: said
                    .number(STEPS, STEPS_FROM, STEPS_TO)
                    .map_or(own.world.steps_per_second, |steps| steps.round() as u32),
                dry: said
                    .number(DRY, 0.0, f64::INFINITY)
                    .map_or(own.world.dry, |dry| dry / 1000.0 / 3600.0),
                soak: said
                    .number(SOAK, 0.0, f64::INFINITY)
                    .map_or(own.world.soak, |soak| soak / 1000.0 / 60.0),
                ..own.world
            },
            // What lies still does not run out either.
            endless: said.is_on(ENDLESS, own.endless) || !flows,
            rain: said.number(RAIN, 0.0, f64::INFINITY).unwrap_or(own.rain),
            saved: said.is_on(SAVED, own.saved),
        }
    }
}

/// What the level says, read a setting at a time.
struct Said<'a> {
    scope: &'a SessionScope,
    problems: &'a mut Vec<String>,
}

impl Said<'_> {
    fn is_on(&mut self, key: &str, default: bool) -> bool {
        let Some(value) = self.scope.setting(key) else {
            return default;
        };
        value.as_bool().unwrap_or_else(|| {
            self.problems.push(format!(
                "{key} is {value}: it is true or false, and is taken as {default}"
            ));
            default
        })
    }

    fn any_number(&mut self, key: &str) -> Option<f64> {
        let value = self.scope.setting(key)?;
        let number = value.as_f64();
        if number.is_none() {
            self.problems.push(format!(
                "{key} is {value}: it has to be a number, and is left as every level has it"
            ));
        }
        number
    }

    fn number(&mut self, key: &str, from: f64, to: f64) -> Option<f64> {
        let number = self.any_number(key)?;
        let held = number.clamp(from, to);
        if held != number {
            let goes = if to.is_finite() {
                format!("it goes from {from} to {to}")
            } else {
                format!("it is {from} or more")
            };
            self.problems
                .push(format!("{key} is {number}: {goes}, and is taken as {held}"));
        }
        Some(held)
    }

    fn cell(&mut self) -> Option<CellSize> {
        let number = self.any_number(CELL)?;
        let cell = CellSize::nearest(number.max(0.0));
        if cell.metres() != number {
            self.problems.push(format!(
                "{CELL} is {number}: columns are 0.25, 0.5, 1 or 2 metres wide, and these are {}",
                cell.metres()
            ));
        }
        Some(cell)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn of(settings: Value) -> Rules {
        let mut scope = SessionScope::default();
        scope.set_settings(settings);
        Rules::of(&scope, &mut Vec::new())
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

    #[test]
    fn what_no_fluid_world_goes_by_is_said() {
        let problems = |settings| {
            let mut scope = SessionScope::default();
            scope.set_settings(settings);
            let mut problems = Vec::new();
            Rules::of(&scope, &mut problems);
            problems
        };
        let all_well = serde_json::json!({
            (CELL): 0.25, (STEPS): 120, (DRY): 0, (SOAK): 0, (RAIN): 40.0, (FLOW): false
        });
        assert!(problems(all_well).is_empty());
        for (key, value, says) in [
            (CELL, serde_json::json!(0), "these are 0.25"),
            (CELL, serde_json::json!(1.1), "these are 1"),
            (STEPS, serde_json::json!(0), "taken as 5"),
            (STEPS, serde_json::json!(1000), "taken as 120"),
            (DRY, serde_json::json!(-1), "taken as 0"),
            (SOAK, serde_json::json!(-0.5), "taken as 0"),
            (RAIN, serde_json::json!("much"), "has to be a number"),
            (FLOW, serde_json::json!(1), "true or false"),
        ] {
            let said = problems(serde_json::json!({ (key): value }));
            assert_eq!(said.len(), 1, "{said:?}");
            assert!(said[0].starts_with(key) && said[0].contains(says), "{said:?}");
        }
    }
}
