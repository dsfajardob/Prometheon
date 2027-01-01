//! Git delivery contracts: the types of [`crate::DeliveryDriver`].
//!
//! Agents work in worktrees on branches the app owns (`prometheon/*`). Their work reaches the
//! user's own branch only through a delivery, which records where that branch was so it can be
//! taken back. Everything here is local Git: no remotes, no hosting services.
//!
//! Storage boundary: every record here that is kept (deliveries, session folder targets,
//! taken-back marks) lives in the workspace store (`<workspace>/.prometheon/store.db`), and
//! every branch and worktree in the workspace's own Git repository. Nothing goes to the app's
//! data folder, and the app never keeps a copy of code.
//!
//! This module holds types and branch-name rules only. No I/O.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{
    Blake3Hash, CardId, ChangeSetId, CommitAuthorMode, ContractError, ContractResult, DeliveryId,
    DeliveryOutcome, OutputContract, ProjectSettings, SessionId, SpecDiffLine, TurnId,
    is_safe_relative_path,
};

/// Every branch the app creates starts with this. Tidy-up never deletes any other branch.
pub const APP_BRANCH_PREFIX: &str = "prometheon/";

/// What follows [`APP_BRANCH_PREFIX`] in a session branch, before the session's short hash.
const SESSION_BRANCH_KIND: &str = "session-";

/// What follows [`APP_BRANCH_PREFIX`] in a card branch, before the session's short hash.
const CARD_BRANCH_KIND: &str = "card-";

/// Eight lowercase hex digits naming a session in its branches: FNV-1a (32 bit) of the session
/// id. Session ids start with their creation time, so their first characters would collide.
#[must_use]
pub fn session_short_hash(session_id: &SessionId) -> String {
    let hash = session_id
        .as_str()
        .bytes()
        .fold(0x811c_9dc5_u32, |acc, byte| {
            (acc ^ u32::from(byte)).wrapping_mul(0x0100_0193)
        });
    format!("{hash:08x}")
}

/// `prometheon/session-<8hex>`: the one branch per Git repository that collects a session's
/// work. Made from the folder's target branch at launch; every step or card run starts from it.
#[must_use]
pub fn session_branch_name(session_id: &SessionId) -> String {
    format!(
        "{APP_BRANCH_PREFIX}{SESSION_BRANCH_KIND}{}",
        session_short_hash(session_id)
    )
}

/// What every [`card_branch_name`] of the session whose branch is `session_branch` (a
/// [`session_branch_name`]) starts with: `prometheon/card-<8hex>-`. `None` for any other name.
#[must_use]
pub fn card_branch_prefix_of_session_branch(session_branch: &str) -> Option<String> {
    let hash = session_branch
        .trim()
        .strip_prefix(APP_BRANCH_PREFIX)?
        .strip_prefix(SESSION_BRANCH_KIND)?;
    (hash.len() == 8 && hash.chars().all(|ch| ch.is_ascii_hexdigit()))
        .then(|| format!("{APP_BRANCH_PREFIX}{CARD_BRANCH_KIND}{hash}-"))
}

/// What follows [`APP_BRANCH_PREFIX`] in a meeting branch, before the session's short hash.
const MEETING_BRANCH_KIND: &str = "target-";

/// `prometheon/target-<8hex>` for the session branch `prometheon/session-<8hex>`: the target as
/// the session last met it, for a fix card to merge after a squash delivery. It holds the
/// target's files, with the target's head and the session tip the last squash recorded as its
/// parents, so Git merges it from where the session's work last reached the target (merging the
/// target itself would start from before the first delivery). `None` for any other name.
#[must_use]
pub fn meeting_branch_name(session_branch: &str) -> Option<String> {
    let hash = session_branch
        .trim()
        .strip_prefix(APP_BRANCH_PREFIX)?
        .strip_prefix(SESSION_BRANCH_KIND)?;
    (hash.len() == 8 && hash.chars().all(|ch| ch.is_ascii_hexdigit()))
        .then(|| format!("{APP_BRANCH_PREFIX}{MEETING_BRANCH_KIND}{hash}"))
}

/// `prometheon/card-<8hex>-<code>`: the branch of one card. Not nested under the session
/// branch, because Git cannot hold a ref that is both a file and a folder. Characters of the
/// code other than ASCII letters, digits, `-` and `_` become `-`; `None` when nothing of the
/// code is left.
#[must_use]
pub fn card_branch_name(session_id: &SessionId, card_code: &str) -> Option<String> {
    let code: String = card_code
        .trim()
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                ch
            } else {
                '-'
            }
        })
        .collect();
    let code = code.trim_matches('-');
    (!code.is_empty()).then(|| {
        format!(
            "{APP_BRANCH_PREFIX}{CARD_BRANCH_KIND}{}-{code}",
            session_short_hash(session_id)
        )
    })
}

