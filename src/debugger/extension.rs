//! Debug adapters an extension's code provides. Extensions' code is Zed's
//! extension API, which `extensions::wasm` runs; this module asks it in
//! Kuana's own terms ([`Code`]) and turns a debug target into a started
//! adapter and its first request ([`plan`], then [`Plan::finish`]).
//!
//! An extension's language names its debuggers (`debuggers` in its
//! config); its manifest declares the adapters its code starts
//! (`[debug_adapters.<id>]` without a `command`) and its locators
//! (`[debug_locators.<id>]`), which turn a task such as `dotnet run` into a
//! build and the program it made.

use std::{
    path::{Path, PathBuf},
    sync::RwLock,
};

use futures::future::BoxFuture;
use serde_json::Value;

use super::launch::Adapter;
use crate::run::DebugSpec;

/// A command, as a language's `tasks.json` runs it and a locator reads it.
#[derive(Clone, Debug, PartialEq)]
pub struct Task {
    pub label: String,
    pub program: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub cwd: PathBuf,
}

/// What to debug, before an adapter's code makes it a configuration.
#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    Launch { program: String, args: Vec<String>, cwd: Option<PathBuf>, env: Vec<(String, String)> },
    Attach { pid: u32 },
}

/// What the code makes of a task or a request: maybe a build to run first,
/// and the adapter's configuration.
#[derive(Clone, Debug, PartialEq)]
pub struct Scenario {
    pub build: Option<BuildStep>,
    pub config: Value,
}

#[derive(Clone, Debug, PartialEq)]
pub enum BuildStep {
    /// A command to run; then `locator` reads what it built.
    Task { task: Task, locator: Option<String> },
    /// Another task, by its label: Kuana has no tasks to look up by name.
    Named(String),
}

/// How the code starts its adapter, and what to send it.
#[derive(Clone, Debug, PartialEq)]
pub struct Binary {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub cwd: Option<PathBuf>,
    /// It listens on this port of this computer (else it talks over stdio).
    pub port: Option<u16>,
    /// `launch` or `attach`.
    pub request: &'static str,
    pub arguments: Value,
}

/// What an extension's code answers about debugging; `root` is the project
/// it's asked for. `extensions::wasm` answers for real extensions.
pub trait Code: Send + Sync + std::fmt::Debug {
    /// The extension's name, for messages.
    fn name(&self) -> &str;
    /// How to start `adapter` for `config`; `user_path` is the user's own
    /// copy of it (`dap.<adapter>.binary`), which the code may take.
    fn binary(&self, adapter: &str, label: &str, config: &Value, user_path: Option<&str>, root: &Path) -> BoxFuture<'static, Result<Binary, String>>;
    /// `adapter`'s configuration for `request`.
    fn scenario_for(&self, adapter: &str, label: &str, request: &Request, root: &Path) -> BoxFuture<'static, Result<Scenario, String>>;
    /// What `locator` makes of `task`, for `adapter`; None when it isn't a
    /// task the locator knows.
    fn scenario_for_task(&self, locator: &str, task: &Task, adapter: &str, root: &Path) -> BoxFuture<'static, Result<Option<Scenario>, String>>;
    /// What to launch, once the build `task` from `locator`'s scenario ran.
    fn locate(&self, locator: &str, task: &Task, root: &Path) -> BoxFuture<'static, Result<Request, String>>;
}

/// Installed extensions' adapters and locators, by name, in the order
/// extensions load: (name, its extension's code).
#[derive(Default)]
struct Registry {
    adapters: Vec<(&'static str, &'static dyn Code)>,
    locators: Vec<(&'static str, &'static dyn Code)>,
}

static REGISTRY: RwLock<Registry> = RwLock::new(Registry { adapters: Vec::new(), locators: Vec::new() });

/// Replaces the adapters and locators extensions' code provides (after
/// extensions reload).
pub fn set(adapters: Vec<(&'static str, &'static dyn Code)>, locators: Vec<(&'static str, &'static dyn Code)>) {
    *REGISTRY.write().unwrap_or_else(|e| e.into_inner()) = Registry { adapters, locators };
}

/// The adapter called `name`, with the code that starts it.
fn adapter(name: &str) -> Option<(&'static str, &'static dyn Code)> {
    REGISTRY.read().unwrap_or_else(|e| e.into_inner()).adapters.iter().find(|(id, _)| *id == name).copied()
}

