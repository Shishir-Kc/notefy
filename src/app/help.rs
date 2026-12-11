//! Help (shortcuts and the user's keybinds, documentation of every math expression) and the "Insert math expression" search.

use super::widgets::{fit_width, truncated};
use super::*;
use crate::{
    icon,
    keybinds::{self, Keybinds},
    live,
    math::{Formula, Math},
    math_ref::{self, SECTIONS},
};
use eframe::egui::{self, Color32, FontId, Key, RichText};

/// Height of one expression row.
const ROW: f32 = 58.0;

/// Help's shortcuts page: groups of (keys, what they do), after the user's keybinds.
const SHORTCUTS: &[(&str, &[(&str, &str)])] = &[
    (
        "Search",
        &[
            ("Enter / Shift+Enter", "Find: next / previous match"),
            ("↑ / ↓", "Search lists: choose"),
            ("Enter", "Search lists: open or insert"),
            ("Esc", "Close the search, popup or dialog"),
        ],
    ),
    (
        "Tabs and history",
        &[
            (
                "Alt+1 … Alt+9",
                "Go to that tab (of the PDFs with the mouse on them)",
            ),
            ("Middle-click a tab", "Close it"),
            ("Drag a tab", "Move it to another place"),
            ("Ctrl+scroll over a PDF", "Zoom it"),
            ("Right-drag a PDF", "Move it"),
            ("Drag over a PDF, Ctrl+C", "Select and copy its text"),
            ("Ctrl+click or middle-click a note", "Open it in a new tab"),
            ("Drag a note onto +", "Open it in a new tab"),
        ],
    ),
    (
        "Writing",
        &[
            ("Ctrl+Z", "Undo"),
            ("Ctrl+Shift+Z / Ctrl+Y", "Redo"),
            ("Ctrl+C / Ctrl+X / Ctrl+V", "Copy / cut / paste"),
            ("Ctrl+A", "Select all"),
            ("Shift+arrows", "Select"),
            ("Ctrl+← / Ctrl+→", "One word left / right"),
            ("Home / End", "Start / end of the line"),
            ("Ctrl+Home / Ctrl+End", "Start / end of the note"),
            ("Ctrl+Backspace / Ctrl+Delete", "Delete a word"),
            ("Ctrl+U", "Delete to the start of the line"),
            ("Esc", "Leave the text (click it to type again)"),
        ],
    ),
    (
        "Links and title",
        &[
            ("[[", "Suggest notes and PDFs to link"),
            ("{", "Suggest tasks to refer to"),
            ("↑ / ↓, Enter or Tab", "Suggestions: choose, insert"),
            ("Click a link", "Open the note in a new tab"),
            ("Ctrl+click a [[link]]", "Preview the note"),
            ("Click a web link", "Open the website beside the note"),
            ("Ctrl+click a web link", "Open it in your browser"),
            (
                "Enter / Esc in the title",
                "Rename the note / keep the name",
            ),
        ],
    ),
    (
        "View",
        &[
            ("Ctrl++ / Ctrl+-", "Zoom in / out"),
            ("Ctrl+0", "Normal size"),
            ("Scroll / drag in the graph", "Zoom / move"),
            ("Ctrl+V on the TO-DO board", "Add the copied lines as tasks"),
            ("Drag a task", "Move it to another column"),
            (
                "← / →, Delete on a clicked task",
                "Move it to another column / delete it",
            ),
        ],
    ),
];

/// Pages of Help: the shortcuts, then each math section.
fn page_title(page: usize) -> &'static str {
    match page.checked_sub(1) {
        None => "Shortcuts",
        Some(i) => SECTIONS[i].title,
    }
}

