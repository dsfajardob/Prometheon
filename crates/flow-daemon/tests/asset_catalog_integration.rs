//! ASSETPATH-04: the catalog of collected files. The migration adds `asset_catalog` and a linked
//! folder's `asset_rules_json` to an older workspace store; rows are kept with one event in one
//! transaction, versioned per place and case-folded path, listed in pages and read back after a
//! restart. No CLI is started.

#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

use std::path::Path;

use flow_contracts::{
    AgentId, AssetHandle, AssetKind, AssetMadeBy, AssetMeasures, AssetTryId, Blake3Hash, CardId,
    EventFilter, EventPayload, EventStore, NodeId, RunId, SceneFile, SceneManifest, SessionEvent,
    SessionId, TurnId, WorkspacePaths,
};
use flow_daemon::{
    WorkspaceDb,
    asset_catalog_db::{CollectedFile, CollectedNodeRun, asset_place_key, record_place_key},
    db::WORKSPACE_SCHEMA_VERSION,
};
use sqlx::{
    SqlitePool,
    sqlite::{SqliteConnectOptions, SqlitePoolOptions},
};
use tempfile::TempDir;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const KEY: &str = "ghp_123456789012345678901234567890123456";
const COLLECTED: &str = "SELECT COUNT(*) FROM events WHERE kind = 'session.assets_collected'";
const ROWS: &str = "SELECT COUNT(*) FROM asset_catalog";

fn node_run(session: Option<&str>, folder: Option<&str>) -> CollectedNodeRun {
    CollectedNodeRun {
        session_id: session.map(SessionId::new),
        turn_id: session.map(|_| TurnId::new("trn_1")),
        card_id: None,
        run_id: RunId::new("run_1"),
        node_id: NodeId::new("worker"),
        iteration: 1,
        invocation_id: Some("inv_1".to_owned()),
        agent_id: Some(AgentId::new("agt_worker")),
        folder_id: folder.map(str::to_owned),
    }
}

fn file(path: &str, hash: &str) -> CollectedFile {
    CollectedFile {
        relative_path: path.to_owned(),
        file: AssetHandle {
            hash: Blake3Hash::new(hash),
            kind: AssetKind::Image,
            mime: "image/png".to_owned(),
            size_bytes: 10,
            filename: path.rsplit('/').next().unwrap_or(path).to_owned(),
            producer_node: NodeId::new("worker"),
        },
        measures: None,
        scene: None,
        description: None,
        made_by: AssetMadeBy::NotReported,
        in_lfs: false,
    }
}

async fn store(ws: &Path) -> TestResult<WorkspaceDb> {
    Ok(WorkspaceDb::connect(&WorkspacePaths::of(ws).store_db).await?)
}

async fn count(pool: &SqlitePool, sql: &'static str) -> TestResult<i64> {
    Ok(sqlx::query_scalar(sql).fetch_one(pool).await?)
}

#[tokio::test]
async fn an_older_store_reads_as_not_upgraded_and_is_backed_up_at_its_first_write_open()
-> TestResult {
    const SCHEMA: &str = "SELECT
        (SELECT COUNT(*) FROM sqlite_master WHERE tbl_name = 'asset_catalog')
      + (SELECT COUNT(*) FROM pragma_table_info('project_linked_folders')
         WHERE name = 'asset_rules_json')";
    let ws = TempDir::new()?;
    let path = WorkspacePaths::of(ws.path()).store_db;
    let db = store(ws.path()).await?;
    let older = WORKSPACE_SCHEMA_VERSION - 1;
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "DROP TABLE asset_catalog; ALTER TABLE project_linked_folders DROP COLUMN asset_rules_json;
         PRAGMA user_version = {older}"
    )))
    .execute(db.pool())
    .await?;
    db.pool().close().await;
    drop(db);
    let backups = || -> std::io::Result<Vec<String>> {
        let dir = std::fs::read_dir(path.parent().unwrap_or(&path))?;
        let names = dir.filter_map(|e| e.ok()?.file_name().into_string().ok());
        Ok(names.filter(|n| n.contains(".pre-migration.")).collect())
    };

    assert!(WorkspaceDb::connect_readonly(&path).await?.is_none());
    let options = SqliteConnectOptions::new().filename(&path).read_only(true);
    let raw = SqlitePoolOptions::new().connect_with(options).await?;
    let seen = (
        count(&raw, SCHEMA).await?,
        count(&raw, "PRAGMA user_version").await?,
    );
    assert_eq!(seen, (0, older), "a read changes nothing");
    raw.close().await;
    assert_eq!(backups()?.len(), 0);

    // Twice: the second write open runs the migration again over the upgraded store.
    for _ in 0..2 {
        let db = store(ws.path()).await?;
        let table_indexes_and_column = count(db.pool(), SCHEMA).await?;
        assert_eq!(table_indexes_and_column, 6);
        let version = count(db.pool(), "PRAGMA user_version").await?;
        assert_eq!(version, WORKSPACE_SCHEMA_VERSION);
        db.pool().close().await;
    }
    let taken = backups()?;
    assert!(
        taken.len() == 1 && taken.iter().all(|n| n.contains(&format!(".v{older}."))),
        "one backup of the older store: {taken:?}"
    );
    Ok(())
}

