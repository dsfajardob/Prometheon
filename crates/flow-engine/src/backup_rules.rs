//! Pure backup manifest validation, restore preview replacement counting, and daily backup
//! schedule rules.
//!
//! No I/O here; the daemon reads archive files, scans workspaces, and executes backups/restores
//! according to these decisions.

use std::{collections::BTreeSet, fmt};

use flow_contracts::{
    BackupArchiveManifest, BackupContentCounts, DAILY_BACKUP_INTERVAL_MS, DailyBackupSchedule,
    RestorePreview, RestoreReplacementCounts, StorageVersionHeader, UnknownKeys,
    is_safe_relative_path,
};

use crate::storage_compat::{SchemaCompatibility, evaluate_schema_compatibility};

/// Current workspace state and supported version bounds used to validate a backup manifest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RestoreTargetContext {
    /// Highest backup archive format version supported by this app.
    pub max_archive_version: u32,
    /// Current workspace SQLite schema version (`PRAGMA user_version`).
    pub app_schema_version: u32,
    /// Running Prometheon version string for incompatibility diagnostics.
    pub app_version: String,
    /// Current record counts in the workspace being restored into.
    pub current_counts: BackupContentCounts,
    /// Relative paths currently present inside `<workspace>/.prometheon/`.
    pub current_files: Vec<String>,
}

/// Reasons a backup archive manifest is rejected before any restore I/O begins.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BackupValidationError {
    /// Archive version is 0 (missing or invalid).
    InvalidArchiveVersion { archive_version: u32 },
    /// Archive format is newer than this app supports.
    NewerArchiveVersion {
        archive_version: u32,
        max_archive_version: u32,
        stored_app_version: Option<String>,
        app_version: String,
    },
    /// Workspace SQLite schema inside the backup is newer than this app supports.
    NewerSchemaVersion {
        stored_schema_version: u32,
        stored_app_version: Option<String>,
        app_schema_version: u32,
        app_version: String,
    },
    /// Archive payload BLAKE3 digest is empty.
    MissingPayloadHash,
    /// One entry path escapes `<workspace>/.prometheon/` or is empty.
    UnsafeEntryPath { path: String },
    /// Two entries in the manifest declare the same relative path.
    DuplicateEntryPath { path: String },
    /// One entry is missing its BLAKE3 digest.
    MissingEntryHash { path: String },
    /// Declared `total_bytes` does not match the sum of entry sizes (or overflows `u64`).
    TotalBytesMismatch {
        declared_bytes: u64,
        computed_bytes: Option<u64>,
    },
    /// File count exceeds `u32::MAX`.
    FileCountOverflow,
}

impl fmt::Display for BackupValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidArchiveVersion { archive_version } => {
                write!(f, "invalid backup archive version {archive_version}")
            }
            Self::NewerArchiveVersion {
                archive_version,
                max_archive_version,
                stored_app_version,
                app_version,
            } => {
                write!(f, "backup archive version {archive_version}")?;
                if let Some(writer) = stored_app_version {
                    write!(f, " (written by Prometheon {writer})")?;
                }
                write!(
                    f,
                    " is newer than Prometheon {app_version} supports (archive version {max_archive_version})"
                )
            }
            Self::NewerSchemaVersion {
                stored_schema_version,
                stored_app_version,
                app_schema_version,
                app_version,
            } => {
                write!(f, "backup schema {stored_schema_version}")?;
                if let Some(writer) = stored_app_version {
                    write!(f, " (written by Prometheon {writer})")?;
                }
                write!(
                    f,
                    " is newer than Prometheon {app_version} supports (schema {app_schema_version})"
                )
            }
            Self::MissingPayloadHash => f.write_str("backup manifest is missing payload_blake3"),
            Self::UnsafeEntryPath { path } => {
                write!(f, "backup entry path '{path}' is not a safe relative path")
            }
            Self::DuplicateEntryPath { path } => {
                write!(f, "backup manifest contains duplicate entry path '{path}'")
            }
            Self::MissingEntryHash { path } => {
                write!(f, "backup entry '{path}' is missing blake3_hash")
            }
            Self::TotalBytesMismatch {
                declared_bytes,
                computed_bytes: Some(computed),
            } => write!(
                f,
                "backup total_bytes ({declared_bytes}) does not match entry sum ({computed})"
            ),
            Self::TotalBytesMismatch {
                declared_bytes,
                computed_bytes: None,
            } => write!(
                f,
                "backup entry sizes overflow u64 (declared total_bytes: {declared_bytes})"
            ),
            Self::FileCountOverflow => f.write_str("backup file count exceeds u32::MAX"),
        }
    }
}

impl std::error::Error for BackupValidationError {}

fn to_u32_count(count: usize) -> Result<u32, BackupValidationError> {
    u32::try_from(count).map_err(|_| BackupValidationError::FileCountOverflow)
}

