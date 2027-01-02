#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! The texts a workspace stored before masking are cleaned once, at the write open that upgrades
//! its store (MASKING-07). Keys are made up at run time from the shipped patterns.

use std::{
    collections::BTreeMap,
    num::NonZeroU32,
    path::{Path, PathBuf},
};

use flow_contracts::{AssetKind, AssetStore, Blake3Hash, NodeId, RunId, SessionId, WorkspacePaths};
use flow_daemon::{
    WorkspaceDb, WorkspaceLookup, WorkspaceStores,
    backup::{CreateBackupOptions, create_workspace_backup},
    old_text_scrub::{RUN_TEXT_TABLES, ScrubStop},
};
use flow_engine::{SECRET_REMOVED_MARK, replay_keys::inputs_dir};
use flow_git_cas::FsAssetStore;
use serde_json::{Value, json};
use sqlx::{AssertSqlSafe, Connection, SqliteConnection, sqlite::SqliteConnectOptions};
use tempfile::TempDir;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

/// Two keys of the first shipped shape, built from pieces.
fn keys() -> TestResult<(String, String)> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../definitions/secret-patterns.json");
    let doc: Value = serde_json::from_str(&std::fs::read_to_string(path)?)?;
    let shape = &doc["key_shapes"][0];
    let prefix = shape["prefix"].as_str().ok_or("no prefix")?;
    let len = usize::try_from(shape["min_length"].as_u64().ok_or("no min_length")?)? + 8;
    let alphabet = b"abcdefghjkmnpqrstuvwxyz23456789ABCDEFGHJKLMNPQRSTUVWXYZ";
    let body = |seed: usize| -> String {
        let pick = |i: usize| char::from(alphabet[(seed * 31 + i * 17 + i * i) % alphabet.len()]);
        std::iter::once('7').chain((1..len).map(pick)).collect()
    };
    Ok((
        format!("{prefix}{}", body(3)),
        format!("{prefix}{}", body(11)),
    ))
}

async fn put(paths: &WorkspacePaths, text: &str) -> TestResult<String> {
    let store = FsAssetStore::new(&paths.assets);
    let node = NodeId::new("n");
    let handle = (store.put_bytes(
        text.as_bytes(),
        "t.txt",
        AssetKind::Text,
        "text/plain",
        &node,
    ))
    .await?;
    Ok(handle.hash.as_str().to_owned())
}

fn blob_there(paths: &WorkspacePaths, hash: &str) -> bool {
    FsAssetStore::new(&paths.assets)
        .blob_path(&Blake3Hash::new(hash))
        .is_ok()
}

struct Fixture {
    removed: Vec<String>,
    clean: Vec<String>,
    kept: Vec<(String, Vec<u8>)>,
}

