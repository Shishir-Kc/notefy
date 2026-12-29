//! The notes folder on disk: scanning it into a tree, moving files, searching notes.
//! No UI code here.

use std::{
    fs,
    ops::Range,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        mpsc::{Receiver, channel},
    },
    thread,
    time::{Duration, Instant},
};

pub(crate) struct Note {
    pub(crate) path: PathBuf,
    /// Path relative to the vault with `/`s, without `.md` (used for wikilinks).
    pub(crate) name: String,
}

/// A folder in the vault tree.
#[derive(Default)]
pub(crate) struct Dir {
    pub(crate) name: String,
    pub(crate) path: PathBuf,
    pub(crate) dirs: Vec<Dir>,
    pub(crate) files: Vec<PathBuf>,
}

/// Vault folder added PDFs are copied to.
pub(crate) const SOURCE_DIR: &str = "Source";
/// Vault folder new canvases go to.
pub(crate) const CANVAS_DIR: &str = "Canvas";
/// Vault folder code blocks are stored in (`code.rs`), by language; never in the file tree.
pub(crate) const CODES_DIR: &str = "codes";

pub(crate) const SKIP_DIRS: &[&str] = &["node_modules", "target"];

/// Recursively scan `dir` into a tree of folders and `.md` files.
pub(crate) fn scan_dir(root: &Path, dir: &Path, notes: &mut Vec<Note>) -> Option<Dir> {
    let entries = fs::read_dir(dir).ok()?;
    let mut node = Dir {
        name: dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
        path: dir.to_path_buf(),
        ..Default::default()
    };
    for e in entries.flatten() {
        let path = e.path();
        let fname = e.file_name().to_string_lossy().into_owned();
        if fname.starts_with('.') {
            continue;
        }
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_dir() {
            if SKIP_DIRS.contains(&fname.as_str()) {
                continue;
            }
            if let Some(child) = scan_dir(root, &path, notes) {
                // only PDFs or canvases in it: the Source and Canvas popups show those
                let empty = child.dirs.is_empty() && child.files.is_empty();
                let ours = empty && (fname == SOURCE_DIR || fname == CANVAS_DIR);
                if dir == root && (ours || fname == CODES_DIR) {
                    continue;
                }
                node.dirs.push(child);
            }
        } else if path
            .extension()
            .is_some_and(|x| x.eq_ignore_ascii_case("md"))
        {
            let rel = path.strip_prefix(root).unwrap_or(&path).with_extension("");
            notes.push(Note {
                name: rel
                    .to_string_lossy()
                    .replace(std::path::MAIN_SEPARATOR, "/"),
                path: path.clone(),
            });
            node.files.push(path);
        }
    }
    node.dirs.sort_by_key(|d| d.name.to_lowercase());
    node.files
        .sort_by_key(|f| f.to_string_lossy().to_lowercase());
    Some(node)
}

pub(crate) fn is_pdf(path: &Path) -> bool {
    path.extension()
        .is_some_and(|x| x.eq_ignore_ascii_case("pdf"))
}

/// Does a link point to a PDF file (not one on the web)?
pub(crate) fn is_pdf_link(target: &str) -> bool {
    !target.contains("://") && is_pdf(Path::new(link_path(target)))
}

pub(crate) fn is_canvas(path: &Path) -> bool {
    path.extension()
        .is_some_and(|x| x.eq_ignore_ascii_case("canvas"))
}

/// Does a link point to a canvas file?
pub(crate) fn is_canvas_link(target: &str) -> bool {
    !target.contains("://") && is_canvas(Path::new(link_path(target)))
}

pub(crate) fn is_md(path: &Path) -> bool {
    path.extension()
        .is_some_and(|x| x.eq_ignore_ascii_case("md"))
}

/// Does a `[text](target)` link point to a note file (not one on the web)?
pub(crate) fn is_note_link(target: &str) -> bool {
    !target.contains("://") && is_md(Path::new(link_path(target)))
}

/// The note a `[text](target)` link in a note in `dir` means, existing or not. `None` = it
/// can't be one (outside the vault, hidden, …).
pub(crate) fn linked_note(vault: &Path, dir: &Path, target: &str) -> Option<PathBuf> {
    let raw = link_path(target);
    let decoded = percent_decode(raw);
    let bases = [dir.join(raw), dir.join(&decoded), vault.join(&decoded)];
    let found = bases
        .iter()
        .filter_map(|p| inside(vault, p))
        .find(|p| p.is_file());
    found.or_else(|| inside(vault, &dir.join(&decoded)))
}

/// Where a missing `[[target]]` linked from a note in `dir` is created: next to that note, or
/// in the folder it names (those start at the vault, see `find_note`).
pub(crate) fn new_note_path(vault: &Path, dir: &Path, target: &str) -> Option<PathBuf> {
    let t = target.trim().trim_end_matches(".md").trim_end();
    let base = if t.contains('/') { vault } else { dir };
    inside(vault, &base.join(format!("{t}.md")))
}

