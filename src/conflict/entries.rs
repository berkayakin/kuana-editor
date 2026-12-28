//! Lines whose order means nothing: imports, a manifest's dependencies,
//! ignore files. Two sides adding some at the same place conflict for Git,
//! but merge as a set: what either side added, without what either removed.
//!
//! Only where every line on every side is such an entry, in a file of the
//! kind; anything else (a comment, `#[cfg]`, an import over several lines, two
//! imports of one name) is left to the word merge or the user.

use std::collections::HashSet;

/// The kinds of files with such lines.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// Source code: its imports.
    Imports,
    /// `"key": value,`
    Json,
    /// `key = value`
    Assignments,
    /// The same, where a key can be quoted or dotted (`log.workspace = true`).
    Toml,
    /// A pattern a line.
    Ignore,
}

fn kind(path: &str) -> Option<Kind> {
    let name = path.rsplit(['/', '\\']).next()?;
    if name.starts_with('.') && name.ends_with("ignore") {
        return Some(Kind::Ignore);
    }
    if name == ".env" || name.starts_with(".env.") {
        return Some(Kind::Assignments);
    }
    match name.rsplit_once('.')?.1 {
        "json" | "jsonc" | "json5" => Some(Kind::Json),
        "toml" => Some(Kind::Toml),
        "properties" => Some(Kind::Assignments),
        "rs" | "js" | "jsx" | "mjs" | "cjs" | "ts" | "tsx" | "mts" | "cts" | "vue" | "svelte" | "py" | "pyi" | "java" | "kt" | "kts" | "scala" | "cs"
        | "swift" | "dart" | "php" | "c" | "h" | "cc" | "cpp" | "cxx" | "hpp" | "hh" | "m" | "mm" => Some(Kind::Imports),
        _ => None,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Entry {
    /// What it's an entry for: two with one key are versions of it.
    key: String,
    /// The line, without its line break (or a JSON entry's comma).
    line: String,
    /// The names it brings into the file.
    binds: Vec<String>,
    /// For `use a::{b, c};` and the like: what's before the names, the
    /// names, and what's after.
    names: Option<(String, Vec<String>, String)>,
}

/// The three versions' lines merged as a set, if they are one.
pub(super) fn merge(path: &str, base: &str, ours: &str, theirs: &str) -> Option<String> {
    let kind = kind(path)?;
    if ours.is_empty() || theirs.is_empty() {
        return None;
    }
    let breaks = if ours.contains("\r\n") { "\r\n" } else { "\n" };
    let ((b, _), (o, ours_comma), (t, theirs_comma)) = (entries(base, kind)?, entries(ours, kind)?, entries(theirs, kind)?);
    if ours_comma != theirs_comma {
        return None;
    }
    let find = |list: &[Entry], key: &str| list.iter().find(|e| e.key == key).cloned();
    // Each entry as one side left it, or as both did.
    let pick = |key: &str| -> Option<Option<Entry>> {
        let (b, o, t) = (find(&b, key), find(&o, key), find(&t, key));
        match (&o, &t) {
            _ if o == t || b == t => Some(o),
            _ if b == o => Some(t),
            (Some(o), Some(t)) => merge_names(b.as_ref(), o, t).map(Some),
            // Changed on one side, removed on the other.
            _ => None,
        }
    };
    let mut out: Vec<Entry> = Vec::new();
    for e in &o {
        out.extend(pick(&e.key)?);
    }
    for (i, e) in t.iter().enumerate().filter(|(_, e)| find(&o, &e.key).is_none()) {
        let Some(new) = pick(&e.key)? else { continue };
        // After the one it follows on its side, and what ours added there.
        let mut at = t[..i].iter().rev().find_map(|before| out.iter().position(|e| e.key == before.key)).map_or(0, |at| at + 1);
        while out.get(at).is_some_and(|e| find(&b, &e.key).is_none() && find(&t, &e.key).is_none()) {
            at += 1;
        }
        out.insert(at, new);
    }
    // `log = "1"` on one side and `log.workspace = true` on the other are one
    // thing, defined twice.
    let root = |e: &Entry| e.key.split('.').next().map(str::to_string);
    let only = |a: &[Entry], b: &[Entry]| -> HashSet<Option<String>> { out.iter().filter(|e| find(a, &e.key).is_some() && find(b, &e.key).is_none()).map(root).collect() };
    if kind == Kind::Toml && !only(&o, &t).is_disjoint(&only(&t, &o)) {
        return None;
    }
    // One name brought in by two entries: they don't go together.
    let mut names = HashSet::new();
    if out.is_empty() || !out.iter().flat_map(|e| &e.binds).all(|name| names.insert(name)) {
        return None;
    }
    let sorted = |list: &[Entry]| list.is_sorted_by(|a, b| a.key <= b.key);
    if kind != Kind::Ignore && sorted(&o) && sorted(&t) {
        out.sort_by(|a, b| a.key.cmp(&b.key));
    }
    // Python takes these only before every other import.
    out.sort_by_key(|e| !e.line.starts_with("from __future__ "));
    let last = out.len() - 1;
    let comma = |i: usize| if kind == Kind::Json && (i < last || ours_comma) { "," } else { "" };
    Some(out.iter().enumerate().map(|(i, e)| format!("{}{}{breaks}", e.line, comma(i))).collect())
}

/// The entries of `text`, one a line, and whether the last ends with a
/// comma; None if any line is something else, or two have one key.
fn entries(text: &str, kind: Kind) -> Option<(Vec<Entry>, bool)> {
    let lines: Vec<&str> = text.lines().collect();
    let mut out: Vec<Entry> = Vec::new();
    let mut last_comma = true;
    for (i, line) in lines.iter().enumerate() {
        let entry = match kind {
            Kind::Imports => import(line)?,
            Kind::Json => {
                let (line, comma) = line.trim_end().strip_suffix(',').map_or((line.trim_end(), false), |l| (l, true));
                if !comma && i + 1 < lines.len() {
                    return None;
                }
                last_comma = comma;
                let (key, value) = line.trim_start().strip_prefix('"')?.split_once("\":")?;
                // A comma after a comment would be part of it.
                if !balanced(value) || has_comment(value) {
                    return None;
                }
                plain(key, line)
            }
            Kind::Assignments | Kind::Toml => {
                let (key, value) = line.split_once('=')?;
                let key = key.trim();
                let named = !key.is_empty() && key.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | '"'));
                if !named || !balanced(value) {
                    return None;
                }
                plain(&if kind == Kind::Toml { key.replace('"', "") } else { key.to_string() }, line)
            }
            // `!pattern` takes back an earlier one, so there order counts.
            Kind::Ignore if line.starts_with('!') || line.starts_with('#') || line.trim().is_empty() => return None,
            Kind::Ignore => plain(line.trim(), line),
        };
        if out.iter().any(|e| e.key == entry.key) {
            return None;
        }
        out.push(entry);
    }
    Some((out, last_comma))
}

