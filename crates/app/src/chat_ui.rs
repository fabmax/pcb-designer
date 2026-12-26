//! The Chat panel: tabs of sessions with AI agents, a start screen (new session, earlier
//! sessions), the transcript and the message field. The agents run in the `chat` crate;
//! [`ProjectChats`] holds a project's (its windows share them), [`ChatView`] what one
//! window shows. What the app has to do is a [`ChatAct`] (`app/chat.rs`).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use chat::transcript::{Permission, StepStatus, Tool, ToolOutput, ToolStatus};
use chat::{AgentCommand, Chat, ChatState, Chats, Choice, ChoiceKind, ChoiceValue, Item, LinkState, McpEndpoint};
use egui::{Color32, Key, KeyboardShortcut, Modifiers, RichText, Sense, Ui, vec2};

use crate::chat_attachments::{self, Loading, Thumbs};
use crate::icons::{self, Icon};
use crate::markdown::{self, Block};
use crate::settings::{ChatAgent, ChatSettings};
use crate::theme;

/// The name the app's MCP server has for agents.
pub const MCP_NAME: &str = "pcb-designer";

/// What agents are told about where they are.
const INSTRUCTIONS: &str = "\
You are in the chat panel of PCB Designer, a schematic and PCB editor. The working \
directory is the folder of the project the user has open. Read and change the project only \
with the tools of the pcb-designer MCP server: the user sees each change at once and can \
undo it. The project's files (JSON, .pcbproj, .pcblib) are only what was last saved: don't \
edit them, and don't rely on them for the current state. The user decides when to save. \
The panel is narrow: keep answers short, and name parts by their reference (R1).";

/// A tab: a chat of one of the project's running agents.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TabId {
    link: u64,
    key: u64,
}

/// An agent's process, running for a folder.
struct Link {
    id: u64,
    /// The agent's name in the settings.
    agent: String,
    command: AgentCommand,
    chats: Chats,
}

/// A project's agents and chats.
#[derive(Default)]
pub struct ProjectChats {
    links: Vec<Link>,
    next_link: u64,
    /// The tabs in the order they were opened.
    order: Vec<TabId>,
    /// The window that polls the agents: woken when something came in.
    lead: Arc<Mutex<Option<egui::ViewportId>>>,
    /// Grows with every change (the project's other windows draw it too).
    pub revision: u64,
}

/// How the panel's bar button is marked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Attention {
    /// An agent waits for a permission.
    Question,
    /// An answer nobody looked at yet.
    Unread,
}

fn command_of(a: &ChatAgent) -> AgentCommand {
    AgentCommand { command: a.command.clone(), args: a.args.clone(), env: a.env.clone() }
}

impl ProjectChats {
    /// Ends all agents (another project takes this one's place, or the app quits).
    pub fn clear(&mut self) {
        self.links.clear();
        self.order.clear();
        self.revision += 1;
    }

    /// Takes in what the agents sent. Call every frame, in the window `lead`.
    pub fn poll(&mut self, lead: egui::ViewportId, mcp: Option<&McpEndpoint>) {
        *self.lead.lock().unwrap_or_else(PoisonError::into_inner) = Some(lead);
        for l in &mut self.links {
            if l.chats.poll() {
                self.revision += 1;
            }
            // The server's address changed (a new token, turned off and on): sessions get
            // the new one between two turns.
            let Some(mcp) = mcp else { continue };
            if l.chats.state != LinkState::Ready || !l.chats.can_open_past() || !l.chats.takes_mcp() {
                continue;
            }
            let outdated = |c: &&Chat| c.state == ChatState::Idle && c.session().is_some() && c.mcp() != Some(mcp);
            for key in l.chats.chats.iter().filter(outdated).map(|c| c.key).collect::<Vec<_>>() {
                l.chats.reconnect(key, Some(mcp.clone()));
                self.revision += 1;
            }
        }
        // The chats of deleted sessions are gone.
        let links = &self.links;
        self.order.retain(|t| links.iter().any(|l| l.id == t.link && l.chats.chat(t.key).is_some()));
    }

    /// Deletes the session `id` of the agent `link` for good, with its tab.
    pub fn delete_session(&mut self, link: u64, id: &str) {
        if let Some(l) = self.links.iter_mut().find(|l| l.id == link) {
            l.chats.delete_past(id);
            self.revision += 1;
        }
    }

    pub fn attention(&self) -> Option<Attention> {
        let chats = || self.links.iter().flat_map(|l| &l.chats.chats);
        if chats().any(Chat::waiting) {
            Some(Attention::Question)
        } else {
            chats().any(|c| c.unread).then_some(Attention::Unread)
        }
    }

    /// The running agent `agent` for `folder`, started if it isn't.
    fn link(&mut self, ctx: &egui::Context, agent: &ChatAgent, folder: &Path) -> &mut Link {
        let command = command_of(agent);
        let is = |l: &Link| l.agent == agent.name && l.command == command && l.chats.cwd() == folder;
        // Others nobody chats with any more end (another agent picked, other settings).
        self.links.retain(|l| is(l) || !l.chats.chats.is_empty());
        let i = self.links.iter().position(is).unwrap_or_else(|| {
            let (ctx, lead) = (ctx.clone(), self.lead.clone());
            let wake = Arc::new(move || {
                let lead = *lead.lock().unwrap_or_else(PoisonError::into_inner);
                ctx.request_repaint_of(lead.unwrap_or(egui::ViewportId::ROOT));
            });
            let mut chats = Chats::start(command.clone(), folder, wake);
            chats.instructions = INSTRUCTIONS.into();
            self.next_link += 1;
            self.links.push(Link { id: self.next_link, agent: agent.name.clone(), command, chats });
            self.links.len() - 1
        });
        &mut self.links[i]
    }

    fn by_tab(&mut self, tab: TabId) -> Option<&mut Link> {
        self.links.iter_mut().find(|l| l.id == tab.link && l.chats.chat(tab.key).is_some())
    }

    fn chat(&self, tab: TabId) -> Option<&Chat> {
        self.links.iter().find(|l| l.id == tab.link)?.chats.chat(tab.key)
    }

    fn opened(&mut self, tab: TabId) {
        if !self.order.contains(&tab) {
            self.order.push(tab);
        }
        self.revision += 1;
    }

    fn close(&mut self, tab: TabId) {
        if let Some(l) = self.by_tab(tab) {
            l.chats.close(tab.key);
        }
        self.order.retain(|t| *t != tab);
        self.revision += 1;
    }
}

/// What the panel needs to know.
pub struct Env<'a> {
    /// The project's folder, once it is saved.
    pub folder: Option<PathBuf>,
    /// The app's MCP server for this project, while it runs.
    pub mcp: Option<McpEndpoint>,
    pub settings: &'a ChatSettings,
}

