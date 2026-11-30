//! Small shared widgets: Obsidian-style icon buttons and truncated labels.

use crate::theme::DARK;
use eframe::egui::{
    self, Color32, FontId, Galley,
    text::{LayoutJob, TextFormat, TextWrapping},
};
use std::{ops::Range, sync::Arc};

/// Size of a toolbar icon button.
pub(crate) const ICON_BTN: f32 = 28.0;

/// Square icon button placed in the layout. `on` = highlighted (current view / toggled on).
pub(crate) fn icon_button(ui: &mut egui::Ui, icon: &str, tip: &str, on: bool) -> egui::Response {
    let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(ICON_BTN), egui::Sense::hover());
    icon_button_at(ui, rect, icon, tip, on)
}

/// Icon button at a fixed rect. Dimmed and inert when the `ui` is disabled.
pub(crate) fn icon_button_at(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    icon: &str,
    tip: &str,
    on: bool,
) -> egui::Response {
    let p = &DARK;
    let resp = ui.allocate_rect(rect, egui::Sense::click());
    let enabled = ui.is_enabled();
    let hot = enabled && (on || resp.hovered());
    if hot {
        ui.painter().rect_filled(rect, 4.0, p.surface);
    }
    let color = if !enabled {
        p.muted.gamma_multiply(0.35)
    } else if hot {
        p.text
    } else {
        p.muted
    };
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        icon,
        FontId::proportional(16.0),
        color,
    );
    resp.on_hover_text(tip)
}

/// Single-line text cut off with "…" when wider than `max_w`.
pub(crate) fn truncated(
    ui: &egui::Ui,
    text: &str,
    size: f32,
    color: Color32,
    max_w: f32,
) -> Arc<Galley> {
    let mut job = LayoutJob::simple_singleline(text.into(), FontId::proportional(size), color);
    job.wrap = TextWrapping::truncate_at_width(max_w.max(1.0));
    ui.fonts_mut(|f| f.layout_job(job))
}

/// Note name on the left of `resp`'s row from `x`, its folder right-aligned at `right`.
/// Both are cut with "…" rather than overlap; a long folder never takes over a third of the room.
pub(crate) fn note_row_text(
    ui: &egui::Ui,
    resp: &egui::Response,
    x: std::ops::Range<f32>,
    (name, folder): (&str, &str),
    (size, color): (f32, Color32),
    selected: bool,
) {
    const GAP: f32 = 12.0;
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, selected, name));
    let muted = DARK.muted;
    let room = x.end - x.start;
    let cy = resp.rect.center().y;
    let folder_size = size - 3.0;
    let want = truncated(ui, folder, folder_size, muted, f32::INFINITY)
        .size()
        .x;
    let keep = if folder.is_empty() {
        0.0
    } else {
        want.min(room * 0.33) + GAP
    };
    let g = truncated(ui, name, size, color, room - keep);
    let name_w = g.size().x;
    let pos = egui::pos2(x.start, cy - g.size().y / 2.0);
    ui.painter().galley(pos, g, color);
    if !folder.is_empty() {
        let g = truncated(ui, folder, folder_size, muted, room - name_w - GAP);
        let pos = egui::pos2(x.end - g.size().x, cy - g.size().y / 2.0);
        ui.painter().galley(pos, g, muted);
    }
}

/// One line of a note in `row` between `x`, with the `hit` bytes highlighted; cut with "…".
pub(crate) fn snippet_text(
    ui: &egui::Ui,
    row: egui::Rect,
    x: Range<f32>,
    line: &str,
    hit: &Range<usize>,
) {
    let p = &DARK;
    let plain = TextFormat::simple(FontId::proportional(12.0), p.muted);
    let marked = TextFormat {
        color: p.text,
        background: p.link.gamma_multiply(0.4),
        ..plain.clone()
    };
    let mut job = LayoutJob::default();
    job.append(&line[..hit.start], 0.0, plain.clone());
    job.append(&line[hit.clone()], 0.0, marked);
    job.append(&line[hit.end..], 0.0, plain);
    job.wrap = TextWrapping::truncate_at_width((x.end - x.start).max(1.0));
    let g = ui.fonts_mut(|f| f.layout_job(job));
    ui.painter()
        .galley(egui::pos2(x.start, row.top()), g, p.muted);
}

/// `want` px wide, or less when the window is too narrow for a popup that wide plus its margins.
pub(crate) fn fit_width(ctx: &egui::Context, want: f32) -> f32 {
    want.min(ctx.content_rect().width() - 64.0).max(1.0)
}
