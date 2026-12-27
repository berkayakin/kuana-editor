//! Panes and tabs: splitting, moving, pinning, closing.

use super::*;

impl Workspace {
    // ---- Panes and tab management ---------------------------------------------------------

    pub(super) fn split_right(&mut self, _: &SplitRight, window: &mut Window, cx: &mut Context<Self>) {
        self.split(Side::Right, window, cx);
    }

    pub(super) fn split_down(&mut self, _: &SplitDown, window: &mut Window, cx: &mut Context<Self>) {
        self.split(Side::Down, window, cx);
    }

    /// A new pane beside the current one, on `side`, showing the current tab
    /// too (for a file, a second editor of the same document, with its own
    /// carets and scroll; see `PaneItem::split`). Splitting the other way
    /// than the pane's neighbors divides the pane itself, so panes make
    /// grids.
    pub(super) fn split(&mut self, side: Side, window: &mut Window, cx: &mut Context<Self>) {
        let source = self.active_pane.clone();
        if !can_split(source.read(cx).bounds(), side, layout_gap(Theme::get(cx))) {
            self.toast(ToastKind::Info, "No room to split this pane", None, cx);
            return;
        }
        let shown = self.active_item(cx);
        // A file split to see it twice is one to keep: not a preview tab.
        if let Some(item) = &shown {
            source.update(cx, |p, cx| p.keep(item.entity_id(), cx));
        }
        let pane = self.new_pane(window, cx);
        self.center.split(&source, pane.clone(), side);
        self.active_pane = pane;
        match shown {
            Some(item) => {
                self.load_item(&item, cx);
                let split = item.split(cx);
                self.add_tab(split, window, cx);
            }
            None => window.focus(&self.focus_handle, cx),
        }
        self.schedule_session_save(cx);
        cx.notify();
    }

    /// Moves a tab to `to` (before index `before`, or at the end); its pin
    /// goes with it.
    pub(super) fn move_tab(&mut self, item: &PaneItem, to: &Entity<Pane>, before: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let Some((from, ix)) = self.locate(item.entity_id(), cx) else { return };
        let before = before.map(|b| if from == *to && b > ix { b - 1 } else { b });
        let Some(pinned) = from.update(cx, |p, cx| p.remove(item.entity_id(), cx)) else { return };
        to.update(cx, |p, cx| {
            let at = before.unwrap_or(p.tabs().len());
            p.insert(item.clone(), at, pinned, cx);
        });
        // The source pane closes if that was its last tab.
        if from != *to && from.read(cx).is_empty() {
            self.remove_pane(&from);
        }
        self.activate_item(item, window, cx);
        self.schedule_session_save(cx);
    }

    /// Moves a tab to a new pane beside `beside`, on `side` (a tab dropped
    /// near a pane's edge).
    pub(super) fn move_to_new_pane(&mut self, item: &PaneItem, beside: &Entity<Pane>, side: Side, window: &mut Window, cx: &mut Context<Self>) {
        let pane = self.new_pane(window, cx);
        if !self.center.split(beside, pane.clone(), side) {
            self.pane_subscriptions.remove(&pane.entity_id());
            return;
        }
        self.move_tab(item, &pane, None, window, cx);
        cx.notify();
    }

    pub(super) fn next_pane(&mut self, _: &NextPane, window: &mut Window, cx: &mut Context<Self>) {
        self.step_pane(true, window, cx);
    }

    pub(super) fn previous_pane(&mut self, _: &PreviousPane, window: &mut Window, cx: &mut Context<Self>) {
        self.step_pane(false, window, cx);
    }

    pub(super) fn focus_pane_left(&mut self, _: &FocusPaneLeft, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_toward(Side::Left, window, cx);
    }

    pub(super) fn focus_pane_right(&mut self, _: &FocusPaneRight, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_toward(Side::Right, window, cx);
    }

    pub(super) fn focus_pane_up(&mut self, _: &FocusPaneUp, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_toward(Side::Up, window, cx);
    }

    pub(super) fn focus_pane_down(&mut self, _: &FocusPaneDown, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_toward(Side::Down, window, cx);
    }

    /// Goes to the pane on `side` of the current one, by where the panes
    /// were drawn last (see `pane_toward`); none there, nothing happens.
    fn focus_toward(&mut self, side: Side, window: &mut Window, cx: &mut Context<Self>) {
        let from = self.active_pane.read(cx).bounds();
        let others: Vec<(Entity<Pane>, Bounds<Pixels>)> = self
            .center
            .panes()
            .into_iter()
            .filter(|p| *p != self.active_pane)
            .map(|p| {
                let bounds = p.read(cx).bounds();
                (p, bounds)
            })
            .collect();
        if let Some(pane) = pane_toward(from, side, &others) {
            self.focus_pane(&pane, window, cx);
        }
    }

