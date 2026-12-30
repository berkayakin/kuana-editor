//! A pane: tabs with their own strip above an island of the editor area. It
//! keeps its tabs (the current one, pins, how each tab looks) and draws them;
//! the workspace arranges panes, opens and closes tabs in them and answers
//! what a pane reports (`PaneEvent`), like the terminal panel. What a pane
//! shows of the workspace around it (the keyboard, the find bar) it's told
//! through `set_chrome`.
//!
//! The workspace draws each pane as a cached view: typing in one pane redraws
//! that pane, not the other panes' strips and breadcrumbs.

use super::*;
use crate::git_panel::change_color;

/// What a pane asks of the workspace.
pub(super) enum PaneEvent {
    /// A tab was clicked: it becomes the current tab, in the current pane.
    Activate(usize),
    /// A click in the pane outside its strip: it becomes the current pane.
    Focus,
    /// A tab's close button or a middle click (a pinned tab's pin unpins it).
    Tab(TabAction, PaneItem),
    /// A tab was right-clicked.
    Menu { item: PaneItem, position: gpui::Point<Pixels> },
    /// The tabs that don't fit, to pick from.
    Overflow { items: Vec<PaneItem>, position: gpui::Point<Pixels> },
    /// A tab was dropped here: before the tab at `before`, else after the others.
    Drop { item: PaneItem, before: Option<usize> },
    /// A tab was dropped near an edge of the pane: it goes to a new pane on
    /// that side.
    DropSplit { item: PaneItem, side: Side },
    /// Files from Finder were dropped on the pane.
    OpenPaths(Vec<PathBuf>),
    /// A file from the tree was dropped on the pane.
    OpenPath(PathBuf),
    /// Files or folders were dropped on the agent session the pane shows:
    /// they go to its prompt.
    AttachPaths(Vec<PathBuf>),
}

impl gpui::EventEmitter<PaneEvent> for Pane {}

/// What a pane shows of the workspace around it, set by `Workspace::sync_panes`.
#[derive(Clone, PartialEq, Default)]
pub(super) struct PaneChrome {
    /// The current pane: the keyboard is in it, or was last.
    pub(super) active: bool,
    /// Outlined as the split that has the keyboard (the current one of several).
    pub(super) outlined: bool,
    /// Its strip runs along the window's top, so the strip's free space moves the window.
    pub(super) at_top: bool,
    /// The find bar, shown above a text tab: Find is open and this is the current pane.
    pub(super) find_bar: Option<Entity<FindBar>>,
    /// The project's folders, where breadcrumbs start.
    pub(super) project: Option<Project>,
    /// Along the window's top, the title bar's ends sit in the tab row: the
    /// window x where its lead (traffic lights, project, branch) ends and its
    /// trail (run widget, window buttons) starts. A strip under either keeps
    /// its tabs clear of them. 0 and infinity elsewhere.
    pub(super) title_ends: (f32, f32),
    /// For the pane at the area's top left, where it starts in window x as
    /// the workspace lays it out: its bounds from the last frame lag a frame
    /// when the sidebar shows or hides, which would put its first tabs under
    /// the title bar's lead for that frame.
    pub(super) left: Option<f32>,
    /// A context menu is open: tabs show no tooltip, which would cover the
    /// menu a right-click opens under the pointer.
    pub(super) menu_open: bool,
    /// Zen mode (`workspace/zen.rs`): no breadcrumbs.
    pub(super) zen: bool,
    /// Zen mode without `zen_tabs`: no tab strip either, just its room.
    pub(super) hide_tabs: bool,
}

/// Where a tab dragged over a pane's content would land: in this pane, or
/// near an edge, in a new pane on that side.
#[derive(Clone, Copy, PartialEq, Debug)]
enum DropZone {
    Middle,
    Side(Side),
}

/// How near an edge (a part of the content's width or height) a dragged tab
/// splits the pane rather than joining it.
const EDGE_ZONE: f32 = 0.25;

pub(super) struct Pane {
    tabs: Vec<PaneItem>,
    active: usize,
    /// Pinned tabs stay first and survive Close Others / Close All.
    pinned: HashSet<EntityId>,
    /// The preview tab: a file a click in the tree opened, which the next
    /// click replaces; its name is in italics. Kept (a tab like any other)
    /// once its file is edited, it's pinned or double-clicked, or the file
    /// is double-clicked in the tree.
    preview: Option<EntityId>,
    /// What each tab shows, kept as its item changes: drawing the strip reads
    /// no item, so one changing out of sight (diagnostics arriving) redraws
    /// nothing unless its tab looks different.
    looks: HashMap<EntityId, TabLook>,
    /// Each tab's observation, which keeps its look.
    observers: HashMap<EntityId, Subscription>,
    chrome: PaneChrome,
    /// The pane's bounds last frame, which its tabs are fitted to.
    bounds: std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>,
    /// A file from Finder or the tree is over the pane: its island lights up,
    /// and its current tab, which is part of it, too.
    file_drop: bool,
    /// A tab is dragged over the pane's content, and where it would land.
    tab_drop: Option<DropZone>,
    /// Git's changed and ignored paths, which color tab names as the tree does.
    git: Arc<HashMap<PathBuf, git::Change>>,
    git_ignored: Arc<HashSet<PathBuf>>,
}

