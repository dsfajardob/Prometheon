//! Pure backup manifest validation, restore preview replacement counting, and daily backup
//! schedule rules. No I/O here; the daemon reads files and applies these decisions.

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
    pub max_archive_version: u32,
    pub app_schema_version: u32,
    pub app_version: String,
    pub current_counts: BackupContentCounts,
    pub current_files: Vec<String>,
}

/// Reasons a backup archive manifest is rejected before any restore I/O begins.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BackupValidationError {
    InvalidArchiveVersion {
        archive_version: u32,
    },
    NewerArchiveVersion {
        archive_version: u32,
        max_archive_version: u32,
        stored_app_version: Option<String>,
        app_version: String,
    },
    NewerSchemaVersion {
        stored_schema_version: u32,
        stored_app_version: Option<String>,
        app_schema_version: u32,
        app_version: String,
    },
    InvalidPayloadHash,
    UnsafeEntryPath {
        path: String,
    },
    DuplicateEntryPath {
        path: String,
    },
    InvalidEntryHash {
        path: String,
    },
    TotalBytesMismatch {
        declared_bytes: u64,
        computed_bytes: Option<u64>,
    },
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
            } => write!(
                f,
                "backup archive version {archive_version}{} is newer than Prometheon {app_version} supports (archive version {max_archive_version})",
                stored_app_version
                    .as_deref()
                    .map(|v| format!(" (written by Prometheon {v})"))
                    .unwrap_or_default()
            ),
            Self::NewerSchemaVersion {
                stored_schema_version,
                stored_app_version,
                app_schema_version,
                app_version,
            } => write!(
                f,
                "backup schema {stored_schema_version}{} is newer than Prometheon {app_version} supports (schema {app_schema_version})",
                stored_app_version
                    .as_deref()
                    .map(|v| format!(" (written by Prometheon {v})"))
                    .unwrap_or_default()
            ),
            Self::InvalidPayloadHash => {
                f.write_str("backup manifest payload_blake3 must be 64 lowercase hex characters")
            }
            Self::UnsafeEntryPath { path } => {
                write!(f, "backup entry path '{path}' is not a safe relative path")
            }
            Self::DuplicateEntryPath { path } => {
                write!(f, "backup manifest contains duplicate entry path '{path}'")
            }
            Self::InvalidEntryHash { path } => write!(
                f,
                "backup entry '{path}' blake3_hash must be 64 lowercase hex characters"
            ),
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

    if !is_valid_blake3_hex(manifest.payload_blake3.as_str()) {
        return Err(BackupValidationError::InvalidPayloadHash);
    }

    let mut manifest_paths = BTreeSet::new();
    let mut computed_bytes: u64 = 0;
    for entry in &manifest.entries {
        if !is_canonical_archive_path(&entry.path) {
            return Err(BackupValidationError::UnsafeEntryPath {
                path: entry.path.clone(),
            });
        }
        if !manifest_paths.insert(entry.path.as_str()) {
            return Err(BackupValidationError::DuplicateEntryPath {
                path: entry.path.clone(),
            });
        }
        if !is_valid_blake3_hex(entry.blake3_hash.as_str()) {
            return Err(BackupValidationError::InvalidEntryHash {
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
            files_replaced: to_u32_count(manifest_paths.intersection(&current_paths).count())?,
            files_added: to_u32_count(manifest_paths.difference(&current_paths).count())?,
            files_removed: to_u32_count(current_paths.difference(&manifest_paths).count())?,
        },
    })
}

