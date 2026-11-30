//! PDF pane to the right of the note: pages below each other, zoom (Ctrl+scroll), close.

use super::widgets::{ICON_BTN, icon_button, truncated};
use super::*;
use crate::{
    icon,
    pdf::{self, Doc, Event},
};
use eframe::egui::{self, Align2, Color32, FontId, Rect, RichText, Vec2, pos2, vec2};

/// Space around and between pages.
const GAP: f32 = 12.0;
/// Most pixels a page is drawn with, to bound memory; beyond it, it is stretched.
const MAX_PIXELS: f32 = 16e6;

/// The open PDF.
pub(crate) struct PdfPane {
    path: PathBuf,
    doc: Doc,
    /// Page sizes in points, or why it can't be shown (`None` = still opening).
    sizes: Option<Result<Vec<Vec2>, String>>,
    /// 1 = the widest page fits the pane.
    zoom: f32,
    /// Screen points per PDF point and scroll offset last frame, to keep the place on a zoom.
    scale: f32,
    offset: Vec2,
    /// Drawn pages near the view: their scale and picture (`None` = can't be drawn).
    pages: HashMap<usize, (f32, Option<egui::TextureHandle>)>,
    /// A page is being drawn.
    waiting: bool,
}

impl Notefy {
    /// Show `path` in the pane.
    pub(crate) fn open_pdf(&mut self, ctx: &egui::Context, path: PathBuf) {
        let ctx = ctx.clone();
        self.pdf = Some(PdfPane {
            doc: pdf::open(path.clone(), move || ctx.request_repaint()),
            path,
            sizes: None,
            zoom: 1.0,
            scale: 0.0,
            offset: Vec2::ZERO,
            pages: HashMap::new(),
            waiting: false,
        });
    }

    /// Open the PDF a link in the open note points to.
    pub(crate) fn open_pdf_link(&mut self, ctx: &egui::Context, target: &str) {
        match find_pdf(&self.vault, &self.base_dir(), target) {
            Some(path) => self.open_pdf(ctx, path),
            None => self.flash(format!("PDF not found: {target}")),
        }
    }

    /// Follow a renamed, moved or deleted file (see `remap_paths`).
    pub(crate) fn remap_pdf(&mut self, f: impl Fn(&Path) -> Option<PathBuf>) {
        self.pdf = self.pdf.take().and_then(|mut d| {
            d.path = f(&d.path)?;
            Some(d)
        });
    }

    pub(crate) fn pdf_pane(&mut self, ui: &mut egui::Ui) {
        let room = ui.available_width();
        // too narrow for both (sidebar open in a small window): back when there is room
        if room < 360.0 {
            return;
        }
        let p = self.pal();
        let Some(mut d) = self.pdf.take() else { return };
        let mut close = false;
        egui::Panel::right("pdf-pane")
            .resizable(true)
            .default_size(room * 0.5)
            .size_range(180.0..=(room - 180.0))
            .frame(egui::Frame::new().fill(p.panel))
            .show(ui, |ui| close = d.show(ui, p));
        if !close {
            self.pdf = Some(d);
        }
    }
}

impl PdfPane {
    /// Take in what the worker finished.
    fn events(&mut self, ctx: &egui::Context) {
        loop {
            match self.doc.rx.try_recv() {
                Ok(Event::Opened(r)) => self.sizes = Some(r),
                Ok(Event::Page { page, scale, image }) => {
                    self.waiting = false;
                    let tex =
                        image.map(|i| ctx.load_texture("pdf", i, egui::TextureOptions::LINEAR));
                    self.pages.insert(page, (scale, tex));
                }
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {
                    self.sizes
                        .get_or_insert(Err("Opening the PDF failed".into()));
                    return;
                }
            }
        }
    }

