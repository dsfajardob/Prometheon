//! The files an asset worker leaves under its output path. After each attempt [`look`] reads
//! what each one is from its first bytes and lets the pure rules of
//! `flow_engine::asset_collection` judge them (the attempt's check). Once that check passed,
//! [`keep`] puts their bytes into the workspace's store of files, reads kind and measures again
//! from the kept bytes and writes one catalog row per file or scene. Every read is bounded and
//! never follows a link; a trial run keeps nothing.

use std::{
    collections::{BTreeMap, BTreeSet},
    io::SeekFrom,
    path::Path,
};

use flow_contracts::{
    ASSET_FILE_LIMIT_MAX_BYTES, ASSET_TEXT_SCAN_MAX_BYTES, AssetFileProblem, AssetHandle,
    AssetKind, AssetMadeBy, AssetMeasures, AssetOutputEvidence, AssetStore, AssetTaken, AssetTry,
    AssetTryId, COLLECTED_FILES_PER_RUN_MAX, ContractError, ContractResult, FoundAssetFile,
    LinkedFolder, NodeId, RunId, SCENE_ENTRY_FILE, SceneFile, SceneManifest,
    session_runtime::{InvocationKind, InvocationPlan},
};
use flow_engine::{
    asset_collection::{
        CollectionScope, SeenEntry, SeenPath, classify_collected_file, judge_asset_files,
        scene_file_mime, set_strays_aside,
    },
    asset_measures::read_measures,
    asset_paths::{folder_file_limit, output_paths_of},
};
use flow_git_cas::GitWorktreeDriver;
use tokio::io::{AsyncReadExt, AsyncSeekExt};

use crate::{
    WorkspaceDb, WorkspaceStore,
    asset_catalog_db::{CollectedFile, CollectedNodeRun},
    secret_scan::detect_secret_pattern,
    session_storage::checked,
    trial_runs::run_git,
};

/// Bytes of a file read to tell what it is.
const LOOK_HEAD_BYTES: u64 = 4 * 1024;
/// Bytes of a kept file read again for its kind and measures: its first and its last.
const KEPT_HEAD_BYTES: u64 = 256 * 1024;
const KEPT_TAIL_BYTES: u64 = 64 * 1024;
/// How many paths one `git check-attr` call is asked about.
const CHECK_ATTR_PATHS_PER_CALL: usize = 256;

/// Where an asset worker's files belong, read once before its first attempt.
#[derive(Clone, Debug)]
pub struct AssetScope {
    pub output_paths: Vec<String>,
    pub hold_to_output_paths: bool,
    pub file_limit_bytes: u64,
    /// The project's linked folder the node works in; None when it is none of them.
    pub folder_id: Option<String>,
    /// The commit its checkout stood at when it started; None outside a checkout of its own.
    pub start_commit: Option<String>,
}

/// What the last look of an invocation accepted, with the lines the agent handed in.
#[derive(Clone, Debug)]
pub struct AssetLook {
    pub scope: AssetScope,
    pub evidence: AssetOutputEvidence,
    pub descriptions: BTreeMap<String, String>,
    /// The plain files it left outside its output path beside what it made there: a warning
    /// each, never a failure (`set_strays_aside`).
    pub strays: Vec<AssetFileProblem>,
}

/// The scope of an asset worker's work invocation, its output path already filled in by the
/// bridge; None for any other invocation.
pub async fn scope_of(store: &WorkspaceStore, plan: &InvocationPlan) -> Option<AssetScope> {
    let worker = (plan.agent_snapshot.asset_worker.as_ref())
        .filter(|_| plan.kind == InvocationKind::Work)?;
    let dir = &plan.invocation.working_dir;
    let folder = folder_of(store, dir).await;
    Some(AssetScope {
        output_paths: output_paths_of(&worker.output_path, &worker.ways),
        hold_to_output_paths: true,
        file_limit_bytes: folder_file_limit(folder.as_ref().and_then(|f| f.asset_rules.as_ref())),
        folder_id: folder.map(|f| f.id),
        start_commit: start_commit(dir).await,
    })
}

