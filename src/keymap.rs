//! Key bindings. A base keymap chosen in settings (`base_keymap`: JetBrains by
//! default, VS Code, Sublime Text or Zed) goes on top
//! of the shortcuts they all share, each in its macOS or Windows/Linux variant.
//! Double Shift (Search Everywhere) isn't a regular binding; the workspace
//! detects it.
//!
//! The user's `keymap.json` is added on top; see [`install`].

use std::{collections::HashMap, path::PathBuf, rc::Rc};

use gpui::{Action, App, KeyBinding, KeyBindingContextPredicate, KeyBindingMetaIndex, NoAction};
use serde::Deserialize;
use serde_json::Value;

use crate::{
    agents::view::{AcceptSuggestion, SendMessage, StopAgent},
    diff_view::{AcceptProposal, RejectProposal},
    about::About,
    editor::*,
    extension_map::{FitMap, ZoomMapIn, ZoomMapOut},
    picker::ActionEntry,
    push_dialog::ConfirmPush,
    terminal::{TerminalClear, TerminalCopy, TerminalCopyCommandOutput, TerminalFind, TerminalNextCommand, TerminalPaste, TerminalPreviousCommand},
    settings::{BaseKeymap, strip_jsonc},
    theme::{self, config_dir},
    workspace::{
        CloseAllTabs, CloseOtherTabs, CloseTab, CloseTerminal, NextPane, PreviousPane, FocusPaneLeft, FocusPaneRight, FocusPaneUp, FocusPaneDown, Rerun, RunConfiguration, StopRun, SplitDown, SplitRight, TogglePinTab, DecreaseFontSize, NewTerminal, ToggleTerminal, FileStructure, Find, IncreaseFontSize, OpenKeymap, OpenSettings, ResetFontSize, RestartLanguageServer, CopilotSignIn, CopilotSignOut, FindAction, FindInFiles, FindNext, FindPrevious, GoToFile, GoToLine, OpenSettingsFile, SwitchHeaderSource,
        CloseWindow, MinimizeWindow, ZoomWindow, NewFile, NewWindow, NextTab, OpenFile, OpenFolder, OpenFolderInThisWindow, AddFolderToProject, ConnectToHost, ConnectToWsl, AttachToContainer, OpenInDevContainer, ForwardPort,
        PrevTab, Quit, RecentFiles, RecentProjects, RecentTab, RecentTabBack, NavigateBack, NavigateForward, Replace,
        GitBranches, GitStash, ManageRemotes, GitClone, GitFetch, GitInit, GitPull, GitPush, GitSync, GitUndoCommit, ResolveConflicts, OpenRemote, OpenThemesFolder, OpenSnippetsFolder, ReloadThemes, ReplaceInFiles,
        Save, SaveAs, SearchEverywhere, SelectTheme, ShowCommit, ShowFileHistory, ToggleCommit, ToggleGitLog, ToggleProblems,
        DebugConfiguration, Resume, PauseProgram, StepOver, StepInto, StepOut, ToggleDebugPanel, AttachToProcess, AddConditionalBreakpoint,
        AddLogpoint, OpenExtensions, ReloadExtensions, ProjectTrust, UndoFileChange, RedoFileChange, OpenProjectSettings,
        ToggleResults, NextResult, PreviousResult, RerunFailedTests, ShowLocalHistory, RunSelected, DebugSelected, ChooseRunConfiguration,
        ToggleAutoSave, ToggleSidebar, ToggleSidebarPosition, ToggleSecondSidebar, ToggleClassicLayout, ToggleToolsInTitleBar, ToggleCompactActivityBar, ToggleZenMode, AddToClaudeContext, ImportSettings, CheckForUpdates, WelcomeSetup, GoToSymbol, SplitTerminal, RenameTerminal, SelectOpenedFile, InstallShellCommand,
        TogglePullRequests, RefreshPullRequests, ToggleDatabase, NewDatabaseConnection, ToggleDatabaseResults, ToggleAgents, NewAgentSession, AskAgent, FixWithAgent, ExplainWithAgent, InlineAssist, WriteCommitMessage, RunSqlStatement, RunSqlScript, NewSqlScript,
        ToggleBookmark, ToggleBookmarkWithMnemonic, EditBookmarkDescription, ShowBookmarks, NextBookmark, PreviousBookmark, GoToBookmark, ShowTodo, ShowTestExplorer,
        OpenResultsInEditor, ProblemsInEditor, CompareWithClipboard, CompareWithFile, CompareWithBranch, NewScratchFile, ShowScratches, SelectLanguage,
    },
};

/// Which base keymap the installed bindings came from.
pub struct Installed(pub crate::settings::BaseKeymap);

impl gpui::Global for Installed {}

/// The built-in bindings for a base keymap: what every keymap shares, then
/// its own layer (later bindings win). On macOS the
/// macOS variant of each keymap, the Windows/Linux one elsewhere.
pub fn bindings(base: BaseKeymap) -> Vec<KeyBinding> {
    let mac = cfg!(target_os = "macos");
    let mut b = common(mac);
    b.extend(match base {
        BaseKeymap::JetBrains => jetbrains(mac),
        BaseKeymap::VSCode => vscode(mac),
        BaseKeymap::SublimeText => sublime_text(mac),
        BaseKeymap::Zed => zed(mac),
    });
    // GPUI ranks a binding without a context as deep as the deepest context,
    // so between the two the later one wins: a keymap's global ⌘T would beat
    // the terminal's own. Context bindings go last so they win where they apply.
    let (global, contextual): (Vec<KeyBinding>, Vec<KeyBinding>) = b.into_iter().partition(|b| b.predicate().is_none());
    global.into_iter().chain(contextual).chain(composer()).collect()
}

/// An agent session's composer: Enter sends, Shift+Enter breaks the line,
/// Escape stops a running turn. Last of all: the editor's own Enter and
/// Escape match at the same depth, and of those the later binding wins.
fn composer() -> Vec<KeyBinding> {
    let composer = Some("AgentComposer > Editor");
    vec![
        bind("enter", SendMessage, composer),
        bind("secondary-enter", SendMessage, composer),
        bind("shift-enter", Newline, composer),
        bind("escape", StopAgent, composer),
        bind("tab", AcceptSuggestion, composer),
        // Dictation, as VS Code's (⌥⌘V / Ctrl+Alt+V); here over the editor's
        // Extract Variable, which a prompt has no use for.
        bind("secondary-alt-v", crate::dictation::Dictate, composer),
        // Text selected in a session's transcript.
        bind("secondary-c", Copy, Some("AgentTranscript")),
    ]
}

/// How `base` binds `action` out of the box (its first binding that works in
/// the editor), formatted for display; for showing keymaps side by side.
pub fn shortcut_in(base: BaseKeymap, action: &dyn Action) -> Option<String> {
    let matching: Vec<KeyBinding> = bindings(base)
        .into_iter()
        .filter(|b| {
            b.action().partial_eq(action) && b.predicate().is_none_or(|p| matches!(p.to_string().as_str(), "Editor" | "Workspace"))
        })
        .collect();
    // The platform's own binding comes last (JetBrains' ⌘⇧O after the shared ⌘P);
    // a bare key like F1 is only an alternative.
    let modified = |b: &&KeyBinding| b.keystrokes().first().is_some_and(|k| k.modifiers().modified());
    let binding = matching.iter().rev().find(modified).or(matching.first())?;
    let keys: Vec<String> = binding.keystrokes().iter().map(|k| crate::ui::shortcut_label(&k.unparse(host_os()))).collect();
    Some(keys.join(" "))
}

/// The keymap chosen in settings (JetBrains unless set).
pub fn current(cx: &App) -> BaseKeymap {
    cx.try_global::<crate::settings::Settings>().and_then(|s| s.base_keymap).unwrap_or_default()
}

