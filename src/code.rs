//! Code blocks of notes as files (`<vault>/codes/<language>/<name>`), running them, and the
//! text edits of the code tab (indent, comment, new line). No UI.

use crate::live::{self, CodeBlock};
use eframe::egui;
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::{
        Arc, Mutex,
        mpsc::{Receiver, Sender, channel},
    },
    time::Duration,
};

/// A language whose code blocks run.
pub struct Lang {
    /// Its fence word, also the folder under `codes/` (`python`).
    pub name: &'static str,
    /// Other fence words for it (`py`).
    aliases: &'static [&'static str],
    /// File extension of its files (`py`).
    pub ext: &'static str,
    /// What starts a line comment (Ctrl+/ in the code tab).
    pub comment: &'static str,
    /// A line ending in this opens a block: Enter indents the next one more.
    pub opens: char,
    /// The program that runs a file (Linux/macOS, Windows), and its arguments before the file.
    program: (&'static str, &'static str),
    args: &'static [&'static str],
    /// What has to be installed for it, said when the program can't be found.
    needs: &'static str,
}

pub const PYTHON: Lang = Lang {
    name: "python",
    aliases: &["py"],
    ext: "py",
    comment: "#",
    opens: ':',
    program: ("python3", "python"),
    args: &["-u"], // unbuffered: output shows as it is printed
    needs: "Python 3",
};

/// Run as a single source file (Java 11+): `java Hello.java` compiles it in memory and runs
/// the first class, so the file's name doesn't have to match a class and no `.class` is left.
pub const JAVA: Lang = Lang {
    name: "java",
    aliases: &[],
    ext: "java",
    comment: "//",
    opens: '{',
    program: ("java", "java"),
    // its output and errors as UTF-8 whatever the locale says, as `read_chunks` reads them
    args: &["-Dstdout.encoding=UTF-8", "-Dstderr.encoding=UTF-8"],
    needs: "a JDK (Java 11 or newer)",
};

/// The languages that run.
pub const LANGS: [&Lang; 2] = [&PYTHON, &JAVA];

/// The language of a fence's word (lowercase), if it runs.
pub fn lang(word: &str) -> Option<&'static Lang> {
    LANGS
        .into_iter()
        .find(|l| l.name == word || l.aliases.contains(&word))
}

/// The language of a code file, by its extension.
pub fn lang_of(path: &Path) -> Option<&'static Lang> {
    let ext = path.extension()?.to_str()?;
    LANGS.into_iter().find(|l| l.ext.eq_ignore_ascii_case(ext))
}

/// Is `path` a code file the code tab opens?
pub fn is_code(path: &Path) -> bool {
    lang_of(path).is_some()
}

/// The note's blocks in a language that runs, and the file each is stored as: the name after
/// the language (`~~~python hello.py`), else `<note name> <k>.<ext>` (k-th unnamed one of its
/// language, so adding a block of another language never renames these).
pub fn block_files(vault: &Path, note: &Path, src: &str) -> Vec<(CodeBlock, PathBuf)> {
    let stem = note.file_stem().unwrap_or_default().to_string_lossy();
    let mut unnamed = std::collections::HashMap::new();
    let mut out = vec![];
    for b in live::code_blocks(src) {
        let Some(Lang {
            name: folder, ext, ..
        }) = lang(&b.lang)
        else {
            continue;
        };
        // the name is untrusted (shared notes): a bare file name, nothing like `../x`
        let named = b.name.as_deref().and_then(|n| Path::new(n).file_name());
        let name = match named.map(|n| n.to_string_lossy()) {
            Some(n) if n.to_lowercase().ends_with(&format!(".{ext}")) => n.into_owned(),
            Some(n) => format!("{n}.{ext}"),
            None => {
                let k = unnamed.entry(folder).or_insert(0);
                *k += 1;
                format!("{stem} {k}.{ext}")
            }
        };
        out.push((
            b,
            vault.join(crate::vault::CODES_DIR).join(folder).join(name),
        ));
    }
    out
}