    /// The pane after the current one in tree order (left to right, top to
    /// bottom), or before it; around at the ends.
    fn step_pane(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let panes = self.center.panes();
        if panes.len() < 2 {
            return;
        }
        let at = panes.iter().position(|p| *p == self.active_pane).unwrap_or(0);
        let to = if forward { (at + 1) % panes.len() } else { (at + panes.len() - 1) % panes.len() };
        self.focus_pane(&panes[to], window, cx);
    }

    /// Makes `pane` the current one, with the keyboard in its current tab
    /// (in the workspace when it has none).
    pub(super) fn focus_pane(&mut self, pane: &Entity<Pane>, window: &mut Window, cx: &mut Context<Self>) {
        self.active_pane = pane.clone();
        match pane.read(cx).active_item().cloned() {
            Some(item) => self.activate_item(&item, window, cx),
            None => window.focus(&self.focus_handle, cx),
        }
        cx.notify();
    }

    pub(super) fn toggle_pin_tab(&mut self, _: &TogglePinTab, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(item) = self.active_item(cx) {
            self.run_tab_action(TabAction::TogglePin, &item, window, cx);
        }
    }

    pub(super) fn close_other_tabs(&mut self, _: &CloseOtherTabs, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(item) = self.active_item(cx) {
            self.run_tab_action(TabAction::CloseOthers, &item, window, cx);
        }
    }

    pub(super) fn close_all_tabs(&mut self, _: &CloseAllTabs, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(item) = self.active_item(cx) {
            self.run_tab_action(TabAction::CloseAll, &item, window, cx);
        }
    }

    pub(super) fn run_tab_action(&mut self, action: TabAction, item: &PaneItem, window: &mut Window, cx: &mut Context<Self>) {
        let Some((pane, ix)) = self.locate(item.entity_id(), cx) else { return };
        let others = |keep: &dyn Fn(usize, &PaneItem) -> bool| -> Vec<PaneItem> {
            let pane = pane.read(cx);
            pane.tabs()
                .iter()
                .enumerate()
                .filter(|(i, t)| !keep(*i, t) && !pane.is_pinned(t.entity_id()))
                .map(|(_, t)| t.clone())
                .collect()
        };
        let to_close = match action {
            TabAction::Close => vec![item.clone()],
            TabAction::CloseOthers => others(&|_, t| t == item),
            TabAction::CloseAll => others(&|_, _| false),
            TabAction::CloseToTheRight => others(&|i, _| i <= ix),
            TabAction::TogglePin => {
                pane.update(cx, |p, cx| p.toggle_pin(item.entity_id(), cx));
                self.schedule_session_save(cx);
                return;
            }
            TabAction::KeepOpen => {
                pane.update(cx, |p, cx| p.keep(item.entity_id(), cx));
                self.schedule_session_save(cx);
                return;
            }
            TabAction::SelectInTree => {
                self.activate_item(item, window, cx);
                self.select_opened_file(&SelectOpenedFile, window, cx);
                return;
            }
            TabAction::Activate => {
                self.activate_item(item, window, cx);
                return;
            }
            TabAction::SplitRight | TabAction::SplitDown => {
                self.activate_item(item, window, cx);
                self.split(if action == TabAction::SplitRight { Side::Right } else { Side::Down }, window, cx);
                return;
            }
        };
        for item in to_close {
            self.close_item(&item, window, cx);
        }
    }

