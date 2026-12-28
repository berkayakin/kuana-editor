//! Merge conflict regions marked by `<<<<<<<`, `|||||||` (diff3 base),
//! `=======` and `>>>>>>>` lines, and how to resolve them.
//!
//! Git merges by lines, so changes to the same or neighboring lines conflict
//! even when they don't touch the same words. With the base in the markers
//! (Kuana runs merges with `zdiff3`), `merge3` merges such a conflict word by
//! word, as JetBrains' "Resolve simple conflicts" does: it combines the two
//! sides when their changes neither overlap nor touch, or are the same (or
//! one of them only changes spaces). Lines whose order means nothing
//! (imports, a manifest's dependencies, ignore files) merge as a set
//! (`conflict/entries.rs`), so both sides adding some isn't a conflict.
//!
//! Markers made elsewhere (a pull in a terminal) have no base, and even
//! `zdiff3` leaves out lines both sides added alike. Given the file's three
//! whole versions (`Sides`, from the index's conflict stages), `parse_with`
//! finds each conflict in them (`chunks`) and fills in both.

mod entries;

use std::collections::HashMap;
use std::ops::Range;
use std::time::Duration;

/// The three versions of a conflicted file: what both sides started from
/// (empty when both added the file), and each side's, as Git names them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sides {
    pub base: String,
    pub ours: String,
    pub theirs: String,
}

impl Sides {
    /// As an editor holds its text: LF line ends.
    pub fn to_lf(self) -> Sides {
        Sides { base: lf(&self.base), ours: lf(&self.ours), theirs: lf(&self.theirs) }
    }
}

/// One conflict. Rows are buffer lines; the content ranges exclude markers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conflict {
    /// The `<<<<<<<` row.
    pub start: usize,
    /// The `>>>>>>>` row.
    pub end: usize,
    pub ours: Range<usize>,
    pub base: Option<Range<usize>>,
    pub theirs: Range<usize>,
    /// What follows the markers, e.g. "HEAD" and "feature".
    pub ours_label: String,
    pub theirs_label: String,
    /// Both sides' changes combined, when they combine cleanly (`merge`).
    pub merged: Option<String>,
    /// Both sides only added lines here: keeping both is the likely answer.
    pub both_added: bool,
    /// What goes between the sides when both are kept: the lines both added
    /// alike around these (a closing brace, `#[test]`), which Git leaves
    /// outside the conflict, once.
    pub between: String,
}

impl Conflict {
    pub fn rows(&self) -> Range<usize> {
        self.start..self.end + 1
    }

    /// The ways to resolve it, the likely one first: the combination where
    /// there is one, both where both sides only added.
    pub fn resolutions(&self) -> Vec<Resolution> {
        let mut out = vec![Resolution::Current, Resolution::Incoming, Resolution::Both];
        if self.both_added {
            out.rotate_right(1);
        }
        if self.merged.is_some() {
            out.insert(0, Resolution::Combination);
        }
        out
    }
}

/// The lines `rows` of `text` (split as [`parse`] does), each with its line
/// break.
pub fn section(text: &str, rows: Range<usize>) -> String {
    text.split('\n').skip(rows.start).take(rows.len()).flat_map(|l| [l, "\n"]).collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resolution {
    /// Keep the current branch's side (ours).
    Current,
    /// Keep the merged-in side (theirs).
    Incoming,
    /// Keep both, current first.
    Both,
    /// Both sides' changes merged word by word (`Conflict::merged`).
    Combination,
}

impl Resolution {
    pub fn label(self) -> &'static str {
        match self {
            Resolution::Current => "Accept Current",
            Resolution::Incoming => "Accept Incoming",
            Resolution::Both => "Accept Both",
            Resolution::Combination => "Accept Combination",
        }
    }

    /// The rows that replace the whole conflict (`Combination` replaces it
    /// with `Conflict::merged` instead).
    pub fn kept(self, c: &Conflict) -> Vec<Range<usize>> {
        match self {
            Resolution::Current => vec![c.ours.clone()],
            Resolution::Incoming => vec![c.theirs.clone()],
            Resolution::Both => vec![c.ours.clone(), c.theirs.clone()],
            Resolution::Combination => Vec::new(),
        }
    }
}

fn marker(line: &str, mark: char) -> Option<&str> {
    let line = line.trim_end_matches(['\n', '\r']);
    let rest = line.strip_prefix(&*mark.to_string().repeat(7))?;
    // Exactly seven: `========` is a Markdown underline, not a marker.
    if rest.starts_with(mark) {
        return None;
    }
    match rest.strip_prefix(' ') {
        Some(label) => Some(label.trim()),
        None if rest.is_empty() => Some(""),
        None => None,
    }
}

/// The conflicts in `text` (rows are `\n`-separated lines).
pub fn parse(text: &str) -> Vec<Conflict> {
    parse_with(text, "", None)
}

