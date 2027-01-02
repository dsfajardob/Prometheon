//! The examples people can try from inside the app (`examples/<id>/` in the repository).
//!
//! The daemon carries each example in its own binary: `example.json` (the manifest below), the
//! starting project and its later commits. `GET /api/examples` lists them; `POST
//! /api/examples/{id}/copy` answers what it would write and, with `confirm: true`, writes one new
//! folder the person chose, makes it a Git repository and registers it as a project.

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{FlowId, HarnessId, Project};

/// The one schema version of `examples/<id>/example.json` this build reads.
pub const EXAMPLE_SCHEMA_VERSION: u32 = 1;

/// `examples/<id>/example.json`: one example's entry in the list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExampleManifestFile {
    pub schema_version: u32,
    /// Equals the example's folder name, `[a-z0-9-]{1,40}`.
    pub id: String,
    pub sort_index: u32,
    /// Without an "Example:" prefix: the list it is shown in says so.
    pub name: String,
    pub pitch: String,
    /// At most three short phrases.
    #[serde(default)]
    pub shows: Vec<String>,
    /// The shipped flow template the example runs.
    pub flow_id: FlowId,
    pub needs: ExampleNeeds,
    pub minutes: ExampleMinutes,
    /// What the New session form is filled with.
    pub brief: String,
    /// Becomes the check command of the new project's folder when set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check_command: Option<String>,
}

/// What an example needs on the computer.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExampleNeeds {
    /// The CLIs its agents run on.
    pub clis: Vec<HarnessId>,
    /// Programs its Code nodes start (`python3`), in plain words.
    #[serde(default)]
    pub programs: Vec<String>,
    #[serde(default)]
    pub internet: bool,
    /// Programs that must be installed and that no Code node runner finds by itself.
    #[serde(default)]
    pub apps: Vec<ExampleAppNeed>,
}

/// How to look for an installed program, as data: the variable, the command on `PATH`, then
/// the usual places, in that order. Looking never starts it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExampleAppNeed {
    /// What the person reads ("needs Blender").
    pub name: String,
    /// An environment variable NAME whose value is the program's path; never a value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env: Option<String>,
    /// The program's file name on `PATH`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// At most 12 absolute paths; `~/` is the home folder, one `*` stands for a folder name.
    #[serde(default)]
    pub paths: Vec<String>,
}

/// How long a run usually takes and the cap it never passes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExampleMinutes {
    pub usual: u32,
    pub cap: u32,
}

/// One example in `GET /api/examples`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ExampleSummary {
    pub id: String,
    pub name: String,
    pub pitch: String,
    pub shows: Vec<String>,
    pub flow_id: FlowId,
    pub needs_clis: Vec<HarnessId>,
    pub needs_programs: Vec<String>,
    pub needs_internet: bool,
    /// The names of the programs of `needs.apps` ("Blender").
    pub needs_apps: Vec<String>,
    /// Those of `needs_apps` not found right now, by looking only.
    pub missing_apps: Vec<ExampleMissingApp>,
    pub usual_minutes: u32,
    pub cap_minutes: u32,
    pub brief: String,
    /// How many files a copy writes.
    pub file_count: u32,
    /// How many commits a copy makes ("Start" and the example's later ones).
    pub commit_count: u32,
    pub sort_index: u32,
}

/// A program an example needs that was not found, and the variable that can say where it is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ExampleMissingApp {
    pub name: String,
    /// The NAME of the variable the person can set to the program's path; never a value.
    pub env: Option<String>,
}

/// `GET /api/examples`: sorted by `sort_index`, then `id`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ExamplesResponse {
    pub examples: Vec<ExampleSummary>,
}

/// `POST /api/examples/{id}/copy`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct CopyExampleRequest {
    /// An existing folder, as an absolute path; the example gets a new folder inside it.
    pub parent_path: String,
    /// One safe folder name; the example's id when left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder_name: Option<String>,
    /// `false` answers what would be written and writes nothing.
    #[serde(default)]
    pub confirm: bool,
}

/// What a copy wrote, or with `written: false` what it would write.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct CopyExampleResponse {
    /// The new folder.
    pub root_path: String,
    /// The files, relative to `root_path`, sorted.
    pub files: Vec<String>,
    pub commit_count: u32,
    pub written: bool,
    /// The registered project once written.
    pub project: Option<Project>,
    pub flow_id: FlowId,
    pub brief: String,
}
