//! Drawing the workspace: title bar, sidebar, panes, panels, status bar, modals.

use super::*;

impl Workspace {
    // ---- Rendering --------------------------------------------------------------

    pub(super) fn render_toasts(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.toasts.is_empty() {
            return None;
        }
        let theme = Theme::get(cx).clone();
        Some(
            div()
                .absolute()
                .right(px(16.))
                .bottom(px(STATUSBAR_HEIGHT + 12.))
                .flex()
                .flex_col()
                .gap_2()
                .w(px(360.))
                .children(self.toasts.iter().map(|t| {
                    let id = t.id;
                    // Slides up and fades in; leaving, the reverse.
                    let fade = move |el: Stateful<Div>, t: f32| el.opacity(t).relative().top(px((1. - t) * 12.));
                    let (icon, color): (Icon, Hsla) = match t.kind {
                        ToastKind::Success => (Icon::CircleCheck, theme.success.into()),
                        ToastKind::Info => (Icon::CircleAlert, theme.text_muted.into()),
                        ToastKind::Error => (Icon::CircleX, theme.error.into()),
                    };
                    div()
                        .id(("toast", id))
                        .flex()
                        .gap_2()
                        .p_3()
                        .rounded(px(12.))
                        .bg(theme.elevated)
                        .border_1()
                        .border_color(Hsla::from(theme.border).alpha(0.85))
                        .shadow(soft_shadow(&theme, 2))
                        .cursor_pointer()
                        .on_click(cx.listener(move |ws, _, _, cx| ws.dismiss_toast(id, cx)))
                        .child(div().pt(px(1.)).child(icon_el(icon, px(16.), color)))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_0p5()
                                // Auto basis: a zero one (`flex_1`) can leave the text
                                // wrapped as if it had no room, a letter per line.
                                .flex_auto()
                                .min_w_0()
                                .child(div().text_color(theme.text).font_weight(FontWeight::MEDIUM).child(t.message.clone()))
                                .when_some(t.detail.clone(), |el, d| {
                                    el.child(div().text_size(px(12.)).text_color(theme.text_muted).line_clamp(4).child(d))
                                }),
                        )
                        // Only while what it does still applies.
                        .when_some(t.button.filter(|button| self.toast_button_applies(*button, cx)), |el, button| {
                            el.child(
                                crate::ui::text_button(("toast-button", id), button.label(), false, cx)
                                    .h(px(24.))
                                    .px_2p5()
                                    .text_size(px(12.))
                                    .on_click(cx.listener(move |ws, _, window, cx| {
                                        cx.stop_propagation();
                                        ws.dismiss_toast(id, cx);
                                        ws.run_toast_button(button, window, cx);
                                    })),
                            )
                        })
                        .with_transition(gpui::ElementId::NamedInteger("toast-fade".into(), id as u64), !t.leaving, transition::TOAST, fade)
                        .appear()
                }))
                .into_any_element(),
        )
    }

    /// The sidebar's width as shown: its saved width, less what the editor
    /// needs to keep a pane's width in a narrow window (not below the
    /// sidebar's own minimum). The saved width comes back as the window grows.
    pub(super) fn shown_sidebar_width(&self) -> Pixels {
        let editor = px(self.activity_width + 2. * GAP + MIN_PANE_WIDTH + self.second_reserve());
        self.sidebar_width.min(self.viewport.width - editor).max(px(SIDEBAR_MIN_WIDTH))
    }

    /// The bottom panels' height as shown: the saved height, less what the
    /// editor above needs in a short window.
    pub(super) fn shown_panel_height(&self) -> Pixels {
        self.problems_height.min(panel_max_height(self.viewport.height)).max(px(90.).min(self.problems_height))
    }

    /// An invisible grab area over the gap after an island; only the cursor
    /// shows it. It's `GAP` wide, centered on the gap, so a Classic layout's
    /// 1px line is as easy to grab.
    pub(super) fn resize_handle(&self, edge: Edge, cx: &mut Context<Self>) -> impl IntoElement {
        let id: gpui::SharedString = match edge {
            Edge::Problems => "resize-problems".into(),
            Edge::Sidebar => "resize-sidebar".into(),
            Edge::SecondSidebar => "resize-second-sidebar".into(),
            Edge::Split { split, ix, .. } => format!("resize-split-{split:?}-{ix}").into(),
        };
        let theme = Theme::get(cx);
        // From the edge of a split member's slot, or from inside an area's outline.
        let beyond_slot = px(-(layout_gap(theme) + GAP) / 2.);
        let beyond_area = beyond_slot - px(crate::ui::area_border(theme));
        let handle = div().id(id).absolute();
        let handle = match edge {
            Edge::Problems => handle.top(beyond_area).left_0().right_0().h(px(GAP)).cursor(CursorStyle::ResizeUpDown),
            // In the gap between the sidebar and the editor, whichever side it's on.
            Edge::Sidebar if self.sidebar_on_right(cx) => {
                handle.top_0().bottom_0().left(beyond_area).w(px(GAP)).cursor(CursorStyle::ResizeLeftRight)
            }
            Edge::Sidebar => handle.top_0().bottom_0().right(beyond_area).w(px(GAP)).cursor(CursorStyle::ResizeLeftRight),
            // The second sidebar is on the other side: its gap is on the sidebar's.
            Edge::SecondSidebar if self.sidebar_on_right(cx) => {
                handle.top_0().bottom_0().right(beyond_area).w(px(GAP)).cursor(CursorStyle::ResizeLeftRight)
            }
            Edge::SecondSidebar => handle.top_0().bottom_0().left(beyond_area).w(px(GAP)).cursor(CursorStyle::ResizeLeftRight),
            // In the gap after a split member's slot: beside it (below the tab
            // strip's room, which stays the window's drag area along the top),
            // or across under it.
            Edge::Split { axis: Axis::Row, .. } => handle
                .top(px(TAB_STRIP_HEIGHT - 1.))
                .bottom_0()
                .right(beyond_slot)
                .w(px(GAP))
                .cursor(CursorStyle::ResizeLeftRight),
            Edge::Split { axis: Axis::Column, .. } => {
                handle.left_0().right_0().bottom(beyond_slot).h(px(GAP)).cursor(CursorStyle::ResizeUpDown)
            }
        };
        handle.on_mouse_down(
            MouseButton::Left,
            cx.listener(move |ws, e: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                let (start, size) = match edge {
                    // From the size shown, which a small window may have cut.
                    Edge::Problems => (e.position.y, ws.shown_panel_height()),
                    Edge::Sidebar => (e.position.x, ws.shown_sidebar_width()),
                    Edge::SecondSidebar => (e.position.x, ws.shown_second_width().unwrap_or(ws.second_width)),
                    // A double click evens the split out (as VS Code's sashes do).
                    Edge::Split { split, .. } if e.click_count == 2 => {
                        ws.center.even_out(split);
                        ws.schedule_session_save(cx);
                        cx.notify();
                        return;
                    }
                    Edge::Split { split, axis, ix } => {
                        let extent = px(ws.center.extent(split, ix, layout_gap(Theme::get(cx))).unwrap_or(0.));
                        match axis {
                            Axis::Row => (e.position.x, extent),
                            Axis::Column => (e.position.y, extent),
                        }
                    }
                };
                ws.resizing = Some(Resize { edge, start, size });
                cx.notify();
            }),
        )
    }

    pub(super) fn primary_button(
        &self,
        id: &'static str,
        icon: Icon,
        label: &'static str,
        cx: &mut Context<Self>,
        on_click: impl Fn(&mut Self, &ClickEvent, &mut Window, &mut Context<Self>) + 'static,
    ) -> impl IntoElement {
        let theme = Theme::get(cx);
        div()
            .id(id)
            .flex()
            .items_center()
            .justify_center()
            .gap_2()
            .h(px(30.))
            .px_3()
            .rounded(px(15.))
            .border_1()
            .border_color(Hsla::from(theme.accent).alpha(0.3))
            .text_color(theme.accent)
            .font_weight(FontWeight::MEDIUM)
            .cursor_pointer()
            .hover_fill(theme.accent_soft, Hsla::from(theme.accent).alpha(0.24))
            .on_click(cx.listener(on_click))
            .child(icon_el(icon, px(15.), theme.accent.into()))
            .child(label)
    }

    /// Tells the tree how its rows look: Git changes, what Git ignores, the
    /// open file, a menu's row. Also called where the Git data changes, not
    /// only from `render`: the tree is a cached view, and one told during
    /// another view's render isn't drawn again (a new file kept no color).
    pub(super) fn decorate_tree(&mut self, cx: &mut Context<Self>) {
        let active_path = self.active_item(cx).and_then(|t| t.path(cx));
        let menu_target = self.context_menu.as_ref().and_then(|m| m.target.clone());
        let (git_paths, git_ignored) = self.all_git_paths(cx);
        self.tree.update(cx, |t, cx| t.decorate(git_paths, git_ignored, active_path, menu_target, cx));
    }

    /// While a resize is on, follows the pointer anywhere in the window and
    /// keeps the resize cursor. The root's own mouse-move listener only hears
    /// moves while it's hovered, which the Git diff (it occludes) prevents,
    /// and an element's cursor loses to the editor's or the diff's under it.
    fn resize_tracker(&self, resize: Resize, cx: &Context<Self>) -> impl IntoElement {
        let cursor = match resize.edge {
            Edge::Problems => CursorStyle::ResizeUpDown,
            Edge::Sidebar | Edge::SecondSidebar => CursorStyle::ResizeLeftRight,
            Edge::Split { axis: Axis::Row, .. } => CursorStyle::ResizeLeftRight,
            Edge::Split { axis: Axis::Column, .. } => CursorStyle::ResizeUpDown,
        };
        let this = cx.entity().downgrade();
        gpui::canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                window.set_window_cursor_style(cursor);
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if phase == gpui::DispatchPhase::Capture {
                        this.update(cx, |ws, cx| ws.on_resize_move(event, window, cx)).ok();
                    }
                });
            },
        )
        .absolute()
        .size_0()
    }

    fn on_resize_move(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(resize) = self.resizing else { return };
        if event.pressed_button != Some(MouseButton::Left) {
            self.resizing = None;
            cx.notify();
            return;
        }
        let viewport = window.viewport_size();
        match resize.edge {
            Edge::Problems => {
                // Keep room for the tab bar and a few editor lines above the panel.
                self.problems_height = (resize.size + (resize.start - event.position.y)).clamp(px(90.), panel_max_height(viewport.height).max(px(90.)));
            }
            Edge::Sidebar => {
                // Leave the editor a pane's width. On the right, dragging left
                // (toward the editor) widens it.
                let max = (viewport.width - px(self.activity_width + 2. * GAP + MIN_PANE_WIDTH + self.second_reserve())).max(px(SIDEBAR_MIN_WIDTH));
                let delta = event.position.x - resize.start;
                let delta = if self.sidebar_on_right(cx) { -delta } else { delta };
                self.sidebar_width = (resize.size + delta).clamp(px(SIDEBAR_MIN_WIDTH), max);
            }
            Edge::SecondSidebar => {
                // What the sidebar and a pane's width leave it; it widens toward the editor.
                let max = self.second_room().max(px(SIDEBAR_MIN_WIDTH));
                let delta = event.position.x - resize.start;
                let delta = if self.sidebar_on_right(cx) { delta } else { -delta };
                self.second_width = (resize.size + delta).clamp(px(SIDEBAR_MIN_WIDTH), max);
            }
            Edge::Split { split, axis, ix } => {
                let delta = match axis {
                    Axis::Row => event.position.x - resize.start,
                    Axis::Column => event.position.y - resize.start,
                };
                self.center.resize(split, ix, f32::from(resize.size + delta), layout_gap(Theme::get(cx)));
            }
        }
        cx.notify();
    }

    /// Forgets where a drag would drop. Called when a drag ends any way at
    /// all, since GPUI doesn't redraw by itself when one is cancelled.
    pub(super) fn clear_drag_state(&mut self, cx: &mut Context<Self>) {
        // The drop overlays are drag_over styles: they only need a redraw.
        self.tree.update(cx, |t, cx| t.set_drop_target(None, cx));
        for pane in self.center.panes() {
            pane.update(cx, |p, cx| p.clear_drop(cx));
        }
        self.tree_root_drop = false;
        cx.notify();
    }

    pub(super) fn on_root_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.tree.read(cx).has_drop_target() || self.center.panes().iter().any(|p| p.read(cx).has_drop()) {
            self.clear_drag_state(cx);
        }
        if self.resizing.take().is_some() {
            self.save_state(cx);
            self.schedule_session_save(cx);
            cx.notify();
        }
    }

}