/// Shortcuts every editor (and the platform) agrees on, and Kuana's own
/// dialogs. `secondary` is ⌘ on macOS and Ctrl elsewhere.
fn common(mac: bool) -> Vec<KeyBinding> {
    let e = Some("Editor");
    let mut b = vec![
        bind("secondary-n", NewFile, None),
        bind("secondary-o", OpenFile, None),
        bind("secondary-s", Save, None),
        bind("secondary-shift-s", SaveAs, None),
        bind("secondary-q", Quit, None),
        bind("secondary-f", Find, None),
        bind("secondary-shift-f", FindInFiles, None),
        // F3 (Find Next) is each keymap's: JetBrains on macOS bookmarks with it.
        bind("shift-f3", FindPrevious, None),
        // The last used tab, as every editor's Ctrl+Tab switcher starts.
        bind("ctrl-tab", RecentTab, None),
        bind("ctrl-shift-tab", RecentTabBack, None),
        bind("secondary-\\", SplitRight, None),
        bind("ctrl-space", ShowCompletions, e),
        // An extension's map, over the font size (or folding).
        bind("secondary-=", ZoomMapIn, Some("ExtensionMap")),
        bind("secondary-+", ZoomMapIn, Some("ExtensionMap")),
        bind("secondary--", ZoomMapOut, Some("ExtensionMap")),
        bind("secondary-0", FitMap, Some("ExtensionMap")),
        // Dialogs and panels.
        bind("escape", Cancel, Some("PushDialog")),
        bind("escape", Cancel, Some("TrustDialog")),
        bind("escape", Cancel, Some("MnemonicDialog")),
        bind("escape", Cancel, Some("About")),
        bind("enter", ConfirmPush, Some("PushDialog")),
        bind("secondary-enter", ConfirmPush, Some("PushDialog")),
        bind("up", MoveUp, Some("PushDialog")),
        bind("down", MoveDown, Some("PushDialog")),
        // The diff viewer: F7 / ⇧F7 step through changes (JetBrains and VS Code).
        bind("f7", NextChange, Some("DiffView")),
        bind("secondary-enter", AcceptProposal, Some("DiffView")),
        bind("secondary-backspace", RejectProposal, Some("DiffView")),
        bind("shift-f7", PreviousChange, Some("DiffView")),
        bind("ctrl-alt-shift-down", NextChange, Some("DiffView")),
        bind("ctrl-alt-shift-up", PreviousChange, Some("DiffView")),
        bind("up", MoveUp, Some("GitLog")),
        bind("down", MoveDown, Some("GitLog")),
        bind("escape", Cancel, Some("ContextMenu")),
        bind("up", MoveUp, Some("Results")),
        bind("down", MoveDown, Some("Results")),
        bind("left", MoveLeft, Some("Results")),
        bind("right", MoveRight, Some("Results")),
        bind("enter", Newline, Some("Results")),
        bind("escape", Cancel, Some("Results")),
        bind("up", MoveUp, Some("PullRequestsView")),
        bind("down", MoveDown, Some("PullRequestsView")),
        bind("enter", Newline, Some("PullRequestsView")),
        bind("escape", Cancel, Some("PullRequestsView")),
        bind("up", MoveUp, Some("DatabaseView")),
        bind("down", MoveDown, Some("DatabaseView")),
        bind("left", MoveLeft, Some("DatabaseView")),
        bind("right", MoveRight, Some("DatabaseView")),
        bind("enter", Newline, Some("DatabaseView")),
        bind("escape", Cancel, Some("DatabaseView")),
        bind("secondary-c", Copy, Some("Grid")),
        bind("up", MoveUp, Some("ExtensionView")),
        bind("down", MoveDown, Some("ExtensionView")),
        bind("left", MoveLeft, Some("ExtensionView")),
        bind("right", MoveRight, Some("ExtensionView")),
        bind("enter", Newline, Some("ExtensionView")),
        bind("escape", Cancel, Some("ExtensionView")),
        // The file tree; its search field passes these on to it.
        bind("up", MoveUp, Some("FileTree")),
        bind("down", MoveDown, Some("FileTree")),
        bind("left", MoveLeft, Some("FileTree")),
        bind("right", MoveRight, Some("FileTree")),
        bind("enter", Newline, Some("FileTree")),
        bind("escape", Cancel, Some("FileTree")),
        bind("escape", Cancel, Some("Preferences")),
        bind("up", MoveUp, Some("ContextMenu")),
        bind("down", MoveDown, Some("ContextMenu")),
        bind("enter", Newline, Some("ContextMenu")),
        bind("left", MoveLeft, Some("ContextMenu")),
        bind("right", MoveRight, Some("ContextMenu")),
        // Editor basics
        bind("left", MoveLeft, e),
        bind("right", MoveRight, e),
        bind("up", MoveUp, e),
        bind("down", MoveDown, e),
        bind("shift-left", SelectLeft, e),
        bind("shift-right", SelectRight, e),
        bind("shift-up", SelectUp, e),
        bind("shift-down", SelectDown, e),
        bind("home", MoveLineStart, e),
        bind("end", MoveLineEnd, e),
        bind("shift-home", SelectLineStart, e),
        bind("shift-end", SelectLineEnd, e),
        bind("pageup", PageUp, e),
        bind("pagedown", PageDown, e),
        bind("backspace", Backspace, e),
        bind("shift-backspace", Backspace, e),
        bind("delete", Delete, e),
        // Later than the field's own, so a picker hears them first (and passes them on).
        bind("backspace", crate::picker::RemoveSelected, Some("Picker > Editor")),
        bind("delete", crate::picker::RemoveSelected, Some("Picker > Editor")),
        // In a multibuffer's excerpt: the file's tab at the caret (JetBrains' Jump to Source).
        bind("f4", crate::multibuffer::OpenInFile, Some("MultiBuffer > Editor")),
        bind("enter", Newline, e),
        // New line below in code, "submit" in text fields.
        bind("secondary-enter", Submit, e),
        bind("tab", Indent, e),
        bind("shift-tab", Outdent, e),
        bind("escape", Cancel, e),
        // Copilot's own shortcut for asking for a suggestion, in VS Code and JetBrains.
        bind("alt-\\", ShowEditPrediction, e),
        bind("secondary-a", SelectAll, e),
        bind("secondary-c", Copy, e),
        bind("secondary-x", Cut, e),
        bind("secondary-v", Paste, e),
        bind("secondary-z", Undo, e),
        bind("secondary-z", UndoFileChange, Some("FileTree")),
        bind("secondary-shift-z", RedoFileChange, Some("FileTree")),
        bind("secondary-shift-z", Redo, e),
        bind("secondary-/", ToggleComment, e),
    ];
    // Agent sessions (`workspace/agents.rs`), the same in every keymap.
    if mac {
        b.extend([
            bind("cmd-alt-a", ToggleAgents, None),
            bind("cmd-alt-n", NewAgentSession, None),
            bind("cmd-alt-i", AskAgent, None),
            bind("ctrl-enter", InlineAssist, Some("Editor")),
        ]);
    } else {
        b.extend([
            // Alt+Shift: free in every keymap, and no AltGr (Ctrl+Alt) letters.
            bind("alt-shift-y", ToggleAgents, None),
            bind("alt-shift-n", NewAgentSession, None),
            bind("alt-shift-k", AskAgent, None),
            bind("alt-shift-i", InlineAssist, Some("Editor")),
        ]);
    }
    if mac {
        b.extend([
            bind("cmd-g", FindNext, None),
            bind("cmd-shift-g", FindPrevious, None),
            bind("cmd-shift-]", NextTab, None),
            bind("cmd-shift-[", PrevTab, None),
            bind("cmd-,", OpenSettings, None),
            bind("cmd-w", CloseTab, None),
            bind("cmd-shift-n", NewWindow, None),
            bind("cmd-shift-w", CloseWindow, None),
            bind("cmd-m", MinimizeWindow, None),
            bind("cmd-t", NewTerminal, Some("Terminal")),
            bind("cmd-w", CloseTerminal, Some("Terminal")),
            bind("cmd-c", TerminalCopy, Some("Terminal")),
            bind("cmd-v", TerminalPaste, Some("Terminal")),
            bind("cmd-k", TerminalClear, Some("Terminal")),
            bind("cmd-f", TerminalFind, Some("Terminal")),
            bind("cmd-up", TerminalPreviousCommand, Some("Terminal")),
            bind("cmd-down", TerminalNextCommand, Some("Terminal")),
            // macOS text navigation.
            bind("cmd-left", MoveLineStart, e),
            bind("cmd-right", MoveLineEnd, e),
            bind("cmd-shift-left", SelectLineStart, e),
            bind("cmd-shift-right", SelectLineEnd, e),
            bind("cmd-up", MoveDocStart, e),
            bind("cmd-down", MoveDocEnd, e),
            bind("cmd-home", MoveDocStart, e),
            bind("cmd-end", MoveDocEnd, e),
            bind("cmd-shift-up", SelectDocStart, e),
            bind("cmd-shift-down", SelectDocEnd, e),
            bind("alt-left", MoveWordLeft, e),
            bind("alt-right", MoveWordRight, e),
            bind("alt-shift-left", SelectWordLeft, e),
            bind("alt-shift-right", SelectWordRight, e),
            bind("alt-backspace", DeleteWordLeft, e),
            bind("alt-delete", DeleteWordRight, e),
            bind("ctrl-a", MoveLineStart, e),
            bind("ctrl-e", MoveLineEnd, e),
            bind("ctrl-cmd-space", ShowCharacterPalette, e),
        ]);
    } else {
        b.extend([
            bind("ctrl-f4", CloseTab, None),
            bind("ctrl-shift-t", NewTerminal, Some("Terminal")),
            bind("ctrl-shift-w", CloseTerminal, Some("Terminal")),
            bind("ctrl-shift-c", TerminalCopy, Some("Terminal")),
            bind("ctrl-shift-v", TerminalPaste, Some("Terminal")),
            bind("ctrl-shift-f", TerminalFind, Some("Terminal")),
            bind("ctrl-up", TerminalPreviousCommand, Some("Terminal")),
            bind("ctrl-down", TerminalNextCommand, Some("Terminal")),
            bind("ctrl-home", MoveDocStart, e),
            bind("ctrl-end", MoveDocEnd, e),
            bind("ctrl-shift-home", SelectDocStart, e),
            bind("ctrl-shift-end", SelectDocEnd, e),
            bind("ctrl-left", MoveWordLeft, e),
            bind("ctrl-right", MoveWordRight, e),
            bind("ctrl-shift-left", SelectWordLeft, e),
            bind("ctrl-shift-right", SelectWordRight, e),
            bind("ctrl-backspace", DeleteWordLeft, e),
            bind("ctrl-delete", DeleteWordRight, e),
        ]);
    }
    b
}

