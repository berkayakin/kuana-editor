//! A map an extension shows in a tab (`show-map`): meters across the top,
//! then groups of items drawn as a tree from the top down, each under the
//! groups it needs and joined to them, each item with a ring of how far it
//! is. Kuana places and draws all of it; the extension says what's on it,
//! and a click on an item or a meter runs one of its commands. The same extension's
//! next map with this id takes this one's place.
//!
//! The tree is as wide as the tab until the user zooms. Dragging the space
//! between groups moves all of it, dragging a group moves that one; where the
//! user put the groups is kept in `state.json`.

use std::{
    collections::{HashMap, HashSet},
    hash::{DefaultHasher, Hash as _, Hasher as _},
    path::PathBuf,
};

use gpui::{
    AnyElement, App, Bounds, Context, CursorStyle, DispatchPhase, EventEmitter, FocusHandle, Focusable, FontWeight, Hsla, InteractiveElement as _, IntoElement, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement as _, PathBuilder, PinchEvent, Pixels, Point, Render, ScrollEvent, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, actions, canvas, div, point, prelude::FluentBuilder as _, px,
};
use ropey::Rope;

use crate::{
    assets::Icon,
    extensions::ui_host::Tone,
    pane_item::{Item, Saving, TabIcon},
    state::{SessionState, TabSession},
    theme::Theme,
    ui::{HoverFill as _, icon_el, one_line, tooltip_view},
};

actions!(extension_map, [ZoomMapIn, ZoomMapOut, FitMap]);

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

const MIN_ZOOM: f32 = 0.3;
const MAX_ZOOM: f32 = 2.;
/// The tree isn't made smaller than this to fit the tab: its text has to be read.
const MIN_FIT: f32 = 0.6;
/// Around the tree, and how much of it always stays in sight.
const MARGIN: f32 = 24.;
const IN_SIGHT: f32 = 80.;
/// A press that moves less than this is a click.
const DRAG_FROM: f32 = 4.;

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

/// A line as Bézier curves, each from where the one before ended: its two
/// control points and its end. The first of all is where it starts.
type Line = ((f32, f32), Vec<[(f32, f32); 3]>);

/// The line along a route.
fn along(route: &[(f32, f32)]) -> Line {
    let curves = route.windows(2).map(|ends| {
        let ((x0, y0), (x1, y1)) = (ends[0], ends[1]);
        let bend = (y1 - y0) / 2.;
        [(x0, y0 + bend), (x1, y1 - bend), (x1, y1)]
    });
    (route[0], curves.collect())
}

/// The line between two groups when the user moved one of them: straight from
/// one to the other, between the sides that face each other.
fn direct(from: Place, to: Place) -> Line {
    let middle = |p: Place| (p.x + GROUP_WIDTH / 2., p.y + p.height / 2.);
    if to.y >= from.y + from.height {
        along(&[(middle(from).0, from.y + from.height), (middle(to).0, to.y)])
    } else if to.y + to.height <= from.y {
        along(&[(middle(from).0, from.y), (middle(to).0, to.y + to.height)])
    } else {
        let right = to.x > from.x;
        let (start, end) = ((from.x + if right { GROUP_WIDTH } else { 0. }, middle(from).1), (to.x + if right { 0. } else { GROUP_WIDTH }, middle(to).1));
        let bend = (end.0 - start.0) / 2.;
        (start, vec![[(start.0 + bend, start.1), (end.0 - bend, end.1), end]])
    }
}

/// The part of the tree that's fitted to the tab.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Frame {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    /// Where its top row begins.
    first: f32,
}

impl Frame {
    fn around(places: &[Place]) -> Frame {
        let Some(first) = places.first() else { return Frame::default() };
        let (mut left, mut top, mut right, mut bottom) = (first.x, first.y, first.x + GROUP_WIDTH, first.y + first.height);
        for p in places {
            (left, top) = (left.min(p.x), top.min(p.y));
            (right, bottom) = (right.max(p.x + GROUP_WIDTH), bottom.max(p.y + p.height));
        }
        let first = places.iter().filter(|p| p.y <= top).map(|p| p.x).fold(right, f32::min);
        Frame { x: left, y: top, width: right - left, height: bottom - top, first }
    }

    /// How large it's drawn to be as wide as the tab, never larger than life.
    fn fit(&self, tab: f32) -> f32 {
        if self.width <= 0. { 1. } else { ((tab - 2. * MARGIN) / self.width).clamp(MIN_FIT, 1.) }
    }

