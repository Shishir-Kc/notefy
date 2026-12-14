//! Websites in the pane beside the note, in tabs with the PDFs: draws what `browser.rs` sends and
//! passes mouse and keys on to it. A tab stays on the page its link in the note leads to.

use super::pdf_pane::Pane;
use super::widgets::{icon_button, truncated};
use super::*;
use crate::{
    browser::{self, Event, Remote},
    icon, live,
};
use eframe::egui::{self, Color32, Event as E, Rect, RichText, Vec2, pos2};
use serde_json::{Value, json};

/// Told when a website is kept from going elsewhere.
const LOCKED: &str = "Only the page linked in the note can be opened";

/// How often to look for a new title.
const TITLE_EVERY: Duration = Duration::from_millis(500);

/// An open website; dropping it closes it.
pub(crate) struct WebPane {
    remote: Remote,
    key: u64,
    /// Its target and session (`None` = still opening).
    page: Option<(String, String)>,
    title: String,
    url: String,
    /// The link in the note, and the page it led to.
    link: String,
    home: String,
    /// The user clicked or typed since `home` was loaded: going elsewhere is their doing, before
    /// it is the site's (forwarding, adding a language, …).
    touched: bool,
    /// Ours, so it may be no web address.
    trusted: bool,
    /// Opened for web search: may follow links to other pages.
    free: bool,
    /// The browser ended.
    gone: bool,
    /// The size it was told, and whether it was told to send pictures.
    size: Vec2,
    casting: bool,
    picture: Option<(egui::TextureHandle, Vec2)>,
    /// When its title was last asked for.
    asked: Instant,
    /// Mouse buttons held down on it (bits).
    down: u8,
    /// Last click: when, where and the how manieth in a row.
    click: (f64, egui::Pos2, u32),
}

impl Drop for WebPane {
    fn drop(&mut self) {
        if let Some((target, _)) = &self.page {
            self.remote.close_page(target);
        }
    }
}

/// The same page, maybe another place in it.
fn same_page(a: &str, b: &str) -> bool {
    let page = |u: &'_ str| -> String {
        let u = u.split('#').next().unwrap_or_default();
        u.trim_end_matches('/').to_string()
    };
    page(a) == page(b)
}

impl Notefy {
    /// Show a website in the pane, or in the desktop's browser if none can be shown here.
    pub(crate) fn open_web(&mut self, ctx: &egui::Context, url: &str) {
        self.open_web_pane(ctx, url, false);
    }

    /// Search `query` in the built-in browser pane (or desktop's browser if none can be shown here).
    pub(crate) fn open_web_search(&mut self, ctx: &egui::Context, query: &str) {
        let Some(url) = live::search_url(query) else {
            return;
        };
        self.open_web_pane(ctx, &url, true);
    }

    fn open_web_pane(&mut self, ctx: &egui::Context, url: &str, free: bool) {
        let open = |p: &Pane| matches!(p, Pane::Web(w) if !w.gone && w.free == free && same_page(if free { &w.url } else { &w.link }, url));
        if let Some(i) = self.pdfs.iter().position(open) {
            self.switch_pdf(i);
            return;
        }
        self.start_browser(ctx);
        let Some(b) = &self.browser else {
            ctx.open_url(egui::OpenUrl::new_tab(url));
            return;
        };
        let mut pane = WebPane::new(b.remote.clone(), b.open_page(), url);
        pane.free = free;
        self.pdfs.push(Pane::Web(pane));
        self.switch_pdf(self.pdfs.len() - 1);
    }

    /// Start the browser unless it runs; afterwards there is none if it can't be.
    pub(crate) fn start_browser(&mut self, ctx: &egui::Context) {
        if self.browser.is_none() {
            let wake = ctx.clone();
            self.browser = browser::start(ctx.pixels_per_point(), move || wake.request_repaint());
        }
    }

