//! Top of the editor pane: the browser-style tab strip and the navigation bar
//! (back/forward, breadcrumb, bookmark toggle, "more" menu with Insert/Delete).

use super::sidebar::DragItem;
use super::widgets::{ICON_BTN, TabClick, icon_button, icon_button_at, move_tab, tabs, truncated};
use super::*;
use crate::{icon, theme::*};
use eframe::egui::{self, RichText, Stroke};

impl Notefy {
    pub(crate) fn tab_strip(&mut self, ui: &mut egui::Ui) {
        let p = self.pal();
        let strip = ui.max_rect();
        let border = Stroke::new(1.0, p.border);
        ui.painter()
            .hline(strip.x_range(), strip.bottom() - 0.5, border);
        let mut x = strip.left() + 8.0;
        let cy = strip.center().y;

        if !self.sidebar_open {
            let r = egui::Rect::from_center_size(
                egui::pos2(x + ICON_BTN / 2.0, cy),
                egui::Vec2::splat(ICON_BTN),
            );
            if icon_button_at(ui, r, icon::SIDEBAR, "Show sidebar (Ctrl+\\)", false).clicked() {
                self.sidebar_open = true;
            }
            x += ICON_BTN + 8.0;
        }

        let titles: Vec<String> = self
            .tabs
            .iter()
            .map(|t| match t.view {
                Some(View::Graph) => "Graph".into(),
                Some(View::Todo) => "TO-DO".into(),
                Some(View::Companion) => "Notefy AI".into(),
                Some(View::Code) => t
                    .path
                    .as_ref()
                    .and_then(|p| p.file_name())
                    .map_or("Code".into(), |s| s.to_string_lossy().into_owned()),
                Some(View::Canvas) | None => {
                    let name = t.path.as_ref().and_then(|t| t.file_stem());
                    name.map_or("New tab".into(), |s| s.to_string_lossy().into_owned())
                }
            })
            .collect();
        let (click, x) = tabs(ui, x, &titles, self.active, "Close tab (Ctrl+W)");

        let plus = egui::Rect::from_center_size(
            egui::pos2(x + 8.0 + ICON_BTN / 2.0, cy + 3.0),
            egui::Vec2::splat(ICON_BTN),
        );
        let plus_button = icon_button_at(ui, plus, icon::ADD, "New tab (Ctrl+T)", false);
        let new_tab = plus_button.clicked();
        // a note from the file tree can be dropped on it
        if let Some(item) = plus_button.dnd_hover_payload::<DragItem>()
            && !item.0.is_dir()
        {
            ui.painter().rect_stroke(
                plus,
                4.0,
                Stroke::new(1.0, p.link),
                egui::StrokeKind::Inside,
            );
        }
        let dropped = plus_button
            .dnd_release_payload::<DragItem>()
            .filter(|item| !item.0.is_dir());

        match click {
            Some(TabClick::Close(i)) => self.close_tab(i),
            Some(TabClick::Switch(i)) => self.switch_tab(i),
            Some(TabClick::Move(from, to)) => {
                move_tab(&mut self.tabs, &mut self.active, from, to);
            }
            None if new_tab => self.new_tab(),
            None => {
                if let Some(item) = dropped {
                    self.open_new_tab(item.0.clone());
                }
            }
        }
    }

