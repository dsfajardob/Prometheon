//! ART-03: the art direction store. The migration adds the singleton `art_direction` table to
//! the workspace store only (HC8), leaves unmigrated stores untouched on read, tracks revisions
//! and stale `base_revision` checks in one transaction, skips writes when unchanged, and reads
//! back identically after a restart. No CLI is started.

#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

use std::path::Path;

use flow_contracts::{
    ART_REFERENCE_PRODUCER, ArtDirection, ArtReference, ArtReferenceId, AssetHandle, AssetKind,
    Blake3Hash, HexColor, NodeId, PaletteColor, PictureSize, UsualSize, WorkspacePaths,
};
use flow_daemon::{DaemonDb, DaemonError, WorkspaceDb, db::WORKSPACE_SCHEMA_VERSION};
use sqlx::{
    SqlitePool,
    sqlite::{SqliteConnectOptions, SqlitePoolOptions},
};
use tempfile::TempDir;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

async fn store(ws: &Path) -> TestResult<WorkspaceDb> {
    Ok(WorkspaceDb::connect(&WorkspacePaths::of(ws).store_db).await?)
}

async fn count(pool: &SqlitePool, sql: &'static str) -> TestResult<i64> {
    Ok(sqlx::query_scalar(sql).fetch_one(pool).await?)
}

fn rich_art() -> TestResult<ArtDirection> {
    Ok(ArtDirection {
        style: "Crisp flat vector art with warm paper grain.".to_owned(),
        palette: vec![
            PaletteColor {
                hex: HexColor::new("#1a2b3c")?,
                name: Some("Ink".to_owned()),
            },
            PaletteColor {
                hex: HexColor::new("#f0c")?,
                name: None,
            },
        ],
        avoid: vec!["photorealism".to_owned(), "heavy drop shadows".to_owned()],
        sizes: vec![UsualSize {
            label: "App icon".to_owned(),
            size: PictureSize {
                width: 512,
                height: 512,
            },
        }],
        references: vec![
            ArtReference {
                id: ArtReferenceId::new("arf_01JART00000000000000000001"),
                file: AssetHandle {
                    hash: Blake3Hash::new("hash_ref_1"),
                    kind: AssetKind::Image,
                    mime: "image/png".to_owned(),
                    size_bytes: 2048,
                    filename: "poster.png".to_owned(),
                    producer_node: NodeId::new(ART_REFERENCE_PRODUCER),
                },
                note: Some("Thick outlines and muted contrast.".to_owned()),
                added_at_utc_ms: 1_700_000_000_000,
            },
            ArtReference {
                id: ArtReferenceId::new("arf_01JART00000000000000000002"),
                file: AssetHandle {
                    hash: Blake3Hash::new("hash_ref_2"),
                    kind: AssetKind::Image,
                    mime: "image/webp".to_owned(),
                    size_bytes: 4096,
                    filename: "badge.webp".to_owned(),
                    producer_node: NodeId::new(ART_REFERENCE_PRODUCER),
                },
                note: None,
                added_at_utc_ms: 1_700_000_000_123,
            },
        ],
    })
}

#[tokio::test]
async fn an_older_store_stays_unmigrated_on_read_and_upgrades_idempotently() -> TestResult {
    const TABLE: &str =
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'art_direction'";
    let ws = TempDir::new()?;
    let path = WorkspacePaths::of(ws.path()).store_db;
    let db = store(ws.path()).await?;
    let older = WORKSPACE_SCHEMA_VERSION - 1;
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "DROP TABLE art_direction; PRAGMA user_version = {older}"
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

    // Read-only open on an unmigrated store returns None and does not touch the file.
    assert!(WorkspaceDb::connect_readonly(&path).await?.is_none());
    let options = SqliteConnectOptions::new().filename(&path).read_only(true);
    let raw = SqlitePoolOptions::new().connect_with(options).await?;
    assert_eq!(
        (
            count(&raw, TABLE).await?,
            count(&raw, "PRAGMA user_version").await?
        ),
        (0, older)
    );
    raw.close().await;
    assert!(backups()?.is_empty());

    // Two write opens run the migration idempotently and enforce the singleton constraint.
    for _ in 0..2 {
        let db = store(ws.path()).await?;
        assert_eq!(count(db.pool(), TABLE).await?, 1);
        assert_eq!(
            count(db.pool(), "PRAGMA user_version").await?,
            WORKSPACE_SCHEMA_VERSION
        );
        for bad_sql in [
            "INSERT INTO art_direction VALUES (2, '{}', 1, 10)",
            "INSERT INTO art_direction VALUES (1, '{}', 0, 10)",
        ] {
            assert!(
                sqlx::query(bad_sql).execute(db.pool()).await.is_err(),
                "{bad_sql}"
            );
        }
        db.pool().close().await;
    }
    assert_eq!(backups()?.len(), 1);
    Ok(())
}

