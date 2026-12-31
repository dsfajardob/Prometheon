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
crate::impl_branded_id!(HarnessId);

/// What a harness class can do. Declared by the class in code, because each flag promises that
/// the class implements it. Callers branch on these flags, never on which harness it is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(default)]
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
    /// Offers the switch for its CLI's own sub-agents: a run with the switch off cannot start
    /// them. Whether they can be read is `CliHarnessBackend::reports_sub_agents`.
    pub sub_agents: bool,
    /// Has a command that reports subscription plan windows.
    pub plan_windows: bool,
    /// Can list its models at run time.
    pub list_models: bool,
    /// Can produce image assets itself.
    pub asset_generation: bool,
    /// Supports reasoning effort or thinking output.
    pub reasoning: bool,
    /// Can resume an earlier CLI session by session id.
    pub session_resume: bool,
    /// Can fork an earlier CLI session into a new session.
    pub session_fork: bool,
    /// Reports invocation cost metrics.
    pub cost_reporting: bool,
    /// Provides built-in web search or fetch tools.
    pub web_tools: bool,
    /// Supports declarative permission rules.
    pub permission_rules: bool,
    /// Supports connecting to or hosting a local model server.
    pub local_model_server: bool,
    /// Its stream reports a tool call when the call starts, before it finishes, so a silent
    /// stretch outside any call means the CLI is idle. Without it, silence only warns.
    pub live_tool_events: bool,
    /// Holds a run to the tool limits it is given (no edit, no shell, no web when they are
    /// off), confirmed for a checked version. Only then may a chat reply run on it. Such a
    /// read-only run can still read every file the person can (it runs as the person):
    /// read-only means it changes nothing.
    pub holds_tool_limits: bool,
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
    /// The CLI's own tools that wait on or poll something, never counted as repeats by the
    /// loop guard. From the definition file.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub polling_tools: Vec<String>,
    /// How this CLI is asked to split one task between several agents of its own, from its
    /// class (`CliHarnessBackend::multi_agent_way`). `None`: the CLI has no way, and an agent
    /// on it shows no Multi-agent switch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub multi_agent: Option<MultiAgentWay>,
}

/// How a CLI is asked to use several agents of its own for one task (the node's Multi-agent
/// switch). The daemon adds `prompt_line` as the last part of a work run's prompt, so the
/// recorded prompt holds it; the class's command line does not change.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct MultiAgentWay {
    /// The sentence added to the task, in the words this CLI's docs use to ask for
    /// sub-agents. Sent to the CLI, so it is not translated.
    pub prompt_line: String,
    /// The CLI's own docs say this way spends the plan much faster than one agent.
    #[serde(default)]
    pub quota_heavy: bool,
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
    /// Folders the agent may read but must not change. A harness class passes a write-deny
    /// flag for them only where its CLI's own help confirms one (D-058); otherwise it does not
    /// pass them at all.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_only_dirs: Option<Vec<PathBuf>>,
    /// MCP servers to give the CLI for this run. Empty unless the harness's capabilities say
    /// `mcp`. The harness class turns them into its CLI's own flags or config file.
    pub mcp_servers: Vec<McpServerSpec>,
    /// A folder that exists only for this run. Files the command line needs go here.
    pub scratch_dir: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fork_session: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stdin_prompt: Option<String>,
    /// The workspace the run belongs to, when known. A harness that keeps its own session
    /// records puts them inside it, at a folder from `WorkspacePaths`; without it they are kept
    /// nowhere.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_root: Option<PathBuf>,
    /// The agent's switch for its CLI's own sub-agents as its layers resolve it. `None`: no
    /// layer set it, and the CLI class's default applies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sub_agents: Option<bool>,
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
    /// The names of the user's variables the process may inherit, as the environment filter
    /// decided them (`EnvAuditSummary::passed`): the adapter starts the process without every
    /// other inherited variable, before `clean_run_env()`, `remove` and `set` apply. `None`
    /// inherits all of them. Read from `HarnessCommandLine::env` only; ignored anywhere else.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inherit_only: Option<Vec<String>>,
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
/// the agent's `env_names` keeps them (`env.inherit_only`, set by the daemon); then the
/// harness's `clean_run_env()`; then `env` of this command line. Later steps win.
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

