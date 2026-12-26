//! An agent that follows a script instead of a model: for the tests, and as a program
//! (`examples/fake_agent.rs`) to try the panel with.
//!
//! What a prompt says decides what happens: "tool" makes a tool call, "calls" several
//! of our own tools (to see their titles), "ask" asks for a
//! permission first, "wait" goes on until it is cancelled, "fail" is an error, "plan"
//! makes a plan, "crash" ends the agent; anything else is answered with some markdown.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use agent_client_protocol::v1::{ConnectionTo, schema as acp};
use agent_client_protocol::{Agent, Client, ConnectTo, Error};

/// What the agent saw, for tests.
#[derive(Default)]
pub struct Seen {
    pub new_sessions: Vec<acp::NewSessionRequest>,
    pub loaded: Vec<String>,
    pub resumed: Vec<acp::ResumeSessionRequest>,
    pub prompts: Vec<String>,
    /// Each prompt's blocks.
    pub blocks: Vec<Vec<acp::ContentBlock>>,
    pub permissions: Vec<acp::RequestPermissionOutcome>,
    pub closed: Vec<String>,
    pub deleted: Vec<String>,
}

#[derive(Clone, Default)]
pub struct Fake {
    pub seen: Arc<Mutex<Seen>>,
    /// Sessions need a login first (`authenticate`).
    pub locked: Arc<Mutex<bool>>,
    /// It doesn't take images.
    pub blind: Arc<Mutex<bool>>,
    settings: Arc<Mutex<BTreeMap<String, String>>>,
    cancelled: Arc<Mutex<Vec<String>>>,
}

const MARKDOWN: &str = "\
## Two LEDs on one resistor

`R1` limits the current for **both** LEDs, so they *share* what it lets through:

1. The LED with the lower forward voltage gets most of it.
2. The other one stays dim.
   - Even two of the same type differ a little.

| Part | Value | Current |
|:-----|------:|--------:|
| R1   | 330 Ω | 9.1 mA  |
| D1   | red   | 8.2 mA  |

> Give each LED its own resistor.

```json
{ \"add_part\": \"R2\", \"value\": \"330\" }
```

