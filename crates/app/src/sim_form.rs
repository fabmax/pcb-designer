//! Simulation forms: a part's model (the part form's Simulation section) and a
//! component's simulation settings in Properties show besides their rows ([`view::props`]).

use egui::RichText;
use model::*;
use view::props::sim::{source_unit, switch_states};

use crate::fields::{self, Fields, hint, label};
use crate::theme;

/// The device type picked in the part form.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Choice {
    None,
    Ignore,
    Resistor,
    Capacitor,
    Inductor,
    Primitive(PrimitiveKind),
    Subckt,
    VoltageSource,
    CurrentSource,
    Spice,
}

impl Choice {
    fn of(sim: &Option<SimModel>) -> Choice {
        match sim.as_ref().map(|m| &m.device) {
            None => Choice::None,
            Some(SimDevice::Ignore) => Choice::Ignore,
            Some(SimDevice::Resistor) => Choice::Resistor,
            Some(SimDevice::Capacitor) => Choice::Capacitor,
            Some(SimDevice::Inductor) => Choice::Inductor,
            Some(SimDevice::Primitive { kind, .. }) => Choice::Primitive(*kind),
            Some(SimDevice::Subckt { .. }) => Choice::Subckt,
            Some(SimDevice::VoltageSource) => Choice::VoltageSource,
            Some(SimDevice::CurrentSource) => Choice::CurrentSource,
            Some(SimDevice::Spice { .. }) => Choice::Spice,
        }
    }

    fn options() -> Vec<(Choice, String)> {
        let mut out = vec![
            (Choice::None, "No model".to_string()),
            (Choice::Ignore, "Not simulated".to_string()),
            (Choice::Resistor, "Resistor".to_string()),
            (Choice::Capacitor, "Capacitor".to_string()),
            (Choice::Inductor, "Inductor".to_string()),
        ];
        out.extend(PrimitiveKind::ALL.map(|k| (Choice::Primitive(k), k.label().to_string())));
        out.extend([
            (Choice::Subckt, "Subcircuit".to_string()),
            (Choice::VoltageSource, "Voltage source".to_string()),
            (Choice::CurrentSource, "Current source".to_string()),
            (Choice::Spice, "SPICE line".to_string()),
        ]);
        out
    }

    /// The device, keeping `text` (of the previous device) where the new one takes text;
    /// a primitive without text gets a generic card.
    fn device(self, text: Option<&str>, part: &Part, pins: usize) -> Option<SimDevice> {
        let text = text.filter(|t| !t.trim().is_empty()).map(str::to_string);
        Some(match self {
            Choice::None => return None,
            Choice::Ignore => SimDevice::Ignore,
            Choice::Resistor => SimDevice::Resistor,
            Choice::Capacitor => SimDevice::Capacitor,
            Choice::Inductor => SimDevice::Inductor,
            Choice::Primitive(kind) => {
                SimDevice::Primitive { kind, model: text.unwrap_or_else(|| kind.generic_card(&part.name)) }
            }
            Choice::Subckt => SimDevice::Subckt {
                text: text.unwrap_or_else(|| {
                    let ports: Vec<String> = (1..=pins.max(1)).map(|k| format!("p{k}")).collect();
                    let name: String =
                        part.name.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
                    format!(".subckt {name} {}\n* …\n.ends", ports.join(" "))
                }),
            },
            Choice::VoltageSource => SimDevice::VoltageSource,
            Choice::CurrentSource => SimDevice::CurrentSource,
            Choice::Spice => {
                SimDevice::Spice { template: text.unwrap_or_else(|| "R${REF} ${N1} ${N2} ${VALUE}".to_string()) }
            }
        })
    }
}

