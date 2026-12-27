//! The Pull Requests view (a sidebar view beside Files and Commit): the
//! repository's pull requests on GitHub (`crate::github`), and one opened:
//! what it's about, its files (a click opens their diffs) and its review
//! (`crate::pull_review`). Lists load when the view first shows. An opened
//! pull request is kept (`Page`), so a review being written survives going
//! back to the list, hiding the view and showing another repository.

use std::{collections::HashMap, ops::Range, path::PathBuf, rc::Rc, sync::Arc};

use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, Hsla, ListAlignment, ListState, Render, ScrollStrategy, SharedString,
    Subscription, Task, UniformListScrollHandle, Window, div, list, prelude::*, px, uniform_list,
};

use crate::{
    assets::Icon,
    editor::{Cancel, Editor, MoveDown, MoveUp, Newline},
    git::{self, Change, PullBranch},
    git_panel::{GitOp, change_color},
    github::{
        self, Client, PullFile, PullRef, RepoId,
        pulls::{self, Checks, Decision, Details, Filter, State, Summary},
    },
    markdown_preview::{self, Block},
    pull_review::{PullReview, PullReviewEvent, ReviewBar},
    selectable_text::TextSelection,
    theme::Theme,
    ui::{HoverFill, icon_button, icon_el, text_button, tooltip_view},
};

/// A pull request's row in the list: its title, and a line about it.
const ROW: f32 = 44.;

pub enum PullRequestsEvent {
    /// A file's diff, with the review its threads come from.
    OpenFile { pull: Arc<PullRef>, file: PullFile, review: Entity<PullReview> },
    Run(GitOp),
    Message { text: String, error: bool },
    /// Escape in the list: back to the editor.
    Leave,
}

/// The repository whose pull requests show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    /// The local repository, and its remote that has them.
    pub repo: PathBuf,
    pub remote: String,
    pub id: RepoId,
}

/// Why something didn't load.
#[derive(Clone, Debug, PartialEq)]
enum Problem {
    /// No token for the host, or it was refused (what GitHub said).
    SignedOut(Option<String>),
    Failed(String),
}

impl From<github::Error> for Problem {
    fn from(err: github::Error) -> Self {
        if err.status == Some(401) { Problem::SignedOut(Some(err.to_string())) } else { Problem::Failed(err.to_string()) }
    }
}

/// One pull request, opened.
struct Page {
    details: Details,
    body: Vec<Block>,
    pull: Arc<PullRef>,
    files: Vec<PullFile>,
    review: Entity<PullReview>,
    /// Made when it's first drawn (it needs the window).
    bar: Option<Entity<ReviewBar>>,
    _subscriptions: Vec<Subscription>,
}

type Key = (RepoId, u64);

pub struct PullRequestsView {
    focus: FocusHandle,
    source: Option<Source>,
    filter: Filter,
    /// None: not asked for yet (or to be asked again).
    pulls: Option<Vec<Summary>>,
    selected: usize,
    problem: Option<Problem>,
    /// The list's request; a newer one replaces it.
    loading: Option<Task<()>>,
    /// The pull request shown instead of the list.
    opened: Option<u64>,
    pages: HashMap<Key, Page>,
    page_loading: Option<Task<()>>,
    page_problem: Option<Problem>,
    /// The file whose diff was opened last.
    file: Option<String>,
    token: Entity<Editor>,
    scroll: UniformListScrollHandle,
    /// The opened pull request's head, then its files.
    page_list: ListState,
    selection: Rc<TextSelection>,
    #[cfg(test)]
    pub test_client: Option<Client>,
}

impl EventEmitter<PullRequestsEvent> for PullRequestsView {}

