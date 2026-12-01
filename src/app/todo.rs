//! TO-DO board, in a tab of its own: three columns of tasks. Ctrl+V adds the copied
//! lines to Open, dragging moves a task, as do ← / → on a clicked one (Delete removes it).

use super::widgets::{ICON_BTN, icon_button_at};
use super::*;
use crate::{
    icon,
    tasks::{self, Status, Task},
};
use eframe::egui::{Id, Rect, RichText, Sense, TextEdit, Vec2, pos2, vec2};

const GAP: f32 = 12.0;
/// Narrower columns scroll sideways.
const MIN_COLUMN: f32 = 150.0;

/// Drag-and-drop payload: the name of the task being dragged.
struct DragTask(String);

/// What the user did to a task.
enum Change {
    Move(String, Status),
    Delete(String),
}

impl Notefy {
    pub(crate) fn reload_tasks(&mut self) {
        match tasks::load(&self.vault) {
            Ok(t) => self.tasks = t.into(),
            Err(e) => {
                self.tasks = Default::default();
                self.flash(format!("Can't read the tasks: {e}"));
            }
        }
    }

    /// Change the tasks on disk: another window may have changed them, too.
    fn change_tasks<T>(&mut self, f: impl FnOnce(&mut Vec<Task>) -> T) -> Option<T> {
        let done = tasks::load(&self.vault).and_then(|mut t| {
            let result = f(&mut t);
            tasks::save(&self.vault, &t)?;
            Ok((t, result))
        });
        match done {
            Ok((t, result)) => {
                self.tasks = t.into();
                Some(result)
            }
            Err(e) => {
                self.flash(format!("Can't save the tasks: {e}"));
                None
            }
        }
    }

    /// Add a task per line. False = not saved.
    fn add_tasks(&mut self, text: &str) -> bool {
        let added = self.change_tasks(|t| tasks::add(t, text));
        if added == Some(0) {
            self.flash("That task is already there");
        }
        added.is_some()
    }

    pub(crate) fn todo_view(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let p = self.pal();
        let tasks = self.tasks.clone();
        let (mut change, mut entered, mut card_focused) = (None, false, false);
        let view = ui.available_rect_before_wrap().shrink(16.0);
        let w = ((view.width() - 2.0 * GAP) / 3.0).max(MIN_COLUMN);
        let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(view));
        let dragged = egui::DragAndDrop::payload::<DragTask>(&ctx);
        egui::ScrollArea::horizontal()
            .id_salt("todo")
            .auto_shrink(false)
            .show(&mut ui, |ui| {
                let size = vec2(3.0 * w + 2.0 * GAP, ui.available_height());
                let (board, _) = ui.allocate_exact_size(size, Sense::hover());
                for status in Status::ALL {
                    let x = board.left() + status as usize as f32 * (w + GAP);
                    let column = Rect::from_min_size(pos2(x, board.top()), vec2(w, size.y));
                    ui.painter().rect_filled(column, 6.0, p.panel);
                    let mut ui = ui.new_child(
                        egui::UiBuilder::new()
                            .id_salt(status.label())
                            .max_rect(column.shrink(10.0)),
                    );
                    if dragged.is_some() && ui.rect_contains_pointer(column) {
                        ui.painter().rect_stroke(
                            column,
                            6.0,
                            Stroke::new(1.0, p.link),
                            egui::StrokeKind::Inside,
                        );
                        if ui.input(|i| i.pointer.any_released())
                            && let Some(t) = egui::DragAndDrop::take_payload::<DragTask>(&ctx)
                        {
                            change = Some(Change::Move(t.0.clone(), status));
                        }
                    }
                    let here = || tasks.iter().filter(|t| t.status == status);
                    ui.horizontal(|ui| {
                        let title = RichText::new(status.label()).strong();
                        ui.label(title.color(p.task[status as usize]));
                        ui.label(RichText::new(here().count().to_string()).color(p.muted));
                    });
                    ui.add_space(4.0);
                    if status == Status::Open {
                        let field = TextEdit::singleline(&mut self.new_task)
                            .hint_text("Add (or Ctrl+V)")
                            .desired_width(f32::INFINITY);
                        let r = ui.add(field);
                        if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                            entered = true;
                            r.request_focus();
                        }
                        ui.add_space(4.0);
                    }
                    egui::ScrollArea::vertical()
                        .auto_shrink(false)
                        .show(&mut ui, |ui| {
                            for t in here() {
                                card_focused |= card(ui, p, t, &mut change);
                            }
                        });
                }
            });
        if let Some(t) = &dragged {
            sidebar::drag_text(&ui, p, &format!("{}  {}", icon::TODO, t.0));
        }

        if entered && self.add_tasks(&self.new_task.clone()) {
            self.new_task.clear();
        }
        match change {
            Some(Change::Move(name, status)) => {
                self.change_tasks(|t| {
                    // to the end of its new column
                    if let Some(i) = t.iter().position(|t| t.name == name && t.status != status) {
                        let mut task = t.remove(i);
                        task.status = status;
                        t.push(task);
                    }
                });
            }
            Some(Change::Delete(name)) => {
                self.change_tasks(|t| t.retain(|t| t.name != name));
            }
            None => {}
        }
        // Ctrl+V, unless it is meant for a text box, a website or a dialog
        let free = ctx
            .memory(|m| m.top_modal_layer().is_none() && (card_focused || m.focused().is_none()));
        if free {
            let pasted = ctx.input(|i| {
                i.events.iter().find_map(|e| match e {
                    egui::Event::Paste(t) => Some(t.clone()),
                    _ => None,
                })
            });
            if let Some(t) = pasted {
                self.add_tasks(&t);
            }
        }
    }
}

