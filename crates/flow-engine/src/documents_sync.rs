//! Pure planner for copying a session's documents of record into a linked folder.
//!
//! The daemon gathers the facts (folders, content hashes, which target paths are dirty,
//! ignored or links) and carries out the plan; this module reads no file, runs no Git and
//! reads no clock. Sync is off unless the project turns it on (CON-002).

use std::path::{Component, Path, PathBuf};

use flow_contracts::{
    FolderAccessMode, LinkedFolder, OutputContract, ProjectDocumentsSettings,
    documents_of_record_paths,
};

/// What the daemon found for one session document and its place in the target folder.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DocumentFileFacts {
    /// The document's path relative to the session's documents folder, as declared.
    pub path: String,
    /// Content hash in the session's documents; `None` while no step has written it.
    pub session_hash: Option<String>,
    /// Content hash at the target in the folder's checkout; `None` when absent.
    pub repo_hash: Option<String>,
    /// The target has uncommitted changes in the user's checkout.
    pub dirty: bool,
    /// Git ignores the target path.
    pub ignored: bool,
    /// The target is a symbolic link: where it points, as read from the link (absolute or
    /// relative to the link's own folder). Never followed by the planner.
    pub symlink_target: Option<PathBuf>,
}

/// One document to copy: from the session's documents into the folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocumentWrite {
    /// Relative to the session's documents folder.
    pub document: String,
    /// Relative to the linked folder.
    pub target: String,
}

/// Why a document was left where it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DocumentSkipReason {
    /// The user has uncommitted changes there; they are never overwritten.
    UncommittedUserChanges,
    /// The target is a link pointing outside the folder.
    LinkOutsideFolder,
}

/// A document not copied, with a warning for the person.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkippedDocument {
    /// Relative to the linked folder.
    pub target: String,
    pub reason: DocumentSkipReason,
}

/// Why the documents cannot go into the folder; delivery waits until it is resolved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DocumentSyncBlock {
    /// The named folder (or, when none is named, every linked folder) is missing or not
    /// writable.
    NoWritableFolder { folder_id: Option<String> },
    /// Git ignores these targets (relative to the folder): a copy would overwrite an ignored
    /// file or never reach a commit.
    IgnoredFiles {
        folder_id: String,
        paths: Vec<String>,
    },
}

/// What to do with the session's documents of record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DocumentSyncPlan {
    /// Sync is off: nothing goes into the repository.
    NoOp,
    Blocked(DocumentSyncBlock),
    Copy {
        folder_id: String,
        writes: Vec<DocumentWrite>,
        skipped: Vec<SkippedDocument>,
    },
}

fn is_writable(folder: &LinkedFolder) -> bool {
    folder.access == FolderAccessMode::ReadWrite && folder.is_writable_on_disk
}

/// The linked folder documents go to: the one the settings name, else the first writable
/// one. `None` when sync is off or that folder is missing or not writable.
#[must_use]
pub fn resolve_documents_folder<'a>(
    settings: &ProjectDocumentsSettings,
    folders: &'a [LinkedFolder],
) -> Option<&'a LinkedFolder> {
    if !settings.sync_documents_to_repo {
        return None;
    }
    match &settings.documents_folder_id {
        Some(id) => folders
            .iter()
            .find(|f| &f.id == id)
            .filter(|f| is_writable(f)),
        None => folders.iter().find(|f| is_writable(f)),
    }
}

/// Where a document lands, relative to the linked folder: inside `documents_path`.
#[must_use]
pub fn document_target_path(settings: &ProjectDocumentsSettings, document: &str) -> String {
    let base = settings.documents_path.trim().trim_matches('/');
    if base.is_empty() || base == "." {
        document.to_owned()
    } else {
        format!("{base}/{document}")
    }
}

/// Lexically resolves `path`; `None` when a `..` climbs above the root.
fn normalize(path: &Path) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::ParentDir => {
                if !out.pop() {
                    return None;
                }
            }
            Component::CurDir => {}
            Component::Prefix(_) | Component::RootDir | Component::Normal(_) => {
                out.push(component);
            }
        }
    }
    Some(out)
}

/// Whether a link at `target` (relative to `folder`) pointing at `link` stays inside it.
fn link_stays_inside(folder: &Path, target: &str, link: &Path) -> bool {
    let Some(root) = normalize(folder) else {
        return false;
    };
    let at = folder.join(target);
    let resolved = if link.is_absolute() {
        link.to_path_buf()
    } else {
        at.parent()
            .map_or_else(|| link.to_path_buf(), |dir| dir.join(link))
    };
    normalize(&resolved).is_some_and(|path| path.starts_with(&root) && path != root)
}

