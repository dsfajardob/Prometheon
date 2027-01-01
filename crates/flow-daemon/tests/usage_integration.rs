//! USAGE-03: with 20,000 usage records in a workspace, `GET /api/usage` and
//! `GET /api/sessions/{id}/usage` answer exact SQL totals in under a second each; a count no
//! record reported reads "not reported" (null) and a reported 0 stays 0; demos are never counted;
//! an unknown `group_by` is refused with 400.

#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

mod support;

use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{SessionUsageReport, UsageResponse, UsageTotals};
use flow_daemon::{DaemonConfig, RunningDaemon};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const ROWS: u64 = 20_000;
const BUDGET: Duration = Duration::from_secs(1);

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
    let bytes = to_bytes(resp.into_body(), 64 << 20).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

async fn timed<T: serde::de::DeserializeOwned>(d: &RunningDaemon, uri: &str) -> TestResult<T> {
    let started = Instant::now();
    let (status, body) = send(d, Method::GET, uri, Value::Null).await?;
    let took = started.elapsed();
    assert_eq!(status, StatusCode::OK, "{uri}: {body}");
    assert!(took < BUDGET, "{uri} took {took:?}");
    Ok(serde_json::from_value(body)?)
}

/// Record `n` as the seeding SQL makes it.
struct Seeded {
    session: bool,
    /// An agent's test run: counted in all totals, in no session.
    trial: bool,
    agent: u64,
    claude: bool,
    card: Option<u64>,
    input: Option<u64>,
    output: Option<u64>,
    cached: Option<u64>,
    duration: u64,
    valid: Option<bool>,
    limit: bool,
    consult: bool,
}

fn seeded(n: u64) -> Option<Seeded> {
    // Every 101st record is a demo: never counted.
    (!n.is_multiple_of(101)).then(|| Seeded {
        session: !n.is_multiple_of(4) && !n.is_multiple_of(7),
        trial: n.is_multiple_of(7),
        agent: n % 5,
        claude: n % 2 == 1,
        card: (!n.is_multiple_of(10)).then_some(n % 25),
        input: (!n.is_multiple_of(9)).then_some(n),
        output: (!n.is_multiple_of(11)).then_some(2),
        // Only some claude records report a cached count, and it is 0.
        cached: (n % 26 == 13).then_some(0),
        duration: if n.is_multiple_of(17) { 0 } else { 500 },
        valid: match n % 3 {
            1 => Some(true),
            2 => Some(false),
            _ => None,
        },
        limit: n.is_multiple_of(19),
        consult: n.is_multiple_of(50),
    })
}

#[derive(Default)]
struct Expected {
    invocations: u32,
    input: Option<u64>,
    output: Option<u64>,
    cached: Option<u64>,
    input_missing: u32,
    output_missing: u32,
    cached_missing: u32,
    duration: u64,
    checked: u32,
    valid: u32,
    limits: u32,
}

fn add(sum: &mut Option<u64>, missing: &mut u32, value: Option<u64>) {
    match value {
        Some(v) => *sum = Some(sum.unwrap_or(0) + v),
        None => *missing += 1,
    }
}

impl Expected {
    fn of(rows: impl Iterator<Item = Seeded>) -> Self {
        let mut e = Self::default();
        for r in rows {
            e.invocations += 1;
            add(&mut e.input, &mut e.input_missing, r.input);
            add(&mut e.output, &mut e.output_missing, r.output);
            add(&mut e.cached, &mut e.cached_missing, r.cached);
            e.duration += r.duration;
            e.checked += u32::from(r.valid.is_some());
            e.valid += u32::from(r.valid == Some(true));
            e.limits += u32::from(r.limit);
        }
        e
    }

    fn check(&self, got: &UsageTotals, what: &str) {
        let tokens = &got.tokens;
        assert_eq!(got.invocations, self.invocations, "{what}: invocations");
        assert_eq!(tokens.input_tokens, self.input, "{what}: input");
        assert_eq!(tokens.output_tokens, self.output, "{what}: output");
        assert_eq!(tokens.cached_tokens, self.cached, "{what}: cached");
        let missing = (
            got.input_not_reported,
            got.output_not_reported,
            got.cached_not_reported,
        );
        let want = (self.input_missing, self.output_missing, self.cached_missing);
        assert_eq!(missing, want, "{what}: not reported");
        assert_eq!(got.duration_ms, self.duration, "{what}: duration");
        assert_eq!(got.tool_calls, Some(self.invocations), "{what}: tool calls");
        assert_eq!(got.checked_outputs, self.checked, "{what}: checked");
        assert_eq!(got.valid_outputs, self.valid, "{what}: valid");
        assert_eq!(got.limit_hits, self.limits, "{what}: limit hits");
    }
}

