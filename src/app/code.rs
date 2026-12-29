//! Code blocks in notes (▶ Run / ⤢ Open on the fence, the output painted under the block) and
//! the code tab: a VS Code-like editor for a block's file in `codes/`, saved back into the note.

use super::editor::char_to_byte;
use super::widgets::{ICON_BTN, icon_button_at};

use super::*;
use crate::code::{self, Run};
use eframe::egui::{FontId, Pos2, Rect, Sense, TextEdit, Vec2, pos2, vec2};

/// `icon_button_at` with the pointing hand: over the note it would show the text cursor.
fn button_at(ui: &mut egui::Ui, r: Rect, icon: &str, tip: &str, on: bool) -> egui::Response {
    icon_button_at(ui, r, icon, tip, on).on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// What a click on a code block's buttons asks for, done after the editor is drawn.
pub(crate) enum CodeAction {
    Run(PathBuf),
    Stop(PathBuf),
    Open(PathBuf),
    Clear(PathBuf),
}

const OUT_FONT: f32 = 13.0;
const OUT_LINE: f32 = OUT_FONT * 1.4;
/// Most output lines shown under a block in a note (the code tab shows all of it).
const OUT_LINES: usize = 12;
const OUT_HEAD: f32 = 26.0;
/// A code block in a note: body, header and border (VS Code's dark editor).
const CODE_BG: Color32 = Color32::from_rgb(0x1a, 0x1a, 0x1a);
const CODE_BORDER: Color32 = Color32::from_rgb(0x2c, 0x2c, 0x2c);
const CODE_BTN_BG: Color32 = Color32::from_rgb(0x2a, 0x2a, 0x2a);
/// Side of a code block's header buttons.
const BTN: f32 = 26.0;
/// VS Code's terminal and editor backgrounds.
const TERMINAL_BG: Color32 = Color32::from_rgb(0x18, 0x18, 0x18);
const EDITOR_BG: Color32 = Color32::from_rgb(0x1f, 0x1f, 0x1f);
use eframe::egui::Color32;

fn code_id() -> egui::Id {
    egui::Id::unique("notefy-code")
}

/// Height of the output panel of a run, in a note.
fn out_height(run: &Run) -> f32 {
    // while it reads, the line after the last newline holds the cursor
    let lines = match run.reading() {
        true => run.out.split('\n').count(),
        false => run.out.lines().count(),
    };
    OUT_HEAD + lines.clamp(1, OUT_LINES) as f32 * OUT_LINE + 12.0
}

/// What keys typed in a terminal ask for.
enum Term {
    /// Enter: this line goes to the program's `input()`.
    Send(String),
    /// Ctrl+C.
    Stop,
}

fn term_id(file: &Path) -> egui::Id {
    egui::Id::unique(("code-terminal", file))
}

/// A terminal for `run`, painted at `at`, `width` wide (clipped to `clip`): its output (the
/// last `tail` lines), then what is being typed, then a block cursor. A click gives it the
/// keyboard; while the program reads, keys typed go into `typed` (Enter sends, Backspace,
/// Ctrl+V, Ctrl+C stops). Plain pipes, so the same on Windows and Linux. Gives its height.
#[allow(clippy::too_many_arguments)]
fn terminal(
    ui: &mut egui::Ui,
    at: Pos2,
    width: f32,
    clip: Rect,
    run: &Run,
    tail: usize,
    typed: &mut String,
    id: egui::Id,
    keys: &mut Vec<Term>,
) -> f32 {
    let ctx = ui.ctx().clone();
    let focused = ctx.memory(|m| m.has_focus(id));
    if focused && run.reading() {
        ctx.input_mut(|i| {
            i.events.retain(|e| match e {
                egui::Event::Text(t) => {
                    typed.push_str(t);
                    false
                }
                egui::Event::Paste(t) => {
                    for (k, part) in t.split('\n').enumerate() {
                        if k > 0 {
                            keys.push(Term::Send(std::mem::take(typed)));
                        }
                        typed.push_str(part.trim_end_matches('\r'));
                    }
                    false
                }
                egui::Event::Key {
                    key, pressed: true, ..
                } if matches!(key, Key::Enter | Key::Backspace) => {
                    match key {
                        Key::Enter => keys.push(Term::Send(std::mem::take(typed))),
                        _ => drop(typed.pop()),
                    }
                    false
                }
                egui::Event::Copy => {
                    keys.push(Term::Stop);
                    false
                }
                _ => true,
            })
        });
    }
    let font = FontId::monospace(OUT_FONT);
    let mut text = last_lines(&run.out, tail).to_string();
    if focused && run.reading() {
        text.push_str(typed);
    }
    let text_color = DARK.text;
    let galley = ui.painter().layout(text, font.clone(), text_color, width);
    let h = galley.size().y.max(OUT_LINE);
    let resp = ui
        .interact(Rect::from_min_size(at, vec2(width, h)), id, Sense::click())
        .on_hover_cursor(egui::CursorIcon::Text);
    if resp.clicked() {
        resp.request_focus();
    }
    let painter = ui.painter().with_clip_rect(clip);
    if run.reading() {
        let chars = galley.text().chars().count();
        let end = galley
            .pos_from_cursor(egui::text::CCursor::new(chars))
            .translate(at.to_vec2());
        let w = ctx.fonts_mut(|f| f.glyph_width(&font, 'M'));
        let cell = Rect::from_min_size(end.min, vec2(w, end.height()));
        if focused {
            // blinks, like a terminal's
            if ctx.input(|i| i.time) % 1.0 < 0.6 {
                painter.rect_filled(cell, 1.0, text_color.gamma_multiply(0.8));
            }
            ctx.request_repaint_after(std::time::Duration::from_millis(300));
        } else {
            painter.rect_stroke(
                cell,
                1.0,
                Stroke::new(1.0, DARK.muted),
                egui::StrokeKind::Inside,
            );
        }
    }
    painter.galley(at, galley, text_color);
    h
}

/// The output's last `n` lines.
fn last_lines(out: &str, n: usize) -> &str {
    let mut at = out.trim_end_matches('\n').len();
    for _ in 0..n {
        match out[..at].rfind('\n') {
            Some(i) => at = i,
            None => return out,
        }
    }
    &out[at + 1..]
}

impl Notefy {
    /// Take in the output of running programs; keep drawing while any runs.
    fn poll_runs(&mut self, ctx: &egui::Context) {
        for r in self.runs.values_mut() {
            r.poll();
        }
        if self.runs.values().any(|r| r.done.is_none()) {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
    }

    /// Room for the output under each block of the open note (`live::Theme::code_out`).
    pub(crate) fn code_gaps(&mut self, ctx: &egui::Context) -> std::rc::Rc<HashMap<usize, f32>> {
        self.poll_runs(ctx);
        let Some(note) = &self.current else {
            return Default::default();
        };
        let gaps = code::block_files(&self.vault, note, &self.buffer)
            .into_iter()
            .filter_map(|(b, f)| Some((b.n, out_height(self.runs.get(&f)?))))
            .collect();
        std::rc::Rc::new(gaps)
    }

    /// Draw the open note's code blocks as editor panels: the background (into the shape
    /// slot `bg`, reserved before the text so it lies under it), a header with ▶ Run / ⤢ Open
    /// for runnable blocks, line numbers, and the output under the block. A click is left in
    /// `code_action`.
    pub(crate) fn draw_code_blocks(
        &mut self,
        ui: &mut egui::Ui,
        galley: &egui::Galley,
        pos: Pos2,
        bg: egui::layers::ShapeIdx,
    ) {
        let p = self.pal();
        let width = galley.job.wrap.max_width;
        let row_of = |byte: usize| {
            let ch = self.buffer[..byte].chars().count();
            galley
                .pos_from_cursor(egui::text::CCursor::new(ch))
                .translate(pos.to_vec2())
        };
        let files: HashMap<usize, PathBuf> = self
            .current
            .as_ref()
            .map(|note| code::block_files(&self.vault, note, &self.buffer))
            .unwrap_or_default()
            .into_iter()
            .map(|(b, f)| (b.n, f))
            .collect();
        let mut under = vec![];
        let mut action = None;
        let mut copied = false;
        let mut typed_keys = vec![];
        for b in crate::live::code_blocks(&self.buffer) {
            // the header is the fence's row: its last char is the newline before the code
            let head = row_of(b.code.start.saturating_sub(1));
            let close = row_of(b.code.end);
            let panel =
                Rect::from_x_y_ranges(pos.x..=pos.x + width, head.top() + 2.0..=close.top() + 6.0);
            let header = Rect::from_x_y_ranges(panel.x_range(), panel.top()..=head.bottom());
            let run = files.get(&b.n).and_then(|f| self.runs.get(f));
            // the output, when shown, joins the panel's bottom edge
            let joined = run.is_some_and(|r| close.height() >= out_height(r));
            let bottom = if joined { 0 } else { 8 };
            let body_round = egui::CornerRadius {
                nw: 8,
                ne: 8,
                sw: bottom,
                se: bottom,
            };
            under.push(egui::Shape::rect_filled(panel, body_round, CODE_BG));
            under.push(egui::Shape::rect_stroke(
                panel,
                body_round,
                Stroke::new(1.0, CODE_BORDER),
                egui::StrokeKind::Inside,
            ));
            // buttons on the header's right, each on a little square of its own
            let mut x = header.right() - 10.0 - BTN;
            let exporting = self.exporting;
            let mut button = |ui: &mut egui::Ui, icon: &str, tip: &str| {
                if exporting {
                    return false; // no use on paper
                }
                let r =
                    Rect::from_min_size(pos2(x, header.center().y - BTN / 2.0), Vec2::splat(BTN));
                x -= BTN + 6.0;
                ui.painter().rect_filled(r, 6.0, CODE_BTN_BG);
                button_at(ui, r, icon, tip, false).clicked()
            };
            if button(ui, icon::COPY, "Copy") {
                ui.ctx()
                    .copy_text(code::dedent(&self.buffer[b.code.clone()]));
                copied = true;
            }
            let Some(file) = files.get(&b.n) else {
                continue; // not a language that runs: Copy only
            };
            if run.is_some_and(|r| r.done.is_none()) {
                if button(ui, icon::STOP, "Stop") {
                    action = Some(CodeAction::Stop(file.clone()));
                }
            } else if button(ui, icon::PLAY, "Run") {
                action = Some(CodeAction::Run(file.clone()));
            }
            let name = file.file_name().unwrap_or_default().to_string_lossy();
            if button(ui, icon::OPEN_EXTERNAL, &format!("Open {name} in a tab")) {
                action = Some(CodeAction::Open(file.clone()));
            }
            let Some(run) = run else {
                continue;
            };
            // the output, joined under the panel, in the room left on the closing fence's row
            // (none while that line is edited)
            let h = out_height(run);
            if close.height() < h {
                continue;
            }
            let rect = Rect::from_min_size(pos2(pos.x, panel.bottom()), vec2(width, h));
            let round = egui::CornerRadius {
                nw: 0,
                ne: 0,
                sw: 8,
                se: 8,
            };
            under.push(egui::Shape::rect_filled(rect, round, TERMINAL_BG));
            under.push(egui::Shape::rect_stroke(
                rect,
                round,
                Stroke::new(1.0, CODE_BORDER),
                egui::StrokeKind::Inside,
            ));
            let top = Rect::from_min_size(rect.min, vec2(width, OUT_HEAD));
            let status = run.done.as_deref().unwrap_or("Running…");
            let ok = matches!(run.done.as_deref(), Some("Done") | None);
            ui.painter().text(
                top.left_center() + vec2(12.0, 0.0),
                egui::Align2::LEFT_CENTER,
                format!("{}  OUTPUT · {status}", icon::TERMINAL),
                FontId::proportional(12.0),
                if ok { p.muted } else { crate::live::SYNTAX[1] },
            );
            let clear =
                Rect::from_center_size(pos2(top.right() - 16.0, top.center().y), Vec2::splat(20.0));
            if !exporting && button_at(ui, clear, icon::CLOSE, "Clear output", false).clicked() {
                action = Some(CodeAction::Clear(file.clone()));
            }
            let mut keys = vec![];
            terminal(
                ui,
                pos2(rect.left() + 12.0, top.bottom()),
                width - 24.0,
                rect.shrink(2.0),
                run,
                OUT_LINES,
                &mut self.code_input,
                term_id(file),
                &mut keys,
            );
            typed_keys.extend(keys.into_iter().map(|k| (file.clone(), k)));
        }
        for (file, key) in typed_keys {
            self.term_key(&file, key);
        }
        ui.painter().set(bg, egui::Shape::Vec(under));
        if copied {
            self.flash("Copied");
        }
        if action.is_some() {
            self.code_action = action;
        }
    }

    /// Do what a key typed in `file`'s terminal asked for.
    fn term_key(&mut self, file: &Path, key: Term) {
        if let Some(r) = self.runs.get_mut(file) {
            match key {
                Term::Send(line) => r.send(&line),
                Term::Stop => r.stop(),
            }
        }
    }

    /// Do what a code block's button asked for.
    pub(crate) fn code_act(&mut self, ctx: &egui::Context, action: CodeAction) {
        match action {
            CodeAction::Run(file) => {
                self.store_code();
                // a code tab runs what it shows
                if self.current.as_ref() == Some(&file) {
                    self.save();
                }
                self.runs.insert(file.clone(), code::run(&file, ctx));
                // typing goes to the program right away, like in a terminal
                self.code_input.clear();
                ctx.memory_mut(|m| m.request_focus(term_id(&file)));
            }
            CodeAction::Stop(file) => {
                if let Some(r) = self.runs.get(&file) {
                    r.stop();
                }
            }
            CodeAction::Clear(file) => {
                self.runs.remove(&file);
            }

            CodeAction::Open(file) => {
                self.store_code();
                if let Some(note) = self.current.clone() {
                    self.code_note.insert(file.clone(), note);
                }
                self.open_new_tab(file);
            }
        }
    }

    /// Write the open note's runnable blocks to their files in `codes/`.
    pub(crate) fn store_code(&mut self) {
        let Some(note) = self.current.clone().filter(|p| is_md(p)) else {
            return;
        };
        match code::store(&self.vault, &note, &self.buffer) {
            Ok(written) => written.iter().for_each(|f| self.cloud_push(f)),
            Err(e) => self.flash(format!("Can't store code: {e}")),
        }
    }

    /// After the code tab saved `file`: put its code back into the block of the note it came
    /// from. shortcut: that note is known only when the tab was opened from it this session.
    pub(crate) fn code_to_note(&mut self, file: &Path) {
        let Some(note) = self.code_note.get(file).cloned() else {
            return;
        };
        let Ok(src) = fs::read_to_string(&note) else {
            return;
        };
        if let Some(new) = code::put_back(&self.vault, &note, &src, file, &self.buffer) {
            match fs::write(&note, new) {
                Ok(_) => self.cloud_push(&note),
                Err(e) => self.flash(format!("Can't update {}: {e}", note.display())),
            }
        }
    }

    /// The code tab: toolbar, editor with line numbers, output panel.
    pub(crate) fn code_view(&mut self, ui: &mut egui::Ui) {
        let Some(file) = self.current.clone() else {
            return;
        };
        let p = self.pal();
        let ctx = ui.ctx().clone();
        self.poll_runs(&ctx);
        let mut action = None;

        // toolbar: where the file is, Run / Stop
        egui::Panel::top("code-bar")
            .exact_size(36.0)
            .frame(
                egui::Frame::new()
                    .fill(p.bg)
                    .inner_margin(Margin::symmetric(12, 0)),
            )
            .show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    let rel = file.strip_prefix(&self.vault).unwrap_or(&file);
                    ui.label(
                        egui::RichText::new(rel.to_string_lossy().replace(['\\', '/'], " › "))
                            .color(p.muted)
                            .size(13.0),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let running = self.runs.get(&file).is_some_and(|r| r.done.is_none());
                        let (glyph, tip) = if running {
                            (icon::STOP, "Stop")
                        } else {
                            (icon::PLAY, "Run (Ctrl+Enter)")
                        };
                        let (r, _) = ui.allocate_exact_size(Vec2::splat(ICON_BTN), Sense::hover());
                        if button_at(ui, r, glyph, tip, false).clicked() {
                            action = Some(if running {
                                CodeAction::Stop(file.clone())
                            } else {
                                CodeAction::Run(file.clone())
                            });
                        }
                    });
                });
            });

        // output, like VS Code's terminal panel
        let mut keys = vec![];
        if let Some(run) = self.runs.get(&file) {
            egui::Panel::bottom("code-output")
                .resizable(true)
                .default_size(180.0)
                .size_range(60.0..=600.0)
                .frame(
                    egui::Frame::new()
                        .fill(TERMINAL_BG)
                        .inner_margin(Margin::symmetric(12, 6)),
                )
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let status = run.done.as_deref().unwrap_or("Running…");
                        ui.label(
                            egui::RichText::new(format!("{}  OUTPUT · {status}", icon::TERMINAL))
                                .size(12.0)
                                .color(p.muted),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let (r, _) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::hover());
                            if button_at(ui, r, icon::CLEAR, "Clear output", false).clicked() {
                                action = Some(CodeAction::Clear(file.clone()));
                            }
                        });
                    });
                    egui::ScrollArea::vertical()
                        .auto_shrink(false)
                        .stick_to_bottom(true)
                        .show(ui, |ui| {
                            let (at, w) = (ui.cursor().min, ui.available_width());
                            let clip = ui.clip_rect();
                            let id = term_id(&file);
                            let input = &mut self.code_input;
                            let h =
                                terminal(ui, at, w, clip, run, usize::MAX, input, id, &mut keys);
                            ui.allocate_space(vec2(w, h));
                        });
                });
        }

        for key in keys {
            self.term_key(&file, key);
        }

        // keys the editor handles itself, taken before the TextEdit sees them
        let focused = ctx.memory(|m| m.has_focus(code_id()));
        let mut st = egui::text_edit::TextEditState::load(&ctx, code_id()).unwrap_or_default();
        let sel = st.cursor.char_range().map(|r| {
            let (a, b) = (r.primary.index.0, r.secondary.index.0);
            (a.min(b), a.max(b))
        });
        let lang = code::lang_of(&file).unwrap_or(&code::PYTHON);
        if focused && let Some((a, b)) = sel {
            use egui::Modifiers as M;
            let (tab, untab, enter, comment, run) = ctx.input_mut(|i| {
                (
                    i.consume_key(M::NONE, Key::Tab),
                    i.consume_key(M::SHIFT, Key::Tab),
                    i.consume_key(M::NONE, Key::Enter),
                    i.consume_key(M::COMMAND, Key::Slash),
                    i.consume_key(M::COMMAND, Key::Enter),
                )
            });
            let edited = if tab || untab {
                Some(code::indent(&self.buffer, a, b, untab))
            } else if comment {
                Some(code::toggle_comment(&self.buffer, a, b, lang.comment))
            } else if enter {
                let at = char_to_byte(&self.buffer, a);
                let (mut t, _) = (self.buffer.clone(), 0);
                t.replace_range(at..char_to_byte(&self.buffer, b), "");
                let (t, c) = code::new_line(&t, a, lang.opens);
                Some((t, c, c))
            } else {
                None
            };
            if let Some((t, na, nb)) = edited {
                self.buffer = t;
                self.dirty = true;
                self.last_edit = std::time::Instant::now();
                st.cursor.set_char_range(Some(egui::text::CCursorRange::two(
                    egui::text::CCursor::new(na),
                    egui::text::CCursor::new(nb),
                )));
                st.clone().store(&ctx, code_id());
            }
            if run {
                action = Some(CodeAction::Run(file.clone()));
            }
        }

        let mut layouter = |ui: &egui::Ui, text: &dyn egui::TextBuffer, _wrap: f32| {
            let mut job = egui::text::LayoutJob::default();
            let base = egui::TextFormat {
                font_id: FontId::monospace(14.0),
                color: p.text,
                line_height: Some(14.0 * 1.5),
                ..Default::default()
            };
            for line in text.as_str().split_inclusive('\n') {
                let mut at = 0;
                for (r, tok) in crate::live::code_spans(lang.name, line) {
                    job.append(&line[at..r.start], 0.0, base.clone());
                    let f = egui::TextFormat {
                        color: crate::live::SYNTAX[tok as usize],
                        ..base.clone()
                    };
                    job.append(&line[r.clone()], 0.0, f);
                    at = r.end;
                }
                job.append(&line[at..], 0.0, base.clone());
            }
            job.wrap.max_width = f32::INFINITY; // code doesn't wrap: it scrolls sideways
            ui.fonts_mut(|f| f.layout_job(job))
        };

        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(EDITOR_BG))
            .show(ui, |ui| {
                egui::ScrollArea::both().auto_shrink(false).show(ui, |ui| {
                    ui.horizontal_top(|ui| {
                        const GUTTER: f32 = 56.0;
                        let (gutter, _) = ui.allocate_exact_size(vec2(GUTTER, 0.0), Sense::hover());
                        let out = TextEdit::multiline(&mut self.buffer)
                            .id(code_id())
                            .frame(egui::Frame::NONE)
                            .margin(Margin::symmetric(0, 8))
                            .lock_focus(true)
                            .desired_width(f32::INFINITY)
                            .desired_rows(40)
                            .layouter(&mut layouter)
                            .show(ui);
                        if out.response.response.changed() {
                            self.dirty = true;
                            self.last_edit = std::time::Instant::now();
                        }
                        // line numbers, the cursor's line brighter, and a band on it
                        let caret_row = out.cursor_range.map(|c| {
                            out.galley
                                .pos_from_cursor(c.primary)
                                .translate(out.galley_pos.to_vec2())
                        });
                        let painter = ui.painter();
                        for (i, row) in out.galley.rows.iter().enumerate() {
                            let r = row.rect().translate(out.galley_pos.to_vec2());
                            let here = caret_row
                                .is_some_and(|c| (c.center().y - r.center().y).abs() < 1.0);
                            if here {
                                let band = Rect::from_x_y_ranges(
                                    gutter.left()..=ui.clip_rect().right(),
                                    r.y_range(),
                                );
                                painter.rect_filled(band, 0.0, Color32::from_white_alpha(6));
                            }
                            painter.text(
                                pos2(gutter.right() - 16.0, r.center().y),
                                egui::Align2::RIGHT_CENTER,
                                (i + 1).to_string(),
                                FontId::monospace(13.0),
                                if here {
                                    p.text
                                } else {
                                    p.muted.gamma_multiply(0.7)
                                },
                            );
                        }
                    });
                });
            });
        if let Some(a) = action {
            self.code_act(&ctx, a);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_tail() {
        assert_eq!(last_lines("a\nb\nc\n", 2), "b\nc\n");
        assert_eq!(last_lines("a", 3), "a");
    }

    #[test]
    fn run_from_note_and_edit_in_a_tab() {
        let dir = std::env::temp_dir().join(format!("notefy-codetab-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let note = dir.join("n.md");
        fs::write(&note, "Try:\n~~~python\nprint('hi')\n~~~\nend\n").unwrap();
        let mut app = Notefy::with_vault(dir.clone());
        let ctx = egui::Context::default();
        crate::theme::install_fonts(&ctx);
        let frame = |app: &mut Notefy| {
            let mut out = ctx.run_ui(Default::default(), |ui| app.editor(ui));
            out.textures_delta.clear();
        };
        app.open(note.clone());
        frame(&mut app);
        let file = dir.join("codes/python/n 1.py");
        app.code_act(&ctx, CodeAction::Run(file.clone()));
        assert_eq!(fs::read_to_string(&file).unwrap(), "print('hi')\n");
        if std::process::Command::new("python3")
            .arg("-V")
            .output()
            .is_ok()
        {
            for _ in 0..200 {
                frame(&mut app);
                if app.runs[&file].done.is_some() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            assert_eq!(app.runs[&file].out, "hi\n");
            assert!(app.code_gaps.contains_key(&0)); // room left under the block
        }
        // opened in a code tab; what is typed there goes back into the note
        app.code_act(&ctx, CodeAction::Open(file.clone()));
        assert_eq!(
            (app.view(), app.current.clone()),
            (Some(View::Code), Some(file.clone()))
        );
        app.buffer = "print('bye')".into();
        app.dirty = true;
        app.save();
        assert_eq!(fs::read_to_string(&file).unwrap(), "print('bye')");
        assert_eq!(
            fs::read_to_string(&note).unwrap(),
            "Try:\n~~~python\nprint('bye')\n~~~\nend\n"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn terminal_takes_typed_input() {
        if std::process::Command::new("python3")
            .arg("-V")
            .output()
            .is_err()
        {
            return;
        }
        let dir = std::env::temp_dir().join(format!("notefy-term-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let note = dir.join("n.md");
        fs::write(&note, "~~~python t.py\nprint('hi', input('Name: '))\n~~~\n").unwrap();
        let mut app = Notefy::with_vault(dir.clone());
        let ctx = egui::Context::default();
        crate::theme::install_fonts(&ctx);
        let frame = |app: &mut Notefy, events: Vec<egui::Event>| {
            let input = egui::RawInput {
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| app.code_view(ui));
            out.textures_delta.clear();
        };
        let file = dir.join("codes/python/t.py");
        app.open(note);
        app.store_code();
        app.code_act(&ctx, CodeAction::Open(file.clone()));
        app.code_act(&ctx, CodeAction::Run(file.clone()));
        let wait = |app: &mut Notefy, until: &dyn Fn(&Run) -> bool| {
            for _ in 0..200 {
                frame(app, vec![]);
                if until(&app.runs[&file]) {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            panic!("timed out: {:?}", app.runs[&file].out);
        };
        wait(&mut app, &|r| r.out == "Name: "); // the prompt shows before a newline
        let enter = egui::Event::Key {
            key: Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        };
        frame(&mut app, vec![egui::Event::Text("bob".into()), enter]);
        wait(&mut app, &|r| r.done.is_some());
        assert_eq!(app.runs[&file].out, "Name: bob\nhi bob\n");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn icons_are_in_the_font() {
        let ctx = egui::Context::default();
        crate::theme::install_fonts(&ctx);
        let mut out = ctx.run_ui(Default::default(), |_| {});
        out.textures_delta.clear(); // egui panics on unhandled ones
        for i in [
            icon::PLAY,
            icon::STOP,
            icon::OPEN_EXTERNAL,
            icon::TERMINAL,
            icon::CLEAR,
        ] {
            let c = i.chars().next().unwrap();
            assert!(
                ctx.fonts_mut(|f| f.has_glyph(&FontId::proportional(16.0), c)),
                "{c:?}"
            );
        }
    }
}
