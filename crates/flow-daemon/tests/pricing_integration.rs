//! PRICING-03: a run's cost is frozen when it is first recorded (a retry or a price edit
//! reprices nothing, and no second row appears); billed money and the plan's API-equivalent
//! stay apart; plan and model prices are written to the user's files with their other keys kept;
//! an artifact over the limit is refused; a session's own cost limit is set and checked.

#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

mod support;

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    session_runtime::{InvocationPlan, InvocationResult},
    *,
};
use flow_daemon::{DaemonConfig, RunningDaemon};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;
/// A usage record: id, input tokens, cost, billing class, price date.
type Row = (String, i64, Option<f64>, Option<String>, Option<String>);

async fn send(
    d: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Value,
) -> TestResult<(StatusCode, Value)> {
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .header(header::CONTENT_TYPE, "application/json")
        .body(if body.is_null() {
            Body::empty()
        } else {
            Body::from(serde_json::to_vec(&body)?)
        })?;
    let resp = d.router().oneshot(req).await?;
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 1 << 20).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

/// A daemon, one project folder and a session in it.
async fn fixture() -> TestResult<(TempDir, TempDir, RunningDaemon, String)> {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let config = DaemonConfig {
        data_dir: data.path().to_path_buf(),
        port: 0,
        ..DaemonConfig::default()
    };
    let d = support::start_daemon_without_clis(support::accepted(config)).await?;
    let project = json!({"name": "Shop", "description": "", "root_path": ws.path()});
    let (_, project) = send(&d, Method::POST, "/api/projects", project).await?;
    let turn = json!({"title": "Plan", "round": 1, "requires": "A plan", "output_spec": {"requirement": "Optional", "expected_kind": null, "description": ""},
        "human_gate": false, "loop_label": null, "agent_names": []});
    let req = json!({"project_id": project["id"], "title": "Checkout", "brief": "Pay", "yolo_enabled": false, "turns": [turn]});
    let (status, session) = send(&d, Method::POST, "/api/sessions", req).await?;
    assert_eq!(status, StatusCode::CREATED, "{session}");
    let sid = session["id"].as_str().ok_or("no session id")?.to_owned();
    Ok((data, ws, d, sid))
}

fn plan(id: &str, sid: &str, dir: &std::path::Path) -> TestResult<InvocationPlan> {
    let agent: AgentConfigFile = serde_json::from_value(json!({
        "schema_version": 1, "agent_id": "agt_dev", "name": "Dev", "role": "Dev", "category": "Cli",
        "harness_class": "ClaudeCodeHarness", "provider": "ClaudeCode", "model": "m1", "system_prompt": "",
        "main_prompt": "", "output_contract": { "kind": "any" }, "fallback_models": [], "capabilities": [], "fallback_when_judging": false, "budgets": { "timeout_secs": 60 },
        "tools": { "read": true, "edit": false, "shell": false, "web": false, "library_item_ids": [] },
    }))?;
    Ok(serde_json::from_value(json!({
        "invocation_id": id, "kind": "work", "run_id": "run_1", "node_id": "dev", "agent_id": "agt_dev",
        "iteration": 1, "session_id": sid, "budgets": agent.budgets, "agent_snapshot": agent,
        "invocation": { "system_prompt": "", "prompt": "Go", "conversation": ConversationMode::Fresh, "permissions": agent.tools,
            "working_dir": dir, "extra_dirs": [], "mcp_servers": [], "scratch_dir": dir },
        "prompt": ComposedPromptBundle::default(), "grants": ToolGrantSet::default(),
    }))?)
}

fn result(id: &str, input: u64, cost: RunCostSnapshot) -> TestResult<InvocationResult> {
    let mut r: InvocationResult = serde_json::from_value(json!({
        "invocation_id": id, "started_at_utc_ms": 1, "duration_ms": 5, "output_validation": [], "usage": [],
    }))?;
    r.reported = Some(ReportedUsage {
        tokens: ReportedTokens {
            input_tokens: Some(input),
            output_tokens: Some(10),
            cached_tokens: None,
        },
        ..ReportedUsage::default()
    });
    r.cost = Some(cost);
    Ok(r)
}

fn cost(usd: f64, billing: BillingClass) -> RunCostSnapshot {
    let price_date = PriceDate::parse("2026-12-01");
    RunCostSnapshot {
        cost_usd: Some(usd),
        source: CostSource::Catalog,
        price_date,
        billing_class: billing,
        partial: None,
    }
}

