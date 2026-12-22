//! What a sensor tells scripts, in the `fluids` event namespace. Each event
//! carries the object the sensor is on and the sensor.

use pulsar_events::gamma::{Channel, DynEvent, DynValue, EventDescriptor, FieldType};
use pulsar_events::{EventCategory, EventHub};
use pulsar_scenedb::Entity;
use pulsar_world_registry::pulsar_script_vm::{EventDecl, EventField, Type};

/// The class that raises them.
pub const SENSOR: &str = "FluidSensorComponent";
/// Fluid rose over the sensor.
pub const SUBMERGED: &str = "submerged";
/// Fluid fell below the sensor.
pub const SURFACED: &str = "surfaced";

const NAMESPACE: &str = "fluids";
const FIELDS: [&str; 2] = ["entity", "component"];

fn local_name(event: &str) -> String {
    format!("{SENSOR}.{event}")
}

pub fn descriptor(event: &str) -> EventDescriptor {
    EventDescriptor::dynamic_in(
        NAMESPACE,
        local_name(event),
        FIELDS.map(|field| (field, FieldType::U64)),
    )
    .expect("`fluids` is not a reserved namespace")
}

pub fn declaration(event: &str) -> EventDecl {
    EventDecl {
        name: format!("{NAMESPACE}::{}", local_name(event)),
        fields: FIELDS.map(|field| EventField::new(field, Type::Entity)).to_vec(),
    }
}

/// The events' ids on a hub.
pub(crate) struct Ids {
    hub: EventHub,
    submerged: Option<u64>,
    surfaced: Option<u64>,
}

impl Ids {
    pub fn on(hub: &EventHub) -> Self {
        let register = |event| {
            hub.register(descriptor(event), EventCategory::Physics)
                .inspect_err(|error| tracing::warn!(event, %error, "fluid event could not be registered"))
                .ok()
        };
        Self {
            submerged: register(SUBMERGED),
            surfaced: register(SURFACED),
            hub: hub.clone(),
        }
    }

    pub fn are_on(&self, hub: &EventHub) -> bool {
        self.hub.ptr_eq(hub)
    }

    /// Tells the object's scripts, and whoever listens to the sensor alone.
    pub fn publish(&self, owner: Entity, sensor: Entity, submerged: bool) {
        let Some(id) = (if submerged { self.submerged } else { self.surfaced }) else {
            return;
        };
        for channel in [owner, sensor] {
            let fields = vec![DynValue::U64(owner.bits()), DynValue::U64(sensor.bits())];
            if let Err(error) = self
                .hub
                .publish_dyn(Channel::Entity(channel.bits()), DynEvent::new(id, fields))
            {
                tracing::warn!(%error, "fluid event was refused");
            }
        }
    }
}