#[tokio::test]
async fn rows_and_their_event_are_written_together_and_announced_after_the_commit() -> TestResult {
    let ws = TempDir::new()?;
    let db = store(ws.path()).await?;
    let run = node_run(Some("ses_1"), None);
    let files = vec![file("assets/a.png", "aa"), file("assets/b.png", "bb")];

    sqlx::raw_sql(
        "CREATE TRIGGER no_event BEFORE INSERT ON events
         WHEN NEW.kind = 'session.assets_collected' BEGIN SELECT RAISE(ABORT, 'disk full'); END",
    )
    .execute(db.pool())
    .await?;
    assert!(db.keep_collected_assets(&run, files.clone()).await.is_err());
    assert_eq!(count(db.pool(), ROWS).await?, 0, "no row without its event");
    sqlx::raw_sql("DROP TRIGGER no_event")
        .execute(db.pool())
        .await?;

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
    let kept = db.keep_collected_assets(&run, files.clone()).await?;
    let (heard, in_store) = observer.await??;
    assert_eq!(in_store, vec![heard.clone()], "heard after the commit");
    let EventPayload::Session(SessionEvent::AssetsCollected { node_id, kept: n }) = heard.payload
    else {
        return Err("the event is not assets_collected".into());
    };
    assert_eq!((node_id.as_str(), n, kept.len()), ("worker", 2, 2));
    // Nothing new: no row and no event. Outside a session: rows and no event.
    assert!(db.keep_collected_assets(&run, files).await?.is_empty());
    let no_session = node_run(None, None);
    let outside = db.keep_collected_assets(&no_session, vec![file("x.png", "aa")]);
    assert_eq!(outside.await?.len(), 1);
    assert_eq!(count(db.pool(), COLLECTED).await?, 1);
    Ok(())
}

#[tokio::test]
async fn versions_follow_the_bytes_per_place_and_ignore_upper_and_lower_case() -> TestResult {
    let ws = TempDir::new()?;
    let db = store(ws.path()).await?;
    let (folder, other) = (node_run(Some("ses_1"), Some("fld_a")), node_run(None, None));
    let steps = [
        (&folder, "assets/Logo.png", "aa", Some(1)),
        (&folder, "assets/Logo.png", "aa", None),
        (&folder, "assets/logo.PNG", "bb", Some(2)),
        (&folder, "ASSETS/LOGO.png", "aa", Some(3)),
        (&folder, "assets/icon.png", "aa", Some(1)),
        (&other, "assets/Logo.png", "aa", Some(1)),
    ];
    for (run, path, hash, version) in steps {
        let kept = db
            .keep_collected_assets(run, vec![file(path, hash)])
            .await?;
        let got = kept.first().map(|r| r.version);
        assert_eq!(got, version, "{path} {hash}");
    }
    let place = asset_place_key(Some("fld_a"), None, &RunId::new("run_x"));
    let versions = db.asset_versions(&place, "assets/logo.png").await?;
    let seen: Vec<_> = (versions.iter())
        .map(|r| (r.version, r.relative_path.as_str(), r.file.hash.as_str()))
        .collect();
    let expected = [
        (3, "ASSETS/LOGO.png", "aa"),
        (2, "assets/logo.PNG", "bb"),
        (1, "assets/Logo.png", "aa"),
    ];
    assert_eq!(seen, expected);
    let latest = db.latest_kept_at(&place, "Assets/Logo.png").await?;
    assert_eq!(latest.as_ref(), versions.first());
    assert_eq!(db.latest_kept_at(&place, "assets/none.png").await?, None);
    Ok(())
}

