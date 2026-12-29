//! Cloud copy of the vault on the Notefy backend (`backend/`: Cloudflare Worker + Backblaze B2)
//! and share links. All network calls run on one worker thread: the UI sends `Job`s and polls
//! `Event`s. No UI code here.

use crate::{
    config::config_file,
    live,
    vault::{find_image, vault_files},
};
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::mpsc::{Receiver, Sender, channel},
    time::{Duration, UNIX_EPOCH},
};

/// Config file, written by `redeem`: the token, then the API addresses (see `Access::parse`).
/// No file = cloud off.
const CONFIG: &str = "cloud";

/// Where invitation codes are checked; `NOTEFY_BACKEND` overrides it (local testing).
const BACKEND: &str = "https://notefy.shishirkhatri.com.np";

/// Error when the token no longer works: the app then asks for a code again.
pub(crate) const REFUSED: &str = "The server refused access: enter a new invitation code";

/// What an invitation code unlocks: a personal token and the addresses it works at.
#[derive(Clone, Debug, PartialEq)]
struct Access {
    token: String,
    upload: String,
    download: String,
    shares: String,
    /// Share links are `<links>/<id>/`.
    links: String,
}

impl Access {
    /// One value per line: token, upload, download, shares, links.
    fn parse(text: &str) -> Option<Self> {
        let mut lines = text.lines().map(|l| l.trim().to_string());
        let a = Self {
            token: lines.next()?,
            upload: lines.next()?,
            download: lines.next()?,
            shares: lines.next()?,
            links: lines.next()?,
        };
        (!a.token.is_empty() && a.urls().iter().all(|u| secure(u))).then_some(a)
    }

    fn urls(&self) -> [&String; 4] {
        [&self.upload, &self.download, &self.shares, &self.links]
    }

    /// The backend's answer to a code. Addresses outside `base` are refused: the token would
    /// be sent there.
    fn from_reply(base: &str, v: &Value) -> Option<Self> {
        let api = |k: &str| Some(v["api"][k].as_str()?.to_string());
        let a = Self {
            token: v["token"].as_str()?.into(),
            upload: api("upload")?,
            download: api("download")?,
            shares: api("shares")?,
            links: api("links")?,
        };
        let own = |u: &&String| u.starts_with(&format!("{base}/"));
        let one_line = |s: &&String| !s.contains(char::is_whitespace);
        let ok = !a.token.is_empty()
            && a.urls().iter().all(own)
            && a.urls().iter().all(one_line)
            && one_line(&&a.token);
        ok.then_some(a)
    }

    /// Save for the next start, readable only by this user.
    fn save(&self, file: &Path) -> std::io::Result<()> {
        use std::io::Write;
        if let Some(dir) = file.parent() {
            fs::create_dir_all(dir)?;
        }
        // written next to it and moved over, so a failed write keeps the old token
        let tmp = file.with_extension("new");
        let _ = fs::remove_file(&tmp);
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
        let mut f = opts.open(&tmp)?;
        writeln!(f, "{}", self.token)?;
        for u in self.urls() {
            writeln!(f, "{u}")?;
        }
        f.sync_all()?;
        fs::rename(&tmp, file)
    }
}

/// Tokens and codes only travel encrypted (plain http just to this computer, for testing).
fn secure(url: &str) -> bool {
    let local = |h: &str| {
        url == h || url.starts_with(&format!("{h}:")) || url.starts_with(&format!("{h}/"))
    };
    url.starts_with("https://") || local("http://localhost") || local("http://127.0.0.1")
}

pub(crate) fn agent() -> ureq::Agent {
    ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(60)))
            .build(),
    )
}

