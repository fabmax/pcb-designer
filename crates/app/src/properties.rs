//! Properties panel: shows and edits the selected object(s).
//!
//! Every edit is an editor command. Continuous edits (dragging a value) are grouped into
//! one undo step; text fields are committed on Enter or when they lose focus.

use std::sync::Arc;

use editor_core::Command;
use editor_core::copper::{CopperItem, Flag};
use editor_core::query::pin_pad_names;
use egui::RichText;
use model::*;
use view::DocCore;
use view::interaction::new_group;
use view::props::{Editor, Row, Section, Value};

use crate::theme;
use crate::units;

#[derive(Default)]
pub struct Properties {
    group: Option<u64>,
    /// A grouped widget is being dragged or edited this frame.
    active: bool,
    si: crate::fields::SiFields,
    /// The name typed for [`Editor::Add`].
    new_name: String,
    form: Option<Form>,
    /// The last value that couldn't be set: of which objects and row, and why.
    refused: Option<(Vec<ObjectId>, Row, String)>,
}

/// The rows last shown, and what they were made from.
struct Form {
    /// The document's instance, log end and copper generation.
    state: (u64, u64, u64),
    ids: Vec<ObjectId>,
    rows: Arc<[Row]>,
}

struct Ctx<'a> {
    doc: &'a mut DocCore,
    message: &'a mut Option<String>,
}

impl Properties {
    pub fn ui(&mut self, ui: &mut egui::Ui, doc: &mut DocCore, selection: &[ObjectId], message: &mut Option<String>) {
        self.active = false;
        let mut cx = Ctx { doc, message };
        match selection {
            [] => {
                crate::fields::hint(
                    ui,
                    "Nothing selected. Click an object to see and edit its properties; drag a box to select several.",
                );
            }
            ids => self.selected(ui, &mut cx, ids),
        }
        if !self.active && self.group.take().is_some() {
            cx.doc.close_group();
        }
    }

    /// The rows of the selection, made again only when it or the document changed.
    /// `dragging` on the canvas, a huge selection keeps its rows (comparing 10k footprints
    /// takes a frame): what several objects share has no positions in it.
    fn rows(&mut self, doc: &DocCore, ids: &[ObjectId], dragging: bool) -> Arc<[Row]> {
        let keep = dragging && ids.len() > 1000;
        let state = (doc.instance(), doc.log_end(), doc.copper_gen());
        match &self.form {
            Some(f) if (f.state == state || keep) && f.ids == ids => {}
            _ => self.form = Some(Form { state, ids: ids.to_vec(), rows: view::props::form(doc, ids).into() }),
        }
        self.form.as_ref().expect("made above").rows.clone()
    }

    /// What is selected, its properties ([`view::props`]) and what can only be looked at.
    fn selected(&mut self, ui: &mut egui::Ui, cx: &mut Ctx, ids: &[ObjectId]) {
        let single = if let [id] = ids { cx.doc.project().get(*id) } else { None };
        match &single {
            Some(o) => subject(ui, cx.doc, o),
            None => multiple(ui, ids),
        }
        // Not while dragging a value of ours: it has to show.
        let dragging = self.group.is_none() && ui.input(|i| i.pointer.any_down());
        let rows = self.rows(cx.doc, ids, dragging);
        let of = |section, of_parts| rows.iter().filter(move |r: &&Row| r.section == section && r.of_parts == of_parts);
        let mut change = None;
        // An object with nothing to edit may still have a net.
        if single.is_some() || of(Section::Main, false).next().is_some() {
            if single.is_none() {
                let info = "What all the selected objects have. A change sets it on all of them; \"mixed\": their values differ.";
                crate::fields::section(ui, "Shared properties", Some(info));
            }
            grid(ui, |ui| {
                self.draw(ui, ids, of(Section::Main, false), &mut change);
                if let Some(o) = &single {
                    nets(ui, cx.doc, o);
                }
            });
        }
        for section in [Section::Page, Section::TitleBlock] {
            if of(section, false).next().is_none() {
                continue;
            }
            match section {
                Section::Page => crate::fields::section(ui, "Page", None),
                _ => crate::fields::section_note(ui, "Title block", "all sheets"),
            }
            grid(ui, |ui| self.draw(ui, ids, of(section, false), &mut change));
        }
        if of(Section::Main, true).next().is_some() {
            let info = "What the selected parts share. A change sets it on all of them, not on the other objects.";
            crate::fields::section(ui, "Parts", Some(info));
            grid(ui, |ui| self.draw(ui, ids, of(Section::Main, true), &mut change));
        }
        self.simulation(ui, cx, ids, &rows, single.as_ref(), &mut change);
        if let Some((row, value)) = change {
            match view::props::set(cx.doc, ids, &row, &value) {
                Ok(commands) => {
                    self.refused = None;
                    self.run(cx, commands, is_drag(&value));
                }
                Err(why) => self.refused = Some((ids.to_vec(), row, why)),
            }
        }
        if let Some(o) = single {
            self.details(ui, cx, o);
        }
    }