/// The JetBrains IDE keymaps ("macOS" and "Windows/Linux" in IntelliJ).
fn jetbrains(mac: bool) -> Vec<KeyBinding> {
    let e = Some("Editor");
    let mut b = vec![
        bind("secondary-r", Replace, None),
        bind("secondary-shift-r", ReplaceInFiles, None),
        bind("secondary-e", RecentFiles, None),
        bind("secondary-f12", FileStructure, None),
        bind("alt-f12", ToggleTerminal, None),
        bind("secondary-shift-\\", SplitDown, None),
        bind("secondary-b", GoToDeclaration, e),
        bind("secondary-alt-b", GoToImplementation, e),
        bind("ctrl-shift-b", GoToTypeDefinition, e),
        bind("alt-f7", FindUsages, e),
        bind("ctrl-alt-h", CallHierarchy, e),
        bind("ctrl-h", TypeHierarchy, e),
        // Debugger (JetBrains): F8 over, F7 into, ⇧F8 out.
        bind("f8", StepOver, None),
        bind("f7", StepInto, None),
        bind("shift-f8", StepOut, None),
        bind("alt-f1", SelectOpenedFile, None),
        bind("shift-f6", RenameSymbol, e),
        bind("alt-enter", ShowContextActions, e),
        bind("secondary-alt-l", ReformatCode, e),
        // ⌘-/⌘= fold in the editor, so zoom takes ⌥⌘-/⌥⌘=.
        bind("secondary-alt-=", IncreaseFontSize, None),
        bind("secondary-alt-+", IncreaseFontSize, None),
        bind("secondary-alt--", DecreaseFontSize, None),
        bind("secondary--", CollapseRegion, e),
        bind("secondary-=", ExpandRegion, e),
        bind("secondary-+", ExpandRegion, e),
        bind("secondary-shift--", CollapseAllRegions, e),
        // Shift+minus arrives as underscore on some layouts.
        bind("secondary-shift-_", CollapseAllRegions, e),
        bind("secondary-_", CollapseAllRegions, e),
        bind("secondary-shift-=", ExpandAllRegions, e),
        bind("secondary-shift-+", ExpandAllRegions, e),
        bind("secondary-shift-a", FindAction, None),
        bind("secondary-p", GoToFile, None),
        // CLion's Go to Related Symbol (header ↔ source).
        bind(if mac { "ctrl-cmd-up" } else { "alt-f10" }, SwitchHeaderSource, e),
        bind("secondary-shift-m", ToggleProblems, None),
        // "Quick Switch Scheme".
        bind("ctrl-`", SelectTheme, None),
        // Commit, Push, Update Project.
        bind("secondary-k", ShowCommit, None),
        bind("secondary-shift-k", GitPush, None),
        bind("secondary-t", GitPull, None),
        bind("ctrl-alt-shift-down", NextChange, e),
        bind("ctrl-alt-shift-up", PreviousChange, e),
        // Next / Previous Highlighted Error.
        bind("f2", NextProblem, e),
        bind("shift-f2", PreviousProblem, e),
        bind("shift-enter", NewlineBelow, e),
        bind("secondary-d", DuplicateLine, e),
        bind("secondary-shift-u", ToggleCase, e),
        bind("ctrl-shift-j", JoinLines, e),
        bind("alt-shift-up", MoveLineUp, e),
        bind("alt-shift-down", MoveLineDown, e),
    ];
    if mac {
        b.extend([
            // As Claude Code's own VS Code and JetBrains plugins.
            bind("cmd-alt-k", AddToClaudeContext, e),
            // Bookmarks; Find Next is ⌘G.
            bind("f3", ToggleBookmark, None),
            bind("alt-f3", ToggleBookmarkWithMnemonic, None),
            bind("cmd-f3", ShowBookmarks, None),
            // The Windows-style Ctrl variants also work on macOS.
            bind("ctrl-f", Find, None),
            bind("ctrl-shift-f", FindInFiles, None),
            // ⌃R / ⌃D run / debug the selected configuration, ⌃⌥R picks
            // what to run, ⌃⇧R runs at the caret.
            bind("ctrl-r", RunSelected, None),
            bind("ctrl-d", DebugSelected, None),
            bind("ctrl-alt-r", RunConfiguration, None),
            bind("ctrl-shift-r", RunAtCaret, e),
            bind("cmd-f2", StopRun, None),
            bind("cmd-f8", ToggleBreakpoint, e),
            bind("cmd-shift-f8", AddConditionalBreakpoint, e),
            bind("ctrl-shift-d", DebugAtCaret, e),
            bind("ctrl-alt-d", DebugConfiguration, None),
            bind("alt-shift-f5", AttachToProcess, None),
            bind("cmd-alt-r", Resume, None),
            bind("cmd-shift-o", GoToFile, None),
            bind("cmd-l", GoToLine, None),
            bind("f1", QuickDocumentation, e),
            bind("alt-tab", NextPane, None),
            bind("ctrl-right", NextTab, None),
            bind("ctrl-left", PrevTab, None),
            bind("cmd-1", ToggleSidebar, None),
            bind("cmd-6", ToggleProblems, None),
            bind("cmd-3", ToggleResults, None),
            bind("cmd-0", ToggleCommit, None),
            bind("cmd-9", ToggleGitLog, None),
            bind("cmd-alt-z", RollbackHunk, e),
            bind("cmd-alt-o", OpenFolder, None),
            bind("cmd-backspace", DeleteLine, e),
            bind("alt-up", ExtendSelection, e),
            bind("alt-down", ShrinkSelection, e),
            bind("ctrl-g", SelectNextOccurrence, e),
            bind("ctrl-shift-g", UnselectOccurrence, e),
            bind("ctrl-cmd-g", SelectAllOccurrences, e),
            bind("cmd-alt-/", ToggleBlockComment, e),
            bind("cmd-alt-enter", NewlineAbove, e),
            bind("cmd-alt-up", AddCursorAbove, e),
            bind("cmd-alt-down", AddCursorBelow, e),
        ]);
    } else {
        b.extend([
            bind("ctrl-alt-k", AddToClaudeContext, e),
            bind("ctrl-alt-shift-insert", NewScratchFile, None),
            bind("f3", FindNext, None),
            bind("f11", ToggleBookmark, None),
            bind("ctrl-f11", ToggleBookmarkWithMnemonic, None),
            bind("shift-f11", ShowBookmarks, None),
            bind("ctrl-shift-]", NextTab, None),
            bind("ctrl-shift-[", PrevTab, None),
            bind("ctrl-shift-n", GoToFile, None),
            bind("ctrl-alt-shift-n", GoToSymbol, None),
            bind("ctrl-g", GoToLine, None),
            bind("ctrl-alt-s", OpenSettings, None),
            bind("ctrl-q", QuickDocumentation, e),
            // Run / Debug the selected configuration.
            bind("shift-f10", RunSelected, None),
            bind("shift-f9", DebugSelected, None),
            bind("alt-shift-f10", RunConfiguration, None),
            bind("ctrl-shift-f10", RunAtCaret, e),
            bind("ctrl-f2", StopRun, None),
            bind("ctrl-f8", ToggleBreakpoint, e),
            bind("ctrl-shift-f8", AddConditionalBreakpoint, e),
            bind("ctrl-shift-f9", DebugAtCaret, e),
            bind("alt-shift-f9", DebugConfiguration, None),
            bind("ctrl-alt-f5", AttachToProcess, None),
            bind("f9", Resume, None),
            bind("alt-right", NextTab, None),
            bind("alt-left", PrevTab, None),
            bind("alt-1", ToggleSidebar, None),
            bind("alt-6", ToggleProblems, None),
            bind("alt-3", ToggleResults, None),
            bind("alt-0", ToggleCommit, None),
            bind("alt-9", ToggleGitLog, None),
            bind("ctrl-alt-z", RollbackHunk, e),
            bind("ctrl-alt-o", OpenFolder, None),
            bind("ctrl-y", DeleteLine, e),
            bind("ctrl-w", ExtendSelection, e),
            bind("ctrl-shift-w", ShrinkSelection, e),
            bind("alt-j", SelectNextOccurrence, e),
            bind("alt-shift-j", UnselectOccurrence, e),
            bind("ctrl-alt-shift-j", SelectAllOccurrences, e),
            bind("ctrl-shift-/", ToggleBlockComment, e),
            bind("ctrl-alt-enter", NewlineAbove, e),
            bind("ctrl-alt-up", AddCursorAbove, e),
            bind("ctrl-alt-down", AddCursorBelow, e),
        ]);
    }
    // Go to Bookmark 0–9 on both platforms.
    b.extend(('0'..='9').map(|mnemonic| bind(static_keys(format!("ctrl-{mnemonic}")), GoToBookmark { mnemonic }, None)));
    // Back / Forward.
    b.extend(if mac {
        [("cmd-[", true), ("cmd-]", false), ("cmd-alt-left", true), ("cmd-alt-right", false)].as_slice()
    } else {
        [("ctrl-alt-left", true), ("ctrl-alt-right", false)].as_slice()
    }
    .iter()
    .map(|&(keys, back)| nav_binding(keys, back)));
    b
}

/// VS Code's default keyboard shortcuts.
fn vscode(mac: bool) -> Vec<KeyBinding> {
    let e = Some("Editor");
    let mut b = vec![
        bind("f3", FindNext, None),
        bind("secondary-shift-p", FindAction, None),
        bind("f1", FindAction, None),
        bind("secondary-p", GoToFile, None),
        // The clangd extension's Switch Between Source/Header.
        bind("alt-o", SwitchHeaderSource, e),
        bind("ctrl-g", GoToLine, None),
        bind("secondary-shift-o", FileStructure, None),
        bind("secondary-shift-h", ReplaceInFiles, None),
        bind("secondary-b", ToggleSidebar, None),
        bind("secondary-shift-e", ToggleSidebar, None),
        bind("ctrl-shift-g", ShowCommit, None),
        bind("secondary-shift-m", ToggleProblems, None),
        bind("ctrl-`", ToggleTerminal, None),
        bind("ctrl-shift-`", NewTerminal, None),
        bind("secondary-k secondary-s", OpenKeymap, None),
        bind("secondary-k secondary-t", SelectTheme, None),
        bind("secondary-k m", SelectLanguage, None),
        bind("secondary-k secondary-o", OpenFolder, None),
        bind("secondary-k z", ToggleZenMode, None),
        bind("ctrl-r", RecentProjects, None),
        bind("secondary-k secondary-\\", SplitDown, None),
        bind("secondary-k secondary-left", FocusPaneLeft, None),
        bind("secondary-k secondary-right", FocusPaneRight, None),
        bind("secondary-k secondary-up", FocusPaneUp, None),
        bind("secondary-k secondary-down", FocusPaneDown, None),
        bind("secondary-=", IncreaseFontSize, None),
        bind("secondary-+", IncreaseFontSize, None),
        bind("secondary--", DecreaseFontSize, None),
        bind("secondary-0", ResetFontSize, None),
        // F5 runs (VS Code debugs; Kuana runs without the debugger), ⇧F5 stops.
        // F5 debugs (or continues); Ctrl+F5 runs without the debugger.
        bind("f5", Resume, None),
        bind("ctrl-f5", Rerun, None),
        bind("shift-f5", StopRun, None),
        bind("f9", ToggleBreakpoint, e),
        bind("f10", StepOver, None),
        bind("f11", StepInto, None),
        bind("shift-f11", StepOut, None),
        bind("f6", PauseProgram, None),
        bind("f12", GoToDeclaration, e),
        bind("secondary-f12", GoToImplementation, e),
        bind("secondary-t", GoToSymbol, None),
        bind("secondary-k v", ToggleMarkdownPreview, e),
        // The preview has it too: it closes there.
        bind("secondary-k v", ToggleMarkdownPreview, Some("MarkdownPreview")),
        bind("shift-f12", FindUsages, e),
        bind("alt-shift-f12", FindUsages, e),
        bind("shift-alt-h", CallHierarchy, e),
        // Through the references (or search results) listed.
        bind("f4", NextResult, None),
        bind("shift-f4", PreviousResult, None),
        bind("f2", RenameSymbol, e),
        bind("secondary-.", ShowContextActions, e),
        bind("shift-alt-f", ReformatCode, e),
        bind("secondary-k secondary-i", QuickDocumentation, e),
        bind("secondary-k secondary-0", CollapseAllRegions, e),
        bind("secondary-k secondary-j", ExpandAllRegions, e),
        bind("shift-alt-a", ToggleBlockComment, e),
        bind("shift-alt-down", DuplicateLine, e),
        bind("shift-alt-up", DuplicateLine, e),
        bind("alt-up", MoveLineUp, e),
        bind("alt-down", MoveLineDown, e),
        bind("secondary-shift-k", DeleteLine, e),
        bind("secondary-shift-enter", NewlineAbove, e),
        bind("shift-enter", Newline, e),
        bind("secondary-d", SelectNextOccurrence, e),
        bind("secondary-shift-l", SelectAllOccurrences, e),
        bind("secondary-u", UnselectOccurrence, e),
        bind("alt-z", ToggleSoftWrap, e),
        bind("alt-f5", NextChange, e),
        bind("shift-alt-f5", PreviousChange, e),
        // Go to Next / Previous Problem.
        bind("f8", NextProblem, e),
        bind("shift-f8", PreviousProblem, e),
    ];
    if mac {
        b.extend([
            // The Bookmarks extension's.
            bind("cmd-alt-k", ToggleBookmark, None),
            bind("cmd-alt-l", NextBookmark, None),
            bind("cmd-alt-j", PreviousBookmark, None),
            bind("cmd-alt-f", Replace, None),
            bind("cmd-alt-right", NextTab, None),
            bind("cmd-alt-left", PrevTab, None),
            bind("cmd-alt-[", CollapseRegion, e),
            bind("cmd-alt-]", ExpandRegion, e),
            bind("cmd-alt-up", AddCursorAbove, e),
            bind("cmd-alt-down", AddCursorBelow, e),
            bind("ctrl-shift-cmd-right", ExtendSelection, e),
            bind("ctrl-shift-cmd-left", ShrinkSelection, e),
            bind("ctrl-j", JoinLines, e),
        ]);
    } else {
        b.extend([
            bind("ctrl-alt-k", ToggleBookmark, None),
            bind("ctrl-alt-l", NextBookmark, None),
            bind("ctrl-alt-j", PreviousBookmark, None),
            bind("ctrl-h", Replace, None),
            bind("ctrl-,", OpenSettings, None),
            bind("ctrl-w", CloseTab, None),
            bind("ctrl-pagedown", NextTab, None),
            bind("ctrl-pageup", PrevTab, None),
            bind("ctrl-shift-n", NewWindow, None),
            bind("ctrl-shift-w", CloseWindow, None),
            bind("ctrl-shift-[", CollapseRegion, e),
            bind("ctrl-shift-]", ExpandRegion, e),
            bind("ctrl-alt-up", AddCursorAbove, e),
            bind("ctrl-alt-down", AddCursorBelow, e),
            bind("shift-alt-right", ExtendSelection, e),
            bind("shift-alt-left", ShrinkSelection, e),
            // Linux's Format Document.
            bind("ctrl-shift-i", ReformatCode, e),
            bind("ctrl-y", Redo, e),
        ]);
    }
    // Go Back / Go Forward (shift+minus arrives as underscore on some layouts).
    b.extend(if mac {
        [("ctrl--", true), ("ctrl-shift--", false), ("ctrl-_", false), ("ctrl-shift-_", false)].as_slice()
    } else {
        [("alt-left", true), ("alt-right", false)].as_slice()
    }
    .iter()
    .map(|&(keys, back)| nav_binding(keys, back)));
    b
}

