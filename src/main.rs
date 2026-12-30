// A GUI app on Windows: no console window opens with it.
#![cfg_attr(windows, windows_subsystem = "windows")]

// The GPUI-free core (`crates/kuana-core`), at the root as before.
use kuana_core::{encoding, exec, fs, paths, process, project, project_folders, search, watcher};
mod about;
mod acp;
mod agents;
mod ai;
#[cfg(test)]
mod host_lint;
// The server runs in-process, so this computer is the host, and remote
// hosts are POSIX.
#[cfg(all(test, unix))]
mod remote_tests;
mod askpass;
mod agent_ide;
mod claude_ide;
mod gemini_ide;
mod autopilot;
mod python;
mod assets;
mod bookmark_dialog;
mod branch_picker;
mod busy;
mod cli;
mod clone_dialog;
mod color;
mod conflict;
mod contrast;
mod context_menu;
mod dap;
mod database;
mod debugger;
mod dictation;
mod diff_view;
mod document;
mod document_diff;
mod document_store;
mod downloads;
mod editor;
mod extension_map;
mod extension_panel;
mod extension_view;
mod extensions;
mod editorconfig;
mod file_history;
mod file_icons;
mod file_types;
mod find_bar;
mod fold;
mod grid;
mod format;
mod git;
mod git_log;
mod hierarchy;
mod git_panel;
mod git_store;
mod github;
mod image_view;
mod import;
mod instance;
mod input_dialog;
mod keymap;
mod languages;
mod local_history;
mod local_time;
mod lint;
mod lsp;
mod markdown_preview;
mod multibuffer;
mod merge_view;
mod nav_history;
mod onboarding;
mod pane_item;
mod panic_log;
mod picker;
mod postfix;
mod preview;
mod problems_panel;
mod project_settings;
mod project_tree;
mod test_explorer;
mod todo;
mod trust;
mod trust_dialog;
mod preferences;
mod run;
mod scratch;
mod schemas;
mod project_search;
mod pull_requests;
mod pull_review;
mod push_dialog;
mod remotes_dialog;
mod results_panel;
mod selectable_text;
mod settings;
mod snippets;
mod state;
mod syntax;
mod terminal;
mod test_run;
mod theme;
mod theme_picker;
mod tool_window;
mod transition;
mod ui;
mod updater;
mod wasi_sdk;
mod window_frame;
mod workspace;
mod wrap;

use std::path::PathBuf;

use gpui::{App, Menu, MenuItem};

use crate::{
    editor::*,
    workspace::{
        CheckForUpdates, CloseTab, CloseWindow, DecreaseFontSize, FileStructure, Find, IncreaseFontSize, OpenSettings, OpenExtensions, ProjectTrust,
        ResetFontSize, Rerun, RunConfiguration, RunSelected, DebugSelected, SplitDown, SplitRight, StopRun, ShowFileHistory, ToggleGitLog, ToggleTerminal, FindAction, FindInFiles, GitBranches, GitStash, ManageRemotes, GitClone, GitFetch,
        GitInit, GitPull, GitPush, GitSync, GitUndoCommit, ResolveConflicts, GoToFile, GoToLine, MinimizeWindow, ZoomWindow, NewFile, NewWindow, NextTab, OpenFile,
        OpenFolder, OpenFolderInThisWindow, AddFolderToProject, ConnectToHost, ConnectToWsl, AttachToContainer, OpenInDevContainer, OpenRemote, PrevTab, Quit, RecentFiles, RecentProjects,
        Replace, ReplaceInFiles, Save, SaveAs, SearchEverywhere, SelectTheme, ShowCommit,
        ToggleProblems, ToggleResults, ToggleSidebar, ToggleSecondSidebar, ToggleZenMode, ImportSettings, WelcomeSetup, GoToSymbol, InstallShellCommand,
        DebugConfiguration, Resume, PauseProgram, StepOver, StepInto, StepOut, AttachToProcess, AddConditionalBreakpoint, AddLogpoint,
        ToggleBookmark, ToggleBookmarkWithMnemonic, ShowBookmarks, NextBookmark, PreviousBookmark, ShowTodo, ShowTestExplorer, ProblemsInEditor, NavigateBack, NavigateForward,
        NewScratchFile,
    },
};

