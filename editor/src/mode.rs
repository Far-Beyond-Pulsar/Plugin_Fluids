//! The Fluid tool mode. It outlines the level's fluid bodies, ports and fires,
//! puts drag handles on those of the selected object, and shows where its
//! liquid will come to rest ([`crate::settle`]): the shore of a body and where
//! it gets out, or the hollow a spring fills.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use engine_backend::scene::{Name, SceneWorldExt};
use fluids_component::globes::Globes;
use fluids_component::{FluidBodyComponent, FluidFireComponent, FluidPortComponent, FluidPortKind, fluids};
use glam::{DQuat, DVec3};
use gpui::MouseButton;
use pulsar_scenedb::{Entity, World};
use pulsar_solids::{ColumnArea, SolidColumns};
use pulsar_world_registry::pulsar_scene_model::attachments::{self, enabled_components};
use pulsar_world_registry::pulsar_scene_model::hierarchy_transform::world_matrix_of;
use ui_level_editor::extend::handles::{
    self, AxisDrag, BoxShape, Dot, Face, HandleTarget, HandleValue, PropertyDrag, View,
};
use ui_level_editor::tool_modes::EditorCommand;
use ui_level_editor::{
    LevelEditorState, OverlayDepth, OverlayLine, OverlayTriangle, PointerKind, StatusReadout, ToolMode,
    ToolModeContext, ToolModeId, ToolOverlay, ToolPointerEvent, ToolPointerResult,
};

use crate::settle::{Edge, Grid, Pool};

/// The Fluid mode's id.
pub const FLUID_MODE: ToolModeId = ToolModeId("fluids.edit");

const VOLUME: [f32; 4] = [0.30, 0.65, 0.95, 0.35];
const VOLUME_SELECTED: [f32; 4] = [0.30, 0.65, 0.95, 0.85];
const PORT: [f32; 4] = [0.40, 0.95, 0.75, 0.85];
const FIRE: [f32; 4] = [0.95, 0.50, 0.20, 0.85];
const SHORE: [f32; 4] = [0.60, 0.95, 1.0, 1.0];
const LEAK: [f32; 4] = [1.0, 0.25, 0.20, 1.0];
const POOL: [f32; 4] = [0.30, 0.65, 0.95, 0.25];
const HANDLE: [f32; 4] = [1.0, 0.72, 0.16, 1.0];

/// The narrowest and shallowest body and the smallest radius a handle makes.
const LEAST_SIZE: f32 = 1.0;
const LEAST_DEPTH: f32 = 0.1;
const MOST_PORT_RADIUS: f32 = 50.0;
const MOST_FIRE_RADIUS: f32 = 32.0;
/// The preview's columns: at least this wide, about this many along the longer
/// side of a body, and this far round a spring.
const LEAST_COLUMN: f64 = 0.25;
const COLUMNS_ALONG: f64 = 128.0;
const SPRING_REACH: f64 = 32.0;
const SPRING_COLUMN: f64 = 0.5;
/// How long a preview is kept, and how often a changing one is made again.
const KEPT: Duration = Duration::from_secs(1);
const SOONEST: Duration = Duration::from_millis(100);

#[derive(Clone, Copy, Debug, PartialEq)]
enum Grip {
    Face(Face),
    Radius,
}

#[derive(Clone)]
struct Drag {
    axis: AxisDrag,
    grip: Grip,
    property: PropertyDrag,
    /// The values the drag found.
    size: [f32; 2],
    depth: f32,
    radius: f32,
}

/// The mode's state.
#[derive(Clone, Default)]
struct FluidTool {
    drag: Option<Drag>,
}

ui_level_editor::plugin_state!(FluidTool);

/// The selected object, as this mode sees it. Each part has the index of its
/// component in the object's list.
struct Picked {
    object_id: String,
    position: DVec3,
    body: Option<(usize, FluidBodyComponent)>,
    port: Option<(usize, FluidPortComponent)>,
    fire: Option<(usize, FluidFireComponent)>,
}

fn first<T: pulsar_scenedb::Component + Clone>(world: &World, object: Entity) -> Option<(usize, T)> {
    attachments::instances(world, object)
        .into_iter()
        .enumerate()
        .find_map(|(index, instance)| Some((index, world.get::<T>(instance)?.clone())))
}

