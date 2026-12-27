//! The review of one pull request: its threads and the comments being
//! written. One entity per pull request shown, shared by its diffs
//! (`DiffView::set_review`), which draw the threads under their lines, and
//! the sidebar, which has the `ReviewBar` that sends the review.
//!
//! Nothing typed is lost to a failure: what's in an open field is kept here
//! (`typed`) until it's saved, sent or thrown away, whatever happens to the
//! diff showing it, and a review's comments until GitHub has taken them.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use gpui::{Context, Entity, EventEmitter, Focusable, FontWeight, IntoElement, Render, SharedString, Subscription, Task, Window, div, prelude::*, px};

use crate::{
    editor::{Editor, Submit},
    github::{
        Client, PullRef, Side,
        review::{self, NewComment, Thread, Verdict},
    },
    theme::Theme,
    ui::{focus_ring, text_button, tooltip_view},
};

pub enum PullReviewEvent {
    /// Something worth a toast: an action failed (`error`) or was done.
    Message { text: String, error: bool },
    /// A review was sent: the pull request's state on GitHub changed.
    Submitted,
}

/// A comment written and not sent yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Draft {
    pub id: u64,
    pub comment: NewComment,
    /// The commented line's text, to find it again in a newer commit.
    pub line_text: String,
    /// The commit `comment.line` counts in.
    pub head_sha: String,
}

/// What a field open in a diff writes.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Field {
    /// A comment on a line, with its text and the commit it's in, which may
    /// not be the pull request's last one by the time it's saved.
    New { path: String, side: Side, line: u32, line_text: String, head_sha: String },
    /// A draft's new text.
    Edit(u64),
    /// An answer to a thread.
    Reply(String),
}

pub struct PullReview {
    pull: Arc<PullRef>,
    client: Client,
    /// Who's signed in, once the threads were read.
    viewer: Option<String>,
    /// The pull request's last commit when the threads were read.
    remote_head: Option<String>,
    threads: Vec<Thread>,
    drafts: Vec<Draft>,
    next_draft: u64,
    typed: HashMap<Field, String>,
    /// Threads being answered or resolved.
    busy: HashSet<String>,
    loading: Option<Task<()>>,
    /// Why the threads couldn't be read.
    error: Option<String>,
    submitting: bool,
}

impl EventEmitter<PullReviewEvent> for PullReview {}

impl PullReview {
    /// Loads the pull request's threads in the background.
    pub fn new(pull: Arc<PullRef>, client: Client, cx: &mut Context<Self>) -> Self {
        let mut review = PullReview {
            pull,
            client,
            viewer: None,
            remote_head: None,
            threads: Vec::new(),
            drafts: Vec::new(),
            next_draft: 1,
            typed: HashMap::new(),
            busy: HashSet::new(),
            loading: None,
            error: None,
            submitting: false,
        };
        review.load(cx);
        review
    }

    pub fn pull(&self) -> &Arc<PullRef> {
        &self.pull
    }

    /// The pull request got new commits (or was refreshed): threads load
    /// again, unsent comments stay.
    pub fn set_pull(&mut self, pull: Arc<PullRef>, cx: &mut Context<Self>) {
        self.pull = pull;
        self.load(cx);
    }