/// `path` as in the file tree, if a note can be shown there.
pub(crate) fn inside(vault: &Path, path: &Path) -> Option<PathBuf> {
    let path = tidy(path);
    let rel = path.strip_prefix(tidy(vault)).ok()?;
    let shown = |c: std::path::Component| match c {
        std::path::Component::Normal(n) => {
            let n = n.to_string_lossy();
            !n.starts_with('.') && !n.contains('\\')
        }
        _ => false,
    };
    (is_md(rel) && rel.components().all(shown)).then(|| vault.join(rel))
}

/// Make an empty note and its folders; one that is there already is left alone.
pub(crate) fn create_note(path: &Path) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
    {
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        other => other.map(drop),
    }
}

/// A link target without `<>` and `#page=2`.
fn link_path(target: &str) -> &str {
    let t = target.trim().trim_start_matches('<').trim_end_matches('>');
    match t.rsplit_once('#') {
        Some((file, _))
            if is_pdf(Path::new(file)) || is_md(Path::new(file)) || is_canvas(Path::new(file)) =>
        {
            file
        }
        _ => t,
    }
}

/// The PDF a link in a note in `dir` means: relative to the note, else to the vault, else by
/// its bare name anywhere in the vault.
pub(crate) fn find_pdf(vault: &Path, dir: &Path, target: &str) -> Option<PathBuf> {
    pdf_among(&vault_files(vault), vault, dir, target)
}

/// `find_pdf`, knowing the vault's files.
pub(crate) fn pdf_among(
    files: &[PathBuf],
    vault: &Path,
    dir: &Path,
    target: &str,
) -> Option<PathBuf> {
    file_among(files, vault, dir, target, is_pdf)
}

/// The canvas a link in a note in `dir` means, found like `find_pdf`.
pub(crate) fn find_canvas(vault: &Path, dir: &Path, target: &str) -> Option<PathBuf> {
    file_among(&vault_files(vault), vault, dir, target, is_canvas)
}

/// The image a link in a note in `dir` means: relative to the note, else to the vault. Only in
/// the vault, checked before the disk is touched: it is read without a click, and the note can
/// be someone else's.
pub(crate) fn find_image(vault: &Path, dir: &Path, target: &str) -> Option<PathBuf> {
    let kind = |p: &Path| {
        let x = p.extension().unwrap_or_default().to_ascii_lowercase();
        ["png", "jpg", "jpeg", "gif", "webp", "bmp"].contains(&&*x.to_string_lossy())
    };
    let raw = link_path(target);
    let decoded = percent_decode(raw);
    [raw, &decoded]
        .into_iter()
        .flat_map(|t| [dir, vault].map(|base| tidy(&base.join(t))))
        .find(|p| kind(p) && p.starts_with(tidy(vault)) && p.is_file())
}

/// The file of the kind `is` that a link means (see `find_pdf`).
pub(crate) fn file_among(
    files: &[PathBuf],
    vault: &Path,
    dir: &Path,
    target: &str,
    is: impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    let raw = link_path(target);
    let decoded = percent_decode(raw);
    for t in [raw, &decoded] {
        for base in [dir, vault] {
            let p = tidy(&base.join(t));
            if is(&p) && p.is_file() {
                return Some(p);
            }
        }
    }
    let name = Path::new(&decoded).file_name()?;
    let bare = Path::new(&decoded).components().count() == 1;
    files
        .iter()
        .find(|f| bare && is(f) && f.file_name().is_some_and(|n| n.eq_ignore_ascii_case(name)))
        .cloned()
}

/// Does the file name contain `query`, whatever the case?
pub(crate) fn name_has(path: &Path, query: &str) -> bool {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    name.to_lowercase().contains(&query.trim().to_lowercase())
}

/// The vault's PDFs whose name contains `query`, by name.
pub(crate) fn find_pdfs(vault: &Path, query: &str) -> Vec<PathBuf> {
    find_kind(vault, query, is_pdf)
}

/// The vault's canvases whose name contains `query`, by name.
pub(crate) fn find_canvases(vault: &Path, query: &str) -> Vec<PathBuf> {
    find_kind(vault, query, is_canvas)
}

fn find_kind(vault: &Path, query: &str, is: fn(&Path) -> bool) -> Vec<PathBuf> {
    let mut out = vault_files(vault);
    out.retain(|f| is(f) && name_has(f, query));
    out.sort_by_key(|f| f.file_name().map(|n| n.to_string_lossy().to_lowercase()));
    out
}

/// Copy the PDF `src` into the vault's `Source` folder, never over another file. One that is
/// in the vault already stays where it is.
pub(crate) fn add_source(vault: &Path, src: &Path) -> Result<PathBuf, String> {
    if !is_pdf(src) {
        return Err("Only PDF files can be added".into());
    }
    let real = |p: &Path| p.canonicalize().ok();
    if let (Some(v), Some(s)) = (real(vault), real(src))
        && let Ok(rel) = s.strip_prefix(v)
    {
        return Ok(vault.join(rel));
    }
    let dir = vault.join(SOURCE_DIR);
    let failed = |e| format!("Adding the PDF failed: {e}");
    fs::create_dir_all(&dir).map_err(failed)?;
    let mut dest = dir.join(src.file_name().unwrap_or_default());
    let mut i = 1;
    while dest.exists() {
        dest = dir.join(format!("{} {i}.pdf", stem(src)));
        i += 1;
    }
    if let Err(e) = fs::copy(src, &dest) {
        let _ = fs::remove_file(&dest); // half a copy
        return Err(failed(e));
    }
    Ok(dest)
}

