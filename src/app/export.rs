//! "Export to PDF": the open note drawn off screen by the editor itself, shown as the finished
//! PDF, then saved where the user says.

use super::pdf_pane::PdfPane;
use super::widgets::fit_width;
use super::*;
use crate::{
    export::{PAGE, PPP, Sheet},
    icon,
};
use eframe::egui::{Color32, RichText, vec2};

/// The preview.
pub(crate) struct ExportDialog {
    name: String,
    /// The note as drawn when the preview was opened.
    sheet: Arc<Sheet>,
    /// Dark on white paper instead of the app's colors.
    ink_saving: bool,
    pane: PdfPane,
    /// The file, once made.
    made: Receiver<Arc<Vec<u8>>>,
    pdf: Option<Arc<Vec<u8>>>,
}

impl ExportDialog {
    fn new(ctx: &egui::Context, name: String, sheet: Arc<Sheet>, ink_saving: bool) -> Self {
        let (tx, made) = channel();
        let drawn = sheet.clone();
        let make = move || {
            let pdf = Arc::new(drawn.pdf(ink_saving));
            let _ = tx.send(pdf.clone());
            Ok(pdf)
        };
        Self {
            pane: PdfPane::new(ctx, PathBuf::from(&name), make),
            name,
            sheet,
            ink_saving,
            made,
            pdf: None,
        }
    }
}

impl Notefy {
    pub(crate) fn open_export(&mut self, ctx: &egui::Context) {
        self.commit_title();
        let name = format!("{}.pdf", self.current_title());
        let sheet = Arc::new(self.draw_sheet());
        self.export = Some(ExportDialog::new(ctx, name, sheet, false));
    }

