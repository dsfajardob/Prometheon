//! Collected files: the record of each kept file, a folder's own asset rules, and what the look
//! under a node's output folders found.
//!
//! When a node's run ends, the daemon reads what each file it made is, keeps the bytes in the
//! workspace's store of files and writes one [`AssetCatalogRecord`] per kept content. Rows are
//! added, never changed. This module holds types and constants only; the rules live in
//! `flow-engine`.

use std::fmt;

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{
    AgentId, AssetHandle, AssetKind, AssetTry, AssetTryId, Blake3Hash, CardId, NodeId, RunId,
    SessionId, TurnId, impl_branded_id,
};

pub const ASSET_CATALOG_ID_PREFIX: &str = "asc";
/// The smallest limit of one file a folder may set.
pub const ASSET_FILE_LIMIT_MIN_BYTES: u64 = 1024 * 1024;
/// The largest limit a folder may set, and the cap for a path that Git LFS tracks. The default
/// limit is [`crate::ASSET_FILE_MAX_BYTES`].
pub const ASSET_FILE_LIMIT_MAX_BYTES: u64 = 1024 * 1024 * 1024;
/// Files one run hands over; a scene counts as its files.
pub const COLLECTED_FILES_PER_RUN_MAX: u32 = 500;
pub const COLLECTED_BYTES_PER_RUN_MAX: u64 = 2 * 1024 * 1024 * 1024;
/// A folder is a scene when this file lies directly in it.
pub const SCENE_ENTRY_FILE: &str = "index.html";
pub const SCENE_FILES_MAX: u32 = 200;
pub const SCENE_TOTAL_MAX_BYTES: u64 = 100 * 1024 * 1024;
pub const SCENE_DEPTH_MAX: u32 = 6;
/// A text file up to this size is scanned for a key before it is kept.
pub const ASSET_TEXT_SCAN_MAX_BYTES: u64 = 1024 * 1024;
pub const ASSET_PATHS_MAX: u32 = 20;
pub const ASSET_PATH_PATTERN_MAX_CHARS: u32 = 200;
pub const ASSET_DESCRIPTION_MAX_CHARS: u32 = 300;
pub const ASSET_RELATIVE_PATH_MAX_CHARS: u32 = 240;
pub const SESSION_ASSETS_PAGE_MAX: u32 = 200;
pub const ASSET_VERSIONS_SHOWN_MAX: u32 = 50;
pub const ASSETS_IN_BRIEF_MAX: u32 = 50;
/// Where files that are not text belong when a folder says nothing.
pub const DEFAULT_ASSET_PATHS: [&str; 1] = ["assets/**"];
/// The names an output path may carry in braces.
pub const OUTPUT_PATH_NAMES: [&str; 4] = ["way", "card", "round", "agent"];

/// `asc_<uuid simple>`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type)]
#[serde(transparent)]
pub struct AssetCatalogId(pub String);
impl_branded_id!(AssetCatalogId);

/// What the app read from the file itself. Never taken from the agent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AssetMeasures {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width_px: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height_px: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub duration_ms: Option<u64>,
    /// A scene: its files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_count: Option<u32>,
    /// A scene: the bytes of its files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub total_bytes: Option<u64>,
}

/// One file of a scene as it was collected. `path` is inside the scene, `/` between parts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SceneFile {
    pub path: String,
    pub hash: Blake3Hash,
    pub mime: String,
    #[specta(type = specta_typescript::Number)]
    pub size_bytes: u64,
}

/// A scene: one page and what it loads. `files` holds the entry too, sorted by `path`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SceneManifest {
    pub entry: String,
    pub files: Vec<SceneFile>,
}

/// How a kept file was made. A tool-made file points at its try; nothing is repeated here.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "by", rename_all = "snake_case")]
pub enum AssetMadeBy {
    Try { try_id: AssetTryId },
    NotReported,
}