/// `path` with `a/..` taken out, so it equals the path in the file tree.
fn tidy(path: &Path) -> PathBuf {
    use std::path::Component as C;
    let mut out = PathBuf::new();
    for c in path.components() {
        match (c, out.components().next_back()) {
            (C::ParentDir, Some(C::Normal(_))) => {
                out.pop();
            }
            _ => out.push(c),
        }
    }
    out
}

/// `My%20file` → `My file`; anything that isn't valid stays as it is.
fn percent_decode(s: &str) -> String {
    let (b, mut out, mut i) = (s.as_bytes(), vec![], 0);
    while i < b.len() {
        let hex = |k: usize| b.get(k).and_then(|c| (*c as char).to_digit(16));
        match (b[i], hex(i + 1), hex(i + 2)) {
            (b'%', Some(h), Some(l)) => {
                out.push((h * 16 + l) as u8);
                i += 3;
            }
            (c, ..) => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| s.to_string())
}

/// Folders, notes and PDFs under `dir`: what the file tree and the Source popup show, sorted.
fn listing(dir: &Path) -> Vec<PathBuf> {
    let mut out = vec![];
    for e in fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || SKIP_DIRS.contains(&name.as_str()) {
            continue;
        }
        let path = e.path();
        if e.file_type().is_ok_and(|t| t.is_dir()) {
            out.extend(listing(&path));
            out.push(path);
        } else if is_pdf(&path)
            || is_canvas(&path)
            || path
                .extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("md"))
        {
            out.push(path);
        }
    }
    out.sort();
    out
}

/// Watch the folder in `vault` (which can be changed): the receiver gets a message, followed by
/// a `wake` call, when files (looked at `every` so often) were added, removed or renamed. Also once at the start.
// shortcut: reads the folder again and again; use the system's file events if vaults get too big for that
pub(crate) fn watch(
    vault: Arc<Mutex<PathBuf>>,
    every: Duration,
    wake: impl Fn() + Send + 'static,
) -> Receiver<()> {
    let (tx, rx) = channel();
    thread::spawn(move || {
        let mut last = None;
        loop {
            let dir = vault.lock().unwrap_or_else(|e| e.into_inner()).clone();
            let start = Instant::now();
            let now = Some(listing(&dir));
            let took = start.elapsed();
            if now != last {
                last = now;
                if tx.send(()).is_err() {
                    return;
                }
                wake();
            }
            // a huge or slow folder: stay under 5% of the time
            thread::sleep(every.max(took * 20));
        }
    });
    rx
}

/// Every file in the vault (notes and attachments), skipping hidden and `SKIP_DIRS` folders.
pub(crate) fn vault_files(dir: &Path) -> Vec<PathBuf> {
    let mut out = vec![];
    for e in fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || SKIP_DIRS.contains(&name.as_str()) {
            continue;
        }
        match e.file_type() {
            Ok(t) if t.is_dir() => out.extend(vault_files(&e.path())),
            Ok(t) if t.is_file() => out.push(e.path()),
            _ => {}
        }
    }
    out
}

fn stem(p: &Path) -> String {
    p.file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

/// Resolve a `[[target]]`: the vault-relative path (`Folder/Note`) first, else the bare
/// file name (`Note`) anywhere in the vault, case-insensitive.
pub(crate) fn find_note<'a>(notes: &'a [Note], target: &str) -> Option<&'a Note> {
    let t = target.trim().trim_end_matches(".md");
    notes
        .iter()
        .find(|n| n.name.eq_ignore_ascii_case(t))
        .or_else(|| notes.iter().find(|n| stem(&n.path).eq_ignore_ascii_case(t)))
}

/// Link text for `path`: just `[[Name]]`, or `[[Folder/Name|Name]]` when another note
/// has the same file name (so the link still points at the right one).
pub(crate) fn wikilink(notes: &[Note], path: &Path) -> String {
    let name = stem(path);
    let clash = notes
        .iter()
        .any(|n| n.path != path && stem(&n.path).eq_ignore_ascii_case(&name));
    match notes.iter().find(|n| n.path == path) {
        Some(n) if clash => format!("[[{}|{name}]]", n.name),
        _ => format!("[[{name}]]"),
    }
}