fn all() -> impl Iterator<Item = Seeded> {
    (1..=ROWS).filter_map(seeded)
}

#[tokio::test]
async fn twenty_thousand_usage_records_sum_exactly_in_under_a_second() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let config = DaemonConfig {
        data_dir: data.path().to_path_buf(),
        port: 0,
        ..DaemonConfig::default()
    };
    let d = support::start_daemon_without_clis(support::accepted(config)).await?;
    let project = json!({"name": "Shop", "description": "", "root_path": ws.path()});
    let (status, project) = send(&d, Method::POST, "/api/projects", project).await?;
    assert_eq!(status, StatusCode::CREATED, "{project}");
    let turn = json!({"title": "Plan", "round": 1, "requires": "A plan", "output_spec": {"requirement": "Optional", "expected_kind": null, "description": ""},
        "human_gate": false, "loop_label": null, "agent_names": []});
    let req = json!({"project_id": project["id"], "title": "Checkout", "brief": "Make paying quick", "yolo_enabled": false, "turns": [turn]});
    let (status, session) = send(&d, Method::POST, "/api/sessions", req).await?;
    assert_eq!(status, StatusCode::CREATED, "{session}");
    let sid = session["id"].as_str().ok_or("no session id")?.to_owned();

    let store = d.state().workspaces.open(ws.path()).await?;
    let sql = format!(
        "WITH RECURSIVE seq(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM seq WHERE n < {ROWS})
         INSERT INTO usage_records (invocation_id, run_id, node_id, agent_id, harness_id, flow_id,
            session_id, turn_id, card_id, round, iteration, parent_invocation_id, consult_target,
            input_tokens, output_tokens, cached_tokens, started_at_utc_ms, finished_at_utc_ms,
            tool_calls, valid_output, limit_hit, is_demo, source)
         SELECT 'inv_' || n, 'run_' || (n % 50), 'node_' || (n % 7), 'agt_' || (n % 5),
            CASE WHEN n % 2 = 1 THEN 'claude' ELSE 'codex' END,
            CASE WHEN n % 2 = 1 THEN 'flw_a' ELSE 'flw_b' END,
            CASE WHEN n % 7 = 0 THEN NULL WHEN n % 4 = 0 THEN 'ses_other' ELSE '{sid}' END,
            'trn_' || (n % 3), CASE WHEN n % 10 = 0 THEN NULL ELSE 'crd_' || (n % 25) END,
            1 + n % 2, 0,
            CASE WHEN n % 50 = 0 THEN 'inv_' || (n - 1) END,
            CASE WHEN n % 50 = 0 THEN 'node_x' END,
            CASE WHEN n % 9 = 0 THEN NULL ELSE n END,
            CASE WHEN n % 11 = 0 THEN NULL ELSE 2 END,
            CASE WHEN n % 26 = 13 THEN 0 END,
            1000 * n, CASE WHEN n % 17 = 0 THEN NULL ELSE 1000 * n + 500 END,
            1, CASE n % 3 WHEN 1 THEN 1 WHEN 2 THEN 0 END,
            n % 19 = 0, n % 101 = 0, CASE WHEN n % 7 = 0 THEN 'trial' ELSE 'run' END
         FROM seq"
    );
    sqlx::query(sqlx::AssertSqlSafe(sql))
        .execute(store.db().pool())
        .await?;

    // Every record of the known workspaces.
    let usage: UsageResponse = timed(&d, "/api/usage").await?;
    Expected::of(all()).check(&usage.totals, "all");
    assert!(usage.groups.is_empty() && usage.group_by.is_none());

    // By CLI: the codex records never reported a cached count, so theirs is null; the claude
    // records reported 0 for it, so theirs is 0.
    let by_cli: UsageResponse = timed(&d, "/api/usage?group_by=provider").await?;
    let cli = |name: &str| {
        by_cli
            .groups
            .iter()
            .find(|g| g.key.as_deref() == Some(name))
    };
    let (claude, codex) = (cli("claude").ok_or("claude")?, cli("codex").ok_or("codex")?);
    Expected::of(all().filter(|r| r.claude)).check(claude, "claude");
    Expected::of(all().filter(|r| !r.claude)).check(codex, "codex");
    assert_eq!(
        (claude.tokens.cached_tokens, codex.tokens.cached_tokens),
        (Some(0), None)
    );

    // Test runs count in the totals, apart by source.
    let by_source: UsageResponse = timed(&d, "/api/usage?group_by=source").await?;
    let source = |name: &str| {
        by_source
            .groups
            .iter()
            .find(|g| g.key.as_deref() == Some(name))
    };
    Expected::of(all().filter(|r| r.trial)).check(source("trial").ok_or("trial")?, "trial");
    Expected::of(all().filter(|r| !r.trial)).check(source("run").ok_or("run")?, "run");

    // One session, by agent, and one flow.
    let uri = format!("/api/usage?session_id={sid}&group_by=agent");
    let by_agent: UsageResponse = timed(&d, &uri).await?;
    Expected::of(all().filter(|r| r.session)).check(&by_agent.totals, "session");
    assert_eq!(by_agent.groups.len(), 5);
    for group in &by_agent.groups {
        let agent: u64 = group
            .key
            .as_deref()
            .and_then(|k| k.strip_prefix("agt_"))
            .ok_or("key")?
            .parse()?;
        let rows = all().filter(|r| r.session && r.agent == agent);
        Expected::of(rows).check(group, &format!("agent {agent}"));
    }
    let flow: UsageResponse = timed(&d, "/api/usage?flow_id=flw_b&group_by=card").await?;
    Expected::of(all().filter(|r| !r.claude)).check(&flow.totals, "flow b");
    let no_card = flow
        .groups
        .iter()
        .find(|g| g.key.is_none())
        .ok_or("no card group")?;
    Expected::of(all().filter(|r| !r.claude && r.card.is_none())).check(no_card, "no card");

    // A time window counts the records started in it.
    let window: UsageResponse =
        timed(&d, "/api/usage?since_utc_ms=100000&until_utc_ms=200000").await?;
    Expected::of((100..200).filter_map(seeded)).check(&window.totals, "window");

    // Past the limit, the other groups are one row; the totals are those of all groups.
    let top: UsageResponse = timed(&d, "/api/usage?group_by=card&limit=3").await?;
    Expected::of(all()).check(&top.totals, "limited");
    let rest = top.rest.as_ref().ok_or("no rest row")?;
    let listed: u32 = top.groups.iter().map(|g| g.invocations).sum();
    assert_eq!(
        (top.groups.len(), listed + rest.invocations),
        (3, top.totals.invocations)
    );
    let cards: UsageResponse = timed(&d, "/api/usage?group_by=card").await?;
    assert!(
        cards.rest.is_none() && cards.groups.len() == 26,
        "{}",
        cards.groups.len()
    );

    let (status, body) = send(&d, Method::GET, "/api/usage?group_by=model", Value::Null).await?;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    // The session's report.
    let report: SessionUsageReport = timed(&d, &format!("/api/sessions/{sid}/usage")).await?;
    Expected::of(all().filter(|r| r.session)).check(&report.totals, "report");
    let agents: Vec<&str> = report
        .incomplete_agents
        .iter()
        .map(flow_contracts::AgentId::as_str)
        .collect();
    assert_eq!(agents, ["agt_0", "agt_1", "agt_2", "agt_3", "agt_4"]);
    assert_eq!(
        (
            report.by_agent.len(),
            report.by_harness.len(),
            report.by_turn.len()
        ),
        (5, 2, 3)
    );
    let mut rounds: Vec<_> = report
        .by_round
        .iter()
        .filter_map(|r| r.key.clone())
        .collect();
    rounds.sort();
    assert_eq!(rounds, [format!("{sid}:1"), format!("{sid}:2")]);

    // The ten cards that used the most, most first, each exact.
    let mut cards: BTreeMap<u64, Vec<Seeded>> = BTreeMap::new();
    for r in all().filter(|r| r.session) {
        if let Some(card) = r.card {
            cards.entry(card).or_default().push(r);
        }
    }
    let mut ranked: Vec<(u64, u64)> = (cards.iter())
        .map(|(card, rows)| {
            let sum = rows
                .iter()
                .map(|r| r.input.unwrap_or(0) + r.output.unwrap_or(0))
                .sum();
            (*card, sum)
        })
        .collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let top: Vec<_> = report
        .top_cards
        .iter()
        .filter_map(|c| c.key.clone())
        .collect();
    let want: Vec<_> = ranked
        .iter()
        .take(10)
        .map(|(c, _)| format!("crd_{c}"))
        .collect();
    assert_eq!(top.len(), 10);
    let tokens =
        |c: &UsageTotals| c.tokens.input_tokens.unwrap_or(0) + c.tokens.output_tokens.unwrap_or(0);
    let top_sums: Vec<u64> = report.top_cards.iter().map(tokens).collect();
    let want_sums: Vec<u64> = ranked.iter().take(10).map(|(_, s)| *s).collect();
    assert_eq!(top_sums, want_sums, "top cards {top:?}, wanted {want:?}");

    // Every consult was asked by agt_4 (record n - 1) of agt_0 (record n).
    let consults = all().filter(|r| r.session && r.consult).count();
    let cells: Vec<_> = (report.consults.iter())
        .map(|c| {
            (
                c.asker_agent_id.as_str(),
                c.target_agent_id.as_str(),
                c.consults,
            )
        })
        .collect();
    assert_eq!(cells, [("agt_4", "agt_0", u32::try_from(consults)?)]);
    assert!(report.column_durations.is_empty() && report.gate_waits.is_empty());
    // A consult whose asker still runs (no record of its own yet) names it on its own record;
    // the records above, written before that column, are read through the asker's record.
    sqlx::query(
        "INSERT INTO usage_records (invocation_id, run_id, node_id, agent_id, session_id,
            parent_invocation_id, consult_target, asker_agent_id, started_at_utc_ms)
         VALUES ('inv_live', 'run_live', 'node_x', 'agt_0', ?1, 'inv_running', 'node_x', 'agt_3', 1)",
    )
    .bind(&sid)
    .execute(store.db().pool())
    .await?;
    let report: SessionUsageReport = timed(&d, &format!("/api/sessions/{sid}/usage")).await?;
    let cells: Vec<_> = (report.consults.iter())
        .map(|c| (c.asker_agent_id.as_str(), c.consults))
        .collect();
    assert_eq!(cells, [("agt_3", 1), ("agt_4", u32::try_from(consults)?)]);
    Ok(())
}

