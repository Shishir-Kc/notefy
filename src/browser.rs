//! Runs the installed Chromium (or Chrome, Edge, …) without a window: its pages arrive as
//! pictures, mouse and keys are sent to it (DevTools protocol over a private pipe, so no other
//! program or website can reach it). No UI.

use base64::Engine;
use eframe::egui::{ColorImage, Vec2, vec2};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs,
    io::{BufRead, BufReader, Write},
    path::PathBuf,
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc::{Receiver, Sender, channel},
    },
    thread,
};

pub(crate) enum Event {
    /// Page `key` is there and can be talked to.
    Attached {
        key: u64,
        target: String,
        session: String,
    },
    /// Page `key` wants to go to `url`, and waits: `Remote::allow` or `Remote::refuse`.
    Going {
        key: u64,
        request: String,
        url: String,
        /// The server it was allowed to ask sent it there.
        redirect: bool,
    },
    /// Page `key` is at `url` now.
    At { key: u64, url: String },
    /// Page `key` has this title and address now.
    Info {
        key: u64,
        title: String,
        url: String,
    },
    /// What page `key` looks like, its size in points; the next one comes after `ack`.
    Frame {
        key: u64,
        image: ColorImage,
        size: Vec2,
        ack: i64,
    },
    /// The text to copy.
    Copied(String),
    /// A page showed this message.
    Dialog(String),
    /// Page `key` closed itself.
    Closed { key: u64 },
    /// The browser ended.
    Gone,
}

// What an answer is for: the low bits of a message's id, the rest is the page's key.
const CREATE: u64 = 0;
const ATTACH: u64 = 1;
const IGNORE: u64 = 2;
const COPY: u64 = 3;
const INFO: u64 = 4;

/// Sends messages to the browser; an empty one ends it.
#[derive(Clone)]
pub(crate) struct Remote(Sender<Vec<u8>>);

impl Remote {
    #[cfg(test)]
    pub(crate) fn offline() -> Self {
        Self(channel().0)
    }

    fn send(&self, id: u64, session: Option<&str>, method: &str, params: Value) {
        let mut msg = json!({ "id": id, "method": method, "params": params });
        if let Some(s) = session {
            msg["sessionId"] = s.into();
        }
        let _ = self.0.send(msg.to_string().into_bytes());
    }

    /// Tell a page something.
    pub(crate) fn tell(&self, session: &str, method: &str, params: Value) {
        self.send(IGNORE, Some(session), method, params);
    }

    /// Let a page go where it wants (`Event::Going`).
    pub(crate) fn allow(&self, session: &str, request: &str) {
        let params = json!({ "requestId": request });
        self.tell(session, "Fetch.continueRequest", params);
    }

    /// Keep it where it is.
    pub(crate) fn refuse(&self, session: &str, request: &str) {
        let params = json!({ "requestId": request, "errorReason": "Aborted" });
        self.tell(session, "Fetch.failRequest", params);
    }

    pub(crate) fn close_page(&self, target: &str) {
        let params = json!({ "targetId": target });
        self.send(IGNORE, None, "Target.closeTarget", params);
    }

    /// Ask for a page's title and address (`Event::Info`); the browser doesn't tell new titles.
    pub(crate) fn ask_info(&self, target: &str) {
        let params = json!({ "targetId": target });
        self.send(INFO, None, "Target.getTargetInfo", params);
    }

    /// Ask for the text selected in a page (`Event::Copied`).
    pub(crate) fn copy(&self, session: &str) {
        const JS: &str = "(() => { const e = document.activeElement; \
            return (e && e.type !== 'password' && typeof e.selectionStart === 'number' \
            && e.value.slice(e.selectionStart, e.selectionEnd)) || String(getSelection()) })()";
        let params = json!({ "expression": JS, "returnByValue": true });
        self.send(COPY, Some(session), "Runtime.evaluate", params);
    }
}

/// The running browser; dropping it ends it.
pub(crate) struct Browser {
    pub(crate) remote: Remote,
    pub(crate) rx: Receiver<Event>,
    next: AtomicU64,
}

