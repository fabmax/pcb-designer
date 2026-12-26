//! One agent's process and the sessions open on it.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use agent_client_protocol::schema::ProtocolVersion;
use agent_client_protocol::v1::{ConnectionTo, schema as acp};
use agent_client_protocol::{AcpAgent, AcpAgentConfig, Agent, Client, ConnectTo, Error, ErrorCode};
use agent_client_protocol::{JsonRpcRequest, Responder, V1};
use futures::channel::oneshot;

use crate::attachment::{Attachment, Message};
use crate::choice::{self, Choice};
use crate::command::{AgentCommand, find_program, search_path};
use crate::transcript::{Item, Transcript};

/// Called when something came in (from the connection's thread): poll soon.
pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// The MCP server a session gets, over HTTP.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct McpEndpoint {
    pub name: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkState {
    /// The process starts (the first time `npx` may download the agent).
    Starting,
    Ready,
    /// It couldn't start, or ended.
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChatState {
    /// The session is being made or loaded.
    Starting,
    /// The user's turn.
    Idle,
    /// The agent works on a prompt.
    Running,
    /// There is no session.
    Failed(String),
}

/// A session of the past, as the agent lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PastSession {
    pub id: String,
    pub title: Option<String>,
    /// Seconds since 1970.
    pub updated: Option<i64>,
}

/// The agent's sessions of the project folder.
#[derive(Debug, Default)]
pub struct PastSessions {
    pub sessions: Vec<PastSession>,
    pub loading: bool,
    pub error: Option<String>,
    next: Option<String>,
}

impl PastSessions {
    pub fn has_more(&self) -> bool {
        self.next.is_some()
    }
}

/// A way to log in the agent offers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Login {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    /// The command to run in a terminal for it; `None`: [`Chats::log_in`] does it.
    pub terminal: Option<String>,
}

/// One session, a tab of the panel.
#[derive(Debug)]
pub struct Chat {
    /// Unique among the agent's chats.
    pub key: u64,
    pub state: ChatState,
    pub transcript: Transcript,
    /// Model, effort, mode and others, once the session started.
    pub choices: Vec<Choice>,
    /// The message being written.
    pub draft: String,
    /// What is sent with it.
    pub attachments: Vec<Attachment>,
    /// Tokens in the context and how many fit.
    pub usage: Option<(u64, u64)>,
    /// Something happened since the user looked (the panel clears it).
    pub unread: bool,
    title: Option<String>,
    session: Option<String>,
    /// The session has to be loaded with its history (not only resumed).
    replay: bool,
    mcp: Option<McpEndpoint>,
    /// Sent once the session started.
    queued: Option<Message>,
    /// Remembered choices still to set, by id.
    wanted: Vec<(String, String)>,
}

impl Chat {
    pub fn title(&self) -> &str {
        let first = || self.transcript.first_message()?.lines().find(|l| !l.trim().is_empty());
        self.title.as_deref().or_else(first).unwrap_or("New session").trim()
    }

    /// The agent's id for the session.
    pub fn session(&self) -> Option<&str> {
        self.session.as_deref()
    }

    /// The MCP server the session was given.
    pub fn mcp(&self) -> Option<&McpEndpoint> {
        self.mcp.as_ref()
    }

    /// The agent waits for the user's permission.
    pub fn waiting(&self) -> bool {
        self.transcript.waiting()
    }
}

/// What the connection's thread sends to the owner of [`Chats`].
enum Event {
    Ready(ConnectionTo<Agent>, Box<acp::InitializeResponse>),
    Update(Box<acp::SessionNotification>),
    Ask(Box<acp::RequestPermissionRequest>, Responder<acp::RequestPermissionResponse, V1>),
    /// The answer to a request, with what to do about it.
    Answer(Box<dyn FnOnce(&mut Chats) + Send>),
    Closed(Result<(), String>),
}

#[derive(Clone)]
struct Outlet {
    events: Sender<Event>,
    wake: Wake,
}

impl Outlet {
    fn send(&self, event: Event) {
        if self.events.send(event).is_ok() {
            (self.wake)();
        }
    }
}

