//! The animated user guide (`docs/guide.html`, built in): covers the window when Notefy is first
//! opened, later from Help. Without a browser to show it with, the desktop's is used.

use super::web_pane::WebPane;
use super::*;
use base64::Engine;
use eframe::egui::{self, RichText};

const GUIDE: &str = include_str!("../../docs/guide.html");
/// The page's title once its last button was clicked.
const DONE: &str = "notefy:start";

/// Was it shown already?
pub(crate) fn seen() -> bool {
    config_file("guide_seen").exists()
}

/// Serve the guide to this computer until Notefy ends: browsers in a sandbox (snaps) can't read
/// our files. Returns its address.
fn serve() -> std::io::Result<String> {
    use std::io::{Read, Write};
    let server = std::net::TcpListener::bind("127.0.0.1:0")?;
    let url = format!("http://{}/", server.local_addr()?);
    std::thread::spawn(move || {
        for mut s in server.incoming().flatten() {
            // browsers also open connections they ask nothing on
            let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
            let _ = s.read(&mut [0; 4096]);
            let head =
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nConnection: close";
            let _ = write!(
                s,
                "{head}\r\nContent-Length: {}\r\n\r\n{GUIDE}",
                GUIDE.len()
            );
        }
    });
    Ok(url)
}

impl Notefy {
    pub(crate) fn open_guide(&mut self, ctx: &egui::Context) {
        self.guide_due = false;
        self.start_browser(ctx);
        match &self.browser {
            Some(b) => {
                let data = base64::engine::general_purpose::STANDARD.encode(GUIDE);
                let url = format!("data:text/html;charset=utf-8;base64,{data}");
                self.guide = Some(WebPane::guide(b.remote.clone(), b.open_page(), &url));
            }
            None => self.open_guide_outside(ctx),
        }
    }

    /// Show the guide in the desktop's browser.
    fn open_guide_outside(&mut self, ctx: &egui::Context) {
        match serve() {
            Ok(url) => {
                self.guide_was_seen();
                ctx.open_url(egui::OpenUrl::new_tab(url));
            }
            Err(e) => self.flash(format!("Can't show the guide: {e}")),
        }
    }

    fn guide_was_seen(&self) {
        // tests have no config of their own
        if !cfg!(test) {
            write_config(config_file("guide_seen"), "1");
        }
    }

    /// Draw the guide over the whole window.
    pub(crate) fn guide_view(&mut self, ui: &mut egui::Ui) {
        let p = self.pal();
        let ctx = ui.ctx().clone();
        self.browser_events(&ctx);
        let Some(g) = &mut self.guide else { return };
        if g.ended() && !g.drawn() {
            // the browser can't run here
            self.guide = None;
            self.open_guide_outside(&ctx);
            ctx.request_repaint();
            return;
        }
        let mut close = g.ended() || g.title() == DONE;
        close |= ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape));
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(p.bg))
            .show(ui, |ui| {
                // its keys work at once
                if ctx.memory(|m| m.focused().is_none()) {
                    ctx.memory_mut(|m| m.request_focus(g.id()));
                }
                let view = ui.max_rect();
                g.page(ui, p);
                let size = egui::vec2(120.0, 30.0);
                let at = egui::pos2(view.right() - size.x - 12.0, view.top() + 10.0);
                let skip = egui::Button::new(RichText::new("Skip (Esc)").color(p.muted));
                close |= ui.put(egui::Rect::from_min_size(at, size), skip).clicked();
            });
        if close {
            self.guide = None;
            self.guide_was_seen();
            ctx.request_repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guide_is_served() {
        use std::io::{Read, Write};
        let url = serve().unwrap();
        let host = url.trim_start_matches("http://").trim_end_matches('/');
        for _ in 0..2 {
            let mut s = std::net::TcpStream::connect(host).unwrap();
            s.write_all(b"GET / HTTP/1.1\r\n\r\n").unwrap();
            let mut page = String::new();
            s.read_to_string(&mut page).unwrap();
            assert!(page.starts_with("HTTP/1.1 200 OK") && page.ends_with(GUIDE));
        }
    }

    /// A browser that can't run hands over to the desktop's.
    #[test]
    fn guide_without_a_browser() {
        let root = std::env::temp_dir().join(format!("notefy-noguide-{}", std::process::id()));
        let mut app = Notefy::with_vault(root.clone());
        let ctx = egui::Context::default();
        let mut pane = WebPane::offline("data:");
        pane.end();
        app.guide = Some(pane);
        let mut out = ctx.run_ui(Default::default(), |ui| app.guide_view(ui));
        out.textures_delta.clear();
        assert!(app.guide.is_none());
        let opened = |c: &egui::OutputCommand| matches!(c, egui::OutputCommand::OpenUrl(u) if u.url.starts_with("http://127.0.0.1:"));
        assert!(out.platform_output.commands.iter().any(opened));
        fs::remove_dir_all(&root).unwrap();
    }

    /// With a real browser: `cargo test -- --ignored website`.
    #[test]
    #[ignore = "needs an installed Chromium"]
    fn website_guide_plays_and_ends() {
        let root = std::env::temp_dir().join(format!("notefy-guide-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let mut app = Notefy::with_vault(root.clone());
        let ctx = egui::Context::default();
        crate::theme::install_fonts(&ctx);
        let run = |app: &mut Notefy, events: Vec<egui::Event>| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1100.0, 720.0),
                )),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| app.guide_view(ui));
            out.textures_delta.clear();
            std::thread::sleep(Duration::from_millis(20));
        };
        let key = |key| egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        };
        app.open_guide(&ctx);
        for _ in 0..500 {
            run(&mut app, vec![]);
            if app.guide.as_ref().unwrap().title() == "Notefy guide" {
                break;
            }
        }
        assert_eq!(app.guide.as_ref().unwrap().title(), "Notefy guide");
        for _ in 0..50 {
            run(&mut app, vec![]);
        }
        // through all of its pages and past the last
        for _ in 0..20 {
            run(&mut app, vec![key(Key::ArrowRight)]);
            run(&mut app, vec![]);
        }
        for _ in 0..200 {
            if app.guide.is_none() {
                break;
            }
            run(&mut app, vec![]);
        }
        assert!(app.guide.is_none());

        // Esc ends it at any time, and the browser with it
        app.open_guide(&ctx);
        run(&mut app, vec![]);
        run(&mut app, vec![key(Key::Escape)]);
        assert!(app.guide.is_none());
        for _ in 0..500 {
            app.browser_events(&ctx);
            if app.browser.is_none() {
                break;
            }
        }
        assert!(app.browser.is_none());
        fs::remove_dir_all(&root).unwrap();
    }
}