/// One kept content of one path. Rows are added, never changed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AssetCatalogRecord {
    pub id: AssetCatalogId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<SessionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<TurnId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_id: Option<CardId>,
    pub run_id: RunId,
    pub node_id: NodeId,
    pub iteration: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invocation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<AgentId>,
    /// The linked folder the node worked in. None: the workspace folder itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder_id: Option<String>,
    /// Where the file (for a scene: its folder) was put, relative to that folder, `/` between
    /// parts.
    pub relative_path: String,
    /// The kept bytes. `filename` is the last part of `relative_path`. For a scene: its entry
    /// page.
    pub file: AssetHandle,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub measures: Option<AssetMeasures>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub made_by: AssetMadeBy,
    /// 1 for the first content kept at this place, one more for each later content.
    pub version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_lfs: Option<bool>,
    #[specta(type = specta_typescript::Number)]
    pub collected_at_utc_ms: i64,
    /// The file the asset was exported from, relative to the same folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_path: Option<String>,
    /// A kept picture that shows the asset where its own file cannot be shown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_file: Option<AssetHandle>,
}

/// A folder's own rules for asset files. A part left out means the default.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct FolderAssetRules {
    /// Where files that are not text belong, as the patterns of the clean code check. None:
    /// [`DEFAULT_ASSET_PATHS`]. Empty: no check.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset_paths: Option<Vec<String>>,
    /// The largest file an agent may leave in this folder, in bytes. None:
    /// [`crate::ASSET_FILE_MAX_BYTES`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub max_file_bytes: Option<u64>,
}

/// One file the look accepted.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct FoundAssetFile {
    pub path: String,
    #[specta(type = specta_typescript::Number)]
    pub size_bytes: u64,
    pub kind: AssetKind,
    pub mime: String,
    /// The scene this file belongs to, when it lies in one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scene_root: Option<String>,
    pub in_lfs: bool,
}

/// Why a file is not accepted. `asset_problem_sentence` in `flow-engine` makes the words.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "problem", rename_all = "snake_case")]
pub enum AssetFileProblem {
    Link {
        path: String,
    },
    NotAFile {
        path: String,
    },
    Empty {
        path: String,
    },
    OutsideOutputPath {
        path: String,
        output_path: String,
    },
    TooLarge {
        path: String,
        #[specta(type = specta_typescript::Number)]
        size_bytes: u64,
        #[specta(type = specta_typescript::Number)]
        limit_bytes: u64,
        in_lfs: bool,
    },
    WrongEnding {
        path: String,
        real_mime: String,
    },
    NotWhatItsNameSays {
        path: String,
        said: AssetKind,
    },
    UnsafeName {
        path: String,
        reason: String,
    },
    CaseClash {
        path: String,
        other: String,
    },
    HoldsAKey {
        path: String,
    },
    TooMany {
        found: u32,
    },
    TooMuch {
        #[specta(type = specta_typescript::Number)]
        total_bytes: u64,
    },
    SceneTooBig {
        path: String,
        files: u32,
        #[specta(type = specta_typescript::Number)]
        total_bytes: u64,
    },
    SceneTooDeep {
        path: String,
    },
}

/// What the look under a node's output folders found. Paths are relative to the working folder.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AssetOutputEvidence {
    pub output_paths: Vec<String>,
    pub files: Vec<FoundAssetFile>,
    pub problems: Vec<AssetFileProblem>,
}

/// Whether the folder still holds the bytes that were kept, from a read-only look.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum AssetInProject {
    Same,
    Changed,
    NotThere,
    NotChecked,
}

/// `GET /api/sessions/{id}/assets`: newest first.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SessionAssetsResponse {
    pub assets: Vec<AssetCatalogRecord>,
    /// Pass as `before` to read the next page. None: this was the last.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_before: Option<AssetCatalogId>,
}

