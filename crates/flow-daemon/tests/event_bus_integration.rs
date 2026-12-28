//! Integration tests for `EVENTS-02`: single-lock ordered persist-before-broadcast,
//! active invocation delta buffer + CAS `log_blob`, `PersistingAssetStore` `on_saved`
//! `artifact.created` publishing, and `> 10,000`-event lag cutoff (`1013`).

use std::sync::Arc;

use flow_contracts::{
    ArtifactType, AssetKind, AssetStore, CardId, EphemeralEvent, EphemeralPayload, EventFilter,
    EventPayload, EventStore, LogStream, NewEvent, NodeId, RunId, SessionEvent, SessionId,
    StoredEvent, TurnId, WorkspacePaths,
};
use flow_daemon::{
    PersistingAssetStore, WorkspaceDb,
    db::ArtifactEventScope,
    event_store::{EventRecvOutcome, MAX_SUBSCRIBER_LAG_EVENTS, WS_CLOSE_CODE_LAGGED},
};
use sqlx::{SqlitePool, sqlite::SqliteConnectOptions};
use tempfile::TempDir;

#[tokio::test]
async fn single_lock_publish_commits_before_broadcast_with_monotonic_seq_and_scope()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = TempDir::new()?;
    let paths = WorkspacePaths::of(tmp.path());
    let ws_db = WorkspaceDb::connect(&paths.store_db).await?;
    let store = Arc::clone(ws_db.event_store());

    let reader_pool = SqlitePool::connect_with(
        SqliteConnectOptions::new()
            .filename(&paths.store_db)
            .read_only(true),
    )
    .await?;

    let mut rx = store.subscribe_lag_aware();
    let total_writers: u64 = 16;
    let observer = tokio::spawn(async move {
        let mut seen = Vec::with_capacity(usize::try_from(total_writers).unwrap_or(16));
        for expected_seq in 1..=total_writers {
            let EventRecvOutcome::Event(ev) = rx.recv().await else {
                return Err("unexpected lag cutoff or close".to_owned());
            };
            if ev.seq != expected_seq {
                return Err(format!("expected seq {expected_seq}, got {}", ev.seq));
            }
            let committed: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM events WHERE seq = ?1")
                .bind(i64::try_from(ev.seq).unwrap_or(0))
                .fetch_one(&reader_pool)
                .await
                .map_err(|e| e.to_string())?;
            if committed != 1 {
                return Err(format!(
                    "seq {} observed by subscriber before SQLite commit (count={committed})",
                    ev.seq
                ));
            }
            seen.push(*ev);
        }
        Ok::<Vec<StoredEvent>, String>(seen)
    });

    let root_session = SessionId::new("ses_root");
    let child_session = SessionId::new("ses_child");
    let path = vec![root_session.clone(), child_session.clone()];
    let mut handles = Vec::new();
    for idx in 1..=u32::try_from(total_writers)? {
        let store = Arc::clone(&store);
        let child_session = child_session.clone();
        let root_session = root_session.clone();
        let path = path.clone();
        handles.push(tokio::spawn(async move {
            let ev = NewEvent::session(
                child_session,
                Some(RunId::new("run_ord")),
                SessionEvent::RoundStarted { round: idx },
            )
            .with_turn(TurnId::new("trn_1"))
            .with_card(CardId::new("crd_1"))
            .with_node(NodeId::new("dev"))
            .with_invocation("inv_ord")
            .with_top_session(root_session)
            .with_session_path(path);
            store.append(ev).await
        }));
    }
    for handle in handles {
        handle.await??;
    }

    let observed = observer.await??;
    assert_eq!(observed.len(), usize::try_from(total_writers)?);

    let replayed = store.replay_for_invocation("inv_ord", 0, 50).await?;
    assert_eq!(replayed, observed);
    let sample = replayed.first().ok_or("missing replayed event")?;
    assert_eq!(sample.turn_id, Some(TurnId::new("trn_1")));
    assert_eq!(sample.card_id, Some(CardId::new("crd_1")));
    assert_eq!(sample.node_id, Some(NodeId::new("dev")));
    assert_eq!(sample.invocation_id.as_deref(), Some("inv_ord"));
    assert_eq!(sample.top_session_id, Some(root_session));
    assert_eq!(sample.session_path, Some(path));

    let plan_rows: Vec<(i64, i64, i64, String)> = sqlx::query_as(
        "EXPLAIN QUERY PLAN SELECT seq FROM events WHERE invocation_id = 'inv_ord' AND seq > 0 ORDER BY seq ASC LIMIT 10",
    )
    .fetch_all(ws_db.pool())
    .await?;
    assert!(
        plan_rows
            .iter()
            .any(|(_, _, _, detail)| detail.contains("idx_events_invocation_id")),
        "expected idx_events_invocation_id in query plan, got {plan_rows:?}"
    );
    Ok(())
}

