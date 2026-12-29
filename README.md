<img src="assets/logo.png" width="96" alt="Notefy logo">

# Notefy

A fast, Obsidian-inspired Markdown notes app written in Rust (egui/eframe).
Dark theme: charcoal black with milky-white text.

## Install

Linux (64-bit Intel/AMD):

```sh
curl -fsSL https://notefy.shishirkhatri.com.np/install.sh | sh
```

Windows (PowerShell):

```powershell
irm https://notefy.shishirkhatri.com.np/install.ps1 | iex
```

When there is a new version, Notefy (it looks at launch and every minute) asks whether to update now or later; it runs from the next start.

## Run from source

```sh
cargo run --release            # vault defaults to ~/Notefy
cargo run --release -- ~/notes # or point it at any folder
```

## Features
- **Obsidian-style layout**: sidebar (files / search / bookmarks), browser-style tabs, back/forward + breadcrumb bar, editable inline title, word count in the corner
- **Vault**: open any folder (vault name at the bottom-left) — scanned recursively into a collapsible tree; remembered in `~/.config/notefy/vault`
- **File tree**: new note / new folder (next to the open note), A→Z / Z→A sort, graph view of `[[linked]]` notes and PDFs (in its own tab), collapse/expand all, drag & drop to move, hover trash to delete; Ctrl+click, middle-click or drag a note onto `+` to open it in a new tab
- **Tabs**: each tab has its own back/forward history; `+` opens an empty tab; drag a tab to reorder; middle-click or × closes
- **Live preview editor**: Markdown is styled in place as you type; line markers (`#`, `>`) only show on the line you are editing, inline ones (`**`, links, math) only where the cursor is
- **Math**: LaTeX between `$…$` (in text) or `$$…$$` (own lines), typeset in place; click a formula to edit it. ⋯ → Insert math expression searches 1,000+ expressions (or takes your own LaTeX); Help (? in the sidebar) documents them
- `[[Wiki links]]`: type `[[` for note and PDF suggestions (↑↓, Enter/Tab, Esc); click a link to open it in a new tab (a missing note is created next to the one linking it; `[[Folder/Note]]` starts at the vault), `[text](note.md)` does the same, Ctrl+click to preview it; Ctrl+K adds a web link, to the selected words if there are any
- **TO-DO board** (checklist icon above the file tree, in its own tab): tasks in Open, In progress and Completed; type one or press Ctrl+V to add what you copied (a task per line), drag it to another column. `{task}` in a note (type `{` for suggestions) is underlined in red, yellow or green, by how far the task is. Kept in `.notefy/tasks.md` in the vault, never shared
- **References follow**: renaming or moving a note or folder asks whether to update the links to it (Yes / No, and "Remember my choice", which is kept in `~/.config/notefy/update_references`: delete it to be asked again)
- **Guide**: an animated tour covers the window when Notefy is first opened; `?` → Show the guide plays it again (`docs/guide.html`)
- **Code blocks**: a ```` ```python ```` or ```` ```java ```` block in a note gets ▶ Run, its output and a terminal for what it reads under it, and ⤢ Open to edit it in a code tab (Ctrl+Enter runs). Each block is also a file in `codes/<language>/` in the vault (name it after the language: ```` ```java Hello.java ````). Python needs `python3`; Java needs a JDK, 11 or newer (the file runs with `java Hello.java`, the first class holds `main`)
- **Reading mode** (book icon above a note, Ctrl+E, per tab): the note is read-only and fully rendered; clicking any link opens it in a new tab, Ctrl+click previews it
- **PDFs**: the Source popup (PDF icon in the sidebar) copies them into `Source/` and finds them by name, as does Ctrl+Space; click one, or a `[[file.pdf]]` / `[text](file.pdf)` link, to read it beside the note, each PDF in a tab of its own; drag the edge to resize, Ctrl+scroll to zoom, right-drag to move, left-drag and Ctrl+C to copy text
- **Websites**: click a `[text](https://…)` link to use that page beside the note, in a tab next to the PDFs; the tab stays on it, other links don't open. A YouTube video opens as just its player. Ctrl+click opens your own browser. Needs Chromium, Chrome, Brave, Edge or Vivaldi on Linux (run without a window, with a profile of its own in `~/.local/share/notefy`); elsewhere links open in your browser
- **Downloads** (sidebar, needs an invitation code): paste a share link to get its notes in `Downloads/`; edit them freely, if it was shared with Allow editing, send an edit for review, and the owner accepts or rejects it there
- **Export to PDF** (⋯ menu above a note): shows the finished PDF first, then saves it where you choose. The pages are A4 and look exactly like the note in reading mode (dark background, formulas, tables, code, canvas drawings), and their text can be selected and searched. **Ink saving** in the preview makes it dark text on white paper, for printing
- **Settings** (gear at the bottom of the sidebar): beta mode, keyboard shortcuts and, with beta mode on, everything about Notefy AI: who answers, the model, what it may do, temporary chats and sign-in
- **Beta mode** (in Settings, off by default, remembered): turns on features still being tested, for now Notefy AI. Turning it off closes the chat and stops its answer; past chats are kept
- **Notefy AI** (needs Beta mode; AI icon above the file tree, in its own tab): ask about anything in the vault, its notes, folders, canvases and PDFs. Pick who answers at the top:
  - **Claude (Claude Code)**: Notefy runs your own Claude Code without a window (`claude -p`) in the vault folder, with only its read and search tools, so it opens the notes and PDFs it needs. Install Claude Code and run `claude` once to sign in; Notefy keeps no key or token. Type a model (`sonnet`, `opus`) or leave it empty for your default
  - **OpenCode**: the same through `opencode run`, as its own read-only agent that can only read, search and list inside the vault (not `.env` files). It runs from an empty folder, not the vault, so an `opencode.json` or `.opencode` plugin inside a vault is never loaded. Install OpenCode and run `opencode auth login` once; the model is `provider/model` or your OpenCode default
  - **Local model (Ollama)**: nothing leaves your computer. Run Ollama and pull a model (`ollama pull llama3.2`). A local model can't open files, so Notefy gives it the list of files and the notes and PDF pages that share the most words with your question (and the note you have open)
  - Answers are drawn like your notes (bold, lists, code, math), and a [[link]] in an answer opens that note in a new tab. A link to a note that doesn't exist opens nothing and creates nothing
  - **Where your PDFs are**: the AI button at the end of the PDF tabs opens the same chat as a tab among the PDF tabs, in the area where PDFs show, so the note and the chat are side by side and the PDFs are a click away. The companion knows which note and PDFs are open, so "this PDF" means one of them. Pressing the AI icon again, or the tab's **x**, closes the chat tab
  - It only reads: it can't change, add or delete files or run commands. An answer becomes a note only when you click **Save as note** (in `Companion/`, never over a file). Follow-up questions continue the same chat; **+** starts a new one, **Stop** ends an answer
  - PDF text is kept for it in `.notefy/companion/pdf-text/` (hidden: not synced, shared or shown), read again when a PDF changes. Your choice of AI and model is kept in `~/.config/notefy/companion`
- **Bookmarks**: bookmark icon above a note; listed in the sidebar's bookmarks view
- Autosave (1s idle); rename by editing the title (Enter or click away, Esc reverts)

## Shortcuts
All of them are listed in Help (? in the sidebar). **Your keybinds**: at the top of Help's shortcuts page, click an action and press its new keys (it needs Ctrl or Alt, or an F key; keys another action had are swapped). They are kept in `~/.config/notefy/keybinds`. The keys below are the defaults.

| Key | Action |
|---|---|
| Ctrl+N | New note |
| Ctrl+O | Open another folder |
| Ctrl+S | Save |
| Ctrl+Space | Search files and their text (↑↓, Enter, Esc) |
| Ctrl+F / Alt+Space | Find in this note (Enter / Shift+Enter: next / previous, Esc) |
| Ctrl+T / Ctrl+W | New tab / close tab |
| Ctrl+Tab / Ctrl+Shift+Tab | Next / previous tab |
| Alt+1 … Alt+9 | Go to that tab: a PDF's with the mouse on the PDFs, a note's elsewhere or after typing |
| Alt+← / Alt+→ | Back / forward |
| Ctrl+\\ | Show / hide sidebar |
| Ctrl+V on the TO-DO board | Add the copied lines as open tasks |
| ← / →, Delete on a clicked task | Move it to another column / delete it |
| Ctrl+P | Show / hide PDFs and websites (Source popup if none is open) |
| Ctrl+E | Toggle reading mode |
| Ctrl+K | Add a web link at the cursor or to the selected words |

## Font
Bundles **JetBrainsMono Nerd Font** (`assets/`, SIL Open Font License), the same font Omarchy uses, for text and icons (Regular, Bold, Italic). UI icons are the Codicons set inside it. The editor relies on it being monospace to line up table columns.