impl Pane {
    pub(super) fn new() -> Self {
        Self {
            tabs: Vec::new(),
            active: 0,
            pinned: HashSet::new(),
            preview: None,
            looks: HashMap::new(),
            observers: HashMap::new(),
            chrome: PaneChrome::default(),
            bounds: Default::default(),
            file_drop: false,
            tab_drop: None,
            git: Arc::default(),
            git_ignored: Arc::default(),
        }
    }

    pub(super) fn tabs(&self) -> &[PaneItem] {
        &self.tabs
    }

    pub(super) fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }

    /// The index of the current tab (0 without tabs).
    pub(super) fn active_ix(&self) -> usize {
        self.active
    }

    pub(super) fn active_item(&self) -> Option<&PaneItem> {
        self.tabs.get(self.active)
    }

    /// Where a tab (by its view's id) is.
    pub(super) fn position(&self, id: EntityId) -> Option<usize> {
        self.tabs.iter().position(|t| t.entity_id() == id)
    }

    pub(super) fn is_pinned(&self, id: EntityId) -> bool {
        self.pinned.contains(&id)
    }

    /// The preview tab, if the pane has one.
    pub(super) fn preview(&self) -> Option<&PaneItem> {
        let id = self.preview?;
        self.tabs.iter().find(|t| t.entity_id() == id)
    }

    pub(super) fn is_preview(&self, id: EntityId) -> bool {
        self.preview == Some(id)
    }

    /// Makes a tab the pane's preview tab (a pinned one never is); the one
    /// before, if any, becomes a tab like any other.
    pub(super) fn set_preview(&mut self, id: EntityId, cx: &mut Context<Self>) {
        if self.position(id).is_some() && !self.pinned.contains(&id) && self.preview != Some(id) {
            self.preview = Some(id);
            cx.notify();
        }
    }

    /// The tab stays: if it was the preview tab, it's a tab like any other now.
    pub(super) fn keep(&mut self, id: EntityId, cx: &mut Context<Self>) {
        if self.preview == Some(id) {
            self.preview = None;
            cx.notify();
        }
    }

    /// The pane's bounds in the last frame (empty before the first).
    pub(super) fn bounds(&self) -> Bounds<Pixels> {
        self.bounds.get()
    }

    /// Something is dragged over it (a file or a tab), which it shows.
    pub(super) fn has_drop(&self) -> bool {
        self.file_drop || self.tab_drop.is_some()
    }

    /// A drag ended (dropped elsewhere, cancelled): nothing is over it.
    pub(super) fn clear_drop(&mut self, cx: &mut Context<Self>) {
        self.set_file_drop(false, cx);
        self.set_tab_drop(None, cx);
    }

    /// Where a new tab goes: after the current one, but never among pinned ones.
    pub(super) fn next_slot(&self) -> usize {
        let pinned = self.tabs.iter().filter(|t| self.pinned.contains(&t.entity_id())).count();
        if self.tabs.is_empty() { 0 } else { (self.active + 1).max(pinned).min(self.tabs.len()) }
    }

    /// Adds a tab at `ix` (clamped; pinned tabs stay first) without making it
    /// current, and keeps its look from now on; returns where it went.
    pub(super) fn insert(&mut self, item: PaneItem, ix: usize, pinned: bool, cx: &mut Context<Self>) -> usize {
        let id = item.entity_id();
        self.looks.insert(id, item.look(cx));
        let observer = match &item {
            PaneItem::Editor(editor) => cx.observe(editor, |pane, editor, cx| pane.look_changed(&PaneItem::Editor(editor), cx)),
            PaneItem::Image(image) => cx.observe(image, |pane, image, cx| pane.look_changed(&PaneItem::Image(image), cx)),
            PaneItem::Preview(preview) => cx.observe(preview, |pane, preview, cx| pane.look_changed(&PaneItem::Preview(preview), cx)),
            PaneItem::Diff(diff) => cx.observe(diff, |pane, diff, cx| pane.look_changed(&PaneItem::Diff(diff), cx)),
            PaneItem::Excerpts(view) => cx.observe(view, |pane, view, cx| pane.look_changed(&PaneItem::Excerpts(view), cx)),
            PaneItem::Agent(view) => cx.observe(view, |pane, view, cx| pane.look_changed(&PaneItem::Agent(view), cx)),
            PaneItem::Map(map) => cx.observe(map, |pane, map, cx| pane.look_changed(&PaneItem::Map(map), cx)),
        };
        self.observers.insert(id, observer);
        let current = self.tabs.get(self.active).cloned();
        self.tabs.insert(ix.min(self.tabs.len()), item);
        if pinned {
            self.pinned.insert(id);
        }
        // The current tab stays current.
        if let Some(current) = current {
            self.active = self.tabs.iter().position(|t| *t == current).unwrap_or(0);
        }
        self.keep_pinned_first();
        cx.notify();
        self.position(id).unwrap_or(0)
    }

    /// Takes a tab out; returns whether it was pinned. When it was the
    /// current tab, the one after it takes over (the one before, if it was
    /// the last).
    pub(super) fn remove(&mut self, id: EntityId, cx: &mut Context<Self>) -> Option<bool> {
        let ix = self.position(id)?;
        self.tabs.remove(ix);
        if ix < self.active || self.active >= self.tabs.len() {
            self.active = self.active.saturating_sub(1);
        }
        self.looks.remove(&id);
        self.observers.remove(&id);
        if self.preview == Some(id) {
            self.preview = None;
        }
        cx.notify();
        Some(self.pinned.remove(&id))
    }

    pub(super) fn set_active(&mut self, ix: usize, cx: &mut Context<Self>) {
        let ix = ix.min(self.tabs.len().saturating_sub(1));
        if ix != self.active {
            self.active = ix;
            cx.notify();
        }
    }

    pub(super) fn toggle_pin(&mut self, id: EntityId, cx: &mut Context<Self>) {
        if !self.pinned.remove(&id) {
            self.pinned.insert(id);
            // A pinned tab is meant to stay.
            self.keep(id, cx);
        }
        self.keep_pinned_first();
        cx.notify();
    }

    /// What the pane shows of the workspace; redrawn only when it changed.
    pub(super) fn set_chrome(&mut self, chrome: PaneChrome, cx: &mut Context<Self>) {
        if self.chrome != chrome {
            self.chrome = chrome;
            cx.notify();
        }
    }

    /// Git's paths for the tab names' colors; redrawn only for new ones.
    pub(super) fn set_git(&mut self, git: Arc<HashMap<PathBuf, git::Change>>, ignored: Arc<HashSet<PathBuf>>, cx: &mut Context<Self>) {
        if !Arc::ptr_eq(&self.git, &git) || !Arc::ptr_eq(&self.git_ignored, &ignored) {
            (self.git, self.git_ignored) = (git, ignored);
            cx.notify();
        }
    }

    /// The Git change of a tab's file, or whether Git ignores it (a folder
    /// it's in, too).
    fn git_look(&self, path: Option<&Path>) -> (Option<git::Change>, bool) {
        let Some(path) = path else { return (None, false) };
        let change = self.git.get(path).copied();
        let ignored = change.is_none() && !self.git_ignored.is_empty() && path.ancestors().any(|p| self.git_ignored.contains(p));
        (change, ignored)
    }

    pub(super) fn set_file_drop(&mut self, over: bool, cx: &mut Context<Self>) {
        if self.file_drop != over {
            self.file_drop = over;
            cx.notify();
        }
    }

    fn set_tab_drop(&mut self, zone: Option<DropZone>, cx: &mut Context<Self>) {
        if self.tab_drop != zone {
            self.tab_drop = zone;
            cx.notify();
        }
    }

    /// Where `dragged`, at `at` over content of these `bounds`, would land:
    /// near an edge, a new pane on that side (when the pane has room for one,
    /// and the tab isn't the pane's only one); else this pane.
    fn drop_zone(&self, bounds: Bounds<Pixels>, at: gpui::Point<Pixels>, dragged: &DraggedTab, gap: f32) -> Option<DropZone> {
        if !bounds.contains(&at) || bounds.size.width <= px(0.) || bounds.size.height <= px(0.) {
            return None;
        }
        let alone = self.tabs.len() == 1 && self.position(dragged.item.entity_id()).is_some();
        let (x, y) = ((at.x - bounds.left()) / bounds.size.width, (at.y - bounds.top()) / bounds.size.height);
        let (distance, side) =
            [(x, Side::Left), (1. - x, Side::Right), (y, Side::Up), (1. - y, Side::Down)].into_iter().min_by(|a, b| a.0.total_cmp(&b.0))?;
        Some(if distance < EDGE_ZONE && !alone && can_split(self.bounds(), side, gap) { DropZone::Side(side) } else { DropZone::Middle })
    }

    /// Pinned tabs first, in their order; the current tab stays current.
    fn keep_pinned_first(&mut self) {
        let current = self.tabs.get(self.active).cloned();
        let pinned = &self.pinned;
        self.tabs.sort_by_key(|t| !pinned.contains(&t.entity_id()));
        if let Some(current) = current {
            self.active = self.tabs.iter().position(|t| *t == current).unwrap_or(0);
        }
    }

    /// A tab's item changed: the pane redraws only if its tab looks different.
    fn look_changed(&mut self, item: &PaneItem, cx: &mut Context<Self>) {
        let look = item.look(cx);
        // An edit keeps a preview tab: the next click in the tree won't take it away.
        if look.dirty {
            self.keep(item.entity_id(), cx);
        }
        if self.looks.get(&item.entity_id()) != Some(&look) {
            self.looks.insert(item.entity_id(), look);
            cx.notify();
        }
    }

    /// The tabs, like a browser's: on the chrome above the island, the
    /// current one filled like the island and joined to it. `edge` is the
    /// island's border color, which the current tab continues.
    fn render_strip(&self, edge: Hsla, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let id = cx.entity_id();
        let mut theme = Theme::get(cx).clone();
        if self.file_drop && cx.has_active_drag() {
            theme.background = crate::ui::drop_lift(&theme).1.into();
        }
        let accent: Hsla = theme.accent.into();
        let looks: Vec<TabLook> =
            self.tabs.iter().map(|t| self.looks.get(&t.entity_id()).cloned().unwrap_or_else(|| t.look(cx))).collect();
        let names: Vec<String> = looks.iter().map(|l| l.title.clone()).collect();
        let name_widths = measure_tab_names(&names, window, &theme);
        let naturals: Vec<f32> = self
            .tabs
            .iter()
            .zip(&name_widths)
            .map(|(tab, (w, _))| (TAB_CHROME + w + if self.pinned.contains(&tab.entity_id()) { TAB_PIN } else { 0. }).ceil())
            .collect();
        // The strip's ends: clear of an island's corners, and of the title
        // bar's lead and trail when they sit over it.
        let bounds = self.bounds.get();
        let inset = tab_strip_inset(&theme);
        let (lead_end, trail_start) = self.chrome.title_ends;
        let left = self.chrome.left.unwrap_or(f32::from(bounds.left()));
        let lead = (lead_end + TITLE_END_GAP - left).max(inset).ceil();
        let trail = (f32::from(bounds.right()) - trail_start + TITLE_END_GAP).max(inset).ceil();
        // The room for tabs: the pane less the strip's ends (unknown before the first frame).
        let width = f32::from(bounds.size.width);
        let drag_room = if self.chrome.at_top { TAB_DRAG_ROOM } else { 0. };
        let available = if width > 0. { width - lead - trail - drag_room } else { f32::INFINITY };
        let slots = fit_tabs(&naturals, self.active, available);
        let visible: Vec<usize> = (0..slots.len()).filter(|&i| slots[i] != TabSlot::Hidden).collect();
        let hidden: Vec<PaneItem> = (0..slots.len()).filter(|&i| slots[i] == TabSlot::Hidden).map(|i| self.tabs[i].clone()).collect();
        let focused = self.chrome.active;
        div()
            .id("tabs")
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .map(|el| tab_strip(el, &theme))
            .flex()
            .flex_row()
            .items_end()
            // Clear of the island's rounded corners on both sides, so the first
            // and last tabs' feet sit on its straight top edge. Along the
            // window's top these ends move the window (below).
            .when(!self.chrome.at_top, |el| el.pl(px(inset)).pr(px(trail)))
            // No scrolling, which would cut the current tab's shape at the edge:
            // like a browser, tabs shrink to fit, down to their icon.
            .overflow_hidden()
            // Dropping on the strip's empty part moves the tab to the end.
            .on_drop(cx.listener(|_, dragged: &DraggedTab, _, cx| {
                cx.emit(PaneEvent::Drop { item: dragged.item.clone(), before: None });
            }))
            // ⌥-drag moves the window from anywhere on the strip, tabs included,
            // for when they leave little free space. Caught before the tabs
            // hear the press, so it neither activates nor drags one.
            .when(self.chrome.at_top && !cfg!(windows), |el| {
                el.capture_any_mouse_down(|event, window, cx| {
                    if event.button == MouseButton::Left && event.modifiers.alt && event.click_count == 1 {
                        cx.stop_propagation();
                        super::title_bar::move_window_with_pointer(window);
                    }
                })
            })
            // Along the window's top, the room above the tabs and before them
            // (under the title bar's lead too) moves the window.
            .when(self.chrome.at_top, |el| {
                el.child(window_drag_area("tabs-top").absolute().top_0().left_0().right_0().h(px(tab_strip_top(&theme))))
                    .child(window_drag_area("tabs-lead").flex_shrink_0().w(px(lead)))
            })
            .children(visible.iter().enumerate().map(|(pos, &ix)| {
                let item = &self.tabs[ix];
                let slot = slots[ix];
                let look = &looks[ix];
                let active = ix == self.active;
                let next = visible.get(pos + 1).copied();
                // Separators only between two tabs that sit on the chrome.
                let separator = !active && next.is_some_and(|n| n != self.active);
                let after_active = pos > 0 && visible[pos - 1] == self.active;
                let icon_only = matches!(slot, TabSlot::Icon(_));
                let pinned = self.pinned.contains(&item.entity_id());
                let preview = self.preview == Some(item.entity_id());
                let (dirty, errors) = (look.dirty, look.errors);
                let icon = match &look.icon {
                    TabIcon::File(path) => file_icon(path, px(15.), &theme).into_any_element(),
                    TabIcon::Ui(icon) => icon_el(*icon, px(14.), theme.accent.into()).into_any_element(),
                };
                let name = names[ix].clone();
                let shown_name = tab_label(&name, slot, naturals[ix], name_widths[ix]);
                // Colored by Git as in the tree; otherwise the current tab of the
                // focused pane stands out.
                let (change, ignored) = self.git_look(look.path.as_deref());
                let git_color: Option<Hsla> = match change {
                    Some(change) => Some(change_color(&theme, change)),
                    None => ignored.then(|| theme.text_dim.into()),
                };
                let name_color: Hsla =
                    git_color.unwrap_or_else(|| if active && focused { theme.text.into() } else { theme.text_muted.into() });
                // Group names are looked up window-wide: the pane's id keeps them apart.
                let group = SharedString::from(format!("tab-{id}-{ix}"));
                let (for_close, for_menu, for_drag, for_unpin, for_close_button, for_keep) =
                    (item.clone(), item.clone(), item.clone(), item.clone(), item.clone(), item.clone());
                div()
                    .id(SharedString::from(format!("tab-{ix}")))
                    .group(group.clone())
                    .relative()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .h_full()
                    .flex_shrink_0()
                    .map(|el| tab_slot_width(el, slot, naturals[ix]))
                    .cursor_pointer()
                    .map(|el| tab_shape(el, active, after_active, separator, group.clone(), edge, &theme))
                    // The full path, as Zed shows it; an untitled tab's name
                    // only when the tab doesn't show it whole.
                    .when_some(
                        look.path
                            .as_deref()
                            .map(|path| {
                                let path = crate::clone_dialog::display_path(path);
                                match change {
                                    Some(change) => format!("{path} · {}", change.label()),
                                    None => path,
                                }
                            })
                            .or_else(|| (icon_only || shown_name != name).then(|| name.clone())),
                        |el, tip| el.when(!self.chrome.menu_open, |el| el.tooltip(move |_, cx| tooltip_view(tip.clone(), cx))),
                    )
                    .on_click(cx.listener(move |_, event: &ClickEvent, _, cx| {
                        cx.emit(PaneEvent::Activate(ix));
                        // A double click keeps a preview tab.
                        if preview && event.click_count() > 1 {
                            cx.emit(PaneEvent::Tab(TabAction::KeepOpen, for_keep.clone()));
                        }
                    }))
                    .on_mouse_down(
                        MouseButton::Middle,
                        cx.listener(move |_, _, _, cx| cx.emit(PaneEvent::Tab(TabAction::Close, for_close.clone()))),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |_, event: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            cx.emit(PaneEvent::Menu { item: for_menu.clone(), position: event.position });
                        }),
                    )
                    .on_drag(DraggedTab { item: for_drag, name: name.clone().into() }, |tab, _, _, cx| {
                        cx.new(|_| DragLabel(tab.name.clone()))
                    })
                    // A drop lands before this tab; the accent edge shows where.
                    .drag_over::<DraggedTab>(move |style, _, _, _| style.border_l_2().border_color(accent))
                    .on_drop(cx.listener(move |_, dragged: &DraggedTab, _, cx| {
                        cx.stop_propagation();
                        cx.emit(PaneEvent::Drop { item: dragged.item.clone(), before: Some(ix) });
                    }))
                    .child(tab_icon(icon, dirty, active, group.clone(), &theme))
                    .when(!icon_only, |el| {
                        el.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_color(name_color)
                                .when(active, |el| el.font_weight(FontWeight::MEDIUM))
                                .when(preview, |el| el.italic())
                                .when(!active && git_color.is_none(), |el| el.group_hover(group.clone(), |s| s.text_color(theme.text)))
                                // Errors underline the name, as JetBrains does,
                                // whatever color Git gives it.
                                .when(errors, |el| el.text_decoration_1().text_decoration_wavy().text_decoration_color(theme.error))
                                .child(shown_name),
                        )
                    })
                    // A pinned tab's pin, which unpins it, keeps its room.
                    .when(pinned && !icon_only, |el| {
                        el.child(
                            div()
                                .id(SharedString::from(format!("unpin-{ix}")))
                                .flex_shrink_0()
                                // Its icon as far from the edge as the tab's icon is.
                                .mr(px(-3.))
                                .size(px(18.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(5.))
                                .hover_bg(theme.active)
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.stop_propagation();
                                    cx.emit(PaneEvent::Tab(TabAction::TogglePin, for_unpin.clone()));
                                }))
                                .child(icon_el(Icon::Pin, px(12.), theme.text_muted.into())),
                        )
                    })
                    .when(!pinned && !icon_only, |el| {
                        el.child(tab_close(
                            group.clone(),
                            active,
                            &theme,
                            div().id(SharedString::from(format!("close-{ix}"))).on_click(cx.listener(move |_, _, _, cx| {
                                cx.stop_propagation();
                                cx.emit(PaneEvent::Tab(TabAction::Close, for_close_button.clone()));
                            })),
                        ))
                    })
            }))
            // The tabs that don't fit, in a menu.
            .when(!hidden.is_empty(), |el| {
                let count = hidden.len();
                el.child(
                    div()
                        .id("tabs-overflow")
                        .flex()
                        .flex_shrink_0()
                        .items_center()
                        .justify_center()
                        .gap_1()
                        .w(px(TAB_OVERFLOW_WIDTH - 8.))
                        .h(px(24.))
                        .ml_1()
                        .mb(px(strip_button_margin(&theme)))
                        .rounded(px(8.))
                        .cursor_pointer()
                        .text_size(px(12.))
                        .text_color(theme.text_muted)
                        .hover_bg(theme.hover)
                        .hover(|s| s.text_color(theme.text))
                        .tooltip(move |_, cx| tooltip_view(format!("{count} more tab{}", plural(count)), cx))
                        .on_click(cx.listener(move |_, event: &ClickEvent, _, cx| {
                            cx.emit(PaneEvent::Overflow { items: hidden.clone(), position: event.position() });
                        }))
                        .child("⋯")
                        .child(count.to_string()),
                )
            })
            // Along the window's top, the free space after the tabs moves the window.
            .when(self.chrome.at_top, |el| {
                el.child(window_drag_area("tabs-free").flex_1().min_w_0().when(cfg!(windows), |el| {
                    el.on_drop(cx.listener(|_, dragged: &DraggedTab, _, cx| {
                        cx.emit(PaneEvent::Drop { item: dragged.item.clone(), before: None });
                    }))
                }))
                .child(window_drag_area("tabs-trail").flex_shrink_0().w(px(trail)))
            })
    }

    /// Under the tabs: the file's folders and name, then (in text) the
    /// definitions around the caret; clicking one goes to it. A diff's own
    /// header names its file.
    fn render_breadcrumbs(&self, item: &PaneItem, cx: &mut Context<Self>) -> Option<AnyElement> {
        let path = item.path(cx).filter(|_| item.diff().is_none())?;
        let symbols = item.editor().map(|editor| editor.update(cx, |e, cx| e.breadcrumbs(cx)));
        let theme = Theme::get(cx).clone();
        let project = self.chrome.project.as_ref();
        let inside = project.is_some_and(|p| p.contains(&path));
        let rel = display_rel(project, &path);
        let mut parts: Vec<String> = rel.split(['/', '\\']).map(str::to_string).collect();
        let file = parts.pop().unwrap_or_default();
        // A file outside the project: its folder is enough context.
        if !inside {
            parts = parts.pop().into_iter().collect();
        }
        let chevron = || icon_el(Icon::ChevronRight, px(11.), theme.text_dim.into());
        let mut row = div()
            .flex()
            .items_center()
            .gap_1()
            .flex_shrink_0()
            .h(px(24.))
            .px_3()
            .overflow_hidden()
            .whitespace_nowrap()
            .bg(theme.background)
            .text_size(px(12.))
            .text_color(theme.text_dim);
        for part in parts {
            row = row.child(div().flex_shrink_0().child(part)).child(chevron());
        }
        row = row.child(
            div()
                .flex()
                .items_center()
                .gap_1()
                .flex_shrink_0()
                .text_color(theme.text_muted)
                .child(file_icon(&path, px(13.), &theme))
                .child(file),
        );
        let symbols = symbols.unwrap_or_default();
        let last = symbols.len().saturating_sub(1);
        for (ix, crumb) in symbols.into_iter().enumerate() {
            let Some(editor) = item.editor().cloned() else { break };
            let offset = crumb.offset;
            // Colored like the names in the code; plain ones as before.
            let color: Hsla = match crumb.highlight {
                Some(h) => theme.highlight_color(h),
                None if ix == last => theme.text.into(),
                None => theme.text_muted.into(),
            };
            row = row.child(chevron()).child(
                div()
                    .id(("breadcrumb", ix))
                    .flex_shrink_0()
                    .px_1()
                    .rounded(px(4.))
                    .cursor_pointer()
                    .text_color(color)
                    .hover_bg(theme.hover)
                    .on_click(move |_, window, cx| {
                        editor.update(cx, |e, cx| e.jump(offset, window, cx));
                        window.focus(&editor.focus_handle(cx), cx);
                    })
                    .child(crumb.name),
            );
        }
        Some(row.into_any_element())
    }
}