    /// Reads the threads again; a newer read replaces (drops) an older one.
    pub fn load(&mut self, cx: &mut Context<Self>) {
        let (client, pull) = (self.client.clone(), self.pull.clone());
        self.error = None;
        self.loading = Some(cx.spawn(async move |this, cx| {
            let read = cx.background_executor().spawn(async move { review::threads(&client, &pull) }).await;
            this.update(cx, |this, cx| {
                this.loading = None;
                match read {
                    Ok(read) => {
                        this.viewer = Some(read.viewer).filter(|v| !v.is_empty());
                        this.remote_head = Some(read.head_sha).filter(|h| !h.is_empty());
                        this.threads = read.threads;
                    }
                    Err(err) => this.error = Some(err.to_string()),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// A file's threads.
    pub fn threads(&self, rel: &str) -> impl Iterator<Item = &Thread> {
        self.threads.iter().filter(move |t| t.path == rel)
    }

    /// A file's unsent comments.
    pub fn drafts(&self, rel: &str) -> impl Iterator<Item = &Draft> {
        self.drafts.iter().filter(move |d| d.comment.path == rel)
    }

    /// Whether a draft's line is one of the commit shown (else it was
    /// written for an earlier one, and its line wasn't found again).
    pub fn is_placed(&self, draft: &Draft) -> bool {
        draft.head_sha == self.pull.head_sha
    }

    /// Unresolved threads and unsent comments on a file, for its row in a list.
    pub fn counts(&self, rel: &str) -> (usize, usize) {
        (self.threads(rel).filter(|t| !t.resolved).count(), self.drafts(rel).count())
    }

    /// Whether comments are written and not sent, so closing it should ask.
    pub fn has_unsent(&self) -> bool {
        !self.drafts.is_empty() || self.is_typing()
    }

    /// Whether an open field has text nobody saved.
    fn is_typing(&self) -> bool {
        self.typed.iter().any(|(field, text)| match field {
            Field::Edit(id) => self.drafts.iter().any(|d| d.id == *id && d.comment.body != text.trim()),
            _ => !text.trim().is_empty(),
        })
    }

    pub fn is_busy(&self, thread: &str) -> bool {
        self.busy.contains(thread)
    }

    pub fn is_submitting(&self) -> bool {
        self.submitting
    }

    /// Whether a field has text of its own.
    pub fn is_typed(&self, field: &Field) -> bool {
        self.typed.get(field).is_some_and(|text| !text.trim().is_empty())
    }

    /// The fields with text that isn't saved yet, on a file.
    pub fn typed_fields(&self, rel: &str) -> Vec<Field> {
        let on_file = |field: &Field| match field {
            Field::New { path, .. } => path == rel,
            Field::Edit(id) => self.drafts(rel).any(|d| d.id == *id),
            Field::Reply(thread) => self.threads(rel).any(|t| t.id == *thread),
        };
        self.typed.keys().filter(|f| on_file(f)).cloned().collect()
    }

    /// What a field starts with: what was typed in it before, else the
    /// draft it edits.
    pub fn field_text(&self, field: &Field) -> String {
        let draft = || match field {
            Field::Edit(id) => self.drafts.iter().find(|d| d.id == *id).map(|d| d.comment.body.clone()),
            _ => None,
        };
        self.typed.get(field).cloned().or_else(draft).unwrap_or_default()
    }

    /// Notes a field's text as it's typed (None: the field was dropped).
    /// Notifies only when that changes whether something is unsaved, not on
    /// every key.
    pub fn set_typed(&mut self, field: &Field, text: Option<String>, cx: &mut Context<Self>) {
        let before = self.is_typing();
        match text {
            Some(text) => self.typed.insert(field.clone(), text),
            None => self.typed.remove(field),
        };
        if self.is_typing() != before {
            cx.notify();
        }
    }

    /// Keeps a comment for the review. `line_text`: the line it's about, in
    /// the commit `head_sha`.
    pub fn add_draft(&mut self, comment: NewComment, line_text: String, head_sha: String, cx: &mut Context<Self>) {
        self.drafts.push(Draft { id: self.next_draft, comment, line_text, head_sha });
        self.next_draft += 1;
        cx.notify();
    }

    /// Not while a review is being sent: it holds the text as it was.
    pub fn edit_draft(&mut self, id: u64, body: String, cx: &mut Context<Self>) -> bool {
        let Some(draft) = self.drafts.iter_mut().find(|d| d.id == id).filter(|_| !self.submitting) else { return false };
        draft.comment.body = body;
        cx.notify();
        true
    }

    pub fn delete_draft(&mut self, id: u64, cx: &mut Context<Self>) {
        if !self.submitting {
            self.drafts.retain(|d| d.id != id);
            self.typed.remove(&Field::Edit(id));
            cx.notify();
        }
    }

    /// Moves a file's drafts from an earlier commit to the one shown, given
    /// its two sides' lines: where the line's text still is, if that's clear.
    pub fn place_drafts(&mut self, rel: &str, old: &[&str], new: &[&str], cx: &mut Context<Self>) {
        let head = self.pull.head_sha.clone();
        let mut moved = false;
        for draft in self.drafts.iter_mut().filter(|d| d.comment.path == rel && d.head_sha != head) {
            let lines = if draft.comment.side == Side::Left { old } else { new };
            if let Some(line) = find_line(lines, &draft.line_text, draft.comment.line) {
                let by = i64::from(line) - i64::from(draft.comment.line);
                draft.comment.start_line = draft.comment.start_line.and_then(|s| u32::try_from(i64::from(s) + by).ok()).filter(|s| *s > 0);
                draft.comment.line = line;
                draft.head_sha = head.clone();
                moved = true;
            }
        }
        if moved {
            cx.notify();
        }
    }

    /// Answers a thread; true once GitHub took it. The field's text stays in
    /// `typed` until then.
    pub fn reply(&mut self, thread_id: &str, body: String, cx: &mut Context<Self>) -> Task<bool> {
        let Some(thread) = self.threads.iter().find(|t| t.id == thread_id).cloned() else { return Task::ready(false) };
        let (client, pull) = (self.client.clone(), self.pull.clone());
        let id = thread_id.to_string();
        self.write(id.clone(), "Couldn't send the reply", move || review::reply(&client, &pull, &thread, &body), Some(Field::Reply(id)), cx)
    }

    /// Resolves a thread, or opens it again.
    pub fn set_resolved(&mut self, thread_id: &str, resolved: bool, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let id = thread_id.to_string();
        let what = if resolved { "Couldn't resolve the thread" } else { "Couldn't reopen the thread" };
        self.write(id.clone(), what, move || review::set_resolved(&client, &id, resolved), None, cx).detach();
    }

    /// One write at a time to a thread, then the threads are read again.
    /// `field` is the one whose text it sent.
    fn write(
        &mut self,
        thread: String,
        what: &'static str,
        write: impl FnOnce() -> Result<(), crate::github::Error> + Send + 'static,
        field: Option<Field>,
        cx: &mut Context<Self>,
    ) -> Task<bool> {
        if !self.busy.insert(thread.clone()) {
            return Task::ready(false);
        }
        cx.notify();
        let result = cx.background_executor().spawn(async move { write() });
        cx.spawn(async move |this, cx| {
            let result = result.await;
            this.update(cx, |this, cx| {
                this.busy.remove(&thread);
                let done = result.is_ok();
                match result {
                    Ok(()) => {
                        if let Some(field) = field {
                            this.typed.remove(&field);
                        }
                        this.load(cx);
                    }
                    Err(err) => cx.emit(PullReviewEvent::Message { text: format!("{what}: {err}"), error: true }),
                }
                cx.notify();
                done
            })
            .unwrap_or(false)
        })
    }

    /// Why a review with this verdict can't be sent now.
    pub fn refusal(&self, verdict: Verdict, summary: &str) -> Option<String> {
        let own = self.viewer.as_deref().is_some_and(|v| v.eq_ignore_ascii_case(&self.pull.author));
        let empty = summary.trim().is_empty() && self.drafts.is_empty();
        let elsewhere: Vec<&str> = self.drafts.iter().filter(|d| !self.is_placed(d)).map(|d| d.comment.path.as_str()).collect();
        if self.submitting {
            Some("The review is being sent".into())
        } else if own && verdict != Verdict::Comment {
            Some(format!("It's your own pull request: GitHub doesn't let you {}", if verdict == Verdict::Approve { "approve it" } else { "request changes on it" }))
        } else if self.is_typing() {
            Some("Save or cancel the comment you're writing first".into())
        } else if let Some(path) = elsewhere.first() {
            Some(format!("The pull request changed since you commented on {path}: open its diff to check the comment's line"))
        } else if verdict != Verdict::Approve && empty {
            Some("Write a summary or a comment first".into())
        } else {
            None
        }
    }

    /// Sends the review with the unsent comments; true once GitHub took it.
    pub fn submit(&mut self, verdict: Verdict, summary: String, cx: &mut Context<Self>) -> Task<bool> {
        if let Some(why) = self.refusal(verdict, &summary) {
            cx.emit(PullReviewEvent::Message { text: why, error: true });
            return Task::ready(false);
        }
        self.submitting = true;
        cx.notify();
        let (client, pull) = (self.client.clone(), self.pull.clone());
        let sent: HashSet<u64> = self.drafts.iter().map(|d| d.id).collect();
        let comments: Vec<NewComment> = self.drafts.iter().map(|d| d.comment.clone()).collect();
        let result = cx.background_executor().spawn(async move { review::submit(&client, &pull, verdict, &summary, &comments) });
        cx.spawn(async move |this, cx| {
            let result = result.await;
            this.update(cx, |this, cx| {
                this.submitting = false;
                let done = result.is_ok();
                match result {
                    Ok(()) => {
                        // Comments added meanwhile stay.
                        this.drafts.retain(|d| !sent.contains(&d.id));
                        this.typed.retain(|f, _| !matches!(f, Field::Edit(id) if sent.contains(id)));
                        this.load(cx);
                        let text = match verdict {
                            Verdict::Comment => "Review sent",
                            Verdict::Approve => "Pull request approved",
                            Verdict::RequestChanges => "Changes requested",
                        };
                        cx.emit(PullReviewEvent::Message { text: text.into(), error: false });
                        cx.emit(PullReviewEvent::Submitted);
                    }
                    Err(err) => {
                        cx.emit(PullReviewEvent::Message { text: format!("Couldn't send the review, your comments are kept: {err}"), error: true })
                    }
                }
                cx.notify();
                done
            })
            .unwrap_or(false)
        })
    }
}

/// Where a line (from 1) of an earlier version is now: the same place if its
/// text is, else the only line with that text.
fn find_line(lines: &[&str], text: &str, line: u32) -> Option<u32> {
    if lines.get(line as usize - 1).is_some_and(|l| *l == text) {
        return Some(line);
    }
    let mut same = lines.iter().enumerate().filter(|(_, l)| **l == text && !text.trim().is_empty());
    let found = same.next()?.0;
    same.next().is_none().then_some(found as u32 + 1)
}

/// The review's summary field and its Comment / Approve / Request Changes
/// buttons, as wide as what it's in, at the foot of the pull request's view.
pub struct ReviewBar {
    review: Entity<PullReview>,
    summary: Entity<Editor>,
    _changed: [Subscription; 2],
}

impl ReviewBar {
    pub fn new(review: Entity<PullReview>, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let summary = cx.new(|cx| Editor::multi_line("Review summary", cx));
        let changed = [cx.observe(&review, |_, _, cx| cx.notify()), cx.observe(&summary, |_, _, cx| cx.notify())];
        ReviewBar { review, summary, _changed: changed }
    }

    fn send(&mut self, verdict: Verdict, cx: &mut Context<Self>) {
        let text = self.summary.read(cx).text(cx);
        let sent = self.review.update(cx, |r, cx| r.submit(verdict, text.clone(), cx));
        cx.spawn(async move |this, cx| {
            if sent.await {
                // Unless something else was typed meanwhile.
                this.update(cx, |this, cx| {
                    this.summary.update(cx, |s, cx| {
                        if s.text(cx) == text {
                            s.set_text("", cx);
                        }
                    })
                })
                .ok();
            }
        })
        .detach();
    }

    fn on_submit(&mut self, _: &Submit, _: &mut Window, cx: &mut Context<Self>) {
        self.send(Verdict::Comment, cx);
    }
}

impl Render for ReviewBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let focused = self.summary.read(cx).focus_handle(cx).is_focused(window);
        let text = self.summary.read(cx).text(cx);
        let review = self.review.read(cx);
        let unsent = review.drafts.len();
        let behind = review.remote_head.as_ref().is_some_and(|head| *head != review.pull.head_sha);
        let status: Option<(String, gpui::Rgba)> = if review.submitting {
            Some(("Sending the review…".into(), theme.text_muted))
        } else if let Some(err) = &review.error {
            Some((format!("Couldn't read the review's threads: {err}"), theme.error))
        } else if behind {
            Some(("There are new commits: refresh to see them".into(), theme.warning))
        } else {
            (unsent > 0).then(|| (format!("{unsent} unsent comment{}", if unsent == 1 { "" } else { "s" }), theme.text_muted))
        };
        let failed = review.error.is_some() && review.loading.is_none();
        let verdicts = [
            ("review-comment", "Comment", Verdict::Comment),
            ("review-approve", "Approve", Verdict::Approve),
            ("review-request", "Request Changes", Verdict::RequestChanges),
        ]
        .map(|(id, label, verdict)| (id, label, verdict, review.refusal(verdict, &text)));
        div()
            .flex()
            .flex_col()
            .gap_2()
            .p_2()
            .border_t_1()
            .border_color(theme.border_subtle)
            .on_action(cx.listener(Self::on_submit))
            .when_some(status, |el, (status, color)| {
                el.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_size(px(12.))
                        .font_weight(FontWeight::MEDIUM)
                        .child(div().flex_1().min_w_0().whitespace_normal().text_color(color).child(SharedString::from(status)))
                        .when(failed, |el| {
                            el.child(
                                crate::ui::row_pill("review-retry", "Try Again", false, cx)
                                    .on_click(cx.listener(|this, _, _, cx| this.review.update(cx, |r, cx| r.load(cx)))),
                            )
                        }),
                )
            })
            .child(focus_ring(
                div().relative().h(px(64.)).px_2p5().py_1p5().rounded(px(10.)).bg(theme.background).overflow_hidden().child(self.summary.clone()),
                "review-summary",
                focused,
                &theme,
            ))
            .child(div().flex().flex_wrap().gap_1p5().children(verdicts.map(|(id, label, verdict, refusal)| {
                let button = text_button(id, label, verdict == Verdict::Approve, cx);
                match refusal {
                    Some(why) => button.opacity(0.45).cursor_default().tooltip(move |_, cx| tooltip_view(why.clone(), cx)).into_any_element(),
                    None => button.on_click(cx.listener(move |this, _, _, cx| this.send(verdict, cx))).into_any_element(),
                }
            })))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};

    use gpui::TestAppContext;
    use serde_json::json;

    use super::*;
    use crate::github::{
        fake::Server,
        review::tests::{page, pull, thread_json},
    };

    #[test]
    fn lines_are_found_again() {
        let lines = ["a", "", "b", "", "c", "c"];
        assert_eq!(find_line(&lines, "b", 3), Some(3));
        assert_eq!(find_line(&lines, "b", 1), Some(3));
        assert_eq!(find_line(&lines, "c", 1), None);
        assert_eq!(find_line(&lines, "", 1), None);
        assert_eq!(find_line(&lines, "z", 90), None);
    }

    fn comment(body: &str) -> NewComment {
        NewComment { path: "a.rs".into(), side: Side::Right, line: 3, start_line: None, body: body.into() }
    }

    #[gpui::test]
    async fn a_failed_review_keeps_its_comments(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let refuse = Arc::new(AtomicBool::new(true));
        let answer = refuse.clone();
        let server = Server::new(move |r| match r.path.as_str() {
            "/graphql" => (200, page(vec![thread_json("T1", "a.rs", json!(3), false)], None)),
            _ if answer.load(Ordering::SeqCst) => (422, json!({ "message": "Line is wrong" })),
            _ => (200, json!({})),
        });
        let review = cx.new(|cx| PullReview::new(Arc::new(pull()), server.client(), cx));
        let said = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let hear = said.clone();
        let _heard = cx.update(|cx| {
            cx.subscribe(&review, move |_, event: &PullReviewEvent, _| {
                hear.borrow_mut().push(match event {
                    PullReviewEvent::Message { text, error } => format!("{error} {text}"),
                    PullReviewEvent::Submitted => "submitted".into(),
                })
            })
        });
        cx.run_until_parked();
        review.update(cx, |r, cx| {
            assert!(r.refusal(Verdict::Comment, " ").is_some());
            assert!(r.refusal(Verdict::Approve, "").is_none());
            r.add_draft(comment("one"), "x".into(), "head".into(), cx);
        });
        let (first, second) = review.update(cx, |r, cx| {
            let first = r.submit(Verdict::Comment, String::new(), cx);
            // Pressed again before GitHub answered.
            (first, r.submit(Verdict::Comment, String::new(), cx))
        });
        assert_eq!((first.await, second.await), (false, false));
        assert_eq!(review.read_with(cx, |r, _| (r.has_unsent(), r.is_submitting(), r.counts("a.rs"))), (true, false, (1, 1)));
        refuse.store(false, Ordering::SeqCst);
        assert!(review.update(cx, |r, cx| r.submit(Verdict::Comment, String::new(), cx)).await);
        assert!(!review.read_with(cx, |r, _| r.has_unsent()));
        cx.run_until_parked();
        assert_eq!(server.requests().iter().filter(|r| r.path.ends_with("/reviews")).count(), 2);
        let said = said.borrow();
        assert!(said.iter().any(|s| s.starts_with("true") && s.contains("Line is wrong")), "{said:?}");
        assert_eq!(said.last().map(String::as_str), Some("submitted"));
    }

    #[gpui::test]
    fn your_own_pull_request_takes_only_comments(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let server = Server::new(|_| (200, page(Vec::new(), None)));
        let own = PullRef { author: "Me".into(), ..pull() };
        let review = cx.new(|cx| PullReview::new(Arc::new(own), server.client(), cx));
        cx.run_until_parked();
        review.read_with(cx, |r, _| {
            assert!(r.refusal(Verdict::Approve, "").unwrap().contains("own"));
            assert!(r.refusal(Verdict::RequestChanges, "x").unwrap().contains("own"));
            assert!(r.refusal(Verdict::Comment, "x").is_none());
        });
    }
}