fn position_of(world: &World, object: Entity) -> Option<DVec3> {
    world_matrix_of(world, object).map(|matrix| matrix.w_axis.truncate())
}

/// The selected object; none while it is locked or hidden.
fn selected(state: &LevelEditorState) -> Option<Picked> {
    let object = state.scene.get_selected_object()?;
    if object.locked || !object.visible {
        return None;
    }
    let world = state.scene.world();
    let entity = world.entity_for(&object.id)?;
    Some(Picked {
        position: position_of(&world, entity)?,
        body: first(&world, entity),
        port: first(&world, entity),
        fire: first(&world, entity),
        object_id: object.id,
    })
}

/// A body's box: along the world's axes, under its object.
fn body_box(position: DVec3, body: &FluidBodyComponent) -> BoxShape {
    let half = DVec3::new(f64::from(body.size[0]), f64::from(body.depth), f64::from(body.size[1])) * 0.5;
    BoxShape {
        center: position - DVec3::Y * half.y,
        rotation: DQuat::IDENTITY,
        half,
    }
}

/// The handles of the selection: the sides and bottom of a body, and the radius
/// of a port or a fire. A body's surface is its object, which the gizmo moves.
fn dots(picked: &Picked) -> Vec<Dot<Grip>> {
    let mut dots = Vec::new();
    if let Some((_, body)) = &picked.body {
        let faces = body_box(picked.position, body).dots(HANDLE);
        dots.extend(
            faces
                .into_iter()
                .filter(|face| !(face.id.axis == 1 && face.id.side > 0.0))
                .map(|face| Dot {
                    id: Grip::Face(face.id),
                    position: face.position,
                    axis: face.axis,
                    color: face.color,
                    size: face.size,
                }),
        );
    }
    let radius = picked
        .port
        .as_ref()
        .map(|(_, port)| port.radius)
        .or_else(|| picked.fire.as_ref().map(|(_, fire)| fire.radius));
    if let Some(radius) = radius {
        dots.push(Dot {
            id: Grip::Radius,
            position: picked.position + DVec3::X * f64::from(radius.max(0.2)),
            axis: DVec3::X,
            color: HANDLE,
            size: 9.0,
        });
    }
    dots
}

fn press(event: &ToolPointerEvent, ctx: &mut ToolModeContext) -> ToolPointerResult {
    // A release that never came.
    finish(ctx.state);
    let mods = event.holding_mods;
    if ctx.state.play.pie.active || mods.alt || mods.shift || mods.secondary() {
        return ToolPointerResult::PassThrough;
    }
    let (Some(view), Some(picked)) = (View::of(ctx), selected(ctx.state)) else {
        return ToolPointerResult::PassThrough;
    };
    let dots = dots(&picked);
    let Some(dot) = handles::pick(&view, &dots, event.norm_x, event.norm_y) else {
        return ToolPointerResult::PassThrough;
    };
    let Some(axis) = AxisDrag::begin(&view, dot.position, dot.axis, event.norm_x, event.norm_y) else {
        return ToolPointerResult::Consumed;
    };
    let grip = dot.id;
    let (size, depth) = picked
        .body
        .as_ref()
        .map_or(([0.0; 2], 0.0), |(_, body)| (body.size, body.depth));
    let (index, class, before, radius) = match grip {
        Grip::Face(face) => {
            let Some((index, _)) = picked.body else {
                return ToolPointerResult::PassThrough;
            };
            let before = if face.axis == 1 {
                ("depth", HandleValue::Number(depth))
            } else {
                ("size", HandleValue::Pair(size))
            };
            (index, "FluidBodyComponent", before, 0.0)
        }
        Grip::Radius => {
            let (index, class, radius) = if let Some((index, port)) = &picked.port {
                (*index, "FluidPortComponent", port.radius)
            } else if let Some((index, fire)) = &picked.fire {
                (*index, "FluidFireComponent", fire.radius)
            } else {
                return ToolPointerResult::PassThrough;
            };
            (index, class, ("radius", HandleValue::Number(radius)), radius)
        }
    };
    let property = PropertyDrag::new(
        HandleTarget {
            object_id: picked.object_id.clone(),
            index,
            class,
        },
        vec![before],
    );
    ctx.state.editor.plugins.get_mut::<FluidTool>().drag = Some(Drag {
        axis,
        grip,
        property,
        size,
        depth,
        radius,
    });
    ToolPointerResult::Consumed
}

