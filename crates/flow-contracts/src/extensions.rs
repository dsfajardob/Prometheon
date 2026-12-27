//! What every kind of extension shares (D-091): the core versions it was written for, whether
//! this core can use it and, for the data packs, the record of an install.
//!
//! An extension is anything installed that Prometheon did not write: a plugin, a language pack
//! and, next, a theme pack. Each lives in its own repository and is installed by the user from
//! a source they picked; the core finds it only where the install put it.
//!
//! Names: `Extension*` is for what any kind can use, plugins included. `Pack*` is for the data
//! packs only (a language pack, a theme pack): two or more files and never code, installed by
//! writing their checked content into `{FLOW_DATA_DIR}/<kind>/<id>/`.
//!
//! Kept per kind on purpose, with the same tags, codes and field names where they mean the
//! same: the manifest, the source, the preview, the install request, the report, the notice,
//! the refusal and the `*_refusal` field of the error envelope. A plain manifest per kind reads
//! better for an outside author than a shared head folded into each.
//!
//! Types only: no logic, no I/O. The pure checks live in `flow-engine` (`extension_pack`).

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::Blake3Hash;

/// The record the core writes beside an installed pack, whatever its kind.
pub const PACK_INSTALL_RECORD_FILE: &str = "install.json";
/// How every manifest file starts (`prometheon-plugin.json`, `prometheon-language.json`). No
/// other file of a pack may be named like this, in any letter case.
pub const PACK_RESERVED_FILE_PREFIX: &str = "prometheon-";
/// The most bytes of a pack's manifest file.
pub const PACK_MANIFEST_MAX_BYTES: usize = 16 * 1024;
/// The most characters of a manifest text field (name, author, version, homepage, license).
pub const PACK_MANIFEST_TEXT_MAX_CHARS: usize = 200;
/// The most characters of a pack file's name, its extension included.
pub const PACK_FILE_NAME_MAX_CHARS: usize = 64;

/// The core versions an extension was written for, as `MAJOR.MINOR.PATCH`, both ends included.
///
/// A core older than `min` refuses it: it may rest on a newer format. A core newer than `max`
/// still uses it and says it is outdated.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ExtensionCoreRange {
    pub min: String,
    /// The newest core the author checked it against; no upper end when missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<String>,
}

/// Whether this core can use an extension. Four states and no more: what a kind finds wrong
/// inside its own content (a key it does not know, a contract it does not read) goes in that
/// kind's report.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ExtensionCompatibility {
    Compatible,
    /// Written for an older core: it works, and what the core added since is not covered.
    Outdated {
        core: String,
        max: String,
    },
    /// Written for a newer core: it is listed and cannot be chosen.
    NeedsNewerCore {
        core: String,
        min: String,
    },
    /// A format this core does not read: it is listed and cannot be chosen.
    UnsupportedSchemaVersion {
        schema_version: u32,
    },
}

/// `install.json`, written by the core beside an installed pack. A kind that keeps more (a
/// theme's consent to its raw CSS) adds it beside this record, never inside it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PackInstallRecord {
    #[specta(type = specta_typescript::Number)]
    pub installed_at_utc_ms: i64,
    /// The hash of the notice the user confirmed.
    pub confirmed_notice_hash: Blake3Hash,
    /// The hash of the pack's content as the core wrote it; each kind says what it covers. A
    /// read that finds another hash knows the files were changed by hand.
    pub content_hash: Blake3Hash,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn round_trip<T: Serialize + for<'de> Deserialize<'de>>(input: &Value) -> Option<Value> {
        let parsed: T = serde_json::from_value(input.clone()).ok()?;
        serde_json::to_value(parsed).ok()
    }

    #[test]
    fn the_shared_shapes_round_trip() {
        let range = json!({ "min": "0.1.0", "max": "0.2.0" });
        assert_eq!(round_trip::<ExtensionCoreRange>(&range), Some(range));
        for state in [
            json!({ "status": "compatible" }),
            json!({ "status": "outdated", "core": "0.3.0", "max": "0.2.0" }),
            json!({ "status": "needs_newer_core", "core": "0.1.0", "min": "0.2.0" }),
            json!({ "status": "unsupported_schema_version", "schema_version": 2 }),
        ] {
            assert_eq!(round_trip::<ExtensionCompatibility>(&state), Some(state));
        }
        let record =
            json!({ "installed_at_utc_ms": 1, "confirmed_notice_hash": "h", "content_hash": "c" });
        assert_eq!(round_trip::<PackInstallRecord>(&record), Some(record));
    }
}
