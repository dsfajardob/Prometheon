#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! The Prompt Lab's routes over a fake `claude`, never a real CLI: a closed gate on every route,
//! secret refusals naming the field, a start only from the current preflight and within limits,
//! a full run replayed over the WebSocket, marks beside a separately requested judge, scores
//! served from stored records, stale records and marks dropped or refused, and Emergency Stop ending a lab
//! paused on a hold.

mod support;

use std::{
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, header},
};
use flow_contracts::{
    AgentId, CliProviderDetector, HarnessDetection, HarnessId, LabCellStatus, LabRunEvent,
    LabStopReason, LoginState, PluginId, RunStatus, WorkspacePaths, now_utc_ms,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, plugin_modules::prompt_lab::store::LabStore,
    start_daemon_with_detector,
};
use flow_engine::fallback::LimitWhy;
use serde_json::{Value, json};
use sqlx::{ConnectOptions, Connection, sqlite::SqliteConnectOptions};
use tempfile::TempDir;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

struct Fake(PathBuf);

#[async_trait]
impl CliProviderDetector for Fake {
    async fn detect(&self) -> Vec<HarnessDetection> {
        vec![HarnessDetection {
            harness_id: HarnessId::new("ClaudeCode"),
            installed: true,
            version: Some("2.1.0-fake".to_owned()),
            resolved_path: Some(self.0.clone()),
            login: LoginState::SignedIn,
            checked_versions: None,
            checked_version_notice: None,
        }]
    }
}

async fn call(d: &RunningDaemon, m: Method, uri: &str, body: Value) -> TestResult<(u16, Value)> {
    let req = Request::builder()
        .method(m)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .header(header::CONTENT_TYPE, "application/json");
    let resp = d
        .router()
        .oneshot(req.body(Body::from(body.to_string()))?)
        .await?;
    let status = resp.status().as_u16();
    let bytes = to_bytes(resp.into_body(), 4 << 20).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

/// Every event the experiment's socket sends, up to its close.
async fn progress(d: &RunningDaemon, path: &str) -> TestResult<Vec<LabRunEvent>> {
    let host = d.addr().to_string();
    let mut s = TcpStream::connect(d.addr()).await?;
    let req = format!(
        "GET {path} HTTP/1.1\r\nHost: {host}\r\nOrigin: http://{host}\r\nUpgrade: websocket\r\n\
         Connection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
         Sec-WebSocket-Version: 13\r\n\r\n"
    );
    s.write_all(req.as_bytes()).await?;
    let (mut head, mut byte) = (Vec::new(), [0_u8; 1]);
    while !head.ends_with(b"\r\n\r\n") {
        s.read_exact(&mut byte).await?;
        head.push(byte[0]);
    }
    assert!(
        head.starts_with(b"HTTP/1.1 101"),
        "{}",
        String::from_utf8_lossy(&head)
    );
    let mut events = Vec::new();
    loop {
        let mut h = [0_u8; 2];
        tokio::time::timeout(Duration::from_secs(60), s.read_exact(&mut h)).await??;
        let len = match h[1] & 0x7f {
            126 => usize::from(s.read_u16().await?),
            127 => usize::try_from(s.read_u64().await?)?,
            n => usize::from(n),
        };
        let mut payload = vec![0_u8; len];
        s.read_exact(&mut payload).await?;
        match h[0] & 0x0f {
            0x1 => events.push(serde_json::from_slice(&payload)?),
            0x8 => return Ok(events),
            _ => {}
        }
    }
}

fn git(dir: &Path, args: &[&str]) -> TestResult {
    let sandbox = support::test_git_config().ok_or("git config")?;
    let mut cmd = std::process::Command::new("git");
    cmd.env("GIT_CONFIG_GLOBAL", sandbox)
        .env("GIT_CONFIG_NOSYSTEM", "1");
    cmd.arg("-C").arg(dir).args(args).output()?;
    Ok(())
}

fn refusal(b: &Value) -> (&str, &str) {
    let code = b["plugin_refusal"]["code"].as_str().unwrap_or_default();
    (code, b["fields"][0]["code"].as_str().unwrap_or(code))
}

/// A daemon with a fake `claude` that logs each start to `cli.log` (sleeping on `NAP` and `SLOW`,
/// waiting for a `go` file on `WAIT`), the prompt-lab plugin installed (off), a Git project it
/// knows and a saved agent: `(daemon, workspace, project id, agent id)`.
async fn boot(tmp: &Path) -> TestResult<(RunningDaemon, PathBuf, String, Value)> {
    let bin = tmp.join("claude");
    let fx = std::fs::canonicalize(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/fake-cli-provider.mjs"),
    )?;
    let script = format!(
        "#!/bin/sh\necho start >> '{log}'\nin=$(cat)\ncase \"$in\" in *NAP*) sleep 1;; *SLOW*) sleep 30;; \
         *WAIT*) until [ -e '{go}' ]; do sleep 0.1; done;; esac\n\
         printf '%s' \"$in\" | node '{fx}' --provider claude \"$@\"\n",
        log = tmp.join("cli.log").display(),
        go = tmp.join("go").display(),
        fx = fx.display()
    );
    std::fs::write(&bin, script)?;
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755))?;
    let config = DaemonConfig {
        data_dir: tmp.join("data"),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d = start_daemon_with_detector(support::accepted(config), Arc::new(Fake(bin))).await?;
    let pkg = tmp.join("pkg");
    std::fs::create_dir_all(&pkg)?;
    let manifest = json!({"schema_version": 2, "plugin_id": "prompt-lab", "name": "Lab", "version": "1.0.0",
        "description": "Lab", "capabilities": [], "env_names": [], "settings_schema": [], "host_module": "prompt_lab"});
    std::fs::write(pkg.join("prometheon-plugin.json"), manifest.to_string())?;
    let source = json!({"kind": "local_folder", "path": pkg});
    let (_, shown) = call(&d, Method::POST, "/api/plugins/preview", source.clone()).await?;
    let install = json!({"source": source, "approved_review_hash": shown["review_hash"], "expected_pin": shown["pin"],
        "confirmed_notice_hash": shown["notice"]["notice_hash"]});
    assert_eq!(
        call(&d, Method::POST, "/api/plugins/install", install)
            .await?
            .0,
        201
    );
    let ws = tmp.join("ws");
    std::fs::create_dir_all(&ws)?;
    std::fs::write(ws.join("README.md"), "# mine\n")?;
    git(&ws, &["init", "-q"])?;
    git(&ws, &["add", "."])?;
    git(
        &ws,
        &[
            "-c",
            "user.name=u",
            "-c",
            "user.email=u@x",
            "commit",
            "-qm",
            "i",
        ],
    )?;
    let ws = std::fs::canonicalize(ws)?;
    let project = json!({"name": "p", "description": "", "root_path": ws});
    let (_, p) = call(&d, Method::POST, "/api/projects", project).await?;
    let tools =
        json!({"read": true, "edit": true, "shell": true, "web": false, "library_item_ids": []});
    let agent = json!({"name": "Fixer", "role": "Engineer", "output_contract": {"kind": "any"},
        "runtime": {"runtime_kind": "cli_harness", "provider": "ClaudeCode", "model": "claude-sonnet-4-6",
            "system_prompt": "Be careful.", "main_prompt": "Fix it.", "tools": tools},
        "budgets": {"timeout_secs": 60}});
    let agent = call(&d, Method::POST, "/api/agents", agent).await?.1["id"].clone();
    let pid = p["id"].as_str().unwrap_or_default().to_owned();
    Ok((d, ws, pid, agent))
}

