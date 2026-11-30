//! The list of math expressions (`assets/math.txt`) behind the Help page and the
//! "Insert math expression" search. No UI here.

use std::sync::LazyLock;

pub struct Section {
    pub title: &'static str,
    pub intro: &'static str,
    pub entries: Vec<Entry>,
}

#[derive(Clone, Copy)]
pub struct Entry {
    /// LaTeX without the `$`s.
    pub tex: &'static str,
    pub desc: &'static str,
}

pub static SECTIONS: LazyLock<Vec<Section>> = LazyLock::new(|| {
    let mut out: Vec<Section> = vec![];
    for line in include_str!("../assets/math.txt").lines() {
        if let Some(title) = line.strip_prefix("== ") {
            out.push(Section {
                title,
                intro: "",
                entries: vec![],
            });
        } else if let Some(s) = out.last_mut() {
            match (line.strip_prefix("> "), line.split_once('\t')) {
                (Some(intro), _) => s.intro = intro,
                (_, Some((tex, desc))) => s.entries.push(Entry { tex, desc }),
                _ => {}
            }
        }
    }
    out
});

/// Entries containing every word of `query` in their LaTeX, description or section title;
/// whole-word matches first. A word starting with `\` only matches LaTeX.
pub fn search(query: &str) -> Vec<Entry> {
    let words: Vec<&str> = query.split_whitespace().collect();
    let mut hits: Vec<(u32, Entry)> = vec![];
    for s in SECTIONS.iter() {
        for e in &s.entries {
            let scores: Option<Vec<u32>> = words.iter().map(|w| score(w, e, s.title)).collect();
            if let Some(scores) = scores {
                hits.push((scores.into_iter().max().unwrap_or(0), *e));
            }
        }
    }
    hits.sort_by_key(|h| h.0);
    hits.into_iter().map(|h| h.1).collect()
}

/// How well `word` matches (0 = best), `None` = not at all.
fn score(word: &str, e: &Entry, title: &str) -> Option<u32> {
    let parts = |s: &'static str| s.split(|c: char| !c.is_alphanumeric());
    let lower = word.to_lowercase();
    let (name, tex_only) = match word.strip_prefix('\\') {
        Some(n) => (n, true),
        None => (word, false),
    };
    let mut tokens: Vec<&str> = parts(e.tex).collect();
    if !tex_only {
        tokens.extend(parts(e.desc));
    }
    let name_low = name.to_lowercase();
    if !name.is_empty() {
        if tokens.contains(&name) {
            return Some(0);
        }
        if tokens.iter().any(|t| t.to_lowercase() == name_low) {
            return Some(1);
        }
        if tokens
            .iter()
            .any(|t| t.to_lowercase().starts_with(&name_low))
        {
            return Some(2);
        }
    }
    let within = |s: &str| s.to_lowercase().contains(&lower);
    if within(e.tex) || !tex_only && within(e.desc) {
        Some(3)
    } else {
        (!tex_only && within(title)).then_some(4)
    }
}

/// `query` as an expression to insert as typed, if it looks like math rather than search words.
pub fn typed(query: &str) -> Option<&str> {
    let q = query.trim().trim_matches('$').trim();
    let wordy = q.chars().all(|c| c.is_alphabetic() || c.is_whitespace());
    (!wordy).then_some(q)
}

/// `tex` as Markdown, and whether it goes on its own lines.
pub fn markdown(tex: &str) -> (String, bool) {
    if tex.contains(r"\begin{") || tex.contains(r"\tag") {
        (format!("$$\n{tex}\n$$"), true)
    } else {
        (format!("${tex}$"), false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{live, math::Math};

    /// Every listed expression must typeset, and be recognised as math once inserted.
    #[test]
    fn all_entries_work() {
        let math = Math {
            ctx: Default::default(),
            cache: Default::default(),
        };
        let mut bad = vec![];
        let mut seen = std::collections::HashSet::new();
        for e in SECTIONS.iter().flat_map(|s| &s.entries) {
            let (text, _) = markdown(e.tex);
            let inside = text.find(e.tex).unwrap() + e.tex.len();
            if math.get(e.tex, true).is_none()
                || !live::in_math(&text, inside)
                || !seen.insert(e.tex)
                || e.desc.is_empty()
            {
                bad.push(e.tex);
            }
        }
        assert!(bad.is_empty(), "{}\n{}", bad.len(), bad.join("\n"));
        assert!(seen.len() > 900);
    }

    #[test]
    fn searching() {
        let first = |q| search(q).first().map(|e| e.tex);
        assert_eq!(first("alpha"), Some(r"\alpha"));
        assert_eq!(first(r"\Gamma"), Some(r"\Gamma")); // case matters first
        assert_eq!(first("cube root"), Some(r"\sqrt[3]{x}"));
        assert!(search("GREEK").len() > 48);
        assert!(search("zzzz").is_empty());
        assert!(search("").len() > 900);
        assert_eq!(typed(" $x^2$ "), Some("x^2"));
        assert_eq!(typed("cube root"), None);
        assert_eq!(typed(""), None);
    }
}
