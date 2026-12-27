//! Icons and fonts are compiled into the binary so the app is a single file.

use std::borrow::Cow;

use gpui::{App, AssetSource, Result, SharedString};

macro_rules! icons {
    ($($name:literal),* $(,)?) => {
        &[$(
            (concat!("icons/", $name, ".svg"), include_bytes!(concat!("../assets/icons/", $name, ".svg"))),
        )*]
    };
}

static ICONS: &[(&str, &[u8])] = icons![
    "bookmark",
    "database",
    "table",
    "package",
    "function",
    "bolt",
    "key",
    "view-column",
    "braces",
    "chevron-down",
    "chevron-right",
    "circle-alert",
    "shield-alert",
    "shield-check",
    "circle-check",
    "circle-x",
    "code-xml",
    "file",
    "file-code",
    "file-plus",
    "file-text",
    "folder",
    "folder-open",
    "folder-search",
    "panel-bottom",
    "panel-left",
    "panel-right",
    "menu",
    "triangle-alert",
    "search",
    "chevron-up",
    "replace",
    "command",
    "history",
    "text-search",
    "hash",
    "palette",
    "undo",
    "redo",
    "git-branch",
    "git-commit",
    "git-compare",
    "git-pull-request",
    "comment",
    "arrow-left",
    "arrow-up",
    "arrow-right",
    "pause",
    "step-over",
    "step-into",
    "step-out",
    "bug",
    "puzzle",
    "arrow-down",
    "refresh-cw",
    "plus",
    "minus",
    "more",
    "check",
    "square",
    "square-check",
    "square-minus",
    "folder-tree",
    "copy",
    "pencil",
    "clipboard",
    "trash",
    "folder-plus",
    "eye",
    "eye-off",
    "chevrons-down-up",
    "x",
    "download",
    "link",
    "cloud",
    "archive",
    "tag",
    "external-link",
    "keyboard",
    "save",
    "terminal",
    "pin",
    "columns-2",
    "rows-2",
    "play",
    "settings",
    "type",
    "stop",
    "sparkle",
    "mic",
    "scissors",
    "expand-selection",
];

/// The app logo, sized for the 96pt welcome-screen mark (2x pixels).
pub const LOGO: &str = "app-icon/logo-192.png";

static IMAGES: &[(&str, &[u8])] = &[(LOGO, include_bytes!("../assets/app-icon/logo-192.png"))];

/// Vidaloka (SIL Open Font License, see `assets/fonts/OFL.txt`), used for the app name.
pub const TITLE_FONT: &str = "Vidaloka";

/// JetBrains Mono (SIL Open Font License, see `assets/fonts/JetBrainsMono-OFL.txt`), the default code
/// font everywhere, so the editor and terminal look the same on every machine (`theme::pick_fonts`).
/// The four static styles rather than the variable font: bold and italic are picked by file.
pub const CODE_FONT: &str = "JetBrains Mono";

