use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};

use flow_contracts::{
    BoardColumn, CardId, FieldValidationError, FolderAccessMode, FolderLinkStatus,
    FolderPreflightCategory, FolderPreflightCheck, FolderPreflightReport, FolderPreflightStatus,
    LinkedFolder, SessionCard, SessionFolderBinding, is_safe_relative_path,
};

pub const EXCESSIVE_PATH_LEN: usize = 200;
pub const LOW_DISK_WARN_MB: u64 = 2_048;
pub const LOW_DISK_FAIL_MB: u64 = 512;

/// Pure input facts for evaluating folder preflight readiness without filesystem or Git I/O.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FolderPreflightFacts {
    pub folder_id: Option<String>,
    pub path: String,
    pub access: Option<FolderAccessMode>,
    pub code_required: bool,
    pub directory_exists: bool,
    pub is_writable: bool,
    pub is_git_repo: bool,
    pub unborn_head: bool,
    pub detached_head: bool,
    pub active_git_operation: Option<String>,
    pub is_large_repo: bool,
    pub has_submodules: bool,
    pub uses_git_lfs: bool,
    pub is_sparse_checkout: bool,
    pub is_shallow_clone: bool,
    pub has_nested_git_repo: bool,
    pub is_linked_worktree: bool,
    pub is_bare_repo: bool,
    pub hooks_enabled: bool,
    pub has_active_hooks: bool,
    pub requires_commit_signing: bool,
    pub target_branch: Option<String>,
    pub is_protected_target_branch: bool,
    pub has_mixed_line_endings_config: bool,
    pub has_case_insensitive_collisions: bool,
    pub max_path_len: Option<usize>,
    pub is_network_mount: bool,
    pub cloud_sync_provider: Option<String>,
    pub free_disk_mb: Option<u64>,
}

/// Warning emitted when a card selection includes part of a linked card group while omitting
/// non-`Done` sibling cards from the same group.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PartialGroupSelectionWarning {
    pub group_id: String,
    pub selected_card_ids: Vec<CardId>,
    pub selected_card_codes: Vec<String>,
    pub missing_card_ids: Vec<CardId>,
    pub missing_card_codes: Vec<String>,
    pub message: String,
}

fn push(
    checks: &mut Vec<FolderPreflightCheck>,
    id: &str,
    category: FolderPreflightCategory,
    status: FolderPreflightStatus,
    summary: impl Into<String>,
    remediation: Option<&str>,
) {
    checks.push(FolderPreflightCheck {
        id: id.to_owned(),
        category,
        status,
        summary: summary.into(),
        remediation: remediation.map(str::to_owned),
    });
}

fn field_err(
    field: impl Into<String>,
    code: &str,
    message: impl Into<String>,
) -> FieldValidationError {
    FieldValidationError {
        field: field.into(),
        code: code.to_owned(),
        message: message.into(),
    }
}

/// Detects a cloud-synced folder provider from path segments (case-insensitive across POSIX and
/// Windows separators). Shared by preflight evaluation and filesystem repository inspection.
#[must_use]
pub fn detect_cloud_sync_in_path(path: &str) -> Option<&'static str> {
    const PROVIDERS: [(&str, &str); 6] = [
        ("Mobile Documents", "iCloud"),
        ("iCloud Drive", "iCloud"),
        ("iCloud", "iCloud"),
        ("Dropbox", "Dropbox"),
        ("OneDrive", "OneDrive"),
        ("Google Drive", "Google Drive"),
    ];
    path.split(['/', '\\'])
        .find_map(|seg| {
            PROVIDERS
                .iter()
                .find(|(key, _)| seg.eq_ignore_ascii_case(key))
        })
        .map(|(_, provider)| *provider)
}

macro_rules! emit_if {
    ($checks:expr, $cond:expr => $id:literal, $cat:expr, $st:expr, $msg:expr, $rem:expr) => {
        if $cond {
            push($checks, $id, $cat, $st, $msg, $rem);
        }
    };
}