/// A store whose read fails is left out and counted; the other projects still answer.
#[tokio::test]
async fn a_store_that_cannot_be_read_is_counted_and_the_others_answer() -> TestResult {
    let (data, good, bad) = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let config = DaemonConfig {
        data_dir: data.path().to_path_buf(),
        port: 0,
        ..DaemonConfig::default()
    };
    let d = support::start_daemon_without_clis(support::accepted(config)).await?;
    for (name, root) in [("Good", good.path()), ("Bad", bad.path())] {
        let project = json!({"name": name, "description": "", "root_path": root});
        let (status, body) = send(&d, Method::POST, "/api/projects", project).await?;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let store = d.state().workspaces.open(good.path()).await?;
    sqlx::query(
        "INSERT INTO usage_records (invocation_id, run_id, node_id, agent_id, input_tokens,
            output_tokens, started_at_utc_ms) VALUES ('inv_1', 'run_1', 'n', 'agt_a', 70, 30, 1)",
    )
    .execute(store.db().pool())
    .await?;
    let broken = d.state().workspaces.open(bad.path()).await?;
    sqlx::query("DROP TABLE usage_records")
        .execute(broken.db().pool())
        .await?;
    for uri in ["/api/usage", "/api/usage?group_by=agent"] {
        let (status, body) = send(&d, Method::GET, uri, Value::Null).await?;
        assert_eq!(status, StatusCode::OK, "{uri}: {body}");
        let usage: UsageResponse = serde_json::from_value(body)?;
        assert_eq!(usage.stores_left_out, Some(1), "{uri}");
        assert_eq!(usage.totals.invocations, 1, "{uri}");
    }
    Ok(())
}

