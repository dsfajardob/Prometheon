#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! Branches of a session's runs (CHANGES-06B), over a fake Hermes in a temporary Git project.
//! A session of two steps lists under `refs/heads/prometheon/` its own branch and nothing of
//! its runs (it used to list one `prometheon/run-<8 hex>` per step run); each run's record still
//! names its commit; a plain run still publishes `prometheon/run-<8 hex>`; a `prometheon/run-*`
//! branch an earlier session left stays; the person's branches, HEAD and files stay as they
//! were. A later step that takes some fields of a code step gets its files and commit by name.
//! Work put on the session branch is recorded as a change set also when the step's agent asks
//! the person, and when its Git evidence cannot be read after the move.

mod support;

use std::{
    collections::BTreeMap,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, header},
};
use flow_contracts::{
    ChangeSetRecord, CliProviderDetector, FlowConfigFile, FlowEngineBackend, HarnessDetection,
    HarnessId, LoginState, NodeId, RunDetailsResponse, RunResultBranch, RunStatus, Session,
    SessionStatus, session_branch_name,
};
use flow_daemon::{DaemonConfig, RunningDaemon, WorkspaceLookup, start_daemon_with_detector};
use flow_engine::TurnRoundFlowEngine;
use serde_json::{Value, json};
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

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

/// The fake Hermes, by the marker its prompt holds. `STEP_BUILD` commits a parser; `STEP_REVIEW`
/// keeps its prompt; `STEP_ASK` writes a draft and asks the person; `STEP_FIRST` leaves a file;
/// `STEP_SECOND`, which starts from FIRST's snapshot, steps back to the commit before it and
/// marks that snapshot shallow, so Git can no longer read its parent (the step's evidence).
/// The node `n_leave` (told by its id, as a peer's prompt may name its marker) leaves its page
/// uncommitted, and when asked to fix its output amends the commit it starts on, the
/// checkpoint of that page.
const SCRIPT: &str = r#"#!/bin/sh
G='git -c user.name=T -c user.email=t@x.invalid'
if [ "$FLOW_NODE_ID" = n_leave ]; then
  case "$*" in
  *'Fix your last output'*) printf 'repaired\n' > page.txt && $G add -A && $G commit -q --amend -m 'Add the page' && echo 'Page fixed' ;;
  *) printf 'first try\n' > page.txt; echo 'Page written' ;;
  esac
  exit 0
fi
case "$*" in
*STEP_REVIEW*) printf '%s' "$*" > '@ROOT@/review.prompt'; echo 'Looks good' ;;
*STEP_SECOND*) a=$(git rev-parse HEAD); git reset -q --soft HEAD~1
  printf '%s\n' "$a" >> "$(git rev-parse --path-format=absolute --git-common-dir)/shallow"
  printf 'b\n' > b.txt; echo second ;;
*STEP_ASK*) printf 'draft\n' > draft.txt
  node -e 'fetch(process.env.PROMETHEON_TOOL_URL, {method: "POST", headers: {authorization: "Bearer " + process.env.PROMETHEON_RUN_TICKET, "content-type": "application/json"}, body: JSON.stringify({jsonrpc: "2.0", id: 1, method: "tools/call", params: {name: "ask_user", arguments: {questions: [{question: "Which API style?", why: "It shapes the routes.", choices: ["REST", "GraphQL"], default_answer: "REST"}]}}})}).then((r) => r.text())' ;;
*STEP_BUILD*) mkdir -p src && printf 'fn parse() {}\n' > src/parse.rs && $G add -A && $G commit -qm 'Add the parser' && echo 'Parser added' ;;
*STEP_FIRST*) printf 'a\n' > a.txt; echo first ;;
esac
"#;

async fn ok(d: &RunningDaemon, m: Method, uri: &str, body: Value) -> TestResult<Value> {
    let req = Request::builder()
        .method(m)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(serde_json::to_vec(&body)?))?;
    let resp = d.router().oneshot(req).await?;
    let (status, bytes) = (resp.status(), to_bytes(resp.into_body(), 4 << 20).await?);
    let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    if !status.is_success() {
        return Err(format!("{uri}: {status} {body}").into());
    }
    Ok(body)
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