    /// Take in what the browser sent; without a page to show it ends.
    pub(crate) fn browser_events(&mut self, ctx: &egui::Context) {
        let Some(b) = &self.browser else { return };
        let events: Vec<Event> = b.rx.try_iter().collect();
        let remote = b.remote.clone();
        for e in events {
            let key = match &e {
                Event::Attached { key, .. }
                | Event::Going { key, .. }
                | Event::At { key, .. }
                | Event::Info { key, .. }
                | Event::Frame { key, .. }
                | Event::Closed { key } => *key,
                Event::Copied(_) | Event::Dialog(_) | Event::Gone => 0,
            };
            let at = self
                .pdfs
                .iter()
                .position(|p| matches!(p, Pane::Web(w) if w.key == key));
            let pane = match at {
                Some(i) => match &mut self.pdfs[i] {
                    Pane::Web(w) => Some(w),
                    Pane::Pdf(_) | Pane::Chat => None,
                },
                None => self.guide.as_mut().filter(|w| w.key == key),
            };
            match (e, pane) {
                (
                    Event::Attached {
                        target, session, ..
                    },
                    Some(w),
                ) => w.attached(target, session),
                // closed before it was there
                (Event::Attached { target, .. }, None) => remote.close_page(&target),
                (
                    Event::Going {
                        request,
                        url,
                        redirect,
                        ..
                    },
                    Some(w),
                ) => {
                    if !w.going(&request, &url, redirect) {
                        self.flash(LOCKED);
                    }
                }
                (Event::At { url, .. }, Some(w)) => {
                    if !w.at(&url) {
                        self.flash(LOCKED);
                    }
                }
                (Event::Info { title, url, .. }, Some(w)) => w.info(title, url),
                (
                    Event::Frame {
                        image, size, ack, ..
                    },
                    Some(w),
                ) => {
                    w.tell("Page.screencastFrameAck", json!({ "sessionId": ack }));
                    match &mut w.picture {
                        Some((t, s)) => {
                            t.set(image, egui::TextureOptions::LINEAR);
                            *s = size;
                        }
                        None => {
                            let t = ctx.load_texture("web", image, egui::TextureOptions::LINEAR);
                            w.picture = Some((t, size));
                        }
                    }
                }
                (Event::Closed { .. }, Some(w)) => match at {
                    Some(i) => self.close_pdf(i),
                    None => w.gone = true,
                },
                (Event::Copied(t), _) if !t.is_empty() => ctx.copy_text(t),
                (Event::Dialog(t), _) => self.flash(t.chars().take(200).collect::<String>()),
                (Event::Gone, _) => {
                    if let Some(w) = &mut self.guide {
                        w.gone = true;
                    }
                    for p in &mut self.pdfs {
                        if let Pane::Web(w) = p {
                            w.gone = true;
                        }
                    }
                    self.browser = None;
                }
                _ => {}
            }
        }
        // only the page that is seen sends pictures
        let shown = (!self.pdf_hidden && self.guide.is_none()).then_some(self.pdf_at);
        for (i, p) in self.pdfs.iter_mut().enumerate() {
            if let Pane::Web(w) = p
                && Some(i) != shown
                && std::mem::take(&mut w.casting)
            {
                w.tell("Page.stopScreencast", json!({}));
            }
        }
        let web = |p: &Pane| matches!(p, Pane::Web(_));
        if !self.pdfs.iter().any(web)
            && self.guide.is_none()
            && !self.pdf_leaving.as_ref().is_some_and(web)
        {
            self.browser = None;
        }
    }
}

impl WebPane {
    fn new(remote: Remote, key: u64, url: &str) -> Self {
        Self {
            remote,
            key,
            page: None,
            title: String::new(),
            url: url.into(),
            link: url.into(),
            home: url.into(),
            touched: false,
            trusted: false,
            free: false,
            gone: false,
            size: Vec2::ZERO,
            casting: false,
            picture: None,
            asked: Instant::now(),
            down: 0,
            click: (0.0, pos2(0.0, 0.0), 0),
        }
    }

    /// The user guide, `url` being all of it.
    pub(crate) fn guide(remote: Remote, key: u64, url: &str) -> Self {
        let mut pane = Self::new(remote, key, url);
        pane.trusted = true;
        pane
    }

