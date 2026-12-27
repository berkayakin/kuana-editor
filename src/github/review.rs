//! Review threads: reading them, answering, resolving, sending a review.

use serde_json::{Value, json};

use super::{Client, Error, PullRef, Side, pulls::unix_time};

/// A comment in a thread. Its text is anyone's: shown as plain text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Comment {
    /// The REST id, which a reply names. 0 when GitHub gave none.
    pub id: u64,
    pub author: String,
    pub body: String,
    /// Seconds since the epoch.
    pub time: i64,
    /// Its page on GitHub, None unless it's a web address.
    pub url: Option<String>,
}

/// A conversation about a line of a pull request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Thread {
    pub id: String,
    /// The file, relative to the repository.
    pub path: String,
    pub side: Side,
    /// The (last) line it's about, from 1, in the pull request's last commit;
    /// None once that line changed (`outdated`) or for the whole file.
    pub line: Option<u32>,
    /// The first line, when it's about several.
    pub start_line: Option<u32>,
    pub resolved: bool,
    pub outdated: bool,
    pub can_reply: bool,
    /// Whether the viewer may resolve it, or reopen it when it's resolved.
    pub can_resolve: bool,
    pub comments: Vec<Comment>,
    /// How many more comments it has on GitHub than were read.
    pub more: usize,
}

/// What's read about a pull request's review.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Threads {
    /// Who's signed in.
    pub viewer: String,
    /// The pull request's last commit now: another than `PullRef::head_sha`
    /// when it was pushed to since.
    pub head_sha: String,
    pub threads: Vec<Thread>,
}

/// A comment written and not sent yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewComment {
    pub path: String,
    pub side: Side,
    pub line: u32,
    /// The first line, for a comment about several.
    pub start_line: Option<u32>,
    pub body: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Verdict {
    Comment,
    Approve,
    RequestChanges,
}

impl Verdict {
    fn event(self) -> &'static str {
        match self {
            Verdict::Comment => "COMMENT",
            Verdict::Approve => "APPROVE",
            Verdict::RequestChanges => "REQUEST_CHANGES",
        }
    }
}

const THREADS: &str = "query($id: ID!, $after: String) {
  viewer { login }
  node(id: $id) { ... on PullRequest {
    headRefOid
    reviewThreads(first: 50, after: $after) {
      pageInfo { hasNextPage endCursor }
      nodes {
        id path line startLine diffSide isResolved isOutdated viewerCanReply viewerCanResolve viewerCanUnresolve
        comments(first: 100) { totalCount nodes { fullDatabaseId body createdAt url author { login } } }
      }
    }
  } }
}";

/// Pages read at most (50 threads each).
const MAX_PAGES: usize = 40;

/// The pull request's review threads, oldest first. Blocking.
pub fn threads(client: &Client, pull: &PullRef) -> Result<Threads, Error> {
    let mut found = Threads::default();
    let mut after = Value::Null;
    for _ in 0..MAX_PAGES {
        let data = client.graphql(THREADS, json!({ "id": pull.node_id, "after": after }))?;
        let node = &data["node"];
        let page = &node["reviewThreads"];
        let Some(nodes) = page["nodes"].as_array() else {
            return Err(Error::other("GitHub didn't find the pull request's threads"));
        };
        found.viewer = data["viewer"]["login"].as_str().unwrap_or_default().to_string();
        found.head_sha = node["headRefOid"].as_str().unwrap_or_default().to_string();
        found.threads.extend(nodes.iter().filter_map(thread));
        after = page["pageInfo"]["endCursor"].clone();
        if page["pageInfo"]["hasNextPage"] != true || after.is_null() {
            break;
        }
    }
    Ok(found)
}

fn thread(json: &Value) -> Option<Thread> {
    let number = |key: &str| json[key].as_u64().and_then(|n| u32::try_from(n).ok()).filter(|n| *n > 0);
    let resolved = json["isResolved"] == true;
    let comments: Vec<Comment> = json["comments"]["nodes"].as_array()?.iter().map(comment).collect();
    let line = number("line");
    Some(Thread {
        id: json["id"].as_str()?.to_string(),
        path: json["path"].as_str()?.to_string(),
        side: if json["diffSide"] == "LEFT" { Side::Left } else { Side::Right },
        line,
        start_line: number("startLine").filter(|start| line.is_some_and(|line| *start < line)),
        resolved,
        outdated: json["isOutdated"] == true,
        can_reply: json["viewerCanReply"] == true,
        can_resolve: json[if resolved { "viewerCanUnresolve" } else { "viewerCanResolve" }] == true,
        more: (json["comments"]["totalCount"].as_u64().unwrap_or(0) as usize).saturating_sub(comments.len()),
        comments,
    })
    .filter(|t| !t.comments.is_empty())
}

