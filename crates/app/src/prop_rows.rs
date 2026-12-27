//! The rows of `view::props` as widgets: for the objects of a project (`properties.rs`)
//! and the elements of a symbol or footprint (`library.rs`).

use std::hash::{Hash, Hasher};
use std::sync::Arc;

use egui::RichText;
use view::DocCore;
use view::props::{Editor, Row, Value};

use crate::fields::{self, Fields};
use crate::theme;
use crate::units;

/// The form of a selection, with what its fields keep between frames.
#[derive(Default)]
pub struct Form {
    /// The selection shown (its hash). Text fields are keyed by it, so an edit never
    /// lands on another one.
    key: u64,
    /// The document's instance, log end and copper generation when `rows` were made.
    state: Option<(u64, u64, u64)>,
    rows: Arc<[Row]>,
    si: fields::SiFields,
    /// The name typed for [`Editor::Add`].
    new_name: String,
    /// The last value that couldn't be set: of which selection and row, and why.
    refused: Option<(u64, Row, String)>,
}

impl Form {
    /// The rows of `selection`, made again only when it or the document changed (or not
    /// even then: `keep`).
    pub fn rows(
        &mut self,
        doc: &DocCore,
        selection: impl Hash,
        keep: bool,
        make: impl FnOnce() -> Vec<Row>,
    ) -> Arc<[Row]> {
        let mut hasher = rustc_hash::FxHasher::default();
        selection.hash(&mut hasher);
        let key = hasher.finish();
        let state = Some((doc.instance(), doc.log_end(), doc.copper_gen()));
        if key != self.key || self.state.is_none() || (self.state != state && !keep) {
            (self.key, self.state, self.rows) = (key, state, make().into());
        }
        self.rows.clone()
    }

    /// Say below `row` why its value couldn't be set.
    pub fn refuse(&mut self, row: Row, why: String) {
        self.refused = Some((self.key, row, why));
    }