/// Have the backend check an invitation code and save the access it grants. Blocks.
pub(crate) fn redeem(code: &str) -> Result<(), String> {
    let base = std::env::var("NOTEFY_BACKEND").unwrap_or_else(|_| BACKEND.into());
    let base = base.trim_end_matches('/');
    if !secure(base) {
        return Err("The backend address must use https".into());
    }
    let body = serde_json::json!({ "code": code.trim() }).to_string();
    let mut r = agent()
        .post(format!("{base}/invite"))
        .header("content-type", "application/json")
        .send(body.as_bytes())
        .map_err(|e| format!("Server unreachable: {e}"))?;
    match r.status().as_u16() {
        200 => {}
        403 => return Err("This code is wrong, already used or expired".into()),
        429 => return Err("Too many tries, wait a minute".into()),
        s => return Err(format!("The server couldn't check the code ({s})")),
    }
    let reply: Value = serde_json::from_str(&read(&mut r)?).map_err(|e| e.to_string())?;
    Access::from_reply(base, &reply)
        .ok_or("Bad reply from the server")?
        .save(&config_file(CONFIG))
        .map_err(|e| format!("Code accepted, but saving the access failed: {e}"))
}

/// A share link as the backend lists it.
#[derive(Clone)]
pub(crate) struct ShareInfo {
    pub(crate) id: String,
    /// Shared file relative to the vault (`/`-separated), or "" for the whole vault.
    pub(crate) path: String,
    pub(crate) edit: bool,
    /// Unix seconds when the link stops working (0 = never).
    pub(crate) expires: u64,
    /// Access code ("" = anyone with the link).
    pub(crate) code: String,
    pub(crate) url: String,
}

pub(crate) enum Job {
    /// Upload a vault file; `force` replaces it even if it has unseen web edits.
    Push {
        vault: PathBuf,
        path: PathBuf,
        force: bool,
    },
    Delete {
        vault: PathBuf,
        path: PathBuf,
    },
    /// Check a note for edits made on the web, which older versions allowed.
    Pull {
        vault: PathBuf,
        path: PathBuf,
    },
    /// Upload the note and its images (`Some`) or every vault file (`None`), then create a link for it.
    Share {
        vault: PathBuf,
        path: Option<PathBuf>,
        edit: bool,
        code: bool,
        /// Seconds until the link expires (0 = never).
        expires_in: u64,
    },
    ListShares {
        vault: PathBuf,
    },
    /// Show `text` on the open pages of these links to the note, before it is saved.
    Live {
        vault: PathBuf,
        path: PathBuf,
        links: Vec<String>,
        text: String,
    },
    Unshare {
        vault: PathBuf,
        id: String,
    },
    /// Copy what someone else's share link shows into `<vault>/Downloads/`.
    Download {
        vault: PathBuf,
        link: String,
        code: String,
    },
    /// Send a downloaded note, as it is on disk, to its owner.
    SendReview {
        vault: PathBuf,
        path: PathBuf,
        message: String,
    },
    ListReviews {
        vault: PathBuf,
    },
    DropReview {
        vault: PathBuf,
        id: String,
    },
}

/// An edit of one of our notes, sent by someone who downloaded it.
pub(crate) struct Review {
    pub(crate) id: String,
    /// The note, relative to the vault.
    pub(crate) path: String,
    /// Who sent it: the name they gave and their message, and a mark only they get.
    pub(crate) message: String,
    pub(crate) by: String,
    pub(crate) text: String,
    /// Our file's time stamp when they downloaded it.
    pub(crate) base_mtime: String,
    /// Unix seconds when it was sent.
    pub(crate) created: u64,
}

pub(crate) enum Event {
    /// `path` was edited in the browser: the web text and the app file time it started from.
    WebEdit {
        path: PathBuf,
        text: String,
        base_mtime: String,
    },
    /// A link was just created.
    Created(ShareInfo),
    /// Live text was sent, to this many open pages.
    Live(u64),
    /// All links of the vault (after listing, creating or deleting).
    Shares(Vec<ShareInfo>),
    /// A download is complete, in this folder.
    Downloaded(PathBuf),
    ReviewSent,
    /// All edits of the vault's notes that wait for an answer.
    Reviews(PathBuf, Vec<Review>),
    Error(String),
}

