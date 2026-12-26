#![forbid(unsafe_code)]

//! A session's private documents in `.prometheon/sessions/<id>/` (DOCUMENTS-04), synced with
//! the repository only when the project turns it on. Never read or written through a link.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Component, Path, PathBuf},
};

use flow_contracts::{
    ContractError, DeliveryDriver, DocumentSyncDirection as Dir, LinkedFolder, OutputContract,
    ProjectDocumentsSettings, RunId, SessionEvent, SessionFolderBinding, SessionId, WorkspacePaths,
    documents_of_record_paths, generate_prefixed_ulid, is_safe_relative_path,
};
use flow_engine::{
    DocumentSyncBlock as Block, DocumentSyncPlan as Plan, document_target_path, plan_document_sync,
    resolve_documents_folder,
};

use crate::definitions::atomic_write_bytes;

/// Fails when `path` is not under `root` or a part of it below `root` is a symbolic link.
pub(crate) async fn refuse_links(root: &Path, path: &Path) -> Result<(), String> {
    let outside = || format!("{} is not inside {}", path.display(), root.display());
    let mut at = root.to_path_buf();
    for part in path.strip_prefix(root).map_err(|_| outside())?.components() {
        let Component::Normal(name) = part else {
            return Err(outside());
        };
        at.push(name);
        match tokio::fs::symlink_metadata(&at).await {
            Ok(meta) if meta.file_type().is_symlink() => {
                return Err(format!("{} is a symbolic link", at.display()));
            }
            Ok(_) => {}
            Err(_) => break,
        }
    }
    Ok(())
}

/// `root/rel` when `rel` stays inside `root`, out of `.git` and `.prometheon`, with no link on
/// its way.
pub(crate) async fn checked(root: &Path, rel: &str) -> Result<PathBuf, String> {
    let reserved =
        |s: &str| s.eq_ignore_ascii_case(".git") || s.eq_ignore_ascii_case(".prometheon");
    if rel.split(['/', '\\']).any(reserved) || !is_safe_relative_path(rel) {
        return Err(format!("'{rel}' must be a relative path inside the folder"));
    }
    let at = root.join(rel.trim());
    refuse_links(root, &at).await.map(|()| at)
}

#[derive(Clone, Debug)]
pub struct SessionStorage {
    root: PathBuf,
    pub docs: PathBuf,
    staging: PathBuf,
}

impl SessionStorage {
    /// Fails for a session id that is not a plain path segment.
    pub fn of(paths: &WorkspacePaths, sid: &SessionId) -> Result<Self, String> {
        let bad = || format!("Invalid session id '{sid}'");
        Ok(Self {
            root: paths.workspace_root.clone(),
            docs: paths.session_docs_dir(sid).ok_or_else(bad)?,
            staging: paths.session_staging_dir(sid).ok_or_else(bad)?,
        })
    }

    /// The session's documents by `/`-separated path relative to `docs/`.
    pub async fn read_docs(&self) -> Result<BTreeMap<String, Vec<u8>>, String> {
        refuse_links(&self.root, &self.docs).await?;
        let io = |e: std::io::Error| e.to_string();
        let (mut files, mut stack) = (BTreeMap::new(), vec![(self.docs.clone(), String::new())]);
        while let Some((dir, prefix)) = stack.pop() {
            let Ok(mut entries) = tokio::fs::read_dir(&dir).await else {
                continue;
            };
            while let Some(entry) = entries.next_entry().await.map_err(io)? {
                let (path, name) = (entry.path(), entry.file_name());
                let meta = tokio::fs::symlink_metadata(&path).await.map_err(io)?;
                let rel = format!("{prefix}{}", name.to_string_lossy());
                if meta.file_type().is_symlink() {
                    return Err(format!("{} is a symbolic link", path.display()));
                } else if meta.is_dir() {
                    stack.push((path, format!("{rel}/")));
                } else if meta.is_file() {
                    files.insert(rel, tokio::fs::read(&path).await.map_err(io)?);
                }
            }
        }
        Ok(files)
    }

