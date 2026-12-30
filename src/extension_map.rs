//! A map an extension shows in a tab (`show-map`): meters across the top,
//! then groups of items drawn as a tree from the top down, each under the
//! groups it needs and joined to them, each item with a ring of how far it
//! is. Kuana places and draws all of it; the extension says what's on it,
//! and a click on an item or a meter runs one of its commands. The same extension's
//! next map with this id takes this one's place.

use std::{collections::HashSet, path::PathBuf};

use gpui::{
    AnyElement, App, Bounds, Context, EventEmitter, FocusHandle, Focusable, FontWeight, Hsla, InteractiveElement as _, IntoElement, ParentElement as _, PathBuilder, Pixels, Render,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, canvas, div, point, prelude::FluentBuilder as _, px,
};
use ropey::Rope;

use crate::{
    assets::Icon,
    extensions::ui_host::Tone,
    pane_item::{Item, Saving, TabIcon},
    state::TabSession,
    theme::Theme,
    ui::{HoverFill as _, icon_el, one_line, tooltip_view},
};

const MAX_METERS: usize = 8;
const MAX_GROUPS: usize = 100;
const MAX_ITEMS: usize = 1000;
/// Rings with more parts than this are drawn as one arc.
const MAX_PARTS: u32 = 16;

const GROUP_WIDTH: f32 = 250.;
const GROUP_HEADER: f32 = 40.;
const ITEM_HEIGHT: f32 = 30.;
const GROUP_PADDING: f32 = 6.;
const GAP_X: f32 = 32.;
const GAP_Y: f32 = 52.;
const RING: f32 = 18.;