    pub(super) fn open_tab_menu(&mut self, item: PaneItem, position: gpui::Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let (pinned, preview) = self.locate(item.entity_id(), cx).map_or((false, false), |(pane, _)| {
            let pane = pane.read(cx);
            (pane.is_pinned(item.entity_id()), pane.is_preview(item.entity_id()))
        });
        let path = item.path(cx);
        let mut entries = Vec::new();
        let mut actions = Vec::new();
        let mut add = |entry: MenuEntry, action: Option<MenuAction>| {
            entries.push(entry);
            actions.push(action);
        };
        let tab = |action: TabAction| Some(MenuAction::Tab(action, item.clone()));
        add(MenuEntry::item("Close", Icon::X).shortcut(binding_label(&CloseTab, window)), tab(TabAction::Close));
        add(MenuEntry::text("Close Others"), tab(TabAction::CloseOthers));
        add(MenuEntry::text("Close All"), tab(TabAction::CloseAll));
        add(MenuEntry::text("Close Tabs to the Right"), tab(TabAction::CloseToTheRight));
        add(MenuEntry::Separator, None);
        if preview {
            add(MenuEntry::text("Keep Tab Open"), tab(TabAction::KeepOpen));
        }
        add(MenuEntry::item(if pinned { "Unpin Tab" } else { "Pin Tab" }, Icon::Pin), tab(TabAction::TogglePin));
        add(MenuEntry::Separator, None);
        add(
            MenuEntry::item("Split Right", Icon::SplitRight).shortcut(binding_label(&SplitRight, window)),
            tab(TabAction::SplitRight),
        );
        add(
            MenuEntry::item("Split Down", Icon::SplitDown).shortcut(binding_label(&SplitDown, window)),
            tab(TabAction::SplitDown),
        );
        if let Some(path) = path {
            add(MenuEntry::Separator, None);
            if self.in_project(&path) {
                add(
                    MenuEntry::item("Select in File Tree", Icon::FolderTree).shortcut(binding_label(&SelectOpenedFile, window)),
                    tab(TabAction::SelectInTree),
                );
            }
            add(MenuEntry::item("Copy Path", Icon::Clipboard), Some(MenuAction::Tree(TreeAction::CopyPath(path.clone()))));
            if self.in_project(&path) {
                add(
                    MenuEntry::item("Copy Relative Path", Icon::Clipboard),
                    Some(MenuAction::Tree(TreeAction::CopyRelativePath(path.clone()))),
                );
            }
            // A remote file isn't on this computer to show.
            if !crate::fs::is_remote(&path) {
                add(MenuEntry::item(reveal_label(), Icon::FolderOpen), Some(MenuAction::Tree(TreeAction::Reveal(path.clone()))));
            }
            // Extensions' commands for the tab's file.
            let language = item.editor().map(|e| e.read(cx).doc.read(cx).language.name());
            let file = crate::extensions::contrib::FileSubject { path: &path, folder: false, language };
            let ext_entries = self.extension_menu_entries(&crate::extensions::contrib::MenuPlace::EditorTab, &file);
            if !ext_entries.is_empty() {
                add(MenuEntry::Separator, None);
                for (entry, action) in ext_entries {
                    add(entry, action);
                }
            }
        }
        self.show_context_menu(entries, actions, position, None, window, cx);
    }

    /// ⌘K V: a Markdown file's preview, beside it (see `toggle_preview_of`);
    /// in a preview, closes it.
    pub(super) fn toggle_markdown_preview(&mut self, _: &ToggleMarkdownPreview, window: &mut Window, cx: &mut Context<Self>) {
        match self.active_item(cx) {
            Some(PaneItem::Editor(editor)) => self.toggle_preview_of(&editor, window, cx),
            Some(preview @ PaneItem::Preview(_)) => self.close_item(&preview, window, cx),
            _ => {}
        }
    }

    /// Shows the preview of `editor`'s Markdown document in the pane after
    /// the editor's (a new split beside it if there's none), leaving the
    /// keyboard in the editor; one showing already closes instead.
    pub(super) fn toggle_preview_of(&mut self, editor: &Entity<Editor>, window: &mut Window, cx: &mut Context<Self>) {
        if editor.read(cx).doc.read(cx).language != Language::Markdown {
            return;
        }
        let Some((editor_pane, _)) = self.locate(editor.entity_id(), cx) else { return };
        let previews = self.previews_of(&editor.read(cx).doc.clone(), cx);
        let shown = |ws: &Self, item: &PaneItem, cx: &App| ws.center.panes().iter().any(|p| p.read(cx).active_item() == Some(item));
        if previews.iter().any(|p| shown(self, p, cx)) {
            for preview in previews {
                self.remove_item(&preview, window, cx);
            }
            if let Some((pane, ix)) = self.locate(editor.entity_id(), cx) {
                self.activate_in(&pane, ix, window, cx);
            }
            return;
        }
        // Open in another pane, behind another tab: brought to the front (one
        // behind the editor itself couldn't show beside it).
        let found = previews.iter().filter_map(|p| self.locate(p.entity_id(), cx)).find(|(pane, _)| *pane != editor_pane);
        let (pane, ix) = match found {
            Some(found) => found,
            None => {
                // The pane after the editor's, else a new one to its right,
                // else the one before (else the editor's own: no room).
                let panes = self.center.panes();
                let at = panes.iter().position(|p| *p == editor_pane).unwrap_or(0);
                let pane = if let Some(next) = panes.get(at + 1) {
                    next.clone()
                } else if can_split(editor_pane.read(cx).bounds(), Side::Right, layout_gap(Theme::get(cx))) {
                    let pane = self.new_pane(window, cx);
                    self.center.split(&editor_pane, pane.clone(), Side::Right);
                    pane
                } else {
                    panes[at.saturating_sub(1)].clone()
                };
                let doc = editor.read(cx).doc.clone();
                let preview = cx.new(|cx| MarkdownPreview::new(doc, cx));
                self.active_pane = pane.clone();
                let ix = self.insert_tab(preview.into(), false, window, cx);
                (pane, ix)
            }
        };
        pane.update(cx, |p, cx| p.set_active(ix, cx));
        self.sync_previewed(cx);
        // The keyboard stays where the typing is.
        self.activate_editor(editor, window, cx);
    }

