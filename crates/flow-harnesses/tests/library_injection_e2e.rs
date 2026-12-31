#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
};

use flow_contracts::{
    AgentInvocation, ConversationMode, EnvChanges, HarnessAdapter, HarnessCommandLine, HarnessId,
    HarnessRegistry, HarnessRequest, McpServerSpec, NodeId, PrometheonPluginManifest, RawLogChunk,
    RunId, ScratchFile, ToolPermissions, WorkspacePaths,
};
use flow_harnesses::{DefaultHarnessRegistry, HeadlessHarnessAdapter, preview_invocation};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

fn write_fake_cli_script(dir: &Path) -> Result<PathBuf, Box<dyn std::error::Error>> {
    #[cfg(windows)]
    {
        let script = dir.join("fake-lib-cli.cmd");
        std::fs::write(
            &script,
            "@echo off\r\nif not \"%CAPTURE_ENV_FILE%\"==\"\" (\r\n  echo %PROMETHEON_PLUGIN_DATA_DIR%^|%PROMETHEON_WORKSPACE_ROOT%^|%PROMETHEON_RUN_ID% > \"%CAPTURE_ENV_FILE%\"\r\n)\r\necho {\"type\":\"result\",\"result\":\"ok\"}\r\n",
        )?;
        Ok(script)
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::fs::PermissionsExt;
        let script = dir.join("fake-lib-cli.sh");
        let body = r#"#!/bin/sh
if [ -n "$CAPTURE_FILE" ]; then
  {
    printf 'ARGS:'
    for a in "$@"; do printf ' [%s]' "$a"; done
    printf '\n'
    printf 'PLUGIN_DATA=%s\n' "$PROMETHEON_PLUGIN_DATA_DIR"
    printf 'WORKSPACE_ROOT=%s\n' "$PROMETHEON_WORKSPACE_ROOT"
    printf 'PLUGIN_ROOT=%s\n' "$PROMETHEON_PLUGIN_ROOT"
    printf 'RUN_ID=%s\n' "$PROMETHEON_RUN_ID"
    printf 'SETTINGS=%s\n' "$PROMETHEON_PLUGIN_SETTINGS_JSON"
  } > "$CAPTURE_FILE"
fi
printf '{"type":"result","result":"ok"}\n'
"#;
        std::fs::write(&script, body)?;
        let mut perms = std::fs::metadata(&script)?.permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&script, perms)?;
        Ok(script)
    }
}

fn dir_entry_names(dir: &Path) -> Result<Vec<String>, Box<dyn std::error::Error>> {
    let mut names = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        names.push(entry?.file_name().to_string_lossy().into_owned());
    }
    names.sort();
    Ok(names)
}