/// Validates a backup archive manifest against the running app's supported archive/schema
/// versions without side effects and computes exact replacement counts for [`RestorePreview`].
pub fn validate_backup_manifest(
    manifest: &BackupArchiveManifest,
    target: &RestoreTargetContext,
) -> Result<RestorePreview, BackupValidationError> {
    if manifest.archive_version == 0 {
        return Err(BackupValidationError::InvalidArchiveVersion {
            archive_version: manifest.archive_version,
        });
    }
    if manifest.archive_version > target.max_archive_version {
        return Err(BackupValidationError::NewerArchiveVersion {
            archive_version: manifest.archive_version,
            max_archive_version: target.max_archive_version,
            stored_app_version: manifest.app_version.clone(),
            app_version: target.app_version.clone(),
        });
    }

    let header = StorageVersionHeader {
        schema_version: manifest.schema_version,
        app_version: manifest.app_version.clone(),
        extra: UnknownKeys::new(),
    };
    let needs_schema_upgrade = match evaluate_schema_compatibility(
        &header,
        target.app_schema_version,
        &target.app_version,
    ) {
        SchemaCompatibility::UpToDate { .. } => false,
        SchemaCompatibility::NeedsUpgrade { .. } => true,
        SchemaCompatibility::NewerUnsupported {
            stored_schema_version,
            stored_app_version,
            app_schema_version,
            app_version,
        } => {
            return Err(BackupValidationError::NewerSchemaVersion {
                stored_schema_version,
                stored_app_version,
                app_schema_version,
                app_version,
            });
        }
    };

    if manifest.payload_blake3.as_str().trim().is_empty() {
        return Err(BackupValidationError::MissingPayloadHash);
    }

    let mut manifest_paths = BTreeSet::new();
    let mut computed_bytes: u64 = 0;
    for entry in &manifest.entries {
        if !is_safe_relative_path(&entry.path) {
            return Err(BackupValidationError::UnsafeEntryPath {
                path: entry.path.clone(),
            });
        }
        if !manifest_paths.insert(entry.path.as_str()) {
            return Err(BackupValidationError::DuplicateEntryPath {
                path: entry.path.clone(),
            });
        }
        if entry.blake3_hash.as_str().trim().is_empty() {
            return Err(BackupValidationError::MissingEntryHash {
                path: entry.path.clone(),
            });
        }
        computed_bytes = computed_bytes.checked_add(entry.size_bytes).ok_or(
            BackupValidationError::TotalBytesMismatch {
                declared_bytes: manifest.total_bytes,
                computed_bytes: None,
            },
        )?;
    }

    if computed_bytes != manifest.total_bytes {
        return Err(BackupValidationError::TotalBytesMismatch {
            declared_bytes: manifest.total_bytes,
            computed_bytes: Some(computed_bytes),
        });
    }

    let current_paths: BTreeSet<&str> = target.current_files.iter().map(String::as_str).collect();
    let files_replaced = to_u32_count(manifest_paths.intersection(&current_paths).count())?;
    let files_added = to_u32_count(manifest_paths.difference(&current_paths).count())?;
    let files_removed = to_u32_count(current_paths.difference(&manifest_paths).count())?;

    Ok(RestorePreview {
        archive_version: manifest.archive_version,
        schema_version: manifest.schema_version,
        app_version: manifest.app_version.clone(),
        created_at_utc_ms: manifest.created_at_utc_ms,
        project_id: manifest.project_id.clone(),
        workspace_name: manifest.workspace_name.clone(),
        payload_blake3: manifest.payload_blake3.clone(),
        total_bytes: manifest.total_bytes,
        needs_schema_upgrade,
        creates_fallback_snapshot: true,
        replacements: RestoreReplacementCounts {
            replaced: target.current_counts,
            incoming: manifest.counts,
            files_replaced,
            files_added,
            files_removed,
        },
    })
}

/// Returns `true` when the opt-in daily backup schedule is enabled and at least 24 hours
/// ([`DAILY_BACKUP_INTERVAL_MS`]) have elapsed since the last backup (or no backup has run yet).
///
/// Always returns `false` when disabled (including [`DailyBackupSchedule::default`]) or when the
/// system clock is behind `last_backup_at_utc_ms`.
#[must_use]
pub fn is_daily_backup_due(schedule: &DailyBackupSchedule, now_utc_ms: i64) -> bool {
    if !schedule.enabled {
        return false;
    }
    let Some(last_utc_ms) = schedule.last_backup_at_utc_ms else {
        return true;
    };
    let elapsed_ms = i128::from(now_utc_ms) - i128::from(last_utc_ms);
    elapsed_ms >= i128::from(DAILY_BACKUP_INTERVAL_MS)
}

