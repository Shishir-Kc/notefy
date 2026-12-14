//! "Your AI Companion", in a tab of its own: a chat with a local model, Claude (Claude Code) or
//! OpenCode about the whole vault. What it may do is the mode (`Access`: read only, edit notes,
//! ask first with Allow / Deny cards, YOLO); "Save as note" turns an answer into a note. The
//! engine is `crate::companion`.

use super::pdf_pane::Pane;
use super::widgets::icon_button;
use super::*;
use crate::{
    companion::{self, Access, Ask, Event, FileOp, Found, Provider, Running, Settings},
    icon,
};
use eframe::egui::{Align, Layout, RichText, TextEdit, vec2};

/// The chat panel's state.
pub(crate) struct Companion {
    pub(crate) settings: Settings,
    /// What this computer has (`None` = still looking).
    found: Option<Found>,
    finding: Option<Receiver<Found>>,
    chat: Vec<Turn>,
    input: String,
    /// The question being answered.
    running: Option<Running>,
    /// The Claude Code / OpenCode conversation the chat continues.
    session: Option<String>,
    scroll_down: bool,
    /// "Good afternoon", over an empty chat.
    greeting: String,
    /// `@` suggestions: the files matching what follows the `@`.
    mention: Vec<PathBuf>,
    /// The highlighted suggestion.
    mention_sel: usize,
    /// The `@query` being typed, as bytes of `input` (what a pick replaces).
    mention_span: Option<(usize, usize)>,
    /// The query the suggestions are for.
    mention_q: Option<String>,
    /// The `@` whose suggestions Esc closed.
    mention_dismissed: Option<usize>,
}

/// A question and its answer.
#[derive(Default)]
struct Turn {
    question: String,
    answer: String,
    /// What the AI looked at, in order.
    activity: Vec<String>,
    error: Option<String>,
    done: bool,
    by: Option<Provider>,
    /// What Claude Code asked to do (Ask mode), in order.
    requests: Vec<Request>,
    /// Folders and moves OpenCode asked for, each done by Notefy on a click.
    ops: Vec<OpCard>,
}

/// A folder or move to approve: `None` until clicked, then what happened.
struct OpCard {
    op: FileOp,
    result: Option<Result<String, String>>,
}

/// A permission request shown as an Allow / Deny card.
struct Request {
    id: String,
    tool: String,
    /// The command, or what it would change.
    detail: String,
    input: serde_json::Value,
    /// `None` until answered.
    allowed: Option<bool>,
}

impl Default for Companion {
    fn default() -> Self {
        Self {
            settings: Settings::load(),
            found: None,
            finding: None,
            chat: vec![],
            input: String::new(),
            running: None,
            session: None,
            scroll_down: false,
            greeting: companion::greeting(),
            mention: vec![],
            mention_sel: 0,
            mention_span: None,
            mention_q: None,
            mention_dismissed: None,
        }
    }
}

/// What was clicked in the panel, applied after drawing.
enum Action {
    Send,
    Stop,
    NewChat,
    Choose(Provider),
    Save(usize),
    Copy(usize),
    Recheck,
    /// An `@` suggestion was clicked.
    Tag(usize),
    /// A new mode was picked.
    Mode(Access),
    /// Request `.0` of the running turn was allowed (`true`) or denied.
    Answer(usize, bool),
    /// Folder / move `.1` of turn `.0` was approved (`true`) or skipped.
    FileOp(usize, usize, bool),
    /// A link in an answer was clicked.
    Link(crate::live::LinkHit),
}

impl Companion {
    /// Look for the providers again (on opening the tab, and on Recheck).
    pub(crate) fn detect(&mut self, ctx: &egui::Context) {
        let ctx = ctx.clone();
        self.finding = Some(companion::detect(move || ctx.request_repaint()));
    }

    /// Take what arrived from the worker threads.
    fn poll(&mut self) {
        if let Some(rx) = &self.finding
            && let Ok(f) = rx.try_recv()
        {
            self.found = Some(f);
            self.finding = None;
            self.fit_model();
        }
        let Some(run) = &self.running else { return };
        let Some(turn) = self.chat.last_mut() else {
            return;
        };
        while let Ok(e) = run.rx.try_recv() {
            self.scroll_down = true;
            match e {
                Event::Text(t) => turn.answer.push_str(&t),
                Event::Break => {
                    if !turn.answer.is_empty() && !turn.answer.ends_with("\n\n") {
                        turn.answer.push_str("\n\n");
                    }
                }
                Event::Activity(a) => turn.activity.push(a),
                Event::Session(s) => self.session = Some(s),
                Event::Permission {
                    id,
                    tool,
                    detail,
                    input,
                } => turn.requests.push(Request {
                    id,
                    tool,
                    detail,
                    input,
                    allowed: None,
                }),
                Event::Done(all) => {
                    if turn.answer.trim().is_empty()
                        && let Some(all) = all
                    {
                        turn.answer = all;
                    }
                    if turn.by == Some(Provider::OpenCode) {
                        turn.ops = companion::take_file_ops(&mut turn.answer)
                            .into_iter()
                            .map(|op| OpCard { op, result: None })
                            .collect();
                    }
                    turn.done = true;
                }
                Event::Failed(why) => {
                    turn.error = Some(why);
                    turn.done = true;
                }
            }
        }
        if turn.done {
            self.running = None;
        }
    }

    /// Keep the chosen model one the provider offers: a stale or empty one becomes its first.
    fn fit_model(&mut self) {
        let Some(f) = &self.found else { return };
        let models = f.models(self.settings.provider);
        if !models.contains(&self.settings.model) {
            self.settings.model = models.first().cloned().unwrap_or_default();
            self.settings.save();
        }
    }

    /// The mode in force: a local model only reads.
    fn access(&self) -> Access {
        match self.settings.provider {
            Provider::Local => Access::Read,
            _ => self.settings.access,
        }
    }

    fn busy(&self) -> bool {
        self.running.is_some()
    }
}

impl Notefy {
    /// The companion's chat is the tab showing in the PDF pane.
    pub(crate) fn companion_shown(&self) -> bool {
        !self.pdf_hidden && matches!(self.pdfs.get(self.pdf_at), Some(Pane::Chat))
    }