/// Sublime Text's default key bindings.
fn sublime_text(mac: bool) -> Vec<KeyBinding> {
    let e = Some("Editor");
    let mut b = vec![
        bind("secondary-f2", ToggleBookmark, None),
        bind("f2", NextBookmark, None),
        bind("shift-f2", PreviousBookmark, None),
        bind("f3", FindNext, None),
        bind("secondary-shift-p", FindAction, None),
        bind("secondary-p", GoToFile, None),
        bind("ctrl-g", GoToLine, None),
        bind("secondary-r", FileStructure, None),
        bind("secondary-k secondary-b", ToggleSidebar, None),
        // The console.
        bind("ctrl-`", ToggleTerminal, None),
        // Build and Build With….
        bind("secondary-b", Rerun, None),
        bind("secondary-shift-b", RunConfiguration, None),
        bind("secondary-=", IncreaseFontSize, None),
        bind("secondary-+", IncreaseFontSize, None),
        bind("secondary--", DecreaseFontSize, None),
        bind("f12", GoToDeclaration, e),
        bind("secondary-shift-r", GoToSymbol, None),
        bind("shift-f12", FindUsages, e),
        bind("secondary-d", SelectNextOccurrence, e),
        bind("secondary-u", UnselectOccurrence, e),
        // Expand Selection to Tag / to Brackets.
        bind("secondary-shift-a", ExtendSelection, e),
        bind("ctrl-shift-m", ExtendSelection, e),
        bind("secondary-shift-d", DuplicateLine, e),
        bind("ctrl-shift-k", DeleteLine, e),
        bind("secondary-j", JoinLines, e),
        bind("secondary-shift-enter", NewlineAbove, e),
        bind("shift-enter", Newline, e),
        bind("secondary-k secondary-u", ToggleCase, e),
        bind("secondary-k secondary-1", CollapseAllRegions, e),
        bind("secondary-k secondary-0", ExpandAllRegions, e),
        bind("secondary-k secondary-j", ExpandAllRegions, e),
        // Next / previous modification.
        bind("ctrl-.", NextChange, e),
        bind("ctrl-,", PreviousChange, e),
        // Next / previous result (build errors).
        bind("f4", NextProblem, e),
        bind("shift-f4", PreviousProblem, e),
    ];
    if mac {
        b.extend([
            // As Claude Code's own VS Code and JetBrains plugins.
            bind("cmd-alt-k", AddToClaudeContext, e),
            bind("cmd-t", GoToFile, None),
            bind("cmd-alt-f", Replace, None),
            bind("cmd-alt-right", NextTab, None),
            bind("cmd-alt-left", PrevTab, None),
            bind("cmd-alt-2", SplitRight, None),
            bind("cmd-alt-shift-2", SplitDown, None),
            bind("ctrl-cmd-p", RecentProjects, None),
            // Distraction Free Mode.
            bind("ctrl-shift-cmd-f", ToggleZenMode, None),
            bind("alt-cmd-down", GoToDeclaration, e),
            bind("alt-shift-cmd-down", FindUsages, e),
            bind("ctrl-cmd-g", SelectAllOccurrences, e),
            bind("ctrl-shift-up", AddCursorAbove, e),
            bind("ctrl-shift-down", AddCursorBelow, e),
            bind("ctrl-cmd-up", MoveLineUp, e),
            bind("ctrl-cmd-down", MoveLineDown, e),
            bind("cmd-alt-/", ToggleBlockComment, e),
            bind("cmd-alt-[", CollapseRegion, e),
            bind("cmd-alt-]", ExpandRegion, e),
        ]);
    } else {
        b.extend([
            bind("ctrl-alt-k", AddToClaudeContext, e),
            bind("ctrl-h", Replace, None),
            bind("ctrl-w", CloseTab, None),
            bind("ctrl-pagedown", NextTab, None),
            bind("ctrl-pageup", PrevTab, None),
            bind("ctrl-shift-n", NewWindow, None),
            bind("ctrl-shift-w", CloseWindow, None),
            bind("alt-shift-2", SplitRight, None),
            bind("alt-shift-8", SplitDown, None),
            bind("ctrl-alt-p", RecentProjects, None),
            // Distraction Free Mode.
            bind("shift-f11", ToggleZenMode, None),
            bind("alt-f3", SelectAllOccurrences, e),
            bind("ctrl-alt-up", AddCursorAbove, e),
            bind("ctrl-alt-down", AddCursorBelow, e),
            bind("ctrl-shift-up", MoveLineUp, e),
            bind("ctrl-shift-down", MoveLineDown, e),
            bind("ctrl-shift-/", ToggleBlockComment, e),
            bind("ctrl-shift-[", CollapseRegion, e),
            bind("ctrl-shift-]", ExpandRegion, e),
            bind("ctrl-y", Redo, e),
        ]);
    }
    // Jump Back / Jump Forward.
    b.extend(if mac {
        [("ctrl--", true), ("ctrl-shift--", false), ("ctrl-_", false), ("ctrl-shift-_", false)].as_slice()
    } else {
        [("alt--", true), ("alt-shift--", false), ("alt-_", false), ("alt-shift-_", false)].as_slice()
    }
    .iter()
    .map(|&(keys, back)| nav_binding(keys, back)));
    b
}

/// Zed's default keymap.
fn zed(mac: bool) -> Vec<KeyBinding> {
    let e = Some("Editor");
    let mut b = vec![
        bind("f3", FindNext, None),
        bind("secondary-shift-p", FindAction, None),
        bind("secondary-p", GoToFile, None),
        bind("ctrl-g", GoToLine, None),
        bind("secondary-shift-o", FileStructure, None),
        bind("secondary-shift-h", ReplaceInFiles, None),
        bind("secondary-b", ToggleSidebar, None),
        bind("secondary-shift-e", ToggleSidebar, None),
        bind("ctrl-shift-g", ShowCommit, None),
        bind("secondary-shift-m", ToggleProblems, None),
        bind("ctrl-`", ToggleTerminal, None),
        bind("ctrl-~", NewTerminal, None),
        bind("secondary-alt-,", OpenSettingsFile, None),
        bind("secondary-k secondary-s", OpenKeymap, None),
        bind("secondary-k secondary-t", SelectTheme, None),
        bind("secondary-k m", SelectLanguage, None),
        bind("ctrl-r", RecentProjects, None),
        bind("secondary-k right", SplitRight, None),
        bind("secondary-k down", SplitDown, None),
        bind("secondary-k secondary-left", FocusPaneLeft, None),
        bind("secondary-k secondary-right", FocusPaneRight, None),
        bind("secondary-k secondary-up", FocusPaneUp, None),
        bind("secondary-k secondary-down", FocusPaneDown, None),
        bind("secondary-=", IncreaseFontSize, None),
        bind("secondary-+", IncreaseFontSize, None),
        bind("secondary--", DecreaseFontSize, None),
        bind("secondary-0", ResetFontSize, None),
        bind("ctrl-g up", GitPush, None),
        bind("ctrl-g down", GitPull, None),
        bind("f12", GoToDeclaration, e),
        bind("shift-f12", GoToImplementation, e),
        bind("secondary-f12", GoToTypeDefinition, e),
        bind("secondary-t", GoToSymbol, None),
        bind("secondary-k v", ToggleMarkdownPreview, e),
        // The preview has it too: it closes there.
        bind("secondary-k v", ToggleMarkdownPreview, Some("MarkdownPreview")),
        bind("f5", Resume, None),
        bind("shift-f5", StopRun, None),
        bind("f9", ToggleBreakpoint, e),
        bind("f10", StepOver, None),
        bind("f11", StepInto, None),
        bind("shift-f11", StepOut, None),
        bind("f6", PauseProgram, None),
        bind("alt-shift-f12", FindUsages, e),
        bind("f2", RenameSymbol, e),
        bind("secondary-.", ShowContextActions, e),
        bind("secondary-shift-i", ReformatCode, e),
        bind("secondary-k secondary-i", QuickDocumentation, e),
        bind("secondary-k secondary-0", CollapseAllRegions, e),
        bind("secondary-k secondary-j", ExpandAllRegions, e),
        bind("secondary-k secondary-/", ToggleBlockComment, e),
        bind("alt-up", MoveLineUp, e),
        bind("alt-down", MoveLineDown, e),
        bind("secondary-shift-k", DeleteLine, e),
        bind("secondary-shift-enter", NewlineAbove, e),
        bind("shift-enter", Newline, e),
        bind("secondary-d", SelectNextOccurrence, e),
        bind("secondary-shift-l", SelectAllOccurrences, e),
        bind("secondary-u", UnselectOccurrence, e),
        bind("secondary-k z", ToggleSoftWrap, e),
        // Go to (previous) diagnostic.
        bind("f8", NextProblem, e),
        bind("shift-f8", PreviousProblem, e),
    ];
    if mac {
        b.extend([
            // As VS Code's Bookmarks extension (Zed has none).
            bind("cmd-alt-k", ToggleBookmark, None),
            bind("cmd-alt-l", NextBookmark, None),
            bind("cmd-alt-j", PreviousBookmark, None),
            bind("cmd-alt-f", Replace, None),
            bind("alt-cmd-o", RecentProjects, None),
            bind("alt-cmd-right", NextTab, None),
            bind("alt-cmd-left", PrevTab, None),
            // Tasks: Rerun and Spawn.
            bind("cmd-alt-r", Rerun, None),
            bind("cmd-shift-r", RunConfiguration, None),
            bind("cmd-alt-[", CollapseRegion, e),
            bind("cmd-alt-]", ExpandRegion, e),
            bind("alt-shift-down", DuplicateLine, e),
            bind("alt-shift-up", DuplicateLine, e),
            bind("cmd-alt-up", AddCursorAbove, e),
            bind("cmd-alt-down", AddCursorBelow, e),
            bind("ctrl-cmd-right", ExtendSelection, e),
            bind("ctrl-cmd-left", ShrinkSelection, e),
            bind("ctrl-j", JoinLines, e),
            bind("cmd-f8", NextChange, e),
            bind("cmd-shift-f8", PreviousChange, e),
            bind("cmd-alt-z", RollbackHunk, e),
        ]);
    } else {
        b.extend([
            bind("ctrl-alt-k", ToggleBookmark, None),
            bind("ctrl-alt-l", NextBookmark, None),
            bind("ctrl-alt-j", PreviousBookmark, None),
            bind("ctrl-h", Replace, None),
            bind("ctrl-,", OpenSettings, None),
            bind("ctrl-w", CloseTab, None),
            bind("ctrl-pagedown", NextTab, None),
            bind("ctrl-pageup", PrevTab, None),
            bind("ctrl-shift-n", NewWindow, None),
            bind("ctrl-shift-w", CloseWindow, None),
            bind("ctrl-alt-o", RecentProjects, None),
            bind("ctrl-k ctrl-o", OpenFolder, None),
            bind("ctrl-alt-r", Rerun, None),
            bind("alt-shift-t", RunConfiguration, None),
            bind("ctrl-shift-[", CollapseRegion, e),
            bind("ctrl-shift-]", ExpandRegion, e),
            bind("ctrl-alt-shift-down", DuplicateLine, e),
            bind("ctrl-alt-shift-up", DuplicateLine, e),
            bind("shift-alt-up", AddCursorAbove, e),
            bind("shift-alt-down", AddCursorBelow, e),
            bind("alt-shift-right", ExtendSelection, e),
            bind("alt-shift-left", ShrinkSelection, e),
            bind("ctrl-shift-j", JoinLines, e),
            bind("ctrl-f8", NextChange, e),
            bind("ctrl-shift-f8", PreviousChange, e),
            bind("ctrl-k ctrl-r", RollbackHunk, e),
            bind("ctrl-y", Redo, e),
        ]);
    }
    // Go Back / Go Forward.
    b.extend(if mac {
        [("ctrl--", true), ("ctrl-shift--", false), ("ctrl-_", false), ("ctrl-shift-_", false)].as_slice()
    } else {
        [("ctrl-alt--", true), ("ctrl-alt-shift--", false), ("ctrl-alt-_", false), ("ctrl-alt-shift-_", false)].as_slice()
    }
    .iter()
    .map(|&(keys, back)| nav_binding(keys, back)));
    b
}