/// The conflicts in the file `path`'s text, whose versions are `sides`
/// where they're known: they give the base to conflicts marked without one.
pub fn parse_with(text: &str, path: &str, sides: Option<&Sides>) -> Vec<Conflict> {
    if !text.contains("<<<<<<<") {
        return Vec::new();
    }
    let lines: Vec<&str> = text.split('\n').collect();
    // Rows inside a conflict, each with its line break.
    let rows = |r: &Range<usize>| -> String { lines[r.clone()].iter().flat_map(|l| [*l, "\n"]).collect() };
    let mut out = Vec::new();
    let mut open: Option<(usize, String, Option<usize>, Option<usize>)> = None; // start, label, base row, ======= row
    for (row, &line) in lines.iter().enumerate() {
        if let Some(label) = marker(line, '<') {
            open = Some((row, label.to_string(), None, None));
        } else if let Some((_, _, base, sep @ None)) = open.as_mut() {
            if marker(line, '|').is_some() && base.is_none() {
                *base = Some(row);
            } else if marker(line, '=').is_some_and(str::is_empty) {
                *sep = Some(row);
            }
        } else if let Some(label) = marker(line, '>')
            && let Some((start, ours_label, base, Some(sep))) = open.take()
        {
            let (ours, base, theirs) = (start + 1..base.unwrap_or(sep), base.map(|b| b + 1..sep), sep + 1..row);
            let theirs_label = label.to_string();
            out.push(Conflict { start, end: row, ours, base, theirs, ours_label, theirs_label, merged: None, both_added: false, between: String::new() });
        }
    }
    // What the versions know about each, then the rest from their own markers.
    let mut matched = vec![false; out.len()];
    let chunks = sides.filter(|_| !out.is_empty()).map(chunks).unwrap_or_default();
    let mut next = 0;
    for chunk in &chunks {
        // Chunks and conflicts are both in the file's order; a chunk without
        // its conflict was resolved already.
        let Some((at, (len, whole))) = (next..out.len()).find_map(|at| chunk.run_at(&out[at..], &rows).map(|run| (at, run))) else { continue };
        next = at + len;
        matched[at..next].fill(true);
        let run = &mut out[at..next];
        if let [c] = run {
            c.merged = chunk.merge(path);
            if whole {
                c.merged = c.merged.take().map(|m| format!("{}{m}{}", chunk.lead, whole_lines(chunk.tail)));
            }
            c.both_added = chunk.base.is_empty() && !c.ours.is_empty() && !c.theirs.is_empty();
            // Each side has them between the markers already when they're whole.
            if c.both_added && !whole {
                c.between = format!("{}{}", chunk.tail, chunk.lead);
            }
            continue;
        }
        // Split over the lines the sides share: each conflict gets its part
        // of the whole, when those lines are in it to tell the parts.
        let Some(merged) = chunk.merge(path) else { continue };
        let shared: Vec<String> = run.windows(2).map(|w| rows(&(w[0].end + 1..w[1].start))).collect();
        if let Some(parts) = split_by(&merged, &shared) {
            for (c, part) in run.iter_mut().zip(parts) {
                c.merged = Some(part);
            }
        }
    }
    for (c, _) in out.iter_mut().zip(matched).filter(|(_, matched)| !matched) {
        let (ours, theirs) = (rows(&c.ours), rows(&c.theirs));
        c.merged = match c.base.as_ref().map(&rows) {
            Some(base) => {
                c.both_added = base.trim().is_empty() && !ours.trim().is_empty() && !theirs.trim().is_empty();
                merge(path, &base, &ours, &theirs)
            }
            None => (ours == theirs).then_some(ours),
        };
    }
    out
}

/// `text` cut at each of `between`, in order; None unless each is there once
/// after the one before it.
fn split_by(text: &str, between: &[String]) -> Option<Vec<String>> {
    // Whole lines: a match in the middle of one doesn't count.
    let find = |text: &str, lines: &str| text.match_indices(lines).map(|(at, _)| at).filter(|&at| at == 0 || text[..at].ends_with('\n')).collect::<Vec<_>>();
    let mut parts = Vec::new();
    let mut rest = text;
    for lines in between {
        let [at] = find(rest, lines)[..] else { return None };
        parts.push(rest[..at].to_string());
        rest = &rest[at + lines.len()..];
    }
    parts.push(rest.to_string());
    Some(parts)
}

/// A place where the two sides changed the same (or neighboring) lines
/// differently: each version's lines there.
struct Chunk<'a> {
    base: &'a str,
    ours: &'a str,
    theirs: &'a str,
    /// The lines both sides start and end with, which Git's markers leave out.
    lead: &'a str,
    tail: &'a str,
}

