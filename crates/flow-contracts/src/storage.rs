//! Storage compatibility contracts: the version header stamped on what the app stores, and the
//! versioned on-disk shape of the app settings file.
//!
//! Every stored JSON shape keeps the keys it does not know in an `extra` map
//! ([`UnknownKeys`]), so a file written by a newer version survives a read and write by an older
//! one. The map is Rust-only (`#[specta(skip)]`): the UI never sees or edits unknown keys.

use std::{collections::BTreeMap, path::PathBuf};

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{AppSettings, Blake3Hash, ProjectId};

/// The `schema_version` of a flow file (`flows/<id>.json`, `flow-templates/<id>.json`) this app
/// reads and writes.
pub const FLOW_FILE_SCHEMA_VERSION: u32 = 1;
/// The `schema_version` of an agent file (`agents/<id>.json`) this app reads and writes.
pub const AGENT_FILE_SCHEMA_VERSION: u32 = 1;
/// The `schema_version` of a session template file (`session-templates/<id>.json`).
pub const SESSION_TEMPLATE_FILE_SCHEMA_VERSION: u32 = 1;
/// The `schema_version` of a project settings file (`<workspace>/.prometheon/settings.json`).
pub const PROJECT_SETTINGS_SCHEMA_VERSION: u32 = 1;
/// The `schema_version` of the app settings file (`{data_dir}/settings.json`).
pub const SETTINGS_SCHEMA_VERSION: u32 = 1;
/// Current format version of a single-file workspace backup archive.
pub const BACKUP_ARCHIVE_VERSION: u32 = 1;
/// Interval between opt-in daily workspace backups (24 hours in milliseconds).
pub const DAILY_BACKUP_INTERVAL_MS: i64 = 24 * 60 * 60 * 1_000;

/// Keys of a stored JSON object that this version of the app does not know, kept as they were.
pub type UnknownKeys = BTreeMap<String, serde_json::Value>;

/// What wrote a stored file or database: a newer `schema_version` than the app knows is refused,
/// an older one is upgraded.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct StorageVersionHeader {
    pub schema_version: u32,
    /// The app version that last wrote it. Missing for data written before storage was
    /// versioned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_version: Option<String>,
    #[serde(flatten, skip_serializing_if = "BTreeMap::is_empty")]
    #[specta(skip)]
    pub extra: UnknownKeys,
}

/// `{data_dir}/settings.json` as it is on disk: the version header beside the [`AppSettings`]
/// keys, in one flat object. It wraps `AppSettings` (whose shape does not change) rather than
/// being a second settings file. Both header fields are optional, so a file written before
/// storage was versioned still loads.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, Type)]
pub struct DaemonSettingsFile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema_version: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_version: Option<String>,
    /// When the last emergency stop held triggers back, kept until the person turns them on
    /// again, so a restart keeps them held. No settings write names it: only the emergency stop
    /// sets it and only turning triggers on again removes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub triggers_held_since_utc_ms: Option<i64>,
    /// Opt-in daily workspace backup schedule (`enabled` defaults to `false`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub daily_backup: Option<DailyBackupSchedule>,
    /// The app's coordinator settings. Only `PATCH /api/settings/orchestrator` changes the
    /// key; every other settings write carries it over as stored. `None`: never set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coordinator: Option<crate::CoordinatorSettings>,
    #[serde(flatten)]
    pub settings: AppSettings,
    #[serde(flatten, skip_serializing_if = "BTreeMap::is_empty")]
    #[specta(skip)]
    pub extra: UnknownKeys,
}

/// High-level bucket of files stored inside `<workspace>/.prometheon/`.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type,
)]
#[serde(rename_all = "snake_case")]
pub enum StorageUsageCategory {
    Database,
    Assets,
    Runs,
    Worktrees,
    Documents,
    Backups,
    Other,
}

/// Disk usage for one category inside a workspace's `.prometheon` folder.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct StorageUsageCategoryEntry {
    pub category: StorageUsageCategory,
    #[specta(type = specta_typescript::Number)]
    pub bytes: u64,
    #[specta(type = specta_typescript::Number)]
    pub file_count: u64,
}