/// The tallest a bottom panel may be in a window `height` tall: the editor
/// above it keeps its tab row and a few lines, the status bar its room.
fn panel_max_height(height: Pixels) -> Pixels {
    height - px(EDITOR_MIN_HEIGHT + STATUSBAR_HEIGHT + GAP)
}

impl Focusable for Workspace {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.viewport = window.viewport_size();
        self.activity_width = activity_bar::BarSize::shown_width(cx);
        // Set again below if Run (or the configuration button) is drawn this
        // frame: hidden in More or Zen mode, the dropdown mustn't open where
        // it was.
        self.run_button_bounds.set(None);
        // The Problems panel lists the active file's diagnostics.
        if self.shows(BottomPanel::Problems) {
            let active = self.active_editor(cx);
            self.problems.update(cx, |p, cx| p.set_editor(active, cx));
        }
        self.load_shown_tabs(cx);
        self.make_shown_extension_views(window, cx);
        self.note_extension_editor(cx);
        self.note_agent_editor(cx);
        self.update_window_title(window, cx);
        // A drag that ended without a drop (Escape, left the window) leaves no highlight.
        if !cx.has_active_drag() && self.tree.read(cx).has_drop_target() {
            self.tree.update(cx, |t, cx| t.set_drop_target(None, cx));
        }
        self.decorate_tree(cx);
        let git_target = self.context_menu.as_ref().and_then(|m| m.git_target.clone());
        self.git_panel.update(cx, |p, cx| p.set_menu_target(git_target, cx));
        let theme = Theme::get(cx).clone();
        let modal = self.render_modal(window, cx);
        let toasts = self.render_toasts(cx);
        let terminal_panel = self.shows(BottomPanel::Terminal).then(|| self.render_terminal_panel(cx).into_any_element());
        let panes = self.render_panes(window, cx).into_any_element();
        let sidebar_right = self.sidebar_on_right(cx);
        let sidebar_block = self.has_sidebar_block(cx);
        // The second sidebar, on the editor's other side.
        let mut second = self.second_shown().map(|(mode, width)| self.render_second_sidebar(mode, width, cx));
        let title_row = self.has_title_row(cx);
        // Zen mode centers a lone pane's text, with nothing open beside it.
        let zen = self.zen.is_some();
        let zen_column = (zen && !sidebar_block && second.is_none() && self.center.len() == 1).then(|| self.zen_column_width(window, cx));