    /// Open the companion's chat as a tab of the PDF pane, beside the PDFs (or switch to
    /// it); if it is the tab showing, close it.
    pub(crate) fn toggle_companion_tab(&mut self) {
        match self.pdfs.iter().position(|t| matches!(t, Pane::Chat)) {
            Some(i) if self.companion_shown() => self.close_pdf(i),
            Some(i) => self.switch_pdf(i),
            None => {
                self.pdfs.push(Pane::Chat);
                self.switch_pdf(self.pdfs.len() - 1);
            }
        }
    }

    /// The companion in its own tab.
    pub(crate) fn companion_view(&mut self, ui: &mut egui::Ui) {
        self.companion_ui(ui, false);
    }

    /// The chat; `beside` = in the PDF pane, as a tab beside the PDFs (narrower, its own
    /// widget ids).
    pub(crate) fn companion_ui(&mut self, ui: &mut egui::Ui, beside: bool) {
        let p = self.pal();
        self.companion.poll();
        if self.companion.found.is_none() && self.companion.finding.is_none() {
            self.companion.detect(ui.ctx());
        }
        let mut action = None;
        // answers are drawn like notes: bold, lists, headings, [[links]], code, math
        let theme = self.live_theme(ui.ctx());
        let margin = if beside {
            vec2(12.0, 12.0)
        } else {
            vec2(24.0, 16.0)
        };
        let area = ui.available_rect_before_wrap().shrink2(margin);
        let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(area));
        let salt = |name: &str| format!("{name}{}", if beside { "-beside" } else { "" });
        // before the input is drawn: the `@` popup takes Enter, arrows and Esc
        let input_id = egui::Id::unique(salt("companion-input"));
        let tagging = self.companion_mentions(ui.ctx(), input_id);
        let vault = self.vault.clone();
        let c = &mut self.companion;

