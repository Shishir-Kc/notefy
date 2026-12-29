//! Pane to the right of the note: a tab per PDF or website (`web_pane.rs`), and the AI
//! Companion's chat as a tab of its own (`companion.rs`). PDFs: pages
//! below each other, zoom (Ctrl+scroll, pinch), right-drag moves them, left-drag selects text to copy.

use super::web_pane::WebPane;
use super::widgets::{ICON_BTN, TabClick, icon_button, icon_button_at, move_tab, tabs, truncated};
use super::*;
use crate::{
    icon,
    pdf::{self, Char, Doc, Event, Job},
};
use eframe::egui::{self, Align2, Color32, FontId, Rect, RichText, Vec2, pos2, vec2};

/// Space around and between pages.
const GAP: f32 = 12.0;
/// Most pixels a page is drawn with, to bound memory; beyond it, it is stretched.
const MAX_PIXELS: f32 = 16e6;

/// A place in the text: page and character.
type Place = (usize, usize);

/// A tab of the pane.
pub(crate) enum Pane {
    Pdf(PdfPane),
    Web(WebPane),
    /// The AI Companion's chat, beside the PDFs it can read.
    Chat,
}

impl Pane {
    /// The PDF's file.
    pub(crate) fn path(&self) -> Option<&Path> {
        match self {
            Pane::Pdf(d) => Some(&d.path),
            Pane::Web(_) | Pane::Chat => None,
        }
    }

    pub(crate) fn title(&self) -> String {
        match self {
            Pane::Pdf(d) => {
                let name = d.path.file_stem().unwrap_or_default();
                name.to_string_lossy().into_owned()
            }
            Pane::Web(w) => w.title().into(),
            Pane::Chat => "Notefy AI".into(),
        }
    }
}

/// An open PDF.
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
    /// Just opened or switched to: scroll to `offset`.
    fresh: bool,
    /// Drawn pages near the view: their scale and picture (`None` = can't be drawn).
    pages: HashMap<usize, (f32, Option<egui::TextureHandle>)>,
    /// A page is being drawn.
    waiting: bool,
    /// Text of the pages near the view and the selected ones.
    texts: HashMap<usize, Vec<Char>>,
    /// Where the text selection began and where it is now.
    selection: Option<(Place, Place)>,
    /// Ctrl+C was pressed: copy once the text of all selected pages is there.
    copy: bool,
}

impl Notefy {
    /// Show `path` in the pane, in the tab that has it already or a new one.
    pub(crate) fn open_pdf(&mut self, ctx: &egui::Context, path: PathBuf) {
        if let Some(i) = self.pdfs.iter().position(|d| d.path() == Some(&*path)) {
            self.switch_pdf(i);
            return;
        }
        let file = path.clone();
        let source = move || fs::read(file).map(Arc::new);
        self.pdfs.push(Pane::Pdf(PdfPane::new(ctx, path, source)));
        self.switch_pdf(self.pdfs.len() - 1);
    }

    pub(crate) fn switch_pdf(&mut self, i: usize) {
        if i >= self.pdfs.len() {
            return;
        }
        if i != self.pdf_at
            && let Some(Pane::Pdf(old)) = self.pdfs.get_mut(self.pdf_at)
        {
            old.pages.clear(); // drawn again when it is back
        }
        self.pdf_at = i;
        if let Pane::Pdf(d) = &mut self.pdfs[i] {
            d.fresh = true;
        }
        self.pdf_hidden = false;
        self.pdf_focus = true;
    }

    /// Show / hide the pane; with nothing to show, the Source popup.
    pub(crate) fn toggle_pdfs(&mut self) {
        if !self.pdfs.is_empty() {
            self.pdf_hidden = !self.pdf_hidden;
            self.pdf_focus = !self.pdf_hidden;
        } else if self.source.take().is_none() {
            self.open_source();
        }
    }

