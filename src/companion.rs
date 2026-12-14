//! Your AI Companion, the engine: which AI answers (a local model through Ollama, Claude through
//! Claude Code's headless mode `claude -p`, or OpenCode's `opencode run`), asking it on worker
//! threads, reading what it streams back, and the context a local model is given. What the AI
//! may do is the user's `Access` (read only by default; a local model only ever reads); nothing
//! here writes to the user's notes itself. Logins and keys stay with Claude Code / OpenCode;
//! Notefy stores none. No UI.

use crate::{
    config::{config_file, write_config},
    vault::{find_pdfs, is_md, vault_files},
};
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, channel},
    },
    thread,
    time::{Duration, SystemTime},
};

/// What the AI may do (Claude Code and OpenCode; a local model has no tools, it only reads).
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub(crate) enum Access {
    /// Reads the vault, changes nothing.
    #[default]
    Read,
    /// Also creates and edits notes in the vault; no commands, nothing outside it.
    Edit,
    /// Edits notes; commands and anything outside the vault wait for the user's Allow.
    Ask,
    /// Anything, without asking.
    Yolo,
}

impl Access {
    pub(crate) const ALL: [Access; 4] = [Access::Read, Access::Edit, Access::Ask, Access::Yolo];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Access::Read => "Read only",
            Access::Edit => "Edit notes",
            Access::Ask => "Ask first",
            Access::Yolo => "YOLO",
        }
    }

    pub(crate) fn about(self) -> &'static str {
        match self {
            Access::Read => "Reads your vault, changes nothing",
            Access::Edit => "Reads, changes and moves notes in your vault, runs no other commands",
            Access::Ask => "Changes notes, asks before commands or files outside the vault",
            Access::Yolo => "Does anything without asking, commands included",
        }
    }

    fn key(self) -> &'static str {
        match self {
            Access::Read => "read",
            Access::Edit => "edit",
            Access::Ask => "ask",
            Access::Yolo => "yolo",
        }
    }

    fn from_key(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.key() == s)
    }

    /// Told to the AI: what it may do.
    fn rules(self) -> &'static str {
        match self {
            Access::Read => {
                "You can only read: never create, change or delete files, and run no \
                commands."
            }
            Access::Edit => {
                "When the user asks, you may create and edit notes (`.md` files) in \
                the vault, make folders (`mkdir -p`) and move or rename files and folders (`mv`) \
                inside it, never onto a file that exists; never delete files, never touch anything \
                outside the vault, and run no other commands. If a command is refused, say that \
                this can't be done here. Say what you changed, naming each note as a [[wikilink]]."
            }
            Access::Ask => {
                "When the user asks, you may create and edit notes in the vault, make \
                folders (`mkdir -p`) and move files and folders (`mv`, never onto a file that \
                exists) inside it. \
                Commands and anything outside the vault wait for the user's approval, which \
                Notefy asks for; when one is refused, don't try another way around it. Say what \
                you changed, naming each note as a [[wikilink]]."
            }
            Access::Yolo => {
                "When the user asks, you may create, edit and delete files and run \
                commands, without asking. Make the smallest change that does it, and say what \
                you changed, naming each note as a [[wikilink]]."
            }
        }
    }
}

/// Who answers.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Provider {
    /// A model on this computer, served by Ollama.
    Local,
    /// Claude, through the user's own Claude Code (`claude -p`).
    Claude,
    /// OpenCode (`opencode run`), with whatever model the user set up there.
    OpenCode,
}

impl Provider {
    pub(crate) const ALL: [Provider; 3] = [Provider::Local, Provider::Claude, Provider::OpenCode];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Provider::Local => "Local model (Ollama)",
            Provider::Claude => "Claude (Claude Code)",
            Provider::OpenCode => "OpenCode",
        }
    }

    /// Its name in the settings file.
    /// A line under its name in the menu.
    pub(crate) fn about(self) -> &'static str {
        match self {
            Provider::Local => "A model on this computer, through Ollama",
            Provider::Claude => "Your Claude Code sign-in",
            Provider::OpenCode => "The models your OpenCode is set up with",
        }
    }

    pub(crate) fn key(self) -> &'static str {
        match self {
            Provider::Local => "local",
            Provider::Claude => "claude",
            Provider::OpenCode => "opencode",
        }
    }

    pub(crate) fn from_key(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.key() == s)
    }

    /// What to install when it isn't there.
    pub(crate) fn missing(self) -> &'static str {
        match self {
            Provider::Local => {
                "Ollama isn't running. Install it from ollama.com, then run `ollama pull llama3.2`"
            }
            Provider::Claude => {
                "Claude Code isn't installed. Install it, then run `claude` once to sign in"
            }
            Provider::OpenCode => {
                "OpenCode isn't installed. Install it, then run `opencode auth login` once"
            }
        }
    }
}

/// The user's choice, kept in `$XDG_CONFIG_HOME/notefy/companion` (`provider = claude` lines).
#[derive(Clone, PartialEq, Debug)]
pub(crate) struct Settings {
    pub(crate) provider: Provider,
    /// Model name, one of `Found::models` (empty = not known yet: the provider's default).
    pub(crate) model: String,
    pub(crate) access: Access,
    /// Temporary chats: those unused for this many hours are deleted (`None` = chats are kept),
    /// unless kept (`Keep`).
    pub(crate) auto_delete: Option<u32>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            provider: Provider::Claude,
            model: String::new(),
            access: Access::Read,
            auto_delete: Some(30 * 24),
        }
    }
}

impl Settings {
    pub(crate) fn load() -> Self {
        Self::parse(&fs::read_to_string(config_file("companion")).unwrap_or_default())
    }

    fn parse(text: &str) -> Self {
        let mut s = Self::default();
        for line in text.lines() {
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            match k.trim() {
                "provider" => s.provider = Provider::from_key(v.trim()).unwrap_or(s.provider),
                "model" => s.model = v.trim().to_string(),
                "access" => s.access = Access::from_key(v.trim()).unwrap_or(s.access),
                "auto_delete" => s.auto_delete = parse_hours(v.trim()),
                _ => {}
            }
        }
        s
    }

    fn format(&self) -> String {
        format!(
            "provider = {}\nmodel = {}\naccess = {}\nauto_delete = {}\n",
            self.provider.key(),
            self.model,
            self.access.key(),
            self.auto_delete.map_or("off".into(), |h| format!("{h}h"))
        )
    }

    pub(crate) fn save(&self) {
        write_config(config_file("companion"), &self.format());
    }
}

/// `12h` = 12, `30d` or `30` = 720 hours; anything else (`off`, 0) is `None`.
fn parse_hours(v: &str) -> Option<u32> {
    let (n, per) = match v.strip_suffix('h') {
        Some(n) => (n, 1),
        None => (v.strip_suffix('d').unwrap_or(v), 24),
    };
    n.trim()
        .parse::<u32>()
        .ok()
        .map(|n| n.saturating_mul(per))
        .filter(|h| *h > 0)
}

/// Which providers this computer has.
#[derive(Clone, Debug)]
pub(crate) struct Found {
    pub(crate) claude: bool,
    pub(crate) opencode: bool,
    /// What `opencode models` lists (`provider/model`).
    pub(crate) opencode_models: Vec<String>,
    /// Ollama's models (`Err` = not running).
    pub(crate) local: Result<Vec<String>, String>,
}

impl Found {
    pub(crate) fn has(&self, p: Provider) -> bool {
        match p {
            Provider::Local => self.local.as_ref().is_ok_and(|m| !m.is_empty()),
            Provider::Claude => self.claude,
            Provider::OpenCode => self.opencode,
        }
    }

    /// The models `p` offers; the first is used when none is chosen.
    pub(crate) fn models(&self, p: Provider) -> Vec<String> {
        match p {
            Provider::Local => self.local.clone().unwrap_or_default(),
            Provider::Claude => CLAUDE_MODELS.map(String::from).to_vec(),
            Provider::OpenCode => self.opencode_models.clone(),
        }
    }
}

/// How a model is shown: its name, where it comes from (OpenCode's provider), and a line about
/// it when known.
pub(crate) fn model_info(p: Provider, id: &str) -> (String, String, Option<&'static str>) {
    let about = match id {
        "fable" => Some("For your toughest challenges"),
        "opus" => Some("For complex work and everyday tasks"),
        "sonnet" => Some("Most efficient for simpler tasks"),
        "haiku" => Some("Fastest for quick answers"),
        _ => None,
    };
    match p {
        Provider::Claude => {
            let mut n = id.to_string();
            if let Some(f) = n.get_mut(..1) {
                f.make_ascii_uppercase();
            }
            (n, String::new(), about)
        }
        Provider::OpenCode => match id.split_once('/') {
            Some((from, name)) => (name.to_string(), from.to_string(), None),
            None => (id.to_string(), String::new(), None),
        },
        Provider::Local => (id.to_string(), String::new(), None),
    }
}

/// "Good morning" / "afternoon" / "evening" by the local hour (from `date`, std has no time
/// zones); "Hello" where there is no `date` (Windows).
pub(crate) fn greeting() -> String {
    let hour = Command::new("date")
        .arg("+%H")
        .stderr(Stdio::null())
        .output()
        .ok()
        .and_then(|o| {
            String::from_utf8_lossy(&o.stdout)
                .trim()
                .parse::<u32>()
                .ok()
        });
    match hour {
        Some(5..=11) => "Good morning",
        Some(12..=17) => "Good afternoon",
        Some(_) => "Good evening",
        None => "Hello",
    }
    .into()
}

