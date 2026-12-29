//! The live-preview editor: text input, `[[` link suggestions, link clicks,
//! Ctrl+click previews and inserting text/images/tables at the cursor.

use super::images::draw_images;
use super::widgets::{fit_width, note_row_text};
use super::*;
use crate::{icon, live, vault::*};
use eframe::egui::{self, Color32, FontId, Key, Margin, RichText, Stroke};
use std::{fs, path::Path, time::Instant};

/// Right-click menu for selected text in the editor.
pub(crate) struct SelectionMenu {
    range: egui::text::CCursorRange,
    pos: egui::Pos2,
}

impl Notefy {
    pub(crate) fn live_theme(&self, ctx: &egui::Context) -> live::Theme {
        let p = self.pal();
        live::Theme {
            text: p.text,
            muted: p.muted,
            link: p.link,
            code_bg: p.surface,
            mark_bg: p.link.gamma_multiply(0.25),
            size: 16.0,
            char_w: ctx.fonts_mut(|f| f.glyph_width(&FontId::proportional(16.0), '0')),
            baseline: ctx.fonts_mut(|f| {
                let g = f.layout_no_wrap("x".into(), FontId::proportional(16.0), p.text);
                (g.rows[0].glyphs[0].pos.y - g.rows[0].height() / 2.0) / 16.0
            }),
            math: crate::math::Math {
                ctx: ctx.clone(),
                cache: self.formulas.clone(),
            },
            tasks: self.tasks.clone(),
            task_colors: p.task,
            code_out: self.code_gaps.clone(),
            images: Default::default(),
        }
    }

    /// Put the cursor back where it was in this note, and the keyboard back in the editor
    /// once nothing else (popup, dialog, text box) uses it.
    fn restore_cursor(&mut self, ctx: &egui::Context) {
        let id = editor_id();
        let saved = self.current.as_ref().and_then(|p| self.cursors.get(p));
        if self.cursor_note != self.current {
            // a fresh state also keeps Ctrl+Z from bringing back another note's text
            let mut st = egui::text_edit::TextEditState::default();
            st.cursor.set_char_range(saved.copied());
            st.store(ctx, id);
            self.cursor_note = self.current.clone();
        }
        let focus = ctx.memory(|m| m.focused());
        if focus == Some(id) {
            self.typing = true;
        }
        if !self.typing || focus == Some(id) || self.reading() || saved.is_none() {
            return;
        }
        let busy = ctx.memory(|m| m.top_modal_layer().is_some()) || egui::Popup::is_any_open(ctx);
        // Esc in the text itself means leaving it; Esc on something open only closes that
        let closing = self.find.is_some()
            || self.find_bar
            || self.preview.is_some()
            || self.sel_menu.is_some();
        let left =
            ctx.memory(|m| m.had_focus_last_frame(id)) && ctx.input(|i| i.key_pressed(Key::Escape));
        if left && !closing && !busy {
            self.typing = false;
        } else if focus.is_none() && !busy {
            ctx.memory_mut(|m| m.request_focus(id));
            ctx.request_repaint();
        } else {
            // nothing else repaints when the popup or text box goes away
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        }
    }

