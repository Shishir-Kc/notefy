//! "Invitation code" dialog: checks a code with the backend, which unlocks the cloud features.

use super::widgets::fit_width;
use super::*;
use crate::{
    cloud::{self, Cloud},
    icon,
};
use eframe::egui::{self, Key, RichText};

/// State of the open dialog.
#[derive(Default)]
pub(crate) struct InviteDialog {
    code: String,
    error: String,
    /// The backend's answer arrives here while a code is being checked.
    checking: Option<Receiver<Result<(), String>>>,
    focused: bool,
}

impl Notefy {
    /// Start (or restart) the cloud worker from the saved settings.
    pub(crate) fn start_cloud(&mut self, ctx: &egui::Context) {
        let ctx = ctx.clone();
        self.cloud = Cloud::from_config(move || ctx.request_repaint());
    }

    pub(crate) fn invite_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.invite.take() else {
            return;
        };
        let p = self.pal();
        match d.checking.as_ref().map(|rx| rx.try_recv()) {
            None | Some(Err(TryRecvError::Empty)) => {}
            Some(Ok(Ok(()))) => {
                self.start_cloud(ctx);
                self.flash("Invitation accepted: sharing is on");
                return;
            }
            Some(Ok(Err(e))) => (d.error, d.checking) = (e, None),
            Some(Err(TryRecvError::Disconnected)) => {
                (d.error, d.checking) = ("Checking the code failed".into(), None);
            }
        }
        let busy = d.checking.is_some();
        let (mut close, mut submit) = (false, false);
        let modal = egui::Modal::new(egui::Id::unique("notefy-invite-modal"))
            .frame(
                egui::Frame::new()
                    .fill(p.panel)
                    .stroke(Stroke::new(1.0, p.border))
                    .corner_radius(8)
                    .inner_margin(Margin::same(20)),
            )
            .show(ctx, |ui| {
                ui.set_width(fit_width(ctx, 400.0));
                let title = format!("{}  Invitation code", icon::KEY);
                ui.label(RichText::new(title).size(16.0).strong());
                ui.add_space(8.0);
                let about = if self.cloud.is_some() {
                    "This computer is connected. Another code starts a new, empty cloud space: \
                     links and cloud copies made so far can't be reached from here any more."
                } else {
                    "Enter your code to turn on cloud copies and sharing. Notes you save are \
                     then uploaded to the Notefy server."
                };
                ui.label(RichText::new(about).size(13.0).color(p.muted));
                ui.add_space(10.0);
                let r = ui.add_enabled(
                    !busy,
                    egui::TextEdit::singleline(&mut d.code)
                        .hint_text("XXXX-XXXX-XXXX-XXXX")
                        .desired_width(f32::INFINITY),
                );
                if !std::mem::replace(&mut d.focused, true) {
                    r.request_focus();
                }
                submit = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                if !d.error.is_empty() {
                    ui.add_space(6.0);
                    ui.label(RichText::new(&d.error).color(ui.visuals().error_fg_color));
                }
                ui.add_space(14.0);
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let label = if busy { "Checking…" } else { "Activate" };
                        submit |= ui.add_enabled(!busy, egui::Button::new(label)).clicked();
                        close = ui.add_enabled(!busy, egui::Button::new("Cancel")).clicked();
                    });
                });
            });
        // while checking it stays open: the code may already be used up, so wait for the answer
        close |= modal.should_close();
        if close && !busy {
            return;
        }
        if submit && !busy && !d.code.trim().is_empty() {
            let (tx, rx) = channel();
            let (code, ctx) = (d.code.clone(), ctx.clone());
            std::thread::spawn(move || {
                let _ = tx.send(cloud::redeem(&code));
                ctx.request_repaint();
            });
            d.error.clear();
            d.checking = Some(rx);
        }
        self.invite = Some(d);
    }
}
