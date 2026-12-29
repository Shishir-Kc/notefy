//! The `Notefy` app: state, note/tab/history management and the per-frame `ui` loop.
//! UI pieces live in submodules, each adding methods to `Notefy`.

mod canvas;
mod code;
mod companion;
mod dialogs;
mod downloads;
mod editor;
mod export;
mod find;
mod graph;
mod guide;
mod header;
mod help;
mod images;
mod invite;
mod pdf_pane;
mod references;
mod settings;
mod share;
mod sidebar;
mod source;
mod todo;
mod updates;
mod web_link;
mod web_pane;
mod widgets;

use crate::{
    cloud::{Cloud, Job},
    config::*,
    semantic::Semantic,
    theme::*,
    vault::*,
};
use dialogs::SearchState;
use eframe::egui::{self, Key, Margin, Stroke};
use graph::Graph;
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        mpsc::{Receiver, TryRecvError, channel},
    },
    time::{Duration, Instant},
};

/// Below this window width the sidebar hides itself.
const NARROW: f32 = 620.0;
/// How long a status message stays in the bottom-right corner.
const STATUS_SECS: u64 = 4;
/// How often to look for files added, removed or renamed outside of Notefy.
const RESCAN: Duration = Duration::from_secs(2);
/// Wait this long after launch before loading the embedding model, so the window shows first.
const INDEX_DELAY: Duration = Duration::from_secs(2);

pub(crate) struct Notefy {
    vault: PathBuf,
    notes: Vec<Note>,
    /// The vault's canvases (never in `tree`), by name.
    canvases: Vec<PathBuf>,
    tree: Dir,
    expanded: HashSet<PathBuf>,
    /// Note shown in the active tab. Mirrors `tabs[active].path`; only `load` sets them.
    current: Option<PathBuf>,
    /// Open tabs (never empty) and the index of the active one.
    tabs: Vec<Tab>,
    active: usize,
    buffer: String,
    dirty: bool,
    last_edit: Instant,
    /// Inline title above the editor; renames the file when committed.
    title_edit: String,
    /// Focus and select the inline title next frame (right after creating a note).
    focus_title: bool,
    sidebar_open: bool,
    /// Window is under `NARROW` wide; crossing into it hides the sidebar.
    narrow: bool,
    /// The sidebar was hidden by going narrow, so widening brings it back.
    auto_hidden: bool,
    side_view: SideView,
    /// The files view shows the AI Companion's chat history instead of the vault.
    side_chats: bool,
    /// File tree sorted Z→A instead of A→Z.
    sort_desc: bool,
    bookmarks: Vec<PathBuf>,
    /// Open file picker: what it is for, and where its answer (`None` = cancelled) arrives.
    picking: Option<(Pick, Receiver<Option<PathBuf>>)>,
    /// Name typed in the "New folder" dialog (`Some` = dialog open).
    new_folder: Option<String>,
    /// File waiting for the "are you sure?" popup.
    pending_delete: Option<PathBuf>,
    /// User picked "Don't remind me again".
    skip_delete_confirm: bool,
    /// Update references to what is renamed? (`None` = ask)
    update_references: Option<bool>,
    /// Waiting for the answer to that.
    ref_updates: Vec<references::RefUpdate>,
    search: SearchState,
    /// Search text highlighted in the open note, until it is edited, left or Esc is pressed.
    find: Option<String>,
    /// Which match of `find` is the current one.
    find_at: usize,
    /// The find bar is open.
    find_bar: bool,
    /// Scroll to the current `find` match next frame.
    find_scroll: bool,
    /// Background embedding model for meaning-based search results.
    semantic: Semantic,
    /// Typeset math formulas.
    formulas: crate::math::Cache,
    /// Images of the open note, and those still being read.
    images: images::Images,
    images_rx: Option<Receiver<images::Loaded>>,
    /// Link graph, as last shown in its tab.
    graph: Option<Graph>,
    /// The canvas in the active tab (when it shows one).
    canvas: canvas::Board,
    /// Canvases drawn in notes (`![[Name.canvas#Space]]`), read when they change.
    embedded: canvas::Embedded,
    /// Programs run from code blocks, by file: their output.
    runs: HashMap<PathBuf, crate::code::Run>,
    /// The note each code file opened in a tab came from, to put edits back.
    code_note: HashMap<PathBuf, PathBuf>,
    /// Room under the open note's code blocks for their output (`live::Theme::code_out`).
    code_gaps: std::rc::Rc<HashMap<usize, f32>>,
    /// A code block button clicked while drawing the note.
    code_action: Option<code::CodeAction>,
    /// The line being typed for a running program's `input()`.
    code_input: String,
    /// The vault's tasks, and the one being typed on the board.
    tasks: std::rc::Rc<[crate::tasks::Task]>,
    new_task: String,
    /// When to start the background indexing after launch (`None` = started).
    index_at: Option<Instant>,
    /// Note link clicked in the editor (and is it a `[[wikilink]]`?), opened in a new tab after
    /// the frame.
    pending_link: Option<(String, bool)>,
    /// Link the mouse was pressed on and the editor's cursor before that: the press puts the
    /// cursor into the link.
    pressed_link: Option<(crate::live::LinkHit, egui::text_edit::TextEditState)>,
    /// Last cursor (or selection) in each note that was typed in.
    cursors: HashMap<PathBuf, egui::text::CCursorRange>,
    /// Note the editor's cursor currently belongs to.
    cursor_note: Option<PathBuf>,
    /// The editor had the keyboard and gets it back after popups, buttons, … (until Esc).
    typing: bool,
    /// Editor cursor to keep restoring while a checkbox click is held (see `editor()`).
    check_hold: Option<egui::text_edit::TextEditState>,
    /// Selection kept while right-clicking before the context menu opens.
    sel_hold: Option<egui::text::CCursorRange>,
    /// Right-click menu for the selected text (`Some` = open).
    sel_menu: Option<editor::SelectionMenu>,
    /// `[[` and `{` suggestion popup in the editor.
    link: LinkPopup,
    /// "Add link" popup (`Some` = open).
    web_link: Option<web_link::WebLink>,
    /// Where the editor's cursor was last drawn (its bottom).
    caret: egui::Pos2,
    /// Ctrl+click preview of a linked note.
    preview: Option<Preview>,
    /// Transient message for the status corner, and when it was set.
    status: String,
    status_at: Instant,
    /// Cloud copy + share links (`None` = no invitation code accepted yet).
    cloud: Option<Cloud>,
    /// Help (`Some` = open), showing this page.
    help: Option<usize>,
    /// The user's shortcut for each action.
    keybinds: crate::keybinds::Keybinds,
    /// "Insert math expression" popup (`Some` = open).
    math_picker: Option<help::MathPicker>,
    /// Invitation code dialog (`Some` = open).
    invite: Option<invite::InviteDialog>,
    /// Downloads dialog (`Some` = open).
    downloads: Option<downloads::DownloadsDialog>,
    /// Edits of this vault's notes sent by people who downloaded them.
    reviews: Vec<crate::cloud::Review>,
    /// Source popup (`Some` = open).
    source: Option<source::SourceDialog>,
    /// PDFs and websites in the tabs to the right of the note (empty = pane closed) and the one
    /// shown.
    pdfs: Vec<pdf_pane::Pane>,
    pdf_at: usize,
    /// Shows the websites (`None` = not running).
    browser: Option<crate::browser::Browser>,
    /// The user guide, covering the window (`None` = closed), and is it to be opened?
    guide: Option<web_pane::WebPane>,
    guide_due: bool,
    /// The last PDF, just closed: still seen while the pane slides shut.
    pdf_leaving: Option<pdf_pane::Pane>,
    /// The PDF pane is hidden, its tabs stay open.
    pdf_hidden: bool,
    /// The mouse is at the PDFs and the user isn't typing: Alt+number switches their tabs.
    pdf_focus: bool,
    /// The folder being watched for added, removed or renamed files, and where those are
    /// reported (`None` in tests).
    watched: Arc<Mutex<PathBuf>>,
    changes: Option<Receiver<()>>,
    /// The tag of a newer release arrives here.
    newer: Option<Receiver<String>>,
    /// Where the note is drawn, between the sidebar and the PDFs.
    page: egui::Rect,
    /// Update popup (`Some` = open).
    update: Option<updates::UpdateDialog>,
    /// Share dialog (`Some` = open).
    share: Option<share::ShareDialog>,
    /// What is typed in a shared note, shown on its open pages.
    live: share::Live,
    /// Setting: the open pages of a shared note show what is typed as it is typed.
    live_typing: bool,
    /// Your AI Companion's chat (its tab is `View::Companion`).
    companion: companion::Companion,
    /// Beta mode: features still being tested (Notefy AI) are there.
    beta: bool,
    settings_open: bool,
    /// PDF export preview (`Some` = open).
    export: Option<export::ExportDialog>,
    /// The note is being drawn for a PDF: no buttons in it.
    exporting: bool,
}