    /// Single live-preview editor: markdown is styled in place as you type.
    pub(crate) fn editor(&mut self, ui: &mut egui::Ui) {
        let p = self.pal();
        let id = editor_id();
        let ctx = ui.ctx().clone();
        self.restore_cursor(&ctx);

        // Lines touched by the cursor/selection show their raw markdown markers
        // (never in reading mode, which always shows the rendered note).
        let reading = self.reading();
        let focused = ctx.memory(|m| m.has_focus(id)) && !reading;
        let reveal = egui::text_edit::TextEditState::load(&ctx, id)
            .and_then(|st| st.cursor.char_range())
            .filter(|_| focused)
            .map(|r| {
                let line_of =
                    |c: usize| self.buffer.chars().take(c).filter(|&ch| ch == '\n').count();
                let (a, b) = (
                    line_of(r.primary.index.into()),
                    line_of(r.secondary.index.into()),
                );
                a.min(b)..=a.max(b)
            });

        // cursor/selection as a byte range: links touching it show their raw markdown
        let sel_bytes = egui::text_edit::TextEditState::load(&ctx, id)
            .and_then(|st| st.cursor.char_range())
            .filter(|_| focused)
            .map(|r| {
                let (a, b) = (r.primary.index.0, r.secondary.index.0);
                char_to_byte(&self.buffer, a.min(b))..char_to_byte(&self.buffer, a.max(b))
            });

        self.code_gaps = self.code_gaps(&ctx);
        let mut theme = self.live_theme(&ctx);
        theme.images = self.note_images(&ctx);

        // `[[query` or `{query` right before the cursor -> suggestion popup. Esc already dropped
        // focus this pass (egui does that first), hence "had focus last frame" too.
        let had_focus = focused || (!reading && ctx.memory(|m| m.had_focus_last_frame(id)));
        let raw_query = egui::text_edit::TextEditState::load(&ctx, id)
            .and_then(|st| st.cursor.char_range())
            .filter(|r| had_focus && r.primary.index == r.secondary.index)
            .and_then(|r| {
                let at = char_to_byte(&self.buffer, r.primary.index.0);
                live::link_query(&self.buffer, at)
                    .or_else(|| live::task_query(&self.buffer, at))
                    .map(|(start, _)| (start, at, self.buffer[start..at].to_string()))
            });
        if raw_query.is_none() {
            self.link.dismissed = None;
            self.link.last_query = None; // files may be added until the next one
        }
        let query = raw_query.filter(|(start, ..)| self.link.dismissed != Some(*start));
        if let Some((_, _, q)) = &query
            && self.link.last_query.as_deref() != Some(q)
        {
            self.link.results = match q.strip_prefix("[[") {
                // `[[Name.canvas#` : its spaces
                Some(q) if q.contains('#') && is_canvas_link(q) => self.space_suggestions(q),
                Some(q) => {
                    let mut files = if q.trim().is_empty() {
                        self.notes.iter().take(50).map(|n| n.path.clone()).collect()
                    } else {
                        search_notes(&self.notes, q)
                    };
                    add_pdfs(&mut files, &self.vault, q);
                    let files = files.into_iter().map(Suggestion::File);
                    files.chain(self.space_suggestions(q)).collect()
                }
                None => {
                    let q = q[1..].trim().to_lowercase();
                    self.tasks
                        .iter()
                        .filter(|t| t.name.to_lowercase().contains(&q))
                        .cloned()
                        .map(Suggestion::Task)
                        .collect()
                }
            };
            self.link.last_query = Some(q.clone());
            self.link.sel = 0;
        }
        let popup = query.is_some() && !self.link.results.is_empty();
        let (mut up, mut down, mut pick, mut esc) = (false, false, false, false);
        if popup {
            let n = self.link.results.len();
            (up, down, pick, esc) = ctx.input_mut(|i| {
                (
                    i.consume_key(egui::Modifiers::NONE, Key::ArrowUp),
                    i.consume_key(egui::Modifiers::NONE, Key::ArrowDown),
                    i.consume_key(egui::Modifiers::NONE, Key::Enter)
                        || i.consume_key(egui::Modifiers::NONE, Key::Tab),
                    i.consume_key(egui::Modifiers::NONE, Key::Escape),
                )
            });
            if down {
                self.link.sel = (self.link.sel + 1) % n;
            }
            if up {
                self.link.sel = (self.link.sel + n - 1) % n;
            }
            if esc {
                self.link.dismissed = query.as_ref().map(|q| q.0);
                ctx.memory_mut(|m| m.request_focus(id));
            }
        }
        let popup = popup && !esc;
        let mut chosen = if pick {
            self.link.results.get(self.link.sel).cloned()
        } else {
            None
        };
        let mut preview = None;
        let mut pdf_link = None;
        let mut canvas_link = None;
        let mut web = None;
        let mut bold_req = None;
        let mut search_req = None;
        // the cursor beside a link (just typed) isn't in it
        let in_link = |span: &std::ops::Range<usize>| {
            sel_bytes
                .as_ref()
                .is_some_and(|s| s.start < span.end && s.end > span.start)
        };

        let tables = live::tables(&self.buffer, &theme, f32::INFINITY, &None);
        // Enter inside a cell would split the row and break the table
        if reveal.as_ref().is_some_and(|r| {
            tables
                .iter()
                .any(|t| (t.first..=t.last).contains(r.start()))
        }) {
            ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Enter));
        }
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.close_find();
        }
        let find_at = self.find_at;
        let find = self.find.clone().unwrap_or_default();
        let mut layouter = |ui: &egui::Ui, text: &dyn egui::TextBuffer, wrap: f32| {
            // what follows needs it before the next TextEdit is shown
            ui.ctx().data_mut(|d| d.insert_temp(id.with("wrap"), wrap));
            let mut job = live::layout(
                text.as_str(),
                reveal.clone(),
                sel_bytes.clone(),
                &theme,
                wrap,
            );
            let hits = find_all(text.as_str(), &find);
            live::highlight(&mut job, &hits, p.link.gamma_multiply(0.3));
            if let Some(cur) = hits.get(find_at) {
                live::highlight(
                    &mut job,
                    std::slice::from_ref(cur),
                    p.link.gamma_multiply(0.6),
                );
            }
            ui.fonts_mut(|f| f.layout_job(job))
        };

        // after "New note": focus the inline title with its text selected
        if std::mem::take(&mut self.focus_title) {
            let mut st = egui::text_edit::TextEditState::load(&ctx, title_id()).unwrap_or_default();
            st.cursor.set_char_range(Some(egui::text::CCursorRange::two(
                egui::text::CCursor::new(0),
                egui::text::CCursor::new(self.title_edit.chars().count()),
            )));
            st.store(&ctx, title_id());
            ctx.memory_mut(|m| m.request_focus(title_id()));
        }
        let mut title_resp = None;
        // the title wraps, but is one line of text: Enter ends it
        let title_done = ctx.memory(|m| m.has_focus(title_id()))
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Enter));

        egui::ScrollArea::vertical()
            .id_salt("editor")
            .auto_shrink(false)
            .show(ui, |ui| {
                // Obsidian-style readable line length, centered
                let avail = ui.available_width();
                let pad = ((avail - MAX_TEXT_W) / 2.0).max(32.0);
                let width = (avail - 2.0 * pad).max(120.0);
                ui.add_space(36.0);
                // as wide as its text, up to the page's edge; longer ones wrap
                let title_font = FontId::new(28.0, live::bold_family());
                let title_w = ui.fonts_mut(|f| {
                    let text =
                        f.layout_no_wrap(self.title_edit.clone(), title_font.clone(), p.text);
                    text.size().x + 4.0
                });
                let title_w = title_w.min(avail - pad - 32.0).max(width);
                ui.horizontal(|ui| {
                    ui.add_space(pad);
                    title_resp = Some(
                        ui.add(
                            egui::TextEdit::multiline(&mut self.title_edit)
                                .desired_rows(1)
                                .return_key(None)
                                .id(title_id())
                                .frame(egui::Frame::NONE)
                                .margin(Margin::ZERO)
                                .font(title_font)
                                .text_color(p.text)
                                .hint_text("Untitled")
                                .interactive(!reading)
                                .desired_width(title_w),
                        ),
                    );
                });
                if self.title_edit.contains(['\n', '\r']) {
                    self.title_edit = self.title_edit.replace(['\n', '\r'], " "); // pasted
                }
                ui.add_space(22.0);
                ui.horizontal_top(|ui| {
                    ui.add_space(pad);
                    // reading mode: a `&str` is a read-only buffer (select/click, no typing)
                    let mut view: &str;
                    let text: &mut dyn egui::TextBuffer = if reading {
                        view = self.buffer.as_str();
                        &mut view
                    } else {
                        &mut self.buffer
                    };
                    let before = egui::text_edit::TextEditState::load(ui.ctx(), id);
                    // code block panels go here, under the text (`draw_code_blocks`)
                    let code_bg = ui.painter().add(egui::Shape::Noop);
                    // in a wrapping table row the text is hidden: `draw_tables` draws the cursor
                    let table_bg = ui.painter().add(egui::Shape::Noop);
                    let wrap = ctx.data(|d| d.get_temp(id.with("wrap"))).unwrap_or(width);
                    let cursor_stroke = ui.visuals().text_cursor.stroke;
                    if reveal.as_ref().is_some_and(|r| {
                        live::tables(text.as_str(), &theme, wrap, &sel_bytes)
                            .iter()
                            .any(|t| {
                                (t.first..=t.last).contains(r.start())
                                    && t.wraps[r.start() - t.first]
                            })
                    }) {
                        ui.visuals_mut().text_cursor.stroke.color = Color32::TRANSPARENT;
                    }
                    let out = egui::TextEdit::multiline(text)
                        .id(id)
                        .frame(egui::Frame::NONE)
                        .desired_width(width)
                        .desired_rows(30)
                        .lock_focus(true)
                        .layouter(&mut layouter)
                        .show(ui);
                    let sel = out
                        .cursor_range
                        .filter(|_| out.response.has_focus())
                        .map(|r| (r.primary.index.0, r.secondary.index.0));
                    let cells = draw_tables(
                        ui,
                        (&out.galley, out.galley_pos),
                        table_bg,
                        &theme,
                        &sel_bytes,
                        sel,
                        cursor_stroke,
                    );
                    let char_at = |pos| char_at(&cells, (&out.galley, out.galley_pos), pos);
                    let press = ui.input(|i| {
                        let p = &i.pointer;
                        p.primary_pressed().then(|| p.press_origin()).flatten()
                    });
                    let pressed = press
                        .filter(|p| {
                            out.response.hovered() && cells.iter().any(|c| c.rect.contains(*p))
                        })
                        .map(char_at);
                    if let Some(at) = pressed {
                        // a press in a painted cell: the cursor goes where it hit that cell's text
                        let mut st =
                            egui::text_edit::TextEditState::load(ui.ctx(), id).unwrap_or_default();
                        let c = egui::text::CCursor::new(at);
                        st.cursor
                            .set_char_range(Some(egui::text::CCursorRange::one(c)));
                        st.store(ui.ctx(), id);
                    }
                    draw_formulas(ui, &out.galley, out.galley_pos, &theme);
                    draw_images(
                        ui,
                        &out.galley,
                        out.galley_pos,
                        &self.buffer,
                        &reveal,
                        &theme,
                    );
                    let embeds = self.draw_embeds(ui, &out.galley, out.galley_pos, &reveal);
                    self.draw_code_blocks(ui, &out.galley, out.galley_pos, code_bg);
                    let boxes = draw_checkboxes(ui, &out, &self.buffer, &reveal, &theme, p.bg);
                    let r = &out.response.response;
                    if r.has_focus()
                        && let (Some(note), Some(c)) = (&self.current, out.cursor_range)
                    {
                        self.cursors.insert(note.clone(), c);
                        let caret = out.galley.pos_from_cursor(c.primary);
                        self.caret = out.galley_pos + caret.left_bottom().to_vec2();
                    }
                    // clicking a checkbox ticks it; the cursor stays put so the line stays rendered
                    let on_box = |pos: Option<egui::Pos2>| {
                        pos.and_then(|pos| boxes.iter().find(|(b, _)| b.contains(pos)))
                    };
                    if on_box(r.hover_pos()).is_some() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    // toggle on press: TextEdit moves the cursor on press, which would reveal
                    // the raw line, so keep restoring the old cursor until the button is up
                    let (pressed, btn_down, press_pos) = ui.input(|i| {
                        (
                            i.pointer.primary_pressed(),
                            i.pointer.any_down(),
                            i.pointer.press_origin(),
                        )
                    });
                    if let Some(st) = &self.check_hold {
                        st.clone().store(ui.ctx(), id);
                        if !btn_down {
                            self.check_hold = None;
                        }
                    } else if pressed
                        && r.hovered()
                        && let Some(&(_, ch)) = on_box(press_pos)
                    {
                        let at = char_to_byte(&self.buffer, ch + 3);
                        let mark = if &self.buffer[at..at + 1] == " " {
                            "x"
                        } else {
                            " "
                        };
                        self.buffer.replace_range(at..at + 1, mark);
                        self.dirty = true;
                        self.last_edit = Instant::now();
                        let st = before.clone().unwrap_or_default();
                        st.clone().store(ui.ctx(), id);
                        self.check_hold = Some(st);
                    }
                    if std::mem::take(&mut self.find_scroll)
                        && let Some(m) = find_all(&self.buffer, &find).get(find_at)
                    {
                        let ch = self.buffer[..m.start].chars().count();
                        let at = out.galley.pos_from_cursor(egui::text::CCursor::new(ch));
                        ui.scroll_to_rect(
                            at.translate(out.galley_pos.to_vec2()),
                            Some(egui::Align::Center),
                        );
                    }
                    if r.changed() {
                        if !self.find_bar {
                            self.find = None;
                        }
                        self.dirty = true;
                        self.last_edit = Instant::now();
                    }
                    // pointing hand over links a click would follow
                    if let Some(pos) = r.hover_pos() {
                        if embeds.iter().any(|e| e.0.contains(pos)) {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                        let byte = char_to_byte(&self.buffer, char_at(pos));
                        if let Some((_, span)) = live::link_at(&self.buffer, byte)
                            && byte < span.end
                            && !in_link(&span)
                        {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                    }
                    // Links: click opens a [[note]], [note](a.md), PDF or website, Ctrl+click previews
                    // a [[note]] (or opens a [url] in the desktop's browser). A click on a link the cursor
                    // was already in (shown expanded for editing) just moves the cursor.
                    let ctrl = ui.input(|i| i.modifiers.command);
                    if r.is_pointer_button_down_on() && ui.input(|i| i.pointer.primary_pressed()) {
                        self.pressed_link = r.interact_pointer_pos().and_then(|pos| {
                            // a canvas space drawn in the note opens the canvas there
                            if let Some((_, t)) = embeds.iter().find(|e| e.0.contains(pos)) {
                                let state = before.clone().unwrap_or_default();
                                return Some((live::LinkHit::Wiki(t.clone()), state));
                            }
                            let byte = char_to_byte(&self.buffer, char_at(pos));
                            let (hit, span) = live::link_at(&self.buffer, byte)?;
                            // past its end is the empty rest of the row
                            let on = byte < span.end && (ctrl || !in_link(&span));
                            on.then(|| (hit, before.clone().unwrap_or_default()))
                        });
                    }
                    if r.clicked()
                        && let Some((hit, state)) = self.pressed_link.take()
                    {
                        let mut follow = true;
                        match hit {
                            live::LinkHit::Wiki(t) | live::LinkHit::Url(t) if is_pdf_link(&t) => {
                                pdf_link = Some(t);
                            }
                            live::LinkHit::Wiki(t) | live::LinkHit::Url(t)
                                if is_canvas_link(&t) =>
                            {
                                canvas_link = Some(t);
                            }
                            live::LinkHit::Wiki(t) if ctrl => preview = Some(t),
                            live::LinkHit::Wiki(t) => self.pending_link = Some((t, true)),
                            live::LinkHit::Url(t) if is_note_link(&t) => {
                                self.pending_link = Some((t, false));
                            }
                            live::LinkHit::Url(u) if ctrl => {
                                ui.ctx().open_url(egui::OpenUrl::new_tab(u))
                            }
                            live::LinkHit::Url(u) if live::is_web_link(&u) => web = Some(u),
                            live::LinkHit::Url(_) => follow = false,
                        }
                        // back out of the link, else the next click on it would be an edit
                        if follow && let Some(note) = &self.current {
                            match state.cursor.char_range() {
                                Some(c) => self.cursors.insert(note.clone(), c),
                                None => self.cursors.remove(note),
                            };
                            state.store(ui.ctx(), id);
                        }
                    }

                    // right-clicking selected text preserves the selection and opens Bold / Web search
                    let (sec_pressed, sec_down) = ui.input(|i| {
                        (
                            i.pointer.button_pressed(egui::PointerButton::Secondary),
                            i.pointer.button_down(egui::PointerButton::Secondary),
                        )
                    });
                    if let Some(range) = self.sel_hold {
                        let mut st = before.clone().unwrap_or_default();
                        st.cursor.set_char_range(Some(range));
                        st.store(ui.ctx(), id);
                        if let Some(note) = &self.current {
                            self.cursors.insert(note.clone(), range);
                        }
                        if r.secondary_clicked() {
                            self.sel_hold = None;
                            let pos = r
                                .interact_pointer_pos()
                                .or_else(|| ui.ctx().pointer_latest_pos())
                                .unwrap_or(r.rect.center());
                            self.sel_menu = Some(SelectionMenu { range, pos });
                        } else if !sec_down {
                            self.sel_hold = None;
                        }
                    } else if sec_pressed
                        && r.hovered()
                        && let Some(range) = before.as_ref().and_then(|st| st.cursor.char_range())
                        && range.primary != range.secondary
                    {
                        let (a, b) = (range.primary.index.0, range.secondary.index.0);
                        let (from, to) = (
                            char_to_byte(&self.buffer, a.min(b)),
                            char_to_byte(&self.buffer, a.max(b)),
                        );
                        if !self.buffer[from..to].trim().is_empty() {
                            let mut st = before.clone().unwrap_or_default();
                            st.cursor.set_char_range(Some(range));
                            st.store(ui.ctx(), id);
                            if let Some(note) = &self.current {
                                self.cursors.insert(note.clone(), range);
                            }
                            if r.secondary_clicked() {
                                let pos = r
                                    .interact_pointer_pos()
                                    .or_else(|| ui.ctx().pointer_latest_pos())
                                    .unwrap_or(r.rect.center());
                                self.sel_menu = Some(SelectionMenu { range, pos });
                            } else if sec_down {
                                self.sel_hold = Some(range);
                            }
                        }
                    }

                    if let Some(menu) = self.sel_menu.take() {
                        let mut open = true;
                        let (mut bold, mut search) = (false, false);
                        egui::Popup::context_menu(r)
                            .id(sel_menu_id())
                            .at_position(menu.pos)
                            .open_bool(&mut open)
                            .show(|ui| {
                                ui.set_min_width(140.0);
                                if ui
                                    .add_enabled(!reading, egui::Button::new("Bold"))
                                    .clicked()
                                {
                                    bold = true;
                                    ui.close();
                                }
                                if ui.button(format!("{}  Web search", icon::SEARCH)).clicked() {
                                    search = true;
                                    ui.close();
                                }
                            });
                        if bold {
                            bold_req = Some(menu.range);
                        } else if search {
                            search_req = Some(menu.range);
                        } else if open && !r.changed() {
                            self.sel_menu = Some(menu);
                        }
                    }

                    if popup && let Some(c) = out.cursor_range {
                        let pos = out.galley_pos
                            + out
                                .galley
                                .pos_from_cursor(c.primary)
                                .left_bottom()
                                .to_vec2()
                            + egui::vec2(0.0, 4.0);
                        egui::Area::new(egui::Id::unique("notefy-link-popup"))
                            .fixed_pos(pos)
                            .order(egui::Order::Foreground)
                            .constrain(true)
                            .show(ui.ctx(), |ui| {
                                egui::Frame::new()
                                    .fill(p.panel)
                                    .stroke(Stroke::new(1.0, p.border))
                                    .corner_radius(6)
                                    .inner_margin(Margin::same(6))
                                    .show(ui, |ui| {
                                        ui.set_width(fit_width(ui.ctx(), 340.0));
                                        ui.spacing_mut().item_spacing.y = 0.0;
                                        const ROW: f32 = 30.0;
                                        // explicit height (see search_popup): grows with the results
                                        let list_h =
                                            (self.link.results.len() as f32 * ROW).min(260.0);
                                        egui::ScrollArea::vertical()
                                            .max_height(list_h)
                                            .min_scrolled_height(list_h)
                                            .show(ui, |ui| {
                                                for (i, item) in
                                                    self.link.results.iter().enumerate()
                                                {
                                                    let (name, hint, ic, task) = match item {
                                                        Suggestion::File(path) => {
                                                            let pdf =
                                                                is_pdf(path) || is_canvas(path);
                                                            let name = if pdf {
                                                                path.file_name()
                                                            } else {
                                                                path.file_stem()
                                                            }
                                                            .unwrap_or_default()
                                                            .to_string_lossy();
                                                            let folder = path
                                                                .parent()
                                                                .and_then(|d| {
                                                                    d.strip_prefix(&self.vault).ok()
                                                                })
                                                                .map(|d| d.to_string_lossy())
                                                                .unwrap_or_default();
                                                            let ic = if is_canvas(path) {
                                                                icon::CANVAS
                                                            } else if pdf {
                                                                icon::PDF
                                                            } else {
                                                                icon::FILE
                                                            };
                                                            (name, folder, ic, None)
                                                        }
                                                        Suggestion::Task(t) => (
                                                            t.name.as_str().into(),
                                                            t.status.label().into(),
                                                            icon::TODO,
                                                            Some(p.task[t.status as usize]),
                                                        ),
                                                        Suggestion::Space(c, name) => (
                                                            name.as_str().into(),
                                                            c.file_name()
                                                                .unwrap_or_default()
                                                                .to_string_lossy(),
                                                            icon::CANVAS,
                                                            None,
                                                        ),
                                                    };
                                                    let active = i == self.link.sel;
                                                    let (rect, r) = ui.allocate_exact_size(
                                                        egui::vec2(ui.available_width(), ROW),
                                                        egui::Sense::click(),
                                                    );
                                                    if active || r.hovered() {
                                                        ui.painter()
                                                            .rect_filled(rect, 4.0, p.surface);
                                                    }
                                                    let color =
                                                        if active { p.link } else { p.text };
                                                    ui.painter().text(
                                                        egui::pos2(
                                                            rect.left() + 16.0,
                                                            rect.center().y,
                                                        ),
                                                        egui::Align2::CENTER_CENTER,
                                                        ic,
                                                        FontId::proportional(14.0),
                                                        task.unwrap_or(color),
                                                    );
                                                    // folder hint tells same-named notes apart
                                                    note_row_text(
                                                        ui,
                                                        &r,
                                                        rect.left() + 32.0..rect.right() - 10.0,
                                                        (&name, &hint),
                                                        (14.5, color),
                                                        active,
                                                    );
                                                    if active && (up || down) {
                                                        r.scroll_to_me(None);
                                                    }
                                                    if r.clicked() {
                                                        chosen = Some(item.clone());
                                                    }
                                                }
                                            });
                                    });
                            });
                    }
                });
            });
        // inline title: Enter/click away renames the file, Esc reverts
        if let Some(r) = title_resp
            && (r.lost_focus() || title_done)
        {
            if ctx.input(|i| i.key_pressed(Key::Escape)) {
                self.title_edit = self.current_title();
            } else {
                self.commit_title();
            }
            if title_done {
                ctx.memory_mut(|m| m.request_focus(id));
            }
        }
        if let (Some(item), Some((start, end, _))) = (chosen, &query) {
            self.complete_link(&ctx, *start, *end, &item);
        }
        if let Some(t) = preview {
            self.show_preview(&ctx, &t);
        }
        if let Some(t) = pdf_link {
            self.open_pdf_link(&ctx, &t);
        }
        if let Some(a) = self.code_action.take() {
            self.code_act(&ctx, a);
        }
        if let Some(t) = canvas_link {
            self.open_canvas_link(&t);
        }
        if let Some(u) = web {
            self.open_web(&ctx, &u);
        }
        if let Some(range) = bold_req {
            self.bold_selection(&ctx, range);
        }
        if let Some(range) = search_req {
            let (a, b) = (range.primary.index.0, range.secondary.index.0);
            let (from, to) = (
                char_to_byte(&self.buffer, a.min(b)),
                char_to_byte(&self.buffer, a.max(b)),
            );
            let q = self.buffer.get(from..to).unwrap_or("").to_string();
            let mut st = egui::text_edit::TextEditState::load(&ctx, id).unwrap_or_default();
            st.cursor.set_char_range(Some(range));
            st.store(&ctx, id);
            if let Some(note) = &self.current {
                self.cursors.insert(note.clone(), range);
            }
            self.open_web_search(&ctx, &q);
        }
        if let Some((t, wiki)) = self.pending_link.take() {
            self.open_note_link(&t, wiki);
        }
    }

    /// Page shown in an empty tab: quick actions, like Obsidian's "New tab".
    pub(crate) fn empty_tab(&mut self, ui: &mut egui::Ui) {
        let p = self.pal();
        let mut action = None;
        ui.vertical_centered(|ui| {
            ui.add_space((ui.available_height() * 0.32).max(40.0));
            ui.spacing_mut().item_spacing.y = 10.0;
            for (i, (label, keys)) in [
                ("Create new note", "Ctrl+N"),
                ("Go to file", "Ctrl+Space"),
                ("Close", "Ctrl+W"),
            ]
            .into_iter()
            .enumerate()
            {
                let text = RichText::new(format!("{label}  ({keys})"))
                    .size(15.0)
                    .color(p.link);
                if ui.add(egui::Button::new(text).frame(false)).clicked() {
                    action = Some(i);
                }
            }
        });
        match action {
            Some(0) => self.new_note(),
            Some(1) => self.toggle_search(),
            Some(2) => self.close_tab(self.active),
            _ => {}
        }
    }

    /// Toggle `**bold**` on `range` in the editor and move the cursor to its end.
    fn bold_selection(&mut self, ctx: &egui::Context, range: egui::text::CCursorRange) {
        if self.reading() || self.current.is_none() {
            return;
        }
        let (a, b) = (range.primary.index.0, range.secondary.index.0);
        let (from, to) = (
            char_to_byte(&self.buffer, a.min(b)),
            char_to_byte(&self.buffer, a.max(b)),
        );
        let Some((rep, replacement)) = live::toggle_bold(&self.buffer, from, to) else {
            return;
        };
        let (ca, cb) = (
            self.buffer[..rep.start].chars().count(),
            self.buffer[..rep.end].chars().count(),
        );
        let mut st = egui::text_edit::TextEditState::load(ctx, editor_id()).unwrap_or_default();
        st.cursor.set_char_range(Some(egui::text::CCursorRange::two(
            egui::text::CCursor::new(ca),
            egui::text::CCursor::new(cb),
        )));
        st.store(ctx, editor_id());
        self.insert_at_cursor(ctx, &replacement, false);
    }

    /// Replace the typed `[[query` or `{query` (bytes `start..end`) with a reference to `item`.
    fn complete_link(
        &mut self,
        ctx: &egui::Context,
        start: usize,
        mut end: usize,
        item: &Suggestion,
    ) {
        let (link, close) = match item {
            Suggestion::File(f) if is_pdf(f) || is_canvas(f) => {
                (pdf_wikilink(&self.vault, &self.base_dir(), f), "]]")
            }
            Suggestion::File(f) => (wikilink(&self.notes, f), "]]"),
            Suggestion::Task(t) => (format!("{{{}}}", t.name), "}"),
            Suggestion::Space(c, name) => {
                // drawn in the note when alone on its line (`live::canvas_embed`)
                let link = pdf_wikilink(&self.vault, &self.base_dir(), c);
                let target = link[2..link.len() - 2]
                    .split('|')
                    .next()
                    .unwrap_or_default();
                let bang = if self.buffer[..start].ends_with('!') {
                    ""
                } else {
                    "!"
                };
                (format!("{bang}[[{target}#{name}]]"), "]]")
            }
        };
        if self.buffer[end..].starts_with(close) {
            end += close.len();
        }
        let (a, b) = (
            self.buffer[..start].chars().count(),
            self.buffer[..end].chars().count(),
        );
        let mut st = egui::text_edit::TextEditState::load(ctx, editor_id()).unwrap_or_default();
        st.cursor.set_char_range(Some(egui::text::CCursorRange::two(
            egui::text::CCursor::new(a),
            egui::text::CCursor::new(b),
        )));
        st.store(ctx, editor_id());
        self.insert_at_cursor(ctx, &link, false);
        self.link.last_query = None;
    }

    /// The editor's selection (or cursor) as byte offsets, `from <= to`; the end if never focused.
    pub(crate) fn cursor_bytes(&self, ctx: &egui::Context) -> (usize, usize) {
        let at = |c| char_to_byte(&self.buffer, c);
        egui::text_edit::TextEditState::load(ctx, editor_id())
            .and_then(|st| st.cursor.char_range())
            .map_or((self.buffer.len(), self.buffer.len()), |r| {
                let (x, y) = (r.primary.index.0, r.secondary.index.0);
                (at(x.min(y)), at(x.max(y)))
            })
    }

    /// Insert `text` at the editor cursor (replacing any selection), then refocus the editor.
    /// `block` puts it on its own lines, separated by a blank line (needed for tables).
    pub(crate) fn insert_at_cursor(&mut self, ctx: &egui::Context, text: &str, block: bool) {
        let mut st = egui::text_edit::TextEditState::load(ctx, editor_id()).unwrap_or_default();
        let total = self.buffer.chars().count();
        let (a, b) = st
            .cursor
            .char_range()
            .map(|r| {
                let (x, y) = (r.primary.index.0, r.secondary.index.0);
                (x.min(y).min(total), x.max(y).min(total))
            })
            .unwrap_or((total, total));
        let byte = |c: usize| {
            self.buffer
                .char_indices()
                .nth(c)
                .map_or(self.buffer.len(), |(i, _)| i)
        };
        let (ba, bb) = (byte(a), byte(b));
        let mut ins = String::new();
        if block {
            let before = &self.buffer[..ba];
            if !before.is_empty() && !before.ends_with("\n\n") {
                ins.push_str(if before.ends_with('\n') { "\n" } else { "\n\n" });
            }
        }
        ins.push_str(text);
        if block && !self.buffer[bb..].starts_with('\n') {
            ins.push('\n');
        }
        self.buffer.replace_range(ba..bb, &ins);
        let cur = egui::text::CCursor::new(a + ins.chars().count());
        st.cursor
            .set_char_range(Some(egui::text::CCursorRange::one(cur)));
        st.store(ctx, editor_id());
        ctx.memory_mut(|m| m.request_focus(editor_id()));
        self.dirty = true;
        self.last_edit = Instant::now();
    }

    /// Let the user choose an image for the open note.
    pub(crate) fn pick_image(&mut self, ctx: &egui::Context) {
        let Some(note) = self.current.clone() else {
            return;
        };
        let dialog = rfd::FileDialog::new().set_title("Insert image").add_filter(
            "Images",
            &["png", "jpg", "jpeg", "gif", "webp", "svg", "bmp"],
        );
        self.pick(ctx, Pick::Image(note), || dialog.pick_file());
    }

    /// Insert a Markdown link to the image `src`. Images outside the vault are copied
    /// into `<vault>/attachments/` first.
    pub(crate) fn insert_image(&mut self, ctx: &egui::Context, src: &Path) {
        let Some(note) = self.current.clone() else {
            return;
        };
        let target = if src.starts_with(&self.vault) {
            src.to_path_buf()
        } else {
            let dir = self.vault.join("attachments");
            let stem = src
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let ext = src
                .extension()
                .map(|e| e.to_string_lossy().into_owned())
                .unwrap_or_default();
            let mut dest = dir.join(src.file_name().unwrap_or_default());
            let mut i = 1;
            while dest.exists() {
                dest = dir.join(format!("{stem} {i}.{ext}"));
                i += 1;
            }
            if let Err(e) = fs::create_dir_all(&dir).and_then(|_| fs::copy(src, &dest)) {
                self.status = format!("Image copy failed: {e}");
                return;
            }
            dest
        };
        self.cloud_push(&target);
        let rel = relative_path(note.parent().unwrap_or(&self.vault), &target);
        let rel = rel.to_string_lossy().replace('\\', "/");
        let alt = target
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let link = if rel.contains(' ') {
            format!("<{rel}>")
        } else {
            rel
        };
        self.insert_at_cursor(ctx, &format!("![{alt}]({link})"), true);
    }

    pub(crate) fn show_preview(&mut self, ctx: &egui::Context, target: &str) {
        let path = self.find_note(target);
        let body = match &path {
            Some(p) => fs::read_to_string(p).unwrap_or_default(),
            None => "_This note doesn't exist yet. Click the link to create it._".into(),
        };
        let title = path
            .and_then(|p| p.file_stem().map(|s| s.to_string_lossy().into_owned()))
            .unwrap_or_else(|| target.to_string());
        let pos = ctx.pointer_latest_pos().unwrap_or_default();
        self.preview = Some(Preview {
            title,
            body,
            pos,
            opened: ctx.cumulative_pass_nr(),
        });
    }

    pub(crate) fn preview_popup(&mut self, ctx: &egui::Context) {
        let Some(pv) = &self.preview else { return };
        let p = self.pal();
        let mut theme = self.live_theme(ctx);
        theme.size = 14.0;
        // open below the link, or above it when there's more room there
        let screen = ctx.content_rect();
        let (below, above) = (screen.bottom() - pv.pos.y, pv.pos.y - screen.top());
        let (pivot, pos, room) = if below >= PREVIEW_H + 90.0 || below >= above {
            (
                egui::Align2::LEFT_TOP,
                pv.pos + egui::vec2(8.0, 14.0),
                below,
            )
        } else {
            (
                egui::Align2::LEFT_BOTTOM,
                pv.pos + egui::vec2(8.0, -10.0),
                above,
            )
        };
        // title, separator and margins take ~90px; the rest is the scrollable body
        let body_h = PREVIEW_H.min(room - 90.0).max(120.0);
        let area = egui::Area::new(egui::Id::unique("notefy-preview"))
            .pivot(pivot)
            .fixed_pos(pos)
            .order(egui::Order::Foreground)
            .constrain(true)
            .show(ctx, |ui| {
                egui::Frame::new()
                    .fill(p.panel)
                    .stroke(Stroke::new(1.0, p.border))
                    .corner_radius(6)
                    .inner_margin(Margin::same(14))
                    .show(ui, |ui| {
                        let w = fit_width(ctx, PREVIEW_W);
                        ui.set_width(w);
                        ui.label(RichText::new(&pv.title).size(15.0).strong());
                        ui.separator();
                        // lay out first so the popup is sized to this note, not the last one
                        let job = live::layout(&pv.body, None, None, &theme, w);
                        let galley = ui.fonts_mut(|f| f.layout_job(job));
                        let h = galley.size().y.min(body_h);
                        egui::ScrollArea::vertical()
                            .max_height(h)
                            .min_scrolled_height(h)
                            .show(ui, |ui| {
                                let bg = ui.painter().add(egui::Shape::Noop);
                                let r = ui.label(galley.clone());
                                let at = (&*galley, r.rect.min);
                                draw_tables(ui, at, bg, &theme, &None, None, Stroke::NONE);
                                draw_formulas(ui, &galley, r.rect.min, &theme);
                            });
                    });
            });
        let fresh = pv.opened == ctx.cumulative_pass_nr();
        if !fresh
            && (area.response.clicked_elsewhere() || ctx.input(|i| i.key_pressed(Key::Escape)))
        {
            self.preview = None;
        }
    }
}