fn follow(event: &ToolPointerEvent, ctx: &mut ToolModeContext) -> ToolPointerResult {
    let Some(mut drag) = ctx.state.editor.plugins.get_or_default::<FluidTool>().drag else {
        return ToolPointerResult::PassThrough;
    };
    let travel = View::of(ctx)
        .and_then(|view| drag.axis.travel(&view, event.norm_x, event.norm_y))
        .map(|travel| travel as f32);
    if let Some(travel) = travel {
        let writes = match drag.grip {
            Grip::Face(face) if face.axis == 1 => {
                vec![("depth", HandleValue::Number((drag.depth + travel).max(LEAST_DEPTH)))]
            }
            Grip::Face(face) => {
                // About the middle: the box stays on its object.
                let side = usize::from(face.axis == 2);
                let mut size = drag.size;
                size[side] = (size[side] + 2.0 * travel).max(LEAST_SIZE);
                vec![("size", HandleValue::Pair(size))]
            }
            Grip::Radius => {
                let most = if drag.property.target().class == "FluidFireComponent" {
                    MOST_FIRE_RADIUS
                } else {
                    MOST_PORT_RADIUS
                };
                vec![("radius", HandleValue::Number((drag.radius + travel).clamp(0.0, most)))]
            }
        };
        drag.property.show(ctx.state, writes);
    }
    ctx.state.editor.plugins.get_mut::<FluidTool>().drag = Some(drag);
    ToolPointerResult::Consumed
}

/// Ends the drag under way, keeping what it showed.
fn finish(state: &mut LevelEditorState) -> bool {
    match state.editor.plugins.get_mut::<FluidTool>().drag.take() {
        Some(drag) => {
            drag.property
                .finish(state, rust_i18n::t!("Fluids.Mode.Resize").to_string());
            true
        }
        None => false,
    }
}

fn cancel(state: &mut LevelEditorState) -> bool {
    match state.editor.plugins.get_mut::<FluidTool>().drag.take() {
        Some(drag) => {
            drag.property.cancel(state);
            true
        }
        None => false,
    }
}

// ── The preview ─────────────────────────────────────────────────────────────

/// What a preview was made of.
#[derive(Clone, PartialEq)]
enum Shape {
    Body {
        position: DVec3,
        size: [f32; 2],
        depth: f32,
    },
    Spring {
        position: DVec3,
    },
}

/// What the preview draws, and what the status bar says of it.
#[derive(Clone, Default)]
struct Preview {
    lines: Vec<OverlayLine>,
    triangles: Vec<OverlayTriangle>,
    message: String,
}

struct Cached {
    object_id: String,
    shape: Shape,
    made: Instant,
    preview: Preview,
}

/// What of the selection has a surface to foretell: a liquid body, or a spring
/// of a liquid.
fn shape(picked: &Picked) -> Option<Shape> {
    let liquid = |name| fluids::named(name).is_ok_and(|id| !fluids::is_gas(id));
    if let Some((_, body)) = &picked.body {
        return (body.enabled && liquid(&body.fluid)).then_some(Shape::Body {
            position: picked.position,
            size: body.size,
            depth: body.depth,
        });
    }
    let (_, port) = picked.port.as_ref()?;
    (port.enabled && port.kind == FluidPortKind::Spring && liquid(&port.fluid)).then_some(Shape::Spring {
        position: picked.position,
    })
}

/// The ground of the columns of `area`, as far up as `level`: the top of the
/// highest solid that starts under it. `None` while some of it is loading.
fn ground(world: &World, area: &ColumnArea, level: f64) -> Option<Vec<f64>> {
    let mut solids = SolidColumns::default();
    for (_, placed) in pulsar_solids::sources(world) {
        if !placed.source.columns(area, &mut solids) {
            return None;
        }
    }
    let mut ground = Vec::with_capacity(area.len());
    solids.solid(area.len(), |column| {
        ground.push(
            column
                .iter()
                .filter(|solid| solid.bottom <= level)
                .map(|solid| solid.top)
                .fold(f64::NEG_INFINITY, f64::max),
        );
    });
    Some(ground)
}