/// What a tab shows that is no note.
#[derive(Clone, Copy, PartialEq, Debug)]
enum View {
    Graph,
    Todo,
    /// The `.canvas` file in the tab's `path`.
    Canvas,
    /// A code file (`codes/python/x.py`, `codes/java/X.java`) in the code editor.
    Code,
    /// Your AI Companion: a chat about the vault (`companion.rs`).
    Companion,
}

/// One editor tab: the note it shows (`None` = empty "New tab") and its own history.
#[derive(Default)]
struct Tab {
    path: Option<PathBuf>,
    /// Shows this, and never a note.
    view: Option<View>,
    back: Vec<PathBuf>,
    fwd: Vec<PathBuf>,
    /// Reading mode: the note can't be edited; a click on any link follows it.
    reading: bool,
}

/// What an open file picker is choosing.
enum Pick {
    Vault,
    /// An image for this note.
    Image(PathBuf),
    /// Where to save this exported PDF.
    Export(Arc<Vec<u8>>),
}

/// What the sidebar lists.
#[derive(Clone, Copy, PartialEq)]
enum SideView {
    Files,
    Bookmarks,
    Canvas,
}

/// Something to refer to in a note.
#[derive(Clone, Debug, PartialEq)]
enum Suggestion {
    /// A note or PDF (`[[`).
    File(PathBuf),
    /// A task (`{`).
    Task(crate::tasks::Task),
    /// A canvas and the name of one of its spaces (`[[`), inserted as `![[Name.canvas#Space]]`.
    Space(PathBuf, String),
}

#[derive(Default)]
struct LinkPopup {
    last_query: Option<String>,
    results: Vec<Suggestion>,
    sel: usize,
    /// Byte offset of the `[[` or `{` the user closed the popup for with Esc.
    dismissed: Option<usize>,
}

struct Preview {
    title: String,
    body: String,
    pos: egui::Pos2,
    /// Pass it opened on, so the opening click doesn't close it.
    opened: u64,
}

impl Notefy {
    pub(crate) fn new(cc: &eframe::CreationContext<'_>, vault: PathBuf) -> Self {
        install_fonts(&cc.egui_ctx);
        apply_theme(&cc.egui_ctx);
        crate::gestures::start(cc);
        let mut app = Self::with_vault(vault);
        app.index_at = Some(Instant::now() + INDEX_DELAY);
        app.start_cloud(&cc.egui_ctx);
        app.check_update(&cc.egui_ctx);
        app.guide_due = !guide::seen();
        let ctx = cc.egui_ctx.clone();
        *app.watched.lock().unwrap_or_else(|e| e.into_inner()) = app.vault.clone();
        app.changes = Some(watch(app.watched.clone(), RESCAN, move || {
            ctx.request_repaint()
        }));
        if let Some(cur) = app.current.clone() {
            app.cloud(Job::Pull {
                vault: app.vault.clone(),
                path: cur,
            });
        }
        app
    }

    /// Start embedding the vault in the background so the first search is quick.
    fn index_notes(&self) {
        let paths = self.notes.iter().map(|n| n.path.clone()).collect();
        self.semantic
            .request(self.vault.clone(), paths, String::new());
    }