/// The counts a usage report left out. They read 0 in its `usage` and are "not reported", never
/// 0 (FTR-USAGE).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum UnreportedTokens {
    Input,
    Output,
    InputAndOutput,
}

impl UnreportedTokens {
    /// The counts of a report that are missing; `None` when both are there.
    #[must_use]
    pub const fn of(input: Option<u64>, output: Option<u64>) -> Option<Self> {
        match (input.is_none(), output.is_none()) {
            (true, true) => Some(Self::InputAndOutput),
            (true, false) => Some(Self::Input),
            (false, true) => Some(Self::Output),
            (false, false) => None,
        }
    }

    #[must_use]
    pub const fn input(self) -> bool {
        matches!(self, Self::Input | Self::InputAndOutput)
    }

    #[must_use]
    pub const fn output(self) -> bool {
        matches!(self, Self::Output | Self::InputAndOutput)
    }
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
    /// Incremental text delta streamed by the agent.
    TextDelta {
        text: String,
    },
    /// One message of the agent ended: the text since the previous `MessageEnded` (or since the
    /// start) was one message. A class sends it when its CLI's final answer joins every message
    /// of the run (Antigravity's `result.response` joins its `agent_response` steps), so the
    /// runner hands in only the last message that had words; the earlier ones stay in the run's
    /// log and live text. A class that never sends it is read as before.
    MessageEnded,
    /// The agent's reasoning, when the harness streams it.
    Reasoning {
        text: String,
    },
    /// Incremental reasoning delta streamed by the agent.
    ReasoningDelta {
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
    /// A diagnostic or progress log line emitted by the harness subprocess.
    LogLine {
        line: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source: Option<StreamSource>,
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
        cache_write_tokens: Option<u64>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            alias = "cache_read_tokens"
        )]
        #[specta(type = Option<specta_typescript::Number>)]
        cached_input_tokens: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[specta(type = Option<specta_typescript::Number>)]
        reasoning_tokens: Option<u64>,
        /// The cost the CLI itself reported, in US dollars.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[specta(type = Option<specta_typescript::Number>)]
        cost_usd: Option<f64>,
        /// The counts of `usage` the CLI left out; absent when it reported both.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        not_reported: Option<UnreportedTokens>,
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
    /// How much of a plan window the CLI says is used (FTR-METER).
    PlanWindow {
        sample: crate::PlanWindowSample,
    },
    /// A rate-limit, quota, or budget limit was reached during the invocation.
    LimitHit {
        kind: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[specta(type = Option<specta_typescript::Number>)]
        reset_unix_ms: Option<u64>,
    },
    /// The id to pass back in `ConversationMode::Resume` or `Fork`.
    Conversation {
        conversation_id: String,
    },
    /// A CLI session started and reported its session identifier.
    SessionStarted {
        session_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        /// How the CLI says this run is paid (FTR-PRICING), derived by its class: `Unknown` for
        /// a value it does not recognise. Absent when the CLI says nothing.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        billing: Option<crate::BillingClass>,
    },
    /// The final answer of the invocation.
    Result {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        json: Option<serde_json::Value>,
    },
    /// Explicit final completion event of the stream.
    Final {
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
    /// An unrecognized stream event preserved with its optional raw payload.
    UnknownEvent {
        kind: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        raw: Option<String>,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked_versions: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked_version_notice: Option<String>,
}

/// One harness's descriptor paired with its detected state on this computer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct HarnessOverview {
    pub descriptor: HarnessDescriptor,
    pub detection: HarnessDetection,
}

/// Models discovered directly from a local CLI binary via its model-listing command or RPC.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DiscoveredModels {
    pub models: Vec<HarnessModelDef>,
    pub default_model: Option<String>,
}

/// Full outcome of one provider detection sweep: binary detections plus any live CLI-reported
/// models and plan quota windows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProviderProbeBatch {
    pub detections: Vec<HarnessDetection>,
    pub discovered_models: BTreeMap<HarnessId, DiscoveredModels>,
    pub plan_windows: Vec<(HarnessId, crate::PlanWindowSample, i64)>,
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