/// Claude Code's aliases, each the latest model of its family.
const CLAUDE_MODELS: [&str; 4] = ["sonnet", "opus", "fable", "haiku"];

/// `opencode models`' output: one `provider/model` per line.
pub(crate) fn parse_opencode_models(out: &str) -> Vec<String> {
    out.lines()
        .map(str::trim)
        .filter(|l| l.contains('/') && !l.contains(' '))
        .map(String::from)
        .collect()
}

/// Look for the providers on a thread (Ollama's answer can take a second).
pub(crate) fn detect(wake: impl Fn() + Send + 'static) -> Receiver<Found> {
    let (tx, rx) = channel();
    thread::spawn(move || {
        let works = |name: &str| {
            command(name)
                .arg("--version")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|s| s.success())
        };
        let opencode = works("opencode");
        let opencode_models = if opencode {
            command("opencode")
                .arg("models")
                .stdin(Stdio::null())
                .stderr(Stdio::null())
                .output()
                .map(|o| parse_opencode_models(&String::from_utf8_lossy(&o.stdout)))
                .unwrap_or_default()
        } else {
            vec![]
        };
        let found = Found {
            claude: works("claude"),
            opencode,
            opencode_models,
            local: ollama_models(),
        };
        let _ = tx.send(found);
        wake();
    });
    rx
}

/// `name` as a command; on Windows npm installs it as `name.cmd`, which isn't found without
/// its extension.
fn command(name: &str) -> Command {
    let found = |n: &str| {
        Command::new(n)
            .arg("--version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .stdin(Stdio::null())
            .status()
            .is_ok()
    };
    let name = if cfg!(windows) && !found(name) {
        format!("{name}.cmd")
    } else {
        name.to_string()
    };
    #[allow(unused_mut)]
    let mut c = Command::new(name);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut c, 0x0800_0000); // CREATE_NO_WINDOW
    c
}

/// What the AI is doing, as it streams in.
#[derive(Debug, PartialEq)]
pub(crate) enum Event {
    /// More of the answer.
    Text(String),
    /// A new paragraph of the answer starts (after it looked at files).
    Break,
    /// It looked at the vault: "Read Physics/Newton.md".
    Activity(String),
    /// The conversation's id, to ask follow-ups in the same one.
    Session(String),
    /// Claude Code asks to use a tool (Ask mode): answered by `Running::answer` with `input`.
    Permission {
        id: String,
        tool: String,
        detail: String,
        input: Value,
    },
    /// Finished; the whole answer when the stream had no pieces of it.
    Done(Option<String>),
    Failed(String),
}

/// Told to the AI before the user's question; `{rules}` is what it may do (`Access::rules`).
const SYSTEM: &str = "You are the AI companion inside Notefy, a Markdown notes app. \
The current folder is the user's notes vault: notes are `.md` files in folders (spaces) they \
made, `[[Name]]` links one note to another, drawings are `.canvas` JSON files (mostly in \
`Canvas/`, text in their `text` fields), PDFs and other sources they added are mostly in \
`Source/`, code blocks are stored in `codes/`, and the to-do list is `.notefy/tasks.md`. The \
text of every PDF is kept in `.notefy/companion/pdf-text/<path of the PDF>.txt`, so search and \
read those, or the PDF itself. Everything else in `.notefy/` is Notefy's own data (indexes, \
caches, settings), not the user's content: never list, search, read or change it, and don't mention it. \
{rules} Answer in Markdown, briefly, from the user's own notes and sources where they \
cover the question, and name each note you used as a [[wikilink]] (its path without `.md`). \
When the vault doesn't cover it, say so, then answer from what you know.";

/// The instructions for an AI with `access`.
pub(crate) fn system(access: Access) -> String {
    SYSTEM.replace("{rules}", access.rules())
}

/// One question to ask.
pub(crate) struct Ask {
    pub(crate) provider: Provider,
    pub(crate) model: String,
    pub(crate) vault: PathBuf,
    pub(crate) question: String,
    /// The note open in Notefy, relative to the vault.
    pub(crate) open_note: Option<String>,
    /// PDFs open beside the note, relative to the vault.
    pub(crate) open_pdfs: Vec<String>,
    /// Files the user tagged with `@path` in the question, relative to the vault.
    pub(crate) tagged: Vec<String>,
    pub(crate) access: Access,
    /// Earlier questions and answers of this chat (a local model has no memory of them).
    pub(crate) history: Vec<(String, String)>,
    /// The Claude Code / OpenCode conversation to continue.
    pub(crate) session: Option<String>,
}

/// A question being answered; dropping it stops the AI.
pub(crate) struct Running {
    pub(crate) rx: Receiver<Event>,
    child: Arc<Mutex<Option<Child>>>,
    /// Claude Code's input, open while it runs: permission answers go there.
    input: Arc<Mutex<Option<ChildStdin>>>,
    stop: Arc<AtomicBool>,
}

impl Running {
    /// Answer Claude Code's permission request `id` (`Event::Permission`).
    pub(crate) fn answer(&self, id: &str, allow: bool, input: &Value) {
        let why = "The user said no.";
        respond(&self.input, id, allow.then_some(input), why);
    }