/// The name and address Git commits with in a repository. Read from the user's Git config
/// when needed and never persisted: not in the workspace store, records or events. The app
/// never writes Git config and keeps no identity of its own (D-069); the commits themselves
/// record author and committer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct GitIdentity {
    pub name: String,
    pub email: String,
}

/// Where Git found the identity it commits with, in Git's own order of precedence (first
/// wins). A config file pulled in by `include` or `includeIf` counts as the scope of the file
/// that includes it, as `git config --show-scope` reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum GitIdentitySource {
    /// `GIT_AUTHOR_*` / `GIT_COMMITTER_*` in the daemon's environment.
    Environment,
    Worktree,
    /// The repository's own `.git/config`.
    Local,
    Global,
    System,
}

/// The identity a repository (or the user's global config) commits with, and where it came
/// from. Never stored: read again with `git config --show-origin --show-scope` when needed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct GitIdentityReading {
    pub identity: GitIdentity,
    pub source: GitIdentitySource,
    /// The config file it was read from, as `--show-origin` names it; `None` for the
    /// environment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
}

/// Why a flow that returns code cannot start: a writable Git folder has no identity to commit
/// with. The app offers the commands to copy and never runs them. Holds no name or address.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct MissingGitIdentity {
    /// The linked folder (`LinkedFolder::id`).
    pub folder_id: String,
    pub path: PathBuf,
    /// `git -C <folder> config user.name '<your name>'` and the same for `user.email`, quoted
    /// for the daemon's platform (`flow_engine::identity_commands`); placeholders, never values.
    pub commands: Vec<String>,
}

/// One linked Git folder in `GET /api/git/identity`: who Git commits as there and where that
/// came from. Read when asked for, never stored.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct FolderIdentity {
    /// The linked folder (`LinkedFolder::id`).
    pub folder_id: String,
    pub path: PathBuf,
    /// `None`: Git has no identity there (`read`), or it was never read (not `read`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reading: Option<GitIdentityReading>,
    pub differs_from_global: bool,
    /// Not read in the last minute, or never: `POST /api/git/identity/read` reads it again.
    pub stale: bool,
    /// Read at least once, however long ago: a `None` reading then means Git has no identity
    /// there, not that nobody looked.
    #[serde(default)]
    pub read: bool,
}

/// `GET /api/git/identity` and `POST /api/git/identity/read`: the global identity and, for a
/// project, each of its linked Git folders.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct IdentityOverview {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub global: Option<GitIdentityReading>,
    /// As [`FolderIdentity::stale`], for the global reading.
    pub stale: bool,
    /// As [`FolderIdentity::read`], for the global reading.
    #[serde(default)]
    pub read: bool,
    pub folders: Vec<FolderIdentity>,
    /// The commands to copy that set the global identity, quoted for the daemon's platform
    /// (placeholders, never values; the app never runs them).
    #[serde(default)]
    pub commands: Vec<String>,
}

/// A file a change added that matches one of the project's `clean_code_patterns`. Only files
/// new at the end of the change count; files the repository already had pass.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct CleanCodeViolation {
    /// Relative to the repository root, with `/` separators.
    pub path: String,
    /// The pattern it matched (case-insensitive).
    pub pattern: String,
}

/// The clean-code check of one change. The daemon runs it before a card merge; the agent's
/// one retry is told the exact paths to remove.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct CleanCodeCheck {
    pub violations: Vec<CleanCodeViolation>,
}

impl CleanCodeCheck {
    #[must_use]
    pub fn passed(&self) -> bool {
        self.violations.is_empty()
    }
}

/// The branch that collects a session's work in one repository, named by
/// [`session_branch_name`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SessionBranch {
    pub name: String,
    pub head_commit: String,
    /// The user's branch it started from and delivers to.
    pub base_branch: String,
}

/// The isolated checkout where one card is implemented, on the branch [`card_branch_name`]
/// names, at `WorkspacePaths::card_worktree`.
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

/// A card's change as the review screen reads it: the totals and one entry per file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct CardDiffResponse {
    pub base_sha: String,
    pub head_sha: String,
    /// `base_sha` is the commit the card's last review saw, not the commit the card started from.
    pub since_last_review: bool,
    /// The card's worktree is gone (merged or tidied up), so this was read from the diff saved
    /// as an artifact rather than from Git.
    pub from_saved_artifact: bool,
    pub summary: DiffSummary,
    pub files: Vec<CardDiffFile>,
}