impl Chunk<'_> {
    fn new<'a>(base: &'a str, ours: &'a str, theirs: &'a str) -> Chunk<'a> {
        let common = |a: &mut dyn Iterator<Item = &'a str>, b: &mut dyn Iterator<Item = &'a str>| -> usize { a.zip(b).take_while(|(a, b)| a == b).map(|(a, _)| a.len()).sum() };
        let lead = common(&mut ours.split_inclusive('\n'), &mut theirs.split_inclusive('\n'));
        let (o, t) = (&ours[lead..], &theirs[lead..]);
        let tail = common(&mut o.split_inclusive('\n').rev(), &mut t.split_inclusive('\n').rev());
        Chunk { base, ours, theirs, lead: &ours[..lead], tail: &ours[ours.len() - tail..] }
    }

    /// How many of the conflicts starting with the first are this chunk: one,
    /// or several where Git split it over lines the sides share. And whether
    /// its markers hold the common lines too, as `diff3` ones do.
    fn run_at(&self, conflicts: &[Conflict], rows: &dyn Fn(&Range<usize>) -> String) -> Option<(usize, bool)> {
        let (want_ours, want_theirs) = (self.inner(self.ours), self.inner(self.theirs));
        let (mut ours, mut theirs) = (String::new(), String::new());
        for (i, c) in conflicts.iter().enumerate() {
            if i > 0 {
                let shared = rows(&(conflicts[i - 1].end + 1..c.start));
                ours.push_str(&shared);
                theirs.push_str(&shared);
            }
            ours.push_str(&rows(&c.ours));
            theirs.push_str(&rows(&c.theirs));
            if ours == want_ours && theirs == want_theirs {
                return Some((i + 1, false));
            }
            if i == 0 && ours == whole_lines(self.ours) && theirs == whole_lines(self.theirs) {
                return Some((1, true));
            }
            if !want_ours.starts_with(&ours) || !want_theirs.starts_with(&theirs) {
                return None;
            }
        }
        None
    }

    /// A side's lines without the common ones, as the markers hold them.
    fn inner(&self, side: &str) -> String {
        whole_lines(&side[self.lead.len()..side.len() - self.tail.len()])
    }

    /// Both sides combined, for the marked lines (without the common ones).
    fn merge(&self, path: &str) -> Option<String> {
        let merged = merge(path, &whole_lines(self.base), &whole_lines(self.ours), &whole_lines(self.theirs));
        let inner = merged.as_deref().and_then(|m| m.strip_prefix(self.lead)?.strip_suffix(whole_lines(self.tail).as_str()));
        // Or what the common lines leave: one side may have only those.
        inner.map(str::to_string).or_else(|| merge(path, &whole_lines(self.base), &self.inner(self.ours), &self.inner(self.theirs)))
    }
}

/// `text` with its last line ended, as every line between markers is (the
/// file's last may not be).
fn whole_lines(text: &str) -> String {
    let end = if text.is_empty() || text.ends_with('\n') { "" } else { "\n" };
    format!("{text}{end}")
}

/// Where the versions conflict, as a line merge (`diff3`) finds them.
fn chunks(sides: &Sides) -> Vec<Chunk<'_>> {
    fn lines(text: &str) -> Vec<&str> {
        text.split_inclusive('\n').collect()
    }
    let (b, o, t) = (lines(&sides.base), lines(&sides.ours), lines(&sides.theirs));
    let (ours_edits, theirs_edits) = (edits(&b, &o), edits(&b, &t));
    // Each line's offset, to take whole runs of lines.
    let starts = |lines: &[&str]| -> Vec<usize> {
        let mut at = 0;
        let ends = lines.iter().map(|l| {
            at += l.len();
            at
        });
        std::iter::once(0).chain(ends).collect()
    };
    let (bs, os, ts) = (starts(&b), starts(&o), starts(&t));
    let mut out = Vec::new();
    let (mut i, mut j) = (0, 0);
    while let (Some(a), Some(c)) = (ours_edits.get(i), theirs_edits.get(j)) {
        if a.old.end < c.old.start {
            i += 1;
            continue;
        }
        if c.old.end < a.old.start {
            j += 1;
            continue;
        }
        // They touch: every edit on either side that touches these joins in.
        let (first_ours, first_theirs) = (i, j);
        let start = a.old.start.min(c.old.start);
        let mut end = a.old.end.max(c.old.end);
        (i, j) = (i + 1, j + 1);
        loop {
            if let Some(more) = ours_edits.get(i).filter(|e| e.old.start <= end) {
                end = end.max(more.old.end);
                i += 1;
            } else if let Some(more) = theirs_edits.get(j).filter(|e| e.old.start <= end) {
                end = end.max(more.old.end);
                j += 1;
            } else {
                break;
            }
        }
        // The side's lines for these of the base: unchanged ones around its edits are the same.
        let side = |edits: &[Edit]| -> Range<usize> {
            let (first, last) = (&edits[0], &edits[edits.len() - 1]);
            first.new.start - (first.old.start - start)..last.new.end + (end - last.old.end)
        };
        let (ours, theirs) = (side(&ours_edits[first_ours..i]), side(&theirs_edits[first_theirs..j]));
        let (ours, theirs) = (&sides.ours[os[ours.start]..os[ours.end]], &sides.theirs[ts[theirs.start]..ts[theirs.end]]);
        if ours != theirs {
            out.push(Chunk::new(&sides.base[bs[start]..bs[end]], ours, theirs));
        }
    }
    out
}