    /// Draw `rows` into a grid; an edit goes to `change`.
    pub fn draw<'a>(
        &mut self,
        ui: &mut egui::Ui,
        f: &mut Fields,
        rows: impl Iterator<Item = &'a Row>,
        change: &mut Option<(Row, Value)>,
    ) {
        for row in rows {
            if let Some(v) = self.row(ui, f, row) {
                self.refused = None;
                *change = Some((row.clone(), v));
            }
        }
    }

    /// Draw a property; returns its new value.
    fn row(&mut self, ui: &mut egui::Ui, f: &mut Fields, row: &Row) -> Option<Value> {
        // The top line of a multi-line field, else the middle.
        let label = match row.editor {
            Editor::Text { multiline: true, .. } => fields::label_top(ui, &row.label),
            _ => fields::label(ui, &row.label),
        };
        if let Some(tip) = row.tip {
            label.on_hover_text(tip);
        }
        let value = match row.disabled {
            None => self.editor(ui, f, row),
            Some(why) => {
                let r = ui.add_enabled_ui(false, |ui| self.editor(ui, f, row));
                r.response.on_disabled_hover_text(why);
                None
            }
        };
        ui.end_row();
        if let Some((_, _, why)) = self.refused.as_ref().filter(|(at, r, _)| *at == self.key && r.label == row.label) {
            ui.label("");
            ui.label(RichText::new(why).color(theme::error()));
            ui.end_row();
        }
        value
    }

    pub fn editor(&mut self, ui: &mut egui::Ui, f: &mut Fields, row: &Row) -> Option<Value> {
        let salt = (row.section as u8, &row.label);
        match (&row.editor, &row.first) {
            (Editor::Info, value) => {
                let text = match value {
                    Value::Text(t) => t.clone(),
                    Value::Length(l) => units::fmt(*l),
                    Value::Point(p) => units::fmt_point(*p),
                    _ => String::new(),
                };
                ui.label(text);
                None
            }
            (Editor::Text { multiline, hint }, _) => {
                // Keyed by the selection: an edit never lands on another one.
                let id = ui.make_persistent_id((self.key, salt));
                let (current, hint) = match &row.value {
                    Some(Value::Text(t)) => (t.as_str(), hint.as_str()),
                    _ => ("", "mixed"),
                };
                fields::committed(ui, id, current, *multiline, |e| {
                    let e = if *multiline { e.desired_rows(3) } else { e };
                    e.desired_width(f32::INFINITY).hint_text(hint)
                })
                .1
                .map(Value::Text)
            }
            (Editor::Length { min }, Value::Length(first)) => {
                let value = if let Some(Value::Length(l)) = row.value { Some(l) } else { None };
                f.length_mixed(ui, value, *first, *min).map(Value::Length)
            }
            (Editor::Rule { rule, min }, Value::Rule(first)) => {
                let value = if let Some(Value::Rule(r)) = row.value { Some(r) } else { None };
                ui.horizontal(|ui| {
                    // Room for the "Rule" button or label after the field.
                    let w = ui.available_width() - 52.0;
                    let v = fields::sized(ui, w, |ui| {
                        f.length_mixed(ui, value.map(|v| v.unwrap_or(*rule)), first.unwrap_or(*rule), *min)
                    });
                    if value == Some(None) {
                        ui.label(RichText::new("rule").color(theme::text_dim()));
                    } else if ui.button("Rule").on_hover_text("Use the design rule").clicked() {
                        return Some(Value::Rule(None));
                    }
                    v.map(|v| Value::Rule(Some(v)))
                })
                .inner
            }
            (Editor::Number { max, decimals, speed, suffix }, Value::Number(first)) => {
                let mut v = if let Some(Value::Number(v)) = row.value { v } else { *first };
                let start = v;
                let mut drag = egui::DragValue::new(&mut v)
                    .range(0.0..=*max)
                    .speed(*speed)
                    .max_decimals(*decimals)
                    .suffix(*suffix);
                if row.value.is_none() {
                    drag = drag.custom_formatter(move |v, _| if v == start { "mixed".into() } else { v.to_string() });
                }
                let r = fields::fill(ui, drag);
                f.track(&r);
                (r.changed() && v != start).then_some(Value::Number(v))
            }
            (Editor::Flag { text }, _) => {
                let mut on = row.value == Some(Value::Flag(true));
                let check = egui::Checkbox::new(&mut on, text.as_str()).indeterminate(row.value.is_none());
                let r = ui.add(check);
                let changed = r.changed();
                if let Some(tip) = row.tip {
                    r.on_hover_text(tip);
                }
                changed.then_some(Value::Flag(on))
            }
            (Editor::Angle, _) => {
                let value = if let Some(Value::Angle(a)) = row.value { Some(a) } else { None };
                f.angle(ui, salt, value).map(Value::Angle)
            }
            (Editor::Turns(names), _) => {
                let value = if let Some(Value::Angle(a)) = row.value { Some(a) } else { None };
                fields::rotation_combo(ui, salt, value, *names).map(Value::Angle)
            }
            (Editor::Point, Value::Point(p)) => f.point(ui, *p).map(Value::Point),
            (Editor::Size { min }, Value::Size { w: Some(w0), h: Some(h0) }) => {
                let Some(Value::Size { w, h }) = row.value else { return None };
                fields::pair(ui, |ui, half| {
                    let mut axis = |v, first| fields::sized(ui, half, |ui| f.length_mixed(ui, v, first, *min));
                    let (w, h) = (axis(w, *w0), axis(h, *h0));
                    (w.is_some() || h.is_some()).then_some(Value::Size { w, h })
                })
            }
            (Editor::Choice { options, buttons }, _) => {
                let current = if let Some(Value::Choice(key)) = &row.value { Some(key) } else { None };
                if *buttons {
                    let mut out = None;
                    fields::choices(ui, |ui| {
                        for o in options {
                            let on = current == Some(&o.key);
                            if ui.selectable_label(on, &o.text).clicked() && !on {
                                out = Some(Value::Choice(o.key.clone()));
                            }
                        }
                    });
                    return out;
                }
                let text = match current {
                    None => "mixed",
                    // One that can't be chosen shows by its key.
                    Some(key) => options.iter().find(|o| o.key == *key).map_or(key.as_str(), |o| &o.text),
                };
                let mut out = None;
                fields::combo_box(ui, salt).selected_text(text).show_ui(ui, |ui| {
                    for o in options {
                        let on = current == Some(&o.key);
                        if ui.selectable_label(on, &o.text).clicked() && !on {
                            out = Some(Value::Choice(o.key.clone()));
                        }
                    }
                });
                out
            }
            (Editor::EntryDir, _) => {
                let value = if let Some(Value::Dir(d)) = row.value { Some(d) } else { None };
                crate::sch_ui::entry_dir_picker(ui, value).map(Value::Dir)
            }
            (Editor::Si { unit, empty }, _) => {
                let (value, hint) = match row.value {
                    Some(Value::Si(v)) => (v, *empty),
                    _ => (None, "mixed"),
                };
                self.si.field(ui, (self.key, salt), value, unit, hint).map(Value::Si)
            }
            (Editor::Add { taken }, _) => {
                let mut added = None;
                // The button first (right to left), the field filling what's left.
                let size = egui::vec2(ui.available_width(), ui.spacing().interact_size.y);
                ui.allocate_ui_with_layout(size, egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let name = self.new_name.trim().to_string();
                    let ok = !name.is_empty() && !taken.iter().any(|t| t.eq_ignore_ascii_case(&name));
                    let add = ui.add_enabled(ok, egui::Button::new("Add")).clicked();
                    let r = ui.add(
                        egui::TextEdit::singleline(&mut self.new_name)
                            .hint_text(&*row.label)
                            .desired_width(ui.available_width()),
                    );
                    if add || (ok && fields::entered(ui, &r)) {
                        self.new_name.clear();
                        added = Some(Value::Text(name));
                    }
                });
                added
            }
            // `view::props` pairs each editor with its kind of value.
            (
                Editor::Length { .. }
                | Editor::Rule { .. }
                | Editor::Number { .. }
                | Editor::Point
                | Editor::Size { .. },
                _,
            ) => None,
        }
    }
}

/// A value that changes continuously: one undo step until it's let go.
pub fn is_drag(value: &Value) -> bool {
    match value {
        Value::Length(_)
        | Value::Number(_)
        | Value::Angle(_)
        | Value::Point(_)
        | Value::Size { .. }
        | Value::Rule(Some(_)) => true,
        Value::Text(_) | Value::Flag(_) | Value::Choice(_) | Value::Rule(None) | Value::Dir(_) | Value::Si(_) => false,
    }
}
