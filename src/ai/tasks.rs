//! One-shot model requests the editor makes (no agent, no tools): their
//! prompts and how their replies are cleaned up. Pure, so tested here; the
//! workspace sends them and shows the results.
//!
//! - Inline Assist: a selection rewritten (or code written at the caret) as
//!   the user asks, the reply being the new code alone.
//! - Commit messages: from the staged (or all) changes and the repository's
//!   recent subjects, so the style matches.

use std::ops::Range;

use super::message::{Effort, Request};

/// The most of a file Inline Assist sends; past it, lines around the
/// selection.
const FILE_BYTES: usize = 120_000;
/// The most of a diff a commit message request sends.
const DIFF_BYTES: usize = 60_000;

/// Inline Assist's request: `text` is the whole file, `range` the selection
/// (empty: write at the caret), `language` its name.
/// `context`: more the model should know (a SQL file's database), if any.
pub fn inline_assist(path: &str, language: &str, text: &str, range: Range<usize>, instruction: &str, context: Option<&str>) -> Request {
    let range = clamp(text, range);
    let (before, selected, after) = (&text[..range.start], &text[range.clone()], &text[range.end..]);
    let (before, after) = around(before, after, FILE_BYTES.saturating_sub(selected.len()));
    let inserting = range.is_empty();
    let marked = if inserting { format!("{before}<caret/>{after}") } else { format!("{before}<selection>{selected}</selection>{after}") };
    let task = if inserting {
        "Write the code to insert at <caret/>, as the instruction asks."
    } else {
        "Rewrite the code inside <selection>, as the instruction asks."
    };
    let system = format!(
        "You are an expert programmer working in Kuana, a code editor. {task}\n\n\
         Reply with only the code that goes {place}: no explanation, no Markdown code fences, no \
         <selection> or <caret/> tags. Match the file's language, style and indentation; the first line \
         continues where {place_short} starts, so don't indent it again. Keep everything the instruction \
         doesn't ask to change.",
        place = if inserting { "at the caret" } else { "in place of the selection" },
        place_short = if inserting { "the caret" } else { "the selection" },
    );
    let system = match context {
        Some(_) => format!("{system}\n\nThe <database> block is the database this SQL runs on: its kind and the tables, views and columns known so far. Write SQL in its dialect, for its tables."),
        None => system,
    };
    let context = context.map(|c| format!("{c}\n\n")).unwrap_or_default();
    let user = format!("{context}<file path=\"{path}\" language=\"{language}\">\n{marked}\n</file>\n\n<instruction>\n{}\n</instruction>", instruction.trim());
    Request::simple("", system, user)
}

/// The sides of a merge conflict, and the lines around it.
pub struct ConflictSides<'a> {
    pub ours: &'a str,
    pub ours_label: &'a str,
    pub base: Option<&'a str>,
    pub theirs: &'a str,
    pub theirs_label: &'a str,
    pub before: &'a str,
    pub after: &'a str,
}

/// A request to resolve one merge conflict: the reply is the lines that
/// replace the whole block.
pub fn resolve_conflict(path: &str, language: &str, sides: &ConflictSides) -> Request {
    let system = "You resolve Git merge conflicts in Kuana, a code editor. Reply with only the lines that replace \
                  the whole conflict block, its markers gone: no explanation, no Markdown fences. Keep what both \
                  sides meant to do: combine their changes when they're compatible; when they truly contradict, \
                  prefer the version that keeps the code correct and consistent with the lines around it. Keep the \
                  file's indentation and style. Never leave conflict markers.";
    let base = sides.base.map(|b| format!("<base>\n{b}</base>\n")).unwrap_or_default();
    let user = format!(
        "<file path=\"{path}\" language=\"{language}\">\n<before>\n{}</before>\n<ours label=\"{}\">\n{}</ours>\n{base}<theirs label=\"{}\">\n{}</theirs>\n<after>\n{}</after>\n</file>",
        sides.before, sides.ours_label, sides.ours, sides.theirs_label, sides.theirs, sides.after
    );
    let mut request = Request::simple("", system, user);
    request.max_tokens = 16_000;
    request
}

/// A conflict's resolution from a reply: lines, each with its line break
/// (none when the resolution is to drop the block). None when it still has
/// conflict markers.
pub fn conflict_resolution(reply: &str) -> Option<String> {
    let text = strip_fences(reply);
    let text = text.trim_matches(['\n', '\r']);
    if text.lines().any(|l| ["<<<<<<<", "=======", ">>>>>>>", "|||||||"].iter().any(|m| l.starts_with(m))) {
        return None;
    }
    Some(if text.trim().is_empty() { String::new() } else { format!("{text}\n") })
}