/// Write each runnable block of the note to its file, unless it already holds that code.
pub fn store(vault: &Path, note: &Path, src: &str) -> std::io::Result<Vec<PathBuf>> {
    let mut written = vec![];
    for (b, file) in block_files(vault, note, src) {
        let code = dedent(&src[b.code]);
        if std::fs::read_to_string(&file).ok().as_deref() == Some(code.as_str()) {
            continue;
        }
        std::fs::create_dir_all(file.parent().unwrap_or(vault))?;
        std::fs::write(&file, code)?;
        written.push(file);
    }
    Ok(written)
}

/// `code` without the indent all its lines share: a block indented in the note still runs.
pub fn dedent(code: &str) -> String {
    let lines = code.split_inclusive('\n');
    let pad = lines
        .clone()
        .filter(|l| !l.trim().is_empty())
        .map(|l| l.len() - l.trim_start_matches([' ', '\t']).len())
        .min()
        .unwrap_or(0);
    // blank lines may be shorter than the indent
    lines
        .map(|l| {
            l.get(pad..)
                .filter(|_| !l.trim().is_empty())
                .unwrap_or(l.trim_start_matches([' ', '\t']))
        })
        .collect()
}

/// `src` with the block stored as `file` holding `code` instead (`None`: no such block, or
/// nothing changes).
pub fn put_back(vault: &Path, note: &Path, src: &str, file: &Path, code: &str) -> Option<String> {
    let (b, _) = block_files(vault, note, src)
        .into_iter()
        .find(|(_, f)| f == file)?;
    let mut code = code.to_string();
    if !code.is_empty() && !code.ends_with('\n') {
        code.push('\n'); // the closing fence keeps a line of its own
    }
    if src[b.code.clone()] == code {
        return None;
    }
    let mut out = src.to_string();
    out.replace_range(b.code, &code);
    Some(out)
}

/// Most output kept of a run (bytes); older text is dropped.
const MAX_OUT: usize = 64 * 1024;

/// A program started by `run`: its output so far and how it ended.
pub struct Run {
    pub out: String,
    /// How it ended (`None` while running).
    pub done: Option<String>,
    rx: Receiver<Msg>,
    child: Arc<Mutex<Child>>,
    /// Where `send` writes what the user types (`input()` reads it).
    stdin: Option<ChildStdin>,
}

enum Msg {
    Out(String),
    Done(String),
}

/// Run the code file `file` (a language in `LANGS`) in its folder, the output read on threads.
pub fn run(file: &Path, ctx: &egui::Context) -> Run {
    let (tx, rx) = channel();
    let started = match lang_of(file) {
        None => Err(format!(
            "Notefy can't run {} files",
            file.extension().unwrap_or_default().to_string_lossy()
        )),
        Some(l) => {
            let program = if cfg!(windows) {
                l.program.1
            } else {
                l.program.0
            };
            Command::new(program)
                .args(l.args)
                .arg(file)
                .current_dir(file.parent().unwrap_or(Path::new(".")))
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .map_err(|e| match e.kind() {
                    std::io::ErrorKind::NotFound => {
                        format!("Can't start {program}: it needs {} installed", l.needs)
                    }
                    _ => format!("Can't start {program}: {e}"),
                })
        }
    };
    let mut child = match started {
        Ok(c) => c,
        Err(why) => {
            let _ = tx.send(Msg::Done(why.clone()));
            // a child that is already over, so `Run` stays simple
            let none = Command::new(if cfg!(windows) { "cmd" } else { "true" })
                .args(if cfg!(windows) {
                    &["/c", "exit"][..]
                } else {
                    &[][..]
                })
                .spawn();
            let Ok(none) = none else {
                panic!("can't start even an empty process: {why}");
            };
            return Run {
                out: String::new(),
                done: None,
                rx,
                child: Arc::new(Mutex::new(none)),
                stdin: None,
            };
        }
    };
    let stdin = child.stdin.take();
    let pipes: [Option<Box<dyn Read + Send>>; 2] = [
        child.stdout.take().map(|p| Box::new(p) as _),
        child.stderr.take().map(|p| Box::new(p) as _),
    ];
    for pipe in pipes.into_iter().flatten() {
        let (tx, ctx) = (tx.clone(), ctx.clone());
        std::thread::spawn(move || read_chunks(pipe, &tx, &ctx));
    }
    let child = Arc::new(Mutex::new(child));
    let (waiting, ctx) = (child.clone(), ctx.clone());
    std::thread::spawn(move || {
        loop {
            let status = waiting.lock().map(|mut c| c.try_wait());
            match status {
                Ok(Ok(Some(s))) => {
                    std::thread::sleep(Duration::from_millis(50)); // the last lines first
                    let how = match s.code() {
                        Some(0) => "Done".to_string(),
                        Some(c) => format!("Exited with code {c}"),
                        None => "Stopped".to_string(),
                    };
                    let _ = tx.send(Msg::Done(how));
                    ctx.request_repaint();
                    return;
                }
                Ok(Ok(None)) => std::thread::sleep(Duration::from_millis(30)),
                _ => return,
            }
        }
    });
    Run {
        out: String::new(),
        done: None,
        rx,
        child,
        stdin,
    }
}

