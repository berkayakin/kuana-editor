//! Running targets and debugging.

use super::*;

/// How long closing a remote terminal waits for its host to say what's
/// running there before asking without knowing.
const HOST_ANSWER_WAIT: Duration = Duration::from_secs(3);

impl Workspace {
    // ---- Running ----------------------------------------------------------------------

    /// Runs a configuration in a Run tab, replacing the previous run of it.
    /// The editor keeps focus, like JetBrains' Run window.
    pub(super) fn run_target(&mut self, target: RunTarget, window: &mut Window, cx: &mut Context<Self>) {
        // Unsaved edits would make the run disagree with what's on screen.
        self.save_tabs(cx);
        self.restore_terminals(window, cx);
        // A rerun takes the previous run's place, in whichever group it is.
        let previous =
            self.all_terminals(cx).into_iter().find(|t| t.read(cx).run().is_some_and(|(r, _)| r.name == target.name && r.command == target.command));
        let replaced = previous.and_then(|t| self.terminals.update(cx, |p, cx| p.remove(&t, cx)));
        let place = match replaced {
            Some((group, ix)) => TerminalPlace::Tab { group, ix: Some(ix) },
            None => TerminalPlace::Tab { group: self.terminals.read(cx).active_group(), ix: None },
        };
        self.last_run = Some(target.clone());
        run::remember(&mut self.recent_runs, target.clone());
        self.schedule_session_save(cx);
        let focused = self.active_editor(cx);
        self.open_terminal(target.cwd.clone(), Some(target), place, false, window, cx);
        if let Some(editor) = focused {
            window.focus(&editor.focus_handle(cx));
        }
    }

    /// A Markdown code block's Run: its commands in a Run tab (a rerun of
    /// them takes its place), from the project folder when the file is in
    /// it, since READMEs write commands for their project's root, else from
    /// the file's folder. In Restricted Mode it asks first, showing all of
    /// it: the preview cuts long lines off.
    pub(super) fn run_snippet(&mut self, preview: &Entity<MarkdownPreview>, command: String, window: &mut Window, cx: &mut Context<Self>) {
        let path = preview.read(cx).path(cx);
        let cwd = match path.as_deref().and_then(Path::parent) {
            Some(dir) => self.folders.as_ref().and_then(|p| p.folder_of(dir)).unwrap_or(dir).to_path_buf(),
            None => self.terminal_cwd(cx),
        };
        let first = command.lines().next().unwrap_or_default();
        let mut name: String = first.chars().take(40).collect();
        if name.len() < command.len() {
            name.push('…');
        }
        let target = RunTarget { name: format!("Run '{name}'"), command, cwd, row: None, rows: 0..0, debug: None, test: None };
        if !self.restricted(cx) {
            self.run_target(target, window, cx);
            return;
        }
        let confirmed = ask(window, "Run these commands?", &target.command, "Run", false, cx);
        cx.spawn_in(window, async move |this, cx| {
            if confirmed.await {
                this.update_in(cx, |ws, window, cx| ws.run_target(target, window, cx)).ok();
            }
        })
        .detach();
    }

    /// Rerun Last: the last configuration again, or the list. (The
    /// JetBrains keymap's Run, ⌃R / Shift+F10, is `RunSelected`.)
    pub(super) fn rerun(&mut self, _: &Rerun, window: &mut Window, cx: &mut Context<Self>) {
        match self.last_run.clone() {
            Some(target) => self.run_target(target, window, cx),
            None => self.run_configuration(&RunConfiguration, window, cx),
        }
    }

    /// What Run (or, with `debug`, Debug) runs now: the selected
    /// configuration, or for Current File what the active file runs.
    pub(super) fn selected_target(&mut self, debug: bool, cx: &mut Context<Self>) -> Option<RunTarget> {
        match &self.run_selection {
            RunSelection::Config(target) => runnable(target, debug).cloned(),
            RunSelection::CurrentFile => self.current_file_target(debug, cx),
        }
    }

    /// What Current File runs (or debugs) in the active file.
    fn current_file_target(&mut self, debug: bool, cx: &mut Context<Self>) -> Option<RunTarget> {
        let editor = self.active_editor(cx)?;
        let (path, language) = {
            let doc = editor.read(cx).doc.read(cx);
            (doc.path.clone()?, doc.language)
        };
        let targets = editor.update(cx, |e, cx| e.run_targets(cx));
        run::current_file_target(&path, language, &targets, debug)
    }

    /// What Run would run, for drawing the run widget: from the active
    /// file's targets as last found, worked out again only when the file or
    /// its targets change (a test file's runner may be read from disk).
    pub(super) fn shown_selected_target(&self, cx: &App) -> Option<RunTarget> {
        match &self.run_selection {
            RunSelection::Config(target) => runnable(target, false).cloned(),
            RunSelection::CurrentFile => {
                let editor = self.active_editor(cx)?;
                let doc = editor.read(cx).doc.read(cx);
                let (path, language) = (doc.path.clone()?, doc.language);
                let targets = editor.read(cx).last_run_targets();
                let mut shown = self.shown_current.borrow_mut();
                if let Some((p, t, target)) = shown.as_ref()
                    && *p == path
                    && Arc::ptr_eq(t, &targets)
                {
                    return target.clone();
                }
                let target = run::current_file_target(&path, language, &targets, false);
                *shown = Some((path, targets, target.clone()));
                target
            }
        }
    }

    /// The active file's name, for Current File in the run widget.
    pub(super) fn current_file_name(&self, cx: &App) -> Option<String> {
        let editor = self.active_editor(cx)?;
        let path = editor.read(cx).doc.read(cx).path.clone()?;
        Some(path.file_name()?.to_string_lossy().into_owned())
    }

    /// The run widget's choice for Run and Debug; the project keeps it.
    pub(super) fn select_run(&mut self, selection: RunSelection, cx: &mut Context<Self>) {
        self.run_selection = selection;
        self.schedule_session_save(cx);
        cx.notify();
    }

    /// The Run button: the selected configuration, or with nothing to run
    /// the dropdown to choose another.
    pub(super) fn run_selected(&mut self, _: &RunSelected, window: &mut Window, cx: &mut Context<Self>) {
        match self.selected_target(false, cx) {
            Some(target) => self.run_target(target, window, cx),
            None => self.show_run_menu_at_button(window, cx),
        }
    }

    /// The Debug button, as Run does.
    pub(super) fn debug_selected(&mut self, _: &DebugSelected, window: &mut Window, cx: &mut Context<Self>) {
        // Nothing here to debug: Debug…'s list, which has the project's own
        // debug configurations (launch.json), or a word that there's none.
        match self.selected_target(true, cx) {
            Some(target) => self.debug_target(target, window, cx),
            None => self.debug_configuration(&DebugConfiguration, window, cx),
        }
    }

    /// The run widget's dropdown from where it was last drawn, or under
    /// the title bar's middle when it wasn't (Find Action, a shortcut).
    pub(super) fn show_run_menu_at_button(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let anchor = match self.run_button_bounds.get() {
            Some((bounds, true)) => RunMenuAnchor::Below(bounds),
            Some((bounds, false)) => RunMenuAnchor::Beside(bounds, self.sidebar_on_right(cx)),
            None => {
                // Nowhere to anchor it (Find Action): about centered under the
                // title bar, by half the dropdown's usual width (~300px; GPUI
                // places a box by a corner, so its own width isn't known here).
                let middle = point(self.viewport.width / 2. - px(150.), px(TAB_STRIP_HEIGHT));
                RunMenuAnchor::Below(Bounds::new(middle, gpui::size(px(0.), px(0.))))
            }
        };
        self.show_run_menu(anchor, window, cx);
    }

