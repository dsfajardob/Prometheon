//! ASSET-04: picture requests are kept in the workspace store. A request is asked once for its
//! step, card, node and name with its open try, fulfilled once, and listed for the session and
//! for Needs you, the same after a restart. Direct calls on the store; no CLI is started.

#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

use std::path::Path;

use flow_contracts::{
    AgentId, AssetHandle, AssetKind, AssetSource, Blake3Hash, CardId, EventFilter, EventPayload,
    EventStore, NodeId, PictureHandedInBy, PictureRequest, PictureRequestId, PictureRequestState,
    RunId, SessionEvent, SessionId, TurnId, WorkspacePaths,
};
use flow_daemon::{WorkspaceDb, error::DaemonError, picture_requests_db::NewPictureRequest};
use tempfile::TempDir;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const ASKED: &str = "SELECT COUNT(*) FROM events WHERE kind = 'session.picture_requested'";
const FULFILLED: &str = "SELECT COUNT(*) FROM events WHERE kind = 'session.picture_fulfilled'";

fn ask(session: &str, card: Option<&str>, run: &str, node: &str, name: &str) -> NewPictureRequest {
    NewPictureRequest {
        session_id: SessionId::new(session),
        turn_id: TurnId::new("trn_1"),
        card_id: card.map(CardId::new),
        run_id: RunId::new(run),
        node_id: NodeId::new(node),
        invocation_id: "inv_1".to_owned(),
        agent_id: AgentId::new("agt_worker"),
        name: name.to_owned(),
        prompt: "A red fox on a hill".to_owned(),
        size: None,
        references: Vec::new(),
        watch_folder: None,
        target_stem: format!("assets/{name}"),
    }
}

fn png(hash: &str) -> AssetHandle {
    AssetHandle {
        hash: Blake3Hash::new(hash),
        kind: AssetKind::Image,
        mime: "image/png".to_owned(),
        size_bytes: 10,
        filename: format!("{hash}.png"),
        producer_node: NodeId::new("worker"),
    }
}

async fn store(ws: &Path) -> TestResult<WorkspaceDb> {
    Ok(WorkspaceDb::connect(&WorkspacePaths::of(ws).store_db).await?)
}

async fn session(db: &WorkspaceDb, id: &str, status: &str) -> TestResult {
    sqlx::query(
        "INSERT INTO sessions (id, status, session_json, created_at_utc_ms, updated_at_utc_ms)
         VALUES (?1, ?2, '{}', 1, 1)",
    )
    .bind(id)
    .bind(status)
    .execute(db.pool())
    .await?;
    Ok(())
}

async fn count(db: &WorkspaceDb, sql: &'static str) -> TestResult<i64> {
    Ok(sqlx::query_scalar(sql).fetch_one(db.pool()).await?)
}

fn ids(requests: &[PictureRequest]) -> Vec<PictureRequestId> {
    requests.iter().map(|r| r.id.clone()).collect()
}

#[tokio::test]
async fn a_request_is_stored_with_its_open_try_and_one_event_kept_before_it_is_heard() -> TestResult
{
    let ws = TempDir::new()?;
    let db = store(ws.path()).await?;
    let (log, mut rx) = (db.event_store().clone(), db.event_store().subscribe());
    let observer = tokio::spawn(async move {
        let heard = rx.recv().await.map_err(|e| e.to_string())?;
        let since = heard.seq.saturating_sub(1);
        let kept = log.replay(&EventFilter::default(), since, 1).await;
        let kept = kept.map_err(|e| e.to_string())?;
        Ok::<_, String>((heard, kept))
    });
    let asked = db
        .record_picture_request(ask("ses_1", Some("crd_1"), "run_1", "worker", "fox"))
        .await?;
    let (heard, kept) = observer.await??;
    assert_eq!(kept, vec![heard.clone()], "in the store before it is heard");
    let EventPayload::Session(SessionEvent::PictureRequested { request }) = heard.payload else {
        return Err("the event is not picture_requested".into());
    };
    assert_eq!(*request, asked);
    assert_eq!(asked.state, PictureRequestState::Pending);
    assert_eq!(
        db.get_picture_request(&asked.id).await?,
        Some(asked.clone())
    );
    assert_eq!(count(&db, ASKED).await?, 1);

    let opened = db.get_asset_try(&asked.try_id).await?.ok_or("no try")?;
    let by_hand = AssetSource::ByHand {
        request_id: asked.id.clone(),
    };
    assert_eq!(
        (opened.source, opened.taken, opened.try_number),
        (by_hand, None, 1)
    );
    assert_eq!(opened.card_id, Some(CardId::new("crd_1")));
    Ok(())
}

