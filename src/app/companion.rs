//! "Your AI Companion", in a tab of its own: a chat with a local model, Claude (Claude Code) or
//! OpenCode about the whole vault. The AI reads, never writes; an answer becomes a note only
//! when "Save as note" is clicked. The engine is `crate::companion`.

use super::widgets::{ICON_BTN, icon_button};
use super::*;
use crate::{
    companion::{self, Ask, Event, Found, Provider, Running, Settings},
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
    /// Close the panel beside the note.
    Hide,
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
                Event::Done(all) => {
                    if turn.answer.trim().is_empty()
                        && let Some(all) = all
                    {
                        turn.answer = all;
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

    fn busy(&self) -> bool {
        self.running.is_some()
    }
}

impl Notefy {
    /// Show or hide the companion in a panel at the right, beside the note and its PDFs.
    pub(crate) fn toggle_companion_beside(&mut self) {
        self.companion_beside = !self.companion_beside;
    }

    /// The companion beside the note and PDFs, at the right of the window. Hidden while the
    /// window is too narrow for it, back when there is room.
    pub(crate) fn companion_panel(&mut self, ui: &mut egui::Ui) {
        let room = ui.available_width();
        if !self.companion_beside || room < 760.0 {
            return;
        }
        let p = self.pal();
        let mut open = true;
        egui::Panel::right("companion-beside")
            .resizable(true)
            .default_size(380.0)
            .size_range(300.0..=(room * 0.45).max(300.0))
            .frame(egui::Frame::new().fill(p.panel))
            .show_collapsible(ui, &mut open, |ui| self.companion_ui(ui, true));
        self.companion_beside &= open;
    }

    /// The companion in its own tab.
    pub(crate) fn companion_view(&mut self, ui: &mut egui::Ui) {
        self.companion_ui(ui, false);
    }

    /// The chat; `beside` = in the panel next to the note (narrower, its own widget ids).
    fn companion_ui(&mut self, ui: &mut egui::Ui, beside: bool) {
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
        let c = &mut self.companion;

        // header: title, who answers, a new chat (beside the note: who answers goes on the
        // next row, it is narrow there)
        ui.horizontal(|ui| {
            let title = if beside {
                "AI Companion"
            } else {
                "Your AI Companion"
            };
            ui.label(
                RichText::new(format!("{}  {title}", icon::SPARKLE))
                    .size(if beside { 16.0 } else { 20.0 })
                    .color(p.text),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if beside && icon_button(ui, icon::CLOSE, "Hide the AI Companion", false).clicked()
                {
                    action = Some(Action::Hide);
                }
                if icon_button(ui, icon::ADD, "New chat", false).clicked() {
                    action = Some(Action::NewChat);
                }
                if !beside {
                    provider_combo(ui, c, &salt("companion-provider"), 200.0, &mut action);
                }
            });
        });
        ui.add_space(4.0);

        // who answers (beside the note), the model and what it can see
        ui.horizontal_wrapped(|ui| {
            if beside {
                provider_combo(ui, c, &salt("companion-provider"), 130.0, &mut action);
            } else {
                ui.label(RichText::new("Model").color(p.muted));
            }
            let local = c.found.as_ref().and_then(|f| f.local.as_ref().ok());
            if c.settings.provider == Provider::Local
                && let Some(models) = local.filter(|m| !m.is_empty())
            {
                let shown = if c.settings.model.is_empty() {
                    models[0].clone()
                } else {
                    c.settings.model.clone()
                };
                egui::ComboBox::from_id_salt(salt("companion-model"))
                    .selected_text(shown)
                    .show_ui(ui, |ui| {
                        for m in models {
                            if ui.selectable_label(*m == c.settings.model, m).clicked() {
                                c.settings.model = m.clone();
                                c.settings.save();
                            }
                        }
                    });
            } else {
                let hint = match c.settings.provider {
                    Provider::Local => "first model in Ollama",
                    Provider::Claude => "default (or sonnet, opus...)",
                    Provider::OpenCode => "default (or provider/model)",
                };
                let w = if beside {
                    ui.available_width().clamp(80.0, 220.0)
                } else {
                    220.0
                };
                let r = ui.add(
                    TextEdit::singleline(&mut c.settings.model)
                        .hint_text(hint)
                        .desired_width(w),
                );
                if r.lost_focus() {
                    c.settings.save();
                }
            }
            if !beside {
                ui.label(
                    RichText::new(format!(
                        "{}  Reads your whole vault, changes nothing",
                        icon::LOCK
                    ))
                    .color(p.muted),
                );
            }
        });
        if beside {
            ui.label(
                RichText::new(format!("{}  Reads your vault, changes nothing", icon::LOCK))
                    .small()
                    .color(p.muted),
            );
        }

        // the provider isn't installed or running
        if let Some(f) = &c.found
            && !f.has(c.settings.provider)
        {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new(c.settings.provider.missing()).color(p.task[1]));
                if ui.small_button("Check again").clicked() {
                    action = Some(Action::Recheck);
                }
            });
        }
        ui.add_space(8.0);

        // the chat, the input under it
        let input_h = 96.0;
        let chat_h = (ui.available_height() - input_h - 12.0).max(80.0);
        egui::ScrollArea::vertical()
            .id_salt(salt("companion-chat"))
            .max_height(chat_h)
            .min_scrolled_height(chat_h)
            .auto_shrink(false)
            .stick_to_bottom(true)
            .show(&mut ui, |ui| {
                if c.chat.is_empty() {
                    ui.add_space(24.0);
                    ui.label(
                        RichText::new(
                            "Ask about anything in your notes, spaces, canvases and PDFs.\n\
                             For example: \"Summarize what I wrote about Newton's laws\" or \
                             \"Which chapters of my PDFs cover search algorithms?\"",
                        )
                        .color(p.muted),
                    );
                }
                let last = c.chat.len().saturating_sub(1);
                for (i, t) in c.chat.iter().enumerate() {
                    let live = i == last && c.running.is_some();
                    turn_ui(ui, p, &theme, t, i, live, &mut action);
                }
                if c.scroll_down {
                    ui.scroll_to_cursor(Some(Align::BOTTOM));
                    c.scroll_down = false;
                }
            });
        ui.add_space(8.0);

        ui.horizontal(|ui| {
            let w = ui.available_width() - ICON_BTN - 12.0;
            let field = TextEdit::multiline(&mut c.input)
                .hint_text("Ask your companion (Enter sends, Shift+Enter for a new line)")
                .desired_rows(3)
                .desired_width(w);
            let r = ui.add_sized(vec2(w, input_h - 8.0), field);
            let enter =
                r.has_focus() && ui.input(|i| i.key_pressed(Key::Enter) && !i.modifiers.shift);
            if enter && !c.busy() {
                // the newline Enter typed
                if c.input.ends_with('\n') {
                    c.input.pop();
                }
                action = Some(Action::Send);
            }
            if c.busy() {
                if icon_button(ui, icon::STOP, "Stop", false).clicked() {
                    action = Some(Action::Stop);
                }
            } else if icon_button(ui, icon::PLAY, "Send (Enter)", false).clicked() {
                action = Some(Action::Send);
            }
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
                };
                self.companion.settings.save();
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
            Some(Action::Hide) => self.companion_beside = false,
            None => {}
        }
    }

    fn companion_new_chat(&mut self) {
        let c = &mut self.companion;
        c.running = None; // stops it
        c.chat.clear();
        c.session = None;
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
            vault: self.vault.clone(),
            question: question.clone(),
            open_note,
            open_pdfs,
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

/// The list of who answers: Ollama, Claude Code, OpenCode, marking those not found.
fn provider_combo(
    ui: &mut egui::Ui,
    c: &Companion,
    salt: &str,
    width: f32,
    action: &mut Option<Action>,
) {
    let now = c.settings.provider;
    egui::ComboBox::from_id_salt(salt)
        .selected_text(now.label())
        .width(width)
        .truncate()
        .show_ui(ui, |ui| {
            for pr in Provider::ALL {
                let there = c.found.as_ref().is_none_or(|f| f.has(pr));
                let label = if there {
                    pr.label().to_string()
                } else {
                    format!("{} (not found)", pr.label())
                };
                if ui.selectable_label(pr == now, label).clicked() && pr != now {
                    *action = Some(Action::Choose(pr));
                }
            }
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
            for a in &t.activity {
                ui.label(
                    RichText::new(format!("{}  {a}", icon::FILE))
                        .small()
                        .color(p.muted),
                );
            }
            if !t.answer.is_empty() {
                if let Some(a) = answer_ui(ui, theme, t.answer.trim()) {
                    *action = Some(a);
                }
            } else if live {
                ui.label(RichText::new("Thinking...").color(p.muted));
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
    fn panel_beside_the_note() {
        let v =
            std::env::temp_dir().join(format!("notefy-companion-beside-{}", std::process::id()));
        let _ = fs::remove_dir_all(&v);
        let mut app = Notefy::with_vault(v.clone());
        app.open_view(View::Companion); // the tab and the panel at once
        app.toggle_companion_beside();
        assert!(app.companion_beside);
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
                app.companion_panel(ui);
                app.companion_view(ui);
            });
            out.textures_delta.clear();
        }
        assert!(app.companion_beside);
        app.toggle_companion_beside();
        assert!(!app.companion_beside);
        let _ = fs::remove_dir_all(&v);
    }
}
