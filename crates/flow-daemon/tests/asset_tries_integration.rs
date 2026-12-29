//! ASSET-03C: the store of asset work. The migration adds `asset_tries` and `picture_requests`
//! to an older workspace store; a try is numbered, ended once with its artifact record and one
//! `AssetSaved` event in one transaction, and read back after a restart. No CLI is started.

#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

use std::{collections::BTreeMap, path::Path};

use flow_contracts::{
    AgentId, ArtifactFilter, AssetHandle, AssetKind, AssetSource, AssetTaken, AssetTemplateId,
    Blake3Hash, EventFilter, EventPayload, EventStore, NodeId, RunId, SessionEvent, SessionId,
    TurnId, WorkspacePaths,
};
use flow_daemon::{WorkspaceDb, asset_tries_db::NewAssetTry, db::WORKSPACE_SCHEMA_VERSION};
use sqlx::{
    SqlitePool,
    sqlite::{SqliteConnectOptions, SqlitePoolOptions},
};
use tempfile::TempDir;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn new_try(run: &str, name: &str, session: Option<&str>) -> NewAssetTry {
    NewAssetTry {
        session_id: session.map(SessionId::new),
        turn_id: session.map(|_| TurnId::new("trn_1")),
        card_id: None,
        run_id: RunId::new(run),
        node_id: NodeId::new("worker"),
        invocation_id: "inv_1".to_owned(),
        agent_id: AgentId::new("agt_worker"),
        name: name.to_owned(),
        source: AssetSource::Code,
    }
}

fn file(hash: &str, mime: &str) -> AssetHandle {
    AssetHandle {
        hash: Blake3Hash::new(hash),
        kind: AssetKind::Image,
        mime: mime.to_owned(),
        size_bytes: 10,
        filename: format!("{hash}.png"),
        producer_node: NodeId::new("worker"),
    }
}

fn taken(candidates: Vec<AssetHandle>, taken_index: u32, at_utc_ms: i64) -> AssetTaken {
    AssetTaken {
        relative_path: "assets/icon.png".to_owned(),
        candidates,
        taken_index,
        notice: None,
        at_utc_ms,
        description: None,
        source_path: None,
        preview_file: None,
    }
}

async fn store(ws: &Path) -> TestResult<WorkspaceDb> {
    Ok(WorkspaceDb::connect(&WorkspacePaths::of(ws).store_db).await?)
}

async fn count(pool: &SqlitePool, sql: &'static str) -> TestResult<i64> {
    Ok(sqlx::query_scalar(sql).fetch_one(pool).await?)
}

async fn schema(pool: &SqlitePool) -> TestResult<Vec<(String, Option<String>)>> {
    Ok(sqlx::query_as(
        "SELECT name, sql FROM sqlite_master
         WHERE tbl_name IN ('asset_tries', 'picture_requests') ORDER BY name",
    )
    .fetch_all(pool)
    .await?)
}

const SAVED: &str = "SELECT COUNT(*) FROM events WHERE kind = 'session.asset_saved'";

#[tokio::test]
async fn an_older_store_gets_both_tables_at_its_next_write_open_and_once() -> TestResult {
    let ws = TempDir::new()?;
    let path = WorkspacePaths::of(ws.path()).store_db;
    let db = store(ws.path()).await?;
    let older = WORKSPACE_SCHEMA_VERSION - 1;
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "DROP TABLE asset_tries; DROP TABLE picture_requests; PRAGMA user_version = {older}"
    )))
    .execute(db.pool())
    .await?;
    db.pool().close().await;
    drop(db);

    assert!(WorkspaceDb::connect_readonly(&path).await?.is_none());
    let options = SqliteConnectOptions::new().filename(&path).read_only(true);
    let raw = SqlitePoolOptions::new().connect_with(options).await?;
    assert_eq!(schema(&raw).await?, Vec::new(), "a read changes nothing");
    assert_eq!(count(&raw, "PRAGMA user_version").await?, older);
    raw.close().await;

    let db = store(ws.path()).await?;
    let first = schema(db.pool()).await?;
    let table_count = first
        .iter()
        .filter(|(n, _)| !n.contains("_autoindex_"))
        .count();
    assert_eq!(
        table_count, 4,
        "two tables and their two indexes: {first:?}"
    );
    db.open_asset_try(new_try("run_1", "icon", None)).await?;
    db.pool().close().await;
    drop(db);

    let again = store(ws.path()).await?;
    assert_eq!(schema(again.pool()).await?, first);
    assert_eq!(
        count(again.pool(), "PRAGMA user_version").await?,
        WORKSPACE_SCHEMA_VERSION
    );
    assert_eq!(
        count(again.pool(), "SELECT COUNT(*) FROM asset_tries").await?,
        1
    );
    Ok(())
}

#[tokio::test]
async fn tries_are_numbered_per_run_node_and_name_from_one() -> TestResult {
    let ws = TempDir::new()?;
    let db = store(ws.path()).await?;
    let mut opened = Vec::new();
    for (run, name) in [("run_1", "icon"), ("run_1", "icon"), ("run_1", "logo")]
        .into_iter()
        .chain([("run_1", "icon"), ("run_2", "icon")])
    {
        opened.push(db.open_asset_try(new_try(run, name, None)).await?);
    }
    let numbers: Vec<u32> = opened.iter().map(|t| t.try_number).collect();
    assert_eq!(numbers, vec![1, 2, 1, 3, 1]);

    let one = vec![file("aa", "image/png")];
    db.finish_asset_try(&opened[0].id, taken(one, 0, 1)).await?;
    assert_eq!(
        count(db.pool(), SAVED).await?,
        0,
        "outside a session: no event"
    );
    for (run, name, tries) in [
        ("run_1", "icon", 3),
        ("run_1", "logo", 1),
        ("run_2", "icon", 1),
    ] {
        let node = NodeId::new("worker");
        let n = db.count_asset_tries(&RunId::new(run), &node, name).await?;
        assert_eq!(n, tries, "{run} {name}");
    }
    Ok(())
}