/// The line between the two columns of `edge`, at `height`.
fn side(area: &ColumnArea, (from, to): Edge, height: f64, color: [f32; 4]) -> OverlayLine {
    let centre = |at: [isize; 2], axis: usize| area.min[axis] + (at[axis] as f64 + 0.5) * area.cell;
    let [x, z] = [0, 1].map(|axis| (centre(from, axis) + centre(to, axis)) * 0.5);
    // Across the way from one to the other.
    let [dx, dz] = [1, 0].map(|axis| (to[axis] - from[axis]).abs() as f64 * area.cell * 0.5);
    OverlayLine {
        from: [x - dx, height, z - dz],
        to: [x + dx, height, z + dz],
        color,
        width: if color == LEAK { 3.0 } else { 1.5 },
        depth: OverlayDepth::OnTop,
    }
}

fn outlines(area: &ColumnArea, pool: &Pool, preview: &mut Preview) {
    let edges = |edges: &[Edge], color| {
        edges
            .iter()
            .map(|edge| side(area, *edge, pool.level, color))
            .collect::<Vec<_>>()
    };
    preview.lines.extend(edges(&pool.shore, SHORE));
    preview.lines.extend(edges(&pool.leaks, LEAK));
}

/// A tint over the wet columns, one rectangle for each run along x.
fn tint(area: &ColumnArea, pool: &Pool, preview: &mut Preview) {
    let wide = area.size[0] as usize;
    for (row, wet) in pool.wet.chunks(wide).enumerate() {
        let mut start = None;
        for i in 0..=wide {
            match (wet.get(i).copied().unwrap_or(false), start) {
                (true, None) => start = Some(i),
                (false, Some(from)) => {
                    start = None;
                    let x = |i: usize| area.min[0] + i as f64 * area.cell;
                    let z = |j: usize| area.min[1] + j as f64 * area.cell;
                    let corner = |i, j| [x(i), pool.level, z(j)];
                    let [a, b, c, d] = [
                        corner(from, row),
                        corner(i, row),
                        corner(i, row + 1),
                        corner(from, row + 1),
                    ];
                    for corners in [[a, b, c], [a, c, d]] {
                        preview.triangles.push(OverlayTriangle {
                            corners,
                            color: POOL,
                            depth: OverlayDepth::Tested,
                        });
                    }
                }
                _ => {}
            }
        }
    }
}

fn body_preview(world: &World, position: DVec3, size: [f32; 2], depth: f32) -> Preview {
    let size = size.map(|side| f64::from(side.max(0.0)));
    let cell = (size[0].max(size[1]) / COLUMNS_ALONG).max(LEAST_COLUMN);
    // The box, and one column past it on every side.
    let count = size.map(|side| (side / cell).ceil() as u32 + 2);
    let middle = [position.x, position.z];
    let area = ColumnArea {
        min: [0, 1].map(|axis| middle[axis] - f64::from(count[axis]) * cell * 0.5),
        cell,
        size: count,
    };
    let mut preview = Preview::default();
    let Some(ground) = ground(world, &area, position.y) else {
        preview.message = rust_i18n::t!("Fluids.Mode.Loading").to_string();
        return preview;
    };
    let grid = Grid {
        size: count.map(|side| side as usize),
        ground,
    };
    let pool = grid.body(position.y, f64::from(depth), |at| {
        [0, 1].into_iter().all(|axis| {
            let centre = area.min[axis] + (at[axis] as f64 + 0.5) * cell;
            (centre - middle[axis]).abs() <= size[axis] * 0.5
        })
    });
    preview.message = if pool.wet.iter().all(|wet| !wet) {
        rust_i18n::t!("Fluids.Mode.Dry").to_string()
    } else if pool.leaks.is_empty() {
        rust_i18n::t!("Fluids.Mode.Holds").to_string()
    } else {
        rust_i18n::t!("Fluids.Mode.Leaks").to_string()
    };
    outlines(&area, &pool, &mut preview);
    preview
}

