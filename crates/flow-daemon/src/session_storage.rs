#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! A session's private files (DOCUMENTS-04): its documents, cards and artifacts under
//! `<workspace>/.prometheon/sessions/<id>/` and its card checkouts under
//! `worktrees/sessions/<id>/`, all from [`WorkspacePaths`]. Nothing of a session is kept in the
//! app's data folder or in the user's repository. Documents of record go into the repository
//! only when the project turns `documents_of_record` on ([`DocumentSync`]), and then only onto
//! the session's own app branch. A path with a symbolic link on its way is never read or
//! written.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Component, Path, PathBuf},
};

use flow_contracts::{
    DeliveryDriver, DocumentSyncDirection, LinkedFolder, OutputContract, OutputKind,
    ProjectDocumentsSettings, RunId, Session, SessionDocumentItem, SessionDocumentKind,
    SessionEvent, SessionFolderBinding, SessionId, TurnOutputRecord, TurnStatus, WorkspacePaths,
    documents_of_record_paths, generate_prefixed_ulid, is_safe_relative_path,
};
use flow_engine::{
    DocumentSyncBlock, DocumentSyncPlan, document_target_path, plan_document_sync,
    resolve_documents_folder,
};

use crate::definitions::atomic_write_bytes;

/// Fails when `path` is not inside `root` or any part of it below `root` is a symbolic link.
///
/// # Errors
/// A message naming the path, for the person.
pub async fn refuse_links(root: &Path, path: &Path) -> Result<(), String> {
    let rel = path
        .strip_prefix(root)
        .map_err(|_| format!("{} is outside {}", path.display(), root.display()))?;
    let mut at = root.to_path_buf();
    for part in rel.components() {
        let Component::Normal(name) = part else {
            return Err(format!("{} leaves {}", path.display(), root.display()));
        };
        at.push(name);
        match tokio::fs::symlink_metadata(&at).await {
            Ok(meta) if meta.file_type().is_symlink() => {
                return Err(format!(
                    "{} is a symbolic link: Prometheon never reads or writes through one",
                    at.display()
                ));
            }
            Ok(_) => {}
            Err(_) => break,
        }
    }
    Ok(())
}

/// `root/rel` when `rel` is a relative path that stays inside `root` and has no link on its way.
async fn checked(root: &Path, rel: &str) -> Result<PathBuf, String> {
    let into_git = rel
        .split(['/', '\\'])
        .any(|s| s.eq_ignore_ascii_case(".git"));
    if !is_safe_relative_path(rel) || into_git {
        return Err(format!("'{rel}' must be a relative path inside the folder"));
    }
    let at = root.join(rel.trim());
    refuse_links(root, &at).await?;
    Ok(at)
}

/// Every file under `dir` by `/`-separated path relative to it; a missing `dir` is empty.
async fn read_tree(root: &Path, dir: &Path) -> Result<BTreeMap<String, Vec<u8>>, String> {
    refuse_links(root, dir).await?;
    let mut files = BTreeMap::new();
    let mut stack = vec![(dir.to_path_buf(), String::new())];
    while let Some((at, prefix)) = stack.pop() {
        let Ok(mut entries) = tokio::fs::read_dir(&at).await else {
            continue;
        };
        while let Some(entry) = entries.next_entry().await.map_err(|e| e.to_string())? {
            let meta = tokio::fs::symlink_metadata(entry.path()).await;
            let meta = meta.map_err(|e| e.to_string())?;
            if meta.file_type().is_symlink() {
                return Err(format!(
                    "{} is a symbolic link: Prometheon never reads or writes through one",
                    entry.path().display()
                ));
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            let rel = if prefix.is_empty() {
                name
            } else {
                format!("{prefix}/{name}")
            };
            if meta.is_dir() {
                stack.push((entry.path(), rel));
            } else if meta.is_file() {
                let bytes = tokio::fs::read(entry.path())
                    .await
                    .map_err(|e| e.to_string())?;
                files.insert(rel, bytes);
            }
        }
    }
    Ok(files)
}

/// One document of the session that can be copied to the project, with its content.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionDocument {
    pub item: SessionDocumentItem,
    pub bytes: Vec<u8>,
}

/// How a copy to the project went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CopyOutcome {
    /// Every file was written (paths relative to the folder).
    Written(Vec<String>),
    /// These files exist and were not confirmed: nothing was written.
    Existing(Vec<String>),
}

