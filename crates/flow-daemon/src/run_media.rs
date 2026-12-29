#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! A run's read-only copies of session catalog images reviewed by vision-capable downstream
//! nodes in `.prometheon/runs/<run_id>/media/` (MEDIA-03D), plus shared model vision lookup.
//! Removed when the run ends, and swept on workspace write-open and orphan reap; never read,
//! written or removed through a link.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex, PoisonError, Weak},
};

use flow_contracts::{
    ASSETS_IN_BRIEF_MAX, AssetCatalogId, AssetCatalogRecord, AssetStore, Blake3Hash, HarnessId,
    HarnessRegistry, RunId, WorkspacePaths, catalog::ModelCatalogOverridesFile,
};
use flow_engine::{
    asset_probe::{is_hand_in_picture, probe_file_type, usual_extension},
    catalog_rules::{merge_harness_catalog, model_supports_vision},
    media_review::is_passive_raster_image_mime,
};
use tokio::io::AsyncReadExt as _;

use crate::session_storage::{checked, link_below, refuse_links};

/// Resolves whether `(harness_id, model)` supports vision from the user's merged catalog
/// (`catalog.json`) over the harness descriptor, falling back to the harness's default model
/// when `model` is empty. Returns `None` when unknown or unset.
#[must_use]
pub fn resolve_model_supports_vision(
    catalog: Option<&ModelCatalogOverridesFile>,
    registry: &dyn HarnessRegistry,
    harness_id: &HarnessId,
    model: &str,
) -> Option<bool> {
    let descriptor = registry.descriptor(harness_id)?;
    let entry = catalog.and_then(|file| file.harnesses.get(harness_id));
    let effective = Some(model.trim())
        .filter(|id| !id.is_empty())
        .or_else(|| entry.and_then(|e| e.default_model.as_deref()))
        .or(descriptor.default_model.as_deref())?;
    match entry {
        Some(entry) => {
            let merged = merge_harness_catalog(&descriptor.models, Some(entry));
            model_supports_vision(effective, Some(&merged), Some(&descriptor.models))
        }
        None => model_supports_vision(effective, None, Some(&descriptor.models)),
    }
}

/// A run's read-only copies of reviewed media files; dropping it removes the folder, never
/// through a link.
#[derive(Debug)]
pub struct RunMedia {
    root: PathBuf,
    pub dir: PathBuf,
}

impl Drop for RunMedia {
    fn drop(&mut self) {
        remove_media_dir_soon(self.root.clone(), self.dir.clone());
    }
}

/// Ensures `.prometheon/runs/<run_id>/media/` is removed when a run finishes or its task drops.
/// A run's end path calls [`Self::finish`]; the drop is the last resort (a task that panicked
/// or was dropped), and it never blocks a runtime thread.
#[derive(Debug)]
pub(crate) struct RunMediaCleanupGuard {
    paths: WorkspacePaths,
    run_id: Option<RunId>,
}

impl RunMediaCleanupGuard {
    #[must_use]
    pub(crate) fn new(paths: WorkspacePaths, run_id: RunId) -> Self {
        Self {
            paths,
            run_id: Some(run_id),
        }
    }

    /// Removes the run's media folder off the runtime's threads and waits for it.
    pub(crate) async fn finish(mut self) {
        if let Some(run) = self.run_id.take() {
            remove_run_media(&self.paths, &run).await;
        }
    }
}

impl Drop for RunMediaCleanupGuard {
    fn drop(&mut self) {
        if let Some(dir) = self
            .run_id
            .take()
            .and_then(|r| self.paths.run_media_dir(&r))
        {
            remove_media_dir_soon(self.paths.workspace_root.clone(), dir);
        }
    }
}

/// From a `Drop`: the removal runs on the blocking pool when a runtime is there, so no runtime
/// thread waits on the disk; without one it runs here. What a runtime shutting down never ran
/// is swept when the workspace store next opens for writing.
fn remove_media_dir_soon(root: PathBuf, dir: PathBuf) {
    match tokio::runtime::Handle::try_current() {
        Ok(handle) => drop(handle.spawn_blocking(move || remove_media_dir_sync(&root, &dir))),
        Err(_) => remove_media_dir_sync(&root, &dir),
    }
}