    /// The run widget's dropdown: Current File, the recent runs and all of
    /// the project's configurations, to choose what Run and Debug run (or,
    /// with a row's buttons, to run one now), and Edit Configurations….
    pub(super) fn show_run_menu(&mut self, anchor: RunMenuAnchor, window: &mut Window, cx: &mut Context<Self>) {
        self.close_modal(window, cx);
        let current = self.current_file_target(false, cx);
        let all = self.find_configurations(None, false, cx).unwrap_or_default();
        let file = self.current_file_name(cx);
        let selection = self.run_selection.clone();
        let recent = self.recent_runs.clone();
        let menu = RunMenu { file, current, selection: &selection, recent: &recent, all: &all, project: self.folders.is_some() };
        let play = crate::ui::chrome_theme(Theme::get(cx)).success.into();
        let RunMenuParts { entries, actions, buttons } = run_menu(&menu, play);
        // Its submenu goes on the side with room (`context_menu`).
        let (position, corner) = match anchor {
            RunMenuAnchor::Below(b) => (b.bottom_left() + point(px(0.), px(4.)), gpui::Corner::TopLeft),
            RunMenuAnchor::Beside(b, false) => (b.top_right() + point(px(6.), px(0.)), gpui::Corner::TopLeft),
            RunMenuAnchor::Beside(b, true) => (b.origin - point(px(6.), px(0.)), gpui::Corner::TopRight),
        };
        self.show_context_menu(entries, actions, position, None, window, cx);
        if let Some(open) = &mut self.context_menu {
            open.corner = corner;
            open.buttons = buttons;
        }
    }

    /// Stop (⌘F2 / Ctrl+F2): interrupts the newest running program.
    pub(super) fn stop_run(&mut self, _: &StopRun, _: &mut Window, cx: &mut Context<Self>) {
        // A debug session is what's running, if there is one.
        if let Some(session) = self.debug.as_ref().map(|(s, _)| s.clone()).filter(|s| s.read(cx).is_active()) {
            session.update(cx, |s, cx| s.stop(cx));
            return;
        }
        let running = self.all_terminals(cx).into_iter().filter(|t| t.read(cx).run().is_some_and(|(_, s)| *s == RunState::Running)).last();
        if let Some(terminal) = running {
            terminal.update(cx, |t, cx| t.interrupt(cx));
        }
    }
}

impl Workspace {
    // ---- Debugging --------------------------------------------------------------------

    /// A gutter ▶ (Run or Debug, as a menu when both work), or Run / Debug at caret.
    pub(super) fn on_run_event(&mut self, event: &EditorRunEvent, window: &mut Window, cx: &mut Context<Self>) {
        let target = event.target.clone();
        match event.menu_at {
            Some(position) if target.debug.is_some() => {
                let name = target.name.trim_start_matches("Run ").trim_start_matches("Test ").to_string();
                let entries = vec![
                    MenuEntry::item(format!("Run {name}"), Icon::Play).shortcut(binding_label(&editor::RunAtCaret, window)),
                    MenuEntry::item(format!("Debug {name}"), Icon::Bug).shortcut(binding_label(&editor::DebugAtCaret, window)),
                ];
                let actions = vec![Some(MenuAction::Launch(target.clone(), false)), Some(MenuAction::Launch(target, true))];
                self.show_context_menu(entries, actions, position, None, window, cx);
            }
            _ if event.debug => self.debug_target(target, window, cx),
            _ => self.run_target(target, window, cx),
        }
    }

    /// Starts debugging `target` in the Debug panel; one session at a time.
    pub(super) fn debug_target(&mut self, target: RunTarget, window: &mut Window, cx: &mut Context<Self>) {
        if target.debug.is_none() {
            self.toast(ToastKind::Info, "This can't be debugged", Some("Rust, Go, Python and JavaScript tests and programs can be".into()), cx);
            return;
        }
        // A process Kuana can't tell the language of: native code, or one an
        // extension's debugger knows (a .NET program); the user knows which.
        if let Some(DebugSpec::Attach { program, adapter: None, .. }) = &target.debug
            && launch::attach_adapter(program).is_none()
            && !crate::debugger::extension::adapters().is_empty()
        {
            self.choose_attach_debugger(target, window, cx);
            return;
        }
        // What's debugged is what's on screen.
        self.save_tabs(cx);
        if let Some((old, _)) = self.debug.take() {
            old.update(cx, |s, cx| s.stop(cx));
        }
        self.clear_debug_location(cx);
        let breakpoints = self.all_breakpoints(cx);
        let root = self.folders.as_ref().and_then(|p| p.folder_of(&target.cwd)).map(Path::to_path_buf);
        let root = root.or_else(|| self.primary_dir()).unwrap_or_else(|| target.cwd.clone());
        let session = cx.new(|cx| DebugSession::new(target.clone(), root, breakpoints, cx));
        let subscription = cx.subscribe_in(&session, window, |ws, _, event: &DebugEvent, window, cx| ws.on_debug_event(event, window, cx));
        self.debug = Some((session, subscription));
        self.debug_active = true;
        // Debug… offers the last one again; a process attached to may be gone.
        // It's also the selected configuration (Run, the title bar's run widget), as in JetBrains.
        if !matches!(target.debug, Some(DebugSpec::Attach { .. })) {
            self.last_run = Some(target.clone());
            run::remember(&mut self.recent_runs, target.clone());
            self.last_debug = Some(target);
            self.schedule_session_save(cx);
        }
        self.bottom = Some(BottomPanel::Debug);
        cx.notify();
    }

    pub(super) fn on_debug_event(&mut self, event: &DebugEvent, window: &mut Window, cx: &mut Context<Self>) {
        // For the run widget, which doesn't read the session (see `running`).
        self.debug_active = self.debug.as_ref().is_some_and(|(s, _)| s.read(cx).is_active());
        match event {
            DebugEvent::Stopped { path, line } => {
                self.clear_debug_location(cx);
                self.debug_location = Some((path.clone(), *line));
                self.open_at(path.clone(), Some(*line), None, window, cx);
                if let Some(editor) = self.tab_for(path, cx) {
                    editor.update(cx, |e, cx| {
                        e.set_debug_line(Some(line.saturating_sub(1) as usize), cx);
                        // Another frame or step: its values come next.
                        e.set_debug_values(None, cx);
                    });
                }
                // A breakpoint hit brings Kuana forward, like JetBrains.
                window.activate_window();
            }
            DebugEvent::Values { path, values } => {
                if self.debug_location.as_ref().is_some_and(|(at, _)| at == path)
                    && let Some(editor) = self.tab_for(path, cx)
                {
                    editor.update(cx, |e, cx| e.set_debug_values(Some(values.clone()), cx));
                }
            }
            DebugEvent::Resumed | DebugEvent::Ended => self.clear_debug_location(cx),
            DebugEvent::Hide => {
                self.hide_bottom(BottomPanel::Debug);
                self.focus_active(window, cx);
            }
        }
        cx.notify();
    }