/// Where one session keeps its private files.
#[derive(Clone, Debug)]
pub struct SessionStorage {
    workspace_root: PathBuf,
    pub docs: PathBuf,
    pub cards: PathBuf,
    pub artifacts: PathBuf,
    pub staging: PathBuf,
    /// The parent of the session's card checkouts (`WorkspacePaths::card_worktree`).
    pub worktrees: PathBuf,
}

impl SessionStorage {
    /// # Errors
    /// A session id that is not a plain path segment.
    pub fn of(paths: &WorkspacePaths, sid: &SessionId) -> Result<Self, String> {
        let bad = || format!("Invalid session id '{sid}'");
        Ok(Self {
            workspace_root: paths.workspace_root.clone(),
            docs: paths.session_docs_dir(sid).ok_or_else(bad)?,
            cards: paths.session_cards_dir(sid).ok_or_else(bad)?,
            artifacts: paths.session_artifacts_dir(sid).ok_or_else(bad)?,
            staging: paths.session_staging_dir(sid).ok_or_else(bad)?,
            worktrees: paths.session_worktrees_dir(sid).ok_or_else(bad)?,
        })
    }

    /// The session's documents by path relative to `docs/`.
    ///
    /// # Errors
    /// A link inside, or the file system failing.
    pub async fn read_docs(&self) -> Result<BTreeMap<String, Vec<u8>>, String> {
        read_tree(&self.workspace_root, &self.docs).await
    }

    /// Writes (or with `None` removes) one document of the session.
    ///
    /// # Errors
    /// An unsafe path, a link on its way, or the file system failing.
    pub async fn write_doc(&self, rel: &str, content: Option<&[u8]>) -> Result<(), String> {
        refuse_links(&self.workspace_root, &self.docs).await?;
        let at = checked(&self.docs, rel).await?;
        let done = match content {
            Some(bytes) => atomic_write_bytes(&at, bytes).await,
            None => match tokio::fs::remove_file(&at).await {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                other => other,
            },
        };
        done.map_err(|e| format!("{}: {e}", at.display()))
    }

    /// Replaces `dest` with a fresh copy of the documents, for a run to read: what it writes
    /// there is never read back. `false` when the session has no documents.
    ///
    /// # Errors
    /// A link inside, or the file system failing.
    pub async fn snapshot_docs(&self, dest: &Path) -> Result<bool, String> {
        let docs = self.read_docs().await?;
        refuse_links(&self.workspace_root, dest).await?;
        let _ = tokio::fs::remove_dir_all(dest).await;
        if docs.is_empty() {
            return Ok(false);
        }
        for (rel, bytes) in docs {
            let at = checked(dest, &rel).await?;
            atomic_write_bytes(&at, &bytes)
                .await
                .map_err(|e| e.to_string())?;
        }
        Ok(true)
    }

    /// What can be copied to the project: the documents (`Spec`), the cards (each rendered
    /// as `cards/<code>.md`, and the files in `cards/`) and the reports (the text outputs of
    /// done turns, and the files in `artifacts/`), keyed by relative path; a document wins
    /// over a report of the same path.
    ///
    /// # Errors
    /// A link inside, or the file system failing.
    pub async fn documents(
        &self,
        session: &Session,
    ) -> Result<BTreeMap<String, SessionDocument>, String> {
        let mut found = BTreeMap::new();
        let mut add = |rel: String, kind, title: String, bytes: Vec<u8>| {
            let item = SessionDocumentItem {
                relative_path: rel.clone(),
                kind,
                title,
            };
            found.entry(rel).or_insert(SessionDocument { item, bytes });
        };
        let name = |rel: &str| rel.rsplit('/').next().unwrap_or(rel).to_owned();
        for (rel, bytes) in self.read_docs().await? {
            add(rel.clone(), SessionDocumentKind::Spec, name(&rel), bytes);
        }
        for card in &session.cards {
            let title = format!("{}: {}", card.code, card.title);
            let mut body = format!("# {title}\n\n{}\n", card.brief.trim_end());
            if let Some(criteria) = card.acceptance_criteria.as_deref() {
                body.push_str(&format!(
                    "\n## Acceptance criteria\n\n{}\n",
                    criteria.trim_end()
                ));
            }
            let rel = format!("cards/{}.md", slug(&card.code, "card"));
            add(rel, SessionDocumentKind::Card, title, body.into_bytes());
        }
        for (dir, prefix, kind) in [
            (&self.cards, "cards", SessionDocumentKind::Card),
            (&self.artifacts, "artifacts", SessionDocumentKind::Report),
        ] {
            for (rel, bytes) in read_tree(&self.workspace_root, dir).await? {
                add(format!("{prefix}/{rel}"), kind, name(&rel), bytes);
            }
        }
        for turn in session
            .turns
            .iter()
            .filter(|t| t.status == TurnStatus::Done)
        {
            let texts = turn.outputs.iter().enumerate().filter(|(_, o)| {
                matches!(
                    o.kind,
                    OutputKind::Text | OutputKind::Any | OutputKind::Data | OutputKind::Verdict
                )
            });
            for (idx, output) in texts {
                let rel = report_path(output, turn.order_index, idx);
                let (label, summary) = (output.label.trim(), output.summary.trim_end());
                let body = if summary.trim_start().starts_with('#') {
                    format!("{summary}\n")
                } else if summary.trim().is_empty() {
                    format!("# {label}\n")
                } else {
                    format!("# {label}\n\n{summary}\n")
                };
                add(
                    rel,
                    SessionDocumentKind::Report,
                    label.to_owned(),
                    body.into_bytes(),
                );
            }
        }
        Ok(found)
    }