#[tokio::test]
async fn active_invocation_buffers_deltas_for_late_followers_and_seals_joined_record_and_cas_log()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = TempDir::new()?;
    let paths = WorkspacePaths::of(tmp.path());
    let ws_db = WorkspaceDb::connect(&paths.store_db).await?;
    let store = ws_db.event_store();
    let asset_store = PersistingAssetStore::new(&paths.assets, ws_db.clone());

    sqlx::query(
        "INSERT INTO invocations (id, run_id, node_id, agent_id, iteration, started_at_utc_ms)
         VALUES ('inv_delta_1', 'run_1', 'dev', 'coder', 1, 1000)",
    )
    .execute(ws_db.pool())
    .await?;

    let mut frame_1 = EphemeralEvent::new(
        1001,
        "inv_delta_1",
        EphemeralPayload::ReasoningDelta {
            text: "plan A; ".to_owned(),
        },
    );
    frame_1.seq = 42; // Must be forced back to 0.
    frame_1.session_id = Some(SessionId::new("ses_1"));
    store.publish_ephemeral(frame_1);
    store.publish_ephemeral(EphemeralEvent::new(
        1002,
        "inv_delta_1",
        EphemeralPayload::TextDelta {
            text: "Hello ".to_owned(),
        },
    ));
    store.publish_ephemeral(EphemeralEvent::new(
        1003,
        "inv_delta_1",
        EphemeralPayload::Log {
            stream: LogStream::Stdout,
            line: "stdout line 1".to_owned(),
        },
    ));

    // Late follower attaches mid-invocation and receives buffered prefix + live deltas.
    let (snapshot, mut live_rx) = store.follow_invocation("inv_delta_1");
    let snap = snapshot.ok_or("expected active invocation snapshot")?;
    assert_eq!(snap.joined_reasoning, "plan A; ");
    assert_eq!(snap.joined_text, "Hello ");
    let catchup = snap.catchup_events(1004);
    assert_eq!(catchup.len(), 2);
    // The answer to a follow says it is the whole text so far; a live delta (below) does not.
    let whole: Vec<&EphemeralPayload> = catchup.iter().map(|e| &e.payload).collect();
    let (reasoning, text) = ("plan A; ".to_owned(), "Hello ".to_owned());
    assert_eq!(
        whole,
        [
            &EphemeralPayload::ReasoningSoFar { text: reasoning },
            &EphemeralPayload::TextSoFar { text }
        ]
    );
    assert!(
        catchup
            .iter()
            .all(|e| e.seq == 0 && e.session_id == Some(SessionId::new("ses_1")))
    );

    store.publish_ephemeral(EphemeralEvent::new(
        1005,
        "inv_delta_1",
        EphemeralPayload::ReasoningDelta {
            text: "plan B.".to_owned(),
        },
    ));
    store.publish_ephemeral(EphemeralEvent::new(
        1006,
        "inv_delta_1",
        EphemeralPayload::TextDelta {
            text: "world!".to_owned(),
        },
    ));
    store.publish_ephemeral(EphemeralEvent::new(
        1007,
        "inv_delta_1",
        EphemeralPayload::Log {
            stream: LogStream::Stderr,
            line: "stderr line 2\n".to_owned(),
        },
    ));

    let mut follower_reasoning = snap.joined_reasoning.clone();
    let mut follower_text = snap.joined_text.clone();
    for _ in 0..3 {
        let ev = live_rx.recv().await?;
        assert_eq!(ev.seq, 0);
        match ev.payload {
            EphemeralPayload::ReasoningDelta { text } => follower_reasoning.push_str(&text),
            EphemeralPayload::TextDelta { text } => follower_text.push_str(&text),
            EphemeralPayload::Log { .. }
            | EphemeralPayload::Progress { .. }
            | EphemeralPayload::InsideChanged { .. }
            | EphemeralPayload::ReplayDone
            | EphemeralPayload::TextSoFar { .. }
            | EphemeralPayload::ReasoningSoFar { .. } => {}
        }
    }
    assert_eq!(follower_reasoning, "plan A; plan B.");
    assert_eq!(follower_text, "Hello world!");

    let db_events_before: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM events")
        .fetch_one(ws_db.pool())
        .await?;
    assert_eq!(
        db_events_before, 0,
        "ephemeral deltas/logs must never insert DB events"
    );

    let node_id = NodeId::new("dev");
    let completed = store
        .finish_invocation_stream("inv_delta_1", Some((&asset_store, &node_id)))
        .await?
        .ok_or("expected completed invocation stream")?;
    assert_eq!(completed.joined_text, "Hello world!");
    assert_eq!(completed.joined_reasoning, "plan A; plan B.");
    let log_handle = completed.log_blob.ok_or("expected CAS log_blob handle")?;
    assert_eq!(log_handle.kind, AssetKind::Log);
    let raw_bytes = tokio::fs::read(asset_store.blob_path(&log_handle.hash)?).await?;
    assert_eq!(raw_bytes, b"stdout line 1\nstderr line 2\n");

    let db_events_after: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM events")
        .fetch_one(ws_db.pool())
        .await?;
    assert_eq!(
        db_events_after, 0,
        "raw invocation logs must write only to CAS log_blob"
    );

    let persisted_inv: (Option<String>, Option<String>, Option<String>) = sqlx::query_as(
        "SELECT final_text, reasoning_text, log_blob_hash FROM invocations WHERE id = 'inv_delta_1'",
    )
    .fetch_one(ws_db.pool())
    .await?;
    assert_eq!(
        persisted_inv,
        (
            Some("Hello world!".to_owned()),
            Some("plan A; plan B.".to_owned()),
            Some(log_handle.hash.as_str().to_owned()),
        )
    );
    assert!(store.follow_invocation("inv_delta_1").0.is_none());
    Ok(())
}

#[tokio::test]
async fn persisting_asset_store_on_saved_publishes_artifact_created_without_cas_event_imports()
-> Result<(), Box<dyn std::error::Error>> {
    let cas_cargo_toml = include_str!("../../flow-git-cas/Cargo.toml");
    assert!(
        !cas_cargo_toml.contains("flow-daemon"),
        "flow-git-cas must never depend on flow-daemon"
    );

    let tmp = TempDir::new()?;
    let paths = WorkspacePaths::of(tmp.path());
    let ws_db = WorkspaceDb::connect(&paths.store_db).await?;
    let mut rx = ws_db.event_store().subscribe_lag_aware();

    let session_id = SessionId::new("ses_art_1");
    let turn_id = TurnId::new("trn_art_1");
    let card_id = CardId::new("crd_art_1");
    let asset_store = PersistingAssetStore::new(&paths.assets, ws_db.clone()).with_artifact_events(
        ArtifactEventScope {
            session_id: session_id.clone(),
            run_id: Some(RunId::new("run_art_1")),
            turn_id: turn_id.clone(),
            card_id: Some(card_id.clone()),
            invocation_id: Some("inv_art_1".to_owned()),
            iteration: 2,
        },
    );

    let handle = asset_store
        .put_bytes(
            b"# Architecture Spec\n",
            "spec.md",
            AssetKind::Text,
            "text/markdown",
            &NodeId::new("architect"),
        )
        .await?;

    let EventRecvOutcome::Event(stored) = rx.recv().await else {
        return Err("expected live artifact.created event".into());
    };
    assert_eq!(stored.seq, 1);
    assert_eq!(stored.session_id, Some(session_id.clone()));
    assert_eq!(stored.turn_id, Some(turn_id.clone()));
    assert_eq!(stored.card_id, Some(card_id.clone()));
    assert_eq!(stored.invocation_id.as_deref(), Some("inv_art_1"));
    match &stored.payload {
        EventPayload::Session(SessionEvent::ArtifactCreated { artifact }) => {
            assert_eq!(artifact.blake3_hash, handle.hash);
            assert_eq!(artifact.size_bytes, handle.size_bytes);
            assert_eq!(artifact.name, "spec.md");
            assert_eq!(artifact.artifact_type, ArtifactType::Document);
            assert_eq!(artifact.session_id, session_id);
            assert_eq!(artifact.turn_id, turn_id);
            assert_eq!(artifact.card_id, Some(card_id));
        }
        other => return Err(format!("expected ArtifactCreated, got {other:?}").into()),
    }

    let replayed = ws_db
        .event_store()
        .replay(&EventFilter::default(), 0, 10)
        .await?;
    assert_eq!(replayed, vec![*stored]);
    Ok(())
}

#[tokio::test]
async fn subscriber_lagging_more_than_10000_events_is_flagged_for_close_code_1013()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = TempDir::new()?;
    let paths = WorkspacePaths::of(tmp.path());
    let ws_db = WorkspaceDb::connect(&paths.store_db).await?;
    let store = ws_db.event_store();

    let mut sub_within_limit = store.subscribe_lag_aware();
    let mut sub_exceeds_limit = store.subscribe_lag_aware();

    let session_id = SessionId::new("ses_lag");
    for round in 1..=u32::try_from(MAX_SUBSCRIBER_LAG_EVENTS)? {
        store
            .append(NewEvent::session(
                session_id.clone(),
                None,
                SessionEvent::RoundStarted { round },
            ))
            .await?;
    }

    assert!(!store.exceeds_lag_cutoff(0).await?);
    match sub_within_limit.recv().await {
        EventRecvOutcome::Event(first) => assert_eq!(first.seq, 1),
        other => {
            return Err(format!("10,000 events must not trigger lag cutoff, got {other:?}").into());
        }
    }

    // Push one more event (10,001 unread events for `sub_exceeds_limit`).
    store
        .append(NewEvent::session(
            session_id,
            None,
            SessionEvent::RoundStarted { round: 10_001 },
        ))
        .await?;

    assert!(store.exceeds_lag_cutoff(0).await?);
    assert!(!store.exceeds_lag_cutoff(1).await?);
    match sub_exceeds_limit.recv().await {
        EventRecvOutcome::LaggedCutoff {
            close_code,
            skipped,
        } => {
            assert_eq!(close_code, WS_CLOSE_CODE_LAGGED);
            assert_eq!(close_code, 1013);
            assert!(skipped > MAX_SUBSCRIBER_LAG_EVENTS, "skipped={skipped}");
        }
        other => return Err(format!("expected LaggedCutoff(1013), got {other:?}").into()),
    }
    Ok(())
}