#[tokio::test]
async fn usage_filters_to_a_single_project_when_project_id_is_given() -> TestResult {
    let (data, ws_a, ws_b) = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let config = DaemonConfig {
        data_dir: data.path().to_path_buf(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d = support::start_daemon_without_clis(support::accepted(config)).await?;
    let mut pids = Vec::new();
    for (name, root) in [("Alpha", ws_a.path()), ("Beta", ws_b.path())] {
        let project = json!({"name": name, "description": "", "root_path": root});
        let (status, body) = send(&d, Method::POST, "/api/projects", project).await?;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        pids.push(body["id"].as_str().ok_or("no project id")?.to_owned());
    }
    let (pid_a, pid_b) = (pids[0].as_str(), pids[1].as_str());

    let store_a = d.state().workspaces.open(ws_a.path()).await?;
    sqlx::query(
        "INSERT INTO usage_records (invocation_id, run_id, node_id, agent_id, harness_id,
            input_tokens, output_tokens, started_at_utc_ms, finished_at_utc_ms,
            tool_calls, valid_output, limit_hit)
         VALUES ('inv_a1', 'run_a', 'n1', 'agt_alpha', 'ClaudeCode', 100, 40, 1000, 2200, 3, 1, 0),
                ('inv_a2', 'run_a', 'n2', 'agt_alpha', 'ClaudeCode', 50, 10, 3000, 3800, 2, 0, 1)",
    )
    .execute(store_a.db().pool())
    .await?;

    let store_b = d.state().workspaces.open(ws_b.path()).await?;
    sqlx::query(
        "INSERT INTO usage_records (invocation_id, run_id, node_id, agent_id, harness_id,
            input_tokens, output_tokens, started_at_utc_ms, finished_at_utc_ms,
            tool_calls, valid_output, limit_hit)
         VALUES ('inv_b1', 'run_b', 'n1', 'agt_beta', 'Codex', 900, 100, 5000, 10000, 7, 1, 0)",
    )
    .execute(store_b.db().pool())
    .await?;

    let all_usage: UsageResponse = timed(&d, "/api/usage").await?;
    assert_eq!(all_usage.totals.invocations, 3);
    assert_eq!(all_usage.totals.tokens.input_tokens, Some(1050));

    let alpha: UsageResponse = timed(&d, &format!("/api/usage?project_id={pid_a}")).await?;
    assert_eq!(alpha.totals.invocations, 2);
    assert_eq!(alpha.totals.tokens.input_tokens, Some(150));
    assert_eq!(alpha.totals.tokens.output_tokens, Some(50));
    assert_eq!(alpha.totals.duration_ms, 2000);
    assert_eq!(alpha.totals.tool_calls, Some(5));
    assert_eq!(alpha.totals.checked_outputs, 2);
    assert_eq!(alpha.totals.valid_outputs, 1);
    assert_eq!(alpha.totals.limit_hits, 1);

    let alpha_agents: UsageResponse =
        timed(&d, &format!("/api/usage?project_id={pid_a}&group_by=agent")).await?;
    let keys: Vec<_> = alpha_agents
        .groups
        .iter()
        .filter_map(|g| g.key.as_deref())
        .collect();
    assert_eq!(keys, ["agt_alpha"]);

    let beta_harnesses: UsageResponse = timed(
        &d,
        &format!("/api/usage?project_id={pid_b}&group_by=harness"),
    )
    .await?;
    let harnesses: Vec<_> = beta_harnesses
        .groups
        .iter()
        .filter_map(|g| g.key.as_deref())
        .collect();
    assert_eq!(harnesses, ["Codex"]);
    assert_eq!(beta_harnesses.totals.duration_ms, 5000);

    let missing: UsageResponse = timed(&d, "/api/usage?project_id=prj_unknown").await?;
    assert_eq!(missing.totals.invocations, 0);
    assert!(missing.groups.is_empty());
    Ok(())
}