/// How many conflicts merging the sides would leave, the simple ones combined.
pub fn unresolved(path: &str, sides: &Sides) -> usize {
    chunks(sides).iter().filter(|c| c.merge(path).is_none()).count()
}

/// `text` with every conflict that combines cleanly replaced by its
/// combination; also how many were and how many are left.
pub fn resolve_simple(text: &str, path: &str, sides: Option<&Sides>) -> (String, usize, usize) {
    // A file with Windows line ends, against versions as Git keeps them.
    if text.contains("\r\n") && !text.replace("\r\n", "").contains('\n') {
        let sides = sides.cloned().map(Sides::to_lf);
        let (out, resolved, left) = resolve_simple(&lf(text), path, sides.as_ref());
        return (out.replace('\n', "\r\n"), resolved, left);
    }
    resolve_with(text, &parse_with(text, path, sides), |c| c.merged.clone())
}

fn lf(text: &str) -> String {
    text.replace("\r\n", "\n")
}

/// `text` (whose conflicts are `conflicts`, from [`parse`]) with each
/// conflict `resolve` (called in order) gives text for replaced by it (lines, each with its
/// line break); also how many were and how many are left.
pub fn resolve_with(text: &str, conflicts: &[Conflict], mut resolve: impl FnMut(&Conflict) -> Option<String>) -> (String, usize, usize) {
    let resolutions: Vec<Option<String>> = conflicts.iter().map(&mut resolve).collect();
    let (mut resolved, mut left) = (0, 0);
    if resolutions.iter().all(Option::is_none) {
        return (text.to_string(), 0, conflicts.len());
    }
    let lines: Vec<&str> = text.split('\n').collect();
    let mut out = String::with_capacity(text.len());
    let mut row = 0;
    for (c, resolution) in conflicts.iter().zip(resolutions) {
        for line in &lines[row..c.start] {
            out.push_str(line);
            out.push('\n');
        }
        match resolution {
            Some(merged) => {
                out.push_str(&merged);
                resolved += 1;
            }
            None => {
                for line in &lines[c.start..=c.end] {
                    out.push_str(line);
                    out.push('\n');
                }
                left += 1;
            }
        }
        row = c.end + 1;
    }
    if row == lines.len() {
        // The last conflict ended the file, without a final line break.
        out.pop();
    } else {
        out.push_str(&lines[row..].join("\n"));
    }
    (out, resolved, left)
}

/// Merges two edits of `base` in the file `path`: word by word, or as a set
/// where the lines' order means nothing. `None` for a real conflict.
fn merge(path: &str, base: &str, ours: &str, theirs: &str) -> Option<String> {
    // Set first: words of two import lists can combine into a wrong one.
    if let Some(merged) = entries::merge(path, base, ours, theirs) {
        return Some(merged);
    }
    let merged = merge3(base, ours, theirs)?;
    // Whole lines in, whole lines out: a rest of a line would run into the next.
    let whole = |text: &str| text.is_empty() || text.ends_with('\n');
    let cut = !whole(&merged) && [base, ours, theirs].into_iter().all(whole);
    (!cut && !repeats(&merged, [base, ours, theirs]) && !misindents(path, base, ours, theirs, &merged)).then_some(merged)
}

/// Whether `merged` has a line more often than any version: both sides added
/// the same thing at different places, so combining them doubled it.
fn repeats(merged: &str, versions: [&str; 3]) -> bool {
    fn count(text: &str) -> HashMap<&str, usize> {
        let mut counts = HashMap::new();
        // Lines that say something: not braces, blank lines or `else {`.
        for line in text.lines().map(str::trim).filter(|l| l.chars().filter(|c| c.is_alphanumeric()).count() > 5) {
            *counts.entry(line).or_default() += 1;
        }
        counts
    }
    let versions = versions.map(count);
    count(merged).iter().any(|(line, n)| *n > 1 && versions.iter().all(|v| v.get(line).is_none_or(|had| had < n)))
}

/// Whether one side changed lines' indentation and the other added lines that
/// `merged` keeps at theirs, in a language where they'd then be in another block.
fn misindents(path: &str, base: &str, ours: &str, theirs: &str, merged: &str) -> bool {
    let extension = path.rsplit('.').next().unwrap_or_default();
    if !matches!(extension, "py" | "pyi" | "yaml" | "yml" | "nim" | "coffee" | "sass" | "pug" | "haml" | "gd") || base == ours || base == theirs {
        return false;
    }
    /// Each line's indentation, everywhere it is.
    type Indents<'a> = HashMap<&'a str, Vec<usize>>;
    fn indents(text: &str) -> Indents<'_> {
        let mut out = Indents::new();
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            out.entry(line.trim()).or_default().push(line.len() - line.trim_start().len());
        }
        out
    }
    let (b, o, t, m) = (indents(base), indents(ours), indents(theirs), indents(merged));
    let lines = |side: &Indents| side.values().map(Vec::len).sum::<usize>();
    let moved = |side: &Indents| b.iter().any(|(line, was)| side.get(line).is_some_and(|now| now.iter().any(|i| !was.contains(i)) && was.iter().any(|i| !now.contains(i))));
    // More lines, or a new one (there may be one like it) left where it was.
    let left = |line: &str, at: &[usize]| m.get(line).is_some_and(|now| now.iter().any(|i| at.contains(i)));
    let added = |side: &Indents| lines(side) > lines(&b) || side.iter().any(|(line, at)| at.len() > b.get(line).map_or(0, Vec::len) && left(line, at));
    moved(&o) && added(&t) || moved(&t) && added(&o)
}