fn shortcuts_page(ui: &mut egui::Ui, kb: &mut Keybinds) {
    let p = &crate::theme::DARK;
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.label(RichText::new("Your keybinds").strong().color(p.link));
        ui.label(RichText::new("click one, then press the new keys").color(p.muted));
    });
    ui.add_space(2.0);
    for (a, (_, what, ..)) in keybinds::ACTIONS.iter().enumerate() {
        ui.horizontal(|ui| {
            let w = ui.available_width();
            let text = if kb.recording == Some(a) {
                "Press keys… (Esc: cancel)".to_string()
            } else {
                keybinds::format(kb.keys[a])
            };
            ui.allocate_ui_with_layout(
                egui::vec2((w - 8.0) * 0.45, 22.0),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    ui.set_min_width(ui.available_width());
                    if ui.selectable_label(kb.recording == Some(a), text).clicked() {
                        kb.recording = Some(a);
                    }
                    if !kb.is_default(a) && ui.small_button("Reset").clicked() {
                        kb.reset(a);
                    }
                },
            );
            ui.label(RichText::new(*what).color(p.muted));
        });
    }
    for (group, keys) in SHORTCUTS {
        ui.add_space(6.0);
        ui.label(RichText::new(*group).strong().color(p.link));
        ui.add_space(2.0);
        for (key, what) in *keys {
            ui.horizontal(|ui| {
                let w = ui.available_width();
                for (text, color, share) in [(key, p.text, 0.45), (what, p.muted, 0.55)] {
                    ui.allocate_ui_with_layout(
                        egui::vec2((w - 8.0) * share, 22.0),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            ui.set_min_width(ui.available_width());
                            ui.add(egui::Label::new(RichText::new(*text).color(color)).wrap());
                        },
                    );
                }
            });
        }
    }
}