/// Evaluates pure preflight facts across all five folder categories without performing I/O.
#[must_use]
pub fn evaluate_folder_preflight(facts: &FolderPreflightFacts) -> FolderPreflightReport {
    use FolderPreflightCategory as Cat;
    use FolderPreflightStatus as St;

    let exists = facts.directory_exists;
    let git_ready = exists && facts.is_git_repo;
    let long_path = facts.path.chars().count() > EXCESSIVE_PATH_LEN
        || facts.max_path_len.is_some_and(|n| n > EXCESSIVE_PATH_LEN);
    let mut checks = Vec::new();

    emit_if!(&mut checks, facts.is_bare_repo => "bare_repo", Cat::Layout, St::Fail, "This folder is a bare Git repository without a working tree.", Some("Select a checked-out working directory or clone the repo first."));
    emit_if!(&mut checks, facts.has_submodules => "submodules", Cat::Layout, St::Warn, "This repository uses Git submodules that are not auto-committed across worktrees.", Some("Initialize submodules locally or adjust submodule settings."));
    emit_if!(&mut checks, facts.uses_git_lfs => "git_lfs", Cat::Layout, St::Warn, "This repository uses Git LFS for large tracked files.", Some("Verify `git lfs` is installed and objects are pulled."));
    emit_if!(&mut checks, facts.is_sparse_checkout => "sparse_checkout", Cat::Layout, St::Warn, "Sparse checkout is enabled, hiding part of the repository tree.", Some("Disable sparse checkout or confirm visible files suffice."));
    emit_if!(&mut checks, facts.is_shallow_clone => "shallow_clone", Cat::Layout, St::Warn, "This is a shallow clone with truncated Git commit history.", Some("Run `git fetch --unshallow` if full history is needed."));
    emit_if!(&mut checks, facts.has_nested_git_repo => "nested_git_repo", Cat::Layout, St::Warn, "This folder contains another nested Git repository inside it.", Some("Link the nested repository separately so changes stay isolated."));
    emit_if!(&mut checks, facts.is_linked_worktree => "linked_worktree", Cat::Layout, St::Warn, "This folder is already a linked Git worktree.", Some("Link the main repository folder for primary worktree management."));

    emit_if!(&mut checks, !exists => "missing_directory", Cat::State, St::Fail, "This folder does not exist on disk.", Some("Choose an existing folder or recreate the directory first."));
    let ro_non_code = facts.access == Some(FolderAccessMode::ReadOnly) && !facts.code_required;
    emit_if!(&mut checks, exists && !facts.is_writable => "not_writable", Cat::State, if ro_non_code { St::Warn } else { St::Fail }, "This folder is not writable on disk.", Some("Check folder permissions or set access to ReadOnly."));
    let non_git_st = if facts.code_required {
        St::Fail
    } else {
        St::Warn
    };
    let non_git_msg = if facts.code_required {
        "This folder is not a Git repository, which is required for code work."
    } else {
        "This folder is not a Git repository; agents will work in place without worktrees."
    };
    emit_if!(&mut checks, exists && !facts.is_git_repo => "non_git", Cat::State, non_git_st, non_git_msg, Some("Initialize Git to enable isolated branches and rollbacks."));
    if git_ready
        && let Some(op) = facts
            .active_git_operation
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    {
        emit_if!(&mut checks, true => "active_git_operation", Cat::State, St::Fail, format!("A Git {op} is currently in progress in this repository."), Some("Finish or abort the active Git operation before starting agents."));
    }
    emit_if!(&mut checks, git_ready && facts.unborn_head => "unborn_head", Cat::State, St::Warn, "This Git repository has no commits yet (unborn HEAD).", Some("Create an initial commit so branches and worktrees have a base."));
    emit_if!(&mut checks, git_ready && facts.detached_head => "detached_head", Cat::State, St::Warn, "HEAD is detached rather than pointing at a named branch.", Some("Check out a branch so new work has a clear base."));
    emit_if!(&mut checks, git_ready && facts.is_large_repo => "large_repo", Cat::State, St::Warn, "This repository is very large and may slow down worktree creation.", Some("Keep heavy build artifacts ignored and out of copied files."));

    emit_if!(&mut checks, facts.hooks_enabled && facts.has_active_hooks => "active_hooks", Cat::Rules, St::Warn, "Git hooks are active and enabled, which may block automated commits.", Some("Ensure hooks are non-interactive or disable hooks for this folder."));
    emit_if!(&mut checks, facts.requires_commit_signing => "commit_signing", Cat::Rules, St::Warn, "Commit signing is required and may fail without an unlocked key.", Some("Unlock your GPG/SSH signing agent or disable signing for worktrees."));
    if facts.is_protected_target_branch {
        let msg = match facts
            .target_branch
            .as_deref()
            .map(str::trim)
            .filter(|b| !b.is_empty())
        {
            Some(b) => {
                format!("Target branch '{b}' is protected; direct merges may require review.")
            }
            None => "The target branch is protected; direct merges may require review.".to_owned(),
        };
        emit_if!(&mut checks, true => "protected_branch", Cat::Rules, St::Warn, msg, Some("Publish to a session branch and merge via pull request."));
    }
    emit_if!(&mut checks, facts.has_mixed_line_endings_config => "mixed_line_endings", Cat::Rules, St::Warn, "Git line-ending settings may rewrite CRLF and LF endings.", Some("Verify `.gitattributes` or `core.autocrlf` matches team conventions."));

    emit_if!(&mut checks, facts.path.contains(' ') => "path_spaces", Cat::Names, St::Warn, "The folder path contains spaces, which can trip up shell scripts.", Some("Use a path without spaces if build or hook scripts fail."));
    emit_if!(&mut checks, !facts.path.is_ascii() => "path_non_ascii", Cat::Names, St::Warn, "The folder path contains non-ASCII or accented characters.", Some("Use an ASCII folder path if CLI tools report encoding issues."));
    emit_if!(&mut checks, facts.has_case_insensitive_collisions => "case_collisions", Cat::Names, St::Warn, "Paths in this repo differ only by case and may collide on disk.", Some("Rename colliding files so paths are unique regardless of case."));
    emit_if!(&mut checks, long_path => "excessive_path_length", Cat::Names, St::Warn, "Paths are very long and may hit OS path limits in worktrees.", Some("Use a shorter parent path to leave headroom for worktrees."));

    emit_if!(&mut checks, facts.is_network_mount => "network_mount", Cat::Place, St::Warn, "This folder is on a network mount (SMB/NFS), where Git locks are fragile.", Some("Move or clone the repository onto a local disk."));
    let cloud = facts
        .cloud_sync_provider
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| detect_cloud_sync_in_path(&facts.path));
    if let Some(provider) = cloud {
        emit_if!(&mut checks, true => "cloud_sync", Cat::Place, St::Warn, format!("This folder is synced by {provider}, which can lock Git files during runs."), Some("Keep active repositories outside cloud-synced folders when possible."));
    }
    if let Some(free_mb) = facts.free_disk_mb {
        emit_if!(&mut checks, free_mb < LOW_DISK_FAIL_MB => "disk_space_critical", Cat::Place, St::Fail, format!("Critically low free disk space ({free_mb} MB available)."), Some("Free up at least 2 GB of disk space before running agents."));
        emit_if!(&mut checks, (LOW_DISK_FAIL_MB..LOW_DISK_WARN_MB).contains(&free_mb) => "disk_space_low", Cat::Place, St::Warn, format!("Low free disk space ({free_mb} MB available) for worktrees and builds."), Some("Free up disk space so at least 2 GB remains available."));
    }

    for (cat, id, msg) in [
        (
            Cat::Layout,
            "layout_ok",
            "Repository layout looks compatible.",
        ),
        (Cat::State, "state_ok", "Folder state is ready."),
        (
            Cat::Rules,
            "rules_ok",
            "No blocking Git rules or hooks detected.",
        ),
        (Cat::Names, "names_ok", "Folder and file names look safe."),
        (
            Cat::Place,
            "place_ok",
            "Folder location and disk space look good.",
        ),
    ] {
        if !checks.iter().any(|c| c.category == cat) {
            push(&mut checks, id, cat, St::Pass, msg, None);
        }
    }

    let overall_status = if checks.iter().any(|c| c.status == St::Fail) {
        St::Fail
    } else if checks.iter().any(|c| c.status == St::Warn) {
        St::Warn
    } else {
        St::Pass
    };

    FolderPreflightReport {
        folder_id: facts.folder_id.clone(),
        path: facts.path.clone(),
        is_git_repo: facts.is_git_repo,
        overall_status,
        checks,
    }
}