/// Ctrl+click preview popup size (body height before scrolling).
const PREVIEW_W: f32 = 520.0;
const PREVIEW_H: f32 = 520.0;

/// A cell of a wrapping table row, painted on its own.
pub(crate) struct TableCell {
    rect: egui::Rect,
    pos: egui::Pos2,
    galley: std::sync::Arc<egui::Galley>,
    /// Char index of its text in the note.
    at: usize,
}

/// The char of the note at `pos`: the hidden text under a painted cell is squeezed into a few
/// pixels, so there the cell itself tells. `text` = the note's galley and where it is.
pub(crate) fn char_at(
    cells: &[TableCell],
    text: (&egui::Galley, egui::Pos2),
    pos: egui::Pos2,
) -> usize {
    match cells.iter().find(|c| c.rect.contains(pos)) {
        Some(c) => c.at + c.galley.cursor_from_pos(pos - c.pos).index.0,
        None => text.0.cursor_from_pos(pos - text.1).index.0,
    }
}

/// Paint the grids of the tables in `text` (a galley made with `live::layout`, and where it
/// is), their headers' background into the slot `bg` under it, and the cells of the rows that
/// wrap. `cursor` = as given to `live::layout`; `sel` = the cursor and the other end of the
/// selection now (chars). Returns the painted cells, for `char_at`.
pub(crate) fn draw_tables(
    ui: &egui::Ui,
    (text_galley, text_pos): (&egui::Galley, egui::Pos2),
    bg: egui::layers::ShapeIdx,
    th: &live::Theme,
    cursor: &Option<std::ops::Range<usize>>,
    sel: Option<(usize, usize)>,
    cursor_stroke: Stroke,
) -> Vec<TableCell> {
    let mut painted = vec![];
    // the columns `live::layout` used: same text, same wrap width
    let job = &text_galley.job;
    let text = job.text.as_str();
    let tables = live::tables(text, th, job.wrap.max_width, cursor);
    if tables.is_empty() {
        return painted;
    }
    let src: Vec<&str> = text.split('\n').collect();
    // screen rect of every source line (a wrapped line spans several galley rows)
    let mut lines: Vec<egui::Rect> = vec![];
    let mut cur: Option<egui::Rect> = None;
    for row in &text_galley.rows {
        let r = row.rect().translate(text_pos.to_vec2());
        cur = Some(cur.map_or(r, |c| c.union(r)));
        if row.ends_with_newline {
            lines.extend(cur.take());
        }
    }
    lines.extend(cur);
    let stroke = Stroke::new(1.0, crate::theme::DARK.border);
    let painter = ui.painter();
    let mut heads = vec![];
    for t in &tables {
        let (Some(head), Some(end)) = (lines.get(t.first), lines.get(t.last)) else {
            continue;
        };
        let left = text_pos.x;
        let span = left..=left + t.cols.last().copied().unwrap_or(0.0);
        // the line under the header is that of the `|---|` row
        let body = lines[t.sep].bottom();
        heads.push(egui::Shape::rect_filled(
            egui::Rect::from_x_y_ranges(span.clone(), head.top()..=body),
            0.0,
            th.code_bg.gamma_multiply(0.5),
        ));
        for &x in &t.cols {
            painter.vline(left + x, head.top()..=end.bottom(), stroke);
        }
        painter.hline(span.clone(), head.top(), stroke);
        for r in &lines[t.sep..=t.last] {
            painter.hline(span.clone(), r.bottom(), stroke);
        }
        for l in (t.first..=t.last).filter(|l| t.wraps[l - t.first]) {
            let r = lines[l];
            for (k, cell) in live::cells(src[l])
                .iter()
                .take(t.cols.len() - 1)
                .enumerate()
            {
                let body = cell.trim();
                // char range of the cell's text in the note (cells are slices of `text`)
                let start = body.as_ptr() as usize - text.as_ptr() as usize;
                let c0 = text[..start].chars().count();
                let c1 = c0 + body.chars().count();
                let near = live::cursor_in(cursor, start, body.len());
                let w = t.cell_w(k);
                let mut job = live::cell_job(body, l == t.first, near.clone(), th, w);
                if let Some(n) = near.filter(|n| !n.is_empty()) {
                    live::highlight(&mut job, &[n], ui.visuals().selection.bg_fill);
                }
                let galley = painter.layout_job(job);
                // shortcut: a cell of several lines is moved as a whole, set each line if that
                // looks wrong in centered columns
                let free = (w - galley.size().x).max(0.0) * t.align[k];
                let pos = egui::pos2(
                    left + t.cols[k] + live::PAD + free,
                    r.top() + live::ROW_PAD / 2.0,
                );
                painter.galley(pos, galley.clone(), th.text);
                draw_formulas(ui, &galley, pos, th);
                if let Some((p, _)) = sel.filter(|&(p, _)| (c0..=c1).contains(&p)) {
                    let at = galley.pos_from_cursor(egui::text::CCursor::new(p - c0));
                    let y = (pos.y + at.top())..=(pos.y + at.bottom());
                    painter.vline(pos.x + at.left(), y, cursor_stroke);
                }
                painted.push(TableCell {
                    rect: egui::Rect::from_x_y_ranges(
                        (left + t.cols[k])..=(left + t.cols[k + 1]),
                        r.y_range(),
                    ),
                    pos,
                    galley,
                    at: c0,
                });
            }
        }
    }
    painter.set(bg, egui::Shape::Vec(heads));
    painted
}

