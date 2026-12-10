//! The title bar as a row of its own, for when `tools_location` puts the
//! tool buttons there instead of on the activity bar: the traffic lights (or
//! the app menu) and the project and branch at its start, the tools
//! (`Workspace::activity_tools`) at its end, groups between hairlines and the
//! less important ones in a More menu when the window is narrow. The editor's
//! and the sidebar's tabs are in the tab row under it (`sidebar_tabs.rs`).

use super::activity_bar::{Tool, fit_tools, more_entries, tools_in_title_bar, with_tool_tooltip};
use super::*;

/// A button (`bar_button`'s 30pt square) and the gap after it.
const BUTTON: f32 = 32.;
/// The line between groups with its margins.
const SEPARATOR: f32 = 13.;
/// The row's free space kept for moving the window, at the least.
const DRAG_ROOM: f32 = 80.;
/// The most the run widget's configuration button takes.
const CONFIG_ROOM: f32 = 220.;

impl Workspace {
    /// Whether the window has the title bar row: the tools are in it, and
    /// Welcome Setup (which lays out its own top) isn't showing.
    pub(super) fn has_title_row(&self, cx: &App) -> bool {
        // Zen mode hides it, until the sidebar is opened in it: its view tabs
        // sit under this row, clear of the traffic lights.
        tools_in_title_bar(cx) && self.onboarding.is_none() && (self.zen.is_none() || self.show_sidebar)
    }

    /// The title bar row, as tall as the tab row it stands in for, so the
    /// traffic lights keep their place. Its free parts move the window.
    pub(super) fn render_title_row(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let mac = cfg!(target_os = "macos");
        let lead = if mac && !window.is_fullscreen() { 82. } else { GAP + 4. };
        let draws_controls = crate::window_frame::draws_controls(window);
        let controls = if draws_controls { super::title_bar::window_controls_width() } else { GAP + 2. };
        let free = f32::from(self.viewport.width) - lead - controls - DRAG_ROOM;
        // The project and branch may take half the free room; the tools the rest.
        let chips_room = (free / 2.).max(0.);
        let chips_width = self.chip_fit(chips_room, false, window, cx).map_or(0., |(_, width)| width);
        let theme = Theme::get(cx);
        let line = theme.classic.then(|| crate::ui::separator(theme));
        div()
            .id("title-row")
            .flex()
            .flex_shrink_0()
            .items_center()
            .w_full()
            .h(px(TAB_STRIP_HEIGHT - 1.))
            // Classic: a line under it, 1pt taller so its content stays put.
            // The tab row's tabs start at its top, where without this row the
            // window's edge is.
            .when_some(line, |el, line| el.h(px(TAB_STRIP_HEIGHT)).border_b_1().border_color(line))
            .child(window_drag_area("title-row-lead").flex_shrink_0().w(px(lead)))
            .when(app_menu::APP_MENU_IN_TITLE_BAR, |el| el.child(self.render_app_menu(cx)).child(div().flex_shrink_0().w(px(GAP))))
            .children(self.render_title_chips(chips_room, false, window, cx))
            .child(window_drag_area("title-row-free").flex_1().min_w(px(GAP)))
            .child(self.render_title_tools(free - chips_width, cx))
            .map(|el| match draws_controls {
                false => el.child(window_drag_area("title-row-end").flex_shrink_0().w(px(controls))),
                true => el.child(div().w(px(GAP)).h_full().flex_shrink_0()).child(self.render_window_controls(window, cx)),
            })
    }

