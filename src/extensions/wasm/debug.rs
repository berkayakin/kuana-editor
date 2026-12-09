//! The debugger half of Zed's extension API: an extension's code asked for
//! its adapters and locators, answered in Kuana's own terms
//! (`debugger::extension`). Zed's records stay in this file.

use std::{
    net::Ipv4Addr,
    path::{Path, PathBuf},
};

use futures::{FutureExt as _, future::BoxFuture};
use serde_json::Value;

use super::{
    CallSettings, WasmExtension,
    zed::extension::dap::{
        AttachRequest, BuildTaskDefinition, BuildTaskDefinitionTemplatePayload, DebugAdapterBinary, DebugConfig, DebugRequest, DebugScenario,
        DebugTaskDefinition, LaunchRequest, StartDebuggingRequestArgumentsRequest, TaskTemplate, TcpArguments, TcpArgumentsTemplate,
    },
};
use crate::debugger::extension::{Binary, BuildStep, Code, Request, Scenario, Task};

/// An extension's code, for the debuggers and locators its manifest declares.
#[derive(Debug)]
pub struct WasmDebugger {
    pub extension: &'static WasmExtension,
    /// Its name, for messages ("C#").
    pub name: String,
}

impl Code for WasmDebugger {
    fn name(&self) -> &str {
        &self.name
    }

    fn binary(&self, adapter: &str, label: &str, config: &Value, user_path: Option<&str>, root: &Path) -> BoxFuture<'static, Result<Binary, String>> {
        let definition = DebugTaskDefinition { label: label.to_string(), adapter: adapter.to_string(), config: config.to_string(), tcp_connection: None };
        let (adapter, user_path, root) = (adapter.to_string(), user_path.map(str::to_string), root.to_path_buf());
        self.extension
            .run(move |extension, instance| {
                let binary = extension
                    .call(instance, &root, &CallSettings::default(), &|e, store, project| {
                        e.call_get_dap_binary(store, &adapter, &definition, user_path.as_deref(), project)
                    })?
                    .map_err(|err| format!("{adapter}: {err}"))?;
                let work = super::work_dir(&extension.id)?;
                binary_of(binary, &work).map_err(|err| format!("{adapter}: {err}"))
            })
            .boxed()
    }

    fn scenario_for(&self, adapter: &str, label: &str, request: &Request, root: &Path) -> BoxFuture<'static, Result<Scenario, String>> {
        let config = DebugConfig { label: label.to_string(), adapter: adapter.to_string(), request: debug_request(request), stop_on_entry: None };
        let (adapter, root) = (adapter.to_string(), root.to_path_buf());
        self.extension
            .run(move |extension, instance| {
                let scenario = extension
                    .call(instance, &root, &CallSettings::default(), &|e, store, _| e.call_dap_config_to_scenario(store, &config))?
                    .map_err(|err| format!("{adapter}: {err}"))?;
                scenario_of(scenario, &root)
            })
            .boxed()
    }

    fn scenario_for_task(&self, locator: &str, task: &Task, adapter: &str, root: &Path) -> BoxFuture<'static, Result<Option<Scenario>, String>> {
        let (template, label) = (task_template(task), task.label.clone());
        let (locator, adapter, root) = (locator.to_string(), adapter.to_string(), root.to_path_buf());
        self.extension
            .run(move |extension, instance| {
                let scenario = extension.call(instance, &root, &CallSettings::default(), &|e, store, _| {
                    e.call_dap_locator_create_scenario(store, &locator, &template, &label, &adapter)
                })?;
                scenario.map(|scenario| scenario_of(scenario, &root)).transpose()
            })
            .boxed()
    }

    fn locate(&self, locator: &str, task: &Task, root: &Path) -> BoxFuture<'static, Result<Request, String>> {
        let (template, locator, root) = (task_template(task), locator.to_string(), root.to_path_buf());
        self.extension
            .run(move |extension, instance| {
                let request = extension
                    .call(instance, &root, &CallSettings::default(), &|e, store, _| e.call_run_dap_locator(store, &locator, &template))?
                    .map_err(|err| format!("{locator}: {err}"))?;
                request_of(request).map_err(|err| format!("{locator}: {err}"))
            })
            .boxed()
    }
}

