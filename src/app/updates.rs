//! Update popup: asks whether to update now or later, then flies to the bottom right corner of the
//! note as a card with the progress. Tells when it is done: there, or through the desktop when
//! Notefy isn't in use.

use super::widgets::{fit_width, icon_button};
use super::*;
use crate::{
    icon,
    update::{self, Step},
};
use eframe::egui::{self, Margin, RichText, Stroke};
use std::sync::mpsc::Sender;

/// How often to look for a newer release.
const CHECK: Duration = Duration::from_secs(60);
/// Seconds each tip is shown.
const TIP_SECS: f64 = 7.0;
const TIPS: &[&str] = &[
    "Type [[ to link another note. Clicking a link to a missing note creates it.",
    "Ctrl+Space searches every note, also by meaning, and your PDFs by name.",
    "Ctrl+P shows or hides your PDFs beside the note.",
    "Drag over a PDF and press Ctrl+C to copy its text. Right-drag moves the page.",
    "Alt+1 to Alt+9 jump between tabs: the PDFs' when the mouse is over them.",
    "Drag a note from the file list onto + to open it in a new tab.",
    "Ctrl+E switches to reading mode: no markers, nothing changed by accident.",
    "Write math between $ signs. The ⋯ menu finds the expression you need.",
    "Ctrl+click a [[link]] to preview the note without opening it.",
    "The graph button above the file list shows how your notes are linked.",
];

/// No answer from the window for this long: it isn't even drawn, so nobody sees it.
const ANSWER: Duration = Duration::from_secs(2);
/// How long the popup flies to its corner, and how wide the card it becomes is.
const FLY_SECS: f32 = 0.5;
const CARD_W: f32 = 365.0;
/// Space between the card and the edges of the note's page.
const CARD_GAP: egui::Vec2 = egui::vec2(10.0, 10.0);

/// The popup's state.
pub(crate) struct UpdateDialog {
    /// Release to install.
    tag: String,
    stage: Stage,
    /// Where the popup asked, and when it left for the corner.
    from: egui::Rect,
    left: Instant,
}

enum Stage {
    Ask,
    Running {
        rx: Receiver<Progress>,
        step: Step,
        /// When the download began.
        since: Instant,
    },
    Done,
    Failed(String),
}

enum Progress {
    Step(Step),
    /// The outcome; whether Notefy is in use is the answer.
    Finished(Result<(), String>, Sender<bool>),
}