/// A pin of a part as the pin combos show it: "IN+" (with the unit: "A: IN+").
fn pin_label(lib: &Library, part: &Part, p: SimPin) -> String {
    let Some(pin) =
        part.units.get(p.unit as usize).and_then(|u| lib.symbols.get(u.symbol)).and_then(|s| s.pins.get(p.pin))
    else {
        return "?".into();
    };
    let l = pin.name.clone();
    if part.units.len() > 1 { format!("{}: {l}", part.units[p.unit as usize].name) } else { l }
}

/// The part form's Simulation section: device, model text with what it parsed to, the
/// SPICE port → pin table and the parameters. Edits `part` in place.
pub fn model_section(ui: &mut egui::Ui, f: &mut Fields, new_param: &mut String, lib: &Library, part: &mut Part) {
    let choice = Choice::of(&part.sim);
    let summary = match &part.sim {
        None => "No model".to_string(),
        Some(m) => match &m.device {
            SimDevice::Primitive { kind, model } => {
                ModelCard::parse(model).map_or(kind.label().to_string(), |c| format!("{} {}", kind.label(), c.name))
            }
            SimDevice::Subckt { text } => {
                SubcktHeader::parse(text).map_or("Subcircuit".to_string(), |h| format!("Subcircuit {}", h.name))
            }
            d => d.label().to_string(),
        },
    };
    fields::section_note(ui, "Simulation", &summary);
    if part.is_board_part() {
        hint(ui, "Board part: not in the schematic, so not simulated.");
        return;
    }
    let pins = lib.sim_pins(part).len();
    ui.horizontal(|ui| {
        label(ui, "Device");
        if let Some(c) = fields::combo(ui, ("sim_device", part.id), &choice, &Choice::options()) {
            let text = part.sim.as_ref().and_then(|m| m.device.text()).map(str::to_string);
            match c.device(text.as_deref(), part, pins) {
                None => part.sim = None,
                Some(device) => match &mut part.sim {
                    Some(m) => m.device = device,
                    None => part.sim = Some(SimModel::new(device)),
                },
            }
        }
    });
    let Some(mut m) = part.sim.clone() else {
        hint(ui, "Without a model the part is left out of simulations, with a warning.");
        return;
    };
    let about = match &m.device {
        SimDevice::Ignore => "Left out of simulations on purpose (connectors, test points), without a warning.",
        SimDevice::Resistor | SimDevice::Capacitor | SimDevice::Inductor => {
            "The component's value is the resistance, capacitance or inductance (10k, 100n; M is mega)."
        }
        SimDevice::VoltageSource | SimDevice::CurrentSource => "The waveform is set on each component, in Properties.",
        SimDevice::Primitive { .. } => "A .model card; the parameters below override its own.",
        SimDevice::Subckt { .. } => "A .subckt … .ends definition; its ports map to the pins below.",
        SimDevice::Spice { .. } => "One SPICE line: ${REF} is the device name, ${VALUE} the value, ${N1}… the nodes.",
    };
    hint(ui, about);
    if m.device != SimDevice::Ignore {
        text_ui(ui, f, lib, part, &mut m);
        ui.add_space(4.0);
        pins_ui(ui, lib, part, &mut m);
        if matches!(m.device, SimDevice::Primitive { .. } | SimDevice::Subckt { .. } | SimDevice::Spice { .. }) {
            ui.add_space(4.0);
            params_ui(ui, f, new_param, part.id, &mut m);
        }
        if matches!(m.device, SimDevice::Subckt { .. }) {
            ui.add_space(4.0);
            control_ui(ui, part.id, &mut m);
        }
    }
    let changed = part.sim.as_ref() != Some(&m);
    part.sim = Some(m);
    if !changed {
        for issue in lib.sim_issues(part) {
            ui.label(RichText::new(issue).color(theme::warn()));
        }
    }
}

