//! A right-click menu: icons, shortcut hints, separators, section headers
//! and submenus, navigable with the keyboard. Emits the chosen item's index.
//!
//! Entries are one flat list, so a chosen index means the same thing at
//! every level: a [`MenuEntry::Submenu`] holds the `len` entries after it,
//! shown beside its row while it's open. Submenus go one level deep.

use std::{cell::Cell, collections::HashMap, ops::Range, rc::Rc, time::Duration};

use gpui::{
    AnyElement, App, Bounds, Context, Anchor, Div, EventEmitter, FocusHandle, Focusable, FontWeight, Hsla, IntoElement,
    MouseButton, MouseMoveEvent, Pixels, Point, Render, SharedString, Task, Window, canvas, div, point, prelude::*, px,
};

use crate::{
    assets::Icon,
    editor::{Cancel, MoveDown, MoveLeft, MoveRight, MoveUp, Newline},
    theme::Theme,
    ui::{HoverFill, icon_el},
};

pub enum MenuEntry {
    Item {
        label: SharedString,
        icon: Option<Icon>,
        shortcut: Option<SharedString>,
        danger: bool,
        /// A line under the label, smaller (what a choice means).
        detail: Option<SharedString>,
        /// A check at the row's end: a setting that's on.
        checked: bool,
        /// Buttons at the row's end, shown while it's selected (the run
        /// widget's ▶ and 🐞): each emits [`ContextMenuEvent::ChoseButton`].
        buttons: Vec<(Icon, Option<Hsla>)>,
    },
    /// A row that opens the `len` entries after it beside it. Use
    /// [`MenuBuilder::submenu`], which keeps `len` right.
    Submenu { label: SharedString, icon: Option<Icon>, len: usize },
    Header(SharedString),
    Separator,
}

impl MenuEntry {
    pub fn item(label: impl Into<SharedString>, icon: Icon) -> Self {
        MenuEntry::Item { label: label.into(), icon: Some(icon), shortcut: None, danger: false, detail: None, checked: false, buttons: Vec::new() }
    }

    /// An item without an icon (its column stays reserved for alignment).
    pub fn text(label: impl Into<SharedString>) -> Self {
        MenuEntry::Item { label: label.into(), icon: None, shortcut: None, danger: false, detail: None, checked: false, buttons: Vec::new() }
    }

    pub fn shortcut(mut self, keys: Option<String>) -> Self {
        if let MenuEntry::Item { shortcut, .. } = &mut self {
            *shortcut = keys.map(Into::into);
        }
        self
    }

    /// Dim text at the row's end, where a shortcut goes (a file's name).
    pub fn hint(mut self, text: Option<impl Into<SharedString>>) -> Self {
        if let MenuEntry::Item { shortcut, .. } = &mut self {
            *shortcut = text.map(Into::into);
        }
        self
    }

    /// A button at the row's end, in `tint` (else muted).
    pub fn button(mut self, icon: Icon, tint: Option<Hsla>) -> Self {
        if let MenuEntry::Item { buttons, .. } = &mut self {
            buttons.push((icon, tint));
        }
        self
    }

    pub fn detail(mut self, text: Option<impl Into<SharedString>>) -> Self {
        if let MenuEntry::Item { detail, .. } = &mut self {
            *detail = text.map(Into::into);
        }
        self
    }

    /// A check at the end of the row while `on`.
    pub fn checked(mut self, on: bool) -> Self {
        if let MenuEntry::Item { checked, .. } = &mut self {
            *checked = on;
        }
        self
    }

    pub fn danger(mut self) -> Self {
        if let MenuEntry::Item { danger, .. } = &mut self {
            *danger = true;
        }
        self
    }

    /// A row the keyboard and pointer can land on.
    fn is_selectable(&self) -> bool {
        matches!(self, MenuEntry::Item { .. } | MenuEntry::Submenu { .. })
    }
}

/// Builds a menu's entries with what each one does, side by side, so a
/// chosen index finds its action.
pub struct MenuBuilder<A> {
    entries: Vec<MenuEntry>,
    actions: Vec<Option<A>>,
}

impl<A> Default for MenuBuilder<A> {
    fn default() -> Self {
        Self { entries: Vec::new(), actions: Vec::new() }
    }
}