#[derive(Clone, Debug, PartialEq)]
pub struct Meter {
    pub id: String,
    pub label: String,
    pub detail: Option<String>,
    pub done: u32,
    pub total: u32,
    pub tone: Tone,
    /// The chosen one.
    pub selected: bool,
    pub command: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MapItem {
    pub id: String,
    pub label: String,
    pub detail: Option<String>,
    pub tone: Tone,
    pub done: u32,
    pub total: u32,
    pub command: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub id: String,
    pub label: String,
    pub detail: Option<String>,
    pub tone: Tone,
    /// Groups it's drawn under.
    pub needs: Vec<String>,
    pub items: Vec<MapItem>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Map {
    pub id: String,
    pub title: String,
    pub text: Option<String>,
    pub meters: Vec<Meter>,
    pub groups: Vec<Group>,
}

impl Map {
    pub fn checked(self) -> Result<Map, String> {
        if self.title.trim().is_empty() {
            return Err("the map needs a title".into());
        }
        if self.meters.len() > MAX_METERS || self.groups.len() > MAX_GROUPS || self.groups.iter().map(|g| g.items.len()).sum::<usize>() > MAX_ITEMS {
            return Err(format!("a map has at most {MAX_METERS} meters, {MAX_GROUPS} groups and {MAX_ITEMS} items"));
        }
        let mut ids = HashSet::new();
        if let Some(group) = self.groups.iter().find(|g| !ids.insert(&g.id)) {
            return Err(format!("two groups have the id {}", group.id));
        }
        Ok(self)
    }
}

/// Where a group is drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Place {
    x: f32,
    y: f32,
    height: f32,
}

/// Each group's row: one below the lowest group it needs. Needs that aren't
/// on the map don't count, nor do ones that go round in a circle.
fn rows(groups: &[Group]) -> Vec<usize> {
    let needs: Vec<Vec<usize>> =
        groups.iter().enumerate().map(|(ix, g)| g.needs.iter().filter_map(|id| groups.iter().position(|o| o.id == *id)).filter(|n| *n != ix).collect()).collect();
    let mut rows = vec![0; groups.len()];
    // As many rounds as there can be rows; a circle stops there.
    for _ in 1..groups.len() {
        let before = rows.clone();
        for (ix, needs) in needs.iter().enumerate() {
            rows[ix] = needs.iter().map(|n| rows[*n] + 1).max().unwrap_or(0).min(groups.len() - 1);
        }
        if rows == before {
            break;
        }
    }
    rows
}

/// Places every group; returns the places, and the width and height of all.
fn layout(groups: &[Group]) -> (Vec<Place>, f32, f32) {
    let row_of = rows(groups);
    let mut in_rows: Vec<Vec<usize>> = Vec::new();
    let mut used: Vec<usize> = row_of.clone();
    used.sort_unstable();
    used.dedup();
    for row in used {
        let mut row: Vec<usize> = (0..groups.len()).filter(|ix| row_of[*ix] == row).collect();
        // Near the ones above it that it needs, so fewer lines cross.
        if let Some(above) = in_rows.last() {
            let spot = |ix: &usize| {
                let spots: Vec<f32> =
                    groups[*ix].needs.iter().filter_map(|id| above.iter().position(|a| groups[*a].id == *id)).map(|at| (at as f32 + 0.5) / above.len() as f32).collect();
                if spots.is_empty() { 0.5 } else { spots.iter().sum::<f32>() / spots.len() as f32 }
            };
            row.sort_by(|a, b| spot(a).total_cmp(&spot(b)));
        }
        in_rows.push(row);
    }
    let width_of = |n: usize| n as f32 * (GROUP_WIDTH + GAP_X) - GAP_X;
    let width = in_rows.iter().map(|r| width_of(r.len())).fold(0., f32::max);
    let mut places = vec![Place { x: 0., y: 0., height: 0. }; groups.len()];
    let mut y = 0.;
    for row in &in_rows {
        let left = (width - width_of(row.len())) / 2.;
        let mut tallest: f32 = 0.;
        for (at, ix) in row.iter().enumerate() {
            let height = GROUP_HEADER + groups[*ix].items.len() as f32 * ITEM_HEIGHT + GROUP_PADDING;
            places[*ix] = Place { x: left + at as f32 * (GROUP_WIDTH + GAP_X), y, height };
            tallest = tallest.max(height);
        }
        y += tallest + GAP_Y;
    }
    (places, width, (y - GAP_Y).max(0.))
}

/// Where the line from a group down to one that needs it goes: from under the
/// first, through a gap in every row between them (a line behind a group
/// would look like that group's own), to the top of the other.
fn route(from: Place, to: Place, places: &[Place]) -> Vec<(f32, f32)> {
    let (start, end) = ((from.x + GROUP_WIDTH / 2., from.y + from.height), (to.x + GROUP_WIDTH / 2., to.y));
    let mut route = vec![start];
    let mut between: Vec<f32> = places.iter().map(|p| p.y).filter(|y| *y > from.y && *y < to.y).collect();
    between.sort_by(f32::total_cmp);
    between.dedup();
    for top in between {
        let row = places.iter().filter(|p| p.y == top);
        let bottom = row.clone().map(|p| p.y + p.height).fold(top, f32::max);
        let straight = start.0 + (end.0 - start.0) * (top - start.1) / (end.1 - start.1);
        let blocked = row.clone().any(|p| straight > p.x - GAP_X / 4. && straight < p.x + GROUP_WIDTH + GAP_X / 4.);
        let gaps = row.flat_map(|p| [p.x - GAP_X / 2., p.x + GROUP_WIDTH + GAP_X / 2.]);
        let x = if blocked { gaps.min_by(|a, b| (a - straight).abs().total_cmp(&(b - straight).abs())).unwrap_or(straight) } else { straight };
        route.extend([(x, top), (x, bottom)]);
    }
    route.push(end);
    route
}

pub enum MapEvent {
    Run { command: String, target: String },
}

pub struct ExtensionMap {
    extension: String,
    map: Map,
    focus_handle: FocusHandle,
}

impl EventEmitter<MapEvent> for ExtensionMap {}

impl ExtensionMap {
    pub fn new(extension: String, map: Map, cx: &mut Context<Self>) -> Self {
        Self { extension, map, focus_handle: cx.focus_handle() }
    }