/// Back (`back`) or Forward on these keys.
fn nav_binding(keys: &'static str, back: bool) -> KeyBinding {
    if back { bind(keys, NavigateBack, None) } else { bind(keys, NavigateForward, None) }
}

/// Everything Find Action / Search Everywhere can run.
pub fn action_entries() -> Vec<ActionEntry> {
    fn a(name: &'static str, action: impl Action) -> ActionEntry {
        ActionEntry { name, action: Box::new(action) }
    }
    let windows_only = cfg!(windows).then(|| a("Connect to WSL…", ConnectToWsl));
    let mut entries = vec![
        a("Search Everywhere", SearchEverywhere),
        a("Find", Find),
        a("Replace", Replace),
        a("Find in Files", FindInFiles),
        a("Replace in Files", ReplaceInFiles),
        a("Find Next Occurrence", FindNext),
        a("Find Previous Occurrence", FindPrevious),
        a("Go to File", GoToFile),
        a("Switch Header/Source", SwitchHeaderSource),
        a("Welcome Setup", WelcomeSetup),
        a("Go to Line:Column", GoToLine),
        a("File Structure", FileStructure),
        a("Terminal: Previous Command", TerminalPreviousCommand),
        a("Terminal: Next Command", TerminalNextCommand),
        a("Terminal: Copy Last Command Output", TerminalCopyCommandOutput),
        a("Navigate Back", NavigateBack),
        a("Navigate Forward", NavigateForward),
        a("Go to Declaration", GoToDeclaration),
        a("Go to Implementation", GoToImplementation),
        a("Go to Type Definition", GoToTypeDefinition),
        a("Go to Symbol", GoToSymbol),
        a("Split Terminal", SplitTerminal),
        a("Rename Terminal…", RenameTerminal),
        a("Select Opened File", SelectOpenedFile),
        a("Toggle Markdown Preview", ToggleMarkdownPreview),
        a("Debug at Caret", DebugAtCaret),
        a("Debug…", DebugConfiguration),
        a("Toggle Line Breakpoint", ToggleBreakpoint),
        a("Add Conditional Breakpoint…", AddConditionalBreakpoint),
        a("Toggle Bookmark", ToggleBookmark),
        a("Toggle Bookmark with Mnemonic…", ToggleBookmarkWithMnemonic),
        a("Edit Bookmark Description…", EditBookmarkDescription),
        a("Show Bookmarks", ShowBookmarks),
        a("Next Bookmark", NextBookmark),
        a("Previous Bookmark", PreviousBookmark),
        a("Show TODO", ShowTodo),
        a("Open Results in Editor", OpenResultsInEditor),
        a("Problems in Editor", ProblemsInEditor),
        a("Compare with Clipboard", CompareWithClipboard),
        a("Compare With…", CompareWithFile),
        a("Compare with Branch…", CompareWithBranch),
        a("New Scratch File…", NewScratchFile),
        a("Scratch Files…", ShowScratches),
        a("Select Language…", SelectLanguage),
        a("Open Excerpt in File", crate::multibuffer::OpenInFile),
        a("Add Logpoint…", AddLogpoint),
        a("Attach to Process…", AttachToProcess),
        a("Resume Program", Resume),
        a("Pause Program", PauseProgram),
        a("Step Over", StepOver),
        a("Step Into", StepInto),
        a("Step Out", StepOut),
        a("Debug Panel", ToggleDebugPanel),
        a("Install 'kuana' Shell Command", InstallShellCommand),
        a("Find Usages", FindUsages),
        a("Call Hierarchy", CallHierarchy),
        a("Type Hierarchy", TypeHierarchy),
        a("Rename…", RenameSymbol),
        a("Show Context Actions", ShowContextActions),
        a("Reformat Code", ReformatCode),
        a("Collapse", CollapseRegion),
        a("Expand", ExpandRegion),
        a("Collapse All", CollapseAllRegions),
        a("Expand All", ExpandAllRegions),
        a("Basic Completion", ShowCompletions),
        a("Quick Documentation", QuickDocumentation),
        a("Restart Language Server", RestartLanguageServer),
        a("Copilot: Sign In", CopilotSignIn),
        a("Copilot: Sign Out", CopilotSignOut),
        a("Show Edit Prediction", ShowEditPrediction),
        a("Terminal", ToggleTerminal),
        a("Run…", RunConfiguration),
        a("Rerun Last", Rerun),
        a("Run Selected Configuration", RunSelected),
        a("Debug Selected Configuration", DebugSelected),
        a("Choose Run Configuration…", ChooseRunConfiguration),
        a("Run Context Configuration", RunAtCaret),
        a("Stop", StopRun),
        a("Split Right", SplitRight),
        a("Split Down", SplitDown),
        a("Next Pane", NextPane),
        a("Previous Pane", PreviousPane),
        a("Focus Pane Left", FocusPaneLeft),
        a("Focus Pane Right", FocusPaneRight),
        a("Focus Pane Above", FocusPaneUp),
        a("Focus Pane Below", FocusPaneDown),
        a("Close Other Tabs", CloseOtherTabs),
        a("Close All Tabs", CloseAllTabs),
        a("Pin / Unpin Tab", TogglePinTab),
        a("New Terminal", NewTerminal),
        a("Recent Files", RecentFiles),
        a("New File", NewFile),
        a("Open File…", OpenFile),
        a("Open Folder…", OpenFolder),
        a("Open Folder in This Window…", OpenFolderInThisWindow),
        a("Add Folder to Project…", AddFolderToProject),
        a("Connect to SSH Host…", ConnectToHost),
        a("Attach to Running Container…", AttachToContainer),
        a("Open in Dev Container", OpenInDevContainer),
        a("Forward a Port…", ForwardPort),
        a("Recent Projects…", RecentProjects),
        a("New Window", NewWindow),
        a("Close Window", CloseWindow),
        a("Minimize Window", MinimizeWindow),
        a("Zoom Window", ZoomWindow),
        a("About Kuana", About),
        a("Save", Save),
        a("Save As…", SaveAs),
        a("Toggle Auto Save", ToggleAutoSave),
        a("Close Tab", CloseTab),
        a("Next Tab", NextTab),
        a("Previous Tab", PrevTab),
        a("Switch to Recent Tab", RecentTab),
        a("Switch to Recent Tab (Backward)", RecentTabBack),
        a("Toggle Project Sidebar", ToggleSidebar),
        a("Toggle Sidebar Position", ToggleSidebarPosition),
        a("Toggle Second Sidebar", ToggleSecondSidebar),
        a("Toggle Classic Layout", ToggleClassicLayout),
        a("Toggle Tools in Title Bar", ToggleToolsInTitleBar),
        a("Toggle Compact Activity Bar", ToggleCompactActivityBar),
        a("Toggle Zen Mode", ToggleZenMode),
        a("Add to Claude Context", AddToClaudeContext),
        a("Import Settings from VS Code or JetBrains…", ImportSettings),
        a("Toggle Problems", ToggleProblems),
        a("Toggle Find Panel", ToggleResults),
        a("Next Result", NextResult),
        a("Rerun Failed Tests", RerunFailedTests),
        a("Test Explorer", ShowTestExplorer),
        a("Local History…", ShowLocalHistory),
        a("Previous Result", PreviousResult),
        a("Duplicate Line or Selection", DuplicateLine),
        a("Delete Line", DeleteLine),
        a("Join Lines", JoinLines),
        a("Move Line Up", MoveLineUp),
        a("Move Line Down", MoveLineDown),
        a("Start New Line", NewlineBelow),
        a("Start New Line Before Current", NewlineAbove),
        a("Comment with Line Comment", ToggleComment),
        a("Comment with Block Comment", ToggleBlockComment),
        a("Extend Selection", ExtendSelection),
        a("Shrink Selection", ShrinkSelection),
        a("Add Selection for Next Occurrence", SelectNextOccurrence),
        a("Unselect Occurrence", UnselectOccurrence),
        a("Select All Occurrences", SelectAllOccurrences),
        a("Add Caret Above", AddCursorAbove),
        a("Add Caret Below", AddCursorBelow),
        a("Toggle Case", ToggleCase),
        a("Convert to Upper Case", ConvertToUpperCase),
        a("Convert to Lower Case", ConvertToLowerCase),
        a("Convert to Title Case", ConvertToTitleCase),
        a("Convert to snake_case", ConvertToSnakeCase),
        a("Convert to kebab-case", ConvertToKebabCase),
        a("Convert to camelCase", ConvertToCamelCase),
        a("Convert to PascalCase", ConvertToPascalCase),
        a("Sort Lines", SortLinesAscending),
        a("Sort Lines Descending", SortLinesDescending),
        a("Reverse Lines", ReverseLines),
        a("Remove Duplicate Lines", RemoveDuplicateLines),
        a("Select All", SelectAll),
        a("Select Line", SelectLine),
        a("Undo", Undo),
        a("Redo", Redo),
        a("Commit…", ShowCommit),
        a("Toggle Commit Panel", ToggleCommit),
        a("Show Pull Requests", TogglePullRequests),
        a("Refresh Pull Requests", RefreshPullRequests),
        a("Database", ToggleDatabase),
        a("Agents", ToggleAgents),
        a("New Agent Session", NewAgentSession),
        a("Ask Agent", AskAgent),
        a("Fix with Agent", FixWithAgent),
        a("Explain with Agent", ExplainWithAgent),
        a("Inline Assist", InlineAssist),
        a("Dictate", crate::dictation::Dictate),
        a("Write Commit Message with AI", WriteCommitMessage),
        a("New Database Connection…", NewDatabaseConnection),
        a("Toggle Database Results", ToggleDatabaseResults),
        a("Run SQL Statement", RunSqlStatement),
        a("Run SQL Script", RunSqlScript),
        a("New SQL Script", NewSqlScript),
        a("Push…", GitPush),
        a("Update Project (Pull)", GitPull),
        a("Sync (Pull, Then Push)", GitSync),
        a("Undo Last Commit", GitUndoCommit),
        a("Resolve Conflicts…", ResolveConflicts),
        a("Fetch", GitFetch),
        a("Branches…", GitBranches),
        a("Stash Changes…", GitStash),
        a("Manage Remotes…", ManageRemotes),
        a("Clone Repository…", GitClone),
        a("Get from Version Control…", GitClone),
        a("Initialize Git Repository", GitInit),
        a("Open Repository in Browser", OpenRemote),
        a("Git Log", ToggleGitLog),
        a("Show History for File", ShowFileHistory),
        a("Stage Lines", StageHunk),
        a("Unstage Lines", UnstageHunk),
        a("Accept Current Change", AcceptCurrent),
        a("Accept Incoming Change", AcceptIncoming),
        a("Accept Both Changes", AcceptBoth),
        a("Accept Combination", AcceptCombination),
        a("Rollback Lines", RollbackHunk),
        a("Next Change", NextChange),
        a("Previous Change", PreviousChange),
        a("Next Problem", NextProblem),
        a("Previous Problem", PreviousProblem),
        a("Toggle Inline Git Blame", ToggleInlineBlame),
        a("Soft-Wrap", ToggleSoftWrap),
        a("Toggle Inlay Hints", ToggleInlayHints),
        a("Settings…", OpenSettings),
        a("Extensions…", OpenExtensions),
        a("Project Trust…", ProjectTrust),
        a("Undo File Change", UndoFileChange),
        a("Redo File Change", RedoFileChange),
        a("Reload Extensions", ReloadExtensions),
        a("Preferences…", OpenSettings),
        a("Check for Updates…", CheckForUpdates),
        a("Open settings.json", OpenSettingsFile),
        a("Open Project Settings (.kuana/settings.json)", OpenProjectSettings),
        a("Open keymap.json", OpenKeymap),
        a("Increase Font Size", IncreaseFontSize),
        a("Decrease Font Size", DecreaseFontSize),
        a("Reset Font Size", ResetFontSize),
        a("Select Theme…", SelectTheme),
        a("Open Themes Folder", OpenThemesFolder),
        a("Open Snippets Folder", OpenSnippetsFolder),
        a("Reload Themes", ReloadThemes),
        a("Quit", Quit),
    ];
    entries.extend(windows_only);
    entries
}