    /// App state for `vault`, without any egui setup (also used by tests).
    fn with_vault(vault: PathBuf) -> Self {
        let _ = fs::create_dir_all(&vault);
        let mut app = Self {
            vault,
            notes: vec![],
            canvases: vec![],
            tree: Dir::default(),
            expanded: HashSet::new(),
            current: None,
            tabs: vec![Tab::default()],
            active: 0,
            buffer: String::new(),
            dirty: false,
            last_edit: Instant::now(),
            title_edit: String::new(),
            focus_title: false,
            sidebar_open: true,
            narrow: false,
            auto_hidden: false,
            side_view: SideView::Files,
            side_chats: false,
            sort_desc: false,
            bookmarks: load_paths("bookmarks"),
            picking: None,
            new_folder: None,
            pending_delete: None,
            pending_link: None,
            pressed_link: None,
            cursors: HashMap::new(),
            cursor_note: None,
            typing: false,
            check_hold: None,
            sel_hold: None,
            sel_menu: None,
            link: LinkPopup::default(),
            web_link: None,
            caret: egui::Pos2::ZERO,
            preview: None,
            search: SearchState {
                recent: load_paths("recent"),
                ..Default::default()
            },
            find: None,
            find_at: 0,
            find_bar: false,
            find_scroll: false,
            semantic: Semantic::new(),
            formulas: Default::default(),
            images: Default::default(),
            images_rx: None,
            index_at: None,
            graph: None,
            tasks: Default::default(),
            new_task: String::new(),
            update_references: references::remembered(),
            ref_updates: vec![],
            skip_delete_confirm: config_file("skip_delete_confirm").exists(),
            status: String::new(),
            status_at: Instant::now(),
            cloud: None,
            help: None,
            keybinds: crate::keybinds::Keybinds::load(),
            math_picker: None,
            invite: None,
            downloads: None,
            reviews: vec![],
            source: None,
            pdfs: vec![],
            pdf_at: 0,
            browser: None,
            guide: None,
            guide_due: false,
            pdf_leaving: None,
            pdf_hidden: false,
            pdf_focus: false,
            watched: Arc::default(),
            changes: None,
            newer: None,
            page: egui::Rect::NOTHING,
            update: None,
            share: None,
            live: Default::default(),
            live_typing: !config_file("live_typing_off").exists(),
            canvas: canvas::Board::open(""),
            embedded: Default::default(),
            runs: HashMap::new(),
            code_note: HashMap::new(),
            code_gaps: Default::default(),
            code_action: None,
            code_input: String::new(),
            companion: Default::default(),
            beta: config_file("beta").exists(),
            settings_open: false,
            export: None,
            exporting: false,
        };
        app.reload_tasks();
        app.refresh();
        if app.notes.is_empty() {
            let p = app.vault.join("Welcome.md");
            let _ = fs::write(&p, WELCOME);
            app.refresh();
        }
        if let Some(first) = app.notes.first().map(|n| n.path.clone()) {
            app.open(first);
        }
        app
    }

    pub(crate) fn refresh(&mut self) {
        let mut notes = vec![];
        self.tree = scan_dir(&self.vault, &self.vault, &mut notes).unwrap_or_else(|| Dir {
            path: self.vault.clone(),
            ..Default::default()
        });
        notes.sort_by_key(|n| n.name.to_lowercase());
        self.notes = notes;
        self.canvases = find_canvases(&self.vault, "");
        if self.view() == Some(View::Graph) {
            self.build_graph();
        }
    }

    /// Show `msg` in the status corner for a few seconds.
    pub(crate) fn flash(&mut self, msg: impl Into<String>) {
        self.status = msg.into();
        self.status_at = Instant::now();
    }

    /// Turn beta mode on or off (remembered); off also closes Notefy AI and stops its answer.
    fn set_beta(&mut self, on: bool) {
        self.beta = on;
        if on {
            write_config(config_file("beta"), "");
            return;
        }
        let _ = fs::remove_file(config_file("beta"));
        self.companion_new_chat();
        let ai = |t: &Tab| t.view == Some(View::Companion);
        if let Some(i) = self.tabs.iter().position(ai) {
            self.close_tab(i);
        }
        let chat = |t: &pdf_pane::Pane| matches!(t, pdf_pane::Pane::Chat);
        if let Some(i) = self.pdfs.iter().position(chat) {
            self.close_pdf(i);
        }
    }