/// One file of a [`CardDiffResponse`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct CardDiffFile {
    pub path: String,
    /// The path before a rename.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_path: Option<String>,
    pub status: DiffFileStatus,
    pub insertions: u32,
    pub deletions: u32,
    pub is_binary: bool,
    pub is_image: bool,
    /// A lock file, a generated file or a patch too large to show: its hunks are left out until
    /// the user asks for them.
    pub is_large_or_generated: bool,
    /// BLAKE3 of the file's patch text (of a binary file, of its old and new blob ids); a viewed
    /// mark holds only while the patch is the same.
    pub patch_hash: Blake3Hash,
    /// The user marked this path viewed when its patch had this same `patch_hash`.
    pub viewed: bool,
    /// Absent for a binary file and for a file whose hunks are left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hunks: Option<Vec<DiffHunk>>,
}

/// One hunk of a file's patch, as in its `@@ -old_start,old_lines +new_start,new_lines @@` header.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DiffHunk {
    pub old_start: u32,
    pub old_lines: u32,
    pub new_start: u32,
    pub new_lines: u32,
    pub header: String,
    pub lines: Vec<SpecDiffLine>,
}

/// The unchanged lines of a file around a hunk, read when the user asks to see more lines.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DiffLinesResponse {
    pub path: String,
    /// The 1-based line number of the first entry of `lines`, counted in the file at the head
    /// commit; every entry carries its own `new_line`.
    pub start_line: u32,
    pub lines: Vec<SpecDiffLine>,
    /// Whether the window reached the file's last line; the next window starts after the last
    /// entry of `lines`. A window is cut by lines and by bytes, so a short one need not be the end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<bool>,
}

/// Marks files of a card's diff as viewed or not viewed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct UpdateViewedFilesRequest {
    pub files: Vec<ViewedFile>,
}

/// One file of an [`UpdateViewedFilesRequest`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ViewedFile {
    pub path: String,
    /// The patch the user saw, so a mark does not survive a changed patch.
    pub patch_hash: Blake3Hash,
    pub viewed: bool,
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
    /// The session head the caller checked this merge against: the merge is refused, and
    /// nothing moves, when the session branch is anywhere else now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_session_head: Option<String>,
    /// The card head the card's re-test tested: the merge is refused, and nothing moves, when
    /// the card's branch is anywhere else now (it is re-tested again first).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_card_head: Option<String>,
}

/// Brings the session branch's head into a card's own branch before the card lands, so its
/// tests run on the combined code ([`crate::DeliveryDriver::bring_session_in`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct BringSessionInRequest {
    pub repo: PathBuf,
    pub session_branch: String,
    pub card_branch: String,
    /// How the card merges into the session branch: a squashed card merges from the head its
    /// last squash took, so that squash's lines do not conflict here either.
    pub author_mode: CommitAuthorMode,
    /// The merge commit's message, as given.
    pub message: String,
    /// The heads the caller decided on: refused, nothing moved, when either branch is
    /// anywhere else now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_session_head: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_card_head: Option<String>,
}

/// What bringing the session branch into a card's branch gave.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum BringInOutcome {
    /// The card's branch holds the session head already.
    UpToDate,
    /// The merge changes no file of the card's branch (the session branch gained only the
    /// card's own earlier squash): no commit.
    Unchanged,
    /// The merge commit, with the card head first and the session head second as parents;
    /// the card's branch (and its checkout) is there now.
    Brought { commit: String },
    /// Nothing moved: these files conflict.
    Conflict { files: Vec<String> },
    /// Nothing moved: changes in the card's checkout are in the way (uncommitted changes to a
    /// file the merge changes, or an untracked or ignored file where it adds one).
    InTheWay { files: Vec<String> },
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

/// A delivery puts the session branch's work into the user's branch; it is the only thing that
/// writes a user branch. The driver computes the result without any checkout
/// (`git merge-tree --write-tree`, then `git commit-tree` as the repository's identity, with
/// the target as first parent), then writes the target branch in one of two ways:
///
/// - When a worktree of the repository (`git worktree list`) has the target branch open, only
///   `git merge --ff-only` in that checkout advances it, so the user's files follow the branch.
///   Changes in the way refuse it: uncommitted changes (staged, unstaged, or untracked and not
///   ignored) to a file the update changes, or an ignored file at a path the update adds. The
///   refusal is `Refused` naming those files.
/// - When no worktree has the target open, a compare-and-swap
///   `git update-ref refs/heads/<target> <new> <old>` moves it.
///
/// A conflict, changes in the way or a target that moved meanwhile changes nothing.
///
/// The target gets the session's work as one commit (decision 3, squash on delivery): its tree
/// is the session branch's tip (merged in memory with what the target gained, when it moved),
/// its only parent the target's head, its message `message` followed by the trailers
/// `Prometheon-Session: <session_id>` (when given) and `Prometheon-Session-Head: <session tip>`.
/// The session branch keeps its whole history; none of its commits (the engine's checkpoints
/// among them) becomes part of the target's. A later delivery of the same session merges from
/// the tip its last squash recorded, so only what the session gained since then comes in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DeliverRequest {
    pub delivery_id: DeliveryId,
    pub repo: PathBuf,
    pub session_branch: String,
    pub target_branch: String,
    /// The delivery commit's message (subject and body), before its trailers.
    pub message: String,
    pub author_mode: CommitAuthorMode,
    /// The session delivered, named in the commit's `Prometheon-Session` trailer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<SessionId>,
}

