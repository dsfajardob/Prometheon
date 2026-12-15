//! Harness contracts: everything the rest of the system needs to know about a CLI harness
//! without knowing which CLI it is (IMPLEMENTATION_PLAN.md §2.3, §2.7).
//!
//! What a harness *does* is code: one struct per CLI implementing
//! [`crate::CliHarnessBackend`]. What a harness *offers* is data: its model catalog and its
//! personalized commands come from `definitions/harnesses/<harness_id>.json` and reach the
//! rest of the system as a [`HarnessDescriptor`].
//!
//! This module holds types only. No logic, no I/O.

use std::{collections::BTreeMap, fmt, path::PathBuf};

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{
    AssetKind, EffortId, HarnessCommandSpec, HarnessModelDef, QuotaStatus, TokenUsage,
    ToolPermissions,
};

/// Open identifier of a CLI harness, validated against the `HarnessRegistry` rather than a
/// closed enum, so a new CLI is a harness class plus a definition file.
///
/// The six shipped harnesses keep the spelling already on the wire and in stored agent files
/// (`ClaudeCode`, `Codex`, `Antigravity`, `Pi`, `Hermes`, `OpenCode`).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type)]
#[serde(transparent)]
pub struct HarnessId(pub String);

impl HarnessId {
    #[must_use]
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for HarnessId {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for HarnessId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<&str> for HarnessId {
    fn from(value: &str) -> Self {
        Self(value.to_owned())
    }
}

impl From<String> for HarnessId {
    fn from(value: String) -> Self {
        Self(value)
    }
}

/// What a harness class can do. Declared by the class in code, because each flag promises that
/// the class implements it. Callers branch on these flags, never on which harness it is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct HarnessCapabilities {
    /// Emits machine-readable stream lines that `parse_stream_line` understands.
    pub structured_stream: bool,
    /// Takes a system prompt separately from the task prompt.
    pub system_prompt: bool,
    /// Can continue an earlier conversation by id.
    pub resume: bool,
    /// Can branch a new conversation off an earlier one.
    pub fork: bool,
    /// Streams its reasoning as separate events.
    pub reasoning_stream: bool,
    /// Accepts per-run MCP servers (the transport for agent tools).
    pub mcp: bool,
    /// Can start its own sub-agents.
    pub sub_agents: bool,
    /// Has a command that reports subscription plan windows.
    pub plan_windows: bool,
    /// Can list its models at run time.
    pub list_models: bool,
    /// Can produce image assets itself.
    pub asset_generation: bool,
}

/// One harness as the rest of the system sees it: the class's identity and capabilities merged
/// with the data of its definition file. Built by the `HarnessRegistry`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct HarnessDescriptor {
    pub harness_id: HarnessId,
    /// The harness class that implements this CLI, as agent and harness files name it.
    pub harness_class: String,
    pub display_name: String,
    pub binary_name: String,
    pub capabilities: HarnessCapabilities,
    pub commands: Vec<HarnessCommandSpec>,
    pub models: Vec<HarnessModelDef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_model: Option<String>,
    /// One line telling the user how to install the CLI.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install_hint: Option<String>,
    /// CLI version range this harness class was checked with, as free text (`>=2.1 <3`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked_versions: Option<String>,
}

/// How an invocation relates to earlier conversations of the same harness.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum ConversationMode {
    /// A new conversation with no memory of earlier ones.
    #[default]
    Fresh,
    /// Continue the conversation with this harness-issued id.
    Resume { conversation_id: String },
    /// Start a new conversation that begins with the history of this one.
    Fork { conversation_id: String },
}

