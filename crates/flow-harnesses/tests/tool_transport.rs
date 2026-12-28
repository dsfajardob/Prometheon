//! Tool transports: MCP config attachment, the PATH helper's loopback dispatch, and the consult
//! cap. The endpoint is a fake loopback server; no CLI runs.

use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    path::Path,
    process::{Command, Stdio},
    thread,
};

use flow_contracts::{
    AgentToolName, HarnessRegistry, McpServerSpec, ToolEndpoint, ToolGrantSet, ToolPermissions,
    session_runtime::InvocationKind,
};
use flow_harnesses::{
    DefaultHarnessRegistry, preview_invocation,
    tool_transport::{TICKET_VAR, URL_VAR, plan_tool_run},
};
use serde_json::Value;

const HELPER: &str = "/opt/prometheon/bin/prometheon-tool";

fn grants() -> ToolGrantSet {
    ToolGrantSet {
        tools: vec![AgentToolName::SubmitOutput, AgentToolName::GetArtifact],
        ..ToolGrantSet::default()
    }
}

fn endpoint() -> ToolEndpoint {
    ToolEndpoint {
        base_url: "http://127.0.0.1:4321/".to_owned(),
    }
}

fn mcp_config(plan: &flow_harnesses::tool_transport::ToolRunPlan) -> Option<&str> {
    plan.command_line
        .scratch_files
        .iter()
        .find(|file| {
            file.relative_path.ends_with("mcp.json") || file.relative_path.ends_with("_mcp.ts")
        })
        .map(|file| file.contents.as_str())
}

#[test]
fn mcp_harnesses_get_a_per_run_mcp_config_and_others_the_path_helper() {
    let mut invocation = preview_invocation(None, None, String::new(), "task".to_owned());
    invocation.scratch_dir = "/ws/.prometheon/runs/r1/scratch".into();
    for backend in DefaultHarnessRegistry::default().all() {
        let plan = plan_tool_run(
            backend.as_ref(),
            InvocationKind::Work,
            &invocation,
            &grants(),
            &endpoint(),
            Path::new(HELPER),
        );
        let id = backend.harness_id();
        assert_eq!(plan.wiring.ticket_var, TICKET_VAR, "{id}");
        assert_eq!(
            plan.wiring.env.set.get(URL_VAR).map(String::as_str),
            Some("http://127.0.0.1:4321/mcp"),
            "{id}"
        );
        if backend.harness_capabilities().mcp {
            assert_eq!(plan.transport, "mcp", "{id}");
            assert!(plan.wiring.path_prepend.is_empty(), "{id}");
            let config = mcp_config(&plan).unwrap_or_default();
            assert!(
                config.contains(HELPER) && config.contains("\"mcp\""),
                "{id}: {config}"
            );
            assert!(config.contains(TICKET_VAR), "{id}: ticket variable named");
        } else {
            assert_eq!(plan.transport, "path_helper", "{id}");
            assert_eq!(
                plan.wiring.path_prepend,
                [Path::new("/opt/prometheon/bin")],
                "{id}"
            );
            assert!(plan.wiring.mcp_servers.is_empty(), "{id}");
            assert!(mcp_config(&plan).is_none(), "{id}");
        }
        assert!(
            plan.wiring
                .prompt_note
                .contains_key(&AgentToolName::SubmitOutput)
        );
    }
}

#[test]
fn consults_get_no_mcp_server() {
    let mut invocation = preview_invocation(None, None, String::new(), "question".to_owned());
    invocation.permissions = ToolPermissions {
        read: true,
        edit: true,
        shell: true,
        web: true,
        library_item_ids: vec!["lib_search".to_owned()],
    };
    invocation.mcp_servers = vec![McpServerSpec {
        name: "user-server".to_owned(),
        command: "user-mcp".to_owned(),
        args: Vec::new(),
        env_names: Vec::new(),
    }];
    for backend in DefaultHarnessRegistry::default().all() {
        let plan = plan_tool_run(
            backend.as_ref(),
            InvocationKind::Consult,
            &invocation,
            &grants(),
            &endpoint(),
            Path::new(HELPER),
        );
        let id = backend.harness_id();
        assert_eq!(plan.transport, "path_helper", "{id}");
        assert!(mcp_config(&plan).is_none(), "{id}");
        let mut expected = invocation.clone();
        expected.mcp_servers.clear();
        assert_eq!(
            plan.command_line,
            backend.build_invocation(&expected),
            "{id}"
        );
    }
}