pub fn load_fonts(cx: &App) {
    let fonts = vec![
        Cow::Borrowed(&include_bytes!("../assets/fonts/Vidaloka-Regular.ttf")[..]),
        Cow::Borrowed(&include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf")[..]),
        Cow::Borrowed(&include_bytes!("../assets/fonts/JetBrainsMono-Bold.ttf")[..]),
        Cow::Borrowed(&include_bytes!("../assets/fonts/JetBrainsMono-Italic.ttf")[..]),
        Cow::Borrowed(&include_bytes!("../assets/fonts/JetBrainsMono-BoldItalic.ttf")[..]),
    ];
    if let Err(e) = cx.text_system().add_fonts(fonts) {
        eprintln!("couldn't load bundled fonts: {e}");
    }
}

pub struct Assets;

/// Whether `name` is one of Kuana's icons (`assets/icons/<name>.svg`).
pub fn has_icon(name: &str) -> bool {
    let path = format!("icons/{name}.svg");
    ICONS.iter().any(|(p, _)| *p == path)
}

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        // An extension's own icon (`extensions::contrib`): read from its
        // folder, and only from the extensions folder.
        if let Some(file) = path.strip_prefix(crate::extensions::contrib::FILE_ICON_PREFIX) {
            // By its path as written (an extension installed from a folder
            // is a link to it): in the extensions folder, with no `..`.
            let file = std::path::Path::new(file);
            let inside = crate::extensions::extensions_dir().is_some_and(|dir| {
                file.starts_with(&dir) && !file.components().any(|c| c == std::path::Component::ParentDir)
            });
            return Ok(inside.then(|| std::fs::read(file).ok()).flatten().map(Cow::Owned));
        }
        Ok(ICONS
            .iter()
            .chain(IMAGES)
            .chain(crate::file_icons::FILE_ICONS)
            .find(|(p, _)| *p == path)
            .map(|(_, bytes)| Cow::Borrowed(*bytes)))
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        Ok(ICONS
            .iter()
            .chain(IMAGES)
            .chain(crate::file_icons::FILE_ICONS)
            .filter(|(p, _)| p.starts_with(path))
            .map(|(p, _)| SharedString::from(*p))
            .collect())
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Icon {
    Database,
    Table,
    Package,
    Function,
    Bolt,
    Key,
    ViewColumn,
    ChevronDown,
    ChevronRight,
    CircleAlert,
    ShieldAlert,
    ShieldCheck,
    CircleCheck,
    CircleX,
    CodeXml,
    Braces,
    File,
    FileCode,
    FilePlus,
    FileText,
    Folder,
    FolderOpen,
    FolderSearch,
    PanelBottom,
    PanelLeft,
    PanelRight,
    Menu,
    TriangleAlert,
    Search,
    ChevronUp,
    Replace,
    Command,
    History,
    TextSearch,
    Hash,
    Palette,
    Undo,
    Redo,
    GitBranch,
    GitCommit,
    GitCompare,
    PullRequest,
    Comment,
    ArrowLeft,
    ArrowUp,
    ArrowRight,
    Pause,
    StepOver,
    StepInto,
    StepOut,
    Bug,
    Bookmark,
    Puzzle,
    ArrowDown,
    Refresh,
    Plus,
    Minus,
    More,
    Check,
    Square,
    SquareCheck,
    SquareMinus,
    FolderTree,
    Copy,
    Pencil,
    Clipboard,
    Trash,
    FolderPlus,
    Eye,
    EyeOff,
    ChevronsDownUp,
    X,
    Download,
    Link,
    Cloud,
    Archive,
    Tag,
    ExternalLink,
    Keyboard,
    Save,
    Terminal,
    Pin,
    SplitRight,
    SplitDown,
    Play,
    Settings,
    Type,
    Stop,
    /// AI: Kuana Agent, Inline Assist, generated text.
    Sparkle,
    /// Dictation.
    Mic,
    /// Cut.
    Scissors,
    /// Extend Selection: a selection's corners around a line.
    ExpandSelection,
}

impl Icon {
    /// Find Action's icon: the Command key's ⌘ on macOS, where it means
    /// commands; elsewhere ⌘ is a key the keyboard doesn't have, so a bolt.
    pub fn action() -> Icon {
        if cfg!(target_os = "macos") { Icon::Command } else { Icon::Bolt }
    }

    pub fn path(self) -> &'static str {
        match self {
            Icon::Database => "icons/database.svg",
            Icon::Table => "icons/table.svg",
            Icon::Package => "icons/package.svg",
            Icon::Function => "icons/function.svg",
            Icon::Bolt => "icons/bolt.svg",
            Icon::Key => "icons/key.svg",
            Icon::ViewColumn => "icons/view-column.svg",
            Icon::ChevronDown => "icons/chevron-down.svg",
            Icon::ChevronRight => "icons/chevron-right.svg",
            Icon::CircleAlert => "icons/circle-alert.svg",
            Icon::ShieldAlert => "icons/shield-alert.svg",
            Icon::ShieldCheck => "icons/shield-check.svg",
            Icon::CircleCheck => "icons/circle-check.svg",
            Icon::CircleX => "icons/circle-x.svg",
            Icon::CodeXml => "icons/code-xml.svg",
            Icon::Braces => "icons/braces.svg",
            Icon::File => "icons/file.svg",
            Icon::FileCode => "icons/file-code.svg",
            Icon::FilePlus => "icons/file-plus.svg",
            Icon::FileText => "icons/file-text.svg",
            Icon::Folder => "icons/folder.svg",
            Icon::FolderOpen => "icons/folder-open.svg",
            Icon::FolderSearch => "icons/folder-search.svg",
            Icon::PanelBottom => "icons/panel-bottom.svg",
            Icon::PanelLeft => "icons/panel-left.svg",
            Icon::PanelRight => "icons/panel-right.svg",
            Icon::Menu => "icons/menu.svg",
            Icon::TriangleAlert => "icons/triangle-alert.svg",
            Icon::Search => "icons/search.svg",
            Icon::ChevronUp => "icons/chevron-up.svg",
            Icon::Replace => "icons/replace.svg",
            Icon::Command => "icons/command.svg",
            Icon::History => "icons/history.svg",
            Icon::TextSearch => "icons/text-search.svg",
            Icon::Hash => "icons/hash.svg",
            Icon::Palette => "icons/palette.svg",
            Icon::Undo => "icons/undo.svg",
            Icon::Redo => "icons/redo.svg",
            Icon::GitBranch => "icons/git-branch.svg",
            Icon::GitCommit => "icons/git-commit.svg",
            Icon::PullRequest => "icons/git-pull-request.svg",
            Icon::Comment => "icons/comment.svg",
            Icon::ArrowLeft => "icons/arrow-left.svg",
            Icon::GitCompare => "icons/git-compare.svg",
            Icon::ArrowUp => "icons/arrow-up.svg",
            Icon::ArrowRight => "icons/arrow-right.svg",
            Icon::Pause => "icons/pause.svg",
            Icon::StepOver => "icons/step-over.svg",
            Icon::StepInto => "icons/step-into.svg",
            Icon::StepOut => "icons/step-out.svg",
            Icon::Bug => "icons/bug.svg",
            Icon::Bookmark => "icons/bookmark.svg",
            Icon::Puzzle => "icons/puzzle.svg",
            Icon::ArrowDown => "icons/arrow-down.svg",
            Icon::Refresh => "icons/refresh-cw.svg",
            Icon::Plus => "icons/plus.svg",
            Icon::Minus => "icons/minus.svg",
            Icon::More => "icons/more.svg",
            Icon::Check => "icons/check.svg",
            Icon::Square => "icons/square.svg",
            Icon::SquareCheck => "icons/square-check.svg",
            Icon::SquareMinus => "icons/square-minus.svg",
            Icon::FolderTree => "icons/folder-tree.svg",
            Icon::Copy => "icons/copy.svg",
            Icon::Pencil => "icons/pencil.svg",
            Icon::Clipboard => "icons/clipboard.svg",
            Icon::Trash => "icons/trash.svg",
            Icon::FolderPlus => "icons/folder-plus.svg",
            Icon::Eye => "icons/eye.svg",
            Icon::EyeOff => "icons/eye-off.svg",
            Icon::ChevronsDownUp => "icons/chevrons-down-up.svg",
            Icon::X => "icons/x.svg",
            Icon::Download => "icons/download.svg",
            Icon::Link => "icons/link.svg",
            Icon::Cloud => "icons/cloud.svg",
            Icon::Archive => "icons/archive.svg",
            Icon::Tag => "icons/tag.svg",
            Icon::ExternalLink => "icons/external-link.svg",
            Icon::Keyboard => "icons/keyboard.svg",
            Icon::Save => "icons/save.svg",
            Icon::Terminal => "icons/terminal.svg",
            Icon::Pin => "icons/pin.svg",
            Icon::SplitRight => "icons/columns-2.svg",
            Icon::SplitDown => "icons/rows-2.svg",
            Icon::Play => "icons/play.svg",
            Icon::Settings => "icons/settings.svg",
            Icon::Type => "icons/type.svg",
            Icon::Stop => "icons/stop.svg",
            Icon::Sparkle => "icons/sparkle.svg",
            Icon::Mic => "icons/mic.svg",
            Icon::Scissors => "icons/scissors.svg",
            Icon::ExpandSelection => "icons/expand-selection.svg",
        }
    }
}
