//! The file being edited: its undo history, whether it is saved, and what
//! someone else wrote to it meanwhile.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use fluids_component::fluids::FluidFile;
use gpui::{App, Context, Task};
use plugin_editor_api::undo::lock;
use plugin_editor_api::{DocumentId, EditsAsset, OpenAssetState, SharedHistory, UndoEntry, UndoService, track_asset};
use ui::collab::Change;
use ui_common::document_io;

/// Changes to one thing that are closer together are undone together: a drag.
const TOGETHER: Duration = Duration::from_millis(900);
/// A burst of file events (a save, a checkout) is one change.
const SETTLE: Duration = Duration::from_millis(150);
/// The whole fluid was replaced: always a step of its own.
const REPLACED: &str = "replaced";

/// One step to undo: only what it changed.
struct Edit {
    change: Change,
    what: String,
    at: Instant,
}

impl UndoEntry for Edit {
    fn merge(&mut self, next: &Self) -> bool {
        let same = self.what == next.what && self.what != REPLACED;
        let one = same && next.at.saturating_duration_since(self.at) < TOGETHER;
        if one {
            self.at = next.at;
            self.change.merge(&next.change);
        }
        one
    }
}

pub struct Document {
    path: PathBuf,
    fluid: FluidFile,
    history: SharedHistory<Edit>,
    /// The file's text as it was last read or written here.
    on_disk: String,
    /// What someone else wrote while there were unsaved changes.
    theirs: Option<String>,
    /// Why the file could not be read. It is left alone.
    unreadable: Option<String>,
    not_saved: Option<String>,
    /// The file is being read: nothing is changed or saved until it is.
    reading: Option<Task<()>>,
    /// It is being compared with what is here, which goes on being edited.
    looking: Option<Task<()>>,
    _watching: Task<()>,
}

fn json(fluid: &FluidFile) -> serde_json::Value {
    serde_json::to_value(fluid).unwrap_or_default()
}

/// A fluid's file.
pub(crate) fn text(fluid: &FluidFile) -> String {
    serde_json::to_string_pretty(fluid).unwrap_or_default() + "\n"
}

/// How the asset tools read and replace an open fluid.
impl EditsAsset for Document {
    fn asset_path(&self) -> Option<&Path> {
        Some(&self.path)
    }

    fn asset_state(&self, _: &App) -> OpenAssetState {
        if self.is_reading() {
            return OpenAssetState::Reading;
        }
        if let Some(why) = &self.unreadable {
            return OpenAssetState::Unreadable(why.clone());
        }
        OpenAssetState::Ready {
            text: text(&self.fluid),
            saved: !self.is_changed(),
            save_failed: self.not_saved.clone(),
        }
    }

    fn replace_asset(&mut self, text: &str, cx: &mut Context<Self>) -> Result<(), String> {
        if !self.can_edit() || self.is_contested() {
            return Err("its editor cannot save it".to_owned());
        }
        let fluid = FluidFile::parse(text)?;
        self.edit(REPLACED, cx, |held| *held = fluid);
        self.save(cx);
        Ok(())
    }
}

impl Document {
    pub fn open(path: PathBuf, undo: Option<&UndoService>, cx: &mut Context<Self>) -> Self {
        track_asset(cx);
        let history = SharedHistory::default();
        if let Some(undo) = undo {
            undo.adopt(&DocumentId::for_path(&path), &history);
        }
        let mut document = Self {
            path,
            fluid: FluidFile::default(),
            history,
            on_disk: String::new(),
            theirs: None,
            unreadable: None,
            not_saved: None,
            reading: None,
            looking: None,
            _watching: Self::watch(cx),
        };
        document.revert(cx);
        document
    }

