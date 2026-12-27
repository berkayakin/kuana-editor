//! A pull request's review in its files' diffs: threads and unsent comments
//! under their lines, the fields that write them, and a strip above the diff
//! for those whose line isn't shown (`crate::pull_review` holds them all).

use std::{collections::HashSet, sync::Arc};

use gpui::{
    AnyElement, App, Context, Div, Entity, Focusable, FontWeight, ScrollHandle, SharedString, Subscription, Window, div, prelude::*, px,
};

use super::{DiffSource, DiffView, Loaded};
use crate::{
    assets::Icon,
    editor::{Cancel, Editor, Submit},
    git,
    github::{
        PullRef, Side,
        review::{Comment, NewComment, Thread},
    },
    pull_review::{Draft, Field, PullReview},
    theme::Theme,
    ui::{focus_ring, icon_el, row_pill, text_button, tooltip_view},
};

/// How far from a change GitHub takes comments: its diffs' context lines.
const CONTEXT: usize = 3;
/// Comments are read, not code: no wider than this.
const CARD_WIDTH: f32 = 760.;
const FIELD_HEIGHT: f32 = 84.;
/// The strip above the diff scrolls past this.
const STRIP_HEIGHT: f32 = 260.;

/// A comment being written in this view.
struct OpenField {
    field: Field,
    editor: Entity<Editor>,
    /// Its reply is on the way.
    sending: bool,
    /// Keeps its text in the review as it's typed.
    _typed: Subscription,
}

/// What a diff holds about its pull request's review.
#[derive(Default)]
pub(super) struct Comments {
    review: Option<(Entity<PullReview>, Subscription)>,
    fields: Vec<OpenField>,
    /// Threads opened though they're resolved, or closed though they aren't.
    toggled: HashSet<String>,
    /// Whether the strip of comments elsewhere is open.
    strip_open: bool,
    strip_scroll: ScrollHandle,
}

/// Whether a line (from 1) is near enough to a change to comment on.
fn commentable(doc: &git::DiffDocument, side: Side, line: u32) -> bool {
    let row = (line as usize).saturating_sub(1);
    let rows = |c: &git::DiffChange| if side == Side::Left { c.old_rows.clone() } else { c.new_rows.clone() };
    // The first change ending after it (with its context); they're in order.
    let ix = doc.changes.partition_point(|c| rows(c).end + CONTEXT <= row);
    line > 0 && doc.changes.get(ix).is_some_and(|c| rows(c).start.saturating_sub(CONTEXT) <= row)
}

impl Loaded {
    /// Whether a line has a row in the diff.
    fn shows(&self, side: Side, line: u32) -> bool {
        let text = if side == Side::Left { &self.base } else { &self.current };
        if self.expanded { !self.doc.changes.is_empty() && text.lines().nth(line as usize - 1).is_some() } else { commentable(&self.doc, side, line) }
    }

    /// The lines a row stands for, on each side.
    fn lines_of_row(&self, ix: usize, side_by_side: bool) -> (Option<u32>, Option<u32>) {
        let (old, new) = if side_by_side {
            self.doc.split.get(ix).map_or((None, None), |r| (r.left.as_ref().map(|s| s.no), r.right.as_ref().map(|s| s.no)))
        } else {
            self.doc.unified.get(ix).map_or((None, None), |l| (l.old_no, l.new_no))
        };
        (old.map(|n| n as u32), new.map(|n| n as u32))
    }
}

impl DiffView {
    /// The review a pull request's diff (`DiffSource::PullRequest`) belongs to.
    pub fn set_review(&mut self, review: Entity<PullReview>, cx: &mut Context<Self>) {
        let subscription = cx.observe(&review, |this, _, cx| this.review_changed(cx));
        self.comments.fields.clear();
        self.comments.review = Some((review, subscription));
        self.review_changed(cx);
    }

    pub(super) fn review(&self) -> Option<&Entity<PullReview>> {
        self.comments.review.as_ref().map(|(review, _)| review)
    }

    fn pull_file(&self) -> Option<(&Arc<PullRef>, &str)> {
        match &self.source {
            DiffSource::PullRequest { pull, file } => Some((pull, &file.rel)),
            _ => None,
        }
    }

