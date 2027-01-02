#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! RETENTION-05: the blob sweep keeps what a record names and what is inside its 5-minute
//! grace (a day for a blob only the `assets` catalog names), a blob reused or named just before its delete stays, and the boundaries of round
//! compaction, KPI pruning and the failed-round backoff.

mod support;

use std::{
    collections::BTreeSet,
    num::NonZeroU32,
    path::Path,
    time::{Duration, SystemTime},
};

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, header},
};
use flow_contracts::{AssetKind, AssetStore as _, Blake3Hash, NodeId, now_utc_ms};
use flow_daemon::{
    DaemonConfig, WorkspaceStores,
    retention_gc::{plan_sweep, remove_unreferenced, text_hashes},
};
use flow_engine::{
    min_retained_unpinned_round,
    session_engine::{next_round_wait_ms, rounds::plan_round_compaction},
};
use serde_json::{Value, json};
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const MIN: u64 = 60_000;
const DAY: u64 = 24 * 60 * MIN;

/// Stores `bytes` in `store`'s CAS and dates its file `age_ms` back.
async fn blob(
    store: &flow_daemon::workspace_stores::WorkspaceStore,
    bytes: &str,
    age_ms: u64,
) -> TestResult<Blake3Hash> {
    let cas = store.asset_store();
    let made = NodeId::new("test");
    let handle = (cas.put_bytes(
        bytes.as_bytes(),
        "b.png",
        AssetKind::Image,
        "image/png",
        &made,
    ))
    .await?;
    let when = SystemTime::now() - Duration::from_millis(age_ms);
    std::fs::File::open(cas.blob_path(&handle.hash)?)?.set_modified(when)?;
    Ok(handle.hash)
}

fn present(store: &flow_daemon::workspace_stores::WorkspaceStore, hash: &Blake3Hash) -> bool {
    store.asset_store().blob_path(hash).is_ok()
}

/// A review comment whose body holds `hash` as a pasted picture line.
async fn comment_naming(
    store: &flow_daemon::workspace_stores::WorkspaceStore,
    id: &str,
    hash: &Blake3Hash,
) -> TestResult {
    sqlx::query(
        "INSERT INTO review_comments (id, session_id, card_id, folder_id, commit_sha, path, side, \
         start_line, end_line, line_text, body, state, anchor_status, created_at_ms, updated_at_ms) \
         VALUES (?1, 's', 'c', 'f', 'sha', 'a.rs', 'new', 1, 1, 'x', ?2, 'open', 'ok', 0, 0)",
    )
    .bind(id)
    .bind(format!("See this:\n![pasted.png](cas:{hash})\n"))
    .execute(store.db().pool())
    .await?;
    Ok(())
}