/// The code in Inline Assist's reply, fitted to what it replaces: fences and
/// echoed tags removed, and a final line break where the selection had one.
pub fn assist_code(reply: &str, replaced: &str) -> String {
    let mut code = strip_fences(reply);
    for tag in ["<selection>", "</selection>", "<caret/>"] {
        code = code.replace(tag, "");
    }
    let code = code.trim_start_matches(['\n', '\r']);
    let mut code = code.trim_end().to_string();
    // A selection of whole lines keeps its last line break; one inside a
    // line gets none.
    if replaced.ends_with('\n') && !code.is_empty() {
        code.push('\n');
    }
    code
}

/// A partial reply while it streams: what [`assist_code`] would give so far,
/// without the final fitting (the code is still growing).
pub fn assist_code_so_far(reply: &str) -> String {
    let mut code = strip_fences(reply);
    for tag in ["<selection>", "</selection>", "<caret/>"] {
        code = code.replace(tag, "");
    }
    code.trim_start_matches(['\n', '\r']).to_string()
}

/// The most of the text before the caret a completion request sends, and
/// of the text after it.
const COMPLETION_BEFORE: usize = 8_000;
const COMPLETION_AFTER: usize = 2_000;

/// Where a completion goes: the code before and after the caret.
pub struct CompletionContext<'a> {
    pub path: &'a str,
    pub language: &'a str,
    pub before: &'a str,
    pub after: &'a str,
}

impl<'a> CompletionContext<'a> {
    /// What a request sends of `before` and `after`.
    pub fn sent(&self) -> (&'a str, &'a str) {
        let mut start = self.before.len().saturating_sub(COMPLETION_BEFORE);
        while !self.before.is_char_boundary(start) {
            start += 1;
        }
        let mut end = self.after.len().min(COMPLETION_AFTER);
        while !self.after.is_char_boundary(end) {
            end -= 1;
        }
        (&self.before[start..], &self.after[..end])
    }

    /// The rest of the caret's line.
    pub fn rest(&self) -> &'a str {
        self.after.split('\n').next().unwrap_or_default()
    }
}

/// Tab completion's request to a chat model (`fim` asks the ones that fill in
/// the middle); the reply is the text to insert at the caret.
pub fn completion(context: &CompletionContext) -> Request {
    let CompletionContext { path, language, .. } = context;
    let (before, after) = context.sent();
    let system = "You are a code completion engine in Kuana, a code editor. Reply with only the text to insert at \
                  <cursor/>: the most likely continuation of what's being written there, usually the rest of the \
                  line or the next few lines (at most 15), in the file's language, style and indentation. Never \
                  repeat text that's already before or after the cursor. No explanation, no Markdown fences. If \
                  nothing sensible fits, reply with nothing.";
    let user = format!("<file path=\"{path}\" language=\"{language}\">\n{before}<cursor/>{after}\n</file>");
    let mut request = Request::simple("", system, user);
    request.max_tokens = 400;
    request.effort = Some(Effort::Low);
    request
}

/// The ghost text in a chat model's completion reply: fences and an echoed
/// cursor tag removed, then fitted (`fit_completion`).
pub fn completion_text(reply: &str, rest: &str) -> Option<String> {
    fit_completion(&strip_fences(reply).replace("<cursor/>", ""), rest)
}

/// Fits a completion to a caret with `rest` after it on its line: text it
/// repeats of the rest of the line dropped from its end; several lines only
/// where the line has nothing after the caret (the first line otherwise).
/// None when nothing's left.
pub fn fit_completion(text: &str, rest: &str) -> Option<String> {
    let text = text.replace("\r\n", "\n");
    let text = text.trim_end();
    let rest = rest.trim_end();
    let text = match text.strip_suffix(rest) {
        Some(head) if !rest.is_empty() => head,
        _ => text,
    };
    let text = if rest.trim().is_empty() { text } else { text.split('\n').next().unwrap_or_default() };
    (!text.trim().is_empty()).then(|| text.to_string())
}

/// A commit message request: `diff` is what's committed (staged, else all
/// changes), `recent` the repository's last subjects, newest first, `notes`
/// what the user had typed in the message box (a hint, maybe empty).
pub fn commit_message(diff: &str, recent: &[String], branch: Option<&str>, notes: &str) -> Request {
    let diff = cut(diff, DIFF_BYTES);
    let style = if recent.is_empty() {
        "The repository has no commits yet.".to_string()
    } else {
        format!("Recent subjects in this repository, newest first:\n{}", recent.iter().take(15).map(|s| format!("- {s}")).collect::<Vec<_>>().join("\n"))
    };
    let system = "You write Git commit messages. Reply with the message only: a subject line of at most 72 \
                  characters, then, if the change needs explaining, a blank line and a short body wrapped at 72 \
                  characters saying what changed and why. Follow the style of the repository's recent subjects \
                  (their tense, capitalization, prefixes such as `feat:` or a component name, and whether they end \
                  with a period). No Markdown fences, no quotes around it, no sign-offs or trailers.";
    let branch = branch.map(|b| format!("Branch: {b}\n\n")).unwrap_or_default();
    let notes = match notes.trim() {
        "" => String::new(),
        notes => format!("\n\nThe user's notes on this change (build the message around them):\n{notes}"),
    };
    let mut request = Request::simple("", system, format!("{branch}{style}\n\n<diff>\n{diff}\n</diff>{notes}"));
    request.max_tokens = 1024;
    request.effort = Some(Effort::Low);
    request
}