/// Checkboxes in the gap `live::layout` leaves before hidden `- [ ]` markers.
/// Returns each box with the char offset of its `-`, for click-to-toggle.
fn draw_checkboxes(
    ui: &egui::Ui,
    out: &egui::text_edit::TextEditOutput,
    src: &str,
    reveal: &Option<std::ops::RangeInclusive<usize>>,
    th: &live::Theme,
    bg: Color32,
) -> Vec<(egui::Rect, usize)> {
    let painter = ui.painter();
    let mut boxes = vec![];
    for (line, ch, done) in live::tasks(src) {
        if reveal.as_ref().is_some_and(|r| r.contains(&line)) {
            continue;
        }
        // the hidden '-' sits right after the gap
        let at = out
            .galley
            .pos_from_cursor(egui::text::CCursor::new(ch))
            .translate(out.galley_pos.to_vec2());
        let s = th.size * 0.85;
        let gap = th.size * live::TASK_W;
        let b = egui::Rect::from_center_size(
            egui::pos2(at.left() - gap + s / 2.0 + 1.0, at.center().y),
            egui::vec2(s, s),
        );
        if done {
            painter.rect_filled(b, 3.0, th.link);
            let pts = [
                b.lerp_inside(egui::vec2(0.22, 0.52)),
                b.lerp_inside(egui::vec2(0.42, 0.72)),
                b.lerp_inside(egui::vec2(0.78, 0.30)),
            ];
            painter.line(pts.to_vec(), Stroke::new(2.0, bg));
        } else {
            painter.rect_stroke(b, 3.0, Stroke::new(1.5, th.muted), egui::StrokeKind::Inside);
        }
        boxes.push((b.expand(3.0), ch));
    }
    boxes
}