fn menus() -> Vec<Menu> {
    menus_for(cfg!(target_os = "macos"))
}

/// The app's menus: macOS's menu bar, or the title bar's ☰ elsewhere
/// (`Workspace::open_app_menu`), where there's no app menu: its items go
/// under File and Help, as Windows and Linux apps have them.
fn menus_for(mac: bool) -> Vec<Menu> {
    let mut file = vec![
        MenuItem::action("New File", NewFile),
        MenuItem::action("New Scratch File…", NewScratchFile),
        MenuItem::action("New Window", NewWindow),
        MenuItem::separator(),
        MenuItem::action("Open File…", OpenFile),
        MenuItem::action("Open Folder…", OpenFolder),
        MenuItem::action("Open Folder in This Window…", OpenFolderInThisWindow),
        MenuItem::action("Add Folder to Project…", AddFolderToProject),
        MenuItem::action("Recent Projects…", RecentProjects),
        MenuItem::action("Connect to SSH Host…", ConnectToHost),
    ];
    if cfg!(windows) {
        file.push(MenuItem::action("Connect to WSL…", ConnectToWsl));
    }
    file.extend([
        MenuItem::action("Attach to Running Container…", AttachToContainer),
        MenuItem::action("Open in Dev Container", OpenInDevContainer),
        MenuItem::action("Clone Repository…", GitClone),
        MenuItem::action("Import Settings…", ImportSettings),
        MenuItem::separator(),
        MenuItem::action("Save", Save),
        MenuItem::action("Save As…", SaveAs),
        MenuItem::separator(),
    ]);
    if !mac {
        file.extend([
            MenuItem::action("Settings…", OpenSettings),
            MenuItem::action("Extensions…", OpenExtensions),
            MenuItem::action("Project Trust…", ProjectTrust),
            MenuItem::separator(),
        ]);
    }
    file.extend([MenuItem::action("Close Tab", CloseTab), MenuItem::action("Close Window", CloseWindow)]);
    if !mac {
        file.extend([MenuItem::separator(), MenuItem::action("Exit", Quit)]);
    }
    let mut menus = Vec::new();
    if mac {
        menus.push(Menu {
            name: "Kuana".into(),
            disabled: false,
            items: vec![
                MenuItem::action("About Kuana", about::About),
                MenuItem::action("Check for Updates…", CheckForUpdates),
                MenuItem::separator(),
                MenuItem::action("Settings…", OpenSettings),
                MenuItem::action("Extensions…", OpenExtensions),
                MenuItem::action("Project Trust…", ProjectTrust),
                MenuItem::action("Welcome Setup…", WelcomeSetup),
                MenuItem::action("Install 'kuana' Shell Command", InstallShellCommand),
                MenuItem::separator(),
                MenuItem::action("Quit Kuana", Quit),
            ],
        });
    }
    menus.extend([
        Menu { name: "File".into(), items: file, disabled: false },
        Menu {
            name: "Edit".into(),
            disabled: false,
            items: vec![
                MenuItem::action("Undo", Undo),
                MenuItem::action("Redo", Redo),
                MenuItem::separator(),
                MenuItem::action("Cut", Cut),
                MenuItem::action("Copy", Copy),
                MenuItem::action("Paste", Paste),
                MenuItem::separator(),
                MenuItem::action("Select All", SelectAll),
                MenuItem::action("Select Next Occurrence", SelectNextOccurrence),
                MenuItem::action("Toggle Comment", ToggleComment),
                MenuItem::action("Duplicate Line", DuplicateLine),
                MenuItem::action("Rename…", RenameSymbol),
                MenuItem::action("Reformat Code", ReformatCode),
                MenuItem::separator(),
                MenuItem::action("Find…", Find),
                MenuItem::action("Replace…", Replace),
                MenuItem::action("Find in Files…", FindInFiles),
                MenuItem::action("Replace in Files…", ReplaceInFiles),
                MenuItem::separator(),
                MenuItem::action("Dictate", dictation::Dictate),
            ],
        },
        Menu {
            name: "Navigate".into(),
            disabled: false,
            items: vec![
                MenuItem::action("Back", NavigateBack),
                MenuItem::action("Forward", NavigateForward),
                MenuItem::separator(),
                MenuItem::action("Search Everywhere", SearchEverywhere),
                MenuItem::action("Go to File…", GoToFile),
                MenuItem::action("Recent Files…", RecentFiles),
                MenuItem::action("Go to Line…", GoToLine),
                MenuItem::action("File Structure…", FileStructure),
                MenuItem::action("Go to Symbol…", GoToSymbol),
                MenuItem::separator(),
                MenuItem::action("Go to Declaration", GoToDeclaration),
                MenuItem::action("Go to Implementation", GoToImplementation),
                MenuItem::action("Go to Type Definition", GoToTypeDefinition),
                MenuItem::action("Find Usages", FindUsages),
                MenuItem::separator(),
                MenuItem::action("Next Problem", NextProblem),
                MenuItem::action("Previous Problem", PreviousProblem),
                MenuItem::separator(),
                MenuItem::action("Toggle Bookmark", ToggleBookmark),
                MenuItem::action("Toggle Bookmark with Mnemonic…", ToggleBookmarkWithMnemonic),
                MenuItem::action("Show Bookmarks…", ShowBookmarks),
                MenuItem::action("Next Bookmark", NextBookmark),
                MenuItem::action("Previous Bookmark", PreviousBookmark),
                MenuItem::separator(),
                MenuItem::action("Find Action…", FindAction),
            ],
        },
        Menu {
            name: "View".into(),
            disabled: false,
            items: vec![
                MenuItem::action("Toggle Sidebar", ToggleSidebar),
                MenuItem::action("Toggle Second Sidebar", ToggleSecondSidebar),
                MenuItem::action("Toggle Problems", ToggleProblems),
                MenuItem::action("TODO", ShowTodo),
                MenuItem::action("Problems in Editor", ProblemsInEditor),
                MenuItem::action("Find Panel", ToggleResults),
                MenuItem::action("Terminal", ToggleTerminal),
                MenuItem::action("Soft-Wrap", ToggleSoftWrap),
                MenuItem::action("Zen Mode", ToggleZenMode),
                MenuItem::separator(),
                MenuItem::action("Select Theme…", SelectTheme),
                MenuItem::action("Increase Font Size", IncreaseFontSize),
                MenuItem::action("Decrease Font Size", DecreaseFontSize),
                MenuItem::action("Reset Font Size", ResetFontSize),
                MenuItem::separator(),
                MenuItem::action("Split Right", SplitRight),
                MenuItem::action("Split Down", SplitDown),
                MenuItem::separator(),
                MenuItem::action("Next Tab", NextTab),
                MenuItem::action("Previous Tab", PrevTab),
            ],
        },
        Menu {
            name: "Run".into(),
            disabled: false,
            items: vec![
                MenuItem::action("Run", RunSelected),
                MenuItem::action("Rerun Last", Rerun),
                MenuItem::action("Run…", RunConfiguration),
                MenuItem::action("Run at Caret", RunAtCaret),
                MenuItem::action("Stop", StopRun),
                MenuItem::action("Test Explorer", ShowTestExplorer),
                MenuItem::separator(),
                MenuItem::action("Debug", DebugSelected),
                MenuItem::action("Debug at Caret", DebugAtCaret),
                MenuItem::action("Debug…", DebugConfiguration),
                MenuItem::action("Attach to Process…", AttachToProcess),
                MenuItem::action("Toggle Line Breakpoint", ToggleBreakpoint),
                MenuItem::action("Add Conditional Breakpoint…", AddConditionalBreakpoint),
                MenuItem::action("Add Logpoint…", AddLogpoint),
                MenuItem::action("Resume Program", Resume),
                MenuItem::action("Pause Program", PauseProgram),
                MenuItem::action("Step Over", StepOver),
                MenuItem::action("Step Into", StepInto),
                MenuItem::action("Step Out", StepOut),
            ],
        },
        Menu {
            name: "Git".into(),
            disabled: false,
            items: vec![
                MenuItem::action("Commit…", ShowCommit),
                MenuItem::action("Update Project…", GitPull),
                MenuItem::action("Push…", GitPush),
                MenuItem::action("Sync", GitSync),
                MenuItem::action("Fetch", GitFetch),
                MenuItem::action("Undo Last Commit", GitUndoCommit),
                MenuItem::action("Resolve Conflicts…", ResolveConflicts),
                MenuItem::separator(),
                MenuItem::action("Branches…", GitBranches),
                MenuItem::action("Stash Changes…", GitStash),
                MenuItem::action("Manage Remotes…", ManageRemotes),
                MenuItem::action("Log", ToggleGitLog),
                MenuItem::action("Show History for File", ShowFileHistory),
                MenuItem::action("Open Repository in Browser", OpenRemote),
                MenuItem::separator(),
                MenuItem::action("Clone Repository…", GitClone),
                MenuItem::action("Initialize Repository", GitInit),
            ],
        },
    ]);
    menus.push(if mac {
        // GPUI makes the menu named "Window" the app's windows menu: macOS then
        // lists the open windows in it and in the Dock icon's menu.
        Menu {
            name: "Window".into(),
            disabled: false,
            items: vec![
                MenuItem::action("Minimize", MinimizeWindow),
                MenuItem::action("Zoom", ZoomWindow),
            ],
        }
    } else {
        Menu {
            name: "Help".into(),
            disabled: false,
            items: vec![
                MenuItem::action("Welcome Setup…", WelcomeSetup),
                MenuItem::separator(),
                MenuItem::action("Check for Updates…", CheckForUpdates),
                MenuItem::action("About Kuana", about::About),
            ],
        }
    });
    menus
}