/// Pass on the program's output as it comes, prompts without a newline too (`input("> ")`).
fn read_chunks(mut pipe: Box<dyn Read + Send>, tx: &Sender<Msg>, ctx: &egui::Context) {
    let (mut buf, mut held) = ([0u8; 4096], Vec::new());
    while let Ok(n) = pipe.read(&mut buf) {
        if n == 0 {
            return;
        }
        held.extend_from_slice(&buf[..n]);
        // a character cut in two waits for its other half
        let cut = match std::str::from_utf8(&held) {
            Err(e) if e.error_len().is_none() => e.valid_up_to(),
            _ => held.len(),
        };
        let text = String::from_utf8_lossy(&held[..cut]).into_owned();
        held.drain(..cut);
        if tx.send(Msg::Out(text)).is_err() {
            return;
        }
        ctx.request_repaint();
    }
}

/// Add program output to `out` like a terminal shows it: `\r\n` (Windows) is a new line, a
/// lone `\r` starts the line over (progress bars), color codes (`ESC[…m`) are dropped.
pub fn push_output(out: &mut String, chunk: &str) {
    let mut chars = chunk.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' if chars.peek() == Some(&'\n') => {}
            '\r' => out.truncate(out.rfind('\n').map_or(0, |i| i + 1)),
            '\x1b' => {
                // CSI: ESC [ params final-byte; OSC: ESC ] … BEL
                match chars.next() {
                    Some('[') => while chars.next().is_some_and(|c| !('@'..='~').contains(&c)) {},
                    Some(']') => while chars.next().is_some_and(|c| c != '\x07') {},
                    _ => {}
                }
            }
            c => out.push(c),
        }
    }
}

impl Run {
    /// Take in what arrived since last time.
    pub fn poll(&mut self) {
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Out(s) => push_output(&mut self.out, &s),
                Msg::Done(how) => self.done = Some(how),
            }
        }
        if self.out.len() > MAX_OUT {
            let mut cut = self.out.len() - MAX_OUT;
            while !self.out.is_char_boundary(cut) {
                cut += 1;
            }
            self.out.drain(..cut);
        }
    }

    /// Can it still read what is typed?
    pub fn reading(&self) -> bool {
        self.done.is_none() && self.stdin.is_some()
    }

    /// Give the program a line of input, shown in the output like a terminal echoes it.
    pub fn send(&mut self, line: &str) {
        self.out.push_str(line);
        self.out.push('\n');
        if let Some(w) = &mut self.stdin
            && writeln!(w, "{line}").and_then(|_| w.flush()).is_err()
        {
            self.stdin = None; // it closed its input or ended
        }
    }

    pub fn stop(&self) {
        if let Ok(mut c) = self.child.lock() {
            let _ = c.kill();
        }
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        if self.done.is_none() {
            self.stop(); // cleared or rerun: don't leave it running unseen
        }
    }
}

