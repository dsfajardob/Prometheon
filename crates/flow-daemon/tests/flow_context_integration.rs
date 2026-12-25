#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! Session data-field validation across single-node and multi-node steps, repair prompts,
//! extra-field preservation, `Text` node-kind overrides, immediate `Code` node field checks
//! (`CONTEXT-02C`), and checked round output files in `.prometheon/sessions/<id>/rounds/<round>/`
//! (`CONTEXT-02D`), with what a code step changed (`CHANGES-04F`).

mod support;

use std::{
    num::NonZeroU32,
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
    FlowConfigFile, FlowEngineBackend, GateKind, HarnessDetection, HarnessId, LoginState, Session,
    SessionCheckpoint, SessionDashboardResponse, SessionId, SessionStatus, TurnStatus,
    WorkspacePaths,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, WorkspaceLookup, round_outputs::load_checked_round_samples,
    start_daemon_with_detector,
};
use flow_engine::{
    TurnRoundFlowEngine,
    flow_context::{context_snapshot, parse_context_ref, resolve_context_ref},
};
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
             case \"$m\" in *ASSET_FILE_*) printf 'fake-png-bytes' > banner.png ;; esac\n\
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
        // The Turn view reads the answer as JSON, not as Rust's debug text (EPC-018 gate A3).
        assert!(recorded.contains(r#""currency":"EUR""#), "{recorded}");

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
        let items: Vec<AttentionItem> = serde_json::from_value(att_val["items"].clone())?;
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

fn yolo_all_gates() -> Value {
    json!({
        "auto_resolve_gates": [
            "approve_output",
            "select_items",
            "approve_card",
            "approve_fix",
            "confirm_delivery",
            "limit_decision",
            "pre_turn_wait_for_me",
            "node_human_review"
        ],
        "auto_answer_questions": true
    })
}

#[tokio::test]
async fn round_files_write_only_after_check_passes_skip_asset_nodes_and_never_recreate_on_get()
-> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let scripts: &[(&str, &[&str], &str)] = &[
        (
            "ROUND_DATA_MARKER",
            &[
                r#"{"price":"bad-1"}"#,
                r#"{"price":"bad-2"}"#,
                r#"{"price":88,"currency":"USD","note":"repaired"}"#,
            ],
            r#"{"price":88,"currency":"USD","note":"repaired"}"#,
        ),
        (
            "ROUND_VERDICT_MARKER",
            &[r#"{"verdict":"approved","findings":[]}"#],
            r#"{"verdict":"approved","findings":[]}"#,
        ),
        (
            "ROUND_TEXT_MARKER",
            &["Final markdown summary"],
            "Final markdown summary",
        ),
        (
            "ASSET_FILE_MARKER",
            &["Generated banner.png"],
            "Generated banner.png",
        ),
    ];
    let (d, project_id) = boot_daemon(&root, scripts).await?;
    let outcome = async {
        let data_agent = create_agent(
            &d,
            "Round Pricer",
            "ROUND_DATA_MARKER",
            price_data_contract(),
        )
        .await?;
        let verdict_agent = create_agent(
            &d,
            "Round Reviewer",
            "ROUND_VERDICT_MARKER",
            json!({"kind": "verdict"}),
        )
        .await?;
        let text_agent = create_agent(
            &d,
            "Round Writer",
            "ROUND_TEXT_MARKER",
            json!({"kind": "text", "expected_files": []}),
        )
        .await?;
        let asset_agent = create_agent(
            &d,
            "Round Artist",
            "ASSET_FILE_MARKER",
            json!({"kind": "asset", "accepted_mimes": []}),
        )
        .await?;

        let flow_cfg: FlowConfigFile = serde_json::from_value(json!({
            "schema_version": 1,
            "flow_id": "flw_round_files_check",
            "name": "Round Files Check",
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
                {"node_id": "n_data", "label": "Pricer", "agent_id": data_agent, "turn_id": "s_pipe", "position": {"x": 2, "y": 0}},
                {"node_id": "n_verdict", "label": "Reviewer", "agent_id": verdict_agent, "turn_id": "s_pipe", "position": {"x": 5, "y": 1}},
                {"node_id": "n_asset", "label": "Artist", "agent_id": asset_agent, "output_globs": ["banner.png"], "turn_id": "s_pipe", "position": {"x": 5, "y": 2}},
                {"node_id": "n_text", "label": "Writer", "agent_id": text_agent, "output_kind": "Text", "turn_id": "s_pipe", "position": {"x": 8, "y": 0}}
            ],
            "code_nodes": [
                {
                    "node_id": "c_asset",
                    "label": "Asset Script",
                    "language": "Shell",
                    "script": "cat >/dev/null\nprintf '{\"path\":\"banner.png\"}\\n'\n",
                    "output_kind": "Asset",
                    "writes_code": false,
                    "timeout_secs": 10,
                    "env_names": [],
                    "reviewed": true,
                    "turn_id": "s_pipe",
                    "position": {"x": 5, "y": 3}
                }
            ],
            "connections": [
                {"id": "e1", "from_node": "start", "from_port": "out", "to_node": "n_data", "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"},
                {"id": "e2", "from_node": "n_data", "from_port": "text", "to_node": "n_verdict", "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"},
                {"id": "e3", "from_node": "n_data", "from_port": "text", "to_node": "n_asset", "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"},
                {"id": "e4", "from_node": "n_data", "from_port": "text", "to_node": "c_asset", "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"},
                {"id": "e5", "from_node": "n_data", "from_port": "text", "to_node": "n_text", "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"}
            ]
        }))?;
        let graph = TurnRoundFlowEngine.compile_config_to_graph(&flow_cfg)?;
        let (st, body) = send(
            &d,
            Method::POST,
            "/api/flows",
            Some(serde_json::to_value(&graph)?),
        )
        .await?;
        assert_eq!(st, StatusCode::CREATED, "{body}");

        let (st, sess) = send(
            &d,
            Method::POST,
            "/api/sessions",
            Some(json!({
                "project_id": project_id,
                "flow_id": "flw_round_files_check",
                "title": "Round Files Session",
                "brief": "Check round outputs",
                "yolo_enabled": true,
                "turns": [],
                "delivery_policy": "Manual"
            })),
        )
        .await?;
        assert_eq!(st, StatusCode::CREATED, "{sess}");
        let sid = sess["id"].as_str().ok_or("no session id")?;
        let session_id = SessionId::new(sid);
        let paths = WorkspacePaths::of(&root.join("ws"));
        let r1 = NonZeroU32::MIN;
        let r1_dir = paths.session_round_dir(&session_id, r1).ok_or("r1_dir")?;

        // First attempt + first repair both fail `n_data`'s check -> step fails with NO round files!
        let failed_sess = wait_until(&d, &root, sid, |s, cps| {
            let turn = s.turns.first()?;
            (turn.status == TurnStatus::Failed
                && cps.iter().any(|c| c.state == CardExecutionState::Failed))
            .then(|| s.clone())
        })
        .await?;
        assert!(
            !r1_dir.exists(),
            "failed step check must not write any round files: {r1_dir:?}"
        );
        assert!(
            !root.join("data/sessions").exists(),
            "nothing may be written under FLOW_DATA_DIR"
        );

        // Retry succeeds on call 3 (`{"price":88,"currency":"USD","note":"repaired"}`).
        let turn_id = &failed_sess.turns.first().ok_or("missing turn")?.id;
        let (rt_st, rt_body) = send(
            &d,
            Method::POST,
            &format!("/api/sessions/{sid}/turns/{turn_id}/retry"),
            Some(json!({})),
        )
        .await?;
        assert!(rt_st.is_success(), "{rt_st}: {rt_body}");

        let (completed, cps) = wait_until(&d, &root, sid, |s, cps| {
            (s.status == SessionStatus::Completed).then(|| (s.clone(), cps.to_vec()))
        })
        .await?;
        assert_eq!(completed.status, SessionStatus::Completed);

        // Repaired Data node -> pretty JSON with extra fields; Verdict -> pretty JSON; Text -> .md; Asset -> NO file.
        let data_raw = std::fs::read_to_string(r1_dir.join("n_data.json"))?;
        assert!(data_raw.contains("\n  "), "expected pretty JSON: {data_raw}");
        assert_eq!(
            serde_json::from_str::<Value>(&data_raw)?,
            json!({"price": 88, "currency": "USD", "note": "repaired"})
        );
        let verdict_raw = std::fs::read_to_string(r1_dir.join("n_verdict.json"))?;
        assert!(
            verdict_raw.contains("\n  "),
            "expected pretty JSON: {verdict_raw}"
        );
        assert_eq!(
            serde_json::from_str::<Value>(&verdict_raw)?,
            json!({"verdict": "approved", "findings": []})
        );
        assert_eq!(
            std::fs::read_to_string(r1_dir.join("n_text.md"))?,
            "Final markdown summary"
        );
        for asset_id in ["n_asset", "c_asset"] {
            assert!(!r1_dir.join(format!("{asset_id}.json")).exists());
            assert!(!r1_dir.join(format!("{asset_id}.md")).exists());
        }

        // AC4: Delete the `rounds` folder and confirm GETting the session, turns/dashboard/events,
        // and runs never recreates it.
        let rounds_root = r1_dir.parent().ok_or("rounds parent")?.to_path_buf();
        std::fs::remove_dir_all(&rounds_root)?;
        assert!(!rounds_root.exists());

        for uri in [
            format!("/api/sessions/{sid}"),
            format!("/api/sessions/{sid}/turns/{turn_id}"),
            format!("/api/sessions/{sid}/dashboard"),
        ] {
            let (g_st, _) = send(&d, Method::GET, &uri, None).await?;
            assert_eq!(g_st, StatusCode::OK, "{uri}");
        }
        for run_id in cps.iter().filter_map(|c| c.run_id.as_ref()) {
            let (r_st, _) = send(&d, Method::GET, &format!("/api/runs/{run_id}"), None).await?;
            assert_eq!(r_st, StatusCode::OK);
        }
        assert!(
            !rounds_root.exists(),
            "GET routes must never write or recreate the rounds folder"
        );
        Ok::<(), Box<dyn std::error::Error>>(())
    }
    .await;
    d.shutdown().await;
    outcome
}

#[tokio::test]
async fn multi_round_card_session_keeps_round_1_writes_round_2_and_resolves_previous_snapshot()
-> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let scripts: &[(&str, &[&str], &str)] = &[
        (
            "MR_PLAN_MARKER",
            &[
                r#"[{"code":"K-1","title":"One","brief":"first"},{"code":"K-2","title":"Two","brief":"second"}]"#,
            ],
            r#"[{"code":"K-1","title":"One","brief":"first"},{"code":"K-2","title":"Two","brief":"second"}]"#,
        ),
        (
            "MR_BUILD_MARKER",
            &[
                r#"{"price":10,"card":"K-1"}"#,
                r#"{"price":25,"card":"K-2"}"#,
                r#"{"price":30,"card":"K-1"}"#,
                r#"{"price":45,"card":"K-2"}"#,
            ],
            r#"{"price":45,"card":"K-2"}"#,
        ),
        (
            "MR_REVIEW_MARKER",
            &[
                r#"{"verdict":"rejected","findings":["Reprice in round 2"]}"#,
                r#"{"verdict":"approved","findings":[]}"#,
            ],
            r#"{"verdict":"approved","findings":[]}"#,
        ),
    ];
    let (d, project_id) = boot_daemon(&root, scripts).await?;
    let outcome = async {
        let plan_agent = create_agent(
            &d,
            "Card Planner",
            "MR_PLAN_MARKER",
            json!({"kind": "cards", "placeholder_note": null}),
        )
        .await?;
        let build_agent = create_agent(
            &d,
            "Card Pricer",
            "MR_BUILD_MARKER",
            price_data_contract(),
        )
        .await?;
        let review_agent = create_agent(
            &d,
            "Whole Reviewer",
            "MR_REVIEW_MARKER",
            json!({"kind": "verdict"}),
        )
        .await?;

        let flow_cfg: FlowConfigFile = serde_json::from_value(json!({
            "schema_version": 1,
            "flow_id": "flw_multi_round_files",
            "name": "Multi Round Files",
            "description": "",
            "is_template": false,
            "engine_class": "TurnRoundFlowEngine",
            "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
            "end_node": {"node_id": "end", "label": "End", "position": {"x": 12, "y": 0}},
            "turns": [
                {"id": "s_plan", "order_index": 1, "title": "Plan", "description": "", "output_kind": "Cards"},
                {
                    "id": "s_build",
                    "order_index": 2,
                    "title": "Build",
                    "description": "",
                    "output_kind": "Data",
                    "step_mode": "per_card_loop",
                    "max_parallel_cards": 1,
                    "inputs": [{"mode": "none", "source": "n_plan"}]
                },
                {"id": "s_review", "order_index": 3, "title": "Review", "description": "", "output_kind": "Verdict"}
            ],
            "inputs": [],
            "loops": [],
            "agents": [
                {"node_id": "n_plan", "label": "Planner", "agent_id": plan_agent, "turn_id": "s_plan", "position": {"x": 2, "y": 0}},
                {"node_id": "n_build", "label": "Builder", "agent_id": build_agent, "turn_id": "s_build", "position": {"x": 5, "y": 0}},
                {"node_id": "n_review", "label": "Reviewer", "agent_id": review_agent, "turn_id": "s_review", "position": {"x": 8, "y": 0}}
            ],
            "connections": [
                {"id": "e1", "from_node": "start", "from_port": "out", "to_node": "n_plan", "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"},
                {"id": "e2", "from_node": "n_plan", "from_port": "text", "to_node": "n_build", "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"},
                {"id": "e3", "from_node": "n_build", "from_port": "text", "to_node": "n_review", "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"}
            ]
        }))?;
        let graph = TurnRoundFlowEngine.compile_config_to_graph(&flow_cfg)?;
        let (st, body) = send(
            &d,
            Method::POST,
            "/api/flows",
            Some(serde_json::to_value(&graph)?),
        )
        .await?;
        assert_eq!(st, StatusCode::CREATED, "{body}");

        let (st, sess) = send(
            &d,
            Method::POST,
            "/api/sessions",
            Some(json!({
                "project_id": project_id,
                "flow_id": "flw_multi_round_files",
                "title": "Multi Round Session",
                "brief": "Price two cards across two rounds",
                "yolo_enabled": true,
                "yolo": yolo_all_gates(),
                "turns": [],
                "max_rounds": 2,
                "delivery_policy": "Manual"
            })),
        )
        .await?;
        assert_eq!(st, StatusCode::CREATED, "{sess}");
        let sid = sess["id"].as_str().ok_or("no session id")?;

        let completed = wait_until(&d, &root, sid, |s, _| {
            matches!(s.status, SessionStatus::Completed | SessionStatus::Failed).then(|| s.clone())
        })
        .await?;
        assert_eq!(completed.status, SessionStatus::Completed, "{:?}", completed.turns);
        assert_eq!(completed.current_round, 2);

        let paths = WorkspacePaths::of(&root.join("ws"));
        let session_id = SessionId::new(sid);
        let r1 = NonZeroU32::MIN;
        let r2 = NonZeroU32::MIN.saturating_add(1);
        let r1_dir = paths.session_round_dir(&session_id, r1).ok_or("r1_dir")?;
        let r2_dir = paths.session_round_dir(&session_id, r2).ok_or("r2_dir")?;

        // Round 1 files stayed untouched as they were at the end of Round 1 (holding last card's value).
        let r1_build_disk: Value =
            serde_json::from_str(&std::fs::read_to_string(r1_dir.join("n_build.json"))?)?;
        assert_eq!(r1_build_disk, json!({"price": 25, "card": "K-2"}));
        let r1_plan_disk: Value =
            serde_json::from_str(&std::fs::read_to_string(r1_dir.join("n_plan.json"))?)?;
        assert_eq!(
            r1_plan_disk,
            json!([
                {"code": "K-1", "title": "One", "brief": "first"},
                {"code": "K-2", "title": "Two", "brief": "second"}
            ])
        );
        let r1_rev_disk: Value =
            serde_json::from_str(&std::fs::read_to_string(r1_dir.join("n_review.json"))?)?;
        assert_eq!(
            r1_rev_disk,
            json!({"verdict": "rejected", "findings": ["Reprice in round 2"]})
        );

        // Round 2 files written in rounds/2 (overwriting per card in round 2).
        let r2_build_disk: Value =
            serde_json::from_str(&std::fs::read_to_string(r2_dir.join("n_build.json"))?)?;
        assert_eq!(r2_build_disk, json!({"price": 45, "card": "K-2"}));
        let r2_rev_disk: Value =
            serde_json::from_str(&std::fs::read_to_string(r2_dir.join("n_review.json"))?)?;
        assert_eq!(r2_rev_disk, json!({"verdict": "approved", "findings": []}));

        // AC2: `context_snapshot` over the two rounds' samples resolves `previous.<node>.<field>`
        // in round 2 to the value in `rounds/1/<node>.json` and to `None` in round 1.
        let store = match d.state().workspaces.lookup(&root.join("ws")).await? {
            WorkspaceLookup::Open(s) => s,
            WorkspaceLookup::Unavailable(_)
            | WorkspaceLookup::Uninitialized(_)
            | WorkspaceLookup::Outdated(_) => return Err("workspace not open".into()),
        };
        let r1_samples = load_checked_round_samples(store.db(), &graph, &completed, r1).await?;
        let r2_samples = load_checked_round_samples(store.db(), &graph, &completed, r2).await?;

        let snap_r1 = context_snapshot(&completed.brief, r1, &r1_samples, &[]);
        let snap_r2 = context_snapshot(&completed.brief, r2, &r2_samples, &r1_samples);

        let prev_price = parse_context_ref("previous.n_build.price")
            .map_err(|e| format!("parse previous.n_build.price: {e:?}"))?;
        let cur_price =
            parse_context_ref("n_build.price").map_err(|e| format!("parse n_build.price: {e:?}"))?;
        let prev_card = parse_context_ref("previous.n_build.card")
            .map_err(|e| format!("parse previous.n_build.card: {e:?}"))?;
        let prev_verdict = parse_context_ref("previous.n_review.verdict")
            .map_err(|e| format!("parse previous.n_review.verdict: {e:?}"))?;
        let cur_verdict = parse_context_ref("n_review.verdict")
            .map_err(|e| format!("parse n_review.verdict: {e:?}"))?;

        assert_eq!(resolve_context_ref(&prev_price, &snap_r1), None);
        assert_eq!(
            resolve_context_ref(&cur_price, &snap_r1),
            Some(r1_build_disk["price"].clone())
        );
        assert_eq!(
            resolve_context_ref(&prev_price, &snap_r2),
            Some(r1_build_disk["price"].clone())
        );
        assert_eq!(
            resolve_context_ref(&prev_card, &snap_r2),
            Some(r1_build_disk["card"].clone())
        );
        assert_eq!(
            resolve_context_ref(&cur_price, &snap_r2),
            Some(r2_build_disk["price"].clone())
        );
        assert_eq!(resolve_context_ref(&prev_verdict, &snap_r2), Some(json!("fail")));
        assert_eq!(resolve_context_ref(&cur_verdict, &snap_r2), Some(json!("pass")));
        Ok::<(), Box<dyn std::error::Error>>(())
    }
    .await;
    d.shutdown().await;
    outcome
}