    /// Hovering in the paused file: the debugger evaluates it for the hover.
    pub(super) fn evaluate_for_hover(&mut self, editor: &Entity<Editor>, event: &EditorEvaluate, cx: &mut Context<Self>) {
        let Some((session, _)) = self.debug.as_ref() else { return };
        let Some(answer) = session.read(cx).evaluate_for_hover(event.expression.clone()) else { return };
        let (editor, expression) = (editor.downgrade(), event.expression.clone());
        cx.spawn(async move |_, cx| {
            let result = answer.await;
            editor.update(cx, |e, cx| e.debug_hover_result(&expression, result, cx)).ok();
        })
        .detach();
    }

    /// A value opened in the hover: its children.
    pub(super) fn debug_hover_children(&mut self, editor: &Entity<Editor>, event: &EditorDebugChildren, cx: &mut Context<Self>) {
        let Some((session, _)) = self.debug.as_ref() else { return };
        let Some(answer) = session.read(cx).children_of(event.reference) else { return };
        let (editor, reference) = (editor.downgrade(), event.reference);
        cx.spawn(async move |_, cx| {
            let vars = answer.await;
            editor.update(cx, |e, cx| e.debug_hover_children(reference, vars, cx)).ok();
        })
        .detach();
    }

    pub(super) fn clear_debug_location(&mut self, cx: &mut Context<Self>) {
        if let Some((path, _)) = self.debug_location.take()
            && let Some(editor) = self.tab_for(&path, cx)
        {
            editor.update(cx, |e, cx| e.set_debug_line(None, cx));
        }
    }

    /// Every breakpoint: open files' (which move with edits) and the rest.
    pub(super) fn all_breakpoints(&self, cx: &App) -> HashMap<PathBuf, Vec<Breakpoint>> {
        let mut all = self.breakpoints.clone();
        for editor in &self.editors {
            let e = editor.read(cx);
            // A tab not read yet has its file's breakpoints in `self.breakpoints`.
            if let Some(path) = e.doc.read(cx).path.clone().filter(|_| e.is_loaded()) {
                let breakpoints = e.breakpoints(cx);
                if breakpoints.is_empty() {
                    all.remove(&path);
                } else {
                    all.insert(path, breakpoints);
                }
            }
        }
        all
    }

    pub(super) fn breakpoints_changed(&mut self, editor: &Entity<Editor>, cx: &mut Context<Self>) {
        let (path, breakpoints) = {
            let e = editor.read(cx);
            (e.doc.read(cx).path.clone(), e.breakpoints(cx))
        };
        if let (Some(path), Some((session, _))) = (path, &self.debug) {
            session.update(cx, |s, _| s.set_breakpoints(path, breakpoints));
        }
        self.schedule_session_save(cx);
    }

    /// Right-click on a line number: add or remove its breakpoint, or give it
    /// a condition or a log message.
    pub(super) fn open_breakpoint_menu(&mut self, editor: Entity<Editor>, row: usize, position: gpui::Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let mut entries = Vec::new();
        let mut actions = Vec::new();
        if editor.read(cx).can_break(cx) {
            let existing = editor.read(cx).breakpoint(row, cx).is_some();
            let toggle = binding_label(&editor::ToggleBreakpoint, window);
            entries = if existing {
                vec![
                    MenuEntry::item("Remove Breakpoint", Icon::Minus).shortcut(toggle),
                    MenuEntry::item("Edit Condition…", Icon::Pencil).shortcut(binding_label(&AddConditionalBreakpoint, window)),
                    MenuEntry::item("Edit Log Message…", Icon::Terminal).shortcut(binding_label(&AddLogpoint, window)),
                ]
            } else {
                vec![
                    MenuEntry::item("Add Breakpoint", Icon::Plus).shortcut(toggle),
                    MenuEntry::item("Add Conditional Breakpoint…", Icon::Pencil).shortcut(binding_label(&AddConditionalBreakpoint, window)),
                    MenuEntry::item("Add Logpoint…", Icon::Terminal).shortcut(binding_label(&AddLogpoint, window)),
                ]
            };
            actions = [BreakpointEdit::Toggle, BreakpointEdit::Condition, BreakpointEdit::LogMessage]
                .into_iter()
                .map(|edit| Some(MenuAction::Breakpoint(edit, editor.clone(), row)))
                .collect();
        }
        let bookmarks = self.bookmark_menu_entries(&editor, row, window, cx);
        if !bookmarks.is_empty() {
            if !entries.is_empty() {
                entries.push(MenuEntry::Separator);
                actions.push(None);
            }
            for (entry, action) in bookmarks {
                entries.push(entry);
                actions.push(action);
            }
        }
        if !entries.is_empty() {
            self.show_context_menu(entries, actions, position, None, window, cx);
        }
    }

    /// Add Conditional Breakpoint… (⇧⌘F8 / Ctrl+Shift+F8 in JetBrains): on the caret's line.
    pub(super) fn add_conditional_breakpoint(&mut self, _: &AddConditionalBreakpoint, window: &mut Window, cx: &mut Context<Self>) {
        self.edit_breakpoint_at_caret(BreakpointEdit::Condition, window, cx);
    }

    /// Add Logpoint…: on the caret's line.
    pub(super) fn add_logpoint(&mut self, _: &AddLogpoint, window: &mut Window, cx: &mut Context<Self>) {
        self.edit_breakpoint_at_caret(BreakpointEdit::LogMessage, window, cx);
    }

    pub(super) fn edit_breakpoint_at_caret(&mut self, edit: BreakpointEdit, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.active_editor(cx) else { return };
        if !editor.read(cx).can_break(cx) {
            self.toast(ToastKind::Info, crate::debugger::launch::NO_DEBUGGER, None, cx);
            return;
        }
        let row = editor.read(cx).caret_row(cx);
        self.edit_breakpoint(edit, editor, row, window, cx);
    }

    /// Asks for a breakpoint's condition or log message; confirming adds the
    /// breakpoint if the line has none, and an empty text clears the option.
    pub(super) fn edit_breakpoint(&mut self, edit: BreakpointEdit, editor: Entity<Editor>, row: usize, window: &mut Window, cx: &mut Context<Self>) {
        let current = editor.read(cx).breakpoint(row, cx).unwrap_or(Breakpoint::at(row));
        let line = row + 1;
        let (title, hint, initial) = match edit {
            BreakpointEdit::Condition => (
                format!("Breakpoint Condition · Line {line}"),
                "Stops only when this expression is true, e.g. count > 10",
                current.condition.clone(),
            ),
            _ => (
                format!("Log Message · Line {line}"),
                "Logs instead of stopping; {expression} shows a value, e.g. count = {count}",
                current.log_message.clone(),
            ),
        };
        let initial = initial.unwrap_or_default();
        self.close_modal(window, cx);
        let dialog = cx.new(|cx| InputDialog::new(title, Icon::Bug, hint, &initial, Some(0..initial.len()), window, cx).allow_empty());
        let subscription = cx.subscribe_in(&dialog, window, move |ws, _, event: &InputDialogEvent, window, cx| {
            if let InputDialogEvent::Confirm(text) = event {
                let text = Some(text.trim().to_string()).filter(|t| !t.is_empty());
                let mut breakpoint = editor.read(cx).breakpoint(row, cx).unwrap_or(Breakpoint::at(row));
                match edit {
                    BreakpointEdit::Condition => breakpoint.condition = text,
                    _ => breakpoint.log_message = text,
                }
                editor.update(cx, |e, cx| e.set_breakpoint(breakpoint, cx));
            }
            ws.close_modal(window, cx);
        });
        self.modals.open(Modal::Input(dialog), subscription);
        cx.notify();
    }

