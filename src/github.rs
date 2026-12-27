//! GitHub's API (github.com and GitHub Enterprise): who's signed in, requests,
//! and what the pull request views show. GPUI-free and blocking: call it from
//! a background thread. `pulls` reads pull requests, `review` reads and writes
//! their review threads; `crate::pull_review` is the review being written.

use std::{
    collections::HashMap,
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

use serde_json::Value;

use crate::git::CommitFile;

pub mod pulls;
pub mod review;

/// A repository on a GitHub host.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct RepoId {
    /// `github.com`, or a GitHub Enterprise server's.
    pub host: String,
    pub owner: String,
    pub name: String,
}

impl RepoId {
    /// The repository a remote's URL names (any form `git::web_url` reads).
    /// Any host with an `owner/name` path counts: whether it's GitHub shows
    /// once there's a token for it (`token`).
    pub fn from_remote(url: &str) -> Option<RepoId> {
        let web = crate::git::web_url(url)?;
        let (host, path) = web.strip_prefix("https://")?.split_once('/')?;
        let (owner, name) = path.trim_matches('/').split_once('/')?;
        let plain = |s: &str| !s.is_empty() && !s.starts_with('.') && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
        let host = host.to_ascii_lowercase();
        // `ssh.github.com` is github.com's SSH over port 443.
        let host = if host == "ssh.github.com" { "github.com".to_string() } else { host };
        (plain(&host) && plain(owner) && plain(name)).then(|| RepoId { host, owner: owner.into(), name: name.into() })
    }

    pub fn label(&self) -> String {
        format!("{}/{}", self.owner, self.name)
    }
}

/// What names a pull request and the commits it's between, for its diffs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PullRef {
    pub repo: RepoId,
    pub number: u64,
    /// GraphQL's id of the pull request.
    pub node_id: String,
    pub title: String,
    pub url: String,
    /// Who opened it (their login), who can't approve it.
    pub author: String,
    /// Where the pull request's branch left its base (the merge base): the
    /// "before" side. Both commits are in the local repository (fetched).
    pub base_sha: String,
    pub head_sha: String,
}

/// A side of a pull request's diff, as GitHub names them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Side {
    /// The "before" side: deleted lines.
    Left,
    /// The "after" side: added and unchanged lines.
    Right,
}

/// One file of a pull request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PullFile {
    pub file: CommitFile,
    pub additions: u32,
    pub deletions: u32,
}

/// A failed request: its status (none when it never got one) and what GitHub
/// said, or the network error.
#[derive(Debug, Clone, PartialEq)]
pub struct Error {
    pub status: Option<u16>,
    pub message: String,
}

impl Error {
    pub fn other(message: impl Into<String>) -> Self {
        Error { status: None, message: message.into() }
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.status {
            Some(401) => write!(f, "GitHub refused the sign-in: {}", self.message),
            Some(status) => write!(f, "{} ({status})", self.message),
            None => write!(f, "{}", self.message),
        }
    }
}

const SERVICE: &str = "Kuana GitHub";

/// Tokens read so far, by host, so the keychain and `gh` are asked once.
fn known() -> &'static Mutex<HashMap<String, String>> {
    static KNOWN: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    KNOWN.get_or_init(Mutex::default)
}

/// The token for a host: one saved in Kuana (the keychain), `GH_TOKEN` /
/// `GITHUB_TOKEN` (github.com only: a repository's remote could name any
/// host), or the GitHub CLI's. Blocking. None: not signed in.
pub fn token(host: &str) -> Option<String> {
    // Tests never read this computer's sign-ins.
    if cfg!(test) {
        return None;
    }
    if let Some(token) = known().lock().unwrap_or_else(|e| e.into_inner()).get(host) {
        return Some(token.clone());
    }
    let filled = |t: String| Some(t.trim().to_string()).filter(|t| !t.is_empty());
    let saved = keyring::Entry::new(SERVICE, host).ok().and_then(|e| e.get_password().ok()).and_then(filled);
    let env = || {
        let vars = ["GH_TOKEN", "GITHUB_TOKEN"];
        (host == "github.com").then(|| vars.iter().find_map(|v| std::env::var(v).ok().and_then(filled))).flatten()
    };
    let token = saved.or_else(env).or_else(|| cli_token(host))?;
    known().lock().unwrap_or_else(|e| e.into_inner()).insert(host.to_string(), token.clone());
    Some(token)
}