    /// Writes `files` (path relative to `folder`, content) into the user's folder, uncommitted
    /// and all or nothing: every file is staged inside `.prometheon` first, then moved into
    /// place; a failure puts back what was moved. Files that exist are replaced only when
    /// `confirmed` lists exactly them.
    ///
    /// # Errors
    /// An unsafe path, a link on the way, or the file system failing (nothing is left written).
    pub async fn copy_to_folder(
        &self,
        folder: &Path,
        files: &[(String, Vec<u8>)],
        confirmed: &[String],
    ) -> Result<CopyOutcome, String> {
        let mut targets = Vec::with_capacity(files.len());
        let mut existing = Vec::new();
        for (rel, _) in files {
            let at = checked(folder, rel).await?;
            if let Ok(meta) = tokio::fs::symlink_metadata(&at).await {
                if !meta.is_file() {
                    return Err(format!("{rel} exists in the folder and is not a file"));
                }
                existing.push(rel.clone());
            }
            targets.push(at);
        }
        let wanted: BTreeSet<&String> = existing.iter().collect();
        if !existing.is_empty() && wanted != confirmed.iter().collect() {
            return Ok(CopyOutcome::Existing(existing));
        }
        refuse_links(&self.workspace_root, &self.staging).await?;
        let stage = self.staging.join(generate_prefixed_ulid("copy"));
        let placed = move_in(&stage, &targets, files).await;
        let _ = tokio::fs::remove_dir_all(&stage).await;
        placed.map(|()| CopyOutcome::Written(files.iter().map(|(r, _)| r.clone()).collect()))
    }
}

/// Stages every file in `stage`, then renames each into its target (an existing one is kept
/// aside in `stage`); on any failure the targets moved so far are put back as they were.
async fn move_in(
    stage: &Path,
    targets: &[PathBuf],
    files: &[(String, Vec<u8>)],
) -> Result<(), String> {
    let fail = |e: std::io::Error| format!("The copy was not written: {e}");
    tokio::fs::create_dir_all(stage).await.map_err(fail)?;
    for (i, (_, bytes)) in files.iter().enumerate() {
        tokio::fs::write(stage.join(format!("{i}.new")), bytes)
            .await
            .map_err(fail)?;
    }
    let mut done: Vec<(&PathBuf, Option<PathBuf>)> = Vec::new();
    for (i, at) in targets.iter().enumerate() {
        let backup = stage.join(format!("{i}.old"));
        let had = tokio::fs::symlink_metadata(at).await.is_ok();
        let step = async {
            if let Some(parent) = at.parent() {
                tokio::fs::create_dir_all(parent).await?;
            }
            if had {
                tokio::fs::rename(at, &backup).await?;
            }
            let placed = tokio::fs::rename(stage.join(format!("{i}.new")), at).await;
            if placed.is_err() && had {
                let _ = tokio::fs::rename(&backup, at).await;
            }
            placed
        };
        if let Err(err) = step.await {
            for (at, backup) in done.into_iter().rev() {
                let _ = tokio::fs::remove_file(at).await;
                if let Some(backup) = backup {
                    let _ = tokio::fs::rename(backup, at).await;
                }
            }
            return Err(fail(err));
        }
        done.push((at, had.then_some(backup)));
    }
    Ok(())
}

fn slug(raw: &str, fallback: &str) -> String {
    let mut out = String::new();
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    let out = out.trim_matches('-');
    if out.is_empty() {
        fallback.to_owned()
    } else {
        out.to_owned()
    }
}

