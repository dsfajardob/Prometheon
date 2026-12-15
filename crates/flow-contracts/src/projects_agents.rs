use std::{
    collections::HashMap,
    fmt,
    num::NonZeroU32,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

use crate::ContextMode;
use serde::{Deserialize, Serialize};
use specta::Type;

// ─── CONSTANTS ──────────────────────────────────────────────────────────────

pub const FLOW_TEMPLATE_SINGLE_AGENT: &str = "flw_single_agent";
pub const FLOW_TEMPLATE_SOFTWARE_TEAM: &str = "flw_software_team";

pub const DEFAULT_CORE_INSTRUCTION: &str =
    "## Global rules\n\n## Architecture guidelines\n\n## Working with the folders\n";

pub const ALL_CLI_PROVIDERS: [CliProviderId; 6] = [
    CliProviderId::ClaudeCode,
    CliProviderId::Codex,
    CliProviderId::Antigravity,
    CliProviderId::Pi,
    CliProviderId::Hermes,
    CliProviderId::OpenCode,
];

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
pub struct FlowTemplateId(pub String); // "flw_single_agent" | "flw_software_team"
impl_prefixed_id!(FlowTemplateId, "flw");

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type)]
#[serde(transparent)]
pub struct AgentId(pub String); // "agt_01J..."
impl_prefixed_id!(AgentId, "agt");

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type)]
#[serde(transparent)]
pub struct SpecId(pub String); // "spc_01J..."
impl_prefixed_id!(SpecId, "spc");

