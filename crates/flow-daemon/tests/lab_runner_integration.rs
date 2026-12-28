#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! The Prompt Lab runner over a fake `claude`, never a real CLI: cells run one at a time in
//! scratch repositories, the user's repository and saved agent stay as they were, a limit hold
//! pauses the run until its CLI is clear, the blind judge's verdict sits beside the user's marks,
//! a cancel ends the running cell within 5 seconds, and nothing runs after the last cell. A review
//! run takes a place from the run pool as a lab run does.

mod support;

use std::{
    collections::BTreeMap,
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
    AgentProfile, CliProviderDetector, HarnessDetection, HarnessId, LabCellStatus, LabExperiment,
    LabLimitKind, LabMark, LabMarkKind, LabReviewId, LabRunEvent, LabRunRef, LabStopReason,
    LoginState, PluginId, RunStatus, now_utc_ms, session_runtime::LimitHoldReason,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, WorkspaceStore,
    plugin_context::PluginHold,
    plugin_modules::prompt_lab::{runner, store::LabStore},
    run_manager::{RunLaunch, StartRunError},
    start_daemon_with_detector,
};
use flow_engine::{LabPreflightInput, compute_lab_preflight, fallback::LimitWhy};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::sync::broadcast;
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
    let body = body.map_or_else(Body::empty, |v| Body::from(v.to_string()));
    let resp = d.router().oneshot(req.body(body)?).await?;
    let bytes = to_bytes(resp.into_body(), 1 << 22).await?;
    if bytes.is_empty() {
        return Ok(Value::Null);
    }
    Ok(serde_json::from_slice(&bytes)?)
}

fn git(dir: &Path, args: &[&str]) -> TestResult<String> {
    let mut cmd = std::process::Command::new("git");
    let sandbox = support::test_git_config().ok_or("git config")?;
    cmd.env("GIT_CONFIG_GLOBAL", sandbox)
        .env("GIT_CONFIG_NOSYSTEM", "1");
    let out = cmd.arg("-C").arg(dir).args(args).output()?;
    Ok(String::from_utf8(out.stdout)?)
}

/// The fake judge's whole reply, the one JSON object the judge prompt asks for; the fake sends it
/// as the text of a `result` event, as `claude --output-format stream-json` does.
const JUDGE_REPLY: &str = r#"{"outcome": "B", "scores": [{"output": "A", "criterion": "quality", "score": 2, "out_of": 5, "reason": "Vague."}, {"output": "B", "criterion": "quality", "score": 4, "out_of": 5, "reason": "Clear."}], "summary": "B is clearer."}"#;

