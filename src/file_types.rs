//! `file_types`: languages for files by name, extension or path, over the
//! suffixes languages claim themselves (as Zed's setting of that name).
//!
//! A pattern without `/` names a file: a glob (`Dockerfile*`) or a bare
//! extension or name (`html`, `Jenkinsfile`, matched like `path_suffixes`).
//! One with `/` is a glob over the path, in any folder unless it starts with
//! `/` (the project's folder in its settings, the root in the user's, of
//! the file's drive on Windows) or `**`. Matching ignores case, as file names do on macOS and Windows.
//!
//! The project settings files above a file win, the innermost first, then
//! the user's; within one, the longest matching pattern. The user's map is
//! kept here (`set_user`) since `Language::from_path` has no `App`.

use std::{
    collections::HashMap,
    path::{Component, Path, PathBuf},
    sync::{LazyLock, Mutex, RwLock},
};

use globset::{GlobBuilder, GlobMatcher};

use crate::syntax::Language;

/// Language name → patterns, as written in settings.
pub type FileTypes = HashMap<String, Vec<String>>;

static USER: LazyLock<RwLock<FileTypes>> = LazyLock::new(Default::default);
/// Compiled globs by pattern (`None`: not a valid glob).
static GLOBS: LazyLock<Mutex<HashMap<String, Option<GlobMatcher>>>> = LazyLock::new(Default::default);

/// The user's `file_types`, from `settings.json`.
pub fn set_user(file_types: &FileTypes) {
    *USER.write().unwrap_or_else(|e| e.into_inner()) = file_types.clone();
}

/// The language `file_types` gives the file at `path`, if any. Only real
/// files: a relative path is a stand-in (`code.rs` for a Markdown fence).
/// Project settings count from the folders read already (opening a file
/// reads its own, `Document::open`).
pub fn language_for(path: &Path) -> Option<Language> {
    if !path.is_absolute() {
        return None;
    }
    for (dir, settings) in crate::project_settings::known_file_type_layers(path).iter().rev() {
        if let Some(language) = best(&settings.file_types, path, Some(dir)) {
            return Some(language);
        }
    }
    best(&USER.read().unwrap_or_else(|e| e.into_inner()), path, None)
}

/// Whether a user `file_types` entry `kind` (an extension or name) would
/// decide `path`'s language: no project pattern matches it, and no longer
/// pattern of the user's does.
pub fn user_entry_decides(path: &Path, kind: &str) -> bool {
    let project = crate::project_settings::known_file_type_layers(path);
    if project.iter().any(|(dir, s)| s.file_types.values().flatten().any(|p| matches(p, path, Some(dir)))) {
        return false;
    }
    let user = USER.read().unwrap_or_else(|e| e.into_inner());
    !user.values().flatten().any(|p| p.len() > kind.len() && matches(p, path, None))
}

/// The language of the longest pattern in `file_types` that matches `path`,
/// among languages that exist (an extension's may come later).
fn best(file_types: &FileTypes, path: &Path, root: Option<&Path>) -> Option<Language> {
    let mut found: Option<(usize, &str)> = None;
    for (name, patterns) in file_types {
        for pattern in patterns.iter().filter(|p| matches(p, path, root)) {
            if found.is_none_or(|(len, _)| pattern.len() > len) && language_named(name).is_some() {
                found = Some((pattern.len(), name));
            }
        }
    }
    found.and_then(|(_, name)| language_named(name))
}

fn language_named(name: &str) -> Option<Language> {
    Language::all().into_iter().find(|l| l.name().eq_ignore_ascii_case(name))
}

fn is_glob(pattern: &str) -> bool {
    pattern.contains(['*', '?', '[', '{'])
}

fn matches(pattern: &str, path: &Path, root: Option<&Path>) -> bool {
    if !pattern.contains('/') {
        let Some(name) = path.file_name().map(|n| n.to_string_lossy().to_lowercase()) else { return false };
        return match is_glob(pattern) {
            true => glob_matches(pattern, &name),
            false => crate::languages::longest_suffix(&name, &[pattern.to_lowercase()]).is_some(),
        };
    }
    // Project patterns are relative to the project's folder; the user's
    // start at the root, without a drive (`C:`) or share.
    let path: PathBuf = match root {
        Some(root) => match path.strip_prefix(root) {
            Ok(relative) => relative.to_path_buf(),
            Err(_) => return false,
        },
        None => path.components().filter(|c| !matches!(c, Component::Prefix(_))).collect(),
    };
    let text = path.to_string_lossy().replace('\\', "/");
    if pattern.starts_with("**") {
        glob_matches(pattern, &text)
    } else if let Some(anchored) = pattern.strip_prefix('/') {
        match root {
            Some(_) => glob_matches(anchored, &text),
            None => glob_matches(pattern, &text),
        }
    } else {
        glob_matches(&format!("**/{pattern}"), &text)
    }
}

fn glob_matches(pattern: &str, text: &str) -> bool {
    let mut globs = GLOBS.lock().unwrap_or_else(|e| e.into_inner());
    let glob = globs.entry(pattern.to_string()).or_insert_with(|| compile(pattern).ok());
    glob.as_ref().is_some_and(|g| g.is_match(text))
}

