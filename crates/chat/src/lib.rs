//! Chats with AI agents over the [Agent Client Protocol](https://agentclientprotocol.com)
//! (ACP, version 1), without a GUI.
//!
//! * [`command`]: how an agent is started (its command, found on the login shell's `PATH`).
//! * [`Chats`]: one agent's process and the sessions open on it. The connection runs on a
//!   thread of its own; [`Chats::poll`] applies what came in.
//! * [`transcript`]: what was said in a session, as entries to draw.
//! * [`attachment`]: images and files that go with a message.
//! * [`choice`]: the model, effort, mode and other choices a session offers.
//!
//! Nothing here knows about the app: it gives a session the MCP server to use
//! ([`McpEndpoint`]) and draws the transcripts.

pub mod attachment;
mod chats;
pub mod choice;
pub mod command;
pub mod time;
pub mod transcript;

pub use attachment::{Attachment, Message};
pub use chats::{Chat, ChatState, Chats, LinkState, McpEndpoint, PastSession, Wake, wait_for_exits};
pub use choice::{Choice, ChoiceKind, ChoiceValue};
pub use command::AgentCommand;
pub use transcript::{Entry, Item, Transcript};
