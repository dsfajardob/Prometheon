//! The user's app settings: `{data_dir}/settings.json`.
//!
//! Configuration only (hard constraints 2 and 8): no credential field, and nothing an agent
//! produced. Every field is optional, so an older file and a file with keys this version does not
//! know both load.

use std::{num::NonZeroU32, path::PathBuf};

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::HarnessId;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AppSettings {
    /// The harness that plans and coordinates when a flow does not name one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_orchestrator_harness: Option<HarnessId>,
    /// The folder under which the folder picker proposes new workspaces. The user's own folder:
    /// the app writes nothing there by itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_root: Option<PathBuf>,
    /// How many cards run at once when a flow does not say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_max_parallel_cards: Option<NonZeroU32>,
    /// A folder of skills the user keeps on this computer, read in place.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill_library_path: Option<PathBuf>,
    /// The check command for code outputs kept from older settings files. Empty by default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub legacy_code_check_command: Option<String>,
    /// The address of a model server the user runs on their own (an OpenAI-compatible
    /// `http(s)://host:port/v1`). An address only: no key is stored for it, ever.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_model_server_url: Option<String>,
}