fn plain(key: &str, line: &str) -> Entry {
    Entry { key: key.to_string(), line: line.to_string(), binds: Vec::new(), names: None }
}

/// Whether a value ends on its line: its brackets and quotes close.
fn balanced(value: &str) -> bool {
    let (mut depth, mut quote) = (0i32, None);
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(_), '\\') => drop(chars.next()),
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, '{' | '[') => depth += 1,
            (None, '}' | ']') => depth -= 1,
            _ => {}
        }
        if depth < 0 {
            return false;
        }
    }
    depth == 0 && quote.is_none() && !value.trim().is_empty() && !value.contains("\"\"\"")
}

/// Whether a JSON value has a comment after or in it (`1 // why`).
fn has_comment(value: &str) -> bool {
    let (mut quoted, mut last) = (false, ' ');
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' if quoted => drop(chars.next()),
            '"' => quoted = !quoted,
            '/' | '*' if !quoted && last == '/' => return true,
            _ => {}
        }
        last = if quoted { ' ' } else { c };
    }
    false
}

/// A one-line import, or None. One that's only run for its effects
/// (`import "x.css"`) isn't one: there the order can matter.
fn import(line: &str) -> Option<Entry> {
    let whole = line.trim_end();
    let text = whole.trim_start();
    let body = text.trim_end_matches(';');
    let words = |s: &str| -> Vec<String> { s.split(|c: char| !c.is_alphanumeric() && c != '_' && c != '$').filter(|w| !w.is_empty()).map(str::to_string).collect() };
    let entry = |key: String, binds: Vec<String>, names| Some(Entry { key, line: whole.to_string(), binds, names });
    if text.starts_with("#include ") || text.starts_with("#import ") {
        return entry(whole.to_string(), Vec::new(), None);
    }
    // `from a import b, c`
    if let Some((module, names)) = body.strip_prefix("from ").and_then(|r| r.split_once(" import ")) {
        if names.contains(['(', '\\', '#', '*']) {
            return None;
        }
        let names: Vec<String> = names.split(',').map(|n| n.trim().to_string()).collect();
        let binds = names.iter().filter_map(|n| words(n).pop()).collect();
        let indent = &whole[..whole.len() - text.len()];
        let head = format!("{indent}from {module} import ");
        return entry(head.clone(), binds, Some((head, names, String::new())));
    }
    // Rust's visibility.
    let after_pub = match body.strip_prefix("pub") {
        Some(rest) => rest.strip_prefix('(').and_then(|r| r.split_once(')').map(|(_, r)| r)).unwrap_or(rest).strip_prefix(' ')?,
        None => body,
    };
    let rest = ["use ", "mod ", "extern crate "].iter().find_map(|k| after_pub.strip_prefix(k)).filter(|_| text.ends_with(';'));
    let rest = rest.or_else(|| ["import ", "using ", "export "].iter().find_map(|k| body.strip_prefix(k)))?;
    if rest.starts_with(['"', '\'']) || rest.contains("//") && !rest.contains("://") || rest.contains("/*") {
        return None;
    }
    // `import x from "y"`: the names are before `from`.
    let module_after = rest.rsplit_once(" from ").filter(|(_, m)| m.starts_with(['"', '\'']));
    if body.starts_with("export ") && module_after.is_none() {
        return None;
    }
    let named = module_after.map_or(rest, |(names, _)| names);
    match (named.find('{'), named.rfind('}')) {
        (None, None) => {
            // `const x = …`, `import a = b`: not a plain import.
            if named.contains(['=', '(', '{', '}']) {
                return None;
            }
            // JavaScript's `import a` before `from`; else the path's last word.
            let binds = if named.ends_with('*') { Vec::new() } else { words(named).pop().into_iter().collect() };
            entry(whole.to_string(), binds, None)
        }
        (Some(open), Some(close)) if open < close => {
            let inner = &named[open + 1..close];
            if inner.contains(['{', '}']) {
                // Nested lists: whole lines only, every word in them taken as a name.
                return entry(whole.to_string(), words(inner), None);
            }
            let at = whole.find('{')? + 1;
            let end = at + inner.len();
            let pad = if inner.starts_with(' ') { " " } else { "" };
            let names: Vec<String> = inner.split(',').map(|n| n.trim().to_string()).filter(|n| !n.is_empty()).collect();
            let before = words(&named[..open]);
            // A default import beside the list (`import a, { b }`).
            let mut binds: Vec<String> = if module_after.is_some() { before.into_iter().filter(|w| w != "type").collect() } else { Vec::new() };
            binds.extend(names.iter().filter_map(|n| words(n).pop()));
            let (head, tail) = (format!("{}{pad}", &whole[..at]), format!("{pad}{}", &whole[end..]));
            entry(format!("{head}{tail}"), binds, Some((head, names, tail)))
        }
        _ => None,
    }
}