// ---- User keymap -----------------------------------------------------------------

/// Marks bindings from `keymap.json`, so shortcut hints show them first.
pub const USER_BINDING: KeyBindingMetaIndex = KeyBindingMetaIndex(1);

pub fn keymap_path() -> Option<PathBuf> {
    config_dir().map(|d| d.join("keymap.json"))
}

/// One block of `keymap.json`: bindings, optionally limited to a context.
#[derive(Deserialize)]
struct Section {
    #[serde(default)]
    context: Option<String>,
    #[serde(default)]
    bindings: HashMap<String, serde_json::Value>,
}

/// Replaces all key bindings with the built-in keymap plus the user's
/// `keymap.json`. User bindings come later, so they win. Returns problems
/// with the user file; the bindings that are fine still apply.
pub fn install(cx: &mut App) -> Vec<String> {
    let base = current(cx);
    let (user, problems) = user_bindings(cx);
    let defaults = bindings(base);
    let passthrough = terminal_passthrough(&defaults);
    let extensions = extension_bindings(&defaults, cx);
    cx.clear_key_bindings();
    cx.bind_keys(defaults);
    cx.bind_keys(passthrough);
    // Above Kuana's own, under the user's.
    cx.bind_keys(extensions);
    cx.bind_keys(user);
    // Menus show shortcuts and observe this to pick up new ones.
    cx.set_global(Installed(base));
    problems
}

// ---- Extensions' shortcuts ---------------------------------------------------------

/// A shortcut an extension gives one of its commands (`key` in
/// `[kuana.commands.<id>]`).
#[derive(Clone, Debug, PartialEq)]
pub struct ExtensionKey {
    pub extension: String,
    pub command: String,
    pub key: String,
}

/// The extensions' shortcuts as of the last `install`, and the ones it left
/// out because Kuana's keymap has the key.
static EXTENSION_KEYS: std::sync::Mutex<(Vec<ExtensionKey>, Vec<ExtensionKey>)> = std::sync::Mutex::new((Vec::new(), Vec::new()));

fn extension_keys() -> Vec<ExtensionKey> {
    let mut keys = Vec::new();
    for c in crate::extensions::contributions() {
        for command in &c.commands {
            if let Some(key) = &command.key {
                keys.push(ExtensionKey { extension: c.extension.clone(), command: command.id.clone(), key: key.clone() });
            }
        }
    }
    keys
}

/// Extensions' default shortcuts for their commands. A key the built-in
/// keymap uses anywhere stays Kuana's: an extension never takes over a
/// shortcut the user knows (they can still bind it in `keymap.json`).
fn extension_bindings(defaults: &[KeyBinding], cx: &App) -> Vec<KeyBinding> {
    let wanted = extension_keys();
    let mut bound = Vec::new();
    let mut skipped = Vec::new();
    if !wanted.is_empty() {
        let mut taken: std::collections::HashSet<String> = defaults.iter().map(binding_keys).collect();
        for key in &wanted {
            let data = serde_json::json!({ "extension": key.extension, "command": key.command });
            let binding = cx
                .build_action("workspace::RunExtensionCommand", Some(data))
                .ok()
                .and_then(|action| KeyBinding::load(&key.key, action, None, false, None, cx).ok());
            match binding {
                // The first extension to ask for a key has it.
                Some(binding) if taken.insert(binding_keys(&binding)) => bound.push(binding),
                _ => skipped.push(key.clone()),
            }
        }
    }
    *EXTENSION_KEYS.lock().unwrap_or_else(|e| e.into_inner()) = (wanted, skipped);
    bound
}

/// The extensions changed: installs the keymap again if their shortcuts did
/// (so with none, as at most starts, nothing happens).
pub fn sync_extension_keys(cx: &mut App) {
    let installed = EXTENSION_KEYS.lock().unwrap_or_else(|e| e.into_inner()).0.clone();
    if cx.has_global::<Installed>() && extension_keys() != installed {
        install(cx);
    }
}

/// The shortcuts of `extension`'s commands that weren't bound, because the
/// keymap already uses the key (for its row in Settings → Extensions).
pub fn skipped_extension_keys(extension: &str) -> Vec<ExtensionKey> {
    EXTENSION_KEYS.lock().unwrap_or_else(|e| e.into_inner()).1.iter().filter(|k| k.extension == extension).cloned().collect()
}

/// In the terminal, keys belong to the shell (Ctrl+R searches history, Ctrl+F
/// moves the cursor). This turns off the app's global shortcuts there, except
/// ⌘/Cmd ones and a few for getting around; JetBrains does the same.
/// A built-in binding. `secondary-` is ⌘ on macOS and Ctrl elsewhere: GPUI only resolves it
/// given the system, which takes an `App` (`KeyBinding::load`), and these are made without one.
fn bind<A: Action>(keys: &'static str, action: A, context: Option<&str>) -> KeyBinding {
    let keys = if keys.contains("secondary-") {
        static_keys(keys.replace("secondary-", if cfg!(target_os = "macos") { "cmd-" } else { "ctrl-" }))
    } else {
        keys
    };
    KeyBinding::new(keys, action, context)
}

/// Keys built at run time, as `KeyBinding::new` takes them (`&'static str`; parsing anything
/// else needs an `App`). Each is kept once, so installing the bindings again keeps no more.
fn static_keys(keys: String) -> &'static str {
    static KEYS: std::sync::Mutex<std::collections::BTreeSet<&'static str>> =
        std::sync::Mutex::new(std::collections::BTreeSet::new());
    let mut kept = KEYS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(&k) = kept.get(keys.as_str()) {
        return k;
    }
    let k: &'static str = Box::leak(keys.into_boxed_str());
    kept.insert(k);
    k
}

fn terminal_passthrough(defaults: &[KeyBinding]) -> Vec<KeyBinding> {
    const KEEP: &[&str] = &[
        "workspace::ToggleTerminal",
        "workspace::NewTerminal",
        "workspace::ToggleGitLog",
        "workspace::NextTab",
        "workspace::PrevTab",
        "workspace::RecentTab",
        "workspace::RecentTabBack",
        "workspace::FindAction",
        "workspace::ToggleSidebar",
        "workspace::ToggleProblems",
        "workspace::Quit",
    ];
    // Keys the terminal itself uses (Ctrl+Shift+C/V/F) stay its own.
    let terminal_keys: Vec<String> =
        defaults.iter().filter(|b| b.predicate().is_some_and(|p| p.to_string() == "Terminal")).map(binding_keys).collect();
    defaults
        .iter()
        .filter(|b| b.predicate().is_none() && !KEEP.contains(&b.action().name()))
        .filter(|b| !b.keystrokes().iter().any(|k| k.inner().modifiers.platform))
        .filter(|b| !terminal_keys.contains(&binding_keys(b)))
        .map(|b| {
            let keys: Vec<String> = b.keystrokes().iter().map(|k| k.inner().unparse(host_os())).collect();
            bind(static_keys(keys.join(" ")), NoAction, Some("Terminal"))
        })
        .collect()
}