/// Normalizes and validates `ignored_files_to_copy` relative paths, rejecting unsafe traversal,
/// absolute paths, empty entries, and `.git` / `.prometheon` internal paths.
pub fn validate_ignored_files_to_copy(paths: &[String]) -> Result<Vec<String>, Vec<String>> {
    let (mut accepted, mut seen, mut rejected) = (Vec::new(), HashSet::new(), Vec::new());
    for raw in paths {
        let trimmed = raw.trim();
        if !is_safe_relative_path(trimmed) {
            rejected.push(raw.clone());
            continue;
        }
        let segments: Vec<&str> = trimmed
            .split(['/', '\\'])
            .filter(|s| !s.is_empty() && *s != ".")
            .collect();
        let internal = segments
            .iter()
            .any(|s| s.eq_ignore_ascii_case(".git") || s.eq_ignore_ascii_case(".prometheon"));
        if segments.is_empty() || internal {
            rejected.push(raw.clone());
            continue;
        }
        let normalized = segments.join("/");
        if !seen.contains(&normalized) {
            seen.insert(normalized.clone());
            accepted.push(normalized);
        }
    }
    if rejected.is_empty() {
        Ok(accepted)
    } else {
        Err(rejected)
    }
}

fn is_folder_writable(folder: &LinkedFolder) -> bool {
    folder.access == FolderAccessMode::ReadWrite
        && match folder.link_status {
            Some(FolderLinkStatus::Ready | FolderLinkStatus::NonGit) | None => true,
            Some(FolderLinkStatus::NotFound | FolderLinkStatus::NotWritable) => false,
        }
}

