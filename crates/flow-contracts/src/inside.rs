//! The inside of a run (FTR-INSIDE): the sub-agents a CLI started within one invocation and
//! the processes that ran below it.
//!
//! Where it lives: only in the workspace store (`<workspace>/.prometheon/store.db`, tables
//! `sub_runs` and `run_processes`), never under `FLOW_DATA_DIR` (hard constraint 8). The live
//! picture ([`InsideChangedEvent`]) is an ephemeral frame and is stored nowhere.
//!
//! Tokens are counted once. An invocation's own usage (`InvocationResult::usage`, the
//! `invocation_usage` rows) is the one figure a sum reads. A sub-agent's tokens
//! ([`SubRunRecord::tokens`]) are a breakdown beside that figure and no reader ever adds them
//! to it. How the two stand to each other is [`SubAgentTokenAccounting`]:
//! - `IncludedInParent`: the CLI's total already has its sub-agents. Nothing is added.
//! - `AddedSeparately`: the CLI's total leaves them out. The daemon adds each sub-agent's last
//!   report to the invocation's usage, once, when it writes the invocation.
//! - `NotReported`: nothing is added. The invocation's usage may be short of what its
//!   sub-agents used, and every sum that holds it must name the run.
//!
//! Three parties share these types:
//! - A harness class reads its CLI's lines into [`SubAgentStreamEvent`]s
//!   (`CliHarnessBackend::parse_sub_agent_line`), beside `parse_stream_line`, whose result
//!   stays what it was.
//! - The adapter that runs the CLI adds what no stream line carries (the watched processes,
//!   sub-agent events read outside the stream) as [`HarnessInsideNote`] lines on its log
//!   channel.
//! - The daemon folds both into [`SubRunRecord`]s and [`RunProcessRecord`]s, stores them and
//!   serves them ([`InvocationInsideResponse`], [`SubRunDetailResponse`]).

use std::{fmt, num::NonZeroU32};

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::catalog::SubAgentTokenAccounting;
use crate::harness::HarnessStreamEvent;
use crate::live::{LiveToolCall, LiveWorkerState};
use crate::session_runtime::InspectableBlobRef;
use crate::{LibraryItemId, impl_branded_id};

/// The longest program name kept for a watched process ([`RunProcessRecord::command`]), in
/// characters. A process's command line is never kept.
pub const PROCESS_COMMAND_MAX_CHARS: usize = 300;

/// How many sub-agents at work one [`InsideChangedEvent`] describes; more are counted only.
pub const INSIDE_LIVE_WINDOW: usize = 16;

/// Start of a log line that carries a [`HarnessInsideNote`]. Only a line of the adapter's own
/// stream (`LogStream::System`) is read as one, so a CLI cannot forge it in its output.
pub const HARNESS_INSIDE_LINE_PREFIX: &str = "[harness] inside ";

/// The tools of the agent tool transport with which a program names its own sub-agents. Their
/// arguments are [`SubAgentStart`] and [`SubAgentEnd`]. Like `task_progress` they are no
/// `AgentToolName`: they need no grant and only describe the caller's own invocation.
pub const TASK_SUB_STARTED_TOOL_NAME: &str = "task_sub_started";
pub const TASK_SUB_ENDED_TOOL_NAME: &str = "task_sub_ended";

/// One sub-agent of one invocation, as the store names it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type)]
#[serde(transparent)]
pub struct SubRunId(pub String);
impl_branded_id!(SubRunId);

/// Where a sub-agent stands, as stored.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum SubRunState {
    /// Its start was seen and nothing of its work yet.
    #[default]
    Starting,
    /// Thinking, writing or calling a tool. What exactly is in the live picture only.
    Working,
    Done,
    Failed,
    /// It was at work when its run was cancelled, timed out or cut ("stopped with its run").
    /// The tokens seen until then are kept and marked incomplete.
    StoppedWithRun,
    /// Its run ended by itself and the CLI never said that this sub-agent ended.
    EndNotReported,
}

impl SubRunState {
    /// True while the sub-agent can still do something.
    #[must_use]
    pub const fn is_active(self) -> bool {
        matches!(self, Self::Starting | Self::Working)
    }