#[tokio::test]
async fn a_run_keeps_its_first_cost_and_billed_money_stays_apart_from_the_plan() -> TestResult {
    let (_data, ws, d, sid) = fixture().await?;
    let store = d.state().workspaces.open(ws.path()).await?;
    let db = store.db();
    db.record_invocation(
        &plan("inv_a", &sid, ws.path())?,
        &result("inv_a", 100, cost(0.5, BillingClass::Billed))?,
    )
    .await?;
    // A retry of the same invocation updates its counts and keeps its cost.
    db.record_invocation(
        &plan("inv_a", &sid, ws.path())?,
        &result("inv_a", 300, cost(9.0, BillingClass::Plan))?,
    )
    .await?;
    db.record_invocation(
        &plan("inv_b", &sid, ws.path())?,
        &result("inv_b", 50, cost(2.0, BillingClass::Plan))?,
    )
    .await?;
    db.record_invocation(
        &plan("inv_c", &sid, ws.path())?,
        &result("inv_c", 50, cost(1.0, BillingClass::Unknown))?,
    )
    .await?;
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT invocation_id, input_tokens, cost_usd, billing_class, price_date FROM usage_records
         ORDER BY invocation_id",
    )
    .fetch_all(db.pool())
    .await?;
    let first = rows.first().ok_or("no row")?;
    assert_eq!(rows.len(), 3);
    assert_eq!(
        (first.1, first.2, first.3.as_deref()),
        (300, Some(0.5), Some("billed"))
    );
    assert_eq!(first.4.as_deref(), Some("2026-12-01"));

    let (status, usage) = send(
        &d,
        Method::GET,
        &format!("/api/usage?session_id={sid}"),
        Value::Null,
    )
    .await?;
    assert_eq!(status, StatusCode::OK, "{usage}");
    let money: MoneyBreakdown = serde_json::from_value(usage["totals"]["money"].clone())?;
    assert_eq!(
        (
            money.billed_usd,
            money.plan_api_equivalent_usd,
            money.unpriced_runs
        ),
        (0.5, 3.0, 0)
    );
    assert_eq!(usage["totals"]["unknown_billing"], 1);
    Ok(())
}