    pub async fn write_doc(&self, rel: &str, bytes: &[u8]) -> Result<(), String> {
        refuse_links(&self.root, &self.docs).await?;
        let at = checked(&self.docs, rel).await?;
        let written = atomic_write_bytes(&at, bytes).await;
        written.map_err(|e| format!("{}: {e}", at.display()))
    }

    /// Removes a document; one that is not there is no error.
    pub async fn remove_doc(&self, rel: &str) -> Result<(), String> {
        refuse_links(&self.root, &self.docs).await?;
        let at = checked(&self.docs, rel).await?;
        match tokio::fs::remove_file(&at).await {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
            Ok(()) | Err(_) => Ok(()),
        }
    }

    /// Writes `files` into `folder` uncommitted, all or nothing; `Ok(Err(existing))` writes
    /// nothing, as existing files are replaced only when `confirmed` lists exactly them.
    pub async fn copy_to_folder(
        &self,
        folder: &Path,
        files: &[(String, Vec<u8>)],
        confirmed: &[String],
    ) -> Result<Result<Vec<String>, Vec<String>>, String> {
        let (mut targets, mut existing) = (Vec::new(), Vec::new());
        for (rel, _) in files {
            let at = checked(folder, rel).await?;
            let had = match tokio::fs::symlink_metadata(&at).await {
                Ok(meta) if !meta.is_file() => return Err(format!("{rel} is not a file")),
                Ok(_) => true,
                Err(_) => false,
            };
            if had {
                existing.push(rel.clone());
            }
            targets.push((at, had));
        }
        if existing.iter().collect::<BTreeSet<_>>() != confirmed.iter().collect() {
            return Ok(Err(existing));
        }
        refuse_links(&self.root, &self.staging).await?;
        let stage = self.staging.join(generate_prefixed_ulid("copy"));
        let written = || files.iter().map(|(rel, _)| rel.clone()).collect();
        match move_in(folder, &stage, &targets, files).await {
            Ok(()) => {
                let _ = tokio::fs::remove_dir_all(&stage).await;
                Ok(Ok(written()))
            }
            Err((why, true)) => {
                let _ = tokio::fs::remove_dir_all(&stage).await;
                Err(why)
            }
            Err((why, false)) => Err(format!(
                "{why}; not every replaced file could be put back, they are kept in {}",
                stage.display()
            )),
        }
    }
}

/// Stages the files, then renames each into place (a replaced one kept aside in `stage`). On a
/// failure what was moved is put back and the folders the copy made are removed; the error
/// says whether every original was restored.
async fn move_in(
    folder: &Path,
    stage: &Path,
    targets: &[(PathBuf, bool)],
    files: &[(String, Vec<u8>)],
) -> Result<(), (String, bool)> {
    let fail = |e: std::io::Error| (format!("The copy was not written: {e}"), true);
    tokio::fs::create_dir_all(stage).await.map_err(fail)?;
    for (i, (_, bytes)) in files.iter().enumerate() {
        let staged = tokio::fs::write(stage.join(format!("{i}.new")), bytes).await;
        staged.map_err(fail)?;
    }
    let (mut done, mut made) = (Vec::new(), Vec::new());
    for (i, (at, had)) in targets.iter().enumerate() {
        let (new, aside) = (
            stage.join(format!("{i}.new")),
            stage.join(format!("{i}.old")),
        );
        if let Err((why, mut restored)) = place(folder, at, *had, (&new, &aside), &mut made).await {
            for (at, aside) in done.into_iter().rev() {
                restored &= tokio::fs::remove_file(at).await.is_ok();
                if let Some(aside) = aside {
                    restored &= tokio::fs::rename(&aside, at).await.is_ok();
                }
            }
            for dir in made.iter().rev() {
                let _ = tokio::fs::remove_dir(dir).await;
            }
            return Err((format!("The copy was not written: {why}"), restored));
        }
        done.push((at, had.then_some(aside)));
    }
    Ok(())
}