    /// The state it has once its run is over: a sub-agent still at work becomes
    /// [`Self::StoppedWithRun`] when the run was cut and [`Self::EndNotReported`] when the run
    /// ended by itself. An ended sub-agent keeps its state.
    #[must_use]
    pub const fn at_run_end(self, run_was_cut: bool) -> Self {
        match (self.is_active(), run_was_cut) {
            (false, _) => self,
            (true, true) => Self::StoppedWithRun,
            (true, false) => Self::EndNotReported,
        }
    }
}

/// Whether the agent that started a sub-agent waited for it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum SubRunMode {
    /// The starter waited for its answer. Also what a CLI that does not say is taken to mean.
    #[default]
    Sync,
    /// It ran beside its starter.
    Background,
}

/// What a CLI said one sub-agent used. A count the CLI did not give is `None`, never 0. Each
/// count means what the same count means in the CLI's own usage reports
/// (`HarnessStreamEvent::Usage`), so the daemon can add them field by field.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize, Type)]
pub struct SubRunTokens {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub input_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub output_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub cached_input_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub cache_write_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub reasoning_tokens: Option<u64>,
    /// The one figure of a CLI that gives a sub-agent's total and no split.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub total_tokens: Option<u64>,
    /// What the CLI says the sub-agent cost, when it says. Never worked out here. It follows
    /// the tokens: added to the run where they are added, a part of the run's cost otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub cost_usd: Option<f64>,
}

impl SubRunTokens {
    /// Input plus output where the CLI gave either, else its single total. `None`: the CLI
    /// reported no count at all.
    #[must_use]
    pub fn total(&self) -> Option<u64> {
        match (self.input_tokens, self.output_tokens) {
            (None, None) => self.total_tokens,
            (input, output) => Some(input.unwrap_or(0).saturating_add(output.unwrap_or(0))),
        }
    }
}

/// One sub-agent a CLI started inside an invocation: a row of `sub_runs` in the workspace
/// store. Build one from [`SubRunRecord::started`], so a field added later breaks no caller.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct SubRunRecord {
    pub id: SubRunId,
    /// The invocation (one run of a CLI) it ran inside.
    pub invocation_id: String,
    /// The sub-agent that started it. `None`: the run's own agent did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_sub_run_id: Option<SubRunId>,
    /// 1 when the run's own agent started it, 2 when a sub-agent of depth 1 did, and so on.
    pub depth: u32,
    /// The CLI's own id for it, unique within its invocation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cli_ref: Option<String>,
    /// Its kind as the CLI names it (`Explore`, `general-purpose`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// Its name as the CLI gives it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The Library item its kind or name stands for, when exactly one matches.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub library_item_id: Option<LibraryItemId>,
    /// What it was asked to do, in one line (`live_line`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    /// The whole prompt it was given. Left out of lists and events; [`SubRunDetailResponse`]
    /// has it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    /// What it gave back. Left out of lists and events.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<String>,
    pub state: SubRunState,
    pub mode: SubRunMode,
    #[specta(type = specta_typescript::Number)]
    pub started_at_utc_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub ended_at_utc_ms: Option<i64>,
    /// `None`: the CLI reported no tokens for it ("not reported"), which is not zero.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens: Option<SubRunTokens>,
    /// True when it was cut before its last report: `tokens` is what was seen until then.
    pub tokens_incomplete: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Tool calls it made. `None`: the CLI does not show a sub-agent's tool calls.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<u32>,
}

impl SubRunRecord {
    /// A sub-agent of depth 1 whose start was just seen and nothing else.
    #[must_use]
    pub fn started(id: SubRunId, invocation_id: impl Into<String>, started_at_utc_ms: i64) -> Self {
        Self {
            id,
            invocation_id: invocation_id.into(),
            parent_sub_run_id: None,
            depth: 1,
            cli_ref: None,
            kind: None,
            name: None,
            library_item_id: None,
            task: None,
            prompt: None,
            result: None,
            state: SubRunState::Starting,
            mode: SubRunMode::Sync,
            started_at_utc_ms,
            ended_at_utc_ms: None,
            tokens: None,
            tokens_incomplete: false,
            model: None,
            tool_calls: None,
        }
    }
}