/// Merges two edits of `base` word by word: `None` when they change the same
/// or neighboring words differently (a real conflict).
fn merge3(base: &str, ours: &str, theirs: &str) -> Option<String> {
    if ours == theirs || base == theirs {
        return Some(ours.to_string());
    }
    if base == ours {
        return Some(theirs.to_string());
    }
    // A conflict this big is better looked at than combined.
    if base.len() + ours.len() + theirs.len() > 256 * 1024 {
        return None;
    }
    let (b, o, t) = (tokens(base), tokens(ours), tokens(theirs));
    let (ours_edits, theirs_edits) = (edits(&b, &o), edits(&b, &t));
    let text = |toks: &[&str], r: &Range<usize>| toks[r.clone()].concat();
    let mut out = String::with_capacity(ours.len().max(theirs.len()));
    let mut at = 0;
    let mut apply = |edit: &Edit, side: &[&str], out: &mut String| {
        out.push_str(&b[at..edit.old.start].concat());
        out.push_str(&text(side, &edit.new));
        at = edit.old.end;
    };
    let (mut i, mut j) = (0, 0);
    loop {
        match (ours_edits.get(i), theirs_edits.get(j)) {
            (None, None) => break,
            (Some(a), None) => {
                apply(a, &o, &mut out);
                i += 1;
            }
            (None, Some(c)) => {
                apply(c, &t, &mut out);
                j += 1;
            }
            (Some(a), Some(c)) => {
                // Overlapping or touching (an insertion right where the other
                // side changes something): only the same change goes in.
                let touch = a.old.start <= c.old.end && c.old.start <= a.old.end;
                let apart = a.old.end <= c.old.start || c.old.end <= a.old.start;
                // Neighbors where one only changes spaces (indentation, mostly)
                // don't disagree; two insertions at one place have no order.
                // But a line one side takes out leaves its spaces to the next.
                let spaces = apart && a.old != c.old && (only_spaces(&b, &o, a) || only_spaces(&b, &t, c)) && !joins_lines(&b, &o, a) && !joins_lines(&b, &t, c);
                if touch && !spaces {
                    if a.old != c.old || text(&o, &a.new) != text(&t, &c.new) {
                        return None;
                    }
                    apply(a, &o, &mut out);
                    i += 1;
                    j += 1;
                } else if (a.old.start, a.old.end) < (c.old.start, c.old.end) {
                    apply(a, &o, &mut out);
                    i += 1;
                } else {
                    apply(c, &t, &mut out);
                    j += 1;
                }
            }
        }
    }
    out.push_str(&b[at..].concat());
    Some(out)
}

/// A change from base tokens `old` to a side's tokens `new`.
struct Edit {
    old: Range<usize>,
    new: Range<usize>,
}

/// Whether an edit changes only spaces and tabs, or the kind of line break.
fn only_spaces(base: &[&str], side: &[&str], edit: &Edit) -> bool {
    let (old, new) = (&base[edit.old.clone()], &side[edit.new.clone()]);
    let blank = |toks: &[&str]| toks.iter().all(|t| t.trim_matches([' ', '\t']).is_empty());
    let breaks = |toks: &[&str]| matches!(toks, ["\n" | "\r\n"]);
    blank(old) && blank(new) || breaks(old) && breaks(new)
}

/// Whether an edit leaves fewer line breaks than it found.
fn joins_lines(base: &[&str], side: &[&str], edit: &Edit) -> bool {
    let breaks = |toks: &[&str]| toks.iter().filter(|t| matches!(**t, "\n" | "\r\n")).count();
    breaks(&side[edit.new.clone()]) < breaks(&base[edit.old.clone()])
}

/// The changes from `base` to `side`, neighboring ones joined.
fn edits(base: &[&str], side: &[&str]) -> Vec<Edit> {
    // Past the deadline the diff gets coarser, which only means more conflicts.
    let diff = similar::TextDiff::configure().timeout(Duration::from_millis(50)).diff_slices(base, side);
    let mut out: Vec<Edit> = Vec::new();
    for op in diff.ops() {
        if op.tag() == similar::DiffTag::Equal {
            continue;
        }
        let (old, new) = (op.old_range(), op.new_range());
        match out.last_mut() {
            Some(last) if last.old.end == old.start && last.new.end == new.start => {
                last.old.end = old.end;
                last.new.end = new.end;
            }
            _ => out.push(Edit { old, new }),
        }
    }
    out
}