    /// Where the tree's 0, 0 is drawn before the user moves it: this in the
    /// middle, or its top row from the left when it's wider than the tab.
    fn origin(&self, tab: f32, zoom: f32) -> (f32, f32) {
        let left = (tab - self.width * zoom) / 2.;
        // A hair of rounding isn't wider.
        let x = if left >= MARGIN - 1. { left - self.x * zoom } else { MARGIN - self.first * zoom };
        (x, -self.y * zoom)
    }
}

/// What the pressed mouse moves.
#[derive(Clone, Debug)]
struct Drag {
    /// A group's id; none: the whole tree.
    group: Option<String>,
    /// Where the mouse was, and what it moves, when it was pressed.
    mouse: Point<Pixels>,
    was: (f32, f32),
    /// It moved far enough not to be a click.
    begun: bool,
}

pub enum MapEvent {
    Run { command: String, target: String },
}

pub struct ExtensionMap {
    extension: String,
    map: Map,
    /// Where Kuana puts each group.
    places: Vec<Place>,
    /// How far from there the user moved some, by id.
    moved: HashMap<String, (f32, f32)>,
    frame: Frame,
    /// None: as wide as the tab.
    zoom: Option<f32>,
    /// ⌘/Ctrl-scrolling not yet turned into a zoom step (trackpads send small deltas).
    zoom_rest: f32,
    /// How far the user moved the tree, in the tab's pixels.
    pan: (f32, f32),
    /// Where the tree's part of the tab was last drawn.
    area: Option<Bounds<Pixels>>,
    drag: Option<Drag>,
    /// The last press was a drag: its end isn't a click.
    dragged: bool,
    focus_handle: FocusHandle,
}

impl EventEmitter<MapEvent> for ExtensionMap {}

impl ExtensionMap {
    pub fn new(extension: String, map: Map, cx: &mut Context<Self>) -> Self {
        let mut new = Self {
            extension,
            map,
            places: Vec::new(),
            moved: HashMap::new(),
            frame: Frame::default(),
            zoom: None,
            zoom_rest: 0.,
            pan: (0., 0.),
            area: None,
            drag: None,
            dragged: false,
            focus_handle: cx.focus_handle(),
        };
        new.start();
        new
    }

    /// A map not shown before: fitted to the tab, its groups where the user
    /// left them.
    fn start(&mut self) {
        self.places = layout(&self.map.groups).0;
        self.moved = SessionState::load().map_groups.remove(&self.key()).unwrap_or_default();
        self.drag = None;
        self.fit();
    }

    /// What the places of its groups are kept under. An extension can show
    /// trees of different things under one id, so the title counts too.
    fn key(&self) -> String {
        format!("{}/{}/{}", self.extension, self.map.id, self.map.title)
    }

    /// Where each group is drawn, before zooming.
    fn placed(&self) -> Vec<Place> {
        let moved = |group: &Group| self.moved.get(&group.id).copied().unwrap_or_default();
        self.map.groups.iter().zip(&self.places).map(|(g, p)| Place { x: p.x + moved(g).0, y: p.y + moved(g).1, ..*p }).collect()
    }

    fn fit(&mut self) {
        self.frame = Frame::around(&self.placed());
        (self.zoom, self.zoom_rest, self.pan) = (None, 0., (0., 0.));
    }

    /// How large the tree is drawn, and where its 0, 0 is in its part of the tab.
    fn look(&self) -> (f32, (f32, f32)) {
        let tab = self.area.map_or(0., |a| f32::from(a.size.width));
        let zoom = self.zoom.unwrap_or_else(|| self.frame.fit(tab));
        let (x, y) = self.frame.origin(tab, zoom);
        (zoom, (x + self.pan.0, y + self.pan.1))
    }

    /// Moves the tree, but never out of sight.
    fn pan_to(&mut self, pan: (f32, f32)) {
        self.pan = pan;
        let Some(area) = self.area else { return };
        let (all, (zoom, (x, y))) = (Frame::around(&self.placed()), self.look());
        let back = |start: f32, size: f32, tab: f32| {
            let start_in_tab = start.min(tab - IN_SIGHT).max(IN_SIGHT.min(size) - size);
            start_in_tab - start
        };
        self.pan.0 += back(x + all.x * zoom, all.width * zoom, area.size.width.into());
        self.pan.1 += back(y + all.y * zoom, all.height * zoom, area.size.height.into());
    }

