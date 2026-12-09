//! A right-click menu: icons, shortcut hints, separators and section
//! headers, navigable with the keyboard. Emits the chosen item's slot.
//!
//! An item may also have a hint at its end (a file's name, a count), a
//! check mark (the current choice), and buttons shown on the row under the
//! pointer or selected (Run, Debug). A submenu opens beside its row. Each
//! item, separator and header takes a slot, numbered in order, and each of
//! an item's buttons the slots after it; a submenu's row takes none, its
//! entries take theirs in its place (`slots`, `slot_of`). So a menu's
//! actions are one list, in the order its entries are written.

use gpui::{
    AnyElement, App, Context, EventEmitter, FocusHandle, Focusable, FontWeight, Hsla, IntoElement, Render,
    SharedString, Window, div, prelude::*, px,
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
        /// Dim text at the row's end, before the shortcut.
        hint: Option<SharedString>,
        /// A check mark before the icon: the current choice.
        checked: bool,
        /// Buttons at the row's end (an icon, its color), shown while the
        /// row is under the pointer or selected.
        buttons: Vec<(Icon, Option<Hsla>)>,
    },
    /// Entries in a menu of their own, beside this row. One level only.
    Submenu { label: SharedString, icon: Option<Icon>, hint: Option<SharedString>, entries: Vec<MenuEntry> },
    Header(SharedString),
    Separator,
}

impl MenuEntry {
    pub fn item(label: impl Into<SharedString>, icon: Icon) -> Self {
        MenuEntry::Item { label: label.into(), icon: Some(icon), shortcut: None, danger: false, detail: None, hint: None, checked: false, buttons: Vec::new() }
    }

    /// An item without an icon (its column stays reserved for alignment).
    pub fn text(label: impl Into<SharedString>) -> Self {
        MenuEntry::Item { label: label.into(), icon: None, shortcut: None, danger: false, detail: None, hint: None, checked: false, buttons: Vec::new() }
    }

    pub fn submenu(label: impl Into<SharedString>, icon: Option<Icon>, entries: Vec<MenuEntry>) -> Self {
        debug_assert!(!entries.iter().any(|e| matches!(e, MenuEntry::Submenu { .. })), "submenus are one level deep");
        MenuEntry::Submenu { label: label.into(), icon, hint: None, entries }
    }

    pub fn shortcut(mut self, keys: Option<String>) -> Self {
        if let MenuEntry::Item { shortcut, .. } = &mut self {
            *shortcut = keys.map(Into::into);
        }
        self
    }

    pub fn detail(mut self, text: Option<impl Into<SharedString>>) -> Self {
        if let MenuEntry::Item { detail, .. } = &mut self {
            *detail = text.map(Into::into);
        }
        self
    }

    pub fn danger(mut self) -> Self {
        if let MenuEntry::Item { danger, .. } = &mut self {
            *danger = true;
        }
        self
    }

    pub fn hint(mut self, text: Option<impl Into<SharedString>>) -> Self {
        match &mut self {
            MenuEntry::Item { hint, .. } | MenuEntry::Submenu { hint, .. } => *hint = text.map(Into::into),
            _ => {}
        }
        self
    }

    pub fn checked(mut self, on: bool) -> Self {
        if let MenuEntry::Item { checked, .. } = &mut self {
            *checked = on;
        }
        self
    }

    /// A button at the row's end; it takes the slot after the item's (and
    /// its earlier buttons').
    pub fn button(mut self, icon: Icon, color: Option<Hsla>) -> Self {
        if let MenuEntry::Item { buttons, .. } = &mut self {
            buttons.push((icon, color));
        }
        self
    }

    fn is_item(&self) -> bool {
        matches!(self, MenuEntry::Item { .. } | MenuEntry::Submenu { .. })
    }

    fn slot_count(&self) -> usize {
        match self {
            MenuEntry::Item { buttons, .. } => 1 + buttons.len(),
            MenuEntry::Submenu { entries, .. } => slots(entries),
            MenuEntry::Header(_) | MenuEntry::Separator => 1,
        }
    }
}

