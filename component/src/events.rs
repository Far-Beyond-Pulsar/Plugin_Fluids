//! What the components tell scripts, in the `fluids` event namespace. Each
//! event carries the object the component is on and the component, and some
//! say more.

use std::collections::HashMap;

use pulsar_events::gamma::{Channel, DynEvent, DynValue, EventDescriptor, FieldType};
use pulsar_events::{EventCategory, EventHub};
use pulsar_scenedb::Entity;
use pulsar_world_registry::pulsar_script_vm::{EventDecl, EventField, Type};

/// An event of a component class.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Told {
    /// The class that raises it.
    pub class: &'static str,
    pub name: &'static str,
    /// What it says besides whose it is.
    says: &'static [(&'static str, FieldType)],
}

const SENSOR: &str = "FluidSensorComponent";
const CONTAINER: &str = "FluidContainerComponent";
/// The gas it is about, by its name.
const WHICH: &[(&str, FieldType)] = &[("gas", FieldType::Str)];
/// The fluid that moved, by its name, and how many litres of it.
const MOVED: &[(&str, FieldType)] = &[("fluid", FieldType::Str), ("litres", FieldType::F64)];

const fn told(class: &'static str, name: &'static str, says: &'static [(&'static str, FieldType)]) -> Told {
    Told { class, name, says }
}

/// Fluid rose over the sensor.
pub const SUBMERGED: Told = told(SENSOR, "submerged", &[]);
/// Fluid fell below the sensor.
pub const SURFACED: Told = told(SENSOR, "surfaced", &[]);
/// A gas is as much of the air at the sensor as it tells of.
pub const GAS_CAME: Told = told(SENSOR, "gas_came", WHICH);
/// It is less than half of that again.
pub const GAS_LEFT: Told = told(SENSOR, "gas_left", WHICH);
/// A container got more of a fluid. While one runs into it that is told once a
/// frame, with all that came in it.
pub const FILLED: Told = told(CONTAINER, "filled", MOVED);
/// A container has less of a fluid, likewise.
pub const POURED: Told = told(CONTAINER, "poured", MOVED);
/// There is no more room in a container.
pub const FULL: Told = told(CONTAINER, "full", &[]);
/// The last of what a container held is gone.
pub const EMPTY: Told = told(CONTAINER, "empty", &[]);

const ALL: [Told; 8] = [SUBMERGED, SURFACED, GAS_CAME, GAS_LEFT, FILLED, POURED, FULL, EMPTY];

const NAMESPACE: &str = "fluids";
const WHOSE: [&str; 2] = ["entity", "component"];

impl Told {
    fn local_name(self) -> String {
        format!("{}.{}", self.class, self.name)
    }

    pub fn descriptor(self) -> EventDescriptor {
        let whose = WHOSE.map(|field| (field, FieldType::U64));
        let fields = whose.into_iter().chain(self.says.iter().copied());
        EventDescriptor::dynamic_in(NAMESPACE, self.local_name(), fields).expect("`fluids` is not a reserved namespace")
    }

    pub fn declaration(self) -> EventDecl {
        let whose = WHOSE.map(|field| EventField::new(field, Type::Entity));
        let says = self.says.iter().map(|(field, kind)| {
            let kind = match kind {
                FieldType::Str => Type::Str,
                _ => Type::Float,
            };
            EventField::new(*field, kind)
        });
        EventDecl {
            name: format!("{NAMESPACE}::{}", self.local_name()),
            fields: whose.into_iter().chain(says).collect(),
        }
    }
}

/// The events' ids on a hub.
pub(crate) struct Ids {
    hub: EventHub,
    ids: HashMap<&'static str, u64>,
}

impl Ids {
    pub fn on(hub: &EventHub) -> Self {
        let register = |event: Told| {
            hub.register(event.descriptor(), EventCategory::Simulation)
                .inspect_err(|error| tracing::warn!(?event, %error, "fluid event could not be registered"))
                .ok()
        };
        Self {
            ids: ALL
                .into_iter()
                .filter_map(|event| Some((event.name, register(event)?)))
                .collect(),
            hub: hub.clone(),
        }
    }

    pub fn are_on(&self, hub: &EventHub) -> bool {
        self.hub.ptr_eq(hub)
    }

    /// Tells the object's scripts, and whoever listens to the component alone.
    pub fn publish(&self, event: Told, owner: Entity, component: Entity, says: &[DynValue]) {
        let Some(id) = self.ids.get(event.name) else { return };
        for channel in [owner, component] {
            let mut fields = vec![DynValue::U64(owner.bits()), DynValue::U64(component.bits())];
            fields.extend_from_slice(says);
            if let Err(error) = self
                .hub
                .publish_dyn(Channel::Entity(channel.bits()), DynEvent::new(*id, fields))
            {
                tracing::warn!(%error, "fluid event was refused");
            }
        }
    }
}
