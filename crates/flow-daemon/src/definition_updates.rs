//! Newer shipped definitions (TEAM-02): a user copy of a shipped flow template or a global agent
//! is offered the shipped version when that one's `definition_version` is higher
//! ([`definition_update_available`]). Worked out when read: nothing about an offer is stored, and
//! reading it writes nothing, takes no lock and starts no process.

use std::{
    collections::HashMap,
    num::NonZeroU32,
    path::{Path, PathBuf},
};

use axum::{Json, Router, extract::State, routing::get};
use flow_contracts::{
    DefinitionUpdate, DefinitionUpdates, definition_update_available, definition_version_to_write,
};

use crate::{
    definitions::{
        json_stem, load_agent_definition_entries_from, load_flow_definition_entries_from,
    },
    flow_configs::{FLOW_TEMPLATES_SUBDIR, stored_definition_version},
    routes::AppState,
};

/// The two kinds of shipped definition a user copy can follow.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShippedKind {
    FlowTemplates,
    Agents,
}

impl ShippedKind {
    fn shipped_entries(self, root: Option<&Path>) -> Vec<(String, String)> {
        match self {
            Self::FlowTemplates => load_flow_definition_entries_from(root),
            Self::Agents => load_agent_definition_entries_from(root),
        }
    }

    /// Where the user's copies live under the data folder.
    fn user_dir(self, data_dir: &Path) -> PathBuf {
        match self {
            Self::FlowTemplates => data_dir.join(FLOW_TEMPLATES_SUBDIR),
            Self::Agents => data_dir.join("agents"),
        }
    }
}

/// The `definition_version` of a definition file's text: `None` when the text is not a JSON
/// object or its version is not valid (such a file is skipped), `Some(None)` when it has none.
fn file_version(text: &str) -> Option<Option<NonZeroU32>> {
    let mut value: serde_json::Value = serde_json::from_str(text).ok()?;
    let version = value.as_object_mut()?.remove("definition_version");
    flow_contracts::deserialize_definition_version(version.unwrap_or_default()).ok()
}

/// The text of the shipped definition `id` of `kind` (from `root`, or the daemon's own
/// definitions when `None`), if there is one.
pub(crate) fn shipped_definition(
    kind: ShippedKind,
    id: &str,
    root: Option<&Path>,
) -> Option<String> {
    (kind.shipped_entries(root).into_iter())
        .find(|(name, _)| json_stem(name) == Some(id))
        .map(|(_, body)| body)
}

/// The `definition_version` of the shipped definition `id` of `kind` (from `root`, or the
/// daemon's own definitions when `None`). None when there is no such definition or it has no
/// version.
fn shipped_definition_version(
    kind: ShippedKind,
    id: &str,
    root: Option<&Path>,
) -> Option<NonZeroU32> {
    shipped_definition(kind, id, root)
        .and_then(|body| file_version(&body))
        .flatten()
}

/// The `definition_version` a write of the definition `id` of `kind` carries
/// ([`definition_version_to_write`]): `incoming` if the write brings one, else the version of the
/// stored file `stored_text` (None when there is no file), none included, else, for a first copy,
/// the shipped one (from `root`, or the daemon's own definitions when `None`). Not for a restore,
/// which writes the restored revision's own version.
pub fn version_to_write(
    kind: ShippedKind,
    id: &str,
    incoming: Option<NonZeroU32>,
    stored_text: Option<&str>,
    root: Option<&Path>,
) -> Option<NonZeroU32> {
    let stored = stored_text.map(|text| stored_definition_version(Some(text)));
    let first_copy = incoming.is_none() && stored.is_none();
    let shipped = first_copy.then(|| shipped_definition_version(kind, id, root));
    definition_version_to_write(incoming, stored, shipped.flatten())
}

/// The version the daemon's own shipped definition `id` of `kind` offers a user copy at
/// `installed`, if it is higher: the `update_available_version` of the copy's document.
pub(crate) fn offered_version(
    kind: ShippedKind,
    id: &str,
    installed: Option<NonZeroU32>,
) -> Option<NonZeroU32> {
    definition_update_available(installed, shipped_definition_version(kind, id, None))
}

/// The user copies of `kind` in `data_dir` whose shipped definition is newer, sorted by id. A
/// file that does not parse is skipped.
fn updates_of(kind: ShippedKind, data_dir: &Path, root: Option<&Path>) -> Vec<DefinitionUpdate> {
    let shipped: HashMap<String, Option<NonZeroU32>> = (kind.shipped_entries(root).into_iter())
        .filter_map(|(name, body)| Some((json_stem(&name)?.to_owned(), file_version(&body)?)))
        .collect();
    let Ok(entries) = std::fs::read_dir(kind.user_dir(data_dir)) else {
        return Vec::new();
    };
    let mut updates: Vec<DefinitionUpdate> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let id = json_stem(name.to_str()?)?.to_owned();
            let shipped_version = *shipped.get(&id)?;
            let installed = file_version(&std::fs::read_to_string(entry.path()).ok()?)?;
            let available_version = definition_update_available(installed, shipped_version)?;
            Some(DefinitionUpdate {
                id,
                installed_version: installed.unwrap_or(NonZeroU32::MIN),
                available_version,
            })
        })
        .collect();
    updates.sort_by(|a, b| a.id.cmp(&b.id));
    updates
}

/// The flow templates in `{data_dir}/flow-templates/` and the user agent files in
/// `{data_dir}/agents/` that a newer shipped definition (from `custom_definitions_root`, or the
/// daemon's own definitions when `None`) is offered for. Reads files only.
pub async fn definition_updates(
    data_dir: &Path,
    custom_definitions_root: Option<&Path>,
) -> DefinitionUpdates {
    let (data_dir, root) = (
        data_dir.to_path_buf(),
        custom_definitions_root.map(Path::to_path_buf),
    );
    let read = tokio::task::spawn_blocking(move || DefinitionUpdates {
        flow_templates: updates_of(ShippedKind::FlowTemplates, &data_dir, root.as_deref()),
        agents: updates_of(ShippedKind::Agents, &data_dir, root.as_deref()),
    });
    read.await.unwrap_or_else(|err| {
        tracing::warn!(error = %err, "failed to read the definition updates");
        DefinitionUpdates::default()
    })
}

/// `GET /api/definition-updates`.
pub fn definition_updates_router() -> Router<AppState> {
    Router::new().route("/definition-updates", get(get_definition_updates))
}

async fn get_definition_updates(State(state): State<AppState>) -> Json<DefinitionUpdates> {
    Json(definition_updates(&state.data_dir, None).await)
}
