//! User preferences in `settings.json`. The file may contain comments and
//! trailing commas; when Kuana changes a key (Preferences, the theme picker) it
//! rewrites only that key's entry, so comments and formatting survive.
//!
//! Editor options resolve per file: built-in language defaults, then the
//! top-level settings, then `languages.<Name>` overrides, then the same two
//! from each project settings file above the file (`project_settings`), then
//! `.editorconfig`.

use std::{
    borrow::Cow,
    collections::HashMap,
    path::{Path, PathBuf},
    time::SystemTime,
};

use gpui::{App, Global};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::Value;

use crate::{
    editorconfig::EditorConfig,
    git::PullStrategy,
    keymap,
    syntax::Language,
    theme::{self, config_dir},
};

#[derive(Deserialize, JsonSchema, Default, Clone, PartialEq, Debug)]
#[serde(default)]
pub struct Settings {
    /// A theme by name, or `"System"`: the system's light or dark mode picks
    /// `light_theme` or `dark_theme`.
    pub theme: Option<String>,
    /// The theme in the system's light mode, with `"theme": "System"`.
    pub light_theme: Option<String>,
    /// The theme in the system's dark mode, with `"theme": "System"`.
    pub dark_theme: Option<String>,
    /// Colors over a theme's, by theme name: `colors` and `syntax` as a
    /// theme file writes them.
    pub theme_overrides: HashMap<String, theme::ThemeOverride>,
    /// The shortcuts Kuana starts from; `keymap.json` goes on top.
    pub base_keymap: Option<BaseKeymap>,
    /// When edited files are written to disk without an explicit save.
    pub auto_save: Option<AutoSave>,
    /// Idle time in milliseconds before `after_delay` saves.
    pub auto_save_delay: Option<u64>,
    /// The size of the window's own text (tabs, menus, panels), 13 by
    /// default; the file tree's names are a point larger. Things drawn around
    /// the text follow it (`theme.ui_font_size`).
    pub ui_font_size: Option<f32>,
    /// A font installed on the system; falls back to the bundled JetBrains Mono.
    pub editor_font_family: Option<String>,
    pub editor_font_size: Option<f32>,
    /// Line height as a multiple of the font size.
    pub editor_line_height: Option<f32>,
    #[serde(flatten)]
    pub editor: EditorSettings,
    /// Overrides by language name as shown in the status bar ("Go", "YAML").
    pub languages: HashMap<String, EditorSettings>,
    /// Languages for files, by language name: extensions, file names or
    /// path globs (`crate::file_types`), over the suffixes languages claim.
    pub file_types: crate::file_types::FileTypes,
    /// Per language: `false` to turn its language server off, or a command
    /// (`["pylsp"]`) to use instead of the built-in choice.
    pub language_servers: HashMap<String, serde_json::Value>,
    /// Per language server, by id (Kuana's, `typescript`, or Zed's, `vtsls`):
    /// its settings, initialization options and program. Zed's names, so
    /// Zed users' settings work as they are.
    pub lsp: HashMap<String, LspSettings>,
    /// Per debug adapter an extension's code provides, by name
    /// (`netcoredbg`): a copy installed by hand. Zed's key, so extensions'
    /// own messages about it fit.
    pub dap: HashMap<String, DapSettings>,
    /// Per language: `"language_server"`, a command reading stdin and writing
    /// stdout (`["black", "-q", "-"]`), or `false` to never format.
    pub formatters: HashMap<String, serde_json::Value>,
    /// Per extension, by id: settings its code reads (`settings()` in Kuana's
    /// extension interface), as the extension documents them.
    pub extensions: Option<HashMap<String, serde_json::Value>>,
    /// The terminal's font, an installed one; the editor's font by default.
    pub terminal_font_family: Option<String>,
    /// The terminal's font size; a point under the editor's by default.
    pub terminal_font_size: Option<f32>,
    /// The terminal's shell and arguments; the login shell by default.
    pub terminal_shell: Option<Vec<String>>,
    /// macOS: Option sends Escape + the key to the terminal (Meta), as Alt
    /// does elsewhere, instead of typing its character. Off by default.
    pub terminal_option_as_meta: Option<bool>,
    /// Kuana's shell integration (zsh, bash, fish): command marks, exit
    /// codes and the shell's folder (`terminal/shell_marks.rs`). On by default.
    pub terminal_shell_integration: Option<bool>,
    /// Extra entries for Run…: a name, a shell command and an optional
    /// folder relative to the project.
    pub run_configurations: Vec<RunConfiguration>,
    /// Download new versions from GitHub in the background (on by default).
    pub auto_update: Option<bool>,
    /// Per extension, by id: `false` keeps one installed from the registry
    /// at its version; the others update by themselves (Zed's setting).
    pub auto_update_extensions: HashMap<String, bool>,
    /// Treat every folder as trusted (no Restricted Mode).
    pub trust_all_projects: Option<bool>,
    /// Compile extensions' grammars to native libraries with the system's C
    /// compiler instead of WebAssembly (off by default; only for extensions
    /// in trusted folders).
    pub native_grammars: Option<bool>,
    /// Vim keys: Normal, Insert and Visual modes.
    pub vim_mode: Option<bool>,
    /// File icons from an extension's icon theme, by name (built-in when unset).
    pub icon_theme: Option<String>,
    /// How much decoration the interface draws (`VisualEffects`); see
    /// `Settings::visual_effects`.
    pub visual_effects: Option<VisualEffects>,
    /// The switch `visual_effects` replaced: `true` reads as Minimal. Kept so
    /// a settings.json that has it still works; writing the level removes it.
    pub reduce_visual_effects: Option<bool>,
    /// Which side of the editor the sidebar (Files, Commit) sits on.
    pub sidebar_dock: Option<SidebarDock>,
    /// What Open… does with a folder while a project is open.
    pub open_folder_in: Option<OpenFolderIn>,
    /// A click in the file tree opens a preview tab, which the next click
    /// replaces: `true` unless set.
    pub preview_tabs: Option<bool>,
    /// The window's layout: islands and browser-like tabs, or plain areas
    /// between separator lines (`UiStyle`).
    pub ui_style: Option<UiStyle>,
    /// The round initial before the project's name in the title bar (shown
    /// unless `false`).
    pub project_avatar: Option<bool>,
    /// A narrower activity bar with smaller buttons and icons (`true`).
    pub compact_activity_bar: Option<bool>,
    /// Where the tool buttons (Run, the panels' toggles, Search, Settings…)
    /// sit: on the activity bar beside the sidebar, or in the title bar
    /// (`ToolsLocation`).
    pub tools_location: Option<ToolsLocation>,
    /// How Update Project (pull) combines incoming commits with local ones
    /// when both branches have new commits. Unset: as the Git config says,
    /// else asked the first time it happens.
    pub pull_strategy: Option<PullStrategy>,
    /// Combine simple merge conflicts (each side changing different words)
    /// as soon as a merge, rebase or pull stops on them (on by default).
    pub auto_resolve_conflicts: Option<bool>,
    /// Fetch from the remotes every few minutes while the window is in use,
    /// so incoming commits show early (on by default).
    pub auto_fetch: Option<bool>,
    /// The minimap's width in pixels (`minimap_width()`).
    pub minimap_width: Option<f32>,
    /// Zen mode (`workspace/zen.rs`) makes the window full screen (`true`
    /// unless set).
    pub zen_full_screen: Option<bool>,
    /// Zen mode's text column, in characters of the editor's font
    /// (`zen_width()`).
    pub zen_width: Option<f32>,
    /// Zen mode keeps line numbers (`false` unless set).
    pub zen_line_numbers: Option<bool>,
    /// Zen mode keeps the editor's tabs (`false` unless set).
    pub zen_tabs: Option<bool>,
    /// Where ghost-text suggestions come from (none unless chosen): only the
    /// user's settings pick a service that's sent code, never a project's.
    pub edit_prediction_provider: Option<EditPredictionProvider>,
    /// Claude Code in a terminal connects to the window (`claude_ide.rs`):
    /// `true` unless set.
    pub claude_code_integration: Option<bool>,
    /// Gemini CLI in a terminal connects to the window (`gemini_ide.rs`):
    /// `true` unless set.
    pub gemini_cli_integration: Option<bool>,
    /// A system notification when an agent session finishes or needs an
    /// answer while its window isn't in front: `true` unless set.
    pub agent_notifications: Option<bool>,
    /// The computer stays awake while an agent session works: `true` unless
    /// set.
    pub agent_keep_awake: Option<bool>,
    /// AI actions (Inline Assist, the agent's) in the editor's right-click
    /// menu, once AI is set up: `true` unless set.
    pub show_ai_actions: Option<bool>,
    /// The size of an agent session's text: its messages, answers, steps
    /// and composer (`agent_font_size()`).
    pub agent_font_size: Option<f32>,
    /// Dictation (`crate::dictation`): the language, and where speech
    /// becomes text.
    pub dictation: Option<crate::dictation::DictationSettings>,
    /// Model providers for Kuana's AI features (`crate::ai`): which, the
    /// model, other URLs. Only the user's settings, never a project's.
    pub ai: Option<crate::ai::AiSettings>,
    /// Words that make a comment a TODO item (the TODO list, the editor's
    /// highlight), in any case; `todo_patterns()` has the defaults.
    pub todo_patterns: Option<Vec<String>>,
}

/// One language server's settings (`lsp.<id>`).
#[derive(Deserialize, JsonSchema, Default, Clone, PartialEq, Debug)]
#[serde(default)]
pub struct LspSettings {
    /// Answers the server's `workspace/configuration` requests (by section,
    /// `"python.analysis"` as one key or nested) and is sent when it changes.
    pub settings: Option<Value>,
    /// Sent with `initialize`; a change applies when the server restarts.
    pub initialization_options: Option<Value>,
    /// Another program to run for it.
    pub binary: Option<LspBinary>,
}

#[derive(Deserialize, JsonSchema, Default, Clone, PartialEq, Debug)]
#[serde(default)]
pub struct DapSettings {
    /// The adapter's program, which the extension's code starts instead of
    /// one it would download.
    pub binary: Option<String>,
}

#[derive(Deserialize, JsonSchema, Default, Clone, PartialEq, Debug)]
#[serde(default)]
pub struct LspBinary {
    pub path: Option<String>,
    pub arguments: Option<Vec<String>>,
}

#[derive(Deserialize, JsonSchema, Default, Clone, PartialEq, Debug)]
#[serde(default)]
pub struct RunConfiguration {
    pub name: String,
    pub command: String,
    pub cwd: Option<String>,
}

impl Global for Settings {}

/// Built-in keymaps for `base_keymap`, with the values Zed's setting takes,
/// so a Zed user's choice works as it is.
#[derive(Deserialize, JsonSchema, Default, Clone, Copy, PartialEq, Eq, Debug)]
pub enum BaseKeymap {
    #[default]
    JetBrains,
    #[serde(alias = "VS Code", alias = "vscode")]
    VSCode,
    #[serde(alias = "Sublime Text", alias = "sublime")]
    SublimeText,
    Zed,
}

impl BaseKeymap {
    pub const ALL: [BaseKeymap; 4] = [BaseKeymap::JetBrains, BaseKeymap::VSCode, BaseKeymap::SublimeText, BaseKeymap::Zed];

    /// The value in `settings.json`.
    pub fn key(self) -> &'static str {
        match self {
            BaseKeymap::JetBrains => "JetBrains",
            BaseKeymap::VSCode => "VSCode",
            BaseKeymap::SublimeText => "SublimeText",
            BaseKeymap::Zed => "Zed",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            BaseKeymap::JetBrains => "JetBrains",
            BaseKeymap::VSCode => "VS Code",
            BaseKeymap::SublimeText => "Sublime Text",
            BaseKeymap::Zed => "Zed",
        }
    }
}