    pub(super) fn debug_session(&self) -> Option<Entity<DebugSession>> {
        self.debug.as_ref().map(|(s, _)| s.clone())
    }

    /// Resume (⌥⌘R / F9; F5 in VS Code and Zed): continue, or with nothing
    /// to continue, debug the last configuration again (else at the caret).
    pub(super) fn resume(&mut self, _: &Resume, window: &mut Window, cx: &mut Context<Self>) {
        match self.debug_session() {
            Some(session) if session.read(cx).is_paused() => session.update(cx, |s, cx| s.resume(cx)),
            Some(session) if session.read(cx).is_active() => {}
            _ => match self.last_debug.clone() {
                Some(target) => self.debug_target(target, window, cx),
                None => window.dispatch_action(Box::new(editor::DebugAtCaret), cx),
            },
        }
    }

    pub(super) fn pause_program(&mut self, _: &PauseProgram, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(session) = self.debug_session() {
            session.update(cx, |s, cx| s.pause(cx));
        }
    }

    pub(super) fn step_over(&mut self, _: &StepOver, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(session) = self.debug_session() {
            session.update(cx, |s, cx| s.step_over(cx));
        }
    }

    pub(super) fn step_into(&mut self, _: &StepInto, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(session) = self.debug_session() {
            session.update(cx, |s, cx| s.step_into(cx));
        }
    }

    pub(super) fn step_out(&mut self, _: &StepOut, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(session) = self.debug_session() {
            session.update(cx, |s, cx| s.step_out(cx));
        }
    }

    pub(super) fn toggle_debug_panel(&mut self, _: &ToggleDebugPanel, window: &mut Window, cx: &mut Context<Self>) {
        if self.debug.is_none() {
            self.toast(ToastKind::Info, "Not debugging", Some("Start with Debug at Caret or Debug… in the Run menu".into()), cx);
            return;
        }
        self.toggle_bottom(BottomPanel::Debug);
        if !self.shows(BottomPanel::Debug) {
            self.focus_active(window, cx);
        }
        cx.notify();
    }

    pub(super) fn render_debug_panel(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let (session, _) = self.debug.as_ref()?;
        let theme = Theme::get(cx).clone();
        Some(
            area(&theme)
                .h(self.shown_panel_height())
                .flex_shrink_0()
                .child(cached(session))
                .child(self.resize_handle(Edge::Problems, cx)),
        )
    }

    /// Run… (⌃⌥R / Alt+Shift+F10): the project's configurations and the current file.
    pub(super) fn run_configuration(&mut self, _: &RunConfiguration, window: &mut Window, cx: &mut Context<Self>) {
        let Some(targets) = self.configurations(self.last_run.clone(), false, cx) else { return };
        self.close_modal(window, cx);
        self.open_picker(PickerMode::Run, window, cx);
        if let Some(Modal::Picker(picker)) = &self.modals.current {
            picker.update(cx, |p, cx| p.set_run_targets(targets, cx));
        }
    }

