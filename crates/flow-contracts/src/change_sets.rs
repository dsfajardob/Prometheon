//! Change sets (CHANGES-01): what one run of a step without a card put on the session branch in
//! one folder, and the masked diff kept beside it.
//!
//! A change set is a workspace record: one append-only row per move of a session branch
//! (`change_sets` in `<workspace>/.prometheon/store.db`), its diff a `CardDiffResponse` stored
//! once at `WorkspacePaths::session_change_file`, so a GET reads it without starting Git.
//! The review of a change set is the decision on its step's gate; no field here holds it.
//!
//! Types and limits only. No logic, no I/O.

use std::fmt;

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{DeliveryId, DiffSummary, NodeId, RunId, SessionId, TurnId, impl_branded_id};

/// `chs_<ulid>`. Also the name of the change set's stored diff file.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type)]
#[serde(transparent)]
pub struct ChangeSetId(pub String);
impl_branded_id!(ChangeSetId);

/// The most hunk lines one stored diff carries.
pub const CHANGE_SET_MAX_DIFF_LINES: usize = 5_000;
/// The most bytes of patch text one stored diff carries.
pub const CHANGE_SET_MAX_DIFF_BYTES: usize = 512 * 1024;
/// The most bytes of patch text of one file before its lines are left out.
pub const CHANGE_SET_MAX_FILE_PATCH_BYTES: usize = 256 * 1024;
/// The most files a stored diff and a record's summary list.
pub const CHANGE_SET_MAX_FILES: usize = 300;
/// The most commits a record lists.
pub const CHANGE_SET_MAX_COMMITS: usize = 50;
/// The most characters of a commit's subject or author.
pub const CHANGE_SET_TEXT_MAX_CHARS: usize = 200;
/// The most characters of a path in a stored diff.
pub const CHANGE_SET_PATH_MAX_CHARS: usize = 1_024;
/// The largest stored diff file.
pub const CHANGE_SET_FILE_MAX_BYTES: u64 = 2 * 1024 * 1024;
/// The stored diffs a session keeps: those of its newest change sets.
pub const CHANGE_SET_DIFFS_KEPT: usize = 200;
/// The longest a diff may take to make before the record is kept without it.
pub const CHANGE_SET_DIFF_SECONDS: u64 = 20;

/// Whether the change set's diff was stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ChangeSetDiffState {
    /// Stored whole.
    Stored,
    /// Stored, but too large to keep whole: some files are listed without their lines.
    Cut,
    /// Not stored: Git failed or took too long. The work is on the branch all the same.
    Unavailable,
}

/// One commit of a change set.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ChangeSetCommit {
    pub sha: String,
    /// One line, masked, at most [`CHANGE_SET_TEXT_MAX_CHARS`].
    pub subject: String,
    /// The author's name only, masked, at most [`CHANGE_SET_TEXT_MAX_CHARS`].
    pub author: String,
    #[specta(type = specta_typescript::Number)]
    pub committed_at_utc_ms: i64,
}

/// What one run of a step without a card put on the session branch in one folder.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ChangeSetRecord {
    pub id: ChangeSetId,
    pub session_id: SessionId,
    pub turn_id: TurnId,
    pub round: u32,
    pub attempt: u32,
    /// The text of the unit's `RunKeyScope`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_scope: Option<String>,
    pub run_id: RunId,
    /// The linked folder (`LinkedFolder::id`).
    pub folder_id: String,
    /// The session branch, `prometheon/session-<8hex>`.
    pub branch: String,
    /// The branch before this run's work.
    pub base_sha: String,
    /// The branch after it.
    pub head_sha: String,
    /// Where the stored diff starts: the branch before the step's first work of this round, as
    /// long as nothing else moved the branch between the step's runs.
    pub review_base_sha: String,
    /// The nodes whose work was combined, in run order.
    pub node_ids: Vec<NodeId>,
    /// The node that gives the step's value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_node_id: Option<NodeId>,
    /// `review_base_sha..head_sha`, newest first, at most [`CHANGE_SET_MAX_COMMITS`].
    pub commits: Vec<ChangeSetCommit>,
    /// Every commit of `review_base_sha..head_sha`, listed or not.
    pub commit_count: u32,
    /// Files cut at [`CHANGE_SET_MAX_FILES`]; the totals are whole.
    pub summary: DiffSummary,
    /// Files changed but not listed in `summary`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files_left_out: Option<u32>,
    pub diff: ChangeSetDiffState,
    /// One sentence when `diff` is not `stored`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff_note: Option<String>,
    /// How many secrets were masked in the stored diff and the commits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secrets_removed: Option<u32>,
    #[specta(type = specta_typescript::Number)]
    pub recorded_at_utc_ms: i64,
}

/// A change set as a session's list shows it, with what became of it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ChangeSetEntry {
    pub record: ChangeSetRecord,
    /// The delivery that brought it to the target branch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery_id: Option<DeliveryId>,
    /// That delivery was taken back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub taken_back: Option<bool>,
}