/// Words (letters, digits, `_`), runs of spaces and tabs, line breaks and
/// single other characters. Dotted numbers are one word: `0.1.1` and `0.2.0`
/// are two versions, not changes to different parts to combine into `0.2.1`.
fn tokens(text: &str) -> Vec<&str> {
    #[derive(PartialEq)]
    enum Class {
        Word,
        Space,
        Other,
    }
    let class = |c: char| {
        if c.is_alphanumeric() || c == '_' {
            Class::Word
        } else if c == ' ' || c == '\t' {
            Class::Space
        } else {
            Class::Other
        }
    };
    let mut out = Vec::new();
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        let kind = class(c);
        let mut end = i + c.len_utf8();
        if c == '\r' && chars.peek().is_some_and(|&(_, n)| n == '\n') {
            end += 1;
            chars.next();
        } else if kind != Class::Other {
            while let Some(&(j, n)) = chars.peek() {
                let dotted_number = kind == Class::Word
                    && n == '.'
                    && text[..j].ends_with(|c: char| c.is_ascii_digit())
                    && text[j + 1..].starts_with(|c: char| c.is_ascii_digit());
                if class(n) != kind && !dotted_number {
                    break;
                }
                end = j + n.len_utf8();
                chars.next();
            }
        }
        out.push(&text[i..end]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_two_and_three_way_conflicts() {
        let text = "a\n<<<<<<< HEAD\nours\n=======\ntheirs 1\ntheirs 2\n>>>>>>> feature\nb\n<<<<<<< HEAD\nx\n||||||| base\no\n=======\ny\n>>>>>>> other\n";
        let c = parse(text);
        assert_eq!(c.len(), 2);
        assert_eq!((c[0].start, c[0].end, c[0].ours.clone(), c[0].theirs.clone()), (1, 6, 2..3, 4..6));
        assert_eq!((c[0].ours_label.as_str(), c[0].theirs_label.as_str()), ("HEAD", "feature"));
        assert_eq!((c[1].ours.clone(), c[1].base.clone(), c[1].theirs.clone()), (9..10, Some(11..12), 13..14));
        assert_eq!(Resolution::Both.kept(&c[0]), [2..3, 4..6]);
    }

    #[test]
    fn ignores_lookalikes_and_unfinished_conflicts() {
        assert!(parse("Title\n========\n<<<<<<<< not a marker\n").is_empty());
        assert!(parse("<<<<<<< HEAD\nours\n=======\ntheirs\n").is_empty());
        // An empty side is fine.
        let c = parse("<<<<<<< HEAD\n=======\nt\n>>>>>>> x\n");
        assert_eq!((c[0].ours.clone(), c[0].theirs.clone()), (1..1, 2..3));
    }

    #[test]
    fn merges_changes_to_different_words() {
        // Neighboring lines: Git's line merge conflicts, the words don't.
        let base = "let x = 1;\nlet y = 2;\n";
        assert_eq!(merge3(base, "let x = 10;\nlet y = 2;\n", "let x = 1;\nlet y = 20;\n").as_deref(), Some("let x = 10;\nlet y = 20;\n"));
        // The same line, different words.
        assert_eq!(merge3("call(a, b)\n", "call(alpha, b)\n", "call(a, beta)\n").as_deref(), Some("call(alpha, beta)\n"));
        // One side added a line, the other changed one further down.
        assert_eq!(merge3("a\nb\nc\n", "a\nnew\nb\nc\n", "a\nb\nC\n").as_deref(), Some("a\nnew\nb\nC\n"));
        // The same change on both sides, plus one of each.
        assert_eq!(merge3("f(1, 2, 3)\n", "f(1, 5, 3) // x\n", "g(1, 5, 3)\n").as_deref(), Some("g(1, 5, 3) // x\n"));
        // Only one side changed anything.
        assert_eq!(merge3("a\n", "a\n", "b\n").as_deref(), Some("b\n"));
        // CRLF line breaks stay as they are.
        assert_eq!(merge3("a = 1\r\nb = 2\r\n", "a = 3\r\nb = 2\r\n", "a = 1\r\nb = 4\r\n").as_deref(), Some("a = 3\r\nb = 4\r\n"));
    }

    #[test]
    fn keeps_real_conflicts() {
        // The same word, changed differently.
        assert_eq!(merge3("x = 1\n", "x = 2\n", "x = 3\n"), None);
        // Both added something at the same place.
        assert_eq!(merge3("a\n", "a\nb\n", "a\nc\n"), None);
        // Versions are one word.
        assert_eq!(merge3("v = 0.1.0\n", "v = 0.1.1\n", "v = 0.2.0\n"), None);
        // An insertion right next to the other side's change.
        assert_eq!(merge3("foo\n", "foo()\n", "bar\n"), None);
        // One side deleted what the other changed.
        assert_eq!(merge3("a\nb\nc\n", "a\nc\n", "a\nB\nc\n"), None);
    }

    #[test]
    fn resolves_the_simple_conflicts_in_a_file() {
        let text = "start\n<<<<<<< HEAD\nx = 10; y = 2\n||||||| base\nx = 1; y = 2\n=======\nx = 1; y = 20\n>>>>>>> them\nmiddle\n<<<<<<< HEAD\nz = 1\n||||||| base\nz = 0\n=======\nz = 2\n>>>>>>> them\nend";
        let c = parse(text);
        assert_eq!(c[0].merged.as_deref(), Some("x = 10; y = 20\n"));
        assert_eq!(c[1].merged, None);
        let (out, resolved, left) = resolve_simple(text, "", None);
        assert_eq!((resolved, left), (1, 1));
        assert_eq!(out, text.replace("<<<<<<< HEAD\nx = 10; y = 2\n||||||| base\nx = 1; y = 2\n=======\nx = 1; y = 20\n>>>>>>> them\n", "x = 10; y = 20\n"));
        // Without the base, only identical sides combine.
        let (out, resolved, left) = resolve_simple("<<<<<<< HEAD\nsame\n=======\nsame\n>>>>>>> x\n<<<<<<< HEAD\na\n=======\nb\n>>>>>>> x", "", None);
        assert_eq!((out.as_str(), resolved, left), ("same\n<<<<<<< HEAD\na\n=======\nb\n>>>>>>> x", 1, 1));
        // A file ending in a resolved conflict keeps having no final line break.
        assert_eq!(resolve_simple("<<<<<<< HEAD\nv\n=======\nv\n>>>>>>> x", "", None).0, "v");
    }

    fn sides(base: &str, ours: &str, theirs: &str) -> Sides {
        Sides { base: base.into(), ours: ours.into(), theirs: theirs.into() }
    }

    #[test]
    fn versions_give_a_base_to_markers_without_one() {
        // As a pull in a terminal leaves it: no base in the markers.
        let text = "top\n<<<<<<< HEAD\nlet x = 10;\nlet y = 2;\n=======\nlet x = 1;\nlet y = 20;\n>>>>>>> them\nend\n";
        assert_eq!(parse(text)[0].merged, None);
        let sides = sides("top\nlet x = 1;\nlet y = 2;\nend\n", "top\nlet x = 10;\nlet y = 2;\nend\n", "top\nlet x = 1;\nlet y = 20;\nend\n");
        assert_eq!(resolve_simple(text, "a.rs", Some(&sides)), ("top\nlet x = 10;\nlet y = 20;\nend\n".into(), 1, 0));
        // With Windows line ends in the working tree only.
        let (out, ..) = resolve_simple(&text.replace('\n', "\r\n"), "a.rs", Some(&sides));
        assert_eq!(out, "top\r\nlet x = 10;\r\nlet y = 20;\r\nend\r\n");
        // Markers that aren't those of the versions stay as they were.
        assert_eq!(resolve_simple(&text.replace("10", "11"), "a.rs", Some(&sides)).1, 0);
    }

    #[test]
    fn a_conflict_git_split_resolves_as_a_whole() {
        let versions = sides("a = 1\nb = 2\nc = 3\n", "a = 10\nsame\nc = 3 + 1\n", "a = 1, 2\nsame\nc = 4\n");
        let text = "<<<<<<< HEAD\na = 10\n=======\na = 1, 2\n>>>>>>> t\nsame\n<<<<<<< HEAD\nc = 3 + 1\n=======\nc = 4\n>>>>>>> t\n";
        // The sides disagree: both parts stay.
        assert_eq!(resolve_simple(text, "", Some(&versions)).2, 2);
        let versions = sides("f(a, b)\ngone\ng(c, d)\n", "f(A, b)\nsame\ng(C, d)\n", "f(a, B)\nsame\ng(c, D)\n");
        let text = "<<<<<<< HEAD\nf(A, b)\n=======\nf(a, B)\n>>>>>>> t\nsame\n<<<<<<< HEAD\ng(C, d)\n=======\ng(c, D)\n>>>>>>> t\n";
        assert_eq!(resolve_simple(text, "", Some(&versions)), ("f(A, B)\nsame\ng(C, D)\n".into(), 2, 0));
    }

    #[test]
    fn keeping_both_keeps_the_lines_they_share() {
        // Both added a function; Git leaves their `#[test]` and `}` out of the conflict.
        let (ours, theirs) = ("#[test]\nfn a() {\n    one();\n}\n", "#[test]\nfn b() {\n    two();\n}\n");
        let versions = sides("top\n", &format!("top\n{ours}"), &format!("top\n{theirs}"));
        let text = "top\n#[test]\n<<<<<<< HEAD\nfn a() {\n    one();\n||||||| base\n=======\nfn b() {\n    two();\n>>>>>>> t\n}\n";
        let c = &parse_with(text, "a.rs", Some(&versions))[0];
        assert!(c.both_added && c.merged.is_none());
        assert_eq!(c.between, "}\n#[test]\n");
        assert_eq!(c.resolutions()[0], Resolution::Both);
        let kept = format!("{}{}{}", section(text, c.ours.clone()), c.between, section(text, c.theirs.clone()));
        assert_eq!(format!("#[test]\n{kept}}}\n"), format!("{ours}{theirs}"));
    }

    #[test]
    fn indentation_and_changes_combine() {
        // One side wrapped the lines in an `if`, the other changed a word at a line's start.
        assert_eq!(merge3("foo(1);\n", "    foo(1);\n", "bar(1);\n").as_deref(), Some("    bar(1);\n"));
        assert_eq!(merge3("a\nb\n", "a\r\nb\r\n", "A\nB\n").as_deref(), Some("A\r\nB\r\n"));
        // Where indentation is the structure, a line added at the old one would be in another block.
        let (base, ours, theirs) = ("a()\nb()\nc()\n", "if x:\n    a()\n    b()\n    c()\n", "a()\nb()\nc()\nd()\n");
        assert_eq!(merge("a.py", base, ours, theirs), None);
        assert!(merge("a.js", base, ours, theirs).is_some());
    }

    #[test]
    fn indentation_never_moves_to_another_line() {
        // Reindented on one side, deleted on the other: a real conflict, or
        // the spaces would indent the line after it.
        assert_eq!(merge("a.yml", "b: 2\n", "  b: 2\n", ""), None);
        assert_eq!(merge("a.js", "b();\n", "", "  b();\n"), None);
        let text = "jobs:\n  a: 1\n<<<<<<< o\n  b: 2\n||||||| b\nb: 2\n=======\n>>>>>>> t\nc: 3\n";
        let versions = sides("jobs:\n  a: 1\nb: 2\nc: 3\n", "jobs:\n  a: 1\n  b: 2\nc: 3\n", "jobs:\n  a: 1\nc: 3\n");
        assert_eq!(resolve_simple(text, "a.yml", Some(&versions)), (text.to_string(), 0, 1));

        // Added at the old indentation, whatever else is like it or went.
        let (base, wrapped) = ("a()\nlog()\nc()\n", "if x:\n    a()\n    log()\n    c()\n");
        assert_eq!(merge("a.py", base, wrapped, "a()\nlog()\nc()\nlog()\n"), None);
        // A word changed in a line that moved goes with it, a line put in place of one too.
        assert_eq!(merge("a.py", base, wrapped, "a()\nc()\nd()\n").as_deref(), Some("if x:\n    a()\n    c()\n    d()\n"));
        assert_eq!(merge("a.py", base, wrapped, "a()\nlog(1)\nc()\n").as_deref(), Some("if x:\n    a()\n    log(1)\n    c()\n"));
    }

    #[test]
    fn diff3_markers_keep_the_lines_both_added() {
        // `merge.conflictStyle=diff3` leaves the common lines between the markers.
        let text = "top\n<<<<<<< HEAD\nshared\naaa\n||||||| base\n=======\nshared\nbbb\n>>>>>>> t\n";
        let versions = sides("top\n", "top\nshared\naaa\n", "top\nshared\nbbb\n");
        assert_eq!(resolve_simple(text, ".gitignore", Some(&versions)), ("top\nshared\naaa\nbbb\n".into(), 1, 0));
        // Each side is whole there: keeping both needs nothing between them.
        let text = "<<<<<<< HEAD\nfn a() {\n    one();\n}\n||||||| base\n=======\nfn b() {\n    two();\n}\n>>>>>>> t\n";
        let versions = sides("", "fn a() {\n    one();\n}\n", "fn b() {\n    two();\n}\n");
        let c = &parse_with(text, "a.rs", Some(&versions))[0];
        assert!(c.both_added && c.between.is_empty());
    }

    #[test]
    fn combining_never_doubles_a_line() {
        // Both added the same field, at different places around another.
        let (base, ours, theirs) = ("old: u8,\n", "state_task: Task,\n", "state_task: Task,\nold: u8,\n");
        assert!(merge("a.rs", base, ours, theirs).is_none_or(|m| m.matches("state_task").count() == 1));
        assert!(repeats("state_task: Task,\nx\nstate_task: Task,\n", [base, ours, theirs]));
        assert!(!repeats("}\n}\nstate_task: Task,\n", [base, ours, theirs]));
    }

    #[test]
    fn counts_what_a_merge_would_leave() {
        assert_eq!(unresolved("", &sides("a\nb\nc\n", "A\nb\nc\n", "a\nb\nC\n")), 0);
        assert_eq!(unresolved("", &sides("x = 1\n", "x = 2\n", "x = 3\n")), 1);
        assert_eq!(unresolved("", &sides("x = 1\n", "x = 2\n", "x = 2\n")), 0);
        assert_eq!(unresolved("a.rs", &sides("", "use a::b;\n", "use c::d;\n")), 0);
        // Many conflicts apart from each other, one each.
        let file = |word: &str| (0..20).map(|i| format!("line {i} {}\n", if i % 5 == 0 { word } else { "same" })).collect::<String>();
        assert_eq!(unresolved("", &sides(&file("base"), &file("ours"), &file("theirs"))), 4);
    }
}