/// What the schematic shows on the part while simulating: nothing, a switch's toggle
/// or a potentiometer's slider. The model says so; it needs the control's parameter.
fn control_ui(ui: &mut egui::Ui, part: Id, m: &mut SimModel) {
    let options = [
        (None, "Nothing".to_string()),
        (Some(SimControl::Switch), "A switch to toggle".to_string()),
        (Some(SimControl::Position), "A slider (potentiometer)".to_string()),
    ];
    ui.horizontal(|ui| {
        ui.label("On the schematic");
        if let Some(control) = fields::combo(ui, ("sim_control", part), &m.control, &options) {
            m.control = control;
        }
    });
    if let Some(control) = m.control
        && !m.params.contains_key(control.param())
    {
        let name = control.param();
        let what = if control == SimControl::Switch { "0 (open) or 1 (closed)" } else { "0 to 1" };
        ui.label(
            RichText::new(format!("Add the parameter {name} ({what}): the control sets it.")).color(theme::warn()),
        );
    }
}

/// The model text, and what it parses to.
fn text_ui(ui: &mut egui::Ui, f: &mut Fields, lib: &Library, part: &Part, m: &mut SimModel) {
    let Some(text) = m.device.text().map(str::to_string) else { return };
    let rows = text.lines().count().clamp(1, 12);
    if let Some(new) = f.multiline(ui, ("sim_text", part.id), &text, rows) {
        let ports_before = m.device.ports();
        match &mut m.device {
            SimDevice::Primitive { model, .. } => *model = new,
            SimDevice::Subckt { text } => *text = new,
            SimDevice::Spice { template } => *template = new,
            _ => {}
        }
        // A pasted subcircuit with other ports: map them again.
        let ports = m.device.ports();
        if matches!(m.device, SimDevice::Subckt { .. }) && ports != ports_before {
            m.pins = lib.auto_map_pins(part, &ports);
        }
    }
    let parsed = match &m.device {
        SimDevice::Primitive { model, .. } => ModelCard::parse(model).map(|c| {
            let n = c.params.len();
            format!(".model {} {} · {n} parameter{}", c.name, c.kind, plural(n))
        }),
        SimDevice::Subckt { text } => SubcktHeader::parse(text).map(|h| {
            format!(".subckt {} · {} port{}: {}", h.name, h.ports.len(), plural(h.ports.len()), h.ports.join(" "))
        }),
        SimDevice::Spice { template } => {
            let n = spice_nodes(template);
            Some(format!("{n} node{}", plural(n)))
        }
        _ => None,
    };
    if let Some(p) = parsed {
        ui.label(RichText::new(p).monospace().color(theme::text_dim()));
    }
}