See [the wiki](https://en.wikipedia.org/wiki/LED_circuit).";

impl Fake {
    fn options(&self) -> Vec<acp::SessionConfigOption> {
        use acp::{SessionConfigOption as O, SessionConfigSelectOption as P};
        let set = self.settings.lock().unwrap();
        let get = |k: &str, d: &str| set.get(k).cloned().unwrap_or_else(|| d.to_string());
        let model = get("model", "large");
        let mut efforts = vec![P::new("low", "Low"), P::new("high", "High")];
        if model == "large" {
            efforts.push(P::new("max", "Max").description("Thinks the longest".to_string()));
        }
        let models =
            vec![P::new("small", "Small 5"), P::new("large", "Large 5").description("Most capable".to_string())];
        let modes = vec![P::new("ask", "Ask before edits"), P::new("auto", "Edit freely")];
        vec![
            O::select("mode", "Mode", get("mode", "ask"), modes).category(acp::SessionConfigOptionCategory::Mode),
            O::select("model", "Model", model, models).category(acp::SessionConfigOptionCategory::Model),
            O::select("effort", "Effort", get("effort", "low"), efforts)
                .category(acp::SessionConfigOptionCategory::ThoughtLevel),
            O::boolean("fast", "Fast mode", get("fast", "false") == "true"),
        ]
    }

    async fn prompt(self, r: acp::PromptRequest, cx: ConnectionTo<Client>) -> Result<acp::StopReason, Error> {
        let id = r.session_id.clone();
        let text = r.prompt.iter().map(|b| if let acp::ContentBlock::Text(t) = b { t.text.as_str() } else { "" });
        let text: String = text.collect();
        self.seen.lock().unwrap().prompts.push(text.clone());
        self.seen.lock().unwrap().blocks.push(r.prompt.clone());
        self.cancelled.lock().unwrap().retain(|c| *c != id.to_string());
        let send = |u: acp::SessionUpdate| cx.send_notification(acp::SessionNotification::new(id.clone(), u));
        let say = |t: &str| send(acp::SessionUpdate::AgentMessageChunk(acp::ContentChunk::new(t.into())));
        send(acp::SessionUpdate::AgentThoughtChunk(acp::ContentChunk::new("The user wants ".into())))?;
        send(acp::SessionUpdate::AgentThoughtChunk(acp::ContentChunk::new("something.".into())))?;
        if text.contains("fail") {
            return Err(Error::internal_error().data(serde_json::json!({"details": "The model is overloaded"})));
        }
        if text.contains("crash") {
            std::process::exit(3);
        }
        if text.contains("plan") {
            for done in [0, 1] {
                let status = |i| if i < done { acp::PlanEntryStatus::Completed } else { acp::PlanEntryStatus::Pending };
                let step = |i, t: &str| acp::PlanEntry::new(t, acp::PlanEntryPriority::Medium, status(i));
                let steps = vec![step(0, "Add a resistor for D2"), step(1, "Route the new net")];
                send(acp::SessionUpdate::Plan(acp::Plan::new(steps)))?;
            }
        }
        if text.contains("tool") || text.contains("ask") {
            let call = acp::ToolCall::new("t1", "pcb-designer: execute")
                .kind(acp::ToolKind::Edit)
                .status(acp::ToolCallStatus::Pending)
                .raw_input(serde_json::json!({"commands": [{"add_part": "R2"}]}));
            send(acp::SessionUpdate::ToolCall(call))?;
            let mut status = acp::ToolCallStatus::Completed;
            if text.contains("ask") {
                use acp::PermissionOptionKind as K;
                let options = vec![
                    acp::PermissionOption::new("yes", "Allow", K::AllowOnce),
                    acp::PermissionOption::new("always", "Always allow", K::AllowAlways),
                    acp::PermissionOption::new("no", "Reject", K::RejectOnce),
                ];
                let call = acp::ToolCallUpdate::new("t1", acp::ToolCallUpdateFields::new());
                let ask = acp::RequestPermissionRequest::new(id.clone(), call, options);
                let outcome = cx.send_request(ask).block_task().await?.outcome;
                self.seen.lock().unwrap().permissions.push(outcome.clone());
                match outcome {
                    acp::RequestPermissionOutcome::Selected(s) if s.option_id.to_string() == "no" => {
                        status = acp::ToolCallStatus::Failed;
                    }
                    acp::RequestPermissionOutcome::Selected(_) => {}
                    _ => return Ok(acp::StopReason::Cancelled),
                }
            }
            let fields = acp::ToolCallUpdateFields::new()
                .status(status)
                .content(vec![acp::ToolCallContent::from(acp::ContentBlock::from("placed R2"))]);
            send(acp::SessionUpdate::ToolCallUpdate(acp::ToolCallUpdate::new("t1", fields)))?;
        }
        if text.contains("calls") {
            let calls = [
                ("get_project", serde_json::json!({})),
                ("get_component", serde_json::json!({"refdes": "R1"})),
                ("search_kicad", serde_json::json!({"query": "soic-8 3.9x4.9", "footprints": true})),
                ("get_netlist", serde_json::json!({"nets": ["OUT", "/Power/VIN"]})),
                (
                    "execute",
                    serde_json::json!({"commands": [
                        {"command": "place_part", "refdes": "U3"}, {"command": "place_part", "refdes": "R7"},
                        {"command": "add_wire"}, {"command": "add_label", "name": "OUT"},
                    ]}),
                ),
                ("screenshot", serde_json::json!({"target": "schematic", "parts": ["U3", "R7"]})),
            ];
            for (i, (tool, args)) in calls.into_iter().enumerate() {
                let call = acp::ToolCall::new(format!("c{i}"), format!("pcb-designer: {tool}"))
                    .status(acp::ToolCallStatus::Completed)
                    .raw_input(args);
                send(acp::SessionUpdate::ToolCall(call))?;
            }
        }
        if text.contains("wait") {
            say("Working on it")?;
            let call = acp::ToolCall::new("t2", "Read board.json").kind(acp::ToolKind::Read);
            send(acp::SessionUpdate::ToolCall(call))?;
            while !self.cancelled.lock().unwrap().contains(&id.to_string()) {
                pause(5).await;
            }
            return Ok(acp::StopReason::Cancelled);
        }
        for part in MARKDOWN.split_inclusive(' ') {
            say(part)?;
        }
        send(acp::SessionUpdate::UsageUpdate(acp::UsageUpdate::new(42_000, 200_000)))?;
        let title = acp::SessionInfoUpdate::new().title("LEDs and resistors".to_string());
        send(acp::SessionUpdate::SessionInfoUpdate(title))?;
        Ok(acp::StopReason::EndTurn)
    }
}

/// Lets the connection go on for a while (there is no runtime with timers here).
async fn pause(ms: u64) {
    let (tx, rx) = futures::channel::oneshot::channel();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(ms));
        let _ = tx.send(());
    });
    let _ = rx.await;
}