/// What asking the person's own GitHub CLI (`gh`) for a pull request of a delivery gave
/// (decision 9). Probed and asked once per click, never on a read, never stored; no token is
/// read or kept.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum PullRequestOutcome {
    /// `gh` opened the pull request at this address.
    Opened { url: String },
    /// `gh` is not installed or not signed in: the action is not offered, for `reason`.
    Unavailable { reason: String },
    /// `gh` refused; `reason` is its own words.
    Failed { reason: String },
}

/// Opens one of the session's folders, or one file inside it, in the person's editor.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct OpenInEditorRequest {
    /// The session's folder; its first Git folder the session writes to when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder_id: Option<String>,
    /// A file inside that folder, as a relative path; the folder itself when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// A card of the session: `path` is read in that card's own checkout while it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_id: Option<CardId>,
}

/// What "Open in editor" did.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct OpenInEditorResponse {
    pub outcome: crate::OpenOutcome,
    /// The editor it opened with (`code`, `zed`…), or `None` for the computer's default app.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub editor: Option<String>,
    /// What was started, or, with opening turned off (`FLOW_DISABLE_OS_OPEN`), what would have
    /// been: the program, then the path.
    pub command: Vec<String>,
}

/// How taking a delivery back ended. Only `TakenBack` changed anything.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum TakeBackOutcome {
    /// One new commit on the target branch reverts the delivery; history is not rewritten.
    TakenBack { revert_commit: String },
    /// Nothing was changed, for the stated reason (changes in the way in the checkout that has
    /// the target open, as defined on [`DeliverRequest`]; the target branch is gone).
    Refused {
        reason: String,
        /// The files in the way, when that is the reason.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        files: Vec<String>,
    },
    /// Later commits on the target change the same lines; nothing was changed.
    Conflict { files: Vec<String> },
    /// The delivery was taken back before, by this commit.
    AlreadyTakenBack { revert_commit: String },
    /// `revert_commit` reverted the delivery on the target branch, but the session branch
    /// moved meanwhile and did not get the revert, for `reason`. The target is not rolled back.
    SessionBranchNotReverted {
        revert_commit: String,
        reason: String,
    },
}

/// What taking one delivery back asks of the driver.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct TakeBackRequest {
    pub record: DeliveryRecord,
    /// The session branch of that folder: it gets the same revert, so cards put back on the
    /// Backlog start from code without the delivery.
    pub session_branch: String,
    /// Message of the revert commit.
    pub message: String,
}

/// Which taken-back cards go back from Done to the Backlog: every one when `card_ids` is
/// `None`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct RequeueTakenBackRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_ids: Option<Vec<CardId>>,
}

/// What taking a delivery back would do, worked out without changing anything.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct TakeBackPreview {
    pub delivery_id: DeliveryId,
    /// The delivered commits the revert undoes, newest first.
    pub commits: Vec<String>,
    pub files: Vec<DiffFileStat>,
    /// The cards whose work goes away; they stay in Done, marked taken back.
    pub cards: Vec<CardId>,
    /// Why taking it back now would change nothing; `None` when it can be taken back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked: Option<TakeBackBlocked>,
}

/// Why a delivery cannot be taken back now; the same cases as the refusals of
/// [`TakeBackOutcome`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum TakeBackBlocked {
    Refused {
        reason: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        files: Vec<String>,
    },
    Conflict {
        files: Vec<String>,
    },
    AlreadyTakenBack {
        revert_commit: String,
    },
}

/// When a delivery was taken back, and by which commit. Kept with its delivery in the
/// workspace store.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct TakenBackMark {
    pub revert_commit: String,
    #[specta(type = specta_typescript::Number)]
    pub taken_back_at_utc_ms: i64,
}

