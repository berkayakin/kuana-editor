//! Select Language (the status bar's language, Find Action): the active
//! file's language, which it keeps while it's open; the toast's Always puts
//! it in `file_types` for every file with the same extension or name.

use serde_json::Value;

use super::*;
use crate::picker::{Choice, Picker, PickerEvent, PickerMode};

impl Workspace {
    pub(super) fn select_language(&mut self, _: &SelectLanguage, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.active_editor(cx) else { return };
        self.close_modal(window, cx);
        let current = editor.read(cx).doc.read(cx).language;
        let choices = Language::all()
            .into_iter()
            .map(|l| Choice {
                id: l.name().to_string(),
                file: None,
                label: l.name().into(),
                detail: (l == current).then(|| "Current".into()),
                icon: None,
            })
            .collect();
        let picker = cx.new(|cx| {
            let mut picker = Picker::new(PickerMode::Choices, None, Arc::new(Vec::new()), Vec::new(), Arc::new(Vec::new()), window, cx);
            picker.set_choices("Select Language".into(), "Language", choices, cx);
            picker.set_title_icon(Icon::Braces, cx);
            picker
        });
        let subscription = cx.subscribe_in(&picker, window, move |ws, _, event: &PickerEvent, window, cx| match event {
            PickerEvent::Chosen(name) => {
                ws.close_modal(window, cx);
                if let Some(language) = Language::all().into_iter().find(|l| l.name() == name) {
                    ws.set_file_language(&editor, language, cx);
                }
            }
            PickerEvent::Dismissed => ws.close_modal(window, cx),
            _ => {}
        });
        self.modals.open(Modal::Picker(picker), subscription);
        cx.notify();
    }

    fn set_file_language(&mut self, editor: &Entity<Editor>, language: Language, cx: &mut Context<Self>) {
        let before = editor.read(cx).doc.read(cx).language;
        editor.update(cx, |e, cx| e.choose_language(language, cx));
        if editor.read(cx).doc.read(cx).language != before {
            self.servers_follow_language(editor, cx);
        }
        // Offer Always only when files like it would open as something else.
        let Some(path) = editor.read(cx).doc.read(cx).path.clone() else { return };
        let Some((kind, label)) = file_kind(&path).filter(|_| Language::from_path(&path) != language) else { return };
        let detail = format!("Always to use it for every {label} file, in settings.json's file_types.");
        self.always_language = Some((language, kind));
        self.toast_with_button(ToastKind::Info, format!("{} for this file", language.name()), Some(detail), Some(ToastButton::AlwaysUseLanguage), cx);
    }

    /// The file's language changed: the servers of the old one let it go,
    /// the new one's start.
    pub(super) fn servers_follow_language(&mut self, editor: &Entity<Editor>, cx: &mut Context<Self>) {
        let Some(path) = editor.read(cx).doc.read(cx).path.clone() else { return };
        self.lsp.update(cx, |s, cx| {
            s.did_close(&path);
            s.register(editor, cx);
        });
    }

    /// Writes the picked language into `file_types` for its kind of file,
    /// taking that pattern from any other language listing it.
    pub(super) fn always_use_language(&mut self, cx: &mut Context<Self>) {
        let Some((language, kind)) = self.always_language.take() else { return };
        let result = Settings::update("file_types", |map| {
            let mut map = map.and_then(|v| v.as_object().cloned()).unwrap_or_default();
            for patterns in map.values_mut().filter_map(Value::as_array_mut) {
                patterns.retain(|p| !p.as_str().is_some_and(|p| p.eq_ignore_ascii_case(&kind)));
            }
            map.retain(|_, patterns| patterns.as_array().is_none_or(|p| !p.is_empty()));
            let entry = map.entry(language.name().to_string()).or_insert_with(|| Value::Array(Vec::new()));
            match entry.as_array_mut() {
                Some(patterns) => patterns.push(Value::String(kind)),
                None => *entry = Value::Array(vec![Value::String(kind)]),
            }
            Some(Value::Object(map))
        });
        let mut problems = match result {
            Ok(()) => Vec::new(),
            Err(err) => vec![format!("settings.json: {err}")],
        };
        problems.extend(settings::reload_now(cx));
        self.report_config_problems(problems, cx);
    }
}

/// The `file_types` pattern for files like `path`, and how to name them:
/// its last extension, or its name when it has none (`Dockerfile`, `.env`).
fn file_kind(path: &Path) -> Option<(String, String)> {
    match path.extension() {
        Some(ext) => {
            let ext = ext.to_string_lossy().into_owned();
            Some((ext.clone(), format!(".{ext}")))
        }
        None => path.file_name().map(|n| (n.to_string_lossy().into_owned(), n.to_string_lossy().into_owned())),
    }
}

#[cfg(test)]
mod tests {
    use super::super::harness::{self, TempProject, settle};
    use super::*;

    /// An open file follows `file_types` as it changes, until a language is
    /// picked for it.
    #[gpui::test]
    fn open_files_follow_file_types_until_a_language_is_picked(cx: &mut gpui::TestAppContext) {
        let project = TempProject::new(&[("notes/a.txt", "# a\n"), (crate::project_settings::FILE, "{}")]);
        harness::init(cx);
        let ws = harness::workspace(cx);
        ws.open_project(cx, &project.dir);
        ws.open(cx, &project.path("notes/a.txt"));
        let language = |cx: &mut gpui::TestAppContext| ws.read(cx, |ws, cx| ws.active_editor(cx).unwrap().read(cx).doc.read(cx).language);
        assert_eq!(language(cx), Language::PlainText);

        let settings_changed = |text: &str, cx: &mut gpui::TestAppContext| {
            project.write(crate::project_settings::FILE, text);
            ws.update(cx, |ws, _, cx| ws.check_config(cx));
            settle(cx);
        };
        settings_changed(r#"{ "file_types": { "Markdown": ["notes/*.txt"] } }"#, cx);
        assert_eq!(language(cx), Language::Markdown);

        let editor = ws.active_editor(cx);
        ws.update(cx, |ws, _, cx| ws.set_file_language(&editor, Language::Yaml, cx));
        assert_eq!(language(cx), Language::Yaml);
        assert!(ws.toasts(cx).iter().any(|t| t == "YAML for this file"));
        settings_changed(r#"{ "file_types": { "TOML": ["notes/*.txt", "a.txt"] } }"#, cx);
        assert_eq!(language(cx), Language::Yaml, "a picked language stays");
    }

    #[test]
    fn files_are_kinds_by_extension_or_name() {
        let kind = |path: &str| file_kind(Path::new(path)).unwrap();
        assert_eq!(kind("/p/templates/page.html"), ("html".into(), ".html".into()));
        assert_eq!(kind("/p/Dockerfile"), ("Dockerfile".into(), "Dockerfile".into()));
        assert_eq!(kind("/p/.env"), (".env".into(), ".env".into()));
    }
}