/// A store of schema 45 holding `key` in every text column of the run-text tables, in a blob of
/// each kind a row names, in a run log, a round file (a JSON number after a key name too) and a
/// file handed to a node; a link where the log's masked copy is written; with `kept`, a cut
/// patch, a code diff and a locked document holding that other key (the locked one also named
/// by a declared document).
async fn old_store(root: &Path, key: &str, kept: Option<&str>) -> TestResult<Fixture> {
    std::fs::create_dir_all(root)?;
    let paths = WorkspacePaths::of(root);
    WorkspaceDb::connect(&paths.store_db)
        .await?
        .pool()
        .close()
        .await;
    let opts = SqliteConnectOptions::new()
        .filename(&paths.store_db)
        .foreign_keys(false);
    let mut conn = SqliteConnection::connect_with(&opts).await?;
    for table in RUN_TEXT_TABLES.split_whitespace() {
        let cols: Vec<(String, String, i64)> =
            sqlx::query_as("SELECT name, type, pk FROM pragma_table_info(?1)")
                .bind(table)
                .fetch_all(&mut conn)
                .await?;
        let cols: Vec<_> = (cols.into_iter())
            .filter(|(_, ty, pk)| !(*pk == 1 && ty == "INTEGER"))
            .collect();
        let names = cols.iter().map(|(n, _, _)| format!("\"{n}\""));
        let sql = format!(
            "INSERT INTO {table} ({}) VALUES ({})",
            names.collect::<Vec<_>>().join(", "),
            vec!["?"; cols.len()].join(", ")
        );
        let mut insert = sqlx::query(AssertSqlSafe(sql));
        for (name, ty, pk) in &cols {
            insert = if ty.contains("INT") || ty == "REAL" {
                insert.bind(1_i64)
            } else if name == "value_kind" {
                insert.bind("text")
            } else if let Some(word) = checked_word(table, name) {
                insert.bind(word)
            } else if *pk > 0 || name == "id" || name.ends_with("_id") {
                insert.bind(format!("{table}-{name}"))
            } else {
                insert.bind(format!("{name} {key}"))
            };
        }
        insert.execute(&mut conn).await?;
    }
    let mut removed = Vec::new();
    for what in [
        "prompt",
        "reasoning",
        "output",
        "raw log",
        "part",
        "args",
        "result",
        "artifact",
        "node log",
        "sub prompt",
        "sub result",
        "transcript",
    ] {
        removed.push(put(&paths, &format!("{what} {key}")).await?);
    }
    let [
        prompt,
        reasoning,
        output,
        log,
        part,
        args,
        result,
        art,
        node_log,
        sub_p,
        sub_r,
        sub_t,
    ] = <[String; 12]>::try_from(removed.clone()).map_err(|_| "twelve blobs")?;
    let (answer_log, clean_log, clean_part) = (
        put(&paths, "the answer's log").await?,
        put(&paths, "a clean log").await?,
        put(&paths, "a clean part").await?,
    );
    removed.push(answer_log.clone());
    let parts =
        |hash: &str| format!(r#"[{{"section":"main","content":"head","blob_hash":"{hash}"}}]"#);
    for (id, blobs, log, records, answer) in [
        (
            "inv_blobs",
            [Some(prompt), Some(reasoning), Some(output)],
            log,
            parts(&part),
            "head".to_owned(),
        ),
        (
            "inv_answer",
            [None, None, None],
            answer_log,
            "[]".to_owned(),
            format!("answer {key}"),
        ),
        (
            "inv_clean",
            [None, None, None],
            clean_log.clone(),
            parts(&clean_part),
            "fine".to_owned(),
        ),
    ] {
        sqlx::query(
            "INSERT INTO invocations (id, run_id, node_id, agent_id, started_at_utc_ms, \
             prompt_blob_hash, reasoning_blob_hash, output_blob_hash, log_blob_hash, \
             prompt_records_json, final_text) VALUES (?1, 'run-1', 'n', 'a', 1, ?2, ?3, ?4, ?5, ?6, ?7)",
        )
        .bind(id)
        .bind(&blobs[0])
        .bind(&blobs[1])
        .bind(&blobs[2])
        .bind(log)
        .bind(records)
        .bind(answer)
        .execute(&mut conn)
        .await?;
    }
    let artifact = "INSERT INTO artifacts (id, session_id, turn_id, producer, iteration, name, \
        relative_path, artifact_type, mime, blake3_hash, size_bytes, created_at_utc_ms, \
        content_text, offloaded) VALUES (?1, 's', 't', 'p', 1, 'doc.md', 'doc.md', ?2, \
        'text/plain', ?3, 1, 1, ?4, 1)";
    let mut rows = vec![
        (
            artifact,
            vec!["art_blobs".to_owned(), "text".into(), art, "head".into()],
        ),
        (
            "INSERT INTO tool_calls (id, invocation_id, seq, tool, args_json, result_preview, \
          args_blob_hash, result_blob_hash, started_at_utc_ms, duration_ms) \
          VALUES ('tc_blobs', 'inv_blobs', 1, 't', '{}', 'head', ?1, ?2, 1, 1)",
            vec![args, result],
        ),
        (
            "INSERT INTO node_runs (run_id, node_id, status, iteration, quota_json, outputs_json, \
          log_asset_json) VALUES ('run-1', 'node_log', 'Succeeded', 1, '{}', '{}', ?1)",
            vec![json!({ "hash": node_log }).to_string()],
        ),
        (
            "INSERT INTO sub_runs (id, invocation_id, depth, state, mode, started_at_utc_ms, \
          prompt_blob_hash, result_blob_hash, transcript_blob_hash) \
          VALUES ('sub_blobs', 'inv_blobs', 1, 'done', 'm', 1, ?1, ?2, ?3)",
            vec![sub_p, sub_r, sub_t],
        ),
    ];
    let mut kept_blobs = Vec::new();
    if let Some(other) = kept {
        let [patch, locked, diff] = [
            format!("patch {other}"),
            format!("locked {other}"),
            format!("diff {other}"),
        ];
        let hashes = [
            put(&paths, &patch).await?,
            put(&paths, &locked).await?,
            put(&paths, &diff).await?,
        ];
        let snap = json!({ "protected_documents": [{ "path": "spec.md", "content_hash": hashes[1],
            "step_id": "s", "locked_at_utc_ms": 1 }] });
        rows.extend([
            ("INSERT INTO cut_runs (session_id, run_id, node_id, attempt, patch_asset_hash, \
              cut_reason, cut_at_utc_ms) VALUES ('ses_kept', 'run_kept', 'n', 1, ?1, 'user', 1)",
             vec![hashes[0].clone()]),
            ("INSERT INTO sessions (id, status, session_json, created_at_utc_ms, updated_at_utc_ms) \
              VALUES ('ses_kept', 'Finished', ?1, 1, 1)", vec![snap.to_string()]),
            (artifact, vec!["art_kept_diff".into(), "code_diff".into(), hashes[2].clone(), diff.clone()]),
            (artifact, vec!["art_kept_doc".into(), "text".into(), hashes[1].clone(), "doc head".into()]),
        ]);
        kept_blobs = hashes
            .into_iter()
            .zip([patch, locked, diff].map(String::into_bytes))
            .collect();
    }
    for (sql, values) in rows {
        let mut insert = sqlx::query(sql);
        for value in values {
            insert = insert.bind(value);
        }
        insert.execute(&mut conn).await?;
    }
    sqlx::raw_sql("DROP TABLE old_text_scrub; PRAGMA user_version = 45;")
        .execute(&mut conn)
        .await?;
    conn.close().await?;
    let logs = paths.runs.join("run-1").join("logs");
    std::fs::create_dir_all(&logs)?;
    std::fs::write(logs.join("a.log"), format!("line {key}\n"))?;
    std::fs::write(logs.join("b.log"), "clean\n")?;
    #[cfg(unix)]
    std::os::unix::fs::symlink(root.join("outside.txt"), logs.join(".a.log.masked.tmp"))?;
    let round = round_file(&paths)?;
    std::fs::create_dir_all(round.parent().ok_or("no round folder")?)?;
    let data = json!({ "note": key, "NEXT_PAGE_TOKEN": 12_345_678_901_234_567_u64 });
    std::fs::write(&round, serde_json::to_string_pretty(&data)?)?;
    let scratch = paths.run_scratch_dir(&RunId::new("run-1"), &NodeId::new("n"));
    let handed = inputs_dir(&scratch.ok_or("no scratch")?).join("brief");
    std::fs::create_dir_all(&handed)?;
    std::fs::write(handed.join("brief.md"), format!("brief {key}\n"))?;
    Ok(Fixture {
        removed,
        clean: vec![clean_log, clean_part],
        kept: kept_blobs,
    })
}

fn round_file(paths: &WorkspacePaths) -> TestResult<PathBuf> {
    let (session, node) = (SessionId::new("ses_r"), NodeId::new("n_data"));
    let file = paths.session_round_output_file(&session, NonZeroU32::MIN, &node, true);
    Ok(file.ok_or("no round file")?)
}

fn files(dir: &Path) -> TestResult<BTreeMap<PathBuf, Vec<u8>>> {
    let (mut out, mut stack) = (BTreeMap::new(), vec![dir.to_path_buf()]);
    while let Some(at) = stack.pop() {
        for entry in std::fs::read_dir(&at)? {
            let path = entry?.path();
            let meta = std::fs::symlink_metadata(&path)?;
            if meta.is_dir() {
                stack.push(path);
            } else if meta.is_file() {
                out.insert(path.strip_prefix(dir)?.to_path_buf(), std::fs::read(&path)?);
            }
        }
    }
    Ok(out)
}

fn holds(bytes: &[u8], needle: &str) -> bool {
    bytes.windows(needle.len()).any(|w| w == needle.as_bytes())
}

/// Every row of the run-text tables and the cleaning's state, as `quote()`d values (event times
/// left out).
async fn dump(store: &Path) -> TestResult<BTreeMap<String, Vec<String>>> {
    let mut conn =
        SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(store)).await?;
    let mut out = BTreeMap::new();
    for table in RUN_TEXT_TABLES.split_whitespace().chain(["old_text_scrub"]) {
        let cols: Vec<String> =
            sqlx::query_scalar("SELECT name FROM pragma_table_info(?1) WHERE name <> 'ts_utc_ms'")
                .bind(table)
                .fetch_all(&mut conn)
                .await?;
        let expr = cols
            .iter()
            .map(|c| format!("quote(\"{c}\")"))
            .collect::<Vec<_>>();
        if expr.is_empty() {
            continue;
        }
        let sql = format!(
            "SELECT {} FROM {table} ORDER BY rowid",
            expr.join(" || ',' || ")
        );
        out.insert(
            table.to_owned(),
            sqlx::query_scalar(AssertSqlSafe(sql))
                .fetch_all(&mut conn)
                .await?,
        );
    }
    conn.close().await?;
    Ok(out)
}