    /// Whose map it is and what's on it, for a second view of it.
    pub fn shown(&self) -> (String, Map) {
        (self.extension.clone(), self.map.clone())
    }

    pub fn extension(&self) -> &str {
        &self.extension
    }

    pub fn is(&self, extension: &str, id: &str) -> bool {
        self.extension == extension && self.map.id == id
    }

    pub fn set(&mut self, map: Map, cx: &mut Context<Self>) {
        if self.map != map {
            self.map = map;
            cx.notify();
        }
    }
}

fn color(tone: Tone, theme: &Theme) -> Hsla {
    match tone {
        Tone::Normal => theme.text_muted.into(),
        Tone::Muted => theme.text_dim.into(),
        Tone::Success => theme.success.into(),
        Tone::Warning => theme.warning.into(),
        Tone::Error => theme.error.into(),
    }
}

/// A ring of `total` parts, `done` of them filled in, clockwise from the top;
/// a full one is a disc with a check mark.
fn ring(done: u32, total: u32, tone: Tone, theme: &Theme) -> AnyElement {
    let (on, off) = (color(tone, theme), Hsla::from(theme.text_dim).alpha(0.35));
    if total > 0 && done >= total {
        let check = icon_el(Icon::Check, px(RING - 6.), theme.background.into());
        return div().flex_shrink_0().size(px(RING)).rounded_full().bg(on).flex().items_center().justify_center().child(check).into_any_element();
    }
    canvas(
        |_, _, _| (),
        move |bounds: Bounds<Pixels>, _, window, _| {
            let (center, radius) = (bounds.center(), RING / 2. - 1.5);
            let at = |part: f32| {
                let angle = part * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
                point(center.x + px(radius * angle.cos()), center.y + px(radius * angle.sin()))
            };
            let mut arc = |from: f32, to: f32, color: Hsla| {
                let mut path = PathBuilder::stroke(px(2.5));
                path.move_to(at(from));
                path.arc_to(point(px(radius), px(radius)), px(0.), to - from > 0.5, true, at(to));
                if let Ok(path) = path.build() {
                    window.paint_path(path, color);
                }
            };
            if (2..=MAX_PARTS).contains(&total) {
                let (part, gap) = (1. / total as f32, 0.018);
                for ix in 0..total {
                    arc(ix as f32 * part + gap, (ix + 1) as f32 * part - gap, if ix < done { on } else { off });
                }
            } else {
                let part = if total == 0 { 0. } else { done as f32 / total as f32 };
                // Not quite round, or its two ends would be one point.
                arc(part, 0.999, off);
                if part > 0. {
                    arc(0., part, on);
                }
            }
        },
    )
    .flex_shrink_0()
    .size(px(RING))
    .into_any_element()
}

fn render_meter(ix: usize, meter: &Meter, theme: &Theme, cx: &mut Context<ExtensionMap>) -> AnyElement {
    let part = if meter.total == 0 { 0. } else { (meter.done as f32 / meter.total as f32).min(1.) };
    let shown = div()
        .id(("map-meter", ix))
        .debug_selector(move || format!("map-meter-{ix}"))
        .flex_1()
        .min_w(px(150.))
        .flex()
        .flex_col()
        .gap_1p5()
        .p_3()
        .rounded(px(10.))
        .border_1()
        .border_color(if meter.selected { theme.accent } else { theme.border_subtle })
        .child(
            div()
                .flex()
                .items_center()
                .gap_1p5()
                .when(part >= 1., |el| el.child(ring(1, 1, meter.tone, theme)))
                .child(one_line(div().flex_1().min_w_0()).font_weight(FontWeight::SEMIBOLD).text_color(theme.text).child(meter.label.clone())),
        )
        .child(div().h(px(6.)).rounded_full().bg(Hsla::from(theme.text_dim).alpha(0.25)).child(div().h_full().rounded_full().w(gpui::relative(part)).bg(color(meter.tone, theme))))
        .children(meter.detail.clone().map(|d| one_line(div()).text_size(px(11.5)).text_color(if meter.selected { theme.text } else { theme.text_dim }).child(d)));
    let Some(command) = meter.command.clone() else { return shown.bg(theme.elevated).into_any_element() };
    let target = meter.id.clone();
    shown
        .cursor_pointer()
        .hover_fill(theme.elevated, theme.active)
        .on_click(cx.listener(move |_, _, _, cx| cx.emit(MapEvent::Run { command: command.clone(), target: target.clone() })))
        .into_any_element()
}

fn render_item(group: usize, ix: usize, item: &MapItem, theme: &Theme, cx: &mut Context<ExtensionMap>) -> AnyElement {
    let tip: SharedString = item.detail.as_ref().map_or_else(|| item.label.clone(), |d| format!("{} · {d}", item.label)).into();
    let text = if item.tone == Tone::Muted { theme.text_dim } else { theme.text };
    let run = item.command.clone().map(|command| (command, item.id.clone()));
    let row = div()
        .id(("map-item", group * MAX_ITEMS + ix))
        .debug_selector(move || format!("map-item-{group}-{ix}"))
        .h(px(ITEM_HEIGHT))
        .mx_1()
        .px_2()
        .rounded(px(6.))
        .flex()
        .items_center()
        .gap_2()
        .child(ring(item.done, item.total, item.tone, theme))
        .child(one_line(div().flex_1().min_w_0()).text_size(px(12.5)).text_color(text).child(item.label.clone()))
        .children(item.detail.clone().map(|d| div().flex_shrink_0().text_size(px(11.)).text_color(theme.text_dim).child(d)))
        .tooltip(move |_, cx| tooltip_view(tip.clone(), cx));
    let Some((command, target)) = run else { return row.into_any_element() };
    row.cursor_pointer()
        .row_hover(theme.hover)
        .on_click(cx.listener(move |_, _, _, cx| cx.emit(MapEvent::Run { command: command.clone(), target: target.clone() })))
        .into_any_element()
}

/// The lines from each group down to the ones that need it, green once it's done.
fn render_lines(groups: &[Group], places: &[Place], theme: &Theme) -> impl IntoElement + use<> {
    let mut lines = Vec::new();
    for (group, to) in groups.iter().zip(places) {
        for (need, from) in groups.iter().zip(places).filter(|(need, from)| group.needs.contains(&need.id) && from.y < to.y) {
            let line = if need.tone == Tone::Success { Hsla::from(theme.success) } else { Hsla::from(theme.text_dim).alpha(0.6) };
            lines.push((route(*from, *to, places), line));
        }
    }
    canvas(
        |_, _, _| (),
        move |bounds: Bounds<Pixels>, _, window, _| {
            for (route, color) in lines {
                let at = |x: f32, y: f32| point(bounds.left() + px(x), bounds.top() + px(y));
                let mut path = PathBuilder::stroke(px(2.));
                path.move_to(at(route[0].0, route[0].1));
                for ends in route.windows(2) {
                    let ((x0, y0), (x1, y1)) = (ends[0], ends[1]);
                    if x0 == x1 {
                        path.line_to(at(x1, y1));
                    } else {
                        let bend = (y1 - y0) / 2.;
                        path.cubic_bezier_to(at(x1, y1), at(x0, y0 + bend), at(x1, y1 - bend));
                    }
                }
                if let Ok(path) = path.build() {
                    window.paint_path(path, color);
                }
            }
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

impl Focusable for ExtensionMap {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for ExtensionMap {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        let (places, width, height) = layout(&self.map.groups);
        let mut tree = div().relative().flex_shrink_0().mx_auto().w(px(width)).h(px(height)).child(render_lines(&self.map.groups, &places, &theme));
        for (at, (group, place)) in self.map.groups.iter().zip(&places).enumerate() {
            let border = match group.tone {
                Tone::Normal | Tone::Muted => Hsla::from(theme.border_subtle),
                tone => color(tone, &theme).alpha(0.55),
            };
            tree = tree.child(
                div()
                    .debug_selector(move || format!("map-group-{at}"))
                    .absolute()
                    .left(px(place.x))
                    .top(px(place.y))
                    .w(px(GROUP_WIDTH))
                    .h(px(place.height))
                    .rounded(px(12.))
                    .bg(theme.elevated)
                    .border_1()
                    .border_color(border)
                    .child(
                        div()
                            .h(px(GROUP_HEADER))
                            .px_3()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                one_line(div().flex_1().min_w_0())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(if group.tone == Tone::Muted { theme.text_dim } else { theme.text })
                                    .child(group.label.clone()),
                            )
                            .children(group.detail.clone().map(|d| div().flex_shrink_0().text_size(px(11.5)).text_color(color(group.tone, &theme)).child(d))),
                    )
                    .children(group.items.iter().enumerate().map(|(ix, item)| render_item(at, ix, item, &theme, cx))),
            );
        }
        div()
            .id("extension-map")
            .key_context("ExtensionMap")
            .track_focus(&self.focus_handle)
            .size_full()
            .overflow_scroll()
            .bg(theme.background)
            .child(
                div()
                    .p_6()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .min_w(px(width + 48.))
                    .child(div().text_size(px(18.)).font_weight(FontWeight::SEMIBOLD).text_color(theme.text).child(self.map.title.clone()))
                    .when(!self.map.meters.is_empty(), |el| el.child(div().flex().gap_3().children(self.map.meters.iter().enumerate().map(|(ix, m)| render_meter(ix, m, &theme, cx)))))
                    .children(self.map.text.clone().map(|t| div().text_size(px(12.)).text_color(theme.text_dim).child(t)))
                    .child(tree),
            )
    }
}

impl Item for ExtensionMap {
    fn tab_title(&self, _: &App) -> String {
        self.map.title.clone()
    }

    fn path(&self, _: &App) -> Option<PathBuf> {
        None
    }

    fn tab_icon(&self, _: &App) -> TabIcon {
        TabIcon::Ui(Icon::Puzzle)
    }

    fn saving(&self) -> Saving {
        Saving::Nothing
    }

    fn session(&self, _: &App) -> Option<(TabSession, Option<Rope>)> {
        // Only the extension can say what's on it by then.
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group(id: &str, needs: &[&str]) -> Group {
        let item = |n: u32| MapItem { id: format!("{id}{n}"), label: format!("Topic {n}"), detail: None, tone: Tone::Error, done: n, total: 8, command: Some("ask".into()) };
        Group { id: id.into(), label: id.into(), detail: None, tone: Tone::Normal, needs: needs.iter().map(|n| n.to_string()).collect(), items: (0..3).map(item).collect() }
    }

    fn map(groups: Vec<Group>) -> Map {
        let meter = Meter {
            id: "junior".into(),
            label: "Junior".into(),
            detail: Some("You are here".into()),
            done: 3,
            total: 9,
            tone: Tone::Warning,
            selected: true,
            command: Some("rank".into()),
        };
        Map { id: "skills".into(), title: "Skills".into(), text: None, meters: vec![meter], groups }
    }

    #[test]
    fn a_group_is_below_all_it_needs() {
        let groups = [group("basics", &[]), group("di", &["oop", "web"]), group("oop", &["basics"]), group("web", &["basics", "elsewhere"]), group("ef", &["di"])];
        assert_eq!(rows(&groups), [0, 2, 1, 1, 3]);
        let (places, width, height) = layout(&groups);
        assert_eq!(width, GROUP_WIDTH * 2. + GAP_X);
        assert!(places[4].y + places[4].height == height);
        assert_eq!(places[0].x, (width - GROUP_WIDTH) / 2., "one alone is in the middle");
        for (a, one) in places.iter().enumerate() {
            for other in &places[a + 1..] {
                let apart = one.x + GROUP_WIDTH <= other.x || other.x + GROUP_WIDTH <= one.x || one.y + one.height <= other.y || other.y + other.height <= one.y;
                assert!(apart, "{one:?} and {other:?} overlap");
            }
        }
        // Going round in a circle still ends, and places each.
        assert_eq!(layout(&[group("a", &["b"]), group("b", &["a"]), group("c", &["c"])]).0.len(), 3);
        assert_eq!(layout(&[]), (vec![], 0., 0.));
    }

    #[test]
    fn a_long_line_goes_between_the_groups_it_passes() {
        let groups = [group("web", &[]), group("a", &["web"]), group("b", &["web"]), group("c", &["web"]), group("end", &["b", "web"])];
        let (places, ..) = layout(&groups);
        let long = route(places[0], places[4], &places);
        assert_eq!(long.len(), 4);
        for (x, y) in &long[1..3] {
            assert!(places[1..4].iter().all(|p| *x < p.x || *x > p.x + GROUP_WIDTH), "({x}, {y}) is behind a group");
        }
        assert_eq!(route(places[0], places[1], &places).len(), 2, "next to each other: straight down");
    }

    #[test]
    fn a_map_is_checked_before_it_shows() {
        assert!(map(vec![group("a", &[])]).checked().is_ok());
        assert!(map(vec![group("a", &[]), group("a", &[])]).checked().unwrap_err().contains("the id a"));
        assert!(Map { title: String::new(), ..map(vec![]) }.checked().is_err());
        assert!(map((0..=MAX_GROUPS).map(|n| group(&n.to_string(), &[])).collect()).checked().is_err());
    }

    #[gpui::test]
    fn a_click_runs_its_command(cx: &mut gpui::TestAppContext) {
        use gpui::{Modifiers, VisualTestContext};
        cx.update(|cx| cx.set_global(Theme::blank_for_tests()));
        let window = cx.add_window(|_, cx| ExtensionMap::new("dojo".into(), map(vec![group("a", &[]), group("b", &["a"])]), cx));
        let view = window.root(cx).unwrap();
        let heard = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let log = heard.clone();
        cx.update(|cx| {
            cx.subscribe(&view, move |_, MapEvent::Run { command, target }: &MapEvent, _| log.borrow_mut().push((command.clone(), target.clone()))).detach();
        });
        let cx = &mut VisualTestContext::from_window(window.into(), cx);
        cx.simulate_resize(gpui::size(px(900.), px(700.)));
        cx.run_until_parked();
        let (a, b) = (cx.debug_bounds("map-group-0").unwrap(), cx.debug_bounds("map-group-1").unwrap());
        assert!(a.bottom() < b.top(), "b is under a, which it needs");
        let item = cx.debug_bounds("map-item-1-2").expect("the last item shows");
        assert!(b.contains(&item.center()));
        let meter = cx.debug_bounds("map-meter-0").expect("the meter shows");
        for at in [item.center(), meter.center()] {
            cx.simulate_mouse_move(at, None, Modifiers::default());
            cx.simulate_click(at, Modifiers::default());
            cx.run_until_parked();
        }
        assert_eq!(*heard.borrow(), [("ask".to_string(), "b2".to_string()), ("rank".to_string(), "junior".to_string())]);
        // Its next map takes this one's place.
        view.update(cx, |v, cx| v.set(map(vec![group("a", &[])]), cx));
        cx.run_until_parked();
        assert!(cx.debug_bounds("map-group-1").is_none());
    }
}