// ---------- code tab editing; char offsets, like egui's cursors ----------

const INDENT: &str = "    ";

fn byte(s: &str, c: usize) -> usize {
    s.char_indices().nth(c).map_or(s.len(), |(b, _)| b)
}

/// Byte ranges of the starts of the lines touched by chars `a..b`.
fn line_starts(s: &str, a: usize, b: usize) -> Vec<usize> {
    let (a, mut b) = (byte(s, a), byte(s, b));
    if b > a && s[..b].ends_with('\n') {
        b -= 1; // a selection ending at a line start leaves that line alone
    }
    let first = s[..a].rfind('\n').map_or(0, |i| i + 1);
    let mut out = vec![first];
    out.extend(s[first..b].match_indices('\n').map(|(i, _)| first + i + 1));
    out
}

/// Apply `edits` (byte offset, bytes removed, text put there; ASCII, ascending) to `s`,
/// keeping the selection `a..b` (chars) on the same text.
fn edit(s: &str, edits: &[(usize, usize, &str)], a: usize, b: usize) -> (String, usize, usize) {
    let caret = a == b;
    let (mut t, mut a, mut b) = (s.to_string(), a, b);
    for &(at, rem, ins) in edits.iter().rev() {
        t.replace_range(at..at + rem, ins);
        let p = s[..at].chars().count();
        // the start of a selection stays before text put at it
        let mv = |c: usize, stay: bool| match c {
            c if c < p || (c == p && stay) => c,
            c if c <= p + rem => p + ins.len(),
            c => c - rem + ins.len(),
        };
        (a, b) = (mv(a, !caret), mv(b, false));
    }
    (t, a, b)
}

/// Tab / Shift+Tab over the selection `a..b` (chars): a cursor alone gets spaces up to the
/// next stop; lines of a selection, or Shift+Tab, move by one indent. New text and selection.
pub fn indent(s: &str, a: usize, b: usize, out: bool) -> (String, usize, usize) {
    let (a, b) = (a.min(b), a.max(b));
    if a == b && !out {
        let col = s[..byte(s, a)]
            .rsplit('\n')
            .next()
            .unwrap_or("")
            .chars()
            .count();
        let pad = &INDENT[col % INDENT.len()..];
        return edit(s, &[(byte(s, a), 0, pad)], a, b);
    }
    let edits: Vec<_> = line_starts(s, a, b)
        .into_iter()
        .map(|st| match out {
            true => (
                st,
                s[st..].bytes().take(4).take_while(|&c| c == b' ').count(),
                "",
            ),
            false => (st, 0, INDENT),
        })
        .collect();
    edit(s, &edits, a, b)
}

/// Ctrl+/: comment the touched lines with `mark` and a space (`# `, `// `), or uncomment them
/// if all are.
pub fn toggle_comment(s: &str, a: usize, b: usize, mark: &str) -> (String, usize, usize) {
    let (a, b) = (a.min(b), a.max(b));
    let code_at = |st: usize| st + s[st..].len() - s[st..].trim_start_matches([' ', '\t']).len();
    // blank lines are left alone
    let lines: Vec<usize> = line_starts(s, a, b)
        .into_iter()
        .map(code_at)
        .filter(|&at| at < s.len() && !s[at..].starts_with('\n'))
        .collect();
    let all = !lines.is_empty() && lines.iter().all(|&at| s[at..].starts_with(mark));
    let spaced = format!("{mark} ");
    let edits: Vec<_> = lines
        .into_iter()
        .map(|at| match all {
            true => (
                at,
                mark.len() + s[at + mark.len()..].starts_with(' ') as usize,
                "",
            ),
            false => (at, 0, spaced.as_str()),
        })
        .collect();
    edit(s, &edits, a, b)
}