/// How long a host without a sign-in isn't asked about again.
const MISS_FOR: Duration = Duration::from_secs(600);

/// Hosts `has_token` found no sign-in for, and when.
fn missed() -> &'static Mutex<HashMap<String, Instant>> {
    static MISSED: OnceLock<Mutex<HashMap<String, Instant>>> = OnceLock::new();
    MISSED.get_or_init(Mutex::default)
}

/// Whether there's a sign-in for a host, to tell whether a remote is a GitHub
/// server. A miss is remembered for `MISS_FOR`: most such hosts are GitLab and
/// the like, and asking runs `gh`. Blocking.
pub fn has_token(host: &str) -> bool {
    has_token_by(host, |host| token(host).is_some())
}

fn has_token_by(host: &str, look: impl Fn(&str) -> bool) -> bool {
    let lately = missed().lock().unwrap_or_else(|e| e.into_inner()).get(host).is_some_and(|at| at.elapsed() < MISS_FOR);
    if lately {
        return false;
    }
    let found = look(host);
    if !found {
        missed().lock().unwrap_or_else(|e| e.into_inner()).insert(host.to_string(), Instant::now());
    }
    found
}

/// The GitHub CLI's token for a host it's signed in to. An app started from
/// the Dock has a short PATH, so the usual places are tried too.
fn cli_token(host: &str) -> Option<String> {
    ["gh", "/opt/homebrew/bin/gh", "/usr/local/bin/gh", "/home/linuxbrew/.linuxbrew/bin/gh"].iter().find_map(|gh| {
        let output = kuana_core::process::command(gh).args(["auth", "token", "--hostname", host]).stdin(std::process::Stdio::null()).output().ok()?;
        let token = String::from_utf8(output.stdout).ok()?.trim().to_string();
        (output.status.success() && !token.is_empty()).then_some(token)
    })
}

/// Keeps a token for a host in the keychain; an empty one removes it. Blocking.
pub fn save_token(host: &str, token: &str) -> Result<(), String> {
    forget(host);
    if cfg!(test) {
        return Ok(());
    }
    let entry = keyring::Entry::new(SERVICE, host).map_err(|e| e.to_string())?;
    if token.trim().is_empty() {
        let _ = entry.delete_credential();
        return Ok(());
    }
    entry.set_password(token.trim()).map_err(|e| e.to_string())
}

/// Reads the host's token again next time (it was refused, or replaced).
pub fn forget(host: &str) {
    known().lock().unwrap_or_else(|e| e.into_inner()).remove(host);
    missed().lock().unwrap_or_else(|e| e.into_inner()).remove(host);
}

/// Requests to one host's API. Cheap to clone; its calls block.
#[derive(Clone)]
pub struct Client {
    rest: String,
    graphql: String,
    host: String,
    token: String,
}

/// A client's token stays out of logs.
impl std::fmt::Debug for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Client({})", self.rest)
    }
}

impl Client {
    pub fn new(host: &str, token: String) -> Self {
        let (rest, graphql) = match host {
            "github.com" => ("https://api.github.com".to_string(), "https://api.github.com/graphql".to_string()),
            host => (format!("https://{host}/api/v3"), format!("https://{host}/api/graphql")),
        };
        Client { rest, graphql, host: host.to_string(), token }
    }

    /// The signed-in client of a host, None without a token. Blocking.
    pub fn signed_in(host: &str) -> Option<Self> {
        Some(Self::new(host, token(host)?))
    }