/// Link text for a PDF or canvas in a note in `dir`: `[[file.pdf]]`, or `[[Folder/file.pdf|file.pdf]]` when
/// that would open another one.
pub(crate) fn pdf_wikilink(vault: &Path, dir: &Path, path: &Path) -> String {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    match path.strip_prefix(vault) {
        Ok(rel)
            if file_among(&vault_files(vault), vault, dir, &name, |p| {
                p.extension() == path.extension()
            })
            .as_deref()
                != Some(path) =>
        {
            let rel = rel.to_string_lossy();
            format!("[[{}|{name}]]", rel.replace(std::path::MAIN_SEPARATOR, "/"))
        }
        _ => format!("[[{name}]]"),
    }
}

/// Where `p` ends up after `src` was moved/renamed to `dest` (`None` if `p` is not under `src`).
/// Avoids `dest.join("")`, which adds a trailing slash that makes writes fail.
pub(crate) fn rebase(p: &Path, src: &Path, dest: &Path) -> Option<PathBuf> {
    let rest = p.strip_prefix(src).ok()?;
    Some(if rest.as_os_str().is_empty() {
        dest.to_path_buf()
    } else {
        dest.join(rest)
    })
}

/// Move `src` (file or folder) into `dest_dir`. `Ok(None)` = nothing to do.
/// Never overwrites an existing file/folder.
pub(crate) fn move_path(src: &Path, dest_dir: &Path) -> Result<Option<PathBuf>, String> {
    let name = src.file_name().ok_or("Nothing to move")?;
    let dest = dest_dir.join(name);
    if src.parent() == Some(dest_dir) {
        return Ok(None);
    }
    if dest_dir.starts_with(src) {
        return Err("Can't move a folder into itself".into());
    }
    if dest.exists() {
        return Err(format!("{} already exists there", name.to_string_lossy()));
    }
    fs::rename(src, &dest).map_err(|e| format!("Move failed: {e}"))?;
    Ok(Some(dest))
}

/// Path to `to` relative to the directory `from` (both absolute).
pub(crate) fn relative_path(from: &Path, to: &Path) -> PathBuf {
    let (f, t): (Vec<_>, Vec<_>) = (from.components().collect(), to.components().collect());
    let common = f.iter().zip(&t).take_while(|(a, b)| a == b).count();
    let mut out = PathBuf::new();
    for _ in common..f.len() {
        out.push("..");
    }
    for c in &t[common..] {
        out.push(c);
    }
    out
}

/// Rank notes for `query`: name prefix > name substring > fuzzy name > content match.
pub(crate) fn search_notes(notes: &[Note], query: &str) -> Vec<PathBuf> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return vec![];
    }
    let mut scored: Vec<(u32, &Note)> = notes
        .iter()
        .filter_map(|n| {
            let name = n.path.file_stem()?.to_string_lossy().to_lowercase();
            let rel = n.name.to_lowercase();
            let score = if name.starts_with(&q) {
                0
            } else if name.contains(&q) {
                1
            } else if rel.contains(&q) {
                2
            } else if is_subsequence(&q, &name) {
                3
            } else if fs::read_to_string(&n.path).is_ok_and(|c| find_text(&c, query).is_some()) {
                4
            } else {
                return None;
            };
            Some((score, n))
        })
        .collect();
    scored.sort_by_key(|(s, n)| (*s, n.name.len(), n.name.to_lowercase()));
    scored
        .into_iter()
        .take(50)
        .map(|(_, n)| n.path.clone())
        .collect()
}

/// Put the PDFs and canvases named like `query` after the notes with a matching name, before the text matches.
pub(crate) fn add_pdfs(results: &mut Vec<PathBuf>, vault: &Path, query: &str) {
    let at = results.iter().position(|r| !name_has(r, query));
    let at = at.unwrap_or(results.len());
    let found = find_pdfs(vault, query).into_iter();
    results.splice(at..at, found.chain(find_canvases(vault, query)));
}

/// First case-insensitive match of `query` (trimmed) in `text`, as a byte range.
pub(crate) fn find_text(text: &str, query: &str) -> Option<Range<usize>> {
    let q: Vec<char> = query.trim().chars().flat_map(char::to_lowercase).collect();
    if q.is_empty() {
        return None;
    }
    // compare in place: lowercasing the whole text can change its byte offsets
    text.char_indices().find_map(|(start, _)| {
        let mut rest = q.iter();
        for (i, c) in text[start..].char_indices() {
            for l in c.to_lowercase() {
                if rest.next().is_some_and(|&x| x != l) {
                    return None;
                }
            }
            if rest.as_slice().is_empty() {
                return Some(start..start + i + c.len_utf8());
            }
        }
        None
    })
}

/// Every non-overlapping match of `query` in `text`.
pub(crate) fn find_all(text: &str, query: &str) -> Vec<Range<usize>> {
    let mut out: Vec<Range<usize>> = vec![];
    let mut at = 0;
    while let Some(r) = find_text(&text[at..], query) {
        out.push(at + r.start..at + r.end);
        at += r.end;
    }
    out
}