/// Disk usage summary for one workspace's `.prometheon` folder.
///
/// Workspace-scoped (HC8) and strictly credential-free (HC2).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct StorageUsageBreakdown {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<ProjectId>,
    pub workspace_root: PathBuf,
    #[specta(type = specta_typescript::Number)]
    pub total_bytes: u64,
    #[specta(type = specta_typescript::Number)]
    pub total_files: u64,
    pub categories: Vec<StorageUsageCategoryEntry>,
    #[specta(type = specta_typescript::Number)]
    pub measured_at_utc_ms: i64,
}

/// Logical counts of records captured in a workspace backup or present in a workspace.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct BackupContentCounts {
    pub sessions: u32,
    pub runs: u32,
    pub cards: u32,
    pub agents: u32,
    pub documents: u32,
    pub assets: u32,
}

/// One file entry inside a single-file BLAKE3-verified workspace backup archive.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct BackupArchiveEntry {
    /// Relative path inside `<workspace>/.prometheon/` (e.g. `store.db`, `settings.json`).
    pub path: String,
    pub category: StorageUsageCategory,
    pub blake3_hash: Blake3Hash,
    #[specta(type = specta_typescript::Number)]
    pub size_bytes: u64,
}

/// Manifest header embedded in a single-file credential-free workspace backup archive (HC2).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct BackupArchiveManifest {
    /// Backup bundle format version ([`BACKUP_ARCHIVE_VERSION`]).
    pub archive_version: u32,
    /// Workspace SQLite `store.db` schema version (`PRAGMA user_version`) at backup time.
    pub schema_version: u32,
    /// Prometheon version that created this backup.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_version: Option<String>,
    #[specta(type = specta_typescript::Number)]
    pub created_at_utc_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<ProjectId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_name: Option<String>,
    /// BLAKE3 digest covering the archive payload bytes.
    pub payload_blake3: Blake3Hash,
    /// Total uncompressed bytes across all entries.
    #[specta(type = specta_typescript::Number)]
    pub total_bytes: u64,
    /// Domain record counts captured inside the backup.
    pub counts: BackupContentCounts,
    /// Files packed into the archive, relative to `<workspace>/.prometheon/`.
    pub entries: Vec<BackupArchiveEntry>,
    #[serde(flatten, skip_serializing_if = "BTreeMap::is_empty")]
    #[specta(skip)]
    pub extra: UnknownKeys,
}

/// Exact file- and record-level replacement counts computed when previewing a backup restore.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct RestoreReplacementCounts {
    /// Existing workspace records that will be replaced by the restore.
    pub replaced: BackupContentCounts,
    /// Records from the backup archive that will be restored.
    pub incoming: BackupContentCounts,
    /// Existing `.prometheon/` files whose path also exists in the backup (overwritten).
    pub files_replaced: u32,
    /// Files in the backup that do not currently exist in `.prometheon/` (created).
    pub files_added: u32,
    /// Current `.prometheon/` files absent from the backup (removed on restore).
    pub files_removed: u32,
}

/// Pure, side-effect-free preview of what restoring a verified backup archive will replace.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct RestorePreview {
    pub archive_version: u32,
    pub schema_version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_version: Option<String>,
    #[specta(type = specta_typescript::Number)]
    pub created_at_utc_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<ProjectId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_name: Option<String>,
    pub payload_blake3: Blake3Hash,
    #[specta(type = specta_typescript::Number)]
    pub total_bytes: u64,
    /// `true` when `schema_version` is older than the app's current workspace schema and will
    /// be upgraded on the next write open.
    pub needs_schema_upgrade: bool,
    /// A safety fallback snapshot of the current workspace is taken before replacing files.
    pub creates_fallback_snapshot: bool,
    pub replacements: RestoreReplacementCounts,
}

/// Opt-in daily workspace backup schedule state.
///
/// Disabled by default (`enabled: false`): no automatic backup runs until the user turns it on.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DailyBackupSchedule {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub last_backup_at_utc_ms: Option<i64>,
}

/// Aggregated and per-workspace disk usage returned by `GET /api/storage/usage`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct StorageUsageResponse {
    #[specta(type = specta_typescript::Number)]
    pub total_bytes: u64,
    #[specta(type = specta_typescript::Number)]
    pub total_files: u64,
    pub categories: Vec<StorageUsageCategoryEntry>,
    pub workspaces: Vec<StorageUsageBreakdown>,
    pub daily_backup: DailyBackupSchedule,
    #[specta(type = specta_typescript::Number)]
    pub measured_at_utc_ms: i64,
}

/// Request body for `POST /api/storage/backup`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct CreateBackupRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<ProjectId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_root: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destination: Option<PathBuf>,
}

