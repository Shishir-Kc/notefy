//! Links that follow the notes and PDFs they lead to: `find` them before something is renamed or
//! moved, `updated` then says how the notes must change. Writes nothing. No UI.

use crate::live::{self, LinkHit};
use crate::vault::*;
use std::{
    fs,
    ops::Range,
    path::{Path, PathBuf},
};

/// A note whose links lead somewhere.
pub(crate) struct Linking {
    note: PathBuf,
    text: String,
    links: Vec<(LinkHit, Range<usize>, PathBuf)>,
}

/// A note to be changed, if it still is as it was.
pub(crate) struct Edit {
    pub(crate) note: PathBuf,
    pub(crate) before: String,
    pub(crate) after: String,
    /// How many links change.
    pub(crate) links: usize,
}

/// Where a link in a note in `dir` leads now, if that is there.
fn resolve(
    files: &[PathBuf],
    notes: &[Note],
    vault: &Path,
    dir: &Path,
    hit: &LinkHit,
) -> Option<PathBuf> {
    match hit {
        LinkHit::Wiki(t) | LinkHit::Url(t) if is_pdf_link(t) => pdf_among(files, vault, dir, t),
        LinkHit::Wiki(t) => find_note(notes, t)
            .or_else(|| find_note(notes, t.split_once('#')?.0))
            .map(|n| n.path.clone()),
        LinkHit::Url(t) if is_note_link(t) => {
            linked_note(vault, dir, t).filter(|p| notes.iter().any(|n| n.path == *p))
        }
        LinkHit::Url(_) => None,
    }
}

/// The links of all notes but downloaded ones, which belong to somebody else.
pub(crate) fn find(vault: &Path, notes: &[Note]) -> Vec<Linking> {
    let files = vault_files(vault);
    let mut out = vec![];
    for n in notes {
        let Ok(text) = fs::read_to_string(&n.path) else {
            continue;
        };
        let dir = n.path.parent().unwrap_or(vault);
        let links: Vec<_> = live::links(&text)
            .into_iter()
            .filter_map(|(hit, span)| {
                let to = resolve(&files, notes, vault, dir, &hit)?;
                Some((hit, span, to))
            })
            .collect();
        if !links.is_empty() && crate::cloud::download_of(vault, &n.path).is_none() {
            out.push(Linking {
                note: n.path.clone(),
                text,
                links,
            });
        }
    }
    out
}

/// How to change the notes so their links lead where they did, after files were `moved`
/// (old path → new path). `notes`: the vault's notes now.
pub(crate) fn updated(
    vault: &Path,
    notes: &[Note],
    before: Vec<Linking>,
    moved: impl Fn(&Path) -> PathBuf,
) -> Vec<Edit> {
    let files = vault_files(vault);
    let mut out = vec![];
    for l in before {
        let note = moved(&l.note);
        let dir = note.parent().unwrap_or(vault);
        let leads_to = |hit: &LinkHit| resolve(&files, notes, vault, dir, hit);
        let (mut after, mut at, mut links) = (String::new(), 0, 0);
        for (hit, span, old) in &l.links {
            let new = moved(old);
            if leads_to(hit).as_ref() == Some(&new) {
                continue;
            }
            let link = &l.text[span.clone()];
            // only what certainly leads there
            let fixed = candidates(notes, vault, dir, link, hit, old, &new)
                .into_iter()
                .find(|c| match &live::links(c)[..] {
                    [(h, s)] => s.len() == c.len() && leads_to(h).as_ref() == Some(&new),
                    _ => false,
                });
            if let Some(fixed) = fixed {
                after += &l.text[at..span.start];
                after += &fixed;
                at = span.end;
                links += 1;
            }
        }
        if links > 0 {
            after += &l.text[at..];
            out.push(Edit {
                note,
                before: l.text,
                after,
                links,
            });
        }
    }
    out
}

