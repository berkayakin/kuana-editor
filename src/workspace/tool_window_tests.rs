//! The Push and Merge windows, in a real workspace (`harness`) on a real
//! repository: a window opens on the next turn of the event loop, so asking
//! twice before it's there, or closing it first, must leave one window or none.

use std::path::Path;

use gpui::TestAppContext;

use super::harness::{self, TempProject, Ws};
use super::*;
use crate::merge_view::{MergeView, MergeViewEvent};
use crate::tool_window::ToolWindow;

fn git(dir: &Path, args: &[&str]) {
    let out = std::process::Command::new("git").args(args).current_dir(dir).output().unwrap();
    // A merge with conflicts fails, as it should here.
    assert!(out.status.success() || args[0] == "merge", "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

/// A repository with one commit, open in a workspace with Git on.
fn repo_workspace(cx: &mut TestAppContext, project: &TempProject) -> Ws {
    harness::init(cx);
    crate::git_store::NO_GIT.with(|off| off.set(false));
    git(&project.dir, &["init", "-q", "-b", "main"]);
    // Windows runners' core.autocrlf=true would check files out with CRLF.
    for (key, value) in [("user.email", "t@example.com"), ("user.name", "T"), ("core.autocrlf", "false")] {
        git(&project.dir, &["config", key, value]);
    }
    git(&project.dir, &["add", "."]);
    git(&project.dir, &["commit", "-qm", "first"]);
    let ws = harness::workspace(cx);
    ws.open_project(cx, &project.dir);
    assert!(ws.read(cx, |ws, cx| ws.has_repo(cx)));
    ws
}

/// The windows of views `V` open now.
fn windows_of<V: 'static>(cx: &mut TestAppContext) -> usize {
    cx.update(|cx| cx.windows().iter().filter(|w| w.downcast::<ToolWindow<V>>().is_some()).count())
}

#[gpui::test]
fn push_asked_twice_opens_one_window(cx: &mut TestAppContext) {
    let project = TempProject::new(&[("a.txt", "one\n")]);
    let ws = repo_workspace(cx, &project);
    ws.act(cx, |ws, window, cx| {
        ws.show_push(window, cx);
        ws.show_push(window, cx);
    });
    assert_eq!(windows_of::<PushDialog>(cx), 1);
    // The one kept is the workspace's: closing its tool windows closes it.
    ws.act(cx, |ws, _, cx| ws.close_tool_windows(cx));
    assert_eq!(windows_of::<PushDialog>(cx), 0);
}

#[gpui::test]
fn push_closed_before_it_opens_stays_closed(cx: &mut TestAppContext) {
    let project = TempProject::new(&[("a.txt", "one\n")]);
    let ws = repo_workspace(cx, &project);
    // Another project opened meanwhile: the old one's windows go.
    ws.act(cx, |ws, window, cx| {
        ws.show_push(window, cx);
        ws.close_tool_windows(cx);
    });
    assert_eq!(windows_of::<PushDialog>(cx), 0);
    // And Push opens again afterwards.
    ws.act(cx, |ws, window, cx| ws.show_push(window, cx));
    assert_eq!(windows_of::<PushDialog>(cx), 1);
}

/// A repository whose `main` merge left `a.txt` and `b.txt` conflicted.
fn conflicted(cx: &mut TestAppContext) -> (TempProject, Ws) {
    let project = TempProject::new(&[("a.txt", "one\n"), ("b.txt", "one\n")]);
    let ws = repo_workspace(cx, &project);
    let dir = project.dir.clone();
    git(&dir, &["checkout", "-qb", "other"]);
    project.write("a.txt", "theirs\n");
    project.write("b.txt", "theirs\n");
    git(&dir, &["commit", "-qam", "theirs"]);
    git(&dir, &["checkout", "-q", "main"]);
    project.write("a.txt", "ours\n");
    project.write("b.txt", "ours\n");
    git(&dir, &["commit", "-qam", "ours"]);
    git(&dir, &["merge", "-q", "other"]);
    (project, ws)
}

/// The file the Merge window merges.
fn merging(cx: &mut TestAppContext, ws: &Ws) -> Option<PathBuf> {
    ws.read(cx, |ws, _| ws.merge_window.as_ref().map(|(_, path, _)| path.clone()))
}

fn merge_view(cx: &mut TestAppContext, ws: &Ws) -> Entity<MergeView> {
    ws.read(cx, |ws, cx| ws.merge_window.as_ref().and_then(|(handle, _, _)| crate::tool_window::view(handle, cx))).expect("a Merge window")
}

/// Resolve… goes through the conflicted files in one window: Apply marks a
/// file resolved and shows the next, and closes the window after the last.
#[gpui::test]
fn resolving_goes_from_file_to_file(cx: &mut TestAppContext) {
    let (project, ws) = conflicted(cx);
    let (a, b) = (project.path("a.txt"), project.path("b.txt"));
    ws.act(cx, |ws, _, cx| ws.refresh_git(cx));
    // Made outside Kuana: it says so, with a way in.
    assert_eq!(ws.toasts(cx), ["2 files have merge conflicts"]);
    ws.act(cx, |ws, window, cx| ws.run_toast_button(ToastButton::ResolveConflicts, window, cx));
    assert_eq!((merging(cx, &ws), windows_of::<MergeView>(cx)), (Some(a.clone()), 1));

    // To the other one and back, in the same window.
    for expected in [&b, &a] {
        merge_view(cx, &ws).update(cx, |_, cx| cx.emit(MergeViewEvent::OtherFile { forward: true }));
        harness::settle(cx);
        assert_eq!((merging(cx, &ws).as_ref(), windows_of::<MergeView>(cx)), (Some(expected), 1));
    }

    for (path, next) in [(&a, Some(b.clone())), (&b, None)] {
        let editor = ws.editor_for(cx, path).expect("its tab");
        editor.update(cx, |e, cx| e.replace_text("both\n", cx));
        merge_view(cx, &ws).update(cx, |_, cx| cx.emit(MergeViewEvent::Apply));
        harness::settle(cx);
        assert_eq!(merging(cx, &ws), next);
    }
    assert_eq!(windows_of::<MergeView>(cx), 0);
    assert_eq!((project.read("a.txt"), project.read("b.txt")), ("both\n".into(), "both\n".into()));
    let status = ws.read(cx, |ws, cx| ws.git_status(cx));
    assert_eq!((status.conflicted().count(), status.staged().count()), (0, 2));
}

/// A merge run here that stops shows the Commit view and one toast.
#[gpui::test]
fn a_merge_that_stops_shows_its_conflicts(cx: &mut TestAppContext) {
    let (project, ws) = conflicted(cx);
    git(&project.dir, &["merge", "--abort"]);
    ws.act(cx, |ws, window, cx| {
        ws.set_view_shown(SidebarMode::Commit, false);
        ws.execute_git(GitOp::Merge("other".into()), window, cx);
    });
    assert_eq!(ws.toasts(cx), ["Merge stopped on conflicts"]);
    ws.read(cx, |ws, cx| {
        assert!(ws.view_shown(SidebarMode::Commit));
        assert_eq!(ws.git_status(cx).conflicts["a.txt"].left, 1);
        assert_eq!(ws.git_status(cx).conflicts["a.txt"].simple, 0);
    });
}

/// A file one side deleted has nothing to merge: which version stays is asked.
#[gpui::test]
fn a_deleted_file_asks_what_to_keep(cx: &mut TestAppContext) {
    let project = TempProject::new(&[("a.txt", "one\n"), ("b.txt", "one\n")]);
    let ws = repo_workspace(cx, &project);
    let dir = project.dir.clone();
    git(&dir, &["checkout", "-qb", "other"]);
    git(&dir, &["rm", "-q", "a.txt"]);
    project.write("b.txt", "theirs\n");
    git(&dir, &["commit", "-qam", "theirs"]);
    git(&dir, &["checkout", "-q", "main"]);
    project.write("a.txt", "ours\n");
    project.write("b.txt", "ours\n");
    git(&dir, &["commit", "-qam", "ours"]);
    git(&dir, &["merge", "-q", "other"]);
    ws.act(cx, |ws, _, cx| ws.refresh_git(cx));
    ws.act(cx, |ws, window, cx| ws.resolve_conflicts(&ResolveConflicts, window, cx));
    assert_eq!(harness::prompt(cx).map(|(message, _)| message).as_deref(), Some("They deleted a.txt, you changed it"));
    harness::answer(cx, "Keep the File");
    assert_eq!(project.read("a.txt"), "ours\n");
    // Then the next file, which merges.
    assert_eq!(ws.read(cx, |ws, cx| ws.git_status(cx).conflicted().count()), 1);
    assert_eq!(merging(cx, &ws), Some(project.path("b.txt")));
}

/// Accept Both on two functions added at one place keeps each whole: the
/// tab knows the lines Git left outside the conflict from the versions.
#[gpui::test]
fn accept_both_keeps_whole_functions(cx: &mut TestAppContext) {
    let project = TempProject::new(&[("a.rs", "// top\n")]);
    let ws = repo_workspace(cx, &project);
    let dir = project.dir.clone();
    git(&dir, &["checkout", "-qb", "other"]);
    project.write("a.rs", "// top\nfn b() {\n    two();\n}\n");
    git(&dir, &["commit", "-qam", "theirs"]);
    git(&dir, &["checkout", "-q", "main"]);
    project.write("a.rs", "// top\nfn a() {\n    one();\n}\n");
    git(&dir, &["commit", "-qam", "ours"]);
    git(&dir, &["merge", "-q", "other"]);
    ws.act(cx, |ws, _, cx| ws.refresh_git(cx));
    ws.open(cx, &project.path("a.rs"));
    let at = ws.active_text(cx).find("one();").unwrap();
    ws.put_caret(cx, at);
    ws.press(cx, crate::editor::AcceptBoth);
    assert_eq!(ws.active_text(cx), "// top\nfn a() {\n    one();\n}\nfn b() {\n    two();\n}\n");
}

#[gpui::test]
fn merge_asked_twice_opens_one_window(cx: &mut TestAppContext) {
    let (project, ws) = conflicted(cx);
    let a = project.path("a.txt");
    ws.act(cx, |ws, window, cx| {
        ws.show_merge(a.clone(), window, cx);
        ws.show_merge(a.clone(), window, cx);
    });
    assert_eq!(windows_of::<MergeView>(cx), 1);
    ws.act(cx, |ws, _, cx| ws.close_tool_windows(cx));
    assert_eq!(windows_of::<MergeView>(cx), 0);
}

#[gpui::test]
fn merge_of_another_file_replaces_one_on_its_way(cx: &mut TestAppContext) {
    let (project, ws) = conflicted(cx);
    let (a, b) = (project.path("a.txt"), project.path("b.txt"));
    // Both files' versions are read first; then both ask for their window
    // before either opens.
    ws.act(cx, |ws, window, cx| {
        ws.show_merge(a.clone(), window, cx);
        ws.show_merge(b.clone(), window, cx);
    });
    assert_eq!(windows_of::<MergeView>(cx), 1);
    let merging = ws.read(cx, |ws, _| ws.merge_window.as_ref().map(|(_, path, _)| path.clone()));
    assert_eq!(merging, Some(b));
}

/// The warning that updating will conflict follows edits of a file that was
/// changed already, and hiding it lasts for that conflict only.
#[gpui::test]
fn the_update_warning_follows_edits(cx: &mut TestAppContext) {
    let project = TempProject::new(&[("a.txt", "one\ntwo\nthree\nfour\nfive\n")]);
    let ws = repo_workspace(cx, &project);
    let dir = project.dir.clone();
    git(&dir, &["checkout", "-qb", "upstream"]);
    project.write("a.txt", "one\ntwo\nthree\nfour\ntheirs\n");
    git(&dir, &["commit", "-qam", "theirs"]);
    git(&dir, &["checkout", "-q", "main"]);
    git(&dir, &["branch", "-q", "--set-upstream-to=upstream"]);
    let edited = |cx: &mut TestAppContext, text: &str| {
        project.write("a.txt", text);
        let path = project.path("a.txt");
        ws.act(cx, |ws, _, cx| ws.files_written([path], cx));
        harness::wait(cx, 2500);
        ws.read(cx, |ws, cx| ws.git_panel.read(cx).warns_of_incoming())
    };
    project.write("a.txt", "mine\ntwo\nthree\nfour\nfive\n");
    ws.act(cx, |ws, _, cx| ws.refresh_git(cx));
    harness::wait(cx, 2500);
    assert!(!ws.read(cx, |ws, cx| ws.git_panel.read(cx).warns_of_incoming()));

    // The file was modified before and still is: only its text says it.
    assert!(edited(cx, "mine\ntwo\nthree\nfour\nmine\n"));
    ws.act(cx, |ws, _, cx| ws.git_panel.update(cx, |p, cx| p.hide_incoming(cx)));
    assert!(!edited(cx, "mine\ntwo\nthree\nfour\nmine too\n"), "still the hidden one");
    assert!(!edited(cx, "mine\ntwo\nthree\nfour\nfive\n"));
    assert!(edited(cx, "mine\ntwo\nthree\nfour\nagain\n"), "a new conflict in the same file");
}

/// Resolve with AI for every file: line ends and byte order marks stay, a
/// restored tab's unsaved text counts, and secrets aren't sent.
#[gpui::test]
fn all_files_resolve_with_ai(cx: &mut TestAppContext) {
    use crate::ai::stream::test_server;
    use serde_json::json;

    // The answers come from a real thread.
    cx.executor().allow_parking();
    let files = ["bom.txt", "crlf.txt", "unsaved.txt", "ignored.txt", ".env"];
    let project = TempProject::new(&files.map(|name| (name, "x = 0\nend\n")));
    project.write("bom.txt", "\u{feff}first\nx = 0\nend\n");
    project.write(".aiignore", "ignored.txt\n");
    let ws = repo_workspace(cx, &project);
    let dir = project.dir.clone();
    let set_all = |x: &str| {
        for name in files {
            project.write(name, &format!("x = {x}\nend\n"));
        }
        project.write("bom.txt", &format!("\u{feff}first\nx = {x}\nend\n"));
    };
    git(&dir, &["checkout", "-qb", "other"]);
    set_all("theirs");
    git(&dir, &["commit", "-qam", "theirs"]);
    git(&dir, &["checkout", "-q", "main"]);
    set_all("ours");
    git(&dir, &["commit", "-qam", "ours"]);
    git(&dir, &["merge", "-q", "other"]);
    // As `core.autocrlf` checks it out: CRLF here, LF in the index.
    project.write("crlf.txt", &project.read("crlf.txt").replace('\n', "\r\n"));
    ws.act(cx, |ws, _, cx| ws.refresh_git(cx));

    ws.set_auto_save(cx, AutoSave::Off);
    ws.open(cx, &project.path("bom.txt"));
    ws.open(cx, &project.path("unsaved.txt"));
    // As a session restores a tab with unsaved text: not read yet.
    let kept = project.read("unsaved.txt").replace("end", "end, edited");
    ws.act(cx, |ws, window, cx| {
        let old = ws.tab_for(&project.path("unsaved.txt"), cx).unwrap();
        ws.remove_tab(&old, window, cx);
        let unloaded = crate::editor::Unloaded { cursor: 0, top_line: None, unsaved: Some(ropey::Rope::from_str(&kept)), folds: Vec::new(), encoding: None };
        let path = project.path("unsaved.txt");
        let tab = cx.new(|cx| Editor::new_unloaded(Some(path), unloaded, cx));
        ws.editors.push(tab);
    });

    let answer = [
        format!("data: {}\n\n", json!({ "choices": [{ "delta": { "content": "```\nx = both\n```" }, "finish_reason": "stop" }] })),
        "data: [DONE]\n\n".to_string(),
    ]
    .concat();
    let server = test_server::start(vec![(200, "text/event-stream", answer); 5]);
    let settings = Settings::parse(&json!({ "ai": { "provider": "ollama", "model": "m", "providers": { "ollama": { "url": server.url } } } }).to_string()).unwrap();
    cx.update(|cx| cx.set_global(settings));
    ws.act(cx, |ws, _, cx| ws.resolve_all_with_ai(cx));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while ws.read(cx, |ws, _| ws.ai_conflicts.is_some()) {
        assert!(std::time::Instant::now() < deadline, "no answer");
        harness::settle(cx);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }

    assert_eq!(ws.toasts(cx).last().map(String::as_str), Some("The AI resolved 3 conflicts in 3 files"));
    let detail = ws.read(cx, |ws, _| ws.toasts.last().unwrap().detail.clone()).unwrap_or_default();
    assert!(detail.contains(".env, ignored.txt"), "{detail}");
    assert_eq!(server.requests.lock().unwrap().len(), 3);
    assert_eq!(project.read("bom.txt"), "\u{feff}first\nx = both\nend\n");
    assert_eq!(project.read("crlf.txt"), "x = both\r\nend\r\n");
    assert_eq!(project.read("unsaved.txt"), "x = both\nend, edited\n");
    for name in ["ignored.txt", ".env"] {
        assert!(project.read(name).contains("<<<<<<<"), "{name}");
    }
}
