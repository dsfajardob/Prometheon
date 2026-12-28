use std::{
    collections::{BTreeMap, HashMap},
    fmt,
    num::NonZeroU32,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

use crate::{
    AssetWorkerConfig, Blake3Hash, CommitAuthorMode, ContextMode, CustomAgentContractInput,
    CustomAgentContractOutput, DeliveryPolicy, DiffFileStatus, EffortId, FolderAssetRules,
    HarnessId, LibraryItemId, NodeId, OutputFinding, SessionId, SessionStatus, StructuredCardDraft,
    YoloConfig,
};
use serde::{Deserialize, Serialize};
use specta::Type;

// ─── CONSTANTS ──────────────────────────────────────────────────────────────

pub const DEFAULT_CORE_INSTRUCTION: &str =
    "## Global rules\n\n## Architecture guidelines\n\n## Working with the folders\n";

const CROCKFORD_BASE32: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

// ─── PREFIXED ULID & TIMESTAMP HELPERS ──────────────────────────────────────

/// Returns the current UTC timestamp in milliseconds since Unix epoch.
#[must_use]
pub fn now_utc_ms() -> i64 {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    i64::try_from(millis).unwrap_or(i64::MAX)
}

/// Generates a prefixed 26-character Crockford Base32 ULID string
/// (`<prefix>_<26-char ULID>`), e.g. `prj_01J...`.
#[must_use]
pub fn generate_prefixed_ulid(prefix: &str) -> String {
    let ts_ms = u64::try_from(now_utc_ms()).unwrap_or(0);
    let rand_bytes = *uuid::Uuid::new_v4().as_bytes();

    // Pack 48-bit timestamp (bits 127..80) + 80-bit random payload (bits 79..0).
    let mut value: u128 = u128::from(ts_ms & 0xFFFF_FFFF_FFFF) << 80;
    for (idx, byte) in rand_bytes.iter().take(10).enumerate() {
        let shift = (9 - idx) * 8;
        value |= u128::from(*byte) << shift;
    }

    let mut encoded = [b'0'; 26];
    for slot in encoded.iter_mut().rev() {
        let digit = usize::try_from(value & 0x1F).unwrap_or(0);
        if let Some(&ch) = CROCKFORD_BASE32.get(digit) {
            *slot = ch;
        }
        value >>= 5;
    }

    let ulid_str = String::from_utf8_lossy(&encoded);
    format!("{prefix}_{ulid_str}")
}

#[must_use]
pub fn generate_linked_folder_id() -> String {
    generate_prefixed_ulid("fld")
}

#[must_use]
pub fn generate_spec_version_id() -> String {
    generate_prefixed_ulid("spv")
}

// ─── BRANDED PREFIXED ULID IDENTIFIERS ──────────────────────────────────────

macro_rules! impl_prefixed_id {
    ($name:ident, $prefix:literal) => {
        impl $name {
            #[must_use]
            pub fn new(value: impl Into<String>) -> Self {
                Self(value.into())
            }

            #[must_use]
            pub fn generate() -> Self {
                Self(generate_prefixed_ulid($prefix))
            }

            #[must_use]
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl AsRef<str> for $name {
            fn as_ref(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl From<&str> for $name {
            fn from(value: &str) -> Self {
                Self(value.to_owned())
            }
        }

        impl From<String> for $name {
            fn from(value: String) -> Self {
                Self(value)
            }
        }
    };
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type)]
#[serde(transparent)]
pub struct ProjectId(pub String); // "prj_01J..."
impl_prefixed_id!(ProjectId, "prj");

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type)]
#[serde(transparent)]
pub struct FlowTemplateId(pub String);
impl_prefixed_id!(FlowTemplateId, "flw");

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type)]
#[serde(transparent)]
pub struct AgentId(pub String); // "agt_01J..."
impl_prefixed_id!(AgentId, "agt");

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type)]
#[serde(transparent)]
pub struct SpecId(pub String); // "spc_01J..."
impl_prefixed_id!(SpecId, "spc");

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type)]
#[serde(transparent)]
pub struct ContextFileId(pub String); // "ctx_01J..."
impl_prefixed_id!(ContextFileId, "ctx");

