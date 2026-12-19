//! The text editor view: multi-cursor editing, keyboard/mouse/IME input and a
//! custom element that paints only the visible lines straight to the GPU.

mod bookmarks;
mod excerpt;
mod fold;
mod format;
mod linked;
mod colors;
mod conflict;
mod debug_values;
mod extension;
pub(crate) mod derived;
mod lsp;
mod markers;
mod minimap;
mod prediction;
mod run;
mod snippet;
mod semantic;
mod sticky;
mod transform;
mod unloaded;
mod vim;

pub use bookmarks::EditorBookmarksChanged;
pub use debug_values::{EditorDebugChildren, EditorEvaluate};

/// The semantic token types and modifiers Kuana tells servers it knows.
pub fn semantic_token_types() -> &'static [&'static str] {
    semantic::TOKEN_TYPES
}

pub fn semantic_token_modifiers() -> &'static [&'static str] {
    semantic::TOKEN_MODIFIERS
}
pub use excerpt::ExcerptEvent;
pub use format::FormatError;
pub use lsp::EditorLspEvent;
pub use run::{EditorBreakpointMenu, EditorBreakpointsChanged, EditorRunEvent, EditorRunSql};
pub use sticky::Crumb;
pub use unloaded::{EditorLoaded, Unloaded};

use std::{
    collections::HashMap,
    ops::Range,
    sync::{Arc, atomic::AtomicBool},
    time::Duration,
};

use gpui::{
    App, Bounds, ClipboardItem, ContentMask, Context, CursorStyle, Element, ElementId,
    ElementInputHandler, Entity, EntityInputHandler, EventEmitter, FocusHandle, Focusable, Font,
    FontStyle,
    GlobalElementId, Hitbox, HitboxBehavior, Hsla, InspectorElementId, IntoElement, LayoutId,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PaintQuad, Pixels, Point, Render,
    ScrollEvent, ShapedLine, SharedString, Style, Task, TextRun, UTF16Selection,
    UnderlineStyle, Window, actions, div, fill, font, point, prelude::*, px, relative, size,
};

use crate::{
    assets::Icon,
    conflict::Resolution,
    document::{Document, EditKind, Selection},
    document_diff::DocumentDiff,
    git::{self, BlameLine, Hunk, HunkKind},
    lint::{self, Severity, external::ExternalLinter},
    search::SearchMatches,
    settings::{FileSettings, Settings, ShowWhitespace},
    syntax::Dedent,
    theme::Theme,
    ui::HoverFill,
    wrap::{self, Break, WrapKey, WrapMap},
};

const SCROLLBAR_WIDTH: f32 = 12.0;
const TEXT_PADDING: f32 = 6.0;
/// Distance of the git change bar's center from the gutter's right edge.
const GIT_BAR_OFFSET: f32 = 8.0;
/// The fold arrow sits this far left of the gutter's right edge (to its right edge).
const FOLD_ZONE_RIGHT: f32 = 14.0;
const FOLD_ICON: f32 = 12.0;
/// The ▶ for runnable lines, at the gutter's left edge (where the problem dot goes).
const RUN_ICON: f32 = 11.0;
/// How much of its color code a server marks as unused keeps (Zed's
/// `unnecessary_code_fade` of 0.3).
const UNNECESSARY_OPACITY: f32 = 0.7;
/// How long the caret blinks for after it last moved (or the editor got the
/// keyboard). Then it stays on: each blink redraws the whole window, and an
/// editor someone is reading would otherwise do that twice a second forever.
/// GTK stops after the same 10 seconds.
const BLINK_FOR: Duration = Duration::from_secs(10);
/// Half a blink: on for this long, then off for this long.
const BLINK_INTERVAL: Duration = Duration::from_millis(530);

actions!(
    editor,
    [
        MoveLeft,
        MoveRight,
        MoveUp,
        MoveDown,
        SelectLeft,
        SelectRight,
        SelectUp,
        SelectDown,
        MoveWordLeft,
        MoveWordRight,
        SelectWordLeft,
        SelectWordRight,
        MoveLineStart,
        MoveLineEnd,
        SelectLineStart,
        SelectLineEnd,
        MoveDocStart,
        MoveDocEnd,
        SelectDocStart,
        SelectDocEnd,
        PageUp,
        PageDown,
        Backspace,
        Delete,
        DeleteWordLeft,
        DeleteWordRight,
        DeleteToLineStart,
        Newline,
        NewlineBelow,
        Indent,
        Outdent,
        SelectAll,
        SelectLine,
        Copy,
        Cut,
        Paste,
        Undo,
        Redo,
        ToggleComment,
        DuplicateLine,
        MoveLineUp,
        MoveLineDown,
        SelectNextOccurrence,
        AddCursorAbove,
        AddCursorBelow,
        Cancel,
        ShowCharacterPalette,
        DeleteLine,
        ExtendSelection,
        ShrinkSelection,
        UnselectOccurrence,
        SelectAllOccurrences,
        ToggleCase,
        ConvertToUpperCase,
        ConvertToLowerCase,
        ConvertToTitleCase,
        ConvertToSnakeCase,
        ConvertToKebabCase,
        ConvertToCamelCase,
        ConvertToPascalCase,
        SortLinesAscending,
        SortLinesDescending,
        ReverseLines,
        RemoveDuplicateLines,
        JoinLines,
        NewlineAbove,
        ToggleBlockComment,
        ShowEditPrediction,
        RollbackHunk,
        StageHunk,
        UnstageHunk,
        AcceptCurrent,
        AcceptIncoming,
        AcceptBoth,
        AcceptCombination,
        NextChange,
        PreviousChange,
        NextProblem,
        PreviousProblem,
        ToggleInlineBlame,
        ToggleSoftWrap,
        ToggleInlayHints,
        ToggleMarkdownPreview,
        ShowCompletions,
        QuickDocumentation,
        GoToDeclaration,
        GoToImplementation,
        GoToTypeDefinition,
        FindUsages,
        CallHierarchy,
        TypeHierarchy,
        RenameSymbol,
        ShowContextActions,
        ReformatCode,
        CollapseRegion,
        ExpandRegion,
        CollapseAllRegions,
        ExpandAllRegions,
        RunAtCaret,
        DebugAtCaret,
        ToggleBreakpoint,
        /// ⌘↩ / Ctrl+Enter: "new line below" in code, "submit" in text fields.
        Submit,
    ]
);

/// Where an open file lives in a Git repository.
#[derive(Clone, Debug, PartialEq)]
pub struct GitFile {
    pub root: std::path::PathBuf,
    pub rel: String,
    /// The repository's `user.name`, shown as "You" in blame.
    pub user_name: Option<String>,
    /// HEAD's commit when the file's diff base was read: blame is read once
    /// per file and HEAD.
    pub head: Option<String>,
}

/// A whole file's blame, read for one version of its text; a row of a
/// later version is followed back to it through the document's line edits.
struct Blame {
    git_file: GitFile,
    doc: u64,
    version: u64,
    text: ropey::Rope,
    lines: git::FileBlame,
}

impl Blame {
    /// The commit row `row` of the text as it is now came from: a line
    /// edited since, unless its text is the same again, isn't committed.
    /// Some(None): nothing to show; None: the edits since aren't kept (the
    /// file is blamed again).
    fn line(&self, row: usize, doc: &Document) -> Option<Option<BlameLine>> {
        let edits: Vec<crate::document::LineEdit> = doc.line_edits_since(self.version)?.copied().collect();
        let (mut old, mut edited) = (row, false);
        for edit in edits.iter().rev() {
            if old < edit.row {
                continue;
            }
            if old >= edit.row + edit.new_rows {
                old = old - edit.new_rows + edit.old_rows;
                continue;
            }
            // Among the lines an edit changed: the one as far from their
            // start (a line break added at the end), or from their end.
            edited = true;
            let (from_start, from_end) = (old - edit.row, edit.row + edit.new_rows - 1 - old);
            if from_start < edit.old_rows {
                old = edit.row + from_start;
            } else if from_end < edit.old_rows {
                old = edit.row + edit.old_rows - 1 - from_end;
            } else {
                return Some(Some(BlameLine::uncommitted()));
            }
        }
        // The same text, line break or not (a last line that got one).
        fn text(line: ropey::RopeSlice<'_>) -> ropey::RopeSlice<'_> {
            match line.len_chars() {
                n if n > 0 && line.char(n - 1) == '\n' => line.slice(..n - 1),
                _ => line,
            }
        }
        if edited && (old >= self.text.len_lines() || text(doc.rope().line(row)) != text(self.text.line(old))) {
            return Some(Some(BlameLine::uncommitted()));
        }
        Some(self.lines.line(old).cloned())
    }
}

/// A Git operation started from the editor (staging a change).
pub struct EditorGitEvent(pub crate::git_panel::GitOp);

impl EventEmitter<EditorGitEvent> for Editor {}

/// App-wide toggle for inline blame.
pub struct InlineBlame(pub bool);

impl gpui::Global for InlineBlame {}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum EditorMode {
    /// A full code editor with gutter, linting and scrollbar.
    Full,
    /// A one-line text field, used by search inputs.
    SingleLine,
    /// A plain multi-line text field without code chrome (commit messages).
    MultiLine,
}

pub enum EditorEvent {
    Edited,
}

impl EventEmitter<EditorEvent> for Editor {}

/// The caret jumped elsewhere in the file by something the editor shows
/// (a sticky line, a breadcrumb, a problem), leaving `from`: the workspace
/// keeps it for Back.
pub struct EditorJumped {
    pub from: usize,
}

impl EventEmitter<EditorJumped> for Editor {}

/// A right-click in the code editor, at this window position. Separate from
/// [`EditorEvent`] because many views treat any `EditorEvent` as an edit.
pub struct EditorContextMenu(pub Point<Pixels>);

impl EventEmitter<EditorContextMenu> for Editor {}

/// The Markdown preview toggle was clicked: the workspace opens or closes
/// the document's preview (`ToggleMarkdownPreview` reaches it directly).
pub struct EditorPreviewToggle;

impl EventEmitter<EditorPreviewToggle> for Editor {}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DragMode {
    Char,
    Word,
    Line,
}

struct Drag {
    mode: DragMode,
    /// The unit (char/word/line range) where the drag started.
    origin: Range<usize>,
    /// With Alt: the row and display column it started at. Moving the
    /// pointer then selects a box (a selection per line) instead.
    column_from: Option<(usize, usize)>,
}

/// Geometry from the last frame, used for hit-testing and IME positioning.
#[derive(Clone, Default)]
struct LayoutSnapshot {
    bounds: Bounds<Pixels>,
    text_left: Pixels,
    line_height: Pixels,
    char_width: Pixels,
    gutter_width: Pixels,
    rows_per_page: usize,
    /// Text width available to soft-wrapped rows.
    wrap_width: Pixels,
}

/// The run targets, SQL statements and test results `Editor::shown_run_rows`
/// was made from, and its rows.
type RunRows = (
    Option<(Arc<Vec<crate::run::RunTarget>>, Arc<Vec<(usize, usize)>>, Arc<crate::test_run::Statuses>)>,
    Arc<Vec<(usize, Option<crate::test_run::TestStatus>)>>,
);

/// How an editor looks in Zen mode (`Editor::set_zen`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ZenLook {
    /// Line numbers stay (`zen_line_numbers`).
    pub line_numbers: bool,
}

pub struct Editor {
    pub doc: Entity<Document>,
    mode: EditorMode,
    placeholder: SharedString,
    /// A password field: shows a bullet per character and copies nothing.
    masked: bool,
    search_matches: SearchMatches,
    active_match: Option<usize>,
    /// Selections before each ExtendSelection, for ShrinkSelection.
    expand_stack: Vec<Vec<Selection>>,
    expanding: bool,
    /// The selections Add Selection for Next Occurrence made, when it
    /// started from a caret: while they're still the selections, it adds
    /// only whole words (case-sensitively, as VS Code and Zed do).
    occurrence_words: Option<Vec<Selection>>,
    /// Sorted and apart (see `set_selections`), so a frame finds the ones on
    /// screen by binary search.
    selections: Vec<Selection>,
    /// Changes whenever `selections` do, for what's drawn from all of them.
    selections_generation: u64,
    /// `selected_chars` for (document, version, selections generation).
    selected_chars: std::cell::Cell<Option<((u64, u64, u64), usize)>>,
    /// Index of the most recently added selection.
    primary: usize,
    goal_x: Option<Pixels>,
    focus_handle: FocusHandle,
    scroll: Point<Pixels>,
    max_line_width: Pixels,
    autoscroll: bool,
    center_on_next_frame: bool,
    /// A buffer line to put at the top on the next frame (a restored tab's view).
    scroll_to_line: Option<usize>,
    /// After a reload: the line that was at the top of the view (its number
    /// then) and where its text is now, for `sync_wrap` to keep it there.
    reloaded_top: Option<(usize, usize)>,
    /// Like autoscroll, but centers the cursor when it is off screen.
    reveal_primary: bool,
    /// Vim mode's state while the `vim_mode` setting is on.
    vim: Option<vim::Vim>,
    layout: Option<LayoutSnapshot>,
    drag: Option<Drag>,
    scrollbar_drag: Option<Pixels>,
    /// The pointer is over the scrollbar (it shows while it is).
    scrollbar_hovered: bool,
    /// The thumb fades out when the text stops scrolling; the track's markers stay.
    scrollbar_fade: crate::ui::ScrollbarFade,
    /// The same for the horizontal scrollbar (lines wider than the view).
    h_scrollbar_drag: Option<Pixels>,
    h_scrollbar_hovered: bool,
    h_scrollbar_fade: crate::ui::ScrollbarFade,
    minimap_cache: minimap::MinimapCache,
    /// The scrollbar's markers, kept until what they show changes.
    markers: markers::Markers,
    /// Block rows for what they were built from (see `blocks`).
    blocks_cache: Option<BlocksCache>,
    /// Finds the diagnostics reaching into what's on screen.
    reach: Reach,
    /// Rows with a gutter ▶, for the run targets they're from.
    run_rows: RunRows,
    /// The last results of the workspace's test runs, for the ▶'s pass / fail mark.
    test_statuses: Arc<crate::test_run::Statuses>,
    /// See `row_problems`, for a document state.
    row_problems: (Option<(u64, u64, u64)>, Arc<Vec<(usize, Option<usize>, usize)>>),
    /// Colors: the scan or request for them, whether one was made yet (the
    /// first starts at once), the open picker and the swatches drawn last
    /// frame (window bounds, the color's start) for clicks (`editor/colors.rs`).
    color_task: Option<Task<()>>,
    colors_asked: bool,
    color_picker: Option<colors::ColorPicker>,
    color_hits: Vec<(Bounds<Pixels>, usize)>,
    /// Semantic tokens: the document stamp last asked for, and the request
    /// (`editor/semantic.rs`).
    semantic_asked: Option<(u64, u64)>,
    semantic_task: Option<Task<()>>,
    /// Token requests in a row the server answered busy (`lsp::BUSY_RETRY`).
    semantic_retries: u32,
    /// The tag names being edited together (`editor/linked.rs`), valid while
    /// the document is at `linked_version`.
    linked: Option<(Range<usize>, Range<usize>)>,
    linked_version: u64,
    /// See `debug_value_rows`: (document, version, tree, values, paused row).
    debug_values: (Option<(u64, u64, u64, usize, usize)>, Arc<Vec<(usize, String)>>),
    marked_range: Option<Range<usize>>,
    /// A multi-line field's rows when last laid out: its view (sized by
    /// `content_height`) hears when they change.
    drawn_rows: usize,
    /// A multi-line field's own text size (an agent's composer follows the
    /// chat's), else the UI's.
    text_size: Option<Pixels>,
    /// Words are being dictated into it (`crate::dictation`): the marked
    /// text is them, drawn dimmed until final.
    dictating: bool,
    indent_unit: String,
    /// Display width of a tab character (and of an indent level with tabs).
    tab_size: usize,
    /// Resolved settings for this file (see `apply_settings`).
    file_settings: FileSettings,
    /// What `apply_settings` last applied (None: not yet).
    applied_settings: Option<FileSettings>,
    cursor_visible: bool,
    blink_epoch: usize,
    blink_task: Option<Task<()>>,
    /// The caret stopped blinking (`BLINK_FOR` passed, or `cursor_blink` is
    /// off), so a frame doesn't start it again; moving the caret or the
    /// keyboard leaving does.
    blink_resting: bool,
    /// Closes popovers when focus leaves (see `focus_lost`); made on the
    /// first draw, the first time there's a window.
    blur_subscription: Option<gpui::Subscription>,
    lint_task: Option<Task<()>>,
    linted_version: Option<u64>,
    external: Option<ExternalLinter>,
    external_error: Option<String>,
    external_task: Option<Task<()>>,
    /// The document's Git changes, shared with its other editors (see
    /// `DocumentDiff`); the fields below mirror it as of its last notify.
    git_diff: Option<(Entity<DocumentDiff>, gpui::Subscription)>,
    git_file: Option<GitFile>,
    /// There's a HEAD text the changes are shown against.
    has_diff_base: bool,
    hunks: Arc<Vec<Hunk>>,
    /// Per hunk: whether it's fully staged.
    hunk_staged: Arc<Vec<bool>>,
    /// Index into `hunks` of the change popover that is open (found again
    /// by its rows at HEAD whenever `hunks` change).
    open_hunk: Option<usize>,
    /// Blame shown for the caret's line: its row, the version, the commit.
    blame: Option<(usize, u64, BlameLine)>,
    blame_request: Option<(usize, u64)>,
    /// The whole file's blame, for its file and HEAD.
    file_blame: Option<Blame>,
    /// The whole-file blame being read, for which file and HEAD and
    /// document; dropping it kills git.
    blame_task: Option<((GitFile, u64), Task<()>, git::KillOnDrop)>,
    soft_wrap: bool,
    /// Line breaks for soft wrap, recomputed lazily (see `sync_wrap`).
    wrap: Option<WrapMap>,
    /// A big file's lines being measured for a new width (see `WrapJob`).
    wrap_job: Option<WrapJob>,
    /// Language server state: completion, hover, signature help.
    lsp: lsp::EditorLsp,
    /// Ghost text from Copilot (see `prediction.rs`).
    prediction: prediction::Predictions,
    /// A parse finishing in the background (see `schedule_parse`).
    parse_task: Option<Task<()>>,
    /// The file being read again in the background (`reload_if_changed`),
    /// and whether to read it once more after (asked again meanwhile).
    reload_task: Option<Task<()>>,
    reload_again: bool,
    /// The carets' bracket pairs, for a tree version and caret offsets.
    bracket_cache: Option<((u64, Vec<usize>), Arc<Vec<Range<usize>>>)>,
    /// Highlights of what was on screen: for a tree version, language and ranges.
    highlight_cache: Option<((u64, crate::syntax::Language, Vec<Range<usize>>, u64), Arc<Vec<(Range<usize>, crate::syntax::Highlight)>>)>,
    /// Fold regions for a (version, tab size, language).
    fold_regions: derived::Derived<(u64, usize, crate::syntax::Language), Vec<crate::fold::FoldRegion>>,
    /// `⋯` placeholders on screen last frame, for clicks: (bounds, fold start).
    fold_pills: Vec<(Bounds<Pixels>, usize)>,
    /// This editor's folds: another editor of the file folds apart.
    folds: crate::fold::Folds,
    /// The tab stops of a snippet being filled in here (they follow edits).
    snippet: Option<crate::snippets::SnippetStops>,
    /// Closing characters typing put in (they follow edits): typing that
    /// character there steps over it, others are typed as they are.
    autoclosed: Vec<Autoclosed>,
    /// File Structure's symbols for a document version (breadcrumbs, sticky scroll).
    outline: derived::Derived<(u64, crate::syntax::Language), Vec<crate::syntax::Symbol>>,
    /// Markdown: a preview of the document is open (the workspace says so),
    /// which the preview toggle shows.
    previewed: bool,
    /// Pinned lines of sticky scroll, as last painted: bounds and where to go.
    sticky_rows: Vec<(Bounds<Pixels>, usize)>,
    /// `breadcrumbs` for an outline and caret.
    breadcrumbs: Option<(Arc<Vec<crate::syntax::Symbol>>, usize, Vec<Crumb>)>,
    /// The outline's rows for an outline and version (see `outline_rows`).
    sticky_spans: (Option<(Arc<Vec<crate::syntax::Symbol>>, u64)>, Arc<Vec<(usize, usize, usize)>>),
    /// The pointer is over the gutter, so fold arrows show.
    gutter_hovered: bool,
    /// Zen mode's look, from the workspace (`Workspace::zen`): while it's
    /// set, no minimap, and no line numbers unless it keeps them.
    zen: Option<ZenLook>,
    /// Runnable targets for a version and path (gutter ▶).
    run_targets: derived::Derived<(u64, Option<std::path::PathBuf>, crate::syntax::Language), Vec<crate::run::RunTarget>>,
    /// The workspace runs this SQL file's statements, split by these rules
    /// (see `set_sql_runs`).
    sql_runs: Option<crate::database::script::Dialect>,
    /// Each SQL statement's first row and offset, for a version (gutter ▶).
    sql_statements: derived::Derived<(u64, crate::database::script::Dialect), Vec<(usize, usize)>>,
    /// Merge conflicts for a version.
    conflicts: derived::Derived<u64, Vec<crate::conflict::Conflict>>,
    /// Accept labels on screen last frame: (bounds, conflict start row, choice).
    conflict_hits: Vec<(Bounds<Pixels>, usize, crate::conflict::Resolution)>,
    /// Code lens titles on screen last frame, to click.
    lens_hits: Vec<(Bounds<Pixels>, crate::document::CodeLens)>,
    /// A restored tab whose file isn't read yet (`load` reads it).
    unloaded: Option<Unloaded>,
    /// Its file is being read in the background (`load_job`).
    loading: bool,
    /// Showing only some lines of the document (see `excerpt.rs`).
    excerpt: Option<excerpt::Excerpt>,
    /// The document's id and version as this editor last saw them (its own
    /// edits included): another editor's edits move its carets from there.
    seen: (u64, u64),
    _doc_observer: gpui::Subscription,
    /// A split of a restored tab not read yet: that tab reads the file.
    waiting: bool,
    /// A waiting split's own caret and top line from the session, set once
    /// its text is there.
    waiting_view: Option<(usize, Option<usize>)>,
}

impl Editor {
    pub fn new(doc: Document, cx: &mut Context<Self>) -> Self {
        Self::with_document(cx.new(|_| doc), cx)
    }

    /// An editor for a document entity, maybe one other editors show too.
    pub fn with_document(doc: Entity<Document>, cx: &mut Context<Self>) -> Self {
        let mut this = Self::blank_in(doc, cx);
        this.apply_settings(cx);
        this.detect_external_linter(cx);
        this.schedule_lint(Duration::ZERO, cx);
        this.run_external_linter(cx);
        this.schedule_parse(cx);
        this
    }

    /// The editor's state for `doc`, before anything reads settings or
    /// starts work on the text.
    fn blank(doc: Document, cx: &mut Context<Self>) -> Self {
        Self::blank_in(cx.new(|_| doc), cx)
    }

    fn blank_in(doc: Entity<Document>, cx: &mut Context<Self>) -> Self {
        let (file_settings, seen) = {
            let d = doc.read(cx);
            (Settings::get(cx).for_file(d.language, d.path.as_deref()), (d.id(), d.version()))
        };
        let doc_observer = cx.observe(&doc, |editor, _, cx| editor.document_changed(cx));
        Self {
            doc,
            seen,
            _doc_observer: doc_observer,
            waiting: false,
            waiting_view: None,
            mode: EditorMode::Full,
            placeholder: SharedString::default(),
            masked: false,
            search_matches: SearchMatches::default(),
            active_match: None,
            expand_stack: Vec::new(),
            expanding: false,
            occurrence_words: None,
            selections: vec![Selection::cursor(0)],
            selections_generation: 0,
            selected_chars: Default::default(),
            primary: 0,
            goal_x: None,
            focus_handle: cx.focus_handle(),
            scroll: Point::default(),
            max_line_width: px(0.),
            autoscroll: false,
            center_on_next_frame: false,
            scroll_to_line: None,
            reloaded_top: None,
            reveal_primary: false,
            vim: None,
            layout: None,
            drag: None,
            scrollbar_drag: None,
            scrollbar_hovered: false,
            scrollbar_fade: Default::default(),
            h_scrollbar_drag: None,
            h_scrollbar_hovered: false,
            h_scrollbar_fade: Default::default(),
            minimap_cache: Default::default(),
            markers: Default::default(),
            blocks_cache: None,
            reach: Reach::default(),
            run_rows: (None, Arc::default()),
            test_statuses: Arc::default(),
            row_problems: (None, Arc::default()),
            debug_values: (None, Arc::default()),
            linked: None,
            linked_version: 0,
            color_task: None,
            colors_asked: false,
            color_picker: None,
            color_hits: Vec::new(),
            semantic_asked: None,
            semantic_task: None,
            semantic_retries: 0,
            marked_range: None,
            drawn_rows: 1,
            text_size: None,
            dictating: false,
            indent_unit: String::new(),
            tab_size: file_settings.tab_size,
            file_settings,
            applied_settings: None,
            cursor_visible: true,
            blink_epoch: 0,
            blink_task: None,
            blink_resting: false,
            blur_subscription: None,
            lint_task: None,
            linted_version: None,
            external: None,
            external_error: None,
            external_task: None,
            git_diff: None,
            git_file: None,
            has_diff_base: false,
            hunks: Arc::new(Vec::new()),
            hunk_staged: Arc::new(Vec::new()),
            open_hunk: None,
            blame: None,
            blame_request: None,
            file_blame: None,
            blame_task: None,
            soft_wrap: false,
            wrap: None,
            wrap_job: None,
            lsp: lsp::EditorLsp::default(),
            prediction: Default::default(),
            highlight_cache: None,
            parse_task: None,
            reload_task: None,
            reload_again: false,
            bracket_cache: None,
            fold_regions: derived::Derived::new(),
            fold_pills: Vec::new(),
            folds: Default::default(),
            snippet: None,
            autoclosed: Vec::new(),
            outline: derived::Derived::new(),
            previewed: false,
            sticky_rows: Vec::new(),
            breadcrumbs: None,
            sticky_spans: (None, Arc::default()),
            gutter_hovered: false,
            zen: None,
            run_targets: derived::Derived::new(),
            sql_runs: None,
            sql_statements: derived::Derived::new(),
            conflicts: derived::Derived::new(),
            conflict_hits: Vec::new(),
            lens_hits: Vec::new(),
            unloaded: None,
            loading: false,
            excerpt: None,
        }
    }

    /// A second editor for the same document (a split): it starts where
    /// this one is, then has carets and scrolling of its own.
    pub fn view_of(other: &Entity<Editor>, cx: &mut Context<Self>) -> Self {
        let (doc, selections, scroll, top_line, folds) = {
            let other = other.read(cx);
            (other.doc.clone(), other.selections.clone(), other.scroll, other.top_line(cx), other.folds.clone())
        };
        let waiting = doc.read(cx).is_stand_in();
        let mut this = Self::blank_in(doc, cx);
        this.waiting = waiting;
        this.apply_settings(cx);
        this.detect_external_linter(cx);
        this.selections = selections;
        this.selections_generation += 1;
        // It starts at the other view's top line: the other's scroll counts
        // its display rows, block rows (code lenses) included, which this
        // one has no map of before its first frame.
        this.scroll.x = scroll.x;
        this.scroll_to_line = top_line;
        // It starts folded like the view it splits from, then folds apart.
        this.folds = folds;
        this
    }

    /// Whether `other` shows the same document.
    pub fn shares_document(&self, other: &Editor) -> bool {
        self.doc == other.doc
    }

    /// Changes the text (or replaces it). This editor places its own carets,
    /// so its change isn't replayed onto them when the document notifies.
    fn change_doc<R>(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Document) -> R) -> R {
        if let Some(excerpt) = self.excerpt.as_mut() {
            excerpt.growing = true;
        }
        let result = f(&mut self.doc.as_mut(cx));
        let doc = self.doc.read(cx);
        if doc.id() == self.seen.0 {
            self.follow_edits(self.seen.1, cx);
        }
        let doc = self.doc.read(cx);
        self.seen = (doc.id(), doc.version());
        result
    }

    /// Moves what this editor keeps in the text (folds, a snippet's stops,
    /// closing characters it typed) across the document's edits since `version`.
    fn follow_edits(&mut self, version: u64, cx: &App) {
        self.follow_excerpt(version, cx);
        let doc = self.doc.read(cx);
        self.folds.follow(doc, version);
        if !self.autoclosed.is_empty() {
            let patches: Option<Vec<&crate::document::Patch>> = doc.patches_since(version).map(Iterator::collect);
            let map = |offset: usize| patches.iter().flatten().fold(offset, |offset, patch| patch.map(offset));
            // The closing character's end moves past text typed before it; one
            // the edits replaced or removed isn't there any more.
            self.autoclosed.retain_mut(|a| {
                (a.start, a.end) = (map(a.start), map(a.end));
                patches.is_some() && a.end > a.start && doc.char_before(a.end) == Some(a.close)
            });
        }
        if let Some(snippet) = &mut self.snippet {
            let kept = doc.patches_since(version).is_some_and(|mut patches| patches.all(|patch| snippet.shift(patch)));
            if !kept {
                self.snippet = None;
            }
        }
    }

    /// The document changed: another editor of it edited (carets here move
    /// with its edits), or it was replaced as a whole (an unloaded tab of it
    /// read its file), or something it holds (diagnostics) did.
    fn document_changed(&mut self, cx: &mut Context<Self>) {
        let (id, version) = {
            let doc = self.doc.read(cx);
            (doc.id(), doc.version())
        };
        if (id, version) == self.seen {
            cx.notify();
            return;
        }
        if id != self.seen.0 {
            // Fresh state around the new text, outside this observer's callback.
            self.seen = (id, version);
            let this = cx.weak_entity();
            cx.defer(move |cx| {
                this.update(cx, |editor, cx| {
                    let (focus_handle, waited, view) = (editor.focus_handle.clone(), editor.waiting, editor.waiting_view.take());
                    let git_diff = editor.git_diff.take();
                    *editor = Self::with_document(editor.doc.clone(), cx);
                    editor.focus_handle = focus_handle;
                    if let Some((diff, _)) = git_diff {
                        editor.set_git_diff(diff, cx);
                    }
                    // A split of a restored tab: its text is here now too.
                    if waited {
                        if let Some((cursor, top_line)) = view {
                            editor.restore_view(cursor, top_line, cx);
                        }
                        cx.emit(unloaded::EditorLoaded { error: None });
                    }
                    cx.notify();
                })
                .ok();
            });
            return;
        }
        let selections = self.moved_since(self.seen.1, &self.selections, cx);
        self.selections = self.clamp_selections(selections, cx);
        self.selections_generation += 1;
        self.follow_edits(self.seen.1, cx);
        self.seen = (id, version);
        cx.notify();
    }

    /// `selections` moved through the document's edits since `version`
    /// (left as they are when those aren't kept any more).
    fn moved_since(&self, version: u64, selections: &[Selection], cx: &App) -> Vec<Selection> {
        let Some(patches) = self.doc.read(cx).patches_since(version) else { return selections.to_vec() };
        let patches: Vec<&crate::document::Patch> = patches.collect();
        let map = |offset: usize| patches.iter().fold(offset, |offset, patch| patch.map(offset));
        selections.iter().map(|s| Selection { anchor: map(s.anchor), head: map(s.head) }).collect()
    }

    /// Finishes in the background a parse that ran out of time on the UI
    /// thread (a big file opening, an edit in one). One at a time: a parse
    /// that ends behind the edits made meanwhile starts the next.
    pub(super) fn schedule_parse(&mut self, cx: &mut Context<Self>) {
        if self.parse_task.is_some() {
            return;
        }
        let Some((version, job)) = self.doc.read(cx).parse_job() else { return };
        self.parse_task = Some(cx.spawn(async move |this, cx| {
            let syntax = cx.background_executor().spawn(async move { job() }).await;
            this.update(cx, |editor, cx| {
                // This task is running; let it finish instead of dropping it.
                if let Some(task) = editor.parse_task.take() {
                    task.detach();
                }
                if editor.doc.as_mut(cx).finish_parse(version, syntax) {
                    editor.schedule_parse(cx);
                }
                cx.notify();
            })
            .ok();
        }));
    }

    pub fn single_line(placeholder: impl Into<SharedString>, cx: &mut Context<Self>) -> Self {
        let mut this = Self::new(Document::empty(), cx);
        this.mode = EditorMode::SingleLine;
        this.soft_wrap = false;
        this.placeholder = placeholder.into();
        this
    }

    /// What an empty field shows.
    pub fn set_placeholder(&mut self, placeholder: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.placeholder = placeholder.into();
        cx.notify();
    }

    /// Shows a bullet per character and copies nothing (a password field).
    pub fn set_masked(&mut self, masked: bool, cx: &mut Context<Self>) {
        self.masked = masked;
        cx.notify();
    }

    /// A one-line password field (`masked`).
    pub fn password(placeholder: impl Into<SharedString>, cx: &mut Context<Self>) -> Self {
        let mut this = Self::single_line(placeholder, cx);
        this.masked = true;
        this
    }

    pub fn multi_line(placeholder: impl Into<SharedString>, cx: &mut Context<Self>) -> Self {
        let mut this = Self::single_line(placeholder, cx);
        this.mode = EditorMode::MultiLine;
        this.soft_wrap = true;
        this
    }

    pub fn is_single_line(&self) -> bool {
        self.mode == EditorMode::SingleLine
    }

    /// Text fields (single- or multi-line) have no gutter, linting or scrollbar.
    fn is_chromeless(&self) -> bool {
        self.mode != EditorMode::Full
    }

    /// Zen mode's look while it's on, None for the usual one.
    pub fn set_zen(&mut self, zen: Option<ZenLook>, cx: &mut Context<Self>) {
        if self.zen != zen {
            self.zen = zen;
            cx.notify();
        }
    }

    /// Whether the gutter shows line numbers: not in Zen mode, unless it keeps them.
    fn shows_line_numbers(&self) -> bool {
        self.zen.is_none_or(|zen| zen.line_numbers)
    }

    fn submit(&mut self, _: &Submit, window: &mut Window, cx: &mut Context<Self>) {
        // In SQL files it runs the statement (the workspace hears it).
        if self.is_chromeless() || self.doc.read(cx).path.as_deref().is_some_and(crate::database::is_sql_path) {
            cx.propagate();
        } else {
            self.newline_below(&NewlineBelow, window, cx);
        }
    }

    pub fn text(&self, cx: &App) -> String {
        self.doc.read(cx).rope().to_string()
    }

    /// An input method (or a dead key) is composing text it hasn't committed.
    pub fn composing(&self) -> bool {
        self.marked_range.is_some()
    }

    /// Replaces the whole text (as one undoable edit) and selects it.
    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        let text = if self.is_single_line() { text.replace('\n', " ") } else { text.to_string() };
        let before = self.selections.clone();
        let len = self.doc.read(cx).len();
        self.change_doc(cx, |doc| doc.edit(vec![(0..len, text)], &before, EditKind::Other));
        let len = self.doc.read(cx).len();
        self.set_selections(vec![Selection { anchor: 0, head: len }], 0, cx);
        self.after_edit(cx);
    }

    pub fn select_all_text(&mut self, cx: &mut Context<Self>) {
        let len = self.doc.read(cx).len();
        self.set_selections(vec![Selection { anchor: 0, head: len }], 0, cx);
    }

    /// Selects a range and scrolls it to the middle of the view if needed.
    pub fn select_range(&mut self, range: Range<usize>, cx: &mut Context<Self>) {
        let (s, e) = (self.doc.read(cx).clip(range.start), self.doc.read(cx).clip(range.end));
        self.set_selections(vec![Selection { anchor: s, head: e }], 0, cx);
        self.reveal_primary = true;
    }

    pub fn set_search_highlights(&mut self, matches: SearchMatches, active: Option<usize>, cx: &mut Context<Self>) {
        self.search_matches = matches;
        self.active_match = active;
        cx.notify();
    }

    /// Replaces many ranges in one undoable step (used by Replace All).
    pub fn replace_ranges(&mut self, edits: Vec<(Range<usize>, String)>, cx: &mut Context<Self>) {
        if !edits.is_empty() {
            self.edit_and_remap(edits, EditKind::Other, cx);
        }
    }

    /// The project's ESLint, which runs its JavaScript config: only in a
    /// trusted project, and not while ESLint's language server checks the
    /// file (as you type, `eslint_server_opened`).
    pub fn detect_external_linter(&mut self, cx: &App) {
        self.external = match (&self.doc.read(cx).path, self.doc.read(cx).language) {
            (Some(path), _) if !crate::trust::is_trusted(path) => None,
            _ if self.eslint_server_runs(cx) => None,
            (
                Some(path),
                crate::syntax::Language::JavaScript | crate::syntax::Language::TypeScript | crate::syntax::Language::Tsx,
            ) => lint::external::find_for(path),
            _ => None,
        };
        self.external_error = None;
    }

    /// Whether ESLint's language server has the file.
    pub fn eslint_server_runs(&self, cx: &App) -> bool {
        self.lsp_servers(cx).iter().any(|s| s.id == crate::lsp::servers::ESLINT.id)
    }

    /// A server has the file now: once it's ESLint's, the command-line
    /// ESLint (on open and save) stops and what it found goes; the server's
    /// problems take their place.
    pub(crate) fn eslint_server_opened(&mut self, cx: &mut Context<Self>) {
        if self.external.is_none() || !self.eslint_server_runs(cx) {
            return;
        }
        self.external = None;
        self.external_error = None;
        self.external_task = None;
        self.doc.as_mut(cx).set_external_diagnostics(Vec::new());
        cx.notify();
    }

    /// Name of the project linter in use and its last error, if any.
    pub fn external_linter_status(&self) -> Option<(&'static str, Option<&str>)> {
        self.external
            .as_ref()
            .map(|l| (l.name, self.external_error.as_deref()))
    }

    fn run_external_linter(&mut self, cx: &mut Context<Self>) {
        let (Some(linter), Some(path)) = (self.external.clone(), self.doc.read(cx).path.clone()) else {
            return;
        };
        let rope = self.doc.read(cx).rope().clone();
        let version = self.doc.read(cx).version();
        self.external_task = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { linter.run(&path, &rope) })
                .await;
            this.update(cx, |editor, cx| {
                let was_ok = editor.external_error.is_none();
                match result {
                    Ok(diagnostics) => {
                        editor.external_error = None;
                        if editor.doc.read(cx).version() == version {
                            editor.doc.as_mut(cx).set_external_diagnostics(diagnostics);
                        }
                    }
                    Err(err) => {
                        editor.external_error = Some(err);
                        editor.doc.as_mut(cx).set_external_diagnostics(Vec::new());
                    }
                }
                // Built-in rules fill in whenever the external linter isn't working.
                if was_ok != editor.external_error.is_none() {
                    editor.linted_version = None;
                    editor.schedule_lint(Duration::ZERO, cx);
                }
                cx.notify();
            })
            .ok();
        }));
    }

    pub fn selections(&self) -> &[Selection] {
        &self.selections
    }

    /// Changes whenever the selections do.
    pub fn selections_generation(&self) -> u64 {
        self.selections_generation
    }

    /// The selections touching bytes `range` (an end on either of its ends
    /// too), by binary search: they're sorted and apart, and there can be
    /// thousands.
    fn selections_touching(&self, range: std::ops::RangeInclusive<usize>) -> &[Selection] {
        let first = self.selections.partition_point(|s| s.range().end < *range.start());
        let len = self.selections[first..].partition_point(|s| s.range().start <= *range.end());
        &self.selections[first..first + len]
    }

    pub fn primary_selection(&self) -> Selection {
        self.selections[self.primary]
    }

    /// 1-based (line, column) of the primary cursor, column in characters.
    pub fn cursor_position(&self, cx: &App) -> (usize, usize) {
        let head = self.primary_selection().head;
        let row = self.doc.read(cx).row_of(head);
        let start = self.doc.read(cx).line_start(row);
        let col = self.doc.read(cx).slice(start..head).chars().count();
        (row + 1, col + 1)
    }

    /// Characters selected, over all selections. Kept until the text or the
    /// selections change: the status bar asks at every frame, and there can
    /// be thousands of selections.
    pub fn selected_chars(&self, cx: &App) -> usize {
        let doc = self.doc.read(cx);
        let key = (doc.id(), doc.version(), self.selections_generation);
        if let Some((k, chars)) = self.selected_chars.get()
            && k == key
        {
            return chars;
        }
        let r = doc.rope();
        let chars = self.selections.iter().map(|s| r.byte_to_char(s.range().end) - r.byte_to_char(s.range().start)).sum();
        self.selected_chars.set(Some((key, chars)));
        chars
    }

    pub fn indent_label(&self) -> String {
        if self.indent_unit == "\t" {
            "Tabs".into()
        } else {
            format!("Spaces: {}", self.indent_unit.len())
        }
    }

    /// Moves the cursor to a byte offset and scrolls it into view.
    pub fn go_to(&mut self, offset: usize, window: &mut Window, cx: &mut Context<Self>) {
        let offset = self.doc.read(cx).clip(offset);
        self.set_selections(vec![Selection::cursor(offset)], 0, cx);
        self.center_on_next_frame = true;
        window.focus(&self.focus_handle, cx);
    }

    /// `go_to` as a navigation: where the caret was can be gone back to.
    pub fn jump(&mut self, offset: usize, window: &mut Window, cx: &mut Context<Self>) {
        cx.emit(EditorJumped { from: self.primary_selection().head });
        self.go_to(offset, window, cx);
    }

    /// Shows the document's Git changes from `diff` (the same one for every
    /// editor of the document, so it's computed once).
    pub fn set_git_diff(&mut self, diff: Entity<DocumentDiff>, cx: &mut Context<Self>) {
        if self.git_diff.as_ref().is_some_and(|(d, _)| *d == diff) {
            return;
        }
        let observer = cx.observe(&diff, |editor, _, cx| editor.git_diff_changed(cx));
        self.git_diff = Some((diff, observer));
        self.git_diff_changed(cx);
    }

    fn git_diff_changed(&mut self, cx: &mut Context<Self>) {
        let Some((diff, _)) = &self.git_diff else { return };
        let diff = diff.read(cx);
        let git_file = diff.git_file().cloned();
        if self.git_file != git_file {
            self.blame = None;
            self.blame_request = None;
            self.file_blame = None;
            self.blame_task = None;
        }
        self.git_file = git_file;
        self.has_diff_base = diff.has_base();
        // The open popover's change, which a new diff may list at another
        // index (one above it went) or not at all. Its rows at HEAD stay the
        // same while the text changes around it.
        let open = self.open_hunk.and_then(|i| self.hunks.get(i)).map(|h| h.old_rows.clone());
        self.hunks = diff.hunks().clone();
        self.hunk_staged = diff.staged().clone();
        self.open_hunk = open.and_then(|old| self.hunks.iter().position(|h| h.old_rows == old));
        cx.notify();
    }

    /// Brings `hunks` up to the text as it is before acting on one: they're
    /// diffed `EDIT_DELAY` after an edit, and until then their rows are the
    /// text's before it (Rollback after a format would overwrite other lines).
    /// False when the open popover's change is gone with that.
    fn diff_now(&mut self, cx: &mut Context<Self>) -> bool {
        let Some((diff, _)) = &self.git_diff else { return true };
        let was_open = self.open_hunk.is_some();
        diff.clone().update(cx, |diff, cx| diff.diff_now(cx));
        self.git_diff_changed(cx);
        !was_open || self.open_hunk.is_some()
    }

    /// The rows of each change, for tests.
    #[cfg(test)]
    pub(crate) fn hunk_rows(&self) -> Vec<Range<usize>> {
        self.hunks.iter().map(|h| h.new_rows.clone()).collect()
    }

    /// Re-reads the file if it changed on disk and has no unsaved edits
    /// (e.g. after a checkout, pull or discard): read and compared in the
    /// background, then taken in as one edit if the text is still the same
    /// (see `Document::apply_reload`).
    pub fn reload_if_changed(&mut self, cx: &mut Context<Self>) {
        // An unloaded tab reads the file as it is when it's shown.
        if self.doc.read(cx).is_dirty() || !self.is_loaded() {
            return;
        }
        if self.reload_task.is_some() {
            self.reload_again = true;
            return;
        }
        let Some(job) = self.doc.read(cx).reload_job() else { return };
        self.reload_task = Some(cx.spawn(async move |this, cx| {
            let read = cx.background_executor().spawn(async move { job() }).await;
            this.update(cx, |editor, cx| {
                // This task is running; let it finish instead of dropping it.
                if let Some(task) = editor.reload_task.take() {
                    task.detach();
                }
                if let Ok(Some(reload)) = read {
                    let _ = editor.reload_recorded(cx, |doc, selections| Ok(doc.apply_reload(reload, selections)));
                }
                // Changed again while it was read.
                if std::mem::take(&mut editor.reload_again) {
                    editor.reload_if_changed(cx);
                }
            })
            .ok();
        }));
    }

    /// Reads the file again, dropping unsaved edits (undo brings them back):
    /// Save's "Reload" for a file changed on disk.
    pub fn revert(&mut self, cx: &mut Context<Self>) -> std::io::Result<bool> {
        self.reload_recorded(cx, |doc, selections| doc.revert(selections))
    }

    /// `reload`, keeping the text a change on disk replaced, and the new
    /// one, in Local History.
    fn reload_recorded(
        &mut self,
        cx: &mut Context<Self>,
        read: impl FnOnce(&mut Document, &[Selection]) -> std::io::Result<bool>,
    ) -> std::io::Result<bool> {
        let (before, path) = (self.doc.read(cx).rope().clone(), self.doc.read(cx).path.clone());
        let changed = self.reload(cx, read);
        if let (Ok(true), Some(path)) = (&changed, path) {
            let after = self.doc.read(cx).rope().clone();
            cx.background_executor()
                .spawn(async move {
                    use crate::local_history::{Kind, record_rope};
                    record_rope(&path, &before, Kind::BeforeReload);
                    record_rope(&path, &after, Kind::Reloaded);
                })
                .detach();
        }
        changed
    }

    /// Reads the file again as `encoding`; unsaved edits are dropped.
    pub fn reload_with_encoding(&mut self, encoding: crate::encoding::TextEncoding, cx: &mut Context<Self>) -> std::io::Result<()> {
        self.reload(cx, |doc, _| doc.reload_with_encoding(encoding).map(|()| true)).map(|_| ())
    }

    /// Replaces the text with what `read` reads (true: the text changed;
    /// it gets the carets as they are, for undo). Carets and the line at the
    /// top of the view follow the text through what changed (see
    /// `Document::apply_reload`); what's derived from the text is asked for
    /// again.
    fn reload(
        &mut self,
        cx: &mut Context<Self>,
        read: impl FnOnce(&mut Document, &[Selection]) -> std::io::Result<bool>,
    ) -> std::io::Result<bool> {
        let version = self.doc.read(cx).version();
        // Not drawn since the last reload: its top line is still to place.
        let top = self.reloaded_top.or_else(|| self.top_line(cx).map(|line| (line, self.doc.read(cx).line_start(line))));
        let before = self.selections.clone();
        if !self.change_doc(cx, |doc| read(doc, &before))? {
            return Ok(false);
        }
        let selections = self.moved_since(version, &self.selections, cx);
        let selections = self.clamp_selections(selections, cx);
        self.set_selections(selections, self.primary, cx);
        // For redo.
        self.doc.as_mut(cx).set_selections_after(&self.selections);
        if let Some((line, at)) = top {
            let at = self.moved_since(version, &[Selection::cursor(at)], cx)[0].head;
            match self.scroll_to_line.as_mut() {
                Some(pending) => *pending = self.doc.read(cx).row_of(at),
                None => self.reloaded_top = Some((line, at)),
            }
        }
        self.autoscroll = false;
        self.linted_version = None;
        self.schedule_lint(Duration::ZERO, cx);
        self.edited(cx);
        // The text is the file's again, as after a save: servers that check
        // on save (rust-analyzer's cargo check) check it again; until then
        // they send what they found in the old text where it was.
        self.lsp_did_save(cx);
        // Those in changed text went; the server's answer brings them back.
        self.schedule_inlay_hints(cx);
        self.schedule_code_lenses(cx);
        self.schedule_colors(cx);
        cx.notify();
        Ok(true)
    }

    /// Re-reads the settings and `.editorconfig` for this file: tab size,
    /// indentation, soft wrap and what saving does.
    pub fn apply_settings(&mut self, cx: &mut Context<Self>) {
        // Applied when an unloaded tab is read.
        if !self.is_loaded() {
            return;
        }
        let fs = Settings::get(cx).for_file(self.doc.read(cx).language, self.doc.read(cx).path.as_deref());
        // Settings reloads come for every editor; most files resolve the same.
        self.sync_vim(cx);
        if self.applied_settings.as_ref() == Some(&fs) {
            return;
        }
        let relint = self.file_settings.syntax_errors != fs.syntax_errors;
        if self.file_settings.cursor_blink != fs.cursor_blink {
            self.wake_caret();
        }
        self.applied_settings = Some(fs.clone());
        self.file_settings = fs.clone();
        if relint {
            self.linted_version = None;
            self.schedule_lint(Duration::ZERO, cx);
        }
        self.tab_size = fs.tab_size;
        let configured = if fs.hard_tabs { "\t".to_string() } else { " ".repeat(fs.tab_size) };
        // A file's own indentation wins over settings, but not over .editorconfig.
        self.indent_unit = if fs.indent_is_explicit { configured } else { detect_indent(self.doc.read(cx)).unwrap_or(configured) };
        if self.mode == EditorMode::Full {
            // Wrapping a huge file means measuring every line.
            self.soft_wrap = fs.soft_wrap && !self.doc.read(cx).large;
        }
        self.wrap = None;
        self.schedule_inlay_hints(cx);
        self.schedule_code_lenses(cx);
        self.schedule_colors(cx);
        self.semantic_due();
        cx.notify();
    }

    /// `trim_trailing_whitespace` and `insert_final_newline`. Lines with a
    /// caret and a caret at the very end are left alone, so auto-save never
    /// eats a space or moves the caret mid-typing.
    fn apply_save_actions(&mut self, cx: &mut Context<Self>) {
        if self.mode != EditorMode::Full {
            return;
        }
        let FileSettings { trim_trailing_whitespace, insert_final_newline, .. } = self.file_settings;
        let caret_rows: Vec<usize> = self.selections.iter().map(|s| self.doc.read(cx).row_of(s.head)).collect();
        let mut edits = Vec::new();
        if trim_trailing_whitespace {
            for row in 0..self.doc.read(cx).line_count() {
                if caret_rows.contains(&row) {
                    continue;
                }
                let text = self.doc.read(cx).line_text(row);
                let kept = text.trim_end_matches([' ', '\t']).len();
                if kept < text.len() {
                    let start = self.doc.read(cx).line_start(row);
                    edits.push((start + kept..start + text.len(), String::new()));
                }
            }
        }
        let len = self.doc.read(cx).len();
        if insert_final_newline
            && len > 0
            && self.doc.read(cx).rope().byte(len - 1) != b'\n'
            && !self.selections.iter().any(|s| s.head == len)
        {
            edits.push((len..len, "\n".to_string()));
        }
        if !edits.is_empty() {
            self.edit_and_remap(edits, EditKind::Other, cx);
        }
    }

    /// Saves here and now: closing a tab or window, and runs, decide on
    /// what's saved afterwards.
    pub fn save(&mut self, cx: &mut Context<Self>) -> std::io::Result<()> {
        let job = self.save_job(cx)?;
        self.doc.as_mut(cx).saved(job.write())?;
        self.after_save(cx);
        Ok(())
    }

    /// Saves in the background (Save, auto-save): the text is taken now,
    /// written off the UI thread, and once it's written the document counts
    /// as saved, servers hear of it and linters run. The save goes on if the
    /// future (its result) is dropped, or the tab closed meanwhile.
    pub fn save_in_background(&mut self, cx: &mut Context<Self>) -> impl Future<Output = std::io::Result<()>> + use<> {
        let (done, result) = futures::channel::oneshot::channel();
        match self.save_job(cx) {
            Err(err) => drop(done.send(Err(err))),
            Ok(job) => {
                let write = cx.background_executor().spawn(async move { job.write() });
                let doc = self.doc.downgrade();
                cx.spawn(async move |this, cx| {
                    let written = write.await;
                    // The document takes it in even with this tab gone (a split
                    // or the document store may still show it).
                    let saved = doc.update(cx, |doc, cx| {
                        let saved = doc.saved(written);
                        cx.notify();
                        saved
                    });
                    let saved = saved.unwrap_or(Ok(()));
                    if saved.is_ok() {
                        this.update(cx, |editor, cx| editor.after_save(cx)).ok();
                    }
                    drop(done.send(saved));
                })
                .detach();
            }
        }
        async move { result.await.unwrap_or_else(|_| Err(std::io::Error::other("the save was dropped"))) }
    }

    /// What a save writes, taken now (after the save actions), and the end
    /// of the undo step being typed.
    fn save_job(&mut self, cx: &mut Context<Self>) -> std::io::Result<crate::document::SaveJob> {
        // A restored tab saved before it was shown (Save All).
        self.load(cx)?;
        self.apply_save_actions(cx);
        let job = self.doc.as_mut(cx).save_job()?;
        self.doc.as_mut(cx).finalize_transaction();
        Ok(job)
    }

    /// The file has the text now: servers hear of it, linters that read
    /// the file run.
    fn after_save(&mut self, cx: &mut Context<Self>) {
        self.lsp_did_save(cx);
        self.schedule_lint(Duration::ZERO, cx);
        self.run_external_linter(cx);
        cx.notify();
    }

    /// Extensions changed: the file may have a language now, or a grammar
    /// for it. True when it was parsed again.
    pub fn refresh_language(&mut self, cx: &mut Context<Self>) -> bool {
        self.detect_language(true, cx)
    }

    /// Settings changed (`file_types`): the file may have another language.
    /// True when it does now.
    pub fn redetect_language(&mut self, cx: &mut Context<Self>) -> bool {
        self.detect_language(false, cx)
    }

    /// Picked with Select Language: the file keeps it until it gets another
    /// path.
    pub fn choose_language(&mut self, language: crate::syntax::Language, cx: &mut Context<Self>) {
        self.doc.as_mut(cx).language_chosen = true;
        if language != self.doc.read(cx).language {
            self.use_language(language, cx);
        }
    }

    /// `reparse_extension`: parse a file in an extension's language again
    /// even when its language is the same (its grammar may be new).
    fn detect_language(&mut self, reparse_extension: bool, cx: &mut Context<Self>) -> bool {
        let Some(path) = self.doc.read(cx).path.clone().filter(|_| self.is_loaded()) else { return false };
        let doc = self.doc.read(cx);
        let language = if doc.language_chosen { doc.language } else { crate::syntax::Language::from_path(&path) };
        if language == doc.language && !(reparse_extension && language.extension().is_some()) {
            return false;
        }
        self.use_language(language, cx);
        true
    }

    fn use_language(&mut self, language: crate::syntax::Language, cx: &mut Context<Self>) {
        if language != self.doc.read(cx).language {
            // The old language's servers let the file go (`servers_follow_language`).
            self.doc.as_mut(cx).clear_all_server_diagnostics();
        }
        self.doc.as_mut(cx).set_language(language);
        self.highlight_cache = None;
        self.apply_settings(cx);
        self.linted_version = None;
        self.schedule_lint(Duration::ZERO, cx);
        cx.notify();
    }

    /// The project's trust changed: ESLint may run now, or must stop.
    pub fn trust_changed(&mut self, cx: &mut Context<Self>) {
        if !self.is_loaded() {
            return;
        }
        self.detect_external_linter(cx);
        self.linted_version = None;
        self.schedule_lint(Duration::ZERO, cx);
    }

    pub fn set_path(&mut self, path: std::path::PathBuf, cx: &mut Context<Self>) {
        // The language and settings come with the text.
        if !self.is_loaded() {
            self.doc.as_mut(cx).path = Some(path);
            return;
        }
        self.doc.as_mut(cx).set_path(path);
        self.apply_settings(cx);
        self.detect_external_linter(cx);
        self.linted_version = None;
        self.schedule_lint(Duration::ZERO, cx);
    }

    // ---- Selection management ----------------------------------------------

    fn set_selections(&mut self, mut selections: Vec<Selection>, primary: usize, cx: &mut Context<Self>) {
        self.hold_in_excerpt(&mut selections, cx);
        let primary_sel = selections[primary.min(selections.len() - 1)];
        selections.sort_by_key(|s| s.range().start);
        // Merge overlapping selections.
        let mut merged: Vec<Selection> = Vec::with_capacity(selections.len());
        for sel in selections {
            if let Some(last) = merged.last_mut() {
                let lr = last.range();
                let sr = sel.range();
                if sr.start < lr.end || (sr.start == lr.end && (sel.is_empty() && last.is_empty())) {
                    let start = lr.start.min(sr.start);
                    let end = lr.end.max(sr.end);
                    *last = if last.reversed() {
                        Selection { anchor: end, head: start }
                    } else {
                        Selection { anchor: start, head: end }
                    };
                    continue;
                }
            }
            merged.push(sel);
        }
        self.primary = merged
            .iter()
            .position(|s| s.range().start <= primary_sel.range().start && primary_sel.range().end <= s.range().end)
            .unwrap_or(merged.len() - 1);
        // A pair typing closed is stepped over only while a caret is in it:
        // the first selection from its start on (they're sorted and apart).
        self.autoclosed.retain(|a| {
            let at = merged.partition_point(|s| s.range().start < a.start);
            merged.get(at).is_some_and(|s| s.is_empty() && a.holds(s.head))
        });
        self.selections = merged;
        self.selections_generation += 1;
        if !std::mem::take(&mut self.expanding) {
            self.expand_stack.clear();
        }
        self.marked_range = None;
        self.autoscroll = true;
        if self.excerpt.is_some() {
            cx.emit(ExcerptEvent::CaretMoved);
        }
        self.wake_caret();
        self.unfold_at_carets();
        self.schedule_symbol_highlights(cx);
        self.lsp_selection_changed(cx);
        self.prediction_selection_changed(cx);
        cx.notify();
    }

    fn move_selections(
        &mut self,
        extend: bool,
        cx: &mut Context<Self>,
        mut f: impl FnMut(&Self, &Selection, &App) -> usize,
    ) {
        let selections = self
            .selections
            .iter()
            .map(|s| {
                let head = f(self, s, cx);
                if extend {
                    Selection { anchor: s.anchor, head }
                } else {
                    Selection::cursor(head)
                }
            })
            .collect();
        self.goal_x = None;
        self.set_selections(selections, self.primary, cx);
    }

    // ---- Editing -----------------------------------------------------------

    /// Applies one edit per selection. The closure returns the replaced range,
    /// the new text, and where the cursor lands within the new text (`None`
    /// selects the whole inserted text).
    /// Returns where each selection's new text went, in their order
    /// (nothing when the document takes no edits).
    fn edit_selections(
        &mut self,
        kind: EditKind,
        cx: &mut Context<Self>,
        mut f: impl FnMut(&Document, &Selection) -> (Range<usize>, String, Option<usize>),
    ) -> Vec<Range<usize>> {
        if !self.takes_edits(cx) {
            return Vec::new();
        }
        let before = self.selections.clone();
        let mut edits = Vec::with_capacity(before.len());
        let mut placements = Vec::with_capacity(before.len());
        for sel in &before {
            let (range, text, cursor) = f(self.doc.read(cx), sel);
            placements.push(cursor);
            edits.push((range, text));
        }
        // Typing in a tag's name renames its pair too.
        let mirror = self.linked_edit(&edits, cx);
        let count = edits.len();
        edits.extend(mirror);
        let mut new_ranges = self.change_doc(cx, |doc| doc.edit(edits, &before, kind));
        new_ranges.truncate(count);
        self.linked_version = self.doc.read(cx).version();
        let selections = new_ranges
            .iter()
            .zip(placements)
            .map(|(r, place)| match place {
                Some(off) => Selection::cursor(r.start + off),
                None => Selection { anchor: r.start, head: r.end },
            })
            .collect();
        self.goal_x = None;
        self.set_selections(selections, self.primary, cx);
        self.after_edit(cx);
        new_ranges
    }

    /// Makes the text `text`, as one edit that changes only the lines that
    /// differ (so carets and Undo behave): a Local History Restore.
    pub fn replace_text(&mut self, text: &str, cx: &mut Context<Self>) {
        let current = self.doc.read(cx).rope().to_string();
        let edits = crate::format::line_edits(&current, text);
        if !edits.is_empty() {
            self.edit_and_remap(edits, EditKind::Other, cx);
        }
    }

    /// Applies arbitrary edits and then remaps all selections through them.
    fn edit_and_remap(
        &mut self,
        mut edits: Vec<(Range<usize>, String)>,
        kind: EditKind,
        cx: &mut Context<Self>,
    ) {
        if !self.takes_edits(cx) {
            return;
        }
        edits.sort_by_key(|e| e.0.start);
        edits.dedup_by(|a, b| a.0 == b.0);
        let map = |offset: usize, edits: &[(Range<usize>, String)]| {
            let mut delta: isize = 0;
            for (r, t) in edits {
                if r.start > offset {
                    break;
                }
                if r.is_empty() || r.end <= offset {
                    // Insertions at or before the offset, and replacements
                    // entirely before it, shift it.
                    delta += t.len() as isize - r.len() as isize;
                } else {
                    // Offset inside a replaced range: clamp into the new text.
                    let start = (r.start as isize + delta) as usize;
                    return start + t.len().min(offset - r.start);
                }
            }
            (offset as isize + delta).max(0) as usize
        };
        let before = self.selections.clone();
        let selections: Vec<Selection> = before
            .iter()
            .map(|s| Selection { anchor: map(s.anchor, &edits), head: map(s.head, &edits) })
            .collect();
        self.change_doc(cx, |doc| doc.edit(edits, &before, kind));
        self.goal_x = None;
        self.set_selections(selections, self.primary, cx);
        self.after_edit(cx);
    }

    /// Whether an edit here changes the text (see `Document::takes_edits`).
    /// The edits below that move carets as their text goes in check it
    /// first: refused, the text is unchanged and so are the carets.
    fn takes_edits(&self, cx: &App) -> bool {
        self.doc.read(cx).takes_edits()
    }

    fn after_edit(&mut self, cx: &mut Context<Self>) {
        self.doc.as_mut(cx).set_selections_after(&self.selections);
        self.schedule_inlay_hints(cx);
        self.schedule_code_lenses(cx);
        self.schedule_colors(cx);
        self.schedule_lint(Duration::from_millis(150), cx);
        self.edited(cx);
        self.prediction_edited(cx);
        cx.notify();
    }

    /// Dictated words (`crate::dictation`) in place of `range` (the words heard
    /// before them), marked as text being composed until they're `done`, the
    /// caret after them; the range they take now.
    pub fn dictate(&mut self, range: Range<usize>, text: &str, done: bool, cx: &mut Context<Self>) -> Range<usize> {
        let len = self.doc.read(cx).len();
        let range = range.start.min(len)..range.end.min(len);
        let before = self.selections.clone();
        let new = self.change_doc(cx, |doc| doc.edit(vec![(range, text.to_string())], &before, EditKind::Other));
        let new = new[0].clone();
        self.set_selections(vec![Selection::cursor(new.end)], 0, cx);
        self.marked_range = (!done && !new.is_empty()).then_some(new.clone());
        self.dictating = !done;
        self.reveal_primary = true;
        self.after_edit(cx);
        new
    }

    /// Dictate (any editor; an agent's composer takes it first, with its
    /// project's words as hints): starts or stops dictating here.
    fn dictate_into(&mut self, _: &crate::dictation::Dictate, _: &mut Window, cx: &mut Context<Self>) {
        let hints: Vec<String> = self.doc.read(cx).path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).into_iter().collect();
        let editor = cx.entity();
        cx.defer(move |cx| crate::dictation::toggle(&editor, hints, cx));
    }

    /// Dictation is over: what's marked stays as typed text.
    pub fn end_dictation(&mut self, cx: &mut Context<Self>) {
        if self.dictating {
            self.dictating = false;
            self.marked_range = None;
            cx.notify();
        }
    }

    /// Puts `text` in place of the selections, as typing it would (a prompt
    /// names files dropped on it).
    pub fn insert_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.insert(text, cx);
    }

    fn insert(&mut self, text: &str, cx: &mut Context<Self>) {
        let kind = if text.contains(char::is_whitespace) || text.len() > 1 {
            EditKind::Other
        } else {
            EditKind::Typing
        };
        let typed = text.to_string();
        let mut chars = typed.chars();
        let single = match (chars.next(), chars.next()) {
            (Some(c), None) => Some(c),
            _ => None,
        };
        // Text fields take text as typed: a closing bracket added to a search
        // would change what it finds.
        let Some(c) = single.filter(|_| !self.is_chromeless()) else {
            self.edit_selections(kind, cx, |_, sel| (sel.range(), typed.clone(), Some(typed.len())));
            self.after_typing(text, cx);
            return;
        };
        let autoclosed: HashMap<usize, Autoclosed> = self.autoclosed.iter().map(|a| (a.end, a.clone())).collect();
        // Per selection, the closing character typing it put in.
        let mut closed: Vec<Option<char>> = Vec::with_capacity(self.selections.len());
        let ranges = self.edit_selections(kind, cx, |doc, sel| {
            let (edit, close) = type_char(doc, sel, c, &autoclosed);
            closed.push(close);
            edit
        });
        for (range, close) in ranges.into_iter().zip(closed) {
            if let Some(close) = close {
                self.autoclosed.push(Autoclosed { start: range.start + c.len_utf8(), end: range.end, close });
            }
        }
        self.outdent_typed(c, kind, cx);
        self.after_typing(text, cx);
    }

    /// After typing `c`: a line it made read like the end of a block goes
    /// back out, by the language's `indents.scm` (`@end`, `@outdent`: Ruby's
    /// `end`) or its decrease-indent patterns (Python's `else:`), once, when
    /// the character completes it. In the typing's undo step.
    fn outdent_typed(&mut self, c: char, kind: EditKind, cx: &mut Context<Self>) {
        let (unit, tab_size) = (self.indent_unit.clone(), self.tab_size);
        let doc = self.doc.read(cx);
        let mut edits = Vec::new();
        for s in &self.selections {
            if !s.is_empty() || doc.char_before(s.head) != Some(c) {
                continue;
            }
            let row = doc.row_of(s.head);
            let start = doc.line_start(row);
            let line = doc.line_text(row);
            let current = leading_whitespace(&line);
            let first = start + current.len();
            if first >= s.head {
                continue;
            }
            let columns = indent_columns(&current, tab_size);
            let dedent = doc.syntax().dedent_at(doc.rope(), first, s.head);
            let target = match dedent {
                Some(Dedent::LikeRow(row)) => Some(leading_whitespace(&doc.line_text(row))),
                Some(Dedent::OneLevel) => (0..row).rev().map(|r| doc.line_text(r)).find(|t| !t.trim().is_empty()).map(|above| {
                    let above = indent_columns(&leading_whitespace(&above), tab_size);
                    indent_of_columns(above.saturating_sub(indent_columns(&unit, tab_size)), &unit, tab_size)
                }),
                None => {
                    // The line before `c` went in didn't read like that yet.
                    let at = s.head - start;
                    let before = format!("{}{}", &line[..at - c.len_utf8()], &line[at..]);
                    let rules = doc.syntax().language_at(first).editing();
                    rules.decrease.iter().find(|d| d.pattern.is_match(&line) && !d.pattern.is_match(&before)).and_then(|d| {
                        decreased_indent(doc, row, columns, &d.valid_after, tab_size)
                    })
                }
            };
            let Some(target) = target else { continue };
            // Level with an opening line goes either way; the others only out.
            let level = matches!(dedent, Some(Dedent::LikeRow(_)));
            if target != current && (level || indent_columns(&target, tab_size) < columns) {
                edits.push((start..first, target));
            }
        }
        if !edits.is_empty() {
            self.edit_and_remap(edits, kind, cx);
        }
    }

    fn schedule_lint(&mut self, delay: Duration, cx: &mut Context<Self>) {
        let language = self.doc.read(cx).language;
        if !language.is_lintable() {
            self.doc.as_mut(cx).set_builtin_diagnostics(Vec::new());
            return;
        }
        let version = self.doc.read(cx).version();
        if self.linted_version == Some(version) {
            return;
        }
        // Where the built-in lint is only syntax errors and they aren't
        // wanted, there's nothing to run.
        if lint::syntax_only(language) && !self.wants_syntax_errors(cx) {
            self.lint_task = None;
            self.doc.as_mut(cx).set_builtin_diagnostics(Vec::new());
            self.linted_version = Some(version);
            return;
        }
        // Style and correctness rules step aside for ESLint's project config,
        // and for a TypeScript server, which reports the same mistakes (Zed
        // shows only the server's).
        let server_checks = matches!(language, crate::syntax::Language::JavaScript | crate::syntax::Language::TypeScript | crate::syntax::Language::Tsx)
            && (self.lsp.active || !self.lsp_servers(cx).is_empty());
        let syntax_only = (self.external.is_some() && self.external_error.is_none()) || server_checks;
        let path = self.doc.read(cx).path.clone();
        self.lint_task = Some(cx.spawn(async move |this, cx| {
            if !delay.is_zero() {
                cx.background_executor().timer(delay).await;
            }
            // The text as it is after the pause, with its syntax tree (the
            // document's: parsed already, it's no work to read).
            let Ok((version, rope, tree)) = this.update(cx, |editor, cx| {
                let doc = editor.doc.read(cx);
                (doc.version(), doc.rope().clone(), lint::syntax_only(language).then(|| doc.tree_job()))
            }) else {
                return;
            };
            let diagnostics = cx
                .background_executor()
                .spawn(async move {
                    match tree {
                        Some(tree) => tree().map_or_else(Vec::new, |tree| lint::syntax_errors(&tree, &rope)),
                        None => lint::lint(language, &rope.to_string(), path.as_deref(), syntax_only),
                    }
                })
                .await;
            this.update(cx, |editor, cx| {
                if editor.doc.read(cx).version() == version {
                    let mut diagnostics = diagnostics;
                    if !editor.wants_syntax_errors(cx) {
                        diagnostics.retain(|d| d.rule != "syntax");
                    }
                    editor.doc.as_mut(cx).set_builtin_diagnostics(diagnostics);
                    editor.linted_version = Some(version);
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    /// Whether the built-in lint reports syntax errors: not where a
    /// language server does (asked of the document's servers, not this
    /// editor: a split showing the file never gets the diagnostics itself),
    /// nor with `syntax_errors: false` (extension languages' default).
    fn wants_syntax_errors(&self, cx: &App) -> bool {
        !self.lsp.active && self.lsp_servers(cx).is_empty() && self.file_settings.syntax_errors
    }

    /// The caret is on and blinks again from the start: the next frame drawn
    /// with the keyboard starts its timer (see `restart_blink`).
    fn wake_caret(&mut self) {
        self.cursor_visible = true;
        self.blink_epoch += 1;
        self.blink_task = None;
        self.blink_resting = false;
    }

    /// Blinks the caret while the editor has the keyboard in the active
    /// window, for `BLINK_FOR`. Otherwise the caret stays on and the timer
    /// stops: a frame drawn with focus starts it again (focus and activation
    /// draw), so editors in other tabs and panes don't wake up twice a
    /// second; once `BLINK_FOR` has passed, only moving the caret does
    /// (`blink_resting`).
    fn restart_blink(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.file_settings.cursor_blink {
            self.cursor_visible = true;
            self.blink_task = None;
            self.blink_resting = true;
            return;
        }
        self.blink_resting = false;
        let epoch = self.blink_epoch;
        // The executor's clock, which tests move.
        let started = cx.background_executor().now();
        self.blink_task = Some(cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(BLINK_INTERVAL).await;
                let keep_going = this
                    .update_in(cx, |editor, window, cx| {
                        if editor.blink_epoch != epoch {
                            return false;
                        }
                        let focused = editor.focus_handle.is_focused(window) && window.is_window_active();
                        if focused && cx.background_executor().now().duration_since(started) < BLINK_FOR {
                            editor.cursor_visible = !editor.cursor_visible;
                            cx.notify();
                            return true;
                        }
                        // Resting until the caret moves; without the keyboard,
                        // until a frame drawn with it.
                        editor.blink_resting = focused;
                        if !editor.cursor_visible {
                            editor.cursor_visible = true;
                            cx.notify();
                        }
                        // This task is running; let it finish instead of dropping it.
                        if let Some(task) = editor.blink_task.take() {
                            task.detach();
                        }
                        false
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        }));
    }

    // ---- Geometry ---------------------------------------------------------

    fn editor_font(&self, cx: &App) -> Font {
        let theme = Theme::get(cx);
        match self.mode {
            EditorMode::Full => font(theme.mono_font.clone()),
            EditorMode::SingleLine | EditorMode::MultiLine => font(theme.ui_font.clone()),
        }
    }

    fn font_size(&self, cx: &App) -> Pixels {
        let theme = Theme::get(cx);
        match self.mode {
            EditorMode::Full => px(theme.editor_font_size),
            EditorMode::SingleLine => px(theme.ui_font_size + 0.5),
            EditorMode::MultiLine => self.text_size.unwrap_or(px(theme.ui_font_size + 0.5)),
        }
    }

    /// A multi-line field's text size (None: the UI's), its lines spaced to it.
    pub fn set_text_size(&mut self, size: Option<Pixels>, cx: &mut Context<Self>) {
        if self.text_size != size {
            self.text_size = size;
            cx.notify();
        }
    }

    fn line_height(&self, cx: &App) -> Pixels {
        match self.mode {
            EditorMode::Full => px(Theme::get(cx).editor_line_height),
            EditorMode::SingleLine => px(20.),
            EditorMode::MultiLine => self.text_size.map_or(px(20.), |size| px((f32::from(size) * 1.4).round().max(20.))),
        }
    }

    /// The inlay hints shown (none when they're off); the wrap map measures
    /// lines with them.
    fn inlays<'a>(&self, cx: &'a App) -> wrap::Inlays<'a> {
        let doc = self.doc.read(cx);
        let hints = self.file_settings.inlay_hints && !doc.inlay_hints().is_empty();
        let swatches = self.colors_on(cx) && !doc.swatches().is_empty();
        // Which list it is goes into the generation, so turning one on or off remeasures.
        let (list, which) = match (hints, swatches) {
            (true, true) => (doc.hints_and_swatches(), 1),
            (true, false) => (doc.inlay_hints(), 2),
            (false, true) => (doc.swatches(), 3),
            (false, false) => return wrap::Inlays::NONE,
        };
        wrap::Inlays { hints: list, generation: doc.inlay_generation() * 4 + which }
    }

    /// Line `row` as displayed: tabs expanded, inlay hints in place (soft
    /// wrap measures lines the same way), with its text. A line longer than
    /// `wrap::LONG_LINE` is built only for its rows `segs` (its display
    /// segments with those indices; see `DisplayLine::window`): a minified
    /// file's line can be megabytes long, and drawing it is per frame.
    fn display_part(&self, row: usize, segs: std::ops::RangeInclusive<usize>, cx: &App) -> (String, DisplayLine) {
        let doc = self.doc.read(cx);
        let start = doc.line_start(row);
        let (from, to) = self.part_bounds(row, segs, cx);
        let text = doc.slice(start + from.byte as usize..start + to);
        let (_, hints) = self.inlays(cx).of_line(doc.rope(), row);
        let shown = start + from.byte as usize..=start + to;
        let mut inlays: Vec<(usize, &str, bool, bool)> =
            hints.iter().filter(|h| shown.contains(&h.offset)).map(|h| (h.offset - start, h.label.as_str(), h.pad_left, h.pad_right)).collect();
        // A suggestion's first line, before the hints at the caret (it's
        // what would be typed there). Only on a line without breaks: the wrap
        // map measures lines without it.
        if let Some((at, ghost)) = self.prediction_inline(cx).filter(|(at, _)| shown.contains(at) && self.line_breaks(row).is_empty()) {
            let col = at - start;
            inlays.insert(inlays.partition_point(|i| i.0 < col), (col, ghost, false, false));
        }
        let dl = if self.masked { DisplayLine::masked(&text, from) } else { DisplayLine::window(&text, from, self.tab_size, &inlays) };
        (text, dl)
    }

    /// Where a suggestion's ghost text starts in `dl`, line `row` as
    /// displayed, if it's there (a display offset).
    fn ghost_span(&self, row: usize, dl: &DisplayLine, cx: &App) -> Option<usize> {
        let (at, ghost) = self.prediction_inline(cx)?;
        let col = at - self.doc.read(cx).line_start(row);
        dl.inlays.iter().find(|s| s.column == col && s.label.len() == ghost.len() && s.whole == s.label).map(|s| s.whole.start)
    }

    /// Where `display_part` starts building line `row` for its rows `segs`
    /// and the column it stops at: the whole line, unless it's long.
    fn part_bounds(&self, row: usize, segs: std::ops::RangeInclusive<usize>, cx: &App) -> (wrap::Resume, usize) {
        let doc = self.doc.read(cx);
        let len = doc.line_end(row) - doc.line_start(row);
        let breaks = self.line_breaks(row);
        if len <= wrap::LONG_LINE || breaks.is_empty() {
            return (wrap::Resume::default(), len);
        }
        let (first, last) = ((*segs.start()).min(breaks.len()), (*segs.end()).min(breaks.len()));
        let from = if first == 0 { wrap::Resume::default() } else { breaks[first - 1].from };
        (from, breaks.get(last).map_or(len, |b| b.byte as usize).max(from.byte as usize))
    }

    /// The columns of line `row` laid out for display rows
    /// `first_drow..last_drow` (see `display_part`).
    fn shown_columns(&self, row: usize, first_drow: usize, last_drow: usize, cx: &App) -> Range<usize> {
        let (from, to) = self.part_bounds(row, self.shown_segments(row, first_drow, last_drow, cx), cx);
        from.byte as usize..to
    }

    /// The segments of line `row` on screen: those on display rows
    /// `first_drow..last_drow`, or, side by side, those in the view's width.
    fn shown_segments(&self, row: usize, first_drow: usize, last_drow: usize, cx: &App) -> std::ops::RangeInclusive<usize> {
        let breaks = self.line_breaks(row);
        if let Some(l) = self.layout.as_ref().filter(|_| self.side_by_side() && !breaks.is_empty()) {
            let width = l.bounds.right() - l.text_left - self.right_edge_width(cx);
            let left = (self.scroll.x / l.char_width).floor().max(0.) as usize;
            let right = ((self.scroll.x + width) / l.char_width).ceil().max(0.) as usize;
            // One more on the left: wide characters make a segment wider
            // than its columns.
            let first = breaks.partition_point(|b| b.indent as usize <= left).saturating_sub(1);
            return first..=breaks.partition_point(|b| (b.indent as usize) < right);
        }
        let first = self.first_display_row(row);
        first_drow.saturating_sub(first)..=last_drow.saturating_sub(1).saturating_sub(first)
    }

    /// Whether long lines' segments sit side by side (no soft wrap; see
    /// `WrapMap::side_by_side`).
    fn side_by_side(&self) -> bool {
        self.wrap.as_ref().is_some_and(WrapMap::side_by_side)
    }

    /// Where buffer column `col` of line `row` shows (a display offset),
    /// building only the rows around it of a long line.
    fn display_column(&self, row: usize, col: usize, cx: &App) -> usize {
        let seg = self.line_breaks(row).partition_point(|b| b.byte as usize <= col);
        self.display_part(row, seg.saturating_sub(1)..=seg + 1, cx).1.to_display(col)
    }

    /// Shapes the part of `row` shown on display segment `seg`.
    fn shape_segment(&self, row: usize, seg: usize, window: &mut Window, cx: &App) -> RowShape {
        let theme = Theme::get(cx);
        let (_, dl) = self.display_part(row, seg..=seg, cx);
        let breaks = self.line_breaks(row);
        let (range, indent) = wrap::segment(breaks, seg.min(breaks.len()), dl.end());
        let last = seg >= breaks.len();
        let text = dl.slice(range.clone());
        let run = TextRun {
            len: text.len(),
            font: self.editor_font(cx),
            color: theme.text.into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let runs = if text.is_empty() { vec![] } else { vec![run] };
        let line = window
            .text_system()
            .shape_line(SharedString::from(text.to_string()), self.font_size(cx), &runs, None);
        let indent = self.char_width() * indent as f32;
        RowShape { line, dl, range, indent, last }
    }

    fn char_width(&self) -> Pixels {
        self.layout.as_ref().map_or(px(8.), |l| l.char_width)
    }

    /// The x of `offset` within its display row (wrap indent included).
    fn x_for_offset(&self, offset: usize, window: &mut Window, cx: &App) -> Pixels {
        let row = self.doc.read(cx).row_of(offset);
        let col = self.display_column(row, offset - self.doc.read(cx).line_start(row), cx);
        let seg = wrap::segment_of(self.line_breaks(row), col);
        let shape = self.shape_segment(row, seg, window, cx);
        shape.indent + shape.line.x_for_index(col - shape.range.start)
    }

    fn offset_for_display_row_x(&self, drow: usize, x: Pixels, window: &mut Window, cx: &App) -> usize {
        let (row, mut seg) = self.line_of_display_row(drow, cx);
        let side_by_side = self.side_by_side();
        if side_by_side {
            seg = self.line_breaks(row).partition_point(|b| self.char_width() * b.indent as f32 <= x);
        }
        let shape = self.shape_segment(row, seg, window, cx);
        let mut col = shape.range.start + shape.line.closest_index_for_x((x - shape.indent).max(px(0.)));
        // The end of a wrapped row is the start of the next one; stay on this row.
        if !side_by_side && !shape.last && col >= shape.range.end && shape.range.end > shape.range.start {
            col = shape.dl.slice(shape.range.clone()).char_indices().last().map_or(col, |(i, _)| shape.range.start + i);
        }
        self.doc.read(cx).line_start(row) + shape.dl.to_buffer(col)
    }

    fn offset_for_position(&self, position: Point<Pixels>, window: &mut Window, cx: &App) -> usize {
        let Some(layout) = self.layout.clone() else {
            return 0;
        };
        let y = position.y - layout.bounds.top() + self.scroll.y;
        if y < px(0.) {
            return 0;
        }
        let drow = (y / layout.line_height).floor() as usize;
        if drow >= self.display_row_count(cx) {
            return self.doc.read(cx).len();
        }
        let x = position.x - layout.text_left + self.scroll.x;
        self.offset_for_display_row_x(drow, x.max(px(0.)), window, cx)
    }

    /// Whether `position` is on a block row (code lenses, a hunk's deleted
    /// lines): `offset_for_position` maps those to the line above, which
    /// isn't what the pointer is over.
    fn on_block_row(&self, position: Point<Pixels>) -> bool {
        let (Some(layout), Some(wrap)) = (self.layout.as_ref(), self.wrap.as_ref()) else { return false };
        let y = position.y - layout.bounds.top() + self.scroll.y;
        y >= px(0.) && wrap.block_at((y / layout.line_height).floor() as usize).is_some()
    }

    fn vertical_target(&self, sel: &Selection, rows: isize, goal: Pixels, window: &mut Window, cx: &App) -> usize {
        let mut drow = self.display_row_of(sel.head, cx) as isize + rows;
        // Carets don't stop on block rows.
        let step = if rows < 0 { -1 } else { 1 };
        while drow >= 0 && self.wrap.as_ref().is_some_and(|w| w.block_at(drow as usize).is_some()) {
            drow += step;
        }
        if drow < 0 {
            0
        } else if drow as usize >= self.display_row_count(cx) {
            self.doc.read(cx).len()
        } else {
            self.offset_for_display_row_x(drow as usize, goal, window, cx)
        }
    }

    // ---- Soft wrap -------------------------------------------------------------

    /// A Markdown file's preview opens in a pane item of its own; the
    /// workspace opens or closes it (see `Workspace::toggle_markdown_preview`).
    fn request_markdown_preview(&mut self, cx: &mut Context<Self>) {
        if self.is_markdown(cx) {
            cx.emit(EditorPreviewToggle);
        }
    }

    fn is_markdown(&self, cx: &App) -> bool {
        self.mode == EditorMode::Full && self.doc.read(cx).language == crate::syntax::Language::Markdown
    }

    /// Whether a preview of the document is open (the toggle shows it as on).
    pub fn set_previewed(&mut self, previewed: bool, cx: &mut Context<Self>) {
        if self.previewed != previewed {
            self.previewed = previewed;
            cx.notify();
        }
    }

    /// For this editor, until settings change (like Toggle Soft Wrap).
    fn toggle_inlay_hints(&mut self, _: &ToggleInlayHints, _: &mut Window, cx: &mut Context<Self>) {
        self.file_settings.inlay_hints = !self.file_settings.inlay_hints;
        self.schedule_inlay_hints(cx);
        self.schedule_code_lenses(cx);
        cx.notify();
    }

    fn toggle_soft_wrap(&mut self, _: &ToggleSoftWrap, _: &mut Window, cx: &mut Context<Self>) {
        if self.is_chromeless() {
            return;
        }
        self.soft_wrap = !self.soft_wrap;
        self.wrap = None;
        self.scroll.x = px(0.);
        self.reveal_primary = true;
        cx.notify();
    }

    /// Recomputes line breaks when the text, width or font changed. Called
    /// before anything maps between offsets and display rows. The line at
    /// the top of the view stays there as rows above it come and go (code
    /// lenses or problems arriving after a restored tab took its place,
    /// folds, a new width, lines a reload added or removed above it).
    fn sync_wrap(&mut self, cx: &mut Context<Self>) {
        let reloaded = self.reloaded_top.take();
        let top = self.layout.as_ref().map(|layout| {
            let line = self.line_at_row((self.scroll.y / layout.line_height).floor() as usize, cx);
            (line, self.first_display_row(line))
        });
        self.update_wrap(cx);
        if let (Some((line, before)), Some(layout)) = (top, self.layout.as_ref()) {
            // After a reload that line's text can be on another line now.
            let line = match reloaded {
                Some((old, at)) if old == line => self.doc.read(cx).row_of(at),
                _ => line,
            };
            let after = self.first_display_row(line);
            if after != before {
                self.scroll.y = (self.scroll.y + layout.line_height * (after as f32 - before as f32)).max(px(0.));
            }
        }
    }

    fn update_wrap(&mut self, cx: &mut Context<Self>) {
        let wrap = self.soft_wrap && !self.is_single_line();
        let blocks = self.block_rows(cx);
        // Without wrapping, folds, long lines or blocks, display rows are buffer lines.
        if !wrap && blocks.is_empty() && self.folds.is_empty() && self.excerpt.is_none() && !self.doc.read(cx).has_long_lines() {
            self.wrap = None;
            self.wrap_job = None;
            return;
        }
        let Some(layout) = self.layout.as_ref() else { return };
        let font = self.editor_font(cx);
        let char_width = layout.char_width;
        let key = WrapKey {
            // Without soft wrap only long lines break, at a fixed column, so
            // resizing the view mustn't measure every line again. With it,
            // in whole columns: the font is monospaced, so a resize within
            // one moves no break and measures nothing.
            width: if wrap { char_width * (layout.wrap_width / char_width).floor() } else { px(0.) },
            font_family: font.family.clone(),
            font_size: self.font_size(cx),
            tab_size: self.tab_size,
            wrap,
        };
        // A background measure for this key that landed takes over (and
        // catches up below); one for another is moot.
        match self.wrap_job.as_mut() {
            Some(job) if job.key == key => {
                if let Some(map) = job.done.take() {
                    self.wrap = Some(map);
                    self.wrap_job = None;
                }
            }
            Some(_) => self.wrap_job = None,
            None => {}
        }
        let text_system = cx.text_system().clone();
        let doc = self.doc.read(cx);
        // An excerpt's other lines hide like folded ones.
        let hidden = self.excerpt_hidden(doc).map(|mut h| {
            h.extend_from_slice(self.folds.ranges());
            h
        });
        let (version, folds, rope) = (doc.version(), hidden.as_deref().unwrap_or(self.folds.ranges()), doc.rope());
        let inlays = self.inlays(cx);
        // Edits, folds and new hints re-measure only their lines, at the
        // map's width: an older one's while a new one's measure runs, so the
        // rows shown meanwhile are the old ones moved by the edits.
        let caught_up = self.wrap.as_mut().is_some_and(|map| {
            let edits = doc.line_edits_since(map.version);
            edits.is_some_and(|edits| map.update(edits, version, folds, inlays, rope, &text_system, font.clone(), char_width))
        });
        if let Some(map) = self.wrap.as_mut().filter(|_| caught_up) {
            map.set_blocks(&blocks);
            if map.key == key || self.wrap_job.is_some() {
                return;
            }
        }
        // Every line to measure: a new width, font or tab size, a new map,
        // or more edits than the document's log keeps (Replace All). A big
        // file is measured in the background unless it's done within a
        // frame's budget.
        let measured = if key.wrap && rope.len_bytes() > WRAP_IN_PLACE {
            self.start_wrap_job(key.clone(), font.clone(), char_width, cx)
        } else {
            Some(WrapMap::new(key.clone(), version, folds, inlays, rope, &text_system, font.clone(), char_width))
        };
        let doc = self.doc.read(cx);
        let rope = doc.rope();
        let map = match measured {
            Some(map) => map,
            // Still running and nothing that follows the text to show
            // meanwhile: lines unwrapped (long ones still break), which is
            // quick, then wrapped when the measure lands.
            None if !caught_up => {
                let unwrapped = WrapKey { width: px(0.), wrap: false, ..key };
                let folds = hidden.as_deref().unwrap_or(self.folds.ranges());
                WrapMap::new(unwrapped, version, folds, self.inlays(cx), rope, &text_system, font, char_width)
            }
            None => return,
        };
        let map = self.wrap.insert(map);
        map.set_blocks(&blocks);
    }

    /// Measures every line of the document for `key` in the background:
    /// the map if it's done within `WRAP_BUDGET`, else None, and it lands
    /// in `wrap_job` (redrawing the editor) when it is.
    fn start_wrap_job(&mut self, key: WrapKey, font: Font, char_width: Pixels, cx: &mut Context<Self>) -> Option<WrapMap> {
        let doc = self.doc.read(cx);
        let mut folds = self.excerpt_hidden(doc).unwrap_or_default();
        folds.extend_from_slice(self.folds.ranges());
        let (version, rope) = (doc.version(), doc.rope().clone());
        let inlays = self.inlays(cx);
        let (hints, generation) = (inlays.hints.to_vec(), inlays.generation);
        let text_system = cx.text_system().clone();
        let cancelled = Arc::new(AtomicBool::new(false));
        let task = cx.background_spawn({
            let (key, cancelled) = (key.clone(), cancelled.clone());
            async move {
                let inlays = wrap::Inlays { hints: &hints, generation };
                WrapMap::measure(key, version, &folds, inlays, &rope, &text_system, font, char_width, &cancelled)
            }
        });
        let task = match cx.foreground_executor().block_with_timeout(WRAP_BUDGET, task) {
            Ok(map) => return map,
            Err(task) => task,
        };
        let watcher = cx.spawn(async move |this, cx| {
            let Some(map) = task.await else { return };
            this.update(cx, |editor, cx| {
                if let Some(job) = editor.wrap_job.as_mut().filter(|job| job.key == map.key) {
                    job.done = Some(map);
                    cx.notify();
                }
            })
            .ok();
        });
        self.wrap_job = Some(WrapJob { key, done: None, cancelled, _task: watcher });
        None
    }

    /// The block rows (see `build_blocks`), built again only when what they
    /// come from changes: they're asked for twice a frame, and a file can
    /// have a code lens above every other line.
    fn blocks(&mut self, cx: &App) -> Arc<Vec<Block>> {
        self.cached_blocks(cx).blocks.clone()
    }

    /// The blocks as (line, rows), for the wrap map.
    fn block_rows(&mut self, cx: &App) -> Arc<Vec<(usize, usize)>> {
        self.cached_blocks(cx).rows.clone()
    }

    fn cached_blocks(&mut self, cx: &App) -> &BlocksCache {
        let doc = self.doc.read(cx);
        let key = BlocksKey {
            mode: self.mode,
            doc: (doc.id(), doc.version(), doc.diagnostics_generation(), doc.code_lens_generation()),
            hunk: self.open_hunk.map(|ix| (ix, Same(self.hunks.clone()))),
            caret: (self.selections.len() == 1).then(|| self.primary_selection().head),
            layout: self.layout.as_ref().map(|l| (l.wrap_width, l.char_width)),
            tab_size: self.tab_size,
            code_lens: self.file_settings.code_lens,
            prediction: self.prediction_key(),
        };
        let fresh = self.blocks_cache.as_ref().is_some_and(|c| c.key == key && c.folds == self.folds.ranges());
        if !fresh {
            let blocks = self.build_blocks(cx);
            let rows = blocks.iter().map(|b| (b.line, b.rows())).collect();
            let problems = blocks.iter().find_map(|b| match b.kind {
                BlockKind::Problems { of, .. } => Some((b.line, of)),
                _ => None,
            });
            let folds = self.folds.ranges().to_vec();
            self.blocks_cache = Some(BlocksCache { key, folds, blocks: Arc::new(blocks), rows: Arc::new(rows), problems });
        }
        self.blocks_cache.as_ref().expect("built above")
    }

    /// Rows between lines that aren't text (see `wrap`), in the order they
    /// sit above their line: a hunk opened from the gutter shows the lines it
    /// deleted, and code lenses sit right above their line.
    fn build_blocks(&self, cx: &App) -> Vec<Block> {
        if self.is_single_line() {
            return Vec::new();
        }
        let doc = self.doc.read(cx);
        let mut blocks = Vec::new();
        if let Some(hunk) = self.open_hunk.and_then(|ix| self.hunks.get(ix)) {
            let deleted: Vec<String> = hunk.old_text.lines().map(str::to_string).collect();
            if !deleted.is_empty() {
                blocks.push(Block { line: hunk.new_rows.start.min(doc.line_count()), kind: BlockKind::Deleted(deleted) });
            }
        }
        let problems = self.caret_problem_rows(cx);
        if !problems.is_empty() {
            let row = doc.row_of(self.primary_selection().head);
            // Under the line's fold when it's folded: above the first line it
            // doesn't hide (blocks above hidden lines take no rows).
            let mut below = row + 1;
            for fold in self.folds.ranges() {
                if (doc.row_of(fold.start)..=doc.row_of(fold.end)).contains(&below) {
                    below = doc.row_of(fold.end) + 1;
                }
            }
            blocks.push(Block { line: below, kind: BlockKind::Problems { of: row, rows: problems } });
        }
        if self.file_settings.code_lens {
            for lens in doc.code_lenses() {
                let line = doc.row_of(lens.line_start);
                match blocks.last_mut() {
                    Some(Block { line: l, kind: BlockKind::Lenses(lenses) }) if *l == line => lenses.push(lens.clone()),
                    _ => blocks.push(Block { line, kind: BlockKind::Lenses(vec![lens.clone()]) }),
                }
            }
        }
        if let Some((row, lines)) = self.prediction_rows(cx) {
            blocks.push(Block { line: row + 1, kind: BlockKind::Prediction(lines) });
        }
        // Above a line: a suggestion going on from the line before it, that
        // line's problems, then deleted lines, then the line's own lenses.
        let rank = |kind: &BlockKind| match kind {
            BlockKind::Prediction(_) => 0,
            BlockKind::Problems { .. } => 1,
            BlockKind::Deleted(_) => 2,
            BlockKind::Lenses(_) => 3,
        };
        blocks.sort_by_key(|b| (b.line, rank(&b.kind)));
        blocks
    }

    /// The caret line's problems in full when its end-of-line hint can't
    /// show them: a message on several lines, one too long for the room
    /// after the code, or more than one problem. A row per line, wrapped to
    /// the view.
    fn caret_problem_rows(&self, cx: &App) -> Vec<(lint::Severity, String)> {
        let Some(layout) = self.layout.as_ref() else { return Vec::new() };
        if self.selections.len() != 1 || self.mode != EditorMode::Full {
            return Vec::new();
        }
        let doc = self.doc.read(cx);
        let row = doc.row_of(self.primary_selection().head);
        let (start, end) = (doc.line_start(row), doc.line_end(row));
        let first = doc.diagnostics.partition_point(|d| d.range.start < start);
        let problems: Vec<&lint::Diagnostic> =
            doc.diagnostics[first..].iter().take_while(|d| d.range.start <= end).filter(|d| d.severity.is_problem()).collect();
        let Some(only) = problems.first() else { return Vec::new() };
        let cols = (layout.wrap_width / layout.char_width).floor().max(20.) as usize;
        // Past the view's width it can't fit whatever the line's length.
        let line_cols = self.display_chars(row, cols + 1, cx);
        let message = only.message.trim();
        if problems.len() == 1 && !message.contains('\n') && line_cols + 4 + message.chars().count() <= cols {
            return Vec::new();
        }
        let indent = self.leading_whitespace(row, cx).0;
        let width = cols.saturating_sub(indent + 2).max(20);
        let mut rows = Vec::new();
        for problem in problems {
            for line in problem.message.lines().map(str::trim).filter(|l| !l.is_empty()) {
                rows.extend(wrap_words(line, width).into_iter().map(|chunk| (problem.severity, chunk)));
            }
        }
        rows.truncate(12);
        rows
    }

    /// Display characters of line `row` (tabs expanded, control characters
    /// as their symbols), counted no further than past `limit`: the line can
    /// be megabytes long.
    fn display_chars(&self, row: usize, limit: usize, cx: &App) -> usize {
        let doc = self.doc.read(cx);
        let mut col = 0;
        for ch in doc.rope().byte_slice(doc.line_start(row)..doc.line_end(row)).chars() {
            if col > limit {
                break;
            }
            col += match ch {
                '\t' => self.tab_size - col % self.tab_size,
                ch => control_symbol(ch).map_or(1, |symbol| symbol.chars().count()),
            };
        }
        col
    }

    /// Line `row`'s indentation as displayed (its length in display text,
    /// tabs expanded), and whether the line is nothing else: read from the
    /// rope, as the line can be megabytes long.
    fn leading_whitespace(&self, row: usize, cx: &App) -> (usize, bool) {
        let doc = self.doc.read(cx);
        let mut indent = String::new();
        for ch in doc.rope().byte_slice(doc.line_start(row)..doc.line_end(row)).chars() {
            if !ch.is_whitespace() {
                return (DisplayLine::new(&indent, self.tab_size).text.len(), false);
            }
            indent.push(ch);
        }
        (DisplayLine::new(&indent, self.tab_size).text.len(), true)
    }

    /// Where line `row`'s text starts and ends without the whitespace around
    /// it (columns), read from the rope.
    fn body_columns(&self, row: usize, cx: &App) -> (usize, usize) {
        let doc = self.doc.read(cx);
        let line = doc.rope().byte_slice(doc.line_start(row)..doc.line_end(row));
        let start = line.chars().take_while(|c| c.is_whitespace()).map(char::len_utf8).sum();
        let mut end = line.len_bytes();
        let mut chars = line.chars_at(line.len_chars());
        while let Some(c) = chars.prev().filter(|c| c.is_whitespace()) {
            end -= c.len_utf8();
        }
        (start, end)
    }

    /// Per line where diagnostics start: (line, its worst problem's index in
    /// `diagnostics`, how many start on it), kept for the document's state:
    /// a line's gutter dot and hint mustn't walk them.
    fn row_problems(&mut self, cx: &App) -> Arc<Vec<(usize, Option<usize>, usize)>> {
        let doc = self.doc.read(cx);
        let key = (doc.id(), doc.version(), doc.diagnostics_generation());
        if self.row_problems.0 != Some(key) {
            self.row_problems = (Some(key), Arc::new(markers::row_problems(doc)));
        }
        self.row_problems.1.clone()
    }

    /// Rows with a gutter ▶, sorted, each with its test's last status, for
    /// the run targets drawn (found again when they or the results change).
    fn shown_run_rows(&mut self, cx: &mut Context<Self>) -> Arc<Vec<(usize, Option<crate::test_run::TestStatus>)>> {
        let targets = self.shown_run_targets(cx);
        let sql = self.shown_sql_statements(cx);
        let current = self
            .run_rows
            .0
            .as_ref()
            .is_some_and(|(t, q, s)| Arc::ptr_eq(t, &targets) && Arc::ptr_eq(q, &sql) && Arc::ptr_eq(s, &self.test_statuses));
        if !current {
            let statuses = self.test_statuses.clone();
            let mut rows: Vec<_> = targets
                .iter()
                .filter_map(|t| Some((t.row?, t.test.as_ref().and_then(|test| crate::test_run::status_of(test, &statuses)))))
                .chain(sql.iter().map(|&(row, _)| (row, None)))
                .collect();
            rows.sort_unstable_by_key(|(row, _)| *row);
            // One mark per row: an extension's tasks can share one (a test,
            // and the whole file's), and only some name a test.
            rows.dedup_by(|later, kept| {
                if later.0 != kept.0 {
                    return false;
                }
                if let Some(status) = later.1 {
                    kept.1 = Some(crate::test_run::TestStatus::combine(kept.1, status));
                }
                true
            });
            self.run_rows = (Some((targets, sql, statuses)), Arc::new(rows));
        }
        self.run_rows.1.clone()
    }

    /// The workspace's test results changed: the ▶ marks follow.
    pub fn set_test_statuses(&mut self, statuses: Arc<crate::test_run::Statuses>, cx: &mut Context<Self>) {
        if !Arc::ptr_eq(&self.test_statuses, &statuses) {
            self.test_statuses = statuses;
            cx.notify();
        }
    }

    /// Both brackets of the pairs around carets at `heads` (a few, so many
    /// cursors stay cheap). Cached: in a big array or object finding a
    /// partner is a walk, and a caret blink draws again.
    fn bracket_pairs(&mut self, heads: Vec<usize>, cx: &App) -> Arc<Vec<Range<usize>>> {
        let key = (self.doc.read(cx).tree_version(), heads);
        if let Some((k, pairs)) = &self.bracket_cache
            && *k == key
        {
            return pairs.clone();
        }
        let syntax = self.doc.read(cx).syntax();
        let pairs: Arc<Vec<_>> =
            Arc::new(key.1.iter().filter_map(|&head| syntax.bracket_pair(self.doc.read(cx).rope(), head)).flat_map(|(a, b)| [a, b]).collect());
        self.bracket_cache = Some((key, pairs.clone()));
        pairs
    }

    /// Highlights for display rows `first_drow..last_drow` (buffer lines
    /// `first_row..last_row`): folded lines and a long line's rows off
    /// screen are left out. Cached, since a caret blink draws again.
    fn visible_highlights(&mut self, first_drow: usize, last_drow: usize, first_row: usize, last_row: usize, cx: &App) -> Arc<Vec<(Range<usize>, crate::syntax::Highlight)>> {
        let mut ranges: Vec<Range<usize>> = Vec::new();
        for row in (first_row..last_row).filter(|&row| !self.row_hidden(row)) {
            let (start, end) = (self.doc.read(cx).line_start(row), self.doc.read(cx).line_end(row));
            match ranges.last_mut() {
                Some(r) if r.end + 1 >= start => r.end = end,
                _ => ranges.push(start..end),
            }
        }
        // A long line's from the character its first segment on screen starts
        // in (see `display_part`).
        if let Some(r) = ranges.first_mut().filter(|_| first_row < last_row) {
            r.start = (self.doc.read(cx).line_start(first_row) + self.shown_columns(first_row, first_drow, last_drow, cx).start).min(r.end);
        }
        if let Some(r) = ranges.last_mut().filter(|_| first_row < last_row) {
            r.end = (self.doc.read(cx).line_start(last_row - 1) + self.shown_columns(last_row - 1, first_drow, last_drow, cx).end).max(r.start);
        }
        let semantic = if self.semantic_on(cx) { self.doc.read(cx).semantic_generation() } else { 0 };
        let key = (self.doc.read(cx).tree_version(), self.doc.read(cx).language, ranges, semantic);
        if let Some((k, highlights)) = &self.highlight_cache
            && *k == key
        {
            return highlights.clone();
        }
        let doc = self.doc.read(cx);
        let syntax = doc.syntax();
        // The server's tokens over tree-sitter's spans (`editor/semantic.rs`).
        let highlights: Arc<Vec<_>> = Arc::new(
            key.2
                .iter()
                .flat_map(|r| {
                    let spans = syntax.highlights(doc.rope(), r.clone());
                    if semantic == 0 { spans } else { semantic::overlay(&spans, doc.semantic_in(r.clone())) }
                })
                .collect(),
        );
        self.highlight_cache = Some((key, highlights.clone()));
        highlights
    }

    fn display_row_count(&self, cx: &App) -> usize {
        self.wrap.as_ref().map_or(self.doc.read(cx).line_count(), WrapMap::row_count)
    }

    /// How tall the text is now, its changed lines wrapped first at the
    /// width it was last drawn at: a field that grows with what's typed (an
    /// agent's prompt) asks this before it's drawn, so a line that has just
    /// started wrapping gets its row in the same frame.
    pub fn measured_height(&mut self, cx: &mut Context<Self>) -> Pixels {
        if self.layout.is_some() {
            self.sync_wrap(cx);
        }
        self.content_height(cx)
    }

    /// How tall the text is (its rows as last laid out): a text field that
    /// grows with what's typed (an agent's prompt) sizes itself by it.
    pub fn content_height(&self, cx: &App) -> Pixels {
        let doc = self.doc.read(cx);
        let lines = doc.line_count();
        // Soft wrap's rows are made when it's drawn. For text changed since:
        // its rows then, give or take the lines added or taken out since, so a
        // keystroke on a wrapped line keeps its rows (counting lines alone
        // shrank it to one row and back every keystroke); a line that has
        // just started wrapping gets its row a frame later (`drawn_rows`).
        let rows = match &self.wrap {
            Some(wrap) if wrap.version == doc.version() => wrap.row_count(),
            Some(wrap) => (wrap.row_count() + lines).saturating_sub(wrap.line_count()).max(lines),
            None => lines,
        };
        self.line_height(cx) * rows.max(1) as f32
    }

    fn first_display_row(&self, row: usize) -> usize {
        self.wrap.as_ref().map_or(row, |w| w.first_display_row(row))
    }

    /// The buffer line and its wrap segment on display row `drow`.
    fn line_of_display_row(&self, drow: usize, cx: &App) -> (usize, usize) {
        match &self.wrap {
            Some(w) => w.line_of(drow),
            None => (drow.min(self.doc.read(cx).line_count().saturating_sub(1)), 0),
        }
    }

    /// Where buffer line `row`'s rows start, the ones above it that aren't
    /// text (code lenses) included.
    fn rows_start(&self, row: usize) -> usize {
        self.wrap.as_ref().map_or(row, |w| w.rows_start(row))
    }

    /// The buffer line whose rows (see `rows_start`) hold display row `drow`.
    fn line_at_row(&self, drow: usize, cx: &App) -> usize {
        match &self.wrap {
            Some(w) => w.line_at(drow),
            None => drow.min(self.doc.read(cx).line_count().saturating_sub(1)),
        }
    }

    fn line_breaks(&self, row: usize) -> &[Break] {
        self.wrap.as_ref().map_or(&[], |w| w.breaks(row))
    }

    /// The display row showing `offset` (on a wrap break, the later row).
    fn display_row_of(&self, offset: usize, cx: &App) -> usize {
        let row = self.doc.read(cx).row_of(offset);
        let breaks = self.line_breaks(row);
        if breaks.is_empty() || self.side_by_side() {
            return self.first_display_row(row);
        }
        let col = self.display_column(row, offset - self.doc.read(cx).line_start(row), cx);
        self.first_display_row(row) + wrap::segment_of(breaks, col)
    }

    fn move_vertically(&mut self, rows: isize, extend: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_wrap(cx);
        let goals: Vec<Pixels> = self
            .selections
            .iter()
            .map(|s| match self.goal_x {
                Some(g) if self.selections.len() == 1 => g,
                _ => self.x_for_offset(s.head, window, cx),
            })
            .collect();
        let selections: Vec<Selection> = self
            .selections
            .iter()
            .zip(&goals)
            .map(|(s, &goal)| {
                let start = if !extend && !s.is_empty() {
                    let r = s.range();
                    let at = if rows < 0 { r.start } else { r.end };
                    Selection::cursor(at)
                } else {
                    *s
                };
                let head = self.vertical_target(&start, rows, goal, window, cx);
                if extend {
                    Selection { anchor: s.anchor, head }
                } else {
                    Selection::cursor(head)
                }
            })
            .collect();
        let goal = goals[self.primary];
        if !extend && self.leaves_excerpt(rows, goal, cx) {
            return;
        }
        self.set_selections(selections, self.primary, cx);
        self.goal_x = Some(goal);
    }

    // ---- Actions -------------------------------------------------------------

    fn move_left(&mut self, _: &MoveLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.move_selections(false, cx, |this, s, cx| {
            if s.is_empty() { this.doc.read(cx).prev_char_boundary(s.head) } else { s.range().start }
        });
    }

    fn move_right(&mut self, _: &MoveRight, _: &mut Window, cx: &mut Context<Self>) {
        self.move_selections(false, cx, |this, s, cx| {
            if s.is_empty() { this.doc.read(cx).next_char_boundary(s.head) } else { s.range().end }
        });
    }

    fn select_left(&mut self, _: &SelectLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.move_selections(true, cx, |this, s, cx| this.doc.read(cx).prev_char_boundary(s.head));
    }

    fn select_right(&mut self, _: &SelectRight, _: &mut Window, cx: &mut Context<Self>) {
        self.move_selections(true, cx, |this, s, cx| this.doc.read(cx).next_char_boundary(s.head));
    }

    fn move_up(&mut self, _: &MoveUp, window: &mut Window, cx: &mut Context<Self>) {
        if self.completion_key(lsp::CompletionKey::Move(-1), cx) {
            return;
        }
        if self.is_single_line() {
            cx.propagate();
            return;
        }
        self.move_vertically(-1, false, window, cx);
    }

    fn move_down(&mut self, _: &MoveDown, window: &mut Window, cx: &mut Context<Self>) {
        if self.completion_key(lsp::CompletionKey::Move(1), cx) {
            return;
        }
        if self.is_single_line() {
            cx.propagate();
            return;
        }
        self.move_vertically(1, false, window, cx);
    }

    fn select_up(&mut self, _: &SelectUp, window: &mut Window, cx: &mut Context<Self>) {
        self.move_vertically(-1, true, window, cx);
    }

    fn select_down(&mut self, _: &SelectDown, window: &mut Window, cx: &mut Context<Self>) {
        self.move_vertically(1, true, window, cx);
    }

    fn page_up(&mut self, _: &PageUp, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_single_line() {
            cx.propagate();
            return;
        }
        let rows = self.layout.as_ref().map_or(20, |l| l.rows_per_page) as isize;
        if let Some(l) = &self.layout {
            self.scroll.y = (self.scroll.y - l.line_height * rows as f32).max(px(0.));
        }
        self.move_vertically(-rows, false, window, cx);
    }

    fn page_down(&mut self, _: &PageDown, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_single_line() {
            cx.propagate();
            return;
        }
        let rows = self.layout.as_ref().map_or(20, |l| l.rows_per_page) as isize;
        if let Some(l) = &self.layout {
            self.scroll.y += l.line_height * rows as f32;
        }
        self.move_vertically(rows, false, window, cx);
    }

    fn move_word_left(&mut self, _: &MoveWordLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.move_selections(false, cx, |this, s, cx| word_left(this.doc.read(cx), s.head));
    }

    fn move_word_right(&mut self, _: &MoveWordRight, _: &mut Window, cx: &mut Context<Self>) {
        self.move_selections(false, cx, |this, s, cx| word_right(this.doc.read(cx), s.head));
    }

    fn select_word_left(&mut self, _: &SelectWordLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.move_selections(true, cx, |this, s, cx| word_left(this.doc.read(cx), s.head));
    }

    fn select_word_right(&mut self, _: &SelectWordRight, _: &mut Window, cx: &mut Context<Self>) {
        self.move_selections(true, cx, |this, s, cx| word_right(this.doc.read(cx), s.head));
    }

    fn smart_home(&self, offset: usize, cx: &App) -> usize {
        let row = self.doc.read(cx).row_of(offset);
        let start = self.doc.read(cx).line_start(row);
        let text = self.doc.read(cx).line_text(row);
        let indent = text.len() - text.trim_start().len();
        if offset == start + indent { start } else { start + indent }
    }

    fn move_line_start(&mut self, _: &MoveLineStart, _: &mut Window, cx: &mut Context<Self>) {
        self.move_selections(false, cx, |this, s, cx| this.smart_home(s.head, cx));
    }

    fn move_line_end(&mut self, _: &MoveLineEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.move_selections(false, cx, |this, s, cx| this.doc.read(cx).line_end(this.doc.read(cx).row_of(s.head)));
    }

    fn select_line_start(&mut self, _: &SelectLineStart, _: &mut Window, cx: &mut Context<Self>) {
        self.move_selections(true, cx, |this, s, cx| this.smart_home(s.head, cx));
    }

    fn select_line_end(&mut self, _: &SelectLineEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.move_selections(true, cx, |this, s, cx| this.doc.read(cx).line_end(this.doc.read(cx).row_of(s.head)));
    }

    fn move_doc_start(&mut self, _: &MoveDocStart, _: &mut Window, cx: &mut Context<Self>) {
        self.set_selections(vec![Selection::cursor(0)], 0, cx);
    }

    fn move_doc_end(&mut self, _: &MoveDocEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.set_selections(vec![Selection::cursor(self.doc.read(cx).len())], 0, cx);
    }

    fn select_doc_start(&mut self, _: &SelectDocStart, _: &mut Window, cx: &mut Context<Self>) {
        let anchor = self.primary_selection().anchor;
        self.set_selections(vec![Selection { anchor, head: 0 }], 0, cx);
    }

    fn select_doc_end(&mut self, _: &SelectDocEnd, _: &mut Window, cx: &mut Context<Self>) {
        let anchor = self.primary_selection().anchor;
        let head = self.doc.read(cx).len();
        self.set_selections(vec![Selection { anchor, head }], 0, cx);
    }

    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        let len = self.doc.read(cx).len();
        self.set_selections(vec![Selection { anchor: 0, head: len }], 0, cx);
        self.autoscroll = false;
    }

    fn select_line(&mut self, _: &SelectLine, _: &mut Window, cx: &mut Context<Self>) {
        let selections = self
            .selections
            .iter()
            .map(|s| {
                let r = s.range();
                let start = self.doc.read(cx).line_start(self.doc.read(cx).row_of(r.start));
                let end_row = self.doc.read(cx).row_of(r.end);
                let end = (self.doc.read(cx).line_end(end_row) + 1).min(self.doc.read(cx).len());
                Selection { anchor: start, head: end }
            })
            .collect();
        self.set_selections(selections, self.primary, cx);
    }

    fn backspace(&mut self, _: &Backspace, _: &mut Window, cx: &mut Context<Self>) {
        let unit = self.indent_unit.clone();
        // Text fields don't pair brackets (see `insert`).
        let pairs = !self.is_chromeless();
        self.edit_selections(EditKind::Deleting, cx, |doc, s| {
            if !s.is_empty() {
                return (s.range(), String::new(), Some(0));
            }
            let head = s.head;
            let row_start = doc.line_start(doc.row_of(head));
            let before = doc.slice(row_start..head);
            // Delete a whole indent level when in leading whitespace.
            if !before.is_empty() && unit != "\t" && before.chars().all(|c| c == ' ') {
                let n = (before.len() - 1) % unit.len() + 1;
                return (head - n..head, String::new(), Some(0));
            }
            // Delete an auto-inserted pair together.
            let prev = doc.char_before(head);
            if pairs
                && let (Some(p), Some(n)) = (prev, doc.char_at(head))
                && doc.syntax().language_at(head).editing().pair_opened_by(p).is_some_and(|pair| pair.close == n)
            {
                return (head - p.len_utf8()..head + n.len_utf8(), String::new(), Some(0));
            }
            (doc.prev_char_boundary(head)..head, String::new(), Some(0))
        });
    }

    fn delete(&mut self, _: &Delete, _: &mut Window, cx: &mut Context<Self>) {
        self.edit_selections(EditKind::Deleting, cx, |doc, s| {
            let r = if s.is_empty() { s.head..doc.next_char_boundary(s.head) } else { s.range() };
            (r, String::new(), Some(0))
        });
    }

    fn delete_word_left(&mut self, _: &DeleteWordLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.edit_selections(EditKind::Other, cx, |doc, s| {
            let r = if s.is_empty() { word_left(doc, s.head)..s.head } else { s.range() };
            (r, String::new(), Some(0))
        });
    }

    fn delete_word_right(&mut self, _: &DeleteWordRight, _: &mut Window, cx: &mut Context<Self>) {
        self.edit_selections(EditKind::Other, cx, |doc, s| {
            let r = if s.is_empty() { s.head..word_right(doc, s.head) } else { s.range() };
            (r, String::new(), Some(0))
        });
    }

    fn delete_to_line_start(&mut self, _: &DeleteToLineStart, _: &mut Window, cx: &mut Context<Self>) {
        self.edit_selections(EditKind::Other, cx, |doc, s| {
            let r = if s.is_empty() {
                let start = doc.line_start(doc.row_of(s.head));
                if start == s.head { doc.prev_char_boundary(s.head)..s.head } else { start..s.head }
            } else {
                s.range()
            };
            (r, String::new(), Some(0))
        });
    }

    fn newline(&mut self, _: &Newline, _: &mut Window, cx: &mut Context<Self>) {
        if self.completion_key(lsp::CompletionKey::Accept { replace: false }, cx) {
            return;
        }
        if self.is_single_line() {
            cx.propagate();
            return;
        }
        let unit = self.indent_unit.clone();
        self.edit_selections(EditKind::Other, cx, |doc, s| {
            let r = s.range();
            // The language at the caret: JavaScript in a `<script>`, Python in a Markdown fence.
            let language = doc.syntax().language_at(r.start);
            let is_html = language == crate::syntax::Language::Html;
            // Python blocks and YAML mappings open with a trailing `:`.
            let colon_opens = matches!(language, crate::syntax::Language::Python | crate::syntax::Language::Yaml);
            let row = doc.row_of(r.start);
            let line = doc.line_text(row);
            let line_start = doc.line_start(row);
            let indent: String = line.chars().take_while(|c| *c == ' ' || *c == '\t').collect();
            let before = doc.slice(line_start..r.start);
            let before_trim = before.trim_end();
            let prev = before_trim.chars().last();
            let next = doc.char_at(r.end);
            let opens_html_tag = is_html && prev == Some('>') && !before_trim.ends_with("/>") && {
                let tag_start = before_trim.rfind('<');
                tag_start.is_some_and(|i| {
                    let tag = &before_trim[i..];
                    !tag.starts_with("</") && !tag.starts_with("<!")
                })
            };
            // `def f():`, `if x:`, `steps:`
            let opens_colon_block = colon_opens && prev == Some(':') && !before.trim_start().starts_with('#');
            // The language's indents.scm: an @indent node opens on this line.
            let opens_by_query = doc.syntax().indent_after(doc.rope(), r.start, row) == Some(true);
            let opens = matches!(prev, Some('{' | '[' | '(')) || opens_html_tag || opens_colon_block || opens_by_query;
            let closes_next = match prev {
                Some('{') => next == Some('}'),
                Some('[') => next == Some(']'),
                Some('(') => next == Some(')'),
                Some('>') => opens_html_tag && doc.slice(r.end..(r.end + 2).min(doc.len())) == "</",
                _ => false,
            };
            if opens && closes_next {
                let inner = format!("\n{indent}{unit}");
                let text = format!("{inner}\n{indent}");
                (r, text, Some(inner.len()))
            } else if opens {
                let text = format!("\n{indent}{unit}");
                let len = text.len();
                (r, text, Some(len))
            } else {
                let text = format!("\n{indent}");
                let len = text.len();
                (r, text, Some(len))
            }
        });
    }

    fn newline_below(&mut self, _: &NewlineBelow, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_single_line() {
            cx.propagate();
            return;
        }
        self.move_selections(false, cx, |this, s, cx| this.doc.read(cx).line_end(this.doc.read(cx).row_of(s.head)));
        self.newline(&Newline, window, cx);
    }

    /// Rows covered by selections, as merged row ranges.
    fn selected_row_blocks(&self, cx: &App) -> Vec<Range<usize>> {
        let mut blocks: Vec<Range<usize>> = Vec::new();
        for s in &self.selections {
            let r = s.range();
            let start = self.doc.read(cx).row_of(r.start);
            let mut end = self.doc.read(cx).row_of(r.end);
            // A selection ending at column 0 doesn't include that row.
            if end > start && self.doc.read(cx).line_start(end) == r.end {
                end -= 1;
            }
            match blocks.last_mut() {
                Some(last) if start <= last.end => last.end = last.end.max(end + 1),
                _ => blocks.push(start..end + 1),
            }
        }
        blocks
    }

    fn indent(&mut self, _: &Indent, _: &mut Window, cx: &mut Context<Self>) {
        if self.completion_key(lsp::CompletionKey::Accept { replace: true }, cx) || self.accept_prediction(cx) {
            return;
        }
        if self.is_chromeless() {
            cx.propagate();
            return;
        }
        if self.snippet_tab(1, cx) || self.expand_user_snippet(cx) {
            return;
        }
        if self.selections.iter().all(|s| s.is_empty()) {
            let unit = self.indent_unit.clone();
            let tab_size = self.tab_size;
            self.edit_selections(EditKind::Other, cx, |doc, s| {
                let text = if unit == "\t" {
                    "\t".to_string()
                } else {
                    let row_start = doc.line_start(doc.row_of(s.head));
                    let col = DisplayLine::new(&doc.slice(row_start..s.head), tab_size).text.chars().count();
                    " ".repeat(unit.len() - col % unit.len())
                };
                let len = text.len();
                (s.range(), text, Some(len))
            });
            return;
        }
        let mut edits = Vec::new();
        for block in self.selected_row_blocks(cx) {
            for row in block {
                if !self.doc.read(cx).line_text(row).trim().is_empty() {
                    let at = self.doc.read(cx).line_start(row);
                    edits.push((at..at, self.indent_unit.clone()));
                }
            }
        }
        self.edit_and_remap(edits, EditKind::Other, cx);
    }

    fn outdent(&mut self, _: &Outdent, _: &mut Window, cx: &mut Context<Self>) {
        if self.is_chromeless() {
            cx.propagate();
            return;
        }
        if self.snippet_tab(-1, cx) {
            return;
        }
        let mut edits = Vec::new();
        let width = if self.indent_unit == "\t" { self.tab_size } else { self.indent_unit.len() };
        for block in self.selected_row_blocks(cx) {
            for row in block {
                let text = self.doc.read(cx).line_text(row);
                let at = self.doc.read(cx).line_start(row);
                let n = if text.starts_with('\t') {
                    1
                } else {
                    text.chars().take(width).take_while(|c| *c == ' ').count()
                };
                if n > 0 {
                    edits.push((at..at + n, String::new()));
                }
            }
        }
        self.edit_and_remap(edits, EditKind::Other, cx);
    }

    fn toggle_comment(&mut self, _: &ToggleComment, _: &mut Window, cx: &mut Context<Self>) {
        self.toggle_line_comments(cx);
    }

    fn toggle_line_comments(&mut self, cx: &mut Context<Self>) {
        let mut edits = Vec::new();
        for block in self.selected_row_blocks(cx) {
            let rows: Vec<usize> = block.clone().filter(|&r| !self.doc.read(cx).line_text(r).trim().is_empty()).collect();
            let Some(&first) = rows.first() else {
                continue;
            };
            // The language of the block's first line: `//` for JavaScript in a `<script>`.
            let language = {
                let doc = self.doc.read(cx);
                let text = doc.line_text(first);
                doc.syntax().language_of_char(doc.line_start(first) + text.len() - text.trim_start().len())
            };
            match language.line_comment() {
                Some(prefix) => {
                    let token = prefix.trim_end();
                    let all_commented = rows.iter().all(|&r| self.doc.read(cx).line_text(r).trim_start().starts_with(token));
                    let min_indent = rows
                        .iter()
                        .map(|&r| {
                            let t = self.doc.read(cx).line_text(r);
                            t.len() - t.trim_start().len()
                        })
                        .min()
                        .unwrap_or(0);
                    for &r in &rows {
                        let t = self.doc.read(cx).line_text(r);
                        let start = self.doc.read(cx).line_start(r);
                        if all_commented {
                            let indent = t.len() - t.trim_start().len();
                            let len = if t[indent..].starts_with(prefix) { prefix.len() } else { token.len() };
                            edits.push((start + indent..start + indent + len, String::new()));
                        } else {
                            edits.push((start + min_indent..start + min_indent, prefix.to_string()));
                        }
                    }
                }
                // No line comments (HTML, CSS, Markdown): wrap each line in a block comment.
                None => {
                    let Some((open, close)) = language.block_comment() else {
                        continue;
                    };
                    let (open_token, close_token) = (open.trim_end(), close.trim_start());
                    let all_commented = rows.iter().all(|&r| {
                        let t = self.doc.read(cx).line_text(r);
                        let t = t.trim();
                        t.len() >= open_token.len() + close_token.len()
                            && t.starts_with(open_token)
                            && t.ends_with(close_token)
                    });
                    for &r in &rows {
                        let t = self.doc.read(cx).line_text(r);
                        let start = self.doc.read(cx).line_start(r);
                        let indent = t.len() - t.trim_start().len();
                        let end = start + t.trim_end().len();
                        if all_commented {
                            let body = t.trim();
                            let mut open_len = if body.starts_with(open) { open.len() } else { open_token.len() };
                            let mut close_len = if body.ends_with(close) { close.len() } else { close_token.len() };
                            // `/* */`: the padding spaces overlap, so remove only the tokens.
                            if open_len + close_len > body.len() {
                                (open_len, close_len) = (open_token.len(), close_token.len());
                            }
                            edits.push((end - close_len..end, String::new()));
                            edits.push((start + indent..start + indent + open_len, String::new()));
                        } else {
                            edits.push((end..end, close.into()));
                            edits.push((start + indent..start + indent, open.into()));
                        }
                    }
                }
            }
        }
        if !edits.is_empty() {
            self.edit_and_remap(edits, EditKind::Other, cx);
        }
    }

    fn duplicate_line(&mut self, _: &DuplicateLine, _: &mut Window, cx: &mut Context<Self>) {
        if !self.takes_edits(cx) {
            return;
        }
        // Each block's text is inserted after it; cursors move onto the copy.
        let blocks = self.selected_row_blocks(cx);
        let mut edits = Vec::new();
        let mut shifts: Vec<(usize, usize)> = Vec::new(); // (block end, cumulative shift)
        let mut total = 0;
        for block in &blocks {
            let start = self.doc.read(cx).line_start(block.start);
            let end = self.doc.read(cx).line_end(block.end - 1);
            let text = format!("\n{}", self.doc.read(cx).slice(start..end));
            total += text.len();
            shifts.push((end, total));
            edits.push((end..end, text));
        }
        let before = self.selections.clone();
        let selections = before
            .iter()
            .map(|s| {
                let shift = shifts
                    .iter()
                    .find(|(end, _)| s.range().end <= *end)
                    .map_or(total, |(_, shift)| *shift);
                Selection { anchor: s.anchor + shift, head: s.head + shift }
            })
            .collect();
        self.change_doc(cx, |doc| doc.edit(edits, &before, EditKind::Other));
        self.set_selections(selections, self.primary, cx);
        self.after_edit(cx);
    }

    fn move_lines(&mut self, up: bool, cx: &mut Context<Self>) {
        if !self.takes_edits(cx) {
            return;
        }
        let blocks = self.selected_row_blocks(cx);
        let last_row = self.doc.read(cx).line_count() - 1;
        if (up && blocks.first().is_some_and(|b| b.start == 0)) || (!up && blocks.last().is_some_and(|b| b.end > last_row)) {
            return;
        }
        let mut edits = Vec::new();
        let mut shifts: Vec<(Range<usize>, isize)> = Vec::new();
        for block in &blocks {
            let block_start = self.doc.read(cx).line_start(block.start);
            let block_end = self.doc.read(cx).line_end(block.end - 1);
            let block_text = self.doc.read(cx).slice(block_start..block_end);
            if up {
                let prev_start = self.doc.read(cx).line_start(block.start - 1);
                let prev_text = self.doc.read(cx).line_text(block.start - 1);
                edits.push((prev_start..block_end, format!("{block_text}\n{prev_text}")));
                shifts.push((block_start..block_end + 1, -(prev_text.len() as isize + 1)));
            } else {
                let next_end = self.doc.read(cx).line_end(block.end);
                let next_text = self.doc.read(cx).line_text(block.end);
                edits.push((block_start..next_end, format!("{next_text}\n{block_text}")));
                shifts.push((block_start..block_end + 1, next_text.len() as isize + 1));
            }
        }
        let before = self.selections.clone();
        let selections = before
            .iter()
            .map(|s| {
                let shift = shifts
                    .iter()
                    .find(|(r, _)| r.contains(&s.range().start))
                    .map_or(0, |(_, d)| *d);
                Selection {
                    anchor: (s.anchor as isize + shift) as usize,
                    head: (s.head as isize + shift) as usize,
                }
            })
            .collect();
        self.change_doc(cx, |doc| doc.edit(edits, &before, EditKind::Other));
        self.set_selections(selections, self.primary, cx);
        self.after_edit(cx);
    }

    fn move_line_up(&mut self, _: &MoveLineUp, _: &mut Window, cx: &mut Context<Self>) {
        self.move_lines(true, cx);
    }

    fn move_line_down(&mut self, _: &MoveLineDown, _: &mut Window, cx: &mut Context<Self>) {
        self.move_lines(false, cx);
    }

    fn select_next_occurrence(&mut self, _: &SelectNextOccurrence, _: &mut Window, cx: &mut Context<Self>) {
        self.add_next_occurrence(cx);
    }

    /// From carets, the words at them; then the next occurrence of the
    /// primary selection's text (around the end), as another selection.
    fn add_next_occurrence(&mut self, cx: &mut Context<Self>) {
        let primary = self.primary_selection();
        if primary.is_empty() {
            let selections = self
                .selections
                .iter()
                .map(|s| {
                    let r = word_range(self.doc.read(cx), s.head);
                    Selection { anchor: r.start, head: r.end }
                })
                .collect();
            self.set_selections(selections, self.primary, cx);
            self.occurrence_words = Some(self.selections.clone());
            return;
        }
        let whole_words = self.occurrence_words.as_ref() == Some(&self.selections);
        let doc = self.doc.read(cx);
        let needle = doc.slice(primary.range());
        let from = self.selections.iter().map(|s| s.range().end).max().unwrap_or(0);
        let found = find_occurrence(doc, &needle, from, doc.len(), whole_words)
            .or_else(|| find_occurrence(doc, &needle, 0, from, whole_words))
            .filter(|&i| !self.selections.iter().any(|s| s.range().start == i));
        if let Some(start) = found {
            let mut selections = self.selections.clone();
            selections.push(Selection { anchor: start, head: start + needle.len() });
            let primary = selections.len() - 1;
            self.set_selections(selections, primary, cx);
            if whole_words {
                self.occurrence_words = Some(self.selections.clone());
            }
        }
    }

    fn add_cursor_vertical(&mut self, rows: isize, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_wrap(cx);
        let primary = self.primary_selection();
        let goal = self.goal_x.unwrap_or_else(|| self.x_for_offset(primary.head, window, cx));
        let edge = if rows < 0 {
            self.selections.iter().min_by_key(|s| s.head).copied()
        } else {
            self.selections.iter().max_by_key(|s| s.head).copied()
        }
        .unwrap_or(primary);
        let drow = self.display_row_of(edge.head, cx) as isize + rows;
        if drow < 0 || drow as usize >= self.display_row_count(cx) {
            return;
        }
        let head = self.offset_for_display_row_x(drow as usize, goal, window, cx);
        let mut selections = self.selections.clone();
        selections.push(Selection::cursor(head));
        let primary_ix = selections.len() - 1;
        self.set_selections(selections, primary_ix, cx);
        self.goal_x = Some(goal);
    }

    fn add_cursor_above(&mut self, _: &AddCursorAbove, window: &mut Window, cx: &mut Context<Self>) {
        self.add_cursor_vertical(-1, window, cx);
    }

    fn add_cursor_below(&mut self, _: &AddCursorBelow, window: &mut Window, cx: &mut Context<Self>) {
        self.add_cursor_vertical(1, window, cx);
    }

    fn cancel(&mut self, _: &Cancel, _: &mut Window, cx: &mut Context<Self>) {
        // Escape while dictating here ends it, taking its words back out:
        // asked of the dictation itself, since it listens (or records for a
        // service) before any words come. After this update: it edits this editor.
        let editor = cx.entity();
        if crate::dictation::store(cx).is_some_and(|store| store.read(cx).is_into(&editor)) {
            cx.defer(move |cx| {
                crate::dictation::cancel_into(&editor, cx);
            });
            return;
        }
        // Escape leaves a snippet's stops (and still does the rest below).
        self.snippet = None;
        if self.open_hunk.take().is_some() {
            cx.notify();
            return;
        }
        if self.dismiss_lsp_popovers(cx) || self.dismiss_prediction(cx) {
            return;
        }
        let p = self.primary_selection();
        if self.is_single_line() || (self.selections.len() == 1 && p.is_empty()) {
            // Nothing to collapse: let the parent (find bar, modal) handle Escape.
            cx.propagate();
            return;
        }
        let sel = if self.selections.len() > 1 { p } else { Selection::cursor(p.head) };
        self.set_selections(vec![sel], 0, cx);
    }

    fn copy_text(&self, cx: &App) -> (String, bool) {
        if self.selections.iter().all(|s| s.is_empty()) {
            // Copy whole lines when nothing is selected.
            let mut out = String::new();
            for block in self.selected_row_blocks(cx) {
                let start = self.doc.read(cx).line_start(block.start);
                let end = self.doc.read(cx).line_end(block.end - 1);
                out.push_str(&self.doc.read(cx).slice(start..end));
                out.push('\n');
            }
            (out, true)
        } else {
            let parts: Vec<String> = self.selections.iter().map(|s| self.doc.read(cx).slice(s.range())).collect();
            (parts.join("\n"), false)
        }
    }

    /// `text` for the clipboard. One selection's copy notes how far its
    /// first line was indented, which its text may not show (it's usually
    /// selected from the first word), for `paste` to indent the rest by.
    fn clipboard_item(&self, text: String, whole_lines: bool, cx: &App) -> ClipboardItem {
        match self.selections.as_slice() {
            [s] if !whole_lines && !s.is_empty() => {
                let doc = self.doc.read(cx);
                let line = doc.line_text(doc.row_of(s.range().start));
                let indent = indent_columns(&leading_whitespace(&line), self.tab_size);
                ClipboardItem::new_string_with_json_metadata(text, CopiedIndent { first_line_indent: indent })
            }
            _ => ClipboardItem::new_string(text),
        }
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if self.masked {
            return;
        }
        let (text, whole_lines) = self.copy_text(cx);
        cx.write_to_clipboard(self.clipboard_item(text, whole_lines, cx));
    }

    fn cut(&mut self, _: &Cut, _: &mut Window, cx: &mut Context<Self>) {
        if self.masked {
            return;
        }
        let (text, whole_lines) = self.copy_text(cx);
        cx.write_to_clipboard(self.clipboard_item(text, whole_lines, cx));
        if whole_lines {
            let mut edits = Vec::new();
            for block in self.selected_row_blocks(cx) {
                let start = self.doc.read(cx).line_start(block.start);
                let end = (self.doc.read(cx).line_end(block.end - 1) + 1).min(self.doc.read(cx).len());
                edits.push((start..end, String::new()));
            }
            self.edit_and_remap(edits, EditKind::Other, cx);
        } else {
            self.edit_selections(EditKind::Other, cx, |_, s| (s.range(), String::new(), Some(0)));
        }
    }

    fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = cx.read_from_clipboard() else {
            return;
        };
        let Some(text) = item.text() else {
            return;
        };
        let first_line_indent = item.metadata().and_then(|m| serde_json::from_str::<CopiedIndent>(m).ok()).map(|c| c.first_line_indent);
        self.paste_text(text, first_line_indent, cx);
    }

    /// Pastes `text`; `first_line_indent` is how far its first line was
    /// indented where it was copied, when Kuana copied it.
    fn paste_text(&mut self, text: String, first_line_indent: Option<usize>, cx: &mut Context<Self>) {
        let mut text = crate::encoding::to_lf(text);
        if self.is_single_line() {
            text = text.trim_end_matches('\n').replace('\n', " ");
        }
        let lines: Vec<&str> = text.trim_end_matches('\n').split('\n').collect();
        let n = self.selections.len();
        if n > 1 && lines.len() == n {
            let mut i = 0;
            self.edit_selections(EditKind::Other, cx, |_, s| {
                let t = lines[i].to_string();
                i += 1;
                let len = t.len();
                (s.range(), t, Some(len))
            });
        } else {
            // Lines of code go in as a block, indented to the caret's line.
            let block = !self.is_chromeless() && text.trim_end_matches('\n').contains('\n');
            let (unit, tab_size) = (self.indent_unit.clone(), self.tab_size);
            self.edit_selections(EditKind::Other, cx, |doc, s| {
                let indented = block.then(|| reindent_block(doc, s.range().start, &text, first_line_indent, &unit, tab_size)).flatten();
                let text = indented.unwrap_or_else(|| text.clone());
                let len = text.len();
                (s.range(), text, Some(len))
            });
        }
    }

    fn undo(&mut self, _: &Undo, _: &mut Window, cx: &mut Context<Self>) {
        self.undo_step(cx);
    }

    pub(crate) fn undo_step(&mut self, cx: &mut Context<Self>) {
        let undone = self.change_doc(cx, |doc| doc.undo());
        if let Some(selections) = undone {
            let selections = self.clamp_selections(selections, cx);
            self.set_selections(selections, 0, cx);
            self.schedule_lint(Duration::from_millis(150), cx);
            self.edited(cx);
        }
    }

    fn redo(&mut self, _: &Redo, _: &mut Window, cx: &mut Context<Self>) {
        self.redo_step(cx);
    }

    pub(crate) fn redo_step(&mut self, cx: &mut Context<Self>) {
        let redone = self.change_doc(cx, |doc| doc.redo());
        if let Some(selections) = redone {
            let selections = self.clamp_selections(selections, cx);
            self.set_selections(selections, 0, cx);
            self.schedule_lint(Duration::from_millis(150), cx);
            self.edited(cx);
        }
    }

    fn clamp_selections(&self, selections: Vec<Selection>, cx: &App) -> Vec<Selection> {
        let mut s: Vec<Selection> = selections
            .into_iter()
            .map(|s| Selection { anchor: self.doc.read(cx).clip(s.anchor), head: self.doc.read(cx).clip(s.head) })
            .collect();
        if s.is_empty() {
            s.push(Selection::cursor(0));
        }
        s
    }

    fn show_character_palette(&mut self, _: &ShowCharacterPalette, window: &mut Window, _: &mut Context<Self>) {
        window.show_character_palette();
    }

    // ---- Mouse ---------------------------------------------------------------

    fn scrollbar_geometry(&self, cx: &App) -> Option<(Bounds<Pixels>, Bounds<Pixels>)> {
        if self.excerpt.is_some() {
            return None;
        }
        let l = self.layout.as_ref()?;
        let viewport = l.bounds.size.height;
        let content = l.line_height * self.display_row_count(cx) as f32 + viewport - l.line_height;
        if content <= viewport {
            return None;
        }
        let track = Bounds::new(
            point(l.bounds.right() - px(SCROLLBAR_WIDTH), l.bounds.top()),
            size(px(SCROLLBAR_WIDTH), viewport),
        );
        let thumb_h = (viewport * (viewport / content)).max(px(28.));
        let max_scroll = content - viewport;
        let t = (self.scroll.y / max_scroll).clamp(0., 1.);
        let thumb = Bounds::new(
            // As thin as the lists' (`ui::scrollbar`); the track stays wide for its markers.
            point(track.right() - px(8.), track.top() + (viewport - thumb_h) * t),
            size(px(6.), thumb_h),
        );
        Some((track, thumb))
    }

    /// The horizontal scrollbar's track (along the text's bottom, up to the
    /// vertical one or the minimap) and thumb, when lines are wider than the
    /// view (no soft wrap). Lines count once they've been drawn.
    fn h_scrollbar_geometry(&self, cx: &App) -> Option<(Bounds<Pixels>, Bounds<Pixels>)> {
        let l = self.layout.as_ref()?;
        if self.is_chromeless() || self.wrap.as_ref().is_some_and(|w| w.key.wrap) {
            return None;
        }
        let right = l.bounds.right() - self.right_edge_width(cx);
        let viewport = right - l.text_left;
        // As far as `clamp_scroll` lets it scroll.
        let content = self.max_line_width + l.char_width * 4.;
        if viewport <= px(0.) || content <= viewport {
            return None;
        }
        let track = Bounds::from_corners(point(l.text_left, l.bounds.bottom() - px(SCROLLBAR_WIDTH)), point(right, l.bounds.bottom()));
        let thumb_w = (viewport * (viewport / content)).max(px(28.));
        let t = (self.scroll.x / (content - viewport)).clamp(0., 1.);
        // As thick as the vertical thumb, as far from the edge.
        let thumb = Bounds::new(point(track.left() + (viewport - thumb_w) * t, track.bottom() - px(8.)), size(thumb_w, px(6.)));
        Some((track, thumb))
    }

    fn on_mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus_handle, cx);
        self.sync_wrap(cx);
        let Some(layout) = self.layout.clone() else { return };

        if self.minimap_mouse_down(event.position, cx) {
            return;
        }
        if let Some((track, thumb)) = self.scrollbar_geometry(cx).filter(|_| !self.shows_minimap(cx))
            && track.contains(&event.position)
        {
            if thumb.contains(&event.position) {
                self.scrollbar_drag = Some(event.position.y - thumb.top());
            } else {
                self.scrollbar_drag = Some(thumb.size.height / 2.);
                self.drag_scrollbar_to(event.position.y, cx);
            }
            return;
        }
        if let Some((track, thumb)) = self.h_scrollbar_geometry(cx)
            && track.contains(&event.position)
        {
            if thumb.contains(&event.position) {
                self.h_scrollbar_drag = Some(event.position.x - thumb.left());
            } else {
                self.h_scrollbar_drag = Some(thumb.size.width / 2.);
                self.drag_h_scrollbar_to(event.position.x, cx);
            }
            return;
        }

        // A swatch opens the color picker.
        if let Some(&(bounds, start)) = self.color_hits.iter().find(|(b, _)| b.contains(&event.position))
            && self.open_color_picker(start, bounds, cx)
        {
            return;
        }

        // A pinned line jumps to its definition.
        if let Some(offset) = self.sticky_at(event.position) {
            cx.emit(EditorJumped { from: self.primary_selection().head });
            self.set_selections(vec![Selection::cursor(offset)], 0, cx);
            self.center_on_next_frame = true;
            cx.notify();
            return;
        }

        if !self.is_chromeless() {
            // A ▶ runs its target.
            if event.position.x < layout.bounds.left() + px(5. + RUN_ICON + 4.) {
                let y = event.position.y - layout.bounds.top() + self.scroll.y;
                let (row, seg) = self.line_of_display_row((y / layout.line_height).floor().max(0.) as usize, cx);
                if seg == 0
                    && let Some(target) = self.run_target_at(row, cx)
                {
                    cx.emit(EditorRunEvent { target, debug: false, menu_at: Some(event.position) });
                    return;
                }
                if seg == 0
                    && let Some(at) = self.sql_statement_at(row, cx)
                {
                    cx.emit(EditorRunSql { at });
                    return;
                }
            }
            // A line number sets or clears a breakpoint (in files that can be debugged).
            if let Some(row) = self.breakpoint_row_at(event.position, &layout, cx) {
                self.toggle_breakpoint_at(row, cx);
                return;
            }
            // A code lens runs its command.
            if let Some((_, lens)) = self.lens_hits.iter().find(|(b, _)| b.contains(&event.position)).cloned() {
                self.run_code_lens(lens, cx);
                return;
            }
            // Accept Current / Incoming / Both on a conflict.
            if let Some(&(_, start, resolution)) = self.conflict_hits.iter().find(|(b, _, _)| b.contains(&event.position)) {
                self.resolve_conflict(start, resolution, cx);
                return;
            }
            // The `⋯` placeholder unfolds.
            if let Some(&(_, start)) = self.fold_pills.iter().find(|(b, _)| b.contains(&event.position)) {
                self.folds.unfold_where(|f| f.start == start);
                cx.notify();
                return;
            }
            // The fold arrow toggles its region.
            let arrow_right = layout.bounds.left() + layout.gutter_width - px(FOLD_ZONE_RIGHT);
            if event.position.x <= arrow_right + px(2.) && event.position.x >= arrow_right - px(FOLD_ICON + 4.) {
                let y = event.position.y - layout.bounds.top() + self.scroll.y;
                let (row, seg) = self.line_of_display_row((y / layout.line_height).floor().max(0.) as usize, cx);
                if seg == 0 && (self.fold_under(row, cx).is_some() || self.fold_regions(cx).iter().any(|r| r.start == row)) {
                    self.toggle_fold_at(row, cx);
                    return;
                }
            }
        }

        // Clicking a change marker in the gutter toggles its popover.
        let bar_x = layout.bounds.left() + layout.gutter_width - px(GIT_BAR_OFFSET);
        if !self.is_chromeless() && (event.position.x - bar_x).abs() < px(6.) {
            let y = event.position.y - layout.bounds.top() + self.scroll.y;
            let row_f = y / layout.line_height;
            if let Some(ix) = self.hunk_at(row_f, cx) {
                self.open_hunk = if self.open_hunk == Some(ix) { None } else { Some(ix) };
                cx.notify();
                return;
            }
        }
        self.open_hunk = None;
        self.dismiss_lsp_popovers(cx);

        let offset = self.offset_for_position(event.position, window, cx);
        let in_gutter = event.position.x < layout.bounds.left() + layout.gutter_width;
        // ⌘-click (Ctrl-click elsewhere): Go to Declaration.
        if event.modifiers.secondary(cx) && !in_gutter && event.click_count == 1 && !self.is_chromeless() {
            // Focus may go to the declaration's file, and ⌘ up with it.
            self.link_word(None, cx);
            self.set_selections(vec![Selection::cursor(offset)], 0, cx);
            self.navigate_from(offset, cx);
            return;
        }
        let (mode, unit) = if in_gutter || event.click_count >= 3 {
            (DragMode::Line, self.line_range(offset, cx))
        } else if event.click_count == 2 {
            (DragMode::Word, word_range(self.doc.read(cx), offset))
        } else {
            (DragMode::Char, offset..offset)
        };

        if event.modifiers.shift && event.modifiers.alt && !in_gutter && !self.is_single_line() {
            // Alt+Shift+click: a box from the caret to here (VS Code).
            let head = self.primary_selection().head;
            let from = (self.doc.read(cx).row_of(head), self.display_column_of(head, cx));
            self.drag = Some(Drag { mode: DragMode::Char, origin: head..head, column_from: Some(from) });
            self.select_box(from, event.position, cx);
        } else if event.modifiers.shift {
            let p = self.primary_selection();
            let head = if offset < p.anchor { unit.start } else { unit.end };
            let mut selections = self.selections.clone();
            selections[self.primary] = Selection { anchor: p.anchor, head };
            self.set_selections(selections, self.primary, cx);
            self.drag = Some(Drag { mode, origin: p.anchor..p.anchor, column_from: None });
        } else {
            let sel = Selection { anchor: unit.start, head: unit.end };
            if event.modifiers.alt {
                let mut selections = self.selections.clone();
                selections.push(sel);
                let ix = selections.len() - 1;
                self.set_selections(selections, ix, cx);
            } else {
                self.set_selections(vec![sel], 0, cx);
            }
            // Alt+drag selects a box (JetBrains); Alt+click alone adds a caret.
            let column_from = (event.modifiers.alt && mode == DragMode::Char && !in_gutter && !self.is_single_line())
                .then(|| (self.doc.read(cx).row_of(offset), self.column_at_x(event.position.x)));
            self.drag = Some(Drag { mode, origin: unit, column_from });
        }
        self.goal_x = None;
        self.autoscroll = false;
        self.restart_blink(window, cx);
    }

    /// The display column (tabs expanded) nearest to a window x.
    fn column_at_x(&self, x: Pixels) -> usize {
        let Some(layout) = self.layout.as_ref() else { return 0 };
        ((x - layout.text_left + self.scroll.x) / layout.char_width).round().max(0.) as usize
    }

    fn display_column_of(&self, offset: usize, cx: &App) -> usize {
        let row = self.doc.read(cx).row_of(offset);
        let start = self.doc.read(cx).line_start(row);
        DisplayLine::new(&self.doc.read(cx).line_text(row), self.tab_size).to_display(offset - start)
    }

    /// Column (box) selection: on every line from `from`'s row to the one
    /// under `to`, the same columns. Lines too short for a box that has width
    /// are skipped; a zero-width box puts a caret on each line.
    fn select_box(&mut self, from: (usize, usize), to: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(layout) = self.layout.as_ref() else { return };
        let y = to.y - layout.bounds.top() + self.scroll.y;
        let drow = ((y / layout.line_height).floor().max(0.) as usize).min(self.display_row_count(cx).saturating_sub(1));
        let row = self.line_of_display_row(drow, cx).0.min(self.doc.read(cx).line_count() - 1);
        let col = self.column_at_x(to.x);
        let (left, right) = (from.1.min(col), from.1.max(col));
        let rows: Vec<usize> = if row >= from.0 { (from.0..=row).collect() } else { (row..=from.0).rev().collect() };
        let mut selections = Vec::new();
        for r in rows.into_iter().filter(|&r| !self.row_hidden(r)) {
            let text = self.doc.read(cx).line_text(r);
            let dl = DisplayLine::new(&text, self.tab_size);
            if left > dl.text.len() && right > left {
                continue;
            }
            let start = self.doc.read(cx).line_start(r);
            let (a, b) = (start + dl.to_buffer(from.1), start + dl.to_buffer(col));
            selections.push(Selection { anchor: a, head: b });
        }
        if selections.is_empty() {
            let start = self.doc.read(cx).line_start(from.0);
            selections.push(Selection::cursor(start + DisplayLine::new(&self.doc.read(cx).line_text(from.0), self.tab_size).to_buffer(from.1)));
        }
        let primary = selections.len() - 1;
        self.set_selections(selections, primary, cx);
    }

    /// The row whose line number is at `position`, where clicks set breakpoints.
    fn breakpoint_row_at(&self, position: Point<Pixels>, layout: &LayoutSnapshot, cx: &App) -> Option<usize> {
        self.can_break(cx).then(|| self.line_number_row_at(position, layout, cx)).flatten()
    }

    /// The row whose line number is at `position`.
    fn line_number_row_at(&self, position: Point<Pixels>, layout: &LayoutSnapshot, cx: &App) -> Option<usize> {
        let number_right = layout.bounds.left() + layout.gutter_width - px(FOLD_ZONE_RIGHT + 18.);
        if self.mode != EditorMode::Full || position.x < layout.bounds.left() + px(5. + RUN_ICON + 4.) || position.x > number_right + px(4.) {
            return None;
        }
        let y = position.y - layout.bounds.top() + self.scroll.y;
        let (row, seg) = self.line_of_display_row((y / layout.line_height).floor().max(0.) as usize, cx);
        (seg == 0 && row < self.doc.read(cx).line_count()).then_some(row)
    }

    /// Right-click: place the caret (unless clicking inside a selection, so
    /// Cut/Copy apply to it) and ask the workspace for the context menu. On
    /// a line number, the line's menu (breakpoints, bookmarks) instead.
    fn on_right_mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.mode != EditorMode::Full {
            return;
        }
        window.focus(&self.focus_handle, cx);
        self.sync_wrap(cx);
        self.open_hunk = None;
        if let Some(layout) = self.layout.clone()
            && let Some(row) = self.line_number_row_at(event.position, &layout, cx).filter(|_| self.can_break(cx) || self.can_bookmark(cx))
        {
            cx.emit(EditorBreakpointMenu { row, position: event.position });
            return;
        }
        let offset = self.offset_for_position(event.position, window, cx);
        let inside = self.selections.iter().any(|s| !s.is_empty() && s.range().contains(&offset));
        if !inside {
            self.set_selections(vec![Selection::cursor(offset)], 0, cx);
            self.goal_x = None;
        }
        self.restart_blink(window, cx);
        cx.emit(EditorContextMenu(event.position));
    }

    pub fn soft_wrap(&self) -> bool {
        self.soft_wrap
    }

    /// Whether the caret is on a changed (git) line, for Rollback Lines.
    pub fn has_change_at_cursor(&self, cx: &App) -> bool {
        self.current_hunk(cx).is_some()
    }

    /// Whether the change at the caret is staged (`None`: no change there).
    pub fn change_at_cursor_staged(&self, cx: &App) -> Option<bool> {
        self.current_hunk(cx).map(|i| self.hunk_staged.get(i).copied().unwrap_or(false))
    }

    /// Whether the caret is in a merge conflict (as of the last frame).
    pub fn has_conflict_at_cursor(&self, cx: &App) -> bool {
        let row = self.doc.read(cx).row_of(self.primary_selection().head);
        self.conflicts.current(&self.doc.read(cx).version()).is_some_and(|c| c.iter().any(|c| c.rows().contains(&row)))
    }

    fn line_range(&self, offset: usize, cx: &App) -> Range<usize> {
        let row = self.doc.read(cx).row_of(offset);
        let start = self.doc.read(cx).line_start(row);
        let end = (self.doc.read(cx).line_end(row) + 1).min(self.doc.read(cx).len());
        start..end
    }

    fn drag_scrollbar_to(&mut self, y: Pixels, cx: &mut Context<Self>) {
        if self.shows_minimap(cx) {
            if let Some(grab) = self.scrollbar_drag {
                self.drag_minimap_to(y, grab, cx);
            }
            return;
        }
        let (Some(grab), Some((track, thumb)), Some(l)) = (self.scrollbar_drag, self.scrollbar_geometry(cx), self.layout.as_ref()) else {
            return;
        };
        let viewport = l.bounds.size.height;
        let content = l.line_height * self.display_row_count(cx) as f32 + viewport - l.line_height;
        let range = track.size.height - thumb.size.height;
        if range <= px(0.) {
            return;
        }
        let t = ((y - grab - track.top()) / range).clamp(0., 1.);
        self.scroll.y = (content - viewport) * t;
        cx.notify();
    }

    fn drag_h_scrollbar_to(&mut self, x: Pixels, cx: &mut Context<Self>) {
        let (Some(grab), Some((track, thumb)), Some(l)) = (self.h_scrollbar_drag, self.h_scrollbar_geometry(cx), self.layout.as_ref()) else {
            return;
        };
        let content = self.max_line_width + l.char_width * 4.;
        let range = track.size.width - thumb.size.width;
        if range <= px(0.) {
            return;
        }
        let t = ((x - grab - track.left()) / range).clamp(0., 1.);
        self.scroll.x = (content - track.size.width) * t;
        cx.notify();
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.pressed_button != Some(MouseButton::Left) {
            self.drag = None;
            self.scrollbar_drag = None;
            self.h_scrollbar_drag = None;
            let over_gutter = !self.is_chromeless()
                && self.layout.as_ref().is_some_and(|l| {
                    l.bounds.contains(&event.position) && event.position.x < l.bounds.left() + l.gutter_width
                });
            if over_gutter != self.gutter_hovered {
                self.gutter_hovered = over_gutter;
                cx.notify();
            }
            // The pinned lines aren't the code under them, and block rows
            // (code lenses) aren't the line above.
            if self.sticky_at(event.position).is_some()
                || self.on_block_row(event.position)
                || self.minimap_geometry(cx).is_some_and(|g| g.bounds.contains(&event.position))
            {
                self.pointer_left(window, cx);
            } else {
                self.hover_at(event.position, window, cx);
            }
            self.update_link(event.position, event.modifiers.secondary(cx), window, cx);
        }
        // With the button down, `on_mouse_drag` (heard window-wide).
    }

    /// Whether a drag the editor follows is on: a selection, a scrollbar.
    fn dragging(&self) -> bool {
        self.drag.is_some() || self.scrollbar_drag.is_some() || self.h_scrollbar_drag.is_some()
    }

    /// The pointer moved with the left button down during a drag, wherever
    /// it is: over other views or out of the window, a selection keeps
    /// following it and scrolling (GPUI repeats the last move every 16 ms
    /// while the button is down, so a still pointer past an edge scrolls on).
    fn on_mouse_drag(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.scrollbar_drag.is_some() {
            self.drag_scrollbar_to(event.position.y, cx);
            return;
        }
        if self.h_scrollbar_drag.is_some() {
            self.drag_h_scrollbar_to(event.position.x, cx);
            return;
        }
        let Some(drag) = self.drag.as_ref() else { return };
        let (mode, origin, column_from) = (drag.mode, drag.origin.clone(), drag.column_from);
        self.sync_wrap(cx);
        self.drag_scroll(event.position, cx);
        if let Some(from) = column_from {
            let row = self.doc.read(cx).row_of(self.offset_for_position(event.position, window, cx));
            // Still on the spot it started: an Alt+click, not a box yet.
            if (row, self.column_at_x(event.position.x)) != from {
                self.select_box(from, event.position, cx);
            }
            // Only the drag scrolls (see below).
            self.autoscroll = false;
            return;
        }
        let offset = self.offset_for_position(event.position, window, cx);
        let unit = match mode {
            DragMode::Char => offset..offset,
            DragMode::Word => word_range(self.doc.read(cx), offset),
            DragMode::Line => self.line_range(offset, cx),
        };
        let sel = if offset < origin.start {
            Selection { anchor: origin.end, head: unit.start }
        } else {
            Selection { anchor: origin.start, head: unit.end.max(origin.end) }
        };
        let mut selections = self.selections.clone();
        selections[self.primary] = sel;
        self.set_selections(selections, self.primary, cx);
        // Only the drag scrolls, as in Zed: autoscroll would pull a caret
        // under a pointer past the edge back inside it, against the drag
        // (the view flickered between the two).
        self.autoscroll = false;
    }

    /// Dragging a selection near or past the text's edges scrolls that way,
    /// the further out the faster, a step per pointer move (as in Zed): up
    /// and down within a row of the top and bottom, sideways within
    /// `DRAG_SCROLL_MARGIN` columns of the left and right.
    fn drag_scroll(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(l) = self.layout.as_ref() else { return };
        let past = |d: Pixels| (d / px(1.)).powf(1.2);
        let margin = l.line_height.min(l.bounds.size.height / 3.);
        let (top, bottom) = (l.bounds.top() + margin, l.bounds.bottom() - margin);
        let rows = if position.y < top {
            -(past(top - position.y) / 100.).min(3.)
        } else if position.y > bottom {
            (past(position.y - bottom) / 100.).min(3.)
        } else {
            0.
        };
        let right_edge = l.bounds.right() - if self.is_single_line() { px(0.) } else { self.right_edge_width(cx) };
        let margin = (l.char_width * DRAG_SCROLL_MARGIN).min((right_edge - l.text_left) / 3.).max(px(0.));
        let (left, right) = (l.text_left + margin, right_edge - margin);
        let columns = if position.x < left {
            -past(left - position.x) / 300.
        } else if position.x > right {
            past(position.x - right) / 300.
        } else {
            0.
        };
        if rows == 0. && columns == 0. {
            return;
        }
        let before = self.scroll;
        self.scroll.y += l.line_height * rows;
        self.scroll.x += l.char_width * columns;
        self.clamp_scroll(cx);
        if self.scroll != before {
            cx.notify();
        }
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.drag.take().is_some() {
            self.vim_after_mouse(cx);
        }
        self.scrollbar_drag = None;
        self.h_scrollbar_drag = None;
    }

    fn on_scroll(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let line_height = self.layout.as_ref().map_or(px(20.), |l| l.line_height);
        let mut delta = event.delta.pixel_delta(line_height);
        // Shift turns a mouse wheel sideways (where the system doesn't already).
        if event.modifiers.shift && delta.x == px(0.) {
            delta = point(delta.y, px(0.));
        }
        // Lock to the dominant axis to avoid diagonal jitter on trackpads.
        if delta.x.abs() > delta.y.abs() {
            delta.y = px(0.);
        } else {
            delta.x = px(0.);
        }
        if self.excerpt.is_some() {
            // The view around it scrolls up and down.
            if delta.x == px(0.) {
                return;
            }
            cx.stop_propagation();
        }
        self.scroll.y -= delta.y;
        self.scroll.x -= delta.x;
        self.clamp_scroll(cx);
        // The word moved away from the pointer; the next move finds the new one.
        self.link_word(None, cx);
        self.lsp.hover = None;
        cx.notify();
    }

    fn clamp_scroll(&mut self, cx: &App) {
        let Some(l) = self.layout.as_ref() else { return };
        // An excerpt shows all its rows; the view around it scrolls.
        let max_y = if self.excerpt.is_some() { px(0.) } else { l.line_height * (self.display_row_count(cx).saturating_sub(1)) as f32 };
        self.scroll.y = self.scroll.y.clamp(px(0.), max_y.max(px(0.)));
        if self.wrap.as_ref().is_some_and(|w| w.key.wrap) {
            self.scroll.x = px(0.);
            return;
        }
        let text_width = l.bounds.right() - l.text_left - self.right_edge_width(cx);
        let max_x = (self.max_line_width + l.char_width * 4. - text_width).max(px(0.));
        self.scroll.x = self.scroll.x.clamp(px(0.), max_x);
    }

    // ---- Frame layout ------------------------------------------------------------

    fn layout_frame(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) -> FrameLayout {
        let theme = Theme::get(cx).clone();
        let focused = self.focus_handle.is_focused(window) && window.is_window_active();
        // Text fields skip the code chrome; only one-line fields center vertically.
        let single = self.is_chromeless();
        let font_size = self.font_size(cx);
        let line_height = self.line_height(cx);
        let editor_font = self.editor_font(cx);
        // Single-line fields center their one row vertically.
        let top = if self.is_single_line() {
            bounds.top() + ((bounds.size.height - line_height) / 2.).max(px(0.))
        } else {
            bounds.top()
        };
        let text_system = window.text_system().clone();
        let font_id = text_system.resolve_font(&editor_font);
        let char_width = text_system
            .advance(font_id, font_size, 'm')
            .map(|s| s.width)
            .unwrap_or(font_size * 0.6);

        let line_count = self.doc.read(cx).line_count();
        let digits = line_count.to_string().len().max(3);
        // Diagnostic dot, numbers (not in Zen mode, unless it keeps them), fold arrow, git bar.
        let numbers_width = if self.shows_line_numbers() { char_width * digits as f32 } else { px(0.) };
        let gutter_width = if single { px(0.) } else { numbers_width + px(58.) };
        let text_bounds = Bounds::from_corners(
            point(bounds.left() + gutter_width, bounds.top()),
            bounds.bottom_right(),
        );
        let text_left = text_bounds.left() + if single { px(0.) } else { px(TEXT_PADDING) };
        let rows_per_page = ((bounds.size.height / line_height).floor() as usize).saturating_sub(2).max(1);
        let wrap_width = (bounds.right() - text_left - if single { char_width } else { self.right_edge_width(cx) + char_width })
            .max(char_width * 10.);

        self.layout = Some(LayoutSnapshot {
            bounds,
            text_left,
            line_height,
            char_width,
            gutter_width,
            rows_per_page,
            wrap_width,
        });
        self.sync_wrap(cx);
        let wrapping = self.wrap.as_ref().is_some_and(|w| w.key.wrap);

        // Keep the primary cursor visible after keyboard navigation.
        if std::mem::take(&mut self.reveal_primary) {
            let drow = self.display_row_of(self.primary_selection().head, cx) as f32;
            let visible = self.scroll.y..self.scroll.y + bounds.size.height - line_height;
            if !visible.contains(&(line_height * drow)) {
                self.center_on_next_frame = true;
            } else {
                self.autoscroll = true;
            }
        }
        if let Some(line) = self.scroll_to_line.take().filter(|_| !single) {
            // A view placed by its top line (a restored tab's, a split's),
            // wherever its caret is.
            self.scroll.y = line_height * self.rows_start(line) as f32;
            self.center_on_next_frame = false;
            self.autoscroll = false;
        } else if std::mem::take(&mut self.center_on_next_frame) && !single {
            let drow = self.display_row_of(self.primary_selection().head, cx);
            self.scroll.y = (line_height * drow as f32 - bounds.size.height / 3.).max(px(0.));
            self.scroll.x = px(0.);
        } else if std::mem::take(&mut self.autoscroll) {
            let head = self.primary_selection().head;
            let drow = self.display_row_of(head, cx);
            let margin = line_height * 3.;
            let top = line_height * drow as f32;
            let viewport = bounds.size.height;
            // Pinned lines cover the top; keep the caret below them.
            let top_margin = margin + line_height * self.sticky_rows.len() as f32;
            if top - top_margin < self.scroll.y {
                self.scroll.y = (top - top_margin).max(px(0.));
            } else if top + line_height + margin > self.scroll.y + viewport {
                self.scroll.y = top + line_height + margin - viewport;
            }
            if !wrapping {
                let x = self.x_for_offset(head, window, cx);
                let text_width = bounds.right() - text_left - if single { px(0.) } else { self.right_edge_width(cx) };
                if x < self.scroll.x + char_width * 2. {
                    self.scroll.x = (x - char_width * 4.).max(px(0.));
                } else if x > self.scroll.x + text_width - char_width * 3. {
                    self.scroll.x = x - text_width + char_width * 6.;
                }
            }
        }
        self.clamp_scroll(cx);

        // Visible display rows, and the buffer lines they show.
        let display_rows = self.display_row_count(cx);
        if self.mode == EditorMode::MultiLine && self.drawn_rows != display_rows {
            // A field that grows with its text is sized by them: its view
            // hears right after this frame (not while it's being drawn).
            self.drawn_rows = display_rows;
            let this = cx.entity();
            cx.defer(move |cx| this.update(cx, |_, cx| cx.notify()));
        }
        let mut first_drow = (self.scroll.y / line_height).floor() as usize;
        let mut visible_rows = (bounds.size.height / line_height).ceil() as usize + 1;
        if self.excerpt.is_some() {
            // A long excerpt in a scrolled view: only its rows in the view.
            self.note_excerpt_rows(cx);
            let clip = window.content_mask().bounds;
            first_drow = ((clip.top() - bounds.top()).max(px(0.)) / line_height).floor() as usize;
            visible_rows = ((clip.bottom().min(bounds.bottom()) - bounds.top() - line_height * first_drow as f32).max(px(0.)) / line_height).ceil() as usize + 1;
        }
        let last_drow = (first_drow + visible_rows).min(display_rows);
        let first_drow = first_drow.min(last_drow);
        let first_row = self.line_of_display_row(first_drow, cx).0;
        let last_row = if last_drow == 0 { 0 } else { (self.line_of_display_row(last_drow - 1, cx).0 + 1).min(line_count) };
        // The bytes on screen: a long line's only on its rows on screen.
        let range_start = self.doc.read(cx).line_start(first_row) + self.shown_columns(first_row, first_drow, last_drow, cx).start;
        let range_end = if last_row == 0 {
            0
        } else {
            self.doc.read(cx).line_start(last_row - 1) + self.shown_columns(last_row - 1, first_drow, last_drow, cx).end
        };
        if !single {
            // Inlay hints and lens titles are asked for by what's in view.
            self.lsp_view(first_row..last_row, cx);
        }
        self.fold_pills.clear();
        // Fold arrows show for folded headers, and for every foldable line
        // while the pointer is over the gutter.
        let fold_regions = (!single && (self.gutter_hovered || !self.folds.is_empty())).then(|| self.shown_fold_regions(cx));
        let run_rows = if single { Arc::default() } else { self.shown_run_rows(cx) };
        let conflicts = if single { Arc::new(Vec::new()) } else { self.shown_conflicts(cx) };
        let debug_row = self.doc.read(cx).debug_row();
        self.conflict_hits.clear();
        self.color_hits.clear();
        let highlights = self.visible_highlights(first_drow, last_drow, first_row, last_row, cx);
        // Bracket pairs around carets: the first few, or with many, the first on screen.
        let brackets: Vec<Range<usize>> = if focused && !single {
            let pool = if self.selections.len() <= 8 { &self.selections[..] } else { self.selections_touching(range_start..=range_end) };
            let heads = pool.iter().filter(|s| s.is_empty()).take(8).map(|s| s.head).collect();
            self.bracket_pairs(heads, cx).iter().filter(|r| (range_start..=range_end).contains(&r.start)).cloned().collect()
        } else {
            Vec::new()
        };
        // The diagnostics on screen (sorted by start), without walking the
        // ones before them.
        self.reach.update(self.doc.read(cx));
        let diagnostics: Vec<&lint::Diagnostic> = self.reach.find(&self.doc.read(cx).diagnostics, range_start..=range_end);
        // Per line with problems: its worst one and how many start on it.
        let row_problems = if single { Arc::default() } else { self.row_problems(cx) };
        // Paused in the debugger: values after the lines of the paused function.
        let debug_values = if single { Arc::default() } else { self.debug_value_rows(cx) };
        let colors_shown = self.colors_on(cx) && !self.doc.read(cx).colors().is_empty();

        let mut frame = FrameLayout {
            text_bounds,
            line_height,
            ..Default::default()
        };
        // Rulers: full-height guides at fixed columns.
        if !single {
            for &col in &self.file_settings.rulers {
                let x = text_left - self.scroll.x + char_width * col as f32;
                if x >= text_bounds.left() && x <= text_bounds.right() {
                    frame.guides.push(fill(Bounds::new(point(x, text_bounds.top()), size(px(1.), text_bounds.size.height)), theme.indent_guide));
                }
            }
        }
        let show_whitespace = if single { ShowWhitespace::None } else { self.file_settings.show_whitespace };
        let whitespace_color = Hsla::from(theme.text_dim).alpha(0.55);
        let ui_font = font(theme.ui_font.clone());

        let tab_size = self.tab_size;
        // Guides at each indent level of the file's own style.
        let guide_step = if self.indent_unit == "\t" { tab_size } else { self.indent_unit.len().max(1) };
        // Indentation (in columns) for indent guides; None for blank lines.
        let indents: Vec<Option<usize>> = (first_row..last_row)
            .map(|row| match self.leading_whitespace(row, cx) {
                (_, true) => None,
                (indent, false) => Some(indent),
            })
            .collect();

        // Block rows, in the gaps the display map leaves above their lines.
        self.lens_hits.clear();
        // The line whose problems show in full under it (no hint at its end then).
        let mut problems_row = None;
        let blocks = if self.wrap.is_some() { self.blocks(cx) } else { Arc::default() };
        if let Some(map) = self.wrap.as_ref() {
            let mut lens_hits = Vec::new();
            let mut used: HashMap<usize, usize> = HashMap::new();
            let run = |text: &str, font: Font, color: Hsla| TextRun { len: text.len(), font, color, background_color: None, underline: None, strikethrough: None };
            // Only the blocks of lines on screen (blocks after the last line
            // too, at the end): they're sorted by line.
            let first_line = map.line_at(first_drow);
            let last_line = if last_drow >= display_rows { usize::MAX } else { map.line_at(last_drow.saturating_sub(1)) };
            let shown = blocks.partition_point(|b| b.line < first_line);
            for block in blocks[shown..].iter().take_while(|b| b.line <= last_line) {
                // A fold hides the blocks above the lines it hides (no rows
                // for them in the map; drawn, they'd cover the lines below).
                if block.line < line_count && map.hidden(block.line) {
                    continue;
                }
                let offset = used.entry(block.line).or_insert(0);
                let start = map.block_start(block.line) + *offset;
                *offset += block.rows();
                let visible = |drow: usize| (first_drow..last_drow).contains(&drow);
                let y_of = |drow: usize| top + line_height * drow as f32 - self.scroll.y;
                match &block.kind {
                    BlockKind::Deleted(lines) => {
                        let tint = Hsla::from(theme.git_deleted);
                        for (i, line) in lines.iter().enumerate().filter(|(i, _)| visible(start + i)) {
                            let y = y_of(start + i);
                            frame.backgrounds.push(fill(Bounds::from_corners(point(bounds.left(), y), point(bounds.right(), y + line_height)), tint.alpha(0.12)));
                            let text = DisplayLine::new(line, self.tab_size).text;
                            let shaped = text_system.shape_line(SharedString::from(text.clone()), font_size, &[run(&text, editor_font.clone(), theme.text_muted.into())], None);
                            frame.lines.push((point(text_left - self.scroll.x, y), shaped));
                            let minus = text_system.shape_line("−".into(), font_size, &[run("−", editor_font.clone(), tint)], None);
                            frame.numbers.push((point(text_left - char_width * 2., y), minus));
                        }
                    }
                    BlockKind::Prediction(lines) => {
                        for (i, line) in lines.iter().enumerate().filter(|(i, _)| visible(start + i)) {
                            let text = DisplayLine::new(line, self.tab_size).text;
                            let shaped = text_system.shape_line(SharedString::from(text.clone()), font_size, &[run(&text, editor_font.clone(), theme.text_dim.into())], None);
                            frame.lines.push((point(text_left - self.scroll.x, y_of(start + i)), shaped));
                        }
                    }
                    BlockKind::Lenses(lenses) if visible(start) => {
                        // Lined up with the line's text, smaller, like a caption.
                        let y = y_of(start);
                        let indent = self.leading_whitespace(block.line.min(line_count.saturating_sub(1)), cx).0;
                        let caption = font_size * 0.85;
                        let mut x = text_left - self.scroll.x + char_width * indent as f32;
                        // One still without its title keeps its row empty until it comes.
                        for (i, lens) in lenses.iter().filter(|l| l.unresolved.is_none()).enumerate() {
                            if i > 0 {
                                let bar = text_system.shape_line(" | ".into(), caption, &[run(" | ", ui_font.clone(), Hsla::from(theme.text_dim).alpha(0.6))], None);
                                let width = bar.width;
                                frame.lines.push((point(x, y + (line_height - caption) / 4.), bar));
                                x += width;
                            }
                            let title = text_system.shape_line(lens.title.clone().into(), caption, &[run(&lens.title, ui_font.clone(), theme.text_dim.into())], None);
                            let hit = Bounds::new(point(x, y), size(title.width, line_height));
                            lens_hits.push((hit, lens.clone()));
                            frame.lens_bounds.push(hit);
                            x += title.width;
                            frame.lines.push((point(hit.left(), y + (line_height - caption) / 4.), title));
                        }
                    }
                    BlockKind::Lenses(_) => {}
                    BlockKind::Problems { of, rows } => {
                        // Under the caret line, in the hint's colors, lined up with its text.
                        let indent = self.leading_whitespace(*of, cx).0;
                        let msg_size = px(theme.ui_font_size - 0.5);
                        for (i, (severity, text)) in rows.iter().enumerate().filter(|(i, _)| visible(start + i)) {
                            let y = y_of(start + i);
                            let color = severity_color(&theme, *severity);
                            frame.backgrounds.push(fill(
                                Bounds::from_corners(point(bounds.left() + gutter_width, y), point(bounds.right(), y + line_height)),
                                color.alpha(0.07),
                            ));
                            let shaped = text_system.shape_line(SharedString::from(text.clone()), msg_size, &[run(text, ui_font.clone(), color.alpha(0.9))], None);
                            frame.lines.push((point(text_left - self.scroll.x + char_width * indent as f32, y + (line_height - msg_size) / 4.), shaped));
                        }
                    }
                }
            }
            self.lens_hits = lens_hits;
        }
        // The caret line's problems show in full under it, on screen or not.
        if let (Some(map), Some((line, of))) = (self.wrap.as_ref(), self.blocks_cache.as_ref().and_then(|c| c.problems))
            && !(line < line_count && map.hidden(line))
        {
            problems_row = Some(of);
        }

        let mut hl_ix = 0;
        // TODO items in comments (see `crate::todo`), colored to the comment's end.
        let todo_regex = if single { None } else { crate::todo::regex(&Settings::get(cx).todo_patterns()) };
        let block_close = self.doc.read(cx).language.block_comment().map(|(_, close)| close.trim());
        for row in first_row..last_row {
            if self.row_hidden(row) {
                continue;
            }
            let row_first_drow = self.first_display_row(row);
            let (line_start, line_end) = (self.doc.read(cx).line_start(row), self.doc.read(cx).line_end(row));
            // This line's rows on screen.
            let breaks_count = self.line_breaks(row).len();
            // Side by side, a long line's segments share its one row.
            let side_by_side = self.side_by_side() && breaks_count > 0;
            let row_count = if side_by_side { 1 } else { breaks_count + 1 };
            if row_first_drow + row_count <= first_drow || row_first_drow >= last_drow {
                continue;
            }
            let shown = self.shown_segments(row, first_drow, last_drow, cx);
            let (seg_lo, seg_hi) = (*shown.start(), (*shown.end()).min(breaks_count));
            let segs = Segments::new(self.line_breaks(row), seg_lo..=seg_hi);
            // The part of the line laid out: all of it, or a long line's rows
            // on screen; its buffer text, from column `part.start`.
            let (text, dl) = self.display_part(row, seg_lo..=seg_hi, cx);
            let part = dl.columns();
            let (part_start, part_end) = (line_start + part.start, line_start + part.end);
            let col_of = |offset: usize| offset.saturating_sub(line_start).clamp(part.start, part.end);

            // Build styled runs from highlight spans and diagnostics.
            while hl_ix < highlights.len() && highlights[hl_ix].0.end <= part_start {
                hl_ix += 1;
            }
            let mut cuts: Vec<usize> = vec![part.start, part.end];
            for (r, _) in highlights[hl_ix..].iter().take_while(|(r, _)| r.start < part_end) {
                cuts.push(col_of(r.start));
                cuts.push(col_of(r.end));
            }
            let row_diags: Vec<&&lint::Diagnostic> = diagnostics
                .iter()
                .filter(|d| d.range.start <= part_end && d.range.end > part_start)
                .collect();
            for d in &row_diags {
                cuts.push(col_of(d.range.start));
                cuts.push(col_of(d.range.end));
            }
            if let Some(link) = self.lsp.link.as_ref().filter(|l| l.start < part_end && l.end > part_start) {
                cuts.push(col_of(link.start));
                cuts.push(col_of(link.end));
            }
            // Text being composed (an input method's, words being dictated).
            let marked = self.marked_range.clone().filter(|m| m.start < part_end && m.end > part_start);
            if let Some(m) = &marked {
                cuts.push(col_of(m.start));
                cuts.push(col_of(m.end));
            }
            let todos = match &todo_regex {
                Some(regex) => todo_ranges(regex, &highlights[hl_ix..], part_start..part_end, block_close, self.doc.read(cx).rope()),
                None => Vec::new(),
            };
            for r in &todos {
                cuts.push(col_of(r.start));
                cuts.push(col_of(r.end));
            }
            cuts.sort_unstable();
            cuts.dedup();

            let mut runs = Vec::with_capacity(cuts.len());
            let mut h = hl_ix;
            for w in cuts.windows(2) {
                let (s, e) = (w[0], w[1]);
                let abs = line_start + s;
                while h < highlights.len() && highlights[h].0.end <= abs {
                    h += 1;
                }
                let kind = highlights
                    .get(h)
                    .filter(|(r, _)| r.start <= abs && abs < r.end)
                    .map(|(_, k)| *k)
                    .unwrap_or_default();
                let mut run_font = editor_font.clone();
                if kind.base() == crate::syntax::Highlight::Comment && theme.italic_comments {
                    run_font.style = FontStyle::Italic;
                }
                let here = || row_diags.iter().filter(|d| d.range.start <= abs && abs < d.range.end);
                // Unused code (a server's `Unnecessary` tag) is faded, and
                // underlined only when it's a problem, as in Zed.
                let severity = here().filter(|d| !d.unnecessary || d.severity.is_problem()).map(|d| d.severity).min();
                let faded = here().any(|d| d.unnecessary);
                let len = dl.to_display(e) - dl.to_display(s);
                if len == 0 {
                    continue;
                }
                // ⌘/Ctrl-hover link: a plain underline, like the terminal's links.
                let linked = self.lsp.link.as_ref().is_some_and(|l| l.start <= abs && abs < l.end);
                let composing = marked.as_ref().is_some_and(|m| m.start <= abs && abs < m.end);
                let underline = if composing {
                    // Composed text is underlined until it's committed, as macOS shows it.
                    Some(UnderlineStyle { thickness: px(1.), color: Some(theme.text_dim.into()), wavy: false })
                } else if linked {
                    Some(UnderlineStyle { thickness: px(1.), color: Some(theme.accent.into()), wavy: false })
                } else if let Some(sev) = severity {
                    Some(UnderlineStyle { thickness: px(1.), color: Some(severity_color(&theme, sev)), wavy: true })
                } else {
                    // A mutable variable (semantic tokens), as VS Code and JetBrains underline it.
                    semantic::is_mutable(kind).then(|| UnderlineStyle { thickness: px(1.), color: Some(theme.highlight_color(kind).alpha(0.6)), wavy: false })
                };
                let mut color = theme.highlight_color(kind);
                if todos.iter().any(|r| r.start <= abs && abs < r.end) {
                    color = theme.info.into();
                }
                if faded {
                    color.a *= UNNECESSARY_OPACITY;
                }
                // Dictated words not final yet are dimmed (they may still change).
                if composing && self.dictating {
                    color = theme.text_muted.into();
                }
                runs.push(TextRun {
                    len,
                    font: run_font,
                    color,
                    background_color: None,
                    underline,
                    strikethrough: None,
                });
            }

            if !dl.inlays.is_empty() {
                runs = inlay_runs(runs, &dl, editor_font.clone(), theme.text_dim.into());
                if colors_shown {
                    runs = colors::swatch_runs(runs, &dl, |column| self.swatch_color(line_start, column, cx));
                }
            }
            let ghost = if dl.inlays.is_empty() { None } else { self.ghost_span(row, &dl, cx) };
            if !dl.controls.is_empty() {
                let controls: Vec<Range<usize>> = dl.controls.iter().map(|r| dl.local(r.clone())).collect();
                runs = restyle_runs(runs, &controls, |piece| piece.color = theme.text_dim.into());
            }
            // The selections on this part of the line (sorted and apart: found
            // by binary search, however many there are).
            let row_sels: Vec<Selection> = self.selections_touching(part_start..=part_end).to_vec();
            let is_cursor_row = self.selections_touching(line_start..=line_end).iter().any(|s| s.is_empty());
            let indent = indents[row - first_row].unwrap_or_else(|| {
                let prev = indents[..row - first_row].iter().rev().find_map(|i| *i).unwrap_or(0);
                let next = indents[row - first_row..].iter().find_map(|i| *i).unwrap_or(0);
                prev.min(next)
            });
            // Hints get no dot or message at the line's end.
            let worst = row_problems
                .binary_search_by_key(&row, |&(r, _, _)| r)
                .ok()
                .and_then(|i| {
                    let (_, worst, count) = row_problems[i];
                    Some((self.doc.read(cx).diagnostics.get(worst?)?, count))
                });
            // Where the line's text starts and ends after its whitespace, for `show_whitespace`.
            let body = matches!(show_whitespace, ShowWhitespace::Boundary | ShowWhitespace::Trailing).then(|| self.body_columns(row, cx));

            // Each wrapped segment of the line is its own display row.
            for seg in seg_lo..=seg_hi {
                let drow = row_first_drow + if side_by_side { 0 } else { seg };
                if drow < first_drow || drow >= last_drow {
                    continue;
                }
                let (seg_range, wrap_indent) = segs.range(seg, dl.end());
                let first_seg = seg == 0;
                let last_seg = seg == breaks_count;
                // What's drawn once per row (backgrounds, guides, the
                // gutter): side by side, with the first segment drawn.
                let row_once = !side_by_side || seg == seg_lo;
                let gutter_row = if side_by_side { seg == seg_lo } else { first_seg };
                let seg_runs = if breaks_count == 0 { std::mem::take(&mut runs) } else { slice_runs(&runs, dl.local(seg_range.clone())) };
                let shaped = text_system.shape_line(
                    SharedString::from(dl.slice(seg_range.clone()).to_string()),
                    font_size,
                    &seg_runs,
                    None,
                );
                if !wrapping {
                    self.max_line_width = self.max_line_width.max(char_width * wrap_indent as f32 + shaped.width);
                    // Side by side, scrolling reaches the line's end before it's drawn.
                    if side_by_side && seg == seg_lo && seg_hi < breaks_count {
                        let end = self.shape_segment(row, breaks_count, window, cx);
                        self.max_line_width = self.max_line_width.max(end.indent + end.line.width);
                    }
                }
                let y = top + line_height * drow as f32 - self.scroll.y;
                let base_x = text_left - self.scroll.x;
                let origin = point(base_x + char_width * wrap_indent as f32, y);
                // x of a display column of the line, clamped to this segment.
                let x_of = |col: usize| shaped.x_for_index(col.clamp(seg_range.start, seg_range.end) - seg_range.start);
                // The part of a line-relative buffer range on this segment (in
                // display columns), and whether it runs on past the segment.
                let clip = |start: usize, end: usize, past_line_end: bool| -> Option<(usize, usize, bool)> {
                    let (ds, de) = (dl.to_display(start), dl.to_display(end));
                    if ds > seg_range.end || de < seg_range.start || (!last_seg && ds == seg_range.end) {
                        return None;
                    }
                    let (s, e) = (ds.max(seg_range.start), de.min(seg_range.end));
                    // (Side by side, the next segment is right after this one.)
                    let continues = if last_seg { past_line_end } else { !side_by_side && de >= seg_range.end };
                    (s < e || continues).then_some((s, e, continues))
                };

                // Swatches take clicks (the picker).
                if colors_shown {
                    for span in dl.inlays.iter().filter(|s| s.label.start >= seg_range.start && s.label.end <= seg_range.end) {
                        if dl.text.get(dl.local(span.label.clone())) == Some(crate::document::SWATCH) {
                            let (x0, x1) = (x_of(span.label.start), x_of(span.label.end));
                            let hit = Bounds::from_corners(point(origin.x + x0, y), point(origin.x + x1, y + line_height));
                            self.color_hits.push((hit, line_start + span.column));
                        }
                    }
                }

                // The line a debug session is paused on.
                if debug_row == Some(row) && !single && row_once {
                    frame.backgrounds.push(fill(
                        Bounds::from_corners(point(bounds.left(), y), point(bounds.right(), y + line_height)),
                        Hsla::from(theme.warning).alpha(0.16),
                    ));
                }

                // Current line highlight.
                // In a multibuffer, only the excerpt with the keyboard marks its line.
                if is_cursor_row && self.selections.len() == 1 && !single && row_once && (focused || self.excerpt.is_none()) {
                    frame.backgrounds.push(fill(
                        Bounds::from_corners(point(bounds.left(), y), point(bounds.right(), y + line_height)),
                        theme.current_line,
                    ));
                }

                // Merge conflict regions: current side green, incoming blue,
                // markers stronger.
                if let Some(c) = conflicts.iter().find(|c| c.rows().contains(&row)).filter(|_| row_once) {
                    let marker = row == c.start || row == c.end || row + 1 == c.theirs.start || c.base.as_ref().is_some_and(|b| row + 1 == b.start);
                    let color: Hsla = if row == c.start || c.ours.contains(&row) {
                        theme.git_added.into()
                    } else if row == c.end || c.theirs.contains(&row) {
                        theme.git_modified.into()
                    } else {
                        theme.text_dim.into()
                    };
                    frame.backgrounds.push(fill(
                        Bounds::from_corners(point(bounds.left() + gutter_width, y), point(bounds.right(), y + line_height)),
                        color.alpha(if marker { 0.24 } else { 0.11 }),
                    ));
                }

                // Indent guides.
                let mut col = 0;
                while !single && row_once && col + guide_step <= indent.max(1) && col < indent {
                    let x = base_x + char_width * col as f32;
                    if x >= text_bounds.left() {
                        frame.guides.push(fill(
                            Bounds::new(point(x, y), size(px(1.), line_height)),
                            theme.indent_guide,
                        ));
                    }
                    col += guide_step;
                }

                // Inlay hints sit on a soft chip (sorted: the row's by binary search).
                let first_span = dl.inlays.partition_point(|s| s.label.start < seg_range.start);
                // Not the suggestion: it reads as text still to come.
                let hints = dl.inlays[first_span..].iter().take_while(|s| s.label.start <= seg_range.end);
                for span in hints.filter(|s| s.label.end <= seg_range.end && Some(s.whole.start) != ghost) {
                    let bounds = Bounds::from_corners(
                        point(origin.x + x_of(span.label.start) - px(2.), y + px(2.)),
                        point(origin.x + x_of(span.label.end) + px(2.), y + line_height - px(2.)),
                    );
                    frame.search.push(fill(bounds, Hsla::from(theme.text_dim).alpha(0.13)).corner_radii(px(3.)));
                }
                // So do control characters' symbols, each on its own.
                let first_symbol = dl.controls.partition_point(|r| r.start < seg_range.start);
                for symbol in dl.controls[first_symbol..].iter().take_while(|r| r.end <= seg_range.end) {
                    let bounds = Bounds::from_corners(
                        point(origin.x + x_of(symbol.start) + px(0.5), y + px(2.)),
                        point(origin.x + x_of(symbol.end) - px(0.5), y + line_height - px(2.)),
                    );
                    frame.search.push(fill(bounds, Hsla::from(theme.text_dim).alpha(0.13)).corner_radii(px(3.)));
                }

                // Spaces as dots and tabs as lines, where `show_whitespace` asks.
                if show_whitespace != ShowWhitespace::None {
                    let (body_start, body_end) = body.unwrap_or_default();
                    let selected: Vec<Range<usize>> = row_sels.iter().map(|s| s.range()).filter(|r| !r.is_empty()).collect();
                    // Only this row's part of the line (a long line has many rows).
                    let seg_text = dl.to_buffer(seg_range.start)..dl.to_buffer(seg_range.end).max(dl.to_buffer(seg_range.start));
                    let local = seg_text.start.saturating_sub(part.start).min(text.len())..seg_text.end.saturating_sub(part.start).min(text.len());
                    let chars = text[local].char_indices().map(|(i, c)| (seg_text.start + i, c));
                    for (i, c) in chars.filter(|(_, c)| *c == ' ' || *c == '\t') {
                        let shown = match show_whitespace {
                            ShowWhitespace::All => true,
                            ShowWhitespace::Boundary => i < body_start || i >= body_end,
                            ShowWhitespace::Trailing => i >= body_end,
                            ShowWhitespace::Selection => selected.iter().any(|r| r.contains(&(line_start + i))),
                            ShowWhitespace::None => false,
                        };
                        let (ds, de) = (dl.to_display(i), dl.to_display(i + 1));
                        if !shown || ds < seg_range.start || ds >= seg_range.end {
                            continue;
                        }
                        let (x0, x1) = (origin.x + x_of(ds), origin.x + x_of(de));
                        let mid = y + line_height / 2.;
                        let quad = if c == ' ' {
                            let d = (char_width * 0.16).max(px(1.5));
                            Bounds::new(point((x0 + x1) / 2. - d / 2., mid - d / 2.), size(d, d))
                        } else {
                            let inset = char_width * 0.3;
                            Bounds::from_corners(point(x0 + inset, mid), point(x1 - inset, mid + px(1.)))
                        };
                        frame.guides.push(fill(quad, whitespace_color));
                    }
                }

                // Search matches (found by binary search: there can be many).
                let matches = &self.search_matches.ranges;
                let first_match = matches.partition_point(|m| m.end < part_start);
                for (ix, m) in matches.iter().enumerate().skip(first_match) {
                    if m.start > part_end {
                        break;
                    }
                    let Some((s, e, continues)) =
                        clip(m.start.max(part_start) - line_start, m.end.min(part_end) - line_start, m.end > line_end)
                    else {
                        continue;
                    };
                    let x0 = x_of(s);
                    let mut x1 = x_of(e);
                    if continues {
                        x1 += char_width * 0.6;
                    }
                    let bounds = Bounds::from_corners(point(origin.x + x0, y + px(1.)), point(origin.x + x1, y + line_height - px(1.)));
                    let quad = if Some(ix) == self.active_match {
                        gpui::quad(bounds, px(3.), theme.search_active, px(1.), Hsla::from(theme.search_active).alpha(0.9), gpui::BorderStyle::Solid)
                    } else {
                        fill(bounds, theme.search_match).corner_radii(px(3.))
                    };
                    frame.search.push(quad);
                }

                // Other uses of the symbol at the caret (from the language server).
                let symbols = self.current_symbol_highlights(cx);
                for r in symbols.iter().skip(symbols.partition_point(|r| r.end < part_start)) {
                    if r.start > part_end {
                        break;
                    }
                    let Some((s, e, _)) = clip(r.start.max(part_start) - line_start, r.end.min(part_end) - line_start, false) else {
                        continue;
                    };
                    let bounds = Bounds::from_corners(point(origin.x + x_of(s), y + px(1.)), point(origin.x + x_of(e), y + line_height - px(1.)));
                    frame.search.push(fill(bounds, theme.bracket_match).corner_radii(px(3.)));
                }

                // Matching brackets (painted with search highlights, under the text).
                for b in brackets.iter().filter(|b| b.start >= part_start && b.start < part_end) {
                    let col = dl.to_display(b.start - line_start);
                    if segs.of(col) != seg {
                        continue;
                    }
                    let (x0, x1) = (x_of(col), x_of(dl.to_display(b.end.min(line_end) - line_start)));
                    frame.search.push(
                        fill(
                            Bounds::from_corners(point(origin.x + x0, y + px(1.)), point(origin.x + x1, y + line_height - px(1.))),
                            theme.bracket_match,
                        )
                        .corner_radii(px(2.)),
                    );
                }

                // Selections.
                for sel in &row_sels {
                    let r = sel.range();
                    if sel.is_empty() || r.end < part_start || r.start > part_end {
                        continue;
                    }
                    if r.end == line_start && r.start < line_start {
                        continue;
                    }
                    let Some((s, e, continues)) =
                        clip(r.start.max(part_start) - line_start, r.end.min(part_end) - line_start, r.end > line_end)
                    else {
                        continue;
                    };
                    let x0 = x_of(s);
                    let mut x1 = x_of(e);
                    if continues {
                        x1 += char_width * 0.6;
                    }
                    if x1 > x0 {
                        let color = if focused { theme.selection } else { theme.selection_inactive };
                        frame.selections.push(
                            fill(
                                Bounds::from_corners(point(origin.x + x0, y), point(origin.x + x1, y + line_height)),
                                color,
                            )
                            .corner_radii(px(3.)),
                        );
                    }
                }

                // Cursors (blocks in Vim's Normal and Visual modes).
                let block = self.vim_block_cursor();
                if focused && (self.cursor_visible || block) {
                    for sel in &row_sels {
                        let head = self.vim_cursor_of(sel);
                        if head < part_start || head > part_end {
                            continue;
                        }
                        let col = dl.to_display(head - line_start);
                        if segs.of(col) != seg {
                            continue;
                        }
                        let x = x_of(col);
                        let bounds = if block {
                            let next = dl.to_display((head - line_start + self.doc.read(cx).char_at(head).filter(|c| *c != '\n').map_or(0, char::len_utf8)).min(part.end));
                            let width = if next > col { x_of(next) - x } else { char_width };
                            Bounds::new(point(origin.x + x, y + px(1.)), size(width, line_height - px(2.)))
                        } else {
                            Bounds::new(point(origin.x + x - px(1.), y + px(2.)), size(px(2.), line_height - px(4.)))
                        };
                        let color = if block { Hsla::from(theme.cursor).alpha(0.55) } else { theme.cursor.into() };
                        frame.cursors.push(fill(bounds, color).corner_radii(px(1.)));
                    }
                }

                if single {
                    if first_seg && self.doc.read(cx).len() == 0 && !self.placeholder.is_empty() {
                        let placeholder = text_system.shape_line(
                            self.placeholder.clone(),
                            font_size,
                            &[TextRun {
                                len: self.placeholder.len(),
                                font: editor_font.clone(),
                                color: theme.text_dim.into(),
                                background_color: None,
                                underline: None,
                                strikethrough: None,
                            }],
                            None,
                        );
                        frame.lines.push((origin, placeholder));
                    }
                    frame.lines.push((origin, shaped));
                    continue;
                }

                // Gutter: line number and diagnostic dot, on the line's first row.
                if gutter_row {
                    let number = SharedString::from((row + 1).to_string());
                    let number_color = if debug_row == Some(row) {
                        theme.warning
                    } else if is_cursor_row {
                        theme.line_number_active
                    } else {
                        theme.line_number
                    };
                    let number_line = text_system.shape_line(
                        number.clone(),
                        font_size,
                        &[TextRun {
                            len: number.len(),
                            font: editor_font.clone(),
                            color: number_color.into(),
                            background_color: None,
                            underline: None,
                            strikethrough: None,
                        }],
                        None,
                    );
                    let nx = bounds.left() + gutter_width - px(FOLD_ZONE_RIGHT + 18.) - number_line.width;
                    if let Some(breakpoint) = self.doc.read(cx).breakpoint(row) {
                        // A breakpoint covers its line number, as in JetBrains:
                        // a dot, "=" in it with a condition, a diamond for a logpoint.
                        let d = (line_height * 0.62).min(px(13.));
                        let right = bounds.left() + gutter_width - px(FOLD_ZONE_RIGHT + 18.);
                        let mark = Bounds::new(point(right - d, y + (line_height - d) / 2.), size(d, d));
                        if breakpoint.log_message.is_some() {
                            let r = d * 0.6;
                            let c = mark.center();
                            let mut diamond = gpui::PathBuilder::fill();
                            diamond.move_to(point(c.x, c.y - r));
                            diamond.line_to(point(c.x + r, c.y));
                            diamond.line_to(point(c.x, c.y + r));
                            diamond.line_to(point(c.x - r, c.y));
                            diamond.close();
                            if let Ok(path) = diamond.build() {
                                frame.gutter_paths.push((path, theme.error.into()));
                            }
                        } else {
                            frame.gutter_marks.push(fill(mark, theme.error).corner_radii(d / 2.));
                            if breakpoint.condition.is_some() {
                                let (w, h) = (d * 0.5, px(1.5));
                                for dy in [-d * 0.13, d * 0.13] {
                                    let bar = Bounds::new(point(mark.center().x - w / 2., mark.center().y + dy - h / 2.), size(w, h));
                                    frame.gutter_marks.push(fill(bar, theme.background));
                                }
                            }
                        }
                    } else if self.shows_line_numbers() {
                        frame.numbers.push((point(nx, y), number_line));
                    }

                    let folded = self.fold_under(row, cx).is_some();
                    let foldable = !folded
                        && self.gutter_hovered
                        && fold_regions.as_ref().is_some_and(|r| r.binary_search_by_key(&row, |region| region.start).is_ok());
                    let bookmark = self.doc.read(cx).bookmark(row).cloned();
                    if let Some(bookmark) = bookmark.filter(|_| !folded && !foldable) {
                        // In the fold arrows' place: the arrow wins while it shows.
                        let center = point(bounds.left() + gutter_width - px(FOLD_ZONE_RIGHT + FOLD_ICON / 2.), y + line_height / 2.);
                        match bookmark.mnemonic {
                            Some(mnemonic) => {
                                let d = (line_height * 0.78).min(px(15.)).max(px(11.));
                                let chip = Bounds::new(point(center.x - d / 2., center.y - d / 2.), size(d, d));
                                frame.gutter_marks.push(fill(chip, theme.accent_soft).corner_radii(px(3.)));
                                let label = SharedString::from(mnemonic.to_string());
                                let shaped = text_system.shape_line(
                                    label.clone(),
                                    d * 0.72,
                                    &[TextRun {
                                        len: label.len(),
                                        font: Font { weight: gpui::FontWeight::BOLD, ..editor_font.clone() },
                                        color: theme.accent.into(),
                                        background_color: None,
                                        underline: None,
                                        strikethrough: None,
                                    }],
                                    None,
                                );
                                let origin = point(center.x - shaped.width / 2., y);
                                frame.gutter_labels.push((origin, shaped));
                            }
                            None => {
                                let icon_size = px(FOLD_ICON);
                                frame.fold_icons.push((
                                    Bounds::new(point(center.x - icon_size / 2., center.y - icon_size / 2.), size(icon_size, icon_size)),
                                    Icon::Bookmark.path(),
                                    theme.accent.into(),
                                ));
                            }
                        }
                    }
                    if folded || foldable {
                        let icon_size = px(FOLD_ICON);
                        let x = bounds.left() + gutter_width - px(FOLD_ZONE_RIGHT) - icon_size;
                        let (icon, color) =
                            if folded { (Icon::ChevronRight, theme.text_muted) } else { (Icon::ChevronDown, theme.text_dim) };
                        frame.fold_icons.push((
                            Bounds::new(point(x, y + (line_height - icon_size) / 2.), size(icon_size, icon_size)),
                            icon.path(),
                            color.into(),
                        ));
                    }

                    if let Ok(ix) = run_rows.binary_search_by_key(&row, |(r, _)| *r) {
                        let icon_size = px(RUN_ICON);
                        // A test that ran shows how it went; clicking still runs it.
                        let (icon, color) = match run_rows[ix].1 {
                            Some(crate::test_run::TestStatus::Passed) => (Icon::CircleCheck, theme.success),
                            Some(crate::test_run::TestStatus::Failed) => (Icon::CircleX, theme.error),
                            _ => (Icon::Play, theme.success),
                        };
                        frame.fold_icons.push((
                            Bounds::new(point(bounds.left() + px(5.), y + (line_height - icon_size) / 2.), size(icon_size, icon_size)),
                            icon.path(),
                            color.into(),
                        ));
                    } else if let Some((worst, _)) = worst {
                        let dot = px(6.);
                        frame.gutter_marks.push(
                            fill(
                                Bounds::new(point(bounds.left() + px(10.), y + (line_height - dot) / 2.), size(dot, dot)),
                                severity_color(&theme, worst.severity),
                            )
                            .corner_radii(dot / 2.),
                        );
                    }
                }

                // Git change bars.
                let bar_x = bounds.left() + gutter_width - px(GIT_BAR_OFFSET) - px(1.5);
                // Hunks are sorted and don't overlap: just the ones at this row.
                let first_hunk = self.hunks.partition_point(|h| h.new_rows.end < row);
                for (hix, hunk) in self.hunks.iter().enumerate().skip(first_hunk).take_while(|(_, h)| row_once && h.new_rows.start <= row) {
                    let color: Hsla = match hunk.kind {
                        HunkKind::Added => theme.git_added,
                        HunkKind::Modified => theme.git_modified,
                        HunkKind::Deleted => theme.git_deleted,
                    }
                    .into();
                    // Staged changes are drawn faded.
                    let color = if self.hunk_staged.get(hix).copied().unwrap_or(false) { color.alpha(0.4) } else { color };
                    if hunk.kind == HunkKind::Deleted {
                        if hunk.new_rows.start == row && gutter_row {
                            frame.gutter_marks.push(
                                fill(Bounds::new(point(bar_x - px(1.5), y - px(3.)), size(px(6.), px(6.))), color)
                                    .corner_radii(px(3.)),
                            );
                        }
                    } else if hunk.new_rows.contains(&row) {
                        let first = row == hunk.new_rows.start && gutter_row;
                        let last = row + 1 == hunk.new_rows.end && (last_seg || side_by_side);
                        let top = if first { y + px(1.) } else { y };
                        let bottom = if last { y + line_height - px(1.) } else { y + line_height };
                        frame.gutter_marks.push(
                            fill(Bounds::from_corners(point(bar_x, top), point(bar_x + px(3.), bottom)), color)
                                .corner_radii(gpui::Corners {
                                    top_left: if first { px(1.5) } else { px(0.) },
                                    top_right: if first { px(1.5) } else { px(0.) },
                                    bottom_left: if last { px(1.5) } else { px(0.) },
                                    bottom_right: if last { px(1.5) } else { px(0.) },
                                }),
                        );
                    }
                }

                // Inline diagnostic or blame after the line's text, on its last row.
                if !last_seg {
                    frame.lines.push((origin, shaped));
                    continue;
                }
                // A folded header ends with a `⋯` placeholder (click to unfold).
                let mut text_end = origin.x + shaped.width;
                if let Some(c) = conflicts.iter().find(|c| c.start == row) {
                    // Accept Combination (when the sides combine) · Accept Current · Accept Incoming · Accept Both
                    let mut x = text_end + char_width * 3.;
                    let combines = c.merged.is_some().then_some(Resolution::Combination);
                    for resolution in combines.into_iter().chain([Resolution::Current, Resolution::Incoming, Resolution::Both]) {
                        let label = resolution.label();
                        let line = text_system.shape_line(
                            SharedString::from(label),
                            px(theme.ui_font_size - 0.5),
                            &[TextRun {
                                len: label.len(),
                                font: ui_font.clone(),
                                color: theme.text_muted.into(),
                                background_color: None,
                                underline: None,
                                strikethrough: None,
                            }],
                            None,
                        );
                        let pill = Bounds::new(point(x - px(5.), y + px(2.)), size(line.width + px(10.), line_height - px(4.)));
                        frame.inline_bgs.push(fill(pill, theme.hover).corner_radii(px(4.)));
                        x += line.width + px(16.);
                        frame.inline_texts.push((point(pill.left() + px(5.), y), line));
                        self.conflict_hits.push((pill, c.start, resolution));
                        // A diagnostic or blame follows the labels.
                        text_end = pill.right();
                    }
                } else if let Some(fold) = self.fold_under(row, cx) {
                    let label = self.fold_placeholder(&fold, cx);
                    let pill_line = text_system.shape_line(
                        SharedString::from(label.clone()),
                        font_size,
                        &[TextRun {
                            len: label.len(),
                            font: editor_font.clone(),
                            color: theme.text_muted.into(),
                            background_color: None,
                            underline: None,
                            strikethrough: None,
                        }],
                        None,
                    );
                    let x = text_end + char_width * 0.6;
                    let pill = Bounds::new(point(x - px(4.), y + px(2.)), size(pill_line.width + px(8.), line_height - px(4.)));
                    frame.inline_bgs.push(fill(pill, theme.active).corner_radii(px(4.)));
                    frame.inline_texts.push((point(x, y), pill_line));
                    self.fold_pills.push((pill, fold.start));
                    text_end = pill.right();
                }
                if let Ok(i) = debug_values.binary_search_by_key(&row, |(r, _)| *r) {
                    let text = debug_values[i].1.clone();
                    let color = Hsla::from(theme.info);
                    let values_line = text_system.shape_line(
                        SharedString::from(text.clone()),
                        font_size,
                        &[TextRun {
                            len: text.len(),
                            font: editor_font.clone(),
                            color: color.alpha(0.9),
                            background_color: None,
                            underline: None,
                            strikethrough: None,
                        }],
                        None,
                    );
                    let x = text_end + char_width * 3.;
                    let pill = Bounds::new(point(x - px(6.), y + px(2.)), size(values_line.width + px(12.), line_height - px(4.)));
                    frame.inline_bgs.push(fill(pill, color.alpha(0.1)).corner_radii(px(4.)));
                    frame.inline_texts.push((point(x, y), values_line));
                    text_end = pill.right();
                }
                if let Some((worst, count)) = worst.filter(|_| problems_row != Some(row)) {
                    let color = severity_color(&theme, worst.severity);
                    // Multi-line messages (rust-analyzer's) fit on one line here;
                    // hovering shows them in full.
                    let mut message =
                        worst.message.lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join(" · ");
                    if message.len() > 160 {
                        message.truncate(message.floor_char_boundary(160));
                        message.push('…');
                    }
                    if count > 1 {
                        message.push_str(&format!("  (+{})", count - 1));
                    }
                    let msg_size = px(theme.ui_font_size - 0.5);
                    let msg_line = text_system.shape_line(
                        SharedString::from(message.clone()),
                        msg_size,
                        &[TextRun {
                            len: message.len(),
                            font: ui_font.clone(),
                            color: color.alpha(0.9),
                            background_color: None,
                            underline: None,
                            strikethrough: None,
                        }],
                        None,
                    );
                    let x = text_end + char_width * 3.;
                    let pad = px(8.);
                    let pill_h = line_height - px(4.);
                    frame.inline_bgs.push(
                        fill(
                            Bounds::new(point(x - pad, y + px(2.)), size(msg_line.width + pad * 2., pill_h)),
                            color.alpha(0.1),
                        )
                        .corner_radii(px(4.)),
                    );
                    frame.inline_texts.push((point(x, y), msg_line));
                } else if focused
                    && self.selections.len() == 1
                    && is_cursor_row
                    && let Some((blame_row, _, blame)) = self.blame.as_ref()
                    && *blame_row == row
                {
                    // Inline blame for the cursor line (only when no diagnostic is shown).
                    let who = match &self.git_file {
                        _ if blame.uncommitted => "You".to_string(),
                        Some(g) if g.user_name.as_deref() == Some(blame.author.as_str()) => "You".to_string(),
                        _ => blame.author.clone(),
                    };
                    let text = if blame.uncommitted {
                        "You • Uncommitted changes".to_string()
                    } else {
                        let mut summary = blame.summary.clone();
                        if summary.len() > 80 {
                            summary.truncate(summary.floor_char_boundary(80));
                            summary.push('…');
                        }
                        format!("{who}, {} • {summary}", git::relative_time(blame.time))
                    };
                    let line = text_system.shape_line(
                        SharedString::from(text.clone()),
                        px(theme.ui_font_size - 0.5),
                        &[TextRun {
                            len: text.len(),
                            font: ui_font.clone(),
                            color: Hsla::from(theme.text_dim).alpha(0.9),
                            background_color: None,
                            underline: None,
                            strikethrough: None,
                        }],
                        None,
                    );
                    frame.inline_texts.push((point(text_end + char_width * 4., y), line));
                }

                frame.lines.push((origin, shaped));
            }
        }

        if !single {
            self.request_blame(window, cx);
        }
        if !single && self.excerpt.is_none() {
            let number_right = bounds.left() + gutter_width - px(FOLD_ZONE_RIGHT + 18.);
            self.layout_sticky(&mut frame, bounds, first_row, text_left, number_right, window, cx);
        }

        // Scrollbar, or the minimap, with diagnostic and search markers.
        let minimap = self.minimap_geometry(cx);
        let scrollbar = if minimap.is_some() { None } else { self.scrollbar_geometry(cx).filter(|_| !single) };
        if minimap.is_some() || scrollbar.is_some() {
            let active = self.scrollbar_drag.is_some() || self.scrollbar_hovered;
            let (fade, wake) = self.scrollbar_fade.step(self.scroll.y, active, theme.reduce_effects);
            wake_scrollbar(wake, window, cx);
            let track = match (&minimap, scrollbar) {
                (Some(g), _) => {
                    frame.scrollbar_track = Some(g.bounds);
                    self.layout_minimap(&mut frame, g, fade, active, cx)
                }
                (None, Some((track, thumb))) => {
                    if fade > 0. {
                        let alpha = if active { 0.28 } else { 0.16 } * fade;
                        frame.scrollbar.push(fill(thumb, Hsla::from(theme.text).alpha(alpha)).corner_radii(px(3.)));
                    }
                    frame.scrollbar_track = Some(track);
                    track
                }
                (None, None) => unreachable!(),
            };
            // Problems, changes, matches and carets: laid out when they or
            // the rows change, not per frame.
            self.layout_markers(&mut frame, track, cx);
        }
        // The horizontal scrollbar, after the lines that tell its width.
        if let Some((track, thumb)) = self.h_scrollbar_geometry(cx) {
            let active = self.h_scrollbar_drag.is_some() || self.h_scrollbar_hovered;
            let (fade, wake) = self.h_scrollbar_fade.step(self.scroll.x, active, theme.reduce_effects);
            wake_scrollbar(wake, window, cx);
            if fade > 0. {
                let alpha = if active { 0.28 } else { 0.16 } * fade;
                frame.scrollbar.push(fill(thumb, Hsla::from(theme.text).alpha(alpha)).corner_radii(px(3.)));
            }
            frame.h_scrollbar_track = Some(track);
        }

        // The ⌘/Ctrl-hover link's word, for the pointing hand over it.
        if let Some(link) = self.lsp.link.clone() {
            let y = top + line_height * self.display_row_of(link.start, cx) as f32 - self.scroll.y;
            let left = text_left - self.scroll.x;
            let (start, end) = (left + self.x_for_offset(link.start, window, cx), left + self.x_for_offset(link.end, window, cx));
            frame.link_bounds = Some(Bounds::from_corners(point(start, y), point(end, y + line_height)).intersect(&frame.text_bounds));
        }

        // Only the focused editor blinks (see `restart_blink`), and only for a
        // while: a resting caret starts again once the keyboard has left.
        if !focused {
            self.blink_resting = false;
        } else if self.blink_task.is_none() && !self.blink_resting {
            self.restart_blink(window, cx);
        }
        frame
    }
}

fn severity_color(theme: &Theme, severity: Severity) -> Hsla {
    match severity {
        Severity::Error => theme.error,
        Severity::Warning => theme.warning,
        Severity::Info => theme.info,
        Severity::Hint => theme.text_dim,
    }
    .into()
}

/// A closing character typing put in: `start` is just after its opening
/// one, `end` just after it. Typing it with a caret right before it steps
/// over it, as in Zed (`autoclose_regions`); one typed by hand is typed.
#[derive(Clone, Debug, PartialEq)]
struct Autoclosed {
    start: usize,
    end: usize,
    close: char,
}

impl Autoclosed {
    /// Whether a caret at `offset` is between the pair.
    fn holds(&self, offset: usize) -> bool {
        self.start <= offset && offset + self.close.len_utf8() <= self.end
    }
}

/// What typing `c` at `sel` does in a code editor: the edit (range, text,
/// caret in the text) and the closing character it adds, if any. It steps
/// over a closing character typing put in, wraps a selection in a pair,
/// closes a pair of the language at the caret (outside the strings and
/// comments its `not_in` names), and puts a closing bracket starting its
/// line level with the line its opening one is on.
/// `autoclosed` is by where each ends.
fn type_char(
    doc: &Document,
    sel: &Selection,
    c: char,
    autoclosed: &HashMap<usize, Autoclosed>,
) -> ((Range<usize>, String, Option<usize>), Option<char>) {
    let range = sel.range();
    let len = c.len_utf8();
    let next = doc.char_at(range.end);
    if sel.is_empty() && next == Some(c) && autoclosed.get(&(range.end + len)).is_some_and(|a| a.close == c && a.holds(range.end)) {
        return ((range.end..range.end + len, c.to_string(), Some(len)), None);
    }
    let syntax = doc.syntax();
    let rules = syntax.language_at(range.start).editing();
    if let Some(pair) = rules.pair_opened_by(c) {
        if !sel.is_empty() {
            let inner = doc.slice(range.clone());
            let caret = inner.len() + len + pair.close.len_utf8();
            return ((range, format!("{c}{inner}{}", pair.close), Some(caret)), None);
        }
        let prev = doc.char_before(range.start);
        let next_ok = next.is_none_or(|n| n.is_whitespace() || matches!(n, ')' | ']' | '}' | ',' | ';' | '>'));
        let prev_ok = pair.open != pair.close || prev.is_none_or(|p| !p.is_alphanumeric() && p != c);
        let scope_ok = || syntax.scope_at(doc.rope(), range.start).is_none_or(|scope| !pair.not_in.iter().any(|n| n == scope));
        if next_ok && prev_ok && scope_ok() {
            return ((range, format!("{c}{}", pair.close), Some(len)), Some(pair.close));
        }
    }
    let open = match c {
        ')' => Some("("),
        ']' => Some("["),
        '}' => Some("{"),
        _ => None,
    };
    if let Some(open) = open.filter(|_| sel.is_empty()) {
        let line_start = doc.line_start(doc.row_of(range.start));
        let before = doc.slice(line_start..range.start);
        if before.chars().all(|ch| ch == ' ' || ch == '\t')
            && syntax.scope_at(doc.rope(), range.start).is_none()
            && let Some(at) = syntax.unclosed_bracket(range.start, open, &c.to_string())
        {
            let indent = leading_whitespace(&doc.line_text(doc.row_of(at)));
            if indent != before {
                let caret = indent.len() + len;
                return ((line_start..range.end, format!("{indent}{c}"), Some(caret)), None);
            }
        }
    }
    ((range, c.to_string(), Some(len)), None)
}

/// For a line at `row` with `columns` of indentation that a decrease-indent
/// pattern matched: the indentation of the nearest line above that's less
/// indented and starts with a word of `valid_after` (any, when empty), not
/// looking past a less indented one that doesn't (another block).
fn decreased_indent(doc: &Document, row: usize, columns: usize, valid_after: &[String], tab_size: usize) -> Option<String> {
    let mut limit = columns;
    for r in (0..row).rev().take(1000) {
        let text = doc.line_text(r);
        let trimmed = text.trim();
        if trimmed.is_empty() {
            continue;
        }
        let indent = leading_whitespace(&text);
        let width = indent_columns(&indent, tab_size);
        if width >= limit {
            continue;
        }
        if valid_after.is_empty() || valid_after.iter().any(|w| starts_with_word(trimmed, w)) {
            return Some(indent);
        }
        limit = width;
    }
    None
}

/// What Kuana's copies tell its pastes (clipboard metadata, JSON).
#[derive(serde::Serialize, serde::Deserialize)]
struct CopiedIndent {
    /// The columns the copied text's first line was indented by.
    first_line_indent: usize,
}

/// Lines of code pasted at `at`, indented as a block, as Zed's
/// `AutoindentMode::Block`: the first line goes at the caret (its own
/// indentation dropped when only indentation is before the caret, kept at
/// a line's start), the others move by as much as it did, keeping their
/// structure. Its first line's indentation where it came from is
/// `first_line_indent` when Kuana copied it, else read off the text. None
/// in prose, which goes in as it is.
fn reindent_block(doc: &Document, at: usize, text: &str, first_line_indent: Option<usize>, unit: &str, tab_size: usize) -> Option<String> {
    use crate::syntax::Language;
    if matches!(doc.syntax().language_at(at), Language::PlainText | Language::Markdown) {
        return None;
    }
    let row = doc.row_of(at);
    let before = doc.slice(doc.line_start(row)..at);
    let lines: Vec<&str> = text.split('\n').collect();
    let only_indent = !before.is_empty() && before.chars().all(|c| c == ' ' || c == '\t');
    // At a line's start the first line keeps its own indentation.
    let target = indent_columns(&leading_whitespace(if before.is_empty() { lines[0] } else { &before }), tab_size);
    let original = first_line_indent.unwrap_or_else(|| copied_indent(&lines, unit, tab_size));
    let delta = target as isize - original as isize;
    let mut out = String::with_capacity(text.len());
    for (i, line) in lines.iter().enumerate() {
        if i == 0 {
            out.push_str(if only_indent { line.trim_start_matches([' ', '\t']) } else { line });
            continue;
        }
        out.push('\n');
        let indent = leading_whitespace(line);
        let columns = indent_columns(&indent, tab_size);
        let moved = (columns as isize + delta).max(0) as usize;
        if line.trim().is_empty() || moved == columns {
            out.push_str(line);
        } else {
            out.push_str(&indent_of_columns(moved, unit, tab_size));
            out.push_str(&line[indent.len()..]);
        }
    }
    Some(out)
}

/// How far pasted `lines` were indented where they came from, by their
/// first line: its own indentation if it has some. Else it was copied from
/// its first word: level with a closing line at the end (`}`), else a level
/// out from the others when it opens a block (`{`, `:`), else level with them.
fn copied_indent(lines: &[&str], unit: &str, tab_size: usize) -> usize {
    let first = lines[0];
    let own = leading_whitespace(first);
    if !own.is_empty() {
        return indent_columns(&own, tab_size);
    }
    let rest: Vec<&str> = lines[1..].iter().copied().filter(|l| !l.trim().is_empty()).collect();
    let columns = |l: &str| indent_columns(&leading_whitespace(l), tab_size);
    let Some(least) = rest.iter().map(|l| columns(l)).min() else { return 0 };
    let last = rest[rest.len() - 1];
    if last.trim_start().starts_with(['}', ')', ']']) {
        columns(last)
    } else if first.trim_end().ends_with(['{', '(', '[', ':']) {
        least.saturating_sub(indent_columns(unit, tab_size))
    } else {
        least
    }
}

fn leading_whitespace(line: &str) -> String {
    line.chars().take_while(|c| *c == ' ' || *c == '\t').collect()
}

/// How many columns `indent` takes.
fn indent_columns(indent: &str, tab_size: usize) -> usize {
    indent.chars().fold(0, |col, c| if c == '\t' { col + tab_size - col % tab_size } else { col + 1 })
}

/// `columns` of indentation the way `unit` indents: tabs (then spaces for
/// what's left) or spaces.
fn indent_of_columns(columns: usize, unit: &str, tab_size: usize) -> String {
    if unit == "\t" {
        format!("{}{}", "\t".repeat(columns / tab_size), " ".repeat(columns % tab_size))
    } else {
        " ".repeat(columns)
    }
}

/// Whether `line` (trimmed) starts with the word `word`.
fn starts_with_word(line: &str, word: &str) -> bool {
    line.strip_prefix(word).is_some_and(|rest| !rest.starts_with(|c: char| c.is_alphanumeric() || c == '_'))
}

/// The indentation a file already uses, if it has indented lines.
fn detect_indent(doc: &Document) -> Option<String> {
    let (mut tabs, mut spaces2, mut spaces4) = (0, 0, 0);
    for row in 0..doc.line_count().min(500) {
        let t = doc.line_text(row);
        if t.starts_with('\t') {
            tabs += 1;
        } else {
            let n = t.len() - t.trim_start_matches(' ').len();
            if n > 0 && !t.trim().is_empty() {
                if n.is_multiple_of(4) {
                    spaces4 += 1;
                } else if n.is_multiple_of(2) {
                    spaces2 += 1;
                }
            }
        }
    }
    if tabs + spaces2 + spaces4 == 0 {
        None
    } else if tabs > spaces2 + spaces4 {
        Some("\t".into())
    } else if spaces2 > spaces4 / 2 && spaces2 > 0 {
        Some("  ".into())
    } else {
        Some("    ".into())
    }
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum CharKind {
    Word,
    Space,
    Punct,
    Newline,
}

fn char_kind(c: char) -> CharKind {
    if c == '\n' {
        CharKind::Newline
    } else if c.is_whitespace() {
        CharKind::Space
    } else if c.is_alphanumeric() || c == '_' || c == '$' {
        CharKind::Word
    } else {
        CharKind::Punct
    }
}

fn word_left(doc: &Document, mut o: usize) -> usize {
    while let Some(c) = doc.char_before(o) {
        if char_kind(c) == CharKind::Space { o -= c.len_utf8() } else { break }
    }
    if let Some(c) = doc.char_before(o) {
        if c == '\n' {
            return o - 1;
        }
        let k = char_kind(c);
        while let Some(c) = doc.char_before(o) {
            if char_kind(c) == k { o -= c.len_utf8() } else { break }
        }
    }
    o
}

fn word_right(doc: &Document, mut o: usize) -> usize {
    while let Some(c) = doc.char_at(o) {
        if char_kind(c) == CharKind::Space { o += c.len_utf8() } else { break }
    }
    if let Some(c) = doc.char_at(o) {
        if c == '\n' {
            return o + 1;
        }
        let k = char_kind(c);
        while let Some(c) = doc.char_at(o) {
            if char_kind(c) == k { o += c.len_utf8() } else { break }
        }
    }
    o
}

/// Where `needle` first occurs in `doc` starting from `from` up to (not
/// from) `to`, matching case; with `whole_words`, only where no word
/// character goes on past either end of it. Reads the rope chunk by chunk
/// rather than copying the text.
fn find_occurrence(doc: &Document, needle: &str, from: usize, to: usize, whole_words: bool) -> Option<usize> {
    let pattern = needle.as_bytes();
    if pattern.is_empty() || from >= to || from >= doc.len() {
        return None;
    }
    let is_word = |c: Option<char>| c.is_some_and(|c| char_kind(c) == CharKind::Word);
    let (word_start, word_end) = (is_word(needle.chars().next()), is_word(needle.chars().next_back()));
    let whole = |start: usize| {
        let joined_before = word_start && is_word(doc.char_before(start));
        let joined_after = word_end && is_word(doc.char_at(start + pattern.len()));
        !whole_words || !(joined_before || joined_after)
    };
    // The bytes from `window_start` on: what's left of the chunks before
    // (shorter than a match) and the current chunk.
    let (chunks, mut chunk_start, _, _) = doc.rope().chunks_at_byte(from);
    let (mut window, mut window_start) = (Vec::new(), from);
    for chunk in chunks {
        let bytes = chunk.as_bytes();
        window.extend_from_slice(&bytes[from.saturating_sub(chunk_start).min(bytes.len())..]);
        chunk_start += bytes.len();
        let mut at = 0;
        while let Some(i) = window[at..].windows(pattern.len()).position(|w| w == pattern) {
            let start = window_start + at + i;
            if start >= to {
                return None;
            }
            if whole(start) {
                return Some(start);
            }
            at += i + 1;
        }
        let keep = window.len().min(pattern.len() - 1);
        window_start += window.len() - keep;
        window.drain(..window.len() - keep);
        if window_start >= to {
            return None;
        }
    }
    None
}

/// Where Next (`forward`) or Previous Problem goes from `head`: the nearest
/// problem start after (before) it, else around the file, the first (last).
/// `starts` is sorted.
fn problem_from(starts: &[usize], head: usize, forward: bool) -> Option<usize> {
    if forward {
        starts.iter().copied().find(|&s| s > head).or(starts.first().copied())
    } else {
        starts.iter().rev().copied().find(|&s| s < head).or(starts.last().copied())
    }
}

fn word_range(doc: &Document, offset: usize) -> Range<usize> {
    let kind = match (doc.char_at(offset), doc.char_before(offset)) {
        (Some(c), _) if char_kind(c) == CharKind::Word => CharKind::Word,
        (_, Some(c)) if char_kind(c) == CharKind::Word => CharKind::Word,
        (Some(c), _) if c != '\n' => char_kind(c),
        _ => return offset..offset,
    };
    let mut start = offset;
    while let Some(c) = doc.char_before(start) {
        if char_kind(c) == kind { start -= c.len_utf8() } else { break }
    }
    let mut end = offset;
    while let Some(c) = doc.char_at(end) {
        if char_kind(c) == kind { end += c.len_utf8() } else { break }
    }
    start..end
}

/// One display row of a line: its slice of the display text, shaped.
struct RowShape {
    line: ShapedLine,
    dl: DisplayLine,
    range: Range<usize>,
    /// Wrap indent before the text.
    indent: Pixels,
    /// Whether this is the line's last row.
    last: bool,
}

/// A line's breaks around the rows laid out (a long line has thousands):
/// `wrap::segment` and `wrap::segment_of` for those rows.
struct Segments {
    /// The line's breaks from `first` on, as far as the rows need.
    breaks: Vec<Break>,
    first: usize,
    /// How many breaks the line has.
    count: usize,
}

impl Segments {
    fn new(all: &[Break], segs: std::ops::RangeInclusive<usize>) -> Self {
        let first = segs.start().saturating_sub(1).min(all.len());
        let end = (segs.end() + 1).clamp(first, all.len());
        Segments { breaks: all[first..end].to_vec(), first, count: all.len() }
    }

    /// The display range and wrap indent of segment `seg` (one of the rows
    /// given), the display text ending at `len`.
    fn range(&self, seg: usize, len: usize) -> (Range<usize>, u32) {
        let before = (seg > 0).then(|| self.breaks[seg - 1 - self.first]);
        let start = before.map_or(0, |b| b.ix as usize);
        let end = if seg >= self.count { len } else { self.breaks[seg - self.first].ix as usize };
        (start.min(len)..end.min(len).max(start.min(len)), before.map_or(0, |b| b.indent))
    }

    /// The segment that shows display offset `col`: exact for the rows given;
    /// one before or after them says it's not on them.
    fn of(&self, col: usize) -> usize {
        self.first + self.breaks.partition_point(|b| b.ix as usize <= col)
    }
}

/// The part of `runs` (covering a whole line) that falls in `range`.
/// Paints a scrollbar again when its fade (`ui::ScrollbarFade`) asks.
fn wake_scrollbar(wake: crate::ui::FadeWake, window: &mut Window, cx: &mut Context<Editor>) {
    match wake {
        crate::ui::FadeWake::Frame => window.request_animation_frame(),
        crate::ui::FadeWake::After(delay) => cx
            .spawn(async move |this, cx| {
                cx.background_executor().timer(delay).await;
                this.update(cx, |_, cx| cx.notify()).ok();
            })
            .detach(),
        crate::ui::FadeWake::None => {}
    }
}

/// How close to the text's left and right edges (in columns) dragging a
/// selection scrolls sideways (Zed's `horizontal_scroll_margin`).
const DRAG_SCROLL_MARGIN: f32 = 5.;

fn slice_runs(runs: &[TextRun], range: Range<usize>) -> Vec<TextRun> {
    let mut out = Vec::new();
    let mut pos = 0;
    for run in runs {
        let (start, end) = (pos.max(range.start), (pos + run.len).min(range.end));
        pos += run.len;
        if start < end {
            out.push(TextRun { len: end - start, ..run.clone() });
        }
    }
    out
}

/// Runs for a line with inlay hints (covering `dl.text`): the hints' text in
/// `color`, plain, and a run for hints after the last character (the text's
/// runs end there).
/// The TODO items among `highlights` (sorted) in `part` of a line: in each
/// comment, from the first pattern match to the comment's end there, without
/// trailing space or the block comment's closing token.
fn todo_ranges(
    regex: &regex::Regex,
    highlights: &[(Range<usize>, crate::syntax::Highlight)],
    part: Range<usize>,
    block_close: Option<&str>,
    rope: &ropey::Rope,
) -> Vec<Range<usize>> {
    let mut ranges = Vec::new();
    for (r, kind) in highlights.iter().take_while(|(r, _)| r.start < part.end) {
        let (start, end) = (r.start.max(part.start), r.end.min(part.end));
        if kind.base() != crate::syntax::Highlight::Comment || start >= end {
            continue;
        }
        let Some(text) = rope.get_byte_slice(start..end).map(String::from) else { continue };
        let text = text.lines().next().unwrap_or_default();
        let Some(m) = regex.find(text) else { continue };
        let rest = text[m.start()..].trim_end();
        let rest = block_close.and_then(|close| rest.strip_suffix(close)).unwrap_or(rest).trim_end();
        ranges.push(start + m.start()..start + m.start() + rest.len().max(m.len()));
    }
    ranges
}

fn inlay_runs(runs: Vec<TextRun>, dl: &DisplayLine, font: Font, color: Hsla) -> Vec<TextRun> {
    let mut runs = runs;
    let total: usize = runs.iter().map(|r| r.len).sum();
    if total < dl.text.len() {
        runs.push(TextRun { len: dl.text.len() - total, font, color, background_color: None, underline: None, strikethrough: None });
    }
    let hints: Vec<Range<usize>> = dl.inlays.iter().map(|s| dl.local(s.whole.clone())).collect();
    restyle_runs(runs, &hints, |piece| {
        piece.color = color;
        piece.underline = None;
        piece.background_color = None;
    })
}

/// `runs` cut where `ranges` (of the display text; sorted and apart, as
/// hints and symbols are) start and end, with `restyle` applied to the
/// pieces inside them. One walk over both: a long line's rows on screen can
/// hold thousands of each.
fn restyle_runs(runs: Vec<TextRun>, ranges: &[Range<usize>], restyle: impl Fn(&mut TextRun)) -> Vec<TextRun> {
    let mut out = Vec::with_capacity(runs.len() + 2 * ranges.len());
    let mut pos = 0;
    // The first range that doesn't end at or before where the walk is.
    let mut next = 0;
    for run in runs {
        let end = pos + run.len;
        let mut start = pos;
        while start < end {
            while ranges.get(next).is_some_and(|r| r.end <= start) {
                next += 1;
            }
            let (cut, inside) = match ranges.get(next) {
                Some(r) if r.start <= start => (r.end.min(end), true),
                Some(r) => (r.start.min(end), false),
                None => (end, false),
            };
            let mut piece = TextRun { len: cut - start, ..run.clone() };
            if inside {
                restyle(&mut piece);
            }
            out.push(piece);
            start = cut;
        }
        pos = end;
    }
    out
}

/// Documents up to this size are soft-wrapped where they're shown; every
/// line of a bigger one is measured in the background (`WrapJob`).
const WRAP_IN_PLACE: usize = 256 * 1024;
/// How long a frame waits for a background measure before it shows the rows
/// it had, as Zed's wrap map does.
const WRAP_BUDGET: Duration = Duration::from_millis(5);

/// Soft wrap of every line of a big document for a new width, font or tab
/// size (or after more edits than the document's log keeps), measured in the
/// background; the old rows show meanwhile, moved by edits. Dropping it (a
/// newer width) stops the measure.
struct WrapJob {
    key: WrapKey,
    /// The result once it landed; `update_wrap` catches it up with the edits
    /// made meanwhile.
    done: Option<WrapMap>,
    cancelled: Arc<AtomicBool>,
    _task: Task<()>,
}

impl Drop for WrapJob {
    fn drop(&mut self) {
        self.cancelled.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

/// A buffer line prepared for display: tabs are expanded to spaces and
/// control characters shown as symbols (`control_symbol`), with a mapping
/// between buffer columns and display columns (both in bytes). It can be a
/// window of the line (see `window`): positions stay the whole line's.
pub struct DisplayLine {
    /// The display text from display offset `start.ix` on.
    pub text: String,
    /// Where `text` starts: buffer column, display offset, tab column (zero
    /// for a whole line).
    start: wrap::Resume,
    /// Display offsets of buffer columns `start.byte..`; None when they're
    /// the same (no tabs, control characters or hints).
    map: Option<Vec<usize>>,
    /// Inlay hints shown in `text`: the inserted text (padding included), the
    /// label within it, and the buffer column they sit before.
    pub inlays: Vec<InlaySpan>,
    /// Where `text` shows control characters' symbols (dim, on a chip).
    pub controls: Vec<Range<usize>>,
}

/// How a control character shows, as it would otherwise draw as nothing (or
/// as a box): C0 controls and DEL as their Control Pictures (a form feed is
/// ␌), C1 controls and the Unicode line and paragraph separators by name.
/// A tab isn't one: it shows as spaces.
pub fn control_symbol(c: char) -> Option<&'static str> {
    const C0: [&str; 32] = [
        "␀", "␁", "␂", "␃", "␄", "␅", "␆", "␇", "␈", "␉", "␊", "␋", "␌", "␍", "␎", "␏", "␐", "␑", "␒", "␓", "␔", "␕", "␖", "␗",
        "␘", "␙", "␚", "␛", "␜", "␝", "␞", "␟",
    ];
    const C1: [&str; 32] = [
        "PAD", "HOP", "BPH", "NBH", "IND", "NEL", "SSA", "ESA", "HTS", "HTJ", "VTS", "PLD", "PLU", "RI", "SS2", "SS3", "DCS", "PU1",
        "PU2", "STS", "CCH", "MW", "SPA", "EPA", "SOS", "SGC", "SCI", "CSI", "ST", "OSC", "PM", "APC",
    ];
    match c {
        '\t' => None,
        '\0'..='\u{1f}' => Some(C0[c as usize]),
        '\u{7f}' => Some("␡"),
        '\u{80}'..='\u{9f}' => Some(C1[c as usize - 0x80]),
        '\u{2028}' => Some("LS"),
        '\u{2029}' => Some("PS"),
        _ => None,
    }
}

/// Whether `line` has a tab or a control character, which show as something
/// else (most lines have neither).
fn has_tabs_or_controls(line: &str) -> bool {
    let bytes = line.as_bytes();
    bytes.iter().enumerate().any(|(i, &b)| match b {
        0..=0x1f | 0x7f => true,
        // C1 controls are U+0080 to U+009F; LS and PS are E2 80 A8 / A9.
        0xc2 => bytes.get(i + 1).is_some_and(|next| (0x80..=0x9f).contains(next)),
        0xe2 => bytes.get(i + 1) == Some(&0x80) && matches!(bytes.get(i + 2), Some(0xa8 | 0xa9)),
        _ => false,
    })
}

/// The columns a hint takes, which tab stops after it count.
pub fn inlay_columns(label: &str, pad_left: bool, pad_right: bool) -> usize {
    label.chars().count() + pad_left as usize + pad_right as usize
}

pub struct InlaySpan {
    pub whole: Range<usize>,
    pub label: Range<usize>,
    pub column: usize,
}

impl DisplayLine {
    pub fn new(line: &str, tab_size: usize) -> Self {
        Self::with_inlays(line, tab_size, &[])
    }

    /// With inlay hints (buffer column, label, pad left, pad right), sorted
    /// by column. A buffer column maps to the display column before its
    /// hints, so carets sit left of them.
    pub fn with_inlays(line: &str, tab_size: usize, inlays: &[(usize, &str, bool, bool)]) -> Self {
        Self::window(line, wrap::Resume::default(), tab_size, inlays)
    }

    /// Part of a line: `text` is its buffer text from `from` (see
    /// `wrap::Resume`) on, `inlays` its hints there (columns the line's, up
    /// to the end of `text` included). Positions in and out are the whole
    /// line's; ones outside the part are clamped to it.
    pub fn window(text: &str, from: wrap::Resume, tab_size: usize, inlays: &[(usize, &str, bool, bool)]) -> Self {
        let first = from.byte as usize;
        let inlays = &inlays[inlays.partition_point(|i| i.0 < first)..];
        if inlays.is_empty() && !has_tabs_or_controls(text) {
            return Self { text: text.to_string(), start: from, map: None, inlays: Vec::new(), controls: Vec::new() };
        }
        let base = from.ix as usize;
        let mut out = String::with_capacity(text.len() + 16);
        let mut map = Vec::with_capacity(text.len() + 1);
        let mut spans = Vec::new();
        let mut controls = Vec::new();
        let mut next = 0;
        // Hints take columns like text, so tab stops after them count them
        // (as in Zed).
        let mut insert = |at: usize, out: &mut String, col: &mut usize| {
            while let Some(&(column, label, pad_left, pad_right)) = inlays.get(next).filter(|i| i.0 <= at) {
                let start = base + out.len();
                out.push_str(if pad_left { " " } else { "" });
                let label_start = base + out.len();
                out.push_str(label);
                let label_end = base + out.len();
                out.push_str(if pad_right { " " } else { "" });
                spans.push(InlaySpan { whole: start..base + out.len(), label: label_start..label_end, column });
                *col += inlay_columns(label, pad_left, pad_right);
                next += 1;
            }
        };
        let mut col = from.col as usize;
        for (i, ch) in text.char_indices() {
            let before = base + out.len();
            insert(first + i, &mut out, &mut col);
            for _ in 0..ch.len_utf8() {
                map.push(before);
            }
            if ch == '\t' {
                let n = tab_size - col % tab_size;
                out.extend(std::iter::repeat_n(' ', n));
                col += n;
            } else if let Some(symbol) = control_symbol(ch) {
                controls.push(base + out.len()..base + out.len() + symbol.len());
                out.push_str(symbol);
                col += symbol.chars().count();
            } else {
                out.push(ch);
                col += 1;
            }
        }
        let before = base + out.len();
        insert(first + text.len(), &mut out, &mut col);
        map.push(before);
        Self { text: out, start: from, map: Some(map), inlays: spans, controls }
    }

    /// A password's text: a bullet per character, each mapping to its bytes.
    pub fn masked(text: &str, from: wrap::Resume) -> Self {
        let base = from.ix as usize;
        let mut out = String::with_capacity(text.chars().count() * 3);
        let mut map = Vec::with_capacity(text.len() + 1);
        for ch in text.chars() {
            map.extend(std::iter::repeat_n(base + out.len(), ch.len_utf8()));
            out.push('•');
        }
        map.push(base + out.len());
        Self { text: out, start: from, map: Some(map), inlays: Vec::new(), controls: Vec::new() }
    }

    /// The buffer columns it shows: the line's, or a window's.
    pub fn columns(&self) -> Range<usize> {
        let first = self.start.byte as usize;
        first..first + self.map.as_ref().map_or(self.text.len(), |m| m.len() - 1)
    }

    /// Where the text ends (the display offset after it).
    pub fn end(&self) -> usize {
        self.start.ix as usize + self.text.len()
    }

    /// The display text in `range` (display offsets of the line).
    pub fn slice(&self, range: Range<usize>) -> &str {
        let range = self.local(range);
        &self.text[range]
    }

    /// `range` (display offsets of the line) as offsets into `text`.
    pub fn local(&self, range: Range<usize>) -> Range<usize> {
        let base = self.start.ix as usize;
        let start = range.start.saturating_sub(base).min(self.text.len());
        start..range.end.saturating_sub(base).clamp(start, self.text.len())
    }

    pub fn to_display(&self, col: usize) -> usize {
        let first = self.start.byte as usize;
        match &self.map {
            None => self.start.ix as usize + col.saturating_sub(first).min(self.text.len()),
            Some(m) => m[col.saturating_sub(first).min(m.len() - 1)],
        }
    }

    pub fn to_buffer(&self, display: usize) -> usize {
        // On a hint: the column it sits before.
        if let Some(span) = self.inlays.iter().find(|s| s.whole.start < display && display <= s.whole.end) {
            return span.column;
        }
        let first = self.start.byte as usize;
        match &self.map {
            None => first + display.saturating_sub(self.start.ix as usize).min(self.text.len()),
            Some(m) => first + m.partition_point(|&d| d < display).min(m.len() - 1),
        }
    }
}

// ---- Git ------------------------------------------------------------------------

impl Editor {
    /// The change marker under a gutter position (display rows as a fraction, so
    /// deletion markers on a row boundary can be hit).
    fn hunk_at(&self, row: f32, cx: &App) -> Option<usize> {
        let deleted = self.hunks.iter().position(|h| {
            h.kind == HunkKind::Deleted && (row - self.first_display_row(h.new_rows.start) as f32).abs() < 0.35
        });
        deleted.or_else(|| {
            let r = self.line_of_display_row(row.floor().max(0.) as usize, cx).0;
            self.hunks.iter().position(|h| h.kind != HunkKind::Deleted && h.new_rows.contains(&r))
        })
    }

    /// The change at the cursor, preferring an open popover.
    fn current_hunk(&self, cx: &App) -> Option<usize> {
        self.open_hunk.or_else(|| {
            let row = self.doc.read(cx).row_of(self.primary_selection().head);
            self.hunks.iter().position(|h| {
                h.new_rows.contains(&row) || (h.kind == HunkKind::Deleted && (h.new_rows.start == row || h.new_rows.start == row + 1))
            })
        })
    }

    fn rollback_hunk(&mut self, _: &RollbackHunk, _: &mut Window, cx: &mut Context<Self>) {
        self.rollback_current_hunk(cx);
    }

    /// Puts the HEAD text back for the change at the caret (or the open popover's).
    fn rollback_current_hunk(&mut self, cx: &mut Context<Self>) {
        if !self.diff_now(cx) {
            return;
        }
        let Some(hunk) = self.current_hunk(cx).and_then(|i| self.hunks.get(i)).cloned() else {
            return;
        };
        let line_count = self.doc.read(cx).line_count();
        let start = self.doc.read(cx).line_start(hunk.new_rows.start.min(line_count));
        let end = if hunk.new_rows.end >= line_count { self.doc.read(cx).len() } else { self.doc.read(cx).line_start(hunk.new_rows.end) };
        let mut text = hunk.old_text.clone();
        // Keep the file's final-newline state when the hunk reaches the end.
        if end == self.doc.read(cx).len() && !self.doc.read(cx).ends_with_newline() && text.ends_with('\n') {
            text.pop();
        }
        self.open_hunk = None;
        self.edit_and_remap(vec![(start..end, text)], EditKind::Other, cx);
    }

    fn stage_hunk(&mut self, _: &StageHunk, _: &mut Window, cx: &mut Context<Self>) {
        self.stage_current_hunk(true, cx);
    }

    fn unstage_hunk(&mut self, _: &UnstageHunk, _: &mut Window, cx: &mut Context<Self>) {
        self.stage_current_hunk(false, cx);
    }

    /// Stages (or unstages) the change at the caret, as the buffer shows it,
    /// unsaved edits included.
    fn stage_current_hunk(&mut self, stage: bool, cx: &mut Context<Self>) {
        // `git::stage_lines` picks the changes at these rows of this text.
        if !self.diff_now(cx) {
            return;
        }
        let (Some(hunk), Some(git_file)) = (self.current_hunk(cx).and_then(|i| self.hunks.get(i)).cloned(), self.git_file.clone()) else {
            cx.emit(EditorLspEvent::Message("No change at the caret".into()));
            return;
        };
        let (rel, text, rows) = (git_file.rel, self.text(cx), hunk.new_rows);
        let op = if stage {
            crate::git_panel::GitOp::StageLines { rel, text, rows }
        } else {
            crate::git_panel::GitOp::UnstageLines { rel, text: Some(text), rows }
        };
        cx.emit(EditorGitEvent(op));
    }

    fn jump_to_change(&mut self, forward: bool, cx: &mut Context<Self>) {
        if self.hunks.is_empty() {
            return;
        }
        let row = self.doc.read(cx).row_of(self.primary_selection().head);
        let starts: Vec<usize> = self.hunks.iter().map(|h| h.new_rows.start).collect();
        let target = if forward {
            starts.iter().copied().find(|&s| s > row).unwrap_or(starts[0])
        } else {
            starts.iter().rev().copied().find(|&s| s < row).unwrap_or(*starts.last().unwrap())
        };
        let offset = self.doc.read(cx).line_start(target.min(self.doc.read(cx).line_count() - 1));
        let ix = self.hunks.iter().position(|h| h.new_rows.start == target);
        if self.open_hunk.is_some() {
            self.open_hunk = ix;
        }
        self.select_range(offset..offset, cx);
    }

    fn next_change(&mut self, _: &NextChange, _: &mut Window, cx: &mut Context<Self>) {
        self.jump_to_change(true, cx);
    }

    fn previous_change(&mut self, _: &PreviousChange, _: &mut Window, cx: &mut Context<Self>) {
        self.jump_to_change(false, cx);
    }

    /// Next / Previous Problem: the caret goes to where the next (previous)
    /// problem in the file starts, built-in lint's and language servers'
    /// alike, around the end; its message shows on that line.
    fn jump_to_problem(&mut self, forward: bool, cx: &mut Context<Self>) {
        let doc = self.doc.read(cx);
        let starts: Vec<usize> = doc.diagnostics.iter().filter(|d| d.severity.is_problem()).map(|d| d.range.start).collect();
        match problem_from(&starts, self.primary_selection().head, forward) {
            Some(at) => self.select_range(at..at, cx),
            None => cx.emit(EditorLspEvent::Message("No problems in this file".into())),
        }
    }

    fn next_problem(&mut self, _: &NextProblem, _: &mut Window, cx: &mut Context<Self>) {
        self.jump_to_problem(true, cx);
    }

    fn previous_problem(&mut self, _: &PreviousProblem, _: &mut Window, cx: &mut Context<Self>) {
        self.jump_to_problem(false, cx);
    }

    fn toggle_inline_blame(&mut self, _: &ToggleInlineBlame, _: &mut Window, cx: &mut Context<Self>) {
        let on = cx.try_global::<InlineBlame>().is_none_or(|b| b.0);
        cx.set_global(InlineBlame(!on));
        cx.refresh_windows();
    }

    /// Shows blame for the caret's line, from the whole file's blame: read
    /// once per file and HEAD in the background (`blame_file`), its rows
    /// followed through edits since.
    fn request_blame(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let enabled = cx.try_global::<InlineBlame>().is_none_or(|b| b.0);
        let Some(git_file) = self.git_file.clone().filter(|_| enabled) else {
            return;
        };
        if !self.focus_handle.is_focused(window) || self.selections.len() != 1 || !self.has_diff_base {
            return;
        }
        let doc = self.doc.read(cx);
        let (row, version, id) = (doc.row_of(self.primary_selection().head), doc.version(), doc.id());
        if self.blame_request == Some((row, version)) {
            return;
        }
        self.blame_request = Some((row, version));
        match self.file_blame.as_ref().filter(|b| b.git_file == git_file && b.doc == id).and_then(|b| b.line(row, doc)) {
            Some(line) => self.blame = line.map(|line| (row, version, line)),
            None => {
                self.blame = None;
                self.blame_file(git_file, cx);
            }
        }
    }

    /// Reads the whole file's blame (as it is now, unsaved edits too) in
    /// the background, unless that's under way; one for another file, HEAD
    /// or document stops (git is killed).
    fn blame_file(&mut self, git_file: GitFile, cx: &mut Context<Self>) {
        let doc = self.doc.read(cx);
        let key = (git_file.clone(), doc.id());
        if self.blame_task.as_ref().is_some_and(|(running, ..)| *running == key) {
            return;
        }
        let (id, version, text) = (doc.id(), doc.version(), doc.rope().clone());
        let git = git::KillOnDrop::default();
        let stop = git.token();
        let task = cx.spawn(async move |this, cx| {
            let (root, rel, contents) = (git_file.root.clone(), git_file.rel.clone(), text.clone());
            let lines = cx
                .background_executor()
                .spawn(async move { git::blame_file(&root, &rel, contents.to_string().as_bytes(), &stop) })
                .await;
            this.update(cx, |editor, cx| {
                // This task is running; let it finish instead of dropping it.
                if let Some((_, task, _)) = editor.blame_task.take() {
                    task.detach();
                }
                // Failed (not committed yet, say): nothing to show, and
                // nothing asked again until HEAD moves.
                let lines = lines.unwrap_or_default();
                editor.file_blame = Some(Blame { git_file, doc: id, version, text, lines });
                // Shown for the caret's line on the next frame.
                editor.blame_request = None;
                cx.notify();
            })
            .ok();
        });
        self.blame_task = Some((key, task, git));
    }

    fn render_hunk_popover(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let ix = self.open_hunk?;
        let hunk = self.hunks.get(ix)?.clone();
        let layout = self.layout.as_ref()?;
        let theme = Theme::get(cx).clone();
        // Just above the hunk: its deleted lines (block rows, see `block_rows`)
        // or the lines it added, at the right so it covers little code.
        let deleted = hunk.old_text.lines().count();
        let first_row = self.first_display_row(hunk.new_rows.start).saturating_sub(deleted);
        let top = (layout.line_height * first_row as f32 - self.scroll.y - px(36.)).max(px(4.));
        let staged = self.hunk_staged.get(ix).copied().unwrap_or(false);
        let (title, color): (String, Hsla) = match hunk.kind {
            HunkKind::Added => (format!("{} added line{}", hunk.new_rows.len(), plural(hunk.new_rows.len())), theme.git_added.into()),
            HunkKind::Modified => (format!("{} changed line{}", hunk.new_rows.len(), plural(hunk.new_rows.len())), theme.git_modified.into()),
            HunkKind::Deleted => (format!("{} deleted line{}", hunk.old_rows.len(), plural(hunk.old_rows.len())), theme.git_deleted.into()),
        };
        let button = |id: &'static str, icon: Icon, tip: &'static str| {
            div()
                .id(id)
                .size(px(24.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(5.))
                .cursor_pointer()
                .hover_bg(theme.hover)
                .tooltip(move |_, cx| crate::ui::tooltip_view(tip, cx))
                .child(crate::ui::icon_el(icon, px(14.), theme.text_muted.into()))
        };
        Some(
            div()
                .id("hunk-popover")
                .absolute()
                .top(top)
                .right(px(28.))
                .flex()
                .flex_col()
                .bg(theme.elevated)
                .border_1()
                .border_color(Hsla::from(theme.border).alpha(0.85))
                .rounded(px(10.))
                .shadow(crate::ui::soft_shadow(&theme, 2))
                .overflow_hidden()
                .text_size(px(12.5))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_scroll(|_, _, cx| cx.stop_propagation())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .h(px(32.))
                        .px_2()
                        .border_b_1()
                        .border_color(theme.border_subtle)
                        .child(div().size(px(8.)).rounded_full().bg(color))
                        .child(div().pl_1().text_color(theme.text_muted).child(title))
                        .when(staged, |el| el.child(div().text_size(px(11.)).text_color(theme.text_dim).child("· Staged")))
                        .child(div().flex_1())
                        .child(if staged {
                            button("hunk-stage", Icon::Minus, "Unstage Lines").on_click(cx.listener(|e, _, _, cx| e.stage_current_hunk(false, cx)))
                        } else {
                            button("hunk-stage", Icon::Plus, "Stage Lines").on_click(cx.listener(|e, _, _, cx| e.stage_current_hunk(true, cx)))
                        })
                        .child(button("hunk-rollback", Icon::Undo, "Rollback Lines").on_click(cx.listener(|e, _, w, cx| e.rollback_hunk(&RollbackHunk, w, cx))))
                        .child(button("hunk-prev", Icon::ChevronUp, "Previous Change").on_click(cx.listener(|e, _, _, cx| e.jump_to_change(false, cx))))
                        .child(button("hunk-next", Icon::ChevronDown, "Next Change").on_click(cx.listener(|e, _, _, cx| e.jump_to_change(true, cx))))
                        .child(button("hunk-close", Icon::X, "Close (Esc)").on_click(cx.listener(|e, _, _, cx| {
                            e.open_hunk = None;
                            cx.notify();
                        }))),
                )
                .into_any_element(),
        )
    }
}

/// `text` in lines of at most `width` characters, broken between words.
fn wrap_words(text: &str, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        if !line.is_empty() && line.chars().count() + 1 + word.chars().count() > width {
            lines.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

// ---- JetBrains-style editing actions ----------------------------------------

impl Editor {
    fn delete_line(&mut self, _: &DeleteLine, _: &mut Window, cx: &mut Context<Self>) {
        if self.is_single_line() {
            self.set_text("", cx);
            return;
        }
        let mut edits = Vec::new();
        for block in self.selected_row_blocks(cx) {
            let mut start = self.doc.read(cx).line_start(block.start);
            let mut end = self.doc.read(cx).line_start(block.end);
            if block.end >= self.doc.read(cx).line_count() {
                // Last line: remove the newline before it instead.
                end = self.doc.read(cx).len();
                start = start.saturating_sub(1);
            }
            edits.push((start..end, String::new()));
        }
        self.edit_and_remap(edits, EditKind::Other, cx);
    }

    fn extend_selection(&mut self, _: &ExtendSelection, _: &mut Window, cx: &mut Context<Self>) {
        let before = self.selections.clone();
        let len = self.doc.read(cx).len();
        let expanded: Vec<Selection> = before
            .iter()
            .map(|s| {
                let r = s.range();
                if r.is_empty() {
                    let w = word_range(self.doc.read(cx), r.start);
                    if !w.is_empty() {
                        return Selection { anchor: w.start, head: w.end };
                    }
                }
                let next = self.doc.read(cx).syntax().expand(r.clone()).unwrap_or(0..len);
                Selection { anchor: next.start, head: next.end }
            })
            .collect();
        if expanded == before {
            return;
        }
        self.expand_stack.push(before);
        self.expanding = true;
        self.set_selections(expanded, self.primary, cx);
    }

    fn shrink_selection(&mut self, _: &ShrinkSelection, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(previous) = self.expand_stack.pop() {
            self.expanding = true;
            let primary = self.primary.min(previous.len() - 1);
            self.set_selections(previous, primary, cx);
        }
    }

    fn unselect_occurrence(&mut self, _: &UnselectOccurrence, _: &mut Window, cx: &mut Context<Self>) {
        if self.selections.len() < 2 {
            return;
        }
        let whole_words = self.occurrence_words.as_ref() == Some(&self.selections);
        let mut selections = self.selections.clone();
        selections.remove(self.primary);
        let primary = self.primary.saturating_sub(1).min(selections.len() - 1);
        self.set_selections(selections, primary, cx);
        if whole_words {
            self.occurrence_words = Some(self.selections.clone());
        }
    }

    fn select_all_occurrences(&mut self, _: &SelectAllOccurrences, _: &mut Window, cx: &mut Context<Self>) {
        self.select_occurrences(cx);
    }

    fn select_occurrences(&mut self, cx: &mut Context<Self>) {
        let p = self.primary_selection();
        // From a caret, the word there wherever it's a whole word (as Add
        // Selection for Next Occurrence goes on from one).
        let whole_words = p.is_empty() || self.occurrence_words.as_ref() == Some(&self.selections);
        let doc = self.doc.read(cx);
        let range = if p.is_empty() { word_range(doc, p.head) } else { p.range() };
        if range.is_empty() {
            return;
        }
        let needle = doc.slice(range.clone());
        let mut selections = Vec::new();
        let mut from = 0;
        while let Some(start) = find_occurrence(doc, &needle, from, doc.len(), whole_words) {
            selections.push(Selection { anchor: start, head: start + needle.len() });
            from = start + needle.len();
        }
        if selections.is_empty() {
            return;
        }
        let primary = selections.iter().position(|s| s.anchor == range.start).unwrap_or(0);
        self.set_selections(selections, primary, cx);
        if whole_words {
            self.occurrence_words = Some(self.selections.clone());
        }
    }

    fn toggle_case(&mut self, _: &ToggleCase, _: &mut Window, cx: &mut Context<Self>) {
        self.edit_selections(EditKind::Other, cx, |doc, s| {
            let range = if s.is_empty() { word_range(doc, s.head) } else { s.range() };
            let text = doc.slice(range.clone());
            let new = if text.chars().any(char::is_lowercase) {
                text.to_uppercase()
            } else {
                text.to_lowercase()
            };
            (range, new, None)
        });
    }

    fn join_lines(&mut self, _: &JoinLines, _: &mut Window, cx: &mut Context<Self>) {
        if self.is_single_line() {
            return;
        }
        let mut edits = Vec::new();
        for block in self.selected_row_blocks(cx) {
            let last = if block.len() == 1 { block.start + 1 } else { block.end - 1 };
            for row in block.start..last.min(self.doc.read(cx).line_count() - 1) {
                let current = self.doc.read(cx).line_text(row);
                let next = self.doc.read(cx).line_text(row + 1);
                let trimmed_current = current.trim_end();
                let next_trimmed = next.trim_start();
                let start = self.doc.read(cx).line_start(row) + trimmed_current.len();
                let end = self.doc.read(cx).line_start(row + 1) + (next.len() - next_trimmed.len());
                let glue = if next_trimmed.is_empty()
                    || trimmed_current.is_empty()
                    || next_trimmed.starts_with([')', ']', '}', ',', ';', '.'])
                    || trimmed_current.ends_with(['(', '[', '{'])
                {
                    ""
                } else {
                    " "
                };
                edits.push((start..end, glue.to_string()));
            }
        }
        self.edit_and_remap(edits, EditKind::Other, cx);
    }

    fn newline_above(&mut self, _: &NewlineAbove, _: &mut Window, cx: &mut Context<Self>) {
        if self.is_single_line() {
            cx.propagate();
            return;
        }
        self.edit_selections(EditKind::Other, cx, |doc, s| {
            let row = doc.row_of(s.head);
            let start = doc.line_start(row);
            let line = doc.line_text(row);
            let indent: String = line.chars().take_while(|c| *c == ' ' || *c == '\t').collect();
            let len = indent.len();
            (start..start, format!("{indent}\n"), Some(len))
        });
    }

    fn show_edit_prediction(&mut self, _: &ShowEditPrediction, _: &mut Window, cx: &mut Context<Self>) {
        self.show_prediction(cx);
    }

    fn toggle_block_comment(&mut self, _: &ToggleBlockComment, _: &mut Window, cx: &mut Context<Self>) {
        self.toggle_block_comments(cx);
    }

    fn toggle_block_comments(&mut self, cx: &mut Context<Self>) {
        let syntax = self.doc.read(cx).syntax();
        if self.selections.iter().all(|s| syntax.language_at(s.range().start).block_comment().is_none()) {
            return;
        }
        self.edit_selections(EditKind::Other, cx, |doc, s| {
            let range = s.range();
            // The language where the selection starts: `/* */` in a `<style>`.
            let Some((open, close)) = doc.syntax().language_at(range.start).block_comment() else {
                return (range, doc.slice(s.range()), None);
            };
            let text = doc.slice(range.clone());
            if s.is_empty() {
                return (range, format!("{open}{close}"), Some(open.len()));
            }
            let (o, c) = (open.trim_end(), close.trim_start());
            if text.starts_with(o) && text.ends_with(c) && text.len() >= o.len() + c.len() {
                let inner = &text[o.len()..text.len() - c.len()];
                let inner = inner.strip_prefix(' ').unwrap_or(inner);
                let inner = inner.strip_suffix(' ').unwrap_or(inner);
                (range, inner.to_string(), None)
            } else {
                (range, format!("{open}{text}{close}"), None)
            }
        });
    }
}

// ---- IME / platform text input ---------------------------------------------

impl Editor {
    fn to_utf16(&self, offset: usize, cx: &App) -> usize {
        let r = self.doc.read(cx).rope();
        r.char_to_utf16_cu(r.byte_to_char(offset.min(r.len_bytes())))
    }

    fn from_utf16(&self, offset: usize, cx: &App) -> usize {
        let r = self.doc.read(cx).rope();
        let ch = r.utf16_cu_to_char(offset.min(r.len_utf16_cu()));
        r.char_to_byte(ch)
    }

    fn range_from_utf16(&self, r: &Range<usize>, cx: &App) -> Range<usize> {
        self.from_utf16(r.start, cx)..self.from_utf16(r.end, cx)
    }

    fn range_to_utf16(&self, r: &Range<usize>, cx: &App) -> Range<usize> {
        self.to_utf16(r.start, cx)..self.to_utf16(r.end, cx)
    }
}

impl EntityInputHandler for Editor {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(&range_utf16, cx);
        actual_range.replace(self.range_to_utf16(&range, cx));
        Some(self.doc.read(cx).slice(range))
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, cx: &mut Context<Self>) -> Option<UTF16Selection> {
        let s = self.primary_selection();
        Some(UTF16Selection {
            range: self.range_to_utf16(&s.range(), cx),
            reversed: s.reversed(),
        })
    }

    fn marked_text_range(&self, _: &mut Window, cx: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked_range.as_ref().map(|r| self.range_to_utf16(r, cx))
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.marked_range = None;
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let explicit = range_utf16
            .as_ref()
            .map(|r| self.range_from_utf16(r, cx))
            .or(self.marked_range.clone());
        match explicit {
            Some(range) => {
                // IME commit: replace the composed range only.
                let before = self.selections.clone();
                let new = self.change_doc(cx, |doc| doc.edit(vec![(range, text.to_string())], &before, EditKind::Other));
                let end = new[0].end;
                self.set_selections(vec![Selection::cursor(end)], 0, cx);
                self.after_edit(cx);
            }
            None => self.insert(text, cx),
        }
        self.marked_range = None;
        self.restart_blink(window, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|r| self.range_from_utf16(r, cx))
            .or(self.marked_range.clone())
            .unwrap_or_else(|| self.primary_selection().range());
        let before = self.selections.clone();
        let new = self.change_doc(cx, |doc| doc.edit(vec![(range, new_text.to_string())], &before, EditKind::Other));
        let new_range = new[0].clone();
        let sel = match new_selected_range_utf16 {
            Some(r) => {
                let base = self.to_utf16(new_range.start, cx);
                let s = self.from_utf16(base + r.start, cx);
                let e = self.from_utf16(base + r.end, cx);
                Selection { anchor: s, head: e }
            }
            None => Selection::cursor(new_range.end),
        };
        self.set_selections(vec![sel], 0, cx);
        self.marked_range = (!new_text.is_empty()).then_some(new_range);
        self.after_edit(cx);
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        _: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        self.sync_wrap(cx);
        let layout = self.layout.clone()?;
        let range = self.range_from_utf16(&range_utf16, cx);
        let drow = self.display_row_of(range.start, cx);
        let y = layout.bounds.top() + layout.line_height * drow as f32 - self.scroll.y;
        let x0 = self.x_for_offset(range.start, window, cx);
        let end = range.end.max(range.start);
        let x1 = if self.display_row_of(end, cx) == drow { self.x_for_offset(end, window, cx) } else { x0 };
        let left = layout.text_left - self.scroll.x;
        Some(Bounds::from_corners(
            point(left + x0, y),
            point(left + x1, y + layout.line_height),
        ))
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<usize> {
        let offset = self.offset_for_position(point, window, cx);
        Some(self.to_utf16(offset, cx))
    }
}

impl Focusable for Editor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // A restored tab whose file is being read: its place, empty, rather
        // than an empty file's line 1 and caret for a moment.
        if matches!(self.mode, EditorMode::Full) && !self.is_loaded() {
            let background = Theme::get(cx).background;
            return div().id("editor").key_context("Editor").track_focus(&self.focus_handle).size_full().bg(background).into_any_element();
        }
        if self.blur_subscription.is_none() {
            self.blur_subscription = Some(cx.on_blur(&self.focus_handle.clone(), window, |e, _, cx| e.focus_lost(cx)));
        }
        let popover = self.render_hunk_popover(cx);
        let lsp_popovers = self.render_lsp_popovers(window, cx);
        let color_picker = self.render_color_picker(cx);
        let preview_toggle = (self.is_markdown(cx) && self.excerpt.is_none()).then(|| {
            let theme = Theme::get(cx);
            let on = self.previewed;
            div()
                .id("markdown-preview-toggle")
                .absolute()
                .top(px(6.))
                .right(self.right_edge_width(cx) + px(6.))
                .size(px(24.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6.))
                .border_1()
                .border_color(theme.border)
                .cursor_pointer()
                .hover_fill(if on { Hsla::from(theme.accent_soft) } else { Hsla::from(theme.elevated) }, theme.hover)
                .tooltip(move |_, cx| crate::ui::tooltip_view(if on { "Hide Preview" } else { "Show Preview" }, cx))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(|e, _, _, cx| e.request_markdown_preview(cx)))
                .child(crate::ui::icon_el(
                    crate::assets::Icon::SplitRight,
                    px(13.),
                    if on { theme.accent.into() } else { theme.text_muted.into() },
                ))
        });
        let theme = Theme::get(cx);
        div()
            .id("editor")
            .key_context("Editor")
            .track_focus(&self.focus_handle)
            .map(|el| match self.mode {
                EditorMode::Full if self.excerpt.is_some() => el.w_full().h(self.excerpt_height(cx)).bg(theme.background),
                EditorMode::Full => el.size_full().bg(theme.background),
                EditorMode::SingleLine => el.w_full().h(px(20.)),
                EditorMode::MultiLine => el.size_full(),
            })
            .on_action(cx.listener(Self::move_left))
            .on_action(cx.listener(Self::move_right))
            .on_action(cx.listener(Self::move_up))
            .on_action(cx.listener(Self::move_down))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_up))
            .on_action(cx.listener(Self::select_down))
            .on_action(cx.listener(Self::move_word_left))
            .on_action(cx.listener(Self::move_word_right))
            .on_action(cx.listener(Self::select_word_left))
            .on_action(cx.listener(Self::select_word_right))
            .on_action(cx.listener(Self::move_line_start))
            .on_action(cx.listener(Self::move_line_end))
            .on_action(cx.listener(Self::select_line_start))
            .on_action(cx.listener(Self::select_line_end))
            .on_action(cx.listener(Self::move_doc_start))
            .on_action(cx.listener(Self::move_doc_end))
            .on_action(cx.listener(Self::select_doc_start))
            .on_action(cx.listener(Self::select_doc_end))
            .on_action(cx.listener(Self::page_up))
            .on_action(cx.listener(Self::page_down))
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::delete_word_left))
            .on_action(cx.listener(Self::delete_word_right))
            .on_action(cx.listener(Self::delete_to_line_start))
            .on_action(cx.listener(Self::newline))
            .on_action(cx.listener(Self::newline_below))
            .on_action(cx.listener(Self::indent))
            .on_action(cx.listener(Self::outdent))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::select_line))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::redo))
            .on_action(cx.listener(Self::toggle_comment))
            .on_action(cx.listener(Self::duplicate_line))
            .on_action(cx.listener(Self::move_line_up))
            .on_action(cx.listener(Self::move_line_down))
            .on_action(cx.listener(Self::select_next_occurrence))
            .on_action(cx.listener(Self::add_cursor_above))
            .on_action(cx.listener(Self::add_cursor_below))
            .on_action(cx.listener(Self::cancel))
            .on_action(cx.listener(Self::dictate_into))
            .on_action(cx.listener(Self::show_character_palette))
            .on_action(cx.listener(Self::delete_line))
            .on_action(cx.listener(Self::extend_selection))
            .on_action(cx.listener(Self::shrink_selection))
            .on_action(cx.listener(Self::unselect_occurrence))
            .on_action(cx.listener(Self::select_all_occurrences))
            .on_action(cx.listener(Self::toggle_case))
            .on_action(cx.listener(Self::toggle_inlay_hints))
            .on_action(cx.listener(Self::convert_to_upper_case))
            .on_action(cx.listener(Self::convert_to_lower_case))
            .on_action(cx.listener(Self::convert_to_title_case))
            .on_action(cx.listener(Self::convert_to_snake_case))
            .on_action(cx.listener(Self::convert_to_kebab_case))
            .on_action(cx.listener(Self::convert_to_camel_case))
            .on_action(cx.listener(Self::convert_to_pascal_case))
            .on_action(cx.listener(Self::sort_lines_ascending))
            .on_action(cx.listener(Self::sort_lines_descending))
            .on_action(cx.listener(Self::reverse_lines))
            .on_action(cx.listener(Self::remove_duplicate_lines))
            .on_action(cx.listener(Self::join_lines))
            .on_action(cx.listener(Self::newline_above))
            .on_action(cx.listener(Self::toggle_block_comment))
            .on_action(cx.listener(Self::show_edit_prediction))
            .on_action(cx.listener(Self::rollback_hunk))
            .on_action(cx.listener(Self::stage_hunk))
            .on_action(cx.listener(Self::unstage_hunk))
            .on_action(cx.listener(Self::accept_current))
            .on_action(cx.listener(Self::accept_incoming))
            .on_action(cx.listener(Self::accept_both))
            .on_action(cx.listener(Self::accept_combination))
            .on_action(cx.listener(Self::next_change))
            .on_action(cx.listener(Self::previous_change))
            .on_action(cx.listener(Self::next_problem))
            .on_action(cx.listener(Self::previous_problem))
            .on_action(cx.listener(Self::toggle_inline_blame))
            .on_action(cx.listener(Self::toggle_soft_wrap))
            .on_action(cx.listener(Self::show_completions))
            .on_action(cx.listener(Self::quick_documentation))
            .on_action(cx.listener(Self::go_to_declaration))
            .on_action(cx.listener(Self::go_to_implementation))
            .on_action(cx.listener(Self::go_to_type_definition))
            .on_action(cx.listener(Self::find_usages))
            .on_action(cx.listener(Self::call_hierarchy))
            .on_action(cx.listener(Self::type_hierarchy))
            .on_action(cx.listener(Self::rename_symbol))
            .on_action(cx.listener(Self::show_context_actions))
            .on_action(cx.listener(Self::reformat_code))
            .on_action(cx.listener(Self::collapse_region))
            .on_action(cx.listener(Self::expand_region))
            .on_action(cx.listener(Self::collapse_all))
            .on_action(cx.listener(Self::expand_all))
            .on_action(cx.listener(Self::run_at_caret))
            .on_action(cx.listener(Self::debug_at_caret))
            .on_action(cx.listener(Self::toggle_breakpoint))
            .on_action(cx.listener(Self::submit))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::on_right_mouse_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_hover(cx.listener(|editor, hovered: &bool, window, cx| {
                if !*hovered {
                    editor.pointer_left(window, cx);
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_scroll(cx.listener(Self::on_scroll))
            .relative()
            .child(EditorElement { editor: cx.entity() })
            .children(popover)
            .children(lsp_popovers)
            .children(color_picker)
            .children(preview_toggle)
            .into_any_element()
    }
}

// ---- Element ---------------------------------------------------------------------

/// What block rows show (see `Editor::blocks`).
#[derive(Clone)]
enum BlockKind {
    /// The problems of line `of` (the caret's) in full, a row each, under
    /// that line or its fold.
    Problems { of: usize, rows: Vec<(lint::Severity, String)> },
    /// An opened hunk's deleted lines, a row each.
    Deleted(Vec<String>),
    /// A line's code lenses, on one row.
    Lenses(Vec<crate::document::CodeLens>),
    /// The lines of a suggestion after its first, under the caret's line.
    Prediction(Vec<String>),
}

#[derive(Clone)]
struct Block {
    /// The line it sits above (one past the last: after it).
    line: usize,
    kind: BlockKind,
}

impl Block {
    fn rows(&self) -> usize {
        match &self.kind {
            BlockKind::Deleted(lines) | BlockKind::Prediction(lines) => lines.len(),
            BlockKind::Problems { rows, .. } => rows.len(),
            BlockKind::Lenses(_) => 1,
        }
    }
}

/// An `Arc` compared by address, for what a cache was built from: holding it
/// keeps the address from going to another value.
#[derive(Clone)]
struct Same<T>(Arc<T>);

impl<T> PartialEq for Same<T> {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

/// What blocks are built from (see `Editor::cached_blocks`), folds aside.
#[derive(Clone, PartialEq)]
struct BlocksKey {
    mode: EditorMode,
    /// The document's id, version, diagnostics and code lens generations.
    doc: (u64, u64, u64, u64),
    /// The open hunk and the list it's in.
    hunk: Option<(usize, Same<Vec<Hunk>>)>,
    /// The caret, when it's the only one (its line's problems can show).
    caret: Option<usize>,
    /// Wrap width and character width, which problems wrap to.
    layout: Option<(Pixels, Pixels)>,
    tab_size: usize,
    code_lens: bool,
    /// The suggestion shown (`Editor::prediction_key`).
    prediction: (u64, bool),
}

struct BlocksCache {
    key: BlocksKey,
    folds: Vec<Range<usize>>,
    blocks: Arc<Vec<Block>>,
    rows: Arc<Vec<(usize, usize)>>,
    /// The caret line's problems block: (its line, the caret's).
    problems: Option<(usize, usize)>,
}

/// Finds the diagnostics that reach into a byte range without walking the
/// ones before it: they're sorted by start, and a tree of the farthest end
/// under each node skips those that end sooner. Built per document state.
#[derive(Default)]
struct Reach {
    /// Document id, version and diagnostics generation it's for.
    key: Option<(u64, u64, u64)>,
    /// The farthest end under each node of a complete binary tree whose
    /// leaves, from `leaves` on, are the diagnostics.
    tree: Vec<usize>,
    leaves: usize,
}

impl Reach {
    fn update(&mut self, doc: &Document) {
        let key = (doc.id(), doc.version(), doc.diagnostics_generation());
        if self.key == Some(key) {
            return;
        }
        self.key = Some(key);
        self.leaves = doc.diagnostics.len().next_power_of_two();
        self.tree = vec![0; 2 * self.leaves];
        for (i, d) in doc.diagnostics.iter().enumerate() {
            self.tree[self.leaves + i] = d.range.end;
        }
        for node in (1..self.leaves).rev() {
            self.tree[node] = self.tree[2 * node].max(self.tree[2 * node + 1]);
        }
    }

    /// The diagnostics (of the document it was updated for) that start by
    /// `range.end` and end at `range.start` or later, in order.
    fn find<'a>(&self, diagnostics: &'a [lint::Diagnostic], range: std::ops::RangeInclusive<usize>) -> Vec<&'a lint::Diagnostic> {
        let below = diagnostics.partition_point(|d| d.range.start <= *range.end());
        let mut found = Vec::new();
        // (node, first leaf under it, leaves under it)
        let mut stack = vec![(1, 0, self.leaves)];
        while let Some((node, first, len)) = stack.pop() {
            if first >= below || self.tree.get(node).is_none_or(|&end| end < *range.start()) {
                continue;
            }
            if len == 1 {
                found.push(&diagnostics[first]);
            } else {
                // The left half after the right, so it's taken first.
                stack.push((2 * node + 1, first + len / 2, len / 2));
                stack.push((2 * node, first, len / 2));
            }
        }
        found
    }
}

#[derive(Default)]
pub struct FrameLayout {
    text_bounds: Bounds<Pixels>,
    line_height: Pixels,
    backgrounds: Vec<PaintQuad>,
    guides: Vec<PaintQuad>,
    search: Vec<PaintQuad>,
    selections: Vec<PaintQuad>,
    lines: Vec<(Point<Pixels>, ShapedLine)>,
    cursors: Vec<PaintQuad>,
    numbers: Vec<(Point<Pixels>, ShapedLine)>,
    gutter_marks: Vec<PaintQuad>,
    /// Shapes that aren't rectangles (logpoints' diamonds).
    gutter_paths: Vec<(gpui::Path, Hsla)>,
    /// Fold arrows: bounds, icon and color.
    fold_icons: Vec<(Bounds<Pixels>, &'static str, Hsla)>,
    /// Text over the gutter's marks (bookmarks' mnemonics).
    gutter_labels: Vec<(Point<Pixels>, ShapedLine)>,
    inline_bgs: Vec<PaintQuad>,
    /// Code lens titles, for the pointer cursor.
    lens_bounds: Vec<Bounds<Pixels>>,
    lens_hitboxes: Vec<Hitbox>,
    /// The ⌘/Ctrl-hover link's word, for the pointer cursor.
    link_bounds: Option<Bounds<Pixels>>,
    link_hitbox: Option<Hitbox>,
    inline_texts: Vec<(Point<Pixels>, ShapedLine)>,
    scrollbar: Vec<PaintQuad>,
    /// The minimap's background, blocks and slider, painted inside its bounds.
    minimap: Vec<PaintQuad>,
    minimap_bounds: Option<Bounds<Pixels>>,
    /// The scrollbar's (or minimap's) strip, for its cursor and hover.
    scrollbar_track: Option<Bounds<Pixels>>,
    scrollbar_hitbox: Option<Hitbox>,
    h_scrollbar_track: Option<Bounds<Pixels>>,
    h_scrollbar_hitbox: Option<Hitbox>,
    sticky_bgs: Vec<PaintQuad>,
    sticky_lines: Vec<(Point<Pixels>, ShapedLine)>,
    sticky_numbers: Vec<(Point<Pixels>, ShapedLine)>,
    hitbox: Option<Hitbox>,
}

struct EditorElement {
    editor: Entity<Editor>,
}

impl Element for EditorElement {
    type RequestLayoutState = ();
    type PrepaintState = FrameLayout;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> FrameLayout {
        let mut frame = self
            .editor
            .update(cx, |editor, cx| editor.layout_frame(bounds, window, cx));
        frame.hitbox = Some(window.insert_hitbox(frame.text_bounds, HitboxBehavior::Normal));
        // Over the text's, so a code lens shows it can be clicked.
        frame.lens_hitboxes = frame.lens_bounds.iter().map(|b| window.insert_hitbox(*b, HitboxBehavior::Normal)).collect();
        frame.link_hitbox = frame.link_bounds.map(|b| window.insert_hitbox(b, HitboxBehavior::Normal));
        frame.scrollbar_hitbox = frame.scrollbar_track.map(|b| window.insert_hitbox(b, HitboxBehavior::Normal));
        frame.h_scrollbar_hitbox = frame.h_scrollbar_track.map(|b| window.insert_hitbox(b, HitboxBehavior::Normal));
        frame
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        frame: &mut FrameLayout,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus_handle = self.editor.read(cx).focus_handle.clone();
        window.handle_input(&focus_handle, ElementInputHandler::new(bounds, self.editor.clone()), cx);
        if let Some(hitbox) = frame.hitbox.as_ref() {
            window.set_cursor_style(CursorStyle::IBeam, hitbox);
        }
        for hitbox in frame.lens_hitboxes.iter().chain(&frame.link_hitbox) {
            window.set_cursor_style(CursorStyle::PointingHand, hitbox);
        }
        // Drags anywhere in the window and past it: the editor's own move
        // listener hears only moves over the editor. (In the capture phase,
        // so views under the pointer can't keep them.)
        let editor = self.editor.clone();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
            if phase == gpui::DispatchPhase::Capture && event.pressed_button == Some(MouseButton::Left) && editor.read(cx).dragging() {
                editor.update(cx, |e, cx| e.on_mouse_drag(event, window, cx));
            }
        });
        let hovered: [(Option<Hitbox>, fn(&mut Editor) -> &mut bool); 2] =
            [(frame.scrollbar_hitbox.clone(), |e| &mut e.scrollbar_hovered), (frame.h_scrollbar_hitbox.clone(), |e| &mut e.h_scrollbar_hovered)];
        for (hitbox, flag) in hovered {
            let Some(hitbox) = hitbox else { continue };
            window.set_cursor_style(CursorStyle::Arrow, &hitbox);
            // Anywhere in the window: leaving the editor straight from the bar
            // ends its hover too.
            let editor = self.editor.clone();
            window.on_mouse_event(move |_: &MouseMoveEvent, phase, window, cx| {
                let over = hitbox.is_hovered(window);
                if phase == gpui::DispatchPhase::Bubble {
                    editor.update(cx, |e, cx| {
                        let hovered = flag(e);
                        if *hovered != over {
                            *hovered = over;
                            cx.notify();
                        }
                    });
                }
            });
        }

        let line_height = frame.line_height;
        for q in frame.backgrounds.drain(..) {
            window.paint_quad(q);
        }
        window.with_content_mask(Some(ContentMask { bounds: frame.text_bounds }), |window| {
            for q in frame.guides.drain(..) {
                window.paint_quad(q);
            }
            for q in frame.search.drain(..) {
                window.paint_quad(q);
            }
            for q in frame.selections.drain(..) {
                window.paint_quad(q);
            }
            for q in frame.inline_bgs.drain(..) {
                window.paint_quad(q);
            }
            for (origin, line) in &frame.lines {
                line.paint(*origin, line_height, gpui::TextAlign::Left, None, window, cx).ok();
            }
            for (origin, line) in &frame.inline_texts {
                line.paint(*origin, line_height, gpui::TextAlign::Left, None, window, cx).ok();
            }
            for q in frame.cursors.drain(..) {
                window.paint_quad(q);
            }
        });
        for (origin, line) in &frame.numbers {
            line.paint(*origin, line_height, gpui::TextAlign::Left, None, window, cx).ok();
        }
        for q in frame.gutter_marks.drain(..) {
            window.paint_quad(q);
        }
        for (path, color) in frame.gutter_paths.drain(..) {
            window.paint_path(path, color);
        }
        for (bounds, icon, color) in frame.fold_icons.drain(..) {
            window.paint_svg(bounds, icon.into(), None, gpui::TransformationMatrix::unit(), color, cx).ok();
        }
        for (origin, line) in &frame.gutter_labels {
            line.paint(*origin, line_height, gpui::TextAlign::Left, None, window, cx).ok();
        }
        // Sticky scroll's pinned lines, over everything but the scrollbar.
        for q in frame.sticky_bgs.drain(..) {
            window.paint_quad(q);
        }
        window.with_content_mask(Some(ContentMask { bounds: frame.text_bounds }), |window| {
            for (origin, line) in &frame.sticky_lines {
                line.paint(*origin, line_height, gpui::TextAlign::Left, None, window, cx).ok();
            }
        });
        for (origin, line) in &frame.sticky_numbers {
            line.paint(*origin, line_height, gpui::TextAlign::Left, None, window, cx).ok();
        }
        if let Some(bounds) = frame.minimap_bounds {
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                for q in frame.minimap.drain(..) {
                    window.paint_quad(q);
                }
            });
        }
        for q in frame.scrollbar.drain(..) {
            window.paint_quad(q);
        }
    }
}

#[cfg(test)]
mod hunk_tests {
    use super::*;
    use gpui::TestAppContext;

    /// Rollback right after an edit (a format, Replace All), before the
    /// change markers are diffed again, acts on the text as it is: the
    /// popover's change, wherever the edit moved it, not the rows it had.
    #[gpui::test]
    fn rollback_acts_on_the_text_as_it_is(cx: &mut TestAppContext) {
        let editor = cx.new(|cx| Editor::new(Document::from_text("a\nB\nc\nd\n".into(), Some(std::path::PathBuf::from("/x/a.txt"))), cx));
        let doc = editor.read_with(cx, |e, _| e.doc.clone());
        let diff = cx.new(|cx| DocumentDiff::new(&doc, cx));
        editor.update(cx, |e, cx| e.set_git_diff(diff.clone(), cx));
        diff.update(cx, |d, cx| d.set_base(None, Some("a\nb\nc\nd\n".into()), None, cx));
        cx.run_until_parked();
        assert_eq!(editor.read_with(cx, |e, _| e.hunk_rows()), [1..2]);
        editor.update(cx, |e, cx| {
            e.open_hunk = Some(0);
            // Two lines above it: the hunk's rows are stale until the re-diff.
            e.replace_ranges(vec![(0..0, "x\ny\n".into())], cx);
            e.rollback_current_hunk(cx);
        });
        assert_eq!(editor.read_with(cx, |e, cx| e.text(cx)), "x\ny\na\nb\nc\nd\n");

        // A re-diff keeps the popover on its change, at its new index.
        editor.update(cx, |e, cx| e.replace_ranges(vec![(6..7, "B".into())], cx));
        cx.executor().advance_clock(Duration::from_millis(200));
        cx.run_until_parked();
        editor.update(cx, |e, cx| {
            assert_eq!(e.hunk_rows(), [0..2, 3..4]);
            e.open_hunk = Some(1);
            e.replace_ranges(vec![(0..4, String::new())], cx);
        });
        cx.executor().advance_clock(Duration::from_millis(200));
        cx.run_until_parked();
        editor.read_with(cx, |e, _| {
            assert_eq!(e.hunk_rows(), [1..2]);
            assert_eq!(e.open_hunk, Some(0));
        });
    }
}

#[cfg(test)]
mod save_tests {
    use super::*;
    use gpui::TestAppContext;

    /// Save writes in the background: the tab is unsaved until the file has
    /// the text, the save goes on if nothing waits for it, and a save made
    /// here and now (closing) overtakes one still being written.
    #[gpui::test]
    fn saves_in_the_background(cx: &mut TestAppContext) {
        let dir = std::env::temp_dir().join(format!("kuana-editor-saves-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.txt");
        std::fs::write(&path, "one\n").unwrap();
        let editor = cx.new(|cx| Editor::new(Document::open(&path).unwrap(), cx));
        editor.update(cx, |e, cx| e.replace_ranges(vec![(0..0, "zero ".into())], cx));
        let saving = editor.update(cx, |e, cx| e.save_in_background(cx));
        editor.read_with(cx, |e, cx| assert!(e.doc.read(cx).is_dirty() && e.doc.read(cx).is_being_saved()));
        cx.run_until_parked();
        assert!(futures::FutureExt::now_or_never(saving).is_some_and(|saved| saved.is_ok()));
        editor.read_with(cx, |e, cx| assert!(!e.doc.read(cx).is_dirty() && !e.doc.read(cx).is_being_saved()));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "zero one\n");

        // Nothing waits for it: written all the same.
        editor.update(cx, |e, cx| e.replace_ranges(vec![(0..0, "a ".into())], cx));
        drop(editor.update(cx, |e, cx| e.save_in_background(cx)));
        cx.run_until_parked();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "a zero one\n");

        editor.update(cx, |e, cx| e.replace_ranges(vec![(0..0, "b ".into())], cx));
        drop(editor.update(cx, |e, cx| e.save_in_background(cx)));
        editor.update(cx, |e, cx| e.save(cx)).unwrap();
        editor.read_with(cx, |e, cx| assert!(!e.doc.read(cx).is_dirty()));
        cx.run_until_parked();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "b a zero one\n");
        editor.read_with(cx, |e, cx| assert!(!e.doc.read(cx).is_dirty() && !e.doc.read(cx).changed_on_disk()));
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Save's "Reload" for a file changed on disk: the file's text replaces
    /// the unsaved edits, carets follow it, and undo brings the edits back.
    #[gpui::test]
    fn reverts_to_the_file(cx: &mut TestAppContext) {
        let dir = std::env::temp_dir().join(format!("kuana-editor-revert-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.txt");
        std::fs::write(&path, "one\ntwo\nthree\n").unwrap();
        let editor = cx.new(|cx| Editor::new(Document::open(&path).unwrap(), cx));
        editor.update(cx, |e, cx| {
            e.replace_ranges(vec![(4..7, "mine".into())], cx);
            e.set_selections(vec![Selection::cursor(9)], 0, cx);
        });
        std::fs::write(&path, "zero\none\ntwo\nthree\n").unwrap();
        let later = std::time::SystemTime::now() + Duration::from_secs(5);
        std::fs::File::options().write(true).open(&path).unwrap().set_modified(later).unwrap();

        assert!(editor.update(cx, |e, cx| e.revert(cx)).unwrap());
        editor.read_with(cx, |e, cx| {
            let doc = e.doc.read(cx);
            assert_eq!(doc.rope().to_string(), "zero\none\ntwo\nthree\n");
            assert!(!doc.is_dirty() && !doc.changed_on_disk());
            // Still at the start of "three".
            assert_eq!(e.selections[0].head, 13);
        });
        editor.update(cx, |e, cx| e.doc.update(cx, |d, _| d.undo()));
        editor.read_with(cx, |e, cx| assert_eq!(e.doc.read(cx).rope().to_string(), "one\nmine\nthree\n"));
        std::fs::remove_dir_all(&dir).ok();
    }
}

#[cfg(test)]
mod blame_tests {
    use super::*;

    /// A row is followed back to the blamed text through the edits since:
    /// lines above and below keep their commit, a line edited isn't
    /// committed until its text is the same again, and a line break added
    /// at either end of a line leaves the line its commit.
    #[test]
    fn blamed_rows_follow_edits() {
        let mut doc = Document::from_text("a\nb\nc\n".into(), None);
        let commit = |summary: &str| BlameLine { author: "A".into(), time: 0, summary: summary.into(), sha: summary.into(), uncommitted: false };
        let git_file = GitFile { root: "/r".into(), rel: "f".into(), user_name: None, head: None };
        let lines = git::FileBlame::of(vec![commit("a"), commit("b"), commit("c")], vec![0, 1, 2]);
        let blame = Blame { git_file, doc: doc.id(), version: doc.version(), text: doc.rope().clone(), lines };
        let shown = |doc: &Document| -> Vec<String> {
            (0..doc.line_count() - 1)
                .map(|row| match blame.line(row, doc).expect("followed") {
                    Some(line) if line.uncommitted => "new".to_string(),
                    Some(line) => line.summary,
                    None => "-".to_string(),
                })
                .collect()
        };
        assert_eq!(shown(&doc), ["a", "b", "c"]);
        doc.edit(vec![(1..1, "x".into())], &[], EditKind::Other);
        assert_eq!(shown(&doc), ["new", "b", "c"]);
        doc.undo();
        assert_eq!(shown(&doc), ["a", "b", "c"]);
        // Enter at the end of `a`, then at the start of `c`.
        doc.edit(vec![(1..1, "\n".into())], &[], EditKind::Other);
        let c = doc.line_start(3);
        doc.edit(vec![(c..c, "\n".into())], &[], EditKind::Other);
        assert_eq!(shown(&doc), ["a", "new", "b", "new", "c"]);
        // Lines added above move the rest down.
        doc.edit(vec![(0..0, "x\ny\n".into())], &[], EditKind::Other);
        assert_eq!(shown(&doc), ["new", "new", "a", "new", "b", "new", "c"]);

        // A last line without a line break keeps its commit when it gets one.
        let mut doc = Document::from_text("a\nb".into(), None);
        let lines = git::FileBlame::of(vec![commit("a"), commit("b")], vec![0, 1]);
        let blame = Blame { git_file: blame.git_file.clone(), doc: doc.id(), version: doc.version(), text: doc.rope().clone(), lines };
        doc.edit(vec![(3..3, "\n".into())], &[], EditKind::Other);
        let summary = |row| blame.line(row, &doc).flatten().map(|l| if l.uncommitted { "new".to_string() } else { l.summary });
        assert_eq!((summary(0), summary(1)), (Some("a".into()), Some("b".into())));
    }
}

#[cfg(test)]
mod lint_tests {
    use super::*;
    use gpui::TestAppContext;

    /// Syntax errors come from the document's tree, and where a language
    /// server reports them (or they're turned off) nothing runs at all.
    #[gpui::test]
    fn syntax_errors_unless_a_server_reports_them(cx: &mut TestAppContext) {
        let doc = Document::from_text("fn main() {\n    let x = ;\n}\n".into(), Some("a.rs".into()));
        let editor = cx.new(|cx| Editor::new(doc, cx));
        cx.run_until_parked();
        let syntax_errors = |editor: &Entity<Editor>, cx: &mut TestAppContext| {
            editor.read_with(cx, |e, cx| e.doc.read(cx).diagnostics.iter().filter(|d| d.rule == "syntax").count())
        };
        assert_eq!(syntax_errors(&editor, cx), 1);
        editor.update(cx, |e, cx| {
            e.lsp.active = true;
            e.replace_ranges(vec![(0..0, " ".into())], cx);
            assert!(e.lint_task.is_none(), "nothing to run");
        });
        assert_eq!(syntax_errors(&editor, cx), 0);
        editor.update(cx, |e, cx| {
            e.lsp.active = false;
            e.file_settings.syntax_errors = false;
            e.replace_ranges(vec![(0..0, " ".into())], cx);
            assert!(e.lint_task.is_none());
            e.file_settings.syntax_errors = true;
            e.replace_ranges(vec![(0..0, " ".into())], cx);
        });
        // After the pause after typing.
        cx.executor().advance_clock(Duration::from_millis(200));
        cx.run_until_parked();
        assert_eq!(syntax_errors(&editor, cx), 1);
    }

    /// A TypeScript server reports what the built-in JavaScript rules would,
    /// so with one serving the file only its problems show, as in Zed.
    #[gpui::test]
    fn builtin_js_rules_step_aside_for_a_server(cx: &mut TestAppContext) {
        let doc = Document::from_text("var a = 1;\nif (a == 2) { debugger; }\n".into(), Some("a.js".into()));
        let editor = cx.new(|cx| Editor::new(doc, cx));
        cx.run_until_parked();
        let count = |editor: &Entity<Editor>, cx: &mut TestAppContext| editor.read_with(cx, |e, cx| e.doc.read(cx).diagnostics.len());
        assert!(count(&editor, cx) >= 3, "no-var, eqeqeq, no-debugger");
        editor.update(cx, |e, cx| {
            e.lsp.active = true;
            e.replace_ranges(vec![(0..0, " ".into())], cx);
        });
        cx.executor().advance_clock(Duration::from_millis(200));
        cx.run_until_parked();
        assert_eq!(count(&editor, cx), 0);
    }
}

#[cfg(test)]
mod block_tests {
    use gpui::{AppContext, TestAppContext};

    use super::*;

    #[test]
    fn wraps_between_words() {
        assert_eq!(wrap_words("expected `i32`, found `&str`", 12), ["expected", "`i32`, found", "`&str`"]);
        assert_eq!(wrap_words("short", 40), ["short"]);
    }

    #[gpui::test]
    fn the_caret_lines_problems_show_in_full_when_the_hint_cant(cx: &mut TestAppContext) {
        let editor = cx.new(|cx| Editor::new(Document::from_text("let x = 1;\nlet y = 2;\n".into(), None), cx));
        let problem = |at: usize, message: &str| lint::Diagnostic {
            range: at..at + 1,
            severity: lint::Severity::Error,
            message: message.into(),
            rule: "e".into(),
            unnecessary: false,
        };
        editor.update(cx, |e, cx| {
            // 50 columns of text.
            e.layout = Some(LayoutSnapshot {
                bounds: Bounds::default(),
                text_left: px(0.),
                line_height: px(20.),
                char_width: px(8.),
                gutter_width: px(0.),
                rows_per_page: 10,
                wrap_width: px(400.),
            });
            // Fits after the code: the end-of-line hint is enough.
            e.doc.as_mut(cx).set_lsp_diagnostics(vec![problem(4, "unused")]);
            assert!(e.caret_problem_rows(cx).is_empty());
            // Several lines: each gets a row, under the line.
            e.doc.as_mut(cx).set_lsp_diagnostics(vec![problem(4, "mismatched types\nexpected `i32`")]);
            let rows: Vec<String> = e.caret_problem_rows(cx).into_iter().map(|(_, t)| t).collect();
            assert_eq!(rows, ["mismatched types", "expected `i32`"]);
            assert_eq!(*e.block_rows(cx), [(1, 2)]);
            // Folded, the line's problems go under the lines its fold hides.
            e.folds.fold_rows(e.doc.read(cx), 1, 1);
            assert_eq!(*e.block_rows(cx), [(2, 2)]);
            e.folds.unfold_where(|_| true);
            // Two problems on the line: both.
            e.doc.as_mut(cx).set_lsp_diagnostics(vec![problem(0, "first"), problem(4, "second")]);
            assert_eq!(e.caret_problem_rows(cx).len(), 2);
            // Another line's problems don't show; nor with several carets.
            e.set_selections(vec![Selection::cursor(12)], 0, cx);
            assert!(e.caret_problem_rows(cx).is_empty());
            e.set_selections(vec![Selection::cursor(0), Selection::cursor(12)], 0, cx);
            assert!(e.caret_problem_rows(cx).is_empty());
        });
    }

    #[gpui::test]
    fn next_problem_steps_through_the_files_problems(cx: &mut TestAppContext) {
        let editor = cx.new(|cx| Editor::new(Document::from_text("let a = 1;\nlet b = 2;\nlet c = 3;\n".into(), None), cx));
        let at = |start: usize, severity: lint::Severity| lint::Diagnostic { range: start..start + 1, severity, message: "m".into(), rule: "r".into(), unnecessary: false };
        editor.update(cx, |e, cx| {
            // A language server's problem, a built-in one, and a hint, which isn't one.
            e.doc.as_mut(cx).set_lsp_diagnostics(vec![at(15, lint::Severity::Warning), at(26, lint::Severity::Hint)]);
            e.doc.as_mut(cx).set_builtin_diagnostics(vec![at(4, lint::Severity::Error)]);
            let mut steps = Vec::new();
            for forward in [true, true, true, false, false] {
                e.jump_to_problem(forward, cx);
                steps.push(e.primary_selection().head);
            }
            // In document order, around the end both ways.
            assert_eq!(steps, [4, 15, 4, 15, 4]);
        });
    }

    #[gpui::test]
    fn occurrences_of_a_word_at_the_caret_are_whole_words(cx: &mut TestAppContext) {
        let editor = cx.new(|cx| Editor::new(Document::from_text("foo foobar Foo foo_x foo\nfoo\n".into(), None), cx));
        editor.update(cx, |e, cx| {
            let selected = |e: &Editor| e.selections.iter().map(Selection::range).collect::<Vec<_>>();
            // From a caret: its word, then the same word, matching case.
            e.set_selections(vec![Selection::cursor(1)], 0, cx);
            for _ in 0..4 {
                e.add_next_occurrence(cx);
            }
            assert_eq!(selected(e), [0..3, 21..24, 25..28]);
            // Selected by hand: any match, still matching case.
            e.set_selections(vec![Selection { anchor: 0, head: 3 }], 0, cx);
            e.add_next_occurrence(cx);
            assert_eq!(selected(e), [0..3, 4..7]);
            // Select All Occurrences from a caret: whole words too.
            e.set_selections(vec![Selection::cursor(22)], 0, cx);
            e.select_occurrences(cx);
            assert_eq!(selected(e), [0..3, 21..24, 25..28]);
        });
    }

    #[test]
    fn occurrences_are_found_across_the_ropes_chunks() {
        let needle = "abcdefghijklmnopqrstuvwxyz0123456789ABCD";
        let text: String = (0..200).map(|i| format!("{needle}-{i:04}|")).collect();
        let doc = Document::from_text(text.clone(), None);
        assert!(doc.rope().chunks().count() > 4);
        for from in (0..text.len()).step_by(7) {
            let expected = text[from..].find(needle).map(|i| i + from);
            assert_eq!(find_occurrence(&doc, needle, from, text.len(), false), expected, "from {from}");
        }
        // Only matches starting before `to`; whole words with word characters around fail.
        assert_eq!(find_occurrence(&doc, needle, 1, 46, false), None);
        assert_eq!(find_occurrence(&doc, needle, 0, 1, false), Some(0));
        assert_eq!(find_occurrence(&doc, "efgh", 0, text.len(), true), None);
        assert_eq!(find_occurrence(&doc, "-0001|", 0, text.len(), true), Some(86));
    }

    #[test]
    fn problems_are_found_around_the_file() {
        let starts = [5, 5, 20, 40];
        assert_eq!(problem_from(&starts, 0, true), Some(5));
        assert_eq!(problem_from(&starts, 5, true), Some(20));
        assert_eq!(problem_from(&starts, 40, true), Some(5));
        assert_eq!(problem_from(&starts, 30, false), Some(20));
        assert_eq!(problem_from(&starts, 5, false), Some(40));
        assert_eq!(problem_from(&[], 3, true), None);
    }
}

#[cfg(test)]
mod text_field_tests {
    use gpui::{AppContext, TestAppContext};

    use super::*;

    #[gpui::test]
    fn text_fields_take_brackets_and_quotes_as_typed(cx: &mut TestAppContext) {
        let typed = |editor: &Entity<Editor>, text: &str, cx: &mut TestAppContext| {
            editor.update(cx, |e, cx| {
                for c in text.chars() {
                    e.insert(&c.to_string(), cx);
                }
                e.text(cx)
            })
        };
        // A search for `fn new(` finds that, not `fn new()`.
        let search = cx.new(|cx| Editor::single_line("Find", cx));
        assert_eq!(typed(&search, "fn new(", cx), "fn new(");
        assert_eq!(typed(&search, ")", cx), "fn new()");
        let message = cx.new(|cx| Editor::multi_line("Commit message", cx));
        assert_eq!(typed(&message, "Fix \"quotes\" [x]", cx), "Fix \"quotes\" [x]");
        // The code editor pairs them.
        let code = cx.new(|cx| Editor::new(Document::empty(), cx));
        assert_eq!(typed(&code, "f(", cx), "f()");
    }
}

#[cfg(test)]
mod editing_tests {
    use gpui::{AppContext, TestAppContext};

    use super::*;

    /// An editor of `text` as the file `name`, its caret where `|` is.
    fn open(cx: &mut TestAppContext, name: &str, text: &str) -> Entity<Editor> {
        let at = text.find('|').expect("a caret");
        let text = text.replacen('|', "", 1);
        let editor = cx.new(|cx| Editor::new(Document::from_text(text, Some(name.into())), cx));
        editor.update(cx, |e, cx| e.set_selections(vec![Selection::cursor(at)], 0, cx));
        editor
    }

    /// The text with `|` at the caret.
    fn shown(editor: &Entity<Editor>, cx: &mut TestAppContext) -> String {
        editor.read_with(cx, |e, cx| {
            let mut text = e.text(cx);
            text.insert(e.primary_selection().head, '|');
            text
        })
    }

    fn typed(editor: &Entity<Editor>, keys: &str, cx: &mut TestAppContext) -> String {
        for c in keys.chars() {
            editor.update(cx, |e, cx| e.insert(&c.to_string(), cx));
            // Background parses land between keys, as they do while typing.
            cx.run_until_parked();
        }
        shown(editor, cx)
    }

    fn commented(name: &str, text: &str, cx: &mut TestAppContext) -> String {
        let editor = open(cx, name, text);
        editor.update(cx, |e, cx| e.toggle_line_comments(cx));
        shown(&editor, cx)
    }

    #[gpui::test]
    fn comments_follow_the_language_at_the_caret(cx: &mut TestAppContext) {
        let html = "<p>x</p>\n<script>\n  let a = 1;\n</script>\n";
        let at = |line: &str| {
            let i = html.find(line).unwrap();
            format!("{}|{}", &html[..i], &html[i..])
        };
        // JavaScript in a `<script>`; the HTML around it, `</script>` included.
        assert_eq!(commented("a.html", &at("let"), cx), "<p>x</p>\n<script>\n  // |let a = 1;\n</script>\n");
        assert_eq!(commented("a.html", &at("<p>"), cx), "<!-- |<p>x</p> -->\n<script>\n  let a = 1;\n</script>\n");
        assert_eq!(commented("a.html", &at("</script>"), cx), "<p>x</p>\n<script>\n  let a = 1;\n<!-- |</script> -->\n");
        // Rust in a Markdown fence, Markdown outside it.
        let md = "# Title\n\n```rust\n|fn main() {}\n```\n";
        assert_eq!(commented("a.md", md, cx), "# Title\n\n```rust\n// |fn main() {}\n```\n");
        assert_eq!(commented("a.md", "|# Title\n", cx), "<!-- |# Title -->\n");
        // Block comments too: CSS's in a `<style>`.
        let editor = open(cx, "a.html", "<style>\nbody { color: red; |}\n</style>\n");
        editor.update(cx, |e, cx| e.toggle_block_comments(cx));
        assert_eq!(shown(&editor, cx), "<style>\nbody { color: red; /* | */}\n</style>\n");
    }

    /// Backspace `n` times, parses landing between keys.
    fn backspaced(editor: &Entity<Editor>, n: usize, cx: &mut TestAppContext) -> String {
        for _ in 0..n {
            editor.update(cx, |e, cx| e.edit_selections(EditKind::Deleting, cx, |doc, s| (doc.prev_char_boundary(s.head)..s.head, String::new(), Some(0))));
            cx.run_until_parked();
        }
        shown(editor, cx)
    }

    #[gpui::test]
    fn tag_names_are_edited_together(cx: &mut TestAppContext) {
        // Typing in the opening tag's name renames the closing tag, and back.
        let html = open(cx, "a.html", "<div|>text</div>\n");
        assert_eq!(typed(&html, "x", cx), "<divx|>text</divx>\n");
        let closing = open(cx, "a.html", "<ul>\n  <li>a</li|>\n</ul>\n");
        assert_eq!(typed(&closing, "nk", cx), "<ul>\n  <link>a</link|>\n</ul>\n");

        // Emptied and typed again: still together, though `<>` has no name.
        let html = open(cx, "a.html", "<p>x</p|>\n");
        assert_eq!(backspaced(&html, 1, cx), "<>x</|>\n");
        assert_eq!(typed(&html, "span", cx), "<span>x</span|>\n");

        // One undo step puts both back.
        html.update(cx, |e, cx| e.undo_step(cx));
        assert_eq!(html.read_with(cx, |e, cx| e.text(cx)), "<>x</>\n");

        // A space or `>` ends the name: the pair isn't touched.
        let html = open(cx, "a.html", "<div|>x</div>\n");
        assert_eq!(typed(&html, " ", cx), "<div |>x</div>\n");

        // JSX, member names included.
        let tsx = open(cx, "a.tsx", "const a = <UI.Bu|tton>x</UI.Button>;\n");
        assert_eq!(typed(&tsx, "t", cx), "const a = <UI.But|tton>x</UI.Buttton>;\n");

        // Off by the setting.
        let html = open(cx, "a.html", "<div|>x</div>\n");
        html.update(cx, |e, _| e.file_settings.linked_editing = false);
        assert_eq!(typed(&html, "x", cx), "<divx|>x</div>\n");
    }

    #[gpui::test]
    fn pairs_follow_the_language_at_the_caret(cx: &mut TestAppContext) {
        // Rust has no `'` pair (lifetimes); a fence of it in Markdown neither.
        let rust = open(cx, "a.rs", "type T = |;\n");
        assert_eq!(typed(&rust, "Foo<'a>", cx), "type T = Foo<'a>|;\n");
        let md = open(cx, "a.md", "```rust\n|\n```\n");
        assert_eq!(typed(&md, "x: &'a (", cx), "```rust\nx: &'a (|)\n```\n");
        // JavaScript's `'` pairs, in a `<script>` too.
        let html = open(cx, "a.html", "<script>\nlet s = |;\n</script>\n");
        assert_eq!(typed(&html, "'", cx), "<script>\nlet s = '|';\n</script>\n");
    }

    #[gpui::test]
    fn only_closing_characters_typing_put_in_are_stepped_over(cx: &mut TestAppContext) {
        let js = open(cx, "a.js", "|\n");
        assert_eq!(typed(&js, "f(\"x\"", cx), "f(\"x\"|)\n");
        assert_eq!(typed(&js, ")", cx), "f(\"x\")|\n");
        // A `)` that was there is typed: the caret was never in a pair typing closed.
        let there = open(cx, "a.js", "f(g(|);\n");
        assert_eq!(typed(&there, ")", cx), "f(g()|);\n");
        // Moving out of a pair forgets it.
        let left = open(cx, "a.js", "|\n");
        typed(&left, "f(", cx);
        left.update(cx, |e, cx| e.set_selections(vec![Selection::cursor(0)], 0, cx));
        left.update(cx, |e, cx| e.set_selections(vec![Selection::cursor(2)], 0, cx));
        assert_eq!(typed(&left, ")", cx), "f()|)\n");
    }

    #[gpui::test]
    fn nothing_pairs_in_strings_and_comments(cx: &mut TestAppContext) {
        let string = open(cx, "a.rs", "let s = \"a|\";\n");
        assert_eq!(typed(&string, "(", cx), "let s = \"a(|\";\n");
        let comment = open(cx, "a.rs", "// see |\nfn f() {}\n");
        assert_eq!(typed(&comment, "(\"", cx), "// see (\"|\nfn f() {}\n");
        let python = open(cx, "a.py", "s = \"a |\"\n");
        assert_eq!(typed(&python, "'", cx), "s = \"a '|\"\n");
        // In a template string's `${…}` it's code again.
        let js = open(cx, "a.js", "let s = `${f|}`;\n");
        assert_eq!(typed(&js, "(", cx), "let s = `${f(|)}`;\n");
    }

    #[gpui::test]
    fn closing_lines_go_back_out(cx: &mut TestAppContext) {
        let rust = open(cx, "a.rs", "fn f() {\n    if x {\n        y();\n        |\n}\n");
        assert_eq!(typed(&rust, "}", cx), "fn f() {\n    if x {\n        y();\n    }|\n}\n");
        let call = open(cx, "a.py", "f(\n    a,\n    |\n");
        assert_eq!(typed(&call, ")", cx), "f(\n    a,\n)|\n");
        // Python's `else:` goes level with its `if`, not with the `for` inside.
        let python = open(cx, "a.py", "if x:\n    for y in z:\n        pass\n    |\n");
        assert_eq!(typed(&python, "else:", cx), "if x:\n    for y in z:\n        pass\nelse:|\n");
        let nested = open(cx, "a.py", "if x:\n    for y in z:\n        pass\n        |\n");
        assert_eq!(typed(&nested, "else:", cx), "if x:\n    for y in z:\n        pass\n    else:|\n");
        let shell = open(cx, "a.sh", "if true; then\n    echo\n    |\n");
        assert_eq!(typed(&shell, "fi", cx), "if true; then\n    echo\nfi|\n");
        // Undone together with the typing.
        python.update(cx, |e, cx| e.undo_step(cx));
        assert_eq!(shown(&python, cx), "if x:\n    for y in z:\n        pass\n    |\n");
    }

    #[gpui::test]
    fn pasted_lines_are_indented_as_a_block(cx: &mut TestAppContext) {
        let pasted = |name: &str, text: &str, clip: &str, indent: Option<usize>, cx: &mut TestAppContext| {
            let editor = open(cx, name, text);
            editor.update(cx, |e, cx| e.paste_text(clip.into(), indent, cx));
            shown(&editor, cx)
        };
        let rust = "fn main() {\n    |\n}\n";
        let want = "fn main() {\n    if x {\n        y();\n    }|\n}\n";
        // From another editor, selected from its first word…
        assert_eq!(pasted("a.rs", rust, "if x {\n            y();\n        }", None, cx), want);
        // …from Kuana, which says how far its first line was indented…
        assert_eq!(pasted("a.rs", rust, "if x {\n            y();\n        }", Some(8), cx), want);
        // …or whole lines.
        assert_eq!(pasted("a.rs", rust, "        if x {\n            y();\n        }", None, cx), want);
        // A Python block keeps its shape; after code on the line, by that line's indentation.
        let python = pasted("a.py", "def f():\n    |\n", "if a:\n    b()\nelse:\n    c()", None, cx);
        assert_eq!(python, "def f():\n    if a:\n        b()\n    else:\n        c()|\n");
        let after = pasted("a.rs", "fn f() {\n    let v = |\n}\n", "vec![\n    1,\n]", None, cx);
        assert_eq!(after, "fn f() {\n    let v = vec![\n        1,\n    ]|\n}\n");
        // At a line's start the first line keeps its indentation, the others follow it.
        assert_eq!(pasted("a.rs", "|\n", "  a\n    b", None, cx), "  a\n    b|\n");
        assert_eq!(pasted("a.rs", "|\n", "if x {\n        y();\n    }", Some(4), cx), "if x {\n    y();\n}|\n");
        // In prose, as it was copied.
        assert_eq!(pasted("a.md", "- |\n", "a\n    b", None, cx), "- a\n    b|\n");
    }
}

#[cfg(test)]
mod display_tests {
    use super::*;

    #[test]
    fn control_characters_show_as_symbols() {
        let symbols: Vec<Option<&str>> =
            ['\0', '\x0b', '\x0c', '\r', '\x1b', '\x7f', '\u{85}', '\u{2028}', '\u{2029}'].into_iter().map(control_symbol).collect();
        let expected = ["␀", "␋", "␌", "␍", "␛", "␡", "NEL", "LS", "PS"];
        assert_eq!(symbols, expected.map(Some));
        for plain in ['\t', ' ', 'a', '\u{a0}', 'é', '—', '\u{2027}', '\u{202a}'] {
            assert_eq!(control_symbol(plain), None, "{plain:?}");
        }
        // The quick check agrees with the table, byte by byte.
        for c in ('\0'..='\u{3000}').filter(|&c| c != '\t' && c != '\n') {
            assert_eq!(has_tabs_or_controls(&format!("a{c}b")), control_symbol(c).is_some(), "{c:?}");
        }
    }

    /// Restyling walks runs and ranges once; it cuts and restyles as
    /// checking every range for every piece would.
    #[test]
    fn restyled_runs_are_cut_at_the_ranges() {
        let run = |len: usize| TextRun { len, font: font("Test"), color: gpui::black(), background_color: None, underline: None, strikethrough: None };
        let runs = vec![run(4), run(6), run(3), run(7)];
        let ranges = [1..2, 3..5, 5..5, 9..13, 15..20];
        let restyled = restyle_runs(runs, &ranges, |piece| piece.underline = Some(UnderlineStyle::default()));
        let pieces: Vec<(usize, bool)> = restyled.iter().map(|r| (r.len, r.underline.is_some())).collect();
        assert_eq!(
            pieces,
            [(1, false), (1, true), (1, false), (1, true), (1, true), (4, false), (1, true), (3, true), (2, false), (5, true)]
        );
    }

    #[test]
    fn symbols_map_to_their_one_character() {
        // A form feed, a line separator and a tab: "a␌bLSc  d".
        let line = "a\x0cb\u{2028}c\td";
        let dl = DisplayLine::new(line, 4);
        assert_eq!(dl.text, "a␌bLSc  d");
        assert_eq!(dl.controls, [1..4, 5..7]);
        let (ff, b, ls, c, tab, d) = (1, 2, 3, 6, 7, 8);
        let shown: Vec<usize> = [ff, b, ls, c, tab, d, line.len()].map(|col| dl.to_display(col)).to_vec();
        assert_eq!(shown, [1, 4, 5, 7, 8, 10, 11]);
        // A click before or after a symbol is at its character or the next.
        assert_eq!((dl.to_buffer(1), dl.to_buffer(4), dl.to_buffer(5), dl.to_buffer(7)), (ff, b, ls, c));
        // Without tabs or control characters, the text is the line itself.
        let plain = DisplayLine::new("a — b", 4);
        assert!(plain.controls.is_empty() && plain.map.is_none());
    }

    /// A tab after a hint goes to the stop after the hint's columns, as if
    /// the hint were text; a window of the line from a break agrees.
    #[test]
    fn tabs_after_hints_count_the_hint() {
        // "a" + ": i32" (5 columns) ends at column 6; the tab goes to 8.
        let line = "a\tb\tc";
        let dl = DisplayLine::with_inlays(line, 4, &[(1, ": i32", false, false)]);
        assert_eq!(dl.text, "a: i32  b   c");
        // With padding on both sides: "a : i32 " ends at 8, the tab takes 4.
        let padded = DisplayLine::with_inlays(line, 4, &[(1, ": i32", true, true)]);
        assert_eq!(padded.text, "a : i32     b   c");
        let from = wrap::Resume { byte: 1, ix: 1, col: 1 };
        let part = DisplayLine::window(&line[1..], from, 4, &[(1, ": i32", true, true)]);
        assert_eq!(part.slice(1..padded.end()), &padded.text[1..]);
    }
}

/// What a frame does doesn't grow with the document: lists as long as the
/// document (carets, matches, problems, lenses) are looked up for the rows
/// on screen, or kept from frame to frame until they change, and a long
/// line is built only where it shows.
#[cfg(test)]
mod todo_tests {
    use super::*;
    use crate::syntax::Highlight;

    #[test]
    fn todo_ranges_cover_the_comment_from_the_word() {
        let regex = crate::todo::regex(&crate::todo::DEFAULT_PATTERNS.map(String::from)).unwrap();
        let rope = ropey::Rope::from_str("let todo = 1; /* fixme: later */ x\n");
        let comment = 14..32;
        let highlights = vec![(4..8, Highlight::Variable), (comment.clone(), Highlight::Comment)];
        let line = 0..rope.len_bytes() - 1;
        let ranges = todo_ranges(&regex, &highlights, line.clone(), Some("*/"), &rope);
        let text = rope.to_string();
        assert_eq!(ranges.iter().map(|r| &text[r.clone()]).collect::<Vec<_>>(), ["fixme: later"]);
        // Only the part of a long line on screen.
        assert!(todo_ranges(&regex, &highlights, 0..10, Some("*/"), &rope).is_empty());
    }
}

#[cfg(test)]
mod frame_tests {
    use std::{cell::RefCell, rc::Rc};

    use gpui::{AppContext, TestAppContext, VisualTestContext};

    use super::*;

    const LINES: usize = 10_000;
    const LINE: &str = "let e = e + e * e - e / e; // e e e e e e e e e e e e e\n";

    /// A view whose element lays the editor out (as `EditorElement` does,
    /// which layout needs: it's in a view's draw) and keeps the frame.
    struct Host {
        editor: Entity<Editor>,
        frame: Rc<RefCell<Option<FrameLayout>>>,
    }

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            Probe { editor: self.editor.clone(), frame: self.frame.clone() }
        }
    }

    struct Probe {
        editor: Entity<Editor>,
        frame: Rc<RefCell<Option<FrameLayout>>>,
    }

    impl Element for Probe {
        type RequestLayoutState = ();
        type PrepaintState = ();

        fn id(&self) -> Option<ElementId> {
            None
        }

        fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
            None
        }

        fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, ()) {
            let mut style = Style::default();
            style.size.width = relative(1.).into();
            style.size.height = relative(1.).into();
            (window.request_layout(style, [], cx), ())
        }

        fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), window: &mut Window, cx: &mut App) {
            let frame = self.editor.update(cx, |e, cx| e.layout_frame(bounds, window, cx));
            *self.frame.borrow_mut() = Some(frame);
        }

        fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), _: &mut (), _: &mut Window, _: &mut App) {}
    }

    /// An editor of `text`, focused, in a window 800 by 600, without soft
    /// wrap (long lines break at a fixed column then).
    fn editor(text: String, cx: &mut TestAppContext) -> (Entity<Editor>, Entity<Host>, &mut VisualTestContext) {
        cx.update(|cx| cx.set_global(Theme::blank_for_tests()));
        // Made in the window, as the app makes editors: their tasks find it there (`update_in`).
        let cx = cx.add_empty_window();
        let editor = cx.new(|cx| {
            let mut e = Editor::new(Document::from_text(text, None), cx);
            e.soft_wrap = false;
            e
        });
        let host = cx.new(|_| Host { editor: editor.clone(), frame: Rc::default() });
        cx.update(|window, cx| {
            window.activate_window();
            window.focus(&editor.focus_handle(cx), cx);
        });
        cx.run_until_parked();
        (editor, host, cx)
    }

    fn frame(host: &Entity<Host>, cx: &mut VisualTestContext) -> FrameLayout {
        cx.draw(point(px(0.), px(0.)), size(px(800.), px(600.)), |_, _| gpui::IntoElement::into_element(gpui::AnyView::from(host.clone())));
        host.update(cx, |h, _| h.frame.borrow_mut().take()).expect("laid out")
    }

    /// Zen mode's look drops the minimap and, unless it keeps them, the line
    /// numbers, whose room goes back to the text; leaving it puts both back.
    #[gpui::test]
    fn zen_mode_hides_line_numbers_and_the_minimap(cx: &mut TestAppContext) {
        let (editor, host, cx) = editor("fn main() {}\n".repeat(50), cx);
        editor.update(cx, |e, _| e.file_settings.minimap = true);
        let gutter = |cx: &mut VisualTestContext| editor.read_with(cx, |e, _| e.layout.as_ref().map(|l| l.gutter_width).unwrap());
        let usual = frame(&host, cx);
        let usual_gutter = gutter(cx);
        assert!(!usual.numbers.is_empty());
        assert!(usual.minimap_bounds.is_some());

        editor.update(cx, |e, cx| e.set_zen(Some(ZenLook { line_numbers: false }), cx));
        let zen = frame(&host, cx);
        assert!(zen.numbers.is_empty());
        assert!(zen.minimap_bounds.is_none());
        assert!(gutter(cx) < usual_gutter);

        // `zen_line_numbers` keeps them; the minimap stays away.
        editor.update(cx, |e, cx| e.set_zen(Some(ZenLook { line_numbers: true }), cx));
        let kept = frame(&host, cx);
        assert_eq!(kept.numbers.len(), usual.numbers.len());
        assert!(kept.minimap_bounds.is_none());
        assert_eq!(gutter(cx), usual_gutter);

        editor.update(cx, |e, cx| e.set_zen(None, cx));
        let back = frame(&host, cx);
        assert_eq!(back.numbers.len(), usual.numbers.len());
        assert!(back.minimap_bounds.is_some());
    }

    /// The caret blinks while the editor has the keyboard, for `BLINK_FOR`
    /// after it last moved, then stays on with no timer left; moving it
    /// starts the blink again. With `cursor_blink` off it never blinks.
    #[gpui::test]
    fn caret_blinks_for_a_while_after_it_moves(cx: &mut TestAppContext) {
        let (editor, host, cx) = editor("fn main() {}\n".repeat(5), cx);
        let state = |cx: &mut VisualTestContext| editor.read_with(cx, |e, _| (e.cursor_visible, e.blink_task.is_some(), e.blink_resting));
        frame(&host, cx);
        assert_eq!(state(cx), (true, true, false));
        cx.executor().advance_clock(BLINK_INTERVAL);
        assert_eq!(state(cx), (false, true, false));
        cx.executor().advance_clock(BLINK_INTERVAL);
        assert_eq!(state(cx), (true, true, false));

        // Past `BLINK_FOR`: on, resting, and a frame doesn't start it again.
        cx.executor().advance_clock(BLINK_FOR + BLINK_INTERVAL);
        assert_eq!(state(cx), (true, false, true));
        frame(&host, cx);
        cx.executor().advance_clock(BLINK_INTERVAL * 4);
        assert_eq!(state(cx), (true, false, true));

        // The caret moves: it blinks again.
        editor.update(cx, |e, cx| e.set_selections(vec![Selection::cursor(3)], 0, cx));
        frame(&host, cx);
        cx.executor().advance_clock(BLINK_INTERVAL);
        assert_eq!(state(cx), (false, true, false));

        // Blinking off: on at once, no timer, even when the caret moves.
        editor.update(cx, |e, cx| {
            e.file_settings.cursor_blink = false;
            e.set_selections(vec![Selection::cursor(5)], 0, cx);
        });
        frame(&host, cx);
        cx.executor().advance_clock(BLINK_INTERVAL * 4);
        assert_eq!(state(cx), (true, false, true));
    }

    /// A file of `lines` lines with a caret, a problem and a code lens on
    /// each, and 20 search matches on each (200k for `LINES`).
    fn busy_editor(lines: usize, cx: &mut TestAppContext) -> (Entity<Editor>, Entity<Host>, &mut VisualTestContext) {
        let (editor, host, cx) = editor(LINE.repeat(lines), cx);
        editor.update(cx, |e, cx| {
            let starts: Vec<usize> = (0..lines).map(|row| row * LINE.len()).collect();
            e.set_selections(starts.iter().map(|&at| Selection::cursor(at + 4)).collect(), 0, cx);
            let problem = |at: usize| lint::Diagnostic { range: at..at + 3, severity: Severity::Warning, message: "unused".into(), rule: "r".into(), unnecessary: false };
            e.doc.as_mut(cx).set_lsp_diagnostics(starts.iter().map(|&at| problem(at + 4)).collect());
            let lens = |line_start| crate::document::CodeLens {
                id: 0,
                line_start,
                title: "1 reference".into(),
                command: Arc::new(serde_json::Value::Null),
                server: "s".into(),
                unresolved: None,
            };
            let stamp = e.doc.read(cx).lens_stamp();
            e.doc.as_mut(cx).set_code_lenses(starts.iter().map(|&at| lens(at)).collect(), stamp);
            e.file_settings.code_lens = true;
            let text = e.text(cx);
            let ranges: Vec<Range<usize>> = text.match_indices('e').map(|(at, _)| at..at + 1).collect();
            assert_eq!(ranges.len(), 20 * lines);
            let matches = SearchMatches::new(ranges, e.doc.read(cx).rope());
            e.set_search_highlights(matches, Some(0), cx);
        });
        (editor, host, cx)
    }

    /// A suggestion going on below the last line shows under it.
    #[gpui::test]
    fn suggestion_rows_after_the_last_line(cx: &mut TestAppContext) {
        let (editor, host, cx) = editor("x\ndef f(n)".into(), cx);
        frame(&host, cx);
        editor.update(cx, |e, cx| {
            e.set_selections(vec![Selection::cursor("x\ndef f(n".len())], 0, cx);
            // Two problems on the line, which show in full under it.
            let problem = |at: usize| lint::Diagnostic { range: at..at + 1, severity: Severity::Error, message: "Expected \":\"".into(), rule: "r".into(), unnecessary: false };
            e.doc.as_mut(cx).set_lsp_diagnostics(vec![problem(2), problem(8)]);
            e.suggest_for_tests(")", ":\n    aaa\n    bbb", cx);
        });
        let frame = frame(&host, cx);
        let line_height = frame.line_height;
        let row_of = |text: &str| frame.lines.iter().find(|(_, l)| l.text.as_ref() == text).map(|(p, _)| ((p.y - frame.text_bounds.top()) / line_height).round() as i32);
        assert_eq!((row_of("    aaa"), row_of("    bbb")), (Some(2), Some(3)));
    }

    #[gpui::test]
    fn frames_keep_what_the_whole_document_gives(cx: &mut TestAppContext) {
        let (editor, host, cx) = busy_editor(LINES, cx);
        let first = frame(&host, cx);
        let (rebuilds, blocks) = editor.update(cx, |e, cx| (e.markers.rebuilds(), e.blocks(cx)));
        assert!(rebuilds > 0);
        // The scrollbar: a marker per pixel row of its track at most, per
        // kind (problems, changes, matches, carets), plus the thumb.
        assert!(first.scrollbar.len() <= 4 * 600 + 1, "{} quads", first.scrollbar.len());
        // A caret blink, then a scroll: what comes from the whole document
        // stays as it was.
        for _ in 0..2 {
            editor.update(cx, |e, _| e.cursor_visible = !e.cursor_visible);
            frame(&host, cx);
        }
        editor.update(cx, |e, _| e.scroll.y = px(20. * 5_000.));
        let scrolled = frame(&host, cx);
        editor.update(cx, |e, cx| {
            assert_eq!(e.markers.rebuilds(), rebuilds);
            assert!(Arc::ptr_eq(&e.blocks(cx), &blocks));
        });
        // A screen's worth drawn: a caret and its lens per line on it.
        assert!(scrolled.cursors.len() <= 31 && !scrolled.cursors.is_empty(), "{}", scrolled.cursors.len());
        assert!(scrolled.lens_bounds.len() <= 31 && !scrolled.lens_bounds.is_empty());
        // An edit changes what the markers come from.
        editor.update(cx, |e, cx| e.insert("x", cx));
        frame(&host, cx);
        editor.update(cx, |e, _| assert!(e.markers.rebuilds() > rebuilds));
    }

    /// `pieces` numbers with a tab and a control character each, on a line:
    /// 1.6 MB for 100k.
    fn long_line(pieces: usize) -> String {
        (0..pieces).map(|i| format!("{i:06}\t\u{1}ab,")).collect()
    }

    /// A split starts at its source's top line. The source scrolled a row
    /// when it found a lens above its first line (keeping that line at the
    /// top), and a split that copied its scroll read that row as the next
    /// line before it had block rows of its own: it started rows lower, a row
    /// more with each split of a split.
    #[gpui::test]
    fn a_split_starts_at_its_sources_top_line(cx: &mut TestAppContext) {
        let (editor, host, cx) = editor("fn main() {\n    println!(\"hello\");\n}\n".into(), cx);
        editor.update(cx, |e, cx| {
            e.file_settings.code_lens = true;
            let lens = crate::document::CodeLens {
                id: 0,
                line_start: 0,
                title: "Run".into(),
                command: Arc::new(serde_json::Value::Null),
                server: "s".into(),
                unresolved: None,
            };
            let stamp = e.doc.read(cx).lens_stamp();
            e.doc.as_mut(cx).set_code_lenses(vec![lens], stamp);
        });
        frame(&host, cx);
        let top = editor.update(cx, |e, cx| e.top_line(cx));
        assert_eq!(top, Some(0));
        let mut source = editor;
        for generation in 1..=2 {
            let split = cx.new(|cx| {
                let mut e = Editor::view_of(&source, cx);
                e.soft_wrap = false;
                e.file_settings.code_lens = true;
                e
            });
            let host = cx.new(|_| Host { editor: split.clone(), frame: Rc::default() });
            frame(&host, cx);
            assert_eq!(split.update(cx, |e, cx| e.top_line(cx)), top, "split {generation}");
            source = split;
        }
    }

    #[gpui::test]
    fn a_long_lines_segments_are_built_where_they_show(cx: &mut TestAppContext) {
        let line = long_line(100_000);
        let (editor, host, cx) = editor(format!("{line}\nend\n"), cx);
        let shaped = |f: &FrameLayout| f.lines.iter().map(|(_, l)| l.text.len()).sum::<usize>();
        let top = frame(&host, cx);
        // Without soft wrap the line keeps one row, and only a view's width of it is shaped.
        assert_eq!(editor.update(cx, |e, cx| e.display_row_count(cx)), 3);
        assert!(shaped(&top) <= 4 * 512 * 3, "{} bytes shaped", shaped(&top));
        // Scrolled to its middle: the segments there, side by side where the whole line has them.
        let whole = DisplayLine::new(&line, 4);
        let breaks = editor.update(cx, |e, _| e.line_breaks(0).to_vec());
        let (char_width, text_left) = editor.update(cx, |e, _| e.layout.as_ref().map(|l| (l.char_width, l.text_left)).unwrap());
        let scroll = char_width * breaks[999].indent as f32;
        editor.update(cx, |e, _| e.scroll.x = scroll);
        let middle = frame(&host, cx);
        assert_eq!(editor.update(cx, |e, _| e.scroll.x), scroll, "scrolls past what's been drawn");
        let segments: Vec<_> = middle.lines.iter().filter(|(_, row)| !row.text.is_empty() && row.text.as_ref() != "end").collect();
        assert!((2..=4).contains(&segments.len()), "{} segments", segments.len());
        let mut shown = Vec::new();
        for (origin, row) in &segments {
            assert_eq!(origin.y, segments[0].0.y, "on one row");
            let seg = 1 + breaks.iter().position(|b| (text_left - scroll + char_width * b.indent as f32 - origin.x).abs() < px(0.5)).expect("at a segment's column");
            assert_eq!(row.text.as_ref(), whole.slice(wrap::segment(&breaks, seg, whole.end()).0), "segment {seg}");
            shown.push(seg);
        }
        assert!(shown.contains(&1_000), "{shown:?}");
        // A caret further on is on the same row, and scrolls into view.
        let at = line.len() / 2;
        editor.update(cx, |e, cx| {
            e.set_selections(vec![Selection::cursor(at)], 0, cx);
            assert_eq!(e.display_row_of(at, cx), 0);
        });
        let caret = frame(&host, cx);
        assert_eq!(caret.cursors.len(), 1);
        let x = caret.cursors[0].bounds.left();
        assert!(x > text_left && x < px(800.), "caret at {x:?}");
        // Clicking there puts a caret at the same place.
        let y = caret.cursors[0].bounds.center().y;
        let clicked = editor.update_in(cx, |e, window, cx| e.offset_for_position(point(x + px(1.), y), window, cx));
        assert_eq!(clicked, at);
    }

    /// Dragging a selection past the text's edges scrolls that way, as in
    /// Zed: sideways too, to the left as well as the right.
    #[gpui::test]
    fn dragging_past_the_edges_scrolls(cx: &mut TestAppContext) {
        let (editor, host, cx) = editor(format!("{}\n", "abc ".repeat(400)).repeat(100), cx);
        frame(&host, cx);
        let (bounds, text_left) = editor.update(cx, |e, _| e.layout.as_ref().map(|l| (l.bounds, l.text_left)).unwrap());
        let mid = bounds.center();
        let drag = |position: Point<Pixels>, cx: &mut VisualTestContext| {
            editor.update(cx, |e, cx| {
                e.drag_scroll(position, cx);
                e.scroll
            })
        };
        // In the middle: nothing.
        assert_eq!(drag(mid, cx), Point::default());
        let right = drag(point(bounds.right() + px(40.), mid.y), cx);
        assert!(right.x > px(0.) && right.y == px(0.), "{right:?}");
        let further = drag(point(bounds.right() + px(200.), mid.y), cx);
        assert!(further.x - right.x > right.x, "faster further out: {right:?} then {further:?}");
        let left = drag(point(text_left - px(40.), mid.y), cx);
        assert!(left.x < further.x, "{left:?}");
        let down = drag(point(mid.x, bounds.bottom() + px(30.)), cx);
        assert!(down.y > px(0.) && down.x == left.x, "{down:?}");
        let up = drag(point(mid.x, bounds.top() - px(300.)), cx);
        assert_eq!(up.y, px(0.), "at most three rows a step, and not above the top");
    }

    /// Lines wider than the view get a horizontal scrollbar along the
    /// text's bottom, whose thumb drags the view sideways.
    #[gpui::test]
    fn wide_lines_get_a_horizontal_scrollbar(cx: &mut TestAppContext) {
        let (editor, host, cx) = editor(format!("{}\nshort\n", "abc ".repeat(100)), cx);
        let first = frame(&host, cx);
        let (track, thumb) = editor.update(cx, |e, cx| e.h_scrollbar_geometry(cx)).expect("a scrollbar");
        assert_eq!(first.h_scrollbar_track, Some(track));
        let text_left = editor.update(cx, |e, _| e.layout.as_ref().unwrap().text_left);
        assert_eq!(track.left(), text_left);
        assert!(thumb.size.width < track.size.width / 2., "{thumb:?} in {track:?}");
        // Dragged to the end, the view shows the lines' end.
        editor.update(cx, |e, cx| {
            e.h_scrollbar_drag = Some(px(0.));
            e.drag_h_scrollbar_to(track.right(), cx);
            e.h_scrollbar_drag = None;
        });
        frame(&host, cx);
        let (scroll, (_, thumb)) = editor.update(cx, |e, cx| (e.scroll.x, e.h_scrollbar_geometry(cx).unwrap()));
        assert!(scroll > px(0.));
        assert_eq!(thumb.right(), track.right());
        // With soft wrap there's nothing to scroll sideways.
        editor.update(cx, |e, _| e.soft_wrap = true);
        let wrapped = frame(&host, cx);
        assert_eq!(wrapped.h_scrollbar_track, None);
    }

    #[gpui::test]
    fn short_lines_get_no_horizontal_scrollbar(cx: &mut TestAppContext) {
        let (_, host, cx) = editor("short\n".into(), cx);
        assert_eq!(frame(&host, cx).h_scrollbar_track, None);
    }

    /// A selection dragged out of the window keeps following the pointer
    /// and scrolling: the editor hears drags outside its own bounds, and a
    /// pointer held still past an edge (GPUI repeats its last move) scrolls on.
    #[gpui::test]
    fn a_drag_out_of_the_window_keeps_scrolling(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_global(Theme::blank_for_tests()));
        let text = format!("{}\n", "abc ".repeat(400)).repeat(50);
        let (editor, cx) = cx.add_window_view(|_, cx| {
            let mut e = Editor::new(Document::from_text(text, None), cx);
            e.soft_wrap = false;
            e
        });
        let redraw = |cx: &mut VisualTestContext| {
            cx.update(|window, cx| {
                window.refresh();
                window.draw(cx).clear(cx);
            })
        };
        redraw(cx);
        let (text_left, top) = editor.update(cx, |e, _| e.layout.as_ref().map(|l| (l.text_left, l.bounds.top())).unwrap());
        let y = top + px(30.);
        cx.simulate_mouse_down(point(text_left + px(40.), y), MouseButton::Left, gpui::Modifiers::none());
        redraw(cx);
        let scroll = |cx: &mut VisualTestContext| editor.update(cx, |e, _| e.scroll.x);
        // Far out of the window to the right, then held there.
        let right = point(px(5_000.), y);
        cx.simulate_mouse_move(right, MouseButton::Left, gpui::Modifiers::none());
        let first = scroll(cx);
        assert!(first > px(0.), "scrolls once out");
        cx.simulate_mouse_move(right, MouseButton::Left, gpui::Modifiers::none());
        let second = scroll(cx);
        assert!(second > first, "and on while held");
        let sel = editor.update(cx, |e, _| e.selections[0]);
        assert!(sel.head > sel.anchor, "the selection follows: {sel:?}");
        // Out to the left: back.
        let left = point(px(-500.), y);
        cx.simulate_mouse_move(left, MouseButton::Left, gpui::Modifiers::none());
        assert!(scroll(cx) < second, "scrolls back");
        // Drawing doesn't move the view on: only the drag scrolls it (the
        // caret past the edge, autoscroll fought it, and the view flickered).
        let right_edge = editor.update(cx, |e, cx| e.layout.as_ref().unwrap().bounds.right() - e.right_edge_width(cx));
        for x in [right_edge + px(60.), right_edge + px(300.), right_edge + px(1_500.)] {
            for _ in 0..3 {
                cx.simulate_mouse_move(point(x, y), MouseButton::Left, gpui::Modifiers::none());
                redraw(cx);
                // The caret stays under the pointer, past the edge.
                let shown = editor.update_in(cx, |e, window, cx| text_left + e.x_for_offset(e.selections[0].head, window, cx) - e.scroll.x);
                assert!(shown > right_edge, "pointer at {x:?}, caret at {shown:?}");
            }
        }
        cx.simulate_mouse_move(point(px(400.), px(5_000.)), MouseButton::Left, gpui::Modifiers::none());
        let below = editor.update(cx, |e, _| e.scroll);
        redraw(cx);
        assert_eq!(editor.update(cx, |e, _| e.scroll), below, "below the window");
        cx.simulate_mouse_up(left, MouseButton::Left, gpui::Modifiers::none());
        assert!(!editor.update(cx, |e, _| e.dragging()));
        let held = scroll(cx);
        cx.simulate_mouse_move(left, None, gpui::Modifiers::none());
        assert_eq!(scroll(cx), held, "done with the button up");
    }

    /// A SQL script gets a ▶ on each statement's first line once the
    /// workspace says it runs; clicking one asks to run that statement.
    #[gpui::test]
    fn sql_statements_get_a_run_mark(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_global(Theme::blank_for_tests()));
        let text = "-- users\nselect 1\nfrom dual;\n\nset serveroutput on\nbegin\n  null;\nend;\n/\n".to_string();
        let (editor, cx) = cx.add_window_view(|_, cx| Editor::new(Document::from_text(text.clone(), Some("/tmp/a.sql".into())), cx));
        let redraw = |cx: &mut VisualTestContext| {
            cx.run_until_parked();
            cx.update(|window, cx| {
                window.refresh();
                window.draw(cx).clear(cx);
            })
        };
        let marks = |cx: &mut VisualTestContext| editor.update(cx, |e, _| e.run_rows.1.iter().map(|(row, _)| *row).collect::<Vec<_>>());
        redraw(cx);
        assert!(marks(cx).is_empty(), "not until the workspace says so");
        editor.update(cx, |e, cx| e.set_sql_runs(Some(crate::database::script::Dialect::Oracle), cx));
        redraw(cx);
        redraw(cx);
        assert_eq!(marks(cx), [1, 5]);

        let asked = Rc::new(RefCell::new(Vec::new()));
        let seen = asked.clone();
        cx.update(|_, cx| cx.subscribe(&editor, move |_, e: &EditorRunSql, _| seen.borrow_mut().push(e.at)).detach());
        let (bounds, line_height) = editor.update(cx, |e, _| e.layout.as_ref().map(|l| (l.bounds, l.line_height)).unwrap());
        let gutter = |row: f32| point(bounds.left() + px(8.), bounds.top() + line_height * (row + 0.5));
        for row in [5., 1., 3.] {
            cx.simulate_mouse_down(gutter(row), MouseButton::Left, gpui::Modifiers::none());
            cx.simulate_mouse_up(gutter(row), MouseButton::Left, gpui::Modifiers::none());
        }
        assert_eq!(*asked.borrow(), [text.find("begin").unwrap(), text.find("select").unwrap()], "row 3 has no statement");
    }

    /// The time per frame (the fastest of a few) of an editor `make` sets up.
    fn frame_time(cx: &mut TestAppContext, make: impl FnOnce(&mut TestAppContext) -> (Entity<Editor>, Entity<Host>, &mut VisualTestContext)) -> std::time::Duration {
        let (editor, host, cx) = make(cx);
        frame(&host, cx);
        (0..20)
            .map(|i| {
                // Blinks and scrolls, as frames go (within the smaller documents).
                editor.update(cx, |e, _| {
                    e.cursor_visible = i % 2 == 0;
                    e.scroll.y = px(20. * (10 * (i / 2)) as f32);
                });
                let start = std::time::Instant::now();
                frame(&host, cx);
                start.elapsed()
            })
            .min()
            .unwrap_or_default()
    }

    /// `cargo test bench_frames -- --ignored --nocapture`: frames cost what's
    /// on screen, whatever the document holds. A file with a caret, a problem,
    /// a lens and 20 matches per line, and a long line, each at a tenth of
    /// the size and at full size (10k carets, problems and lenses, 200k
    /// matches; a 1.6 MB line): ten times the document, the same frame.
    #[gpui::test]
    #[ignore]
    fn bench_frames(cx: &mut TestAppContext) {
        let plain = frame_time(cx, |cx| editor(LINE.repeat(LINES), cx));
        let busy = [LINES / 10, LINES].map(|lines| frame_time(cx, |cx| busy_editor(lines, cx)));
        let long = [10_000, 100_000].map(|pieces| frame_time(cx, |cx| editor(long_line(pieces), cx)));
        println!("frame: plain {plain:?}; carets, problems, lenses and matches: {:?} → {:?}; a long line: {:?} → {:?}", busy[0], busy[1], long[0], long[1]);
        // Walking the document would make them ten times slower.
        for [small, big] in [busy, long] {
            assert!(big < small * 2, "{big:?} vs {small:?}");
        }
    }

    fn frame_width(host: &Entity<Host>, width: f32, cx: &mut VisualTestContext) -> FrameLayout {
        cx.draw(point(px(0.), px(0.)), size(px(width), px(600.)), |_, _| gpui::IntoElement::into_element(gpui::AnyView::from(host.clone())));
        host.update(cx, |h, _| h.frame.borrow_mut().take()).expect("laid out")
    }

    /// Markdown of about `bytes` bytes: headings, short lines and paragraphs
    /// on one long line each, as prose is written.
    fn markdown(bytes: usize) -> String {
        let words = ["the", "editor", "wraps", "paragraphs", "at", "its", "width,", "keeping", "words", "whole", "and", "indentation."];
        let paragraph = |n: usize| (0..60).map(|i| words[(i * 7 + n) % words.len()]).collect::<Vec<_>>().join(" ");
        let mut out = String::with_capacity(bytes + 1024);
        let mut n = 0;
        while out.len() < bytes {
            out.push_str(&format!("## Section {n}\n\n{}\n- an item that fits on its row\n\n", paragraph(n)));
            n += 1;
        }
        out
    }

    /// The slowest of `frames` (what a user notices) and their total.
    fn timed(frames: impl Iterator<Item = std::time::Duration>) -> (std::time::Duration, std::time::Duration) {
        frames.fold(Default::default(), |(max, sum), t| (max.max(t), sum + t))
    }

    /// A big file wraps in the background: until the measure lands the
    /// rows shown are the old ones (unwrapped at first, then the last
    /// width's, moved by edits), the line at the top stays there, and what
    /// lands, caught up, is what measuring there and then gives.
    #[gpui::test]
    fn big_files_wrap_in_the_background(cx: &mut TestAppContext) {
        let (editor, host, cx) = editor(markdown(2 * WRAP_IN_PLACE), cx);
        // No frame waits for the measure.
        cx.executor().set_block_on_ticks(0..=0);
        editor.update(cx, |e, _| e.soft_wrap = true);
        frame(&host, cx);
        let rows = |cx: &mut VisualTestContext| editor.update(cx, |e, cx| e.display_row_count(cx));
        let lines = editor.update(cx, |e, cx| e.doc.read(cx).line_count());
        assert_eq!(rows(cx), lines, "unwrapped meanwhile");
        cx.run_until_parked();
        frame(&host, cx);
        let wrapped = rows(cx);
        assert!(wrapped > lines + 1000, "{wrapped} rows");
        let top = |cx: &mut VisualTestContext| {
            editor.update(cx, |e, cx| {
                let line_height = e.layout.as_ref().expect("laid out").line_height;
                e.line_at_row((e.scroll.y / line_height).floor() as usize, cx)
            })
        };
        editor.update(cx, |e, _| {
            e.autoscroll = false;
            e.scroll.y = e.layout.as_ref().expect("laid out").line_height * e.first_display_row(1000) as f32;
        });
        frame(&host, cx);
        assert_eq!(top(cx), 1000);
        // Narrower, and a line added above meanwhile: the old rows, moved.
        frame_width(&host, 500., cx);
        assert_eq!(rows(cx), wrapped);
        // As another editor of the document would.
        editor.update(cx, |e, cx| drop(e.doc.as_mut(cx).edit(vec![(0..0, "\n".into())], &[], EditKind::Other)));
        frame_width(&host, 500., cx);
        assert_eq!((rows(cx), top(cx)), (wrapped + 1, 1000));
        cx.run_until_parked();
        frame_width(&host, 500., cx);
        assert!(rows(cx) > wrapped + 1, "narrower: more rows");
        assert_eq!(top(cx), 1000);
        // A resize within a column measures nothing.
        let (generation, room, char_width) = editor.update(cx, |e, _| {
            let layout = e.layout.as_ref().expect("laid out");
            let room = (1. - (layout.wrap_width / layout.char_width).fract()) * f32::from(layout.char_width);
            (e.wrap.as_ref().map(WrapMap::generation), room, layout.char_width)
        });
        frame_width(&host, 500. + room / 2., cx);
        editor.update(cx, |e, _| assert!(e.wrap.as_ref().map(WrapMap::generation) == generation && e.wrap_job.is_none()));
        editor.update(cx, |e, cx| {
            let map = e.wrap.as_ref().expect("wrapped");
            let doc = e.doc.read(cx);
            let fresh = WrapMap::new(map.key.clone(), doc.version(), &[], wrap::Inlays::NONE, doc.rope(), cx.text_system(), e.editor_font(cx), char_width);
            assert_eq!(map.row_count(), fresh.row_count());
            assert!((0..doc.line_count()).all(|row| map.breaks(row) == fresh.breaks(row)));
        });
    }

    /// `cargo test bench_wrap -- --ignored --nocapture`: soft wrap of a
    /// 10 MB Markdown file (opening, dragging the sidebar, typing, Replace
    /// All) and typing in a 300k-line file with one fold.
    #[gpui::test]
    #[ignore]
    fn bench_wrap(cx: &mut TestAppContext) {
        bench_markdown(cx);
        bench_fold(false, cx);
        bench_fold(true, cx);
    }

    fn bench_markdown(cx: &mut TestAppContext) {
        use std::time::Instant;
        let (editor, host, cx) = editor(markdown(10 << 20), cx);
        // Frames don't wait for a background measure (it takes longer than
        // the budget): frame times are the UI thread's, `landed` times the
        // background's.
        cx.executor().set_block_on_ticks(0..=0);
        let landed = |cx: &mut VisualTestContext| {
            let start = Instant::now();
            cx.run_until_parked();
            start.elapsed()
        };
        editor.update(cx, |e, _| e.soft_wrap = true);
        let start = Instant::now();
        frame(&host, cx);
        let open = (start.elapsed(), landed(cx));
        frame(&host, cx);
        let rows = editor.update(cx, |e, cx| (e.display_row_count(cx), e.doc.read(cx).line_count()));
        // A sidebar drag: a few pixels a frame.
        let (drag_max, drag_sum) = timed((0..30).map(|i| {
            let start = Instant::now();
            frame_width(&host, 800. - 3. * i as f32, cx);
            start.elapsed()
        }));
        // Where the drag ended, from now on.
        let width = 800. - 3. * 29.;
        let drag_landed = landed(cx);
        let mid = editor.update(cx, |e, cx| e.doc.read(cx).line_start(rows.1 / 2 + 2) + 10);
        editor.update(cx, |e, cx| e.set_selections(vec![Selection::cursor(mid)], 0, cx));
        frame_width(&host, width, cx);
        let (key_max, _) = timed((0..10).map(|i| {
            editor.update(cx, |e, cx| e.insert(if i == 5 { "\n" } else { "x" }, cx));
            let start = Instant::now();
            frame_width(&host, width, cx);
            start.elapsed()
        }));
        // Replace All of 20k matches: more edits than the line edit log keeps.
        cx.run_until_parked();
        editor.update(cx, |e, cx| {
            let text = e.text(cx);
            let edits: Vec<_> = text.match_indices("Section").take(20_000).map(|(at, _)| (at..at + 7, "Part".to_string())).collect();
            e.replace_ranges(edits, cx);
        });
        let start = Instant::now();
        frame_width(&host, width, cx);
        let replace = (start.elapsed(), landed(cx));
        frame_width(&host, width, cx);
        let wrapped = editor.update(cx, |e, cx| e.display_row_count(cx));
        assert!(wrapped > rows.1 + 50_000, "wrapped again: {wrapped} rows");
        println!(
            "wrap 10 MB Markdown ({} lines, {} rows): open {:?} (landed {:?}); drag max {drag_max:?}, total {drag_sum:?} (landed {drag_landed:?}); keystroke max {key_max:?}; replace all {:?} (landed {:?})",
            rows.1, rows.0, open.0, open.1, replace.0, replace.1
        );
    }

    /// 300k short lines, one fold (a WrapMap without soft wrap) or none.
    fn bench_fold(fold: bool, cx: &mut TestAppContext) {
        use std::time::Instant;
        let (editor, host, cx) = editor(LINE.repeat(300_000), cx);
        editor.update(cx, |e, cx| {
            let doc = e.doc.read(cx);
            if fold {
                e.folds.fold_rows(doc, 100, 120);
            }
        });
        frame(&host, cx);
        let at = 150_000 * LINE.len() + 4;
        editor.update(cx, |e, cx| e.set_selections(vec![Selection::cursor(at)], 0, cx));
        frame(&host, cx);
        let (fold_max, fold_sum) = timed((0..20).map(|i| {
            editor.update(cx, |e, cx| e.insert(if i % 5 == 4 { "\n" } else { "x" }, cx));
            let start = Instant::now();
            frame(&host, cx);
            start.elapsed()
        }));
        println!("300k lines, {} fold: keystroke max {fold_max:?}, mean {:?}", if fold { "one" } else { "no" }, fold_sum / 20);
    }
}

#[cfg(test)]
mod refused_edit_tests {
    use gpui::{EntityInputHandler, TestAppContext};

    use super::*;
    use crate::syntax::Language;

    /// A restored tab not read yet: an empty stand-in with the caret at 0.
    fn stand_in(cx: &mut TestAppContext) -> Entity<Editor> {
        let unloaded = Unloaded { cursor: 0, top_line: None, unsaved: None, folds: Vec::new(), encoding: None };
        cx.new(|cx| Editor::new_unloaded(Some(std::path::PathBuf::from("/nowhere/a.rs")), unloaded, cx))
    }

    /// The text and carets, and the selected-character count the status bar
    /// draws from them (it read past the text when the carets were).
    fn state(editor: &Entity<Editor>, cx: &mut TestAppContext) -> (String, Vec<Selection>, usize) {
        editor.read_with(cx, |e, cx| (e.text(cx), e.selections().to_vec(), e.selected_chars(cx)))
    }

    /// Edits a stand-in refuses leave its carets where they were, by every
    /// way an editor edits: typing, replacing ranges, line commands.
    #[gpui::test]
    fn a_stand_in_keeps_its_carets_through_refused_edits(cx: &mut TestAppContext) {
        let editor = stand_in(cx);
        let before = state(&editor, cx);
        let window = cx.add_empty_window();
        window.update(|window, cx| {
            editor.update(cx, |e, cx| {
                e.replace_text_in_range(None, "typed", window, cx);
                e.replace_ranges(vec![(0..0, "replaced".into())], cx);
                e.replace_text("whole\ntext\n", cx);
                e.duplicate_line(&DuplicateLine, window, cx);
                e.move_lines(false, cx);
                e.toggle_line_comments(cx);
            })
        });
        assert_eq!(state(&editor, cx), before);
    }

    /// The same for a read-only document (the Merge view's sides), with the
    /// caret at the end of its text: moved for the text that didn't go in,
    /// it was past the end.
    #[gpui::test]
    fn a_read_only_document_keeps_its_carets_through_refused_edits(cx: &mut TestAppContext) {
        let editor = cx.new(|cx| Editor::new(Document::read_only("fn a() {}\nfn b() {}\n".into(), Language::Rust), cx));
        editor.update(cx, |e, cx| e.set_selections(vec![Selection::cursor(20)], 0, cx));
        let before = state(&editor, cx);
        let window = cx.add_empty_window();
        window.update(|window, cx| {
            editor.update(cx, |e, cx| {
                e.replace_text_in_range(None, "typed", window, cx);
                e.replace_ranges(vec![(0..0, "replaced".into())], cx);
                e.duplicate_line(&DuplicateLine, window, cx);
                e.toggle_line_comments(cx);
            })
        });
        assert_eq!(state(&editor, cx), before);
        editor.update(cx, |e, cx| e.set_selections(vec![Selection::cursor(0)], 0, cx));
        let before = state(&editor, cx);
        editor.update(cx, |e, cx| e.move_lines(false, cx));
        assert_eq!(state(&editor, cx), before);
    }
}
