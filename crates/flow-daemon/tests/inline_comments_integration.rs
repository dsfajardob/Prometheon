#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! Inline diff review comments end-to-end (COMMENT-02): draft lifecycle, validation (422/404),
//! send back with drafts and no note, re-anchored Open comments in the developer's next prompt,
//! re-anchoring after a developer commit shifts lines, approval conflict & confirmation, YOLO
//! bypass, and ended-session read-only behavior.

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
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    Actor, Blake3Hash, CliProviderDetector, FlowConfigFile, FlowEngineBackend as _, GateDecision,
    HarnessDetection, HarnessId, LoginState, ReviewComment, ReviewCommentAnchorStatus,
    ReviewCommentId, ReviewCommentSide, ReviewCommentState, Session, SessionCard, SessionId,
    SessionStatus, ViewedFile, session_runtime::OpenGate,
};
use flow_daemon::{DaemonConfig, RunningDaemon, WorkspaceLookup, gates_routes::decide_in_store_as};
use serde_json::{Value, json};
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const WAIT: Duration = Duration::from_secs(90);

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

async fn send_raw(
    d: &RunningDaemon,
    m: Method,
    uri: &str,
    body: Value,
) -> TestResult<(StatusCode, Value)> {
    let req = Request::builder()
        .method(m)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(serde_json::to_vec(&body)?))?;
    let resp = tokio::time::timeout(WAIT, d.router().oneshot(req)).await??;
    let (status, bytes) = (resp.status(), to_bytes(resp.into_body(), 16 << 20).await?);
    let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    Ok((status, body))
}

