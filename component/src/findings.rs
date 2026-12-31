//! What the Problems panel says of a level's fluid components: numbers no
//! fluid world can go by. While the level is edited too, where nothing else
//! looks at them.

use std::sync::atomic::{AtomicU32, Ordering};

use pulsar_findings::{Category, Finding, Severity};
use pulsar_scene_model::Name;
use pulsar_scene_model::attachments::{ComponentOwner, enabled_components};
use pulsar_scenedb::phase::SimulateA;
use pulsar_scenedb::{ChangeCursor, ChangeRead, ComponentChange, Subsystem, World};

use crate::session::InFluid;
use crate::{
    FluidBodyComponent, FluidContainerComponent, FluidFireComponent, FluidPortComponent, FluidSensorComponent,
};

/// A number of a component, with its name and how far it goes.
pub(crate) type Limit = (&'static str, f32, f32, f32);

/// As far as a number that has no end goes.
pub(crate) const ANY: f32 = f32::MAX;

/// Litres there can be of one thing: a cubic kilometre. The fluid world counts
/// in whole numbers, which hold four thousand of those.
pub(crate) const MOST_LITRES: f32 = 1.0e12;

/// Says the first number that is not where it can be.
pub(crate) fn check(limits: &[Limit]) -> Result<(), String> {
    match limits.iter().find(|(_, value, from, to)| !(from..=to).contains(&value)) {
        Some((what, value, from, to)) if *to < ANY => Err(format!("{what} is {value}: it goes from {from} to {to}")),
        Some((what, value, from, _)) if value.is_finite() => Err(format!("{what} is {value}: it is {from} or more")),
        Some((what, value, ..)) => Err(format!("{what} is {value}: it has to be a number")),
        None => Ok(()),
    }
}

/// Tells what is wrong with a level's rules for its fluids, while it plays.
#[derive(Default)]
pub(crate) struct SettingFindings {
    source: Option<String>,
    told: Vec<String>,
}

impl SettingFindings {
    pub fn tell(&mut self, problems: Vec<String>) {
        if problems == self.told {
            return;
        }
        for problem in &problems {
            tracing::warn!("a World Setting of the fluids can not be: {problem}");
        }
        let found = problems.iter().map(|problem| {
            let key = problem.split(' ').next().unwrap_or_default();
            Finding::new(
                key,
                Category::Project,
                Severity::Warning,
                "A World Setting of the fluids can not be",
            )
            .detail(format!("{problem}. Set it in the level's World Settings."))
            .subject("Fluids")
        });
        pulsar_findings::publish(self.source.get_or_insert_with(source), found.collect());
        self.told = problems;
    }
}

impl Drop for SettingFindings {
    fn drop(&mut self) {
        if let Some(source) = &self.source {
            pulsar_findings::publish(source, Vec::new());
        }
    }
}

/// A name for one more source.
fn source() -> String {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    format!("Fluids#{}", NEXT.fetch_add(1, Ordering::Relaxed))
}

/// Tells of a world's fluid components, and again when one changed.
pub struct FluidFindings {
    source: String,
    /// Of the five components, their owners and the names of objects.
    cursors: Option<[ChangeCursor; 7]>,
    changes: Vec<ComponentChange>,
}

impl Default for FluidFindings {
    fn default() -> Self {
        Self {
            source: source(),
            cursors: None,
            changes: Vec::new(),
        }
    }
}

impl Drop for FluidFindings {
    fn drop(&mut self) {
        pulsar_findings::publish(&self.source, Vec::new());
    }
}

impl FluidFindings {
    pub const NAME: &'static str = "pulsar.fluids.findings";

    fn changed(&mut self, world: &World) -> bool {
        let Some(cursors) = &mut self.cursors else {
            self.cursors = Some([
                world.open_change_cursor::<FluidBodyComponent>(),
                world.open_change_cursor::<FluidPortComponent>(),
                world.open_change_cursor::<FluidContainerComponent>(),
                world.open_change_cursor::<FluidSensorComponent>(),
                world.open_change_cursor::<FluidFireComponent>(),
                world.open_change_cursor::<ComponentOwner>(),
                world.open_change_cursor::<Name>(),
            ]);
            return true;
        };
        self.changes.clear();
        let mut lost = false;
        for cursor in cursors {
            lost |= matches!(world.read_changes(cursor, &mut self.changes), ChangeRead::Overflowed);
        }
        lost || !self.changes.is_empty()
    }
}

impl Subsystem for FluidFindings {
    fn name(&self) -> &'static str {
        Self::NAME
    }

    fn simulate_a(&mut self, world: &mut World, _witness: &SimulateA) {
        if self.changed(world) {
            pulsar_findings::publish(&self.source, findings(world));
        }
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
}

/// One for each component that does nothing because of a number in it.
pub fn findings(world: &World) -> Vec<Finding> {
    let mut found = Vec::new();
    find::<FluidBodyComponent>(world, "Fluid Body", &mut found);
    find::<FluidPortComponent>(world, "Fluid Port", &mut found);
    find::<FluidContainerComponent>(world, "Fluid Container", &mut found);
    find::<FluidSensorComponent>(world, "Fluid Sensor", &mut found);
    find::<FluidFireComponent>(world, "Fluid Fire", &mut found);
    found
}

fn find<T: InFluid>(world: &World, what: &str, found: &mut Vec<Finding>) {
    for (_, owner, component) in enabled_components::<T>(world) {
        let Err(problem) = check(&component.limits()) else {
            continue;
        };
        let name = world
            .get::<Name>(owner)
            .map_or("an unnamed object", |name| name.0.as_str());
        found.push(
            Finding::new(
                format!("{what}:{name}"),
                Category::Project,
                Severity::Warning,
                format!("The {what} of {name} does nothing"),
            )
            .detail(format!("{problem}. Set it in the object's properties."))
            .subject("Fluids"),
        );
    }
}
