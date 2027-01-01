#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! Integration tests for EPC-008 FTR-RESULTS (`RESULTS-02`): linked-folder `junit_report_path`
//! persistence/validation and end-to-end card/integration `check_command` test results routes.

mod support;

use std::path::Path;

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{ApiErrorEnvelope, LinkedFolder, Project, TestResultsResponse};
use flow_daemon::{DaemonConfig, RunningDaemon};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

async fn send_raw(
    d: &RunningDaemon,
    m: Method,
    uri: &str,
    body: Option<Value>,
) -> TestResult<(StatusCode, Value)> {
    let builder = Request::builder()
        .method(m)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin());
    let req = match body {
        Some(v) => builder
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(serde_json::to_vec(&v)?))?,
        None => builder.body(Body::empty())?,
    };
    let resp = d.router().oneshot(req).await?;
    let (status, bytes) = (resp.status(), to_bytes(resp.into_body(), 16 << 20).await?);
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

/// The Standard product team's earlier shape, kept as a fixture
/// (`tests/fixtures/flows/standard-team-v8.json`): Spec with an Architect and a checker, a Review
/// step and a round Integration, for the engine features the shipped team no longer uses.
const TEAM_V8: &str = "flw_team_v8";

/// Saves [`TEAM_V8`] on `d` as a created flow, compiled from its fixture file.
async fn post_team_v8(d: &RunningDaemon) -> TestResult {
    use flow_contracts::{FlowConfigFile, FlowEngineBackend as _};
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/flows/standard-team-v8.json");
    let config: FlowConfigFile = serde_json::from_str(&std::fs::read_to_string(path)?)?;
    let graph = flow_engine::TurnRoundFlowEngine.compile_config_to_graph(&config)?;
    let body = serde_json::to_value(graph)?;
    let (status, answer) = send_raw(d, Method::POST, "/api/flows", Some(body)).await?;
    if !status.is_success() {
        return Err(format!("saving {TEAM_V8}: {status} {answer}").into());
    }
    Ok(())
}