/// Turns the plugin on or off in the project at `ws`.
async fn set_on(d: &RunningDaemon, ws: &Path, enabled: bool) -> TestResult {
    let body = json!({"scope": {"kind": "project", "workspace": ws}, "enabled": enabled});
    let (s, b) = call(d, Method::PUT, "/api/plugins/prompt-lab/enablement", body).await?;
    assert_eq!(s, 204, "{b}");
    Ok(())
}

#[tokio::test]
async fn experiments_start_only_from_the_confirmed_preflight_behind_the_plugin_gate() -> TestResult
{
    let tmp = TempDir::new()?;
    let (d, ws, pid, agent) = boot(tmp.path()).await?;
    let at = |path: &str| format!("/api/modules/prompt_lab{path}?project_id={pid}");
    let req = async |m: Method, path: &str, body: Value| call(&d, m, &at(path), body).await;
    let exp = |id: &str, case: &str, max_runs: u32| {
        json!({"experiment_id": id, "name": "N", "target": {"kind": "agent_main_prompt", "agent_id": agent},
            "variants": [], "cases": [{"case_id": "c0", "label": "L", "input": {"kind": "written", "text": case}}],
            "scoring": {"kind": "checks_only"}, "limits": {"max_runs": max_runs}, "created_at_utc_ms": 1})
    };
    let variant = |text: &str| json!({"variant_id": "v1", "label": "B", "text": text});
    let hash = |b: &Value| json!({"confirmed_preflight_hash": b["preflight_hash"]});
    let judge = json!({"judge_agent_id": agent});
    let mark = json!({"cell": {"experiment_id": "lab_1", "case_id": "c0", "arm": {"kind": "baseline"}},
        "mark": "good", "marked_at_utc_ms": 1});
    let starts = || std::fs::read_to_string(tmp.path().join("cli.log")).map(|l| l.lines().count());
    let finished = |e: Option<&LabRunEvent>| match e {
        Some(LabRunEvent::Finished {
            status, stopped, ..
        }) => Some((*status, stopped.clone())),
        Some(
            LabRunEvent::CellChanged { .. }
            | LabRunEvent::VerdictRecorded { .. }
            | LabRunEvent::Paused { .. },
        )
        | None => None,
    };

    // Closed gate: every route answers 404 plugin_not_enabled while the plugin is off here.
    let routes = [
        (Method::GET, "/experiments", Value::Null),
        (Method::POST, "/experiments", exp("lab_1", "NAP fix", 10)),
        (Method::GET, "/experiments/lab_1", Value::Null),
        (Method::POST, "/experiments/lab_1/cases", Value::Null),
        (
            Method::POST,
            "/experiments/lab_1/variants",
            variant("Fix it fast."),
        ),
        (Method::POST, "/experiments/lab_1/preflight", Value::Null),
        (
            Method::POST,
            "/experiments/lab_1/start",
            hash(&json!({"preflight_hash": "x"})),
        ),
        (Method::POST, "/experiments/lab_1/cancel", Value::Null),
        (Method::GET, "/experiments/lab_1/ws", Value::Null),
        (Method::PUT, "/experiments/lab_1/marks", mark.clone()),
        (Method::POST, "/experiments/lab_1/judge", judge.clone()),
        (Method::PUT, "/experiments/lab_1/rubric", Value::Null),
        (Method::GET, "/experiments/lab_1/scores", Value::Null),
    ];
    for (m, path, body) in routes {
        let (s, b) = req(m, path, body).await?;
        assert_eq!((s, refusal(&b).0), (404, "plugin_not_enabled"), "{path}");
    }
    set_on(&d, &ws, true).await?;

    // Written texts pass the secret scan, ids are safe, a judge is never part of a create, and a
    // start needs the current preflight's hash and room within the limits.
    let key = "sk-ant-api03-abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGH";
    let mut judged = exp("lab_x", "One", 10);
    judged["scoring"] = json!({"kind": "blind_judge", "judge_agent_id": agent});
    let mut nul_case = exp("lab_x", "One", 10);
    nul_case["cases"][0]["case_id"] = json!("c\u{0}0");
    let refused = [
        (
            "",
            exp("lab_x", key, 10),
            "cases[0].input.text",
            "forbidden_secret",
        ),
        ("", judged, "scoring", "judge_by_request"),
        ("", exp("lab x", "One", 10), "experiment_id", "unsafe_id"),
        ("", nul_case, "cases[0].case_id", "unsafe_id"),
        ("/lab_1/variants", variant(key), "text", "forbidden_secret"),
        (
            "/lab_1/variants",
            json!({"variant_id": "v/1", "label": "B", "text": "T"}),
            "variant_id",
            "unsafe_id",
        ),
    ];
    assert_eq!(
        req(Method::POST, "/experiments", exp("lab_1", "NAP fix", 10))
            .await?
            .0,
        201
    );
    for (path, body, field, code) in refused {
        let (s, b) = req(Method::POST, &format!("/experiments{path}"), body).await?;
        let got = (s, b["fields"][0]["field"].as_str(), refusal(&b).1);
        assert_eq!(got, (422, Some(field), code), "{field}");
    }
    let (_, before) = req(Method::POST, "/experiments/lab_1/preflight", Value::Null).await?;
    // Nothing run yet: a judge has nothing to compare and starts nothing.
    let (s, b) = req(Method::POST, "/experiments/lab_1/judge", judge.clone()).await?;
    assert_eq!((s, refusal(&b).1), (422, "nothing_to_judge"), "{b}");
    assert_eq!(
        req(
            Method::POST,
            "/experiments/lab_1/variants",
            variant("Fix it fast.")
        )
        .await?
        .0,
        200
    );
    let (s, b) = req(Method::POST, "/experiments/lab_1/start", hash(&before)).await?;
    assert_eq!((s, refusal(&b).1), (409, "preflight_changed"));
    req(Method::POST, "/experiments", exp("lab_big", "One", 1)).await?;
    req(
        Method::POST,
        "/experiments/lab_big/variants",
        variant("Two"),
    )
    .await?;
    let (_, big) = req(Method::POST, "/experiments/lab_big/preflight", Value::Null).await?;
    let (s, b) = req(Method::POST, "/experiments/lab_big/start", hash(&big)).await?;
    assert_eq!((s, refusal(&b).1), (422, "over_limit"));
    let (_, list) = req(Method::GET, "/experiments", Value::Null).await?;
    let ids: Vec<_> = (list.as_array().into_iter().flatten())
        .map(|e| (&e["experiment_id"], &e["variant_count"]))
        .collect();
    assert_eq!(
        ids,
        [(&json!("lab_1"), &json!(1)), (&json!("lab_big"), &json!(1))]
    );

    // A full fake run, replayed over the socket, and a mark.
    let (_, pf) = req(Method::POST, "/experiments/lab_1/preflight", Value::Null).await?;
    assert_eq!(
        (pf["runs"].as_array().map(Vec::len), &pf["judge_runs"]),
        (Some(2), &json!(0))
    );
    assert_eq!(
        req(Method::POST, "/experiments/lab_1/start", hash(&pf))
            .await?
            .0,
        202
    );
    let events = progress(&d, &at("/experiments/lab_1/ws")).await?;
    assert_eq!(
        finished(events.last()),
        Some((RunStatus::Succeeded, None)),
        "{events:?}"
    );
    assert_eq!(
        req(Method::PUT, "/experiments/lab_1/marks", mark.clone())
            .await?
            .0,
        200
    );
    let (_, ran) = req(Method::GET, "/experiments/lab_1", Value::Null).await?;
    let cell_runs = starts()?;

    // A judge asked for on its own states its run count first, refuses a stale hash, then runs
    // only its judge run: no cell runs again, and its verdict sits beside the mark.
    let (s, pf) = req(Method::POST, "/experiments/lab_1/judge", judge.clone()).await?;
    assert_eq!(
        (s, &pf["judge_runs"], &pf["runs"]),
        (200, &json!(1), &json!([])),
        "{pf}"
    );
    let stale = json!({"judge_agent_id": agent, "confirmed_preflight_hash": "x"});
    let (s, b) = req(Method::POST, "/experiments/lab_1/judge", stale).await?;
    assert_eq!((s, refusal(&b).1), (409, "preflight_changed"));
    // The rubric is part of what the judge is sent: setting one after the preflight makes that
    // preflight stale, then removing it makes it current again. A bad rubric is refused.
    let edited = json!({"judge_agent_id": agent, "confirmed_preflight_hash": pf["preflight_hash"]});
    let rubric = |w: f64, label: &str| json!({"criteria": [{"criterion_id": "clarity", "label": label, "weight": w}]});
    let (s, b) = req(Method::PUT, "/experiments/lab_1/rubric", rubric(0.0, "C")).await?;
    let got = (s, b["fields"][0]["field"].as_str(), refusal(&b).1);
    let bad = (
        422,
        Some("rubric.criteria[0].weight"),
        "non_positive_weight",
    );
    assert_eq!(got, bad, "{b}");
    let (s, _) = req(Method::PUT, "/experiments/lab_1/rubric", rubric(1.0, "C")).await?;
    assert_eq!(s, 200);
    let (s, b) = req(Method::POST, "/experiments/lab_1/judge", edited).await?;
    assert_eq!((s, refusal(&b).1), (409, "preflight_changed"), "{b}");
    let (s, _) = req(Method::PUT, "/experiments/lab_1/rubric", Value::Null).await?;
    assert_eq!(s, 200);
    let go = json!({"judge_agent_id": agent, "confirmed_preflight_hash": pf["preflight_hash"]});
    assert_eq!(
        req(Method::POST, "/experiments/lab_1/judge", go).await?.0,
        202
    );
    let events = progress(&d, &at("/experiments/lab_1/ws")).await?;
    assert_eq!(
        finished(events.last()),
        Some((RunStatus::Succeeded, None)),
        "{events:?}"
    );
    let (_, view) = req(Method::GET, "/experiments/lab_1", Value::Null).await?;
    let ok = serde_json::to_value(LabCellStatus::Succeeded)?;
    let cells = view["cells"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    assert!(
        cells.len() == 2 && cells.iter().all(|c| c["status"] == ok),
        "{view}"
    );
    assert_eq!((&view["cells"], starts()?), (&ran["cells"], cell_runs + 1));
    assert_eq!(
        (&view["marks"], view["verdicts"].as_array().map(Vec::len)),
        (&json!([mark]), Some(1))
    );

    // Scores come from the stored records with no run, each kind its own column.
    let (s, scores) = req(Method::GET, "/experiments/lab_1/scores", Value::Null).await?;
    let row = |i: usize| {
        (
            &scores[i]["arm"]["kind"],
            &scores[i]["cases"],
            &scores[i]["marks_good"],
        )
    };
    assert_eq!(
        (s, row(0)),
        (200, (&json!("baseline"), &json!(1), &json!(1))),
        "{scores}"
    );
    assert_eq!(row(1), (&json!("variant"), &json!(1), &json!(0)));
    let few = json!([{"kind": "few_cases", "cases": 1, "needed": 5}]);
    assert_eq!((&scores[1]["cautions"], starts()?), (&few, cell_runs + 1));
    // A rubric with other criteria (here, from none) drops the verdicts scored under the old
    // ones; cells and marks stay.
    let rubric_at = "/experiments/lab_1/rubric";
    assert_eq!(req(Method::PUT, rubric_at, rubric(1.0, "C")).await?.0, 200);
    let (_, view) = req(Method::GET, "/experiments/lab_1", Value::Null).await?;
    let kept = (
        view["cells"].as_array().map(Vec::len),
        &view["marks"],
        &view["verdicts"],
    );
    assert_eq!(kept, (Some(2), &json!([mark]), &json!([])), "{view}");
    // The judge sees each criterion's label: a label change makes a confirmed preflight stale.
    let (_, pf) = req(Method::POST, "/experiments/lab_1/judge", judge.clone()).await?;
    let go = json!({"judge_agent_id": agent, "confirmed_preflight_hash": pf["preflight_hash"]});
    assert_eq!(
        req(Method::PUT, rubric_at, rubric(1.0, "Clear")).await?.0,
        200
    );
    let (s, b) = req(Method::POST, "/experiments/lab_1/judge", go.clone()).await?;
    assert_eq!((s, refusal(&b).1), (409, "preflight_changed"), "{b}");
    assert_eq!(req(Method::PUT, rubric_at, rubric(1.0, "C")).await?.0, 200);
    assert_eq!(
        req(Method::POST, "/experiments/lab_1/judge", go).await?.0,
        202
    );
    let events = progress(&d, &at("/experiments/lab_1/ws")).await?;
    assert_eq!(finished(events.last()), Some((RunStatus::Succeeded, None)));
    let (_, view) = req(Method::GET, "/experiments/lab_1", Value::Null).await?;
    assert_eq!(view["verdicts"].as_array().map(Vec::len), Some(1), "{view}");
    // A changed variant drops its cells and verdicts; a changed case drops everything of it.
    assert_eq!(
        req(
            Method::POST,
            "/experiments/lab_1/variants",
            variant("Other.")
        )
        .await?
        .0,
        200
    );
    let (_, view) = req(Method::GET, "/experiments/lab_1", Value::Null).await?;
    let kept = (
        view["cells"].as_array().map(Vec::len),
        &view["marks"],
        &view["verdicts"],
    );
    assert_eq!(kept, (Some(1), &json!([mark]), &json!([])), "{view}");
    // A mark on a dropped cell is refused, and a stale mark left in the file is not counted.
    let v1 = json!({"experiment_id": "lab_1", "case_id": "c0",
        "arm": {"kind": "variant", "variant_id": "v1"}});
    let stale_mark = json!({"cell": v1, "mark": "good", "marked_at_utc_ms": 1});
    let (s, b) = req(Method::PUT, "/experiments/lab_1/marks", stale_mark.clone()).await?;
    assert_eq!((s, refusal(&b).1), (422, "no_such_cell"), "{b}");
    let dir = WorkspacePaths::of(&ws).plugin_data_dir("prompt-lab");
    let db = dir.ok_or("plugin data dir")?.join("lab.db");
    let mut conn = SqliteConnectOptions::new().filename(db).connect().await?;
    sqlx::query("INSERT INTO marks (experiment_id, k, json) VALUES ('lab_1', 'stale', ?1)")
        .bind(stale_mark.to_string())
        .execute(&mut conn)
        .await?;
    conn.close().await?;
    let (_, scores) = req(Method::GET, "/experiments/lab_1/scores", Value::Null).await?;
    assert_eq!(scores[1]["marks_good"], json!(0), "{scores}");
    let case = json!({"case_id": "c0", "label": "L", "input": {"kind": "written", "text": "New."}});
    assert_eq!(
        req(Method::POST, "/experiments/lab_1/cases", case).await?.0,
        200
    );
    let (_, view) = req(Method::GET, "/experiments/lab_1", Value::Null).await?;
    let none = (&view["cells"], &view["marks"], &view["verdicts"]);
    assert_eq!(none, (&json!([]), &json!([]), &json!([])), "{view}");

    // Emergency Stop ends a lab paused on a hold, where no run is live to cut; while it waits,
    // its cases, variants and judge cannot change.
    let store = d.state().workspaces.open(&ws).await?;
    let agent_id = AgentId::new(agent.as_str().unwrap_or_default());
    let holds = &d.state().limit_holds;
    let claude = HarnessId::new("ClaudeCode");
    holds
        .record_hit(
            &store,
            &agent_id,
            &claude,
            LimitWhy::Outage,
            now_utc_ms(),
            None,
        )
        .await;
    req(Method::POST, "/experiments", exp("lab_2", "One", 10)).await?;
    let (_, pf) = req(Method::POST, "/experiments/lab_2/preflight", Value::Null).await?;
    let trials = async || {
        store
            .db()
            .list_agent_trial_runs(&agent_id)
            .await
            .map(|t| t.len())
    };
    let before = trials().await?;
    assert_eq!(
        req(Method::POST, "/experiments/lab_2/start", hash(&pf))
            .await?
            .0,
        202
    );
    // Its one run ended on the held CLI, and nothing runs while it waits for the hold to clear.
    tokio::time::timeout(Duration::from_secs(30), async {
        while trials().await.unwrap_or(before) == before
            || !d
                .state()
                .run_manager
                .runs_outside_sessions()
                .await
                .is_empty()
        {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await?;
    tokio::time::sleep(Duration::from_millis(500)).await;
    for (path, body) in [
        ("/experiments/lab_2/variants", variant("V")),
        ("/experiments/lab_2/judge", judge.clone()),
    ] {
        assert_eq!(req(Method::POST, path, body).await?.0, 409, "{path}");
    }
    let stopped = Instant::now();
    call(&d, Method::POST, "/api/emergency-stop", Value::Null).await?;
    let events = progress(&d, &at("/experiments/lab_2/ws")).await?;
    assert!(stopped.elapsed() < Duration::from_secs(5));
    assert!(
        events
            .iter()
            .any(|e| matches!(e, LabRunEvent::Paused { .. })),
        "{events:?}"
    );
    let user = Some((RunStatus::Cancelled, Some(LabStopReason::UserStopped)));
    assert_eq!(finished(events.last()), user);
    d.shutdown().await;
    Ok(())
}

/// The stored cells of `exp`, by case, once every one of `n` has ended (within 30 s).
async fn ended_cells(ws: &Path, exp: &str, n: usize) -> TestResult<Vec<(String, LabCellStatus)>> {
    let lab = LabStore::of(ws, &PluginId::new("prompt-lab")).ok_or("store")?;
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let cells: Vec<_> = (lab.cells(&exp.into()).await.unwrap_or_default().into_iter())
            .map(|c| (c.cell.case_id.to_string(), c.status))
            .collect();
        let open = |s: &LabCellStatus| matches!(s, LabCellStatus::Queued | LabCellStatus::Running);
        if cells.len() == n && !cells.iter().any(|(_, s)| open(s)) {
            return Ok(cells);
        }
        if Instant::now() > deadline {
            return Err(format!("{exp}: {cells:?}").into());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn lab(
    d: &RunningDaemon,
    pid: &str,
    m: Method,
    path: &str,
    body: Value,
) -> TestResult<(u16, Value)> {
    call(
        d,
        m,
        &format!("/api/modules/prompt_lab{path}?project_id={pid}"),
        body,
    )
    .await
}

fn lab_exp(agent: &Value, id: &str, cases: &[&str]) -> Value {
    let cases: Vec<Value> = (cases.iter().enumerate())
        .map(|(i, t)| json!({"case_id": format!("c{i}"), "label": "L", "input": {"kind": "written", "text": t}}))
        .collect();
    json!({"experiment_id": id, "name": "N", "target": {"kind": "agent_main_prompt", "agent_id": agent},
        "variants": [], "cases": cases, "scoring": {"kind": "checks_only"}, "limits": {"max_runs": 10},
        "created_at_utc_ms": 1})
}

/// Creates the experiment, then starts it from its current preflight.
async fn create_and_start(d: &RunningDaemon, pid: &str, exp: Value) -> TestResult {
    let id = exp["experiment_id"].as_str().unwrap_or_default().to_owned();
    assert_eq!(lab(d, pid, Method::POST, "/experiments", exp).await?.0, 201);
    let (_, pf) = lab(
        d,
        pid,
        Method::POST,
        &format!("/experiments/{id}/preflight"),
        Value::Null,
    )
    .await?;
    let go = json!({"confirmed_preflight_hash": pf["preflight_hash"]});
    let (s, b) = lab(
        d,
        pid,
        Method::POST,
        &format!("/experiments/{id}/start"),
        go,
    )
    .await?;
    assert_eq!(s, 202, "{b}");
    Ok(())
}

fn cli_starts(tmp: &Path) -> usize {
    std::fs::read_to_string(tmp.join("cli.log")).map_or(0, |l| l.lines().count())
}

async fn one_more_start(tmp: &Path, before: usize) -> TestResult {
    tokio::time::timeout(Duration::from_secs(30), async {
        while cli_starts(tmp) == before {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await?;
    Ok(())
}

const STOPPED: LabCellStatus = LabCellStatus::Skipped {
    reason: LabStopReason::UserStopped,
};

#[tokio::test]
async fn the_lab_never_writes_through_a_symlinked_folder() -> TestResult {
    let tmp = TempDir::new()?;
    let (d, ws, pid, agent) = boot(tmp.path()).await?;
    set_on(&d, &ws, true).await?;
    let elsewhere = tmp.path().join("elsewhere");
    std::fs::create_dir_all(&elsewhere)?;
    std::fs::create_dir_all(ws.join(".prometheon/plugins"))?;
    std::os::unix::fs::symlink(&elsewhere, ws.join(".prometheon/plugins/prompt-lab"))?;
    let (s, b) = lab(
        &d,
        &pid,
        Method::POST,
        "/experiments",
        lab_exp(&agent, "lab_1", &["One"]),
    )
    .await?;
    assert_eq!(
        (s, refusal(&b).0),
        (409, "symlinked_workspace_folder"),
        "{b}"
    );
    assert_eq!(std::fs::read_dir(&elsewhere)?.count(), 0);
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_running_lab_stops_when_the_plugin_is_turned_off_and_cancel_still_works() -> TestResult {
    let tmp = TempDir::new()?;
    let (d, ws, pid, agent) = boot(tmp.path()).await?;
    set_on(&d, &ws, true).await?;
    // Turned off while its first cell runs: that cell ends, no further CLI starts, and the rest
    // is skipped as stopped.
    let before = cli_starts(tmp.path());
    create_and_start(&d, &pid, lab_exp(&agent, "lab_off", &["WAIT", "Two"])).await?;
    one_more_start(tmp.path(), before).await?;
    set_on(&d, &ws, false).await?;
    std::fs::write(tmp.path().join("go"), "")?;
    let cells = ended_cells(&ws, "lab_off", 2).await?;
    assert_eq!(
        cells,
        [
            ("c0".to_owned(), LabCellStatus::Succeeded),
            ("c1".to_owned(), STOPPED)
        ]
    );
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(cli_starts(tmp.path()), before + 1);

    // Turned off while a cell runs: Cancel still ends it within 5 seconds.
    set_on(&d, &ws, true).await?;
    let before = cli_starts(tmp.path());
    create_and_start(&d, &pid, lab_exp(&agent, "lab_cancel", &["SLOW", "Two"])).await?;
    one_more_start(tmp.path(), before).await?;
    set_on(&d, &ws, false).await?;
    let stopped = Instant::now();
    let (s, b) = lab(
        &d,
        &pid,
        Method::POST,
        "/experiments/lab_cancel/cancel",
        Value::Null,
    )
    .await?;
    assert_eq!((s, &b["cancelled"]), (200, &json!(true)), "{b}");
    let cells = ended_cells(&ws, "lab_cancel", 2).await?;
    assert!(stopped.elapsed() < Duration::from_secs(5));
    assert_eq!(
        cells,
        [("c0".to_owned(), STOPPED), ("c1".to_owned(), STOPPED)]
    );
    assert_eq!(cli_starts(tmp.path()), before + 1);
    // With nothing running and the plugin off, Cancel is behind the gate like every route.
    let (s, b) = lab(
        &d,
        &pid,
        Method::POST,
        "/experiments/lab_cancel/cancel",
        Value::Null,
    )
    .await?;
    assert_eq!((s, refusal(&b).0), (404, "plugin_not_enabled"));
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn uninstalling_with_data_waits_for_a_running_lab_and_nothing_writes_after() -> TestResult {
    let tmp = TempDir::new()?;
    let (d, ws, pid, agent) = boot(tmp.path()).await?;
    set_on(&d, &ws, true).await?;
    let data = ws.join(".prometheon/plugins/prompt-lab");
    // The lab waits on a held CLI, where no run is live.
    let store = d.state().workspaces.open(&ws).await?;
    let agent_id = AgentId::new(agent.as_str().unwrap_or_default());
    let claude = HarnessId::new("ClaudeCode");
    (d.state().limit_holds)
        .record_hit(
            &store,
            &agent_id,
            &claude,
            LimitWhy::Outage,
            now_utc_ms(),
            None,
        )
        .await;
    create_and_start(&d, &pid, lab_exp(&agent, "lab_held", &["One"])).await?;
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            let ran = store.db().list_agent_trial_runs(&agent_id).await;
            if ran.is_ok_and(|t| !t.is_empty()) && !d.state().run_manager.has_active_runs().await {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await?;
    let uninstall = "/api/plugins/prompt-lab?delete_data=true";
    let (s, b) = call(&d, Method::DELETE, uninstall, Value::Null).await?;
    assert_eq!((s, refusal(&b).0), (409, "run_in_progress"), "{b}");
    assert!(data.join("lab.db").exists());
    let (s, _) = lab(
        &d,
        &pid,
        Method::POST,
        "/experiments/lab_held/cancel",
        Value::Null,
    )
    .await?;
    assert_eq!(s, 200);
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let (s, b) = call(&d, Method::DELETE, uninstall, Value::Null).await?;
        if s == 204 {
            break;
        }
        assert!(Instant::now() < deadline, "{s} {b}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    sqlx::query("UPDATE limit_events SET active = 0")
        .execute(store.db().pool())
        .await?;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(!data.exists(), "the lab's folder came back");
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn plugin_off_during_limit_hold_stops_the_lab_cleanly() -> TestResult {
    let tmp = TempDir::new()?;
    let (d, ws, pid, agent) = boot(tmp.path()).await?;
    set_on(&d, &ws, true).await?;
    let store = d.state().workspaces.open(&ws).await?;
    let agent_id = AgentId::new(agent.as_str().unwrap_or_default());
    let claude = HarnessId::new("ClaudeCode");
    (d.state().limit_holds)
        .record_hit(
            &store,
            &agent_id,
            &claude,
            LimitWhy::Outage,
            now_utc_ms(),
            None,
        )
        .await;
    let before = cli_starts(tmp.path());
    create_and_start(&d, &pid, lab_exp(&agent, "lab_hold_off", &["One", "Two"])).await?;
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            let ran = store.db().list_agent_trial_runs(&agent_id).await;
            if ran.is_ok_and(|t| !t.is_empty()) && !d.state().run_manager.has_active_runs().await {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await?;
    set_on(&d, &ws, false).await?;
    sqlx::query("UPDATE limit_events SET active = 0")
        .execute(store.db().pool())
        .await?;
    d.state().limit_holds.reload().await;
    let cells = ended_cells(&ws, "lab_hold_off", 2).await?;
    // c0 keeps its failed limit-held trial run; c1 is skipped as stopped and no CLI starts occur.
    assert_eq!(
        cells,
        [
            ("c0".to_owned(), LabCellStatus::Failed),
            ("c1".to_owned(), STOPPED),
        ]
    );
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(cli_starts(tmp.path()), before);
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn put_mark_refuses_while_running_and_on_unfinished_or_missing_cells() -> TestResult {
    let tmp = TempDir::new()?;
    let (d, ws, pid, agent) = boot(tmp.path()).await?;
    set_on(&d, &ws, true).await?;
    let before = cli_starts(tmp.path());
    create_and_start(&d, &pid, lab_exp(&agent, "lab_mark", &["WAIT"])).await?;
    one_more_start(tmp.path(), before).await?;
    let mark = json!({
        "cell": {"experiment_id": "lab_mark", "case_id": "c0", "arm": {"kind": "baseline"}},
        "mark": "good",
        "note": null,
        "marked_at_utc_ms": 1
    });
    let (s, _) = lab(
        &d,
        &pid,
        Method::PUT,
        "/experiments/lab_mark/marks",
        mark.clone(),
    )
    .await?;
    assert_eq!(s, 409, "put_mark must refuse while running");
    std::fs::write(tmp.path().join("go"), "")?;
    let _ = ended_cells(&ws, "lab_mark", 1).await?;

    // Missing cell -> 422 no_such_cell.
    let missing_mark = json!({
        "cell": {"experiment_id": "lab_mark", "case_id": "c_missing", "arm": {"kind": "baseline"}},
        "mark": "good",
        "note": null,
        "marked_at_utc_ms": 1
    });
    let (s, b) = lab(
        &d,
        &pid,
        Method::PUT,
        "/experiments/lab_mark/marks",
        missing_mark,
    )
    .await?;
    assert_eq!((s, refusal(&b).1), (422, "no_such_cell"), "{b}");

    // Unfinished (Running) cell stored in lab.db -> 422 no_such_cell.
    let store = LabStore::of(&ws, &PluginId::new("prompt-lab")).ok_or("store")?;
    let unfinished = flow_contracts::LabCell {
        cell: flow_contracts::LabRunRef {
            experiment_id: "lab_mark".into(),
            case_id: "c_open".into(),
            arm: flow_contracts::LabArm::Baseline,
        },
        status: LabCellStatus::Running,
        run_id: None,
        output: None,
        output_check: None,
        duration_ms: None,
        usage: None,
        estimated_cost_usd: None,
    };
    store.save_cell(&unfinished).await?;
    let open_mark = json!({
        "cell": {"experiment_id": "lab_mark", "case_id": "c_open", "arm": {"kind": "baseline"}},
        "mark": "bad",
        "note": null,
        "marked_at_utc_ms": 2
    });
    let (s, b) = lab(
        &d,
        &pid,
        Method::PUT,
        "/experiments/lab_mark/marks",
        open_mark,
    )
    .await?;
    assert_eq!((s, refusal(&b).1), (422, "no_such_cell"), "{b}");
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn label_only_renames_and_limit_updates_keep_stored_outputs_and_uninstall_is_distinct()
-> TestResult {
    let tmp = TempDir::new()?;
    let (d, ws, pid, agent) = boot(tmp.path()).await?;
    set_on(&d, &ws, true).await?;
    let mut exp = lab_exp(&agent, "lab_keep", &["One"]);
    exp["variants"] = json!([{"variant_id": "v1", "label": "Draft 1", "text": "Be brief."}]);
    create_and_start(&d, &pid, exp).await?;
    let _ = ended_cells(&ws, "lab_keep", 2).await?;
    let store = LabStore::of(&ws, &PluginId::new("prompt-lab")).ok_or("store")?;
    let mark = json!({
        "cell": {"experiment_id": "lab_keep", "case_id": "c0", "arm": {"kind": "baseline"}},
        "mark": "good",
        "note": null,
        "marked_at_utc_ms": 1
    });
    assert_eq!(
        lab(&d, &pid, Method::PUT, "/experiments/lab_keep/marks", mark)
            .await?
            .0,
        200
    );

    // Label-only rename on case keeps cells & marks.
    let (s, _) = lab(
        &d,
        &pid,
        Method::POST,
        "/experiments/lab_keep/cases",
        json!({"case_id": "c0", "label": "Renamed case", "input": {"kind": "written", "text": "One"}}),
    )
    .await?;
    assert_eq!(s, 200);
    assert_eq!(store.cells(&"lab_keep".into()).await?.len(), 2);
    assert_eq!(store.marks(&"lab_keep".into()).await?.len(), 1);

    // Label-only rename on variant keeps cells & marks.
    let (s, _) = lab(
        &d,
        &pid,
        Method::POST,
        "/experiments/lab_keep/variants",
        json!({"variant_id": "v1", "label": "Renamed variant", "text": "Be brief."}),
    )
    .await?;
    assert_eq!(s, 200);
    assert_eq!(store.cells(&"lab_keep".into()).await?.len(), 2);

    // PUT /limits updates limits while keeping stored outputs; rejects invalid limits.
    let (s, b) = lab(
        &d,
        &pid,
        Method::PUT,
        "/experiments/lab_keep/limits",
        json!({"max_runs": 25, "max_estimated_tokens": 9000}),
    )
    .await?;
    assert_eq!(s, 200, "{b}");
    assert_eq!(b["limits"]["max_runs"], 25);
    assert_eq!(b["limits"]["max_estimated_tokens"], 9000);
    assert_eq!(store.cells(&"lab_keep".into()).await?.len(), 2);
    assert_eq!(
        lab(
            &d,
            &pid,
            Method::PUT,
            "/experiments/lab_keep/limits",
            json!({"max_runs": 0})
        )
        .await?
        .0,
        422
    );
    assert_eq!(
        lab(
            &d,
            &pid,
            Method::PUT,
            "/experiments/lab_keep/limits",
            json!({"max_runs": 10, "max_estimated_cost_usd": -1.0})
        )
        .await?
        .0,
        422
    );

    // Changing variant text still drops that variant's stored cell.
    let (s, _) = lab(
        &d,
        &pid,
        Method::POST,
        "/experiments/lab_keep/variants",
        json!({"variant_id": "v1", "label": "Renamed variant", "text": "Changed text."}),
    )
    .await?;
    assert_eq!(s, 200);
    assert_eq!(store.cells(&"lab_keep".into()).await?.len(), 1);

    // While plugin is being uninstalled (`begin_removal`), writes refuse with plugin_uninstalling.
    let removal = d
        .state()
        .tool_service
        .plugin_inflight
        .begin_removal(&PluginId::new("prompt-lab"));
    assert!(removal.is_some());
    let (s, b) = lab(
        &d,
        &pid,
        Method::PUT,
        "/experiments/lab_keep/limits",
        json!({"max_runs": 30}),
    )
    .await?;
    assert_eq!((s, refusal(&b).0), (409, "plugin_uninstalling"), "{b}");
    drop(removal);
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn adopt_returns_null_before_when_history_write_fails_and_failed_global_save_writes_no_baseline()
-> TestResult {
    let tmp = TempDir::new()?;
    let (d, ws, pid, agent) = boot(tmp.path()).await?;
    set_on(&d, &ws, true).await?;
    let agent_id_str = agent.as_str().unwrap_or_default().to_owned();
    let history_dir = tmp
        .path()
        .join("data")
        .join("agents")
        .join(".history")
        .join(&agent_id_str);
    // Wipe history so the next update is `first_change`.
    if history_dir.exists() {
        std::fs::remove_dir_all(&history_dir)?;
    }

    // Make the existing global agent JSON claim schema_version 999 so PUT fails on save.
    let agent_file = tmp
        .path()
        .join("data")
        .join("agents")
        .join(format!("{agent_id_str}.json"));
    let original_file = std::fs::read_to_string(&agent_file)?;
    let mut newer: Value = serde_json::from_str(&original_file)?;
    newer["schema_version"] = json!(999);
    std::fs::write(&agent_file, serde_json::to_string_pretty(&newer)?)?;
    let (_, mut agent_json) = call(
        &d,
        Method::GET,
        &format!("/api/agents/{agent_id_str}"),
        Value::Null,
    )
    .await?;
    agent_json["name"] = json!("Updated name");
    let (s, _) = call(
        &d,
        Method::PUT,
        &format!("/api/agents/{agent_id_str}"),
        agent_json.clone(),
    )
    .await?;
    assert_eq!(s, 409);
    assert!(
        !history_dir.exists() || std::fs::read_dir(&history_dir)?.next().is_none(),
        "failed global agent save must not leave an Original baseline"
    );

    // Restore file so adopt can succeed, then make history_dir read-only so no new revision records.
    std::fs::write(&agent_file, original_file)?;
    let mut exp = lab_exp(&agent, "lab_adopt", &["One"]);
    exp["variants"] = json!([{"variant_id": "v1", "label": "V1", "text": "Adopted prompt."}]);
    assert_eq!(
        lab(&d, &pid, Method::POST, "/experiments", exp).await?.0,
        201
    );
    std::fs::create_dir_all(&history_dir)?;
    std::fs::set_permissions(&history_dir, std::fs::Permissions::from_mode(0o555))?;
    let req = Request::builder()
        .method(Method::POST)
        .uri(format!(
            "/api/modules/prompt_lab/experiments/lab_adopt/variants/v1/adopt?project_id={pid}"
        ))
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .header(header::IF_MATCH, "\"0\"")
        .body(Body::empty())?;
    let resp = d.router().oneshot(req).await?;
    let status = resp.status().as_u16();
    let bytes = to_bytes(resp.into_body(), 4 << 20).await?;
    let body: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    std::fs::set_permissions(&history_dir, std::fs::Permissions::from_mode(0o755))?;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["changed"], json!(true), "{body}");
    assert!(
        body["before"].is_null(),
        "expected before: null when no revision recorded: {body}"
    );
    d.shutdown().await;
    Ok(())
}