/// Moves `new` to `at`, an existing `at` first to `aside`. Refused when a link appeared on the
/// way or `at`'s existence is no longer `had`; the error says whether `at` is as it was.
async fn place(
    folder: &Path,
    at: &Path,
    had: bool,
    (new, aside): (&Path, &Path),
    made: &mut Vec<PathBuf>,
) -> Result<(), (String, bool)> {
    let parent = at.parent().unwrap_or(folder);
    let mut missing = Vec::new();
    let mut dir = parent;
    while dir.starts_with(folder)
        && dir != folder
        && tokio::fs::symlink_metadata(dir).await.is_err()
    {
        missing.push(dir.to_path_buf());
        dir = dir.parent().unwrap_or(folder);
    }
    let created = tokio::fs::create_dir_all(parent).await;
    made.extend(missing.into_iter().rev());
    created.map_err(|e| (e.to_string(), true))?;
    refuse_links(folder, at).await.map_err(|why| (why, true))?;
    if tokio::fs::symlink_metadata(at).await.is_ok() != had {
        return Err((
            format!("{} changed while it was copied", at.display()),
            true,
        ));
    }
    if had {
        tokio::fs::rename(at, aside)
            .await
            .map_err(|e| (e.to_string(), true))?;
    }
    let placed = match refuse_links(folder, at).await {
        // A new target is placed with a hard link, which fails instead of replacing a file that
        // appeared since the check; an existing one is already set aside in the stage.
        Ok(()) if !had => match tokio::fs::hard_link(new, at).await {
            Ok(()) => {
                let _ = tokio::fs::remove_file(new).await;
                Ok(())
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                Err(format!("{} changed while it was copied", at.display()))
            }
            Err(e) => Err(e.to_string()),
        },
        Ok(()) => tokio::fs::rename(new, at).await.map_err(|e| e.to_string()),
        Err(why) => Err(why),
    };
    match placed {
        Ok(()) => Ok(()),
        Err(why) => Err((why, !had || tokio::fs::rename(aside, at).await.is_ok())),
    }
}

/// A step run's fresh, read-only copy of its session's documents, removed with the
/// [`RunDocs`] guard once the run ends; `None` when there are none.
pub async fn run_docs_snapshot(
    paths: &WorkspacePaths,
    sid: &SessionId,
    run: &RunId,
) -> Option<RunDocs> {
    let dest = paths.run_docs_dir(run)?;
    let copied = async {
        let storage = SessionStorage::of(paths, sid)?;
        let docs: Vec<_> = storage.read_docs().await?.into_iter().collect();
        refuse_links(&paths.workspace_root, &dest).await?;
        let copy = storage.copy_to_folder(&dest, &docs, &[]).await?;
        Ok::<_, String>(copy.is_ok_and(|written| !written.is_empty()))
    };
    let copied = copied.await;
    let warn =
        |why: &String| tracing::warn!(session = %sid, %why, "no session documents for the run");
    copied
        .inspect_err(warn)
        .unwrap_or(false)
        .then_some(RunDocs {
            root: paths.workspace_root.clone(),
            dir: dest,
        })
}

/// Removes what is left of a run's documents copy (a run a stopped daemon left behind), never
/// through a link.
pub async fn remove_run_docs(paths: &WorkspacePaths, run: &RunId) {
    if let Some(dir) = paths.run_docs_dir(run)
        && refuse_links(&paths.workspace_root, &dir).await.is_ok()
    {
        let _ = tokio::fs::remove_dir_all(dir).await;
    }
}

/// A run's copy of its session's documents; dropping it removes the copy, never through a link.
#[derive(Debug)]
pub struct RunDocs {
    root: PathBuf,
    pub dir: PathBuf,
}