fn spring_preview(world: &World, position: DVec3) -> Preview {
    let count = (2.0 * SPRING_REACH / SPRING_COLUMN) as u32 + 1;
    let half = f64::from(count) * SPRING_COLUMN * 0.5;
    let area = ColumnArea {
        min: [position.x - half, position.z - half],
        cell: SPRING_COLUMN,
        size: [count; 2],
    };
    let mut preview = Preview::default();
    let Some(ground) = ground(world, &area, position.y) else {
        preview.message = rust_i18n::t!("Fluids.Mode.Loading").to_string();
        return preview;
    };
    let grid = Grid {
        size: [count as usize; 2],
        ground,
    };
    let middle = (count / 2) as isize;
    let (way, pool) = grid.spring([middle; 2]);
    let point = |at: [isize; 2]| {
        let height = grid.ground[at[1] as usize * grid.size[0] + at[0] as usize];
        let [x, z] = [0, 1].map(|axis| area.min[axis] + (at[axis] as f64 + 0.5) * area.cell);
        height.is_finite().then_some([x, height, z])
    };
    preview.lines.extend(way.windows(2).filter_map(|pair| {
        Some(OverlayLine {
            from: point(pair[0])?,
            to: point(pair[1])?,
            color: SHORE,
            width: 1.5,
            depth: OverlayDepth::OnTop,
        })
    }));
    preview.message = if pool.wet.iter().all(|wet| !wet) {
        rust_i18n::t!("Fluids.Mode.Spreads").to_string()
    } else {
        rust_i18n::t!("Fluids.Mode.Fills").to_string()
    };
    outlines(&area, &pool, &mut preview);
    tint(&area, &pool, &mut preview);
    preview
}

fn make_preview(world: &World, shape: &Shape) -> Preview {
    let position = match shape {
        Shape::Body { position, .. } | Shape::Spring { position } => *position,
    };
    let globes = Globes::of(world, pulsar_gravity::LEVEL, || pulsar_solids::sources(world));
    if globes.over(position).is_some() {
        return Preview {
            message: rust_i18n::t!("Fluids.Mode.Planet").to_string(),
            ..Preview::default()
        };
    }
    match *shape {
        Shape::Body { position, size, depth } => body_preview(world, position, size, depth),
        Shape::Spring { position } => spring_preview(world, position),
    }
}

// ── Outlines ────────────────────────────────────────────────────────────────

/// A circle of `radius` metres lying flat round `centre`.
fn ring(centre: DVec3, radius: f64, color: [f32; 4]) -> impl Iterator<Item = OverlayLine> {
    const SIDES: u32 = 32;
    let point = move |i: u32| {
        let (sin, cos) = (f64::from(i) / f64::from(SIDES) * std::f64::consts::TAU).sin_cos();
        (centre + DVec3::new(cos, 0.0, sin) * radius).to_array()
    };
    (0..SIDES).map(move |i| OverlayLine {
        from: point(i),
        to: point(i + 1),
        color,
        width: 1.5,
        depth: OverlayDepth::OnTop,
    })
}

fn named(world: &World, name: &str) -> Option<Entity> {
    world
        .query::<&Name>()
        .find(|(_, other)| other.0 == name)
        .map(|(entity, _)| entity)
}

/// Every fluid body, port and fire of the level.
fn level_outlines(world: &World, chosen: Option<Entity>, lines: &mut Vec<OverlayLine>) {
    for (_, owner, body) in enabled_components::<FluidBodyComponent>(world) {
        if let Some(position) = position_of(world, owner) {
            let color = if chosen == Some(owner) { VOLUME_SELECTED } else { VOLUME };
            lines.extend(body_box(position, body).outline(color, 1.0));
        }
    }
    for (_, owner, port) in enabled_components::<FluidPortComponent>(world) {
        let Some(position) = position_of(world, owner) else {
            continue;
        };
        lines.extend(ring(position, f64::from(port.radius.max(0.2)), PORT));
        if port.kind != FluidPortKind::Pump {
            continue;
        }
        let target = named(world, &port.target).and_then(|target| position_of(world, target));
        if let Some(target) = target {
            lines.push(OverlayLine {
                from: position.to_array(),
                to: target.to_array(),
                color: PORT,
                width: 1.5,
                depth: OverlayDepth::OnTop,
            });
        }
    }
    for (_, owner, fire) in enabled_components::<FluidFireComponent>(world) {
        if let Some(position) = position_of(world, owner) {
            lines.extend(ring(position, f64::from(fire.radius.max(0.2)), FIRE));
        }
    }
}