/// Open "Insert math expression" popup.
#[derive(Default)]
pub(crate) struct MathPicker {
    query: String,
    /// Query `results` were computed for.
    last_query: Option<String>,
    /// LaTeX and description.
    results: Vec<(String, &'static str)>,
    sel: usize,
    focused: bool,
}

impl Notefy {
    /// Help modal; `self.help` is the shown page (see `page_title`).
    pub(crate) fn help_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut shown) = self.help else { return };
        self.record_keybind(ctx);
        let p = self.pal();
        let math = self.live_theme(ctx).math;
        let (mut close, mut guide) = (false, false);
        let modal = egui::Modal::new(egui::Id::unique("notefy-help-modal"))
            // from the top: centring would use last frame's size
            .area(
                egui::Modal::default_area(egui::Id::unique("notefy-help-area"))
                    .anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, 40.0)),
            )
            .backdrop_color(Color32::from_black_alpha(110))
            .frame(
                egui::Frame::new()
                    .fill(p.panel)
                    .stroke(Stroke::new(1.0, p.border))
                    .corner_radius(8)
                    .inner_margin(Margin::same(20)),
            )
            .show(ctx, |ui| {
                let w = fit_width(ctx, 860.0);
                let h = (ctx.content_rect().height() - 180.0).clamp(160.0, 640.0);
                ui.set_width(w);
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("{}  Help", icon::HELP))
                            .size(16.0)
                            .strong(),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        close = ui.button("Close").clicked();
                        guide = ui.button("Show the guide").clicked();
                    });
                });
                ui.add_space(10.0);
                let wide = w > 560.0;
                if !wide {
                    egui::ComboBox::from_id_salt("help-section")
                        .selected_text(page_title(shown))
                        .width(w)
                        .show_ui(ui, |ui| {
                            for i in 0..=SECTIONS.len() {
                                if i == 1 {
                                    ui.label(RichText::new("Math Expression").color(p.link));
                                }
                                ui.selectable_value(&mut shown, i, page_title(i));
                            }
                        });
                }
                ui.horizontal_top(|ui| {
                    if wide {
                        ui.vertical(|ui| {
                            ui.set_width(210.0);
                            egui::ScrollArea::vertical()
                                .id_salt("help-nav")
                                .max_height(h)
                                .min_scrolled_height(h)
                                .show(ui, |ui| {
                                    ui.selectable_value(&mut shown, 0, page_title(0));
                                    egui::CollapsingHeader::new(
                                        RichText::new("Math Expression").strong().color(p.link),
                                    )
                                    .show(ui, |ui| {
                                        for i in 1..=SECTIONS.len() {
                                            ui.selectable_value(&mut shown, i, page_title(i));
                                        }
                                    });
                                });
                        });
                        ui.add_space(8.0);
                    }
                    ui.vertical(|ui| {
                        ui.label(RichText::new(page_title(shown)).size(18.0).strong());
                        let Some(i) = shown.checked_sub(1) else {
                            let h = (h - 40.0).max(ROW);
                            egui::ScrollArea::vertical()
                                .id_salt("help-shortcuts")
                                .max_height(h)
                                .min_scrolled_height(h)
                                .auto_shrink(false)
                                .show(ui, |ui| shortcuts_page(ui, &mut self.keybinds));
                            return;
                        };
                        let s = &SECTIONS[i];
                        ui.label(RichText::new(s.intro).size(13.0).color(p.muted));
                        ui.add_space(8.0);
                        let h = (h - 60.0).max(ROW);
                        ui.spacing_mut().item_spacing.y = 0.0;
                        egui::ScrollArea::vertical()
                            .id_salt(("help", shown)) // each section scrolls on its own
                            .max_height(h)
                            .min_scrolled_height(h)
                            .auto_shrink(false)
                            .show_rows(ui, ROW, s.entries.len(), |ui, rows| {
                                for e in &s.entries[rows] {
                                    let (md, _) = math_ref::markdown(e.tex);
                                    math_row(ui, &math, (e.tex, &md, e.desc), false);
                                }
                            });
                    });
                });
            });
        close |= modal.should_close() || guide;
        self.guide_due |= guide;
        self.help = (!close).then_some(shown);
    }

    /// Takes the keys pressed for the keybind being recorded, before Help sees them
    /// (Esc cancels instead of closing Help).
    fn record_keybind(&mut self, ctx: &egui::Context) {
        let Some(a) = self.keybinds.recording else {
            return;
        };
        let pressed = ctx.input_mut(|i| {
            let at = i
                .events
                .iter()
                .position(|e| matches!(e, egui::Event::Key { pressed: true, .. }))?;
            let egui::Event::Key { key, modifiers, .. } = i.events.remove(at) else {
                unreachable!()
            };
            // its typed text (Alt+digits, Shift+letters) goes nowhere
            i.events.retain(|e| !matches!(e, egui::Event::Text(_)));
            Some(keybinds::pressed_shortcut(key, modifiers))
        });
        let Some(s) = pressed else { return };
        if s.logical_key == Key::Escape {
            self.keybinds.recording = None;
        } else if keybinds::usable(s) {
            self.keybinds.set(a, s);
            self.keybinds.recording = None;
        } else {
            self.flash("A keybind needs Ctrl or Alt (or an F key)");
        }
    }

    /// Searchable list of expressions; Enter or a click inserts one into the note.
    pub(crate) fn math_picker(&mut self, ctx: &egui::Context) {
        let Some(mut mp) = self.math_picker.take() else {
            return;
        };
        let p = self.pal();
        let math = self.live_theme(ctx).math;
        let mut jump = false; // scroll to the selected row
        if mp.last_query.as_ref() != Some(&mp.query) {
            mp.results = math_ref::search(mp.query.trim())
                .into_iter()
                .map(|e| (e.tex.to_string(), e.desc))
                .collect();
            // an expression typed in full goes first
            if let Some(tex) = math_ref::typed(&mp.query)
                && !mp.results.iter().any(|r| r.0.starts_with(tex))
                && math.get(tex, true).is_some()
            {
                mp.results.insert(0, (tex.to_string(), "insert as typed"));
            } else if let Some(i) = mp.results.iter().position(|r| r.0 == mp.query.trim()) {
                let exact = mp.results.remove(i);
                mp.results.insert(0, exact);
            }
            mp.last_query = Some(mp.query.clone());
            mp.sel = 0;
            jump = true;
        }
        // before the text box sees them
        let (up, down, enter, esc) = ctx.input_mut(|i| {
            (
                i.consume_key(egui::Modifiers::NONE, Key::ArrowUp),
                i.consume_key(egui::Modifiers::NONE, Key::ArrowDown),
                i.consume_key(egui::Modifiers::NONE, Key::Enter),
                i.consume_key(egui::Modifiers::NONE, Key::Escape),
            )
        });
        let n = mp.results.len();
        if n > 0 && (up || down) {
            mp.sel = (mp.sel + if down { 1 } else { n - 1 }) % n;
            jump = true;
        }
        let mut chosen = enter.then_some(mp.sel);
        let modal = egui::Modal::new(egui::Id::unique("notefy-math-modal"))
            .area(
                egui::Modal::default_area(egui::Id::unique("notefy-math-area"))
                    .anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, 90.0)),
            )
            .backdrop_color(Color32::from_black_alpha(110))
            .frame(
                egui::Frame::new()
                    .fill(p.bg)
                    .stroke(Stroke::new(2.0, p.text))
                    .corner_radius(0)
                    .inner_margin(Margin::same(18)),
            )
            .show(ctx, |ui| {
                ui.set_width(fit_width(ctx, 560.0));
                ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
                let r = ui.add(
                    egui::TextEdit::singleline(&mut mp.query)
                        .hint_text(
                            RichText::new("Search math, or type LaTeX like x^2…").color(p.muted),
                        )
                        .frame(egui::Frame::NONE)
                        .margin(Margin::symmetric(2, 4))
                        .font(FontId::proportional(15.0))
                        .text_color(p.text)
                        .desired_width(f32::INFINITY),
                );
                if !std::mem::replace(&mut mp.focused, true) {
                    r.request_focus();
                }
                ui.add_space(12.0);
                if n == 0 {
                    ui.label(
                        RichText::new("No matching expression")
                            .size(13.0)
                            .color(p.muted),
                    );
                    return;
                }
                // explicit height, see `search_popup`
                let h = (n as f32 * ROW)
                    .min(ROW * 8.0)
                    .min((ctx.content_rect().height() - 190.0).max(ROW));
                egui::ScrollArea::vertical()
                    .max_height(h)
                    .min_scrolled_height(h)
                    .auto_shrink(false)
                    .show_rows(ui, ROW, n, |ui, rows| {
                        if jump {
                            let top =
                                ui.max_rect().top() + (mp.sel as f32 - rows.start as f32) * ROW;
                            let x = ui.max_rect().x_range();
                            ui.scroll_to_rect(
                                egui::Rect::from_x_y_ranges(x, top..=top + ROW),
                                None,
                            );
                        }
                        for i in rows {
                            let (tex, desc) = &mp.results[i];
                            let r = math_row(ui, &math, (tex, tex, desc), i == mp.sel);
                            if r.hovered() && ui.input(|i| i.pointer.delta() != egui::Vec2::ZERO) {
                                mp.sel = i;
                            }
                            if r.clicked() {
                                chosen = Some(i);
                            }
                        }
                    });
            });
        if let Some((tex, _)) = chosen.and_then(|i| mp.results.get(i)) {
            self.insert_math(ctx, tex);
        } else if !esc && !modal.should_close() {
            self.math_picker = Some(mp);
        }
    }

    /// Insert `tex` at the cursor: bare inside a formula, else as a formula of its own.
    fn insert_math(&mut self, ctx: &egui::Context, tex: &str) {
        if self.reading() || self.current.is_none() {
            return;
        }
        let (from, to) = self.cursor_bytes(ctx);
        let (text, block) = if live::in_math(&self.buffer, from) {
            // `\pi` next to a letter would read as another command
            let letter = |c: Option<char>| c.is_some_and(char::is_alphabetic);
            let before = letter(self.buffer[..from].chars().last()) && letter(tex.chars().next());
            let after = letter(self.buffer[to..].chars().next()) && letter(tex.chars().last());
            let space = |on| if on { " " } else { "" };
            (format!("{}{tex}{}", space(before), space(after)), false)
        } else {
            math_ref::markdown(tex)
        };
        self.insert_at_cursor(ctx, &text, block);
    }
}

