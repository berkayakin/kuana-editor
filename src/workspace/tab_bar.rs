//! Browser-like tab strips: fitting tabs and their shape.

use super::*;

/// How a tab fits its strip.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum TabSlot {
    /// As wide as its name needs.
    Natural,
    /// This wide, the name shortened to fit.
    Fixed(f32),
    /// This wide, just the icon.
    Icon(f32),
    /// In the overflow menu.
    Hidden,
}


/// Fits tabs whose names want `naturals` widths into `available`: as they
/// are when they fit; else only the widest shrink, all to the same limit
/// (short names stay whole); else the current tab keeps its name and the
/// others show their icons; and when even those don't fit, the tabs farthest
/// from the current one go to the overflow menu. The current tab is never
/// hidden, and in a very narrow strip it narrows, down to its icon, so it and
/// the menu still fit. Widths are whole points, so tab edges stay on pixels.
pub(super) fn fit_tabs(naturals: &[f32], active: usize, available: f32) -> Vec<TabSlot> {
    let n = naturals.len();
    if n == 0 || naturals.iter().sum::<f32>() <= available {
        return vec![TabSlot::Natural; n];
    }
    let limit = shared_limit(naturals, available);
    if limit >= TAB_NAMED_MIN {
        return naturals.iter().map(|&w| if w <= limit { TabSlot::Natural } else { TabSlot::Fixed(limit) }).collect();
    }
    let menu = if n > 1 { TAB_OVERFLOW_WIDTH } else { 0. };
    let active_width = naturals[active].clamp(TAB_ICON_WIDTH, TAB_ACTIVE_MIN).min((available - menu).max(TAB_ICON_WIDTH)).floor();
    let others = (n - 1) as f32;
    let mut slots = vec![TabSlot::Hidden; n];
    // Too narrow for a character of its name, it's its icon alone.
    slots[active] = if active_width < TAB_COMPACT_MIN { TabSlot::Icon(active_width) } else { TabSlot::Fixed(active_width) };
    // The others share what's left the same way, keeping as much of their
    // names as fits.
    let others_want: Vec<f32> = (0..n).filter(|&i| i != active).map(|i| naturals[i]).collect();
    let others_limit = shared_limit(&others_want, available - active_width);
    if n > 1 && others_limit >= TAB_COMPACT_MIN {
        for (ix, slot) in slots.iter_mut().enumerate() {
            if ix != active {
                *slot = if naturals[ix] <= others_limit { TabSlot::Natural } else { TabSlot::Fixed(others_limit) };
            }
        }
        return slots;
    }
    if n == 1 || active_width + others * TAB_ICON_WIDTH <= available {
        let width = ((available - active_width) / others.max(1.)).min(TAB_NAMED_MIN).floor();
        for (ix, slot) in slots.iter_mut().enumerate() {
            if ix != active {
                *slot = TabSlot::Icon(width);
            }
        }
        return slots;
    }
    // Room for this many icons beside the current tab and the overflow button,
    // taken nearest the current tab first; they share all of that room, so
    // they keep the start of their names when it allows.
    let space = available - active_width - TAB_OVERFLOW_WIDTH;
    let room = (space / TAB_ICON_WIDTH).max(0.) as usize;
    let width = if room > 0 { (space / room as f32).min(TAB_NAMED_MIN).floor() } else { 0. };
    let mut shown = 0;
    for distance in 1..n {
        for ix in [active.checked_sub(distance), Some(active + distance)].into_iter().flatten() {
            if ix < n && shown < room {
                slots[ix] = if naturals[ix] <= width {
                    TabSlot::Natural
                } else if width >= TAB_COMPACT_MIN {
                    TabSlot::Fixed(width)
                } else {
                    TabSlot::Icon(width)
                };
                shown += 1;
            }
        }
    }
    slots
}


/// Remembers an area's bounds for the next frame's layout (tab strips fit
/// their tabs to them), and asks for that frame when they changed, or a
/// resize would leave the tabs fitted to the old size. Called while drawing,
/// where `window.refresh()` is ignored: the next frame redraws the view being
/// drawn (a cached one wouldn't be drawn again otherwise).
pub(super) fn track_bounds(cell: &std::cell::Cell<Bounds<Pixels>>, bounds: Bounds<Pixels>, window: &mut Window) {
    if cell.get() != bounds {
        cell.set(bounds);
        window.request_animation_frame();
    }
}