/// How many slots `entries` take: the length of their actions' list.
pub fn slots(entries: &[MenuEntry]) -> usize {
    entries.iter().map(MenuEntry::slot_count).sum()
}

/// The slot of the entry at `path`: its index, then its index in the
/// submenu there.
pub fn slot_of(entries: &[MenuEntry], path: &[usize]) -> usize {
    let [ix, rest @ ..] = path else { return 0 };
    let before = slots(&entries[..*ix]);
    match &entries[*ix] {
        MenuEntry::Submenu { entries: inner, .. } if !rest.is_empty() => before + slot_of(inner, rest),
        _ => before,
    }
}

/// The slot of the item at `ix`'s `button`th button.
#[cfg(test)]
pub fn button_slot(entries: &[MenuEntry], ix: usize, button: usize) -> usize {
    slot_of(entries, &[ix]) + 1 + button
}

/// The item after (or before) `from` in `entries`, round.
fn step_in(entries: &[MenuEntry], from: Option<usize>, forward: bool) -> Option<usize> {
    let items: Vec<usize> = (0..entries.len()).filter(|&i| entries[i].is_item()).collect();
    if items.is_empty() {
        return None;
    }
    let pos = from.and_then(|s| items.iter().position(|&i| i == s));
    let next = match (pos, forward) {
        (None, true) => 0,
        (None, false) => items.len() - 1,
        (Some(p), true) => (p + 1) % items.len(),
        (Some(p), false) => (p + items.len() - 1) % items.len(),
    };
    Some(items[next])
}

pub enum ContextMenuEvent {
    /// A slot of the entries passed to [`ContextMenu::new`] (see `slots`).
    Chose(usize),
    Dismissed,
    /// ← (false) or → (true): a menu bar's menu opens its neighbor.
    Neighbor(bool),
}

pub struct ContextMenu {
    entries: Vec<MenuEntry>,
    selected: Option<usize>,
    /// The submenu shown: its entry's index.
    open: Option<usize>,
    /// The entry selected in the open submenu, once the keyboard went into it.
    inner: Option<usize>,
    /// Submenus open to the left (a menu near the window's right edge).
    open_left: bool,
    /// The open submenu's list, which scrolls when long.
    submenu_scroll: gpui::ScrollHandle,
    focus_handle: FocusHandle,
}

