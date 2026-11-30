//! Update popup: asks whether to update now or later, then shows the progress and some tips.

use super::widgets::fit_width;
use super::*;
use crate::{
    icon,
    update::{self, Step},
};
use eframe::egui::{self, Margin, RichText, Stroke};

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

/// The popup's state.
pub(crate) struct UpdateDialog {
    /// Release to install.
    tag: String,
    stage: Stage,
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
    Finished(Result<(), String>),
}

impl Notefy {
    /// Look for a newer release in the background.
    pub(crate) fn check_update(&mut self, ctx: &egui::Context) {
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            if let Some(tag) = update::check() {
                let _ = tx.send(tag);
                ctx.request_repaint();
            }
        });
        self.newer = Some(rx);
    }

    pub(crate) fn update_dialog(&mut self, ctx: &egui::Context) {
        // not over another dialog
        if self.update.is_none()
            && ctx.memory(|m| m.top_modal_layer().is_none())
            && let Some(Ok(tag)) = self.newer.as_ref().map(|rx| rx.try_recv())
        {
            let stage = Stage::Ask;
            self.update = Some(UpdateDialog { tag, stage });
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
                Ok(Progress::Finished(Ok(()))) => d.stage = Stage::Done,
                Ok(Progress::Finished(Err(e))) => d.stage = Stage::Failed(e),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    d.stage = Stage::Failed("The update stopped unexpectedly".into());
                }
            }
        }
        let p = self.pal();
        let (mut start, mut close) = (false, false);
        let modal = egui::Modal::new(egui::Id::unique("notefy-update-modal"))
            .frame(
                egui::Frame::new()
                    .fill(p.panel)
                    .stroke(Stroke::new(1.0, p.border))
                    .corner_radius(8)
                    .inner_margin(Margin::same(20)),
            )
            .show(ctx, |ui| {
                ui.set_width(fit_width(ctx, 420.0));
                let muted = |t: String| RichText::new(t).size(13.0).color(p.muted);
                let title = match &d.stage {
                    Stage::Ask => "Update available",
                    Stage::Running { .. } => "Updating Notefy",
                    Stage::Done => "Update installed",
                    Stage::Failed(_) => "Update failed",
                };
                let title = format!("{}  {title}", icon::DOWNLOAD);
                ui.label(RichText::new(title).size(16.0).strong());
                ui.add_space(8.0);
                match &d.stage {
                    Stage::Ask => {
                        let have = env!("CARGO_PKG_VERSION");
                        ui.label(format!("Notefy {} is ready. You have v{have}.", d.tag));
                        ui.add_space(4.0);
                        ui.label(muted("Update now, or be asked at the next start.".into()));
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
                        ui.label(muted(text));
                    }
                    Stage::Done => {
                        ui.label(format!(
                            "Notefy {} runs from the next start: close and open Notefy when it \
                             suits you.",
                            d.tag
                        ));
                    }
                    Stage::Failed(e) => {
                        ui.label(RichText::new(e).color(ui.visuals().error_fg_color));
                        ui.add_space(4.0);
                        ui.label(muted(
                            "Your notes are not affected. Notefy asks again at the next start."
                                .into(),
                        ));
                    }
                }
                if matches!(d.stage, Stage::Ask | Stage::Running { .. }) {
                    ui.add_space(14.0);
                    ui.separator();
                    ui.add_space(8.0);
                    let time = ui.input(|i| i.time);
                    let tip = TIPS[(time / TIP_SECS) as usize % TIPS.len()];
                    ui.label(muted("TIP".into()).size(11.5));
                    // room for two lines, so the popup doesn't change size
                    let w = ui.available_width();
                    ui.allocate_ui(egui::vec2(w, 40.0), |ui| {
                        ui.set_min_size(egui::vec2(w, 40.0));
                        ui.label(RichText::new(tip).size(13.0));
                    });
                    let next = TIP_SECS - time % TIP_SECS;
                    ctx.request_repaint_after(Duration::from_secs_f64(next.max(0.05)));
                }
                ui.add_space(14.0);
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        match &d.stage {
                            Stage::Ask => {
                                start = ui.button("Update now").clicked();
                                close = ui.button("Later").clicked();
                            }
                            // the install itself isn't stopped halfway
                            Stage::Running { step, .. } => {
                                let can = *step != Step::Install;
                                let b = ui.add_enabled(can, egui::Button::new("Cancel"));
                                close = b.clicked();
                            }
                            Stage::Done => close = ui.button("Close").clicked(),
                            Stage::Failed(_) => {
                                start = ui.button("Try again").clicked();
                                close = ui.button("Close").clicked();
                            }
                        }
                    });
                });
            });
        // a click beside it or Esc doesn't cancel a running update
        if modal.should_close() && !matches!(d.stage, Stage::Running { .. }) {
            close = true;
        }
        if close {
            return; // dropping `rx` cancels a download
        }
        if start {
            let (tx, rx) = channel();
            let (tag, ctx) = (d.tag.clone(), ctx.clone());
            std::thread::spawn(move || {
                let done = update::install(&tag, |step| {
                    let ok = tx.send(Progress::Step(step)).is_ok();
                    ctx.request_repaint();
                    ok
                });
                let _ = tx.send(Progress::Finished(done));
                ctx.request_repaint();
            });
            d.stage = Stage::Running {
                rx,
                step: Step::Download(0, 0),
                since: Instant::now(),
            };
        }
        self.update = Some(d);
    }
}

/// "44%  ·  12.4 of 28.1 MB · 3.1 MB/s · 5 s left"
fn download_text(done: u64, all: u64, elapsed: Duration) -> String {
    let mb = |b: f64| format!("{:.1}", b / 1e6);
    let percent = done * 100 / all.max(1);
    let mut out = format!(
        "{percent}%  ·  {} of {} MB",
        mb(done as f64),
        mb(all as f64)
    );
    if let Some(left) = update::time_left(done, all, elapsed) {
        let speed = mb(done as f64 / elapsed.as_secs_f64());
        let secs = left.as_secs_f64().ceil() as u64;
        let left = match secs {
            60.. => format!("{} min {} s", secs / 60, secs % 60),
            _ => format!("{secs} s"),
        };
        out += &format!("  ·  {speed} MB/s  ·  {left} left");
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
        assert_eq!(t, "25%  ·  7.0 of 28.0 MB  ·  3.5 MB/s  ·  6 s left");
        let t = download_text(1_000_000, 28_000_000, s(5));
        assert!(t.ends_with("2 min 15 s left"), "{t}");
        assert_eq!(download_text(0, 28_000_000, s(0)), "0%  ·  0.0 of 28.0 MB");
    }
}