fn compile(pattern: &str) -> Result<GlobMatcher, globset::Error> {
    Ok(GlobBuilder::new(pattern).case_insensitive(true).literal_separator(true).build()?.compile_matcher())
}

/// Language names no language has, as settings problems. Only once the
/// extensions' languages are known (not while settings load at startup):
/// one installed later clears its name's problem at the next reload.
pub fn unknown_languages(file_types: &FileTypes) -> Vec<String> {
    let mut problems: Vec<String> =
        file_types.keys().filter(|name| language_named(name).is_none()).map(|name| format!("file_types: no language is called \"{name}\"")).collect();
    problems.sort();
    problems
}

/// Patterns that aren't valid globs, as settings problems.
pub fn problems(file_types: &FileTypes) -> Vec<String> {
    let mut problems: Vec<String> = file_types
        .iter()
        .flat_map(|(name, patterns)| patterns.iter().map(move |p| (name, p)))
        .filter(|(_, p)| is_glob(p))
        .filter_map(|(name, p)| compile(p.trim_start_matches('/')).err().map(|e| format!("file_types: \"{name}\": {e}")))
        .collect();
    problems.sort();
    problems
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn types(entries: &[(&str, &[&str])]) -> FileTypes {
        entries.iter().map(|(name, patterns)| (name.to_string(), patterns.iter().map(|p| p.to_string()).collect())).collect()
    }

    fn root() -> PathBuf {
        std::env::temp_dir().join("kuana-file-types")
    }

    #[test]
    fn names_extensions_and_paths_match() {
        let root = root();
        let file = |rel: &str| root.join(rel);
        assert!(matches("html", &file("site/templates/a.HTML"), None));
        assert!(matches("blade.php", &file("a.blade.php"), None));
        assert!(!matches("html", &file("a.xhtml"), None));
        assert!(matches("Jenkinsfile", &file("ci/Jenkinsfile"), None));
        assert!(matches("Dockerfile*", &file("Dockerfile.dev"), None));
        assert!(!matches("*.json", &file("conf/a.jsonc"), None));
        // A path pattern matches in any folder, one level per `*`.
        assert!(matches("templates/*.html", &file("site/templates/a.html"), None));
        assert!(!matches("templates/*.html", &file("site/templates/partials/a.html"), None));
        assert!(matches("templates/**/*.html", &file("templates/partials/a.html"), None));
        assert!(matches("**/conf/*.cfg", &file("x/conf/a.cfg"), None));
        // In a project's settings, `/` is its folder.
        assert!(matches("/templates/*.html", &file("templates/a.html"), Some(&root)));
        assert!(!matches("/templates/*.html", &file("app/templates/a.html"), Some(&root)));
        assert!(matches("templates/*.html", &file("app/templates/a.html"), Some(&root)));
        // In the user's, the root (of the file's drive on Windows).
        let rooted = if cfg!(windows) { Path::new(r"C:\work\notes\a.txt") } else { Path::new("/work/notes/a.txt") };
        assert!(matches("/work/notes/*.txt", rooted, None));
        assert!(!matches("/notes/*.txt", rooted, None));
    }

    #[test]
    fn the_longest_pattern_of_a_known_language_wins() {
        let file = root().join("site/templates/page.html");
        let map = types(&[("Markdown", &["html"]), ("YAML", &["templates/*.html"]), ("No Such Language", &["site/templates/*.html"])]);
        assert_eq!(best(&map, &file, None), Some(Language::Yaml));
        assert_eq!(best(&map, &root().join("other.html"), None), Some(Language::Markdown));
        assert_eq!(best(&map, &root().join("other.txt"), None), None);
        assert_eq!(best(&types(&[("yaml", &["html"])]), &file, None), Some(Language::Yaml), "names ignore case");
    }

    #[test]
    fn user_file_types_go_over_the_languages_suffixes() {
        let file = root().join("notes/todo.txt");
        assert_eq!(Language::from_path(&file), Language::PlainText);
        set_user(&types(&[("Markdown", &["notes/*.txt"])]));
        assert_eq!(Language::from_path(&file), Language::Markdown);
        assert_eq!(Language::from_path(&root().join("todo.txt")), Language::PlainText);
        // A "txt" entry wouldn't decide where the longer pattern matches.
        assert!(!user_entry_decides(&file, "txt"));
        assert!(user_entry_decides(&root().join("todo.txt"), "txt"));
        // Stand-in paths (a Markdown fence's language) keep their suffix's.
        set_user(&types(&[("Markdown", &["kuanatest"])]));
        assert_eq!(Language::from_path(Path::new("code.kuanatest")), Language::PlainText);
        assert_eq!(Language::from_path(&root().join("code.kuanatest")), Language::Markdown);
        set_user(&FileTypes::new());
    }

    #[test]
    fn bad_globs_are_problems() {
        let map = types(&[("Markdown", &["*.{md", "notes/*.txt", "html"])]);
        let problems = problems(&map);
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].starts_with("file_types: \"Markdown\""));
    }

    #[test]
    fn unknown_language_names_are_problems() {
        let map = types(&[("markdown", &["notes/*.txt"]), ("Markdwon", &["*.mdx"])]);
        assert_eq!(unknown_languages(&map), ["file_types: no language is called \"Markdwon\""]);
    }
}