/// The commit message in a reply: fences, quotes and surrounding blank lines
/// removed, the subject's trailing whitespace too.
pub fn commit_text(reply: &str) -> String {
    let text = strip_fences(reply);
    let text = text.trim();
    let text = text.strip_prefix('"').and_then(|t| t.strip_suffix('"')).unwrap_or(text);
    text.lines().map(str::trim_end).collect::<Vec<_>>().join("\n").trim().to_string()
}

/// A reply without the Markdown fence around it (the first and last fence
/// lines, when the reply is one fenced block, maybe after a line of prose).
fn strip_fences(reply: &str) -> String {
    let trimmed = reply.trim_matches(['\n', '\r']);
    let lines: Vec<&str> = trimmed.lines().collect();
    let Some(open) = lines.iter().position(|l| l.trim_start().starts_with("```")) else { return trimmed.to_string() };
    // Only prose before the fence: at most one line, as "Here's the code:".
    if open > 1 {
        return trimmed.to_string();
    }
    let rest = &lines[open + 1..];
    let close = rest.iter().rposition(|l| l.trim() == "```").unwrap_or(rest.len());
    let mut code = rest[..close].join("\n");
    if close < rest.len() || trimmed.ends_with('\n') {
        code.push('\n');
    }
    code
}

fn clamp(text: &str, range: Range<usize>) -> Range<usize> {
    let mut start = range.start.min(text.len());
    let mut end = range.end.clamp(start, text.len());
    while !text.is_char_boundary(start) {
        start -= 1;
    }
    while !text.is_char_boundary(end) {
        end += 1;
    }
    start..end
}

/// The ends of `before` and the start of `after`, at most `budget` bytes
/// together, cut at line starts, half each way (more where one side is short).
fn around<'a>(before: &'a str, after: &'a str, budget: usize) -> (&'a str, &'a str) {
    if before.len() + after.len() <= budget {
        return (before, after);
    }
    let half = budget / 2;
    let (b, a) = if before.len() < half {
        (before.len(), budget - before.len())
    } else if after.len() < half {
        (budget - after.len(), after.len())
    } else {
        (half, budget - half)
    };
    let mut from = before.len() - b.min(before.len());
    while !before.is_char_boundary(from) {
        from += 1;
    }
    let from = before[from..].find('\n').map_or(from, |n| from + n + 1).min(before.len());
    let mut to = a.min(after.len());
    while !after.is_char_boundary(to) {
        to -= 1;
    }
    let to = after[..to].rfind('\n').map_or(to, |n| n + 1);
    (&before[from..], &after[..to])
}

