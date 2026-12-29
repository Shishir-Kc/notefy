# Notefy — guide for contributors and AI agents

Obsidian-style Markdown notes app in Rust, built on `eframe`/`egui` 0.37 (immediate mode:
the whole UI is redrawn every frame from `Notefy`'s state). Notes are plain `.md` files in
a "vault" folder.

## Commands

```sh
cargo run -- ~/notes   # run against a folder (default: last used, else ~/Notefy; a CLI path is not remembered)
dev/share-local.sh     # sharing test: local B2 mock + Worker + Notefy (vault dev/vault, bucket files in dev/.local-b2)
NOTEFY_UPDATE_DEMO=1 cargo run -- dev/vault   # shows the update card (downloads for real, installs nothing)
cargo test             # unit tests, incl. UI ones that feed egui simulated input
cargo fmt              # always format before committing
cargo clippy           # keep it warning-free (two old `manual_strip` ones in live.rs are known)
```

## Module map

| File | What lives there |
|---|---|
| `src/main.rs` | Entry point only: picks the vault path, starts eframe. |
| `src/app/mod.rs` | `Notefy` struct (all app state), tabs + per-tab history (`load`, `open`, `step_history`, `switch_tab`, `open_new_tab`, `close_tab`), notes/folders (new, rename, move, delete, bookmarks), shortcuts, the per-frame `ui()` layout. |
| `src/app/editor.rs` | Inline title + live-preview editor: `[[` suggestion popup, link click (new tab, PDFs in the pane) / Ctrl+click (preview), insert at cursor, image insert, tables (`draw_tables`: grids, and the rows with wrapping cells, which `live::layout` hides, cell by cell; whatever draws a `live::layout` must call it, as AI answers and previews do), empty "New tab" page. |
| `src/app/header.rs` | Tab strip (a note dropped on + opens in a new tab); nav bar (back/forward, breadcrumb, reading-mode and bookmark toggles, ⋯ menu with Insert image/table and Delete). |
| `src/app/sidebar.rs` | View switcher (files/search/bookmarks), tree toolbar, file tree with drag-and-drop, bookmarks list, vault switcher with the version and the settings gear. |
| `src/app/graph.rs` | Graph view of `[[links]]` and linked PDFs (force layout, pan/zoom, click to open), in a tab of its own. |
| `src/app/canvas.rs` | Canvas tab: a `.canvas` file (JSON) of pen strokes, lines, arrows, boxes, ellipses, text; select/move, Delete, Ctrl+Z, pan/zoom. Saved on every change. Never in the file tree: listed and made (in `<vault>/Canvas/`) by the sidebar's Canvas section (`SideView::Canvas`), opened by `[[Name.canvas]]` (`vault::find_canvas`) in a tab of its own (`View::Canvas`, path = the file). Spaces (S): named dashed frames; `![[Name.canvas#Space]]` alone on a line draws that space in the note (`live::canvas_embed` leaves the row, `draw_embeds` paints it, a click opens the canvas fitted to it). |
| `src/app/code.rs` | Code blocks in notes, drawn as editor panels (background in a shape slot reserved under the text, header = opening fence, line numbers in `live::CODE_GUTTER`): ▶ Run / ⤢ Open on runnable ones, its output painted in the room `live::layout` leaves on the closing fence's row (`code_gaps`; none while that line is edited). The code tab (`View::Code`, path = the file): line numbers, colors (`live::code_spans`), Tab/Shift+Tab, Ctrl+/ (the language's comment), auto-indent (after `:` / `{`), Ctrl+Enter runs, output panel; saving puts the code back into the note it was opened from (`code_note`). |
| `src/app/companion.rs` | "Notefy AI" tab (`View::Companion`, AI button above the file tree): provider, model and mode (`Access`) pickers, `@` file tags (`companion_mentions`), Allow / Deny cards for Claude Code's permission requests in Ask mode (`Request`, `Running::answer`), the chat, history (the sidebar's Vault | Chat history switch, shown while this tab is open, `side_chats`, drawn by `companion_history`: New chat and the vault's past chats, kept after each answer in `<vault>/.notefy/companion/chats/<ms>.json`, `companion::save_chat`; grouped in sessions (`sessions.json`), a right-click keeps a chat or session forever / N days, or moves it; temporary chats: those unused for `Settings::auto_delete` hours (30 days; off = kept) are deleted by `list_chats` unless kept (`Keep`, `expired`); the gear opens Settings, whose AI part is `ai_settings` (provider, model, mode, temporary chats, each provider's sign-in: no API key is ever stored); switching vaults starts a new chat), Stop, Save as note (`Companion/<question>.md`, the only write, on a click) and Copy. Answers are drawn with `live::layout` like a note (`answer_ui`); a clicked link opens an existing note or file in a new tab and never creates one (`companion_link`). the same chat is also a tab of the PDF pane (`Pane::Chat`, `toggle_companion_tab`, opened by the AI button in the PDF tab strip, drawn by `pdf_pane` via `companion_ui`); `companion_send` names the PDFs open there (`Ask::open_pdfs`). Polls `crate::companion` events each frame. |
| `src/app/todo.rs` | TO-DO board (three columns, Ctrl+V adds, drag moves), in a tab of its own. |
| `src/app/references.rs` | "Update references?" popup after a rename or move (the answer can be remembered: `update_references`). |
| `src/app/settings.rs` | Settings window (gear in the sidebar's vault row, and above the chat history): live typing (`live_typing`), beta mode, and with it Notefy AI's part (`ai_settings` in `companion.rs`). A new setting goes here. |
| `src/app/share.rs` | Share dialog (note or whole vault, link or access code, read-only on the web; "Allow editing" = downloaders may send reviews, checked by the Worker) and applying cloud events, incl. edits (reviews, web edits from older versions; taken if our copy is unchanged, else saved as `<name> (web edit).md`). |
| `src/app/downloads.rs` | Downloads dialog: copy a share link's notes to `<vault>/Downloads/`, send edits of them for review, accept/reject reviews of our notes (`take_edit` in `share.rs`). |
| `src/app/source.rs` | Source popup: the vault's PDFs by name, adding one (copied to `<vault>/Source/`). PDFs are never in the file tree. |
| `src/app/pdf_pane.rs` | PDF pane beside the note: tabs (PDFs, websites, and the AI Companion chat as `Pane::Chat`), scroll, zoom, right-drag, text selection; asks `pdf.rs` for one visible page at a time. |
| `src/app/web_pane.rs` | Websites in the same pane (`Pane::Web`): draws the browser's pictures, forwards mouse and keys, keeps the tab on the linked page. YouTube videos open as the embedded player (`live::youtube_embed`). |
| `src/app/guide.rs`, `docs/guide.html` | Animated user guide (one HTML file, built in), over the whole window on the first start and from Help. Shown by `browser.rs`, else the desktop's browser. |
| `src/app/images.rs` | Images in notes: `![alt](file)` alone on a line (`live::images`), files of the vault only (`vault::find_image`), decoded on a worker thread, painted in the room `live::layout` leaves. Web addresses and SVG stay text. Uploaded by `insert_image` when the cloud is on, and with a shared note (`cloud::with_images`); its link shows only the images in it (`noteImages` in `share.ts`). |
| `src/app/export.rs` | "Export to PDF…" (⋯ menu): draws the open note with `editor()` in an egui context of its own (reading mode, `exporting` = no buttons), shows the finished file in a `PdfPane`, saves it (`Pick::Export`). |
| `src/app/invite.rs` | Invitation code dialog (turns the cloud on); its entry points show only while the cloud is off. |
| `src/app/dialogs.rs` | Ctrl+Space search modal (notes, and PDFs by name), delete confirmation, "New folder" prompt. |
| `src/app/web_link.rs` | "Add link" popup (Ctrl+K) at the cursor: text and URL, or only the URL for selected words. |
| `src/app/find.rs` | Find bar (Ctrl+F / Alt+Space) for the open note. |
| `src/app/help.rs` | Help modal (shortcuts, math expression docs) and the "Insert math expression" search. |
| `src/app/widgets.rs` | Shared widgets: `icon_button`, `truncated` labels, the `tabs` strip of notes and PDFs. |
| `src/live.rs` | Markdown → styled `LayoutJob` (no egui widgets), link detection (`link_at`, `link_query`). Pure functions, well tested. |
| `src/tasks.rs` | The to-do list: `<vault>/.notefy/tasks.md`, names unique so `{name}` in a note (`live.rs` underlines it by status) means one task. No UI. |
| `src/export.rs` | That drawing (`Sheet`) → PDF, on the PDF viewer's worker thread: page breaks between text rows, egui's triangles painted into one picture per page, an invisible text layer (glyphless Type 3 fonts). No UI. |
| `src/math.rs` | LaTeX formulas (`$…$`, `$$…$$`) → cached textures via RaTeX. `live.rs` hides the source and leaves a gap, `editor.rs` (`draw_formulas`) paints over it. |
| `src/math_ref.rs` | The math expression list (`assets/math.txt`) and its search. A test typesets every entry. |
| `src/vault.rs` | Disk side: `scan_dir` (tree + note list), `watch` (files changed from outside), `move_path`, `search_notes`, where links lead (`find_note`, `linked_note`, `new_note_path`, `find_pdf`), PDFs (`find_pdfs`, `add_source`). No UI. |
| `src/references.rs` | Links that follow what they lead to: resolved before a rename, rewritten so they lead there again, checked by resolving. No UI. |
| `src/cloud.rs` | Worker thread talking to `backend/`: uploads on save/rename/move/delete, pulls web edits on open, share-link API. Off until `redeem` swaps an invitation code for `~/.config/notefy/cloud` (token + API addresses, 0600). No UI. |
| `src/browser.rs` | Runs the installed Chromium headless (DevTools protocol over a pipe) for `web_pane.rs`; Linux only, `None` elsewhere. No UI. |
| `src/gestures.rs` | Touchpad pinch on Wayland (winit only passes it on macOS): a listener on winit's own Wayland connection (pointer-gestures protocol), dispatched on the UI thread by `take_pinch`, which feeds the PDF pane's zoom. Never a second thread reading that connection (it crashed the app). No UI. |
| `src/code.rs` | Code blocks as files: `<vault>/codes/<language>/<name>` (name after the language in the fence, else `<note> <k>.<ext>`, k counted per language; untrusted, so a bare file name), written on save (`store`), edits put back (`put_back`); running them on threads (`run`: `python3 -u file.py`, or `java File.java`, Java 11+'s single-file launch, compiled in memory, the first class must hold `main`), what is typed in its terminal to its `input()` / `Scanner` (`Run::send`), output shown like a terminal (`push_output`: \r, \r\n, colors dropped); common indent stripped (`dedent`); the code tab's indent/comment/new-line edits. The languages that run are `LANGS` (Python, Java): a new one is a `Lang` there, its file name in `live::fence_info` and its colors in `live::code_spans`. No UI. |
| `src/pdf.rs` | Opens a PDF, draws its pages and reads their text (hayro) on a worker thread. No UI. |
| `src/app/updates.rs` | Update card in the corner of the note: now / later, then the progress; the end is told there or by the desktop. |
| `src/update.rs` | Auto-update (installed copies only): finds and downloads a newer release, runs the bundled install script on it. The tag must match the version in `Cargo.toml`. No UI. |
| `src/companion.rs` | The AI companion's engine: `Provider` (Ollama, Claude Code `claude -p`, OpenCode `opencode run`), `detect` (with each provider's models, `Found::models`: Ollama's, Claude Code's aliases, `opencode models`), `ask` on a worker thread (child process killed when `Running` drops), stream parsers per provider (`parse_claude`, `parse_opencode`, `parse_ollama`), the flags per mode, `Access` (`claude_args`: Read = `--tools Read,Glob,Grep` + `dontAsk`, reads allowed only as `Read(./**)` (the vault; Ask mode refuses file tools outside it without asking, `outside_vault`), Edit = + `Edit,Write,Bash` with `dontAsk` and rules `Edit(./**)`, `Bash(mkdir:*)`, `Bash(mv:*)` (Claude Code holds them to the vault), Ask = `manual` + the same rules (never `acceptEdits` where there is Bash: it runs `rm` in the vault unasked); a follow-up restates the current mode (`prompt`) + `--permission-prompt-tool stdio`, its `control_request`s answered on stdin, YOLO = `bypassPermissions`; always `--setting-sources user`; `opencode_config`: a `notefy` agent whose permissions follow the mode, files limited to the vault except in YOLO, and no commands but in YOLO (`opencode run` can't ask, and a command's paths aren't held to the vault); instead it writes `notefy-folder:` / `notefy-move:` lines, which Notefy takes out of the answer (`take_file_ops`) and shows as cards; a click does them through `move_item` (`file_op` in `app/companion.rs`: `in_vault` + `vault_holds`, never over a file, out of the vault or through a symlink); OpenCode runs in the empty `opencode_dir()` with `OPENCODE_DISABLE_PROJECT_CONFIG`, never in the vault, because OpenCode loads `.opencode` plugins, which are code, from where it runs), a local model's context (`pick_context`), PDF text kept in `.notefy/companion/pdf-text/` (`update_pdf_texts`, via `pdf::read_text`). Notefy itself never writes to the vault except that cache and `save_answer`; the AI may, by the mode. Keys and logins stay with the user's CLIs. No UI. |
| `src/semantic.rs` | Meaning-based search: EmbeddingGemma (via `fastembed`) on a worker thread, index saved to `<vault>/.notefy/embeddings.bin`. No UI. |
| `src/theme.rs` | Palette (`DARK`: `bg` page, `panel` sidebar/tab strip, `surface` hover), egui style, bundled fonts, `icon::*` (Codicons from the Nerd Font). |
| `backend/` | Cloudflare Worker (TypeScript): invitation codes and per-user tokens in D1, hashes only (`auth.ts`); vault files in Backblaze B2 at `<user>/<vault>/<path>` (`b2.ts`), B2 keys never leave the Worker, share links in KV + the public viewer, server-rendered; the only script let in (nonce) is our `assets/live.js`, formulas by KaTeX with the rules of `live::math_at` (`share.ts`); downloads and reviews (D1), only with a token (`download.ts`); live view: what the owner types (`live_update` in `app/share.rs`, 300 ms apart while a page is open, else a question every 3 s) goes through a Durable Object per link and note to the open pages, which type it out; never stored (`live.ts`); routes in the `index.ts` header. `npm test`, `npm run check`, `npm run deploy`, `notefy-invite` = `npm run invite` (make codes). |
| `.github/workflows/release.yml`, `assets/install.*` | A pushed tag `v*` builds Linux + Windows and publishes a GitHub release; the install scripts (served by the Worker) download the latest one. |
| `src/keybinds.rs` | The user's keybinds: `ACTIONS` (name, label, default keys), loaded from / saved to `~/.config/notefy/keybinds`, matched exactly (`consume`). Edited on Help's shortcuts page (`help.rs`), used by `Notefy::shortcuts`. A new global shortcut goes in `ACTIONS`. No UI. |
| `src/config.rs` | Tiny files in `$XDG_CONFIG_HOME/notefy/` (vault path, recent searches, bookmarks, flags). |

UI submodules each add `impl Notefy { ... }` blocks, so all state is `self.<field>`.
Keep that pattern: new UI piece → new file in `src/app/`, methods on `Notefy`.

## Rules that are easy to break

- **`live::layout` must reproduce the source text exactly** (`job.text == src`). Hidden
  markdown markers are drawn tiny/transparent, never removed, otherwise cursor positions
  drift. The `layout_preserves_text` test guards this; extend it when adding syntax.
- **Reveal rules:** line markers (`#`, `>`, …) show on the cursor's line (`reveal`); inline ones
  (bold, code, links, math…) only when the cursor/selection touches them (`cursor`, bytes). Clicking a collapsed link opens
  it (judged at the press, which moves the cursor there); clicking one the cursor was already in just edits it (`editor()` click handler).
  Reading mode (`Tab::reading`) disables both reveals and hands the `TextEdit` a `&str`
  (read-only buffer), so clicks still give a cursor for link hit-testing.
- **Char vs byte offsets:** egui cursors are char indices, Rust string slicing is bytes.
  Convert with `editor::char_to_byte`. Non-ASCII notes will panic if you mix them up.
- **Key handling order:** popups that steal keys (Enter, arrows, Esc) must
  `consume_key` *before* the `TextEdit` is shown in the same frame (see `editor()`).
- **Popups/modals (`egui::Area`, `Modal`) lay out inside last frame's size**, so a
  `ScrollArea` in one never grows when its content does. Give it an explicit height from
  the content (`max_height(h).min_scrolled_height(h)`), like `search_popup` does.
- **Never block the UI thread** (file pickers, network): the desktop reports the app as not
  responding. Pickers go through `pick`/`picked`.
- **Don't call `live::layout` inside `fonts_mut`**: it may typeset formulas, which deadlocks.
- **Never mutate `self` while a borrow from a UI closure is live** — collect the action
  (e.g. `pending_link`, `chosen`, `to_open`) and apply it after the closure.
- **Tabs:** the graph and the TO-DO board are tabs with a `view` and no note (`open_view`); opening a
  note from one uses another tab. `tabs` is never empty and `current == tabs[active].path`. Only `load()` changes
  the open note — go through `open`/`switch_tab`/`step_history`/`close_tab`, outside `mod.rs` never set
  `current` by hand. Anything that renames, moves or deletes files must call
  `remap_paths` so tabs, their history, bookmarks and open PDFs follow (see `rename_current`,
  `move_item`, `delete_file`). `tabs_history_rename_delete` tests this.
- **Inline title:** `title_edit` is committed (= file rename) by `commit_title()`, which
  `load()` calls first — so switching notes never loses a half-typed title.
- Never overwrite a user's file on move/rename (`move_path` refuses; keep it that way), nor when a
  link creates a note (`create_note`) or a PDF is added (`add_source`). Link targets are untrusted:
  `vault::inside` keeps new notes in the vault.
- **Code fences** are ``` or ~~~ (`live::is_fence`): anything that skips code blocks must use it.
- **Missing notes:** `[[Name]]` and `[text](Name.md)` create next to the linking note;
  `[[Folder/Name]]` starts at the vault, because that is how `find_note` looks it up.
- **PDFs** are in `pdfs` (shown: `pdf_at`), never in the tree or `notes`. Change them through
  `open_pdf`/`switch_pdf`/`close_pdf`/`remap_pdfs`. `PdfPane::offset` is the truth for scrolling, the
  `ScrollArea` is shared by the tabs (`fresh` restores it). Files are untrusted: all hayro calls run
  in `safely` on the worker.
- **Downloaded notes** (a `.notefy-download` file in their folder, `cloud::download_of`) are never uploaded or shared
  (`Api::push`), nor moved out of it (`move_item`); they only go to their owner as reviews,
  if the link has `edit`.
- **Websites:** pictures are acknowledged by the UI, which is what keeps the browser from sending more
  than is drawn; only the shown tab casts. Only `live::is_web_link` addresses are opened, and a tab
  never leaves its link's page: `going` (loads), `at` (history API, caches), new tabs closed in `browser.rs`. After a change:
  `cargo test -- --ignored website` (real browser).
- **Alt+number** needs `pdf_focus` (is the mouse on the PDFs, and not typing?), and must eat the
  digit that arrives as text with it.
- **A hidden window isn't drawn** (Wayland): no frame runs, so state set in `ui()` goes stale. What
  must happen then (the end of an update) is done by the worker thread.
- **Releases:** bump `Cargo.toml`, commit, push tag `v<same version>` (CI checks), wait for the
  release, then `npm run deploy` in `backend/` so the install scripts on the website match. The
  updater runs the script bundled in the *installed* version, so a broken one can't fix itself.
- **Beta mode** (`beta`, a config flag; toggle in Settings, `set_beta`): every way into Notefy AI must be behind it, and turning it off closes what it opened.
- **AI companion modes** (`Access`): it reads only unless the user picked another mode, and a local model always only reads. Writes stay inside the vault except in YOLO, the only mode that passes `--auto` to OpenCode or `bypassPermissions` to Claude Code (`claude_modes` and `opencode_is_read_only` guard this). Never run OpenCode with the vault as its folder, and never store an API key: it uses the user's own Claude Code / OpenCode login.
- Saving: `open()` saves the current note first; autosave fires 1s after the last edit.

## Style

- Small and direct: no traits/abstractions for single uses, no new dependencies for a
  few lines of code.
- Doc-comment (`///`) every struct field and function whose purpose isn't obvious; each
  file starts with a `//!` line saying what it owns.
- Pure logic goes in `live.rs` / `vault.rs` with a unit test; UI code stays in `app/`.
