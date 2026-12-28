//! Getting through merge conflicts: Resolve… goes from one conflicted file
//! to the next in the Merge view (`show_merge`), asks which version to keep
//! where there's nothing to merge (binary files, a file deleted on one
//! side), and Resolve with AI answers them all, for review. What a pull or
//! merge left conflicted is brought up here too (`conflicts_found`).

use super::*;
use crate::conflict::Sides;
use crate::git::ConflictKind;

/// A conflicted file read for the AI model: its text and its versions, as
/// editors hold text (LF line ends, no byte order mark).
struct Asked {
    path: PathBuf,
    rel: String,
    text: String,
    sides: Option<Sides>,
}

/// A file's text on disk as an editor would hold it.
fn editor_text(disk: &str) -> String {
    crate::encoding::to_lf(disk.strip_prefix(BOM).unwrap_or(disk).to_string())
}

const BOM: char = '\u{feff}';

impl Workspace {
    /// Resolve Conflicts…: the first file with conflicts left, in the Merge view.
    pub(super) fn resolve_conflicts(&mut self, _: &ResolveConflicts, window: &mut Window, cx: &mut Context<Self>) {
        let status = self.git_status(cx);
        if let Some(file) = status.next_conflict(None) {
            self.show_merge(file.path.clone(), window, cx);
        } else if status.conflicted().next().is_some() {
            // Resolved by hand, all of them: only to be marked.
            self.show_commit(&ShowCommit, window, cx);
        } else {
            self.toast(ToastKind::Info, "No merge conflicts", None, cx);
        }
    }

    /// An operation stopped on conflicts: the Commit view lists them, with a
    /// button to start on them where the news is.
    pub(super) fn conflicts_found(&mut self, message: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.conflicts_told = true;
        if !self.view_shown(SidebarMode::Commit) {
            self.set_view_shown(SidebarMode::Commit, true);
            self.save_state(cx);
        }
        self.toast_with_button(ToastKind::Info, message, None, Some(ToastButton::ResolveConflicts), cx);
    }

    /// The next file after `rel` that still has conflicts, for the Merge
    /// view once `rel` is done.
    pub(super) fn conflict_after(&self, rel: &str, cx: &App) -> Option<PathBuf> {
        self.git_status(cx).next_conflict(Some(rel)).filter(|f| f.rel != rel).map(|f| f.path.clone())
    }

    /// The conflicted file before or after `rel` in the list, whatever is left in it.
    pub(super) fn conflict_beside(&self, rel: &str, forward: bool, cx: &App) -> Option<PathBuf> {
        let status = self.git_status(cx);
        let files: Vec<&FileStatus> = status.conflicted().collect();
        let at = files.iter().position(|f| f.rel == rel)?;
        let next = if forward { (at + 1) % files.len() } else { (at + files.len() - 1) % files.len() };
        (next != at).then(|| files[next].path.clone())
    }

    /// Where `rel` is among the conflicted files: (1-based place, how many).
    pub(super) fn conflict_place(&self, rel: &str, cx: &App) -> (usize, usize) {
        let status = self.git_status(cx);
        let at = status.conflicted().position(|f| f.rel == rel).unwrap_or(0);
        (at + 1, status.conflicted().count().max(1))
    }