    /// A client of a test's own server (`fake::Server`).
    #[cfg(test)]
    pub fn at(url: &str) -> Self {
        Client { rest: url.to_string(), graphql: format!("{url}/graphql"), host: "github.com".into(), token: "test".into() }
    }

    /// Sends JSON to a REST path (`/repos/…`) with `method` (POST, PUT, PATCH, DELETE).
    pub fn write(&self, method: &str, path: &str, body: &Value) -> Result<Value, Error> {
        self.send(method, &format!("{}{path}", self.rest), body)
    }

    /// A GraphQL query or mutation's `data`; errors in it count as failures.
    pub fn graphql(&self, query: &str, variables: Value) -> Result<Value, Error> {
        let mut reply = self.send("POST", &self.graphql, &serde_json::json!({ "query": query, "variables": variables }))?;
        if let Some(message) = reply["errors"][0]["message"].as_str() {
            return Err(Error::other(message));
        }
        Ok(reply["data"].take())
    }

    fn send(&self, method: &str, url: &str, body: &Value) -> Result<Value, Error> {
        let request = ureq::http::Request::builder()
            .method(method)
            .uri(url)
            .header("accept", "application/vnd.github+json")
            .header("x-github-api-version", "2022-11-28")
            .header("authorization", format!("Bearer {}", self.token))
            .header("content-type", "application/json");
        let request = request.body(body.to_string()).map_err(|e| Error::other(e.to_string()))?;
        let mut response = agent().run(request).map_err(network)?;
        let status = response.status().as_u16();
        let text = response.body_mut().with_config().limit(32 * 1024 * 1024).read_to_string().map_err(network)?;
        if !(200..300).contains(&status) {
            if status == 401 {
                forget(&self.host);
            }
            return Err(Error { status: Some(status), message: refusal(&text, status) });
        }
        if text.trim().is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_str(&text).map_err(|e| Error::other(format!("GitHub's answer isn't JSON: {e}")))
    }
}

fn agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        use ureq::tls::{RootCerts, TlsConfig};
        ureq::Agent::config_builder()
            .tls_config(TlsConfig::builder().root_certs(RootCerts::PlatformVerifier).build())
            .http_status_as_error(false)
            .allow_non_standard_methods(true)
            .timeout_connect(Some(Duration::from_secs(15)))
            .timeout_global(Some(Duration::from_secs(60)))
            .user_agent(format!("Kuana/{}", env!("CARGO_PKG_VERSION")))
            .build()
            .into()
    })
}

fn network(err: ureq::Error) -> Error {
    Error::other(match &err {
        ureq::Error::Timeout(_) => "GitHub didn't answer in time".to_string(),
        ureq::Error::HostNotFound => "Couldn't find GitHub's server (offline?)".to_string(),
        other => format!("Couldn't reach GitHub: {other}"),
    })
}

/// What GitHub said was wrong: its message, and each field's when it lists them.
fn refusal(body: &str, status: u16) -> String {
    let json: Value = serde_json::from_str(body).unwrap_or_default();
    let Some(message) = json["message"].as_str() else { return format!("GitHub answered with an error {status}") };
    let details: Vec<&str> =
        json["errors"].as_array().into_iter().flatten().filter_map(|e| e.as_str().or_else(|| e["message"].as_str())).collect();
    if details.is_empty() { message.to_string() } else { format!("{message}: {}", details.join("; ")) }
}

/// A GitHub that answers what a test tells it to.
#[cfg(test)]
pub mod fake {
    use std::{
        io::{BufRead, BufReader, Read, Write},
        net::TcpListener,
        sync::{Arc, Mutex},
    };

    use serde_json::Value;

    #[derive(Clone, Debug, PartialEq)]
    pub struct Request {
        pub method: String,
        /// With its query.
        pub path: String,
        pub body: Value,
    }

    pub struct Server {
        pub url: String,
        requests: Arc<Mutex<Vec<Request>>>,
    }

