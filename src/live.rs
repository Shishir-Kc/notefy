//! Obsidian-style "live preview": the editor shows the raw Markdown source, but
//! styled in place (big headings, bold, italic, code, links…). Syntax markers
//! (`#`, `**`, `[[`, …) are hidden except where the cursor is: line markers on the cursor's
//! line, inline ones at the cursor, so you can still edit them.

use crate::math::{Formula, Math};
use crate::tasks::{self, Task};
use eframe::egui::{
    Align, Color32, FontFamily, FontId, Stroke, TextureHandle, Vec2,
    text::{LayoutJob, LayoutSection, TextFormat},
};
use std::{
    ops::{Range, RangeInclusive},
    rc::Rc,
};

pub struct Theme {
    pub text: Color32,
    pub muted: Color32,
    pub link: Color32,
    pub code_bg: Color32,
    pub mark_bg: Color32,
    pub size: f32,
    /// Advance of one character (the font is monospace); used to align table columns.
    pub char_w: f32,
    /// Baseline below the middle of a text line (egui centres text in its line height), in
    /// font sizes.
    pub baseline: f32,
    pub math: Math,
    /// The tasks `{name}` can mean, and their colors by status.
    pub tasks: Rc<[Task]>,
    pub task_colors: [Color32; 3],
    /// Room (points) to leave under code block `n` (`CodeBlock::n`) for its output.
    pub code_out: Rc<std::collections::HashMap<usize, f32>>,
    /// The images that can be drawn, by link target; others stay text.
    pub images: Rc<std::collections::HashMap<String, TextureHandle>>,
}

impl Theme {
    /// Advance of one hidden (0.5pt) character.
    pub fn hidden_w(&self) -> f32 {
        self.char_w * 0.5 / self.size
    }
}

/// Is byte `at` inside the `$`s of a formula (also an empty `$$` block)?
pub fn in_math(src: &str, at: usize) -> bool {
    let (mut off, mut in_code, mut block_end) = (0, false, 0);
    for line in src.split_inclusive('\n') {
        let start = off;
        off += line.len();
        if start < block_end {
            continue;
        }
        if is_fence(line) {
            in_code = !in_code;
            continue;
        }
        let body = line.trim_start();
        if in_code {
            continue;
        }
        let open = start + line.len() - body.len() + 2;
        if body.starts_with("$$")
            && let Some(len) = src[open..].find("$$")
        {
            let close = open + len;
            let after = src[close + 2..].lines().next().unwrap_or("");
            if after.trim().is_empty() {
                if (open..=close).contains(&at) {
                    return true;
                }
                block_end = close + 2;
                continue;
            }
        }
        let mut i = 0;
        while let Some(o) = line[i..].find(['$', '`']) {
            let p = i + o;
            let rest = &line[p..];
            i = p + 1;
            if let Some(code) = rest.strip_prefix('`') {
                i += code.find('`').map_or(0, |e| e + 1);
            } else if !line[..p].ends_with('\\')
                && let Some(m) = math_at(rest)
            {
                let d = if m.display { 2 } else { 1 };
                if (start + p + d..=start + p + m.len - d).contains(&at) {
                    return true;
                }
                i = p + m.len;
            }
        }
    }
    false
}

/// A math formula at the start of a text.
struct MathSrc<'a> {
    tex: &'a str,
    /// `$$…$$` (set large) instead of `$…$`.
    display: bool,
    /// Bytes including the `$`s.
    len: usize,
}

/// The formula `s` starts with. Like pandoc, `$` next to a space or a closing `$` before a
/// digit is no formula, so prices ("$5 and $6") stay text.
fn math_at(s: &str) -> Option<MathSrc<'_>> {
    let d = if s.starts_with("$$") { "$$" } else { "$" };
    let body = s.strip_prefix(d)?;
    let end = body.match_indices(d).map(|(i, _)| i).find(|&i| {
        let escaped = body[..i].ends_with('\\') && !body[..i].ends_with("\\\\");
        !escaped && (d == "$$" || !body[..i].ends_with(char::is_whitespace))
    })?;
    let tex = &body[..end];
    let after = &body[end + d.len()..];
    let price = d == "$"
        && (tex.starts_with(char::is_whitespace)
            || after.starts_with(|c: char| c.is_ascii_digit()));
    (!price && !tex.trim().is_empty()).then_some(MathSrc {
        tex,
        display: d == "$$",
        len: end + 2 * d.len(),
    })
}

/// A `$$…$$` block `s` starts with: may span lines, nothing after it on its last line.
fn math_block_at(s: &str) -> Option<MathSrc<'_>> {
    let m = math_at(s).filter(|m| m.display && !m.tex.contains("```"))?;
    let rest = s[m.len..].lines().next().unwrap_or("");
    rest.trim().is_empty().then_some(m)
}

/// A formula hidden in a `layout`, to be painted over the gap left for it.
pub struct Placed {
    /// Char offset right after its first `$`. (The one before it can be the end of the
    /// previous row when the formula starts a wrapped row.)
    pub at: usize,
    /// Gap before the character at `at`.
    pub gap: f32,
    pub formula: Rc<Formula>,
    pub width: f32,
    /// Height of the text line it is in (its row can be taller).
    pub line_height: f32,
    /// A `$$` block with rows of its own.
    pub block: bool,
    /// Its text is in the middle of the row (tables), not at the bottom.
    pub centered: bool,
}

/// The formulas hidden in `job`: the only text with letter spacing is their second `$`/char
/// (see `Writer::formula`).
pub fn formulas(job: &LayoutJob, th: &Theme) -> Vec<Placed> {
    let mut out = vec![];
    for w in job.sections.windows(2) {
        if w[1].format.extra_letter_spacing <= 0.0 {
            continue;
        }
        let start = w[0].byte_range.start.0;
        let s = &job.text[start..];
        let before = job.text[..start].rsplit('\n').next().unwrap_or("");
        let block = before.trim().is_empty().then(|| math_block_at(s)).flatten();
        let line = s.split('\n').next().unwrap_or("");
        let is_block = block.is_some();
        let Some(m) = block.or_else(|| math_at(line)) else {
            continue;
        };
        let Some(formula) = th.math.get(m.tex, m.display) else {
            continue;
        };
        let n = s[..m.len].split('\n').next().unwrap_or("").chars().count();
        out.push(Placed {
            at: job.text[..start].chars().count() + 1,
            gap: w[1].format.extra_letter_spacing,
            formula,
            width: w[1].format.extra_letter_spacing + n as f32 * th.hidden_w(),
            line_height: w[0].format.line_height.unwrap_or(0.0),
            block: is_block,
            centered: w[1].format.valign == Align::Center,
        });
    }
    out
}

/// Height of a canvas space drawn in a note, in font sizes.
/// shortcut: fixed, the drawing is fitted inside; size it from the space's shape if that looks empty.
pub const EMBED_H: f32 = 18.0;

/// The canvas space a line draws: `![[Name.canvas#Space]]` alone on it (gives `Name.canvas#Space`).
pub fn canvas_embed(line: &str) -> Option<&str> {
    let t = line.trim().strip_prefix("![[")?.strip_suffix("]]")?;
    let (file, space) = t.split_once('#')?;
    let ok = !t.contains("]]") && !space.trim().is_empty();
    (ok && file.to_ascii_lowercase().ends_with(".canvas")).then_some(t)
}

/// Tallest an image is drawn in a note, in font sizes.
const IMAGE_H: f32 = 40.0;

/// How large an image is drawn: its own size, shrunk to the text's width and `IMAGE_H`.
pub fn image_size(own: Vec2, font: f32, wrap: f32) -> Vec2 {
    own * (wrap / own.x).min(font * IMAGE_H / own.y).min(1.0)
}

/// The image a line draws: `![alt](file)` alone on it (gives `file`).
fn image_line(line: &str) -> Option<&str> {
    let t = line.trim().strip_prefix("![")?.strip_suffix(')')?;
    let (_, file) = t.split_once("](")?;
    (!file.contains("](")).then_some(file)
}

/// Images drawn in `src`, like `canvas_embeds`.
pub fn images(src: &str) -> Vec<(usize, usize, &str)> {
    own_lines(src, image_line)
}

/// Canvas spaces drawn in `src`, outside code blocks: (line index, its first char, target).
pub fn canvas_embeds(src: &str) -> Vec<(usize, usize, &str)> {
    own_lines(src, canvas_embed)
}

fn own_lines(src: &str, target: fn(&str) -> Option<&str>) -> Vec<(usize, usize, &str)> {
    let (mut out, mut in_code, mut chars) = (vec![], false, 0);
    for (idx, line) in src.split_inclusive('\n').enumerate() {
        if is_fence(line) {
            in_code = !in_code;
        } else if !in_code && let Some(t) = target(line) {
            out.push((idx, chars, t));
        }
        chars += line.chars().count();
    }
    out
}

/// Does the line open or close a fenced code block (``` or ~~~)?
pub fn is_fence(line: &str) -> bool {
    let t = line.trim_start();
    t.starts_with("```") || t.starts_with("~~~")
}

/// A closed fenced code block: `~~~python hello.py`, the code, `~~~`.
#[derive(Debug, PartialEq)]
pub struct CodeBlock {
    /// Its number among the note's code blocks, from 0.
    pub n: usize,
    /// First word after the fence, lowercase (`python`).
    pub lang: String,
    /// Second word after the fence, if any (`hello.py`).
    pub name: Option<String>,
    /// Line indices of the opening and closing fences.
    pub open: usize,
    pub close: usize,
    /// Bytes of the lines between the fences.
    pub code: Range<usize>,
}

/// Room left of code lines (and the fence's label) in a note, inside its panel (points).
pub const CODE_GUTTER: f32 = 18.0;
/// Height of a code block's header row (its opening fence), in font sizes.
pub const CODE_HEAD: f32 = 2.2;

/// Language (lowercase) and file name of an opening fence: `~~~python hello.py`, or just
/// `~~~hello.py` (the language from the extension).
fn fence_info(line: &str) -> (String, Option<String>) {
    let info = line.trim().trim_start_matches(['`', '~']);
    let mut words = info.split_whitespace();
    let first = words.next().unwrap_or("");
    match first.rsplit_once('.') {
        Some((stem, "py")) if !stem.is_empty() => ("python".into(), Some(first.into())),
        Some((stem, "java")) if !stem.is_empty() => ("java".into(), Some(first.into())),
        _ => (first.to_lowercase(), words.next().map(str::to_string)),
    }
}

/// The note's closed code blocks.
pub fn code_blocks(src: &str) -> Vec<CodeBlock> {
    let (mut out, mut open, mut n, mut off) = (vec![], None, 0, 0);
    for (idx, line) in src.split_inclusive('\n').enumerate() {
        let start = off;
        off += line.len();
        if !is_fence(line) {
            continue;
        }
        match open.take() {
            None => {
                let (lang, name) = fence_info(line);
                open = Some((idx, off, lang, name));
            }
            Some((first, code, lang, name)) => {
                out.push(CodeBlock {
                    n,
                    lang,
                    name,
                    open: first,
                    close: idx,
                    code: code..start,
                });
                n += 1;
            }
        }
    }
    out
}