/// Handle to the worker thread; dropping it stops the thread.
pub(crate) struct Cloud {
    tx: Sender<Job>,
    rx: Receiver<Event>,
}

impl Cloud {
    /// Start the worker if the config file exists; `wake` is called after each event (repaint).
    pub(crate) fn from_config(wake: impl Fn() + Send + 'static) -> Option<Self> {
        let cfg = fs::read_to_string(config_file(CONFIG)).ok()?;
        let api = Api {
            access: Access::parse(&cfg)?,
            agent: agent(),
        };
        let (tx, jobs) = channel();
        let (out, rx) = channel();
        std::thread::spawn(move || {
            while let Ok(job) = jobs.recv() {
                let events = api.run(job).unwrap_or_else(|e| vec![Event::Error(e)]);
                for ev in events {
                    if out.send(ev).is_err() {
                        return;
                    }
                }
                wake();
            }
        });
        Some(Self { tx, rx })
    }

    pub(crate) fn send(&self, job: Job) {
        let _ = self.tx.send(job);
    }

    pub(crate) fn poll(&self) -> Option<Event> {
        self.rx.try_recv().ok()
    }
}

struct Api {
    access: Access,
    agent: ureq::Agent,
}

type Resp = ureq::http::Response<ureq::Body>;

impl Api {
    fn run(&self, job: Job) -> Result<Vec<Event>, String> {
        Ok(match job {
            Job::Push { vault, path, force } => {
                self.push(&vault, &path, force)?.into_iter().collect()
            }
            Job::Pull { vault, path } => self.pull(&vault, &path)?.into_iter().collect(),
            Job::Delete { vault, path } => {
                let r = self.call(self.agent.delete(file_url(
                    &self.access.upload,
                    &vault,
                    &path,
                )?))?;
                check(&r, "Cloud delete", &path)?;
                vec![]
            }
            Job::Share {
                vault,
                path,
                edit,
                code,
                expires_in,
            } => {
                if path
                    .as_ref()
                    .is_some_and(|p| download_of(&vault, p).is_some())
                {
                    return Err("Downloaded notes can't be shared, send them for review".into());
                }
                // shortcut: re-uploads every file on each vault share; compare times first if vaults get big
                let files = path
                    .clone()
                    .map_or_else(|| vault_files(&vault), |p| with_images(&vault, p));
                let mut events = vec![];
                for f in &files {
                    events.extend(self.push(&vault, f, false)?);
                }
                let rel = match &path {
                    Some(p) => rel_key(&vault, p).ok_or("Note is outside the vault")?,
                    None => String::new(),
                };
                let body = serde_json::json!({
                    "vault": vault_name(&vault), "path": rel, "edit": edit, "code": code, "expires_in": expires_in,
                });
                let mut r = self.call_body(
                    self.agent
                        .post(&self.access.shares)
                        .header("content-type", "application/json"),
                    body.to_string().into_bytes(),
                )?;
                check(&r, "Creating the link", &vault)?;
                let v: Value = serde_json::from_str(&read(&mut r)?).map_err(|e| e.to_string())?;
                events.push(Event::Created(
                    self.share_info(&v).ok_or("Bad reply from cloud")?,
                ));
                events.push(Event::Shares(self.list(&vault)?));
                events
            }
            Job::ListShares { vault } => vec![Event::Shares(self.list(&vault)?)],
            Job::Live {
                vault,
                path,
                links,
                text,
            } => {
                // a failure isn't told: the note is saved and uploaded as always
                let send = |id: &String| self.live(&vault, &path, id, &text).unwrap_or(0);
                vec![Event::Live(links.iter().map(send).sum())]
            }
            Job::Unshare { vault, id } => {
                let r = self.call(self.agent.delete(format!("{}/{id}", self.access.shares)))?;
                check(&r, "Stopping the share", &vault)?;
                vec![Event::Shares(self.list(&vault)?)]
            }
            Job::Download { vault, link, code } => {
                vec![Event::Downloaded(self.download(&vault, &link, &code)?)]
            }
            Job::SendReview {
                vault,
                path,
                message,
            } => {
                self.send_review(&vault, &path, &message)?;
                vec![Event::ReviewSent]
            }
            Job::ListReviews { vault } => vec![self.reviews(vault)?],
            Job::DropReview { vault, id } => {
                let url = format!("{}/reviews/{id}", self.access.shares);
                let r = self.call(self.agent.delete(url))?;
                check(&r, "Removing the review", &vault)?;
                vec![self.reviews(vault)?]
            }
        })
    }