/// Materialized read-only media files for one node execution, by catalog id (reviewer media)
/// or by CAS address (pictures named in a brief).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MaterializedMedia<K = AssetCatalogId> {
    pub dir: PathBuf,
    pub read_only_dirs: Vec<PathBuf>,
    pub paths_by_asset: BTreeMap<K, PathBuf>,
}

/// App-made filename for a materialized image: `<safe_id>.<ext>`.
fn media_file_name(id: &str, mime: &str) -> Option<String> {
    let ext = usual_extension(mime)?;
    let safe_id: String = id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .take(64)
        .collect();
    let stem = if safe_id.is_empty() {
        "media"
    } else {
        safe_id.as_str()
    };
    Some(format!("{stem}.{ext}"))
}

/// Whether `workdir/rel` already exists as a plain file (never a link) with the exact `hash`.
async fn already_in_worktree(
    workdir: &Path,
    rel: &str,
    hash: &Blake3Hash,
    expected_size: u64,
) -> bool {
    let Ok(at) = checked(workdir, rel).await else {
        return false;
    };
    let Ok(meta) = tokio::fs::symlink_metadata(&at).await else {
        return false;
    };
    if !meta.file_type().is_file() || meta.len() != expected_size {
        return false;
    }
    let Ok(file) = tokio::fs::File::open(&at).await else {
        return false;
    };
    let mut reader = file.take(expected_size.saturating_add(1));
    let mut hasher = blake3::Hasher::new();
    let mut buf = vec![0_u8; 32 * 1024];
    let mut total: u64 = 0;
    loop {
        let Ok(n) = reader.read(&mut buf).await else {
            return false;
        };
        if n == 0 {
            break;
        }
        total = total.saturating_add(u64::try_from(n).unwrap_or(u64::MAX));
        if total > expected_size {
            return false;
        }
        if let Some(chunk) = buf.get(..n) {
            hasher.update(chunk);
        }
    }
    total == expected_size && hasher.finalize().to_hex().as_str() == hash.as_str()
}

/// Materializes session catalog raster images (and raster `preview_file` handles for non-image
/// assets) not already present in `workdir` as read-only files under
/// `.prometheon/runs/<run>/media/`. Returns `Ok(None)` without creating any directory when
/// nothing needs materialization.
///
/// # Errors
/// Refuses an invalid `RunId`, any symbolic link along `.prometheon/runs/<run>/media`, a
/// non-directory at `runs/<run>/media`, or a blob / permission error.
pub async fn materialize_run_media(
    paths: &WorkspacePaths,
    assets: &dyn AssetStore,
    run: &RunId,
    workdir: &Path,
    records: &[AssetCatalogRecord],
) -> Result<Option<MaterializedMedia>, String> {
    let dest = paths
        .run_media_dir(run)
        .ok_or_else(|| format!("Invalid run id '{run}'"))?;
    refuse_links(&paths.workspace_root, &dest).await?;

    let mut items: Vec<(AssetCatalogId, String, Blake3Hash)> = Vec::new();
    for record in records.iter().take(ASSETS_IN_BRIEF_MAX as usize) {
        if is_passive_raster_image_mime(&record.file.mime) {
            if !already_in_worktree(
                workdir,
                &record.relative_path,
                &record.file.hash,
                record.file.size_bytes,
            )
            .await
                && let Some(name) = media_file_name(record.id.as_str(), &record.file.mime)
            {
                items.push((record.id.clone(), name, record.file.hash.clone()));
            }
        } else if let Some(preview) = &record.preview_file
            && is_passive_raster_image_mime(&preview.mime)
            && let Some(name) = media_file_name(record.id.as_str(), &preview.mime)
        {
            items.push((record.id.clone(), name, preview.hash.clone()));
        }
    }
    copy_into_run_media(paths, assets, &dest, items).await
}