/// What `link` (to `old`) could become to lead to `new`, the best first.
fn candidates(
    notes: &[Note],
    vault: &Path,
    dir: &Path,
    link: &str,
    hit: &LinkHit,
    old: &Path,
    new: &Path,
) -> Vec<String> {
    let name = |p: &Path| {
        let name = if is_pdf(p) {
            p.file_name()
        } else {
            p.file_stem()
        };
        name.unwrap_or_default().to_string_lossy().into_owned()
    };
    let slashes = |p: &Path| p.to_string_lossy().replace(std::path::MAIN_SEPARATOR, "/");
    let in_vault = new.strip_prefix(vault).map(slashes).ok();
    // `#heading`, unless the `#` is in the file's name
    let fragment = |t: &str| match t.rsplit_once('#') {
        Some((_, f)) if !name(old).contains('#') => format!("#{f}"),
        _ => String::new(),
    };
    match hit {
        LinkHit::Wiki(t) => {
            let label = link[2..link.len() - 2].split_once('|').map(|(_, l)| l);
            let f = fragment(t);
            // a label that only was the name
            let label = label.map(|l| if l == name(old) { name(new) } else { l.into() });
            let make = |to: &str, label: Option<&str>| match label {
                Some(l) => format!("[[{to}{f}|{l}]]"),
                None => format!("[[{to}{f}]]"),
            };
            let short = name(new);
            let full = in_vault.unwrap_or_default();
            let full = match is_pdf(new) {
                true => full.as_str(),
                false => full.trim_end_matches(".md"),
            };
            let long = make(full, label.as_deref().or(Some(&short)));
            let brief = make(&short, label.as_deref());
            let by_path = t.split('#').next().is_some_and(|t| t.contains('/'));
            // two notes with this name: which one it means would be luck
            let clash = |n: &&Note| n.path != new && name(&n.path).eq_ignore_ascii_case(&short);
            match (by_path, notes.iter().find(clash)) {
                (true, _) => vec![make(full, label.as_deref())],
                (false, Some(_)) => vec![long],
                (false, None) => vec![brief, long],
            }
        }
        LinkHit::Url(t) => {
            let Some(mid) = link.find("](") else {
                return vec![];
            };
            let angle = t.trim().starts_with('<');
            let f = fragment(t.trim().trim_end_matches('>'));
            let bare = new.file_name().map(|n| n.to_string_lossy().into_owned());
            let relative = relative(dir, new).map(|p| slashes(&p));
            let from_vault = old.strip_prefix(vault).is_ok_and(|p| {
                let path = t.trim_start_matches('<').replace("%20", " ");
                path.starts_with(&slashes(p))
            });
            let paths = match (t.contains('/'), from_vault) {
                (false, _) => [bare, relative, in_vault],
                (true, true) => [in_vault, relative, None],
                (true, false) => [relative, in_vault, None],
            };
            let make = |path: String| {
                let mut to = String::new();
                for c in path.chars() {
                    match c {
                        ' ' if angle => to.push(c),
                        ' ' | '(' | ')' | '<' | '>' | '%' | '#' => {
                            to += &format!("%{:02X}", c as u32);
                        }
                        c => to.push(c),
                    }
                }
                let to = match angle {
                    true => format!("<{to}{f}>"),
                    false => format!("{to}{f}"),
                };
                format!("{}{to})", &link[..mid + 2])
            };
            paths.into_iter().flatten().map(make).collect()
        }
    }
}