/// Kinds of token `code_spans` finds (index into `SYNTAX`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tok {
    Keyword,
    Str,
    Comment,
    Number,
    Function,
    Builtin,
}

/// Token colors (One Dark, as code blocks on claude.ai look), by `Tok`.
pub const SYNTAX: [Color32; 6] = [
    Color32::from_rgb(0xc6, 0x78, 0xdd),
    Color32::from_rgb(0x98, 0xc3, 0x79),
    Color32::from_rgb(0x7f, 0x84, 0x8e),
    Color32::from_rgb(0xd1, 0x9a, 0x66),
    Color32::from_rgb(0x61, 0xaf, 0xef),
    Color32::from_rgb(0x61, 0xaf, 0xef),
];

const PY_KEYWORDS: &[&str] = &[
    "False", "None", "True", "and", "as", "assert", "async", "await", "break", "class", "continue",
    "def", "del", "elif", "else", "except", "finally", "for", "from", "global", "if", "import",
    "in", "is", "lambda", "match", "nonlocal", "not", "or", "pass", "raise", "return", "try",
    "while", "with", "yield", "self",
];
const PY_BUILTINS: &[&str] = &[
    "print",
    "len",
    "range",
    "str",
    "int",
    "float",
    "list",
    "dict",
    "set",
    "tuple",
    "bool",
    "input",
    "open",
    "enumerate",
    "zip",
    "map",
    "filter",
    "sorted",
    "sum",
    "min",
    "max",
    "abs",
    "isinstance",
    "type",
    "super",
    "round",
    "any",
    "all",
    "reversed",
    "Exception",
];

const JAVA_KEYWORDS: &[&str] = &[
    "abstract",
    "assert",
    "boolean",
    "break",
    "byte",
    "case",
    "catch",
    "char",
    "class",
    "const",
    "continue",
    "default",
    "do",
    "double",
    "else",
    "enum",
    "extends",
    "final",
    "finally",
    "float",
    "for",
    "goto",
    "if",
    "implements",
    "import",
    "instanceof",
    "int",
    "interface",
    "long",
    "native",
    "new",
    "package",
    "private",
    "protected",
    "public",
    "record",
    "return",
    "short",
    "static",
    "strictfp",
    "super",
    "switch",
    "synchronized",
    "this",
    "throw",
    "throws",
    "transient",
    "try",
    "var",
    "void",
    "volatile",
    "while",
    "yield",
    "true",
    "false",
    "null",
];
const JAVA_BUILTINS: &[&str] = &[
    "System",
    "String",
    "Math",
    "Integer",
    "Long",
    "Double",
    "Boolean",
    "Character",
    "Object",
    "Scanner",
    "StringBuilder",
    "List",
    "ArrayList",
    "Map",
    "HashMap",
    "Set",
    "HashSet",
    "Arrays",
    "Collections",
    "Exception",
    "RuntimeException",
    "Thread",
];

/// What `code_spans` colors in one language.
struct Syntax {
    keywords: &'static [&'static str],
    builtins: &'static [&'static str],
    /// Starts a comment to the end of the line.
    comment: &'static str,
    /// Has `/* … */` comments too (colored on their own line only).
    block_comments: bool,
    /// Words after which a name is being defined (`def f`, `class A`).
    defs: &'static [&'static str],
}

const PYTHON: Syntax = Syntax {
    keywords: PY_KEYWORDS,
    builtins: PY_BUILTINS,
    comment: "#",
    block_comments: false,
    defs: &["def", "class"],
};

const JAVA: Syntax = Syntax {
    keywords: JAVA_KEYWORDS,
    builtins: JAVA_BUILTINS,
    comment: "//",
    block_comments: true,
    defs: &["class", "interface", "enum", "record"],
};

/// Colored tokens of one line of code in the fence language `lang` (lowercase; none for a
/// language without colors), byte ranges.
pub fn code_spans(lang: &str, line: &str) -> Vec<(Range<usize>, Tok)> {
    match lang {
        "python" | "py" => spans(&PYTHON, line),
        "java" => spans(&JAVA, line),
        _ => vec![],
    }
}

/// Colored tokens of one line (byte ranges). One line at a time.
/// shortcut: a string or comment spanning lines (`"""…`, `/*…`) is only colored on its first line.
fn spans(syn: &Syntax, line: &str) -> Vec<(Range<usize>, Tok)> {
    let (b, mut out, mut i) = (line.as_bytes(), vec![], 0);
    let end = line.trim_end_matches(['\n', '\r']).len();
    while i < b.len() {
        let c = b[i];
        let start = i;
        if line[i..].starts_with(syn.comment) {
            out.push((i..end.max(i), Tok::Comment));
            break;
        } else if syn.block_comments && line[i..].starts_with("/*") {
            i = line[i + 2..]
                .find("*/")
                .map_or(end.max(i), |k| i + 2 + k + 2);
            out.push((start..i, Tok::Comment));
        } else if c == b'"' || c == b'\'' {
            let triple = line[i..].starts_with(if c == b'"' { "\"\"\"" } else { "\'\'\'" });
            let q = if triple { 3 } else { 1 };
            i += q;
            while i < b.len() && b[i] != b'\n' {
                if b[i] == b'\\' {
                    i += 2;
                } else if b[i] == c && (!triple || line[i..].starts_with(&line[start..start + 3])) {
                    i += q;
                    break;
                } else {
                    i += 1;
                }
            }
            out.push((start..i.min(b.len()), Tok::Str));
        } else if c.is_ascii_digit() {
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'.' || b[i] == b'_') {
                i += 1;
            }
            out.push((start..i, Tok::Number));
        } else if c.is_ascii_alphabetic() || c == b'_' {
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            let w = &line[start..i];
            let after_def = out
                .last()
                .is_some_and(|(r, _): &(Range<usize>, Tok)| syn.defs.contains(&&line[r.clone()]));
            let call = line[i..].starts_with('(');
            let tok = if syn.keywords.contains(&w) {
                Some(Tok::Keyword)
            } else if after_def {
                Some(Tok::Function)
            } else if syn.builtins.contains(&w) {
                Some(Tok::Builtin)
            } else if call {
                Some(Tok::Function)
            } else {
                None
            };
            if let Some(t) = tok {
                out.push((start..i, t));
            }
        } else {
            // a non-ASCII char: step over all its bytes
            i += line[i..].chars().next().map_or(1, char::len_utf8);
        }
    }
    out
}

/// Width of the painted task checkbox gap, in font sizes.
pub const TASK_W: f32 = 1.4;

/// Task list items (`- [ ] `, `- [x] `) outside code blocks:
/// (line index, char offset of the `-`, done).
pub fn tasks(src: &str) -> Vec<(usize, usize, bool)> {
    let (mut out, mut in_code, mut chars) = (vec![], false, 0);
    for (idx, line) in src.split_inclusive('\n').enumerate() {
        let body = line.trim_start();
        if is_fence(line) {
            in_code = !in_code;
        } else if !in_code
            && let Some(k) = ["- [ ] ", "- [x] ", "- [X] "]
                .iter()
                .position(|p| body.starts_with(p))
        {
            out.push((
                idx,
                chars + line.chars().count() - body.chars().count(),
                k > 0,
            ));
        }
        chars += line.chars().count();
    }
    out
}

/// Horizontal padding inside a table cell.
pub const PAD: f32 = 10.0;

/// Room above and below the text of a table row, together.
pub const ROW_PAD: f32 = 8.0;

/// A table shown as a grid: source line range and column edges (x offsets from the line
/// start, one more than the column count), narrowed to fit the wrap width.
pub struct Table {
    pub first: usize,
    pub last: usize,
    pub sep: usize,
    pub cols: Vec<f32>,
    /// Where each column's text goes: 0 = left, 0.5 = middle, 1 = right.
    pub align: Vec<f32>,
    /// Which rows (`first..=last`) have a cell that doesn't fit on one line. Such a row is
    /// hidden and painted (and edited) cell by cell (`editor::draw_tables`).
    pub wraps: Vec<bool>,
}

impl Table {
    /// Width of column `k`'s text; 2px of slack for hidden markers, which would wrap a word
    /// that just fits.
    pub fn cell_w(&self, k: usize) -> f32 {
        self.cols[k + 1] - self.cols[k] - 2.0 * PAD + 2.0
    }
}

/// `line` split at the `|`s between cells: not at `\|`, nor at the one in `[[note|label]]`.
fn segments(line: &str) -> Vec<&str> {
    let b = line.as_bytes();
    let (mut out, mut from, mut i) = (vec![], 0, 0);
    while i < b.len() {
        if b[i] == b'\\' {
            i += 1;
        } else if b[i] == b'|' {
            out.push(&line[from..i]);
            from = i + 1;
        } else if line.is_char_boundary(i)
            && let Some(rest) = line[i..].strip_prefix("[[")
            && let Some(end) = rest.find("]]")
            && !rest[..end].contains("[[")
            && rest[..end].matches('|').count() < 2
        {
            i += end + 3;
        }
        i += 1;
    }
    out.push(&line[from..]);
    out
}

pub fn cells(line: &str) -> Vec<&str> {
    let t = line.trim();
    let mut out = segments(t);
    if t.starts_with('|') {
        out.remove(0);
    }
    if out.last() == Some(&"") {
        out.pop();
    }
    out
}

fn is_sep(line: &str) -> bool {
    let cells = cells(line);
    line.starts_with('|')
        && !cells.is_empty()
        && cells
            .iter()
            .all(|c| c.contains('-') && c.trim().chars().all(|ch| ch == '-' || ch == ':'))
}

/// How many spaces (0 or 1) at each end of a cell only set it off from the `|`s.
fn cell_ends(cell: &str) -> (usize, usize) {
    let text = !cell.trim().is_empty();
    let one = |has: bool| (text && has) as usize;
    (one(cell.starts_with(' ')), one(cell.ends_with(' ')))
}

/// The part of `cursor` in the `len` bytes at `start`, counted from there, if it touches them.
pub fn cursor_in(cursor: &Option<Range<usize>>, start: usize, len: usize) -> Option<Range<usize>> {
    let c = cursor.as_ref()?;
    let to = |at: usize| at.clamp(start, start + len) - start;
    (c.start <= start + len && c.end >= start).then(|| to(c.start)..to(c.end))
}