/// The pictures of this workspace's CAS among `hashes`, copied read-only into the run's media
/// folder as `<hash>.<ext>`, by their address. The bytes decide: only a stored PNG, JPEG, GIF or
/// WebP is copied, and any other address (no such blob, or not a picture) is left out.
/// `Ok(None)` when none is.
///
/// # Errors
/// As [`materialize_run_media`].
pub async fn materialize_cas_pictures(
    paths: &WorkspacePaths,
    assets: &dyn AssetStore,
    run: &RunId,
    hashes: &[Blake3Hash],
) -> Result<Option<MaterializedMedia<Blake3Hash>>, String> {
    let dest = paths
        .run_media_dir(run)
        .ok_or_else(|| format!("Invalid run id '{run}'"))?;
    refuse_links(&paths.workspace_root, &dest).await?;
    let mut items = Vec::new();
    for hash in hashes.iter().take(ASSETS_IN_BRIEF_MAX as usize) {
        let picture = stored_picture_mime(assets, hash).await;
        if let Some(name) = picture.and_then(|mime| media_file_name(hash.as_str(), mime)) {
            items.push((hash.clone(), name, hash.clone()));
        }
    }
    copy_into_run_media(paths, assets, &dest, items).await
}

/// The type of the stored blob `hash` when its bytes are a PNG, JPEG, GIF or WebP picture.
pub async fn stored_picture_mime(
    assets: &dyn AssetStore,
    hash: &Blake3Hash,
) -> Option<&'static str> {
    let file = assets.open_read(hash).await.ok()?;
    let mut head = Vec::with_capacity(16);
    file.take(16).read_to_end(&mut head).await.ok()?;
    probe_file_type(&head)
        .filter(is_hand_in_picture)
        .map(|p| p.mime)
}

/// Copies each `(key, file name, blob)` read-only into the run's media folder `dest`, made if
/// needed; `Ok(None)` without touching the disk when there is nothing to copy.
async fn copy_into_run_media<K: Ord>(
    paths: &WorkspacePaths,
    assets: &dyn AssetStore,
    dest: &Path,
    items: Vec<(K, String, Blake3Hash)>,
) -> Result<Option<MaterializedMedia<K>>, String> {
    if items.is_empty() {
        return Ok(None);
    }

    // Nodes of one run that start together take turns: none finds the folder half made, or
    // made read-only again while it still copies.
    let turn = media_dir_turn(dest);
    let _turn = turn.lock().await;
    match tokio::fs::symlink_metadata(dest).await {
        Ok(meta) => {
            if !meta.file_type().is_dir() {
                return Err(format!("{} is not a folder", dest.display()));
            }
            make_dir_writable_no_links(dest);
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            if let Some(parent) = dest.parent() {
                tokio::fs::create_dir_all(parent)
                    .await
                    .map_err(|e| e.to_string())?;
                refuse_links(&paths.workspace_root, parent).await?;
            }
            match tokio::fs::create_dir(dest).await {
                Ok(()) => {}
                // Made meanwhile by another process: a real folder is used as it is.
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                    make_dir_writable_no_links(dest);
                }
                Err(err) => return Err(err.to_string()),
            }
        }
        Err(err) => return Err(err.to_string()),
    }
    refuse_links(&paths.workspace_root, dest).await?;

    let mut paths_by_asset = BTreeMap::new();
    for (asset_id, file_name, hash) in items {
        let target = dest.join(&file_name);
        refuse_links(&paths.workspace_root, &target).await?;
        let exists = match tokio::fs::symlink_metadata(&target).await {
            Ok(meta) if meta.file_type().is_file() => true,
            Ok(_) => return Err(format!("{} is not a plain file", target.display())),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => false,
            Err(err) => return Err(err.to_string()),
        };
        if !exists {
            assets
                .materialize(&hash, &target)
                .await
                .map_err(|e| e.to_string())?;
            refuse_links(&paths.workspace_root, &target).await?;
            set_readonly_file(&target).await?;
        }
        paths_by_asset.insert(asset_id, target);
    }
    set_readonly_dir(dest).await?;

    let mut read_only_dirs = vec![dest.to_path_buf()];
    if let Ok(canonical) = tokio::fs::canonicalize(dest).await
        && !read_only_dirs.contains(&canonical)
    {
        read_only_dirs.push(canonical);
    }
    Ok(Some(MaterializedMedia {
        dir: dest.to_path_buf(),
        read_only_dirs,
        paths_by_asset,
    }))
}