        // a new chat, once there is one to leave
        if !c.chat.is_empty() {
            ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                if icon_button(ui, icon::ADD, "New chat", false).clicked() {
                    action = Some(Action::NewChat);
                }
            });
        }

        // the chat and the composer share one centered column
        let col = ui.available_width().min(760.0);
        let pad = (ui.available_width() - col) / 2.0;
        let composer_h = 150.0;
        if c.chat.is_empty() {
            // a greeting above the composer, a little above the middle
            let room = ui.available_height() - composer_h - 60.0;
            ui.add_space((room * 0.4).max(0.0));
            ui.vertical_centered(|ui| {
                ui.label(
                    RichText::new(&c.greeting)
                        .size(if beside { 22.0 } else { 30.0 })
                        .color(p.text),
                );
            });
            ui.add_space(20.0);
        } else {
            let chat_h = (ui.available_height() - composer_h).max(80.0);
            egui::ScrollArea::vertical()
                .id_salt(salt("companion-chat"))
                .max_height(chat_h)
                .min_scrolled_height(chat_h)
                .auto_shrink(false)
                .stick_to_bottom(true)
                .show(&mut ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.add_space(pad);
                        ui.vertical(|ui| {
                            ui.set_width(col);
                            let last = c.chat.len() - 1;
                            for (i, t) in c.chat.iter().enumerate() {
                                let live = i == last && c.running.is_some();
                                turn_ui(ui, p, &theme, t, i, live, &mut action);
                            }
                        });
                    });
                    if c.scroll_down {
                        ui.scroll_to_cursor(Some(Align::BOTTOM));
                        c.scroll_down = false;
                    }
                });
            ui.add_space(8.0);
        }

        ui.horizontal(|ui| {
            ui.add_space(pad);
            ui.vertical(|ui| {
                ui.set_width(col);
                // the provider isn't installed or running
                if let Some(f) = &c.found
                    && !f.has(c.settings.provider)
                {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(c.settings.provider.missing()).color(p.task[1]));
                        if ui.small_button("Check again").clicked() {
                            action = Some(Action::Recheck);
                        }
                    });
                    ui.add_space(6.0);
                }
                composer(ui, p, c, input_id, tagging, &vault, &mut action);
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    provider_menu(ui, p, c, &mut action);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        mode_menu(ui, p, c, &mut action);
                        model_menu(ui, p, c);
                    });
                });
            });
        });

        match action {
            Some(Action::Send) => self.companion_send(ui.ctx()),
            Some(Action::Stop) => {
                if let Some(r) = &self.companion.running {
                    r.stop();
                }
            }
            Some(Action::NewChat) => self.companion_new_chat(),
            Some(Action::Choose(pr)) => {
                self.companion.settings = Settings {
                    provider: pr,
                    model: String::new(),
                    access: self.companion.settings.access,
                };
                self.companion.settings.save();
                self.companion.fit_model();
                self.companion_new_chat();
            }
            Some(Action::Save(i)) => self.companion_save(i),
            Some(Action::Copy(i)) => {
                if let Some(t) = self.companion.chat.get(i) {
                    ui.ctx().copy_text(t.answer.clone());
                    self.flash("Answer copied");
                }
            }
            Some(Action::Recheck) => {
                self.companion.found = None;
                self.companion.detect(ui.ctx());
            }
            Some(Action::Link(hit)) => self.companion_link(ui.ctx(), hit),
            Some(Action::Tag(i)) => self.companion_tag(ui.ctx(), input_id, i),
            Some(Action::Mode(m)) => {
                self.companion.settings.access = m;
                self.companion.settings.save();
            }
            Some(Action::Answer(j, allow)) => {
                let c = &mut self.companion;
                if let (Some(run), Some(r)) = (
                    &c.running,
                    c.chat.last_mut().and_then(|t| t.requests.get_mut(j)),
                ) && r.allowed.is_none()
                {
                    run.answer(&r.id, allow, &r.input);
                    r.allowed = Some(allow);
                }
            }
            Some(Action::FileOp(i, j, yes)) => self.companion_file_op(i, j, yes),
            None => {}
        }
    }

    /// Do (or skip) folder / move `j` of turn `i`, once.
    fn companion_file_op(&mut self, i: usize, j: usize, yes: bool) {
        let Some(op) = (self.companion.chat.get(i).and_then(|t| t.ops.get(j)))
            .filter(|c| c.result.is_none())
            .map(|c| c.op.clone())
        else {
            return;
        };
        let result = if yes {
            self.file_op(&op)
        } else {
            Ok("Skipped".into())
        };
        if let Some(c) = self
            .companion
            .chat
            .get_mut(i)
            .and_then(|t| t.ops.get_mut(j))
        {
            c.result = Some(result);
        }
    }

    /// Make a folder or move something for the AI, never outside the vault (symlinks followed),
    /// into a hidden folder, or over a file (`move_item` refuses).
    fn file_op(&mut self, op: &FileOp) -> Result<String, String> {
        let vault = self.vault.clone();
        let at = |rel: &str| {
            companion::in_vault(&vault, rel).ok_or_else(|| format!("{rel} isn't in the vault"))
        };
        let outside = || Err("That leads outside the vault".to_string());
        match op {
            FileOp::Folder(rel) => {
                let dir = at(rel)?;
                if dir.exists() {
                    return Err(format!("{rel} is there already"));
                }
                // the nearest folder that is there must really be in the vault
                let mut base = dir.as_path();
                while !base.exists() {
                    base = base.parent().ok_or("No such place")?;
                }
                if !companion::vault_holds(&vault, base) {
                    return outside();
                }
                fs::create_dir_all(&dir).map_err(|e| format!("Can't make it: {e}"))?;
                self.refresh();
                Ok("Made".into())
            }
            FileOp::Move(from, to) => {
                let (src, dest) = (at(from)?, at(to)?);
                if !src.exists() {
                    return Err(format!("{from} isn't there"));
                }
                if !dest.is_dir() {
                    return Err(format!("{to} isn't a folder"));
                }
                let parent = src.parent().unwrap_or(&src);
                if src == vault
                    || !companion::vault_holds(&vault, parent)
                    || !companion::vault_holds(&vault, &dest)
                {
                    return outside();
                }
                self.move_item(&src, &dest);
                if src.exists() {
                    Err(self.status.clone()) // why `move_item` didn't
                } else {
                    Ok("Moved".into())
                }
            }
        }
    }

    fn companion_new_chat(&mut self) {
        let c = &mut self.companion;
        c.running = None; // stops it
        c.chat.clear();
        c.session = None;
        c.greeting = companion::greeting();
    }

    fn companion_send(&mut self, ctx: &egui::Context) {
        let question = self.companion.input.trim().to_string();
        if question.is_empty() || self.companion.busy() {
            return;
        }
        self.save(); // it reads the note as it is now
        let open_note = self
            .current
            .as_ref()
            .and_then(|p| p.strip_prefix(&self.vault).ok())
            .map(|p| p.to_string_lossy().into_owned());
        // "this PDF": the ones open beside the note
        let open_pdfs = self
            .pdfs
            .iter()
            .filter_map(|d| d.path())
            .filter_map(|p| p.strip_prefix(&self.vault).ok())
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        let tagged = companion::tagged_files(&self.vault, &question);
        let c = &mut self.companion;
        let history = c
            .chat
            .iter()
            .filter(|t| t.error.is_none() && t.done)
            .map(|t| (t.question.clone(), t.answer.clone()))
            .collect();
        let ask = Ask {
            provider: c.settings.provider,
            model: c.settings.model.trim().to_string(),
            // absolute: OpenCode runs in another folder, where `dev/vault` leads nowhere
            vault: std::path::absolute(&self.vault).unwrap_or_else(|_| self.vault.clone()),
            question: question.clone(),
            open_note,
            open_pdfs,
            tagged,
            access: c.access(),
            history,
            session: c.session.clone(),
        };
        let ctx = ctx.clone();
        c.running = Some(companion::ask(ask, move || ctx.request_repaint()));
        c.chat.push(Turn {
            question,
            by: Some(c.settings.provider),
            ..Default::default()
        });
        c.input.clear();
        c.scroll_down = true;
    }

    /// The `@query` before the cursor: find its files, and take the popup's keys (before the
    /// input is drawn, so Enter picks instead of sending). Returns whether the popup shows.
    fn companion_mentions(&mut self, ctx: &egui::Context, id: egui::Id) -> bool {
        let c = &mut self.companion;
        let focused = ctx.memory(|m| m.has_focus(id) || m.had_focus_last_frame(id));
        let query = egui::text_edit::TextEditState::load(ctx, id)
            .and_then(|st| st.cursor.char_range())
            .filter(|r| focused && r.primary.index == r.secondary.index)
            .map(|r| super::editor::char_to_byte(&c.input, r.primary.index.0))
            .and_then(|at| companion::mention_query(&c.input, at).map(|start| (start, at)));
        if query.is_none() {
            c.mention_dismissed = None;
        }
        let Some((start, at)) = query.filter(|(s, _)| c.mention_dismissed != Some(*s)) else {
            c.mention.clear();
            c.mention_q = None;
            c.mention_span = None;
            return false;
        };
        let q = &c.input[start + 1..at];
        if c.mention_q.as_deref() != Some(q) {
            let mut files = if q.is_empty() {
                self.notes.iter().take(50).map(|n| n.path.clone()).collect()
            } else {
                search_notes(&self.notes, q)
            };
            add_pdfs(&mut files, &self.vault, q);
            files.truncate(50);
            c.mention = files;
            c.mention_sel = 0;
            c.mention_q = Some(q.to_string());
        }
        c.mention_span = Some((start, at));
        let n = c.mention.len();
        if n == 0 {
            return false;
        }
        let (up, down, pick, esc) = ctx.input_mut(|i| {
            (
                i.consume_key(egui::Modifiers::NONE, Key::ArrowUp),
                i.consume_key(egui::Modifiers::NONE, Key::ArrowDown),
                i.consume_key(egui::Modifiers::NONE, Key::Enter)
                    || i.consume_key(egui::Modifiers::NONE, Key::Tab),
                i.consume_key(egui::Modifiers::NONE, Key::Escape),
            )
        });
        if down {
            c.mention_sel = (c.mention_sel + 1) % n;
        }
        if up {
            c.mention_sel = (c.mention_sel + n - 1) % n;
        }
        if esc {
            c.mention_dismissed = Some(start);
            ctx.memory_mut(|m| m.request_focus(id));
            return false;
        }
        if pick {
            let sel = c.mention_sel;
            self.companion_tag(ctx, id, sel);
            return false;
        }
        true
    }

    /// Put suggestion `i` in place of the `@query`: `@<path in the vault> `, the cursor after it.
    fn companion_tag(&mut self, ctx: &egui::Context, id: egui::Id, i: usize) {
        let c = &mut self.companion;
        let (Some((start, end)), Some(path)) = (c.mention_span, c.mention.get(i)) else {
            return;
        };
        let rel = path.strip_prefix(&self.vault).unwrap_or(path);
        let spaced = c.input[end..].starts_with(char::is_whitespace);
        let tag = format!(
            "@{}{}",
            rel.to_string_lossy(),
            if spaced { "" } else { " " }
        );
        c.input.replace_range(start..end, &tag);
        let cursor = c.input[..start + tag.len()].chars().count();
        let mut st = egui::text_edit::TextEditState::load(ctx, id).unwrap_or_default();
        st.cursor.set_char_range(Some(egui::text::CCursorRange::one(
            egui::text::CCursor::new(cursor),
        )));
        st.store(ctx, id);
        ctx.memory_mut(|m| m.request_focus(id));
        c.mention.clear();
        c.mention_q = None;
        c.mention_span = None;
    }

    /// "Save as note": the one way the companion's words get into the vault.
    fn companion_save(&mut self, i: usize) {
        let Some(t) = self.companion.chat.get(i) else {
            return;
        };
        let by = t.by.unwrap_or(self.companion.settings.provider);
        match companion::save_answer(&self.vault, &t.question, &t.answer, by) {
            Ok(path) => {
                self.refresh();
                self.open_new_tab(path);
            }
            Err(e) => self.flash(format!("Can't save the answer: {e}")),
        }
    }
}

