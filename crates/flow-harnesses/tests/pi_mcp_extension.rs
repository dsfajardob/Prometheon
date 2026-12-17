//! The bundled Pi extension: generated into the run's scratch folder, loaded with the flags that
//! keep the user's extensions and drop their skills, templates, context files and MCP servers,
//! and replaced by the PATH helper when the run has no MCP server. The generated extension is run
//! by Node with a fake `pi` object; no CLI runs.

use std::{path::Path, process::Command};

use flow_contracts::{
    AgentToolName, ToolEndpoint, ToolGrantSet, ToolPermissions, session_runtime::InvocationKind,
};
use flow_harnesses::{
    PiHarness, preview_invocation,
    tool_transport::{TICKET_VAR, URL_VAR, plan_tool_run},
};

const HELPER: &str = "/opt/prometheon/bin/prometheon-tool";
const SCRATCH: &str = "/ws/.prometheon/runs/r1/scratch/n1";

fn plan(kind: InvocationKind) -> flow_harnesses::tool_transport::ToolRunPlan {
    let mut invocation = preview_invocation(None, None, String::new(), "task".to_owned());
    invocation.scratch_dir = SCRATCH.into();
    invocation.permissions = ToolPermissions {
        read: true,
        edit: false,
        shell: true,
        web: false,
        library_item_ids: Vec::new(),
    };
    let grants = ToolGrantSet {
        tools: vec![AgentToolName::SubmitOutput],
        ..ToolGrantSet::default()
    };
    let endpoint = ToolEndpoint {
        base_url: "http://127.0.0.1:4321".to_owned(),
    };
    plan_tool_run(
        &PiHarness,
        kind,
        &invocation,
        &grants,
        &endpoint,
        Path::new(HELPER),
    )
}

fn arg_after<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    let at = args.iter().position(|a| a == flag)?;
    args.get(at + 1).map(String::as_str)
}

#[test]
fn work_runs_load_the_staged_extension_and_consults_fall_back_to_the_path_helper() {
    let work = plan(InvocationKind::Work);
    let args = &work.command_line.args;
    assert_eq!(work.transport, "mcp");
    assert!(work.wiring.path_prepend.is_empty());
    assert_eq!(
        arg_after(args, "--extension"),
        Some(format!("{SCRATCH}/pi_mcp.ts").as_str())
    );
    assert_eq!(
        arg_after(args, "--tools"),
        Some("read,grep,find,ls,bash,mcp__prometheon__*")
    );
    let [file] = work.command_line.scratch_files.as_slice() else {
        panic!("one staged file expected");
    };
    assert_eq!(
        file.relative_path, "pi_mcp.ts",
        "relative to the scratch folder"
    );
    for expected in [
        "registerMcpServer",
        r#"exposure: "direct""#,
        HELPER,
        TICKET_VAR,
        URL_VAR,
    ] {
        assert!(file.contents.contains(expected), "{expected} missing");
    }
    assert!(!file.contents.contains("__PROMETHEON_MCP_SERVERS__"));

    let consult = plan(InvocationKind::Consult);
    let args = &consult.command_line.args;
    assert_eq!(consult.transport, "path_helper");
    assert_eq!(
        consult.wiring.path_prepend,
        [Path::new("/opt/prometheon/bin")]
    );
    assert!(consult.command_line.scratch_files.is_empty());
    assert_eq!(arg_after(args, "--tools"), Some("read,grep,find,ls,bash"));
    assert!(!args.iter().any(|a| a == "--extension"));

    for (plan, mcp_flag) in [(&work, false), (&consult, true)] {
        let args = &plan.command_line.args;
        for flag in ["--no-skills", "--no-prompt-templates", "--no-context-files"] {
            assert!(args.iter().any(|a| a == flag), "{flag} missing");
        }
        assert!(
            !args.iter().any(|a| a == "--no-extensions"),
            "user extensions stay on"
        );
        assert_eq!(args.iter().any(|a| a == "--no-mcp"), mcp_flag);
    }
}

#[test]
fn generated_extension_registers_direct_servers_with_env_values_and_refuses_remote_urls() {
    let Ok(node) = Command::new("node").arg("--version").output() else {
        return;
    };
    // Node runs `.ts` files natively from version 23.6.
    let version = String::from_utf8_lossy(&node.stdout);
    let major: u32 = version
        .trim_start_matches('v')
        .split('.')
        .next()
        .and_then(|m| m.parse().ok())
        .unwrap_or(0);
    if major < 24 {
        return;
    }
    let tmp = tempfile::TempDir::new().unwrap_or_else(|e| panic!("{e}"));
    let work = plan(InvocationKind::Work);
    let [file] = work.command_line.scratch_files.as_slice() else {
        panic!("one staged file expected");
    };
    let ext = tmp.path().join(&file.relative_path);
    std::fs::write(&ext, &file.contents).unwrap_or_else(|e| panic!("{e}"));
    let script = format!(
        "const {{ default: register }} = await import({:?}); const seen = []; \
         register({{ registerMcpServer: (name, config) => seen.push([name, config]) }}); \
         console.log(JSON.stringify(seen));",
        ext.to_string_lossy()
    );
    for (url, ok) in [
        ("http://127.0.0.1:4321/mcp", true),
        ("https://example.com/mcp", false),
    ] {
        let out = Command::new("node")
            .args(["--input-type=module", "-e", &script])
            .env(TICKET_VAR, "tkt-123")
            .env(URL_VAR, url)
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(out.status.success(), ok, "{url}");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(!stderr.contains("tkt-123"), "the ticket is never printed");
        if ok {
            let seen: serde_json::Value =
                serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{e}"));
            let config = &seen[0][1];
            assert_eq!(seen[0][0], "prometheon");
            assert_eq!(config["exposure"], "direct");
            assert_eq!(config["command"], HELPER);
            assert_eq!(config["args"], serde_json::json!(["mcp"]));
            assert_eq!(config["env"][TICKET_VAR], "tkt-123");
            assert_eq!(config["env"][URL_VAR], url);
        }
    }
}