/// The project's linked folder a node working in `dir` works in: `dir` itself, else the
/// workspace folder (a run's worktree is none of them); None when it is none of them.
async fn folder_of(store: &WorkspaceStore, dir: &Path) -> Option<LinkedFolder> {
    let folders = store.db().list_linked_folders().await.unwrap_or_default();
    let root = &store.paths().workspace_root;
    let at = |path: &Path| folders.iter().position(|f| f.path == path);
    let found = at(dir).or_else(|| at(root))?;
    folders.into_iter().nth(found)
}

/// Lists the file a try took in the catalog the moment it is handed in, inside a turn of a
/// session: what the session lists (its artifact row), the catalog lists, whatever the end
/// check of the run then says. The end of a run that passed writes no second row for the same
/// bytes. A trial run lists nothing; a failure is only logged, since the try is already ended.
pub(crate) async fn list_handed_in(store: &WorkspaceStore, dir: &Path, made: &AssetTry) {
    let (Some(session_id), Some(turn_id), Some(taken)) =
        (&made.session_id, &made.turn_id, &made.taken)
    else {
        return;
    };
    let db = store.db();
    let index = usize::try_from(taken.taken_index).unwrap_or(usize::MAX);
    let Some(file) = taken.candidates.get(index) else {
        return;
    };
    if is_trial(db, &made.run_id).await {
        return;
    }
    let measures = match store.asset_store().open_read(&file.hash).await {
        Ok(read) => (ends(read, file.size_bytes).await.ok())
            .and_then(|(head, tail)| read_measures(&file.mime, &head, &tail, file.size_bytes)),
        Err(_) => None,
    };
    let filename = (Path::new(&taken.relative_path).file_name()).map_or_else(
        || file.filename.clone(),
        |n| n.to_string_lossy().into_owned(),
    );
    let run = CollectedNodeRun {
        session_id: Some(session_id.clone()),
        turn_id: Some(turn_id.clone()),
        card_id: made.card_id.clone(),
        run_id: made.run_id.clone(),
        node_id: made.node_id.clone(),
        iteration: node_iteration(db, &made.run_id, &made.node_id).await,
        invocation_id: Some(made.invocation_id.clone()),
        agent_id: Some(made.agent_id.clone()),
        folder_id: folder_of(store, dir).await.map(|f| f.id),
    };
    let listed = CollectedFile {
        relative_path: taken.relative_path.clone(),
        file: AssetHandle {
            filename,
            ..file.clone()
        },
        measures,
        scene: None,
        description: taken.description.clone(),
        made_by: AssetMadeBy::Try {
            try_id: made.id.clone(),
        },
        in_lfs: false,
    };
    if let Err(err) = db.keep_collected_assets(&run, vec![listed]).await {
        let path = &taken.relative_path;
        tracing::warn!(try_id = %made.id, %path, error = %err, "handed-in file not listed");
    }
}

/// The latest iteration the store has for a node of a run; 1 when it has none.
async fn node_iteration(db: &WorkspaceDb, run_id: &RunId, node_id: &NodeId) -> u32 {
    let found: Option<i64> = sqlx::query_scalar(
        "SELECT MAX(iteration) FROM node_runs WHERE run_id = ?1 AND node_id = ?2",
    )
    .bind(run_id.as_str())
    .bind(node_id.as_str())
    .fetch_one(db.pool())
    .await
    .ok()
    .flatten();
    found
        .and_then(|n| u32::try_from(n).ok())
        .unwrap_or(1)
        .max(1)
}

/// `HEAD` of `dir` when `dir` is the top of a Git checkout (a run's worktree); None otherwise,
/// so in a folder without Git of its own only what was handed in is looked at.
async fn start_commit(dir: &Path) -> Option<String> {
    let top = run_git(dir, &["rev-parse", "--show-toplevel"]).await.ok()?;
    let top = String::from_utf8_lossy(&top).trim().to_owned();
    let (top, dir_real) = (tokio::fs::canonicalize(top), tokio::fs::canonicalize(dir));
    if top.await.ok()? != dir_real.await.ok()? {
        return None;
    }
    GitWorktreeDriver::head_rev(dir).await.ok()
}