/// The session's times: overlapping runs count once in the worked time and fully in the agent
/// time, each agent ranked by its own; demos and other sessions' runs are left out. The
/// dashboard reads the same figures across sessions, without a wall time. The runs of a
/// session inside count in its totals, not among its agents.
#[tokio::test]
async fn times_count_overlapping_runs_once_and_rank_the_agents() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let config = DaemonConfig {
        data_dir: data.path().to_path_buf(),
        port: 0,
        ..DaemonConfig::default()
    };
    let d = support::start_daemon_without_clis(support::accepted(config)).await?;
    let project = json!({"name": "Shop", "description": "", "root_path": ws.path()});
    let (status, project) = send(&d, Method::POST, "/api/projects", project).await?;
    assert_eq!(status, StatusCode::CREATED, "{project}");
    let turn = json!({"title": "Plan", "round": 1, "requires": "A plan", "output_spec": {"requirement": "Optional", "expected_kind": null, "description": ""},
        "human_gate": false, "loop_label": null, "agent_names": []});
    let req = json!({"project_id": project["id"], "title": "Checkout", "brief": "Make paying quick", "yolo_enabled": false, "turns": [turn]});
    let (status, session) = send(&d, Method::POST, "/api/sessions", req).await?;
    assert_eq!(status, StatusCode::CREATED, "{session}");
    let sid = session["id"].as_str().ok_or("no session id")?.to_owned();
    let req = json!({"project_id": project["id"], "title": "Art", "brief": "Draw", "yolo_enabled": false, "turns": []});
    let (status, child) = send(&d, Method::POST, "/api/sessions", req).await?;
    assert_eq!(status, StatusCode::CREATED, "{child}");
    let child = child["id"].as_str().ok_or("no session id")?.to_owned();

    // pm 0-10 min, dev 5-20 and 35-38, qa 30-40: worked 0-20 and 30-40; inside, art 60-70.
    const MIN: i64 = 60_000;
    let base = flow_contracts::now_utc_ms() - 120 * MIN;
    let store = d.state().workspaces.open(ws.path()).await?;
    for (id, agent, session, from, to, demo) in [
        ("inv_1", "agt_pm", sid.as_str(), 0, 10, 0),
        ("inv_2", "agt_dev", sid.as_str(), 5, 20, 0),
        ("inv_3", "agt_qa", sid.as_str(), 30, 40, 0),
        ("inv_4", "agt_dev", sid.as_str(), 35, 38, 0),
        ("inv_demo", "agt_qa", sid.as_str(), 50, 90, 1),
        ("inv_other", "agt_qa", "ses_other", 50, 60, 0),
        ("inv_inside", "agt_art", child.as_str(), 60, 70, 0),
    ] {
        sqlx::query(
            "INSERT INTO usage_records (invocation_id, run_id, node_id, agent_id, session_id,
                started_at_utc_ms, finished_at_utc_ms, is_demo)
             VALUES (?1, 'run_1', 'n', ?2, ?3, ?4, ?5, ?6)",
        )
        .bind(id)
        .bind(agent)
        .bind(session)
        .bind(base + from * MIN)
        .bind(base + to * MIN)
        .bind(demo)
        .execute(store.db().pool())
        .await?;
    }
    sqlx::query(
        "UPDATE sessions SET parent_session_id = ?1, top_session_id = ?1, depth = 1 WHERE id = ?2",
    )
    .bind(&sid)
    .bind(&child)
    .execute(store.db().pool())
    .await?;

    let report: SessionUsageReport = timed(&d, &format!("/api/sessions/{sid}/usage")).await?;
    let times = report.times.ok_or("no times")?;
    let min = |n: i64| u64::try_from(n * MIN).unwrap_or(0);
    assert_eq!(
        (times.worked_ms, times.agent_ms, times.runs, times.running),
        (min(40), min(48), 5, 0)
    );
    let ranked: Vec<_> = (times.agents.iter())
        .map(|a| (a.agent_id.as_str(), a.ms, a.runs))
        .collect();
    assert_eq!(
        ranked,
        [
            ("agt_dev", min(18), 2),
            ("agt_pm", min(10), 1),
            ("agt_qa", min(10), 1)
        ]
    );
    // Paused (as a session made here starts): its wall time stands at the last end, the run
    // inside at 70 min.
    assert_eq!((times.ticking, times.wall_ms), (false, Some(min(70))));

    // Times only for the Dashboard page's own read, not a filter's choices or a CSV.
    let plain: Value = timed(&d, "/api/dashboard?preset=last7_days").await?;
    assert!(plain.get("times").is_none(), "{plain}");
    let dashboard: Value = timed(&d, "/api/dashboard?preset=last7_days&with_times=true").await?;
    let across: flow_contracts::TimeFigures = serde_json::from_value(dashboard["times"].clone())?;
    // Across sessions: the other session's run (50-60) and the one inside (60-70) too, no wall
    // time and no steps.
    assert_eq!((across.worked_ms, across.agent_ms), (min(50), min(58)));
    assert_eq!((across.wall_ms, across.steps.len()), (None, 0));
    assert_eq!(
        across.agents.first().map(|a| (a.agent_id.as_str(), a.ms)),
        Some(("agt_qa", min(20)))
    );
    Ok(())
}