#[tokio::test]
async fn the_same_step_card_node_and_name_asked_again_stores_nothing() -> TestResult {
    let ws = TempDir::new()?;
    let db = store(ws.path()).await?;
    let first = db
        .record_picture_request(ask("ses_1", Some("crd_1"), "run_1", "worker", "fox"))
        .await?;
    // (asked, is the first one) — another run of the same step, card, node and name is the same.
    let cases = [
        (ask("ses_1", Some("crd_1"), "run_1", "worker", "fox"), true),
        (ask("ses_1", Some("crd_1"), "run_2", "worker", "fox"), true),
        (ask("ses_1", Some("crd_2"), "run_1", "worker", "fox"), false),
        (ask("ses_1", None, "run_1", "worker", "fox"), false),
        (
            ask("ses_1", Some("crd_1"), "run_1", "painter", "fox"),
            false,
        ),
        (ask("ses_1", Some("crd_1"), "run_1", "worker", "owl"), false),
        (ask("ses_2", Some("crd_1"), "run_1", "worker", "fox"), false),
    ];
    let mut stored = 1;
    for (new, same) in cases {
        let label = format!("{new:?}");
        let answer = db.record_picture_request(new).await?;
        stored += i64::from(!same);
        assert_eq!(answer == first, same, "{label}");
        assert_eq!(count(&db, ASKED).await?, stored, "{label}");
        let tries = count(&db, "SELECT COUNT(*) FROM asset_tries").await?;
        assert_eq!(tries, stored, "{label}");
    }

    let done = db
        .fulfil_picture_request(
            &first.id,
            png("aa"),
            PictureHandedInBy::Upload,
            "fox.png".into(),
        )
        .await?;
    let again = db
        .record_picture_request(ask("ses_1", Some("crd_1"), "run_3", "worker", "fox"))
        .await?;
    assert_eq!(again, done, "the answer is the stored request in its state");
    Ok(())
}

#[tokio::test]
async fn fulfilling_keeps_the_file_who_and_name_with_one_event_and_only_once() -> TestResult {
    let ws = TempDir::new()?;
    let db = store(ws.path()).await?;
    let asked = db
        .record_picture_request(ask("ses_1", None, "run_1", "worker", "fox"))
        .await?;
    let by = PictureHandedInBy::WatchedFolder;
    let done = db
        .fulfil_picture_request(&asked.id, png("aa"), by, "fox-final.png".into())
        .await?;
    let PictureRequestState::Fulfilled {
        file,
        by: who,
        original_name,
        ..
    } = &done.state
    else {
        return Err("the request is not fulfilled".into());
    };
    assert_eq!(
        (file, *who, original_name.as_str()),
        (&png("aa"), by, "fox-final.png")
    );
    assert_eq!(done.id, asked.id);
    assert_eq!(db.get_picture_request(&asked.id).await?, Some(done.clone()));

    let kinds: Vec<String> = sqlx::query_scalar("SELECT kind FROM events ORDER BY rowid")
        .fetch_all(db.pool())
        .await?;
    assert_eq!(
        kinds,
        ["session.picture_requested", "session.picture_fulfilled"]
    );
    let events = db
        .event_store()
        .replay(&EventFilter::default(), 0, 10)
        .await?;
    let Some(EventPayload::Session(SessionEvent::PictureFulfilled { request })) =
        events.last().map(|e| &e.payload)
    else {
        return Err("the last event is not picture_fulfilled".into());
    };
    assert_eq!(**request, done);

    let second = db
        .fulfil_picture_request(
            &asked.id,
            png("bb"),
            PictureHandedInBy::Upload,
            "x.png".into(),
        )
        .await;
    assert!(
        matches!(second, Err(DaemonError::Conflict { .. })),
        "{second:?}"
    );
    let unknown = PictureRequestId::new("pic_unknown");
    let missing = db
        .fulfil_picture_request(
            &unknown,
            png("bb"),
            PictureHandedInBy::Upload,
            "x.png".into(),
        )
        .await;
    assert!(
        matches!(missing, Err(DaemonError::NotFound(_))),
        "{missing:?}"
    );
    assert_eq!(count(&db, FULFILLED).await?, 1);
    assert_eq!(db.get_picture_request(&asked.id).await?, Some(done));
    Ok(())
}