impl Render for Pane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let item = self.tabs.get(self.active).cloned();
        let content: AnyElement = match &item {
            Some(item) => cached_view(item.view()).into_any_element(),
            // An empty pane among others (a lone one shows the workspace's welcome instead).
            None => div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_1()
                .bg(theme.background)
                .text_color(theme.text_dim)
                .child("No open files")
                .child(div().text_size(px(12.)).child("Open a file, or drag a tab here"))
                .into_any_element(),
        };
        // With splits, the pane that has the keyboard is outlined (its current tab too).
        let edge: Hsla = if self.chrome.outlined { crate::ui::focused_edge(&theme) } else { crate::ui::island_edge(&theme) };
        // Find works in text.
        let find_bar = self.chrome.find_bar.clone().filter(|_| item.as_ref().is_some_and(|t| t.editor().is_some()));
        let island = area(&theme)
            .flex_1()
            .min_w_0()
            .min_h_0()
            .border_color(edge)
            .when_some(item.clone().filter(|_| !self.chrome.zen), |el, item| el.children(self.render_breadcrumbs(&item, cx)))
            .children(find_bar)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    // Clicking into a pane makes it the current one.
                    .capture_any_mouse_down(cx.listener(|pane, _, _, cx| {
                        if !pane.chrome.active {
                            cx.emit(PaneEvent::Focus);
                        }
                    }))
                    // A tab dropped in the middle joins the pane; near an edge, it
                    // splits the pane there.
                    .on_drag_move(cx.listener(|pane, ev: &gpui::DragMoveEvent<DraggedTab>, _, cx| {
                        let zone = pane.drop_zone(ev.bounds, ev.event.position, ev.drag(cx), layout_gap(Theme::get(cx)));
                        pane.set_tab_drop(zone, cx);
                    }))
                    .on_drop(cx.listener(|pane, dragged: &DraggedTab, _, cx| {
                        let item = dragged.item.clone();
                        match pane.tab_drop.take() {
                            Some(DropZone::Side(side)) => cx.emit(PaneEvent::DropSplit { item, side }),
                            _ => cx.emit(PaneEvent::Drop { item, before: None }),
                        }
                        cx.notify();
                    }))
                    .child(content)
                    // GPUI refreshes the window on every move of a drag, so this
                    // follows the pointer though the pane is a cached view.
                    .children(self.tab_drop.filter(|_| cx.has_active_drag()).map(|zone| drop_zone_overlay(zone, &theme))),
            );
        let bounds = self.bounds.clone();
        let drop_group = SharedString::from(format!("pane-drop-{}", cx.entity_id()));
        // Over an agent session, files (and folders) dropped go to its prompt.
        let attach = item.as_ref().is_some_and(|item| item.agent().is_some());
        div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .child(gpui::canvas(move |b, window, _| track_bounds(&bounds, b, window), |_, _, _, _| {}).absolute().size_full())
            // The tab strip's room on the chrome (kept without tabs too, so the
            // island lines up with the sidebar's). Empty along the window's top,
            // it moves the window; with tabs, their strip's free space does.
            .map(|el| {
                if (self.tabs.is_empty() || self.chrome.hide_tabs) && self.chrome.at_top {
                    el.child(tab_room(window_drag_area("tabs-room"), &theme))
                } else {
                    el.child(tab_room(div(), &theme))
                }
            })
            .child(island)
            // After the island, so the current tab paints over its top border.
            .when(!self.tabs.is_empty() && !self.chrome.hide_tabs, |el| el.child(self.render_strip(edge, window, cx)))
            // Finder files, and files dragged from the file tree, dropped anywhere
            // over the pane (tabs included) open in it, or go to the prompt of
            // the agent session it shows.
            .group(drop_group.clone())
            .on_drag_move(cx.listener(|pane, ev: &gpui::DragMoveEvent<gpui::ExternalPaths>, _, cx| {
                pane.set_file_drop(ev.bounds.contains(&ev.event.position), cx)
            }))
            .on_drag_move(cx.listener(move |pane, ev: &gpui::DragMoveEvent<crate::project_tree::DraggedEntry>, _, cx| {
                let over = ev.bounds.contains(&ev.event.position) && (attach || !ev.drag(cx).path.is_dir_on_host());
                pane.set_file_drop(over, cx)
            }))
            .child(
                file_drop_overlay(drop_group, &theme, attach)
                    .on_drop(cx.listener(move |pane, paths: &gpui::ExternalPaths, _, cx| {
                        cx.stop_propagation();
                        pane.set_file_drop(false, cx);
                        let paths = paths.paths().to_vec();
                        cx.emit(if attach { PaneEvent::AttachPaths(paths) } else { PaneEvent::OpenPaths(paths) });
                    }))
                    .on_drop(cx.listener(move |pane, entry: &crate::project_tree::DraggedEntry, _, cx| {
                        cx.stop_propagation();
                        pane.set_file_drop(false, cx);
                        cx.emit(if attach { PaneEvent::AttachPaths(vec![entry.path.clone()]) } else { PaneEvent::OpenPath(entry.path.clone()) });
                    })),
            )
    }
}

