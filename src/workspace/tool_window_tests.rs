//! The Push and Merge windows, in a real workspace (`harness`) on a real
//! repository: a window opens on the next turn of the event loop, so asking
//! twice before it's there, or closing it first, must leave one window or none.

use std::path::Path;

use gpui::TestAppContext;

use super::harness::{self, TempProject, Ws};
use super::*;
use crate::merge_view::MergeView;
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
    for args in [&["init", "-q", "-b", "main"][..], &["config", "user.email", "t@example.com"], &["config", "user.name", "T"], &["add", "."], &["commit", "-qm", "first"]] {
        git(&project.dir, args);
    }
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