/// Validates that every card with `folder_id` (or in a multi-folder session) maps to one writable
/// folder within the session's scoped folders, defaulting cleanly when exactly one writable scoped
/// folder exists. Returns the resolved `CardId -> folder_id` mapping on success.
pub fn validate_card_folder_scope(
    cards: &[SessionCard],
    folder_bindings: &[SessionFolderBinding],
    linked_folders: &[LinkedFolder],
) -> Result<BTreeMap<CardId, String>, Vec<FieldValidationError>> {
    let folder_map: BTreeMap<&str, &LinkedFolder> =
        linked_folders.iter().map(|f| (f.id.as_str(), f)).collect();
    let scoped_ids: BTreeSet<&str> = folder_bindings
        .iter()
        .map(|b| b.folder_id.as_str())
        .collect();
    let writable: Vec<&str> = scoped_ids
        .iter()
        .copied()
        .filter(|id| folder_map.get(id).is_some_and(|f| is_folder_writable(f)))
        .collect();

    let (mut resolved, mut errors) = (BTreeMap::new(), Vec::new());
    for card in cards {
        let field = format!("cards.{}.folder_id", card.code);
        match card.folder_id.as_deref() {
            Some(fid) if !scoped_ids.contains(fid) => errors.push(field_err(
                field,
                "folder_out_of_scope",
                format!(
                    "Card '{}' targets folder '{fid}', outside session scope",
                    card.code
                ),
            )),
            Some(fid) => match folder_map.get(fid) {
                Some(f) if is_folder_writable(f) => {
                    resolved.insert(card.id.clone(), fid.to_owned());
                }
                Some(f) => errors.push(field_err(
                    field,
                    "folder_not_writable",
                    format!(
                        "Card '{}' targets folder '{}', which is read-only or unavailable",
                        card.code, f.label
                    ),
                )),
                None => errors.push(field_err(
                    field,
                    "folder_not_found",
                    format!("Card '{}' targets missing folder '{fid}'", card.code),
                )),
            },
            None if scoped_ids.is_empty() => {}
            None => match writable.as_slice() {
                [single] => {
                    resolved.insert(card.id.clone(), (*single).to_owned());
                }
                [] => errors.push(field_err(
                    field,
                    "no_writable_scoped_folder",
                    format!(
                        "Card '{}' has no writable folder in session scope",
                        card.code
                    ),
                )),
                _ => errors.push(field_err(
                    field,
                    "ambiguous_card_folder",
                    format!(
                        "Card '{}' must specify folder_id in a multi-folder session",
                        card.code
                    ),
                )),
            },
        }
    }
    if errors.is_empty() {
        Ok(resolved)
    } else {
        Err(errors)
    }
}

fn group_cards_by_id(cards: &[SessionCard]) -> BTreeMap<&str, Vec<&SessionCard>> {
    let mut by_group: BTreeMap<&str, Vec<&SessionCard>> = BTreeMap::new();
    for card in cards {
        if let Some(gid) = card
            .group_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            by_group.entry(gid).or_default().push(card);
        }
    }
    by_group
}