    /// Back/forward, breadcrumb of the open note, bookmark toggle and the "more" menu.
    pub(crate) fn nav_bar(&mut self, ui: &mut egui::Ui) {
        let p = self.pal();
        let tab = &self.tabs[self.active];
        let (can_back, can_fwd) = (!tab.back.is_empty(), !tab.fwd.is_empty());
        let (mut back, mut fwd, mut bookmark, mut delete) = (false, false, false, false);
        let mut read = false;
        let reading = self.reading();
        let mut pick_image = false;
        let mut share = false;
        let mut export = false;
        let mut invite = false;
        let mut math = false;
        let mut table: Option<(usize, usize)> = None;

        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            ui.add_enabled_ui(can_back, |ui| {
                back = icon_button(ui, icon::BACK, "Navigate back (Alt+←)", false).clicked();
            });
            ui.add_enabled_ui(can_fwd, |ui| {
                fwd = icon_button(ui, icon::FORWARD, "Navigate forward (Alt+→)", false).clicked();
            });
            ui.add_space(14.0);

            let Some(cur) = &self.current else { return };
            let rel = cur
                .strip_prefix(&self.vault)
                .unwrap_or(cur)
                .with_extension("");
            let mut parts: Vec<String> = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect();
            ui.spacing_mut().item_spacing.x = 6.0;
            // keep clear of the three buttons on the right: drop leading folders, then cut the name
            let room = ui.available_width() - 3.0 * ICON_BTN - 24.0;
            let width = |s: &str| truncated(ui, s, 13.5, p.text, f32::INFINITY).size().x;
            let sep = width("/") + 12.0;
            let full: f32 = parts.iter().map(|s| width(s) + sep).sum::<f32>() - sep;
            let name_w = parts.last().map_or(0.0, |s| width(s));
            let mut lead = full - name_w;
            let mut first = 0;
            while first + 1 < parts.len() && lead + name_w > room {
                lead -= width(&parts[first]) + sep;
                first += 1;
                if first == 1 {
                    lead += width("…") + sep;
                }
            }
            if first > 0 {
                parts.splice(..first, ["…".to_string()]);
            }
            for (k, part) in parts.iter().enumerate() {
                if k > 0 {
                    ui.label(
                        RichText::new("/")
                            .size(13.5)
                            .color(p.muted.gamma_multiply(0.6)),
                    );
                }
                let last = k + 1 == parts.len();
                let color = if last { p.text } else { p.muted };
                let max_w = if last { room - lead } else { f32::INFINITY };
                ui.label(truncated(ui, part, 13.5, color, max_w));
            }

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                // same 28px icon button as its neighbours, so the row lines up
                let more = icon_button(ui, icon::MORE, "More options", false);
                egui::Popup::menu(&more)
                    .align(egui::RectAlign::BOTTOM_END)
                    .show(|ui| {
                        // inserting edits the note: not in reading mode
                        ui.add_enabled_ui(!reading, |ui| {
                            if ui
                                .button(format!("{}  Insert image", icon::IMAGE))
                                .clicked()
                            {
                                pick_image = true;
                                ui.close();
                            }
                            if ui
                                .button(format!("{}  Insert math expression", icon::MATH))
                                .clicked()
                            {
                                math = true;
                                ui.close();
                            }
                            ui.menu_button(format!("{}  Insert table", icon::TABLE), |ui| {
                                if let Some(rc) = table_picker(ui, p) {
                                    table = Some(rc);
                                    ui.close();
                                }
                            });
                        });
                        ui.separator();
                        if ui.button(format!("{}  Share…", icon::SHARE)).clicked() {
                            share = true;
                            ui.close();
                        }
                        // a note, not a canvas or code file
                        let pdf = egui::Button::new(format!("{}  Export to PDF…", icon::PDF));
                        if ui.add_enabled(self.view().is_none(), pdf).clicked() {
                            export = true;
                            ui.close();
                        }
                        if self.cloud.is_none()
                            && ui
                                .button(format!("{}  Invitation code…", icon::KEY))
                                .clicked()
                        {
                            invite = true;
                            ui.close();
                        }
                        ui.separator();
                        if ui.button(format!("{}  Delete note", icon::TRASH)).clicked() {
                            delete = true;
                            ui.close();
                        }
                    });
                let marked = self.bookmarks.contains(cur);
                let tip = if marked {
                    "Remove bookmark"
                } else {
                    "Bookmark this note"
                };
                bookmark = icon_button(ui, icon::BOOKMARK, tip, marked).clicked();
                let tip = if reading {
                    "Reading mode — click to edit (Ctrl+E)"
                } else {
                    "Switch to reading mode (Ctrl+E)"
                };
                read = icon_button(ui, icon::READ, tip, reading).clicked();
            });
        });

        if back || fwd {
            self.step_history(back);
        }
        if bookmark {
            self.toggle_bookmark();
        }
        if read {
            self.toggle_reading();
        }
        if delete && let Some(cur) = self.current.clone() {
            if self.skip_delete_confirm {
                self.delete_file(&cur);
            } else {
                self.pending_delete = Some(cur);
            }
        }
        let ctx = ui.ctx().clone();
        if let Some((rows, cols)) = table {
            self.insert_at_cursor(&ctx, &table_markdown(rows, cols), true);
        }
        if pick_image {
            self.pick_image(&ctx);
        }
        if math {
            self.math_picker = Some(Default::default());
        }
        if invite {
            self.invite = Some(Default::default());
        }
        if share {
            self.open_share();
        }
        if export {
            self.open_export(&ctx);
        }
    }
}

/// Markdown table with `rows` total rows (the first is the header) and `cols` columns.
fn table_markdown(rows: usize, cols: usize) -> String {
    let line = |cell: &dyn Fn(usize) -> String| {
        let cells: Vec<String> = (1..=cols).map(cell).collect();
        format!("| {} |\n", cells.join(" | "))
    };
    let mut s = line(&|c| format!("Column {c}"));
    s += &line(&|_| "---".into());
    for _ in 1..rows.max(2) {
        s += &line(&|_| "   ".into());
    }
    s
}

