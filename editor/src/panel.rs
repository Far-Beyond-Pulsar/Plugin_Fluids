//! The tab a `.fluid` file opens in: a form, and how the fluid looks.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use fluids_component::fluids::{FluidFile, Value};
use gpui::prelude::FluentBuilder as _;
use gpui::*;
use plugin_editor_api::{Redo, Undo, UndoService};
use pulsar_reflection::EngineClass as _;
use rust_i18n::t;
use ui::button::{Button, ButtonVariants as _};
use ui::confirm::{ConfirmHost, Confirmation};
use ui::dock::{Panel, PanelEvent};
use ui::input::{Input, InputEvent, InputState};
use ui::{ActiveTheme as _, Disableable as _, IconName, Sizable as _, StyledExt as _, h_flex, v_flex};
use ui_common::reflected_list::FieldRows;

use crate::document::Document;
use crate::provider::EDITOR;
use crate::sheet::{FluidSheet, seen_through};

/// How much of it the swatches look through, in metres.
const DEPTHS: [f32; 5] = [0.1, 0.5, 2.0, 10.0, 50.0];
const GROUPS: [&str; 4] = ["Flow", "Look", "Fire", "Game"];

/// A name and what it is worth, being typed.
struct Pair {
    name: Entity<InputState>,
    value: Entity<InputState>,
    _events: [Subscription; 2],
}

pub struct FluidEditor {
    pub(crate) document: Entity<Document>,
    /// The fluid as the form shows it. What is typed is put here first.
    shown: Arc<Mutex<FluidSheet>>,
    rows: FieldRows,
    pairs: Vec<Pair>,
    values: BTreeMap<String, Value>,
    focus: FocusHandle,
    confirm: ConfirmHost,
    _document_changed: Subscription,
}

impl FluidEditor {
    pub fn new(path: PathBuf, undo: Option<&UndoService>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let document = cx.new(|cx| Document::open(path, undo, cx));
        let shown = Arc::new(Mutex::new(FluidSheet::of(document.read(cx).fluid())));
        Self {
            rows: Self::rows(&document, &shown, window, cx),
            _document_changed: cx.observe_in(&document, window, |this, _, window, cx| {
                this.show(window, cx);
                cx.notify();
            }),
            document,
            shown,
            pairs: Vec::new(),
            values: BTreeMap::new(),
            focus: cx.focus_handle(),
            confirm: ConfirmHost::new(cx),
        }
    }

    fn rows(
        document: &Entity<Document>,
        shown: &Arc<Mutex<FluidSheet>>,
        window: &mut Window,
        cx: &mut App,
    ) -> FieldRows {
        let Ok(sheet) = shown.lock().map(|sheet| sheet.clone()) else {
            unreachable!("nothing panics with the sheet in hand")
        };
        let (read, write, document) = (shown.clone(), shown.clone(), document.downgrade());
        FieldRows::new(
            &sheet,
            "fluid",
            "FluidSheet",
            |sheet, property| sheet.shows(property.name),
            move || Some(read.lock().ok()?.clone()),
            move |now, _, cx| {
                let Ok(mut shown) = write.lock() else { return };
                let before = std::mem::replace(&mut *shown, now.clone());
                drop(shown);
                let what = now.changed_since(&before);
                let _ = document.update(cx, |document, cx| {
                    document.edit(what, cx, |fluid| now.apply(&before, fluid));
                });
            },
            window,
            cx,
        )
    }

    /// Brings the form to what the document holds.
    fn show(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let fluid = self.document.read(cx).fluid().clone();
        let now = FluidSheet::of(&fluid);
        let before = {
            let Ok(mut shown) = self.shown.lock() else { return };
            if now.looks_as(&shown) {
                // What is typed stays as it is typed.
                shown.clone()
            } else {
                std::mem::replace(&mut *shown, now.clone())
            }
        };
        // The rows were made for what is in them, which may be older than
        // `before`: an edit has put itself there already.
        let properties = now.get_properties();
        let wanted = properties.iter().enumerate();
        let wanted = wanted
            .filter(|(_, property)| now.shows(property.name))
            .map(|(at, _)| at);
        if !wanted.eq(self.rows.editors.iter().map(|(at, _)| *at)) {
            self.rows = Self::rows(&self.document, &self.shown, window, cx);
        } else if !now.looks_as(&before) {
            self.rows.refresh(window, cx);
        }
        if fluid.values != self.values {
            self.show_values(&fluid, window, cx);
        }
    }

