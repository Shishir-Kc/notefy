//! Left panel: view switcher (files / search / bookmarks), file-tree toolbar, the vault
//! file tree with drag-and-drop moves, the bookmarks list and the vault switcher.

use super::widgets::{ICON_BTN, icon_button, truncated};
use super::*;
use crate::{icon, theme::*, vault::*};
use eframe::egui::{self, Color32, FontId, Margin, RichText, Stroke};
use std::{collections::HashSet, path::PathBuf};

/// Tree geometry: row height, indent per level, chevron centre and text start
/// (both measured from the row's left edge + level indent).
const ROW_H: f32 = 27.0;
const INDENT: f32 = 17.0;
const CHEVRON_X: f32 = 10.0;
const TEXT_X: f32 = 22.0;

impl Notefy {
    pub(crate) fn sidebar(&mut self, ui: &mut egui::Ui) {
        let p = self.pal();
        let full = ui.max_rect();
        ui.spacing_mut().item_spacing = egui::vec2(4.0, 0.0);

        // top row lines up with the tab strip (40px, border below)
        ui.allocate_ui_with_layout(
            egui::vec2(full.width(), 40.0),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.add_space(6.0);
                if icon_button(ui, icon::FILES, "Files", self.side_view == SideView::Files)
                    .clicked()
                {
                    self.side_view = SideView::Files;
                }
                if icon_button(ui, icon::SEARCH, "Search (Ctrl+Space)", self.search.open).clicked()
                {
                    self.toggle_search();
                }
                let on = self.side_view == SideView::Bookmarks;
                if icon_button(ui, icon::BOOKMARK, "Bookmarks", on).clicked() {
                    self.side_view = SideView::Bookmarks;
                }
                let on = self.side_view == SideView::Canvas;
                if icon_button(ui, icon::CANVAS, "Canvas: your drawings", on).clicked() {
                    self.side_view = SideView::Canvas;
                }
                let on = self.source.is_some();
                if icon_button(ui, icon::PDF, "Source: your PDFs", on).clicked() {
                    self.open_source();
                }
                let tip = match self.reviews.len() {
                    0 => "Downloads: notes shared with you, reviews".into(),
                    n => format!("Downloads ({n} to review)"),
                };
                let on = self.downloads.is_some() || !self.reviews.is_empty();
                if icon_button(ui, icon::DOWNLOAD, &tip, on).clicked() {
                    self.open_downloads();
                }
                if icon_button(ui, icon::HELP, "Help", self.help.is_some()).clicked() {
                    self.help = Some(0);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_space(6.0);
                    if icon_button(ui, icon::SIDEBAR, "Hide sidebar (Ctrl+\\)", false).clicked() {
                        self.sidebar_open = false;
                    }
                });
            },
        );
        ui.painter().hline(
            full.x_range(),
            full.top() + 39.5,
            Stroke::new(1.0, p.border),
        );

        // vault switcher pinned to the bottom
        egui::Panel::bottom("vault-row")
            .exact_size(40.0)
            .frame(
                egui::Frame::new()
                    .fill(p.panel)
                    .inner_margin(Margin::symmetric(8, 0)),
            )
            .show(ui, |ui| self.vault_row(ui));

        match self.side_view {
            SideView::Files => self.files_view(ui),
            SideView::Bookmarks => self.bookmarks_view(ui),
            SideView::Canvas => self.canvas_list(ui),
        }
    }

    fn vault_row(&mut self, ui: &mut egui::Ui) {
        let p = self.pal();
        ui.horizontal_centered(|ui| {
            let name = self
                .vault
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| self.vault.display().to_string());
            let label = RichText::new(format!("{}  {name}", icon::VAULT))
                .size(13.5)
                .color(p.text);
            let tip = format!(
                "{}\nClick to open another folder (Ctrl+O)",
                self.vault.display()
            );
            // version first, so a long vault name gives way to it
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if icon_button(ui, icon::GEAR, "Settings", self.settings_open).clicked() {
                    self.settings_open = true;
                }
                let version = concat!("v", env!("CARGO_PKG_VERSION"));
                ui.label(RichText::new(version).size(11.0).color(p.muted));
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    if ui
                        .add(egui::Button::new(label).frame(false).truncate())
                        .on_hover_text(tip)
                        .clicked()
                    {
                        self.pick_vault(ui.ctx());
                    }
                });
            });
        });
    }

    fn files_view(&mut self, ui: &mut egui::Ui) {
        let p = self.pal();
        // Vault | Chat history, while Notefy AI's tab is open
        let ai = self.view() == Some(View::Companion);
        let w = ui.available_width() - 16.0;
        if ai {
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.add_space(8.0);
                ui.spacing_mut().item_spacing.x = 4.0;
                for (label, chats) in [("Vault", false), ("Chat history", true)] {
                    let on = self.side_chats == chats;
                    let text =
                        RichText::new(label)
                            .size(13.0)
                            .color(if on { p.text } else { p.muted });
                    let b = egui::Button::new(text)
                        .fill(if on { p.surface } else { Color32::TRANSPARENT })
                        .stroke(Stroke::NONE)
                        .corner_radius(6.0)
                        .min_size(egui::vec2((w - 4.0) / 2.0, 28.0));
                    if ui.add(b).clicked() {
                        self.side_chats = chats;
                    }
                }
            });
        }
        if ai && self.side_chats {
            ui.add_space(4.0);
            self.companion_history(ui);
            return;
        }
        // toolbar, centred like Obsidian's
        let w = ui.available_width();
        ui.allocate_ui_with_layout(
            egui::vec2(w, 40.0),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                let icons = if self.beta { 8.0 } else { 7.0 };
                ui.add_space(((w - icons * ICON_BTN - (icons - 1.0) * 4.0) / 2.0).max(0.0));
                if icon_button(ui, icon::NEW_NOTE, "New note (Ctrl+N)", false).clicked() {
                    self.new_note();
                }
                if icon_button(ui, icon::NEW_FOLDER, "New folder", false).clicked() {
                    self.new_folder = Some(String::new());
                }
                let tip = if self.sort_desc {
                    "Sorted Z → A (click for A → Z)"
                } else {
                    "Sorted A → Z (click for Z → A)"
                };
                if icon_button(ui, icon::SORT, tip, self.sort_desc).clicked() {
                    self.sort_desc = !self.sort_desc;
                }
                let graph = self.view() == Some(View::Graph);
                if icon_button(ui, icon::GRAPH, "Graph view: linked notes", graph).clicked() {
                    self.open_view(View::Graph);
                }
                if icon_button(ui, icon::CANVAS, "Canvas: your drawings", false).clicked() {
                    self.side_view = SideView::Canvas;
                }
                let todo = self.view() == Some(View::Todo);
                if icon_button(ui, icon::TODO, "TO-DO: your tasks", todo).clicked() {
                    self.open_view(View::Todo);
                }
                let ai = self.view() == Some(View::Companion);
                if self.beta && icon_button(ui, icon::AI, "Notefy AI", ai).clicked() {
                    self.open_view(View::Companion);
                }
                let any_open = !self.expanded.is_empty();
                let (ic, tip) = if any_open {
                    (icon::COLLAPSE_ALL, "Collapse all")
                } else {
                    (icon::EXPAND_ALL, "Expand all")
                };
                if icon_button(ui, ic, tip, false).clicked() {
                    if any_open {
                        self.expanded.clear();
                    } else {
                        collect_dirs(&self.tree, &mut self.expanded);
                    }
                }
            },
        );

        let mut to_open: Option<(PathBuf, bool)> = None;
        let mut move_req: Option<(PathBuf, PathBuf)> = None;
        let mut delete_req: Option<PathBuf> = None;
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                egui::Frame::new()
                    .inner_margin(Margin::symmetric(8, 2))
                    .show(ui, |ui| {
                        let root = &self.tree;
                        if root.dirs.is_empty() && root.files.is_empty() {
                            ui.label(RichText::new("No notes here yet").color(p.muted));
                        }
                        let mut tc = TreeCtx {
                            current: self.current.as_ref(),
                            expanded: &mut self.expanded,
                            to_open: &mut to_open,
                            move_req: &mut move_req,
                            delete_req: &mut delete_req,
                            sort_desc: self.sort_desc,
                            p,
                        };
                        render_tree(ui, root, &mut tc, 0);

                        // empty space below the tree = drop into the vault root
                        let (rect, resp) = ui.allocate_exact_size(
                            egui::vec2(ui.available_width(), ui.available_height().max(40.0)),
                            egui::Sense::hover(),
                        );
                        if resp.dnd_hover_payload::<DragItem>().is_some() {
                            ui.painter().rect_stroke(
                                rect.shrink(2.0),
                                4.0,
                                Stroke::new(1.0, p.link),
                                egui::StrokeKind::Inside,
                            );
                        }
                        if let Some(item) = resp.dnd_release_payload::<DragItem>() {
                            move_req = Some((item.0.clone(), root.path.clone()));
                        }
                    });
            });
        match to_open {
            Some((path, true)) => self.open_new_tab(path),
            Some((path, false)) => self.open(path),
            None => {}
        }
        if let Some((src, dest)) = move_req {
            self.move_item(&src, &dest);
        }
        if let Some(path) = delete_req {
            if self.skip_delete_confirm {
                self.delete_file(&path);
            } else {
                self.pending_delete = Some(path);
            }
        }
        drag_label(ui, p);
    }

    fn bookmarks_view(&mut self, ui: &mut egui::Ui) {
        ui.add_space(8.0);
        let marks: Vec<PathBuf> = self
            .bookmarks
            .iter()
            .filter(|b| b.exists())
            .cloned()
            .collect();
        let empty = "No bookmarks yet. Use the bookmark icon above a note.";
        let remove = Some((icon::CLOSE, "Remove bookmark"));
        match self.path_list(ui, &marks, icon::BOOKMARK, empty, remove) {
            Some((path, true)) => {
                self.bookmarks.retain(|b| b != &path);
                save_paths("bookmarks", &self.bookmarks);
            }
            Some((path, false)) => self.open(path),
            None => {}
        }
    }

    /// The canvases, each opening in a tab of its own, and a button for a new one.
    fn canvas_list(&mut self, ui: &mut egui::Ui) {
        let w = ui.available_width();
        ui.allocate_ui_with_layout(
            egui::vec2(w, 40.0),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.add_space(((w - ICON_BTN) / 2.0).max(0.0));
                if icon_button(ui, icon::ADD, "New canvas", false).clicked() {
                    self.new_canvas();
                }
            },
        );
        let canvases = self.canvases.clone();
        let empty = "No canvases yet. Make one with +, link it in a note with [[Name.canvas]].";
        if let Some((path, _)) = self.path_list(ui, &canvases, icon::CANVAS, empty, None) {
            self.open(path);
        }
    }

    /// Rows of files with an icon (`empty` when there are none). Returns the clicked one, and
    /// whether its `remove` button (icon, tip) was what was clicked.
    fn path_list(
        &self,
        ui: &mut egui::Ui,
        paths: &[PathBuf],
        ic: &str,
        empty: &str,
        remove_button: Option<(&str, &str)>,
    ) -> Option<(PathBuf, bool)> {
        let p = self.pal();
        if paths.is_empty() {
            egui::Frame::new()
                .inner_margin(Margin::symmetric(16, 8))
                .show(ui, |ui| {
                    ui.label(RichText::new(empty).size(13.0).color(p.muted));
                });
            return None;
        }
        let (mut to_open, mut remove) = (None, None);
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                egui::Frame::new()
                    .inner_margin(Margin::symmetric(8, 2))
                    .show(ui, |ui| {
                        for path in paths {
                            let (rect, resp) = ui.allocate_exact_size(
                                egui::vec2(ui.available_width(), ROW_H),
                                egui::Sense::click(),
                            );
                            let selected = self.current.as_ref() == Some(path);
                            if selected || resp.hovered() {
                                ui.painter().rect_filled(
                                    rect.shrink2(egui::vec2(0.0, 1.0)),
                                    4.0,
                                    p.surface,
                                );
                            }
                            let cy = rect.center().y;
                            ui.painter().text(
                                egui::pos2(rect.left() + CHEVRON_X, cy),
                                egui::Align2::CENTER_CENTER,
                                ic,
                                FontId::proportional(13.0),
                                p.muted,
                            );
                            let name = path.file_stem().unwrap_or_default().to_string_lossy();
                            let g =
                                truncated(ui, &name, 14.0, p.text, rect.width() - TEXT_X - 30.0);
                            ui.painter().galley(
                                egui::pos2(rect.left() + TEXT_X, cy - g.size().y / 2.0),
                                g,
                                p.text,
                            );
                            if resp.contains_pointer()
                                && let Some((ic, tip)) = remove_button
                                && row_button(ui, rect, ic, tip, ("remove", path))
                            {
                                remove = Some(path.clone());
                            } else if resp.clicked() {
                                to_open = Some(path.clone());
                            }
                        }
                    });
            });
        remove.map(|p| (p, true)).or(to_open.map(|p| (p, false)))
    }
}

