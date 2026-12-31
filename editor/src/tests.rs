//! The tab without a window on a screen: a file is opened, changed, undone and
//! saved.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use fluids_component::fluids::{FluidFile, Value};
use gpui::{AppContext as _, Entity, Modifiers, TestAppContext, VisualTestContext, px, size};
use ui::dock::Panel as _;

use crate::panel::{FluidEditor, worth};

const SLIME: &str = r#"{ "viscosity": 0.00002, "tags": ["toxic"], "values": { "hurts": 4 } }"#;

struct Open {
    _folder: tempfile::TempDir,
    path: PathBuf,
    editor: Entity<FluidEditor>,
}

fn write(path: &Path, text: &str) {
    engine_fs::virtual_fs::write_file(path, text.as_bytes()).unwrap();
}

fn on_disk(path: &Path) -> FluidFile {
    FluidFile::parse(&engine_fs::virtual_fs::read_to_string(path).unwrap()).unwrap()
}

/// Draws until `done`: files are read and written on their own threads.
fn until(cx: &mut VisualTestContext, what: &str, done: impl Fn(&mut VisualTestContext) -> bool) {
    let started = Instant::now();
    loop {
        cx.update(|window, cx| window.draw(cx).clear());
        cx.run_until_parked();
        if done(cx) {
            return;
        }
        assert!(started.elapsed() < Duration::from_secs(30), "never happened: {what}");
        cx.executor().advance_clock(Duration::from_millis(200));
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn open<'a>(cx: &'a mut TestAppContext, text: &str) -> (Open, &'a mut VisualTestContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        ui::init(cx);
        ui::themes::init(cx);
    });
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("slime.fluid");
    write(&path, text);
    let (opened, mut editor) = (path.clone(), None);
    let (_, cx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| FluidEditor::new(opened, None, window, cx));
        editor = Some(view.clone());
        ui::Root::new(view.into(), window, cx)
    });
    cx.simulate_resize(size(px(800.0), px(2000.0)));
    let editor = editor.unwrap();
    let open = Open {
        _folder: folder,
        path,
        editor,
    };
    until(cx, "the file is read", |cx| {
        open.editor
            .read_with(cx, |editor, cx| !editor.document.read(cx).is_reading())
    });
    (open, cx)
}

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let bounds = cx.debug_bounds(selector);
    let bounds = bounds.unwrap_or_else(|| panic!("{selector} is not on screen"));
    cx.simulate_click(bounds.center(), Modifiers::default());
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear());
}

fn fluid(open: &Open, cx: &mut VisualTestContext) -> FluidFile {
    open.editor
        .read_with(cx, |editor, cx| editor.document.read(cx).fluid().clone())
}

#[gpui::test]
fn a_fluid_is_changed_undone_and_saved(cx: &mut TestAppContext) {
    let (open, cx) = open(cx, SLIME);
    let read = fluid(&open, cx);
    assert_eq!(read, FluidFile::parse(SLIME).unwrap());
    let shown = |cx: &mut VisualTestContext| {
        open.editor
            .read_with(cx, |editor, _| editor.shows().map(str::to_owned).collect::<Vec<_>>())
    };
    assert!(shown(cx).contains(&"thickness".into()) && !shown(cx).contains(&"warmth".into()));

    // A gas has other settings.
    open.editor.update(cx, |editor, cx| {
        editor
            .document
            .update(cx, |document, cx| document.edit("gas", cx, |f| f.gas = true));
    });
    until(cx, "the form is a gas's", |cx| {
        let shown = shown(cx);
        shown.contains(&"warmth".into()) && !shown.contains(&"thickness".into())
    });

    click(cx, "fluid-value-add");
    assert_eq!(fluid(&open, cx).values["value"], Value::Number(0.0));
    click(cx, "fluid-undo");
    click(cx, "fluid-undo");
    assert_eq!(fluid(&open, cx), read);
    click(cx, "fluid-redo");
    assert!(open.editor.read_with(cx, |editor, cx| editor.tab_unsaved(cx)));
    click(cx, "fluid-save");
    until(cx, "it is saved", |cx| {
        open.editor.read_with(cx, |editor, cx| !editor.tab_unsaved(cx))
    });
    assert_eq!(on_disk(&open.path), FluidFile { gas: true, ..read });
}