#[tokio::test]
async fn get_and_save_track_revisions_skip_unchanged_writes_and_refuse_stale_bases() -> TestResult {
    let ws = TempDir::new()?;
    let db = store(ws.path()).await?;
    let art_v1 = rich_art()?;
    let art_v2 = ArtDirection {
        style: "Soft gouache illustration.".to_owned(),
        ..art_v1.clone()
    };
    let art_v3 = ArtDirection::default();

    // Before the first save: None, and any non-zero base_revision is refused.
    assert_eq!(db.get_art_direction().await?, None);
    let stale_initial = db.save_art_direction(&art_v1, Some(1)).await;
    assert!(
        matches!(
            stale_initial,
            Err(DaemonError::Conflict {
                current_version: 0,
                ..
            })
        ),
        "{stale_initial:?}"
    );
    assert_eq!(db.get_art_direction().await?, None);

    // First save starts revision at 1.
    assert_eq!(db.save_art_direction(&art_v1, Some(0)).await?, 1);
    let Some((loaded_v1, rev1, ts1)) = db.get_art_direction().await? else {
        return Err("expected art direction after first save".into());
    };
    assert_eq!((loaded_v1, rev1), (art_v1.clone(), 1));
    assert!(ts1 > 0);

    // Equal body writes nothing (proven by an aborting UPDATE trigger) and keeps rev & timestamp.
    sqlx::raw_sql(
        "CREATE TRIGGER block_art_update BEFORE UPDATE ON art_direction
         BEGIN SELECT RAISE(ABORT, 'unexpected write'); END",
    )
    .execute(db.pool())
    .await?;
    for base in [None, Some(1)] {
        assert_eq!(db.save_art_direction(&art_v1, base).await?, 1, "{base:?}");
    }
    assert_eq!(
        db.get_art_direction().await?,
        Some((art_v1.clone(), 1, ts1))
    );
    sqlx::raw_sql("DROP TRIGGER block_art_update")
        .execute(db.pool())
        .await?;

    // Changed save increments revision; stale bases are refused even when the body matches.
    assert_eq!(db.save_art_direction(&art_v2, Some(1)).await?, 2);
    let Some((loaded_v2, rev2, ts2)) = db.get_art_direction().await? else {
        return Err("expected art direction at revision 2".into());
    };
    assert_eq!((loaded_v2, rev2), (art_v2.clone(), 2));
    for (body, stale_base) in [(&art_v1, 0), (&art_v2, 1), (&art_v3, 3)] {
        let err = db.save_art_direction(body, Some(stale_base)).await;
        assert!(
            matches!(
                err,
                Err(DaemonError::Conflict {
                    current_version: 2,
                    ..
                })
            ),
            "stale_base={stale_base}: {err:?}"
        );
    }
    assert_eq!(db.get_art_direction().await?, Some((art_v2, 2, ts2)));

    // Unchecked changed save raises revision to 3.
    assert_eq!(db.save_art_direction(&art_v3, None).await?, 3);
    let loaded_v3 = db.get_art_direction().await?;
    assert_eq!(loaded_v3.map(|(a, r, _)| (a, r)), Some((art_v3, 3)));
    Ok(())
}

#[tokio::test]
async fn everything_reads_back_after_restart_and_nothing_is_written_to_data_dir() -> TestResult {
    let data_dir = TempDir::new()?;
    let ws = TempDir::new()?;
    let daemon_db = DaemonDb::connect(data_dir.path()).await?;
    let data_entries_before = std::fs::read_dir(data_dir.path())?
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .collect::<Vec<_>>();

    let path = WorkspacePaths::of(ws.path()).store_db;
    let rich = rich_art()?;
    let saved_ts = {
        let db = store(ws.path()).await?;
        assert_eq!(db.save_art_direction(&rich, Some(0)).await?, 1);
        let Some((_, 1, ts)) = db.get_art_direction().await? else {
            return Err("missing saved art direction".into());
        };
        db.pool().close().await;
        ts
    };

    // After restart: both read-only and read-write opens return the exact same record.
    let Some(ro) = WorkspaceDb::connect_readonly(&path).await? else {
        return Err("store should open read-only at current schema version".into());
    };
    assert_eq!(
        ro.get_art_direction().await?,
        Some((rich.clone(), 1, saved_ts))
    );
    ro.pool().close().await;

    let rw = store(ws.path()).await?;
    assert_eq!(rw.get_art_direction().await?, Some((rich, 1, saved_ts)));

    // HC8: nothing written to FLOW_DATA_DIR / state.db.
    let in_state_db = count(
        daemon_db.pool(),
        "SELECT COUNT(*) FROM sqlite_master WHERE name LIKE '%art_direction%'",
    )
    .await?;
    assert_eq!(
        in_state_db, 0,
        "HC8: art_direction belongs only in WorkspaceDb"
    );
    let data_entries_after = std::fs::read_dir(data_dir.path())?
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .collect::<Vec<_>>();
    assert_eq!(data_entries_before, data_entries_after);
    Ok(())
}