/// Who suggests the code after the caret as ghost text (`edit_predictions`).
#[derive(Deserialize, JsonSchema, Default, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum EditPredictionProvider {
    #[default]
    None,
    /// GitHub Copilot, through its language server.
    Copilot,
    /// The model chosen in Settings → AI (`ai.completion_model`, else
    /// `ai.model`), asked directly (`editor/prediction.rs`).
    Ai,
}

impl EditPredictionProvider {
    pub const ALL: [EditPredictionProvider; 3] = [EditPredictionProvider::None, EditPredictionProvider::Copilot, EditPredictionProvider::Ai];

    /// The value in `settings.json`.
    pub fn key(self) -> &'static str {
        match self {
            EditPredictionProvider::None => "none",
            EditPredictionProvider::Copilot => "copilot",
            EditPredictionProvider::Ai => "ai",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            EditPredictionProvider::None => "Off",
            EditPredictionProvider::Copilot => "GitHub Copilot",
            EditPredictionProvider::Ai => "Your AI model",
        }
    }
}

/// How much decoration the interface draws, from most to least. Each level
/// drops one more kind of effect: gradients first (the most decorative),
/// then the shadows, glows and animations that also give depth and focus cues.
#[derive(Deserialize, JsonSchema, Default, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum VisualEffects {
    /// Gradients, shadows, glows and animations.
    #[default]
    Full,
    /// Solid colors instead of gradients.
    Reduced,
    /// Also no shadows or glows, and changes are instant.
    Minimal,
}

impl VisualEffects {
    pub const ALL: [VisualEffects; 3] = [VisualEffects::Full, VisualEffects::Reduced, VisualEffects::Minimal];

    pub fn key(self) -> &'static str {
        match self {
            VisualEffects::Full => "full",
            VisualEffects::Reduced => "reduced",
            VisualEffects::Minimal => "minimal",
        }
    }

    pub fn gradients(self) -> bool {
        self == VisualEffects::Full
    }

    /// No shadows, glows or animations.
    pub fn minimal(self) -> bool {
        self == VisualEffects::Minimal
    }
}

/// Which side of the editor area the sidebar (the file tree and the Git
/// panel) sits on.
#[derive(Deserialize, JsonSchema, Default, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum SidebarDock {
    #[default]
    Left,
    Right,
}

impl SidebarDock {
    pub const ALL: [SidebarDock; 2] = [SidebarDock::Left, SidebarDock::Right];

    pub fn key(self) -> &'static str {
        match self {
            SidebarDock::Left => "left",
            SidebarDock::Right => "right",
        }
    }

    pub fn other(self) -> SidebarDock {
        match self {
            SidebarDock::Left => SidebarDock::Right,
            SidebarDock::Right => SidebarDock::Left,
        }
    }
}

/// What Open… does with a folder while the window has a project open.
#[derive(Deserialize, JsonSchema, Default, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum OpenFolderIn {
    /// Asks: this window, a new one, or added to the project.
    #[default]
    Ask,
    NewWindow,
    ThisWindow,
    AddToProject,
}

impl OpenFolderIn {
    pub const ALL: [OpenFolderIn; 4] = [OpenFolderIn::Ask, OpenFolderIn::NewWindow, OpenFolderIn::ThisWindow, OpenFolderIn::AddToProject];

    pub fn key(self) -> &'static str {
        match self {
            OpenFolderIn::Ask => "ask",
            OpenFolderIn::NewWindow => "new_window",
            OpenFolderIn::ThisWindow => "this_window",
            OpenFolderIn::AddToProject => "add_to_project",
        }
    }
}

/// How the main window lays out its areas (sidebar, panes, bottom panels).
#[derive(Deserialize, JsonSchema, Default, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum UiStyle {
    /// Rounded islands floating on the chrome, with gaps between them and
    /// browser-like tabs joined to them.
    #[default]
    Modern,
    /// Square areas side by side, separated by lines, with rectangular tabs.
    Classic,
}

impl UiStyle {
    pub const ALL: [UiStyle; 2] = [UiStyle::Modern, UiStyle::Classic];

    pub fn key(self) -> &'static str {
        match self {
            UiStyle::Modern => "modern",
            UiStyle::Classic => "classic",
        }
    }
}

/// Where the tool buttons sit. On the activity bar (VS Code's) the sidebar's
/// views are vertical tabs at its top and the tabs share the window's top row
/// with the title bar's ends; in the title bar, it's a row of its own above
/// the tab row and the sidebar's views are tabs like the editor's.
#[derive(Deserialize, JsonSchema, Default, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum ToolsLocation {
    #[default]
    ActivityBar,
    TitleBar,
}

impl ToolsLocation {
    pub const ALL: [ToolsLocation; 2] = [ToolsLocation::ActivityBar, ToolsLocation::TitleBar];

    pub fn key(self) -> &'static str {
        match self {
            ToolsLocation::ActivityBar => "activity_bar",
            ToolsLocation::TitleBar => "title_bar",
        }
    }
}

/// Auto-save modes, named like VS Code's `files.autoSave`. Every mode but
/// `off` also saves when the window loses focus, a tab is closed and on quit.
#[derive(Deserialize, JsonSchema, Default, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum AutoSave {
    Off,
    /// Shortly after typing stops (the default).
    #[default]
    AfterDelay,
    /// When switching tabs or leaving the window.
    OnFocusChange,
    /// Only when leaving the window.
    OnWindowChange,
}

impl AutoSave {
    pub fn key(self) -> &'static str {
        match self {
            AutoSave::Off => "off",
            AutoSave::AfterDelay => "after_delay",
            AutoSave::OnFocusChange => "on_focus_change",
            AutoSave::OnWindowChange => "on_window_change",
        }
    }
}

/// Which whitespace characters the editor marks (spaces as dots, tabs as lines).
#[derive(Deserialize, JsonSchema, Default, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum ShowWhitespace {
    /// Inside selections.
    #[default]
    Selection,
    /// Indentation and trailing whitespace.
    Boundary,
    Trailing,
    All,
    None,
}

impl ShowWhitespace {
    pub const ALL: [ShowWhitespace; 5] =
        [ShowWhitespace::Selection, ShowWhitespace::Boundary, ShowWhitespace::Trailing, ShowWhitespace::All, ShowWhitespace::None];

    pub fn key(self) -> &'static str {
        match self {
            ShowWhitespace::Selection => "selection",
            ShowWhitespace::Boundary => "boundary",
            ShowWhitespace::Trailing => "trailing",
            ShowWhitespace::All => "all",
            ShowWhitespace::None => "none",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ShowWhitespace::Selection => "In selections",
            ShowWhitespace::Boundary => "Indentation and line ends",
            ShowWhitespace::Trailing => "At line ends",
            ShowWhitespace::All => "Everywhere",
            ShowWhitespace::None => "Never",
        }
    }
}

/// Options that can differ per language and per `.editorconfig` section.
#[derive(Deserialize, JsonSchema, Default, Clone, PartialEq, Debug)]
#[serde(default)]
pub struct EditorSettings {
    /// Columns per indent level and per tab character.
    pub tab_size: Option<usize>,
    /// Indent with tabs instead of spaces (when the file doesn't show a style).
    pub hard_tabs: Option<bool>,
    pub soft_wrap: Option<bool>,
    /// Remove spaces at line ends on save.
    pub trim_trailing_whitespace: Option<bool>,
    /// End the file with a newline on save.
    pub insert_final_newline: Option<bool>,
    /// Reformat when saving with Save (not auto-save).
    pub format_on_save: Option<bool>,
    /// Columns to draw a vertical guide at.
    pub rulers: Option<Vec<usize>>,
    pub show_whitespace: Option<ShowWhitespace>,
    /// Types and parameter names from the language server, shown in the text.
    pub inlay_hints: Option<bool>,
    /// The language server's code lenses ("3 references", "▶ Run") above lines.
    pub code_lens: Option<bool>,
    /// Paused in the debugger, variables' values after the lines naming them.
    pub inline_values: Option<bool>,
    /// Typing in a tag's name renames its closing (or opening) tag too.
    pub linked_editing: Option<bool>,
    /// The caret blinks (for `BLINK_FOR` after it last moved, then stays on).
    pub cursor_blink: Option<bool>,
    /// A swatch before each color in CSS (and from language servers), opening a picker.
    pub document_colors: Option<bool>,
    /// The language server's semantic tokens over tree-sitter's colors.
    pub semantic_tokens: Option<bool>,
    /// The document in miniature at the editor's right edge, in place of the
    /// scrollbar (off by default).
    pub minimap: Option<bool>,
    /// Parse errors from the built-in linter in Problems. On for built-in
    /// languages; off for extensions', whose grammars may not know all valid
    /// code (tree-sitter-sql and Postgres' `ON CONFLICT`), as in Zed.
    pub syntax_errors: Option<bool>,
    /// Ghost-text suggestions from `edit_prediction_provider` (on when it's
    /// set; off per language or project with `false`).
    pub edit_predictions: Option<bool>,
}

impl EditorSettings {
    /// `self`, with unset options taken from `base`.
    fn or(self, base: EditorSettings) -> EditorSettings {
        EditorSettings {
            tab_size: self.tab_size.or(base.tab_size),
            hard_tabs: self.hard_tabs.or(base.hard_tabs),
            soft_wrap: self.soft_wrap.or(base.soft_wrap),
            trim_trailing_whitespace: self.trim_trailing_whitespace.or(base.trim_trailing_whitespace),
            insert_final_newline: self.insert_final_newline.or(base.insert_final_newline),
            format_on_save: self.format_on_save.or(base.format_on_save),
            rulers: self.rulers.or(base.rulers),
            show_whitespace: self.show_whitespace.or(base.show_whitespace),
            inlay_hints: self.inlay_hints.or(base.inlay_hints),
            code_lens: self.code_lens.or(base.code_lens),
            inline_values: self.inline_values.or(base.inline_values),
            linked_editing: self.linked_editing.or(base.linked_editing),
            cursor_blink: self.cursor_blink.or(base.cursor_blink),
            document_colors: self.document_colors.or(base.document_colors),
            semantic_tokens: self.semantic_tokens.or(base.semantic_tokens),
            minimap: self.minimap.or(base.minimap),
            syntax_errors: self.syntax_errors.or(base.syntax_errors),
            edit_predictions: self.edit_predictions.or(base.edit_predictions),
        }
    }

    /// What Kuana does for a language unless told otherwise.
    fn language_default(language: Language) -> EditorSettings {
        let mut s = EditorSettings::default();
        // What the language's config.toml says (Kuana's own in
        // assets/languages, or the extension's).
        if let Some(def) = crate::languages::def(language) {
            s.tab_size = def.tab_size;
            s.hard_tabs = def.hard_tabs;
            s.soft_wrap = def.soft_wrap;
        } else if let Some(def) = language.extension() {
            s.tab_size = def.tab_size;
            s.hard_tabs = def.hard_tabs;
        } else if language == Language::PlainText {
            // Prose reads better wrapped; code keeps its lines (JetBrains does the same).
            s.soft_wrap = Some(true);
        }
        s.syntax_errors = Some(language.extension().is_none());
        s
    }
}

pub const DEFAULT_MINIMAP_WIDTH: f32 = 100.;
/// The narrowest and widest minimap.
pub const MINIMAP_WIDTHS: (f32, f32) = (40., 240.);
/// An agent session's text size unless set (`agent_font_size`), and the
/// range it's held to.
pub const DEFAULT_AGENT_FONT_SIZE: f32 = 15.;
pub const AGENT_FONT_SIZES: std::ops::RangeInclusive<f32> = 11.0..=22.0;
/// Zen mode's text column, in characters, unless set.
pub const DEFAULT_ZEN_WIDTH: f32 = 100.;
/// The narrowest and widest it may be set to.
pub const ZEN_WIDTHS: (f32, f32) = (40., 240.);