    /// The open note as reading mode shows it, on one page as long as it needs.
    // shortcut: a million points (about 970 pages) at most; draw in parts if a note is ever longer
    pub(super) fn draw_sheet(&mut self) -> Sheet {
        let ctx = egui::Context::default();
        install_fonts(&ctx);
        apply_theme(&ctx);
        let mut input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                vec2(PAGE[0], 1e6),
            )),
            max_texture_side: Some(16384),
            ..Default::default()
        };
        let window = input.viewports.entry(input.viewport_id).or_default();
        window.native_pixels_per_point = Some(PPP);

        // formulas and images are textures of the context they were made for
        let formulas = std::mem::take(&mut self.formulas);
        let drawn = self.images_for(&ctx);
        let images = std::mem::replace(&mut self.images, drawn);
        let reading = std::mem::replace(&mut self.tabs[self.active].reading, true);
        let find = self.find.take();
        self.sel_menu = None;
        self.exporting = true;
        let out = ctx.run_ui(input, |ui| self.editor(ui));
        self.exporting = false;
        self.find = find;
        self.tabs[self.active].reading = reading;
        self.formulas = formulas;
        let drawn = std::mem::replace(&mut self.images, images);
        let photos = drawn.values().filter_map(|i| i.texture_id()).collect();
        Sheet::new(&ctx, out, self.pal().bg, photos)
    }

    pub(crate) fn export_dialog(&mut self, ctx: &egui::Context) {
        let p = self.pal();
        let Some(d) = &mut self.export else { return };
        if let Ok(pdf) = d.made.try_recv() {
            d.pdf = Some(pdf);
        }
        let (mut close, mut save) = (false, false);
        let mut ink_saving = d.ink_saving;
        let modal = egui::Modal::new(egui::Id::unique("notefy-export-modal"))
            .backdrop_color(Color32::from_black_alpha(110))
            .frame(
                egui::Frame::new()
                    .fill(p.panel)
                    .stroke(Stroke::new(1.0, p.border))
                    .corner_radius(8)
                    .inner_margin(Margin::same(20)),
            )
            .show(ctx, |ui| {
                let w = fit_width(ctx, 760.0);
                ui.set_width(w);
                ui.horizontal(|ui| {
                    let title = format!("{}  Export to PDF", icon::PDF);
                    ui.label(RichText::new(title).size(16.0).strong());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        close = ui.button("Close").clicked();
                        let ready = d.pdf.is_some();
                        let button = egui::Button::new("Save as…").fill(p.surface);
                        save = ui.add_enabled(ready, button).clicked();
                        ui.checkbox(&mut ink_saving, "Ink saving")
                            .on_hover_text("Dark text on white paper, for printing");
                    });
                });
                ui.add_space(10.0);
                let h = (ctx.content_rect().height() - 160.0).max(160.0);
                let (rect, _) = ui.allocate_exact_size(vec2(w, h), egui::Sense::hover());
                ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
                    d.pane.show(ui, p, 1.0);
                });
            });
        close |= modal.should_close();
        if ink_saving != d.ink_saving {
            // made again; it can't be saved until it is there
            *d = ExportDialog::new(ctx, d.name.clone(), d.sheet.clone(), ink_saving);
            return;
        }
        if save && let Some(pdf) = d.pdf.clone() {
            let dialog = rfd::FileDialog::new()
                .set_title("Export to PDF")
                .add_filter("PDF", &["pdf"])
                .set_file_name(&d.name);
            self.pick(ctx, Pick::Export(pdf), || dialog.save_file());
        }
        if close {
            self.export = None;
        }
    }

    /// Write the exported PDF where the user chose.
    pub(crate) fn save_export(&mut self, mut to: PathBuf, pdf: &[u8]) {
        if !is_pdf(&to) {
            to.as_mut_os_string().push(".pdf");
            // the file picker asked about another name
            if to.exists() {
                self.flash(format!("Not exported: {} already exists", to.display()));
                return;
            }
        }
        match fs::write(&to, pdf) {
            Ok(()) => {
                self.export = None;
                self.flash(format!("Exported to {}", to.display()));
            }
            Err(e) => self.flash(format!("Export failed: {e}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdf;

    #[test]
    fn exports_what_the_app_draws() {
        let dir = std::env::temp_dir().join(format!("notefy-export-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let mut md = "# Big **title**\n\nSome *slanted* text with $x^2$ and ünï → 日.\n\n\
                      $$\\int_0^1 \\frac{a}{b}\\,dx$$\n\n| A | B |\n|---|---|\n| one | two |\n\n\
                      - [x] done\n- [ ] open\n\n> quote\n\n```python\nprint(\"hi\")\n```\n"
            .to_string();
        for i in 0..60 {
            md.push_str(&format!("Line number {i}\n\n"));
        }
        let note = dir.join("My note.md");
        fs::write(&note, &md).unwrap();
        let mut app = Notefy::with_vault(dir.clone());
        app.open(note);
        let sheet = app.draw_sheet();
        assert!(!app.reading() && !app.exporting && app.buffer == md);
        assert!(app.formulas.borrow().is_empty()); // its formulas are another context's
        let bytes = sheet.pdf(false);
        let file = dir.join("out.pdf");
        app.save_export(dir.join("out"), &bytes);
        assert_eq!(fs::read(&file).unwrap(), bytes);
        // never over a file the picker didn't ask about
        app.save_export(dir.join("out"), b"other");
        assert_eq!(fs::read(&file).unwrap(), bytes);

        let text = pdf::read_text(&file, 9).unwrap();
        assert!(
            text.contains("My note") && text.contains("Big title"),
            "{text}"
        );
        assert!(text.contains("Some slanted text with"), "{text}");
        assert!(text.contains("ünï → 日") && !text.contains("**"), "{text}");
        for i in 0..60 {
            assert_eq!(
                text.matches(&format!("number {i}\n")).count(),
                1,
                "{i}: {text}"
            );
        }
        assert!(text.contains("--- page 2 ---"));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn preview_shows_the_finished_file() {
        let dir = std::env::temp_dir().join(format!("notefy-preview-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut app = Notefy::with_vault(dir.clone()); // with the Welcome note
        let ctx = egui::Context::default();
        install_fonts(&ctx);
        let run = |app: &mut Notefy, events: Vec<egui::Event>| {
            let size = vec2(900.0, 700.0);
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| app.export_dialog(ui.ctx()));
            out.textures_delta.clear();
        };
        let frame = |app: &mut Notefy| run(app, vec![]);
        app.open_export(&ctx);
        let wait = |app: &mut Notefy| {
            let start = Instant::now();
            while !app.export.as_ref().unwrap().pane.drawn() {
                assert!(start.elapsed() < Duration::from_secs(60), "no preview");
                frame(app);
                std::thread::sleep(Duration::from_millis(20));
            }
            app.export.as_ref().unwrap().pdf.clone().unwrap()
        };
        let dark = wait(&mut app);
        // click along the header until "Ink saving", left of the buttons, is hit
        for at in (0..200)
            .map(|i| egui::pos2(300.0 + (i % 40) as f32 * 10.0, 60.0 + (i / 40) as f32 * 8.0))
        {
            if app.export.as_ref().is_none_or(|e| e.ink_saving) {
                break;
            }
            for pressed in [true, false] {
                let click = egui::Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                };
                run(&mut app, vec![egui::Event::PointerMoved(at), click]);
            }
        }
        assert!(
            app.export
                .as_ref()
                .is_some_and(|e| e.ink_saving && e.pdf.is_none())
        );
        assert_ne!(wait(&mut app), dark);
        assert!(app.export.as_ref().unwrap().pdf.is_some());
        let pdf = app.export.as_ref().unwrap().pdf.clone().unwrap();
        app.save_export(dir.join("w.pdf"), &pdf);
        assert!(app.export.is_none() && dir.join("w.pdf").exists());
        fs::remove_dir_all(&dir).unwrap();
    }
}