/// One agent's process and the sessions open on it. Dropping it ends the process.
pub struct Chats {
    /// The folder sessions work in.
    cwd: PathBuf,
    command: Option<AgentCommand>,
    wake: Wake,
    pub state: LinkState,
    pub chats: Vec<Chat>,
    pub past: PastSessions,
    /// The agent wants a login first (its message).
    pub login: Option<String>,
    /// The logins it offers.
    pub logins: Vec<Login>,
    /// Told to every new session, if the agent takes it.
    pub instructions: String,
    capabilities: acp::AgentCapabilities,
    connection: Option<ConnectionTo<Agent>>,
    outlet: Outlet,
    events: Receiver<Event>,
    /// Dropped: the connection ends.
    _stop: oneshot::Sender<()>,
    next_key: u64,
    /// Updates of sessions whose id isn't known yet (sent before the answer that has it).
    early: Vec<acp::SessionNotification>,
}

/// Connection threads still running, for [`wait_for_exits`].
static THREADS: Mutex<Vec<JoinHandle<()>>> = Mutex::new(Vec::new());

/// Waits until the agents of dropped [`Chats`] ended, at most `limit`: call it before the
/// process ends, else agents that don't notice stay behind.
pub fn wait_for_exits(limit: Duration) {
    let deadline = Instant::now() + limit;
    let threads = std::mem::take(&mut *THREADS.lock().unwrap_or_else(PoisonError::into_inner));
    while threads.iter().any(|t| !t.is_finished()) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
}

impl Chats {
    /// Starts the agent. Its sessions work in `cwd` (absolute).
    pub fn start(command: AgentCommand, cwd: &Path, wake: Wake) -> Chats {
        let mut chats = Chats::connected(cwd, wake, process(command.clone()));
        chats.command = Some(command);
        chats
    }

