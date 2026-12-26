//! What was said and done in a session, as a list of entries to draw. Built from the
//! agent's `session/update` notifications.

use std::path::PathBuf;

use agent_client_protocol::v1::schema as acp;
use agent_client_protocol::{Responder, V1};

use crate::attachment::{Attachment, Message};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolStatus {
    Running,
    Done,
    Failed,
    /// The turn ended without it finishing.
    Stopped,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ToolOutput {
    Text(String),
    Diff { path: PathBuf, old: Option<String>, new: String },
}

/// A permission the agent asks for before a tool call goes on.
#[derive(Debug)]
pub struct Permission {
    pub options: Vec<PermissionOption>,
    responder: Responder<acp::RequestPermissionResponse, V1>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PermissionOption {
    pub id: String,
    pub name: String,
    pub allows: bool,
    /// Also for later calls.
    pub always: bool,
}

#[derive(Debug)]
pub struct Tool {
    pub id: String,
    pub title: String,
    pub kind: acp::ToolKind,
    pub status: ToolStatus,
    pub args: Option<serde_json::Value>,
    /// The arguments as text to show.
    pub input: Option<String>,
    pub output: Vec<ToolOutput>,
    /// Waiting for the user's answer.
    pub permission: Option<Permission>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepStatus {
    Pending,
    Running,
    Done,
}

#[derive(Debug)]
pub enum Item {
    User(Message),
    Agent(String),
    Thought(String),
    Tool(Box<Tool>),
    Plan(Vec<(StepStatus, String)>),
    /// Something about the session itself ("Stopped"), or an error.
    Note {
        text: String,
        error: bool,
    },
}

#[derive(Debug)]
pub struct Entry {
    /// Unique in the transcript.
    pub id: u64,
    /// Grows with every change of the item (for what is cached about it).
    pub revision: u64,
    pub item: Item,
}

#[derive(Debug, Default)]
pub struct Transcript {
    pub entries: Vec<Entry>,
    next_id: u64,
    /// The message the last chunk belonged to.
    message: Option<String>,
}

/// Tool results longer than this are cut (a big file read, an image's data).
const MAX_OUTPUT: usize = 20_000;

impl Transcript {
    pub(crate) fn push(&mut self, item: Item) -> &mut Entry {
        self.message = None;
        self.next_id += 1;
        self.entries.push(Entry { id: self.next_id, revision: 0, item });
        self.entries.last_mut().expect("just pushed")
    }

    pub(crate) fn note(&mut self, text: impl Into<String>, error: bool) {
        self.push(Item::Note { text: text.into(), error });
    }

    /// The user's first message: its text, else what is attached.
    pub fn first_message(&self) -> Option<&str> {
        self.entries.iter().find_map(|e| match &e.item {
            Item::User(m) if m.text.is_empty() => m.attachments.first().map(|a| a.name.as_str()),
            Item::User(m) => Some(m.text.as_str()),
            _ => None,
        })
    }

    /// Whether the agent waits for a permission.
    pub fn waiting(&self) -> bool {
        self.tools().any(|t| t.permission.is_some())
    }

    fn tools(&self) -> impl Iterator<Item = &Tool> {
        self.entries.iter().filter_map(|e| match &e.item {
            Item::Tool(t) => Some(&**t),
            _ => None,
        })
    }

    /// Applies an update. `live`: during a prompt, when the user's own message is already
    /// there (else history is being replayed).
    pub(crate) fn apply(&mut self, update: acp::SessionUpdate, live: bool) {
        use acp::SessionUpdate as U;
        match update {
            U::UserMessageChunk(c) if !live => self.user_chunk(c),
            U::AgentMessageChunk(c) => self.chunk(c, Item::Agent),
            U::AgentThoughtChunk(c) => self.chunk(c, Item::Thought),
            U::ToolCall(c) => {
                let fields = acp::ToolCallUpdateFields::new()
                    .title(c.title)
                    .kind(c.kind)
                    .status(c.status)
                    .content(c.content)
                    .raw_input(c.raw_input)
                    .raw_output(c.raw_output);
                self.tool(&c.tool_call_id.to_string(), fields);
            }
            U::ToolCallUpdate(u) => {
                self.tool(&u.tool_call_id.to_string(), u.fields);
            }
            U::Plan(p) => {
                let status = |s: &acp::PlanEntryStatus| match s {
                    acp::PlanEntryStatus::Completed => StepStatus::Done,
                    acp::PlanEntryStatus::InProgress => StepStatus::Running,
                    _ => StepStatus::Pending,
                };
                let steps = p.entries.into_iter().map(|e| (status(&e.status), e.content)).collect();
                // The turn's plan changes in place.
                let turn = self.entries.iter().rposition(|e| matches!(e.item, Item::User(_))).unwrap_or(0);
                match self.entries[turn..].iter_mut().find(|e| matches!(e.item, Item::Plan(_))) {
                    Some(e) => (e.item, e.revision) = (Item::Plan(steps), e.revision + 1),
                    None => _ = self.push(Item::Plan(steps)),
                }
            }
            _ => {}
        }
    }

    /// Whether a chunk of `message` goes on with the one before.
    fn goes_on(&self, message: Option<&String>) -> bool {
        message.is_none() || self.message.is_none() || message == self.message.as_ref()
    }

    fn user_chunk(&mut self, chunk: acp::ContentChunk) {
        let message = chunk.message_id.as_ref().map(|m| m.to_string());
        let attachment = Attachment::from_block(&chunk.content);
        let text = if attachment.is_some() { String::new() } else { content_text(chunk.content) };
        if attachment.is_none() && text.is_empty() {
            return;
        }
        let same = self.goes_on(message.as_ref());
        if !(same && matches!(self.entries.last(), Some(Entry { item: Item::User(_), .. }))) {
            self.push(Item::User(Message::default()));
        }
        self.message = message;
        let Some(Entry { item: Item::User(m), revision, .. }) = self.entries.last_mut() else { return };
        m.text.push_str(&text);
        m.attachments.extend(attachment);
        *revision += 1;
    }

    fn chunk(&mut self, chunk: acp::ContentChunk, new: fn(String) -> Item) {
        let text = content_text(chunk.content);
        let message = chunk.message_id.map(|m| m.to_string());
        if self.goes_on(message.as_ref())
            && let Some(last) = self.entries.last_mut()
            && std::mem::discriminant(&last.item) == std::mem::discriminant(&new(String::new()))
            && let Item::Agent(t) | Item::Thought(t) = &mut last.item
        {
            t.push_str(&text);
            last.revision += 1;
        } else if !text.trim().is_empty() {
            self.push(new(text));
        } else {
            return;
        }
        self.message = message;
    }

    /// Changes the tool call `id`, a new one if there is none yet.
    fn tool(&mut self, id: &str, f: acp::ToolCallUpdateFields) -> &mut Tool {
        let found = self.entries.iter().rposition(|e| matches!(&e.item, Item::Tool(t) if t.id == id));
        let i = found.unwrap_or_else(|| {
            self.push(Item::Tool(Box::new(Tool {
                id: id.to_string(),
                title: "Tool call".into(),
                kind: acp::ToolKind::Other,
                status: ToolStatus::Running,
                args: None,
                input: None,
                output: Vec::new(),
                permission: None,
            })));
            self.entries.len() - 1
        });
        let entry = &mut self.entries[i];
        entry.revision += 1;
        let Item::Tool(tool) = &mut entry.item else { unreachable!("found as a tool") };
        if let Some(t) = f.title.filter(|t| !t.is_empty()) {
            tool.title = t;
        }
        if let Some(k) = f.kind {
            tool.kind = k;
        }
        if let Some(s) = f.status {
            tool.status = match s {
                acp::ToolCallStatus::Completed => ToolStatus::Done,
                acp::ToolCallStatus::Failed => ToolStatus::Failed,
                _ => ToolStatus::Running,
            };
        }
        if let Some(v) = f.raw_input.filter(|v| !v.is_null() && v.as_object().is_none_or(|o| !o.is_empty())) {
            tool.input = Some(cut(json_text(&v)));
            tool.args = Some(v);
        }
        let content = f.content.unwrap_or_default();
        if !content.is_empty() {
            tool.output = content.into_iter().filter_map(output).collect();
        } else if let Some(v) = f.raw_output.filter(|v| !v.is_null() && tool.output.is_empty()) {
            tool.output = vec![ToolOutput::Text(cut(json_text(&v)))];
        }
        tool
    }

    pub(crate) fn ask(
        &mut self,
        request: acp::RequestPermissionRequest,
        responder: Responder<acp::RequestPermissionResponse, V1>,
    ) {
        use acp::PermissionOptionKind as K;
        let options = request.options.into_iter().map(|o| PermissionOption {
            id: o.option_id.to_string(),
            name: o.name,
            allows: matches!(o.kind, K::AllowOnce | K::AllowAlways),
            always: matches!(o.kind, K::AllowAlways | K::RejectAlways),
        });
        let permission = Permission { options: options.collect(), responder };
        let tool = self.tool(&request.tool_call.tool_call_id.to_string(), request.tool_call.fields);
        tool.permission = Some(permission);
    }

    /// Answers the permission tool call `id` waits for with the option `choice`.
    pub(crate) fn answer(&mut self, id: &str, choice: &str) {
        let selected = acp::SelectedPermissionOutcome::new(choice.to_string());
        self.respond(|t| t.id == id, &acp::RequestPermissionOutcome::Selected(selected));
    }

    fn respond(&mut self, which: impl Fn(&Tool) -> bool, outcome: &acp::RequestPermissionOutcome) {
        for e in &mut self.entries {
            if let Item::Tool(t) = &mut e.item
                && which(t)
                && let Some(p) = t.permission.take()
            {
                e.revision += 1;
                let _ = p.responder.respond(acp::RequestPermissionResponse::new(outcome.clone()));
            }
        }
    }

    /// Permissions asked for are off (the user stopped the agent).
    pub(crate) fn cancel_permissions(&mut self) {
        self.respond(|_| true, &acp::RequestPermissionOutcome::Cancelled);
    }

    /// The turn (or the replay) is over: nothing runs any more.
    pub(crate) fn finish(&mut self) {
        self.cancel_permissions();
        self.message = None;
        for e in &mut self.entries {
            if let Item::Tool(t) = &mut e.item
                && t.status == ToolStatus::Running
            {
                t.status = ToolStatus::Stopped;
                e.revision += 1;
            }
        }
    }
}

fn output(c: acp::ToolCallContent) -> Option<ToolOutput> {
    match c {
        acp::ToolCallContent::Content(c) => Some(ToolOutput::Text(cut(content_text(c.content)))),
        acp::ToolCallContent::Diff(d) => {
            Some(ToolOutput::Diff { path: d.path, old: d.old_text.map(cut), new: cut(d.new_text) })
        }
        _ => None,
    }
}

/// A content block as markdown.
fn content_text(c: acp::ContentBlock) -> String {
    match c {
        acp::ContentBlock::Text(t) => t.text,
        acp::ContentBlock::ResourceLink(l) => format!("[{}]({})", l.name, l.uri),
        acp::ContentBlock::Image(_) => "*(image)*".into(),
        acp::ContentBlock::Audio(_) => "*(audio)*".into(),
        acp::ContentBlock::Resource(_) => "*(attached file)*".into(),
        _ => String::new(),
    }
}

fn json_text(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::String(s) => s.clone(),
        v => serde_json::to_string_pretty(v).unwrap_or_default(),
    }
}

fn cut(mut text: String) -> String {
    if text.len() > MAX_OUTPUT {
        let mut end = MAX_OUTPUT;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
        text.push_str("\n…");
    }
    text
}
