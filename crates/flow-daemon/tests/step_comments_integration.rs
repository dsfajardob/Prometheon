#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! Comments on the lines of a step's change (CHANGES-04D): a step in a round with change sets
//! takes Draft comments on the commit one of them ends at, lists them as stored, edits, resolves
//! and deletes them; a card's comments and another round's stay apart; a commit the step did not
//! make there, a round without a change, the 201st comment and a key in the text are refused;
//! deleting the session deletes them. No CLI runs there: the session and its change sets are
//! stored directly in the workspace store. A step's gate then reads them (CHANGES-04E): a send
//! back opens its drafts and its rerun hears them, its next change set re-anchors them, and
//! Approve asks to confirm the open ones.

mod support;

use std::path::Path;

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, header},
};
use flow_contracts::{
    CardId, ChangeSetRecord, ReviewComment, ReviewCommentId, ReviewCommentState, Session,
    SessionId, TurnId,
};
use flow_daemon::{DaemonConfig, RunningDaemon, sessions_db::CommentSubject};
use serde_json::{Value, json};
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

async fn call(d: &RunningDaemon, m: Method, uri: &str, body: Value) -> TestResult<(u16, Value)> {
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
    Ok((status.as_u16(), body))
}

/// The key-shaped value of the masking tests: the first key shape of the shipped patterns.
fn key_value() -> TestResult<String> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../definitions/secret-patterns.json");
    let doc: Value = serde_json::from_str(&std::fs::read_to_string(path)?)?;
    let shape = &doc["key_shapes"][0];
    let prefix = shape["prefix"].as_str().ok_or("no prefix")?;
    let len = usize::try_from(shape["min_length"].as_u64().ok_or("no min_length")?)?;
    let body: String = "a1B2c3D4e5".chars().cycle().take(len + 8).collect();
    Ok(format!("{prefix}{body}"))
}

#[tokio::test]
async fn a_steps_comments_are_kept_apart_bounded_and_deleted_with_its_session() -> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let ws = root.join("ws");
    std::fs::create_dir_all(&ws)?;
    let config = DaemonConfig {
        data_dir: root.join("data"),
        port: 0,
        ..DaemonConfig::default()
    };
    let d = support::start_daemon_without_clis(support::accepted(config)).await?;
    let outcome = comments(&d, &ws).await;
    d.shutdown().await;
    outcome
}

