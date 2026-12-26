#![cfg(unix)]
#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! HANDOVER-03: the `handovers` table of the workspace store. A handover is stored with its
//! event in one transaction and announced after the commit, each loop pass of a step keeps its
//! own, the prose note leaves the app's note as it was, and deleting a top session takes its
//! tree's handovers and their folders along.

use std::{collections::BTreeMap, num::NonZeroU32};

use flow_contracts::{
    AgentAttribution, AgentId, BreakReason, CardExecutionState, ChildHandoverStatus, EventPayload,
    EventStore as _, FlowId, HandoverBranchDelivery, HandoverRecord, HarnessId,
    NodeExecutionSnapshot, NodeId, NodeRunStatus, QuotaStatus, RunId, SessionCheckpoint,
    SessionEvent, SessionId, TokenUsage, TurnId, WorkspacePaths,
};
use flow_daemon::WorkspaceDb;
use flow_engine::SECRET_REMOVED_MARK;
use serde_json::json;
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn std::error::Error>>;

const SECRET: &str = "ghp_123456789012345678901234567890123456";

fn record(child: &str, parent: &str, top: &str, iteration: u32) -> HandoverRecord {
    HandoverRecord {
        child_session_id: SessionId::new(child),
        parent_session_id: SessionId::new(parent),
        top_session_id: SessionId::new(top),
        parent_node_id: NodeId::new("art"),
        parent_round: 1,
        parent_iteration: iteration,
        attempt: NonZeroU32::MIN,
        flow_id: FlowId::new("flw_art"),
        status: ChildHandoverStatus::Completed,
        reason: None,
        values: BTreeMap::from([("spec".to_owned(), json!("a calm board"))]),
        deliveries: vec![HandoverBranchDelivery {
            folder_id: "fld_app".to_owned(),
            branch: "prometheon/session-0123abcd".to_owned(),
            start_commit: "a".repeat(40),
            head_commit: "b".repeat(40),
        }],
        assets: Vec::new(),
        deterministic_note: format!("Done in pass {iteration}."),
        open_items: vec!["C-2 is not done".to_owned()],
        note_text: None,
        note_attribution: None,
        created_at_utc_ms: 1_000 + i64::from(iteration),
    }
}

async fn open(ws: &TempDir) -> Result<WorkspaceDb, Box<dyn std::error::Error>> {
    Ok(WorkspaceDb::connect(&WorkspacePaths::of(ws.path()).store_db).await?)
}

async fn count(db: &WorkspaceDb, sql: &'static str) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(sql).fetch_one(db.pool()).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_handover_and_its_event_commit_together_before_the_broadcast() -> TestResult {
    let ws = TempDir::new()?;
    let db = open(&ws).await?;
    let store = WorkspacePaths::of(ws.path()).store_db;
    let mut events = db.event_store().subscribe();
    // Whoever hears the event finds the handover in the store, read-only.
    let listener = tokio::spawn(async move {
        let heard = events.recv().await?;
        let reader = WorkspaceDb::connect_readonly(&store)
            .await?
            .ok_or("old store")?;
        let found = reader.get_handover(&SessionId::new("ses_c1")).await?;
        Ok::<_, Box<dyn std::error::Error + Send + Sync>>((heard, found))
    });
    let mut made = record("ses_c1", "ses_top", "ses_top", 1);
    made.deterministic_note = format!("Uses {SECRET} once.");
    let run = RunId::new("run_1");
    assert!(db.insert_handover_with_event(&made, Some(&run)).await?);
    let (heard, found) = listener.await?.map_err(|e| e.to_string())?;
    let stored = HandoverRecord {
        deterministic_note: format!("Uses {SECRET_REMOVED_MARK} once."),
        ..made.clone()
    };
    assert_eq!(found, Some(stored));
    assert_eq!(heard.session_id, Some(SessionId::new("ses_top")));
    assert_eq!(
        (heard.run_id, heard.node_id),
        (Some(run), Some(NodeId::new("art")))
    );
    let EventPayload::Session(SessionEvent::HandoverMade {
        child_session_id,
        status,
        ..
    }) = heard.payload
    else {
        return Err("not a handover event".into());
    };
    assert_eq!(
        (child_session_id.as_str(), status),
        ("ses_c1", ChildHandoverStatus::Completed)
    );

    // A child hands over once; an event that cannot be stored leaves no handover behind.
    assert!(!db.insert_handover_with_event(&made, None).await?);
    sqlx::raw_sql(
        "CREATE TRIGGER no_handover_event BEFORE INSERT ON events
         WHEN NEW.kind = 'session.handover_made' BEGIN SELECT RAISE(ABORT, 'refused'); END",
    )
    .execute(db.pool())
    .await?;
    let refused = record("ses_c2", "ses_top", "ses_top", 2);
    assert!(db.insert_handover_with_event(&refused, None).await.is_err());
    assert_eq!(db.get_handover(&refused.child_session_id).await?, None);
    let sql = "SELECT COUNT(*) FROM events WHERE kind = 'session.handover_made'";
    assert_eq!(count(&db, sql).await?, 1);
    Ok(())
}

