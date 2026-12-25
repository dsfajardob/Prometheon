#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! ART-04: a launched session keeps the art direction it started with (`None` when empty),
//! asset workers and plain `Asset`-output nodes receive `PromptPartOrigin::ArtDirection` in
//! their main prompt (never system prompt) and invocation inspector parts, non-asset nodes,
//! consults, step verdict checks and trial runs receive none, and standalone flow runs read
//! the project's current art direction. Fake Hermes CLI only.

mod support;

use std::{
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Arc,
    time::{Duration, Instant},
};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, header},
};
use flow_contracts::{
    AgentProfile, ArtDirection, CliProviderDetector, FlowConfigFile, FlowEngineBackend,
    GateDecision, GateDecisionRequest, GateKind, HarnessDetection, HarnessId, HexColor,
    InvocationDetailResponse, InvocationRecord, LoginState, OpenGate, PaletteColor,
    PromptPartOrigin, PromptSection, RunDetailsResponse, RunId, RunStatus, SelectCardsRequest,
    Session, SessionId, SessionStatus, session_runtime::InvocationKind,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, WorkspaceDb,
    agent_configs::persist_global_agent_profile_file_first, start_daemon_with_detector,
};
use flow_engine::TurnRoundFlowEngine;
use serde::Deserialize;
use serde_json::{Value, json};
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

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

#[derive(Debug, Deserialize)]
struct CliRecord {
    run_id: Option<String>,
    node: Option<String>,
    sys: String,
    main: String,
}

fn init_git_repo(dir: &Path) -> TestResult {
    std::fs::write(dir.join("README.md"), "# Art\n")?;
    for args in [
        &["init"][..],
        &["config", "user.name", "Prometheon Test"],
        &["config", "user.email", "test@prometheon.invalid"],
        &["add", "."],
        &["commit", "-m", "init"],
    ] {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .stdin(Stdio::null())
            .output()?;
        if !out.status.success() {
            return Err(String::from_utf8_lossy(&out.stderr).into_owned().into());
        }
    }
    Ok(())
}

fn write_fake_hermes(cli_path: &Path, rec_dir: &Path) -> TestResult {
    let rec = rec_dir.display();
    let script = format!(
        r#"#!/usr/bin/env node
const fs = require('node:fs');
const path = require('node:path');
const args = process.argv.slice(2);
let sys = '', main = '';
for (let i = 0; i < args.length; i++) {{
  if (args[i] === '--system-prompt') sys = args[++i] ?? '';
  else if (args[i].startsWith('--query=')) main = args[i].slice(8);
}}
const seq = `${{Date.now()}}-${{process.pid}}-${{Math.random().toString(16).slice(2, 8)}}`;
fs.writeFileSync(path.join('{rec}', `${{seq}}.json`), JSON.stringify({{
  run_id: process.env.FLOW_RUN_ID ?? null,
  node: process.env.FLOW_NODE_ID ?? null,
  sys,
  main,
}}));
const png = Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=', 'base64');
(async () => {{
  if (main.includes('consults you while it works')) console.log('Consult reply');
  else if (main.includes('WORK_ASSET')) {{
    fs.mkdirSync('assets', {{ recursive: true }});
    fs.writeFileSync(`assets/worker-${{seq}}.png`, png);
    if (fs.existsSync('.git')) {{
      const cp = require('node:child_process');
      cp.execFileSync('git', ['add', '-A'], {{ stdio: 'ignore' }});
      cp.execFileSync('git', ['-c', 'user.name=T', '-c', 'user.email=t@t', 'commit', '-m', 'art'], {{ stdio: 'ignore' }});
    }}
    console.log('worker done');
  }} else if (main.includes('PLAIN_ASSET')) {{
    fs.mkdirSync('assets', {{ recursive: true }});
    fs.writeFileSync('assets/plain.png', png);
    console.log('plain done');
  }} else if (main.includes('WRITE_CODE')) {{
    if (process.env.PROMETHEON_TOOL_URL && process.env.PROMETHEON_RUN_TICKET && main.includes('agt_worker')) {{
      await fetch(process.env.PROMETHEON_TOOL_URL, {{
        method: 'POST',
        headers: {{ authorization: `Bearer ${{process.env.PROMETHEON_RUN_TICKET}}`, 'content-type': 'application/json' }},
        body: JSON.stringify({{
          jsonrpc: '2.0', id: 1, method: 'tools/call',
          params: {{ name: 'ask_agent', arguments: {{ agent_id: 'agt_worker', question: 'Palette?' }} }},
        }}),
      }});
    }}
    fs.writeFileSync(`code-${{seq}}.txt`, 'ok\n');
    console.log('code done');
  }} else if (main.includes('MAKE_CARDS')) console.log(JSON.stringify({{ cards: [{{ code: 'C-1', title: 'Hero', brief: 'Draw hero' }}] }}));
  else console.log('approved');
}})();
"#
    );
    std::fs::write(cli_path, script)?;
    std::fs::set_permissions(cli_path, std::fs::Permissions::from_mode(0o755))?;
    Ok(())
}