/// Looks at what the worker changed since its start (from Git) and at what it handed in, at
/// most one file more than a run may hand over: each through `checked`, without following a
/// link, its first bytes read once. Files above the limit ask whether Git LFS tracks them as
/// the start commit says, and a text file that holds what looks like a key is refused. Beside
/// at least one accepted file, the plain files left outside the output path are answered apart
/// as strays.
///
/// # Errors
/// When Git cannot say what changed in the checkout.
pub async fn look(
    dir: &Path,
    scope: &AssetScope,
    handed_in: &[String],
) -> ContractResult<(AssetOutputEvidence, Vec<AssetFileProblem>)> {
    let changed = match &scope.start_commit {
        Some(start) => GitWorktreeDriver::changed_files_since(dir, start).await?,
        None => Vec::new(),
    };
    let handed: BTreeSet<&str> = handed_in.iter().map(|p| p.trim()).collect();
    let paths: BTreeSet<&str> = (handed.iter().copied())
        .chain(changed.iter().map(String::as_str))
        .collect();
    let cap = usize::try_from(COLLECTED_FILES_PER_RUN_MAX).unwrap_or(usize::MAX);
    let mut seen = Vec::new();
    for path in paths.into_iter().take(cap.saturating_add(1)) {
        let entry = seen_entry(dir, path).await;
        let handed_in = handed.contains(path);
        let path = path.to_owned();
        seen.push(SeenPath {
            path,
            entry,
            in_lfs: false,
            handed_in,
        });
    }
    let large: Vec<String> = (seen.iter())
        .filter(|s| {
            matches!(s.entry, SeenEntry::File { size_bytes, .. } if size_bytes > scope.file_limit_bytes)
        })
        .map(|s| s.path.clone())
        .collect();
    if let (Some(start), false) = (&scope.start_commit, large.is_empty()) {
        let tracked = lfs_at_start(dir, start, &large).await;
        for one in &mut seen {
            one.in_lfs = tracked.contains(&one.path);
        }
    }
    let judged = CollectionScope {
        output_paths: &scope.output_paths,
        hold_to_output_paths: scope.hold_to_output_paths,
        file_limit_bytes: scope.file_limit_bytes,
        changed_files: &changed,
    };
    let mut evidence = judge_asset_files(&seen, &judged);
    let mut accepted = Vec::new();
    for file in std::mem::take(&mut evidence.files) {
        if holds_a_key(dir, &file).await {
            let path = file.path;
            evidence.problems.push(AssetFileProblem::HoldsAKey { path });
        } else {
            accepted.push(file);
        }
    }
    evidence.files = accepted;
    let strays = set_strays_aside(&mut evidence, &seen);
    Ok((evidence, strays))
}

/// What is at `path`, never through a link; for a plain file its size and first bytes.
async fn seen_entry(dir: &Path, path: &str) -> SeenEntry {
    let at = match checked(dir, path).await {
        Ok(at) => at,
        Err(why) if why.contains("symbolic link") => return SeenEntry::Link,
        Err(_) => return SeenEntry::Other,
    };
    match tokio::fs::symlink_metadata(&at).await {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => SeenEntry::Gone,
        Ok(meta) if meta.file_type().is_symlink() => SeenEntry::Link,
        Ok(meta) if meta.is_dir() => SeenEntry::Folder,
        Ok(meta) if meta.is_file() => match open_plain(&at).await {
            Some((file, opened)) => match read_start(file, LOOK_HEAD_BYTES).await {
                Some(head) => SeenEntry::File {
                    size_bytes: opened.len(),
                    head,
                },
                None => SeenEntry::Other,
            },
            None => SeenEntry::Other,
        },
        Ok(_) | Err(_) => SeenEntry::Other,
    }
}