/// Response body for `POST /api/storage/backup`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct CreateBackupResponse {
    pub archive_path: PathBuf,
    pub manifest: BackupArchiveManifest,
}

/// Request body for `POST /api/storage/restore/preview` and `POST /api/storage/restore`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct RestoreBackupRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<ProjectId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_root: Option<PathBuf>,
    pub archive_path: PathBuf,
}

/// Response body for `POST /api/storage/restore`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct RestoreBackupResponse {
    pub preview: RestorePreview,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback_backup_path: Option<PathBuf>,
}

/// Request body for `PATCH /api/storage/settings`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct UpdateStorageSettingsRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub daily_backup_enabled: Option<bool>,
}

/// Response body for `PATCH /api/storage/settings`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct StorageSettingsResponse {
    pub daily_backup: DailyBackupSchedule,
}

/// The app's records a delete takes away, counted. They go to Recently Deleted first and can be
/// restored for 7 days.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DeleteImpactCounts {
    pub sessions: u32,
    pub runs: u32,
    pub cards: u32,
    pub flows: u32,
    pub agents: u32,
    /// Assets the app holds in `<workspace>/.prometheon/`; files a flow put in the user's
    /// folders are never counted here.
    pub assets: u32,
}

/// A Git branch with work that never reached one of the user's branches. A delete removes it
/// unless the user chooses to keep it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct UndeliveredBranch {
    /// The Git folder that holds the branch.
    pub folder: PathBuf,
    /// The branch name, e.g. `prometheon/run-1a2b3c4d`.
    pub branch: String,
    /// Commits on the branch that the delivery target it was checked against does not reach.
    pub undelivered_commits: u32,
}

/// What deleting a project, session, flow or agent would do, shown before the user confirms.
/// Filled by the daemon; it changes nothing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DeleteImpactPreview {
    /// The app's records that go away.
    pub removed: DeleteImpactCounts,
    /// The user's folders, with every file in them, that stay exactly as they are.
    pub kept_folders: Vec<PathBuf>,
    /// Commits already delivered to the user's branches; they stay.
    pub kept_delivered_commits: u32,
    /// Branches with undelivered work. Each is removed unless the user opts in to keep it.
    pub undelivered_branches: Vec<UndeliveredBranch>,
    /// Until when the delete can be undone from Recently Deleted.
    #[specta(type = specta_typescript::Number)]
    pub restorable_until_utc_ms: i64,
    /// A flow only: the names of the flows that run it. While any does, the daemon refuses the
    /// delete.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used_by_flows: Option<Vec<String>>,
}

/// One undelivered branch chosen at a soft delete: the branch `branch` in the Git folder
/// `folder` only, as the delete preview's `undelivered_branches` lists it. The same name in
/// another folder is a different choice.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Type)]
pub struct ChosenBranch {
    pub folder: PathBuf,
    pub branch: String,
}

/// Optional body of `DELETE /api/sessions/{id}` and `DELETE /api/projects/{id}` (a soft delete):
/// the undelivered branches the purge deletes with it. Each must be a (`folder`, `branch`) pair
/// of the delete preview's `undelivered_branches`; another is refused (422). Kept with the
/// deleted item and deleted only when it is purged; a restore forgets them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SoftDeleteRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delete_branches: Option<Vec<ChosenBranch>>,
}

/// Optional body of `DELETE /api/retention/purge/{kind}/{id}`. With `delete_records`, a
/// project's purge also deletes its records, `<folder>/.prometheon`, for good; nothing else in
/// the folder is touched. Only the person sets it, in Recently Deleted; the 7-day purge never
/// does, so by default a purged project's records stay in its folder.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PurgeRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delete_records: Option<bool>,
}

/// What Recently Deleted holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum RetentionItemKind {
    Project,
    Session,
    Flow,
    Agent,
}

/// One thing in Recently Deleted (`GET /api/retention/recently-deleted`), restorable until
/// `restorable_until_utc_ms`; after that it is purged for good.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct RetentionDeletedItem {
    pub kind: RetentionItemKind,
    pub id: String,
    pub name: String,
    /// The project a deleted session belongs to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<ProjectId>,
    #[specta(type = specta_typescript::Number)]
    pub deleted_at_utc_ms: i64,
    #[specta(type = specta_typescript::Number)]
    pub restorable_until_utc_ms: i64,
    /// The branches chosen at the delete that its purge deletes too, each in its folder only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delete_branches: Option<Vec<ChosenBranch>>,
    /// A deleted project's folder, which holds its records in `.prometheon`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<PathBuf>,
}

