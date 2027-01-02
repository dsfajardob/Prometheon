#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! A project's read-only folders reach every node: Claude's command line as a deny rule, never
//! Codex's (its CLI has no write-deny form), and a folder Claude's rules cannot hold fails the
//! Claude node by name. Session cards run on their own branches in their own worktrees and never
//! touch the user's checkout. Fake CLIs only.

use std::{
    num::NonZeroU32,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    Actor, AgentProfile, AgentRuntimeConfig, BoardColumn, CardExecutionState, CardMoveReason,
    CliProviderDetector, CreateAgentProfileRequest, DeliveryOutcome, DeliveryRecord, EdgeKind,
    EventFilter, EventPayload, EventStore, FlowConfigFile, FlowEdge, FlowEngineBackend, FlowGraph,
    FlowId, FlowNode, FolderLinkStatus, GitIdentityReading, GitIdentitySource, HarnessDetection,
    HarnessId, IdentityOverview, InvocationBudgets, LoginState, NodeId, NodeKind, NodePosition,
    OutputContract, PortId, Project, RetestNotRun, RetestOutcome, RunDetailsResponse, RunStatus,
    Session, SessionCard, SessionCheckpoint, SessionEvent, SessionStatus, ToolPermissions,
    TurnStatus, card_branch_name, default_ports_for_kind, ports, session_branch_name,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, WorkspaceLookup, WorkspaceStore, run_manager::RunLaunch,
    start_daemon_with_detector,
};
use flow_engine::TurnRoundFlowEngine;
use flow_harnesses::HostCliProviderDetector;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

mod support;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

/// A CLI shim that writes its arguments to `<rec>/<node id>.rec`, then runs the fake CLI.
fn install_shim(bin: &Path, rec: &Path, binary: &str) -> TestResult {
    use std::os::unix::fs::PermissionsExt;
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let fake = std::fs::canonicalize(manifest.join("../../tests/fixtures/fake-cli-provider.mjs"))?;
    let (fake, rec) = (fake.display(), rec.display());
    let script = format!(
        "#!/usr/bin/env sh\nfor a in \"$@\"; do echo \"ARG $a\"; done > '{rec}'/\"$FLOW_NODE_ID\".rec\n\
         exec node '{fake}' --provider '{binary}' \"$@\"\n"
    );
    std::fs::write(bin.join(binary), script)?;
    std::fs::set_permissions(bin.join(binary), std::fs::Permissions::from_mode(0o755))?;
    Ok(())
}

async fn send(
    daemon: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Option<Value>,
) -> TestResult<(StatusCode, Value)> {
    let builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, daemon.addr().to_string())
        .header(header::ORIGIN, daemon.origin())
        .header(header::CONTENT_TYPE, "application/json");
    let body = body.map_or_else(Body::empty, |b| Body::from(b.to_string()));
    let response = daemon.router().oneshot(builder.body(body)?).await?;
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 16 * 1024 * 1024).await?;
    if bytes.is_empty() {
        return Ok((status, Value::Null));
    }
    Ok((status, serde_json::from_slice(&bytes)?))
}

async fn agent(
    daemon: &RunningDaemon,
    provider: &str,
    model: &str,
    name: &str,
) -> TestResult<FlowNode> {
    let tools = ToolPermissions {
        read: true,
        edit: true,
        shell: false,
        web: false,
        library_item_ids: Vec::new(),
    };
    let request = CreateAgentProfileRequest {
        project_id: None,
        name: name.to_owned(),
        role: "Worker".to_owned(),
        avatar_cas_hash: None,
        runtime: AgentRuntimeConfig::CliHarness {
            provider: HarnessId::from(provider),
            model: model.to_owned(),
            effort: None,
            system_prompt: String::new(),
            main_prompt: "Do the task.".to_owned(),
            tools,
            asset_worker: None,
        },
        output_contract: OutputContract::Any,
        budgets: InvocationBudgets {
            timeout_secs: NonZeroU32::MIN.saturating_add(29),
            max_turns: None,
            max_consults: None,
        },
        ui_meta: None,
        loop_guard: None,
    };
    let (status, body) = send(
        daemon,
        Method::POST,
        "/api/agents",
        Some(serde_json::to_value(request)?),
    )
    .await?;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let profile: AgentProfile = serde_json::from_value(body)?;
    let kind = NodeKind::Agent {
        agent_id: Some(profile.id),
        overrides: None,
        output_globs: Vec::new(),
        required_output: None,
    };
    let (inputs, outputs) = default_ports_for_kind(&kind);
    let id = NodeId::from(format!("{}_node", provider.to_lowercase()));
    Ok(FlowNode {
        label: id.to_string(),
        id,
        position: NodePosition::default(),
        kind,
        inputs,
        outputs,
        ui_meta: None,
    })
}

/// `start` feeding each agent node, side by side.
fn flow_of(agents: &[FlowNode]) -> FlowGraph {
    let anchor = |id: &str, kind| {
        let (inputs, outputs) = default_ports_for_kind(&kind);
        FlowNode {
            id: NodeId::from(id),
            label: id.to_owned(),
            position: NodePosition::default(),
            kind,
            inputs,
            outputs,
            ui_meta: None,
        }
    };
    let edges = (agents.iter()).map(|a| FlowEdge {
        id: format!("e_{}", a.id),
        source_node: NodeId::from("start"),
        source_port: PortId::from(ports::START_OUT),
        target_node: a.id.clone(),
        target_port: PortId::from(ports::HARNESS_IN_PROMPT),
        kind: EdgeKind::Forward,
        interaction: None,
        when: None,
        is_default: None,
        fan_out: None,
        handoff_mode: None,
    });
    let mut nodes = vec![anchor("start", NodeKind::Start {})];
    nodes.extend(agents.iter().cloned());
    nodes.push(anchor("end", NodeKind::End {}));
    FlowGraph {
        id: FlowId::from("flw_read_only"),
        name: "Read only".to_owned(),
        description: String::new(),
        nodes,
        edges: edges.collect(),
        ui_meta: None,
    }
}