    /// Upload one file. A 409 means it has web edits we haven't seen: hand them to the app instead.
    /// Someone else's notes are never uploaded (see `send_review`).
    fn push(&self, vault: &Path, path: &Path, force: bool) -> Result<Option<Event>, String> {
        if download_of(vault, path).is_some() {
            return Ok(None);
        }
        let bytes =
            fs::read(path).map_err(|e| format!("Cloud upload of {}: {e}", path.display()))?;
        let is_md = path
            .extension()
            .is_some_and(|x| x.eq_ignore_ascii_case("md"));
        let mut req = self
            .agent
            .put(file_url(&self.access.upload, vault, path)?)
            .header("x-mtime", mtime_ms(path))
            .header(
                "content-type",
                if is_md {
                    "text/markdown; charset=utf-8"
                } else {
                    "application/octet-stream"
                },
            );
        if force {
            req = req.header("x-force", "1");
        }
        let r = self.call_body(req, bytes)?;
        if r.status() == 409 {
            return self.pull(vault, path);
        }
        check(&r, "Cloud upload", path)?;
        Ok(None)
    }

    /// Send a note as it is being typed to one link's open pages; says how many there are.
    fn live(&self, vault: &Path, path: &Path, id: &str, text: &str) -> Option<u64> {
        let url = format!(
            "{}/{id}/live/{}?vault={}",
            self.access.shares,
            encode(&rel_key(vault, path)?),
            encode(&vault_name(vault))
        );
        let req = self.agent.post(url).config();
        // saving waits behind this
        let req = req.timeout_global(Some(Duration::from_secs(5))).build();
        let mut r = self.call_body(req, text.as_bytes().to_vec()).ok()?;
        let reply: Value = serde_json::from_str(&read(&mut r).ok()?).ok()?;
        reply["watching"].as_u64()
    }

    /// The note's web edits, if its cloud copy was last written by a share link.
    fn pull(&self, vault: &Path, path: &Path) -> Result<Option<Event>, String> {
        let mut r = self.call(
            self.agent
                .get(file_url(&self.access.download, vault, path)?),
        )?;
        if r.status() == 404 {
            return Ok(None);
        }
        check(&r, "Cloud download", path)?;
        let header = |r: &Resp, h: &str| {
            r.headers()
                .get(h)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .to_string()
        };
        if header(&r, "x-amz-meta-src") != "web" {
            return Ok(None);
        }
        Ok(Some(Event::WebEdit {
            path: path.to_path_buf(),
            base_mtime: header(&r, "x-amz-meta-mtime"),
            text: read(&mut r)?,
        }))
    }