async fn events(store: &Path) -> TestResult<Vec<Value>> {
    let mut conn =
        SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(store)).await?;
    let raw: Vec<String> = sqlx::query_scalar(
        "SELECT payload_json FROM events WHERE kind = 'session.old_texts_cleaned' ORDER BY seq",
    )
    .fetch_all(&mut conn)
    .await?;
    conn.close().await?;
    Ok(raw
        .iter()
        .map(|r| serde_json::from_str(r))
        .collect::<Result<_, _>>()?)
}

/// The event: numbers only. 32 records are the 25 key rows, the six that named a blob and the
/// usage record step 56 filled from the key row of `invocations`; three files are masked (a log,
/// a round file, a handed file).
fn cleaned(finished: bool) -> Value {
    let (records, logs) = if finished { (32, 3) } else { (0, 0) };
    json!({ "stream": "session", "event": { "type": "old_texts_cleaned",
        "records_changed": records, "logs_changed": logs, "logs_removed": 3, "blobs_removed": 10,
        "finished": finished } })
}

fn copies(paths: &WorkspacePaths) -> TestResult<usize> {
    let names = files(&paths.root)?.into_keys();
    Ok(names
        .filter(|n| n.to_string_lossy().contains(".pre-migration."))
        .count())
}

/// A text column whose CHECK takes only some words, or that a trigger keeps as it is: a valid
/// value, never the key.
fn checked_word(table: &str, column: &str) -> Option<&'static str> {
    match (table, column) {
        ("usage_records", "source") => Some("run"),
        ("usage_records", "cost_source") => Some("catalog"),
        ("usage_records", "billing_class") => Some("plan"),
        // A set cost is frozen (step 57): its date is always a date, never a text to mask.
        ("usage_records", "price_date") => Some("2027-01-01"),
        _ => None,
    }
}