/// Of a language's `debuggers`, the one to debug its tasks with: the first
/// that extensions' code starts, when there are locators to make tasks
/// something to launch. Locators aren't asked here, since the extension may
/// be busy for minutes (downloading a language server): a task none of them
/// takes fails when it starts.
pub fn task_debugger(debuggers: &[&'static str]) -> Option<&'static str> {
    let registry = REGISTRY.read().unwrap_or_else(|e| e.into_inner());
    if registry.locators.is_empty() {
        return None;
    }
    debuggers.iter().copied().find(|name| registry.adapters.iter().any(|(id, _)| id == name))
}

/// The adapters extensions' code starts, with their extensions' names, for
/// Attach to Process.
pub fn adapters() -> Vec<(&'static str, String)> {
    REGISTRY.read().unwrap_or_else(|e| e.into_inner()).adapters.iter().map(|(id, code)| (*id, code.name().to_string())).collect()
}

/// A debug target for an adapter from extensions' code: what's left to do
/// once its build (if any) has run.
pub struct Plan {
    adapter: &'static str,
    code: &'static dyn Code,
    label: String,
    root: PathBuf,
    /// A command to run first, in the Debug console.
    pub build: Option<Task>,
    then: Then,
}

enum Then {
    /// The configuration is ready.
    Start(Value),
    /// `locator` finds what the build made; the scenario's own config goes
    /// over the configuration the adapter's code makes of it.
    Locate { locator: String, build: Task, over: Value },
}

/// The plan for `spec`, if an extension's code provides its adapter (None:
/// a built-in adapter or one Kuana starts by its command). `label` names the
/// session, `cwd` is where it runs and `root` its project folder.
pub async fn plan(spec: &DebugSpec, label: &str, cwd: &Path, root: &Path) -> Option<Result<Plan, String>> {
    let (name, code, request) = match spec {
        DebugSpec::Config { adapter: name, request, .. } => {
            let (name, code) = adapter(name)?;
            (name, code, request.as_str())
        }
        DebugSpec::Task { adapter: name, .. } => {
            let Some((name, code)) = adapter(name) else { return Some(Err(gone(name))) };
            (name, code, "launch")
        }
        // lldb-dap is the user's choice of native code: Kuana starts it.
        DebugSpec::Attach { adapter: Some(name), .. } if name != "lldb-dap" => {
            let Some((name, code)) = adapter(name) else { return Some(Err(gone(name))) };
            (name, code, "attach")
        }
        _ => return None,
    };
    if crate::fs::is_remote(root) {
        return Some(Err(format!(
            "The {name} debugger comes from the {} extension, which runs on this computer: it can't debug a remote project yet",
            code.name()
        )));
    }
    let then = match spec {
        DebugSpec::Config { config, .. } => {
            // Kuana keeps `request` apart; the code reads it from the configuration.
            let mut config = config.clone();
            if let Value::Object(map) = &mut config {
                map.insert("request".into(), request.into());
            }
            Ok((None, Then::Start(config)))
        }
        DebugSpec::Task { program, args, .. } => {
            let task = Task { label: label.to_string(), program: program.clone(), args: args.clone(), env: Vec::new(), cwd: cwd.to_path_buf() };
            from_task(name, code, task, root).await
        }
        DebugSpec::Attach { pid, .. } => code.scenario_for(name, label, &Request::Attach { pid: *pid }, root).await.and_then(|scenario| ready(scenario, None)),
        _ => unreachable!("matched above"),
    };
    Some(then.map(|(build, then)| Plan { adapter: name, code, label: label.to_string(), root: root.to_path_buf(), build, then }))
}

/// Why a target naming `adapter` can't start: its extension went.
fn gone(adapter: &str) -> String {
    format!("No extension provides the {adapter} debugger anymore")
}

/// The first locator that takes `task` (its own extension's first), then
/// what its scenario says to do.
async fn from_task(adapter: &str, own: &'static dyn Code, task: Task, root: &Path) -> Result<(Option<Task>, Then), String> {
    let mut locators = REGISTRY.read().unwrap_or_else(|e| e.into_inner()).locators.clone();
    locators.sort_by_key(|(_, code)| !std::ptr::addr_eq(*code, own));
    for (locator, code) in locators {
        match code.scenario_for_task(locator, &task, adapter, root).await {
            Ok(Some(scenario)) => return ready(scenario, Some(&task)),
            Ok(None) => {}
            Err(err) => eprintln!("kuana: the {} extension's {locator} locator: {err}", code.name()),
        }
    }
    Err(format!("The {} extension can't debug “{}”", own.name(), task.label))
}

/// What a scenario leaves to do: a build, then a locator; or nothing.
fn ready(scenario: Scenario, task: Option<&Task>) -> Result<(Option<Task>, Then), String> {
    match scenario.build {
        None => Ok((None, Then::Start(scenario.config))),
        Some(BuildStep::Task { task: build, locator: None }) => Ok((Some(build), Then::Start(scenario.config))),
        Some(BuildStep::Task { task: build, locator: Some(locator) }) => {
            Ok((Some(build.clone()), Then::Locate { locator, build, over: scenario.config }))
        }
        Some(BuildStep::Named(name)) => {
            let what = task.map_or_else(String::new, |t| format!(" for “{}”", t.label));
            Err(format!("The debug configuration{what} builds with the task “{name}”, which Kuana can't run by name"))
        }
    }
}

impl Plan {
    /// The adapter to start and its first request, once the build ran.
    /// `user_path` is `dap.<adapter>.binary`.
    pub async fn finish(self, user_path: Option<&str>) -> Result<(Adapter, &'static str, Value), String> {
        let Plan { adapter, code, label, root, then, .. } = self;
        let config = match then {
            Then::Start(config) => config,
            Then::Locate { locator, build, over } => {
                let request = code.locate(&locator, &build, &root).await?;
                let mut config = code.scenario_for(adapter, &label, &request, &root).await?.config;
                crate::lsp::servers::merge(&mut config, &over);
                config
            }
        };
        let binary = code.binary(adapter, &label, &config, user_path, &root).await?;
        let started = Adapter { id: adapter, program: binary.program, args: binary.args, port: binary.port, env: binary.env, cwd: binary.cwd };
        Ok((started, binary.request, binary.arguments))
    }

    pub fn adapter(&self) -> &'static str {
        self.adapter
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::{FutureExt as _, executor::block_on};
    use serde_json::json;
    use std::sync::Mutex;

    /// An extension's code as the C# extension's behaves: a `dotnet` locator
    /// that takes `dotnet run`, and an adapter whose configuration is the
    /// launch request.
    #[derive(Debug, Default)]
    struct Fake {
        asked: Mutex<Vec<String>>,
    }

    impl Fake {
        fn note(&self, what: String) {
            self.asked.lock().unwrap().push(what);
        }
    }

    impl Code for Fake {
        fn name(&self) -> &str {
            "C#"
        }
        fn binary(&self, adapter: &str, _: &str, config: &Value, user_path: Option<&str>, _: &Path) -> BoxFuture<'static, Result<Binary, String>> {
            self.note(format!("binary {adapter}"));
            let request = if config["request"] == "attach" { "attach" } else { "launch" };
            let program = PathBuf::from(user_path.unwrap_or("/work/netcoredbg"));
            let binary = Binary { program, args: vec!["--interpreter=vscode".into()], env: Vec::new(), cwd: None, port: None, request, arguments: config.clone() };
            async move { Ok(binary) }.boxed()
        }
        fn scenario_for(&self, adapter: &str, _: &str, request: &Request, _: &Path) -> BoxFuture<'static, Result<Scenario, String>> {
            self.note(format!("scenario {adapter}"));
            let config = match request {
                Request::Launch { program, args, .. } => json!({ "request": "launch", "program": program, "args": args }),
                Request::Attach { pid } => json!({ "request": "attach", "processId": pid }),
            };
            async move { Ok(Scenario { build: None, config }) }.boxed()
        }
        fn scenario_for_task(&self, locator: &str, task: &Task, _: &str, _: &Path) -> BoxFuture<'static, Result<Option<Scenario>, String>> {
            self.note(format!("locator {locator} {}", task.program));
            let scenario = (task.program == "dotnet" && task.args.first().is_some_and(|a| a == "run")).then(|| Scenario {
                build: Some(BuildStep::Task {
                    task: Task { args: vec!["build".into()], ..task.clone() },
                    locator: Some(locator.to_string()),
                }),
                config: json!({ "args": ["--verbose"] }),
            });
            async move { Ok(scenario) }.boxed()
        }
        fn locate(&self, locator: &str, task: &Task, _: &Path) -> BoxFuture<'static, Result<Request, String>> {
            self.note(format!("locate {locator} {}", task.args.join(" ")));
            let request = Request::Launch { program: "/p/bin/App.dll".into(), args: Vec::new(), cwd: Some(task.cwd.clone()), env: Vec::new() };
            async move { Ok(request) }.boxed()
        }
    }

    fn installed() -> &'static Fake {
        let fake: &'static Fake = Box::leak(Box::default());
        set(vec![("netcoredbg", fake)], vec![("dotnet", fake)]);
        fake
    }

    fn task(args: &[&str]) -> DebugSpec {
        DebugSpec::Task { adapter: "netcoredbg".into(), program: "dotnet".into(), args: args.iter().map(|a| a.to_string()).collect() }
    }

    // One test: the registry is global.
    #[test]
    fn extensions_code_debugs_tasks_configurations_and_processes() {
        let fake = installed();
        let root = Path::new("/p");
        assert_eq!(task_debugger(&["CodeLLDB", "netcoredbg"]), Some("netcoredbg"));

        // A task: the locator's build, then what it located, with the
        // scenario's own config over the adapter's.
        let planned = block_on(plan(&task(&["run"]), "dotnet run", root, root)).unwrap().unwrap();
        assert_eq!(planned.build.as_ref().map(|b| b.args.clone()), Some(vec!["build".to_string()]));
        let (adapter, request, arguments) = block_on(planned.finish(None)).unwrap();
        assert_eq!((adapter.id, adapter.program, request), ("netcoredbg", PathBuf::from("/work/netcoredbg"), "launch"));
        assert_eq!(arguments, json!({ "request": "launch", "program": "/p/bin/App.dll", "args": ["--verbose"] }));
        assert_eq!(*fake.asked.lock().unwrap(), ["locator dotnet dotnet", "locate dotnet build", "scenario netcoredbg", "binary netcoredbg"]);

        // A task no locator takes.
        let refused = block_on(plan(&task(&["test"]), "dotnet test", root, root)).unwrap();
        assert_eq!(refused.err().as_deref(), Some("The C# extension can't debug “dotnet test”"));

        // A configuration as written, its request put back; the user's own adapter.
        let config = DebugSpec::Config { adapter: "netcoredbg".into(), request: "launch".into(), config: json!({ "program": "/p/a.dll" }) };
        let planned = block_on(plan(&config, "App", root, root)).unwrap().unwrap();
        assert!(planned.build.is_none());
        let (adapter, _, arguments) = block_on(planned.finish(Some("/opt/netcoredbg"))).unwrap();
        assert_eq!(adapter.program, PathBuf::from("/opt/netcoredbg"));
        assert_eq!(arguments, json!({ "program": "/p/a.dll", "request": "launch" }));

        // Attaching: the code makes the pid a configuration.
        let attach = DebugSpec::Attach { pid: 42, program: "/usr/bin/dotnet".into(), adapter: Some("netcoredbg".into()) };
        let (_, request, arguments) = block_on(block_on(plan(&attach, "dotnet (42)", root, root)).unwrap().unwrap().finish(None)).unwrap();
        assert_eq!((request, arguments), ("attach", json!({ "request": "attach", "processId": 42 })));

        // Adapters Kuana starts itself aren't planned here, native code included.
        let other = DebugSpec::Config { adapter: "lldb-dap".into(), request: "launch".into(), config: json!({}) };
        assert!(block_on(plan(&other, "x", root, root)).is_none());
        let native = DebugSpec::Attach { pid: 42, program: "/p/app".into(), adapter: Some("lldb-dap".into()) };
        assert!(block_on(plan(&native, "app (42)", root, root)).is_none());

        // A debugger whose extension went says so rather than attaching with another.
        let gone = DebugSpec::Attach { pid: 42, program: "/usr/bin/dotnet".into(), adapter: Some("vsdbg".into()) };
        let refused = block_on(plan(&gone, "dotnet (42)", root, root)).unwrap();
        assert_eq!(refused.err().as_deref(), Some("No extension provides the vsdbg debugger anymore"));

        set(Vec::new(), Vec::new());
        assert_eq!(task_debugger(&["netcoredbg"]), None);
    }
}