    fn review_changed(&mut self, cx: &mut Context<Self>) {
        let Some(review) = self.review().cloned() else { return };
        let now = review.read(cx).pull().clone();
        // New commits: the diff follows, and places unsent comments once read.
        if let DiffSource::PullRequest { pull, .. } = &mut self.source
            && *pull != now
            && pull.repo == now.repo
            && pull.number == now.number
        {
            *pull = now;
            self.reload(cx);
        }
        // What was being written when another view of this file closed.
        let Some(rel) = self.pull_file().map(|(_, rel)| rel.to_string()) else { return };
        for field in review.read(cx).typed_fields(&rel) {
            self.add_field(field, cx);
        }
        self.comments_changed(cx);
    }

    /// Rows with comments may have another height now.
    fn comments_changed(&mut self, cx: &mut Context<Self>) {
        self.list.remeasure_items(0..self.list.item_count());
        cx.notify();
    }

    /// The diff was read: comments written for an earlier commit find their
    /// lines in this one.
    pub(super) fn place_drafts(&mut self, cx: &mut Context<Self>) {
        let (Some(review), Some(loaded), Some((pull, rel))) = (self.review().cloned(), self.loaded.clone(), self.pull_file()) else { return };
        if review.read(cx).pull().head_sha != pull.head_sha || loaded.head_sha.as_deref() != Some(pull.head_sha.as_str()) {
            return;
        }
        let rel = rel.to_string();
        let (old, new): (Vec<&str>, Vec<&str>) = (loaded.base.lines().collect(), loaded.current.lines().collect());
        review.update(cx, |r, cx| r.place_drafts(&rel, &old, &new, cx));
    }

    /// The view's field for `field`, made if it isn't open.
    fn add_field(&mut self, field: Field, cx: &mut Context<Self>) -> Option<Entity<Editor>> {
        if let Some(open) = self.comments.fields.iter().find(|f| f.field == field) {
            return Some(open.editor.clone());
        }
        let review = self.review()?.clone();
        let text = review.read(cx).field_text(&field);
        let placeholder = if matches!(field, Field::Reply(_)) { "Reply" } else { "Comment on this line" };
        let editor = cx.new(|cx| {
            let mut editor = Editor::multi_line(placeholder, cx);
            editor.set_text(&text, cx);
            editor
        });
        let typed = {
            let field = field.clone();
            cx.observe(&editor, move |_, editor, cx| {
                let text = editor.read(cx).text(cx);
                review.update(cx, |r, cx| {
                    if r.field_text(&field) != text {
                        r.set_typed(&field, Some(text), cx);
                    }
                });
            })
        };
        self.comments.fields.push(OpenField { field, editor: editor.clone(), sending: false, _typed: typed });
        Some(editor)
    }

    pub(super) fn open_field(&mut self, field: Field, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(editor) = self.add_field(field, cx) {
            window.focus(&editor.focus_handle(cx), cx);
            self.comments_changed(cx);
        }
    }