/// The text of a cell as drawn, for its width: markers are hidden unless the cursor is in it
/// (`raw`), a formula is as many `x` as it is wide.
fn cell_text<'a>(cell: &'a str, raw: bool, th: &Theme) -> std::borrow::Cow<'a, str> {
    let (lead, trail) = cell_ends(cell);
    let body = &cell[lead..cell.len() - trail];
    if raw || !body.contains(['*', '_', '`', '~', '=', '[', '$', '{', '\\']) {
        return body.into();
    }
    let mut job = LayoutJob::default();
    job.wrap.max_width = f32::INFINITY;
    let mut w = Writer {
        job: &mut job,
        th,
        show: false,
        src: body,
        cursor: None,
    };
    w.inline(
        body,
        &TextFormat {
            font_id: FontId::proportional(th.size),
            ..Default::default()
        },
    );
    let mut out = String::new();
    for s in &job.sections {
        let gap = s.format.extra_letter_spacing;
        if gap > 0.0 {
            out.extend(std::iter::repeat_n('x', (gap / th.char_w).ceil() as usize));
        } else if s.format.font_id.size > 1.0 {
            out.push_str(&job.text[s.byte_range.start.0..s.byte_range.end.0]);
        }
    }
    out.into()
}

/// A cell of a wrapping row, laid out on its own. `near` = the cursor/selection in `body`.
pub fn cell_job(
    body: &str,
    header: bool,
    near: Option<Range<usize>>,
    th: &Theme,
    w: f32,
) -> LayoutJob {
    let mut job = layout(body, None, near, th, w);
    if header {
        for s in &mut job.sections {
            s.format.font_id.family = bold_family();
        }
    }
    job
}

/// Tables in `src`, laid out to fit `wrap`; always rendered as an editable grid.
pub fn tables(src: &str, th: &Theme, wrap: f32, cursor: &Option<Range<usize>>) -> Vec<Table> {
    let lines: Vec<&str> = src.split('\n').collect();
    let mut out = vec![];
    let mut i = 0;
    while i + 1 < lines.len() {
        if !(lines[i].starts_with('|') && is_sep(lines[i + 1])) {
            i += 1;
            continue;
        }
        let mut last = i + 1;
        while last + 1 < lines.len() && lines[last + 1].starts_with('|') {
            last += 1;
        }
        let n = cells(lines[i]).len();
        let rows: Vec<Vec<_>> = lines[i..=last]
            .iter()
            .enumerate()
            .map(|(k, l)| {
                let mut cells = cells(l);
                cells.truncate(if k == 1 { 0 } else { n });
                let text = |c: &&'_ str| {
                    let start = c.as_ptr() as usize - src.as_ptr() as usize;
                    cell_text(c, cursor_in(cursor, start, c.len()).is_some(), th).into_owned()
                };
                cells.iter().map(text).collect()
            })
            .collect();
        let width = |t: &String| t.chars().count() as f32 * th.char_w;
        let mut w = vec![0.0f32; n];
        for row in &rows {
            for (x, t) in w.iter_mut().zip(row) {
                *x = x.max(width(t));
            }
        }
        // too wide: narrow the columns (8px of room for the hidden pipes), each down to
        // its longest word if there is room for that, the rest shared out by width
        let room = wrap - 8.0 - 2.0 * PAD * n as f32;
        let total: f32 = w.iter().sum();
        if total > room {
            let mut min = vec![th.char_w; n];
            for row in &rows {
                for (m, t) in min.iter_mut().zip(row) {
                    // a long word is broken anyway: it can't starve the other columns
                    let word = t.split(' ').map(|w| w.chars().count()).max();
                    *m = m.max(word.unwrap_or(1).min(12) as f32 * th.char_w);
                }
            }
            let least: f32 = min.iter().sum();
            for (x, m) in w.iter_mut().zip(&min) {
                *x = if least < room {
                    m + (*x - m) * (room - least) / (total - least)
                } else {
                    m * room / least
                };
            }
        }
        let mut cols = vec![0.0];
        for x in &w {
            cols.push(cols.last().unwrap() + x + 2.0 * PAD);
        }
        let mut align = vec![0.0; n];
        for (a, c) in align.iter_mut().zip(cells(lines[i + 1])) {
            let c = c.trim();
            *a = match (c.starts_with(':'), c.ends_with(':')) {
                (true, true) => 0.5,
                (false, true) => 1.0,
                _ => 0.0,
            };
        }
        let wraps = |row: &Vec<String>| row.iter().zip(&w).any(|(t, x)| width(t) > x + 0.5);
        out.push(Table {
            first: i,
            last,
            sep: i + 1,
            cols,
            align,
            wraps: rows.iter().map(wraps).collect(),
        });
        i = last + 1;
    }
    out
}

/// Width of `job.sections[from..]`, as the monospace font draws them (hidden markers are tiny).
fn drawn_width(job: &LayoutJob, from: usize, th: &Theme) -> f32 {
    job.sections[from..]
        .iter()
        .map(|s| {
            let n = job.text[s.byte_range.start.0..s.byte_range.end.0]
                .chars()
                .count() as f32;
            let w = th.char_w * s.format.font_id.size / th.size;
            s.leading_space + n * (w + s.format.extra_letter_spacing)
        })
        .sum()
}

pub fn bold_family() -> FontFamily {
    FontFamily::Name("bold".into())
}
pub fn italic_family() -> FontFamily {
    FontFamily::Name("italic".into())
}

/// Paint `bg` behind `hits` (sorted byte ranges); the text itself is untouched.
pub fn highlight(job: &mut LayoutJob, hits: &[Range<usize>], bg: Color32) {
    if hits.is_empty() {
        return;
    }
    for s in std::mem::take(&mut job.sections) {
        // splitting the gap of a formula would move it
        if s.format.extra_letter_spacing > 0.0 {
            job.sections.push(s);
            continue;
        }
        let (mut at, end) = (s.byte_range.start.0, s.byte_range.end.0);
        let mut space = s.leading_space;
        let mut push = |range: Range<usize>, hit: bool| {
            let mut format = s.format.clone();
            if hit {
                format.background = bg;
            }
            job.sections.push(LayoutSection {
                leading_space: std::mem::take(&mut space),
                byte_range: range.start.into()..range.end.into(),
                format,
            });
        };
        let first = hits.partition_point(|h| h.end <= at);
        for h in hits[first..].iter().take_while(|h| h.start < end) {
            if h.start > at {
                push(at..h.start, false);
            }
            at = h.end.min(end);
            push(h.start.max(s.byte_range.start.0)..at, true);
        }
        if at < end {
            push(at..end, false);
        }
    }
}