/// What the panel asks the app to do.
#[derive(Clone, Debug, PartialEq)]
pub enum ChatAct {
    SaveProject,
    AddAgent(ChatAgent),
    /// New sessions are with this agent from now on.
    PickAgent(String),
    OpenSettings,
    /// Turn the MCP server on.
    TurnOnAccess,
    /// Ask for a file to attach ([`ChatView::attach`]).
    PickAttachment(TabId),
    /// Delete an earlier session, after asking ([`ProjectChats::delete_session`]).
    DeleteSession {
        link: u64,
        id: String,
        title: String,
        open: bool,
    },
    /// A choice to remember for the agent (`first`: others depend on it).
    Remember {
        agent: String,
        id: String,
        value: String,
        first: bool,
    },
}

/// An entry's place in the caches.
type EntryId = (TabId, u64);

/// What one window shows of the project's chats.
#[derive(Default)]
pub struct ChatView {
    /// The open tab; `None` (or one that closed): the start screen.
    tab: Option<TabId>,
    /// The message field takes the keyboard in the next frame.
    focus: bool,
    /// Entries opened or closed against their default.
    toggled: HashSet<EntryId>,
    /// Entries' markdown, by revision.
    parsed: HashMap<EntryId, (u64, Arc<Vec<Block>>)>,
    /// Entries' heights, by revision and width: those out of sight aren't laid out.
    heights: HashMap<EntryId, (u64, f32, f32)>,
    /// Attachments being read.
    loading: Loading<TabId>,
    thumbs: Thumbs,
    /// Why the last one couldn't be attached.
    attach_error: Option<(TabId, String)>,
}

/// Something done in the chat view, carried out after drawing it.
enum Op {
    Send,
    Stop,
    Answer { tool: String, option: String },
    Choose { id: String, value: String, kind: ChoiceKind },
    Retry,
    Restart,
    LogIn(String),
    LoggedIn,
    Act(ChatAct),
}

impl ChatView {
    /// The panel below its title.
    pub fn ui(&mut self, ui: &mut Ui, chats: &mut ProjectChats, env: &Env<'_>) -> Option<ChatAct> {
        if self.tab.is_some_and(|t| chats.chat(t).is_none()) {
            self.tab = None;
        }
        let known = |id: &EntryId| chats.order.contains(&id.0);
        self.toggled.retain(known);
        self.parsed.retain(|id, _| known(id));
        self.heights.retain(|id, _| known(id));
        self.take_attachments(chats);
        if !chats.order.is_empty() {
            self.tabs_ui(ui, chats);
            ui.add_space(4.0);
        }
        match self.tab {
            None => {
                let mut act = None;
                egui::ScrollArea::vertical().id_salt("chat_start").auto_shrink([false, false]).show(ui, |ui| {
                    act = self.start_ui(ui, chats, env);
                });
                act
            }
            Some(tab) => self.chat_ui(ui, chats, tab, env),
        }
    }

    /// Attaches the file at `path` to the message being written in `tab`.
    pub fn attach(&mut self, ctx: &egui::Context, tab: TabId, path: PathBuf) {
        self.attach_error = None;
        self.focus = true;
        self.loading.file(ctx, tab, path);
    }

    /// Hands the attachments read by now to their chats.
    fn take_attachments(&mut self, chats: &mut ProjectChats) {
        self.thumbs.tidy();
        for (tab, read) in self.loading.done() {
            let Some(chat) = chats.by_tab(tab).and_then(|l| l.chats.chat_mut(tab.key)) else { continue };
            match read {
                Ok(a) => chat.attachments.push(a),
                Err(e) => self.attach_error = Some((tab, e)),
            }
        }
    }

    /// Files dropped on the window and images pasted into the field `id`. The whole window
    /// takes files: macOS doesn't tell where over it they are.
    fn take_input(&mut self, ui: &Ui, tab: TabId, id: egui::Id) {
        let focused = ui.memory(|m| m.has_focus(id));
        let (files, images) = ui.input(|i| {
            let files: Vec<PathBuf> = i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect();
            let image = |e: &egui::Event| match e {
                egui::Event::PasteImage(image) if focused => Some(image.clone()),
                _ => None,
            };
            (files, i.events.iter().filter_map(image).collect::<Vec<_>>())
        });
        for f in files {
            self.attach(ui.ctx(), tab, f);
        }
        for image in images {
            self.attach_error = None;
            self.loading.image(ui.ctx(), tab, image);
        }
    }

    fn show(&mut self, tab: TabId) {
        self.tab = Some(tab);
        self.focus = true;
    }

    // ----- Tabs -----