/// SPICE port → part pin. Without explicit pins the automatic ones (symbol order) show
/// greyed; changing a row writes the whole list.
fn pins_ui(ui: &mut egui::Ui, lib: &Library, part: &Part, m: &mut SimModel) {
    let ports = m.device.ports();
    let auto = m.pins.is_empty();
    let current = lib.sim_pins(part);
    let spice = matches!(m.device, SimDevice::Spice { .. });
    let rows = ports.len().max(current.len());
    let mut options: Vec<(Option<SimPin>, String)> = Vec::new();
    for (u, unit) in part.units.iter().enumerate() {
        let Some(sym) = lib.symbols.get(unit.symbol) else { continue };
        let mut pins: Vec<&Pin> = sym.pins.iter().collect();
        pins.sort_by(|a, b| natural_cmp(&a.name, &b.name));
        for pin in pins {
            let sp = SimPin { unit: u as u32, pin: pin.id };
            options.push((Some(sp), pin_label(lib, part, sp)));
        }
    }
    ui.horizontal(|ui| {
        label(ui, "Pins");
        if auto {
            ui.label(RichText::new("automatic: symbol order").color(theme::text_dim()));
        }
        if ui.button("Auto-map").on_hover_text("Ports to pins by name and number (A/K, C/B/E, D/G/S, +/−)").clicked()
        {
            m.pins = lib.auto_map_pins(part, &ports);
        }
        if spice {
            if ui.button("+").on_hover_text("Add a node").clicked() {
                let mut pins = current.clone();
                if let Some(next) = options.iter().filter_map(|o| o.0).find(|p| !pins.contains(p)) {
                    pins.push(next);
                }
                m.pins = pins;
            }
            if ui
                .add_enabled(!current.is_empty(), egui::Button::new("−"))
                .on_hover_text("Remove the last node")
                .clicked()
            {
                let mut pins = current.clone();
                pins.pop();
                m.pins = pins;
            }
        }
    });
    if rows == 0 {
        return;
    }
    let mut set = None;
    let mut remove = None;
    egui::Grid::new(("sim_pins", part.id)).num_columns(3).striped(true).spacing([16.0, 4.0]).show(ui, |ui| {
        for i in 0..rows {
            let port = ports.get(i).map_or("—".to_string(), |p| p.clone());
            ui.label(RichText::new(port).monospace());
            let now = current.get(i).copied();
            ui.scope(|ui| {
                if auto {
                    ui.visuals_mut().override_text_color = Some(theme::text_dim());
                }
                if let Some(Some(p)) = fields::combo(ui, ("sim_pin", part.id, i), &now, &options) {
                    set = Some((i, p));
                }
            });
            if i >= ports.len() && !spice {
                if ui.button("✕").on_hover_text("Not a port of the model: remove").clicked() {
                    remove = Some(i);
                }
            } else {
                ui.label("");
            }
            ui.end_row();
        }
    });
    if let Some((i, p)) = set {
        let mut pins = current.clone();
        if let Some(old) = pins.iter().position(|q| *q == p) {
            // Swap with the row that had it.
            if let Some(prev) = pins.get(i).copied() {
                pins[old] = prev;
            }
        }
        if i < pins.len() {
            pins[i] = p;
        } else {
            pins.push(p);
        }
        m.pins = pins;
    }
    if let Some(i) = remove {
        let mut pins = current;
        pins.remove(i);
        m.pins = pins;
    }
}