#[tokio::test]
async fn two_loop_passes_of_one_step_keep_two_handovers() -> TestResult {
    let ws = TempDir::new()?;
    let db = open(&ws).await?;
    // (child, parent, loop pass): two passes of `art` in round 1, and another parent's child.
    let rows = [
        ("ses_p2", "ses_top", 2),
        ("ses_p1", "ses_top", 1),
        ("ses_x1", "ses_other", 1),
    ];
    for (child, parent, pass) in rows {
        let made = record(child, parent, parent, pass);
        assert!(db.insert_handover_with_event(&made, None).await?, "{child}");
    }
    let store = WorkspacePaths::of(ws.path()).store_db;
    let reader = WorkspaceDb::connect_readonly(&store)
        .await?
        .ok_or("old store")?;
    let listed = reader.list_handovers(&SessionId::new("ses_top")).await?;
    let passes: Vec<(&str, u32)> = (listed.iter())
        .map(|h| (h.child_session_id.as_str(), h.parent_iteration))
        .collect();
    assert_eq!(passes, [("ses_p1", 1), ("ses_p2", 2)]);
    Ok(())
}

#[tokio::test]
async fn the_prose_note_changes_only_the_note_and_who_wrote_it() -> TestResult {
    let ws = TempDir::new()?;
    let db = open(&ws).await?;
    let made = record("ses_c1", "ses_top", "ses_top", 1);
    assert!(db.insert_handover_with_event(&made, None).await?);
    let by = AgentAttribution {
        agent_id: AgentId::new("agt_writer"),
        agent_name: "Writer".to_owned(),
        harness_id: HarnessId::new("Hermes"),
        harness_display_name: "Hermes".to_owned(),
        model_id: None,
    };
    let prose = format!("The board is calm; {SECRET} was used.");
    assert!(
        db.update_handover_prose(&made.child_session_id, &prose, &by)
            .await?
    );
    let unknown = SessionId::new("ses_none");
    assert!(!db.update_handover_prose(&unknown, &prose, &by).await?);
    let expected = HandoverRecord {
        note_text: Some(format!(
            "The board is calm; {SECRET_REMOVED_MARK} was used."
        )),
        note_attribution: Some(by),
        ..made.clone()
    };
    assert_eq!(
        db.get_handover(&made.child_session_id).await?,
        Some(expected)
    );
    Ok(())
}