/// The line of `text` around its first match of `query`, and the match's byte range in it.
/// A long lead-in is cut with "…" so the match stays visible in a narrow row.
pub(crate) fn snippet(text: &str, query: &str) -> Option<(String, Range<usize>)> {
    const LEAD: usize = 16;
    let m = find_text(text, query)?;
    let line_start = text[..m.start].rfind('\n').map_or(0, |i| i + 1);
    let line_end = text[m.end..].find('\n').map_or(text.len(), |i| m.end + i);
    let lead = text[line_start..m.start].trim_start();
    let skip = lead.chars().count().saturating_sub(LEAD);
    let mut out = String::from(if skip > 0 { "…" } else { "" });
    out.extend(lead.chars().skip(skip));
    let start = out.len();
    out.push_str(text[m.start..line_end].trim_end());
    Some((out, start..start + m.len()))
}

/// Undirected `[[link]]` edges between notes, as index pairs into `notes` (`a < b`,
/// no duplicates, no self-links). Links to missing notes are ignored.
pub(crate) fn link_edges(notes: &[Note]) -> Vec<(usize, usize)> {
    let mut edges = std::collections::BTreeSet::new();
    for (i, n) in notes.iter().enumerate() {
        let Ok(text) = fs::read_to_string(&n.path) else {
            continue;
        };
        for target in crate::live::wikilinks(&text) {
            let Some(t) = find_note(notes, target) else {
                continue;
            };
            if let Some(j) = notes.iter().position(|m| m.path == t.path)
                && j != i
            {
                edges.insert((i.min(j), i.max(j)));
            }
        }
    }
    edges.into_iter().collect()
}

/// Notes and the PDFs they link to, each pair once. Missing PDFs are ignored.
pub(crate) fn pdf_edges(vault: &Path, notes: &[Note]) -> Vec<(PathBuf, PathBuf)> {
    use crate::live::LinkHit::{Url, Wiki};
    let files = vault_files(vault);
    let mut edges = std::collections::BTreeSet::new();
    for n in notes {
        let Ok(text) = fs::read_to_string(&n.path) else {
            continue;
        };
        let dir = n.path.parent().unwrap_or(vault);
        for (Wiki(t) | Url(t), _) in crate::live::links(&text) {
            if is_pdf_link(&t)
                && let Some(pdf) = pdf_among(&files, vault, dir, &t)
            {
                edges.insert((n.path.clone(), pdf));
            }
        }
    }
    edges.into_iter().collect()
}