    /// Asks which version of a file to keep where there's nothing to merge:
    /// it isn't text, or one side deleted it.
    pub(super) fn choose_version(&mut self, rel: String, kind: ConflictKind, window: &mut Window, cx: &mut Context<Self>) {
        self.close_merge_window(cx);
        window.activate_window();
        let name = rel.rsplit('/').next().unwrap_or(&rel);
        // (its text, the button that keeps yours, the one that takes theirs)
        let (message, detail, yours, theirs) = match kind {
            ConflictKind::DeletedByYou => (format!("You deleted {name}, they changed it"), "Keep their changed file, or delete it as you did?", "Delete It", "Keep the File"),
            ConflictKind::DeletedByThem => (format!("They deleted {name}, you changed it"), "Keep your changed file, or delete it as they did?", "Keep the File", "Delete It"),
            ConflictKind::Unmerged => (format!("Both sides changed {name}"), "Git didn't merge the two. Which version stays?", "Keep Yours", "Keep Theirs"),
            _ => (format!("Both sides changed {name}"), "It isn't text, so the two can't be merged. Which version stays?", "Keep Yours", "Keep Theirs"),
        };
        let answer = window.prompt(PromptLevel::Info, &message, Some(&format!("{rel}\n\n{detail}")), &[yours, theirs, "Cancel"], cx);
        cx.spawn_in(window, async move |this, cx| {
            let yours = match answer.await {
                Ok(0) => true,
                Ok(1) => false,
                _ => return,
            };
            this.update_in(cx, |ws, window, cx| {
                // On to the next one, as Apply does.
                let next = ws.conflict_after(&rel, cx);
                ws.run_git(GitOp::AcceptSide { rels: vec![rel], yours }, window, cx);
                if let Some(next) = next {
                    ws.show_merge(next, window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Resolve with AI in the Commit view: asks the model about the
    /// conflicts in every file, and puts its answers in the files. They stay
    /// conflicted for Git until the user has looked and marks them resolved.
    /// Pressed again while it works, it stops.
    pub(super) fn resolve_all_with_ai(&mut self, cx: &mut Context<Self>) {
        if self.ai_conflicts.is_some() {
            self.ai_conflicts_ended(cx);
            return;
        }
        let choice = match Settings::get(cx).ai.clone().unwrap_or_default().choice() {
            Ok(choice) => choice,
            Err(why) => {
                self.toast(ToastKind::Info, "Choose an AI model to resolve conflicts", Some(why), cx);
                cx.defer(|cx| crate::preferences::open(Some(crate::preferences::Page::Ai), cx));
                return;
            }
        };
        let Some(repo) = self.repo(cx) else { return };
        let status = self.git_status(cx);
        let files: Vec<(PathBuf, String)> = status
            .conflicted()
            .filter(|f| status.conflicts.get(&f.rel).is_some_and(|c| c.kind == ConflictKind::Text && c.left > 0))
            .map(|f| (f.path.clone(), f.rel.clone()))
            .collect();
        if files.is_empty() {
            return;
        }
        // An open tab's text is what's resolved, not the file under it. One
        // restored with unsaved text has to be read for it first.
        let mut open: HashMap<PathBuf, String> = HashMap::new();
        for (path, _) in &files {
            let Some(editor) = self.tab_for(path, cx) else { continue };
            if editor.read(cx).doc.read(cx).is_dirty() {
                self.load_tab_now(&editor, cx);
            }
            if editor.read(cx).is_loaded() {
                open.insert(path.clone(), editor.read(cx).doc.read(cx).rope().to_string());
            }
        }
        let read = cx.background_executor().spawn(async move {
            // What's kept from the model everywhere else stays here too.
            let (kept, files): (Vec<_>, Vec<_>) =
                files.into_iter().partition(|(path, _)| crate::lsp::copilot::holds_secrets(path) || crate::ai::ignore::excluded(path));
            let kept: Vec<String> = kept.into_iter().map(|(_, rel)| rel).collect();
            let rels: Vec<String> = files.iter().map(|(_, rel)| rel.clone()).collect();
            let sides = git::conflict_sides(&repo, &rels);
            let asked: Vec<Asked> = files
                .into_iter()
                .zip(sides)
                .filter_map(|((path, rel), sides)| {
                    let text = open.get(&path).cloned().or_else(|| Some(editor_text(&crate::fs::read_to_string(&path).ok()?)))?;
                    let sides = sides.map(|s| Sides { base: editor_text(&s.base), ours: editor_text(&s.ours), theirs: editor_text(&s.theirs) });
                    Some(Asked { path, rel, text, sides })
                })
                .collect();
            (asked, kept)
        });
        self.git_panel.update(cx, |p, cx| p.set_resolving(true, cx));
        self.ai_conflicts = Some(cx.spawn(async move |ws, cx| {
            let (mut resolved, mut left, mut files, mut failure) = (0, 0, 0, None);
            let (asked, kept) = read.await;
            let nothing_asked = asked.is_empty();
            for Asked { path, rel, text, sides } in asked {
                let language = Language::from_path(&path).name().to_string();
                let conflicts = crate::conflict::parse_with(&text, &rel, sides.as_ref());
                let answer = crate::ai::conflicts::resolve(choice.clone(), rel, language, text.clone(), conflicts).await;
                failure = failure.or(answer.failure);
                left += answer.left;
                if answer.resolved == 0 {
                    continue;
                }
                let Ok(written) = ws.update(cx, |ws, cx| ws.put_resolved(path, text, answer.text, cx)) else { return };
                match written.await {
                    Ok(()) => (resolved, files) = (resolved + answer.resolved, files + 1),
                    Err(why) => failure = failure.or(Some(why)),
                }
            }
            ws.update(cx, |ws, cx| {
                let s = |n: usize| if n == 1 { "" } else { "s" };
                let mut failed = failure.map(|why| format!(" {why}")).unwrap_or_default();
                if !kept.is_empty() {
                    failed.push_str(&format!(" Not sent, as it may hold secrets or an ignore file names it: {}.", kept.join(", ")));
                }
                if nothing_asked && !kept.is_empty() {
                    ws.toast(ToastKind::Info, "Nothing was sent to the AI", Some(failed.trim().to_string()), cx);
                } else if resolved == 0 {
                    ws.toast(ToastKind::Error, "The AI resolved no conflicts", Some(failed.trim().to_string()).filter(|f| !f.is_empty()), cx);
                } else {
                    let rest = if left > 0 { format!("; {left} left") } else { String::new() };
                    let detail = format!("Click a file to check the result, then mark it resolved.{failed}");
                    ws.toast(ToastKind::Success, format!("The AI resolved {resolved} conflict{} in {files} file{}{rest}", s(resolved), s(files)), Some(detail), cx);
                }
                ws.ai_conflicts_ended(cx);
            })
            .ok();
        }));
    }

    pub(super) fn ai_conflicts_ended(&mut self, cx: &mut Context<Self>) {
        self.ai_conflicts = None;
        self.git_panel.update(cx, |p, cx| p.set_resolving(false, cx));
    }

    /// Puts a conflicted file's resolved text in it: in its tab as one
    /// undoable edit, saved, else on disk (Local History keeps what was
    /// there). Both texts as an editor holds them; the file keeps its line
    /// ends and byte order mark. Not if it changed from `before` meanwhile.
    fn put_resolved(&mut self, path: PathBuf, before: String, text: String, cx: &mut Context<Self>) -> Task<Result<(), String>> {
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let changed = format!("{name} changed while the AI worked, so its answers weren't used.");
        if let Some(editor) = self.tab_for(&path, cx).filter(|e| e.read(cx).is_loaded()) {
            if *editor.read(cx).doc.read(cx).rope() != before.as_str() {
                return Task::ready(Err(changed));
            }
            let saving = editor.update(cx, |e, cx| {
                e.replace_text(&text, cx);
                e.save_in_background(cx)
            });
            return cx.spawn(async move |_, _| saving.await.map_err(|e| format!("Couldn't save {name}: {e}.")));
        }
        let written = path.clone();
        let write = cx.background_executor().spawn(async move {
            let Some(disk) = crate::fs::read_to_string(&path).ok().filter(|disk| editor_text(disk) == before) else { return Err(changed) };
            // Not `record_disk`: the file can be on a remote host.
            crate::local_history::record(&path, &disk, crate::local_history::Kind::BeforeRollback);
            let text = if disk.contains("\r\n") { text.replace('\n', "\r\n") } else { text };
            let bom = if disk.starts_with(BOM) { BOM.to_string() } else { String::new() };
            crate::fs::write(&path, bom + &text).map_err(|e| format!("Couldn't write {name}: {e}."))
        });
        cx.spawn(async move |ws, cx| {
            write.await?;
            ws.update(cx, |ws, cx| ws.files_written([written], cx)).ok();
            Ok(())
        })
    }
}