/// One expression: typeset on the left, its `code` over its description on the right.
fn math_row(
    ui: &mut egui::Ui,
    math: &Math,
    (tex, code, desc): (&str, &str, &str),
    active: bool,
) -> egui::Response {
    let p = &crate::theme::DARK;
    let size = egui::vec2(ui.available_width(), ROW);
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
    resp.widget_info(|| {
        let label = format!("{desc}: {tex}");
        egui::WidgetInfo::selected(egui::Role::Button, true, active, label)
    });
    if active {
        ui.painter().rect_filled(rect, 0.0, p.surface);
    }
    let split = rect.left() + rect.width() * 0.36;
    if let Some(f) = math.get(tex, true) {
        let room = egui::Rect::from_min_max(rect.min, egui::pos2(split, rect.bottom()));
        paint_fitted(ui, &f, room.shrink2(egui::vec2(10.0, 5.0)));
    }
    let x = split + 10.0;
    let w = rect.right() - x - 8.0;
    let one_line = code.replace('\n', " ");
    let g = truncated(ui, &one_line, 13.5, p.link, w);
    ui.painter()
        .galley(egui::pos2(x, rect.center().y - g.size().y), g, p.link);
    let g = truncated(ui, desc, 12.0, p.muted, w);
    ui.painter()
        .galley(egui::pos2(x, rect.center().y + 2.0), g, p.muted);
    resp.on_hover_text(code)
}