/// How one invocation's usage stands to its sub-agents: what a usage screen reads so that no
/// token is counted twice. Kept with the invocation when it is written.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize, Type)]
pub struct InvocationSubAgentUsage {
    /// Sub-agents seen in the invocation, at every depth.
    pub sub_agents: u32,
    /// Those of them whose tokens the CLI reported.
    pub reported: u32,
    /// How the invocation's usage stands to them. It starts as what the CLI's definition file
    /// declares and falls back to `NotReported` when a sub-agent of an `AddedSeparately` run
    /// reported nothing: then that sub-agent's tokens are in no figure.
    pub accounting: SubAgentTokenAccounting,
    /// The sum over the reported ones ("of which sub-agents"). A part of the invocation's
    /// usage under `IncludedInParent` and `AddedSeparately`; never added to it by a reader.
    /// `None`: none reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens: Option<SubRunTokens>,
}

/// The sub-agents of a session's runs together, for "of which sub-agents" on its usage: each
/// run's tokens as its own standing reads them. A figure no run reported is `None`, never 0.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SubAgentShare {
    /// The runs that started sub-agents.
    pub runs: u32,
    /// Their sub-agents, at every depth.
    pub sub_agents: u32,
    /// Tokens of sub-agents already in their runs' totals (a part of the session's tokens).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub included_tokens: Option<u64>,
    /// Tokens of sub-agents added to their runs' totals once (also in the session's tokens).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub added_tokens: Option<u64>,
    /// Runs whose sub-agents' tokens are not reported, in part or at all.
    pub not_reported_runs: u32,
}

/// The start of a sub-agent, as a harness class read it or as a program said it through
/// [`TASK_SUB_STARTED_TOOL_NAME`]. A second start with a known `cli_ref` fills in what the
/// first left out.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SubAgentStart {
    /// The CLI's own id for the sub-agent, unique within the invocation.
    pub cli_ref: String,
    /// The `cli_ref` of the sub-agent that started it. `None`: the run's own agent did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_cli_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// What it is asked to do, in short. The daemon makes one line of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    /// `None`: the CLI does not say, which is read as [`SubRunMode::Sync`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<SubRunMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

/// The end of a sub-agent, as a harness class read it or as a program said it through
/// [`TASK_SUB_ENDED_TOOL_NAME`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, Type)]
pub struct SubAgentEnd {
    pub cli_ref: String,
    /// `Some(false)`: it failed. `None`: it ended and the CLI does not say how, read as done.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ok: Option<bool>,
    /// What it gave back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<String>,
    /// Its whole usage as the CLI states it at its end. It replaces what its activity summed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens: Option<SubRunTokens>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

/// What one line says about a sub-agent. `Activity` or `Ended` for a `cli_ref` never started
/// starts it first: a CLI may leave the start line out.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SubAgentStreamEvent {
    Started(SubAgentStart),
    /// Something the sub-agent did, in the terms of the run's own stream: its state comes from
    /// `LiveWorkerState::after`, its last action from `live_last_action`, its tool calls from
    /// `ToolCall` and `ToolResult`, its tokens from `Usage` (`Delta` adds, `Total` replaces).
    Activity {
        cli_ref: String,
        event: HarnessStreamEvent,
    },
    Ended(SubAgentEnd),
}

/// What kind of program a watched process is, told from its program name alone.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ProcessKind {
    /// The run's own CLI.
    Cli,
    ToolServer,
    Shell,
    Git,
    Tests,
    PackageManager,
    Build,
    Server,
    /// Anything else.
    #[default]
    Program,
}

/// What ended a watched process that did not end by itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ProcessEndedBy {
    /// The cleanup of its own run, which ends the run's whole process group.
    Run,
    /// The pass that ends processes no run owns any more.
    OrphanCleanup,
}