/// Each tab name's width (in the current tab's medium weight, the wider one)
/// and character count, so tabs are as wide as their names and add up exactly.
pub(super) fn measure_tab_names(names: &[String], window: &Window, theme: &Theme) -> Vec<(f32, usize)> {
    let font = gpui::Font { weight: FontWeight::MEDIUM, ..gpui::font(theme.ui_font.clone()) };
    names
        .iter()
        .map(|name| {
            let run = gpui::TextRun {
                len: name.len(),
                font: font.clone(),
                color: theme.text.into(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let width = window.text_system().shape_line(name.clone().into(), px(theme.ui_font_size), &[run], None).width;
            (f32::from(width), name.chars().count().max(1))
        })
        .collect()
}


/// A tab's name as its slot shows it: shortened only when the slot is
/// narrower than the name needs, by the name's own average character width.
pub(super) fn tab_label(name: &str, slot: TabSlot, natural: f32, (text, len): (f32, usize)) -> String {
    let per_char = text / len as f32;
    match slot {
        TabSlot::Fixed(w) if w < natural => ellipsize(name, ((w - (natural - text)) / per_char).max(1.) as usize),
        _ => name.to_string(),
    }
}


/// A tab's width and padding for its slot.
pub(super) fn tab_slot_width(el: Stateful<gpui::Div>, slot: TabSlot, natural: f32) -> Stateful<gpui::Div> {
    match slot {
        TabSlot::Natural => el.w(px(natural)).px_3(),
        TabSlot::Fixed(w) => el.w(px(w)).px_3(),
        TabSlot::Icon(w) => el.w(px(w)).justify_center(),
        TabSlot::Hidden => el,
    }
}


/// The widest any of `widths` may be so they add up to `available`: the
/// narrowest keep their widths while what's left, shared by the rest, is still
/// less than they want. Whole points; infinite when they all fit.
pub(super) fn shared_limit(widths: &[f32], available: f32) -> f32 {
    let mut sorted = widths.to_vec();
    sorted.sort_by(f32::total_cmp);
    let mut remaining = available;
    for (i, width) in sorted.iter().enumerate() {
        let rest = (sorted.len() - i) as f32;
        if width * rest > remaining {
            return (remaining / rest).floor();
        }
        remaining -= width;
    }
    f32::INFINITY
}


/// Room above a strip's tabs: Classic tabs are as tall as their strip.
pub(super) fn tab_strip_top(theme: &Theme) -> f32 {
    if theme.classic { 0. } else { TAB_STRIP_TOP }
}

/// A strip's padding at each end: clear of an island's rounded corners, or
/// none, Classic tabs starting at their area's edge.
pub(super) fn tab_strip_inset(theme: &Theme) -> f32 {
    if theme.classic { 0. } else { TAB_STRIP_INSET }
}

/// A tab strip's height and top room. It reaches 1px below its tabs (a bottom
/// padding, so they stay put), so the strip's clip keeps the current tab's
/// cover of the island's border at fractional scales (`tab_shape`).
pub(super) fn tab_strip<E: Styled>(el: E, theme: &Theme) -> E {
    el.h(px(TAB_STRIP_HEIGHT + 1.)).pt(px(tab_strip_top(theme))).pb(px(1.))
}

/// The bottom margin that centers a strip's buttons (24–26pt) on its tabs.
pub(super) fn strip_button_margin(theme: &Theme) -> f32 {
    4. + (TAB_STRIP_TOP - tab_strip_top(theme)) / 2.
}

/// The tab strip's room above an area, `el` (kept without tabs too, so areas
/// line up), with the strip laid over it. Modern: on the chrome, 1px short of
/// the strip, so the current tab covers the island's top border. Classic: as
/// tall as the strip, chrome-colored over the separator background, with a
/// bottom line that the current tab covers. The line is the separators' color
/// in a focused split too: one tinted line reads as a heavier border, not as
/// focus (the current tab's name shows it).
pub(super) fn tab_room<E: Styled>(el: E, theme: &Theme) -> E {
    if theme.classic {
        el.flex_shrink_0().h(px(TAB_STRIP_HEIGHT)).bg(theme.panel).border_b_1().border_color(crate::ui::separator(theme))
    } else {
        el.flex_shrink_0().h(px(TAB_STRIP_HEIGHT - 1.))
    }
}

/// A browser-like tab's shape, around a tab of `TAB_STRIP_HEIGHT - TAB_STRIP_TOP`
/// on the chrome: the current one island-colored, rounded on top, outlined in
/// the island's border color `edge` down to its feet, which join it to the
/// island; the others plain, with a hairline after them (`separator`, hidden
/// while the tab's `group` is hovered) and, fading in on hover, the same shape,
/// borderless, the chrome moved toward the text color (lighter on dark themes,
/// darker on light ones: the chrome and islands are too close in color for a
/// shade between them to show), stopping above the island's border.
///
/// Tabs paint left to right, so the hover shape of the tab right after the
/// current one would cover the current tab's right foot: it repaints that
/// foot on top (`after_active`).
///
/// In the Classic style a tab is a rectangle instead (`classic_tab_shape`).
pub(super) fn tab_shape(
    el: Stateful<gpui::Div>,
    active: bool,
    after_active: bool,
    separator: bool,
    group: SharedString,
    edge: Hsla,
    theme: &Theme,
) -> Stateful<gpui::Div> {
    if theme.classic {
        return classic_tab_shape(el, active, theme);
    }
    let island: Hsla = theme.background.into();
    if active {
        // Painted, not laid out: every edge comes from the same pixel-snapped
        // coordinates, so the outline and the feet meet exactly wherever the
        // tab lands (separate elements round to device pixels apart).
        return el.child(
            gpui::canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    let s = window.scale_factor();
                    let snap = |v: Pixels| px((f32::from(v) * s).round() / s);
                    let (r, radius) = (px(TAB_FOOT), px(TAB_RADIUS));
                    let left = snap(bounds.left() + r);
                    let right = snap(bounds.right() - r);
                    let (top, bottom) = (snap(bounds.top()), snap(bounds.bottom()));
                    let corners = gpui::Corners { top_left: radius, top_right: radius, ..Default::default() };
                    window.paint_quad(gpui::fill(Bounds::from_corners(point(left, top), point(right, bottom)), island).corner_radii(corners));
                    // The island's 1px border is a device pixel and a half at 150%,
                    // while layout rounds to whole ones: half a row of it can lie past
                    // the tab's bottom, a faint line under the tab. Covered, over the
                    // island's padding (`tab_strip` keeps it inside the strip's clip).
                    window.paint_quad(gpui::fill(Bounds::from_corners(point(left, bottom), point(right, bottom + px(1.))), island));
                    window.paint_quad(
                        gpui::quad(
                            Bounds::from_corners(point(left, top), point(right, bottom - r)),
                            corners,
                            // Not transparent black: GPUI blends a rounded border's inner edge
                            // toward the background color, and black darkens the curves.
                            edge.alpha(0.),
                            gpui::Edges { top: px(1.), right: px(1.), bottom: px(0.), left: px(1.) },
                            edge,
                            Default::default(),
                        ),
                    );
                    paint_tab_foot(window, left, bottom, true, island, Some(edge));
                    paint_tab_foot(window, right, bottom, false, island, Some(edge));
                },
            )
            .absolute()
            .top_0()
            .bottom_0()
            .left(px(-TAB_FOOT))
            .right(px(-TAB_FOOT)),
        );
    }
    let hover_fill = tab_hover_fill(theme);
    el.child(
        div()
            .absolute()
            .top_0()
            .bottom(px(1.))
            // 1px wider on the left, over the previous tab's separator.
            .left(px(if after_active { 0. } else { -1. }))
            .right_0()
            .rounded_t(px(TAB_RADIUS))
            .bg(hover_fill)
            .when(!after_active, |el| el.child(tab_foot(true, hover_fill, None)))
            .child(tab_foot(false, hover_fill, None))
            // The current tab's right foot, back on top, from the same snapped
            // edge (this tab's left is the current tab's right).
            .when(after_active, |el| {
                el.child(
                    gpui::canvas(
                        |_, _, _| {},
                        move |bounds, _, window, _| {
                            let s = window.scale_factor();
                            let snap = |v: Pixels| px((f32::from(v) * s).round() / s);
                            let edge_x = snap(bounds.left() + px(TAB_FOOT));
                            paint_tab_foot(window, edge_x, snap(bounds.bottom()), false, island, Some(edge));
                        },
                    )
                    .absolute()
                    .top_0()
                    // The hover shape stops 1px above the tab's bottom.
                    .bottom(px(-1.))
                    .left(px(-TAB_FOOT))
                    .w(px(2. * TAB_FOOT)),
                )
            })
            // It covers the tab, so its own hover is the tab's.
            .with_hover_transition("tab-hover", transition::FOCUS, |el, t| el.opacity(t)),
    )
    .when(separator, |el| {
        el.child(
            div()
                .absolute()
                .right_0()
                .top(px(9.))
                .bottom(px(10.))
                .w(px(1.))
                .bg(theme.border)
                .group_hover(group, |s| s.invisible()),
        )
    })
}