impl<A> MenuBuilder<A> {
    /// How many entries it has so far.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn add(&mut self, entry: MenuEntry, action: Option<A>) {
        self.entries.push(entry);
        self.actions.push(action);
    }

    /// A separator, unless the menu is empty or already ends with one.
    pub fn separator(&mut self) {
        if self.entries.last().is_some_and(|e| !matches!(e, MenuEntry::Separator)) {
            self.add(MenuEntry::Separator, None);
        }
    }

    /// A new section under a header: a separator, then `label`. A section
    /// left without items loses its header (`finish`).
    pub fn section(&mut self, label: impl Into<SharedString>) {
        self.separator();
        self.add(MenuEntry::Header(label.into()), None);
    }

    /// A submenu of `children`. With one item it's just that item, and with
    /// none nothing: a submenu of one is a click for nothing. A submenu
    /// inside `children` is left out with its items, as submenus go one
    /// level deep.
    pub fn submenu(&mut self, label: impl Into<SharedString>, icon: Option<Icon>, children: Vec<(MenuEntry, Option<A>)>) {
        let mut skip = 0;
        let mut children: Vec<(MenuEntry, Option<A>)> = children
            .into_iter()
            .filter(|(entry, _)| {
                if skip > 0 {
                    skip -= 1;
                    return false;
                }
                if let MenuEntry::Submenu { len, .. } = entry {
                    skip = *len;
                    return false;
                }
                true
            })
            .collect();
        // No separator at either end of it.
        while children.first().is_some_and(|(e, _)| matches!(e, MenuEntry::Separator)) {
            children.remove(0);
        }
        while children.last().is_some_and(|(e, _)| matches!(e, MenuEntry::Separator)) {
            children.pop();
        }
        match children.iter().filter(|(e, _)| e.is_selectable()).count() {
            0 => {}
            1 => {
                if let Some((entry, action)) = children.into_iter().find(|(e, _)| e.is_selectable()) {
                    self.add(entry, action);
                }
            }
            _ => {
                self.add(MenuEntry::Submenu { label: label.into(), icon, len: children.len() }, None);
                for (entry, action) in children {
                    self.add(entry, action);
                }
            }
        }
    }

    /// The entries and their actions, without the headers of empty
    /// sections and without separators at either end or two in a row.
    pub fn finish(self) -> (Vec<MenuEntry>, Vec<Option<A>>) {
        let top = top_level(&self.entries);
        let mut keep = vec![true; self.entries.len()];
        // A header with no item before the next section.
        for (pos, &ix) in top.iter().enumerate() {
            if matches!(self.entries[ix], MenuEntry::Header(_)) {
                let has_item = top[pos + 1..]
                    .iter()
                    .take_while(|&&i| !matches!(self.entries[i], MenuEntry::Header(_) | MenuEntry::Separator))
                    .any(|&i| self.entries[i].is_selectable());
                keep[ix] = has_item;
            }
        }
        // Separators where a section was dropped: at the ends, or doubled.
        let mut last_kept: Option<usize> = None;
        for &ix in &top {
            if !keep[ix] {
                continue;
            }
            if matches!(self.entries[ix], MenuEntry::Separator)
                && last_kept.is_none_or(|l| matches!(self.entries[l], MenuEntry::Separator))
            {
                keep[ix] = false;
                continue;
            }
            last_kept = Some(ix);
        }
        if let Some(l) = last_kept.filter(|&l| matches!(self.entries[l], MenuEntry::Separator)) {
            keep[l] = false;
        }
        self.entries
            .into_iter()
            .zip(self.actions)
            .zip(keep)
            .filter_map(|(pair, kept)| kept.then_some(pair))
            .unzip()
    }
}

/// The entries a submenu at `ix` holds (empty for anything else).
fn children(entries: &[MenuEntry], ix: usize) -> Range<usize> {
    match entries.get(ix) {
        Some(MenuEntry::Submenu { len, .. }) => ix + 1..(ix + 1 + len).min(entries.len()),
        _ => ix + 1..ix + 1,
    }
}

/// The top level's entries: each submenu's row, without what it holds.
fn top_level(entries: &[MenuEntry]) -> Vec<usize> {
    let mut out = Vec::new();
    let mut ix = 0;
    while ix < entries.len() {
        out.push(ix);
        ix = children(entries, ix).end.max(ix + 1);
    }
    out
}

/// The submenu holding the entry at `ix`, if it's in one.
fn parent_of(entries: &[MenuEntry], ix: usize) -> Option<usize> {
    top_level(entries).into_iter().find(|&top| children(entries, top).contains(&ix))
}