async fn api(
    d: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Option<Value>,
) -> TestResult<Value> {
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .header(header::CONTENT_TYPE, "application/json");
    let payload = body.map_or_else(
        || Ok(Body::empty()),
        |v| serde_json::to_vec(&v).map(Body::from),
    )?;
    let resp = d.router().oneshot(req.body(payload)?).await?;
    let (status, bytes) = (resp.status(), to_bytes(resp.into_body(), 8 << 20).await?);
    let val = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    if !status.is_success() {
        return Err(format!("{uri}: {status} {val}").into());
    }
    Ok(val)
}

fn art_of(style: &str, hex: &str) -> TestResult<ArtDirection> {
    Ok(ArtDirection {
        style: style.to_owned(),
        palette: vec![PaletteColor {
            hex: HexColor::new(hex)?,
            name: Some("Primary".to_owned()),
        }],
        avoid: vec!["blurry edges".to_owned()],
        sizes: Vec::new(),
        references: Vec::new(),
    })
}

async fn wait_run(d: &RunningDaemon, run_id: &RunId) -> TestResult {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let details: RunDetailsResponse = serde_json::from_value(
            api(d, Method::GET, &format!("/api/runs/{run_id}"), None).await?,
        )?;
        if !matches!(
            details.summary.status,
            RunStatus::Queued | RunStatus::Running
        ) {
            assert_eq!(details.summary.status, RunStatus::Succeeded, "{details:?}");
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(format!("run {run_id} timed out").into());
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
}

async fn wait_open_gate(
    d: &RunningDaemon,
    db: &WorkspaceDb,
    sid: &SessionId,
) -> TestResult<(Session, OpenGate)> {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let s: Session = serde_json::from_value(
            api(d, Method::GET, &format!("/api/sessions/{sid}"), None).await?,
        )?;
        if matches!(s.status, SessionStatus::Failed | SessionStatus::Cancelled)
            || s.turns
                .iter()
                .any(|t| t.status == flow_contracts::TurnStatus::Failed)
        {
            return Err(format!("session {sid} failed: {:?}", s.turns).into());
        }
        let gates = db.list_gates(Some(sid)).await?;
        if s.status == SessionStatus::NeedsYou
            && let Some((gate, _)) = gates.into_iter().find(|(_, open)| *open)
        {
            return Ok((s, gate));
        }
        if Instant::now() >= deadline {
            return Err(format!("session {sid} opened no gate (status {:?})", s.status).into());
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
}

async fn resolve_gate(d: &RunningDaemon, s: &Session, gate: &OpenGate) -> TestResult {
    if gate.kind == GateKind::SelectItems {
        let card_ids = s.cards.iter().map(|c| c.id.clone()).collect();
        let req = SelectCardsRequest {
            expected_version: gate.version,
            card_ids,
        };
        api(
            d,
            Method::POST,
            &format!("/api/sessions/{}/gates/{}/select-cards", s.id, gate.gate_id),
            Some(serde_json::to_value(req)?),
        )
        .await?;
    } else {
        let req = GateDecisionRequest {
            expected_version: gate.version,
            decision: GateDecision::Approve,
            confirm_open_comments: None,
        };
        api(
            d,
            Method::POST,
            &format!("/api/sessions/{}/gates/{}/decide", s.id, gate.gate_id),
            Some(serde_json::to_value(req)?),
        )
        .await?;
    }
    Ok(())
}

async fn finish_session(d: &RunningDaemon, db: &WorkspaceDb, sid: &SessionId) -> TestResult {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let s: Session = serde_json::from_value(
            api(d, Method::GET, &format!("/api/sessions/{sid}"), None).await?,
        )?;
        if s.status == SessionStatus::Completed {
            return Ok(());
        }
        if matches!(s.status, SessionStatus::Failed | SessionStatus::Cancelled)
            || s.turns
                .iter()
                .any(|t| t.status == flow_contracts::TurnStatus::Failed)
        {
            return Err(format!("session {sid} failed: {:?}", s.turns).into());
        }
        let gates = db.list_gates(Some(sid)).await?;
        if let Some((gate, _)) = gates.into_iter().find(|(_, open)| *open) {
            resolve_gate(d, &s, &gate).await?;
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "session {sid} did not complete ({:?}): cards={:?}",
                s.status, s.cards
            )
            .into());
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
}

async fn check_invocation_art(
    d: &RunningDaemon,
    cli_records: &[CliRecord],
    inv: &InvocationRecord,
    expected_marker: Option<&str>,
) -> TestResult {
    let detail: InvocationDetailResponse = serde_json::from_value(
        api(
            d,
            Method::GET,
            &format!("/api/invocations/{}", inv.id),
            None,
        )
        .await?,
    )?;
    assert!(
        !detail
            .prompt_parts
            .iter()
            .any(|p| p.section == PromptSection::System
                && p.origin == PromptPartOrigin::ArtDirection),
        "system parts held ArtDirection: {:?}",
        detail.prompt_parts
    );
    let main_art: Vec<_> = detail
        .prompt_parts
        .iter()
        .filter(|p| p.section == PromptSection::Main && p.origin == PromptPartOrigin::ArtDirection)
        .collect();
    let is_consult = inv.kind == Some(InvocationKind::Consult);
    let cli = cli_records
        .iter()
        .find(|r| {
            r.run_id.as_deref() == Some(inv.run_id.as_str())
                && r.node.as_deref() == Some(inv.node_id.as_str())
                && r.main.contains("consults you while it works") == is_consult
        })
        .ok_or_else(|| format!("missing CLI record for {} ({:?})", inv.node_id, inv.kind))?;
    assert!(
        !cli.sys.contains("## Project art direction"),
        "sys prompt leak: {}",
        cli.sys
    );
    match expected_marker {
        Some(marker) => {
            assert_eq!(
                main_art.len(),
                1,
                "expected ArtDirection part for {}: {:?}",
                inv.node_id,
                detail.prompt_parts
            );
            assert!(
                main_art[0].content.contains(marker),
                "part missing {marker}: {}",
                main_art[0].content
            );
            assert!(
                cli.main.contains("## Project art direction") && cli.main.contains(marker),
                "CLI main missing {marker}: {}",
                cli.main
            );
        }
        None => {
            assert!(
                main_art.is_empty(),
                "unexpected ArtDirection part for {}: {main_art:?}",
                inv.node_id
            );
            assert!(
                !cli.main.contains("## Project art direction"),
                "CLI main leak for {}: {}",
                inv.node_id,
                cli.main
            );
        }
    }
    Ok(())
}

#[tokio::test]
async fn session_snapshots_art_direction_and_delivers_it_only_to_work_asset_nodes() -> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let [data, ws, rec_dir, bin_dir] = ["data", "ws", "rec", "bin"].map(|p| root.join(p));
    for dir in [&data, &ws, &rec_dir, &bin_dir] {
        std::fs::create_dir_all(dir)?;
    }
    init_git_repo(&ws)?;
    let cli_path = bin_dir.join("hermes");
    write_fake_hermes(&cli_path, &rec_dir)?;
    let d = start_daemon_with_detector(
        support::accepted(DaemonConfig {
            data_dir: data.clone(),
            port: 0,
            git_config_global: support::test_git_config(),
            ..DaemonConfig::default()
        }),
        Arc::new(FakeHermes(cli_path)),
    )
    .await?;

    for (id, sys, main, contract, worker, max_consults) in [
        (
            "agt_worker",
            "SYS_W",
            "WORK_ASSET",
            json!({ "kind": "asset", "accepted_mimes": [] }),
            Some(json!({ "ways": ["template", "code"], "output_path": "assets" })),
            None,
        ),
        (
            "agt_plain",
            "SYS_P",
            "PLAIN_ASSET",
            json!({ "kind": "any" }),
            None,
            None,
        ),
        (
            "agt_code",
            "SYS_C",
            "WRITE_CODE",
            json!({ "kind": "code", "check_command": null }),
            None,
            Some(2_u32),
        ),
        (
            "agt_cards",
            "SYS_K",
            "MAKE_CARDS",
            json!({ "kind": "cards" }),
            None,
            None,
        ),
        (
            "agt_verdict",
            "SYS_V",
            "CHECK_STEP",
            json!({ "kind": "verdict" }),
            None,
            None,
        ),
    ] {
        let mut runtime = json!({
            "runtime_kind": "cli_harness", "provider": "Hermes", "model": "hermes-default",
            "system_prompt": sys, "main_prompt": main,
            "tools": { "read": true, "edit": true, "shell": false, "web": false, "library_item_ids": [] }
        });
        if let Some(w) = worker {
            runtime["asset_worker"] = w;
        }
        let profile: AgentProfile = serde_json::from_value(json!({
            "id": id, "project_id": null, "name": id, "role": "worker", "avatar_cas_hash": null,
            "runtime": runtime, "output_contract": contract,
            "budgets": { "timeout_secs": 60, "max_turns": null, "max_consults": max_consults },
            "created_at_utc_ms": 1, "updated_at_utc_ms": 1
        }))?;
        persist_global_agent_profile_file_first(
            &d.state().db,
            &data,
            &profile,
            d.state().harness_registry.as_ref(),
            false,
            None,
        )
        .await
        .map_err(|e| format!("{e:?}"))?;
    }

    let link = |from: &str, port: &str, to: &str| json!({ "id": format!("{from}-{to}"), "from_node": from, "from_port": port, "to_node": to, "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff" });
    let session_flow: FlowConfigFile = serde_json::from_value(json!({
        "schema_version": 1, "flow_id": "flw_art_sess", "name": "Art Session", "description": "",
        "is_template": false, "engine_class": "TurnRoundFlowEngine",
        "start_node": { "node_id": "start", "label": "Start", "position": { "x": 0.0, "y": 0.0 } },
        "end_node": { "node_id": "end", "label": "End", "position": { "x": 900.0, "y": 0.0 } },
        "turns": [
            { "id": "stp_mix", "order_index": 1, "title": "Mix", "description": "", "output_kind": "Cards", "output_name": "cards", "check_by": "n_check" },
            { "id": "stp_next", "order_index": 2, "title": "Next", "description": "", "output_kind": "Any", "wait_for_me": true, "requires": "stp_mix" },
            { "id": "stp_cards", "order_index": 3, "title": "Cards", "description": "", "output_kind": "Any", "step_mode": "per_card_loop", "max_parallel_cards": 1, "wait_for_me": true, "gate": { "kind": "approve_card" }, "requires": "stp_next" }
        ],
        "agents": [
            { "node_id": "n_worker", "label": "W", "agent_id": "agt_worker", "turn_id": "stp_mix", "output_globs": ["assets/*.png"], "position": { "x": 100.0, "y": 0.0 } },
            { "node_id": "n_plain", "label": "P", "agent_id": "agt_plain", "turn_id": "stp_mix", "output_kind": "Asset", "output_globs": ["assets/plain.png"], "position": { "x": 100.0, "y": 100.0 } },
            { "node_id": "n_code", "label": "C", "agent_id": "agt_code", "turn_id": "stp_mix", "position": { "x": 100.0, "y": 200.0 } },
            { "node_id": "n_cards", "label": "K", "agent_id": "agt_cards", "turn_id": "stp_mix", "position": { "x": 100.0, "y": 300.0 } },
            { "node_id": "n_check", "label": "V", "agent_id": "agt_verdict", "turn_id": "stp_mix", "output_kind": "Verdict", "position": { "x": 250.0, "y": 300.0 } },
            { "node_id": "n_next_worker", "label": "NW", "agent_id": "agt_worker", "turn_id": "stp_next", "output_globs": ["assets/*.png"], "position": { "x": 450.0, "y": 0.0 } },
            { "node_id": "n_card_worker", "label": "CW", "agent_id": "agt_worker", "turn_id": "stp_cards", "output_globs": ["assets/*.png"], "position": { "x": 700.0, "y": 0.0 } }
        ],
        "connections": [
            link("start", "out", "n_worker"), link("start", "out", "n_plain"),
            link("start", "out", "n_code"), link("start", "out", "n_cards"),
            link("n_cards", "text", "n_check"), link("n_cards", "text", "n_next_worker"),
            link("n_next_worker", "text", "n_card_worker")
        ],
        "talk_lines": [{ "id": "tl_cw", "from_node": "n_code", "to_node": "n_worker", "direction": "one_way", "turn_id": "stp_mix" }],
        "inputs": [], "loops": []
    }))?;
    let solo_flow: FlowConfigFile = serde_json::from_value(json!({
        "schema_version": 1, "flow_id": "flw_art_solo", "name": "Art Solo", "description": "",
        "is_template": false, "engine_class": "TurnRoundFlowEngine",
        "start_node": { "node_id": "start", "label": "Start", "position": { "x": 0.0, "y": 0.0 } },
        "end_node": { "node_id": "end", "label": "End", "position": { "x": 400.0, "y": 0.0 } },
        "turns": [{ "id": "stp_solo", "order_index": 1, "title": "Solo", "description": "", "output_kind": "Any" }],
        "agents": [
            { "node_id": "n_solo_worker", "label": "SW", "agent_id": "agt_worker", "turn_id": "stp_solo", "output_globs": ["assets/*.png"], "position": { "x": 150.0, "y": 0.0 } },
            { "node_id": "n_solo_plain", "label": "SP", "agent_id": "agt_plain", "turn_id": "stp_solo", "output_kind": "Asset", "output_globs": ["assets/plain.png"], "position": { "x": 150.0, "y": 100.0 } },
            { "node_id": "n_solo_code", "label": "SC", "agent_id": "agt_code", "turn_id": "stp_solo", "position": { "x": 150.0, "y": 200.0 } }
        ],
        "connections": [link("start", "out", "n_solo_worker"), link("start", "out", "n_solo_plain"), link("start", "out", "n_solo_code")],
        "inputs": [], "loops": []
    }))?;
    for cfg in [&session_flow, &solo_flow] {
        let graph = TurnRoundFlowEngine.compile_config_to_graph(cfg)?;
        api(
            &d,
            Method::POST,
            "/api/flows",
            Some(serde_json::to_value(graph)?),
        )
        .await?;
    }

    let proj = api(
        &d,
        Method::POST,
        "/api/projects",
        Some(json!({ "name": "ArtProj", "description": "", "root_path": ws })),
    )
    .await?;
    let project_id = proj["id"].as_str().ok_or("project id")?.to_owned();
    let ws_store = d.state().workspaces.open(&ws).await?;
    let launch_req = |title: &str| json!({ "project_id": project_id, "flow_id": "flw_art_sess", "title": title, "brief": "Ship hero pack", "yolo_enabled": false, "delivery_policy": "Manual", "turns": [], "max_rounds": 1 });

    // 1. Unsaved / empty art direction snapshots `None`; non-empty snapshots `Some(art_v1)`.
    let s0: Session = serde_json::from_value(
        api(&d, Method::POST, "/api/sessions", Some(launch_req("S0"))).await?,
    )?;
    assert_eq!(
        s0.launch_snapshot
            .as_ref()
            .and_then(|s| s.art_direction.as_ref()),
        None
    );
    let _ = wait_open_gate(&d, ws_store.db(), &s0.id).await?;
    api(
        &d,
        Method::POST,
        &format!("/api/sessions/{}/cancel", s0.id),
        Some(json!({})),
    )
    .await?;

    let art_v1 = art_of("Watercolor storybook style", "#112233")?;
    ws_store.db().save_art_direction(&art_v1, None).await?;
    let s1: Session = serde_json::from_value(
        api(&d, Method::POST, "/api/sessions", Some(launch_req("S1"))).await?,
    )?;
    assert_eq!(
        s1.launch_snapshot
            .as_ref()
            .and_then(|s| s.art_direction.as_ref()),
        Some(&art_v1)
    );
    let (s1_step1, gate_before_next) = wait_open_gate(&d, ws_store.db(), &s1.id).await?;

    // 2a. Change art direction to A2 while S1 runs: new session S2 gets A2, S1's next step keeps A1.
    let art_v2 = art_of("Neon synthwave grid", "#AABBCC")?;
    ws_store.db().save_art_direction(&art_v2, None).await?;
    let s2: Session = serde_json::from_value(
        api(&d, Method::POST, "/api/sessions", Some(launch_req("S2"))).await?,
    )?;
    assert_eq!(
        s2.launch_snapshot
            .as_ref()
            .and_then(|s| s.art_direction.as_ref()),
        Some(&art_v2)
    );
    let _ = wait_open_gate(&d, ws_store.db(), &s2.id).await?;
    api(
        &d,
        Method::POST,
        &format!("/api/sessions/{}/cancel", s2.id),
        Some(json!({})),
    )
    .await?;

    resolve_gate(&d, &s1_step1, &gate_before_next).await?;
    let (s1_step2, gate_before_cards) = wait_open_gate(&d, ws_store.db(), &s1.id).await?;
    assert_ne!(gate_before_cards.gate_id, gate_before_next.gate_id);

    // 2b. Clear art direction while S1 runs: new session S3 snapshots `None`, S1's card run keeps A1.
    let cleared = ArtDirection {
        style: "  \n ".to_owned(),
        avoid: vec![" ".to_owned()],
        ..ArtDirection::default()
    };
    ws_store.db().save_art_direction(&cleared, None).await?;
    let s3: Session = serde_json::from_value(
        api(&d, Method::POST, "/api/sessions", Some(launch_req("S3"))).await?,
    )?;
    assert_eq!(
        s3.launch_snapshot
            .as_ref()
            .and_then(|s| s.art_direction.as_ref()),
        None
    );
    let _ = wait_open_gate(&d, ws_store.db(), &s3.id).await?;
    api(
        &d,
        Method::POST,
        &format!("/api/sessions/{}/cancel", s3.id),
        Some(json!({})),
    )
    .await?;

    resolve_gate(&d, &s1_step2, &gate_before_cards).await?;
    finish_session(&d, ws_store.db(), &s1.id).await?;

    // 5 & 4(trial). Save A3; standalone non-session flow run gets A3 on asset nodes, trial gets none.
    let art_v3 = art_of("Brutalist monochrome", "#445566")?;
    ws_store.db().save_art_direction(&art_v3, None).await?;
    let solo = api(
        &d,
        Method::POST,
        "/api/flows/flw_art_solo/runs",
        Some(json!({ "workspace_root": ws })),
    )
    .await?;
    let solo_run_id = RunId::new(solo["run_id"].as_str().ok_or("solo run_id")?);
    wait_run(&d, &solo_run_id).await?;
    let trial = api(
        &d,
        Method::POST,
        "/api/agents/agt_worker/test",
        Some(json!({ "workspace_root": ws, "brief": "Trial icon" })),
    )
    .await?;
    let trial_run_id = RunId::new(trial["run_id"].as_str().ok_or("trial run_id")?);
    wait_run(&d, &trial_run_id).await?;

    let mut cli_records = Vec::new();
    for entry in std::fs::read_dir(&rec_dir)? {
        cli_records.push(serde_json::from_str::<CliRecord>(
            &std::fs::read_to_string(entry?.path())?,
        )?);
    }
    let s1_invs: Vec<InvocationRecord> = serde_json::from_value(
        api(
            &d,
            Method::GET,
            &format!("/api/sessions/{}/invocations", s1.id),
            None,
        )
        .await?,
    )?;
    for (node, kind, marker) in [
        (
            "n_worker",
            InvocationKind::Work,
            Some("Watercolor storybook style"),
        ),
        (
            "n_plain",
            InvocationKind::Work,
            Some("Watercolor storybook style"),
        ),
        ("n_code", InvocationKind::Work, None),
        ("n_cards", InvocationKind::Work, None),
        ("n_worker", InvocationKind::Consult, None),
        ("n_check", InvocationKind::Work, None),
        (
            "n_next_worker",
            InvocationKind::Work,
            Some("Watercolor storybook style"),
        ),
        (
            "n_card_worker",
            InvocationKind::Work,
            Some("Watercolor storybook style"),
        ),
    ] {
        let inv = s1_invs
            .iter()
            .find(|i| i.node_id.as_str() == node && i.kind == Some(kind))
            .ok_or_else(|| format!("S1 missing ({node}, {kind:?})"))?;
        if node == "n_card_worker" {
            assert!(
                inv.card_id.is_some(),
                "expected card_id on card run: {inv:?}"
            );
        }
        check_invocation_art(&d, &cli_records, inv, marker).await?;
    }
    for (sid, marker) in [(&s2.id, Some("Neon synthwave grid")), (&s3.id, None)] {
        let invs: Vec<InvocationRecord> = serde_json::from_value(
            api(
                &d,
                Method::GET,
                &format!("/api/sessions/{sid}/invocations"),
                None,
            )
            .await?,
        )?;
        for node in ["n_worker", "n_plain"] {
            let inv = invs
                .iter()
                .find(|i| i.node_id.as_str() == node && i.kind == Some(InvocationKind::Work))
                .ok_or_else(|| format!("{sid} missing {node}"))?;
            check_invocation_art(&d, &cli_records, inv, marker).await?;
        }
    }
    let solo_invs: Vec<InvocationRecord> = serde_json::from_value(
        api(
            &d,
            Method::GET,
            &format!("/api/runs/{solo_run_id}/invocations"),
            None,
        )
        .await?,
    )?;
    for (node, marker) in [
        ("n_solo_worker", Some("Brutalist monochrome")),
        ("n_solo_plain", Some("Brutalist monochrome")),
        ("n_solo_code", None),
    ] {
        let inv = solo_invs
            .iter()
            .find(|i| i.node_id.as_str() == node)
            .ok_or_else(|| format!("solo missing {node}"))?;
        check_invocation_art(&d, &cli_records, inv, marker).await?;
    }
    let trial_invs: Vec<InvocationRecord> = serde_json::from_value(
        api(
            &d,
            Method::GET,
            &format!("/api/runs/{trial_run_id}/invocations"),
            None,
        )
        .await?,
    )?;
    check_invocation_art(
        &d,
        &cli_records,
        trial_invs.first().ok_or("missing trial")?,
        None,
    )
    .await?;

    d.shutdown().await;
    Ok(())
}
