# Agent chat (`chat`, `app/src/chat_ui.rs`)

Chats with AI agents (Claude, Codex, …) in the app, over the
[Agent Client Protocol](https://agentclientprotocol.com) (ACP). The agent edits the
project through the app's own MCP server ([session.md](session.md)), so its edits are
commands with undo like everyone's. User documentation: [docs/chat.md](../docs/chat.md).

## The crate

- **Protocol:** ACP version 1 with the Rust SDK (`agent-client-protocol`); version 2 is a
  preview. Desktop only (it runs processes).
- **`Chats`** is one agent's process and the sessions open on it (`Chat`, a tab each).
  The connection runs on a thread of its own with a plain `block_on` (the SDK needs no
  tokio). It sends `Event`s through a channel and calls `wake`; `poll` applies them on the
  GUI thread. Requests go out from the GUI thread (`request`), with a closure for the
  answer that runs in `poll`.
  - Gotcha: answers and updates have to stay in order (a prompt's answer ends the turn
    after its last chunk, a load's after its replay): requests use `prepare_request(…)
    .on_receiving_result`, which holds the SDK's dispatch loop, never `block_task`.
  - Gotcha: an agent may send updates of a new session before the answer with its id:
    `early` keeps them.
- **Sessions:** `session/new` in the project folder; `session/list` (other folders' left
  out: some agents ignore the filter); `session/load` replays the history,
  `session/resume` doesn't. `session/delete` (after a question: agents delete for good)
  closes an open chat only once the agent says it's gone. A session that only needs other tools or a restarted process
  is resumed, so what is shown stays (`reconnect`, `restart`). What an agent can't do
  (its capabilities) isn't offered.
- **Transcript** (`transcript.rs`): entries with an id and a revision (what's cached about
  an entry goes by them). Chunks grow the last entry of their kind and message; a plan
  changes in place within its turn; a permission belongs to its tool call. At a turn's end
  (`finish`) nothing runs or waits any more.
- **Attachments** (`attachment.rs`): images (PNG, JPEG, GIF, WebP, by content) go along as
  data, scaled to 2000 px and 3.5 MB (models refuse more); everything else, folders too, is
  a link the agent reads itself. An agent without images gets a link to an image's file;
  a pasted one has none, which a note says. Reading them is slow: off the frame.
- **Choices** (`choice.rs`): the session's config options, else its legacy modes. Model,
  effort and mode are found by category; the rest are "others". Remembered values are set
  one after the other, since what one offers can depend on another (the efforts on the
  model), and a waiting first message goes out after them.
- **Starting an agent** (`command.rs`): apps started from the Finder have a bare `PATH`,
  so the login shell is asked for its own (`$SHELL -l -i -c env`, parsed from `env`'s
  output: every shell prints that alike). Not when `TERM` is set: a terminal passes the
  `PATH` on, and an interactive shell would fight over it. On Windows `npx` is `npx.cmd`.
- **Ending:** dropping `Chats` closes the agent's stdin, then kills its process group.
  The process has to wait for that on exit (`wait_for_exits`).
- **Files and terminals** aren't offered to the agent (client capabilities): it has its
  own. Gotcha: it can edit the project's JSON files behind the app's back; the
  instructions tell it not to, nothing prevents it.
- **Tests** talk to a scripted agent in memory (`tests/all/fake.rs`), which is also a
  program to try the panel with: `cargo build -p chat --example fake_agent`, then an agent
  with that command.

## The panel

- **`ProjectChats`** (one per project, its windows share it) holds the running agents, a
  `Link` per agent, folder and command: other settings or another folder start a new one,
  and one without open chats ends. The project's lead window polls it once per frame
  (`chat_frame`); `revision` redraws the other windows. **`ChatView`** is what one window
  shows (the open tab, what is folded out, caches). The panel returns a `ChatAct` for what
  the app does (`app/chat.rs`).
- **The MCP server** is passed to each session with its token and a header with the
  project's id, so calls that name no project come to the chat's own one. When its address
  changes, idle sessions are resumed with the new one (`ProjectChats::poll`). With the
  server off a chat still works, under a banner to turn it on. The agent asks before it
  uses our tools like any others: nothing is allowed in advance.
- **Tool calls** of our server show as the tool's name and what the call is about ("get
  component: R1"): `own_tool` knows how each agent writes their titles, `mcp::summary`
  reads the arguments (a new tool gets a line there; a test checks that all are covered).
- **Choices are remembered** per agent (`ChatSettings::remember`), the model first.
- **Long chats:** an entry out of sight takes its cached height (by revision and width)
  instead of being laid out; its markdown is parsed once per revision.
- **Markdown** (`markdown.rs`): `pulldown-cmark` read into blocks, drawn with egui labels
  (selectable). Only web and mail links open; others (files) show their address.
- **Attachments** (`chat_attachments.rs`): `Loading` reads them in the background (no
  sending meanwhile), `Thumbs` has their textures. Gotcha: macOS doesn't tell where over
  the window a dragged file is, so a chat takes files dropped anywhere on it. A pasted
  image is egui's `PasteImage`, which the menu's Paste makes too (`clipboard::paste`).
- Gotcha: Enter sends when the field has egui's focus (`Memory::has_focus`).
  `Response::has_focus` also wants the window to have the system's, which windows driven by
  a `--script` often don't.
- **Trying it:** a click script in a run without agents hits "Add Claude", which downloads
  and starts the real one. Put the scripted agent into the throwaway `settings.json` first:
  `"chat": {"agent": "Claude", "agents": [{"name": "Claude", "command":
  "…/target/debug/examples/fake_agent"}]}`.

## Later

- "Add the selection to the chat"; several files at once from the file dialog.
- The agent's slash commands (`available_commands_update`).
- Messages while the agent works (queued, or steering it).
- Logging in from the app where the agent needs a terminal for it.
- Installing agents from the ACP registry.
- Agents' questions with forms (elicitation), notices, subagents.
- The browser build: agents are processes, so it would need one to connect to.