const TOP_LEVEL_KEYS: &[&str] = &[
    "theme",
    "light_theme",
    "dark_theme",
    "theme_overrides",
    "base_keymap",
    "auto_save",
    "auto_save_delay",
    "ui_font_size",
    "editor_font_family",
    "editor_font_size",
    "editor_line_height",
    "languages",
    "file_types",
    "language_servers",
    "lsp",
    "dap",
    "extensions",
    "formatters",
    "terminal_font_family",
    "terminal_font_size",
    "terminal_shell",
    "terminal_option_as_meta",
    "terminal_shell_integration",
    "run_configurations",
    "auto_update",
    "auto_update_extensions",
    "trust_all_projects",
    "native_grammars",
    "vim_mode",
    "icon_theme",
    "visual_effects",
    "reduce_visual_effects",
    "sidebar_dock",
    "open_folder_in",
    "preview_tabs",
    "ui_style",
    "project_avatar",
    "compact_activity_bar",
    "tools_location",
    "pull_strategy",
    "auto_resolve_conflicts",
    "auto_fetch",
    "minimap_width",
    "zen_full_screen",
    "zen_width",
    "zen_line_numbers",
    "zen_tabs",
    "edit_prediction_provider",
    "claude_code_integration",
    "gemini_cli_integration",
    "agent_notifications",
    "agent_keep_awake",
    "show_ai_actions",
    "agent_font_size",
    "dictation",
    "ai",
    "todo_patterns",
];

pub const EDITOR_KEYS: &[&str] = &[
    "tab_size",
    "hard_tabs",
    "soft_wrap",
    "trim_trailing_whitespace",
    "insert_final_newline",
    "format_on_save",
    "rulers",
    "show_whitespace",
    "inlay_hints",
    "code_lens",
    "inline_values",
    "linked_editing",
    "cursor_blink",
    "document_colors",
    "semantic_tokens",
    "minimap",
    "syntax_errors",
    "edit_predictions",
];

/// Editor options resolved for one file.
#[derive(Clone, PartialEq, Debug)]
pub struct FileSettings {
    pub tab_size: usize,
    pub hard_tabs: bool,
    /// The indent style came from `.editorconfig`, so it beats detection.
    pub indent_is_explicit: bool,
    pub soft_wrap: bool,
    pub trim_trailing_whitespace: bool,
    pub insert_final_newline: bool,
    pub format_on_save: bool,
    pub rulers: Vec<usize>,
    pub show_whitespace: ShowWhitespace,
    pub inlay_hints: bool,
    pub code_lens: bool,
    pub inline_values: bool,
    pub linked_editing: bool,
    pub cursor_blink: bool,
    pub document_colors: bool,
    pub semantic_tokens: bool,
    pub minimap: bool,
    pub syntax_errors: bool,
    pub edit_predictions: bool,
}

impl Settings {
    /// The words that make a comment a TODO item.
    pub fn todo_patterns(&self) -> Vec<String> {
        self.todo_patterns.clone().unwrap_or_else(|| crate::todo::DEFAULT_PATTERNS.map(String::from).to_vec())
    }

    pub fn get(cx: &App) -> &Settings {
        cx.try_global::<Settings>().unwrap_or_else(|| {
            static DEFAULT: std::sync::LazyLock<Settings> = std::sync::LazyLock::new(Settings::default);
            &DEFAULT
        })
    }

    pub fn path() -> Option<PathBuf> {
        config_dir().map(|d| d.join("settings.json"))
    }

    #[cfg(test)]
    pub fn parse(text: &str) -> Result<Self, String> {
        Self::parse_reporting(text).map(|(settings, _)| settings)
    }

    /// Reads `settings.json`. Only text that isn't JSON fails: a value of the
    /// wrong type (`"tab_size": "4"`, an option from a newer Kuana) is left out
    /// and reported as "key: why", so the other settings still apply.
    pub fn parse_reporting(text: &str) -> Result<(Self, Vec<String>), String> {
        if text.trim().is_empty() {
            return Ok((Self::default(), Vec::new()));
        }
        let value: Value = serde_json::from_str(&strip_jsonc(text)).map_err(|e| e.to_string())?;
        Self::from_value_reporting(value)
    }

    /// `parse_reporting` for JSON already read.
    pub fn from_value_reporting(mut value: Value) -> Result<(Self, Vec<String>), String> {
        let mut problems = Vec::new();
        let settings: Self = match serde_json::from_value(value.clone()) {
            Ok(settings) => settings,
            Err(_) => {
                if let Value::Object(map) = &mut value {
                    drop_invalid(map, &mut problems);
                }
                serde_json::from_value(value).map_err(|e| e.to_string())?
            }
        };
        problems.extend(crate::file_types::problems(&settings.file_types));
        Ok((settings, problems))
    }

    /// Top-level and per-language keys that aren't settings (likely typos),
    /// each with a suggestion when one is close.
    pub fn unknown_keys(text: &str) -> Vec<String> {
        let Ok(serde_json::Value::Object(map)) = serde_json::from_str::<serde_json::Value>(&strip_jsonc(text)) else {
            return Vec::new();
        };
        let describe = |key: &str, known: &[&'static str]| match theme::closest(key, known.iter().copied()) {
            Some(near) => format!("unknown setting \"{key}\" (did you mean \"{near}\"?)"),
            None => format!("unknown setting \"{key}\""),
        };
        let mut problems = Vec::new();
        for (key, value) in &map {
            if !TOP_LEVEL_KEYS.contains(&key.as_str()) && !EDITOR_KEYS.contains(&key.as_str()) {
                let all: Vec<&'static str> = TOP_LEVEL_KEYS.iter().chain(EDITOR_KEYS).copied().collect();
                problems.push(describe(key, &all));
            }
            if key == "languages"
                && let Some(languages) = value.as_object()
            {
                for overrides in languages.values().filter_map(|v| v.as_object()) {
                    for key in overrides.keys().filter(|k| !EDITOR_KEYS.contains(&k.as_str())) {
                        problems.push(describe(key, EDITOR_KEYS));
                    }
                }
            }
        }
        problems
    }

    /// Sets one top-level key in `settings.json`, keeping everything else.
    pub fn set(key: &str, value: Value) -> std::io::Result<()> {
        Self::update(key, |_| Some(value))
    }

    /// Removes a top-level key, so the option goes back to its default.
    pub fn remove(key: &str) -> std::io::Result<()> {
        Self::update(key, |_| None)
    }

    /// The visual effects level in effect: `visual_effects`, else the older
    /// `reduce_visual_effects` switch (on reads as Minimal), else Full.
    pub fn visual_effects(&self) -> VisualEffects {
        self.visual_effects.unwrap_or(if self.reduce_visual_effects == Some(true) {
            VisualEffects::Minimal
        } else {
            VisualEffects::Full
        })
    }

    /// Whether agent sessions notify (`agent_notifications`, on unless set).
    pub fn agent_notifications(&self) -> bool {
        self.agent_notifications.unwrap_or(true)
    }

    /// Whether working agent sessions keep the computer awake
    /// (`agent_keep_awake`, on unless set).
    pub fn agent_keep_awake(&self) -> bool {
        self.agent_keep_awake.unwrap_or(true)
    }

    /// Whether the editor's menu offers AI actions once AI is set up
    /// (`show_ai_actions`, on unless set).
    pub fn show_ai_actions(&self) -> bool {
        self.show_ai_actions.unwrap_or(true)
    }

    /// An agent session's text size, in points (`agent_font_size`, 15
    /// unless set, as Claude's apps read; held to `AGENT_FONT_SIZES`).
    pub fn agent_font_size(&self) -> f32 {
        self.agent_font_size.unwrap_or(DEFAULT_AGENT_FONT_SIZE).clamp(*AGENT_FONT_SIZES.start(), *AGENT_FONT_SIZES.end())
    }

    /// The minimap's width in pixels (100 unless set).
    pub fn minimap_width(&self) -> f32 {
        self.minimap_width.unwrap_or(DEFAULT_MINIMAP_WIDTH).clamp(MINIMAP_WIDTHS.0, MINIMAP_WIDTHS.1)
    }

    /// Whether Zen mode makes the window full screen.
    pub fn zen_full_screen(&self) -> bool {
        self.zen_full_screen.unwrap_or(true)
    }

    /// Zen mode's text column in characters (100 unless set).
    pub fn zen_width(&self) -> f32 {
        self.zen_width.unwrap_or(DEFAULT_ZEN_WIDTH).clamp(ZEN_WIDTHS.0, ZEN_WIDTHS.1)
    }

    /// Whether Zen mode keeps line numbers.
    pub fn zen_line_numbers(&self) -> bool {
        self.zen_line_numbers.unwrap_or(false)
    }

    /// Whether Zen mode keeps the editor's tabs.
    pub fn zen_tabs(&self) -> bool {
        self.zen_tabs.unwrap_or(false)
    }

    /// The side the sidebar sits on (left unless set).
    pub fn sidebar_dock(&self) -> SidebarDock {
        self.sidebar_dock.unwrap_or_default()
    }

    /// Writes the sidebar's side; the default (left) removes the key.
    pub fn set_sidebar_dock(dock: SidebarDock) -> std::io::Result<()> {
        if dock == SidebarDock::default() {
            Self::remove("sidebar_dock")
        } else {
            Self::set("sidebar_dock", dock.key().into())
        }
    }

    /// The window's layout style (Modern unless set).
    pub fn ui_style(&self) -> UiStyle {
        self.ui_style.unwrap_or_default()
    }

    /// Whether Git fetches in the background.
    pub fn auto_fetch(&self) -> bool {
        self.auto_fetch.unwrap_or(true)
    }

    /// Whether simple merge conflicts are resolved as soon as Git stops on them.
    pub fn auto_resolve_conflicts(&self) -> bool {
        self.auto_resolve_conflicts.unwrap_or(true)
    }

    /// Whether the title bar's project chip shows its round initial.
    pub fn project_avatar(&self) -> bool {
        self.project_avatar.unwrap_or(true)
    }

    /// Whether the activity bar is the narrower one, with smaller buttons.
    pub fn compact_activity_bar(&self) -> bool {
        self.compact_activity_bar.unwrap_or(false)
    }

    /// Where the tool buttons sit (the activity bar unless set).
    pub fn tools_location(&self) -> ToolsLocation {
        self.tools_location.unwrap_or_default()
    }

    /// What Open… does with a folder while a project is open (ask unless set).
    pub fn open_folder_in(&self) -> OpenFolderIn {
        self.open_folder_in.unwrap_or_default()
    }

    /// Whether a click in the file tree opens a preview tab (`preview_tabs`,
    /// on unless set).
    pub fn preview_tabs(&self) -> bool {
        self.preview_tabs.unwrap_or(true)
    }

    /// Writes what Open… does; the default (ask) removes the key.
    pub fn set_open_folder_in(choice: OpenFolderIn) -> std::io::Result<()> {
        if choice == OpenFolderIn::default() {
            Self::remove("open_folder_in")
        } else {
            Self::set("open_folder_in", choice.key().into())
        }
    }

    /// Writes where the tool buttons sit; the default (the activity bar) removes the key.
    pub fn set_tools_location(location: ToolsLocation) -> std::io::Result<()> {
        if location == ToolsLocation::default() {
            Self::remove("tools_location")
        } else {
            Self::set("tools_location", location.key().into())
        }
    }

