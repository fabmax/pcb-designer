//! The simulation settings of a component: exclude, a source's waveform, a switch's state,
//! overrides of its model's parameters.

use super::*;

/// A field of a waveform, if it's the kind that has it.
type WaveField = fn(&mut Waveform) -> Option<&mut f64>;

macro_rules! wave {
    ($kind:ident $field:ident) => {
        |w| if let Waveform::$kind { $field, .. } = w { Some($field) } else { None }
    };
}

/// The fields of a waveform: label, unit and where they are. `unit` is the source's.
fn wave_fields(w: &Waveform, unit: &'static str) -> Vec<(&'static str, &'static str, WaveField)> {
    match w {
        Waveform::Dc { .. } => vec![("Value", unit, wave!(Dc value))],
        Waveform::Sine { .. } => vec![
            ("Offset", unit, wave!(Sine offset)),
            ("Amplitude", unit, wave!(Sine amplitude)),
            ("Frequency", "Hz", wave!(Sine frequency)),
            ("Delay", "s", wave!(Sine delay)),
            ("Damping (1/s)", "", wave!(Sine damping)),
            ("Phase", "°", wave!(Sine phase)),
        ],
        Waveform::Pulse { .. } => vec![
            ("Low", unit, wave!(Pulse low)),
            ("High", unit, wave!(Pulse high)),
            ("Delay", "s", wave!(Pulse delay)),
            ("Rise time", "s", wave!(Pulse rise)),
            ("Fall time", "s", wave!(Pulse fall)),
            ("Width", "s", wave!(Pulse width)),
            ("Period", "s", wave!(Pulse period)),
        ],
        Waveform::Exp { .. } => vec![
            ("Initial", unit, wave!(Exp v1)),
            ("Pulsed", unit, wave!(Exp v2)),
            ("Rise delay", "s", wave!(Exp delay1)),
            ("Rise τ", "s", wave!(Exp tau1)),
            ("Fall delay", "s", wave!(Exp delay2)),
            ("Fall τ", "s", wave!(Exp tau2)),
        ],
        Waveform::Pwl { .. } => Vec::new(),
    }
}

/// The unit of a source's values (`None`: not a source).
pub fn source_unit(model: &SimModel) -> Option<&'static str> {
    match model.device {
        SimDevice::VoltageSource => Some("V"),
        SimDevice::CurrentSource => Some("A"),
        _ => None,
    }
}

/// A switch's two states by its `state`: on/off, or a changeover's throw (three ports).
pub fn switch_states(model: &SimModel) -> [&'static str; 2] {
    let ports = match &model.device {
        SimDevice::Subckt { text } => SubcktHeader::parse(text).map_or(0, |h| h.ports.len()),
        _ => 0,
    };
    if ports == 3 { ["COM to A", "COM to B"] } else { ["Open", "Closed"] }
}

/// PWL points as "t v, t v" with SI prefixes.
fn pwl_text(points: &[(f64, f64)]) -> String {
    // A number with an SI prefix and no unit or space ("1m", "2.5k", "0").
    let short = |v: f64| si::format(v, "").replace(' ', "");
    points.iter().map(|(t, v)| format!("{} {}", short(*t), short(*v))).collect::<Vec<_>>().join(", ")
}

/// "0 0, 1m 5, 2m 5" → points; `None` if a pair doesn't parse or times go back.
fn parse_pwl(text: &str) -> Option<Vec<(f64, f64)>> {
    let mut out = Vec::new();
    for pair in text.split([',', ';']).map(str::trim).filter(|p| !p.is_empty()) {
        let mut it = pair.split_whitespace();
        let (t, v) = (si::parse(it.next()?)?, si::parse(it.next()?)?);
        if it.next().is_some() || out.last().is_some_and(|&(last, _)| t <= last) {
            return None;
        }
        out.push((t, v));
    }
    (!out.is_empty()).then_some(out)
}