/// The asset tools replace an open fluid as one step each time, and it is saved.
#[gpui::test]
fn an_open_fluid_is_replaced_as_one_step_and_saved(cx: &mut TestAppContext) {
    use plugin_editor_api::{AssetEditor, OpenAssetState};

    let (open, cx) = open(cx, SLIME);
    let read = fluid(&open, cx);
    let tools = AssetEditor::of::<crate::document::Document>();
    let look = |cx: &mut VisualTestContext| match cx.update(|_, cx| (tools.look)(&open.path, cx)) {
        Some(OpenAssetState::Ready { text, saved, .. }) => (FluidFile::parse(&text).unwrap(), saved),
        other => panic!("{other:?}"),
    };
    assert_eq!(look(cx), (read.clone(), true));

    // The second comes right after the first, and is not one step with it.
    for density in [900.0, 800.0] {
        let next = FluidFile {
            density,
            ..FluidFile::default()
        };
        let text = crate::document::text(&next);
        cx.update(|_, cx| (tools.replace)(&open.path, &text, cx)).unwrap();
        until(cx, "it is saved", |cx| look(cx).1);
        assert_eq!((look(cx).0, on_disk(&open.path)), (next.clone(), next));
    }
    let undo = |cx: &mut VisualTestContext| {
        open.editor.update(cx, |editor, cx| {
            editor.document.update(cx, |document, cx| document.undo(cx))
        });
        fluid(&open, cx)
    };
    assert_eq!(undo(cx).density, 900.0);
    assert_eq!(undo(cx), read);
}

#[gpui::test]
fn what_someone_else_wrote_is_taken_or_asked_about(cx: &mut TestAppContext) {
    let (open, cx) = open(cx, SLIME);
    let look_again = |cx: &mut VisualTestContext| {
        open.editor.update(cx, |editor, cx| {
            editor.document.update(cx, |document, cx| document.look_again(cx));
        });
    };
    write(&open.path, r#"{ "density": 900 }"#);
    look_again(cx);
    until(cx, "their file is shown", |cx| fluid(&open, cx).density == 900.0);

    open.editor.update(cx, |editor, cx| {
        editor
            .document
            .update(cx, |document, cx| document.edit("", cx, |f| f.glide = 5.0));
    });
    write(&open.path, r#"{ "density": 800 }"#);
    look_again(cx);
    until(cx, "it asks", |cx| cx.debug_bounds("fluid-theirs").is_some());
    let mine = fluid(&open, cx);
    assert_eq!((mine.density, mine.glide), (900.0, 5.0));
    click(cx, "fluid-theirs");
    assert_eq!((fluid(&open, cx).density, fluid(&open, cx).glide), (800.0, 40.0));
}

#[gpui::test]
fn a_file_that_cannot_be_read_is_left_alone(cx: &mut TestAppContext) {
    let broken = r#"{ "wetness": 1 }"#;
    let (open, cx) = open(cx, broken);
    open.editor.update(cx, |editor, cx| {
        editor.document.update(cx, |document, cx| {
            document.edit("", cx, |fluid| fluid.gas = true);
            document.save(cx);
        });
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("fluid-value-add").is_none());
    assert_eq!(engine_fs::virtual_fs::read_to_string(&open.path).unwrap(), broken);
}

#[test]
fn what_reads_as_a_number_is_one() {
    assert_eq!(worth(" 4.5 "), Value::Number(4.5));
    assert_eq!(worth("Goo"), Value::Text("Goo".into()));
    assert_eq!(worth("nan"), Value::Text("nan".into()));
}