/// Failure opening or reading a bounded regular file without following symbolic links.
#[derive(Debug)]
pub(crate) enum ReadPlainError {
    /// The path could not be opened as a regular file (missing, symlink, directory, or non-regular).
    NotRegularFile,
    /// The regular file exceeded the configured byte cap.
    TooLarge,
    /// Reading the opened regular file handle failed.
    Io(std::io::Error),
}

/// Opens `at` once without following a link, and keeps it only when that handle is a plain
/// file: what is checked is what is read.
pub(crate) async fn open_plain(at: &Path) -> Option<(tokio::fs::File, std::fs::Metadata)> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let flags = rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::NONBLOCK;
        options.custom_flags(i32::try_from(flags.bits()).ok()?);
    }
    #[cfg(windows)]
    {
        // FILE_FLAG_OPEN_REPARSE_POINT: a link is opened itself, and is no regular file.
        std::os::windows::fs::OpenOptionsExt::custom_flags(&mut options, 0x0020_0000);
    }
    let file = tokio::fs::OpenOptions::from(options).open(at).await.ok()?;
    let meta = file.metadata().await.ok()?;
    meta.is_file().then_some((file, meta))
}

/// Opens `at` once without following a link and reads all bytes from that handle up to
/// `max_bytes`, failing with [`ReadPlainError::TooLarge`] if the file exceeds `max_bytes`.
pub(crate) async fn read_plain_bounded(
    at: &Path,
    max_bytes: u64,
) -> Result<Vec<u8>, ReadPlainError> {
    let (file, meta) = open_plain(at).await.ok_or(ReadPlainError::NotRegularFile)?;
    if meta.len() > max_bytes {
        return Err(ReadPlainError::TooLarge);
    }
    let mut bytes = Vec::new();
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .await
        .map_err(ReadPlainError::Io)?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > max_bytes {
        return Err(ReadPlainError::TooLarge);
    }
    Ok(bytes)
}

async fn read_start(file: tokio::fs::File, max_bytes: u64) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    file.take(max_bytes).read_to_end(&mut bytes).await.ok()?;
    Some(bytes)
}

/// Whether a file of type `mime` and kind `kind`, `size_bytes` long, is read for a key: a text
/// file (an SVG picture is text too) of at most [`ASSET_TEXT_SCAN_MAX_BYTES`]. `save_asset`
/// reads a handed-in file the same way.
pub(crate) fn read_for_a_key(mime: &str, kind: AssetKind, size_bytes: u64) -> bool {
    let svg =
        (mime.split(';').next().unwrap_or_default().trim()).eq_ignore_ascii_case("image/svg+xml");
    let text = svg || matches!(kind, AssetKind::Text | AssetKind::Code | AssetKind::Data);
    text && size_bytes <= ASSET_TEXT_SCAN_MAX_BYTES
}

/// Whether a text file (an SVG picture is text too) of at most [`ASSET_TEXT_SCAN_MAX_BYTES`]
/// holds a key-shaped text.
async fn holds_a_key(dir: &Path, file: &FoundAssetFile) -> bool {
    if !read_for_a_key(&file.mime, file.kind, file.size_bytes) {
        return false;
    }
    let Ok(at) = checked(dir, &file.path).await else {
        return false;
    };
    let Some((handle, _)) = open_plain(&at).await else {
        return false;
    };
    read_start(handle, ASSET_TEXT_SCAN_MAX_BYTES)
        .await
        .is_some_and(|bytes| detect_secret_pattern(&String::from_utf8_lossy(&bytes)).is_some())
}