    /// Show a file picker on its own thread: on the UI thread it would freeze the window, and
    /// the desktop then reports Notefy as not responding. `picked` handles the answer.
    fn pick(
        &mut self,
        ctx: &egui::Context,
        what: Pick,
        show: impl FnOnce() -> Option<PathBuf> + Send + 'static,
    ) {
        if self.picking.is_some() {
            self.flash("A file picker is already open");
            return;
        }
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(show());
            ctx.request_repaint();
        });
        self.picking = Some((what, rx));
    }

    /// Apply the file picker's answer once it arrives.
    fn picked(&mut self, ctx: &egui::Context) {
        let Some((_, rx)) = &self.picking else { return };
        let answer = match rx.try_recv() {
            Err(TryRecvError::Empty) => return,
            // the thread died: same as cancelled
            Err(TryRecvError::Disconnected) => None,
            Ok(a) => a,
        };
        match (self.picking.take(), answer) {
            (Some((Pick::Vault, _)), Some(dir)) => self.open_vault(dir),
            (Some((Pick::Export(pdf), _)), Some(to)) => self.save_export(to, &pdf),
            (Some((Pick::Image(note), _)), Some(src)) => {
                if self.current.as_ref() == Some(&note) {
                    self.insert_image(ctx, &src);
                } else {
                    self.flash("Image not inserted: another note is open now");
                }
            }
            _ => {}
        }
    }

    /// Show files that were added, removed or renamed outside of Notefy.
    fn files_changed(&mut self) {
        let changed = self.changes.as_ref().map_or(0, |rx| rx.try_iter().count());
        if changed > 0 {
            self.refresh();
            self.refresh_source();
        }
    }

    /// Let the user choose a new root folder.
    pub(crate) fn pick_vault(&mut self, ctx: &egui::Context) {
        let dialog = rfd::FileDialog::new()
            .set_title("Choose notes folder")
            .set_directory(&self.vault);
        self.pick(ctx, Pick::Vault, || dialog.pick_folder());
    }

    /// Switch to the root folder `dir` and scan it.
    fn open_vault(&mut self, dir: PathBuf) {
        self.commit_title();
        self.save();
        self.vault = dir;
        self.companion_new_chat();
        *self.watched.lock().unwrap_or_else(|e| e.into_inner()) = self.vault.clone();
        save_vault_config(&self.vault);
        self.expanded.clear();
        self.tabs = vec![Tab::default()];
        self.active = 0;
        self.current = None;
        self.web_link = None;
        self.sel_hold = None;
        self.sel_menu = None;
        self.downloads = None;
        self.reviews.clear();
        self.list_reviews();
        self.list_links();
        self.pdfs.clear();
        self.pdf_leaving = None;
        self.buffer.clear();
        self.dirty = false;
        self.graph = None;
        self.reload_tasks();
        self.refresh();
        self.index_notes();
        if let Some(first) = self.notes.first().map(|n| n.path.clone()) {
            self.open(first);
        }
        self.flash(format!("Opened {}", self.vault.display()));
    }

    pub(crate) fn save(&mut self) {
        // a canvas saves itself; `buffer` only holds its file as last read
        if let (Some(p), true) = (self.current.clone(), self.dirty)
            && !is_canvas(&p)
        {
            match fs::write(&p, &self.buffer) {
                Ok(_) => {
                    self.dirty = false;
                    self.cloud_push(&p);
                    self.send_live(p.clone());
                    if crate::code::is_code(&p) {
                        self.code_to_note(&p);
                    } else {
                        self.store_code();
                    }
                }
                Err(e) => self.flash(format!("Save failed: {e}")),
            }
        }
    }

    // ---------- tabs & history ----------
    // Every change of the open note goes through `load`, which keeps
    // `current`, `tabs[active].path`, `buffer` and `title_edit` in sync.

    /// Show `path` (or an empty tab) in the active tab, saving the current note first.
    fn load(&mut self, path: Option<PathBuf>) {
        let before = self.current.clone();
        self.web_link = None;
        self.sel_hold = None;
        self.sel_menu = None;
        self.close_find();
        self.commit_title();
        self.save();
        // `path` may name the note the title edit just renamed (same note in two tabs)
        let mut path = match (path, before) {
            (Some(p), Some(old)) if p == old => self.current.clone(),
            (p, _) => p,
        };
        self.buffer = match path.as_deref().map(fs::read_to_string) {
            Some(Ok(text)) => text,
            // never open a note we couldn't read: saving would overwrite it with ""
            Some(Err(e)) => {
                self.flash(format!("Can't open note: {e}"));
                path = None;
                String::new()
            }
            None => String::new(),
        };
        if let Some(p) = path
            .as_ref()
            .filter(|p| !is_canvas(p) && !crate::code::is_code(p))
        {
            self.expand_to(p);
            // pick up edits made on the web by way of an older version
            self.cloud(Job::Pull {
                vault: self.vault.clone(),
                path: p.clone(),
            });
        }
        self.tabs[self.active].path = path.clone();
        self.current = path;
        self.title_edit = self.current_title();
        self.dirty = false;
        match self.view() {
            Some(View::Graph) => self.build_graph(),
            Some(View::Todo) => self.reload_tasks(),
            Some(View::Canvas) => self.canvas = canvas::Board::open(&self.buffer),
            Some(View::Code | View::Companion) | None => {}
        }
    }

    /// Navigate the active tab to `path`, recording it in the tab's history. The graph and the
    /// TO-DO board keep their tab, a canvas gets one of its own.
    pub(crate) fn open(&mut self, path: PathBuf) {
        if self.view().is_some() || is_canvas(&path) || crate::code::is_code(&path) {
            self.open_new_tab(path);
            return;
        }
        if self.current.as_ref() == Some(&path) {
            return;
        }
        if let Some(old) = self.current.clone() {
            let tab = &mut self.tabs[self.active];
            tab.back.push(old);
            tab.fwd.clear();
        }
        self.load(Some(path));
    }

    /// Go back (`true`) or forward (`false`) in the active tab's history.
    pub(crate) fn step_history(&mut self, back: bool) {
        let tab = &mut self.tabs[self.active];
        let (from, to) = if back {
            (&mut tab.back, &mut tab.fwd)
        } else {
            (&mut tab.fwd, &mut tab.back)
        };
        let Some(target) = from.pop() else { return };
        if let Some(cur) = self.current.clone() {
            to.push(cur);
        }
        self.load(Some(target));
    }

    pub(crate) fn switch_tab(&mut self, i: usize) {
        if i == self.active || i >= self.tabs.len() {
            return;
        }
        // load() saves the note we leave before `current` changes
        self.active = i;
        let path = self.tabs[i].path.clone();
        self.load(path);
    }

    /// What the active tab shows, if no note.
    fn view(&self) -> Option<View> {
        self.tabs[self.active].view
    }

    /// Open `view` in a tab of its own, or switch to it.
    fn open_view(&mut self, view: View) {
        match self.tabs.iter().position(|t| t.view == Some(view)) {
            Some(i) => self.switch_tab(i),
            None => self.insert_tab(Tab {
                view: Some(view),
                ..Default::default()
            }),
        }
    }

    /// Open `tab` right after the active one.
    fn insert_tab(&mut self, tab: Tab) {
        let i = (self.active + 1).min(self.tabs.len());
        let path = tab.path.clone();
        self.tabs.insert(i, tab);
        self.active = i;
        self.load(path);
    }

    /// Is the active tab in reading mode?
    pub(crate) fn reading(&self) -> bool {
        self.tabs[self.active].reading
    }

    pub(crate) fn toggle_reading(&mut self) {
        self.commit_title();
        let tab = &mut self.tabs[self.active];
        tab.reading = !tab.reading;
    }

    pub(crate) fn new_tab(&mut self) {
        self.insert_tab(Tab::default());
    }

    /// Open `path` in a new tab, or switch to the tab already showing it.
    pub(crate) fn open_new_tab(&mut self, path: PathBuf) {
        match self
            .tabs
            .iter()
            .position(|t| t.path.as_ref() == Some(&path))
        {
            Some(i) => self.switch_tab(i),
            None => self.insert_tab(Tab {
                view: if is_canvas(&path) {
                    Some(View::Canvas)
                } else {
                    crate::code::is_code(&path).then_some(View::Code)
                },
                path: Some(path),
                ..Default::default()
            }),
        }
    }

    pub(crate) fn close_tab(&mut self, i: usize) {
        if i >= self.tabs.len() {
            return;
        }
        if i == self.active {
            self.commit_title();
            self.save();
        }
        self.tabs.remove(i);
        if self.tabs.is_empty() {
            self.tabs.push(Tab::default());
        }
        if i < self.active {
            self.active -= 1;
        } else if i == self.active {
            self.active = i.min(self.tabs.len() - 1);
            let path = self.tabs[self.active].path.clone();
            self.current = None; // already saved; don't let load() save into the closed note
            self.load(path);
        }
    }

    // ---------- notes & folders ----------

    /// Folder for new notes/folders: the open note's folder, else the vault root.
    pub(crate) fn base_dir(&self) -> PathBuf {
        self.current
            .as_ref()
            .and_then(|p| p.parent())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| self.vault.clone())
    }

    /// Expand every folder above `path` in the tree.
    pub(crate) fn expand_to(&mut self, path: &Path) {
        for a in path.ancestors().skip(1) {
            if !a.starts_with(&self.vault) || a == self.vault {
                break;
            }
            self.expanded.insert(a.to_path_buf());
        }
    }

    pub(crate) fn new_note(&mut self) {
        let dir = self.base_dir();
        let mut i = 0;
        let path = loop {
            let name = if i == 0 {
                "Untitled.md".to_string()
            } else {
                format!("Untitled {i}.md")
            };
            let p = dir.join(name);
            if !p.exists() {
                break p;
            }
            i += 1;
        };
        if let Err(e) = fs::write(&path, "") {
            self.flash(format!("Can't create note: {e}"));
            return;
        }
        self.refresh();
        self.open(path);
        self.focus_title = true;
    }

    pub(crate) fn create_folder(&mut self, name: &str) {
        let name = name.trim();
        if name.is_empty() || name.contains(['/', '\\']) || name.starts_with('.') {
            self.flash("Invalid folder name");
            return;
        }
        let dir = self.base_dir().join(name);
        if dir.exists() {
            self.flash(format!("\"{name}\" already exists"));
            return;
        }
        if let Err(e) = fs::create_dir(&dir) {
            self.flash(format!("Can't create folder: {e}"));
            return;
        }
        self.refresh();
        self.expand_to(&dir);
        self.expanded.insert(dir);
    }

    /// Rename the open note to the inline title if it was edited.
    pub(crate) fn commit_title(&mut self) {
        if self.current.is_some() && self.title_edit != self.current_title() {
            let t = self.title_edit.clone();
            self.rename_current(&t);
        }
    }

    pub(crate) fn rename_current(&mut self, new_name: &str) {
        if let Some(old) = self.current.clone() {
            // notes stay `.md`, canvases `.canvas`
            let ext = old.extension().map_or("md".into(), |x| x.to_string_lossy());
            let new_name = new_name.trim().trim_end_matches(&format!(".{ext}"));
            let new = old.with_file_name(format!("{new_name}.{ext}"));
            if new_name.is_empty() || new_name.contains(['/', '\\']) {
                self.flash("Invalid note name");
            } else if new != old && new.exists() {
                self.flash(format!("\"{new_name}\" already exists"));
            } else if new != old {
                self.save();
                let refs = self.find_references();
                match fs::rename(&old, &new) {
                    Ok(_) => {
                        self.remap_paths(|p| Some(rebase(p, &old, &new).unwrap_or(p.into())));
                        self.cloud_moved(&old, &new);
                        self.refresh();
                        self.references_moved(refs, &old, &new);
                    }
                    Err(e) => self.flash(format!("Rename failed: {e}")),
                }
            }
        }
        self.title_edit = self.current_title();
    }

    pub(crate) fn current_title(&self) -> String {
        self.current
            .as_ref()
            .and_then(|p| p.file_stem())
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    pub(crate) fn find_note(&self, target: &str) -> Option<PathBuf> {
        find_note(&self.notes, target).map(|n| n.path.clone())
    }

    /// Open the note a `[[target]]` or `[text](target.md)` link in the open note means in a new
    /// tab, creating it if missing.
    pub(crate) fn open_note_link(&mut self, target: &str, wiki: bool) {
        let (vault, dir) = (&self.vault, self.base_dir());
        let path = if wiki {
            self.find_note(target)
                .or_else(|| new_note_path(vault, &dir, target))
        } else {
            linked_note(vault, &dir, target)
        };
        let Some(path) = path else {
            self.flash(format!("Can't make a note named \"{target}\""));
            return;
        };
        if !path.exists() {
            if let Err(e) = create_note(&path) {
                self.flash(format!("Can't create note: {e}"));
                return;
            }
            self.refresh();
        }
        self.open_new_tab(path);
    }

    pub(crate) fn toggle_bookmark(&mut self) {
        let Some(cur) = self.current.clone() else {
            return;
        };
        if self.bookmarks.contains(&cur) {
            self.bookmarks.retain(|b| b != &cur);
        } else {
            self.bookmarks.push(cur);
        }
        save_paths("bookmarks", &self.bookmarks);
    }

    /// Rewrite every remembered path: open note and PDFs, tabs + their history, bookmarks.
    /// `f` returns the new path, or `None` to forget it (deleted file).
    fn remap_paths(&mut self, f: impl Fn(&Path) -> Option<PathBuf>) {
        let map = |v: &mut Vec<PathBuf>| *v = v.iter().filter_map(|p| f(p)).collect();
        for t in &mut self.tabs {
            t.path = t.path.as_deref().and_then(&f);
            map(&mut t.back);
            map(&mut t.fwd);
        }
        map(&mut self.bookmarks);
        self.remap_pdfs(&f);
        self.current = self.current.as_deref().and_then(&f);
        self.cursor_note = self.cursor_note.as_deref().and_then(&f);
        self.cursors = std::mem::take(&mut self.cursors)
            .into_iter()
            .filter_map(|(k, c)| Some((f(&k)?, c)))
            .collect();
        if let Some((Pick::Image(note), _)) = &mut self.picking
            && let Some(p) = f(note)
        {
            *note = p;
        }
        save_paths("bookmarks", &self.bookmarks);
    }

    pub(crate) fn delete_file(&mut self, path: &Path) {
        if let Err(e) = fs::remove_file(path) {
            self.flash(format!("Delete failed: {e}"));
            return;
        }
        if self.current.as_deref() == Some(path) {
            // nothing left to save; tabs showing it become empty "New tab"s
            self.dirty = false;
            self.buffer.clear();
        }
        self.remap_paths(|p| (p != path).then(|| p.to_path_buf()));
        self.cloud(Job::Delete {
            vault: self.vault.clone(),
            path: path.to_path_buf(),
        });
        self.title_edit = self.current_title();
        self.refresh();
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        self.flash(format!("Deleted {name}"));
    }

    /// Move a file or folder `src` into the folder `dest_dir`.
    pub(crate) fn move_item(&mut self, src: &Path, dest_dir: &Path) {
        self.save();
        // downloaded notes stay with their download: elsewhere they'd be uploaded as our own
        let of = |p: &Path| crate::cloud::download_of(&self.vault, p).map(|d| d.0);
        if of(src) != of(&dest_dir.join("_")) {
            self.flash("Downloaded notes can't be moved out of their folder, nor others in");
            return;
        }
        let refs = self.find_references();
        let dest = match move_path(src, dest_dir) {
            Ok(Some(d)) => d,
            Ok(None) => return, // dropped where it already is
            Err(e) => {
                self.flash(e);
                return;
            }
        };
        // keep open notes, history, bookmarks and expanded folders pointing at the new place
        self.remap_paths(|p| Some(rebase(p, src, &dest).unwrap_or(p.into())));
        self.cloud_moved(src, &dest);
        self.expanded = self
            .expanded
            .iter()
            .map(|p| rebase(p, src, &dest).unwrap_or(p.clone()))
            .collect();
        self.expanded.insert(dest_dir.to_path_buf());
        self.title_edit = self.current_title();
        self.refresh();
        let name = dest.file_name().unwrap_or_default().to_string_lossy();
        self.flash(format!("Moved {name}"));
        self.references_moved(refs, src, &dest);
    }

    /// Mirror a rename/move of a file or folder in the cloud: upload the new paths, delete the old.
    fn cloud_moved(&self, old: &Path, new: &Path) {
        let files = if new.is_dir() {
            vault_files(new)
        } else {
            vec![new.to_path_buf()]
        };
        for f in files {
            self.cloud_push(&f);
            if let Some(o) = rebase(&f, new, old) {
                self.cloud(Job::Delete {
                    vault: self.vault.clone(),
                    path: o,
                });
            }
        }
    }

    pub(crate) fn toggle_search(&mut self) {
        if self.search.open {
            self.search.open = false;
        } else {
            self.search.open = true;
            self.search.query.clear();
            self.search.sel = 0;
            self.search.focus = true;
            self.search.last_query = None;
        }
    }

    pub(crate) fn pal(&self) -> &'static Palette {
        &DARK
    }

    /// Global keyboard shortcuts (consumed before any widget sees them), most of them the
    /// user's keybinds (`crate::keybinds`, changed in Help). Also list them in the README.
    fn shortcuts(&mut self, ctx: &egui::Context) {
        use egui::Modifiers as M;
        let in_note = ctx.memory(|m| m.has_focus(editor::editor_id())) && !self.reading();
        let k = ctx.input_mut(|i| self.keybinds.pressed(i, in_note));
        let [
            save,
            new,
            search,
            tab,
            close,
            back,
            fwd,
            prev,
            next,
            sidebar,
            read,
            find,
            find_alt,
            open_folder,
            pdfs,
            web_link,
            math,
        ] = k;
        if pdfs {
            self.toggle_pdfs();
        }
        const NUMBERS: [Key; 9] = [
            Key::Num1,
            Key::Num2,
            Key::Num3,
            Key::Num4,
            Key::Num5,
            Key::Num6,
            Key::Num7,
            Key::Num8,
            Key::Num9,
        ];
        let number = ctx.input_mut(|i| {
            let n = NUMBERS.iter().position(|k| i.consume_key(M::ALT, *k))?;
            // it also arrives as a typed digit
            let digit = (n + 1).to_string();
            i.events
                .retain(|e| !matches!(e, egui::Event::Text(t) if *t == digit));
            Some(n)
        });
        match number {
            Some(n) if self.pdf_focus => self.switch_pdf(n),
            Some(n) => self.switch_tab(n),
            None => {}
        }
        if web_link {
            self.open_web_link(ctx);
        }
        // inserted at the cursor
        if math {
            self.math_picker = Some(Default::default());
        }
        if open_folder {
            self.pick_vault(ctx);
        }
        if find_alt && self.keybinds.keys[12].logical_key == Key::Space {
            // Alt+Space also arrives as a typed space
            ctx.input_mut(|i| {
                i.events
                    .retain(|e| !matches!(e, egui::Event::Text(t) if t == " "))
            });
        }
        if find || find_alt {
            self.open_find(ctx);
        }
        if read {
            self.toggle_reading();
        }
        let n = self.tabs.len();
        if save {
            self.commit_title();
            self.save();
            self.flash("Saved");
        }
        if new {
            self.new_note();
        }
        if search {
            self.toggle_search();
        }
        if tab {
            self.new_tab();
        }
        if close {
            self.close_tab(self.active);
        }
        if back || fwd {
            self.step_history(back);
        }
        if next {
            self.switch_tab((self.active + 1) % n);
        }
        if prev {
            self.switch_tab((self.active + n - 1) % n);
        }
        if sidebar {
            self.sidebar_open = !self.sidebar_open;
        }
    }

    /// Obsidian-style status corner: word count plus the latest message.
    fn status_corner(&self, ui: &egui::Ui) {
        let p = self.pal();
        let mut parts = vec![];
        if self.status_at.elapsed() < Duration::from_secs(STATUS_SECS) && !self.status.is_empty() {
            parts.push(self.status.clone());
            ui.ctx()
                .request_repaint_after(Duration::from_secs(STATUS_SECS));
        }
        if self.current.is_some() {
            let words = self.buffer.split_whitespace().count();
            let chars = self.buffer.chars().count();
            parts.push(format!("{words} words  {chars} characters"));
        }
        if parts.is_empty() {
            return;
        }
        let lift = self.status_lift(ui.ctx());
        let painter = ui.painter();
        let max_w = ui.max_rect().width() - 40.0;
        let galley = widgets::truncated(ui, &parts.join("   ·   "), 12.0, p.muted, max_w);
        let rect = egui::Rect::from_min_size(
            ui.max_rect().right_bottom() - galley.size() - egui::vec2(20.0, 10.0),
            galley.size(),
        )
        .expand2(egui::vec2(10.0, 5.0))
        .translate(egui::vec2(0.0, -lift));
        painter.rect(
            rect,
            egui::CornerRadius {
                nw: 6,
                ne: 0,
                sw: 0,
                se: 0,
            },
            p.panel,
            Stroke::new(1.0, p.border),
            egui::StrokeKind::Inside,
        );
        painter.galley(rect.min + egui::vec2(10.0, 5.0), galley, p.muted);
    }
}