    fn tabs_ui(&mut self, ui: &mut Ui, chats: &mut ProjectChats) {
        let mut close = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let plus = 26.0;
            let room = ui.available_width() - plus;
            // Narrower with more of them, then they scroll.
            let width = (room / chats.order.len() as f32 - 2.0).clamp(84.0, 170.0);
            egui::ScrollArea::horizontal()
                .id_salt("chat_tabs")
                .max_width(room)
                .auto_shrink([true, true])
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                .show(ui, |ui| {
                    for &id in &chats.order {
                        let Some(chat) = chats.chat(id) else { continue };
                        let (r, closed) = tab(ui, chat, width, self.tab == Some(id));
                        if closed || r.middle_clicked() {
                            close = Some(id);
                        } else if r.clicked() {
                            self.show(id);
                        }
                        if self.tab == Some(id) && self.focus {
                            r.scroll_to_me(None);
                        }
                    }
                });
            if icon_button(ui, Icon::Plus, self.tab.is_none()).on_hover_text("New session, earlier sessions").clicked()
            {
                self.tab = None;
            }
        });
        if let Some(id) = close {
            // Its neighbour comes to the front.
            let i = chats.order.iter().position(|t| *t == id).unwrap_or(0);
            chats.close(id);
            if self.tab == Some(id) {
                self.tab = chats.order.get(i).or(chats.order.last()).copied();
            }
        }
    }

    // ----- The start screen -----

    fn start_ui(&mut self, ui: &mut Ui, chats: &mut ProjectChats, env: &Env<'_>) -> Option<ChatAct> {
        let mut act = None;
        let Some(agent) = env.settings.current() else {
            note(ui, "Chat with an AI agent that sees this project and can work on it with you.");
            ui.add_space(6.0);
            for p in ChatSettings::PRESETS {
                if ui.button(format!("Add {}", p.0)).clicked() {
                    act = Some(ChatAct::AddAgent(ChatSettings::preset(p)));
                }
            }
            ui.add_space(6.0);
            note(
                ui,
                "They run through npx, which downloads them and needs Node.js. Other agents that speak the Agent Client Protocol can be added in the settings.",
            );
            if ui.link("Agent settings").clicked() {
                act = Some(ChatAct::OpenSettings);
            }
            return act;
        };
        ui.horizontal(|ui| {
            let w = ui.available_width() - 32.0;
            egui::ComboBox::from_id_salt("chat_agent").width(w).truncate().selected_text(&agent.name).show_ui(
                ui,
                |ui| {
                    for a in &env.settings.agents {
                        if ui.selectable_label(a.name == agent.name, &a.name).clicked() && a.name != agent.name {
                            act = Some(ChatAct::PickAgent(a.name.clone()));
                        }
                    }
                },
            );
            if icon_button(ui, Icon::Properties, false).on_hover_text("Agent settings").clicked() {
                act = Some(ChatAct::OpenSettings);
            }
        });
        let Some(folder) = &env.folder else {
            ui.add_space(6.0);
            note(ui, "Agents work in the project's folder, so the project has to be saved first.");
            ui.add_space(4.0);
            if theme::accent_button(ui, "Save project…").clicked() {
                act = Some(ChatAct::SaveProject);
            }
            return act;
        };
        let link = chats.link(ui.ctx(), agent, folder);
        let id = link.id;
        let c = &mut link.chats;
        let mut open = None;
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            if ui
                .add_enabled_ui(!matches!(c.state, LinkState::Failed(_)), |ui| theme::accent_button(ui, "New session"))
                .inner
                .clicked()
            {
                open = Some(c.new_chat(env.mcp.clone(), agent.choices.clone()));
            }
            if c.state == LinkState::Starting {
                ui.spinner();
                ui.label(RichText::new(format!("Starting {}…", agent.name)).color(theme::text_dim()));
            }
        });
        if env.mcp.is_none() && access_banner(ui) {
            act = Some(ChatAct::TurnOnAccess);
        }
        let mut ops = Vec::new();
        trouble_ui(ui, c, &mut ops);
        for op in ops {
            match op {
                Op::Restart => c.restart(),
                Op::LogIn(id) => c.log_in(&id),
                Op::LoggedIn => c.logged_in(),
                _ => {}
            }
        }
        if c.state == LinkState::Ready && c.can_list() && c.can_open_past() {
            ui.add_space(8.0);
            crate::fields::section(ui, "Earlier sessions", None);
            let now =
                web_time::SystemTime::now().duration_since(web_time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
            let mut picked = None;
            for p in &c.past.sessions {
                let when = p.updated.map(|t| chat::time::ago(t, now)).unwrap_or_default();
                let is_open = c.chats.iter().any(|c| c.session() == Some(&p.id));
                let title = p.title.as_deref().unwrap_or("Untitled session");
                let (row, delete) = past_row(ui, title, &when, is_open, c.can_delete());
                if delete {
                    let (session, title) = (p.id.clone(), title.to_string());
                    act = Some(ChatAct::DeleteSession { link: id, id: session, title, open: is_open });
                } else if row.clicked() {
                    picked = Some(p.clone());
                }
            }
            if let Some(p) = picked {
                open = Some(c.open_past(&p, env.mcp.clone()));
            }
            if let Some(e) = &c.past.error {
                ui.add(egui::Label::new(RichText::new(e).color(theme::error())).wrap());
            }
            if c.past.loading {
                ui.spinner();
            } else if c.past.has_more() {
                if ui.link("Show more").clicked() {
                    c.more_past();
                }
            } else if c.past.sessions.is_empty() && c.past.error.is_none() {
                note(ui, "None in this project's folder yet.");
            }
        }
        if let Some(key) = open {
            let tab = TabId { link: id, key };
            chats.opened(tab);
            self.show(tab);
        }
        act
    }

    // ----- A chat -----

    fn chat_ui(&mut self, ui: &mut Ui, all: &mut ProjectChats, tab: TabId, env: &Env<'_>) -> Option<ChatAct> {
        let link = all.by_tab(tab)?;
        let mut ops = Vec::new();
        // The field first, at the bottom: the transcript takes what is left.
        egui::Panel::bottom("chat_input")
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::NONE.inner_margin(egui::Margin { top: 6, ..Default::default() }))
            .show(ui, |ui| self.input_ui(ui, &mut link.chats, tab, &mut ops));
        egui::CentralPanel::default().frame(egui::Frame::NONE).show(ui, |ui| {
            if env.mcp.is_none() && access_banner(ui) {
                ops.push(Op::Act(ChatAct::TurnOnAccess));
            }
            self.transcript_ui(ui, &link.chats, tab, &mut ops);
        });
        let agent = link.agent.clone();
        let c = &mut link.chats;
        // Looked at.
        if ui.input(|i| i.focused)
            && let Some(chat) = c.chat_mut(tab.key).filter(|c| c.unread)
        {
            chat.unread = false;
            ui.ctx().request_repaint();
        }
        let mut act = None;
        let changed = !ops.is_empty();
        // Typing goes on in the field, not as shortcuts of the canvas.
        self.focus |= ops.iter().any(|op| matches!(op, Op::Send | Op::Stop | Op::Answer { .. }));
        for op in ops {
            match op {
                Op::Send => {
                    self.attach_error = None;
                    c.send(tab.key);
                }
                Op::Stop => c.stop(tab.key),
                Op::Answer { tool, option } => c.answer(tab.key, &tool, &option),
                Op::Choose { id, value, kind } => {
                    c.choose(tab.key, &id, &value);
                    let first = kind == ChoiceKind::Model;
                    act = Some(ChatAct::Remember { agent: agent.clone(), id, value, first });
                }
                Op::Retry => c.reconnect(tab.key, env.mcp.clone()),
                Op::Restart => c.restart(),
                Op::LogIn(id) => c.log_in(&id),
                Op::LoggedIn => c.logged_in(),
                Op::Act(a) => act = Some(a),
            }
        }
        if changed {
            all.revision += 1;
        }
        act
    }

    fn transcript_ui(&mut self, ui: &mut Ui, chats: &Chats, tab: TabId, ops: &mut Vec<Op>) {
        let Some(chat) = chats.chat(tab.key) else { return };
        egui::ScrollArea::vertical()
            .id_salt(("chat", tab.link, tab.key))
            .auto_shrink([false, false])
            .stick_to_bottom(true)
            .show_viewport(ui, |ui, viewport| {
                // Clear of the scroll bar.
                ui.set_max_width(ui.available_width() - 6.0);
                ui.spacing_mut().item_spacing.y = 8.0;
                let (top, width) = (ui.min_rect().top(), ui.available_width());
                for e in &chat.transcript.entries {
                    let id = (tab, e.id);
                    let y = ui.cursor().top() - top;
                    if let Some(&(revision, w, h)) = self.heights.get(&id)
                        && (revision, w) == (e.revision, width)
                        && (y + h < viewport.top() - 100.0 || y > viewport.bottom() + 100.0)
                    {
                        ui.allocate_space(vec2(width, h));
                        continue;
                    }
                    let r = ui.push_id(e.id, |ui| self.entry_ui(ui, id, e, ops)).response;
                    self.heights.insert(id, (e.revision, width, r.rect.height()));
                }
                if let Some(m) = chats.queued(tab.key) {
                    if !m.attachments.is_empty() {
                        chat_attachments::show(ui, &m.attachments, &mut self.thumbs, 84.0, false);
                    }
                    if !m.text.is_empty() {
                        bubble(ui, &markdown::parse(&m.text, true));
                    }
                }
                match &chat.state {
                    ChatState::Starting => working(ui, "Starting the session"),
                    ChatState::Running if !chat.waiting() => working(ui, "Working"),
                    ChatState::Failed(e) if chats.state == LinkState::Ready && chats.login.is_none() => {
                        ui.label(RichText::new(e).color(theme::error()));
                        if ui.button("Try again").clicked() {
                            ops.push(Op::Retry);
                        }
                    }
                    ChatState::Idle if chat.transcript.entries.is_empty() => {
                        note(
                            ui,
                            "Ask about the project, or say what to change. Edits show up at once and can be undone.",
                        );
                    }
                    _ => {}
                }
                trouble_ui(ui, chats, ops);
            });
    }

    fn markdown(&mut self, id: EntryId, revision: u64, text: &str, line_breaks: bool) -> Arc<Vec<Block>> {
        match self.parsed.get(&id) {
            Some((r, blocks)) if *r == revision => blocks.clone(),
            _ => {
                let blocks = Arc::new(markdown::parse(text, line_breaks));
                self.parsed.insert(id, (revision, blocks.clone()));
                blocks
            }
        }
    }

    fn entry_ui(&mut self, ui: &mut Ui, id: EntryId, e: &chat::Entry, ops: &mut Vec<Op>) {
        match &e.item {
            Item::User(m) => {
                if !m.attachments.is_empty() {
                    chat_attachments::show(ui, &m.attachments, &mut self.thumbs, 84.0, false);
                }
                if !m.text.is_empty() {
                    bubble(ui, &self.markdown(id, e.revision, &m.text, true));
                }
            }
            Item::Agent(t) => {
                let blocks = self.markdown(id, e.revision, t, false);
                ui.scope(|ui| markdown::show(ui, &blocks));
            }
            Item::Thought(t) => {
                let open = self.toggled.contains(&id);
                if foldable(ui, Icon::Think, theme::text_dim(), "Thoughts", None, open) {
                    self.toggle(id);
                }
                if open {
                    let blocks = self.markdown(id, e.revision, t, false);
                    ui.indent("thought", |ui| {
                        ui.visuals_mut().override_text_color = Some(theme::text_dim());
                        markdown::show(ui, &blocks);
                    });
                }
            }
            Item::Tool(t) => self.tool_ui(ui, id, t, ops),
            Item::Plan(steps) => {
                egui::Frame::NONE.stroke((1.0, theme::border())).corner_radius(8).inner_margin(8).show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    theme::bold_label(ui, "Plan", 13.0, ui.visuals().strong_text_color());
                    for (status, text) in steps {
                        ui.horizontal_top(|ui| {
                            let (icon, color) = match status {
                                StepStatus::Done => (Icon::StepDone, theme::success()),
                                StepStatus::Running => (Icon::Play, theme::accent()),
                                StepStatus::Pending => (Icon::StepOpen, theme::text_dim()),
                            };
                            let (rect, _) = ui.allocate_exact_size(vec2(16.0, 18.0), Sense::hover());
                            icons::paint(ui.painter(), rect.shrink(1.0), icon, color);
                            let done = *status == StepStatus::Done;
                            let color = if done { theme::text_dim() } else { ui.visuals().text_color() };
                            ui.add(egui::Label::new(RichText::new(text).color(color)).wrap());
                        });
                    }
                });
            }
            Item::Note { text, error } => {
                let color = if *error { theme::error() } else { theme::text_dim() };
                ui.add(egui::Label::new(RichText::new(text).color(color)).wrap());
            }
        }
    }

    fn toggle(&mut self, id: EntryId) {
        if !self.toggled.remove(&id) {
            self.toggled.insert(id);
        }
    }

    fn tool_ui(&mut self, ui: &mut Ui, id: EntryId, t: &Tool, ops: &mut Vec<Op>) {
        // Open while it asks: what it is about to do matters then.
        let open = self.toggled.contains(&id) != t.permission.is_some();
        let (color, word) = match t.status {
            ToolStatus::Running if t.permission.is_some() => (theme::warn(), Some("asks")),
            ToolStatus::Running => (theme::accent(), Some("…")),
            ToolStatus::Done => (theme::text_dim(), None),
            ToolStatus::Failed => (theme::error(), Some("failed")),
            ToolStatus::Stopped => (theme::text_dim(), Some("stopped")),
        };
        if foldable(ui, tool_icon(t), color, &tool_title(&t.title, t.args.as_ref()), word, open) {
            self.toggle(id);
        }
        if open {
            if let Some(input) = &t.input {
                clipped(ui, "input", |ui| markdown::code_box(ui, input, "input"));
            }
            for (i, o) in t.output.iter().enumerate() {
                match o {
                    ToolOutput::Text(text) => {
                        clipped(ui, ("output", i), |ui| markdown::code_box(ui, strip_fence(text), i))
                    }
                    ToolOutput::Diff { path, old, new } => clipped(ui, ("diff", i), |ui| {
                        ui.label(RichText::new(path.display().to_string()).color(theme::text_dim()).size(12.0));
                        diff_ui(ui, old.as_deref().unwrap_or_default(), new);
                    }),
                }
            }
        }
        if let Some(p) = &t.permission {
            permission_ui(ui, p, &t.id, ops);
        }
    }

    // ----- The message field -----

    fn input_ui(&mut self, ui: &mut Ui, chats: &mut Chats, tab: TabId, ops: &mut Vec<Op>) {
        let key = tab.key;
        let loading = self.loading.any(tab);
        // Not while an attachment is still being read: it would be left behind.
        let can_send = chats.can_send(key) && !loading;
        let ready = chats.state == LinkState::Ready;
        let Some(chat) = chats.chat_mut(key) else { return };
        let mut draft = std::mem::take(&mut chat.draft);
        let mut attachments = std::mem::take(&mut chat.attachments);
        let chat = &*chat;
        let dragging = ui.input(|i| !i.raw.hovered_files.is_empty());
        let running = chat.state == ChatState::Running;
        let frame = egui::Frame::NONE
            .fill(theme::panel_dark())
            .stroke(if dragging { (1.5, theme::accent()) } else { (1.0, theme::border()) })
            .corner_radius(10)
            .inner_margin(egui::Margin::symmetric(8, 6));
        frame.show(ui, |ui| {
            theme::on_inset(ui);
            let id = ui.make_persistent_id(("chat_draft", key));
            self.take_input(ui, tab, id);
            if !attachments.is_empty() {
                let removed = ui.scope(|ui| chat_attachments::show(ui, &attachments, &mut self.thumbs, 52.0, true));
                if let Some(i) = removed.inner {
                    attachments.remove(i);
                    self.focus = true;
                }
            }
            if loading {
                working(ui, "Attaching");
            }
            if let Some((_, e)) = self.attach_error.as_ref().filter(|(t, _)| *t == tab) {
                ui.add(egui::Label::new(RichText::new(e).color(theme::error())).wrap());
            }
            let r = egui::ScrollArea::vertical()
                .id_salt("draft")
                .max_height(160.0)
                .show(ui, |ui| {
                    ui.add(
                        egui::TextEdit::multiline(&mut draft)
                            .id(id)
                            .frame(egui::Frame::NONE)
                            .desired_rows(2)
                            .desired_width(f32::INFINITY)
                            .hint_text(if dragging { "Drop to attach" } else { "Message (Shift+Enter: new line)" })
                            .return_key(KeyboardShortcut::new(Modifiers::SHIFT, Key::Enter)),
                    )
                })
                .inner;
            if std::mem::take(&mut self.focus) {
                r.request_focus();
            }
            // The field's focus, not the window's as well: scripts type into windows behind.
            let enter = ui.memory(|m| m.has_focus(id)) && ui.input(|i| i.key_pressed(Key::Enter) && !i.modifiers.any());
            let filled = !draft.trim().is_empty() || !attachments.is_empty();
            ui.add_space(2.0);
            let usage = chat.usage.filter(|(u, s)| *u > 0 && *s > 0);
            let row = ui.horizontal(|ui| {
                ui.set_min_height(26.0);
                ui.spacing_mut().item_spacing.x = 2.0;
                let tip = "Attach an image or a file (or drop it here, or paste a screenshot)";
                if icon_button(ui, Icon::Attach, false).on_hover_text(tip).clicked() {
                    ops.push(Op::Act(ChatAct::PickAttachment(tab)));
                }
                ui.add_enabled_ui(ready && !matches!(chat.state, ChatState::Failed(_)), |ui| {
                    choices_menu(ui, &chat.choices, ops);
                });
            });
            let corner = egui::pos2(ui.max_rect().right(), row.response.rect.bottom().max(ui.min_rect().bottom()));
            let button = egui::Rect::from_min_max(corner - vec2(26.0, 26.0), corner);
            if let Some((used, size)) = usage {
                let ring = egui::Rect::from_center_size(button.left_center() - vec2(17.0, 0.0), vec2(22.0, 22.0));
                let percent = (used * 100).div_ceil(size);
                usage_ring(ui, ring.center(), used as f32 / size as f32);
                ui.interact(ring, id.with("usage"), Sense::hover()).on_hover_text(format!(
                    "The conversation fills {percent} % of what the model can take in ({used} of {size} tokens)"
                ));
            }
            let on = running || (can_send && filled);
            let r = ui.interact(button, id.with("send"), if on { Sense::click() } else { Sense::hover() });
            let fill = match (on, r.hovered()) {
                (true, true) => theme::accent().lerp_to_gamma(Color32::WHITE, 0.15),
                (true, false) => theme::accent(),
                _ => ui.visuals().widgets.inactive.weak_bg_fill,
            };
            ui.painter().circle_filled(button.center(), 13.0, fill);
            let icon = if running { Icon::Stop } else { Icon::Send };
            icons::paint(ui.painter(), button.shrink(5.0), icon, if on { Color32::WHITE } else { theme::text_dim() });
            if r.on_hover_text(if running { "Stop the agent" } else { "Send (Enter)" }).clicked() {
                ops.push(if running { Op::Stop } else { Op::Send });
            } else if enter && can_send && filled {
                ops.push(Op::Send);
            }
        });
        if let Some(chat) = chats.chat_mut(key) {
            chat.draft = draft;
            chat.attachments = attachments;
        }
    }
}