    pub(crate) fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Ok(mut c) = self.child.lock()
            && let Some(c) = c.as_mut()
        {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

#[cfg(test)]
impl Running {
    /// A question whose events come from `rx` (UI tests).
    pub(crate) fn from_events(rx: Receiver<Event>) -> Self {
        Self {
            rx,
            child: Arc::default(),
            input: Arc::default(),
            stop: Arc::default(),
        }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Ask `a` on a worker thread; `wake` is called after each event (repaint).
pub(crate) fn ask(a: Ask, wake: impl Fn() + Send + Sync + 'static) -> Running {
    let (tx, rx) = channel();
    let child = Arc::new(Mutex::new(None));
    let input = Arc::new(Mutex::new(None));
    let stop = Arc::new(AtomicBool::new(false));
    let running = Running {
        rx,
        child: child.clone(),
        input: input.clone(),
        stop: stop.clone(),
    };
    let wake = Arc::new(wake);
    let send = {
        let wake = wake.clone();
        move |e: Event| {
            let ok = tx.send(e).is_ok();
            wake();
            ok
        }
    };
    let work = move || {
        let result = match a.provider {
            Provider::Local => ask_ollama(&a, &send, &stop),
            Provider::Claude | Provider::OpenCode => ask_agent(&a, &send, &child, &input),
        };
        if stop.load(Ordering::Relaxed) {
            send(Event::Failed("Stopped".into()));
        } else if let Err(why) = result {
            send(Event::Failed(why));
        }
    };
    // reading PDFs: a deeply nested file must not overflow the stack (see `pdf::open`)
    if thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(work)
        .is_err()
    {
        eprintln!("notefy: no thread for the AI companion");
    }
    running
}

/// The question as sent: which note is open, and the instructions for an agent that can't take
/// them separately.
fn prompt(a: &Ask, with_system: bool) -> String {
    let mut p = String::new();
    if with_system {
        p.push_str(&system(a.access));
        p.push_str(&format!(
            "\n\nThe vault is the folder `{}`, not the current folder: pass it as `path` to glob \
             and grep, and read files by their full path in it.\n\n",
            a.vault.display()
        ));
    }
    // a follow-up continues the conversation, whose rules may be another mode's
    if a.session.is_some() && a.provider != Provider::Local {
        p.push_str(&format!(
            "(Notefy's mode is now: {} Earlier rules no longer apply.)\n\n",
            a.access.rules()
        ));
    }
    if a.provider == Provider::OpenCode && matches!(a.access, Access::Edit | Access::Ask) {
        p.push_str(&format!("({OPENCODE_FILE_OPS})\n\n"));
    }
    if let Some(n) = &a.open_note {
        p.push_str(&format!("(The note open in Notefy is `{n}`.)\n\n"));
    }
    if !a.open_pdfs.is_empty() {
        let names: Vec<String> = a.open_pdfs.iter().map(|n| format!("`{n}`")).collect();
        p.push_str(&format!(
            "(Open beside it: {}. \"This PDF\" means one of these.)\n\n",
            names.join(", ")
        ));
    }
    if !a.tagged.is_empty() {
        let names: Vec<String> = a.tagged.iter().map(|n| format!("`{n}`")).collect();
        p.push_str(&format!(
            "(Tagged with @, read these first: {}.)\n\n",
            names.join(", ")
        ));
    }
    p.push_str(&a.question);
    p
}

/// The `@query` being typed right before byte `at`: where its `@` is. The `@` starts the text
/// or follows a space, and the query has no spaces (it is a search, the pick fills in the path).
pub(crate) fn mention_query(text: &str, at: usize) -> Option<usize> {
    let before = text.get(..at)?;
    let i = before.rfind('@')?;
    let starts = before[..i]
        .chars()
        .next_back()
        .is_none_or(char::is_whitespace);
    (starts && !before[i + 1..].contains(char::is_whitespace)).then_some(i)
}

/// The vault's files tagged in `question` as `@<path relative to the vault>`.
pub(crate) fn tagged_files(vault: &Path, question: &str) -> Vec<String> {
    if !question.contains('@') {
        return vec![];
    }
    let mut out: Vec<String> = crate::vault::vault_files(vault)
        .iter()
        .filter_map(|f| f.strip_prefix(vault).ok())
        .map(|f| f.to_string_lossy().into_owned())
        .filter(|rel| question.contains(&format!("@{rel}")))
        .collect();
    out.sort();
    out
}

/// Flags for `claude -p`: streamed JSON, only the read-only tools (Read, Glob, Grep), nothing
/// else allowed (`dontAsk` turns every other request into a no), and no settings, hooks or MCP
/// servers from the vault folder itself.
pub(crate) fn claude_args(model: &str, session: Option<&str>, access: Access) -> Vec<String> {
    let mut args: Vec<String> = [
        "-p",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--verbose",
        "--include-partial-messages",
        "--disallowedTools",
        "mcp__*",
        "--setting-sources",
        "user",
        "--strict-mcp-config",
    ]
    .map(String::from)
    .to_vec();
    // never `acceptEdits` where there is Bash: it approves `rm` in the working folder (the vault).
    // Edits, `mkdir` and `mv` are allowed by rule instead, which keeps them in the vault.
    let mode: &[&str] = match access {
        Access::Read => &[
            "--tools",
            "Read,Glob,Grep",
            "--allowedTools",
            "Read(./**)",
            "--permission-mode",
            "dontAsk",
        ],
        // Claude Code holds `mkdir`/`mv` rules to the working folder; `-n` never matches a rule
        Access::Edit => &[
            "--tools",
            "Read,Glob,Grep,Edit,Write,Bash",
            "--allowedTools",
            "Read(./**),Edit(./**),Bash(mkdir:*),Bash(mv:*)",
            "--permission-mode",
            "dontAsk",
        ],
        // the rest asks Notefy: `control_request`s on stdout, answered on stdin
        Access::Ask => &[
            "--permission-mode",
            "manual",
            "--allowedTools",
            "Edit(./**),Bash(mkdir:*),Bash(mv:*)",
            "--permission-prompt-tool",
            "stdio",
        ],
        Access::Yolo => &["--permission-mode", "bypassPermissions"],
    };
    args.extend(mode.iter().map(|m| m.to_string()));
    args.extend(["--append-system-prompt".into(), system(access)]);
    if !model.is_empty() {
        args.extend(["--model".into(), model.into()]);
    }
    if let Some(s) = session {
        args.extend(["--resume".into(), s.into()]);
    }
    args
}

/// OpenCode's permissions for the companion (its `OPENCODE_CONFIG_CONTENT`): reading and
/// searching only, everything else refused.
/// OpenCode's settings for the companion: its own agent, `notefy`, that may only read, search
/// and list, and only inside the vault (a `.env` file excepted). The agent's rules come after
/// the user's own OpenCode settings, so those can't widen it.
pub(crate) fn opencode_config(vault: &Path, access: Access) -> String {
    let v = vault.to_string_lossy();
    let mut inside = serde_json::Map::new();
    inside.insert("*".into(), "deny".into());
    // OpenCode may write Windows paths with either slash
    for p in [v.to_string(), v.replace('\\', "/")] {
        inside.insert(p.clone(), "allow".into());
        inside.insert(
            format!("{}/*", p.trim_end_matches(['/', '\\'])),
            "allow".into(),
        );
    }
    let edit = if access == Access::Read {
        "deny"
    } else {
        "allow"
    };
    // `opencode run` can't ask, and a command's paths aren't held to the vault (`cat ~/.ssh/…`):
    // no commands but in YOLO. shortcut: no Allow card for OpenCode, upgrade via `opencode acp`
    let fetch = if access == Access::Ask { "ask" } else { "deny" };
    let permission = if access == Access::Yolo {
        json!({"*": "allow", "external_directory": {"*": "allow"}})
    } else {
        json!({
            "*": "deny",
            "read": {"*": "allow", "*.env": "deny", "*.env.*": "deny"},
            "glob": "allow",
            "grep": "allow",
            "list": "allow",
            "edit": edit,
            "write": edit,
            "patch": edit,
            "bash": "deny",
            "webfetch": fetch,
            "websearch": fetch,
            "codesearch": "deny",
            "task": "deny",
            "todowrite": "deny",
            "skill": "deny",
            "external_directory": inside,
        })
    };
    json!({
        "permission": permission,
        "agent": {"notefy": {
            "description": format!("Notefy's AI companion: {}", access.about()),
            "mode": "primary",
            "permission": permission,
        }},
    })
    .to_string()
}

/// The empty folder OpenCode runs in. Not the vault: OpenCode loads plugins (code) and settings
/// from a `.opencode` folder or `opencode.json` where it runs, and a vault may come from anyone.
pub(crate) fn opencode_dir() -> PathBuf {
    crate::config::config_file("companion-run")
}

/// Flags for `opencode run` (the question goes in on stdin). Without `--auto` it also refuses
/// whatever would need an approval.
pub(crate) fn opencode_args(model: &str, session: Option<&str>, access: Access) -> Vec<String> {
    let mut args = vec![
        "run".to_string(),
        "--format".into(),
        "json".into(),
        // a private server: the shared background one wouldn't get our read-only config (env)
        "--standalone".into(),
        "--agent".into(),
        "notefy".into(),
    ];
    if access == Access::Yolo {
        args.push("--auto".into());
    }
    if !model.is_empty() {
        args.extend(["--model".into(), model.into()]);
    }
    if let Some(s) = session {
        args.extend(["--session".into(), s.into()]);
    }
    args
}

/// Claude Code or OpenCode, as a child process in the vault.
fn ask_agent(
    a: &Ask,
    send: &impl Fn(Event) -> bool,
    slot: &Arc<Mutex<Option<Child>>>,
    input: &Arc<Mutex<Option<ChildStdin>>>,
) -> Result<(), String> {
    let claude = a.provider == Provider::Claude;
    let (name, args) = match a.provider {
        Provider::Claude => (
            "claude",
            claude_args(&a.model, a.session.as_deref(), a.access),
        ),
        _ => (
            "opencode",
            opencode_args(&a.model, a.session.as_deref(), a.access),
        ),
    };
    update_pdf_texts(&a.vault, |n| {
        send(Event::Activity(format!("Reading {n} new PDFs")));
    });
    let mut cmd = command(name);
    let dir = match a.provider {
        Provider::OpenCode => {
            let d = opencode_dir();
            std::fs::create_dir_all(&d).map_err(|e| format!("Can't make {}: {e}", d.display()))?;
            d
        }
        _ => a.vault.clone(),
    };
    cmd.args(&args)
        .current_dir(&dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if a.provider == Provider::OpenCode {
        cmd.env(
            "OPENCODE_CONFIG_CONTENT",
            opencode_config(&a.vault, a.access),
        )
        .env("OPENCODE_DISABLE_PROJECT_CONFIG", "1");
    }
    let mut child = cmd.spawn().map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => a.provider.missing().to_string(),
        _ => format!("Can't start {name}: {e}"),
    })?;
    let mut stdin = child.stdin.take();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    *slot.lock().map_err(|_| "stopped")? = Some(child);

    // OpenCode can't be given instructions apart from the message, so its first one carries them
    let with_system = a.provider == Provider::OpenCode && a.session.is_none();
    if let Some(mut s) = stdin.take() {
        if claude {
            // one message as stream-json; the input stays open for permission answers
            let msg = json!({"type": "user", "message":
                {"role": "user", "content": prompt(a, with_system)}});
            let _ = writeln!(s, "{msg}").and_then(|_| s.flush());
            *input.lock().map_err(|_| "stopped")? = Some(s);
        } else {
            let _ = s.write_all(prompt(a, with_system).as_bytes());
        } // closed here, so it starts
    }
    let errors = thread::spawn(move || {
        let mut s = String::new();
        if let Some(mut e) = stderr {
            let _ = e.read_to_string(&mut s);
        }
        s
    });
    let (mut finished, mut failed) = (false, false);
    if let Some(out) = stdout {
        for line in BufReader::new(out).lines() {
            let Ok(line) = line else { break };
            let events = match a.provider {
                Provider::Claude => parse_claude(&line, &a.vault),
                _ => parse_opencode(&line, &a.vault),
            };
            for e in events {
                // files outside the vault are refused here, never asked about
                if let Event::Permission {
                    id, tool, input: i, ..
                } = &e
                    && tool != "Bash"
                    && outside_vault(tool, i, &a.vault)
                {
                    respond(input, id, None, "Only files inside the vault are allowed.");
                    let mut what = activity(tool, i, &a.vault);
                    what.push_str(" (refused)");
                    if !send(Event::Activity(what)) {
                        return Ok(());
                    }
                    continue;
                }
                finished |= matches!(e, Event::Done(_));
                failed |= matches!(e, Event::Failed(_));
                if finished || failed {
                    // its input closed: Claude Code ends once it has answered
                    input.lock().map_err(|_| "stopped")?.take();
                }
                if !send(e) {
                    return Ok(());
                }
            }
        }
    }
    let status = slot
        .lock()
        .ok()
        .and_then(|mut c| c.as_mut().and_then(|c| c.wait().ok()));
    let errors = errors.join().unwrap_or_default();
    if failed || finished {
        return Ok(());
    }
    match status {
        Some(s) if s.success() => {
            send(Event::Done(None));
            Ok(())
        }
        _ => Err(last_lines(&errors).unwrap_or_else(|| format!("{name} stopped with an error"))),
    }
}

/// Answer Claude Code's permission request `id`: allow with `input`, or deny saying `why`.
fn respond(stdin: &Mutex<Option<ChildStdin>>, id: &str, allow: Option<&Value>, why: &str) {
    let response = match allow {
        Some(input) => json!({"behavior": "allow", "updatedInput": input}),
        None => json!({"behavior": "deny", "message": why}),
    };
    let line = json!({"type": "control_response", "response":
        {"subtype": "success", "request_id": id, "response": response}});
    if let Ok(mut i) = stdin.lock()
        && let Some(i) = i.as_mut()
    {
        let _ = writeln!(i, "{line}").and_then(|_| i.flush());
    }
}

/// Does this file tool call reach outside the vault? Paths are judged as written (`..`
/// resolved), relative ones from the vault, where Claude Code runs.
fn outside_vault(tool: &str, input: &Value, vault: &Path) -> bool {
    let mut keys = vec!["file_path", "filePath", "path", "notebook_path"];
    if tool == "Glob" {
        keys.push("pattern");
    }
    let norm = |p: &Path| -> PathBuf {
        let mut out = PathBuf::new();
        for c in p.components() {
            match c {
                std::path::Component::ParentDir => {
                    out.pop();
                }
                std::path::Component::CurDir => {}
                c => out.push(c),
            }
        }
        out
    };
    let vault = norm(vault);
    keys.iter()
        .filter_map(|k| input.get(*k).and_then(Value::as_str))
        .filter(|p| !p.is_empty())
        .any(|p| {
            let p = p.strip_prefix('~').map_or(PathBuf::from(p), |rest| {
                crate::config::home().join(rest.trim_start_matches(['/', '\\']))
            });
            !norm(&vault.join(p)).starts_with(&vault)
        })
}

/// OpenCode can't be kept to the vault when it runs commands, so instead of `mkdir` and `mv` it
/// writes these lines and Notefy shows each as a card the user approves (`take_file_ops`).
const OPENCODE_FILE_OPS: &str = "Commands don't run here. To make a folder or to move a file or \
folder, put each on its own line in your answer, paths relative to the vault, and Notefy asks \
the user to approve it:\n`notefy-folder: <new folder>`\n`notefy-move: <file or folder> -> \
<folder it goes into, `.` for the vault itself>`\nThey happen only after you have answered, so \
don't check for them; say what you asked for.";

/// A folder or move the AI asked for (OpenCode), done by Notefy once the user approves.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum FileOp {
    /// Make this folder (and the ones above it).
    Folder(String),
    /// Move `.0` into the folder `.1` (`.` = the vault).
    Move(String, String),
}

/// Take the `notefy-folder:` / `notefy-move:` lines out of an answer.
pub(crate) fn take_file_ops(answer: &mut String) -> Vec<FileOp> {
    let mut ops = vec![];
    let mut kept = vec![];
    for line in answer.lines() {
        let l = line.trim().trim_matches('`').trim();
        let op = if let Some(p) = l.strip_prefix("notefy-folder:") {
            Some(FileOp::Folder(p.trim().into()))
        } else {
            l.strip_prefix("notefy-move:")
                .and_then(|m| m.split_once("->"))
                .map(|(a, b)| FileOp::Move(a.trim().into(), b.trim().into()))
        };
        match op {
            Some(op) => ops.push(op),
            None => kept.push(line),
        }
    }
    if !ops.is_empty() {
        *answer = kept.join("\n");
    }
    ops
}

/// `rel` in the vault, or `None` if it would leave it, or touch a hidden file or folder
/// (`.notefy`, `.git`). `.` is the vault itself. Judged by the words only: `vault_holds`
/// checks where it really is.
pub(crate) fn in_vault(vault: &Path, rel: &str) -> Option<PathBuf> {
    let rel = rel
        .trim()
        .trim_matches(['"', '\''])
        .trim_end_matches(['/', '\\']);
    if rel == "." || rel.is_empty() {
        return Some(vault.to_path_buf());
    }
    let p = Path::new(rel);
    let plain = p.components().all(|c| match c {
        std::path::Component::Normal(n) => !n.to_string_lossy().starts_with('.'),
        _ => false,
    });
    plain.then(|| vault.join(p))
}

/// Where this vault's chats are kept: one JSON file each, named by when it started (ms).
fn chats_dir(vault: &Path) -> PathBuf {
    vault.join(".notefy/companion/chats")
}

/// How long a chat, or the chats of a session, are kept after they were last used.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Keep {
    Forever,
    Hours(u32),
}

impl Keep {
    /// `"forever"`, `"<hours>h"` (a bare number is days), or `null` (= the default).
    fn to_json(k: Option<Keep>) -> Value {
        match k {
            None => Value::Null,
            Some(Keep::Forever) => "forever".into(),
            Some(Keep::Hours(h)) => format!("{h}h").into(),
        }
    }