mod support;

mod e2e_session_events {
    use std::{
        net::SocketAddr,
        path::{Path, PathBuf},
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
        time::Duration,
    };

    use async_trait::async_trait;
    use axum::{
        Router,
        body::{Body, to_bytes},
        http::{Method, Request, StatusCode, header},
    };
    use flow_contracts::{
        AgentConfigFile, AgentInvocation, AgentProfile, AgentToolName, CliProviderDetector,
        ComposedPromptBundle, EphemeralEvent, EphemeralPayload, EventFilter, EventPayload,
        EventStore, GateDecision, HarnessAdapter, HarnessDetection, HarnessId, LogStream, NodeId,
        QuotaStatus, RawLogChunk, RunId, Session, SessionEvent, SessionId, SessionStatus, StepId,
        StoredEvent, TokenUsage, ToolEndpoint, ToolGrantSet, WorkspacePaths,
        session_runtime::{ConcurrencySettings, InvocationKind, InvocationPlan},
        traits::{HarnessOutcome, HarnessRequest},
    };
    use flow_daemon::{
        AgentToolService, AppState, BuilderTokenStore, DaemonConfig, DaemonDb, InvocationRequest,
        InvocationRunner, LockOrigin, OriginPolicy, RunManager, WorkspaceStores, acquire_dir_lock,
        acquire_state_db_lock,
        agent_configs::persist_global_agent_profile_file_first,
        build_router, builder_runner, concurrency_pool, definitions, flow_configs,
        git_identity_cache,
        limit_holds::{LimitHoldScheduler, LimitProbe, ProbeResult},
        session_driver::SessionDrivers,
        triggers_service,
    };
    use serde_json::{Value, json};
    use tempfile::TempDir;
    use tokio::sync::mpsc;
    use tokio_util::sync::CancellationToken;
    use tower::ServiceExt;

    use crate::support;

    type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

    struct NoClis;

    #[async_trait]
    impl CliProviderDetector for NoClis {
        async fn detect(&self) -> Vec<HarnessDetection> {
            Vec::new()
        }
    }

    struct ClearProbe;

    #[async_trait]
    impl LimitProbe for ClearProbe {
        async fn probe(&self, _: &HarnessId, _: &WorkspacePaths) -> ProbeResult {
            ProbeResult::Clear
        }
    }

    struct MultiTurnFakeCli {
        tools: AgentToolService,
        workspaces: Arc<WorkspaceStores>,
        quota_once: AtomicBool,
    }

