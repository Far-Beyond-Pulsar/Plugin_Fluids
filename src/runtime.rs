//! What the fluids plugin registers for a game and the editor.

use engine_backend::scene::class_spec::ActorTable;
use engine_backend::scene::game_hooks::{AssetChangedRegistration, BeforeSaveRegistration, LevelEndRegistration};
use engine_backend::scene::{ClassSpec, ComponentsBuilder};
use fluids_component::at_rest::BodiesAtRest;
use fluids_component::findings::FluidFindings;
use fluids_component::fluids::{FluidFile, file};
use fluids_component::{
    FluidBodyComponent, FluidContainerComponent, FluidFireComponent, FluidPortComponent, FluidSensorComponent,
    FluidStateComponent, events, online, session,
};
use pulsar_class::replication::ReplicatedStateRegistration;
use pulsar_content::PathFileReader;
use pulsar_world_registry::{
    ComponentEventRegistration, Presentation, SceneSubsystemRegistration, System, systems::COMPONENTS,
};

/// Hands the frame's changes to the fluid world, and its events to the game:
/// after physics and the scripts moved things. The surface it leaves is drawn
/// in the same frame.
const STEP: System = System::new("pulsar.fluids.step", session::step).after(&[COMPONENTS]);

// What the components tell scripts. Class-scoped, so they are link-time
// registrations.
macro_rules! tells {
    ($($event:ident),*) => {$(
        inventory::submit! {
            ComponentEventRegistration {
                class_name: events::$event.class,
                descriptor: || events::$event.descriptor(),
                declaration: || events::$event.declaration(),
            }
        }
    )*};
}
tells!(SUBMERGED, SURFACED, GAS_CAME, GAS_LEFT, FILLED, POURED, FULL, EMPTY);

pub(crate) fn build(p: &mut pulsar_plugins::PluginBuilder) {
    // Each component joins the session's fluid world when it begins play and
    // leaves it when it ends. The step comes with the body's class.
    p.components()
        .class::<FluidBodyComponent>(ClassSpec {
            systems: &[STEP],
            actor: Some(ActorTable::of_world::<FluidBodyComponent>()),
            ..ClassSpec::default()
        })
        .class::<FluidPortComponent>(ClassSpec {
            actor: Some(ActorTable::of_world::<FluidPortComponent>()),
            ..ClassSpec::default()
        })
        .class::<FluidContainerComponent>(ClassSpec {
            actor: Some(ActorTable::of_world::<FluidContainerComponent>()),
            ..ClassSpec::default()
        })
        .class::<FluidSensorComponent>(ClassSpec {
            actor: Some(ActorTable::of_world::<FluidSensorComponent>()),
            ..ClassSpec::default()
        })
        .class::<FluidFireComponent>(ClassSpec {
            actor: Some(ActorTable::of_world::<FluidFireComponent>()),
            ..ClassSpec::default()
        })
        // What a saved game keeps of the fluid. The session makes these.
        .class::<FluidStateComponent>(ClassSpec {
            presentation: Presentation::Internal,
            ..ClassSpec::default()
        });

    // While a level is edited, its bodies are seen at rest.
    p.add(SceneSubsystemRegistration {
        origin: p.origin(),
        name: BodiesAtRest::NAME,
        install: |scene| scene.register_subsystem(BodiesAtRest::default()),
    });

    // The Problems panel says what no fluid world can go by.
    p.add(SceneSubsystemRegistration {
        origin: p.origin(),
        name: FluidFindings::NAME,
        install: |scene| scene.register_subsystem(FluidFindings::default()),
    });

    // What floats or swims asks where the fluid is, how deep and how it flows.
    p.add(pulsar_liquids::LiquidsRegistration {
        origin: p.origin(),
        name: "fluids.world",
        liquids: fluids_component::liquids::liquids,
    });

    // The next level starts without this one's water. What a player carries
    // stays in the bucket.
    p.add(LevelEndRegistration {
        origin: p.origin(),
        name: "fluids.level",
        level_ended: session::level_ended,
    });
    p.add(BeforeSaveRegistration {
        origin: p.origin(),
        name: "fluids.state",
        before_save: session::before_save,
    });

    // The game's own fluids ship with the levels that name them.
    p.add(PathFileReader {
        origin: p.origin(),
        extension: file::EXTENSION,
        needs: FluidFile::needs,
    });

    // An edited fluid flows and looks as its file says now.
    p.add(AssetChangedRegistration {
        origin: p.origin(),
        name: "fluids.files",
        on_changed: fluids_component::fluids::asset_changed,
    });

    // Players see the server's water.
    p.add(ReplicatedStateRegistration {
        origin: p.origin(),
        name: "fluids.world",
        news: online::news,
        hear: online::hear,
    });
}

#[cfg(test)]
mod tests {
    /// Every registration of the plugin names this root, so it resolves to
    /// the plugin's id.
    #[test]
    fn every_registration_resolves_to_the_plugin() {
        let ours: Vec<_> = pulsar_plugins::contributions()
            .into_iter()
            .filter(|summary| summary.origin == pulsar_plugins::origin!())
            .collect();
        assert!(ours.iter().any(|summary| summary.category == "component.class"));
        for summary in &ours {
            assert_eq!(
                pulsar_plugins::plugin_of(summary.origin).map(|plugin| plugin.id.as_str()),
                Some("pulsar.fluids"),
                "{summary:?}"
            );
        }
    }
}