impl eframe::App for Notefy {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let p = self.pal();
        // while a keybind is recorded its keys are the new keybind, not an action
        if self.guide.is_none() && self.keybinds.recording.is_none() {
            self.shortcuts(&ctx);
        }
        self.cloud_events(&ctx);
        self.picked(&ctx);
        self.files_changed();

        // load the model only once the window is up (a search before that starts it anyway)
        if let Some(at) = self.index_at {
            let now = Instant::now();
            if now >= at {
                self.index_at = None;
                self.index_notes();
            } else {
                ctx.request_repaint_after(at - now);
            }
        }

        self.live_update(&ctx);
        // autosave after 1s idle
        if self.dirty {
            if self.last_edit.elapsed() > Duration::from_millis(1000) {
                self.save();
            } else {
                ctx.request_repaint_after(Duration::from_millis(250));
            }
        }

        if self.guide_due {
            self.open_guide(&ctx);
        }
        if self.guide.is_some() {
            self.guide_view(ui);
            return;
        }

        // narrow window: give the note the room (the sidebar can still be opened by hand)
        let win_w = ui.available_width();
        if (win_w < NARROW) != self.narrow {
            self.narrow = !self.narrow;
            if self.narrow {
                self.auto_hidden = std::mem::take(&mut self.sidebar_open);
            } else if std::mem::take(&mut self.auto_hidden) {
                self.sidebar_open = true;
            }
        }

