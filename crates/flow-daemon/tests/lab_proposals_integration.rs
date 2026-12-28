#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! A person's answer to the coach's proposals, through the routes and never a CLI: accepting
//! writes the definition file through its own update path with a version naming the proposal, an
//! edited value is written and checked like a proposed one, refusing changes no byte, an undo puts
//! the value before back once; a target changed since, a target gone, control or hidden
//! characters, a model outside the catalog, a key-shaped prompt, a second click and a lab record
//! that cannot be written write nothing; a retry of a half-written accept completes it only with
//! the text written; a shipped agent becomes the user's file; the plugin off closes every route;
//! the list shows each accepted proposal's impact and changes nothing.

mod support;

use std::{
    collections::{BTreeMap, HashSet},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::Arc,
};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, header},
};
use flow_contracts::{
    AgentId, CliProviderDetector, HarnessDetection, HarnessId, LabReview, LoginState, PluginId,
    Proposal, Session, SessionId, WorkspacePaths,
    session_runtime::{EventFilter, EventPayload, SessionEvent},
    traits::EventStore,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon,
    agent_configs::agent_config_path,
    plugin_modules::prompt_lab::{proposals, store::LabStore},
    start_daemon_with_detector,
};
use serde_json::{Value, json};
use sqlx::{ConnectOptions, sqlite::SqliteConnectOptions};
use tempfile::TempDir;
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

fn code(b: &Value) -> &str {
    let refusal = b["plugin_refusal"]["code"].as_str().unwrap_or_default();
    b["fields"][0]["code"].as_str().unwrap_or(refusal)
}

struct Booted {
    d: RunningDaemon,
    tmp: PathBuf,
    ws: PathBuf,
    pid: String,
    agent: String,
}

impl Booted {
    async fn act(&self, id: &str, act: &str, body: Value) -> TestResult<(u16, Value)> {
        let uri = format!(
            "/api/modules/prompt_lab/proposals/{id}/{act}?project_id={}",
            self.pid
        );
        call(&self.d, Method::POST, &uri, body).await
    }

    async fn list(&self) -> TestResult<Value> {
        let uri = format!(
            "/api/modules/prompt_lab/proposals?project_id={}&session_id=ses_1",
            self.pid
        );
        let (s, b) = call(&self.d, Method::GET, &uri, Value::Null).await?;
        assert_eq!(s, 200, "{b}");
        Ok(b)
    }

    /// The agent's definition file as bytes.
    fn file(&self, agent: &str) -> TestResult<Vec<u8>> {
        let path = agent_config_path(&self.tmp.join("data"), &AgentId::new(agent));
        Ok(std::fs::read(path)?)
    }

    fn field(&self, agent: &str, key: &str) -> TestResult<Value> {
        Ok(serde_json::from_slice::<Value>(&self.file(agent)?)?[key].clone())
    }

    /// The agent's versions, newest first.
    async fn versions(&self, agent: &str) -> TestResult<Vec<Value>> {
        let uri = format!("/api/agents/{agent}/versions");
        let (s, b) = call(&self.d, Method::GET, &uri, Value::Null).await?;
        assert_eq!(s, 200, "{b}");
        Ok(b.as_array().cloned().unwrap_or_default())
    }

    /// One finished review of session `ses_1` keeping these pending proposals:
    /// `(id, target, before, proposed)`.
    async fn propose(
        &self,
        review: &str,
        rows: &[(&str, Value, Option<&str>, &str)],
    ) -> TestResult {
        let store = LabStore::of(&self.ws, &PluginId::new("prompt-lab")).ok_or("store")?;
        let mut r: LabReview = serde_json::from_value(json!({"review_id": review,
            "source": {"kind": "session", "session_id": "ses_1"}, "agent_id": "agt_coach",
            "status": "running", "run_id": "run_rev", "proposals": 0, "requested_at_utc_ms": 1}))?;
        let failed = |e: flow_daemon::Spec002ApiError| e.0.detail;
        proposals::save_review(&store, &r, &HashSet::new())
            .await
            .map_err(failed)?;
        let mut kept = Vec::new();
        for (id, target, before, proposed) in rows {
            kept.push(serde_json::from_value::<Proposal>(
                json!({"proposal_id": id,
                "review_id": review, "target": target, "before": before, "proposed": proposed,
                "diff": "", "reason": "Two runs ran out of time.", "author_agent_id": "agt_coach",
                "evidence": {"kind": "session", "session_id": "ses_1", "run_ids": []},
                "status": "pending", "created_at_utc_ms": 3}),
            )?);
        }
        r.status = flow_contracts::LabReviewStatus::Succeeded;
        r.finished_at_utc_ms = Some(2);
        proposals::finish_review(&store, &r, &kept, &HashSet::new())
            .await
            .map_err(failed)?;
        Ok(())
    }