    /// Talks to an agent over any transport (tests).
    pub fn connect<T: ConnectTo<Client> + Send + 'static>(transport: T, cwd: &Path, wake: Wake) -> Chats {
        Chats::connected(cwd, wake, move || Ok(transport))
    }

    fn connected<T: ConnectTo<Client> + 'static>(
        cwd: &Path,
        wake: Wake,
        transport: impl FnOnce() -> Result<T, String> + Send + 'static,
    ) -> Chats {
        let (tx, events) = channel();
        let outlet = Outlet { events: tx, wake: wake.clone() };
        let stop = run(outlet.clone(), transport);
        Chats {
            cwd: cwd.to_path_buf(),
            command: None,
            wake,
            state: LinkState::Starting,
            chats: Vec::new(),
            past: PastSessions::default(),
            login: None,
            logins: Vec::new(),
            instructions: String::new(),
            capabilities: acp::AgentCapabilities::default(),
            connection: None,
            outlet,
            events,
            _stop: stop,
            next_key: 0,
            early: Vec::new(),
        }
    }

    /// Starts the process again. Open sessions carry on where they were.
    pub fn restart(&mut self) {
        let Some(command) = self.command.clone() else { return };
        let mut new = Chats::start(command, &self.cwd, self.wake.clone());
        new.chats = std::mem::take(&mut self.chats);
        new.next_key = self.next_key;
        new.instructions = std::mem::take(&mut self.instructions);
        for c in &mut new.chats {
            c.transcript.finish();
            c.state = ChatState::Starting;
        }
        *self = new;
    }

    pub fn cwd(&self) -> &Path {
        &self.cwd
    }

    pub fn can_list(&self) -> bool {
        self.capabilities.session_capabilities.list.is_some()
    }

    /// Whether sessions of the past can be opened.
    pub fn can_open_past(&self) -> bool {
        self.capabilities.load_session || self.can_resume()
    }

    /// Whether sessions of the past can be deleted.
    pub fn can_delete(&self) -> bool {
        self.capabilities.session_capabilities.delete.is_some()
    }

    fn can_resume(&self) -> bool {
        self.capabilities.session_capabilities.resume.is_some()
    }

    /// Whether sessions can use the app's MCP server (over HTTP).
    pub fn takes_mcp(&self) -> bool {
        self.capabilities.mcp_capabilities.http
    }

    pub fn chat(&self, key: u64) -> Option<&Chat> {
        self.chats.iter().find(|c| c.key == key)
    }

    pub fn chat_mut(&mut self, key: u64) -> Option<&mut Chat> {
        self.chats.iter_mut().find(|c| c.key == key)
    }

    /// Applies what came in. True if anything did.
    pub fn poll(&mut self) -> bool {
        let mut any = false;
        while let Ok(event) = self.events.try_recv() {
            any = true;
            match event {
                Event::Ready(connection, info) => self.ready(connection, *info),
                Event::Update(n) => self.update(*n),
                Event::Ask(request, responder) => {
                    let id = request.session_id.to_string();
                    // An unknown session's question is dropped, which answers it with an error.
                    if let Some(c) = self.chats.iter_mut().find(|c| c.session.as_deref() == Some(&id)) {
                        c.transcript.ask(*request, responder);
                        c.unread = true;
                    }
                }
                Event::Answer(apply) => apply(self),
                Event::Closed(result) => self.closed(result),
            }
        }
        any
    }

    fn ready(&mut self, connection: ConnectionTo<Agent>, info: acp::InitializeResponse) {
        log::info!("chat: connected to {:?}", info.agent_info.as_ref().map(|i| (&i.name, &i.version)));
        self.connection = Some(connection);
        self.state = LinkState::Ready;
        self.capabilities = info.agent_capabilities;
        self.logins = info
            .auth_methods
            .into_iter()
            .filter_map(|m| match m {
                acp::AuthMethod::Agent(m) => {
                    Some(Login { id: m.id.to_string(), name: m.name, description: m.description, terminal: None })
                }
                // The agent's own command with other arguments.
                acp::AuthMethod::Terminal(m) => {
                    let command = self.command.as_ref()?;
                    let mut env: Vec<String> = m.env.iter().map(|(k, v)| format!("{k}={v}")).collect();
                    env.sort();
                    let words = [env, vec![command.command.clone()], command.args.clone(), m.args].concat();
                    let terminal = Some(crate::command::join_words(&words));
                    Some(Login { id: m.id.to_string(), name: m.name, description: m.description, terminal })
                }
                _ => None,
            })
            .collect();
        self.refresh_past();
        self.begin_waiting();
    }

    fn closed(&mut self, result: Result<(), String>) {
        let reason = result.err().unwrap_or_else(|| "The agent ended".into());
        log::warn!("chat: connection closed: {reason}");
        self.connection = None;
        self.past.loading = false;
        for c in &mut self.chats {
            c.transcript.finish();
            c.state = match c.state {
                ChatState::Starting => ChatState::Failed("The agent isn't running".into()),
                ref s => s.clone(),
            };
            if c.state == ChatState::Running {
                c.state = ChatState::Idle;
            }
        }
        self.state = LinkState::Failed(reason);
    }

    fn update(&mut self, n: acp::SessionNotification) {
        let id = n.session_id.to_string();
        let Some(chat) = self.chats.iter_mut().find(|c| c.session.as_deref() == Some(&id)) else {
            if self.early.len() < 200 && self.chats.iter().any(|c| c.state == ChatState::Starting) {
                self.early.push(n);
            }
            return;
        };
        use acp::SessionUpdate as U;
        match n.update {
            U::ConfigOptionUpdate(u) => chat.choices = choice::from_options(u.config_options),
            U::CurrentModeUpdate(u) => {
                if let Some(c) = chat.choices.iter_mut().find(|c| c.legacy_mode) {
                    c.set(&u.current_mode_id.to_string());
                }
            }
            U::SessionInfoUpdate(u) => {
                use agent_client_protocol::schema::MaybeUndefined as M;
                match u.title {
                    M::Value(t) => chat.title = Some(t).filter(|t| !t.trim().is_empty()),
                    M::Null => chat.title = None,
                    M::Undefined => {}
                }
            }
            U::UsageUpdate(u) => chat.usage = Some((u.used, u.size)),
            u => chat.transcript.apply(u, chat.state == ChatState::Running),
        }
    }

    /// Sends a request; `done` gets the answer when it is polled, after the updates that
    /// came before it.
    fn request<R: JsonRpcRequest>(
        &mut self,
        request: R,
        done: impl FnOnce(&mut Chats, Result<R::Response, Error>) + Send + 'static,
    ) where
        R::Response: Send + 'static,
    {
        let Some(connection) = &self.connection else { return };
        let outlet = self.outlet.clone();
        let sent = connection.prepare_request(request).on_receiving_result(move |result| {
            outlet.send(Event::Answer(Box::new(move |chats| done(chats, result))));
            async { Ok(()) }
        });
        if let Err(e) = sent {
            log::warn!("chat: cannot send: {e}");
        }
    }

    // ----- Sessions -----

    /// A new session with `mcp` as its tools. `choices` (ids and values, as
    /// [`Choice::current_id`] gives them) are set once it started, where the agent offers
    /// them.
    pub fn new_chat(&mut self, mcp: Option<McpEndpoint>, choices: Vec<(String, String)>) -> u64 {
        self.add_chat(None, mcp, choices)
    }

    /// Opens a session of the past; its chat if it is open already.
    pub fn open_past(&mut self, past: &PastSession, mcp: Option<McpEndpoint>) -> u64 {
        if let Some(c) = self.chats.iter().find(|c| c.session.as_deref() == Some(&past.id)) {
            return c.key;
        }
        self.add_chat(Some(past), mcp, Vec::new())
    }

    fn add_chat(&mut self, past: Option<&PastSession>, mcp: Option<McpEndpoint>, wanted: Vec<(String, String)>) -> u64 {
        self.next_key += 1;
        let key = self.next_key;
        self.chats.push(Chat {
            key,
            state: ChatState::Starting,
            transcript: Transcript::default(),
            choices: Vec::new(),
            draft: String::new(),
            attachments: Vec::new(),
            usage: None,
            unread: false,
            title: past.and_then(|p| p.title.clone()),
            session: past.map(|p| p.id.clone()),
            replay: true,
            mcp,
            queued: None,
            wanted,
        });
        self.begin(key);
        key
    }

    /// Asks for the sessions of chats that wait for one.
    fn begin_waiting(&mut self) {
        let waiting: Vec<u64> = self.chats.iter().filter(|c| c.state == ChatState::Starting).map(|c| c.key).collect();
        for key in waiting {
            self.begin(key);
        }
    }

    fn begin(&mut self, key: u64) {
        if self.connection.is_none() {
            if let LinkState::Failed(_) = self.state
                && let Some(c) = self.chat_mut(key)
            {
                c.state = ChatState::Failed("The agent isn't running".into());
            }
            return; // `ready` comes back to it.
        }
        let (resume, load, takes_mcp) = (self.can_resume(), self.capabilities.load_session, self.takes_mcp());
        let prompt = self.capabilities.session_capabilities.system_prompt.is_some() && !self.instructions.is_empty();
        let prompt = prompt.then(|| acp::SystemPrompt::new(vec![self.instructions.clone().into()]));
        let cwd = self.cwd.clone();
        let Some(chat) = self.chat_mut(key) else { return };
        let servers: Vec<acp::McpServer> = chat
            .mcp
            .iter()
            .filter(|_| takes_mcp)
            .map(|m| {
                let headers = m.headers.iter().map(|(n, v)| acp::HttpHeader::new(n.clone(), v.clone())).collect();
                acp::McpServer::Http(acp::McpServerHttp::new(m.name.clone(), m.url.clone()).headers(headers))
            })
            .collect();
        match chat.session.clone() {
            None => {
                let request = acp::NewSessionRequest::new(cwd).mcp_servers(servers).system_prompt(prompt);
                self.request(request, move |s, r| match r {
                    Ok(r) => {
                        if let Some(c) = s.chat_mut(key) {
                            c.session = Some(r.session_id.to_string());
                        }
                        s.started(key, r.config_options, r.modes);
                    }
                    Err(e) => s.not_started(key, &e),
                });
            }
            // With its history, unless it is there already.
            Some(id) if load && (chat.replay || !resume) => {
                chat.transcript = Transcript::default();
                let request = acp::LoadSessionRequest::new(id, cwd).mcp_servers(servers).system_prompt(prompt);
                self.request(request, move |s, r| match r {
                    Ok(r) => s.started(key, r.config_options, r.modes),
                    Err(e) => s.not_started(key, &e),
                });
            }
            Some(id) if resume => {
                if chat.replay {
                    chat.transcript.note("This agent can't show the earlier messages, but it knows them.", false);
                }
                let request = acp::ResumeSessionRequest::new(id, cwd).mcp_servers(servers).system_prompt(prompt);
                self.request(request, move |s, r| match r {
                    Ok(r) => s.started(key, r.config_options, r.modes),
                    Err(e) => s.not_started(key, &e),
                });
            }
            Some(_) => chat.state = ChatState::Failed("This agent can't open earlier sessions".into()),
        }
    }

    fn started(
        &mut self,
        key: u64,
        options: Option<Vec<acp::SessionConfigOption>>,
        modes: Option<acp::SessionModeState>,
    ) {
        let Some(chat) = self.chat_mut(key) else { return };
        chat.state = ChatState::Idle;
        chat.replay = false;
        chat.transcript.finish();
        chat.choices = choice::choices(options, modes);
        let id = chat.session.clone();
        let (mine, others) =
            std::mem::take(&mut self.early).into_iter().partition(|n| Some(n.session_id.to_string()) == id);
        self.early = others;
        for n in mine {
            self.update(n);
        }
        self.set_next_wanted(key);
    }

    fn not_started(&mut self, key: u64, error: &Error) {
        self.needs_login(error);
        if let Some(c) = self.chat_mut(key) {
            c.state = ChatState::Failed(error_text(error));
            // What was to be sent goes back into the field.
            if let Some(m) = c.queued.take() {
                (c.draft, c.attachments) = (m.text, m.attachments);
            }
        }
    }

    /// Tries again to get the session of a chat that has none, or gives a session other
    /// tools (the MCP server's address changed). What was said stays.
    pub fn reconnect(&mut self, key: u64, mcp: Option<McpEndpoint>) {
        let Some(c) = self.chat_mut(key).filter(|c| c.state != ChatState::Running) else { return };
        c.mcp = mcp;
        c.state = ChatState::Starting;
        self.begin(key);
    }

    /// Closes a chat. Its session stays in the agent's list.
    pub fn close(&mut self, key: u64) {
        let Some(i) = self.chats.iter().position(|c| c.key == key) else { return };
        let mut chat = self.chats.remove(i);
        chat.transcript.cancel_permissions();
        if let Some(id) = chat.session {
            if chat.state == ChatState::Running {
                self.notify_cancel(&id);
            }
            if self.capabilities.session_capabilities.close.is_some() {
                self.request(acp::CloseSessionRequest::new(id), |_, _| {});
            }
        }
        self.refresh_past();
    }

    // ----- Prompts -----

    /// Whether [`Self::send`] would send now (or as soon as the session started).
    pub fn can_send(&self, key: u64) -> bool {
        !matches!(self.state, LinkState::Failed(_))
            && self.chat(key).is_some_and(|c| match c.state {
                ChatState::Idle => true,
                ChatState::Starting => c.queued.is_none(),
                _ => false,
            })
    }

    /// Sends the chat's draft and attachments.
    pub fn send(&mut self, key: u64) {
        if !self.can_send(key) {
            return;
        }
        let Some(chat) = self.chat_mut(key) else { return };
        let text = std::mem::take(&mut chat.draft).trim().to_string();
        let message = Message { text, attachments: std::mem::take(&mut chat.attachments) };
        if message == Message::default() {
            return;
        }
        if chat.state == ChatState::Starting {
            chat.queued = Some(message);
        } else {
            self.prompt(key, message);
        }
    }

    /// The message sent as soon as the session starts.
    pub fn queued(&self, key: u64) -> Option<&Message> {
        self.chat(key)?.queued.as_ref()
    }

    fn prompt(&mut self, key: u64, message: Message) {
        let takes_images = self.capabilities.prompt_capabilities.image;
        let Some(chat) = self.chat_mut(key) else { return };
        let Some(id) = chat.session.clone() else { return };
        chat.state = ChatState::Running;
        // The attachments first: what the text says is about them.
        let blocks = message.attachments.iter().map(|a| a.block(takes_images));
        let mut blocks: Vec<Option<acp::ContentBlock>> = blocks.collect();
        let refused = blocks.iter().any(Option::is_none);
        blocks.extend((!message.text.is_empty()).then(|| Some(message.text.clone().into())));
        let blocks: Vec<acp::ContentBlock> = blocks.into_iter().flatten().collect();
        chat.transcript.push(Item::User(message));
        if refused {
            chat.transcript.note("This agent doesn't take pasted images; attach the image's file instead", true);
        }
        if blocks.is_empty() {
            chat.state = ChatState::Idle;
            return;
        }
        let request = acp::PromptRequest::new(id, blocks);
        self.request(request, move |s, result| {
            if let Err(e) = &result {
                s.needs_login(e);
            }
            let Some(chat) = s.chat_mut(key) else { return };
            chat.transcript.finish();
            chat.state = ChatState::Idle;
            chat.unread = true;
            use acp::StopReason as R;
            match result {
                Ok(r) => match r.stop_reason {
                    R::Cancelled => chat.transcript.note("Stopped", false),
                    R::MaxTokens => chat.transcript.note("The agent stopped: its token limit is reached", true),
                    R::MaxTurnRequests => chat.transcript.note("The agent stopped: too many steps in one turn", true),
                    R::Refusal => chat.transcript.note("The agent declined to go on", true),
                    _ => {}
                },
                Err(e) => chat.transcript.note(error_text(&e), true),
            }
        });
    }

    /// Stops the agent's work on the prompt.
    pub fn stop(&mut self, key: u64) {
        let Some(chat) = self.chat_mut(key).filter(|c| c.state == ChatState::Running) else { return };
        chat.transcript.cancel_permissions();
        if let Some(id) = chat.session.clone() {
            self.notify_cancel(&id);
        }
    }

    fn notify_cancel(&self, session: &str) {
        if let Some(cx) = &self.connection
            && let Err(e) = cx.send_notification(acp::CancelNotification::new(session.to_string()))
        {
            log::warn!("chat: cannot cancel: {e}");
        }
    }

    /// Answers the permission `tool` (a tool call's id) waits for.
    pub fn answer(&mut self, key: u64, tool: &str, option: &str) {
        if let Some(c) = self.chat_mut(key) {
            c.transcript.answer(tool, option);
        }
    }

    // ----- Choices -----

    /// Chooses `value` (a pick's id, "true" or "false") for the choice `id`.
    pub fn choose(&mut self, key: u64, id: &str, value: &str) {
        let Some(chat) = self.chat_mut(key) else { return };
        let Some(session) = chat.session.clone() else { return };
        let Some(choice) = chat.choices.iter_mut().find(|c| c.id == id && c.offers(value)) else { return };
        // Shown at once; the answer has what the agent made of it.
        choice.set(value);
        if choice.legacy_mode {
            let request = acp::SetSessionModeRequest::new(session, value.to_string());
            self.request(request, move |s, r| s.chosen(key, r.map(|_| None)));
            return;
        }
        let value = match choice.value {
            crate::ChoiceValue::Switch(on) => acp::SessionConfigOptionValue::Boolean { value: on },
            _ => acp::SessionConfigOptionValue::ValueId { value: value.to_string().into() },
        };
        let request = acp::SetSessionConfigOptionRequest::new(session, id.to_string(), value);
        self.request(request, move |s, r| s.chosen(key, r.map(|r| Some(r.config_options))));
    }

    fn chosen(&mut self, key: u64, result: Result<Option<Vec<acp::SessionConfigOption>>, Error>) {
        let Some(chat) = self.chat_mut(key) else { return };
        match result {
            Ok(Some(options)) => chat.choices = choice::from_options(options),
            Ok(None) => {}
            Err(e) => chat.transcript.note(format!("Couldn't change that: {}", error_text(&e)), true),
        }
        self.set_next_wanted(key);
    }

    /// Sets the next remembered choice, one after the other: the efforts offered depend on
    /// the model. Then sends what waited for the session.
    fn set_next_wanted(&mut self, key: u64) {
        let Some(chat) = self.chat_mut(key) else { return };
        while !chat.wanted.is_empty() {
            let (id, value) = chat.wanted.remove(0);
            if chat.choices.iter().any(|c| c.id == id && c.offers(&value) && c.current_id() != value) {
                return self.choose(key, &id, &value);
            }
        }
        if let Some(message) = chat.queued.take() {
            self.prompt(key, message);
        }
    }

    // ----- Sessions of the past -----

    /// Asks for the list of sessions again.
    pub fn refresh_past(&mut self) {
        self.past.next = None;
        self.list(None);
    }

    /// Asks for more of the list.
    pub fn more_past(&mut self) {
        if let Some(next) = self.past.next.take() {
            self.list(Some(next));
        }
    }

    /// Deletes the session `id` for good. Its chat, if it is open, stops and closes once
    /// the session is gone.
    pub fn delete_past(&mut self, id: &str) {
        if !self.can_delete() {
            return;
        }
        if let Some(key) = self.chats.iter().find(|c| c.session() == Some(id)).map(|c| c.key) {
            self.stop(key);
        }
        self.past.error = None;
        let id = id.to_string();
        self.request(acp::DeleteSessionRequest::new(id.clone()), move |s, r| match r {
            Ok(_) => {
                s.past.sessions.retain(|p| p.id != id);
                for c in s.chats.iter_mut().filter(|c| c.session() == Some(&id)) {
                    c.transcript.cancel_permissions();
                }
                s.chats.retain(|c| c.session() != Some(&id));
            }
            Err(e) => {
                s.needs_login(&e);
                s.past.error = Some(format!("Couldn't delete the session: {}", error_text(&e)));
            }
        });
    }

    fn list(&mut self, cursor: Option<String>) {
        if !self.can_list() || self.connection.is_none() {
            return;
        }
        self.past.loading = true;
        let first = cursor.is_none();
        let request = acp::ListSessionsRequest::new().cwd(self.cwd.clone()).cursor(cursor);
        self.request(request, move |s, r| {
            s.past.loading = false;
            match r {
                Ok(r) => {
                    // Some agents list every folder's.
                    let here = r.sessions.into_iter().filter(|i| same_folder(&i.cwd, &s.cwd));
                    let here = here.map(|i| PastSession {
                        id: i.session_id.to_string(),
                        title: i.title.filter(|t| !t.trim().is_empty()),
                        updated: i.updated_at.as_deref().and_then(crate::time::unix_seconds),
                    });
                    if first {
                        s.past.sessions.clear();
                    }
                    s.past.sessions.extend(here);
                    s.past.next = r.next_cursor;
                    s.past.error = None;
                }
                Err(e) => {
                    s.needs_login(&e);
                    s.past.error = Some(error_text(&e));
                }
            }
        });
    }

    // ----- Login -----

    fn needs_login(&mut self, error: &Error) {
        if error.code == ErrorCode::AUTH_REQUIRED {
            self.login = Some(error_text(error));
        }
    }

    /// Logs in with the method `id` (one of [`Self::logins`]), then tries again what
    /// failed without.
    pub fn log_in(&mut self, id: &str) {
        self.request(acp::AuthenticateRequest::new(id.to_string()), |s, r| match r {
            Ok(_) => s.logged_in(),
            Err(e) => s.login = Some(error_text(&e)),
        });
    }

    /// The user logged in (with the agent's own program): tries again what failed without.
    pub fn logged_in(&mut self) {
        self.login = None;
        for c in &mut self.chats {
            if matches!(c.state, ChatState::Failed(_)) {
                c.state = ChatState::Starting;
            }
        }
        self.refresh_past();
        self.begin_waiting();
    }
}