    /// The properties the form has.
    #[cfg(test)]
    pub(crate) fn shows(&self) -> impl Iterator<Item = &'static str> {
        let properties = FluidSheet::default().get_properties();
        self.rows.editors.iter().map(move |(at, _)| properties[*at].name)
    }

    fn show_values(&mut self, fluid: &FluidFile, window: &mut Window, cx: &mut Context<Self>) {
        self.values = fluid.values.clone();
        self.pairs.clear();
        for (name, value) in &fluid.values {
            let value = match value {
                Value::Number(number) => number.to_string(),
                Value::Text(text) => text.clone(),
            };
            let typed = |text: String, window: &mut Window, cx: &mut Context<Self>| {
                cx.new(|cx| InputState::new(window, cx).default_value(text))
            };
            let (renamed, valued) = (name.clone(), name.clone());
            let name = typed(name.clone(), window, cx);
            let value = typed(value, window, cx);
            let is_done = |event: &InputEvent| matches!(event, InputEvent::Blur | InputEvent::PressEnter { .. });
            let events = [
                cx.subscribe(&name, move |this, name, event, cx| {
                    let new = name.read(cx).value().trim().to_owned();
                    if is_done(event) && !new.is_empty() {
                        this.edit_values(cx, |values| {
                            // Another's name would take its value.
                            if !values.contains_key(&new)
                                && let Some(value) = values.remove(&renamed)
                            {
                                values.insert(new, value);
                            }
                        });
                    }
                }),
                cx.subscribe(&value, move |this, value, event, cx| {
                    if is_done(event) {
                        let value = worth(&value.read(cx).value());
                        this.edit_values(cx, |values| {
                            values.insert(valued.clone(), value);
                        });
                    }
                }),
            ];
            self.pairs.push(Pair {
                name,
                value,
                _events: events,
            });
        }
    }

    pub(crate) fn edit_values(&mut self, cx: &mut Context<Self>, edit: impl FnOnce(&mut BTreeMap<String, Value>)) {
        self.document.update(cx, |document, cx| {
            document.edit("values", cx, |fluid| edit(&mut fluid.values));
        });
    }

    fn toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let document = self.document.read(cx);
        let can_save = document.is_changed() && document.can_edit() && !document.is_contested();
        let (can_undo, can_redo) = (document.can_undo(), document.can_redo());
        let can_revert = document.is_changed();
        let name = document.name();
        let act = |act: fn(&mut Document, &mut Context<Document>)| {
            let document = self.document.clone();
            move |_: &ClickEvent, _: &mut Window, cx: &mut App| document.update(cx, act)
        };
        let button = |id: &'static str, tip: String| {
            Button::new(id)
                .debug_selector(move || id.into())
                .ghost()
                .small()
                .tooltip(tip)
        };
        h_flex()
            .flex_none()
            .h(px(40.0))
            .px_2()
            .gap_1()
            .bg(cx.theme().sidebar)
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                button("fluid-save", t!("Fluids.File.Save").to_string())
                    .icon(IconName::FloppyDisk)
                    .disabled(!can_save)
                    .on_click(act(Document::save)),
            )
            .child(
                button("fluid-undo", t!("Fluids.File.Undo").to_string())
                    .icon(IconName::Undo)
                    .disabled(!can_undo)
                    .on_click(act(Document::undo)),
            )
            .child(
                button("fluid-redo", t!("Fluids.File.Redo").to_string())
                    .icon(IconName::Redo)
                    .disabled(!can_redo)
                    .on_click(act(Document::redo)),
            )
            .child(
                button("fluid-revert", t!("Fluids.File.RevertTip").to_string())
                    .label(t!("Fluids.File.Revert").to_string())
                    .disabled(!can_revert)
                    .on_click(cx.listener(|this, _, window, cx| {
                        let name = this.document.read(cx).name();
                        let ask = Confirmation::discard_unsaved(&[name.into()]);
                        this.confirm.ask(ask, window, cx, |this: &mut Self, _, cx| {
                            this.document.update(cx, Document::revert);
                        });
                    })),
            )
            .child(div().px_2().text_sm().font_semibold().child(name))
    }

    /// What is wrong with the file, across the top.
    fn troubles(&self, cx: &App) -> Vec<AnyElement> {
        let document = self.document.read(cx);
        let line = |text: String, color: Hsla| {
            h_flex()
                .w_full()
                .gap_2()
                .px_3()
                .py_1()
                .text_sm()
                .bg(color.opacity(0.12))
                .child(div().flex_1().min_w_0().child(text))
        };
        let mut troubles = Vec::new();
        if let Some(why) = document.unreadable() {
            let text = t!("Fluids.File.Unreadable", why = why).to_string();
            troubles.push(line(text, cx.theme().danger).into_any_element());
        }
        if let Some(why) = document.not_saved() {
            let text = t!("Fluids.File.NotSaved", why = why).to_string();
            troubles.push(line(text, cx.theme().danger).into_any_element());
        }
        if document.is_contested() {
            let choice = |id: &'static str, label: String, act: fn(&mut Document, &mut Context<Document>)| {
                let document = self.document.clone();
                Button::new(id)
                    .debug_selector(move || id.into())
                    .outline()
                    .xsmall()
                    .label(label)
                    .on_click(move |_, _, cx| document.update(cx, act))
            };
            let text = t!("Fluids.File.Contested").to_string();
            let mine = t!("Fluids.File.KeepMine").to_string();
            let theirs = t!("Fluids.File.LoadTheirs").to_string();
            troubles.push(
                line(text, cx.theme().warning)
                    .child(choice("fluid-mine", mine, Document::keep_mine))
                    .child(choice("fluid-theirs", theirs, Document::load_theirs))
                    .into_any_element(),
            );
        }
        troubles
    }

    /// The fluid in front of something white, ever more of it.
    fn swatches(&self, cx: &App) -> impl IntoElement + use<> {
        let fluid = self.document.read(cx).fluid();
        let muted = cx.theme().muted_foreground;
        let swatch = |metres: f32| {
            let [r, g, b] = seen_through(fluid, metres).map(encoded);
            let color: Hsla = Rgba { r, g, b, a: 1.0 }.into();
            v_flex()
                .flex_1()
                .gap_1()
                .items_center()
                .child(div().w_full().h(px(48.0)).rounded_md().bg(color))
                .child(div().text_xs().text_color(muted).child(format!("{metres} m")))
        };
        h_flex().w_full().gap_2().py_1().children(DEPTHS.map(swatch))
    }

    fn pairs(&self, enabled: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let names: Vec<String> = self.values.keys().cloned().collect();
        let rows = self.pairs.iter().zip(names).enumerate().map(|(at, (pair, name))| {
            let remove = cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.edit_values(cx, |values| drop(values.remove(&name)));
            });
            h_flex()
                .w_full()
                .gap_2()
                .child(div().flex_1().child(Input::new(&pair.name).small().disabled(!enabled)))
                .child(div().flex_1().child(Input::new(&pair.value).small().disabled(!enabled)))
                .child(
                    Button::new(("fluid-value-remove", at))
                        .icon(IconName::Trash)
                        .ghost()
                        .xsmall()
                        .disabled(!enabled)
                        .tooltip(t!("Fluids.File.RemoveValue").to_string())
                        .on_click(remove),
                )
        });
        let rows: Vec<_> = rows.collect();
        let add = cx.listener(|this, _: &ClickEvent, _, cx| {
            this.edit_values(cx, |values| {
                let mut names = (1..).map(|at| match at {
                    1 => "value".to_owned(),
                    at => format!("value_{at}"),
                });
                if let Some(name) = names.find(|name| !values.contains_key(name)) {
                    values.insert(name, Value::Number(0.0));
                }
            });
        });
        v_flex()
            .w_full()
            .gap_1()
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(t!("Fluids.File.Values").to_string()),
            )
            .children(rows)
            .child(
                h_flex().child(
                    Button::new("fluid-value-add")
                        .debug_selector(|| "fluid-value-add".into())
                        .icon(IconName::Plus)
                        .label(t!("Fluids.File.AddValue").to_string())
                        .ghost()
                        .small()
                        .disabled(!enabled)
                        .on_click(add),
                ),
            )
    }

    fn form(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let enabled = self.document.read(cx).can_edit();
        let properties = FluidSheet::default().get_properties();
        let groups = GROUPS.map(|group| {
            let rows = self.rows.editors.iter();
            let rows = rows.filter(|(at, _)| properties[*at].category == Some(group));
            let rows: Vec<_> = rows.map(|(_, editor)| editor.view.clone()).collect();
            v_flex()
                .w_full()
                .gap_1()
                .pb_4()
                .child(div().text_sm().font_semibold().child(match group {
                    "Flow" => t!("Fluids.File.Flow").to_string(),
                    "Look" => t!("Fluids.File.Look").to_string(),
                    "Fire" => t!("Fluids.File.Fire").to_string(),
                    _ => t!("Fluids.File.Game").to_string(),
                }))
                .when(group == "Look", |this| this.child(self.swatches(cx)))
                .children(rows)
                .when(group == "Game", |this| this.child(self.pairs(enabled, cx)))
        });
        v_flex().w_full().max_w(px(640.0)).p_4().children(groups)
    }
}