/// What the person's repository shows: HEAD, the index, the working tree and their branches.
fn person_view(ws: &Path) -> TestResult<Vec<String>> {
    let branches = git(ws, &["for-each-ref", "--format=%(refname) %(objectname)"])?;
    let own: Vec<&str> = (branches.lines())
        .filter(|l| !l.starts_with("refs/heads/prometheon/") && !l.starts_with("refs/flows/"))
        .collect();
    Ok(vec![
        git(ws, &["symbolic-ref", "HEAD"])?,
        git(ws, &["rev-parse", "HEAD"])?,
        git(ws, &["ls-files", "--stage"])?,
        git(ws, &["status", "--porcelain", "--untracked-files=all"])?,
        own.join("\n"),
    ])
}

/// An output contract of `kind` (`code` or `any`).
fn contract(kind: &str) -> Value {
    match kind {
        "code" => json!({"kind": "code", "check_command": null}),
        other => json!({"kind": other}),
    }
}

/// The ids of the agents, by marker.
type Agents = BTreeMap<String, Value>;

/// A daemon over the fake Hermes and a project in `<root>/ws`, a Git repository with one commit
/// on `main`, with one agent per `(marker, contract kind)` whose main prompt is its marker.
async fn boot(
    root: &Path,
    agents: &[(&str, &str)],
) -> TestResult<(RunningDaemon, PathBuf, Value, Agents)> {
    let ws = root.join("ws");
    std::fs::create_dir_all(&ws)?;
    std::fs::write(ws.join("README.md"), "hello\n")?;
    git(&ws, &["init", "-q", "-b", "main"])?;
    git(&ws, &["add", "README.md"])?;
    git(&ws, &["commit", "-q", "-m", "base"])?;
    let cli = root.join("hermes");
    let script = SCRIPT.replace("@ROOT@", &root.display().to_string());
    std::fs::write(&cli, script)?;
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755))?;
    let config = DaemonConfig {
        data_dir: root.join("data"),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d =
        start_daemon_with_detector(support::accepted(config), Arc::new(FakeHermes(cli))).await?;
    let req = json!({"name": "P", "description": "", "root_path": ws});
    let project = ok(&d, Method::POST, "/api/projects", req).await?["id"].clone();
    let mut ids = Agents::new();
    for (marker, kind) in agents {
        let tools = json!({"read": true, "edit": true, "shell": true, "web": false, "library_item_ids": []});
        let profile = json!({"project_id": null, "name": marker, "role": "Worker", "avatar_cas_hash": null,
            "runtime": {"runtime_kind": "cli_harness", "provider": "Hermes", "model": "hermes-default", "effort": null, "system_prompt": "", "main_prompt": marker, "tools": tools},
            "output_contract": contract(kind), "budgets": {"timeout_secs": 60, "max_turns": null, "max_consults": null}, "ui_meta": null, "loop_guard": null});
        let made = ok(&d, Method::POST, "/api/agents", profile).await?;
        ids.insert((*marker).to_owned(), made["id"].clone());
    }
    Ok((d, ws, project, ids))
}