    /// Zooms; what's at `at` (in the window) stays there, or what's in the middle.
    fn zoom_to(&mut self, zoom: f32, at: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        let Some(area) = self.area else { return };
        let at = at.unwrap_or(area.center()) - area.origin;
        let (at, (old, origin)) = ((f32::from(at.x), f32::from(at.y)), self.look());
        let zoom = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        let home = self.frame.origin(area.size.width.into(), zoom);
        self.zoom = Some(zoom);
        self.pan_to((at.0 - (at.0 - origin.0) * zoom / old - home.0, at.1 - (at.1 - origin.1) * zoom / old - home.1));
        cx.notify();
    }

    /// To the next tenth, up or down.
    fn zoom_step(&mut self, up: bool, at: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        let tenths = self.look().0 * 10.;
        // A zoom that is a tenth already may be a hair off.
        let next = if up { (tenths + 0.01).floor() + 1. } else { (tenths - 0.01).ceil() - 1. };
        self.zoom_to(next / 10., at, cx);
    }

    fn on_scroll(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let delta = event.delta.pixel_delta(px(20.));
        let (x, y) = (f32::from(delta.x), f32::from(delta.y));
        if event.modifiers.secondary(cx) {
            self.zoom_rest += y;
            // About one wheel notch per step.
            while self.zoom_rest.abs() >= 20. {
                let up = self.zoom_rest > 0.;
                self.zoom_rest -= if up { 20. } else { -20. };
                self.zoom_step(up, Some(event.position), cx);
            }
            return;
        }
        // ⇧ + wheel goes sideways, where the system doesn't do that itself.
        let (x, y) = if event.modifiers.shift && x == 0. { (y, 0.) } else { (x, y) };
        self.pan_to((self.pan.0 + x, self.pan.1 + y));
        cx.notify();
    }

    fn press(&mut self, group: Option<String>, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        window.focus(&self.focus_handle, cx);
        let was = group.as_ref().map_or(self.pan, |id| self.moved.get(id).copied().unwrap_or_default());
        self.drag = Some(Drag { group, mouse: event.position, was, begun: false });
        self.dragged = false;
        cx.notify();
    }

    fn drag_to(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        // Let go outside the window.
        if event.pressed_button != Some(MouseButton::Left) {
            return self.drop_it(cx);
        }
        let zoom = self.look().0;
        let Some(drag) = &mut self.drag else { return };
        let by = event.position - drag.mouse;
        let (x, y) = (f32::from(by.x), f32::from(by.y));
        if !drag.begun && x.hypot(y) < DRAG_FROM {
            return;
        }
        drag.begun = true;
        self.dragged = true;
        let was = drag.was;
        match drag.group.clone() {
            Some(id) => {
                self.moved.insert(id, (was.0 + x / zoom, was.1 + y / zoom));
            }
            None => self.pan_to((was.0 + x, was.1 + y)),
        }
        cx.notify();
    }

    fn drop_it(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.drag.take() else { return };
        if drag.begun && drag.group.is_some() {
            self.keep(cx);
        }
        cx.notify();
    }

    /// Puts every group back where Kuana placed it.
    fn put_back(&mut self, cx: &mut Context<Self>) {
        self.moved.clear();
        self.keep(cx);
        self.fit();
        cx.notify();
    }

    fn keep(&self, cx: &App) {
        let (key, moved) = (self.key(), self.moved.clone());
        let mut hasher = DefaultHasher::new();
        key.hash(&mut hasher);
        SessionState::change_soon("map_groups", hasher.finish(), move |state| {
            if moved.is_empty() {
                state.map_groups.remove(&key);
            } else {
                state.map_groups.insert(key.clone(), moved.clone());
            }
        });
        crate::state::write_soon(cx).detach();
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
        if self.map == map {
            return;
        }
        let key = self.key();
        self.map = map;
        if self.key() == key {
            let places = layout(&self.map.groups).0;
            // Only what's on it changed: the user keeps their view of it.
            if places != self.places {
                self.places = places;
                self.frame = Frame::around(&self.placed());
            }
        } else {
            self.start();
        }
        cx.notify();
    }

