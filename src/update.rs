//! Auto-update: finds a newer GitHub release, downloads it and installs it by running the
//! bundled install script (which verifies checksums). No UI.

use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

const RELEASES: &str = "https://github.com/Shishir-Kc/notefy/releases";
#[cfg(windows)]
const ARCHIVE: &str = "notefy-windows-x86_64.zip";
#[cfg(not(windows))]
const ARCHIVE: &str = "notefy-linux-x86_64.tar.gz";

/// What the update is doing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Step {
    /// Bytes downloaded and in all (0 = not known).
    Download(u64, u64),
    Install,
}

/// Set to see the update popup in any build: it downloads the newest release for real, but
/// slowly, and doesn't install it.
fn demo() -> bool {
    std::env::var_os("NOTEFY_UPDATE_DEMO").is_some()
}

/// Tag of a release newer than this build, if this is an installed copy (not a dev build).
/// Blocks. Offline or GitHub down: none, the next launch tries again.
pub(crate) fn check() -> Option<String> {
    if demo() {
        return latest();
    }
    if !installed() {
        return None;
    }
    latest().filter(|tag| newer(tag, env!("CARGO_PKG_VERSION")))
}

/// Download and install release `tag`; it runs from the next start on. Blocks. `on` is told
/// the progress and returns false to cancel.
pub(crate) fn install(tag: &str, mut on: impl FnMut(Step) -> bool) -> Result<(), String> {
    let dir = TempDir::new().map_err(|e| format!("No room for the download: {e}"))?;
    for name in ["SHA256SUMS", ARCHIVE] {
        let url = format!("{RELEASES}/download/{tag}/{name}");
        let mut told = |done, all| {
            if demo() {
                std::thread::sleep(Duration::from_millis(15));
            }
            // the checksums are too small to show
            name != ARCHIVE || on(Step::Download(done, all))
        };
        download(&url, &dir.0.join(name), &mut told)?;
    }
    if !on(Step::Install) {
        return Err("Cancelled".into());
    }
    if demo() {
        std::thread::sleep(Duration::from_secs(3));
        return Ok(());
    }
    #[cfg(windows)]
    let mut cmd = {
        let mut c = Command::new("powershell.exe");
        // handed over in a variable: no quoting trouble
        c.args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
        ])
        .args(["-Command", "iex $env:NOTEFY_INSTALL"])
        .env("NOTEFY_INSTALL", include_str!("../assets/install.ps1"));
        std::os::windows::process::CommandExt::creation_flags(&mut c, 0x0800_0000); // CREATE_NO_WINDOW
        c
    };
    #[cfg(not(windows))]
    let mut cmd = {
        let mut c = Command::new("sh");
        c.args(["-c", include_str!("../assets/install.sh")]);
        c
    };
    let out = cmd
        .env("NOTEFY_FILES", &dir.0)
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

/// Show a notification of the desktop. Blocks. If it can't be shown, nothing happens.
pub(crate) fn notify(title: &str, text: &str) {
    #[cfg(windows)]
    let mut cmd = {
        const SHOW: &str = "Add-Type -AssemblyName System.Windows.Forms, System.Drawing; \
            $n = New-Object System.Windows.Forms.NotifyIcon; \
            $n.Icon = [System.Drawing.SystemIcons]::Information; $n.Visible = $true; \
            $n.ShowBalloonTip(8000, $env:NOTEFY_TITLE, $env:NOTEFY_TEXT, 'Info'); \
            Start-Sleep 9; $n.Dispose()";
        let mut c = Command::new("powershell.exe");
        c.args(["-NoProfile", "-NonInteractive", "-Command", SHOW])
            .env("NOTEFY_TITLE", title)
            .env("NOTEFY_TEXT", text);
        std::os::windows::process::CommandExt::creation_flags(&mut c, 0x0800_0000); // CREATE_NO_WINDOW
        c
    };
    #[cfg(not(windows))]
    let mut cmd = {
        let mut c = Command::new("notify-send");
        c.args(["--app-name=Notefy", "--icon=notefy", "--", title, text]);
        c
    };
    let _ = cmd.output();
}

/// A new private folder, deleted when done.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> std::io::Result<Self> {
        let now = std::time::UNIX_EPOCH.elapsed().unwrap_or_default();
        let name = format!("notefy-update-{}-{}", std::process::id(), now.as_nanos());
        let dir = std::env::temp_dir().join(name);
        fs::create_dir(&dir)?; // fails if somebody else made it
        Ok(Self(dir))
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Save `url` as `file`. `on` gets the bytes so far and in all (0 = not known), and returns
/// false to cancel.
fn download(url: &str, file: &Path, on: &mut impl FnMut(u64, u64) -> bool) -> Result<(), String> {
    let failed = |e: &dyn std::fmt::Display| format!("Download failed: {e}");
    // no limit on the whole: a slow line may take long, but not stand still
    let agent = ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .https_only(!cfg!(test))
            .timeout_connect(Some(Duration::from_secs(20)))
            .timeout_recv_response(Some(Duration::from_secs(30)))
            .timeout_per_read(Some(Duration::from_secs(30)))
            .build(),
    );
    let mut r = agent.get(url).call().map_err(|e| failed(&e))?;
    let all = r.body().content_length().unwrap_or(0);
    let mut from = r.body_mut().as_reader();
    let mut to = fs::File::create(file).map_err(|e| failed(&e))?;
    let mut buf = vec![0; 64 * 1024];
    let mut done = 0;
    loop {
        let n = from.read(&mut buf).map_err(|e| failed(&e))?;
        if n == 0 {
            break;
        }
        to.write_all(&buf[..n]).map_err(|e| failed(&e))?;
        done += n as u64;
        if !on(done, all) {
            return Err("Cancelled".into());
        }
    }
    if all > 0 && done != all {
        return Err("Download failed: it ended early".into());
    }
    Ok(())
}