// ----- Pieces -----

/// A tab header: its state's dot, the title cut to `width`, a close button. Returns the
/// response and whether the close button was clicked.
fn tab(ui: &mut Ui, chat: &Chat, width: f32, active: bool) -> (egui::Response, bool) {
    let (rect, r) = ui.allocate_exact_size(vec2(width, 24.0), Sense::click());
    let close = egui::Rect::from_center_size(egui::pos2(rect.right() - 12.0, rect.center().y), vec2(16.0, 16.0));
    let c = ui.interact(close, r.id.with("close"), Sense::click());
    if ui.is_rect_visible(rect) {
        let v = ui.visuals();
        let fill = match (active, r.hovered()) {
            (true, _) => v.widgets.inactive.weak_bg_fill,
            (_, true) => v.widgets.inactive.weak_bg_fill.gamma_multiply(0.5),
            _ => Color32::TRANSPARENT,
        };
        ui.painter().rect_filled(rect, 6, fill);
        let dot = match &chat.state {
            _ if chat.waiting() => Some(theme::warn()),
            ChatState::Failed(_) => Some(theme::error()),
            ChatState::Running | ChatState::Starting => Some(theme::accent().gamma_multiply(pulse(ui))),
            ChatState::Idle => (chat.unread && !active).then(theme::success),
        };
        let mut left = rect.left() + 8.0;
        if let Some(color) = dot {
            ui.painter().circle_filled(egui::pos2(left + 3.0, rect.center().y), 3.5, color);
            left += 12.0;
        }
        let color = if active { v.strong_text_color() } else { theme::text_dim() };
        let font = egui::TextStyle::Button.resolve(ui.style());
        let galley = one_line(ui, chat.title(), font, color, close.left() - 4.0 - left);
        ui.painter().galley(egui::pos2(left, rect.center().y - galley.size().y / 2.0), galley, color);
        if c.hovered() {
            ui.painter().rect_filled(close, 4, v.widgets.hovered.weak_bg_fill);
        }
        let x = close.shrink(4.5);
        let stroke = egui::Stroke::new(1.2, if c.hovered() { v.strong_text_color() } else { theme::text_dim() });
        ui.painter().line_segment([x.left_top(), x.right_bottom()], stroke);
        ui.painter().line_segment([x.right_top(), x.left_bottom()], stroke);
    }
    let closed = c.on_hover_text("Close (the session stays in the list)").clicked();
    (r.on_hover_text(chat.title()), closed)
}