/// Run as a bare binary (`cargo run`), macOS names the app after the executable, `kuana`.
/// This fixes the menu bar; the Dock label still says `kuana` until Kuana runs as the bundled
/// `Kuana.app`, which gets its name from Info.plist. Must run before the application starts.
#[cfg(target_os = "macos")]
fn set_app_name() {
    use objc2::{rc::Retained, runtime::AnyObject};
    use objc2_foundation::{NSBundle, NSMutableDictionary, NSString, ns_string};

    let bundle = NSBundle::mainBundle();
    if bundle.bundlePath().to_string().ends_with(".app") {
        return;
    }
    let Some(info) = bundle.infoDictionary() else { return };
    // Without a bundle, Foundation builds this dictionary in memory and it is mutable.
    let info: Retained<NSMutableDictionary<NSString, AnyObject>> = unsafe { Retained::cast_unchecked(info) };
    info.insert(ns_string!("CFBundleName"), &*NSString::from_str("Kuana"));
}

/// Sets the Dock icon so it also shows when running the bare binary
/// (`cargo run`); a bundled `.app` gets it from `Kuana.icns` as well.
#[cfg(target_os = "macos")]
fn set_dock_icon() {
    use objc2::{AllocAnyThread, MainThreadMarker};
    use objc2_app_kit::{NSApplication, NSImage};
    use objc2_foundation::NSData;

    static ICON: &[u8] = include_bytes!("../assets/app-icon/macos/icon_512.png");

    let Some(mtm) = MainThreadMarker::new() else { return };
    let data = NSData::with_bytes(ICON);
    if let Some(image) = NSImage::initWithData(NSImage::alloc(), &data) {
        unsafe { NSApplication::sharedApplication(mtm).setApplicationIconImage(Some(&image)) };
    }
}