/// The rows to step through from `selected`: its submenu's, else the top
/// level's.
fn step_scope(entries: &[MenuEntry], selected: Option<usize>) -> Vec<usize> {
    let rows: Vec<usize> = match selected.and_then(|s| parent_of(entries, s)) {
        Some(parent) => children(entries, parent).collect(),
        None => top_level(entries),
    };
    rows.into_iter().filter(|&i| entries[i].is_selectable()).collect()
}

/// The row after (or before) `selected` among `rows`, wrapping around.
fn step_from(rows: &[usize], selected: Option<usize>, forward: bool) -> Option<usize> {
    if rows.is_empty() {
        return None;
    }
    let pos = selected.and_then(|s| rows.iter().position(|&i| i == s));
    let next = match (pos, forward) {
        (None, true) => 0,
        (None, false) => rows.len() - 1,
        (Some(p), true) => (p + 1) % rows.len(),
        (Some(p), false) => (p + rows.len() - 1) % rows.len(),
    };
    Some(rows[next])
}

pub enum ContextMenuEvent {
    /// Index into the entries passed to [`ContextMenu::new`].
    Chose(usize),
    /// An item's button: the item's index, and which of its buttons.
    ChoseButton(usize, usize),
    Dismissed,
    /// ← (false) or → (true): a menu bar's menu opens its neighbor.
    Neighbor(bool),
}

pub struct ContextMenu {
    entries: Vec<MenuEntry>,
    selected: Option<usize>,
    /// The submenu shown beside its row.
    open: Option<usize>,
    /// A move onto another row while a submenu is open, applied after a
    /// moment: on the way to the submenu the pointer may cross other rows.
    pending: Option<(usize, Task<()>)>,
    /// Where the pointer was last over the menu, to tell a move toward the
    /// open submenu from a move along the menu.
    pointer: Option<Point<Pixels>>,
    /// Where things were last drawn, to put the submenu beside its row: the
    /// menu, the submenus' rows, and the open submenu's size.
    drawn: Rc<Drawn>,
    /// The open submenu's scroll, when it's taller than the window.
    submenu_scroll: gpui::ScrollHandle,
    focus_handle: FocusHandle,
}

#[derive(Default)]
struct Drawn {
    menu: Cell<Option<Bounds<Pixels>>>,
    rows: Cell<Option<HashMap<usize, Bounds<Pixels>>>>,
    submenu: Cell<Option<Bounds<Pixels>>>,
}

impl Drawn {
    fn row(&self, ix: usize) -> Option<Bounds<Pixels>> {
        let rows = self.rows.take();
        let bounds = rows.as_ref().and_then(|r| r.get(&ix).copied());
        self.rows.set(rows);
        bounds
    }

    fn set_row(&self, ix: usize, bounds: Bounds<Pixels>) {
        let mut rows = self.rows.take().unwrap_or_default();
        rows.insert(ix, bounds);
        self.rows.set(Some(rows));
    }
}

/// How long a move onto another row waits while it heads for the open
/// submenu: if it stops short of it, the row it's on wins then.
const SUBMENU_GRACE: Duration = Duration::from_millis(250);
/// Between a menu and its submenu, and from the window's edges.
const SUBMENU_GAP: f32 = 2.;
const WINDOW_MARGIN: f32 = 8.;

/// Whether a move from `from` to `to` heads into `submenu`: `to` is in the
/// triangle from `from` to the submenu's near edge (a little taller than
/// it), as JetBrains' and macOS' menus judge it. Moves along the menu, or
/// away from the submenu, switch rows at once.
fn heads_into(from: Point<Pixels>, to: Point<Pixels>, submenu: Bounds<Pixels>) -> bool {
    let near_x = if submenu.left() >= from.x {
        submenu.left()
    } else if submenu.right() <= from.x {
        submenu.right()
    } else {
        return false;
    };
    let slack = px(12.);
    let (a, b, c) = (from, point(near_x, submenu.top() - slack), point(near_x, submenu.bottom() + slack));
    if to == from {
        return false;
    }
    let side = |p: Point<Pixels>, q: Point<Pixels>, r: Point<Pixels>| f32::from((q.x - p.x) * f32::from(r.y - p.y) - (q.y - p.y) * f32::from(r.x - p.x));
    let (d1, d2, d3) = (side(a, b, to), side(b, c, to), side(c, a, to));
    let negative = d1 < 0. || d2 < 0. || d3 < 0.;
    let positive = d1 > 0. || d2 > 0. || d3 > 0.;
    !(negative && positive)
}