/// `text`'s first line cut to `width` with an ellipsis.
pub fn one_line(ui: &Ui, text: &str, font: egui::FontId, color: Color32, width: f32) -> Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(text.lines().next().unwrap_or_default().into(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(0.0));
    ui.fonts_mut(|f| f.layout_job(job))
}

/// Swells and fades, for what is going on (redrawn a few times a second only).
fn pulse(ui: &Ui) -> f32 {
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(80));
    let t = ui.input(|i| i.time);
    0.75 + 0.25 * (t * 4.0).sin() as f32
}

fn working(ui: &mut Ui, what: &str) {
    let color = theme::text_dim().gamma_multiply(pulse(ui));
    ui.label(RichText::new(format!("{what}…")).color(color));
}

fn note(ui: &mut Ui, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).color(theme::text_dim())).wrap());
}

fn icon_button(ui: &mut Ui, icon: Icon, active: bool) -> egui::Response {
    let (rect, r) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::click());
    if active || r.hovered() {
        ui.painter().rect_filled(rect, 6.0, ui.visuals().widgets.hovered.weak_bg_fill);
    }
    icons::paint(ui.painter(), rect.shrink(4.0), icon, theme::text_dim());
    r
}

/// What the user said: a tinted bubble at the right.
fn bubble(ui: &mut Ui, blocks: &[Block]) {
    let width = ui.available_width();
    ui.with_layout(egui::Layout::top_down(egui::Align::Max), |ui| {
        egui::Frame::NONE
            .fill(theme::badge_fill(theme::accent(), theme::panel()))
            .corner_radius(10)
            .inner_margin(egui::Margin::symmetric(10, 7))
            .show(ui, |ui| {
                ui.set_max_width(markdown::width(ui, blocks, width * 0.88 - 20.0));
                ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| markdown::show(ui, blocks));
            });
    });
}