/// A session's change sets, oldest first.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ChangeSetsResponse {
    pub change_sets: Vec<ChangeSetEntry>,
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::{
        CardId, DeliveryRecord, DeliveryWaitInfo, DiffFileStat, DiffFileStatus,
        FolderDeliveryStatus, SessionEvent,
    };

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn round_trip<T>(value: &T) -> Result<Value, serde_json::Error>
    where
        T: Serialize + for<'de> Deserialize<'de> + PartialEq + fmt::Debug,
    {
        let wire = serde_json::to_value(value)?;
        let back: T = serde_json::from_value(wire.clone())?;
        assert_eq!(&back, value);
        Ok(wire)
    }

    fn bare_record() -> ChangeSetRecord {
        ChangeSetRecord {
            id: ChangeSetId::new("chs_1"),
            session_id: SessionId::new("ses_1"),
            turn_id: TurnId::new("trn_build"),
            round: 1,
            attempt: 1,
            run_scope: None,
            run_id: RunId::new("run_1"),
            folder_id: "fld_1".to_owned(),
            branch: "prometheon/session-0a1b2c3d".to_owned(),
            base_sha: "a".repeat(40),
            head_sha: "b".repeat(40),
            review_base_sha: "a".repeat(40),
            node_ids: vec![NodeId::new("writer")],
            last_node_id: None,
            commits: Vec::new(),
            commit_count: 0,
            summary: DiffSummary::default(),
            files_left_out: None,
            diff: ChangeSetDiffState::Unavailable,
            diff_note: None,
            secrets_removed: None,
            recorded_at_utc_ms: 5,
        }
    }

    #[test]
    fn change_sets_round_trip_with_and_without_every_optional_field() -> TestResult {
        const OPTIONAL: [&str; 5] = [
            "run_scope",
            "last_node_id",
            "files_left_out",
            "diff_note",
            "secrets_removed",
        ];
        let bare = bare_record();
        let wire = round_trip(&bare)?;
        for field in OPTIONAL {
            assert!(wire.get(field).is_none(), "{field} is absent when unset");
        }
        assert_eq!(wire["diff"], json!("unavailable"));

        let full = ChangeSetRecord {
            run_scope: Some("ses_1/r=1/t=trn_build".to_owned()),
            last_node_id: Some(NodeId::new("writer")),
            commits: vec![ChangeSetCommit {
                sha: "b".repeat(40),
                subject: "Add the parser".to_owned(),
                author: "Ada".to_owned(),
                committed_at_utc_ms: 4,
            }],
            commit_count: 1,
            summary: DiffSummary {
                files: vec![DiffFileStat {
                    path: "src/parse.rs".to_owned(),
                    status: DiffFileStatus::Added,
                    insertions: 3,
                    deletions: 0,
                }],
                insertions: 3,
                deletions: 0,
            },
            files_left_out: Some(2),
            diff: ChangeSetDiffState::Cut,
            diff_note: Some("This change is too large to show whole.".to_owned()),
            secrets_removed: Some(1),
            ..bare.clone()
        };
        let wire = round_trip(&full)?;
        for field in OPTIONAL {
            assert!(wire.get(field).is_some(), "{field} is written when set");
        }
        assert_eq!(wire["diff"], json!("cut"));
        assert_eq!(round_trip(&ChangeSetDiffState::Stored)?, json!("stored"));

        let entries = ChangeSetsResponse {
            change_sets: vec![
                ChangeSetEntry {
                    record: bare,
                    delivery_id: None,
                    taken_back: None,
                },
                ChangeSetEntry {
                    record: full,
                    delivery_id: Some(DeliveryId::new("dlv_1")),
                    taken_back: Some(true),
                },
            ],
        };
        let wire = round_trip(&entries)?;
        assert_eq!(
            wire["change_sets"][0].as_object().map(serde_json::Map::len),
            Some(1)
        );
        assert_eq!(wire["change_sets"][1]["delivery_id"], json!("dlv_1"));
        assert_eq!(wire["change_sets"][1]["taken_back"], json!(true));
        Ok(())
    }

    #[test]
    fn delivery_fields_are_absent_until_set_and_old_records_read_unchanged() -> TestResult {
        let old_record = json!({"delivery_id": "dlv_1", "repo": "/repo", "target_branch": "main",
            "previous_head": "a1", "delivered_head": "b2", "delivered_at_utc_ms": 7,
            "cards": ["crd_1"]});
        let record: DeliveryRecord = serde_json::from_value(old_record.clone())?;
        assert_eq!(record.change_sets, None);
        assert_eq!(serde_json::to_value(&record)?, old_record);
        let brought = DeliveryRecord {
            change_sets: Some(vec![ChangeSetId::new("chs_1")]),
            ..record
        };
        assert_eq!(round_trip(&brought)?["change_sets"], json!(["chs_1"]));

        let old_status = json!({"folder_id": "fld_1", "delivered": [], "undelivered": ["crd_1"],
            "waiting": {"wait": "you"}, "unverified_by_integration": false});
        let status: FolderDeliveryStatus = serde_json::from_value(old_status.clone())?;
        assert_eq!(status.undelivered_change_sets, None);
        assert_eq!(serde_json::to_value(&status)?, old_status);
        let waiting = FolderDeliveryStatus {
            undelivered: Vec::<CardId>::new(),
            undelivered_change_sets: Some(vec![ChangeSetId::new("chs_1")]),
            waiting: Some(DeliveryWaitInfo::Review {
                turn_id: TurnId::new("trn_build"),
            }),
            ..status
        };
        let wire = round_trip(&waiting)?;
        assert_eq!(wire["undelivered_change_sets"], json!(["chs_1"]));
        assert_eq!(
            wire["waiting"],
            json!({"wait": "review", "turn_id": "trn_build"})
        );

        let event = SessionEvent::ChangeSetRecorded {
            change_set_id: ChangeSetId::new("chs_1"),
            turn_id: TurnId::new("trn_build"),
            folder_id: "fld_1".to_owned(),
            files: 2,
            insertions: 10,
            deletions: 3,
        };
        assert_eq!(
            round_trip(&event)?,
            json!({"type": "change_set_recorded", "change_set_id": "chs_1",
                "turn_id": "trn_build", "folder_id": "fld_1", "files": 2,
                "insertions": 10, "deletions": 3})
        );
        Ok(())
    }
}