/// Paint the math formulas over the gaps `live::layout` left for them.
pub(crate) fn draw_formulas(
    ui: &egui::Ui,
    galley: &egui::Galley,
    pos: egui::Pos2,
    th: &live::Theme,
) {
    for f in live::formulas(&galley.job, th) {
        let row = galley
            .pos_from_cursor(egui::text::CCursor::new(f.at))
            .translate(pos.to_vec2());
        let em = f.width / f.formula.size.x;
        let size = f.formula.size * em;
        let min = if f.block {
            let room = galley.job.wrap.max_width;
            egui::pos2(pos.x + (room - size.x) / 2.0, row.center().y - size.y / 2.0)
        } else {
            // text sits at the bottom of a row made taller by a formula
            let middle = if f.centered {
                row.center().y
            } else {
                row.bottom() - f.line_height / 2.0
            };
            let baseline = middle + th.baseline * em;
            let top = (baseline - f.formula.ascent * em).min(row.bottom() - size.y);
            egui::pos2(row.left() - f.gap, top)
        };
        ui.painter().image(
            f.formula.texture.id(),
            egui::Rect::from_min_size(min, size),
            egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
            th.text,
        );
    }
}

pub(crate) fn char_to_byte(s: &str, c: usize) -> usize {
    s.char_indices().nth(c).map_or(s.len(), |(b, _)| b)
}