/// Where a submenu goes: its corner at a point, beside the menu on the right
/// when it fits there, else on the left, else on the side with more room
/// (then moved into the window). `row` is the submenu's row, `menu` the
/// menu around it, `width` the submenu's (as last drawn, or a guess).
fn submenu_place(row: Bounds<Pixels>, menu: Bounds<Pixels>, width: Pixels, window_width: Pixels) -> (Anchor, gpui::Point<Pixels>) {
    let (gap, margin) = (px(SUBMENU_GAP), px(WINDOW_MARGIN));
    // The submenu's first row level with its row: its box's padding and border above it.
    let top = row.top() - px(5.);
    let right_x = menu.right() + gap;
    let left_x = menu.left() - gap;
    let room_right = window_width - margin - right_x;
    let room_left = left_x - margin;
    if room_right >= width || room_right >= room_left {
        (Anchor::TopLeft, point(right_x, top))
    } else {
        (Anchor::TopRight, point(left_x, top))
    }
}

impl EventEmitter<ContextMenuEvent> for ContextMenu {}

/// The menus made, while they're open (`menu_open`).
#[derive(Default)]
struct OpenMenus(Vec<gpui::WeakEntity<ContextMenu>>);

impl gpui::Global for OpenMenus {}

/// Whether a context menu is open. Tooltips built meanwhile are empty: GPUI
/// shows a tooltip by its element's bounds, even through the overlay a menu
/// lays over the window, so a button's would cover the menu it just opened
/// under the pointer.
pub fn menu_open(cx: &App) -> bool {
    cx.try_global::<OpenMenus>().is_some_and(|menus| menus.0.iter().any(|menu| menu.upgrade().is_some()))
}