    fn list(&self, vault: &Path) -> Result<Vec<ShareInfo>, String> {
        let url = format!(
            "{}?vault={}",
            self.access.shares,
            encode(&vault_name(vault))
        );
        let mut r = self.call(self.agent.get(url))?;
        check(&r, "Listing links", vault)?;
        let v: Value = serde_json::from_str(&read(&mut r)?).map_err(|e| e.to_string())?;
        let mut out: Vec<ShareInfo> = v
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|s| self.share_info(s))
            .collect();
        out.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(out)
    }

    /// Everything behind a share link, in a new folder in `<vault>/Downloads/`.
    fn download(&self, vault: &Path, link: &str, code: &str) -> Result<PathBuf, String> {
        let id = link_id(link).ok_or("This is not a share link")?;
        let base = format!("{}/{id}/files/", self.access.shares);
        let get = |url: &str| -> Result<Resp, String> {
            let r = self.call(self.agent.get(url).header("x-code", code))?;
            shared(&r, "Download")?;
            Ok(r)
        };
        let v: Value = serde_json::from_str(&read(&mut get(&base)?)?).map_err(|e| e.to_string())?;
        let files = v["files"].as_array().ok_or("Bad reply from cloud")?;
        if files.is_empty() {
            return Err("There is nothing to download at this link".into());
        }
        // built out of sight and moved when complete
        let tmp = vault.join(format!(".notefy/download-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let done = || -> Result<PathBuf, String> {
            let io = |e: std::io::Error| format!("Saving the download: {e}");
            fs::create_dir_all(&tmp).map_err(io)?;
            let mut times = serde_json::Map::new();
            for f in files {
                let rel = f.as_str().ok_or("Bad reply from cloud")?;
                let to = safe_rel(rel).ok_or_else(|| format!("Unsafe file name: {rel}"))?;
                let mut r = get(&format!("{base}{}", encode(rel)))?;
                let mtime = r.headers().get("x-mtime").and_then(|v| v.to_str().ok());
                times.insert(rel.into(), mtime.unwrap_or("").into());
                let bytes = r
                    .body_mut()
                    .with_config()
                    .limit(512 << 20)
                    .read_to_vec()
                    .map_err(|e| format!("Download of {rel} failed: {e}"))?;
                let to = tmp.join(to);
                fs::create_dir_all(to.parent().unwrap_or(&tmp)).map_err(io)?;
                fs::write(to, bytes).map_err(io)?;
            }
            let mark =
                serde_json::json!({ "id": id, "code": code, "mtimes": times, "edit": v["edit"] });
            fs::write(tmp.join(DOWNLOAD_MARK), mark.to_string()).map_err(io)?;
            let one = v["path"].as_str().unwrap_or("").rsplit('/').next();
            let name = one.filter(|n| !n.is_empty()).or(v["vault"].as_str());
            let name = name.unwrap_or("").trim_end_matches(".md");
            let dest = free_dir(&vault.join("Downloads"), name);
            fs::create_dir_all(vault.join("Downloads")).map_err(io)?;
            fs::rename(&tmp, &dest).map_err(io)?;
            Ok(dest)
        }();
        if done.is_err() {
            let _ = fs::remove_dir_all(&tmp);
        }
        done
    }

    fn send_review(&self, vault: &Path, path: &Path, message: &str) -> Result<(), String> {
        let (dir, mut mark) = download_of(vault, path).ok_or("This note wasn't downloaded")?;
        let rel = rel_key(&dir, path).ok_or("This note wasn't downloaded")?;
        let text = fs::read_to_string(path).map_err(|e| e.to_string())?;
        let id = mark["id"].as_str().and_then(valid_id);
        let base = format!(
            "{}/{}",
            self.access.shares,
            id.ok_or("This download is damaged")?
        );
        let code = mark["code"].as_str().unwrap_or("").to_string();
        // if the owner took over what we sent last, that is now what our edit starts from
        let url = format!("{base}/files/{}", encode(&rel));
        let mut r = self.call(self.agent.get(url).header("x-code", &code))?;
        shared(&r, "Sending the review")?;
        let time = r.headers().get("x-mtime").and_then(|v| v.to_str().ok());
        let time = time.unwrap_or("").to_string();
        if mark["sent"][&rel].as_str() == Some(read(&mut r)?.as_str()) {
            mark["mtimes"][&rel] = time.into();
        }
        let body = serde_json::json!({
            "text": text, "message": message, "base": mark["mtimes"][&rel].as_str().unwrap_or(""),
        });
        let req = self
            .agent
            .post(format!("{base}/review/{}", encode(&rel)))
            .header("content-type", "application/json")
            .header("x-code", &code);
        let r = self.call_body(req, body.to_string().into_bytes())?;
        shared(&r, "Sending the review")?;
        mark["sent"][&rel] = text.into();
        // moved over the old one, so a failed write keeps that. It is sent either way: without
        // the new mark, the owner's copy of the next edit just lands beside the note
        let tmp = dir.join(format!("{DOWNLOAD_MARK}.new"));
        let _ = fs::write(&tmp, mark.to_string())
            .and_then(|_| fs::rename(&tmp, dir.join(DOWNLOAD_MARK)));
        Ok(())
    }

    fn reviews(&self, vault: PathBuf) -> Result<Event, String> {
        let name = encode(&vault_name(&vault));
        let url = format!("{}/reviews?vault={name}", self.access.shares);
        let mut r = self.call(self.agent.get(url))?;
        check(&r, "Listing reviews", &vault)?;
        if r.status() == 404 {
            return Ok(Event::Reviews(vault, vec![])); // a server without reviews
        }
        let text = r.body_mut().with_config().limit(64 << 20).read_to_string();
        let text = text.map_err(|e| format!("Cloud read failed: {e}"))?;
        let v: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
        let review = |r: &Value| {
            let s = |k: &str| Some(r[k].as_str()?.to_string());
            Some(Review {
                id: s("id")?,
                path: s("path")?,
                message: s("message")?,
                by: s("by")?,
                text: s("text")?,
                base_mtime: s("base")?,
                created: r["created"].as_u64()?,
            })
        };
        let all = v.as_array().into_iter().flatten().filter_map(review);
        Ok(Event::Reviews(vault, all.collect()))
    }

    fn share_info(&self, v: &Value) -> Option<ShareInfo> {
        let id = v["id"].as_str()?.to_string();
        Some(ShareInfo {
            url: format!("{}/{id}/", self.access.links),
            path: v["path"].as_str()?.into(),
            edit: v["edit"].as_bool()?,
            code: v["code"].as_str()?.into(),
            expires: v["expires"].as_u64().unwrap_or(0),
            id,
        })
    }

    fn call(
        &self,
        req: ureq::RequestBuilder<ureq::typestate::WithoutBody>,
    ) -> Result<Resp, String> {
        req.header("authorization", format!("Bearer {}", self.access.token))
            .call()
            .map_err(|e| format!("Cloud unreachable: {e}"))
    }

    fn call_body(
        &self,
        req: ureq::RequestBuilder<ureq::typestate::WithBody>,
        body: Vec<u8>,
    ) -> Result<Resp, String> {
        req.header("authorization", format!("Bearer {}", self.access.token))
            .send(&body[..])
            .map_err(|e| format!("Cloud unreachable: {e}"))
    }
}