/// Widest the text column gets before it is centred with side margins.
const MAX_TEXT_W: f32 = 720.0;

fn title_id() -> egui::Id {
    egui::Id::unique("notefy-title")
}

pub(crate) fn editor_id() -> egui::Id {
    egui::Id::unique("notefy-editor")
}

fn sel_menu_id() -> egui::Id {
    egui::Id::unique("notefy-sel-menu")
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::text::{CCursor, CCursorRange};

    #[test]
    fn cursor_survives_other_widgets_and_notes() {
        let dir = std::env::temp_dir().join(format!("notefy-cursor-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let (a, b) = (dir.join("a.md"), dir.join("b.md"));
        fs::write(&a, "hello world").unwrap();
        fs::write(&b, "other").unwrap();
        let mut app = Notefy::with_vault(dir.clone());
        let ctx = egui::Context::default();
        crate::theme::install_fonts(&ctx);
        let frame = |app: &mut Notefy, events: Vec<egui::Event>, modal: bool| {
            let input = egui::RawInput {
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                app.editor(ui);
                if modal {
                    egui::Modal::new(egui::Id::unique("m")).show(ui.ctx(), |ui| ui.label("x"));
                }
            });
            out.textures_delta.clear();
        };
        let focused = || ctx.memory(|m| m.has_focus(editor_id()));
        let at = |app: &Notefy| app.cursor_bytes(&ctx).0;
        let typed = |s: &str| vec![egui::Event::Text(s.into())];
        let blur = || ctx.memory_mut(|m| m.stop_text_input());

        app.open(a.clone());
        frame(&mut app, vec![], false);
        assert!(!focused()); // never typed here: don't grab the keyboard
        let mut st = egui::text_edit::TextEditState::default();
        st.cursor
            .set_char_range(Some(CCursorRange::one(CCursor::new(5))));
        st.store(&ctx, editor_id());
        ctx.memory_mut(|m| m.request_focus(editor_id()));
        frame(&mut app, vec![], false);
        frame(&mut app, vec![], false);

        // a button or popup took the focus: it comes back, and typing goes on in place
        blur();
        frame(&mut app, vec![], false);
        frame(&mut app, typed("!"), false);
        assert_eq!(app.buffer, "hello! world");

        // not while a dialog is open
        frame(&mut app, vec![], true);
        blur();
        for _ in 0..3 {
            frame(&mut app, vec![], true);
        }
        assert!(!focused());
        for _ in 0..3 {
            frame(&mut app, vec![], false);
        }
        assert!(focused());

        // each note has its own cursor, also after a rename
        app.open(b.clone());
        frame(&mut app, vec![], false);
        app.open(a.clone());
        frame(&mut app, vec![], false);
        assert_eq!(at(&app), 6);
        app.rename_current("c");
        frame(&mut app, vec![], false);
        assert_eq!(at(&app), 6);

        // Esc leaves the text for good
        let esc = egui::Event::Key {
            key: Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        };
        frame(&mut app, vec![], false);
        assert!(focused());
        frame(&mut app, vec![esc], false);
        frame(&mut app, vec![], false);
        assert!(!focused());
        app.dirty = false;
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn popup_offers_pdfs_and_tasks() {
        let dir = std::env::temp_dir().join(format!("notefy-linkpdf-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("Source")).unwrap();
        fs::create_dir_all(dir.join("Other")).unwrap();
        let note = dir.join("a.md");
        fs::write(&note, "").unwrap();
        for f in ["Source/My Paper.pdf", "Source/Twin.pdf", "Other/Twin.pdf"] {
            fs::write(dir.join(f), "").unwrap();
        }
        let mut app = Notefy::with_vault(dir.clone());
        let ctx = egui::Context::default();
        crate::theme::install_fonts(&ctx);
        let frame = |app: &mut Notefy, events: Vec<egui::Event>| {
            let input = egui::RawInput {
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| app.editor(ui));
            out.textures_delta.clear();
        };
        app.open(note);
        frame(&mut app, vec![]);
        ctx.memory_mut(|m| m.request_focus(editor_id()));
        frame(&mut app, vec![]);
        frame(&mut app, vec![egui::Event::Text("[[my pap".into())]);
        frame(&mut app, vec![]);
        assert_eq!(
            app.link.results,
            [Suggestion::File(dir.join("Source/My Paper.pdf"))]
        );
        let enter = egui::Event::Key {
            key: Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        };
        frame(&mut app, vec![enter.clone()]);
        assert_eq!(app.buffer, "[[My Paper.pdf]]");

        // tasks, too
        app.tasks = std::rc::Rc::new([crate::tasks::Task {
            name: "Write it".into(),
            status: crate::tasks::Status::Open,
        }]);
        frame(&mut app, vec![egui::Event::Text(" {wri".into())]);
        frame(&mut app, vec![]);
        assert_eq!(app.link.results.len(), 1);
        frame(&mut app, vec![enter]);
        assert_eq!(app.buffer, "[[My Paper.pdf]] {Write it}");

        // each of two with the same name gets a link that opens it
        for f in ["Source/Twin.pdf", "Other/Twin.pdf"] {
            let link = pdf_wikilink(&dir, &dir, &dir.join(f));
            let target = link.trim_matches(['[', ']']).split('|').next().unwrap();
            assert_eq!(find_pdf(&dir, &dir, target), Some(dir.join(f)), "{link}");
        }
        app.dirty = false;
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn popup_offers_canvas_spaces() {
        let dir = std::env::temp_dir().join(format!("notefy-spaces-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("Canvas")).unwrap();
        let note = dir.join("a.md");
        fs::write(&note, "").unwrap();
        let space = |n: &str| format!(r#"{{"kind":"space","points":[0,0,9,9],"text":"{n}"}}"#);
        let items = format!("{},{}", space("Logic gates"), space("Flow"));
        fs::write(
            dir.join("Canvas/Diagram.canvas"),
            format!(r#"{{"items":[{items}]}}"#),
        )
        .unwrap();
        let mut app = Notefy::with_vault(dir.clone());
        let ctx = egui::Context::default();
        crate::theme::install_fonts(&ctx);
        let frame = |app: &mut Notefy, events: Vec<egui::Event>| {
            let input = egui::RawInput {
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| app.editor(ui));
            out.textures_delta.clear();
        };
        let enter = egui::Event::Key {
            key: Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        };
        app.open(note);
        frame(&mut app, vec![]);
        ctx.memory_mut(|m| m.request_focus(editor_id()));
        frame(&mut app, vec![]);
        // by the space's name
        frame(&mut app, vec![egui::Event::Text("[[logic".into())]);
        frame(&mut app, vec![]);
        let logic = Suggestion::Space(dir.join("Canvas/Diagram.canvas"), "Logic gates".into());
        assert_eq!(app.link.results, [logic]);
        frame(&mut app, vec![enter.clone()]);
        assert_eq!(app.buffer, "![[Diagram.canvas#Logic gates]]");
        // after `Name.canvas#`: all of that canvas's spaces
        frame(
            &mut app,
            vec![egui::Event::Text("\n![[Diagram.canvas#".into())],
        );
        frame(&mut app, vec![]);
        assert_eq!(app.link.results.len(), 2);
        frame(&mut app, vec![enter]);
        assert_eq!(
            app.buffer,
            "![[Diagram.canvas#Logic gates]]\n![[Diagram.canvas#Logic gates]]"
        );
        app.dirty = false;
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn clicking_links_opens_or_creates_notes() {
        use egui::{Event as E, Modifiers, PointerButton, pos2, vec2};
        let root = std::env::temp_dir().join(format!("notefy-click-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("sub")).unwrap();
        let a = root.join("sub/a.md");
        let text = "first\n\n[[New one]]\n\n[text](Other%20one.md)\n";
        fs::write(&a, text).unwrap();
        let mut app = Notefy::with_vault(root.clone());
        let ctx = egui::Context::default();
        crate::theme::install_fonts(&ctx);
        let run = |app: &mut Notefy, events: Vec<E>| {
            let size = vec2(800.0, 600.0);
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| app.editor(ui));
            out.textures_delta.clear(); // egui panics on unhandled ones
            out.platform_output.cursor_icon
        };
        // press and release in frames of their own, like a real mouse
        let click = |app: &mut Notefy, pos| {
            let button = |pressed| E::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            run(app, vec![E::PointerMoved(pos)]);
            run(app, vec![button(true)]);
            run(app, vec![]);
            run(app, vec![button(false)]);
            for _ in 0..60 {
                run(app, vec![]); // so the next one is no double click
            }
        };
        let put_cursor = |app: &mut Notefy, at: usize| {
            ctx.memory_mut(|m| m.request_focus(editor_id()));
            let mut st =
                egui::text_edit::TextEditState::load(&ctx, editor_id()).unwrap_or_default();
            let range = CCursorRange::one(CCursor::new(at));
            st.cursor.set_char_range(Some(range));
            st.store(&ctx, editor_id());
            run(app, vec![]);
            run(app, vec![]);
        };
        for _ in 0..5 {
            run(&mut app, vec![]);
        }
        // the rows the hand cursor shows up on
        let mut rows = vec![];
        for y in (60..400).step_by(4) {
            let y = y as f32;
            let hand = run(&mut app, vec![E::PointerMoved(pos2(80.0, y))]);
            if hand == egui::CursorIcon::PointingHand && rows.last().is_none_or(|l| y - l > 30.0) {
                rows.push(y);
            }
        }
        assert_eq!(rows.len(), 2, "{rows:?}");
        let (wiki, md) = (pos2(80.0, rows[0] + 8.0), pos2(60.0, rows[1] + 8.0));

        // the empty space right of a link, and a link being edited: no note
        click(&mut app, pos2(600.0, wiki.y));
        put_cursor(&mut app, 11);
        click(&mut app, wiki);
        assert_eq!(app.current.as_ref(), Some(&a));
        assert!(!root.join("sub/New one.md").exists());

        // just typed: the cursor is right behind it
        let end = text.find("]]").unwrap() + 2;
        put_cursor(&mut app, end);
        click(&mut app, wiki);
        let new = root.join("sub/New one.md"); // next to a.md
        assert_eq!(app.current.as_ref(), Some(&new));
        assert!(new.exists() && !root.join("New one.md").exists());

        // again, now from a cursor elsewhere, and once more right after: it opens every time
        fs::write(&new, "kept").unwrap();
        for _ in 0..2 {
            app.open_new_tab(a.clone());
            put_cursor(&mut app, 0);
            click(&mut app, wiki);
            assert_eq!(app.current.as_ref(), Some(&new));
            app.open_new_tab(a.clone());
            run(&mut app, vec![]);
            click(&mut app, wiki);
            assert_eq!(app.current.as_ref(), Some(&new));
        }
        assert_eq!(fs::read_to_string(&new).unwrap(), "kept");

        app.open_new_tab(a.clone());
        put_cursor(&mut app, 0);
        click(&mut app, md);
        assert_eq!(app.current, Some(root.join("sub/Other one.md")));
        assert_eq!(fs::read_to_string(&a).unwrap(), text);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn long_titles_are_shown_whole() {
        let dir = std::env::temp_dir().join(format!("notefy-title-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let note = dir.join("a.md");
        fs::write(&note, "text").unwrap();
        let mut app = Notefy::with_vault(dir.clone());
        app.open(note);
        let ctx = egui::Context::default();
        crate::theme::install_fonts(&ctx);
        let run = |app: &mut Notefy, w: f32, events: Vec<egui::Event>| {
            // a response is told a frame late
            for events in [events, vec![]] {
                let size = egui::vec2(w, 600.0);
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                    events,
                    ..Default::default()
                };
                ctx.run_ui(input, |ui| app.editor(ui))
                    .textures_delta
                    .clear();
            }
            ctx.read_response(title_id()).unwrap().rect
        };
        let short = run(&mut app, 1100.0, vec![]);
        let long = "Why lichivi period is known as golden period";
        app.title_edit = long.into();
        let wide = run(&mut app, 1100.0, vec![]);
        assert!(wide.width() > short.width() && wide.right() <= 1100.0);
        assert_eq!(wide.height(), short.height()); // one line
        let narrow = run(&mut app, 500.0, vec![]);
        assert!(narrow.right() <= 500.0 && narrow.height() > 1.5 * short.height());

        // Enter renames and goes on to the text; no line break gets into the name
        ctx.memory_mut(|m| m.request_focus(title_id()));
        run(&mut app, 500.0, vec![]);
        run(&mut app, 500.0, vec![egui::Event::Paste("\n".into())]);
        assert!(!app.title_edit.contains('\n'));
        let enter = egui::Event::Key {
            key: Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        run(&mut app, 500.0, vec![enter]);
        assert!(dir.join(format!("{long}.md")).exists());
        assert_eq!(app.buffer, "text");
        assert!(ctx.memory(|m| m.has_focus(editor_id())));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn right_clicking_selection_bolds_and_searches() {
        use egui::{Event as E, Modifiers, PointerButton, pos2, text::CCursor, vec2};
        let dir = std::env::temp_dir().join(format!("notefy-selmenu-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let note = dir.join("a.md");
        fs::write(&note, "hello world").unwrap();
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
            let mut out = ctx.run_ui(input, |ui| app.editor(ui));
            out.textures_delta.clear();
            out.platform_output
        };
        let click = |app: &mut Notefy, pos, button| {
            let ev = |pressed| E::PointerButton {
                pos,
                button,
                pressed,
                modifiers: Modifiers::NONE,
            };
            run(app, vec![E::PointerMoved(pos)]);
            run(app, vec![ev(true)]);
            run(app, vec![ev(false)]);
        };
        let select = |app: &mut Notefy, a, b| {
            ctx.memory_mut(|m| m.request_focus(editor_id()));
            let mut st =
                egui::text_edit::TextEditState::load(&ctx, editor_id()).unwrap_or_default();
            let range = CCursorRange::two(CCursor::new(a), CCursor::new(b));
            st.cursor.set_char_range(Some(range));
            st.store(&ctx, editor_id());
            run(app, vec![]);
            run(app, vec![]);
        };
        app.open(note);
        run(&mut app, vec![]);

        // no selection: right-click does not open the menu
        click(&mut app, pos2(80.0, 110.0), PointerButton::Secondary);
        assert!(app.sel_menu.is_none());

        // select "hello", right-click preserves the selection and opens the menu
        select(&mut app, 0, 5);
        click(&mut app, pos2(80.0, 110.0), PointerButton::Secondary);
        assert!(app.sel_menu.is_some());
        let menu_rect = ctx.memory(|m| m.area_rect(sel_menu_id())).unwrap();
        // click "Bold" (top button in the menu)
        click(
            &mut app,
            pos2(menu_rect.center().x, menu_rect.top() + 14.0),
            PointerButton::Primary,
        );
        assert_eq!(app.buffer, "**hello** world");
        assert!(app.sel_menu.is_none());

        // select "world", right-click and choose "Web search" (bottom button)
        select(&mut app, 10, 15);
        click(&mut app, pos2(80.0, 110.0), PointerButton::Secondary);
        assert!(app.sel_menu.is_some());
        let menu_rect = ctx.memory(|m| m.area_rect(sel_menu_id())).unwrap();
        let out = {
            let pos = pos2(menu_rect.center().x, menu_rect.bottom() - 14.0);
            let ev = |pressed| E::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            run(&mut app, vec![E::PointerMoved(pos)]);
            run(&mut app, vec![ev(true)]);
            run(&mut app, vec![ev(false)])
        };
        assert!(app.sel_menu.is_none());
        let opened_search = !app.pdfs.is_empty()
            || out.commands.iter().any(|c| {
                matches!(c, egui::OutputCommand::OpenUrl(u) if u.url == "https://duckduckgo.com/?q=world")
            });
        assert!(opened_search);

        // in reading mode, Bold is disabled and changes nothing
        app.toggle_reading();
        select(&mut app, 10, 15);
        click(&mut app, pos2(80.0, 110.0), PointerButton::Secondary);
        let menu_rect = ctx.memory(|m| m.area_rect(sel_menu_id())).unwrap();
        click(
            &mut app,
            pos2(menu_rect.center().x, menu_rect.top() + 14.0),
            PointerButton::Primary,
        );
        assert_eq!(app.buffer, "**hello** world");

        app.dirty = false;
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn click_in_wrapped_table_cell_puts_cursor_there() {
        let dir = std::env::temp_dir().join(format!("notefy-table-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let note = dir.join("t.md");
        let body = "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu xi pi";
        fs::write(&note, format!("| A | B |\n|---|---|\n| x | {body} |")).unwrap();
        let mut app = Notefy::with_vault(dir.clone());
        let ctx = egui::Context::default();
        crate::theme::install_fonts(&ctx);
        let frame = |app: &mut Notefy, events: Vec<egui::Event>| {
            let input = egui::RawInput {
                events,
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(500.0, 600.0),
                )),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| app.editor(ui));
            out.textures_delta.clear();
            out
        };
        app.open(note);
        frame(&mut app, vec![]);
        let out = frame(&mut app, vec![]);
        // the wrapping cell is painted on its own: find it among the shapes
        let (pos, galley) = out
            .shapes
            .iter()
            .find_map(|c| match &c.shape {
                egui::Shape::Text(t) if t.galley.job.text == body => {
                    Some((t.pos, t.galley.clone()))
                }
                _ => None,
            })
            .expect("cell painted wrapped");
        assert!(galley.rows.len() > 1);
        let g = body.find("gamma").unwrap();
        let at = pos
            + galley
                .pos_from_cursor(CCursor::new(g))
                .left_center()
                .to_vec2()
            + egui::vec2(1.0, 0.0);
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        frame(&mut app, vec![egui::Event::PointerMoved(at)]);
        frame(&mut app, vec![button(true)]);
        frame(&mut app, vec![button(false)]);
        frame(&mut app, vec![]);
        let want = app.buffer.find("gamma").unwrap();
        assert_eq!(app.cursor_bytes(&ctx), (want, want));
        // typing goes there, the row stays a painted grid row
        frame(&mut app, vec![egui::Event::Text("Z".into())]);
        assert!(app.buffer.contains("beta Zgamma"));
        app.dirty = false;
        let _ = fs::remove_dir_all(&dir);
    }
}