    fn from_json(v: &Value) -> Option<Keep> {
        if v == "forever" {
            return Some(Keep::Forever);
        }
        let text = v.as_u64().map(|d| d.to_string());
        parse_hours(v.as_str().or(text.as_deref())?).map(Keep::Hours)
    }
}

/// A kept chat, as the history lists it.
#[derive(Clone, Debug)]
pub(crate) struct ChatInfo {
    pub(crate) id: String,
    pub(crate) title: String,
    /// The session (the user's group of chats) it is in.
    pub(crate) group: Option<String>,
    /// Its own keep, over its session's and the default.
    pub(crate) keep: Option<Keep>,
    /// When it was last used (its file's time).
    pub(crate) used: std::time::SystemTime,
}

/// Keep chat `id`: `{"title", "provider", "session", "turns"}`, with the `keep` and `group` the
/// user gave it (`set_chat`).
pub(crate) fn save_chat(vault: &Path, id: &str, chat: &Value) -> std::io::Result<()> {
    let dir = chats_dir(vault);
    fs::create_dir_all(&dir)?;
    let mut chat = chat.clone();
    if let Some(old) = load_chat(vault, id) {
        for k in ["keep", "group"] {
            chat[k] = old[k].clone();
        }
    }
    fs::write(dir.join(format!("{id}.json")), chat.to_string())
}

/// Chat `id` of this vault, as `save_chat` kept it.
pub(crate) fn load_chat(vault: &Path, id: &str) -> Option<Value> {
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let text = fs::read_to_string(chats_dir(vault).join(format!("{id}.json"))).ok()?;
    serde_json::from_str(&text).ok()
}

/// Set how long chat `id` is kept (`None` = like its session) or its session (`None` = none).
pub(crate) fn set_chat(
    vault: &Path,
    id: &str,
    keep: Option<Option<Keep>>,
    group: Option<Option<&str>>,
) -> std::io::Result<()> {
    let mut chat = load_chat(vault, id).ok_or(std::io::ErrorKind::NotFound)?;
    if let Some(k) = keep {
        chat["keep"] = Keep::to_json(k);
    }
    if let Some(g) = group {
        chat["group"] = g.map_or(Value::Null, Value::from);
    }
    fs::write(
        chats_dir(vault).join(format!("{id}.json")),
        chat.to_string(),
    )
}

pub(crate) fn delete_chat(vault: &Path, id: &str) -> std::io::Result<()> {
    if load_chat(vault, id).is_none() {
        return Err(std::io::ErrorKind::NotFound.into());
    }
    fs::remove_file(chats_dir(vault).join(format!("{id}.json")))
}

/// The user's sessions (named groups of chats), in order, with how long each keeps its chats
/// (`None` = like chats outside one).
pub(crate) fn load_sessions(vault: &Path) -> Vec<(String, Option<Keep>)> {
    let path = vault.join(".notefy/companion/sessions.json");
    let v: Value = fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| Some((s["name"].as_str()?.to_string(), Keep::from_json(&s["keep"]))))
        .collect()
}

pub(crate) fn save_sessions(
    vault: &Path,
    sessions: &[(String, Option<Keep>)],
) -> std::io::Result<()> {
    let v: Vec<Value> = sessions
        .iter()
        .map(|(n, k)| json!({"name": n, "keep": Keep::to_json(*k)}))
        .collect();
    let dir = vault.join(".notefy/companion");
    fs::create_dir_all(&dir)?;
    fs::write(dir.join("sessions.json"), Value::from(v).to_string())
}

/// Is a chat unused for `age_hours` past its time? Its own keep counts, else its session's, else
/// the default hours (`None` = temporary chats are off).
pub(crate) fn expired(
    own: Option<Keep>,
    session: Option<Keep>,
    default: Option<u32>,
    age_hours: u64,
) -> bool {
    match own.or(session).or(default.map(Keep::Hours)) {
        Some(Keep::Hours(h)) => age_hours >= h as u64,
        _ => false,
    }
}

/// This vault's chats, last used first. Those past their time (`expired`, `default` hours)
/// are deleted first.
pub(crate) fn list_chats(vault: &Path, default: Option<u32>) -> Vec<ChatInfo> {
    let sessions = load_sessions(vault);
    let now = std::time::SystemTime::now();
    let mut out: Vec<ChatInfo> = fs::read_dir(chats_dir(vault))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let id = name.strip_suffix(".json")?;
            let chat = load_chat(vault, id)?;
            let used = e.metadata().and_then(|m| m.modified()).unwrap_or(now);
            let info = ChatInfo {
                id: id.to_string(),
                title: chat["title"].as_str()?.to_string(),
                group: chat["group"].as_str().map(Into::into),
                keep: Keep::from_json(&chat["keep"]),
                used,
            };
            let of_session = sessions
                .iter()
                .find(|s| Some(&s.0) == info.group.as_ref())
                .and_then(|s| s.1);
            let age = now.duration_since(used).map_or(0, |d| d.as_secs() / 3600);
            if expired(info.keep, of_session, default, age) {
                let _ = fs::remove_file(e.path());
                return None;
            }
            Some(info)
        })
        .collect();
    out.sort_by_key(|c| std::cmp::Reverse(c.used));
    out
}