#[tokio::test]
async fn junit_report_path_persists_and_rejects_unsafe_or_secret_values() -> TestResult {
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let ws = root.join("ws");
    std::fs::create_dir_all(&ws)?;

    let cfg = DaemonConfig {
        data_dir: root.join("data"),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d = support::start_daemon_without_clis(support::accepted(cfg)).await?;

    let outcome = async {
        let (st, proj_val) = send_raw(
            &d,
            Method::POST,
            "/api/projects",
            Some(json!({"name": "ResultsProj", "description": "", "root_path": ws})),
        )
        .await?;
        assert_eq!(st, StatusCode::CREATED);
        let proj: Project = serde_json::from_value(proj_val)?;
        let fid = proj.linked_folders[0].id.clone();

        // PUT /api/projects/{id}/folders/{fid} trims and persists junit_report_path.
        let (st, put_val) = send_raw(
            &d,
            Method::PUT,
            &format!("/api/projects/{}/folders/{fid}", proj.id),
            Some(json!({
                "id": fid,
                "path": ws,
                "label": "Project Root",
                "is_primary_output": true,
                "access": "ReadWrite",
                "description": "",
                "check_command": "cargo test",
                "junit_report_path": "  target/junit.xml  "
            })),
        )
        .await?;
        assert_eq!(st, StatusCode::OK, "{put_val}");
        let folder: LinkedFolder = serde_json::from_value(put_val)?;
        assert_eq!(
            folder.junit_report_path.as_deref(),
            Some("target/junit.xml")
        );

        let (st, fetched_val) =
            send_raw(&d, Method::GET, &format!("/api/projects/{}", proj.id), None).await?;
        assert_eq!(st, StatusCode::OK);
        let fetched: Project = serde_json::from_value(fetched_val)?;
        assert_eq!(
            fetched.linked_folders[0].junit_report_path.as_deref(),
            Some("target/junit.xml")
        );

        // PATCH /api/projects/{id} updates linked_folders junit_report_path.
        let (st, patch_val) = send_raw(
            &d,
            Method::PATCH,
            &format!("/api/projects/{}", proj.id),
            Some(json!({
                "linked_folders": [{
                    "id": fid,
                    "path": ws,
                    "label": "Project Root",
                    "is_primary_output": true,
                    "access": "ReadWrite",
                    "description": "",
                    "check_command": "cargo test",
                    "junit_report_path": "reports/ci/junit.xml"
                }]
            })),
        )
        .await?;
        assert_eq!(st, StatusCode::OK, "{patch_val}");
        let patched: Project = serde_json::from_value(patch_val)?;
        assert_eq!(
            patched.linked_folders[0].junit_report_path.as_deref(),
            Some("reports/ci/junit.xml")
        );

        // Unsafe relative paths and forbidden segments return 422 invalid_junit_report_path.
        for bad in [
            "../outside.xml",
            "/abs/junit.xml",
            ".git/junit.xml",
            "sub/.PROMETHEON/junit.xml",
        ] {
            let (st, err_val) = send_raw(
                &d,
                Method::PUT,
                &format!("/api/projects/{}/folders/{fid}", proj.id),
                Some(json!({
                    "id": fid,
                    "path": ws,
                    "label": "Project Root",
                    "is_primary_output": true,
                    "access": "ReadWrite",
                    "description": "",
                    "junit_report_path": bad
                })),
            )
            .await?;
            assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY, "{bad}: {err_val}");
            let env: ApiErrorEnvelope = serde_json::from_value(err_val)?;
            assert!(
                env.fields.iter().any(
                    |f| f.field == "junit_report_path" && f.code == "invalid_junit_report_path"
                ),
                "{bad}: {:?}",
                env.fields
            );
        }

        // Secret-shaped junit_report_path is rejected with 422 secret_detected (HC2).
        let (st, sec_val) = send_raw(
            &d,
            Method::PUT,
            &format!("/api/projects/{}/folders/{fid}", proj.id),
            Some(json!({
                "id": fid,
                "path": ws,
                "label": "Project Root",
                "is_primary_output": true,
                "access": "ReadWrite",
                "description": "",
                "junit_report_path": "reports/sk-ant-a1a1a1a1a1a1a1a1a1a1a1a1.xml"
            })),
        )
        .await?;
        assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY, "{sec_val}");
        let sec_env: ApiErrorEnvelope = serde_json::from_value(sec_val)?;
        assert!(
            sec_env
                .fields
                .iter()
                .any(|f| f.field == "junit_report_path" && f.code == "secret_detected"),
            "{:?}",
            sec_env.fields
        );

        // Unknown IDs return 404 on all three read-only GET test-results routes.
        for uri in [
            "/api/cards/crd_missing/test-results",
            "/api/sessions/ses_missing/cards/crd_missing/test-results",
            "/api/sessions/ses_missing/test-results",
        ] {
            let (st, _) = send_raw(&d, Method::GET, uri, None).await?;
            assert_eq!(st, StatusCode::NOT_FOUND, "{uri}");
        }

        Ok::<(), Box<dyn std::error::Error>>(())
    }
    .await;

    d.shutdown().await;
    outcome
}