    /// The tools as icon buttons in `room`: an open panel or page in the
    /// accent, Run and Stop in their own colors.
    fn render_title_tools(&self, room: f32, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = crate::ui::chrome_theme(Theme::get(cx));
        let tools = self.activity_tools(cx);
        // The groups' separators, about as many as show; the configuration's
        // button before Run as long as Run fits beside it.
        let room = room - 2. * SEPARATOR;
        let with_config = fit_tools(&tools, room - CONFIG_ROOM, BUTTON);
        let config = with_config.iter().any(|&ix| tools[ix].id == "run");
        let shown = if config { with_config } else { fit_tools(&tools, room, BUTTON) };
        let hidden: Vec<usize> = (0..tools.len()).filter(|ix| !shown.contains(ix)).collect();
        let mut row: Vec<AnyElement> = Vec::new();
        let mut last_group = None;
        for &ix in &shown {
            let tool = &tools[ix];
            if last_group.is_some_and(|group| group != tool.group) {
                row.push(separator(&theme));
            }
            last_group = Some(tool.group);
            if tool.id == "run" && config {
                row.push(self.render_run_config(&theme, cx));
            }
            let button = self.title_tool_button(tool, &theme, cx);
            // Without its button, the dropdown opens under Run.
            if tool.id == "run" && !config {
                let bounds = self.run_button_bounds.clone();
                row.push(div().relative().child(button).child(record_bounds(bounds, true)).into_any_element());
            } else {
                row.push(button);
            }
        }
        if !hidden.is_empty() {
            let entries = more_entries(&tools, &hidden);
            let lit = hidden.iter().any(|&ix| tools[ix].on);
            let (color, hover) = if lit { (theme.accent.into(), None) } else { (theme.text_dim.into(), Some(theme.text.into())) };
            row.push(
                self.bar_button("title-more", Icon::More, color, hover, cx, move |ws, event, window, cx| {
                    ws.show_more_tools(&entries, event.position(), window, cx)
                })
                .into_any_element(),
            );
        }
        div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(BUTTON - 30.))
            // Over the title bar's drag area (Windows): see `render_title_lead`.
            .when(cfg!(windows), |el| el.occlude())
            .children(row)
    }

    /// The run widget's configuration button, before Run: what Run and
    /// Debug run (Current File and the file's name, or the configuration's)
    /// and a ▾; clicking it opens the dropdown under it.
    fn render_run_config(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let (icon, name, file) = match &self.run_selection {
            RunSelection::CurrentFile => (Icon::FileCode, "Current File".to_string(), self.current_file_name(cx)),
            RunSelection::Config(target) => {
                // `Run 'app.py'` shows as `app.py`; other names as they are.
                let name = match target.name.strip_prefix("Run ") {
                    Some(file) => file.trim_matches('\'').to_string(),
                    None => target.name.clone(),
                };
                (super::running::run_icon(target), name, None)
            }
        };
        let bounds = self.run_button_bounds.clone();
        div()
            .id("run-config")
            .relative()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(6.))
            .h(px(26.))
            .max_w(px(CONFIG_ROOM - 4.))
            .mr(px(2.))
            .pl(px(8.))
            .pr(px(6.))
            .rounded(px(7.))
            .cursor_pointer()
            .text_size(px(12.5))
            .text_color(theme.text)
            .hover_fill(theme.hover, theme.active)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|ws, _, window, cx| ws.show_run_menu_at_button(window, cx)))
            .child(crate::ui::icon_el(icon, px(13.), theme.text_muted.into()))
            .child(div().whitespace_nowrap().child(ellipsize(&name, 24)))
            .when_some(file, |el, file| el.child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_color(theme.text_dim).child(format!("· {}", ellipsize(&file, 18)))))
            .child(crate::ui::icon_el(Icon::ChevronDown, px(12.), theme.text_dim.into()))
            .child(record_bounds(bounds, true))
            .into_any_element()
    }

    fn title_tool_button(&self, tool: &Tool, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let (color, hover): (Hsla, Option<Hsla>) = match tool.tint {
            _ if tool.on => (theme.accent.into(), None),
            // Faded a little at rest (`bar_button`), full on hover.
            Some(tint) => (tint, None),
            None => (theme.text_dim.into(), Some(theme.text.into())),
        };
        let run = tool.run;
        let el = self.bar_button(tool.id, tool.icon, color, hover, cx, move |ws, _, window, cx| run(ws, window, cx));
        with_tool_tooltip(el, tool, cx).into_any_element()
    }
}

/// Keeps where the element it fills was drawn, for the run widget's
/// dropdown (`title`: it opens under it, else beside it).
pub(super) fn record_bounds(bounds: std::rc::Rc<std::cell::Cell<Option<(Bounds<Pixels>, bool)>>>, title: bool) -> impl IntoElement {
    gpui::canvas(move |b, _, _| bounds.set(Some((b, title))), |_, _, _, _| {}).absolute().top_0().left_0().size_full()
}

/// The hairline between two groups of tools.
fn separator(theme: &Theme) -> AnyElement {
    div().flex_shrink_0().w(px(1.)).h(px(16.)).mx(px((SEPARATOR - 1.) / 2. - 1.)).bg(theme.border).into_any_element()
}