impl Notefy {
    /// Follow a link in an answer: a note or PDF of the vault opens in a new tab, a website in
    /// the browser. A link to a note that doesn't exist makes none (the AI may have misnamed it).
    fn companion_link(&mut self, ctx: &egui::Context, hit: crate::live::LinkHit) {
        use crate::live::LinkHit;
        let target = match hit {
            LinkHit::Url(u) if crate::live::is_web_link(&u) => {
                ctx.open_url(egui::OpenUrl::new_tab(u));
                return;
            }
            LinkHit::Url(t) | LinkHit::Wiki(t) => t,
        };
        let name = target.split(['#', '|']).next().unwrap_or("").trim();
        let file = self.vault.join(name);
        let path = self
            .find_note(name)
            .or_else(|| file.is_file().then_some(file));
        match path {
            Some(path) => self.open_new_tab(path),
            None => self.flash(format!("There's no note named \"{name}\"")),
        }
    }
}

/// The rounded box the question is typed in, with Send (or Stop) inside it, and the `@`
/// suggestions above it while `tagging`.
fn composer(
    ui: &mut egui::Ui,
    p: &Palette,
    c: &mut Companion,
    id: egui::Id,
    tagging: bool,
    vault: &Path,
    action: &mut Option<Action>,
) {
    let frame = egui::Frame::new()
        .fill(p.panel)
        .stroke(egui::Stroke::new(1.0, p.surface))
        .corner_radius(14.0)
        .inner_margin(Margin::symmetric(14, 12))
        .show(ui, |ui| {
            let r = ui.add(
                TextEdit::multiline(&mut c.input)
                    .id(id)
                    .hint_text("How can I help you today? (@ to tag a file)")
                    .frame(egui::Frame::NONE)
                    .desired_rows(2)
                    .desired_width(f32::INFINITY),
            );
            let enter =
                r.has_focus() && ui.input(|i| i.key_pressed(Key::Enter) && !i.modifiers.shift);
            if enter && !c.busy() {
                // the newline Enter typed
                if c.input.ends_with('\n') {
                    c.input.pop();
                }
                *action = Some(Action::Send);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let (glyph, tip, on) = if c.busy() {
                    (icon::STOP, "Stop", true)
                } else {
                    (
                        icon::ARROW_UP,
                        "Send (Enter; Shift+Enter for a new line)",
                        !c.input.trim().is_empty(),
                    )
                };
                let (rect, resp) = ui.allocate_exact_size(vec2(30.0, 30.0), egui::Sense::click());
                let fill = if on { p.accent } else { p.surface };
                ui.painter().rect_filled(rect, 8.0, fill);
                ui.painter().text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    glyph,
                    egui::FontId::proportional(16.0),
                    if on { p.bg } else { p.muted },
                );
                if on && resp.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if resp.on_hover_text(tip).clicked() && on {
                    *action = Some(if c.busy() { Action::Stop } else { Action::Send });
                }
            });
        });
    if tagging {
        mention_popup(ui, p, c, id, frame.response.rect, vault, action);
    }
}

/// The files matching the `@query`, in a list over the composer.
fn mention_popup(
    ui: &egui::Ui,
    p: &Palette,
    c: &Companion,
    id: egui::Id,
    composer: egui::Rect,
    vault: &Path,
    action: &mut Option<Action>,
) {
    const ROW: f32 = 30.0;
    let w = composer.width().min(440.0);
    egui::Area::new(id.with("mentions"))
        .fixed_pos(composer.left_top() - vec2(0.0, 6.0))
        .pivot(egui::Align2::LEFT_BOTTOM)
        .order(egui::Order::Foreground)
        .show(ui.ctx(), |ui| {
            egui::Frame::new()
                .fill(p.panel)
                .stroke(egui::Stroke::new(1.0, p.surface))
                .corner_radius(10.0)
                .inner_margin(Margin::same(6))
                .show(ui, |ui| {
                    ui.set_width(w);
                    ui.spacing_mut().item_spacing.y = 0.0;
                    // a popup lays out in last frame's size: give the list its own height
                    let h = (c.mention.len() as f32 * ROW).min(8.0 * ROW);
                    egui::ScrollArea::vertical()
                        .max_height(h)
                        .min_scrolled_height(h)
                        .show(ui, |ui| {
                            for (i, path) in c.mention.iter().enumerate() {
                                let (rect, r) = ui.allocate_exact_size(
                                    vec2(ui.available_width(), ROW),
                                    egui::Sense::click(),
                                );
                                let active = i == c.mention_sel;
                                if active || r.hovered() {
                                    ui.painter().rect_filled(rect, 6.0, p.surface);
                                }
                                if active {
                                    r.scroll_to_me(None);
                                }
                                let ext = path.extension().unwrap_or_default();
                                let glyph = match ext.to_str() {
                                    Some("pdf") => icon::PDF,
                                    Some("canvas") => icon::CANVAS,
                                    _ => icon::FILE,
                                };
                                let name = if ext == "md" {
                                    path.file_stem()
                                } else {
                                    path.file_name()
                                }
                                .unwrap_or_default()
                                .to_string_lossy();
                                let folder = path
                                    .parent()
                                    .and_then(|d| d.strip_prefix(vault).ok())
                                    .map(|d| d.to_string_lossy().into_owned())
                                    .unwrap_or_default();
                                let y = rect.center().y;
                                let paint = ui.painter();
                                let font = egui::FontId::proportional(14.0);
                                paint.text(
                                    egui::pos2(rect.left() + 10.0, y),
                                    egui::Align2::LEFT_CENTER,
                                    glyph,
                                    font.clone(),
                                    p.muted,
                                );
                                let end = paint
                                    .text(
                                        egui::pos2(rect.left() + 32.0, y),
                                        egui::Align2::LEFT_CENTER,
                                        name,
                                        font,
                                        p.text,
                                    )
                                    .right();
                                paint.text(
                                    egui::pos2(end + 10.0, y),
                                    egui::Align2::LEFT_CENTER,
                                    folder,
                                    egui::FontId::proportional(12.5),
                                    p.muted,
                                );
                                if r.clicked() {
                                    *action = Some(Action::Tag(i));
                                }
                            }
                        });
                });
        });
}

