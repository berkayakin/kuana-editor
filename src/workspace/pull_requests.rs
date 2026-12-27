//! The Pull Requests view's place in the workspace (`crate::pull_requests`):
//! which repository it's for (the shown one's GitHub remote; without one the
//! view has no tab), its files' diffs, Checkout and toasts.

use super::*;
use crate::{
    git,
    github::{self, RepoId},
    pull_requests::{PullRequestsEvent, Source},
};

impl Workspace {
    /// Whether the view has a tab: the shown repository's is on GitHub. A
    /// view restored open keeps it until that's known (`find_pull_source`).
    pub(super) fn has_pull_requests(&self) -> bool {
        self.pull_source || self.sidebar_mode == SidebarMode::PullRequests && self.pull_source_task.is_some()
    }

    /// Looks up the shown repository's GitHub remote, in the background.
    pub(super) fn find_pull_source(&mut self, cx: &mut Context<Self>) {
        let Some(repo) = self.repo(cx) else {
            self.set_pull_source(None, cx);
            return;
        };
        self.pull_source_task = Some(cx.spawn(async move |ws, cx| {
            let found = cx
                .background_executor()
                .spawn(async move {
                    let (remote, id) = git::pull_remote(&git::remotes(&repo).ok()?)?;
                    on_github(&id).then_some(Source { repo, remote, id })
                })
                .await;
            ws.update(cx, |ws, cx| ws.set_pull_source(found, cx)).ok();
        }));
    }

    fn set_pull_source(&mut self, source: Option<Source>, cx: &mut Context<Self>) {
        self.pull_source_task = None;
        self.pull_source = source.is_some();
        self.pull_requests.update(cx, |v, cx| v.set_source(source, cx));
        if !self.pull_source && self.sidebar_mode == SidebarMode::PullRequests {
            self.sidebar_mode = self.first_sidebar_view();
        }
        cx.notify();
    }

    pub(super) fn toggle_pull_requests(&mut self, _: &TogglePullRequests, window: &mut Window, cx: &mut Context<Self>) {
        if !self.has_pull_requests() {
            self.toast(ToastKind::Info, "No pull requests here", Some("The project's repository has no GitHub remote.".into()), cx);
            return;
        }
        if self.view_shown(SidebarMode::PullRequests) {
            self.set_view_shown(SidebarMode::PullRequests, false);
            self.focus_active(window, cx);
        } else {
            self.set_view_shown(SidebarMode::PullRequests, true);
            window.focus(&self.pull_requests.focus_handle(cx), cx);
        }
        self.save_state(cx);
        cx.notify();
    }

    pub(super) fn refresh_pull_requests(&mut self, _: &RefreshPullRequests, window: &mut Window, cx: &mut Context<Self>) {
        if !self.view_shown(SidebarMode::PullRequests) {
            self.toggle_pull_requests(&TogglePullRequests, window, cx);
        }
        self.pull_requests.update(cx, |v, cx| v.refresh(cx));
    }

    pub(super) fn on_pull_requests_event(&mut self, event: &PullRequestsEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            PullRequestsEvent::OpenFile { pull, file, review } => {
                let source = DiffSource::PullRequest { pull: pull.clone(), file: file.file.clone() };
                if let Some(diff) = self.show_diff(source, window, cx) {
                    diff.update(cx, |d, cx| d.set_review(review.clone(), cx));
                }
            }
            PullRequestsEvent::Run(op) => self.run_git(op.clone(), window, cx),
            PullRequestsEvent::Message { text, error } => {
                self.toast(if *error { ToastKind::Error } else { ToastKind::Success }, text.clone(), None, cx);
            }
            PullRequestsEvent::Leave => {
                if self.active_item(cx).is_some() {
                    self.focus_active(window, cx);
                }
            }
        }
    }
}