/// An inactive tab's fill under the pointer (Modern and Classic alike).
pub(super) fn tab_hover_fill(theme: &Theme) -> Hsla {
    Hsla::from(theme.panel).blend(Hsla::from(theme.text).alpha(0.07))
}


/// A tab's close button, laid over the end of its name while the pointer is
/// over the tab (`group`), so no tab keeps room for it: a short fade in the
/// tab's fill there (the island's for the current tab), then the button on
/// that fill, so the name doesn't look cut off under it. Shown whole at once,
/// not faded in: a see-through button over the name is hard to make out.
pub(super) fn tab_close(group: SharedString, active: bool, theme: &Theme, button: Stateful<gpui::Div>) -> gpui::Div {
    let fill: Hsla = if active { theme.background.into() } else { tab_hover_fill(theme) };
    div()
        .absolute()
        .top_0()
        .bottom_0()
        // The ✕ as far from the tab's right edge as the icon is from its left.
        .right(px(9.))
        .flex()
        .items_center()
        .invisible()
        .group_hover(group, |s| s.visible())
        .when(theme.gradients, |el| {
            el.child(div().w(px(14.)).h(px(18.)).bg(gpui::linear_gradient(
                90.,
                gpui::linear_color_stop(fill.alpha(0.), 0.),
                gpui::linear_color_stop(fill, 1.),
            )))
        })
        .child(
            button
                .flex_shrink_0()
                .size(px(18.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(5.))
                // `active` is see-through: on the fill, so the name under the
                // button doesn't show through it.
                .hover_fill(fill, fill.blend(theme.active.into()))
                .child(icon_el(Icon::X, px(13.), theme.text.into())),
        )
}


/// A tab's icon with its unsaved mark: a dot on the icon's corner, ringed in
/// the tab's fill so it stands apart from the icon under it.
///
/// Two filled circles, not one with a border: GPUI antialiases a rounded
/// quad's fill and its border apart, and the fill showed past the ring.
pub(super) fn tab_icon(icon: AnyElement, dirty: bool, active: bool, group: SharedString, theme: &Theme) -> gpui::Div {
    let ring: Hsla = if active { theme.background.into() } else { theme.panel.into() };
    div().relative().flex_shrink_0().flex().items_center().child(icon).when(dirty, |el| {
        el.child(
            div()
                .absolute()
                .top(px(-3.))
                .right(px(-3.))
                .size(px(10.))
                .rounded_full()
                .bg(ring)
                // An inactive tab's fill changes under the pointer; the ring follows.
                .when(!active, |el| el.group_hover(group, |s| s.bg(tab_hover_fill(theme))))
                .flex()
                .items_center()
                .justify_center()
                .child(div().size(px(6.)).rounded_full().bg(theme.accent)),
        )
    })
}


/// A Classic tab: as tall as its strip, a line after it; the current one
/// island-colored down over the strip's bottom line (`tab_room`), so it opens
/// onto its area; the others on the chrome, filled on hover.
fn classic_tab_shape(el: Stateful<gpui::Div>, active: bool, theme: &Theme) -> Stateful<gpui::Div> {
    let fill = div().absolute().top_0().left_0().right_0();
    let el = if active {
        el.child(fill.bottom_0().bg(theme.background))
    } else {
        let hover_fill = tab_hover_fill(theme);
        // Above the strip's bottom line.
        el.child(fill.bottom(px(1.)).bg(hover_fill).with_hover_transition("tab-hover", transition::FOCUS, |el, t| el.opacity(t)))
    };
    el.child(div().absolute().top_0().bottom_0().right_0().w(px(1.)).bg(crate::ui::separator(theme)))
}


/// Paints a current tab's foot beside its side edge at `x` (the tab's left
/// edge for the left foot, its right edge for the right one), down to `bottom`:
/// the same shape as `tab_foot`, from snapped coordinates.
pub(super) fn paint_tab_foot(window: &mut Window, x: Pixels, bottom: Pixels, left: bool, fill: Hsla, edge: Option<Hsla>) {
    let r = px(TAB_FOOT);
    // The square overlaps the tab's 1px border column.
    let one = px(1.);
    let square_x = if left { x - r + one } else { x - one };
    let square = Bounds { origin: point(square_x, bottom - r), size: size(r, r) };
    let center = point(if left { square_x } else { square_x + r }, bottom - r);
    paint_concave(window, square, center, fill, edge);
}

/// A foot's shape: the `square` filled but for a quarter circle around its
/// corner `center`, with the `edge` along the curve (radius `TAB_FOOT - 1` to
/// `TAB_FOOT`). GPUI can't clip to curves, so it's a thick ring around that
/// circle, clipped to the square.
pub(super) fn paint_concave(window: &mut Window, square: Bounds<Pixels>, center: gpui::Point<Pixels>, fill: Hsla, edge: Option<Hsla>) {
    let (r, one) = (px(TAB_FOOT), px(1.));
    let ring = |width: Pixels, color: Hsla| {
        let outer = r - one + width;
        gpui::quad(
            Bounds { origin: point(center.x - outer, center.y - outer), size: size(outer * 2., outer * 2.) },
            outer,
            // The ring's own color, clear: a transparent black background would
            // darken its inner edge (see `tab_shape`).
            color.alpha(0.),
            width,
            color,
            Default::default(),
        )
    };
    window.with_content_mask(Some(gpui::ContentMask { bounds: square }), |window| {
        window.paint_quad(ring(r, fill));
        if let Some(edge) = edge {
            window.paint_quad(ring(one, edge));
        }
    });
}


/// The concave corner joining the current tab to its island, like a browser
/// tab's: a square beside the tab's bottom, island-colored except for a
/// quarter circle at its corner away from the tab, with the island's border
/// along the curve. GPUI can't clip to curves, so the shape is a thick ring
/// around that circle, clipped to the square.
///
/// The square overlaps the tab's 1px border column and the curve's border runs
/// from the tab's side border (radius `TAB_FOOT - 1` to `TAB_FOOT` around the
/// corner) down to the island's top border row, so the lines meet exactly.
pub(super) fn tab_foot(left: bool, fill: Hsla, edge: Option<Hsla>) -> gpui::Div {
    let r = TAB_FOOT;
    let hole = r - 1.;
    let ring = |width: f32, color: Hsla| {
        let outer = hole + width;
        // Centered on the square's top corner away from the tab.
        div()
            .absolute()
            .top(px(-outer))
            .left(px(if left { -outer } else { r - outer }))
            .size(px(2. * outer))
            .rounded_full()
            .border(px(width))
            .border_color(color)
            // Its own color, clear (see `paint_tab_foot`).
            .bg(color.alpha(0.))
    };
    div()
        .absolute()
        .bottom_0()
        .size(px(r))
        .overflow_hidden()
        .map(|el| if left { el.left(px(1. - r)) } else { el.right(px(1. - r)) })
        .child(ring(r, fill))
        .when_some(edge, |el, edge| el.child(ring(1., edge)))
}