/// Saves flow `id` with `extra` fields: `steps`, agents `(node, marker, step)` and links
/// `(from, port, to, port)`.
async fn save_flow(
    (d, ids): (&RunningDaemon, &Agents),
    (id, extra, steps): (&str, Value, Value),
    agents: &[(&str, &str, &str)],
    links: &[(&str, &str, &str, &str)],
) -> TestResult {
    let agents: Vec<Value> = (agents.iter().enumerate())
        .map(|(x, (node, marker, step))| {
            json!({"node_id": node, "label": node, "turn_id": step,
            "agent_id": ids.get(*marker), "position": {"x": x + 1, "y": 0}})
        })
        .collect();
    let links: Vec<Value> = (links.iter())
        .map(|(from, out, to, port)| {
            json!({"id": format!("{from}-{to}-{port}"), "from_node": from, "from_port": out,
            "to_node": to, "to_port": port, "kind": "Forward", "interaction": "OutputHandoff"})
        })
        .collect();
    let mut flow = json!({
        "schema_version": 1, "flow_id": id, "name": id, "description": "", "is_template": false, "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
        "turns": steps, "agents": agents, "connections": links, "inputs": [], "loops": [],
    });
    if let (Some(flow), Some(extra)) = (flow.as_object_mut(), extra.as_object()) {
        flow.extend(extra.clone());
    }
    let flow: FlowConfigFile = serde_json::from_value(flow)?;
    let graph = serde_json::to_value(TurnRoundFlowEngine.compile_config_to_graph(&flow)?)?;
    ok(d, Method::POST, "/api/flows", graph).await.map(drop)
}

