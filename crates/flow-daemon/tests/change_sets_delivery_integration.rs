#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! Delivering the work of steps without a card (CHANGES-04C), over a fake Hermes that commits one
//! file in a temporary repository with no remote: the session's timing delivers it once and the
//! record lists its change set; `Manual` waits for the person; a step whose review is open holds
//! its folder back; a conflict with the target adds no card and is settled in Git by hand; a
//! delivery taken back leaves its change set taken back; a stopped session is tidied once
//! delivered.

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
    http::{Method, Request, header},
};
use flow_contracts::{
    ChangeSetsResponse, CliProviderDetector, DeliverResponse, DeliveryOutcome, DeliveryRecord,
    EventFilter, EventPayload, EventStore as _, FlowConfigFile, FlowEngineBackend,
    FolderDeliveryStatus, GitIdentitySource, HarnessDetection, HarnessId, LoginState, Session,
    SessionEvent, SessionId, SessionStatus,
};
use flow_daemon::{DaemonConfig, RunningDaemon, start_daemon_with_detector};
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

struct Env {
    d: RunningDaemon,
    ws: PathBuf,
    project: Value,
}

impl Env {
    async fn send(&self, m: Method, uri: &str, body: Value) -> TestResult<Value> {
        let req = Request::builder()
            .method(m)
            .uri(format!("/api{uri}"))
            .header(header::HOST, self.d.addr().to_string())
            .header(header::ORIGIN, self.d.origin())
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(serde_json::to_vec(&body)?))?;
        let resp = self.d.router().oneshot(req).await?;
        let (status, bytes) = (resp.status(), to_bytes(resp.into_body(), 4 << 20).await?);
        let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        if !status.is_success() {
            return Err(format!("{uri}: {status} {body}").into());
        }
        Ok(body)
    }

    async fn get<T: serde::de::DeserializeOwned>(&self, uri: &str) -> TestResult<T> {
        Ok(serde_json::from_value(
            self.send(Method::GET, uri, Value::Null).await?,
        )?)
    }

    fn folder(&self, key: &str) -> String {
        self.project["linked_folders"][0][key]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    }

    /// Starts a session of the one Code step, gated or not, with `timing` (the default if none).
    async fn launch(&self, gated: bool, timing: Option<&str>) -> TestResult<SessionId> {
        let flow = if gated { "flw_gated" } else { "flw_plain" };
        let mut req = json!({"project_id": self.project["id"], "flow_id": flow, "title": "c",
            "brief": "Goal", "yolo_enabled": false, "turns": []});
        if let Some(timing) = timing {
            req["delivery_policy"] = json!(timing);
        }
        let id = self.send(Method::POST, "/sessions", req).await?["id"].clone();
        Ok(SessionId::new(id.as_str().ok_or("no session id")?))
    }

    async fn wait(&self, sid: &SessionId, want: SessionStatus) -> TestResult<Session> {
        for _ in 0..600 {
            let s: Session = self.get(&format!("/sessions/{sid}")).await?;
            if s.status == want {
                return Ok(s);
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Err(format!("the session never reached {want:?}").into())
    }

    async fn decide_gate(&self, sid: &SessionId, decision: &str) -> TestResult {
        let uri = format!("/sessions/{sid}/gates/");
        let gate = self.wait_gate(sid).await?;
        let body = json!({"expected_version": 1, "decision": {"decision": decision}});
        let gate_id = gate["gate_id"].as_str().unwrap_or_default();
        self.send(Method::POST, &format!("{uri}{gate_id}/decide"), body)
            .await?;
        Ok(())
    }

    async fn wait_gate(&self, sid: &SessionId) -> TestResult<Value> {
        for _ in 0..600 {
            let items = self.send(Method::GET, "/attention", Value::Null).await?;
            let found = (items["items"].as_array().into_iter().flatten())
                .find(|i| i["session_id"] == json!(sid) && i["gate"].is_object());
            if let Some(item) = found {
                return Ok(item["gate"].clone());
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Err("no gate opened".into())
    }

    async fn deliver(&self, sid: &SessionId) -> TestResult<DeliveryOutcome> {
        let uri = format!("/sessions/{sid}/deliver");
        let answer: DeliverResponse =
            serde_json::from_value(self.send(Method::POST, &uri, json!({})).await?)?;
        let [result] = &answer.results[..] else {
            return Err(format!("one folder: {answer:?}").into());
        };
        Ok(result.outcome.clone())
    }

    async fn status(&self, sid: &SessionId) -> TestResult<FolderDeliveryStatus> {
        let mut all: Vec<FolderDeliveryStatus> = self
            .get(&format!("/sessions/{sid}/delivery-status"))
            .await?;
        all.pop().ok_or_else(|| "no folder status".into())
    }

    async fn change_set(&self, sid: &SessionId) -> TestResult<flow_contracts::ChangeSetEntry> {
        let mut list: ChangeSetsResponse =
            self.get(&format!("/sessions/{sid}/change-sets")).await?;
        match (list.change_sets.pop(), list.change_sets.is_empty()) {
            (Some(entry), true) => Ok(entry),
            (Some(_) | None, _) => Err("one change set".into()),
        }
    }

    async fn log(&self, sid: &SessionId) -> TestResult<Vec<SessionEvent>> {
        let store = self.d.state().workspaces.open(&self.ws).await?;
        let filter = EventFilter {
            session_id: Some(sid.clone()),
            run_id: None,
        };
        let stored = store.db().event_store().replay(&filter, 0, u32::MAX);
        Ok((stored.await?.into_iter())
            .filter_map(|e| match e.payload {
                EventPayload::Session(event) => Some(event),
                EventPayload::Run(_) => None,
            })
            .collect())
    }
}

fn git(dir: &Path, args: &[&str]) -> TestResult<String> {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "commit.gpgsign=false"])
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

/// A daemon over `<root>/ws`, a repository on `main` with an identity of its own, and two flows
/// of one Code step whose agent commits `out.txt`: `flw_plain`, and `flw_gated` whose step waits
/// for the person's approval.
async fn boot(root: &Path) -> TestResult<Env> {
    let ws = root.join("ws");
    std::fs::create_dir_all(&ws)?;
    std::fs::write(ws.join("README.md"), "hello\n")?;
    git(&ws, &["init", "-q", "-b", "main"])?;
    git(&ws, &["config", "user.name", "Repo Owner"])?;
    git(&ws, &["config", "user.email", "owner@repo.invalid"])?;
    git(&ws, &["add", "README.md"])?;
    git(&ws, &["commit", "-q", "-m", "base"])?;
    let cli = root.join("hermes");
    let commit = "git -c commit.gpgsign=false commit -q --no-verify -m work";
    let script = format!(
        "#!/bin/sh\nprintf 'work\\n' > out.txt && git add out.txt && {commit}\necho done\n"
    );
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
    let mut env = Env {
        d,
        ws,
        project: Value::Null,
    };
    let req = json!({"name": "P", "description": "", "root_path": env.ws});
    env.project = env.send(Method::POST, "/projects", req).await?;
    let tools =
        json!({"read": true, "edit": true, "shell": true, "web": false, "library_item_ids": []});
    let profile = json!({"project_id": null, "name": "Coder", "role": "Worker", "avatar_cas_hash": null,
        "runtime": {"runtime_kind": "cli_harness", "provider": "Hermes", "model": "hermes-default", "effort": null, "system_prompt": "", "main_prompt": "WORK", "tools": tools},
        "output_contract": {"kind": "code"}, "budgets": {"timeout_secs": 60, "max_turns": null, "max_consults": null}, "ui_meta": null, "loop_guard": null});
    let agent = env.send(Method::POST, "/agents", profile).await?;
    for (flow_id, gate) in [
        ("flw_plain", json!(null)),
        ("flw_gated", json!({"kind": "approve_output"})),
    ] {
        let flow: FlowConfigFile = serde_json::from_value(json!({
            "schema_version": 1, "flow_id": flow_id, "name": flow_id, "description": "", "is_template": false, "engine_class": "TurnRoundFlowEngine",
            "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
            "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
            "turns": [{"id": "work", "order_index": 1, "title": "Write it", "description": "", "output_kind": "Code", "gate": gate}],
            "agents": [{"node_id": "n_work", "label": "n_work", "agent_id": agent["id"], "turn_id": "work", "output_kind": "Code", "position": {"x": 1, "y": 0}}],
            "inputs": [], "loops": [],
            "connections": [{"id": "c1", "from_node": "start", "from_port": "out", "to_node": "n_work", "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"}],
        }))?;
        let graph = serde_json::to_value(TurnRoundFlowEngine.compile_config_to_graph(&flow)?)?;
        env.send(Method::POST, "/flows", graph).await?;
    }
    Ok(env)
}

async fn session_branch(env: &Env, sid: &SessionId) -> TestResult<String> {
    let s: Session = env.get(&format!("/sessions/{sid}")).await?;
    let mut bindings = s.folder_bindings.iter().flatten();
    let branch = bindings.find_map(|b| b.session_branch.clone());
    branch.ok_or_else(|| "no session branch".into())
}

async fn records(env: &Env, sid: &SessionId) -> TestResult<Vec<DeliveryRecord>> {
    env.get(&format!("/sessions/{sid}/deliveries")).await
}

/// Acceptance 1 and 8: the default timing delivers the step's work once it completes, as the
/// repository's own identity; the record lists the change set and nothing waits.
#[tokio::test]
async fn the_default_timing_delivers_a_step_without_cards_with_its_change_set() -> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let env = boot(&std::fs::canonicalize(tmp.path())?).await?;
    let sid = env.launch(false, None).await?;
    env.wait(&sid, SessionStatus::Completed).await?;
    let mut kept = Vec::new();
    for _ in 0..100 {
        kept = records(&env, &sid).await?;
        if !kept.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let change = env.change_set(&sid).await?;
    let [record] = &kept[..] else {
        return Err(format!("one delivery: {kept:?}").into());
    };
    assert_eq!(record.change_sets, Some(vec![change.record.id.clone()]));
    assert_eq!(record.identity_source, Some(GitIdentitySource::Local));
    let tree = |rev: &str| git(&env.ws, &["rev-parse", &format!("{rev}^{{tree}}")]);
    assert_eq!(tree("main")?, tree(&change.record.head_sha)?);
    assert_eq!(git(&env.ws, &["show", "main:out.txt"])?, "work");
    // ENGINE2 review, minor 6, and decision 3: what reached main is one squash commit of the
    // session's work and nothing more, no checkpoint and no merge commit of the snapshots.
    let first = git(&env.ws, &["rev-list", "--max-parents=0", "main"])?;
    let history = git(&env.ws, &["log", "--format=%P", &format!("{first}..main")])?;
    assert_eq!(history, first, "the history on main");
    let message = git(&env.ws, &["log", "-1", "--format=%B", "main"])?;
    assert!(
        message.contains(&format!("Prometheon-Session: {sid}")) && !message.contains("Checkpoint:"),
        "{message}"
    );
    assert_eq!(change.delivery_id, Some(record.delivery_id.clone()));
    let status = env.status(&sid).await?;
    assert_eq!(
        (status.waiting, status.undelivered_change_sets),
        (None, None)
    );
    // FINDINGS #2: the folder says what reached its target, though no card took the work.
    assert_eq!(
        status.delivered_change_sets,
        Some(vec![change.record.id.clone()])
    );
    assert_eq!(git(&env.ws, &["remote"])?, "");
    env.d.shutdown().await;
    Ok(())
}

/// Acceptance 2 and 5: `Manual` delivers nothing and the change set waits for the person; a
/// target that moved conflicts, bringing it in adds no card, keeps the session completed and
/// says what to do on the turn; once the conflict is settled on the session branch, Deliver
/// succeeds.
#[tokio::test]
async fn manual_waits_for_you_and_a_conflict_without_cards_is_settled_in_git() -> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let env = boot(&root).await?;
    let sid = env.launch(false, Some("Manual")).await?;
    env.wait(&sid, SessionStatus::Completed).await?;
    let change = env.change_set(&sid).await?.record.id;
    let status = env.status(&sid).await?;
    assert_eq!(status.undelivered_change_sets, Some(vec![change.clone()]));
    assert_eq!(status.waiting, Some(flow_contracts::DeliveryWaitInfo::You));
    assert!(records(&env, &sid).await?.is_empty());

    std::fs::write(env.ws.join("out.txt"), "theirs\n")?;
    git(&env.ws, &["add", "out.txt"])?;
    git(&env.ws, &["commit", "-q", "-m", "theirs"])?;
    let files = vec!["out.txt".to_owned()];
    assert_eq!(
        env.deliver(&sid).await?,
        DeliveryOutcome::Conflict { files }
    );
    let folder = env.folder("id");
    let uri = format!("/sessions/{sid}/folders/{folder}/bring-target");
    let brought = env.send(Method::POST, &uri, json!({})).await?;
    assert_eq!(
        brought,
        json!({"outcome": "conflict", "files": ["out.txt"]})
    );
    let s: Session = env.get(&format!("/sessions/{sid}")).await?;
    assert_eq!((s.status, s.cards.len()), (SessionStatus::Completed, 0));
    let branch = session_branch(&env, &sid).await?;
    let said = format!(
        "main conflicts with {branch} in out.txt. No step of this flow takes cards, so no card \
         was added. Settle it in Git on {branch}, then deliver again."
    );
    assert!(
        s.turns[0].activity.iter().any(|a| a.text == said),
        "{:?}",
        s.turns[0].activity
    );

    let settle = root.join("settle");
    git(
        &env.ws,
        &["worktree", "add", "-q", &settle.to_string_lossy(), &branch],
    )?;
    assert!(git(&settle, &["merge", "-q", "main"]).is_err());
    std::fs::write(settle.join("out.txt"), "settled\n")?;
    git(&settle, &["commit", "-q", "-am", "settled"])?;
    git(&env.ws, &["worktree", "remove", &settle.to_string_lossy()])?;
    assert!(matches!(
        env.deliver(&sid).await?,
        DeliveryOutcome::Delivered { .. }
    ));
    assert_eq!(git(&env.ws, &["show", "main:out.txt"])?, "settled");
    let kept = records(&env, &sid).await?;
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].change_sets, Some(vec![change]));
    env.d.shutdown().await;
    Ok(())
}

