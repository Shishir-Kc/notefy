//! "Downloads" dialog: get notes others shared, send edits of them to their owner for review, and
//! accept or reject the reviews of our own notes.

use super::widgets::fit_width;
use super::*;
use crate::{
    cloud::{self, Job, Review},
    icon,
};
use eframe::egui::{self, Margin, RichText, Stroke};

/// State of the open dialog.
#[derive(Default)]
pub(crate) struct DownloadsDialog {
    link: String,
    /// Access code of `link`.
    code: String,
    /// Sent along with a review: who we are (remembered) and what changed.
    name: String,
    message: String,
    /// The open note is a downloaded one; whether its owner allows edits.
    downloaded: Option<bool>,
    /// A download or review is on its way.
    pub(crate) busy: bool,
}

impl Notefy {
    pub(crate) fn open_downloads(&mut self) {
        let edit = |p: &PathBuf| {
            let (_, mark) = cloud::download_of(&self.vault, p)?;
            Some(mark["edit"] == true)
        };
        self.downloads = Some(DownloadsDialog {
            name: fs::read_to_string(config_file("review_name")).unwrap_or_default(),
            downloaded: self.current.as_ref().and_then(edit),
            ..Default::default()
        });
        self.list_reviews();
    }

    pub(crate) fn list_reviews(&self) {
        self.cloud(Job::ListReviews {
            vault: self.vault.clone(),
        });
    }

    pub(crate) fn downloaded(&mut self, dir: &Path) {
        if !dir.starts_with(&self.vault) {
            return; // another vault was opened meanwhile
        }
        self.downloads = None;
        self.refresh();
        self.expanded.insert(self.vault.join("Downloads"));
        self.expanded.insert(dir.to_path_buf());
        let first = self.notes.iter().find(|n| n.path.starts_with(dir));
        if let Some(p) = first.map(|n| n.path.clone()) {
            self.open_new_tab(p);
        }
        self.flash(format!("Downloaded to {}", dir.display()));
    }

    pub(crate) fn review_sent(&mut self) {
        self.downloads = None;
        self.flash("Sent to the owner for review");
    }

    pub(crate) fn got_reviews(&mut self, vault: &Path, reviews: Vec<Review>) {
        if vault != self.vault {
            return;
        }
        if reviews.len() > self.reviews.len() {
            let n = reviews.len();
            self.flash(format!("{n} to review: see Downloads in the sidebar"));
        }
        self.reviews = reviews;
    }

    /// Take over (or not) what a review proposes, then remove it.
    fn answer_review(&mut self, at: usize, accept: bool) {
        let r = &self.reviews[at];
        let id = r.id.clone();
        if accept {
            let (rel, text, base) = (r.path.clone(), r.text.clone(), r.base_mtime.clone());
            let Some(path) = inside(&self.vault, &self.vault.join(&rel)) else {
                self.flash(format!("{rel} is not a note of this vault"));
                return;
            };
            if !path.is_file() {
                self.flash(format!("{rel} is no longer here"));
                return;
            }
            if !self.take_edit(path, text, &base, false) {
                return;
            }
        }
        self.cloud(Job::DropReview {
            vault: self.vault.clone(),
            id,
        });
        // not answered twice while that runs
        self.reviews.remove(at);
    }