/// A TCP connection the code asks for, made whole: any port that's free,
/// this computer.
pub(super) fn resolve_tcp(template: TcpArgumentsTemplate) -> Result<TcpArguments, String> {
    let port = match template.port {
        Some(port) => port,
        None => crate::dap::free_port().map_err(|e| e.to_string())?,
    };
    Ok(TcpArguments { port, host: template.host.unwrap_or(u32::from(Ipv4Addr::LOCALHOST)), timeout: template.timeout })
}

fn binary_of(binary: DebugAdapterBinary, work: &Path) -> Result<Binary, String> {
    let command = binary.command.ok_or("connecting to a debugger that's already running isn't supported")?;
    let port = match binary.connection {
        Some(TcpArguments { host, port, .. }) if Ipv4Addr::from(host).is_loopback() => Some(port),
        Some(TcpArguments { host, .. }) => return Err(format!("it listens on {}, which Kuana can't reach", Ipv4Addr::from(host))),
        None => None,
    };
    let arguments = parse(&binary.request_args.configuration)?;
    let request = match binary.request_args.request {
        StartDebuggingRequestArgumentsRequest::Launch => "launch",
        StartDebuggingRequestArgumentsRequest::Attach => "attach",
    };
    Ok(Binary {
        program: super::program_path(work, &command),
        args: binary.arguments,
        env: binary.envs,
        // Like its program, a relative folder is in its work folder.
        cwd: binary.cwd.map(|cwd| work.join(cwd)),
        port,
        request,
        arguments,
    })
}

fn scenario_of(scenario: DebugScenario, root: &Path) -> Result<Scenario, String> {
    let build = scenario.build.map(|build| match build {
        BuildTaskDefinition::ByName(name) => BuildStep::Named(name),
        BuildTaskDefinition::Template(BuildTaskDefinitionTemplatePayload { locator_name, template }) => {
            BuildStep::Task { task: task_of(template, root), locator: locator_name }
        }
    });
    Ok(Scenario { build, config: parse(&scenario.config)? })
}

/// The adapter's configuration, as the code wrote it.
fn parse(config: &str) -> Result<Value, String> {
    if config.trim().is_empty() {
        return Ok(Value::Object(Default::default()));
    }
    serde_json::from_str(config).map_err(|e| format!("the extension's debug configuration didn't parse: {e}"))
}

fn task_template(task: &Task) -> TaskTemplate {
    TaskTemplate {
        label: task.label.clone(),
        command: task.program.clone(),
        args: task.args.clone(),
        env: task.env.clone(),
        cwd: Some(task.cwd.to_string_lossy().into_owned()),
    }
}

/// A task the code made; without a folder of its own, it runs in the project's.
fn task_of(template: TaskTemplate, root: &Path) -> Task {
    let cwd = template.cwd.map_or_else(|| root.to_path_buf(), |cwd| root.join(cwd));
    Task { label: template.label, program: template.command, args: template.args, env: template.env, cwd }
}

fn debug_request(request: &Request) -> DebugRequest {
    match request {
        Request::Launch { program, args, cwd, env } => DebugRequest::Launch(LaunchRequest {
            program: program.clone(),
            cwd: cwd.as_ref().map(|c| c.to_string_lossy().into_owned()),
            args: args.clone(),
            envs: env.clone(),
        }),
        Request::Attach { pid } => DebugRequest::Attach(AttachRequest { process_id: Some(*pid) }),
    }
}