fn is_valid_blake3_hex(raw: &str) -> bool {
    raw.len() == 64 && raw.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn is_canonical_archive_path(path: &str) -> bool {
    is_safe_relative_path(path)
        && path == path.trim()
        && !path.contains('\\')
        && !path.split('/').any(|seg| seg.is_empty() || seg == ".")
}

/// Returns `true` when the opt-in daily backup schedule is enabled and at least 24 hours
/// ([`DAILY_BACKUP_INTERVAL_MS`]) have elapsed since the last backup (or no backup has run yet).
#[must_use]
pub fn is_daily_backup_due(schedule: &DailyBackupSchedule, now_utc_ms: i64) -> bool {
    if !schedule.enabled {
        return false;
    }
    let Some(last_utc_ms) = schedule.last_backup_at_utc_ms else {
        return true;
    };
    i128::from(now_utc_ms) - i128::from(last_utc_ms) >= i128::from(DAILY_BACKUP_INTERVAL_MS)
}

#[cfg(test)]
mod tests {
    use flow_contracts::{
        BACKUP_ARCHIVE_VERSION, BackupArchiveEntry, Blake3Hash, ProjectId, StorageUsageCategory,
    };

    use super::*;

    const VALID_ENTRY_HASH: &str =
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const VALID_PAYLOAD_HASH: &str =
        "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    fn entry(path: &str, size_bytes: u64) -> BackupArchiveEntry {
        BackupArchiveEntry {
            path: path.to_owned(),
            category: StorageUsageCategory::Database,
            blake3_hash: Blake3Hash::new(VALID_ENTRY_HASH),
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
            payload_blake3: Blake3Hash::new(VALID_PAYLOAD_HASH),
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

    #[test]
    fn validate_backup_manifest_checks_versions_integrity_and_exact_replacements() {
        let target = RestoreTargetContext {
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
                "settings.json".into(),
                "assets/old.bin".into(),
                "documents/stale.md".into(),
            ],
        };
        let valid = base_manifest();
        let before = valid.clone();
        let ok = validate_backup_manifest(&valid, &target);
        assert_eq!(valid, before);
        assert_eq!(
            ok.as_ref().map(|p| (
                p.needs_schema_upgrade,
                p.creates_fallback_snapshot,
                p.replacements
            )),
            Ok((
                false,
                true,
                RestoreReplacementCounts {
                    replaced: target.current_counts,
                    incoming: valid.counts,
                    files_replaced: 2,
                    files_added: 1,
                    files_removed: 2,
                },
            ))
        );
        let older = BackupArchiveManifest {
            schema_version: 30,
            ..base_manifest()
        };
        assert!(matches!(
            validate_backup_manifest(&older, &target),
            Ok(RestorePreview {
                needs_schema_upgrade: true,
                schema_version: 30,
                ..
            })
        ));

        let with = |f: fn(&mut BackupArchiveManifest)| {
            let mut m = base_manifest();
            f(&mut m);
            m
        };
        let invalid = [
            (
                "v0",
                with(|m| m.archive_version = 0),
                BackupValidationError::InvalidArchiveVersion { archive_version: 0 },
            ),
            (
                "newer_archive",
                with(|m| {
                    m.archive_version = 2;
                    m.app_version = Some("0.9.0".into());
                }),
                BackupValidationError::NewerArchiveVersion {
                    archive_version: 2,
                    max_archive_version: 1,
                    stored_app_version: Some("0.9.0".into()),
                    app_version: "0.4.0".into(),
                },
            ),
            (
                "newer_schema",
                with(|m| {
                    m.schema_version = 33;
                    m.app_version = Some("0.9.0".into());
                }),
                BackupValidationError::NewerSchemaVersion {
                    stored_schema_version: 33,
                    stored_app_version: Some("0.9.0".into()),
                    app_schema_version: 32,
                    app_version: "0.4.0".into(),
                },
            ),
            (
                "empty_payload_hash",
                with(|m| m.payload_blake3 = Blake3Hash::new("  ")),
                BackupValidationError::InvalidPayloadHash,
            ),
            (
                "short_payload_hash",
                with(|m| m.payload_blake3 = Blake3Hash::new("abc123")),
                BackupValidationError::InvalidPayloadHash,
            ),
            (
                "upper_payload_hash",
                with(|m| {
                    m.payload_blake3 = Blake3Hash::new(
                        "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB",
                    )
                }),
                BackupValidationError::InvalidPayloadHash,
            ),
            (
                "unsafe_path",
                with(|m| m.entries = vec![entry("../.env", 300)]),
                BackupValidationError::UnsafeEntryPath {
                    path: "../.env".into(),
                },
            ),
            (
                "dot_prefix_path",
                with(|m| m.entries = vec![entry("./store.db", 300)]),
                BackupValidationError::UnsafeEntryPath {
                    path: "./store.db".into(),
                },
            ),
            (
                "trailing_space_path",
                with(|m| m.entries = vec![entry("store.db ", 300)]),
                BackupValidationError::UnsafeEntryPath {
                    path: "store.db ".into(),
                },
            ),
            (
                "backslash_path",
                with(|m| m.entries = vec![entry("dir\\a", 300)]),
                BackupValidationError::UnsafeEntryPath {
                    path: "dir\\a".into(),
                },
            ),
            (
                "double_slash_path",
                with(|m| m.entries = vec![entry("dir//a", 300)]),
                BackupValidationError::UnsafeEntryPath {
                    path: "dir//a".into(),
                },
            ),
            (
                "dup_path",
                with(|m| m.entries = vec![entry("store.db", 150), entry("store.db", 150)]),
                BackupValidationError::DuplicateEntryPath {
                    path: "store.db".into(),
                },
            ),
            (
                "empty_entry_hash",
                with(|m| {
                    m.entries = vec![BackupArchiveEntry {
                        blake3_hash: Blake3Hash::new(""),
                        ..entry("store.db", 300)
                    }]
                }),
                BackupValidationError::InvalidEntryHash {
                    path: "store.db".into(),
                },
            ),
            (
                "nonhex_entry_hash",
                with(|m| {
                    m.entries = vec![BackupArchiveEntry {
                        blake3_hash: Blake3Hash::new(
                            "zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz",
                        ),
                        ..entry("store.db", 300)
                    }]
                }),
                BackupValidationError::InvalidEntryHash {
                    path: "store.db".into(),
                },
            ),
            (
                "bytes_mismatch",
                with(|m| m.total_bytes = 999),
                BackupValidationError::TotalBytesMismatch {
                    declared_bytes: 999,
                    computed_bytes: Some(300),
                },
            ),
            (
                "bytes_overflow",
                with(|m| {
                    m.entries = vec![entry("a", u64::MAX), entry("b", 1)];
                    m.total_bytes = u64::MAX;
                }),
                BackupValidationError::TotalBytesMismatch {
                    declared_bytes: u64::MAX,
                    computed_bytes: None,
                },
            ),
        ];
        for (name, manifest, expected) in invalid {
            let snap = manifest.clone();
            assert_eq!(
                validate_backup_manifest(&manifest, &target),
                Err(expected),
                "{name}"
            );
            assert_eq!(manifest, snap, "{name}");
        }
    }

    #[test]
    fn daily_backup_due_enforces_default_off_and_24h_intervals() {
        let day = DAILY_BACKUP_INTERVAL_MS;
        let sched = |enabled, last_backup_at_utc_ms| DailyBackupSchedule {
            enabled,
            last_backup_at_utc_ms,
        };
        let cases = [
            (
                "default_off",
                DailyBackupSchedule::default(),
                day * 10,
                false,
            ),
            ("disabled_old", sched(false, Some(0)), day * 10, false),
            ("first_at_epoch", sched(true, None), 0, true),
            ("first_at_min", sched(true, None), i64::MIN, true),
            (
                "exact_24h",
                sched(true, Some(1_000_000)),
                1_000_000 + day,
                true,
            ),
            (
                "minus_1ms",
                sched(true, Some(1_000_000)),
                1_000_000 + day - 1,
                false,
            ),
            (
                "plus_1ms",
                sched(true, Some(1_000_000)),
                1_000_000 + day + 1,
                true,
            ),
            ("same_ts", sched(true, Some(5_000)), 5_000, false),
            ("clock_backward", sched(true, Some(5_000)), 4_999, false),
            ("min_to_max", sched(true, Some(i64::MIN)), i64::MAX, true),
            ("max_to_min", sched(true, Some(i64::MAX)), i64::MIN, false),
            (
                "near_max_due",
                sched(true, Some(i64::MAX - day)),
                i64::MAX,
                true,
            ),
            (
                "near_max_short",
                sched(true, Some(i64::MAX - day + 1)),
                i64::MAX,
                false,
            ),
        ];
        for (name, schedule, now_utc_ms, expected) in cases {
            assert_eq!(
                is_daily_backup_due(&schedule, now_utc_ms),
                expected,
                "{name}"
            );
        }
    }
}