    /// Draw the pane; true = close it.
    fn show(&mut self, ui: &mut egui::Ui, p: &Palette) -> bool {
        self.events(ui.ctx());
        let mut close = false;
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        ui.spacing_mut().scroll.fade.strength = 0.0; // looks like dirt on white pages
        egui::Panel::top("pdf-bar")
            .exact_size(40.0)
            .frame(
                egui::Frame::new()
                    .fill(p.panel)
                    .inner_margin(Margin::symmetric(8, 0)),
            )
            .show(ui, |ui| {
                ui.horizontal_centered(|ui| close = self.bar(ui, p));
            });
        let sizes = match &self.sizes {
            Some(Ok(s)) => s.clone(),
            other => {
                let text = match other {
                    Some(Err(e)) => e.as_str(),
                    _ => "Opening…",
                };
                ui.centered_and_justified(|ui| ui.label(RichText::new(text).color(p.muted)));
                return close;
            }
        };
        let view = ui.available_rect_before_wrap();
        if ui.rect_contains_pointer(view) {
            self.zoom = (self.zoom * ui.input(|i| i.zoom_delta())).clamp(0.25, 8.0);
        }
        let widest = sizes.iter().fold(1.0_f32, |w, s| w.max(s.x));
        let fit = ((view.width() - 2.0 * GAP) / widest).max(0.01);
        let scale = fit * self.zoom;
        let height: f32 = GAP + sizes.iter().map(|s| s.y * scale + GAP).sum::<f32>();
        let content = vec2((widest * scale + 2.0 * GAP).max(view.width()), height);

        let mut area = egui::ScrollArea::both().auto_shrink(false);
        if self.scale > 0.0 && self.scale != scale {
            // zoomed or resized: keep the middle of the view where it was
            let half = view.size() / 2.0;
            let to = (self.offset + half) * (scale / self.scale) - half;
            area = area.scroll_offset(to.max(Vec2::ZERO));
        }
        self.scale = scale;

        let (ppp, max_side) = ui.input(|i| (i.pixels_per_point(), i.max_texture_side as f32));
        let mut wanted = None;
        let out = area.show_viewport(ui, |ui, shown| {
            let (rect, _) = ui.allocate_exact_size(content, egui::Sense::hover());
            let mut y = GAP;
            for (i, s) in sizes.iter().enumerate() {
                let size = *s * scale;
                let at = Rect::from_min_size(pos2((content.x - size.x) / 2.0, y), size);
                y += size.y + GAP;
                // pages more than a screen away are dropped and drawn again when they come back
                if !at.intersects(shown.expand(shown.height())) {
                    self.pages.remove(&i);
                    continue;
                }
                if !at.intersects(shown) {
                    continue;
                }
                let r = at.translate(rect.min.to_vec2());
                ui.painter().rect_filled(r, 0.0, Color32::WHITE);
                // one drawn for another zoom is stretched until the new one is there
                match self.pages.get(&i) {
                    Some((_, Some(t))) => {
                        let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                        ui.painter().image(t.id(), r, uv, Color32::WHITE);
                    }
                    Some((_, None)) => {
                        ui.painter().text(
                            r.center(),
                            Align2::CENTER_CENTER,
                            "This page can't be shown",
                            FontId::proportional(13.0),
                            Color32::DARK_GRAY,
                        );
                    }
                    None => {}
                }
                let px = (scale * ppp)
                    .min(max_side / s.x.max(s.y))
                    .min((MAX_PIXELS / (s.x * s.y)).sqrt());
                let sharp = self
                    .pages
                    .get(&i)
                    .is_some_and(|(have, _)| (have / px - 1.0).abs() < 0.01);
                if !sharp {
                    wanted.get_or_insert((i, px));
                }
            }
        });
        self.offset = out.state.clamped_offset();
        // one at a time, so a quick scroll doesn't queue pages that are gone by then
        if let (false, Some(job)) = (self.waiting, wanted) {
            self.waiting = self.doc.tx.send(job).is_ok();
        }
        close
    }

    /// Name, page number, zoom and close; true = close.
    fn bar(&mut self, ui: &mut egui::Ui, p: &Palette) -> bool {
        let name = self
            .path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let mut close = false;
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            close = icon_button(ui, icon::CLOSE, "Close the PDF", false).clicked();
            if icon_button(ui, icon::ADD, "Zoom in (Ctrl+scroll)", false).clicked() {
                self.zoom = (self.zoom * 1.25).min(8.0);
            }
            let percent = RichText::new(format!("{:.0}%", self.zoom * 100.0)).size(12.0);
            if ui
                .add(egui::Button::new(percent.color(p.muted)).frame(false))
                .on_hover_text("Fit the width")
                .clicked()
            {
                self.zoom = 1.0;
            }
            if icon_button(ui, icon::REMOVE, "Zoom out (Ctrl+scroll)", false).clicked() {
                self.zoom = (self.zoom / 1.25).max(0.25);
            }
            if let Some(Ok(sizes)) = &self.sizes {
                // the page at the top of the view
                let mut y = GAP;
                let n = sizes.iter().take_while(|s| {
                    y += s.y * self.scale + GAP;
                    y <= self.offset.y + 2.0 * GAP
                });
                let n = (n.count() + 1).min(sizes.len());
                let text = format!("{n} / {}", sizes.len());
                ui.label(RichText::new(text).size(12.0).color(p.muted));
            }
            let room = ui.available_width() - 8.0;
            if room > ICON_BTN {
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    let g = truncated(ui, &name, 13.5, p.text, room);
                    ui.label(g).on_hover_text(self.path.display().to_string());
                });
            }
        });
        close
    }
}
