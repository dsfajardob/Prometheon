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
            | EphemeralPayload::InsideChanged { .. } => {}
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