        // the panel may close itself (dragged shut); the hide button sets the field directly
        let before = self.sidebar_open;
        let mut open = before;
        egui::Panel::left("sidebar")
            .resizable(true)
            .default_size(290.0)
            .size_range(200.0..=(win_w - 320.0).clamp(200.0, 520.0))
            .frame(egui::Frame::new().fill(p.panel))
            .show_collapsible(ui, &mut open, |ui| self.sidebar(ui));
        if open != before {
            self.sidebar_open = open;
        }

        self.pdf_pane(ui);

        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(p.bg))
            .show(ui, |ui| {
                self.page = ui.max_rect();
                egui::Panel::top("tab-strip")
                    .exact_size(40.0)
                    .show_separator_line(false)
                    .frame(egui::Frame::new().fill(p.panel))
                    .show(ui, |ui| self.tab_strip(ui));
                egui::Panel::top("nav-bar")
                    .exact_size(36.0)
                    .show_separator_line(false)
                    .frame(
                        egui::Frame::new()
                            .fill(p.bg)
                            .inner_margin(Margin::symmetric(12, 0)),
                    )
                    .show(ui, |ui| self.nav_bar(ui));
                if self.view() == Some(View::Graph) {
                    self.graph_view(ui);
                } else if self.view() == Some(View::Todo) {
                    self.todo_view(ui);
                } else if self.view() == Some(View::Canvas) {
                    self.canvas_view(ui);
                } else if self.view() == Some(View::Code) {
                    self.code_view(ui);
                } else if self.view() == Some(View::Companion) {
                    self.companion_view(ui);
                } else if self.current.is_some() {
                    if self.find_bar {
                        egui::Panel::top("find-bar")
                            .exact_size(36.0)
                            .frame(
                                egui::Frame::new()
                                    .fill(p.panel)
                                    .inner_margin(Margin::symmetric(12, 0)),
                            )
                            .show(ui, |ui| self.find_bar(ui));
                    }
                    self.editor(ui);
                } else {
                    self.empty_tab(ui);
                }
                self.status_corner(ui);
            });

        self.preview_popup(&ctx);
        self.web_link_popup(&ctx);
        self.delete_dialog(&ctx);
        self.references_dialog(&ctx);
        self.new_folder_dialog(&ctx);
        self.search_popup(&ctx);
        self.source_dialog(&ctx);
        self.update_dialog(&ctx);
        self.share_dialog(&ctx);
        self.downloads_dialog(&ctx);
        self.invite_dialog(&ctx);
        self.help_dialog(&ctx);
        self.math_picker(&ctx);
        self.export_dialog(&ctx);
        self.settings_dialog(&ctx);
    }

    fn on_exit(&mut self) {
        self.commit_title();
        self.save();
    }
}