/// Drag-and-drop payload: the file or folder being dragged.
pub(super) struct DragItem(pub(super) PathBuf);

struct TreeCtx<'a> {
    current: Option<&'a PathBuf>,
    expanded: &'a mut HashSet<PathBuf>,
    /// (note, open in a new tab?)
    to_open: &'a mut Option<(PathBuf, bool)>,
    /// (source, destination folder)
    move_req: &'a mut Option<(PathBuf, PathBuf)>,
    delete_req: &'a mut Option<PathBuf>,
    sort_desc: bool,
    /// Scroll the open note's row into view.
    p: &'a Palette,
}

/// Every folder in the tree (for "expand all").
fn collect_dirs(dir: &Dir, out: &mut HashSet<PathBuf>) {
    for d in &dir.dirs {
        out.insert(d.path.clone());
        collect_dirs(d, out);
    }
}

/// Draw `dir`'s children: folders (with chevrons) first, then notes, each level indented
/// with a vertical guide line under the parent's chevron.
fn render_tree(ui: &mut egui::Ui, dir: &Dir, tc: &mut TreeCtx, depth: usize) {
    let p = tc.p;
    let mut items: Vec<(&PathBuf, String, Option<&Dir>)> = dir
        .dirs
        .iter()
        .map(|d| (&d.path, d.name.clone(), Some(d)))
        .collect();
    let mut files: Vec<(&PathBuf, String, Option<&Dir>)> = dir
        .files
        .iter()
        .map(|f| {
            (
                f,
                f.file_stem()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned(),
                None,
            )
        })
        .collect();
    if tc.sort_desc {
        items.reverse();
        files.reverse();
    }
    items.extend(files);

    for (path, label, sub) in items {
        let is_dir = sub.is_some();
        let open = is_dir && tc.expanded.contains(path);
        let selected = !is_dir && tc.current == Some(path);

        let (rect, resp) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), ROW_H),
            egui::Sense::click_and_drag(),
        );
        resp.dnd_set_drag_payload(DragItem(path.clone()));
        // dropping on a folder moves into it; dropping on a note moves next to it
        let drop_dir = if is_dir {
            path.clone()
        } else {
            dir.path.clone()
        };
        let drop_hover = resp.dnd_hover_payload::<DragItem>().is_some();
        if let Some(item) = resp.dnd_release_payload::<DragItem>() {
            *tc.move_req = Some((item.0.clone(), drop_dir));
        }

        let painter = ui.painter();
        let row = rect.shrink2(egui::vec2(0.0, 1.0));
        if drop_hover {
            painter.rect_filled(row, 4.0, p.surface);
            painter.rect_stroke(row, 4.0, Stroke::new(1.0, p.link), egui::StrokeKind::Inside);
        } else if selected {
            painter.rect_filled(row, 4.0, p.surface);
        } else if resp.hovered() {
            painter.rect_filled(row, 4.0, p.surface.gamma_multiply(0.6));
        }
        for k in 0..depth {
            let x = rect.left() + k as f32 * INDENT + CHEVRON_X;
            painter.vline(x, rect.y_range(), Stroke::new(1.0, p.border));
        }
        let x0 = rect.left() + depth as f32 * INDENT;
        let cy = rect.center().y;
        if is_dir {
            painter.text(
                egui::pos2(x0 + CHEVRON_X, cy),
                egui::Align2::CENTER_CENTER,
                if open {
                    icon::CHEVRON_DOWN
                } else {
                    icon::CHEVRON
                },
                FontId::proportional(13.0),
                p.muted,
            );
        }
        let color = if selected || resp.hovered() {
            p.text
        } else {
            p.text.gamma_multiply(0.82)
        };
        let g = truncated(ui, &label, 14.0, color, rect.right() - x0 - TEXT_X - 26.0);
        ui.painter()
            .galley(egui::pos2(x0 + TEXT_X, cy - g.size().y / 2.0), g, color);

        let trashed = !is_dir
            && resp.contains_pointer()
            && row_button(ui, rect, icon::TRASH, "Delete", ("trash", path));
        if trashed {
            *tc.delete_req = Some(path.clone());
        } else if resp.clicked() || resp.middle_clicked() {
            if is_dir {
                if !tc.expanded.remove(path) {
                    tc.expanded.insert(path.clone());
                }
            } else {
                let new_tab = resp.middle_clicked() || ui.input(|i| i.modifiers.command);
                *tc.to_open = Some((path.clone(), new_tab));
            }
        }

        if open && let Some(d) = sub {
            render_tree(ui, d, tc, depth + 1);
        }
    }
}