    pub(crate) fn downloads_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.downloads.take() else {
            return;
        };
        let p = self.pal();
        let has_cloud = self.cloud.is_some();
        let (mut close, mut invite, mut get, mut send) = (false, false, false, false);
        let mut answer = None;
        let modal = egui::Modal::new(egui::Id::unique("notefy-downloads-modal"))
            .frame(
                egui::Frame::new()
                    .fill(p.panel)
                    .stroke(Stroke::new(1.0, p.border))
                    .corner_radius(8)
                    .inner_margin(Margin::same(20)),
            )
            .show(ctx, |ui| {
                ui.set_width(fit_width(ctx, 520.0));
                // taller than a short window: scroll, so Close stays reachable
                let max_h = ctx.content_rect().height() - 60.0;
                let scroll = egui::ScrollArea::vertical().max_height(max_h);
                scroll.min_scrolled_height(max_h).show(ui, |ui| {
                    let title = format!("{}  Downloads", icon::DOWNLOAD);
                    ui.label(RichText::new(title).size(16.0).strong());
                    ui.add_space(10.0);
                    let muted = |ui: &mut egui::Ui, t: &str| {
                        ui.label(RichText::new(t).size(12.5).color(p.muted));
                    };
                    if has_cloud {
                        muted(ui, "DOWNLOAD SHARED NOTES");
                        let link = egui::TextEdit::singleline(&mut d.link).hint_text("Share link");
                        ui.add(link.desired_width(f32::INFINITY));
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            let code = egui::TextEdit::singleline(&mut d.code);
                            ui.add(code.hint_text("Access code (if any)").desired_width(230.0));
                            let label = if d.busy { "Working…" } else { "Download" };
                            let on = !d.busy && !d.link.trim().is_empty();
                            get = ui.add_enabled(on, egui::Button::new(label)).clicked();
                        });
                        muted(ui, "Edit them as you like: they stay on this computer. If the owner allows edits, send yours for review to change the original.");
                        ui.add_space(10.0);
                        if d.downloaded == Some(false) {
                            muted(ui, "The owner of the open note doesn't allow edits: you can't send it for review.");
                            ui.add_space(10.0);
                        }
                        if d.downloaded == Some(true) {
                            muted(ui, "SEND THE OPEN NOTE FOR REVIEW");
                            let name = egui::TextEdit::singleline(&mut d.name).char_limit(50);
                            ui.add(name.hint_text("Your name").desired_width(f32::INFINITY));
                            ui.add_space(4.0);
                            let msg = egui::TextEdit::singleline(&mut d.message).char_limit(250);
                            ui.add(msg.hint_text("What you changed").desired_width(f32::INFINITY));
                            ui.add_space(4.0);
                            let on = !d.busy && !d.name.trim().is_empty();
                            send = ui.add_enabled(on, egui::Button::new("Send for review")).clicked();
                            ui.add_space(10.0);
                        }
                        muted(ui, "REVIEWS OF YOUR NOTES");
                        if self.reviews.is_empty() {
                            muted(ui, "Nothing to review.");
                        }
                        for (i, r) in self.reviews.iter().enumerate() {
                            ui.push_id(&r.id, |ui| {
                                if let Some(accept) = review_row(ui, p, &self.vault, r) {
                                    answer = Some((i, accept));
                                }
                            });
                        }
                    } else {
                        ui.label("Downloading shared notes needs an invitation code.");
                        ui.add_space(8.0);
                        let label = format!("{}  Enter invitation code", icon::KEY);
                        invite = ui.button(label).clicked();
                    }
                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            close = ui.button("Close").clicked();
                        });
                    });
                });
            });
        close |= modal.should_close();

        let vault = self.vault.clone();
        if get {
            d.busy = true;
            self.cloud(Job::Download {
                vault,
                link: d.link.clone(),
                code: d.code.trim().into(),
            });
        } else if let (true, Some(path)) = (send, self.current.clone()) {
            d.busy = true;
            write_config(config_file("review_name"), d.name.trim());
            self.save(); // send what's on screen
            self.cloud(Job::SendReview {
                vault,
                path,
                message: format!("{}: {}", d.name.trim(), d.message.trim()),
            });
        }
        if let Some((at, accept)) = answer {
            self.answer_review(at, accept);
        }
        if invite {
            self.invite = Some(Default::default());
        } else if !close {
            self.downloads = Some(d);
        }
    }
}