impl Drop for Browser {
    fn drop(&mut self) {
        let _ = self.remote.0.send(vec![]);
    }
}

impl Browser {
    /// Open an empty page, reported as `Attached` with the returned key.
    pub(crate) fn open_page(&self) -> u64 {
        let key = self.next.fetch_add(1, Ordering::Relaxed);
        // a window of its own: a page behind another isn't drawn
        let params = json!({ "url": "about:blank", "newWindow": true });
        self.remote
            .send(key << 3 | CREATE, None, "Target.createTarget", params);
        key
    }
}

/// The browser to run (`None` = none installed).
// shortcut: Linux only; Windows needs handles passed another way, its links open in the desktop's browser
fn find() -> Option<PathBuf> {
    const NAMES: [&str; 10] = [
        "chromium",
        "chromium-browser",
        "google-chrome-stable",
        "google-chrome",
        "brave",
        "brave-browser",
        "microsoft-edge-stable",
        "microsoft-edge",
        "vivaldi-stable",
        "vivaldi",
    ];
    if !cfg!(target_os = "linux") {
        return None;
    }
    let path = std::env::var_os("PATH")?;
    let dirs: Vec<PathBuf> = std::env::split_paths(&path).collect();
    NAMES
        .iter()
        .find_map(|n| dirs.iter().map(|d| d.join(n)).find(|p| p.is_file()))
}