/// A note and the images drawn in it.
fn with_images(vault: &Path, note: PathBuf) -> Vec<PathBuf> {
    let text = fs::read_to_string(&note).unwrap_or_default();
    let dir = note.parent().unwrap_or(vault).to_path_buf();
    let mut files = vec![note];
    for (_, _, target) in live::images(&text) {
        files.extend(find_image(vault, &dir, target).filter(|i| !files.contains(i)));
    }
    files
}

fn file_url(base: &str, vault: &Path, path: &Path) -> Result<String, String> {
    let rel =
        rel_key(vault, path).ok_or_else(|| format!("{} is outside the vault", path.display()))?;
    Ok(format!(
        "{base}/{}/{}",
        encode(&vault_name(vault)),
        encode(&rel)
    ))
}

fn check(r: &Resp, what: &str, path: &Path) -> Result<(), String> {
    match r.status().as_u16() {
        200..=299 | 404 => Ok(()), // 404 on delete: already gone
        401 => Err(REFUSED.into()),
        s => Err(format!("{what} failed for {} ({s})", path.display())),
    }
}

/// The answer to a request about someone else's share link.
fn shared(r: &Resp, what: &str) -> Result<(), String> {
    Err(match r.status().as_u16() {
        200..=299 => return Ok(()),
        401 => REFUSED.into(),
        403 => "The access code is missing or wrong".into(),
        405 => "The owner doesn't allow edits of this note".into(),
        404 => "This is not shared (any more)".into(),
        410 => "This share link has expired".into(),
        413 => "The note is too long to send".into(),
        s => format!("{what} failed ({s})"),
    })
}

