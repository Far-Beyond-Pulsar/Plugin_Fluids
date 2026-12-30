//! Fluids in the level editor's Create menu: a pond, a spring, a drain and a
//! fire, each an object with its component, which the plugin's root crate
//! registers. Each add is one undoable command.

use fluids_component::{FluidBodyComponent, FluidFireComponent, FluidPortComponent, FluidPortKind};
use ui_level_editor::SceneObjectData;
use ui_level_editor::commands::{CommandResult, SceneCommand, TypedComponent, execute_command};
use ui_level_editor::scene_edit::{ObjectType, Transform};
use ui_level_editor::state::LevelEditorState;

/// How far over the place asked for a pond's surface stands, so that it holds
/// liquid when the place is the ground.
const POND_LIFT: f64 = 1.0;

/// Adds a selected object holding `component`, `lift` metres over where the
/// user asked for it.
fn add(state: &mut LevelEditorState, name: &str, lift: f64, component: TypedComponent) -> CommandResult {
    let mut transform = Transform::default();
    transform.position = state.create_point();
    transform.position[1] += lift;
    // Not `add_object`, which would put it on the place itself.
    let result = execute_command(
        state,
        SceneCommand::AddObjectWithComponents {
            data: SceneObjectData {
                id: String::new(),
                name: name.to_string(),
                object_type: ObjectType::Empty,
                transform,
                visible: true,
                locked: false,
                parent: None,
                children: vec![],
                scene_path: String::new(),
                props: Default::default(),
                component_instances: None,
            },
            parent_id: None,
            components: vec![component],
        },
    );
    if let Some(id) = result.affected_ids.first() {
        execute_command(state, SceneCommand::SelectObject { id: Some(id.clone()) });
    }
    result
}

pub fn create_pond(state: &mut LevelEditorState) -> CommandResult {
    let body = TypedComponent::new(FluidBodyComponent::default());
    add(state, "Pond", POND_LIFT, body)
}

pub fn create_spring(state: &mut LevelEditorState) -> CommandResult {
    let port = TypedComponent::new(FluidPortComponent::default());
    add(state, "Spring", POND_LIFT, port)
}

pub fn create_drain(state: &mut LevelEditorState) -> CommandResult {
    let port = TypedComponent::new(FluidPortComponent {
        kind: FluidPortKind::Drain,
        ..FluidPortComponent::default()
    });
    add(state, "Drain", 0.0, port)
}

pub fn create_fire(state: &mut LevelEditorState) -> CommandResult {
    let fire = TypedComponent::new(FluidFireComponent::default());
    add(state, "Fire", 0.0, fire)
}