fn request_of(request: DebugRequest) -> Result<Request, String> {
    match request {
        DebugRequest::Launch(LaunchRequest { program, cwd, args, envs }) => Ok(Request::Launch { program, args, cwd: cwd.map(PathBuf::from), env: envs }),
        DebugRequest::Attach(AttachRequest { process_id: Some(pid) }) => Ok(Request::Attach { pid }),
        // Zed would ask which process; Kuana's attaching starts from one.
        DebugRequest::Attach(AttachRequest { process_id: None }) => Err("it asks to attach without naming a process".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extensions::wasm::zed::extension::dap::StartDebuggingRequestArguments;
    use serde_json::json;

    #[test]
    fn zeds_records_in_kuanas_terms() {
        let work = Path::new("/config/extensions/work/csharp");
        let binary = DebugAdapterBinary {
            command: Some("netcoredbg-3.2/netcoredbg/netcoredbg".into()),
            arguments: vec!["--interpreter=vscode".into()],
            envs: vec![("A".into(), "1".into())],
            cwd: Some("netcoredbg-3.2".into()),
            connection: None,
            request_args: StartDebuggingRequestArguments {
                configuration: r#"{"request":"launch","program":"/p/App.dll"}"#.into(),
                request: StartDebuggingRequestArgumentsRequest::Launch,
            },
        };
        let binary = binary_of(binary, work).unwrap();
        assert_eq!(binary.program, work.join("netcoredbg-3.2/netcoredbg/netcoredbg"));
        assert_eq!(binary.cwd, Some(work.join("netcoredbg-3.2")));
        assert_eq!((binary.request, binary.port, binary.arguments["program"].as_str()), ("launch", None, Some("/p/App.dll")));

        // A port on this computer is fine; another computer isn't.
        let tcp = |host: Ipv4Addr| DebugAdapterBinary {
            command: Some("/bin/adapter".into()),
            arguments: Vec::new(),
            envs: Vec::new(),
            cwd: None,
            connection: Some(TcpArguments { port: 4711, host: u32::from(host), timeout: None }),
            request_args: StartDebuggingRequestArguments { configuration: "{}".into(), request: StartDebuggingRequestArgumentsRequest::Attach },
        };
        assert_eq!(binary_of(tcp(Ipv4Addr::LOCALHOST), work).map(|b| (b.port, b.request)), Ok((Some(4711), "attach")));
        assert!(binary_of(tcp(Ipv4Addr::new(10, 0, 0, 2)), work).is_err());
        let resolved = resolve_tcp(TcpArgumentsTemplate { port: None, host: None, timeout: Some(5) }).unwrap();
        assert!(resolved.port > 0 && Ipv4Addr::from(resolved.host).is_loopback() && resolved.timeout == Some(5));

        // A locator's scenario: its build task, in the project unless it says.
        let root = Path::new("/p");
        let scenario = DebugScenario {
            label: "dotnet run".into(),
            adapter: "netcoredbg".into(),
            build: Some(BuildTaskDefinition::Template(BuildTaskDefinitionTemplatePayload {
                locator_name: Some("dotnet".into()),
                template: TaskTemplate { label: "dotnet run".into(), command: "dotnet".into(), args: vec!["build".into()], env: Vec::new(), cwd: None },
            })),
            config: r#"{"args":["-v"]}"#.into(),
            tcp_connection: None,
        };
        let scenario = scenario_of(scenario, root).unwrap();
        assert_eq!(scenario.config, json!({ "args": ["-v"] }));
        let Some(BuildStep::Task { task, locator }) = scenario.build else { panic!("a build task") };
        assert_eq!((task.cwd.as_path(), task.args, locator.as_deref()), (root, vec!["build".to_string()], Some("dotnet")));

        // Requests both ways.
        let launch = Request::Launch { program: "/p/App.dll".into(), args: vec!["x".into()], cwd: Some("/p".into()), env: Vec::new() };
        assert_eq!(request_of(debug_request(&launch)), Ok(launch));
        assert_eq!(request_of(debug_request(&Request::Attach { pid: 7 })), Ok(Request::Attach { pid: 7 }));
        assert!(request_of(DebugRequest::Attach(AttachRequest { process_id: None })).is_err());
        assert!(parse("").unwrap().is_object() && parse("{").is_err());
    }

    /// The C# extension's own code (its `extension.wasm`, from a built
    /// package or Zed's install), through `debugger::extension`: `dotnet run`
    /// becomes a build and a launch for netcoredbg. Needs no .NET: the build
    /// and locating the program aren't run.
    #[test]
    #[ignore = "needs the C# extension (KUANA_CSHARP_EXTENSION=<its folder>); changes XDG_CONFIG_HOME"]
    fn runs_the_csharp_extensions_debugger() {
        use futures::executor::block_on;
        let source = PathBuf::from(std::env::var_os("KUANA_CSHARP_EXTENSION").expect("KUANA_CSHARP_EXTENSION"));
        let config = std::env::temp_dir().join(format!("kuana-wasm-dap-{}", std::process::id()));
        // SAFETY: this test runs on its own (it's ignored by default).
        unsafe { std::env::set_var("XDG_CONFIG_HOME", &config) };
        let dir = crate::extensions::extensions_dir().unwrap().join("csharp-scenarios");
        std::fs::create_dir_all(dir.parent().unwrap()).unwrap();
        assert!(std::process::Command::new("cp").arg("-R").arg(&source).arg(&dir).status().unwrap().success());
        let project = config.join("project");
        std::fs::create_dir_all(&project).unwrap();
        let extension: &'static WasmExtension = Box::leak(Box::new(WasmExtension { id: "csharp-scenarios".into(), dir }));
        let code = WasmDebugger { extension, name: "C#".into() };

        let task = Task { label: "dotnet run".into(), program: "dotnet".into(), args: vec!["run".into(), "--".into(), "-v".into()], env: Vec::new(), cwd: project.clone() };
        let scenario = block_on(code.scenario_for_task("dotnet", &task, "netcoredbg", &project)).unwrap().expect("the locator takes dotnet run");
        let Some(BuildStep::Task { task: build, locator }) = &scenario.build else { panic!("a build: {scenario:?}") };
        assert_eq!((build.program.as_str(), build.args.as_slice(), locator.as_deref()), ("dotnet", ["build".to_string()].as_slice(), Some("dotnet")));
        assert_eq!(scenario.config, serde_json::json!({ "args": ["-v"] }));
        let other = Task { args: vec!["test".into()], ..task };
        assert_eq!(block_on(code.scenario_for_task("dotnet", &other, "netcoredbg", &project)), Ok(None));

        let launch = Request::Launch { program: "/p/bin/App.dll".into(), args: Vec::new(), cwd: Some(project.clone()), env: Vec::new() };
        let made = block_on(code.scenario_for("netcoredbg", "App", &launch, &project)).unwrap();
        assert_eq!((made.config["request"].as_str(), made.config["program"].as_str()), (Some("launch"), Some("/p/bin/App.dll")));

        // The user's own netcoredbg: nothing downloaded.
        let binary = block_on(code.binary("netcoredbg", "App", &made.config, Some("/opt/netcoredbg/netcoredbg"), &project)).unwrap();
        assert_eq!((binary.program.as_path(), binary.args.as_slice(), binary.request), (Path::new("/opt/netcoredbg/netcoredbg"), ["--interpreter=vscode".to_string()].as_slice(), "launch"));
        assert_eq!(binary.cwd.as_deref(), Some(project.as_path()));
        std::fs::remove_dir_all(&config).ok();
    }

    /// The whole way, as Debug on a C# `Main` goes: the C# extension's
    /// locator makes `dotnet run` a `dotnet build`, which runs; the locator
    /// finds the program; its code downloads netcoredbg, which stops at a
    /// breakpoint with the program's arguments and locals.
    #[test]
    #[ignore = "needs the C# extension (KUANA_CSHARP_EXTENSION), the .NET SDK and the network; changes XDG_CONFIG_HOME"]
    fn debugs_a_csharp_program_with_netcoredbg() {
        use crate::{
            dap::{DapClient, Incoming},
            debugger::{extension, launch},
            run::DebugSpec,
        };
        use futures::{StreamExt as _, executor::block_on};
        let source = PathBuf::from(std::env::var_os("KUANA_CSHARP_EXTENSION").expect("KUANA_CSHARP_EXTENSION"));
        let config = std::env::temp_dir().join(format!("kuana-wasm-dotnet-{}", std::process::id()));
        // SAFETY: this test runs on its own (it's ignored by default).
        unsafe { std::env::set_var("XDG_CONFIG_HOME", &config) };
        // The extension's code runs `dotnet` on its own thread, which a test's own trust doesn't reach.
        crate::trust::set_trust_all(true);
        let dir = crate::extensions::extensions_dir().unwrap().join("csharp");
        std::fs::create_dir_all(dir.parent().unwrap()).unwrap();
        assert!(std::process::Command::new("cp").arg("-R").arg(&source).arg(&dir).status().unwrap().success());
        let project = config.join("Hello");
        std::fs::create_dir_all(&project).unwrap();
        let project = project.canonicalize().unwrap();
        std::fs::write(project.join("Hello.csproj"), r#"<Project Sdk="Microsoft.NET.Sdk"><PropertyGroup><OutputType>Exe</OutputType><TargetFramework>net10.0</TargetFramework><ImplicitUsings>enable</ImplicitUsings></PropertyGroup></Project>"#).unwrap();
        let program = "class Program\n{\n    static void Main(string[] args)\n    {\n        var total = 0;\n        foreach (var arg in args)\n        {\n            total += arg.Length;\n        }\n        Console.WriteLine($\"total: {total}\");\n    }\n}\n";
        std::fs::write(project.join("Program.cs"), program).unwrap();

        let extension: &'static WasmExtension = Box::leak(Box::new(WasmExtension { id: "csharp".into(), dir }));
        let code: &'static WasmDebugger = Box::leak(Box::new(WasmDebugger { extension, name: "C#".into() }));
        extension::set(vec![("netcoredbg", code)], vec![("dotnet", code)]);

        let spec = DebugSpec::Task { adapter: "netcoredbg".into(), program: "dotnet".into(), args: vec!["run".into(), "--".into(), "ab".into(), "cde".into()] };
        let planned = block_on(extension::plan(&spec, "dotnet run", &project, &project)).unwrap().unwrap();
        let build = planned.build.clone().expect("a build");
        let step: Vec<String> = std::iter::once(build.program.clone()).chain(build.args.clone()).collect();
        launch::native_build(&build.cwd, &[step], &build.env, &launch::Build::default(), |line| eprintln!("{line}")).unwrap();
        let (adapter, request, arguments) = block_on(planned.finish(None)).unwrap();
        eprintln!("{} {:?} {request} {arguments}", adapter.program.display(), adapter.args);
        assert!(arguments["program"].as_str().unwrap().ends_with("Hello.dll") && arguments["args"] == serde_json::json!(["ab", "cde"]), "{arguments}");

        let mut command = crate::dap::command(&adapter.program, &adapter.args, adapter.cwd.as_deref().unwrap_or(&project));
        command.envs(adapter.env);
        let (client, mut incoming) = DapClient::spawn_stdio(&mut command).unwrap();
        let (done_tx, done) = std::sync::mpsc::channel();
        let file = project.join("Program.cs");
        std::thread::spawn(move || {
            block_on(async {
                client.request("initialize", launch::initialize_arguments(adapter.id)).await.unwrap().unwrap();
                let _launched = client.request(request, arguments);
                let mut event = async |name: &str| loop {
                    match incoming.next().await {
                        Some(Incoming::Event { event, body }) if event == name => return body,
                        Some(Incoming::Closed { tail }) => panic!("netcoredbg closed before `{name}`: {tail}"),
                        Some(_) => {}
                        None => panic!("netcoredbg closed before `{name}`"),
                    }
                };
                event("initialized").await;
                let breakpoints = serde_json::json!({ "source": { "path": file }, "breakpoints": [{ "line": 8 }] });
                client.request("setBreakpoints", breakpoints).await.unwrap().unwrap();
                client.request("configurationDone", serde_json::json!({})).await.unwrap().unwrap();

                let stopped = event("stopped").await;
                let thread = stopped["threadId"].as_i64().unwrap();
                let stack = client.request("stackTrace", serde_json::json!({ "threadId": thread })).await.unwrap().unwrap();
                let top = &stack["stackFrames"][0];
                assert_eq!((top["line"].as_u64(), top["source"]["path"].as_str().map(PathBuf::from)), (Some(8), Some(file.clone())), "{stack}");
                let scopes = client.request("scopes", serde_json::json!({ "frameId": top["id"] })).await.unwrap().unwrap();
                let locals = scopes["scopes"][0]["variablesReference"].clone();
                let vars = client.request("variables", serde_json::json!({ "variablesReference": locals })).await.unwrap().unwrap();
                let value = |name: &str| vars["variables"].as_array().unwrap().iter().find(|v| v["name"] == name).map(|v| v["value"].as_str().unwrap_or_default().to_string());
                assert_eq!((value("arg").as_deref(), value("total").as_deref()), (Some("\"ab\""), Some("0")), "{vars}");

                // The loop would stop there again for the next argument.
                let none = serde_json::json!({ "source": { "path": file }, "breakpoints": [] });
                client.request("setBreakpoints", none).await.unwrap().unwrap();
                client.request("continue", serde_json::json!({ "threadId": thread })).await.unwrap().unwrap();
                event("terminated").await;
            });
            done_tx.send(()).ok();
        });
        done.recv_timeout(std::time::Duration::from_secs(120)).expect("the debug session didn't finish in time");
        extension::set(Vec::new(), Vec::new());
        std::fs::remove_dir_all(&config).ok();
    }
}