/// A delivery that reached the user's branch, with what is needed to take it back. One row per
/// delivery and folder in the workspace store (migration `epc009_git_delivery.sql`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DeliveryRecord {
    pub delivery_id: DeliveryId,
    pub repo: PathBuf,
    pub target_branch: String,
    pub previous_head: String,
    pub delivered_head: String,
    #[specta(type = specta_typescript::Number)]
    pub delivered_at_utc_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<SessionId>,
    /// The linked folder delivered to (`LinkedFolder::id`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder_id: Option<String>,
    /// The Done cards whose work this delivery brought.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cards: Option<Vec<CardId>>,
    /// The change sets of steps without a card whose work this delivery brought.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub change_sets: Option<Vec<ChangeSetId>>,
    /// Where the identity the delivery was committed as came from, read fresh just before
    /// it. Never the name or address: the commit records those.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity_source: Option<GitIdentitySource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub taken_back: Option<TakenBackMark>,
}

/// How delivering one of the session's folders went. A folder that could not be delivered at
/// all (read-only, not a Git repository, no session branch or target yet) is `Refused` with the
/// reason and has no delivery id.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct FolderDeliveryResult {
    /// The linked folder (`LinkedFolder::id`).
    pub folder_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery_id: Option<DeliveryId>,
    pub outcome: DeliveryOutcome,
}

/// The answer to delivering a session now: one result per folder of the session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DeliverResponse {
    pub results: Vec<FolderDeliveryResult>,
}

/// Why `Done` work of a folder has not reached its target branch (the session engine's
/// delivery wait, on the wire).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "wait", rename_all = "snake_case")]
pub enum DeliveryWaitInfo {
    /// The latest delivery conflicted on these files: bring the target in to fix them.
    Conflict { files: Vec<String> },
    /// The latest delivery changed nothing, for this reason.
    Refused { reason: String, files: Vec<String> },
    /// Due now: the timing calls for it and nothing blocks it.
    Due,
    /// Waits for a clean Integration pass of the round.
    RoundIntegration,
    /// Waits for the session's last turn.
    FinalTurn,
    /// Waits for the user to deliver.
    You,
    /// Waits while a step with a change in this folder and round waits for the user's review.
    Review { turn_id: TurnId },
}

/// What the session's delivery status bar shows for one folder.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct FolderDeliveryStatus {
    /// The linked folder (`LinkedFolder::id`).
    pub folder_id: String,
    pub delivered: Vec<CardId>,
    pub undelivered: Vec<CardId>,
    /// The change sets of steps without a card that have not reached the target branch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub undelivered_change_sets: Option<Vec<ChangeSetId>>,
    /// The change sets of steps without a card that a delivery not taken back brought into the
    /// target branch; absent when there is none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivered_change_sets: Option<Vec<ChangeSetId>>,
    /// Why the undelivered cards wait; absent when every card is delivered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting: Option<DeliveryWaitInfo>,
    /// Some delivered work has not been through a clean Integration pass yet.
    pub unverified_by_integration: bool,
    /// The folder's latest delivery that was not taken back; absent before the first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_delivery: Option<FolderLastDelivery>,
    /// The commit each delivered card landed in: the head its delivery not taken back left on
    /// the target. Absent before the first delivery.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_heads: Option<Vec<DeliveredCardHead>>,
    /// The test command the folder's README names ([`crate::SessionFolderOffer`]), offered as
    /// its check command while it has none: shown with a button, never run before it is taken.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check_offer: Option<String>,
}

/// A delivered card and the commit its delivery left on the target branch.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DeliveredCardHead {
    pub card_id: CardId,
    pub delivered_head: String,
}

/// Where a folder's latest delivery that was not taken back went: its target branch and the
/// commit it left there (the squash commit it made).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct FolderLastDelivery {
    pub target_branch: String,
    pub delivered_head: String,
    #[specta(type = specta_typescript::Number)]
    pub delivered_at_utc_ms: i64,
}

/// Which way a session's documents of record were copied.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum DocumentSyncDirection {
    /// From the session's documents (`WorkspacePaths::documents`) into the repository.
    ToRepository,
    /// Changes a card merged into the repository, back into the session's documents.
    FromRepository,
}

/// What a session document is, for picking what to copy to the project.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum SessionDocumentKind {
    /// A document of record a step declared (`OutputContract::Text` expected files).
    Spec,
    Card,
    Report,
}

/// One document of a session that can be copied into a linked folder.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SessionDocumentItem {
    /// Relative to the session's documents folder; what `CopySessionDocsRequest` names.
    pub relative_path: String,
    pub kind: SessionDocumentKind,
    pub title: String,
}

/// Where documents of record go inside a linked folder when the project names no folder.
pub const DEFAULT_DOCUMENTS_PATH: &str = "docs/";