/// One process that ran below a run's CLI and was kept: a row of `run_processes` in the
/// workspace store. One row is one process: `pid` together with `first_seen_utc_ms`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct RunProcessRecord {
    pub pid: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_pid: Option<u32>,
    /// The OS's mark of when the process was created (`OsProcessIdentity::start_token`), which
    /// tells it from a later process with the same pid. Nothing ends a process without it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_token: Option<String>,
    pub kind: ProcessKind,
    /// The program's name, without its folder, at most [`PROCESS_COMMAND_MAX_CHARS`]
    /// characters. Nothing of its command line is kept: no argument and no value of its
    /// environment (hard constraint 2).
    pub command: String,
    #[specta(type = specta_typescript::Number)]
    pub first_seen_utc_ms: i64,
    #[specta(type = specta_typescript::Number)]
    pub last_seen_utc_ms: i64,
    /// It was still alive when its run ended.
    pub left_running: bool,
    /// `None`: it ended by itself, or it still runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_by: Option<ProcessEndedBy>,
}

/// How a run's processes are watched (`settings.json`, key `process_watch`). A missing field
/// takes its default, so `{}` is a valid value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ProcessWatchSettings {
    /// Seconds between two looks at the run's processes. 2 by default.
    #[serde(default = "default_poll_secs")]
    pub poll_secs: NonZeroU32,
    /// A process is kept when it lived at least this many seconds, or was left running. 5 by
    /// default.
    #[serde(default = "default_min_duration_secs")]
    pub min_duration_secs: u32,
    /// The most processes kept for one run; further ones are counted only. 200 by default.
    #[serde(default = "default_max_per_run")]
    pub max_per_run: u32,
}

fn default_poll_secs() -> NonZeroU32 {
    NonZeroU32::new(2).unwrap_or(NonZeroU32::MIN)
}

fn default_min_duration_secs() -> u32 {
    5
}

fn default_max_per_run() -> u32 {
    200
}

impl Default for ProcessWatchSettings {
    fn default() -> Self {
        Self {
            poll_secs: default_poll_secs(),
            min_duration_secs: default_min_duration_secs(),
            max_per_run: default_max_per_run(),
        }
    }
}

/// What the adapter that runs a CLI tells the consumer of its log channel about the inside of
/// the run. Written as one `LogStream::System` line, [`HARNESS_INSIDE_LINE_PREFIX`] followed by
/// this as JSON, sent to the live channel only and never written to the run's log file. Not a
/// wire type of the HTTP API.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct HarnessInsideNote {
    /// Sub-agent events read outside the CLI's stream, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sub_agents: Vec<SubAgentStreamEvent>,
    /// The kept processes that are new or changed since the note before; each one whole.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub processes: Vec<RunProcessRecord>,
    /// How many processes were worth keeping beyond `ProcessWatchSettings::max_per_run`, so
    /// far. `None`: unchanged since the note before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub processes_more: Option<u32>,
}

impl HarnessInsideNote {
    /// The log line for this note, without a line end.
    #[must_use]
    pub fn to_log_line(&self) -> Option<String> {
        serde_json::to_string(self)
            .ok()
            .map(|json| format!("{HARNESS_INSIDE_LINE_PREFIX}{json}"))
    }

    /// Reads a log line of the adapter's own stream. `None`: the line is not such a note.
    #[must_use]
    pub fn from_log_line(line: &str) -> Option<Self> {
        let json = line.trim_end().strip_prefix(HARNESS_INSIDE_LINE_PREFIX)?;
        serde_json::from_str(json).ok()
    }
}

/// One sub-agent at work, in the live picture.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SubRunLive {
    pub sub_run_id: SubRunId,
    /// What it is doing now.
    pub state: LiveWorkerState,
    /// The last thing it did, in one line (`live_line`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_action: Option<String>,
    /// Its name, else its kind, as the CLI gives them (one line), so a screen can name it from
    /// the frame alone. `None`: the CLI gave neither, or a sender older than this field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// What it was asked to do, in one line ([`SubRunRecord::task`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    /// When its start was seen ([`SubRunRecord::started_at_utc_ms`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub started_at_utc_ms: Option<i64>,
    /// Its tool calls so far; `None`: none seen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<u32>,
}