/// The one lock of a run's media folder in this process, shared by every node of the run
/// that materializes at once; dropped with its last holder.
fn media_dir_turn(dest: &Path) -> Arc<tokio::sync::Mutex<()>> {
    static TURNS: LazyLock<Mutex<HashMap<PathBuf, Weak<tokio::sync::Mutex<()>>>>> =
        LazyLock::new(Mutex::default);
    let mut turns = TURNS.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(turn) = turns.get(dest).and_then(Weak::upgrade) {
        return turn;
    }
    turns.retain(|_, held| held.strong_count() > 0);
    let turn = Arc::new(tokio::sync::Mutex::new(()));
    turns.insert(dest.to_path_buf(), Arc::downgrade(&turn));
    turn
}

/// Removes what is left of a run's reviewer media folder, never through a link.
pub async fn remove_run_media(paths: &WorkspacePaths, run: &RunId) {
    let Some(dir) = paths.run_media_dir(run) else {
        return;
    };
    if refuse_links(&paths.workspace_root, &dir).await.is_err() {
        return;
    }
    let root = paths.workspace_root.clone();
    let _ = tokio::task::spawn_blocking(move || remove_media_dir_sync(&root, &dir)).await;
}

/// Removes any leftover `runs/<run_id>/media` folders for runs not in `live` when a workspace
/// store opens for writing under its folder lock.
pub(crate) async fn sweep_leftover_run_media(paths: &WorkspacePaths, live: &HashSet<RunId>) {
    let is_real_dir = |m: std::fs::Metadata| m.is_dir() && !m.file_type().is_symlink();
    if !tokio::fs::symlink_metadata(&paths.runs)
        .await
        .is_ok_and(is_real_dir)
    {
        return;
    }
    let Ok(mut entries) = tokio::fs::read_dir(&paths.runs).await else {
        return;
    };
    while let Ok(Some(entry)) = entries.next_entry().await {
        let Some(run) = entry.file_name().to_str().map(RunId::new) else {
            continue;
        };
        if !live.contains(&run) {
            remove_run_media(paths, &run).await;
        }
    }
}

#[cfg(unix)]
async fn set_readonly_file(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    tokio::fs::set_permissions(path, std::fs::Permissions::from_mode(0o444))
        .await
        .map_err(|e| e.to_string())
}

#[cfg(not(unix))]
async fn set_readonly_file(path: &Path) -> Result<(), String> {
    let mut perms = tokio::fs::symlink_metadata(path)
        .await
        .map_err(|e| e.to_string())?
        .permissions();
    perms.set_readonly(true);
    tokio::fs::set_permissions(path, perms)
        .await
        .map_err(|e| e.to_string())
}

#[cfg(unix)]
async fn set_readonly_dir(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    tokio::fs::set_permissions(path, std::fs::Permissions::from_mode(0o555))
        .await
        .map_err(|e| e.to_string())
}

#[cfg(not(unix))]
async fn set_readonly_dir(_path: &Path) -> Result<(), String> {
    Ok(())
}

fn make_dir_writable_no_links(path: &Path) {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return;
    };
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700));
    }
    #[cfg(not(unix))]
    {
        let mut perms = meta.permissions();
        if perms.readonly() {
            #[allow(clippy::permissions_set_readonly_false)]
            perms.set_readonly(false);
            let _ = std::fs::set_permissions(path, perms);
        }
    }
}

fn remove_media_dir_sync(root: &Path, dir: &Path) {
    if link_below(root, dir) {
        return;
    }
    let Ok(meta) = std::fs::symlink_metadata(dir) else {
        return;
    };
    if !meta.file_type().is_dir() {
        return;
    }
    make_writable_no_links(dir);
    let _ = std::fs::remove_dir_all(dir);
}

