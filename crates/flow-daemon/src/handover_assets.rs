#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! The files a child session's tree collected, handed to its parent (STUDIO-02B): the newest
//! catalog row of each folder and path across the tree, as a [`HandoverAssetManifest`]. A file
//! in a folder whose branch the child delivers travels on that branch; any other is copied out
//! of the workspace's store of files into the child's handover folder
//! (`sessions/<top>/handover/<child>/`), never through a link and never over a file the app did
//! not put there, and the list is written beside the copies as `manifest.json`, masked. The runs
//! of the tree read that folder and write nothing in it.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use flow_contracts::{
    AssetCatalogRecord, AssetKind, AssetStore, Blake3Hash, HANDOVER_ASSETS_MAX,
    HANDOVER_MANIFEST_FILE, HandoverAssetEntry, HandoverAssetItem, HandoverAssetManifest,
    SESSION_ASSETS_PAGE_MAX, SessionId, WorkspacePaths, generate_prefixed_ulid, now_utc_ms,
    projects_agents::DataFieldType,
};
use flow_engine::{
    asset_paths::{FoundAtTarget, WritePlace, decide_asset_write, portable_path_problem},
    handover::ChildReturns,
    mask_json_text,
};
use serde_json::json;

use crate::{
    WorkspaceStore, definitions::atomic_write_bytes, error::DaemonError,
    handovers_db::no_link_below, session_storage::checked,
};

/// The name of the value a child's assets are handed over as.
const ASSETS_VALUE: &str = "assets";

/// What `child`'s tree hands its parent (top session `top`) of the files it collected: a row
/// whose folder is in `delivered` (the folders the child delivers a branch of) travels there,
/// every other is copied into the child's handover folder. A row whose copy is refused is left
/// out and logged. `manifest.json` is written once anything is handed over.
pub async fn hand_tree_assets(
    store: &WorkspaceStore,
    top: &SessionId,
    child: &SessionId,
    delivered: &BTreeSet<&str>,
) -> HandoverAssetManifest {
    let rows = tree_rows(store, child).await.unwrap_or_else(|err| {
        tracing::warn!(session = %child, "handover assets not read: {err}");
        Vec::new()
    });
    let paths = store.paths();
    let dir = if rows.is_empty() {
        Err("nothing to hand over".to_owned())
    } else {
        handover_dir(paths, top, child).await
    };
    let mut entries = Vec::new();
    for record in rows {
        let travels = (record.folder_id.as_deref()).is_some_and(|f| delivered.contains(f));
        let staged_path = match (travels, &dir) {
            (true, _) => None,
            (false, Ok(dir)) => match stage(store, dir, &record).await {
                Ok(at) => Some(relative_to(paths, &at)),
                Err(err) => {
                    let err = flow_engine::mask_secrets(&err);
                    tracing::warn!(session = %child, asset = %record.id, "handover asset not staged: {err}");
                    continue;
                }
            },
            (false, Err(err)) => {
                let err = flow_engine::mask_secrets(err);
                tracing::warn!(session = %child, asset = %record.id, "handover asset not staged: {err}");
                continue;
            }
        };
        entries.push(HandoverAssetEntry {
            record,
            staged_path,
        });
    }
    let manifest = HandoverAssetManifest {
        top_session_id: top.clone(),
        child_session_id: child.clone(),
        entries,
        created_at_utc_ms: now_utc_ms(),
    };
    if let (Ok(dir), false) = (&dir, manifest.entries.is_empty())
        && let Err(err) = write_manifest(dir, &manifest).await
    {
        tracing::warn!(session = %child, "handover manifest not written: {err}");
    }
    manifest
}

/// The entries of the manifest copied into the handover folder, as the handover's items beside
/// the code.
#[must_use]
pub fn staged_items(entries: &[HandoverAssetEntry]) -> Vec<HandoverAssetItem> {
    (entries.iter())
        .filter_map(|e| {
            Some(HandoverAssetItem {
                asset: e.record.file.clone(),
                path: e.staged_path.clone()?,
            })
        })
        .collect()
}

