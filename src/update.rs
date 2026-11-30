//! Auto-update: at launch, installs the newest GitHub release if it is newer than this build,
//! by running the bundled install script (which verifies checksums). No UI.

use std::{path::Path, process::Command};

const RELEASES: &str = "https://github.com/Shishir-Kc/notefy/releases";

/// Install a newer release, if there is one, and return its version. It runs from the next
/// start on. Blocks. Only for copies the install script put in place, not dev builds.
pub(crate) fn run() -> Result<Option<String>, String> {
    if !installed() {
        return Ok(None);
    }
    // offline or GitHub down: try again next launch
    let Some(tag) = latest() else {
        return Ok(None);
    };
    if !newer(&tag, env!("CARGO_PKG_VERSION")) {
        return Ok(None);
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
        .env("NOTEFY_FILES", format!("{RELEASES}/download/{tag}"))
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(Some(tag))
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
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
}