        div()
            .id("workspace")
            .key_context("Workspace")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::new_file))
            .on_action(cx.listener(Self::open_file))
            .on_action(cx.listener(Self::open_folder))
            .on_action(cx.listener(Self::save))
            .on_action(cx.listener(Self::save_as))
            .on_action(cx.listener(Self::close_tab))
            .on_action(cx.listener(Self::next_tab))
            .on_action(cx.listener(Self::prev_tab))
            .on_action(cx.listener(Self::recent_tab))
            .on_action(cx.listener(Self::recent_tab_back))
            .on_action(cx.listener(Self::navigate_back))
            .on_action(cx.listener(Self::connect_to_host))
            .on_action(cx.listener(Self::connect_to_wsl))
            .on_action(cx.listener(Self::attach_to_container))
            .on_action(cx.listener(Self::open_in_dev_container))
            .on_action(cx.listener(Self::ask_port_to_forward))
            .on_action(cx.listener(Self::navigate_forward))
            .on_action(cx.listener(Self::toggle_sidebar))
            .on_action(cx.listener(Self::toggle_sidebar_position))
            .on_action(cx.listener(Self::toggle_second_sidebar))
            .on_action(cx.listener(Self::toggle_classic_layout))
            .on_action(cx.listener(Self::toggle_tools_in_title_bar))
            .on_action(cx.listener(Self::toggle_compact_activity_bar))
            .on_action(cx.listener(Self::toggle_zen_mode))
            .on_action(cx.listener(Self::add_to_claude_context))
            .on_action(cx.listener(Self::import_settings))
            .on_action(cx.listener(Self::toggle_problems))
            .on_action(cx.listener(Self::toggle_results))
            .on_action(cx.listener(Self::rerun_failed_tests))
            .on_action(cx.listener(Self::show_local_history))
            .on_action(cx.listener(Self::next_result))
            .on_action(cx.listener(Self::previous_result))
            .on_action(cx.listener(Self::find))
            .on_action(cx.listener(Self::replace))
            .on_action(cx.listener(Self::find_next))
            .on_action(cx.listener(Self::find_previous))
            .on_action(cx.listener(Self::find_in_files))
            .on_action(cx.listener(Self::replace_in_files))
            .on_action(cx.listener(Self::search_everywhere))
            .on_action(cx.listener(Self::go_to_file))
            .on_action(cx.listener(Self::switch_header_source))
            .on_action(cx.listener(Self::recent_files))
            .on_action(cx.listener(Self::find_action))
            .on_action(cx.listener(Self::go_to_line))
            .on_action(cx.listener(Self::file_structure))
            .on_action(cx.listener(Self::open_settings))
            .on_action(cx.listener(Self::open_settings_file))
            .on_action(cx.listener(Self::open_project_settings))
            .on_action(cx.listener(Self::restart_language_server))
            .on_action(cx.listener(Self::copilot_sign_in))
            .on_action(cx.listener(Self::copilot_sign_out))
            .on_action(cx.listener(Self::toggle_terminal))
            .on_action(cx.listener(Self::split_right))
            .on_action(cx.listener(Self::rerun))
            .on_action(cx.listener(Self::run_selected))
            .on_action(cx.listener(Self::debug_selected))
            .on_action(cx.listener(|ws, _: &ChooseRunConfiguration, window, cx| ws.show_run_menu_at_button(window, cx)))
            .on_action(cx.listener(Self::stop_run))
            .on_action(cx.listener(Self::run_configuration))
            .on_action(cx.listener(Self::split_down))
            .on_action(cx.listener(Self::next_pane))
            .on_action(cx.listener(Self::previous_pane))
            .on_action(cx.listener(Self::focus_pane_left))
            .on_action(cx.listener(Self::focus_pane_right))
            .on_action(cx.listener(Self::focus_pane_up))
            .on_action(cx.listener(Self::focus_pane_down))
            .on_action(cx.listener(Self::close_other_tabs))
            .on_action(cx.listener(Self::close_all_tabs))
            .on_action(cx.listener(Self::toggle_pin_tab))
            .on_action(cx.listener(Self::toggle_markdown_preview))
            .on_action(cx.listener(Self::new_terminal))
            .on_action(cx.listener(Self::close_terminal))
            .on_action(cx.listener(Self::open_keymap))
            .on_action(cx.listener(Self::select_theme))
            .on_action(cx.listener(Self::open_themes_folder))
            .on_action(cx.listener(Self::open_snippets_folder))
            .on_action(cx.listener(Self::reload_themes))
            .on_action(cx.listener(Self::show_commit))
            .on_action(cx.listener(Self::toggle_commit))
            .on_action(cx.listener(Self::toggle_pull_requests))
            .on_action(cx.listener(Self::refresh_pull_requests))
            .on_action(cx.listener(Self::toggle_database))
            .on_action(cx.listener(Self::toggle_agents))
            .on_action(cx.listener(Self::new_agent_session))
            .on_action(cx.listener(Self::ask_agent))
            .on_action(cx.listener(Self::fix_with_agent))
            .on_action(cx.listener(Self::explain_with_agent))
            .on_action(cx.listener(Self::inline_assist))
            .on_action(cx.listener(Self::write_commit_message))
            .on_action(cx.listener(Self::new_database_connection))
            .on_action(cx.listener(Self::toggle_database_results))
            .on_action(cx.listener(Self::run_sql_statement))
            .on_action(cx.listener(Self::run_sql_script))
            .on_action(cx.listener(Self::new_sql_script))
            .on_action(cx.listener(Self::submit_in_editor))
            .on_action(cx.listener(Self::run_extension_command_action))
            .on_action(cx.listener(Self::toggle_extension_view_action))
            .on_action(cx.listener(Self::toggle_extension_output))
            .on_action(cx.listener(Self::git_push))
            .on_action(cx.listener(Self::git_pull))
            .on_action(cx.listener(Self::git_sync))
            .on_action(cx.listener(Self::git_undo_commit))
            .on_action(cx.listener(Self::resolve_conflicts))
            .on_action(cx.listener(Self::git_fetch))
            .on_action(cx.listener(Self::git_branches))
            .on_action(cx.listener(Self::git_stash))
            .on_action(cx.listener(Self::manage_remotes))
            .on_action(cx.listener(Self::toggle_git_log))
            .on_action(cx.listener(Self::show_file_history))
            .on_action(cx.listener(Self::git_clone))
            .on_action(cx.listener(Self::git_init))
            .on_action(cx.listener(Self::open_remote))
            .on_action(cx.listener(Self::toggle_auto_save))
            .on_action(cx.listener(Self::check_for_updates))
            .on_action(cx.listener(Self::welcome_setup))
            .on_action(cx.listener(Self::go_to_symbol))
            .on_action(cx.listener(Self::split_terminal))
            .on_action(cx.listener(Self::rename_terminal))
            .on_action(cx.listener(Self::select_opened_file))
            .on_action(cx.listener(Self::debug_configuration))
            .on_action(cx.listener(Self::attach_to_process))
            .on_action(cx.listener(Self::add_conditional_breakpoint))
            .on_action(cx.listener(Self::add_logpoint))
            .on_action(cx.listener(Self::toggle_bookmark))
            .on_action(cx.listener(Self::toggle_bookmark_with_mnemonic))
            .on_action(cx.listener(Self::edit_bookmark_description))
            .on_action(cx.listener(Self::show_bookmarks))
            .on_action(cx.listener(Self::next_bookmark))
            .on_action(cx.listener(Self::previous_bookmark))
            .on_action(cx.listener(Self::go_to_bookmark))
            .on_action(cx.listener(Self::show_todo))
            .on_action(cx.listener(Self::add_folder_to_project))
            .on_action(cx.listener(Self::show_test_explorer))
            .on_action(cx.listener(Self::open_results_in_editor))
            .on_action(cx.listener(Self::problems_in_editor))
            .on_action(cx.listener(Self::compare_with_clipboard_action))
            .on_action(cx.listener(Self::compare_with_file_action))
            .on_action(cx.listener(Self::compare_with_branch_action))
            .on_action(cx.listener(Self::new_scratch_file))
            .on_action(cx.listener(Self::select_language))
            .on_action(cx.listener(Self::show_scratches))
            .on_action(cx.listener(Self::open_extensions))
            .on_action(cx.listener(Self::project_trust))
            .on_action(cx.listener(Self::vim_command_line))
            .on_action(cx.listener(Self::reload_extensions))
            .on_action(cx.listener(Self::resume))
            .on_action(cx.listener(Self::pause_program))
            .on_action(cx.listener(Self::step_over))
            .on_action(cx.listener(Self::step_into))
            .on_action(cx.listener(Self::step_out))
            .on_action(cx.listener(Self::toggle_debug_panel))
            .on_action(cx.listener(Self::install_shell_command))
            .on_action(cx.listener(Self::new_window))
            .on_action(cx.listener(Self::close_window))
            .on_action(cx.listener(Self::minimize_window))
            .on_action(cx.listener(Self::zoom_window))
            .on_action(cx.listener(Self::open_folder_in_this_window))
            .on_action(cx.listener(Self::recent_projects))
            .on_action(cx.listener(Self::cancel))
            .on_modifiers_changed(cx.listener(Self::on_modifiers_changed))
            .capture_key_down(cx.listener(Self::on_any_key_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_root_mouse_up))
            // A mouse's back and forward buttons.
            .on_mouse_down(MouseButton::Navigate(NavigationDirection::Back), cx.listener(|ws, _, window, cx| ws.navigate_back(&NavigateBack, window, cx)))
            .on_mouse_down(MouseButton::Navigate(NavigationDirection::Forward), cx.listener(|ws, _, window, cx| ws.navigate_forward(&NavigateForward, window, cx)))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_root_mouse_up))
            .on_drop(cx.listener(|ws, paths: &gpui::ExternalPaths, window, cx| ws.open_dropped(paths.paths(), window, cx)))
            .when_some(self.resizing, |el, resize| el.child(self.resize_tracker(resize, cx)))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            // The base the islands float on, faintly lit with the accent from above.
            .bg(chrome_bg(&theme, 0.45))
            .text_color(theme.text)
            .font_family(theme.ui_font.clone())
            .text_size(px(theme.ui_font_size))
            // With the tools in the title bar, a row of its own above the tab
            // row (`title_tools.rs`); otherwise its ends lie over the tab row (below).
            .when(title_row, |el| el.child(self.render_title_row(window, cx)))
            .when_some(self.onboarding.as_ref().map(|(o, _)| o.clone()), |el, onboarding| {
                el.child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_h_0()
                        // The tab row's room, for the title bar's ends.
                        .child(tab_room(window_drag_area("onboarding-room").w_full(), &theme))
                        .child(
                            area(&theme)
                                .flex_1()
                                .min_h_0()
                                // Classic: flush with the window's edges.
                                .when(!theme.classic, |el| el.mx(px(GAP)))
                                .child(div().size_full().overflow_hidden().child(onboarding)),
                        ),
                )
            })
            .when(self.onboarding.is_none(), |el| el.child(
                div()
                    .flex()
                    .flex_row()
                    .flex_1()
                    .min_h_0()
                    // Classic: the areas cover this but for 1px gaps between
                    // them and a line above the status bar, the separators.
                    // Modern: the window's edge on the side away from the
                    // activity bar keeps the islands' gap, and both do with no
                    // block on the sidebar's side (tools in the title bar,
                    // sidebar hidden).
                    .map(|el| {
                        if theme.classic {
                            el.pb(px(1.)).bg(crate::ui::separator(&theme))
                        } else if !sidebar_block {
                            el.px(px(GAP))
                        } else if sidebar_right {
                            el.pl(px(GAP))
                        } else {
                            el.pr(px(GAP))
                        }
                    })
                    // Zen mode: no status bar under the islands, as much room
                    // below them as the tab row's above, and a lone pane centered.
                    .when(zen && !theme.classic, |el| el.pb(px(TAB_STRIP_HEIGHT - 1.)))
                    .when(zen_column.is_some(), |el| el.justify_center())
                    .gap(px(layout_gap(&theme)))
                    // The activity bar and the sidebar keep their full height on
                    // either side; the bottom panels stay under the editor area.
                    .when(sidebar_block && !sidebar_right, |el| el.child(self.render_sidebar_block(window, cx)))
                    .when(sidebar_right, |el| el.children(second.take()))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .when_some(zen_column, |el, width| el.max_w(px(width)))
                            .gap(px(layout_gap(&theme)))
                            .child(div().flex_1().min_h_0().child(panes))
                            .when(self.shows(BottomPanel::Problems), |el| el.child(self.render_problems(cx)))
                            .when(self.shows(BottomPanel::Results), |el| el.child(self.render_results(cx)))
                            .when(self.shows(BottomPanel::Terminal), |el| el.child(terminal_panel.unwrap()))
                            .when(self.shows(BottomPanel::GitLog), |el| el.child(self.render_git_log_panel(cx)))
                            .when(self.shows(BottomPanel::Debug), |el| el.children(self.render_debug_panel(cx)))
                            .when(self.shows(BottomPanel::Database), |el| el.child(self.render_database_results(cx)))
                            .when(self.shows(BottomPanel::Extension), |el| el.child(self.render_extension_panel(cx))),
                    )
                    .when(!sidebar_right, |el| el.children(second.take()))
                    .when(sidebar_block && sidebar_right, |el| el.child(self.render_sidebar_block(window, cx))),
            ))
            .when(!zen, |el| el.child(self.render_statusbar(cx)))
            // The title bar's ends, over the tab row's (after it, so they're on top).
            .when(!title_row, |el| el.child(self.render_title_lead(window, cx)).child(self.render_title_trail(window, cx)))
            .when(zen, |el| el.child(self.render_zen_exit(window, cx)))
            .children(toasts)
            .children(self.render_context_menu(cx))
            .children(modal)
            .children(crate::window_frame::resize_edges(window))
            .child({
                // A Finder drag that leaves the window or is cancelled only sends
                // FileDropEvent::Exited; listen for it to drop the highlights.
                let this = cx.entity().downgrade();
                gpui::canvas(
                    |_, _, _| {},
                    move |_, _, window, _| {
                        let this = this.clone();
                        window.on_mouse_event(move |event: &gpui::FileDropEvent, _, _, cx| {
                            if matches!(event, gpui::FileDropEvent::Exited) {
                                this.update(cx, |ws, cx| ws.clear_drag_state(cx)).ok();
                            }
                        });
                    },
                )
                .absolute()
                .size_0()
            })
    }
}





