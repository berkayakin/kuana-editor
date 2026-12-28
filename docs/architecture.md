# Architecture

Kuana is a Cargo workspace: the app (`src/`, one binary built on [GPUI](https://www.gpui.rs)),
`crates/kuana-core` (the part without GPUI: files and programs on either machine, search, file
watching, the remote protocol), `crates/kuana-os` (what the app asks of the operating system:
keeping the computer awake, asking to notify, speech recognition) and `crates/kuana-server` (the
small headless server that remote development runs on the other machine). The app's root view is
`Workspace`; every open file is an `Editor` showing a `Document` (a `ropey` rope with undo
history, a tree-sitter syntax tree and diagnostics). The editor is a custom GPUI element that
shapes and paints only the lines on screen; parsing, linting, Git, search and language servers
run off the main thread.

The conventions to follow when changing the code (offsets, background work, settings, key
bindings, colors, icons) are in the [contributing guide](../CONTRIBUTING.md).

- `src/main.rs` — app setup: fonts, theme, keymap, menus, windows, command-line paths
- `src/workspace.rs` — window chrome: title bar, activity bar, file tree, panes and tabs, problems, status bar,
  modals and file operations
- `src/workspace/opening.rs` — opening a file in a tab: found and read off the main thread, tabs
  in the order asked for; what's to happen in the tab (a jump, a selection) is handed over with
  the request
- `src/document.rs` — rope buffer, edits, undo history, file I/O
- `src/editor.rs` — editor view, input handling and the GPU element that paints it
- `src/wrap.rs` — soft wrap: where long lines break into display rows
- `src/fold.rs`, `src/editor/fold.rs` — code folding regions and fold UI
- `src/syntax.rs` — tree-sitter parsing, highlighting, bracket matching and file outlines
- `src/lsp/` — language server client: JSON-RPC transport, protocol types, server discovery
- `src/editor/lsp.rs` — completion, hover, signature help and LSP requests in the editor
- `src/lsp/copilot.rs`, `src/editor/prediction.rs`, `src/workspace/copilot.rs` — edit predictions
  from GitHub Copilot: its language server beside a file's own, sign-in, the ghost text and the
  status bar item
- `src/ai.rs`, `src/ai/` — model providers (Anthropic's API and OpenAI-compatible ones), streaming,
  keys in the keychain, the one-shot tasks (Inline Assist, commit messages, conflicts, tab
  completion), `.aiignore` and transcription for dictation
- `src/acp.rs`, `src/acp/` — the Agent Client Protocol's client side: talking to an agent, the
  ACP registry and installing agents
- `src/agents.rs`, `src/agents/`, `src/workspace/agents.rs` — agent sessions: a session and its
  transcript, checkpoints, worktrees, saved history, Kuana's own agent, MCP servers, the session
  tab and the Agents view, and the workspace's side (files read and written for agents)
- `src/workspace/inline_assist.rs`, `src/workspace/commit_draft.rs` — Inline Assist and AI-written
  commit messages
- `src/agent_ide.rs`, `src/claude_ide.rs`, `src/gemini_ide.rs` — the connections Claude Code (`/ide`)
  and Gemini CLI (its IDE companion protocol) make to Kuana from a terminal
- `src/dictation.rs` — dictation into a text field, on `kuana-os`'s speech recognition or a
  transcription service
- `src/results_panel.rs` — the Find panel: results as trees in tabs (usages, hierarchies, test
  runs, Local History), with children that can load as they open
- `src/hierarchy.rs` — Call and Type Hierarchy from the language server, for the Find panel
- `src/extensions.rs` — extensions in Zed's format: languages, grammars, themes, snippets, servers
- `src/extensions/wasm.rs` — runs extensions' own code (`extension.wasm`, Zed's extension API
  0.6/0.7) for their language servers, sandboxed; `src/extensions/wit/` is that API's interface
- `src/extensions/registry.rs` — Kuana's extension registry: the signed list, install and update
- `src/format.rs`, `src/editor/format.rs` — Reformat Code and format on save
- `src/lint/` — built-in JS/HTML/Markdown linters, tree-sitter syntax errors and the ESLint bridge
- `src/search.rs`, `src/find_bar.rs`, `src/project_search.rs` — in-file and project search
- `src/picker.rs` — Search Everywhere, Go to File, Recent Files, Recent Projects, Find Action,
  File Structure, Go to Line
- `src/terminal.rs` — the integrated terminal; `src/terminal/remote_pty.rs` is a remote project's shell
- `crates/kuana-core/src/fs.rs`, `exec.rs` — files and programs, sent to a remote machine when
  their path is under its mount (`/kuana-remote/<host>/…`); project-side code uses these instead
  of `std::fs` and `std::process`
- `crates/kuana-core/src/remote/`, `crates/kuana-server` — remote development: the protocol, the
  server, connecting over SSH, WSL and Docker (`connection.rs`), dev containers (`container.rs`);
  `src/workspace/remote.rs` is the app's side (connecting, reconnecting, ports, the status item)
- `crates/kuana-core/src/project_folders.rs`, `src/workspace/folders.rs`, `src/workspace/repos.rs` —
  a window's project as several folders (the first one primary), and a Git repository per folder
- `src/run.rs`, `src/editor/run.rs` — run and test targets and the gutter ▶
- `src/test_run.rs` — test results read from a run's output (cargo, go, pytest, Jest, Vitest,
  node, `oxie test`, `lyth test`), their tree, the gutter's ✓ / ✕ and Rerun Failed
- `src/test_explorer.rs`, `src/workspace/test_explorer.rs` — the Test Explorer: the project's
  tests found from each file's run targets, nested by the lines groups span, in a Find panel tab
  with Run and Debug per row
- `src/local_history.rs`, `src/workspace/local_history.rs` — Local History: files' earlier
  versions under `<config>/local_history/`, listed with a diff and Restore
- `src/keymap.rs` — JetBrains-style key bindings
- `src/git.rs`, `src/git_panel.rs`, `src/diff_view.rs`, `src/git_log.rs`, `src/push_dialog.rs`,
  `src/branch_picker.rs`, `src/clone_dialog.rs` — Git backend and UI
- `src/conflict.rs`, `src/conflict/entries.rs`, `src/editor/conflict.rs`,
  `src/workspace/conflicts.rs`, `src/ai/conflicts.rs` — merge conflict markers, combining simple
  conflicts, and the ways through the conflicted files
- `src/workspace/pane.rs`, `src/workspace/pane_tree.rs` — a pane (its tabs and their strip) and
  the tree of rows and columns the panes divide the editor area into
- `src/pane_item.rs` — what a pane's tab can show: an editor, an image or a Markdown preview
- `src/preview.rs`, `src/image_view.rs` — image files and their tab
- `src/markdown_preview.rs`, `src/markdown_preview/view.rs` — the Markdown preview and its tab
- `src/settings.rs`, `src/editorconfig.rs`, `src/preferences.rs`, `src/preferences/` —
  `settings.json`, `.editorconfig` and the Settings window
- `src/project_settings.rs` — a project's `.kuana/settings.json`, layered over the user's
- `src/state.rs` — remembered UI state and per-project sessions
- `src/theme.rs`, `src/theme_picker.rs`, `assets/themes/` — theme loading, picker and built-in themes
- `src/updater.rs`, `.github/workflows/release.yml` — auto-update and the release build
- `src/about.rs` — the About Kuana window
- `src/panic_log.rs` — a crash's message, place and backtrace in `<config>/logs/panic-<time>.log`;
  the next start offers to report it as a GitHub issue filled in from the log
- `src/autopilot.rs` — plays a script of keys and actions (`KUANA_AUTOPILOT=<file>`): the README
  recording (`scripts/record.sh`) and CI's smoke test (`scripts/smoke.sh`, `.github/workflows/smoke.yml`)
- `src/ui.rs`, `src/context_menu.rs`, `src/input_dialog.rs` — shared widgets, menus and prompts
- `src/assets.rs`, `assets/icons/` — UI icons ([Material Symbols](https://fonts.google.com/icons), Rounded, filled; Apache 2.0) and the fonts (Vidaloka for the title, JetBrains Mono for code) embedded into the binary
- `assets/file-icons/`, `src/file_icons.rs` — file-type icons ([Charmed Icons](https://github.com/jmesrje/zed-charmed-icons)) and their file-name associations
- `assets/app-icon/` — the app logo (`logo.png`) and its per-platform icons