/// A session of the past: its title and when it was.
/// With `can_delete` a trash bin at its end: true when that was clicked.
fn past_row(ui: &mut Ui, title: &str, when: &str, open: bool, can_delete: bool) -> (egui::Response, bool) {
    let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::click());
    let bin = egui::Rect::from_center_size(egui::pos2(rect.right() - 13.0, rect.center().y), vec2(22.0, 22.0));
    // After the row, so on top of it.
    let bin = can_delete.then(|| (bin, ui.interact(bin, r.id.with("delete"), Sense::click())));
    if r.hovered() || bin.as_ref().is_some_and(|(_, b)| b.hovered()) {
        ui.painter().rect_filled(rect, 6.0, ui.visuals().widgets.inactive.weak_bg_fill);
    }
    let dim = theme::text_dim();
    let when = if open { "open" } else { when };
    let g = ui.painter().layout_no_wrap(when.to_string(), egui::FontId::proportional(12.0), dim);
    let right = bin.as_ref().map_or(rect.right() - 6.0, |(b, _)| b.left() - 4.0) - g.size().x;
    ui.painter().galley(egui::pos2(right, rect.center().y - g.size().y / 2.0), g, dim);
    let deleted = bin.is_some_and(|(at, b)| {
        if b.hovered() {
            ui.painter().rect_filled(at, 6.0, ui.visuals().widgets.hovered.weak_bg_fill);
        }
        let color = if b.hovered() { theme::error() } else { dim };
        icons::paint(ui.painter(), at.shrink(3.5), Icon::Trash, color);
        b.on_hover_text("Delete this session").clicked()
    });
    let color = ui.visuals().text_color();
    let font = egui::TextStyle::Body.resolve(ui.style());
    let g = one_line(ui, title, font, color, right - 10.0 - rect.left() - 6.0);
    ui.painter().galley(egui::pos2(rect.left() + 6.0, rect.center().y - g.size().y / 2.0), g, color);
    (r.on_hover_text(title), deleted)
}

/// The MCP server is off: says what that means. True when "Turn on" was clicked.
fn access_banner(ui: &mut Ui) -> bool {
    let mut on = false;
    ui.add_space(4.0);
    let fill = theme::badge_fill(theme::warn(), theme::panel());
    egui::Frame::NONE.fill(fill).corner_radius(8).inner_margin(8).show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        let text = RichText::new("Agent access is off: agents can't see or edit the open project.");
        ui.add(egui::Label::new(text.color(ui.visuals().widgets.inactive.text_color())).wrap());
        on = ui.button("Turn on").clicked();
    });
    ui.add_space(4.0);
    on
}

/// The agent doesn't run, or wants a login.
fn trouble_ui(ui: &mut Ui, chats: &Chats, ops: &mut Vec<Op>) {
    if let LinkState::Failed(e) = &chats.state {
        ui.add_space(4.0);
        ui.add(egui::Label::new(RichText::new(e).color(theme::error())).wrap());
        if ui.button("Start again").clicked() {
            ops.push(Op::Restart);
        }
    }
    let Some(message) = &chats.login else { return };
    ui.add_space(4.0);
    ui.add(egui::Label::new(RichText::new(message).color(theme::warn())).wrap());
    for l in &chats.logins {
        ui.horizontal(|ui| match &l.terminal {
            None => {
                if ui.button(&l.name).on_hover_text(l.description.as_deref().unwrap_or_default()).clicked() {
                    ops.push(Op::LogIn(l.id.clone()));
                }
            }
            Some(command) => {
                if ui.button("Copy command").on_hover_text(command).clicked() {
                    ui.ctx().copy_text(command.clone());
                }
                ui.label(&l.name).on_hover_text(l.description.as_deref().unwrap_or_default());
            }
        });
    }
    if chats.logins.iter().any(|l| l.terminal.is_some()) {
        note(ui, "Run the command in a terminal to log in, then:");
    } else if chats.logins.is_empty() {
        note(ui, "Log in with the agent's own program in a terminal, then:");
    }
    if ui.button("Try again").clicked() {
        ops.push(Op::LoggedIn);
    }
}

/// A row that opens and closes what is below it: an icon, the title and a word at the
/// end. Returns whether it was clicked.
fn foldable(ui: &mut Ui, icon: Icon, color: Color32, title: &str, word: Option<&str>, open: bool) -> bool {
    let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::click());
    let text = if r.hovered() || open { ui.visuals().text_color() } else { theme::text_dim() };
    let at = egui::Rect::from_center_size(egui::pos2(rect.left() + 8.0, rect.center().y), vec2(16.0, 16.0));
    icons::paint(ui.painter(), at, icon, color);
    let mut right = rect.right();
    if let Some(word) = word {
        let g = ui.painter().layout_no_wrap(word.to_string(), egui::FontId::proportional(12.0), color);
        right -= g.size().x + 4.0;
        ui.painter().galley(egui::pos2(right, rect.center().y - g.size().y / 2.0), g, color);
    }
    let font = egui::FontId::proportional(13.0);
    let g = one_line(ui, title, font, text, right - 6.0 - at.right() - 6.0);
    ui.painter().galley(egui::pos2(at.right() + 6.0, rect.center().y - g.size().y / 2.0), g, text);
    r.on_hover_text(title).clicked()
}

/// Long contents scroll in a box of their own.
fn clipped(ui: &mut Ui, salt: impl std::hash::Hash + std::fmt::Debug, add: impl FnOnce(&mut Ui)) {
    egui::ScrollArea::vertical().id_salt(salt).max_height(220.0).auto_shrink([false, true]).show(ui, add);
}

fn tool_icon(t: &Tool) -> Icon {
    // By the protocol's names (`edit`): the type is the SDK's.
    match format!("{:?}", t.kind).as_str() {
        _ if own_tool(&t.title).is_some() => Icon::Board,
        "Read" => Icon::Eye,
        "Edit" => Icon::Edit,
        "Delete" => Icon::Trash,
        "Search" => Icon::Search,
        "Execute" => Icon::Terminal,
        "Fetch" => Icon::Web,
        "Think" => Icon::Think,
        _ => Icon::Wrench,
    }
}