    /// Debug… (⌃⌥D / Alt+Shift+F9): the configurations that can be debugged.
    pub(super) fn debug_configuration(&mut self, _: &DebugConfiguration, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mut targets) = self.configurations(self.last_debug.clone(), true, cx) else { return };
        targets.retain(|t| t.debug.is_some());
        if targets.is_empty() {
            self.toast(ToastKind::Info, "Nothing to debug here", Some("Rust, Go, Python and JavaScript tests and programs can be debugged".into()), cx);
            return;
        }
        self.close_modal(window, cx);
        self.open_picker(PickerMode::Debug, window, cx);
        if let Some(Modal::Picker(picker)) = &self.modals.current {
            picker.update(cx, |p, cx| p.set_run_targets(targets, cx));
        }
    }

    /// Attach to Process… (⌥⇧F5 / Ctrl+Alt+F5 in JetBrains): debug a program
    /// that's already running; the adapter depends on what it runs.
    pub(super) fn attach_to_process(&mut self, _: &AttachToProcess, window: &mut Window, cx: &mut Context<Self>) {
        // A remote project's processes are its host's, Linux or macOS.
        if cfg!(windows) && !self.primary_folder().is_some_and(crate::fs::is_remote) {
            self.toast(ToastKind::Info, "Attaching to a process isn't supported on Windows yet", None, cx);
            return;
        }
        self.close_modal(window, cx);
        self.open_picker(PickerMode::Attach, window, cx);
        let cwd = self.active_folder(cx).or_else(|| std::env::var_os("HOME").map(PathBuf::from)).unwrap_or_default();
        let task = cx.spawn(async move |ws, cx| {
            let dir = cwd.clone();
            let processes = cx.background_executor().spawn(async move { launch::processes(&dir) }).await;
            let targets: Vec<RunTarget> = processes
                .into_iter()
                .map(|p| RunTarget {
                    name: format!("{} ({})", p.name, p.pid),
                    command: p.command,
                    cwd: cwd.clone(),
                    row: None,
                    rows: 0..0,
                    debug: Some(DebugSpec::Attach { pid: p.pid, program: p.program, adapter: None }),
                    test: None,
                })
                .collect();
            ws.update(cx, |ws, cx| {
                if let Some(Modal::Picker(picker)) = &ws.modals.current
                    && picker.read(cx).mode() == PickerMode::Attach
                {
                    picker.update(cx, |p, cx| p.set_run_targets(targets, cx));
                }
            })
            .ok();
        });
        task.detach();
    }

    /// Asks which debugger attaches to `target`'s process: lldb-dap (native
    /// code) or one an extension's code provides.
    fn choose_attach_debugger(&mut self, target: RunTarget, window: &mut Window, cx: &mut Context<Self>) {
        const NATIVE: &str = "";
        let mut choices = vec![crate::picker::Choice { id: NATIVE.into(), label: "lldb-dap".into(), detail: Some("Native code".into()), icon: Some(Icon::Bug.path().into()), file: None }];
        choices.extend(crate::debugger::extension::adapters().into_iter().map(|(id, extension)| crate::picker::Choice {
            id: id.into(),
            label: id.into(),
            detail: Some(format!("{extension} extension").into()),
            icon: Some(Icon::Bug.path().into()),
            file: None,
        }));
        let picker = cx.new(|cx| {
            let mut picker = Picker::new(PickerMode::Choices, None, Arc::new(Vec::new()), Vec::new(), Arc::new(Vec::new()), window, cx);
            picker.set_choices(format!("Debug {} with", target.name).into(), "Filter debuggers", choices, cx);
            picker.set_title_icon(Icon::Bug, cx);
            picker
        });
        let subscription = cx.subscribe_in(&picker, window, move |ws, _, event: &PickerEvent, window, cx| match event {
            PickerEvent::Chosen(id) => {
                let mut target = target.clone();
                if let Some(DebugSpec::Attach { adapter, .. }) = &mut target.debug {
                    // lldb-dap is chosen by naming it, so this isn't asked again.
                    *adapter = Some(if id == NATIVE { "lldb-dap".into() } else { id.clone() });
                }
                ws.close_modal(window, cx);
                ws.debug_target(target, window, cx);
            }
            PickerEvent::Dismissed => ws.close_modal(window, cx),
            _ => {}
        });
        self.modals.open(Modal::Picker(picker), subscription);
        cx.notify();
    }

    /// Run… and Debug…'s list: settings' configurations, the project's, the
    /// current file's; `last` first. None (after a notice) when there's nothing.
    /// What Run… (or with `debug`, Debug…) offers: settings' configurations,
    /// detected project commands, the current file's tests and mains, and for
    /// Debug the project's own debug configurations (`.vscode/launch.json`,
    /// `.zed/debug.json`).
    pub(super) fn configurations(&mut self, last: Option<RunTarget>, debug: bool, cx: &mut Context<Self>) -> Option<Vec<RunTarget>> {
        let Some(targets) = self.find_configurations(last, debug, cx) else {
            self.toast(ToastKind::Info, "Open a folder or a file to run something", None, cx);
            return None;
        };
        if targets.is_empty() {
            self.toast(ToastKind::Info, "Nothing to run here", Some("Add run_configurations to settings.json".into()), cx);
            return None;
        }
        Some(targets)
    }

    /// `configurations`' list, without a word when it's empty (None: no
    /// folder or file to run from).
    pub(super) fn find_configurations(&mut self, last: Option<RunTarget>, debug: bool, cx: &mut Context<Self>) -> Option<Vec<RunTarget>> {
        let current = self.active_editor(cx).and_then(|e| {
            let doc = e.read(cx).doc.read(cx);
            doc.path.clone().map(|p| (p, doc.language))
        });
        // The current file's project folder (else the primary one; without a
        // project, the file's own folder) has the settings' configurations.
        let root = current
            .as_ref()
            .and_then(|(p, _)| self.folders.as_ref()?.folder_of(p).map(Path::to_path_buf))
            .or_else(|| self.primary_dir())
            .or_else(|| current.as_ref().and_then(|(p, _)| p.parent().map(Path::to_path_buf)));
        let root = root?;
        let mut targets: Vec<RunTarget> = Settings::get(cx)
            .at(&root)
            .run_configurations
            .iter()
            .map(|c| RunTarget {
                name: c.name.clone(),
                command: c.command.clone(),
                cwd: c.cwd.as_ref().map(|d| root.join(d)).unwrap_or_else(|| root.clone()),
                row: None,
                rows: 0..0,
                debug: None,
                test: None,
            })
            .collect();
        // Each folder's own debug configurations and commands; with several
        // folders, named after their folder ("web: npm test").
        let folders: Vec<PathBuf> = self.folders.as_ref().map_or_else(|| vec![root.clone()], |p| p.folders().to_vec());
        let several = folders.len() > 1;
        for folder in &folders {
            let current = current.as_ref().filter(|(p, _)| p.starts_with(folder));
            let mut found = Vec::new();
            if debug {
                found.extend(launch::project_configurations(folder, current.map(|(p, _)| p.as_path())));
            }
            found.extend(run::project_targets(folder, current.map(|(p, l)| (p.as_path(), *l))));
            if several {
                let name = crate::project_folders::folder_name(folder);
                for target in &mut found {
                    target.name = format!("{name}: {}", target.name);
                }
            }
            targets.extend(found);
        }
        // Then the current file's tests and mains, by name.
        if let Some(editor) = self.active_editor(cx) {
            let file = editor.update(cx, |e, cx| e.run_targets(cx));
            targets.extend(file.iter().filter(|t| !targets.iter().any(|o| o.command == t.command)).cloned().collect::<Vec<_>>());
        }
        // The last one comes first, so Enter repeats it.
        if let Some(last) = last {
            // Debug configurations have no command: those go by name.
            targets.retain(|t| !(t.command == last.command && t.cwd == last.cwd && (!t.command.is_empty() || t.name == last.name)));
            targets.insert(0, last);
        }
        Some(targets)
    }

    pub(super) fn close_terminal(&mut self, _: &CloseTerminal, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(terminal) = self.active_terminal(cx) {
            self.close_terminals(vec![terminal], window, cx);
        }
    }

    /// Closes terminal tabs, asking first when that would end a command
    /// running in one (the shell isn't at its prompt) or a Run tab's program.
    /// Cancel keeps them all.
    pub(super) fn close_terminals(&mut self, terminals: Vec<Entity<TerminalView>>, window: &mut Window, cx: &mut Context<Self>) {
        use crate::terminal::Running;
        let mut running: Vec<(SharedString, String)> = Vec::new();
        let mut asks: Vec<(SharedString, Running)> = Vec::new();
        for terminal in &terminals {
            let title = terminal.read(cx).title();
            match terminal.read(cx).running_process() {
                Running::Known(process) => running.extend(process.map(|p| (title, p))),
                ask => asks.push((title, ask)),
            }
        }
        if asks.is_empty() {
            self.confirm_close_terminals(terminals, running, window, cx);
            return;
        }
        // A remote shell's host is asked off the UI thread, and not for
        // long: a stalled connection would hold the request for minutes.
        let unanswered: Vec<(SharedString, String)> = asks.iter().map(|(title, _)| (title.clone(), "a command (the host isn't answering)".to_string())).collect();
        let job = cx.background_executor().spawn(async move { asks.into_iter().filter_map(|(title, ask)| Some((title, ask.answer()?))).collect::<Vec<_>>() });
        let timer = cx.background_executor().timer(HOST_ANSWER_WAIT);
        cx.spawn_in(window, async move |this, cx| {
            let answered = match futures::future::select(job, timer).await {
                futures::future::Either::Left((answered, _)) => answered,
                futures::future::Either::Right(_) => unanswered,
            };
            running.extend(answered);
            this.update_in(cx, |ws, window, cx| ws.confirm_close_terminals(terminals, running, window, cx)).ok();
        })
        .detach();
    }

    /// Closes the tabs, asking first when `running` lists what they'd end.
    fn confirm_close_terminals(&mut self, terminals: Vec<Entity<TerminalView>>, running: Vec<(SharedString, String)>, window: &mut Window, cx: &mut Context<Self>) {
        let Some((title, process)) = running.first() else {
            for terminal in &terminals {
                self.remove_terminal(terminal, window, cx);
            }
            return;
        };
        let (message, detail) = match running.len() {
            1 if terminals.len() == 1 => (format!("Close “{title}”?"), format!("{process} is still running in it. Closing the tab ends it.")),
            1 => ("Close the terminals?".into(), format!("{process} is still running in “{title}”. Closing the tabs ends it.")),
            n => {
                let list = running.iter().map(|(title, process)| format!("{process} in “{title}”")).collect::<Vec<_>>().join(", ");
                ("Close the terminals?".into(), format!("{n} processes are still running: {list}. Closing the tabs ends them."))
            }
        };
        // Ending a process can't be undone: Return doesn't confirm.
        let answer = ask(window, &message, &detail, "Close", false, cx);
        cx.spawn_in(window, async move |this, cx| {
            if answer.await {
                this.update_in(cx, |ws, window, cx| {
                    for terminal in &terminals {
                        ws.remove_terminal(terminal, window, cx);
                    }
                })
                .ok();
            }
        })
        .detach();
    }

    /// Opens a new shell in a group of its own beside the current group.
    pub(super) fn split_terminal(&mut self, _: &SplitTerminal, window: &mut Window, cx: &mut Context<Self>) {
        self.restore_terminals(window, cx);
        let cwd = self.terminal_cwd(cx);
        let place = if self.terminals.read(cx).is_empty() {
            TerminalPlace::Tab { group: 0, ix: None }
        } else {
            TerminalPlace::GroupAfter(self.terminals.read(cx).active_group())
        };
        self.open_terminal(cwd, None, place, true, window, cx);
    }

    pub(super) fn remove_terminal(&mut self, terminal: &Entity<TerminalView>, window: &mut Window, cx: &mut Context<Self>) {
        let was_focused = terminal.focus_handle(cx).contains_focused(window, cx);
        if self.terminals.update(cx, |p, cx| p.remove(terminal, cx)).is_none() {
            return;
        }
        if self.terminals.read(cx).is_empty() {
            self.hide_bottom(BottomPanel::Terminal);
            self.save_state(cx);
            self.focus_active(window, cx);
        } else if was_focused {
            self.focus_terminal(window, cx);
        }
        self.schedule_session_save(cx);
        cx.notify();
    }

    /// Renames the current terminal tab (Find Action's Rename Terminal).
    pub(super) fn rename_terminal(&mut self, _: &RenameTerminal, window: &mut Window, cx: &mut Context<Self>) {
        match self.active_terminal(cx) {
            Some(terminal) => self.open_rename_terminal(terminal, window, cx),
            None => self.toast(ToastKind::Info, "No terminal to rename", None, cx),
        }
    }

    pub(super) fn open_rename_terminal(&mut self, terminal: Entity<TerminalView>, window: &mut Window, cx: &mut Context<Self>) {
        let initial = terminal.read(cx).title().to_string();
        self.close_modal(window, cx);
        let hint = "Leave empty to show the shell's own title";
        let dialog =
            cx.new(|cx| InputDialog::new("Rename Terminal", Icon::Terminal, hint, &initial, Some(0..initial.len()), window, cx).allow_empty());
        let subscription = cx.subscribe_in(&dialog, window, move |ws, _, event: &InputDialogEvent, window, cx| {
            if let InputDialogEvent::Confirm(name) = event {
                terminal.update(cx, |t, cx| t.set_custom_title(Some(name.clone()), cx));
                ws.schedule_session_save(cx);
            }
            ws.close_modal(window, cx);
            // Back to the terminal, rather than the editor `close_modal` focuses.
            if let Some((g, ix)) = ws.terminal_position(&terminal, cx) {
                ws.activate_terminal(g, ix, window, cx);
            }
        });
        self.modals.open(Modal::Input(dialog), subscription);
        cx.notify();
    }

    /// A terminal tab's right-click menu.
    pub(super) fn open_terminal_tab_menu(&mut self, terminal: Entity<TerminalView>, position: gpui::Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some((g, ix)) = self.terminal_position(&terminal, cx) else { return };
        let count = self.terminals.read(cx).tabs(g).len();
        let run = terminal.read(cx).run().map(|(_, state)| *state);
        let renamed = terminal.read(cx).custom_title().is_some();
        let mut entries = Vec::new();
        let mut actions = Vec::new();
        let mut add = |entry: MenuEntry, action: Option<MenuAction>| {
            entries.push(entry);
            actions.push(action);
        };
        let tab = |action: TerminalTabAction| Some(MenuAction::TerminalTab(action, terminal.clone()));
        add(MenuEntry::item("Rename…", Icon::Pencil), tab(TerminalTabAction::Rename));
        if renamed {
            add(MenuEntry::text("Reset Name"), tab(TerminalTabAction::ResetName));
        }
        add(MenuEntry::text("Clear"), tab(TerminalTabAction::Clear));
        match run {
            Some(RunState::Running) => add(MenuEntry::item("Stop", Icon::Stop).shortcut(binding_label(&StopRun, window)), tab(TerminalTabAction::Stop)),
            Some(RunState::Exited(_)) => add(MenuEntry::item("Rerun", Icon::Refresh), tab(TerminalTabAction::Rerun)),
            None => {}
        }
        add(MenuEntry::Separator, None);
        add(MenuEntry::item("New Terminal", Icon::Plus).shortcut(binding_label(&NewTerminal, window)), tab(TerminalTabAction::New));
        add(
            MenuEntry::item("Split Terminal", Icon::SplitRight).shortcut(binding_label(&SplitTerminal, window)),
            tab(TerminalTabAction::Split),
        );
        add(MenuEntry::Separator, None);
        add(MenuEntry::item("Close", Icon::X), tab(TerminalTabAction::Close));
        if count > 1 {
            add(MenuEntry::text("Close Others"), tab(TerminalTabAction::CloseOthers));
        }
        if ix + 1 < count {
            add(MenuEntry::text("Close Tabs to the Right"), tab(TerminalTabAction::CloseToTheRight));
        }
        if count > 1 {
            add(MenuEntry::text("Close All"), tab(TerminalTabAction::CloseAll));
        }
        self.show_context_menu(entries, actions, position, None, window, cx);
    }

    /// A terminal's right-click menu, over its output.
    pub(super) fn open_terminal_menu(&mut self, terminal: Entity<TerminalView>, position: gpui::Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let selected = terminal.read(cx).has_selection();
        let mut entries = Vec::new();
        let mut actions = Vec::new();
        let mut add = |entry: MenuEntry, action: Option<MenuAction>| {
            entries.push(entry);
            actions.push(action);
        };
        let keys = |action: &dyn gpui::Action| crate::ui::binding_label_in(action, "Workspace Terminal", window);
        let tab = |action: TerminalTabAction| Some(MenuAction::TerminalTab(action, terminal.clone()));
        if selected {
            add(MenuEntry::item("Copy", Icon::Copy).shortcut(keys(&TerminalCopy)), tab(TerminalTabAction::Copy));
        }
        add(MenuEntry::item("Paste", Icon::Clipboard).shortcut(keys(&TerminalPaste)), tab(TerminalTabAction::Paste));
        add(MenuEntry::text("Select All"), tab(TerminalTabAction::SelectAll));
        // Shell integration knows where each command's output is.
        if terminal.read(cx).has_commands() {
            add(MenuEntry::text("Copy Command Output"), tab(TerminalTabAction::CopyCommandOutput(position)));
        }
        add(MenuEntry::Separator, None);
        add(MenuEntry::item("Find…", Icon::Search).shortcut(keys(&TerminalFind)), tab(TerminalTabAction::Find));
        add(MenuEntry::text("Clear").shortcut(keys(&TerminalClear)), tab(TerminalTabAction::Clear));
        add(MenuEntry::Separator, None);
        add(
            MenuEntry::item("Split Terminal", Icon::SplitRight).shortcut(keys(&SplitTerminal)),
            tab(TerminalTabAction::Split),
        );
        self.show_context_menu(entries, actions, position, None, window, cx);
    }

    pub(super) fn run_terminal_tab_action(&mut self, action: TerminalTabAction, terminal: Entity<TerminalView>, window: &mut Window, cx: &mut Context<Self>) {
        let Some((g, ix)) = self.terminal_position(&terminal, cx) else { return };
        let closing: Vec<Entity<TerminalView>> = match action {
            // Closing the menu focused the editor; these act in the terminal, which keeps the keyboard.
            TerminalTabAction::Copy | TerminalTabAction::Paste | TerminalTabAction::SelectAll | TerminalTabAction::Find => {
                self.activate_terminal(g, ix, window, cx);
                terminal.update(cx, |t, cx| match action {
                    TerminalTabAction::Copy => t.copy(&TerminalCopy, window, cx),
                    TerminalTabAction::Paste => t.paste(&TerminalPaste, window, cx),
                    TerminalTabAction::SelectAll => t.select_all(cx),
                    _ => t.open_search(&TerminalFind, window, cx),
                });
                return;
            }
            TerminalTabAction::CopyCommandOutput(position) => {
                terminal.update(cx, |t, cx| t.copy_command_output_at(position, cx));
                return self.activate_terminal(g, ix, window, cx);
            }
            TerminalTabAction::Rename => return self.open_rename_terminal(terminal, window, cx),
            TerminalTabAction::ResetName => {
                terminal.update(cx, |t, cx| t.set_custom_title(None, cx));
                self.schedule_session_save(cx);
                return;
            }
            TerminalTabAction::Clear => {
                terminal.update(cx, |t, cx| t.clear_all(cx));
                return self.activate_terminal(g, ix, window, cx);
            }
            TerminalTabAction::Stop => {
                terminal.update(cx, |t, cx| t.interrupt(cx));
                return;
            }
            TerminalTabAction::Rerun => {
                if let Some((target, _)) = terminal.read(cx).run().cloned() {
                    self.run_target(target, window, cx);
                }
                return;
            }
            TerminalTabAction::New => {
                self.terminals.update(cx, |p, _| p.set_active_group(g));
                return self.new_terminal(&NewTerminal, window, cx);
            }
            TerminalTabAction::Split => {
                self.terminals.update(cx, |p, _| p.set_active_group(g));
                return self.split_terminal(&SplitTerminal, window, cx);
            }
            TerminalTabAction::Close => vec![terminal],
            TerminalTabAction::CloseOthers => self.terminals.read(cx).tabs(g).iter().filter(|t| **t != terminal).cloned().collect(),
            TerminalTabAction::CloseToTheRight => self.terminals.read(cx).tabs(g)[ix + 1..].to_vec(),
            TerminalTabAction::CloseAll => self.terminals.read(cx).tabs(g).to_vec(),
        };
        if action != TerminalTabAction::CloseAll && action != TerminalTabAction::Close {
            // The tab that was right-clicked stays, as the current one.
            self.activate_terminal(g, ix, window, cx);
        }
        self.close_terminals(closing, window, cx);
    }
}

