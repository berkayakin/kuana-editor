//! Fill-in-the-middle: tab completion from models trained for it, which take
//! the code before and after the caret and write what goes between, faster and
//! closer to the code than a chat model asked to ([`tasks::completion`], what
//! every other model gets).
//!
//! Whether the chosen model can is asked where the provider says (Ollama's
//! and Mistral's model capabilities) and tried where it doesn't (DeepSeek);
//! the answer is kept per endpoint and model until Kuana quits. OpenAI-style
//! `/completions` of other servers isn't tried: many take `suffix` and ignore
//! it, so a wrong suggestion would be the only sign.

use std::{
    collections::HashMap,
    ops::ControlFlow,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

use futures::channel::oneshot;
use serde_json::{Value, json};

use super::{
    Choice, StreamEvent, http,
    http::HttpError,
    providers::Endpoint,
    sse, stream,
    tasks::{self, CompletionContext},
};

/// The most a suggestion may take, in tokens and in lines.
const MAX_TOKENS: u32 = 256;
const MAX_LINES: usize = 15;

/// An API that fills in the middle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Api {
    /// `/api/generate` with a `suffix`, for models with the `insert` capability.
    Ollama,
    /// `/v1/fim/completions`, for models with the `completion_fim` capability.
    Mistral,
    /// `/beta/completions`; nothing says which models, so a refusal does.
    DeepSeek,
}

impl Api {
    fn of(endpoint: &Endpoint) -> Option<Api> {
        match endpoint.provider.id {
            "ollama" => Some(Api::Ollama),
            "mistral" => Some(Api::Mistral),
            "deepseek" => Some(Api::DeepSeek),
            _ => None,
        }
    }

    /// Where it is, beside the endpoint's chat API: always on the server the
    /// settings name, since the key goes along.
    fn url(self, endpoint: &Endpoint) -> String {
        match self {
            Api::Ollama => format!("{}/api/generate", root(&endpoint.url)),
            Api::Mistral => format!("{}/fim/completions", endpoint.url),
            Api::DeepSeek => format!("{}/beta/completions", root(&endpoint.url)),
        }
    }

    /// `rest_of_line`: whether the caret's line goes on after it, so only one
    /// line fits.
    fn body(self, model: &str, before: &str, after: &str, rest_of_line: bool) -> Value {
        match self {
            // Without a suffix Ollama takes the prompt for a chat message, so
            // a file's end counts as an empty line. No `stop`: it would
            // replace the model's own; `Taken` stops it instead.
            Api::Ollama => json!({
                "model": model,
                "prompt": before,
                "suffix": if after.is_empty() { "\n" } else { after },
                "stream": true,
                "options": { "temperature": 0, "num_predict": MAX_TOKENS },
            }),
            Api::Mistral | Api::DeepSeek => {
                let mut body = json!({
                    "model": model,
                    "prompt": before,
                    "suffix": after,
                    "max_tokens": MAX_TOKENS,
                    "temperature": 0,
                    "stream": true,
                });
                if rest_of_line {
                    body["stop"] = json!(["\n"]);
                }
                body
            }
        }
    }

    /// A chunk's text, and whether the reply was cut at `MAX_TOKENS`.
    fn chunk(self, value: &Value) -> (String, bool) {
        let choice = &value["choices"][0];
        let (text, reason) = match self {
            Api::Ollama => (&value["response"], &value["done_reason"]),
            Api::Mistral => (&choice["delta"]["content"], &choice["finish_reason"]),
            Api::DeepSeek => (&choice["text"], &choice["finish_reason"]),
        };
        let text = match text {
            // Mistral's content may come in typed parts.
            Value::Array(parts) => parts.iter().filter_map(|p| p["text"].as_str()).collect(),
            text => text.as_str().unwrap_or_default().to_string(),
        };
        (text, reason.as_str().is_some_and(|r| r == "length" || r == "model_length"))
    }
}

/// An endpoint's URL without its API version.
fn root(url: &str) -> &str {
    let url = url.trim_end_matches('/');
    url.strip_suffix("/v1").or_else(|| url.strip_suffix("/beta")).unwrap_or(url)
}

/// Whether models fill in the middle, by endpoint and model, as learned so far.
static KNOWN: Mutex<Option<HashMap<(String, String), bool>>> = Mutex::new(None);

fn known(endpoint: &Endpoint, model: &str) -> Option<bool> {
    let known = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    known.as_ref()?.get(&(endpoint.url.clone(), model.to_string())).copied()
}