/// The most a submenu shows before it scrolls: 14 rows.
const SUBMENU_HEIGHT: f32 = 14. * 24. + 10.;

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
        window.focus(&focus_handle);
        // Closed, a menu is dropped: `menu_open` needs no word of it.
        let me = cx.weak_entity();
        cx.update_default_global::<OpenMenus, _>(|menus, _| {
            menus.0.retain(|menu| menu.upgrade().is_some());
            menus.0.push(me);
        });
        Self { entries, selected: None, open: None, inner: None, open_left: false, submenu_scroll: gpui::ScrollHandle::new(), focus_handle }
    }

    /// Submenus open to the left instead of the right.
    pub fn set_open_left(&mut self, left: bool) {
        self.open_left = left;
    }

    /// The open submenu's entries.
    fn open_entries(&self) -> Option<&[MenuEntry]> {
        match self.entries.get(self.open?)? {
            MenuEntry::Submenu { entries, .. } => Some(entries),
            _ => None,
        }
    }

    fn select(&mut self, ix: usize, cx: &mut Context<Self>) {
        let submenu = matches!(self.entries.get(ix), Some(MenuEntry::Submenu { .. }));
        if self.selected != Some(ix) || self.inner.is_some() || self.open.is_some() != submenu {
            self.selected = Some(ix);
            self.open = submenu.then_some(ix);
            self.inner = None;
            cx.notify();
        }
    }

    /// Opens the selected submenu with the keyboard in it, on its first item.
    fn enter_submenu(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(ix) = self.selected.filter(|&ix| matches!(self.entries.get(ix), Some(MenuEntry::Submenu { .. }))) else { return false };
        self.open = Some(ix);
        self.inner = self.open_entries().and_then(|e| step_in(e, None, true));
        self.submenu_scroll.set_offset(gpui::point(px(0.), px(0.)));
        cx.notify();
        true
    }

    fn close_submenu(&mut self, cx: &mut Context<Self>) -> bool {
        let was = self.open.take().is_some();
        self.inner = None;
        cx.notify();
        was
    }

    fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        if self.inner.is_some() {
            self.inner = self.open_entries().and_then(|e| step_in(e, self.inner, forward));
            if let Some(inner) = self.inner {
                self.submenu_scroll.scroll_to_item(inner);
            }
            cx.notify();
        } else if let Some(next) = step_in(&self.entries, self.selected, forward) {
            // The keyboard closes a submenu the pointer opened.
            self.selected = Some(next);
            self.open = None;
            cx.notify();
        }
    }

    fn on_down(&mut self, _: &MoveDown, _: &mut Window, cx: &mut Context<Self>) {
        self.step(true, cx);
    }

    fn on_up(&mut self, _: &MoveUp, _: &mut Window, cx: &mut Context<Self>) {
        self.step(false, cx);
    }

    fn on_enter(&mut self, _: &Newline, _: &mut Window, cx: &mut Context<Self>) {
        if let (Some(open), Some(inner)) = (self.open, self.inner) {
            cx.emit(ContextMenuEvent::Chose(slot_of(&self.entries, &[open, inner])));
        } else if !self.enter_submenu(cx)
            && let Some(ix) = self.selected
        {
            cx.emit(ContextMenuEvent::Chose(slot_of(&self.entries, &[ix])));
        }
    }

    /// ← or →: toward the submenus' side goes into the selected one, the
    /// other way out of it; otherwise a menu bar's neighbor.
    fn horizontal(&mut self, right: bool, cx: &mut Context<Self>) {
        let inward = right != self.open_left;
        if self.inner.is_some() {
            if !inward {
                self.close_submenu(cx);
            }
            return;
        }
        if inward && self.enter_submenu(cx) {
            return;
        }
        cx.emit(ContextMenuEvent::Neighbor(right));
    }

    fn on_left(&mut self, _: &MoveLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.horizontal(false, cx);
    }

    fn on_right(&mut self, _: &MoveRight, _: &mut Window, cx: &mut Context<Self>) {
        self.horizontal(true, cx);
    }

    fn on_escape(&mut self, _: &Cancel, _: &mut Window, cx: &mut Context<Self>) {
        if !(self.open.is_some() && self.close_submenu(cx)) {
            cx.emit(ContextMenuEvent::Dismissed);
        }
    }

    /// `entries`' rows: the menu's own (`within` None) or the submenu's at
    /// `within`; `root` is the menu's entries, for the slots.
    fn render_entries(&self, root: &[MenuEntry], entries: &[MenuEntry], within: Option<usize>, theme: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let check_column = entries.iter().any(|e| matches!(e, MenuEntry::Item { checked: true, .. }));
        entries
            .iter()
            .enumerate()
            .map(|(ix, entry)| match entry {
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
                MenuEntry::Item { label, icon, shortcut, danger, detail, hint, checked, buttons } => {
                    let path = match within {
                        Some(open) => vec![open, ix],
                        None => vec![ix],
                    };
                    let slot = slot_of(root, &path);
                    let selected = match within {
                        Some(_) => self.inner == Some(ix),
                        None => self.selected == Some(ix),
                    };
                    let color: Hsla = if *danger { theme.error.into() } else { theme.text.into() };
                    let id: gpui::ElementId = match within {
                        Some(_) => ("menu-sub", ix).into(),
                        None => ix.into(),
                    };
                    let shown_buttons: Vec<AnyElement> = if selected {
                        buttons
                            .iter()
                            .enumerate()
                            .map(|(b, (icon, tint))| {
                                let tint = tint.unwrap_or_else(|| theme.text_muted.into());
                                div()
                                    .id(("menu-button", slot + 1 + b))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .size(px(18.))
                                    .rounded(px(4.))
                                    .hover_bg(theme.hover)
                                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        cx.stop_propagation();
                                        cx.emit(ContextMenuEvent::Chose(slot + 1 + b));
                                    }))
                                    .child(icon_el(*icon, px(12.), tint))
                                    .into_any_element()
                            })
                            .collect()
                    } else {
                        Vec::new()
                    };
                    // The whole row (not just its text) is the hover and click target.
                    // Rows rely on the column's stretch alignment: inside a popover
                    // the menu's width isn't known up front, so `w_full()` would
                    // collapse to the label's width.
                    div()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .id(id)
                                .relative()
                                .flex()
                                .gap(px(7.))
                                // With a line under the label, the icon (a check) goes by the label.
                                .map(|el| if detail.is_some() { el.items_start().min_h(px(24.)).py(px(4.)) } else { el.items_center().h(px(24.)) })
                                .px(px(7.))
                                .rounded(px(6.))
                                .cursor_pointer()
                                .text_color(color)
                                .when(selected, |el| el.bg(theme.accent_soft))
                                .row_hover(theme.accent_soft)
                                .on_mouse_move(cx.listener(move |this, _, _, cx| match within {
                                    Some(_) => {
                                        if this.inner != Some(ix) {
                                            this.inner = Some(ix);
                                            cx.notify();
                                        }
                                    }
                                    None => this.select(ix, cx),
                                }))
                                .on_click(cx.listener(move |_, _, _, cx| cx.emit(ContextMenuEvent::Chose(slot))))
                                .when(check_column, |el| {
                                    el.child(div().w(px(12.)).flex_shrink_0().when(*checked, |el| el.child(icon_el(Icon::Check, px(12.), theme.accent.into()))))
                                })
                                .child(div().w(px(14.)).flex_shrink_0().when(detail.is_some(), |el| el.h(px(16.)).flex().items_center()).when_some(*icon, |el, icon| {
                                    el.child(icon_el(icon, px(13.), if *danger { color } else { theme.text_muted.into() }))
                                }))
                                .child(div().flex_1().flex().flex_col().child(label.clone()).when_some(detail.clone(), |el, detail| {
                                    el.child(div().max_w(px(300.)).text_size(px(11.5)).text_color(theme.text_dim).child(detail))
                                }))
                                .when_some(hint.clone(), |el, hint| el.child(div().pl_4().text_size(px(12.)).text_color(theme.text_dim).child(hint)))
                                .when_some(shortcut.clone(), |el, keys| {
                                    el.child(div().pl_4().text_size(px(12.)).text_color(theme.text_dim).child(keys))
                                })
                                // Room for the buttons on every row, so rows don't shift under the pointer.
                                .when(!buttons.is_empty(), |el| {
                                    el.child(div().flex().flex_shrink_0().gap(px(2.)).w(px(20. * buttons.len() as f32)).justify_end().children(shown_buttons))
                                }),
                        )
                        .into_any_element()
                }
                MenuEntry::Submenu { label, icon, hint, entries: inner } => {
                    let open = self.open == Some(ix);
                    let selected = self.selected == Some(ix);
                    let panel = open.then(|| {
                        let rows = self.render_entries(root, inner, Some(ix), theme, cx);
                        // A point beside the row that the submenu hangs from,
                        // moved into the window when it wouldn't fit there
                        // (a long list, a menu low in the window), and
                        // scrolling past `SUBMENU_HEIGHT`.
                        let corner = if self.open_left { gpui::Corner::TopRight } else { gpui::Corner::TopLeft };
                        div()
                            .absolute()
                            .top(px(-5.))
                            .size_0()
                            .map(|el| if self.open_left { el.right_full().mr(px(6.)) } else { el.left_full().ml(px(6.)) })
                            .child(
                                gpui::anchored()
                                    .position_mode(gpui::AnchoredPositionMode::Local)
                                    .anchor(corner)
                                    .snap_to_window_with_margin(px(8.))
                                    .child(
                                        div()
                                            .occlude()
                                            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                            .on_mouse_down(gpui::MouseButton::Right, |_, _, cx| cx.stop_propagation())
                                            .child(
                                                panel(theme)
                                                    .id("submenu")
                                                    .max_h(px(SUBMENU_HEIGHT))
                                                    .overflow_y_scroll()
                                                    .track_scroll(&self.submenu_scroll)
                                                    .children(rows),
                                            ),
                                    ),
                            )
                    });
                    div()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .id(ix)
                                .relative()
                                .flex()
                                .items_center()
                                .gap(px(7.))
                                .h(px(24.))
                                .px(px(7.))
                                .rounded(px(6.))
                                .cursor_pointer()
                                .text_color(theme.text)
                                .when(selected || open, |el| el.bg(theme.accent_soft))
                                .row_hover(theme.accent_soft)
                                .on_mouse_move(cx.listener(move |this, _, _, cx| this.select(ix, cx)))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.selected = Some(ix);
                                    if this.open == Some(ix) {
                                        this.close_submenu(cx);
                                    } else {
                                        this.enter_submenu(cx);
                                    }
                                }))
                                .when(check_column, |el| el.child(div().w(px(12.)).flex_shrink_0()))
                                .child(div().w(px(14.)).flex_shrink_0().when_some(*icon, |el, icon| el.child(icon_el(icon, px(13.), theme.text_muted.into()))))
                                .child(div().flex_1().child(label.clone()))
                                .when_some(hint.clone(), |el, hint| el.child(div().pl_4().text_size(px(12.)).text_color(theme.text_dim).child(hint)))
                                // Toward the side the submenu opens on.
                                .child(
                                    gpui::svg()
                                        .path(Icon::ChevronRight.path())
                                        .size(px(12.))
                                        .flex_shrink_0()
                                        .text_color(theme.text_dim)
                                        .when(self.open_left, |el| el.with_transformation(gpui::Transformation::rotate(gpui::radians(std::f32::consts::PI)))),
                                )
                                .children(panel),
                        )
                        .into_any_element()
                }
            })
            .collect()
    }
}