const WELCOME: &str = r#"A tiny, fast, **Markdown-first** notes app written in Rust.

## Shortcuts
- `Ctrl+N` — new note, `Ctrl+O` — open another folder, `Ctrl+S` — save (autosave is on, too)
- `Ctrl+Space` — search files and their text, `Ctrl+F` / `Alt+Space` — find in this note
- `Ctrl+T` / `Ctrl+W` — new / close tab, `Ctrl+Tab` — next tab
- `Alt+←` / `Alt+→` — back / forward
- `Ctrl+\` — toggle the sidebar, `Ctrl+E` — reading mode
- Click the title above to rename the note

## Links
Link notes Obsidian-style: type `[[` to pick a note, e.g. [[Ideas]]. **Click** it to open it in a new tab, **Ctrl+click** to preview. `Ctrl+K` adds a link to a website.

Markdown renders *live* as you type: **bold**, *italic*, `code`, ~~strike~~, ==highlight==, math $e^{i\pi} + 1 = 0$.

- [ ] a task
- [x] a done task

> Notes are plain `.md` files in your vault folder.

```rust
fn main() { println!("hello, notes"); }
```
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn beta_mode_off_closes_the_ai() {
        let root = std::env::temp_dir().join(format!("notefy-beta-{}", std::process::id()));
        let mut app = Notefy::with_vault(root.clone());
        assert!(!app.beta);
        app.set_beta(true);
        app.open_view(View::Companion);
        app.toggle_companion_tab();
        assert!(config_file("beta").exists() && app.companion_shown());
        app.set_beta(false);
        assert!(!config_file("beta").exists() && app.pdfs.is_empty());
        assert!(app.tabs.iter().all(|t| t.view.is_none()));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn tabs_history_rename_delete() {
        let root = std::env::temp_dir().join(format!("notefy-tabs-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let v = root.join("vault");
        fs::create_dir_all(&v).unwrap();
        for n in ["a", "b", "c"] {
            fs::write(v.join(format!("{n}.md")), n).unwrap();
        }
        let mut app = Notefy::with_vault(v.clone());
        let (a, b, c) = (v.join("a.md"), v.join("b.md"), v.join("c.md"));
        assert_eq!(app.current.as_ref(), Some(&a)); // first note opens on start

        // history in one tab
        app.open(b.clone());
        app.step_history(true);
        assert_eq!((app.current.as_ref(), app.buffer.as_str()), (Some(&a), "a"));
        app.step_history(false);
        assert_eq!(app.current.as_ref(), Some(&b));

        // new tab, switch, close
        app.open_new_tab(c.clone());
        assert_eq!((app.tabs.len(), app.active), (2, 1));
        app.open_new_tab(b.clone()); // already open -> switch, no new tab
        assert_eq!((app.tabs.len(), app.active), (2, 0));
        app.close_tab(0);
        assert_eq!((app.tabs.len(), app.active), (1, 0));
        assert_eq!(app.current.as_ref(), Some(&c));

        // unsaved edits survive a tab switch; inline title renames the file
        app.buffer = "edited".into();
        app.dirty = true;
        app.title_edit = "renamed".into();
        app.new_tab();
        let renamed = v.join("renamed.md");
        assert_eq!(fs::read_to_string(&renamed).unwrap(), "edited");
        assert!(!c.exists());
        assert_eq!(app.tabs[0].path.as_ref(), Some(&renamed));
        assert_eq!(app.current, None); // the new tab is empty

        // the board and the graph have a tab each, which notes don't replace
        app.open_view(View::Todo);
        app.open_view(View::Graph);
        assert_eq!((app.tabs.len(), app.active), (4, 3));
        assert!(app.current.is_none() && app.graph.is_some());
        app.open(renamed.clone()); // open already
        assert_eq!((app.tabs.len(), app.active), (4, 0));
        app.open_view(View::Todo); // its tab again
        assert_eq!((app.tabs.len(), app.active), (4, 2));
        app.open(a.clone());
        assert_eq!((app.tabs.len(), app.active), (5, 3));
        assert_eq!(app.current.as_ref(), Some(&a));
        for i in [3, 3, 2] {
            app.close_tab(i);
        }
        assert!(app.tabs.len() == 2 && app.view().is_none());

        // deleting the open note empties its tab and forgets it in history
        app.switch_tab(0);
        app.delete_file(&renamed);
        assert_eq!(
            (app.current.as_ref(), app.tabs[0].path.as_ref()),
            (None, None)
        );
        assert!(app.tabs[0].back.iter().all(|p| p != &renamed));
        assert!(!renamed.exists());

        // closing the last tab leaves one empty tab
        app.close_tab(1);
        app.close_tab(0);
        assert_eq!((app.tabs.len(), app.current.as_ref()), (1, None));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn canvas_tabs_links_rename() {
        let root = std::env::temp_dir().join(format!("notefy-canvas-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let v = root.join("vault");
        fs::create_dir_all(v.join("sub")).unwrap();
        fs::write(v.join("a.md"), "[[Plan.canvas]]").unwrap();
        let mut app = Notefy::with_vault(v.clone());

        // made from the Canvas popup: in `Canvas/`, its own tab, not in the tree, found by links
        app.new_canvas();
        let c = v.join("Canvas/Untitled.canvas");
        assert_eq!((app.tabs.len(), app.view()), (2, Some(View::Canvas)));
        assert!(app.tree.dirs.iter().all(|d| d.name != "Canvas"));
        assert_eq!(app.canvases, [c.clone()]); // what the Canvas section lists
        assert_eq!(
            find_canvas(&v, &v.join("sub"), "Untitled.canvas"),
            Some(c.clone())
        );
        assert!(is_canvas_link("Plan.canvas") && !is_canvas_link("Plan.md"));

        // renaming keeps `.canvas`; the buffer (its file as read) is never saved over it
        fs::write(&c, r#"{"items":[]}"#).unwrap();
        app.title_edit = "Plan".into();
        app.dirty = true;
        app.commit_title();
        let plan = v.join("Canvas/Plan.canvas");
        assert_eq!(app.current.as_ref(), Some(&plan));
        app.switch_tab(0);
        assert_eq!(fs::read_to_string(&plan).unwrap(), r#"{"items":[]}"#);

        // a link opens its tab again instead of a second one
        app.open_canvas_link("Plan.canvas");
        assert_eq!(
            (app.tabs.len(), app.active, app.view()),
            (2, 1, Some(View::Canvas))
        );
        // a note opened from a canvas gets another tab
        app.open(v.join("a.md"));
        assert_eq!((app.tabs.len(), app.active), (2, 0));
        fs::remove_dir_all(&root).unwrap();
    }
}