    /// Writes the layout style; the default (Modern) removes the key.
    pub fn set_ui_style(style: UiStyle) -> std::io::Result<()> {
        if style == UiStyle::default() {
            Self::remove("ui_style")
        } else {
            Self::set("ui_style", style.key().into())
        }
    }

    /// Saves a visual effects level (Full, the default, by removing the key)
    /// and drops the older `reduce_visual_effects` switch, which would
    /// otherwise speak for it once `visual_effects` is gone.
    pub fn set_visual_effects(level: VisualEffects) -> std::io::Result<()> {
        Self::remove("reduce_visual_effects")?;
        if level == VisualEffects::default() {
            Self::remove("visual_effects")
        } else {
            Self::set("visual_effects", level.key().into())
        }
    }

    /// Rewrites one top-level key from its current value in the file (`None`
    /// when absent); returning `None` removes it. A file that doesn't parse is
    /// left alone, so a typo can't turn into lost settings.
    pub fn update(key: &str, f: impl FnOnce(Option<Value>) -> Option<Value>) -> std::io::Result<()> {
        let path = Self::path().ok_or_else(|| std::io::Error::other("no config directory"))?;
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let current = if text.trim().is_empty() {
            None
        } else {
            match serde_json::from_str::<Value>(&strip_jsonc(&text)) {
                Ok(Value::Object(mut map)) => map.remove(key),
                Ok(_) => return Err(std::io::Error::other("settings.json should contain an object")),
                Err(err) => return Err(std::io::Error::other(format!("settings.json has an error: {err}"))),
            }
        };
        let updated = match f(current) {
            Some(value) => {
                let text = if text.trim().is_empty() { "{\n}\n".to_string() } else { text.clone() };
                set_top_level_key(&text, key, &format_value(&value, 2))
            }
            None => remove_top_level_key(&text, key),
        };
        if updated == text {
            return Ok(());
        }
        crate::state::write_atomic(&path, updated.as_bytes())
    }

    /// Sets (`Some`) or removes `extensions.<extension>.<key>`, keeping the
    /// rest of the file (its comments too) as it is.
    pub fn set_extension_setting(extension: &str, key: &str, value: Option<Value>) -> std::io::Result<()> {
        let path = Self::path().ok_or_else(|| std::io::Error::other("no config directory"))?;
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        if !text.trim().is_empty() {
            match serde_json::from_str::<Value>(&strip_jsonc(&text)) {
                Ok(Value::Object(_)) => {}
                Ok(_) => return Err(std::io::Error::other("settings.json should contain an object")),
                Err(err) => return Err(std::io::Error::other(format!("settings.json has an error: {err}"))),
            }
        }
        let base = if text.trim().is_empty() { "{\n}\n".to_string() } else { text.clone() };
        let updated = set_key_path(&base, &["extensions", extension, key], value.as_ref());
        if updated == text || (text.trim().is_empty() && value.is_none()) {
            return Ok(());
        }
        crate::state::write_atomic(&path, updated.as_bytes())
    }

    /// Whether `key` is set in the top level of `settings.json`.
    pub fn is_set(&self, key: &str) -> bool {
        match key {
            "theme" => self.theme.is_some(),
            "light_theme" => self.light_theme.is_some(),
            "dark_theme" => self.dark_theme.is_some(),
            "base_keymap" => self.base_keymap.is_some(),
            "auto_save" => self.auto_save.is_some(),
            "auto_save_delay" => self.auto_save_delay.is_some(),
            "ui_font_size" => self.ui_font_size.is_some(),
            "editor_font_family" => self.editor_font_family.is_some(),
            "editor_font_size" => self.editor_font_size.is_some(),
            "editor_line_height" => self.editor_line_height.is_some(),
            "tab_size" => self.editor.tab_size.is_some(),
            "hard_tabs" => self.editor.hard_tabs.is_some(),
            "soft_wrap" => self.editor.soft_wrap.is_some(),
            "trim_trailing_whitespace" => self.editor.trim_trailing_whitespace.is_some(),
            "insert_final_newline" => self.editor.insert_final_newline.is_some(),
            "format_on_save" => self.editor.format_on_save.is_some(),
            "rulers" => self.editor.rulers.is_some(),
            "show_whitespace" => self.editor.show_whitespace.is_some(),
            "inlay_hints" => self.editor.inlay_hints.is_some(),
            "code_lens" => self.editor.code_lens.is_some(),
            "inline_values" => self.editor.inline_values.is_some(),
            "linked_editing" => self.editor.linked_editing.is_some(),
            "cursor_blink" => self.editor.cursor_blink.is_some(),
            "document_colors" => self.editor.document_colors.is_some(),
            "semantic_tokens" => self.editor.semantic_tokens.is_some(),
            "minimap" => self.editor.minimap.is_some(),
            "syntax_errors" => self.editor.syntax_errors.is_some(),
            "edit_predictions" => self.editor.edit_predictions.is_some(),
            "edit_prediction_provider" => self.edit_prediction_provider.is_some(),
            "claude_code_integration" => self.claude_code_integration.is_some(),
            "gemini_cli_integration" => self.gemini_cli_integration.is_some(),
            "agent_notifications" => self.agent_notifications.is_some(),
            "agent_keep_awake" => self.agent_keep_awake.is_some(),
            "show_ai_actions" => self.show_ai_actions.is_some(),
            "agent_font_size" => self.agent_font_size.is_some(),
            "dictation" => self.dictation.is_some(),
            "ai" => self.ai.is_some(),
            "minimap_width" => self.minimap_width.is_some(),
            "zen_full_screen" => self.zen_full_screen.is_some(),
            "zen_width" => self.zen_width.is_some(),
            "zen_line_numbers" => self.zen_line_numbers.is_some(),
            "zen_tabs" => self.zen_tabs.is_some(),
            "todo_patterns" => self.todo_patterns.is_some(),
            "vim_mode" => self.vim_mode.is_some(),
            "icon_theme" => self.icon_theme.is_some(),
            "visual_effects" => self.visual_effects.is_some() || self.reduce_visual_effects.is_some(),
            "sidebar_dock" => self.sidebar_dock.is_some(),
            "open_folder_in" => self.open_folder_in.is_some(),
            "preview_tabs" => self.preview_tabs.is_some(),
            "ui_style" => self.ui_style.is_some(),
            "project_avatar" => self.project_avatar.is_some(),
            "compact_activity_bar" => self.compact_activity_bar.is_some(),
            "tools_location" => self.tools_location.is_some(),
            "terminal_font_family" => self.terminal_font_family.is_some(),
            "terminal_font_size" => self.terminal_font_size.is_some(),
            "terminal_shell" => self.terminal_shell.is_some(),
            "terminal_option_as_meta" => self.terminal_option_as_meta.is_some(),
            "terminal_shell_integration" => self.terminal_shell_integration.is_some(),
            "run_configurations" => !self.run_configurations.is_empty(),
            "auto_update" => self.auto_update.is_some(),
            "auto_update_extensions" => !self.auto_update_extensions.is_empty(),
            "trust_all_projects" => self.trust_all_projects.is_some(),
            "native_grammars" => self.native_grammars.is_some(),
            "pull_strategy" => self.pull_strategy.is_some(),
            "auto_resolve_conflicts" => self.auto_resolve_conflicts.is_some(),
            "auto_fetch" => self.auto_fetch.is_some(),
            _ => false,
        }
    }

    /// Sets (`Some`) or clears one option in `languages.<language>`.
    pub fn set_language_option(language: Language, key: &str, value: Option<Value>) -> std::io::Result<()> {
        Self::update_language_entry("languages", language, |entry| {
            let mut options = entry.and_then(|v| v.as_object().cloned()).unwrap_or_default();
            match value {
                Some(value) => options.insert(key.to_string(), value),
                None => options.shift_remove(key),
            };
            (!options.is_empty()).then_some(Value::Object(options))
        })
    }

    /// Rewrites `<key>.<language name>` in a per-language map (`languages`,
    /// `language_servers`, `formatters`), dropping the map once it's empty.
    pub fn update_language_entry(
        key: &str,
        language: Language,
        f: impl FnOnce(Option<Value>) -> Option<Value>,
    ) -> std::io::Result<()> {
        Self::update(key, |map| {
            let mut map = map.and_then(|v| v.as_object().cloned()).unwrap_or_default();
            let name = language.name().to_string();
            // Replacing in place keeps the language where it was in the file.
            match f(map.get(&name).cloned()) {
                Some(value) => {
                    map.insert(name, value);
                }
                None => {
                    map.shift_remove(&name);
                }
            }
            (!map.is_empty()).then_some(Value::Object(map))
        })
    }

    /// These settings with the project settings that apply at `path` (a file
    /// or a folder) on top: what language servers, formatters and Run read.
    /// Editor options for a file come from `for_file`, which layers them per
    /// language.
    pub fn at(&self, path: &Path) -> Cow<'_, Settings> {
        let layers = crate::project_settings::layers(path);
        if layers.is_empty() {
            return Cow::Borrowed(self);
        }
        let mut settings = self.clone();
        for layer in &layers {
            settings.overlay(layer);
        }
        Cow::Owned(settings)
    }

    /// `project`'s settings over these: options and map entries it sets win,
    /// language server settings merge key by key, and its run configurations
    /// come first.
    fn overlay(&mut self, project: &Settings) {
        self.editor = project.editor.clone().or(std::mem::take(&mut self.editor));
        for (name, overrides) in &project.languages {
            let base = self.languages.remove(name).unwrap_or_default();
            self.languages.insert(name.clone(), overrides.clone().or(base));
        }
        self.language_servers.extend(project.language_servers.clone());
        self.formatters.extend(project.formatters.clone());
        for (id, over) in &project.lsp {
            let entry = self.lsp.entry(id.clone()).or_default();
            let merged = |base: &mut Option<Value>, over: &Option<Value>, dotted: bool| {
                let Some(over) = over else { return };
                let expand = |v: &Value| if dotted { crate::lsp::servers::expand_dotted(v) } else { v.clone() };
                let mut value = base.as_ref().map(expand).unwrap_or(Value::Null);
                crate::lsp::servers::merge(&mut value, &expand(over));
                *base = Some(value);
            };
            // Settings may be written with dotted sections on either side.
            merged(&mut entry.settings, &over.settings, true);
            merged(&mut entry.initialization_options, &over.initialization_options, false);
            if over.binary.is_some() {
                entry.binary = over.binary.clone();
            }
        }
        let user_runs = std::mem::take(&mut self.run_configurations);
        self.run_configurations = project.run_configurations.iter().cloned().chain(user_runs).collect();
    }

    /// Editor options for a file of `language` at `path`.
    pub fn for_file(&self, language: Language, path: Option<&Path>) -> FileSettings {
        // Lowest first: each layer's top-level options, then its language's.
        let mut layered = EditorSettings::language_default(language);
        let mut add = |settings: &Settings| {
            layered = settings.editor.clone().or(std::mem::take(&mut layered));
            if let Some(overrides) = settings.languages.get(language.name()) {
                layered = overrides.clone().or(std::mem::take(&mut layered));
            }
        };
        add(self);
        for layer in path.map(crate::project_settings::layers).unwrap_or_default() {
            add(&layer);
        }
        let config = path.map(EditorConfig::for_file).unwrap_or_default();
        let from_config = EditorSettings {
            tab_size: config.indent_size.or(config.tab_width),
            hard_tabs: config.hard_tabs,
            soft_wrap: None,
            trim_trailing_whitespace: config.trim_trailing_whitespace,
            insert_final_newline: config.insert_final_newline,
            format_on_save: None,
            rulers: None,
            show_whitespace: None,
            inlay_hints: None,
            code_lens: None,
            inline_values: None,
            linked_editing: None,
            cursor_blink: None,
            document_colors: None,
            semantic_tokens: None,
            minimap: None,
            syntax_errors: None,
            edit_predictions: None,
        };
        let s = from_config.or(layered);
        FileSettings {
            tab_size: s.tab_size.unwrap_or(4).clamp(1, 16),
            hard_tabs: s.hard_tabs.unwrap_or(false),
            indent_is_explicit: config.hard_tabs.is_some(),
            soft_wrap: s.soft_wrap.unwrap_or(false),
            trim_trailing_whitespace: s.trim_trailing_whitespace.unwrap_or(false),
            insert_final_newline: s.insert_final_newline.unwrap_or(false),
            format_on_save: s.format_on_save.unwrap_or(false),
            // .editorconfig's max_line_length when no ruler is set.
            rulers: s.rulers.or(config.max_line_length.map(|n| vec![n])).unwrap_or_default(),
            show_whitespace: s.show_whitespace.unwrap_or_default(),
            inlay_hints: s.inlay_hints.unwrap_or(true),
            code_lens: s.code_lens.unwrap_or(true),
            inline_values: s.inline_values.unwrap_or(true),
            linked_editing: s.linked_editing.unwrap_or(true),
            cursor_blink: s.cursor_blink.unwrap_or(true),
            document_colors: s.document_colors.unwrap_or(true),
            semantic_tokens: s.semantic_tokens.unwrap_or(true),
            minimap: s.minimap.unwrap_or(false),
            syntax_errors: s.syntax_errors.unwrap_or(true),
            edit_predictions: s.edit_predictions.unwrap_or(true),
        }
    }
}