    pub(crate) fn id(&self) -> egui::Id {
        egui::Id::unique("notefy-web").with(self.key)
    }

    /// The browser ended or closed it.
    pub(crate) fn ended(&self) -> bool {
        self.gone
    }

    pub(crate) fn drawn(&self) -> bool {
        self.picture.is_some()
    }

    #[cfg(test)]
    pub(crate) fn end(&mut self) {
        self.gone = true;
    }

    /// One without a browser.
    #[cfg(test)]
    pub(crate) fn offline(url: &str) -> Self {
        Self::new(Remote::offline(), 0, url)
    }

    pub(crate) fn title(&self) -> &str {
        match self.title.as_str() {
            "" => &self.url,
            t => t,
        }
    }

    fn tell(&self, method: &str, params: Value) {
        if let Some((_, session)) = &self.page {
            self.remote.tell(session, method, params);
        }
    }

    fn attached(&mut self, target: String, session: String) {
        self.page = Some((target, session));
        self.tell("Page.enable", json!({}));
        let on = json!({ "enabled": true });
        self.tell("Emulation.setFocusEmulationEnabled", on); // a blinking cursor
        let pages = json!({ "patterns": [{ "urlPattern": "*", "resourceType": "Document" }] });
        self.tell("Fetch.enable", pages);
        if self.trusted || live::is_web_link(&self.link) {
            self.go(&self.link);
        }
    }

    fn info(&mut self, title: String, url: String) {
        // the empty page every website starts from
        if url.is_empty() || (url == "about:blank" && !self.url.is_empty()) {
            return;
        }
        (self.title, self.url) = (title, url);
    }

    /// Load `url`; of a YouTube video only the player.
    fn go(&self, url: &str) {
        let to = match live::youtube_embed(url) {
            // the player refuses to play (error 153) for a page without a referrer
            Some(player) => json!({ "url": player, "referrer": "https://github.com/" }),
            None => json!({ "url": url }),
        };
        self.tell("Page.navigate", to);
    }

    fn stays(&self, url: &str) -> bool {
        same_page(url, &self.home) || same_page(url, &self.link)
    }

    /// It wants to load `url`: may it?
    fn going(&mut self, request: &str, url: &str, redirect: bool) -> bool {
        let ok =
            live::is_web_link(url) && (self.free || redirect || !self.touched || self.stays(url));
        if ok {
            self.home = url.into();
        }
        if let Some((_, session)) = &self.page {
            match ok {
                true => self.remote.allow(session, request),
                false => self.remote.refuse(session, request),
            }
        }
        ok
    }

    /// It is at `url`, maybe without loading it (its script changed the page): may it be?
    fn at(&mut self, url: &str) -> bool {
        // couldn't be loaded
        if url.starts_with("chrome-error:") {
            return true;
        }
        if self.free || !self.touched || self.stays(url) {
            if live::is_web_link(url) {
                self.home = url.into();
            }
            return true;
        }
        self.touched = false; // what the site does on loading is its own again
        self.go(&self.home);
        false
    }

    /// Draw the bar and the page.
    pub(crate) fn show(&mut self, ui: &mut egui::Ui, p: &Palette) {
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        egui::Panel::top("web-bar")
            .exact_size(36.0)
            .frame(
                egui::Frame::new()
                    .fill(p.bg)
                    .inner_margin(Margin::symmetric(8, 0)),
            )
            .show(ui, |ui| ui.horizontal_centered(|ui| self.bar(ui, p)));
        self.page(ui, p);
    }