    pub(crate) fn close_pdf(&mut self, i: usize) {
        let closed = self.pdfs.remove(i);
        if self.pdfs.is_empty() && !self.pdf_hidden {
            self.pdf_leaving = Some(closed);
        }
        if i < self.pdf_at || self.pdf_at == self.pdfs.len() {
            self.pdf_at = self.pdf_at.saturating_sub(1);
        }
        if let Some(Pane::Pdf(d)) = self.pdfs.get_mut(self.pdf_at) {
            d.fresh = true;
        }
    }

    /// Open the PDF a link in the open note points to.
    pub(crate) fn open_pdf_link(&mut self, ctx: &egui::Context, target: &str) {
        match find_pdf(&self.vault, &self.base_dir(), target) {
            Some(path) => self.open_pdf(ctx, path),
            None => self.flash(format!("PDF not found: {target}")),
        }
    }

    /// Follow a renamed, moved or deleted file (see `remap_paths`).
    pub(crate) fn remap_pdfs(&mut self, f: impl Fn(&Path) -> Option<PathBuf>) {
        for i in (0..self.pdfs.len()).rev() {
            let Pane::Pdf(d) = &mut self.pdfs[i] else {
                continue;
            };
            match f(&d.path) {
                Some(p) => d.path = p,
                None => self.close_pdf(i),
            }
        }
    }

    pub(crate) fn pdf_pane(&mut self, ui: &mut egui::Ui) {
        self.browser_events(ui.ctx());
        // taken every frame, so a pinch over the note doesn't zoom a PDF opened later
        let pinch = crate::gestures::take_pinch(ui.ctx());
        let room = ui.available_width();
        // too narrow for both (sidebar open in a small window): back when there is room
        let show = room >= 360.0 && !self.pdfs.is_empty() && !self.pdf_hidden;
        let p = self.pal();
        if !self.pdfs.is_empty() {
            self.pdf_leaving = None;
        }
        let titles: Vec<String> = self
            .pdfs
            .iter()
            .chain(&self.pdf_leaving)
            .map(Pane::title)
            .collect();
        let (mut click, mut add) = (None, false);
        let mut open = show;
        let pane = egui::Panel::right("pdf-pane")
            .resizable(true)
            .default_size(room * 0.5)
            .size_range(180.0..=(room - 180.0).max(180.0))
            .drag_to_open(false) // its handle would lie on the note's scroll bar
            .frame(egui::Frame::new().fill(p.bg))
            .show_collapsible(ui, &mut open, |ui| {
                egui::Panel::top("pdf-tabs")
                    .exact_size(40.0)
                    .show_separator_line(false)
                    .frame(egui::Frame::new().fill(p.panel))
                    .show(ui, |ui| {
                        let strip = ui.max_rect();
                        ui.painter().hline(
                            strip.x_range(),
                            strip.bottom() - 0.5,
                            Stroke::new(1.0, p.border),
                        );
                        let x = strip.left() + 8.0;
                        let end;
                        (click, end) = tabs(ui, x, &titles, self.pdf_at, "Close");
                        let plus = Rect::from_center_size(
                            pos2(end + 8.0 + ICON_BTN / 2.0, strip.center().y + 3.0),
                            Vec2::splat(ICON_BTN),
                        );
                        add = icon_button_at(ui, plus, icon::ADD, "Open another PDF", false)
                            .clicked();
                        // ask about what is open here
                        let ai = Rect::from_center_size(
                            pos2(strip.right() - 8.0 - ICON_BTN / 2.0, strip.center().y + 3.0),
                            Vec2::splat(ICON_BTN),
                        );
                        let on = self.companion_shown();
                        if self.beta
                            && icon_button_at(ui, ai, icon::AI, "Ask Notefy AI", on).clicked()
                        {
                            self.toggle_companion_tab();
                        }
                    });
                // the chat needs all of `self`; one sliding away shows nothing
                if matches!(self.pdfs.get(self.pdf_at), Some(Pane::Chat)) {
                    self.companion_ui(ui, true);
                } else {
                    let shown = self.pdfs.get_mut(self.pdf_at);
                    match shown.or(self.pdf_leaving.as_mut()) {
                        Some(Pane::Pdf(d)) => d.show(ui, p, pinch),
                        Some(Pane::Web(w)) => w.show(ui, p),
                        Some(Pane::Chat) | None => {}
                    }
                }
            });
        // dragged shut
        self.pdf_hidden |= show && !open;
        let Some(pane) = pane else {
            self.pdf_leaving = None;
            self.pdf_focus = false;
            return;
        };
        // sliding away: nothing there can be meant any more
        if !show {
            self.pdf_focus = false;
            return;
        }
        let rect = pane.response.rect;
        if ui.memory(|m| m.top_modal_layer().is_none()) {
            // where the mouse is, except while typing: the resting mouse says nothing then
            let used = ui.input(|i| {
                use egui::Event as E;
                let at = i.pointer.latest_pos();
                let inside = at.is_some_and(|pos| rect.contains(pos));
                let any = |f: fn(&E) -> bool| i.events.iter().any(f);
                if any(|e| matches!(e, E::PointerButton { .. })) {
                    Some(inside)
                } else if any(|e| matches!(e, E::Text(_))) && !i.modifiers.alt {
                    Some(false)
                } else if any(|e| matches!(e, E::PointerMoved(_) | E::MouseWheel { .. })) {
                    Some(inside)
                } else {
                    None
                }
            });
            self.pdf_focus = used.unwrap_or(self.pdf_focus);
        }
        match click {
            Some(TabClick::Switch(i)) => self.switch_pdf(i),
            Some(TabClick::Move(from, to)) => {
                move_tab(&mut self.pdfs, &mut self.pdf_at, from, to);
            }
            Some(TabClick::Close(i)) => self.close_pdf(i),
            None if add => self.open_source(),
            None => {}
        }
    }
}