fn remember(endpoint: &Endpoint, model: &str, fills: bool) {
    let mut known = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    known.get_or_insert_with(HashMap::new).insert((endpoint.url.clone(), model.to_string()), fills);
}

/// The API to ask, if the model fills in the middle. Blocking: the first
/// time, it asks the provider.
fn api_for(endpoint: &Endpoint, model: &str) -> Option<Api> {
    let api = Api::of(endpoint)?;
    if let Some(fills) = known(endpoint, model) {
        return fills.then_some(api);
    }
    let headers = endpoint.headers().ok()?;
    let answer = match api {
        Api::Ollama => {
            let body = json!({ "model": model }).to_string().into_bytes();
            http::post_json_reply(&format!("{}/api/show", root(&endpoint.url)), &headers, "application/json", body)
                .map(|reply| reply["capabilities"].as_array().is_some_and(|c| c.iter().any(|c| c == "insert")))
        }
        Api::Mistral => http::get_json(&format!("{}/models", endpoint.url), &headers).map(|reply| mistral_fills(&reply, model)),
        // The first request finds out (`refused`).
        Api::DeepSeek => return Some(api),
    };
    let fills = match answer {
        Ok(fills) => fills,
        // A proxy with the chat API alone. (A model that isn't installed yet
        // is a 404 too, naming it: that may change.)
        Err(err) if refused(&err) && !err.message.contains(model) => false,
        // Offline, a refused key…: the next suggestion asks again.
        Err(_) => return None,
    };
    remember(endpoint, model, fills);
    fills.then_some(api)
}

/// Whether Mistral's list of models says `model` (its id or an alias) fills
/// in the middle.
fn mistral_fills(models: &Value, model: &str) -> bool {
    let list = models["data"].as_array().or_else(|| models.as_array());
    list.into_iter().flatten().any(|m| {
        let named = m["id"] == model || m["aliases"].as_array().is_some_and(|a| a.iter().any(|a| a == model));
        named && m["capabilities"]["completion_fim"] == true
    })
}

/// Whether an answer says the request itself isn't supported here, as opposed
/// to a refused key, a limit or a server in trouble.
fn refused(err: &HttpError) -> bool {
    matches!(err.status, Some(400 | 404 | 405 | 422 | 501))
}

/// A suggestion as it's read: it stops the reply once there's no more to use.
struct Taken<'a> {
    text: String,
    /// The caret's line goes on: one line only.
    rest_of_line: bool,
    /// The first line with text under the caret's: a reply that reaches it
    /// writes on into what's already there.
    next: Option<&'a str>,
    /// The reply was cut at its token limit.
    cut: bool,
}

impl<'a> Taken<'a> {
    fn new(context: &CompletionContext<'a>) -> Self {
        let next = context.after.split('\n').skip(1).map(str::trim_end).find(|l| !l.is_empty());
        Taken { text: String::new(), rest_of_line: !context.rest().trim().is_empty(), next, cut: false }
    }

    /// Adds a chunk; `Break` when what's there is all that will be used.
    fn push(&mut self, chunk: &str) -> ControlFlow<()> {
        self.text.push_str(chunk);
        // Only whole lines count: the last one may still grow.
        let whole = self.text.matches('\n').count();
        let line_done = self.rest_of_line && whole > 0;
        if line_done || whole >= MAX_LINES || self.repeats_at(whole).is_some() { ControlFlow::Break(()) } else { ControlFlow::Continue(()) }
    }

    /// The byte where the reply starts to write `next` again, among its first
    /// `lines` lines (not the caret's own).
    fn repeats_at(&self, lines: usize) -> Option<usize> {
        let next = self.next?;
        let mut at = 0;
        for (ix, line) in self.text.split('\n').enumerate().take(lines) {
            if ix > 0 && line.trim_end() == next {
                return Some(at);
            }
            at += line.len() + 1;
        }
        None
    }

    fn finish(mut self) -> String {
        if let Some(at) = self.repeats_at(usize::MAX) {
            self.text.truncate(at);
        }
        let mut lines: Vec<&str> = self.text.split('\n').collect();
        // Cut at the token limit, its last line is likely half a line.
        if self.cut && lines.len() > 1 {
            lines.pop();
        }
        lines.truncate(MAX_LINES);
        lines.join("\n")
    }
}