/// The name of the app's own tool a call's title stands for. Agents write it differently:
/// "pcb-designer: undo", "mcp__pcb-designer__undo", "mcp.pcb-designer.undo",
/// "Tool: pcb-designer/undo".
fn own_tool(title: &str) -> Option<&str> {
    let title = title.trim().trim_matches('`');
    let title = ["mcp__", "mcp.", "Tool: "].iter().find_map(|p| title.strip_prefix(p)).unwrap_or(title);
    let rest = title.strip_prefix(MCP_NAME)?;
    let tool = ["__", ": ", ".", "/"].iter().find_map(|s| rest.strip_prefix(s))?.trim();
    let is_name = !tool.is_empty() && tool.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    is_name.then_some(tool)
}

/// The title of a tool call. The app's own tools (their icon tells) go by their name and
/// what the call is about.
fn tool_title(title: &str, args: Option<&serde_json::Value>) -> String {
    let Some(tool) = own_tool(title) else { return title.trim_matches('`').to_string() };
    let name = tool.replace('_', " ");
    // Some agents wrap them: {"server": …, "tool": …, "arguments": {…}}.
    let args = args.map(|a| a.get("arguments").unwrap_or(a));
    match args.and_then(|a| mcp::summary::summary(tool, a)) {
        Some(about) => format!("{name}: {about}"),
        None => name,
    }
}

/// A text wholly in a code fence without the fence (it is shown as code anyway).
fn strip_fence(text: &str) -> &str {
    let t = text.trim();
    let inner = t.strip_prefix("```").and_then(|t| t.strip_suffix("```")).and_then(|t| t.split_once('\n'));
    inner.map_or(t, |(_, body)| body.trim_end())
}

fn permission_ui(ui: &mut Ui, p: &Permission, tool: &str, ops: &mut Vec<Op>) {
    ui.horizontal_wrapped(|ui| {
        for o in &p.options {
            // The plain "allow" stands out, not the lasting one.
            let clicked = if o.allows && !o.always { theme::accent_button(ui, &o.name) } else { ui.button(&o.name) };
            if clicked.clicked() {
                ops.push(Op::Answer { tool: tool.to_string(), option: o.id.clone() });
            }
        }
    });
}

/// The lines that differ, with a few around them.
fn diff_ui(ui: &mut Ui, old: &str, new: &str) {
    egui::Frame::NONE.fill(theme::panel_dark()).corner_radius(6).inner_margin(8).show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 0.0;
        for (sign, line) in diff_lines(old, new) {
            let color = match sign {
                '+' => theme::success(),
                '-' => theme::error(),
                _ => theme::text_dim(),
            };
            ui.add(
                egui::Label::new(RichText::new(format!("{sign} {line}")).monospace().size(12.0).color(color)).wrap(),
            );
        }
    });
}

/// The changed middle of a text: what is the same at both ends is left out but for two
/// lines.
fn diff_lines<'a>(old: &'a str, new: &'a str) -> Vec<(char, &'a str)> {
    let (a, b): (Vec<&str>, Vec<&str>) = (old.lines().collect(), new.lines().collect());
    let start = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let room = a.len().min(b.len()) - start;
    let end = a.iter().rev().zip(b.iter().rev()).take(room).take_while(|(x, y)| x == y).count();
    let same = |lines: &[&'a str]| lines.iter().map(|l| (' ', *l)).collect::<Vec<_>>();
    let mut out = same(&a[start.saturating_sub(2)..start]);
    out.extend(a[start..a.len() - end].iter().map(|l| ('-', *l)));
    out.extend(b[start..b.len() - end].iter().map(|l| ('+', *l)));
    out.extend(same(&a[a.len() - end..(a.len() - end + 2).min(a.len())]));
    out
}

/// How full the model's context is: a ring that fills clockwise from the top.
fn usage_ring(ui: &Ui, center: egui::Pos2, part: f32) {
    let (radius, width) = (7.0, 3.5);
    let part = part.clamp(0.02, 1.0);
    let color = match part {
        p if p >= 0.9 => theme::error(),
        p if p >= 0.75 => theme::warn(),
        _ => theme::success(),
    };
    let track = theme::text_dim().gamma_multiply(0.25);
    ui.painter().circle_stroke(center, radius, egui::Stroke::new(width, track));
    let steps = (part * 48.0).ceil().max(2.0) as usize;
    let at = |i: usize| {
        let angle = std::f32::consts::TAU * part * i as f32 / steps as f32;
        center + radius * vec2(angle.sin(), -angle.cos())
    };
    ui.painter().line((0..=steps).map(at).collect(), egui::Stroke::new(width, color));
}

/// The "Agent settings" button: its menu has a line for each choice (model, effort, mode,
/// then the agent's others). It stays open, to change several.
fn choices_menu(ui: &mut Ui, choices: &[Choice], ops: &mut Vec<Op>) {
    if choices.is_empty() {
        return;
    }
    let font = egui::TextStyle::Button.resolve(ui.style());
    let g = ui.painter().layout_no_wrap("Agent settings".into(), font, Color32::PLACEHOLDER);
    let (rect, r) = ui.allocate_exact_size(vec2(g.size().x + 32.0, 26.0), Sense::click());
    let open = egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&r));
    let color = if r.hovered() || open { ui.visuals().widgets.inactive.text_color() } else { theme::text_dim() };
    if r.hovered() || open {
        ui.painter().rect_filled(rect, 6.0, ui.visuals().widgets.inactive.weak_bg_fill);
    }
    let icon = egui::Rect::from_center_size(rect.left_center() + vec2(13.0, 0.0), vec2(16.0, 16.0));
    icons::paint(ui.painter(), icon, Icon::Properties, color);
    ui.painter().galley(egui::pos2(rect.left() + 25.0, rect.center().y - g.size().y / 2.0), g, color);
    egui::Popup::menu(&r).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
        ui.set_width(250.0);
        let kinds = [ChoiceKind::Model, ChoiceKind::Effort, ChoiceKind::Mode, ChoiceKind::Other];
        for c in kinds.iter().flat_map(|k| choices.iter().filter(move |c| c.kind == *k)) {
            choice_row(ui, c, ops);
        }
    });
    // What is set, without opening it.
    let set = |c: &Choice| format!("{}: {}", choice_label(c), c.current_name());
    r.on_hover_text(choices.iter().map(set).collect::<Vec<_>>().join("\n"));
}

/// The same words for every agent, else the agent's own.
fn choice_label(c: &Choice) -> &str {
    match c.kind {
        ChoiceKind::Model => "Model",
        ChoiceKind::Effort => "Effort",
        ChoiceKind::Mode => "Mode",
        ChoiceKind::Other => &c.name,
    }
}