fn comment(json: &Value) -> Comment {
    let id = &json["fullDatabaseId"];
    Comment {
        // A BigInt, which GraphQL writes as a string.
        id: id.as_u64().or_else(|| id.as_str()?.parse().ok()).unwrap_or(0),
        // A deleted account has no author: GitHub calls it "ghost".
        author: json["author"]["login"].as_str().unwrap_or("ghost").to_string(),
        body: json["body"].as_str().unwrap_or_default().replace("\r\n", "\n"),
        time: json["createdAt"].as_str().and_then(unix_time).unwrap_or(0),
        url: json["url"].as_str().filter(|u| u.starts_with("https://") || u.starts_with("http://")).map(str::to_string),
    }
}

fn pull_path(pull: &PullRef) -> String {
    format!("/repos/{}/{}/pulls/{}", pull.repo.owner, pull.repo.name, pull.number)
}

/// Answers a thread, at once (not as part of a review being written): over
/// REST, since GraphQL's reply joins a pending review when there is one.
/// Blocking.
pub fn reply(client: &Client, pull: &PullRef, thread: &Thread, body: &str) -> Result<(), Error> {
    let Some(first) = thread.comments.first().filter(|c| c.id != 0) else {
        return Err(Error::other("GitHub gave no id for this thread's comment: answer it on GitHub"));
    };
    client.write("POST", &format!("{}/comments/{}/replies", pull_path(pull), first.id), &json!({ "body": body })).map(drop)
}

/// Resolves a thread, or opens it again. Blocking.
pub fn set_resolved(client: &Client, thread_id: &str, resolved: bool) -> Result<(), Error> {
    let mutation = if resolved { "resolveReviewThread" } else { "unresolveReviewThread" };
    let query = format!("mutation($id: ID!) {{ {mutation}(input: {{ threadId: $id }}) {{ thread {{ isResolved }} }} }}");
    client.graphql(&query, json!({ "id": thread_id })).map(drop)
}