/// Whether a remote's host is GitHub: github.com, a server named after it, or
/// one there's a sign-in for (GitHub Enterprise under any name). Blocking.
fn on_github(id: &RepoId) -> bool {
    id.host == "github.com" || id.host.split('.').any(|part| part.contains("github")) || github::token(&id.host).is_some()
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use gpui::TestAppContext;
    use serde_json::json;

    use super::super::harness::{self, TempProject};
    use super::*;
    use crate::github::fake::Server;

    fn git(dir: &Path, args: &[&str]) -> String {
        let out = std::process::Command::new("git").args(args).current_dir(dir).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    }

    #[gpui::test]
    fn a_pull_requests_files_open_as_diffs(cx: &mut TestAppContext) {
        harness::init(cx);
        cx.executor().allow_parking();
        crate::git_store::NO_GIT.with(|off| off.set(false));
        let project = TempProject::new(&[("a.txt", "one\n")]);
        let dir = project.dir.clone();
        for args in [&["init", "-q", "-b", "main"][..], &["config", "user.email", "t@example.com"], &["config", "user.name", "T"], &["add", "."], &["commit", "-qm", "first"]] {
            git(&dir, args);
        }
        let base = git(&dir, &["rev-parse", "HEAD"]);
        git(&dir, &["switch", "-qc", "fix"]);
        project.write("a.txt", "two\n");
        git(&dir, &["commit", "-qam", "fix"]);
        let head = git(&dir, &["rev-parse", "HEAD"]);
        let ws = harness::workspace(cx);
        ws.open_project(cx, &dir);
        // No remote: no tab, and the action says so.
        assert!(!ws.read(cx, |ws, _| ws.all_views().contains(&SidebarMode::PullRequests)));
        ws.press(cx, TogglePullRequests);
        assert_eq!(ws.toasts(cx), ["No pull requests here"]);

        // The commits are here already, so nothing is fetched from GitHub.
        git(&dir, &["remote", "add", "origin", "https://github.com/o/r.git"]);
        let pull = json!({
            "number": 7, "title": "Fix it", "state": "OPEN", "updatedAt": "2026-12-27T10:08:47Z", "headRefName": "fix", "baseRefName": "main",
            "author": { "login": "ann" }, "id": "PR", "url": "https://github.com/o/r/pull/7", "body": "Some **text**", "baseRefOid": base, "headRefOid": head,
        });
        let server = Server::new(move |r| match r.body["variables"]["number"].as_u64() {
            Some(_) => (200, json!({ "data": { "repository": { "pullRequest": pull } } })),
            None => (200, json!({ "data": { "search": { "nodes": [pull] } } })),
        });
        ws.act(cx, |ws, _, cx| {
            ws.pull_requests.update(cx, |v, _| v.test_client = Some(server.client()));
            ws.find_pull_source(cx);
        });
        assert!(ws.read(cx, |ws, _| ws.all_views().contains(&SidebarMode::PullRequests)));
        ws.press(cx, TogglePullRequests);
        assert!(ws.read(cx, |ws, _| ws.view_shown(SidebarMode::PullRequests)));
        // Its row, then its file, from the keyboard.
        ws.press(cx, crate::editor::Newline);
        ws.press(cx, crate::editor::MoveDown);
        ws.press(cx, crate::editor::Newline);
        let diffs = ws.read(cx, |ws, cx| ws.diff_views(cx).iter().map(|d| d.read(cx).file()).collect::<Vec<_>>());
        assert_eq!(diffs, [dir.join("a.txt")]);

        // The remote goes: so does the view.
        git(&dir, &["remote", "remove", "origin"]);
        ws.act(cx, |ws, _, cx| ws.find_pull_source(cx));
        assert!(ws.read(cx, |ws, _| ws.sidebar_mode == SidebarMode::Files));
    }

    #[gpui::test]
    fn signed_out_says_how_to_sign_in(cx: &mut TestAppContext) {
        harness::init(cx);
        crate::git_store::NO_GIT.with(|off| off.set(false));
        let project = TempProject::new(&[("a.txt", "one\n")]);
        git(&project.dir, &["init", "-q", "-b", "main"]);
        git(&project.dir, &["remote", "add", "origin", "git@github.com:o/r.git"]);
        let ws = harness::workspace(cx);
        ws.open_project(cx, &project.dir);
        ws.press(cx, TogglePullRequests);
        // Drawn with its token field; there's no sign-in in tests.
        assert!(ws.read(cx, |ws, cx| ws.pull_requests.read(cx).signed_out()));
    }
}
