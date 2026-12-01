//! "Update references?" popup after a note or folder was renamed or moved.

use super::widgets::fit_width;
use super::*;
use crate::{
    icon,
    references::{self, Edit, Linking},
};
use eframe::egui::{self, RichText};

/// References that can be updated.
pub(crate) struct RefUpdate {
    vault: PathBuf,
    /// What was renamed.
    name: String,
    edits: Vec<Edit>,
    /// "Remember my choice" is ticked.
    remember: bool,
}

/// The remembered answer.
pub(crate) fn remembered() -> Option<bool> {
    let answer = fs::read_to_string(config_file("update_references")).ok()?;
    match answer.trim() {
        "yes" => Some(true),
        "no" => Some(false),
        _ => None,
    }
}

impl Notefy {
    /// The links of all notes; to be called before something is renamed or moved.
    pub(crate) fn find_references(&self) -> Vec<Linking> {
        if self.update_references == Some(false) {
            return vec![];
        }
        references::find(&self.vault, &self.notes)
    }

    /// `old` is `new` now: update the links that led to it, or ask whether to.
    pub(crate) fn references_moved(&mut self, before: Vec<Linking>, old: &Path, new: &Path) {
        let moved = |p: &Path| rebase(p, old, new).unwrap_or(p.into());
        let edits = references::updated(&self.vault, &self.notes, before, moved);
        if edits.is_empty() {
            return;
        }
        let name = |p: &Path| {
            p.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()
        };
        let update = RefUpdate {
            vault: self.vault.clone(),
            name: match name(old) == name(new) {
                true => format!("{} was moved", name(old)),
                false => format!("{} is now called {}", name(old), name(new)),
            },
            edits,
            remember: false,
        };
        match self.update_references {
            Some(true) => self.apply_references(update),
            _ => self.ref_updates.push(update),
        }
    }

    fn apply_references(&mut self, update: RefUpdate) {
        self.save();
        let (mut links, mut notes, mut left) = (0, 0, 0);
        for e in update.edits {
            let open = self.current.as_ref() == Some(&e.note);
            // changed since (or the open note couldn't be saved): leave it alone
            let same = fs::read_to_string(&e.note).is_ok_and(|t| t == e.before);
            if !same || (open && self.dirty) || fs::write(&e.note, &e.after).is_err() {
                left += 1;
                continue;
            }
            links += e.links;
            notes += 1;
            if open {
                self.buffer = e.after;
            }
            self.cloud(Job::Push {
                vault: update.vault.clone(),
                path: e.note,
                force: false,
            });
        }
        let mut msg = format!("Updated {links} references in {notes} notes");
        if left > 0 {
            msg += &format!(", couldn't update {left} notes");
        }
        self.flash(msg);
    }

    pub(crate) fn references_dialog(&mut self, ctx: &egui::Context) {
        let p = self.pal();
        let Some(u) = self.ref_updates.first_mut() else {
            return;
        };
        let mut choice = None;
        let modal = egui::Modal::new(egui::Id::unique("notefy-references-modal"))
            .frame(
                egui::Frame::new()
                    .fill(p.panel)
                    .stroke(Stroke::new(1.0, p.border))
                    .corner_radius(8)
                    .inner_margin(Margin::same(20)),
            )
            .show(ctx, |ui| {
                ui.set_max_width(fit_width(ctx, 420.0));
                let title = format!("{}  Update references?", icon::LINK);
                ui.label(RichText::new(title).size(16.0).strong());
                ui.add_space(8.0);
                let links: usize = u.edits.iter().map(|e| e.links).sum();
                let s = |n: usize| if n == 1 { "" } else { "s" };
                let notes = u.edits.len();
                ui.label(format!(
                    "{}. Do you want to update {links} reference{} in {notes} note{}?",
                    u.name,
                    s(links),
                    s(notes)
                ));
                ui.add_space(12.0);
                ui.checkbox(&mut u.remember, "Remember my choice");
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let yes = egui::Button::new(RichText::new("Yes").color(p.bg)).fill(p.link);
                        if ui.add(yes).clicked() {
                            choice = Some(true);
                        }
                        if ui.button("No").clicked() {
                            choice = Some(false);
                        }
                    });
                });
            });
        // Esc or click outside: no, but not for good
        if choice.is_none() && modal.should_close() {
            u.remember = false;
            choice = Some(false);
        }
        let Some(yes) = choice else { return };
        let u = self.ref_updates.remove(0);
        if u.remember {
            self.update_references = Some(yes);
            let answer = if yes { "yes" } else { "no" };
            write_config(config_file("update_references"), answer);
        }
        if yes {
            self.apply_references(u);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renaming_asks_and_updates() {
        let dir = std::env::temp_dir().join(format!("notefy-askrefs-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        for n in ["a", "b", "c"] {
            fs::write(dir.join(n).with_extension("md"), "[[x]]").unwrap();
        }
        fs::write(dir.join("x.md"), "self [[x]]").unwrap();
        let mut app = Notefy::with_vault(dir.clone());
        let read = |n: &str| fs::read_to_string(dir.join(n).with_extension("md")).unwrap();
        app.update_references = None;
        app.open(dir.join("x.md"));
        app.buffer = "edited [[x]]".into();
        app.dirty = true;
        app.title_edit = "y".into();
        app.commit_title();
        assert_eq!(app.ref_updates.len(), 1);
        assert_eq!(
            (read("a"), read("y")),
            ("[[x]]".into(), "edited [[x]]".into())
        ); // not yet
        fs::write(dir.join("b.md"), "changed meanwhile").unwrap();
        let u = app.ref_updates.remove(0);
        app.apply_references(u);
        assert_eq!((read("a"), read("c")), ("[[y]]".into(), "[[y]]".into()));
        assert_eq!(read("b"), "changed meanwhile");
        assert_eq!(
            (read("y"), app.buffer.as_str()),
            ("edited [[y]]".into(), "edited [[y]]")
        );

        // remembered: always, then never
        app.update_references = Some(true);
        app.rename_current("z");
        assert_eq!(
            (read("a"), app.buffer.as_str()),
            ("[[z]]".into(), "edited [[z]]")
        );
        app.update_references = Some(false);
        app.rename_current("w");
        assert!(app.ref_updates.is_empty());
        assert_eq!(read("a"), "[[z]]");

        // the popup: Esc is no
        fs::write(dir.join("a.md"), "[[w]]").unwrap();
        app.update_references = None;
        app.rename_current("v");
        let ctx = egui::Context::default();
        crate::theme::install_fonts(&ctx);
        let esc = egui::Event::Key {
            key: Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        };
        for events in [vec![], vec![], vec![esc]] {
            assert_eq!(app.ref_updates.len(), 1);
            let input = egui::RawInput {
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| app.references_dialog(ui.ctx()));
            out.textures_delta.clear();
        }
        assert!(app.ref_updates.is_empty() && app.update_references.is_none());
        assert_eq!(read("a"), "[[w]]");
        app.dirty = false;
        fs::remove_dir_all(&dir).unwrap();
    }
}
