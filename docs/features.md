# Features

Everything Kuana does, in one list. Each area has its own page with the details.

- Rope-backed buffer (`ropey`) with undo/redo; only visible lines are shaped and painted
- Tree-sitter syntax highlighting for JavaScript/JSX, TypeScript/TSX, HTML (including `<script>` blocks),
  CSS, Rust, Go, Python, PHP, shell scripts, JSON, YAML, TOML and Markdown; any other language
  through [extensions](extensions.md), which use Zed's format (Zed's language and theme extensions work);
  popular ones (C and C++, Java, Kotlin, Swift, C#, Ruby, Emmet and over 40 more) install from
  **Settings → Extensions → Available**, and opening a file one of them covers
  (a `.sql` file, a `Makefile`) offers to install it
- Any file in any language: the `file_types` setting maps extensions, names and path globs to
  languages (in a project's settings too), and **Select Language** (the status bar's language)
  changes one file's; see [Settings](settings.md)
- Linting off the main thread:
  - **JavaScript** — syntax errors plus `no-unused-vars`, `no-undef`, `no-const-assign`,
    `no-dupe-keys`, `eqeqeq`, `use-isnan`, `no-cond-assign`, `no-debugger`, `no-var` (built on oxc)
  - **TypeScript** — the same rules except `no-undef` (TypeScript checks names itself); type-only
    uses count as uses; `.d.ts` files get syntax errors only. With a TypeScript language server
    running for the file, these rules step aside and only the server's problems show, as in Zed
  - **HTML** — unclosed/stray/void closing tags, duplicate attributes and ids, `img` alt,
    `lang`, doctype, `<title>`, obsolete tags, `target="_blank"` without `rel`; inline scripts are linted as JS
  - **Markdown** — the markdownlint rules (MD001–MD07x: heading structure, list style, code
    fence languages, trailing spaces, duplicate headings, broken reference and relative links…)
    via [rumdl](https://rumdl.dev). A project's `.markdownlint.json`/`.yaml`, `.rumdl.toml` or
    `pyproject.toml` `[tool.rumdl]` is used when present; otherwise line length (MD013) is off
  - **ESLint** — if the file's project has `node_modules/.bin/eslint`, its own config checks the file
    as you type through ESLint's language server, with its quick fixes (fix a problem, fix all, disable
    a rule for a line or file, the rule's documentation); without the server, it runs on open and save,
    and the status bar's ESLint item installs the server in a click. Built-in rules then drop back to
    syntax errors only; see [ESLint](languages.md#eslint)
  - **CSS, Rust, Go, Python, PHP, shell, JSON, YAML, TOML** — syntax errors from the tree-sitter parser
    (unexpected and missing tokens); extension languages too when their `syntax_errors` setting is on
- Language servers (LSP) for code intelligence: diagnostics, completion, hover documentation,
  signature help, Go to Declaration / Implementation / Type Definition (on a declaration, ⌘B and
  ⌘/Ctrl-click list its usages, as in JetBrains; holding ⌘/Ctrl over a symbol the server can
  take you to underlines it and shows a pointing hand), Find Usages (grouped by file in a Find
  panel you step through with the arrows, pinnable per search), Call and Type Hierarchy there as
  trees that load as you open them, semantic highlighting (the server's colors over the syntax
  colors, mutable variables underlined; see [Semantic highlighting](editing.md#semantic-highlighting)), highlighted
  uses of the symbol at the caret, Go to Symbol across the project, Rename and context actions
  (quick fixes and refactorings); see [Language servers](languages.md#language-servers)
- Edit predictions from GitHub Copilot or your own AI model, off until you choose one: code
  suggested after the caret as dimmed ghost text (several lines too), accepted with Tab; Copilot
  installs and signs in from the status bar; see [Edit predictions](editing.md#edit-predictions)
- AI, off until you choose a model or start an agent ([AI](ai.md)): agent sessions in tabs beside the
  code with Kuana's own agent or ACP agents from the registry (Claude, Codex, Gemini CLI, GitHub
  Copilot…), each step shown with its diff or output, permissions asked, changes reviewed and
  rejected per session, checkpoints to put files back to any message, `@` file mentions, dropped
  files and pasted pictures, earlier prompts with ↑, a Git worktree of its own per session if you
  like, system notifications when one finishes or needs you, the computer kept awake while one
  works, sessions kept and continued after a restart; dictation (speak a prompt instead of typing
  it); Inline Assist (a selection rewritten as asked, reviewed as a diff; SQL written for your
  database's tables), tab completion from your own model, commit messages written from the diff in
  the repository's style, merge conflicts resolved by the model, MCP servers as tools, files an
  `.aiignore` names kept away; Claude Code (local or remote) and Gemini CLI in the terminal connect
  to Kuana, see your selection and propose edits as diffs
- Inlay hints from the language server (types, parameter names), rulers, visible whitespace,
  control characters shown as dim symbols (␌ for a form feed, ␛, NEL, LS for U+2028),
  column (box) selection with Alt+drag, sort/reverse/de-duplicate lines and case conversions
  (upper, lower, title, snake, kebab, camel, Pascal) from Find Action
- Vim mode (`vim_mode`): Normal, Insert, Visual and Visual Line; see [Vim mode](editing.md#vim-mode)
- Reformat Code (⌥⌘L / Ctrl+Alt+L) and optional format on save, with the project's formatter
  (e.g. its Prettier), the language server, or rustfmt/gofmt/ruff/black/taplo/shfmt on PATH
- Inline diagnostics, gutter markers, scrollbar markers, a Problems panel and Next / Previous Problem
- Multi-cursor (next/all occurrences, of the caret's word as a whole word with its case; ⌥-click,
  add caret above/below), syntax-aware Extend Selection,
  auto-closing pairs (not in strings and comments; typing steps over only the closing characters
  they put in), smart indent (closing brackets and `else:`/`fi` go back out as they're typed, pasted
  lines keep their shape at the caret's indentation), line/block comments, move/duplicate/join/delete lines;
  in an embedded language (JavaScript in `<script>`, a Markdown code fence) these follow that language
- Matching-bracket highlight (ignores brackets in strings and comments) and an editor right-click menu
  whose less used actions sit in submenus (Go To, Refactor, Copy Path, Selection, AI, Git, Local History
  and Compare), opened by hovering, → or Enter
- Soft wrap that keeps indentation, on by default for Markdown and plain text (View → Soft-Wrap
  toggles it per file)
- Markdown preview: the button at the top right of a Markdown file (or **Toggle Markdown Preview**,
  ⌘K V / Ctrl+K V in the VS Code and Zed keymaps) opens the rendered document in a tab of its own
  beside the text (a new split, or the next pane), updated as you type; the same button or shortcut
  closes it again. It can be moved, pinned and split like any tab and comes back with the project: headings, emphasis, lists and task lists, quotes, tables, highlighted code
  blocks (with Copy on hover, and Run for shell blocks: their commands, without `$ ` prompts and the
  output between them, in a Run tab from the project folder; in Restricted Mode it asks first), local images; links open in the browser. The HTML READMEs use is drawn too: centered
  blocks (`align="center"`), `<img>` with its width, headings, `<b>`/`<i>`/`<code>`/`<kbd>`, links,
  `<br>`, `<details>` (shown open) and tables; comments are hidden and other tags dropped with their
  text kept. Remote images (badges) show their alt text. Zoom it with the − / + control at its top right
  (click the percentage to reset) or ⌘/Ctrl + scroll
- Color swatches before colors in CSS and HTML (and from language servers such as Tailwind's), with a
  picker that rewrites the color in its own notation; see [Colors](editing.md#colors)
- Linked editing: typing in an HTML or JSX tag's name renames its closing tag too; see
  [Linked editing](editing.md#linked-editing)
- Find/Replace bar with case, whole-word and regex options; Find/Replace in Files with preview
  (searches unsaved buffers too, honors .gitignore)
- Search Everywhere (double Shift, or the magnifier at the top right), fuzzy Go to File
  (git-ignored files included, ignored folders skipped), Recent Files, Find Action, Go to Line,
  and File Structure: the current file's functions, classes, headings, selectors or keys
- Multibuffers: Find in Files' matches, Find Usages, TODO items, test results or the project's problems (kept up to date) as excerpts
  in one tab, each editable in place with everything a file's tab has (highlighting, problems,
  completion, Rename, Undo); ↑/↓ go from excerpt to excerpt, "⋯" strips show more, F4 opens the
  file; see [Multibuffers](editing.md#multibuffers)
- Back / Forward through the places navigations left (Go to Declaration, results, pickers, other
  tabs…), from the keyboard or a mouse's side buttons; see [Back and Forward](editing.md#back-and-forward)
- Bookmarks, as in JetBrains: on any line, optionally with a mnemonic (0–9, A–Z) and a description,
  shown in the gutter and the scrollbar, following the lines as you edit; Show Bookmarks lists them
  all, Next / Previous Bookmark and Go to Bookmark 0–9 jump between them; see
  [Bookmarks](editing.md#bookmarks)
- A TODO list (View → TODO): the project's TODO, FIXME, HACK and XXX comments in the Find panel, by
  file, for the project, the current file or the files with changes, updated as you edit; the words
  are highlighted in the editor's comments, and `todo_patterns` sets them; see [TODO list](editing.md#todo-list)
- Breadcrumbs under the tabs (folders, file, then the definitions around the caret; click one to go
  there) and sticky scroll: the header lines of the functions and classes you've scrolled into stay
  pinned at the top of the editor (up to four; click one to jump to it)
- Databases: a Database view for PostgreSQL, MySQL, MariaDB, SQLite and Oracle (drivers built in)
  with a schema's tables, views, functions, procedures and triggers (and Oracle's packages and types);
  source opens in tabs and runs on Save with errors in place; ⌘↩ / Ctrl+Enter or the gutter's ▶ runs
  SQL into a results grid with the server's output (DBMS_OUTPUT, notices, warnings) (see
  [Databases](database.md))
- Git: clone, init, gutter change markers with rollback, inline blame, file status colors, a Commit panel
  (stage, discard, commit, amend, push), staging single changes, side-by-side diffs with changed words
  highlighted, a log with a branch graph and file history, merge/rebase with conflict resolution in
  the editor, branches, pull and fetch
- [GitHub pull requests](pull-requests.md): a view with the repository's pull requests, their checks,
  files and diffs, and Checkout, forks included
- [Import Settings](settings.md#importing-from-vs-code-or-jetbrains) from VS Code (and its forks) or a JetBrains IDE:
  settings, per-language settings, shortcuts, snippets, the theme and Vim mode, with a preview first;
  extensions for languages Kuana doesn't have built in come from its registry
- Welcome screen with quick-start tiles, Recent Projects, a Git card for the open repository and quick actions
- 50 built-in themes (36 dark, 14 light) and JSON user themes with live preview; the theme can follow
  the system's light or dark mode, switching with it without a restart
- [Remote development](remote.md): projects on other machines over SSH (your own `ssh`, config and
  keys), in WSL and in containers, dev containers (`devcontainer.json`) included; files, search,
  Git, language servers, terminals, Run, tests and debugging work there through a small server
  Kuana installs, ports are forwarded to this computer, and a dropped connection comes back by itself
- Several folders in one window: Add Folder to Project… (or `kuana api web`) puts each folder in
  the file tree as a row of its own, with search, Go to File, TODO, tests and problems across all
  of them and language servers, settings and trust per folder; the project remembers its folders.
  See [Several folders in one window](editing.md#several-folders-in-one-window)
- Multiple windows, one project each, with a Recent Projects picker; on macOS the
  Window menu and the Dock icon's menu list them. Recent projects are also in the Dock icon's
  menu (macOS) and the taskbar's jump list (Windows)
- Integrated terminal (⌥F12 / Alt+F12): your login shell in tabs, full colors, mouse support for
  full-screen programs, selection and copy/paste, Find in the output and scrollback; shell keys
  like Ctrl+R reach the shell; input methods (Chinese, Japanese, Korean) compose at the cursor;
  split groups, renamable tabs, and each project's terminals come back in their folders; shell
  integration for zsh, bash and fish marks each command with how it ended, jumps between commands
  and copies one's output; see [Terminal shell integration](editing.md#terminal-shell-integration)
- Code folding by indentation (Markdown by section), with gutter arrows and a `⋯` placeholder;
  folds are kept with the project
- [Zen mode](editing.md#zen-mode): everything but the editor hidden, full screen, the text centered at a
  width you choose; the layout comes back as it was when you leave it
- Layout your way: Modern islands or a Classic layout of square panels, the tool buttons on an
  activity bar (full or compact) or in a title bar row, the sidebar on either side, any of its views
  (Files, Commit, Database, an extension's) moved to a second sidebar beside the editor; see
  `ui_style`, `tools_location`, `compact_activity_bar` and `sidebar_dock` in [Settings](settings.md)
- Split panes (side by side or stacked, a file in both if you like) with draggable dividers; drag tabs to reorder them or
  move them between panes; pinned tabs; a tab menu with Close Others / All / to the Right
- Debugger for Rust, Go, Python, JavaScript/TypeScript and C/C++ (lldb-dap, Delve, debugpy, js-debug):
  breakpoints with conditions and logpoints, attaching to running processes, stepping, frames,
  variables, values inline after the lines that use them and on hover, watches and an evaluating console; see [Debugging](run-and-debug.md#debugging)
- Restricted Mode for folders you haven't trusted (like VS Code's): no language servers,
  formatters or project tools until you do; see [Project trust](settings.md#project-trust)
- Python virtual environments detected per project and used by terminals, Run, the debugger,
  language servers and formatters; see [Python environments](languages.md#python-environments)
- Run and test: ▶ in the gutter next to tests and `main` functions (Rust, Go, Python, JS/TS, and
  languages whose extension adds them, such as Oxie and Lyth; C and C++ programs are built with
  CMake or the compiler first),
  project commands (cargo, npm scripts, go, make, pytest) and your own run configurations, each
  in its own terminal tab with a pass/fail icon; test runs (cargo, go, pytest, Jest, Vitest, node, `oxie test`, `lyth test`) show
  their results as a tree in the Find panel and ✓ / ✕ in the gutter, with Rerun Failed; the
  [Test Explorer](run-and-debug.md#test-explorer) lists every test in the project before anything
  runs, with Run and Debug per test, group or file and the last runs' marks; see
  [Run and test](run-and-debug.md#run-and-test)
- Image preview: PNG, JPEG, GIF (animated), WebP, BMP, TIFF, ICO, TGA and QOI files open as a
  picture with their dimensions and size (SVG stays text); Git diffs show an image's before and after
- Encodings and line endings: files keep their encoding (UTF-8 with or without BOM, UTF-16,
  Windows-125x, ISO-8859-2, Shift JIS, EUC-KR, GBK, Big5) and line endings when saved; the status
  bar shows both, and clicking them reloads the file in another encoding or converts it (as in
  JetBrains). A lone CR (old Mac files) reads as a line end and is saved as the file's line ending,
  as in Zed. Files that aren't UTF-8 are read as Windows-1252, so no byte is lost. Text an
  encoding can't hold is never saved in it. Files over 20 MB open as plain text without language
  features; over 500 MB they don't open. A file that looks binary (a NUL byte near its start, as Git
  tells) asks first, and opens as text only with Open Anyway
- Live file watching: the file tree, Go to File, Git status and branch, the Git log and open files
  follow changes made outside Kuana (a checkout, a generator, another editor) as they happen. In
  an open file, carets, the view, breakpoints, folds, problems and inlay hints stay with the lines
  they were on, Undo brings back the text from before, and language servers check the file again
  as after a save
- File tree with new file/folder, rename (language servers update imports and `mod` lines first), duplicate, copy/paste, Move to Trash, Find in Folder and
  Reveal in Finder; drag entries onto a folder to move them (open tabs follow); **Select Opened File**
  (⌥F1 / Alt+F1, or a tab's menu) shows the current file in the tree; ⌘Z / ⇧⌘Z (Ctrl+Z / Ctrl+Shift+Z)
  in the tree, or its right-click menu, undo and redo file operations, deletes included (they come
  back from the Trash; the notification after a delete has **Undo** too; the keys ask before moving
  files there); tabs, custom title bar, IME support
- In the file tree, a click opens a file and leaves the keyboard in the tree, a double click or Enter
  moves to its editor, the arrow keys move (← / → close and open folders), and Escape goes back to
  the editor. Typing a name, or Find (⌘F / Ctrl+F), searches the tree as JetBrains' speed search
  does: the tree stays as it is, the matching part of each name is marked, and the first match is
  selected, its folders opened (closed folders are searched too; ignored ones, like `node_modules`,
  once you've opened them); ↑ / ↓ go from match to match, Enter opens one, Escape ends the search
- Local History: earlier versions of each file (on save, before and after outside changes, before a
  rollback), listed by day with a diff against the file as it is and Restore; see
  [Local History](editing.md#local-history)
- Postfix completion (`items.for`, `x.if`, `x.not`, `x.let`…) for Rust, Python, JavaScript/TypeScript
  and Go, and snippets that fill in VS Code's variables (file name, selection, clipboard, date); see
  [Snippets](editing.md#snippets)
- Compare a file with the clipboard, another file or itself on a branch or tag, in a diff tab that
  follows your edits; see [Comparing files](editing.md#comparing-files)
- Scratch files: throwaway files in any language, kept between runs outside the project, runnable
  with a ▶ for script languages and Rust; see [Scratch files](editing.md#scratch-files)
- A Settings window for every option, with search across its pages; see [Settings](settings.md)
- Project settings in `.kuana/settings.json`, shared through the repository: indentation, formatters,
  language server settings and run configurations over each person's own; see
  [Project settings](settings.md#project-settings)
- Automatic updates from GitHub Releases (signed), installed with **Restart to Update**; see
  [Releases and updates](install.md#updates)