/// What a value is that was typed: a number if it reads as one.
pub(crate) fn worth(text: &str) -> Value {
    let text = text.trim();
    match text.parse::<f64>() {
        Ok(number) if number.is_finite() => Value::Number(number),
        _ => Value::Text(text.to_owned()),
    }
}

/// A part of a light, 0 to 1, as a screen is told it (sRGB).
fn encoded(part: f32) -> f32 {
    if part <= 0.003_130_8 {
        part * 12.92
    } else {
        1.055 * part.powf(1.0 / 2.4) - 0.055
    }
}

impl EventEmitter<PanelEvent> for FluidEditor {}

impl Focusable for FluidEditor {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.confirm.focus_handle(cx).unwrap_or_else(|| self.focus.clone())
    }
}

impl Panel for FluidEditor {
    fn panel_name(&self) -> &'static str {
        EDITOR
    }

    fn title(&self, _: &Window, cx: &App) -> AnyElement {
        self.document.read(cx).name().into_any_element()
    }

    fn tab_name(&self, cx: &App) -> Option<SharedString> {
        Some(self.document.read(cx).name().into())
    }

    fn tab_icon(&self, _: &App) -> Option<IconName> {
        Some(IconName::Droplet)
    }

    fn tab_unsaved(&self, cx: &App) -> bool {
        self.document.read(cx).is_changed()
    }

    fn can_save_tab(&self, cx: &App) -> bool {
        self.document.read(cx).can_edit()
    }

    fn save_tab(&mut self, _: &mut Window, cx: &mut App) -> ui::dock::SaveTab {
        self.document.update(cx, |document, cx| document.save_then(cx))
    }

    fn panel_file_path(&self, cx: &App) -> Option<PathBuf> {
        Some(self.document.read(cx).path().to_path_buf())
    }
}

impl Render for FluidEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let document = self.document.read(cx);
        if document.is_reading() {
            return ui_common::document_io::loading_view(cx);
        }
        // A form of what could not be read would be a form of water.
        let has_form = document.unreadable().is_none();
        let content = v_flex()
            .size_full()
            .key_context("FluidEditor")
            .track_focus(&self.focus)
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .on_action(cx.listener(|this, _: &Undo, _, cx| {
                this.document.update(cx, Document::undo);
            }))
            .on_action(cx.listener(|this, _: &Redo, _, cx| {
                this.document.update(cx, Document::redo);
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.modifiers.secondary() && event.keystroke.key == "s" {
                    cx.stop_propagation();
                    this.document.update(cx, Document::save);
                }
            }))
            .child(self.toolbar(cx))
            .children(self.troubles(cx))
            .when(has_form, |this| {
                this.child(
                    div()
                        .id("fluid-form")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .child(self.form(cx)),
                )
            });
        self.confirm.wrap(content).into_any_element()
    }
}