impl Workspace {
    // ---- Test results -----------------------------------------------------------------

    /// A test run's results: the gutter's marks (every editor), a tab in the
    /// Find panel with Rerun Failed and Rerun, and a notification that says
    /// how it went (the panel isn't shown over the run's output unasked).
    pub(super) fn show_test_run(&mut self, target: RunTarget, run: crate::test_run::TestRun, cx: &mut Context<Self>) {
        use crate::{results_panel::TabButton, test_run};
        let mut statuses = (*self.test_statuses).clone();
        test_run::record(&mut statuses, &run);
        self.test_statuses = Arc::new(statuses);
        for editor in self.shown_editors(cx) {
            let statuses = self.test_statuses.clone();
            editor.update(cx, |e, cx| e.set_test_statuses(statuses, cx));
        }
        let this = cx.entity().downgrade();
        let run_button = |label: &str, icon: Icon, target: RunTarget| {
            let this = this.clone();
            TabButton {
                icon,
                label: label.to_string().into(),
                on_click: std::rc::Rc::new(move |window, cx| {
                    this.update(cx, |ws, cx| ws.run_target(target.clone(), window, cx)).ok();
                }),
                on: false,
            }
        };
        let mut buttons = Vec::new();
        if let Some(failed) = test_run::rerun_failed(&target, &run) {
            buttons.push(run_button("Rerun Failed", Icon::Refresh, failed));
        }
        buttons.push(run_button("Rerun", Icon::Play, target.clone()));
        let failed = run.count(test_run::TestStatus::Failed);
        let summary = run.summary();
        let title = format!("{}: {summary}", target.name);
        // Run from the Test Explorer, the explorer stays in front: it shows the marks itself.
        let behind = self.results.read(cx).shows_kind(super::test_explorer::TESTS_TAB);
        self.results.update(cx, |p, cx| p.fill_kind("test-results", title.into(), test_run::tree(&run), buttons, behind, cx));
        self.has_results = true;
        self.refresh_tests_tab(cx);
        let (kind, message) = match failed {
            0 => (ToastKind::Success, format!("Tests passed: {summary}")),
            _ => (ToastKind::Error, format!("Tests failed: {summary}")),
        };
        let button = (!self.shows(BottomPanel::Results)).then_some(ToastButton::ShowTestResults);
        self.toast_with_button(kind, message, None, button, cx);
        self.last_tests = Some((target, run));
        cx.notify();
    }

