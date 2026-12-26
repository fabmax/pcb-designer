//! What a session lets the user choose: model, effort, mode and whatever else the agent
//! offers ("config options"; older agents have only modes).

use agent_client_protocol::v1::schema as acp;

/// Which choice it is: these three have a place of their own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChoiceKind {
    Model,
    Effort,
    Mode,
    Other,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Pick {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    /// The heading it is listed under.
    pub group: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ChoiceValue {
    One { current: String, picks: Vec<Pick> },
    Switch(bool),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub kind: ChoiceKind,
    pub value: ChoiceValue,
    /// Set through `session/set_mode` (an agent without config options).
    pub(crate) legacy_mode: bool,
}

impl Choice {
    /// The current value's name.
    pub fn current_name(&self) -> &str {
        match &self.value {
            ChoiceValue::One { current, picks } => {
                picks.iter().find(|p| p.id == *current).map_or(current.as_str(), |p| &p.name)
            }
            ChoiceValue::Switch(on) => {
                if *on {
                    "On"
                } else {
                    "Off"
                }
            }
        }
    }

    /// The current value as text, as it is remembered.
    pub fn current_id(&self) -> String {
        match &self.value {
            ChoiceValue::One { current, .. } => current.clone(),
            ChoiceValue::Switch(on) => on.to_string(),
        }
    }

    /// Whether `value` can be chosen.
    pub fn offers(&self, value: &str) -> bool {
        match &self.value {
            ChoiceValue::One { picks, .. } => picks.iter().any(|p| p.id == value),
            ChoiceValue::Switch(_) => matches!(value, "true" | "false"),
        }
    }

    pub(crate) fn set(&mut self, value: &str) {
        match &mut self.value {
            ChoiceValue::One { current, .. } => *current = value.to_string(),
            ChoiceValue::Switch(on) => *on = value == "true",
        }
    }
}

/// The choices of a session, from its config options, else its modes.
pub(crate) fn choices(
    options: Option<Vec<acp::SessionConfigOption>>,
    modes: Option<acp::SessionModeState>,
) -> Vec<Choice> {
    match (options, modes) {
        (Some(options), _) if !options.is_empty() => from_options(options),
        (_, Some(modes)) => vec![Choice {
            id: "mode".into(),
            name: "Mode".into(),
            description: None,
            kind: ChoiceKind::Mode,
            value: ChoiceValue::One {
                current: modes.current_mode_id.to_string(),
                picks: modes
                    .available_modes
                    .into_iter()
                    .map(|m| Pick { id: m.id.to_string(), name: m.name, description: m.description, group: None })
                    .collect(),
            },
            legacy_mode: true,
        }],
        _ => Vec::new(),
    }
}

pub(crate) fn from_options(options: Vec<acp::SessionConfigOption>) -> Vec<Choice> {
    use acp::SessionConfigOptionCategory as Category;
    let mut choices: Vec<Choice> = options
        .into_iter()
        .filter_map(|o| {
            let kind = match &o.category {
                Some(Category::Model) => ChoiceKind::Model,
                Some(Category::ThoughtLevel) => ChoiceKind::Effort,
                Some(Category::Mode) => ChoiceKind::Mode,
                // Newer agents file the effort under the model's settings.
                Some(Category::ModelConfig) if effort_like(&o.id.to_string()) || effort_like(&o.name) => {
                    ChoiceKind::Effort
                }
                _ => ChoiceKind::Other,
            };
            let pick = |p: acp::SessionConfigSelectOption, group: Option<&String>| Pick {
                id: p.value.to_string(),
                name: p.name,
                description: p.description,
                group: group.cloned(),
            };
            let value = match o.kind {
                acp::SessionConfigKind::Boolean(b) => ChoiceValue::Switch(b.current_value),
                acp::SessionConfigKind::Select(s) => ChoiceValue::One {
                    current: s.current_value.to_string(),
                    picks: match s.options {
                        acp::SessionConfigSelectOptions::Ungrouped(l) => l.into_iter().map(|p| pick(p, None)).collect(),
                        acp::SessionConfigSelectOptions::Grouped(g) => g
                            .into_iter()
                            .flat_map(|g| g.options.into_iter().map(move |p| pick(p, Some(&g.name))))
                            .collect(),
                        _ => return None,
                    },
                },
                _ => return None,
            };
            Some(Choice {
                id: o.id.to_string(),
                name: o.name,
                description: o.description,
                kind,
                value,
                legacy_mode: false,
            })
        })
        .collect();
    // One of each: a second model, effort or mode is among the others.
    let mut seen = Vec::new();
    for c in &mut choices {
        if seen.contains(&c.kind) {
            c.kind = ChoiceKind::Other;
        }
        seen.push(c.kind);
    }
    choices
}

fn effort_like(text: &str) -> bool {
    let text = text.to_lowercase();
    ["effort", "reasoning", "thought", "thinking"].iter().any(|w| text.contains(w))
}