    /// Closes a field, its text dropped.
    fn close_field(&mut self, field: &Field, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ix) = self.comments.fields.iter().position(|f| f.field == *field) else { return };
        let open = self.comments.fields.remove(ix);
        if open.editor.focus_handle(cx).is_focused(window) {
            window.focus(&self.focus_handle, cx);
        }
        if let Some(review) = self.review().cloned() {
            review.update(cx, |r, cx| r.set_typed(field, None, cx));
        }
        self.comments_changed(cx);
    }

    /// Saves a comment for the review, or sends a reply.
    pub(super) fn save_field(&mut self, field: &Field, window: &mut Window, cx: &mut Context<Self>) {
        let Some(review) = self.review().cloned() else { return };
        let Some(open) = self.comments.fields.iter_mut().find(|f| f.field == *field && !f.sending) else { return };
        let body = open.editor.read(cx).text(cx).trim().to_string();
        if body.is_empty() {
            return;
        }
        match field {
            Field::New { path, side, line, line_text, head_sha } => {
                let comment = NewComment { path: path.clone(), side: *side, line: *line, start_line: None, body };
                review.update(cx, |r, cx| r.add_draft(comment, line_text.clone(), head_sha.clone(), cx));
                self.close_field(field, window, cx);
                self.place_drafts(cx);
            }
            Field::Edit(id) => {
                if review.update(cx, |r, cx| r.edit_draft(*id, body, cx)) {
                    self.close_field(field, window, cx);
                }
            }
            Field::Reply(thread) => {
                open.sending = true;
                let sent = review.update(cx, |r, cx| r.reply(thread, body, cx));
                let field = field.clone();
                cx.spawn_in(window, async move |this, cx| {
                    let sent = sent.await;
                    this.update_in(cx, |this, window, cx| {
                        if sent {
                            this.close_field(&field, window, cx);
                        } else if let Some(open) = this.comments.fields.iter_mut().find(|f| f.field == field) {
                            open.sending = false;
                            cx.notify();
                        }
                    })
                    .ok();
                })
                .detach();
                cx.notify();
            }
        }
    }

    /// The "+" over a line's number while the pointer is on its row
    /// (`group`), where GitHub takes a comment.
    pub(super) fn add_comment_button(&self, loaded: &Loaded, side: Side, line: Option<usize>, group: &SharedString, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.review()?;
        let line = line? as u32;
        let (pull, rel) = self.pull_file()?;
        // Only on the commit that was read: a newer one is on its way.
        if loaded.head_sha.as_deref() != Some(pull.head_sha.as_str()) || !commentable(&loaded.doc, side, line) {
            return None;
        }
        let (path, head_sha) = (rel.to_string(), pull.head_sha.clone());
        let theme = Theme::get(cx);
        let text = if side == Side::Left { loaded.base.clone() } else { loaded.current.clone() };
        Some(
            div()
                .debug_selector(move || format!("add-{side:?}-{line}"))
                .id(("add-comment", line as usize * 2 + usize::from(side == Side::Left)))
                .absolute()
                .left(px(5.))
                .top(px(1.))
                .size(px(18.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(5.))
                .bg(theme.accent)
                .cursor_pointer()
                .invisible()
                .group_hover(group.clone(), |s| s.visible())
                .tooltip(|_, cx| tooltip_view("Add a Comment", cx))
                .on_click(cx.listener(move |this, _, window, cx| {
                    let line_text = text.lines().nth(line as usize - 1).unwrap_or_default().to_string();
                    this.open_field(Field::New { path: path.clone(), side, line, line_text, head_sha: head_sha.clone() }, window, cx);
                }))
                .child(icon_el(Icon::Plus, px(14.), theme.background.into()))
                .into_any_element(),
        )
    }

    /// A row with what's said about its lines under it.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn with_comments(&self, row: AnyElement, loaded: &Loaded, ix: usize, side_by_side: bool, theme: &Theme, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let (Some(review), Some((_, rel))) = (self.review().cloned(), self.pull_file()) else { return row };
        let (old, new) = loaded.lines_of_row(ix, side_by_side);
        let here = |side: Side, line: u32| if side == Side::Left { old == Some(line) } else { new == Some(line) };
        let (threads, drafts) = {
            let r = review.read(cx);
            let threads: Vec<Thread> = r.threads(rel).filter(|t| t.line.is_some_and(|line| here(t.side, line))).cloned().collect();
            let drafts: Vec<Draft> = r.drafts(rel).filter(|d| r.is_placed(d) && here(d.comment.side, d.comment.line)).cloned().collect();
            (threads, drafts)
        };
        let fields: Vec<Field> = self
            .comments
            .fields
            .iter()
            .filter(|f| matches!(&f.field, Field::New { side, line, .. } if here(*side, *line)))
            .map(|f| f.field.clone())
            .collect();
        if threads.is_empty() && drafts.is_empty() && fields.is_empty() {
            return row;
        }
        let mut cards: Vec<AnyElement> = Vec::new();
        for thread in &threads {
            cards.push(self.render_thread(&review, thread, None, theme, window, cx));
        }
        for draft in &drafts {
            cards.push(self.render_draft(&review, draft, None, theme, window, cx));
        }
        for field in &fields {
            cards.extend(self.render_field(field, theme, window, cx).map(|field| card(theme).child(field).into_any_element()));
        }
        div()
            .w_full()
            .flex()
            .flex_col()
            .child(row)
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .px_3()
                    .py_2()
                    .bg(theme.panel)
                    .border_y_1()
                    .border_color(theme.border_subtle)
                    .children(cards),
            )
            .into_any_element()
    }

    /// The comments whose line the diff doesn't show: outdated threads, ones
    /// about unchanged code, drafts whose line is gone.
    pub(super) fn render_elsewhere(&self, theme: &Theme, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let review = self.review()?.clone();
        let (_, rel) = self.pull_file()?;
        let loaded = self.loaded.clone()?;
        let hidden = |side: Side, line: Option<u32>| !line.is_some_and(|line| loaded.shows(side, line));
        let (threads, drafts) = {
            let r = review.read(cx);
            let threads: Vec<Thread> = r.threads(rel).filter(|t| hidden(t.side, t.line)).cloned().collect();
            let drafts: Vec<Draft> = r.drafts(rel).filter(|d| !r.is_placed(d) || hidden(d.comment.side, Some(d.comment.line))).cloned().collect();
            (threads, drafts)
        };
        let fields: Vec<Field> = self
            .comments
            .fields
            .iter()
            .filter(|f| matches!(&f.field, Field::New { side, line, .. } if hidden(*side, Some(*line))))
            .map(|f| f.field.clone())
            .collect();
        let count = threads.len() + drafts.len() + fields.len();
        if count == 0 {
            return None;
        }
        // Unsent text must not hide.
        let open = self.comments.strip_open || !drafts.is_empty() || !fields.is_empty();
        let expandable = !loaded.expanded && !loaded.doc.changes.is_empty() && threads.iter().any(|t| t.line.is_some());
        let label = format!("{count} comment{} not on the lines shown", if count == 1 { "" } else { "s" });
        let header = div()
            .id("comments-elsewhere")
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .h(px(28.))
            .flex_shrink_0()
            .text_size(px(12.))
            .text_color(theme.text_muted)
            .cursor_pointer()
            .hover(|s| s.text_color(theme.text))
            .on_click(cx.listener(|this, _, _, cx| {
                this.comments.strip_open = !this.comments.strip_open;
                cx.notify();
            }))
            .child(icon_el(if open { Icon::ChevronDown } else { Icon::ChevronRight }, px(14.), theme.text_dim.into()))
            .child(crate::ui::one_line(div().flex_1().min_w_0()).child(label))
            .when(expandable, |el| {
                el.child(row_pill("comments-show-lines", "Show Every Line", false, cx).on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.expanded = true;
                    this.reload(cx);
                })))
            });
        let mut cards: Vec<AnyElement> = Vec::new();
        if open {
            for thread in &threads {
                let place = match thread.line {
                    Some(line) => format!("Line {line}"),
                    None if thread.outdated => "Outdated".into(),
                    None => "The file".into(),
                };
                cards.push(self.render_thread(&review, thread, Some(place), theme, window, cx));
            }
            for draft in &drafts {
                let place = format!("Was line {}: {}", draft.comment.line, draft.line_text.trim());
                cards.push(self.render_draft(&review, draft, Some(place), theme, window, cx));
            }
            for field in &fields {
                cards.extend(self.render_field(field, theme, window, cx).map(|field| card(theme).child(field).into_any_element()));
            }
        }
        Some(
            div()
                .flex()
                .flex_col()
                .flex_shrink_0()
                .bg(theme.panel)
                .border_b_1()
                .border_color(theme.border_subtle)
                .child(header)
                .when(open, |el| {
                    el.child(
                        div()
                            .relative()
                            .child(
                                div()
                                    .id("comments-elsewhere-list")
                                    .max_h(px(STRIP_HEIGHT))
                                    .overflow_y_scroll()
                                    .track_scroll(&self.comments.strip_scroll)
                                    .flex()
                                    .flex_col()
                                    .gap_1p5()
                                    .px_3()
                                    .pb_2()
                                    .children(cards),
                            )
                            .child(crate::ui::scrollbar("comments-elsewhere-scrollbar", &self.comments.strip_scroll, cx)),
                    )
                })
                .into_any_element(),
        )
    }

    /// `place`: where it is, for one that isn't under its line.
    fn render_thread(&self, review: &Entity<PullReview>, thread: &Thread, place: Option<String>, theme: &Theme, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let id = thread.id.clone();
        let open = thread.resolved == self.comments.toggled.contains(&id);
        let toggle = {
            let id = id.clone();
            cx.listener(move |this: &mut Self, _: &gpui::ClickEvent, _, cx| {
                if !this.comments.toggled.remove(&id) {
                    this.comments.toggled.insert(id.clone());
                }
                this.comments_changed(cx);
            })
        };
        let first = &thread.comments[0];
        let mut state: Vec<String> = place.into_iter().collect();
        if thread.resolved {
            state.push("Resolved".into());
        }
        if !open {
            state.push(format!("{}: {}", first.author, first.body.lines().next().unwrap_or_default()));
        }
        // Folded, or with something to say above the comments: a row that folds it.
        let head = (!open || !state.is_empty()).then(|| {
            div()
                .id(SharedString::from(format!("thread-{id}")))
                .flex()
                .items_center()
                .gap_1p5()
                .h(px(20.))
                .cursor_pointer()
                .text_color(theme.text_muted)
                .hover(|s| s.text_color(theme.text))
                .on_click(toggle)
                .child(icon_el(if open { Icon::ChevronDown } else { Icon::ChevronRight }, px(14.), theme.text_dim.into()))
                .when(thread.resolved, |el| el.child(icon_el(Icon::CircleCheck, px(14.), theme.git_added.into())))
                .child(crate::ui::one_line(div().flex_1().min_w_0()).child(state.join(" · ")))
        });
        if !open {
            return card(theme).children(head).into_any_element();
        }
        let busy = review.read(cx).is_busy(&id);
        let reply = Field::Reply(id.clone());
        let replying = self.comments.fields.iter().any(|f| f.field == reply);
        let actions = (!replying && (thread.can_reply || thread.can_resolve)).then(|| {
            div()
                .flex()
                .items_center()
                .gap_1p5()
                .when(busy, |el| el.child(div().text_size(px(12.)).text_color(theme.text_dim).child("Sending…")))
                .when(!busy && thread.can_reply, |el| {
                    el.child(
                        row_pill(SharedString::from(format!("reply-{id}")), "Reply", false, cx)
                            .on_click(cx.listener(move |this, _, window, cx| this.open_field(reply.clone(), window, cx))),
                    )
                })
                .when(!busy && thread.can_resolve, |el| {
                    let (review, id, resolved) = (review.clone(), id.clone(), thread.resolved);
                    el.child(
                        row_pill(SharedString::from(format!("resolve-{id}")), if resolved { "Reopen" } else { "Resolve" }, false, cx)
                            .on_click(move |_, _, cx| review.update(cx, |r, cx| r.set_resolved(&id, !resolved, cx))),
                    )
                })
        });
        card(theme)
            .children(head)
            .children(thread.comments.iter().enumerate().map(|(ix, comment)| render_comment(&id, ix, comment, theme, cx)))
            .when(thread.more > 0, |el| el.child(div().text_color(theme.text_dim).child(format!("{} more on GitHub", thread.more))))
            .children(actions)
            .children(self.render_field(&Field::Reply(thread.id.clone()), theme, window, cx))
            .into_any_element()
    }

    fn render_draft(&self, review: &Entity<PullReview>, draft: &Draft, place: Option<String>, theme: &Theme, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let id = draft.id;
        let card = card(theme).when_some(place, |el, place| el.child(crate::ui::one_line(div()).text_color(theme.warning).child(place)));
        if let Some(field) = self.render_field(&Field::Edit(id), theme, window, cx) {
            return card.child(field).into_any_element();
        }
        let sending = review.read(cx).is_submitting();
        card.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(div().font_weight(FontWeight::SEMIBOLD).child("You"))
                .child(div().px_1p5().rounded(px(4.)).bg(theme.accent_soft).text_size(px(11.)).text_color(theme.accent).child("Not sent"))
                .child(div().flex_1())
                .when(!sending, |el| {
                    let review = review.clone();
                    el.child(
                        row_pill(("draft-edit", id as usize), "Edit", false, cx)
                            .on_click(cx.listener(move |this, _, window, cx| this.open_field(Field::Edit(id), window, cx))),
                    )
                    .child(
                        row_pill(("draft-delete", id as usize), "Delete", true, cx)
                            .on_click(move |_, _, cx| review.update(cx, |r, cx| r.delete_draft(id, cx))),
                    )
                }),
        )
        .child(body(&draft.comment.body))
        .into_any_element()
    }

    /// An open field with its buttons.
    fn render_field(&self, field: &Field, theme: &Theme, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let ix = self.comments.fields.iter().position(|f| f.field == *field)?;
        let open = &self.comments.fields[ix];
        let editor = open.editor.clone();
        let focused = editor.focus_handle(cx).is_focused(window);
        let empty = editor.read(cx).text(cx).trim().is_empty();
        let label = match field {
            Field::New { .. } => "Add to Review",
            Field::Edit(_) => "Save",
            Field::Reply(_) if open.sending => "Sending…",
            Field::Reply(_) => "Reply",
        };
        let id = editor.entity_id();
        let (submit, escape, save, cancel) = (field.clone(), field.clone(), field.clone(), field.clone());
        Some(
            div()
                .flex()
                .flex_col()
                .gap_1p5()
                .on_action(cx.listener(move |this, _: &Submit, window, cx| this.save_field(&submit, window, cx)))
                .on_action(cx.listener(move |this, _: &Cancel, window, cx| {
                    // Escape drops an untouched field; text takes the button.
                    if !this.review().is_some_and(|r| r.read(cx).is_typed(&escape)) {
                        this.close_field(&escape, window, cx);
                    }
                }))
                .child(focus_ring(
                    div().h(px(FIELD_HEIGHT)).px_2p5().py_1p5().rounded(px(8.)).bg(theme.background).overflow_hidden().child(editor),
                    ("comment-field", id),
                    focused,
                    theme,
                ))
                .child(
                    div()
                        .flex()
                        .gap_1p5()
                        .child(
                            text_button(("comment-save", id), label, true, cx)
                                .when(empty || open.sending, |el| el.opacity(0.45))
                                .on_click(cx.listener(move |this, _, window, cx| this.save_field(&save, window, cx))),
                        )
                        .when(!open.sending, |el| {
                            el.child(
                                text_button(("comment-cancel", id), "Cancel", false, cx)
                                    .on_click(cx.listener(move |this, _, window, cx| this.close_field(&cancel, window, cx))),
                            )
                        }),
                )
                .into_any_element(),
        )
    }
}