/// Small hover button at the right end of a row; returns true when clicked.
fn row_button(
    ui: &mut egui::Ui,
    row: egui::Rect,
    icon: &str,
    tip: &str,
    id: impl std::hash::Hash + std::fmt::Debug,
) -> bool {
    let p = &DARK;
    let r = egui::Rect::from_center_size(
        egui::pos2(row.right() - 14.0, row.center().y),
        egui::vec2(22.0, 20.0),
    );
    let b = ui
        .interact(r, egui::Id::unique(id), egui::Sense::click())
        .on_hover_text(tip);
    let color = if b.hovered() && icon == icon::TRASH {
        Color32::from_rgb(0xe0, 0x6c, 0x60)
    } else if b.hovered() {
        p.text
    } else {
        p.muted
    };
    if b.hovered() {
        ui.painter().rect_filled(r, 4.0, p.bg);
    }
    ui.painter().text(
        r.center(),
        egui::Align2::CENTER_CENTER,
        icon,
        FontId::proportional(13.0),
        color,
    );
    b.clicked()
}

/// Floating label that follows the pointer while dragging a tree item.
fn drag_label(ui: &egui::Ui, p: &Palette) {
    let Some(item) = egui::DragAndDrop::payload::<DragItem>(ui.ctx()) else {
        return;
    };
    let name = item
        .0
        .file_name()
        .map(|n| n.to_string_lossy())
        .unwrap_or_default();
    let ic = if item.0.is_dir() {
        icon::FOLDER
    } else {
        icon::FILE
    };
    drag_text(ui, p, &format!("{ic}  {name}"));
}

/// Floating text that follows the pointer.
pub(crate) fn drag_text(ui: &egui::Ui, p: &Palette, text: &str) {
    let Some(pos) = ui.ctx().pointer_latest_pos() else {
        return;
    };
    let painter = ui.ctx().layer_painter(egui::LayerId::new(
        egui::Order::Tooltip,
        egui::Id::unique("notefy-dnd-preview"),
    ));
    let galley = truncated(ui, text, 13.0, p.text, 300.0);
    let r = egui::Rect::from_min_size(pos + egui::vec2(14.0, 6.0), galley.size())
        .expand2(egui::vec2(8.0, 4.0));
    painter.rect(
        r,
        4.0,
        p.surface,
        Stroke::new(1.0, p.border),
        egui::StrokeKind::Outside,
    );
    painter.galley(r.min + egui::vec2(8.0, 4.0), galley, p.text);
}