#[cfg(test)]
mod tests {
    use flow_contracts::{
        BACKUP_ARCHIVE_VERSION, BackupArchiveEntry, Blake3Hash, ProjectId, StorageUsageCategory,
    };

    use super::*;

    fn entry(path: &str, size_bytes: u64) -> BackupArchiveEntry {
        BackupArchiveEntry {
            path: path.to_owned(),
            category: StorageUsageCategory::Database,
            blake3_hash: Blake3Hash::new("abc123"),
            size_bytes,
        }
    }

    fn base_manifest() -> BackupArchiveManifest {
        BackupArchiveManifest {
            archive_version: BACKUP_ARCHIVE_VERSION,
            schema_version: 32,
            app_version: Some("0.4.0".into()),
            created_at_utc_ms: 1_700_000_000_000,
            project_id: Some(ProjectId::new("prj_demo")),
            workspace_name: Some("demo".into()),
            payload_blake3: Blake3Hash::new("payload_hash"),
            total_bytes: 300,
            counts: BackupContentCounts {
                sessions: 3,
                runs: 7,
                cards: 12,
                agents: 2,
                documents: 4,
                assets: 5,
            },
            entries: vec![
                entry("store.db", 200),
                entry("settings.json", 40),
                entry("documents/spec.md", 60),
            ],
            extra: UnknownKeys::new(),
        }
    }

    fn base_target() -> RestoreTargetContext {
        RestoreTargetContext {
            max_archive_version: BACKUP_ARCHIVE_VERSION,
            app_schema_version: 32,
            app_version: "0.4.0".into(),
            current_counts: BackupContentCounts {
                sessions: 5,
                runs: 11,
                cards: 19,
                agents: 3,
                documents: 2,
                assets: 9,
            },
            current_files: vec![
                "store.db".into(),
                "settings.json".into(),
                "settings.json".into(), // duplicate path deduplicated
                "assets/old.bin".into(),
                "documents/stale.md".into(),
            ],
        }
    }

    #[test]
    fn validate_backup_manifest_checks_versions_integrity_and_exact_replacements() {
        let target = base_target();
        let valid = base_manifest();
        let snapshot = valid.clone();
        let preview = validate_backup_manifest(&valid, &target);
        assert_eq!(valid, snapshot, "manifest validation must be side-effect free");
        assert_eq!(
            preview,
            Ok(RestorePreview {
                archive_version: BACKUP_ARCHIVE_VERSION,
                schema_version: 32,
                app_version: Some("0.4.0".into()),
                created_at_utc_ms: 1_700_000_000_000,
                project_id: Some(ProjectId::new("prj_demo")),
                workspace_name: Some("demo".into()),
                payload_blake3: Blake3Hash::new("payload_hash"),
                total_bytes: 300,
                needs_schema_upgrade: false,
                creates_fallback_snapshot: true,
                replacements: RestoreReplacementCounts {
                    replaced: target.current_counts,
                    incoming: valid.counts,
                    files_replaced: 2,
                    files_added: 1,
                    files_removed: 2,
                },
            })
        );

        let mut older_schema = base_manifest();
        older_schema.schema_version = 30;
        let older_preview = validate_backup_manifest(&older_schema, &target);
        assert!(matches!(
            older_preview,
            Ok(RestorePreview {
                needs_schema_upgrade: true,
                schema_version: 30,
                ..
            })
        ));

        let invalid_cases: Vec<(&str, BackupArchiveManifest, BackupValidationError)> = vec![
            (
                "archive_version_zero",
                BackupArchiveManifest {
                    archive_version: 0,
                    ..base_manifest()
                },
                BackupValidationError::InvalidArchiveVersion { archive_version: 0 },
            ),
            (
                "newer_archive_version",
                BackupArchiveManifest {
                    archive_version: BACKUP_ARCHIVE_VERSION + 1,
                    app_version: Some("0.9.0".into()),
                    ..base_manifest()
                },
                BackupValidationError::NewerArchiveVersion {
                    archive_version: BACKUP_ARCHIVE_VERSION + 1,
                    max_archive_version: BACKUP_ARCHIVE_VERSION,
                    stored_app_version: Some("0.9.0".into()),
                    app_version: "0.4.0".into(),
                },
            ),
            (
                "newer_schema_version",
                BackupArchiveManifest {
                    schema_version: 33,
                    app_version: Some("0.9.0".into()),
                    ..base_manifest()
                },
                BackupValidationError::NewerSchemaVersion {
                    stored_schema_version: 33,
                    stored_app_version: Some("0.9.0".into()),
                    app_schema_version: 32,
                    app_version: "0.4.0".into(),
                },
            ),
            (
                "missing_payload_hash",
                BackupArchiveManifest {
                    payload_blake3: Blake3Hash::new("   "),
                    ..base_manifest()
                },
                BackupValidationError::MissingPayloadHash,
            ),
            (
                "unsafe_entry_path",
                BackupArchiveManifest {
                    entries: vec![entry("../.env", 300)],
                    ..base_manifest()
                },
                BackupValidationError::UnsafeEntryPath {
                    path: "../.env".into(),
                },
            ),
            (
                "duplicate_entry_path",
                BackupArchiveManifest {
                    entries: vec![entry("store.db", 150), entry("store.db", 150)],
                    ..base_manifest()
                },
                BackupValidationError::DuplicateEntryPath {
                    path: "store.db".into(),
                },
            ),
            (
                "missing_entry_hash",
                BackupArchiveManifest {
                    entries: vec![BackupArchiveEntry {
                        blake3_hash: Blake3Hash::new(""),
                        ..entry("store.db", 300)
                    }],
                    ..base_manifest()
                },
                BackupValidationError::MissingEntryHash {
                    path: "store.db".into(),
                },
            ),
            (
                "total_bytes_mismatch",
                BackupArchiveManifest {
                    total_bytes: 999,
                    ..base_manifest()
                },
                BackupValidationError::TotalBytesMismatch {
                    declared_bytes: 999,
                    computed_bytes: Some(300),
                },
            ),
            (
                "total_bytes_overflow",
                BackupArchiveManifest {
                    entries: vec![entry("a", u64::MAX), entry("b", 1)],
                    total_bytes: u64::MAX,
                    ..base_manifest()
                },
                BackupValidationError::TotalBytesMismatch {
                    declared_bytes: u64::MAX,
                    computed_bytes: None,
                },
            ),
        ];
        for (name, manifest, expected) in invalid_cases {
            let before = manifest.clone();
            let err = validate_backup_manifest(&manifest, &target);
            assert_eq!(err, Err(expected), "{name}");
            assert_eq!(manifest, before, "{name} must not mutate manifest");
        }
    }

