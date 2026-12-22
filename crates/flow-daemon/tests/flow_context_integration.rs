#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! Session data-field validation across single-node and multi-node steps, repair prompts,
//! extra-field preservation, `Text` node-kind overrides, and immediate `Code` node field checks
//! (`CONTEXT-02C`).

mod support;

use std::{
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    AttentionItem, AttentionKind, CardExecutionState, CliProviderDetector, CodeNodeTestRunResponse,
    FlowConfigFile, FlowEngineBackend, HarnessDetection, HarnessId, LoginState, Session,
    SessionCheckpoint, SessionDashboardResponse, SessionStatus, TurnStatus,
};
use flow_daemon::{DaemonConfig, RunningDaemon, WorkspaceLookup, start_daemon_with_detector};
use flow_engine::TurnRoundFlowEngine;
use serde_json::{Value, json};
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

struct FakeClaude(PathBuf);

#[async_trait]
impl CliProviderDetector for FakeClaude {
    async fn detect(&self) -> Vec<HarnessDetection> {
        vec![HarnessDetection {
            harness_id: HarnessId::new("ClaudeCode"),
            version: Some("2.1.0-fake".to_owned()),
            checked_versions: None,
            checked_version_notice: None,
            installed: true,
            login: LoginState::SignedIn,
            resolved_path: Some(self.0.clone()),
        }]
    }
}

async fn send(
    d: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Option<Value>,
) -> TestResult<(StatusCode, Value)> {
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .header(header::CONTENT_TYPE, "application/json")
        .body(match body {
            Some(v) => Body::from(serde_json::to_vec(&v)?),
            None => Body::empty(),
        })?;
    let resp = d.router().oneshot(req).await?;
    let (status, bytes) = (resp.status(), to_bytes(resp.into_body(), 4 << 20).await?);
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

fn claude_stream(answer: &str) -> String {
    let lines = [
        json!({
            "type": "assistant",
            "message": {
                "model": "claude-opus-4-6",
                "content": [{"type": "text", "text": answer}]
            }
        }),
        json!({
            "type": "result",
            "subtype": "success",
            "is_error": false,
            "result": answer,
            "session_id": "ses_fake",
            "usage": {"input_tokens": 12, "output_tokens": 6}
        }),
    ];
    lines.map(|l| format!("{l}\n")).concat()
}

/// Writes a fake `claude` wrapper over `tests/fixtures/fake-cli-provider.mjs` that matches each
/// invocation's prompt against `markers`, increments `<root>/<marker>.count`, saves the prompt to
/// `<root>/<marker>.<call>.prompt`, and streams `<root>/<marker>.<call>.jsonl` (falling back to
/// `<root>/<marker>.default.jsonl`).
fn install_fake_claude(root: &Path, scripts: &[(&str, &[&str], &str)]) -> TestResult<PathBuf> {
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/fake-cli-provider.mjs");
    let fixture_escaped = fixture.to_string_lossy().replace('\'', "'\\''");
    let dir_escaped = root.to_string_lossy().replace('\'', "'\\''");
    std::fs::write(root.join("fallback.jsonl"), claude_stream("done"))?;

    let mut marker_list = String::new();
    for (marker, calls, fallback) in scripts {
        for (idx, ans) in calls.iter().enumerate() {
            let n = idx + 1;
            std::fs::write(root.join(format!("{marker}.{n}.jsonl")), claude_stream(ans))?;
        }
        std::fs::write(
            root.join(format!("{marker}.default.jsonl")),
            claude_stream(fallback),
        )?;
        marker_list.push_str(marker);
        marker_list.push(' ');
    }

    let cli = root.join("claude");
    let script = format!(
        "#!/bin/sh\n\
         for arg in \"$@\"; do\n\
           case \"$arg\" in --version|-V)\n\
             exec node '{fixture_escaped}' --provider=claude \"$@\" ;;\n\
           esac\n\
         done\n\
         p=$(cat)\n\
         pf_default='{dir_escaped}/fallback.prompt'\n\
         printf '%s' \"$p\" > \"$pf_default\"\n\
         for m in {marker_list}; do\n\
           case \"$p\" in *\"$m\"*)\n\
             cf='{dir_escaped}/'\"$m\".count\n\
             n=0\n\
             [ -f \"$cf\" ] && n=$(cat \"$cf\")\n\
             n=$((n + 1))\n\
             printf '%s' \"$n\" > \"$cf\"\n\
             pf='{dir_escaped}/'\"$m\".\"$n\".prompt\n\
             printf '%s' \"$p\" > \"$pf\"\n\
             fx='{dir_escaped}/'\"$m\".\"$n\".jsonl\n\
             [ -f \"$fx\" ] || fx='{dir_escaped}/'\"$m\".default.jsonl\n\
             exec node '{fixture_escaped}' --provider=claude --no-deliverable --stream-fixture=\"$fx\" \"$@\" < \"$pf\"\n\
             ;;\n\
           esac\n\
         done\n\
         exec node '{fixture_escaped}' --provider=claude --no-deliverable --stream-fixture='{dir_escaped}/fallback.jsonl' \"$@\" < \"$pf_default\"\n"
    );
    std::fs::write(&cli, script)?;
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755))?;
    Ok(cli)
}

fn call_count(root: &Path, marker: &str) -> u32 {
    std::fs::read_to_string(root.join(format!("{marker}.count")))
        .ok()
        .and_then(|s| s.trim().parse::<u32>().ok())
        .unwrap_or(0)
}

fn call_prompt(root: &Path, marker: &str, call: u32) -> TestResult<String> {
    Ok(std::fs::read_to_string(
        root.join(format!("{marker}.{call}.prompt")),
    )?)
}