/// Everything a harness class needs to build the command line of one agent run. It is already
/// resolved: prompts are rendered and overrides are applied before it reaches the harness.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AgentInvocation {
    /// Model id from the harness catalog. `None` means the CLI's own default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<EffortId>,
    pub system_prompt: String,
    pub prompt: String,
    pub conversation: ConversationMode,
    pub permissions: ToolPermissions,
    /// The folder the agent works in. The adapter also makes it the process's directory.
    pub working_dir: PathBuf,
    /// Other folders the agent may read or change, for projects with several linked folders.
    pub extra_dirs: Vec<PathBuf>,
    /// MCP servers to give the CLI for this run. Empty unless the harness's capabilities say
    /// `mcp`. The harness class turns them into its CLI's own flags or config file.
    pub mcp_servers: Vec<McpServerSpec>,
    /// A folder that exists only for this run. Files the command line needs go here.
    pub scratch_dir: PathBuf,
}

/// Changes to the environment a subprocess inherits from the user. The values are run facts
/// (ids, paths, switches that silence colors or pagers), never the user's credentials: the CLI
/// finds those in the inherited environment itself. `remove` applies before `set`, so a name in
/// both ends up set.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct EnvChanges {
    #[serde(default)]
    pub set: BTreeMap<String, String>,
    /// Names of inherited variables to remove.
    #[serde(default)]
    pub remove: Vec<String>,
}

/// An MCP server described without any CLI's config format. The server process inherits the
/// run's environment only for the names listed, which is how it receives the run's ticket.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct McpServerSpec {
    pub name: String,
    pub command: String,
    pub args: Vec<String>,
    /// Names of environment variables the CLI must pass on to the server. Names only.
    pub env_names: Vec<String>,
}

/// A file the adapter writes before it starts the process. It lets a pure command-line
/// builder ask for a config file without doing I/O itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ScratchFile {
    /// Path relative to the run's scratch folder.
    pub relative_path: String,
    pub contents: String,
}

/// A command line ready to spawn. `program` is the binary name; the adapter resolves it to the
/// detected path. Arguments are discrete and never pass through a shell.
///
/// The adapter builds the environment in this order: the user's environment (a CLI needs it
/// to find the user's own login), without the variables the environment filter hides unless
/// the agent's `env_names` keeps them; then the harness's `clean_run_env()`; then `env` of
/// this command line. Later steps win.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct HarnessCommandLine {
    pub program: String,
    pub args: Vec<String>,
    pub env: EnvChanges,
    /// Files to write under the run's scratch folder before the process starts.
    pub scratch_files: Vec<ScratchFile>,
    /// Text piped to standard input, for CLIs that read the prompt there. `None` closes stdin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stdin: Option<String>,
}

/// Which stream of the subprocess a line came from. CLIs differ in what they print where
/// (progress and rate-limit notices often arrive on stderr), so the harness class is told.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum StreamSource {
    Stdout,
    Stderr,
}

/// Whether a usage figure is what was spent since the previous usage event or the running
/// total of the invocation. A harness reports whichever its CLI prints; the runner folds both.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum UsageScope {
    Delta,
    Total,
}

/// The meaning of one line of harness output, in terms every harness shares. A line a harness
/// does not understand becomes `Unknown`, so it is counted and never dropped silently.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HarnessStreamEvent {
    /// Text the agent wrote for the reader.
    Text {
        text: String,
    },
    /// The agent's reasoning, when the harness streams it.
    Reasoning {
        text: String,
    },
    /// The agent started using a tool. `call_id` pairs it with its result when the CLI runs
    /// tools in parallel.
    ToolCall {
        name: String,
        summary: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        call_id: Option<String>,
    },
    /// A tool finished.
    ToolResult {
        name: String,
        ok: bool,
        summary: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        call_id: Option<String>,
    },
    /// Tokens spent. `usage.input_tokens` counts fresh input, including what the provider wrote
    /// to its cache; input served FROM the cache is reported separately in `cached_input_tokens`.
    /// The optional figures are absent when the CLI reported nothing.
    Usage {
        usage: TokenUsage,
        scope: UsageScope,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[specta(type = Option<specta_typescript::Number>)]
        cached_input_tokens: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[specta(type = Option<specta_typescript::Number>)]
        reasoning_tokens: Option<u64>,
        /// The cost the CLI itself reported, in US dollars.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[specta(type = Option<specta_typescript::Number>)]
        cost_usd: Option<f64>,
    },
    /// The agent produced a file worth keeping (a picture, a document).
    Asset {
        path: PathBuf,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        kind: Option<AssetKind>,
    },
    Quota {
        status: QuotaStatus,
    },
    /// The id to pass back in `ConversationMode::Resume` or `Fork`.
    Conversation {
        conversation_id: String,
    },
    /// The final answer of the invocation.
    Result {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        json: Option<serde_json::Value>,
    },
    Error {
        message: String,
    },
    /// A structured line of a kind this harness class does not map.
    Unknown {
        kind: String,
    },
}