    /// The − 73% + bar over the tree; the percentage fits it to the tab.
    fn zoom_bar(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let button = |id: &'static str, icon: Icon| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .size(px(22.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(5.))
                .cursor_pointer()
                .hover_bg(theme.hover)
                .child(icon_el(icon, px(12.), theme.text_muted.into()))
        };
        div()
            .absolute()
            .bottom(px(10.))
            .right(px(12.))
            // A press on it isn't one on the tree.
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .flex()
            .items_center()
            .p(px(2.))
            .rounded(px(7.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.elevated)
            .text_size(px(11.5))
            .text_color(theme.text_muted)
            .when(!self.moved.is_empty(), |el| {
                el.child(button("map-put-back", Icon::Undo).tooltip(|_, cx| tooltip_view("Put All Groups Back", cx)).on_click(cx.listener(|m, _, _, cx| m.put_back(cx))))
            })
            .child(button("map-zoom-out", Icon::Minus).on_click(cx.listener(|m, _, _, cx| m.zoom_step(false, None, cx))))
            .child(
                div()
                    .id("map-fit")
                    .debug_selector(|| "map-fit".into())
                    .min_w(px(40.))
                    .flex()
                    .justify_center()
                    .cursor_pointer()
                    .hover(|s| s.text_color(theme.text))
                    .tooltip(|_, cx| tooltip_view("Fit to the Tab", cx))
                    .on_click(cx.listener(|m, _, _, cx| {
                        m.fit();
                        cx.notify();
                    }))
                    .child(format!("{}%", (self.look().0 * 100.).round())),
            )
            .child(button("map-zoom-in", Icon::Plus).on_click(cx.listener(|m, _, _, cx| m.zoom_step(true, None, cx))))
    }