async fn boot_daemon(
    root: &Path,
    scripts: &[(&str, &[&str], &str)],
) -> TestResult<(RunningDaemon, Value)> {
    let ws = root.join("ws");
    std::fs::create_dir_all(&ws)?;
    let cli = install_fake_claude(root, scripts)?;
    let cfg = DaemonConfig {
        data_dir: root.join("data"),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d = start_daemon_with_detector(support::accepted(cfg), Arc::new(FakeClaude(cli))).await?;
    let (st, proj) = send(
        &d,
        Method::POST,
        "/api/projects",
        Some(json!({"name": "CtxProj", "description": "", "root_path": ws})),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED, "{proj}");
    Ok((d, proj["id"].clone()))
}

async fn create_agent(
    d: &RunningDaemon,
    name: &str,
    prompt: &str,
    contract: Value,
) -> TestResult<String> {
    let tools = json!({
        "read": true,
        "edit": false,
        "shell": false,
        "web": false,
        "library_item_ids": []
    });
    let req = json!({
        "project_id": null,
        "name": name,
        "role": "Worker",
        "avatar_cas_hash": null,
        "runtime": {
            "runtime_kind": "cli_harness",
            "provider": "ClaudeCode",
            "model": "claude-opus-4-6",
            "effort": null,
            "system_prompt": "",
            "main_prompt": prompt,
            "tools": tools
        },
        "output_contract": contract,
        "budgets": {"timeout_secs": 60, "max_turns": null, "max_consults": null},
        "ui_meta": null,
        "loop_guard": null
    });
    let (st, body) = send(d, Method::POST, "/api/agents", Some(req)).await?;
    assert_eq!(st, StatusCode::CREATED, "{body}");
    Ok(body["id"].as_str().ok_or("missing agent id")?.to_owned())
}

async fn wait_until<T>(
    d: &RunningDaemon,
    root: &Path,
    sid: &str,
    done: impl Fn(&Session, &[SessionCheckpoint]) -> Option<T>,
) -> TestResult<T> {
    for _ in 0..400 {
        let (_, body) = send(d, Method::GET, &format!("/api/sessions/{sid}"), None).await?;
        let s: Session = serde_json::from_value(body)?;
        let cps = match d.state().workspaces.lookup(&root.join("ws")).await? {
            WorkspaceLookup::Open(store) => store.db().list_checkpoints(&s.id).await?,
            WorkspaceLookup::Unavailable(_)
            | WorkspaceLookup::Uninitialized(_)
            | WorkspaceLookup::Outdated(_) => Vec::new(),
        };
        if let Some(found) = done(&s, &cps) {
            return Ok(found);
        }
        tokio::time::sleep(Duration::from_millis(75)).await;
    }
    Err("timed out waiting for session condition".into())
}

fn price_data_contract() -> Value {
    json!({
        "kind": "data",
        "json_schema": null,
        "fields": [
            {
                "name": "price",
                "field_type": "number",
                "required": true,
                "description": "Unit price"
            }
        ]
    })
}

#[tokio::test]
async fn agent_data_field_repairs_once_keeps_extra_fields_and_records_dashboard_sample()
-> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let scripts: &[(&str, &[&str], &str)] = &[
        (
            "QUOTE_AGENT_MARKER",
            &[
                r#"{"price":"12"}"#,
                r#"{"price":12,"currency":"EUR","vendor":"Acme"}"#,
            ],
            r#"{"price":12}"#,
        ),
        (
            "SUMMARY_AGENT_MARKER",
            &["Summary ready."],
            "Summary ready.",
        ),
    ];
    let (d, project_id) = boot_daemon(&root, scripts).await?;
    let outcome = async {
        let pricer_id =
            create_agent(&d, "Quote Agent", "QUOTE_AGENT_MARKER", price_data_contract()).await?;
        let writer_id = create_agent(
            &d,
            "Summary Writer",
            "SUMMARY_AGENT_MARKER",
            json!({"kind": "text", "expected_files": []}),
        )
        .await?;

        let flow_cfg: FlowConfigFile = serde_json::from_value(json!({
            "schema_version": 1,
            "flow_id": "flw_ctx_repair",
            "name": "Quote & Summarize",
            "description": "",
            "is_template": false,
            "engine_class": "TurnRoundFlowEngine",
            "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
            "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
            "turns": [
                {"id": "s_quote", "order_index": 1, "title": "Quote", "description": "", "output_kind": "Data"},
                {"id": "s_sum", "order_index": 2, "title": "Summarize", "description": "", "output_kind": "Text"}
            ],
            "inputs": [],
            "loops": [],
            "agents": [
                {"node_id": "n_quote", "label": "Pricer", "agent_id": pricer_id, "turn_id": "s_quote", "position": {"x": 2, "y": 0}},
                {"node_id": "n_sum", "label": "Writer", "agent_id": writer_id, "turn_id": "s_sum", "position": {"x": 5, "y": 0}}
            ],
            "connections": [
                {"id": "e1", "from_node": "start", "from_port": "out", "to_node": "n_quote", "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"},
                {"id": "e2", "from_node": "n_quote", "from_port": "text", "to_node": "n_sum", "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"}
            ]
        }))?;
        let graph = TurnRoundFlowEngine.compile_config_to_graph(&flow_cfg)?;
        let (st, body) = send(&d, Method::POST, "/api/flows", Some(serde_json::to_value(graph)?)).await?;
        assert_eq!(st, StatusCode::CREATED, "{body}");

        let (st, sess) = send(
            &d,
            Method::POST,
            "/api/sessions",
            Some(json!({
                "project_id": project_id,
                "flow_id": "flw_ctx_repair",
                "title": "Quote Session",
                "brief": "Price widget",
                "yolo_enabled": true,
                "turns": [],
                "delivery_policy": "Manual"
            })),
        )
        .await?;
        assert_eq!(st, StatusCode::CREATED, "{sess}");
        let sid = sess["id"].as_str().ok_or("no session id")?;

        let completed = wait_until(&d, &root, sid, |s, _| {
            matches!(s.status, SessionStatus::Completed | SessionStatus::Failed)
                .then(|| s.clone())
        })
        .await?;
        assert_eq!(completed.status, SessionStatus::Completed, "{:?}", completed.turns);

        // AC 1: Fake CLI counted exactly two calls for Pricer; call 2 got 'Fix your last output'
        // naming both the agent ('Pricer') and the field ('price') without quoting raw value '"12"'.
        assert_eq!(call_count(&root, "QUOTE_AGENT_MARKER"), 2);
        let repair_prompt = call_prompt(&root, "QUOTE_AGENT_MARKER", 2)?;
        assert!(repair_prompt.contains("Fix your last output"), "{repair_prompt}");
        assert!(repair_prompt.contains("Pricer"), "{repair_prompt}");
        assert!(repair_prompt.contains("price"), "{repair_prompt}");
        assert!(!repair_prompt.contains("\"12\""), "{repair_prompt}");

        // AC 3: Undeclared extra fields ('currency', 'vendor') are in Step 1's recorded output
        // and reach Step 2's agent unchanged.
        let quote_turn = completed
            .turns
            .iter()
            .find(|t| t.title == "Quote")
            .ok_or("missing Quote turn")?;
        let recorded = &quote_turn.outputs.first().ok_or("missing Quote output")?.summary;
        assert!(recorded.contains("currency") && recorded.contains("EUR"), "{recorded}");
        assert!(recorded.contains("vendor") && recorded.contains("Acme"), "{recorded}");

        assert_eq!(call_count(&root, "SUMMARY_AGENT_MARKER"), 1);
        let sum_prompt = call_prompt(&root, "SUMMARY_AGENT_MARKER", 1)?;
        assert!(
            sum_prompt.contains(r#""currency":"EUR""#) || sum_prompt.contains(r#""currency": "EUR""#),
            "{sum_prompt}"
        );
        assert!(
            sum_prompt.contains(r#""vendor":"Acme""#) || sum_prompt.contains(r#""vendor": "Acme""#),
            "{sum_prompt}"
        );

        // AC 6: Round dashboard extracted declared `price` KPI via shared `run_samples`.
        let (st, dash_val) = send(
            &d,
            Method::GET,
            &format!("/api/sessions/{sid}/dashboard"),
            None,
        )
        .await?;
        assert_eq!(st, StatusCode::OK);
        let dash: SessionDashboardResponse = serde_json::from_value(dash_val)?;
        assert!(
            dash.available_unpinned_kpis.contains(&"price".to_owned()),
            "{dash:?}"
        );
        Ok::<(), Box<dyn std::error::Error>>(())
    }
    .await;
    d.shutdown().await;
    outcome
}

#[tokio::test]
async fn second_wrong_data_answer_fails_step_without_third_call_and_offers_retry_turn() -> TestResult
{
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let scripts: &[(&str, &[&str], &str)] = &[(
        "BAD_TWICE_MARKER",
        &[
            r#"{"price":"bad-first-raw-val"}"#,
            r#"{"price":"bad-second-raw-val"}"#,
        ],
        r#"{"price":19}"#,
    )];
    let (d, project_id) = boot_daemon(&root, scripts).await?;
    let outcome = async {
        let pricer_id =
            create_agent(&d, "Quote Agent", "BAD_TWICE_MARKER", price_data_contract()).await?;
        let flow_cfg: FlowConfigFile = serde_json::from_value(json!({
            "schema_version": 1,
            "flow_id": "flw_ctx_fail_twice",
            "name": "Fail Twice",
            "description": "",
            "is_template": false,
            "engine_class": "TurnRoundFlowEngine",
            "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
            "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
            "turns": [
                {"id": "s_quote", "order_index": 1, "title": "Quote", "description": "", "output_kind": "Data"}
            ],
            "inputs": [],
            "loops": [],
            "agents": [
                {"node_id": "n_quote", "label": "Pricer", "agent_id": pricer_id, "turn_id": "s_quote", "position": {"x": 2, "y": 0}}
            ],
            "connections": [
                {"id": "e1", "from_node": "start", "from_port": "out", "to_node": "n_quote", "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"}
            ]
        }))?;
        let graph = TurnRoundFlowEngine.compile_config_to_graph(&flow_cfg)?;
        let (st, _) = send(&d, Method::POST, "/api/flows", Some(serde_json::to_value(graph)?)).await?;
        assert_eq!(st, StatusCode::CREATED);

        let (st, sess) = send(
            &d,
            Method::POST,
            "/api/sessions",
            Some(json!({
                "project_id": project_id,
                "flow_id": "flw_ctx_fail_twice",
                "title": "Fail Twice Session",
                "brief": "Price widget",
                "yolo_enabled": true,
                "turns": [],
                "delivery_policy": "Manual"
            })),
        )
        .await?;
        assert_eq!(st, StatusCode::CREATED, "{sess}");
        let sid = sess["id"].as_str().ok_or("no session id")?;

        let (failed_sess, cps) = wait_until(&d, &root, sid, |s, cps| {
            let turn = s.turns.first()?;
            (turn.status == TurnStatus::Failed
                && cps.iter().any(|c| c.state == CardExecutionState::Failed))
            .then(|| (s.clone(), cps.to_vec()))
        })
        .await?;

        // Give driver an extra beat to confirm zero third call happens on its own.
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert_eq!(call_count(&root, "BAD_TWICE_MARKER"), 2);

        let failed_cp = cps
            .iter()
            .find(|c| c.state == CardExecutionState::Failed)
            .ok_or("missing failed checkpoint")?;
        let err_text = failed_cp.error.as_deref().unwrap_or_default();
        assert!(
            err_text.contains("Pricer: Field 'price' must be a number."),
            "{err_text}"
        );
        assert!(!err_text.contains("bad-first-raw-val"), "{err_text}");
        assert!(!err_text.contains("bad-second-raw-val"), "{err_text}");

        // Attention endpoint surfaces FailedTurn (offering Retry / Retry turn), and POST /retry works.
        let turn_id = &failed_sess.turns.first().ok_or("missing turn")?.id;
        let (att_st, att_val) = send(&d, Method::GET, "/api/attention", None).await?;
        assert_eq!(att_st, StatusCode::OK);
        let items: Vec<AttentionItem> = serde_json::from_value(att_val)?;
        assert!(
            items.iter().any(|i| {
                i.session_id == failed_sess.id
                    && i.turn_id.as_ref() == Some(turn_id)
                    && i.kind == AttentionKind::FailedTurn
            }),
            "{items:?}"
        );

        // Retry turn runs call 3 (which uses default.jsonl -> {"price":19}) and completes!
        let (retry_st, retry_body) = send(
            &d,
            Method::POST,
            &format!("/api/sessions/{sid}/turns/{turn_id}/retry"),
            Some(json!({})),
        )
        .await?;
        assert!(retry_st.is_success(), "{retry_st}: {retry_body}");

        let after_retry = wait_until(&d, &root, sid, |s, _| {
            (s.status == SessionStatus::Completed).then(|| s.clone())
        })
        .await?;
        assert_eq!(after_retry.status, SessionStatus::Completed);
        assert_eq!(call_count(&root, "BAD_TWICE_MARKER"), 3);
        Ok::<(), Box<dyn std::error::Error>>(())
    }
    .await;
    d.shutdown().await;
    outcome
}

#[tokio::test]
async fn middle_of_step_agent_checked_text_override_skipped_and_step_last_nodes_preserved()
-> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let scripts: &[(&str, &[&str], &str)] = &[
        (
            "MID_DATA_MARKER",
            &[r#"{"price":"not-a-number"}"#, r#"{"price":42}"#],
            r#"{"price":42}"#,
        ),
        (
            "TEXT_OVERRIDE_MARKER",
            &["Plain text note, never JSON."],
            "Plain text note, never JSON.",
        ),
        (
            "FINAL_TEXT_MARKER",
            &["FINAL-WRITER-VALUE"],
            "FINAL-WRITER-VALUE",
        ),
        (
            "SIDE_VERDICT_MARKER",
            &["approved\nSIDE-VERDICT-VALUE"],
            "approved\nSIDE-VERDICT-VALUE",
        ),
    ];
    let (d, project_id) = boot_daemon(&root, scripts).await?;
    let outcome = async {
        let mid_agent =
            create_agent(&d, "Mid Quote Agent", "MID_DATA_MARKER", price_data_contract()).await?;
        // Same Data-with-fields contract on the agent profile, but its node will ask for Text!
        let override_agent = create_agent(
            &d,
            "Overridden Quote Agent",
            "TEXT_OVERRIDE_MARKER",
            price_data_contract(),
        )
        .await?;
        let final_writer = create_agent(
            &d,
            "Final Writer",
            "FINAL_TEXT_MARKER",
            json!({"kind": "text", "expected_files": []}),
        )
        .await?;
        let side_verdict = create_agent(
            &d,
            "Side Reviewer",
            "SIDE_VERDICT_MARKER",
            json!({"kind": "verdict"}),
        )
        .await?;

        // One step (`output_kind: "Text"`):
        //   start -> n_mid (Data with price) -> n_text_ask (output_kind: "Text") -> a_final (Text)
        //                                    \-> z_side (Verdict, sorts last by id!)
        // Both `a_final` and `z_side` are sink nodes in `step_last_nodes`, and `a_final` matches
        // the step's `Text` output_kind (`CUSTOM-02C`).
        let flow_cfg: FlowConfigFile = serde_json::from_value(json!({
            "schema_version": 1,
            "flow_id": "flw_ctx_mid_step",
            "name": "Middle Step Check",
            "description": "",
            "is_template": false,
            "engine_class": "TurnRoundFlowEngine",
            "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
            "end_node": {"node_id": "end", "label": "End", "position": {"x": 12, "y": 0}},
            "turns": [
                {"id": "s_pipe", "order_index": 1, "title": "Pipeline", "description": "", "output_kind": "Text"}
            ],
            "inputs": [],
            "loops": [],
            "agents": [
                {"node_id": "n_mid", "label": "Middle Pricer", "agent_id": mid_agent, "turn_id": "s_pipe", "position": {"x": 2, "y": 0}},
                {"node_id": "n_text_ask", "label": "Text Override", "agent_id": override_agent, "output_kind": "Text", "turn_id": "s_pipe", "position": {"x": 5, "y": 0}},
                {"node_id": "z_side", "label": "Side Verdict", "agent_id": side_verdict, "output_kind": "Verdict", "turn_id": "s_pipe", "position": {"x": 8, "y": 1}},
                {"node_id": "a_final", "label": "Final Writer", "agent_id": final_writer, "output_kind": "Text", "turn_id": "s_pipe", "position": {"x": 8, "y": 0}}
            ],
            "connections": [
                {"id": "e1", "from_node": "start", "from_port": "out", "to_node": "n_mid", "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"},
                {"id": "e2", "from_node": "n_mid", "from_port": "text", "to_node": "n_text_ask", "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"},
                {"id": "e3", "from_node": "n_text_ask", "from_port": "text", "to_node": "a_final", "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"},
                {"id": "e4", "from_node": "n_mid", "from_port": "text", "to_node": "z_side", "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"}
            ]
        }))?;
        let graph = TurnRoundFlowEngine.compile_config_to_graph(&flow_cfg)?;
        let (st, body) = send(&d, Method::POST, "/api/flows", Some(serde_json::to_value(graph)?)).await?;
        assert_eq!(st, StatusCode::CREATED, "{body}");

        let (st, sess) = send(
            &d,
            Method::POST,
            "/api/sessions",
            Some(json!({
                "project_id": project_id,
                "flow_id": "flw_ctx_mid_step",
                "title": "Mid Step Session",
                "brief": "Run pipeline",
                "yolo_enabled": true,
                "turns": [],
                "delivery_policy": "Manual"
            })),
        )
        .await?;
        assert_eq!(st, StatusCode::CREATED, "{sess}");
        let sid = sess["id"].as_str().ok_or("no session id")?;

        let completed = wait_until(&d, &root, sid, |s, _| {
            matches!(s.status, SessionStatus::Completed | SessionStatus::Failed)
                .then(|| s.clone())
        })
        .await?;
        assert_eq!(completed.status, SessionStatus::Completed, "{:?}", completed.turns);

        // Middle Pricer failed attempt 1 and ran repair on attempt 2; Text Override was NOT flagged.
        assert_eq!(call_count(&root, "MID_DATA_MARKER"), 2);
        let repair_prompt = call_prompt(&root, "MID_DATA_MARKER", 2)?;
        assert!(repair_prompt.contains("Fix your last output"), "{repair_prompt}");
        assert!(repair_prompt.contains("Middle Pricer"), "{repair_prompt}");
        assert!(!repair_prompt.contains("Text Override"), "{repair_prompt}");
        assert!(!repair_prompt.contains("not-a-number"), "{repair_prompt}");

        // CUSTOM-02C `step_last_nodes` rule is preserved: `a_final` (matching `Text`), not `z_side`.
        let summary = &completed
            .turns
            .first()
            .ok_or("missing Pipeline turn")?
            .outputs
            .first()
            .ok_or("missing Pipeline output")?
            .summary;
        assert!(
            summary.contains("FINAL-WRITER-VALUE") && !summary.contains("SIDE-VERDICT-VALUE"),
            "{summary}"
        );
        Ok::<(), Box<dyn std::error::Error>>(())
    }
    .await;
    d.shutdown().await;
    outcome
}

#[tokio::test]
async fn code_node_data_fields_fail_once_without_repair_and_match_test_run_sentence() -> TestResult
{
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (d, project_id) = boot_daemon(&root, &[]).await?;
    let outcome = async {
        let counter = root.join("code_runs.count");
        let counter_escaped = counter.to_string_lossy().replace('\'', "'\\''");
        let missing_field_script = format!(
            "cat >/dev/null\n\
             n=0\n\
             [ -f '{counter_escaped}' ] && n=$(cat '{counter_escaped}')\n\
             n=$((n + 1))\n\
             printf '%s' \"$n\" > '{counter_escaped}'\n\
             printf '{{\"price\":12}}\\n'\n"
        );

        let flow_cfg: FlowConfigFile = serde_json::from_value(json!({
            "schema_version": 1,
            "flow_id": "flw_code_fields",
            "name": "Code Fields",
            "description": "",
            "is_template": false,
            "engine_class": "TurnRoundFlowEngine",
            "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
            "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
            "turns": [
                {"id": "s_calc", "order_index": 1, "title": "Calculate", "description": "", "output_kind": "Data"}
            ],
            "inputs": [],
            "loops": [],
            "agents": [],
            "code_nodes": [
                {
                    "node_id": "c_calc",
                    "label": "Price Script",
                    "language": "Shell",
                    "script": missing_field_script,
                    "output_kind": "Data",
                    "writes_code": false,
                    "timeout_secs": 15,
                    "env_names": [],
                    "reviewed": true,
                    "data_fields": [
                        {"name": "price", "field_type": "number", "required": true},
                        {"name": "currency", "field_type": "text", "required": true}
                    ],
                    "turn_id": "s_calc",
                    "position": {"x": 3, "y": 0}
                }
            ],
            "connections": [
                {"id": "e1", "from_node": "start", "from_port": "out", "to_node": "c_calc", "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"}
            ]
        }))?;
        let graph = TurnRoundFlowEngine.compile_config_to_graph(&flow_cfg)?;
        let (st, body) = send(&d, Method::POST, "/api/flows", Some(serde_json::to_value(graph)?)).await?;
        assert_eq!(st, StatusCode::CREATED, "{body}");

        // 1. Test-run route (`code_routes.rs`) checks stored `data_fields` and reports `"invalid output: ..."`.
        let (tr_st, tr_val) = send(
            &d,
            Method::POST,
            "/api/flows/flw_code_fields/nodes/c_calc/test-run",
            Some(json!({
                "workspace_root": root.join("ws"),
                "language": "Shell",
                "script": "cat >/dev/null\nprintf '{\"price\":12}\\n'\n",
                "output_kind": "Data",
                "writes_code": false,
                "timeout_secs": 10,
                "env_names": [],
                "inputs": {}
            })),
        )
        .await?;
        assert_eq!(tr_st, StatusCode::OK);
        let tr_missing: CodeNodeTestRunResponse = serde_json::from_value(tr_val)?;
        assert!(!tr_missing.ok);
        let expected_missing = "invalid output: Required field 'currency' is missing.";
        assert_eq!(tr_missing.error.as_deref(), Some(expected_missing));

        // Wrong field type in test-run also reports `"invalid output: ..."` and never quotes raw value.
        let (tr_type_st, tr_type_val) = send(
            &d,
            Method::POST,
            "/api/flows/flw_code_fields/nodes/c_calc/test-run",
            Some(json!({
                "workspace_root": root.join("ws"),
                "language": "Shell",
                "script": "cat >/dev/null\nprintf '{\"price\":\"raw-twelve\",\"currency\":\"EUR\"}\\n'\n",
                "output_kind": "Data",
                "writes_code": false,
                "timeout_secs": 10,
                "env_names": [],
                "inputs": {}
            })),
        )
        .await?;
        assert_eq!(tr_type_st, StatusCode::OK);
        let tr_wrong_type: CodeNodeTestRunResponse = serde_json::from_value(tr_type_val)?;
        assert!(!tr_wrong_type.ok);
        assert_eq!(
            tr_wrong_type.error.as_deref(),
            Some("invalid output: Field 'price' must be a number.")
        );
        assert!(
            !tr_wrong_type
                .error
                .as_deref()
                .unwrap_or_default()
                .contains("raw-twelve")
        );

        // Non-object JSON stdout on a Data code node with `data_fields` fails with `Data output must be a JSON object.`.
        let (tr_arr_st, tr_arr_val) = send(
            &d,
            Method::POST,
            "/api/flows/flw_code_fields/nodes/c_calc/test-run",
            Some(json!({
                "workspace_root": root.join("ws"),
                "language": "Shell",
                "script": "cat >/dev/null\nprintf '[1, 2]\\n'\n",
                "output_kind": "Data",
                "writes_code": false,
                "timeout_secs": 10,
                "env_names": [],
                "inputs": {}
            })),
        )
        .await?;
        assert_eq!(tr_arr_st, StatusCode::OK);
        let tr_arr: CodeNodeTestRunResponse = serde_json::from_value(tr_arr_val)?;
        assert!(!tr_arr.ok);
        assert_eq!(
            tr_arr.error.as_deref(),
            Some("invalid output: Data output must be a JSON object.")
        );

        // 2. Session execution runs the code node ONCE (no repair) and fails with the exact same sentence.
        let (st, sess) = send(
            &d,
            Method::POST,
            "/api/sessions",
            Some(json!({
                "project_id": project_id,
                "flow_id": "flw_code_fields",
                "title": "Code Fields Session",
                "brief": "Run code calc",
                "yolo_enabled": true,
                "turns": [],
                "delivery_policy": "Manual"
            })),
        )
        .await?;
        assert_eq!(st, StatusCode::CREATED, "{sess}");
        let sid = sess["id"].as_str().ok_or("no session id")?;

        let (failed_sess, cps) = wait_until(&d, &root, sid, |s, cps| {
            let turn = s.turns.first()?;
            (turn.status == TurnStatus::Failed
                && cps.iter().any(|c| c.state == CardExecutionState::Failed))
            .then(|| (s.clone(), cps.to_vec()))
        })
        .await?;

        tokio::time::sleep(Duration::from_millis(120)).await;
        let runs = std::fs::read_to_string(&counter)?.trim().parse::<u32>()?;
        assert_eq!(runs, 1, "code node must run once without repair");

        let cp_err = cps
            .iter()
            .find(|c| c.state == CardExecutionState::Failed)
            .and_then(|c| c.error.as_deref())
            .unwrap_or_default();
        assert!(cp_err.contains(expected_missing), "{cp_err}");
        let activity: Vec<&str> = failed_sess.turns[0]
            .activity
            .iter()
            .map(|a| a.text.as_str())
            .collect();
        assert!(
            activity.iter().any(|t| t.contains(expected_missing)),
            "{activity:?}"
        );
        assert!(
            !activity.iter().any(|t| t.contains("Asked for a repair")),
            "{activity:?}"
        );
        Ok::<(), Box<dyn std::error::Error>>(())
    }
    .await;
    d.shutdown().await;
    outcome
}

#[tokio::test]
async fn seeded_or_retried_middle_agent_with_invalid_data_field_is_still_checked_and_repaired()
-> TestResult {
    // 1. Direct seeded-node case (`run_2` seeds `n_mid` with zero `invocations` row in `run_2`
    // via pause-drain + resume): `n_mid` exits 0 with `{"price":"bad-seeded"}`, run drains before
    // `n_end` runs, `resume` runs only `n_end` in `run_2` (seeding `n_mid`), and `finish_run`
    // recovers `n_mid`'s contract from `(session_id, turn_id)` and triggers repair (`call 2`).
    let tmp_seed = tempfile::TempDir::new()?;
    let root_seed = std::fs::canonicalize(tmp_seed.path())?;
    let ws_seed = root_seed.join("ws");
    std::fs::create_dir_all(&ws_seed)?;
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/fake-cli-provider.mjs");
    let fx_esc = fixture.to_string_lossy().replace('\'', "'\\''");
    let dir_esc = root_seed.to_string_lossy().replace('\'', "'\\''");
    std::fs::write(
        root_seed.join("mid_bad.jsonl"),
        claude_stream(r#"{"price":"bad-seeded"}"#),
    )?;
    std::fs::write(
        root_seed.join("mid_good.jsonl"),
        claude_stream(r#"{"price":55}"#),
    )?;
    std::fs::write(
        root_seed.join("end_ok.jsonl"),
        claude_stream("END-SEEDED-OK"),
    )?;

    let cli_seed = root_seed.join("claude");
    let seed_script = format!(
        "#!/bin/sh\n\
         for arg in \"$@\"; do\n\
           case \"$arg\" in --version|-V)\n\
             exec node '{fx_esc}' --provider=claude \"$@\" ;;\n\
           esac\n\
         done\n\
         p=$(cat)\n\
         case \"$p\" in\n\
           *SEED_MID_MARKER*)\n\
             cf='{dir_esc}/seed_mid.count'\n\
             n=0; [ -f \"$cf\" ] && n=$(cat \"$cf\"); n=$((n + 1))\n\
             printf '%s' \"$n\" > \"$cf\"\n\
             pf='{dir_esc}/seed_mid.'\"$n\"'.prompt'\n\
             printf '%s' \"$p\" > \"$pf\"\n\
             printf '1' > '{dir_esc}/mid_started'\n\
             if [ \"$n\" -eq 1 ]; then\n\
               i=0\n\
               while [ ! -f '{dir_esc}/release_mid' ] && [ \"$i\" -lt 200 ]; do\n\
                 sleep 0.05; i=$((i + 1))\n\
               done\n\
               exec node '{fx_esc}' --provider=claude --no-deliverable --stream-fixture='{dir_esc}/mid_bad.jsonl' \"$@\" < \"$pf\"\n\
             fi\n\
             exec node '{fx_esc}' --provider=claude --no-deliverable --stream-fixture='{dir_esc}/mid_good.jsonl' \"$@\" < \"$pf\"\n\
             ;;\n\
           *)\n\
             cf='{dir_esc}/seed_end.count'\n\
             n=0; [ -f \"$cf\" ] && n=$(cat \"$cf\"); n=$((n + 1))\n\
             printf '%s' \"$n\" > \"$cf\"\n\
             pf='{dir_esc}/seed_end.'\"$n\"'.prompt'\n\
             printf '%s' \"$p\" > \"$pf\"\n\
             exec node '{fx_esc}' --provider=claude --no-deliverable --stream-fixture='{dir_esc}/end_ok.jsonl' \"$@\" < \"$pf\"\n\
             ;;\n\
         esac\n"
    );
    std::fs::write(&cli_seed, seed_script)?;
    std::fs::set_permissions(&cli_seed, std::fs::Permissions::from_mode(0o755))?;
    let cfg_seed = DaemonConfig {
        data_dir: root_seed.join("data"),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d_seed =
        start_daemon_with_detector(support::accepted(cfg_seed), Arc::new(FakeClaude(cli_seed)))
            .await?;
    let seed_outcome = async {
        let (st, proj) = send(
            &d_seed,
            Method::POST,
            "/api/projects",
            Some(json!({"name": "SeedProj", "description": "", "root_path": ws_seed})),
        )
        .await?;
        assert_eq!(st, StatusCode::CREATED);
        let mid_id =
            create_agent(&d_seed, "Seed Mid", "SEED_MID_MARKER", price_data_contract()).await?;
        let end_id = create_agent(
            &d_seed,
            "Seed End",
            "SEED_END_MARKER",
            json!({"kind": "text", "expected_files": []}),
        )
        .await?;
        let flow_cfg: FlowConfigFile = serde_json::from_value(json!({
            "schema_version": 1,
            "flow_id": "flw_ctx_seeded",
            "name": "Seeded Check",
            "description": "",
            "is_template": false,
            "engine_class": "TurnRoundFlowEngine",
            "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
            "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
            "turns": [
                {"id": "s_pipe", "order_index": 1, "title": "Pipeline", "description": "", "output_kind": "Text"}
            ],
            "inputs": [],
            "loops": [],
            "agents": [
                {"node_id": "n_mid", "label": "Middle Pricer", "agent_id": mid_id, "turn_id": "s_pipe", "position": {"x": 2, "y": 0}},
                {"node_id": "n_end", "label": "Final Writer", "agent_id": end_id, "output_kind": "Text", "turn_id": "s_pipe", "position": {"x": 5, "y": 0}}
            ],
            "connections": [
                {"id": "e1", "from_node": "start", "from_port": "out", "to_node": "n_mid", "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"},
                {"id": "e2", "from_node": "n_mid", "from_port": "text", "to_node": "n_end", "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"}
            ]
        }))?;
        let graph = TurnRoundFlowEngine.compile_config_to_graph(&flow_cfg)?;
        let (st, _) = send(
            &d_seed,
            Method::POST,
            "/api/flows",
            Some(serde_json::to_value(graph)?),
        )
        .await?;
        assert_eq!(st, StatusCode::CREATED);
        let (st, sess) = send(
            &d_seed,
            Method::POST,
            "/api/sessions",
            Some(json!({
                "project_id": proj["id"],
                "flow_id": "flw_ctx_seeded",
                "title": "Seeded Session",
                "brief": "Run seeded pipeline",
                "yolo_enabled": true,
                "turns": [],
                "delivery_policy": "Manual"
            })),
        )
        .await?;
        assert_eq!(st, StatusCode::CREATED);
        let sid = sess["id"].as_str().ok_or("no session id")?;

        for _ in 0..200 {
            if root_seed.join("mid_started").exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(root_seed.join("mid_started").exists());

        // Pause while `n_mid` is finishing so the run drains right after `n_mid` (before `n_end`).
        let (p_st, p_body) = send(
            &d_seed,
            Method::POST,
            &format!("/api/sessions/{sid}/pause"),
            Some(json!({})),
        )
        .await?;
        assert!(p_st.is_success(), "{p_st}: {p_body}");
        std::fs::write(root_seed.join("release_mid"), "1")?;

        wait_until(&d_seed, &root_seed, sid, |s, _| {
            (s.status == SessionStatus::Paused).then_some(())
        })
        .await?;
        assert_eq!(call_count(&root_seed, "seed_mid"), 1);
        assert_eq!(call_count(&root_seed, "seed_end"), 0);

        // Resume: `run_2` seeds `n_mid` (no new `invocations` row for `n_mid` in `run_2`), runs
        // `n_end`, and `finish_run` still catches `n_mid`'s bad `price` field and repairs once!
        let (r_st, r_body) = send(
            &d_seed,
            Method::POST,
            &format!("/api/sessions/{sid}/resume"),
            Some(json!({})),
        )
        .await?;
        assert!(r_st.is_success(), "{r_st}: {r_body}");

        let completed = wait_until(&d_seed, &root_seed, sid, |s, _| {
            matches!(s.status, SessionStatus::Completed | SessionStatus::Failed).then(|| s.clone())
        })
        .await?;
        assert_eq!(completed.status, SessionStatus::Completed, "{:?}", completed.turns);
        // `seed_mid` ran only twice total: Call 1 before pause, skipped (seeded!) in `run_2`,
        // and Call 2 on the repair run triggered after `run_2` caught its seeded bad field!
        assert_eq!(call_count(&root_seed, "seed_mid"), 2);
        let repair_prompt = call_prompt(&root_seed, "seed_mid", 2)?;
        assert!(repair_prompt.contains("Fix your last output"), "{repair_prompt}");
        assert!(repair_prompt.contains("Middle Pricer"), "{repair_prompt}");
        assert!(!repair_prompt.contains("bad-seeded"), "{repair_prompt}");
        Ok::<(), Box<dyn std::error::Error>>(())
    }
    .await;
    d_seed.shutdown().await;
    seed_outcome?;

    // 2. Downstream failure + `Retry turn` (`POST .../turns/{turn_id}/retry`): `n_mid` exits 0
    // with `{"price":"bad-on-try1"}` while `n_end` fails its process on Attempt 1; on `Retry turn`,
    // `n_end` succeeds (whether `n_mid` is seeded by `plan_reuse` or re-run, `n_mid` only outputs
    // valid `{"price":77}` when asked to `'Fix your last output'`), and `finish_run` catches and
    // repairs `n_mid`'s invalid field!
    let tmp_retry = tempfile::TempDir::new()?;
    let root_retry = std::fs::canonicalize(tmp_retry.path())?;
    let ws_retry = root_retry.join("ws");
    std::fs::create_dir_all(&ws_retry)?;
    let rdir_esc = root_retry.to_string_lossy().replace('\'', "'\\''");
    std::fs::write(
        root_retry.join("rmid_bad.jsonl"),
        claude_stream(r#"{"price":"bad-on-try1"}"#),
    )?;
    std::fs::write(
        root_retry.join("rmid_good.jsonl"),
        claude_stream(r#"{"price":77}"#),
    )?;
    std::fs::write(
        root_retry.join("rend_ok.jsonl"),
        claude_stream("END-RETRY-OK"),
    )?;

    let cli_retry = root_retry.join("claude");
    let retry_script = format!(
        "#!/bin/sh\n\
         for arg in \"$@\"; do\n\
           case \"$arg\" in --version|-V)\n\
             exec node '{fx_esc}' --provider=claude \"$@\" ;;\n\
           esac\n\
         done\n\
         p=$(cat)\n\
         case \"$p\" in\n\
           *RETRY_MID_MARKER*)\n\
             cf='{rdir_esc}/retry_mid.count'\n\
             n=0; [ -f \"$cf\" ] && n=$(cat \"$cf\"); n=$((n + 1))\n\
             printf '%s' \"$n\" > \"$cf\"\n\
             pf='{rdir_esc}/retry_mid.'\"$n\"'.prompt'\n\
             printf '%s' \"$p\" > \"$pf\"\n\
             case \"$p\" in\n\
               *'Fix your last output'*)\n\
                 exec node '{fx_esc}' --provider=claude --no-deliverable --stream-fixture='{rdir_esc}/rmid_good.jsonl' \"$@\" < \"$pf\" ;;\n\
               *)\n\
                 exec node '{fx_esc}' --provider=claude --no-deliverable --stream-fixture='{rdir_esc}/rmid_bad.jsonl' \"$@\" < \"$pf\" ;;\n\
             esac\n\
             ;;\n\
           *)\n\
             cf='{rdir_esc}/retry_end.count'\n\
             n=0; [ -f \"$cf\" ] && n=$(cat \"$cf\"); n=$((n + 1))\n\
             printf '%s' \"$n\" > \"$cf\"\n\
             pf='{rdir_esc}/retry_end.'\"$n\"'.prompt'\n\
             printf '%s' \"$p\" > \"$pf\"\n\
             if [ \"$n\" -eq 1 ]; then\n\
               echo 'downstream process boom' >&2\n\
               exit 1\n\
             fi\n\
             exec node '{fx_esc}' --provider=claude --no-deliverable --stream-fixture='{rdir_esc}/rend_ok.jsonl' \"$@\" < \"$pf\"\n\
             ;;\n\
         esac\n"
    );
    std::fs::write(&cli_retry, retry_script)?;
    std::fs::set_permissions(&cli_retry, std::fs::Permissions::from_mode(0o755))?;
    let cfg_retry = DaemonConfig {
        data_dir: root_retry.join("data"),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d_retry = start_daemon_with_detector(
        support::accepted(cfg_retry),
        Arc::new(FakeClaude(cli_retry)),
    )
    .await?;
    let retry_outcome = async {
        let (st, proj) = send(
            &d_retry,
            Method::POST,
            "/api/projects",
            Some(json!({"name": "RetryProj", "description": "", "root_path": ws_retry})),
        )
        .await?;
        assert_eq!(st, StatusCode::CREATED);
        let mid_id = create_agent(
            &d_retry,
            "Retry Mid",
            "RETRY_MID_MARKER",
            price_data_contract(),
        )
        .await?;
        let end_id = create_agent(
            &d_retry,
            "Retry End",
            "RETRY_END_MARKER",
            json!({"kind": "text", "expected_files": []}),
        )
        .await?;
        let flow_cfg: FlowConfigFile = serde_json::from_value(json!({
            "schema_version": 1,
            "flow_id": "flw_ctx_retry_seed",
            "name": "Retry Seed Check",
            "description": "",
            "is_template": false,
            "engine_class": "TurnRoundFlowEngine",
            "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
            "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
            "turns": [
                {"id": "s_pipe", "order_index": 1, "title": "Pipeline", "description": "", "output_kind": "Text"}
            ],
            "inputs": [],
            "loops": [],
            "agents": [
                {"node_id": "n_mid", "label": "Middle Pricer", "agent_id": mid_id, "turn_id": "s_pipe", "position": {"x": 2, "y": 0}},
                {"node_id": "n_end", "label": "Final Writer", "agent_id": end_id, "output_kind": "Text", "turn_id": "s_pipe", "position": {"x": 5, "y": 0}}
            ],
            "connections": [
                {"id": "e1", "from_node": "start", "from_port": "out", "to_node": "n_mid", "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"},
                {"id": "e2", "from_node": "n_mid", "from_port": "text", "to_node": "n_end", "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"}
            ]
        }))?;
        let graph = TurnRoundFlowEngine.compile_config_to_graph(&flow_cfg)?;
        let (st, _) = send(
            &d_retry,
            Method::POST,
            "/api/flows",
            Some(serde_json::to_value(graph)?),
        )
        .await?;
        assert_eq!(st, StatusCode::CREATED);
        let (st, sess) = send(
            &d_retry,
            Method::POST,
            "/api/sessions",
            Some(json!({
                "project_id": proj["id"],
                "flow_id": "flw_ctx_retry_seed",
                "title": "Retry Seed Session",
                "brief": "Run retry pipeline",
                "yolo_enabled": true,
                "turns": [],
                "delivery_policy": "Manual"
            })),
        )
        .await?;
        assert_eq!(st, StatusCode::CREATED);
        let sid = sess["id"].as_str().ok_or("no session id")?;

        let failed = wait_until(&d_retry, &root_retry, sid, |s, _| {
            let turn = s.turns.first()?;
            (turn.status == TurnStatus::Failed).then(|| s.clone())
        })
        .await?;
        let turn_id = &failed.turns.first().ok_or("missing turn")?.id;
        let (rt_st, rt_body) = send(
            &d_retry,
            Method::POST,
            &format!("/api/sessions/{sid}/turns/{turn_id}/retry"),
            Some(json!({})),
        )
        .await?;
        assert!(rt_st.is_success(), "{rt_st}: {rt_body}");

        let completed = wait_until(&d_retry, &root_retry, sid, |s, _| {
            matches!(s.status, SessionStatus::Completed | SessionStatus::Failed).then(|| s.clone())
        })
        .await?;
        assert_eq!(completed.status, SessionStatus::Completed, "{:?}", completed.turns);
        let last_mid = call_count(&root_retry, "retry_mid");
        let last_prompt = call_prompt(&root_retry, "retry_mid", last_mid)?;
        assert!(last_prompt.contains("Fix your last output"), "{last_prompt}");
        assert!(last_prompt.contains("Middle Pricer"), "{last_prompt}");
        assert!(!last_prompt.contains("bad-on-try1"), "{last_prompt}");

        let (d_st, dash_val) = send(
            &d_retry,
            Method::GET,
            &format!("/api/sessions/{sid}/dashboard"),
            None,
        )
        .await?;
        assert_eq!(d_st, StatusCode::OK);
        let dash: SessionDashboardResponse = serde_json::from_value(dash_val)?;
        assert!(
            dash.available_unpinned_kpis.contains(&"price".to_owned()),
            "{dash:?}"
        );
        Ok::<(), Box<dyn std::error::Error>>(())
    }
    .await;
    d_retry.shutdown().await;
    retry_outcome
}