/// The part of a pane's content a dragged tab would land in: all of it, or
/// the half a new pane on that side would take.
fn drop_zone_overlay(zone: DropZone, theme: &Theme) -> Div {
    let inset = px(4.);
    let overlay = div().absolute().top(inset).bottom(inset).left(inset).right(inset).rounded(px(8.)).bg(theme.accent_soft);
    match zone {
        DropZone::Middle => overlay,
        DropZone::Side(Side::Left) => overlay.right(relative(0.5)),
        DropZone::Side(Side::Right) => overlay.left(relative(0.5)),
        DropZone::Side(Side::Up) => overlay.bottom(relative(0.5)),
        DropZone::Side(Side::Down) => overlay.top(relative(0.5)),
    }
}

/// "Drop to open" over a pane while files from Finder or the tree are dragged
/// over it (the `group` the pane's root names), or "Drop to attach" over an
/// agent session (`attach`). GPUI shows it by its drag-over styles, so
/// there's no state to go stale; being a drop target gives it the hitbox GPUI
/// needs to apply them, and hidden it takes no events. Callers add the drop
/// listeners.
pub(super) fn file_drop_overlay(group: SharedString, theme: &Theme, attach: bool) -> Div {
    let (icon, label) = if attach { (Icon::Plus, "Drop to attach to the prompt") } else { (Icon::FileCode, "Drop to open") };
    div()
        .invisible()
        .group_drag_over::<gpui::ExternalPaths>(group.clone(), |s| s.visible())
        .group_drag_over::<crate::project_tree::DraggedEntry>(group, |s| s.visible())
        // A tree folder isn't opened by dropping it here (an agent's prompt
        // takes one: it's named there).
        .can_drop(move |dragged, _, _| attach || dragged.downcast_ref::<crate::project_tree::DraggedEntry>().is_none_or(|entry| !entry.path.is_dir_on_host()))
        .absolute()
        .inset_0()
        .child(
            // The island lights up a little (inside its outline, below the
            // tab strip's room); no frame of its own.
            div()
                .absolute()
                .top(px(TAB_STRIP_HEIGHT))
                .left(px(crate::ui::area_border(theme)))
                .right(px(crate::ui::area_border(theme)))
                .bottom(px(crate::ui::area_border(theme)))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px((crate::ui::area_radius(theme) - 1.).max(0.)))
                .bg(crate::ui::drop_lift(theme).0)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_3()
                        .py_1p5()
                        .rounded(px(8.))
                        .bg(theme.elevated)
                        .border_1()
                        .border_color(theme.border)
                        .shadow(soft_shadow(theme, 2))
                        .text_color(theme.text)
                        .child(icon_el(icon, px(15.), theme.accent.into()))
                        .child(label),
                ),
        )
}