/// True if all chars of `needle` appear in `hay` in order (e.g. "mtg" in "meeting").
pub(crate) fn is_subsequence(needle: &str, hay: &str) -> bool {
    let mut it = hay.chars();
    needle.chars().all(|c| it.any(|h| h == c))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn watch_reports_changes() {
        let v = std::env::temp_dir().join(format!("notefy-watch-{}", std::process::id()));
        let _ = fs::remove_dir_all(&v);
        fs::create_dir_all(v.join("sub")).unwrap();
        fs::create_dir_all(v.join(".notefy")).unwrap();
        let before = listing(&v);
        // text, hidden files and other kinds change nothing that is shown
        for f in ["sub/pic.png", ".notefy/x.md", ".a.md.swp"] {
            fs::write(v.join(f), "").unwrap();
        }
        assert_eq!(listing(&v), before);

        let vault = Arc::new(Mutex::new(v.clone()));
        let rx = watch(vault.clone(), Duration::from_millis(20), || {});
        let wait = || rx.recv_timeout(Duration::from_secs(10));
        wait().unwrap(); // the start
        for f in ["new.md", "sub/new.PDF"] {
            fs::write(v.join(f), "").unwrap();
            wait().unwrap();
        }
        fs::write(v.join("new.md"), "other text").unwrap();
        assert!(rx.recv_timeout(Duration::from_millis(300)).is_err());
        fs::remove_file(v.join("new.md")).unwrap();
        wait().unwrap();
        *vault.lock().unwrap() = v.join("sub"); // another vault
        wait().unwrap();
        fs::remove_dir_all(&v).unwrap();
    }

    #[test]
    fn missing_notes_go_next_to_the_linking_one() {
        let v = std::env::temp_dir().join(format!("notefy-newnote-{}", std::process::id()));
        let _ = fs::remove_dir_all(&v);
        let dir = v.join("sub");
        fs::create_dir_all(&dir).unwrap();
        let new = |t: &str| new_note_path(&v, &dir, t);
        assert_eq!(new("New ü"), Some(dir.join("New ü.md")));
        assert_eq!(new(" New.md "), Some(dir.join("New.md")));
        assert_eq!(new("v1.2"), Some(dir.join("v1.2.md")));
        assert_eq!(new("other/New"), Some(v.join("other/New.md"))); // like find_note
        for bad in [
            "",
            ".md",
            "../../x",
            "/etc/x",
            "a/../../x",
            ".hidden",
            ".git/x",
            "a\\b",
        ] {
            assert_eq!(new(bad), None, "{bad}");
        }

        fs::write(v.join("top.md"), "").unwrap();
        fs::write(dir.join("has%20it.md"), "").unwrap();
        let linked = |t: &str| linked_note(&v, &dir, t);
        assert_eq!(linked("New%20one.md"), Some(dir.join("New one.md")));
        assert_eq!(
            linked("<deep/New one.md>"),
            Some(dir.join("deep/New one.md"))
        );
        assert_eq!(linked("../top.md#part"), Some(v.join("top.md")));
        assert_eq!(linked("top.md"), Some(v.join("top.md"))); // there, from the vault
        assert_eq!(linked("has%20it.md"), Some(dir.join("has%20it.md"))); // literal name wins
        assert_eq!(linked("../../x.md"), None);
        assert!(is_note_link("a.md#x") && !is_note_link("https://a/b.md") && !is_note_link("a"));

        let note = dir.join("deep/n.md");
        create_note(&note).unwrap();
        fs::write(&note, "text").unwrap();
        create_note(&note).unwrap(); // never over a file
        assert_eq!(fs::read_to_string(&note).unwrap(), "text");
        fs::remove_dir_all(&v).unwrap();
    }

    #[test]
    fn pdf_links() {
        for yes in ["a.pdf", "x/My File.PDF", "<a b.pdf>", "a.pdf#page=2"] {
            assert!(is_pdf_link(yes), "{yes}");
        }
        for no in ["https://x.y/a.pdf", "a.md", "Note", "pdf", "#a"] {
            assert!(!is_pdf_link(no), "{no}");
        }
        let v = std::env::temp_dir().join(format!("notefy-pdf-{}", std::process::id()));
        fs::create_dir_all(v.join("sub/docs")).unwrap();
        for f in ["top.pdf", "sub/docs/My ü.pdf", "sub/50%25.pdf", "note.md"] {
            fs::write(v.join(f), "").unwrap();
        }
        let find = |t: &str| find_pdf(&v, &v.join("sub"), t);
        assert_eq!(find("../top.pdf"), Some(v.join("top.pdf")));
        assert_eq!(find("top.pdf#page=2"), Some(v.join("top.pdf")));
        for t in [
            "docs/My%20%C3%BC.pdf",
            "<docs/My ü.pdf>",
            "sub/docs/My ü.pdf",
            "my ü.pdf",
        ] {
            assert_eq!(find(t), Some(v.join("sub/docs/My ü.pdf")), "{t}");
        }
        assert_eq!(find("50%25.pdf"), Some(v.join("sub/50%25.pdf"))); // literal name wins
        assert_eq!(find("other/top.pdf"), None);
        assert_eq!(find("missing.pdf"), None);
        assert_eq!(percent_decode("a%2"), "a%2");

        // adding: copied, never over another file; one in the vault stays where it is
        let out = v.with_extension("outside");
        fs::create_dir_all(&out).unwrap();
        fs::write(out.join("New.pdf"), "1").unwrap();
        let source = v.join(SOURCE_DIR);
        assert_eq!(
            add_source(&v, &out.join("New.pdf")),
            Ok(source.join("New.pdf"))
        );
        assert_eq!(
            add_source(&v, &out.join("New.pdf")),
            Ok(source.join("New 1.pdf"))
        );
        assert_eq!(fs::read_to_string(source.join("New.pdf")).unwrap(), "1");
        assert_eq!(add_source(&v, &v.join("top.pdf")), Ok(v.join("top.pdf")));
        assert!(add_source(&v, &v.join("note.md")).is_err());
        assert!(add_source(&v, &out.join("missing.pdf")).is_err());
        assert!(!source.join("missing.pdf").exists());
        assert_eq!(find("New.pdf"), Some(source.join("New.pdf"))); // linked by name
        let names = |q: &str| -> Vec<_> {
            let found = find_pdfs(&v, q).into_iter();
            found.map(|f| stem(&f)).collect()
        };
        assert_eq!(names(" new"), ["New 1", "New"]);
        assert_eq!(names("").len(), 5);

        // the tree shows notes only; Source appears once it holds one
        let tree = || scan_dir(&v, &v, &mut vec![]).unwrap();
        let dirs = || -> Vec<_> { tree().dirs.into_iter().map(|d| d.name).collect() };
        assert_eq!(
            (tree().files, dirs()),
            (vec![v.join("note.md")], vec!["sub".to_string()])
        );
        fs::write(source.join("n.md"), "").unwrap();
        assert_eq!(dirs(), ["Source", "sub"]);
        // never the code blocks' files
        fs::create_dir_all(v.join(CODES_DIR).join("python")).unwrap();
        fs::write(v.join(CODES_DIR).join("odd.md"), "").unwrap();
        assert_eq!(dirs(), ["Source", "sub"]);
        fs::remove_dir_all(&out).unwrap();
        fs::remove_dir_all(&v).unwrap();
    }

    #[test]
    fn relative_paths() {
        let v = Path::new("/v");
        assert_eq!(
            relative_path(v, Path::new("/v/attachments/a.png")),
            PathBuf::from("attachments/a.png")
        );
        assert_eq!(
            relative_path(&v.join("English"), Path::new("/v/attachments/a.png")),
            PathBuf::from("../attachments/a.png")
        );
    }

    #[test]
    fn images_only_from_the_vault() {
        let root = std::env::temp_dir().join(format!("notefy-image-{}", std::process::id()));
        let v = root.join("v");
        fs::create_dir_all(v.join("sub")).unwrap();
        for f in ["v/a b.PNG", "v/x.svg", "secret.png"] {
            fs::write(root.join(f), "").unwrap();
        }
        let find = |t: &str| find_image(&v, &v.join("sub"), t);
        for yes in ["../a%20b.PNG", "<../a b.PNG>", "a b.PNG"] {
            assert_eq!(find(yes), Some(v.join("a b.PNG")), "{yes}");
        }
        let outside = root.join("secret.png").to_string_lossy().into_owned();
        for no in [
            "../../secret.png",
            &outside,
            "../x.svg",
            "gone.png",
            "https://x.y/a.png",
        ] {
            assert_eq!(find(no), None, "{no}");
        }
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn scan_builds_tree_of_md_only() {
        let v = std::env::temp_dir().join(format!("notefy-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&v);
        for d in [
            "Projects/Rust",
            "Journal/2026",
            "empty",
            ".hidden",
            "Assets",
        ] {
            fs::create_dir_all(v.join(d)).unwrap();
        }
        for f in [
            "Inbox.md",
            "Projects/Roadmap.md",
            "Projects/Rust/egui.md",
            "Journal/2026/Nov.md",
            ".hidden/x.md",
        ] {
            fs::write(v.join(f), "# x").unwrap();
        }
        fs::write(v.join("Assets/pic.png"), "x").unwrap();

        let mut notes = vec![];
        let t = scan_dir(&v, &v, &mut notes).unwrap();
        let names: Vec<_> = t.dirs.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, ["Assets", "empty", "Journal", "Projects"]); // hidden dropped
        assert_eq!(t.files.len(), 1);
        assert!(t.dirs[0].files.is_empty()); // pic.png is not listed
        let proj = &t.dirs[3];
        assert_eq!(proj.dirs[0].name, "Rust");
        assert_eq!(proj.files.len(), 1);
        assert_eq!(notes.len(), 4);
        // cloud upload takes every non-hidden file, attachments included
        let mut all: Vec<_> = vault_files(&v)
            .iter()
            .map(|p| p.strip_prefix(&v).unwrap().to_path_buf())
            .collect();
        all.sort();
        assert_eq!(all.len(), 5);
        assert!(all.contains(&PathBuf::from("Assets/pic.png")));
        fs::remove_dir_all(&v).unwrap();
    }

    #[test]
    fn wikilinks_use_file_name() {
        let note = |rel: &str| Note {
            path: PathBuf::from(format!("/v/{rel}.md")),
            name: rel.into(),
        };
        let notes = [note("First_Sem/English/test"), note("a/dup"), note("b/dup")];
        let test = Path::new("/v/First_Sem/English/test.md");
        assert_eq!(wikilink(&notes, test), "[[test]]");
        assert_eq!(wikilink(&notes, Path::new("/v/b/dup.md")), "[[b/dup|dup]]"); // name clash
        assert_eq!(
            find_note(&notes, "Test").map(|n| n.path.as_path()),
            Some(test)
        );
        assert_eq!(find_note(&notes, "b/dup").unwrap().name, "b/dup");
        assert!(find_note(&notes, "nope").is_none());
    }

    #[test]
    fn rebase_paths() {
        let (src, dest) = (Path::new("/v/a"), Path::new("/v/b/a"));
        assert_eq!(rebase(src, src, dest), Some(dest.to_path_buf()));
        assert!(
            !rebase(src, src, dest)
                .unwrap()
                .to_string_lossy()
                .ends_with('/')
        );
        assert_eq!(
            rebase(Path::new("/v/a/n.md"), src, dest),
            Some(PathBuf::from("/v/b/a/n.md"))
        );
        assert_eq!(rebase(Path::new("/v/ab.md"), src, dest), None);
    }

    #[test]
    fn move_path_rules() {
        let v = std::env::temp_dir().join(format!("notefy-mv-{}", std::process::id()));
        let _ = fs::remove_dir_all(&v);
        fs::create_dir_all(v.join("a/sub")).unwrap();
        fs::create_dir_all(v.join("b")).unwrap();
        fs::write(v.join("note.md"), "x").unwrap();
        fs::write(v.join("b/note.md"), "existing").unwrap();
        fs::write(v.join("a/other.md"), "y").unwrap();

        // same folder: no-op
        assert_eq!(move_path(&v.join("note.md"), &v), Ok(None));
        // name clash: refused, nothing overwritten
        assert!(move_path(&v.join("note.md"), &v.join("b")).is_err());
        assert_eq!(fs::read_to_string(v.join("b/note.md")).unwrap(), "existing");
        // folder into itself / its child: refused
        assert!(move_path(&v.join("a"), &v.join("a/sub")).is_err());
        // file into folder
        assert_eq!(
            move_path(&v.join("a/other.md"), &v.join("b")),
            Ok(Some(v.join("b/other.md")))
        );
        assert!(v.join("b/other.md").exists() && !v.join("a/other.md").exists());
        // folder into folder
        assert_eq!(
            move_path(&v.join("a"), &v.join("b")),
            Ok(Some(v.join("b/a")))
        );
        assert!(v.join("b/a/sub").is_dir());
        fs::remove_dir_all(&v).unwrap();
    }

    #[test]
    fn pdf_graph_edges() {
        let v = std::env::temp_dir().join(format!("notefy-pdflinks-{}", std::process::id()));
        let _ = fs::remove_dir_all(&v);
        fs::create_dir_all(v.join("Source")).unwrap();
        fs::create_dir_all(v.join("sub")).unwrap();
        for f in ["P q.pdf", "C# [1].pdf", "unlinked.pdf"] {
            fs::write(v.join("Source").join(f), "").unwrap();
        }
        let a = "é [[b]][p](Source/P%20q.pdf)[[p q.PDF#page=2|again]] [[C# [1].pdf]] [[gone.pdf]]\n\
                 [web](https://x.y/P%20q.pdf) [[open";
        fs::write(v.join("a.md"), a).unwrap();
        fs::write(v.join("sub/b.md"), "[x](<../Source/P q.pdf>)").unwrap();
        let mut notes = vec![];
        scan_dir(&v, &v, &mut notes);
        let (p, c) = (v.join("Source/P q.pdf"), v.join("Source/C# [1].pdf"));
        assert_eq!(
            pdf_edges(&v, &notes),
            [
                (v.join("a.md"), c),
                (v.join("a.md"), p.clone()),
                (v.join("sub/b.md"), p)
            ]
        );
        fs::remove_dir_all(&v).unwrap();
    }

    #[test]
    fn link_graph_edges() {
        let v = std::env::temp_dir().join(format!("notefy-links-{}", std::process::id()));
        let _ = fs::remove_dir_all(&v);
        fs::create_dir_all(v.join("sub")).unwrap();
        fs::write(v.join("a.md"), "[[b]] [[sub/c|C]] [[a]] [[missing]]").unwrap();
        fs::write(v.join("b.md"), "back to [[A]]").unwrap();
        fs::write(v.join("sub/c.md"), "").unwrap();
        fs::write(v.join("lonely.md"), "").unwrap();
        let mut notes = vec![];
        scan_dir(&v, &v, &mut notes);
        let names: Vec<_> = link_edges(&notes)
            .iter()
            .map(|&(i, j)| (notes[i].name.clone(), notes[j].name.clone()))
            .map(|(a, b)| if a < b { (a, b) } else { (b, a) })
            .collect();
        assert_eq!(names.len(), 2); // a–b once (both directions), a–c; no self/missing
        assert!(names.contains(&("a".into(), "b".into())));
        assert!(names.contains(&("a".into(), "sub/c".into())));
        fs::remove_dir_all(&v).unwrap();
    }

    #[test]
    fn finds_text_and_snippets() {
        assert_eq!(find_text("Café ÉTÉ", " été "), Some(6..11));
        assert_eq!(find_text("İx", "x"), Some(2..3)); // lowercase is longer than the original
        assert_eq!(find_text("abc", "  "), None);
        assert_eq!(find_all("aAa b a", "a"), [0..1, 1..2, 2..3, 6..7]);
        let text = "# T\n  the quick brown fox jumps over ñ Dogs \nend";
        let (s, r) = snippet(text, "dogs").unwrap();
        assert_eq!((s.as_str(), &s[r]), ("…ox jumps over ñ Dogs", "Dogs"));
        let (s, r) = snippet(text, "the QUICK").unwrap();
        assert_eq!(&s[r], "the quick");
        assert!(s.starts_with("the quick brown"));
    }

    #[test]
    fn search_ranking() {
        let v = std::env::temp_dir().join(format!("notefy-search-{}", std::process::id()));
        let _ = fs::remove_dir_all(&v);
        fs::create_dir_all(v.join("work")).unwrap();
        fs::write(v.join("meeting notes.md"), "agenda").unwrap();
        fs::write(v.join("work/team meeting.md"), "x").unwrap();
        fs::write(v.join("ideas.md"), "talk about the meeting later").unwrap();
        fs::write(v.join("todo.md"), "nothing").unwrap();
        let mut notes = vec![];
        scan_dir(&v, &v, &mut notes);
        let names = |q| -> Vec<String> {
            search_notes(&notes, q)
                .iter()
                .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
                .collect()
        };
        // prefix, then substring, then content
        assert_eq!(
            names("meet"),
            ["meeting notes.md", "team meeting.md", "ideas.md"]
        );
        assert_eq!(names("mtg"), ["meeting notes.md", "team meeting.md"]); // fuzzy
        assert_eq!(names("WORK"), ["team meeting.md"]); // folder path, case-insensitive
        assert!(names("zzz").is_empty());
        assert_eq!(names("THE meeting Later"), ["ideas.md"]); // content, case-insensitive
        fs::remove_dir_all(&v).unwrap();
    }
}