impl Notefy {
    /// Look for a newer release in the background, now and every `CHECK`. Each is told once, so
    /// "later" lasts until the next launch or release.
    pub(crate) fn check_update(&mut self, ctx: &egui::Context) {
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let mut told = None;
            loop {
                if let Some(tag) = update::check().filter(|t| told.as_ref() != Some(t)) {
                    if tx.send(tag.clone()).is_err() {
                        return;
                    }
                    told = Some(tag);
                    ctx.request_repaint();
                }
                std::thread::sleep(CHECK);
            }
        });
        self.newer = Some(rx);
    }

    /// How far up the status corner moves to sit above the card.
    pub(crate) fn status_lift(&self, ctx: &egui::Context) -> f32 {
        let card = self
            .update
            .as_ref()
            .filter(|d| !matches!(d.stage, Stage::Ask))
            .and_then(|_| ctx.memory(|m| m.area_rect(card_id())));
        let lift = card.map_or(0.0, |c| c.height() + CARD_GAP.y);
        ctx.animate_value_with_time(egui::Id::unique("notefy-status-lift"), lift, FLY_SECS)
    }

    pub(crate) fn update_dialog(&mut self, ctx: &egui::Context) {
        // not over another dialog
        if self.update.is_none()
            && ctx.memory(|m| m.top_modal_layer().is_none())
            && let Some(tag) = self.newer.as_ref().and_then(|rx| rx.try_iter().last())
        {
            self.update = Some(UpdateDialog {
                tag,
                stage: Stage::Ask,
                from: egui::Rect::NOTHING,
                left: Instant::now(),
            });
        }
        let Some(mut d) = self.update.take() else {
            return;
        };
        while let Stage::Running { rx, step, since } = &mut d.stage {
            match rx.try_recv() {
                Ok(Progress::Step(s)) => {
                    if *step == Step::Download(0, 0) {
                        *since = Instant::now(); // connected
                    }
                    *step = s;
                }
                Ok(Progress::Finished(result, in_use)) => {
                    let _ = in_use.send(ctx.input(|i| i.focused));
                    d.stage = match result {
                        Ok(()) => Stage::Done,
                        Err(e) => Stage::Failed(e),
                    };
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    d.stage = Stage::Failed("The update stopped unexpectedly".into());
                }
            }
        }
        let p = self.pal();
        let frame = egui::Frame::new()
            .fill(p.panel)
            .stroke(Stroke::new(1.0, p.border))
            .corner_radius(8)
            .inner_margin(Margin::same(20));
        let (mut start, mut close) = (false, false);
        if matches!(d.stage, Stage::Ask) {
            let modal = egui::Modal::new(egui::Id::unique("notefy-update-modal"))
                .frame(frame)
                .show(ctx, |ui| {
                    ui.set_width(fit_width(ctx, 420.0));
                    (start, close) = d.contents(ui, p);
                });
            d.from = modal.response.rect;
            close |= modal.should_close();
        } else {
            // the card: over the note, but the note stays usable
            let t = (d.left.elapsed().as_secs_f32() / FLY_SECS).min(1.0);
            let t = egui::emath::easing::cubic_in_out(t);
            if t < 1.0 {
                ctx.request_repaint();
            }
            let screen = ctx.content_rect();
            let from = d.from.right_bottom();
            let at = from + (self.page.right_bottom() - CARD_GAP - from) * t;
            // margins and gaps off; the sidebar or PDFs may leave little room
            let wide = CARD_W.min(self.page.width() - 50.0).max(1.0);
            let width = egui::lerp(fit_width(ctx, 420.0)..=wide, t);
            egui::Area::new(card_id())
                .order(egui::Order::Middle) // dialogs go over it
                .pivot(egui::Align2::RIGHT_BOTTOM)
                .fixed_pos(at)
                .show(ctx, |ui| {
                    // the popup's dark background fades meanwhile
                    let dark = egui::Color32::from_black_alpha((100.0 * (1.0 - t)) as u8);
                    let all = ui.painter().with_clip_rect(screen);
                    all.rect_filled(screen, 0.0, dark);
                    let margin = egui::lerp(20.0..=14.0, t) as i8;
                    frame.inner_margin(Margin::same(margin)).show(ui, |ui| {
                        ui.set_width(width);
                        (start, close) = d.contents(ui, p);
                    });
                });
        }
        if close {
            return;
        }
        if start {
            let (tx, rx) = channel();
            ctx.request_repaint();
            let (tag, ctx) = (d.tag.clone(), ctx.clone());
            std::thread::spawn(move || {
                let done = update::install(&tag, |step| {
                    let ok = tx.send(Progress::Step(step)).is_ok();
                    ctx.request_repaint();
                    ok
                });
                let (title, text) = match &done {
                    Ok(()) => ("Notefy is updated", installed_text(&tag)),
                    Err(e) => ("The Notefy update failed", e.clone()),
                };
                let (answer, in_use) = channel();
                let wanted = tx.send(Progress::Finished(done, answer)).is_ok();
                ctx.request_repaint();
                if wanted && in_use.recv_timeout(ANSWER) != Ok(true) {
                    update::notify(title, &text);
                }
            });
            if matches!(d.stage, Stage::Ask) {
                d.left = Instant::now();
            }
            d.stage = Stage::Running {
                rx,
                step: Step::Download(0, 0),
                since: Instant::now(),
            };
        }
        self.update = Some(d);
    }
}