/// Why an invocation failed, in terms every harness and runtime shares. The runner maps each
/// adapter failure to exactly one class and stores it with the invocation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum AdapterErrorClass {
    /// The invocation ran past its time budget.
    Timeout,
    /// The provider refused for rate or quota reasons.
    RateLimit,
    /// The requested model is unknown to the CLI or provider.
    ModelNotFound,
    /// A local model server (an OpenAI-compatible endpoint on this machine) did not answer.
    LocalServerUnreachable,
    /// The tool (MCP) server given to the CLI did not answer.
    ToolServerUnreachable,
    /// The output still broke its contract after the repair attempt.
    InvalidOutput,
    /// The user or the run cancelled the invocation.
    Cancelled,
    /// The harness cannot do what the invocation asked of it.
    ProviderNotSupported,
    /// The process stopped producing output while still alive.
    Stuck,
    /// Anything else: a bug or an unexpected failure of Prometheon itself.
    InternalError,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::HarnessDefinitionFile;

    #[test]
    fn adapter_error_classes_use_snake_case_wire_names() -> Result<(), serde_json::Error> {
        let cases = [
            (AdapterErrorClass::Timeout, "timeout"),
            (AdapterErrorClass::RateLimit, "rate_limit"),
            (AdapterErrorClass::ModelNotFound, "model_not_found"),
            (
                AdapterErrorClass::LocalServerUnreachable,
                "local_server_unreachable",
            ),
            (
                AdapterErrorClass::ToolServerUnreachable,
                "tool_server_unreachable",
            ),
            (AdapterErrorClass::InvalidOutput, "invalid_output"),
            (AdapterErrorClass::Cancelled, "cancelled"),
            (
                AdapterErrorClass::ProviderNotSupported,
                "provider_not_supported",
            ),
            (AdapterErrorClass::Stuck, "stuck"),
            (AdapterErrorClass::InternalError, "internal_error"),
        ];
        for (class, wire) in cases {
            assert_eq!(serde_json::to_value(class)?, serde_json::json!(wire));
            assert_eq!(
                serde_json::from_value::<AdapterErrorClass>(serde_json::json!(wire))?,
                class
            );
        }
        Ok(())
    }

    #[test]
    fn harness_definitions_deserialize_backward_compatibly() -> Result<(), serde_json::Error> {
        let manifests = [
            include_str!("../../../definitions/harnesses/Antigravity.json"),
            include_str!("../../../definitions/harnesses/ClaudeCode.json"),
            include_str!("../../../definitions/harnesses/Codex.json"),
            include_str!("../../../definitions/harnesses/Hermes.json"),
            include_str!("../../../definitions/harnesses/OpenCode.json"),
            include_str!("../../../definitions/harnesses/Pi.json"),
        ];
        for raw in manifests {
            let def: HarnessDefinitionFile = serde_json::from_str(raw)?;
            assert!(!def.harness_class.is_empty());
            // A harness may ship no models (the CLI's own default), but never a default that
            // is not listed.
            assert!(
                def.default_model
                    .is_none_or(|id| def.models.iter().any(|model| model.id == id))
            );
        }

        let empty_caps: HarnessCapabilities = serde_json::from_str("{}")?;
        assert_eq!(empty_caps, HarnessCapabilities::default());

        let legacy_caps: HarnessCapabilities = serde_json::from_str(
            r#"{"structured_stream":true,"mcp":true,"reasoning":true,"local_model_server":true}"#,
        )?;
        assert!(legacy_caps.structured_stream);
        assert!(legacy_caps.mcp);
        assert!(legacy_caps.reasoning);
        assert!(legacy_caps.local_model_server);
        assert!(!legacy_caps.cost_reporting);
        assert!(!legacy_caps.permission_rules);

        let legacy_detection: HarnessDetection = serde_json::from_str(
            r#"{"harness_id":"Codex","installed":true,"version":"0.177.1","login":"signed_in"}"#,
        )?;
        assert_eq!(legacy_detection.checked_versions, None);
        assert_eq!(legacy_detection.checked_version_notice, None);

        let legacy_invocation: AgentInvocation = serde_json::from_str(
            r#"{
                "system_prompt":"sys",
                "prompt":"task",
                "conversation":{"mode":"fresh"},
                "permissions":{"read":true,"edit":false,"shell":false,"web":false,"library_item_ids":[]},
                "working_dir":"/tmp/work",
                "extra_dirs":[],
                "mcp_servers":[],
                "scratch_dir":"/tmp/scratch"
            }"#,
        )?;
        assert_eq!(legacy_invocation.resume_session_id, None);
        assert_eq!(legacy_invocation.fork_session, None);
        assert_eq!(legacy_invocation.stdin_prompt, None);
        Ok(())
    }

    #[test]
    fn harness_stream_event_variants_and_usage_cache_fields_roundtrip()
    -> Result<(), serde_json::Error> {
        let events = vec![
            HarnessStreamEvent::Text {
                text: "hello".to_owned(),
            },
            HarnessStreamEvent::TextDelta {
                text: "hel".to_owned(),
            },
            HarnessStreamEvent::Reasoning {
                text: "thinking".to_owned(),
            },
            HarnessStreamEvent::ReasoningDelta {
                text: "thin".to_owned(),
            },
            HarnessStreamEvent::ToolCall {
                name: "read_file".to_owned(),
                summary: "README.md".to_owned(),
                call_id: Some("c1".to_owned()),
            },
            HarnessStreamEvent::ToolResult {
                name: "read_file".to_owned(),
                ok: true,
                summary: "ok".to_owned(),
                call_id: Some("c1".to_owned()),
            },
            HarnessStreamEvent::LogLine {
                line: "starting".to_owned(),
                source: Some(StreamSource::Stderr),
            },
            HarnessStreamEvent::Usage {
                usage: TokenUsage {
                    input_tokens: 120,
                    output_tokens: 45,
                },
                scope: UsageScope::Delta,
                model: Some("claude-sonnet-4-6".to_owned()),
                cache_write_tokens: Some(40),
                cached_input_tokens: Some(300),
                reasoning_tokens: Some(12),
                cost_usd: Some(0.015),
                not_reported: None,
            },
            HarnessStreamEvent::Asset {
                path: PathBuf::from("out/hero.png"),
                kind: Some(AssetKind::Image),
            },
            HarnessStreamEvent::Quota {
                status: QuotaStatus::Warning {
                    message: "80% used".to_owned(),
                },
            },
            HarnessStreamEvent::LimitHit {
                kind: "rate_limit".to_owned(),
                message: Some("429".to_owned()),
                reset_unix_ms: Some(1_797_000_000_000),
            },
            HarnessStreamEvent::Conversation {
                conversation_id: "conv_1".to_owned(),
            },
            HarnessStreamEvent::SessionStarted {
                session_id: "sess_1".to_owned(),
                model: Some("gpt-5.4".to_owned()),
                billing: None,
            },
            HarnessStreamEvent::Result {
                text: "done".to_owned(),
                json: Some(serde_json::json!({ "ok": true })),
            },
            HarnessStreamEvent::Final {
                text: "final".to_owned(),
                json: None,
            },
            HarnessStreamEvent::MessageEnded,
            HarnessStreamEvent::Error {
                message: "boom".to_owned(),
            },
            HarnessStreamEvent::Unknown {
                kind: "custom".to_owned(),
            },
            HarnessStreamEvent::UnknownEvent {
                kind: "legacy_ping".to_owned(),
                raw: Some("{\"type\":\"legacy_ping\"}".to_owned()),
            },
        ];

        for ev in &events {
            let encoded = serde_json::to_string(ev)?;
            let decoded: HarnessStreamEvent = serde_json::from_str(&encoded)?;
            assert_eq!(&decoded, ev);
        }
        // The message boundary is a bare tag on the wire.
        assert_eq!(
            serde_json::to_value(HarnessStreamEvent::MessageEnded)?,
            serde_json::json!({ "type": "message_ended" })
        );

        let aliased_usage: HarnessStreamEvent = serde_json::from_str(
            r#"{
                "type":"usage",
                "usage":{"input_tokens":100,"output_tokens":20},
                "scope":"total",
                "cache_write_tokens":25,
                "cache_read_tokens":500
            }"#,
        )?;
        assert_eq!(
            aliased_usage,
            HarnessStreamEvent::Usage {
                usage: TokenUsage {
                    input_tokens: 100,
                    output_tokens: 20,
                },
                scope: UsageScope::Total,
                model: None,
                cache_write_tokens: Some(25),
                cached_input_tokens: Some(500),
                reasoning_tokens: None,
                cost_usd: None,
                not_reported: None,
            }
        );
        Ok(())
    }
}