/// Build the styled layout for `src`. Lines in `reveal` show their line markers (`#`, `>`, …);
/// inline ones (bold, code, links, math…) only show theirs when the cursor/selection (`cursor`, byte range) touches them.
pub fn layout(
    src: &str,
    reveal: Option<RangeInclusive<usize>>,
    cursor: Option<Range<usize>>,
    th: &Theme,
    wrap: f32,
) -> LayoutJob {
    let mut job = LayoutJob::default();
    job.wrap.max_width = wrap;
    let base = TextFormat {
        font_id: FontId::proportional(th.size),
        color: th.text,
        line_height: Some(th.size * 1.6),
        ..Default::default()
    };
    let mut in_code = false;
    // the code block we are in: its number and language
    let (mut block_n, mut lang) = (0, String::new());
    let tables = tables(src, th, wrap, &cursor);
    let hidden = TextFormat {
        font_id: FontId::proportional(0.5),
        color: Color32::TRANSPARENT,
        ..base.clone()
    };
    let hidden_w = th.hidden_w();
    // last line of the `$$` block we are in, and the format of its lines
    let mut block: Option<(usize, TextFormat)> = None;

    for (idx, raw) in src.split_inclusive('\n').enumerate() {
        let (line, nl) = match raw.strip_suffix('\n') {
            Some(l) => (l, "\n"),
            None => (raw, ""),
        };
        if let Some((last, f)) = &block
            && idx <= *last
        {
            job.append(raw, 0.0, f.clone());
            continue;
        }
        let body = line.trim_start();
        if !in_code
            && body.starts_with("$$")
            && let off = body.as_ptr() as usize - src.as_ptr() as usize
            && let Some(m) = math_block_at(&src[off..])
        {
            let last = idx + src[off..off + m.len].matches('\n').count();
            let shown = reveal
                .as_ref()
                .is_some_and(|r| *r.start() <= last && *r.end() >= idx);
            let formula = th.math.get_if(!shown, m.tex, true);
            if let Some(formula) = formula {
                let thin = TextFormat {
                    line_height: Some(1.0),
                    ..hidden.clone()
                };
                let mut w = Writer {
                    job: &mut job,
                    th,
                    show: false,
                    src,
                    cursor: None,
                };
                w.push(&line[..line.len() - body.len()], hidden.clone());
                let first = m.len.min(body.len());
                w.formula(&body[..first], &formula, &base, 20.0);
                w.push(&body[first..], hidden.clone());
                w.push(nl, hidden.clone());
                block = Some((last, thin));
            } else {
                // being edited, or invalid: raw LaTeX, no markdown styling inside
                let f = TextFormat {
                    font_id: FontId::monospace(th.size * 0.95),
                    ..base.clone()
                };
                job.append(raw, 0.0, f.clone());
                block = Some((last, f));
            }
            continue;
        }

        // table shown as a grid: hide pipes/whitespace, pad cells to the column edges
        let edited = reveal.as_ref().is_some_and(|r| r.contains(&idx));
        let table = tables.iter().find(|t| (t.first..=t.last).contains(&idx));
        // a wrapping row: hidden here, its cells painted (and edited) by `editor`
        if let Some(t) = table
            && t.wraps[idx - t.first]
        {
            let mut height = th.size * 1.6;
            for (k, cell) in cells(line).iter().take(t.cols.len() - 1).enumerate() {
                let body = cell.trim();
                let start = body.as_ptr() as usize - src.as_ptr() as usize;
                let near = cursor_in(&cursor, start, body.len());
                let job = cell_job(body, idx == t.first, near, th, t.cell_w(k));
                let galley = th.math.ctx.fonts_mut(|f| f.layout_job(job));
                height = height.max(galley.size().y);
            }
            let tall = TextFormat {
                line_height: Some(height + ROW_PAD),
                ..hidden.clone()
            };
            // each cell's hidden text at its column, so a click lands in the cell it hits
            let mut x = 0.0;
            for (k, seg) in segments(line).into_iter().enumerate() {
                if k > 0 {
                    job.append("|", 0.0, tall.clone());
                    x += hidden_w;
                }
                let space = match t.cols.get(k.wrapping_sub(1)) {
                    Some(c) if k < t.cols.len() => (c + PAD - x).max(0.0),
                    _ => 0.0,
                };
                job.append(seg, space, tall.clone());
                x += space + seg.chars().count() as f32 * hidden_w;
            }
            job.append(nl, 0.0, tall);
            continue;
        }
        if let Some(t) = table {
            if idx == t.sep {
                let thin = TextFormat {
                    line_height: Some(6.0),
                    ..hidden.clone()
                };
                job.append(raw, 0.0, thin);
                continue;
            }
            let family = if idx == t.first {
                bold_family()
            } else {
                FontFamily::Proportional
            };
            let f = TextFormat {
                font_id: FontId::new(th.size, family),
                valign: Align::Center,
                ..base.clone()
            };
            // the pipes make the row taller than its text, so that highlights fit the text
            let hidden = TextFormat {
                line_height: Some(th.size * 1.6 + ROW_PAD),
                ..hidden.clone()
            };
            let n = t.cols.len() - 1;
            let mut w = Writer {
                job: &mut job,
                th,
                show: edited,
                src,
                cursor: cursor.clone(),
            };
            let mut x = 0.0;
            for (k, seg) in segments(line).into_iter().enumerate() {
                if k > 0 {
                    w.push("|", hidden.clone());
                    x += hidden_w;
                }
                if seg.is_empty() {
                    continue;
                }
                if k == 0 || k > n {
                    w.push(seg, hidden.clone());
                    x += seg.chars().count() as f32 * hidden_w;
                    continue;
                }
                // pad to the column edge, then the cell with its inline markdown
                let space = (t.cols[k - 1] + PAD - x).max(0.0);
                let from = w.job.sections.len(); // the pipe before is hidden, so nothing merges back
                w.job.append("", space, f.clone());
                let (lead, trail) = cell_ends(seg);
                w.push(&seg[..lead], hidden.clone());
                w.inline(&seg[lead..seg.len() - trail], &f);
                let free =
                    t.cols[k] - t.cols[k - 1] - 2.0 * PAD + space - drawn_width(w.job, from, th);
                w.job.sections[from].leading_space += free.max(0.0) * t.align[k - 1];
                w.push(&seg[seg.len() - trail..], hidden.clone());
                x += drawn_width(w.job, from, th);
            }
            if !nl.is_empty() {
                job.append(nl, 0.0, base.clone());
            }
            continue;
        }

        // a canvas space or an image: the line hidden, as tall as what `editor` paints there
        let drawn = || match canvas_embed(line) {
            Some(_) => Some(th.size * EMBED_H),
            None => {
                let image = th.images.get(image_line(line)?)?;
                Some(image_size(image.size_vec2(), th.size, wrap).y + 8.0)
            }
        };
        if !in_code
            && !reveal.as_ref().is_some_and(|r| r.contains(&idx))
            && let Some(height) = drawn()
        {
            let tall = TextFormat {
                line_height: Some(height),
                ..hidden.clone()
            };
            job.append(raw, 0.0, tall);
            continue;
        }

        let mut w = Writer {
            job: &mut job,
            th,
            show: reveal.as_ref().is_some_and(|r| r.contains(&idx)),
            src,
            cursor: cursor.clone(),
        };

        // fenced code blocks, drawn as an editor panel by `editor` (no text backgrounds): the
        // opening fence is its header, code lines start after a gutter for line numbers
        if is_fence(line) {
            in_code = !in_code;
            let mut f = TextFormat {
                font_id: FontId::monospace(th.size * 0.8),
                color: th.muted,
                line_height: Some(th.size * CODE_HEAD),
                ..base.clone()
            };
            if in_code {
                lang = fence_info(line).0;
            } else {
                f.line_height = Some(th.size * 1.6);
                // the closing fence: its row taller by the output painted there. Not while
                // the line is edited, else its text would sit in the middle of the output.
                if let Some(h) = th.code_out.get(&block_n).filter(|_| !w.show) {
                    f.line_height = Some(th.size * 1.6 + h);
                }
                block_n += 1;
            }
            let ticks = line.len() - line.trim_start().len() + 3;
            let (marks, label) = line.split_at(ticks.min(line.len()));
            let marks_f = if w.show {
                f.clone()
            } else {
                TextFormat {
                    color: Color32::TRANSPARENT,
                    font_id: FontId::proportional(0.5),
                    ..f.clone()
                }
            };
            w.job.append(marks, CODE_GUTTER, marks_f);
            w.push(label, f.clone());
            w.push(nl, f);
            continue;
        }
        if in_code {
            let f = TextFormat {
                font_id: FontId::monospace(th.size * 0.9),
                ..base.clone()
            };
            let mut parts: Vec<(&str, TextFormat)> = vec![];
            let mut at = 0;
            for (r, tok) in code_spans(&lang, line) {
                parts.push((&line[at..r.start], f.clone()));
                let colored = TextFormat {
                    color: SYNTAX[tok as usize],
                    ..f.clone()
                };
                parts.push((&line[r.clone()], colored));
                at = r.end;
            }
            parts.push((&line[at..], f.clone()));
            parts.push((nl, f));
            // the gutter goes before the line's first text
            let mut lead = CODE_GUTTER;
            for (text, fmt) in parts.into_iter().filter(|p| !p.0.is_empty()) {
                w.job.append(text, std::mem::take(&mut lead), fmt);
            }
            continue;
        }

        let indent_len = line.len() - line.trim_start().len();
        let (indent, body) = line.split_at(indent_len);
        w.push(indent, base.clone());

        // headings
        let hashes = body.bytes().take_while(|&b| b == b'#').count();
        if (1..=6).contains(&hashes) && body[hashes..].starts_with(' ') {
            let scale = [1.85, 1.55, 1.3, 1.15, 1.0, 0.95][hashes - 1];
            let size = th.size * scale;
            let f = TextFormat {
                font_id: FontId::new(size, bold_family()),
                color: if hashes == 6 { th.muted } else { th.text },
                line_height: Some(size * 1.5),
                ..base.clone()
            };
            w.marker(&body[..=hashes], &f);
            w.inline(&body[hashes + 1..], &f);
            w.push(nl, f);
            continue;
        }

        // block quote
        if let Some(rest) = body.strip_prefix("> ").or_else(|| body.strip_prefix('>')) {
            let f = TextFormat {
                font_id: FontId::new(th.size, italic_family()),
                color: th.muted,
                ..base.clone()
            };
            let marker_len = body.len() - rest.len();
            let bar = TextFormat {
                color: th.link,
                ..base.clone()
            };
            if w.show {
                w.push(&body[..marker_len], bar);
            } else {
                // draw the '>' as a solid quote bar
                w.push(
                    &body[..1],
                    TextFormat {
                        font_id: FontId::proportional(th.size * 0.3),
                        color: Color32::TRANSPARENT,
                        background: th.link,
                        ..base.clone()
                    },
                );
                w.push(&body[1..marker_len], base.clone());
            }
            w.inline(rest, &f);
            w.push(nl, base.clone());
            continue;
        }

        // horizontal rule
        let t = body.trim_end();
        if t.len() >= 3 && (t.bytes().all(|b| b == b'-') || t.bytes().all(|b| b == b'*')) {
            let f = TextFormat {
                color: th.muted,
                strikethrough: Stroke::new(1.0, th.muted),
                ..base.clone()
            };
            w.push(body, f);
            w.push(nl, base.clone());
            continue;
        }

        // task lists
        let bullet = TextFormat {
            color: th.link,
            font_id: FontId::new(th.size, bold_family()),
            ..base.clone()
        };
        for (pre, done) in [("- [ ] ", false), ("- [x] ", true), ("- [X] ", true)] {
            if let Some(rest) = body.strip_prefix(pre) {
                if w.show {
                    w.push(pre, bullet.clone());
                } else {
                    // hide "- [x]" behind a gap where the editor paints a checkbox (`tasks`)
                    w.job.append(&pre[..5], th.size * TASK_W, hidden.clone());
                    w.push(&pre[5..], base.clone());
                }
                let f = if done {
                    TextFormat {
                        color: th.muted,
                        strikethrough: Stroke::new(1.0, th.muted),
                        ..base.clone()
                    }
                } else {
                    base.clone()
                };
                w.inline(rest, &f);
                w.push(nl, base.clone());
                break;
            }
        }
        if ["- [ ] ", "- [x] ", "- [X] "]
            .iter()
            .any(|p| body.starts_with(p))
        {
            continue;
        }

        // bullet / numbered lists
        let list_marker_len = if ["- ", "* ", "+ "].iter().any(|p| body.starts_with(p)) {
            2
        } else {
            let digits = body.bytes().take_while(|b| b.is_ascii_digit()).count();
            if digits > 0 && body[digits..].starts_with(". ") {
                digits + 2
            } else {
                0
            }
        };
        if list_marker_len > 0 {
            let marker = &body[..list_marker_len];
            if marker.starts_with(['-', '*', '+']) && !w.show {
                // render the bullet char as a dot-ish marker
                w.push(&marker[..1], bullet.clone());
                w.push(&marker[1..], base.clone());
            } else {
                w.push(marker, bullet.clone());
            }
            w.inline(&body[list_marker_len..], &base);
            w.push(nl, base.clone());
            continue;
        }

        w.inline(body, &base);
        w.push(nl, base.clone());
    }
    job
}

struct Writer<'a> {
    job: &'a mut LayoutJob,
    th: &'a Theme,
    /// Show markdown markers on this line?
    show: bool,
    /// Whole source text and the cursor/selection in it (bytes), for per-link reveal.
    src: &'a str,
    cursor: Option<Range<usize>>,
}