/// A profile (logins, cookies) no other Notefy is using, and the lock on it.
fn profile() -> std::io::Result<(PathBuf, fs::File)> {
    let base = std::env::var("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| crate::config::home().join(".local/share"))
        .join("notefy");
    fs::create_dir_all(&base)?;
    for n in 1..100 {
        let lock = fs::File::create(base.join(format!("browser{n}.lock")))?;
        match lock.try_lock() {
            Ok(()) => return Ok((base.join(format!("browser{n}")), lock)),
            Err(fs::TryLockError::WouldBlock) => {}
            Err(fs::TryLockError::Error(e)) => return Err(e),
        }
    }
    Err(std::io::Error::other("too many browsers are running"))
}

/// Start the browser, drawing `scale` pixels per point; `wake` is called after each event
/// (repaint). `None` = there is none, or it can't be started.
pub(crate) fn start(scale: f32, wake: impl Fn() + Send + 'static) -> Option<Browser> {
    let exe = find()?;
    let (dir, lock) = profile().ok()?;
    let mut child = Command::new("sh")
        // the browser talks over files 3 and 4
        .args(["-c", "exec \"$@\" 3<&0 4>&1 </dev/null >/dev/null", "sh"])
        .arg(exe)
        .args([
            "--headless=new",
            "--remote-debugging-pipe",
            "--no-startup-window",
            "--no-first-run",
            "--disable-extensions",
        ])
        .arg(format!("--force-device-scale-factor={scale}"))
        .arg(format!("--user-data-dir={}", dir.display()))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let (mut to, from) = (child.stdin.take()?, child.stdout.take()?);
    let (tx, out) = channel::<Vec<u8>>();
    thread::spawn(move || {
        for mut msg in out {
            if msg.is_empty() {
                return; // closes the pipe, which ends the browser
            }
            msg.push(0);
            if to.write_all(&msg).is_err() {
                return;
            }
        }
    });
    let remote = Remote(tx);
    let next = AtomicU64::new(1);
    remote.send(
        IGNORE,
        None,
        "Target.setDiscoverTargets",
        json!({ "discover": true }),
    );
    remote.send(
        IGNORE,
        None,
        "Browser.setDownloadBehavior",
        json!({ "behavior": "deny" }),
    );
    let (events, rx) = channel();
    let mut reader = Reader {
        remote: remote.clone(),
        targets: HashMap::new(),
        sessions: HashMap::new(),
    };
    thread::spawn(move || {
        let mut from = BufReader::new(from);
        let mut msg = vec![];
        while let Ok(1..) = from.read_until(0, &mut msg) {
            msg.pop();
            if let Ok(m) = serde_json::from_slice(&msg)
                && let Some(e) = reader.take(&m)
            {
                let _ = events.send(e);
                wake();
            }
            msg.clear();
        }
        let _ = child.wait();
        drop(lock);
        let _ = events.send(Event::Gone);
        wake();
    });
    Some(Browser { remote, rx, next })
}

/// Understands what the browser says.
struct Reader {
    remote: Remote,
    /// Keys of the pages by their target and their session.
    targets: HashMap<String, u64>,
    sessions: HashMap<String, u64>,
}

impl Reader {
    /// Know `target` as page `key`, and ask to talk to it.
    fn attach(&mut self, key: u64, target: &str) {
        self.targets.insert(target.into(), key);
        let params = json!({ "targetId": target, "flatten": true });
        self.remote
            .send(key << 3 | ATTACH, None, "Target.attachToTarget", params);
    }

    fn info(&self, info: &Value) -> Option<Event> {
        Some(Event::Info {
            key: *self.targets.get(info["targetId"].as_str()?)?,
            title: info["title"].as_str()?.into(),
            url: info["url"].as_str()?.into(),
        })
    }

    fn take(&mut self, m: &Value) -> Option<Event> {
        let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
        if let Some(id) = m["id"].as_u64() {
            let (key, result) = (id >> 3, &m["result"]);
            match id & 7 {
                CREATE => self.attach(key, result["targetId"].as_str()?),
                ATTACH => {
                    let session = result["sessionId"].as_str()?.to_string();
                    let target = self.targets.iter().find(|(_, k)| **k == key)?.0.clone();
                    self.sessions.insert(session.clone(), key);
                    return Some(Event::Attached {
                        key,
                        target,
                        session,
                    });
                }
                COPY => return Some(Event::Copied(text(&result["result"]["value"]))),
                INFO => return self.info(&result["targetInfo"]),
                _ => {}
            }
            return None;
        }
        let params = &m["params"];
        let info = &params["targetInfo"];
        match m["method"].as_str()? {
            "Target.targetCreated" if info["type"] == "page" => {
                // opened by one of ours: only the page of the link is shown
                self.targets.get(info["openerId"].as_str()?)?;
                self.remote.close_page(info["targetId"].as_str()?);
                None
            }
            "Fetch.requestPaused" => {
                let session = m["sessionId"].as_str()?;
                let key = *self.sessions.get(session)?;
                let request = params["requestId"].as_str()?;
                // a page's main frame has its target's id; what is embedded in it loads
                if self.targets.get(params["frameId"].as_str()?) != Some(&key) {
                    self.remote.allow(session, request);
                    return None;
                }
                Some(Event::Going {
                    key,
                    request: request.into(),
                    url: text(&params["request"]["url"]),
                    redirect: params["redirectedRequestId"].is_string(),
                })
            }
            "Page.frameNavigated" => Some(Event::At {
                key: *self.targets.get(params["frame"]["id"].as_str()?)?,
                url: text(&params["frame"]["url"]),
            }),
            "Page.navigatedWithinDocument" => Some(Event::At {
                key: *self.targets.get(params["frameId"].as_str()?)?,
                url: text(&params["url"]),
            }),
            "Target.targetInfoChanged" => self.info(info),
            "Target.targetDestroyed" => {
                let key = self.targets.remove(params["targetId"].as_str()?)?;
                self.sessions.retain(|_, k| *k != key);
                Some(Event::Closed { key })
            }
            "Page.screencastFrame" => {
                let session = m["sessionId"].as_str()?;
                let key = *self.sessions.get(session)?;
                let ack = params["sessionId"].as_i64()?;
                let meta = &params["metadata"];
                let len = |v: &Value| v.as_f64().map(|v| v as f32);
                let size = len(&meta["deviceWidth"]).zip(len(&meta["deviceHeight"]));
                let Some((image, (w, h))) = picture(params["data"].as_str()?).zip(size) else {
                    let params = json!({ "sessionId": ack });
                    self.remote.tell(session, "Page.screencastFrameAck", params);
                    return None;
                };
                Some(Event::Frame {
                    key,
                    image,
                    size: vec2(w, h),
                    ack,
                })
            }
            // it would wait for an answer forever
            // shortcut: questions are answered with no; ask the user once a site needs it
            "Page.javascriptDialogOpening" => {
                let accept = !matches!(params["type"].as_str()?, "confirm" | "prompt");
                let answer = json!({ "accept": accept });
                let session = m["sessionId"].as_str()?;
                self.remote
                    .tell(session, "Page.handleJavaScriptDialog", answer);
                Some(Event::Dialog(text(&params["message"])))
            }
            _ => None,
        }
    }
}

/// A JPEG in base64.
fn picture(data: &str) -> Option<ColorImage> {
    use zune_jpeg::zune_core::bytestream::ZCursor;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data)
        .ok()?;
    let mut jpeg = zune_jpeg::JpegDecoder::new(ZCursor::new(&bytes));
    let pixels = jpeg.decode().ok()?;
    let (w, h) = jpeg.dimensions()?;
    (pixels.len() == w * h * 3).then(|| ColorImage::from_rgb([w, h], &pixels))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn understands_the_browser() {
        let (tx, sent) = channel();
        let mut r = Reader {
            remote: Remote(tx),
            targets: HashMap::new(),
            sessions: HashMap::new(),
        };
        let says = |r: &mut Reader, m: Value| r.take(&m);
        let next = || -> Value { serde_json::from_slice(&sent.try_recv().unwrap()).unwrap() };

        // page 7 was created: attach to it
        assert!(
            says(
                &mut r,
                json!({"id": 7 << 3 | CREATE, "result": {"targetId": "T"}})
            )
            .is_none()
        );
        let attach = next();
        assert_eq!(attach["method"], "Target.attachToTarget");
        let e = says(
            &mut r,
            json!({"id": attach["id"], "result": {"sessionId": "S"}}),
        );
        assert!(
            matches!(e, Some(Event::Attached { key: 7, target, session })
            if target == "T" && session == "S")
        );

        // a page it opened is closed; others are none of ours
        let opened = |opener: &str| {
            json!({"method": "Target.targetCreated", "params": {"targetInfo":
            {"type": "page", "targetId": "P", "openerId": opener}}})
        };
        assert!(says(&mut r, opened("?")).is_none() && sent.try_recv().is_err());
        assert!(says(&mut r, opened("T")).is_none());
        let close = next();
        assert_eq!(close["method"], "Target.closeTarget");
        assert_eq!(close["params"]["targetId"], "P");

        // going somewhere is asked for, loading something embedded isn't
        let going = |frame: &str| {
            json!({"method": "Fetch.requestPaused", "sessionId": "S", "params":
            {"requestId": "R", "frameId": frame, "request": {"url": "https://a.b"}}})
        };
        assert!(says(&mut r, going("embedded")).is_none());
        assert_eq!(next()["method"], "Fetch.continueRequest");
        assert!(matches!(says(&mut r, going("T")),
            Some(Event::Going { key: 7, url, redirect: false, .. }) if url == "https://a.b"));
        assert!(sent.try_recv().is_err());

        // a broken picture is skipped, but the next one is asked for
        let frame = json!({"method": "Page.screencastFrame", "sessionId": "S", "params":
            {"data": "AAAA", "sessionId": 3, "metadata": {"deviceWidth": 1, "deviceHeight": 1}}});
        assert!(says(&mut r, frame).is_none());
        assert_eq!(next()["params"]["sessionId"], 3);

        let ask = json!({"method": "Page.javascriptDialogOpening", "sessionId": "S",
            "params": {"type": "confirm", "message": "Sure?"}});
        assert!(matches!(says(&mut r, ask), Some(Event::Dialog(t)) if t == "Sure?"));
        assert_eq!(next()["params"]["accept"], false);

        let gone = json!({"method": "Target.targetDestroyed", "params": {"targetId": "T"}});
        assert!(matches!(says(&mut r, gone), Some(Event::Closed { key: 7 })));
        assert!(r.sessions.is_empty());
        assert!(says(&mut r, json!({"nonsense": 1})).is_none());
    }
}