// ─── 1. PROJECTS, FOLDERS & SPECS ───────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum FolderAccessMode {
    ReadWrite,
    ReadOnly,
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
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum ProjectSpecStatus {
    Draft,
    InProgress,
    Done,
    Archived,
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
pub struct ProjectSpecVersion {
    pub id: String, // "spv_01J..."
    pub spec_id: SpecId,
    pub version: u32,
    pub markdown_body: String,
    pub author_label: String, // "user" or run/session id
    #[specta(type = specta_typescript::Number)]
    pub created_at_utc_ms: i64,
}

// ─── 2. TWO BASE FLOWS & ROLE SLOTS ─────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum BaseFlowKind {
    SingleAgent,
    SoftwareTeam,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct FlowRoleSlot {
    pub slot_key: String,
    pub label: String,
    pub description: String,
    pub required_output: Option<OutputKind>,
    pub required: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct FlowTemplate {
    pub id: FlowTemplateId,
    pub kind: BaseFlowKind,
    pub name: String,
    pub summary: String,
    pub role_slots: Vec<FlowRoleSlot>,
    pub runnable_in_current_tier: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ProjectFlowBinding {
    pub project_id: ProjectId,
    pub flow_template_id: FlowTemplateId,
    pub slot_assignments: HashMap<String, AgentId>, // slot_key -> AgentId
    #[specta(type = specta_typescript::Number)]
    pub updated_at_utc_ms: i64,
}

// ─── 3. AGENT PROFILES, PROVIDERS & VALIDATION ERRORS ───────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
pub enum CliProviderId {
    ClaudeCode,  // `claude`
    Codex,       // `codex`
    Antigravity, // `agy`
    Pi,          // `pi`
    Hermes,      // `hermes`
    OpenCode,    // `opencode`
}

impl CliProviderId {
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::ClaudeCode => "Claude Code",
            Self::Codex => "Codex",
            Self::Antigravity => "Antigravity",
            Self::Pi => "Pi",
            Self::Hermes => "Hermes",
            Self::OpenCode => "OpenCode",
        }
    }

    #[must_use]
    pub const fn binary_name(self) -> &'static str {
        match self {
            Self::ClaudeCode => "claude",
            Self::Codex => "codex",
            Self::Antigravity => "agy",
            Self::Pi => "pi",
            Self::Hermes => "hermes",
            Self::OpenCode => "opencode",
        }
    }

    #[must_use]
    pub const fn harness_class_name(self) -> &'static str {
        match self {
            Self::ClaudeCode => "ClaudeCodeHarness",
            Self::Codex => "CodexHarness",
            Self::Antigravity => "AntigravityHarness",
            Self::Pi => "PiHarness",
            Self::Hermes => "HermesHarness",
            Self::OpenCode => "OpenCodeHarness",
        }
    }

    #[must_use]
    pub fn catalog_models(self) -> Vec<CatalogModel> {
        static_catalog_models(self)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum EffortLevel {
    Low,
    Medium,
    High,
    Max,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct CatalogModel {
    pub id: String,
    pub label: String,
    pub supported_efforts: Vec<EffortLevel>, // Empty = effort dropdown disabled
}

/// Superseded by `HarnessDetection` and `HarnessDescriptor` (`harness.rs`); removed with the
/// closed provider enum in task FND-13.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DetectedProvider {
    pub id: CliProviderId,
    pub display_name: String,
    pub binary_name: String,
    pub installed: bool,
    pub version: Option<String>,
    pub resolved_path: Option<PathBuf>,
    pub catalog_models: Vec<CatalogModel>,
}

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

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OutputContract {
    Any,
    Text {
        expected_files: Vec<String>,
    },
    Code {
        check_command: Option<String>,
    },
    Data {
        json_schema: Option<serde_json::Value>,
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
        provider: CliProviderId,
        model: String,               // Catalog model ID or custom free-text string
        effort: Option<EffortLevel>, // Validated against catalog if catalog model
        system_prompt: String,
        main_prompt: String, // Supports {{brief}}, {{requirement}}, etc.
        tools: ToolPermissions,
    },
    /// Reserved for SPEC-003+ (`uv run` Python custom agents; hidden in SPEC-002 form)
    CustomProgram {
        source_path: PathBuf,
        approved_hash: Option<String>,
        recognized_framework: Option<String>,
        enabled: bool,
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
    /// Whether the command can run outside the CLI's interactive session. The registry sets
    /// it to "has `args`"; the field goes away in task FND-14.
    pub supports_inline_run: bool,
    /// Arguments that run this command without a terminal, from the harness definition file.
    /// `None` means the command only exists inside the CLI's interactive session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub args: Option<Vec<String>>,
    /// Which of the harness class's output parsers reads this command's output. The harness
    /// class gives the name its meaning; `None` means the output is shown as printed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_parser: Option<String>,
}

/// Superseded by `HarnessDescriptor` (`harness.rs`); removed with the closed provider enum in
/// task FND-13.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct HarnessClassDescriptor {
    pub provider: CliProviderId,
    pub class_name: String,
    pub display_name: String,
    pub binary_name: String,
    pub capabilities: Vec<String>,
    pub commands: Vec<HarnessCommandSpec>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ExecuteHarnessCommandRequest {
    pub command: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra_args: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ExecuteHarnessCommandResponse {
    pub agent_id: AgentId,
    pub provider: CliProviderId,
    pub harness_class: String,
    pub command: String,
    pub invoked_cli: String,
    pub live_host_output: bool,
    pub exit_code: i32,
    pub stdout: String,
    #[specta(type = specta_typescript::Number)]
    pub executed_at_utc_ms: i64,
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
    pub provider: CliProviderId,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<EffortLevel>,
    pub system_prompt: String,
    pub main_prompt: String,
    pub output_contract: OutputContract,
    pub tools: ToolPermissions,
    pub fallback_models: Vec<String>,
    pub fallback_when_judging: bool,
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
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AgentUiMetadata {
    pub category: AgentCategory,
    pub archived: bool,
    pub icon_glyph: Option<String>,
    pub icon_color: Option<String>,
    pub brain_write: bool,
    pub stop_on_repeat: bool,
    pub fallback_models: Vec<String>,
    pub fallback_when_judging: bool,
    pub quota_windows: Vec<PlanQuotaWindow>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backing_kind: Option<AgentBackingKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness_class: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_file_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capabilities: Option<Vec<String>>,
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
    #[specta(type = specta_typescript::Number)]
    pub created_at_utc_ms: i64,
    #[specta(type = specta_typescript::Number)]
    pub updated_at_utc_ms: i64,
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
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct CreateProjectRequest {
    pub name: String,
    pub description: String,
    pub root_path: PathBuf,
    pub asset_output_subdir: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct UpdateProjectRequest {
    pub name: Option<String>,
    pub description: Option<String>,
    pub asset_output_subdir: Option<String>,
    pub core_instruction: Option<String>,
    pub linked_folders: Option<Vec<LinkedFolderInput>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct CreateProjectSpecRequest {
    pub title: String,
    pub markdown_body: String,
    pub author_label: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct UpdateProjectSpecRequest {
    pub title: Option<String>,
    pub status: Option<ProjectSpecStatus>,
    pub markdown_body: Option<String>,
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
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct CopySpecToProjectResponse {
    pub written_path: PathBuf,
    pub version: u32,
    #[specta(type = specta_typescript::Number)]
    pub bytes_written: u64,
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
pub struct RunSingleAgentFlowRequest {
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
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum PromptPartOrigin {
    AgentSystem,
    ProjectInstruction,
    ProjectFolders,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ComposedPromptPart {
    pub origin: PromptPartOrigin,
    pub content: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ComposedSystemPrompt {
    pub parts: Vec<ComposedPromptPart>,
    pub rendered: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AgentUsageReference {
    pub project_id: ProjectId,
    pub project_name: String,
    pub flow_template_id: FlowTemplateId,
    pub slot_key: String,
}

// ─── 5. STATIC CATALOGS & SEEDED BASE FLOWS ─────────────────────────────────

#[must_use]
pub fn static_catalog_models(provider: CliProviderId) -> Vec<CatalogModel> {
    match provider {
        CliProviderId::ClaudeCode => vec![
            CatalogModel {
                id: "claude-opus-4-6".to_owned(),
                label: "Claude Opus 4.6".to_owned(),
                supported_efforts: vec![
                    EffortLevel::Low,
                    EffortLevel::Medium,
                    EffortLevel::High,
                    EffortLevel::Max,
                ],
            },
            CatalogModel {
                id: "claude-sonnet-4-6".to_owned(),
                label: "Claude Sonnet 4.6".to_owned(),
                supported_efforts: vec![EffortLevel::Low, EffortLevel::Medium, EffortLevel::High],
            },
            CatalogModel {
                id: "claude-haiku-5-5".to_owned(),
                label: "Claude Haiku 5.5".to_owned(),
                supported_efforts: vec![EffortLevel::Low, EffortLevel::Medium, EffortLevel::High],
            },
            CatalogModel {
                id: "claude-haiku-4-5".to_owned(),
                label: "Claude Haiku 4.5".to_owned(),
                supported_efforts: Vec::new(),
            },
        ],
        CliProviderId::Codex => vec![
            CatalogModel {
                id: "gpt-6.2-sol".to_owned(),
                label: "GPT-6.2-Sol".to_owned(),
                supported_efforts: vec![
                    EffortLevel::Low,
                    EffortLevel::Medium,
                    EffortLevel::High,
                    EffortLevel::Max,
                ],
            },
            CatalogModel {
                id: "gpt-5.4".to_owned(),
                label: "GPT-5.4".to_owned(),
                supported_efforts: vec![
                    EffortLevel::Low,
                    EffortLevel::Medium,
                    EffortLevel::High,
                    EffortLevel::Max,
                ],
            },
            CatalogModel {
                id: "gpt-5.3-codex".to_owned(),
                label: "GPT-5.3 Codex".to_owned(),
                supported_efforts: vec![EffortLevel::Low, EffortLevel::Medium, EffortLevel::High],
            },
            CatalogModel {
                id: "gpt-5.3-codex-mini".to_owned(),
                label: "GPT-5.3 Codex Mini".to_owned(),
                supported_efforts: Vec::new(),
            },
        ],
        CliProviderId::Antigravity => vec![
            CatalogModel {
                id: "gemini-4-carbon".to_owned(),
                label: "Gemini 4 Carbon (High)".to_owned(),
                supported_efforts: vec![
                    EffortLevel::Low,
                    EffortLevel::Medium,
                    EffortLevel::High,
                    EffortLevel::Max,
                ],
            },
            CatalogModel {
                id: "gemini-4-neon".to_owned(),
                label: "Gemini 4 Neon (Medium)".to_owned(),
                supported_efforts: vec![EffortLevel::Low, EffortLevel::Medium, EffortLevel::High],
            },
            CatalogModel {
                id: "gemini-3.1-pro".to_owned(),
                label: "Gemini 3.1 Pro".to_owned(),
                supported_efforts: vec![
                    EffortLevel::Low,
                    EffortLevel::Medium,
                    EffortLevel::High,
                    EffortLevel::Max,
                ],
            },
            CatalogModel {
                id: "gemini-3-flash".to_owned(),
                label: "Gemini 3 Flash".to_owned(),
                supported_efforts: vec![EffortLevel::Low, EffortLevel::Medium, EffortLevel::High],
            },
            CatalogModel {
                id: "gemini-3-flash-lite".to_owned(),
                label: "Gemini 3 Flash Lite".to_owned(),
                supported_efforts: Vec::new(),
            },
        ],
        CliProviderId::Pi => vec![
            CatalogModel {
                id: "pi-default".to_owned(),
                label: "Pi Default".to_owned(),
                supported_efforts: vec![EffortLevel::Low, EffortLevel::Medium, EffortLevel::High],
            },
            CatalogModel {
                id: "pi-fast".to_owned(),
                label: "Pi Fast".to_owned(),
                supported_efforts: Vec::new(),
            },
        ],
        CliProviderId::Hermes => vec![
            CatalogModel {
                id: "hermes-default".to_owned(),
                label: "Hermes Default".to_owned(),
                supported_efforts: vec![EffortLevel::Low, EffortLevel::Medium, EffortLevel::High],
            },
            CatalogModel {
                id: "hermes-fast".to_owned(),
                label: "Hermes Fast".to_owned(),
                supported_efforts: Vec::new(),
            },
        ],
        CliProviderId::OpenCode => vec![
            CatalogModel {
                id: "qwen3.5-4b-agentic-coder-v4-mlx".to_owned(),
                label: "qwen3.5-4b-agentic-coder-v4-mlx".to_owned(),
                supported_efforts: vec![EffortLevel::Low, EffortLevel::Medium, EffortLevel::High],
            },
            CatalogModel {
                id: "opencode-default".to_owned(),
                label: "OpenCode Default".to_owned(),
                supported_efforts: vec![EffortLevel::Low, EffortLevel::Medium, EffortLevel::High],
            },
            CatalogModel {
                id: "opencode-fast".to_owned(),
                label: "OpenCode Fast".to_owned(),
                supported_efforts: Vec::new(),
            },
        ],
    }
}

/// Returns the two immutable built-in Base Flow templates seeded on daemon startup.
#[must_use]
pub fn seeded_flow_templates() -> Vec<FlowTemplate> {
    vec![
        FlowTemplate {
            id: FlowTemplateId::new(FLOW_TEMPLATE_SINGLE_AGENT),
            kind: BaseFlowKind::SingleAgent,
            name: "Single Agent Flow".to_owned(),
            summary: "Run one configured worker agent against a brief or spec and materialize deliverables directly into the project root folder.".to_owned(),
            role_slots: vec![FlowRoleSlot {
                slot_key: "worker".to_owned(),
                label: "Worker Agent".to_owned(),
                description: "Executes one-shot tasks and writes code, markdown, or standalone assets into the project workspace.".to_owned(),
                required_output: None,
                required: true,
            }],
            runnable_in_current_tier: true,
        },
        FlowTemplate {
            id: FlowTemplateId::new(FLOW_TEMPLATE_SOFTWARE_TEAM),
            kind: BaseFlowKind::SoftwareTeam,
            name: "Software Team Flow".to_owned(),
            summary: "Four-role engineering team (Spec Writer, Planner, Developer, QA Reviewer loop) with strict output-contract handoffs.".to_owned(),
            role_slots: vec![
                FlowRoleSlot {
                    slot_key: "spec_writer".to_owned(),
                    label: "Spec Writer".to_owned(),
                    description: "Turns a raw brief into a structured technical specification document.".to_owned(),
                    required_output: Some(OutputKind::Text),
                    required: true,
                },
                FlowRoleSlot {
                    slot_key: "planner".to_owned(),
                    label: "Planner".to_owned(),
                    description: "Produces structured JSON task plans and acceptance criteria from the spec.".to_owned(),
                    required_output: Some(OutputKind::Data),
                    required: true,
                },
                FlowRoleSlot {
                    slot_key: "developer".to_owned(),
                    label: "Developer".to_owned(),
                    description: "Implements code changes in the project workspace and runs verification checks.".to_owned(),
                    required_output: Some(OutputKind::Code),
                    required: true,
                },
                FlowRoleSlot {
                    slot_key: "qa_reviewer".to_owned(),
                    label: "QA Reviewer".to_owned(),
                    description: "Audits the developer diff and emits an Approve/Reject verdict inside the review loop.".to_owned(),
                    required_output: Some(OutputKind::Verdict),
                    required: true,
                },
            ],
            runnable_in_current_tier: false,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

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
            OutputContract::Data { json_schema: None }.kind(),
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
    fn seeded_templates_have_expected_ids_and_slots() {
        let templates = seeded_flow_templates();
        assert_eq!(templates.len(), 2);
        assert_eq!(templates[0].id.as_str(), FLOW_TEMPLATE_SINGLE_AGENT);
        assert!(templates[0].runnable_in_current_tier);
        assert_eq!(templates[0].role_slots.len(), 1);
        assert_eq!(templates[0].role_slots[0].slot_key, "worker");
        assert_eq!(templates[0].role_slots[0].required_output, None);

        assert_eq!(templates[1].id.as_str(), FLOW_TEMPLATE_SOFTWARE_TEAM);
        assert!(!templates[1].runnable_in_current_tier);
        assert_eq!(templates[1].role_slots.len(), 4);
        assert_eq!(
            templates[1].role_slots[0].required_output,
            Some(OutputKind::Text)
        );
        assert_eq!(
            templates[1].role_slots[1].required_output,
            Some(OutputKind::Data)
        );
        assert_eq!(
            templates[1].role_slots[2].required_output,
            Some(OutputKind::Code)
        );
        assert_eq!(
            templates[1].role_slots[3].required_output,
            Some(OutputKind::Verdict)
        );
    }
}