impl Writer<'_> {
    /// Does the cursor touch the `len` bytes starting at `sub` (a slice of `self.src`)?
    fn cursor_near(&self, sub: &str, len: usize) -> bool {
        // every slice we format is borrowed from `src`, so its address gives its offset
        let start = sub.as_ptr() as usize - self.src.as_ptr() as usize;
        self.cursor
            .as_ref()
            .is_some_and(|c| c.start <= start + len && c.end >= start)
    }

    fn push(&mut self, s: &str, f: TextFormat) {
        if !s.is_empty() {
            self.job.append(s, 0.0, f);
        }
    }

    /// Syntax characters: dimmed on the active line, (almost) invisible elsewhere.
    fn marker(&mut self, s: &str, f: &TextFormat) {
        let f = if self.show {
            TextFormat {
                color: self.th.muted,
                ..f.clone()
            }
        } else {
            TextFormat {
                font_id: FontId::proportional(0.5),
                color: Color32::TRANSPARENT,
                background: Color32::TRANSPARENT,
                ..f.clone()
            }
        };
        self.push(s, f);
    }

    /// Hide the formula source `s` (one line, at least two chars) and leave a gap of the
    /// formula's size, with `pad` extra height, for the editor to paint it (`formulas`).
    fn formula(&mut self, s: &str, formula: &Formula, f: &TextFormat, pad: f32) {
        let size = f.font_id.size;
        let width = (formula.size.x * size)
            .min(self.job.wrap.max_width - 8.0)
            .max(1.0);
        let em = width / formula.size.x;
        let line = f.line_height.unwrap_or(size * 1.6);
        // room below the baseline stays what the text line has
        let over = formula.ascent * em - self.th.baseline * size;
        let above = match f.valign {
            Align::Center => 2.0 * over.max(formula.size.y * em - over),
            _ => over + line / 2.0,
        };
        let hidden = TextFormat {
            font_id: FontId::proportional(0.5),
            color: Color32::TRANSPARENT,
            background: Color32::TRANSPARENT,
            underline: Stroke::NONE,
            strikethrough: Stroke::NONE,
            ..f.clone()
        };
        // the gap is letter spacing, not `leading_space`: that one is lost when the row wraps
        let gap = (width - s.chars().count() as f32 * self.th.hidden_w()).max(0.01);
        let mut ends = s.char_indices().skip(1).map(|(i, c)| i + c.len_utf8());
        let (one, two) = (1, ends.next().unwrap_or(s.len()));
        self.push(&s[..one], hidden.clone());
        self.push(
            &s[one..two],
            TextFormat {
                extra_letter_spacing: gap,
                line_height: Some(line.max(above).max(formula.size.y * em) + pad),
                ..hidden.clone()
            },
        );
        self.push(&s[two..], hidden);
    }

    /// Inline markdown: **bold**, *italic*, `code`, ~~strike~~, ==mark==, [[wiki]], [text](url), {task}.
    fn inline(&mut self, s: &str, f: &TextFormat) {
        let th = self.th;
        let mut i = 0;
        let mut plain = 0; // start of pending plain text
        while i < s.len() {
            let rest = &s[i..];
            let mut handled = None; // bytes consumed

            if rest.starts_with('`') {
                if let Some(end) = rest[1..].find('`') {
                    self.push(&s[plain..i], f.clone());
                    let code = TextFormat {
                        font_id: FontId::monospace(f.font_id.size * 0.92),
                        background: th.code_bg,
                        ..f.clone()
                    };
                    let line_show = {
                        let near = self.cursor_near(rest, end + 2);
                        std::mem::replace(&mut self.show, near)
                    };
                    self.marker("`", &code);
                    self.push(&rest[1..=end], code.clone());
                    self.marker("`", &code);
                    self.show = line_show;
                    handled = Some(end + 2);
                }
            } else if rest.starts_with('$') {
                if !s[..i].ends_with('\\')
                    && let Some(m) = math_at(rest)
                {
                    self.push(&s[plain..i], f.clone());
                    let raw = &rest[..m.len];
                    let near = self.cursor_near(rest, m.len);
                    match th.math.get_if(!near, m.tex, m.display) {
                        Some(formula) => self.formula(raw, &formula, f, 2.0),
                        // being edited, or invalid: raw LaTeX, no markdown styling inside
                        None => self.push(
                            raw,
                            TextFormat {
                                font_id: FontId::monospace(f.font_id.size * 0.95),
                                ..f.clone()
                            },
                        ),
                    }
                    handled = Some(m.len);
                }
            } else if rest.starts_with('{') {
                if let Some(end) = rest.find('}')
                    && let Some(task) = tasks::find(&th.tasks, &rest[1..end])
                {
                    self.push(&s[plain..i], f.clone());
                    let line_show = {
                        let near = self.cursor_near(rest, end + 1);
                        std::mem::replace(&mut self.show, near)
                    };
                    let color = th.task_colors[task.status as usize];
                    let name = TextFormat {
                        underline: Stroke::new(2.0, color),
                        ..f.clone()
                    };
                    self.marker("{", f);
                    self.push(&rest[1..end], name);
                    self.marker("}", f);
                    self.show = line_show;
                    handled = Some(end + 1);
                }
            } else if rest.starts_with("\\|") {
                // a `|` that ends no table cell
                self.push(&s[plain..i], f.clone());
                let near = self.cursor_near(rest, 2);
                let line_show = std::mem::replace(&mut self.show, near);
                self.marker("\\", f);
                self.show = line_show;
                self.push("|", f.clone());
                handled = Some(2);
            } else if rest.starts_with("[[") {
                if let Some(end) = rest[2..].find("]]") {
                    self.push(&s[plain..i], f.clone());
                    let inner = &rest[2..2 + end];
                    let link = self.link_fmt(f);
                    // raw `[[target|label]]` only while the cursor is at the link
                    let line_show = {
                        let near = self.cursor_near(rest, end + 4);
                        std::mem::replace(&mut self.show, near)
                    };
                    self.marker("[[", f);
                    match inner.split_once('|') {
                        Some((target, label)) => {
                            self.marker(target, f);
                            self.marker("|", f);
                            self.push(label, link);
                        }
                        None => self.push(inner, link),
                    }
                    self.marker("]]", f);
                    self.show = line_show;
                    handled = Some(end + 4);
                }
            } else if rest.starts_with('[') {
                if let Some(close) = rest.find("](")
                    && let Some(paren) = rest[close..].find(')')
                    && !rest[1..close].contains(']')
                {
                    self.push(&s[plain..i], f.clone());
                    let link = self.link_fmt(f);
                    let len = close + paren + 1;
                    let line_show = {
                        let near = self.cursor_near(rest, len);
                        std::mem::replace(&mut self.show, near)
                    };
                    self.marker("[", f);
                    self.inline(&rest[1..close], &link);
                    self.marker(&rest[close..len], f);
                    self.show = line_show;
                    handled = Some(len);
                }
            } else {
                for (m, kind) in [
                    ("**", 0),
                    ("__", 0),
                    ("~~", 1),
                    ("==", 2),
                    ("*", 3),
                    ("_", 3),
                ] {
                    if !rest.starts_with(m) {
                        continue;
                    }
                    // `_` only counts at a word boundary (snake_case stays plain)
                    if m.starts_with('_')
                        && s[..i].chars().last().is_some_and(|c| c.is_alphanumeric())
                    {
                        break;
                    }
                    let after = &rest[m.len()..];
                    let Some(end) = after.find(m) else { break };
                    if end == 0 || after.starts_with(' ') {
                        break;
                    }
                    self.push(&s[plain..i], f.clone());
                    let inner_f = match kind {
                        0 => TextFormat {
                            font_id: FontId::new(f.font_id.size, bold_family()),
                            ..f.clone()
                        },
                        1 => TextFormat {
                            strikethrough: Stroke::new(1.0, f.color),
                            color: th.muted,
                            ..f.clone()
                        },
                        2 => TextFormat {
                            background: th.mark_bg,
                            ..f.clone()
                        },
                        _ => TextFormat {
                            font_id: FontId::new(f.font_id.size, italic_family()),
                            ..f.clone()
                        },
                    };
                    let len = m.len() * 2 + end;
                    // raw `**bold**` only while the cursor is at it
                    let line_show = {
                        let near = self.cursor_near(rest, len);
                        std::mem::replace(&mut self.show, near)
                    };
                    self.marker(m, f);
                    self.inline(&after[..end], &inner_f);
                    self.marker(m, f);
                    self.show = line_show;
                    handled = Some(len);
                    break;
                }
            }

            match handled {
                Some(n) => {
                    i += n;
                    plain = i;
                }
                None => i += rest.chars().next().map_or(1, char::len_utf8),
            }
        }
        self.push(&s[plain..], f.clone());
    }

    fn link_fmt(&self, f: &TextFormat) -> TextFormat {
        TextFormat {
            color: self.th.link,
            underline: Stroke::new(1.0, self.th.link.gamma_multiply(0.5)),
            ..f.clone()
        }
    }
}

/// If byte offset `at` is inside a `[[wikilink]]` or `[text](url)`, return its target
/// and the link's byte range in `src`.
pub enum LinkHit {
    Wiki(String),
    Url(String),
}

/// Does a `[text](target)` link point to a website?
pub fn is_web_link(target: &str) -> bool {
    let t = target.to_ascii_lowercase();
    t.starts_with("https://") || t.starts_with("http://")
}

/// The embedded player for a YouTube video's address (`None` = not a video), from the second the
/// address starts at.
pub fn youtube_embed(url: &str) -> Option<String> {
    if !is_web_link(url) {
        return None;
    }
    let (host, rest) = url.split_once("://")?.1.split_once('/')?;
    let host = host.to_ascii_lowercase();
    let host = ["www.", "m.", "music."]
        .iter()
        .find_map(|p| host.strip_prefix(p))
        .unwrap_or(&host);
    let mut parts = rest.split(['?', '&', '#']);
    let path = parts.next()?;
    let params: Vec<_> = parts.filter_map(|p| p.split_once('=')).collect();
    let param = |names: &[&str]| params.iter().find(|p| names.contains(&p.0)).map(|p| p.1);
    let id = match (host, path.split_once('/')) {
        ("youtu.be", _) => path.trim_end_matches('/'),
        ("youtube.com", None) if path == "watch" => param(&["v"])?,
        ("youtube.com" | "youtube-nocookie.com", Some(("shorts" | "live" | "embed", id))) => {
            id.trim_end_matches('/')
        }
        _ => return None,
    };
    let in_id = |b: u8| b.is_ascii_alphanumeric() || b == b'-' || b == b'_';
    // `embed/videoseries` (a playlist) is as long as a video's id
    if id.len() != 11 || !id.bytes().all(in_id) || id == "videoseries" {
        return None;
    }
    let start = param(&["t", "start"]).and_then(seconds).unwrap_or(0);
    let start = match start {
        0 => String::new(),
        s => format!("?start={s}"),
    };
    Some(format!("https://www.youtube.com/embed/{id}{start}"))
}

/// `90`, `90s` or `1h2m3s` in seconds.
fn seconds(t: &str) -> Option<u32> {
    let (mut total, mut digits) = (0u32, String::new());
    for c in t.chars() {
        let unit = match c {
            'h' => 3600,
            'm' => 60,
            's' => 1,
            _ => {
                digits.push(c);
                continue;
            }
        };
        let n: u32 = std::mem::take(&mut digits).parse().ok()?;
        total = total.checked_add(n.checked_mul(unit)?)?;
    }
    match digits.as_str() {
        "" => Some(total),
        d => total.checked_add(d.parse().ok()?),
    }
}

/// Can `text` be the text of a `[text](url)` link?
pub fn can_link(text: &str) -> bool {
    !text.contains(['\n', '[', ']'])
}

/// The address typed as `input`, fit for a `[text](url)` link (`None` = nothing typed).
pub fn web_url(input: &str) -> Option<String> {
    let url = input.trim();
    if url.is_empty() {
        return None;
    }
    let scheme = if is_web_link(url) { "" } else { "https://" };
    // a `)` would end the link early
    let url = url
        .replace(' ', "%20")
        .replace('(', "%28")
        .replace(')', "%29");
    Some(format!("{scheme}{url}"))
}

/// Web search address for `query` (`None` = nothing to search).
pub fn search_url(query: &str) -> Option<String> {
    let mut out = String::new();
    for word in query.split_whitespace() {
        if !out.is_empty() {
            out.push('+');
        }
        for b in word.bytes() {
            match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                    out.push(b as char);
                }
                _ => out.push_str(&format!("%{b:02X}")),
            }
        }
    }
    (!out.is_empty()).then(|| format!("https://duckduckgo.com/?q={out}"))
}

fn bold_inner(s: &str) -> Option<&str> {
    s.strip_prefix("**")
        .and_then(|s| s.strip_suffix("**"))
        .filter(|inner| !inner.is_empty() && !inner.contains("**"))
}