/// Parameter name/value rows (`${VALUE}` takes the component's value).
fn params_ui(ui: &mut egui::Ui, f: &mut Fields, new_param: &mut String, id: Id, m: &mut SimModel) {
    label(ui, "Parameters");
    let mut remove = None;
    if !m.params.is_empty() {
        egui::Grid::new(("sim_params", id)).num_columns(3).spacing([12.0, 4.0]).show(ui, |ui| {
            for (k, v) in m.params.iter_mut() {
                ui.label(RichText::new(k).monospace());
                if let Some(new) = f.text_sized(ui, ("sim_param", id, k.as_str()), v, 200.0) {
                    *v = new;
                }
                if ui.button("✕").on_hover_text("Remove").clicked() {
                    remove = Some(k.clone());
                }
                ui.end_row();
            }
        });
    }
    if let Some(k) = remove {
        m.params.remove(&k);
    }
    ui.horizontal(|ui| {
        let r =
            ui.add(egui::TextEdit::singleline(new_param).hint_text("Parameter name (BV, RS, …)").desired_width(200.0));
        let key = new_param.trim().to_string();
        let ok = !key.is_empty() && !m.params.contains_key(&key);
        if ui.add_enabled(ok, egui::Button::new("Add")).clicked() || (ok && fields::entered(ui, &r)) {
            m.params.insert(key, String::new());
            new_param.clear();
        }
    });
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

/// "closed", "open, closes at 10 ms", "COM to B, to A at 5 ms".
fn switch_note(model: &SimModel, sim: &ComponentSim) -> String {
    let names = switch_states(model);
    let state = model.control_value(SimControl::Switch, sim) as usize;
    let now = names[state].to_string();
    let now = if now.starts_with("COM") { now } else { now.to_lowercase() };
    match model.toggle_time(sim).filter(|_| model.can_toggle()) {
        None => now,
        Some(t) => {
            let at = si::format(t, "s");
            match names[1 - state] {
                "Open" => format!("{now}, opens at {at}"),
                "Closed" => format!("{now}, closes at {at}"),
                other => format!("{now}, {} at {at}", other.trim_start_matches("COM ")),
            }
        }
    }
}

/// What a component's simulation settings come to, for the header of their (usually
/// closed) section in Properties.
pub fn note(project: &Project, c: &Component) -> String {
    let model = project.library.parts.get(c.part).and_then(|p| p.sim.as_ref());
    match model {
        None => "no model".to_string(),
        Some(m) if m.device == SimDevice::Ignore => "not simulated".to_string(),
        _ if c.sim.exclude => "excluded".to_string(),
        Some(m) if m.control() == Some(SimControl::Switch) => switch_note(m, &c.sim),
        Some(m) => match (source_unit(m), c.sim.params.len()) {
            (Some(unit), _) => c.sim.source.clone().unwrap_or_default().describe(unit),
            (None, 0) => String::new(),
            (None, 1) => "1 override".to_string(),
            (None, n) => format!("{n} overrides"),
        },
    }
}

/// Hints about one component's simulation settings and a preview of its waveform.
pub fn details(ui: &mut egui::Ui, project: &Project, c: &Component) {
    let Some(model) = project.library.parts.get(c.part).and_then(|p| p.sim.as_ref()) else {
        hint(ui, "No model: edit the part to add one. Left out of simulations, with a warning.");
        return;
    };
    if model.device == SimDevice::Ignore {
        hint(ui, "Not simulated (the part's model says so).");
    } else if let Some(unit) = source_unit(model) {
        let source = c.sim.source.clone().unwrap_or_default();
        if let Waveform::Pwl { .. } = source.waveform {
            hint(ui, "Time and value pairs, separated by commas: 0 0, 1m 5, 2m 5.");
        }
        preview(ui, &source.waveform, unit);
    } else if model.control() == Some(SimControl::Switch) {
        if !model.can_toggle() {
            hint(ui, "This model can't toggle during a run (a built-in switch: update the part from its library).");
        } else if model.toggle_time(&c.sim).is_some() {
            let note = switch_note(model, &c.sim);
            hint(ui, &format!("In a transient: {note}. Other analyses use the initial state."));
        }
    }
}

/// A small plot of the waveform over its preview span.
fn preview(ui: &mut egui::Ui, w: &Waveform, unit: &str) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 64.0), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 4.0, theme::panel_dark());
    let span = w.preview_span();
    let n = 200;
    let ys: Vec<f64> = (0..=n).map(|i| w.at(span * i as f64 / n as f64)).collect();
    let (lo, hi) = ys.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), &y| (a.min(y), b.max(y)));
    let (lo, hi) = if hi - lo < 1e-12 { (lo - 1.0, hi + 1.0) } else { (lo, hi) };
    let inner = rect.shrink2(egui::vec2(6.0, 8.0));
    let pts: Vec<egui::Pos2> = ys
        .iter()
        .enumerate()
        .map(|(i, y)| {
            let x = inner.left() + inner.width() * i as f32 / n as f32;
            let y = inner.bottom() - inner.height() * ((y - lo) / (hi - lo)) as f32;
            egui::pos2(x, y)
        })
        .collect();
    painter.add(egui::Shape::line(pts, egui::Stroke::new(1.5, theme::color(theme::chrome_style().trace_color(0)))));
    let font = egui::FontId::proportional(10.0);
    let dim = theme::text_dim();
    painter.text(
        rect.left_top() + egui::vec2(4.0, 2.0),
        egui::Align2::LEFT_TOP,
        si::format(hi, unit),
        font.clone(),
        dim,
    );
    painter.text(
        rect.left_bottom() + egui::vec2(4.0, -2.0),
        egui::Align2::LEFT_BOTTOM,
        si::format(lo, unit),
        font.clone(),
        dim,
    );
    painter.text(
        rect.right_bottom() + egui::vec2(-4.0, -2.0),
        egui::Align2::RIGHT_BOTTOM,
        si::format(span, "s"),
        font,
        dim,
    );
}