    /// Draw the page.
    pub(crate) fn page(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let view = ui.available_rect_before_wrap();
        if self.gone || self.picture.is_none() {
            let text = if self.gone {
                "The browser ended. Close this tab and open the link again."
            } else {
                "Opening…"
            };
            ui.centered_and_justified(|ui| ui.label(RichText::new(text).color(p.muted)));
        }
        if self.gone || self.page.is_none() {
            return;
        }
        let size = view.size().round().max(Vec2::splat(50.0));
        if size != self.size {
            self.size = size;
            self.tell(
                "Emulation.setDeviceMetricsOverride",
                json!({ "width": size.x, "height": size.y, "deviceScaleFactor": 0, "mobile": false }),
            );
        }
        if !std::mem::replace(&mut self.casting, true) {
            self.tell("Page.bringToFront", json!({}));
            let how = json!({ "format": "jpeg", "quality": 85 });
            self.tell("Page.startScreencast", how);
        }
        ui.ctx().request_repaint_after(TITLE_EVERY);
        if self.asked.elapsed() > TITLE_EVERY {
            self.asked = Instant::now();
            if let Some((target, _)) = &self.page {
                self.remote.ask_info(target);
            }
            // drawn before it was told to send pictures: it is told again next time
            if self.picture.is_none() && std::mem::take(&mut self.casting) {
                self.tell("Page.stopScreencast", json!({}));
            }
        }
        if let Some((t, size)) = &self.picture {
            let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
            let at = Rect::from_min_size(view.min, *size);
            ui.painter_at(view).image(t.id(), at, uv, Color32::WHITE);
        }
        let id = self.id();
        let r = ui.interact(view, id, egui::Sense::click_and_drag());
        r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::WebView, true, self.title()));
        self.mouse(ui, &r);
        if r.has_focus() {
            // Tab, arrows and Esc are the page's
            let all = egui::EventFilter {
                tab: true,
                horizontal_arrows: true,
                vertical_arrows: true,
                escape: true,
            };
            ui.memory_mut(|m| m.set_focus_lock_filter(id, all));
            self.keys(ui);
        }
    }

    /// Back (for searches), reload, and the address, which can't be changed.
    fn bar(&mut self, ui: &mut egui::Ui, p: &Palette) {
        if self.free && icon_button(ui, icon::BACK, "Back", false).clicked() {
            self.tell(
                "Runtime.evaluate",
                json!({ "expression": "history.back()" }),
            );
        }
        if icon_button(ui, icon::REFRESH, "Reload (F5)", false).clicked() {
            self.tell("Page.reload", json!({}));
        }
        ui.add_space(6.0);
        let room = ui.available_width();
        let g = truncated(ui, &self.url, 13.5, p.muted, room);
        ui.label(g).on_hover_text(&self.url);
    }

    fn mouse(&mut self, ui: &egui::Ui, r: &egui::Response) {
        use egui::PointerButton as B;
        let (events, mods, now) = ui.input(|i| (i.events.clone(), i.modifiers, i.time));
        let on = r.hovered() && ui.rect_contains_pointer(r.rect);
        let send = |kind: &str, pos: egui::Pos2, more: Value| {
            let at = pos - r.rect.min;
            let mut m = json!({ "type": kind, "x": at.x, "y": at.y, "modifiers": bits(mods) });
            for (k, v) in more.as_object().into_iter().flatten() {
                m[k] = v.clone();
            }
            self.tell("Input.dispatchMouseEvent", m);
        };
        let (mut down, mut click, mut touched) = (self.down, self.click, false);
        for e in &events {
            match e {
                E::PointerMoved(pos) if on || down != 0 => {
                    // held: dragging, e.g. selecting text
                    let held = match down {
                        0 => "none",
                        d if d & 1 != 0 => "left",
                        d if d & 2 != 0 => "right",
                        _ => "middle",
                    };
                    let more = json!({ "button": held, "buttons": down });
                    send("mouseMoved", *pos, more);
                }
                E::PointerButton {
                    pos,
                    button,
                    pressed,
                    ..
                } => {
                    let (name, bit) = match button {
                        B::Primary => ("left", 1),
                        B::Secondary => ("right", 2),
                        B::Middle => ("middle", 4),
                        B::Extra1 | B::Extra2 => continue,
                    };
                    if *pressed && on && r.rect.contains(*pos) {
                        let again = now - click.0 < 0.4 && click.1.distance(*pos) < 5.0;
                        click = (now, *pos, if again { click.2 % 3 + 1 } else { 1 });
                        down |= bit;
                        touched = true;
                        r.request_focus();
                    } else if !*pressed && down & bit != 0 {
                        down &= !bit;
                    } else {
                        continue;
                    }
                    let kind = if *pressed {
                        "mousePressed"
                    } else {
                        "mouseReleased"
                    };
                    let more = json!({ "button": name, "buttons": down, "clickCount": click.2 });
                    send(kind, *pos, more);
                }
                E::MouseWheel {
                    unit,
                    delta,
                    modifiers,
                    ..
                } if on && !modifiers.command => {
                    let px = match unit {
                        egui::MouseWheelUnit::Point => 1.0,
                        egui::MouseWheelUnit::Line => 50.0,
                        egui::MouseWheelUnit::Page => r.rect.height(),
                    };
                    let d = -*delta * px;
                    if let Some(pos) = r.hover_pos() {
                        send("mouseWheel", pos, json!({ "deltaX": d.x, "deltaY": d.y }));
                    }
                }
                _ => {}
            }
        }
        self.touched |= touched;
        (self.down, self.click) = (down, click);
    }

    fn keys(&mut self, ui: &egui::Ui) {
        for e in ui.input(|i| i.events.clone()) {
            self.touched |= matches!(
                e,
                E::Text(_) | E::Paste(_) | E::Cut | E::Ime(_) | E::Key { pressed: true, .. }
            );
            match e {
                E::Text(t) => self.typed(&t),
                E::Paste(t) | E::Ime(egui::ImeEvent::Commit(t)) => {
                    self.tell("Input.insertText", json!({ "text": t }));
                }
                E::Copy | E::Cut => {
                    if let Some((_, session)) = &self.page {
                        self.remote.copy(session);
                    }
                    if matches!(e, E::Cut) {
                        self.tell(
                            "Input.dispatchKeyEvent",
                            json!({ "type": "rawKeyDown", "key": "x", "code": "KeyX", "modifiers": 2,
                                "windowsVirtualKeyCode": 88, "commands": ["cut"] }),
                        );
                    }
                }
                E::Key {
                    key: Key::F5,
                    pressed: true,
                    ..
                } => self.tell("Page.reload", json!({})),
                E::Key {
                    key,
                    pressed,
                    modifiers,
                    ..
                } => {
                    if let Some(m) = key_event(key, pressed, modifiers) {
                        self.tell("Input.dispatchKeyEvent", m);
                    }
                }
                _ => {}
            }
        }
    }

    /// Characters, as the key presses sites listen to.
    fn typed(&self, text: &str) {
        for c in text.chars() {
            let code = match c.to_ascii_uppercase() {
                u if u.is_ascii_alphanumeric() || u == ' ' => u as u32,
                _ => 0,
            };
            let c = c.to_string();
            for kind in ["keyDown", "keyUp"] {
                let mut m = json!({ "type": kind, "key": c, "windowsVirtualKeyCode": code });
                if kind == "keyDown" {
                    m["text"] = c.as_str().into();
                }
                self.tell("Input.dispatchKeyEvent", m);
            }
        }
    }
}