#[tokio::test]
async fn an_old_store_is_cleaned_once_at_its_write_open_and_never_by_a_get() -> TestResult {
    let (key, other) = keys()?;
    let tmp = TempDir::new()?;
    let (root, data) = (tmp.path().join("ws"), tmp.path().join("data"));
    let fixture = old_store(&root, &key, Some(&other)).await?;
    std::fs::create_dir_all(&data)?;
    std::fs::write(root.join("notes.txt"), &key)?;
    std::fs::write(data.join("settings.json"), &key)?;
    let paths = WorkspacePaths::of(&root);
    // The usage records step 56 adds for the old invocations are new rows, not kept ones (their
    // filling is tested in usage_records_integration).
    let kept_rows = |mut dump: BTreeMap<String, Vec<String>>| -> Vec<String> {
        dump.remove("usage_records");
        let rows = dump.into_values().flatten();
        rows.filter(|r| r.contains("_clean'") || r.contains("_kept"))
            .collect()
    };
    let before_rows = kept_rows(dump(&paths.store_db).await?);
    assert_eq!(before_rows.len(), 5, "{before_rows:?}");
    let unshared = |all: BTreeMap<PathBuf, Vec<u8>>| -> BTreeMap<PathBuf, Vec<u8>> {
        let shm = |p: &PathBuf| {
            p.to_string_lossy().ends_with("-shm") || p.to_string_lossy().ends_with("-wal")
        };
        all.into_iter().filter(|(p, _)| !shm(p)).collect()
    };
    let before = unshared(files(&paths.root)?);

    // A GET looks: the store is not upgraded and nothing under .prometheon changes.
    let stores = WorkspaceStores::new();
    let looked = stores.lookup(&root).await?;
    assert!(!matches!(looked, WorkspaceLookup::Open(_)));
    assert_eq!(unshared(files(&paths.root)?), before);

    let store = stores.open(&root).await?;
    let tail = &key[key.len() - 20..];
    for (path, bytes) in files(&paths.root)? {
        assert!(!holds(&bytes, tail), "{} holds the key", path.display());
    }
    assert_eq!(copies(&paths)?, 0);
    assert!(fixture.removed.iter().all(|h| !blob_there(&paths, h)));
    assert!(fixture.clean.iter().all(|h| blob_there(&paths, h)));
    for (hash, bytes) in &fixture.kept {
        let path = FsAssetStore::new(&paths.assets).blob_path(&Blake3Hash::new(hash))?;
        assert_eq!(&std::fs::read(path)?, bytes);
    }
    assert_eq!(kept_rows(dump(&paths.store_db).await?), before_rows);
    let refs: (i64, i64, i64, i64, String, String) = sqlx::query_as(
        "SELECT (SELECT COUNT(*) FROM invocations WHERE COALESCE(prompt_blob_hash, \
           reasoning_blob_hash, output_blob_hash) IS NOT NULL OR id = 'inv_answer' AND \
           log_blob_hash IS NOT NULL), \
         (SELECT COUNT(*) FROM tool_calls WHERE COALESCE(args_blob_hash, result_blob_hash) IS NOT NULL) \
           + (SELECT COUNT(*) FROM sub_runs WHERE COALESCE(prompt_blob_hash, result_blob_hash, \
           transcript_blob_hash) IS NOT NULL), \
         (SELECT COUNT(*) FROM node_runs WHERE node_id = 'node_log' AND log_asset_json IS NOT NULL), \
         (SELECT offloaded FROM artifacts WHERE id = 'art_blobs'), \
         (SELECT prompt_records_json || content_text FROM invocations, artifacts \
           WHERE invocations.id = 'inv_blobs' AND artifacts.id = 'art_blobs'), \
         (SELECT final_text FROM invocations WHERE id = 'inv_answer')",
    )
    .fetch_one(store.db().pool())
    .await?;
    assert_eq!((refs.0, refs.1, refs.2, refs.3), (0, 0, 0, 0));
    assert!(
        !refs.4.contains("blob_hash") && refs.4.ends_with("head"),
        "{}",
        refs.4
    );
    assert_eq!(refs.5, "answer [secret removed]");
    let round: Value = serde_json::from_slice(&std::fs::read(round_file(&paths)?)?)?;
    assert_eq!(round["NEXT_PAGE_TOKEN"], SECRET_REMOVED_MARK);
    assert!(!root.join("outside.txt").exists(), "written through a link");
    assert_eq!(std::fs::read(root.join("notes.txt"))?, key.as_bytes());
    assert_eq!(std::fs::read(data.join("settings.json"))?, key.as_bytes());
    assert_eq!(events(&paths.store_db).await?, vec![cleaned(true)]);

    // A second write open rewrites no row and logs no second event.
    drop(store);
    stores.close_all().await;
    let first = dump(&paths.store_db).await?;
    drop(stores.open(&root).await?);
    stores.close_all().await;
    assert_eq!(dump(&paths.store_db).await?, first);
    assert_eq!(events(&paths.store_db).await?.len(), 1);
    Ok(())
}

