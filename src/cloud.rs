//! Cloud copy of the vault on the Notefy backend (`backend/`: Cloudflare Worker + Backblaze B2)
//! and share links. All network calls run on one worker thread: the UI sends `Job`s and polls
//! `Event`s. No UI code here.

use crate::{config::config_file, vault::vault_files};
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
    /// Check a note for edits made through an editable share link.
    Pull {
        vault: PathBuf,
        path: PathBuf,
    },
    /// Upload the note (`Some`) or every vault file (`None`), then create a link for it.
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
    Unshare {
        vault: PathBuf,
        id: String,
    },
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
    /// All links of the vault (after listing, creating or deleting).
    Shares(Vec<ShareInfo>),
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
                // shortcut: re-uploads every file on each vault share; compare times first if vaults get big
                let files = path
                    .clone()
                    .map_or_else(|| vault_files(&vault), |p| vec![p]);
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
            Job::Unshare { vault, id } => {
                let r = self.call(self.agent.delete(format!("{}/{id}", self.access.shares)))?;
                check(&r, "Stopping the share", &vault)?;
                vec![Event::Shares(self.list(&vault)?)]
            }
        })
    }

    /// Upload one file. A 409 means it has web edits we haven't seen: hand them to the app instead.
    fn push(&self, vault: &Path, path: &Path, force: bool) -> Result<Option<Event>, String> {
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