/// Toggle `**bold**` on `src[from..to]`, returning the byte range to replace and its new text.
pub fn toggle_bold(src: &str, from: usize, to: usize) -> Option<(Range<usize>, String)> {
    let sel = src.get(from..to)?;
    if sel.trim().is_empty() {
        return None;
    }
    if !sel.contains('\n') {
        let lead = sel.len() - sel.trim_start().len();
        let trail = sel.len() - sel.trim_end().len();
        let (a, b) = (from + lead, to - trail);
        let words = &src[a..b];
        if let Some(inner) = bold_inner(words) {
            return Some((a..b, inner.to_string()));
        }
        if src[..a].ends_with("**") && src[b..].starts_with("**") {
            return Some((a - 2..b + 2, words.to_string()));
        }
        return Some((a..b, format!("**{words}**")));
    }
    fn split(raw: &str) -> (&str, &str, &str) {
        let nl = if raw.ends_with("\r\n") {
            "\r\n"
        } else if raw.ends_with('\n') {
            "\n"
        } else {
            ""
        };
        let line = &raw[..raw.len() - nl.len()];
        let lead = line.len() - line.trim_start().len();
        let trail = line.len() - line.trim_end().len();
        let body = &line[lead..line.len().saturating_sub(trail)];
        (&raw[..lead], body, &raw[raw.len() - trail - nl.len()..])
    }
    let all_bold = sel
        .split_inclusive('\n')
        .map(split)
        .filter(|(_, body, _)| !body.is_empty())
        .all(|(_, body, _)| bold_inner(body).is_some());
    let mut out = String::with_capacity(sel.len() + 8);
    for raw in sel.split_inclusive('\n') {
        let (pre, body, post) = split(raw);
        out.push_str(pre);
        if !body.is_empty() {
            if all_bold && let Some(inner) = bold_inner(body) {
                out.push_str(inner);
            } else if !all_bold {
                out.push_str("**");
                out.push_str(body);
                out.push_str("**");
            } else {
                out.push_str(body);
            }
        }
        out.push_str(post);
    }
    Some((from..to, out))
}

/// If the cursor (byte `at`) is right after an unclosed `[[query`, return
/// (byte offset of `[[`, query). Used to show link suggestions.
pub fn link_query(src: &str, at: usize) -> Option<(usize, &str)> {
    let before = &src[..at];
    let open = before.rfind("[[")?;
    let q = &before[open + 2..];
    (!q.contains(['\n', '[', ']', '|'])).then_some((open, q))
}

/// If the cursor (byte `at`) is right after an unclosed `{query` that may name a task, return
/// (byte offset of `{`, query). Not in code or LaTeX, where braces are common.
pub fn task_query(src: &str, at: usize) -> Option<(usize, &str)> {
    let before = &src[..at];
    let line = before.rsplit('\n').next()?;
    let open = line.rfind('{')?;
    let q = &line[open + 1..];
    let word_start = line[..open]
        .chars()
        .next_back()
        .is_none_or(|c| c.is_whitespace() || c == '(');
    let fences = before.lines().filter(|l| is_fence(l)).count();
    let in_code = fences % 2 == 1 || line.matches('`').count() % 2 == 1;
    let ok = word_start && !q.contains('}') && !q.starts_with(' ');
    (ok && !in_code && !in_math(src, at)).then(|| (at - q.len() - 1, q))
}

/// Targets of every `[[target]]`, `[[target|label]]` or `[[target#heading]]` in `src`.
pub fn wikilinks(src: &str) -> Vec<&str> {
    let mut out = vec![];
    for line in src.lines() {
        let mut rest = line;
        while let Some(o) = rest.find("[[") {
            rest = &rest[o + 2..];
            let Some(c) = rest.find("]]") else { break };
            let target = rest[..c].split(['|', '#']).next().unwrap_or("");
            let target = target.trim().trim_end_matches('\\');
            if !target.is_empty() {
                out.push(target);
            }
            rest = &rest[c + 2..];
        }
    }
    out
}

/// Where every link in `src` leads, as clicking it would, and its byte range.
pub fn links(src: &str) -> Vec<(LinkHit, Range<usize>)> {
    let (mut out, mut at) = (vec![], 0);
    while let Some(o) = src[at..].find('[') {
        // past the `[`: a link right before it may end there
        at += o + 1;
        if let Some((hit, span)) = link_at(src, at) {
            at = at.max(span.end);
            out.push((hit, span));
        }
    }
    out
}