/// One review: note, message, what it changes. Some(true) = accept, Some(false) = reject.
fn review_row(ui: &mut egui::Ui, p: &Palette, vault: &Path, r: &Review) -> Option<bool> {
    let mut answer = None;
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button("Reject").clicked() {
                answer = Some(false);
            }
            if ui.button("Accept").clicked() {
                answer = Some(true);
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                let name = r.path.trim_end_matches(".md");
                ui.add(egui::Label::new(format!("{}  {name}", icon::FILE)).truncate());
            });
        });
    });
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let ago = super::share::human(now.saturating_sub(r.created));
    let sent = format!("{} (#{}, {ago} ago)", r.message, r.by);
    ui.label(RichText::new(sent).size(12.5).color(p.muted));
    ui.collapsing("Changes", |ui| {
        let path = inside(vault, &vault.join(&r.path));
        let ours = path.and_then(|p| fs::read_to_string(p).ok());
        let Some(ours) = ours else {
            ui.label("This note is no longer here.");
            return;
        };
        let (old, new) = changes(&ours, &r.text);
        if old.is_empty() && new.is_empty() {
            ui.label("Same text as yours.");
        }
        for (sign, lines, color) in [("−", old, ui.visuals().error_fg_color), ("+", new, p.link)]
        {
            for l in lines {
                ui.label(RichText::new(format!("{sign} {l}")).size(12.5).color(color));
            }
        }
    });
    answer
}

/// The lines of `old` that `new` replaces, and what with.
// shortcut: one block from the first to the last change; use a real diff if reviews get long
fn changes<'a>(old: &'a str, new: &'a str) -> (Vec<&'a str>, Vec<&'a str>) {
    let (mut a, mut b): (Vec<_>, Vec<_>) = (old.lines().collect(), new.lines().collect());
    let same = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    a.drain(..same);
    b.drain(..same);
    let same = a.iter().rev().zip(b.iter().rev());
    let same = same.take_while(|(x, y)| x == y).count();
    a.truncate(a.len() - same);
    b.truncate(b.len() - same);
    (a, b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changed_lines() {
        assert_eq!(
            changes("a\nb\nc", "a\nx\ny\nc"),
            (vec!["b"], vec!["x", "y"])
        );
        assert_eq!(changes("a\na", "a"), (vec!["a"], vec![]));
        assert_eq!(changes("a", "a\n"), (vec![], vec![]));
        assert_eq!(changes("", "a"), (vec![], vec!["a"]));
    }

    #[test]
    fn accepting_a_review_never_loses_our_text() {
        let v = std::env::temp_dir().join(format!("notefy-review-{}", std::process::id()));
        let _ = fs::remove_dir_all(&v);
        fs::create_dir_all(&v).unwrap();
        let a = v.join("a.md");
        fs::write(&a, "old").unwrap();
        let mut app = Notefy::with_vault(v.clone());
        let review = |path: &str, text: &str, base: String| Review {
            id: "1".into(),
            path: path.into(),
            message: String::new(),
            by: String::new(),
            text: text.into(),
            base_mtime: base,
            created: 0,
        };
        app.reviews = vec![review("a.md", "no", String::new())];
        app.answer_review(0, false);
        assert_eq!((app.reviews.len(), app.buffer.as_str()), (0, "old"));

        // unchanged since the download: replaced, also on screen
        app.reviews = vec![review("a.md", "new", cloud::mtime_ms(&a))];
        app.answer_review(0, true);
        assert_eq!(fs::read_to_string(&a).unwrap(), "new");
        assert_eq!(app.buffer, "new");

        // a downloaded note can't be made one of our own by moving it
        let d = v.join("Downloads/X");
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join(".notefy-download"), "{}").unwrap();
        fs::write(d.join("n.md"), "theirs").unwrap();
        app.move_item(&d.join("n.md"), &v);
        app.move_item(&a, &d);
        assert!(d.join("n.md").exists() && a.exists());
        app.move_item(&d, &v); // the whole download can
        assert!(v.join("X/n.md").exists());

        // changed since: kept, the review goes next to it
        app.reviews = vec![review("a.md", "other", "1".into())];
        app.answer_review(0, true);
        assert_eq!(fs::read_to_string(&a).unwrap(), "new");
        assert_eq!(
            fs::read_to_string(v.join("a (review).md")).unwrap(),
            "other"
        );

        // a note that is gone, or outside: nothing written, the review stays
        for bad in ["gone.md", "../x.md", ".notefy/x.md"] {
            app.reviews = vec![review(bad, "t", String::new())];
            app.answer_review(0, true);
            assert_eq!(app.reviews.len(), 1, "{bad}");
        }
        fs::remove_dir_all(&v).unwrap();
    }
}
