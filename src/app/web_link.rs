//! "Add link" popup (Ctrl+K) at the cursor: asks for text and URL, or for the URL only when
//! words are selected.

use super::widgets::fit_width;
use super::*;
use crate::live;
use eframe::egui::{self, Key, RichText};

/// State of the open popup.
pub(crate) struct WebLink {
    /// What was typed as the text (`None` = the selected words are linked).
    text: Option<String>,
    url: String,
    /// The editor's selection and the text in it: losing the keyboard collapses it.
    range: Option<egui::text::CCursorRange>,
    selected: String,
    /// Where it opened, right below the cursor.
    pos: egui::Pos2,
    focused: bool,
}

fn url_id() -> egui::Id {
    egui::Id::unique("notefy-web-link-url")
}

impl Notefy {
    pub(crate) fn open_web_link(&mut self, ctx: &egui::Context) {
        let (from, to) = self.cursor_bytes(ctx);
        let sel = self.buffer[from..to].trim();
        if live::link_at(&self.buffer, from)
            .is_some_and(|(_, span)| from < span.end && to > span.start)
        {
            self.flash("This is already a link");
        } else if !live::can_link(sel) {
            self.flash("Select words on one line, without [ or ]");
        } else {
            self.web_link = Some(WebLink {
                text: sel.is_empty().then(String::new),
                url: String::new(),
                range: egui::text_edit::TextEditState::load(ctx, editor::editor_id())
                    .and_then(|st| st.cursor.char_range()),
                selected: self.buffer[from..to].to_string(),
                pos: self.caret,
                focused: false,
            });
        }
    }