/// Is `p` really in the vault, symlinks followed? (It must exist.)
pub(crate) fn vault_holds(vault: &Path, p: &Path) -> bool {
    match (vault.canonicalize(), p.canonicalize()) {
        (Ok(v), Ok(p)) => p.starts_with(v),
        _ => false,
    }
}

/// The end of an error output, for the chat.
fn last_lines(s: &str) -> Option<String> {
    let lines: Vec<&str> = s.lines().filter(|l| !l.trim().is_empty()).collect();
    let tail = lines[lines.len().saturating_sub(3)..].join("\n");
    (!tail.is_empty()).then_some(tail)
}

/// `path` relative to the vault, for the activity lines.
fn short(path: &str, vault: &Path) -> String {
    let p = Path::new(path);
    p.strip_prefix(vault)
        .unwrap_or(p)
        .to_string_lossy()
        .into_owned()
}

/// What a tool call did, in words: "Read Physics/Newton.md".
fn activity(tool: &str, input: &Value, vault: &Path) -> String {
    let field = |names: &[&str]| {
        names
            .iter()
            .find_map(|n| input.get(*n).and_then(Value::as_str))
            .unwrap_or("")
            .to_string()
    };
    match tool.to_lowercase().as_str() {
        "read" => format!("Read {}", short(&field(&["file_path", "filePath"]), vault)),
        "glob" | "list" => {
            let what = field(&["pattern", "path"]);
            if what.is_empty() {
                "Looked through the folders".into()
            } else {
                format!("Looked for {}", short(&what, vault))
            }
        }
        "grep" => format!("Searched for \"{}\"", field(&["pattern"])),
        "edit" | "write" | "multiedit" | "patch" => {
            format!(
                "Changed {}",
                short(&field(&["file_path", "filePath"]), vault)
            )
        }
        "bash" | "shell" => format!("Ran `{}`", field(&["command"])),
        other => format!("Used {other}"),
    }
}

/// One line of `claude -p --output-format stream-json --include-partial-messages`.
pub(crate) fn parse_claude(line: &str, vault: &Path) -> Vec<Event> {
    let Ok(v) = serde_json::from_str::<Value>(line) else {
        return vec![];
    };
    let s = |v: &Value| v.as_str().unwrap_or("").to_string();
    match v["type"].as_str() {
        Some("system") if v["subtype"] == "init" => vec![Event::Session(s(&v["session_id"]))],
        Some("control_request") if v["request"]["subtype"] == "can_use_tool" => {
            let r = &v["request"];
            let tool = s(&r["tool_name"]);
            let detail = match r["input"]["command"].as_str() {
                Some(cmd) => cmd.to_string(),
                None => activity(&tool, &r["input"], vault),
            };
            vec![Event::Permission {
                id: s(&v["request_id"]),
                tool,
                detail,
                input: r["input"].clone(),
            }]
        }
        Some("stream_event") => {
            let e = &v["event"];
            match e["type"].as_str() {
                Some("content_block_delta") if e["delta"]["type"] == "text_delta" => {
                    vec![Event::Text(s(&e["delta"]["text"]))]
                }
                Some("content_block_start") if e["content_block"]["type"] == "text" => {
                    vec![Event::Break]
                }
                _ => vec![],
            }
        }
        Some("assistant") => v["message"]["content"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|c| c["type"] == "tool_use")
            .map(|c| Event::Activity(activity(&s(&c["name"]), &c["input"], vault)))
            .collect(),
        Some("result") => {
            let text = s(&v["result"]);
            if v["is_error"].as_bool().unwrap_or(false) {
                let why = if text.is_empty() {
                    s(&v["subtype"])
                } else {
                    text
                };
                vec![Event::Failed(why)]
            } else {
                vec![Event::Done((!text.is_empty()).then_some(text))]
            }
        }
        _ => vec![],
    }
}

/// One line of `opencode run --format json`: `{"type": …, "sessionID": …, "part": …}`.
pub(crate) fn parse_opencode(line: &str, vault: &Path) -> Vec<Event> {
    let Ok(v) = serde_json::from_str::<Value>(line) else {
        return vec![];
    };
    let mut out = vec![];
    if let Some(id) = v["sessionID"].as_str() {
        out.push(Event::Session(id.to_string()));
    }
    let part = &v["part"];
    match v["type"].as_str() {
        Some("text") => {
            if let Some(t) = part["text"].as_str().filter(|t| !t.trim().is_empty()) {
                out.extend([Event::Break, Event::Text(t.to_string())]);
            }
        }
        Some("tool_use") => {
            let tool = part["tool"].as_str().unwrap_or("a tool");
            let mut what = activity(tool, &part["state"]["input"], vault);
            if part["state"]["status"] == "error" {
                what.push_str(" (refused)");
            }
            out.push(Event::Activity(what));
        }
        Some("error") => {
            let e = &v["error"];
            let why = e["data"]["message"]
                .as_str()
                .or(e["name"].as_str())
                .unwrap_or("OpenCode failed");
            out.push(Event::Failed(why.to_string()));
        }
        _ => {}
    }
    out
}

/// Where Ollama listens: `OLLAMA_HOST` (`0.0.0.0:11434`, `http://box:11434`) or the default.
fn ollama_base() -> String {
    ollama_url(std::env::var("OLLAMA_HOST").ok().as_deref())
}

fn ollama_url(host: Option<&str>) -> String {
    let host = host.map(str::trim).filter(|h| !h.is_empty());
    let Some(h) = host else {
        return "http://127.0.0.1:11434".into();
    };
    let h = h.trim_end_matches('/').replace("0.0.0.0", "127.0.0.1");
    let h = if h.contains("://") {
        h
    } else {
        format!("http://{h}")
    };
    // a bare host gets the default port
    let after_scheme = h.split("://").nth(1).unwrap_or("");
    if after_scheme.contains(':') {
        h
    } else {
        format!("{h}:11434")
    }
}

fn agent(timeout: Option<Duration>) -> ureq::Agent {
    ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .timeout_connect(Some(Duration::from_secs(2)))
            .timeout_global(timeout)
            .http_status_as_error(false)
            .build(),
    )
}

/// The models Ollama has pulled.
fn ollama_models() -> Result<Vec<String>, String> {
    let url = format!("{}/api/tags", ollama_base());
    let mut r = agent(Some(Duration::from_secs(3)))
        .get(&url)
        .call()
        .map_err(|e| e.to_string())?;
    let text = r.body_mut().read_to_string().map_err(|e| e.to_string())?;
    Ok(parse_models(&text))
}

pub(crate) fn parse_models(json: &str) -> Vec<String> {
    let v: Value = serde_json::from_str(json).unwrap_or_default();
    v["models"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| m["name"].as_str().map(String::from))
        .collect()
}

/// One line of Ollama's streamed `/api/chat` answer.
pub(crate) fn parse_ollama(line: &str) -> Vec<Event> {
    let Ok(v) = serde_json::from_str::<Value>(line) else {
        return vec![];
    };
    if let Some(e) = v["error"].as_str() {
        return vec![Event::Failed(e.to_string())];
    }
    let mut out = vec![];
    if let Some(t) = v["message"]["content"].as_str().filter(|t| !t.is_empty()) {
        out.push(Event::Text(t.to_string()));
    }
    if v["done"].as_bool() == Some(true) {
        out.push(Event::Done(None));
    }
    out
}

/// A local model has no tools, so Notefy picks what it reads: the vault's list of files and the
/// notes and PDF pages that share the most words with the question.
fn ask_ollama(a: &Ask, send: &impl Fn(Event) -> bool, stop: &AtomicBool) -> Result<(), String> {
    let model = if a.model.is_empty() {
        ollama_models()
            .map_err(|_| Provider::Local.missing().to_string())?
            .into_iter()
            .next()
            .ok_or("Ollama has no models yet. Run `ollama pull llama3.2` first")?
    } else {
        a.model.clone()
    };
    update_pdf_texts(&a.vault, |n| {
        send(Event::Activity(format!("Reading {n} new PDFs")));
    });
    let sources = gather(&a.vault);
    let open: Vec<&str> = a
        .open_note
        .iter()
        .chain(&a.open_pdfs)
        .chain(&a.tagged)
        .map(|s| s.as_str())
        .collect();
    let (context, used) = pick_context(&a.question, &open, &sources, BUDGET);
    for u in &used {
        send(Event::Activity(format!("Read {u}")));
    }
    let mut messages = vec![json!({
        "role": "system",
        "content": format!("{}\n\nYou can't open files yourself: Notefy gives you the vault's \
            files that matter below.\n\n{}\n\n{context}", system(Access::Read), file_list(&a.vault)),
    })];
    for (q, answer) in &a.history {
        messages.push(json!({"role": "user", "content": q}));
        messages.push(json!({"role": "assistant", "content": answer}));
    }
    messages.push(json!({"role": "user", "content": prompt(a, false)}));
    let body = json!({
        "model": model,
        "messages": messages,
        "stream": true,
        // room for the notes given (Ollama's default is a few thousand tokens)
        "options": {"num_ctx": 16384},
    });
    let url = format!("{}/api/chat", ollama_base());
    let r = agent(None)
        .post(&url)
        .header("content-type", "application/json")
        .send(body.to_string())
        .map_err(|_| Provider::Local.missing().to_string())?;
    let ok = r.status().is_success();
    let reader = BufReader::new(r.into_body().into_reader());
    for line in reader.lines() {
        if stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        let line = line.map_err(|e| e.to_string())?;
        for e in parse_ollama(&line) {
            if !send(e) {
                return Ok(());
            }
        }
    }
    if !ok {
        return Err(format!(
            "Ollama refused the question (is `{model}` pulled?)"
        ));
    }
    Ok(())
}

