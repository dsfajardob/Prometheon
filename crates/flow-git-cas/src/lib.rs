#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! Content-addressed storage and native Git worktree isolation driver (Phase B2).

pub mod cas;
pub mod leases;
pub mod worktree;

pub use cas::{FsAssetStore, validate_blake3_hash};
pub use leases::{
    WorktreeLease, delete_lease, delete_lease_by_id, get_lease, init_worktree_leases_schema,
    lease_id_for, list_all_leases, list_expired_leases, list_leases_for_run, now_unix_ms,
    upsert_lease,
};
pub use worktree::{
    DEFAULT_LEASE_TTL_MS, GitWorktreeDriver, parse_producer_node_from_ref, sanitize_path_segment,
    validate_hidden_ref,
};
