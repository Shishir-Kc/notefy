//! Settings window (gear at the bottom of the sidebar): live typing, beta mode, and with it Notefy AI's
//! settings (`ai_settings` in `companion.rs`).

use super::widgets::fit_width;
use super::*;
use crate::icon;
use eframe::egui::{Color32, RichText};

/// The title of a group of settings.
pub(super) fn heading(ui: &mut egui::Ui, text: &str) {
    ui.add_space(14.0);
    ui.label(RichText::new(text).strong().color(DARK.text));
    ui.add_space(6.0);
}

/// A small explanation under a setting.
pub(super) fn note(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).small().color(DARK.muted));
}

impl Notefy {
    pub(crate) fn settings_dialog(&mut self, ctx: &egui::Context) {
        if !self.settings_open {
            return;
        }
        let p = self.pal();
        let (mut close, mut keys) = (false, false);
        let modal = egui::Modal::new(egui::Id::unique("notefy-settings"))
            // from the top: it grows when beta mode is turned on
            .area(
                egui::Modal::default_area(egui::Id::unique("notefy-settings-area"))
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
                ui.set_width(fit_width(ctx, 520.0));
                ui.horizontal(|ui| {
                    let title = format!("{}  Settings", icon::GEAR);
                    ui.label(RichText::new(title).size(16.0).strong());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        close = ui.button("Close").clicked();
                    });
                });
                let h = (ctx.content_rect().height() - 160.0).max(120.0);
                egui::ScrollArea::vertical()
                    .max_height(h)
                    .min_scrolled_height(h)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        heading(ui, "General");
                        let mut beta = self.beta;
                        if ui.checkbox(&mut beta, "Beta mode").changed() {
                            self.set_beta(beta);
                        }
                        note(ui, "Turns on features still being tested: Notefy AI.");
                        ui.add_space(6.0);
                        let mut live = self.live_typing;
                        if ui
                            .checkbox(&mut live, "Live typing on shared pages")
                            .changed()
                        {
                            self.set_live_typing(live);
                        }
                        note(
                            ui,
                            "Whoever has a shared note's page open sees every letter as you type. \
                             Off: they see the saved note when they load the page.",
                        );
                        ui.add_space(6.0);
                        keys = ui.button("Keyboard shortcuts…").clicked();
                        if self.beta {
                            self.ai_settings(ui);
                        } else {
                            heading(ui, "Notefy AI");
                            note(
                                ui,
                                "Turn on Beta mode above to use it and to set its provider, \
                                 model, what it may do, temporary chats and sign-in.",
                            );
                        }
                    });
            });
        if keys {
            self.help = Some(0);
        }
        if close || keys || modal.should_close() {
            self.settings_open = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// All text painted in a frame of the settings window.
    fn shown(app: &mut Notefy, ctx: &egui::Context) -> String {
        fn text(s: &egui::Shape, out: &mut String) {
            match s {
                egui::Shape::Vec(v) => v.iter().for_each(|s| text(s, out)),
                egui::Shape::Text(t) => *out += &format!("{}\n", t.galley.text()),
                _ => {}
            }
        }
        let mut all = String::new();
        for _ in 0..3 {
            let size = egui::vec2(900.0, 1000.0);
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| app.settings_dialog(ui.ctx()));
            out.textures_delta.clear();
            all.clear();
            out.shapes.iter().for_each(|s| text(&s.shape, &mut all));
        }
        all
    }

    #[test]
    fn ai_settings_need_beta_mode() {
        let root = std::env::temp_dir().join(format!("notefy-settings-{}", std::process::id()));
        let mut app = Notefy::with_vault(root.clone());
        let ctx = egui::Context::default();
        install_fonts(&ctx);
        assert_eq!(shown(&mut app, &ctx), "");
        app.settings_open = true;
        app.beta = false;
        let off = shown(&mut app, &ctx);
        assert!(
            off.contains("Turn on Beta mode above") && !off.contains("Provider"),
            "{off}"
        );
        app.beta = true;
        let on = shown(&mut app, &ctx);
        for part in [
            "Beta mode",
            "Provider",
            "Temporary chats",
            "API keys",
            "Check again",
        ] {
            assert!(on.contains(part), "{part}: {on}");
        }
        fs::remove_dir_all(&root).unwrap();
    }
}