impl ConnectTo<Client> for Fake {
    async fn connect_to(self, client: impl ConnectTo<Agent>) -> Result<(), Error> {
        let a = || self.clone();
        let init = a();
        let (new, load, resume, list, set, prompt, cancel, login, close, delete) =
            (a(), a(), a(), a(), a(), a(), a(), a(), a(), a());
        Agent
            .v1()
            .name("fake")
            .on_receive_request(
                async move |r: acp::InitializeRequest, responder, _cx| {
                    let images = !*init.blind.lock().unwrap();
                    let sessions = acp::SessionCapabilities::new()
                        .list(acp::SessionListCapabilities::new())
                        .resume(acp::SessionResumeCapabilities::new())
                        .close(acp::SessionCloseCapabilities::new())
                        .delete(acp::SessionDeleteCapabilities::new());
                    responder.respond(
                        acp::InitializeResponse::new(r.protocol_version)
                            .agent_capabilities(
                                acp::AgentCapabilities::new()
                                    .load_session(true)
                                    .prompt_capabilities(acp::PromptCapabilities::new().image(images))
                                    .mcp_capabilities(acp::McpCapabilities::new().http(true))
                                    .session_capabilities(sessions),
                            )
                            .auth_methods(vec![
                                acp::AuthMethod::Agent(acp::AuthMethodAgent::new("web", "Log in")),
                                acp::AuthMethod::Terminal(
                                    acp::AuthMethodTerminal::new("cli", "Log in here").args(vec!["login".into()]),
                                ),
                            ]),
                    )
                },
                agent_client_protocol::on_receive_request!(),
            )
            .on_receive_request(
                async move |r: acp::NewSessionRequest, responder, cx: ConnectionTo<Client>| {
                    if *new.locked.lock().unwrap() {
                        return responder.respond_with_error(Error::auth_required());
                    }
                    let id = {
                        let mut seen = new.seen.lock().unwrap();
                        seen.new_sessions.push(r);
                        format!("s{}", seen.new_sessions.len())
                    };
                    // Before the client knows the session.
                    let usage = acp::SessionUpdate::UsageUpdate(acp::UsageUpdate::new(1000, 200_000));
                    cx.send_notification(acp::SessionNotification::new(id.clone(), usage))?;
                    responder.respond(acp::NewSessionResponse::new(id).config_options(new.options()))
                },
                agent_client_protocol::on_receive_request!(),
            )
            .on_receive_request(
                async move |r: acp::LoadSessionRequest, responder, cx: ConnectionTo<Client>| {
                    load.seen.lock().unwrap().loaded.push(r.session_id.to_string());
                    let send = |u| cx.send_notification(acp::SessionNotification::new(r.session_id.clone(), u));
                    let chunk = |t: &str, m: &str| {
                        acp::ContentChunk::new(t.into()).message_id(acp::MessageId::from(m.to_string()))
                    };
                    send(acp::SessionUpdate::UserMessageChunk(chunk("Add a second LED", "m1")))?;
                    send(acp::SessionUpdate::AgentMessageChunk(chunk("Done: ", "m2")))?;
                    send(acp::SessionUpdate::AgentMessageChunk(chunk("`D2` is placed.", "m2")))?;
                    send(acp::SessionUpdate::AgentMessageChunk(chunk("Anything else?", "m3")))?;
                    responder.respond(acp::LoadSessionResponse::new().config_options(load.options()))
                },
                agent_client_protocol::on_receive_request!(),
            )
            .on_receive_request(
                async move |r: acp::ResumeSessionRequest, responder, _cx| {
                    resume.seen.lock().unwrap().resumed.push(r);
                    responder.respond(acp::ResumeSessionResponse::new().config_options(resume.options()))
                },
                agent_client_protocol::on_receive_request!(),
            )
            .on_receive_request(
                async move |r: acp::ListSessionsRequest, responder, _cx| {
                    let cwd = r.cwd.unwrap_or_default();
                    let info = |id: &str, title: &str, day: &str| {
                        acp::SessionInfo::new(id.to_string(), cwd.clone())
                            .title(title.to_string())
                            .updated_at(format!("2026-{day}T10:00:00Z"))
                    };
                    let mut answer = match r.cursor {
                        None => acp::ListSessionsResponse::new(vec![
                            info("old1", "Second LED", "12-24"),
                            acp::SessionInfo::new("other", "/somewhere/else"),
                        ])
                        .next_cursor("2".to_string()),
                        Some(_) => acp::ListSessionsResponse::new(vec![info("old2", "Check the footprints", "10-02")]),
                    };
                    let seen = list.seen.lock().unwrap();
                    answer.sessions.retain(|s| !seen.deleted.contains(&s.session_id.to_string()));
                    responder.respond(answer)
                },
                agent_client_protocol::on_receive_request!(),
            )
            .on_receive_request(
                async move |r: acp::SetSessionConfigOptionRequest, responder, _cx| {
                    let value = match &r.value {
                        acp::SessionConfigOptionValue::Boolean { value } => value.to_string(),
                        acp::SessionConfigOptionValue::ValueId { value } => value.to_string(),
                        _ => return responder.respond_with_error(Error::invalid_params()),
                    };
                    set.settings.lock().unwrap().insert(r.config_id.to_string(), value);
                    responder.respond(acp::SetSessionConfigOptionResponse::new(set.options()))
                },
                agent_client_protocol::on_receive_request!(),
            )
            .on_receive_request(
                async move |_: acp::AuthenticateRequest, responder, _cx| {
                    *login.locked.lock().unwrap() = false;
                    responder.respond(acp::AuthenticateResponse::new())
                },
                agent_client_protocol::on_receive_request!(),
            )
            .on_receive_request(
                async move |r: acp::CloseSessionRequest, responder, _cx| {
                    close.seen.lock().unwrap().closed.push(r.session_id.to_string());
                    responder.respond(acp::CloseSessionResponse::new())
                },
                agent_client_protocol::on_receive_request!(),
            )
            .on_receive_request(
                async move |r: acp::DeleteSessionRequest, responder, _cx| {
                    if *delete.locked.lock().unwrap() {
                        return responder.respond_with_error(Error::auth_required());
                    }
                    delete.seen.lock().unwrap().deleted.push(r.session_id.to_string());
                    responder.respond(acp::DeleteSessionResponse::new())
                },
                agent_client_protocol::on_receive_request!(),
            )
            .on_receive_request(
                async move |r: acp::PromptRequest, responder, cx: ConnectionTo<Client>| {
                    let (fake, cx2) = (prompt.clone(), cx.clone());
                    cx.spawn(async move {
                        match fake.prompt(r, cx2).await {
                            Ok(reason) => responder.respond(acp::PromptResponse::new(reason)),
                            Err(e) => responder.respond_with_error(e),
                        }
                    })
                },
                agent_client_protocol::on_receive_request!(),
            )
            .on_receive_notification(
                async move |n: acp::CancelNotification, _cx| {
                    cancel.cancelled.lock().unwrap().push(n.session_id.to_string());
                    Ok(())
                },
                agent_client_protocol::on_receive_notification!(),
            )
            .connect_to(client)
            .await
    }
}