    /// Rerun Failed Tests: the last test run's failed tests, the way it ran them.
    pub(super) fn rerun_failed_tests(&mut self, _: &RerunFailedTests, window: &mut Window, cx: &mut Context<Self>) {
        let rerun = self.last_tests.as_ref().and_then(|(target, run)| crate::test_run::rerun_failed(target, run));
        match rerun {
            Some(target) => self.run_target(target, window, cx),
            None => self.toast(ToastKind::Info, "No failed tests to run again", None, cx),
        }
    }
}

/// Where the run widget's dropdown opens: under the title bar's
/// configuration button, or beside the activity bar's Run (true: the bar is
/// on the window's right, so it opens leftward).
#[derive(Clone, Copy)]
pub(super) enum RunMenuAnchor {
    Below(Bounds<Pixels>),
    Beside(Bounds<Pixels>, bool),
}

/// What the run widget's dropdown is made from.
pub(super) struct RunMenu<'a> {
    /// The active file's name, for Current File.
    pub file: Option<String>,
    /// What Current File runs now; none: nothing in the file runs.
    pub current: Option<RunTarget>,
    pub selection: &'a RunSelection,
    pub recent: &'a [RunTarget],
    /// Every configuration Run… lists.
    pub all: &'a [RunTarget],
    /// A project is open (its settings have the configurations).
    pub project: bool,
}

/// `t` if Run (or with `debug`, Debug) can start it: a project's debug
/// configuration (launch.json) has no command to run.
pub(super) fn runnable(t: &RunTarget, debug: bool) -> Option<&RunTarget> {
    let can = if debug { t.debug.is_some() } else { !t.command.is_empty() };
    can.then_some(t)
}

/// A configuration's icon in the run widget: tests, a file, or a command.
pub(super) fn run_icon(t: &RunTarget) -> Icon {
    if t.test.is_some() || t.name.starts_with("Test") {
        Icon::CircleCheck
    } else if t.name.starts_with("Run '") {
        Icon::FileCode
    } else {
        Icon::Terminal
    }
}

/// The run widget's dropdown: its entries, each one's action, and each
/// item's buttons' actions (by the item's index).
pub(super) struct RunMenuParts {
    pub entries: Vec<MenuEntry>,
    pub actions: Vec<Option<MenuAction>>,
    pub buttons: Vec<Vec<MenuAction>>,
}