/// File in a downloaded folder that says which link it came from (id, access code, and the
/// owner's time stamp of each file), and the text of each note last sent for review.
const DOWNLOAD_MARK: &str = ".notefy-download";

/// The downloaded folder `path` is in, and its mark. It stays a download where it is moved.
pub(crate) fn download_of(vault: &Path, path: &Path) -> Option<(PathBuf, Value)> {
    path.ancestors()
        .skip(1)
        .take_while(|d| d.starts_with(vault))
        .find_map(|d| {
            let text = fs::read_to_string(d.join(DOWNLOAD_MARK)).ok()?;
            // an unreadable mark still marks
            Some((
                d.to_path_buf(),
                serde_json::from_str(&text).unwrap_or_default(),
            ))
        })
}

fn valid_id(id: &str) -> Option<&str> {
    let ok = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    (id.len() == 22 && id.chars().all(ok)).then_some(id)
}

/// The id in a share link, on whichever address of the server.
fn link_id(link: &str) -> Option<&str> {
    let rest = link.trim().split_once("/s/")?.1;
    valid_id(rest.split(['/', '?', '#']).next()?)
}

/// `rel` as a path that stays in the folder it is put in. Names come from someone else.
fn safe_rel(rel: &str) -> Option<PathBuf> {
    use std::path::Component;
    let ok = |s: &str| {
        let mut c = Path::new(s).components();
        !s.starts_with('.')
            && !s.contains('\\')
            && !(cfg!(windows) && s.contains(':'))
            && matches!((c.next(), c.next()), (Some(Component::Normal(_)), None))
    };
    rel.split('/').all(ok).then(|| rel.split('/').collect())
}

/// `dir/name`, or `dir/name 2`, … if taken.
fn free_dir(dir: &Path, name: &str) -> PathBuf {
    let skip = crate::vault::SKIP_DIRS.contains(&name);
    let name = if skip || name.contains('/') || safe_rel(name).is_none() {
        "Shared"
    } else {
        name
    };
    let first = dir.join(name);
    if !first.exists() {
        return first;
    }
    (2..)
        .map(|i| dir.join(format!("{name} {i}")))
        .find(|p| !p.exists())
        .expect("endless")
}

fn read(r: &mut Resp) -> Result<String, String> {
    r.body_mut()
        .read_to_string()
        .map_err(|e| format!("Cloud read failed: {e}"))
}

/// Folder name of the vault: the first segment of every cloud key.
// shortcut: two vaults with the same folder name share one cloud copy; add a vault id if that matters
fn vault_name(vault: &Path) -> String {
    vault
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

/// `path` relative to the vault with `/` separators, as stored in the bucket.
pub(crate) fn rel_key(vault: &Path, path: &Path) -> Option<String> {
    let rel = path.strip_prefix(vault).ok()?;
    let parts: Vec<_> = rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy())
        .collect();
    (!parts.is_empty()).then(|| parts.join("/"))
}