/// At most `max` bytes of `text`, cut at a line, with a note when cut.
fn cut(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let end = text[..end].rfind('\n').map_or(end, |n| n + 1);
    format!("{}\n[… {} more bytes of the diff left out]", &text[..end], text.len() - end)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inline_assist_marks_the_selection_or_caret() {
        let text = "fn a() {\n    1\n}\n";
        let request = inline_assist("src/a.rs", "Rust", text, 13..15, "make it two", None);
        let user = request.messages[0].text();
        assert!(user.contains("fn a() {\n    <selection>1\n</selection>}"), "{user}");
        assert!(user.contains("<instruction>\nmake it two\n</instruction>"));
        assert!(request.system.contains("in place of the selection"));
        let request = inline_assist("src/a.rs", "Rust", text, 9..9, "add a line", Some("<database kind=\"PostgreSQL\">\nusers(id int)\n</database>"));
        assert!(request.messages[0].text().contains("fn a() {\n<caret/>    1"));
        assert!(request.messages[0].text().starts_with("<database kind=\"PostgreSQL\">\nusers(id int)\n</database>\n\n<file"));
        assert!(request.system.contains("at the caret"));
    }

    #[test]
    fn big_files_send_lines_around_the_selection() {
        let line = "let x = 1;\n";
        let text = line.repeat(30_000);
        let start = line.len() * 15_000;
        let request = inline_assist("a.rs", "Rust", &text, start..start + line.len(), "x", None);
        let user = request.messages[0].text();
        assert!(user.len() < FILE_BYTES + 500, "{}", user.len());
        assert!(user.contains("<selection>let x = 1;\n</selection>"));
        // Cut at line starts.
        assert!(user.contains("language=\"Rust\">\nlet x = 1;\n"));
        assert!(user.ends_with("let x = 1;\n\n</file>\n\n<instruction>\nx\n</instruction>"));
    }

    #[test]
    fn assist_replies_lose_fences_and_fit_the_selection() {
        assert_eq!(assist_code("```rust\n    2\n```\n", "    1\n"), "    2\n");
        assert_eq!(assist_code("Here's the code:\n```\nfoo()\n```", "bar()"), "foo()");
        assert_eq!(assist_code("<selection>x + 1</selection>", "x"), "x + 1");
        assert_eq!(assist_code("a\nb", "old\n"), "a\nb\n");
        // Prose with a fence deep inside stays as written.
        assert_eq!(assist_code("one\ntwo\n```\nthree\n```", ""), "one\ntwo\n```\nthree\n```");
        assert_eq!(assist_code_so_far("```py\nprint(1"), "print(1");
    }

    #[test]
    fn commit_messages_follow_the_repository() {
        let request = commit_message("diff --git a/x b/x\n+y\n", &["Add x".into(), "Fix y".into()], Some("main"), "");
        let user = request.messages[0].text();
        assert!(user.starts_with("Branch: main\n\nRecent subjects in this repository, newest first:\n- Add x\n- Fix y"));
        assert!(user.contains("<diff>\ndiff --git a/x b/x\n+y\n\n</diff>"));
        assert_eq!(request.effort, Some(Effort::Low));
        let long = "+line\n".repeat(20_000);
        let user = commit_message(&long, &[], None, "  ").messages[0].text();
        assert!(user.contains("more bytes of the diff left out") && user.len() < DIFF_BYTES + 400);
        assert!(user.starts_with("The repository has no commits yet."));
        assert!(!user.contains("notes"));
        let user = commit_message("+y", &[], None, "fix login").messages[0].text();
        assert!(user.ends_with("The user's notes on this change (build the message around them):\nfix login"));
    }

    #[test]
    fn conflicts_go_with_their_sides_and_come_back_as_lines() {
        let sides = ConflictSides { ours: "a = 1\n", ours_label: "HEAD", base: Some("a = 0\n"), theirs: "a = 2\n", theirs_label: "feature", before: "x\n", after: "y\n" };
        let user = resolve_conflict("f.py", "Python", &sides).messages[0].text();
        assert!(user.contains("<ours label=\"HEAD\">\na = 1\n</ours>\n<base>\na = 0\n</base>\n<theirs label=\"feature\">\na = 2\n</theirs>"), "{user}");
        assert_eq!(conflict_resolution("```python\na = 3\n```").as_deref(), Some("a = 3\n"));
        assert_eq!(conflict_resolution("\n").as_deref(), Some(""));
        assert_eq!(conflict_resolution("<<<<<<< HEAD\na\n=======\nb\n>>>>>>> x"), None);
    }

    #[test]
    fn completions_take_the_text_around_the_caret() {
        let request = completion(&CompletionContext { path: "a.rs", language: "Rust", before: "fn main() {\n    let x = ", after: ";\n}\n" });
        let user = request.messages[0].text();
        assert!(user.contains("fn main() {\n    let x = <cursor/>;\n}\n"), "{user}");
        assert_eq!(request.effort, Some(Effort::Low));
        let long = "é".repeat(10_000);
        let user = completion(&CompletionContext { path: "a.txt", language: "Text", before: &long, after: &long }).messages[0].text();
        assert!(user.len() < COMPLETION_BEFORE + COMPLETION_AFTER + 200);
    }

    #[test]
    fn completion_replies_fit_the_line() {
        assert_eq!(completion_text("```rust\n42\n```", ";").as_deref(), Some("42"));
        // The rest of the line, written again, isn't inserted twice.
        assert_eq!(completion_text("compute(a, b);", ";").as_deref(), Some("compute(a, b)"));
        // Several lines only at the line's end.
        assert_eq!(completion_text("a\nb", "").as_deref(), Some("a\nb"));
        assert_eq!(completion_text("a\nb", ")").as_deref(), Some("a"));
        assert_eq!(completion_text("  \n", ""), None);
    }

    #[test]
    fn commit_text_is_the_message_alone() {
        assert_eq!(commit_text("```\nAdd the parser\n\nIt reads TOML.  \n```"), "Add the parser\n\nIt reads TOML.");
        assert_eq!(commit_text("\"Fix the build\"\n"), "Fix the build");
    }
}