#[tokio::test]
async fn pending_requests_are_oldest_first_at_most_200_none_ended_and_kept_on_restart() -> TestResult
{
    let ws = TempDir::new()?;
    let db = store(ws.path()).await?;
    session(&db, "ses_live", "Running").await?;
    session(&db, "ses_paused", "Paused").await?;
    session(&db, "ses_ended", "Completed").await?;
    db.record_picture_request(ask("ses_ended", None, "run_0", "worker", "gone"))
        .await?;
    let mut live = Vec::new();
    for n in 0..202 {
        let sid = if n % 2 == 0 { "ses_live" } else { "ses_paused" };
        let name = format!("pic_{n}");
        live.push(
            db.record_picture_request(ask(sid, None, "run_1", "worker", &name))
                .await?,
        );
    }
    let done = live.remove(0);
    db.fulfil_picture_request(
        &done.id,
        png("aa"),
        PictureHandedInBy::Upload,
        "a.png".into(),
    )
    .await?;

    let all = db.list_pending_picture_requests(None).await?;
    assert_eq!(
        ids(&all),
        ids(&live[..200]),
        "oldest first, at most 200, none ended"
    );
    let of_live = db
        .list_pending_picture_requests(Some(&SessionId::new("ses_live")))
        .await?;
    let expected: Vec<PictureRequest> = (live.iter())
        .filter(|r| r.session_id.as_str() == "ses_live")
        .cloned()
        .collect();
    assert_eq!(ids(&of_live), ids(&expected));
    let ended = db
        .list_pending_picture_requests(Some(&SessionId::new("ses_ended")))
        .await?;
    assert_eq!(ended, Vec::new());
    let session_all = db
        .list_session_picture_requests(&SessionId::new("ses_ended"))
        .await?;
    assert_eq!(session_all.len(), 1, "the session's own list keeps it");
    db.pool().close().await;
    drop(db);

    let db = store(ws.path()).await?;
    assert_eq!(db.list_pending_picture_requests(None).await?, all);
    let readonly = WorkspaceDb::connect_readonly(&WorkspacePaths::of(ws.path()).store_db).await?;
    let readonly = readonly.ok_or("no store to read")?;
    assert_eq!(readonly.list_pending_picture_requests(None).await?, all);
    Ok(())
}

#[tokio::test]
async fn pending_of_run_gives_only_that_runs_and_nodes_requests() -> TestResult {
    let ws = TempDir::new()?;
    let db = store(ws.path()).await?;
    let mut asked = Vec::new();
    for (card, run, node, name) in [
        ("crd_1", "run_1", "worker", "fox"),
        ("crd_1", "run_1", "worker", "owl"),
        ("crd_1", "run_1", "painter", "fox"),
        ("crd_2", "run_2", "worker", "fox"),
        ("crd_1", "run_1", "worker", "cat"),
    ] {
        asked.push(
            db.record_picture_request(ask("ses_1", Some(card), run, node, name))
                .await?,
        );
    }
    db.fulfil_picture_request(
        &asked[4].id,
        png("aa"),
        PictureHandedInBy::Upload,
        "c.png".into(),
    )
    .await?;
    let worker = NodeId::new("worker");
    for (run, node, expected) in [
        ("run_1", &worker, vec![&asked[0], &asked[1]]),
        ("run_1", &NodeId::new("painter"), vec![&asked[2]]),
        ("run_2", &worker, vec![&asked[3]]),
        ("run_3", &worker, Vec::new()),
    ] {
        let got = db.pending_of_run(&RunId::new(run), node).await?;
        let want: Vec<_> = expected.into_iter().cloned().collect();
        assert_eq!(got, want, "{run} {node:?}");
    }
    Ok(())
}