/// What a blob sweep removed (`POST /api/storage/gc`): the blobs no record names any more.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct BlobSweepReport {
    #[specta(type = specta_typescript::Number)]
    pub blobs_removed: u64,
    #[specta(type = specta_typescript::Number)]
    pub bytes_removed: u64,
}

impl BlobSweepReport {
    /// Adds `other`'s counts to these.
    pub fn add(&mut self, other: Self) {
        self.blobs_removed = self.blobs_removed.saturating_add(other.blobs_removed);
        self.bytes_removed = self.bytes_removed.saturating_add(other.bytes_removed);
    }
}

#[cfg(test)]
mod tests {
    use serde::{Serialize, de::DeserializeOwned};
    use serde_json::{Value, json};

    use super::*;
    use crate::{AgentConfigFile, FlowConfigFile, ProjectSettingsFile, SessionTemplateConfigFile};

    type RoundTrip = fn(&Value) -> Result<Value, serde_json::Error>;

    fn round_trip<T: Serialize + DeserializeOwned>(
        raw: &Value,
    ) -> Result<Value, serde_json::Error> {
        serde_json::to_value(serde_json::from_value::<T>(raw.clone())?)
    }

    fn with_unknown(mut raw: Value) -> Value {
        if let Some(object) = raw.as_object_mut() {
            object.insert("future_key".into(), json!({ "nested": [1, "two"] }));
        }
        raw
    }

    #[test]
    fn header_and_settings_file_keep_their_versions_and_unknown_keys()
    -> Result<(), serde_json::Error> {
        let header = json!({ "schema_version": 3, "app_version": "0.4.0", "future_key": true });
        assert_eq!(round_trip::<StorageVersionHeader>(&header)?, header);

        let cases = [
            json!({}),
            json!({ "schema_version": 2, "app_version": "0.4.0", "stall_warn_minutes": 7 }),
            json!({ "stall_stop_minutes": 30, "future_key": { "a": 1 }, "other": "x" }),
            json!({ "daily_backup": { "enabled": true, "last_backup_at_utc_ms": 42 }, "future_key": 9 }),
        ];
        for raw in cases {
            assert_eq!(round_trip::<DaemonSettingsFile>(&raw)?, raw, "{raw}");
        }
        let file: DaemonSettingsFile = serde_json::from_value(
            json!({ "schema_version": 2, "stall_warn_minutes": 7, "x": 1 }),
        )?;
        assert_eq!(file.schema_version, Some(2));
        assert_eq!(file.settings.stall_warn_minutes_or_default().get(), 7);
        assert_eq!(file.extra.get("x"), Some(&json!(1)));
        Ok(())
    }

    #[test]
    fn config_files_keep_unknown_keys_across_round_trips() -> Result<(), serde_json::Error> {
        let agent: Value = serde_json::from_str(include_str!(
            "../../../definitions/agents/agt_cli_claude.json"
        ))?;
        let flow: Value = serde_json::from_str(include_str!(
            "../../../definitions/flows/tpl_code_qa_loop.json"
        ))?;
        let session: Value = serde_json::from_str(include_str!(
            "../../../definitions/sessions/tpl_session_software_factory.json"
        ))?;
        let project = json!({ "schema_version": 1, "env_names": ["HOME"] });
        let cases: [(&str, Value, RoundTrip); 4] = [
            ("agent", agent, round_trip::<AgentConfigFile>),
            ("flow", flow, round_trip::<FlowConfigFile>),
            ("session", session, round_trip::<SessionTemplateConfigFile>),
            ("project", project, round_trip::<ProjectSettingsFile>),
        ];
        for (name, raw, round) in cases {
            let raw = with_unknown(raw);
            let back = round(&raw)?;
            assert_eq!(back.get("future_key"), raw.get("future_key"), "{name}");
            assert_eq!(round(&back)?, back, "{name}");
        }
        Ok(())
    }

