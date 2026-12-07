//! Modal question dialogs (in-app, using [`theme::dialog`]).
//!
//! Replacing `rfd::MessageDialog` avoids blocking the frame and avoids the `zenity`
//! dependency that `rfd`'s Linux portal backend relies on for message boxes (without
//! `zenity`, every confirmation silently returned `Cancel`, which prevented closing the
//! app whenever there were unsaved changes).

use crate::theme;

/// Which button the user chose in a [`Prompt`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Answer {
    /// First (primary) button: Save, Delete, This Window, …
    Primary,
    /// Optional second button: Don't Save, New Window.
    Secondary,
    /// Cancel, Esc, or a click outside.
    Cancel,
}

/// An open question dialog and its callback `T` (invoked with the chosen [`Answer`]).
pub struct Prompt<T> {
    title: String,
    description: String,
    primary: String,
    secondary: Option<String>,
    cancel: String,
    /// Whether bare Enter (when no button has keyboard focus) confirms `Primary`.
    default_primary: bool,
    /// True after the first frame (ignores a stray Enter from the action that opened it).
    shown: bool,
    on_answer: T,
}

impl<T> Prompt<T> {
    /// Asks `description`, with `ok` (e.g. "Delete") or Cancel.
    pub fn confirm(
        title: impl Into<String>,
        description: impl Into<String>,
        ok: impl Into<String>,
        on_answer: T,
    ) -> Self {
        Self {
            title: title.into(),
            description: description.into(),
            primary: ok.into(),
            secondary: None,
            cancel: "Cancel".into(),
            default_primary: false,
            shown: false,
            on_answer,
        }
    }

    /// Asks where to open the project `name`: `Primary` in this window, `Secondary` in a
    /// new one, `Cancel` keeps what's open.
    pub fn open_where(name: &str, on_answer: T) -> Self {
        Self {
            title: "Open project".into(),
            description: format!("Open \"{name}\" in this window or in a new one?"),
            primary: "This Window".into(),
            secondary: Some("New Window".into()),
            cancel: "Cancel".into(),
            default_primary: true,
            shown: false,
            on_answer,
        }
    }

    /// Asks whether to save unsaved changes: `Primary` saves, `Secondary` discards,
    /// `Cancel` keeps them open.
    pub fn save(description: impl Into<String>, on_answer: T) -> Self {
        Self {
            title: "Unsaved changes".into(),
            description: description.into(),
            primary: "Save".into(),
            secondary: Some("Don't Save".into()),
            cancel: "Cancel".into(),
            default_primary: true,
            shown: false,
            on_answer,
        }
    }

    /// Show the dialog. Returns `Some(answer)` once the user clicks a button or dismisses
    /// it, `None` while it stays open.
    pub fn ui(&mut self, ctx: &egui::Context) -> Option<Answer> {
        let mut answer = None;
        let modal = theme::dialog(ctx, egui::Id::unique("ask"), &self.title, 420.0, |ui| {
            ui.label(&self.description);
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if ui.button(&self.primary).clicked() {
                    answer = Some(Answer::Primary);
                }
                if let Some(secondary) = &self.secondary
                    && ui.button(secondary).clicked()
                {
                    answer = Some(Answer::Secondary);
                }
                if ui.button(&self.cancel).clicked() {
                    answer = Some(Answer::Cancel);
                }
            });
        });
        if answer.is_none()
            && self.shown
            && self.default_primary
            && ctx.memory(|m| m.focused().is_none())
            && ctx.input(|i| i.key_pressed(egui::Key::Enter))
        {
            answer = Some(Answer::Primary);
        }
        if answer.is_none() && modal.should_close() {
            answer = Some(Answer::Cancel);
        }
        self.shown = true;
        answer
    }

    /// Take the callback out of the prompt.
    pub fn into_callback(self) -> T {
        self.on_answer
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(ctx: &egui::Context, prompt: &mut Prompt<()>, input: egui::RawInput) -> Option<Answer> {
        let mut out = None;
        let mut output = ctx.run_ui(input, |ui| {
            out = prompt.ui(ui.ctx());
        });
        output.textures_delta.clear();
        out
    }

    fn key_input(key: egui::Key) -> egui::RawInput {
        egui::RawInput {
            events: vec![egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        }
    }

    #[test]
    fn save_prompt_answers_enter_after_first_frame_and_esc() {
        let ctx = egui::Context::default();
        let mut p = Prompt::save("Save changes to \"Demo\"?", ());
        // Enter on the opening frame is ignored.
        assert_eq!(run(&ctx, &mut p, key_input(egui::Key::Enter)), None);
        // Enter on a later frame confirms Save.
        assert_eq!(run(&ctx, &mut p, key_input(egui::Key::Enter)), Some(Answer::Primary));

        let mut p = Prompt::save("Save changes to \"Demo\"?", ());
        assert_eq!(run(&ctx, &mut p, egui::RawInput::default()), None);
        assert_eq!(run(&ctx, &mut p, key_input(egui::Key::Escape)), Some(Answer::Cancel));
    }

    #[test]
    fn destructive_confirm_ignores_bare_enter() {
        let ctx = egui::Context::default();
        let mut p = Prompt::confirm("Delete sheet", "Sheet is not empty.", "Delete", ());
        assert_eq!(run(&ctx, &mut p, egui::RawInput::default()), None);
        assert_eq!(run(&ctx, &mut p, key_input(egui::Key::Enter)), None);
        assert_eq!(run(&ctx, &mut p, key_input(egui::Key::Escape)), Some(Answer::Cancel));
    }
}