    fn git_run(dir: &Path, args: &[&str]) -> std::io::Result<()> {
        let st = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["-c", "user.name=T", "-c", "user.email=t@x.invalid"])
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .stdin(std::process::Stdio::null())
            .status()?;
        if st.success() {
            Ok(())
        } else {
            Err(std::io::Error::other(format!("git {args:?} failed: {st}")))
        }
    }

    #[async_trait]
    impl HarnessAdapter for MultiTurnFakeCli {
        async fn execute(
            &self,
            req: HarnessRequest,
            log_tx: mpsc::Sender<RawLogChunk>,
            _: CancellationToken,
        ) -> flow_contracts::ContractResult<HarnessOutcome> {
            let node = req.node_id.as_str();
            let is_consult = req
                .command_line
                .stdin
                .as_deref()
                .is_some_and(|s| s.contains("consults you while it works"))
                || req
                    .command_line
                    .args
                    .iter()
                    .any(|a| a.contains("consults you while it works"));
            if node == "n_quota" && !self.quota_once.swap(true, Ordering::SeqCst) {
                return Ok(HarnessOutcome {
                    exit_code: 1,
                    token_usage: TokenUsage::default(),
                    quota_status: QuotaStatus::Exhausted {
                        provider: "ClaudeCode".to_owned(),
                        reset_unix_ms: None,
                    },
                    stdout_json: None,
                    stdout_text: String::new(),
                    captured_files: Vec::new(),
                });
            }

            let ticket = req.tool_access.as_ref().map(|a| a.ticket.clone());
            let answer = if is_consult {
                "Proceed with work.txt.".to_owned()
            } else if node == "n_quota" {
                if let Some(t) = &ticket {
                    let save = json!({ "path": "notes/dev.md", "text": "Implementation note" });
                    let _ = self
                        .tools
                        .call(
                            &self.workspaces,
                            t.expose(),
                            AgentToolName::SaveArtifact,
                            save,
                        )
                        .await;
                }
                "Quota recovered.".to_owned()
            } else if node == "n_plan" {
                let cards = json!({
                    "cards": [
                        {
                            "code": "C-1",
                            "title": "Build note writer",
                            "brief": "Build note writer. Goal: Notes.",
                            "acceptance_criteria": "work.txt exists.",
                            "size": "S",
                            "depends_on_codes": [],
                            "tags": ["backend"]
                        },
                        {
                            "code": "C-2",
                            "title": "Draft scratch card",
                            "brief": "Extra card to edit and remove.",
                            "acceptance_criteria": "Removed.",
                            "size": "S",
                            "depends_on_codes": [],
                            "tags": ["backend"]
                        }
                    ]
                });
                cards.to_string()
            } else if node == "n_dev" {
                if let Some(t) = &ticket
                    && req.iteration == 1
                {
                    let ask = json!({ "agent_id": "n_qa", "question": "Ready for verification?" });
                    let _ = self
                        .tools
                        .call(&self.workspaces, t.expose(), AgentToolName::AskAgent, ask)
                        .await;
                }
                std::fs::write(
                    req.workdir.join("work.txt"),
                    format!("pass {}\n", req.iteration),
                )
                .map_err(|e| flow_contracts::ContractError::Other(e.to_string()))?;
                git_run(&req.workdir, &["add", "-A"])
                    .and_then(|()| git_run(&req.workdir, &["commit", "-q", "-m", "work"]))
                    .map_err(|e| flow_contracts::ContractError::Other(e.to_string()))?;
                format!("Implemented pass {}.", req.iteration)
            } else if node == "n_qa" {
                if req.iteration == 1 {
                    "rejected\nAdd second pass.".to_owned()
                } else {
                    "approved\nAll checks pass.\n\nFollow-ups\n- None.".to_owned()
                }
            } else if node == "n_int_qa" {
                "approved\nIntegrated cleanly.\n\nFollow-ups\n- None.".to_owned()
            } else {
                "Integration verified.".to_owned()
            };

            let _ = log_tx
                .send(RawLogChunk {
                    node_id: req.node_id.clone(),
                    stream: LogStream::Stderr,
                    bytes: b"fake-claude-stderr\n".to_vec(),
                    timestamp_unix_ms: 1,
                })
                .await;
            for line in [
                json!({
                    "type": "system",
                    "subtype": "init",
                    "session_id": "fake-claude-s1",
                    "model": "claude-sonnet-4-6"
                }),
                json!({
                    "type": "assistant",
                    "message": {
                        "model": "claude-sonnet-4-6",
                        "content": [
                            { "type": "thinking", "thinking": "Checking plan; " },
                            { "type": "text", "text": answer }
                        ]
                    }
                }),
                json!({
                    "type": "result",
                    "subtype": "success",
                    "is_error": false,
                    "result": answer,
                    "session_id": "fake-claude-s1",
                    "usage": { "input_tokens": 20, "output_tokens": 10 }
                }),
            ] {
                let _ = log_tx
                    .send(RawLogChunk {
                        node_id: req.node_id.clone(),
                        stream: LogStream::Stdout,
                        bytes: format!("{line}\n").into_bytes(),
                        timestamp_unix_ms: 1,
                    })
                    .await;
            }

            Ok(HarnessOutcome {
                exit_code: 0,
                token_usage: TokenUsage {
                    input_tokens: 20,
                    output_tokens: 10,
                },
                quota_status: QuotaStatus::Healthy,
                stdout_json: None,
                stdout_text: answer,
                captured_files: Vec::new(),
            })
        }
    }

    async fn req_json(
        router: &Router,
        addr: SocketAddr,
        method: Method,
        uri: &str,
        body: Option<Value>,
    ) -> TestResult<(StatusCode, Value)> {
        let b = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::HOST, addr.to_string())
            .header(header::ORIGIN, format!("http://{addr}"));
        let req = match body {
            Some(v) => b
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(serde_json::to_vec(&v)?))?,
            None => b.body(Body::empty())?,
        };
        let resp = router.clone().oneshot(req).await?;
        let status = resp.status();
        let bytes = to_bytes(resp.into_body(), 4 << 20).await?;
        Ok((
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        ))
    }

    fn flow_json() -> Value {
        json!({
            "schema_version": 1,
            "flow_id": "flw_eb_e2e",
            "name": "Event Bus E2E",
            "description": "",
            "is_template": false,
            "engine_class": "TurnRoundFlowEngine",
            "start_node": { "node_id": "start", "label": "Start", "position": { "x": 0, "y": 0 } },
            "end_node": { "node_id": "end", "label": "End", "position": { "x": 900, "y": 0 } },
            "rounds": [],
            "turns": [
                {
                    "id": "t1_spec",
                    "order_index": 1,
                    "title": "1 Spec",
                    "description": "",
                    "output_name": "spec",
                    "output_kind": "Text",
                    "skippable_when": "input_is_spec"
                },
                {
                    "id": "t2_plan",
                    "order_index": 2,
                    "title": "2 Plan",
                    "description": "",
                    "output_name": "cards",
                    "output_kind": "Cards",
                    "gate": { "kind": "select_items" }
                },
                {
                    "id": "t3_build",
                    "order_index": 3,
                    "title": "3 Build",
                    "description": "",
                    "output_name": "implementation",
                    "output_kind": "Code",
                    "step_mode": "per_card_loop"
                },
                {
                    "id": "t4_int",
                    "order_index": 4,
                    "title": "4 Integration",
                    "description": "",
                    "output_name": "integration",
                    "output_kind": "Any"
                }
            ],
            "inputs": [],
            "agents": [
                {
                    "node_id": "n_spec",
                    "label": "Spec",
                    "agent_id": "agt_eb_any",
                    "output_kind": "Text",
                    "turn_id": "t1_spec",
                    "position": { "x": 100, "y": 0 }
                },
                {
                    "node_id": "n_plan",
                    "label": "Planner",
                    "agent_id": "agt_eb_cards",
                    "output_kind": "Cards",
                    "turn_id": "t2_plan",
                    "position": { "x": 300, "y": 0 }
                },
                {
                    "node_id": "n_dev",
                    "label": "Dev",
                    "agent_id": "agt_eb_code",
                    "output_kind": "Code",
                    "turn_id": "t3_build",
                    "parent_loop_id": "lp_verify",
                    "position": { "x": 500, "y": 0 }
                },
                {
                    "node_id": "n_qa",
                    "label": "QA",
                    "agent_id": "agt_eb_qa",
                    "output_kind": "Verdict",
                    "turn_id": "t3_build",
                    "parent_loop_id": "lp_verify",
                    "position": { "x": 650, "y": 0 }
                },
                {
                    "node_id": "n_int",
                    "label": "Integrator",
                    "agent_id": "agt_eb_any",
                    "output_kind": "Any",
                    "turn_id": "t4_int",
                    "parent_loop_id": "lp_int",
                    "position": { "x": 800, "y": 0 }
                },
                {
                    "node_id": "n_int_qa",
                    "label": "Integration QA",
                    "agent_id": "agt_eb_qa",
                    "output_kind": "Verdict",
                    "turn_id": "t4_int",
                    "parent_loop_id": "lp_int",
                    "position": { "x": 950, "y": 0 }
                }
            ],
            "loops": [
                {
                    "node_id": "lp_verify",
                    "label": "lp_verify",
                    "turn_id": "t3_build",
                    "member_node_ids": ["n_dev", "n_qa"],
                    "policy": {
                        "max_iterations": 3,
                        "max_duration_ms": 120000,
                        "max_loop_tokens": 100000,
                        "max_run_tokens": null,
                        "break_on_quota_warning": false,
                        "until_data": [],
                        "exit_when": "approved == true"
                    },
                    "position": { "x": 450, "y": 0 }
                },
                {
                    "node_id": "lp_int",
                    "label": "lp_int",
                    "turn_id": "t4_int",
                    "member_node_ids": ["n_int", "n_int_qa"],
                    "policy": {
                        "max_iterations": 2,
                        "max_duration_ms": 120000,
                        "max_loop_tokens": 100000,
                        "max_run_tokens": null,
                        "break_on_quota_warning": false,
                        "until_data": [],
                        "exit_when": "approved == true"
                    },
                    "position": { "x": 750, "y": 0 }
                }
            ],
            "connections": [
                {
                    "id": "e1",
                    "from_node": "start",
                    "from_port": "out",
                    "to_node": "n_spec",
                    "to_port": "prompt",
                    "kind": "Forward",
                    "interaction": "OutputHandoff"
                },
                {
                    "id": "e2",
                    "from_node": "n_spec",
                    "from_port": "text",
                    "to_node": "n_plan",
                    "to_port": "prompt",
                    "kind": "Forward",
                    "interaction": "OutputHandoff"
                },
                {
                    "id": "e3",
                    "from_node": "n_plan",
                    "from_port": "text",
                    "to_node": "lp_verify",
                    "to_port": "in",
                    "kind": "Forward",
                    "interaction": "OutputHandoff"
                },
                {
                    "id": "e4",
                    "from_node": "lp_verify",
                    "from_port": "continue",
                    "to_node": "n_dev",
                    "to_port": "feedback",
                    "kind": "Forward",
                    "interaction": "OutputHandoff"
                },
                {
                    "id": "e5",
                    "from_node": "n_dev",
                    "from_port": "workspace",
                    "to_node": "n_qa",
                    "to_port": "workspace",
                    "kind": "Forward",
                    "interaction": "OutputHandoff"
                },
                {
                    "id": "e6",
                    "from_node": "n_qa",
                    "from_port": "text",
                    "to_node": "lp_verify",
                    "to_port": "feedback",
                    "kind": "LoopBack",
                    "interaction": "OutputHandoff"
                },
                {
                    "id": "e7",
                    "from_node": "lp_verify",
                    "from_port": "exit",
                    "to_node": "lp_int",
                    "to_port": "in",
                    "kind": "Forward",
                    "interaction": "OutputHandoff"
                },
                {
                    "id": "e8",
                    "from_node": "lp_int",
                    "from_port": "continue",
                    "to_node": "n_int",
                    "to_port": "feedback",
                    "kind": "Forward",
                    "interaction": "OutputHandoff"
                },
                {
                    "id": "e9",
                    "from_node": "n_int",
                    "from_port": "workspace",
                    "to_node": "n_int_qa",
                    "to_port": "workspace",
                    "kind": "Forward",
                    "interaction": "OutputHandoff"
                },
                {
                    "id": "e10",
                    "from_node": "n_int_qa",
                    "from_port": "text",
                    "to_node": "lp_int",
                    "to_port": "feedback",
                    "kind": "LoopBack",
                    "interaction": "OutputHandoff"
                }
            ],
            "talk_lines": [
                {
                    "id": "tl_dev_qa",
                    "from_node": "n_dev",
                    "to_node": "n_qa",
                    "direction": "two_way",
                    "turn_id": "t3_build"
                }
            ]
        })
    }

    #[tokio::test]
    async fn multi_turn_session_emits_ordered_scoped_events_and_ephemeral_deltas() -> TestResult {
        let tmp = TempDir::new()?;
        let root = std::fs::canonicalize(tmp.path())?;
        let (data, ws) = (root.join("data"), root.join("ws"));
        std::fs::create_dir_all(&ws)?;
        git_run(&ws, &["init", "-q", "-b", "main"])?;
        std::fs::write(ws.join("README.md"), "# Notes\n")?;
        git_run(&ws, &["add", "-A"])?;
        git_run(&ws, &["commit", "-q", "-m", "init"])?;

        let cfg = support::accepted(DaemonConfig {
            data_dir: data.clone(),
            git_config_global: support::test_git_config(),
            ..DaemonConfig::default()
        });
        let dir_lock = Arc::new(acquire_dir_lock(&data)?);
        let db_lock = acquire_state_db_lock(&data, LockOrigin::Daemon)?;
        let db = DaemonDb::connect(&db_lock.data_dir).await?;
        let harnesses = definitions::build_harness_registry(Some(&data));
        let git_cfg = cfg.git_config_global.ok_or("missing sandbox git config")?;
        let id_env = flow_git_cas::IdentityEnv::Sandbox {
            global_config: git_cfg,
        };
        let workspaces = Arc::new(
            WorkspaceStores::with_data_dir(db_lock.data_dir.clone()).with_identity_env(id_env),
        );
        let detection = support::nowhere_detection(&["ClaudeCode"]);
        let tools = AgentToolService::default();
        let holds =
            LimitHoldScheduler::new(db.clone(), Arc::clone(&workspaces), Arc::new(ClearProbe));
        let adapter: Arc<dyn HarnessAdapter> = Arc::new(MultiTurnFakeCli {
            tools: tools.clone(),
            workspaces: Arc::clone(&workspaces),
            quota_once: AtomicBool::new(false),
        });
        let addr: SocketAddr = "127.0.0.1:18080".parse()?;
        let runner = InvocationRunner {
            environment: Default::default(),
            holds: Some(holds.clone()),
            detection: Some(detection.clone()),
            harnesses: Arc::clone(&harnesses),
            adapter: Arc::clone(&adapter),
            tools: tools.clone(),
            endpoint: ToolEndpoint {
                base_url: format!("http://{addr}"),
            },
            helper: PathBuf::from("/nonexistent/prometheon-tool"),
            data_dir: Some(data.clone()),
        };
        let quota_runner = runner.clone();
        let concurrency = Arc::new(concurrency_pool::GlobalConcurrencyPool::new(
            ConcurrencySettings::default(),
        ));
        let run_manager = Arc::new(RunManager::new(
            Arc::clone(&concurrency),
            db.clone(),
            Arc::clone(&workspaces),
            runner,
            Arc::clone(&harnesses),
            detection.clone(),
        ));
        let session_drivers = SessionDrivers::default();
        let (mut cleared, drivers_watch) = (holds.cleared(), session_drivers.clone());
        let stop = CancellationToken::new();
        let stop_watch = stop.clone();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    c = cleared.changed() => if c.is_ok() { drivers_watch.wake_parked() } else { break },
                    () = stop_watch.cancelled() => break,
                }
            }
        });
        let id_probe = git_identity_cache::GitProbe {
            driver: run_manager.delivery_driver(),
        };
        let state = AppState {
            data_dir: data.clone(),
            listen_addr: addr,
            db: db.clone(),
            workspaces: Arc::clone(&workspaces),
            dir_lock: Arc::clone(&dir_lock),
            run_manager: Arc::clone(&run_manager),
            harness_adapter: adapter,
            harness_registry: Arc::clone(&harnesses),
            provider_detector: Arc::new(NoClis),
            detection_cache: detection,
            builder_tokens: BuilderTokenStore::new(),
            builder_streams: builder_runner::BuilderStreamHub::default(),
            tool_service: tools,
            limit_holds: holds.clone(),
            session_drivers: session_drivers.clone(),
            emergency_stop: Arc::default(),
            concurrency,
            settings_writes: Arc::default(),
            triggers: Arc::new(triggers_service::TriggerService::new(Arc::new(
                triggers_service::SystemClock::new(db.clone()),
            ))),
            git_identity: git_identity_cache::GitIdentityCache::boot(Arc::new(id_probe)).await,
            plugin_clone_dir: std::env::temp_dir(),
            environment: Arc::new(flow_daemon::env_policy::StartupEnvironment::load(&data)),
            attention: Arc::default(),
            chat_dispatch: Arc::default(),
            install: Arc::default(),
            plugin_host: Arc::default(),
            previews: Arc::new(flow_daemon::preview_manager::PreviewManager::new(Arc::new(
                flow_daemon::preview_manager::RecordingPreviewOpener::default(),
            ))),
        };
        let router = build_router(state, None, OriginPolicy::new(addr, &[]));

        for (id, contract) in [
            ("agt_eb_any", json!({ "kind": "any" })),
            ("agt_eb_cards", json!({ "kind": "cards" })),
            ("agt_eb_code", json!({ "kind": "code" })),
            ("agt_eb_qa", json!({ "kind": "verdict" })),
        ] {
            let profile: AgentProfile = serde_json::from_value(json!({
                "id": id,
                "project_id": null,
                "name": id,
                "role": "worker",
                "avatar_cas_hash": null,
                "runtime": {
                    "runtime_kind": "cli_harness",
                    "provider": "ClaudeCode",
                    "model": "claude-sonnet-4-6",
                    "effort": null,
                    "system_prompt": "",
                    "main_prompt": "Run",
                    "tools": { "read": true, "edit": true, "shell": true, "web": false, "library_item_ids": [] }
                },
                "output_contract": contract,
                "budgets": { "timeout_secs": 60, "max_turns": null, "max_consults": null },
                "created_at_utc_ms": 1,
                "updated_at_utc_ms": 1
            }))?;
            persist_global_agent_profile_file_first(
                &db,
                &data,
                &profile,
                harnesses.as_ref(),
                false,
                None,
            )
            .await
            .map_err(|e| format!("{e:?}"))?;
        }

        std::fs::create_dir_all(data.join("flows"))?;
        std::fs::write(
            data.join("flows/flw_eb_e2e.json"),
            serde_json::to_vec_pretty(&flow_json())?,
        )?;
        flow_configs::sync_disk_flows_into_db(&db, &data).await?;

        let (st, proj) = req_json(
            &router,
            addr,
            Method::POST,
            "/api/projects",
            Some(json!({ "name": "Notes", "description": "", "root_path": ws })),
        )
        .await?;
        assert_eq!(st, StatusCode::CREATED, "{proj}");

        let ws_store = workspaces.open(&ws).await?;
        let mut eph_rx = ws_store.db().event_store().subscribe_ephemeral();
        let eph_stop = stop.clone();
        let eph_task = tokio::spawn(async move {
            let mut frames: Vec<EphemeralEvent> = Vec::new();
            loop {
                tokio::select! {
                    recv = eph_rx.recv() => match recv {
                        Ok(f) => frames.push(f),
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    },
                    () = eph_stop.cancelled() => break,
                }
            }
            frames
        });

        let (st, launched) = req_json(
            &router,
            addr,
            Method::POST,
            "/api/sessions",
            Some(json!({
                "project_id": proj["id"],
                "flow_id": "flw_eb_e2e",
                "title": "Notes",
                "brief": "Goal: Notes.",
                "yolo_enabled": false,
                "input_is_spec": true,
                "turns": []
            })),
        )
        .await?;
        assert_eq!(st, StatusCode::CREATED, "{launched}");
        let sid_str = launched["id"]
            .as_str()
            .ok_or("missing session id")?
            .to_owned();
        let sid = SessionId::new(&sid_str);

        // Wait for t2_plan's SelectItems gate to open with C-1 and C-2.
        let (plan_session, gate) = {
            let mut found = None;
            for _ in 0..200 {
                let (_, body) = req_json(
                    &router,
                    addr,
                    Method::GET,
                    &format!("/api/sessions/{sid_str}"),
                    None,
                )
                .await?;
                let s: Session = serde_json::from_value(body)?;
                let open: Vec<_> = ws_store
                    .db()
                    .list_gates(Some(&sid))
                    .await?
                    .into_iter()
                    .filter_map(|(g, is_open)| is_open.then_some(g))
                    .collect();
                if s.cards.len() == 2
                    && let Some(g) = open.into_iter().next()
                {
                    found = Some((s, g));
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            found.ok_or("timed out waiting for t2_plan SelectItems gate")?
        };

        let turn_for = |step: &str| -> TestResult<_> {
            Ok(plan_session
                .turns
                .iter()
                .find(|t| t.step_id.as_ref() == Some(&StepId::new(step)))
                .ok_or_else(|| format!("missing turn for {step}"))?
                .id
                .clone())
        };
        let t_skip_id = turn_for("t1_spec")?;
        let t_plan_id = turn_for("t2_plan")?;
        let t_build_id = turn_for("t3_build")?;
        let t_int_id = turn_for("t4_int")?;

        let c1_id = plan_session
            .cards
            .iter()
            .find(|c| c.code == "C-1")
            .ok_or("missing C-1")?
            .id
            .clone();
        let c2_id = plan_session
            .cards
            .iter()
            .find(|c| c.code == "C-2")
            .ok_or("missing C-2")?
            .id
            .clone();

        // Edit C-2 (CardUpdated) and delete C-2 (CardDeleted) before approving the plan gate.
        let (st, edited) = req_json(
            &router,
            addr,
            Method::PATCH,
            &format!("/api/sessions/{sid_str}/cards/{c2_id}"),
            Some(json!({ "title": "Draft scratch card edited" })),
        )
        .await?;
        assert_eq!(st, StatusCode::OK, "{edited}");

        let (st, deleted) = req_json(
            &router,
            addr,
            Method::DELETE,
            &format!("/api/sessions/{sid_str}/cards/{c2_id}"),
            None,
        )
        .await?;
        assert_eq!(st, StatusCode::OK, "{deleted}");

        // Exercise a session-scoped invocation hitting a CLI quota hold (`LimitHit`) and
        // clearing via `/api/limits/Hermes/try-now` (`LimitCleared`).
        let q_agent: AgentConfigFile = serde_json::from_value(json!({
            "schema_version": 1,
            "agent_id": "agt_eb_any",
            "name": "agt_eb_any",
            "role": "worker",
            "category": "Cli",
            "harness_class": "ClaudeCodeHarness",
            "provider": "ClaudeCode",
            "model": "claude-sonnet-4-6",
            "system_prompt": "",
            "main_prompt": "",
            "output_contract": { "kind": "any" },
            "tools": { "read": true, "edit": false, "shell": false, "web": false, "library_item_ids": [] },
            "fallback_models": [],
            "fallback_when_judging": false,
            "capabilities": [],
            "budgets": { "timeout_secs": 60 }
        }))?;
        let q_inv: AgentInvocation = serde_json::from_value(json!({
            "system_prompt": "",
            "prompt": "Quota check",
            "conversation": { "mode": "fresh" },
            "permissions": q_agent.tools,
            "working_dir": ws,
            "extra_dirs": [],
            "mcp_servers": [],
            "scratch_dir": ws.join(".prometheon")
        }))?;
        let q_req = InvocationRequest {
            plan: InvocationPlan {
                invocation_id: "inv_quota_1".to_owned(),
                kind: InvocationKind::Work,
                run_id: RunId::new("run_quota_1"),
                node_id: NodeId::new("n_quota"),
                agent_id: q_agent.agent_id.clone(),
                iteration: 1,
                session_id: Some(sid.clone()),
                turn_id: Some(t_plan_id.clone()),
                card_id: Some(c1_id.clone()),
                parent_invocation_id: None,
                conversation_id: None,
                budgets: q_agent.budgets.clone(),
                invocation: q_inv,
                agent_snapshot: q_agent,
                prompt: ComposedPromptBundle::default(),
                grants: ToolGrantSet {
                    tools: vec![AgentToolName::SaveArtifact],
                    ask_agents: Vec::new(),
                    writable_paths: vec!["notes".to_owned()],
                },
                expected_output: None,
                start_ref: None,
            },
            owned_paths: None,
            check_command: None,
            publish_node_events: true,
            cancel: CancellationToken::new(),
            coordinator: None,
        };
        let q_store = Arc::clone(&ws_store);
        let q_task = tokio::spawn(async move { quota_runner.run(&q_store, q_req).await });

        let mut hold_seen = false;
        for _ in 0..200 {
            if holds
                .list()
                .await
                .iter()
                .any(|h| h.harness_id == HarnessId::new("ClaudeCode") && !h.waiting.is_empty())
            {
                hold_seen = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(
            hold_seen,
            "expected ClaudeCode limit hold with waiting invocation"
        );

        let (st, cleared_body) = req_json(
            &router,
            addr,
            Method::POST,
            "/api/limits/ClaudeCode/try-now",
            None,
        )
        .await?;
        assert_eq!(st, StatusCode::OK, "{cleared_body}");
        let q_res = tokio::time::timeout(Duration::from_secs(10), q_task).await??;
        assert_eq!(q_res.error_class, None);

        let (st, decided) = req_json(
            &router,
            addr,
            Method::POST,
            &format!("/api/sessions/{sid_str}/gates/{}/decide", gate.gate_id),
            Some(json!({
                "expected_version": gate.version,
                "decision": GateDecision::Select {
                    item_ids: vec![c1_id.to_string()]
                }
            })),
        )
        .await?;
        assert_eq!(st, StatusCode::ACCEPTED, "{decided}");

        // Wait for t3_build (2 loop iterations) and t4_int to complete the session.
        let mut completed = false;
        for _ in 0..400 {
            let (_, body) = req_json(
                &router,
                addr,
                Method::GET,
                &format!("/api/sessions/{sid_str}"),
                None,
            )
            .await?;
            if body["status"] == json!(SessionStatus::Completed) && !session_drivers.driving(&sid) {
                completed = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(completed, "session never reached Completed");

        stop.cancel();
        let eph_frames = eph_task.await?;
        assert!(
            eph_frames.iter().all(|f| f.seq == 0),
            "ephemeral frames must carry seq == 0"
        );
        assert!(
            eph_frames.iter().any(|f| {
                f.session_id.as_ref() == Some(&sid)
                    && matches!(f.payload, EphemeralPayload::ReasoningDelta { .. })
            }),
            "expected live ReasoningDelta ephemeral frame"
        );
        assert!(
            eph_frames.iter().any(|f| {
                f.session_id.as_ref() == Some(&sid)
                    && matches!(f.payload, EphemeralPayload::TextDelta { .. })
            }),
            "expected live TextDelta ephemeral frame"
        );
        assert!(
            eph_frames
                .iter()
                .any(|f| matches!(f.payload, EphemeralPayload::Log { .. })),
            "expected live Log ephemeral frame"
        );

        let replayed: Vec<StoredEvent> = ws_store
            .db()
            .event_store()
            .replay(
                &EventFilter {
                    session_id: Some(sid.clone()),
                    run_id: None,
                },
                0,
                u32::MAX,
            )
            .await?;

        for (w_prev, w_next) in replayed.iter().zip(replayed.iter().skip(1)) {
            assert!(w_prev.seq < w_next.seq, "seq must strictly increase");
        }
        assert!(
            replayed.iter().all(|e| e.session_id.as_ref() == Some(&sid)),
            "every session-replayed event must carry session_id"
        );

        let find_pos = |pred: &dyn Fn(&StoredEvent) -> bool, label: &str| -> TestResult<usize> {
            replayed
                .iter()
                .position(pred)
                .ok_or_else(|| format!("missing expected event: {label}").into())
        };

        let p_started = find_pos(
            &|e| {
                matches!(
                    e.payload,
                    EventPayload::Session(SessionEvent::SessionStarted { .. })
                )
            },
            "SessionStarted",
        )?;
        let p_skipped = find_pos(
            &|e| {
                e.turn_id == Some(t_skip_id.clone())
                    && matches!(
                        e.payload,
                        EventPayload::Session(SessionEvent::TurnSkipped { .. })
                    )
            },
            "TurnSkipped(t1_spec)",
        )?;
        let p_plan_start = find_pos(
            &|e| {
                e.turn_id == Some(t_plan_id.clone())
                    && matches!(
                        e.payload,
                        EventPayload::Session(SessionEvent::TurnStarted { .. })
                    )
            },
            "TurnStarted(t2_plan)",
        )?;
        let p_card_created = find_pos(
            &|e| {
                e.turn_id == Some(t_plan_id.clone())
                    && e.card_id == Some(c1_id.clone())
                    && matches!(
                        e.payload,
                        EventPayload::Session(SessionEvent::CardCreated { .. })
                    )
            },
            "CardCreated(C-1)",
        )?;
        let p_gate_open = find_pos(
            &|e| {
                e.turn_id == Some(t_plan_id.clone())
                    && matches!(
                        e.payload,
                        EventPayload::Session(SessionEvent::GateOpened { .. })
                    )
            },
            "GateOpened(t2_plan)",
        )?;
        let p_card_updated = find_pos(
            &|e| {
                e.card_id == Some(c2_id.clone())
                    && matches!(
                        &e.payload,
                        EventPayload::Session(SessionEvent::CardUpdated { changed_fields, .. })
                            if changed_fields.iter().any(|f| f == "title")
                    )
            },
            "CardUpdated(C-2)",
        )?;
        let p_card_deleted = find_pos(
            &|e| {
                e.card_id == Some(c2_id.clone())
                    && matches!(
                        e.payload,
                        EventPayload::Session(SessionEvent::CardDeleted { .. })
                    )
            },
            "CardDeleted(C-2)",
        )?;
        let p_limit_hit = find_pos(
            &|e| {
                e.turn_id == Some(t_plan_id.clone())
                    && e.card_id == Some(c1_id.clone())
                    && e.node_id == Some(NodeId::new("n_quota"))
                    && e.invocation_id.as_deref() == Some("inv_quota_1")
                    && matches!(
                        e.payload,
                        EventPayload::Session(SessionEvent::LimitHit { .. })
                    )
            },
            "LimitHit(Hermes)",
        )?;
        let p_limit_cleared = find_pos(
            &|e| {
                matches!(
                    e.payload,
                    EventPayload::Session(SessionEvent::LimitCleared { .. })
                )
            },
            "LimitCleared(Hermes)",
        )?;
        let p_gate_resolved = find_pos(
            &|e| {
                e.turn_id == Some(t_plan_id.clone())
                    && matches!(
                        e.payload,
                        EventPayload::Session(SessionEvent::GateResolved { .. })
                    )
            },
            "GateResolved(t2_plan)",
        )?;
        let p_round_1 = find_pos(
            &|e| {
                matches!(
                    e.payload,
                    EventPayload::Session(SessionEvent::RoundStarted { round: 1 })
                )
            },
            "RoundStarted(1)",
        )?;
        let p_inv_started = find_pos(
            &|e| {
                e.turn_id == Some(t_build_id.clone())
                    && e.card_id == Some(c1_id.clone())
                    && e.node_id == Some(NodeId::new("n_dev"))
                    && e.run_id.is_some()
                    && e.invocation_id.is_some()
                    && matches!(
                        e.payload,
                        EventPayload::Session(SessionEvent::InvocationStarted { .. })
                    )
            },
            "InvocationStarted(n_dev)",
        )?;
        let p_tool_called = find_pos(
            &|e| {
                e.turn_id == Some(t_plan_id.clone())
                    && e.card_id == Some(c1_id.clone())
                    && e.node_id == Some(NodeId::new("n_quota"))
                    && e.invocation_id.as_deref() == Some("inv_quota_1")
                    && matches!(
                        e.payload,
                        EventPayload::Session(SessionEvent::ToolCalled {
                            tool: AgentToolName::SaveArtifact,
                            ..
                        })
                    )
            },
            "ToolCalled(SaveArtifact)",
        )?;
        let p_artifact = find_pos(
            &|e| {
                e.turn_id == Some(t_plan_id.clone())
                    && e.card_id == Some(c1_id.clone())
                    && e.node_id == Some(NodeId::new("n_quota"))
                    && e.invocation_id.as_deref() == Some("inv_quota_1")
                    && matches!(
                        e.payload,
                        EventPayload::Session(SessionEvent::ArtifactCreated { .. })
                    )
            },
            "ArtifactCreated(notes/dev.md)",
        )?;
        let p_tool_returned = find_pos(
            &|e| {
                e.turn_id == Some(t_plan_id.clone())
                    && e.card_id == Some(c1_id.clone())
                    && e.node_id == Some(NodeId::new("n_quota"))
                    && e.invocation_id.as_deref() == Some("inv_quota_1")
                    && matches!(
                        e.payload,
                        EventPayload::Session(SessionEvent::ToolReturned {
                            tool: AgentToolName::SaveArtifact,
                            is_error: false,
                            ..
                        })
                    )
            },
            "ToolReturned(SaveArtifact)",
        )?;
        let p_ask_tool_called = find_pos(
            &|e| {
                e.turn_id == Some(t_build_id.clone())
                    && e.card_id == Some(c1_id.clone())
                    && e.node_id == Some(NodeId::new("n_dev"))
                    && e.invocation_id.is_some()
                    && matches!(
                        e.payload,
                        EventPayload::Session(SessionEvent::ToolCalled {
                            tool: AgentToolName::AskAgent,
                            ..
                        })
                    )
            },
            "ToolCalled(AskAgent)",
        )?;
        let p_consult_asked = find_pos(
            &|e| {
                e.turn_id == Some(t_build_id.clone())
                    && e.card_id == Some(c1_id.clone())
                    && e.node_id == Some(NodeId::new("n_dev"))
                    && e.invocation_id.is_some()
                    && matches!(
                        e.payload,
                        EventPayload::Session(SessionEvent::ConsultAsked { .. })
                    )
            },
            "ConsultAsked(n_dev->n_qa)",
        )?;
        let p_consult_answered = find_pos(
            &|e| {
                e.turn_id == Some(t_build_id.clone())
                    && e.card_id == Some(c1_id.clone())
                    && e.node_id == Some(NodeId::new("n_qa"))
                    && e.invocation_id.is_some()
                    && matches!(
                        e.payload,
                        EventPayload::Session(SessionEvent::ConsultAnswered { .. })
                    )
            },
            "ConsultAnswered(n_qa->n_dev)",
        )?;
        let p_ask_tool_returned = find_pos(
            &|e| {
                e.turn_id == Some(t_build_id.clone())
                    && e.card_id == Some(c1_id.clone())
                    && e.node_id == Some(NodeId::new("n_dev"))
                    && e.invocation_id.is_some()
                    && matches!(
                        e.payload,
                        EventPayload::Session(SessionEvent::ToolReturned {
                            tool: AgentToolName::AskAgent,
                            is_error: false,
                            ..
                        })
                    )
            },
            "ToolReturned(AskAgent)",
        )?;
        let p_inv_finished = find_pos(
            &|e| {
                e.turn_id == Some(t_build_id.clone())
                    && e.card_id == Some(c1_id.clone())
                    && e.node_id == Some(NodeId::new("n_dev"))
                    && e.invocation_id.is_some()
                    && matches!(
                        e.payload,
                        EventPayload::Session(SessionEvent::InvocationFinished {
                            succeeded: true,
                            ..
                        })
                    )
            },
            "InvocationFinished(n_dev)",
        )?;
        let p_handoff = find_pos(
            &|e| {
                e.turn_id == Some(t_build_id.clone())
                    && e.card_id == Some(c1_id.clone())
                    && e.node_id == Some(NodeId::new("n_dev"))
                    && matches!(
                        &e.payload,
                        EventPayload::Session(SessionEvent::HandoffSent { from_node, to_node, .. })
                            if from_node == &NodeId::new("n_dev") && to_node == &NodeId::new("n_qa")
                    )
            },
            "HandoffSent(n_dev->n_qa)",
        )?;
        let p_loop_1 = find_pos(
            &|e| {
                e.turn_id == Some(t_build_id.clone())
                    && e.card_id == Some(c1_id.clone())
                    && e.node_id == Some(NodeId::new("lp_verify"))
                    && matches!(
                        e.payload,
                        EventPayload::Session(SessionEvent::LoopIteration { iteration: 1, .. })
                    )
            },
            "LoopIteration(1)",
        )?;
        let p_loop_2 = find_pos(
            &|e| {
                e.turn_id == Some(t_build_id.clone())
                    && e.card_id == Some(c1_id.clone())
                    && e.node_id == Some(NodeId::new("lp_verify"))
                    && matches!(
                        e.payload,
                        EventPayload::Session(SessionEvent::LoopIteration { iteration: 2, .. })
                    )
            },
            "LoopIteration(2)",
        )?;
        let p_output_checked = find_pos(
            &|e| {
                e.turn_id == Some(t_build_id.clone())
                    && e.card_id == Some(c1_id.clone())
                    && e.run_id.is_some()
                    && matches!(
                        e.payload,
                        EventPayload::Session(SessionEvent::OutputChecked { .. })
                    )
            },
            "OutputChecked(t3_build)",
        )?;
        let p_card_moved = find_pos(
            &|e| {
                e.card_id == Some(c1_id.clone())
                    && matches!(
                        e.payload,
                        EventPayload::Session(SessionEvent::CardMoved { .. })
                    )
            },
            "CardMoved(C-1)",
        )?;
        let p_turn_progress = find_pos(
            &|e| {
                e.turn_id == Some(t_build_id.clone())
                    && matches!(
                        e.payload,
                        EventPayload::Session(SessionEvent::TurnProgress {
                            done: 1,
                            total: 1,
                            ..
                        })
                    )
            },
            "TurnProgress(1/1)",
        )?;
        let p_int_result = find_pos(
            &|e| {
                e.turn_id == Some(t_int_id.clone())
                    && e.card_id.is_some()
                    && matches!(
                        e.payload,
                        EventPayload::Session(SessionEvent::IntegrationResult {
                            round: 1,
                            passed: true,
                            ..
                        })
                    )
            },
            "IntegrationResult(t4_int)",
        )?;
        let p_session_finished = find_pos(
            &|e| {
                matches!(
                    e.payload,
                    EventPayload::Session(SessionEvent::SessionFinished { .. })
                )
            },
            "SessionFinished",
        )?;

        let p_usage = find_pos(
            &|e| {
                e.turn_id == Some(t_build_id.clone())
                    && e.card_id == Some(c1_id.clone())
                    && e.node_id == Some(NodeId::new("n_dev"))
                    && e.invocation_id.is_some()
                    && matches!(
                        e.payload,
                        EventPayload::Session(SessionEvent::UsageRecorded { .. })
                    )
            },
            "UsageRecorded(n_dev)",
        )?;
        let p_card_merged = find_pos(
            &|e| {
                e.card_id == Some(c1_id.clone())
                    && matches!(
                        e.payload,
                        EventPayload::Session(SessionEvent::CardMerged { .. })
                    )
            },
            "CardMerged(C-1)",
        )?;
        let p_int_card = find_pos(
            &|e| {
                e.card_id.is_some()
                    && matches!(
                        e.payload,
                        EventPayload::Session(SessionEvent::IntegrationCardAdded { round: 1, .. })
                    )
            },
            "IntegrationCardAdded(1)",
        )?;

        assert!(p_started < p_round_1 && p_round_1 < p_plan_start);
        assert!(p_skipped < p_gate_open);
        assert!(p_plan_start < p_card_created && p_card_created < p_gate_open);
        assert!(p_gate_open < p_card_updated && p_card_updated < p_card_deleted);
        assert!(p_card_deleted < p_limit_hit && p_limit_hit < p_limit_cleared);
        assert!(p_limit_cleared < p_tool_called);
        assert!(p_tool_called < p_artifact && p_artifact < p_tool_returned);
        assert!(p_tool_returned < p_gate_resolved && p_gate_resolved < p_inv_started);
        assert!(p_inv_started < p_ask_tool_called && p_ask_tool_called < p_consult_asked);
        assert!(p_consult_asked < p_consult_answered && p_consult_answered < p_ask_tool_returned);
        assert!(p_ask_tool_returned < p_usage && p_usage < p_inv_finished);
        assert!(p_inv_finished < p_handoff);
        assert!(p_loop_1 < p_loop_2 && p_loop_2 < p_output_checked);
        assert!(p_card_merged < p_int_card && p_int_card < p_int_result);
        assert!(p_card_moved < p_int_result && p_turn_progress < p_int_result);
        assert!(p_int_result < p_session_finished);

        let inv_row: (Option<String>, Option<String>, Option<String>) = sqlx::query_as(
            "SELECT final_text, reasoning_text, log_blob_hash FROM invocations WHERE id = 'inv_quota_1'",
        )
        .fetch_one(ws_store.db().pool())
        .await?;
        assert_eq!(inv_row.0.as_deref(), Some("Quota recovered."));
        assert_eq!(inv_row.1.as_deref(), Some("Checking plan; "));
        assert!(
            inv_row.2.is_some(),
            "expected sealed CAS log_blob_hash on invocation"
        );

        holds.shutdown();
        workspaces.close_all().await;
        db.pool().close().await;
        db_lock.guard.release();
        dir_lock.release();
        Ok(())
    }
}