#[tokio::test]
async fn the_session_list_is_newest_first_in_pages_of_at_most_200() -> TestResult {
    let ws = TempDir::new()?;
    let db = store(ws.path()).await?;
    let files: Vec<_> = (0..205)
        .map(|i| file(&format!("assets/f{i:03}.png"), &format!("h{i}")))
        .collect();
    db.keep_collected_assets(&node_run(Some("ses_1"), None), files)
        .await?;
    db.keep_collected_assets(&node_run(Some("ses_2"), None), vec![file("a.png", "aa")])
        .await?;
    let sid = SessionId::new("ses_1");

    let first = db.list_session_assets(&sid, None, 500).await?;
    let paths = |page: &[flow_contracts::AssetCatalogRecord]| -> Vec<String> {
        page.iter().map(|r| r.relative_path.clone()).collect()
    };
    let expected: Vec<_> = (5..205)
        .rev()
        .map(|i| format!("assets/f{i:03}.png"))
        .collect();
    assert_eq!(paths(&first.assets), expected);
    let before = first.next_before.as_ref();
    assert_eq!(before, first.assets.last().map(|r| &r.id));
    let second = db.list_session_assets(&sid, before, 500).await?;
    let rest: Vec<_> = (0..5)
        .rev()
        .map(|i| format!("assets/f{i:03}.png"))
        .collect();
    assert_eq!((paths(&second.assets), second.next_before), (rest, None));
    let two = db.list_session_assets(&sid, None, 2).await?;
    assert_eq!((two.assets.len(), two.next_before.is_some()), (2, true));
    Ok(())
}

#[tokio::test]
async fn everything_is_read_back_after_a_restart_and_a_key_is_never_kept() -> TestResult {
    let ws = TempDir::new()?;
    let db = store(ws.path()).await?;
    let scene = SceneManifest {
        entry: "index.html".to_owned(),
        files: vec![SceneFile {
            path: "index.html".to_owned(),
            hash: Blake3Hash::new("cc"),
            mime: "text/html".to_owned(),
            size_bytes: 10,
        }],
    };
    let rich = CollectedFile {
        measures: Some(AssetMeasures {
            width_px: Some(64),
            height_px: Some(32),
            ..AssetMeasures::default()
        }),
        scene: Some(scene.clone()),
        description: Some("  A calm sun  ".to_owned()),
        made_by: AssetMadeBy::Try {
            try_id: AssetTryId::new("try_1"),
        },
        in_lfs: true,
        ..file("assets/sun", "cc")
    };
    let keyed = CollectedFile {
        description: Some(format!("Draw {KEY}")),
        ..file("assets/moon.png", "dd")
    };
    let run = CollectedNodeRun {
        card_id: Some(CardId::new("crd_1")),
        ..node_run(Some("ses_1"), Some("fld_a"))
    };
    let kept = db.keep_collected_assets(&run, vec![rich, keyed]).await?;
    let descriptions: Vec<_> = kept.iter().map(|r| r.description.as_deref()).collect();
    assert_eq!(descriptions, [Some("A calm sun"), None]);
    let leaked = "SELECT (SELECT COUNT(*) FROM asset_catalog WHERE description LIKE '%ghp_%')
                       + (SELECT COUNT(*) FROM events WHERE payload_json LIKE '%ghp_%')";
    assert_eq!(count(db.pool(), leaked).await?, 0);
    db.pool().close().await;
    drop(db);

    // A read after the restart opens the store read-only.
    let path = WorkspacePaths::of(ws.path()).store_db;
    let Some(db) = WorkspaceDb::connect_readonly(&path).await? else {
        return Err("the store reads as not upgraded".into());
    };
    let sid = SessionId::new("ses_1");
    let listed = db.list_session_assets(&sid, None, 50);
    let newest_first: Vec<_> = kept.iter().rev().cloned().collect();
    assert_eq!(listed.await?.assets, newest_first);
    let by_run = db.list_run_assets(&run.run_id, &run.node_id).await?;
    assert_eq!(by_run, kept);
    let one = db.get_catalog_asset(&kept[0].id).await?;
    assert_eq!(one, Some((kept[0].clone(), Some(scene))));
    let place = record_place_key(&kept[1]);
    let versions = db.asset_versions(&place, "assets/moon.png");
    assert_eq!(versions.await?, vec![kept[1].clone()]);
    Ok(())
}