async fn send(d: &RunningDaemon, m: Method, uri: &str, body: Value) -> TestResult<Value> {
    let (status, body) = send_raw(d, m, uri, body).await?;
    if !status.is_success() {
        return Err(format!("{uri}: {status} {body}").into());
    }
    Ok(body)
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

struct Bench {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    ws: PathBuf,
    d: RunningDaemon,
    sid: String,
}

impl Bench {
    async fn start(cards: &[&str]) -> TestResult<Self> {
        let tmp = tempfile::TempDir::new()?;
        let root = std::fs::canonicalize(tmp.path())?;
        let (bin, ws, prompts) = (root.join("bin"), root.join("ws"), root.join("prompts"));
        for dir in [&bin, &ws, &prompts] {
            std::fs::create_dir_all(dir)?;
        }
        let fake = std::fs::canonicalize(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../tests/fixtures/fake-standard-team.mjs"),
        )?;
        for binary in ["claude", "codex"] {
            let script = format!(
                "#!/bin/sh\ninput=$(cat)\nf=$(mktemp '{}/p.XXXXXX')\nprintf '%s\\n%s' \"$*\" \"$input\" > \"$f\"\n\
                 if [ -d .git ] || [ -f .git ]; then\n\
                   case \"$input\" in\n\
                     *\"You are the QA reviewer\"*|*\"Write the product specification\"*|*\"Design the smallest architecture\"*|*\"into a plan of cards\"*) ;;\n\
                     *\"## Feedback from the person\"*)\n\
                       if [ -f src/app.rs ] && ! grep -q '^// header 1$' src/app.rs; then\n\
                         printf '// header 1\\n// header 2\\n' > src/app.rs.tmp\n\
                         cat src/app.rs >> src/app.rs.tmp && mv src/app.rs.tmp src/app.rs\n\
                       fi ;;\n\
                     *)\n\
                       if [ ! -f src/app.rs ]; then\n\
                         mkdir -p src\n\
                         printf 'fn main() {{\\n    let target = 1;\\n    let other = 2;\\n}}\\n' > src/app.rs\n\
                       fi ;;\n\
                   esac\n\
                 fi\n\
                 printf '%s' \"$input\" | exec node '{}' \"$@\"\n",
                prompts.display(),
                fake.display()
            );
            std::fs::write(bin.join(binary), script)?;
            std::fs::set_permissions(bin.join(binary), std::fs::Permissions::from_mode(0o755))?;
        }
        git(&ws, &["init", "-q", "-b", "main"])?;
        std::fs::write(ws.join("README.md"), "# Notes\n")?;
        git(&ws, &["add", "-A"])?;
        git(&ws, &["commit", "-q", "-m", "init"])?;
        let config = DaemonConfig {
            data_dir: root.join("data"),
            port: 0,
            git_config_global: support::test_git_config(),
            ..DaemonConfig::default()
        };
        let d = flow_daemon::start_daemon_with_detector(
            support::accepted(config),
            Arc::new(FakeTeam(bin)),
        )
        .await?;
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../definitions/flows/tpl_software_factory.json");
        let mut flow: Value = serde_json::from_str(&std::fs::read_to_string(path)?)?;
        flow["flow_id"] = json!("flw_comments_test");
        flow["is_template"] = json!(false);
        flow["turns"][2]["gate"] = json!({"kind": "approve_card"});
        if let Some(review) = flow["turns"][3].as_object_mut() {
            review.insert("output_kind".to_owned(), json!("Any"));
            review.remove("step_mode");
            review.remove("gate");
        }
        let config: FlowConfigFile = serde_json::from_value(flow)?;
        let graph = flow_engine::TurnRoundFlowEngine.compile_config_to_graph(&config)?;
        send(&d, Method::POST, "/api/flows", serde_json::to_value(graph)?).await?;
        let project = send(
            &d,
            Method::POST,
            "/api/projects",
            json!({"name": "Notes", "description": "", "root_path": ws}),
        )
        .await?;
        let sid = send(
            &d,
            Method::POST,
            "/api/sessions",
            json!({
                "project_id": project["id"], "flow_id": "flw_comments_test", "title": "Notes",
                "brief": "A notes app.", "yolo_enabled": false, "turns": [], "cards_by": "user",
                "delivery_policy": "AfterEachCard"
            }),
        )
        .await?["id"]
            .as_str()
            .ok_or("no session id")?
            .to_owned();
        for code in cards {
            send(
                &d,
                Method::POST,
                &format!("/api/sessions/{sid}/cards"),
                json!({
                    "code": code, "title": format!("Card {code}"), "brief": "Written by user.",
                    "acceptance_criteria": "It works.", "column": "Backlog", "tags": ["backend"],
                    "depends_on_codes": []
                }),
            )
            .await?;
        }
        Ok(Self {
            _tmp: tmp,
            root,
            ws,
            d,
            sid,
        })
    }

    async fn wait(
        &self,
        ready: impl Fn(&Session, &[OpenGate]) -> bool,
    ) -> TestResult<(Session, Vec<OpenGate>)> {
        let deadline = Instant::now() + WAIT;
        let mut selected = false;
        while Instant::now() < deadline {
            let s: Session = serde_json::from_value(
                send(
                    &self.d,
                    Method::GET,
                    &format!("/api/sessions/{}", self.sid),
                    Value::Null,
                )
                .await?,
            )?;
            let WorkspaceLookup::Open(store) = self.d.state().workspaces.lookup(&self.ws).await?
            else {
                return Err("the workspace's store is not open".into());
            };
            let gates: Vec<OpenGate> = store
                .db()
                .list_gates(Some(&s.id))
                .await?
                .into_iter()
                .filter_map(|(g, o)| o.then_some(g))
                .collect();
            if !selected
                && let Some(sel) = gates
                    .iter()
                    .find(|g| g.kind == flow_contracts::GateKind::SelectItems)
            {
                let ids: Vec<_> = s.cards.iter().map(|c| c.id.clone()).collect();
                let uri = format!(
                    "/api/sessions/{}/gates/{}/select-cards",
                    self.sid, sel.gate_id
                );
                send(
                    &self.d,
                    Method::POST,
                    &uri,
                    json!({"expected_version": sel.version, "card_ids": ids}),
                )
                .await?;
                selected = true;
            }
            if ready(&s, &gates) {
                return Ok((s, gates));
            }
            tokio::time::sleep(Duration::from_millis(80)).await;
        }
        Err("timed out waiting for session state".into())
    }

    fn prompts(&self) -> TestResult<Vec<String>> {
        let mut out = Vec::new();
        for entry in std::fs::read_dir(self.root.join("prompts"))? {
            out.push(std::fs::read_to_string(entry?.path())?);
        }
        Ok(out)
    }
}

fn card<'a>(s: &'a Session, code: &str) -> TestResult<&'a SessionCard> {
    s.cards
        .iter()
        .find(|c| c.code == code)
        .ok_or_else(|| format!("no card {code}").into())
}