#[tokio::test]
async fn symlinked_rounds_dir_writes_nothing_succeeds_step_and_records_one_calm_turn_activity_line()
-> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let scripts: &[(&str, &[&str], &str)] = &[(
        "SYMLINK_QUOTE_MARKER",
        &[r#"{"price":15}"#],
        r#"{"price":15}"#,
    )];
    let (d, project_id) = boot_daemon(&root, scripts).await?;
    let outcome = async {
        let pricer_id = create_agent(
            &d,
            "Symlink Pricer",
            "SYMLINK_QUOTE_MARKER",
            price_data_contract(),
        )
        .await?;
        let flow_cfg: FlowConfigFile = serde_json::from_value(json!({
            "schema_version": 1,
            "flow_id": "flw_symlink_rounds",
            "name": "Symlink Rounds",
            "description": "",
            "is_template": false,
            "engine_class": "TurnRoundFlowEngine",
            "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
            "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
            "turns": [
                {
                    "id": "s_quote",
                    "order_index": 1,
                    "title": "Quote",
                    "description": "",
                    "output_kind": "Data",
                    "wait_for_me": true
                }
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
        let (st, _) = send(
            &d,
            Method::POST,
            "/api/flows",
            Some(serde_json::to_value(graph)?),
        )
        .await?;
        assert_eq!(st, StatusCode::CREATED);

        let (st, sess) = send(
            &d,
            Method::POST,
            "/api/sessions",
            Some(json!({
                "project_id": project_id,
                "flow_id": "flw_symlink_rounds",
                "title": "Symlink Session",
                "brief": "Guard symlinked rounds folder",
                "yolo_enabled": false,
                "turns": [],
                "delivery_policy": "Manual"
            })),
        )
        .await?;
        assert_eq!(st, StatusCode::CREATED, "{sess}");
        let sid = sess["id"].as_str().ok_or("no session id")?;
        let session_id = SessionId::new(sid);

        // Wait until `PreTurnWaitForMe` gate opens before Step 1 runs.
        let gate = {
            let mut found_gate = None;
            for _ in 0..300 {
                if let WorkspaceLookup::Open(store) =
                    d.state().workspaces.lookup(&root.join("ws")).await?
                {
                    let gates = store.db().list_gates(Some(&session_id)).await?;
                    if let Some((g, _)) = gates
                        .into_iter()
                        .find(|(g, open)| *open && g.kind == GateKind::PreTurnWaitForMe)
                    {
                        found_gate = Some(g);
                        break;
                    }
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            found_gate.ok_or("timed out waiting for PreTurnWaitForMe gate")?
        };

        // Plant `<ws>/.prometheon/sessions/<sid>/rounds` as a symlink leaving the workspace.
        let outside_dir = root.join("outside_escape");
        std::fs::create_dir_all(&outside_dir)?;
        let paths = WorkspacePaths::of(&root.join("ws"));
        let r1_dir = paths
            .session_round_dir(&session_id, NonZeroU32::MIN)
            .ok_or("r1_dir")?;
        let rounds_link = r1_dir.parent().ok_or("rounds_link")?;
        if let Some(session_folder) = rounds_link.parent() {
            std::fs::create_dir_all(session_folder)?;
        }
        std::os::unix::fs::symlink(&outside_dir, rounds_link)?;

        // Approve the gate so Step 1 executes.
        let (dec_st, dec_body) = send(
            &d,
            Method::POST,
            &format!("/api/sessions/{sid}/gates/{}/decide", gate.gate_id),
            Some(json!({
                "expected_version": gate.version,
                "decision": {"decision": "approve"}
            })),
        )
        .await?;
        assert!(dec_st.is_success(), "{dec_st}: {dec_body}");

        // Step 1 MUST still succeed even though `rounds` was refused!
        let completed = wait_until(&d, &root, sid, |s, _| {
            matches!(s.status, SessionStatus::Completed | SessionStatus::Failed).then(|| s.clone())
        })
        .await?;
        assert_eq!(completed.status, SessionStatus::Completed, "{:?}", completed.turns);
        let quote_turn = completed.turns.first().ok_or("missing Quote turn")?;
        assert_eq!(quote_turn.status, TurnStatus::Done);

        // Nothing written outside `<workspace>/.prometheon`, and exactly one calm activity line recorded.
        assert_eq!(
            std::fs::read_dir(&outside_dir)?.count(),
            0,
            "nothing may be written through a symlink leaving the workspace"
        );
        let round_notes: Vec<&str> = quote_turn
            .activity
            .iter()
            .map(|a| a.text.as_str())
            .filter(|t| t.contains("Round 1 output files were not written"))
            .collect();
        assert_eq!(round_notes.len(), 1, "{:?}", quote_turn.activity);
        assert!(
            round_notes[0].contains("symbolic link"),
            "{}",
            round_notes[0]
        );
        Ok::<(), Box<dyn std::error::Error>>(())
    }
    .await;
    d.shutdown().await;
    outcome
}

struct FakeHermes(PathBuf);

#[async_trait]
impl CliProviderDetector for FakeHermes {
    async fn detect(&self) -> Vec<HarnessDetection> {
        vec![HarnessDetection {
            harness_id: HarnessId::new("Hermes"),
            version: Some("1.0.0-fake".to_owned()),
            checked_versions: None,
            checked_version_notice: None,
            installed: true,
            login: LoginState::SignedIn,
            resolved_path: Some(self.0.clone()),
        }]
    }
}

fn git(dir: &Path, args: &[&str]) -> TestResult<String> {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=T", "-c", "user.email=t@x.invalid"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .stdin(std::process::Stdio::null())
        .output()?;
    if !out.status.success() {
        return Err(format!("git {args:?}: {out:?}").into());
    }
    Ok(String::from_utf8(out.stdout)?.trim().to_owned())
}

/// How the fake Hermes of a code step commits in its own folder.
const GIT: &str = "git -c user.name=T -c user.email=t@x.invalid";

/// CHANGES-04F: a code step that committed leaves `rounds/1/<last node>.json` with summary, files,
/// lines and commit of its newest change set, only relative paths of its folder, and the round's
/// flow context reads them by name. A code step that changed nothing fails its check (Git is
/// its evidence) and leaves no change set and no such file.
#[tokio::test]
async fn a_code_step_s_change_set_is_its_round_file_and_its_value_by_name() -> TestResult {
    let change =
        "mkdir -p src && printf 'fn parse() {}\\n' > src/parse.rs && printf 'more\\n' >> README.md";
    for (work, files) in [
        (change, Some(["README.md", "src/parse.rs"])),
        ("true", None),
    ] {
        let tmp = tempfile::TempDir::new()?;
        let root = std::fs::canonicalize(tmp.path())?;
        let ws = root.join("ws");
        std::fs::create_dir_all(&ws)?;
        std::fs::write(ws.join("README.md"), "hello\n")?;
        git(&ws, &["init", "-q", "-b", "main"])?;
        git(&ws, &["add", "README.md"])?;
        git(&ws, &["commit", "-q", "-m", "base"])?;
        let cli = root.join("hermes");
        let commit = format!("{GIT} add -A && {GIT} commit -qm 'Add the parser'");
        let body = format!("#!/bin/sh\n{work}\n{commit}\necho 'Parser added'\n");
        std::fs::write(&cli, body)?;
        std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755))?;
        let cfg = DaemonConfig {
            data_dir: root.join("data"),
            port: 0,
            git_config_global: support::test_git_config(),
            ..DaemonConfig::default()
        };
        let d =
            start_daemon_with_detector(support::accepted(cfg), Arc::new(FakeHermes(cli))).await?;
        let outcome = async {
            let req = json!({"name": "P", "description": "", "root_path": ws});
            let (_, project) = send(&d, Method::POST, "/api/projects", Some(req)).await?;
            let tools = json!({"read": true, "edit": true, "shell": true, "web": false, "library_item_ids": []});
            let agent = json!({"project_id": null, "name": "Builder", "role": "Worker", "avatar_cas_hash": null,
                "runtime": {"runtime_kind": "cli_harness", "provider": "Hermes", "model": "hermes-default", "effort": null, "system_prompt": "", "main_prompt": "BUILD", "tools": tools},
                "output_contract": {"kind": "code", "check_command": null}, "budgets": {"timeout_secs": 60, "max_turns": null, "max_consults": null}, "ui_meta": null, "loop_guard": null});
            let (_, agent) = send(&d, Method::POST, "/api/agents", Some(agent)).await?;
            let flow: FlowConfigFile = serde_json::from_value(json!({
                "schema_version": 1, "flow_id": "flw_build", "name": "build", "description": "", "is_template": false, "engine_class": "TurnRoundFlowEngine",
                "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
                "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
                "turns": [{"id": "build", "order_index": 1, "title": "build", "description": "", "output_kind": "Code"}],
                "agents": [{"node_id": "n_build", "label": "n_build", "agent_id": agent["id"], "turn_id": "build", "output_kind": "Code", "position": {"x": 1, "y": 0}}],
                "inputs": [], "loops": [],
                "connections": [{"id": "c1", "from_node": "start", "from_port": "out", "to_node": "n_build", "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"}],
            }))?;
            let graph = TurnRoundFlowEngine.compile_config_to_graph(&flow)?;
            send(&d, Method::POST, "/api/flows", Some(serde_json::to_value(&graph)?)).await?;
            let req = json!({"project_id": project["id"], "flow_id": "flw_build", "title": "b", "brief": "Goal", "yolo_enabled": true, "turns": [], "delivery_policy": "Manual"});
            let (st, sess) = send(&d, Method::POST, "/api/sessions", Some(req)).await?;
            assert_eq!(st, StatusCode::CREATED, "{sess}");
            let sid = sess["id"].as_str().ok_or("no session id")?;
            let s = wait_until(&d, &root, sid, |s, _| {
                matches!(s.status, SessionStatus::Completed | SessionStatus::Failed).then(|| s.clone())
            })
            .await?;
            let store = d.state().workspaces.open(&ws).await?;
            let rows = store.db().list_change_sets(&s.id).await?;
            let (paths, r1) = (WorkspacePaths::of(&ws), NonZeroU32::MIN);
            let node = flow_contracts::NodeId::from("n_build");
            let file = paths.session_round_output_file(&s.id, r1, &node, true).ok_or("path")?;
            let Some(files) = files else {
                assert_eq!(s.status, SessionStatus::Failed, "{:?}", s.turns);
                assert!((rows.is_empty(), file.exists()) == (true, false), "{rows:?}");
                return Ok(());
            };
            assert_eq!(s.status, SessionStatus::Completed, "{:?}", s.turns);
            let text_file = paths.session_round_output_file(&s.id, r1, &node, false).ok_or("path")?;
            assert_eq!(std::fs::read_to_string(text_file)?.trim(), "Parser added");
            let now = load_checked_round_samples(store.db(), &graph, &s, r1).await?;
            let snapshot = context_snapshot(&s.brief, r1, &now, &[]);
            let named = |name: &str| -> TestResult<Option<Value>> {
                Ok(resolve_context_ref(&parse_context_ref(name).map_err(|p| format!("{p:?}"))?, &snapshot))
            };
            assert_eq!(named("n_build.text")?, Some(json!("Parser added")));
            let newest = rows.last().ok_or("no change set")?;
            let written: Value = serde_json::from_str(&std::fs::read_to_string(&file)?)?;
            let lines = newest.summary.insertions + newest.summary.deletions;
            let value = json!({"kind": "changes", "summary": "Add the parser", "files": files,
                "lines": lines, "commit": newest.head_sha});
            assert_eq!((&written, lines), (&value, 2));
            assert!(!written.to_string().contains(root.to_string_lossy().as_ref()));
            for path in files {
                git(&ws, &["cat-file", "-e", &format!("{}:{path}", newest.head_sha)])?;
            }
            assert_eq!(named("n_build.files")?, Some(json!(files)));
            assert_eq!(named("n_build.commit")?, Some(json!(newest.head_sha)));
            Ok::<(), Box<dyn std::error::Error>>(())
        }
        .await;
        d.shutdown().await;
        outcome?;
    }
    Ok(())
}