/// A project's document settings with their defaults applied ([`ProjectSettings::documents`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ProjectDocumentsSettings {
    /// Copy the declared documents of record into the repository and back. Off unless the
    /// project turns it on, so a session leaves nothing in the repository but the work itself
    /// (CON-002).
    pub sync_documents_to_repo: bool,
    /// The linked folder (`LinkedFolder::id`) they go to; the first writable one when missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub documents_folder_id: Option<String>,
    /// Relative to that folder; [`DEFAULT_DOCUMENTS_PATH`] when the project names none.
    pub documents_path: String,
}

impl ProjectSettings {
    /// The project's document settings, defaults applied (`documents_of_record`,
    /// `documents_folder` and `documents_folder_id` on the wire).
    ///
    /// # Errors
    /// [`ContractError::InvalidInput`] when `documents_folder` is absolute, holds a `..`
    /// segment or otherwise leaves the folder.
    pub fn documents(&self) -> ContractResult<ProjectDocumentsSettings> {
        let documents_path = match &self.documents_folder {
            Some(path) if !is_safe_relative_path(path) => {
                return Err(ContractError::InvalidInput(format!(
                    "documents folder `{path}` must be a relative path inside the folder"
                )));
            }
            Some(path) => path.trim().to_owned(),
            None => DEFAULT_DOCUMENTS_PATH.to_owned(),
        };
        Ok(ProjectDocumentsSettings {
            sync_documents_to_repo: self.documents_of_record.unwrap_or(false),
            documents_folder_id: self.documents_folder_id.clone(),
            documents_path,
        })
    }
}