async fn comments(d: &RunningDaemon, ws: &Path) -> TestResult {
    let req = json!({"name": "P", "description": "", "root_path": ws});
    let (_, project) = call(d, Method::POST, "/api/projects", req).await?;
    let store = d.state().workspaces.open(ws).await?;
    let sid = SessionId::new("ses_steps");
    let session: Session = serde_json::from_value(json!({
        "id": sid, "project_id": project["id"], "project_name": "P", "title": "t", "brief": "b",
        "status": "NeedsYou", "yolo_enabled": false, "delivered_round": 0, "current_round": 1,
        "delivery_policy": "Manual", "commit_author_mode": "KeepAgentName", "active_turn_id": null,
        "linked_run_id": null, "turns": [], "cards": [], "timeline": [], "assets": [],
        "created_at_utc_ms": 1, "updated_at_utc_ms": 2
    }))?;
    store.db().create_session(&session).await?;
    let (base, head1, head2) = ("c".repeat(40), "a".repeat(40), "b".repeat(40));
    for (id, round, head) in [("chs_one", 1, &head1), ("chs_two", 2, &head2)] {
        let row: ChangeSetRecord = serde_json::from_value(json!({
            "id": id, "session_id": sid, "turn_id": "trn_work", "round": round, "attempt": 1,
            "run_id": "run_a", "folder_id": "fld_one", "branch": "prometheon/session-0000aaaa",
            "base_sha": base, "head_sha": head, "review_base_sha": base, "node_ids": ["n_work"],
            "commits": [], "commit_count": 1, "summary": {"files": [], "insertions": 1, "deletions": 0},
            "diff": "stored", "recorded_at_utc_ms": 1
        }))?;
        assert!(store.db().insert_change_set(&row).await?, "{id}");
    }
    let at = |round: u32| format!("/api/sessions/{sid}/turns/trn_work/comments?round={round}");
    let new = |commit: &str, body: &str| {
        json!({"commit_sha": commit, "path": "src/a.rs", "side": "New", "start_line": 2,
            "end_line": 3, "line_text": "let a = 1;\nlet b = 2;", "body": body})
    };

    // Acceptance 1 and 4: a Draft of the turn and round with no card, listed as stored.
    let (status, made) = call(d, Method::POST, &at(1), new(&head1, "Name it")).await?;
    assert_eq!(status, 201, "{made}");
    let made: ReviewComment = serde_json::from_value(made)?;
    let subject = (
        made.card_id.as_ref(),
        made.turn_id.as_ref().map(TurnId::as_str),
    );
    assert_eq!(subject, (None, Some("trn_work")));
    assert_eq!(
        (made.round, made.state),
        (Some(1), ReviewCommentState::Draft)
    );
    assert_eq!(
        (made.folder_id.as_str(), made.start_line, made.end_line),
        ("fld_one", 2, 3)
    );
    // Acceptance 2: a card's comment and the step's comment of round 2 are not in the list.
    let card = CardId::new("crd_a");
    let others = [
        (Some(card.clone()), None, None),
        (None, Some(TurnId::new("trn_work")), Some(2)),
    ];
    for (card_id, turn_id, round) in others {
        let id = ReviewCommentId::generate();
        let other = ReviewComment {
            id,
            card_id,
            turn_id,
            round,
            ..made.clone()
        };
        store.db().insert_review_comment(&other).await?;
    }
    let (_, listed) = call(d, Method::GET, &at(1), Value::Null).await?;
    assert_eq!(
        serde_json::from_value::<Vec<ReviewComment>>(listed)?,
        std::slice::from_ref(&made)
    );
    let on_card = store.db().list_review_comments(&sid, &card).await?;
    assert_eq!(on_card.iter().map(|c| c.round).collect::<Vec<_>>(), [None]);

    // Acceptance 1: PATCH edits the text; a Draft is resolved once a send back opened it.
    let one = format!(
        "/api/sessions/{sid}/turns/trn_work/comments/{}?round=1",
        made.id
    );
    let (_, edited) = call(d, Method::PATCH, &one, json!({"body": "Name it well"})).await?;
    assert_eq!(edited["body"], "Name it well", "{edited}");
    let resolve = json!({"state": "Resolved"});
    assert_eq!(call(d, Method::PATCH, &one, resolve.clone()).await?.0, 422);
    let turn = TurnId::new("trn_work");
    let step = CommentSubject::Step {
        turn_id: &turn,
        round: 1,
    };
    assert_eq!(
        store
            .db()
            .promote_draft_review_comments(&sid, step, 5)
            .await?,
        1
    );
    let (_, resolved) = call(d, Method::PATCH, &one, resolve).await?;
    assert_eq!(resolved["state"], "Resolved", "{resolved}");

    // Acceptance 3: refusals, each with its sentence or its field.
    let not_made = "The comment names a commit this step did not make in this round.";
    let key = key_value()?;
    for (round, body, want, field, detail) in [
        (1, new(&base, "x"), 422, "commit_sha", not_made),
        (1, new(&head2, "x"), 422, "commit_sha", not_made),
        (
            3,
            new(&head1, "x"),
            404,
            "",
            "Step 'trn_work' has no change in round 3 to comment on.",
        ),
        (1, new(&head1, &format!("use {key}")), 422, "body", ""),
    ] {
        let (status, answer) = call(d, Method::POST, &at(round), body).await?;
        assert_eq!(status, want, "{answer}");
        assert_eq!(
            answer["fields"][0]["field"].as_str().unwrap_or(""),
            field,
            "{answer}"
        );
        assert!(
            answer["detail"]
                .as_str()
                .is_some_and(|t| t.contains(detail)),
            "{answer}"
        );
    }
    for _ in 1..200 {
        let id = ReviewCommentId::generate();
        let more = ReviewComment { id, ..made.clone() };
        store.db().insert_review_comment(&more).await?;
    }
    let (status, full) = call(d, Method::POST, &at(1), new(&head1, "x")).await?;
    let too_many = "This step already has 200 comments; delete one before adding another.";
    assert_eq!(
        (status, full["detail"].as_str()),
        (409, Some(too_many)),
        "{full}"
    );

    // Acceptance 1: DELETE removes it, once; acceptance 5: the session takes the rest with it.
    assert_eq!(call(d, Method::DELETE, &one, Value::Null).await?.0, 204);
    assert_eq!(call(d, Method::DELETE, &one, Value::Null).await?.0, 404);
    let left = store.db().list_review_comments(&sid, step).await?;
    assert!(left.len() == 199 && !left.iter().any(|c| c.id == made.id));
    let (status, _) = call(
        d,
        Method::DELETE,
        &format!("/api/sessions/{sid}"),
        Value::Null,
    )
    .await?;
    assert_eq!(status, 204);
    let purge = format!("/api/retention/purge/session/{sid}");
    assert_eq!(call(d, Method::DELETE, &purge, Value::Null).await?.0, 204);
    let count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM review_comments WHERE session_id = ?1")
            .bind(sid.as_str())
            .fetch_one(store.db().pool())
            .await?;
    assert_eq!(count, 0);
    Ok(())
}