/// Two versions of one import, with the names both leave.
fn merge_names(base: Option<&Entry>, ours: &Entry, theirs: &Entry) -> Option<Entry> {
    let ((head, o, tail), (_, t, _)) = (ours.names.as_ref()?, theirs.names.as_ref()?);
    let none = Vec::new();
    let b = base.and_then(|b| b.names.as_ref()).map_or(&none, |(_, b, _)| b);
    let mut names: Vec<String> = o.iter().filter(|n| t.contains(n) || !b.contains(n)).cloned().collect();
    names.extend(t.iter().filter(|n| !o.contains(n) && !b.contains(n)).cloned());
    if names.is_empty() {
        return None;
    }
    if o.is_sorted() && t.is_sorted() {
        names.sort();
    }
    let line = format!("{head}{}{tail}", names.join(", "));
    let binds = import(&line)?.binds;
    Some(Entry { key: ours.key.clone(), line, binds, names: Some((head.clone(), names, tail.clone())) })
}

#[cfg(test)]
mod tests {
    use super::merge;

    #[test]
    fn imports_merge_as_a_set() {
        // Both added one at the same place.
        assert_eq!(merge("a.rs", "", "mod instance;\n", "mod image_view;\n").as_deref(), Some("mod image_view;\nmod instance;\n"));
        // Each added a name to one import.
        assert_eq!(
            merge("a.ts", "import { a } from \"x\";\n", "import { a, b } from \"x\";\n", "import { a, c } from \"x\";\n").as_deref(),
            Some("import { a, b, c } from \"x\";\n")
        );
        assert_eq!(merge("a.py", "from x import a\n", "from x import a, b\n", "from x import a, c\nimport os\n").as_deref(), Some("from x import a, b, c\nimport os\n"));
        // One removed what the other kept beside its own.
        assert_eq!(merge("a.rs", "use a::b;\nuse c::d;\n", "use a::b;\n", "use a::b;\nuse c::d;\nuse e::f;\n").as_deref(), Some("use a::b;\nuse e::f;\n"));
        // Not sorted: theirs goes after the one it followed.
        assert_eq!(merge("a.c", "#include <z.h>\n#include <a.h>\n", "#include <z.h>\n#include <a.h>\n#include <b.h>\n", "#include <z.h>\n#include <y.h>\n#include <a.h>\n").as_deref(), Some("#include <z.h>\n#include <y.h>\n#include <a.h>\n#include <b.h>\n"));
    }