/// `raw` as a `/`-separated relative path inside the folder, or `None` when it leaves it or
/// goes into `.git` or `.prometheon`.
#[must_use]
pub fn normalize_rel(raw: &str) -> Option<String> {
    let raw = raw.trim();
    let internal = (raw.split(['/', '\\']))
        .any(|s| s.eq_ignore_ascii_case(".git") || s.eq_ignore_ascii_case(".prometheon"));
    (is_safe_relative_path(raw) && !internal).then(|| {
        let parts = raw
            .split(['/', '\\'])
            .filter(|s| !s.is_empty() && *s != ".");
        parts.collect::<Vec<_>>().join("/")
    })
}

/// The path a turn output is listed under: its own path or `.md`/`.txt` label when safe,
/// else a slug of its label.
fn report_path(output: &TurnOutputRecord, turn_order: u32, idx: usize) -> String {
    let safe = normalize_rel;
    let label = output.label.trim();
    if let Some(rel) = output.branch_or_path.as_deref().and_then(safe) {
        return rel;
    }
    if (label.ends_with(".md") || label.ends_with(".txt"))
        && let Some(rel) = safe(label)
    {
        return rel;
    }
    let fallback = format!("turn-{}-{}", turn_order.saturating_add(1), idx + 1);
    format!("{}.md", slug(label, &fallback))
}

/// The run's fresh read-only copy of its session's documents (`WorkspacePaths::run_docs_dir`),
/// or `None` when the session has none; a failure is logged and gives `None`.
pub async fn run_docs_snapshot(
    paths: &WorkspacePaths,
    sid: &SessionId,
    run_id: &RunId,
) -> Option<PathBuf> {
    let dest = paths.run_docs_dir(run_id)?;
    let made = match SessionStorage::of(paths, sid) {
        Ok(storage) => storage.snapshot_docs(&dest).await,
        Err(why) => Err(why),
    };
    match made {
        Ok(true) => Some(dest),
        Ok(false) => None,
        Err(why) => {
            tracing::warn!(session = %sid, %why, "session documents not given to the run");
            None
        }
    }
}

/// What syncing documents of record with the repository needs: the project's document
/// settings, its linked folders and the output contracts of the flow's agents.
#[derive(Clone, Debug)]
pub struct DocumentSync {
    pub settings: ProjectDocumentsSettings,
    pub folders: Vec<LinkedFolder>,
    pub contracts: Vec<OutputContract>,
}

