//! Pure storage compatibility rules: whether a stored schema can be read and written by this app,
//! how a user's JSON lies over shipped defaults, and which pre-migration backups to prune.
//!
//! No I/O here; the daemon reads the files and databases and acts on these decisions.

use std::fmt;

use flow_contracts::StorageVersionHeader;
use serde_json::Value;

/// How many pre-migration backups are kept per store.
pub const PRE_MIGRATION_BACKUPS_KEPT: usize = 5;

/// How a stored schema relates to the schema this app knows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SchemaCompatibility {
    /// Same schema: read and write as is.
    UpToDate { schema_version: u32 },
    /// Older schema: back up, then upgrade on the next write open.
    NeedsUpgrade {
        stored_schema_version: u32,
        app_schema_version: u32,
    },
    /// Newer schema than this app knows: read-only, never written.
    NewerUnsupported {
        stored_schema_version: u32,
        /// The app version that wrote it, when the store recorded one.
        stored_app_version: Option<String>,
        app_schema_version: u32,
        app_version: String,
    },
}

impl fmt::Display for SchemaCompatibility {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UpToDate { schema_version } => write!(f, "schema {schema_version} is current"),
            Self::NeedsUpgrade {
                stored_schema_version,
                app_schema_version,
            } => write!(
                f,
                "schema {stored_schema_version} will be upgraded to {app_schema_version}"
            ),
            Self::NewerUnsupported {
                stored_schema_version,
                stored_app_version,
                app_schema_version,
                app_version,
            } => {
                write!(f, "schema {stored_schema_version}")?;
                if let Some(writer) = stored_app_version {
                    write!(f, " (written by Prometheon {writer})")?;
                }
                write!(
                    f,
                    " is newer than Prometheon {app_version} supports (schema {app_schema_version}); \
                     it is opened read-only"
                )
            }
        }
    }
}

/// Compares what wrote a store with the schema and version of this app.
#[must_use]
pub fn evaluate_schema_compatibility(
    stored: &StorageVersionHeader,
    app_schema_version: u32,
    app_version: &str,
) -> SchemaCompatibility {
    let stored_schema_version = stored.schema_version;
    match stored_schema_version.cmp(&app_schema_version) {
        std::cmp::Ordering::Equal => SchemaCompatibility::UpToDate {
            schema_version: stored_schema_version,
        },
        std::cmp::Ordering::Less => SchemaCompatibility::NeedsUpgrade {
            stored_schema_version,
            app_schema_version,
        },
        std::cmp::Ordering::Greater => SchemaCompatibility::NewerUnsupported {
            stored_schema_version,
            stored_app_version: stored.app_version.clone(),
            app_schema_version,
            app_version: app_version.to_owned(),
        },
    }
}

/// Lays `user` over `defaults` key by key: where both hold an object at the same key the two are
/// merged again, otherwise the user's value wins (arrays and scalars are replaced whole). Keys only
/// the user has (a newer version's keys) are kept, and keys only the defaults have (new shipped
/// defaults) are added.
#[must_use]
pub fn overlay_json_value(defaults: &Value, user: &Value) -> Value {
    let (Value::Object(base), Value::Object(top)) = (defaults, user) else {
        return user.clone();
    };
    let mut merged = base.clone();
    for (key, value) in top {
        let next = match base.get(key) {
            Some(default) => overlay_json_value(default, value),
            None => value.clone(),
        };
        merged.insert(key.clone(), next);
    }
    Value::Object(merged)
}

/// A pre-migration backup found beside a store.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreMigrationBackup {
    pub file_name: String,
    pub created_at_ms: u64,
}