    #[test]
    fn python_future_imports_stay_first() {
        let future = "from __future__ import annotations\n";
        assert_eq!(merge("a.py", "", "from PIL import Image\n", future), Some(format!("{future}from PIL import Image\n")));
        assert_eq!(merge("a.py", "import re\n", "import sys\nimport re\n", &format!("{future}import re\n")), Some(format!("{future}import sys\nimport re\n")));
    }

    #[test]
    fn imports_that_clash_are_left() {
        // Two imports of one name.
        assert_eq!(merge("a.rs", "use a::b;\n", "use a::{b, c};\n", "use a::{b, d};\nuse e::b;\n"), None);
        assert_eq!(merge("a.rs", "use a::b;\n", "use a::{b, c};\n", "use x::b;\n"), None);
        // One removed what the other changed.
        assert_eq!(merge("a.rs", "use a::{b, c};\nuse q::r;\n", "use q::r;\n", "use a::{b, c, d};\nuse q::r;\n"), None);
        // Not (only) imports, or not where they are ones.
        assert_eq!(merge("a.rs", "", "#[cfg(x)]\nuse a::b;\n", "use c::d;\n"), None);
        assert_eq!(merge("a.rs", "", "let a = 1;\n", "use c::d;\n"), None);
        assert_eq!(merge("a.md", "", "use a::b;\n", "use c::d;\n"), None);
        assert_eq!(merge("a.ts", "", "import \"a.css\";\n", "import \"b.css\";\n"), None);
        assert_eq!(merge("a.ts", "", "export const a = 1;\n", "export const b = 2;\n"), None);
    }

    #[test]
    fn manifests_and_ignore_files_merge_as_a_set() {
        assert_eq!(merge("Cargo.toml", "", "serde = \"1\"\n", "log = { version = \"0.4\" }\n").as_deref(), Some("log = { version = \"0.4\" }\nserde = \"1\"\n"));
        // The last entry's comma: added by both sides after it.
        assert_eq!(
            merge("package.json", "    \"a\": \"1\"\n", "    \"a\": \"1\",\n    \"b\": \"2\"\n", "    \"a\": \"1\",\n    \"c\": \"3\"\n").as_deref(),
            Some("    \"a\": \"1\",\n    \"b\": \"2\",\n    \"c\": \"3\"\n")
        );
        // Two versions of one key, a value over several lines, a new table.
        assert_eq!(merge("Cargo.toml", "a = \"1\"\n", "a = \"2\"\n", "a = \"3\"\n"), None);
        assert_eq!(merge("package.json", "", "\"a\": {\n\"b\": 1\n},\n", "\"c\": 1,\n"), None);
        assert_eq!(merge("Cargo.toml", "", "[dev-dependencies]\na = \"2\"\n", "b = \"3\"\n"), None);
        assert_eq!(merge(".gitignore", "a\n", "a\nb\n", "a\nc\n").as_deref(), Some("a\nb\nc\n"));
        // One key in two spellings; two parts of one side's go together.
        assert_eq!(merge("Cargo.toml", "", "log = \"0.4\"\n", "log.workspace = true\n"), None);
        assert_eq!(merge("Cargo.toml", "", "log = \"0.4\"\n", "\"log\" = \"0.5\"\n"), None);
        assert_eq!(merge("Cargo.toml", "", "a.b = 1\na.c = 2\n", "d.b = 3\n").as_deref(), Some("a.b = 1\na.c = 2\nd.b = 3\n"));
        // A comma would go into the comment; a URL isn't one.
        assert_eq!(merge("tsconfig.json", "", "\"x\": 2 // note\n", "\"y\": 3\n"), None);
        assert_eq!(merge("a.json", "", "\"x\": \"http://x\"\n", "\"y\": 3\n").as_deref(), Some("\"x\": \"http://x\",\n\"y\": 3\n"));
        assert_eq!(merge(".gitignore", "a\n", "a\n!b\n", "a\nc\n"), None);
    }
}