fn user_bindings(cx: &App) -> (Vec<KeyBinding>, Vec<String>) {
    let mut out = Vec::new();
    let mut problems = Vec::new();
    let Some(text) = keymap_path().and_then(|p| std::fs::read_to_string(p).ok()) else {
        return (out, problems);
    };
    if text.trim().is_empty() {
        return (out, problems);
    }
    let sections: Vec<Section> = match serde_json::from_str(&strip_jsonc(&text)) {
        Ok(sections) => sections,
        Err(err) => return (out, vec![format!("keymap.json: {err}")]),
    };
    // Find Action's names work too, so nobody has to look up ids.
    let by_label: HashMap<&'static str, Box<dyn Action>> =
        action_entries().into_iter().map(|e| (e.name, e.action)).collect();
    for section in sections {
        let context = match section.context.as_deref().map(str::trim).filter(|c| !c.is_empty()) {
            Some(c) => match KeyBindingContextPredicate::parse(c) {
                Ok(predicate) => Some(Rc::new(predicate)),
                Err(err) => {
                    problems.push(format!("keymap.json: invalid context \"{c}\": {err}"));
                    continue;
                }
            },
            None => None,
        };
        for (keys, value) in section.bindings {
            let action: Box<dyn Action> = match &value {
                // null removes a built-in binding.
                serde_json::Value::Null => Box::new(NoAction),
                serde_json::Value::String(name) => match by_label.get(name.as_str()) {
                    Some(action) => action.boxed_clone(),
                    None => match cx.build_action(name, None) {
                        Ok(action) => action,
                        Err(_) => {
                            let names = by_label.keys().copied().chain(cx.all_action_names().iter().copied());
                            problems.push(match theme::closest(name, names) {
                                Some(near) => format!("keymap.json: unknown action \"{name}\" (did you mean \"{near}\"?)"),
                                None => format!("keymap.json: unknown action \"{name}\""),
                            });
                            continue;
                        }
                    },
                },
                _ => {
                    problems.push(format!("keymap.json: \"{keys}\" should map to an action name or null"));
                    continue;
                }
            };
            match KeyBinding::load(&keys, action, context.clone(), false, None, cx) {
                Ok(binding) => out.push(binding.with_meta(USER_BINDING)),
                Err(err) => problems.push(format!("keymap.json: invalid keys \"{keys}\": {err}")),
            }
        }
    }
    (out, problems)
}

/// The comment at the top of `keymap.json`.
const KEYMAP_HEADER: &str = r#"// Kuana key bindings, added on top of the built-in keymap
// ("base_keymap" in settings.json: JetBrains, VSCode, SublimeText or Zed).
// Changes apply when you save this file.
//
// Keys: "cmd-shift-d", "ctrl-alt-l", "f5", or two strokes like "cmd-k cmd-s".
//       "secondary" means Cmd on macOS and Ctrl elsewhere.
// Actions: a name from Find Action ("Duplicate Line or Selection") or an
//          action id ("editor::DuplicateLine"). null removes a built-in binding.
// Context: "Editor" for the code editor; leave it out to bind everywhere
//          (bindings in a more specific context still win there).
"#;

/// Written by Open Keymap when there's no file yet.
pub const KEYMAP_TEMPLATE: &str = r#"// Kuana key bindings, added on top of the built-in keymap
// ("base_keymap" in settings.json: JetBrains, VSCode, SublimeText or Zed).
// Changes apply when you save this file.
//
// Keys: "cmd-shift-d", "ctrl-alt-l", "f5", or two strokes like "cmd-k cmd-s".
//       "secondary" means Cmd on macOS and Ctrl elsewhere.
// Actions: a name from Find Action ("Duplicate Line or Selection") or an
//          action id ("editor::DuplicateLine"). null removes a built-in binding.
// Context: "Editor" for the code editor; leave it out to bind everywhere
//          (bindings in a more specific context still win there).
[
  // {
  //   "context": "Editor",
  //   "bindings": {
  //     "secondary-shift-d": "Duplicate Line or Selection",
  //     "secondary-d": null
  //   }
  // }
]
"#;

// ---- Editing keymap.json (Preferences) --------------------------------------------

/// What Preferences does to an action's shortcut.
#[derive(Clone, Debug, PartialEq)]
pub enum ShortcutChange {
    /// Use these keys (`unparse`d, e.g. "cmd-shift-d") instead of the current ones.
    Set(String),
    /// Leave the action without a shortcut.
    Remove,
    /// Back to the built-in shortcuts.
    Reset,
}

/// The keys of a binding as written in `keymap.json`.
/// The system whose key names keystrokes are written with (`cmd-s` on macOS), as `keymap.json`
/// and GPUI's parser use them: the one Kuana was built for.
pub fn host_os() -> gpui::OperatingSystem {
    if cfg!(target_os = "macos") {
        gpui::OperatingSystem::Mac
    } else if cfg!(target_os = "windows") {
        gpui::OperatingSystem::Windows
    } else {
        gpui::OperatingSystem::Linux
    }
}

pub fn binding_keys(binding: &KeyBinding) -> String {
    binding.keystrokes().iter().map(|k| k.unparse(crate::keymap::host_os())).collect::<Vec<_>>().join(" ")
}

/// Changes an action's shortcut in `keymap.json`. `name` is its Find Action
/// name, which is what gets written. The file is rewritten (its header
/// comment is kept); a file that doesn't parse is left alone.
pub fn change_shortcut(name: &str, action: &dyn Action, change: ShortcutChange, cx: &App) -> Result<(), String> {
    let path = keymap_path().ok_or("no config directory")?;
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    let mut sections: Vec<Value> = if text.trim().is_empty() {
        Vec::new()
    } else {
        serde_json::from_str(&strip_jsonc(&text)).map_err(|e| format!("keymap.json has an error: {e}"))?
    };
    let by_label: HashMap<&'static str, Box<dyn Action>> =
        action_entries().into_iter().map(|e| (e.name, e.action)).collect();
    let refers = |value: &str| match by_label.get(value) {
        Some(a) => a.partial_eq(action),
        None => cx.build_action(value, None).is_ok_and(|a| a.partial_eq(action)),
    };
    let defaults: Vec<(String, Option<String>)> = bindings(current(cx))
        .iter()
        .filter(|b| b.action().partial_eq(action))
        .map(|b| (binding_keys(b), b.predicate().map(|p| p.to_string())))
        .collect();
    apply_shortcut_change(&mut sections, refers, name, &defaults, &change);
    let json = serde_json::to_string_pretty(&sections).map_err(|e| e.to_string())?;
    crate::state::write_atomic(&path, format!("{KEYMAP_HEADER}{json}\n").as_bytes()).map_err(|e| e.to_string())
}

/// Adds imported shortcuts to `keymap.json` (keys as it writes them, Find
/// Action labels, contexts), keeping what's there; returns how many.
pub fn import_bindings(bindings: &[crate::import::Binding]) -> Result<usize, String> {
    let path = keymap_path().ok_or("no config directory")?;
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    let mut sections: Vec<Value> = if text.trim().is_empty() {
        Vec::new()
    } else {
        serde_json::from_str(&strip_jsonc(&text)).map_err(|e| format!("keymap.json has an error: {e}"))?
    };
    sections.retain(Value::is_object);
    for binding in bindings {
        section_bindings(&mut sections, binding.context).insert(binding.keys.clone(), Value::String(binding.action.to_string()));
    }
    let json = serde_json::to_string_pretty(&sections).map_err(|e| e.to_string())?;
    crate::state::write_atomic(&path, format!("{KEYMAP_HEADER}{json}\n").as_bytes()).map_err(|e| e.to_string())?;
    Ok(bindings.len())
}

/// The bindings object of the section for `context`, added when missing.
fn section_bindings<'a>(sections: &'a mut Vec<Value>, context: Option<&str>) -> &'a mut serde_json::Map<String, Value> {
    let matches = |section: &Value| {
        let found = section.get("context").and_then(Value::as_str).map(str::trim).filter(|c| !c.is_empty());
        found == context
    };
    let ix = match sections.iter().position(matches) {
        Some(ix) => ix,
        None => {
            let mut section = serde_json::Map::new();
            if let Some(context) = context {
                section.insert("context".into(), context.into());
            }
            sections.push(Value::Object(section));
            sections.len() - 1
        }
    };
    let section = sections[ix].as_object_mut().expect("sections are objects");
    if !section.get("bindings").is_some_and(Value::is_object) {
        section.insert("bindings".into(), Value::Object(Default::default()));
    }
    section.get_mut("bindings").and_then(Value::as_object_mut).expect("inserted above")
}