fn gate_of<'a>(gates: &'a [OpenGate], c: &SessionCard) -> Option<&'a OpenGate> {
    gates.iter().find(|g| g.card_id.as_ref() == Some(&c.id))
}

#[tokio::test]
async fn inline_comment_lifecycle_reanchor_send_back_approval_and_errors() -> TestResult {
    let b = Bench::start(&["A", "B"]).await?;
    let outcome = async {
        let (s, gates) = b
            .wait(|s, g| s.cards.iter().all(|c| gate_of(g, c).is_some()))
            .await?;
        let (a, bc) = (card(&s, "A")?.clone(), card(&s, "B")?.clone());
        let gate_a1 = gate_of(&gates, &a).ok_or("no gate A")?.clone();
        let gate_b1 = gate_of(&gates, &bc).ok_or("no gate B")?.clone();
        let a_comments = format!("/api/sessions/{}/cards/{}/comments", b.sid, a.id);
        let b_comments = format!("/api/sessions/{}/cards/{}/comments", b.sid, bc.id);
        let a_diff = send(
            &b.d,
            Method::GET,
            &format!("/api/sessions/{}/cards/{}/diff", b.sid, a.id),
            Value::Null,
        )
        .await?;
        let head_a = a_diff["head_sha"].as_str().ok_or("no head_sha")?.to_owned();

        // 422 cases on POST and empty-note send back without drafts.
        let bad_posts = [
            (
                "body",
                json!({"commit_sha": head_a, "path": "src/app.rs", "side": "New",
                       "start_line": 2, "end_line": 2, "line_text": "    let target = 1;", "body": "   "}),
            ),
            (
                "body",
                json!({"commit_sha": head_a, "path": "src/app.rs", "side": "New",
                       "start_line": 2, "end_line": 2, "line_text": "    let target = 1;",
                       "body": "leak sk-ant-api03-neverstorethiskey"}),
            ),
            (
                "line_text",
                json!({"commit_sha": head_a, "path": "src/app.rs", "side": "New",
                       "start_line": 2, "end_line": 2, "line_text": "", "body": "Fix line"}),
            ),
        ];
        for (field, payload) in bad_posts {
            let (st, resp) = send_raw(&b.d, Method::POST, &a_comments, payload).await?;
            assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY, "{field}: {resp}");
            assert_eq!(resp["fields"][0]["field"], json!(field), "{resp}");
        }
        let (st, resp) = send_raw(
            &b.d,
            Method::POST,
            &format!("/api/sessions/{}/gates/{}/decide", b.sid, gate_a1.gate_id),
            json!({"expected_version": gate_a1.version, "decision": {"decision": "send_back", "note": ""}}),
        )
        .await?;
        assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY, "{resp}");
        assert_eq!(resp["fields"][0]["field"], json!("decision.note"));

        // Create Draft (default folder resolved), edit body, reject Draft->Open via PATCH, 404 cross-card.
        let (st, created_val) = send_raw(
            &b.d,
            Method::POST,
            &a_comments,
            json!({"commit_sha": head_a, "path": "src/app.rs", "side": "New",
                   "start_line": 2, "end_line": 2, "line_text": "    let target = 1;",
                   "body": "Initial draft"}),
        )
        .await?;
        assert_eq!(st, StatusCode::CREATED, "{created_val}");
        let created: ReviewComment = serde_json::from_value(created_val)?;
        assert_eq!(created.state, ReviewCommentState::Draft);
        assert!(!created.folder_id.is_empty());
        assert_eq!(created.developer_answer, None);

        let a_one = format!("{a_comments}/{}", created.id);
        let (st, resp) = send_raw(&b.d, Method::PATCH, &a_one, json!({"state": "Open"})).await?;
        assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY, "{resp}");
        assert_eq!(resp["fields"][0]["field"], json!("state"));

        for (method, uri) in [
            (Method::GET, format!("/api/sessions/ses_missing/cards/{}/comments", a.id)),
            (Method::GET, format!("/api/sessions/{}/cards/crd_missing/comments", b.sid)),
            (Method::PATCH, format!("{b_comments}/{}", created.id)),
            (Method::DELETE, format!("{b_comments}/{}", created.id)),
            (Method::DELETE, format!("{a_comments}/cmt_missing")),
        ] {
            let (st, _) = send_raw(&b.d, method, &uri, json!({"body": "x"})).await?;
            assert_eq!(st, StatusCode::NOT_FOUND, "{uri}");
        }

        let edited_body = "COMMENT-9901: rename target to count.";
        let patched: ReviewComment = serde_json::from_value(
            send(&b.d, Method::PATCH, &a_one, json!({"body": edited_body})).await?,
        )?;
        assert_eq!((patched.body.as_str(), patched.state), (edited_body, ReviewCommentState::Draft));

        // Send back Card A with drafts only (empty note) -> promotes Draft to Open and reruns developer.
        send(
            &b.d,
            Method::POST,
            &format!("/api/sessions/{}/gates/{}/decide", b.sid, gate_a1.gate_id),
            json!({"expected_version": gate_a1.version, "decision": {"decision": "send_back", "note": ""}}),
        )
        .await?;
        let (s, gates) = b
            .wait(|s, g| {
                card(s, "A").is_ok_and(|c| gate_of(g, c).is_some_and(|g| g.gate_id != gate_a1.gate_id))
            })
            .await?;
        let gate_a2 = gate_of(&gates, card(&s, "A")?).ok_or("no gate A2")?.clone();

        // Rerun prompt received the file, line, quoted text, and comment body.
        let prompts = b.prompts()?;
        assert!(
            prompts.iter().any(|p| p.contains("### src/app.rs:2")
                && p.contains(">     let target = 1;")
                && p.contains(edited_body)),
            "expected open_comments_brief in developer prompt"
        );

        // Developer commit prepended 2 header lines: once its work was put on the card's branch the
        // comment was moved from line 2 to line 4 and stored (CHANGES-06); the GET reads that.
        let listed: Vec<ReviewComment> =
            serde_json::from_value(send(&b.d, Method::GET, &a_comments, Value::Null).await?)?;
        assert_eq!(listed.len(), 1);
        assert_eq!(
            (listed[0].state, listed[0].start_line, listed[0].end_line, listed[0].anchor_status),
            (ReviewCommentState::Open, 4, 4, ReviewCommentAnchorStatus::Anchored)
        );
        let store = b.d.state().workspaces.open(&b.ws).await?;
        let raw_rows = store
            .db()
            .list_review_comments(&SessionId::new(b.sid.clone()), &a.id)
            .await?;
        assert_eq!((raw_rows[0].start_line, raw_rows[0].end_line), (4, 4));

        // Approval refused with OpenComments (409), resolve/reopen works, delete works, confirm succeeds.
        let a_decide = format!("/api/sessions/{}/gates/{}/decide", b.sid, gate_a2.gate_id);
        let (st, conflict) = send_raw(
            &b.d,
            Method::POST,
            &a_decide,
            json!({"expected_version": gate_a2.version, "decision": {"decision": "approve"}}),
        )
        .await?;
        assert_eq!(st, StatusCode::CONFLICT, "{conflict}");
        assert_eq!(conflict["reason"], json!("open_comments"));

        let resolved: ReviewComment = serde_json::from_value(
            send(&b.d, Method::PATCH, &a_one, json!({"state": "Resolved"})).await?,
        )?;
        assert_eq!(resolved.state, ReviewCommentState::Resolved);
        let reopened: ReviewComment = serde_json::from_value(
            send(&b.d, Method::PATCH, &a_one, json!({"state": "Open"})).await?,
        )?;
        assert_eq!(reopened.state, ReviewCommentState::Open);

        let temp_draft: ReviewComment = serde_json::from_value(
            send(
                &b.d,
                Method::POST,
                &a_comments,
                json!({"commit_sha": head_a, "path": "src/app.rs", "side": "New",
                       "start_line": 1, "end_line": 1, "line_text": "// header 1", "body": "Drop me"}),
            )
            .await?,
        )?;
        let (st, _) = send_raw(&b.d, Method::DELETE, &format!("{a_comments}/{}", temp_draft.id), Value::Null).await?;
        assert_eq!(st, StatusCode::NO_CONTENT);

        send(
            &b.d,
            Method::POST,
            &a_decide,
            json!({
                "expected_version": gate_a2.version,
                "decision": {"decision": "approve"},
                "confirm_open_comments": true
            }),
        )
        .await?;

        // Card B without comments: send back with note puts only the note in the feedback section.
        let note_only = "ONLY-NOTE-4401: tighten error message.";
        send(
            &b.d,
            Method::POST,
            &format!("/api/sessions/{}/gates/{}/decide", b.sid, gate_b1.gate_id),
            json!({"expected_version": gate_b1.version, "decision": {"decision": "send_back", "note": note_only}}),
        )
        .await?;
        let (s, gates) = b
            .wait(|s, g| {
                card(s, "B").is_ok_and(|c| gate_of(g, c).is_some_and(|g| g.gate_id != gate_b1.gate_id))
            })
            .await?;
        let gate_b2 = gate_of(&gates, card(&s, "B")?).ok_or("no gate B2")?.clone();
        let note_prompt = b
            .prompts()?
            .into_iter()
            .find(|p| p.contains(note_only))
            .ok_or("missing note-only rerun prompt")?;
        let feedback_section = note_prompt
            .split("## Feedback from the person\n")
            .nth(1)
            .ok_or("missing feedback header")?
            .split("\n\n## ")
            .next()
            .unwrap_or_default()
            .trim();
        assert_eq!(feedback_section, note_only);

        // Card B: promote an Open comment, confirm Actor::System (YOLO) approval is NOT held by it.
        let b_diff = send(
            &b.d,
            Method::GET,
            &format!("/api/sessions/{}/cards/{}/diff", b.sid, bc.id),
            Value::Null,
        )
        .await?;
        let head_b = b_diff["head_sha"].as_str().ok_or("no head_b")?;
        send(
            &b.d,
            Method::POST,
            &b_comments,
            json!({"commit_sha": head_b, "path": "src/app.rs", "side": "New",
                   "start_line": 2, "end_line": 2, "line_text": "    let target = 1;",
                   "body": "Open comment for YOLO check"}),
        )
        .await?;
        send(
            &b.d,
            Method::POST,
            &format!("/api/sessions/{}/gates/{}/decide", b.sid, gate_b2.gate_id),
            json!({"expected_version": gate_b2.version, "decision": {"decision": "send_back", "note": "Address B"}}),
        )
        .await?;
        let (s, gates) = b
            .wait(|s, g| {
                card(s, "B").is_ok_and(|c| gate_of(g, c).is_some_and(|g| g.gate_id != gate_b2.gate_id))
            })
            .await?;
        let gate_b3 = gate_of(&gates, card(&s, "B")?).ok_or("no gate B3")?.clone();
        decide_in_store_as(
            store.db(),
            &s,
            gate_b3.gate_id,
            gate_b3.version,
            GateDecision::Approve,
            Actor::System,
        )
        .await
        .map_err(|e| format!("system approval refused: {e:?}"))?;
        // Wake driver via a harmless GET / wait until session finishes.
        b.d.state()
            .session_drivers
            .ensure(
                Arc::clone(&store),
                Arc::clone(&b.d.state().run_manager),
                SessionId::new(b.sid.clone()),
            )
            .await;
        b.wait(|s, _| s.status == SessionStatus::Completed).await?;

        // Ended session lists comments read-only and refuses writes (POST/PATCH/DELETE -> 409).
        let ended_list: Vec<ReviewComment> =
            serde_json::from_value(send(&b.d, Method::GET, &a_comments, Value::Null).await?)?;
        assert_eq!((ended_list.len(), ended_list[0].start_line), (1, 4));
        for (method, uri, body) in [
            (
                Method::POST,
                a_comments.clone(),
                json!({"commit_sha": head_a, "path": "src/app.rs", "side": "New",
                       "start_line": 1, "end_line": 1, "line_text": "// header 1", "body": "Late"}),
            ),
            (Method::PATCH, a_one.clone(), json!({"state": "Resolved"})),
            (Method::DELETE, a_one.clone(), Value::Null),
        ] {
            let (st, _) = send_raw(&b.d, method, &uri, body).await?;
            assert_eq!(st, StatusCode::CONFLICT, "{uri}");
        }
        Ok(())
    }
    .await;
    b.d.shutdown().await;
    outcome
}