/// Starts a session of `flow` and polls it and its change sets until `done`.
async fn session(
    d: &RunningDaemon,
    (ws, project, flow): (&Path, &Value, &str),
    done: impl Fn(&Session, &[ChangeSetRecord]) -> bool,
) -> TestResult<(Session, Vec<ChangeSetRecord>)> {
    let req = json!({"project_id": project, "flow_id": flow, "title": "s", "brief": "Goal", "yolo_enabled": true, "turns": [], "delivery_policy": "Manual"});
    let sid = ok(d, Method::POST, "/api/sessions", req).await?["id"].clone();
    let uri = format!("/api/sessions/{}", sid.as_str().ok_or("no session id")?);
    for _ in 0..600 {
        let s: Session = serde_json::from_value(ok(d, Method::GET, &uri, Value::Null).await?)?;
        let rows = match d.state().workspaces.lookup(ws).await? {
            WorkspaceLookup::Open(store) => store.db().list_change_sets(&s.id).await?,
            WorkspaceLookup::Unavailable(_)
            | WorkspaceLookup::Uninitialized(_)
            | WorkspaceLookup::Outdated(_) => Vec::new(),
        };
        if done(&s, &rows) {
            return Ok((s, rows));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err("the session never got there".into())
}

fn ended(s: &Session) -> bool {
    matches!(s.status, SessionStatus::Completed | SessionStatus::Failed)
}

async fn run_details(d: &RunningDaemon, run: &str) -> TestResult<RunDetailsResponse> {
    for _ in 0..600 {
        let details: RunDetailsResponse = serde_json::from_value(
            ok(d, Method::GET, &format!("/api/runs/{run}"), Value::Null).await?,
        )?;
        if matches!(
            details.summary.status,
            RunStatus::Succeeded | RunStatus::Failed | RunStatus::Cancelled
        ) {
            return Ok(details);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err("the run never ended".into())
}

/// Acceptance 1 to 5, and a later step taking some fields of a code step (CHANGES-04F, 2).
#[tokio::test]
async fn a_session_s_runs_leave_no_run_branch_while_a_plain_run_publishes_one() -> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (d, ws, project, ids) =
        boot(&root, &[("STEP_BUILD", "code"), ("STEP_REVIEW", "any")]).await?;
    let outcome = async {
        // A branch of this kind that an earlier session left.
        let left = "prometheon/run-0123abcd";
        git(&ws, &["branch", left, "main"])?;
        let before = person_view(&ws)?;
        let steps = json!([
            {"id": "build", "order_index": 1, "title": "build", "description": "", "output_kind": "Code"},
            {"id": "review", "order_index": 2, "title": "review", "description": "", "output_kind": "Text",
                "inputs": [{"mode": "selected_fields", "source": "n_build", "fields": ["files", "commit"]}]},
        ]);
        let agents = [("n_build", "STEP_BUILD", "build"), ("n_review", "STEP_REVIEW", "review")];
        let links = [("start", "out", "n_build", "prompt"), ("n_build", "text", "n_review", "prompt")];
        save_flow((&d, &ids), ("flw_two", json!({}), steps), &agents, &links).await?;
        let (s, rows) = session(&d, (&ws, &project, "flw_two"), |s, _| ended(s)).await?;
        assert_eq!(s.status, SessionStatus::Completed, "{:?}", s.turns);
        let [row] = &rows[..] else {
            return Err(format!("one change set: {rows:?}").into());
        };
        let listed = git(&ws, &["for-each-ref", "--format=%(refname)", "refs/heads/prometheon/"])?;
        let runs: Vec<&str> = listed.lines().filter(|l| l.contains("/prometheon/run-")).collect();
        let prompt = std::fs::read_to_string(root.join("review.prompt"))?;
        let handed = prompt.contains("src/parse.rs") && prompt.contains(&row.head_sha);
        assert_eq!((runs, handed), (vec![format!("refs/heads/{left}").as_str()], true), "{listed}\n{prompt}");
        let ses = session_branch_name(&s.id);
        git(&ws, &["merge-base", "--is-ancestor", &row.head_sha, &ses])?;
        // The run's record names the commit its work ended at, and no branch.
        let details = run_details(&d, row.run_id.as_str()).await?;
        let named = RunResultBranch { node_id: NodeId::from("n_build"), branch: String::new(), commit: row.head_sha.clone(), folder_id: None };
        assert_eq!(details.result_branches, Some(vec![named]));
        // A plain run still publishes its branch and lists it.
        let flow = [("n_build", "STEP_BUILD", "build")];
        let one = json!([{"id": "build", "order_index": 1, "title": "build", "description": "", "output_kind": "Code"}]);
        save_flow((&d, &ids), ("flw_plain", json!({}), one), &flow, &links[..1]).await?;
        let run = ok(&d, Method::POST, "/api/flows/flw_plain/runs", json!({"project_id": project})).await?;
        let run = run["run_id"].as_str().ok_or("no run id")?.to_owned();
        let details = run_details(&d, &run).await?;
        let short: String = run.chars().take(8).collect();
        let [published] = details.result_branches.as_deref().unwrap_or_default() else {
            return Err(format!("one result branch: {details:?}").into());
        };
        assert_eq!(published.branch, format!("prometheon/run-{short}"));
        assert_eq!(git(&ws, &["rev-parse", &published.branch])?, published.commit);
        // The person's branches are as they were, and the one left earlier stays.
        assert_eq!(person_view(&ws)?, before);
        assert_eq!(git(&ws, &["rev-parse", left])?, git(&ws, &["rev-parse", "main"])?);
        Ok::<(), Box<dyn std::error::Error>>(())
    }
    .await;
    d.shutdown().await;
    outcome
}

/// Work a run put on the session branch is a change set when its agent asked the person (the
/// session then waits for answers), and when its step's Git evidence could not be read.
#[tokio::test]
async fn work_on_the_session_branch_is_recorded_when_its_agent_asks_or_git_cannot_be_read()
-> TestResult {
    let asks = (
        json!({"question_policy": "when_unclear"}),
        json!([{"id": "draft", "order_index": 1, "title": "draft", "description": "", "output_kind": "Text"}]),
        &[("n_ask", "STEP_ASK", "draft")][..],
        &[("start", "out", "n_ask", "prompt")][..],
        (true, vec!["draft.txt"], "n_ask"),
    );
    let unread = (
        json!({}),
        json!([{"id": "build", "order_index": 1, "title": "build", "description": "", "output_kind": "Code"}]),
        &[
            ("n_a", "STEP_FIRST", "build"),
            ("n_b", "STEP_SECOND", "build"),
        ][..],
        &[
            ("start", "out", "n_a", "prompt"),
            ("start", "out", "n_b", "prompt"),
            ("n_a", "workspace", "n_b", "workspace"),
        ][..],
        (false, vec!["a.txt", "b.txt"], "n_b"),
    );
    for (extra, steps, agents, links, (asking, files, last)) in [asks, unread] {
        let tmp = tempfile::TempDir::new()?;
        let root = std::fs::canonicalize(tmp.path())?;
        let markers: Vec<(&str, &str)> = agents.iter().map(|(_, m, _)| (*m, "any")).collect();
        let (d, ws, project, ids) = boot(&root, &markers).await?;
        let outcome = async {
            save_flow((&d, &ids), ("flw_gap", extra, steps), agents, links).await?;
            let until =
                |s: &Session, rows: &[ChangeSetRecord]| ended(s) || (asking && !rows.is_empty());
            let (s, rows) = session(&d, (&ws, &project, "flw_gap"), until).await?;
            // The work did reach the session branch, and the step failed when it could not be read.
            let ses = session_branch_name(&s.id);
            let on_branch = git(&ws, &["cat-file", "-e", &format!("{ses}:{}", files[0])]).is_ok();
            let (status, count) = (ended(&s).then_some(s.status), rows.len());
            let want = (!asking).then_some(SessionStatus::Failed);
            assert_eq!(
                (on_branch, status, count),
                (true, want, 1),
                "{last}: {:?}",
                s.turns
            );
            let row = &rows[0];
            let paths: Vec<&str> = row.summary.files.iter().map(|f| f.path.as_str()).collect();
            assert_eq!(
                (paths, row.last_node_id.as_ref().map(NodeId::as_str)),
                (files, Some(last))
            );
            Ok::<(), Box<dyn std::error::Error>>(())
        }
        .await;
        d.shutdown().await;
        outcome?;
    }
    Ok(())
}

/// A repair after the agent left its work uncommitted (#33): the engine's checkpoint of that
/// work is on the session branch, the repair run starts there and its agent amends it, the
/// reviewer approves. The work lands on the session branch on top of the checkpoint, and the
/// step and the session complete.
#[tokio::test]
async fn a_repair_that_amends_the_checkpoint_it_starts_on_lands_and_the_step_completes()
-> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (d, ws, project, ids) =
        boot(&root, &[("STEP_LEAVE", "code"), ("STEP_REVIEW", "any")]).await?;
    let outcome = async {
        let steps = json!([{"id": "build", "order_index": 1, "title": "build", "description": "", "output_kind": "Code"}]);
        let agents = [("n_leave", "STEP_LEAVE", "build"), ("n_check", "STEP_REVIEW", "build")];
        let links = [
            ("start", "out", "n_leave", "prompt"),
            ("n_leave", "text", "n_check", "prompt"),
            ("n_leave", "workspace", "n_check", "workspace"),
        ];
        save_flow((&d, &ids), ("flw_amend", json!({}), steps), &agents, &links).await?;
        let (s, _) = session(&d, (&ws, &project, "flw_amend"), |s, _| ended(s)).await?;
        let said: Vec<&str> = (s.turns.iter().flat_map(|t| &t.activity)).map(|a| a.text.as_str()).collect();
        assert_eq!(s.status, SessionStatus::Completed, "{said:?}");
        assert!(said.iter().any(|t| t.starts_with("Asked for a repair")), "{said:?}");
        assert!(said.iter().any(|t| t.contains("rewrote")), "{said:?}");
        assert!(!said.iter().any(|t| t.contains("not put on")), "{said:?}");
        let ses = session_branch_name(&s.id);
        assert_eq!(git(&ws, &["show", &format!("{ses}:page.txt")])?, "repaired");
        // The checkpoint stays below the repair: the branch's history is never rewritten.
        let subjects = git(&ws, &["log", "--format=%s", &format!("main..{ses}")])?;
        let subjects: Vec<&str> = subjects.lines().collect();
        assert_eq!(subjects.first().copied(), Some("Add the page"), "{subjects:?}");
        assert!(subjects.get(1).is_some_and(|s| s.starts_with("Checkpoint:")), "{subjects:?}");
        Ok::<(), Box<dyn std::error::Error>>(())
    }
    .await;
    d.shutdown().await;
    outcome
}