#[test]
fn the_tool_server_joins_library_servers_once() {
    let mut invocation = preview_invocation(None, None, String::new(), "task".to_owned());
    invocation.scratch_dir = "/ws/.prometheon/runs/r1/scratch".into();
    let server = |name: &str| McpServerSpec {
        name: name.to_owned(),
        command: format!("{name}-mcp"),
        args: Vec::new(),
        env_names: Vec::new(),
    };
    invocation.mcp_servers = vec![server("docs"), server("prometheon")];
    for backend in DefaultHarnessRegistry::default().all() {
        if !backend.harness_capabilities().mcp {
            continue;
        }
        let plan = plan_tool_run(
            backend.as_ref(),
            InvocationKind::Work,
            &invocation,
            &grants(),
            &endpoint(),
            Path::new(HELPER),
        );
        let mut expected = invocation.clone();
        expected.mcp_servers.truncate(1);
        expected.mcp_servers.extend(plan.wiring.mcp_servers.clone());
        let id = backend.harness_id();
        assert_eq!(
            plan.command_line,
            backend.build_invocation(&expected),
            "{id}"
        );
    }
}

/// Answers `count` requests: each JSON-RPC body is echoed back inside a result, after checking
/// the ticket. Returns the request bodies it saw.
fn fake_endpoint(count: usize) -> (String, thread::JoinHandle<Vec<Value>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap_or_else(|err| panic!("{err}"));
    let url = format!(
        "http://{}/mcp",
        listener.local_addr().unwrap_or_else(|e| panic!("{e}"))
    );
    let handle = thread::spawn(move || {
        let mut seen = Vec::new();
        for stream in listener.incoming().take(count).flatten() {
            let mut reader = BufReader::new(stream);
            let (mut len, mut authorized, mut line) = (0usize, false, String::new());
            while reader.read_line(&mut line).is_ok_and(|n| n > 0) && line != "\r\n" {
                let lower = line.to_ascii_lowercase();
                if let Some(v) = lower.strip_prefix("content-length:") {
                    len = v.trim().parse().unwrap_or(0);
                }
                authorized |= line.trim() == "Authorization: Bearer ptk_test";
                line.clear();
            }
            let mut body = vec![0; len];
            let _ = reader.read_exact(&mut body);
            let req: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
            let reply = if authorized {
                let result = serde_json::json!({"structuredContent": {"result": "accepted"}, "isError": false});
                serde_json::json!({"jsonrpc": "2.0", "id": req["id"], "result": result}).to_string()
            } else {
                r#"{"code":"UNAUTHORIZED"}"#.to_owned()
            };
            let status = if authorized {
                "200 OK"
            } else {
                "401 Unauthorized"
            };
            let _ = write!(
                reader.get_mut(),
                "HTTP/1.1 {status}\r\ncontent-length: {}\r\n\r\n{reply}",
                reply.len()
            );
            seen.push(req);
        }
        seen
    });
    (url, handle)
}

fn helper(args: &[&str], url: &str, stdin: &str) -> (i32, String) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_prometheon-tool"))
        .args(args)
        .env(TICKET_VAR, "ptk_test")
        .env(URL_VAR, url)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap_or_else(|err| panic!("{err}"));
    if let Some(mut pipe) = child.stdin.take() {
        let _ = pipe.write_all(stdin.as_bytes());
    }
    let out = child
        .wait_with_output()
        .unwrap_or_else(|err| panic!("{err}"));
    let text = [out.stdout, out.stderr].concat();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&text).into_owned(),
    )
}