/// The edit behind [`change_shortcut`]: `refers` tells whether an action name
/// in the file means this action, `defaults` are its built-in keys and contexts.
fn apply_shortcut_change(
    sections: &mut Vec<Value>,
    refers: impl Fn(&str) -> bool,
    name: &str,
    defaults: &[(String, Option<String>)],
    change: &ShortcutChange,
) {
    sections.retain(Value::is_object);
    // The user's own bindings for the action go; the change decides what's next.
    for section in sections.iter_mut() {
        if let Some(bindings) = section.get_mut("bindings").and_then(Value::as_object_mut) {
            bindings.retain(|_, v| !v.as_str().is_some_and(&refers));
        }
    }
    let new_keys = match change {
        ShortcutChange::Set(keys) => Some(keys.as_str()),
        _ => None,
    };
    for (keys, context) in defaults {
        let bindings = section_bindings(sections, context.as_deref());
        if *change == ShortcutChange::Reset || new_keys == Some(keys.as_str()) {
            // Bring the built-in binding back if it was turned off.
            if bindings.get(keys).is_some_and(Value::is_null) {
                bindings.shift_remove(keys);
            }
        } else if !bindings.contains_key(keys) {
            bindings.insert(keys.clone(), Value::Null);
        }
    }
    if let Some(keys) = new_keys
        && !defaults.iter().any(|(k, _)| k == keys)
    {
        // Where the built-in binding lives, so it applies in the same places.
        let context = defaults.first().and_then(|(_, c)| c.as_deref());
        section_bindings(sections, context).insert(keys.to_string(), name.into());
    }
    sections.retain(|s| s.get("bindings").and_then(Value::as_object).is_none_or(|b| !b.is_empty()));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a keystroke runs in the innermost of `contexts`, as GPUI resolves it.
    fn resolve(base: BaseKeymap, keys: &str, contexts: &[&str]) -> Option<&'static str> {
        let defaults = bindings(base);
        let mut all = defaults.clone();
        all.extend(terminal_passthrough(&defaults));
        let keymap = gpui::Keymap::new(all);
        let stack: Vec<gpui::KeyContext> = contexts.iter().map(|c| gpui::KeyContext::parse(c).unwrap()).collect();
        let input = [gpui::Keystroke::parse_with_os(keys, host_os()).unwrap()];
        keymap.bindings_for_input(&input, &stack).0.first().map(|b| b.action().name())
    }

    #[test]
    fn context_bindings_win_where_they_apply() {
        if !cfg!(target_os = "macos") {
            return;
        }
        for base in [BaseKeymap::JetBrains, BaseKeymap::VSCode, BaseKeymap::SublimeText, BaseKeymap::Zed] {
            // A keymap's own ⌘T (Update Project, Go to Symbol, Go to File) stays outside the terminal.
            assert_eq!(resolve(base, "cmd-t", &["Workspace", "Terminal"]), Some("workspace::NewTerminal"), "{base:?}");
            assert_ne!(resolve(base, "cmd-t", &["Workspace", "Editor"]), Some("workspace::NewTerminal"), "{base:?}");
            assert_eq!(resolve(base, "cmd-k", &["Workspace", "Terminal"]), Some("terminal::TerminalClear"), "{base:?}");
            assert_eq!(resolve(base, "cmd-w", &["Workspace", "Terminal"]), Some("workspace::CloseTerminal"), "{base:?}");
        }
        assert_eq!(resolve(BaseKeymap::JetBrains, "cmd-t", &["Workspace", "Editor"]), Some("workspace::GitPull"));
        // A proposed change's tab takes ⌘↩ / ⌘⌫ (Ctrl elsewhere).
        assert_eq!(resolve(BaseKeymap::JetBrains, "cmd-enter", &["Workspace", "DiffView"]), Some("diff::AcceptProposal"));
        assert_eq!(resolve(BaseKeymap::VSCode, "cmd-backspace", &["Workspace", "DiffView"]), Some("diff::RejectProposal"));
        // JetBrains' F7: Next Change in a diff, Step Into elsewhere.
        assert_eq!(resolve(BaseKeymap::JetBrains, "f7", &["Workspace", "DiffView"]), Some("editor::NextChange"));
        assert_eq!(resolve(BaseKeymap::JetBrains, "f7", &["Workspace", "Editor"]), Some("workspace::StepInto"));
    }
    #[test]
    fn problem_keys_follow_each_editor() {
        let editor = &["Workspace", "Editor"];
        for (base, next, previous) in [
            (BaseKeymap::JetBrains, "f2", "shift-f2"),
            (BaseKeymap::VSCode, "f8", "shift-f8"),
            (BaseKeymap::Zed, "f8", "shift-f8"),
            (BaseKeymap::SublimeText, "f4", "shift-f4"),
        ] {
            assert_eq!(resolve(base, next, editor), Some("editor::NextProblem"), "{base:?}");
            assert_eq!(resolve(base, previous, editor), Some("editor::PreviousProblem"), "{base:?}");
        }
        // F8 stays JetBrains' Step Over, F2 VS Code's and Zed's Rename.
        assert_eq!(resolve(BaseKeymap::JetBrains, "f8", editor), Some("workspace::StepOver"));
        assert_eq!(resolve(BaseKeymap::VSCode, "f2", editor), Some("editor::RenameSymbol"));
        assert_eq!(resolve(BaseKeymap::Zed, "f2", editor), Some("editor::RenameSymbol"));
    }

    #[test]
    fn the_file_tree_and_its_search_field_take_the_same_keys() {
        let tree_keys = [
            ("up", "editor::MoveUp"),
            ("down", "editor::MoveDown"),
            ("enter", "editor::Newline"),
            ("escape", "editor::Cancel"),
            // Find in the tree searches it.
            ("secondary-f", "workspace::Find"),
        ];
        for base in BaseKeymap::ALL {
            for (keys, action) in tree_keys {
                assert_eq!(resolve(base, keys, &["Workspace", "FileTree"]), Some(action), "{base:?}: {keys}");
                // The search field passes them on to the tree.
                assert_eq!(resolve(base, keys, &["Workspace", "FileTree", "Editor"]), Some(action), "{base:?}: {keys} in the field");
            }
            assert_eq!(resolve(base, "left", &["Workspace", "FileTree"]), Some("editor::MoveLeft"), "{base:?}");
            assert_eq!(resolve(base, "right", &["Workspace", "FileTree"]), Some("editor::MoveRight"), "{base:?}");
        }
    }

    #[test]
    fn the_agent_composer_sends_on_enter() {
        let at = ["Workspace", "AgentComposer", "Editor"];
        for base in BaseKeymap::ALL {
            assert_eq!(resolve(base, "enter", &at), Some("agents::SendMessage"), "{base:?}");
            assert_eq!(resolve(base, "shift-enter", &at), Some("editor::Newline"), "{base:?}");
            assert_eq!(resolve(base, "escape", &at), Some("agents::StopAgent"), "{base:?}");
            // Other editors keep theirs.
            assert_eq!(resolve(base, "enter", &["Workspace", "Editor"]), Some("editor::Newline"), "{base:?}");
        }
    }

    /// The agents' shortcuts off macOS are used by nothing else in any keymap
    /// (`secondary` there is Ctrl).
    #[test]
    fn agent_keys_are_free_off_macos() {
        let ours = ["workspace::ToggleAgents", "workspace::NewAgentSession", "workspace::AskAgent", "workspace::InlineAssist"];
        for base in BaseKeymap::ALL {
            let all = layers(base, false);
            let key_of = |b: &KeyBinding| {
                let k = &b.keystrokes()[0];
                let mut m = *k.modifiers();
                if m.platform {
                    m.platform = false;
                    m.control = true;
                }
                (m, k.key().to_string())
            };
            for agent in all.iter().filter(|b| ours.contains(&b.action().name())) {
                let clash: Vec<&str> = all.iter().filter(|b| !ours.contains(&b.action().name()) && b.keystrokes().len() == 1 && key_of(b) == key_of(agent)).map(|b| b.action().name()).collect();
                assert!(clash.is_empty(), "{base:?}: {} shares its key with {clash:?}", agent.action().name());
            }
        }
    }

    use serde_json::json;

    fn layers(base: BaseKeymap, mac: bool) -> Vec<KeyBinding> {
        let mut b = common(mac);
        b.extend(match base {
            BaseKeymap::JetBrains => jetbrains(mac),
            BaseKeymap::VSCode => vscode(mac),
            BaseKeymap::SublimeText => sublime_text(mac),
            BaseKeymap::Zed => zed(mac),
        });
        b
    }

    #[test]
    fn keymaps_have_no_conflicts_and_cover_the_essentials() {
        let essentials: [(&str, Box<dyn Action>); 8] = [
            ("Find Action", Box::new(FindAction)),
            ("Go to File", Box::new(GoToFile)),
            ("Go to Line", Box::new(GoToLine)),
            ("Terminal", Box::new(ToggleTerminal)),
            ("Go to Declaration", Box::new(GoToDeclaration)),
            ("Duplicate Line", Box::new(DuplicateLine)),
            ("Delete Line", Box::new(DeleteLine)),
            ("Select Next Occurrence", Box::new(SelectNextOccurrence)),
        ];
        for base in BaseKeymap::ALL {
            // GPUI turns `secondary` into the host's ⌘ or Ctrl, so only the
            // host's variant can be checked (CI runs on macOS, Linux and Windows).
            {
                let mac = cfg!(target_os = "macos");
                let bindings = layers(base, mac);
                // The same keys in the same context must mean one thing.
                let mut seen: HashMap<(String, String), &'static str> = HashMap::new();
                for b in &bindings {
                    let place = (binding_keys(b), b.predicate().map(|p| p.to_string()).unwrap_or_default());
                    if let Some(other) = seen.insert(place.clone(), b.action().name()) {
                        assert_eq!(other, b.action().name(), "{base:?} (mac: {mac}): {place:?} is bound twice");
                    }
                }
                for (name, action) in &essentials {
                    assert!(
                        bindings.iter().any(|b| b.action().partial_eq(action.as_ref())),
                        "{base:?} (mac: {mac}) has no shortcut for {name}"
                    );
                }
            }
        }
    }

    #[test]
    fn jetbrains_run_and_debug_keys_run_the_selected_configuration() {
        // As in JetBrains IDEs; the other keymaps' Run keys mean "rerun the last task".
        for (mac, run, debug) in [(true, "ctrl-r", "ctrl-d"), (false, "shift-f10", "shift-f9")] {
            let bindings = layers(BaseKeymap::JetBrains, mac);
            let action = |keys: &str| bindings.iter().rev().find(|b| binding_keys(b) == keys).map(|b| b.action().name());
            assert_eq!(action(run), Some(RunSelected.name()), "mac: {mac}");
            assert_eq!(action(debug), Some(DebugSelected.name()), "mac: {mac}");
        }
        assert!(layers(BaseKeymap::VSCode, false).iter().any(|b| b.action().partial_eq(&Rerun)));
    }

    #[test]
    fn edits_shortcuts() {
        let refers = |v: &str| v == "Duplicate" || v == "editor::DuplicateLine";
        let defaults = vec![("cmd-d".to_string(), Some("Editor".to_string()))];
        let mut sections = vec![json!({"bindings": {"f5": "Run", "cmd-1": "editor::DuplicateLine"}})];

        let set = ShortcutChange::Set("cmd-shift-d".into());
        apply_shortcut_change(&mut sections, refers, "Duplicate", &defaults, &set);
        assert_eq!(
            sections,
            vec![
                json!({"bindings": {"f5": "Run"}}),
                json!({"context": "Editor", "bindings": {"cmd-d": null, "cmd-shift-d": "Duplicate"}}),
            ]
        );

        // Setting the built-in keys again needs no entries of its own.
        let back = ShortcutChange::Set("cmd-d".into());
        apply_shortcut_change(&mut sections, refers, "Duplicate", &defaults, &back);
        assert_eq!(sections, vec![json!({"bindings": {"f5": "Run"}})]);

        apply_shortcut_change(&mut sections, refers, "Duplicate", &defaults, &ShortcutChange::Remove);
        assert_eq!(sections[1], json!({"context": "Editor", "bindings": {"cmd-d": null}}));
        apply_shortcut_change(&mut sections, refers, "Duplicate", &defaults, &ShortcutChange::Reset);
        assert_eq!(sections, vec![json!({"bindings": {"f5": "Run"}})]);

        // An action without built-in keys binds everywhere.
        let mut sections = Vec::new();
        apply_shortcut_change(&mut sections, |_| false, "Git Log", &[], &ShortcutChange::Set("f9".into()));
        assert_eq!(sections, vec![json!({"bindings": {"f9": "Git Log"}})]);
    }
}