/// The documents of record the given output contracts declare: every concrete file a
/// `OutputContract::Text` names in `expected_files`, first seen first, without repeats. Globs
/// and paths that would leave the folder are not documents of record. Pass the contracts of a
/// flow's agents and steps; no file name is assumed.
pub fn documents_of_record_paths<'a>(
    contracts: impl IntoIterator<Item = &'a OutputContract>,
) -> Vec<String> {
    let mut paths: Vec<String> = Vec::new();
    for contract in contracts {
        let OutputContract::Text { expected_files } = contract else {
            continue;
        };
        for file in expected_files {
            let file = file.trim();
            let concrete = !file.contains(['*', '?', '[', '{']);
            if concrete && is_safe_relative_path(file) && !paths.iter().any(|p| p == file) {
                paths.push(file.to_owned());
            }
        }
    }
    paths
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::{DeliveryPolicy, SessionCommand, SessionEvent};

    fn round_trip<T>(value: &T) -> Result<Value, serde_json::Error>
    where
        T: Serialize + for<'de> Deserialize<'de> + PartialEq + std::fmt::Debug,
    {
        let wire = serde_json::to_value(value)?;
        let back: T = serde_json::from_value(wire.clone())?;
        assert_eq!(&back, value);
        Ok(wire)
    }

    #[test]
    fn new_delivery_contracts_round_trip_in_snake_case() -> Result<(), serde_json::Error> {
        let me = GitIdentity {
            name: "Ada".to_owned(),
            email: "ada@example.invalid".to_owned(),
        };
        let delivery_id = DeliveryId::new("dlv_1");
        let record = DeliveryRecord {
            delivery_id: delivery_id.clone(),
            repo: PathBuf::from("/repo"),
            target_branch: "main".to_owned(),
            previous_head: "a1".to_owned(),
            delivered_head: "b2".to_owned(),
            delivered_at_utc_ms: 7,
            session_id: Some(SessionId::new("ses_1")),
            folder_id: Some("fld_1".to_owned()),
            cards: Some(vec![CardId::new("crd_1")]),
            change_sets: None,
            identity_source: Some(GitIdentitySource::Local),
            taken_back: Some(TakenBackMark {
                revert_commit: "c3".to_owned(),
                taken_back_at_utc_ms: 9,
            }),
        };
        let cases: Vec<(Value, Value)> = vec![
            (
                round_trip(&GitIdentityReading {
                    identity: me,
                    source: GitIdentitySource::Environment,
                    origin: None,
                })?,
                json!({"identity": {"name": "Ada", "email": "ada@example.invalid"}, "source": "environment"}),
            ),
            (
                round_trip(&TakeBackOutcome::AlreadyTakenBack {
                    revert_commit: "c3".to_owned(),
                })?,
                json!({"outcome": "already_taken_back", "revert_commit": "c3"}),
            ),
            (
                round_trip(&TakeBackOutcome::Refused {
                    reason: "dirty".to_owned(),
                    files: Vec::new(),
                })?,
                json!({"outcome": "refused", "reason": "dirty"}),
            ),
            (
                round_trip(&DeliveryOutcome::Refused {
                    reason: "dirty".to_owned(),
                    files: Some(vec!["a.rs".to_owned()]),
                })?,
                json!({"outcome": "refused", "reason": "dirty", "files": ["a.rs"]}),
            ),
            (
                round_trip(&SessionEvent::DocumentsSynced {
                    folder_id: "fld_1".to_owned(),
                    direction: DocumentSyncDirection::ToRepository,
                    written: vec!["docs/spec.md".to_owned()],
                    skipped: Vec::new(),
                    commit: None,
                    error: None,
                })?,
                json!({"type": "documents_synced", "folder_id": "fld_1", "direction": "to_repository", "written": ["docs/spec.md"], "skipped": []}),
            ),
            (
                round_trip(&SessionCommand::TidyBranches {
                    folder_id: "fld_1".to_owned(),
                })?,
                json!({"type": "tidy_branches", "folder_id": "fld_1"}),
            ),
            (
                round_trip(&SessionDocumentItem {
                    relative_path: "spec.md".to_owned(),
                    kind: SessionDocumentKind::Spec,
                    title: "Spec".to_owned(),
                })?,
                json!({"relative_path": "spec.md", "kind": "spec", "title": "Spec"}),
            ),
            (
                round_trip(&CleanCodeCheck {
                    violations: vec![CleanCodeViolation {
                        path: "NOTES.md".to_owned(),
                        pattern: "notes*.md".to_owned(),
                    }],
                })?,
                json!({"violations": [{"path": "NOTES.md", "pattern": "notes*.md"}]}),
            ),
            (
                round_trip(&DeliveryPolicy::default())?,
                json!("AfterEachCard"),
            ),
        ];
        for (wire, expected) in cases {
            assert_eq!(wire, expected);
        }

        round_trip(&TakeBackPreview {
            delivery_id,
            commits: vec!["b2".to_owned()],
            files: Vec::new(),
            cards: vec![CardId::new("crd_1")],
            blocked: Some(TakeBackBlocked::Conflict {
                files: vec!["a.rs".to_owned()],
            }),
        })?;
        round_trip(&TakeBackRequest {
            record,
            session_branch: "prometheon/session-0".to_owned(),
            message: "Take back".to_owned(),
        })?;
        round_trip(&MissingGitIdentity {
            folder_id: "fld_1".to_owned(),
            path: PathBuf::from("/repo"),
            commands: vec!["git config user.name \"<your name>\"".to_owned()],
        })?;
        round_trip(&SessionEvent::GitIdentityChanged {
            folder_id: "fld_1".to_owned(),
            source: GitIdentitySource::Global,
        })?;

        // A record written before these fields existed still loads.
        let old = json!({"delivery_id": "dlv_1", "repo": "/repo", "target_branch": "main",
            "previous_head": "a1", "delivered_head": "b2", "delivered_at_utc_ms": 7});
        let old: DeliveryRecord = serde_json::from_value(old)?;
        assert_eq!((old.session_id, old.taken_back), (None, None));
        Ok(())
    }

    #[test]
    fn branch_names_are_flat_and_stable_per_session() {
        let session = SessionId::new("ses_01JABCDEFGHJKMNPQRSTVWXYZ0");
        let short = session_short_hash(&session);
        assert_eq!(short.len(), 8);
        assert!(short.chars().all(|ch| ch.is_ascii_hexdigit()));
        assert_ne!(
            short,
            session_short_hash(&SessionId::new("ses_01JABCDEFGHJKMNPQRSTVWXYZ1"))
        );
        assert_eq!(
            session_branch_name(&session),
            format!("prometheon/session-{short}")
        );
        assert_eq!(
            card_branch_name(&session, " C-7 fix/it "),
            Some(format!("prometheon/card-{short}-C-7-fix-it"))
        );
        assert_eq!(card_branch_name(&session, "  //  "), None);
    }

    #[test]
    fn card_branches_start_with_the_card_prefix_of_their_session_branch() {
        let session = SessionId::new("ses_01JABCDEFGHJKMNPQRSTVWXYZ0");
        let prefix = card_branch_prefix_of_session_branch(&session_branch_name(&session));
        let card = card_branch_name(&session, "C-7");
        assert!(matches!((prefix, card), (Some(p), Some(c)) if c.starts_with(&p)));
        for other in [
            "main",
            "prometheon/card-0123abcd-x",
            "prometheon/session-xyz",
        ] {
            assert_eq!(card_branch_prefix_of_session_branch(other), None, "{other}");
        }
    }

    #[test]
    fn documents_settings_default_off_and_refuse_paths_outside_the_folder() {
        let with = |folder: Option<&str>, on: Option<bool>| ProjectSettings {
            documents_folder: folder.map(str::to_owned),
            documents_of_record: on,
            documents_folder_id: Some("fld_1".to_owned()),
            ..ProjectSettings::default()
        };
        assert_eq!(
            ProjectSettings::default().documents().ok(),
            Some(ProjectDocumentsSettings {
                sync_documents_to_repo: false,
                documents_folder_id: None,
                documents_path: "docs/".to_owned(),
            })
        );
        // (documents_folder, documents_of_record, resolved (sync, path) or refused)
        type Case = (
            Option<&'static str>,
            Option<bool>,
            Option<(bool, &'static str)>,
        );
        let cases: [Case; 6] = [
            (None, Some(true), Some((true, "docs/"))),
            (
                Some("notes/specs"),
                Some(false),
                Some((false, "notes/specs")),
            ),
            (Some("/etc"), Some(true), None),
            (Some("../escape"), None, None),
            (Some("docs/../../x"), None, None),
            (Some("C:\\docs"), None, None),
        ];
        for (folder, on, expected) in cases {
            let resolved = with(folder, on).documents().ok();
            let got = resolved
                .as_ref()
                .map(|d| (d.sync_documents_to_repo, d.documents_path.as_str()));
            assert_eq!(got, expected, "{folder:?}");
            if let Some(d) = resolved {
                assert_eq!(d.documents_folder_id.as_deref(), Some("fld_1"));
            }
        }
    }

    #[test]
    fn documents_of_record_come_only_from_declared_text_contracts() {
        let text = |files: &[&str]| OutputContract::Text {
            expected_files: files.iter().map(|f| (*f).to_owned()).collect(),
        };
        let cases: Vec<(Vec<OutputContract>, Vec<&str>)> = vec![
            (Vec::new(), Vec::new()),
            (
                vec![OutputContract::Any, OutputContract::Verdict, text(&[])],
                Vec::new(),
            ),
            (
                vec![
                    text(&["docs/plan.md", "spec.md"]),
                    text(&["spec.md", "docs/review.md"]),
                ],
                vec!["docs/plan.md", "spec.md", "docs/review.md"],
            ),
            (
                vec![text(&[
                    "../out.md",
                    "/abs.md",
                    "docs/*.md",
                    "notes/{a,b}.md",
                    "ok.md",
                ])],
                vec!["ok.md"],
            ),
        ];
        for (contracts, expected) in cases {
            assert_eq!(documents_of_record_paths(&contracts), expected);
        }
    }

    #[test]
    fn card_diff_response_round_trips_renamed_binary_and_hunked_files()
    -> Result<(), serde_json::Error> {
        use crate::SpecDiffLineKind;
        let line = |kind, text: &str, old_line, new_line| SpecDiffLine {
            kind,
            text: text.to_owned(),
            old_line,
            new_line,
        };
        let file = |path: &str, status, hash: &str| CardDiffFile {
            path: path.to_owned(),
            old_path: None,
            status,
            insertions: 0,
            deletions: 0,
            is_binary: false,
            is_image: false,
            is_large_or_generated: false,
            patch_hash: Blake3Hash::new(hash),
            viewed: false,
            hunks: None,
        };
        let renamed = CardDiffFile {
            old_path: Some("src/old.rs".to_owned()),
            viewed: true,
            ..file("src/new.rs", DiffFileStatus::Renamed, "h1")
        };
        let binary = CardDiffFile {
            is_binary: true,
            is_image: true,
            ..file("logo.png", DiffFileStatus::Added, "h2")
        };
        let hunked = CardDiffFile {
            insertions: 1,
            deletions: 1,
            hunks: Some(vec![DiffHunk {
                old_start: 3,
                old_lines: 2,
                new_start: 3,
                new_lines: 2,
                header: "@@ -3,2 +3,2 @@ fn main()".to_owned(),
                lines: vec![
                    line(SpecDiffLineKind::Context, "let a = 1;", Some(3), Some(3)),
                    line(SpecDiffLineKind::Removed, "let b = 2;", Some(4), None),
                    line(SpecDiffLineKind::Added, "let b = 3;", None, Some(4)),
                ],
            }]),
            ..file("src/lib.rs", DiffFileStatus::Modified, "h3")
        };
        let response = CardDiffResponse {
            base_sha: "a1".to_owned(),
            head_sha: "b2".to_owned(),
            since_last_review: false,
            from_saved_artifact: true,
            summary: DiffSummary::default(),
            files: vec![renamed, binary, hunked],
        };
        let wire = round_trip(&response)?;
        assert_eq!(wire["files"][0]["old_path"], json!("src/old.rs"));
        assert_eq!(wire["files"][0]["status"], json!("renamed"));
        assert!(wire["files"][1].get("hunks").is_none());
        assert!(wire["files"][1].get("old_path").is_none());
        assert_eq!(
            wire["files"][2]["hunks"][0]["lines"][1]["kind"],
            json!("removed")
        );
        assert_eq!(wire["files"][2]["patch_hash"], json!("h3"));
        Ok(())
    }
}