impl Drop for RunDocs {
    fn drop(&mut self) {
        if !link_below(&self.root, &self.dir) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

/// Whether any component of `at` below `root` is a symbolic link (or `at` is not under `root`).
pub(crate) fn link_below(root: &Path, at: &Path) -> bool {
    let Ok(rest) = at.strip_prefix(root) else {
        return true;
    };
    let mut cur = root.to_path_buf();
    rest.components().any(|c| {
        cur.push(c);
        std::fs::symlink_metadata(&cur).is_ok_and(|m| m.file_type().is_symlink())
    })
}

/// The project's document settings, its linked folders and the flow's agents' contracts.
#[derive(Clone, Debug)]
pub struct DocumentSync {
    pub settings: ProjectDocumentsSettings,
    pub folders: Vec<LinkedFolder>,
    pub contracts: Vec<OutputContract>,
    pub data_dir: Option<PathBuf>,
}

/// Written, skipped (paths in the folder) and the commit made.
type Synced = (Vec<String>, Vec<String>, Option<String>);

fn event(folder_id: &str, direction: Dir, result: Result<Synced, String>) -> SessionEvent {
    let ((written, skipped, commit), error) = match result {
        Ok(done) => (done, None),
        Err(why) => ((Vec::new(), Vec::new(), None), Some(why)),
    };
    let folder_id = folder_id.to_owned();
    SessionEvent::DocumentsSynced {
        folder_id,
        direction,
        written,
        skipped,
        commit,
        error,
    }
}

impl DocumentSync {
    fn folder(&self) -> Option<&LinkedFolder> {
        resolve_documents_folder(&self.settings, &self.folders)
    }

    /// At the start: the declared documents the session lacks, from the folder's checkout.
    pub async fn documents_in(&self, storage: &SessionStorage) -> Option<SessionEvent> {
        let folder = self.folder()?;
        let copied = async {
            let held = storage.read_docs().await?;
            let (mut written, mut skipped) = (Vec::new(), Vec::new());
            for doc in documents_of_record_paths(&self.contracts) {
                let target = document_target_path(&self.settings, &doc);
                let Ok(at) = checked(&folder.path, &target).await else {
                    skipped.push(target);
                    continue;
                };
                if let (false, Ok(bytes)) = (held.contains_key(&doc), tokio::fs::read(&at).await) {
                    storage.write_doc(&doc, &bytes).await?;
                    written.push(target);
                }
            }
            Ok((written, skipped, None))
        };
        let result = copied.await;
        let quiet = matches!(&result, Ok((w, s, _)) if w.is_empty() && s.is_empty());
        (!quiet).then(|| event(&folder.id, Dir::FromRepository, result))
    }

    /// Commits changed declared documents onto the session's own branch; `None` if unchanged.
    pub async fn documents_out(
        &self,
        storage: &SessionStorage,
        driver: &flow_git_cas::GitDeliveryDriver,
        (sid, bindings): (&SessionId, &[SessionFolderBinding]),
        message: &str,
    ) -> Option<SessionEvent> {
        if !self.settings.sync_documents_to_repo {
            return None;
        }
        let id = self.folder().map(|f| f.id.clone()).unwrap_or_default();
        let out = async {
            let no_folder = || "No writable linked folder takes the documents".to_owned();
            let folder = self.folder().ok_or_else(no_folder)?;
            let git = |e: ContractError| e.to_string();
            let declared = documents_of_record_paths(&self.contracts);
            let mut docs = storage.read_docs().await?;
            docs.retain(|path, _| declared.contains(path));
            let facts = flow_git_cas::probe_documents(&folder.path, &self.settings, &docs).await;
            let (s, f, c) = (&self.settings, &self.folders, &self.contracts);
            let (writes, skipped) = match plan_document_sync(s, f, c, &facts.map_err(git)?) {
                Plan::NoOp => return Ok(None),
                Plan::Blocked(Block::NoWritableFolder { .. }) => return Err(no_folder()),
                Plan::Blocked(Block::IgnoredFiles { paths, .. }) => return Err(paths.join(", ")),
                Plan::Copy {
                    writes, skipped, ..
                } => (writes, skipped),
            };
            let skipped: Vec<String> = skipped.into_iter().map(|s| s.target).collect();
            if writes.is_empty() {
                return Ok((!skipped.is_empty()).then_some((Vec::new(), skipped, None)));
            }
            let bound = bindings.iter().find(|b| b.folder_id == folder.id);
            let no_branch = || "The session has no branch in that folder yet".to_owned();
            let target = bound
                .and_then(|b| b.target_branch.as_deref())
                .ok_or_else(no_branch)?;
            let known = bound
                .and_then(|b| b.session_branch.as_deref())
                .ok_or_else(no_branch)?;
            let map: BTreeMap<String, Vec<u8>> = (writes.into_iter())
                .filter_map(|w| docs.remove(&w.document).map(|bytes| (w.target, bytes)))
                .collect();
            let hook_env =
                crate::env_policy::workspace_hook_env(self.data_dir.as_deref(), &storage.root)
                    .await?;
            let driver = driver.clone().with_hook_env(hook_env);
            let branch = driver.ensure_session_branch(&folder.path, sid, target, Some(known));
            let branch = branch.await.map_err(git)?;
            let made =
                driver.commit_documents_to_session_branch(&folder.path, &branch, &map, message);
            let commit = made.await.map_err(git)?;
            Ok(Some((map.into_keys().collect(), skipped, commit)))
        };
        let out: Result<Option<Synced>, String> = out.await;
        out.transpose()
            .map(|out| event(&id, Dir::ToRepository, out))
    }

    /// Writes `documents` onto the session's own branch in the documents folder (only if it is
    /// `repo`, when given) exactly as the session holds them, whatever the folder's checkout
    /// holds: a locked document a unit changed on that branch is put back there too, so later
    /// steps and delivery never see the change. `Ok(None)` when nothing was committed, also
    /// when the session has no branch there yet.
    pub async fn put_back_on_session_branch(
        &self,
        storage: &SessionStorage,
        driver: &flow_git_cas::GitDeliveryDriver,
        (sid, bindings): (&SessionId, &[SessionFolderBinding]),
        repo: Option<&Path>,
        documents: &[String],
        message: &str,
    ) -> Result<Option<String>, String> {
        let Some(folder) = self.folder().filter(|f| repo.is_none_or(|r| f.path == r)) else {
            return Ok(None);
        };
        let docs = storage.read_docs().await?;
        let map: BTreeMap<String, Vec<u8>> = (documents.iter())
            .filter_map(|d| {
                Some((
                    document_target_path(&self.settings, d),
                    docs.get(d)?.clone(),
                ))
            })
            .collect();
        if map.is_empty() {
            return Ok(None);
        }
        let bound = bindings.iter().find(|b| b.folder_id == folder.id);
        let branches =
            bound.and_then(|b| b.target_branch.as_deref().zip(b.session_branch.as_deref()));
        let Some((target, known)) = branches else {
            return Ok(None);
        };
        let hook_env =
            crate::env_policy::workspace_hook_env(self.data_dir.as_deref(), &storage.root).await?;
        let driver = driver.clone().with_hook_env(hook_env);
        let git = |e: ContractError| e.to_string();
        let branch = driver.ensure_session_branch(&folder.path, sid, target, Some(known));
        let branch = branch.await.map_err(git)?;
        let made = driver.commit_documents_to_session_branch(&folder.path, &branch, &map, message);
        made.await.map_err(git)
    }

    /// The declared documents a card merge into `repo` changed, copied back into the session.
    pub async fn documents_back(
        &self,
        storage: &SessionStorage,
        repo: &Path,
        merge_commit: &str,
    ) -> Option<(SessionEvent, Vec<(String, Option<Vec<u8>>)>)> {
        let folder = self.folder().filter(|f| f.path == repo)?;
        let (declared, settings) = (documents_of_record_paths(&self.contracts), &self.settings);
        let back = async {
            let found =
                flow_git_cas::extract_changed_documents(repo, merge_commit, settings, &declared);
            let changed = found.await.map_err(|e| e.to_string())?;
            for (doc, bytes) in changed.iter().filter_map(|(d, b)| Some((d, b.as_ref()?))) {
                storage.write_doc(doc, bytes).await?;
            }
            Ok::<_, String>(changed)
        };
        let result = back.await;
        if matches!(&result, Ok(changed) if changed.is_empty()) {
            return None;
        }
        let changed = result.clone().unwrap_or_default();
        let written = changed
            .iter()
            .map(|(doc, _)| document_target_path(settings, doc));
        let synced = result.map(|_| (written.collect(), Vec::new(), Some(merge_commit.to_owned())));
        Some((event(&folder.id, Dir::FromRepository, synced), changed))
    }
}