/// A menu row: a name, a muted line under it, a check when chosen. Returns its response.
fn menu_row(
    ui: &mut egui::Ui,
    p: &Palette,
    name: &str,
    sub: Option<&str>,
    chosen: bool,
    enabled: bool,
) -> egui::Response {
    // text wraps short of the check mark's column
    let w = ui.available_width();
    let text_w = w - 10.0 - 34.0;
    let color = if enabled { p.text } else { p.muted };
    let name =
        ui.fonts_mut(|f| f.layout(name.into(), egui::FontId::proportional(14.5), color, text_w));
    let sub = sub.map(|t| {
        ui.fonts_mut(|f| f.layout(t.into(), egui::FontId::proportional(12.5), p.muted, text_w))
    });
    let text_h = name.size().y + sub.as_ref().map_or(0.0, |g| g.size().y + 2.0);
    let (rect, resp) = ui.allocate_exact_size(vec2(w, text_h + 14.0), egui::Sense::click());
    if enabled && resp.hovered() {
        ui.painter().rect_filled(rect, 6.0, p.surface);
    }
    let paint = ui.painter();
    let at = egui::pos2(rect.left() + 10.0, rect.top() + 7.0);
    let below = at.y + name.size().y + 2.0;
    paint.galley(at, name, color);
    if let Some(sub) = sub {
        paint.galley(egui::pos2(at.x, below), sub, p.muted);
    }
    if chosen {
        // drawn: the font's check glyph sits off its line's center
        let c = egui::pos2(rect.right() - 18.0, rect.center().y);
        paint.add(egui::Shape::line(
            vec![
                c + vec2(-6.0, 0.0),
                c + vec2(-2.0, 4.0),
                c + vec2(6.0, -5.0),
            ],
            egui::Stroke::new(1.8, p.link),
        ));
    }
    resp
}

/// The muted note at the foot of a menu.
fn menu_foot(ui: &mut egui::Ui, p: &Palette, text: &str) {
    ui.separator();
    ui.add(egui::Label::new(RichText::new(text).small().color(p.muted)).wrap());
}

/// A plain trigger ("OpenCode ⌄"), with a fill while hovered or open.
fn trigger(
    ui: &mut egui::Ui,
    p: &Palette,
    main: &str,
    extra: &str,
    pill: bool,
    warn: bool,
) -> egui::Response {
    let font = egui::FontId::proportional(14.0);
    let label = format!("{main}  {}", icon::CHEVRON_DOWN);
    let w = ui.fonts_mut(|f| {
        f.layout_no_wrap(label.clone(), font.clone(), p.text)
            .size()
            .x
            + if extra.is_empty() {
                0.0
            } else {
                f.layout_no_wrap(format!("  {extra}"), font.clone(), p.muted)
                    .size()
                    .x
            }
    });
    let (rect, resp) = ui.allocate_exact_size(vec2(w + 20.0, 30.0), egui::Sense::click());
    let open = egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&resp));
    if pill || open || resp.hovered() {
        ui.painter().rect_filled(rect, 8.0, p.surface);
    }
    let mut x = rect.left() + 10.0;
    let paint = ui.painter();
    let main_r = paint.text(
        egui::pos2(x, rect.center().y),
        egui::Align2::LEFT_CENTER,
        main,
        font.clone(),
        if warn { p.task[0] } else { p.text },
    );
    x = main_r.right();
    if !extra.is_empty() {
        x = paint
            .text(
                egui::pos2(x, rect.center().y),
                egui::Align2::LEFT_CENTER,
                format!("  {extra}"),
                font.clone(),
                p.muted,
            )
            .right();
    }
    paint.text(
        egui::pos2(x, rect.center().y),
        egui::Align2::LEFT_CENTER,
        format!("  {}", icon::CHEVRON_DOWN),
        font,
        p.muted,
    );
    resp
}

/// Who answers: Ollama, Claude Code, OpenCode, those not found greyed out.
fn provider_menu(ui: &mut egui::Ui, p: &Palette, c: &Companion, action: &mut Option<Action>) {
    let now = c.settings.provider;
    let resp = trigger(ui, p, now.label(), "", false, false);
    egui::Popup::menu(&resp)
        .align(egui::RectAlign::BOTTOM_START)
        .width(320.0)
        .show(|ui| {
            for pr in Provider::ALL {
                let there = c.found.as_ref().is_none_or(|f| f.has(pr));
                let sub = if there {
                    pr.about()
                } else {
                    "Not found on this computer"
                };
                if menu_row(ui, p, pr.label(), Some(sub), pr == now, there).clicked() {
                    if pr != now {
                        *action = Some(Action::Choose(pr));
                    }
                    ui.close();
                }
            }
            menu_foot(ui, p, c.access().about());
        });
}

/// What the AI may do: Read only, Edit notes, Ask first, YOLO (in red). A local model only reads.
fn mode_menu(ui: &mut egui::Ui, p: &Palette, c: &Companion, action: &mut Option<Action>) {
    let now = c.access();
    let local = c.settings.provider == Provider::Local;
    let resp = ui
        .add_enabled_ui(!local, |ui| {
            trigger(ui, p, now.label(), "", false, now == Access::Yolo)
                .on_disabled_hover_text("A local model only reads")
        })
        .inner;
    egui::Popup::menu(&resp)
        .align(egui::RectAlign::BOTTOM_END)
        .width(340.0)
        .show(|ui| {
            for m in Access::ALL {
                if menu_row(ui, p, m.label(), Some(m.about()), m == now, true).clicked() {
                    *action = Some(Action::Mode(m));
                    ui.close();
                }
            }
            if c.settings.provider == Provider::OpenCode {
                menu_foot(
                    ui,
                    p,
                    "OpenCode can't ask: in Ask first, commands it would ask about are refused.",
                );
            }
        });
}