impl ContextMenu {
    pub fn new(entries: Vec<MenuEntry>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);
        // Closed, a menu is dropped: `menu_open` needs no word of it.
        let me = cx.weak_entity();
        cx.update_default_global::<OpenMenus, _>(|menus, _| {
            menus.0.retain(|menu| menu.upgrade().is_some());
            menus.0.push(me);
        });
        Self { entries, selected: None, open: None, pending: None, pointer: None, drawn: Rc::default(), submenu_scroll: gpui::ScrollHandle::new(), focus_handle }
    }

    /// The pointer on a top-level row: selects it, opening its submenu (or
    /// closing the one open) at once, unless it's on its way into the open
    /// submenu: then it waits a moment, and reaching the submenu calls it off.
    fn hover_top(&mut self, ix: usize, position: Point<Pixels>, cx: &mut Context<Self>) {
        let from = self.pointer.replace(position);
        let open = self.is_submenu(ix).then_some(ix);
        let toward_submenu = self.open.is_some()
            && self.open != open
            && from.zip(self.drawn.submenu.get()).is_some_and(|(from, submenu)| heads_into(from, position, submenu));
        if toward_submenu {
            if self.pending.as_ref().is_some_and(|(p, _)| *p == ix) {
                return;
            }
            let task = cx.spawn(async move |this, cx| {
                cx.background_executor().timer(SUBMENU_GRACE).await;
                this.update(cx, |this, cx| this.select_top(ix, cx)).ok();
            });
            self.pending = Some((ix, task));
            return;
        }
        self.select_top(ix, cx);
    }

    /// The pointer off a top-level row: a wait to select it is called off,
    /// so a pointer leaving the menu on its way to the submenu selects
    /// nothing when the wait is over.
    fn leave_top(&mut self, ix: usize) {
        if self.pending.as_ref().is_some_and(|(p, _)| *p == ix) {
            self.pending = None;
        }
    }

    fn select_top(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.pending = None;
        let open = self.is_submenu(ix).then_some(ix);
        if self.selected != Some(ix) || self.open != open {
            if self.open != open {
                self.submenu_scroll.set_offset(point(px(0.), px(0.)));
            }
            self.selected = Some(ix);
            self.open = open;
            cx.notify();
        }
    }

    fn is_submenu(&self, ix: usize) -> bool {
        matches!(self.entries.get(ix), Some(MenuEntry::Submenu { .. }))
    }

    fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        let rows = step_scope(&self.entries, self.selected);
        let Some(next) = step_from(&rows, self.selected, forward) else { return };
        // Moving along the top level closes the submenu that was open.
        if parent_of(&self.entries, next).is_none() {
            self.open = None;
        }
        self.pending = None;
        self.selected = Some(next);
        // A long submenu scrolls to keep the row in view.
        if let Some(parent) = parent_of(&self.entries, next) {
            self.submenu_scroll.scroll_to_item(next - parent - 1);
        }
        cx.notify();
    }

    /// Opens the submenu at `ix`, its first row selected.
    fn enter_submenu(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.pending = None;
        if self.open != Some(ix) {
            self.submenu_scroll.set_offset(point(px(0.), px(0.)));
        }
        self.open = Some(ix);
        self.selected = children(&self.entries, ix).find(|&i| self.entries[i].is_selectable()).or(Some(ix));
        cx.notify();
    }

    /// Back from a submenu to its row.
    fn leave_submenu(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(open) = self.open.take() else { return false };
        self.pending = None;
        self.selected = Some(open);
        cx.notify();
        true
    }

    fn on_down(&mut self, _: &MoveDown, _: &mut Window, cx: &mut Context<Self>) {
        self.step(true, cx);
    }

    fn on_up(&mut self, _: &MoveUp, _: &mut Window, cx: &mut Context<Self>) {
        self.step(false, cx);
    }

    fn on_enter(&mut self, _: &Newline, _: &mut Window, cx: &mut Context<Self>) {
        match self.selected {
            Some(ix) if self.is_submenu(ix) => self.enter_submenu(ix, cx),
            Some(ix) => cx.emit(ContextMenuEvent::Chose(ix)),
            None => {}
        }
    }

    fn on_left(&mut self, _: &MoveLeft, _: &mut Window, cx: &mut Context<Self>) {
        let in_submenu = self.selected.is_some_and(|s| parent_of(&self.entries, s).is_some());
        if !(in_submenu && self.leave_submenu(cx)) {
            cx.emit(ContextMenuEvent::Neighbor(false));
        }
    }

    fn on_right(&mut self, _: &MoveRight, _: &mut Window, cx: &mut Context<Self>) {
        match self.selected {
            Some(ix) if self.is_submenu(ix) => self.enter_submenu(ix, cx),
            _ => cx.emit(ContextMenuEvent::Neighbor(true)),
        }
    }

    fn on_escape(&mut self, _: &Cancel, _: &mut Window, cx: &mut Context<Self>) {
        if !self.leave_submenu(cx) {
            cx.emit(ContextMenuEvent::Dismissed);
        }
    }

    /// A menu's (or submenu's) box.
    fn panel(theme: &Theme) -> Div {
        div()
            .min_w(px(196.))
            .p_1()
            .flex()
            .flex_col()
            .bg(theme.elevated)
            .border_1()
            .border_color(gpui::Hsla::from(theme.border).alpha(0.85))
            .rounded(px(10.))
            .shadow(crate::ui::soft_shadow(theme, 2))
            .text_size(px(12.5))
    }

    /// The open submenu, beside its row as it was last drawn (so not in the
    /// frame that opens it before its row was ever drawn; the row's hover
    /// draws again).
    fn render_submenu(&self, theme: &Theme, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let ix = self.open?;
        let row = self.drawn.row(ix)?;
        let menu = self.drawn.menu.get()?;
        // Until it's been drawn once, guess it's as wide as the menu.
        let width = self.drawn.submenu.get().map_or(menu.size.width, |s| s.size.width);
        let (corner, position) = submenu_place(row, menu, width, window.viewport_size().width);
        let rows: Vec<AnyElement> = children(&self.entries, ix).map(|i| self.render_entry(i, theme, cx)).collect();
        let drawn = self.drawn.clone();
        Some(
            gpui::anchored()
                .position(position)
                .anchor(corner)
                .snap_to_window_with_margin(px(WINDOW_MARGIN))
                .child(
                    Self::panel(theme)
                        // A long list (every configuration) scrolls.
                        .max_h(window.viewport_size().height - px(2. * WINDOW_MARGIN))
                        .occlude()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                        .child(
                            div()
                                .relative()
                                .min_h_0()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .id("submenu")
                                        .min_h_0()
                                        .flex()
                                        .flex_col()
                                        .overflow_y_scroll()
                                        .track_scroll(&self.submenu_scroll)
                                        .children(rows),
                                )
                                .child(crate::ui::scrollbar("submenu-scrollbar", &self.submenu_scroll, cx)),
                        )
                        .child(
                            canvas(move |bounds, _, _| drawn.submenu.set(Some(bounds)), |_, _, _, _| {})
                                .absolute()
                                .top_0()
                                .left_0()
                                .size_full(),
                        ),
                )
                .into_any_element(),
        )
    }

    /// A selectable row: the whole row (not just its text) is the hover and
    /// click target. Rows rely on the column's stretch alignment: inside a
    /// popover the menu's width isn't known up front, so `w_full()` would
    /// collapse to the label's width.
    fn row(ix: usize, theme: &Theme) -> crate::ui::Button {
        div().id(ix).relative().flex().gap(px(7.)).px(px(7.)).rounded(px(6.)).cursor_pointer().row_hover(theme.accent_soft)
    }

    fn render_entry(&self, ix: usize, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        match &self.entries[ix] {
            MenuEntry::Separator => div().my(px(3.)).mx_1().h(px(1.)).bg(theme.border_subtle).into_any_element(),
            MenuEntry::Header(label) => div()
                .px_2()
                .pt_1()
                .pb(px(2.))
                .text_size(px(10.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.text_dim)
                .child(label.to_uppercase())
                .into_any_element(),
            MenuEntry::Submenu { label, icon, .. } => {
                let open = self.open == Some(ix);
                let drawn = self.drawn.clone();
                let row = Self::row(ix, theme)
                    .items_center()
                    .h(px(24.))
                    .text_color(theme.text)
                    .when(open || self.selected == Some(ix), |el| el.bg(theme.accent_soft))
                    .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| this.hover_top(ix, event.position, cx)))
                    .on_hover(cx.listener(move |this, hovered: &bool, _, _| {
                        if !*hovered {
                            this.leave_top(ix);
                        }
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| this.select_top(ix, cx)))
                    .child(
                        div()
                            .w(px(14.))
                            .flex_shrink_0()
                            .when_some(*icon, |el, icon| el.child(icon_el(icon, px(13.), theme.text_muted.into()))),
                    )
                    .child(div().flex_1().child(label.clone()))
                    .child(div().pl_4().child(icon_el(Icon::ChevronRight, px(12.), theme.text_dim.into())))
                    // Where it's drawn, for its submenu (`render_submenu`).
                    .child(canvas(move |bounds, _, _| drawn.set_row(ix, bounds), |_, _, _, _| {}).absolute().top_0().left_0().size_full());
                div().flex().flex_col().child(row).into_any_element()
            }
            MenuEntry::Item { label, icon, shortcut, danger, detail, checked, buttons } => {
                let selected = self.selected == Some(ix);
                // On the selected row only; their room is kept on every row
                // so rows don't shift under the pointer.
                let shown_buttons: Vec<AnyElement> = if selected {
                    buttons
                        .iter()
                        .enumerate()
                        .map(|(b, (icon, tint))| {
                            div()
                                .id(("menu-button", ix * 8 + b))
                                .flex()
                                .items_center()
                                .justify_center()
                                .size(px(18.))
                                .rounded(px(4.))
                                .hover_bg(theme.hover)
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.stop_propagation();
                                    cx.emit(ContextMenuEvent::ChoseButton(ix, b));
                                }))
                                .child(icon_el(*icon, px(12.), tint.unwrap_or_else(|| theme.text_muted.into())))
                                .into_any_element()
                        })
                        .collect()
                } else {
                    Vec::new()
                };
                let in_submenu = parent_of(&self.entries, ix).is_some();
                let color: Hsla = if *danger { theme.error.into() } else { theme.text.into() };
                div()
                    .flex()
                    .flex_col()
                    .child(
                        Self::row(ix, theme)
                            // With a line under the label, the icon (a check) goes by the label.
                            .map(|el| if detail.is_some() { el.items_start().min_h(px(24.)).py(px(4.)) } else { el.items_center().h(px(24.)) })
                            .text_color(color)
                            .when(selected, |el| el.bg(theme.accent_soft))
                            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                                if in_submenu {
                                    this.pointer = Some(event.position);
                                    // In the submenu: a move toward another row is called off.
                                    this.pending = None;
                                    if this.selected != Some(ix) {
                                        this.selected = Some(ix);
                                        cx.notify();
                                    }
                                } else {
                                    this.hover_top(ix, event.position, cx);
                                }
                            }))
                            .when(!in_submenu, |el| {
                                el.on_hover(cx.listener(move |this, hovered: &bool, _, _| {
                                    if !*hovered {
                                        this.leave_top(ix);
                                    }
                                }))
                            })
                            .on_click(cx.listener(move |_, _, _, cx| cx.emit(ContextMenuEvent::Chose(ix))))
                            .child(div().w(px(14.)).flex_shrink_0().when(detail.is_some(), |el| el.h(px(16.)).flex().items_center()).when_some(*icon, |el, icon| {
                                el.child(icon_el(icon, px(13.), if *danger { color } else { theme.text_muted.into() }))
                            }))
                            .child(div().flex_1().flex().flex_col().child(label.clone()).when_some(detail.clone(), |el, detail| {
                                el.child(div().max_w(px(300.)).text_size(px(11.5)).text_color(theme.text_dim).child(detail))
                            }))
                            .when_some(shortcut.clone(), |el, keys| {
                                el.child(div().pl_4().text_size(px(12.)).text_color(theme.text_dim).child(keys))
                            })
                            .when(*checked, |el| el.child(div().pl_2().child(icon_el(Icon::Check, px(13.), theme.text_muted.into()))))
                            .when(!buttons.is_empty(), |el| {
                                el.child(div().flex().flex_shrink_0().gap(px(2.)).pl_2().w(px(8. + 20. * buttons.len() as f32)).justify_end().children(shown_buttons))
                            }),
                    )
                    .into_any_element()
            }
        }
    }
}

