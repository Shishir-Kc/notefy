//! "Source" popup: the vault's PDFs, searchable by name, and adding one (copied to `Source/`).

use super::widgets::{fit_width, note_row_text};
use super::*;
use crate::icon;
use eframe::egui::{self, FontId, Key, Margin, RichText, Stroke};

/// State of the open popup.
pub(crate) struct SourceDialog {
    query: String,
    /// Every PDF of the vault.
    files: Vec<PathBuf>,
    sel: usize,
    focused: bool,
    /// The added PDF arrives here while its picker is open (`None` in it = cancelled).
    adding: Option<Receiver<Result<Option<PathBuf>, String>>>,
}

impl Notefy {
    pub(crate) fn open_source(&mut self) {
        self.source = Some(SourceDialog {
            query: String::new(),
            files: find_pdfs(&self.vault, ""),
            sel: 0,
            focused: false,
            adding: None,
        });
    }

    /// List the PDFs again if the popup is open.
    pub(crate) fn refresh_source(&mut self) {
        if let Some(d) = &mut self.source {
            d.files = find_pdfs(&self.vault, "");
        }
    }

    pub(crate) fn source_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.source.take() else {
            return;
        };
        let p = self.pal();
        match d.adding.as_ref().map(|rx| rx.try_recv()) {
            None | Some(Err(TryRecvError::Empty)) => {}
            Some(answer) => {
                d.adding = None;
                match answer {
                    Ok(Ok(Some(path))) => {
                        d.files = find_pdfs(&self.vault, "");
                        d.query.clear();
                        d.sel = d.files.iter().position(|f| *f == path).unwrap_or(0);
                        let name = path.file_name().unwrap_or_default().to_string_lossy();
                        self.flash(format!("Added {name}"));
                    }
                    Ok(Err(e)) => self.flash(e),
                    Ok(Ok(None)) | Err(_) => {}
                }
            }
        }
        let list: Vec<PathBuf> = d
            .files
            .iter()
            .filter(|f| name_has(f, &d.query))
            .cloned()
            .collect();

        // before the text box sees them
        let (up, down, enter) = ctx.input_mut(|i| {
            (
                i.consume_key(egui::Modifiers::NONE, Key::ArrowUp),
                i.consume_key(egui::Modifiers::NONE, Key::ArrowDown),
                i.consume_key(egui::Modifiers::NONE, Key::Enter),
            )
        });
        let n = list.len();
        if n > 0 {
            d.sel = (d.sel.min(n - 1) + usize::from(down) + if up { n - 1 } else { 0 }) % n;
        }
        let mut chosen = enter.then(|| list.get(d.sel).cloned()).flatten();
        let (mut add, mut close) = (false, false);
        let modal = egui::Modal::new(egui::Id::unique("notefy-source-modal"))
            .frame(
                egui::Frame::new()
                    .fill(p.panel)
                    .stroke(Stroke::new(1.0, p.border))
                    .corner_radius(8)
                    .inner_margin(Margin::same(20)),
            )
            .show(ctx, |ui| {
                ui.set_width(fit_width(ctx, 440.0));
                ui.horizontal(|ui| {
                    let title = format!("{}  Source", icon::PDF);
                    ui.label(RichText::new(title).size(16.0).strong());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let label = if d.adding.is_some() {
                            "Adding…".into()
                        } else {
                            format!("{}  Add PDF", icon::ADD)
                        };
                        let b = ui.add_enabled(d.adding.is_none(), egui::Button::new(label));
                        add = b.clicked();
                    });
                });
                ui.add_space(10.0);
                let r = ui.add(
                    egui::TextEdit::singleline(&mut d.query)
                        .hint_text("Search PDFs by name")
                        .desired_width(f32::INFINITY),
                );
                if !std::mem::replace(&mut d.focused, true) {
                    r.request_focus();
                }
                if r.changed() {
                    d.sel = 0;
                }
                ui.add_space(10.0);
                if list.is_empty() {
                    let msg = if d.files.is_empty() {
                        "No PDFs yet. Added ones are copied to the Source folder."
                    } else {
                        "No matching PDFs"
                    };
                    ui.label(RichText::new(msg).size(13.0).color(p.muted));
                }
                const ROW: f32 = 32.0;
                // explicit height: a modal lays out inside last frame's size
                let room = (ctx.content_rect().height() - 220.0).max(ROW);
                let h = (n as f32 * ROW).min(ROW * 10.0).min(room);
                ui.spacing_mut().item_spacing.y = 0.0;
                egui::ScrollArea::vertical()
                    .max_height(h)
                    .min_scrolled_height(h)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        for (i, path) in list.iter().enumerate() {
                            let (rect, resp) = ui.allocate_exact_size(
                                egui::vec2(ui.available_width(), ROW),
                                egui::Sense::click(),
                            );
                            let active = i == d.sel;
                            if active || resp.hovered() {
                                ui.painter().rect_filled(rect, 4.0, p.surface);
                            }
                            if active && (up || down) {
                                resp.scroll_to_me(None);
                            }
                            ui.painter().text(
                                egui::pos2(rect.left() + 10.0, rect.center().y),
                                egui::Align2::LEFT_CENTER,
                                icon::PDF,
                                FontId::proportional(14.0),
                                p.muted,
                            );
                            let name = path.file_name().unwrap_or_default().to_string_lossy();
                            let folder = path
                                .parent()
                                .and_then(|d| d.strip_prefix(&self.vault).ok())
                                .map(|d| d.to_string_lossy().into_owned())
                                // where they normally are: not worth saying
                                .filter(|d| d != SOURCE_DIR)
                                .unwrap_or_default();
                            let x = rect.left() + 36.0..rect.right() - 10.0;
                            let text = (name.as_ref(), folder.as_str());
                            note_row_text(ui, &resp, x, text, (14.0, p.text), active);
                            if resp.clicked() {
                                chosen = Some(path.clone());
                            }
                        }
                    });
                ui.add_space(14.0);
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        close = ui.button("Close").clicked();
                    });
                });
            });
        close |= modal.should_close();
        if let Some(path) = chosen {
            self.open_pdf(ctx, path);
            return;
        }
        if close {
            return;
        }
        if add {
            let dialog = rfd::FileDialog::new()
                .set_title("Add PDF")
                .add_filter("PDF", &["pdf", "PDF"]);
            let (tx, rx) = channel();
            let (vault, ctx) = (self.vault.clone(), ctx.clone());
            // off the UI thread: the picker and copying a big file both take their time
            std::thread::spawn(move || {
                let added = dialog.pick_file().map(|src| add_source(&vault, &src));
                let _ = tx.send(added.transpose());
                ctx.request_repaint();
            });
            d.adding = Some(rx);
        }
        self.source = Some(d);
    }
}