/// The dropdown's entries: Current File, Recent, All Configurations (a
/// submenu) and Edit Configurations…. A row selects its configuration; its
/// ▶ / 🐞 run or debug it once.
pub(super) fn run_menu(menu: &RunMenu, play: Hsla) -> RunMenuParts {
    // An item with its row's action and its buttons' actions.
    type Row = (MenuEntry, Option<MenuAction>, Vec<MenuAction>);
    let with_buttons = |entry: MenuEntry, select: RunSelection, target: Option<&RunTarget>| -> Row {
        let (mut entry, mut buttons) = (entry, Vec::new());
        if let Some(t) = target {
            if runnable(t, false).is_some() {
                entry = entry.button(Icon::Play, Some(play));
                buttons.push(MenuAction::Launch(t.clone(), false));
            }
            if t.debug.is_some() {
                entry = entry.button(Icon::Bug, None);
                buttons.push(MenuAction::Launch(t.clone(), true));
            }
        }
        (entry, Some(MenuAction::SelectRun(select)), buttons)
    };
    let chosen = |t: &RunTarget| matches!(menu.selection, RunSelection::Config(s) if run::same_run(s, t));
    let config = |t: &RunTarget| -> Row {
        let entry = MenuEntry::item(t.name.clone(), run_icon(t)).checked(chosen(t));
        with_buttons(entry, RunSelection::Config(t.clone()), Some(t))
    };

    let mut builder = MenuBuilder::default();
    let mut buttons: Vec<Vec<MenuAction>> = Vec::new();
    let mut add = |builder: &mut MenuBuilder<MenuAction>, (entry, action, row_buttons): Row| {
        builder.add(entry, action);
        buttons.resize(builder.len() - 1, Vec::new());
        buttons.push(row_buttons);
    };

    let current = MenuEntry::item("Current File", Icon::FileCode).hint(menu.file.clone()).checked(menu.selection.is_current_file());
    add(&mut builder, with_buttons(current, RunSelection::CurrentFile, menu.current.as_ref()));
    if !menu.recent.is_empty() {
        builder.section("Recent");
        for target in menu.recent {
            add(&mut builder, config(target));
        }
    }
    builder.separator();
    if !menu.all.is_empty() {
        // The submenu's row, then its items: their buttons follow them.
        let first = builder.len() + 1;
        let rows: Vec<Row> = menu.all.iter().map(config).collect();
        let (children, child_buttons): (Vec<_>, Vec<_>) = rows.into_iter().map(|(e, a, b)| ((e, a), b)).unzip();
        builder.submenu("All Configurations", Some(Icon::FileText), children);
        buttons.resize(first, Vec::new());
        buttons.extend(child_buttons);
    }
    let edit: Box<dyn gpui::Action> = if menu.project { Box::new(OpenProjectSettings) } else { Box::new(OpenSettingsFile) };
    builder.add(MenuEntry::item("Edit Configurations…", Icon::Settings), Some(MenuAction::Run(edit)));
    let (entries, actions) = builder.finish();
    buttons.resize(entries.len(), Vec::new());
    RunMenuParts { entries, actions, buttons }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(name: &str) -> RunTarget {
        RunTarget { name: name.into(), command: name.into(), cwd: "/p".into(), row: None, rows: 0..0, debug: None, test: None }
    }

    fn label(entry: &MenuEntry) -> &str {
        match entry {
            MenuEntry::Item { label, .. } | MenuEntry::Submenu { label, .. } | MenuEntry::Header(label) => label.as_ref(),
            MenuEntry::Separator => "-",
        }
    }

    /// The entry labelled `name`, its index.
    fn find(menu: &RunMenuParts, name: &str) -> usize {
        menu.entries.iter().position(|e| label(e) == name).unwrap()
    }

    #[test]
    fn run_menu_actions_and_buttons_match_its_entries() {
        let python = DebugSpec::Python { program: Some("/p/a.py".into()), module: None, args: Vec::new() };
        let current = RunTarget { debug: Some(python), ..target("Run 'a.py'") };
        let recent = vec![target("Dev server")];
        let all = vec![target("Dev server"), target("npm test")];
        let selection = RunSelection::Config(target("Dev server"));
        let menu = RunMenu { file: Some("a.py".into()), current: Some(current), selection: &selection, recent: &recent, all: &all, project: true };
        let parts = run_menu(&menu, Hsla::default());
        assert_eq!(parts.entries.len(), parts.actions.len());
        assert_eq!(parts.entries.len(), parts.buttons.len());
        let labels: Vec<&str> = parts.entries.iter().map(label).collect();
        assert_eq!(labels, ["Current File", "-", "Recent", "Dev server", "-", "All Configurations", "Dev server", "npm test", "Edit Configurations…"]);
        // Current File: its row selects it, its ▶ and 🐞 run and debug what it runs.
        assert!(matches!(&parts.entries[0], MenuEntry::Item { checked: false, .. }));
        assert!(matches!(&parts.actions[0], Some(MenuAction::SelectRun(RunSelection::CurrentFile))));
        assert!(matches!(&parts.buttons[0][..], [MenuAction::Launch(_, false), MenuAction::Launch(t, true)] if t.name == "Run 'a.py'"));
        // A recent run: checked (it's the choice); its ▶ runs it.
        assert!(matches!(&parts.entries[3], MenuEntry::Item { checked: true, .. }));
        assert!(matches!(&parts.actions[3], Some(MenuAction::SelectRun(RunSelection::Config(t))) if t.name == "Dev server"));
        assert!(matches!(&parts.buttons[3][..], [MenuAction::Launch(t, false)] if t.name == "Dev server"));
        // In the submenu, buttons stay with their own rows.
        let npm = find(&parts, "npm test");
        assert!(matches!(&parts.actions[npm], Some(MenuAction::SelectRun(RunSelection::Config(t))) if t.name == "npm test"));
        assert!(matches!(&parts.buttons[npm][..], [MenuAction::Launch(t, false)] if t.name == "npm test"));
        assert!(parts.buttons[find(&parts, "All Configurations")].is_empty());
        assert!(matches!(parts.actions.last(), Some(Some(MenuAction::Run(_)))));
    }

    #[test]
    fn debug_only_configurations_get_no_run_button() {
        // `.vscode/launch.json`'s: a debug session, no command.
        let python = DebugSpec::Python { program: Some("/p/a.py".into()), module: None, args: Vec::new() };
        let launch = RunTarget { command: String::new(), debug: Some(python), ..target("Attach") };
        let recent = vec![launch.clone()];
        let menu = RunMenu { file: None, current: None, selection: &RunSelection::CurrentFile, recent: &recent, all: &[], project: true };
        let parts = run_menu(&menu, Hsla::default());
        let row = find(&parts, "Attach");
        assert!(matches!(&parts.entries[row], MenuEntry::Item { buttons, .. } if buttons.len() == 1));
        assert!(matches!(&parts.buttons[row][..], [MenuAction::Launch(_, true)]));
        // Run doesn't take it either.
        assert!(runnable(&launch, false).is_none());
        assert!(runnable(&launch, true).is_some());
    }

    #[test]
    fn run_menu_without_recent_runs_or_a_file() {
        let menu = RunMenu { file: None, current: None, selection: &RunSelection::CurrentFile, recent: &[], all: &[], project: false };
        let parts = run_menu(&menu, Hsla::default());
        let labels: Vec<&str> = parts.entries.iter().map(label).collect();
        assert_eq!(labels, ["Current File", "-", "Edit Configurations…"]);
        // Current File, without buttons when there's nothing to run, and checked.
        assert!(matches!(&parts.entries[0], MenuEntry::Item { checked: true, buttons, .. } if buttons.is_empty()));
    }
}