// ---- Loading and live reload ------------------------------------------------------

/// When `settings.json` and `keymap.json` were last applied.
#[derive(Default)]
struct ConfigStamps {
    settings: Option<SystemTime>,
    keymap: Option<SystemTime>,
}

impl Global for ConfigStamps {}

fn modified(path: Option<PathBuf>) -> Option<SystemTime> {
    std::fs::metadata(path?).ok()?.modified().ok()
}

/// Removes the values in `settings.json`'s top-level object that `Settings`
/// can't read, reporting each. A language's overrides lose only their own
/// bad keys.
fn drop_invalid(map: &mut serde_json::Map<String, Value>, problems: &mut Vec<String>) {
    fn reads<T: serde::de::DeserializeOwned>(key: &str, value: &Value) -> Result<(), String> {
        let one = serde_json::Map::from_iter([(key.to_string(), value.clone())]);
        serde_json::from_value::<T>(Value::Object(one)).map(|_| ()).map_err(|e| e.to_string())
    }
    let keys: Vec<String> = map.keys().cloned().collect();
    for key in keys {
        let Err(err) = reads::<Settings>(&key, &map[&key]) else { continue };
        if key == "languages"
            && let Some(Value::Object(languages)) = map.get_mut(&key)
        {
            languages.retain(|name, overrides| {
                if let Value::Object(overrides) = overrides {
                    overrides.retain(|k, v| match reads::<EditorSettings>(k, v) {
                        Ok(()) => true,
                        Err(err) => {
                            problems.push(format!("languages.{name}.{k}: {err}"));
                            false
                        }
                    });
                }
                match reads::<HashMap<String, EditorSettings>>(name, overrides) {
                    Ok(()) => true,
                    Err(err) => {
                        problems.push(format!("languages.{name}: {err}"));
                        false
                    }
                }
            });
            continue;
        }
        problems.push(format!("{key}: {err}"));
        map.remove(&key);
    }
}

/// The settings in `settings.json` (`None` when it isn't valid JSON) and
/// problems to report.
fn settings_problems() -> (Option<Settings>, Vec<String>) {
    let text = Settings::path().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
    match Settings::parse_reporting(&text) {
        Ok((settings, problems)) => (Some(settings), problems.into_iter().map(|p| format!("settings.json: {p}")).collect()),
        Err(err) => (None, vec![format!("settings.json: {err}")]),
    }
}

/// Loads the settings and key bindings at startup. Returns problems with
/// the user's files, for the first window to show.
pub fn init(cx: &mut App) -> Vec<String> {
    let (settings, mut problems) = settings_problems();
    let settings = settings.unwrap_or_default();
    problems.extend(unknown_key_problems());
    crate::trust::set_trust_all(settings.trust_all_projects == Some(true));
    crate::file_types::set_user(&settings.file_types);
    cx.set_global(settings);
    problems.extend(keymap::install(cx));
    crate::schemas::init(cx);
    cx.set_global(ConfigStamps { settings: modified(Settings::path()), keymap: modified(keymap::keymap_path()) });
    problems
}

fn unknown_key_problems() -> Vec<String> {
    let text = Settings::path().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
    Settings::unknown_keys(&text).into_iter().map(|p| format!("settings.json: {p}")).collect()
}

/// Re-applies `settings.json` and `keymap.json` if they changed on disk since
/// they were last applied (after saving them in Kuana, or editing elsewhere).
/// A broken file keeps the previous state. Returns problems to report.
pub fn reload_if_changed(cx: &mut App) -> Vec<String> {
    let (settings_time, keymap_time) = (modified(Settings::path()), modified(keymap::keymap_path()));
    let (old_settings, old_keymap) =
        cx.try_global::<ConfigStamps>().map_or((None, None), |s| (s.settings, s.keymap));
    let mut problems = Vec::new();
    if settings_time != old_settings {
        let (settings, invalid) = settings_problems();
        problems.extend(invalid);
        if let Some(settings) = settings {
            problems.extend(unknown_key_problems());
            problems.extend(crate::file_types::unknown_languages(&settings.file_types).into_iter().map(|p| format!("settings.json: {p}")));
            let old = Settings::get(cx);
            let theme_changed = (&settings.theme, &settings.light_theme, &settings.dark_theme) != (&old.theme, &old.light_theme, &old.dark_theme);
            let overrides_changed = settings.theme_overrides != old.theme_overrides;
            let icons_changed = settings.icon_theme != Settings::get(cx).icon_theme;
            let trust_all = settings.trust_all_projects == Some(true);
            if trust_all != (Settings::get(cx).trust_all_projects == Some(true)) {
                crate::trust::set_trust_all(trust_all);
                crate::trust::changed(cx);
            }
            let native_changed = settings.native_grammars != Settings::get(cx).native_grammars;
            crate::file_types::set_user(&settings.file_types);
            cx.set_global(settings.clone());
            if native_changed {
                crate::extensions::reload(cx);
            }
            if icons_changed {
                crate::extensions::apply_icon_theme(cx);
            }
            // No theme set (any more) means the default one; "System", the one
            // for the system's mode now.
            if theme_changed && !theme::apply_wanted(cx) {
                problems.push(theme::missing_theme(&theme::wanted(&settings, theme::system_appearance(cx))));
            }
            if overrides_changed {
                // The theme shown again, with its overrides as they are now.
                let shown = theme::Theme::get(cx).name.to_string();
                theme::apply_theme(&shown, cx);
                problems.extend(theme::override_problems(&settings, cx));
            }
            theme::apply_fonts(cx);
        }
    }
    // Project settings files are checked in the background (each is a
    // request to the host on a remote project): `Workspace::check_config`.
    problems.extend(crate::project_settings::take_problems());
    // A different base keymap needs the bindings rebuilt too.
    let installed = cx.try_global::<keymap::Installed>().map(|i| i.0);
    if keymap_time != old_keymap || installed != Some(Settings::get(cx).base_keymap.unwrap_or_default()) {
        problems.extend(keymap::install(cx));
    }
    cx.set_global(ConfigStamps { settings: settings_time, keymap: keymap_time });
    problems
}

/// Applies `settings.json` now, after Kuana changed it itself (a quick second
/// write can share the first one's modified time).
pub fn reload_now(cx: &mut App) -> Vec<String> {
    let keymap = cx.try_global::<ConfigStamps>().and_then(|s| s.keymap);
    cx.set_global(ConfigStamps { settings: None, keymap });
    reload_if_changed(cx)
}

/// Applies `keymap.json` now, after Kuana changed it itself.
pub fn reload_keymap_now(cx: &mut App) -> Vec<String> {
    let settings = cx.try_global::<ConfigStamps>().and_then(|s| s.settings);
    cx.set_global(ConfigStamps { settings, keymap: None });
    reload_if_changed(cx)
}

/// Problems found at startup, shown by the first window and then cleared.
#[derive(Default)]
pub struct StartupProblems(pub Vec<String>);

impl Global for StartupProblems {}