impl PdfPane {
    /// Show the PDF `source` gives (read on a worker thread), named by `path`.
    pub(crate) fn new(
        ctx: &egui::Context,
        path: PathBuf,
        source: impl FnOnce() -> std::io::Result<Arc<Vec<u8>>> + Send + 'static,
    ) -> Self {
        let ctx = ctx.clone();
        Self {
            doc: pdf::open(source, move || ctx.request_repaint()),
            path,
            sizes: None,
            zoom: 1.0,
            scale: 0.0,
            offset: Vec2::ZERO,
            fresh: true,
            pages: HashMap::new(),
            waiting: false,
            texts: HashMap::new(),
            selection: None,
            copy: false,
        }
    }

    /// Is a page on screen? (tests)
    #[cfg(test)]
    pub(crate) fn drawn(&self) -> bool {
        self.pages.values().any(|p| p.1.is_some())
    }

    /// Take in what the worker finished.
    fn events(&mut self, ctx: &egui::Context) {
        loop {
            match self.doc.rx.try_recv() {
                Ok(Event::Opened(r)) => self.sizes = Some(r),
                Ok(Event::Page {
                    page,
                    scale,
                    image,
                    text,
                }) => {
                    self.waiting = false;
                    if let Some(t) = text {
                        self.texts.insert(page, t);
                    }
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

    /// The selected characters of `page`.
    fn selected(&self, page: usize) -> std::ops::Range<usize> {
        let Some((a, b)) = self.selection else {
            return 0..0;
        };
        let (from, to) = (a.min(b), a.max(b));
        let n = self.texts.get(&page).map_or(0, Vec::len);
        match page {
            p if p < from.0 || p > to.0 => 0..0,
            p => {
                let start = if p == from.0 { from.1 } else { 0 };
                let end = if p == to.0 { to.1 } else { n };
                start.min(n)..end.min(n)
            }
        }
    }

    /// The pages the selection is on.
    fn selected_pages(&self) -> std::ops::Range<usize> {
        self.selection
            .map_or(0..0, |(a, b)| a.0.min(b.0)..a.0.max(b.0) + 1)
    }

    /// Right-drag moves the pages, left-drag selects. `pages`: where they are, from `origin`.
    fn mouse(&mut self, ui: &egui::Ui, r: &egui::Response, pages: &[Rect], scale: f32) {
        use egui::PointerButton as B;
        if r.dragged_by(B::Secondary) || (r.dragged() && ui.input(|i| i.any_touches())) {
            ui.scroll_with_delta_animation(r.drag_delta(), egui::style::ScrollAnimation::none());
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
            return;
        }
        let place = |pos: egui::Pos2| -> Option<Place> {
            let pos = pos - r.rect.min.to_vec2();
            // between two pages: the upper one
            let i = pages
                .partition_point(|at| at.top() <= pos.y)
                .saturating_sub(1);
            let at = (pos - pages.get(i)?.min) / scale;
            Some((i, pdf::caret_at(self.texts.get(&i)?, at.to_pos2())?))
        };
        if r.clicked_by(B::Primary) {
            self.selection = None;
        } else if r.drag_started_by(B::Primary) {
            let start = ui.input(|i| i.pointer.press_origin()).and_then(place);
            self.selection = start.map(|s| (s, s));
        } else if r.dragged_by(B::Primary)
            && let Some((start, _)) = self.selection
            && let Some(end) = r.interact_pointer_pos().and_then(place)
        {
            self.selection = Some((start, end));
        }
        if let Some(pos) = r.hover_pos() {
            let pos = pos - r.rect.min.to_vec2();
            if pages.iter().any(|at| at.contains(pos)) {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
            }
        }
    }

    /// Ctrl+C copies the selection; using anything else ends it, so Ctrl+C is the note's again.
    fn keys(&mut self, ui: &egui::Ui, view: Rect) {
        let ctx = ui.ctx();
        if self.selection.is_none_or(|(a, b)| a == b) {
            return;
        }
        let modal = ctx.memory(|m| m.top_modal_layer().is_some());
        let left = ctx.input(|i| {
            let outside = i.pointer.any_pressed()
                && i.pointer.interact_pos().is_some_and(|p| !view.contains(p));
            let typed = i.events.iter().any(|e| {
                use egui::Event as E;
                matches!(e, E::Text(_) | E::Paste(_) | E::Cut)
                    || matches!(e, E::Key { key, pressed: true, .. } if matches!(
                        key,
                        Key::ArrowLeft | Key::ArrowRight | Key::ArrowUp | Key::ArrowDown
                            | Key::Home | Key::End | Key::A | Key::Escape | Key::Backspace
                    ))
            });
            outside || typed
        });
        if modal || left {
            self.selection = None;
            self.copy = false;
            return;
        }
        // taken before the note sees it
        self.copy |= ctx.input_mut(|i| {
            let n = i.events.len();
            i.events.retain(|e| !matches!(e, egui::Event::Copy));
            i.events.len() < n
        });
        if self.copy && self.selected_pages().all(|p| self.texts.contains_key(&p)) {
            self.copy = false;
            let parts = self
                .selected_pages()
                .map(|p| pdf::text_of(&self.texts[&p], self.selected(p)));
            ctx.copy_text(parts.collect::<Vec<_>>().join("\n"));
        }
    }

    /// Draw the bar and the pages. `pinch`: the touchpad's zoom this frame (`gestures`).
    pub(crate) fn show(&mut self, ui: &mut egui::Ui, p: &Palette, pinch: f32) {
        self.events(ui.ctx());
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        ui.spacing_mut().scroll.fade.strength = 0.0; // looks like dirt on white pages
        egui::Panel::top("pdf-bar")
            .exact_size(36.0)
            .frame(
                egui::Frame::new()
                    .fill(p.bg)
                    .inner_margin(Margin::symmetric(8, 0)),
            )
            .show(ui, |ui| {
                ui.horizontal_centered(|ui| self.bar(ui, p));
            });
        let sizes = match &self.sizes {
            Some(Ok(s)) => s.clone(),
            other => {
                if let Some(Err(e)) = other {
                    let text = RichText::new(e).color(p.muted);
                    ui.centered_and_justified(|ui| ui.label(text));
                    return;
                }
                let middle = ui.available_rect_before_wrap().center();
                spinner(ui, middle - vec2(0.0, 24.0), p.link);
                ui.painter().text(
                    middle + vec2(0.0, 16.0),
                    Align2::CENTER_CENTER,
                    "Opening…",
                    FontId::proportional(14.0),
                    p.muted,
                );
                return;
            }
        };
        let view = ui.available_rect_before_wrap();
        // the point that stays put on a zoom: under the fingers / pointer, else the middle
        let mut anchor = view.size() / 2.0;
        if let Some(pos) = ui.ctx().pointer_hover_pos().filter(|p| view.contains(*p)) {
            if crate::gestures::listening() {
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(100));
            }
            let k = ui.input(|i| i.zoom_delta()) * pinch;
            if k != 1.0 {
                self.zoom = (self.zoom * k).clamp(0.25, 8.0);
                anchor = ui.input(|i| i.multi_touch()).map_or(pos, |t| t.center_pos) - view.min;
            }
        }
        self.keys(ui, view);
        let widest = sizes.iter().fold(1.0_f32, |w, s| w.max(s.x));
        let fit = ((view.width() - 2.0 * GAP) / widest).max(0.01);
        let scale = fit * self.zoom;
        let height: f32 = GAP + sizes.iter().map(|s| s.y * scale + GAP).sum::<f32>();
        let content = vec2((widest * scale + 2.0 * GAP).max(view.width()), height);

        let mut area = egui::ScrollArea::both().auto_shrink(false);
        if self.fresh || self.scale != scale {
            // zoomed, resized or another PDF: keep the anchor where it was
            let k = if self.scale > 0.0 {
                scale / self.scale
            } else {
                1.0
            };
            let to = (self.offset + anchor) * k - anchor;
            area = area.scroll_offset(to.max(Vec2::ZERO));
        }
        self.scale = scale;
        self.fresh = false;

        let (ppp, max_side) = ui.input(|i| (i.pixels_per_point(), i.max_texture_side as f32));
        let mut wanted = None;
        let mut skipped = None;
        let out = area.show_viewport(ui, |ui, shown| {
            let (rect, resp) = ui.allocate_exact_size(content, egui::Sense::click_and_drag());
            let mut y = GAP;
            let places = sizes.iter().map(|s| {
                let size = *s * scale;
                let at = Rect::from_min_size(pos2((content.x - size.x) / 2.0, y), size);
                y += size.y + GAP;
                at
            });
            let places: Vec<Rect> = places.collect();
            self.mouse(ui, &resp, &places, scale);
            let chosen = self.selected_pages();
            for (i, (s, at)) in sizes.iter().zip(places).enumerate() {
                let known = self.texts.contains_key(&i);
                // a page scrolled over too fast while selecting
                if chosen.contains(&i) && !known {
                    skipped = Some(i);
                }
                // pages more than a screen away are dropped and drawn again when they come back
                if !at.intersects(shown.expand(shown.height())) {
                    self.pages.remove(&i);
                    if !chosen.contains(&i) {
                        self.texts.remove(&i);
                    }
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
                    // in the middle of the part in view
                    None => spinner(ui, r.intersect(view).center(), Color32::GRAY),
                }
                if let Some(t) = self.texts.get(&i) {
                    for l in pdf::lines_of(t, self.selected(i)) {
                        let l = Rect::from_min_max(l.min * scale, l.max * scale);
                        ui.painter().rect_filled(
                            l.translate(r.min.to_vec2()),
                            0.0,
                            Color32::from_rgba_unmultiplied(60, 130, 240, 90),
                        );
                    }
                }
                let px = (scale * ppp)
                    .min(max_side / s.x.max(s.y))
                    .min((MAX_PIXELS / (s.x * s.y)).sqrt());
                let sharp = self
                    .pages
                    .get(&i)
                    .is_some_and(|(have, _)| (have / px - 1.0).abs() < 0.01);
                if !sharp {
                    wanted.get_or_insert(Job {
                        page: i,
                        scale: px,
                        text: !known,
                    });
                }
            }
        });
        // only its text matters: drawn as small as it gets
        let wanted = wanted.or(skipped.map(|page| Job {
            page,
            scale: 1.0 / sizes[page].min_elem(),
            text: true,
        }));
        self.offset = out.state.clamped_offset();
        // one at a time, so a quick scroll doesn't queue pages that are gone by then
        if let (false, Some(job)) = (self.waiting, wanted) {
            self.waiting = self.doc.tx.send(job).is_ok();
        }
    }

    /// Name, page number and zoom.
    fn bar(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let name = self
            .path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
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
    }
}

/// A turning circle around `at`, while something is being made.
fn spinner(ui: &egui::Ui, at: egui::Pos2, color: Color32) {
    let rect = Rect::from_center_size(at, Vec2::splat(32.0));
    egui::Spinner::new().color(color).paint_at(ui, rect);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alt_numbers_follow_the_side_in_use() {
        use egui::{Event as E, Modifiers as M};
        let root = std::env::temp_dir().join(format!("notefy-altnum-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let mut app = Notefy::with_vault(root.clone());
        let ctx = egui::Context::default();
        crate::theme::install_fonts(&ctx);
        app.new_tab();
        for n in ["a.pdf", "b.pdf"] {
            app.open_pdf(&ctx, root.join(n));
        }
        let run = |app: &mut Notefy, events: Vec<E>| {
            let size = vec2(1400.0, 900.0);
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, size)),
                events,
                ..Default::default()
            };
            let mut left = vec![];
            let mut out = ctx.run_ui(input, |ui| {
                app.shortcuts(ui.ctx());
                left = ui.input(|i| i.events.clone());
                app.pdf_pane(ui);
            });
            out.textures_delta.clear(); // egui panics on unhandled ones
            left
        };
        let alt = |key, digit: &str| {
            let key = E::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: M::ALT,
            };
            vec![key, E::Text(digit.into())]
        };
        let press = |x| {
            let pos = pos2(x, 400.0);
            let pressed = true;
            let button = egui::PointerButton::Primary;
            let modifiers = M::NONE;
            vec![
                E::PointerMoved(pos),
                E::PointerButton {
                    pos,
                    button,
                    pressed,
                    modifiers,
                },
            ]
        };
        run(&mut app, vec![]);
        assert_eq!((app.active, app.pdf_at), (1, 1));
        // a PDF was just opened; the digit must not reach the note
        let left = run(&mut app, alt(Key::Num1, "1"));
        assert_eq!((app.active, app.pdf_at), (1, 0));
        assert!(!left.iter().any(|e| matches!(e, E::Text(_))));
        run(&mut app, alt(Key::Num9, "9")); // no such tab
        assert_eq!((app.active, app.pdf_at), (1, 0));
        // click in the note
        run(&mut app, press(100.0));
        run(&mut app, alt(Key::Num1, "1"));
        assert_eq!((app.active, app.pdf_at), (0, 0));
        // click in the PDF
        run(&mut app, press(1300.0));
        run(&mut app, alt(Key::Num2, "2"));
        assert_eq!((app.active, app.pdf_at), (0, 1));
        // writing
        run(&mut app, vec![E::Text("x".into())]);
        run(&mut app, alt(Key::Num2, "2"));
        assert_eq!((app.active, app.pdf_at), (1, 1));
        // the mouse still rests on the PDF; moving it there is enough to mean it
        run(&mut app, vec![E::PointerMoved(pos2(1310.0, 400.0))]);
        run(&mut app, alt(Key::Num1, "1"));
        assert_eq!((app.active, app.pdf_at), (1, 0));
        // a digit that comes a frame late is no typing
        let late = vec![E::ModifiersChanged(M::ALT), E::Text("1".into())];
        run(&mut app, late);
        assert!(app.pdf_focus);
        run(&mut app, vec![E::PointerMoved(pos2(100.0, 400.0))]);
        run(&mut app, alt(Key::Num1, "1"));
        assert_eq!((app.active, app.pdf_at), (0, 0));
        run(&mut app, press(1300.0));
        run(&mut app, alt(Key::Num2, "2"));
        assert_eq!((app.active, app.pdf_at), (0, 1));
        run(&mut app, press(100.0));
        run(&mut app, alt(Key::Num2, "2"));
        assert_eq!((app.active, app.pdf_at), (1, 1));
        // hidden PDFs can't be meant
        run(&mut app, press(1300.0));
        app.toggle_pdfs();
        run(&mut app, vec![]);
        run(&mut app, alt(Key::Num1, "1"));
        assert_eq!((app.active, app.pdf_at), (0, 1));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn slides_open_and_shut() {
        let root = std::env::temp_dir().join(format!("notefy-slide-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let mut app = Notefy::with_vault(root.clone());
        let ctx = egui::Context::default();
        crate::theme::install_fonts(&ctx);
        let mut time = 0.0;
        // how much room the note has left, frame by frame
        let mut frames = |app: &mut Notefy| -> Vec<f32> {
            let mut out = vec![];
            for _ in 0..30 {
                time += 1.0 / 60.0;
                let size = vec2(1400.0, 900.0);
                let input = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, size)),
                    time: Some(time),
                    ..Default::default()
                };
                let mut o = ctx.run_ui(input, |ui| {
                    app.pdf_pane(ui);
                    out.push(ui.available_width());
                });
                o.textures_delta.clear(); // egui panics on unhandled ones
            }
            out
        };
        let between = |w: &[f32]| {
            let (lo, hi) = (w[0].min(w[29]) + 20.0, w[0].max(w[29]) - 20.0);
            w.iter().filter(|x| (lo..hi).contains(*x)).count()
        };
        let closed = frames(&mut app);
        assert_eq!(closed[0], closed[29]);
        app.open_pdf(&ctx, root.join("a.pdf"));
        let opening = frames(&mut app);
        assert!(
            opening[29] < closed[0] * 0.6 && between(&opening) > 4,
            "{opening:?}"
        );
        app.toggle_pdfs();
        let hiding = frames(&mut app);
        assert!(
            hiding[29] == closed[0] && between(&hiding) > 4,
            "{hiding:?}"
        );
        app.toggle_pdfs();
        frames(&mut app);
        app.close_pdf(0); // the last one: seen until it is shut
        assert!(app.pdf_leaving.is_some());
        let closing = frames(&mut app);
        assert!(
            closing[29] == closed[0] && between(&closing) > 4,
            "{closing:?}"
        );
        assert!(app.pdf_leaving.is_none());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn tabs_open_switch_close_move() {
        let root = std::env::temp_dir().join(format!("notefy-pdftabs-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("n.md"), "").unwrap();
        let mut app = Notefy::with_vault(root.clone());
        let ctx = egui::Context::default();
        let pdf = |n: &str| root.join(n);
        for n in ["a.pdf", "b.pdf", "c.pdf", "a.pdf"] {
            app.open_pdf(&ctx, pdf(n));
        }
        assert_eq!((app.pdfs.len(), app.pdf_at), (3, 0)); // a again: its tab
        let shown = |app: &Notefy| app.pdfs.get(app.pdf_at)?.path().map(PathBuf::from);
        app.switch_pdf(1);
        app.close_pdf(0); // another tab: b stays
        assert_eq!(shown(&app), Some(pdf("b.pdf")));
        app.remap_pdfs(|p| Some(p.with_extension("PDF"))); // moved
        assert_eq!(shown(&app), Some(pdf("b.PDF")));
        app.remap_pdfs(|p| (*p != pdf("b.PDF")).then(|| p.into())); // deleted
        assert_eq!(shown(&app), Some(pdf("c.PDF")));
        app.open_pdf(&ctx, pdf("d.pdf"));
        app.close_pdf(1); // the last one, shown
        assert_eq!(shown(&app), Some(pdf("c.PDF")));
        app.close_pdf(0);
        assert_eq!((shown(&app), app.pdf_at), (None, 0));
        app.open_pdf(&ctx, pdf("e.pdf"));
        assert_eq!(shown(&app), Some(pdf("e.pdf")));

        // Ctrl+P hides the pane, opening a PDF shows it again
        app.toggle_pdfs();
        assert!(app.pdf_hidden && app.pdfs.len() == 1);
        app.open_pdf(&ctx, pdf("e.pdf"));
        assert!(!app.pdf_hidden);
        app.close_pdf(0);
        app.toggle_pdfs();
        assert!(app.source.is_some());
        app.toggle_pdfs();
        assert!(app.source.is_none());
        fs::remove_dir_all(&root).unwrap();
    }
}