/// Asks `api` for the text at the caret.
fn fill(api: Api, choice: &Choice, context: &CompletionContext, stop: &AtomicBool) -> Result<String, HttpError> {
    let failed = |message: String| HttpError { status: None, message, retry_after: None };
    let mut taken = Taken::new(context);
    let headers = choice.endpoint.headers().map_err(failed)?;
    let (before, after) = context.sent();
    let body = api.body(&choice.model, before, after, taken.rest_of_line);
    let mut parser = sse::Parser::default();
    let mut error = None;
    let mut read = |data: &str| {
        let Ok(value) = serde_json::from_str::<Value>(data) else { return ControlFlow::Continue(()) };
        if value.get("error").is_some_and(|e| !e.is_null()) {
            error = Some(http::error_message(data, 0));
            return ControlFlow::Break(());
        }
        let (text, cut) = api.chunk(&value);
        taken.cut |= cut;
        taken.push(&text)
    };
    let mut done = false;
    http::post_lines(&api.url(&choice.endpoint), &headers, &body, |line| {
        if stop.load(Ordering::Relaxed) {
            done = true;
        } else if api == Api::Ollama {
            // A JSON object per line.
            done = read(line).is_break();
        } else if let Some(event) = parser.line(line) {
            done = read(&event.data).is_break();
        }
        !done
    })?;
    if !done && let Some(event) = parser.finish() {
        let _ = read(&event.data);
    }
    match error {
        Some(message) => Err(failed(message)),
        None => Ok(taken.finish()),
    }
}

/// The ghost text for `context`: filled in by a model that can, else written
/// by the chat model. None for nothing to suggest, or a failure (the next
/// edit asks again). Blocking.
fn complete(choice: &Choice, context: &CompletionContext, stop: &AtomicBool) -> Option<String> {
    let stopped = || stop.load(Ordering::Relaxed);
    if let Some(api) = api_for(&choice.endpoint, &choice.model) {
        if stopped() {
            return None;
        }
        match fill(api, choice, context, stop) {
            Ok(text) => {
                remember(&choice.endpoint, &choice.model, true);
                return tasks::fit_completion(&text, context.rest());
            }
            // Not this model or server: chat from now on.
            Err(err) if refused(&err) => remember(&choice.endpoint, &choice.model, false),
            Err(_) => return None,
        }
    }
    if stopped() {
        return None;
    }
    let mut reply = String::new();
    let mut failed = false;
    let request = choice.fill_in(tasks::completion(context));
    let result = stream::run(&choice.endpoint, &request, stop, &mut |event| {
        match event {
            StreamEvent::Text { text, .. } => reply.push_str(&text),
            StreamEvent::Error(_) => failed = true,
            _ => {}
        }
        !failed && !stop.load(Ordering::Relaxed)
    });
    if result.is_err() || failed || stop.load(Ordering::Relaxed) {
        return None;
    }
    tasks::completion_text(&reply, context.rest())
}

/// What's before and after the caret, and the file it's in (its name only).
pub struct Prompt {
    pub file: String,
    pub language: &'static str,
    pub before: String,
    pub after: String,
}