/// Percent-encode for a URL path, keeping `/`.
fn encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// File modification time in ms, the version stamp the app uploads with a file.
pub(crate) fn mtime_ms(path: &Path) -> String {
    fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis().to_string())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shared_note_brings_its_images() {
        let v = std::env::temp_dir().join(format!("notefy-share-{}", std::process::id()));
        fs::create_dir_all(v.join("sub")).unwrap();
        for f in ["a.png", "other.png"] {
            fs::write(v.join(f), "").unwrap();
        }
        let note = v.join("sub/n.md");
        fs::write(&note, "![a](../a.png)\n![a](../a.png)\n![](gone.png)\n").unwrap();
        assert_eq!(with_images(&v, note.clone()), [note, v.join("a.png")]);
        fs::remove_dir_all(&v).unwrap();
    }

    #[test]
    fn access_is_checked_and_saved_privately() {
        let base = "https://b.example";
        let reply = |upload: &str| {
            serde_json::json!({ "token": "t", "api": {
                "upload": upload, "download": "https://b.example/files",
                "shares": "https://b.example/shares", "links": "https://b.example/s",
            }})
        };
        let a = Access::from_reply(base, &reply("https://b.example/files")).unwrap();
        for bad in [
            "https://evil.example/files",
            "https://b.example.evil/files",
            "http://b.example/files",
            "https://b.example/x\ny",
        ] {
            assert_eq!(Access::from_reply(base, &reply(bad)), None, "{bad}");
        }
        assert_eq!(Access::from_reply(base, &serde_json::json!({})), None);

        let dir = std::env::temp_dir().join(format!("notefy-access-{}", std::process::id()));
        let file = dir.join("cloud");
        a.save(&file).unwrap();
        a.save(&file).unwrap(); // replaces
        assert_eq!(Access::parse(&fs::read_to_string(&file).unwrap()), Some(a));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&file).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        fs::remove_dir_all(&dir).unwrap();

        // the old two-line file and plain http are refused
        assert_eq!(Access::parse("https://b.example\ntoken\n"), None);
        assert!(secure("http://localhost:8787") && secure("https://x"));
        assert!(!secure("http://x") && !secure("http://localhost.evil"));
    }

    #[test]
    fn downloads_stay_in_their_folder_and_are_known() {
        let id = "abcdefghijklmnopqrst-_";
        for l in ["", "/", "/a%20b.md?edit", "#x"] {
            assert_eq!(
                link_id(&format!(" https://h.example/s/{id}{l}\n")),
                Some(id)
            );
        }
        for bad in [
            "",
            id,
            "https://h/s/short",
            "https://h/s/../../shares/reviews",
        ] {
            assert_eq!(link_id(bad), None, "{bad}");
        }
        assert_eq!(safe_rel("a/b c.md"), Some(PathBuf::from("a/b c.md")));
        for bad in [
            "",
            "/a",
            "../a",
            "a/../b",
            "a//b",
            "a/.x",
            ".notefy-download",
            "a\\b",
            "a/",
        ] {
            assert_eq!(safe_rel(bad), None, "{bad}");
        }

        let v = std::env::temp_dir().join(format!("notefy-down-{}", std::process::id()));
        let d = v.join("Downloads/X");
        fs::create_dir_all(d.join("sub")).unwrap();
        fs::write(d.join(DOWNLOAD_MARK), "{\"id\":\"1\"}").unwrap();
        let (dir, mark) = download_of(&v, &d.join("sub/a.md")).unwrap();
        assert_eq!((dir, mark["id"].as_str()), (d.clone(), Some("1")));
        fs::write(d.join(DOWNLOAD_MARK), "broken").unwrap();
        assert!(download_of(&v, &d.join("a.md")).is_some());
        assert!(download_of(&v, &v.join("a.md")).is_none());
        assert_eq!(free_dir(&v.join("Downloads"), "X"), v.join("Downloads/X 2"));
        assert_eq!(free_dir(&v, "../x"), v.join("Shared"));
        fs::remove_dir_all(&v).unwrap();
    }

    #[test]
    fn keys_keep_vault_hierarchy() {
        let v = Path::new("/home/me/My Vault");
        assert_eq!(
            rel_key(v, &v.join("Projects/Big plan.md")).as_deref(),
            Some("Projects/Big plan.md")
        );
        assert_eq!(rel_key(v, v), None);
        assert_eq!(rel_key(v, Path::new("/elsewhere/a.md")), None);
        assert_eq!(
            encode("My Vault/Ünï #1.md"),
            "My%20Vault/%C3%9Cn%C3%AF%20%231.md"
        );
    }
}