/// The body of the ephemeral frame `inside.changed` (`EphemeralPayload::InsideChanged`): the
/// inside of the frame's invocation changed, and this is its live picture. A screen that
/// shows the tree reads it again ([`InvocationInsideResponse`]) and lays `working` over it.
/// Never stored. Build one from `InsideChangedEvent::default()`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct InsideChangedEvent {
    /// Sub-agents at work now, at every depth.
    pub active_subagents: u32,
    /// The sub-agents at work, the one that started first first, at most
    /// [`INSIDE_LIVE_WINDOW`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub working: Vec<SubRunLive>,
    /// How many of the run's processes are kept so far; a page of processes that holds fewer
    /// reads the inside again. `None`: none is kept, or a sender older than this field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub processes_kept: Option<u32>,
    /// Sub-agents of this attempt seen so far, at every depth, at work or ended (the kept ones
    /// and those over the bound). `None`: none seen yet, or a sender older than this field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_subagents: Option<u32>,
    /// Those of them that failed. `None`: none failed, or a sender older than this field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed_subagents: Option<u32>,
}

/// The inside of one invocation (`GET /api/invocations/{id}/inside`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, Type)]
pub struct InvocationInsideResponse {
    pub invocation_id: String,
    /// False for a run from before its inside was recorded: empty lists then mean "not
    /// recorded", not "nothing happened".
    pub recorded: bool,
    /// False when the run's CLI says nothing about its sub-agents
    /// (`CliHarnessBackend::reports_sub_agents`).
    pub cli_reports_sub_agents: bool,
    /// True when the agent's sub-agents setting was off and it started one all the same.
    pub started_while_off: bool,
    /// Every sub-agent of the invocation, parents before children, without prompt and result.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sub_runs: Vec<SubRunRecord>,
    /// `None`: not recorded, or no sub-agent was seen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<InvocationSubAgentUsage>,
    /// The questions this invocation asked other agents: each is an invocation of its own,
    /// read with `GET /api/invocations/{id}`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub consult_invocation_ids: Vec<String>,
    /// The kept processes, the one seen first first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub processes: Vec<RunProcessRecord>,
    /// Processes worth keeping that were over the limit and are not listed.
    pub processes_more: u32,
}

/// One sub-agent in full (`GET /api/sub-runs/{id}`). A text over the inline size is cut in
/// place and comes whole through its blob, as on the invocation inspector.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct SubRunDetailResponse {
    /// The record with its prompt and result.
    pub sub_run: SubRunRecord,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_blob: Option<InspectableBlobRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_blob: Option<InspectableBlobRef>,
    /// Its tool calls, oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<LiveToolCall>,
    /// What it wrote and thought, in order. `None`: the CLI does not show it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transcript: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transcript_blob: Option<InspectableBlobRef>,
}

/// The body of `POST /api/invocations/{id}/processes/command`: one kept process of that run,
/// named by its row (`pid` with `first_seen_utc_ms`). The start token is the stored row's.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ProcessCommandLineRequest {
    pub pid: u32,
    #[specta(type = specta_typescript::Number)]
    pub first_seen_utc_ms: i64,
}

