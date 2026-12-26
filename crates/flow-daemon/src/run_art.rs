#![forbid(unsafe_code)]

//! A run's read-only copies of the art direction's reference pictures in
//! `.prometheon/runs/<run_id>/art/` (ART-04B). Removed when the run ends, and swept on
//! workspace write-open and orphan reap; never read, written or removed through a link.

use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
};

use flow_contracts::{
    ART_REFERENCES_MAX, ArtDirection, AssetStore, Blake3Hash, FlowGraph, NodeId, NodeKind,
    OutputKind, RunId, WorkspacePaths, session_runtime::InvocationKind,
};
use flow_engine::{
    art_direction::{gets_art_direction, reference_file_name},
    prompt_composer::node_output_contract,
};

use futures_util::future::BoxFuture;

use crate::{
    WorkspaceDb,
    agent_executor::PlannedNode,
    error::DaemonError,
    session_storage::{link_below, refuse_links},
};

/// The project's art direction for a run outside a session, when it says anything. Boxed in its
/// own frame, as is [`materialize_run_art_dirs`]: the start of a run, on the session driver's
/// deepest call chain, keeps only a pointer (a debug build keeps every future it builds in its
/// frame).
pub fn project_art_direction(
    db: &WorkspaceDb,
) -> BoxFuture<'_, Result<Option<ArtDirection>, DaemonError>> {
    Box::pin(async move {
        let art = db.get_art_direction().await?.map(|(art, _, _)| art);
        Ok(art.filter(|art| !art.is_empty()))
    })
}

/// A run's copies of the art direction's pictures, if any, and the folders it reads them from.
pub type MadeArt = (Option<RunArt>, Vec<PathBuf>);

/// [`materialize_run_art`], with the folders the run reads the copies from: the folder as made
/// and as the system resolves it (on macOS `/tmp` is `/private/tmp`).
pub fn materialize_run_art_dirs<'a>(
    paths: &'a WorkspacePaths,
    assets: &'a dyn AssetStore,
    run: &'a RunId,
    art: &'a ArtDirection,
) -> BoxFuture<'a, Result<MadeArt, String>> {
    Box::pin(async move {
        let made = materialize_run_art(paths, assets, run, art).await?;
        let mut dirs = Vec::new();
        if let Some(made) = &made {
            let canonical = tokio::fs::canonicalize(&made.dir).await.ok();
            dirs.extend(std::iter::once(made.dir.clone()).chain(canonical));
        }
        Ok((made, dirs))
    })
}

/// Whether `flow` has at least one planned work node that receives the art direction.
#[must_use]
pub fn run_has_asset_node(
    flow: &FlowGraph,
    planned: &BTreeMap<NodeId, PlannedNode>,
    node_kinds: &BTreeMap<NodeId, OutputKind>,
) -> bool {
    flow.nodes.iter().any(|node| {
        let (NodeKind::Harness { output_globs, .. }, Some(plan)) =
            (&node.kind, planned.get(&node.id))
        else {
            return false;
        };
        let output = node_output_contract(
            &plan.snapshot.output_contract,
            node_kinds.get(&node.id).copied(),
            output_globs,
        )
        .kind();
        let is_worker = plan.snapshot.asset_worker.is_some();
        gets_art_direction(is_worker, output, InvocationKind::Work)
    })
}

/// A run's read-only copies of the art direction's reference pictures; dropping it removes the
/// folder, never through a link.
#[derive(Debug)]
pub struct RunArt {
    root: PathBuf,
    pub dir: PathBuf,
}

impl Drop for RunArt {
    fn drop(&mut self) {
        remove_art_dir_sync(&self.root, &self.dir);
    }
}

/// Materializes `art`'s raster reference pictures as read-only `reference-<1..=6>.<ext>` files
/// inside `runs/<run>/art/`, returning `Ok(None)` without creating any directory when `art` has
/// no raster reference pictures.
///
/// # Errors
/// Refuses an invalid `RunId`, any symbolic link along `.prometheon/runs/<run>/art`, a
/// non-directory at `runs/<run>/art`, or a blob / permission error.
pub async fn materialize_run_art(
    paths: &WorkspacePaths,
    assets: &dyn AssetStore,
    run: &RunId,
    art: &ArtDirection,
) -> Result<Option<RunArt>, String> {
    let dest = paths
        .run_art_dir(run)
        .ok_or_else(|| format!("Invalid run id '{run}'"))?;
    refuse_links(&paths.workspace_root, &dest).await?;
    let files: Vec<(String, Blake3Hash)> = art
        .references
        .iter()
        .take(ART_REFERENCES_MAX as usize)
        .enumerate()
        .filter_map(|(index, reference)| {
            let name = reference_file_name(index, &reference.file.mime)?;
            Some((name, reference.file.hash.clone()))
        })
        .collect();
    if files.is_empty() {
        return Ok(None);
    }
    if let Ok(meta) = tokio::fs::symlink_metadata(&dest).await {
        if !meta.file_type().is_dir() {
            return Err(format!("{} is not a folder", dest.display()));
        }
        remove_run_art(paths, run).await;
    }
    if let Some(parent) = dest.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| e.to_string())?;
        refuse_links(&paths.workspace_root, parent).await?;
    }
    tokio::fs::create_dir(&dest)
        .await
        .map_err(|e| e.to_string())?;
    let guard = RunArt {
        root: paths.workspace_root.clone(),
        dir: dest,
    };
    refuse_links(&guard.root, &guard.dir).await?;
    for (file_name, hash) in &files {
        let target = guard.dir.join(file_name);
        refuse_links(&guard.root, &target).await?;
        assets
            .materialize(hash, &target)
            .await
            .map_err(|e| e.to_string())?;
        refuse_links(&guard.root, &target).await?;
        set_readonly_file(&target).await?;
    }
    set_readonly_dir(&guard.dir).await?;
    Ok(Some(guard))
}

/// Removes what is left of a run's reference pictures folder, never through a link.
pub async fn remove_run_art(paths: &WorkspacePaths, run: &RunId) {
    let Some(dir) = paths.run_art_dir(run) else {
        return;
    };
    if refuse_links(&paths.workspace_root, &dir).await.is_err() {
        return;
    }
    let root = paths.workspace_root.clone();
    let _ = tokio::task::spawn_blocking(move || remove_art_dir_sync(&root, &dir)).await;
}

/// Removes any leftover `runs/<run_id>/art` folders for runs not in `live` when a workspace
/// store opens for writing under its folder lock.
pub(crate) async fn sweep_leftover_run_art(paths: &WorkspacePaths, live: &HashSet<RunId>) {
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
            remove_run_art(paths, &run).await;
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

fn remove_art_dir_sync(root: &Path, dir: &Path) {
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