#[tokio::test]
async fn prices_are_written_to_the_users_files_and_limits_are_checked() -> TestResult {
    let (data, ws, d, sid) = fixture().await?;
    let prices = json!([{"harness_id": "ClaudeCode", "plan_name": "Max", "monthly_usd": 100.0, "effective_from": "2026-11-01"}]);
    let (status, saved) = send(&d, Method::PUT, "/api/plans/prices", prices.clone()).await?;
    assert_eq!((status, &saved), (StatusCode::OK, &prices));
    let (_, read) = send(&d, Method::GET, "/api/plans/prices", Value::Null).await?;
    assert_eq!(read, prices);
    // November 2026 is over, but no plan run of it has a figure: no worth is made up. A
    // range past what a date can say is refused before any store is read.
    let worth = "/api/plans/worth?from_utc_ms=1793491200000&to_utc_ms=1796083200000";
    let (status, body) = send(&d, Method::GET, worth, Value::Null).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["rows"][0]["omitted"], "not_priced", "{body}");
    assert_eq!(body["workspaces_left_out"], 0, "{body}");
    for far in [i64::MAX / 2, i64::MAX] {
        let uri = format!("/api/plans/worth?from_utc_ms=1793491200000&to_utc_ms={far}");
        let (_, body) = send(&d, Method::GET, &uri, Value::Null).await?;
        assert_eq!(body["rows"][0]["omitted"], "not_whole_months", "{body}");
    }
    // Twice the same day, a CLI the app does not know, or a typo of zeros: refused.
    let mut unknown = prices[0].clone();
    unknown["harness_id"] = json!("NoSuchCli");
    let mut zeros = prices[0].clone();
    zeros["monthly_usd"] = json!(10_000_000.0);
    for bad in [
        json!([prices[0], prices[0]]),
        json!([unknown]),
        json!([zeros]),
    ] {
        assert_eq!(
            send(&d, Method::PUT, "/api/plans/prices", bad).await?.0,
            StatusCode::UNPROCESSABLE_ENTITY
        );
    }

    // A model price lands in the user's harness file; its other keys stay.
    let file = data.path().join("harnesses").join("ClaudeCode.json");
    std::fs::create_dir_all(file.parent().ok_or("no parent")?)?;
    std::fs::write(&file, r#"{"harness_id": "ClaudeCode", "x_note": "mine"}"#)?;
    let model = "claude-opus-5-5".to_owned();
    // Register a live CLI-discovered model with a cached rate so we also prove clearing
    // `cached_input` stays cleared in `/api/harnesses` and on disk.
    d.state()
        .harness_registry
        .set_discovered_models(std::collections::BTreeMap::from([(
            HarnessId::new("ClaudeCode"),
            DiscoveredModels {
                models: vec![HarnessModelDef {
                    id: model.clone(),
                    label: "Claude Opus 5.5".to_owned(),
                    efforts: vec![
                        EffortId::new("low"),
                        EffortId::new("medium"),
                        EffortId::new("high"),
                    ],
                    default_effort: None,
                    price_per_mtok: Some(ModelPrice {
                        input: 5.0,
                        output: 25.0,
                        cached_input: Some(0.5),
                        effective_date: PriceDate::parse("2026-12-25"),
                        source: Some(PriceSource::ProviderList),
                    }),
                    supports_vision: Some(true),
                    local: Some(false),
                    tokenizer: None,
                }],
                default_model: Some(model.clone()),
            },
        )]));
    let price = json!({"input": 3.0, "output": 15.0});
    let uri = format!("/api/harnesses/ClaudeCode/models/{model}/price");
    let (status, set) = send(&d, Method::PUT, &uri, price.clone()).await?;
    assert_eq!(status, StatusCode::OK, "{set}");
    assert_eq!(set["source"], "user");
    let written: Value = serde_json::from_str(&std::fs::read_to_string(&file)?)?;
    assert_eq!(written["x_note"], "mine");
    assert_eq!(written["models"][0]["price_per_mtok"]["input"], 3.0);
    // The CLI list serves the saved price at once, and a cleared cached rate stays cleared
    // (the shipped one does not show through).
    let (_, clis) = send(&d, Method::GET, "/api/harnesses", Value::Null).await?;
    let served = |clis: &Value| {
        (clis.as_array().into_iter().flatten())
            .find(|h| h["descriptor"]["harness_id"] == "ClaudeCode")
            .and_then(|h| h["descriptor"]["models"].as_array())
            .and_then(|ms| ms.iter().find(|m| m["id"] == json!(model)))
            .map(|m| m["price_per_mtok"].clone())
    };
    let now = served(&clis).ok_or("ClaudeCode model not served")?;
    assert_eq!(
        (now["input"].as_f64(), now["cached_input"].as_f64()),
        (Some(3.0), None),
        "{now}"
    );
    let reread = flow_daemon::definitions::harness_pricing(
        Some(data.path().to_path_buf()),
        HarnessId::new("ClaudeCode"),
        Some(model.clone()),
    )
    .await;
    assert_eq!(reread.price.and_then(|p| p.cached_input), None);
    let unknown = send(
        &d,
        Method::PUT,
        "/api/harnesses/ClaudeCode/models/nope/price",
        price,
    )
    .await?;
    assert_eq!(unknown.0, StatusCode::UNPROCESSABLE_ENTITY);

    // An artifact over the limit is refused; a raw log is a record and is kept.
    let limits = json!({"cost_limits": {"artifact_limit_bytes": 10}});
    assert_eq!(
        send(&d, Method::PATCH, "/api/settings", limits).await?.0,
        StatusCode::OK
    );
    let store = d.state().workspaces.open(ws.path()).await?;
    let assets = store.asset_store();
    let node = NodeId::new("dev");
    let big = assets
        .put_bytes(&[0; 11], "big.txt", AssetKind::Text, "text/plain", &node)
        .await;
    assert!(big.is_err_and(|e| e.to_string().contains("artifact limit")));
    assert!(
        assets
            .put_bytes(&[0; 11], "run.log", AssetKind::Log, "text/plain", &node)
            .await
            .is_ok()
    );

    // The session's own cost limit.
    let uri = format!("/api/sessions/{sid}/cost-limit");
    assert_eq!(
        send(&d, Method::PUT, &uri, json!({"max_billed_usd": 5.0}))
            .await?
            .0,
        StatusCode::OK
    );
    assert_eq!(
        send(&d, Method::PUT, &uri, json!({"max_billed_usd": 0.0}))
            .await?
            .0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    let own: f64 = sqlx::query_scalar("SELECT max_billed_usd FROM session_cost_limits")
        .fetch_one(store.db().pool())
        .await?;
    assert_eq!(own, 5.0);
    // Paused at its limit and still over it, it does not resume until the limit is raised.
    let db = store.db();
    db.record_invocation(
        &plan("inv_x", &sid, ws.path())?,
        &result("inv_x", 9, cost(6.0, BillingClass::Billed))?,
    )
    .await?;
    let session = db
        .get_session(&SessionId::new(sid.clone()), None)
        .await?
        .ok_or("no session")?;
    let paused = Session {
        status: SessionStatus::Paused,
        pause_reason: Some(PauseReason::Limit {
            kind: LimitKind::BilledCost,
        }),
        ..session.clone()
    };
    db.update_session(&paused, session.updated_at_utc_ms)
        .await?
        .ok_or("not written")?;
    let resume = format!("/api/sessions/{sid}/resume");
    let (status, body) = send(&d, Method::POST, &resume, Value::Null).await?;
    assert_eq!(
        (status, body["detail"].as_str()),
        (
            StatusCode::CONFLICT,
            Some("Raise this session's limit first.")
        )
    );
    assert_eq!(
        send(&d, Method::PUT, &uri, json!({"max_billed_usd": 10.0}))
            .await?
            .0,
        StatusCode::OK
    );
    assert_ne!(
        send(&d, Method::POST, &resume, Value::Null).await?.0,
        StatusCode::CONFLICT
    );
    Ok(())
}

#[tokio::test]
async fn shipped_prices_are_the_providers_and_a_local_model_is_marked()
-> Result<(), Box<dyn std::error::Error>> {
    use flow_contracts::{HarnessId, PriceSource};
    use flow_daemon::definitions::harness_pricing;

    // Live-discovered CLI harnesses ship no hardcoded models; Hermes remains unpriced.
    for (h, m) in [
        ("ClaudeCode", "claude-opus-5-5"),
        ("Codex", "gpt-6.3-astra"),
        ("Antigravity", "gemini-4-neon-high"),
        ("OpenCode", "opencode/big-pickle"),
        ("Hermes", "hermes-default"),
    ] {
        let info = harness_pricing(None, HarnessId::new(h), Some(m.to_owned())).await;
        assert_eq!(info.price, None, "{h}/{m}");
        assert!(!info.local, "{h}/{m}");
    }

    // User harness definitions carry provider-list prices and local-model markers.
    let data = TempDir::new()?;
    let harnesses_dir = data.path().join("harnesses");
    std::fs::create_dir_all(&harnesses_dir)?;
    std::fs::write(
        harnesses_dir.join("ClaudeCode.json"),
        r#"{
          "models": [
            {
              "id": "claude-opus-5-5",
              "label": "Claude Opus 5.5",
              "efforts": ["low", "medium", "high"],
              "price_per_mtok": { "input": 5, "output": 25, "cached_input": 0.5, "effective_date": "2026-12-25", "source": "provider_list" }
            }
          ]
        }"#,
    )?;
    std::fs::write(
        harnesses_dir.join("OpenCode.json"),
        r#"{
          "models": [
            {
              "id": "ollama/qwen3-coder",
              "label": "qwen3-coder",
              "efforts": [],
              "local": true
            }
          ]
        }"#,
    )?;

    let opus = harness_pricing(
        Some(data.path().to_path_buf()),
        HarnessId::new("ClaudeCode"),
        Some("claude-opus-5-5".to_owned()),
    )
    .await;
    let price = opus.price.ok_or("opus has a saved provider_list price")?;
    assert_eq!(
        (price.input, price.output, price.cached_input),
        (5.0, 25.0, Some(0.5))
    );
    assert_eq!(price.source, Some(PriceSource::ProviderList));
    assert!(!opus.local);

    let local = harness_pricing(
        Some(data.path().to_path_buf()),
        HarnessId::new("OpenCode"),
        Some("ollama/qwen3-coder".to_owned()),
    )
    .await;
    assert!(local.local);
    assert_eq!(local.price, None);
    Ok(())
}