#[cfg(unix)]
#[tokio::test]
async fn card_and_integration_check_commands_persist_and_serve_test_results() -> TestResult {
    use std::{
        os::unix::fs::PermissionsExt,
        path::PathBuf,
        sync::Arc,
        time::{Duration, Instant},
    };

    use async_trait::async_trait;
    use flow_contracts::{
        CardKind, CliProviderDetector, DeliveryPolicy, GateDecision, HarnessDetection, HarnessId,
        LoginState, Session, SessionStatus, TestCaseState, TestRunnerFormat,
    };
    use flow_daemon::WorkspaceLookup;

    struct FakeTeam(PathBuf);
    #[async_trait]
    impl CliProviderDetector for FakeTeam {
        async fn detect(&self) -> Vec<HarnessDetection> {
            [("ClaudeCode", "claude"), ("Codex", "codex")]
                .into_iter()
                .map(|(id, bin)| HarnessDetection {
                    harness_id: HarnessId::new(id),
                    installed: true,
                    version: Some("1.0.0-fake".to_owned()),
                    resolved_path: Some(self.0.join(bin)),
                    login: LoginState::SignedIn,
                    checked_versions: None,
                    checked_version_notice: None,
                })
                .collect()
        }
    }

    fn git(dir: &Path, args: &[&str]) -> TestResult {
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
        Ok(())
    }

    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (bin, ws) = (root.join("bin"), root.join("ws"));
    std::fs::create_dir_all(&bin)?;
    std::fs::create_dir_all(&ws)?;
    let fake = std::fs::canonicalize(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/fake-standard-team.mjs"),
    )?;
    for binary in ["claude", "codex"] {
        let script = format!("#!/bin/sh\nexec node '{}' \"$@\"\n", fake.display());
        std::fs::write(bin.join(binary), script)?;
        std::fs::set_permissions(bin.join(binary), std::fs::Permissions::from_mode(0o755))?;
    }
    git(&ws, &["init", "-q", "-b", "main"])?;
    std::fs::write(ws.join(".gitignore"), "target/\n")?;
    std::fs::write(ws.join("README.md"), "# Notes\n")?;
    git(&ws, &["add", "-A"])?;
    git(&ws, &["commit", "-q", "-m", "init"])?;

    let cfg = DaemonConfig {
        data_dir: root.join("data"),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d =
        flow_daemon::start_daemon_with_detector(support::accepted(cfg), Arc::new(FakeTeam(bin)))
            .await?;
    // A round Integration runs the integration check: the team's earlier shape has one.
    post_team_v8(&d).await?;

    let outcome = async {
        let (st, proj_val) = send_raw(
            &d,
            Method::POST,
            "/api/projects",
            Some(json!({"name": "Notes", "description": "", "root_path": ws})),
        )
        .await?;
        assert_eq!(st, StatusCode::CREATED);
        let proj: Project = serde_json::from_value(proj_val)?;
        let fid = proj.linked_folders[0].id.clone();

        let check_cmd = concat!(
            "mkdir -p target && cat > target/junit.xml <<'EOF'\n",
            "<testsuite tests=\"2\">\n",
            "  <testcase classname=\"suite\" name=\"passes\" time=\"0.01\"/>\n",
            "  <testcase classname=\"suite\" name=\"skips\" time=\"0.00\"><skipped/></testcase>\n",
            "</testsuite>\n",
            "EOF"
        );
        let (st, _) = send_raw(
            &d,
            Method::PUT,
            &format!("/api/projects/{}/folders/{fid}", proj.id),
            Some(json!({
                "id": fid,
                "path": ws,
                "label": "Project Root",
                "is_primary_output": true,
                "access": "ReadWrite",
                "description": "",
                "check_command": check_cmd,
                "junit_report_path": "target/junit.xml"
            })),
        )
        .await?;
        assert_eq!(st, StatusCode::OK);

        let (st, created) = send_raw(
            &d,
            Method::POST,
            "/api/sessions",
            Some(json!({
                "project_id": proj.id,
                "flow_id": TEAM_V8,
                "title": "Test Results Run",
                "brief": "A notes app.",
                "yolo_enabled": false,
                "delivery_policy": DeliveryPolicy::AfterEachRoundIntegration,
                "turns": [],
                "cards_by": "user"
            })),
        )
        .await?;
        assert_eq!(st, StatusCode::CREATED, "{created}");
        let sid = created["id"].as_str().ok_or("no session id")?.to_owned();

        let (st, _) = send_raw(
            &d,
            Method::POST,
            &format!("/api/sessions/{sid}/cards"),
            Some(json!({
                "code": "A",
                "title": "Card A",
                "brief": "Build it.",
                "acceptance_criteria": "It works.",
                "column": "Backlog",
                "tags": ["backend"],
                "depends_on_codes": []
            })),
        )
        .await?;
        assert_eq!(st, StatusCode::CREATED);

        // Wait for card A to finish build/QA and reach HumanReview gate.
        let wait = Duration::from_secs(90);
        let start = Instant::now();
        let (card_a_id, gate) = loop {
            let (_, s_val) =
                send_raw(&d, Method::GET, &format!("/api/sessions/{sid}"), None).await?;
            let s: Session = serde_json::from_value(s_val)?;
            let WorkspaceLookup::Open(store) = d.state().workspaces.lookup(&ws).await? else {
                return Err("workspace store not open".into());
            };
            if let Some(card_a) = s.cards.iter().find(|c| c.code == "A")
                && let Some(g) = store
                    .db()
                    .list_gates(Some(&s.id))
                    .await?
                    .into_iter()
                    .filter_map(|(g, open)| open.then_some(g))
                    .find(|o| o.card_id.as_ref() == Some(&card_a.id))
            {
                break (card_a.id.clone(), g);
            }
            assert!(
                start.elapsed() < wait,
                "timed out waiting for card A review gate"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        };

        let (st1, by_card_val) = send_raw(
            &d,
            Method::GET,
            &format!("/api/cards/{card_a_id}/test-results"),
            None,
        )
        .await?;
        assert_eq!(st1, StatusCode::OK, "{by_card_val}");
        let by_card: TestResultsResponse = serde_json::from_value(by_card_val)?;

        let (st2, by_ses_card_val) = send_raw(
            &d,
            Method::GET,
            &format!("/api/sessions/{sid}/cards/{card_a_id}/test-results"),
            None,
        )
        .await?;
        assert_eq!(st2, StatusCode::OK, "{by_ses_card_val}");
        let by_ses_card: TestResultsResponse = serde_json::from_value(by_ses_card_val)?;
        assert_eq!(by_card, by_ses_card);
        assert_eq!(
            by_card.runs.len(),
            1,
            "expected exactly 1 card A check_command run before review approval: {:?}",
            by_card.runs
        );
        assert_eq!(
            by_card.runs[0].runner_format,
            Some(TestRunnerFormat::JunitXml)
        );
        assert!(by_card.runs[0].passed && by_card.runs[0].parsed);
        assert_eq!(by_card.runs[0].entries.len(), 2);
        assert_eq!(by_card.runs[0].entries[0].state, TestCaseState::Passed);
        assert_eq!(by_card.runs[0].raw_output, None);

        // Approve card A so 5 Integration runs its check_command and session completes.
        let (st, _) = send_raw(
            &d,
            Method::POST,
            &format!("/api/sessions/{sid}/gates/{}/decide", gate.gate_id),
            Some(json!({
                "expected_version": gate.version,
                "decision": GateDecision::Approve
            })),
        )
        .await?;
        assert_eq!(st, StatusCode::ACCEPTED);

        let int_card_id = loop {
            let (_, s_val) =
                send_raw(&d, Method::GET, &format!("/api/sessions/{sid}"), None).await?;
            let s: Session = serde_json::from_value(s_val)?;
            if s.status == SessionStatus::Completed && !d.state().session_drivers.driving(&s.id) {
                let ic = s
                    .cards
                    .iter()
                    .find(|c| c.kind == Some(CardKind::Integration))
                    .ok_or("missing integration card")?;
                break ic.id.clone();
            }
            assert!(
                start.elapsed() < wait,
                "timed out waiting for integration completion"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        };

        let (st3, by_session_val) = send_raw(
            &d,
            Method::GET,
            &format!("/api/sessions/{sid}/test-results"),
            None,
        )
        .await?;
        assert_eq!(st3, StatusCode::OK, "{by_session_val}");
        let by_session: TestResultsResponse = serde_json::from_value(by_session_val)?;
        assert!(
            by_session
                .runs
                .iter()
                .any(|r| r.card_id.as_ref() == Some(&card_a_id)),
            "expected card A run in session results: {:?}",
            by_session.runs
        );
        assert!(
            by_session
                .runs
                .iter()
                .any(|r| r.card_id.as_ref() == Some(&int_card_id)),
            "expected integration run in session results: {:?}",
            by_session.runs
        );

        Ok::<(), Box<dyn std::error::Error>>(())
    }
    .await;

    d.shutdown().await;
    outcome
}