/// Puts `entries` as the `assets` value of `returns` unless the child's flow returned one of its
/// own; then what is wrong with the value of each declared field of type `assets`, item by item.
#[must_use]
pub fn attach_assets(returns: &mut ChildReturns, entries: &[HandoverAssetEntry]) -> Vec<String> {
    if !entries.is_empty() {
        (returns.values.entry(ASSETS_VALUE.to_owned())).or_insert_with(|| json!(entries));
    }
    let mut problems = Vec::new();
    let typed = (returns.declared.iter()).filter(|f| f.field_type == DataFieldType::Assets);
    for field in typed {
        let Some(value) = returns.values.get(&field.name) else {
            continue;
        };
        let Some(items) = value.as_array() else {
            problems.push(format!("'{}' is not a list of assets.", field.name));
            continue;
        };
        let bad = (items.iter().enumerate()).filter(|(_, item)| {
            serde_json::from_value::<HandoverAssetEntry>((*item).clone()).is_err()
        });
        problems.extend(bad.map(|(at, _)| {
            let name = &field.name;
            format!(
                "Item {} of '{name}' is not an asset a session inside handed over.",
                at + 1
            )
        }));
    }
    problems
}

/// Removes the handover folder of `child` (its staged copies and `manifest.json`) after its
/// handover was refused, never through a link. A child that handed over before keeps it: its
/// stored handover points there.
pub async fn remove_refused_staging(store: &WorkspaceStore, top: &SessionId, child: &SessionId) {
    if !matches!(store.db().get_handover(child).await, Ok(None)) {
        return;
    }
    let paths = store.paths();
    let Some(dir) = paths.session_handover_assets_dir(top, child) else {
        return;
    };
    let removed = match no_link_below(&paths.workspace_root, &dir).await {
        Ok(true) => tokio::fs::remove_dir_all(&dir).await,
        Ok(false) => Ok(()),
        Err(err) => Err(err),
    };
    if let Err(err) = removed {
        tracing::warn!(session = %child, "a refused handover's folder was left: {err}");
    }
}

/// `sessions/<top>/handover` of the tree of `top` (as stored and as the system resolves it) when
/// it is a folder there, reached through no link: the runs of that tree may only read it.
pub async fn tree_handover_read_only(paths: &WorkspacePaths, top: &SessionId) -> Vec<PathBuf> {
    let dir = paths.session_handover_assets_dir(top, top);
    let Some(dir) = dir.as_deref().and_then(Path::parent) else {
        return Vec::new();
    };
    if !matches!(no_link_below(&paths.workspace_root, dir).await, Ok(true)) {
        return Vec::new();
    }
    let canonical = tokio::fs::canonicalize(dir).await.ok();
    let mut dirs = vec![dir.to_path_buf()];
    dirs.extend(canonical.filter(|c| c != dir));
    dirs
}

/// The newest row of each folder and path the sessions of `child`'s tree collected: the newest
/// [`HANDOVER_ASSETS_MAX`] of them, sorted by folder and path.
async fn tree_rows(
    store: &WorkspaceStore,
    child: &SessionId,
) -> Result<Vec<AssetCatalogRecord>, DaemonError> {
    let db = store.db();
    let mut newest: BTreeMap<(Option<String>, String), AssetCatalogRecord> = BTreeMap::new();
    for session in db.session_tree(child, None).await? {
        let (mut seen, mut before) = (BTreeSet::new(), None);
        // Newest first: once a session named as many places as are handed over, the rest of its
        // rows are older than all of them.
        while seen.len() < HANDOVER_ASSETS_MAX {
            let page =
                db.list_session_assets(&session.id, before.as_ref(), SESSION_ASSETS_PAGE_MAX);
            let page = page.await?;
            for row in page.assets {
                let key = (row.folder_id.clone(), row.relative_path.to_lowercase());
                seen.insert(key.clone());
                let older = newest.get(&key);
                if older.is_none_or(|o| o.collected_at_utc_ms < row.collected_at_utc_ms) {
                    newest.insert(key, row);
                }
            }
            match page.next_before {
                Some(next) => before = Some(next),
                None => break,
            }
        }
    }
    let mut rows: Vec<AssetCatalogRecord> = newest.into_values().collect();
    rows.sort_by_key(|r| std::cmp::Reverse(r.collected_at_utc_ms));
    rows.truncate(HANDOVER_ASSETS_MAX);
    rows.sort_by(|a, b| (&a.folder_id, &a.relative_path).cmp(&(&b.folder_id, &b.relative_path)));
    Ok(rows)
}