/// Written by Open Settings when there's no file yet: every option, commented
/// out at its default.
pub const SETTINGS_TEMPLATE: &str = r##"// Kuana settings. Changes apply when you save this file.
// Comments and trailing commas are allowed. A project can add its own in
// .kuana/settings.json (Open Project Settings), which go over these there.
{
  // "theme": "Ember",
  // With "theme": "System", the theme follows the system's light or dark mode:
  // "light_theme": "Clay Light",
  // "dark_theme": "Ember",
  // Colors over a theme's, by its name, with the keys a theme file takes
  // ("colors" and "syntax", where any capture name a grammar uses works).
  // "theme_overrides": {
  //   "Ember": { "syntax": { "preproc": "#d19a66" }, "colors": { "selection": "#3a3f4b" } }
  // },

  // The shortcuts to start from: "JetBrains", "VSCode", "SublimeText" or "Zed".
  // keymap.json goes on top.
  // "base_keymap": "JetBrains",

  // "off", "after_delay", "on_focus_change" or "on_window_change"
  // "auto_save": "after_delay",
  // "auto_save_delay": 1000,

  // The size of the window's own text: tabs, menus and panels (10 to 18).
  // The file tree's names are a point larger.
  // "ui_font_size": 13,

  // "editor_font_family": "JetBrains Mono",
  // "editor_font_size": 14,
  // Line height as a multiple of the font size.
  // "editor_line_height": 1.6,

  // Columns per indent level and per tab. A file's own indentation and
  // .editorconfig take precedence.
  // "tab_size": 4,
  // "hard_tabs": false,
  // "soft_wrap": false,
  // "trim_trailing_whitespace": false,
  // "insert_final_newline": false,
  // Reformat on Save (auto-save doesn't reformat while you type).
  // "format_on_save": false,
  // Vertical guides at these columns (.editorconfig's max_line_length
  // when unset).
  // "rulers": [80, 120],
  // Mark spaces and tabs: "selection", "boundary" (indentation and line
  // ends), "trailing", "all" or "none".
  // "show_whitespace": "selection",
  // Types and parameter names from the language server, in the text.
  // "inlay_hints": true,
  // The language server's code lenses above lines ("3 references", "▶ Run").
  // "code_lens": true,
  // Paused in the debugger, variables' values after the lines that name them.
  // "inline_values": true,
  // Typing in a tag's name (HTML, JSX) renames its closing or opening tag too.
  // "linked_editing": true,
  // The caret blinks; it stops, staying on, 10 seconds after it last moved.
  // "cursor_blink": true,
  // A swatch before each color in CSS (and colors from language servers); click it to pick another.
  // "document_colors": true,
  // The language server's colors over the syntax colors (types, parameters, macros,
  // mutable variables underlined), for servers that have them.
  // "semantic_tokens": true,
  // The document in miniature at the editor's right edge, in place of the
  // scrollbar, and its width in pixels.
  // "minimap": false,
  // "minimap_width": 100,
  // Parse errors in Problems when no language server covers the file. On
  // for built-in languages, off for extensions' (their grammars may reject
  // valid code); set it per language under "languages".
  // "syntax_errors": true,
  // Vim keys (Normal, Insert and Visual modes).
  // "vim_mode": false,
  // Words that make a comment a TODO item (in any case), for the TODO list
  // and the editor's highlight.
  // "todo_patterns": ["TODO", "FIXME", "HACK", "XXX"],

  // Ghost-text suggestions after the caret, accepted with Tab: "none",
  // "copilot" (GitHub Copilot; sign in from the status bar) or "ai" (the
  // model chosen under "ai": its "completion_model", else its "model"). Code
  // goes to the provider only when this is set; "edit_predictions": false
  // turns them off per language or project.
  // "edit_prediction_provider": "none",
  // "edit_predictions": true,
  // Claude Code running in a terminal sees the selection here, reads the
  // problems Kuana shows and proposes edits as diffs (its /ide command).
  // "claude_code_integration": true,
  // Gemini CLI running in a terminal knows which files are open here and
  // what's selected, and proposes edits as diffs (its /ide enable command).
  // "gemini_cli_integration": true,
  // Agent sessions: a system notification when one finishes or needs your
  // answer while you're elsewhere, and the computer kept awake while one works.
  // "agent_notifications": true,
  // "agent_keep_awake": true,
  // AI actions (Inline Assist, Explain, Ask and Fix with Agent) in the
  // editor's right-click menu; they show only once AI is set up.
  // "show_ai_actions": true,
  // The size of an agent session's text: messages, answers, steps, composer.
  // "agent_font_size": 15,
  // Dictation (the mic in an agent's composer, Edit → Dictate): the language
  // spoken (the system's unless set), and where speech becomes text: "system"
  // (the computer's own recognition, macOS and Windows) or "service" (a
  // transcription service, Linux's only: an AI provider that transcribes,
  // "openai", "groq" or "custom" for a Whisper server, with its model).
  // "dictation": { "language": "en-US", "engine": "system", "provider": "openai", "model": "gpt-4o-mini-transcribe" },

  // AI: the model provider Kuana's agent, inline assist and commit messages
  // use. Nothing is sent anywhere until a provider is chosen; keys live in the
  // system keychain (Settings → AI), or come from the provider's environment
  // variable (ANTHROPIC_API_KEY, OPENAI_API_KEY…).
  // "ai": { "provider": "anthropic", "model": "claude-opus-5-5", "effort": "medium",
  //         "providers": { "ollama": { "url": "http://localhost:11434/v1" } },
  //         // MCP servers every agent session gets (their tools):
  //         "mcp_servers": { "github": { "command": "github-mcp-server", "args": ["stdio"], "env": {} } } },

  // File icons from an extension's icon theme (Zed's format), by name.
  // "icon_theme": "Soft Charmed Icons",
  // How much decoration the interface draws: "full", "reduced" (solid
  // colors instead of gradients) or "minimal" (also no shadows, glows or
  // animations).
  // "visual_effects": "full",
  // Which side of the editor the sidebar (Files, Commit) sits on: "left" or
  // "right".
  // "sidebar_dock": "left",
  // What Open… does with a folder while a project is open: "ask" (this
  // window, a new window, or add it to the project), "new_window",
  // "this_window" or "add_to_project".
  // "open_folder_in": "ask",
  // A click in the file tree opens the file in a preview tab (its name in
  // italics), which the next click replaces; a double click, an edit or a
  // double click on the tab keeps it open.
  // "preview_tabs": true,
  // The window's layout: "modern" (rounded islands with gaps between them,
  // browser-like tabs) or "classic" (square areas separated by lines,
  // rectangular tabs).
  // "ui_style": "modern",
  // The round initial before the project's name in the title bar.
  // "project_avatar": true,
  // A narrower activity bar beside the sidebar, with smaller buttons and icons
  // (the title bar's buttons' size), for more room.
  // "compact_activity_bar": false,
  // Where the tool buttons (Run, Debug, the panels' toggles, Search,
  // Extensions, Settings) sit: "activity_bar" (a column beside the sidebar,
  // its views as vertical tabs, the tabs in the window's top row) or
  // "title_bar" (a title bar row of their own, the tabs under it, the
  // sidebar's views as tabs like the editor's).
  // "tools_location": "activity_bar",
  // Zen mode (Toggle Zen Mode) hides everything but the editor and centers its
  // text: whether it goes full screen, the text column's width in characters,
  // and whether line numbers and the editor's tabs stay.
  // "zen_full_screen": true,
  // "zen_width": 100,
  // "zen_line_numbers": false,
  // "zen_tabs": false,

  // Per-language overrides, by the name shown in the status bar.
  // "languages": {
  //   "Markdown": { "soft_wrap": true },
  //   "Python": { "tab_size": 4 }
  // },

  // Languages for files their extension doesn't give, by the name in the
  // status bar: extensions, file names, or globs over the path (in any folder
  // unless they start with "/" or "**"). They go over the languages' own.
  // "file_types": {
  //   "Shell": ["*.env", "Jenkinsfile"],
  //   "Markdown": ["docs/**/*.txt"]
  // },

  // Language servers are found on PATH or in the project's node_modules.
  // false turns one off; a command replaces the built-in choice.
  // "language_servers": {
  //   "Python": ["pylsp"],
  //   "Markdown": false
  // },

  // Per server (by id; Zed's ids work too): settings it asks for, initialization
  // options (applied when it restarts) and another program to run.
  // "lsp": {
  //   "basedpyright": { "settings": { "basedpyright.analysis": { "typeCheckingMode": "strict" } } },
  //   "rust-analyzer": { "initialization_options": { "check": { "command": "clippy" } } },
  //   "gopls": { "binary": { "path": "/opt/go/bin/gopls" } }
  // },

  // Per debugger an extension provides (by name): a copy you installed, used
  // instead of one the extension would download.
  // "dap": {
  //   "netcoredbg": { "binary": "/opt/netcoredbg/netcoredbg" }
  // },

  // Per extension (by id): settings its code reads, as it documents them.
  // "extensions": {
  //   "docker-view": { "context": "colima" }
  // },

  // Reformat Code uses the project's own formatter (e.g. its Prettier), then
  // the language server, then a formatter on PATH. To choose: a command that
  // reads stdin and writes stdout ({file} is the file's path),
  // "language_server", or false.
  // "formatters": {
  //   "Python": ["black", "--quiet", "-"],
  //   "TypeScript": "language_server"
  // },

  // The terminal's font and size; the editor's font, a point smaller, by
  // default. A Nerd Font here shows prompts' icons (Starship, Powerlevel10k).
  // "terminal_font_family": "JetBrainsMono Nerd Font",
  // "terminal_font_size": 12,

  // The terminal's shell; your login shell by default.
  // "terminal_shell": ["/opt/homebrew/bin/fish", "--login"],

  // macOS: Option acts as Meta in the terminal (Option+B sends Escape, b:
  // the shell's word moves, Emacs keys) instead of typing ∫. Alt always
  // does on Windows and Linux.
  // "terminal_option_as_meta": true,

  // Shell integration for zsh, bash and fish: each command marked at the
  // terminal's edge with how it ended, jumping between commands, copying one's
  // output, links relative to the shell's folder. New terminals only.
  // "terminal_shell_integration": true,

  // How Update Project (pull) combines incoming commits with yours when
  // both branches have new ones: "merge", "rebase" or "ff_only" (stop
  // instead). Unset, your Git config's pull.rebase / pull.ff decide, else
  // Update Project asks the first time it happens.
  // "pull_strategy": "rebase",

  // When a merge, rebase or pull stops on conflicts, combine the simple ones
  // right away: those where the two sides changed different words, made the
  // same change, or added different imports or dependencies.
  // "auto_resolve_conflicts": true,

  // Fetch from the remotes every few minutes while the window is in use, so
  // commits waiting to be pulled show in the title bar early.
  // "auto_fetch": true,

  // More entries for Run… (detected ones include cargo, npm scripts, go,
  // make and pytest).
  // "run_configurations": [
  //   { "name": "Serve docs", "command": "mkdocs serve", "cwd": "docs" }
  // ],

  // Download new versions in the background; Restart to Update installs them.
  // "auto_update": true,

  // Extensions installed from the registry update by themselves; false keeps
  // one at the version you have.
  // "auto_update_extensions": { "oracle-sql": false },

  // Run language servers, formatters and project tools in every folder
  // without asking (no Restricted Mode). Not recommended.
  // "trust_all_projects": false,

  // Compile extensions' grammars to native code with your C compiler
  // instead of WebAssembly (only for extensions in trusted folders).
  // "native_grammars": false
}
"##;

// ---- JSON with comments ---------------------------------------------------------

pub use kuana_core::jsonc::strip as strip_jsonc;

/// The index just past the string literal starting at `start`.
fn skip_string(bytes: &[u8], start: usize) -> usize {
    let mut i = start + 1;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'"' => return i + 1,
            _ => i += 1,
        }
    }
    bytes.len()
}

/// Skips whitespace and comments.
fn skip_trivia(text: &str, mut i: usize) -> usize {
    let bytes = text.as_bytes();
    loop {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if text[i..].starts_with("//") {
            i = text[i..].find('\n').map_or(bytes.len(), |e| i + e);
        } else if text[i..].starts_with("/*") {
            i = text[i + 2..].find("*/").map_or(bytes.len(), |e| i + 2 + e + 2);
        } else {
            return i;
        }
    }
}

/// The end of the JSON value starting at `start`.
fn skip_value(text: &str, start: usize) -> usize {
    let bytes = text.as_bytes();
    let mut depth = 0usize;
    let mut i = start;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => {
                i = skip_string(bytes, i);
                if depth == 0 {
                    return i;
                }
                continue;
            }
            b'/' if matches!(bytes.get(i + 1), Some(b'/' | b'*')) => {
                i = skip_trivia(text, i);
                continue;
            }
            b'{' | b'[' => depth += 1,
            b'}' | b']' => {
                if depth == 0 {
                    return i;
                }
                depth -= 1;
                if depth == 0 {
                    return i + 1;
                }
            }
            b',' if depth == 0 => return i,
            b if depth == 0 && b.is_ascii_whitespace() => return i,
            _ => {}
        }
        i += 1;
    }
    i
}

/// Formats a value for `settings.json`: short lists and objects of plain
/// values on one line, anything nested spread over lines and indented to
/// sit under a key at `indent` columns.
pub fn format_value(value: &Value, indent: usize) -> String {
    let plain = |v: &Value| !matches!(v, Value::Array(_) | Value::Object(_));
    let inline = match value {
        Value::Array(items) if items.is_empty() => return "[]".into(),
        Value::Object(map) if map.is_empty() => return "{}".into(),
        Value::Array(items) if items.iter().all(plain) => {
            Some(format!("[{}]", items.iter().map(Value::to_string).collect::<Vec<_>>().join(", ")))
        }
        Value::Object(map) if map.values().all(plain) => {
            let entries: Vec<String> = map.iter().map(|(k, v)| format!("{}: {v}", Value::from(k.as_str()))).collect();
            Some(format!("{{ {} }}", entries.join(", ")))
        }
        Value::Array(_) | Value::Object(_) => None,
        plain => return plain.to_string(),
    };
    if let Some(line) = inline.filter(|l| indent + l.len() <= 90) {
        return line;
    }
    let pad = " ".repeat(indent + 2);
    let close = " ".repeat(indent);
    match value {
        Value::Array(items) => {
            let items: Vec<String> = items.iter().map(|v| format!("{pad}{}", format_value(v, indent + 2))).collect();
            format!("[\n{}\n{close}]", items.join(",\n"))
        }
        Value::Object(map) => {
            let entries: Vec<String> = map
                .iter()
                .map(|(k, v)| format!("{pad}{}: {}", Value::from(k.as_str()), format_value(v, indent + 2)))
                .collect();
            format!("{{\n{}\n{close}}}", entries.join(",\n"))
        }
        _ => unreachable!("plain values returned above"),
    }
}