/// Time left of a download at its average speed so far; `None` = can't tell yet.
pub(crate) fn time_left(done: u64, all: u64, elapsed: Duration) -> Option<Duration> {
    if done == 0 || all < done || elapsed < Duration::from_secs(1) {
        return None;
    }
    Some(elapsed.mul_f64((all - done) as f64 / done as f64))
}

/// Whether this is the copy the install script manages.
fn installed() -> bool {
    #[cfg(windows)]
    let file =
        std::env::var_os("LOCALAPPDATA").map(|d| Path::new(&d).join("Programs/Notefy/notefy.exe"));
    #[cfg(not(windows))]
    let file = Some(crate::config::home().join(".local/bin/notefy"));
    // only the folder is resolved: a link to a build elsewhere is not an installed copy
    let place = |f: &Path| Some((f.parent()?.canonicalize().ok()?, f.file_name()?.to_owned()));
    let exe = std::env::current_exe().ok();
    let here = exe.as_deref().and_then(place);
    here.is_some() && here == file.as_deref().and_then(place)
}

/// Tag of the newest release: where `/releases/latest` redirects to.
fn latest() -> Option<String> {
    let r = crate::cloud::agent()
        .get(format!("{RELEASES}/latest"))
        .config()
        .max_redirects(0)
        .build()
        .call()
        .ok()?;
    let url = r.headers().get("location")?.to_str().ok()?;
    Some(url.rsplit_once("/tag/")?.1.to_string())
}

/// Whether release `tag` (`v1.2.3`) is newer than version `current`. Odd tags never are.
fn newer(tag: &str, current: &str) -> bool {
    let parse = |v: &str| -> Option<Vec<u32>> { v.split('.').map(|n| n.parse().ok()).collect() };
    let tag = tag.strip_prefix('v').and_then(parse);
    tag.is_some() && tag > parse(current)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_newer_versions_count() {
        assert!(newer("v0.1.1", "0.1.0"));
        assert!(newer("v0.10.0", "0.9.9"));
        assert!(!newer("v0.1.0", "0.1.0"));
        assert!(!newer("v0.1.0", "0.2.0"));
        for odd in ["", "nightly", "0.9.0", "v0.9.0-rc1", "v9/../x"] {
            assert!(!newer(odd, "0.1.0"), "{odd}");
        }
    }

    #[test]
    fn downloads_with_progress() {
        use std::net::TcpListener;
        // answers `n` bytes, but claims `claim`
        let serve = |n: usize, claim: usize| {
            let l = TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}/x", l.local_addr().unwrap());
            std::thread::spawn(move || {
                let mut s = l.accept().unwrap().0;
                let _ = s.read(&mut [0; 4096]);
                let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {claim}\r\n\r\n");
                let _ = s.write_all(head.as_bytes());
                let _ = s.write_all(&vec![7; n]);
            });
            url
        };
        let dir = TempDir::new().unwrap();
        let file = dir.0.join("x");
        let mut seen = vec![];
        let mut on = |done, all| {
            seen.push((done, all));
            true
        };
        download(&serve(200_000, 200_000), &file, &mut on).unwrap();
        assert_eq!(fs::read(&file).unwrap(), vec![7; 200_000]);
        assert_eq!(seen.last(), Some(&(200_000, 200_000)));
        assert!(seen.len() > 2 && seen.is_sorted());

        assert!(download(&serve(1000, 5000), &file, &mut |_, _| true).is_err()); // cut off
        let cancelled = download(&serve(200_000, 200_000), &file, &mut |_, _| false);
        assert_eq!(cancelled, Err("Cancelled".into()));
        assert!(download("http://127.0.0.1:1/x", &file, &mut |_, _| true).is_err());

        let path = dir.0.clone();
        drop(dir);
        assert!(!path.exists());
    }

    #[test]
    fn tells_the_time_left() {
        let s = Duration::from_secs;
        assert_eq!(time_left(25, 100, s(10)), Some(s(30)));
        assert_eq!(time_left(100, 100, s(10)), Some(s(0)));
        assert_eq!(time_left(0, 100, s(10)), None);
        assert_eq!(time_left(25, 0, s(10)), None); // size not known
        assert_eq!(time_left(25, 100, Duration::from_millis(10)), None); // too early
    }
}