/// Draw `f` centred in `room`, shrunk if it doesn't fit.
fn paint_fitted(ui: &egui::Ui, f: &Formula, room: egui::Rect) {
    let full = f.size * 18.0;
    let k = (room.width() / full.x).min(room.height() / full.y).min(1.0);
    ui.painter().image(
        f.texture.id(),
        egui::Rect::from_center_size(room.center(), full * k),
        egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
        crate::theme::DARK.text,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inserts_formulas_at_cursor() {
        let dir = std::env::temp_dir().join(format!("notefy-math-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut app = Notefy::with_vault(dir.clone());
        let ctx = egui::Context::default();
        let mut insert = |text: &str, at: usize, tex: &str| {
            app.buffer = text.into();
            let mut st = egui::text_edit::TextEditState::default();
            let cur = egui::text::CCursorRange::one(egui::text::CCursor::new(at));
            st.cursor.set_char_range(Some(cur));
            st.store(&ctx, editor::editor_id());
            app.insert_math(&ctx, tex);
            app.buffer.clone()
        };
        assert_eq!(insert("é b", 2, r"\pi"), r"é $\pi$b");
        assert_eq!(insert("$x + y$", 5, r"\pi"), r"$x + \pi y$"); // inside: bare, kept apart
        assert_eq!(insert("$x$", 2, r"\pi"), r"$x\pi$");
        assert_eq!(insert("$$\n\n$$", 3, "x"), "$$\nx\n$$");
        let matrix = r"\begin{matrix} a \end{matrix}";
        assert_eq!(insert("t", 1, matrix), format!("t\n\n$$\n{matrix}\n$$\n"));
        app.toggle_reading();
        app.insert_math(&ctx, "x");
        assert!(app.buffer.starts_with("t\n") && !app.buffer.contains("$x$"));
        app.dirty = false;
        let _ = fs::remove_dir_all(&dir);
    }
}