    pub(crate) fn web_link_popup(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.web_link.take() else {
            return;
        };
        let p = self.pal();
        let mut submit = false;
        let id = egui::Id::unique("notefy-web-link");
        let modal = egui::Modal::new(id)
            .area(
                egui::Area::new(id)
                    .kind(egui::UiKind::Modal)
                    .sense(egui::Sense::hover())
                    .order(egui::Order::Foreground)
                    .fixed_pos(d.pos + egui::vec2(0.0, 4.0))
                    .constrain(true),
            )
            .backdrop_color(egui::Color32::TRANSPARENT)
            .frame(
                egui::Frame::new()
                    .fill(p.panel)
                    .stroke(Stroke::new(1.0, p.border))
                    .corner_radius(6)
                    .inner_margin(Margin::same(10)),
            )
            .show(ctx, |ui| {
                ui.set_width(fit_width(ctx, 300.0));
                let mut field = |ui: &mut egui::Ui, name: &str, edit: egui::TextEdit<'_>| {
                    let label = ui.label(RichText::new(name).size(12.5).color(p.muted));
                    let r = ui
                        .add(edit.desired_width(f32::INFINITY))
                        .labelled_by(label.id);
                    if !std::mem::replace(&mut d.focused, true) {
                        r.request_focus();
                    }
                    submit |= r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                };
                if let Some(text) = &mut d.text {
                    field(ui, "Text", egui::TextEdit::singleline(text));
                    ui.add_space(4.0);
                }
                let url = egui::TextEdit::singleline(&mut d.url)
                    .id(url_id())
                    .hint_text("https://…");
                field(ui, "URL", url);
            });
        let close = modal.should_close();
        if close || submit {
            let id = editor::editor_id();
            let mut st = egui::text_edit::TextEditState::load(ctx, id).unwrap_or_default();
            st.cursor.set_char_range(d.range);
            st.store(ctx, id);
        }
        if close {
            return;
        }
        if submit {
            match live::web_url(&d.url) {
                Some(url) => {
                    let (from, to) = self.cursor_bytes(ctx);
                    if self.buffer[from..to] != d.selected {
                        // a web edit came in meanwhile
                        return self.flash("The note changed: select the words again");
                    }
                    return self.insert_web_link(ctx, d.text.as_deref(), &url);
                }
                None => ctx.memory_mut(|m| m.request_focus(url_id())),
            }
        }
        self.web_link = Some(d);
    }

    /// Link the selected words, or insert `text` (the URL itself if empty) as a link.
    fn insert_web_link(&mut self, ctx: &egui::Context, text: Option<&str>, url: &str) {
        let (from, to) = self.cursor_bytes(ctx);
        let sel = &self.buffer[from..to];
        let words = sel.trim();
        let start = sel.len() - sel.trim_start().len();
        let (before, after) = (&sel[..start], &sel[start + words.len()..]);
        let text = match text.unwrap_or(words).trim() {
            "" => url,
            t => t,
        };
        // brackets would end the link early
        let text = text.replace('[', "(").replace(']', ")");
        let link = format!("{before}[{text}]({url}){after}");
        self.insert_at_cursor(ctx, &link, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event as E, Modifiers, PointerButton, pos2, text::CCursor, vec2};

    #[test]
    fn ctrl_k_adds_links_that_open() {
        let dir = std::env::temp_dir().join(format!("notefy-weblink-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let note = dir.join("a.md");
        fs::write(&note, "é site\n").unwrap();
        let mut app = Notefy::with_vault(dir.clone());
        let ctx = egui::Context::default();
        crate::theme::install_fonts(&ctx);
        let run = |app: &mut Notefy, events: Vec<E>| {
            let size = vec2(800.0, 600.0);
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                app.shortcuts(ui.ctx());
                app.editor(ui);
                app.web_link_popup(ui.ctx());
            });
            out.textures_delta.clear(); // egui panics on unhandled ones
            out.platform_output
        };
        let key = |key, modifiers| E::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        };
        let press = |app: &mut Notefy, k, m| {
            run(app, vec![key(k, m)]);
            run(app, vec![]);
            run(app, vec![]);
        };
        let typed = |app: &mut Notefy, s: &str| {
            run(app, vec![E::Text(s.into())]);
        };
        let select = |app: &mut Notefy, a, b| {
            ctx.memory_mut(|m| m.request_focus(editor::editor_id()));
            let mut st =
                egui::text_edit::TextEditState::load(&ctx, editor::editor_id()).unwrap_or_default();
            let range = egui::text::CCursorRange::two(CCursor::new(a), CCursor::new(b));
            st.cursor.set_char_range(Some(range));
            st.store(&ctx, editor::editor_id());
            run(app, vec![]);
            run(app, vec![]);
        };
        let ctrl_k = |app: &mut Notefy| press(app, Key::K, Modifiers::COMMAND);
        let enter = |app: &mut Notefy| press(app, Key::Enter, Modifiers::NONE);
        app.open(note.clone());
        run(&mut app, vec![]);

        // selected words: URL only, the space selected with them stays outside
        select(&mut app, 1, 6);
        ctrl_k(&mut app);
        assert!(app.web_link.as_ref().is_some_and(|d| d.text.is_none()));
        enter(&mut app); // no URL yet: stays open
        assert!(app.web_link.is_some());
        typed(&mut app, "a.b");
        enter(&mut app);
        assert!(app.web_link.is_none());
        assert_eq!(app.buffer, "é [site](https://a.b)\n");

        // inside a link, or with brackets selected: nothing to add
        for (a, b) in [(4, 6), (0, 5)] {
            select(&mut app, a, b);
            ctrl_k(&mut app);
            assert!(app.web_link.is_none());
        }

        // nothing selected: text and URL
        select(&mut app, 0, 0);
        ctrl_k(&mut app);
        typed(&mut app, "x");
        press(&mut app, Key::Tab, Modifiers::NONE);
        typed(&mut app, "http://c.d");
        enter(&mut app);
        let linked = "[x](http://c.d)é [site](https://a.b)\n";
        assert_eq!(app.buffer, linked);

        // Esc changes nothing; reading mode and another note have no popup
        select(&mut app, 0, 0);
        ctrl_k(&mut app);
        press(&mut app, Key::Escape, Modifiers::NONE);
        assert!(app.web_link.is_none());
        ctrl_k(&mut app);
        assert!(app.web_link.is_some());
        app.load(Some(note.clone()));
        assert!(app.web_link.is_none());
        app.toggle_reading();
        ctrl_k(&mut app);
        assert!(app.web_link.is_none());
        assert_eq!(app.buffer, linked);

        // a plain click opens it in the pane (here: goes to the tab that has it)
        app.pdfs = ["http://c.d/", "http://e.f"]
            .map(|u| pdf_pane::Pane::Web(web_pane::WebPane::offline(u)))
            .into();
        app.pdf_at = 1;
        let pos = (60..300)
            .step_by(4)
            .map(|y| pos2(44.0, y as f32))
            .find(|&at| {
                run(&mut app, vec![E::PointerMoved(at)]).cursor_icon
                    == egui::CursorIcon::PointingHand
            })
            .unwrap()
            + vec2(0.0, 8.0);
        run(&mut app, vec![E::PointerMoved(pos)]);
        for pressed in [true, false] {
            let button = E::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            run(&mut app, vec![button]);
        }
        assert_eq!((app.pdfs.len(), app.pdf_at), (2, 0));
        app.dirty = false;
        fs::remove_dir_all(&dir).unwrap();
    }
}