/// Removes `"key": value` from the top-level object of a JSONC document,
/// with its comma and, when it had the line to itself, its line.
pub fn remove_top_level_key(text: &str, key: &str) -> String {
    let bytes = text.as_bytes();
    let open = skip_trivia(text, 0);
    if bytes.get(open) != Some(&b'{') {
        return text.to_string();
    }
    let mut i = open + 1;
    let mut previous_end = None;
    loop {
        i = skip_trivia(text, i);
        if bytes.get(i) != Some(&b'"') {
            return text.to_string();
        }
        let key_start = i;
        let key_end = skip_string(bytes, i);
        let found: Option<String> = serde_json::from_str(&text[i..key_end]).ok();
        let colon = skip_trivia(text, key_end);
        if bytes.get(colon) != Some(&b':') {
            return text.to_string();
        }
        let value_start = skip_trivia(text, colon + 1);
        let value_end = skip_value(text, value_start);
        let after = skip_trivia(text, value_end);
        if found.as_deref() == Some(key) {
            let mut start = key_start;
            let mut end = value_end;
            // The comma that separated this entry goes too: its own, or for
            // the last entry the previous one's.
            let mut stray_comma = None;
            if bytes.get(after) == Some(&b',') {
                end = after + 1;
                while matches!(bytes.get(end), Some(b' ' | b'\t')) {
                    end += 1;
                }
            } else if let Some(previous) = previous_end {
                let comma = skip_trivia(text, previous);
                if bytes.get(comma) == Some(&b',') {
                    stray_comma = Some(comma);
                }
            }
            let line_start = text[..start].rfind('\n').map_or(0, |n| n + 1);
            let line_end = text[end..].find('\n').map_or(text.len(), |n| end + n);
            if text[line_start..start].trim().is_empty() && text[end..line_end].trim().is_empty() {
                start = line_start;
                end = (line_end + 1).min(text.len());
            }
            return match stray_comma {
                Some(c) => format!("{}{}{}", &text[..c], &text[c + 1..start], &text[end..]),
                None => format!("{}{}", &text[..start], &text[end..]),
            };
        }
        previous_end = Some(value_end);
        i = after;
        if bytes.get(i) == Some(&b',') {
            i += 1;
        }
    }
}

/// Replaces (or adds) `"key": value` in the top-level object of a JSONC
/// document, leaving the rest of the text untouched.
pub fn set_top_level_key(text: &str, key: &str, value: &str) -> String {
    set_key_indented(text, key, value, 0)
}

/// `set_top_level_key` for an object whose own lines are indented `depth`
/// spaces (an object nested in the file): a new entry goes `depth + 2` in.
fn set_key_indented(text: &str, key: &str, value: &str, depth: usize) -> String {
    let pad = " ".repeat(depth + 2);
    let bytes = text.as_bytes();
    let open = skip_trivia(text, 0);
    if bytes.get(open) != Some(&b'{') {
        return format!("{{\n  {}: {value}\n}}\n", serde_json::Value::from(key));
    }
    let mut i = open + 1;
    let mut last_value_end = None;
    loop {
        i = skip_trivia(text, i);
        match bytes.get(i) {
            Some(b'"') => {
                let key_end = skip_string(bytes, i);
                let found: Option<String> = serde_json::from_str(&text[i..key_end]).ok();
                let colon = skip_trivia(text, key_end);
                if bytes.get(colon) != Some(&b':') {
                    break;
                }
                let value_start = skip_trivia(text, colon + 1);
                let value_end = skip_value(text, value_start);
                if found.as_deref() == Some(key) {
                    return format!("{}{value}{}", &text[..value_start], &text[value_end..]);
                }
                last_value_end = Some(value_end);
                i = skip_trivia(text, value_end);
                if bytes.get(i) == Some(&b',') {
                    i += 1;
                }
            }
            Some(b'}') => break,
            _ => break,
        }
    }
    let entry = format!("{}: {value}", serde_json::Value::from(key));
    match last_value_end {
        // After the last entry; add a comma unless one is already there.
        Some(end) => {
            let after = skip_trivia(text, end);
            if bytes.get(after) == Some(&b',') {
                format!("{}\n{pad}{entry},{}", &text[..after + 1], &text[after + 1..])
            } else {
                // Keep a comment that ends the last entry's line on that line.
                let line_end = text[end..].find('\n').map_or(text.len(), |n| end + n);
                let rest = text[end..line_end].trim();
                if rest.is_empty() || rest.starts_with("//") {
                    format!("{},{}\n{pad}{entry}{}", &text[..end], &text[end..line_end], &text[line_end..])
                } else {
                    format!("{},\n{pad}{entry}{}", &text[..end], &text[end..])
                }
            }
        }
        // An object with no entries (maybe only comments): add before `}`.
        None => {
            let close = text[open..].rfind('}').map_or(text.len(), |c| open + c);
            let before = text[..close].trim_end_matches([' ', '\t']);
            let newline = if before.ends_with('\n') { "" } else { "\n" };
            // A nested `{}` closes on a line of its own, at its key's indent.
            let close_pad = if depth > 0 && !before.ends_with('\n') { " ".repeat(depth) } else { String::new() };
            format!("{before}{newline}{pad}{entry}\n{close_pad}{}", &text[close..])
        }
    }
}

/// Where the value of the top-level `key` is in a JSONC object's text.
fn value_span(text: &str, key: &str) -> Option<(usize, usize)> {
    let bytes = text.as_bytes();
    let open = skip_trivia(text, 0);
    if bytes.get(open) != Some(&b'{') {
        return None;
    }
    let mut i = open + 1;
    loop {
        i = skip_trivia(text, i);
        if bytes.get(i) != Some(&b'"') {
            return None;
        }
        let key_end = skip_string(bytes, i);
        let found: Option<String> = serde_json::from_str(&text[i..key_end]).ok();
        let colon = skip_trivia(text, key_end);
        if bytes.get(colon) != Some(&b':') {
            return None;
        }
        let value_start = skip_trivia(text, colon + 1);
        let value_end = skip_value(text, value_start);
        if found.as_deref() == Some(key) {
            return Some((value_start, value_end));
        }
        i = skip_trivia(text, value_end);
        if bytes.get(i) == Some(&b',') {
            i += 1;
        }
    }
}

/// Sets (`Some`) or removes the key at `path` (`["extensions", id, key]`)
/// in a JSONC document, editing only the innermost object that already
/// exists, so comments and order elsewhere, nested ones included, stay.
/// Objects left empty by a removal go too.
pub fn set_key_path(text: &str, path: &[&str], value: Option<&Value>) -> String {
    set_path_at(text, path, value, 0)
}

fn set_path_at(text: &str, path: &[&str], value: Option<&Value>, depth: usize) -> String {
    let Some((&key, rest)) = path.split_first() else { return text.to_string() };
    if rest.is_empty() {
        return match value {
            Some(value) => set_key_indented(text, key, &format_value(value, depth + 2), depth),
            None => remove_top_level_key(text, key),
        };
    }
    match value_span(text, key) {
        Some((start, end)) if text.as_bytes().get(start) == Some(&b'{') => {
            let inner = set_path_at(&text[start..end], rest, value, depth + 2);
            let empty = serde_json::from_str::<Value>(&strip_jsonc(&inner)).is_ok_and(|v| v.as_object().is_some_and(|m| m.is_empty()));
            if value.is_none() && empty {
                remove_top_level_key(text, key)
            } else {
                format!("{}{inner}{}", &text[..start], &text[end..])
            }
        }
        // Missing (or not an object, which is replaced): nothing to remove,
        // else the rest of the path as a new object.
        _ => match value {
            None => text.to_string(),
            Some(value) => set_key_indented(text, key, &nested_object(rest, value, depth + 2), depth),
        },
    }
}