    pub fn fluid(&self) -> &FluidFile {
        &self.fluid
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The fluid's: its file's, without the ending.
    pub fn name(&self) -> String {
        let name = self.path.file_stem().unwrap_or_default();
        name.to_string_lossy().into_owned()
    }

    pub fn is_reading(&self) -> bool {
        self.reading.is_some()
    }

    pub fn can_edit(&self) -> bool {
        self.reading.is_none() && self.unreadable.is_none()
    }

    pub fn is_changed(&self) -> bool {
        lock(&self.history).is_dirty()
    }

    pub fn can_undo(&self) -> bool {
        self.can_edit() && lock(&self.history).can_undo()
    }

    pub fn can_redo(&self) -> bool {
        self.can_edit() && lock(&self.history).can_redo()
    }

    pub fn unreadable(&self) -> Option<&str> {
        self.unreadable.as_deref()
    }

    pub fn not_saved(&self) -> Option<&str> {
        self.not_saved.as_deref()
    }

    /// Whether someone else changed the file over unsaved changes.
    pub fn is_contested(&self) -> bool {
        self.theirs.is_some()
    }

    /// Changes the fluid. Quick changes of the same `what` are one step.
    pub fn edit(&mut self, what: &str, cx: &mut Context<Self>, edit: impl FnOnce(&mut FluidFile)) {
        if !self.can_edit() {
            return;
        }
        let before = json(&self.fluid);
        edit(&mut self.fluid);
        let change = Change::between(&before, &json(&self.fluid));
        if !change.is_empty() {
            let (what, at) = (what.to_owned(), Instant::now());
            lock(&self.history).push(Edit { change, what, at });
            self.not_saved = None;
        }
        // Also when nothing came of it: what was typed is not what there is.
        cx.notify();
    }

    pub fn undo(&mut self, cx: &mut Context<Self>) {
        self.step(false, cx);
    }

    pub fn redo(&mut self, cx: &mut Context<Self>) {
        self.step(true, cx);
    }

    fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        if !self.can_edit() {
            return;
        }
        let (history, fluid) = (self.history.clone(), &mut self.fluid);
        let apply = |edit: &mut Edit| {
            let now = json(fluid);
            let next = if forward {
                edit.change.redo(&now)
            } else {
                edit.change.revert(&now)
            };
            let next = serde_json::from_value(next);
            next.map(|next| *fluid = next).is_ok()
        };
        let mut history = lock(&history);
        let done = if forward {
            history.redo(apply)
        } else {
            history.undo(apply)
        };
        if done.is_some() {
            cx.notify();
        }
    }

    pub fn save(&mut self, cx: &mut Context<Self>) {
        if !self.can_edit() || self.is_contested() {
            return;
        }
        let text = text(&self.fluid);
        // Before the write, so that its own event finds nothing new.
        self.on_disk = text.clone();
        let written = self.fluid.clone();
        document_io::write(
            cx,
            self.path.clone(),
            move |path| {
                engine_fs::virtual_fs::write_file_atomically(path, text.as_bytes()).map_err(|error| error.to_string())
            },
            move |document, done, cx| {
                match done {
                    // What was changed since is not in the file.
                    Ok(()) if document.fluid != written => {}
                    Ok(()) => lock(&document.history).mark_saved(),
                    Err(error) => document.not_saved = Some(error),
                }
                cx.notify();
            },
        );
    }

    /// Reads the file again, without the unsaved changes.
    pub fn revert(&mut self, cx: &mut Context<Self>) {
        self.reading = Some(self.read(cx, Self::take));
        cx.notify();
    }

    /// What someone else wrote replaces the unsaved changes.
    pub fn load_theirs(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = self.theirs.take() {
            self.take(Ok(text), cx);
        }
    }

    /// The next save replaces what someone else wrote.
    pub fn keep_mine(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = self.theirs.take() {
            self.on_disk = text;
            cx.notify();
        }
    }

    fn read(
        &mut self,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Result<String, String>, &mut Context<Self>) + 'static,
    ) -> Task<()> {
        let read = |path: &Path| engine_fs::virtual_fs::read_to_string(path).map_err(|error| error.to_string());
        document_io::read(cx, &self.path, read, |document, text, cx| {
            then(document, text, cx);
            cx.notify();
        })
    }

    fn take(&mut self, text: Result<String, String>, cx: &mut Context<Self>) {
        self.reading = None;
        self.theirs = None;
        self.not_saved = None;
        let fluid = text.and_then(|text| {
            let fluid = FluidFile::parse(&text);
            self.on_disk = text;
            fluid
        });
        match fluid {
            Ok(fluid) => {
                self.fluid = fluid;
                self.unreadable = None;
            }
            Err(error) => self.unreadable = Some(error),
        }
        lock(&self.history).clear();
        lock(&self.history).mark_saved();
        cx.notify();
    }

    fn watch(cx: &mut Context<Self>) -> Task<()> {
        let mut events = engine_fs::subscribe();
        cx.spawn(async move |this, cx| {
            loop {
                let mut paths = match events.recv().await {
                    Ok(event) => vec![event.path],
                    // Too many at once to have kept them: look.
                    Err(error) if !error.to_string().contains("closed") => Vec::new(),
                    Err(_) => break,
                };
                cx.background_executor().timer(SETTLE).await;
                let missed = paths.is_empty();
                while let Ok(event) = events.try_recv() {
                    paths.push(event.path);
                }
                let looked = this.update(cx, |this, cx| {
                    if (missed || paths.contains(&this.path)) && this.reading.is_none() {
                        this.look_again(cx);
                    }
                });
                if looked.is_err() {
                    break;
                }
            }
        })
    }

    /// Takes a change made elsewhere, or asks when that costs unsaved work.
    pub fn look_again(&mut self, cx: &mut Context<Self>) {
        self.looking = Some(self.read(cx, |this, text, cx| {
            // A file that is gone is written again by the next save.
            let Ok(text) = text else { return };
            if text == this.on_disk {
                this.theirs = None;
            } else if this.is_changed() {
                this.theirs = Some(text);
            } else {
                this.take(Ok(text), cx);
            }
        }));
    }
}
