//! Git delivery contracts (IMPLEMENTATION_PLAN.md §2.3): the types of [`crate::DeliveryDriver`].
//!
//! Agents work in worktrees on branches the app owns. Their work reaches the user's own branch
//! only through a delivery, which records where that branch was so it can be taken back.
//! Everything here is local Git: no remotes, no hosting services.
//!
//! This module holds types only. No logic, no I/O.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{CommitAuthorMode, DeliveryId};

/// The name and address Git is configured to commit with in a repository. Read from the
/// user's Git config when needed; the app does not keep its own copy.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct GitIdentity {
    pub name: String,
    pub email: String,
}

/// The branch that collects a session's work in one repository.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SessionBranch {
    pub name: String,
    pub head_commit: String,
    /// The user's branch it started from and delivers to.
    pub base_branch: String,
}

/// The isolated checkout where one card is implemented.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct CardWorktree {
    pub path: PathBuf,
    pub branch: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum DiffFileStatus {
    Added,
    Modified,
    Deleted,
    Renamed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DiffFileStat {
    pub path: String,
    pub status: DiffFileStatus,
    pub insertions: u32,
    pub deletions: u32,
}

/// What changed between two commits, without the patch text.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DiffSummary {
    pub files: Vec<DiffFileStat>,
    pub insertions: u32,
    pub deletions: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct MergeCardRequest {
    pub repo: PathBuf,
    pub session_branch: String,
    pub card_branch: String,
    pub message: String,
    pub author_mode: CommitAuthorMode,
    /// The agent's display name, used when `author_mode` keeps it on the commit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_name: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum MergeOutcome {
    Merged {
        commit: String,
    },
    /// Nothing was merged; the session branch is unchanged.
    Conflict {
        files: Vec<String>,
    },
    NothingToMerge,
}

/// A delivery puts the session branch's work into the user's branch. It goes through the
/// checkout that has the target branch open, so the user's files follow the branch, and it is
/// refused when that checkout has uncommitted changes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DeliverRequest {
    pub delivery_id: DeliveryId,
    pub repo: PathBuf,
    pub session_branch: String,
    pub target_branch: String,
    /// Message of the merge commit, used when the target branch has moved on since the session
    /// started and a plain fast-forward is not possible.
    pub message: String,
    pub author_mode: CommitAuthorMode,
}

/// How taking a delivery back ended.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum TakeBackOutcome {
    TakenBack,
    /// The target branch has new commits since the delivery; nothing was changed.
    Moved {
        current_head: String,
    },
    /// Nothing was changed, for the stated reason (uncommitted work in the target).
    Refused {
        reason: String,
    },
}

/// A delivery that reached the user's branch, with what is needed to take it back.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DeliveryRecord {
    pub delivery_id: DeliveryId,
    pub repo: PathBuf,
    pub target_branch: String,
    pub previous_head: String,
    pub delivered_head: String,
    #[specta(type = specta_typescript::Number)]
    pub delivered_at_utc_ms: i64,
}