#[tokio::test]
async fn post_storage_gc_removes_only_unreferenced_blobs_past_the_grace() -> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let (data, ws) = (tmp.path().join("data"), tmp.path().join("ws"));
    std::fs::create_dir_all(&ws)?;
    let cfg = DaemonConfig {
        data_dir: data,
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d = support::start_daemon_without_clis(support::accepted(cfg)).await?;
    let proj = json!({ "name": "Gc", "description": "", "root_path": ws });
    let req = |method: Method, uri: &str, body: String| {
        Request::builder()
            .method(method)
            .uri(uri)
            .header(header::HOST, d.addr().to_string())
            .header(header::ORIGIN, d.origin())
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body))
    };
    let made = (d.router())
        .oneshot(req(Method::POST, "/api/projects", proj.to_string())?)
        .await?;
    assert!(made.status().is_success(), "{}", made.status());
    let store = d.state().workspaces.open(&ws).await?;
    let old = blob(&store, "old and unnamed", 2 * DAY).await?;
    // Only the catalog names an upload whose text is saved later: it gets a day.
    let uploaded = blob(&store, "uploaded, text not saved yet", 10 * MIN).await?;
    let young = blob(&store, "four minutes old", 4 * MIN).await?;
    let avatar = blob(&store, "an agent's picture", 10 * MIN).await?;
    let pasted = blob(&store, "a pasted picture", 10 * MIN).await?;
    sqlx::query(
        "INSERT INTO agent_profiles (id, name, role, avatar_cas_hash, runtime_json, \
         output_contract_json, budgets_json, created_at_utc_ms, updated_at_utc_ms) \
         VALUES ('a', 'A', 'r', ?1, '{}', '{}', '{}', 0, 0)",
    )
    .bind(avatar.as_str())
    .execute(store.db().pool())
    .await?;
    comment_naming(&store, "c1", &pasted).await?;

    let resp = (d.router())
        .oneshot(req(Method::POST, "/api/storage/gc", String::new())?)
        .await?;
    let answer: Value = serde_json::from_slice(&to_bytes(resp.into_body(), 1 << 16).await?)?;
    let size = "old and unnamed".len();
    assert_eq!(answer, json!({ "blobs_removed": 1, "bytes_removed": size }));
    assert!(!present(&store, &old));
    for kept in [&young, &avatar, &pasted, &uploaded] {
        assert!(present(&store, kept), "{kept}");
    }
    let rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM assets WHERE hash = ?1")
        .bind(old.as_str())
        .fetch_one(store.db().pool())
        .await?;
    assert_eq!(rows, 0);
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_blob_reused_or_named_after_it_was_chosen_stays() -> TestResult {
    let tmp = tempfile::TempDir::new()?;
    let ws: &Path = tmp.path();
    let store = WorkspaceStores::new().open(ws).await?;
    let reused = blob(&store, "stored again", 2 * DAY).await?;
    let named = blob(&store, "named in a comment", 2 * DAY).await?;
    let unnamed = blob(&store, "nobody's", 2 * DAY).await?;
    let chosen: BTreeSet<Blake3Hash> = plan_sweep(&store, now_utc_ms())
        .await?
        .into_iter()
        .collect();
    assert_eq!(
        chosen,
        BTreeSet::from([reused.clone(), named.clone(), unnamed.clone()])
    );
    // Between the choice and the delete: a dedupe hit and a new reference.
    let made = NodeId::new("test");
    let cas = store.asset_store();
    (cas.put_bytes(
        b"stored again",
        "b.png",
        AssetKind::Image,
        "image/png",
        &made,
    ))
    .await?;
    comment_naming(&store, "c2", &named).await?;
    let chosen: Vec<Blake3Hash> = chosen.into_iter().collect();
    let report = remove_unreferenced(&store, &chosen, now_utc_ms()).await?;
    assert_eq!(report.blobs_removed, 1);
    assert!(present(&store, &reused) && present(&store, &named));
    assert!(!present(&store, &unnamed));
    Ok(())
}

#[test]
fn references_rounds_kpis_and_failed_round_backoff_keep_their_boundaries() -> TestResult {
    let hash = "ab".repeat(32);
    let mut found = BTreeSet::new();
    for text in [
        format!("![p.png](cas:{hash})"),
        format!("{{\"hash\":\"{}\"}}", hash.to_uppercase()),
        format!("{}0", "c".repeat(64)),
        "d".repeat(63),
    ] {
        text_hashes(&text, &mut found);
    }
    assert_eq!(found, BTreeSet::from([hash]));

    // Failed rounds: none for two, 5 s at the third, doubling to 5 min; a delay is the floor.
    for (failed, want) in [
        (0, 0),
        (2, 0),
        (3, 5_000),
        (4, 10_000),
        (9, 300_000),
        (40, 300_000),
    ] {
        assert_eq!(next_round_wait_ms(0, failed), want, "{failed}");
    }
    assert_eq!(next_round_wait_ms(7_000, 3), 7_000);
    assert_eq!(next_round_wait_ms(7_000, 4), 10_000);

    // 200 rounds stay whole by default, at least 2 ever; unpinned KPIs keep 20 rounds.
    let n = |r: u32| NonZeroU32::new(r).ok_or("zero");
    let all: Vec<NonZeroU32> = (1..=201).filter_map(NonZeroU32::new).collect();
    assert_eq!(plan_round_compaction(&all, 201, n(200)?), [n(1)?]);
    assert!(plan_round_compaction(&all, 200, n(200)?).is_empty());
    assert_eq!(plan_round_compaction(&all, 3, n(1)?), [n(1)?]);
    assert_eq!(min_retained_unpinned_round(25), 6);
    Ok(())
}