/// A daemon with a fake `claude` that logs each start and end to `cli.log`, sleeps on `SLOW`
/// and answers a judge prompt with [`JUDGE_REPLY`]; a Git workspace it knows; and a saved agent.
async fn boot(tmp: &Path) -> TestResult<(RunningDaemon, PathBuf, AgentProfile)> {
    let fx =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/fake-cli-provider.mjs");
    let (bin, fx) = (tmp.join("claude"), std::fs::canonicalize(fx)?);
    let log = tmp.join("cli.log");
    let script = format!(
        "#!/bin/sh\necho start >> '{l}'\nin=$(cat)\ncase \"$in\" in *'Fix it fast.'*) echo variant >> '{l}';; esac\n\
         case \"$in\" in *CUT*) if [ ! -e '{t}/cut' ]; then touch '{t}/cut'; \
         until [ -e '{t}/go' ]; do sleep 0.1; done; \
         echo '{{\"type\":\"usage\",\"usage\":{{\"input_tokens\":120,\"output_tokens\":45}}}}'; \
         echo '{{\"type\":\"quota\",\"status\":\"exhausted\",\"provider\":\"claude\"}}'; \
         echo end >> '{l}'; exit 1; fi;; esac\n\
         case \"$in\" in *SLOW*) sleep 30;; *NAP*) sleep 1;; esac\n\
         case \"$in\" in *'## Output A'*) echo \"judge $*\" >> '{l}'; echo '{judge}';; \
         *) printf '%s' \"$in\" | node '{f}' --provider claude \"$@\";; esac\necho end >> '{l}'\n",
        l = log.display(),
        f = fx.display(),
        t = tmp.display(),
        judge = json!({"type": "result", "subtype": "success", "result": JUDGE_REPLY}),
    );
    std::fs::write(&bin, script)?;
    #[cfg(unix)]
    std::fs::set_permissions(&bin, std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
    let ws = tmp.join("ws");
    std::fs::create_dir_all(&ws)?;
    std::fs::write(ws.join("README.md"), "# mine\n")?;
    for args in [
        &["init", "-q"][..],
        &["add", "."],
        &[
            "-c",
            "user.name=u",
            "-c",
            "user.email=u@x",
            "commit",
            "-qm",
            "i",
        ],
    ] {
        git(&ws, args)?;
    }
    let ws = std::fs::canonicalize(ws)?;
    let config = DaemonConfig {
        data_dir: tmp.join("data"),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d = start_daemon_with_detector(support::accepted(config), Arc::new(Fake(bin))).await?;
    d.state().db.ensure_workspace_registered(&ws).await?;
    // The runner goes on only while the prompt-lab plugin is on for the project.
    let pkg = tmp.join("pkg");
    std::fs::create_dir_all(&pkg)?;
    let manifest = json!({"schema_version": 2, "plugin_id": "prompt-lab", "name": "Lab", "version": "1.0.0",
        "description": "Lab", "capabilities": [], "env_names": [], "settings_schema": [], "host_module": "prompt_lab"});
    std::fs::write(pkg.join("prometheon-plugin.json"), manifest.to_string())?;
    let source = json!({"kind": "local_folder", "path": pkg});
    let shown = api(
        &d,
        Method::POST,
        "/api/plugins/preview",
        Some(source.clone()),
    )
    .await?;
    let install = json!({"source": source, "approved_review_hash": shown["review_hash"], "expected_pin": shown["pin"],
        "confirmed_notice_hash": shown["notice"]["notice_hash"]});
    api(&d, Method::POST, "/api/plugins/install", Some(install)).await?;
    let on = json!({"scope": {"kind": "project", "workspace": ws}, "enabled": true});
    api(
        &d,
        Method::PUT,
        "/api/plugins/prompt-lab/enablement",
        Some(on),
    )
    .await?;
    let tools =
        json!({"read": true, "edit": true, "shell": true, "web": false, "library_item_ids": []});
    let agent = json!({"name": "Fixer", "role": "Engineer", "output_contract": {"kind": "any"},
        "runtime": {"runtime_kind": "cli_harness", "provider": "ClaudeCode", "model": "claude-sonnet-4-6",
            "system_prompt": "Be careful.", "main_prompt": "Fix it.", "tools": tools},
        "budgets": {"timeout_secs": 60}});
    let agent = serde_json::from_value(api(&d, Method::POST, "/api/agents", Some(agent)).await?)?;
    Ok((d, ws, agent))
}

/// The hold of the lab's plugin a runner keeps for its whole life.
fn hold(d: &RunningDaemon) -> TestResult<PluginHold> {
    let inflight = &d.state().tool_service.plugin_inflight;
    Ok(inflight
        .hold(&PluginId::new("prompt-lab"))
        .ok_or("no hold")?)
}

fn job(ws: &Path, exp: Value, target: &AgentProfile) -> TestResult<runner::LabJob> {
    let experiment: LabExperiment = serde_json::from_value(exp)?;
    let mut job = runner::LabJob {
        workspace_root: ws.to_path_buf(),
        plugin_id: PluginId::new("prompt-lab"),
        experiment,
        baseline_revision: 1,
        target_agent: target.clone(),
        node_override: None,
        judge_agent: Some(target.clone()),
        catalogs: BTreeMap::new(),
        plan_labels: BTreeMap::new(),
        past_runs: Vec::new(),
        recorded_input_tokens: BTreeMap::new(),
        recorded_inputs: BTreeMap::new(),
        confirmed_hash: flow_contracts::Blake3Hash::new(String::new()),
    };
    let input = LabPreflightInput {
        experiment: &job.experiment,
        baseline_revision: 1,
        target_agent: &job.target_agent,
        node_override: None,
        judge_agent: job.judge_agent.as_ref(),
        catalogs: &job.catalogs,
        plan_labels: &job.plan_labels,
        past_runs: &[],
        recorded_input_tokens: &job.recorded_input_tokens,
    };
    job.confirmed_hash = compute_lab_preflight(&input)
        .map_err(|e| format!("{e:?}"))?
        .preflight_hash;
    Ok(job)
}

fn experiment(
    agent: &AgentProfile,
    cases: &[&str],
    variants: Value,
    scoring: Value,
    max_tokens: Option<u64>,
) -> Value {
    let cases: Vec<Value> = (cases.iter().enumerate())
        .map(|(i, t)| json!({"case_id": format!("c{i}"), "label": "L", "input": {"kind": "written", "text": t}}))
        .collect();
    json!({"experiment_id": "lab_1", "name": "N", "target": {"kind": "agent_main_prompt", "agent_id": agent.id},
        "variants": variants, "cases": cases, "scoring": scoring,
        "limits": {"max_runs": 10, "max_estimated_tokens": max_tokens}, "created_at_utc_ms": 1})
}

/// Every event up to `Finished`, then the time it took.
async fn until_finished(rx: &mut broadcast::Receiver<LabRunEvent>) -> TestResult<Vec<LabRunEvent>> {
    let mut seen = Vec::new();
    loop {
        let ev = tokio::time::timeout(Duration::from_secs(60), rx.recv()).await??;
        let done = matches!(ev, LabRunEvent::Finished { .. });
        seen.push(ev);
        if done {
            return Ok(seen);
        }
    }
}

fn cells(events: &[LabRunEvent]) -> Vec<(String, LabCellStatus)> {
    let last = events.iter().filter_map(|e| match e {
        LabRunEvent::CellChanged { cell } => {
            Some((cell.cell.case_id.to_string(), cell.status.clone()))
        }
        LabRunEvent::VerdictRecorded { .. }
        | LabRunEvent::Paused { .. }
        | LabRunEvent::Finished { .. } => None,
    });
    last.filter(|(_, s)| !matches!(s, LabCellStatus::Running))
        .collect()
}

#[tokio::test]
async fn cells_run_one_at_a_time_hold_on_a_limit_and_leave_repo_and_agent_alone() -> TestResult {
    let tmp = TempDir::new()?;
    let (d, ws, agent) = boot(tmp.path()).await?;
    let (state, claude) = (d.state().clone(), HarnessId::new("ClaudeCode"));
    let saved_before = api(&d, Method::GET, &format!("/api/agents/{}", agent.id), None).await?;
    let variants = json!([{"variant_id": "v1", "label": "B", "text": "Fix it fast."}]);
    let scoring = json!({"kind": "blind_judge", "judge_agent_id": agent.id});
    let job = job(
        &ws,
        experiment(&agent, &["Fix the bug"], variants, scoring, None),
        &agent,
    )?;
    let lab = LabStore::of(&ws, &job.plugin_id).ok_or("store")?;
    let mark = LabMark {
        cell: serde_json::from_value(
            json!({"experiment_id": "lab_1", "case_id": "c0", "arm": {"kind": "baseline"}}),
        )?,
        mark: LabMarkKind::Good,
        note: None,
        marked_at_utc_ms: 1,
    };
    lab.save_mark(&mark).await?;
    // A verdict kept from an earlier run of the same cells.
    let stale: flow_contracts::JudgeVerdict = serde_json::from_value(
        json!({"experiment_id": "lab_1",
        "case_id": "c0", "compared": [{"kind": "baseline"}, {"kind": "variant", "variant_id": "v1"}],
        "outcome": {"kind": "tie"}, "judge_agent_id": agent.id, "judge_run_id": "run_old", "summary": "old"}),
    )?;
    lab.save_verdict(&stale).await?;
    // The CLI is held before anything starts: the first cell waits until a probe clears it.
    let store = state.workspaces.open(&ws).await?;
    state
        .limit_holds
        .record_hit(
            &store,
            &agent.id,
            &claude,
            LimitWhy::Outage,
            now_utc_ms(),
            None,
        )
        .await;
    let (tx, mut rx) = broadcast::channel(64);
    let handle =
        runner::start(state.clone(), job, (tx, hold(&d)?)).map_err(|e| format!("{e:?}"))?;
    loop {
        let ev = tokio::time::timeout(Duration::from_secs(30), rx.recv()).await??;
        if let LabRunEvent::Paused { reason, .. } = ev {
            assert_eq!(reason, LimitHoldReason::Outage);
            break;
        }
    }
    clear_holds(&store).await?;
    let events = until_finished(&mut rx).await?;
    handle.done.await?;
    let ok = [
        ("c0".to_owned(), LabCellStatus::Succeeded),
        ("c0".to_owned(), LabCellStatus::Succeeded),
    ];
    assert_eq!(cells(&events), ok);
    assert!(matches!(
        events.last(),
        Some(LabRunEvent::Finished {
            status: RunStatus::Succeeded,
            stopped: None,
            ..
        })
    ));
    let log = std::fs::read_to_string(tmp.path().join("cli.log"))?;
    assert!(
        (log.lines())
            .filter(|l| ["start", "end"].contains(l))
            .collect::<Vec<_>>()
            .chunks(2)
            .all(|p| p == ["start", "end"]),
        "{log}"
    );
    // The variant's prompt reached its CLI, and the judge ran with reading only.
    let judge = log
        .lines()
        .find(|l| l.starts_with("judge"))
        .ok_or("no judge run")?;
    assert!(
        log.contains("variant")
            && judge.contains("--tools Read,Glob,Grep")
            && !judge.contains("Bash")
            // A lab run starts no sub-agents: its cost was confirmed from its prompt alone.
            && !log.contains(",Task"),
        "{log}"
    );
    assert!(!state.run_manager.has_active_runs().await);
    assert_eq!(git(&ws, &["status", "--porcelain"])?, "");
    assert_eq!(
        api(&d, Method::GET, &format!("/api/agents/{}", agent.id), None).await?,
        saved_before
    );
    let trials = store.db().list_agent_trial_runs(&agent.id).await?;
    assert_eq!(
        (trials.len(), trials.iter().all(|t| t.lab.is_some())),
        (4, true) // the cut run, both cells and the judge
    );
    let stored = lab.cells(&"lab_1".into()).await?;
    assert!(stored.iter().all(|c| c.usage.is_some_and(|u| u.total() > 0)
        && c.duration_ms.is_some()
        && c.output_check.is_some()));
    // The cells ran again: the mark and the verdict given for their earlier output are gone, and
    // only this run's verdict is kept.
    let verdicts = lab.verdicts(&"lab_1".into()).await?;
    assert_eq!(
        (lab.marks(&"lab_1".into()).await?, verdicts.len()),
        (vec![], 1)
    );
    assert_ne!(verdicts[0].judge_run_id.as_str(), "run_old");
    // The judge's JSON reply is stored unblinded: A's scores first, then B's, and B won.
    let v = &verdicts[0];
    let rows: Vec<_> = (v.scores.iter())
        .map(|s| {
            let criteria = s.criteria.iter();
            let row = |c: &flow_contracts::LabCriterionScore| {
                (c.criterion.clone(), c.score, c.out_of, c.reason.clone())
            };
            (s.arm.clone(), criteria.map(row).collect::<Vec<_>>())
        })
        .collect();
    let [(a_arm, a), (b_arm, b)] = rows.as_slice() else {
        return Err(format!("{verdicts:?}").into());
    };
    let one = |score: u32, reason: &str| vec![("quality".to_owned(), score, 5, reason.to_owned())];
    assert_eq!((a, b), (&one(2, "Vague."), &one(4, "Clear.")));
    assert!(a_arm != b_arm && v.compared.contains(a_arm) && v.compared.contains(b_arm));
    assert_eq!(
        (&v.outcome, v.summary.as_str()),
        (
            &flow_contracts::JudgeOutcome::Winner { arm: b_arm.clone() },
            "B is clearer."
        )
    );
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn lab_runs_take_a_place_from_the_run_pool() -> TestResult {
    let tmp = TempDir::new()?;
    let (d, ws, agent) = boot(tmp.path()).await?;
    let cap = json!({"global_max_workers": 1});
    api(&d, Method::PATCH, "/api/settings/concurrency", Some(cap)).await?;
    // Two experiments at once under a cap of one: their CLI runs never overlap.
    let mut handles = Vec::new();
    for id in ["lab_1", "lab_2"] {
        let mut exp = experiment(
            &agent,
            &["NAP"],
            json!([]),
            json!({"kind": "checks_only"}),
            None,
        );
        exp["experiment_id"] = json!(id);
        let (tx, rx) = broadcast::channel(64);
        let started = runner::start(d.state().clone(), job(&ws, exp, &agent)?, (tx, hold(&d)?));
        handles.push((started.map_err(|e| format!("{e:?}"))?, rx));
    }
    for (handle, mut rx) in handles {
        let events = until_finished(&mut rx).await?;
        assert_eq!(
            cells(&events),
            [("c0".to_owned(), LabCellStatus::Succeeded)]
        );
        handle.done.await?;
    }
    let log = std::fs::read_to_string(tmp.path().join("cli.log"))?;
    assert_eq!(log, "start\nend\nstart\nend\n");
    d.shutdown().await;
    Ok(())
}

/// A trial launch of the saved agent on `brief`, for a lab cell and a review as given.
fn trial(ws: &Path, agent: &AgentProfile, brief: &str, marks: Marks) -> RunLaunch {
    RunLaunch::Trial {
        agent_id: agent.id.clone(),
        workspace_root: ws.to_path_buf(),
        brief: brief.to_owned(),
        agent: None,
        lab: marks.0,
        review: marks.1.map(LabReviewId::new),
    }
}

type Marks<'a> = (Option<LabRunRef>, Option<&'a str>);

#[tokio::test]
async fn review_runs_take_a_place_from_the_run_pool() -> TestResult {
    let tmp = TempDir::new()?;
    let (d, ws, agent) = boot(tmp.path()).await?;
    let cap = json!({"global_max_workers": 1});
    api(&d, Method::PATCH, "/api/settings/concurrency", Some(cap)).await?;
    // Two reviews at once under a cap of one: their CLI runs never overlap, and each run reads
    // back marked with its review.
    let manager = &d.state().run_manager;
    let mut want = Vec::new();
    for id in ["rev_1", "rev_2"] {
        let launch = trial(&ws, &agent, "Review NAP", (None, Some(id)));
        let started = manager.start_run(launch).await;
        let run_id = started.map_err(|e| format!("{e:?}"))?.run_id;
        want.push((run_id, Some(LabReviewId::new(id))));
    }
    let deadline = Instant::now() + Duration::from_secs(60);
    while manager.has_active_runs().await {
        if Instant::now() > deadline {
            return Err("the review runs did not end".into());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let log = std::fs::read_to_string(tmp.path().join("cli.log"))?;
    assert_eq!(log, "start\nend\nstart\nend\n");
    let store = d.state().workspaces.open(&ws).await?;
    let trials = store.db().list_agent_trial_runs(&agent.id).await?;
    let mut marked: Vec<_> = (trials.into_iter()).map(|t| (t.run_id, t.review)).collect();
    marked.sort();
    want.sort();
    assert_eq!(marked, want);
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_trial_for_a_lab_cell_and_a_review_at_once_is_refused() -> TestResult {
    let tmp = TempDir::new()?;
    let (d, ws, agent) = boot(tmp.path()).await?;
    let lab: LabRunRef = serde_json::from_value(
        json!({"experiment_id": "lab_1", "case_id": "c0", "arm": {"kind": "baseline"}}),
    )?;
    let launch = trial(&ws, &agent, "Review", (Some(lab), Some("rev_1")));
    let refused = d.state().run_manager.start_run(launch).await;
    let Err(StartRunError::Spec002(err)) = refused else {
        return Err("a launch with both marks was not refused".into());
    };
    let codes: Vec<_> = err.0.fields.iter().map(|f| f.code.as_str()).collect();
    assert_eq!((err.0.status, codes), (422, vec!["lab_and_review"]));
    let store = d.state().workspaces.open(&ws).await?;
    assert!(
        store
            .db()
            .list_agent_trial_runs(&agent.id)
            .await?
            .is_empty()
    );
    assert_eq!(starts(tmp.path()), 0);
    d.shutdown().await;
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Act {
    Nothing,
    CancelBeforeAStep,
    CancelWhileRunning,
    CancelTheRun,
    QuotaCutMidRun,
}

/// Clears the CLI's holds the way a passing probe does. The daemon's own probe would run the
/// `claude` found on PATH, so a test never calls Try now.
async fn clear_holds(store: &WorkspaceStore) -> TestResult {
    sqlx::query("UPDATE limit_events SET active = 0")
        .execute(store.db().pool())
        .await?;
    Ok(())
}

fn starts(tmp: &Path) -> usize {
    let log = std::fs::read_to_string(tmp.join("cli.log")).unwrap_or_default();
    log.matches("start").count()
}

#[tokio::test]
async fn a_stop_a_limit_or_a_timeout_starts_no_further_cell() -> TestResult {
    let tmp = TempDir::new()?;
    let (d, ws, agent) = boot(tmp.path()).await?;
    let (state, claude) = (d.state().clone(), HarnessId::new("ClaudeCode"));
    let store = state.workspaces.open(&ws).await?;
    let (ok, failed) = (LabCellStatus::Succeeded, LabCellStatus::Failed);
    let (user, limit) = (
        LabStopReason::UserStopped,
        LabStopReason::Limit {
            limit: LabLimitKind::EstimatedTokens,
        },
    );
    let skip = |reason: &LabStopReason| LabCellStatus::Skipped {
        reason: reason.clone(),
    };
    let cancelled = (RunStatus::Cancelled, Some(user.clone()));
    // (act, case inputs, token limit, run timeout, cells, end, CLI starts). A cut run's tokens
    // count (165 + 165 > 250).
    let rows = [
        (
            Act::CancelWhileRunning,
            ["SLOW", "Two"],
            None,
            None,
            [skip(&user), skip(&user)],
            cancelled.clone(),
            1,
        ),
        (
            Act::CancelBeforeAStep,
            ["One", "Two"],
            None,
            None,
            [skip(&user), skip(&user)],
            cancelled.clone(),
            0,
        ),
        (
            Act::CancelTheRun,
            ["SLOW", "Two"],
            None,
            None,
            [skip(&user), skip(&user)],
            cancelled,
            1,
        ),
        (
            Act::Nothing,
            ["One", "Two"],
            Some(100),
            None,
            [ok.clone(), skip(&limit)],
            (RunStatus::Cancelled, Some(limit.clone())),
            1,
        ),
        (
            Act::QuotaCutMidRun,
            ["CUT", "Two"],
            Some(250),
            None,
            [ok.clone(), skip(&limit)],
            (RunStatus::Cancelled, Some(limit.clone())),
            2,
        ),
        (
            Act::Nothing,
            ["SLOW", "Two"],
            None,
            Some(1),
            [failed, ok],
            (RunStatus::Failed, None),
            2,
        ),
    ];
    for (act, inputs, max, timeout, want, (status, stop), started) in rows {
        let mut exp = experiment(
            &agent,
            &inputs,
            json!([]),
            json!({"kind": "checks_only"}),
            max,
        );
        exp["limits"]["run_timeout_secs"] = json!(timeout);
        let (trials, before) = (
            store.db().list_agent_trial_runs(&agent.id).await?.len(),
            starts(tmp.path()),
        );
        let (tx, mut rx) = broadcast::channel(64);
        let handle = runner::start(state.clone(), job(&ws, exp, &agent)?, (tx, hold(&d)?))
            .map_err(|e| format!("{e:?}"))?;
        let mut events = Vec::new();
        if act == Act::CancelBeforeAStep {
            handle.cancel.cancel();
        } else if act != Act::Nothing {
            while starts(tmp.path()) == before {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }
        match act {
            Act::CancelWhileRunning => handle.cancel.cancel(),
            Act::CancelTheRun => {
                let run = events
                    .iter()
                    .chain(std::iter::once(&rx.recv().await?))
                    .find_map(|e| match e {
                        LabRunEvent::CellChanged { cell } => cell.run_id.clone(),
                        LabRunEvent::VerdictRecorded { .. }
                        | LabRunEvent::Paused { .. }
                        | LabRunEvent::Finished { .. } => None,
                    });
                state.run_manager.cancel_run(&run.ok_or("no run")?).await?;
            }
            Act::QuotaCutMidRun => {
                state
                    .limit_holds
                    .record_hit(
                        &store,
                        &agent.id,
                        &claude,
                        LimitWhy::Quota,
                        now_utc_ms(),
                        None,
                    )
                    .await;
                std::fs::write(tmp.path().join("go"), "")?;
                loop {
                    let ev = rx.recv().await?;
                    let paused = matches!(
                        ev,
                        LabRunEvent::Paused {
                            reason: LimitHoldReason::Quota,
                            ..
                        }
                    );
                    events.push(ev);
                    if paused {
                        break;
                    }
                }
                clear_holds(&store).await?;
            }
            Act::Nothing | Act::CancelBeforeAStep => {}
        }
        let at = Instant::now();
        events.extend(until_finished(&mut rx).await?);
        assert!(
            at.elapsed() < Duration::from_secs(5),
            "{act:?}: {:?}",
            at.elapsed()
        );
        let want: Vec<_> = ["c0", "c1"]
            .map(str::to_owned)
            .into_iter()
            .zip(want)
            .collect();
        assert_eq!(cells(&events), want, "{act:?}");
        let end = events.last().and_then(|e| match e {
            LabRunEvent::Finished {
                status, stopped, ..
            } => Some((*status, stopped.clone())),
            LabRunEvent::CellChanged { .. }
            | LabRunEvent::VerdictRecorded { .. }
            | LabRunEvent::Paused { .. } => None,
        });
        assert_eq!(end, Some((status, stop)), "{act:?}");
        handle.done.await?;
        assert!(!state.run_manager.has_active_runs().await, "{act:?}");
        assert_eq!(starts(tmp.path()) - before, started, "{act:?}");
        if act == Act::CancelBeforeAStep {
            assert_eq!(
                store.db().list_agent_trial_runs(&agent.id).await?.len(),
                trials
            );
        }
    }
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn every_cli_start_counts_against_the_run_limit() -> TestResult {
    let tmp = TempDir::new()?;
    let (d, ws, agent) = boot(tmp.path()).await?;
    let (state, claude) = (d.state().clone(), HarnessId::new("ClaudeCode"));
    let store = state.workspaces.open(&ws).await?;
    // Two cells under a limit of two runs; the first is cut by its quota and starts again once
    // the hold clears, which spends the second run.
    let mut exp = experiment(
        &agent,
        &["CUT", "Two"],
        json!([]),
        json!({"kind": "checks_only"}),
        None,
    );
    exp["limits"]["max_runs"] = json!(2);
    let (tx, mut rx) = broadcast::channel(64);
    let handle = runner::start(state.clone(), job(&ws, exp, &agent)?, (tx, hold(&d)?))
        .map_err(|e| format!("{e:?}"))?;
    while starts(tmp.path()) == 0 {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    (state.limit_holds)
        .record_hit(
            &store,
            &agent.id,
            &claude,
            LimitWhy::Quota,
            now_utc_ms(),
            None,
        )
        .await;
    std::fs::write(tmp.path().join("go"), "")?;
    loop {
        let ev = tokio::time::timeout(Duration::from_secs(30), rx.recv()).await??;
        if matches!(ev, LabRunEvent::Paused { .. }) {
            break;
        }
    }
    clear_holds(&store).await?;
    let events = until_finished(&mut rx).await?;
    handle.done.await?;
    let runs = LabStopReason::Limit {
        limit: LabLimitKind::Runs,
    };
    assert_eq!(
        cells(&events),
        [
            ("c0".to_owned(), LabCellStatus::Succeeded),
            (
                "c1".to_owned(),
                LabCellStatus::Skipped {
                    reason: runs.clone()
                }
            )
        ]
    );
    assert!(matches!(
        events.last(),
        Some(LabRunEvent::Finished { status: RunStatus::Cancelled, stopped: Some(r), .. }) if *r == runs
    ));
    assert_eq!(starts(tmp.path()), 2);
    d.shutdown().await;
    Ok(())
}