/// The parameters of `model` with rows of their own don't show among its overrides.
fn is_control(model: &SimModel, name: &str) -> bool {
    model.control() == Some(SimControl::Switch)
        && [SimControl::Switch.param(), TOGGLE].iter().any(|s| s.eq_ignore_ascii_case(name))
}

/// The parameters a component can override, with the part's values: the model's, a
/// primitive's card's, and those it overrides already.
fn parameters(model: &SimModel, sim: &ComponentSim) -> Vec<(String, String)> {
    let mut names: Vec<(String, String)> = Vec::new();
    let mut add = |k: &str, v: &str| {
        if !is_control(model, k) && !names.iter().any(|(n, _)| n.eq_ignore_ascii_case(k)) {
            names.push((k.to_string(), v.to_string()));
        }
    };
    for (k, v) in &model.params {
        add(k, v);
    }
    if let SimDevice::Primitive { model, .. } = &model.device
        && let Some(card) = ModelCard::parse(model)
    {
        for (k, v) in &card.params {
            if let Some(v) = v {
                add(k, v);
            }
        }
    }
    for k in sim.params.keys() {
        add(k, "");
    }
    names
}

impl Rows<'_> {
    /// The simulation settings of component `c` (none without a model, or with one that
    /// says the part isn't simulated).
    pub(super) fn simulation(&mut self, c: &Component, part: &Part) {
        let Some(model) = part.sim.as_ref().filter(|m| m.device != SimDevice::Ignore) else { return };
        let id = c.id;
        self.section = Section::Simulation;
        self.flag("Exclude", c.sim.exclude, on!(Component id, |o, v| o.sim.exclude = v))
            .tip("Left out of the netlist, as if it weren't there");
        if let Some(unit) = source_unit(model) {
            self.source(id, &c.sim.source.clone().unwrap_or_default(), unit);
        }
        if model.control() == Some(SimControl::Switch) {
            self.switch(id, model, &c.sim);
        }
        if matches!(model.device, SimDevice::Primitive { .. } | SimDevice::Subckt { .. } | SimDevice::Spice { .. }) {
            self.overrides(id, model, &c.sim);
        }
    }

    fn si(
        &mut self,
        label: &'static str,
        v: Option<f64>,
        unit: &'static str,
        empty: &'static str,
        set: impl Fn(&mut Edits, Option<f64>) + 'static,
    ) {
        let set: Set = Box::new(move |e, v| {
            if let Value::Si(v) = v {
                set(e, *v);
            }
        });
        self.push(label, Editor::Si { unit, empty }, Value::Si(v), Some(set));
    }

    fn source(&mut self, id: Id, s: &Source, unit: &'static str) {
        let kinds = named(Waveform::KINDS, |k| k);
        let set = on!(Component id, |o, k: &'static str| {
            let s = o.sim.source.get_or_insert_with(Source::default);
            s.waveform = s.waveform.with_kind(k);
        });
        self.choice("Waveform", s.waveform.label().into(), kinds, set);
        let mut waveform = s.waveform.clone();
        for (label, unit, field) in wave_fields(&s.waveform, unit) {
            let value = field(&mut waveform).copied();
            let set = on!(Component id, |o, v: Option<f64>| {
                let s = o.sim.source.get_or_insert_with(Source::default);
                if let (Some(f), Some(v)) = (field(&mut s.waveform), v) {
                    *f = v;
                }
            });
            self.si(label, value, unit, "", set);
        }
        if let Waveform::Pwl { points, repeat } = &s.waveform {
            let own = self.text("Points", &pwl_text(points), move |e, v| {
                let Some(new) = parse_pwl(&v) else {
                    e.error = Some("Not applied: pairs of time and value, times increasing".into());
                    return;
                };
                if let Some(Object::Component(o)) = e.get(ObjectId::Component(id))
                    && let Some(Source { waveform: Waveform::Pwl { points, .. }, .. }) = &mut o.sim.source
                {
                    *points = new;
                }
            });
            own.hint("0 0, 1m 5, 2m 5".into());
            let set = on!(Component id, |o, v| {
                if let Some(Source { waveform: Waveform::Pwl { repeat, .. }, .. }) = &mut o.sim.source {
                    *repeat = v;
                }
            });
            self.flag_text("", "Repeat", *repeat, set);
        }
        let set = on!(Component id, |o, v: Option<f64>| {
            o.sim.source.get_or_insert_with(Source::default).ac = v.unwrap_or(0.0);
        });
        self.si("AC magnitude", Some(s.ac), unit, "", set);
        if s.ac != 0.0 {
            let set = on!(Component id, |o, v: Option<f64>| {
                o.sim.source.get_or_insert_with(Source::default).ac_phase = v.unwrap_or(0.0);
            });
            self.si("AC phase", Some(s.ac_phase), "°", "", set);
        }
    }

    /// A switch's state and the time of a transient it toggles at (empty: never).
    fn switch(&mut self, id: Id, model: &SimModel, sim: &ComponentSim) {
        let key = SimControl::Switch.param();
        let names = switch_states(model);
        let state = model.control_value(SimControl::Switch, sim) as usize;
        let options = (0..2).map(|i| (names[i].to_string(), names[i].to_string(), i)).collect();
        // The part's default is no override.
        let default = model.params.get(key).map(|d| SimControl::Switch.format(si::parse(d).unwrap_or(0.0)));
        let set = on!(Component id, |o, state: usize| {
            let text = SimControl::Switch.format(state as f64);
            if default.as_ref() == Some(&text) {
                o.sim.params.remove(key);
            } else {
                o.sim.params.insert(key.into(), text);
            }
        });
        let label = if model.can_toggle() { "Initial state" } else { "State" };
        self.choice(label, names[state].into(), options, set);
        if model.can_toggle() {
            let set = on!(Component id, |o, t: Option<f64>| match t.filter(|t| *t > 0.0) {
                Some(t) => {
                    o.sim.params.insert(TOGGLE.into(), si::spice(t));
                }
                None => {
                    o.sim.params.remove(TOGGLE);
                }
            });
            self.si("Toggles at", model.toggle_time(sim), "s", "never", set);
        }
    }

    /// A row per parameter with the part's value as the hint (empty: no override), and
    /// one to override another.
    fn overrides(&mut self, id: Id, model: &SimModel, sim: &ComponentSim) {
        self.section = Section::SimParameters;
        let names = parameters(model, sim);
        for (name, part_value) in &names {
            let current = sim.params.get(name).map_or("", |v| v);
            let key = name.clone();
            let set: Set = Box::new(move |e, v| {
                let (Some(Object::Component(o)), Value::Text(v)) = (e.get(ObjectId::Component(id)), v) else { return };
                if v.trim().is_empty() {
                    o.sim.params.remove(&key);
                } else {
                    o.sim.params.insert(key.clone(), v.trim().to_string());
                }
            });
            let editor = Editor::Text { multiline: false, hint: part_value.clone() };
            self.push(name.clone(), editor, Value::Text(current.into()), Some(set));
        }
        let set: Set = Box::new(move |e, v| {
            if let (Some(Object::Component(o)), Value::Text(name)) = (e.get(ObjectId::Component(id)), v) {
                o.sim.params.entry(name.clone()).or_insert_with(|| "0".into());
            }
        });
        let taken = names.into_iter().map(|(n, _)| n).collect();
        self.push("Override another parameter", Editor::Add { taken }, Value::Text(String::new()), Some(set));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pwl_points_as_text() {
        let p = parse_pwl("0 0, 1m 5; 2.5m 5").unwrap();
        assert_eq!(p, vec![(0.0, 0.0), (1e-3, 5.0), (2.5e-3, 5.0)]);
        assert_eq!(parse_pwl(&pwl_text(&p)), Some(p));
        assert_eq!(parse_pwl("0 0, 0 1"), None, "times must increase");
        assert_eq!(parse_pwl("0"), None);
        assert_eq!(parse_pwl(""), None);
    }
}