impl Focusable for PullRequestsView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl PullRequestsView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let this = cx.weak_entity();
        PullRequestsView {
            focus: cx.focus_handle(),
            source: None,
            filter: Filter::default(),
            pulls: None,
            selected: 0,
            problem: None,
            loading: None,
            opened: None,
            pages: HashMap::new(),
            page_loading: None,
            page_problem: None,
            file: None,
            token: cx.new(|cx| Editor::password("Personal access token", cx)),
            scroll: UniformListScrollHandle::new(),
            // Measured in full: a step to a file under a long description scrolls to it.
            page_list: ListState::new(1, ListAlignment::Top, px(400.)).measure_all(),
            selection: TextSelection::with_links(
                move |cx| {
                    this.update(cx, |_, cx| cx.notify()).ok();
                },
                |_, _| {},
            ),
            #[cfg(test)]
            test_client: None,
        }
    }

    /// Shows another repository's pull requests. Reviews with unsent
    /// comments stay, for when it's shown again.
    pub fn set_source(&mut self, source: Option<Source>, cx: &mut Context<Self>) {
        if self.source == source {
            return;
        }
        self.source = source;
        self.loading = None;
        self.pulls = None;
        self.problem = None;
        self.close_page(cx);
        self.pages.retain(|_, page| page.review.read(cx).has_unsent());
        cx.notify();
    }

    #[cfg(test)]
    pub fn signed_out(&self) -> bool {
        matches!(self.problem, Some(Problem::SignedOut(_)))
    }

    fn key(&self, number: u64) -> Option<Key> {
        Some((self.source.as_ref()?.id.clone(), number))
    }

    fn page(&self) -> Option<&Page> {
        self.pages.get(&self.key(self.opened?)?)
    }

    fn close_page(&mut self, cx: &mut Context<Self>) {
        self.opened = None;
        self.page_loading = None;
        self.page_problem = None;
        self.file = None;
        cx.notify();
    }

    /// How a background thread gets the host's client.
    fn client(&self, host: &str) -> impl FnOnce() -> Result<Client, Problem> + Send + 'static {
        #[cfg(test)]
        let known = self.test_client.clone();
        #[cfg(not(test))]
        let known: Option<Client> = None;
        let host = host.to_string();
        move || known.or_else(|| Client::signed_in(&host)).ok_or(Problem::SignedOut(None))
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.load_list(cx);
        if let Some(number) = self.opened {
            self.load_page(number, cx);
        }
        cx.notify();
    }

    fn load_list(&mut self, cx: &mut Context<Self>) {
        let Some(source) = self.source.clone() else { return };
        let (client, filter) = (self.client(&source.id.host), self.filter);
        self.problem = None;
        self.loading = Some(cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { Ok(pulls::list(&client()?, &source.id, filter)?) }).await;
            this.update(cx, |this, cx| {
                this.loading = None;
                match result {
                    Ok(pulls) => {
                        this.selected = this.selected.min(pulls.len().saturating_sub(1));
                        this.pulls = Some(pulls);
                    }
                    Err(problem) => this.problem = Some(problem),
                }
                cx.notify();
            })
            .ok();
        }));
    }

    fn set_filter(&mut self, filter: Filter, cx: &mut Context<Self>) {
        if self.filter != filter {
            self.filter = filter;
            self.pulls = None;
            self.selected = 0;
            self.load_list(cx);
            cx.notify();
        }
    }

    pub fn open(&mut self, number: u64, cx: &mut Context<Self>) {
        self.opened = Some(number);
        self.file = None;
        self.page_list.reset(1 + self.page().map_or(0, |p| p.files.len()));
        self.load_page(number, cx);
        cx.notify();
    }

    /// Reads a pull request, fetches its commits and lists its files.
    fn load_page(&mut self, number: u64, cx: &mut Context<Self>) {
        let (Some(source), Some(key)) = (self.source.clone(), self.key(number)) else { return };
        let client = self.client(&source.id.host);
        self.page_problem = None;
        self.page_loading = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let client = client()?;
                    let details = pulls::details(&client, &source.id, number)?;
                    let Source { repo, remote, id } = source;
                    // Asked for by the user, so it may ask for credentials.
                    let base = git::asking(|| git::fetch_pull(&repo, &remote, number, &details.base_oid, &details.head_oid)).map_err(Problem::Failed)?;
                    let files = git::files_between(&repo, &base, &details.head_oid).map_err(Problem::Failed)?;
                    let files = files.into_iter().map(|(file, additions, deletions)| PullFile { file, additions, deletions }).collect::<Vec<_>>();
                    let pull = Arc::new(PullRef {
                        repo: id,
                        number,
                        node_id: details.node_id.clone(),
                        title: details.summary.title.clone(),
                        url: details.url.clone(),
                        author: details.summary.author.clone(),
                        base_sha: base,
                        head_sha: details.head_oid.clone(),
                    });
                    let body = markdown_preview::parse(&details.body, None);
                    Ok::<_, Problem>((client, details, body, pull, files))
                })
                .await;
            this.update(cx, |this, cx| {
                let current = this.opened == Some(number) && this.key(number).as_ref() == Some(&key);
                if current {
                    this.page_loading = None;
                }
                match result {
                    Ok((client, details, body, pull, files)) => {
                        if current && this.page().is_none_or(|p| p.files != files) {
                            this.page_list.reset(1 + files.len());
                        } else if current {
                            this.page_list.remeasure();
                        }
                        if let Some(page) = this.pages.get_mut(&key) {
                            page.review.update(cx, |r, cx| r.set_pull(pull.clone(), cx));
                            (page.details, page.body, page.pull, page.files) = (details, body, pull, files);
                        } else {
                            let page = Self::new_page(client, details, body, pull, files, cx);
                            this.pages.insert(key, page);
                        }
                    }
                    Err(problem) if current => this.page_problem = Some(problem),
                    Err(_) => {}
                }
                cx.notify();
            })
            .ok();
        }));
    }

    fn new_page(client: Client, details: Details, body: Vec<Block>, pull: Arc<PullRef>, files: Vec<PullFile>, cx: &mut Context<Self>) -> Page {
        let review = cx.new(|cx| PullReview::new(pull.clone(), client, cx));
        let subscriptions = vec![
            // Its threads' counts on the files.
            cx.observe(&review, |_, _, cx| cx.notify()),
            cx.subscribe(&review, |this, _, event: &PullReviewEvent, cx| match event {
                PullReviewEvent::Message { text, error } => cx.emit(PullRequestsEvent::Message { text: text.clone(), error: *error }),
                PullReviewEvent::Submitted => this.refresh(cx),
            }),
        ];
        Page { details, body, pull, files, review, bar: None, _subscriptions: subscriptions }
    }

    /// Keeps the token typed in the field and tries again with it.
    fn sign_in(&mut self, cx: &mut Context<Self>) {
        let token = self.token.read(cx).text(cx).trim().to_string();
        let Some(host) = self.source.as_ref().map(|s| s.id.host.clone()) else { return };
        cx.spawn(async move |this, cx| {
            // An empty field: only look again (after `gh auth login`).
            let saved = cx
                .background_executor()
                .spawn(async move {
                    if token.is_empty() {
                        github::forget(&host);
                        return Ok(());
                    }
                    github::save_token(&host, &token)
                })
                .await;
            this.update(cx, |this, cx| match saved {
                Ok(()) => {
                    this.token.update(cx, |t, cx| t.set_text("", cx));
                    this.refresh(cx);
                }
                Err(text) => cx.emit(PullRequestsEvent::Message { text: format!("Couldn't save the token: {text}"), error: true }),
            })
            .ok();
        })
        .detach();
    }

    fn open_file(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(page) = self.page() else { return };
        let Some(file) = page.files.get(ix).cloned() else { return };
        let event = PullRequestsEvent::OpenFile { pull: page.pull.clone(), file: file.clone(), review: page.review.clone() };
        self.file = Some(file.file.rel);
        cx.emit(event);
        cx.notify();
    }

    /// The opened pull request's selected file, or the list's row.
    fn selected_index(&self) -> Option<usize> {
        match self.page() {
            Some(page) => self.file.as_ref().and_then(|rel| page.files.iter().position(|f| f.file.rel == *rel)),
            None => Some(self.selected),
        }
    }

    fn step(&mut self, down: bool, cx: &mut Context<Self>) {
        let count = match self.page() {
            Some(page) => page.files.len(),
            None if self.opened.is_none() => self.pulls.as_ref().map_or(0, Vec::len),
            None => 0,
        };
        if count == 0 {
            return;
        }
        let ix = match self.selected_index() {
            Some(ix) if down => (ix + 1).min(count - 1),
            Some(ix) => ix.saturating_sub(1),
            None => 0,
        };
        if let Some(page) = self.page() {
            self.file = Some(page.files[ix].file.rel.clone());
            self.page_list.scroll_to_reveal_item(ix + 1);
        } else {
            self.selected = ix;
            self.scroll.scroll_to_item(ix, ScrollStrategy::Nearest);
        }
        cx.notify();
    }

    fn on_enter(&mut self, _: &Newline, _: &mut Window, cx: &mut Context<Self>) {
        if self.page().is_some() {
            if let Some(ix) = self.selected_index() {
                self.open_file(ix, cx);
            }
        } else if self.opened.is_none()
            && let Some(number) = self.pulls.as_ref().and_then(|p| p.get(self.selected)).map(|p| p.number)
        {
            self.open(number, cx);
        }
    }

    fn on_escape(&mut self, _: &Cancel, _: &mut Window, cx: &mut Context<Self>) {
        if self.opened.is_some() { self.close_page(cx) } else { cx.emit(PullRequestsEvent::Leave) }
    }

    fn render_header(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let title = match self.opened {
            Some(number) => format!("PULL REQUEST #{number}"),
            None => "PULL REQUESTS".to_string(),
        };
        crate::ui::view_header()
            .when(self.opened.is_some(), |el| {
                el.child(
                    icon_button("pull-back", Icon::ArrowLeft, theme.text_muted.into(), cx)
                        .tooltip(|_, cx| tooltip_view("Back to the List", cx))
                        .on_click(cx.listener(|this, _, _, cx| this.close_page(cx))),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .pl_1p5()
                    .truncate()
                    .text_size(px(11.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text_muted)
                    .child(title),
            )
            .when(self.loading.is_some() || self.page_loading.is_some(), |el| {
                el.child(div().flex_shrink_0().text_size(px(11.)).text_color(theme.text_dim).child("Loading…"))
            })
            .child(
                icon_button("pulls-refresh", Icon::Refresh, theme.text_muted.into(), cx)
                    .tooltip(|_, cx| tooltip_view("Refresh", cx))
                    .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
            )
    }

    fn render_filters(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        div().flex().flex_shrink_0().px_1p5().pb_1p5().child(crate::ui::dock(theme).flex_1().min_w_0().children(Filter::ALL.into_iter().map(|filter| {
            let on = self.filter == filter;
            div()
                .id(filter.label())
                .flex_1()
                .min_w_0()
                .h(px(22.))
                .px_1()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(7.))
                .text_size(px(11.5))
                .cursor_pointer()
                .when(on, |el| crate::ui::segment_on(el, theme).text_color(theme.text))
                .when(!on, |el| el.text_color(theme.text_muted).hover(|s| s.text_color(theme.text)))
                .child(div().min_w_0().truncate().child(filter.label()))
                .on_click(cx.listener(move |this, _, _, cx| this.set_filter(filter, cx)))
        })))
    }

    fn render_row(&self, ix: usize, focused: bool, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = Theme::get(cx);
        let Some(pull) = self.pulls.as_ref().and_then(|p| p.get(ix)) else { return div().into_any_element() };
        let number = pull.number;
        let about = format!("#{number} · {} · {}", pull.author, git::relative_time(pull.updated));
        let row = div()
            .id(("pull", ix))
            .w_full()
            .h(px(ROW))
            .px_1p5()
            .flex()
            .items_center()
            .gap_2()
            .rounded(px(6.))
            .cursor_pointer()
            .when(focused && ix == self.selected, |el| el.bg(theme.accent_soft))
            .row_hover(theme.hover)
            .child(icon_el(Icon::PullRequest, px(15.), state_look(pull.state, theme).1))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(div().w_full().truncate().text_color(theme.text).child(pull.title.clone()))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .text_size(px(11.5))
                            .text_color(theme.text_dim)
                            .child(div().min_w_0().truncate().child(about))
                            .children(pull.checks.map(|c| checks_look(c, theme)).map(|(icon, color, _)| div().flex_shrink_0().child(icon_el(icon, px(12.), color))))
                            .children(pull.decision.map(|d| decision_look(d, theme)).filter(|(_, short, _)| !short.is_empty()).map(|(_, short, color)| {
                                div().flex_shrink_0().text_color(color).child(short)
                            })),
                    ),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                window.focus(&this.focus, cx);
                this.selected = ix;
                this.open(number, cx);
            }));
        div().w_full().px_1().child(row).into_any_element()
    }

    /// A message in place of the list or the pull request.
    fn render_problem(&self, problem: &Problem, theme: &Theme, window: &Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let column = div().flex().flex_col().gap_3().p_4().text_color(theme.text_muted);
        let small = |text: String| div().text_size(px(12.)).text_color(theme.text_dim).child(text);
        match problem {
            Problem::Failed(error) => column
                .child("Couldn't load from GitHub.")
                .child(small(error.clone()))
                .child(div().flex().child(text_button("pulls-retry", "Try Again", true, cx).on_click(cx.listener(|this, _, _, cx| this.refresh(cx)))))
                .into_any_element(),
            Problem::SignedOut(said) => {
                let host = self.source.as_ref().map_or("GitHub", |s| s.id.host.as_str());
                column
                    .child(format!("Sign in to {host} to see pull requests."))
                    .children(said.clone().map(small))
                    .child(small(format!(
                        "Run `gh auth login` in a terminal, then Try Again. Or paste a personal access token with access to the repository (the repo scope); it's kept in your system's keychain{}.",
                        if host == "github.com" { "" } else { ", for this server only" }
                    )))
                    .child(div().flex().child(crate::ui::input_box(&self.token, Some(Icon::Key), window, cx).h(px(28.))))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .child(text_button("pulls-token", "Save Token", true, cx).on_click(cx.listener(|this, _, _, cx| {
                                if !this.token.read(cx).text(cx).trim().is_empty() {
                                    this.sign_in(cx);
                                }
                            })))
                            .child(text_button("pulls-again", "Try Again", false, cx).on_click(cx.listener(|this, _, _, cx| {
                                this.token.update(cx, |t, cx| t.set_text("", cx));
                                this.sign_in(cx);
                            }))),
                    )
                    .into_any_element()
            }
        }
    }

    fn render_list(&self, focused: bool, theme: &Theme, window: &Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let pulls = match (&self.problem, &self.pulls) {
            (Some(problem), _) => return self.render_problem(problem, theme, window, cx),
            (None, None) => return div().into_any_element(),
            (None, Some(pulls)) => pulls,
        };
        if pulls.is_empty() {
            let text = match self.filter {
                Filter::Open => "No open pull requests.",
                Filter::NeedsReview => "Nothing waits for your review.",
                Filter::Mine => "You have no open pull requests here.",
                Filter::Closed => "No closed pull requests.",
            };
            return div().p_4().text_color(theme.text_muted).child(text).into_any_element();
        }
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .child(
                uniform_list(
                    "pulls",
                    pulls.len(),
                    cx.processor(move |this, range: Range<usize>, _, cx| range.map(|ix| this.render_row(ix, focused, cx)).collect::<Vec<_>>()),
                )
                .track_scroll(&self.scroll)
                .size_full()
                .pb_2(),
            )
            .child(crate::ui::list_scrollbar("pulls-scrollbar", &self.scroll, cx))
            .into_any_element()
    }

    fn render_page(&self, focused: bool, theme: &Theme, window: &Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let page = match (self.page(), &self.page_problem) {
            // What loaded before stays while a refresh fails.
            (Some(page), _) => page,
            (None, Some(problem)) => return self.render_problem(problem, theme, window, cx),
            (None, None) => return div().into_any_element(),
        };
        let error = self.page_problem.as_ref().map(|p| match p {
            Problem::Failed(error) => error.clone(),
            Problem::SignedOut(said) => said.clone().unwrap_or_else(|| "You're signed out of GitHub".into()),
        });
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .children(error.map(|error| div().flex_shrink_0().px_3().pb_1p5().text_size(px(12.)).text_color(theme.error).child(error)))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        list(
                            self.page_list.clone(),
                            cx.processor(move |this, ix: usize, _, cx| match ix {
                                0 => this.render_about(cx),
                                ix => this.render_file(ix - 1, focused, cx),
                            }),
                        )
                        .size_full(),
                    )
                    .child(crate::ui::scrollbar("pull-scrollbar", &self.page_list, cx)),
            )
            .child(div().flex_shrink_0().w_full().children(page.bar.clone()))
            .into_any_element()
    }

    /// What the opened pull request is about, above its files.
    fn render_about(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let Some(page) = self.page() else { return div().into_any_element() };
        let theme = Theme::get(cx);
        let s = &page.details.summary;
        let (state, color) = state_look(s.state, theme);
        let line = || div().flex().flex_wrap().items_center().gap_1p5().text_size(px(12.)).text_color(theme.text_muted);
        let url = page.details.url.clone();
        let source = self.source.clone();
        let branch = PullBranch { remote: source.map(|s| s.remote).unwrap_or_default(), number: s.number, branch: s.head_branch.clone(), fork: s.fork };
        let draw = markdown_preview::Draw {
            zoom: 0.92,
            on_code: None,
            copied: None,
            selection: Some((self.selection.clone(), 0)),
            pieces: Default::default(),
            wrap_code: true,
        };
        let (added, deleted) = page.files.iter().fold((0, 0), |(a, d), f| (a + f.additions, d + f.deletions));
        div()
            .w_full()
            .px_3()
            .pb_1()
            .flex()
            .flex_col()
            .gap_2()
            .child(div().w_full().font_weight(FontWeight::SEMIBOLD).text_color(theme.text).child(s.title.clone()))
            .child(
                line()
                    .child(div().px_1p5().rounded(px(4.)).bg(color.alpha(0.15)).text_size(px(11.)).text_color(color).child(state))
                    .child(s.author.clone())
                    .child(div().text_color(theme.text_dim).child(git::relative_time(s.updated))),
            )
            .child(
                line().child(div().min_w_0().truncate().child(SharedString::from(format!(
                    "{}{} → {}",
                    s.head_branch,
                    if s.fork { " (fork)" } else { "" },
                    s.base_branch
                )))),
            )
            .when(s.checks.is_some() || s.decision.is_some(), |el| {
                el.child(
                    line()
                        .children(s.checks.map(|c| checks_look(c, theme)).map(|(icon, color, text)| {
                            div().flex().items_center().gap_1().child(icon_el(icon, px(13.), color)).child(text)
                        }))
                        .children(s.decision.map(|d| decision_look(d, theme)).map(|(text, _, color)| div().text_color(color).child(text))),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        text_button("pull-checkout", "Checkout", true, cx)
                            .tooltip(|_, cx| tooltip_view("Switch to this pull request's branch", cx))
                            .on_click(cx.listener(move |_, _, _, cx| cx.emit(PullRequestsEvent::Run(GitOp::CheckoutPull(branch.clone()))))),
                    )
                    .child(text_button("pull-web", "Open on GitHub", false, cx).on_click(move |_, _, cx| {
                        if url.starts_with("https://") {
                            cx.open_url(&url);
                        }
                    })),
            )
            .child(if page.body.is_empty() {
                div().text_size(px(12.)).text_color(theme.text_dim).child("No description.").into_any_element()
            } else {
                div().w_full().min_w_0().child(markdown_preview::render(&page.body, &draw, cx)).into_any_element()
            })
            .child(
                div()
                    .pt_1()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .text_size(px(11.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text_muted)
                    .child(format!("{} FILE{}", page.files.len(), if page.files.len() == 1 { "" } else { "S" }))
                    .child(div().text_color(theme.git_added).child(format!("+{added}")))
                    .child(div().text_color(theme.git_deleted).child(format!("−{deleted}"))),
            )
            .into_any_element()
    }

    fn render_file(&self, ix: usize, focused: bool, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = Theme::get(cx);
        let Some((page, file)) = self.page().and_then(|p| Some((p, p.files.get(ix)?))) else { return div().into_any_element() };
        let rel = &file.file.rel;
        let (folder, name) = rel.rsplit_once('/').unwrap_or(("", rel));
        let (threads, unsent) = page.review.read(cx).counts(rel);
        let selected = self.file.as_ref() == Some(rel);
        let tip = match &file.file.old_rel {
            Some(old) if file.file.change == Change::Renamed => format!("{old} → {rel}"),
            _ => rel.clone(),
        };
        let count = |icon: Icon, n: usize, color: Hsla| {
            (n > 0).then(|| div().flex().flex_shrink_0().items_center().gap_0p5().text_color(color).child(icon_el(icon, px(12.), color)).child(n.to_string()))
        };
        let row = div()
            .id(("pull-file", ix))
            .w_full()
            .h(px(24.))
            .px_1p5()
            .flex()
            .items_center()
            .gap_1p5()
            .rounded(px(6.))
            .cursor_pointer()
            .when(selected, |el| el.bg(if focused { theme.accent_soft } else { theme.active }))
            .row_hover(theme.hover)
            .tooltip(move |_, cx| tooltip_view(tip.clone(), cx))
            .child(div().flex_shrink_0().child(crate::ui::file_icon(std::path::Path::new(rel), px(15.), theme)))
            .child(div().min_w_0().truncate().text_color(change_color(theme, file.file.change)).child(name.to_string()))
            .child(div().flex_1().min_w_0().truncate().text_size(px(11.5)).text_color(theme.text_dim).child(folder.to_string()))
            .child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .gap_1()
                    .text_size(px(11.))
                    .children(count(Icon::Comment, threads, theme.text_muted.into()))
                    .children(count(Icon::Pencil, unsent, theme.accent.into()))
                    .when(file.additions > 0, |el| el.child(div().text_color(theme.git_added).child(format!("+{}", file.additions))))
                    .when(file.deletions > 0, |el| el.child(div().text_color(theme.git_deleted).child(format!("−{}", file.deletions)))),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                window.focus(&this.focus, cx);
                this.open_file(ix, cx);
            }));
        div().w_full().px_1().child(row).into_any_element()
    }
}