/// The paths among `paths` that Git LFS tracks as the attribute files of `start` say, never as
/// the checkout says now: an agent cannot mark its own file to pass the limit. Every path goes
/// after `--`; `start` is a commit id read from Git.
async fn lfs_at_start(dir: &Path, start: &str, paths: &[String]) -> BTreeSet<String> {
    let mut tracked = BTreeSet::new();
    if start.is_empty() || !start.bytes().all(|b| b.is_ascii_hexdigit()) {
        return tracked;
    }
    let source = format!("--source={start}");
    for chunk in paths.chunks(CHECK_ATTR_PATHS_PER_CALL) {
        let mut args = vec!["-c", "core.fsmonitor=false", "check-attr"];
        args.extend([source.as_str(), "-z", "filter", "--"]);
        args.extend(chunk.iter().map(String::as_str));
        let out = match run_git(dir, &args).await {
            Ok(out) => out,
            Err(err) => {
                tracing::warn!(error = %err, "Git LFS attributes of the start commit not read");
                continue;
            }
        };
        let text = String::from_utf8_lossy(&out);
        let fields: Vec<&str> = text.split('\0').collect();
        for triple in fields.as_chunks::<3>().0 {
            if let [path, _, "lfs"] = triple {
                tracked.insert((*path).to_owned());
            }
        }
    }
    tracked
}

/// Keeps what the last look accepted, after the attempt's check passed: each file's bytes in
/// the store of files (never through a link, never above its limit), its kind, type and
/// measures read again from the kept bytes, a tool's file matched to its try by path and
/// bytes, a scene as one row with its files. A trial run keeps nothing.
///
/// # Errors
/// When the rows and their event cannot be written.
pub async fn keep(
    store: &WorkspaceStore,
    plan: &InvocationPlan,
    look: &AssetLook,
) -> Result<(), String> {
    let db = store.db();
    if look.evidence.files.is_empty() || is_trial(db, &plan.run_id).await {
        return Ok(());
    }
    let tries = taken_tries(db, &plan.run_id, &plan.node_id).await;
    let mut files = Vec::new();
    let mut scenes: BTreeMap<&str, Vec<(&str, AssetHandle)>> = BTreeMap::new();
    for found in &look.evidence.files {
        let Some((file, measures)) = put(store, plan, look, found).await else {
            continue;
        };
        if let Some(root) = found.scene_root.as_deref() {
            scenes
                .entry(root)
                .or_default()
                .push((found.path.as_str(), file));
            continue;
        }
        let made = (tries.iter().rev()).find(|(_, taken)| {
            let index = usize::try_from(taken.taken_index).unwrap_or(usize::MAX);
            taken.relative_path == found.path
                && (taken.candidates.get(index)).is_some_and(|c| c.hash == file.hash)
        });
        if let Some((try_id, taken)) = made {
            if let Some(src) = taken.source_path.as_deref()
                && let Err(why) = crate::asset_tools::validate_source_path_syntax(src)
            {
                tracing::warn!(%try_id, path = %found.path, %why, "ignoring invalid source_path on asset try");
            }
            if let Some(prev) = taken.preview_file.as_ref()
                && !flow_engine::media_review::is_passive_raster_image_mime(&prev.mime)
            {
                tracing::warn!(%try_id, path = %found.path, mime = %prev.mime, "ignoring non-raster preview_file on asset try");
            }
        }
        let description = (look.descriptions.get(&found.path).cloned())
            .or_else(|| made.and_then(|(_, taken)| taken.description.clone()));
        files.push(CollectedFile {
            relative_path: found.path.clone(),
            file,
            measures,
            scene: None,
            description,
            made_by: made.map_or(AssetMadeBy::NotReported, |(id, _)| AssetMadeBy::Try {
                try_id: id.clone(),
            }),
            in_lfs: found.in_lfs,
        });
    }
    files.extend(
        (scenes.into_iter()).filter_map(|(root, members)| scene_record(root, &members, look)),
    );
    let run = CollectedNodeRun {
        session_id: plan.session_id.clone(),
        turn_id: plan.turn_id.clone(),
        card_id: plan.card_id.clone(),
        run_id: plan.run_id.clone(),
        node_id: plan.node_id.clone(),
        iteration: plan.iteration,
        invocation_id: Some(plan.invocation_id.clone()),
        agent_id: Some(plan.agent_id.clone()),
        folder_id: look.scope.folder_id.clone(),
    };
    let kept = db.keep_collected_assets(&run, files).await;
    kept.map(drop).map_err(|err| err.to_string())
}