    #[test]
    fn backup_contracts_round_trip_and_export_without_secret_fields()
    -> Result<(), Box<dyn std::error::Error>> {
        let counts = json!({
            "sessions": 2, "runs": 4, "cards": 6, "agents": 1, "documents": 2, "assets": 3
        });
        let manifest = json!({
            "archive_version": BACKUP_ARCHIVE_VERSION, "schema_version": 32, "app_version": "0.4.0",
            "created_at_utc_ms": 1_700_000_000_000_i64, "project_id": "prj_1", "workspace_name": "demo",
            "payload_blake3": "abcd1234", "total_bytes": 512, "counts": counts,
            "entries": [{ "path": "store.db", "category": "database", "blake3_hash": "deadbeef", "size_bytes": 512 }],
            "future_key": "kept"
        });
        let preview = json!({
            "archive_version": BACKUP_ARCHIVE_VERSION, "schema_version": 32,
            "created_at_utc_ms": 1_700_000_000_000_i64, "payload_blake3": "abcd1234",
            "total_bytes": 512, "needs_schema_upgrade": false, "creates_fallback_snapshot": true,
            "replacements": {
                "replaced": { "sessions": 1, "runs": 1, "cards": 1, "agents": 0, "documents": 0, "assets": 0 },
                "incoming": counts, "files_replaced": 1, "files_added": 2, "files_removed": 0
            }
        });
        let usage = json!({
            "project_id": "prj_1", "workspace_root": "/work/demo", "total_bytes": 1024, "total_files": 4,
            "categories": [
                { "category": "database", "bytes": 512, "file_count": 1 },
                { "category": "assets", "bytes": 512, "file_count": 3 }
            ],
            "measured_at_utc_ms": 1_700_000_000_000_i64
        });
        let cases: [(&str, Value, RoundTrip); 3] = [
            ("manifest", manifest, round_trip::<BackupArchiveManifest>),
            ("preview", preview, round_trip::<RestorePreview>),
            ("usage", usage, round_trip::<StorageUsageBreakdown>),
        ];
        for (name, raw, round) in cases {
            assert_eq!(round(&raw)?, raw, "{name}");
        }

        let default_schedule: DailyBackupSchedule = serde_json::from_str("{}")?;
        assert!(!default_schedule.enabled);
        assert_eq!(default_schedule.last_backup_at_utc_ms, None);

        let ts = crate::export::render_typescript()?;
        for ty in [
            "export type BackupArchiveManifest =",
            "export type RestorePreview =",
            "export type StorageUsageBreakdown =",
            "export type DailyBackupSchedule =",
        ] {
            let start = ts.find(ty).ok_or_else(|| format!("missing {ty}"))?;
            let end = ts[start..].find(";\n").map_or(ts.len(), |n| start + n);
            let body = ts[start..end].to_ascii_lowercase();
            for bad in [
                "secret",
                "api_key",
                "token",
                "password",
                "credential",
                "env_value",
                "env:",
            ] {
                assert!(!body.contains(bad), "{ty} must not expose {bad}: {body}");
            }
        }
        Ok(())
    }

    #[test]
    fn delete_impact_preview_keeps_user_work_apart_from_removed_app_state()
    -> Result<(), serde_json::Error> {
        let raw = json!({
            "removed": { "sessions": 2, "runs": 5, "cards": 7, "flows": 1, "agents": 0, "assets": 3 },
            "kept_folders": ["/work/demo", "/work/demo-docs"],
            "kept_delivered_commits": 4,
            "undelivered_branches": [
                { "folder": "/work/demo", "branch": "prometheon/run-1a2b3c4d", "undelivered_commits": 2 }
            ],
            "restorable_until_utc_ms": 1_700_604_800_000_i64
        });
        assert_eq!(round_trip::<DeleteImpactPreview>(&raw)?, raw);
        Ok(())
    }

    #[test]
    fn archived_and_deleted_times_are_optional_on_every_listed_shape() -> Result<(), String> {
        let ts = crate::export::render_typescript()?;
        // FlowGraph carries the flow's times in its `ui_meta` (FlowGraphUiMeta).
        for ty in [
            "Project",
            "Session",
            "FlowSummary",
            "FlowGraphUiMeta",
            "AgentProfile",
        ] {
            let head = format!("export type {ty} = ");
            let start = ts.find(&head).ok_or_else(|| format!("missing {ty}"))?;
            let end = ts[start..].find(";\n").map_or(ts.len(), |n| start + n);
            for field in ["archived_at_utc_ms?: number", "deleted_at_utc_ms?: number"] {
                assert!(ts[start..end].contains(field), "{ty} lacks {field}");
            }
        }
        Ok(())
    }
}