impl UpdateDialog {
    /// What the popup or card shows. Returns whether to start the update and to close this.
    fn contents(&self, ui: &mut egui::Ui, p: &Palette) -> (bool, bool) {
        let (mut start, mut close) = (false, false);
        let muted = |t: &str| RichText::new(t).size(13.0).color(p.muted);
        let title = match &self.stage {
            Stage::Ask => Some("Update available"),
            // just the bar
            Stage::Running { .. } => None,
            Stage::Done => Some("Notefy is updated"),
            Stage::Failed(_) => Some("Update failed"),
        };
        if let Some(title) = title {
            ui.horizontal(|ui| {
                let title = format!("{}  {title}", icon::DOWNLOAD);
                ui.label(RichText::new(title).size(15.0).strong());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if matches!(self.stage, Stage::Done | Stage::Failed(_)) {
                        close = icon_button(ui, icon::CLOSE, "Close", false).clicked();
                    }
                });
            });
            ui.add_space(8.0);
        }
        match &self.stage {
            Stage::Ask => {
                let have = env!("CARGO_PKG_VERSION");
                ui.label(format!("Notefy {} is ready. You have v{have}.", self.tag));
                ui.add_space(4.0);
                ui.label(muted("Update now, or be asked at the next start."));
            }
            Stage::Running { step, since, .. } => {
                let (bar, text) = match *step {
                    Step::Install => (
                        egui::ProgressBar::new(1.0).animate(true),
                        "Installing…".to_string(),
                    ),
                    Step::Download(_, 0) => (
                        egui::ProgressBar::new(0.0).animate(true),
                        "Starting the download…".to_string(),
                    ),
                    Step::Download(done, all) => (
                        egui::ProgressBar::new(done as f32 / all as f32),
                        download_text(done, all, since.elapsed()),
                    ),
                };
                ui.add(
                    bar.desired_width(ui.available_width())
                        .desired_height(8.0)
                        .fill(p.link),
                );
                ui.add_space(6.0);
                ui.label(muted(&text).size(12.0));
            }
            Stage::Done => {
                ui.label(installed_text(&self.tag));
            }
            Stage::Failed(e) => {
                ui.label(RichText::new(e).color(ui.visuals().error_fg_color));
                ui.add_space(4.0);
                ui.label(muted(
                    "Your notes are not affected. Notefy asks again at the next start.",
                ));
            }
        }
        if matches!(self.stage, Stage::Ask) {
            ui.add_space(8.0);
            ui.separator();
            ui.add_space(6.0);
            let time = ui.input(|i| i.time);
            let tip = TIPS[(time / TIP_SECS) as usize % TIPS.len()];
            ui.label(muted("TIP").size(11.5));
            // room for three lines, so the popup doesn't change size
            let size = egui::vec2(ui.available_width(), 54.0);
            ui.allocate_ui(size, |ui| {
                ui.set_min_size(size);
                ui.label(RichText::new(tip).size(13.0));
            });
            let next = TIP_SECS - time % TIP_SECS;
            ui.ctx()
                .request_repaint_after(Duration::from_secs_f64(next.max(0.05)));
        }
        if matches!(self.stage, Stage::Running { .. } | Stage::Done) {
            return (start, close);
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.with_layout(
                egui::Layout::right_to_left(egui::Align::Center),
                |ui| match &self.stage {
                    Stage::Ask => {
                        start = ui.button("Update now").clicked();
                        close = ui.button("Later").clicked();
                    }
                    Stage::Failed(_) => start = ui.button("Try again").clicked(),
                    Stage::Running { .. } | Stage::Done => {}
                },
            );
        });
        (start, close)
    }
}

fn card_id() -> egui::Id {
    egui::Id::unique("notefy-update-card")
}

fn installed_text(tag: &str) -> String {
    format!("{tag} runs from the next start: close and open Notefy when it suits you.")
}