/// Stops the request when what waits for it is dropped.
struct StopOnDrop(Arc<AtomicBool>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// Asks the chosen model what goes at the caret, on a thread of its own:
/// ghost text ready to show, None when there's none. Dropping the future
/// stops the request.
pub async fn suggest(choice: Choice, prompt: Prompt) -> Option<String> {
    let (tx, rx) = oneshot::channel();
    let stop = StopOnDrop(Arc::default());
    let flag = stop.0.clone();
    std::thread::Builder::new()
        .name("ai completion".into())
        .spawn(move || {
            let context = CompletionContext { path: &prompt.file, language: prompt.language, before: &prompt.before, after: &prompt.after };
            let _ = tx.send(complete(&choice, &context, &flag));
        })
        .ok()?;
    rx.await.ok().flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::{providers, stream::test_server};

    /// `url` is a test server's, so its answers are its own in the cache.
    fn choice(provider: &str, url: &str, model: &str) -> Choice {
        let endpoint = Endpoint { provider: providers::info(provider).unwrap(), url: url.into(), key: Some("test-key".into()) };
        Choice { endpoint, model: model.into(), effort: None }
    }

    fn at_caret<'a>(before: &'a str, after: &'a str) -> CompletionContext<'a> {
        CompletionContext { path: "a.rs", language: "Rust", before, after }
    }

    fn ask(choice: &Choice, context: &CompletionContext) -> Option<String> {
        complete(choice, context, &AtomicBool::new(false))
    }

    fn json_reply(value: Value) -> (u16, &'static str, String) {
        (200, "application/json", value.to_string())
    }

    fn sse_reply(chunks: &[Value]) -> (u16, &'static str, String) {
        let body: String = chunks.iter().map(|c| format!("data: {c}\n\n")).chain(["data: [DONE]\n\n".to_string()]).collect();
        (200, "text/event-stream", body)
    }

    fn chat_reply(text: &str) -> (u16, &'static str, String) {
        sse_reply(&[json!({ "choices": [{ "delta": { "content": text }, "finish_reason": "stop" }] })])
    }

    /// The first line and the JSON body of each request a server got.
    fn seen(server: &test_server::Server) -> Vec<(String, Value)> {
        let requests = server.requests.lock().unwrap();
        requests.iter().map(|(head, body)| (head.lines().next().unwrap_or_default().to_string(), serde_json::from_str(body).unwrap_or_default())).collect()
    }

    #[test]
    fn ollama_fills_with_models_that_insert() {
        let line = |v: Value| format!("{v}\n");
        let body = line(json!({ "response": "a + ", "done": false })) + &line(json!({ "response": "b", "done": false })) + &line(json!({ "response": "", "done": true, "done_reason": "stop" }));
        let server = test_server::start(vec![json_reply(json!({ "capabilities": ["completion", "insert"] })), (200, "application/x-ndjson", body.clone()), (200, "application/x-ndjson", body)]);
        let choice = choice("ollama", &format!("{}/v1", server.url), "qwen-coder");
        assert_eq!(ask(&choice, &at_caret("let c = ", ";\n")).as_deref(), Some("a + b"));
        // The model's abilities are asked for once; a file's end still has a suffix.
        assert_eq!(ask(&choice, &at_caret("let c = ", "")).as_deref(), Some("a + b"));
        let seen = seen(&server);
        assert_eq!(seen.iter().map(|(l, _)| l.as_str()).collect::<Vec<_>>(), ["POST /api/show HTTP/1.1", "POST /api/generate HTTP/1.1", "POST /api/generate HTTP/1.1"]);
        assert_eq!(seen[0].1["model"], "qwen-coder");
        assert_eq!((&seen[1].1["prompt"], &seen[1].1["suffix"]), (&json!("let c = "), &json!(";\n")));
        assert!(seen[1].1["options"].get("stop").is_none());
        assert_eq!(seen[2].1["suffix"], "\n");
    }

    #[test]
    fn a_model_that_cannot_insert_chats() {
        let server = test_server::start(vec![json_reply(json!({ "capabilities": ["completion", "tools"] })), chat_reply("1;"), chat_reply("2;")]);
        let choice = choice("ollama", &format!("{}/v1", server.url), "llama");
        assert_eq!(ask(&choice, &at_caret("let c = ", ";\n")).as_deref(), Some("1"));
        assert_eq!(ask(&choice, &at_caret("let c = ", ";\n")).as_deref(), Some("2"));
        let lines: Vec<_> = seen(&server).into_iter().map(|(l, _)| l).collect();
        assert_eq!(lines, ["POST /api/show HTTP/1.1", "POST /v1/chat/completions HTTP/1.1", "POST /v1/chat/completions HTTP/1.1"]);
    }

    #[test]
    fn mistral_fills_with_the_models_its_list_names() {
        let models = json!({ "data": [
            { "id": "codestral-2508", "aliases": ["codestral-latest"], "capabilities": { "completion_fim": true } },
            { "id": "mistral-large", "aliases": [], "capabilities": { "completion_fim": false } },
        ] });
        assert!(mistral_fills(&models, "codestral-2508") && !mistral_fills(&models, "mistral-large") && !mistral_fills(&models, "gone"));
        let chunk = |text: Value| json!({ "choices": [{ "delta": { "content": text }, "finish_reason": null }] });
        let server = test_server::start(vec![json_reply(models), sse_reply(&[chunk(json!("x")), chunk(json!([{ "type": "text", "text": " * 2" }]))])]);
        let choice = choice("mistral", &format!("{}/v1", server.url), "codestral-latest");
        assert_eq!(ask(&choice, &at_caret("f(", ");\n")).as_deref(), Some("x * 2"));
        let seen = seen(&server);
        assert_eq!(seen[0].0, "GET /v1/models HTTP/1.1");
        assert_eq!(seen[1].0, "POST /v1/fim/completions HTTP/1.1");
        assert_eq!(seen[1].1, json!({ "model": "codestral-latest", "prompt": "f(", "suffix": ");\n", "max_tokens": MAX_TOKENS, "temperature": 0, "stream": true, "stop": ["\n"] }));
        assert!(server.requests.lock().unwrap()[1].0.to_lowercase().contains("authorization: bearer test-key"));
    }

    #[test]
    fn deepseek_is_tried_and_a_refusal_remembered() {
        let server = test_server::start(vec![
            sse_reply(&[json!({ "choices": [{ "text": "\n    b", "finish_reason": null }] }), json!({ "choices": [{ "text": "", "finish_reason": "stop" }] })]),
            // Out of balance isn't "can't": nothing now, no other request.
            (402, "application/json", json!({ "error": { "message": "Insufficient Balance" } }).to_string()),
            (400, "application/json", json!({ "error": { "message": "Model Not Exist" } }).to_string()),
            chat_reply("chat"),
            chat_reply("chat"),
        ]);
        let choice = choice("deepseek", &format!("{}/v1", server.url), "deepseek-flash");
        let context = at_caret("fn a() {", "\n}\n");
        // A line break it starts with stays.
        assert_eq!(ask(&choice, &context).as_deref(), Some("\n    b"));
        assert_eq!(ask(&choice, &context), None);
        assert_eq!(ask(&choice, &context).as_deref(), Some("chat"));
        assert_eq!(ask(&choice, &context).as_deref(), Some("chat"));
        let seen = seen(&server);
        let paths: Vec<_> = seen.iter().map(|(l, _)| l.split(' ').nth(1).unwrap()).collect();
        assert_eq!(paths, ["/beta/completions", "/beta/completions", "/beta/completions", "/v1/chat/completions", "/v1/chat/completions"]);
        assert!(seen[0].1.get("stop").is_none(), "several lines fit at a line's end");
    }

    #[test]
    fn what_cannot_be_told_now_is_asked_again() {
        let missing = (404, "application/json", json!({ "error": "model 'new' not found" }).to_string());
        let server = test_server::start(vec![missing, chat_reply("chat"), json_reply(json!({ "capabilities": ["insert"] })), (200, "application/x-ndjson", "{\"response\":\"fim\",\"done\":true}\n".into())]);
        let choice = choice("ollama", &server.url, "new");
        assert_eq!(ask(&choice, &at_caret("x", "")).as_deref(), Some("chat"));
        assert_eq!(ask(&choice, &at_caret("x", "")).as_deref(), Some("fim"));
        // Providers without such an API are never asked.
        assert_eq!(api_for(&super::tests::choice("openai", "http://127.0.0.1:1", "m").endpoint, "m"), None);
    }

    #[test]
    fn a_stopped_request_goes_nowhere() {
        let server = test_server::start(vec![]);
        assert_eq!(complete(&choice("deepseek", &server.url, "m"), &at_caret("x", ""), &AtomicBool::new(true)), None);
        assert!(server.requests.lock().unwrap().is_empty());
    }

    #[test]
    fn replies_stop_where_they_stop_helping() {
        let take = |after: &str, chunks: &[&str], cut: bool| {
            let mut taken = Taken::new(&at_caret("", after));
            let stopped = chunks.iter().position(|c| taken.push(c).is_break());
            taken.cut = cut;
            (stopped, taken.finish())
        };
        // One line where the caret's line goes on.
        assert_eq!(take(");\n", &["a", "\nb", "c"], false).0, Some(1));
        // What's under the caret already isn't written again, whole lines only.
        assert_eq!(take("\n}\n", &["\n    x\n", "}", "\n", "more"], false), (Some(2), "\n    x\n".into()));
        assert_eq!(take("\n}\n", &["\n    x\n", "}"], false), (None, "\n    x\n".into()));
        // The same bracket further in is another one.
        assert_eq!(take("\n}\n", &["\n    }\n    y"], false), (None, "\n    }\n    y".into()));
        // At most so many lines, and no half line at the token limit.
        assert_eq!(take("", &["x\n".repeat(40).as_str()], false).1.lines().count(), MAX_LINES);
        assert_eq!(take("", &["a\nb = so"], true), (None, "a".into()));
        assert_eq!(take("", &["a = so"], true), (None, "a = so".into()));
    }

    #[test]
    fn urls_stay_on_the_endpoints_server() {
        let url = |provider: &str, url: Option<&str>| {
            let endpoint = Endpoint::of(provider, url).unwrap();
            Api::of(&endpoint).unwrap().url(&endpoint)
        };
        assert_eq!(url("ollama", Some("http://gpu:11434/v1/")), "http://gpu:11434/api/generate");
        assert_eq!(url("mistral", None), "https://api.mistral.ai/v1/fim/completions");
        assert_eq!(url("deepseek", None), "https://api.deepseek.com/beta/completions");
        assert_eq!(url("deepseek", Some("https://proxy.example/beta")), "https://proxy.example/beta/completions");
    }
}