/// The full command line of a running process, read from the system when it was asked for and
/// masked by the daemon. It is kept nowhere (no store, event, log or cache), so it derives no
/// `Debug` and no `Clone`: show it, never copy it into a store.
#[derive(Serialize, Deserialize, Type)]
pub struct ProcessCommandLineResponse {
    /// `argv[0]` first, each argument on its own (an argument can hold spaces).
    pub arguments: Vec<String>,
    /// The last argument was cut at the size bound; its end is hidden.
    pub cut: bool,
    /// The arguments past the bounds: counted, not given.
    pub more: u32,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TokenUsage;
    use crate::harness::UsageScope;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn a_sub_run_keeps_its_parent_its_depth_and_unreported_tokens() -> TestResult {
        let child = SubRunRecord {
            parent_sub_run_id: Some(SubRunId::new("sub_1")),
            depth: 2,
            kind: Some("Explore".to_owned()),
            name: Some("reader".to_owned()),
            task: Some("Read the parser".to_owned()),
            prompt: Some("Read crates/parser and list its entry points.".to_owned()),
            result: Some("Three entry points.".to_owned()),
            mode: SubRunMode::Background,
            model: Some("haiku".to_owned()),
            ..SubRunRecord::started(SubRunId::new("sub_2"), "inv_1", 1_000)
        };
        let json = serde_json::to_value(&child)?;
        assert_eq!(json["parent_sub_run_id"], "sub_1");
        assert_eq!(json["depth"], 2);
        assert_eq!(json["mode"], "background");
        assert_eq!(json["state"], "starting");
        // Tokens the CLI never gave are absent, never a zero.
        assert!(json.get("tokens").is_none(), "{json}");
        assert_eq!(serde_json::from_value::<SubRunRecord>(json)?, child);

        let partial = SubRunTokens {
            output_tokens: Some(40),
            ..SubRunTokens::default()
        };
        let total_only = SubRunTokens {
            total_tokens: Some(900),
            ..SubRunTokens::default()
        };
        let totals = [partial, total_only, SubRunTokens::default()].map(|t| t.total());
        assert_eq!(totals, [Some(40), Some(900), None]);
        assert_eq!(serde_json::to_string(&partial)?, r#"{"output_tokens":40}"#);
        Ok(())
    }

    #[test]
    fn a_sub_agent_at_work_ends_with_its_run_and_an_ended_one_keeps_its_state() -> TestResult {
        use SubRunState as S;
        let cases = [
            (S::Starting, true, S::StoppedWithRun, "starting"),
            (S::Working, true, S::StoppedWithRun, "working"),
            (S::Working, false, S::EndNotReported, "working"),
            (S::Done, true, S::Done, "done"),
            (S::Failed, false, S::Failed, "failed"),
            (
                S::StoppedWithRun,
                false,
                S::StoppedWithRun,
                "stopped_with_run",
            ),
            (
                S::EndNotReported,
                true,
                S::EndNotReported,
                "end_not_reported",
            ),
        ];
        for (state, cut, after, wire) in cases {
            assert_eq!(state.at_run_end(cut), after, "{state:?} cut={cut}");
            assert_eq!(serde_json::to_value(state)?, wire);
        }
        Ok(())
    }

    #[test]
    fn process_watch_settings_default_to_two_five_and_two_hundred() -> TestResult {
        let cases = [
            ("{}", 2, 5, 200),
            (r#"{"poll_secs":10,"max_per_run":0}"#, 10, 5, 0),
        ];
        for (raw, poll, min, max) in cases {
            let settings: ProcessWatchSettings = serde_json::from_str(raw)?;
            let got = (
                settings.poll_secs.get(),
                settings.min_duration_secs,
                settings.max_per_run,
            );
            assert_eq!(got, (poll, min, max), "{raw}");
        }
        assert_eq!(
            serde_json::from_str::<ProcessWatchSettings>("{}")?,
            ProcessWatchSettings::default()
        );
        assert!(serde_json::from_str::<ProcessWatchSettings>(r#"{"poll_secs":0}"#).is_err());
        Ok(())
    }

    #[test]
    fn an_inside_note_round_trips_and_no_other_line_is_read_as_one() -> TestResult {
        let note = HarnessInsideNote {
            sub_agents: vec![
                SubAgentStreamEvent::Started(SubAgentStart {
                    cli_ref: "toolu_1".to_owned(),
                    mode: Some(SubRunMode::Background),
                    ..SubAgentStart::default()
                }),
                SubAgentStreamEvent::Activity {
                    cli_ref: "toolu_1".to_owned(),
                    event: HarnessStreamEvent::Usage {
                        usage: TokenUsage {
                            input_tokens: 10,
                            output_tokens: 2,
                        },
                        scope: UsageScope::Total,
                        model: None,
                        cache_write_tokens: None,
                        cached_input_tokens: None,
                        reasoning_tokens: None,
                        cost_usd: None,
                        not_reported: None,
                    },
                },
                SubAgentStreamEvent::Ended(SubAgentEnd {
                    cli_ref: "toolu_1".to_owned(),
                    ok: Some(true),
                    ..SubAgentEnd::default()
                }),
            ],
            processes: vec![RunProcessRecord {
                pid: 4242,
                parent_pid: Some(4200),
                start_token: None,
                kind: ProcessKind::PackageManager,
                command: "npm run dev".to_owned(),
                first_seen_utc_ms: 1_000,
                last_seen_utc_ms: 9_000,
                left_running: true,
                ended_by: Some(ProcessEndedBy::Run),
            }],
            processes_more: Some(3),
        };
        let line = note.to_log_line().ok_or("no line")?;
        assert!(line.starts_with(HARNESS_INSIDE_LINE_PREFIX), "{line}");
        assert!(
            line.contains(r#""type":"started","cli_ref":"toolu_1","mode":"background""#),
            "{line}"
        );
        assert!(line.contains(r#""kind":"package_manager""#), "{line}");
        assert_eq!(
            HarnessInsideNote::from_log_line(&format!("{line}\n")),
            Some(note)
        );
        for other in [
            "[harness] telemetry {}",
            "{\"sub_agents\":[]}",
            "[harness] inside not json",
        ] {
            assert_eq!(HarnessInsideNote::from_log_line(other), None, "{other}");
        }
        assert_eq!(
            crate::live::HarnessTelemetryNote::from_log_line(&line),
            None
        );
        Ok(())
    }

    #[test]
    fn the_inside_changed_frame_keeps_its_wire_form_and_carries_who_works() -> TestResult {
        use crate::session_runtime::EphemeralPayload;
        let old: EphemeralPayload =
            serde_json::from_str(r#"{"type":"inside_changed","active_subagents":2}"#)?;
        let EphemeralPayload::InsideChanged(event) = &old else {
            return Err("not an inside frame".into());
        };
        assert_eq!((event.active_subagents, event.working.len()), (2, 0));
        assert_eq!(
            serde_json::to_string(&old)?,
            r#"{"type":"inside_changed","active_subagents":2}"#
        );

        let frame = EphemeralPayload::InsideChanged(InsideChangedEvent {
            active_subagents: 1,
            working: vec![SubRunLive {
                sub_run_id: SubRunId::new("sub_1"),
                state: LiveWorkerState::ToolCall {
                    tool_name: "Read".to_owned(),
                },
                last_action: Some("Read src/lib.rs".to_owned()),
                label: Some("Explore".to_owned()),
                task: Some("Map the parser".to_owned()),
                started_at_utc_ms: Some(1_000),
                tool_calls: Some(3),
            }],
            processes_kept: Some(2),
            total_subagents: Some(3),
            failed_subagents: Some(1),
        });
        let json = serde_json::to_value(&frame)?;
        assert_eq!(json["working"][0]["state"]["tool_name"], "Read");
        assert_eq!(json["working"][0]["label"], "Explore");
        assert_eq!(
            (
                json["total_subagents"].as_u64(),
                json["failed_subagents"].as_u64()
            ),
            (Some(3), Some(1))
        );
        assert_eq!(serde_json::from_value::<EphemeralPayload>(json)?, frame);
        Ok(())
    }

    #[test]
    fn an_empty_inside_answer_says_whether_it_was_recorded() -> TestResult {
        let before: InvocationInsideResponse = serde_json::from_str(
            r#"{"invocation_id":"inv_old","recorded":false,"cli_reports_sub_agents":true,
                "started_while_off":false,"processes_more":0}"#,
        )?;
        assert!(!before.recorded && before.sub_runs.is_empty() && before.usage.is_none());
        let usage = InvocationSubAgentUsage {
            sub_agents: 2,
            reported: 1,
            accounting: SubAgentTokenAccounting::IncludedInParent,
            tokens: Some(SubRunTokens {
                input_tokens: Some(7),
                ..SubRunTokens::default()
            }),
        };
        let json = serde_json::to_value(usage)?;
        assert_eq!(json["accounting"], "included_in_parent");
        assert_eq!(json["tokens"]["input_tokens"], 7);
        Ok(())
    }
}