/// Enter at char `at`: a new line indented like this one, one level more after `opens`
/// (`:` in Python, `{` in Java).
pub fn new_line(s: &str, at: usize, opens: char) -> (String, usize) {
    let at_b = byte(s, at);
    let line = s[..at_b].rsplit('\n').next().unwrap_or("");
    let mut pad: String = line
        .chars()
        .take_while(|c| *c == ' ' || *c == '\t')
        .collect();
    if line.trim_end().ends_with(opens) {
        pad.push_str(INDENT);
    }
    let mut t = s.to_string();
    t.insert_str(at_b, &format!("\n{pad}"));
    (t, at + 1 + pad.chars().count())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_become_files() {
        let v = Path::new("/v");
        let note = Path::new("/v/sub/My note.md");
        let src = "~~~python\na\n~~~\n```py ../../evil\nb\n```\n```rust\nc\n```\n~~~python\n~~~\n";
        let files: Vec<PathBuf> = block_files(v, note, src).into_iter().map(|b| b.1).collect();
        assert_eq!(
            files,
            [
                "/v/codes/python/My note 1.py",
                "/v/codes/python/evil.py",
                "/v/codes/python/My note 2.py"
            ]
            .map(PathBuf::from)
        );
        let edited = put_back(v, note, src, &files[1], "x = 1").unwrap();
        assert!(edited.starts_with("~~~python\na\n~~~\n```py ../../evil\nx = 1\n```\n"));
        assert_eq!(put_back(v, note, src, &files[0], "a\n"), None);
        assert_eq!(dedent("    if x:\n\n        y()\n"), "if x:\n\n    y()\n");
        assert_eq!(dedent("a\n  b\n"), "a\n  b\n");
        // the empty one gets code
        let filled = put_back(v, note, src, &files[2], "é").unwrap();
        assert!(filled.ends_with("~~~python\né\n~~~\n"));
        // Java: by the fence word or a file name alone; unnamed ones numbered apart from Python's
        let src = "```java\na\n```\n```Main.java\nb\n```\n~~~java Hi\nc\n~~~\n```python\nd\n```\n";
        let files: Vec<PathBuf> = block_files(v, note, src).into_iter().map(|b| b.1).collect();
        assert_eq!(
            files,
            [
                "/v/codes/java/My note 1.java",
                "/v/codes/java/Main.java",
                "/v/codes/java/Hi.java",
                "/v/codes/python/My note 1.py",
            ]
            .map(PathBuf::from)
        );
        assert!(is_code(Path::new("/v/codes/java/A.JAVA")) && !is_code(Path::new("a.rs")));
        assert_eq!(lang("py").map(|l| l.name), Some("python"));
        assert_eq!(lang_of(Path::new("x.java")).map(|l| l.comment), Some("//"));
    }

    #[test]
    fn stores_and_runs() {
        let dir = std::env::temp_dir().join(format!("notefy-code-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let note = dir.join("n.md");
        let src = "~~~python hi\nprint('hé', input('Name: '))\nraise SystemExit(3)\n~~~\n";
        assert_eq!(store(&dir, &note, src).unwrap().len(), 1);
        assert!(store(&dir, &note, src).unwrap().is_empty()); // unchanged: not written again
        let file = dir.join("codes/python/hi.py");
        if Command::new("python3").arg("-V").output().is_ok() {
            let mut r = run(&file, &egui::Context::default());
            r.send("yes");
            for _ in 0..200 {
                r.poll();
                if r.done.is_some() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            assert_eq!(r.out, "yes\nName: hé yes\n");
            assert_eq!(r.done.as_deref(), Some("Exited with code 3"));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Run `file` to its end, typing `typed` into it.
    fn run_to_end(file: &Path, typed: &str) -> Run {
        let mut r = run(file, &egui::Context::default());
        r.send(typed);
        for _ in 0..1500 {
            r.poll();
            if r.done.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        r
    }

    #[test]
    fn runs_java() {
        if Command::new("java").arg("-version").output().is_err() {
            return; // no JDK here
        }
        let dir = std::env::temp_dir().join(format!("notefy-java-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let note = dir.join("n.md");
        // an unnamed block (`n 1.java`: a space, no class of that name) whose public class
        // has another name, reading a line; then one that doesn't compile
        let src = "```java\nimport java.util.Scanner;\n\npublic class Hello {\n    \
                   public static void main(String[] a) {\n        \
                   System.out.print(\"Name: \");\n        \
                   String n = new Scanner(System.in).nextLine();\n        \
                   System.out.println(\"hé \" + n);\n        System.exit(3);\n    }\n}\n```\n\
                   ~~~java Bad\nclass Bad { int x = \"s\"; }\n~~~\n";
        assert_eq!(store(&dir, &note, src).unwrap().len(), 2);
        let r = run_to_end(&dir.join("codes/java/n 1.java"), "yes");
        // (a JAVA_TOOL_OPTIONS in the environment makes java print a line of its own)
        let lines = r.out.split_inclusive('\n');
        let out: String = lines.filter(|l| !l.starts_with("Picked up ")).collect();
        assert_eq!(out, "yes\nName: hé yes\n");
        assert_eq!(r.done.as_deref(), Some("Exited with code 3"));
        let r = run_to_end(&dir.join("codes/java/Bad.java"), "");
        assert!(r.out.contains("error: incompatible types"), "{:?}", r.out);
        assert_eq!(r.done.as_deref(), Some("Exited with code 1"));
        assert!(!dir.join("codes/java/Hello.class").exists()); // compiled in memory
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn says_what_is_missing() {
        let r = run_to_end(Path::new("/nowhere/x.rs"), "");
        assert_eq!(r.done.as_deref(), Some("Notefy can't run rs files"));
    }

    #[test]
    fn output_like_a_terminal() {
        let mut out = String::from("old\n");
        push_output(
            &mut out,
            "a\r\nb 10%\rb 99%\r\n\x1b[1;32mgreen\x1b[0m \x1b]0;title\x07é",
        );
        assert_eq!(out, "old\na\nb 99%\ngreen é");
    }

    #[test]
    fn editing_helpers() {
        // Tab at a cursor: to the next stop
        assert_eq!(indent("ab", 2, 2, false), ("ab  ".into(), 4, 4));
        // lines of a selection, in and out
        let (t, a, b) = indent("x\ny\nz", 0, 3, false);
        assert_eq!((t.as_str(), a, b), ("    x\n    y\nz", 0, 11));
        let (t, a, b) = indent(&t, 0, 11, true);
        assert_eq!((t.as_str(), a, b), ("x\ny\nz", 0, 3));
        assert_eq!(indent("  é", 3, 3, true).0, "é");
        // comments
        let (t, ..) = toggle_comment("a\n  b\n\nc", 0, 6, "#");
        assert_eq!(t, "# a\n  # b\n\nc");
        assert_eq!(toggle_comment(&t, 0, 10, "#").0, "a\n  b\n\nc");
        assert_eq!(toggle_comment("é = 1", 2, 2, "#"), ("# é = 1".into(), 4, 4));
        // Java's comments
        let (t, a, _) = toggle_comment("int x;\n  y();", 0, 9, "//");
        assert_eq!((t.as_str(), a), ("// int x;\n  // y();", 0));
        assert_eq!(toggle_comment(&t, 0, 12, "//").0, "int x;\n  y();");
        assert_eq!(toggle_comment("//x", 0, 0, "//").0, "x");
        // Enter keeps the indent, adds one after a colon (Python) or a brace (Java)
        assert_eq!(
            new_line("    if x:", 9, ':'),
            ("    if x:\n        ".into(), 18)
        );
        assert_eq!(new_line("  é", 3, ':'), ("  é\n  ".into(), 6));
        assert_eq!(
            new_line("  if (x) {", 10, '{'),
            ("  if (x) {\n      ".into(), 17)
        );
    }
}