/// AppKit zooms a window on a double click in its title bar strip before the
/// view under the pointer sees the click: on the title bar's buttons too, and
/// along with Kuana's own drag areas, so the two could cancel out. Double
/// clicks in that strip go to GPUI's view directly (`window_drag_area` zooms);
/// single ones still go through AppKit (the traffic lights are its buttons).
/// AppKit adds its own Start Dictation… to the menu named Edit; Kuana's
/// Dictate is there instead (`crate::dictation`), so it goes.
#[cfg(target_os = "macos")]
fn hide_system_dictation_item() {
    use objc2::runtime::AnyObject;
    use objc2_foundation::{NSDictionary, NSNumber, NSString, NSUserDefaults};
    let key = NSString::from_str("NSDisabledDictationMenuItem");
    let yes = NSNumber::new_bool(true);
    let value: &AnyObject = yes.as_ref();
    let defaults = NSDictionary::from_slices(&[&*key], &[value]);
    // SAFETY: a dictionary of a string key to a number, as the call takes.
    unsafe { NSUserDefaults::standardUserDefaults().registerDefaults(&defaults) };
}

#[cfg(target_os = "macos")]
fn limit_window_zoom() {
    use objc2::runtime::{AnyClass, AnyObject, Bool, Imp, Sel};
    use objc2::{Encode, Encoding, msg_send, sel};

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Point {
        x: f64,
        y: f64,
    }
    unsafe impl Encode for Point {
        const ENCODING: Encoding = Encoding::Struct("CGPoint", &[f64::ENCODING, f64::ENCODING]);
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Rect {
        origin: Point,
        size: Point,
    }
    unsafe impl Encode for Rect {
        const ENCODING: Encoding =
            Encoding::Struct("CGRect", &[Point::ENCODING, Encoding::Struct("CGSize", &[f64::ENCODING, f64::ENCODING])]);
    }
    const LEFT_MOUSE_DOWN: usize = 1;

    /// GPUI's view, among the content view's subviews (a blur view may be one too).
    unsafe fn gpui_view(window: &AnyObject) -> Option<&AnyObject> {
        let class = AnyClass::get(c"GPUIView")?;
        unsafe {
            let content: &AnyObject = msg_send![window, contentView];
            let subviews: &AnyObject = msg_send![content, subviews];
            let count: usize = msg_send![subviews, count];
            (0..count).map(|i| -> &AnyObject { msg_send![subviews, objectAtIndex: i] }).find(|view| {
                let is: Bool = msg_send![*view, isKindOfClass: class];
                is.as_bool()
            })
        }
    }

    extern "C-unwind" fn send_event(this: &AnyObject, _: Sel, event: &AnyObject) {
        unsafe {
            let kind: usize = msg_send![event, type];
            // `clickCount` only exists on mouse events.
            if kind == LEFT_MOUSE_DOWN && { let clicks: isize = msg_send![event, clickCount]; clicks } >= 2_isize {
                let at: Point = msg_send![event, locationInWindow];
                let content: &AnyObject = msg_send![this, contentView];
                let frame: Rect = msg_send![content, frame];
                // Window coordinates start at the bottom.
                if frame.size.y - at.y < workspace::TITLEBAR_HEIGHT as f64
                    && let Some(view) = gpui_view(this)
                {
                    let _: () = msg_send![view, mouseDown: event];
                    return;
                }
            }
            // The class GPUI's is made from (not `this`'s superclass: observing
            // a window swaps its class for a subclass).
            let panel = AnyClass::get(c"GPUIPanel").is_some_and(|panel| {
                let is: Bool = msg_send![this, isKindOfClass: panel];
                is.as_bool()
            });
            let Some(base) = AnyClass::get(if panel { c"NSPanel" } else { c"NSWindow" }) else { return };
            let _: () = msg_send![super(this, base), sendEvent: event];
        }
    }
    // GPUI registers its window classes before `main` runs.
    let imp = unsafe { std::mem::transmute::<extern "C-unwind" fn(&AnyObject, Sel, &AnyObject), Imp>(send_event) };
    for name in [c"GPUIWindow", c"GPUIPanel"] {
        if let Some(class) = AnyClass::get(name) {
            unsafe { objc2::ffi::class_addMethod(std::ptr::from_ref(class).cast_mut(), sel!(sendEvent:), imp, c"v@:@".as_ptr()) };
        }
    }
}

fn main() {
    // Started by Git or SSH to ask for a password: ask the Kuana that ran it.
    if let Some(code) = askpass::run_if_asked() {
        std::process::exit(code);
    }
    theme::move_legacy_config();
    if let Some(config) = theme::config_dir() {
        panic_log::install(config.join("logs"));
        local_history::init(&config);
    }
    let raw: Vec<String> = std::env::args().skip(1).collect();
    if raw.first().is_some_and(|a| a == "extension") {
        std::process::exit(cli::extension_command(&raw[1..]));
    }
    let args: Vec<PathBuf> = raw.into_iter().map(PathBuf::from).collect();
    let autopilot = autopilot::from_env();
    // A Kuana already running takes the paths; this launch is done.
    let Ok(instance) = instance::claim(&args) else { return };
    // Git, language servers and debug adapters run with the login shell's
    // PATH (`search_path`); ask the shell while the window opens, not when
    // the first Git status waits for it.
    std::thread::spawn(|| {
        lsp::servers::search_path();
    });

    #[cfg(target_os = "macos")]
    set_app_name();
    #[cfg(target_os = "macos")]
    limit_window_zoom();
    #[cfg(target_os = "macos")]
    hide_system_dictation_item();

    // Finder (Open With, double-click) and the `kuana` command send paths as
    // open-file events; they're handled once the app is running.
    let (open_tx, mut open_rx) = futures::channel::mpsc::unbounded::<Vec<String>>();
    let app = gpui_platform::application().with_assets(assets::Assets);
    // Later launches' paths come the same way (none: see below).
    if let Some(instance) = instance {
        let open_tx = open_tx.clone();
        instance.serve(move |paths| {
            let urls = paths.iter().filter_map(|p| url::Url::from_file_path(p).ok()).map(String::from).collect();
            let _ = open_tx.unbounded_send(urls);
        });
    }
    app.on_open_urls(move |urls| {
        let _ = open_tx.unbounded_send(urls);
    });
    app.run(move |cx: &mut App| {
        // Before any window or notification: Windows' AppUserModelID (the
        // installer's shortcuts carry the same, so the taskbar groups them with
        // Kuana's windows, and toasts need one), Linux's notifying app name.
        cx.set_app_identity("dev.kuana.editor", "Kuana");
        // Git's questions (passwords, passphrases) asked in a window.
        // Remote hosts' questions too (`kuana-server` relays them).
        kuana_core::remote::client::set_asker(std::sync::Arc::new(askpass::ask_remote));
        if let Some(mut questions) = askpass::serve() {
            cx.spawn(async move |cx| {
                use futures::StreamExt as _;
                while let Some(question) = questions.next().await {
                    cx.update(|cx| ask_in_window(question, cx));
                }
            })
            .detach();
        }
        // Paths from other apps (a Finder launch's documents are already here,
        // a second launch's come later) open in the first window once it's
        // open: windows open on the next turn of the event loop, and one
        // looked for before that would be another window.
        let (first_opened, first_open) = futures::channel::oneshot::channel::<()>();
        cx.spawn(async move |cx| {
            use futures::StreamExt as _;
            first_open.await.ok();
            while let Some(urls) = open_rx.next().await {
                let paths = cli::paths_from_urls(&urls);
                match (urls.is_empty(), paths.is_empty()) {
                    // A launch without paths on macOS: the running Kuana comes
                    // to the front, as a click on its Dock icon does.
                    (true, _) if cfg!(target_os = "macos") => cx.update(|cx| cx.activate(true)),
                    // Elsewhere a new window, as VS Code opens: what the Start
                    // menu and the taskbar's Shift+click / middle click mean.
                    (true, _) => cx.update(|cx| {
                        let front = cx.active_window().or_else(|| cx.windows().into_iter().next());
                        let near = front.and_then(|w| w.update(cx, |_, window, _| window.bounds()).ok());
                        workspace::open_window(near, cx, |_, _, _| {}).detach();
                        cx.activate(true);
                    }),
                    (false, true) => {}
                    (false, false) => cx.update(|cx| open_external(paths, cx)),
                }
            }
        })
        .detach();
        #[cfg(target_os = "macos")]
        set_dock_icon();
        assets::load_fonts(cx);
        // Settings first: the theme and key bindings come from them.
        let problems = settings::init(cx);
        cx.set_global(settings::StartupProblems(problems));
        // Before the theme, which may come from an extension, and before any
        // file opens, whose language may too.
        extensions::reload(cx);
        // Now that every language is known.
        let unknown = file_types::unknown_languages(&settings::Settings::get(cx).file_types);
        cx.global_mut::<settings::StartupProblems>().0.extend(unknown.into_iter().map(|p| format!("settings.json: {p}")));
        // Registry extensions update by themselves, as in Zed.
        extensions::updates::init(cx);
        // What extensions' code asks of the UI while it runs (extensions::ui_host).
        if let Some(mut requests) = extensions::ui_host::take_requests() {
            cx.spawn(async move |cx| {
                use futures::StreamExt;
                while let Some(request) = requests.next().await {
                    cx.update(|cx| workspace::handle_extension_request(request, cx));
                }
            })
            .detach();
        }
        theme::init(cx);
        updater::init(cx);
        state::init(cx);
        agents::store::init(cx);
        dictation::init(cx);
        // A dictation that couldn't start or go on says why where you are.
        if let Some(store) = dictation::store(cx) {
            cx.subscribe(&store, |_, event, cx| {
                let dictation::DictationEvent::Failed(why) = event;
                workspace::show_dictation_error(why.clone(), cx);
            })
            .detach();
        }
        // A click on an agent session's notification brings it back; one of
        // its buttons answers the question it asked, where it is.
        cx.on_system_notification_response(|response, cx| match response.action_id {
            None => workspace::show_notified_session(&response.tag, cx),
            Some(option) => workspace::answer_from_notification(&response.tag, &option, cx),
        });
        // Quitting doesn't leave a file being saved half written.
        cx.on_app_quit(|_| {
            document::wait_for_saves();
            async {}
        })
        .detach();
        cx.on_action(|_: &IncreaseFontSize, cx| theme::zoom(Some(1.), cx));
        cx.on_action(|_: &DecreaseFontSize, cx| theme::zoom(Some(-1.), cx));
        cx.on_action(|_: &ResetFontSize, cx| theme::zoom(None, cx));
        // Quitting asks each window with unsaved edits in turn.
        cx.on_action(|_: &Quit, cx| cx.defer(workspace::quit));
        cx.on_action(|_: &about::About, cx| about::open(cx));
        // Also from the Preferences window, which has no workspace to handle them.
        cx.on_action(|_: &OpenSettings, cx| preferences::open(None, cx));
        cx.on_action(|_: &OpenExtensions, cx| preferences::open(Some(preferences::Page::Extensions), cx));
        cx.on_action(|_: &NewWindow, cx| {
            workspace::open_window(None, cx, |_, _, _| {}).detach();
        });
        // Menu items show their shortcuts; another keymap changes them.
        cx.observe_global::<keymap::Installed>(|cx| cx.set_menus(menus())).detach();
        // The Dock menu and jump list list recent projects, ones opened by
        // Kuanas from before they did too.
        workspace::update_recent_projects(|_| {}, cx);

        // The folders on the command line are one project (the first its
        // primary folder); files open in it. Without paths, reopen the last project.
        let (dirs, files): (Vec<PathBuf>, Vec<PathBuf>) = args
            .into_iter()
            .map(|p| paths::canonicalize(&p).unwrap_or(p))
            .partition(|p| p.is_dir());
        let restore = dirs.is_empty() && files.is_empty();
        let onboarding = state::SessionState::needs_onboarding();
        let first = workspace::open_window(None, cx, move |workspace, window, cx| {
            if restore {
                workspace.restore_last_project(window, cx);
            }
            if !dirs.is_empty() {
                workspace.open_folders(dirs, window, cx);
            }
            for path in files {
                workspace.open_path(path, window, cx);
            }
            if onboarding {
                workspace.show_onboarding(window, cx);
            }
        });
        // The menu bar comes once the window has drawn: setting it makes AppKit load its
        // Writing Tools (~100 ms), which held the first frame back. A frame's callbacks run
        // before it draws, so the second frame's, after the first is on screen.
        cx.activate(true);
        // The window opens on the next turn of the event loop.
        cx.spawn(async move |cx| {
            let first = first.await;
            first_opened.send(()).ok();
            cx.update(|cx| {
                match first {
                    Some(window) => {
                        window
                            .update(cx, |_, window, _| {
                                window.on_next_frame(|window, _| window.on_next_frame(|_, cx| cx.set_menus(menus())))
                            })
                            .ok();
                    }
                    None => cx.set_menus(menus()),
                }
                match autopilot {
                    Some(steps) => autopilot::run(steps, cx),
                    // A scripted run has no one to ask.
                    None => {
                        if let (Some(window), Some(config)) = (first, theme::config_dir()) {
                            window.update(cx, |_, window, cx| panic_log::offer_report(&config.join("logs"), window, cx)).ok();
                        }
                    }
                }
            });
        })
        .detach();
        // The About window alone doesn't keep Kuana running.
        cx.on_window_closed(|cx, _| {
            if cx.windows().iter().all(|w| w.downcast::<workspace::Workspace>().is_none()) {
                cx.quit();
            }
        })
        .detach();
    });
}

/// Shows a Git or SSH question in the frontmost project window, brought
/// forward (the operation that asks was started there). Without one, the
/// question is dropped, which cancels it.
fn ask_in_window(question: askpass::Question, cx: &mut App) {
    let window = cx
        .active_window()
        .and_then(|w| w.downcast::<workspace::Workspace>())
        .or_else(|| cx.windows().into_iter().find_map(|w| w.downcast::<workspace::Workspace>()));
    if let Some(window) = window {
        cx.activate(true);
        window.update(cx, |ws, window, cx| ws.answer_question(question, window, cx)).ok();
    }
}

/// Opens paths from another app in the frontmost Kuana window (a new one
/// when there's none).
fn open_external(paths: Vec<std::path::PathBuf>, cx: &mut App) {
    cx.activate(true);
    let window = cx
        .active_window()
        .and_then(|w| w.downcast::<workspace::Workspace>())
        .or_else(|| cx.windows().into_iter().find_map(|w| w.downcast::<workspace::Workspace>()));
    match window {
        Some(window) => {
            window.update(cx, |ws, window, cx| ws.open_external(paths, window, cx)).ok();
        }
        None => {
            workspace::open_window(None, cx, move |ws, window, cx| ws.open_external(paths, window, cx)).detach();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::Action;

    fn action_names(menus: &[Menu]) -> Vec<&'static str> {
        menus
            .iter()
            .flat_map(|m| &m.items)
            .filter_map(|item| match item {
                MenuItem::Action { action, .. } => Some(action.name()),
                _ => None,
            })
            .collect()
    }

    /// Without the app menu, its items still have a place (Window's and the
    /// shell command are macOS's own).
    #[test]
    fn menus_elsewhere_keep_the_app_menus_items() {
        let elsewhere = action_names(&menus_for(false));
        let mac_only = [MinimizeWindow.name(), ZoomWindow.name(), InstallShellCommand.name()];
        for name in action_names(&menus_for(true)) {
            assert!(elsewhere.contains(&name) || mac_only.contains(&name), "{name} is only in the macOS menus");
        }
    }
}