/// A menu's box: the menu itself, or a submenu beside it.
fn panel(theme: &Theme) -> gpui::Div {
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

impl Focusable for ContextMenu {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for ContextMenu {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let entries = std::mem::take(&mut self.entries);
        let rows = self.render_entries(&entries, &entries, None, &theme, cx);
        self.entries = entries;
        panel(&theme)
            .key_context("ContextMenu")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::on_down))
            .on_action(cx.listener(Self::on_up))
            .on_action(cx.listener(Self::on_enter))
            .on_action(cx.listener(Self::on_left))
            .on_action(cx.listener(Self::on_right))
            .on_action(cx.listener(Self::on_escape))
            .children(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn menu() -> Vec<MenuEntry> {
        vec![
            MenuEntry::item("Current File", Icon::FileCode).button(Icon::Play, None).button(Icon::Bug, None),
            MenuEntry::Separator,
            MenuEntry::submenu("All Configurations", Some(Icon::FileText), vec![MenuEntry::text("a"), MenuEntry::text("b"), MenuEntry::text("c")]),
            MenuEntry::text("Edit Configurations…"),
        ]
    }

    #[test]
    fn slots_count_buttons_and_submenu_children() {
        // An item and its two buttons, the separator, the submenu's three, the last item.
        assert_eq!(slots(&menu()), 3 + 1 + 3 + 1);
    }

    #[test]
    fn slot_of_button_follows_its_item() {
        let entries = menu();
        assert_eq!(slot_of(&entries, &[0]), 0);
        assert_eq!(button_slot(&entries, 0, 1), 2);
        assert_eq!(slot_of(&entries, &[1]), 3);
        assert_eq!([slot_of(&entries, &[2, 0]), slot_of(&entries, &[2, 2])], [4, 6]);
        assert_eq!(slot_of(&entries, &[3]), 7);
    }
}