    #[test]
    fn daily_backup_due_enforces_default_off_and_24h_intervals() {
        let day = DAILY_BACKUP_INTERVAL_MS;
        let cases = [
            ("default_off", DailyBackupSchedule::default(), day * 10, false),
            (
                "disabled_with_old_backup",
                DailyBackupSchedule {
                    enabled: false,
                    last_backup_at_utc_ms: Some(0),
                },
                day * 10,
                false,
            ),
            (
                "enabled_never_backed_up_at_epoch",
                DailyBackupSchedule {
                    enabled: true,
                    last_backup_at_utc_ms: None,
                },
                0,
                true,
            ),
            (
                "enabled_never_backed_up_at_min_ts",
                DailyBackupSchedule {
                    enabled: true,
                    last_backup_at_utc_ms: None,
                },
                i64::MIN,
                true,
            ),
            (
                "exact_24h_boundary",
                DailyBackupSchedule {
                    enabled: true,
                    last_backup_at_utc_ms: Some(1_000_000),
                },
                1_000_000 + day,
                true,
            ),
            (
                "one_ms_before_24h",
                DailyBackupSchedule {
                    enabled: true,
                    last_backup_at_utc_ms: Some(1_000_000),
                },
                1_000_000 + day - 1,
                false,
            ),
            (
                "one_ms_after_24h",
                DailyBackupSchedule {
                    enabled: true,
                    last_backup_at_utc_ms: Some(1_000_000),
                },
                1_000_000 + day + 1,
                true,
            ),
            (
                "same_timestamp",
                DailyBackupSchedule {
                    enabled: true,
                    last_backup_at_utc_ms: Some(5_000),
                },
                5_000,
                false,
            ),
            (
                "clock_skew_backward",
                DailyBackupSchedule {
                    enabled: true,
                    last_backup_at_utc_ms: Some(5_000),
                },
                4_999,
                false,
            ),
            (
                "extreme_span_min_to_max",
                DailyBackupSchedule {
                    enabled: true,
                    last_backup_at_utc_ms: Some(i64::MIN),
                },
                i64::MAX,
                true,
            ),
            (
                "extreme_backward_max_to_min",
                DailyBackupSchedule {
                    enabled: true,
                    last_backup_at_utc_ms: Some(i64::MAX),
                },
                i64::MIN,
                false,
            ),
            (
                "near_max_exact_24h",
                DailyBackupSchedule {
                    enabled: true,
                    last_backup_at_utc_ms: Some(i64::MAX - day),
                },
                i64::MAX,
                true,
            ),
            (
                "near_max_one_ms_short",
                DailyBackupSchedule {
                    enabled: true,
                    last_backup_at_utc_ms: Some(i64::MAX - day + 1),
                },
                i64::MAX,
                false,
            ),
        ];

        for (name, schedule, now_utc_ms, expected) in cases {
            assert_eq!(is_daily_backup_due(&schedule, now_utc_ms), expected, "{name}");
        }
    }
}