#[tokio::test]
async fn finishing_writes_the_outcome_the_artifact_and_one_event_together() -> TestResult {
    let ws = TempDir::new()?;
    let db = store(ws.path()).await?;
    let open = db
        .open_asset_try(new_try("run_1", "icon", Some("ses_1")))
        .await?;
    let files = vec![file("aa", "image/png"), file("bb", "image/png")];

    // A failure in the middle (the event cannot be written) leaves the try open and no row.
    sqlx::raw_sql(
        "CREATE TRIGGER no_saved BEFORE INSERT ON events WHEN NEW.kind = 'session.asset_saved'
         BEGIN SELECT RAISE(ABORT, 'disk full'); END",
    )
    .execute(db.pool())
    .await?;
    let failed = db.finish_asset_try(&open.id, taken(files.clone(), 1, 1_000));
    assert!(failed.await.is_err());
    assert_eq!(db.get_asset_try(&open.id).await?, Some(open.clone()));
    assert_eq!(count(db.pool(), "SELECT COUNT(*) FROM artifacts").await?, 0);
    assert_eq!(count(db.pool(), SAVED).await?, 0);
    sqlx::raw_sql("DROP TRIGGER no_saved")
        .execute(db.pool())
        .await?;

    // The broadcast comes after the commit: whoever hears it finds the event in the store.
    let (log, mut rx) = (
        std::sync::Arc::clone(db.event_store()),
        db.event_store().subscribe(),
    );
    let observer = tokio::spawn(async move {
        let heard = rx.recv().await.map_err(|e| e.to_string())?;
        let since = heard.seq.saturating_sub(1);
        let kept = log.replay(&EventFilter::default(), since, 1).await;
        Ok::<_, String>((heard, kept.map_err(|e| e.to_string())?))
    });
    let done = db
        .finish_asset_try(&open.id, taken(files.clone(), 1, 1_000))
        .await?;
    let (heard, kept) = observer.await??;
    assert_eq!(kept, vec![heard.clone()]);
    let EventPayload::Session(SessionEvent::AssetSaved { asset, made }) = heard.payload else {
        return Err("the event is not asset_saved".into());
    };
    assert_eq!((asset, made.as_deref()), (files[1].clone(), Some(&done)));
    assert_eq!(count(db.pool(), SAVED).await?, 1);

    // The session's Assets view lists the turn's artifacts: the taken file is there, alone.
    let filter = ArtifactFilter {
        session_id: Some(SessionId::new("ses_1")),
        turn_id: Some(TurnId::new("trn_1")),
        ..ArtifactFilter::default()
    };
    let listed = db.list_artifacts(&filter).await?;
    let seen: Vec<_> = (listed.iter())
        .map(|a| {
            (
                a.name.as_str(),
                a.relative_path.as_str(),
                a.blake3_hash.as_str(),
            )
        })
        .collect();
    assert_eq!(seen, vec![("icon.png", "assets/icon.png", "bb")]);
    assert!(
        db.finish_asset_try(&open.id, taken(files, 0, 2_000))
            .await
            .is_err()
    );
    Ok(())
}

#[tokio::test]
async fn a_restart_keeps_the_try_with_every_candidate() -> TestResult {
    let ws = TempDir::new()?;
    let db = store(ws.path()).await?;
    let source = AssetSource::Template {
        template_id: AssetTemplateId("icon".to_owned()),
        values: BTreeMap::from([("label".to_owned(), "OK".to_owned())]),
    };
    let new = NewAssetTry {
        source,
        ..new_try("run_1", "icon", Some("ses_1"))
    };
    let open = db.open_asset_try(new).await?;
    let files = ["aa", "bb", "cc"].map(|h| file(h, "image/png")).to_vec();
    let done = db
        .finish_asset_try(&open.id, taken(files, 2, 1_000))
        .await?;
    db.pool().close().await;
    drop(db);

    let db = store(ws.path()).await?;
    assert_eq!(db.get_asset_try(&open.id).await?, Some(done.clone()));
    assert_eq!(done.taken.as_ref().map(|t| t.candidates.len()), Some(3));
    let listed = db
        .list_session_asset_tries(&SessionId::new("ses_1"))
        .await?;
    assert_eq!(listed, vec![done]);
    Ok(())
}

#[tokio::test]
async fn earlier_mime_is_the_type_of_the_first_finished_try_of_the_name() -> TestResult {
    let ws = TempDir::new()?;
    let db = store(ws.path()).await?;
    let sid = SessionId::new("ses_1");
    let first = db
        .open_asset_try(new_try("run_1", "icon", Some("ses_1")))
        .await?;
    let second = db
        .open_asset_try(new_try("run_2", "icon", Some("ses_1")))
        .await?;
    assert_eq!(
        db.earlier_mime(&sid, "icon").await?,
        None,
        "open tries only"
    );

    let svg = vec![file("aa", "image/svg+xml")];
    db.finish_asset_try(&second.id, taken(svg, 0, 1_000))
        .await?;
    let png = vec![file("bb", "image/png")];
    db.finish_asset_try(&first.id, taken(png, 0, 2_000)).await?;
    let mime = db.earlier_mime(&sid, "icon").await?;
    assert_eq!(mime.as_deref(), Some("image/svg+xml"));
    assert_eq!(db.earlier_mime(&sid, "logo").await?, None);
    assert_eq!(
        db.earlier_mime(&SessionId::new("ses_2"), "icon").await?,
        None
    );
    Ok(())
}