    impl Server {
        /// Answers each request with `answer`'s status and JSON.
        pub fn new(answer: impl Fn(&Request) -> (u16, Value) + Send + 'static) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            let requests = Arc::new(Mutex::new(Vec::new()));
            let seen = requests.clone();
            std::thread::spawn(move || {
                for stream in listener.incoming() {
                    let Ok(mut stream) = stream else { return };
                    let mut reader = BufReader::new(stream.try_clone().unwrap());
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 {
                        continue;
                    }
                    let mut words = line.split_whitespace().map(str::to_string);
                    let (method, path) = (words.next().unwrap_or_default(), words.next().unwrap_or_default());
                    let mut length = 0;
                    loop {
                        let mut header = String::new();
                        if reader.read_line(&mut header).unwrap_or(0) == 0 || header.trim().is_empty() {
                            break;
                        }
                        if let Some(value) = header.to_ascii_lowercase().strip_prefix("content-length:") {
                            length = value.trim().parse().unwrap_or(0);
                        }
                    }
                    let mut body = vec![0; length];
                    let _ = reader.read_exact(&mut body);
                    let request = Request { method, path, body: serde_json::from_slice(&body).unwrap_or_default() };
                    let (status, json) = answer(&request);
                    seen.lock().unwrap().push(request);
                    let json = json.to_string();
                    let _ = write!(
                        stream,
                        "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{json}",
                        json.len()
                    );
                }
            });
            Server { url, requests }
        }

        pub fn client(&self) -> super::Client {
            super::Client::at(&self.url)
        }

        pub fn requests(&self) -> Vec<Request> {
            self.requests.lock().unwrap().clone()
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn repositories_from_remotes() {
        let repo = |url: &str| RepoId::from_remote(url).map(|r| format!("{} {}", r.host, r.label()));
        assert_eq!(repo("git@github.com:o/r.git").as_deref(), Some("github.com o/r"));
        assert_eq!(repo("https://user:tok@github.com/o/r").as_deref(), Some("github.com o/r"));
        assert_eq!(repo("ssh://git@ssh.github.com:443/o/r.git").as_deref(), Some("github.com o/r"));
        assert_eq!(repo("https://git.corp.example/o/r.git").as_deref(), Some("git.corp.example o/r"));
        assert_eq!(repo("https://gitlab.com/group/sub/r"), None);
        assert_eq!(repo("https://github.com/o"), None);
        assert_eq!(repo("https://github.com/o/r?x=1"), None);
    }

    #[test]
    fn a_host_without_a_sign_in_is_asked_once() {
        let asked = std::cell::Cell::new(0);
        let look = |found: bool| {
            has_token_by("gitlab.example", |_| {
                asked.set(asked.get() + 1);
                found
            })
        };
        assert!(!look(false) && !look(false));
        assert_eq!(asked.get(), 1);
        // Signing in looks again.
        forget("gitlab.example");
        assert!(look(true) && look(true));
        assert_eq!(asked.get(), 3);
    }

    #[test]
    fn requests_and_refusals() {
        let server = fake::Server::new(|r| match r.path.as_str() {
            "/ok" => (200, json!({ "n": 1 })),
            "/graphql" if r.body["query"] == "bad" => (200, json!({ "errors": [{ "message": "no such field" }] })),
            "/graphql" => (200, json!({ "data": { "x": r.body["variables"]["x"] } })),
            _ => (422, json!({ "message": "Validation Failed", "errors": [{ "message": "line is wrong" }] })),
        });
        let client = server.client();
        assert_eq!(client.write("POST", "/ok", &json!({})).unwrap()["n"], 1);
        assert_eq!(client.graphql("q", json!({ "x": 2 })).unwrap()["x"], 2);
        assert_eq!(client.graphql("bad", json!({})).unwrap_err().message, "no such field");
        let err = client.write("POST", "/no", &json!({ "a": 1 })).unwrap_err();
        assert_eq!((err.status, err.message.as_str()), (Some(422), "Validation Failed: line is wrong"));
        assert_eq!(server.requests().last().unwrap().body, json!({ "a": 1 }));
    }
}