/// `GET /api/sessions/{id}/assets/{asset_id}`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AssetDetailResponse {
    pub asset: AssetCatalogRecord,
    pub versions: Vec<AssetCatalogRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub made: Option<AssetTry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scene: Option<SceneManifest>,
    pub in_project: AssetInProject,
    /// Where the asset is used. None: not looked up.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used_by: Option<Vec<crate::AssetUsedBy>>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        AgentOverride, AssetTaken, LinkedFolder, LinkedFolderInput, OutputEvidence,
        SaveAssetToolArgs, SessionEvent, SubmittedOutput,
    };
    use serde_json::{Value, json};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// `old` read as a `T` and written again.
    fn again<T: serde::de::DeserializeOwned + Serialize>(old: &Value) -> serde_json::Result<Value> {
        serde_json::to_value(serde_json::from_value::<T>(old.clone())?)
    }

    #[test]
    fn old_json_of_every_widened_type_is_written_back_unchanged() -> TestResult {
        let folder = json!({
            "id": "fld_1", "path": "/tmp/repo", "label": "Repo", "is_primary_output": true,
            "access": "ReadWrite", "is_writable_on_disk": true, "git_branch": "main",
            "description": ""
        });
        let input = json!({
            "id": null, "path": "/tmp/repo", "label": "Repo", "is_primary_output": true,
            "access": "ReadWrite", "description": ""
        });
        type Again = fn(&Value) -> serde_json::Result<Value>;
        let cases: [(Again, Value); 7] = [
            (again::<LinkedFolder>, folder.clone()),
            (again::<LinkedFolderInput>, input),
            (again::<AgentOverride>, json!({"model": "gpt-5"})),
            (
                again::<OutputEvidence>,
                json!({"changed_files": ["a.rs"], "assets": [], "card_drafts": []}),
            ),
            (
                again::<SubmittedOutput>,
                json!({"kind": "asset", "paths": ["assets/hero.png"]}),
            ),
            (
                again::<AssetTaken>,
                json!({"relative_path": "assets/hero.png", "candidates": [], "taken_index": 0, "at_utc_ms": 1}),
            ),
            (
                again::<SaveAssetToolArgs>,
                json!({"name": "hero", "files": ["hero.png"]}),
            ),
        ];
        for (write_again, old) in cases {
            assert_eq!(write_again(&old)?, old);
        }

        // An empty list of asset paths is kept apart from none: it switches the check off.
        let mut ruled = folder;
        ruled["asset_rules"] = json!({"asset_paths": []});
        let read: LinkedFolder = serde_json::from_value(ruled.clone())?;
        assert_eq!(
            read.asset_rules,
            Some(FolderAssetRules {
                asset_paths: Some(Vec::new()),
                max_file_bytes: None,
            })
        );
        assert_eq!(serde_json::to_value(read)?, ruled);
        Ok(())
    }

    #[test]
    fn new_types_have_their_wire_shapes() -> TestResult {
        let made = AssetMadeBy::Try {
            try_id: AssetTryId::from("ast_1"),
        };
        let too_large = AssetFileProblem::TooLarge {
            path: "assets/a.wav".to_owned(),
            size_bytes: 9,
            limit_bytes: 8,
            in_lfs: false,
        };
        let said = AssetFileProblem::NotWhatItsNameSays {
            path: "a.woff2".to_owned(),
            said: AssetKind::Font,
        };
        let collected = SessionEvent::AssetsCollected {
            node_id: NodeId::from("artist"),
            kept: 2,
        };
        let cases = [
            (
                serde_json::to_value(made)?,
                json!({"by": "try", "try_id": "ast_1"}),
            ),
            (
                serde_json::to_value(AssetMadeBy::NotReported)?,
                json!({"by": "not_reported"}),
            ),
            (
                serde_json::to_value(too_large)?,
                json!({"problem": "too_large", "path": "assets/a.wav", "size_bytes": 9, "limit_bytes": 8, "in_lfs": false}),
            ),
            (
                serde_json::to_value(said)?,
                json!({"problem": "not_what_its_name_says", "path": "a.woff2", "said": "Font"}),
            ),
            (
                serde_json::to_value(AssetInProject::NotThere)?,
                json!("not_there"),
            ),
            (serde_json::to_value(AssetMeasures::default())?, json!({})),
            (
                serde_json::to_value(collected)?,
                json!({"type": "assets_collected", "node_id": "artist", "kept": 2}),
            ),
        ];
        for (written, wanted) in cases {
            assert_eq!(written, wanted);
        }

        let record = json!({
            "id": "asc_1", "run_id": "run_1", "node_id": "artist", "iteration": 0,
            "relative_path": "assets/hero.png",
            "file": {"hash": "h", "kind": "Image", "mime": "image/png", "size_bytes": 4,
                     "filename": "hero.png", "producer_node": "artist"},
            "made_by": {"by": "not_reported"}, "version": 1, "collected_at_utc_ms": 5
        });
        assert_eq!(again::<AssetCatalogRecord>(&record)?, record);
        Ok(())
    }
}