/// Acceptance 3, 4 and 7: while the step's review is open a click on Deliver is refused before
/// anything is logged or moved, and delivers after Approve; taken back, its change set shows
/// taken back and does not wait. A session stopped at its gate keeps its branch at a tidy-up
/// until it was delivered, and loses it after.
#[tokio::test]
async fn an_open_review_holds_the_delivery_and_a_stopped_session_is_tidied_once_delivered()
-> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let env = boot(&std::fs::canonicalize(tmp.path())?).await?;
    let sid = env.launch(true, Some("Manual")).await?;
    env.wait_gate(&sid).await?;
    let refs = || {
        git(
            &env.ws,
            &[
                "for-each-ref",
                "--format=%(refname) %(objectname)",
                "refs/heads",
            ],
        )
    };
    let before = refs()?;
    let s: Session = env.get(&format!("/sessions/{sid}")).await?;
    let (folder, step) = (env.folder("label"), &s.turns[0].title);
    let reason = format!("{folder} was not delivered: '{step}' waits for your review");
    let files = None;
    assert_eq!(
        env.deliver(&sid).await?,
        DeliveryOutcome::Refused { reason, files }
    );
    let started = |log: &[SessionEvent]| {
        (log.iter()).any(|e| matches!(e, SessionEvent::DeliveryStarted { .. }))
    };
    assert!(!started(&env.log(&sid).await?));
    assert_eq!(refs()?, before);
    let status = env.status(&sid).await?;
    assert!(matches!(
        status.waiting,
        Some(flow_contracts::DeliveryWaitInfo::Review { .. })
    ));

    env.decide_gate(&sid, "approve").await?;
    env.wait(&sid, SessionStatus::Completed).await?;
    assert!(matches!(
        env.deliver(&sid).await?,
        DeliveryOutcome::Delivered { .. }
    ));
    let change = env.change_set(&sid).await?;
    let delivery = change.delivery_id.clone().ok_or("not delivered")?;
    let uri = format!("/sessions/{sid}/deliveries/{delivery}/take-back");
    env.send(Method::POST, &uri, json!({})).await?;
    let back = env.change_set(&sid).await?;
    assert_eq!(
        (back.delivery_id, back.taken_back),
        (Some(delivery), Some(true))
    );
    let status = env.status(&sid).await?;
    assert_eq!(
        (status.waiting, status.undelivered_change_sets),
        (None, None)
    );

    let sid = env.launch(true, Some("Manual")).await?;
    env.decide_gate(&sid, "stop").await?;
    env.wait(&sid, SessionStatus::Stopped).await?;
    let branch = session_branch(&env, &sid).await?;
    let tidy = format!("/sessions/{sid}/folders/{}/tidy", env.folder("id"));
    assert_eq!(env.send(Method::POST, &tidy, json!({})).await?, json!([]));
    git(&env.ws, &["rev-parse", "--verify", &branch])?;
    assert!(matches!(
        env.deliver(&sid).await?,
        DeliveryOutcome::Delivered { .. }
    ));
    assert_eq!(
        env.send(Method::POST, &tidy, json!({})).await?,
        json!([branch])
    );
    assert!(git(&env.ws, &["rev-parse", "--verify", &branch]).is_err());
    env.d.shutdown().await;
    Ok(())
}