fn make_writable_no_links(path: &Path) {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return;
    };
    if meta.file_type().is_symlink() {
        return;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = if meta.is_dir() { 0o700 } else { 0o600 };
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode));
    }
    #[cfg(not(unix))]
    {
        let mut perms = meta.permissions();
        if perms.readonly() {
            #[allow(clippy::permissions_set_readonly_false)]
            perms.set_readonly(false);
            let _ = std::fs::set_permissions(path, perms);
        }
    }
    if meta.is_dir()
        && let Ok(entries) = std::fs::read_dir(path)
    {
        for entry in entries.flatten() {
            make_writable_no_links(&entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use flow_contracts::{AssetHandle, AssetKind, AssetMadeBy, NodeId};
    use flow_git_cas::FsAssetStore;

    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn record(
        id: &str,
        rel: &str,
        file: AssetHandle,
        preview_file: Option<AssetHandle>,
    ) -> AssetCatalogRecord {
        AssetCatalogRecord {
            id: AssetCatalogId::new(id),
            session_id: None,
            turn_id: None,
            card_id: None,
            run_id: RunId::new("run_prev"),
            node_id: NodeId::new("artist"),
            iteration: 0,
            invocation_id: None,
            agent_id: None,
            folder_id: None,
            relative_path: rel.to_owned(),
            file,
            measures: None,
            description: None,
            made_by: AssetMadeBy::NotReported,
            version: 1,
            in_lfs: None,
            collected_at_utc_ms: 1,
            source_path: None,
            preview_file,
        }
    }

    #[tokio::test]
    async fn materialize_skips_in_worktree_refuses_symlinks_and_cleans_up() -> TestResult {
        let tmp = tempfile::TempDir::new()?;
        let root = std::fs::canonicalize(tmp.path())?;
        let ws = root.join("ws");
        let worktree = root.join("wt");
        std::fs::create_dir_all(ws.join("art"))?;
        std::fs::create_dir_all(worktree.join("art"))?;
        let paths = WorkspacePaths::of(&ws);
        let store = FsAssetStore::new(&paths.assets);

        let png_in = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDRin00";
        let png_out = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDRout0";
        let png_prev = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDRprv0";
        let h_in = store
            .put_bytes(
                png_in,
                "in.png",
                AssetKind::Image,
                "image/png",
                &NodeId::new("a"),
            )
            .await?;
        let h_out = store
            .put_bytes(
                png_out,
                "out.png",
                AssetKind::Image,
                "image/png",
                &NodeId::new("a"),
            )
            .await?;
        let h_prev = store
            .put_bytes(
                png_prev,
                "prev.png",
                AssetKind::Image,
                "image/png",
                &NodeId::new("a"),
            )
            .await?;
        let h_glb = store
            .put_bytes(
                b"glTF\x02\0\0\0",
                "m.glb",
                AssetKind::Model3d,
                "model/gltf-binary",
                &NodeId::new("a"),
            )
            .await?;
        std::fs::write(worktree.join("art/in.png"), png_in)?;

        let records = vec![
            record("asc_in", "art/in.png", h_in, None),
            record("asc_out", "art/out.png", h_out, None),
            record("asc_glb", "art/m.glb", h_glb, Some(h_prev)),
        ];
        let run = RunId::new("run_media_1");
        let made = materialize_run_media(&paths, &store, &run, &worktree, &records)
            .await?
            .ok_or("expected materialized media")?;
        assert!(
            !made
                .paths_by_asset
                .contains_key(&AssetCatalogId::new("asc_in"))
        );
        let out_path = made
            .paths_by_asset
            .get(&AssetCatalogId::new("asc_out"))
            .ok_or("missing asc_out")?;
        let prev_path = made
            .paths_by_asset
            .get(&AssetCatalogId::new("asc_glb"))
            .ok_or("missing asc_glb preview")?;
        assert_eq!(std::fs::read(out_path)?, png_out);
        assert_eq!(std::fs::read(prev_path)?, png_prev);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(out_path)?.permissions().mode() & 0o777,
                0o444
            );
            assert_eq!(
                std::fs::metadata(&made.dir)?.permissions().mode() & 0o777,
                0o555
            );
        }

        remove_run_media(&paths, &run).await;
        assert!(!made.dir.exists());

        #[cfg(unix)]
        {
            let run_link = RunId::new("run_media_link");
            let media_dir = paths.run_media_dir(&run_link).ok_or("media dir")?;
            std::fs::create_dir_all(media_dir.parent().ok_or("parent")?)?;
            std::os::unix::fs::symlink(root.join("outside"), &media_dir)?;
            let err = materialize_run_media(&paths, &store, &run_link, &worktree, &records)
                .await
                .err()
                .ok_or("expected symlink refusal")?;
            assert!(err.contains("symbolic link"), "{err}");
        }
        Ok(())
    }

    /// Three nodes of one run that start together each get all eight copies: none is refused
    /// because another made the folder first or made it read-only while it still copied.
    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn nodes_of_one_run_that_start_together_all_get_their_media() -> TestResult {
        let mut failures: Vec<String> = Vec::new();
        for round in 0..20 {
            let tmp = tempfile::TempDir::new()?;
            let root = std::fs::canonicalize(tmp.path())?;
            let ws = root.join("ws");
            std::fs::create_dir_all(&ws)?;
            let paths = WorkspacePaths::of(&ws);
            let store = Arc::new(FsAssetStore::new(&paths.assets));
            let mut records = Vec::new();
            for n in 0..8 {
                let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
                bytes.extend_from_slice(format!("pic{n}").as_bytes());
                let name = format!("p{n}.png");
                let node = NodeId::new("a");
                let file =
                    (store.put_bytes(&bytes, &name, AssetKind::Image, "image/png", &node)).await?;
                records.push(record(
                    &format!("asc_{n}"),
                    &format!("art/{name}"),
                    file,
                    None,
                ));
            }
            let run = RunId::new("run_media_race");
            let mut tasks = Vec::new();
            for node in 0..3 {
                let worktree = root.join(format!("wt{node}"));
                std::fs::create_dir_all(&worktree)?;
                let (paths, store, run, records) = (
                    paths.clone(),
                    Arc::clone(&store),
                    run.clone(),
                    records.clone(),
                );
                tasks.push(tokio::spawn(async move {
                    materialize_run_media(&paths, store.as_ref(), &run, &worktree, &records).await
                }));
            }
            for (node, task) in tasks.into_iter().enumerate() {
                match task.await? {
                    Ok(Some(made)) if made.paths_by_asset.len() == 8 => {}
                    Ok(Some(_)) => failures.push(format!("round {round} node {node}: partial")),
                    Ok(None) => failures.push(format!("round {round} node {node}: nothing")),
                    Err(err) => failures.push(format!("round {round} node {node}: {err}")),
                }
            }
            remove_run_media(&paths, &run).await;
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
        Ok(())
    }

    /// Read-only files inside read-only folders, two deep: what a run's media folder may hold.
    #[cfg(unix)]
    fn read_only_tree(dir: &Path) -> std::io::Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let deep = dir.join("sub/deeper");
        std::fs::create_dir_all(&deep)?;
        for folder in [deep.as_path(), &dir.join("sub"), dir] {
            let file = folder.join("copy.png");
            std::fs::write(&file, b"png")?;
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o444))?;
            std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o555))?;
        }
        Ok(())
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_end_of_a_run_and_a_dropped_guard_remove_nested_read_only_folders() -> TestResult {
        let tmp = tempfile::TempDir::new()?;
        let paths = WorkspacePaths::of(&std::fs::canonicalize(tmp.path())?);

        let ended = RunId::new("run_media_end");
        let dir = paths.run_media_dir(&ended).ok_or("media dir")?;
        read_only_tree(&dir)?;
        RunMediaCleanupGuard::new(paths.clone(), ended)
            .finish()
            .await;
        assert!(!dir.exists(), "the run's end removes the whole folder");

        // A dropped guard hands the removal to the blocking pool: it is done soon, not here.
        let dropped = RunId::new("run_media_drop");
        let dir = paths.run_media_dir(&dropped).ok_or("media dir")?;
        read_only_tree(&dir)?;
        drop(RunMediaCleanupGuard::new(paths.clone(), dropped));
        let gone = tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while dir.exists() {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        });
        assert!(gone.await.is_ok(), "a dropped guard removes the folder");
        Ok(())
    }
}