    /// Draw `rows` into a grid; an edit goes to `change`.
    fn draw<'a>(
        &mut self,
        ui: &mut egui::Ui,
        ids: &[ObjectId],
        rows: impl Iterator<Item = &'a Row>,
        change: &mut Option<(Row, Value)>,
    ) {
        for row in rows {
            if let Some(v) = self.row(ui, ids, row) {
                *change = Some((row.clone(), v));
            }
        }
    }

    /// The simulation settings: a section closed at first, for symbols only.
    fn simulation(
        &mut self,
        ui: &mut egui::Ui,
        cx: &Ctx,
        ids: &[ObjectId],
        rows: &[Row],
        single: Option<&Object>,
        change: &mut Option<(Row, Value)>,
    ) {
        let project = cx.doc.project();
        let of = |section| rows.iter().filter(move |r: &&Row| r.section == section);
        let component = match single {
            Some(Object::Symbol(s)) => project.schematic.components.get(s.component),
            _ => None,
        };
        let note = match component {
            Some(c) => crate::sim_form::note(project, c),
            None if of(Section::Simulation).next().is_none() => return,
            None => {
                let excluded =
                    of(Section::Simulation).any(|r| r.label == "Exclude" && r.value == Some(Value::Flag(true)));
                if excluded { "excluded".into() } else { String::new() }
            }
        };
        crate::fields::collapsing_note(ui, "Simulation", &note, "sim_component", false, |ui| {
            grid(ui, |ui| self.draw(ui, ids, of(Section::Simulation), change));
            if let Some(c) = component {
                crate::sim_form::details(ui, project, c);
            }
            let is_add = |r: &&Row| matches!(r.editor, Editor::Add { .. });
            if of(Section::SimParameters).any(|r| !is_add(&r)) {
                crate::fields::hint(ui, "Parameters (empty: the part's value)");
                grid(ui, |ui| self.draw(ui, ids, of(Section::SimParameters).filter(|r| !is_add(r)), change));
            }
            for row in of(Section::SimParameters).filter(is_add) {
                if let Some(v) = self.editor(ui, ids, row) {
                    *change = Some((row.clone(), v));
                }
            }
        });
    }

    /// Run the commands of one edit as one undo step; a drag's edits are one, too.
    fn run(&mut self, cx: &mut Ctx, mut commands: Vec<Command>, drag: bool) {
        let result = match commands.len() {
            0 => return,
            1 => {
                let group = drag.then(|| *self.group.get_or_insert_with(new_group));
                cx.doc.execute_grouped(commands.remove(0), group).map(drop)
            }
            _ => cx.doc.execute_commands(commands),
        };
        if let Err(e) = result {
            *cx.message = Some(e.to_string());
        }
    }

    fn update(&mut self, cx: &mut Ctx, object: Object) {
        self.run(cx, vec![Command::Update { objects: vec![object] }], false);
    }

    /// Draw a property; returns its new value.
    fn row(&mut self, ui: &mut egui::Ui, ids: &[ObjectId], row: &Row) -> Option<Value> {
        // The top line of a multi-line field, else the middle.
        if let Editor::Text { multiline: true, .. } = row.editor {
            crate::fields::label_top(ui, &row.label);
        } else {
            label(ui, &row.label);
        }
        let value = match row.disabled {
            None => self.editor(ui, ids, row),
            Some(why) => {
                let r = ui.add_enabled_ui(false, |ui| self.editor(ui, ids, row));
                r.response.on_disabled_hover_text(why);
                None
            }
        };
        ui.end_row();
        if let Some((_, _, why)) = self.refused.as_ref().filter(|(at, r, _)| at == ids && r.label == row.label) {
            ui.label("");
            ui.label(RichText::new(why).color(theme::error()));
            ui.end_row();
        }
        value
    }

    fn editor(&mut self, ui: &mut egui::Ui, ids: &[ObjectId], row: &Row) -> Option<Value> {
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
                let id = ui.make_persistent_id((ids, salt));
                let (current, hint) = match &row.value {
                    Some(Value::Text(t)) => (t.as_str(), hint.as_str()),
                    _ => ("", "mixed"),
                };
                crate::fields::committed(ui, id, current, *multiline, |e| {
                    let e = if *multiline { e.desired_rows(3) } else { e };
                    e.desired_width(f32::INFINITY).hint_text(hint)
                })
                .1
                .map(Value::Text)
            }
            (Editor::Length { min }, Value::Length(first)) => {
                let value = if let Some(Value::Length(l)) = row.value { Some(l) } else { None };
                self.length(ui, value, *first, *min).map(Value::Length)
            }
            (Editor::Rule { rule, min }, Value::Rule(first)) => {
                let value = if let Some(Value::Rule(r)) = row.value { Some(r) } else { None };
                ui.horizontal(|ui| {
                    // Room for the "Rule" button or label after the field.
                    let w = ui.available_width() - 52.0;
                    let v = crate::fields::sized(ui, w, |ui| {
                        self.length(ui, value.map(|v| v.unwrap_or(*rule)), first.unwrap_or(*rule), *min)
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
                let r = crate::fields::fill(ui, drag);
                self.active |= r.dragged() || r.has_focus();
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
                let (r, a) = crate::fields::angle(ui, salt, value);
                self.active |= r.dragged() || r.has_focus();
                a.map(Value::Angle)
            }
            (Editor::Turns(names), _) => {
                let value = if let Some(Value::Angle(a)) = row.value { Some(a) } else { None };
                crate::fields::rotation_combo(ui, salt, value, *names).map(Value::Angle)
            }
            (Editor::Point, Value::Point(p)) => crate::fields::pair(ui, |ui, w| {
                let mut axis = |v| crate::fields::sized(ui, w, |ui| self.length(ui, Some(v), v, -MAX_LENGTH));
                let (x, y) = (axis(p.x), axis(p.y));
                (x.is_some() || y.is_some()).then(|| Value::Point(Point::new(x.unwrap_or(p.x), y.unwrap_or(p.y))))
            }),
            (Editor::Choice { options, buttons }, _) => {
                let current = if let Some(Value::Choice(key)) = &row.value { Some(key) } else { None };
                if *buttons {
                    let mut out = None;
                    crate::fields::choices(ui, |ui| {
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
                crate::fields::combo_box(ui, salt).selected_text(text).show_ui(ui, |ui| {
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
                self.si.field(ui, (ids, salt), value, unit, hint).map(Value::Si)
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
                    if add || (ok && crate::fields::entered(ui, &r)) {
                        self.new_name.clear();
                        added = Some(Value::Text(name));
                    }
                });
                added
            }
            // `view::props` pairs each editor with its kind of value.
            (Editor::Length { .. } | Editor::Rule { .. } | Editor::Number { .. } | Editor::Point, _) => None,
        }
    }

    /// Length in the display unit, edited by dragging or typing; `value` is `None` when
    /// several objects' lengths differ (a drag starts from `first`).
    fn length(&mut self, ui: &mut egui::Ui, value: Option<Coord>, first: Coord, min: Coord) -> Option<Coord> {
        let (r, v) = units::drag_mixed(ui, value, first, min, MAX_LENGTH);
        self.active |= r.dragged() || r.has_focus();
        v
    }

    /// What one object shows below its properties.
    fn details(&mut self, ui: &mut egui::Ui, cx: &mut Ctx, object: Object) {
        match object {
            Object::Symbol(s) => {
                let Some(c) = cx.doc.project().schematic.components.get(s.component) else { return };
                pin_table(ui, cx.doc, Some(s.id), c.id);
            }
            Object::Footprint(f) => {
                let project = cx.doc.project();
                let c = project.schematic.components.get(f.component);
                let board_part = c.and_then(|c| project.library.parts.get(c.part)).is_none_or(Part::is_board_part);
                if !board_part {
                    pin_table(ui, cx.doc, None, f.component);
                }
            }
            Object::BoardImage(im) => image_problems(ui, cx.doc.project(), im.image, im.at.invert),
            Object::SchImage(im) => image_problems(ui, cx.doc.project(), im.image, im.at.invert),
            Object::FootprintField(mut f) => {
                let project = cx.doc.project();
                let Some(fp) = project.board.footprints.get(f.footprint) else { return };
                let template = editor_core::query::footprint_of_instance(project, fp).and_then(|def| {
                    FootprintField::for_footprint(fp.id, def).into_iter().find(|t| t.text.text == f.text.text)
                });
                if let Some(t) = template
                    && (t.text != f.text || t.layer != f.layer || t.back != f.back)
                    && ui.button("Reset to library position").clicked()
                {
                    (f.text, f.layer, f.back) = (t.text, t.layer, t.back);
                    self.update(cx, Object::FootprintField(f));
                }
            }
            Object::SymbolField(mut f) => {
                let project = cx.doc.project();
                let Some(sym) = project.schematic.symbols.get(f.symbol) else { return };
                let template = editor_core::query::symbol_of_instance(project, sym)
                    .and_then(|def| SymbolField::for_symbol(sym, def).into_iter().find(|t| t.text.text == f.text.text));
                if let Some(t) = template
                    && t.text != f.text
                    && ui.button("Reset to library position").clicked()
                {
                    f.text = t.text;
                    self.update(cx, Object::SymbolField(f));
                }
            }
            _ => {}
        }
    }
}

/// Lengths are below a kilometre.
const MAX_LENGTH: Coord = 1_000_000_000_000;

/// A value that changes continuously: one undo step until it's let go.
fn is_drag(value: &Value) -> bool {
    match value {
        Value::Length(_) | Value::Number(_) | Value::Angle(_) | Value::Point(_) | Value::Rule(Some(_)) => true,
        Value::Text(_) | Value::Flag(_) | Value::Choice(_) | Value::Rule(None) | Value::Dir(_) | Value::Si(_) => false,
    }
}

/// The subject line of one selected object, with what there is to know about it.
fn subject(ui: &mut egui::Ui, doc: &DocCore, object: &Object) {
    let project = doc.project();
    let component = |id: Id| project.schematic.components.get(id);
    let part = |c: &Component| project.library.parts.get(c.part);
    let note = |ui: &mut egui::Ui, text: &str| {
        crate::fields::hint(ui, text);
        ui.add_space(4.0);
    };
    let info = |ui: &mut egui::Ui, title: &str, subtitle: &str, text: &str| {
        crate::fields::subject(ui, title, subtitle, Some(text))
    };
    match object {
        Object::Symbol(s) => {
            let Some((c, part)) = component(s.component).and_then(|c| Some((c, part(c)?))) else { return };
            heading(ui, &c.refdes, &part.name);
            if !part.description.is_empty() {
                note(ui, &part.description);
            }
        }
        Object::Footprint(f) => {
            let Some((c, part)) = component(f.component).and_then(|c| Some((c, part(c)?))) else { return };
            let name = project.library.footprint_of(c.part, c.variant).map_or("?", |fp| &fp.name);
            heading(ui, &c.refdes, name);
            if part.is_board_part() {
                note(ui, "Board part: placed on the board only, no symbol. Its pads have no net.");
            }
        }
        Object::Sheet(sh) => {
            // Sub-sheets show their path; the root's ("/") says nothing.
            let path = if sh.is_root() { String::new() } else { project.schematic.display_path(sh.id) };
            heading(ui, "Sheet", &path);
        }
        Object::Wire(_) => heading(ui, "Wire", ""),
        Object::BusWire(_) => heading(ui, "Bus", ""),
        Object::BusEntry(_) => heading(ui, "Bus entry", ""),
        Object::NoConnect(_) => heading(ui, "No-connect flag", ""),
        Object::PowerFlag(_) => {
            info(ui, "Power flag", "", "Its net counts as powered: power inputs and inputs on it are driven.")
        }
        Object::Junction(_) => heading(ui, "Junction", ""),
        Object::Label(l) => heading(ui, if editor_core::bus::is_bus_name(&l.name) { "Bus label" } else { "Label" }, ""),
        Object::SchText(_) => heading(ui, "Text", ""),
        Object::BoardText(_) => heading(ui, "Board text", ""),
        Object::Track(t) => heading(ui, if t.arc().is_some() { "Arc track" } else { "Track" }, ""),
        Object::Via(_) => heading(ui, "Via", ""),
        Object::Zone(z) => {
            // What the net is called now: the zone follows a renamed net.
            let net = doc.copper().zone_net(z);
            let net = if net.is_empty() { "no net" } else { net };
            let text = "An empty net makes isolated copper: it keeps the clearance to all pads and tracks.";
            info(ui, "Copper zone", net, text);
        }
        Object::Keepout(_) => {
            let text =
                "Zone fills leave the area out; DRC reports tracks, vias, pads and footprints (courtyards) in it.";
            info(ui, "Keepout", "", text);
        }
        Object::BoardGraphic(g) => heading(ui, view::describe::shape_name(&g.shape), ""),
        Object::SchGraphic(g) => heading(ui, view::describe::shape_name(&g.shape), ""),
        Object::BoardImage(_) | Object::SchImage(_) => heading(ui, "Image", ""),
        Object::FootprintField(f) => {
            let c = project.board.footprints.get(f.footprint).and_then(|fp| component(fp.component));
            heading(ui, &format!("{} text", f.label()), c.map_or("?", |c| &c.refdes));
            note(ui, "Moves with its footprint. Drag it, or R to turn it.");
        }
        Object::SymbolField(f) => {
            let c = project.schematic.symbols.get(f.symbol).and_then(|s| component(s.component));
            heading(ui, &format!("{} text", f.label()), c.map_or("?", |c| &c.refdes));
            note(ui, "Moves with its symbol. Drag it, R to turn it, double-click to edit.");
        }
        Object::Component(_)
        | Object::LibSymbol(_)
        | Object::LibFootprint(_)
        | Object::LibPart(_)
        | Object::Image(_) => heading(ui, &format!("{:?}", object.id().kind()), ""),
    }
}

/// The rows about the net of one object.
fn nets(ui: &mut egui::Ui, doc: &DocCore, object: &Object) {
    let id = object.id();
    match object {
        Object::Wire(_) | Object::PowerFlag(_) | Object::Junction(_) => net_rows(ui, doc, id),
        Object::BusWire(_) => bus_rows(ui, doc, id),
        Object::BusEntry(_) => {
            bus_rows(ui, doc, id);
            net_rows(ui, doc, id);
        }
        Object::Label(l) if editor_core::bus::is_bus_name(&l.name) => bus_rows(ui, doc, id),
        Object::Label(_) => net_rows(ui, doc, id),
        Object::Track(t) => copper_net_row(ui, doc, CopperItem::Track(t.id)),
        Object::Via(v) => copper_net_row(ui, doc, CopperItem::Via(v.id)),
        _ => {}
    }
}

/// The selected object's subject line.
fn heading(ui: &mut egui::Ui, title: &str, subtitle: &str) {
    crate::fields::subject(ui, title, subtitle, None);
}

fn grid(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    crate::fields::grid(ui, ui.next_auto_id(), add);
}

use crate::fields::{label, row};

/// Why an image can't be drawn, or what of it is left out.
fn image_problems(ui: &mut egui::Ui, project: &Project, image: Id, invert: bool) {
    let svg = project.images.get(image).map_or("", |f| f.svg.as_str());
    match editor_core::art::convert(svg, invert).as_ref() {
        Err(e) => {
            ui.label(RichText::new(e).color(theme::warn()));
        }
        Ok(art) => {
            for w in &art.warnings {
                ui.label(RichText::new(w).color(theme::text_dim()));
            }
        }
    }
}

/// Net of board copper (from the pads it touches).
fn copper_net_row(ui: &mut egui::Ui, doc: &DocCore, item: CopperItem) {
    let copper = doc.copper();
    let net = copper.net_of(item).unwrap_or("none (not connected to a pad)");
    row(ui, "Net", net.to_string());
    let flag = match copper.get(item).and_then(|c| c.flag) {
        Some(Flag::Short) => "connects different nets (short)",
        Some(Flag::Unconnected) => "touches no pad",
        None => return,
    };
    label(ui, "Problem");
    ui.label(RichText::new(flag).color(theme::warn()));
    ui.end_row();
}

/// Name and members of the bus of a bus wire, entry or label.
fn bus_rows(ui: &mut egui::Ui, doc: &DocCore, id: ObjectId) {
    let Some(bus) = doc.connectivity().bus_of(id) else {
        if matches!(id, ObjectId::BusEntry(_) | ObjectId::Label(_)) {
            label(ui, "Problem");
            ui.label(RichText::new("not on a bus").color(theme::warn()));
            ui.end_row();
        }
        return;
    };
    if bus.name.is_empty() {
        label(ui, "Bus");
        ui.label(RichText::new("unnamed (add a label like D[0..7])").color(theme::warn()));
        ui.end_row();
        return;
    }
    row(ui, "Bus", bus.name.clone());
    const MAX: usize = 64;
    let mut members: Vec<&str> = bus.members.iter().take(MAX).map(String::as_str).collect();
    let more = format!("… {} more", bus.members.len().saturating_sub(MAX));
    if bus.members.len() > MAX {
        members.push(&more);
    }
    label(ui, &format!("Members ({})", bus.members.len()));
    ui.add(egui::Label::new(RichText::new(members.join(" ")).monospace()).wrap());
    ui.end_row();
}

/// Net name and the pins on it.
fn net_rows(ui: &mut egui::Ui, doc: &DocCore, id: ObjectId) {
    let Some(net) = doc.connectivity().net_of(id) else { return };
    row(ui, "Net", net.name.clone());
    const MAX: usize = 12;
    let mut pins: Vec<String> = net.pins.iter().take(MAX).map(|p| p.label()).collect();
    if net.pins.len() > MAX {
        pins.push(format!("… {} more", net.pins.len() - MAX));
    }
    label(ui, "Pins");
    let text = if pins.is_empty() { "none".to_string() } else { pins.join(" ") };
    ui.add(egui::Label::new(RichText::new(text).monospace()).wrap());
    ui.end_row();
}

/// Pins of a placed symbol (or all pins of the component) with their pads and nets.
fn pin_table(ui: &mut egui::Ui, doc: &DocCore, symbol: Option<Id>, component: Id) {
    let conn = doc.connectivity();
    let mut pins: Vec<(&str, String, &str)> = conn
        .nets
        .iter()
        .flat_map(|n| n.pins.iter().map(move |p| (n, p)))
        .filter(|(_, p)| p.component == component && symbol.is_none_or(|s| p.symbol == s))
        .map(|(n, p)| (p.pin_name.as_str(), p.pads.join(", "), n.name.as_str()))
        .collect();
    if pins.is_empty() {
        // Connectivity not computed yet: pads only.
        let names = pin_pad_names(doc.project(), component);
        return simple_pin_table(ui, &names);
    }
    pins.sort_by(|a, b| natural_cmp(&a.1, &b.1).then_with(|| natural_cmp(a.0, b.0)));
    ui.add_space(6.0);
    crate::fields::collapsing(ui, &format!("Pins ({})", pins.len()), "pins", |ui| {
        egui::Grid::new("pins").num_columns(3).striped(true).spacing([12.0, 2.0]).show(ui, |ui| {
            label(ui, "Pin");
            label(ui, "Pad");
            label(ui, "Net");
            ui.end_row();
            for (pin, pads, net) in pins {
                ui.monospace(pin);
                ui.monospace(pads);
                ui.monospace(net);
                ui.end_row();
            }
        });
    });
}

fn simple_pin_table(ui: &mut egui::Ui, pins: &[(String, Vec<String>)]) {
    if pins.is_empty() {
        return;
    }
    ui.add_space(6.0);
    crate::fields::collapsing(ui, &format!("Pins ({})", pins.len()), "pins", |ui| {
        egui::Grid::new("pins").num_columns(2).striped(true).spacing([12.0, 2.0]).show(ui, |ui| {
            label(ui, "Pin");
            label(ui, "Pad");
            ui.end_row();
            for (pin, pads) in pins {
                ui.monospace(pin);
                ui.monospace(pads.join(", "));
                ui.end_row();
            }
        });
    });
}

/// What a kind of object is called in the summary of a selection.
fn kind_name(kind: ObjectKind) -> &'static str {
    match kind {
        ObjectKind::Sheet => "Sheets",
        ObjectKind::Component => "Components",
        ObjectKind::Symbol => "Symbols",
        ObjectKind::Wire => "Wires",
        ObjectKind::BusWire => "Buses",
        ObjectKind::BusEntry => "Bus entries",
        ObjectKind::Junction => "Junctions",
        ObjectKind::NoConnect => "No-connect flags",
        ObjectKind::PowerFlag => "Power flags",
        ObjectKind::Label => "Labels",
        ObjectKind::SchText | ObjectKind::BoardText => "Texts",
        ObjectKind::SchGraphic | ObjectKind::BoardGraphic => "Drawings",
        ObjectKind::SymbolField | ObjectKind::FootprintField => "Reference and value texts",
        ObjectKind::Footprint => "Footprints",
        ObjectKind::Track => "Tracks",
        ObjectKind::Via => "Vias",
        ObjectKind::Zone => "Zones",
        ObjectKind::Keepout => "Keepouts",
        ObjectKind::LibSymbol => "Library symbols",
        ObjectKind::LibFootprint => "Library footprints",
        ObjectKind::LibPart => "Library parts",
        ObjectKind::SchImage | ObjectKind::BoardImage => "Images",
        ObjectKind::Image => "Image files",
    }
}

fn multiple(ui: &mut egui::Ui, ids: &[ObjectId]) {
    heading(ui, &format!("{} objects", ids.len()), "");
    let mut counts: Vec<(ObjectKind, usize)> = Vec::new();
    for id in ids {
        match counts.iter_mut().find(|(k, _)| *k == id.kind()) {
            Some((_, n)) => *n += 1,
            None => counts.push((id.kind(), 1)),
        }
    }
    grid(ui, |ui| {
        for (kind, n) in counts {
            row(ui, kind_name(kind), n.to_string());
        }
    });
    ui.add_space(6.0);
    ui.label(RichText::new("R rotate · X mirror · F flip · Del delete").color(theme::text_dim()));
}

/// Project statistics (Overview panel), by area. Counts of problems show in the warning
/// colour when not zero.
pub fn project_summary(ui: &mut egui::Ui, doc: &DocCore) {
    use crate::fields::{problem_row, section};
    let p = doc.project();
    let conn = doc.connectivity();
    section(ui, "Schematic", None);
    grid(ui, |ui| {
        row(ui, "Components", p.schematic.components.len().to_string());
        row(ui, "Wires", p.schematic.wires.len().to_string());
        row(ui, "Labels", p.schematic.labels.len().to_string());
        if !p.schematic.bus_wires.is_empty() {
            row(ui, "Buses", conn.buses.len().to_string());
        }
        row(ui, "Nets", conn.netlist().filter(|n| n.pins.len() > 1 || n.named).count().to_string());
        problem_row(ui, "Unconnected pins", conn.unconnected.len(), None);
        let severities = conn.problems.iter().filter(|p| !p.excluded).map(|p| p.severity);
        checks_row(ui, "Electrical rules", Some(severities));
    });
    section(ui, "Board", None);
    grid(ui, |ui| {
        row(ui, "Copper layers", p.board.copper_layers().count().to_string());
        row(ui, "Footprints", p.board.footprints.len().to_string());
        row(ui, "Tracks", p.board.tracks.len().to_string());
        row(ui, "Vias", p.board.vias.len().to_string());
        problem_row(ui, "Unrouted", doc.copper().unrouted(), Some("connections"));
        let drc = doc.drc().map(|r| r.violations.iter().filter(|v| !v.excluded).map(|v| v.severity));
        checks_row(ui, "Design rules", drc);
    });
    section(ui, "Library", None);
    grid(ui, |ui| {
        row(ui, "Parts", p.library.parts.len().to_string());
        row(ui, "Symbols", p.library.symbols.len().to_string());
        row(ui, "Footprints", p.library.footprints.len().to_string());
    });
}

/// Errors and warnings of a check ("not run" without findings to count).
fn checks_row(ui: &mut egui::Ui, name: &str, findings: Option<impl Iterator<Item = Severity>>) {
    let Some(findings) = findings else {
        return row(ui, name, "not run".into());
    };
    let (mut errors, mut warnings) = (0, 0);
    for s in findings {
        match s {
            Severity::Error => errors += 1,
            Severity::Warning => warnings += 1,
            Severity::Ignore => {}
        }
    }
    let plural = |n: usize, what: &str| format!("{n} {what}{}", if n == 1 { "" } else { "s" });
    let text = match (errors, warnings) {
        (0, 0) => "OK".to_string(),
        (e, 0) => plural(e, "error"),
        (0, w) => plural(w, "warning"),
        (e, w) => format!("{}, {}", plural(e, "error"), plural(w, "warning")),
    };
    label(ui, name);
    let color = if errors > 0 {
        theme::error()
    } else if warnings > 0 {
        theme::warn()
    } else {
        ui.visuals().text_color()
    };
    ui.label(RichText::new(text).color(color));
    ui.end_row();
}