async fn run_to_end(
    daemon: &RunningDaemon,
    ws: &Path,
    flow: FlowGraph,
) -> TestResult<RunDetailsResponse> {
    let launch = RunLaunch::Graph {
        flow: Box::new(flow),
        workspace_root: Some(ws.to_path_buf()),
        session: None,
    };
    let started = daemon
        .state()
        .run_manager
        .start_run(launch)
        .await
        .map_err(|e| format!("{e:?}"))?;
    let (uri, deadline) = (
        format!("/api/runs/{}", started.run_id),
        Instant::now() + Duration::from_secs(30),
    );
    loop {
        let details: RunDetailsResponse =
            serde_json::from_value(send(daemon, Method::GET, &uri, None).await?.1)?;
        if !matches!(
            details.summary.status,
            RunStatus::Queued | RunStatus::Running
        ) || Instant::now() > deadline
        {
            return Ok(details);
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn read_only_folders_reach_claude_as_deny_rules_and_never_codex() -> TestResult {
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (bin, rec, ws, docs, bad) = (
        root.join("bin"),
        root.join("rec"),
        root.join("ws"),
        root.join("docs"),
        root.join("old,docs"),
    );
    for dir in [&bin, &rec, &ws, &docs, &bad] {
        std::fs::create_dir_all(dir)?;
    }
    install_shim(&bin, &rec, "claude")?;
    install_shim(&bin, &rec, "codex")?;
    let detector = Arc::new(HostCliProviderDetector::with_options(
        Some(vec![bin.clone()]),
        Duration::from_millis(1_500),
    ));
    let config = DaemonConfig {
        data_dir: root.join("data"),
        host: "127.0.0.1".to_owned(),
        port: 0,
        static_dir: None,
        allowed_origins: Vec::new(),
        git_config_global: support::test_git_config(),
        plugin_clone_dir: std::env::temp_dir(),
    };
    let daemon = start_daemon_with_detector(support::accepted(config), detector).await?;
    let project = json!({ "name": "Ro", "description": "", "root_path": ws });
    let project: Project = serde_json::from_value(
        send(&daemon, Method::POST, "/api/projects", Some(project))
            .await?
            .1,
    )?;
    let folders = format!("/api/projects/{}/folders", project.id);
    let (claude, codex) = (
        agent(&daemon, "ClaudeCode", "claude-sonnet-4-6", "Claude worker").await?,
        agent(&daemon, "Codex", "gpt-5.4", "Codex worker").await?,
    );

    // (folder linked read-only, nodes run, expected outcome)
    let cases = [
        (&docs, vec![claude.clone(), codex], RunStatus::Succeeded),
        (&bad, vec![claude], RunStatus::Failed),
    ];
    for (folder, nodes, want) in cases {
        let body = json!({ "path": folder, "label": folder.file_name().map(|n| n.to_string_lossy()), "is_primary_output": false, "access": "ReadOnly", "description": "" });
        let (status, linked) = send(&daemon, Method::POST, &folders, Some(body)).await?;
        assert_eq!(status, StatusCode::CREATED, "{linked}");
        let details = run_to_end(&daemon, &ws, flow_of(&nodes)).await?;
        assert_eq!(details.summary.status, want, "{details:?}");
        let claude_node = details
            .nodes
            .iter()
            .find(|n| n.node_id.as_str() == "claudecode_node");
        if want == RunStatus::Failed {
            let error = claude_node
                .and_then(|n| n.error.clone())
                .unwrap_or_default();
            assert!(error.contains(&bad.display().to_string()), "{error}");
            continue;
        }
        let claude_rec = std::fs::read_to_string(rec.join("claudecode_node.rec"))?;
        let deny = format!("ARG --disallowedTools=Edit(/{}/**)", docs.display());
        assert!(claude_rec.contains(&deny), "{claude_rec}");
        // Codex gets no option naming the folder: only its prompt (after `--`) lists it.
        let codex_rec = std::fs::read_to_string(rec.join("codex_node.rec"))?;
        let options = codex_rec.split("ARG --\n").next().unwrap_or_default();
        assert!(
            !options.contains(&docs.display().to_string()),
            "{codex_rec}"
        );
    }
    daemon.shutdown().await;
    Ok(())
}

/// Detects Hermes at the given script.
struct FakeHermes(PathBuf);

#[async_trait]
impl CliProviderDetector for FakeHermes {
    async fn detect(&self) -> Vec<HarnessDetection> {
        vec![HarnessDetection {
            harness_id: HarnessId::new("Hermes"),
            installed: true,
            version: Some("1.0.0-fake".to_owned()),
            resolved_path: Some(self.0.clone()),
            login: LoginState::SignedIn,
            checked_versions: None,
            checked_version_notice: None,
        }]
    }
}

/// Git in `dir` with no global or system config: the identity is the test repository's own.
fn git(dir: &Path, args: &[&str]) -> TestResult<String> {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .stdin(std::process::Stdio::null())
        .output()?;
    let text = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    let err = String::from_utf8_lossy(&out.stderr);
    out.status
        .success()
        .then_some(text)
        .ok_or_else(|| format!("git {args:?}: {err}").into())
}

/// HEAD, the open branch, the index, the status and the files of the user's checkout.
fn checkout_state(ws: &Path) -> TestResult<Vec<String>> {
    let mut state = Vec::new();
    for args in [
        &["rev-parse", "HEAD"][..],
        &["symbolic-ref", "HEAD"],
        &["ls-files", "-s"],
        &["status", "--porcelain", "-uall"],
    ] {
        state.push(git(ws, args)?);
    }
    for file in ["README.md", "staged.txt", "notes.txt", "shared.txt"] {
        state.push(std::fs::read_to_string(ws.join(file)).unwrap_or_default());
    }
    Ok(state)
}

/// A daemon whose Hermes runs `arms` (shell `case` arms on its arguments; anything else prints
/// cards K-1 and K-2), and a session over `ws` of a Cards step and a per-card step of the
/// agent nodes `builders`, each fed by the Cards step (`b<a`: by builder `a`'s text). `extra`
/// fields go into the session's request, except `select_gate` (the Cards step asks which
/// cards to work on), `target` (the branch the workspace folder's
/// binding names), `settings` (the project's, set first), `folders` (more writable folders) and
/// `no_global_identity` (the daemon's sandbox global config holds no identity; else it holds
/// [`support::TEST_GIT_CONFIG`]'s), `check_command` (the workspace folder's) and `code_step`
/// (the per-card step writes code: its checks hold a card).
/// The session delivers only when asked (`Manual`) unless `extra` names a `delivery_policy`
/// or `default_timing` (the request names none). With `k2_after_k1`, K-2 depends on K-1.
async fn cards_session(
    root: &Path,
    ws: &Path,
    arms: &str,
    builders: &[&str],
    extra: Value,
) -> TestResult<(RunningDaemon, Session, Project, Arc<WorkspaceStore>)> {
    use std::os::unix::fs::PermissionsExt;
    let cli = root.join("hermes");
    // With more than one writable folder, the cards name theirs (`at`).
    let dep = if extra.get("k2_after_k1").is_some() {
        r#","depends_on_codes":["K-1"]"#
    } else {
        ""
    };
    // `chain3`: K-1, then K-2 after it, then K-3 after K-2, each with what it must meet.
    let listed = if extra.get("chain3").is_some() {
        r#"[{"code":"K-1","title":"One","brief":"First","acceptance_criteria":"one.txt says one"AT},{"code":"K-2","title":"Two","brief":"Second","depends_on_codes":["K-1"]AT},{"code":"K-3","title":"Three","brief":"Third","depends_on_codes":["K-2"]AT}]"#
    } else {
        r#"[{"code":"K-1","title":"One","brief":"First"AT},{"code":"K-2","title":"Two","brief":"Second"DEPAT}]"#
    };
    let write_cli = |at: &str| {
        let cards = listed.replace("DEP", dep).replace("AT", at);
        let script =
            format!("#!/bin/sh\ncase \"$*\" in {arms} *) printf '%s\\n' '{cards}' ;; esac\n");
        std::fs::write(&cli, script)?;
        std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755))
    };
    write_cli("")?;
    let git_config_global = if extra.get("no_global_identity").is_some() {
        let file = root.join("git-home").join(".gitconfig");
        std::fs::create_dir_all(root.join("git-home"))?;
        std::fs::write(&file, "")?;
        Some(file)
    } else {
        support::test_git_config()
    };
    let config = DaemonConfig {
        data_dir: root.join("data"),
        port: 0,
        git_config_global,
        ..DaemonConfig::default()
    };
    let d =
        start_daemon_with_detector(support::accepted(config), Arc::new(FakeHermes(cli.clone())))
            .await?;
    let link = |from: &str, port: &str, to: &str| json!({"id": to, "from_node": from, "from_port": port, "to_node": to, "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"});
    let (mut agents, mut links) = (Vec::new(), Vec::new());
    // One agent per node: a step names each of its agents once.
    for (id, step) in
        std::iter::once(("plan", "plan")).chain(builders.iter().map(|b| (*b, "build")))
    {
        let (id, from) = id.split_once('<').unwrap_or((id, "plan"));
        let worker = agent(&d, "Hermes", "hermes-default", id).await?;
        let NodeKind::Agent {
            agent_id: Some(agent_id),
            ..
        } = worker.kind
        else {
            return Err("no agent".into());
        };
        agents.push(json!({"node_id": id, "label": id, "agent_id": agent_id, "turn_id": step, "position": {"x": 1, "y": 0}}));
        links.push(if step == "plan" {
            link("start", "out", id)
        } else {
            link(from, "text", id)
        });
    }
    let mut plan = json!({"id": "plan", "order_index": 1, "title": "plan", "description": "", "output_kind": "Cards"});
    if extra.get("select_gate").is_some() {
        plan["gate"] = json!({"kind": "select_items"});
    }
    let build_kind = if extra.get("code_step").is_some() {
        "Code"
    } else {
        "Any"
    };
    let flow: FlowConfigFile = serde_json::from_value(json!({
        "schema_version": 1, "flow_id": "flw_cards", "name": "cards", "description": "", "is_template": false,
        "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
        "turns": [plan,
            {"id": "build", "order_index": 2, "title": "build", "description": "", "output_kind": build_kind, "step_mode": "per_card_loop"}],
        "inputs": [], "loops": [], "agents": agents, "connections": links,
    }))?;
    let graph = serde_json::to_value(TurnRoundFlowEngine.compile_config_to_graph(&flow)?)?;
    let (status, body) = send(&d, Method::POST, "/api/flows", Some(graph)).await?;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let project = json!({"name": "P", "description": "", "root_path": ws});
    let project: Project = serde_json::from_value(
        send(&d, Method::POST, "/api/projects", Some(project))
            .await?
            .1,
    )?;
    let folder = &project.linked_folders.first().ok_or("no folder")?.id;
    let mut req = json!({"project_id": project.id, "flow_id": "flw_cards", "title": "c", "brief": "Goal", "yolo_enabled": false, "turns": [], "delivery_policy": "Manual"});
    for (field, value) in extra.as_object().into_iter().flatten() {
        match field.as_str() {
            "target" => {
                req["folder_bindings"] = json!([{"folder_id": folder, "target_branch": value}]);
            }
            "settings" => {
                let uri = format!("/api/projects/{}", project.id);
                let patch = json!({ "settings": value });
                let (status, body) = send(&d, Method::PATCH, &uri, Some(patch)).await?;
                assert_eq!(status, StatusCode::OK, "{body}");
            }
            "folders" => {
                for path in value.as_array().into_iter().flatten() {
                    let body = json!({"path": path, "label": "second", "is_primary_output": false, "access": "ReadWrite", "description": ""});
                    let uri = format!("/api/projects/{}/folders", project.id);
                    let (status, linked) = send(&d, Method::POST, &uri, Some(body)).await?;
                    assert_eq!(status, StatusCode::CREATED, "{linked}");
                }
                write_cli(&format!(r#","folder_id":"{folder}""#))?;
            }
            "check_command" => {
                let linked = project.linked_folders.first().ok_or("no folder")?;
                let body = json!({"id": folder, "path": linked.path, "label": linked.label, "is_primary_output": true, "access": "ReadWrite", "description": "", "check_command": value});
                let uri = format!("/api/projects/{}/folders/{folder}", project.id);
                let (status, body) = send(&d, Method::PUT, &uri, Some(body)).await?;
                assert_eq!(status, StatusCode::OK, "{body}");
            }
            "no_global_identity" | "k2_after_k1" | "select_gate" | "chain3" | "code_step" => {}
            "default_timing" => {
                req.as_object_mut().map(|r| r.remove("delivery_policy"));
            }
            _ => req[field] = value.clone(),
        }
    }
    let (status, body) = send(&d, Method::POST, "/api/sessions", Some(req)).await?;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(ws).await? else {
        return Err("workspace not open".into());
    };
    Ok((d, serde_json::from_value(body)?, project, store))
}

/// The session's per-card attempts once both cards' runs ended, with the session then.
async fn cards_ended(
    d: &RunningDaemon,
    s: &Session,
    store: &WorkspaceStore,
) -> TestResult<(Vec<SessionCheckpoint>, Session)> {
    let ended = [CardExecutionState::Succeeded, CardExecutionState::Failed];
    let mut per_card = Vec::new();
    for _ in 0..300 {
        per_card = store.db().list_checkpoints(&s.id).await?;
        per_card.retain(|c| c.card_id.is_some());
        if per_card.len() == 2 && per_card.iter().all(|c| ended.contains(&c.state)) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let (_, body) = send(d, Method::GET, &format!("/api/sessions/{}", s.id), None).await?;
    Ok((per_card, serde_json::from_value(body)?))
}

/// The user's checkout sits on `feature`, one commit past `main`, with work in progress; the
/// session targets `main`. A Cards step makes K-1 and K-2; a per-card step runs both at once,
/// each writing `shared.txt`. K-1's work lands on its own branch, then in the session branch; K-2's branch is
/// moved by someone else while it runs, so its compare-and-swap loses: the card fails and the
/// branch stays where it was moved. No app branch holds the `feature` commit, and the user's
/// HEAD, branch, index, edits and files never change.
#[tokio::test]
async fn parallel_cards_work_on_their_own_branches_and_never_touch_the_checkout() -> TestResult {
    if !isolated_git("parallel_cards_work_on_their_own_branches_and_never_touch_the_checkout")? {
        return Ok(());
    }
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let ws = root.join("ws");
    std::fs::create_dir_all(&ws)?;
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["config", "user.name", "T"],
        &["config", "user.email", "t@example.invalid"],
    ] {
        git(&ws, args)?;
    }
    std::fs::write(ws.join("README.md"), "base\n")?;
    git(&ws, &["add", "README.md"])?;
    git(&ws, &["commit", "-q", "-m", "base"])?;
    git(&ws, &["checkout", "-q", "-b", "feature"])?;
    git(
        &ws,
        &["commit", "-q", "--allow-empty", "-m", "feature only"],
    )?;
    let feature = git(&ws, &["rev-parse", "HEAD"])?;
    // The user's work in progress: an edit, a staged file and an untracked one.
    std::fs::write(ws.join("README.md"), "base\nmine\n")?;
    std::fs::write(ws.join("staged.txt"), "staged\n")?;
    git(&ws, &["add", "staged.txt"])?;
    std::fs::write(ws.join("notes.txt"), "notes\n")?;
    let before = checkout_state(&ws)?;

    let arms =
        "*First*) echo one > shared.txt; sleep 2 ;; *Second*) echo two > shared.txt; sleep 2 ;;";
    let (d, s, project, store) =
        cards_session(&root, &ws, arms, &["build"], json!({"target": "main"})).await?;
    let (k1, k2) = (
        card_branch_name(&s.id, "K-1"),
        card_branch_name(&s.id, "K-2"),
    );
    let (k1, k2) = k1.zip(k2).ok_or("no card branch names")?;
    // Once both card runs work, someone else moves K-2's branch.
    let mut moved = String::new();
    for _ in 0..300 {
        let cps = store.db().list_checkpoints(&s.id).await?;
        let working = cps
            .iter()
            .filter(|c| c.card_id.is_some() && c.run_id.is_some());
        if working
            .filter(|c| c.state == CardExecutionState::Running)
            .count()
            == 2
        {
            let head = git(&ws, &["rev-parse", &k2])?;
            let tree = format!("{head}^{{tree}}");
            moved = git(&ws, &["commit-tree", &tree, "-p", &head, "-m", "moved"])?;
            git(
                &ws,
                &["update-ref", &format!("refs/heads/{k2}"), &moved, &head],
            )?;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let (per_card, session) = cards_ended(&d, &s, &store).await?;
    let folder = &project.linked_folders.first().ok_or("no folder")?.id;
    let session_branch = session_branch_name(&s.id);
    // (card, its branch, how its run ends, what its branch holds in shared.txt)
    let cases = [
        ("K-1", &k1, CardExecutionState::Succeeded, Some("one")),
        ("K-2", &k2, CardExecutionState::Failed, None),
    ];
    for (code, name, state, holds) in cases {
        let card = (session.cards.iter())
            .find(|c| c.code == code)
            .ok_or("no card")?;
        let cp = (per_card.iter())
            .find(|c| c.card_id.as_ref() == Some(&card.id))
            .ok_or("no run")?;
        assert_eq!(cp.state, state, "{code}: {cp:?}");
        let wt = store
            .paths()
            .card_worktree(&s.id, folder, &card.id)
            .ok_or("no path")?;
        if let Some(text) = holds {
            // Finished: merged into the session branch, its worktree gone, its branch kept.
            assert_eq!(
                git(&ws, &["show", &format!("{name}:shared.txt")])?,
                text,
                "{code}"
            );
            git(&ws, &["merge-base", "--is-ancestor", name, &session_branch])?;
            assert!(!wt.exists(), "{code}");
        } else {
            assert_eq!(
                git(&wt, &["symbolic-ref", "--short", "HEAD"])?,
                *name,
                "{code}"
            );
            let merged = git(&ws, &["merge-base", "--is-ancestor", name, &session_branch]);
            assert!(merged.is_err(), "{code} was merged");
            let error = cp.error.clone().unwrap_or_default();
            assert!(error.contains("moved while the run worked"), "{error}");
            assert_eq!(git(&ws, &["rev-parse", name.as_str()])?, moved, "{code}");
        }
    }
    for branch in [&session_branch, &k1, &k2] {
        let holds_feature = git(&ws, &["merge-base", "--is-ancestor", &feature, branch]);
        assert!(holds_feature.is_err(), "{branch} holds the feature commit");
    }
    assert_eq!(checkout_state(&ws)?, before);
    d.shutdown().await;
    Ok(())
}

/// Two agents of a card's step work side by side, each writing its own file: the card branch
/// gets both, in one commit whose parents are both snapshots.
#[tokio::test]
async fn a_card_keeps_the_work_of_every_agent_of_its_step() -> TestResult {
    if !isolated_git("a_card_keeps_the_work_of_every_agent_of_its_step")? {
        return Ok(());
    }
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let ws = root.join("ws");
    std::fs::create_dir_all(&ws)?;
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["config", "user.name", "T"],
        &["config", "user.email", "t@example.invalid"],
    ] {
        git(&ws, args)?;
    }
    git(&ws, &["commit", "-q", "--allow-empty", "-m", "base"])?;
    let arms = r#"*First*|*Second*) echo x > "$FLOW_NODE_ID.txt" ;;"#;
    let (d, s, _, store) = cards_session(&root, &ws, arms, &["b_one", "b_two"], json!({})).await?;
    let (per_card, _) = cards_ended(&d, &s, &store).await?;
    for code in ["K-1", "K-2"] {
        assert!(
            per_card
                .iter()
                .all(|c| c.state == CardExecutionState::Succeeded),
            "{per_card:?}"
        );
        let name = card_branch_name(&s.id, code).ok_or("no name")?;
        let files = git(&ws, &["ls-tree", "--name-only", &name])?;
        assert!(
            files.contains("b_one.txt") && files.contains("b_two.txt"),
            "{code}: {files}"
        );
        assert_eq!(
            git(&ws, &["rev-list", "--parents", "-n1", &name])?
                .split(' ')
                .count(),
            3
        );
    }
    d.shutdown().await;
    Ok(())
}

/// In a folder that is not a Git repository the two cards' agents never work at the same time.
#[tokio::test]
async fn cards_in_a_folder_without_git_take_turns() -> TestResult {
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let ws = root.join("ws");
    std::fs::create_dir_all(&ws)?;
    let log = root.join("log");
    let arms = format!(
        "*First*|*Second*) [ -f '{b}' ] && echo overlap >> '{l}'; touch '{b}'; sleep 1; rm '{b}'; echo ran >> '{l}' ;;",
        b = root.join("busy").display(),
        l = log.display()
    );
    let (d, s, _, store) = cards_session(&root, &ws, &arms, &["build"], json!({})).await?;
    let (per_card, _) = cards_ended(&d, &s, &store).await?;
    assert!(
        per_card
            .iter()
            .all(|c| c.state == CardExecutionState::Succeeded),
        "{per_card:?}"
    );
    assert_eq!(std::fs::read_to_string(&log)?, "ran\nran\n");
    d.shutdown().await;
    Ok(())
}

/// A session whose two builders write `shared.txt` with their node's name, in a repository with
/// a test identity, and the card runs once both ended.
async fn shared_file_cards(
    builders: &[&str],
) -> TestResult<(
    TempDir,
    PathBuf,
    RunningDaemon,
    Session,
    Vec<SessionCheckpoint>,
)> {
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let ws = root.join("ws");
    std::fs::create_dir_all(&ws)?;
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["config", "user.name", "T"],
        &["config", "user.email", "t@example.invalid"],
    ] {
        git(&ws, args)?;
    }
    std::fs::write(ws.join("shared.txt"), "base\n")?;
    git(&ws, &["add", "shared.txt"])?;
    git(&ws, &["commit", "-q", "-m", "base"])?;
    let arms =
        r#"*First*|*Second*) echo "$FLOW_NODE_ID" > shared.txt; echo "$FLOW_NODE_ID done" ;;"#;
    let (d, s, _, store) = cards_session(&root, &ws, arms, builders, json!({})).await?;
    let (per_card, _) = cards_ended(&d, &s, &store).await?;
    Ok((tmp, ws, d, s, per_card))
}

/// Builders chained by their text (no shared folder) write one file: the later one's lines win
/// on the card branch.
#[tokio::test]
async fn chained_agents_writing_one_file_leave_the_later_ones_work() -> TestResult {
    if !isolated_git("chained_agents_writing_one_file_leave_the_later_ones_work")? {
        return Ok(());
    }
    let (_tmp, ws, d, s, per_card) = shared_file_cards(&["b_one", "b_two<b_one"]).await?;
    assert!(
        per_card
            .iter()
            .all(|c| c.state == CardExecutionState::Succeeded),
        "{per_card:?}"
    );
    for code in ["K-1", "K-2"] {
        let name = card_branch_name(&s.id, code).ok_or("no name")?;
        assert_eq!(git(&ws, &["show", &format!("{name}:shared.txt")])?, "b_two");
    }
    d.shutdown().await;
    Ok(())
}

/// Builders side by side that write one file conflict: the card fails naming the file, and its
/// branch stays where it was.
#[tokio::test]
async fn parallel_agents_writing_one_file_fail_the_card() -> TestResult {
    if !isolated_git("parallel_agents_writing_one_file_fail_the_card")? {
        return Ok(());
    }
    let (_tmp, ws, d, s, per_card) = shared_file_cards(&["b_one", "b_two"]).await?;
    let session_head = git(&ws, &["rev-parse", &session_branch_name(&s.id)])?;
    for cp in &per_card {
        assert_eq!(cp.state, CardExecutionState::Failed, "{cp:?}");
        let error = cp.error.clone().unwrap_or_default();
        assert!(error.contains("conflict in shared.txt"), "{error}");
    }
    for code in ["K-1", "K-2"] {
        let name = card_branch_name(&s.id, code).ok_or("no name")?;
        assert_eq!(git(&ws, &["rev-parse", &name])?, session_head, "{code}");
    }
    d.shutdown().await;
    Ok(())
}

/// Runs the test `name` again in a child process whose Git reads no global or system config and
/// no identity from the environment, with HOME elsewhere; `true` inside that child.
fn isolated_git(name: &str) -> TestResult<bool> {
    isolated_git_with(name, &[])
}

/// [`isolated_git`] with the variables `set` in the child's environment (never in this one's).
fn isolated_git_with(name: &str, set: &[(&str, &str)]) -> TestResult<bool> {
    if std::env::var_os("PROMETHEON_TEST_ISOLATED_GIT").is_some() {
        return Ok(true);
    }
    let home = TempDir::new()?;
    let mut child = std::process::Command::new(std::env::current_exe()?);
    child
        .args([name, "--exact", "--test-threads=1"])
        .env("PROMETHEON_TEST_ISOLATED_GIT", "1")
        .env("HOME", home.path())
        .env("XDG_CONFIG_HOME", home.path())
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .stdin(std::process::Stdio::null());
    for key in [
        "GIT_AUTHOR_NAME",
        "GIT_AUTHOR_EMAIL",
        "GIT_COMMITTER_NAME",
        "GIT_COMMITTER_EMAIL",
        "EMAIL",
    ] {
        child.env_remove(key);
    }
    child.envs(set.iter().copied());
    let out = child.output()?;
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success() && text.contains("1 passed"),
        "{text}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(false)
}

/// A repository on `main` (with the test identity unless `identity` is false), one commit
/// holding `shared.txt`, and the user's work in progress (an edit, a staged file, an untracked
/// one).
fn user_repo(root: &Path, identity: bool) -> TestResult<PathBuf> {
    let ws = root.join("ws");
    std::fs::create_dir_all(&ws)?;
    git(&ws, &["init", "-q", "-b", "main"])?;
    if identity {
        git(&ws, &["config", "user.name", "T"])?;
        git(&ws, &["config", "user.email", "t@example.invalid"])?;
    }
    std::fs::write(ws.join("shared.txt"), "base\n")?;
    git(&ws, &["add", "shared.txt"])?;
    let id = [
        "-c",
        "user.name=Setup",
        "-c",
        "user.email=setup@example.invalid",
    ];
    git(&ws, &[&id[..], &["commit", "-q", "-m", "base"]].concat())?;
    std::fs::write(ws.join("shared.txt"), "base\nmine\n")?;
    std::fs::write(ws.join("staged.txt"), "staged\n")?;
    git(&ws, &["add", "staged.txt"])?;
    std::fs::write(ws.join("notes.txt"), "notes\n")?;
    Ok(ws)
}

/// Each finished card is merged into the session branch with the daemon's message, as the
/// repository's own identity (author and committer): `--no-ff` keeping the card's commits, or
/// squashed into one commit. Its worktree goes, its branch stays, and the user's checkout is
/// byte-identical.
#[tokio::test]
async fn finished_cards_merge_into_the_session_branch_in_both_attribution_modes() -> TestResult {
    if !isolated_git("finished_cards_merge_into_the_session_branch_in_both_attribution_modes")? {
        return Ok(());
    }
    let me = "T <t@example.invalid>";
    // (mode, subjects on the session branch's first-parent line, parents of each)
    let cases = [
        ("KeepAgentName", ["Merge K-1: One", "Merge K-2: Two"], 2),
        ("UseGitConfig", ["K-1: One", "K-2: Two"], 1),
    ];
    for (mode, subjects, parents) in cases {
        let tmp = TempDir::new()?;
        let root = std::fs::canonicalize(tmp.path())?;
        let ws = user_repo(&root, true)?;
        let base = git(&ws, &["rev-parse", "HEAD"])?;
        let before = checkout_state(&ws)?;
        let arms = r#"*"Card K-1:"*) echo one > one.txt ;; *"Card K-2:"*) echo two > two.txt ;;"#;
        let extra = json!({ "commit_author_mode": mode });
        let (d, s, project, store) = cards_session(&root, &ws, arms, &["build"], extra).await?;
        let (per_card, session) = cards_ended(&d, &s, &store).await?;
        assert!(
            (per_card.iter()).all(|c| c.state == CardExecutionState::Succeeded),
            "{mode}: {per_card:?}"
        );
        let range = format!("{base}..{}", session_branch_name(&s.id));
        let format = "--format=%s|%an <%ae>|%cn <%ce>|%P";
        let log = git(&ws, &["log", "--first-parent", format, &range])?;
        // The Cards step's own work is on the session branch too.
        let mut merges: Vec<(String, usize)> = (log.lines())
            .filter(|line| line.contains("K-"))
            .map(|line| {
                let parts: Vec<&str> = line.split('|').collect();
                assert_eq!(parts.get(1..3), Some(&[me, me][..]), "{mode}: {line}");
                let subject = parts.first().copied().unwrap_or_default().to_owned();
                (subject, parts.get(3).map_or(0, |p| p.split(' ').count()))
            })
            .collect();
        merges.sort();
        let want: Vec<(String, usize)> = subjects.map(|s| (s.to_owned(), parents)).into();
        assert_eq!(merges, want, "{mode}");
        let folder = &project.linked_folders.first().ok_or("no folder")?.id;
        for card in &session.cards {
            let name = card_branch_name(&s.id, &card.code).ok_or("no name")?;
            git(&ws, &["rev-parse", "--verify", &name])?;
            let wt = store.paths().card_worktree(&s.id, folder, &card.id);
            assert!(!wt.ok_or("no path")?.exists(), "{mode}: {}", card.code);
        }
        assert_eq!(checkout_state(&ws)?, before, "{mode}");
        d.shutdown().await;
    }
    Ok(())
}

/// The identity readings of the project's first folder and of the global config, through a
/// fresh read.
async fn read_identities(
    d: &RunningDaemon,
    project: &Project,
) -> TestResult<[Option<GitIdentityReading>; 2]> {
    let uri = format!("/api/git/identity/read?project_id={}", project.id);
    let (status, view) = send(d, Method::POST, &uri, None).await?;
    assert_eq!(status, StatusCode::OK, "{view}");
    let view: IdentityOverview = serde_json::from_value(view)?;
    let folder = view.folders.first().and_then(|f| f.reading.clone());
    Ok([view.global, folder])
}

/// In a repository without an identity of its own, with no identity variables, the reading
/// and both squashed card merges are the daemon's sandbox global identity (A).
#[tokio::test]
async fn a_card_merges_as_the_global_identity_in_a_repository_without_one() -> TestResult {
    if !isolated_git("a_card_merges_as_the_global_identity_in_a_repository_without_one")? {
        return Ok(());
    }
    let (name, email) = ("Prometheon Test", "test@prometheon.invalid");
    let a = format!("{name} <{email}>");
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let ws = user_repo(&root, false)?;
    let base = git(&ws, &["rev-parse", "HEAD"])?;
    let arms = r#"*"Card K-1:"*) echo one > one.txt ;; *"Card K-2:"*) echo two > two.txt ;;"#;
    let extra = json!({ "commit_author_mode": "UseGitConfig" });
    let (d, s, project, store) = cards_session(&root, &ws, arms, &["build"], extra).await?;
    for reading in read_identities(&d, &project).await? {
        let reading = reading.ok_or("no identity read")?;
        let got = (
            reading.identity.name.as_str(),
            reading.identity.email.as_str(),
        );
        assert_eq!(got, (name, email), "{reading:?}");
        assert_eq!(reading.source, GitIdentitySource::Global, "{reading:?}");
    }
    let (per_card, _) = cards_ended(&d, &s, &store).await?;
    assert!(
        (per_card.iter()).all(|c| c.state == CardExecutionState::Succeeded),
        "{per_card:?}"
    );
    let range = format!("{base}..{}", session_branch_name(&s.id));
    let format = "--format=%s|%an <%ae>|%cn <%ce>";
    let log = git(&ws, &["log", "--first-parent", format, &range])?;
    let merges: Vec<&str> = log.lines().filter(|line| line.contains("K-")).collect();
    assert_eq!(merges.len(), 2, "{log}");
    for line in merges {
        let parts: Vec<&str> = line.split('|').collect();
        assert_eq!(
            parts.get(1..3),
            Some(&[a.as_str(), a.as_str()][..]),
            "{line}"
        );
    }
    d.shutdown().await;
    Ok(())
}

/// Identity variables of the daemon (B) neither make an identity reading nor let a card merge.
/// The primary folder has an identity of its own and the second folder has none: B would get the
/// second folder past an identity check that read the environment, and the primary folder's merge
/// would then go through before the second one failed. The check reads as the commit does, so
/// both cards are refused before any merge (Blocked, "missing Git identity") and no session
/// branch of any folder moves.
#[tokio::test]
async fn identity_variables_of_the_daemon_neither_read_nor_merge() -> TestResult {
    let b = [
        ("GIT_AUTHOR_NAME", "B"),
        ("GIT_AUTHOR_EMAIL", "b@x"),
        ("GIT_COMMITTER_NAME", "B"),
        ("GIT_COMMITTER_EMAIL", "b@x"),
        ("EMAIL", "b@x"),
    ];
    if !isolated_git_with(
        "identity_variables_of_the_daemon_neither_read_nor_merge",
        &b,
    )? {
        return Ok(());
    }
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let ws = user_repo(&root, true)?;
    // A second folder with no identity of its own (its first commit names one only for itself).
    let other = root.join("other");
    std::fs::create_dir_all(&other)?;
    for args in [
        &["init", "-q", "-b", "main"][..],
        &[
            "-c",
            "user.name=Setup",
            "-c",
            "user.email=setup@example.invalid",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "other",
        ],
    ] {
        git(&other, args)?;
    }
    let arms = r#"*"Card K-1:"*) echo one > one.txt ;; *"Card K-2:"*) echo two > two.txt ;;"#;
    let extra = json!({ "commit_author_mode": "UseGitConfig", "no_global_identity": true,
        "folders": [other] });
    let (d, s, _, store) = cards_session(&root, &ws, arms, &["build"], extra).await?;
    let project_id = s.project_id.clone().ok_or("no project")?;
    let (_, project) = send(
        &d,
        Method::GET,
        &format!("/api/projects/{project_id}"),
        None,
    )
    .await?;
    let project: Project = serde_json::from_value(project)?;
    // The global config is empty and B is not an identity: only the primary folder's own counts.
    let uri = format!("/api/git/identity/read?project_id={}", project.id);
    let (status, view) = send(&d, Method::POST, &uri, None).await?;
    assert_eq!(status, StatusCode::OK, "{view}");
    let view: IdentityOverview = serde_json::from_value(view)?;
    assert_eq!(view.global, None);
    let reading = |path: &Path| {
        (view.folders.iter())
            .find(|f| f.path == path)
            .map(|f| f.reading.as_ref().map(|r| r.identity.name.clone()))
    };
    assert_eq!(reading(&ws), Some(Some("T".to_owned())), "{view:?}");
    assert_eq!(reading(&other), Some(None), "{view:?}");

    let (per_card, mut session) = cards_ended(&d, &s, &store).await?;
    assert!(
        (per_card.iter()).all(|c| c.state == CardExecutionState::Succeeded),
        "{per_card:?}"
    );
    for _ in 0..100 {
        let (_, body) = send(&d, Method::GET, &format!("/api/sessions/{}", s.id), None).await?;
        session = serde_json::from_value(body)?;
        if (session.cards.iter()).all(|c| c.column == BoardColumn::Blocked) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(session.cards.len(), 2);
    for card in &session.cards {
        assert_eq!(card.column, BoardColumn::Blocked, "{}", card.code);
        let note = format!("{} was not merged into ", card.code);
        let noted = (session.turns.iter())
            .flat_map(|t| t.activity.iter())
            .any(|a| a.text.starts_with(&note) && a.text.contains("missing Git identity"));
        assert!(noted, "{}: {:?}", card.code, session.turns);
    }
    let session_branch = session_branch_name(&s.id);
    let merges = git(
        &ws,
        &["log", "--first-parent", "--format=%s", &session_branch],
    )?;
    assert_eq!(
        merges.lines().filter(|l| l.contains("K-")).count(),
        0,
        "{merges}"
    );
    let main = git(&other, &["rev-parse", "main"])?;
    assert_eq!(git(&other, &["rev-parse", &session_branch])?, main);
    d.shutdown().await;
    Ok(())
}

/// A card is not merged, anywhere, when it adds a file the project's clean-code patterns
/// forbid, its work conflicts with a card merged before it, the repository has no identity, or
/// the session branch of another folder is checked out: no session branch holds its work, it
/// is not Done, and its turn says why. Forbidden files and conflicts are its agent's to fix
/// (the check fails, with a repair); the rest is the user's: the card's work stands (no repair,
/// no rejection), and it waits in Blocked ("Needs you") until the merge can be made.
#[tokio::test]
async fn a_refused_card_merges_nowhere_and_is_not_done() -> TestResult {
    if !isolated_git("a_refused_card_merges_nowhere_and_is_not_done")? {
        return Ok(());
    }
    let distinct = r#"*"Card K-1:"*) echo one > one.txt; sleep 2 ;; *"Card K-2:"*) echo two > two.txt; sleep 2 ;;"#;
    // (case, what the cards write, cards refused, what their turn's note names, the agent's)
    let cases = [
        (
            "clean code",
            r#"*"Card K-1:"*) echo n > agent-notes.md ;; *"Card K-2:"*) echo two > two.txt ;;"#,
            1,
            "agent-notes.md (",
            true,
        ),
        (
            "conflict",
            r#"*"Card K-1:"*) echo one > shared.txt ;; *"Card K-2:"*) echo two > shared.txt ;;"#,
            1,
            "shared.txt (conflicts with",
            true,
        ),
        ("no identity", distinct, 2, "missing Git identity", false),
        (
            "identity later",
            r#"*"Card K-1:"*) echo one > shared.txt ;; *"Card K-2:"*) echo two > shared.txt ;;"#,
            2,
            "missing Git identity",
            false,
        ),
        (
            "second folder busy",
            distinct,
            2,
            "is checked out at",
            false,
        ),
    ];
    for (case, arms, refused, why, agents) in cases {
        let tmp = TempDir::new()?;
        let root = std::fs::canonicalize(tmp.path())?;
        let ws = user_repo(&root, !case.contains("identity"))?;
        let other = root.join("other");
        std::fs::create_dir_all(&other)?;
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["config", "user.name", "T"],
            &["config", "user.email", "t@example.invalid"],
            &["commit", "-q", "--allow-empty", "-m", "other"],
        ] {
            git(&other, args)?;
        }
        let before = checkout_state(&ws)?;
        let mut extra = json!({ "settings": { "clean_code_patterns": ["*notes*.md"] } });
        if case == "second folder busy" {
            extra["folders"] = json!([other]);
        }
        if case.contains("identity") {
            extra["no_global_identity"] = json!(true);
        }
        let (d, s, project, store) = cards_session(&root, &ws, arms, &["build"], extra).await?;
        let session_branch = session_branch_name(&s.id);
        if case == "second folder busy" {
            // Someone checks out the other folder's session branch while the cards work.
            let mut added = false;
            for _ in 0..100 {
                let busy = root.join("busy").display().to_string();
                if git(&other, &["worktree", "add", "-q", &busy, &session_branch]).is_ok() {
                    added = true;
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            assert!(added, "the other folder never got the session branch");
        }
        let (per_card, mut session) = cards_ended(&d, &s, &store).await?;
        let state = |c: &SessionCheckpoint| (c.state, c.output_validation.len());
        let refused_cards: Vec<_> = if agents {
            (per_card.iter())
                .filter(|c| c.state == CardExecutionState::Failed)
                .filter_map(|c| c.card_id.clone())
                .collect()
        } else {
            // Its agent's work passed once and is never asked again.
            assert!(
                (per_card.iter()).all(|c| state(c) == (CardExecutionState::Succeeded, 1)),
                "{case}: {per_card:?}"
            );
            for _ in 0..100 {
                let (_, body) =
                    send(&d, Method::GET, &format!("/api/sessions/{}", s.id), None).await?;
                session = serde_json::from_value(body)?;
                if session
                    .cards
                    .iter()
                    .all(|c| c.column == BoardColumn::Blocked)
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            session.cards.iter().map(|c| c.id.clone()).collect()
        };
        assert_eq!(refused_cards.len(), refused, "{case}: {per_card:?}");
        for card in session
            .cards
            .iter()
            .filter(|c| refused_cards.contains(&c.id))
        {
            assert_ne!(card.column, BoardColumn::Done, "{case}");
            if !agents {
                assert_eq!(card.column, BoardColumn::Blocked, "{case}");
                assert_eq!((card.qa_passed, card.sent_back_count), (None, 0), "{case}");
            }
            let name = card_branch_name(&s.id, &card.code).ok_or("no name")?;
            let merged = git(
                &ws,
                &["merge-base", "--is-ancestor", &name, &session_branch],
            );
            assert!(merged.is_err(), "{case}: {} was merged", card.code);
            let note = format!("{} was not merged into ", card.code);
            let noted = (session.turns.iter())
                .flat_map(|t| t.activity.iter())
                .any(|a| a.text.starts_with(&note) && a.text.contains(why));
            assert!(noted, "{case}: {:?}", session.turns);
        }
        if !agents {
            let repaired = (session.turns.iter())
                .flat_map(|t| t.activity.iter())
                .any(|a| a.text.starts_with("Asked for a repair"));
            assert!(!repaired, "{case}: {:?}", session.turns);
        }
        let merges = git(
            &ws,
            &["log", "--first-parent", "--format=%s", &session_branch],
        )?;
        let merges = merges.lines().filter(|l| l.contains("K-")).count();
        assert_eq!(merges, 2 - refused, "{case}");
        if case == "second folder busy" {
            let main = git(&other, &["rev-parse", "main"])?;
            assert_eq!(git(&other, &["rev-parse", &session_branch])?, main);
        }
        assert_eq!(checkout_state(&ws)?, before, "{case}");
        if case == "no identity" {
            deleting_the_session_removes_its_clean_card_worktrees(
                &d, &s, &session, &project, &store, &ws,
            )
            .await?;
        }
        if case == "identity later" {
            a_conflict_found_once_the_identity_is_set_sends_the_card_back(&d, &s, &store, &ws)
                .await?;
        }
        d.shutdown().await;
    }
    Ok(())
}

/// Both cards wait in Blocked for an identity; the user sets one and lets the session go on
/// (a pause and a resume wake its driver; no card is moved by hand): the merges are tried
/// again. Whichever merges first goes Done; the other now conflicts with it, which is its
/// agent's to fix: it is sent back to work (its unit runs again, told why), never held in
/// Blocked for a merge, and ends failed (Blocked as failed) once its repair conflicts too, so
/// the session waits on nothing. Which card wins is up
/// to the scheduler, so the test names them only once one has failed.
async fn a_conflict_found_once_the_identity_is_set_sends_the_card_back(
    d: &RunningDaemon,
    s: &Session,
    store: &WorkspaceStore,
    ws: &Path,
) -> TestResult {
    git(ws, &["config", "user.name", "T"])?;
    git(ws, &["config", "user.email", "t@example.invalid"])?;
    let uri = format!("/api/sessions/{}", s.id);
    for control in ["pause", "resume"] {
        if control == "resume" {
            status_is(d, s, SessionStatus::Paused).await?;
        }
        let (status, body) = send(d, Method::POST, &format!("{uri}/{control}"), None).await?;
        assert_eq!(status, StatusCode::ACCEPTED, "{control}: {body}");
    }
    let mut ended = None;
    for _ in 0..1200 {
        let cps = store.db().list_checkpoints(&s.id).await?;
        let failed = (cps.iter()).find(|c| {
            c.card_id.is_some() && c.attempt.get() >= 2 && c.state == CardExecutionState::Failed
        });
        if let Some(cp) = failed {
            ended = Some(cp.clone());
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let ended = ended.ok_or("no card was sent back and failed")?;
    assert!(ended.run_id.is_some(), "{ended:?}");
    let loser_id = ended.card_id.clone().ok_or("no card id")?;
    // Its failed attempt is saved just before its card's move to Blocked: read until it is there.
    let mut session = None;
    for _ in 0..100 {
        let (_, body) = send(d, Method::GET, &uri, None).await?;
        let read: Session = serde_json::from_value(body)?;
        let blocked = |c: &SessionCard| c.id == loser_id && c.column == BoardColumn::Blocked;
        if read.cards.iter().any(blocked) {
            session = Some(read);
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let session = session.ok_or("the card that failed never reached Blocked")?;
    let loser = (session.cards.iter())
        .find(|c| c.id == loser_id)
        .ok_or("no losing card")?;
    let winner = (session.cards.iter())
        .find(|c| c.id != loser_id)
        .ok_or("no winning card")?;
    assert_eq!(winner.column, BoardColumn::Done, "{}", winner.code);
    assert_ne!(loser.column, BoardColumn::Done, "{}", loser.code);
    let activity: Vec<&str> = (session.turns.iter())
        .flat_map(|t| t.activity.iter())
        .map(|a| a.text.as_str())
        .collect();
    let lead = format!("{} was not merged into ", loser.code);
    let sent = (activity.iter()).any(|a| a.starts_with(&lead) && a.contains("Its agent is asked"));
    assert!(sent, "{activity:?}");
    // Out of Blocked by the run: the winner finished, the loser sent back to its agent.
    let log = session_log(store, s).await?;
    // Its repair conflicted too: its unit failed for good, so it is Blocked as failed (never
    // as a merge only the user can unblock).
    let last = log.iter().rev().find_map(|e| {
        if let SessionEvent::CardMoved {
            card_id,
            to,
            reason,
            ..
        } = e
            && card_id == &loser.id
        {
            Some((*to, *reason))
        } else {
            None
        }
    });
    let failed = (BoardColumn::Blocked, Some(CardMoveReason::Failed));
    assert_eq!(
        (loser.column, last),
        (failed.0, Some(failed)),
        "{}",
        loser.code
    );
    let moved_out = |card: &SessionCard| -> Vec<_> {
        let out = log.iter().filter_map(|e| {
            if let SessionEvent::CardMoved {
                card_id,
                from: BoardColumn::Blocked,
                to,
                by,
                reason,
                ..
            } = e
                && card_id == &card.id
            {
                Some((*to, by.clone(), *reason))
            } else {
                None
            }
        });
        out.collect()
    };
    let finished = (
        BoardColumn::Done,
        Actor::System,
        Some(CardMoveReason::Finished),
    );
    let sent_back = (
        BoardColumn::InProgress,
        Actor::System,
        Some(CardMoveReason::SentBackToFix),
    );
    assert_eq!(moved_out(winner), [finished]);
    assert_eq!(moved_out(loser), [sent_back]);
    // A conflict is the builder's as today, never a re-test, and its brief names what landed.
    let retest_failed = |e: &SessionEvent| {
        matches!(
            e,
            SessionEvent::CardRetestFinished {
                outcome: RetestOutcome::Failed { .. },
                ..
            }
        )
    };
    assert!(!log.iter().any(retest_failed), "{log:?}");
    let landed = format!("with work that landed meanwhile: {}", winner.code);
    let briefed = log.iter().any(|e| {
        matches!(e, SessionEvent::CardMoved { card_id, reason: Some(CardMoveReason::SentBackToFix), comment: Some(brief), .. }
            if card_id == &loser.id && brief.contains(&landed))
    });
    assert!(briefed, "{log:?}");
    let session_branch = session_branch_name(&s.id);
    for (code, merged) in [(winner.code.as_str(), true), (loser.code.as_str(), false)] {
        let name = card_branch_name(&s.id, code).ok_or("no name")?;
        let is = git(ws, &["merge-base", "--is-ancestor", &name, &session_branch]);
        assert_eq!(is.is_ok(), merged, "{code}");
    }
    Ok(())
}

/// A person returns K-1 to the Backlog, with a comment, while its fake CLI works on it: the
/// CLI's process is gone, the card is on the Backlog with the move logged as the person's
/// return, its branch and worktree stay, and the round goes on without it: K-2 is merged and
/// Done, the step completes and K-1 never runs again in it. A returned card is left for the
/// next round (WORK-06), so with one round the session stops at its limit.
#[tokio::test]
async fn a_card_returned_while_it_runs_is_cut_and_the_round_goes_on_without_it() -> TestResult {
    if !isolated_git("a_card_returned_while_it_runs_is_cut_and_the_round_goes_on_without_it")? {
        return Ok(());
    }
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let ws = user_repo(&root, true)?;
    let (pid_file, go) = (root.join("k1.pid"), root.join("go"));
    let arms = format!(
        r#"*"Card K-1:"*) echo $$ > '{}'; echo one > one.txt; i=0; while [ ! -f '{}' ] && [ $i -lt 600 ]; do sleep 0.1; i=$((i+1)); done ;; *"Card K-2:"*) echo two > two.txt ;;"#,
        pid_file.display(),
        go.display()
    );
    let one_round = json!({"max_rounds": 1});
    let (d, s, _, store) = cards_session(&root, &ws, &arms, &["build"], one_round).await?;
    let mut pid = String::new();
    for _ in 0..300 {
        pid = std::fs::read_to_string(&pid_file)
            .unwrap_or_default()
            .trim()
            .to_owned();
        if !pid.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(!pid.is_empty(), "K-1's CLI never started");
    let uri = format!("/api/sessions/{}", s.id);
    let session: Session = serde_json::from_value(send(&d, Method::GET, &uri, None).await?.1)?;
    let k1 = (session.cards.iter())
        .find(|c| c.code == "K-1")
        .ok_or("no K-1")?;
    let back = format!("{uri}/cards/{}/return", k1.id);
    let (status, body) = send(&d, Method::POST, &back, Some(json!({"comment": "Not now"}))).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    let mut gone = false;
    for _ in 0..100 {
        let alive = std::process::Command::new("kill")
            .args(["-0", &pid])
            .stderr(std::process::Stdio::null())
            .status()?;
        if !alive.success() {
            gone = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(gone, "K-1's CLI {pid} outlived the return");
    let done = ended(&d, &s, SessionStatus::StoppedAtLimit).await?;
    let column = |code: &str| {
        (done.cards.iter())
            .find(|c| c.code == code)
            .map(|c| c.column)
    };
    assert_eq!(
        (column("K-1"), column("K-2")),
        (Some(BoardColumn::Backlog), Some(BoardColumn::Done))
    );
    let moves: Vec<_> = (session_log(&store, &s).await?.into_iter())
        .filter_map(|e| {
            if let SessionEvent::CardMoved {
                card_id,
                from,
                to,
                by,
                reason,
                comment,
                ..
            } = e
                && card_id == k1.id
            {
                Some((from, to, by, reason, comment))
            } else {
                None
            }
        })
        .collect();
    // Its unit's start moved it In progress; the person's return, back to the Backlog.
    let (backlog, working) = (BoardColumn::Backlog, BoardColumn::InProgress);
    let started = (
        backlog,
        working,
        Actor::System,
        Some(CardMoveReason::Started),
        None,
    );
    let why = (Some(CardMoveReason::Returned), Some("Not now".to_owned()));
    let returned = (working, backlog, Actor::User, why.0, why.1);
    assert_eq!(moves, [started, returned]);
    // Its one attempt in the round, ended by the return; the step completed without it.
    let k1_attempts: Vec<_> = (store.db().list_checkpoints(&s.id).await?.into_iter())
        .filter(|c| c.card_id.as_ref() == Some(&k1.id))
        .map(|c| (c.attempt.get(), c.state))
        .collect();
    assert_eq!(k1_attempts, [(1, CardExecutionState::Failed)]);
    assert!(
        done.turns.iter().all(|t| t.status == TurnStatus::Done),
        "{:?}",
        done.turns
    );
    let branch = card_branch_name(&s.id, "K-1").ok_or("no name")?;
    git(
        &ws,
        &["rev-parse", "--verify", &format!("refs/heads/{branch}")],
    )?;
    let worktrees = git(&ws, &["worktree", "list", "--porcelain"])?;
    assert!(
        worktrees.contains(&format!("branch refs/heads/{branch}")),
        "{worktrees}"
    );
    let session_branch = session_branch_name(&s.id);
    let k2 = card_branch_name(&s.id, "K-2").ok_or("no name")?;
    git(&ws, &["merge-base", "--is-ancestor", &k2, &session_branch])?;
    d.shutdown().await;
    Ok(())
}

/// The session is deleted while its two cards still have worktrees, K-1's with an edit: K-2's
/// checkout is removed (Git no longer lists it), K-1's is kept with the edit, and both card
/// branches stay.
async fn deleting_the_session_removes_its_clean_card_worktrees(
    d: &RunningDaemon,
    s: &Session,
    session: &Session,
    project: &Project,
    store: &WorkspaceStore,
    ws: &Path,
) -> TestResult {
    let folder = &project.linked_folders.first().ok_or("no folder")?.id;
    let wt = |code: &str| -> TestResult<PathBuf> {
        let card = (session.cards.iter())
            .find(|c| c.code == code)
            .ok_or("no card")?;
        let path = store.paths().card_worktree(&s.id, folder, &card.id);
        Ok(path.ok_or("no path")?)
    };
    let (k1, k2) = (wt("K-1")?, wt("K-2")?);
    assert!(k1.exists() && k2.exists());
    std::fs::write(k1.join("mine.txt"), "edit\n")?;
    // A link among them to a clean checkout of a card branch outside: never followed.
    let outside = ws.parent().ok_or("no parent")?.join("outside");
    let extra = format!("{}X9", card_branch_name(&s.id, "K-").ok_or("no name")?);
    let outside_path = outside.to_str().ok_or("path")?;
    git(
        ws,
        &["worktree", "add", "-q", "-b", &extra, outside_path, "main"],
    )?;
    let link = k2.parent().ok_or("no parent")?.join("crd_link");
    std::os::unix::fs::symlink(&outside, &link)?;
    let uri = format!("/api/sessions/{}", s.id);
    let (status, body) = send(d, Method::DELETE, &uri, None).await?;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert!(!k2.exists());
    assert_eq!(std::fs::read_to_string(k1.join("mine.txt"))?, "edit\n");
    let listed = git(ws, &["worktree", "list", "--porcelain"])?;
    let k2_name = k2
        .file_name()
        .ok_or("no name")?
        .to_string_lossy()
        .into_owned();
    assert!(!listed.contains(&k2_name), "{listed}");
    assert!(listed.contains(outside_path), "{listed}");
    assert!(outside.join("shared.txt").exists());
    for code in ["K-1", "K-2"] {
        let name = card_branch_name(&s.id, code).ok_or("no name")?;
        git(ws, &["rev-parse", "--verify", &name])?;
    }
    Ok(())
}

/// The session once its driver finished it (deliveries after a card's merge come before).
async fn completed(d: &RunningDaemon, s: &Session) -> TestResult<Session> {
    ended(d, s, SessionStatus::Completed).await
}

/// Polls the session until it has the `status` it ends with.
async fn ended(d: &RunningDaemon, s: &Session, status: SessionStatus) -> TestResult<Session> {
    let uri = format!("/api/sessions/{}", s.id);
    for _ in 0..300 {
        let session: Session = serde_json::from_value(send(d, Method::GET, &uri, None).await?.1)?;
        if session.status == status {
            return Ok(session);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err(format!("the session did not end {status:?}").into())
}

/// The session's logged events.
async fn session_log(store: &WorkspaceStore, s: &Session) -> TestResult<Vec<SessionEvent>> {
    let filter = EventFilter {
        session_id: Some(s.id.clone()),
        run_id: None,
    };
    let stored = store
        .db()
        .event_store()
        .replay(&filter, 0, u32::MAX)
        .await?;
    Ok((stored.into_iter())
        .filter_map(|e| match e.payload {
            EventPayload::Session(event) => Some(event),
            EventPayload::Run(_) => None,
        })
        .collect())
}

/// The outcomes of the session's deliveries, in the order they finished.
fn delivery_outcomes(log: &[SessionEvent]) -> Vec<DeliveryOutcome> {
    let outcome = |e: &SessionEvent| {
        if let SessionEvent::DeliveryFinished { outcome, .. } = e {
            Some(outcome.clone())
        } else {
            None
        }
    };
    log.iter().filter_map(outcome).collect()
}

/// Default timing (after each card): K-1 is delivered into `main` once Done; K-2, which comes
/// after it and changes the file the user is editing, is refused, and the user's checkout keeps
/// its branch and work. Once the edit is gone, Try again (`POST /deliver`) delivers it; the
/// history lists each card once and the target picker lists `main` without the app's branches.
#[tokio::test]
async fn done_cards_are_delivered_and_try_again_delivers_what_was_refused() -> TestResult {
    if !isolated_git("done_cards_are_delivered_and_try_again_delivers_what_was_refused")? {
        return Ok(());
    }
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let ws = user_repo(&root, true)?;
    let arms = r#"*"Card K-1:"*) echo one > one.txt ;; *"Card K-2:"*) echo two > shared.txt ;;"#;
    let extra = json!({ "default_timing": true, "k2_after_k1": true });
    let (d, s, project, store) = cards_session(&root, &ws, arms, &["build"], extra).await?;
    let session = completed(&d, &s).await?;
    let outcomes = delivery_outcomes(&session_log(&store, &s).await?);
    let delivered = (outcomes.iter()).position(|o| matches!(o, DeliveryOutcome::Delivered { .. }));
    let refused = (outcomes.iter()).position(
        |o| matches!(o, DeliveryOutcome::Refused { files: Some(f), .. } if f == &["shared.txt"]),
    );
    assert!(
        matches!((delivered, refused), (Some(a), Some(b)) if a < b),
        "{outcomes:?}"
    );
    assert_eq!(git(&ws, &["show", "main:one.txt"])?, "one");
    assert_eq!(git(&ws, &["show", "main:shared.txt"])?, "base");
    assert_eq!(git(&ws, &["symbolic-ref", "HEAD"])?, "refs/heads/main");
    let status = git(&ws, &["status", "--porcelain", "-uall"])?;
    assert_eq!(status, "M shared.txt\nA  staged.txt\n?? notes.txt");

    git(&ws, &["checkout", "--", "shared.txt"])?;
    let deliver = format!("/api/sessions/{}/deliver", s.id);
    let (status, body) = send(&d, Method::POST, &deliver, None).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    let folder = &project.linked_folders.first().ok_or("no folder")?.id;
    assert_eq!(body["results"][0]["folder_id"], json!(folder), "{body}");
    assert_eq!(
        body["results"][0]["outcome"]["outcome"], "delivered",
        "{body}"
    );
    assert_eq!(git(&ws, &["show", "main:shared.txt"])?, "two");

    let uri = format!("/api/sessions/{}/deliveries", s.id);
    let (status, body) = send(&d, Method::GET, &uri, None).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    let records: Vec<DeliveryRecord> = serde_json::from_value(body)?;
    let mut cards: Vec<_> = (records.iter())
        .flat_map(|r| r.cards.clone().unwrap_or_default())
        .collect();
    cards.sort();
    let mut want: Vec<_> = session.cards.iter().map(|c| c.id.clone()).collect();
    want.sort();
    assert_eq!((cards, records.len()), (want, 2));
    assert!(records.iter().all(|r| r.folder_id.as_ref() == Some(folder)));

    let uri = format!("/api/projects/{}/folders/{folder}/branches", project.id);
    let (status, body) = send(&d, Method::GET, &uri, None).await?;
    assert_eq!((status, body), (StatusCode::OK, json!(["main"])));
    d.shutdown().await;
    Ok(())
}

/// Landing on Done (the default timing, after each card): K-1, K-2 and K-3, one after another,
/// land on `main` as three commits in that order, each named for its card, with its brief, the
/// criteria it met and the session trailers, which Git reads back. Each delivery's last event
/// comes once its record is kept: a status read it triggers already sees the cards it brought.
/// The status names the commit of each card and the session reads round 1 as delivered. Taking
/// K-2 back reverts its commit alone, in one commit: K-1 and K-3 stay on `main`, delivered, with
/// their commits named.
/// In both attribution modes: a card merged with its agent's commits kept, or squashed.
#[tokio::test]
async fn each_card_lands_on_the_target_as_its_own_commit_and_one_is_taken_back() -> TestResult {
    if !isolated_git("each_card_lands_on_the_target_as_its_own_commit_and_one_is_taken_back")? {
        return Ok(());
    }
    for mode in ["KeepAgentName", "UseGitConfig"] {
        each_card_lands_in(mode)
            .await
            .map_err(|e| format!("{mode}: {e}"))?;
    }
    Ok(())
}

async fn each_card_lands_in(mode: &str) -> TestResult {
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let ws = user_repo(&root, true)?;
    // K-1 waits a second, so the test listens before the first landing.
    let arms = r#"*"Card K-1:"*) sleep 1; echo one > one.txt ;; *"Card K-2:"*) echo two > two.txt ;; *"Card K-3:"*) echo three > three.txt ;;"#;
    let extra = json!({ "default_timing": true, "chain3": true, "commit_author_mode": mode });
    let (d, s, _project, store) = cards_session(&root, &ws, arms, &["build"], extra).await?;
    let mut events = store.db().event_store().subscribe();
    let status_uri = format!("/api/sessions/{}/delivery-status", s.id);
    let deliveries_uri = format!("/api/sessions/{}/deliveries", s.id);
    let mut announced = 0;
    while announced < 3 {
        let stored = tokio::time::timeout(Duration::from_secs(60), events.recv()).await??;
        let EventPayload::Session(SessionEvent::DeliveryRecorded { delivery_id }) = stored.payload
        else {
            continue;
        };
        let records: Vec<DeliveryRecord> =
            serde_json::from_value(send(&d, Method::GET, &deliveries_uri, None).await?.1)?;
        let record = (records.iter())
            .find(|r| r.delivery_id == delivery_id)
            .ok_or("a delivery announced before its record was kept")?;
        let (_, status) = send(&d, Method::GET, &status_uri, None).await?;
        for card in record.cards.iter().flatten() {
            let delivered = status[0]["delivered"].as_array().into_iter().flatten();
            assert!(
                delivered.clone().any(|c| c == card.as_str()),
                "{card} delivered when announced: {status}"
            );
        }
        announced += 1;
    }
    let session = completed(&d, &s).await?;
    let id_of = |code: &str| {
        (session.cards.iter())
            .find(|c| c.code == code)
            .map(|c| c.id.clone())
            .ok_or(format!("no {code}"))
    };
    let (k1, k2, k3) = (id_of("K-1")?, id_of("K-2")?, id_of("K-3")?);
    // Each card went Done with the head its unit's end merged recorded.
    for card in &session.cards {
        let merged = (card.folder_commits.iter().flatten()).any(|c| c.merged_head_sha.is_some());
        assert!(merged, "{}: {:?}", card.code, card.folder_commits);
    }
    let base = git(&ws, &["rev-list", "--max-parents=0", "main"])?;
    let range = format!("{base}..main");
    let subjects = git(&ws, &["log", "--format=%s", &range])?;
    assert_eq!(subjects, "K-3: Three\nK-2: Two\nK-1: One");
    let heads = git(&ws, &["log", "--format=%H", &range])?;
    let heads: Vec<&str> = heads.lines().collect();
    let body = git(&ws, &["log", "-1", "--format=%B", "main~2"])?;
    let trailer = format!("Prometheon-Session: {}", s.id);
    assert!(
        body.starts_with("K-1: One\n\nFirst\n\nAcceptance criteria met:\n- one.txt says one\n\n")
            && body.contains(&trailer),
        "{body}"
    );
    for (path, text) in [
        ("one.txt", "one"),
        ("two.txt", "two"),
        ("three.txt", "three"),
    ] {
        assert_eq!(git(&ws, &["show", &format!("main:{path}")])?, text);
    }
    // Git reads each commit's trailers back: the session, and the session tip it squashed.
    for head in &heads {
        let read = |key: &str| {
            let format = format!("--format=%(trailers:key={key},valueonly)");
            git(&ws, &["log", "-1", &format, head])
        };
        assert_eq!(read("Prometheon-Session")?.trim(), s.id.as_str());
        let tip = read("Prometheon-Session-Head")?;
        assert_eq!(
            git(&ws, &["cat-file", "-t", tip.trim()])?,
            "commit",
            "{head}"
        );
    }
    let (_, status) = send(&d, Method::GET, &status_uri, None).await?;
    let mut card_heads: Vec<(String, String)> = (status[0]["card_heads"].as_array())
        .into_iter()
        .flatten()
        .filter_map(|h| {
            Some((
                h["card_id"].as_str()?.to_owned(),
                h["delivered_head"].as_str()?.to_owned(),
            ))
        })
        .collect();
    card_heads.sort_by_key(|(_, head)| heads.iter().position(|h| h == head));
    let want: Vec<(String, String)> = [(&k3, heads[0]), (&k2, heads[1]), (&k1, heads[2])]
        .map(|(id, head)| (id.as_str().to_owned(), head.to_owned()))
        .into();
    assert_eq!(card_heads, want, "{status}");
    assert_eq!(status[0]["undelivered"], json!([]));
    assert_eq!(
        status[0]["last_delivery"]["delivered_head"],
        json!(heads[0])
    );
    assert_eq!(session.delivered_round, 1);

    // Take K-2 back: its delivery alone.
    let uri = deliveries_uri;
    let records: Vec<DeliveryRecord> =
        serde_json::from_value(send(&d, Method::GET, &uri, None).await?.1)?;
    assert_eq!(records.len(), 3, "one delivery per card: {records:?}");
    let of_k2 = (records.iter())
        .find(|r| r.cards.as_deref() == Some(std::slice::from_ref(&k2)))
        .ok_or("no delivery of K-2 alone")?;
    let taken = format!("{uri}/{}/take-back", of_k2.delivery_id);
    let (code, body) = send(&d, Method::POST, &taken, None).await?;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert!(
        git(&ws, &["show", "main:two.txt"]).is_err(),
        "K-2's file left main"
    );
    assert_eq!(git(&ws, &["show", "main:one.txt"])?, "one");
    assert_eq!(git(&ws, &["show", "main:three.txt"])?, "three");
    let (_, status) = send(&d, Method::GET, &status_uri, None).await?;
    let delivered: Vec<&str> = (status[0]["delivered"].as_array().into_iter().flatten())
        .filter_map(Value::as_str)
        .collect();
    assert!(
        delivered.contains(&k1.as_str())
            && delivered.contains(&k3.as_str())
            && !delivered.contains(&k2.as_str()),
        "{status}"
    );
    // One commit on main took it back (its second parent is the shared base the session
    // branch gets); K-1 and K-3 keep naming their own, and the last delivery kept is K-3's.
    let after = git(&ws, &["log", "--first-parent", "--format=%H %s", &range])?;
    let after: Vec<&str> = after.lines().collect();
    assert_eq!(after.len(), 4, "{after:?}");
    assert!(after[0].contains("Take back"), "{after:?}");
    assert_eq!(git(&ws, &["rev-parse", "main~1"])?, heads[0]);
    let mut card_heads: Vec<(String, String)> = (status[0]["card_heads"].as_array())
        .into_iter()
        .flatten()
        .filter_map(|h| {
            Some((
                h["card_id"].as_str()?.to_owned(),
                h["delivered_head"].as_str()?.to_owned(),
            ))
        })
        .collect();
    card_heads.sort();
    let mut want: Vec<(String, String)> = [(&k1, heads[2]), (&k3, heads[0])]
        .map(|(id, head)| (id.as_str().to_owned(), head.to_owned()))
        .into();
    want.sort();
    assert_eq!(card_heads, want, "{status}");
    assert_eq!(
        status[0]["last_delivery"]["delivered_head"],
        json!(heads[0]),
        "{status}"
    );
    d.shutdown().await;
    Ok(())
}

/// K-1 adds one.txt, K-2 (which takes a while, so K-1 lands meanwhile) two.txt; each commits
/// its own work.
fn one_then_two_arms() -> String {
    let arms = r#"*"Card K-1:"*) echo one > one.txt; c one ;; *"Card K-2:"*) sleep 3; echo two > two.txt; c two ;;"#;
    arms.replace(
        " c ",
        " git add -A && git -c user.name=F -c user.email=f@x.invalid commit -q -m ",
    )
}

/// The re-test events of card `code` in `log`: how many started, and whether each finished one
/// passed.
fn retests_in(log: &[SessionEvent], session: &Session, code: &str) -> (usize, Vec<bool>) {
    let id = (session.cards.iter())
        .find(|c| c.code == code)
        .map(|c| c.id.clone());
    let started = (log.iter())
        .filter(|e| matches!(e, SessionEvent::CardRetestStarted { card_id, .. } if Some(card_id) == id.as_ref()))
        .count();
    let finished = (log.iter())
        .filter_map(|e| {
            let SessionEvent::CardRetestFinished {
                card_id, outcome, ..
            } = e
            else {
                return None;
            };
            (Some(card_id) == id.as_ref()).then_some(matches!(outcome, RetestOutcome::Passed))
        })
        .collect();
    (started, finished)
}

/// W7-RETEST on a line that writes no code: K-2's re-test with K-1 fails, but, as the unit's own
/// check there, it holds nothing. K-2 lands as it is, is never sent back, and its Board keeps no
/// re-test line.
#[tokio::test]
async fn a_failed_retest_on_a_line_that_writes_no_code_holds_nothing() -> TestResult {
    if !isolated_git("a_failed_retest_on_a_line_that_writes_no_code_holds_nothing")? {
        return Ok(());
    }
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let ws = user_repo(&root, true)?;
    let extra = json!({ "commit_author_mode": "KeepAgentName",
        "check_command": "test ! -f one.txt -o ! -f two.txt" });
    let arms = one_then_two_arms();
    let (d, s, _project, store) = cards_session(&root, &ws, &arms, &["build"], extra).await?;
    let outcome = async {
        let session = completed(&d, &s).await?;
        let log = session_log(&store, &s).await?;
        let columns: Vec<_> = session.cards.iter().map(|c| (c.code.as_str(), c.column)).collect();
        assert_eq!(columns, [("K-1", BoardColumn::Done), ("K-2", BoardColumn::Done)]);
        assert_eq!(retests_in(&log, &session, "K-2"), (1, vec![false]), "{log:?}");
        let k2 = (session.cards.iter()).find(|c| c.code == "K-2").ok_or("no K-2")?;
        assert_eq!(k2.retest, None, "a failure that holds nothing leaves no Board line");
        let sent_back = (log.iter()).any(|e| {
            matches!(e, SessionEvent::CardMoved { card_id, reason: Some(CardMoveReason::SentBackToFix), .. } if card_id == &k2.id)
        });
        assert!(!sent_back, "{log:?}");
        let branch = session_branch_name(&s.id);
        assert_eq!(git(&ws, &["show", &format!("{branch}:two.txt")])?, "two");
        Ok::<_, Box<dyn std::error::Error>>(())
    }
    .await;
    d.shutdown().await;
    outcome
}

/// W7-RETEST across a restart at the end of K-2's build: the daemon stops while K-2's re-test
/// runs its check on the combined code. Started again, K-2's builder runs again on its branch,
/// which already holds K-1, and its own check runs there: the card is not landed untested, the
/// Board's "running" line does not stay, and the session ends with both cards in. (A re-test
/// owed at a card's merge: `card_review_integration`.)
#[tokio::test]
async fn a_retest_cut_by_a_restart_runs_again_before_the_card_lands() -> TestResult {
    if !isolated_git("a_retest_cut_by_a_restart_runs_again_before_the_card_lands")? {
        return Ok(());
    }
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let ws = user_repo(&root, true)?;
    let (slept, runs) = (root.join("slept"), root.join("runs.log"));
    // On the combined code the check notes each run; the first one hangs until the stop.
    let check = format!(
        "if test -f one.txt -a -f two.txt; then echo ran >> '{}'; if test ! -f '{}'; then touch '{}'; sleep 30; fi; fi; true",
        runs.display(),
        slept.display(),
        slept.display()
    );
    let extra = json!({ "commit_author_mode": "KeepAgentName", "code_step": true,
        "check_command": check });
    // Each run of K-2 commits something of its own, a run the restart starts again included.
    let arms = one_then_two_arms().replace(
        "echo two > two.txt;",
        "echo two > two.txt; echo $$ > run.txt;",
    );
    let (d, s, _project, _store) = cards_session(&root, &ws, &arms, &["build"], extra).await?;
    let mut cut = false;
    for _ in 0..600 {
        if slept.exists() {
            cut = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    d.shutdown().await;
    assert!(cut, "the check never ran on the combined code");
    std::fs::write(
        root.join("data").join("settings.json"),
        r#"{"after_restart":"auto_resume"}"#,
    )?;
    let config = DaemonConfig {
        data_dir: root.join("data"),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let detector = Arc::new(FakeHermes(root.join("hermes")));
    let d = start_daemon_with_detector(support::accepted(config), detector).await?;
    let outcome = async {
        let session = completed(&d, &s).await?;
        let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(&ws).await? else {
            return Err("workspace not open".into());
        };
        let log = session_log(&store, &s).await?;
        let columns: Vec<_> = session
            .cards
            .iter()
            .map(|c| (c.code.as_str(), c.column))
            .collect();
        assert_eq!(
            columns,
            [("K-1", BoardColumn::Done), ("K-2", BoardColumn::Done)]
        );
        let ran = std::fs::read_to_string(&runs)?.lines().count();
        assert_eq!(
            ran, 2,
            "the check on the combined code, cut then again: {log:?}"
        );
        assert!(
            session.cards.iter().all(|c| c.retest.is_none()),
            "{:?}",
            session.cards
        );
        // The cut re-test is owed no longer once K-2's builder runs again after the restart (a
        // run of the card starts): its own check then runs on its branch, which holds K-1.
        assert_eq!(retests_in(&log, &session, "K-2"), (1, vec![]), "{log:?}");
        assert_eq!(retests_in(&log, &session, "K-1"), (0, vec![]), "{log:?}");
        Ok::<_, Box<dyn std::error::Error>>(())
    }
    .await;
    d.shutdown().await;
    outcome
}

/// W7-RETEST's offer as cards land, re-tested or not: K-1 writes the README's test command and
/// lands with nothing to re-test, and the folder, which has no check command, is offered that
/// command at once (never run). K-2, built on top of K-1, rewrites the README without one: as
/// it lands the offer is taken back.
#[tokio::test]
async fn a_landed_readme_offers_its_test_command_and_a_later_one_takes_it_back() -> TestResult {
    if !isolated_git("a_landed_readme_offers_its_test_command_and_a_later_one_takes_it_back")? {
        return Ok(());
    }
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let ws = user_repo(&root, true)?;
    let (ran, go) = (root.join("ran"), root.join("go"));
    let offered = format!("touch {}", ran.display());
    let arms = r#"*"Card K-1:"*) echo one > one.txt; printf '%s\n' '# App' '' '## How to run' '' 'Test:' '' '```sh' 'OFFERED' '```' > README.md; c one ;; *"Card K-2:"*) i=0; while [ ! -f 'GO' ] && [ $i -lt 600 ]; do sleep 0.1; i=$((i+1)); done; printf '%s\n' '# App' '' 'Nothing to run yet.' > README.md; c two ;;"#;
    let arms = (arms.replace("OFFERED", &offered))
        .replace("GO", &go.display().to_string())
        .replace(
            " c ",
            " git add -A && git -c user.name=F -c user.email=f@x.invalid commit -q -m ",
        );
    let extra = json!({ "k2_after_k1": true });
    let (d, s, _project, _store) = cards_session(&root, &ws, &arms, &["build"], extra).await?;
    let outcome = async {
        let status_uri = format!("/api/sessions/{}/delivery-status", s.id);
        let mut seen = Value::Null;
        for _ in 0..600 {
            let (_, status) = send(&d, Method::GET, &status_uri, None).await?;
            if status[0]["check_offer"] == json!(offered) {
                seen = status;
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert_eq!(seen[0]["check_offer"], json!(offered), "never offered");
        let uri = format!("/api/sessions/{}", s.id);
        let now: Session = serde_json::from_value(send(&d, Method::GET, &uri, None).await?.1)?;
        let k2 = (now.cards.iter())
            .find(|c| c.code == "K-2")
            .ok_or("no K-2")?;
        assert_ne!(k2.column, BoardColumn::Done, "offered before K-2 landed");
        std::fs::write(&go, "")?;
        let session = completed(&d, &s).await?;
        let (_, status) = send(&d, Method::GET, &status_uri, None).await?;
        assert_eq!(status[0].get("check_offer"), None, "{status}");
        assert!(session.check_offers.as_deref().is_none_or(Vec::is_empty));
        assert!(
            !ran.exists(),
            "an offered command never runs before it is taken"
        );
        Ok::<_, Box<dyn std::error::Error>>(())
    }
    .await;
    d.shutdown().await;
    outcome
}

/// W7-RETEST: K-1 and K-2 are built at once, each adding its own file; K-1 lands first. The
/// folder's check fails when both files are there without `ok.txt`, so K-2 passes its own
/// check but not on the combined code: K-1's work is merged into K-2's branch, the check runs
/// there, fails, and K-2 goes back to its builder told which card landed and that it must keep
/// the merge. Its fix (`ok.txt`) passes on the combined code, and K-2 lands with the tree it
/// tested. K-1 is never re-tested. In both attribution modes. Without a check command K-2
/// lands on top of K-1 as today, with one warning that it was not re-tested.
#[tokio::test]
async fn a_card_is_retested_with_the_work_that_landed_while_it_was_built() -> TestResult {
    if !isolated_git("a_card_is_retested_with_the_work_that_landed_while_it_was_built")? {
        return Ok(());
    }
    for mode in ["KeepAgentName", "UseGitConfig"] {
        retested_in(mode, true)
            .await
            .map_err(|e| format!("{mode}: {e}"))?;
    }
    retested_in("KeepAgentName", false)
        .await
        .map_err(|e| format!("no check command: {e}"))?;
    Ok(())
}

async fn retested_in(mode: &str, with_check: bool) -> TestResult {
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let ws = user_repo(&root, true)?;
    // K-2 takes a while, so K-1 lands while it is built; the re-test's brief gets the fix.
    // A step that writes code commits its own work.
    // K-1 writes the README's "How to run", naming a test command that leaves `ran` if it runs.
    let arms = r#"*"landed while"*) echo ok > ok.txt; c fix ;; *"Card K-1:"*) echo one > one.txt; printf '%s\n' '# App' '' '## How to run' '' 'Test:' '' '```sh' 'touch RAN' '```' > README.md; c one ;; *"Card K-2:"*) sleep 3; echo two > two.txt; c two ;;"#;
    let ran = root.join("ran");
    let offered = format!("touch {}", ran.display());
    let arms = (arms.replace("touch RAN", &offered)).replace(
        " c ",
        " git add -A && git -c user.name=F -c user.email=f@x.invalid commit -q -m ",
    );
    let arms = arms.as_str();
    let check = "test ! -f one.txt -o ! -f two.txt -o -f ok.txt";
    let mut extra = json!({ "commit_author_mode": mode, "code_step": true });
    if with_check {
        extra["check_command"] = json!(check);
    }
    let (d, s, project, store) = cards_session(&root, &ws, arms, &["build"], extra).await?;
    let Ok(session) = completed(&d, &s).await else {
        let uri = format!("/api/sessions/{}", s.id);
        let session: Session = serde_json::from_value(send(&d, Method::GET, &uri, None).await?.1)?;
        let cards: Vec<_> = (session.cards.iter())
            .map(|c| (&c.code, c.column, &c.retest))
            .collect();
        let activity: Vec<_> = (session.turns.iter())
            .flat_map(|t| &t.activity)
            .map(|a| &a.text)
            .collect();
        let log = session_log(&store, &s).await?;
        return Err(format!(
            "not completed: {:?} {cards:?} {activity:#?} {log:?}",
            session.status
        )
        .into());
    };
    let card = |code: &str| {
        (session.cards.iter())
            .find(|c| c.code == code)
            .ok_or(format!("no {code}"))
    };
    let (k1, k2) = (card("K-1")?, card("K-2")?);
    assert_eq!(
        (k1.column, k2.column),
        (BoardColumn::Done, BoardColumn::Done)
    );
    assert_eq!(k2.retest, None, "its Board line went as it ran again");
    let log = session_log(&store, &s).await?;
    let started: Vec<(&flow_contracts::CardId, &Vec<String>)> = (log.iter())
        .filter_map(|e| {
            let SessionEvent::CardRetestStarted {
                card_id,
                with_cards,
                ..
            } = e
            else {
                return None;
            };
            Some((card_id, with_cards))
        })
        .collect();
    let finished: Vec<(&flow_contracts::CardId, &RetestOutcome)> = (log.iter())
        .filter_map(|e| {
            let SessionEvent::CardRetestFinished {
                card_id,
                outcome,
                with_cards,
                ..
            } = e
            else {
                return None;
            };
            assert_eq!(with_cards, &vec!["K-1".to_owned()]);
            Some((card_id, outcome))
        })
        .collect();
    let activity: Vec<&str> = (session.turns.iter())
        .flat_map(|t| t.activity.iter())
        .map(|a| a.text.as_str())
        .collect();
    let session_branch = session_branch_name(&s.id);
    let k2_branch = card_branch_name(&s.id, "K-2").ok_or("no branch name")?;
    if !with_check {
        assert!(started.is_empty(), "{started:?}");
        let said = [(
            &k2.id,
            &RetestOutcome::NotRun {
                reason: RetestNotRun::NoCheckCommand,
            },
        )];
        assert_eq!(finished, said, "said once");
        let note = "K-2 lands on top of K-1 without a re-test: ";
        let noted =
            (activity.iter()).any(|a| a.starts_with(note) && a.ends_with("has no check command"));
        assert!(noted, "{activity:?}");
        assert!(git(&ws, &["show", &format!("{session_branch}:ok.txt")]).is_err());
        // Nothing was brought into K-2's branch: no merge commit there.
        let merges = git(&ws, &["rev-list", "--merges", &k2_branch])?;
        assert_eq!(merges, "", "no merge on K-2's branch");
        // The README's test command is offered for the folder, and never ran.
        let status_uri = format!("/api/sessions/{}/delivery-status", s.id);
        let (_, status) = send(&d, Method::GET, &status_uri, None).await?;
        assert_eq!(status[0]["check_offer"], json!(offered), "{status}");
        assert!(
            !ran.exists(),
            "an offered command never runs before it is taken"
        );
        // Taking it sets the folder's check command through the folder's own route: the offer
        // goes. A command a person could not keep is refused there as it is from a README.
        let linked = project.linked_folders.first().ok_or("no folder")?;
        let uri = format!("/api/projects/{}/folders/{}", project.id, linked.id);
        let body = |command: &str| json!({"id": linked.id, "path": linked.path, "label": linked.label, "is_primary_output": true, "access": "ReadWrite", "description": "", "check_command": command});
        let (refused, _) = send(&d, Method::PUT, &uri, Some(body("npm test\u{7}"))).await?;
        assert_eq!(refused, StatusCode::UNPROCESSABLE_ENTITY);
        let (taken, folder) = send(&d, Method::PUT, &uri, Some(body(&offered))).await?;
        assert_eq!(taken, StatusCode::OK, "{folder}");
        assert_eq!(folder["check_command"], json!(offered));
        let (_, status) = send(&d, Method::GET, &status_uri, None).await?;
        assert_eq!(status[0].get("check_offer"), None, "{status}");
        assert!(!ran.exists());
        d.shutdown().await;
        return Ok(());
    }
    // A folder with its own check command is offered none.
    let status_uri = format!("/api/sessions/{}/delivery-status", s.id);
    let (_, status) = send(&d, Method::GET, &status_uri, None).await?;
    assert_eq!(status[0].get("check_offer"), None, "{status}");
    assert_eq!(
        started,
        vec![(&k2.id, &vec!["K-1".to_owned()])],
        "K-1 is never re-tested"
    );
    let [(card_id, RetestOutcome::Failed { evidence, commit })] = finished.as_slice() else {
        return Err(format!("one failed re-test: {finished:?}").into());
    };
    assert_eq!(*card_id, &k2.id);
    assert_eq!(
        (evidence.command.as_str(), evidence.exit_code),
        (check, Some(1))
    );
    // It tested K-2's branch with K-1 merged in: a merge of K-2's head and the session's.
    let tested = commit.as_deref().ok_or("no commit tested")?;
    let parents = git(&ws, &["show", "-s", "--format=%P", tested])?;
    assert_eq!(parents.split(' ').count(), 2, "{parents}");
    assert_eq!(git(&ws, &["show", &format!("{tested}:one.txt")])?, "one");
    let line = format!("K-2: Re-test failed: `{check}` exited with 1");
    assert!(activity.contains(&line.as_str()), "{activity:?}");
    // K-2 ran again told why (only that prompt writes ok.txt) and landed with the tree its
    // fix tested: every file, the fix among them.
    for (path, text) in [("one.txt", "one"), ("two.txt", "two"), ("ok.txt", "ok")] {
        let file = format!("{session_branch}:{path}");
        assert_eq!(git(&ws, &["show", &file])?, text, "{path}");
    }
    let tree = |rev: &str| git(&ws, &["rev-parse", &format!("{rev}^{{tree}}")]);
    assert_eq!(tree(&session_branch)?, tree(&k2_branch)?);
    // The bring-in merge is on K-2's branch under its fix: its own head, then the session's.
    let (own, landed) = parents.split_once(' ').ok_or("two parents")?;
    git(&ws, &["merge-base", "--is-ancestor", tested, &k2_branch])?;
    git(
        &ws,
        &["merge-base", "--is-ancestor", landed, &session_branch],
    )?;
    // Merged with its commits kept, the card's own head is in the session's history too.
    let kept = git(&ws, &["merge-base", "--is-ancestor", own, &session_branch]).is_ok();
    assert_eq!(kept, mode == "KeepAgentName");
    let k2_head = git(&ws, &["rev-parse", &k2_branch])?;
    let tip = if mode == "KeepAgentName" {
        let parents = git(&ws, &["show", "-s", "--format=%P", &session_branch])?;
        parents.split(' ').nth(1).map(str::to_owned)
    } else {
        let format = "--format=%(trailers:key=Prometheon-Card-Head,valueonly)";
        Some(
            git(&ws, &["log", "-1", format, &session_branch])?
                .trim()
                .to_owned(),
        )
    };
    assert_eq!(
        tip.as_deref(),
        Some(k2_head.as_str()),
        "K-2 landed as tested"
    );
    let merged = (k2.folder_commits.iter().flatten()).any(|c| c.merged_head_sha.is_some());
    assert!(merged, "{:?}", k2.folder_commits);
    d.shutdown().await;
    Ok(())
}

/// Landing on Done meets a conflict: `main` got its own `k.txt` while K-1 ran, so K-1's landing
/// conflicts. `main` keeps the person's commit, K-1 stays Done and undelivered, and the status
/// says the landing waits on the conflict in `k.txt`. K-2 finishes while the conflict stands
/// and waits with it. Bringing `main` in adds a card to fix it; once the person took their
/// change back, Try again lands both cards, with no Integration step asked for.
#[tokio::test]
async fn a_card_landing_in_conflict_stays_off_the_target_and_says_so() -> TestResult {
    if !isolated_git("a_card_landing_in_conflict_stays_off_the_target_and_says_so")? {
        return Ok(());
    }
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let ws = user_repo(&root, true)?;
    // K-1 runs until the test lets it end (`go`, at most 60 s).
    let go = root.join("go");
    let arms = format!(
        r#"*"Card K-1:"*) i=0; while [ ! -f '{}' ] && [ $i -lt 600 ]; do sleep 0.1; i=$((i+1)); done; echo one > k.txt ;; *"Card K-2:"*) echo two > two.txt ;;"#,
        go.display()
    );
    let extra = json!({ "default_timing": true, "k2_after_k1": true });
    let (d, s, _project, _store) = cards_session(&root, &ws, &arms, &["build"], extra).await?;
    let uri = format!("/api/sessions/{}", s.id);
    for _ in 0..300 {
        let now: Session = serde_json::from_value(send(&d, Method::GET, &uri, None).await?.1)?;
        if now
            .cards
            .iter()
            .any(|c| c.code == "K-1" && c.column == BoardColumn::InProgress)
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    std::fs::write(ws.join("k.txt"), "theirs\n")?;
    git(&ws, &["add", "k.txt"])?;
    git(&ws, &["commit", "-q", "-m", "theirs"])?;
    let theirs = git(&ws, &["rev-parse", "main"])?;
    std::fs::write(&go, "")?;
    let status_uri = format!("{uri}/delivery-status");
    let mut status = Value::Null;
    for _ in 0..300 {
        status = send(&d, Method::GET, &status_uri, None).await?.1;
        if status[0]["waiting"]["wait"] == "conflict" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(
        status[0]["waiting"],
        json!({"wait": "conflict", "files": ["k.txt"]}),
        "{status}"
    );
    let now: Session = serde_json::from_value(send(&d, Method::GET, &uri, None).await?.1)?;
    let k1 = (now.cards.iter())
        .find(|c| c.code == "K-1")
        .ok_or("no K-1")?;
    assert_eq!(k1.column, BoardColumn::Done);
    assert!(
        (status[0]["undelivered"].as_array().into_iter().flatten()).any(|c| c == k1.id.as_str()),
        "{status}"
    );
    assert_eq!(
        git(&ws, &["rev-parse", "main"])?,
        theirs,
        "main keeps the person's commit"
    );
    assert_eq!(git(&ws, &["show", "main:k.txt"])?, "theirs");

    // K-2 finishes while the conflict stands: its landing waits with K-1's.
    let k1_id = k1.id.clone();
    let mut now = now;
    for _ in 0..300 {
        now = serde_json::from_value(send(&d, Method::GET, &uri, None).await?.1)?;
        let k2_done = (now.cards.iter()).any(|c| c.code == "K-2" && c.column == BoardColumn::Done);
        if k2_done && now.status != SessionStatus::Running {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let k2 = (now.cards.iter())
        .find(|c| c.code == "K-2")
        .ok_or("no K-2")?;
    assert_eq!(k2.column, BoardColumn::Done);
    let status = send(&d, Method::GET, &status_uri, None).await?.1;
    assert_eq!(status[0]["waiting"]["wait"], "conflict", "{status}");
    let undelivered = status[0]["undelivered"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(
        [&k1_id, &k2.id]
            .iter()
            .all(|id| undelivered.iter().any(|c| c == id.as_str())),
        "{status}"
    );
    assert_eq!(git(&ws, &["rev-parse", "main"])?, theirs);

    // Bring main in: it conflicts too and adds a card to fix it.
    let folder = status[0]["folder_id"].as_str().ok_or("no folder")?;
    let bring = format!("{uri}/folders/{folder}/bring-target");
    let (code, body) = send(&d, Method::POST, &bring, None).await?;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(body["outcome"], "conflict", "{body}");
    let now: Session = serde_json::from_value(send(&d, Method::GET, &uri, None).await?.1)?;
    assert!(
        (now.cards.iter()).any(|c| c.title == "Fix conflicts with main"),
        "a fix card"
    );
    // The person takes their change back; Try again lands both cards at once.
    git(&ws, &["revert", "--no-edit", "HEAD"])?;
    let (code, body) = send(&d, Method::POST, &format!("{uri}/deliver"), None).await?;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(
        body["results"][0]["outcome"]["outcome"], "delivered",
        "{body}"
    );
    assert_eq!(git(&ws, &["show", "main:k.txt"])?, "one");
    assert_eq!(git(&ws, &["show", "main:two.txt"])?, "two");
    let landed = git(&ws, &["log", "-1", "--format=%B", "main"])?;
    assert!(
        landed.contains("K-1: One") && landed.contains("K-2: Two"),
        "{landed}"
    );
    let status = send(&d, Method::GET, &status_uri, None).await?.1;
    assert_eq!(status[0]["undelivered"], json!([]), "{status}");
    assert!(status[0].get("waiting").is_none(), "{status}");
    d.shutdown().await;
    Ok(())
}

/// Manual timing: `main` moved on with a change of its own to the file a card changed, so the
/// delivery conflicts; bringing `main` in conflicts too and adds a Backlog card to fix it. The
/// session had completed and has no selection gate to reopen: it is blocked on that card. Once
/// the user took their change back, Try again delivers, and the session is `Completed` again
/// with no block.
#[tokio::test]
async fn bringing_a_conflicting_target_in_adds_a_fix_card() -> TestResult {
    if !isolated_git("bringing_a_conflicting_target_in_adds_a_fix_card")? {
        return Ok(());
    }
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let ws = user_repo(&root, true)?;
    let arms = r#"*"Card K-1:"*) echo one > shared.txt ;; *"Card K-2:"*) echo two > two.txt ;;"#;
    let (d, s, project, store) = cards_session(&root, &ws, arms, &["build"], json!({})).await?;
    completed(&d, &s).await?;
    std::fs::write(ws.join("shared.txt"), "theirs\n")?;
    git(&ws, &["commit", "-q", "-am", "theirs"])?;
    let folder = &project.linked_folders.first().ok_or("no folder")?.id;
    let deliver = format!("/api/sessions/{}/deliver", s.id);
    let (status, body) = send(&d, Method::POST, &deliver, None).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    let conflict = json!({"outcome": "conflict", "files": ["shared.txt"]});
    assert_eq!(body["results"][0]["outcome"], conflict);

    let uri = format!("/api/sessions/{}/folders/{folder}/bring-target", s.id);
    let (status, body) = send(&d, Method::POST, &uri, None).await?;
    assert_eq!((status, body), (StatusCode::OK, conflict));
    let (_, body) = send(&d, Method::GET, &format!("/api/sessions/{}", s.id), None).await?;
    let session: Session = serde_json::from_value(body)?;
    let fix = (session.cards.iter())
        .find(|c| c.title == "Fix conflicts with main")
        .ok_or("no fix card")?;
    assert_eq!(fix.column, BoardColumn::Backlog);
    assert_eq!(session.status, SessionStatus::BlockedNeedsYou);
    assert_eq!(session.blocked_by, Some(vec![fix.id.clone()]));
    let added = session_log(&store, &s).await?.into_iter().any(|e| {
        matches!(e, SessionEvent::ConflictFixCardAdded { card_id, files, .. } if card_id == fix.id && files == ["shared.txt"])
    });
    assert!(added);
    // The fix card is new work: the stored estimate takes it in at once, estimated or named as left out.
    let estimate = session.current_estimate.as_ref().ok_or("no estimate")?;
    let left_out = &estimate.unestimated_card_ids;
    assert!(
        estimate.cards.contains_key(&fix.id) || left_out.contains(&fix.id),
        "{estimate:?}"
    );

    git(&ws, &["revert", "--no-edit", "HEAD"])?;
    let (status, body) = send(&d, Method::POST, &deliver, None).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["results"][0]["outcome"]["outcome"], "delivered",
        "{body}"
    );
    let (_, body) = send(&d, Method::GET, &format!("/api/sessions/{}", s.id), None).await?;
    let session: Session = serde_json::from_value(body)?;
    assert_eq!(session.status, SessionStatus::Completed);
    assert!(session.blocked_by.unwrap_or_default().is_empty());
    d.shutdown().await;
    Ok(())
}

/// Default timing with the project's tidy-up on: each card is delivered once Done and its
/// merged branch deleted. Then the user commits on `main` and switches the checkout to
/// another branch; bringing `main` in merges cleanly and the driver delivers again into
/// `main`, the target the session was launched with, never into the branch now open.
#[tokio::test]
async fn bringing_a_clean_target_in_delivers_again_into_the_launch_target() -> TestResult {
    if !isolated_git("bringing_a_clean_target_in_delivers_again_into_the_launch_target")? {
        return Ok(());
    }
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let ws = user_repo(&root, true)?;
    let arms = r#"*"Card K-1:"*) echo one > one.txt ;; *"Card K-2:"*) echo two > two.txt ;;"#;
    let extra = json!({ "default_timing": true, "settings": { "tidy_up": true } });
    let (d, s, project, store) = cards_session(&root, &ws, arms, &["build"], extra).await?;
    let session = completed(&d, &s).await?;
    for card in &session.cards {
        let name = card_branch_name(&s.id, &card.code).ok_or("no name")?;
        assert!(
            git(&ws, &["rev-parse", "--verify", &name]).is_err(),
            "{name}"
        );
    }
    let log = session_log(&store, &s).await?;
    assert!(
        log.iter()
            .any(|e| matches!(e, SessionEvent::BranchesTidied { .. }))
    );

    std::fs::write(ws.join("mine.txt"), "mine\n")?;
    git(&ws, &["add", "mine.txt"])?;
    git(&ws, &["commit", "-q", "-m", "mine", "--", "mine.txt"])?;
    let mine = git(&ws, &["rev-parse", "main"])?;
    git(&ws, &["switch", "-q", "-c", "other"])?;
    let other = git(&ws, &["rev-parse", "other"])?;
    let folder = &project.linked_folders.first().ok_or("no folder")?.id;
    let uri = format!("/api/sessions/{}/folders/{folder}/bring-target", s.id);
    let (status, body) = send(&d, Method::POST, &uri, None).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["outcome"], "merged", "{body}");
    let merge = body["commit"].as_str().ok_or("no commit")?;
    // Delivered again: the session's work was already on main, so the merge brings nothing new
    // and a squash delivery adds no empty commit on top of the person's own.
    let tree = |rev: &str| git(&ws, &["rev-parse", &format!("{rev}^{{tree}}")]);
    assert_eq!(tree("main")?, tree(merge)?);
    assert_eq!(git(&ws, &["rev-parse", "main"])?, mine);
    assert_eq!(git(&ws, &["show", "main:two.txt"])?, "two");
    assert_eq!(git(&ws, &["rev-parse", "other"])?, other);
    let log = session_log(&store, &s).await?;
    let brought = (log.iter()).position(|e| matches!(e, SessionEvent::TargetBroughtIn { .. }));
    let delivered = (log.iter()).rposition(|e| {
        matches!(
            e,
            SessionEvent::DeliveryFinished {
                outcome: DeliveryOutcome::Delivered { .. },
                ..
            }
        )
    });
    assert!(matches!((brought, delivered), (Some(a), Some(b)) if a < b));
    d.shutdown().await;
    Ok(())
}

/// The binding of the session's folder lost its target branch (set to NULL in the workspace
/// store) and the user's checkout is on `other`: a delivery refuses that folder with the
/// reason, and neither `other` nor `main` moves.
#[tokio::test]
async fn a_session_without_a_recorded_target_is_refused_never_the_open_branch() -> TestResult {
    if !isolated_git("a_session_without_a_recorded_target_is_refused_never_the_open_branch")? {
        return Ok(());
    }
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let ws = user_repo(&root, true)?;
    let arms = r#"*"Card K-1:"*) echo one > one.txt ;; *"Card K-2:"*) echo two > two.txt ;;"#;
    let (d, s, _, store) = cards_session(&root, &ws, arms, &["build"], json!({})).await?;
    completed(&d, &s).await?;
    sqlx::query("UPDATE session_folders SET target_branch = NULL WHERE session_id = ?1")
        .bind(s.id.as_str())
        .execute(store.db().pool())
        .await?;
    git(&ws, &["switch", "-q", "-c", "other"])?;
    let heads = |ws: &Path| -> TestResult<(String, String)> {
        Ok((
            git(ws, &["rev-parse", "main"])?,
            git(ws, &["rev-parse", "other"])?,
        ))
    };
    let before = heads(&ws)?;
    let deliver = format!("/api/sessions/{}/deliver", s.id);
    let (status, body) = send(&d, Method::POST, &deliver, None).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    let outcome = &body["results"][0]["outcome"];
    assert_eq!(outcome["outcome"], "refused", "{body}");
    let reason = outcome["reason"].as_str().unwrap_or_default();
    assert!(reason.contains("no target branch"), "{body}");
    assert_eq!(heads(&ws)?, before);
    assert_eq!(git(&ws, &["symbolic-ref", "HEAD"])?, "refs/heads/other");
    d.shutdown().await;
    Ok(())
}

/// GETGIT-01: a delivery record lost while the session's driver keeps running (K-2 still
/// works) is kept again from the log by the next Deliver itself, not only when a new driver
/// starts.
#[tokio::test]
async fn a_lost_delivery_record_is_kept_again_while_the_driver_runs() -> TestResult {
    if !isolated_git("a_lost_delivery_record_is_kept_again_while_the_driver_runs")? {
        return Ok(());
    }
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let ws = user_repo(&root, true)?;
    let arms =
        r#"*"Card K-1:"*) echo one > one.txt ;; *"Card K-2:"*) sleep 8; echo two > two.txt ;;"#;
    let extra = json!({"k2_after_k1": true, "delivery_policy": "AfterEachCard"});
    let (d, s, _, store) = cards_session(&root, &ws, arms, &["build"], extra).await?;
    let history = format!("/api/sessions/{}/deliveries", s.id);
    let records =
        |body: Value| -> TestResult<Vec<DeliveryRecord>> { Ok(serde_json::from_value(body)?) };
    let mut first = None;
    for _ in 0..100 {
        first = records(send(&d, Method::GET, &history, None).await?.1)?
            .into_iter()
            .next();
        if first.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let first = first.ok_or("K-1 was never delivered")?;
    assert!(
        d.state().session_drivers.driving(&s.id),
        "the driver should still run K-2"
    );
    sqlx::query("DELETE FROM deliveries WHERE session_id = ?1")
        .bind(s.id.as_str())
        .execute(store.db().pool())
        .await?;
    let deliver = format!("/api/sessions/{}/deliver", s.id);
    let (status, body) = send(&d, Method::POST, &deliver, None).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        d.state().session_drivers.driving(&s.id),
        "K-2 should still run"
    );
    let again = records(send(&d, Method::GET, &history, None).await?.1)?;
    assert!(
        again.iter().any(|r| r.delivery_id == first.delivery_id),
        "the record was not kept again: {again:?}"
    );
    d.shutdown().await;
    Ok(())
}

/// A delivery reached `main`, then its record was lost (its row deleted from the workspace
/// store). The next time the driver wakes it keeps the record again from the log, with the
/// same heads and cards.
#[tokio::test]
async fn a_lost_delivery_record_is_kept_again_from_the_log() -> TestResult {
    if !isolated_git("a_lost_delivery_record_is_kept_again_from_the_log")? {
        return Ok(());
    }
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let ws = user_repo(&root, true)?;
    let arms = r#"*"Card K-1:"*) echo one > one.txt ;; *"Card K-2:"*) echo two > two.txt ;;"#;
    let (d, s, _, store) = cards_session(&root, &ws, arms, &["build"], json!({})).await?;
    completed(&d, &s).await?;
    let deliver = format!("/api/sessions/{}/deliver", s.id);
    let (status, body) = send(&d, Method::POST, &deliver, None).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["results"][0]["outcome"]["outcome"], "delivered",
        "{body}"
    );
    let history = format!("/api/sessions/{}/deliveries", s.id);
    let records =
        |body: Value| -> TestResult<Vec<DeliveryRecord>> { Ok(serde_json::from_value(body)?) };
    let kept = records(send(&d, Method::GET, &history, None).await?.1)?;
    let first = kept.first().ok_or("no record")?.clone();
    assert_eq!(first.cards.as_ref().map(Vec::len), Some(2));
    sqlx::query("DELETE FROM deliveries WHERE session_id = ?1")
        .bind(s.id.as_str())
        .execute(store.db().pool())
        .await?;
    assert!(records(send(&d, Method::GET, &history, None).await?.1)?.is_empty());

    // Waking the driver (Try again, which has nothing new to deliver) rebuilds the record.
    let (status, body) = send(&d, Method::POST, &deliver, None).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    let again = records(send(&d, Method::GET, &history, None).await?.1)?;
    let back = again
        .iter()
        .find(|r| r.delivery_id == first.delivery_id)
        .ok_or("the record was not kept again")?;
    assert_eq!(
        (&back.previous_head, &back.delivered_head),
        (&first.previous_head, &first.delivered_head)
    );
    let sorted = |r: &DeliveryRecord| {
        let mut cards = r.cards.clone().unwrap_or_default();
        cards.sort();
        cards
    };
    assert_eq!(sorted(back), sorted(&first));
    assert_eq!(
        (&back.folder_id, &back.target_branch, &back.repo),
        (&first.folder_id, &first.target_branch, &first.repo)
    );
    d.shutdown().await;
    Ok(())
}

/// The gate of the session's Cards step once it is open, with its version.
async fn open_select_gate(
    store: &WorkspaceStore,
    s: &Session,
    not: &[String],
) -> TestResult<(String, NonZeroU32)> {
    for _ in 0..300 {
        let gates = store.db().list_gates(Some(&s.id)).await?;
        let open = gates.into_iter().find(|(g, _)| {
            g.closed_note.is_none()
                && g.kind == flow_contracts::GateKind::SelectItems
                && !not.contains(&g.gate_id.0)
        });
        if let Some((gate, _)) = open {
            return Ok((gate.gate_id.0, gate.version));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err("no selection gate opened".into())
}

/// The session once its status is `want`.
async fn status_is(d: &RunningDaemon, s: &Session, want: SessionStatus) -> TestResult<Session> {
    let uri = format!("/api/sessions/{}", s.id);
    let mut last = None;
    for _ in 0..300 {
        let session: Session = serde_json::from_value(send(d, Method::GET, &uri, None).await?.1)?;
        if session.status == want {
            return Ok(session);
        }
        last = Some(session.status);
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err(format!("the session stayed {last:?}, not {want:?}").into())
}

/// A session cancelled at its selection gate does not bring the target in: 422 before any Git
/// work, its session branch, cards, status and log as they were.
#[tokio::test]
async fn bringing_the_target_into_a_cancelled_session_is_refused() -> TestResult {
    if !isolated_git("bringing_the_target_into_a_cancelled_session_is_refused")? {
        return Ok(());
    }
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let ws = user_repo(&root, true)?;
    let extra = json!({ "select_gate": true });
    let (d, s, project, store) = cards_session(&root, &ws, "", &["build"], extra).await?;
    open_select_gate(&store, &s, &[]).await?;
    let (status, body) = send(
        &d,
        Method::POST,
        &format!("/api/sessions/{}/cancel", s.id),
        None,
    )
    .await?;
    assert!(status.is_success(), "{body}");
    let before = status_is(&d, &s, SessionStatus::Cancelled).await?;
    let branch = session_branch_name(&s.id);
    let head = git(&ws, &["rev-parse", "--verify", &branch])?;
    std::fs::write(ws.join("shared.txt"), "theirs\n")?;
    git(&ws, &["commit", "-q", "-am", "theirs"])?;
    let log = session_log(&store, &s).await?.len();

    let folder = &project.linked_folders.first().ok_or("no folder")?.id;
    let uri = format!("/api/sessions/{}/folders/{folder}/bring-target", s.id);
    let (status, body) = send(&d, Method::POST, &uri, None).await?;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    let detail = body["detail"].as_str().unwrap_or_default();
    assert!(detail.contains("this session has ended"), "{body}");
    assert_eq!(git(&ws, &["rev-parse", "--verify", &branch])?, head);
    let (_, body) = send(&d, Method::GET, &format!("/api/sessions/{}", s.id), None).await?;
    let after: Session = serde_json::from_value(body)?;
    assert_eq!(after.status, SessionStatus::Cancelled);
    assert_eq!(after.cards.len(), before.cards.len());
    assert_eq!(session_log(&store, &s).await?.len(), log);
    d.shutdown().await;
    Ok(())
}

/// A completed session whose Cards step asks which cards to work on: `main` conflicts with a
/// card's work, so bringing it in adds a fix card and reopens the session with one more round
/// (`SessionReopened` first, the limit raised in the stored snapshot) and its selection gate
/// asked again; nothing runs before that gate is decided. After a restart of the daemon (the
/// rebuild path), choosing the fix card runs it in the added round and the session completes.
#[tokio::test]
async fn a_reopened_session_runs_its_fix_card_after_the_selection_also_after_a_restart()
-> TestResult {
    if !isolated_git(
        "a_reopened_session_runs_its_fix_card_after_the_selection_also_after_a_restart",
    )? {
        return Ok(());
    }
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let ws = user_repo(&root, true)?;
    let arms = r#"*"Card K-1:"*) echo one > shared.txt ;; *"Card K-2:"*) echo two > two.txt ;;"#;
    let extra = json!({ "select_gate": true });
    let (d, s, project, store) = cards_session(&root, &ws, arms, &["build"], extra).await?;
    let (gate, version) = open_select_gate(&store, &s, &[]).await?;
    let (_, body) = send(&d, Method::GET, &format!("/api/sessions/{}", s.id), None).await?;
    let planned: Session = serde_json::from_value(body)?;
    let ids: Vec<_> = planned.cards.iter().map(|c| c.id.clone()).collect();
    let select = format!("/api/sessions/{}/gates/{gate}/select-cards", s.id);
    let pick = json!({ "expected_version": version, "card_ids": ids });
    let (status, body) = send(&d, Method::POST, &select, Some(pick)).await?;
    assert!(status.is_success(), "{body}");
    completed(&d, &s).await?;

    std::fs::write(ws.join("shared.txt"), "theirs\n")?;
    git(&ws, &["commit", "-q", "-am", "theirs"])?;
    let deliver = format!("/api/sessions/{}/deliver", s.id);
    let (status, body) = send(&d, Method::POST, &deliver, None).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    let folder = &project.linked_folders.first().ok_or("no folder")?.id;
    let uri = format!("/api/sessions/{}/folders/{folder}/bring-target", s.id);
    let (status, body) = send(&d, Method::POST, &uri, None).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["outcome"], "conflict", "{body}");
    let (again, again_version) = open_select_gate(&store, &s, std::slice::from_ref(&gate)).await?;

    let log = session_log(&store, &s).await?;
    let at = |want: fn(&SessionEvent) -> bool| log.iter().rposition(want);
    let reopened = at(
        |e| matches!(e, SessionEvent::SessionReopened { max_rounds, .. } if max_rounds.get() == 2),
    );
    let round = at(|e| matches!(e, SessionEvent::RoundStarted { round: 2 }));
    let opened = at(|e| matches!(e, SessionEvent::GateOpened { .. }));
    assert!(
        matches!((reopened, round, opened), (Some(a), Some(b), Some(c)) if a < b && b < c),
        "{log:?}"
    );
    let ran = |log: &[SessionEvent], from: usize| {
        log.iter()
            .skip(from)
            .any(|e| matches!(e, SessionEvent::TurnStarted { .. }))
    };
    let from = reopened.unwrap_or_default();
    assert!(!ran(&log, from), "{log:?}");
    let (_, body) = send(&d, Method::GET, &format!("/api/sessions/{}", s.id), None).await?;
    let waiting: Session = serde_json::from_value(body)?;
    let snapshot = waiting.launch_snapshot.as_ref().ok_or("no snapshot")?;
    assert_eq!(snapshot.max_rounds.map(NonZeroU32::get), Some(2));
    let note = "Round 2 added to fix the conflict brought in from main";
    let noted = (waiting.turns.iter())
        .flat_map(|t| t.activity.iter())
        .any(|a| a.text.contains(note));
    assert!(noted, "{waiting:?}");
    let fix = (waiting.cards.iter())
        .find(|c| c.title == "Fix conflicts with main")
        .ok_or("no fix card")?
        .id
        .clone();

    // The rebuild path: a new daemon over the same data and workspace.
    d.shutdown().await;
    let config = DaemonConfig {
        data_dir: root.join("data"),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d = start_daemon_with_detector(
        support::accepted(config),
        Arc::new(FakeHermes(root.join("hermes"))),
    )
    .await?;
    let select = format!("/api/sessions/{}/gates/{again}/select-cards", s.id);
    let pick = json!({ "expected_version": again_version, "card_ids": [fix] });
    let (status, body) = send(&d, Method::POST, &select, Some(pick)).await?;
    assert!(status.is_success(), "{body}");
    let session = completed(&d, &s).await?;
    let card = (session.cards.iter())
        .find(|c| c.id == fix)
        .ok_or("no fix card")?;
    assert_eq!(card.column, BoardColumn::Done);
    // Looked up once the session wrote: the store a read opened is replaced by the write's.
    let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(&ws).await? else {
        return Err("workspace not open".into());
    };
    let log = session_log(&store, &s).await?;
    let decided = (log.iter()).rposition(
        |e| matches!(e, SessionEvent::GateResolved { gate_id, .. } if gate_id.0 == again),
    );
    let started = (log.iter())
        .rposition(|e| matches!(e, SessionEvent::TurnStarted { round: 2, step_id, .. } if step_id.as_str() == "build"));
    assert!(
        matches!((decided, started), (Some(a), Some(b)) if a < b),
        "{log:?}"
    );
    d.shutdown().await;
    Ok(())
}

/// Default timing with tidy-up on: each card is delivered once Done and its branch deleted.
/// The records are lost (rows deleted); the next time the driver wakes it keeps them again
/// from the log, and each still lists its card, found in the history without its branch.
#[tokio::test]
async fn a_rebuilt_record_lists_cards_whose_branches_were_tidied() -> TestResult {
    if !isolated_git("a_rebuilt_record_lists_cards_whose_branches_were_tidied")? {
        return Ok(());
    }
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let ws = user_repo(&root, true)?;
    let arms = r#"*"Card K-1:"*) echo one > one.txt ;; *"Card K-2:"*) echo two > two.txt ;;"#;
    let extra = json!({ "default_timing": true, "settings": { "tidy_up": true } });
    let (d, s, _, store) = cards_session(&root, &ws, arms, &["build"], extra).await?;
    let session = completed(&d, &s).await?;
    for card in &session.cards {
        let name = card_branch_name(&s.id, &card.code).ok_or("no name")?;
        assert!(
            git(&ws, &["rev-parse", "--verify", &name]).is_err(),
            "{name}"
        );
    }
    let history = format!("/api/sessions/{}/deliveries", s.id);
    let records =
        |body: Value| -> TestResult<Vec<DeliveryRecord>> { Ok(serde_json::from_value(body)?) };
    let cards_of = |list: &[DeliveryRecord]| {
        let mut all: Vec<_> = (list.iter())
            .map(|r| {
                let mut cards = r.cards.clone().unwrap_or_default();
                cards.sort();
                (r.delivery_id.clone(), cards)
            })
            .collect();
        all.sort();
        all
    };
    let kept = records(send(&d, Method::GET, &history, None).await?.1)?;
    let want = cards_of(&kept);
    assert_eq!(
        want.iter().map(|(_, c)| c.len()).sum::<usize>(),
        2,
        "{kept:?}"
    );
    sqlx::query("DELETE FROM deliveries WHERE session_id = ?1")
        .bind(s.id.as_str())
        .execute(store.db().pool())
        .await?;
    let deliver = format!("/api/sessions/{}/deliver", s.id);
    let (status, body) = send(&d, Method::POST, &deliver, None).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    let again = records(send(&d, Method::GET, &history, None).await?.1)?;
    assert_eq!(cards_of(&again), want);
    d.shutdown().await;
    Ok(())
}

/// A session the user finished is reopened, and the daemon stops right after logging
/// `SessionReopened`, before the status and the finish mark change. On rebuild the old finish
/// no longer holds: the mark is cleared, the added round starts and the selection gate opens.
#[tokio::test]
async fn a_reopening_cut_short_still_opens_the_gate_after_a_finish_by_the_user() -> TestResult {
    if !isolated_git("a_reopening_cut_short_still_opens_the_gate_after_a_finish_by_the_user")? {
        return Ok(());
    }
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let ws = user_repo(&root, true)?;
    let extra = json!({ "select_gate": true });
    let (d, s, _, store) = cards_session(&root, &ws, "", &["build"], extra).await?;
    let (gate, version) = open_select_gate(&store, &s, &[]).await?;
    let (_, body) = send(&d, Method::GET, &format!("/api/sessions/{}", s.id), None).await?;
    let planned: Session = serde_json::from_value(body)?;
    let ids: Vec<_> = planned.cards.iter().map(|c| c.id.clone()).collect();
    let select = format!("/api/sessions/{}/gates/{gate}/select-cards", s.id);
    let pick = json!({ "expected_version": version, "card_ids": ids });
    let (status, body) = send(&d, Method::POST, &select, Some(pick)).await?;
    assert!(status.is_success(), "{body}");
    completed(&d, &s).await?;

    // What the cut-short reopening left: the user's finish mark and the reopening logged.
    sqlx::query(
        "UPDATE sessions SET session_json = \
         json_set(session_json, '$.finished_by_user_at_utc_ms', ?2) WHERE id = ?1",
    )
    .bind(s.id.as_str())
    .bind(1_i64)
    .execute(store.db().pool())
    .await?;
    let reopened = SessionEvent::SessionReopened {
        session_id: s.id.clone(),
        max_rounds: NonZeroU32::new(2).ok_or("2")?,
        reason: "Round 2 added to fix the conflict brought in from main".to_owned(),
        requeued_cards: None,
    };
    let event = flow_contracts::NewEvent::session(s.id.clone(), None, reopened);
    store.db().event_store().append(event).await?;

    // Waking the driver rebuilds it.
    let deliver = format!("/api/sessions/{}/deliver", s.id);
    let (status, body) = send(&d, Method::POST, &deliver, None).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    open_select_gate(&store, &s, std::slice::from_ref(&gate)).await?;
    let session = status_is(&d, &s, SessionStatus::NeedsYou).await?;
    assert_eq!(session.finished_by_user_at_utc_ms, None);
    let log = session_log(&store, &s).await?;
    assert!(
        log.iter()
            .any(|e| matches!(e, SessionEvent::RoundStarted { round: 2 })),
        "{log:?}"
    );
    d.shutdown().await;
    Ok(())
}

/// Running a workspace's start probe 50 times in a row leaves `git status --porcelain -uall`
/// and the user's checkout completely unchanged, never creating a probe file in the workspace root.
#[tokio::test]
async fn workspace_run_start_probe_keeps_git_status_clean() -> TestResult {
    if !isolated_git("workspace_run_start_probe_keeps_git_status_clean")? {
        return Ok(());
    }
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let ws = user_repo(&root, true)?;
    let before_status = git(&ws, &["status", "--porcelain", "-uall"])?;
    let before_checkout = checkout_state(&ws)?;

    for _ in 0..50 {
        let inspected = flow_daemon::folder_probe::inspect_workspace_folder(&ws)
            .await
            .map_err(|err| err.message)?;
        assert!(inspected.is_writable_on_disk);
        assert_eq!(inspected.git_branch.as_deref(), Some("main"));
        let status = git(&ws, &["status", "--porcelain", "-uall"])?;
        assert_eq!(status, before_status);
        assert!(!status.contains(".prometheon_write_probe_"), "{status}");
    }

    assert_eq!(checkout_state(&ws)?, before_checkout);
    Ok(())
}

/// A project with two extra ReadWrite linked folders (one Git, one non-Git): starting and
/// finishing a run writes nothing into either non-root folder (no `.prometheon` entry, clean
/// `git status --porcelain -uall`, and byte-identical `.git/info/exclude`), while their
/// branch, Git, and link facts remain populated.
#[tokio::test]
async fn run_start_writes_nothing_into_non_root_linked_folders() -> TestResult {
    if !isolated_git("run_start_writes_nothing_into_non_root_linked_folders")? {
        return Ok(());
    }
    use std::os::unix::fs::PermissionsExt;

    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (ws, extra_git, extra_plain) = (
        user_repo(&root, true)?,
        root.join("extra_git"),
        root.join("extra_plain"),
    );
    for dir in [&extra_git, &extra_plain] {
        std::fs::create_dir_all(dir)?;
    }
    for args in [
        &["init", "-q", "-b", "develop"][..],
        &["config", "user.name", "T"],
        &["config", "user.email", "t@example.invalid"],
    ] {
        git(&extra_git, args)?;
    }
    std::fs::write(extra_git.join("README.md"), "linked\n")?;
    git(&extra_git, &["add", "README.md"])?;
    git(&extra_git, &["commit", "-q", "-m", "init"])?;
    let exclude = extra_git.join(".git/info/exclude");
    let before_exclude = std::fs::read(&exclude)?;

    let cli = root.join("hermes");
    std::fs::write(&cli, "#!/bin/sh\necho done\n")?;
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755))?;
    let config = DaemonConfig {
        data_dir: root.join("data"),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d =
        start_daemon_with_detector(support::accepted(config), Arc::new(FakeHermes(cli))).await?;
    let project: Project = serde_json::from_value(
        send(
            &d,
            Method::POST,
            "/api/projects",
            Some(json!({ "name": "L", "description": "", "root_path": ws })),
        )
        .await?
        .1,
    )?;
    let uri = format!("/api/projects/{}/folders", project.id);
    for (label, path) in [("extra-git", &extra_git), ("extra-plain", &extra_plain)] {
        let body = json!({ "path": path, "label": label, "is_primary_output": false, "access": "ReadWrite", "description": "" });
        let (status, linked) = send(&d, Method::POST, &uri, Some(body)).await?;
        assert_eq!(status, StatusCode::CREATED, "{linked}");
    }

    let worker = agent(&d, "Hermes", "hermes-default", "Worker").await?;
    let details = run_to_end(&d, &ws, flow_of(&[worker])).await?;
    assert_eq!(details.summary.status, RunStatus::Succeeded, "{details:?}");

    assert!(ws.join(".prometheon").is_dir());
    for dir in [&extra_git, &extra_plain] {
        assert!(
            std::fs::symlink_metadata(dir.join(".prometheon")).is_err(),
            "{}",
            dir.display()
        );
    }
    assert_eq!(git(&extra_git, &["status", "--porcelain", "-uall"])?, "");
    assert_eq!(std::fs::read(&exclude)?, before_exclude);

    let (status, body) = send(
        &d,
        Method::GET,
        &format!("/api/projects/{}", project.id),
        None,
    )
    .await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    let refreshed: Project = serde_json::from_value(body)?;
    for (path, is_git, branch, link_status) in [
        (&ws, true, Some("main"), FolderLinkStatus::Ready),
        (&extra_git, true, Some("develop"), FolderLinkStatus::Ready),
        (&extra_plain, false, None, FolderLinkStatus::NonGit),
    ] {
        let f = refreshed
            .linked_folders
            .iter()
            .find(|f| f.path == *path)
            .ok_or("missing folder")?;
        assert!(f.is_writable_on_disk, "{f:?}");
        assert_eq!(f.is_git_repo, Some(is_git), "{f:?}");
        assert_eq!(f.git_branch.as_deref(), branch, "{f:?}");
        assert_eq!(f.link_status, Some(link_status), "{f:?}");
    }
    assert!(std::fs::symlink_metadata(extra_git.join(".prometheon")).is_err());
    assert!(std::fs::symlink_metadata(extra_plain.join(".prometheon")).is_err());
    assert_eq!(std::fs::read(&exclude)?, before_exclude);

    d.shutdown().await;
    Ok(())
}