fn synced(
    folder_id: String,
    direction: DocumentSyncDirection,
    written: Vec<String>,
    skipped: Vec<String>,
    commit: Option<String>,
    error: Option<String>,
) -> SessionEvent {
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

    fn declared(&self) -> Vec<String> {
        documents_of_record_paths(&self.contracts)
    }

    /// At the session's start: the declared documents the session does not hold yet, read from
    /// the folder's checkout. `None` when sync is off or nothing was there to copy.
    pub async fn documents_in(&self, storage: &SessionStorage) -> Option<SessionEvent> {
        let folder = self.folder()?;
        let held = match storage.read_docs().await {
            Ok(held) => held,
            Err(why) => {
                let (id, from) = (folder.id.clone(), DocumentSyncDirection::FromRepository);
                return Some(synced(id, from, Vec::new(), Vec::new(), None, Some(why)));
            }
        };
        let (mut written, mut skipped, mut error) = (Vec::new(), Vec::new(), None);
        for doc in self.declared().iter().filter(|d| !held.contains_key(*d)) {
            let target = document_target_path(&self.settings, doc);
            let Ok(at) = checked(&folder.path, &target).await else {
                skipped.push(target);
                continue;
            };
            let Ok(bytes) = tokio::fs::read(&at).await else {
                continue;
            };
            match storage.write_doc(doc, Some(&bytes)).await {
                Ok(()) => written.push(target),
                Err(why) => error = Some(why),
            }
        }
        let quiet = written.is_empty() && skipped.is_empty() && error.is_none();
        let from = DocumentSyncDirection::FromRepository;
        (!quiet).then(|| synced(folder.id.clone(), from, written, skipped, None, error))
    }

    /// After a step wrote documents: commits the changed declared documents onto the
    /// session's app branch of the documents folder (never a user branch). A failure is in the
    /// event's `error`; it never fails the turn. `None` when sync is off or nothing changed.
    pub async fn documents_out(
        &self,
        storage: &SessionStorage,
        driver: &dyn DeliveryDriver,
        sid: &SessionId,
        bindings: &[SessionFolderBinding],
        message: &str,
    ) -> Option<SessionEvent> {
        if !self.settings.sync_documents_to_repo {
            return None;
        }
        let to = DocumentSyncDirection::ToRepository;
        let failed = |id: &str, why: String| {
            synced(id.to_owned(), to, Vec::new(), Vec::new(), None, Some(why))
        };
        let folder_id = self.folder().map(|f| f.id.clone()).unwrap_or_default();
        let declared = self.declared();
        let docs = match storage.read_docs().await {
            Ok(docs) => docs
                .into_iter()
                .filter(|(p, _)| declared.contains(p))
                .collect(),
            Err(why) => return Some(failed(&folder_id, why)),
        };
        let facts = match self.folder() {
            Some(f) => flow_git_cas::probe_documents(&f.path, &self.settings, &docs).await,
            None => Ok(Vec::new()),
        };
        let facts = match facts {
            Ok(facts) => facts,
            Err(err) => return Some(failed(&folder_id, err.to_string())),
        };
        let plan = plan_document_sync(&self.settings, &self.folders, &self.contracts, &facts);
        let (folder_id, writes, skipped) = match plan {
            DocumentSyncPlan::NoOp => return None,
            DocumentSyncPlan::Blocked(DocumentSyncBlock::NoWritableFolder { folder_id }) => {
                let why = "No writable linked folder takes the documents of record".to_owned();
                return Some(failed(&folder_id.unwrap_or_default(), why));
            }
            DocumentSyncPlan::Blocked(DocumentSyncBlock::IgnoredFiles { folder_id, paths }) => {
                let why = format!(
                    "Git ignores {}: the documents were not committed",
                    paths.join(", ")
                );
                return Some(synced(folder_id, to, Vec::new(), paths, None, Some(why)));
            }
            DocumentSyncPlan::Copy {
                folder_id,
                writes,
                skipped,
            } => (folder_id, writes, skipped),
        };
        let skipped: Vec<String> = skipped.into_iter().map(|s| s.target).collect();
        if writes.is_empty() {
            return (!skipped.is_empty())
                .then(|| synced(folder_id, to, Vec::new(), skipped, None, None));
        }
        let (Some(folder), Some(binding)) = (
            self.folder(),
            bindings.iter().find(|b| b.folder_id == folder_id),
        ) else {
            return Some(failed(
                &folder_id,
                "The session has no branch in this folder yet".to_owned(),
            ));
        };
        let (Some(target), Some(known)) = (&binding.target_branch, &binding.session_branch) else {
            return Some(failed(
                &folder_id,
                "The session has no branch in this folder yet".to_owned(),
            ));
        };
        let map: BTreeMap<String, Vec<u8>> = (writes.iter())
            .filter_map(|w| docs.get(&w.document).map(|b| (w.target.clone(), b.clone())))
            .collect();
        let committed = async {
            let branch = driver
                .ensure_session_branch(&folder.path, sid, target, Some(known))
                .await?;
            driver
                .commit_documents_to_session_branch(&folder.path, &branch, &map, message)
                .await
        };
        Some(match committed.await {
            Ok(commit) => synced(
                folder_id,
                to,
                map.into_keys().collect(),
                skipped,
                commit,
                None,
            ),
            Err(err) => synced(
                folder_id,
                to,
                Vec::new(),
                skipped,
                None,
                Some(err.to_string()),
            ),
        })
    }

    /// After a card merged into the session branch of `repo` with `merge_commit`: the
    /// declared documents the merge changed, copied back into the session's documents. `None`
    /// when sync is off, `repo` is not the documents folder, or no document changed.
    pub async fn documents_back(
        &self,
        storage: &SessionStorage,
        repo: &Path,
        merge_commit: &str,
    ) -> Option<(SessionEvent, Vec<(String, Option<Vec<u8>>)>)> {
        let folder = self.folder().filter(|f| f.path == repo)?;
        let from = DocumentSyncDirection::FromRepository;
        let declared = self.declared();
        let found =
            flow_git_cas::extract_changed_documents(repo, merge_commit, &self.settings, &declared);
        let changed = match found.await {
            Ok(changed) if changed.is_empty() => return None,
            Ok(changed) => changed,
            Err(err) => {
                let event = synced(
                    folder.id.clone(),
                    from,
                    Vec::new(),
                    Vec::new(),
                    None,
                    Some(err.to_string()),
                );
                return Some((event, Vec::new()));
            }
        };
        let (mut written, mut error) = (Vec::new(), None);
        for (doc, content) in &changed {
            match storage.write_doc(doc, content.as_deref()).await {
                Ok(()) => written.push(document_target_path(&self.settings, doc)),
                Err(why) => error = Some(why),
            }
        }
        let commit = Some(merge_commit.to_owned());
        let event = synced(folder.id.clone(), from, written, Vec::new(), commit, error);
        Some((event, changed))
    }
}