/// The agent as a process, its program looked up on the connection's thread.
fn process(command: AgentCommand) -> impl FnOnce() -> Result<AcpAgent, String> + Send + 'static {
    move || {
        if command.command.trim().is_empty() {
            return Err("The agent has no command (Settings, Agents)".into());
        }
        let path = search_path();
        let program = find_program(command.command.trim(), path)
            .ok_or_else(|| format!("\"{}\" isn't installed, or not on the PATH", command.command.trim()))?;
        let config =
            AcpAgentConfig::new(program).args(command.args).env("PATH", path.to_string_lossy()).envs(command.env);
        Ok(AcpAgent::new(config))
    }
}

/// Runs the connection on a thread of its own, until the returned sender is dropped or
/// the agent ends.
fn run<T: ConnectTo<Client> + 'static>(
    out: Outlet,
    transport: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> oneshot::Sender<()> {
    let (stop, stopped) = oneshot::channel::<()>();
    let thread = move || {
        let result = transport()
            .and_then(|t| futures::executor::block_on(connection(out.clone(), t, stopped)).map_err(|e| error_text(&e)));
        out.send(Event::Closed(result));
    };
    match std::thread::Builder::new().name("chat".into()).spawn(thread) {
        Ok(t) => {
            let mut threads = THREADS.lock().unwrap_or_else(PoisonError::into_inner);
            threads.retain(|t| !t.is_finished());
            threads.push(t);
        }
        Err(e) => log::error!("chat: cannot start a thread: {e}"),
    }
    stop
}