impl Focusable for ContextMenu {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for ContextMenu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let rows: Vec<AnyElement> = top_level(&self.entries).into_iter().map(|ix| self.render_entry(ix, &theme, cx)).collect();
        let submenu = self.render_submenu(&theme, window, cx);
        let drawn = self.drawn.clone();
        Self::panel(&theme)
            .key_context("ContextMenu")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::on_down))
            .on_action(cx.listener(Self::on_up))
            .on_action(cx.listener(Self::on_enter))
            .on_action(cx.listener(Self::on_left))
            .on_action(cx.listener(Self::on_right))
            .on_action(cx.listener(Self::on_escape))
            .children(rows)
            .child(canvas(move |bounds, _, _| drawn.menu.set(Some(bounds)), |_, _, _, _| {}).absolute().top_0().left_0().size_full())
            // Last, so it's drawn over the rows after its own.
            .children(submenu)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn built() -> (Vec<MenuEntry>, Vec<Option<u32>>) {
        let mut menu = MenuBuilder::default();
        menu.add(MenuEntry::text("Find Usages"), Some(1));
        menu.submenu("Go To", None, vec![(MenuEntry::text("Declaration"), Some(2)), (MenuEntry::text("Implementation"), Some(3))]);
        menu.separator();
        menu.add(MenuEntry::text("Copy"), Some(4));
        menu.separator();
        menu.finish()
    }

    #[test]
    fn submenus_keep_actions_by_index() {
        let (entries, actions) = built();
        assert_eq!(entries.len(), actions.len());
        assert!(matches!(entries[1], MenuEntry::Submenu { len: 2, .. }));
        assert_eq!(actions[1], None);
        assert_eq!((actions[2], actions[3]), (Some(2), Some(3)));
        // The trailing separator is dropped.
        assert!(matches!(entries.last(), Some(MenuEntry::Item { .. })));
    }

    #[test]
    fn a_submenu_of_one_is_its_item_and_of_none_nothing() {
        let mut menu = MenuBuilder::default();
        menu.submenu("Compare", None, vec![(MenuEntry::Separator, None), (MenuEntry::text("Local History"), Some(7))]);
        menu.submenu("AI", None, Vec::new());
        let (entries, actions) = menu.finish();
        assert_eq!(entries.len(), 1);
        assert!(matches!(&entries[0], MenuEntry::Item { label, .. } if label.as_ref() == "Local History"));
        assert_eq!(actions, vec![Some(7)]);
    }

    #[test]
    fn a_submenu_inside_a_submenu_is_left_out_with_its_items() {
        let mut menu = MenuBuilder::default();
        menu.submenu(
            "Go To",
            None,
            vec![
                (MenuEntry::text("Declaration"), Some(1)),
                (MenuEntry::Submenu { label: "More".into(), icon: None, len: 2 }, None),
                (MenuEntry::text("Type"), Some(2)),
                (MenuEntry::text("Super"), Some(3)),
                (MenuEntry::text("Implementation"), Some(4)),
            ],
        );
        let (entries, actions) = menu.finish();
        assert_eq!(entries.len(), 3);
        assert!(matches!(&entries[0], MenuEntry::Submenu { len: 2, .. }));
        assert_eq!(actions, vec![None, Some(1), Some(4)]);
    }

    #[test]
    fn separators_dont_pile_up() {
        let mut menu: MenuBuilder<()> = MenuBuilder::default();
        menu.separator();
        menu.add(MenuEntry::text("Cut"), None);
        menu.separator();
        menu.separator();
        menu.add(MenuEntry::text("Paste"), None);
        let (entries, _) = menu.finish();
        assert_eq!(entries.len(), 3);
    }

    #[test]
    fn empty_sections_lose_their_header() {
        let mut menu = MenuBuilder::default();
        menu.section("Code");
        menu.add(MenuEntry::text("Find Usages"), Some(1));
        menu.section("AI");
        menu.submenu("AI", None, Vec::new());
        menu.section("View");
        menu.add(MenuEntry::text("Soft-Wrap"), Some(2));
        menu.section("File");
        let (entries, actions) = menu.finish();
        let shape: Vec<&str> = entries
            .iter()
            .map(|e| match e {
                MenuEntry::Header(label) => label.as_ref(),
                MenuEntry::Separator => "-",
                _ => "item",
            })
            .collect();
        assert_eq!(shape, vec!["Code", "item", "-", "View", "item"]);
        assert_eq!(actions, vec![None, Some(1), None, None, Some(2)]);
    }

    #[test]
    fn a_submenu_has_no_separator_at_its_ends() {
        let mut menu = MenuBuilder::default();
        menu.submenu(
            "Compare",
            None,
            vec![(MenuEntry::Separator, None), (MenuEntry::text("A"), Some(1)), (MenuEntry::text("B"), Some(2)), (MenuEntry::Separator, None)],
        );
        let (entries, _) = menu.finish();
        assert!(matches!(entries[0], MenuEntry::Submenu { len: 2, .. }));
        assert_eq!(entries.len(), 3);
    }

    fn pt(x: f32, y: f32) -> Point<Pixels> {
        point(px(x), px(y))
    }

    fn bounds(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds { origin: point(px(x), px(y)), size: gpui::size(px(w), px(h)) }
    }

    #[test]
    fn a_submenu_opens_on_the_side_with_room() {
        let menu = bounds(100., 100., 240., 400.);
        let row = bounds(105., 300., 230., 24.);
        // Room on the right: beside the menu, its first row level with the row.
        let (corner, at) = submenu_place(row, menu, px(220.), px(1200.));
        assert_eq!(corner, Anchor::TopLeft);
        assert_eq!(at, point(px(342.), px(295.)));
        // At the window's right edge: on the left of the menu instead.
        let menu = bounds(950., 100., 240., 400.);
        let row = bounds(955., 300., 230., 24.);
        let (corner, at) = submenu_place(row, menu, px(220.), px(1200.));
        assert_eq!(corner, Anchor::TopRight);
        assert_eq!(at.x, px(948.));
        // Room on neither side: the side with more of it.
        let (corner, _) = submenu_place(bounds(55., 300., 230., 24.), bounds(50., 100., 240., 400.), px(300.), px(500.));
        assert_eq!(corner, Anchor::TopLeft);
        let (corner, _) = submenu_place(bounds(205., 300., 230., 24.), bounds(200., 100., 240., 400.), px(300.), px(500.));
        assert_eq!(corner, Anchor::TopRight);
    }

    #[test]
    fn only_a_move_toward_the_submenu_waits() {
        let submenu = bounds(400., 200., 200., 120.);
        let from = pt(300., 260.);
        // Right toward it, and slanting toward its corners.
        assert!(heads_into(from, pt(320., 262.), submenu));
        assert!(heads_into(from, pt(320., 250.), submenu));
        // Straight down or up the menu, and away from it.
        assert!(!heads_into(from, pt(300., 290.), submenu));
        assert!(!heads_into(from, pt(302., 230.), submenu));
        assert!(!heads_into(from, pt(280., 262.), submenu));
        // A submenu on the left works the same way round.
        let left = bounds(0., 200., 200., 120.);
        assert!(heads_into(from, pt(280., 262.), left));
        assert!(!heads_into(from, pt(320., 262.), left));
    }

    #[test]
    fn levels() {
        let (entries, _) = built();
        assert_eq!(top_level(&entries), vec![0, 1, 4, 5]);
        assert_eq!(children(&entries, 1), 2..4);
        assert_eq!(parent_of(&entries, 3), Some(1));
        assert_eq!(parent_of(&entries, 5), None);
    }

    #[test]
    fn stepping_stays_in_its_level() {
        let (entries, _) = built();
        // The top level skips the submenu's entries and the separator.
        let top = step_scope(&entries, Some(0));
        assert_eq!(top, vec![0, 1, 5]);
        assert_eq!(step_from(&top, Some(1), true), Some(5));
        assert_eq!(step_from(&top, Some(5), true), Some(0));
        assert_eq!(step_from(&top, None, false), Some(5));
        // Inside the submenu, its own entries, wrapping around.
        let inside = step_scope(&entries, Some(2));
        assert_eq!(inside, vec![2, 3]);
        assert_eq!(step_from(&inside, Some(3), true), Some(2));
    }
}