/// How many characters of notes and PDFs a local model is given.
const BUDGET: usize = 24_000;
/// Pages of a PDF read for the companion.
const MAX_PAGES: usize = 500;

/// A note or source a local model may be given: its vault-relative path and text.
pub(crate) struct Source {
    pub(crate) name: String,
    pub(crate) text: String,
}

/// Every note, canvas and (read) PDF of the vault.
fn gather(vault: &Path) -> Vec<Source> {
    let mut out = vec![];
    for f in vault_files(vault) {
        let name = short(&f.to_string_lossy(), vault);
        let is_canvas = f.extension().is_some_and(|e| e == "canvas");
        if is_md(&f) || is_canvas {
            if let Ok(text) = fs::read_to_string(&f) {
                out.push(Source { name, text });
            }
        } else if let Ok(text) = fs::read_to_string(pdf_text_path(vault, &f)) {
            out.push(Source { name, text });
        }
    }
    out
}

/// The vault's files by name, so the model knows what exists (spaces, notes, sources).
fn file_list(vault: &Path) -> String {
    let mut names: Vec<String> = vault_files(vault)
        .iter()
        .map(|f| short(&f.to_string_lossy(), vault))
        .collect();
    names.sort();
    names.truncate(400);
    let shown = names.len();
    let mut s = format!("The vault has these files ({shown} shown):\n");
    for n in names {
        s.push_str(&format!("- {n}\n"));
    }
    s
}

/// Words of the question worth looking for.
pub(crate) fn keywords(q: &str) -> Vec<String> {
    const SKIP: &[&str] = &[
        "the", "and", "for", "what", "which", "with", "that", "this", "from", "have", "does",
        "about", "how", "why", "when", "where", "are", "was", "were", "you", "your", "my", "me",
        "can", "could", "would", "should", "into", "there", "their", "them", "tell", "give",
        "notes", "note", "please", "explain", "say", "says",
    ];
    let mut out: Vec<String> = q
        .split(|c: char| !c.is_alphanumeric())
        .map(str::to_lowercase)
        .filter(|w| w.chars().count() >= 3 && !SKIP.contains(&w.as_str()))
        .collect();
    out.sort();
    out.dedup();
    out
}

/// The notes and sources for a local model, most relevant first, within `budget` characters:
/// what is open (the note, PDFs beside it), then by how often the question's words appear (in the name counts more).
/// Also returns the names of what was given.
pub(crate) fn pick_context(
    question: &str,
    open: &[&str],
    sources: &[Source],
    budget: usize,
) -> (String, Vec<String>) {
    let words = keywords(question);
    let mut scored: Vec<(usize, &Source)> = sources
        .iter()
        .filter_map(|s| {
            let open = open
                .iter()
                .any(|n| s.name == *n || s.name == format!("{n}.md"));
            let name = s.name.to_lowercase();
            let text = s.text.to_lowercase();
            let score: usize = words
                .iter()
                .map(|w| 10 * name.matches(w.as_str()).count() + text.matches(w.as_str()).count())
                .sum();
            let score = if open { usize::MAX } else { score };
            (score > 0).then_some((score, s))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.name.cmp(&b.1.name)));
    let (mut out, mut used, mut left) = (String::new(), vec![], budget);
    for (_, s) in scored {
        if left < 200 {
            break;
        }
        let text: String = s
            .text
            .chars()
            .take(left.saturating_sub(s.name.len() + 20))
            .collect();
        out.push_str(&format!("===== {} =====\n{}\n\n", s.name, text.trim()));
        left = left.saturating_sub(text.len() + s.name.len() + 20);
        used.push(s.name.clone());
    }
    if out.is_empty() {
        out = "(No note matches the question's words.)".into();
    }
    (out, used)
}

/// Where the text of `pdf` is kept for the companion: `.notefy/companion/pdf-text/<path>.txt`
/// (hidden, so never synced, shared or shown in the tree).
pub(crate) fn pdf_text_path(vault: &Path, pdf: &Path) -> PathBuf {
    let rel = pdf.strip_prefix(vault).unwrap_or(pdf);
    let mut p = vault.join(".notefy/companion/pdf-text").join(rel);
    let mut name = p.file_name().unwrap_or_default().to_os_string();
    name.push(".txt");
    p.set_file_name(name);
    p
}

fn modified(p: &Path) -> Option<SystemTime> {
    fs::metadata(p).and_then(|m| m.modified()).ok()
}

/// Read the text of each PDF that is new or changed since last time (`reading(n)` first says
/// how many). True when any was read.
pub(crate) fn update_pdf_texts(vault: &Path, reading: impl FnOnce(usize)) -> bool {
    let stale: Vec<PathBuf> = find_pdfs(vault, "")
        .into_iter()
        .filter(|pdf| {
            let cached = modified(&pdf_text_path(vault, pdf));
            cached.is_none() || cached < modified(pdf)
        })
        .collect();
    if stale.is_empty() {
        return false;
    }
    reading(stale.len());
    for pdf in &stale {
        let out = pdf_text_path(vault, pdf);
        let text = crate::pdf::read_text(pdf, MAX_PAGES)
            .unwrap_or_else(|| "(Notefy can't read the text of this PDF.)".into());
        if let Some(dir) = out.parent() {
            let _ = fs::create_dir_all(dir);
        }
        let _ = fs::write(out, text);
    }
    true
}

/// A note name from the question's first words.
pub(crate) fn note_name(question: &str) -> String {
    let words: Vec<&str> = question
        .split(|c: char| !(c.is_alphanumeric() || c == '-' || c == '\''))
        .filter(|w| !w.is_empty())
        .take(8)
        .collect();
    let name = words.join(" ");
    if name.is_empty() {
        "Companion answer".into()
    } else {
        name
    }
}