// ─── 1. PROJECTS, FOLDERS & SPECS ───────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum FolderAccessMode {
    ReadWrite,
    ReadOnly,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum FolderLinkStatus {
    Ready,
    NotFound,
    NotWritable,
    NonGit,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct LinkedFolder {
    pub id: String, // "fld_01J..."
    pub path: PathBuf,
    pub label: String,
    pub is_primary_output: bool,
    pub access: FolderAccessMode,
    pub is_writable_on_disk: bool,
    pub git_branch: Option<String>,
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_target_branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check_command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub junit_report_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proposed_preview_command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub preview_command_read_at_utc_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub preview_first_start_warned_at_utc_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hooks_enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_submodule_commits: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ignored_files_to_copy: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_git_repo: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link_status: Option<FolderLinkStatus>,
    /// Where asset files belong in this folder and how large one may be.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset_rules: Option<FolderAssetRules>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum FolderPreflightCategory {
    Layout,
    State,
    Rules,
    Names,
    Place,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum FolderPreflightStatus {
    Pass,
    Warn,
    Fail,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct FolderPreflightCheck {
    pub id: String,
    pub category: FolderPreflightCategory,
    pub status: FolderPreflightStatus,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remediation: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct FolderPreflightReport {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder_id: Option<String>,
    pub path: String,
    pub is_git_repo: bool,
    pub overall_status: FolderPreflightStatus,
    pub checks: Vec<FolderPreflightCheck>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct GitInitPreview {
    pub path: String,
    pub file_count: u32,
    pub sample_files: Vec<String>,
    pub ignored_count: u32,
    pub proposed_branch: String,
    /// `.gitignore` lines proposed for the build and environment folders found, written before
    /// the initial commit when accepted. Empty when the folder already has a `.gitignore`, which
    /// is never edited.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proposed_gitignore: Option<Vec<String>>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ProjectSettings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rag_strategy: Option<String>,
    /// Ignored: still read so older settings load. Commits use the repository's own Git
    /// identity; the app keeps none (D-069).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_name: Option<String>,
    /// Ignored, as `git_name`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_email: Option<String>,
    /// Legacy on/off seed of a session's YOLO toggle; its switches come from `yolo`, else the
    /// flow's defaults.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub yolo_defaults: Option<bool>,
    /// The project's YOLO switches, between the last launch's and the flow's defaults.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub yolo: Option<YoloConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery_policy: Option<DeliveryPolicy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit_author_mode: Option<CommitAuthorMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_commits: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tidy_up: Option<bool>,
    /// Path patterns (case-insensitive globs) a change may not add, such as agent notes or
    /// prompt files; checked on the files new at the end of a card's change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clean_code_patterns: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note_limit: Option<u32>,
    /// Folder inside the repository for documents of record (`DEFAULT_DOCUMENTS_PATH` when
    /// missing); resolved and checked by `ProjectSettings::documents`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub documents_folder: Option<String>,
    /// Keep the session's documents of record in the repository too. Off when missing, so a
    /// session leaves nothing in the repository but the work itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub documents_of_record: Option<bool>,
    /// The linked folder (`LinkedFolder::id`) those documents go to; the first writable linked
    /// folder when missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub documents_folder_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env_names: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disabled_node_ids: Option<Vec<NodeId>>,
    /// What this project changes of the user's preferences.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preferences: Option<crate::preferences::ProjectPreferenceOverrides>,
    /// Offer the project's specifications that are not archived through `open_context` (on when
    /// missing; FTR-FILES).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include_specs_as_context: Option<bool>,
}

impl ProjectSettings {
    /// Whether specifications that are not archived are offered as context (on when missing).
    #[must_use]
    pub fn includes_specs_as_context(&self) -> bool {
        self.include_specs_as_context.unwrap_or(true)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct RagStrategyInfo {
    pub id: String,
    pub label: String,
    pub description: String,
    pub available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable_reason: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct Project {
    pub id: ProjectId,
    pub name: String,
    pub description: String,
    pub root_path: PathBuf,
    pub asset_output_subdir: String, // e.g. "." or "outputs"
    pub linked_folders: Vec<LinkedFolder>,
    pub core_instruction: String,
    #[specta(type = specta_typescript::Number)]
    pub created_at_utc_ms: i64,
    #[specta(type = specta_typescript::Number)]
    pub updated_at_utc_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub available: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings: Option<ProjectSettings>,
    /// When the project was archived; missing means it is not. Archived projects leave the
    /// everyday lists and keep everything they hold.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub archived_at_utc_ms: Option<i64>,
    /// When the project was deleted; missing means it is not. A deleted project stays in Recently
    /// Deleted for 7 days and can be restored until then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub deleted_at_utc_ms: Option<i64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum ProjectSpecStatus {
    Draft,
    InProgress,
    Done,
    Archived,
}

// ─── Context files (EPC-010 FTR-FILES) ─────────────────────────────────────────

/// What a context file holds; it decides how its text is read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ContextFileType {
    Markdown,
    Text,
    Pdf,
    Code,
    Csv,
    Json,
}

/// Where a context file came from: the person's upload, or a file a session kept.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ContextFileSource {
    Upload,
    Session { session_id: SessionId },
}

/// A file attached to a project as context for its agents. A pinned file's text opens every
/// worker's main prompt; any file can be opened with `open_context`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ContextFileRecord {
    pub id: ContextFileId,
    pub project_id: ProjectId,
    /// One safe path segment, unique in the project.
    pub filename: String,
    pub file_type: ContextFileType,
    pub source: ContextFileSource,
    #[specta(type = specta_typescript::Number)]
    pub size_bytes: u64,
    /// The length of the text read from the file, in UTF-8 bytes; what a pin counts.
    #[specta(type = specta_typescript::Number)]
    pub text_bytes: u64,
    pub pinned: bool,
    /// Why no text could be read from the file; its text is then empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extraction_error: Option<String>,
    #[specta(type = specta_typescript::Number)]
    pub created_at_utc_ms: i64,
    #[specta(type = specta_typescript::Number)]
    pub updated_at_utc_ms: i64,
}

/// `GET /api/projects/{id}/context-files`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ContextFileListResponse {
    pub files: Vec<ContextFileRecord>,
    /// The text bytes of the pinned files, against `pinned_text_cap_bytes`.
    #[specta(type = specta_typescript::Number)]
    pub pinned_text_bytes: u64,
    #[specta(type = specta_typescript::Number)]
    pub pinned_text_cap_bytes: u64,
    pub include_specs_as_context: bool,
}

/// `PATCH /api/context-files/{id}`: only the fields that are set change.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
pub struct UpdateContextFileRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filename: Option<String>,
}

/// The `open_context` tool, as the agent calls it: with no name it lists the project's context
/// files and the specifications offered as context; with a name it answers that file's text or
/// that specification (by its title or id).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
pub struct OpenContextToolArgs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ProjectSpecSummary {
    pub id: SpecId,
    pub project_id: ProjectId,
    pub title: String,
    pub status: ProjectSpecStatus,
    pub current_version: u32,
    #[specta(type = specta_typescript::Number)]
    pub updated_at_utc_ms: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SpecDocument {
    pub path: String,
    pub content: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ProjectSpecVersion {
    pub id: String, // "spv_01J..."
    pub spec_id: SpecId,
    pub version: u32,
    pub markdown_body: String,
    pub author_label: String, // "user" or run/session id
    #[specta(type = specta_typescript::Number)]
    pub created_at_utc_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub documents: Option<Vec<SpecDocument>>,
}

// ─── 2. FLOW DEFINITIONS & ROLE SLOTS ───────────────────────────────────────

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct FlowRoleSlot {
    pub slot_key: String,
    pub label: String,
    pub description: String,
    pub required_output: Option<OutputKind>,
    pub required: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_loop_member: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct FlowSlotEdge {
    pub from_slot_key: String,
    pub to_slot_key: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct FlowSlotLoopBack {
    pub from_slot_key: String,
    pub to_slot_key: String,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct FlowTemplate {
    pub id: FlowTemplateId,
    pub name: String,
    pub summary: String,
    pub role_slots: Vec<FlowRoleSlot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot_edges: Option<Vec<FlowSlotEdge>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loop_backs: Option<Vec<FlowSlotLoopBack>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ProjectFlowBinding {
    pub project_id: ProjectId,
    pub flow_template_id: FlowTemplateId,
    pub slot_assignments: HashMap<String, AgentId>, // slot_key -> AgentId
    #[specta(type = specta_typescript::Number)]
    pub updated_at_utc_ms: i64,
}

// ─── 3. AGENT PROFILES & VALIDATION ERRORS ──────────────────────────────────

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ToolPermissions {
    pub read: bool,
    pub edit: bool,
    pub shell: bool,
    pub web: bool,
    pub library_item_ids: Vec<String>, // Registered skills & MCP server IDs
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum OutputKind {
    Any,
    Text,
    Code,
    Data,
    Verdict,
    Asset,
    Cards,
}

const fn default_true() -> bool {
    true
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum DataFieldType {
    Number,
    Text,
    YesNo,
    List,
    Object,
    DateTime,
    /// A list of assets ([`crate::HandoverAssetEntry`]), as a child session hands them over.
    Assets,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DataFieldDef {
    pub name: String,
    pub field_type: DataFieldType,
    #[serde(default = "default_true")]
    pub required: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OutputContract {
    Any,
    Text {
        expected_files: Vec<String>,
    },
    Code {
        /// Deprecated: the check command belongs to the linked folder
        /// ([`LinkedFolder::check_command`]). Kept only so older agent files still load; new
        /// contracts leave it empty and no check reads it.
        check_command: Option<String>,
    },
    Data {
        json_schema: Option<serde_json::Value>,
        /// The typed fields the submitted data must carry. Missing in files written before v2.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fields: Option<Vec<DataFieldDef>>,
    },
    Verdict,
    Asset {
        accepted_mimes: Vec<String>,
    },
    Cards {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        placeholder_note: Option<String>,
    },
}

impl OutputContract {
    #[must_use]
    pub const fn kind(&self) -> OutputKind {
        match self {
            Self::Any => OutputKind::Any,
            Self::Text { .. } => OutputKind::Text,
            Self::Code { .. } => OutputKind::Code,
            Self::Data { .. } => OutputKind::Data,
            Self::Verdict => OutputKind::Verdict,
            Self::Asset { .. } => OutputKind::Asset,
            Self::Cards { .. } => OutputKind::Cards,
        }
    }
}

/// A decision an agent made while working, handed in with its output so the session can show
/// why the output looks the way it does.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct RecordedDecision {
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rationale: Option<String>,
}

/// The output itself, in the shape its kind calls for.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SubmittedOutput {
    Text {
        text: String,
    },
    Cards {
        cards: Vec<StructuredCardDraft>,
    },
    /// The code itself is in the working folder; the check reads it there.
    Code {
        summary: String,
    },
    Verdict {
        passed: bool,
        reason: String,
    },
    Data {
        value: serde_json::Value,
    },
    /// Files the agent made, relative to its working folder.
    Asset {
        paths: Vec<String>,
        /// One line about a file, by its path.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        descriptions: Option<BTreeMap<String, String>>,
    },
}

impl SubmittedOutput {
    #[must_use]
    pub const fn kind(&self) -> OutputKind {
        match self {
            Self::Text { .. } => OutputKind::Text,
            Self::Cards { .. } => OutputKind::Cards,
            Self::Code { .. } => OutputKind::Code,
            Self::Verdict { .. } => OutputKind::Verdict,
            Self::Data { .. } => OutputKind::Data,
            Self::Asset { .. } => OutputKind::Asset,
        }
    }
}

/// What an agent hands in through the `submit_output` tool.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct SubmitOutputPayload {
    pub output: SubmittedOutput,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decisions: Option<Vec<RecordedDecision>>,
}

/// The result of checking one submitted output against its contract. A failed first attempt
/// gets one repair attempt, which is recorded again with `attempt` 2.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct OutputValidationRecord {
    pub expected_kind: OutputKind,
    /// `None` when the agent submitted nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivered_kind: Option<OutputKind>,
    pub passed: bool,
    pub errors: Vec<OutputFinding>,
    pub attempt: NonZeroU32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct InvocationBudgets {
    pub timeout_secs: NonZeroU32, // Default: 300s
    pub max_turns: Option<NonZeroU32>,
    pub max_consults: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "runtime_kind", rename_all = "snake_case")]
pub enum AgentRuntimeConfig {
    CliHarness {
        provider: HarnessId,
        model: String,            // Catalog model ID or custom free-text string
        effort: Option<EffortId>, // Validated against catalog if catalog model
        system_prompt: String,
        main_prompt: String, // Supports {{brief}}, {{requirement}}, etc.
        tools: ToolPermissions,
        /// Set when the agent is an asset worker. Fixed once the agent is saved.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        asset_worker: Option<AssetWorkerConfig>,
    },
    /// Reserved for SPEC-003+ (`uv run` Python custom agents; hidden in SPEC-002 form)
    CustomProgram {
        source_path: PathBuf,
        approved_hash: Option<String>,
        recognized_framework: Option<String>,
        enabled: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        library_item_id: Option<LibraryItemId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        entry_rel_path: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        declared_env_names: Option<Vec<String>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        declared_timeout_secs: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model_hint: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        declaration_hash: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        declared_inputs: Option<Vec<CustomAgentContractInput>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        declared_outputs: Option<Vec<CustomAgentContractOutput>>,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
pub enum AgentCategory {
    #[default]
    None,
    Cli,
    Dev,
    Artist,
    Product,
    Qa,
    Research,
    Writer,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PlanQuotaWindow {
    pub label: String,
    pub used_percent: u8,
    pub reset_note: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum AgentBackingKind {
    /// Direct raw CLI harness class instance (`agy`, `claude`, `codex`, `pi`, `opencode`).
    CliHarnessClass,
    /// Declarative JSON config file (`agents/<id>.json`) pointing to a concrete CLI harness class.
    #[default]
    ConfigFile,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct HarnessCommandSpec {
    pub command: String,
    pub label: String,
    pub description: String,
    pub cli_args_preview: String,
    /// Arguments that run this command without a terminal, from the harness definition file.
    /// `None` means the command only exists inside the CLI's interactive session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub args: Option<Vec<String>>,
    /// Which of the harness class's output parsers reads this command's output. The harness
    /// class gives the name its meaning; `None` means the output is shown as printed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_parser: Option<String>,
}

/// Most fallbacks an agent, a profile or an override may list.
pub const MAX_FALLBACKS: usize = 3;

/// One model an agent may move to when its own harness hits a quota or an outage.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct FallbackEntry {
    pub harness_id: HarnessId,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<EffortId>,
}

/// An agent's fallbacks in the order they are tried: at most [`MAX_FALLBACKS`], empty by
/// default. A longer list is refused when it is read.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Type)]
#[serde(transparent)]
pub struct FallbackList(Vec<FallbackEntry>);

impl FallbackList {
    /// # Errors
    /// When `entries` holds more than [`MAX_FALLBACKS`] items.
    pub fn new(entries: Vec<FallbackEntry>) -> Result<Self, String> {
        if entries.len() > MAX_FALLBACKS {
            return Err(format!(
                "at most {MAX_FALLBACKS} fallbacks are allowed, got {}",
                entries.len()
            ));
        }
        Ok(Self(entries))
    }

    #[must_use]
    pub fn entries(&self) -> &[FallbackEntry] {
        &self.0
    }
}

impl<'de> Deserialize<'de> for FallbackList {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        Self::new(Vec::deserialize(deserializer)?).map_err(serde::de::Error::custom)
    }
}

/// Repeated calls in a row, without progress, after which the loop guard stops an agent.
pub const DEFAULT_LOOP_GUARD_REPEAT_THRESHOLD: NonZeroU32 = match NonZeroU32::new(6) {
    Some(n) => n,
    None => NonZeroU32::MIN,
};

/// Smallest repeat threshold accepted: below 3 an ordinary retry of a failed call already trips.
pub const MIN_LOOP_GUARD_REPEAT_THRESHOLD: u32 = 3;

fn loop_guard_enabled_default() -> bool {
    true
}

fn loop_guard_repeat_threshold_default() -> NonZeroU32 {
    DEFAULT_LOOP_GUARD_REPEAT_THRESHOLD
}

/// How an agent's loop guard watches for the same tool calls repeated without progress.
/// Missing fields take their defaults: on, after [`DEFAULT_LOOP_GUARD_REPEAT_THRESHOLD`] repeats.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct LoopGuardConfig {
    #[serde(default = "loop_guard_enabled_default")]
    pub enabled: bool,
    #[serde(default = "loop_guard_repeat_threshold_default")]
    pub repeat_threshold: NonZeroU32,
}

impl Default for LoopGuardConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            repeat_threshold: DEFAULT_LOOP_GUARD_REPEAT_THRESHOLD,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AgentConfigFile {
    pub schema_version: u32,
    pub agent_id: AgentId,
    pub name: String,
    pub role: String,
    pub category: AgentCategory,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backing_kind: Option<AgentBackingKind>,
    pub harness_class: String,
    pub provider: HarnessId,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<EffortId>,
    pub system_prompt: String,
    pub main_prompt: String,
    pub output_contract: OutputContract,
    pub tools: ToolPermissions,
    pub fallback_models: Vec<String>,
    pub fallback_when_judging: bool,
    /// Typed fallbacks tried in order on a quota or outage cut run. Empty when missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallbacks: Option<FallbackList>,
    pub capabilities: Vec<String>,
    pub budgets: InvocationBudgets,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_glyph: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_color: Option<String>,
    /// Whether the agent picks up its earlier conversation or starts clean. Fresh when missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_mode: Option<ContextMode>,
    /// Names of environment variables the agent's process keeps even when the app's
    /// environment filter would hide them from agents. Names only: the values come from the
    /// user's own environment when the run starts and are never stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env_names: Option<Vec<String>>,
    /// Position in lists. Files without it follow, ordered by id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sort_index: Option<u32>,
    /// Whether the agent may write notes to the project brain. Defaults to false when omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brain_write: Option<bool>,
    /// Lets the agent use the project's knowledge: pinned context files open its main prompt
    /// (on when missing).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub knowledge_enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approved_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recognized_framework: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_program_enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub library_item_id: Option<LibraryItemId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry_rel_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub declared_env_names: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub declared_timeout_secs: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_hint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub declaration_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub declared_inputs: Option<Vec<CustomAgentContractInput>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub declared_outputs: Option<Vec<CustomAgentContractOutput>>,
    /// The agent's loop guard. [`LoopGuardConfig::default`] when missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loop_guard: Option<LoopGuardConfig>,
    /// Set when the agent is an asset worker. Never with `runtime_kind: "custom_program"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset_worker: Option<AssetWorkerConfig>,
    /// The version of this definition, raised by whoever ships a new one; missing means 1.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::deserialize_definition_version"
    )]
    #[specta(type = Option<NonZeroU32>)]
    pub definition_version: Option<NonZeroU32>,
    /// Keys this version does not know, kept as they were (Rust-only).
    #[serde(
        flatten,
        skip_serializing_if = "crate::storage::UnknownKeys::is_empty",
        deserialize_with = "crate::deserialize_definition_extra"
    )]
    #[specta(skip)]
    pub extra: crate::storage::UnknownKeys,
    /// Plugins this agent turns on or off, or whose settings it changes, by plugin id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugins: Option<BTreeMap<crate::PluginId, crate::PluginOverride>>,
    /// The coordinator commands this agent has when it answers a session's chat as the
    /// coordinator (FTR-ORCHESTRATOR), by wire name. The definition file is the only place they
    /// are declared: no code lists them for an agent. `None` or empty: the agent declares none,
    /// so it is not offered as the app's coordinator; as a flow's default responder it still
    /// answers, with no command. Order and repeats mean nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coordinator_commands: Option<Vec<crate::CoordinatorCommandKind>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AgentConfigFileDocument {
    pub agent_id: AgentId,
    pub backing_kind: AgentBackingKind,
    pub harness_class: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config: Option<AgentConfigFile>,
    pub raw_json: String,
    /// A newer shipped version of this definition, when there is one. Worked out when the file is
    /// read, never stored in it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update_available_version: Option<NonZeroU32>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AgentUiMetadata {
    pub category: AgentCategory,
    pub archived: bool,
    pub icon_glyph: Option<String>,
    pub icon_color: Option<String>,
    pub brain_write: bool,
    /// The agent file's `knowledge_enabled`: `false` keeps the project's pinned context files out
    /// of this agent's prompts. On when missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub knowledge_enabled: Option<bool>,
    pub stop_on_repeat: bool,
    pub fallback_models: Vec<String>,
    pub fallback_when_judging: bool,
    /// Typed fallbacks tried in order on a quota or outage cut run. Empty when missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallbacks: Option<FallbackList>,
    pub quota_windows: Vec<PlanQuotaWindow>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backing_kind: Option<AgentBackingKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness_class: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_file_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capabilities: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_mode: Option<ContextMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env_names: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sort_index: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_file: Option<String>,
    /// The agent file's plugin changes (`AgentConfigFile::plugins`), kept through reads and writes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugins: Option<BTreeMap<crate::PluginId, crate::PluginOverride>>,
    /// The plugin whose definition file this agent comes from, while that plugin is on; missing
    /// for shipped and user agents. Read-only: an edit writes the user's own copy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_plugin_id: Option<crate::PluginId>,
    /// The agent file's `AgentConfigFile::coordinator_commands`, kept through reads and writes
    /// as `plugins` is: the daemon fills it when it loads the file and writes it back to the
    /// file. `None`: the file has no such key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coordinator_commands: Option<Vec<crate::CoordinatorCommandKind>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AgentProfile {
    pub id: AgentId,
    pub project_id: Option<ProjectId>, // None = Global Library; Some = Project-only
    pub name: String,                  // Unique case-insensitively (ask_agent handle)
    pub role: String,                  // Short role shown on card & team roster
    pub avatar_cas_hash: Option<String>,
    pub runtime: AgentRuntimeConfig,
    pub output_contract: OutputContract,
    pub budgets: InvocationBudgets,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ui_meta: Option<AgentUiMetadata>,
    /// The agent's loop guard. [`LoopGuardConfig::default`] when missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loop_guard: Option<LoopGuardConfig>,
    #[specta(type = specta_typescript::Number)]
    pub created_at_utc_ms: i64,
    #[specta(type = specta_typescript::Number)]
    pub updated_at_utc_ms: i64,
    /// When the agent was archived; missing means it is not. Archived agents leave the
    /// everyday lists and keep everything they hold (`ui_meta.archived` is the same fact as a
    /// flag).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub archived_at_utc_ms: Option<i64>,
    /// When the agent was deleted; missing means it is not. A deleted agent stays in Recently
    /// Deleted for 7 days and can be restored until then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub deleted_at_utc_ms: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct FieldValidationError {
    pub field: String, // e.g., "name", "runtime.provider", "runtime.effort", "root_path"
    pub code: String,  // e.g., "duplicate_name", "provider_not_installed", "unsupported_effort"
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ApiErrorEnvelope {
    pub status: u16, // 404, 409, 422
    pub detail: String,
    pub fields: Vec<FieldValidationError>,
    /// A refused launch: the writable Git folders without an identity, each with the commands
    /// to copy (the `missing_git_identity` fields say which binding).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub missing_git_identity: Option<Vec<crate::MissingGitIdentity>>,
    /// Set when a plugin route refused the request: the structured reason.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin_refusal: Option<Box<crate::PluginRefusal>>,
    /// Set when a language route refused the request: the structured reason.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language_refusal: Option<Box<crate::LanguagePackRefusal>>,
    /// Set when a theme route refused the request: the structured reason.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theme_refusal: Option<Box<crate::ThemePackRefusal>>,
}

// ─── 4. REST API REQUEST / RESPONSE DTOS & PROMPT COMPOSITION ───────────────

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct LinkedFolderInput {
    pub id: Option<String>,
    pub path: PathBuf,
    pub label: String,
    pub is_primary_output: bool,
    pub access: FolderAccessMode,
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_target_branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check_command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub junit_report_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proposed_preview_command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub preview_command_read_at_utc_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub preview_first_start_warned_at_utc_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hooks_enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_submodule_commits: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ignored_files_to_copy: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_git_repo: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link_status: Option<FolderLinkStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirm_git_init: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset_rules: Option<FolderAssetRules>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct CreateProjectRequest {
    pub name: String,
    pub description: String,
    pub root_path: PathBuf,
    pub asset_output_subdir: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct UpdateProjectRequest {
    pub name: Option<String>,
    pub description: Option<String>,
    pub asset_output_subdir: Option<String>,
    pub core_instruction: Option<String>,
    pub linked_folders: Option<Vec<LinkedFolderInput>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings: Option<ProjectSettings>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct CreateProjectSpecRequest {
    pub title: String,
    pub markdown_body: String,
    pub author_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub documents: Option<Vec<SpecDocument>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct UpdateProjectSpecRequest {
    pub title: Option<String>,
    pub status: Option<ProjectSpecStatus>,
    pub markdown_body: Option<String>,
    pub author_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub documents: Option<Vec<SpecDocument>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ImportProjectSpecRequest {
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<ProjectSpecStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub markdown_body: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub documents: Option<Vec<SpecDocument>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author_label: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ProjectSpecDetail {
    pub spec: ProjectSpecSummary,
    pub versions: Vec<ProjectSpecVersion>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct CopySpecToProjectRequest {
    pub version: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct CopySpecToProjectResponse {
    pub written_path: PathBuf,
    pub version: u32,
    #[specta(type = specta_typescript::Number)]
    pub bytes_written: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum SpecDiffLineKind {
    Context,
    Added,
    Removed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SpecDiffLine {
    pub kind: SpecDiffLineKind,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_line: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_line: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SpecDocumentDiff {
    pub path: String,
    pub status: DiffFileStatus,
    pub added_lines: u32,
    pub removed_lines: u32,
    pub lines: Vec<SpecDiffLine>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SpecVersionDiff {
    pub from_version: u32,
    pub to_version: u32,
    pub documents: Vec<SpecDocumentDiff>,
    pub total_added_lines: u32,
    pub total_removed_lines: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SpecCardColumnCounts {
    pub backlog: u32,
    pub in_progress: u32,
    pub to_test: u32,
    pub human_review: u32,
    pub done: u32,
    pub blocked: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SpecLinkedSessionSummary {
    pub session_id: SessionId,
    pub title: String,
    pub status: SessionStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spec_version: Option<u32>,
    pub card_counts: SpecCardColumnCounts,
    pub total_cards: u32,
    pub done_cards: u32,
    pub non_done_cards: u32,
    #[specta(type = specta_typescript::Number)]
    pub updated_at_utc_ms: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SpecProgressReport {
    pub spec_id: SpecId,
    pub current_version: u32,
    pub linked_sessions: Vec<SpecLinkedSessionSummary>,
    pub card_counts: SpecCardColumnCounts,
    pub total_cards: u32,
    pub done_cards: u32,
    pub non_done_cards: u32,
    pub all_sessions_completed: bool,
    pub suggest_done: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SlotReadiness {
    pub slot_key: String,
    pub agent_id: Option<AgentId>,
    pub valid: bool,
    pub issues: Vec<FieldValidationError>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ProjectFlowView {
    pub template: FlowTemplate,
    pub binding: ProjectFlowBinding,
    pub ready_to_run: bool,
    pub slot_readiness: Vec<SlotReadiness>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct UpdateFlowBindingRequest {
    pub slot_assignments: HashMap<String, AgentId>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct RunProjectFlowRequest {
    pub brief: String,
    pub spec_id: Option<SpecId>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct CreateAgentProfileRequest {
    pub project_id: Option<ProjectId>,
    pub name: String,
    pub role: String,
    pub avatar_cas_hash: Option<String>,
    pub runtime: AgentRuntimeConfig,
    pub output_contract: OutputContract,
    pub budgets: InvocationBudgets,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ui_meta: Option<AgentUiMetadata>,
    /// The agent's loop guard. Kept as it was on update when missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loop_guard: Option<LoopGuardConfig>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct UpdateAgentProfileRequest {
    pub name: String,
    pub role: String,
    pub avatar_cas_hash: Option<String>,
    pub runtime: AgentRuntimeConfig,
    pub output_contract: OutputContract,
    pub budgets: InvocationBudgets,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ui_meta: Option<AgentUiMetadata>,
    /// The agent's loop guard. Kept as it was on update when missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loop_guard: Option<LoopGuardConfig>,
    /// Where this save comes from: only none or `manual_edit` is accepted; any other origin is
    /// answered 422 naming `origin` (only their own routes record them).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<crate::VersionOrigin>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum PromptPartOrigin {
    AgentSystem,
    ProjectInstruction,
    ProjectFolders,
    SkillsAndRules,
    LibrarySkills,
    PinnedContext,
    /// Text a plugin's context provider returned for this invocation; its part's `source` is
    /// `<plugin>/<provider>`. Untrusted plugin output: only ever in the main prompt.
    PluginContext,
    /// A plugin's skill text; its part's `source` is `<plugin>/<skill>`. Only its label tells
    /// it from a library skill: the prompt's bytes are the same.
    PluginSkill,
    MainTemplate,
    HandoffBrief,
    CardContext,
    PeerQuestion,
    RuntimeFooter,
    /// The project's art direction told to an asset agent: data about how its files should
    /// look, only ever in the main prompt.
    ArtDirection,
    /// Text handed into a slot of the node's prompt template (an input port's value, or the
    /// run's brief), as the CLI got it; its part's `source` is the slot's name. The template's
    /// own words stay [`PromptPartOrigin::MainTemplate`].
    HandedInput,
}

/// Which prompt slot a [`PromptPartRecord`] belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum PromptSection {
    System,
    Main,
}

/// One persisted, origin-labeled prompt part for invocation inspection.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PromptPartRecord {
    pub section: PromptSection,
    pub origin: PromptPartOrigin,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    pub content: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub size_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blob_hash: Option<Blake3Hash>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ComposedPromptPart {
    pub origin: PromptPartOrigin,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    pub content: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ComposedSystemPrompt {
    pub parts: Vec<ComposedPromptPart>,
    pub rendered: String,
}

/// The system and main prompts of one invocation, each kept as source-attributed parts.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ComposedPromptBundle {
    pub system_parts: Vec<ComposedPromptPart>,
    pub main_parts: Vec<ComposedPromptPart>,
    /// What went wrong while the prompts were composed, such as a plugin context provider that
    /// failed. Shown with the invocation; never part of a prompt.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

impl ComposedPromptBundle {
    /// Maps `system_parts` ([`PromptSection::System`]) followed by `main_parts`
    /// ([`PromptSection::Main`]) into untruncated [`PromptPartRecord`] entries.
    #[must_use]
    pub fn to_prompt_part_records(&self) -> Vec<PromptPartRecord> {
        let mut records = Vec::with_capacity(self.system_parts.len() + self.main_parts.len());
        for (section, parts) in [
            (PromptSection::System, self.system_parts.as_slice()),
            (PromptSection::Main, self.main_parts.as_slice()),
        ] {
            for part in parts {
                records.push(PromptPartRecord {
                    section,
                    origin: part.origin,
                    source: part.source.clone(),
                    content: part.content.clone(),
                    truncated: false,
                    size_bytes: u64::try_from(part.content.len()).ok(),
                    blob_hash: None,
                });
            }
        }
        records
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AgentUsageReference {
    pub project_id: ProjectId,
    pub project_name: String,
    pub flow_template_id: FlowTemplateId,
    pub slot_key: String,
}

// ─── 5. SEEDED BASE FLOWS ───────────────────────────────────────────────────

// ─── PROJECT DASHBOARD (EPC-012 FTR-PROJECTDASH) ────────────────────────────

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type)]
#[serde(transparent)]
pub struct ProjectTileId(pub String); // "tile_01J..."
impl_prefixed_id!(ProjectTileId, "tile");

/// A number the daemon keeps for every finished session of a project, read from the output
/// contracts and the event log (never from an agent's or a flow's name).
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type,
)]
#[serde(rename_all = "snake_case")]
pub enum ProjectMeasure {
    /// 1 when the session completed, 0 when it failed or stopped; a bucket shows the share.
    Succeeded,
    DurationMs,
    Tokens,
    /// Only what the CLIs reported; a session with no report has no point.
    ReportedCostUsd,
    FallbackMoves,
    StuckRuns,
    /// The card measures exist only for sessions whose flow has a `Cards` output contract.
    CardsDone,
    CardsSentBack,
    FirstTryQaPasses,
    /// The code measures exist only for sessions whose flow has a `Code` output contract.
    Commits,
    LinesChanged,
}

/// What a tile shows: one built-in measure, or a pin by name (kept even after it is unpinned).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ProjectTileSource {
    Measure { measure: ProjectMeasure },
    Pin { pin_name: String },
}

/// How a tile draws its series.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ProjectTileMode {
    /// The latest bucket's value with its change from the bucket before.
    BigNumber,
    Line,
    Bars,
    Table,
}

/// One tile the person placed on a project's Dashboard (workspace store `project_tiles`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ProjectTileDef {
    pub id: ProjectTileId,
    pub project_id: ProjectId,
    pub title: String,
    pub source: ProjectTileSource,
    pub mode: ProjectTileMode,
    /// Order on the Dashboard, smallest first.
    pub position: u32,
}

/// `POST /api/projects/{id}/dashboard/tiles`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ProjectTileInput {
    pub title: String,
    pub source: ProjectTileSource,
    pub mode: ProjectTileMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<u32>,
}

/// `PATCH /api/projects/{id}/dashboard/tiles/{tile_id}`: only the fields given change.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ProjectTilePatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<ProjectTileMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<u32>,
}

/// One number kept for a finished session: a built-in measure (its wire name) or a pin's
/// session aggregate (workspace store `session_measures`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct SessionMeasureRecord {
    pub session_id: SessionId,
    pub name: String,
    /// A pin's value rather than a built-in measure: the two never share a name's numbers.
    #[serde(default)]
    pub from_pin: bool,
    pub value_kind: crate::DashboardValueKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flow_id: Option<crate::FlowId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flow_version_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger_id: Option<crate::triggers::TriggerId>,
    pub value: f64,
    #[specta(type = specta_typescript::Number)]
    pub ended_at_utc_ms: i64,
    /// The top session of the tree this session ran inside; `None` for a top session. A session
    /// inside counts as no session: its tokens, time and cost add into the totals, kept under
    /// its own flow.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub top_session_id: Option<SessionId>,
}

/// How long one time bucket of the Dashboard is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum DashboardBucket {
    #[default]
    Day,
    Week,
}

/// The Dashboard's filters (query of `GET /api/projects/{id}/dashboard` and `/dashboard/csv`);
/// none set means every session of the last 30 days, by day.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ProjectDashboardFilter {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flow_id: Option<crate::FlowId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger_id: Option<crate::triggers::TriggerId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub from_utc_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub to_utc_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bucket: Option<DashboardBucket>,
}

/// One bucket of a series; `value: null` is a gap (no session in that bucket), never a zero.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct DashboardSeriesPoint {
    #[specta(type = specta_typescript::Number)]
    pub bucket_start_utc_ms: i64,
    pub value: Option<f64>,
    pub sessions: u32,
}

/// One line of a tile. Points with the same name are split into separate series when their
/// value kind, unit or flow version differ.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct DashboardSeries {
    pub name: String,
    pub value_kind: crate::DashboardValueKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flow_version_id: Option<String>,
    /// One point per bucket of the response, in the same order.
    pub points: Vec<DashboardSeriesPoint>,
}

/// A tile with its series. Every series shares `unit` (one scale per tile); series in other
/// units are not drawn and are named in `other_units`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct ProjectTileView {
    pub tile: ProjectTileDef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    pub series: Vec<DashboardSeries>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub other_units: Vec<String>,
}

/// A flow or trigger the filters can choose.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DashboardFilterOption {
    pub id: String,
    pub label: String,
}

/// `GET /api/projects/{id}/dashboard`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct ProjectDashboardResponse {
    pub project_id: ProjectId,
    pub filter: ProjectDashboardFilter,
    pub bucket: DashboardBucket,
    #[specta(type = Vec<specta_typescript::Number>)]
    pub bucket_starts_utc_ms: Vec<i64>,
    pub tiles: Vec<ProjectTileView>,
    pub flows: Vec<DashboardFilterOption>,
    pub triggers: Vec<DashboardFilterOption>,
}

/// One day of the Home strip.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct HomeStripDay {
    #[specta(type = specta_typescript::Number)]
    pub day_start_utc_ms: i64,
    pub sessions: u32,
    #[specta(type = specta_typescript::Number)]
    pub tokens: u64,
}

/// `GET /api/dashboard/home-strip`: the last 30 days across the known workspaces, from the
/// stored session measures.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct HomeStripResponse {
    #[specta(type = specta_typescript::Number)]
    pub from_utc_ms: i64,
    #[specta(type = specta_typescript::Number)]
    pub to_utc_ms: i64,
    pub sessions: u32,
    pub succeeded: u32,
    pub failed: u32,
    pub cards_done: u32,
    #[specta(type = specta_typescript::Number)]
    pub tokens: u64,
    #[specta(type = specta_typescript::Number)]
    pub duration_ms: u64,
    /// The sum of reported costs; none when no CLI reported one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reported_cost_usd: Option<f64>,
    pub days: Vec<HomeStripDay>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fallbacks_default_empty_and_cap_at_three() -> Result<(), Box<dyn std::error::Error>> {
        let shipped = include_str!("../../../definitions/agents/agt_cli_claude.json");
        let cfg: AgentConfigFile = serde_json::from_str(shipped)?;
        assert_eq!(cfg.fallbacks.unwrap_or_default().entries(), &[]);
        let entry = r#"{"harness_id":"Codex","model":"m","effort":"high"}"#;
        let list = |n: usize| format!("[{}]", vec![entry; n].join(","));
        for (n, ok) in [(0, true), (3, true), (4, false)] {
            let parsed = serde_json::from_str::<FallbackList>(&list(n));
            assert_eq!(parsed.is_ok(), ok, "{n} fallbacks");
            let ov = format!(
                r#"{{"fallbacks":{},"fallback_when_judging":true}}"#,
                list(n)
            );
            let ov = serde_json::from_str::<crate::AgentOverride>(&ov);
            assert_eq!(ov.is_ok(), ok, "override with {n} fallbacks");
            if let (Ok(list), Ok(ov)) = (parsed, ov) {
                assert_eq!(list.entries().len(), n);
                assert_eq!(ov.fallback_when_judging, Some(true));
                let meta = AgentUiMetadata {
                    fallbacks: Some(list.clone()),
                    ..Default::default()
                };
                let back: AgentUiMetadata = serde_json::from_str(&serde_json::to_string(&meta)?)?;
                assert_eq!(back.fallbacks, Some(list));
            }
        }
        let one: FallbackEntry = serde_json::from_str(r#"{"harness_id":"Codex","model":"m"}"#)?;
        assert_eq!(one.effort, None);
        Ok(())
    }

    #[test]
    fn loop_guard_defaults_to_on_after_six_repeats() -> Result<(), Box<dyn std::error::Error>> {
        let shipped = include_str!("../../../definitions/agents/agt_cli_claude.json");
        let cfg: AgentConfigFile = serde_json::from_str(shipped)?;
        assert_eq!(cfg.loop_guard, None);
        let cases = [
            ("{}", true, 6),
            (r#"{"enabled":false}"#, false, 6),
            (r#"{"repeat_threshold":3}"#, true, 3),
        ];
        for (raw, enabled, threshold) in cases {
            let guard: LoopGuardConfig = serde_json::from_str(raw)?;
            assert_eq!(
                (guard.enabled, guard.repeat_threshold.get()),
                (enabled, threshold)
            );
        }
        assert_eq!(
            LoopGuardConfig::default(),
            serde_json::from_str::<LoopGuardConfig>("{}")?
        );
        assert!(serde_json::from_str::<LoopGuardConfig>(r#"{"repeat_threshold":0}"#).is_err());
        let mut value = serde_json::to_value(&cfg)?;
        value["loop_guard"] = serde_json::json!({"enabled": false, "repeat_threshold": 4});
        let back: AgentConfigFile = serde_json::from_value(value)?;
        let expected = LoopGuardConfig {
            enabled: false,
            repeat_threshold: NonZeroU32::new(4).ok_or("zero")?,
        };
        assert_eq!(back.loop_guard, Some(expected));
        Ok(())
    }

    /// An agent with no asset settings, its file and the two requests that write it keep the
    /// JSON they had before those settings existed: no new key appears.
    #[test]
    fn agents_without_asset_settings_keep_their_json_byte_for_byte()
    -> Result<(), Box<dyn std::error::Error>> {
        let shipped = include_str!("../../../definitions/agents/agt_starter_artist.json");
        let file: AgentConfigFile = serde_json::from_str(shipped)?;
        assert_eq!(serde_json::to_string_pretty(&file)?, shipped.trim_end());

        let runtime = r#"{"runtime_kind":"cli_harness","provider":"ClaudeCode","model":"m","effort":null,"system_prompt":"s","main_prompt":"{{brief}}","tools":{"read":true,"edit":false,"shell":false,"web":false,"library_item_ids":[]}}"#;
        let body = format!(
            r#""name":"A","role":"R","avatar_cas_hash":null,"runtime":{runtime},"output_contract":{{"kind":"any"}},"budgets":{{"timeout_secs":300,"max_turns":null,"max_consults":null}}"#
        );
        let profile = format!(
            r#"{{"id":"agt_1","project_id":null,{body},"created_at_utc_ms":1,"updated_at_utc_ms":2}}"#
        );
        let create = format!(r#"{{"project_id":null,{body}}}"#);
        let update = format!("{{{body}}}");
        let again = |raw: &str| -> Result<[String; 4], serde_json::Error> {
            Ok([
                serde_json::from_str::<AgentRuntimeConfig>(raw)
                    .and_then(|v| serde_json::to_string(&v))?,
                serde_json::from_str::<AgentProfile>(&profile)
                    .and_then(|v| serde_json::to_string(&v))?,
                serde_json::from_str::<CreateAgentProfileRequest>(&create)
                    .and_then(|v| serde_json::to_string(&v))?,
                serde_json::from_str::<UpdateAgentProfileRequest>(&update)
                    .and_then(|v| serde_json::to_string(&v))?,
            ])
        };
        assert_eq!(again(runtime)?, [runtime, &profile, &create, &update]);
        Ok(())
    }

    /// An asset worker is a CLI agent with one more block: there is no third kind of runtime,
    /// and a custom program has no place for the block.
    #[test]
    fn asset_settings_live_on_a_cli_agent_and_nowhere_else()
    -> Result<(), Box<dyn std::error::Error>> {
        let block = r#"{"ways":["template","by_hand"],"output_path":"assets","max_tries":3,"candidate_count":1,"watch_folder":"inbox"}"#;
        let runtime = format!(
            r#"{{"runtime_kind":"cli_harness","provider":"ClaudeCode","model":"m","effort":null,"system_prompt":"s","main_prompt":"p","tools":{{"read":true,"edit":true,"shell":false,"web":false,"library_item_ids":[]}},"asset_worker":{block}}}"#
        );
        let worker: AgentRuntimeConfig = serde_json::from_str(&runtime)?;
        assert_eq!(serde_json::to_string(&worker)?, runtime);

        let third_kind = runtime.replace("cli_harness", "asset_worker");
        let refused = serde_json::from_str::<AgentRuntimeConfig>(&third_kind);
        let refused = refused.err().map(|err| err.to_string()).unwrap_or_default();
        assert!(
            refused.contains("unknown variant `asset_worker`"),
            "{refused}"
        );

        let custom = format!(
            r#"{{"runtime_kind":"custom_program","source_path":"worker.py","approved_hash":null,"recognized_framework":null,"enabled":true,"asset_worker":{block}}}"#
        );
        let custom: AgentRuntimeConfig = serde_json::from_str(&custom)?;
        assert!(!serde_json::to_string(&custom)?.contains("asset_worker"));

        let shipped = include_str!("../../../definitions/agents/agt_starter_artist.json");
        let mut file = serde_json::from_str::<serde_json::Value>(shipped)?;
        file["asset_worker"] = serde_json::from_str(block)?;
        let read: AgentConfigFile = serde_json::from_value(file.clone())?;
        let folder = read.asset_worker.as_ref().map(|w| w.output_path.as_str());
        assert_eq!((folder, read.extra.len()), (Some("assets"), 0));
        assert_eq!(serde_json::to_value(&read)?, file);
        Ok(())
    }

    #[test]
    fn prefixed_ulid_has_expected_prefix_and_length() {
        let id = ProjectId::generate();
        assert!(id.as_str().starts_with("prj_"));
        assert_eq!(id.as_str().len(), 4 + 26);

        let agt = AgentId::generate();
        assert!(agt.as_str().starts_with("agt_"));
        assert_eq!(agt.as_str().len(), 4 + 26);

        let spc = SpecId::generate();
        assert!(spc.as_str().starts_with("spc_"));
        assert_eq!(spc.as_str().len(), 4 + 26);

        let spv = generate_spec_version_id();
        assert!(spv.starts_with("spv_"));
        assert_eq!(spv.len(), 4 + 26);
    }

    #[test]
    fn output_contract_kind_matches_variant() {
        assert_eq!(OutputContract::Any.kind(), OutputKind::Any);
        assert_eq!(
            OutputContract::Text {
                expected_files: vec!["docs/spec.md".to_owned()]
            }
            .kind(),
            OutputKind::Text
        );
        assert_eq!(
            OutputContract::Code {
                check_command: None
            }
            .kind(),
            OutputKind::Code
        );
        assert_eq!(
            OutputContract::Data {
                json_schema: None,
                fields: None,
            }
            .kind(),
            OutputKind::Data
        );
        assert_eq!(OutputContract::Verdict.kind(), OutputKind::Verdict);
        assert_eq!(
            OutputContract::Asset {
                accepted_mimes: vec!["image/png".to_owned()]
            }
            .kind(),
            OutputKind::Asset
        );
        assert_eq!(
            OutputContract::Cards {
                placeholder_note: Some("Kanban board placeholder".to_owned())
            }
            .kind(),
            OutputKind::Cards
        );
    }

    #[test]
    fn submit_output_payloads_and_validation_records_round_trip() -> Result<(), serde_json::Error> {
        let cases = [
            (
                r#"{"output":{"kind":"text","text":"done"}}"#,
                OutputKind::Text,
            ),
            (
                r#"{"output":{"kind":"cards","cards":[{"title":"A","brief":"b"}]}}"#,
                OutputKind::Cards,
            ),
            (
                r#"{"output":{"kind":"code","summary":"fixed"},"decisions":[{"summary":"kept API"}]}"#,
                OutputKind::Code,
            ),
            (
                r#"{"output":{"kind":"verdict","passed":false,"reason":"tests fail"}}"#,
                OutputKind::Verdict,
            ),
            (
                r#"{"output":{"kind":"data","value":{"ok":true}}}"#,
                OutputKind::Data,
            ),
            (
                r#"{"output":{"kind":"asset","paths":["logo.png"]}}"#,
                OutputKind::Asset,
            ),
        ];
        for (json, kind) in cases {
            let payload: SubmitOutputPayload = serde_json::from_str(json)?;
            assert_eq!(payload.output.kind(), kind, "{json}");
            let again: SubmitOutputPayload =
                serde_json::from_str(&serde_json::to_string(&payload)?)?;
            assert_eq!(again, payload, "{json}");
        }
        let with_decision: SubmitOutputPayload = serde_json::from_str(cases[2].0)?;
        assert_eq!(
            with_decision.decisions,
            Some(vec![RecordedDecision {
                summary: "kept API".to_owned(),
                rationale: None,
            }])
        );
        assert!(
            !serde_json::to_string(&serde_json::from_str::<SubmitOutputPayload>(cases[0].0)?)?
                .contains("decisions")
        );

        let record: OutputValidationRecord = serde_json::from_str(
            r#"{"expected_kind":"Data","passed":false,"attempt":2,
                "errors":[{"severity":"error","message":"missing field","path":"ok"}]}"#,
        )?;
        assert_eq!(record.delivered_kind, None);
        assert_eq!(record.attempt.get(), 2);
        assert_eq!(
            record.errors.first().and_then(|e| e.path.as_deref()),
            Some("ok")
        );
        assert!(!serde_json::to_string(&record)?.contains("delivered_kind"));
        Ok(())
    }

    #[test]
    fn v2_optional_fields_preserve_v1_json_compatibility() -> Result<(), serde_json::Error> {
        let legacy_data: OutputContract =
            serde_json::from_str(r#"{"kind":"data","json_schema":null}"#)?;
        assert_eq!(
            legacy_data,
            OutputContract::Data {
                json_schema: None,
                fields: None,
            }
        );

        let def: DataFieldDef = serde_json::from_str(r#"{"name":"ok","field_type":"yes_no"}"#)?;
        assert_eq!(def.name, "ok");
        assert_eq!(def.field_type, DataFieldType::YesNo);
        assert!(def.required);
        assert_eq!(def.description, None);

        let with_unknown: crate::AppSettings =
            serde_json::from_str(r#"{"unknown_future_key":true}"#)?;
        assert_eq!(with_unknown, crate::AppSettings::default());

        let empty: crate::AppSettings = serde_json::from_str(r#"{}"#)?;
        assert_eq!(empty, crate::AppSettings::default());

        let legacy_custom_program: AgentRuntimeConfig = serde_json::from_str(
            r#"{
                "runtime_kind": "custom_program",
                "source_path": "agents/worker.py",
                "approved_hash": null,
                "recognized_framework": null,
                "enabled": false
            }"#,
        )?;
        assert!(matches!(
            legacy_custom_program,
            AgentRuntimeConfig::CustomProgram {
                library_item_id: None,
                entry_rel_path: None,
                declared_env_names: None,
                declared_timeout_secs: None,
                model_hint: None,
                declaration_hash: None,
                declared_inputs: None,
                declared_outputs: None,
                ..
            }
        ));
        Ok(())
    }

    #[test]
    fn project_and_update_request_preserve_legacy_json_and_roundtrip_settings()
    -> Result<(), serde_json::Error> {
        let legacy_project: Project = serde_json::from_str(
            r#"{
                "id": "prj_01JTESTPROJECT000000000000",
                "name": "Legacy",
                "description": "No settings field",
                "root_path": "/tmp/legacy",
                "asset_output_subdir": "outputs",
                "linked_folders": [],
                "core_instruction": "",
                "created_at_utc_ms": 1700000000000,
                "updated_at_utc_ms": 1700000000000
            }"#,
        )?;
        assert_eq!(legacy_project.settings, None);
        assert_eq!(legacy_project.available, None);

        let legacy_update: UpdateProjectRequest = serde_json::from_str(
            r#"{
                "name": "Renamed",
                "description": null,
                "asset_output_subdir": null,
                "core_instruction": null,
                "linked_folders": null
            }"#,
        )?;
        assert_eq!(legacy_update.settings, None);

        let settings = ProjectSettings {
            documents_folder_id: None,
            include_specs_as_context: None,
            documents_of_record: None,
            rag_strategy: Some("bm25".to_owned()),
            git_name: Some("Prometheon Bot".to_owned()),
            git_email: Some("bot@example.com".to_owned()),
            yolo_defaults: Some(false),
            yolo: None,
            delivery_policy: Some(DeliveryPolicy::AfterFinalTurn),
            commit_author_mode: Some(CommitAuthorMode::UseGitConfig),
            card_commits: Some(true),
            tidy_up: Some(true),
            clean_code_patterns: Some(vec!["*.tmp".to_owned()]),
            note_limit: Some(50),
            documents_folder: Some("docs".to_owned()),
            env_names: Some(vec!["CARGO_HOME".to_owned()]),
            disabled_node_ids: Some(vec![NodeId::from("node_1")]),
            preferences: Some(crate::preferences::ProjectPreferenceOverrides {
                default_cli: None,
                default_max_parallel_cards: NonZeroU32::new(2),
            }),
        };
        let mut project_with_settings = legacy_project;
        project_with_settings.settings = Some(settings.clone());
        let json = serde_json::to_string(&project_with_settings)?;
        let decoded: Project = serde_json::from_str(&json)?;
        assert_eq!(decoded.settings, Some(settings));

        let partial_settings: ProjectSettings = serde_json::from_str(r#"{"tidy_up":true}"#)?;
        assert_eq!(partial_settings.tidy_up, Some(true));
        assert_eq!(partial_settings.rag_strategy, None);

        Ok(())
    }

    #[test]
    fn linked_folder_and_preflight_preserve_legacy_json_and_roundtrip()
    -> Result<(), serde_json::Error> {
        let legacy_folder: LinkedFolder = serde_json::from_str(
            r#"{
                "id": "fld_01LEGACY0000000000000000",
                "path": "/tmp/repo",
                "label": "Repo",
                "is_primary_output": true,
                "access": "ReadWrite",
                "is_writable_on_disk": true,
                "git_branch": "main",
                "description": "Primary"
            }"#,
        )?;
        assert_eq!(legacy_folder.default_target_branch, None);
        assert_eq!(legacy_folder.junit_report_path, None);
        assert_eq!(legacy_folder.preview_command, None);
        assert_eq!(legacy_folder.preview_path, None);
        assert_eq!(legacy_folder.proposed_preview_command, None);
        assert_eq!(legacy_folder.preview_command_read_at_utc_ms, None);
        assert_eq!(legacy_folder.preview_first_start_warned_at_utc_ms, None);
        assert_eq!(legacy_folder.link_status, None);
        let legacy_folder_json = serde_json::to_string(&legacy_folder)?;
        for key in [
            "preview_command",
            "preview_path",
            "proposed_preview_command",
            "preview_command_read_at_utc_ms",
            "preview_first_start_warned_at_utc_ms",
        ] {
            assert!(
                !legacy_folder_json.contains(key),
                "unexpected {key} in {legacy_folder_json}"
            );
        }

        let full_folder = LinkedFolder {
            default_target_branch: Some("main".to_owned()),
            check_command: Some("cargo test".to_owned()),
            junit_report_path: Some("target/junit.xml".to_owned()),
            preview_command: Some("npm run dev".to_owned()),
            preview_path: Some("dist".to_owned()),
            proposed_preview_command: Some("vite --port $PORT".to_owned()),
            preview_command_read_at_utc_ms: Some(1_700_000_000_123),
            preview_first_start_warned_at_utc_ms: Some(1_700_000_000_456),
            hooks_enabled: Some(true),
            allow_submodule_commits: Some(false),
            ignored_files_to_copy: Some(vec![".env.example".to_owned()]),
            is_git_repo: Some(true),
            link_status: Some(FolderLinkStatus::Ready),
            ..legacy_folder
        };
        let encoded = serde_json::to_string(&full_folder)?;
        assert_eq!(serde_json::from_str::<LinkedFolder>(&encoded)?, full_folder);

        let legacy_input: LinkedFolderInput = serde_json::from_str(
            r#"{
                "id": null,
                "path": "/tmp/repo",
                "label": "Repo",
                "is_primary_output": true,
                "access": "ReadWrite",
                "description": ""
            }"#,
        )?;
        assert_eq!(legacy_input.junit_report_path, None);
        assert_eq!(legacy_input.preview_command, None);
        assert_eq!(legacy_input.preview_path, None);
        assert_eq!(legacy_input.proposed_preview_command, None);
        assert_eq!(legacy_input.preview_command_read_at_utc_ms, None);
        assert_eq!(legacy_input.preview_first_start_warned_at_utc_ms, None);
        assert_eq!(legacy_input.confirm_git_init, None);
        let legacy_input_json = serde_json::to_string(&legacy_input)?;
        for key in [
            "preview_command",
            "preview_path",
            "proposed_preview_command",
            "preview_command_read_at_utc_ms",
            "preview_first_start_warned_at_utc_ms",
        ] {
            assert!(
                !legacy_input_json.contains(key),
                "unexpected {key} in {legacy_input_json}"
            );
        }

        let full_input = LinkedFolderInput {
            default_target_branch: Some("develop".to_owned()),
            check_command: Some("npm test".to_owned()),
            junit_report_path: Some("reports/junit.xml".to_owned()),
            preview_command: Some("pnpm dev".to_owned()),
            preview_path: Some("public".to_owned()),
            proposed_preview_command: Some("python3 -m http.server".to_owned()),
            preview_command_read_at_utc_ms: Some(1_700_000_001_000),
            preview_first_start_warned_at_utc_ms: Some(1_700_000_002_000),
            hooks_enabled: Some(false),
            allow_submodule_commits: Some(true),
            ignored_files_to_copy: Some(vec!["config.local.json".to_owned()]),
            is_git_repo: Some(false),
            link_status: Some(FolderLinkStatus::NonGit),
            confirm_git_init: Some(true),
            ..legacy_input
        };
        let input_json = serde_json::to_string(&full_input)?;
        assert_eq!(
            serde_json::from_str::<LinkedFolderInput>(&input_json)?,
            full_input
        );

        let report = FolderPreflightReport {
            folder_id: Some("fld_01TEST".to_owned()),
            path: "/tmp/repo".to_owned(),
            is_git_repo: true,
            overall_status: FolderPreflightStatus::Warn,
            checks: vec![FolderPreflightCheck {
                id: "clean_tree".to_owned(),
                category: FolderPreflightCategory::State,
                status: FolderPreflightStatus::Warn,
                summary: "Uncommitted changes present".to_owned(),
                remediation: Some("Commit or stash changes".to_owned()),
            }],
        };
        let report_json = serde_json::to_string(&report)?;
        assert_eq!(
            serde_json::from_str::<FolderPreflightReport>(&report_json)?,
            report
        );

        let preview = GitInitPreview {
            path: "/tmp/new-folder".to_owned(),
            file_count: 12,
            sample_files: vec!["README.md".to_owned()],
            ignored_count: 2,
            proposed_branch: "main".to_owned(),
            proposed_gitignore: Some(vec!["node_modules/".to_owned()]),
        };
        let preview_json = serde_json::to_string(&preview)?;
        assert_eq!(
            serde_json::from_str::<GitInitPreview>(&preview_json)?,
            preview
        );

        Ok(())
    }

    #[test]
    fn prompt_handoff_and_context_contracts_round_trip() -> Result<(), serde_json::Error> {
        use crate::HandoffMode;

        assert_eq!(HandoffMode::default(), HandoffMode::Brief);
        for (mode, wire) in [
            (HandoffMode::Brief, "\"brief\""),
            (HandoffMode::PassThrough, "\"pass_through\""),
        ] {
            assert_eq!(serde_json::to_string(&mode)?, wire);
        }

        let origins = [
            PromptPartOrigin::AgentSystem,
            PromptPartOrigin::ProjectInstruction,
            PromptPartOrigin::ProjectFolders,
            PromptPartOrigin::SkillsAndRules,
            PromptPartOrigin::LibrarySkills,
            PromptPartOrigin::PinnedContext,
            PromptPartOrigin::PluginContext,
            PromptPartOrigin::PluginSkill,
            PromptPartOrigin::MainTemplate,
            PromptPartOrigin::HandoffBrief,
            PromptPartOrigin::CardContext,
            PromptPartOrigin::PeerQuestion,
            PromptPartOrigin::RuntimeFooter,
            PromptPartOrigin::ArtDirection,
            PromptPartOrigin::HandedInput,
        ];
        let part = |origin| ComposedPromptPart {
            origin,
            source: Some("src".to_owned()),
            content: "x".to_owned(),
        };
        let bundle = ComposedPromptBundle {
            system_parts: origins[..6].iter().copied().map(part).collect(),
            main_parts: origins[6..].iter().copied().map(part).collect(),
            warnings: vec!["w".to_owned()],
        };
        let back: ComposedPromptBundle = serde_json::from_str(&serde_json::to_string(&bundle)?)?;
        assert_eq!(back, bundle);

        let records = bundle.to_prompt_part_records();
        assert_eq!(records.len(), origins.len());
        assert!(
            records[..6]
                .iter()
                .all(|rec| rec.section == PromptSection::System && !rec.truncated)
        );
        assert!(
            records[6..]
                .iter()
                .all(|rec| rec.section == PromptSection::Main && !rec.truncated)
        );
        assert_eq!(
            records.iter().map(|rec| rec.origin).collect::<Vec<_>>(),
            origins
        );
        assert_eq!(records[0].size_bytes, Some(1));
        assert_eq!(records[0].blob_hash, None);

        let minimal: PromptPartRecord = serde_json::from_str(
            r#"{"section":"main","origin":"PeerQuestion","content":"Which API?"}"#,
        )?;
        assert_eq!(minimal.section, PromptSection::Main);
        assert_eq!(minimal.origin, PromptPartOrigin::PeerQuestion);
        assert!(!minimal.truncated);
        assert_eq!(minimal.size_bytes, None);
        assert_eq!(minimal.blob_hash, None);
        let minimal_json = serde_json::to_string(&minimal)?;
        for absent in ["source", "truncated", "size_bytes", "blob_hash"] {
            assert!(!minimal_json.contains(absent), "{absent} in {minimal_json}");
        }

        let truncated = PromptPartRecord {
            section: PromptSection::Main,
            origin: PromptPartOrigin::HandoffBrief,
            source: Some("Planner".to_owned()),
            content: "preview".to_owned(),
            truncated: true,
            size_bytes: Some(70_000),
            blob_hash: Some(Blake3Hash::new("deadbeef")),
        };
        let decoded: PromptPartRecord = serde_json::from_str(&serde_json::to_string(&truncated)?)?;
        assert_eq!(decoded, truncated);
        Ok(())
    }

    #[test]
    fn project_tile_sources_are_tagged_and_a_gap_is_null() -> Result<(), serde_json::Error> {
        let pin = ProjectTileSource::Pin {
            pin_name: "coverage".to_owned(),
        };
        assert_eq!(
            serde_json::to_value(&pin)?,
            serde_json::json!({"kind": "pin", "pin_name": "coverage"})
        );
        let measure = ProjectTileSource::Measure {
            measure: ProjectMeasure::FirstTryQaPasses,
        };
        assert_eq!(
            serde_json::to_value(&measure)?["measure"],
            "first_try_qa_passes"
        );
        let gap = DashboardSeriesPoint {
            bucket_start_utc_ms: 0,
            value: None,
            sessions: 0,
        };
        assert!(serde_json::to_value(&gap)?["value"].is_null());
        Ok(())
    }
}