/// The model pill: the provider's models, nothing to type.
fn model_menu(ui: &mut egui::Ui, p: &Palette, c: &mut Companion) {
    let pr = c.settings.provider;
    let models = c.found.as_ref().map(|f| f.models(pr)).unwrap_or_default();
    let (name, from) = if c.found.is_none() {
        ("Looking…".to_string(), String::new())
    } else if models.is_empty() {
        ("No models".to_string(), String::new())
    } else {
        let (n, from, _) = companion::model_info(pr, &c.settings.model);
        (n, from)
    };
    let resp = ui
        .add_enabled_ui(!models.is_empty(), |ui| {
            trigger(ui, p, &name, &from, true, false)
        })
        .inner;
    egui::Popup::menu(&resp)
        .align(egui::RectAlign::BOTTOM_END)
        .width(340.0)
        .show(|ui| {
            // a popup lays out in last frame's size: give the list its own height
            let rows: f32 = models
                .iter()
                .map(|m| {
                    if companion::model_info(pr, m).2.is_some() {
                        44.0
                    } else {
                        30.0
                    }
                })
                .sum();
            let h = rows.min(360.0);
            egui::ScrollArea::vertical()
                .max_height(h)
                .min_scrolled_height(h)
                .show(ui, |ui| {
                    for m in &models {
                        let (n, from, about) = companion::model_info(pr, m);
                        let sub = about
                            .map(String::from)
                            .or((!from.is_empty()).then_some(from));
                        if menu_row(ui, p, &n, sub.as_deref(), *m == c.settings.model, true)
                            .clicked()
                        {
                            c.settings.model = m.clone();
                            c.settings.save();
                            ui.close();
                        }
                    }
                });
            menu_foot(ui, p, c.access().about());
        });
}

/// Draw an answer like a note, and report a click on one of its links.
fn answer_ui(ui: &mut egui::Ui, theme: &crate::live::Theme, text: &str) -> Option<Action> {
    use crate::live;
    let job = live::layout(text, None, None, theme, ui.available_width());
    let galley = ui.fonts_mut(|f| f.layout_job(job));
    let r = ui.add(egui::Label::new(galley.clone()).sense(egui::Sense::click()));
    super::editor::draw_formulas(ui, &galley, r.rect.min, theme);
    let link = |pos: egui::Pos2| {
        let c = galley.cursor_from_pos(pos - r.rect.min);
        let byte = super::editor::char_to_byte(text, c.index.0);
        live::link_at(text, byte).filter(|(_, span)| byte < span.end)
    };
    if r.hover_pos().and_then(link).is_some() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if r.clicked() {
        return r
            .interact_pointer_pos()
            .and_then(link)
            .map(|(hit, _)| Action::Link(hit));
    }
    None
}

/// A permission request: what Claude Code wants to do, Allow / Deny while it waits.
fn request_ui(
    ui: &mut egui::Ui,
    p: &Palette,
    r: &Request,
    live: bool,
    j: usize,
    action: &mut Option<Action>,
) {
    let what = match r.tool.as_str() {
        "Bash" => "Run this command?".to_string(),
        "Edit" | "Write" | "MultiEdit" => "Change this file?".to_string(),
        "WebFetch" | "WebSearch" => "Go on the web?".to_string(),
        t => format!("Use {t}?"),
    };
    egui::Frame::new()
        .fill(p.bg)
        .stroke(egui::Stroke::new(1.0, p.task[1].gamma_multiply(0.6)))
        .corner_radius(10.0)
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(what).strong().color(p.text));
            ui.add(
                egui::Label::new(RichText::new(&r.detail).monospace().color(p.muted))
                    .selectable(true)
                    .wrap(),
            );
            ui.add_space(4.0);
            match r.allowed {
                Some(yes) => {
                    ui.label(
                        RichText::new(if yes { "Allowed" } else { "Denied" })
                            .small()
                            .color(p.muted),
                    );
                }
                None if live => {
                    ui.horizontal(|ui| {
                        if ui.button("Allow").clicked() {
                            *action = Some(Action::Answer(j, true));
                        }
                        if ui.button("Deny").clicked() {
                            *action = Some(Action::Answer(j, false));
                        }
                    });
                }
                None => {
                    ui.label(RichText::new("Not answered").small().color(p.muted));
                }
            }
        });
    ui.add_space(6.0);
}

/// What the AI did: every step while it works, folded under "N steps" once it is done.
fn steps_ui(ui: &mut egui::Ui, p: &Palette, steps: &[String], i: usize, live: bool) {
    if steps.is_empty() {
        return;
    }
    let list = |ui: &mut egui::Ui| {
        ui.spacing_mut().item_spacing.y = 3.0;
        for s in steps {
            step_ui(ui, p, s);
        }
    };
    if live {
        list(ui);
    } else {
        let refused = steps.iter().filter(|s| s.ends_with(" (refused)")).count();
        let mut head = format!(
            "{} step{}",
            steps.len(),
            if steps.len() == 1 { "" } else { "s" }
        );
        if refused > 0 {
            head.push_str(&format!(" · {refused} refused"));
        }
        egui::CollapsingHeader::new(RichText::new(head).small().color(p.muted))
            .id_salt(("companion-steps", i))
            .default_open(false)
            .show(ui, list);
    }
    ui.add_space(6.0);
}

