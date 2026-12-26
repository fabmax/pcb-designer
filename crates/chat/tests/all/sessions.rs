//! Chats against a scripted agent.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use agent_client_protocol::v1::schema as acp;
use chat::transcript::{StepStatus, ToolOutput, ToolStatus};
use chat::{AgentCommand, Attachment, ChatState, Chats, ChoiceKind, Item, LinkState, McpEndpoint};

use crate::fake::Fake;

fn until(chats: &mut Chats, what: &str, done: impl Fn(&Chats) -> bool) {
    let start = Instant::now();
    loop {
        chats.poll();
        if done(chats) {
            return;
        }
        assert!(start.elapsed() < Duration::from_secs(20), "never happened: {what}; {:?}", chats.state);
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn connect(fake: &Fake) -> Chats {
    Chats::connect(fake.clone(), &std::env::temp_dir(), Arc::new(|| {}))
}

fn idle(chats: &mut Chats, key: u64) {
    until(chats, "idle", |c| c.chat(key).unwrap().state == ChatState::Idle);
}

fn say(chats: &mut Chats, key: u64, text: &str) {
    chats.chat_mut(key).unwrap().draft = text.into();
    chats.send(key);
}

fn items(chats: &Chats, key: u64) -> Vec<&Item> {
    chats.chat(key).unwrap().transcript.entries.iter().map(|e| &e.item).collect()
}

fn mcp(url: &str) -> Option<McpEndpoint> {
    Some(McpEndpoint { name: "pcb".into(), url: url.into(), headers: vec![("x-project".into(), "3".into())] })
}

#[test]
fn a_session_from_start_to_answer() {
    let fake = Fake::default();
    let mut chats = connect(&fake);
    // Before the agent is even up: the message waits for the session.
    let key = chats.new_chat(mcp("http://127.0.0.1:1/mcp"), Vec::new());
    assert_eq!(chats.chat(key).unwrap().title(), "New session");
    say(&mut chats, key, "  Why is D2 dim?\n");
    assert_eq!(chats.queued(key).map(|m| m.text.as_str()), Some("Why is D2 dim?"));
    assert!(!chats.can_send(key), "one at a time");
    until(&mut chats, "an answer", |c| c.chat(key).unwrap().unread);

    let chat = chats.chat(key).unwrap();
    assert_eq!(chat.state, ChatState::Idle);
    assert_eq!(chat.title(), "LEDs and resistors");
    assert_eq!(chat.usage, Some((42_000, 200_000)));
    let items = items(&chats, key);
    let [Item::User(u), Item::Thought(t), Item::Agent(a)] = items[..] else { panic!("{items:?}") };
    assert_eq!((u.text.as_str(), t.as_str()), ("Why is D2 dim?", "The user wants something."));
    assert!(a.starts_with("## Two LEDs") && a.ends_with("LED_circuit)."), "chunks make one message: {a}");

    let seen = fake.seen.lock().unwrap();
    let request = &seen.new_sessions[0];
    assert_eq!(request.cwd, std::env::temp_dir());
    let [acp::McpServer::Http(server)] = &request.mcp_servers[..] else { panic!("{:?}", request.mcp_servers) };
    assert_eq!((server.url.as_str(), server.headers[0].value.as_str()), ("http://127.0.0.1:1/mcp", "3"));
}

#[test]
fn updates_before_the_session_is_known_count() {
    let mut chats = connect(&Fake::default());
    let key = chats.new_chat(None, Vec::new());
    idle(&mut chats, key);
    assert_eq!(chats.chat(key).unwrap().usage, Some((1000, 200_000)));
}

#[test]
fn tools_ask_for_permission() {
    let fake = Fake::default();
    let mut chats = connect(&fake);
    let key = chats.new_chat(None, Vec::new());
    for (option, status) in [("yes", ToolStatus::Done), ("no", ToolStatus::Failed)] {
        idle(&mut chats, key);
        say(&mut chats, key, "ask");
        until(&mut chats, "a question", |c| c.chat(key).unwrap().waiting());
        let tool = |c: &Chats| {
            let found =
                items(c, key).into_iter().rev().find_map(|i| if let Item::Tool(t) = i { Some(&**t) } else { None });
            let t = found.unwrap();
            (t.status, t.permission.as_ref().map(|p| p.options.len()), t.output.clone(), t.input.clone())
        };
        let (s, options, _, input) = tool(&chats);
        assert_eq!((s, options), (ToolStatus::Running, Some(3)));
        assert!(input.unwrap().contains("add_part"));
        chats.answer(key, "t1", option);
        idle(&mut chats, key);
        let (s, options, output, _) = tool(&chats);
        assert_eq!((s, options), (status, None));
        assert_eq!(output, [ToolOutput::Text("placed R2".into())]);
    }
    assert_eq!(fake.seen.lock().unwrap().permissions.len(), 2);
}

#[test]
fn stopping_ends_the_turn_and_its_questions() {
    let fake = Fake::default();
    let mut chats = connect(&fake);
    let key = chats.new_chat(None, Vec::new());
    idle(&mut chats, key);
    say(&mut chats, key, "wait");
    until(&mut chats, "a tool call", |c| items(c, key).iter().any(|i| matches!(i, Item::Tool(_))));
    assert!(!chats.can_send(key));
    chats.stop(key);
    idle(&mut chats, key);
    let all = items(&chats, key);
    let [.., Item::Tool(t), Item::Note { text, error: false }] = &all[..] else { panic!("{all:?}") };
    assert_eq!((t.status, text.as_str()), (ToolStatus::Stopped, "Stopped"));

    say(&mut chats, key, "ask");
    until(&mut chats, "a question", |c| c.chat(key).unwrap().waiting());
    chats.stop(key);
    idle(&mut chats, key);
    assert!(!chats.chat(key).unwrap().waiting());
    assert!(matches!(fake.seen.lock().unwrap().permissions[..], [acp::RequestPermissionOutcome::Cancelled]));
}

#[test]
fn errors_and_plans_show() {
    let mut chats = connect(&Fake::default());
    let key = chats.new_chat(None, Vec::new());
    idle(&mut chats, key);
    say(&mut chats, key, "fail");
    idle(&mut chats, key);
    let all = items(&chats, key);
    assert!(
        matches!(all.last(), Some(Item::Note { text, error: true }) if text == "The model is overloaded"),
        "{all:?}"
    );
    say(&mut chats, key, "plan");
    idle(&mut chats, key);
    let plans: Vec<_> =
        items(&chats, key).into_iter().filter_map(|i| if let Item::Plan(p) = i { Some(p) } else { None }).collect();
    let [plan] = &plans[..] else { panic!("one plan, updated: {plans:?}") };
    assert_eq!((plan[0].0, plan[1].0), (StepStatus::Done, StepStatus::Pending));
}

#[test]
fn choices_are_set_and_remembered_ones_applied() {
    let mut chats = connect(&Fake::default());
    // The effort "max" is only there with the large model; an unknown value is left out.
    let wanted = [("model", "small"), ("effort", "max"), ("mode", "auto"), ("fast", "true"), ("gone", "x")];
    let key = chats.new_chat(None, wanted.map(|(a, b)| (a.to_string(), b.to_string())).to_vec());
    let current = |c: &Chats, kind: ChoiceKind| {
        c.chat(key).unwrap().choices.iter().find(|c| c.kind == kind).map(|c| c.current_name().to_string())
    };
    until(&mut chats, "all set", |c| current(c, ChoiceKind::Other).as_deref() == Some("On"));
    assert_eq!(current(&chats, ChoiceKind::Model).as_deref(), Some("Small 5"));
    assert_eq!(current(&chats, ChoiceKind::Effort).as_deref(), Some("Low"));
    assert_eq!(current(&chats, ChoiceKind::Mode).as_deref(), Some("Edit freely"));

    // The efforts follow the model.
    let max = |c: &Chats| c.chat(key).unwrap().choices.iter().any(|c| c.kind == ChoiceKind::Effort && c.offers("max"));
    assert!(!max(&chats));
    chats.choose(key, "model", "large");
    until(&mut chats, "more efforts", max);
}

#[test]
fn sessions_of_the_past_open_with_their_history() {
    let fake = Fake::default();
    let mut chats = connect(&fake);
    until(&mut chats, "the list", |c| !c.past.sessions.is_empty());
    let ids = |c: &Chats| c.past.sessions.iter().map(|s| s.id.clone()).collect::<Vec<_>>();
    assert_eq!(ids(&chats), ["old1"], "other folders' are left out");
    assert!(chats.past.has_more());
    chats.more_past();
    until(&mut chats, "the rest", |c| c.past.sessions.len() == 2);
    assert!(!chats.past.has_more());

    let past = chats.past.sessions[0].clone();
    let key = chats.open_past(&past, mcp("http://a"));
    idle(&mut chats, key);
    assert_eq!(chats.chat(key).unwrap().title(), "Second LED");
    let all = items(&chats, key);
    let [Item::User(u), Item::Agent(a), Item::Agent(b)] = all[..] else { panic!("{all:?}") };
    assert_eq!(
        (u.text.as_str(), a.as_str(), b.as_str()),
        ("Add a second LED", "Done: `D2` is placed.", "Anything else?")
    );
    assert_eq!(chats.open_past(&past, None), key, "open already");

    // Other tools: the same session, what was said stays.
    chats.reconnect(key, mcp("http://b"));
    idle(&mut chats, key);
    assert_eq!(items(&chats, key).len(), 3);
    {
        let seen = fake.seen.lock().unwrap();
        assert_eq!((seen.loaded.len(), seen.resumed.len()), (1, 1));
        assert!(matches!(&seen.resumed[0].mcp_servers[..], [acp::McpServer::Http(s)] if s.url == "http://b"));
    }
    chats.close(key);
    until(&mut chats, "closed", |_| !fake.seen.lock().unwrap().closed.is_empty());
    assert!(chats.chats.is_empty());
}

#[test]
fn sessions_of_the_past_can_be_deleted() {
    let fake = Fake::default();
    let mut chats = connect(&fake);
    until(&mut chats, "the list", |c| !c.past.sessions.is_empty());
    chats.more_past();
    until(&mut chats, "the rest", |c| c.past.sessions.len() == 2);
    assert!(chats.can_delete());
    chats.delete_past("old2");
    until(&mut chats, "one less", |c| c.past.sessions.len() == 1);
    assert_eq!(chats.past.sessions[0].id, "old1");

    // One that is open and at work: refused, everything stays; then its chat closes.
    let past = chats.past.sessions[0].clone();
    let key = chats.open_past(&past, None);
    let other = chats.new_chat(None, Vec::new());
    idle(&mut chats, key);
    idle(&mut chats, other);
    *fake.locked.lock().unwrap() = true;
    chats.delete_past("old1");
    until(&mut chats, "an error", |c| c.past.error.is_some());
    assert!(chats.chat(key).is_some() && chats.past.sessions.len() == 1);
    *fake.locked.lock().unwrap() = false;
    say(&mut chats, key, "wait");
    chats.delete_past("old1");
    until(&mut chats, "the chat to close", |c| c.chat(key).is_none());
    assert!(chats.past.sessions.is_empty() && chats.past.error.is_none() && chats.chat(other).is_some());
    let seen = fake.seen.lock().unwrap();
    assert_eq!((seen.deleted.len(), seen.closed.len()), (2, 0));
}

#[test]
fn a_login_lets_failed_sessions_start() {
    let fake = Fake::default();
    *fake.locked.lock().unwrap() = true;
    let mut chats = connect(&fake);
    let key = chats.new_chat(None, Vec::new());
    say(&mut chats, key, "hello");
    until(&mut chats, "refused", |c| c.login.is_some());
    assert!(matches!(chats.chat(key).unwrap().state, ChatState::Failed(_)));
    assert_eq!(chats.chat(key).unwrap().draft, "hello", "back in the field");
    let login = chats.logins[0].id.clone();
    chats.log_in(&login);
    idle(&mut chats, key);
    assert_eq!(chats.login, None);
}

#[test]
fn a_missing_program_says_so() {
    let command = AgentCommand { command: "no-such-agent-program".into(), ..Default::default() };
    let mut chats = Chats::start(command, Path::new("/"), Arc::new(|| {}));
    let key = chats.new_chat(None, Vec::new());
    until(&mut chats, "failure", |c| matches!(c.state, LinkState::Failed(_)));
    let LinkState::Failed(e) = &chats.state else { unreachable!() };
    assert!(e.contains("no-such-agent-program") && e.contains("isn't installed"), "{e}");
    assert!(matches!(chats.chat(key).unwrap().state, ChatState::Failed(_)));
    assert!(!chats.can_send(key));
}

#[test]
fn attachments_go_with_the_message() {
    let image = Attachment::pasted(2, 1, vec![255; 8]).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("datasheet.pdf");
    std::fs::write(&path, "%PDF").unwrap();
    let file = Attachment::open(&path).unwrap();
    for blind in [false, true] {
        let fake = Fake::default();
        *fake.blind.lock().unwrap() = blind;
        let mut chats = connect(&fake);
        let key = chats.new_chat(None, Vec::new());
        idle(&mut chats, key);
        chats.chat_mut(key).unwrap().attachments = vec![image.clone(), file.clone()];
        say(&mut chats, key, "What is this?");
        assert!(chats.chat(key).unwrap().attachments.is_empty(), "sent");
        until(&mut chats, "an answer", |c| c.chat(key).unwrap().unread);
        let Item::User(m) = items(&chats, key)[0] else { panic!("no message") };
        assert_eq!((m.text.as_str(), m.attachments.len()), ("What is this?", 2));
        let noted = items(&chats, key).iter().any(|i| matches!(i, Item::Note { error: true, .. }));
        assert_eq!(noted, blind, "says that the image didn't go along");
        let blocks = fake.seen.lock().unwrap().blocks[0].clone();
        use acp::ContentBlock as B;
        match &blocks[..] {
            [B::Image(i), B::ResourceLink(l), B::Text(_)] if !blind => {
                assert_eq!((i.mime_type.as_str(), l.name.as_str()), ("image/png", "datasheet.pdf"));
            }
            [B::ResourceLink(_), B::Text(_)] if blind => {}
            other => panic!("{other:?}"),
        }
        // Nothing but an image.
        chats.chat_mut(key).unwrap().attachments = vec![image.clone()];
        chats.chat_mut(key).unwrap().unread = false;
        chats.send(key);
        if blind {
            assert_eq!(chats.chat(key).unwrap().state, ChatState::Idle, "nothing left to send");
        } else {
            until(&mut chats, "an answer", |c| c.chat(key).unwrap().unread);
            assert!(matches!(fake.seen.lock().unwrap().blocks[1][..], [B::Image(_)]));
        }
    }
}