/// The child's handover folder, made where no part of its path in the workspace is a link.
async fn handover_dir(
    paths: &WorkspacePaths,
    top: &SessionId,
    child: &SessionId,
) -> Result<PathBuf, String> {
    let dir = paths.session_handover_assets_dir(top, child);
    let dir = dir.ok_or_else(|| format!("'{top}' or '{child}' is not a plain id"))?;
    let root = &paths.workspace_root;
    no_link_below(root, &dir).await.map_err(|e| e.to_string())?;
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|e| e.to_string())?;
    match no_link_below(root, &dir).await {
        Ok(true) => Ok(dir),
        Ok(false) => Err(format!("{} is not there", dir.display())),
        Err(err) => Err(err.to_string()),
    }
}

/// Copies the file of `record` (a scene: each of its files) into `dir` at its path; where it is.
async fn stage(
    store: &WorkspaceStore,
    dir: &Path,
    record: &AssetCatalogRecord,
) -> Result<PathBuf, String> {
    let rel = &record.relative_path;
    let mut files = vec![(rel.clone(), record.file.hash.clone())];
    if record.file.kind == AssetKind::Scene {
        let kept = store.db().get_catalog_asset(&record.id).await;
        let scene = kept
            .map_err(|e| e.to_string())?
            .and_then(|(_, scene)| scene);
        let scene = scene.ok_or("the files of its scene are not kept")?;
        files = (scene.files.into_iter())
            .map(|f| (format!("{rel}/{}", f.path), f.hash))
            .collect();
    }
    for (path, hash) in &files {
        copy_in(store.asset_store().as_ref(), dir, path, hash).await?;
    }
    Ok(dir.join(rel))
}

/// Copies the kept bytes `hash` to `dir/rel`: a path that works on every system, with no link on
/// its way, never over a file that holds other bytes; under a new name first, then moved there.
async fn copy_in(
    assets: &dyn AssetStore,
    dir: &Path,
    rel: &str,
    hash: &Blake3Hash,
) -> Result<(), String> {
    if let Some(reason) = portable_path_problem(rel) {
        return Err(format!("'{rel}' does not work on every system: {reason}"));
    }
    let target = checked(dir, rel).await?;
    let found = match tokio::fs::symlink_metadata(&target).await {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => FoundAtTarget::Nothing,
        Ok(meta) if meta.is_file() => FoundAtTarget::PlainFile {
            kept_here: holds(&target, hash).await,
        },
        Ok(_) | Err(_) => FoundAtTarget::SomethingElse,
    };
    decide_asset_write(WritePlace::PersonsFolder, found, rel).map_err(|e| e.to_string())?;
    let parent = target.parent().ok_or("no folder")?;
    tokio::fs::create_dir_all(parent)
        .await
        .map_err(|e| e.to_string())?;
    // The folders just made hold no link either.
    checked(dir, rel).await?;
    let tmp = parent.join(format!(".{}.tmp", generate_prefixed_ulid("handover")));
    let copied = async {
        assets
            .materialize(hash, &tmp)
            .await
            .map_err(|e| e.to_string())?;
        tokio::fs::rename(&tmp, &target)
            .await
            .map_err(|e| e.to_string())
    }
    .await;
    if copied.is_err() {
        tokio::fs::remove_file(&tmp).await.ok();
    }
    copied
}

/// Whether the plain file at `at` holds the bytes `hash`.
async fn holds(at: &Path, hash: &Blake3Hash) -> bool {
    let at = at.to_path_buf();
    let read = tokio::task::spawn_blocking(move || -> std::io::Result<String> {
        let mut hasher = blake3::Hasher::new();
        hasher.update_reader(std::fs::File::open(at)?)?;
        Ok(hasher.finalize().to_hex().to_string())
    });
    matches!(read.await, Ok(Ok(found)) if found == hash.as_str())
}

/// `manifest.json` in `dir`, masked, written under a new name and then moved there.
async fn write_manifest(dir: &Path, manifest: &HandoverAssetManifest) -> Result<(), String> {
    let raw = serde_json::to_string_pretty(manifest).map_err(|e| e.to_string())?;
    let at = checked(dir, HANDOVER_MANIFEST_FILE).await?;
    let masked = mask_json_text(&raw);
    (atomic_write_bytes(&at, masked.as_bytes()).await).map_err(|e| e.to_string())
}

/// `at` relative to the workspace folder.
fn relative_to(paths: &WorkspacePaths, at: &Path) -> String {
    let rel = at.strip_prefix(&paths.workspace_root).unwrap_or(at);
    rel.to_string_lossy().into_owned()
}