/// Modifier keys the way the browser wants them.
fn bits(m: egui::Modifiers) -> u8 {
    m.alt as u8 | (m.command as u8) << 1 | (m.shift as u8) << 3
}

/// A key that types nothing (those arrive as text), or one with Ctrl.
fn key_event(key: Key, pressed: bool, m: egui::Modifiers) -> Option<Value> {
    let code = match key {
        Key::Backspace => 8,
        Key::Tab => 9,
        Key::Enter => 13,
        Key::Escape => 27,
        Key::PageUp => 33,
        Key::PageDown => 34,
        Key::End => 35,
        Key::Home => 36,
        Key::ArrowLeft => 37,
        Key::ArrowUp => 38,
        Key::ArrowRight => 39,
        Key::ArrowDown => 40,
        Key::Delete => 46,
        _ => {
            let letter = key.name().as_bytes();
            if !m.command || letter.len() != 1 || !letter[0].is_ascii_alphabetic() {
                return None;
            }
            letter[0] as u32
        }
    };
    let name = match key {
        Key::ArrowLeft => "ArrowLeft".into(),
        Key::ArrowRight => "ArrowRight".into(),
        Key::ArrowUp => "ArrowUp".into(),
        Key::ArrowDown => "ArrowDown".into(),
        Key::PageUp => "PageUp".into(),
        Key::PageDown => "PageDown".into(),
        _ if code >= 65 => key.name().to_lowercase(),
        _ => key.name().to_string(),
    };
    let kind = match (pressed, key) {
        (false, _) => "keyUp",
        (true, Key::Enter) => "keyDown",
        (true, _) => "rawKeyDown",
    };
    let code_name = if code >= 65 {
        format!("Key{}", key.name())
    } else {
        name.clone()
    };
    let mut e = json!({ "type": kind, "key": name, "code": code_name,
        "windowsVirtualKeyCode": code, "modifiers": bits(m) });
    if kind == "keyDown" {
        e["text"] = "\r".into();
    }
    Some(e)
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::Modifiers as M;

    #[test]
    fn keys_for_the_browser() {
        let enter = key_event(Key::Enter, true, M::NONE).unwrap();
        assert_eq!(
            (&enter["key"], &enter["text"]),
            (&json!("Enter"), &json!("\r"))
        );
        let left = key_event(Key::ArrowLeft, true, M::SHIFT).unwrap();
        assert_eq!(
            (&left["key"], &left["modifiers"]),
            (&json!("ArrowLeft"), &json!(8))
        );
        let all = key_event(Key::A, true, M::COMMAND).unwrap();
        assert_eq!((&all["code"], &all["key"]), (&json!("KeyA"), &json!("a")));
        assert!(key_event(Key::A, true, M::NONE).is_none()); // comes as text
        let up = key_event(Key::Enter, false, M::NONE).unwrap();
        assert!(up["type"] == "keyUp" && up["text"].is_null());
    }

    #[test]
    fn search_tabs_allow_following_results() {
        let mut locked = WebPane::offline("https://duckduckgo.com/?q=rust");
        locked.touched = true;
        assert!(!locked.going("r1", "https://rust-lang.org/", false));
        assert!(!locked.at("https://rust-lang.org/"));

        let mut search = WebPane::offline("https://duckduckgo.com/?q=rust");
        search.free = true;
        search.touched = true;
        assert!(search.going("r2", "https://rust-lang.org/", false));
        assert!(search.at("https://rust-lang.org/"));
        assert!(!search.going("r3", "file:///etc/passwd", false));
    }

    /// With a real browser: `cargo test -- --ignored website`.
    #[test]
    #[ignore = "needs an installed Chromium"]
    fn website_is_shown_and_used() {
        use std::io::{Read, Write};
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/go", server.local_addr().unwrap());
        let home = url.trim_end_matches("go").to_string();
        let asked = Arc::new(Mutex::new(Vec::<String>::new()));
        let pages = asked.clone();
        std::thread::spawn(move || {
            for s in server.incoming() {
                let mut s = s.unwrap();
                let mut buf = [0; 4096];
                let n = s.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).into_owned();
                if req.starts_with("GET /go") {
                    let _ = write!(
                        s,
                        "HTTP/1.1 302 Found\r\nLocation: /\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    );
                    continue;
                }
                if !req.starts_with("GET / ") {
                    let path = req.split(' ').nth(1).unwrap_or_default();
                    asked.lock().unwrap().push(path.to_string());
                }
                let body = "<title>one</title><body style='margin:0;background:#f00'>\
                    <style>input,a,button{display:block;width:300px;height:100px}</style>\
                    <input oninput='document.title=value'>\
                    <a target=_blank rel=noopener href=/two>new tab</a>\
                    <a href=/three>link</a>\
                    <button onclick=\"history.pushState(0,'','/four');document.title='four'\">x</button>\
                    <a href='#five' onclick=\"document.title='five'\">here</a>";
                let head = "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nConnection: close\r\n";
                let _ = write!(s, "{head}Content-Length: {}\r\n\r\n{body}", body.len());
            }
        });
        let root = std::env::temp_dir().join(format!("notefy-web-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let mut app = Notefy::with_vault(root.clone());
        let ctx = egui::Context::default();
        crate::theme::install_fonts(&ctx);
        let run = |app: &mut Notefy, events: Vec<E>| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(
                    pos2(0.0, 0.0),
                    egui::vec2(1400.0, 900.0),
                )),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| app.pdf_pane(ui));
            out.textures_delta.clear(); // egui panics on unhandled ones
            std::thread::sleep(Duration::from_millis(20));
        };
        fn web(app: &Notefy) -> &WebPane {
            match &app.pdfs[app.pdf_at] {
                Pane::Web(w) => w,
                Pane::Pdf(_) | Pane::Chat => panic!("no website"),
            }
        }
        let until = |app: &mut Notefy, what: &str, ok: &dyn Fn(&Notefy) -> bool| {
            for _ in 0..500 {
                run(app, vec![]);
                if ok(app) {
                    return;
                }
            }
            panic!(
                "{what}: {:?}",
                app.pdfs.iter().map(Pane::title).collect::<Vec<_>>()
            );
        };
        app.open_web(&ctx, &url);
        until(&mut app, "shown", &|a| {
            web(a).title == "one" && web(a).picture.is_some() && web(a).size.x > 300.0
        });
        // the page's top left corner, under the tabs and the bar
        let at = |app: &Notefy, y: f32| pos2(1400.0 - web(app).size.x + 50.0, 76.0 + y);
        let click = |app: &mut Notefy, pos| {
            run(app, vec![E::PointerMoved(pos)]);
            for pressed in [true, false] {
                let e = E::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: M::NONE,
                };
                run(app, vec![e]);
            }
        };
        let pos = at(&app, 50.0);
        click(&mut app, pos);
        run(&mut app, vec![E::Text("hé".into())]);
        run(&mut app, vec![E::Paste("llo".into())]);
        until(&mut app, "typed", &|a| web(a).title == "héllo");
        let backspace = E::Key {
            key: Key::Backspace,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: M::NONE,
        };
        run(&mut app, vec![backspace]);
        until(&mut app, "deleted", &|a| web(a).title == "héll");

        // a place in the same page is fine
        let pos = at(&app, 450.0);
        click(&mut app, pos);
        until(&mut app, "same page", &|a| {
            web(a).title == "five" && web(a).url.ends_with("#five")
        });

        // other pages aren't: new tab, link, changed by a script
        for (y, title) in [(150.0, "five"), (250.0, "five"), (350.0, "one")] {
            let pos = at(&app, y);
            click(&mut app, pos);
            for _ in 0..100 {
                run(&mut app, vec![]);
            }
            let w = web(&app);
            assert!(same_page(&w.url, &home), "{y}: {}", w.url);
            assert_eq!((app.pdfs.len(), w.title.as_str()), (1, title), "{y}");
        }
        assert_eq!(app.status, LOCKED);
        let asked = pages.lock().unwrap().clone();
        assert!(
            !asked.iter().any(|p| p == "/three" || p == "/four"),
            "{asked:?}"
        );

        // and it still works after all that
        let pos = at(&app, 50.0);
        click(&mut app, pos);
        run(&mut app, vec![E::Text("z".into())]);
        until(&mut app, "typed again", &|a| web(a).title.contains('z'));
        app.open_web(&ctx, &url); // open already
        assert_eq!((app.pdfs.len(), app.pdf_at), (1, 0));

        // the browser ends with its last page
        app.close_pdf(0);
        until(&mut app, "ended", &|a| a.browser.is_none());
        app.dirty = false;
        fs::remove_dir_all(&root).unwrap();
    }
}