#[test]
fn all_harnesses_emit_tool_permission_flags_without_breaking_baseline()
-> Result<(), Box<dyn std::error::Error>> {
    let registry = DefaultHarnessRegistry::default();
    let full_perms = ToolPermissions {
        read: true,
        edit: true,
        shell: true,
        web: true,
        library_item_ids: Vec::new(),
    };
    let read_only_perms = ToolPermissions {
        read: true,
        edit: false,
        shell: false,
        web: true,
        library_item_ids: Vec::new(),
    };

    for (id, expected_full, expected_ro) in [
        (
            "ClaudeCode",
            "Read,Glob,Grep,Edit,Write,Bash,WebFetch,WebSearch,Task",
            "Read,Glob,Grep,WebFetch,WebSearch,Task",
        ),
        ("Codex", "workspace-write", "read-only"),
        (
            "Pi",
            "read,grep,find,ls,edit,write,bash",
            "read,grep,find,ls",
        ),
        ("Hermes", "read,edit,shell,web", "read,web"),
    ] {
        let backend = registry
            .get(&HarnessId::new(id))
            .ok_or_else(|| format!("missing harness {id}"))?;
        let baseline = preview_invocation(None, None, String::new(), "task".to_owned());
        let base_cmd = backend.build_invocation(&baseline);

        let full_cmd = backend.build_invocation(&AgentInvocation {
            permissions: full_perms.clone(),
            ..baseline.clone()
        });
        assert_ne!(
            full_cmd.args, base_cmd.args,
            "{id} full permissions should add args"
        );
        assert!(
            full_cmd.args.iter().any(|a| a == expected_full),
            "{id} missing expected full permission arg '{expected_full}': {:?}",
            full_cmd.args
        );

        let ro_cmd = backend.build_invocation(&AgentInvocation {
            permissions: read_only_perms.clone(),
            ..baseline
        });
        assert!(
            ro_cmd.args.iter().any(|a| a == expected_ro),
            "{id} missing expected read-only arg '{expected_ro}': {:?}",
            ro_cmd.args
        );
    }

    // `opencode run` has no tool flag (it refuses `--tools`): its limits are the run's scratch
    // `opencode.json`, which denies what the run may not use and is absent when it may use all.
    let opencode = registry
        .get(&HarnessId::new("OpenCode"))
        .ok_or("missing harness OpenCode")?;
    let baseline = preview_invocation(None, None, String::new(), "task".to_owned());
    let base_cmd = opencode.build_invocation(&baseline);
    let full_cmd = opencode.build_invocation(&AgentInvocation {
        permissions: full_perms,
        ..baseline.clone()
    });
    assert_eq!(full_cmd.args, base_cmd.args);
    assert!(full_cmd.scratch_files.is_empty());
    let ro_cmd = opencode.build_invocation(&AgentInvocation {
        permissions: read_only_perms,
        ..baseline
    });
    assert_eq!(ro_cmd.args, base_cmd.args);
    let config: Value = serde_json::from_str(
        &ro_cmd
            .scratch_files
            .first()
            .ok_or("OpenCode read-only run has no opencode.json")?
            .contents,
    )?;
    assert_eq!(
        config["permission"],
        json!({"edit": "deny", "bash": "deny", "execute": "deny", "task": "deny"})
    );

    Ok(())
}

