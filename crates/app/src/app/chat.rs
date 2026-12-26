//! The window's side of the Chat panel ([`crate::chat_ui`]): the MCP server its agents
//! use, what the panel asks the app to do.

use ::chat::McpEndpoint;

use super::*;
use crate::chat_ui::{Attention, ChatAct, Env, MCP_NAME};

impl WindowCtx<'_> {
    /// The app's MCP server as this project's chats get it: calls that name no project
    /// come to this one, whichever window has the keyboard.
    fn chat_mcp(&self) -> Option<McpEndpoint> {
        Some(McpEndpoint {
            name: MCP_NAME.into(),
            url: self.app.agent.url()?,
            headers: vec![(mcp::PROJECT_HEADER.into(), self.proj.id.to_string())],
        })
    }

    /// Once per frame, in the project's lead window: take in what the agents sent.
    pub(super) fn chat_frame(&mut self) {
        if self.lead() {
            let mcp = self.chat_mcp();
            self.proj.chat.poll(self.win.id, mcp.as_ref());
        }
    }

    /// The Chat panel.
    pub(super) fn chat_panel_ui(&mut self, ui: &mut egui::Ui) {
        let env = Env {
            folder: self.doc().path.as_deref().and_then(|p| model::fs::canonicalize(p).ok()),
            mcp: self.chat_mcp(),
            settings: &self.app.settings.chat,
        };
        if let Some(act) = self.win.chat.ui(ui, &mut self.proj.chat, &env) {
            self.chat_act(act, ui.ctx());
        }
    }

    pub(super) fn chat_badge(&self) -> Option<Badge> {
        self.proj.chat.attention().map(|a| match a {
            Attention::Question => Badge::Dot(theme::warn(), "an agent asks for permission"),
            Attention::Unread => Badge::Dot(theme::success(), "a new answer"),
        })
    }

    fn chat_act(&mut self, act: ChatAct, ctx: &egui::Context) {
        let settings = &mut self.app.settings.chat;
        match act {
            ChatAct::SaveProject => return self.run_action(Action::Save),
            ChatAct::OpenSettings => return self.show_settings(Some(SettingsPage::Agent)),
            ChatAct::TurnOnAccess => {
                if !self.app.agent.is_running() {
                    self.run_menu_cmd(ctx, Cmd::ToggleAgent);
                }
                if let Some(e) = self.app.agent.error.clone() {
                    self.set_status(format!("The MCP server didn't start: {e}"));
                }
                return;
            }
            ChatAct::PickAttachment(tab) => {
                let dialog = crate::file_dialog::FileDialog::new().set_title("Attach an image or a file");
                self.show_file_dialog(dialog, Kind::PickFile, Chosen::ChatAttachment(tab));
                return;
            }
            ChatAct::DeleteSession { link, id, title, open } => {
                let mut question = format!("Delete the session \"{title}\"? This can't be undone.");
                if open {
                    question += " It is open: its tab closes too.";
                }
                self.ask_confirm("Delete session", question, "Delete", move |a| a.proj.chat.delete_session(link, &id));
                return;
            }
            ChatAct::AddAgent(a) => settings.add(a),
            ChatAct::PickAgent(name) => settings.agent = name,
            ChatAct::Remember { agent, id, value, first } => settings.remember(&agent, &id, &value, first),
        }
        self.save_settings();
    }
}