/// The file's bytes kept, with its kind, type and measures read again from them; None (and a
/// line in the log) when it changed since the look.
async fn put(
    store: &WorkspaceStore,
    plan: &InvocationPlan,
    look: &AssetLook,
    found: &FoundAssetFile,
) -> Option<(AssetHandle, Option<AssetMeasures>)> {
    let limit = if found.in_lfs {
        (look.scope.file_limit_bytes).max(ASSET_FILE_LIMIT_MAX_BYTES)
    } else {
        look.scope.file_limit_bytes
    };
    let assets = store.asset_store();
    let kept = async {
        let at = checked(&plan.invocation.working_dir, &found.path).await;
        let at = at.map_err(ContractError::InvalidInput)?;
        let (kind, mime, node) = (found.kind, found.mime.as_str(), &plan.node_id);
        let handle = assets
            .put_file_bounded(&at, limit, kind, mime, node)
            .await?;
        let ends = ends(assets.open_read(&handle.hash).await?, handle.size_bytes).await?;
        Ok::<_, ContractError>((handle, ends))
    };
    let (handle, (head, tail)) = match kept.await {
        Ok(kept) => kept,
        Err(err) => {
            tracing::warn!(path = %found.path, error = %err, "collected file not kept");
            return None;
        }
    };
    let facts = match &found.scene_root {
        Some(_) => Ok((found.kind, scene_file_mime(&found.path, &head))),
        None => classify_collected_file(&found.path, &head).map(|f| (f.kind, f.mime)),
    };
    let Ok((kind, mime)) = facts else {
        tracing::warn!(path = %found.path, "collected file changed after its check; not kept");
        return None;
    };
    let measures = read_measures(mime, &head, &tail, handle.size_bytes);
    let mime = mime.to_owned();
    Some((
        AssetHandle {
            kind,
            mime,
            ..handle
        },
        measures,
    ))
}

/// The first [`KEPT_HEAD_BYTES`] of a kept blob and, for a larger one, its last
/// [`KEPT_TAIL_BYTES`].
async fn ends(mut file: tokio::fs::File, size: u64) -> std::io::Result<(Vec<u8>, Vec<u8>)> {
    let (mut head, mut tail) = (Vec::new(), Vec::new());
    (&mut file)
        .take(KEPT_HEAD_BYTES)
        .read_to_end(&mut head)
        .await?;
    if size > KEPT_HEAD_BYTES {
        file.seek(SeekFrom::Start(size.saturating_sub(KEPT_TAIL_BYTES)))
            .await?;
        file.take(KEPT_TAIL_BYTES).read_to_end(&mut tail).await?;
    }
    Ok((head, tail))
}

/// One row for the scene at `root`: its entry page's bytes and the list of its kept files.
fn scene_record(
    root: &str,
    members: &[(&str, AssetHandle)],
    look: &AssetLook,
) -> Option<CollectedFile> {
    let inside = |path: &str| {
        (path.strip_prefix(root))
            .and_then(|rest| rest.strip_prefix('/'))
            .unwrap_or(path)
            .to_owned()
    };
    let entry = members
        .iter()
        .find(|(path, _)| inside(path) == SCENE_ENTRY_FILE)?;
    let mut files: Vec<SceneFile> = (members.iter())
        .map(|(path, file)| SceneFile {
            path: inside(path),
            hash: file.hash.clone(),
            mime: file.mime.clone(),
            size_bytes: file.size_bytes,
        })
        .collect();
    files.sort_by(|a, b| a.path.cmp(&b.path));
    let total_bytes = (files.iter()).fold(0_u64, |sum, f| sum.saturating_add(f.size_bytes));
    let measures = AssetMeasures {
        file_count: u32::try_from(files.len()).ok(),
        total_bytes: Some(total_bytes),
        ..AssetMeasures::default()
    };
    Some(CollectedFile {
        relative_path: root.to_owned(),
        file: AssetHandle {
            kind: AssetKind::Scene,
            ..entry.1.clone()
        },
        measures: Some(measures),
        scene: Some(SceneManifest {
            entry: SCENE_ENTRY_FILE.to_owned(),
            files,
        }),
        description: look.descriptions.get(root).cloned(),
        made_by: AssetMadeBy::NotReported,
        in_lfs: false,
    })
}