/// Word-style grid: hover to choose rows × columns, click to confirm.
fn table_picker(ui: &mut egui::Ui, p: &Palette) -> Option<(usize, usize)> {
    const N: usize = 8;
    const CELL: f32 = 20.0;
    const GAP: f32 = 3.0;
    let side = N as f32 * (CELL + GAP) - GAP;
    ui.add_space(2.0);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(side, side), egui::Sense::click());
    let hover = resp.hover_pos().map(|pos| {
        let d = pos - rect.min;
        let at = |v: f32| ((v / (CELL + GAP)) as usize).min(N - 1) + 1;
        (at(d.y), at(d.x))
    });
    let painter = ui.painter();
    for r in 0..N {
        for c in 0..N {
            let min = rect.min + egui::vec2(c as f32, r as f32) * (CELL + GAP);
            let cell = egui::Rect::from_min_size(min, egui::vec2(CELL, CELL));
            let on = hover.is_some_and(|(hr, hc)| r < hr && c < hc);
            if on {
                painter.rect_filled(cell, 2.0, p.link.gamma_multiply(0.55));
            }
            let stroke = Stroke::new(1.0, if on { p.link } else { p.border });
            painter.rect_stroke(cell, 2.0, stroke, egui::StrokeKind::Inside);
        }
    }
    ui.add_space(8.0);
    let label = match hover {
        Some((r, c)) => format!("{r} × {c} table"),
        None => "Insert table".into(),
    };
    ui.label(RichText::new(label).size(13.0).color(p.muted));
    if resp.clicked() { hover } else { None }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_markdown_shape() {
        assert_eq!(
            table_markdown(3, 2),
            "| Column 1 | Column 2 |\n| --- | --- |\n|     |     |\n|     |     |\n"
        );
        // a 1-row pick still gets one body row so it renders as a table
        assert_eq!(table_markdown(1, 1).lines().count(), 3);
    }

    #[test]
    fn note_dropped_on_plus_opens_a_tab() {
        use egui::{Event as E, Modifiers, PointerButton, pos2, vec2};
        let root = std::env::temp_dir().join(format!("notefy-drop-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("dir")).unwrap();
        for n in ["a.md", "b.md"] {
            fs::write(root.join(n), "").unwrap();
        }
        let mut app = Notefy::with_vault(root.clone());
        let ctx = egui::Context::default();
        crate::theme::install_fonts(&ctx);
        let run = |app: &mut Notefy, events: Vec<E>| {
            let size = vec2(900.0, 40.0);
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                egui::Panel::top("strip")
                    .exact_size(40.0)
                    .frame(egui::Frame::NONE)
                    .show(ui, |ui| app.tab_strip(ui));
            });
            out.textures_delta.clear(); // egui panics on unhandled ones
        };
        let drop_on_plus = |app: &mut Notefy, path: PathBuf| {
            let pos = pos2(8.0 + 220.0 * app.tabs.len() as f32 + 22.0, 23.0);
            let button = |pos, pressed| E::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            run(app, vec![]);
            let start = pos2(800.0, 20.0);
            run(app, vec![E::PointerMoved(start), button(start, true)]);
            egui::DragAndDrop::set_payload(&ctx, DragItem(path));
            run(app, vec![E::PointerMoved(pos)]);
            run(app, vec![button(pos, false)]);
            run(app, vec![]);
        };
        drop_on_plus(&mut app, root.join("b.md"));
        assert_eq!((app.tabs.len(), app.active), (2, 1));
        assert_eq!(app.current, Some(root.join("b.md")));
        drop_on_plus(&mut app, root.join("dir")); // no note
        assert_eq!(app.tabs.len(), 2);
        drop_on_plus(&mut app, root.join("a.md")); // open already: its tab
        assert_eq!((app.tabs.len(), app.active), (2, 0));

        // tabs are dragged to another place; the open one stays open
        app.new_tab();
        app.switch_tab(0);
        let names = |app: &Notefy| -> Vec<String> {
            let name = |t: &Tab| t.path.as_ref().map(|p| p.file_stem().unwrap().to_owned());
            let name = |t| name(t).map_or("".into(), |n| n.to_string_lossy().into_owned());
            app.tabs.iter().map(name).collect()
        };
        let drag = |app: &mut Notefy, from: f32, to: f32| {
            let at = |x| pos2(x, 23.0);
            let button = |x, pressed| E::PointerButton {
                pos: at(x),
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            run(app, vec![E::PointerMoved(at(from))]);
            run(app, vec![button(from, true)]);
            run(app, vec![E::PointerMoved(at((from + to) / 2.0))]);
            run(app, vec![E::PointerMoved(at(to))]);
            run(app, vec![button(to, false)]);
        };
        assert_eq!(names(&app), ["a", "", "b"]);
        drag(&mut app, 500.0, 300.0); // the third to the second place
        assert_eq!(
            (names(&app), app.active),
            (Vec::from(["a", "b", ""].map(String::from)), 0)
        );
        drag(&mut app, 50.0, 880.0); // the first past the end
        assert_eq!(
            (names(&app), app.active),
            (Vec::from(["b", "", "a"].map(String::from)), 2)
        );
        drag(&mut app, 50.0, 300.0);
        assert_eq!(
            (names(&app), app.active),
            (Vec::from(["", "b", "a"].map(String::from)), 2)
        );
        drag(&mut app, 500.0, 520.0); // within its place
        assert_eq!(
            (names(&app), app.active),
            (Vec::from(["", "b", "a"].map(String::from)), 2)
        );
        assert_eq!(app.current, Some(root.join("a.md")));
        fs::remove_dir_all(&root).unwrap();
    }
}
