//! Text selected with the mouse in a panel's labels (a chat, a message). egui's labels never
//! take the keyboard, so the keymap asks here whether ⌘C is about such a text.

use egui::text_selection::LabelSelectionState;
use egui::{PointerButton, ViewportIdSet};

/// Windows whose last press selected text. egui's own state doesn't do: a plain click on a
/// label is a selection too (an empty one, of which it copies the whole label), and it
/// reports new ones only when there was none before.
#[derive(Default)]
struct Selected(ViewportIdSet);

impl egui::Plugin for Selected {
    fn debug_name(&self) -> &'static str {
        "selected text"
    }

    // After egui's own plugin, which ends the selection on a press elsewhere.
    fn on_end_pass(&mut self, ui: &mut egui::Ui) {
        let id = ui.ctx().viewport_id();
        let (pressed, selects) = ui.input(|i| {
            let (p, shift) = (&i.pointer, i.modifiers.shift);
            let clicks =
                p.button_double_clicked(PointerButton::Primary) || p.button_triple_clicked(PointerButton::Primary);
            // By distance: for egui, a long press is a drag too.
            let dragged = p.press_origin().zip(p.latest_pos()).is_some_and(|(a, b)| a.distance(b) > 2.0);
            (p.any_pressed() && !shift, dragged || clicks || (p.any_pressed() && shift))
        });
        if pressed {
            self.0.remove(&id);
        }
        if selects && has_selection(ui.ctx()) {
            self.0.insert(id);
        }
    }
}

fn has_selection(ctx: &egui::Context) -> bool {
    ctx.plugin::<LabelSelectionState>().lock().has_selection()
}

/// Call once, at the start.
pub fn install(ctx: &egui::Context) {
    ctx.add_plugin(Selected::default());
}

/// Whether text of a label is selected in the current window (until a press elsewhere).
pub fn any(ctx: &egui::Context) -> bool {
    let id = ctx.viewport_id();
    ctx.plugin_opt::<Selected>().is_some_and(|s| s.lock().0.contains(&id)) && has_selection(ctx)
}

/// Something else is selected now.
pub fn clear(ctx: &egui::Context) {
    ctx.plugin::<LabelSelectionState>().lock().clear_selection();
}

#[cfg(test)]
mod tests {
    use egui::{Event, Key, Modifiers, PointerButton, Pos2, pos2};

    use crate::keymap::{Action, Context, Keymap};

    /// A window with a label at the top; the keymap sees the keys first, as in the app.
    struct Window {
        ctx: egui::Context,
        time: f64,
        time_step: f64,
    }

    impl Window {
        /// The actions triggered and the text copied.
        fn frame(&mut self, events: Vec<Event>) -> (Vec<Action>, Option<String>) {
            self.time += self.time_step;
            let screen_rect = Some(egui::Rect::from_min_size(Pos2::ZERO, egui::vec2(400.0, 300.0)));
            let input = egui::RawInput { time: Some(self.time), screen_rect, events, ..Default::default() };
            let mut actions = Vec::new();
            let mut out = self.ctx.run_ui(input, |ui| {
                actions.extend(Keymap::default().triggered(ui.ctx(), Context::Schematic));
                ui.label("Some text of the agent");
            });
            out.textures_delta.clear();
            let copied = out.platform_output.commands.into_iter().find_map(|c| match c {
                egui::OutputCommand::CopyText(t) => Some(t),
                _ => None,
            });
            (actions, copied)
        }

        fn button(&mut self, pos: Pos2, pressed: bool) {
            let modifiers = Modifiers::NONE;
            let button = Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers };
            self.frame(vec![Event::PointerMoved(pos), button]);
        }

        fn drag(&mut self, from: Pos2, to: Pos2) {
            self.frame(vec![Event::PointerMoved(from)]);
            self.button(from, true);
            self.frame(vec![Event::PointerMoved(to)]);
            self.button(to, false);
            self.frame(vec![]);
        }
    }

    #[test]
    fn copy_takes_the_selected_text_else_the_canvas_selection() {
        let ctx = egui::Context::default();
        super::install(&ctx);
        let mut w = Window { ctx, time: 0.0, time_step: 1.0 };
        w.frame(vec![]);
        w.frame(vec![]);
        let copy = || vec![Event::Copy];
        assert_eq!(w.frame(copy()), (vec![Action::Copy], None));

        let (start, end) = (pos2(9.0, 15.0), pos2(390.0, 15.0));
        let mid = pos2(40.0, 15.0);
        w.drag(start, mid);
        let (actions, text) = w.frame(copy());
        assert_eq!(actions, []);
        let text = text.unwrap();
        assert!(!text.is_empty() && "Some text of the agent".contains(&text), "{text}");
        // Cut leaves the canvas selection alone as well.
        assert_eq!(w.frame(vec![Event::Cut]).0, []);
        // Another text right after the first.
        w.drag(mid, end);
        let (actions, second) = w.frame(copy());
        assert_eq!(actions, []);
        assert!(second.is_some_and(|s| s != text && s.ends_with("agent")));
        // Other keys aren't about the text.
        let key = |key| {
            let modifiers = Modifiers::COMMAND;
            vec![Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }]
        };
        assert_eq!(w.frame(key(Key::Z)).0, [Action::Undo]);
        assert!(w.frame(copy()).1.is_some());

        // A click on the text selects nothing, whatever was before; a double-click a word.
        w.drag(mid, mid);
        assert_eq!(w.frame(copy()), (vec![Action::Copy], None));
        w.time_step = 0.05;
        w.drag(mid, mid);
        w.drag(mid, mid);
        w.time_step = 1.0;
        assert_eq!(w.frame(copy()), (vec![], Some("text".into())));
        // A press elsewhere ends the selection, selecting all on the canvas too.
        w.drag(start, mid);
        let below = pos2(200.0, 200.0);
        w.drag(below, below);
        assert_eq!(w.frame(copy()), (vec![Action::Copy], None));
        w.drag(start, mid);
        assert_eq!(w.frame(key(Key::A)).0, [Action::SelectAll]);
        assert_eq!(w.frame(copy()), (vec![Action::Copy], None));
    }
}