/// Plans copying the documents of record that `contracts` declare (`OutputContract::Text`
/// expected files, nothing else) into the linked folder [`resolve_documents_folder`] picks.
/// `files` are the facts for that folder. Unchanged documents are not copied, a target with
/// uncommitted user changes or a link out of the folder is skipped with a warning, and an
/// ignored target blocks delivery with its path named.
#[must_use]
pub fn plan_document_sync<'a>(
    settings: &ProjectDocumentsSettings,
    folders: &[LinkedFolder],
    contracts: impl IntoIterator<Item = &'a OutputContract>,
    files: &[DocumentFileFacts],
) -> DocumentSyncPlan {
    if !settings.sync_documents_to_repo {
        return DocumentSyncPlan::NoOp;
    }
    let Some(folder) = resolve_documents_folder(settings, folders) else {
        return DocumentSyncPlan::Blocked(DocumentSyncBlock::NoWritableFolder {
            folder_id: settings.documents_folder_id.clone(),
        });
    };
    let mut writes = Vec::new();
    let mut skipped = Vec::new();
    let mut ignored = Vec::new();
    for document in documents_of_record_paths(contracts) {
        let Some(facts) = files.iter().find(|f| f.path == document) else {
            continue;
        };
        let Some(session_hash) = &facts.session_hash else {
            continue;
        };
        let target = document_target_path(settings, &document);
        let link_outside = facts
            .symlink_target
            .as_ref()
            .is_some_and(|link| !link_stays_inside(&folder.path, &target, link));
        if link_outside {
            skipped.push(SkippedDocument {
                target,
                reason: DocumentSkipReason::LinkOutsideFolder,
            });
        } else if facts.repo_hash.as_ref() == Some(session_hash) {
            // Unchanged: nothing to copy.
        } else if facts.ignored {
            ignored.push(target);
        } else if facts.dirty {
            skipped.push(SkippedDocument {
                target,
                reason: DocumentSkipReason::UncommittedUserChanges,
            });
        } else {
            writes.push(DocumentWrite { document, target });
        }
    }
    if !ignored.is_empty() {
        return DocumentSyncPlan::Blocked(DocumentSyncBlock::IgnoredFiles {
            folder_id: folder.id.clone(),
            paths: ignored,
        });
    }
    DocumentSyncPlan::Copy {
        folder_id: folder.id.clone(),
        writes,
        skipped,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(id: &str, access: FolderAccessMode, on_disk: bool) -> LinkedFolder {
        LinkedFolder {
            id: id.to_owned(),
            path: PathBuf::from(format!("/repos/{id}")),
            label: id.to_owned(),
            is_primary_output: false,
            access,
            is_writable_on_disk: on_disk,
            git_branch: None,
            description: String::new(),
            default_target_branch: None,
            check_command: None,
            junit_report_path: None,
            preview_command: None,
            preview_path: None,
            proposed_preview_command: None,
            preview_command_read_at_utc_ms: None,
            preview_first_start_warned_at_utc_ms: None,
            hooks_enabled: None,
            allow_submodule_commits: None,
            ignored_files_to_copy: None,
            is_git_repo: Some(true),
            link_status: None,
            asset_rules: None,
        }
    }

    fn settings(on: bool, folder_id: Option<&str>) -> ProjectDocumentsSettings {
        ProjectDocumentsSettings {
            sync_documents_to_repo: on,
            documents_folder_id: folder_id.map(str::to_owned),
            documents_path: "docs/".to_owned(),
        }
    }

    fn text(files: &[&str]) -> OutputContract {
        OutputContract::Text {
            expected_files: files.iter().map(|f| (*f).to_owned()).collect(),
        }
    }

    fn fact(path: &str, edit: impl FnOnce(&mut DocumentFileFacts)) -> DocumentFileFacts {
        let mut facts = DocumentFileFacts {
            path: path.to_owned(),
            session_hash: Some("new".to_owned()),
            ..DocumentFileFacts::default()
        };
        edit(&mut facts);
        facts
    }

    fn folders() -> Vec<LinkedFolder> {
        vec![
            folder("ro", FolderAccessMode::ReadOnly, true),
            folder("locked", FolderAccessMode::ReadWrite, false),
            folder("rw", FolderAccessMode::ReadWrite, true),
        ]
    }

    #[test]
    fn off_by_default_and_folder_falls_back_to_first_writable() {
        let contracts = [text(&["spec.md"])];
        let files = [fact("spec.md", |_| {})];
        let copy = |id: &str, target: &str| DocumentSyncPlan::Copy {
            folder_id: id.to_owned(),
            writes: vec![DocumentWrite {
                document: "spec.md".to_owned(),
                target: target.to_owned(),
            }],
            skipped: Vec::new(),
        };
        let no_folder = |id: Option<&str>| {
            DocumentSyncPlan::Blocked(DocumentSyncBlock::NoWritableFolder {
                folder_id: id.map(str::to_owned),
            })
        };
        let default_settings = flow_contracts::ProjectSettings::default().documents();
        let cases = [
            (default_settings.ok(), folders(), DocumentSyncPlan::NoOp),
            (
                Some(settings(false, Some("rw"))),
                folders(),
                DocumentSyncPlan::NoOp,
            ),
            (
                Some(settings(true, None)),
                folders(),
                copy("rw", "docs/spec.md"),
            ),
            (
                Some(settings(true, Some("rw"))),
                folders(),
                copy("rw", "docs/spec.md"),
            ),
            (
                Some(settings(true, Some("ro"))),
                folders(),
                no_folder(Some("ro")),
            ),
            (
                Some(settings(true, None)),
                folders()[..2].to_vec(),
                no_folder(None),
            ),
        ];
        for (settings, folders, expected) in cases {
            let Some(settings) = settings else {
                panic!("default document settings resolve");
            };
            assert_eq!(
                plan_document_sync(&settings, &folders, &contracts, &files),
                expected
            );
        }
    }

    #[test]
    fn guards_skip_unchanged_dirty_and_outside_links_and_block_on_ignored() {
        let on = settings(true, None);
        let contracts = [text(&["a.md", "b.md", "c.md", "d.md", "e.md", "f.md"])];
        let files = [
            fact("a.md", |f| f.repo_hash = Some("new".to_owned())),
            fact("b.md", |f| f.dirty = true),
            fact("c.md", |f| {
                f.symlink_target = Some(PathBuf::from("/etc/passwd"));
            }),
            fact("d.md", |f| {
                f.symlink_target = Some(PathBuf::from("../../../x.md"));
            }),
            fact("e.md", |f| {
                f.symlink_target = Some(PathBuf::from("../src/e.md"));
            }),
            fact("f.md", |f| f.session_hash = None),
        ];
        let skip = |target: &str, reason| SkippedDocument {
            target: target.to_owned(),
            reason,
        };
        assert_eq!(
            plan_document_sync(&on, &folders(), &contracts, &files),
            DocumentSyncPlan::Copy {
                folder_id: "rw".to_owned(),
                writes: vec![DocumentWrite {
                    document: "e.md".to_owned(),
                    target: "docs/e.md".to_owned(),
                }],
                skipped: vec![
                    skip("docs/b.md", DocumentSkipReason::UncommittedUserChanges),
                    skip("docs/c.md", DocumentSkipReason::LinkOutsideFolder),
                    skip("docs/d.md", DocumentSkipReason::LinkOutsideFolder),
                ],
            }
        );
        let ignored = [fact("a.md", |f| f.ignored = true), fact("b.md", |_| {})];
        assert_eq!(
            plan_document_sync(&on, &folders(), &contracts, &ignored),
            DocumentSyncPlan::Blocked(DocumentSyncBlock::IgnoredFiles {
                folder_id: "rw".to_owned(),
                paths: vec!["docs/a.md".to_owned()],
            })
        );
    }

    #[test]
    fn only_declared_expected_files_are_documents_of_record() {
        let on = settings(true, Some("rw"));
        let files = [
            fact("input.md", |_| {}),
            fact("plan.md", |_| {}),
            fact("spec.md", |_| {}),
        ];
        let targets = |contracts: &[OutputContract]| match plan_document_sync(
            &on,
            &folders(),
            contracts,
            &files,
        ) {
            DocumentSyncPlan::Copy { writes, .. } => {
                writes.into_iter().map(|w| w.target).collect::<Vec<_>>()
            }
            other @ (DocumentSyncPlan::NoOp | DocumentSyncPlan::Blocked(_)) => {
                panic!("expected a copy, got {other:?}")
            }
        };
        let cases: [(Vec<OutputContract>, Vec<&str>); 3] = [
            (
                vec![text(&["spec.md"]), OutputContract::Any],
                vec!["docs/spec.md"],
            ),
            (
                vec![OutputContract::Code {
                    check_command: None,
                }],
                Vec::new(),
            ),
            (
                vec![text(&["plan.md", "spec.md"])],
                vec!["docs/plan.md", "docs/spec.md"],
            ),
        ];
        for (contracts, expected) in cases {
            assert_eq!(targets(&contracts), expected);
        }
    }
}