/// `{ "a": { "b": value } }` for `path` = `[a, b]`, an entry per line, so
/// keys added to these objects later line up (`format_value` would put a
/// short one on one line).
fn nested_object(path: &[&str], value: &Value, depth: usize) -> String {
    let Some((&key, rest)) = path.split_first() else { return format_value(value, depth) };
    let inner = nested_object(rest, value, depth + 2);
    format!("{{\n{}{}: {inner}\n{}}}", " ".repeat(depth + 2), Value::from(key), " ".repeat(depth))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_wrong_value_loses_only_its_own_setting() {
        let (s, problems) = Settings::parse_reporting(r#"{"theme": "Nord", "tab_size": "4"}"#).unwrap();
        assert_eq!(s.theme.as_deref(), Some("Nord"));
        assert_eq!(s.editor.tab_size, None);
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].starts_with("tab_size: invalid type"), "{problems:?}");

        // An option value from a newer Kuana, and bad keys inside a language's overrides.
        let text = r#"{"auto_save": "sometimes", "vim_mode": true,
            "languages": {"Go": {"tab_size": 8, "soft_wrap": "yes"}, "Rust": 3}}"#;
        let (s, problems) = Settings::parse_reporting(text).unwrap();
        assert_eq!((s.auto_save, s.vim_mode), (None, Some(true)));
        assert_eq!(s.languages["Go"].tab_size, Some(8));
        assert!(!s.languages.contains_key("Rust"));
        assert_eq!(problems.len(), 3, "{problems:?}");
        assert!(problems.iter().any(|p| p.starts_with("languages.Go.soft_wrap: ")), "{problems:?}");
        assert!(problems.iter().any(|p| p.starts_with("languages.Rust: ")), "{problems:?}");
    }

    #[test]
    fn parses_jsonc() {
        let text = r#"// Settings
{
  "theme": "Nord", // inline
  /* block */ "tab_size": 2,
  "languages": { "Go": { "tab_size": 8, }, },
}"#;
        let s = Settings::parse(text).unwrap();
        assert_eq!(s.theme.as_deref(), Some("Nord"));
        assert_eq!(s.editor.tab_size, Some(2));
        assert_eq!(s.languages["Go"].tab_size, Some(8));
        // Comment markers inside strings are text.
        assert_eq!(Settings::parse(r#"{"theme": "a // b /* c"}"#).unwrap().theme.as_deref(), Some("a // b /* c"));
        assert!(Settings::parse("{ \"tab_size\": ").is_err());
        assert!(Settings::parse(SETTINGS_TEMPLATE).unwrap() == Settings::default());
    }

    #[test]
    fn syntax_errors_are_on_for_built_in_languages_unless_turned_off() {
        let on = |json: &str, language| Settings::parse(json).unwrap().for_file(language, None).syntax_errors;
        assert!(on("{}", Language::Rust));
        assert!(!on(r#"{"syntax_errors": false}"#, Language::Rust));
        assert!(!on(r#"{"languages": {"Go": {"syntax_errors": false}}}"#, Language::Go));
        assert!(on(r#"{"languages": {"Go": {"syntax_errors": false}}}"#, Language::Rust));
        assert!(Settings::unknown_keys(r#"{"languages": {"SQL": {"syntax_errors": true}}}"#).is_empty());
    }

    #[test]
    fn reads_the_sidebar_dock() {
        let dock = |json: &str| Settings::parse(json).unwrap().sidebar_dock();
        assert_eq!(dock("{}"), SidebarDock::Left);
        assert_eq!(dock(r#"{"sidebar_dock": "right"}"#), SidebarDock::Right);
        assert_eq!(dock(r#"{"sidebar_dock": "left"}"#), SidebarDock::Left);
        assert!(Settings::unknown_keys(r#"{"sidebar_dock": "right"}"#).is_empty());
        assert_eq!(SidebarDock::Left.other(), SidebarDock::Right);
    }

    #[test]
    fn reads_the_ui_style() {
        let style = |json: &str| Settings::parse(json).unwrap().ui_style();
        assert_eq!(style("{}"), UiStyle::Modern);
        assert_eq!(style(r#"{"ui_style": "classic"}"#), UiStyle::Classic);
        assert_eq!(style(r#"{"ui_style": "modern"}"#), UiStyle::Modern);
        assert!(Settings::unknown_keys(r#"{"ui_style": "classic"}"#).is_empty());
    }

    #[test]
    fn zen_mode_options_have_defaults_and_limits() {
        let parsed = |json: &str| Settings::parse(json).unwrap();
        let plain = parsed("{}");
        assert!(plain.zen_full_screen() && !plain.zen_line_numbers() && !plain.zen_tabs());
        assert_eq!(plain.zen_width(), DEFAULT_ZEN_WIDTH);
        let set = r#"{"zen_full_screen": false, "zen_width": 1000, "zen_line_numbers": true, "zen_tabs": true}"#;
        let custom = parsed(set);
        assert!(!custom.zen_full_screen() && custom.zen_line_numbers() && custom.zen_tabs());
        assert_eq!(custom.zen_width(), ZEN_WIDTHS.1);
        assert_eq!(parsed(r#"{"zen_width": 10}"#).zen_width(), ZEN_WIDTHS.0);
        assert!(Settings::unknown_keys(set).is_empty());
        for key in ["zen_full_screen", "zen_width", "zen_line_numbers", "zen_tabs"] {
            assert!(custom.is_set(key), "{key}");
            assert!(!plain.is_set(key), "{key}");
        }
    }

    #[test]
    fn shows_the_project_avatar_unless_turned_off() {
        let avatar = |json: &str| Settings::parse(json).unwrap().project_avatar();
        assert!(avatar("{}"));
        assert!(!avatar(r#"{"project_avatar": false}"#));
        assert!(Settings::unknown_keys(r#"{"project_avatar": false}"#).is_empty());
    }

    #[test]
    fn reads_the_tools_location() {
        let location = |json: &str| Settings::parse(json).unwrap().tools_location();
        assert_eq!(location("{}"), ToolsLocation::ActivityBar);
        assert_eq!(location(r#"{"tools_location": "title_bar"}"#), ToolsLocation::TitleBar);
        assert_eq!(location(r#"{"tools_location": "activity_bar"}"#), ToolsLocation::ActivityBar);
        assert!(Settings::unknown_keys(r#"{"tools_location": "title_bar"}"#).is_empty());
    }

    #[test]
    fn the_activity_bar_is_full_size_unless_compact() {
        let compact = |json: &str| Settings::parse(json).unwrap().compact_activity_bar();
        assert!(!compact("{}"));
        assert!(compact(r#"{"compact_activity_bar": true}"#));
        assert!(Settings::unknown_keys(r#"{"compact_activity_bar": true}"#).is_empty());
    }

    #[test]
    fn reads_visual_effects_levels_and_the_older_switch() {
        let level = |json: &str| Settings::parse(json).unwrap().visual_effects();
        assert_eq!(level("{}"), VisualEffects::Full);
        assert_eq!(level(r#"{"visual_effects": "reduced"}"#), VisualEffects::Reduced);
        assert_eq!(level(r#"{"visual_effects": "minimal"}"#), VisualEffects::Minimal);
        // The switch it replaced: on is Minimal, off is Full.
        assert_eq!(level(r#"{"reduce_visual_effects": true}"#), VisualEffects::Minimal);
        assert_eq!(level(r#"{"reduce_visual_effects": false}"#), VisualEffects::Full);
        // A level wins over the older switch.
        assert_eq!(level(r#"{"visual_effects": "reduced", "reduce_visual_effects": true}"#), VisualEffects::Reduced);
        // Neither is reported as unknown.
        assert!(Settings::unknown_keys(r#"{"visual_effects": "minimal", "reduce_visual_effects": true}"#).is_empty());
        // Only Full draws gradients; only Minimal drops shadows, glows and animations.
        assert!(VisualEffects::Full.gradients() && !VisualEffects::Reduced.gradients() && !VisualEffects::Minimal.gradients());
        assert!(!VisualEffects::Full.minimal() && !VisualEffects::Reduced.minimal() && VisualEffects::Minimal.minimal());
    }

    #[test]
    fn reports_unknown_keys() {
        let problems = Settings::unknown_keys(r#"{"tabsize": 2, "theme": "x", "languages": {"Go": {"hard_tab": true}}}"#);
        assert_eq!(problems.len(), 2, "{problems:?}");
        assert!(problems.contains(&"unknown setting \"tabsize\" (did you mean \"tab_size\"?)".to_string()));
        assert!(problems.contains(&"unknown setting \"hard_tab\" (did you mean \"hard_tabs\"?)".to_string()));
        assert!(Settings::unknown_keys(SETTINGS_TEMPLATE).is_empty());
    }

    #[test]
    fn sets_keys_keeping_comments() {
        let text = "{\n  // my theme\n  \"theme\": \"Nord\",\n  \"tab_size\": 2 // two\n}\n";
        let replaced = set_top_level_key(text, "theme", "\"Dracula\"");
        assert_eq!(replaced, "{\n  // my theme\n  \"theme\": \"Dracula\",\n  \"tab_size\": 2 // two\n}\n");
        let added = set_top_level_key(text, "auto_save", "\"off\"");
        assert_eq!(added, "{\n  // my theme\n  \"theme\": \"Nord\",\n  \"tab_size\": 2, // two\n  \"auto_save\": \"off\"\n}\n");
        assert_eq!(Settings::parse(&added).unwrap().auto_save, Some(AutoSave::Off));
        // Nested keys with the same name are left alone.
        let nested = "{\"languages\": {\"Go\": {\"theme\": 1}}, \"theme\": \"A\"}";
        assert_eq!(set_top_level_key(nested, "theme", "\"B\""), "{\"languages\": {\"Go\": {\"theme\": 1}}, \"theme\": \"B\"}");
        // The commented-out template gains a real entry.
        let from_template = set_top_level_key(SETTINGS_TEMPLATE, "theme", "\"Nord\"");
        assert_eq!(Settings::parse(&from_template).unwrap().theme.as_deref(), Some("Nord"));
        assert!(from_template.contains("// \"auto_save_delay\": 1000"));
        // A trailing comma is reused.
        let trailing = set_top_level_key("{\n  \"a\": 1,\n}\n", "b", "2");
        assert_eq!(Settings::parse(&trailing).unwrap(), Settings::default());
        assert!(trailing.contains("\"b\": 2"), "{trailing}");
        assert_eq!(set_top_level_key("", "theme", "\"A\""), "{\n  \"theme\": \"A\"\n}\n");
    }

    #[test]
    fn removes_keys_keeping_the_rest() {
        let text = "{\n  // my theme\n  \"theme\": \"Nord\",\n  \"tab_size\": 2, // two\n  \"soft_wrap\": true\n}\n";
        assert_eq!(remove_top_level_key(text, "theme"), "{\n  // my theme\n  \"tab_size\": 2, // two\n  \"soft_wrap\": true\n}\n");
        // The last entry takes the previous entry's comma with it.
        let last = remove_top_level_key(text, "soft_wrap");
        assert_eq!(last, "{\n  // my theme\n  \"theme\": \"Nord\",\n  \"tab_size\": 2 // two\n}\n");
        assert!(Settings::parse(&last).is_ok());
        // A comment after the comma stays.
        let middle = remove_top_level_key(text, "tab_size");
        assert!(middle.contains("// two") && Settings::parse(&middle).unwrap().editor.tab_size.is_none(), "{middle}");
        assert_eq!(remove_top_level_key("{\"a\": 1}", "a"), "{}");
        assert_eq!(remove_top_level_key(text, "missing"), text);
        let nested = "{\"languages\": {\"Go\": {\"theme\": 1}}}";
        assert_eq!(remove_top_level_key(nested, "theme"), nested);
        // Only one of several entries on a line.
        assert_eq!(remove_top_level_key("{ \"a\": 1, \"b\": 2 }", "a"), "{ \"b\": 2 }");
    }

    #[test]
    fn formats_values_readably() {
        use serde_json::json;
        assert_eq!(format_value(&json!(["fish", "--login"]), 2), r#"["fish", "--login"]"#);
        assert_eq!(format_value(&json!({"tab_size": 2}), 4), r#"{ "tab_size": 2 }"#);
        let languages = json!({"Go": {"tab_size": 8}, "Rust": {"soft_wrap": true}});
        assert_eq!(
            format_value(&languages, 2),
            "{\n    \"Go\": { \"tab_size\": 8 },\n    \"Rust\": { \"soft_wrap\": true }\n  }"
        );
        let text = set_top_level_key("{\n}\n", "languages", &format_value(&languages, 2));
        assert_eq!(Settings::parse(&text).unwrap().languages["Go"].tab_size, Some(8));
    }

    #[test]
    fn resolves_file_settings_in_order() {
        let mut s = Settings::parse(r#"{"tab_size": 3, "languages": {"YAML": {"tab_size": 5}}}"#).unwrap();
        assert_eq!(s.for_file(Language::Rust, None).tab_size, 3);
        // A language override beats the top level; built-in defaults lose to both.
        assert_eq!(s.for_file(Language::Yaml, None).tab_size, 5);
        assert_eq!(s.for_file(Language::Json, None).tab_size, 3);
        assert!(s.for_file(Language::Go, None).hard_tabs);
        assert!(s.for_file(Language::Markdown, None).soft_wrap);
        s.editor.soft_wrap = Some(false);
        assert!(!s.for_file(Language::Markdown, None).soft_wrap);
        assert_eq!(Settings::default().for_file(Language::Json, None).tab_size, 2);
    }

    #[test]
    fn sets_and_removes_a_nested_key_keeping_comments() {
        let path = ["extensions", "text-tools", "case"];
        // Nothing there yet: the objects are made.
        let made = set_key_path("{\n  \"theme\": \"A\" // mine\n}\n", &path, Some(&json!("upper")));
        assert_eq!(made, "{\n  \"theme\": \"A\", // mine\n  \"extensions\": {\n    \"text-tools\": {\n      \"case\": \"upper\"\n    }\n  }\n}\n");
        // An existing object is edited in place, its comments kept.
        let text = "{\n  // tools\n  \"extensions\": {\n    // one\n    \"text-tools\": {\n      \"x\": 1 // keep\n    }\n  }\n}\n";
        let set = set_key_path(text, &path, Some(&json!("lower")));
        assert_eq!(set, "{\n  // tools\n  \"extensions\": {\n    // one\n    \"text-tools\": {\n      \"x\": 1, // keep\n      \"case\": \"lower\"\n    }\n  }\n}\n");
        assert_eq!(set_key_path(&set, &path, Some(&json!("title"))), set.replace("\"lower\"", "\"title\""));
        // Removing it goes back to what was there.
        assert_eq!(set_key_path(&set, &path, None), text);
        // An empty extension object goes, and then an empty `extensions`.
        let only = set_key_path("{\n  \"extensions\": {\n    \"text-tools\": {}\n  }\n}\n", &path, Some(&json!(true)));
        assert_eq!(only, "{\n  \"extensions\": {\n    \"text-tools\": {\n      \"case\": true\n    }\n  }\n}\n");
        assert_eq!(set_key_path(&only, &path, None), "{\n}\n");
        // A key added later lines up with the first.
        let second = set_key_path(&made, &["extensions", "text-tools", "wrap"], Some(&json!(false)));
        assert!(second.contains("      \"case\": \"upper\",\n      \"wrap\": false\n    }"), "{second}");
        // Removing what isn't there changes nothing.
        assert_eq!(set_key_path(text, &["extensions", "other", "y"], None), text);
        for result in [&made, &set, &only] {
            assert!(serde_json::from_str::<Value>(&strip_jsonc(result)).is_ok(), "{result}");
        }
    }
}