#[derive(Clone, Default)]
pub struct FluidMode {
    preview: Arc<Mutex<Option<Cached>>>,
}

impl FluidMode {
    fn cached(&self) -> std::sync::MutexGuard<'_, Option<Cached>> {
        self.preview.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The preview of the selection, made again when it changes and now and
    /// then, for ground that changed.
    fn preview(&self, world: &World, picked: &Picked) -> Option<Preview> {
        let shape = shape(picked)?;
        let mut cached = self.cached();
        let keep = cached.as_ref().is_some_and(|cached| {
            let age = cached.made.elapsed();
            cached.object_id == picked.object_id && (age < SOONEST || (cached.shape == shape && age < KEPT))
        });
        if !keep {
            *cached = Some(Cached {
                object_id: picked.object_id.clone(),
                preview: make_preview(world, &shape),
                shape,
                made: Instant::now(),
            });
        }
        cached.as_ref().map(|cached| cached.preview.clone())
    }
}

impl ToolMode for FluidMode {
    fn id(&self) -> ToolModeId {
        FLUID_MODE
    }

    fn label(&self) -> String {
        rust_i18n::t!("Fluids.Mode.Name").to_string()
    }

    fn icon(&self) -> ui::IconName {
        ui::IconName::Droplet
    }

    fn description(&self) -> String {
        rust_i18n::t!("Fluids.Mode.Description").to_string()
    }

    fn on_mode_entered(&mut self, _: &mut ToolModeContext) {}

    fn on_mode_exited(&mut self, ctx: &mut ToolModeContext) {
        cancel(ctx.state);
        *self.cached() = None;
    }

    fn status(&self, ctx: &ToolModeContext) -> Option<StatusReadout> {
        let message = selected(ctx.state).and_then(|picked| {
            shape(&picked)?;
            let cached = self.cached();
            let cached = cached.as_ref()?;
            (cached.object_id == picked.object_id).then(|| cached.preview.message.clone())
        });
        Some(StatusReadout {
            text: message.unwrap_or_else(|| rust_i18n::t!("Fluids.Mode.Hint").to_string()),
            tooltip: None,
        })
    }

    fn overlay(&self, state: &LevelEditorState) -> ToolOverlay {
        let mut overlay = ToolOverlay::default();
        let picked = selected(state);
        let world = state.scene.world();
        let chosen = picked.as_ref().and_then(|picked| world.entity_for(&picked.object_id));
        level_outlines(&world, chosen, &mut overlay.lines);
        let Some(picked) = picked else {
            return overlay;
        };
        // In play the fluid world shows where the liquid really is.
        if !state.play.pie.active
            && let Some(preview) = self.preview(&world, &picked)
        {
            overlay.lines.extend(preview.lines);
            overlay.triangles.extend(preview.triangles);
        }
        handles::draw(&mut overlay, &dots(&picked));
        overlay
    }

    fn on_pointer(&mut self, event: &ToolPointerEvent, ctx: &mut ToolModeContext) -> ToolPointerResult {
        let left = event.button == Some(MouseButton::Left);
        match event.kind {
            PointerKind::Down if left => press(event, ctx),
            PointerKind::Drag => follow(event, ctx),
            PointerKind::Up if left && finish(ctx.state) => ToolPointerResult::Consumed,
            _ => ToolPointerResult::PassThrough,
        }
    }

    fn on_command(&mut self, command: EditorCommand, ctx: &mut ToolModeContext) -> bool {
        command == EditorCommand::Cancel && cancel(ctx.state)
    }

    fn clone_box(&self) -> Box<dyn ToolMode> {
        Box::new(self.clone())
    }
}