/// One step, "Read Physics/Newton.md": an icon for its kind, the verb, then what it touched.
fn step_ui(ui: &mut egui::Ui, p: &Palette, step: &str) {
    let (step, refused) = match step.strip_suffix(" (refused)") {
        Some(s) => (s, true),
        None => (step, false),
    };
    let kinds = [
        ("Read ", icon::FILE),
        ("Looked for ", icon::FOLDER),
        ("Looked through", icon::FOLDER),
        ("Searched for ", icon::SEARCH),
        ("Changed ", icon::NEW_NOTE),
        ("Ran ", icon::TERMINAL),
    ];
    let (verb, glyph) = kinds
        .into_iter()
        .find(|(v, _)| step.starts_with(v))
        .unwrap_or(("", icon::SPARKLE));
    let what = step[verb.len()..].trim_matches(['`', '"']);
    let (fg, dim) = if refused {
        (p.task[0], p.task[0])
    } else {
        (p.text, p.muted)
    };
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.label(RichText::new(glyph).small().color(dim));
        ui.label(RichText::new(verb.trim_end()).small().color(dim));
        if refused {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(RichText::new("refused").small().color(dim));
                let what = RichText::new(what)
                    .small()
                    .monospace()
                    .color(fg)
                    .strikethrough();
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.add(egui::Label::new(what).truncate());
                });
            });
        } else {
            ui.add(egui::Label::new(RichText::new(what).small().monospace().color(fg)).truncate());
        }
    });
}

/// A folder or move OpenCode asked for: Make / Move or Skip, then what happened.
fn op_ui(
    ui: &mut egui::Ui,
    p: &Palette,
    o: &OpCard,
    i: usize,
    j: usize,
    action: &mut Option<Action>,
) {
    let (what, detail, verb) = match &o.op {
        FileOp::Folder(f) => ("Make this folder?", f.clone(), "Make folder"),
        FileOp::Move(a, b) => {
            let to = if b.trim() == "." { "the vault" } else { b };
            ("Move this?", format!("{a}  →  {to}"), "Move")
        }
    };
    egui::Frame::new()
        .fill(p.bg)
        .stroke(egui::Stroke::new(1.0, p.task[1].gamma_multiply(0.6)))
        .corner_radius(10.0)
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(what).strong().color(p.text));
            ui.add(egui::Label::new(RichText::new(detail).monospace().color(p.muted)).wrap());
            ui.add_space(4.0);
            match &o.result {
                None => {
                    ui.horizontal(|ui| {
                        if ui.button(verb).clicked() {
                            *action = Some(Action::FileOp(i, j, true));
                        }
                        if ui.button("Skip").clicked() {
                            *action = Some(Action::FileOp(i, j, false));
                        }
                    });
                }
                Some(Ok(m)) => {
                    ui.label(RichText::new(m).small().color(p.muted));
                }
                Some(Err(e)) => {
                    ui.label(RichText::new(e).small().color(p.task[0]));
                }
            }
        });
    ui.add_space(6.0);
}