/// A step's gate reads its comments (CHANGES-04E), over a fake Hermes that keeps every prompt it
/// was handed and commits in a temporary repository: `a.txt` with four lines, then the same with
/// two lines put on top and the last one gone, then nothing more there; `b.txt` grows each time.
#[cfg(unix)]
mod sent_back {
    use std::{os::unix::fs::PermissionsExt, path::Path, path::PathBuf, sync::Arc, time::Duration};

    use async_trait::async_trait;
    use axum::http::Method;
    use flow_contracts::{
        CliProviderDetector, FlowConfigFile, FlowEngineBackend as _, HarnessDetection, HarnessId,
        LoginState, ReviewComment, ReviewCommentAnchorStatus as At, ReviewCommentState, SessionId,
        TurnId,
    };
    use flow_daemon::{
        DaemonConfig, RunningDaemon, sessions_db::CommentSubject, start_daemon_with_detector,
    };
    use flow_engine::TurnRoundFlowEngine;
    use serde_json::{Value, json};

    use super::{TestResult, call, support};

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

    /// The open gate of `sid` once it is not `seen` (its id and version).
    async fn next_gate(d: &RunningDaemon, sid: &SessionId, seen: &Value) -> TestResult<Value> {
        for _ in 0..600 {
            let (_, items) = call(d, Method::GET, "/api/attention", Value::Null).await?;
            let found = (items["items"].as_array().into_iter().flatten()).find(|i| {
                let gate = &i["gate"];
                i["session_id"] == json!(sid)
                    && gate.is_object()
                    && (&gate["gate_id"], &gate["version"]) != (&seen["gate_id"], &seen["version"])
            });
            if let Some(item) = found {
                return Ok(item["gate"].clone());
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Err("no gate opened".into())
    }

    async fn decide(
        d: &RunningDaemon,
        sid: &SessionId,
        gate: &Value,
        body: Value,
    ) -> TestResult<(u16, Value)> {
        let uri = format!(
            "/api/sessions/{sid}/gates/{}/decide",
            gate["gate_id"].as_str().unwrap_or("")
        );
        let mut req = json!({"expected_version": gate["version"]});
        if let (Some(req), Some(body)) = (req.as_object_mut(), body.as_object()) {
            req.extend(body.clone());
        }
        call(d, Method::POST, &uri, req).await
    }

    /// The prompt the fake CLI was handed that holds `part`.
    fn prompt_with(prompts: &Path, part: &str) -> TestResult<String> {
        for entry in std::fs::read_dir(prompts)? {
            let text = std::fs::read_to_string(entry?.path())?;
            if text.contains(part) {
                return Ok(text);
            }
        }
        Err(format!("no prompt holds {part:?}").into())
    }

    #[tokio::test]
    async fn a_steps_gate_sends_its_comments_back_and_they_follow_their_lines() -> TestResult {
        let tmp = tempfile::TempDir::new()?;
        let root = std::fs::canonicalize(tmp.path())?;
        let (ws, prompts) = (root.join("ws"), root.join("prompts"));
        for dir in [&ws, &prompts] {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(ws.join("README.md"), "hello\n")?;
        git(&ws, &["init", "-q", "-b", "main"])?;
        git(&ws, &["config", "user.name", "Repo Owner"])?;
        git(&ws, &["config", "user.email", "owner@repo.invalid"])?;
        git(&ws, &["add", "README.md"])?;
        git(&ws, &["commit", "-q", "-m", "base"])?;
        let cli = root.join("hermes");
        let script = format!(
            "#!/bin/sh\nprintf '%s' \"$*\" > \"$(mktemp '{}/p.XXXXXX')\"\n\
             if [ ! -f a.txt ]; then printf 'one\\ntwo\\nthree\\nfour\\n' > a.txt\n\
             elif ! grep -q '^zero$' a.txt; then printf 'zero\\nhalf\\none\\ntwo\\nthree\\n' > a.txt\n\
             fi\necho x >> b.txt\n\
             git add a.txt b.txt && git -c commit.gpgsign=false commit -q --no-verify -m work\n\
             echo done\n",
            prompts.display()
        );
        std::fs::write(&cli, script)?;
        std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755))?;
        let config = DaemonConfig {
            data_dir: root.join("data"),
            port: 0,
            git_config_global: support::test_git_config(),
            ..DaemonConfig::default()
        };
        let detector = Arc::new(FakeHermes(cli));
        let d = start_daemon_with_detector(support::accepted(config), detector).await?;
        let outcome = gate(&d, &ws, &prompts).await;
        d.shutdown().await;
        outcome
    }

    async fn gate(d: &RunningDaemon, ws: &Path, prompts: &Path) -> TestResult {
        let req = json!({"name": "P", "description": "", "root_path": ws});
        let (_, project) = call(d, Method::POST, "/api/projects", req).await?;
        let tools = json!({"read": true, "edit": true, "shell": true, "web": false, "library_item_ids": []});
        let profile = json!({"project_id": null, "name": "Coder", "role": "Worker", "avatar_cas_hash": null,
            "runtime": {"runtime_kind": "cli_harness", "provider": "Hermes", "model": "hermes-default", "effort": null, "system_prompt": "", "main_prompt": "WORK", "tools": tools},
            "output_contract": {"kind": "code"}, "budgets": {"timeout_secs": 60, "max_turns": null, "max_consults": null}, "ui_meta": null, "loop_guard": null});
        let (_, agent) = call(d, Method::POST, "/api/agents", profile).await?;
        let flow: FlowConfigFile = serde_json::from_value(json!({
            "schema_version": 1, "flow_id": "flw_gated", "name": "gated", "description": "", "is_template": false, "engine_class": "TurnRoundFlowEngine",
            "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
            "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
            "turns": [{"id": "work", "order_index": 1, "title": "Write it", "description": "", "output_kind": "Code", "gate": {"kind": "approve_output"}}],
            "agents": [{"node_id": "n_work", "label": "n_work", "agent_id": agent["id"], "turn_id": "work", "output_kind": "Code", "position": {"x": 1, "y": 0}}],
            "inputs": [], "loops": [],
            "connections": [{"id": "c1", "from_node": "start", "from_port": "out", "to_node": "n_work", "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"}],
        }))?;
        let graph = serde_json::to_value(TurnRoundFlowEngine.compile_config_to_graph(&flow)?)?;
        let (status, saved) = call(d, Method::POST, "/api/flows", graph).await?;
        assert!(status < 300, "{saved}");
        let req = json!({"project_id": project["id"], "flow_id": "flw_gated", "title": "c", "brief": "Goal",
            "yolo_enabled": false, "turns": [], "delivery_policy": "Manual"});
        let (_, made) = call(d, Method::POST, "/api/sessions", req).await?;
        let sid = SessionId::new(made["id"].as_str().ok_or("no session id")?);
        let first = next_gate(d, &sid, &Value::Null).await?;

        // Acceptance 1: no drafts, an empty note is refused with the present sentence.
        let empty = json!({"decision": {"decision": "send_back", "note": ""}});
        let (status, refused) = decide(d, &sid, &first, empty.clone()).await?;
        let why =
            "Add a note explaining what to change, or leave at least one inline draft comment.";
        assert_eq!(
            (status, refused["detail"].as_str()),
            (422, Some(why)),
            "{refused}"
        );
        let (_, sets) = call(
            d,
            Method::GET,
            &format!("/api/sessions/{sid}/change-sets"),
            Value::Null,
        )
        .await?;
        let (head, turn) = (
            &sets["change_sets"][0]["record"]["head_sha"],
            &sets["change_sets"][0]["record"]["turn_id"],
        );
        let turn = TurnId::new(turn.as_str().ok_or("no change set")?);
        let at = format!("/api/sessions/{sid}/turns/{turn}/comments?round=1");
        for (start, end, text, body) in [(2, 3, "two\nthree", "Name A"), (4, 4, "four", "Drop B")] {
            let new = json!({"commit_sha": head, "path": "a.txt", "side": "New", "start_line": start,
                "end_line": end, "line_text": text, "body": body});
            assert_eq!(call(d, Method::POST, &at, new).await?.0, 201);
        }
        // With drafts it is accepted, and the drafts are Open once the decision is answered.
        assert_eq!(decide(d, &sid, &first, empty).await?.0, 202);
        let store = d.state().workspaces.open(ws).await?;
        let step = CommentSubject::Step {
            turn_id: &turn,
            round: 1,
        };
        let open = store.db().list_review_comments(&sid, step).await?;
        assert!(open.len() == 2 && open.iter().all(|c| c.state == ReviewCommentState::Open));

        // Acceptance 2 and 3: the rerun hears each open comment; its change set moved one and
        // took the other's line away, and the GET answers what is stored.
        let second = next_gate(d, &sid, &first).await?;
        let rerun = prompt_with(prompts, "## Feedback from the person")?;
        for part in [
            "### a.txt:2-3\n> two\n> three\n\nName A",
            "### a.txt:4\n> four\n\nDrop B",
        ] {
            assert!(rerun.contains(part), "{part:?} in {rerun}");
        }
        let (_, listed) = call(d, Method::GET, &at, Value::Null).await?;
        let listed: Vec<ReviewComment> = serde_json::from_value(listed)?;
        let stands = |body: &str| {
            (listed.iter().find(|c| c.body == body))
                .map(|c| (c.start_line, c.end_line, c.anchor_status))
        };
        assert_eq!(stands("Name A"), Some((4, 5, At::Anchored)), "{listed:?}");
        assert_eq!(
            stands("Drop B"),
            Some((4, 4, At::LineChanged)),
            "{listed:?}"
        );
        assert_eq!(listed, store.db().list_review_comments(&sid, step).await?);
        let note = json!({"decision": {"decision": "send_back", "note": "Keep it short"}});
        assert_eq!(decide(d, &sid, &second, note).await?.0, 202);
        let third = next_gate(d, &sid, &second).await?;
        let rerun = prompt_with(prompts, "Keep it short")?;
        let parts = [
            "### a.txt:4 (line changed)\n> four\n\nDrop B",
            "### a.txt:4-5\n> two\n> three\n\nName A",
        ];
        for part in parts {
            assert!(rerun.contains(part), "{part:?} in {rerun}");
        }

        // Acceptance 4: Approve asks to confirm the open comments, and goes on once confirmed.
        let approve = json!({"decision": {"decision": "approve"}});
        let (status, conflict) = decide(d, &sid, &third, approve).await?;
        let asked =
            "This step still has 2 open review comments; confirm approval to continue anyway.";
        assert_eq!(
            (status, &conflict["reason"], conflict["error"].as_str()),
            (409, &json!("open_comments"), Some(asked))
        );
        let confirmed = json!({"decision": {"decision": "approve"}, "confirm_open_comments": true});
        assert_eq!(decide(d, &sid, &third, confirmed).await?.0, 202);
        for _ in 0..600 {
            let (_, s) = call(d, Method::GET, &format!("/api/sessions/{sid}"), Value::Null).await?;
            if s["status"] == "Completed" {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Err("the session did not go on to its end".into())
    }
}