pub fn link_at(src: &str, at: usize) -> Option<(LinkHit, Range<usize>)> {
    let line_start = src[..at].rfind('\n').map_or(0, |p| p + 1);
    let line_end = src[at..].find('\n').map_or(src.len(), |p| at + p);
    let line = &src[line_start..line_end];
    let pos = at - line_start;

    let mut search = 0;
    while let Some(o) = line[search..].find("[[") {
        let open = search + o;
        let Some(c) = line[open + 2..].find("]]") else {
            break;
        };
        let close = open + 2 + c + 2;
        if (open..=close).contains(&pos) {
            let inner = &line[open + 2..close - 2];
            let target = inner.split_once('|').map_or(inner, |(t, _)| t);
            // in tables also written `[[note\|label]]`
            let target = target.trim().trim_end_matches('\\');
            let hit = LinkHit::Wiki(target.to_string());
            return Some((hit, line_start + open..line_start + close));
        }
        search = close;
    }

    let mut search = 0;
    while let Some(o) = line[search..].find('[') {
        let open = search + o;
        let Some(mid) = line[open..].find("](").map(|m| open + m) else {
            break;
        };
        // `[` of a wikilink or stray bracket: not a `[text](url)` start (same rule as layout)
        if line[open + 1..mid].contains(['[', ']']) {
            search = open + 1;
            continue;
        }
        let Some(end) = line[mid..].find(')').map(|e| mid + e) else {
            break;
        };
        if (open..=end).contains(&pos) {
            let hit = LinkHit::Url(line[mid + 2..end].to_string());
            return Some((hit, line_start + open..line_start + end + 1));
        }
        search = end;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn th() -> Theme {
        Theme {
            text: Color32::WHITE,
            muted: Color32::GRAY,
            link: Color32::YELLOW,
            code_bg: Color32::BLACK,
            mark_bg: Color32::BROWN,
            size: 15.0,
            char_w: 9.0,
            baseline: 0.35,
            math: Math {
                ctx: Default::default(),
                cache: Default::default(),
            },
            tasks: Rc::new([Task {
                name: "Büro a".into(),
                status: tasks::Status::InProgress,
            }]),
            task_colors: [Color32::RED, Color32::ORANGE, Color32::GREEN],
            code_out: Rc::new([(0, 40.0)].into()),
            images: Default::default(),
        }
    }

    /// The layout must contain exactly the source text (cursor positions depend on it).
    #[test]
    fn layout_preserves_text() {
        let src = "# Title\n\nSome **bold**, *it*, `code`, ~~x~~, ==hl== and [[Note|alias]] + [a](http://x).\n\
                   - item\n- [ ] todo\n- [x] done\n1. one\n> quote\n---\n```rust\nlet a_b = 1;\n```\nsnake_case_name **unclosed\nü **ñ** é\n\n| A | Bé |\n|---|:-:|\n| 1 |  |\n| x | y | extra |\n\n\
                   Inline $x^2$, $é$, \\$5 $\\nope$ **$a_1$**\n$$\n\n\\frac{a}{b}\n$$\n  $$y$$ \n$$z$$ text\n$$ open\n# {büro A} {gone} **{Büro a}** {open\n\
                   ![[Dé.canvas#Zone ü]]\n~~~python a.py\nprint('é') # ü\n~~~\n";
        for reveal in [None, Some(0..=0), Some(0..=20)] {
            let job = layout(src, reveal, Some(5..5), &th(), 500.0);
            assert_eq!(job.text, src);
        }
    }

    #[test]
    fn images_get_their_room() {
        let src = "é\n![a](x (1).png)\n~~~\n![a](x (1).png)\n~~~\ntext ![a](b.png)\n![](a) ![](b)";
        assert_eq!(images(src), [(1, 2, "x (1).png")]);
        let mut th = th();
        let pixels = eframe::egui::ColorImage::filled([400, 200], Color32::RED);
        let t = th.math.ctx.load_texture("t", pixels, Default::default());
        th.images = Rc::new([("x (1).png".to_string(), t)].into());
        let tall = |reveal, wrap| {
            let job = layout(src, reveal, None, &th, wrap);
            assert_eq!(job.text, src);
            let heights = job.sections.iter().filter_map(|s| s.format.line_height);
            heights.filter(|h| *h > 100.0).collect::<Vec<_>>()
        };
        assert_eq!(tall(None, 700.0), [208.0]);
        assert_eq!(tall(None, 200.0), [108.0]); // shrunk to the text's width
        assert!(tall(Some(1..=1), 700.0).is_empty()); // being edited
        assert_eq!(image_size(Vec2::new(100.0, 6000.0), 15.0, 700.0).y, 600.0);
    }

    #[test]
    fn table_cells_styled_and_aligned() {
        let src = "| A | B |\n|---|---|\n| **bold** | x |\n| plain | `c` |";
        let th = th();
        let job = layout(src, None, None, &th, 500.0);
        assert_eq!(job.text, src);
        let sec = |needle: &str| {
            let at = src.find(needle).unwrap();
            job.sections
                .iter()
                .position(|s| s.byte_range.start.0 <= at && at < s.byte_range.end.0)
                .unwrap()
        };
        // ** hidden, the word bold
        assert!(job.sections[sec("**bold")].format.font_id.size < 1.0);
        assert_eq!(
            job.sections[sec("bold**")].format.font_id.family,
            bold_family()
        );
        // the second cell's text starts at its column edge on every row
        let col = tables(src, &th, 500.0, &None)[0].cols[1] + PAD;
        for row in [2, 3] {
            let start: usize = src.split('\n').take(row).map(|l| l.len() + 1).sum();
            let cell = start + src[start + 1..].find('|').unwrap() + 2;
            let first = job
                .sections
                .iter()
                .position(|s| s.byte_range.start.0 == start)
                .unwrap();
            let last = job
                .sections
                .iter()
                .position(|s| s.byte_range.start.0 == cell)
                .unwrap();
            let x = drawn_width(&job, first, &th) - drawn_width(&job, last, &th)
                + job.sections[last].leading_space;
            assert!((x - col).abs() < 0.01, "row {row}: {x} vs {col}");
        }
    }

    #[test]
    fn finds_canvas_embeds() {
        let src = "![[A.canvas#Logic]]\n  ![[b.CANVAS#x y]] \n```\n![[C.canvas#In code]]\n```\n\
                   ![[D.canvas]]\n![[E.canvas#]]\n![[F.md#x]]\ntext ![[G.canvas#x]]\n![[é.canvas#é]]";
        let found: Vec<_> = canvas_embeds(src).into_iter().map(|e| (e.0, e.2)).collect();
        assert_eq!(
            found,
            [
                (0, "A.canvas#Logic"),
                (1, "b.CANVAS#x y"),
                (9, "é.canvas#é")
            ]
        );
        let at = canvas_embeds(src)[2].1;
        assert_eq!(src.chars().nth(at), Some('!'));
    }

    #[test]
    fn finds_code_blocks() {
        let src = "a\n~~~Python hello.py\nprint(\"é\")\n~~~\n```\n```\n```rust\nopen";
        let b = code_blocks(src);
        assert_eq!(b.len(), 2);
        assert_eq!((b[0].n, b[0].lang.as_str()), (0, "python"));
        assert_eq!(b[0].name.as_deref(), Some("hello.py"));
        assert_eq!((b[0].open, b[0].close), (1, 3));
        assert_eq!(&src[b[0].code.clone()], "print(\"é\")\n");
        assert_eq!(
            (b[1].n, &src[b[1].code.clone()], b[1].name.clone()),
            (1, "", None)
        );
        // a file name alone says the language
        let b = code_blocks("```main.py\nx\n```\n");
        assert_eq!(
            (b[0].lang.as_str(), b[0].name.as_deref()),
            ("python", Some("main.py"))
        );
        let b = code_blocks("```Main.java\nx\n```\n~~~Java Hi\ny\n~~~\n");
        assert_eq!(
            (b[0].lang.as_str(), b[0].name.as_deref()),
            ("java", Some("Main.java"))
        );
        assert_eq!(
            (b[1].lang.as_str(), b[1].name.as_deref()),
            ("java", Some("Hi"))
        );
        // ~~~ fences hide what is inside like ```
        assert!(tasks("~~~\n- [ ] no\n~~~\n- [ ] yes").len() == 1);
    }

    #[test]
    fn room_for_code_output() {
        // `th()` asks for 40pt under block 0; the closing fence's row gets it, unless edited
        let ctx = eframe::egui::Context::default();
        let src = "~~~python\nx\n~~~\nb\n";
        for (reveal, tall) in [(None, true), (Some(2..=2), false)] {
            let job = layout(src, reveal, None, &th(), 500.0);
            let mut out = ctx.run_ui(Default::default(), |ui| {
                let g = ui.fonts_mut(|f| f.layout_job(job.clone()));
                let (code, fence) = (g.rows[1].height(), g.rows[2].height());
                assert_eq!(fence >= code + 40.0, tall, "{code} {fence}");
            });
            out.textures_delta.clear();
        }
    }

    #[test]
    fn colors_python() {
        let line = "def f(x): return print('a#b', 1.5) # é done\n";
        let got: Vec<(&str, Tok)> = code_spans("python", line)
            .into_iter()
            .map(|(r, t)| (&line[r], t))
            .collect();
        use Tok::*;
        assert_eq!(
            got,
            [
                ("def", Keyword),
                ("f", Function),
                ("return", Keyword),
                ("print", Builtin),
                ("'a#b'", Str),
                ("1.5", Number),
                ("# é done", Comment)
            ]
        );
        assert_eq!(code_spans("python", "s = \"unclosed é"), [(4..16, Str)]);
        assert!(code_spans("rust", line).is_empty());
    }

    #[test]
    fn colors_java() {
        let line = "public class Hi { /* é */ int n = Math.max(2, 'c'); // \"x\" é\n";
        let got: Vec<(&str, Tok)> = code_spans("java", line)
            .into_iter()
            .map(|(r, t)| (&line[r], t))
            .collect();
        use Tok::*;
        assert_eq!(
            got,
            [
                ("public", Keyword),
                ("class", Keyword),
                ("Hi", Function),
                ("/* é */", Comment),
                ("int", Keyword),
                ("Math", Builtin),
                ("max", Function),
                ("2", Number),
                ("'c'", Str),
                ("// \"x\" é", Comment)
            ]
        );
        // `#` isn't a comment in Java; an open `/*` colors the rest of its line
        assert_eq!(code_spans("java", "a(#)"), [(0..1, Function)]);
        assert_eq!(code_spans("java", "x /* é\n"), [(2..7, Comment)]);
    }

    #[test]
    fn code_block_lines_shown_whole() {
        // blank, short and multi-byte lines, also while the closing fence isn't typed yet
        let src = "```rust\n\n}\né\nlet x;\n";
        let job = layout(src, None, None, &th(), 500.0);
        assert_eq!(job.text, src);
        let hidden: Vec<_> = job
            .sections
            .iter()
            .filter(|s| s.format.color == Color32::TRANSPARENT)
            .map(|s| s.byte_range.start.0..s.byte_range.end.0)
            .collect();
        assert!(hidden.len() == 1 && hidden[0] == (0..3)); // only the fence
    }

    #[test]
    fn finds_math() {
        let tex = |s| math_at(s).map(|m| (m.tex, m.display));
        assert_eq!(tex("$x^2$ y"), Some(("x^2", false)));
        assert_eq!(tex("$$a $ b$$"), Some(("a $ b", true)));
        assert_eq!(tex(r"$a\$b$"), Some((r"a\$b", false))); // escaped
        for no in ["$5 and $6", "$ x$", "$x $", "$$", "$$$$", "$x", "x"] {
            assert_eq!(tex(no), None, "{no}");
        }
        assert!(math_block_at("$$\nx\n$$  \nnext").is_some());
        assert!(math_block_at("$$x$$ text").is_none());
    }

    #[test]
    fn cursor_in_math() {
        let src = "a $x$ `$y$`\n$$\n\n$$\nb $é$ c\n```\n$z$\n```";
        let inside: Vec<usize> = (0..=src.len()).filter(|&at| in_math(src, at)).collect();
        let at = |s: &str| src.find(s).unwrap();
        let (x, block, e) = (at("x"), at("\n\n$$"), at("é"));
        assert_eq!(
            inside,
            [x, x + 1, block, block + 1, block + 2, e, e + 1, e + 2]
        );
    }

    #[test]
    fn formulas_hidden_unless_edited() {
        let th = th();
        let found = |src: &str, reveal, cursor| {
            let mut job = layout(src, reveal, cursor, &th, 500.0);
            assert_eq!(job.text, src);
            highlight(&mut job, &[0..1, 3..src.len()], Color32::RED); // must not move them
            let f = formulas(&job, &th);
            f.iter().map(|f| (f.at - 1, f.block)).collect::<Vec<_>>()
        };
        let src = "é $x$ and $y$";
        assert_eq!(found(src, None, None), [(2, false), (10, false)]);
        assert_eq!(found(src, Some(0..=0), Some(4..4)), [(10, false)]); // cursor in the first
        let src = "a\n$$\n\\frac12\n\n$$\nb $$x$$";
        assert_eq!(found(src, None, None), [(2, true), (19, false)]);
        assert_eq!(found(src, Some(3..=3), Some(14..14)), [(19, false)]);
        assert_eq!(found("$\\nope$ `$x$`\n```\n$$x$$\n```", None, None), []);
    }

    /// egui must put the text after a formula where the painted formula ends, also wrapped.
    #[test]
    fn formula_gap_matches_egui() {
        let ctx = eframe::egui::Context::default();
        crate::theme::install_fonts(&ctx);
        let mut checked = 0;
        let mut out = ctx.run_ui(Default::default(), |ui| {
            let font = FontId::proportional(16.0);
            let th = Theme {
                size: 16.0,
                char_w: ui.fonts_mut(|f| f.glyph_width(&font, '0')),
                math: Math {
                    ctx: ui.ctx().clone(),
                    cache: Default::default(),
                },
                ..th()
            };
            for (src, after, rows) in [
                (r"a $\frac{a}{b} + c$ z", 19, 1),
                (r"some words to fill it up $\frac{a}{b} + c$ z", 42, 2),
            ] {
                let job = layout(src, None, None, &th, 250.0);
                let g = ui.fonts_mut(|f| f.layout_job(job));
                assert_eq!(g.rows.len(), rows);
                let pos = |c| g.pos_from_cursor(eframe::egui::text::CCursor::new(c));
                let f = &formulas(&g.job, &th)[0];
                assert_eq!(pos(f.at).top(), pos(after).top()); // not split over rows
                let (from, to) = (pos(f.at).left() - f.gap, pos(after).left());
                assert!((to - from - f.width).abs() < 2.0, "{from} {to} {}", f.width);
                assert!(to <= 250.0);
                checked += 1;
            }
        });
        out.textures_delta.clear(); // egui panics on unhandled ones
        assert!(checked >= 2);
    }

    #[test]
    fn highlight_splits_sections() {
        let src = "a **bold** é b\n- [ ] todo";
        let plain = layout(src, None, None, &th(), 500.0);
        let mut job = plain.clone();
        // across a marker/text boundary, and a lone later one
        highlight(&mut job, &[0..6, 11..13], Color32::RED);
        assert_eq!(job.text, src);
        let mut at = 0;
        for s in &job.sections {
            assert_eq!(s.byte_range.start.0, at); // no gaps, no overlaps
            at = s.byte_range.end.0;
            let hit = (0..6).contains(&s.byte_range.start.0) || s.byte_range.start.0 == 11;
            assert_eq!(s.format.background == Color32::RED, hit);
        }
        assert_eq!(at, src.len());
        let space = |j: &LayoutJob| j.sections.iter().map(|s| s.leading_space).sum::<f32>();
        assert_eq!(space(&job), space(&plain));
    }

    #[test]
    fn markers_hidden_off_cursor_line() {
        let job = layout("**bold**", None, None, &th(), 500.0);
        let hidden = job
            .sections
            .iter()
            .filter(|s| s.format.color == Color32::TRANSPARENT)
            .count();
        assert_eq!(hidden, 2);
        let hidden = |cursor: usize| {
            let src = "a **bold** ~~s~~ `c` long paragraph";
            layout(src, Some(0..=0), Some(cursor..cursor), &th(), 500.0)
                .sections
                .iter()
                .filter(|s| s.format.color == Color32::TRANSPARENT)
                .count()
        };
        // only the span the cursor touches shows its markers, not the whole line
        for touching in [2, 5, 10, 11, 14, 17, 20] {
            assert_eq!(hidden(touching), 4, "{touching}");
        }
        assert_eq!(hidden(0), 6);
        assert_eq!(hidden(30), 6);
    }

    #[test]
    fn finds_tasks() {
        let src = "é\n  - [ ] a\n```\n- [x] code\n```\n- [X] b";
        assert_eq!(tasks(src), vec![(1, 4, false), (5, 31, true)]);
    }

    #[test]
    fn table_columns_fit_their_text() {
        let mut th = th();
        th.char_w = 10.0;
        crate::theme::install_fonts(&th.math.ctx);
        // fonts are there from the first frame on
        let mut out = th.math.ctx.run_ui(Default::default(), |_| {});
        out.textures_delta.clear();
        let get = |src: &str, wrap: f32| tables(src, &th, wrap, &None);
        let src = "intro\n| A | B |\n| --- | --- |\n| long cell | x |";
        let t = get(src, f32::INFINITY);
        assert_eq!((t.len(), t[0].first, t[0].sep, t[0].last), (1, 1, 2, 3));
        assert_eq!(t[0].cols, [0.0, 110.0, 140.0]);
        assert_eq!(t[0].wraps, [false, false, false]);
        assert!(get("| not | a table |\ntext", f32::INFINITY).is_empty());
        assert!(get("| a |\n|", f32::INFINITY).is_empty());
        // too wide: columns narrowed to fit, the long cell wraps
        let t = get(src, 120.0);
        assert!(t[0].cols[1] < 110.0);
        assert_eq!(t[0].wraps, [false, false, true]);
        // narrowed, but never below a column's longest word
        let t = &get(
            "| **Approach** | x |\n|---|---|\n| a | one two three four five six seven |",
            200.0,
        )[0];
        assert!(
            t.cols[1] - 2.0 * PAD >= 80.0 && t.cols[2] <= 192.0,
            "{:?}",
            t.cols
        );
        assert_eq!(t.wraps, [false, false, true]);
        // one very long word doesn't squeeze the other columns below their words
        let long =
            "| Environment | x |\n|---|---|\n| a | sfsfdsfsdfsdfsdfsdfdsfsdfdsfssdfsdfsdfsfdsdsf |";
        let t = &get(long, 300.0)[0];
        assert!(t.cols[1] - 2.0 * PAD >= 110.0, "{:?}", t.cols);
        for src in [src, long] {
            for wrap in [138.0, 60.0] {
                for reveal in [None, Some(3..=3)] {
                    assert_eq!(layout(src, reveal, None, &th, wrap).text, src);
                }
            }
        }
        // hidden markdown takes no room, but does while the cursor is in the cell
        let src = "| [ab](https://example.com) | $x$ |\n|---|---|\n| **abc** | |";
        assert_eq!(get(src, f32::INFINITY)[0].cols[1], 50.0);
        let edited = tables(src, &th, f32::INFINITY, &Some(5..5));
        assert_eq!(edited[0].cols[1], 270.0);
    }

    #[test]
    fn table_cells_split_and_align() {
        assert_eq!(
            cells(r"| a \| b | [[N|l]] | [[N\|é]] |"),
            [r" a \| b ", " [[N|l]] ", r" [[N\|é]] "]
        );
        assert_eq!(cells("| [[open | b |  "), [" [[open ", " b "]);
        assert_eq!(cells("|a||"), ["a", ""]);
        assert_eq!(cells("| a | |"), [" a ", " "]);
        assert_eq!(cells(r"| a\"), [r" a\"]);
        assert!(matches!(link_at(r"[[N\|é]]", 3), Some((LinkHit::Wiki(t), _)) if t == "N"));
        assert_eq!(wikilinks(r"[[N\|é]]"), ["N"]);

        let src = "| wide one | wide two | wide 3 |\n|:--|:-:|--:|\n| a | bb | c |";
        let th = th();
        let t = &tables(src, &th, 700.0, &None)[0];
        assert_eq!(t.align, [0.0, 0.5, 1.0]);
        let job = layout(src, None, None, &th, 700.0);
        assert_eq!(job.text, src);
        // where the text of a cell starts
        let x = |text: &str| {
            let at = src.rfind(text).unwrap();
            let k = job.sections.iter().position(|s| s.byte_range.start.0 == at);
            let line = src[..at].rfind('\n').unwrap() + 1;
            let first = job
                .sections
                .iter()
                .position(|s| s.byte_range.start.0 == line);
            drawn_width(&job, first.unwrap(), &th) - drawn_width(&job, k.unwrap(), &th)
        };
        assert!((x("a |") - PAD).abs() < 1.0);
        let middle = (t.cols[1] + t.cols[2]) / 2.0;
        assert!((x("bb |") + th.char_w - middle).abs() < 1.0);
        assert!((x("c |") + th.char_w + PAD - t.cols[3]).abs() < 1.0);
    }

    #[test]
    fn finds_links() {
        let s = "see [[My Note|alias]] and [site](https://a.b)";
        assert!(
            matches!(link_at(s, 8), Some((LinkHit::Wiki(t), r)) if t == "My Note" && r == (4..21))
        );
        assert!(
            matches!(link_at(s, 28), Some((LinkHit::Url(u), r)) if u == "https://a.b" && r == (26..45))
        );
        assert!(link_at(s, 1).is_none());
    }

    #[test]
    fn web_urls() {
        let url = |s| web_url(s).unwrap();
        assert_eq!(url(" a.b/c d "), "https://a.b/c%20d");
        assert_eq!(url("HTTP://a.b"), "HTTP://a.b");
        assert_eq!(url("a.b?u=http://c"), "https://a.b?u=http://c");
        let s = format!("[x]({})", url("https://a.b/c_(d)"));
        assert!(matches!(link_at(&s, 1), Some((_, r)) if r == (0..s.len())));
        assert!(web_url("  ").is_none());
        assert!(!is_web_link("file:///etc") && !is_web_link("a.md"));
        assert!(can_link("a (b) ü") && !can_link("a\nb") && !can_link("a]"));
    }

    #[test]
    fn task_references() {
        let src = "x {büro A} {gone} `{Büro a}`";
        let underlined = |cursor| {
            let job = layout(src, None, cursor, &th(), 500.0);
            assert_eq!(job.text, src);
            let lines = job
                .sections
                .iter()
                .filter(|s| s.format.underline.width > 0.0);
            lines
                .map(|s| {
                    (
                        &src[s.byte_range.start.0..s.byte_range.end.0],
                        s.format.underline.color,
                    )
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(underlined(None), [("büro A", Color32::ORANGE)]);
        assert_eq!(underlined(Some(4..4)), [("büro A", Color32::ORANGE)]);

        let query = |s: &str| task_query(s, s.len()).map(|(o, q)| (o, q.to_string()));
        assert_eq!(query("é {bü"), Some((3, "bü".into())));
        assert_eq!(query("{"), Some((0, "".into())));
        for s in [
            "{a}",
            "{a\n",
            "{ a",
            "$\\frac{",
            "x^{",
            "`{",
            "fn() {",
            "```\n{\n{",
        ] {
            assert_eq!(query(s).is_some(), s == "fn() {", "{s}");
        }
        assert_eq!(task_query("$$ {a $$", 5), None);
    }

    #[test]
    fn youtube_videos() {
        let embed = |u: &str| youtube_embed(u);
        let video = Some("https://www.youtube.com/embed/aqz-KE-bpKQ".to_string());
        for u in [
            "https://www.youtube.com/watch?v=aqz-KE-bpKQ",
            "http://M.YouTube.com/watch?app=desktop&v=aqz-KE-bpKQ&list=PLx",
            "https://youtu.be/aqz-KE-bpKQ?si=abc",
            "https://youtube.com/shorts/aqz-KE-bpKQ",
            "https://www.youtube.com/live/aqz-KE-bpKQ/",
            "https://www.youtube-nocookie.com/embed/aqz-KE-bpKQ",
            "https://youtu.be/aqz-KE-bpKQ?t=soon",
            "https://youtu.be/aqz-KE-bpKQ?t=99999999999h",
        ] {
            assert_eq!(embed(u), video, "{u}");
        }
        for (t, s) in [("t=90", 90), ("t=1h2m3s", 3723), ("start=5", 5)] {
            let at = embed(&format!("https://youtu.be/aqz-KE-bpKQ?{t}"));
            let want = format!("https://www.youtube.com/embed/aqz-KE-bpKQ?start={s}");
            assert_eq!(at.as_ref(), Some(&want));
            assert_eq!(embed(&want), at); // loading it again changes nothing
        }
        for u in [
            "https://www.youtube.com/",
            "https://www.youtube.com/@blender",
            "https://www.youtube.com/watch?v=short",
            "https://www.youtube.com/embed/videoseries?list=PLx",
            "https://youtube.com.evil.example/watch?v=aqz-KE-bpKQ",
            "https://youtu.be/aqz-KE-bpé",
            "ftp://youtu.be/aqz-KE-bpKQ",
        ] {
            assert_eq!(embed(u), None, "{u}");
        }
    }

    /// On the cursor's line, a link stays collapsed until the cursor touches it.
    #[test]
    fn link_markers_reveal_only_at_cursor() {
        let src = "see [[English/test|test]] here";
        // bytes drawn invisible (egui merges equal adjacent sections, so count bytes)
        let hidden = |job: &LayoutJob| -> usize {
            job.sections
                .iter()
                .filter(|s| s.format.color == Color32::TRANSPARENT)
                .map(|s| s.byte_range.end.0 - s.byte_range.start.0)
                .sum()
        };
        let line = Some(0..=0);
        assert_eq!(
            hidden(&layout(src, line.clone(), Some(1..1), &th(), 500.0)),
            17
        ); // "[[English/test|" + "]]" hidden though the cursor is on this line
        assert_eq!(
            hidden(&layout(src, line.clone(), Some(10..10), &th(), 500.0)),
            0
        ); // inside
        assert_eq!(hidden(&layout(src, line, Some(25..25), &th(), 500.0)), 0); // right after ]]
        assert_eq!(hidden(&layout(src, None, Some(29..29), &th(), 500.0)), 17);
    }

    #[test]
    fn finds_link_query() {
        assert_eq!(
            wikilinks("[[A]] and [[b/C|see c]]\n[[D#Intro]] [[ ]] [[open"),
            ["A", "b/C", "D"]
        );
        assert_eq!(link_query("see [[My No", 11), Some((4, "My No")));
        assert_eq!(link_query("see [[", 6), Some((4, "")));
        assert_eq!(link_query("[[a]] b", 7), None); // already closed
        assert_eq!(link_query("[[a\nb", 5), None); // other line
        assert_eq!(link_query("plain", 5), None);
    }

    #[test]
    fn bold_and_search_urls() {
        let apply = |s: &str, from: usize, to: usize| {
            let (r, rep) = toggle_bold(s, from, to).unwrap();
            let mut out = s.to_string();
            out.replace_range(r, &rep);
            out
        };
        assert_eq!(apply("say hello world", 4, 10), "say **hello** world");
        assert_eq!(apply("say **hello** world", 4, 13), "say hello world");
        assert_eq!(apply("say **hello** world", 6, 11), "say hello world");
        assert_eq!(
            apply("say **a** and **b**", 4, 19),
            "say ****a** and **b****"
        );
        assert_eq!(apply("one\n\n  two ", 0, 11), "**one**\n\n  **two** ");
        assert_eq!(apply("**one**\n  **two**", 0, 17), "one\n  two");
        assert_eq!(toggle_bold("   \n ", 0, 5), None);

        assert_eq!(
            search_url("  rust   traits & lifetimes/é "),
            Some("https://duckduckgo.com/?q=rust+traits+%26+lifetimes%2F%C3%A9".into())
        );
        assert_eq!(search_url(" \n\t "), None);
    }
}