fn state_look(state: State, theme: &Theme) -> (&'static str, Hsla) {
    match state {
        State::Open => ("Open", theme.success.into()),
        State::Draft => ("Draft", theme.text_dim.into()),
        State::Merged => ("Merged", theme.accent.into()),
        State::Closed => ("Closed", theme.error.into()),
    }
}

fn checks_look(checks: Checks, theme: &Theme) -> (Icon, Hsla, &'static str) {
    match checks {
        Checks::Passed => (Icon::CircleCheck, theme.success.into(), "Checks passed"),
        Checks::Failed => (Icon::CircleX, theme.error.into(), "Checks failed"),
        Checks::Pending => (Icon::History, theme.warning.into(), "Checks running"),
    }
}

/// In full, in the list (nothing for a review that's only waited for) and its color.
fn decision_look(decision: Decision, theme: &Theme) -> (&'static str, &'static str, Hsla) {
    match decision {
        Decision::Approved => ("Approved", "Approved", theme.success.into()),
        Decision::ChangesRequested => ("Changes requested", "Changes", theme.error.into()),
        Decision::ReviewRequired => ("Review required", "", theme.warning.into()),
    }
}

impl Render for PullRequestsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // It shows: what it lists loads now, not before.
        if self.pulls.is_none() && self.loading.is_none() && self.problem.is_none() {
            self.load_list(cx);
        }
        if let Some(review) = self.page().filter(|p| p.bar.is_none()).map(|p| p.review.clone()) {
            let bar = cx.new(|cx| ReviewBar::new(review, window, cx));
            if let Some(page) = self.opened.and_then(|n| self.key(n)).and_then(|key| self.pages.get_mut(&key)) {
                page.bar = Some(bar);
            }
        }
        let theme = Theme::get(cx).clone();
        let focused = self.focus.contains_focused(window, cx);
        let base = div()
            .key_context("PullRequestsView")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &MoveUp, _, cx| this.step(false, cx)))
            .on_action(cx.listener(|this, _: &MoveDown, _, cx| this.step(true, cx)))
            .on_action(cx.listener(Self::on_enter))
            .on_action(cx.listener(Self::on_escape))
            .flex()
            .flex_col()
            .size_full()
            .child(self.render_header(&theme, cx));
        if self.source.is_none() {
            return base.child(div().p_4().text_color(theme.text_muted).child("Pull requests show for a project with a GitHub remote."));
        }
        if self.opened.is_some() {
            return base.child(self.render_page(focused, &theme, window, cx));
        }
        base.child(self.render_filters(&theme, cx)).child(self.render_list(focused, &theme, window, cx))
    }
}