    /// The statuses `ProposalSettled` logged in session `ses_1`, in order.
    async fn settled(&self) -> TestResult<Vec<String>> {
        let ws = self.d.state().workspaces.open(&self.ws).await?;
        let filter = EventFilter {
            session_id: Some(SessionId::new("ses_1")),
            run_id: None,
        };
        let events = ws.db().event_store().replay(&filter, 0, 100).await?;
        let mut out = Vec::new();
        for e in &events {
            if let EventPayload::Session(SessionEvent::ProposalSettled { status, .. }) = &e.payload
            {
                out.push(
                    serde_json::to_value(status)?
                        .as_str()
                        .unwrap_or_default()
                        .to_owned(),
                );
            }
        }
        Ok(out)
    }
}

/// A daemon whose fake `claude` only logs a start (none may happen), the prompt-lab plugin on in
/// a project, a saved agent and a finished session `ses_1` of that project.
async fn boot(tmp: &Path) -> TestResult<Booted> {
    let bin = tmp.join("claude");
    let script = format!(
        "#!/bin/sh\necho start >> '{}'\n",
        tmp.join("cli.log").display()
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
    let (s, b) = call(&d, Method::POST, "/api/plugins/install", install).await?;
    assert_eq!(s, 201, "{b}");
    let ws = tmp.join("ws");
    std::fs::create_dir_all(&ws)?;
    let ws = std::fs::canonicalize(ws)?;
    let project = json!({"name": "p", "description": "", "root_path": ws});
    let (_, p) = call(&d, Method::POST, "/api/projects", project).await?;
    let b = Booted {
        pid: p["id"].as_str().unwrap_or_default().to_owned(),
        agent: String::new(),
        tmp: tmp.to_path_buf(),
        ws,
        d,
    };
    set_on(&b, true).await?;
    let tools =
        json!({"read": true, "edit": false, "shell": false, "web": false, "library_item_ids": []});
    let agent = json!({"name": "Fixer", "role": "Engineer", "output_contract": {"kind": "any"},
        "runtime": {"runtime_kind": "cli_harness", "provider": "ClaudeCode", "model": "claude-sonnet-4-6",
            "system_prompt": "Be careful.", "main_prompt": "Fix it.", "tools": tools},
        "budgets": {"timeout_secs": 60}});
    let (s, a) = call(&b.d, Method::POST, "/api/agents", agent).await?;
    assert_eq!(s, 201, "{a}");
    let session: Session = serde_json::from_value(json!({
        "id": "ses_1", "project_id": null, "project_name": "p", "title": "t", "brief": "b", "status": "Completed",
        "yolo_enabled": false, "delivered_round": 0, "current_round": 0, "delivery_policy": "Manual",
        "commit_author_mode": "KeepAgentName", "active_turn_id": null, "linked_run_id": null,
        "turns": [], "cards": [], "timeline": [], "assets": [], "created_at_utc_ms": 1, "updated_at_utc_ms": 2
    }))?;
    let store = b.d.state().workspaces.open(&b.ws).await?;
    store.db().create_session(&session).await?;
    Ok(Booted {
        agent: a["id"].as_str().unwrap_or_default().to_owned(),
        ..b
    })
}

async fn set_on(b: &Booted, enabled: bool) -> TestResult {
    let body = json!({"scope": {"kind": "project", "workspace": b.ws}, "enabled": enabled});
    let (s, r) = call(
        &b.d,
        Method::PUT,
        "/api/plugins/prompt-lab/enablement",
        body,
    )
    .await?;
    assert_eq!(s, 204, "{r}");
    Ok(())
}

/// Work runs of `agent` in session `ses_1`, started at each of `at`; every second one's output
/// was refused by its check.
async fn runs(b: &Booted, agent: &str, at: &[i64]) -> TestResult {
    let store = b.d.state().workspaces.open(&b.ws).await?;
    for (i, at) in at.iter().enumerate() {
        let checks = if i % 2 == 1 {
            r#"[{"passed": false}]"#
        } else {
            "[]"
        };
        sqlx::query(
            "INSERT INTO invocations (id, run_id, node_id, agent_id, started_at_utc_ms, session_id, \
             succeeded, output_validation_json) VALUES (?1, 'run_1', 'build', ?2, ?3, 'ses_1', 1, ?4)",
        )
        .bind(format!("inv_{i}"))
        .bind(agent)
        .bind(at)
        .bind(checks)
        .execute(store.db().pool())
        .await?;
    }
    Ok(())
}

/// Every file under `dir` with its bytes, SQLite's shared-memory index left out.
fn files(dir: &Path) -> TestResult<BTreeMap<PathBuf, Vec<u8>>> {
    let (mut out, mut dirs) = (BTreeMap::new(), vec![dir.to_path_buf()]);
    while let Some(d) = dirs.pop() {
        for e in std::fs::read_dir(&d)? {
            let p = e?.path();
            if p.is_dir() {
                dirs.push(p);
            } else if !p.to_string_lossy().ends_with("-shm") {
                out.insert(p.clone(), std::fs::read(&p)?);
            }
        }
    }
    Ok(out)
}

/// Runs `sql` on the lab's file directly, as another program or a newer build would.
async fn on_lab(b: &Booted, sql: &'static str) -> TestResult {
    let dir = WorkspacePaths::of(&b.ws).plugin_data_dir("prompt-lab");
    let opts = SqliteConnectOptions::new().filename(dir.ok_or("dir")?.join("lab.db"));
    sqlx::query(sql).execute(&mut opts.connect().await?).await?;
    Ok(())
}

fn target(kind: &str, agent: &str) -> Value {
    json!({"kind": kind, "agent_id": agent})
}

#[tokio::test]
async fn accept_edit_refuse_and_undo_write_only_through_the_definition_path() -> TestResult {
    let tmp = TempDir::new()?;
    let b = boot(tmp.path()).await?;
    let a = b.agent.as_str();
    let limit = json!({"kind": "limit", "limit": {"kind": "agent_timeout_secs", "agent_id": a}});
    let rows = [
        (
            "prp_sys",
            target("agent_system_prompt", a),
            Some("Be careful."),
            "Be careful and brief.",
        ),
        (
            "prp_main",
            target("agent_main_prompt", a),
            Some("Fix it."),
            "Fix it now.",
        ),
        ("prp_limit", limit, Some("60"), "120"),
    ];
    b.propose("rev_1", &rows).await?;
    // One run of the agent in the session long before the acceptance, one long after it.
    runs(&b, a, &[10, i64::MAX / 2]).await?;

    let (s, p) = b.act("prp_sys", "accept", json!({})).await?;
    assert_eq!((s, p["status"].as_str()), (200, Some("accepted")), "{p}");
    assert_eq!(b.field(a, "system_prompt")?, "Be careful and brief.");
    let v = b.versions(a).await?;
    let origin = json!({"kind": "accepted_proposal", "proposal_id": "prp_sys"});
    assert_eq!(
        (&v[0]["origin"], &v[0]["revision"]),
        (&origin, &p["produced_revision"])
    );

    // Edited, then accepted: the person's own value is written and the status says so.
    let edit = json!({"edited_value": "Fix it today."});
    let (s, p) = b.act("prp_main", "accept", edit).await?;
    assert_eq!(
        (s, p["status"].as_str()),
        (200, Some("accepted_after_edit")),
        "{p}"
    );
    assert_eq!(
        (&p["applied"], b.field(a, "main_prompt")?),
        (&json!("Fix it today."), json!("Fix it today."))
    );

    // Refused: the definition keeps every byte, and a refused proposal cannot be accepted.
    let before = b.file(a)?;
    let (s, p) = b.act("prp_limit", "refuse", json!({})).await?;
    assert_eq!((s, p["status"].as_str()), (200, Some("refused")), "{p}");
    assert_eq!(b.file(a)?, before);
    let (s, p) = b.act("prp_limit", "accept", json!({})).await?;
    assert_eq!((s, code(&p)), (409, "already_settled"), "{p}");

    // The list: an accepted proposal with its runs before and after, counted apart.
    let list = b.list().await?;
    let views = list["proposals"].as_array().cloned().unwrap_or_default();
    let view = |id: &str| {
        views
            .iter()
            .find(|v| v["proposal"]["proposal_id"] == id)
            .cloned()
    };
    let impact = view("prp_sys").ok_or("listed")?["impact"].clone();
    assert_eq!(
        (&impact["before"]["runs"], &impact["after"]["runs"]),
        (&json!(1), &json!(1)),
        "{list}"
    );
    assert_eq!(impact["after"]["succeeded"], 1);
    let refused = (
        &impact["before"]["outputs_refused"],
        &impact["after"]["outputs_refused"],
    );
    assert_eq!(refused, (&json!(0), &json!(1)), "{impact}");
    assert!(impact["min_runs_threshold"].as_u64() > Some(0), "{impact}");
    assert!(
        impact.get("runs_around").is_none(),
        "a prompt's own runs: {impact}"
    );
    assert!(view("prp_limit").ok_or("listed")?["impact"].is_null());

    // Undo: the value before comes back as a new version, once.
    let (s, p) = b.act("prp_sys", "undo", json!({})).await?;
    assert_eq!((s, p["status"].as_str()), (200, Some("undone")), "{p}");
    assert_eq!(b.field(a, "system_prompt")?, "Be careful.");
    let v = b.versions(a).await?;
    assert_eq!(
        (&v[0]["origin"]["kind"], &v[0]["revision"]),
        (&json!("restore"), &p["undo_revision"])
    );
    let (s, p) = b.act("prp_sys", "undo", json!({})).await?;
    assert_eq!((s, code(&p)), (409, "not_accepted"), "{p}");

    // Each move is logged in the reviewed session after its write; no CLI started.
    let logged = b.settled().await?;
    assert_eq!(
        logged,
        ["accepted", "accepted_after_edit", "refused", "undone"]
    );
    assert!(!tmp.path().join("cli.log").exists());
    Ok(())
}

#[tokio::test]
async fn a_changed_or_missing_target_and_a_value_that_may_not_be_written_change_nothing()
-> TestResult {
    let tmp = TempDir::new()?;
    let b = boot(tmp.path()).await?;
    let a = b.agent.as_str();
    let rows = [
        (
            "prp_old",
            target("agent_system_prompt", a),
            Some("An older prompt."),
            "New.",
        ),
        (
            "prp_gone",
            target("agent_system_prompt", "agt_gone"),
            Some("Be careful."),
            "New.",
        ),
        (
            "prp_a",
            target("agent_main_prompt", a),
            Some("Fix it."),
            "Fix it, A.",
        ),
        (
            "prp_b",
            target("agent_main_prompt", a),
            Some("Fix it, A."),
            "Fix it, B.",
        ),
        (
            "prp_model",
            target("agent_model", a),
            Some("claude-sonnet-4-6"),
            "claude-nope-9",
        ),
        (
            "prp_bell",
            target("agent_system_prompt", a),
            Some("Be careful."),
            "Be \u{7}careful.",
        ),
        (
            "prp_zw",
            target("agent_system_prompt", a),
            Some("Be careful."),
            "Be care\u{200b}ful.",
        ),
    ];
    b.propose("rev_1", &rows).await?;
    let before = b.file(a)?;
    let key = "sk-ant-api03-abcdefghijklmnopqrstuvwxyz0123456789FAKEKEY";
    let hidden = ["\u{200b}", "\u{e0041}", "\u{feff}", "\u{2028}", "\u{202e}"]
        .map(|c| json!({"edited_value": format!("Be {c}careful.")}));
    let hidden = hidden.map(|body| ("prp_bell", body, 422, "edited_value", "hidden_character"));
    let refused = [
        ("prp_old", json!({}), 409, "target", "target_changed"),
        ("prp_gone", json!({}), 409, "target", "target_changed"),
        ("prp_bell", json!({}), 422, "proposed", "control_characters"),
        ("prp_zw", json!({}), 422, "proposed", "hidden_character"),
        ("prp_model", json!({}), 422, "proposed", "not_in_catalog"),
        (
            "prp_model",
            json!({"edited_value": "-rf"}),
            422,
            "edited_value",
            "unsafe_id",
        ),
        (
            "prp_a",
            json!({"edited_value": format!("Fix it. {key}")}),
            422,
            "edited_value",
            "forbidden_secret",
        ),
    ];
    for (id, body, status, field, want) in refused.into_iter().chain(hidden) {
        let (s, r) = b.act(id, "accept", body).await?;
        assert_eq!(
            (s, r["fields"][0]["field"].as_str(), code(&r)),
            (status, Some(field), want),
            "{id}: {r}"
        );
        assert!(!r.to_string().contains(key), "the key is echoed: {r}");
        assert_eq!(b.file(a)?, before, "{id} wrote");
        if want == "hidden_character" {
            let said = "The text holds a hidden character that the comparison does not show. Remove it and try again.";
            assert_eq!(r["detail"], said, "{r}");
        }
    }
    let list = b.list().await?;
    let pending = |v: &&Value| v["proposal"]["status"] == "pending";
    let all = list["proposals"].as_array().cloned().unwrap_or_default();
    assert_eq!(all.iter().filter(pending).count(), rows.len(), "{list}");

    // An edited model the catalog lists is written; an undo after a later change is refused.
    let (s, p) = b
        .act(
            "prp_model",
            "accept",
            json!({"edited_value": "claude-opus-4-6"}),
        )
        .await?;
    assert_eq!(
        (s, p["status"].as_str()),
        (200, Some("accepted_after_edit")),
        "{p}"
    );
    assert_eq!(b.field(a, "model")?, "claude-opus-4-6");
    assert_eq!(b.act("prp_a", "accept", json!({})).await?.0, 200);
    assert_eq!(b.act("prp_b", "accept", json!({})).await?.0, 200);
    let before = b.file(a)?;
    let (s, r) = b.act("prp_a", "undo", json!({})).await?;
    assert_eq!((s, code(&r)), (409, "target_changed"), "{r}");
    assert_eq!(b.file(a)?, before);
    assert!(!tmp.path().join("cli.log").exists());
    Ok(())
}

#[tokio::test]
async fn a_shipped_agent_is_kept_as_the_users_file_and_undo_writes_the_shipped_value_back()
-> TestResult {
    let tmp = TempDir::new()?;
    let b = boot(tmp.path()).await?;
    let a = "agt_starter_writer";
    let (s, shipped) = call(&b.d, Method::GET, &format!("/api/agents/{a}"), Value::Null).await?;
    assert_eq!(s, 200, "{shipped}");
    let effort = shipped["runtime"]["effort"]
        .as_str()
        .ok_or("effort")?
        .to_owned();
    let path = agent_config_path(&tmp.path().join("data"), &AgentId::new(a));
    assert!(!path.exists(), "a shipped agent has no user file yet");
    b.propose(
        "rev_1",
        &[(
            "prp_effort",
            target("agent_effort", a),
            Some(&effort),
            "max",
        )],
    )
    .await?;
    // The catalog lists no "max" for this agent's model.
    let (s, r) = b.act("prp_effort", "accept", json!({})).await?;
    assert_eq!((s, code(&r)), (422, "not_in_catalog"), "{r}");
    assert!(!path.exists());

    let (s, p) = b
        .act("prp_effort", "accept", json!({"edited_value": "low"}))
        .await?;
    assert_eq!(
        (s, p["status"].as_str()),
        (200, Some("accepted_after_edit")),
        "{p}"
    );
    assert_eq!(b.field(a, "effort")?, "low");
    let v = b.versions(a).await?;
    let kinds: Vec<_> = v.iter().map(|v| v["origin"]["kind"].clone()).collect();
    assert_eq!(kinds, [json!("accepted_proposal"), json!("original")]);

    let (s, p) = b.act("prp_effort", "undo", json!({})).await?;
    assert_eq!((s, p["status"].as_str()), (200, Some("undone")), "{p}");
    assert_eq!(
        b.field(a, "effort")?,
        effort.as_str(),
        "the user file holds the shipped value"
    );
    Ok(())
}

#[tokio::test]
async fn of_two_accepts_one_wins_the_list_changes_nothing_and_the_plugin_off_closes_the_routes()
-> TestResult {
    let tmp = TempDir::new()?;
    let b = boot(tmp.path()).await?;
    let a = b.agent.as_str();
    let rows = [
        (
            "prp_1",
            target("agent_main_prompt", a),
            Some("Fix it."),
            "Fix it now.",
        ),
        (
            "prp_2",
            target("agent_system_prompt", a),
            Some("Be careful."),
            "Be brief.",
        ),
    ];
    b.propose("rev_1", &rows).await?;
    runs(&b, a, &[10]).await?;
    let revisions = b.versions(a).await?.len();
    let (one, two) = tokio::join!(
        b.act("prp_1", "accept", json!({})),
        b.act("prp_1", "accept", json!({}))
    );
    let mut answers = [one?, two?];
    answers.sort_by_key(|r| r.0);
    assert_eq!(
        (answers[0].0, answers[1].0, code(&answers[1].1)),
        (200, 409, "already_settled")
    );
    assert_eq!(b.versions(a).await?.len(), revisions + 1, "one write");

    // The list reads the impact and writes nothing, anywhere.
    let before = files(tmp.path())?;
    let all = format!("/api/modules/prompt_lab/proposals?project_id={}", b.pid);
    assert_eq!(call(&b.d, Method::GET, &all, Value::Null).await?.0, 200);
    assert!(b.list().await?["proposals"][1]["impact"].is_object());
    assert_eq!(files(tmp.path())?, before);

    set_on(&b, false).await?;
    let file = b.file(a)?;
    for (id, act) in [("prp_2", "accept"), ("prp_2", "refuse"), ("prp_1", "undo")] {
        let (s, r) = b.act(id, act, json!({})).await?;
        assert_eq!((s, code(&r)), (404, "plugin_not_enabled"), "{act}: {r}");
    }
    let uri = format!("/api/modules/prompt_lab/proposals?project_id={}", b.pid);
    assert_eq!(call(&b.d, Method::GET, &uri, Value::Null).await?.0, 404);
    assert_eq!(b.file(a)?, file);
    assert!(!tmp.path().join("cli.log").exists());
    Ok(())
}

#[tokio::test]
async fn a_record_that_cannot_be_written_changes_nothing_and_a_retry_completes_only_what_was_written()
-> TestResult {
    let tmp = TempDir::new()?;
    let b = boot(tmp.path()).await?;
    let a = b.agent.as_str();
    let rows = [
        (
            "prp_main",
            target("agent_main_prompt", a),
            Some("Fix it."),
            "Fix it now.",
        ),
        (
            "prp_sys",
            target("agent_system_prompt", a),
            Some("Be careful."),
            "Be brief.",
        ),
    ];
    b.propose("rev_1", &rows).await?;
    assert_eq!(b.act("prp_main", "accept", json!({})).await?.0, 200);
    let (file, revisions) = (b.file(a)?, b.versions(a).await?.len());

    // A newer build's lab file: neither an accept nor an undo touches the definition.
    on_lab(&b, "PRAGMA user_version = 99").await?;
    for (id, act) in [("prp_sys", "accept"), ("prp_main", "undo")] {
        let (s, r) = b.act(id, act, json!({})).await?;
        assert_eq!(s, 409, "{act}: {r}");
        assert_eq!(b.file(a)?, file, "{act} wrote");
    }
    assert_eq!(b.versions(a).await?.len(), revisions);

    // Written but not recorded: a retry with another text is refused, the text written completes it.
    on_lab(&b, "PRAGMA user_version = 1").await?;
    on_lab(
        &b,
        "UPDATE proposals SET json = json_set(json, '$.status', 'pending') WHERE k = 'prp_main'",
    )
    .await?;
    let other = json!({"edited_value": "Fix it later."});
    let (s, r) = b.act("prp_main", "accept", other).await?;
    assert_eq!((s, code(&r)), (409, "already_applied"), "{r}");
    let (s, p) = b.act("prp_main", "accept", json!({})).await?;
    assert_eq!((s, p["status"].as_str()), (200, Some("accepted")), "{p}");
    assert_eq!(
        (b.file(a)?, b.versions(a).await?.len()),
        (file, revisions),
        "no second write"
    );

    // An undo written but not recorded completes from the restore, with no second write.
    assert_eq!(b.act("prp_main", "undo", json!({})).await?.0, 200);
    let (file, revisions) = (b.file(a)?, b.versions(a).await?.len());
    on_lab(
        &b,
        "UPDATE proposals SET json = json_set(json, '$.status', 'accepted') WHERE k = 'prp_main'",
    )
    .await?;
    let (s, p) = b.act("prp_main", "undo", json!({})).await?;
    assert_eq!((s, p["status"].as_str()), (200, Some("undone")), "{p}");
    assert_eq!((b.file(a)?, b.versions(a).await?.len()), (file, revisions));

    // The list draws each diff again from the values, never the one stored.
    on_lab(
        &b,
        "UPDATE proposals SET json = json_set(json, '$.diff', 'forged') WHERE k = 'prp_sys'",
    )
    .await?;
    let list = b.list().await?;
    let all = list["proposals"].as_array().cloned().unwrap_or_default();
    let sys = all
        .iter()
        .find(|v| v["proposal"]["proposal_id"] == "prp_sys");
    let diff = sys.ok_or("listed")?["proposal"]["diff"]
        .as_str()
        .unwrap_or_default();
    assert!(diff.contains("+Be brief."), "{diff}");
    Ok(())
}