/// Each session that makes a file gets its row and its event, even with the bytes of the newest
/// version another session made in the same folder; the same session again gets neither.
#[tokio::test]
async fn another_session_with_the_same_bytes_gets_its_own_row_and_event() -> TestResult {
    let ws = TempDir::new()?;
    let db = store(ws.path()).await?;
    let one = node_run(Some("ses_1"), Some("fld_a"));
    let two = node_run(Some("ses_2"), Some("fld_a"));
    let logo = || vec![file("assets/logo.png", "aa")];
    let versions = |rows: &[flow_contracts::AssetCatalogRecord]| -> Vec<u32> {
        rows.iter().map(|r| r.version).collect()
    };
    assert_eq!(
        versions(&db.keep_collected_assets(&one, logo()).await?),
        [1]
    );
    let second = db.keep_collected_assets(&two, logo()).await?;
    assert_eq!(versions(&second), [2]);
    assert!(db.keep_collected_assets(&two, logo()).await?.is_empty());
    assert_eq!(count(db.pool(), COLLECTED).await?, 2);
    let listed = db
        .list_session_assets(&SessionId::new("ses_2"), None, 50)
        .await?;
    assert_eq!(listed.assets, second);
    Ok(())
}

/// Deleting a session deletes the files it collected, its tries and its picture requests in
/// its one transaction; another session's stay.
#[tokio::test]
async fn deleting_a_session_deletes_its_files_tries_and_picture_requests() -> TestResult {
    let ws = TempDir::new()?;
    let db = store(ws.path()).await?;
    sqlx::raw_sql(
        "INSERT INTO sessions (id, status, session_json, created_at_utc_ms, updated_at_utc_ms)
         VALUES ('ses_1', 'Completed', '{}', 1, 1), ('ses_2', 'Completed', '{}', 1, 1)",
    )
    .execute(db.pool())
    .await?;
    for sid in ["ses_1", "ses_2"] {
        let run = CollectedNodeRun {
            run_id: RunId::new(format!("run_{sid}")),
            ..node_run(Some(sid), Some("fld_a"))
        };
        let files = vec![file(&format!("assets/{sid}.png"), sid)];
        assert_eq!(db.keep_collected_assets(&run, files).await?.len(), 1);
        sqlx::query(
            "INSERT INTO asset_tries (id, session_id, run_id, node_id, invocation_id, agent_id,
                name, try_number, source_json, started_at_utc_ms)
             VALUES (?1, ?2, ?3, 'worker', 'inv_1', 'agt_worker', 'logo', 1, '{}', 1)",
        )
        .bind(format!("try_{sid}"))
        .bind(sid)
        .bind(run.run_id.as_str())
        .execute(db.pool())
        .await?;
        sqlx::query(
            "INSERT INTO picture_requests (id, session_id, turn_id, run_id, node_id,
                invocation_id, agent_id, try_id, name, scope_key, request_json,
                asked_at_utc_ms, state)
             VALUES (?1, ?2, 'trn_1', ?3, 'worker', 'inv_1', 'agt_worker', ?4, 'logo', 'turn',
                '{}', 1, 'open')",
        )
        .bind(format!("pic_{sid}"))
        .bind(sid)
        .bind(run.run_id.as_str())
        .bind(format!("try_{sid}"))
        .execute(db.pool())
        .await?;
    }
    assert!(db.delete_session(&SessionId::new("ses_1"), 0).await?);
    for sql in [
        "SELECT session_id FROM asset_catalog",
        "SELECT session_id FROM asset_tries",
        "SELECT session_id FROM picture_requests",
    ] {
        let left: Vec<String> = sqlx::query_scalar(sql).fetch_all(db.pool()).await?;
        assert_eq!(left, ["ses_2"], "{sql}");
    }
    Ok(())
}

#[test]
fn the_module_has_no_update_and_no_delete() {
    let source = include_str!("../src/asset_catalog_db.rs");
    for word in ["UPDATE", "DELETE", "REPLACE", "ON CONFLICT", "DROP"] {
        assert!(!source.contains(word), "{word} in asset_catalog_db.rs");
    }
}