/// Sends a review: its verdict, summary and comments, all or nothing, about
/// the commit that was read (`head_sha`), not one pushed meanwhile. Blocking.
pub fn submit(client: &Client, pull: &PullRef, verdict: Verdict, body: &str, comments: &[NewComment]) -> Result<(), Error> {
    let side = |side: Side| if side == Side::Left { "LEFT" } else { "RIGHT" };
    let comments: Vec<Value> = comments
        .iter()
        .map(|c| {
            let mut json = json!({ "path": c.path, "line": c.line, "side": side(c.side), "body": c.body });
            if let Some(start) = c.start_line.filter(|start| *start < c.line) {
                json["start_line"] = start.into();
                json["start_side"] = side(c.side).into();
            }
            json
        })
        .collect();
    let mut review = json!({ "commit_id": pull.head_sha, "event": verdict.event(), "comments": comments });
    if !body.trim().is_empty() {
        review["body"] = body.trim().into();
    }
    client.write("POST", &format!("{}/reviews", pull_path(pull)), &review).map(drop)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::github::{RepoId, fake::Server};

    pub fn pull() -> PullRef {
        PullRef {
            repo: RepoId { host: "github.com".into(), owner: "o".into(), name: "r".into() },
            number: 7,
            node_id: "PR_7".into(),
            title: "Fix it".into(),
            url: "https://github.com/o/r/pull/7".into(),
            author: "ann".into(),
            base_sha: "base".into(),
            head_sha: "head".into(),
        }
    }

    /// A thread as GraphQL gives it.
    pub fn thread_json(id: &str, path: &str, line: Value, resolved: bool) -> Value {
        json!({
            "id": id, "path": path, "line": line, "startLine": null, "diffSide": "RIGHT",
            "isResolved": resolved, "isOutdated": line.is_null(),
            "viewerCanReply": true, "viewerCanResolve": !resolved, "viewerCanUnresolve": resolved,
            "comments": { "totalCount": 1, "nodes": [{
                "fullDatabaseId": "5000000001", "body": "Why?\r\nReally", "createdAt": "2026-12-20T10:00:00Z",
                "url": "https://github.com/o/r/pull/7#discussion_r1", "author": { "login": "bob" }
            }] }
        })
    }

    /// One page of threads.
    pub fn page(threads: Vec<Value>, next: Option<&str>) -> Value {
        json!({ "data": { "viewer": { "login": "me" }, "node": { "headRefOid": "head", "reviewThreads": {
            "pageInfo": { "hasNextPage": next.is_some(), "endCursor": next }, "nodes": threads
        } } } })
    }

    #[test]
    fn reads_every_page_of_threads() {
        let server = Server::new(|r| {
            let after = &r.body["variables"]["after"];
            if after.is_null() {
                (200, page(vec![thread_json("T1", "a.rs", json!(3), false)], Some("c1")))
            } else {
                let mut old = thread_json("T2", "b.rs", Value::Null, true);
                old["comments"]["nodes"][0]["author"] = Value::Null;
                old["comments"]["nodes"][0]["url"] = json!("javascript:alert(1)");
                old["comments"]["totalCount"] = json!(4);
                (200, page(vec![old], None))
            }
        });
        let read = threads(&server.client(), &pull()).unwrap();
        assert_eq!((read.viewer.as_str(), read.head_sha.as_str(), read.threads.len()), ("me", "head", 2));
        let first = &read.threads[0];
        assert_eq!((first.line, first.side, first.resolved, first.can_resolve), (Some(3), Side::Right, false, true));
        assert_eq!((first.comments[0].id, first.comments[0].body.as_str()), (5_000_000_001, "Why?\nReally"));
        assert_eq!(first.comments[0].time, 1_797_760_800);
        let old = &read.threads[1];
        assert_eq!((old.line, old.outdated, old.can_resolve, old.more), (None, true, true, 3));
        assert_eq!((old.comments[0].author.as_str(), &old.comments[0].url), ("ghost", &None));
        let requests = server.requests();
        assert_eq!(requests[0].body["variables"], json!({ "id": "PR_7", "after": null }));
        assert_eq!(requests[1].body["variables"]["after"], "c1");
    }

    #[test]
    fn times() {
        assert_eq!(unix_time("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(unix_time("2000-02-29T00:00:01Z"), Some(951_782_401));
        assert_eq!(unix_time("nonsense"), None);
    }

    #[test]
    fn a_review_goes_in_one_request() {
        let server = Server::new(|_| (200, json!({ "id": 1 })));
        let comments = [
            NewComment { path: "a.rs".into(), side: Side::Right, line: 9, start_line: None, body: "one".into() },
            NewComment { path: "b.rs".into(), side: Side::Left, line: 5, start_line: Some(2), body: "two".into() },
        ];
        submit(&server.client(), &pull(), Verdict::RequestChanges, " Please fix ", &comments).unwrap();
        submit(&server.client(), &pull(), Verdict::Approve, "", &[]).unwrap();
        let requests = server.requests();
        assert_eq!((requests[0].method.as_str(), requests[0].path.as_str()), ("POST", "/repos/o/r/pulls/7/reviews"));
        assert_eq!(
            requests[0].body,
            json!({ "commit_id": "head", "event": "REQUEST_CHANGES", "body": "Please fix", "comments": [
                { "path": "a.rs", "line": 9, "side": "RIGHT", "body": "one" },
                { "path": "b.rs", "line": 5, "side": "LEFT", "start_line": 2, "start_side": "LEFT", "body": "two" }
            ] })
        );
        assert_eq!(requests[1].body, json!({ "commit_id": "head", "event": "APPROVE", "comments": [] }));
    }

    #[test]
    fn replies_and_resolving() {
        let server = Server::new(|r| if r.path == "/graphql" { (200, json!({ "data": {} })) } else { (201, json!({})) });
        let thread = thread(&thread_json("T1", "a.rs", json!(3), false)).unwrap();
        reply(&server.client(), &pull(), &thread, "Because").unwrap();
        set_resolved(&server.client(), "T1", true).unwrap();
        set_resolved(&server.client(), "T1", false).unwrap();
        let requests = server.requests();
        assert_eq!((requests[0].method.as_str(), requests[0].path.as_str()), ("POST", "/repos/o/r/pulls/7/comments/5000000001/replies"));
        assert_eq!(requests[0].body, json!({ "body": "Because" }));
        assert_eq!(requests[1].body["variables"], json!({ "id": "T1" }));
        assert!(requests[1].body["query"].as_str().unwrap().contains("{ resolveReviewThread("));
        assert!(requests[2].body["query"].as_str().unwrap().contains("{ unresolveReviewThread("));
    }
}