/// The backups to delete so that only the [`PRE_MIGRATION_BACKUPS_KEPT`] newest remain, oldest
/// first. Equal times are ordered by file name, so the answer never depends on input order.
#[must_use]
pub fn select_backups_to_prune(backups: &[PreMigrationBackup]) -> Vec<String> {
    let mut newest_first: Vec<&PreMigrationBackup> = backups.iter().collect();
    newest_first.sort_by(|a, b| {
        b.created_at_ms
            .cmp(&a.created_at_ms)
            .then_with(|| b.file_name.cmp(&a.file_name))
    });
    newest_first
        .into_iter()
        .skip(PRE_MIGRATION_BACKUPS_KEPT)
        .rev()
        .map(|backup| backup.file_name.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn header(schema_version: u32, app_version: Option<&str>) -> StorageVersionHeader {
        StorageVersionHeader {
            schema_version,
            app_version: app_version.map(str::to_owned),
            extra: [("future".to_owned(), json!(1))].into_iter().collect(),
        }
    }

    #[test]
    fn schema_compatibility_names_stored_schema_and_app_version() {
        let newer = SchemaCompatibility::NewerUnsupported {
            stored_schema_version: 4,
            stored_app_version: Some("0.9.0".into()),
            app_schema_version: 3,
            app_version: "0.4.0".into(),
        };
        let cases = [
            (
                header(3, None),
                SchemaCompatibility::UpToDate { schema_version: 3 },
            ),
            (
                header(0, None),
                SchemaCompatibility::NeedsUpgrade {
                    stored_schema_version: 0,
                    app_schema_version: 3,
                },
            ),
            (header(4, Some("0.9.0")), newer),
        ];
        for (stored, expected) in cases {
            let before = stored.clone();
            assert_eq!(evaluate_schema_compatibility(&stored, 3, "0.4.0"), expected);
            assert_eq!(stored, before);
        }
        let message =
            evaluate_schema_compatibility(&header(4, Some("0.9.0")), 3, "0.4.0").to_string();
        for part in ["schema 4", "0.9.0", "0.4.0", "schema 3", "read-only"] {
            assert!(message.contains(part), "{message}");
        }
    }

    #[test]
    fn overlay_merges_key_by_key_keeping_unknown_and_new_keys() {
        let cases = [
            (
                json!({ "a": 1, "nested": { "x": 1, "y": 2 }, "list": [1, 2], "new": true }),
                json!({ "a": 5, "nested": { "y": 9, "future": "z" }, "list": [3], "unknown": {} }),
                json!({
                    "a": 5, "nested": { "x": 1, "y": 9, "future": "z" },
                    "list": [3], "new": true, "unknown": {}
                }),
            ),
            (
                json!({ "a": { "b": 1 } }),
                json!({ "a": 2 }),
                json!({ "a": 2 }),
            ),
            (
                json!({ "a": 1 }),
                json!({ "a": null }),
                json!({ "a": null }),
            ),
            (json!({ "a": 1 }), json!({}), json!({ "a": 1 })),
            (json!({ "a": 1 }), json!([1]), json!([1])),
        ];
        for (defaults, user, expected) in cases {
            assert_eq!(overlay_json_value(&defaults, &user), expected, "{user}");
        }
    }

    #[test]
    fn prune_keeps_the_five_newest_backups_deterministically() {
        let backup = |name: &str, at: u64| PreMigrationBackup {
            file_name: name.to_owned(),
            created_at_ms: at,
        };
        let six: Vec<_> = (1..=6).map(|i| backup(&format!("b{i}"), i)).collect();
        let cases: [(Vec<PreMigrationBackup>, Vec<&str>); 6] = [
            (vec![], vec![]),
            (six[..4].to_vec(), vec![]),
            (six[..5].to_vec(), vec![]),
            (six.clone(), vec!["b1"]),
            (
                six.iter().rev().cloned().chain([backup("b0", 0)]).collect(),
                vec!["b0", "b1"],
            ),
            (
                ["e", "a", "c", "f", "b", "d"]
                    .map(|n| backup(n, 7))
                    .to_vec(),
                vec!["a"],
            ),
        ];
        for (backups, expected) in cases {
            assert_eq!(select_backups_to_prune(&backups), expected, "{backups:?}");
        }
    }
}