fn card(theme: &Theme) -> Div {
    div()
        .debug_selector(|| "comment-card".into())
        .w_full()
        .max_w(px(CARD_WIDTH))
        .flex()
        .flex_col()
        .gap_1p5()
        .px_3()
        .py_2()
        .rounded(px(8.))
        .bg(theme.elevated)
        .border_1()
        .border_color(theme.border)
        // Under a diff's row, whose text is the editor's.
        .font_family(theme.ui_font.clone())
        .text_size(px(12.5))
        .line_height(px(18.))
        .text_color(theme.text)
}

/// A comment's text as it was written: anyone's, so no markup and no links.
fn body(text: &str) -> Div {
    div().w_full().min_w_0().whitespace_normal().child(SharedString::from(text.trim_end().to_string()))
}

fn render_comment(thread: &str, ix: usize, comment: &Comment, theme: &Theme, cx: &App) -> Div {
    let url = comment.url.clone();
    div()
        .w_full()
        .flex()
        .flex_col()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(crate::ui::one_line(div().min_w_0()).font_weight(FontWeight::SEMIBOLD).child(comment.author.clone()))
                .when(comment.time > 0, |el| el.child(div().flex_shrink_0().text_size(px(11.5)).text_color(theme.text_dim).child(git::relative_time(comment.time))))
                .child(div().flex_1())
                .when_some(url, |el, url| {
                    el.child(
                        crate::ui::icon_button(SharedString::from(format!("comment-open-{thread}-{ix}")), Icon::ExternalLink, theme.text_dim.into(), cx)
                            .tooltip(|_, cx| tooltip_view("Open on GitHub", cx))
                            .on_click(move |_, _, cx| cx.open_url(&url)),
                    )
                }),
        )
        .child(body(&comment.body))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use gpui::{Modifiers, TestAppContext, VisualTestContext};
    use serde_json::{Value, json};

    use super::*;
    use crate::{
        git::{Change, CommitFile},
        github::{
            fake::Server,
            review::tests::{page, pull, thread_json},
        },
    };

    #[test]
    fn github_takes_comments_near_changes() {
        let base: String = (1..=40).map(|n| format!("line {n}\n")).collect();
        let current = base.replace("line 20\n", "line 20\nnew\n").replace("line 35\n", "");
        let doc = git::diff_document(&base, &current, 3);
        let lines = |side| (0..=41).filter(|l| commentable(&doc, side, *l)).collect::<Vec<u32>>();
        // As `git diff` prints them: @@ -18,6 +18,7 @@ and @@ -32,7 +33,6 @@.
        assert_eq!(lines(Side::Right), (18..=24).chain(33..=38).collect::<Vec<_>>());
        assert_eq!(lines(Side::Left), (18..=23).chain(32..=38).collect::<Vec<_>>());
    }

    /// A repository whose second commit adds a line after 20 of 40, a pull
    /// request for it, and a view of its diff in a window.
    struct Shown {
        dir: std::path::PathBuf,
        review: Entity<PullReview>,
        view: Entity<DiffView>,
        pull: PullRef,
        server: Server,
    }

    impl Drop for Shown {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn commit(dir: &Path, text: &str) -> String {
        std::fs::write(dir.join("a.txt"), text).unwrap();
        let run = |args: &[&str]| git::run(dir, args).unwrap();
        run(&["add", "-A"]);
        run(&["-c", "user.name=t", "-c", "user.email=t@example.com", "commit", "-qm", "c"]);
        run(&["rev-parse", "HEAD"]).trim().to_string()
    }

    fn text(new: &str) -> String {
        (1..=40).map(|n| if n == 20 { format!("line 20\n{new}\n") } else { format!("line {n}\n") }).collect()
    }

    fn show<'a>(name: &str, threads: Vec<Value>, cx: &'a mut TestAppContext) -> (Shown, &'a mut VisualTestContext) {
        cx.update(|cx| {
            cx.set_global(Theme::blank_for_tests());
            crate::keymap::install(cx);
        });
        let dir = std::env::temp_dir().join(format!("kuana-pull-diff-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        git::run(&dir, &["init", "-q"]).unwrap();
        let base_sha = commit(&dir, &text("old").replace("old\n", ""));
        let head_sha = commit(&dir, &text("new"));
        let pull = PullRef { base_sha, head_sha, ..pull() };
        let server = Server::new(move |r| match r.path.as_str() {
            "/graphql" if r.body["query"].as_str().is_some_and(|q| q.starts_with("mutation")) => (200, json!({ "data": {} })),
            "/graphql" => (200, page(threads.clone(), None)),
            path if path.ends_with("/replies") && r.body["body"] == "refuse this" => (422, json!({ "message": "No" })),
            _ => (200, json!({})),
        });
        let client = server.client();
        let shown = Arc::new(pull.clone());
        let review = cx.new(|cx| PullReview::new(shown.clone(), client, cx));
        let file = CommitFile { change: Change::Modified, rel: "a.txt".into(), old_rel: None };
        let repo = dir.clone();
        let window = cx.add_window(|_, cx| {
            let mut view = DiffView::new(repo, DiffSource::PullRequest { pull: shown, file }, None, true, cx);
            view.set_review(review.clone(), cx);
            view
        });
        let view = window.root(cx).unwrap();
        let cx = Box::leak(Box::new(VisualTestContext::from_window(window.into(), cx)));
        cx.simulate_resize(gpui::size(px(1000.), px(900.)));
        cx.run_until_parked();
        (Shown { dir, review, view, pull, server }, cx)
    }

    fn click(selector: &'static str, cx: &mut VisualTestContext) {
        let at = cx.debug_bounds(selector).unwrap_or_else(|| panic!("no {selector}")).center();
        cx.simulate_mouse_move(at, None, Modifiers::default());
        cx.simulate_click(at, Modifiers::default());
        cx.run_until_parked();
    }

    /// The rows drawn with a card under them make the list that much taller.
    #[gpui::test]
    fn threads_and_drafts_show_in_both_layouts(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let threads = vec![thread_json("T1", "a.txt", json!(21), false), thread_json("T2", "a.txt", Value::Null, false), thread_json("T3", "b.txt", json!(1), false)];
        let (s, cx) = show("layouts", threads, cx);
        assert!(cx.debug_bounds("comment-card").is_some(), "the thread on the new line shows");
        assert_eq!(s.review.read_with(cx, |r, _| (r.counts("a.txt"), r.counts("b.txt"), r.has_unsent())), ((2, 0), (1, 0), false));
        // An unchanged line's "+" is on the right; none far from the change.
        assert!(cx.debug_bounds("add-Right-19").is_some() && cx.debug_bounds("add-Left-19").is_none());

        click("add-Right-22", cx);
        cx.simulate_input("Nice");
        assert!(s.review.read_with(cx, |r, _| r.has_unsent()), "typed text counts before it's saved");
        cx.simulate_keystrokes("secondary-enter");
        cx.run_until_parked();
        let draft = s.review.read_with(cx, |r, _| r.drafts("a.txt").next().cloned()).expect("a draft");
        assert_eq!((draft.comment.line, draft.comment.side, draft.comment.body.as_str(), draft.line_text.as_str()), (22, Side::Right, "Nice", "line 21"));
        for side_by_side in [false, true] {
            s.view.update(cx, |v, cx| v.set_side_by_side(side_by_side, cx));
            cx.run_until_parked();
            let card = cx.debug_bounds("comment-card").expect("cards in this layout");
            let plus = cx.debug_bounds("add-Right-22").expect("the row's button");
            // The last card is the draft's: right under its line.
            assert!(card.top() > plus.top() && card.top() - plus.top() < px(80.), "{side_by_side}: {card:?} {plus:?}");
        }
    }

    #[gpui::test]
    fn a_refused_reply_keeps_its_text(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let (s, cx) = show("reply", vec![thread_json("T1", "a.txt", json!(21), false)], cx);
        let field = Field::Reply("T1".into());
        for (text, stays) in [("refuse this", true), ("fine", false)] {
            cx.update(|window, cx| {
                s.view.update(cx, |v, cx| {
                    v.open_field(field.clone(), window, cx);
                    let editor = v.comments.fields[0].editor.clone();
                    editor.update(cx, |e, cx| e.set_text(text, cx));
                })
            });
            cx.run_until_parked();
            cx.update(|window, cx| s.view.update(cx, |v, cx| v.save_field(&field, window, cx)));
            cx.run_until_parked();
            assert_eq!(s.view.read_with(cx, |v, _| v.comments.fields.len()), usize::from(stays), "{text}");
            assert_eq!(s.review.read_with(cx, |r, _| r.has_unsent()), stays, "{text}");
        }
        assert_eq!(s.server.requests().iter().filter(|r| r.path.ends_with("/replies")).count(), 2);
    }

    /// The branch gets a commit: an unsent comment goes where its line went.
    #[gpui::test]
    fn drafts_follow_new_commits(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let (s, cx) = show("moved", Vec::new(), cx);
        click("add-Right-21", cx);
        cx.simulate_input("Why");
        cx.simulate_keystrokes("secondary-enter");
        cx.run_until_parked();
        let next = commit(&s.dir, &format!("first\n{}", text("new")));
        s.review.update(cx, |r, cx| r.set_pull(Arc::new(PullRef { head_sha: next.clone(), ..s.pull.clone() }), cx));
        cx.run_until_parked();
        let line = |cx: &mut VisualTestContext| s.review.read_with(cx, |r, _| r.drafts("a.txt").next().map(|d| (d.comment.line, r.is_placed(d))).unwrap());
        assert_eq!(line(cx), (22, true));
        // The line is gone: the comment stays, and a review waits for it.
        let gone = commit(&s.dir, &text("other"));
        s.review.update(cx, |r, cx| r.set_pull(Arc::new(PullRef { head_sha: gone, ..s.pull.clone() }), cx));
        cx.run_until_parked();
        assert_eq!(line(cx), (22, false));
        assert!(cx.debug_bounds("comment-card").is_some(), "shown above the diff");
        assert!(s.review.read_with(cx, |r, _| r.refusal(crate::github::review::Verdict::Comment, "x")).unwrap().contains("a.txt"));
    }
}