#[tokio::test]
async fn a_stopped_or_failed_cleaning_goes_on_at_the_next_write_open() -> TestResult {
    let (key, _) = keys()?;
    let tmp = TempDir::new()?;
    let roots = ["straight", "stopped", "stuck"].map(|n| tmp.path().join(n));
    for root in &roots {
        old_store(root, &key, None).await?;
    }
    let [straight, stopped, stuck] = roots.map(|root| WorkspacePaths::of(&root));
    WorkspaceDb::connect(&straight.store_db)
        .await?
        .pool()
        .close()
        .await;

    // Stopped after the files, then after 14 of the 31 rows: it ends as the straight one.
    let scrub = WorkspaceDb::connect_scrubbing;
    scrub(&stopped.store_db, ScrubStop::AfterFiles)
        .await?
        .pool()
        .close()
        .await;
    let after_files = dump(&stopped.store_db).await?;
    assert!(after_files["events"].iter().any(|r| r.contains(&key)));
    assert!(!holds(
        &std::fs::read(stopped.runs.join("run-1/logs/a.log"))?,
        &key
    ));
    scrub(&stopped.store_db, ScrubStop::AfterRows(14))
        .await?
        .pool()
        .close()
        .await;
    let state = &dump(&stopped.store_db).await?["old_text_scrub"];
    assert!(state[0].starts_with("1,'rows','sessions',"), "{state:?}");
    WorkspaceDb::connect(&stopped.store_db)
        .await?
        .pool()
        .close()
        .await;
    assert_eq!(
        dump(&stopped.store_db).await?,
        dump(&straight.store_db).await?
    );
    let others = |p: &WorkspacePaths| -> TestResult<BTreeMap<PathBuf, Vec<u8>>> {
        let all = files(&p.root)?.into_iter();
        Ok(all
            .filter(|(n, _)| !n.to_string_lossy().starts_with("store.db"))
            .collect())
    };
    assert_eq!(others(&stopped)?, others(&straight)?);
    assert_eq!(events(&stopped.store_db).await?, vec![cleaned(true)]);

    // A log that cannot be written: the store still opens both ways, keeps its copy, says so.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let log = stuck.runs.join("run-1/logs/a.log");
        std::fs::set_permissions(&log, std::fs::Permissions::from_mode(0o400))?;
        WorkspaceDb::connect(&stuck.store_db)
            .await?
            .pool()
            .close()
            .await;
        let reader = WorkspaceDb::connect_readonly(&stuck.store_db)
            .await?
            .ok_or("no read open")?;
        reader.pool().close().await;
        assert_eq!(copies(&stuck)?, 1);
        assert_eq!(events(&stuck.store_db).await?, vec![cleaned(false)]);
        let refused = create_workspace_backup(&stuck, CreateBackupOptions::default()).await;
        assert!(refused.is_err());
        std::fs::set_permissions(&log, std::fs::Permissions::from_mode(0o600))?;
    }
    WorkspaceDb::connect(&stuck.store_db)
        .await?
        .pool()
        .close()
        .await;
    assert_eq!(copies(&stuck)?, 0);
    assert_eq!(events(&stuck.store_db).await?.last(), Some(&cleaned(true)));
    create_workspace_backup(&stuck, CreateBackupOptions::default()).await?;
    Ok(())
}