/// Draw a task. True if it has the keyboard.
fn card(ui: &mut egui::Ui, p: &Palette, t: &Task, change: &mut Option<Change>) -> bool {
    let width = ui.available_width();
    let color = if t.status == Status::Completed {
        p.muted
    } else {
        p.text
    };
    let text = ui.painter().layout(
        t.name.clone(),
        egui::FontId::proportional(14.0),
        color,
        (width - 14.0 - ICON_BTN).max(20.0),
    );
    let size = vec2(width, (text.size().y + 16.0).max(ICON_BTN + 4.0));
    let (_, rect) = ui.allocate_space(size);
    // by name, so it keeps the keyboard in another column
    let id = Id::unique("notefy-task").with(&t.name);
    let r = ui.interact(rect, id, Sense::click_and_drag());
    r.widget_info(|| {
        let label = format!("{}: {}", t.status.label(), t.name);
        egui::WidgetInfo::labeled(egui::Role::Button, true, label)
    });
    r.dnd_set_drag_payload(DragTask(t.name.clone()));
    if r.clicked() {
        r.request_focus();
    }
    let painter = ui.painter();
    let fill = if r.dragged() { p.panel } else { p.bg };
    painter.rect_filled(rect, 4.0, fill);
    let bar = Rect::from_min_size(rect.min, vec2(3.0, size.y));
    painter.rect_filled(bar, 1.0, p.task[t.status as usize]);
    let at = pos2(rect.left() + 12.0, rect.center().y - text.size().y / 2.0);
    painter.galley(at, text, color);
    if r.has_focus() {
        let line = Stroke::new(1.0, p.accent);
        painter.rect_stroke(rect, 4.0, line, egui::StrokeKind::Inside);
        let arrows = egui::EventFilter {
            horizontal_arrows: true,
            ..Default::default()
        };
        ui.memory_mut(|m| m.set_focus_lock_filter(id, arrows));
        let step = ui.input(|i| {
            i.key_pressed(Key::ArrowRight) as i32 - i.key_pressed(Key::ArrowLeft) as i32
        });
        let to = Status::ALL.get((t.status as usize).wrapping_add_signed(step as isize));
        if step != 0
            && let Some(&to) = to
        {
            *change = Some(Change::Move(t.name.clone(), to));
        }
        if ui.input(|i| i.key_pressed(Key::Delete)) {
            *change = Some(Change::Delete(t.name.clone()));
        }
    }
    if ui.rect_contains_pointer(rect) && egui::DragAndDrop::payload::<DragTask>(ui.ctx()).is_none()
    {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
        let at = pos2(rect.right() - ICON_BTN / 2.0 - 2.0, rect.center().y);
        let button = Rect::from_center_size(at, Vec2::splat(ICON_BTN));
        if icon_button_at(ui, button, icon::TRASH, "Delete (Del)", false).clicked() {
            *change = Some(Change::Delete(t.name.clone()));
        }
    }
    r.has_focus()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn board_adds_moves_and_deletes_tasks() {
        let dir = std::env::temp_dir().join(format!("notefy-todo-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut app = Notefy::with_vault(dir.clone());
        let ctx = egui::Context::default();
        crate::theme::install_fonts(&ctx);
        let frame = |app: &mut Notefy, events: Vec<egui::Event>| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(932.0, 600.0))),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ui, |ui| app.todo_view(ui));
            });
            out.textures_delta.clear();
        };
        let key = |key| egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        };
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        let status = |app: &Notefy, n: &str| tasks::find(&app.tasks, n).map(|t| t.status);
        app.open_view(View::Todo);
        frame(&mut app, vec![]);
        frame(&mut app, vec![egui::Event::Paste("- write\n- test".into())]);
        assert_eq!(app.tasks.len(), 2);
        frame(&mut app, vec![egui::Event::Paste("Write".into())]); // there already
        assert_eq!(app.tasks.len(), 2);
        frame(&mut app, vec![]);

        // drag the first card ("write") to Completed
        let card = |n: &str| {
            ctx.read_response(Id::unique("notefy-task").with(n))
                .unwrap()
                .rect
                .left_center()
                + vec2(20.0, 0.0)
        };
        let from = card("write");
        let to = pos2(800.0, 400.0);
        frame(&mut app, vec![egui::Event::PointerMoved(from)]);
        frame(&mut app, vec![button(from, true)]);
        for k in 1..=4 {
            let pos = from + (to - from) * (k as f32 / 4.0);
            frame(&mut app, vec![egui::Event::PointerMoved(pos)]);
        }
        frame(&mut app, vec![button(to, false)]);
        assert_eq!(status(&app, "write"), Some(Status::Completed));
        assert_eq!(status(&app, "test"), Some(Status::Open));
        assert_eq!(tasks::load(&dir).unwrap(), *app.tasks);

        // by keyboard, and pasting works with a card selected
        frame(&mut app, vec![]);
        frame(&mut app, vec![]);
        let at = card("test");
        frame(&mut app, vec![egui::Event::PointerMoved(at)]);
        frame(&mut app, vec![button(at, true)]);
        frame(&mut app, vec![button(at, false)]);
        frame(&mut app, vec![]);
        frame(&mut app, vec![key(Key::ArrowRight)]);
        assert_eq!(status(&app, "test"), Some(Status::InProgress));
        frame(&mut app, vec![]);
        frame(&mut app, vec![egui::Event::Paste("third".into())]);
        assert_eq!(status(&app, "third"), Some(Status::Open));
        frame(&mut app, vec![key(Key::Delete)]);
        assert_eq!(status(&app, "test"), None);
        fs::remove_dir_all(&dir).unwrap();
    }
}
