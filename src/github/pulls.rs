//! Reading pull requests: the list, one's details.

use serde_json::{Value, json};

use super::{Client, Error, RepoId};

/// How many pull requests a list asks for (the most recently updated).
const LISTED: u32 = 50;

/// Which pull requests a list shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Filter {
    #[default]
    Open,
    /// Open ones asking for the signed-in user's review.
    NeedsReview,
    /// Open ones the signed-in user made.
    Mine,
    Closed,
}

impl Filter {
    pub const ALL: [Filter; 4] = [Filter::Open, Filter::NeedsReview, Filter::Mine, Filter::Closed];

    pub fn label(self) -> &'static str {
        match self {
            Filter::Open => "Open",
            Filter::NeedsReview => "Review",
            Filter::Mine => "Mine",
            Filter::Closed => "Closed",
        }
    }

    fn query(self, repo: &RepoId) -> String {
        let which = match self {
            Filter::Open => "is:open",
            Filter::NeedsReview => "is:open review-requested:@me",
            Filter::Mine => "is:open author:@me",
            Filter::Closed => "is:closed",
        };
        format!("repo:{} is:pr {which} sort:updated-desc", repo.label())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Open,
    Draft,
    Merged,
    Closed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Approved,
    ChangesRequested,
    ReviewRequired,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Checks {
    Passed,
    Failed,
    Pending,
}

impl Checks {
    fn read(state: &Value) -> Option<Checks> {
        Some(match state.as_str()? {
            "SUCCESS" => Checks::Passed,
            "FAILURE" | "ERROR" => Checks::Failed,
            _ => Checks::Pending,
        })
    }
}

/// A pull request in a list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Summary {
    pub number: u64,
    pub title: String,
    pub author: String,
    pub state: State,
    pub head_branch: String,
    pub base_branch: String,
    /// Its branch is in another repository.
    pub fork: bool,
    /// Seconds since the epoch.
    pub updated: i64,
    pub decision: Option<Decision>,
    pub checks: Option<Checks>,
    pub comments: u64,
}

/// One pull request, opened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Details {
    pub summary: Summary,
    pub node_id: String,
    pub url: String,
    pub body: String,
    /// The base branch's commit GitHub compares with; for a merged pull
    /// request, from before the merge.
    pub base_oid: String,
    pub head_oid: String,
}

const FIELDS: &str = "number title isDraft state updatedAt headRefName baseRefName isCrossRepository reviewDecision
    author { login } comments { totalCount }
    commits(last: 1) { nodes { commit { statusCheckRollup { state } } } }";

pub fn list(client: &Client, repo: &RepoId, filter: Filter) -> Result<Vec<Summary>, Error> {
    let query = format!("query($q: String!) {{ search(type: ISSUE, query: $q, first: {LISTED}) {{ nodes {{ ... on PullRequest {{ {FIELDS} }} }} }} }}");
    let data = client.graphql(&query, json!({ "q": filter.query(repo) }))?;
    Ok(data["search"]["nodes"].as_array().into_iter().flatten().filter_map(summary).collect())
}

pub fn details(client: &Client, repo: &RepoId, number: u64) -> Result<Details, Error> {
    let query = format!(
        "query($owner: String!, $name: String!, $number: Int!) {{ repository(owner: $owner, name: $name) {{
            pullRequest(number: $number) {{ {FIELDS} id url body baseRefOid headRefOid }} }} }}"
    );
    let data = client.graphql(&query, json!({ "owner": repo.owner, "name": repo.name, "number": number }))?;
    let pull = &data["repository"]["pullRequest"];
    let text = |key: &str| pull[key].as_str().unwrap_or_default().to_string();
    Ok(Details {
        summary: summary(pull).ok_or_else(|| Error::other(format!("There's no pull request #{number}")))?,
        node_id: text("id"),
        url: text("url"),
        body: text("body"),
        base_oid: text("baseRefOid"),
        head_oid: text("headRefOid"),
    })
}