/// Whether `run_id` is a trial run (or the store cannot say: then nothing is kept).
async fn is_trial(db: &WorkspaceDb, run_id: &RunId) -> bool {
    let found =
        sqlx::query_scalar::<_, i64>("SELECT EXISTS(SELECT 1 FROM trial_runs WHERE run_id = ?1)")
            .bind(run_id.as_str())
            .fetch_one(db.pool())
            .await;
    !matches!(found, Ok(0))
}

/// The finished tries of this run and node, oldest first: what each took, and where.
async fn taken_tries(
    db: &WorkspaceDb,
    run_id: &RunId,
    node_id: &NodeId,
) -> Vec<(AssetTryId, AssetTaken)> {
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT id, taken_json FROM asset_tries
         WHERE run_id = ?1 AND node_id = ?2 AND taken_json IS NOT NULL ORDER BY rowid",
    )
    .bind(run_id.as_str())
    .bind(node_id.as_str())
    .fetch_all(db.pool())
    .await
    .unwrap_or_default();
    (rows.into_iter())
        .filter_map(|(id, raw)| Some((AssetTryId::new(id), serde_json::from_str(&raw).ok()?)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An SVG picture is read for a key like any text file; a raster picture is not.
    #[tokio::test]
    async fn an_svg_that_holds_a_key_is_refused() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::TempDir::new()?;
        let key = "ghp_123456789012345678901234567890123456";
        let svg = format!("<svg xmlns='http://www.w3.org/2000/svg'><text>{key}</text></svg>");
        std::fs::write(dir.path().join("logo.svg"), &svg)?;
        std::fs::write(dir.path().join("calm.svg"), "<svg/>")?;
        let found = |path: &str, kind, mime: &str| FoundAssetFile {
            path: path.to_owned(),
            size_bytes: 64,
            kind,
            mime: mime.to_owned(),
            scene_root: None,
            in_lfs: false,
        };
        let logo = found("logo.svg", AssetKind::Image, "image/svg+xml");
        assert!(holds_a_key(dir.path(), &logo).await);
        let calm = found("calm.svg", AssetKind::Image, "image/svg+xml");
        assert!(!holds_a_key(dir.path(), &calm).await);
        std::fs::write(dir.path().join("p.png"), &svg)?;
        let png = found("p.png", AssetKind::Image, "image/png");
        assert!(!holds_a_key(dir.path(), &png).await);
        Ok(())
    }

    #[tokio::test]
    async fn open_and_read_plain_bounded_rejects_symlinks_dirs_and_oversized_files()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::TempDir::new()?;
        let plain = dir.path().join("note.txt");
        std::fs::write(&plain, b"hello")?;
        let subdir = dir.path().join("sub");
        std::fs::create_dir(&subdir)?;

        assert!(open_plain(&plain).await.is_some());
        assert!(open_plain(&subdir).await.is_none());
        assert!(open_plain(&dir.path().join("missing.txt")).await.is_none());

        assert_eq!(
            read_plain_bounded(&plain, 5).await.ok(),
            Some(b"hello".to_vec())
        );
        assert!(matches!(
            read_plain_bounded(&plain, 4).await,
            Err(ReadPlainError::TooLarge)
        ));
        assert!(matches!(
            read_plain_bounded(&subdir, 16).await,
            Err(ReadPlainError::NotRegularFile)
        ));
        assert!(matches!(
            read_plain_bounded(&dir.path().join("missing.txt"), 16).await,
            Err(ReadPlainError::NotRegularFile)
        ));

        #[cfg(unix)]
        {
            let link = dir.path().join("link.txt");
            std::os::unix::fs::symlink(&plain, &link)?;
            assert!(open_plain(&link).await.is_none());
            assert!(matches!(
                read_plain_bounded(&link, 16).await,
                Err(ReadPlainError::NotRegularFile)
            ));
        }
        Ok(())
    }
}