/// Validates that each `group_id` has a single intra-group root card and contains no intra-group
/// `depends_on_codes` dependency cycles.
pub fn validate_linked_card_groups(cards: &[SessionCard]) -> Result<(), Vec<FieldValidationError>> {
    let mut errors = Vec::new();
    for (gid, group_cards) in group_cards_by_id(cards) {
        let mut code_to_indices: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
        for (idx, card) in group_cards.iter().enumerate() {
            code_to_indices
                .entry(card.code.as_str())
                .or_default()
                .push(idx);
        }
        let mut indegree = vec![0usize; group_cards.len()];
        let mut dependents = vec![Vec::<usize>::new(); group_cards.len()];
        let mut root_codes = Vec::new();

        for (idx, card) in group_cards.iter().enumerate() {
            let mut has_intra_dep = false;
            let mut seen_deps = BTreeSet::new();
            for dep_code in &card.depends_on_codes {
                if let Some(dep_indices) = code_to_indices.get(dep_code.as_str()) {
                    has_intra_dep = true;
                    for &dep_idx in dep_indices {
                        if seen_deps.insert(dep_idx)
                            && let (Some(deg), Some(list)) =
                                (indegree.get_mut(idx), dependents.get_mut(dep_idx))
                        {
                            *deg += 1;
                            list.push(idx);
                        }
                    }
                }
            }
            if !has_intra_dep {
                root_codes.push(card.code.as_str());
            }
        }

        if root_codes.len() > 1 {
            errors.push(field_err(
                format!("card_groups.{gid}"),
                "multiple_group_roots",
                format!(
                    "Group '{gid}' has {} root cards without intra-group dependencies ({})",
                    root_codes.len(),
                    root_codes.join(", ")
                ),
            ));
        }

        let mut queue: VecDeque<usize> = indegree
            .iter()
            .enumerate()
            .filter_map(|(i, d)| (*d == 0).then_some(i))
            .collect();
        let mut visited = 0usize;
        while let Some(node) = queue.pop_front() {
            visited += 1;
            if let Some(nexts) = dependents.get(node) {
                for &next in nexts {
                    if let Some(deg) = indegree.get_mut(next) {
                        *deg -= 1;
                        if *deg == 0 {
                            queue.push_back(next);
                        }
                    }
                }
            }
        }
        if visited < group_cards.len() {
            errors.push(field_err(
                format!("card_groups.{gid}"),
                "group_dependency_cycle",
                format!("Group '{gid}' contains a circular intra-group dependency"),
            ));
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

/// Returns deterministic warnings whenever `selected_card_ids` covers only part of a `group_id`
/// while omitting non-`Done` sibling cards in the same group.
#[must_use]
pub fn find_partial_group_selections(
    all_cards: &[SessionCard],
    selected_card_ids: &BTreeSet<CardId>,
) -> Vec<PartialGroupSelectionWarning> {
    let mut warnings = Vec::new();
    for (gid, mut group_cards) in group_cards_by_id(all_cards) {
        group_cards.sort_by(|a, b| a.code.cmp(&b.code).then_with(|| a.id.cmp(&b.id)));
        let (mut sel_ids, mut sel_codes, mut miss_ids, mut miss_codes) =
            (Vec::new(), Vec::new(), Vec::new(), Vec::new());

        for card in group_cards {
            if selected_card_ids.contains(&card.id) {
                sel_ids.push(card.id.clone());
                sel_codes.push(card.code.clone());
            } else if !matches!(card.column, BoardColumn::Done) {
                miss_ids.push(card.id.clone());
                miss_codes.push(card.code.clone());
            }
        }

        if !sel_ids.is_empty() && !miss_ids.is_empty() {
            let message = format!(
                "Group '{gid}' is partially selected (selected: {}; missing non-Done siblings: {}).",
                sel_codes.join(", "),
                miss_codes.join(", ")
            );
            warnings.push(PartialGroupSelectionWarning {
                group_id: gid.to_owned(),
                selected_card_ids: sel_ids,
                selected_card_codes: sel_codes,
                missing_card_ids: miss_ids,
                missing_card_codes: miss_codes,
                message,
            });
        }
    }
    warnings
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use flow_contracts::CardSize;

    use super::*;

    fn healthy_facts() -> FolderPreflightFacts {
        FolderPreflightFacts {
            folder_id: Some("fld_01HEALTHY".to_owned()),
            path: "/workspace/prometheon".to_owned(),
            access: Some(FolderAccessMode::ReadWrite),
            code_required: true,
            directory_exists: true,
            is_writable: true,
            is_git_repo: true,
            free_disk_mb: Some(10_240),
            ..Default::default()
        }
    }

    fn make_folder(
        id: &str,
        access: FolderAccessMode,
        link_status: Option<FolderLinkStatus>,
    ) -> LinkedFolder {
        LinkedFolder {
            id: id.to_owned(),
            path: PathBuf::from(format!("/workspace/{id}")),
            label: id.to_owned(),
            is_primary_output: false,
            access,
            is_writable_on_disk: access == FolderAccessMode::ReadWrite,
            git_branch: Some("main".to_owned()),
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
            link_status,
            asset_rules: None,
        }
    }

    fn make_card(
        code: &str,
        column: BoardColumn,
        folder_id: Option<&str>,
        group_id: Option<&str>,
        depends_on: &[&str],
    ) -> SessionCard {
        SessionCard {
            owner_tag: None,
            column_entered_at_utc_ms: None,
            keep_unfinished_branch: None,
            taken_back_delivery_id: None,
            later: None,
            preselected: None,
            auto_approved: None,
            qa_passed: None,
            qa_not_passed_flag: None,
            id: CardId::from(format!("crd_{code}")),
            session_id: flow_contracts::SessionId::from("ses_01TEST"),
            code: code.to_owned(),
            title: format!("Card {code}"),
            brief: "Test card".to_owned(),
            acceptance_criteria: None,
            column,
            group_name: None,
            folder_id: folder_id.map(str::to_owned),
            group_id: group_id.map(str::to_owned),
            tags: Vec::new(),
            depends_on_codes: depends_on.iter().map(|s| (*s).to_owned()).collect(),
            assigned_agent_name: None,
            author_name: "Tester".to_owned(),
            round: 1,
            iteration: 1,
            max_iterations: 3,
            size: CardSize::M,
            branch_name: None,
            commits_count: 0,
            branch_gone: None,
            passed_qa_first_try: false,
            sent_back_count: 0,
            total_tokens: 0,
            updated_at_utc_ms: 1_700_000_000_000,
            stopped_by: None,
            conflict_retry_used: None,
            folder_commits: None,
            kind: None,
            related_card_ids: None,
            chosen_for_round: None,
            chat_draft: None,
            pending_chat_return: None,
            retest: None,
            asks_read_hash: None,
            asks_changed: None,
        }
    }

    #[test]
    fn preflight_healthy_repo_passes_all_five_categories() {
        let report = evaluate_folder_preflight(&healthy_facts());
        assert_eq!(report.overall_status, FolderPreflightStatus::Pass);
        assert_eq!(report.checks.len(), 5);
        assert!(
            report
                .checks
                .iter()
                .all(|c| c.status == FolderPreflightStatus::Pass)
        );
    }

    #[test]
    fn preflight_covers_every_category_warnings_and_failures() {
        let mut facts = healthy_facts();
        facts.has_submodules = true;
        facts.uses_git_lfs = true;
        facts.is_sparse_checkout = true;
        facts.is_shallow_clone = true;
        facts.has_nested_git_repo = true;
        facts.is_linked_worktree = true;
        facts.is_bare_repo = true;
        facts.unborn_head = true;
        facts.detached_head = true;
        facts.active_git_operation = Some("rebase".to_owned());
        facts.is_large_repo = true;
        facts.hooks_enabled = true;
        facts.has_active_hooks = true;
        facts.requires_commit_signing = true;
        facts.target_branch = Some("main".to_owned());
        facts.is_protected_target_branch = true;
        facts.has_mixed_line_endings_config = true;
        facts.path = "/Users/dev/Dropbox/Café Project/very_long_segment_12345".to_owned();
        facts.has_case_insensitive_collisions = true;
        facts.max_path_len = Some(240);
        facts.is_network_mount = true;
        facts.free_disk_mb = Some(256);

        let report = evaluate_folder_preflight(&facts);
        assert_eq!(report.overall_status, FolderPreflightStatus::Fail);

        let ids: BTreeSet<&str> = report.checks.iter().map(|c| c.id.as_str()).collect();
        for expected in [
            "bare_repo",
            "submodules",
            "git_lfs",
            "sparse_checkout",
            "shallow_clone",
            "nested_git_repo",
            "linked_worktree",
            "active_git_operation",
            "unborn_head",
            "detached_head",
            "large_repo",
            "active_hooks",
            "commit_signing",
            "protected_branch",
            "mixed_line_endings",
            "path_spaces",
            "path_non_ascii",
            "case_collisions",
            "excessive_path_length",
            "network_mount",
            "cloud_sync",
            "disk_space_critical",
        ] {
            assert!(ids.contains(expected), "missing check {expected}");
        }
    }

    #[test]
    fn preflight_state_handles_missing_non_writable_and_non_git_modes() {
        let mut missing = healthy_facts();
        missing.directory_exists = false;
        let missing_report = evaluate_folder_preflight(&missing);
        assert_eq!(missing_report.overall_status, FolderPreflightStatus::Fail);
        assert!(
            missing_report
                .checks
                .iter()
                .any(|c| c.id == "missing_directory" && c.status == FolderPreflightStatus::Fail)
        );

        let mut non_git_docs = healthy_facts();
        non_git_docs.code_required = false;
        non_git_docs.is_git_repo = false;
        non_git_docs.access = Some(FolderAccessMode::ReadOnly);
        non_git_docs.is_writable = false;
        assert_eq!(
            evaluate_folder_preflight(&non_git_docs).overall_status,
            FolderPreflightStatus::Warn
        );

        let mut non_git_code = healthy_facts();
        non_git_code.code_required = true;
        non_git_code.is_git_repo = false;
        assert_eq!(
            evaluate_folder_preflight(&non_git_code).overall_status,
            FolderPreflightStatus::Fail
        );

        let mut low_disk_warn = healthy_facts();
        low_disk_warn.free_disk_mb = Some(1_024);
        assert_eq!(
            evaluate_folder_preflight(&low_disk_warn).overall_status,
            FolderPreflightStatus::Warn
        );
    }

    #[test]
    fn validate_ignored_files_normalizes_dedups_and_rejects_unsafe_paths() {
        let ok = validate_ignored_files_to_copy(&[
            "  ./.env.local ".to_owned(),
            ".env.local".to_owned(),
            "config\\dev.json".to_owned(),
            ".gitignore".to_owned(),
        ]);
        assert_eq!(
            ok,
            Ok(vec![
                ".env.local".to_owned(),
                "config/dev.json".to_owned(),
                ".gitignore".to_owned()
            ])
        );

        let err = validate_ignored_files_to_copy(&[
            String::new(),
            "../secret.env".to_owned(),
            "/etc/passwd".to_owned(),
            ".git/config".to_owned(),
            "nested/.prometheon/store.db".to_owned(),
            "safe.env".to_owned(),
        ]);
        assert_eq!(
            err,
            Err(vec![
                String::new(),
                "../secret.env".to_owned(),
                "/etc/passwd".to_owned(),
                ".git/config".to_owned(),
                "nested/.prometheon/store.db".to_owned(),
            ])
        );
    }

    #[test]
    fn card_folder_scope_defaults_single_writable_and_rejects_invalid_scopes() {
        let rw1 = make_folder(
            "fld_rw1",
            FolderAccessMode::ReadWrite,
            Some(FolderLinkStatus::Ready),
        );
        let rw2 = make_folder(
            "fld_rw2",
            FolderAccessMode::ReadWrite,
            Some(FolderLinkStatus::Ready),
        );
        let ro = make_folder(
            "fld_ro",
            FolderAccessMode::ReadOnly,
            Some(FolderLinkStatus::Ready),
        );
        let missing = make_folder(
            "fld_missing",
            FolderAccessMode::ReadWrite,
            Some(FolderLinkStatus::NotFound),
        );
        let folders = vec![rw1, rw2, ro, missing];

        let single_bindings = vec![
            SessionFolderBinding {
                folder_id: "fld_rw1".to_owned(),
                target_branch: None,
                session_branch: None,
            },
            SessionFolderBinding {
                folder_id: "fld_ro".to_owned(),
                target_branch: None,
                session_branch: None,
            },
        ];
        let c1 = make_card("C-1", BoardColumn::Backlog, None, None, &[]);
        assert_eq!(
            validate_card_folder_scope(std::slice::from_ref(&c1), &single_bindings, &folders),
            Ok(BTreeMap::from([(c1.id.clone(), "fld_rw1".to_owned())]))
        );
        assert_eq!(
            validate_card_folder_scope(std::slice::from_ref(&c1), &[], &folders),
            Ok(BTreeMap::new())
        );
        let out_of_scope = make_card("C-9", BoardColumn::Backlog, Some("fld_rw1"), None, &[]);
        assert!(validate_card_folder_scope(&[out_of_scope], &[], &folders).is_err());

        let multi_bindings = vec![
            SessionFolderBinding {
                folder_id: "fld_rw1".to_owned(),
                target_branch: None,
                session_branch: None,
            },
            SessionFolderBinding {
                folder_id: "fld_rw2".to_owned(),
                target_branch: None,
                session_branch: None,
            },
        ];
        let bad_cards = vec![
            make_card("C-1", BoardColumn::Backlog, None, None, &[]),
            make_card("C-2", BoardColumn::Backlog, Some("fld_ro"), None, &[]),
            make_card("C-3", BoardColumn::Backlog, Some("fld_missing"), None, &[]),
        ];
        let Err(errs) = validate_card_folder_scope(&bad_cards, &multi_bindings, &folders) else {
            panic!("expected validation errors");
        };
        assert_eq!(errs.len(), 3);
    }

    #[test]
    fn linked_card_groups_reject_multiple_roots_and_cycles() {
        let valid = vec![
            make_card("C-1", BoardColumn::Backlog, None, Some("grp_a"), &["EXT-1"]),
            make_card("C-2", BoardColumn::Backlog, None, Some("grp_a"), &["C-1"]),
            make_card("C-3", BoardColumn::Backlog, None, Some("grp_a"), &["C-1"]),
        ];
        assert_eq!(validate_linked_card_groups(&valid), Ok(()));

        let multi_root = vec![
            make_card("C-1", BoardColumn::Backlog, None, Some("grp_b"), &[]),
            make_card("C-2", BoardColumn::Backlog, None, Some("grp_b"), &[]),
        ];
        let Err(errs) = validate_linked_card_groups(&multi_root) else {
            panic!("expected multi-root rejection");
        };
        assert_eq!(
            errs.first().map(|e| e.code.as_str()),
            Some("multiple_group_roots")
        );

        let cyclic = vec![
            make_card("C-1", BoardColumn::Backlog, None, Some("grp_c"), &["C-2"]),
            make_card("C-2", BoardColumn::Backlog, None, Some("grp_c"), &["C-1"]),
        ];
        let Err(cycle_errs) = validate_linked_card_groups(&cyclic) else {
            panic!("expected cycle rejection");
        };
        assert_eq!(
            cycle_errs.first().map(|e| e.code.as_str()),
            Some("group_dependency_cycle")
        );

        let self_cycle = vec![make_card(
            "C-1",
            BoardColumn::Backlog,
            None,
            Some("grp_d"),
            &["C-1"],
        )];
        assert!(validate_linked_card_groups(&self_cycle).is_err());
    }

    #[test]
    fn partial_group_selections_warn_only_for_missing_non_done_siblings() {
        let c1 = make_card("C-1", BoardColumn::Backlog, None, Some("grp_1"), &[]);
        let c2 = make_card(
            "C-2",
            BoardColumn::InProgress,
            None,
            Some("grp_1"),
            &["C-1"],
        );
        let c3 = make_card("C-3", BoardColumn::Done, None, Some("grp_1"), &["C-1"]);
        let all = vec![c1.clone(), c2.clone(), c3];

        let partial = find_partial_group_selections(&all, &BTreeSet::from([c1.id.clone()]));
        assert_eq!(partial.len(), 1);
        assert_eq!(
            partial.first().map(|w| w.missing_card_codes.clone()),
            Some(vec!["C-2".to_owned()])
        );

        let complete = find_partial_group_selections(&all, &BTreeSet::from([c1.id, c2.id]));
        assert!(complete.is_empty());

        let none_selected = find_partial_group_selections(&all, &BTreeSet::new());
        assert!(none_selected.is_empty());
    }

    #[test]
    fn detect_cloud_sync_in_path_covers_google_drive_dropbox_onedrive_and_icloud() {
        for (path, expected) in [
            (
                "/Users/alice/Google Drive/My Drive/repo",
                Some("Google Drive"),
            ),
            (r"C:\Users\alice\google drive\repo", Some("Google Drive")),
            ("/Users/alice/Dropbox/repo", Some("Dropbox")),
            (r"C:\Users\alice\OneDrive\repo", Some("OneDrive")),
            (
                "/Users/alice/Library/Mobile Documents/com~apple~CloudDocs/repo",
                Some("iCloud"),
            ),
            ("/Users/alice/iCloud Drive/repo", Some("iCloud")),
            ("/Users/alice/iCloud/repo", Some("iCloud")),
            ("/Users/alice/projects/repo", None),
        ] {
            assert_eq!(detect_cloud_sync_in_path(path), expected, "{path}");
        }

        let report = evaluate_folder_preflight(&FolderPreflightFacts {
            path: "/Users/alice/Google Drive/repo".to_owned(),
            directory_exists: true,
            is_writable: true,
            is_git_repo: true,
            ..Default::default()
        });
        assert!(
            report
                .checks
                .iter()
                .any(|c| c.id == "cloud_sync" && c.summary.contains("Google Drive")),
            "{:?}",
            report.checks
        );
    }
}
