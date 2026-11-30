//! Find bar (Alt+Space / Ctrl+F): search for a word in the open note. The editor highlights
//! `find` and scrolls to match `find_at`.

use super::widgets::icon_button;
use super::*;
use crate::{icon, vault::find_all};
use eframe::egui::{self, Key, RichText};

fn bar_id() -> egui::Id {
    egui::Id::unique("notefy-find")
}

impl Notefy {
    /// Show the bar with its text selected, starting from the selected words if there are any.
    pub(crate) fn open_find(&mut self, ctx: &egui::Context) {
        if self.current.is_none() || self.graph.is_some() {
            return;
        }
        let (from, to) = self.cursor_bytes(ctx);
        let sel = self.buffer.get(from..to).unwrap_or("").trim();
        if !sel.is_empty() && !sel.contains('\n') {
            self.find = Some(sel.to_string());
            self.find_at = find_all(&self.buffer[..from], sel).len();
            self.find_scroll = true;
        }
        self.find_bar = true;
        let n = self.find.as_deref().unwrap_or("").chars().count();
        let mut st = egui::text_edit::TextEditState::load(ctx, bar_id()).unwrap_or_default();
        st.cursor.set_char_range(Some(egui::text::CCursorRange::two(
            egui::text::CCursor::new(0),
            egui::text::CCursor::new(n),
        )));
        st.store(ctx, bar_id());
        ctx.memory_mut(|m| m.request_focus(bar_id()));
    }

    /// Go to the next (or previous) of `n` matches, wrapping around.
    fn find_step(&mut self, n: usize, back: bool) {
        if n > 0 {
            self.find_at = (self.find_at.min(n - 1) + if back { n - 1 } else { 1 }) % n;
            self.find_scroll = true;
        }
    }

    pub(crate) fn find_bar(&mut self, ui: &mut egui::Ui) {
        let p = self.pal();
        // Enter would drop focus: take it before the text box sees it
        let (mut back, mut next) = (false, false);
        if ui.memory(|m| m.has_focus(bar_id())) {
            (back, next) = ui.input_mut(|i| {
                (
                    i.consume_key(egui::Modifiers::SHIFT, Key::Enter),
                    i.consume_key(egui::Modifiers::NONE, Key::Enter),
                )
            });
        }
        let mut query = self.find.clone().unwrap_or_default();
        let n = find_all(&self.buffer, &query).len();
        let mut close = false;
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.label(RichText::new(icon::SEARCH).color(p.muted));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                close = icon_button(ui, icon::CLOSE, "Close (Esc)", false).clicked();
                ui.add_enabled_ui(n > 0, |ui| {
                    next |= icon_button(ui, icon::CHEVRON_DOWN, "Next (Enter)", false).clicked();
                    back |= icon_button(ui, icon::CHEVRON_UP, "Previous (Shift+Enter)", false)
                        .clicked();
                });
                let count = match n {
                    0 if query.trim().is_empty() => String::new(),
                    0 => "Not found".into(),
                    _ => format!("{}/{n}", self.find_at.min(n - 1) + 1),
                };
                ui.label(RichText::new(count).size(12.5).color(p.muted));
                let r = ui.add(
                    egui::TextEdit::singleline(&mut query)
                        .id(bar_id())
                        .hint_text(RichText::new("Find in this note…").color(p.muted))
                        .frame(egui::Frame::NONE)
                        .desired_width(f32::INFINITY),
                );
                if r.changed() {
                    self.find = Some(query);
                    self.find_at = 0;
                    self.find_scroll = true;
                }
            });
        });
        if back || next {
            self.find_step(n, back);
        }
        if close {
            self.close_find();
        }
    }

    /// Hide the bar and the highlights.
    pub(crate) fn close_find(&mut self) {
        self.find = None;
        self.find_at = 0;
        self.find_bar = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_starts_at_selection_and_wraps() {
        let dir = std::env::temp_dir().join(format!("notefy-find-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut app = Notefy::with_vault(dir.clone());
        let ctx = egui::Context::default();
        app.buffer = "é cat dog Cat\ncat".into();
        let mut st = egui::text_edit::TextEditState::default();
        st.cursor.set_char_range(Some(egui::text::CCursorRange::two(
            egui::text::CCursor::new(10),
            egui::text::CCursor::new(13),
        )));
        st.store(&ctx, editor::editor_id());
        app.open_find(&ctx);
        assert_eq!((app.find.as_deref(), app.find_at), (Some("Cat"), 1)); // the selected one
        app.find_step(3, false);
        assert_eq!(app.find_at, 2);
        app.find_step(3, false);
        assert_eq!(app.find_at, 0);
        app.find_step(3, true);
        assert_eq!(app.find_at, 2);
        app.find_step(0, true); // nothing found: no panic
        app.load(None);
        assert!(app.find.is_none() && !app.find_bar);
        let _ = fs::remove_dir_all(&dir);
    }
}