#[tokio::test]
async fn deleting_a_top_session_takes_its_tree_handovers_and_folders() -> TestResult {
    let (ws, outside) = (TempDir::new()?, TempDir::new()?);
    let db = open(&ws).await?;
    let paths = WorkspacePaths::of(ws.path());
    sqlx::raw_sql(
        "INSERT INTO sessions (id, status, session_json, created_at_utc_ms, updated_at_utc_ms)
         VALUES ('ses_top', 'Completed', '{}', 1, 1), ('ses_other', 'Completed', '{}', 1, 1)",
    )
    .execute(db.pool())
    .await?;
    // (child, parent, top): a child and a grandchild of `ses_top`, and another tree's child.
    let rows = [
        ("ses_c1", "ses_top", "ses_top"),
        ("ses_g1", "ses_c1", "ses_top"),
        ("ses_x1", "ses_other", "ses_other"),
    ];
    for (child, parent, top) in rows {
        let made = record(child, parent, top, 1);
        assert!(db.insert_handover_with_event(&made, None).await?);
        let dir = (paths.session_handover_assets_dir(&made.top_session_id, &made.child_session_id))
            .ok_or("no folder")?;
        std::fs::create_dir_all(&dir)?;
        std::fs::write(dir.join("board.png"), b"png")?;
    }
    // A tree whose session folder is a link: what the link points at is never removed.
    std::fs::create_dir_all(outside.path().join("handover/ses_l1"))?;
    std::fs::write(outside.path().join("handover/ses_l1/keep.txt"), b"kept")?;
    std::os::unix::fs::symlink(outside.path(), paths.sessions_dir().join("ses_linked"))?;
    let linked = record("ses_l1", "ses_linked", "ses_linked", 1);
    assert!(db.insert_handover_with_event(&linked, None).await?);

    assert!(
        db.delete_session(&SessionId::new("ses_top"), (0, 0))
            .await?
    );
    assert!(
        !db.delete_session(&SessionId::new("ses_linked"), (0, 0))
            .await?
    );
    let left = "SELECT COUNT(*) FROM handovers WHERE top_session_id <> 'ses_other'";
    assert_eq!(count(&db, left).await?, 0);
    let other = db.list_handovers(&SessionId::new("ses_other")).await?;
    assert_eq!(other.len(), 1);
    assert!(!paths.sessions_dir().join("ses_top/handover").exists());
    assert!(
        paths
            .sessions_dir()
            .join("ses_other/handover/ses_x1/board.png")
            .exists()
    );
    assert!(outside.path().join("handover/ses_l1/keep.txt").exists());
    Ok(())
}

/// The loops a handover says ended undecided: those of the child's own step runs that broke at
/// their most passes, not one that broke on its condition, nor another session's.
#[tokio::test]
async fn the_loops_at_their_limit_are_the_child_s_capped_ones() -> TestResult {
    let ws = TempDir::new()?;
    let db = open(&ws).await?;
    for (session, run) in [("ses_kid", "run_kid"), ("ses_other", "run_other")] {
        db.save_checkpoint(&SessionCheckpoint {
            session_id: SessionId::new(session),
            turn_id: TurnId("trn_1".to_owned()),
            card_id: None,
            attempt: NonZeroU32::MIN,
            state: CardExecutionState::Succeeded,
            run_id: Some(RunId::new(run)),
            output_validation: Vec::new(),
            error: None,
            verdict_approved: None,
            ended_by: None,
            round: Some(1),
            base_sha: None,
            folder_bases: None,
            updated_at_utc_ms: 1,
        })
        .await?;
    }
    let snapshot = |node: &str, reason| NodeExecutionSnapshot {
        node_id: NodeId::new(node),
        status: NodeRunStatus::Succeeded,
        iteration: 3,
        token_usage: TokenUsage::default(),
        quota_status: QuotaStatus::Healthy,
        break_reason: Some(reason),
        outputs: BTreeMap::new(),
        log_asset: None,
        error: None,
        composed_prompt: None,
    };
    let kid = RunId::new("run_kid");
    db.upsert_node_run(&kid, &snapshot("review", BreakReason::MaxIterationsReached))
        .await?;
    db.upsert_node_run(&kid, &snapshot("polish", BreakReason::TimeoutReached))
        .await?;
    let other = RunId::new("run_other");
    db.upsert_node_run(
        &other,
        &snapshot("draft", BreakReason::MaxIterationsReached),
    )
    .await?;
    let found = db.loops_at_their_limit(&SessionId::new("ses_kid")).await?;
    assert_eq!(
        found.into_iter().collect::<Vec<_>>(),
        [NodeId::new("review")]
    );
    Ok(())
}