/// One question and its answer, with Save and Copy under a finished one.
fn turn_ui(
    ui: &mut egui::Ui,
    p: &Palette,
    theme: &crate::live::Theme,
    t: &Turn,
    i: usize,
    live: bool,
    action: &mut Option<Action>,
) {
    ui.with_layout(Layout::top_down(Align::Max), |ui| {
        egui::Frame::new()
            .fill(p.surface)
            .corner_radius(8.0)
            .inner_margin(Margin::symmetric(12, 8))
            .show(ui, |ui| {
                ui.set_max_width(ui.available_width() * 0.8);
                ui.add(egui::Label::new(RichText::new(&t.question).color(p.text)).selectable(true));
            });
    });
    ui.add_space(6.0);
    egui::Frame::new()
        .fill(p.panel)
        .corner_radius(8.0)
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            steps_ui(ui, p, &t.activity, i, live);
            for (j, r) in t.requests.iter().enumerate() {
                request_ui(ui, p, r, live, j, action);
            }
            for (j, o) in t.ops.iter().enumerate() {
                op_ui(ui, p, o, i, j, action);
            }
            if !t.answer.is_empty() {
                if let Some(a) = answer_ui(ui, theme, t.answer.trim()) {
                    *action = Some(a);
                }
            } else if live {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new("Thinking…").color(p.muted));
                });
            }
            if let Some(e) = &t.error {
                ui.label(RichText::new(e).color(p.task[0]));
            }
            if t.done && !t.answer.trim().is_empty() {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if ui
                        .small_button(format!("{}  Save as note", icon::NEW_NOTE))
                        .clicked()
                    {
                        *action = Some(Action::Save(i));
                    }
                    if ui.small_button(format!("{}  Copy", icon::COPY)).clicked() {
                        *action = Some(Action::Copy(i));
                    }
                });
            }
        });
    ui.add_space(14.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_build_the_answer() {
        let (tx, rx) = channel();
        let mut c = Companion {
            chat: vec![Turn {
                question: "q".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        c.running = Some(Running::from_events(rx));
        for e in [
            Event::Session("s1".into()),
            Event::Text("First.".into()),
            Event::Activity("Read A.md".into()),
            Event::Break,
            Event::Text("Second.".into()),
            Event::Done(Some("ignored: the stream had it".into())),
        ] {
            tx.send(e).unwrap();
        }
        c.poll();
        let t = &c.chat[0];
        assert_eq!(t.answer, "First.\n\nSecond.");
        assert_eq!(t.activity, ["Read A.md"]);
        assert!(t.done && c.running.is_none());
        assert_eq!(c.session.as_deref(), Some("s1"));

        // nothing streamed: the whole answer from Done; a failure shows its reason
        let (tx, rx) = channel();
        c.chat.push(Turn::default());
        c.running = Some(Running::from_events(rx));
        tx.send(Event::Done(Some("All of it".into()))).unwrap();
        c.poll();
        assert_eq!(c.chat[1].answer, "All of it");
        let (tx, rx) = channel();
        c.chat.push(Turn::default());
        c.running = Some(Running::from_events(rx));
        tx.send(Event::Failed("Not logged in".into())).unwrap();
        c.poll();
        assert_eq!(c.chat[2].error.as_deref(), Some("Not logged in"));
    }

    #[test]
    fn save_as_note_opens_it() {
        let v = std::env::temp_dir().join(format!("notefy-companion-ui-{}", std::process::id()));
        let _ = fs::remove_dir_all(&v);
        let mut app = Notefy::with_vault(v.clone());
        app.companion.chat.push(Turn {
            question: "Sum up Newton".into(),
            answer: "F = ma".into(),
            done: true,
            by: Some(Provider::Claude),
            ..Default::default()
        });
        app.companion_save(0);
        let saved = v.join("Companion/Sum up Newton.md");
        assert!(saved.exists());
        assert_eq!(app.current.as_ref(), Some(&saved));
        assert!(app.notes.iter().any(|n| n.path == saved));
        let _ = fs::remove_dir_all(&v);
    }

    #[test]
    fn picking_a_mention_puts_its_path() {
        let v = std::env::temp_dir().join(format!("notefy-companion-tag-{}", std::process::id()));
        let _ = fs::remove_dir_all(&v);
        let mut app = Notefy::with_vault(v.clone());
        let ctx = egui::Context::default();
        let id = egui::Id::unique("tag-test");
        app.companion.input = "sum up @new please".into();
        app.companion.mention = vec![v.join("Physics/Newton laws.md")];
        app.companion.mention_span = Some((7, 11));
        app.companion_tag(&ctx, id, 0);
        assert_eq!(app.companion.input, "sum up @Physics/Newton laws.md please");
        assert!(app.companion.mention.is_empty());
        let _ = fs::remove_dir_all(&v);
    }

    #[test]
    fn view_draws_in_its_tab() {
        let v = std::env::temp_dir().join(format!("notefy-companion-view-{}", std::process::id()));
        let _ = fs::remove_dir_all(&v);
        let mut app = Notefy::with_vault(v.clone());
        app.open_view(View::Companion);
        assert_eq!(app.view(), Some(View::Companion));
        let ctx = egui::Context::default();
        crate::theme::install_fonts(&ctx);
        let frame = |app: &mut Notefy| {
            let mut out = ctx.run_ui(Default::default(), |ui| app.companion_view(ui));
            out.textures_delta.clear();
        };
        frame(&mut app); // empty chat
        app.companion.chat.push(Turn {
            question: "What is in my notes?".into(),
            answer: "**F = ma**, from [[Welcome]].\n\n1. `code`\n2. $x^2$\n\n# Heading".into(),
            activity: vec!["Read Welcome.md".into()],
            done: true,
            ..Default::default()
        });
        app.companion.chat.push(Turn {
            question: "And now?".into(),
            error: Some("Not logged in".into()),
            done: true,
            ..Default::default()
        });
        frame(&mut app);
        frame(&mut app);
        // opening it again switches to the same tab
        let tabs = app.tabs.len();
        app.open_view(View::Companion);
        assert_eq!(app.tabs.len(), tabs);
        let _ = fs::remove_dir_all(&v);
    }

    #[test]
    fn file_ops_stay_in_the_vault() {
        let base = std::env::temp_dir().join(format!("notefy-file-ops-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let v = base.join("vault");
        fs::create_dir_all(v.join("Physics")).unwrap();
        fs::write(v.join("A.md"), "a").unwrap();
        fs::write(v.join("Physics/A.md"), "other").unwrap();
        fs::write(base.join("secret.md"), "s").unwrap();
        let mut app = Notefy::with_vault(v.clone());
        app.refresh();
        let mut run = |op| app.file_op(&op);
        let mv = |a: &str, b: &str| FileOp::Move(a.into(), b.into());

        assert!(run(FileOp::Folder("Physics/Waves".into())).is_ok());
        assert!(v.join("Physics/Waves").is_dir());
        // a file with that name is there: refused, both kept
        assert!(run(mv("A.md", "Physics")).is_err());
        assert_eq!(fs::read_to_string(v.join("Physics/A.md")).unwrap(), "other");
        assert!(run(mv("A.md", "Physics/Waves")).is_ok());
        assert!(v.join("Physics/Waves/A.md").exists() && !v.join("A.md").exists());
        assert!(run(mv("Physics/Waves", ".")).is_ok());
        assert!(v.join("Waves/A.md").exists());
        // never out of the vault, nor in from outside, nor into hidden folders
        for op in [
            mv("Waves/A.md", ".."),
            mv("../secret.md", "."),
            mv(".", "Physics"),
            FileOp::Folder("../out".into()),
            FileOp::Folder(".notefy/x".into()),
        ] {
            assert!(run(op.clone()).is_err(), "{op:?}");
        }
        assert!(!base.join("out").exists() && base.join("secret.md").exists());
        // nor through a symlink that leads out
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&base, v.join("Link")).unwrap();
            assert!(run(mv("Waves/A.md", "Link")).is_err());
            assert!(run(mv("Link/secret.md", ".")).is_err());
            assert!(run(FileOp::Folder("Link/out".into())).is_err());
            assert!(v.join("Waves/A.md").exists() && base.join("secret.md").exists());
        }
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn answer_links_open_notes_and_make_none() {
        use crate::live::LinkHit;
        let v = std::env::temp_dir().join(format!("notefy-companion-link-{}", std::process::id()));
        let _ = fs::remove_dir_all(&v);
        fs::create_dir_all(v.join("Physics")).unwrap();
        fs::write(v.join("Physics/Newton.md"), "F = ma").unwrap();
        let mut app = Notefy::with_vault(v.clone());
        app.refresh();
        let ctx = egui::Context::default();
        app.companion_link(&ctx, LinkHit::Wiki("Physics/Newton".into()));
        assert_eq!(app.current.as_ref(), Some(&v.join("Physics/Newton.md")));
        // a note the AI made up isn't created
        app.companion_link(&ctx, LinkHit::Wiki("Made Up".into()));
        assert!(!v.join("Made Up.md").exists());
        assert_eq!(app.current.as_ref(), Some(&v.join("Physics/Newton.md")));
        let _ = fs::remove_dir_all(&v);
    }

    #[test]
    fn chat_is_a_tab_beside_the_pdfs() {
        let v = std::env::temp_dir().join(format!("notefy-companion-pane-{}", std::process::id()));
        let _ = fs::remove_dir_all(&v);
        let mut app = Notefy::with_vault(v.clone());
        app.open_view(View::Companion); // the tab of its own and the one in the pane at once
        app.toggle_companion_tab();
        assert!(app.companion_shown());
        assert!(matches!(app.pdfs[..], [Pane::Chat]));
        let ctx = egui::Context::default();
        crate::theme::install_fonts(&ctx);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                vec2(1400.0, 900.0),
            )),
            ..Default::default()
        };
        for _ in 0..3 {
            let mut out = ctx.run_ui(input.clone(), |ui| {
                app.pdf_pane(ui);
                app.companion_view(ui);
            });
            out.textures_delta.clear();
        }
        assert!(app.companion_shown());
        // pressed again while it shows: the chat tab closes, nothing else does
        app.toggle_companion_tab();
        assert!(!app.companion_shown());
        assert!(app.pdfs.is_empty());
        let _ = fs::remove_dir_all(&v);
    }
}
