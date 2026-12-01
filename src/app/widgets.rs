//! Small shared widgets: Obsidian-style icon buttons and truncated labels.

use super::sidebar::drag_text;
use crate::icon;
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

/// Widest a tab gets; tabs shrink (down to `TAB_MIN`) when many are open.
const TAB_MAX: f32 = 220.0;
// shortcut: ~10 tabs fit a 400px pane, past that they run off the edge; scroll the strip if that bites
const TAB_MIN: f32 = 32.0;
/// Narrower than this, only the active tab has room for a close button.
const TAB_CLOSE_MIN: f32 = 60.0;

pub(crate) enum TabClick {
    Switch(usize),
    Close(usize),
    /// Dragged from its place to another (`move_tab`).
    Move(usize, usize),
}

/// Move a tab; `active` stays on the one it is.
pub(crate) fn move_tab<T>(tabs: &mut Vec<T>, active: &mut usize, from: usize, to: usize) {
    let tab = tabs.remove(from);
    tabs.insert(to, tab);
    if *active == from {
        *active = to;
    } else if (from + 1..=to).contains(active) {
        *active -= 1;
    } else if (to..from).contains(active) {
        *active += 1;
    }
}

/// Browser-style tabs across the `ui` from `x` on, leaving room for a button after them.
/// Returns what was clicked or dragged and where the tabs end.
pub(crate) fn tabs(
    ui: &mut egui::Ui,
    mut x: f32,
    titles: &[String],
    active_tab: usize,
    close_tip: &str,
) -> (Option<TabClick>, f32) {
    let p = &DARK;
    let strip = ui.max_rect();
    let border = egui::Stroke::new(1.0, p.border);
    let n = titles.len();
    let room = strip.right() - x - ICON_BTN - 16.0;
    let tab_w = (room / n as f32).clamp(TAB_MIN, TAB_MAX);
    let start = x;
    let (mut click, mut drag) = (None, None);
    for (i, title) in titles.iter().enumerate() {
        let r = egui::Rect::from_min_max(
            egui::pos2(x, strip.top() + 6.0),
            egui::pos2(x + tab_w, strip.bottom()),
        );
        x += tab_w;
        let resp = ui
            .allocate_rect(r, egui::Sense::click_and_drag())
            .on_hover_text(title);
        let left = egui::PointerButton::Primary;
        if (resp.dragged_by(left) || resp.drag_stopped_by(left))
            && let Some(pos) = resp.interact_pointer_pos()
        {
            let to = (((pos.x - start) / tab_w).max(0.0) as usize).min(n - 1);
            drag = Some((i, to));
            if resp.drag_stopped() && to != i {
                click = Some(TabClick::Move(i, to));
            }
        }
        let active = i == active_tab;
        let painter = ui.painter();
        if active {
            let round = egui::CornerRadius {
                nw: 8,
                ne: 8,
                sw: 0,
                se: 0,
            };
            painter.rect_filled(r, round, p.bg);
            painter.rect_stroke(r, round, border, egui::StrokeKind::Inside);
            // open bottom edge: the active tab flows into the page below
            painter.hline(
                r.left() + 1.0..=r.right() - 1.0,
                r.bottom() - 0.5,
                egui::Stroke::new(1.0, p.bg),
            );
        } else {
            if resp.hovered() {
                painter.rect_filled(r.shrink2(egui::vec2(3.0, 4.0)), 6.0, p.surface);
            }
            // thin divider between two inactive tabs
            if i + 1 < n && i + 1 != active_tab {
                let y = r.center().y;
                painter.vline(r.right(), y - 8.0..=y + 8.0, border);
            }
        }

        let color = if active { p.text } else { p.muted };
        let has_close = active || tab_w >= TAB_CLOSE_MIN;
        let galley = truncated(
            ui,
            title,
            13.5,
            color,
            tab_w - if has_close { 44.0 } else { 16.0 },
        );
        let pos = egui::pos2(r.left() + 12.0, r.center().y - galley.size().y / 2.0);
        ui.painter().galley(pos, galley, color);

        let xr = egui::Rect::from_center_size(
            egui::pos2(r.right() - 18.0, r.center().y),
            egui::Vec2::splat(20.0),
        );
        let mut x_clicked = false;
        if has_close {
            let xb = ui.allocate_rect(xr, egui::Sense::click());
            if active || resp.hovered() || xb.hovered() {
                if xb.hovered() {
                    ui.painter().rect_filled(xr, 4.0, p.surface);
                }
                ui.painter().text(
                    xr.center(),
                    egui::Align2::CENTER_CENTER,
                    icon::CLOSE,
                    egui::FontId::proportional(13.0),
                    if xb.hovered() { p.text } else { p.muted },
                );
            }
            x_clicked = xb.on_hover_text(close_tip).clicked();
        }
        if x_clicked || resp.middle_clicked() {
            click = Some(TabClick::Close(i));
        } else if resp.clicked() {
            click = Some(TabClick::Switch(i));
        }
    }
    if let Some((from, to)) = drag {
        drag_text(ui, p, &titles[from]);
        if from != to {
            // where it will be put
            let edge = start + tab_w * (to + usize::from(to > from)) as f32;
            let line = egui::Stroke::new(2.0, p.link);
            let y = strip.top() + 6.0..=strip.bottom();
            ui.painter().vline(edge, y, line);
        }
    }
    (click, x)
}