    /// Follows the mouse while it's pressed, wherever it goes.
    fn drag_tracker(cx: &Context<Self>) -> impl IntoElement + use<> {
        let this = cx.entity().downgrade();
        canvas(
            |_, _, _| (),
            move |_, _, window, _| {
                window.set_window_cursor_style(CursorStyle::ClosedHand);
                let moving = this.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture {
                        moving.update(cx, |m, cx| m.drag_to(event, cx)).ok();
                    }
                });
                window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture && event.button == MouseButton::Left {
                        this.update(cx, |m, cx| m.drop_it(cx)).ok();
                    }
                });
            },
        )
        .absolute()
        .size_0()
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
fn ring(done: u32, total: u32, tone: Tone, zoom: f32, theme: &Theme) -> AnyElement {
    let (on, off) = (color(tone, theme), Hsla::from(theme.text_dim).alpha(0.35));
    if total > 0 && done >= total {
        let check = icon_el(Icon::Check, px((RING - 6.) * zoom), theme.background.into());
        return div().flex_shrink_0().size(px(RING * zoom)).rounded_full().bg(on).flex().items_center().justify_center().child(check).into_any_element();
    }
    canvas(
        |_, _, _| (),
        move |bounds: Bounds<Pixels>, _, window, _| {
            let (center, radius) = (bounds.center(), (RING / 2. - 1.5) * zoom);
            let at = |part: f32| {
                let angle = part * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
                point(center.x + px(radius * angle.cos()), center.y + px(radius * angle.sin()))
            };
            let mut arc = |from: f32, to: f32, color: Hsla| {
                let mut path = PathBuilder::stroke(px(2.5 * zoom));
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
    .size(px(RING * zoom))
    .into_any_element()
}

fn render_meter(ix: usize, meter: &Meter, theme: &Theme, cx: &mut Context<ExtensionMap>) -> AnyElement {
    let part = if meter.total == 0 { 0. } else { (meter.done as f32 / meter.total as f32).min(1.) };
    let shown = div()
        .id(("map-meter", ix))
        .debug_selector(move || format!("map-meter-{ix}"))
        .flex_1()
        .min_w(px(100.))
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
                .when(part >= 1., |el| el.child(ring(1, 1, meter.tone, 1., theme)))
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

fn render_item(group: usize, ix: usize, item: &MapItem, zoom: f32, theme: &Theme, cx: &mut Context<ExtensionMap>) -> AnyElement {
    let tip: SharedString = item.detail.as_ref().map_or_else(|| item.label.clone(), |d| format!("{} · {d}", item.label)).into();
    let text = if item.tone == Tone::Muted { theme.text_dim } else { theme.text };
    let run = item.command.clone().map(|command| (command, item.id.clone()));
    let row = div()
        .id(("map-item", group * MAX_ITEMS + ix))
        .debug_selector(move || format!("map-item-{group}-{ix}"))
        .h(px(ITEM_HEIGHT * zoom))
        .mx(px(4. * zoom))
        .px(px(8. * zoom))
        .rounded(px(6. * zoom))
        .flex()
        .items_center()
        .gap(px(8. * zoom))
        .child(ring(item.done, item.total, item.tone, zoom, theme))
        .child(one_line(div().flex_1().min_w_0()).text_size(px(12.5 * zoom)).text_color(text).child(item.label.clone()))
        .children(item.detail.clone().map(|d| div().flex_shrink_0().text_size(px(11. * zoom)).text_color(theme.text_dim).child(d)))
        .tooltip(move |_, cx| tooltip_view(tip.clone(), cx));
    let Some((command, target)) = run else { return row.into_any_element() };
    row.cursor_pointer()
        .row_hover(theme.hover)
        .on_click(cx.listener(move |map, _, _, cx| {
            if !map.dragged {
                cx.emit(MapEvent::Run { command: command.clone(), target: target.clone() });
            }
        }))
        .into_any_element()
}

/// The line from each group to each that needs it. `home` is where Kuana
/// placed them, `places` where they are: a line between two that weren't
/// moved keeps clear of the others that weren't.
fn lines(groups: &[Group], home: &[Place], places: &[Place]) -> Vec<(usize, Line)> {
    let still: Vec<Place> = home.iter().zip(places).filter(|(h, p)| h == p).map(|(_, p)| *p).collect();
    let mut lines = Vec::new();
    for (to, group) in groups.iter().enumerate() {
        // Going round in a circle, one of them is above what it needs: no line.
        for from in (0..groups.len()).filter(|from| group.needs.contains(&groups[*from].id) && home[*from].y < home[to].y) {
            let unmoved = home[from] == places[from] && home[to] == places[to];
            lines.push((from, if unmoved { along(&route(places[from], places[to], &still)) } else { direct(places[from], places[to]) }));
        }
    }
    lines
}

/// Draws the lines, green from a group that's done.
fn render_lines(groups: &[Group], lines: Vec<(usize, Line)>, zoom: f32, theme: &Theme) -> impl IntoElement + use<> {
    let color = |from: usize| if groups[from].tone == Tone::Success { Hsla::from(theme.success) } else { Hsla::from(theme.text_dim).alpha(0.6) };
    let lines: Vec<(Line, Hsla)> = lines.into_iter().map(|(from, line)| (line, color(from))).collect();
    canvas(
        |_, _, _| (),
        move |bounds: Bounds<Pixels>, _, window, _| {
            for ((start, curves), color) in lines {
                let at = |(x, y): (f32, f32)| point(bounds.left() + px(x * zoom), bounds.top() + px(y * zoom));
                let mut path = PathBuilder::stroke(px(2. * zoom));
                path.move_to(at(start));
                let mut from = start;
                for [a, b, end] in curves {
                    if from.0 == end.0 {
                        path.line_to(at(end));
                    } else {
                        path.cubic_bezier_to(at(end), at(a), at(b));
                    }
                    from = end;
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
        let (zoom, (x, y)) = self.look();
        let places = self.placed();
        let lines = lines(&self.map.groups, &self.places, &places);
        let mut tree = div().absolute().left(px(x)).top(px(y)).size_0().child(render_lines(&self.map.groups, lines, zoom, &theme));
        // The ones the user moved lie on the others, the one in hand on top.
        let held = self.drag.as_ref().and_then(|d| d.group.as_deref());
        let mut order: Vec<usize> = (0..places.len()).collect();
        order.sort_by_key(|at| {
            let id = &self.map.groups[*at].id;
            (held == Some(id.as_str()), self.moved.contains_key(id))
        });
        for at in order {
            let (group, place, id) = (&self.map.groups[at], places[at], self.map.groups[at].id.clone());
            let border = match group.tone {
                Tone::Normal | Tone::Muted => Hsla::from(theme.border_subtle),
                tone => color(tone, &theme).alpha(0.55),
            };
            tree = tree.child(
                div()
                    .debug_selector(move || format!("map-group-{at}"))
                    .absolute()
                    .left(px(place.x * zoom))
                    .top(px(place.y * zoom))
                    .w(px(GROUP_WIDTH * zoom))
                    .h(px(place.height * zoom))
                    .rounded(px(12. * zoom))
                    // Nothing under it hears the mouse, but the wheel moves the tree.
                    .block_mouse_except_scroll()
                    .on_mouse_down(MouseButton::Left, cx.listener(move |map, event, window, cx| map.press(Some(id.clone()), event, window, cx)))
                    .bg(theme.elevated)
                    .border_1()
                    .border_color(border)
                    .child(
                        div()
                            .h(px(GROUP_HEADER * zoom))
                            .px(px(12. * zoom))
                            .flex()
                            .items_center()
                            .gap(px(8. * zoom))
                            .cursor(CursorStyle::OpenHand)
                            .text_size(px(14. * zoom))
                            .child(
                                one_line(div().flex_1().min_w_0())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(if group.tone == Tone::Muted { theme.text_dim } else { theme.text })
                                    .child(group.label.clone()),
                            )
                            .children(group.detail.clone().map(|d| div().flex_shrink_0().text_size(px(11.5 * zoom)).text_color(color(group.tone, &theme)).child(d))),
                    )
                    .children(group.items.iter().enumerate().map(|(ix, item)| render_item(at, ix, item, zoom, &theme, cx))),
            );
        }
        let this = cx.entity().downgrade();
        let measure = canvas(
            move |bounds, _, cx| {
                // Drawn again once its size is known: the tree is fitted to it.
                cx.defer(move |cx| {
                    this.update(cx, |m, cx| {
                        if m.area != Some(bounds) {
                            m.area = Some(bounds);
                            cx.notify();
                        }
                    })
                    .ok();
                });
            },
            |_, _, _, _| (),
        );
        div()
            .id("extension-map")
            .key_context("ExtensionMap")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|m, _: &ZoomMapIn, _, cx| m.zoom_step(true, None, cx)))
            .on_action(cx.listener(|m, _: &ZoomMapOut, _, cx| m.zoom_step(false, None, cx)))
            .on_action(cx.listener(|m, _: &FitMap, _, cx| {
                m.fit();
                cx.notify();
            }))
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(theme.background)
            .child(
                div()
                    .id("map-head")
                    .flex_shrink_0()
                    // In a small tab at least half of it is the tree's.
                    .max_h(gpui::relative(0.5))
                    .overflow_y_scroll()
                    .child(
                        div()
                            .px_6()
                            .pt_6()
                            .pb_4()
                            .flex()
                            .flex_col()
                            .gap_4()
                            .child(div().text_size(px(18.)).font_weight(FontWeight::SEMIBOLD).text_color(theme.text).child(self.map.title.clone()))
                            .when(!self.map.meters.is_empty(), |el| el.child(div().flex().flex_wrap().gap_3().children(self.map.meters.iter().enumerate().map(|(ix, m)| render_meter(ix, m, &theme, cx)))))
                            .children(self.map.text.clone().map(|t| div().text_size(px(12.)).text_color(theme.text_dim).child(t))),
                    ),
            )
            .child(
                div()
                    .id("map-tree")
                    .debug_selector(|| "map-tree".into())
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .on_mouse_down(MouseButton::Left, cx.listener(|map, event, window, cx| map.press(None, event, window, cx)))
                    .on_scroll(cx.listener(Self::on_scroll))
                    .on_pinch(cx.listener(|map, event: &PinchEvent, _, cx| map.zoom_to(map.look().0 * (1. + event.delta), Some(event.position), cx)))
                    .child(measure.absolute().size_full())
                    .when(self.area.is_some(), |el| el.child(tree).child(self.zoom_bar(&theme, cx)))
                    .when(self.drag.is_some(), |el| el.child(Self::drag_tracker(cx))),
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
    fn a_line_to_a_moved_group_joins_the_sides_that_face() {
        let at = |x: f32, y: f32| Place { x, y, height: 100. };
        let ends = |to: Place| {
            let (start, curves) = direct(at(0., 0.), to);
            (start, curves.last().unwrap()[2])
        };
        let half = GROUP_WIDTH / 2.;
        assert_eq!(ends(at(400., 300.)), ((half, 100.), (400. + half, 300.)), "under it");
        assert_eq!(ends(at(400., -300.)), ((half, 0.), (400. + half, -200.)), "over it");
        assert_eq!(ends(at(400., 20.)), ((GROUP_WIDTH, 50.), (400., 70.)), "to its right");
        assert_eq!(ends(at(-400., 20.)), ((0., 50.), (GROUP_WIDTH - 400., 70.)), "to its left");

        // One moved away leaves the others' lines as they were, and its own follows it.
        let groups = [group("web", &[]), group("a", &["web"]), group("b", &["web"])];
        let (home, ..) = layout(&groups);
        let mut places = home.clone();
        places[2] = Place { x: 900., y: -400., ..home[2] };
        let (before, after) = (lines(&groups, &home, &home), lines(&groups, &home, &places));
        assert_eq!((before.len(), after.len()), (2, 2));
        assert_eq!(before[0], after[0]);
        assert_eq!(after[1].1, direct(places[0], places[2]));
        assert!(lines(&[group("a", &["b"]), group("b", &["a"])], &home[..2], &home[..2]).len() < 2, "no line up in a circle");
    }

    #[test]
    fn a_wide_tree_is_fitted_to_the_tab() {
        let frame = Frame { x: -50., y: 10., width: 1000., height: 400., first: 200. };
        assert_eq!(frame.fit(2000.), 1., "never larger than life");
        let zoom = frame.fit(848.);
        assert_eq!(zoom, 0.8);
        assert_eq!(frame.origin(848., zoom), (MARGIN + 40., -8.));
        assert_eq!(frame.fit(100.), MIN_FIT, "never too small to read");
        assert_eq!(frame.origin(100., MIN_FIT).0, MARGIN - 200. * MIN_FIT, "then its top row from the left");
        assert_eq!(Frame::around(&[]).fit(500.), 1.);
    }

    /// A map in a window of its own.
    fn open(map: Map, width: f32, cx: &mut gpui::TestAppContext) -> (gpui::Entity<ExtensionMap>, &mut gpui::VisualTestContext) {
        cx.update(|cx| {
            cx.set_global(Theme::blank_for_tests());
            crate::keymap::install(cx);
        });
        let window = cx.add_window(|_, cx| ExtensionMap::new("dojo".into(), map, cx));
        let view = window.root(cx).unwrap();
        let cx = gpui::VisualTestContext::from_window(window.into(), cx).into_mut();
        cx.simulate_resize(gpui::size(px(width), px(700.)));
        cx.run_until_parked();
        (view, cx)
    }

    fn drag(from: Point<Pixels>, by: (f32, f32), cx: &mut gpui::VisualTestContext) {
        let to = from + point(px(by.0), px(by.1));
        cx.simulate_mouse_move(from, None, Default::default());
        cx.simulate_mouse_down(from, MouseButton::Left, Default::default());
        cx.simulate_mouse_move(to, MouseButton::Left, Default::default());
        cx.simulate_mouse_up(to, MouseButton::Left, Default::default());
        cx.run_until_parked();
    }

    /// How far it went, to a tenth of a pixel.
    fn went(from: Bounds<Pixels>, to: Bounds<Pixels>) -> (f32, f32) {
        let round = |p: Pixels| (f32::from(p) * 10.).round() / 10.;
        (round(to.left() - from.left()), round(to.top() - from.top()))
    }

    #[gpui::test]
    fn it_zooms_and_moves(cx: &mut gpui::TestAppContext) {
        let wide = |title: &str| Map { title: title.into(), ..map(["a", "b", "c", "d", "e"].map(|id| group(id, &[])).to_vec()) };
        let (view, cx) = open(wide("Zooms"), 1100., cx);
        let tree = cx.debug_bounds("map-tree").unwrap();
        let (first, last) = (cx.debug_bounds("map-group-0").unwrap(), cx.debug_bounds("map-group-4").unwrap());
        assert!(tree.left() < first.left() && last.right() < tree.right(), "all of it is in the tab");
        assert!(cx.debug_bounds("map-meter-0").unwrap().right() < tree.right());
        let zoom = |cx: &mut gpui::VisualTestContext| view.read_with(cx, |m, _| m.look().0);
        assert!(zoom(cx) > 0.7 && zoom(cx) < 0.8, "{}", zoom(cx));

        view.update_in(cx, |m, window, cx| window.focus(&m.focus_handle, cx));
        for (keys, then) in [("secondary-+", 0.8), ("secondary-=", 0.9), ("secondary--", 0.8), ("secondary--", 0.7)] {
            cx.simulate_keystrokes(&keys.replace("secondary", if cfg!(target_os = "macos") { "cmd" } else { "ctrl" }));
            cx.run_until_parked();
            assert!((zoom(cx) - then).abs() < 0.001, "{keys}: {}", zoom(cx));
        }

        // Ctrl + wheel zooms at the mouse.
        let under = cx.debug_bounds("map-group-1").unwrap().origin;
        let modifiers = cx.update(|_, cx| gpui::Modifiers::secondary_key(cx));
        cx.simulate_event(ScrollEvent {
            position: under,
            delta: gpui::ScrollDelta::Pixels(point(px(0.), px(20.))),
            modifiers,
            ..Default::default()
        });
        cx.run_until_parked();
        assert!((zoom(cx) - 0.8).abs() < 0.001);
        assert_eq!(went(Bounds::new(under, Default::default()), cx.debug_bounds("map-group-1").unwrap()), (0., 0.));

        // The space between groups moves all of it, but never out of sight.
        let before = cx.debug_bounds("map-group-1").unwrap();
        let space = point(tree.center().x, tree.bottom() - px(60.));
        drag(space, (-60., -40.), cx);
        assert_eq!(went(before, cx.debug_bounds("map-group-1").unwrap()), (-60., -40.));
        drag(space, (-9000., -9000.), cx);
        assert!(cx.debug_bounds("map-group-4").unwrap().right() >= tree.left() + px(IN_SIGHT - 1.));

        cx.simulate_keystrokes(if cfg!(target_os = "macos") { "cmd-0" } else { "ctrl-0" });
        cx.run_until_parked();
        assert_eq!(went(first, cx.debug_bounds("map-group-0").unwrap()), (0., 0.), "as at first");

        // Beside something else: the tree keeps its part of a small tab.
        cx.simulate_resize(gpui::size(px(260.), px(400.)));
        cx.run_until_parked();
        assert!(cx.debug_bounds("map-tree").unwrap().size.height >= px(200.));
        assert_eq!(cx.debug_bounds("map-group-0").unwrap().left(), px(MARGIN));
    }

    #[gpui::test]
    fn a_group_stays_where_it_was_dragged(cx: &mut gpui::TestAppContext) {
        let two = |title: &str| Map { title: title.into(), ..map(vec![group("a", &[]), group("b", &["a"])]) };
        let (view, cx) = open(two("Moves"), 900., cx);
        let heard = std::rc::Rc::new(std::cell::Cell::new(0));
        let log = heard.clone();
        cx.update(|_, cx| cx.subscribe(&view, move |_, _: &MapEvent, _| log.set(log.get() + 1)).detach());
        let (a, b) = (cx.debug_bounds("map-group-0").unwrap(), cx.debug_bounds("map-group-1").unwrap());
        // Held by an item: that's not a click on it.
        drag(cx.debug_bounds("map-item-1-1").unwrap().center(), (120., -30.), cx);
        assert_eq!(went(b, cx.debug_bounds("map-group-1").unwrap()), (120., -30.));
        assert_eq!(went(a, cx.debug_bounds("map-group-0").unwrap()), (0., 0.), "only that one");
        assert_eq!(heard.get(), 0);
        // A hand that shakes still clicks.
        drag(cx.debug_bounds("map-item-1-1").unwrap().center(), (1., 1.), cx);
        assert_eq!(heard.get(), 1);

        // Its next map, another one under the same id, and this one again later.
        let mut next = two("Moves");
        next.groups[0].items[0].done = 5;
        view.update(cx, |m, cx| m.set(next, cx));
        cx.run_until_parked();
        assert_eq!(went(b, cx.debug_bounds("map-group-1").unwrap()), (120., -30.));
        view.update(cx, |m, cx| m.set(two("Another"), cx));
        cx.run_until_parked();
        assert_eq!(went(b, cx.debug_bounds("map-group-1").unwrap()), (0., 0.));
        view.update(cx, |m, cx| m.set(two("Moves"), cx));
        cx.run_until_parked();
        let (a, b_now) = (cx.debug_bounds("map-group-0").unwrap(), cx.debug_bounds("map-group-1").unwrap());
        assert_eq!(went(a, b_now).0, 120., "kept");

        let back = cx.debug_bounds("map-put-back").expect("a way back").center();
        cx.simulate_click(back, Default::default());
        cx.run_until_parked();
        assert_eq!(went(b, cx.debug_bounds("map-group-1").unwrap()), (0., 0.));
        assert!(cx.debug_bounds("map-put-back").is_none());
        assert!(SessionState::load().map_groups.keys().all(|k| k != "dojo/skills/Moves"));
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