#[tokio::test]
async fn e2e_stages_mcp_and_skills_strictly_in_scratch_dir_keeping_workdir_clean()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = TempDir::new()?;
    let ws_root = tmp.path().join("workspace");
    let marker_file = ws_root.join("README.md");
    tokio::fs::create_dir_all(&ws_root).await?;
    tokio::fs::write(&marker_file, "# User Project\n").await?;

    let bin_dir = tmp.path().join("bin");
    tokio::fs::create_dir_all(&bin_dir).await?;
    let fake_cli = write_fake_cli_script(&bin_dir)?;
    let capture_file = tmp.path().join("capture.txt");

    let ws_paths = WorkspacePaths::of(&ws_root);
    let run_id = RunId::new("run-lib-01");
    let node_id = NodeId::from("agent-1");
    let scratch_dir = ws_paths
        .run_scratch_dir(&run_id, &node_id)
        .ok_or("invalid scratch dir")?;

    let manifest: PrometheonPluginManifest = serde_json::from_value(serde_json::json!({
        "schema_version": 2,
        "plugin_id": "knowledge",
        "name": "Knowledge",
        "version": "1.0.0",
        "description": "Fixture plugin",
        "capabilities": ["mcp_tools", "skill"],
        "env_names": ["KNOWLEDGE_DEBUG"],
        "settings_schema": [],
        "mcp_server": {
            "command": "node",
            "args": ["${PROMETHEON_PLUGIN_ROOT}/server.mjs"],
            "transport": "stdio"
        },
        "skill_file": "SKILL.md"
    }))?;
    let plugin_root = tmp.path().join("plugins/knowledge");
    std::fs::create_dir_all(&plugin_root)?;
    let skill_md = "# Knowledge\nUse the project notes.\n";
    let plugin_mcp = manifest.mcp_server.as_ref().ok_or("missing mcp_server")?;
    let resolved_args: Vec<String> = plugin_mcp
        .args
        .iter()
        .map(|arg| arg.replace("${PROMETHEON_PLUGIN_ROOT}", &plugin_root.to_string_lossy()))
        .collect();
    let plugin_data_dir = ws_paths
        .plugin_data_dir(&manifest.plugin_id)
        .ok_or("invalid plugin data dir")?;

    let registry = Arc::new(DefaultHarnessRegistry::default());
    let claude = registry
        .get(&HarnessId::new("ClaudeCode"))
        .ok_or("missing ClaudeCode")?;

    let mut cmd = claude.build_invocation(&AgentInvocation {
        read_only_dirs: None,
        model: None,
        effort: None,
        system_prompt: skill_md.to_owned(),
        prompt: "Inspect knowledge graph.".to_owned(),
        conversation: ConversationMode::Fresh,
        permissions: ToolPermissions {
            read: true,
            edit: true,
            shell: false,
            web: false,
            library_item_ids: vec!["knowledge".to_owned()],
        },
        working_dir: ws_root.clone(),
        extra_dirs: Vec::new(),
        mcp_servers: vec![McpServerSpec {
            name: manifest.plugin_id.clone(),
            command: plugin_mcp.command.clone(),
            args: resolved_args,
            env_names: vec!["KNOWLEDGE_DEBUG".to_owned()],
        }],
        scratch_dir: scratch_dir.clone(),
        resume_session_id: None,
        fork_session: None,
        stdin_prompt: None,
        workspace_root: None,
        sub_agents: None,
    });
    cmd.program = fake_cli.to_string_lossy().into_owned();
    cmd.scratch_files.push(ScratchFile {
        relative_path: format!("skills/{}/SKILL.md", manifest.plugin_id),
        contents: skill_md.to_owned(),
    });
    cmd.env = EnvChanges {
        set: BTreeMap::from([
            (
                "CAPTURE_FILE".to_owned(),
                capture_file.to_string_lossy().into_owned(),
            ),
            (
                "PROMETHEON_PLUGIN_ROOT".to_owned(),
                plugin_root.to_string_lossy().into_owned(),
            ),
            (
                "PROMETHEON_WORKSPACE_ROOT".to_owned(),
                ws_paths.workspace_root.to_string_lossy().into_owned(),
            ),
            (
                "PROMETHEON_PLUGIN_DATA_DIR".to_owned(),
                plugin_data_dir.to_string_lossy().into_owned(),
            ),
            ("PROMETHEON_RUN_ID".to_owned(), run_id.as_str().to_owned()),
            (
                "PROMETHEON_PLUGIN_SETTINGS_JSON".to_owned(),
                json!({"note_limit": 15}).to_string(),
            ),
        ]),
        remove: Vec::new(),
        inherit_only: None,
    };

    let adapter = HeadlessHarnessAdapter::with_registry(registry);
    let (log_tx, mut log_rx) = mpsc::channel::<RawLogChunk>(32);
    let log_drainer = tokio::spawn(async move { while log_rx.recv().await.is_some() {} });
    let outcome = adapter
        .execute(
            HarnessRequest {
                run_id: run_id.clone(),
                node_id: node_id.clone(),
                iteration: 1,
                harness_id: Some(HarnessId::new("ClaudeCode")),
                command_line: HarnessCommandLine {
                    program: cmd.program,
                    args: cmd.args,
                    env: cmd.env,
                    scratch_files: cmd.scratch_files,
                    stdin: cmd.stdin,
                },
                output_globs: Vec::new(),
                workdir: ws_root.clone(),
                scratch_dir: scratch_dir.clone(),
                log_file: ws_paths
                    .run_logs_dir(&run_id)
                    .ok_or("invalid logs dir")?
                    .join("agent-1.log"),
                inputs: BTreeMap::new(),
                tool_access: None,
            },
            log_tx,
            CancellationToken::new(),
        )
        .await?;
    let _ = log_drainer.await;
    assert_eq!(outcome.exit_code, 0);

    // Scratch files staged strictly under <workspace>/.prometheon/runs/<run_id>/scratch/<node_id>/
    let mcp_json_path = scratch_dir.join("mcp.json");
    let skill_md_path = scratch_dir.join("skills/knowledge/SKILL.md");
    assert!(mcp_json_path.is_file(), "mcp.json missing from scratch_dir");
    assert!(skill_md_path.is_file(), "SKILL.md missing from scratch_dir");
    let mcp_doc: Value = serde_json::from_str(&tokio::fs::read_to_string(&mcp_json_path).await?)?;
    let mcp_args = mcp_doc["mcpServers"]["knowledge"]["args"]
        .as_array()
        .ok_or("missing mcp args")?;
    assert!(
        mcp_args[0]
            .as_str()
            .is_some_and(|s| s.ends_with("plugins/knowledge/server.mjs")),
        "expected resolved server.mjs path in mcp.json: {mcp_doc}"
    );
    assert_eq!(
        mcp_doc["mcpServers"]["knowledge"]["env"]["KNOWLEDGE_DEBUG"],
        "${KNOWLEDGE_DEBUG}"
    );

    // User working tree stays 100% clean (only README.md and .prometheon exist; zero mcp.json or skills/ in workdir)
    assert_eq!(
        dir_entry_names(&ws_root)?,
        vec![".prometheon".to_owned(), "README.md".to_owned()]
    );

    #[cfg(not(windows))]
    {
        let captured = tokio::fs::read_to_string(&capture_file).await?;
        assert!(captured.contains(&format!("PLUGIN_DATA={}", plugin_data_dir.display())));
        assert!(captured.contains(&format!("WORKSPACE_ROOT={}", ws_root.display())));
        assert!(captured.contains("RUN_ID=run-lib-01"));
        assert!(captured.contains(&mcp_json_path.to_string_lossy().into_owned()));
        assert!(captured.contains("Read,Glob,Grep,Edit,Write"));
    }

    // Verify CodexHarness passes --sandbox and stages no MCP config (no confirmed flag for it)
    let codex = DefaultHarnessRegistry::default()
        .get(&HarnessId::new("Codex"))
        .ok_or("missing Codex")?;
    let codex_cmd = codex.build_invocation(&AgentInvocation {
        read_only_dirs: None,
        model: None,
        effort: None,
        system_prompt: String::new(),
        prompt: "Review".to_owned(),
        conversation: ConversationMode::Fresh,
        permissions: ToolPermissions {
            read: true,
            edit: false,
            shell: false,
            web: false,
            library_item_ids: Vec::new(),
        },
        working_dir: ws_root.clone(),
        extra_dirs: Vec::new(),
        mcp_servers: vec![McpServerSpec {
            name: "knowledge".to_owned(),
            command: "node".to_owned(),
            args: vec!["server.mjs".to_owned()],
            env_names: Vec::new(),
        }],
        scratch_dir: scratch_dir.clone(),
        resume_session_id: None,
        fork_session: None,
        stdin_prompt: None,
        workspace_root: None,
        sub_agents: None,
    });
    assert!(
        codex_cmd
            .args
            .windows(2)
            .any(|w| w == ["--sandbox", "read-only"])
    );
    assert!(!codex_cmd.args.iter().any(|a| a.contains("mcp")));
    assert!(codex_cmd.scratch_files.is_empty());

    // Verify Consult stripped permissions produce read-only args & zero MCP flags
    let consult_cmd = claude.build_invocation(&AgentInvocation {
        read_only_dirs: None,
        model: None,
        effort: None,
        system_prompt: String::new(),
        prompt: "Consult".to_owned(),
        conversation: ConversationMode::Fresh,
        permissions: ToolPermissions {
            read: true,
            edit: false,
            shell: false,
            web: true,
            library_item_ids: Vec::new(),
        },
        working_dir: ws_root,
        extra_dirs: Vec::new(),
        mcp_servers: Vec::new(),
        scratch_dir,
        resume_session_id: None,
        fork_session: None,
        stdin_prompt: None,
        workspace_root: None,
        sub_agents: None,
    });
    assert!(consult_cmd.scratch_files.is_empty());
    assert!(!consult_cmd.args.iter().any(|a| a == "--mcp-config"));
    assert!(
        consult_cmd
            .args
            .windows(2)
            .any(|w| w == ["--tools", "Read,Glob,Grep,WebFetch,WebSearch,Task"])
    );

    Ok(())
}