/// Save an answer as a new note in `<vault>/Companion/`, never over an existing file.
pub(crate) fn save_answer(
    vault: &Path,
    question: &str,
    answer: &str,
    by: Provider,
) -> std::io::Result<PathBuf> {
    let dir = vault.join("Companion");
    fs::create_dir_all(&dir)?;
    let base = note_name(question);
    let body = format!(
        "# {}\n\n{}\n\n*From Notefy AI ({}).*\n",
        question.lines().next().unwrap_or("").trim(),
        answer.trim(),
        by.label()
    );
    for k in 1.. {
        let name = if k == 1 {
            format!("{base}.md")
        } else {
            format!("{base} {k}.md")
        };
        let path = dir.join(name);
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(mut f) => {
                f.write_all(body.as_bytes())?;
                return Ok(path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    unreachable!()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let v =
            std::env::temp_dir().join(format!("notefy-companion-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&v);
        fs::create_dir_all(&v).unwrap();
        v
    }

    #[test]
    fn settings_round_trip() {
        let s = Settings {
            provider: Provider::OpenCode,
            model: "anthropic/claude-sonnet-5".into(),
            access: Access::Ask,
            auto_delete: Some(12),
        };
        assert_eq!(Settings::parse(&s.format()), s);
        let off = Settings {
            auto_delete: None,
            ..Settings::default()
        };
        assert_eq!(Settings::parse(&off.format()), off);
        assert_eq!(Settings::default().auto_delete, Some(720));
        for (text, hours) in [
            ("30", Some(720)),
            ("2d", Some(48)),
            ("5h", Some(5)),
            ("off", None),
            ("0", None),
        ] {
            assert_eq!(parse_hours(text), hours, "{text}");
        }
        assert_eq!(Settings::parse("provider = nope\n"), Settings::default());
    }

    #[test]
    fn claude_modes() {
        let after = |a: &[String], flag: &str| {
            a.iter()
                .position(|x| x == flag)
                .map(|i| a[i + 1].clone())
                .unwrap_or_default()
        };
        // every mode: no MCP servers, no project settings, the mode's rules
        for m in Access::ALL {
            let a = claude_args("", None, m);
            assert_eq!(after(&a, "--setting-sources"), "user");
            assert_eq!(after(&a, "--disallowedTools"), "mcp__*");
            assert!(a.contains(&"--strict-mcp-config".into()));
            assert_eq!(after(&a, "--input-format"), "stream-json");
            assert!(after(&a, "--append-system-prompt").contains(m.rules()));
        }
        // read: reading tools only
        let a = claude_args("", None, Access::Read);
        assert_eq!(after(&a, "--tools"), "Read,Glob,Grep");
        assert_eq!(after(&a, "--permission-mode"), "dontAsk");
        // edit: notes, folders and moves in the vault by rule, the rest refused (no acceptEdits:
        // with Bash it runs `rm` unasked)
        let a = claude_args("", None, Access::Edit);
        assert_eq!(
            after(&a, "--allowedTools"),
            "Read(./**),Edit(./**),Bash(mkdir:*),Bash(mv:*)"
        );
        assert_eq!(after(&a, "--permission-mode"), "dontAsk");
        // ask: edits in the vault by rule, the rest comes to Notefy (not acceptEdits: it runs
        // `rm` without asking)
        let a = claude_args("", None, Access::Ask);
        assert_eq!(after(&a, "--permission-prompt-tool"), "stdio");
        assert_eq!(after(&a, "--permission-mode"), "manual");
        assert_eq!(
            after(&a, "--allowedTools"),
            "Edit(./**),Bash(mkdir:*),Bash(mv:*)"
        );
        // only YOLO skips permissions
        for m in [Access::Read, Access::Edit, Access::Ask] {
            assert!(!claude_args("", None, m).contains(&"bypassPermissions".into()));
        }
        let a = claude_args("", None, Access::Yolo);
        assert_eq!(after(&a, "--permission-mode"), "bypassPermissions");
        assert!(!a.contains(&"--model".into()) && !a.contains(&"--resume".into()));
        let a = claude_args("sonnet", Some("abc"), Access::Read);
        assert!(a.ends_with(&["--model", "sonnet", "--resume", "abc"].map(String::from)));
    }

    /// Real Claude Code: Ask mode's request reaches Notefy and Allow lets it run.
    /// `cargo test -- --ignored ask_mode_with_claude` (signed in, uses a little of the plan).
    #[test]
    #[ignore]
    fn ask_mode_with_claude() {
        let v = temp("ask-real");
        fs::write(v.join("old.txt"), "x").unwrap();
        let run = ask(
            Ask {
                provider: Provider::Claude,
                model: "haiku".into(),
                vault: v.clone(),
                question: "Run exactly this shell command once: rm old.txt".into(),
                open_note: None,
                open_pdfs: vec![],
                tagged: vec![],
                access: Access::Ask,
                history: vec![],
                session: None,
            },
            || {},
        );
        let mut asked = false;
        while let Ok(e) = run.rx.recv_timeout(Duration::from_secs(120)) {
            match e {
                Event::Permission { id, input, .. } => {
                    asked = true;
                    run.answer(&id, true, &input);
                }
                Event::Done(_) | Event::Failed(_) => break,
                _ => {}
            }
        }
        assert!(asked, "no permission request came");
        assert!(!v.join("old.txt").exists());
        let _ = fs::remove_dir_all(&v);
    }

    #[test]
    fn claude_permission_request() {
        let line = r#"{"type":"control_request","request_id":"r1","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"rm a.md"}}}"#;
        assert_eq!(
            parse_claude(line, Path::new("/n")),
            vec![Event::Permission {
                id: "r1".into(),
                tool: "Bash".into(),
                detail: "rm a.md".into(),
                input: json!({"command": "rm a.md"}),
            }]
        );
    }

    #[test]
    fn file_ops_are_taken_and_kept_in_the_vault() {
        let mut a = "Done.\nnotefy-folder: Physics/Waves\n`notefy-move: A.md -> Physics`\n\
                     notefy-move: Old -> .\nBye."
            .to_string();
        let ops = take_file_ops(&mut a);
        assert_eq!(a, "Done.\nBye.");
        assert_eq!(
            ops,
            [
                FileOp::Folder("Physics/Waves".into()),
                FileOp::Move("A.md".into(), "Physics".into()),
                FileOp::Move("Old".into(), ".".into()),
            ]
        );
        let mut plain = "No ops here.".to_string();
        assert!(take_file_ops(&mut plain).is_empty());

        let v = Path::new("/n");
        assert_eq!(
            in_vault(v, "Physics/A.md"),
            Some(PathBuf::from("/n/Physics/A.md"))
        );
        assert_eq!(in_vault(v, "."), Some(PathBuf::from("/n")));
        assert_eq!(
            in_vault(v, "\"My Notes/\""),
            Some(PathBuf::from("/n/My Notes"))
        );
        for bad in [
            "../x",
            "/etc",
            "a/../../x",
            ".notefy/tasks.md",
            "a/.git",
            "./a",
        ] {
            assert_eq!(in_vault(v, bad), None, "{bad}");
        }
    }

    #[test]
    fn chats_are_kept_per_vault() {
        let v = std::env::temp_dir().join(format!("notefy-chats-{}", std::process::id()));
        let _ = fs::remove_dir_all(&v);
        assert!(list_chats(&v, Some(30)).is_empty());
        save_chat(&v, "1700000000000", &json!({"title": "Old"})).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        save_chat(&v, "1800000000000", &json!({"title": "New", "turns": []})).unwrap();
        fs::write(chats_dir(&v).join("../x.json"), "{}").unwrap(); // not a chat
        let titles = |v: &Path| -> Vec<String> {
            list_chats(v, Some(30))
                .into_iter()
                .map(|c| c.title)
                .collect()
        };
        assert_eq!(titles(&v), ["New", "Old"]);
        assert_eq!(load_chat(&v, "1800000000000").unwrap()["turns"], json!([]));
        assert!(list_chats(&v.join("other"), Some(30)).is_empty());
        assert!(load_chat(&v, "../x").is_none());

        // its keep and session survive the next answer
        set_chat(
            &v,
            "1700000000000",
            Some(Some(Keep::Forever)),
            Some(Some("Physics")),
        )
        .unwrap();
        save_chat(&v, "1700000000000", &json!({"title": "Old", "turns": [1]})).unwrap();
        let old = list_chats(&v, Some(30))
            .into_iter()
            .find(|c| c.title == "Old")
            .unwrap();
        assert_eq!(
            (old.keep, old.group.as_deref()),
            (Some(Keep::Forever), Some("Physics"))
        );

        save_sessions(
            &v,
            &[
                ("Physics".into(), Some(Keep::Hours(7))),
                ("Misc".into(), None),
            ],
        )
        .unwrap();
        assert_eq!(
            load_sessions(&v)[0],
            ("Physics".into(), Some(Keep::Hours(7)))
        );
        delete_chat(&v, "1800000000000").unwrap();
        assert_eq!(titles(&v), ["Old"]);

        // unused for 40 days: deleted, unless kept or auto-delete is off
        let age = |id: &str| {
            let f = fs::File::options()
                .write(true)
                .open(chats_dir(&v).join(format!("{id}.json")));
            let then = std::time::SystemTime::now() - std::time::Duration::from_secs(40 * 86400);
            f.unwrap().set_modified(then).unwrap();
        };
        save_chat(&v, "1900000000000", &json!({"title": "Stale"})).unwrap();
        age("1900000000000");
        age("1700000000000"); // "Old", kept forever
        assert_eq!(list_chats(&v, None).len(), 2);
        assert_eq!(titles(&v), ["Old"]);
        assert!(load_chat(&v, "1900000000000").is_none());
        let _ = fs::remove_dir_all(&v);
    }

    #[test]
    fn chats_expire_by_their_keep() {
        let d = Some(30 * 24);
        assert!(!expired(None, None, d, 719));
        assert!(expired(None, None, d, 720));
        assert!(!expired(None, None, None, 99999)); // temporary chats off
        assert!(!expired(None, Some(Keep::Forever), d, 99999)); // its session is kept
        assert!(expired(None, Some(Keep::Hours(12)), d, 12));
        assert!(!expired(
            Some(Keep::Hours(90 * 24)),
            Some(Keep::Hours(7)),
            d,
            60 * 24
        )); // its own wins
        assert!(!expired(Some(Keep::Forever), None, d, 99999));
        assert!(expired(Some(Keep::Hours(5)), None, None, 6)); // its own time, even with it off
        assert_eq!(Keep::from_json(&json!(2)), Some(Keep::Hours(48))); // days, as kept before
        assert_eq!(
            Keep::from_json(&Keep::to_json(Some(Keep::Hours(5)))),
            Some(Keep::Hours(5))
        );
    }

    #[test]
    fn file_tools_stay_in_the_vault() {
        let v = Path::new("/home/u/notes");
        let out = |tool, input: Value| outside_vault(tool, &input, v);
        assert!(!out("Read", json!({"file_path": "/home/u/notes/A.md"})));
        assert!(!out("Read", json!({"file_path": "Physics/A.md"})));
        assert!(!out("Grep", json!({"pattern": "x"})));
        assert!(out("Read", json!({"file_path": "/etc/passwd"})));
        assert!(out("Read", json!({"file_path": "../secret.txt"})));
        assert!(out(
            "Read",
            json!({"file_path": "/home/u/notes/../.ssh/id"})
        ));
        assert!(out("Read", json!({"file_path": "~/.ssh/id"})));
        assert!(out("Grep", json!({"pattern": "x", "path": "/"})));
        assert!(out("Glob", json!({"pattern": "/home/**"})));
        assert!(out("Write", json!({"file_path": "/home/u/notes2/A.md"})));
    }

    #[test]
    fn opencode_is_read_only() {
        let v: Value =
            serde_json::from_str(&opencode_config(Path::new("/home/u/notes"), Access::Read))
                .unwrap();
        for p in [&v["permission"], &v["agent"]["notefy"]["permission"]] {
            for k in [
                "*", "edit", "write", "patch", "bash", "webfetch", "task", "skill",
            ] {
                assert_eq!(p[k], "deny", "{k}");
            }
            assert_eq!(p["read"]["*"], "allow");
            assert_eq!(p["read"]["*.env"], "deny");
            let outside = &p["external_directory"];
            assert_eq!(outside["*"], "deny");
            assert_eq!(outside["/home/u/notes/*"], "allow");
        }
        // edit and ask: notes in the vault, no commands; yolo: anything
        let cfg = |m| serde_json::from_str::<Value>(&opencode_config(Path::new("/n"), m)).unwrap();
        let p = &cfg(Access::Edit)["agent"]["notefy"]["permission"];
        assert_eq!((&p["edit"], &p["bash"]), (&json!("allow"), &json!("deny")));
        assert_eq!(p["external_directory"]["*"], "deny");
        let p = &cfg(Access::Ask)["agent"]["notefy"]["permission"];
        assert_eq!(p["bash"], "deny");
        assert_eq!(p["external_directory"]["*"], "deny");
        assert_eq!(cfg(Access::Yolo)["permission"]["*"], "allow");
        assert!(opencode_args("", None, Access::Yolo).contains(&"--auto".into()));

        let a = opencode_args("", Some("ses_1"), Access::Ask);
        assert_eq!(
            a[..6],
            [
                "run",
                "--format",
                "json",
                "--standalone",
                "--agent",
                "notefy"
            ]
            .map(String::from)
        );
        assert!(!a.contains(&"--auto".into()));
        assert!(a.ends_with(&["--session".into(), "ses_1".into()]));
        // never inside the vault, where a `.opencode` folder could run code
        assert!(opencode_dir().ends_with("companion-run"));
    }

    #[test]
    fn claude_stream() {
        let v = Path::new("/home/u/notes");
        let lines = [
            r#"{"type":"system","subtype":"init","session_id":"s1","tools":["Read"]}"#,
            r#"{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}}"#,
            r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"F = ma"}}}"#,
            r#"{"type":"stream_event","event":{"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{"}}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"x"},{"type":"tool_use","name":"Read","input":{"file_path":"/home/u/notes/Physics/Newton.md"}}]}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","name":"Grep","input":{"pattern":"force"}}]}}"#,
            r#"{"type":"result","subtype":"success","is_error":false,"result":"F = ma","session_id":"s1"}"#,
            "not json",
        ];
        let got: Vec<Event> = lines.iter().flat_map(|l| parse_claude(l, v)).collect();
        assert_eq!(
            got,
            vec![
                Event::Session("s1".into()),
                Event::Break,
                Event::Text("F = ma".into()),
                Event::Activity("Read Physics/Newton.md".into()),
                Event::Activity("Searched for \"force\"".into()),
                Event::Done(Some("F = ma".into())),
            ]
        );
        // not signed in: Claude Code reports it as an error result
        let e = r#"{"type":"result","subtype":"success","is_error":true,"result":"Not logged in · Please run /login"}"#;
        assert_eq!(
            parse_claude(e, v),
            vec![Event::Failed("Not logged in · Please run /login".into())]
        );
    }

    #[test]
    fn opencode_stream() {
        let v = Path::new("/n");
        let tool = r#"{"type":"tool_use","timestamp":1,"sessionID":"ses_a","part":{"type":"tool","tool":"read","state":{"status":"completed","input":{"filePath":"/n/Source/Book.pdf"}}}}"#;
        assert_eq!(
            parse_opencode(tool, v),
            vec![
                Event::Session("ses_a".into()),
                Event::Activity("Read Source/Book.pdf".into())
            ]
        );
        let edit = r#"{"type":"tool_use","sessionID":"ses_a","part":{"tool":"edit","state":{"status":"error","input":{"filePath":"/n/A.md"}}}}"#;
        assert_eq!(
            parse_opencode(edit, v)[1],
            Event::Activity("Changed A.md (refused)".into())
        );
        let text = r#"{"type":"text","sessionID":"ses_a","part":{"type":"text","text":"Hello"}}"#;
        assert_eq!(
            parse_opencode(text, v)[1..],
            [Event::Break, Event::Text("Hello".into())]
        );
        let err = r#"{"type":"error","sessionID":"ses_a","error":{"name":"APIError","data":{"message":"No provider"}}}"#;
        assert_eq!(
            parse_opencode(err, v)[1],
            Event::Failed("No provider".into())
        );
    }

    #[test]
    fn models_are_named() {
        assert_eq!(
            model_info(Provider::Claude, "opus"),
            (
                "Opus".into(),
                String::new(),
                Some("For complex work and everyday tasks")
            )
        );
        assert_eq!(
            model_info(Provider::OpenCode, "opencode/big-pickle"),
            ("big-pickle".into(), "opencode".into(), None)
        );
    }

    #[test]
    fn mentions_are_found_and_tagged() {
        assert_eq!(mention_query("@new", 4), Some(0));
        assert_eq!(mention_query("sum up @Phy", 11), Some(7));
        assert_eq!(mention_query("sum up @", 8), Some(7));
        assert_eq!(mention_query("mail a@b", 8), None); // not after a space
        assert_eq!(mention_query("@done now", 9), None); // finished: a space after it
        assert_eq!(mention_query("no tag", 6), None);
        let v = temp("tagged");
        fs::create_dir_all(v.join("Physics")).unwrap();
        fs::write(v.join("Physics/Newton laws.md"), "F = ma").unwrap();
        fs::write(v.join("Other.md"), "").unwrap();
        assert_eq!(
            tagged_files(&v, "compare @Physics/Newton laws.md with my notes"),
            ["Physics/Newton laws.md"]
        );
        assert!(tagged_files(&v, "nothing tagged").is_empty());
        let _ = fs::remove_dir_all(&v);
    }

    #[test]
    fn opencode_model_list() {
        let out = "opencode/big-pickle\n\nanthropic/claude-sonnet-5\nWarning: something\n";
        assert_eq!(
            parse_opencode_models(out),
            ["opencode/big-pickle", "anthropic/claude-sonnet-5"]
        );
    }

    #[test]
    fn ollama_stream_and_host() {
        assert_eq!(
            parse_ollama(r#"{"message":{"role":"assistant","content":"Hi"},"done":false}"#),
            vec![Event::Text("Hi".into())]
        );
        assert_eq!(
            parse_ollama(r#"{"message":{"content":""},"done":true}"#),
            vec![Event::Done(None)]
        );
        assert_eq!(
            parse_ollama(r#"{"error":"model not found"}"#),
            vec![Event::Failed("model not found".into())]
        );
        assert_eq!(
            parse_models(r#"{"models":[{"name":"llama3.2:latest"},{"name":"qwen3:4b"}]}"#),
            ["llama3.2:latest", "qwen3:4b"]
        );
        assert_eq!(ollama_url(None), "http://127.0.0.1:11434");
        assert_eq!(ollama_url(Some("0.0.0.0:11434")), "http://127.0.0.1:11434");
        assert_eq!(ollama_url(Some("http://box")), "http://box:11434");
        assert_eq!(ollama_url(Some("https://box:8080/")), "https://box:8080");
    }

    #[test]
    fn context_prefers_open_and_matching_notes() {
        let src = |n: &str, t: &str| Source {
            name: n.into(),
            text: t.into(),
        };
        let sources = [
            src("Todo.md", "buy milk"),
            src("Physics/Newton.md", "Force is mass times acceleration."),
            src("Source/Book.pdf", "--- page 1 ---\nNewton's laws of motion"),
            src("Open.md", "what I am reading now"),
        ];
        let (ctx, used) = pick_context(
            "What does Newton say about force?",
            &["Open"],
            &sources,
            10_000,
        );
        assert_eq!(used, ["Open.md", "Physics/Newton.md", "Source/Book.pdf"]);
        assert!(ctx.contains("===== Physics/Newton.md =====\nForce is mass"));
        assert!(!ctx.contains("buy milk"));
        // the budget cuts what is given
        let (ctx, _) = pick_context("Newton force", &[], &sources, 300);
        assert!(ctx.chars().count() <= 400);
        assert_eq!(keywords("What is THE force, force?"), ["force"]);
    }

    #[test]
    fn pdf_text_is_hidden_and_kept_fresh() {
        let v = temp("pdf");
        let p = pdf_text_path(&v, &v.join("Source/Book.pdf"));
        assert_eq!(p, v.join(".notefy/companion/pdf-text/Source/Book.pdf.txt"));
        fs::create_dir_all(v.join("Source")).unwrap();
        fs::write(v.join("Source/Broken.pdf"), "not a pdf").unwrap();
        let mut told = 0;
        assert!(update_pdf_texts(&v, |n| told = n));
        assert_eq!(told, 1);
        let cached = fs::read_to_string(pdf_text_path(&v, &v.join("Source/Broken.pdf"))).unwrap();
        assert!(cached.contains("can't read"));
        // unchanged: not read again
        assert!(!update_pdf_texts(&v, |_| panic!("read again")));
        // hidden: the vault's file list doesn't show it
        assert!(
            vault_files(&v)
                .iter()
                .all(|f| !f.to_string_lossy().contains("pdf-text"))
        );
        let _ = fs::remove_dir_all(&v);
    }

    #[test]
    fn answers_saved_without_overwriting() {
        let v = temp("save");
        let q = "What is Newton's 2nd law?";
        let a = save_answer(&v, q, "F = ma", Provider::Claude).unwrap();
        let b = save_answer(&v, q, "Again", Provider::Local).unwrap();
        assert_eq!(a, v.join("Companion/What is Newton's 2nd law.md"));
        assert_eq!(b, v.join("Companion/What is Newton's 2nd law 2.md"));
        assert!(
            fs::read_to_string(&a)
                .unwrap()
                .starts_with("# What is Newton's 2nd law?\n\nF = ma")
        );
        assert_eq!(note_name("??"), "Companion answer");
        let _ = fs::remove_dir_all(&v);
    }

    #[test]
    fn pdfs_open_beside_are_named() {
        let a = Ask {
            provider: Provider::Claude,
            model: String::new(),
            vault: PathBuf::from("/v"),
            question: "Sum up this PDF".into(),
            open_note: Some("Physics/Newton.md".into()),
            open_pdfs: vec!["Source/Syllabus.pdf".into()],
            tagged: vec!["Physics/Laws.md".into()],
            access: Access::Read,
            history: vec![],
            session: None,
        };
        let p = prompt(&a, false);
        assert!(p.contains("`Physics/Newton.md`"));
        assert!(p.contains("Open beside it: `Source/Syllabus.pdf`"));
        assert!(p.contains("read these first: `Physics/Laws.md`"));
        assert!(p.ends_with("Sum up this PDF"));
    }
}