    /// A new preview tab: its code blocks' Run comes here.
    pub(super) fn add_preview(&mut self, preview: &Entity<MarkdownPreview>, window: &mut Window, cx: &mut Context<Self>) {
        let subscription = cx.subscribe_in(preview, window, |ws, preview, event: &PreviewEvent, window, cx| match event {
            PreviewEvent::Run(command) => ws.run_snippet(preview, command.clone(), window, cx),
        });
        // Dropped with the tab (see `remove_item`).
        self.tab_subscriptions.insert(preview.entity_id(), vec![subscription]);
    }

    /// The Markdown previews of a document, in pane order.
    pub(super) fn previews_of(&self, doc: &Entity<Document>, cx: &App) -> Vec<PaneItem> {
        self.items(cx).into_iter().filter(|t| t.preview().is_some_and(|p| p.read(cx).document() == doc)).collect()
    }

    /// Tells Markdown editors whether a preview of their document is open,
    /// which their preview toggle shows.
    pub(super) fn sync_previewed(&self, cx: &mut App) {
        let docs: Vec<Entity<Document>> = self.items(cx).iter().filter_map(|t| Some(t.preview()?.read(cx).document().clone())).collect();
        for editor in &self.editors {
            let previewed = docs.contains(&editor.read(cx).doc);
            editor.update(cx, |e, cx| e.set_previewed(previewed, cx));
        }
    }

    pub(super) fn toggle_sidebar(&mut self, _: &ToggleSidebar, window: &mut Window, cx: &mut Context<Self>) {
        // Like JetBrains tool windows: show Files, or hide if Files is showing.
        let shown = self.view_shown(SidebarMode::Files);
        self.set_view_shown(SidebarMode::Files, !shown);
        self.release_hidden_focus(window, cx);
        self.save_state(cx);
        cx.notify();
    }

    /// A sidebar view that's hidden now gives the keyboard to the editor. One
    /// that kept it (the Commit view's message box, the file tree a click on a
    /// file leaves it in) would leave key presses (⌘0 included) going nowhere.
    pub(super) fn release_hidden_focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        let hidden = |mode| !self.view_shown(mode);
        if (hidden(SidebarMode::Files) && self.tree.focus_handle(cx).contains_focused(window, cx))
            || (hidden(SidebarMode::Commit) && self.git_panel.focus_handle(cx).contains_focused(window, cx))
            || (hidden(SidebarMode::PullRequests) && self.pull_requests.focus_handle(cx).contains_focused(window, cx))
            || (hidden(SidebarMode::Database) && self.database.focus_handle(cx).contains_focused(window, cx))
            || (hidden(SidebarMode::Agents) && self.agents_view.focus_handle(cx).contains_focused(window, cx))
            || self.ext_views.iter().any(|(slot, v)| hidden(SidebarMode::Extension(*slot)) && v.focus_handle(cx).contains_focused(window, cx))
        {
            self.focus_active(window, cx);
        }
    }

    pub(super) fn show_commit(&mut self, _: &ShowCommit, window: &mut Window, cx: &mut Context<Self>) {
        self.set_view_shown(SidebarMode::Commit, true);
        self.refresh_commit_view(cx);
        // Without a repository the view has no message box: focusing it would
        // leave the keyboard with nothing on screen, and shortcuts dead.
        if self.has_repo(cx) {
            self.git_panel.update(cx, |p, cx| p.focus_message(window, cx));
        }
        self.save_state(cx);
        cx.notify();
    }

    pub(super) fn toggle_commit(&mut self, _: &ToggleCommit, window: &mut Window, cx: &mut Context<Self>) {
        if self.view_shown(SidebarMode::Commit) {
            self.set_view_shown(SidebarMode::Commit, false);
            self.focus_active(window, cx);
            self.save_state(cx);
            cx.notify();
        } else {
            self.show_commit(&ShowCommit, window, cx);
        }
    }
}