/// "44% · 12.4 of 28.1 MB · 3.1 MB/s · 5 s left"
fn download_text(done: u64, all: u64, elapsed: Duration) -> String {
    let mb = |b: f64| format!("{:.1}", b / 1e6);
    let percent = done * 100 / all.max(1);
    let mut out = format!("{percent}% · {} of {} MB", mb(done as f64), mb(all as f64));
    if let Some(left) = update::time_left(done, all, elapsed) {
        let speed = mb(done as f64 / elapsed.as_secs_f64());
        let secs = left.as_secs_f64().ceil() as u64;
        let left = match secs {
            60.. => format!("{} min {} s", secs / 60, secs % 60),
            _ => format!("{secs} s"),
        };
        out += &format!(" · {speed} MB/s · {left} left");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn download_is_described() {
        let s = Duration::from_secs;
        let t = download_text(7_000_000, 28_000_000, s(2));
        assert_eq!(t, "25% · 7.0 of 28.0 MB · 3.5 MB/s · 6 s left");
        let t = download_text(1_000_000, 28_000_000, s(5));
        assert!(t.ends_with("2 min 15 s left"), "{t}");
        assert_eq!(download_text(0, 28_000_000, s(0)), "0% · 0.0 of 28.0 MB");
    }

    #[test]
    fn flies_to_the_corner_and_tells_the_end() {
        let root = std::env::temp_dir().join(format!("notefy-updating-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let mut app = Notefy::with_vault(root.clone());
        let ctx = egui::Context::default();
        crate::theme::install_fonts(&ctx);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 800.0));
        let frame = |app: &mut Notefy, focused| {
            let input = egui::RawInput {
                screen_rect: Some(screen),
                focused,
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| app.update_dialog(ui.ctx()));
            out.textures_delta.clear(); // egui panics on unhandled ones
        };
        // the PDFs are to the right of it
        app.page = screen.with_max_x(900.0);
        let card = || ctx.memory(|m| m.area_rect(card_id()));
        let (tx, rx) = channel();
        app.newer = Some(rx);
        frame(&mut app, true);
        assert!(app.update.is_none());
        tx.send("v9.9.8".to_string()).unwrap();
        tx.send("v9.9.9".to_string()).unwrap();
        for _ in 0..5 {
            frame(&mut app, true);
        }
        assert_eq!(app.update.as_ref().unwrap().tag, "v9.9.9"); // only the newest
        let asked = app.update.as_ref().unwrap().from;
        assert!(asked.center().distance(screen.center()) < 5.0, "{asked:?}");
        assert_eq!(card(), None);

        let (_tx, rx) = channel();
        let d = app.update.as_mut().unwrap();
        d.left = Instant::now();
        d.stage = Stage::Running {
            rx,
            step: Step::Download(0, 0),
            since: Instant::now(),
        };
        let mut way = vec![];
        for _ in 0..40 {
            frame(&mut app, true);
            way.extend(card().map(|r| r.right_bottom()));
            std::thread::sleep(Duration::from_millis(20));
        }
        let end = app.page.right_bottom() - CARD_GAP;
        assert!(way[1].distance(asked.right_bottom()) < 60.0, "{way:?}");
        assert!(way.last().unwrap().distance(end) < 2.0, "{way:?}");
        assert!(way.is_sorted_by(|a, b| a.y <= b.y + 1.0), "{way:?}");
        assert!(card().unwrap().width() < asked.width() - 40.0);

        // the word count ends up above the card
        let mut lift = 0.0;
        for _ in 0..60 {
            let mut out = ctx.run_ui(Default::default(), |ui| lift = app.status_lift(ui.ctx()));
            out.textures_delta.clear();
        }
        assert!(lift >= card().unwrap().height() + 10.0);
        // it stays on the note's page, also on a narrow one
        app.page = screen.with_max_x(300.0);
        for _ in 0..5 {
            frame(&mut app, true);
        }
        assert!(app.page.contains_rect(card().unwrap()), "{:?}", card());

        // whether the window is in use decides how the end is told
        for focused in [true, false] {
            let (tx, rx) = channel();
            let (answer, in_use) = channel();
            app.update.as_mut().unwrap().stage = Stage::Running {
                rx,
                step: Step::Install,
                since: Instant::now(),
            };
            frame(&mut app, focused);
            assert_eq!(in_use.try_recv(), Err(TryRecvError::Empty));
            tx.send(Progress::Finished(Ok(()), answer)).unwrap();
            frame(&mut app, focused);
            assert_eq!(in_use.try_recv(), Ok(focused));
            assert!(matches!(app.update.as_ref().unwrap().stage, Stage::Done));
        }
        fs::remove_dir_all(&root).unwrap();
    }
}
