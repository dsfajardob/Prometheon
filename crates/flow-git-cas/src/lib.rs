#![forbid(unsafe_code)]

//! Content-addressed storage and native Git worktree isolation driver (Phase B2).

pub mod cas;
pub mod delivery;
pub mod diff;
pub mod documents;
pub mod export_bundle;
mod git_cmd;
mod identity;
pub mod leases;
pub mod new_branch;
pub mod repo_inspect;
pub mod worktree;

pub use cas::{FsAssetStore, validate_blake3_hash};
pub use delivery::{
    GitDeliveryDriver, GitOut, commit_on_submit, ensure_card_checkout, git_raw_below,
};
pub use diff::{
    CardDiffFiles, DiffFrom, LARGE_FILE_CHANGED_LINES, LARGE_PATCH_BYTES, LINE_CUT_MARK,
    MAX_PATCH_BYTES, MAX_RAW_FILE_BYTES, MAX_WINDOW_BYTES, MAX_WINDOW_LINES, card_diff, file_lines,
    file_raw,
};
pub use documents::{extract_changed_documents, probe_documents};
pub use export_bundle::{
    BundleOmitReason, ExportBundleOutcome, ExportBundleRequest, create_export_bundle,
    is_session_created_repo, is_session_scoped_ref,
};
pub use identity::IdentityEnv;
pub use leases::{
    WorktreeLease, delete_lease, delete_lease_by_id, get_lease, init_worktree_leases_schema,
    lease_id_for, list_all_leases, list_expired_leases, list_leases_for_run, now_unix_ms,
    upsert_lease,
};
pub use new_branch::{
    NewBranchRefusal, PlannedBranch, create_planned_branch, plan_new_branch, remove_created_branch,
};
pub use repo_inspect::{
    RepoPreflightFacts, confirm_git_init, inspect_repo_facts, lfs_tracked_paths, list_branches,
    preview_git_init, require_git_identity,
};
pub use worktree::{
    CHECKPOINT_SUBJECT, CHECKPOINT_TRAILER, DEFAULT_LEASE_TTL_MS, GitWorktreeDriver,
    SharedRepoLocks, checkpoint_message, checkpoint_ref, parse_producer_node_from_ref,
    validate_hidden_ref,
};