/// A line of the menu: icon, label and the current value; its options are a submenu, a
/// switch changes with a click.
fn choice_row(ui: &mut Ui, c: &Choice, ops: &mut Vec<Op>) {
    use egui::containers::menu::{MenuState, SubMenu, SubMenuButton};
    let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::click());
    let open = MenuState::from_ui(ui, |s, _| s.open_item == Some(SubMenu::id_from_widget_id(r.id)));
    if r.hovered() || open {
        ui.painter().rect_filled(rect, 4.0, ui.visuals().widgets.hovered.weak_bg_fill);
    }
    let icon = match c.kind {
        ChoiceKind::Model => Some(Icon::Model),
        ChoiceKind::Effort => Some(Icon::Think),
        ChoiceKind::Mode => Some(Icon::Mode),
        ChoiceKind::Other => None,
    };
    let (y, dim) = (rect.center().y, theme::text_dim());
    if let Some(icon) = icon {
        let at = egui::Rect::from_center_size(egui::pos2(rect.left() + 14.0, y), vec2(16.0, 16.0));
        icons::paint(ui.painter(), at, icon, dim);
    }
    let font = egui::TextStyle::Button.resolve(ui.style());
    let color = ui.visuals().widgets.inactive.text_color();
    let label = one_line(ui, choice_label(c), font.clone(), color, 110.0);
    let left = rect.left() + 28.0;
    let room = rect.right() - 22.0 - (left + label.size().x + 10.0);
    ui.painter().galley(egui::pos2(left, y - label.size().y / 2.0), label, color);
    let end = egui::Rect::from_center_size(egui::pos2(rect.right() - 11.0, y), vec2(16.0, 16.0));
    match &c.value {
        ChoiceValue::One { .. } => {
            let value = one_line(ui, c.current_name(), font, dim, room);
            let at = egui::pos2(rect.right() - 22.0 - value.size().x, y - value.size().y / 2.0);
            ui.painter().galley(at, value, dim);
            ui.painter().add(SubMenuButton::arrow_shape(end, dim));
            SubMenu::new().show(ui, &r, |ui| {
                ui.set_max_width(280.0);
                egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| picks(ui, c, ops));
            });
        }
        ChoiceValue::Switch(on) => {
            let mark = egui::Rect::from_center_size(end.center(), vec2(14.0, 14.0));
            ui.painter().rect_stroke(mark, 3.0, egui::Stroke::new(1.0, dim), egui::StrokeKind::Inside);
            if *on {
                ui.painter().rect_filled(mark, 3.0, theme::accent());
                icons::paint(ui.painter(), mark.shrink(1.0), Icon::Check, Color32::WHITE);
            }
            if r.clicked() {
                ops.push(Op::Choose { id: c.id.clone(), value: (!on).to_string(), kind: c.kind });
            }
        }
    }
    if let Some(d) = c.description.as_deref().filter(|d| !open && !d.is_empty()) {
        r.on_hover_text(d);
    }
}

fn picks(ui: &mut Ui, c: &Choice, ops: &mut Vec<Op>) {
    let ChoiceValue::One { current, picks } = &c.value else { return };
    let mut group = None;
    for p in picks {
        if p.group.is_some() && p.group != group {
            group = p.group.clone();
            ui.label(RichText::new(group.as_deref().unwrap_or_default()).color(theme::text_dim()).size(12.0));
        }
        let r = ui.selectable_label(p.id == *current, &p.name);
        let r = match &p.description {
            Some(d) => r.on_hover_text(d),
            None => r,
        };
        if r.clicked() && p.id != *current {
            ops.push(Op::Choose { id: c.id.clone(), value: p.id.clone(), kind: c.kind });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A dropped file and a pasted image become attachments; a paste elsewhere doesn't.
    #[test]
    fn drops_and_pastes_attach() {
        #[derive(Debug)]
        struct Dropped(PathBuf);
        impl egui::DroppedFile for Dropped {
            fn path(&self) -> &Path {
                &self.0
            }
            fn bytes(&self) -> Result<Vec<u8>, String> {
                Err("not needed".into())
            }
        }
        let file = tempfile::NamedTempFile::new().unwrap();
        let ctx = egui::Context::default();
        let field = egui::Id::unique("field");
        for (focused, expected) in [(true, 2), (false, 1)] {
            ctx.memory_mut(|m| if focused { m.request_focus(field) } else { m.surrender_focus(field) });
            let image = egui::ColorImage::filled([4, 3], Color32::RED);
            let raw = egui::RawInput {
                dropped_files: vec![Arc::new(Dropped(file.path().to_path_buf()))],
                events: vec![egui::Event::PasteImage(Arc::new(image))],
                ..Default::default()
            };
            let mut view = ChatView::default();
            let tab = TabId { link: 1, key: 1 };
            let mut out = ctx.run_ui(raw, |ui| {
                // (Something has to use the id, or the focus goes.)
                ui.interact(egui::Rect::EVERYTHING, field, Sense::click());
                if !view.loading.any(tab) {
                    view.take_input(ui, tab, field);
                }
            });
            out.textures_delta.clear();
            let start = web_time::Instant::now();
            let mut got = Vec::new();
            while view.loading.any(tab) && start.elapsed().as_secs() < 20 {
                got.extend(view.loading.done().into_iter().map(|(_, a)| a.unwrap()));
            }
            assert_eq!(got.len(), expected, "{got:?}");
            assert_eq!(got[0].name, file.path().file_name().unwrap().to_string_lossy());
        }
    }

    #[test]
    fn tool_titles_name_the_apps_own_tools() {
        let r1 = serde_json::json!({"refdes": "R1"});
        for title in [
            "pcb-designer: get_component",
            "mcp__pcb-designer__get_component",
            "mcp.pcb-designer.get_component",
            "Tool: pcb-designer/get_component",
        ] {
            assert_eq!(tool_title(title, Some(&r1)), "get component: R1");
        }
        let wrapped = serde_json::json!({"server": "pcb-designer", "tool": "get_component", "arguments": r1});
        assert_eq!(tool_title("mcp.pcb-designer.get_component", Some(&wrapped)), "get component: R1");
        assert_eq!(tool_title("pcb-designer: get_project", None), "get project");
        // Others keep their title, also when it mentions the app.
        assert_eq!(tool_title("`ls -la`", None), "ls -la");
        for title in ["ls pcb-designer", "pcb-designer/src/main.rs", "pcb-designer.app: open it", "other: undo"] {
            assert_eq!((own_tool(title), tool_title(title, None).as_str()), (None, title));
        }
        assert_eq!(strip_fence("```json\n{\"a\": 1}\n```"), "{\"a\": 1}");
        assert_eq!(strip_fence(" plain "), "plain");
    }

    #[test]
    fn diffs_show_the_changed_middle() {
        let d = diff_lines("a\nb\nc\nd\ne\nf", "a\nb\nc\nX\nY\ne\nf");
        assert_eq!(d, [(' ', "b"), (' ', "c"), ('-', "d"), ('+', "X"), ('+', "Y"), (' ', "e"), (' ', "f")]);
        assert_eq!(diff_lines("", "new"), [('+', "new")]);
        assert_eq!(diff_lines("a\na", "a\na\na"), [(' ', "a"), (' ', "a"), ('+', "a")]);
    }
}