async fn connection<T: ConnectTo<Client> + 'static>(
    out: Outlet,
    transport: T,
    stopped: oneshot::Receiver<()>,
) -> Result<(), Error> {
    let (updates, asks) = (out.clone(), out.clone());
    Client
        .v1()
        .name("pcb-designer")
        .on_receive_notification(
            async move |n: acp::SessionNotification, _cx| {
                updates.send(Event::Update(Box::new(n)));
                Ok(())
            },
            agent_client_protocol::on_receive_notification!(),
        )
        .on_receive_request(
            async move |request: acp::RequestPermissionRequest, responder, _cx| {
                asks.send(Event::Ask(Box::new(request), responder));
                Ok(())
            },
            agent_client_protocol::on_receive_request!(),
        )
        .connect_with(transport, async move |cx: ConnectionTo<Agent>| {
            let options =
                acp::SessionConfigOptionsCapabilities::new().boolean(acp::BooleanConfigOptionCapabilities::new());
            let request = acp::InitializeRequest::new(ProtocolVersion::V1)
                .client_info(acp::Implementation::new("pcb-designer", env!("CARGO_PKG_VERSION")).title("PCB Designer"))
                // No file access or terminals: agents have their own.
                .client_capabilities(
                    acp::ClientCapabilities::new()
                        // Logins in a terminal: the user gets the command to run.
                        .auth(acp::AuthCapabilities::new().terminal(true))
                        .session(acp::ClientSessionCapabilities::new().config_options(options)),
                );
            let info = cx.send_request(request).block_task().await?;
            out.send(Event::Ready(cx.clone(), Box::new(info)));
            let ended = std::pin::pin!(cx.incoming_closed());
            futures::future::select(stopped, ended).await;
            Ok(())
        })
        .await
}

/// An error for people: its message, and the details agents put beside it.
fn error_text(e: &Error) -> String {
    let detail = e.data.as_ref().and_then(|d| match d {
        serde_json::Value::String(s) => Some(s.clone()),
        d => ["details", "message", "error"].iter().find_map(|k| Some(d.get(k)?.as_str()?.to_string())),
    });
    match detail.filter(|d| !d.trim().is_empty() && !e.message.contains(d.trim())) {
        // "Internal error" says nothing beside the details.
        Some(d) if e.message.is_empty() || e.code == ErrorCode::INTERNAL_ERROR => d.trim().to_string(),
        Some(d) => format!("{}: {}", e.message, d.trim()),
        None if e.message.is_empty() => format!("Error {}", i32::from(e.code)),
        None => e.message.clone(),
    }
}

fn same_folder(a: &Path, b: &Path) -> bool {
    a == b || matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}