/// The way from the folder `dir` to `file`.
fn relative(dir: &Path, file: &Path) -> Option<PathBuf> {
    let up = dir
        .ancestors()
        .position(|a| !a.as_os_str().is_empty() && file.starts_with(a))?;
    let rest = file.strip_prefix(dir.ancestors().nth(up)?).ok()?;
    Some(
        std::iter::repeat_n("..", up)
            .collect::<PathBuf>()
            .join(rest),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Make a vault of `files`, rename `from` to `to` in it: the notes as they become.
    fn after(test: &str, files: &[(&str, &str)], from: &str, to: &str) -> Vec<(String, String)> {
        let v = std::env::temp_dir().join(format!("notefy-refs-{test}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&v);
        for (f, text) in files {
            fs::create_dir_all(v.join(f).parent().unwrap()).unwrap();
            fs::write(v.join(f), text).unwrap();
        }
        let scan = || {
            let mut notes = vec![];
            scan_dir(&v, &v, &mut notes);
            notes
        };
        let links = find(&v, &scan());
        let (old, new) = (v.join(from), v.join(to));
        fs::create_dir_all(new.parent().unwrap()).unwrap();
        fs::rename(&old, &new).unwrap();
        let moved = |p: &Path| rebase(p, &old, &new).unwrap_or(p.into());
        let edits = updated(&v, &scan(), links, moved);
        let mut out: Vec<_> = edits
            .into_iter()
            .map(|e| {
                assert_eq!(fs::read_to_string(&e.note).unwrap(), e.before);
                let note = e.note.strip_prefix(&v).unwrap();
                (note.to_string_lossy().replace('\\', "/"), e.after)
            })
            .collect();
        out.sort();
        fs::remove_dir_all(&v).unwrap();
        out
    }

    fn one(note: &str, text: &str) -> Vec<(String, String)> {
        vec![(note.into(), text.into())]
    }

    #[test]
    fn renamed_note() {
        let a = "é [[old]] [[OLD|see]] [[Old|Old]] [[old#Part]][[other]] [t](Old.md) [t](<Old.md#x>)\n\
                 [[Old]][x](./Old.md) [[missing]] [w](https://a.b/Old.md) Old `x`";
        let files = [
            ("a.md", a),
            ("Old.md", "[[Old]]"),
            ("other.md", "[[a]]"),
            ("Downloads/d/.notefy-download", "{}"),
            ("Downloads/d/mine.md", "[[Old]]"), // somebody else's
        ];
        let new = "é [[New (1)]] [[New (1)|see]] [[New (1)|New (1)]] [[New (1)#Part]][[other]] \
                   [t](New%20%281%29.md) [t](<New %281%29.md#x>)\n\
                   [[New (1)]][x](New%20%281%29.md) [[missing]] [w](https://a.b/Old.md) Old `x`";
        let want = [("New (1).md", "[[New (1)]]"), ("a.md", new)];
        let got = after("rename", &files, "Old.md", "New (1).md");
        assert_eq!(got, want.map(|(n, t)| (n.to_string(), t.to_string())));
        assert_eq!(
            after("none", &[("a.md", "x"), ("b.md", "")], "b.md", "c.md"),
            []
        );
    }

    #[test]
    fn same_names_stay_apart() {
        // `[[new]]` would be the other one
        let files = [
            ("a.md", "[[old]] [[sub/new]]"),
            ("old.md", ""),
            ("sub/new.md", ""),
        ];
        let got = after("clash", &files, "old.md", "z/new.md");
        assert_eq!(got, one("a.md", "[[z/new|new]] [[sub/new]]"));
        // `[[new]]` was the other one, and stays it
        let files = [("a.md", "[[new]]"), ("old.md", ""), ("sub/new.md", "")];
        let got = after("stay", &files, "old.md", "new.md");
        assert_eq!(got, one("a.md", "[[sub/new|new]]"));
    }

    #[test]
    fn moved_folder_and_pdf() {
        let files = [
            (
                "a.md",
                "[[dir/n|n]] [[n]] [x](dir/n.md) [p](dir/P%20q.pdf#page=2) [[P q.pdf]]",
            ),
            ("dir/n.md", "[back](../a.md) [near](m.md)"),
            ("dir/m.md", ""),
            ("dir/P q.pdf", ""),
        ];
        let got = after("folder", &files, "dir", "up/new dir");
        let a = "[[up/new dir/n|n]] [[n]] [x](up/new%20dir/n.md) [p](up/new%20dir/P%20q.pdf#page=2) [[P q.pdf]]";
        // `../a.md` is the vault's `a.md` no more
        let want = [
            ("a.md", a),
            ("up/new dir/n.md", "[back](../../a.md) [near](m.md)"),
        ];
        assert_eq!(got, want.map(|(n, t)| (n.to_string(), t.to_string())));

        let files = [
            ("a.md", "[[old.pdf|old.pdf]] [[old.pdf#page=3]]"),
            ("S/old.pdf", ""),
        ];
        let got = after("pdf", &files, "S/old.pdf", "S/C# 2.pdf");
        assert_eq!(
            got,
            one("a.md", "[[C# 2.pdf|C# 2.pdf]] [[C# 2.pdf#page=3]]")
        );
    }
}