#[tokio::test]
async fn inline_comment_limits_cross_session_and_card_delete() -> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (ws1, ws2) = (root.join("ws1"), root.join("ws2"));
    std::fs::create_dir_all(&ws1)?;
    std::fs::create_dir_all(&ws2)?;
    let d = flow_daemon::start_daemon_with_detector(
        support::accepted(DaemonConfig {
            data_dir: root.join("data"),
            port: 0,
            git_config_global: support::test_git_config(),
            ..DaemonConfig::default()
        }),
        Arc::new(FakeTeam(root.join("bin"))),
    )
    .await?;

    let outcome = async {
        let p1 = send(
            &d,
            Method::POST,
            "/api/projects",
            json!({"name": "P1", "description": "", "root_path": ws1}),
        )
        .await?;
        let p2 = send(
            &d,
            Method::POST,
            "/api/projects",
            json!({"name": "P2", "description": "", "root_path": ws2}),
        )
        .await?;
        let f1 = p1["linked_folders"][0]["id"]
            .as_str()
            .ok_or("no f1")?
            .to_owned();
        let f2 = p2["linked_folders"][0]["id"]
            .as_str()
            .ok_or("no f2")?
            .to_owned();
        let s1 = send(
            &d,
            Method::POST,
            "/api/sessions",
            json!({"project_id": p1["id"], "title": "S1", "brief": "B", "yolo_enabled": false, "turns": []}),
        )
        .await?["id"]
            .as_str()
            .ok_or("no s1")?
            .to_owned();
        let s2 = send(
            &d,
            Method::POST,
            "/api/sessions",
            json!({"project_id": p2["id"], "title": "S2", "brief": "B", "yolo_enabled": false, "turns": []}),
        )
        .await?["id"]
            .as_str()
            .ok_or("no s2")?
            .to_owned();
        let d_ref = &d;
        let add_card = |sid: String, title: &'static str| async move {
            let sess: Session = serde_json::from_value(
                send(
                    d_ref,
                    Method::POST,
                    &format!("/api/sessions/{sid}/cards"),
                    json!({"title": title, "brief": "", "column": "Backlog", "tags": [], "depends_on_codes": []}),
                )
                .await?,
            )?;
            Ok::<_, Box<dyn std::error::Error>>(sess.cards.last().ok_or("no card")?.id.clone())
        };
        let c1 = add_card(s1.clone(), "C1").await?;
        let c2 = add_card(s1.clone(), "C2").await?;
        let c_other = add_card(s2.clone(), "CO").await?;
        let c1_uri = format!("/api/sessions/{s1}/cards/{c1}/comments");

        // Table-driven 422 limit checks on POST.
        let long_body = "a".repeat(4_001);
        let long_path = format!("{}.rs", "a".repeat(1_022));
        let lines_201 = vec!["x"; 201].join("\n");
        let bad_posts = [
            (
                "body",
                json!({"folder_id": f1, "commit_sha": "abc", "path": "src/a.rs", "side": "New",
                       "start_line": 1, "end_line": 1, "line_text": "x", "body": long_body}),
            ),
            (
                "path",
                json!({"folder_id": f1, "commit_sha": "abc", "path": long_path, "side": "New",
                       "start_line": 1, "end_line": 1, "line_text": "x", "body": "ok"}),
            ),
            (
                "path",
                json!({"folder_id": f1, "commit_sha": "abc", "path": "src/a\nb.rs", "side": "New",
                       "start_line": 1, "end_line": 1, "line_text": "x", "body": "ok"}),
            ),
            (
                "path",
                json!({"folder_id": f1, "commit_sha": "abc",
                       "path": "src/sk-ant-api03-neverstorethiskey.rs", "side": "New",
                       "start_line": 1, "end_line": 1, "line_text": "x", "body": "ok"}),
            ),
            (
                "start_line",
                json!({"folder_id": f1, "commit_sha": "abc", "path": "src/a.rs", "side": "New",
                       "start_line": 0, "end_line": 1, "line_text": "x", "body": "ok"}),
            ),
            (
                "end_line",
                json!({"folder_id": f1, "commit_sha": "abc", "path": "src/a.rs", "side": "New",
                       "start_line": 3, "end_line": 2, "line_text": "x", "body": "ok"}),
            ),
            (
                "end_line",
                json!({"folder_id": f1, "commit_sha": "abc", "path": "src/a.rs", "side": "New",
                       "start_line": 1, "end_line": 201, "line_text": lines_201, "body": "ok"}),
            ),
            (
                "line_text",
                json!({"folder_id": f1, "commit_sha": "abc", "path": "src/a.rs", "side": "New",
                       "start_line": 2, "end_line": 3, "line_text": "only one line", "body": "ok"}),
            ),
        ];
        for (field, payload) in bad_posts {
            let (st, resp) = send_raw(&d, Method::POST, &c1_uri, payload).await?;
            assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY, "{field}: {resp}");
            assert_eq!(resp["fields"][0]["field"], json!(field), "{resp}");
        }

        // POST with a folder of another session -> 404.
        let (st, _) = send_raw(
            &d,
            Method::POST,
            &c1_uri,
            json!({"folder_id": f2, "commit_sha": "abc", "path": "src/a.rs", "side": "New",
                   "start_line": 1, "end_line": 1, "line_text": "x", "body": "ok"}),
        )
        .await?;
        assert_eq!(st, StatusCode::NOT_FOUND);

        // 4,000 multibyte Unicode characters pass (characters, not bytes).
        let max_unicode_body = "é".repeat(4_000);
        let (st, created_val) = send_raw(
            &d,
            Method::POST,
            &c1_uri,
            json!({"folder_id": f1, "commit_sha": "abc", "path": "src/a.rs", "side": "New",
                   "start_line": 1, "end_line": 1, "line_text": "x", "body": max_unicode_body}),
        )
        .await?;
        assert_eq!(st, StatusCode::CREATED, "{created_val}");
        let created: ReviewComment = serde_json::from_value(created_val)?;
        let c1_one = format!("{c1_uri}/{}", created.id);

        // PATCH rejects > 4,000 characters and secrets on body.
        for bad_body in ["é".repeat(4_001), "leak sk-ant-api03-neverstorethiskey".to_owned()] {
            let (st, resp) = send_raw(&d, Method::PATCH, &c1_one, json!({"body": bad_body})).await?;
            assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY, "{resp}");
            assert_eq!(resp["fields"][0]["field"], json!("body"), "{resp}");
        }

        // Asking for a comment through another session -> 404.
        for (method, uri) in [
            (Method::GET, format!("/api/sessions/{s2}/cards/{c1}/comments")),
            (Method::PATCH, format!("/api/sessions/{s2}/cards/{c1}/comments/{}", created.id)),
            (Method::DELETE, format!("/api/sessions/{s2}/cards/{c1}/comments/{}", created.id)),
            (Method::PATCH, format!("/api/sessions/{s2}/cards/{c_other}/comments/{}", created.id)),
            (Method::DELETE, format!("/api/sessions/{s2}/cards/{c_other}/comments/{}", created.id)),
        ] {
            let (st, _) = send_raw(&d, method, &uri, json!({"body": "x"})).await?;
            assert_eq!(st, StatusCode::NOT_FOUND, "{uri}");
        }

        // 200-comment cap on one card: #200 succeeds (201), #201 is 409 with one plain sentence.
        let store = d.state().workspaces.open(&ws1).await?;
        let sid1 = SessionId::new(s1.clone());
        for i in 0..198 {
            store
                .db()
                .insert_review_comment(&ReviewComment {
                    id: ReviewCommentId::generate(),
                    session_id: sid1.clone(),
                    card_id: Some(c1.clone()),
                    turn_id: None,
                    round: None,
                    folder_id: f1.clone(),
                    commit_sha: "abc".to_owned(),
                    path: "src/a.rs".to_owned(),
                    side: ReviewCommentSide::New,
                    start_line: 1,
                    end_line: 1,
                    line_text: "x".to_owned(),
                    body: format!("c{i}"),
                    state: ReviewCommentState::Draft,
                    developer_answer: None,
                    anchor_status: ReviewCommentAnchorStatus::Anchored,
                    created_at_ms: 100 + i,
                    updated_at_ms: 100 + i,
                })
                .await?;
        }
        let one_more = json!({"folder_id": f1, "commit_sha": "abc", "path": "src/a.rs",
                              "side": "New", "start_line": 1, "end_line": 1, "line_text": "x",
                              "body": "comment 200"});
        let (st, _) = send_raw(&d, Method::POST, &c1_uri, one_more.clone()).await?;
        assert_eq!(st, StatusCode::CREATED);
        let (st, cap_resp) = send_raw(&d, Method::POST, &c1_uri, one_more).await?;
        assert_eq!(st, StatusCode::CONFLICT, "{cap_resp}");
        let detail = cap_resp["detail"].as_str().ok_or("no detail")?;
        assert!(!detail.is_empty() && !detail.contains('\n'), "{cap_resp}");

        // Deleting c1 deletes its review_comments and card_file_views rows, keeping c2's intact.
        for card_id in [&c1, &c2] {
            store
                .db()
                .set_card_file_views(
                    &sid1,
                    card_id,
                    &f1,
                    &[ViewedFile {
                        path: "src/a.rs".to_owned(),
                        patch_hash: Blake3Hash::new("h1"),
                        viewed: true,
                    }],
                )
                .await?;
        }
        send(
            &d,
            Method::POST,
            &format!("/api/sessions/{s1}/cards/{c2}/comments"),
            json!({"folder_id": f1, "commit_sha": "abc", "path": "src/a.rs", "side": "New",
                   "start_line": 1, "end_line": 1, "line_text": "x", "body": "stay on c2"}),
        )
        .await?;
        send(&d, Method::DELETE, &format!("/api/sessions/{s1}/cards/{c1}"), Value::Null).await?;
        assert!(store.db().list_review_comments(&sid1, &c1).await?.is_empty());
        assert!(store.db().card_file_views(&c1, &f1).await?.is_empty());
        assert_eq!(store.db().list_review_comments(&sid1, &c2).await?.len(), 1);
        assert_eq!(store.db().card_file_views(&c2, &f1).await?.len(), 1);
        Ok(())
    }
    .await;
    d.shutdown().await;
    outcome
}