#[test]
fn path_helper_and_mcp_bridge_dispatch_to_loopback_with_the_env_ticket() {
    let (url, server) = fake_endpoint(2);
    let submit = r#"{"output":{"kind":"text","text":"done"}}"#;
    let (code, out) = helper(&["submit", submit], &url, "");
    assert_eq!((code, out.trim()), (0, r#"{"result":"accepted"}"#));
    let init = r#"{"jsonrpc":"2.0","id":7,"method":"initialize"}"#;
    let (code, out) = helper(&["mcp"], &url, &format!("{init}\n"));
    let reply: Value = serde_json::from_str(out.trim()).unwrap_or(Value::Null);
    assert_eq!((code, reply["id"].as_i64()), (0, Some(7)));

    let seen = server.join().unwrap_or_default();
    assert_eq!(seen[0]["method"], "tools/call");
    assert_eq!(seen[0]["params"]["name"], "submit_output");
    assert_eq!(seen[0]["params"]["arguments"]["output"]["text"], "done");
    assert_eq!(seen[1]["method"], "initialize");

    for (args, url) in [
        (
            vec!["get-artifact", r#"{"path":"a.md"}"#],
            "http://example.com:80/mcp",
        ),
        (vec!["nope", "{}"], url.as_str()),
        (vec!["submit", "[1]"], url.as_str()),
    ] {
        assert_eq!(helper(&args, url, "").0, 2, "{args:?} {url}");
    }
}

#[test]
fn the_asset_commands_call_their_tools_by_wire_name() {
    let commands = [
        ("list-templates", "list_templates"),
        ("fill-template", "fill_template"),
        ("make-picture", "make_picture"),
        ("ask-for-picture", "ask_for_picture"),
        ("save-asset", "save_asset"),
    ];
    let (url, server) = fake_endpoint(commands.len());
    for (command, _) in commands {
        assert_eq!(helper(&[command, "{}"], &url, "").0, 0, "{command}");
    }
    let seen = server.join().unwrap_or_default();
    let names: Vec<&str> = seen
        .iter()
        .filter_map(|r| r["params"]["name"].as_str())
        .collect();
    assert_eq!(names, commands.map(|(_, name)| name));
}

#[test]
fn the_plugin_form_sends_safe_ids_and_json_data_as_one_plugin_tool_call() {
    let (url, server) = fake_endpoint(2);
    let (code, out) = helper(&["plugin", "echo-plugin", "echo", r#"{"x":1}"#], &url, "");
    assert_eq!((code, out.trim()), (0, r#"{"result":"accepted"}"#));
    assert_eq!(
        helper(&["plugin", "echo-plugin", "echo"], &url, r#"{"y":"--rm"}"#).0,
        0
    );
    let seen = server.join().unwrap_or_default();
    let params: Vec<&Value> = seen.iter().map(|s| &s["params"]).collect();
    assert_eq!(params[0]["name"], "plugin_tool");
    assert_eq!(
        params[0]["arguments"],
        serde_json::json!({ "plugin_id": "echo-plugin", "tool": "echo", "arguments": { "x": 1 } })
    );
    assert_eq!(params[1]["arguments"]["arguments"]["y"], "--rm");
    // Unsafe ids and non-object arguments are refused before any request (none could connect).
    for args in [
        vec!["plugin", "-rf", "echo", "{}"],
        vec!["plugin", "echo-plugin", "a b", "{}"],
        vec!["plugin", "echo-plugin", "echo", "[1]"],
        vec!["plugin", "echo-plugin"],
    ] {
        let (code, out) = helper(&args, "http://127.0.0.1:9/mcp", "");
        assert!(code == 2 && !out.contains("unreachable"), "{args:?}: {out}");
    } // Bad ids are refused before stdin is read: the helper exits while its stdin stays open.
    let mut child = Command::new(env!("CARGO_BIN_EXE_prometheon-tool"))
        .args(["plugin", "-rf", "echo"])
        .env(TICKET_VAR, "ptk_test")
        .env(URL_VAR, "http://127.0.0.1:9/mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap_or_else(|err| panic!("{err}"));
    let _open_stdin = child.stdin.take();
    let mut status = None;
    for _ in 0..100 {
        status = child.try_wait().ok().flatten();
        if status.is_some() {
            break;
        }
        thread::sleep(std::time::Duration::from_millis(50));
    }
    let _ = child.kill();
    let _ = child.wait();
    assert_eq!(status.and_then(|s| s.code()), Some(2));
}

/// Answers one host API call (D-093) like `POST /api/plugin-host`: a `PluginHostAnswer` whatever
/// the status, `batches` for the plugin's own ticket and `refused` otherwise. Returns the path,
/// the bearer and the body it saw.
fn fake_host() -> (String, thread::JoinHandle<(String, String, Value)>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap_or_else(|err| panic!("{err}"));
    let addr = listener.local_addr().unwrap_or_else(|e| panic!("{e}"));
    let handle = thread::spawn(move || {
        let Some(Ok(stream)) = listener.incoming().next() else {
            return (String::new(), String::new(), Value::Null);
        };
        let mut reader = BufReader::new(stream);
        let (mut len, mut bearer, mut line) = (0usize, String::new(), String::new());
        let _ = reader.read_line(&mut line);
        let path = line
            .split_whitespace()
            .nth(1)
            .unwrap_or_default()
            .to_owned();
        line.clear();
        while reader.read_line(&mut line).is_ok_and(|n| n > 0) && line != "\r\n" {
            let lower = line.to_ascii_lowercase();
            if let Some(v) = lower.strip_prefix("content-length:") {
                len = v.trim().parse().unwrap_or(0);
            }
            if let Some(v) = line.trim().strip_prefix("Authorization: Bearer ") {
                v.clone_into(&mut bearer);
            }
            line.clear();
        }
        let mut body = vec![0; len];
        let _ = reader.read_exact(&mut body);
        let (status, reply) = if bearer == "pht_test" {
            ("200 OK", r#"{"answer":"batches","value":[]}"#)
        } else {
            (
                "401 Unauthorized",
                r#"{"answer":"refused","value":{"code":"ticket_refused"}}"#,
            )
        };
        let _ = write!(
            reader.get_mut(),
            "HTTP/1.1 {status}\r\ncontent-length: {}\r\n\r\n{reply}",
            reply.len()
        );
        let seen: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        (path, bearer, seen)
    });
    (format!("http://{addr}/api/plugin-host"), handle)
}

fn host_helper(url: &str, ticket: &str, stdin: &str) -> (i32, String, String) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_prometheon-tool"))
        .arg("host")
        .env_remove(TICKET_VAR)
        .env_remove(URL_VAR)
        .env(flow_contracts::PLUGIN_HOST_TICKET_VAR, ticket)
        .env(flow_contracts::PLUGIN_HOST_URL_VAR, url)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap_or_else(|err| panic!("{err}"));
    if let Some(mut pipe) = child.stdin.take() {
        let _ = pipe.write_all(stdin.as_bytes());
    }
    let out = child
        .wait_with_output()
        .unwrap_or_else(|err| panic!("{err}"));
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// `prometheon-tool host` takes the call on stdin and the plugin's ticket and URL from its
/// server's environment (no agent run's), posts it, and prints the host's answer, a refusal
/// included (exit 1); a call that is not an object is a usage error read before anything is sent.
#[test]
fn host_helper_posts_the_call_from_stdin_with_the_plugin_ticket() {
    let call = r#"{"method":"runs.list","params":{}}"#;
    let (url, server) = fake_host();
    let (code, out, err) = host_helper(&url, "pht_test", call);
    assert_eq!(
        (code, out.trim()),
        (0, r#"{"answer":"batches","value":[]}"#),
        "{err}"
    );
    let (path, bearer, seen) = server.join().unwrap_or_else(|_| panic!("server"));
    assert_eq!(
        (path.as_str(), bearer.as_str()),
        ("/api/plugin-host", "pht_test")
    );
    assert_eq!(seen["method"], "runs.list");

    let (url, server) = fake_host();
    let (code, out, err) = host_helper(&url, "pht_other", call);
    assert_eq!(code, 1, "{out} {err}");
    assert!(out.contains("ticket_refused"), "{out} {err}");
    drop(server.join());

    let (code, _, err) = host_helper("http://127.0.0.1:9/api/plugin-host", "pht_test", "[1]");
    assert_eq!(code, 2);
    assert!(err.contains("usage"), "{err}");
}