fn summary(pull: &Value) -> Option<Summary> {
    let text = |key: &str| pull[key].as_str().unwrap_or_default().to_string();
    Some(Summary {
        number: pull["number"].as_u64()?,
        title: text("title"),
        // A deleted account has no author; GitHub calls it ghost.
        author: pull["author"]["login"].as_str().unwrap_or("ghost").to_string(),
        state: match pull["state"].as_str() {
            Some("MERGED") => State::Merged,
            Some("CLOSED") => State::Closed,
            _ if pull["isDraft"] == true => State::Draft,
            _ => State::Open,
        },
        head_branch: text("headRefName"),
        base_branch: text("baseRefName"),
        fork: pull["isCrossRepository"] == true,
        updated: unix_time(pull["updatedAt"].as_str().unwrap_or_default()).unwrap_or(0),
        decision: match pull["reviewDecision"].as_str() {
            Some("APPROVED") => Some(Decision::Approved),
            Some("CHANGES_REQUESTED") => Some(Decision::ChangesRequested),
            Some("REVIEW_REQUIRED") => Some(Decision::ReviewRequired),
            _ => None,
        },
        checks: Checks::read(&pull["commits"]["nodes"][0]["commit"]["statusCheckRollup"]["state"]),
        comments: pull["comments"]["totalCount"].as_u64().unwrap_or(0),
    })
}

/// `2026-12-27T10:08:47Z` in seconds since the epoch.
pub fn unix_time(iso: &str) -> Option<i64> {
    let number = |range: std::ops::Range<usize>| iso.get(range)?.parse::<i64>().ok();
    let (y, m, d) = (number(0..4)?, number(5..7)?, number(8..10)?);
    // Days since the epoch (Howard Hinnant's algorithm).
    let year = if m <= 2 { y - 1 } else { y };
    let era = year.div_euclid(400);
    let yoe = year - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    Some(days * 86_400 + number(11..13)? * 3600 + number(14..16)? * 60 + number(17..19)?)
}

#[cfg(test)]
mod tests {
    use super::{super::fake::Server, *};

    fn repo() -> RepoId {
        RepoId { host: "github.com".into(), owner: "o".into(), name: "r".into() }
    }

    fn pull() -> Value {
        json!({
            "number": 7, "title": "Fix it", "isDraft": false, "state": "OPEN", "updatedAt": "2026-12-27T10:08:47Z",
            "headRefName": "fix", "baseRefName": "main", "isCrossRepository": true, "reviewDecision": "CHANGES_REQUESTED",
            "author": { "login": "ann" }, "comments": { "totalCount": 3 },
            "commits": { "nodes": [{ "commit": { "statusCheckRollup": { "state": "FAILURE" } } }] },
            "id": "PR_x", "url": "https://github.com/o/r/pull/7", "body": "Why", "baseRefOid": "aa", "headRefOid": "bb",
        })
    }

    #[test]
    fn lists_by_filter() {
        let server = Server::new(|_| {
            // No checks, no decision, a deleted author; and an empty node.
            let mut plain = pull();
            plain["author"] = Value::Null;
            plain["isDraft"] = json!(true);
            plain["reviewDecision"] = Value::Null;
            plain["commits"]["nodes"][0]["commit"]["statusCheckRollup"] = Value::Null;
            (200, json!({ "data": { "search": { "nodes": [pull(), plain, {}] } } }))
        });
        let pulls = list(&server.client(), &repo(), Filter::NeedsReview).unwrap();
        assert_eq!(pulls.len(), 2);
        assert_eq!((pulls[0].number, pulls[0].author.as_str(), pulls[0].fork, pulls[0].comments), (7, "ann", true, 3));
        assert_eq!((pulls[0].decision, pulls[0].checks), (Some(Decision::ChangesRequested), Some(Checks::Failed)));
        assert_eq!((pulls[1].author.as_str(), pulls[1].state, pulls[1].decision, pulls[1].checks), ("ghost", State::Draft, None, None));
        let query = server.requests()[0].body["variables"]["q"].clone();
        assert_eq!(query, "repo:o/r is:pr is:open review-requested:@me sort:updated-desc");
    }

    #[test]
    fn details_of_one_or_none() {
        let server = Server::new(|r| {
            let found = if r.body["variables"]["number"] == 7 { pull() } else { Value::Null };
            (200, json!({ "data": { "repository": { "pullRequest": found } } }))
        });
        let one = details(&server.client(), &repo(), 7).unwrap();
        assert_eq!((one.node_id.as_str(), one.base_oid.as_str(), one.head_oid.as_str(), one.body.as_str()), ("PR_x", "aa", "bb", "Why"));
        assert_eq!(details(&server.client(), &repo(), 8).unwrap_err().message, "There's no pull request #8");
    }

    #[test]
    fn times() {
        assert_eq!(unix_time("1970-01-02T00:00:01Z"), Some(86_401));
        assert_eq!(unix_time("2024-02-29T12:00:00Z"), Some(1_709_208_000));
        assert_eq!(unix_time("nonsense"), None);
    }
}
