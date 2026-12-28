//! Resolving a file's merge conflicts with the model chosen in Settings →
//! AI: the Merge view's Resolve with AI, and the Commit view's for every
//! conflicted file. Asks about each conflict that doesn't combine by itself
//! (`tasks::resolve_conflict`), all at once, and puts the whole answers in
//! the text; one that failed leaves its conflict marked.

use std::collections::HashMap;

use futures::StreamExt as _;

use super::{Choice, StopReason, StreamEvent, tasks};
use crate::conflict::{self, Conflict};

/// Conflicts asked about at once at most; more wait for the next press.
const MOST: usize = 24;
/// Lines around a conflict sent with it.
const CONTEXT_LINES: usize = 30;

/// A file's text with the answers in it.
pub struct Resolved {
    pub text: String,
    pub resolved: usize,
    pub left: usize,
    /// Why the first of those left wasn't answered.
    pub failure: Option<String>,
}

/// `text` (the file `path`'s, whose conflicts are `conflicts`) with its
/// conflicts resolved: the simple ones combined, the others by the model.
/// Dropped, it stops.
pub async fn resolve(choice: Choice, path: String, language: String, text: String, conflicts: Vec<Conflict>) -> Resolved {
    let asked: Vec<usize> = (0..conflicts.len()).filter(|&i| conflicts[i].merged.is_none()).take(MOST).collect();
    let lines = text.split('\n').count();
    let streams: Vec<_> = asked
        .iter()
        .map(|&i| {
            let c = &conflicts[i];
            let around = |rows: std::ops::Range<usize>| conflict::section(&text, rows);
            let base = c.base.clone().map(around);
            let sides = tasks::ConflictSides {
                ours: &around(c.ours.clone()),
                ours_label: &c.ours_label,
                base: base.as_deref(),
                theirs: &around(c.theirs.clone()),
                theirs_label: &c.theirs_label,
                before: &around(c.start.saturating_sub(CONTEXT_LINES)..c.start),
                after: &around(c.end + 1..(c.end + 1 + CONTEXT_LINES).min(lines)),
            };
            choice.stream(tasks::resolve_conflict(&path, &language, &sides))
        })
        .collect();
    let replies = futures::future::join_all(streams.into_iter().map(|mut stream| async move {
        let (mut reply, mut error, mut stop) = (String::new(), None, StopReason::EndTurn);
        while let Some(event) = stream.events.next().await {
            match event {
                StreamEvent::Text { text, .. } => reply.push_str(&text),
                StreamEvent::Stop(reason) => stop = reason,
                StreamEvent::Error(message) => error = Some(message),
                _ => {}
            }
        }
        // Only a whole answer resolves a conflict: an empty, refused or
        // cut-off one would drop or truncate its lines.
        match (error, stop) {
            (Some(message), _) => Err(message),
            (None, StopReason::Refusal) => Err("The model declined.".to_string()),
            (None, StopReason::MaxTokens) => Err("The answer was cut off.".to_string()),
            (None, _) if reply.trim().is_empty() => Err("The model sent nothing back.".to_string()),
            (None, _) => tasks::conflict_resolution(&reply).ok_or_else(|| "The answer still had conflict markers.".to_string()),
        }
    }))
    .await;
    let failure = replies.iter().find_map(|r| r.as_ref().err()).cloned();
    let answers: HashMap<usize, Result<String, String>> = asked.iter().copied().zip(replies).collect();
    let mut index = 0;
    let (text, resolved, left) = conflict::resolve_with(&text, &conflicts, |c| {
        index += 1;
        match answers.get(&(index - 1)) {
            Some(answer) => answer.as_ref().ok().cloned(),
            // Not asked: simple ones combine as Resolve Simple does.
            None => c.merged.clone(),
        }
    });
    Resolved { text, resolved, left, failure }
}