/// What a finished subprocess printed. Input of the pure output parsers.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct HarnessCommandOutput {
    /// `None` when the process was ended by a signal or by the timeout.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    /// True when the bounded timeout ended the process.
    pub timed_out: bool,
    pub stdout: String,
    pub stderr: String,
}

/// What the daemon found on this computer for one harness.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct HarnessDetection {
    pub harness_id: HarnessId,
    pub installed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_path: Option<PathBuf>,
    pub login: LoginState,
}

/// One harness's descriptor paired with its detected state on this computer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct HarnessOverview {
    pub descriptor: HarnessDescriptor,
    pub detection: HarnessDetection,
}

/// Result of a harness's sign-in probe.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum LoginState {
    SignedIn,
    SignedOut,
    /// The harness has no probe, or its answer could not be read.
    #[default]
    Unknown,
}

/// How a fact or meter should read at a glance. Maps to the `--status-*` tokens in the UI.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ReportTone {
    #[default]
    Neutral,
    Good,
    Warning,
    Critical,
}

/// One labelled value of a command report (`Version` / `2.1.0`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ReportFact {
    pub label: String,
    pub value: String,
    pub tone: ReportTone,
}

/// One bounded quantity of a command report, such as a subscription plan window.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ReportMeter {
    pub label: String,
    /// 0 to 100.
    pub used_percent: u8,
    /// When the window resets, if the CLI gave a time that could be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub resets_at_utc_ms: Option<i64>,
    /// The CLI's own wording next to the meter (`resets in 3h 12m`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    pub tone: ReportTone,
}

/// A block of a command report. Harness classes parse their CLI's output into these; harness
/// screens render each kind with their own command displays.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum HarnessReportSection {
    Facts {
        title: String,
        items: Vec<ReportFact>,
    },
    Meters {
        title: String,
        meters: Vec<ReportMeter>,
    },
    Table {
        title: String,
        columns: Vec<String>,
        rows: Vec<Vec<String>>,
    },
    Diff {
        title: String,
        patch: String,
    },
    Text {
        title: String,
        body: String,
    },
}

/// Request body to preview the command line a harness class builds for one invocation.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct InvocationPreviewRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<EffortId>,
    pub system_prompt: String,
    pub prompt: String,
}

/// The command line a harness class builds for a previewed invocation.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct InvocationPreview {
    pub program: String,
    pub args: Vec<String>,
}

/// Request body to run one personalized command of a harness for real.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct RunHarnessCommandRequest {
    pub command: String,
}

/// The outcome of running one personalized command of a harness for real.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct HarnessCommandReport {
    pub harness_id: HarnessId,
    /// The command as the definition file names it (`/usage`).
    pub command: String,
    /// The command line that ran, for display.
    pub invoked: String,
    /// `None` when the process was ended by a signal or by the timeout.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    /// True when the bounded timeout ended the process.
    pub timed_out: bool,
    #[specta(type = specta_typescript::Number)]
    pub executed_at_utc_ms: i64,
    /// Parsed blocks. Empty when the harness class could not read the output; the screen then
    /// shows `raw`.
    pub sections: Vec<HarnessReportSection>,
    /// The output as printed (stdout followed by stderr), always present so nothing is hidden by
    /// parsing.
    pub raw: String,
}
