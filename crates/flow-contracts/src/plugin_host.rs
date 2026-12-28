//! The plugin host API (D-093): what the core does for a plugin that the plugin cannot do for
//! itself. It is the same for every plugin, Prometheon's own included: there is no host module,
//! no code of any plugin in the daemon, and no other door.
//!
//! Three things, each behind a grant the user gives:
//! - **Start agent runs** ([`PluginHostGrant::RunsStart`]). A plugin asks for a batch of runs;
//!   the host shows the user how many runs that is, on which CLI and plan, with which tools,
//!   and what they are estimated to cost; nothing starts until the user confirms that count
//!   ([`PluginRunBatchRequest`] → [`PluginRunBatchView`]). Every run is a trial run: one agent,
//!   one input, in a scratch repository under the project's `.prometheon/`, never in the user's
//!   files or branches. Runs take a place in the run pool like any run, obey limit holds and
//!   Emergency Stop, and are listed under the plugin. The plugin reads its results: the batch
//!   with each run's state, usage and output.
//! - **Hand the project's records to those runs** ([`PluginHostGrant::RecordsRead`]). Only
//!   with this grant may a run's input name a session's record or a past invocation. The host
//!   fills the record in for the agent to read, and the plugin reads the agent's output, so
//!   this grant is what lets a plugin see the project's records. `runs.start` alone gives it
//!   only the texts it wrote itself and the outputs of its own runs.
//! - **Propose a definition change** ([`PluginHostGrant::DefinitionsPropose`]). A proposal
//!   changes nothing: only the user's acceptance, on the host's own card, writes the definition,
//!   as a version of its history that one click takes back ([`PluginProposal`]). A plugin never
//!   writes a definition, not even on a click in one of its own views.
//!
//! How a plugin calls it: the host starts a plugin's server for an action the user clicked, or
//! to tell it about its runs and proposals ([`PluginHostEvent`]); only then does the server's
//! environment hold [`PLUGIN_HOST_URL_VAR`] and [`PLUGIN_HOST_TICKET_VAR`]. The plugin posts a
//! [`PluginHostCall`] as JSON to that URL with the ticket as a bearer token, or pipes it to
//! `prometheon-tool host` on standard input, and reads a [`PluginHostAnswer`]. A server started
//! for an agent's step or for a context provider gets no ticket: an agent can never make a
//! plugin start runs.
//!
//! The ticket: at least 128 random bits, kept in memory only and never written to a log, a
//! record or an event. It names one plugin and one project and ends with the call it was made
//! for (600 s at most). What it allows depends on that call:
//! - an action the user clicked: every method but `runs.add`;
//! - `batch_confirmed` and `run_ended`: every method but `runs.request`, and `runs.add` for
//!   that batch only;
//! - `batch_ended` and `proposal_settled`: every method but `runs.request` and `runs.add`.
//!
//! What the ticket is not: a wall against the plugin's own program. A plugin runs on this
//! computer as the user and the app's own routes take no credential, so a plugin that means
//! harm can call them, the user's confirm and accept among them. The ticket and the grants
//! bind an honest plugin and an agent acting through one; the notice before install says the
//! rest.
//!
//! Where things live (hard constraint 8): batches, runs and proposals are records of the
//! project, kept under `<workspace>/.prometheon/` through `WorkspacePaths` (rows of the
//! project's store, in tables of the host, not of any plugin), never in the plugin's own data
//! folder. Uninstalling a plugin with its data keeps them: they are the project's record of
//! what ran and what was changed. A grant is configuration and consent: every answer, for the
//! whole app and for each project, sits on the installed plugin's record
//! (`InstalledPluginRecord::grants` and `::project_grants`) and ends with the uninstall. No
//! file of a workspace can give a grant.
//!
//! Zero credentials (hard constraint 2): every text a plugin sends (inputs, prompts, proposed
//! values, reasons) passes the shared secret scan, and a credential-shaped value is refused.
//!
//! Types only: no logic, no I/O.

use std::{collections::BTreeMap, fmt, num::NonZeroU32};

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{
    AgentId, Blake3Hash, EffortId, FlowId, HarnessId, NodeId, OutputCheckResult, PluginId,
    PluginOverride, ProjectId, RunId, SessionId, TokenUsage, impl_branded_id,
    session_runtime::LimitHoldReason,
};

/// The variable that carries the host API's loopback URL into a plugin's server.
pub const PLUGIN_HOST_URL_VAR: &str = "PROMETHEON_HOST_URL";
/// The variable that carries the call's ticket into a plugin's server. Memory only.
pub const PLUGIN_HOST_TICKET_VAR: &str = "PROMETHEON_HOST_TICKET";
/// `PROMETHEON_INVOCATION_KIND` of a call that tells a plugin about its runs or proposals.
pub const PLUGIN_HOST_EVENT_INVOCATION_KIND: &str = "host_event";
/// The fewest random bits of a ticket.
pub const PLUGIN_HOST_TICKET_MIN_BITS: u32 = 128;

/// The most runs one batch may hold, follow-up runs included, whatever the plugin asks for.
pub const PLUGIN_RUN_BATCH_MAX_RUNS: u32 = 200;
/// The most batches of one plugin in one project that wait for the user or run, at once.
pub const PLUGIN_RUN_BATCHES_MAX_OPEN: u32 = 1;
/// A batch the user has not confirmed after this long is dropped.
pub const PLUGIN_RUN_CONFIRM_TIMEOUT_SECS: u64 = 3_600;
/// The most bytes of one run's input, its prompts included.
pub const PLUGIN_RUN_INPUT_MAX_BYTES: usize = 1024 * 1024;
/// The most bytes of one run's output the host hands back; a longer one is cut and marked.
pub const PLUGIN_RUN_OUTPUT_MAX_BYTES: usize = 1024 * 1024;
/// The most characters of a run's key, a batch's group or a proposal's group.
pub const PLUGIN_HOST_KEY_MAX_CHARS: usize = 64;
/// The most proposals of one plugin in one project that wait for the user.
pub const PLUGIN_PROPOSALS_MAX_PENDING: u32 = 100;
/// The most bytes of a proposed value or of its reason.
pub const PLUGIN_PROPOSAL_TEXT_MAX_BYTES: usize = 256 * 1024;

/// Something only the host can do, which a plugin may ask for and only the user can allow. A
/// manifest names the grants it wants in `permissions.uses_grants` by these tokens; naming one
/// grants nothing.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type,
)]
pub enum PluginHostGrant {
    /// Start agent runs. Each run spends the user's own CLI subscription.
    #[serde(rename = "runs.start")]
    RunsStart,
    /// Hand the project's records to the runs it starts: a session's record, a past
    /// invocation's input. The plugin reads what those runs answer, so it can see the records.
    /// Worth nothing without `runs.start`.
    #[serde(rename = "records.read")]
    RecordsRead,
    /// Propose changes to agents and flows, and read the settings a proposal may change.
    #[serde(rename = "definitions.propose")]
    DefinitionsPropose,
}

impl PluginHostGrant {
    pub const ALL: [Self; 3] = [Self::RunsStart, Self::RecordsRead, Self::DefinitionsPropose];

    /// The grant's token, as a manifest and the wire write it.
    #[must_use]
    pub const fn token(self) -> &'static str {
        match self {
            Self::RunsStart => "runs.start",
            Self::RecordsRead => "records.read",
            Self::DefinitionsPropose => "definitions.propose",
        }
    }

    /// The grant a manifest token names; `None` for any other token (an agent switch such as
    /// `brain_write`, or one this host does not know).
    #[must_use]
    pub fn from_token(token: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|grant| grant.token() == token)
    }
}

impl fmt::Display for PluginHostGrant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.token())
    }
}

/// The user's answer for one grant at one scope.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PluginGrantSetting {
    pub grant: PluginHostGrant,
    pub allowed: bool,
}

/// Where an answer to a grant holds. A scope of its own, not the scope of turning a plugin on:
/// a project is named by its id in the app's own list, never by a folder, because the answer
/// is kept by the app and not in the folder. A key it does not know is refused, so a body that
/// also names a folder, or an app scope that names a project, never widens an answer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PluginGrantScope {
    /// Every project.
    App,
    /// One project. Its answer wins over the app's, either way.
    Project { project_id: ProjectId },
}

/// Read by hand: serde ignores unknown keys beside the tag of a unit variant, even with
/// `deny_unknown_fields`, and `{ "kind": "app", "project_id" }` must not answer for every
/// project.
impl<'de> Deserialize<'de> for PluginGrantScope {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "snake_case")]
        enum Kind {
            App,
            Project,
        }
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Raw {
            kind: Kind,
            #[serde(default)]
            project_id: Option<ProjectId>,
        }
        let raw = Raw::deserialize(deserializer)?;
        match (raw.kind, raw.project_id) {
            (Kind::App, None) => Ok(Self::App),
            (Kind::Project, Some(project_id)) => Ok(Self::Project { project_id }),
            (Kind::App, Some(_)) => Err(serde::de::Error::custom("the app scope names no project")),
            (Kind::Project, None) => Err(serde::de::Error::missing_field("project_id")),
        }
    }
}

/// `PUT /api/plugins/{id}/grants`: the user's answers at one scope, replacing that scope's
/// earlier ones. A grant left out is not decided there (a project then follows the app). A
/// grant the manifest does not ask for is refused.
///
/// The answers are written on the installed plugin's record in the app's data folder
/// (`InstalledPluginRecord::grants` for the app, `::project_grants` by project id), and
/// nowhere else: a project folder that is copied, cloned or edited by an agent carries no
/// answer, and uninstalling the plugin ends every one, so a plugin installed later under the
/// same id starts with none. An update that asks for a new grant has no answer for it; the
/// answers to grants it no longer asks for are dropped.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
pub struct SetPluginGrantsRequest {
    pub scope: PluginGrantScope,
    pub grants: Vec<PluginGrantSetting>,
}

/// A plugin's grants as the user sees them: what it asks for, what each scope answered, and
/// what holds. A project's answer wins over the app's; with no answer the grant is not given.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PluginGrantsView {
    /// The grants the manifest asks for.
    pub requested: Vec<PluginHostGrant>,
    /// The user's answers for the whole app.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub app: Vec<PluginGrantSetting>,
    /// The user's answers for the project asked about; absent without a project.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<Vec<PluginGrantSetting>>,
    /// The grants that hold here.
    pub effective: Vec<PluginHostGrant>,
}

/// What the user reads and confirms before a plugin is installed, besides its trust review.
/// A plugin is someone else's program: Prometheon neither wrote nor checked it, and it runs on
/// this computer as the user. The facts are data; the app words them in the user's language.
///
/// The hash covers every fact, the version included: a confirmed hash is for one version of
/// one plugin, and every update is confirmed again, with what changed since.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PluginThirdPartyNotice {
    pub plugin_id: PluginId,
    pub name: String,
    pub version: String,
    /// The author as the manifest states it; `None` when it states none, which the notice
    /// shows as "no stated author" and which does not stop an install. Not checked by anyone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub homepage: Option<String>,
    /// The command lines it runs on this computer, as the user (the trust review's `runs`).
    pub runs_programs: Vec<String>,
    /// The host grants it asks for. Installing grants none of them.
    pub requested_grants: Vec<PluginHostGrant>,
    /// It says it starts CLI runs (`permissions.spends_quota`), or asks for `runs.start`.
    pub spends_quota: bool,
    /// It asks for `records.read`: with that grant it can read the project's sessions and
    /// past invocations through the runs it starts.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reads_records: bool,
    /// Always false: no one at Prometheon reviews a plugin. The same name in every kind's
    /// notice.
    pub reviewed_by_prometheon: bool,
    /// Covers every field above: an install confirms exactly this notice.
    pub notice_hash: Blake3Hash,
}

// ── Runs ────────────────────────────────────────────────────────────────────────────────

/// One batch of runs a plugin asked for.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type)]
#[serde(transparent)]
pub struct PluginRunBatchId(pub String);
impl_branded_id!(PluginRunBatchId);

/// One change a plugin proposed.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type)]
#[serde(transparent)]
pub struct PluginProposalId(pub String);
impl_branded_id!(PluginProposalId);

/// Where a trial run came from when a plugin started it (`TrialRunSummary::plugin`): the runs
/// of a plugin are found by this.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
pub struct PluginRunRef {
    pub plugin_id: PluginId,
    pub batch_id: PluginRunBatchId,
    /// `PluginRunSpec::key`.
    pub key: String,
}

/// One piece of a run's input. The pieces are joined in order, a blank line between them.
///
/// A piece the host fills in from the project's records is not handed to the plugin as such,
/// but the agent reads it and the plugin reads the agent's output: naming one needs the
/// `records.read` grant besides `runs.start`, and is refused with `grant_missing` without it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PluginRunInputPart {
    Text {
        text: String,
    },
    /// The recorded input of a past invocation of this project. Needs `records.read`.
    RecordedInvocation {
        invocation_id: String,
    },
    /// The record of a finished session of this project, as the host writes it for an agent to
    /// read: its turns, steps, outcomes and usage. Needs `records.read`.
    SessionRecord {
        session_id: SessionId,
    },
    /// The output of an earlier run of the same batch, by its key. It must have succeeded.
    RunOutput {
        key: String,
    },
}

impl PluginRunInputPart {
    /// Whether the piece is filled in from the project's records, which needs `records.read`.
    #[must_use]
    pub const fn reads_records(&self) -> bool {
        match self {
            Self::RecordedInvocation { .. } | Self::SessionRecord { .. } => true,
            Self::Text { .. } | Self::RunOutput { .. } => false,
        }
    }
}

/// Which tools the run's agent keeps.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum PluginRunTools {
    /// As the agent is set up: its edit and shell tools stay on when it has them, and the
    /// preflight counts such runs ([`PluginRunPreflight::runs_with_write_tools`]).
    #[default]
    Agent,
    /// Reading only: no edit, no shell, no web, no library items.
    ReadOnly,
    /// No file tools at all where the agent's CLI can turn reading off; else reading only, and
    /// the preflight says so ([`PluginRunPreflight::file_access`]).
    None,
}

/// The agent node of a flow a run stands for: the run takes that node's own settings.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
pub struct PluginRunFlowNode {
    pub flow_id: FlowId,
    pub node_id: NodeId,
}

/// One run: one agent on one input, once. The agent is one the user has (shipped, their own,
/// the project's or a plugin's); a plugin never sends a command line or a whole agent, only the
/// few settings below, each checked like the same setting of an agent.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct PluginRunSpec {
    /// The plugin's own name for this run, unique in its batch: 1 to
    /// [`PLUGIN_HOST_KEY_MAX_CHARS`] of `A-Z a-z 0-9 . _ - : /`.
    pub key: String,
    /// What the user reads in the list of runs ("Case 2 · Variant B").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub agent_id: AgentId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flow_node: Option<PluginRunFlowNode>,
    pub input: Vec<PluginRunInputPart>,
    /// Replaces the agent's system prompt for this run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_prompt: Option<String>,
    /// Replaces the agent's main prompt, or the node's task with `flow_node`, for this run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub main_prompt: Option<String>,
    /// A model id of the agent's CLI to run instead of the agent's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<EffortId>,
    #[serde(default)]
    pub tools: PluginRunTools,
    /// Plugins this run turns on or off, or whose settings it changes, by plugin id. A run can
    /// turn on only a plugin that is on for the project.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugins: Option<BTreeMap<PluginId, PluginOverride>>,
}

/// Runs a plugin will add to its batch later, because they depend on earlier results (a judge
/// that compares two outputs). Counted and shown in the confirmation like any run, on the CLI,
/// the plan, the model and the tools these four fields resolve to.
///
/// A reservation is what the user confirmed, so a follow-up run is held to it: `runs.add`
/// takes a run only when it states the same `agent_id`, `model`, `tools` and `flow_node` as a
/// reservation of its batch that has runs left, and takes one run off that reservation. A run
/// that names a record matches only a reservation that `reads_records`, and a follow-up run
/// carries no plugin changes (`PluginRunSpec::plugins`): the user confirmed neither. Any other
/// run is refused with `not_reserved`. A plugin that wants runs on another agent, model or set
/// of tools asks for a new batch, which the user confirms.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PluginRunReservation {
    pub agent_id: AgentId,
    /// As `PluginRunSpec::model`: missing means the agent's own model, and matches only a run
    /// that names none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The tools these runs keep, shown in the confirmation.
    #[serde(default)]
    pub tools: PluginRunTools,
    /// As `PluginRunSpec::flow_node`, which can change the model a run resolves to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flow_node: Option<PluginRunFlowNode>,
    /// How many runs. In a batch's `follow_ups_left`: how many are left.
    pub runs: u32,
    /// These runs may name a record of the project in their input: counted in
    /// `runs_reading_records`, and the request needs `records.read`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reads_records: bool,
    /// What these runs are for, in the confirmation ("Judge runs").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

/// Bounds a batch never passes. The user confirms them with the batch; the host stops the
/// batch at the first one reached.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct PluginRunLimits {
    /// Every CLI start counts: a run started again after a limit hold, and every follow-up
    /// run. At most [`PLUGIN_RUN_BATCH_MAX_RUNS`].
    pub max_runs: NonZeroU32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub max_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub max_cost_usd: Option<f64>,
    /// Wall-clock cap of one run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_timeout_secs: Option<NonZeroU32>,
}

/// `runs.request`: a batch of runs for the user to confirm. Nothing starts with this call.
/// The runs go one after the other, in order.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct PluginRunBatchRequest {
    /// What the user is asked to confirm ("Experiment: a friendlier tone").
    pub title: String,
    /// The plugin's own grouping (an experiment's id), to list and draw its batches by.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    pub runs: Vec<PluginRunSpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub follow_ups: Vec<PluginRunReservation>,
    pub limits: PluginRunLimits,
}

/// `runs.add`: follow-up runs for a batch that is running, taken from what it reserved. Allowed
/// only inside a host event of that batch (the call that told the plugin it was confirmed, or
/// that one of its runs ended). Each run must match a reservation with runs left
/// ([`PluginRunReservation`]); when one does not, the whole call is refused (`not_reserved`)
/// and no run is added.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct PluginRunAddRequest {
    pub batch_id: PluginRunBatchId,
    pub runs: Vec<PluginRunSpec>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum PluginRunLimitKind {
    Runs,
    Tokens,
    Cost,
}

/// How many runs land on one CLI and subscription plan.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PluginRunsPerPlan {
    pub harness_id: HarnessId,
    /// The plan as the CLI reports it; `None` when it reports none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_label: Option<String>,
    pub runs: u32,
}

/// What a batch would cost, worked out by the host and shown before anything runs. Tokens and
/// cost are estimates from the texts, past runs and catalog prices, never measurements. The
/// user confirms by sending `preflight_hash` back.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct PluginRunPreflight {
    /// The runs listed now.
    pub runs: u32,
    /// The runs reserved for later.
    pub follow_up_runs: u32,
    /// Runs, reserved ones included, whose agent keeps an edit or a shell tool. They work in a
    /// scratch repository, never in the user's files; the confirmation still says how many.
    pub runs_with_write_tools: u32,
    /// Runs, reserved ones included, whose input names a record of the project.
    pub runs_reading_records: u32,
    pub runs_per_plan: Vec<PluginRunsPerPlan>,
    pub estimated_tokens: TokenUsage,
    /// `None` when a model has no catalog price.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub estimated_cost_usd: Option<f64>,
    /// How many past runs the estimate rests on; `None` or 0 means the texts alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_from_past_runs: Option<u32>,
    /// The limits this batch would pass as estimated; it cannot be confirmed while any is
    /// listed. `Cost` with no estimate means a cost limit is set and the cost is unknown.
    pub exceeded_limits: Vec<PluginRunLimitKind>,
    /// One plain sentence per run that asked for fewer tools than its CLI can enforce (it can
    /// still read the project's files).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub file_access: Vec<String>,
    /// Covers every run with its resolved agent, CLI, plan, model, tools and input, the
    /// reservations, the limits and the figures above: anything that changed since makes the
    /// confirmation stale. Worked out by one pure function of `flow-engine`.
    pub preflight_hash: Blake3Hash,
}

/// Why runs were left out, or a batch ended early.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PluginRunStopReason {
    Limit {
        limit: PluginRunLimitKind,
    },
    /// The user cancelled the batch or a run of it, or pressed Emergency Stop.
    UserStopped,
    /// The plugin was turned off for the project, lost its grant or was changed on disk.
    PluginOff,
    /// The plugin cancelled its own batch.
    PluginCancelled,
    /// The app stopped while the batch was open.
    AppStopped,
}

/// Where a batch is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum PluginRunBatchStatus {
    /// Waiting for the user to confirm its run count. Nothing has started.
    AwaitingConfirmation,
    Running,
    /// A run failed while its CLI is held; the batch goes on by itself once the hold clears.
    Paused {
        reason: LimitHoldReason,
    },
    /// Every run ran. Some may have failed.
    Finished,
    /// It ended before its last run.
    Stopped {
        reason: PluginRunStopReason,
    },
    /// The user said no, or did not answer in time. Nothing ran.
    Declined,
}

/// Where one run is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum PluginRunState {
    Queued,
    Running,
    Succeeded,
    Failed {
        /// One sentence, when the host knows why.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    /// Cut at the batch's run timeout.
    TimedOut,
    /// It never ran, or was cut by a stop.
    Skipped {
        reason: PluginRunStopReason,
    },
}

/// One run of a batch, as the plugin and the user's screens read it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct PluginRunView {
    pub key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub agent_id: AgentId,
    /// The CLI and model the run resolved to; `model` is `None` for the CLI's default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness_id: Option<HarnessId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(flatten)]
    pub state: PluginRunState,
    /// The trial run behind it, once it started (its last start).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<RunId>,
    /// How often its CLI was started; each counts against the batch's `max_runs`.
    pub starts: u32,
    /// Whether the output met the agent's output contract.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_check: Option<OutputCheckResult>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<TokenUsage>,
    /// An estimate from catalog prices.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub estimated_cost_usd: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub finished_at_utc_ms: Option<i64>,
}

/// One batch with its runs: what `runs.request`, `runs.get` and the user's routes answer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct PluginRunBatchView {
    pub batch_id: PluginRunBatchId,
    pub plugin_id: PluginId,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(flatten)]
    pub status: PluginRunBatchStatus,
    pub limits: PluginRunLimits,
    pub preflight: PluginRunPreflight,
    /// In the order they run; follow-up runs are appended as the plugin adds them.
    pub runs: Vec<PluginRunView>,
    /// What is left of each reservation: the runs the plugin may still add, and nothing else.
    /// A reservation with none left is not listed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub follow_ups_left: Vec<PluginRunReservation>,
    /// CLI starts so far.
    pub starts: u32,
    pub spent_tokens: TokenUsage,
    /// An estimate; `None` when a run has no catalog price.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub spent_cost_usd: Option<f64>,
    #[specta(type = specta_typescript::Number)]
    pub requested_at_utc_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub confirmed_at_utc_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub ended_at_utc_ms: Option<i64>,
    /// Things the user should know that stopped nothing, one sentence each: the plugin's
    /// listener failed or timed out after a run, a reserved run was never added.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

/// One run's output text, read back from its trial run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PluginRunOutput {
    pub batch_id: PluginRunBatchId,
    pub key: String,
    pub run_id: RunId,
    pub text: String,
    /// The output was longer than [`PLUGIN_RUN_OUTPUT_MAX_BYTES`] and was cut.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
}

/// What the host tells a plugin about its runs and proposals, as the arguments of the tool its
/// manifest names in `contributes.host_listener`. The host waits for the call to end (bounded
/// like an action) before it starts the batch's next run, so the plugin can record the result
/// and add follow-up runs in order. A plugin without a listener reads its batches when the
/// user next clicks one of its actions.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum PluginHostEvent {
    /// The user confirmed the batch; its first run starts after this call.
    BatchConfirmed { batch: PluginRunBatchView },
    /// One run reached its end, with its output when it succeeded.
    RunEnded {
        batch_id: PluginRunBatchId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        group: Option<String>,
        run: PluginRunView,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output: Option<PluginRunOutput>,
    },
    /// The batch finished, was stopped or was declined. No call follows for it.
    BatchEnded { batch: PluginRunBatchView },
    /// The user accepted, refused or undid a proposal.
    ProposalSettled { proposal: PluginProposal },
}

/// The plugin's listener (`contributes.host_listener`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PluginHostListenerDef {
    /// The plugin's MCP tool the host calls with a [`PluginHostEvent`].
    pub tool: String,
    /// Bound of one call (30 s when missing, 600 s at most).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_seconds: Option<u32>,
}

/// Pushed to the app while a batch is open (`GET /api/plugins/{id}/run-batches/{batch}/ws`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PluginRunBatchEvent {
    /// The batch as it is now.
    Changed { batch: Box<PluginRunBatchView> },
    /// The plugin's listener ran: its data files may have changed, so its surfaces read again.
    DataChanged { plugin_id: PluginId },
}

/// `POST /api/plugins/{id}/run-batches/{batch}/confirm`: the user's yes to the count they saw.
/// Answered 409 `preflight_changed` with the current hash when the one sent is no longer
/// current; the app reads the batch again and shows the fresh figures.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ConfirmPluginRunBatchRequest {
    pub project_id: crate::ProjectId,
    pub confirmed_preflight_hash: Blake3Hash,
}

/// `GET /api/plugins/{id}/run-batches` (one plugin) and `GET /api/plugin-run-batches` (every
/// plugin): a project and, optionally, one group.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PluginRunBatchesQuery {
    pub project_id: crate::ProjectId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// Only batches that wait for the user or run.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub open_only: bool,
}

/// The batches asked for, newest first.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct PluginRunBatchesResponse {
    pub batches: Vec<PluginRunBatchView>,
}

// ── Definition proposals ────────────────────────────────────────────────────────────────

/// A numeric limit a proposal changes. Its value is a whole number written in decimal.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PluginDefinitionLimit {
    /// `InvocationBudgets::timeout_secs` of an agent, in seconds.
    AgentTimeoutSecs { agent_id: AgentId },
    /// `InvocationBudgets::max_turns` of an agent.
    AgentMaxTurns { agent_id: AgentId },
    /// `InvocationBudgets::max_consults` of an agent.
    AgentMaxConsults { agent_id: AgentId },
    /// `LoopPolicy::max_iterations` of a loop node of a flow: its rounds.
    LoopMaxIterations { flow_id: FlowId, node_id: NodeId },
    /// `FlowTalkLineDef::max_messages` of a talk line of a flow.
    TalkLineMaxMessages {
        flow_id: FlowId,
        talk_line_id: String,
    },
}

/// The one setting of one agent or flow a proposal changes. A plugin can propose nothing else:
/// no command line, no tool permission, no environment name, no new definition.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PluginDefinitionTarget {
    AgentSystemPrompt {
        agent_id: AgentId,
    },
    AgentMainPrompt {
        agent_id: AgentId,
    },
    /// The task of one agent node of a flow.
    FlowNodeTask {
        flow_id: FlowId,
        node_id: NodeId,
    },
    /// What the agents of one talk line talk about.
    TalkLine {
        flow_id: FlowId,
        talk_line_id: String,
    },
    Limit {
        limit: PluginDefinitionLimit,
    },
    /// An agent's model id.
    AgentModel {
        agent_id: AgentId,
    },
    /// An agent's effort id.
    AgentEffort {
        agent_id: AgentId,
    },
}

/// `definitions.settings`: which settings to read. With nothing named, every setting of the
/// project's agents and flows.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PluginDefinitionQuery {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub agent_ids: Vec<AgentId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub flow_ids: Vec<FlowId>,
    /// The agents and the flow of one session of this project.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<SessionId>,
    /// Only prompts and tasks.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub prompts_only: bool,
}

/// One setting as it is saved now.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PluginDefinitionSetting {
    pub target: PluginDefinitionTarget,
    /// The name of the agent or flow it belongs to.
    pub definition_name: String,
    /// `None` when the setting is not set (no task on the node, no effort, no cap).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    /// The saved revision of its definition; `None` while no version is kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<u32>,
}

/// What a proposal rests on, so the user can look.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PluginProposalEvidence {
    /// A session of this project.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<SessionId>,
    /// Runs of this project. An id that names no run here is dropped.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub run_ids: Vec<RunId>,
    /// Anything else, in the plugin's words ("Experiment: a friendlier tone").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// `definitions.propose`: one change for the user to accept, edit or refuse. The host reads the
/// setting's value now as `before`, writes the diff and keeps the proposal pending.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PluginProposalRequest {
    pub target: PluginDefinitionTarget,
    /// The value proposed: a prompt as it is, a limit as a whole number, a model or effort id.
    pub proposed: String,
    /// Why, for the user to read.
    pub reason: String,
    /// The plugin's own grouping (a session's or an experiment's id), to list and draw by.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence: Option<PluginProposalEvidence>,
    /// The agent whose words the proposal is, when one wrote it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author_agent_id: Option<AgentId>,
    /// The value the plugin based the proposal on. When the setting holds another value now,
    /// the proposal is refused as stale instead of being stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_before: Option<String>,
}

/// Where a proposal is. Only the user moves it out of `Pending`; `Refused` and `Undone` are
/// final, and only an accepted proposal can be undone, and only while its change is still the
/// one in place.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum PluginProposalStatus {
    Pending,
    /// Written as proposed.
    Accepted,
    /// Written with the user's own edit of the proposed value.
    AcceptedAfterEdit,
    /// Nothing was written.
    Refused,
    /// Accepted, then the value before was written back as a new version. Possible only
    /// while the setting still holds this proposal's `applied`: once the user edited it by
    /// hand or accepted another proposal on it, undo is refused with `target_changed` and
    /// nothing is written, so a later change is never lost to an undo. The definition's own
    /// history still takes any version back.
    Undone,
}

/// One proposed change, kept by the host. A pending or refused proposal has changed nothing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PluginProposal {
    pub proposal_id: PluginProposalId,
    pub plugin_id: PluginId,
    pub target: PluginDefinitionTarget,
    /// The setting's value when the proposal was made; `None` when it was not set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<String>,
    /// The value proposed, never changed afterwards.
    pub proposed: String,
    /// The value the acceptance wrote: `proposed`, or the user's edit of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub applied: Option<String>,
    /// A unified diff from `before` to `applied` once accepted, to `proposed` until then.
    /// Written by the host, never by the plugin.
    pub diff: String,
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence: Option<PluginProposalEvidence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author_agent_id: Option<AgentId>,
    pub status: PluginProposalStatus,
    /// The definition belongs to the whole app, not to this project: accepting changes it for
    /// every project that uses it. The card says so.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub app_wide: bool,
    /// The revision the acceptance wrote in the definition's history.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub produced_revision: Option<u32>,
    /// The revision the undo wrote in that same history.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub undo_revision: Option<u32>,
    #[specta(type = specta_typescript::Number)]
    pub created_at_utc_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub accepted_at_utc_ms: Option<i64>,
    /// When the user last accepted, refused or undid it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub settled_at_utc_ms: Option<i64>,
}

/// What the work behind a setting did over one stretch of time, each outcome its own count.
/// Counted over real work of this project (never a demo, a consult or a trial run).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PluginImpactRecord {
    pub runs: u32,
    pub succeeded: u32,
    /// Runs whose output the output check refused at least once.
    pub outputs_refused: u32,
    /// Runs the guard stopped as stuck.
    pub stuck: u32,
    /// Runs that moved to a fallback.
    pub fallback_moves: u32,
}

/// The record before and after an accepted proposal, worked out by the host on every read and
/// never stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PluginProposalImpact {
    pub before: PluginImpactRecord,
    pub after: PluginImpactRecord,
    /// With fewer runs than this on either side, a screen shows the counts and compares nothing.
    pub min_runs_threshold: u32,
    /// The runs counted are those around the setting, not its own, so no success rate is drawn.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub runs_around: bool,
}

/// One proposal as the user's screens list it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PluginProposalView {
    pub proposal: PluginProposal,
    /// Only for an accepted or undone proposal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub impact: Option<PluginProposalImpact>,
}

/// `GET /api/plugins/{id}/proposals` (one plugin) and `GET /api/plugin-proposals` (every plugin).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PluginProposalsQuery {
    pub project_id: crate::ProjectId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<PluginProposalStatus>,
}

/// The proposals asked for, newest first.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PluginProposalsResponse {
    pub proposals: Vec<PluginProposalView>,
}

/// `POST /api/plugins/{id}/proposals/{proposal}/accept`. Refused with `target_changed` when the
/// setting no longer holds the proposal's `before`.
///
/// Its mirror, `POST /api/plugins/{id}/proposals/{proposal}/undo` (a
/// [`PluginHostProjectRequest`]), is refused with `target_changed` when the setting no longer
/// holds the proposal's `applied`. Either way nothing is written.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AcceptPluginProposalRequest {
    pub project_id: crate::ProjectId,
    /// The user's edit of the proposed value, written in its place.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edited_value: Option<String>,
}

/// The body of a proposal's `refuse` and `undo`, and of a batch's `decline` and `cancel`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PluginHostProjectRequest {
    pub project_id: crate::ProjectId,
}

// ── The call a plugin makes ─────────────────────────────────────────────────────────────

/// One call of a plugin to the host: `{ "method": "runs.request", "params": { … } }`, posted to
/// [`PLUGIN_HOST_URL_VAR`] with the ticket of [`PLUGIN_HOST_TICKET_VAR`], or piped to
/// `prometheon-tool host` on its standard input (a call can be larger than one argument may
/// be). The ticket names the plugin and the project, so no call carries either.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(tag = "method", content = "params")]
pub enum PluginHostCall {
    /// Ask the user to confirm a batch of runs. Needs `runs.start`, and `records.read` when a
    /// run's input names a record; only from an action call.
    #[serde(rename = "runs.request")]
    RunsRequest(PluginRunBatchRequest),
    /// Add reserved follow-up runs. Needs `runs.start`, and `records.read` when a run's input
    /// names a record; only from a host event of that batch.
    #[serde(rename = "runs.add")]
    RunsAdd(PluginRunAddRequest),
    /// One batch of this plugin with its runs.
    #[serde(rename = "runs.get")]
    RunsGet { batch_id: PluginRunBatchId },
    /// This plugin's batches in the project, newest first, optionally of one group.
    #[serde(rename = "runs.list")]
    RunsList {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        group: Option<String>,
    },
    /// The output of one run of this plugin.
    #[serde(rename = "runs.output")]
    RunsOutput {
        batch_id: PluginRunBatchId,
        key: String,
    },
    /// Stop one of this plugin's batches. Starts nothing, so it needs no grant.
    #[serde(rename = "runs.cancel")]
    RunsCancel { batch_id: PluginRunBatchId },
    /// The settings a proposal may change, as saved now. Needs `definitions.propose`.
    #[serde(rename = "definitions.settings")]
    DefinitionsSettings(PluginDefinitionQuery),
    /// Propose one change. Needs `definitions.propose`.
    #[serde(rename = "definitions.propose")]
    DefinitionsPropose(PluginProposalRequest),
    /// This plugin's proposals in the project, newest first, optionally of one group.
    #[serde(rename = "definitions.proposals")]
    DefinitionsProposals {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        group: Option<String>,
    },
}

impl PluginHostCall {
    /// The grants a call needs, every one of them; none for a call that only reads or stops
    /// the plugin's own work. Starting runs needs `runs.start`, and `records.read` too when
    /// any run's input names a record of the project or a reservation `reads_records`.
    #[must_use]
    pub fn required_grants(&self) -> Vec<PluginHostGrant> {
        let for_runs = |runs: &[PluginRunSpec], follow_ups: &[PluginRunReservation]| {
            let reads_records = runs
                .iter()
                .any(|run| run.input.iter().any(PluginRunInputPart::reads_records))
                || follow_ups.iter().any(|r| r.reads_records);
            if reads_records {
                vec![PluginHostGrant::RunsStart, PluginHostGrant::RecordsRead]
            } else {
                vec![PluginHostGrant::RunsStart]
            }
        };
        match self {
            Self::RunsRequest(request) => for_runs(&request.runs, &request.follow_ups),
            Self::RunsAdd(request) => for_runs(&request.runs, &[]),
            Self::DefinitionsSettings(_) | Self::DefinitionsPropose(_) => {
                vec![PluginHostGrant::DefinitionsPropose]
            }
            Self::RunsGet { .. }
            | Self::RunsList { .. }
            | Self::RunsOutput { .. }
            | Self::RunsCancel { .. }
            | Self::DefinitionsProposals { .. } => Vec::new(),
        }
    }
}

/// Why the host refused a call or a user's request about a batch or a proposal.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "code", rename_all = "snake_case")]
pub enum PluginHostRefusal {
    /// No ticket, an unknown one, or one whose call has ended.
    TicketRefused,
    /// The plugin is not installed, approved and on for this project.
    PluginNotEnabled,
    /// The user has not given this grant here, or the manifest does not ask for it.
    GrantMissing {
        grant: PluginHostGrant,
    },
    /// The call is allowed only from an action the user clicked, or from the batch's own host
    /// event.
    WrongCaller,
    /// The request does not fit: `field` names what, `reason` says why in one sentence.
    Invalid {
        field: String,
        reason: String,
    },
    /// A text looks like a credential (`definitions/secret-patterns.json`).
    SecretFound {
        field: String,
        pattern_id: String,
    },
    /// More runs than [`PLUGIN_RUN_BATCH_MAX_RUNS`], than the batch's `max_runs`, or than it
    /// has left.
    TooManyRuns {
        asked: u32,
        allowed: u32,
    },
    /// A follow-up run matches no reservation of its batch that has runs left (the same agent,
    /// model, tools and flow node); `key` names the run. No run of the call was added.
    NotReserved {
        key: String,
    },
    /// The plugin already has a batch open in this project.
    BatchOpen {
        batch_id: PluginRunBatchId,
    },
    UnknownBatch,
    /// The batch is not in the state the request needs (not running, already confirmed, ended).
    BatchState {
        status: PluginRunBatchStatus,
    },
    /// The figures changed since the user saw them. `preflight_hash` is the current one: the
    /// app reads the batch again and asks the user about the fresh figures.
    PreflightChanged {
        preflight_hash: Blake3Hash,
    },
    /// The batch would pass these limits as estimated.
    OverLimits {
        limits: Vec<PluginRunLimitKind>,
    },
    UnknownRun,
    /// The agent does not exist here, is not a CLI agent, or belongs to a plugin that is off.
    AgentNotRunnable {
        agent_id: AgentId,
    },
    /// The setting does not exist (no such agent, flow, node or talk line).
    UnknownTarget,
    /// The setting no longer holds the value the request rests on: the proposal's `before`
    /// for a proposal or an acceptance, its `applied` for an undo. Nothing was written.
    TargetChanged,
    /// The plugin has [`PLUGIN_PROPOSALS_MAX_PENDING`] proposals waiting already.
    TooManyPending,
    UnknownProposal,
    /// The proposal is not in the state the request needs.
    ProposalState {
        status: PluginProposalStatus,
    },
}

/// What the host answers to a [`PluginHostCall`]: `{ "answer": "batch", "value": { … } }`, or
/// `{ "answer": "refused", "value": { "code": … } }`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(tag = "answer", content = "value", rename_all = "snake_case")]
pub enum PluginHostAnswer {
    Batch(Box<PluginRunBatchView>),
    Batches(Vec<PluginRunBatchView>),
    Output(PluginRunOutput),
    Settings(Vec<PluginDefinitionSetting>),
    Proposal(Box<PluginProposal>),
    Proposals(Vec<PluginProposal>),
    Refused(PluginHostRefusal),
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
    fn grants_are_written_as_their_tokens() {
        for grant in PluginHostGrant::ALL {
            assert_eq!(serde_json::to_value(grant).ok(), Some(json!(grant.token())));
            assert_eq!(PluginHostGrant::from_token(grant.token()), Some(grant));
        }
        assert_eq!(PluginHostGrant::from_token("brain_write"), None);
        let app = json!({ "scope": { "kind": "app" },
                          "grants": [{ "grant": "runs.start", "allowed": true }] });
        // A project is named by its id, as docs/PLUGINS.md §7.2 writes it.
        let project = json!({ "scope": { "kind": "project", "project_id": "prj_1" },
                              "grants": [{ "grant": "records.read", "allowed": false }] });
        for set in [app, project] {
            assert_eq!(round_trip::<SetPluginGrantsRequest>(&set), Some(set));
        }
        // The scope of turning a plugin on names a folder and is not a grant scope.
        let by_folder = json!({ "scope": { "kind": "project", "workspace": "/w" }, "grants": [] });
        assert_eq!(round_trip::<SetPluginGrantsRequest>(&by_folder), None);
        // A key the scope or the request does not know is refused, never dropped: an app
        // scope that names a project would otherwise answer for every project.
        for scope in [
            json!({ "kind": "app", "project_id": "prj_1" }),
            json!({ "kind": "project", "project_id": "prj_1", "workspace": "/w" }),
        ] {
            let body = json!({ "scope": scope, "grants": [] });
            assert_eq!(round_trip::<SetPluginGrantsRequest>(&body), None, "{body}");
        }
        let extra = json!({ "scope": { "kind": "app" }, "grants": [], "project_id": "prj_1" });
        assert_eq!(round_trip::<SetPluginGrantsRequest>(&extra), None);
    }

    fn batch_request() -> Value {
        json!({ "method": "runs.request", "params": {
            "title": "Experiment: tone", "group": "lab_1",
            "runs": [
                { "key": "c_1/baseline", "agent_id": "agt_writer", "tools": "agent",
                  "input": [{ "kind": "text", "text": "Write a greeting." }] },
                { "key": "c_1/var_1", "label": "Case 1 · Friendlier", "agent_id": "agt_writer",
                  "flow_node": { "flow_id": "flw_1", "node_id": "n_1" },
                  "input": [{ "kind": "recorded_invocation", "invocation_id": "inv_1" }],
                  "main_prompt": "Be warm.", "model": "small", "effort": "low", "tools": "agent",
                  "plugins": { "knowledge": { "enabled": false } } }
            ],
            "follow_ups": [{ "agent_id": "agt_judge", "model": "small", "tools": "none",
                             "runs": 1, "label": "Judge runs" }],
            "limits": { "max_runs": 12, "max_tokens": 400_000, "run_timeout_secs": 600 }
        } })
    }

    #[test]
    fn calls_and_answers_round_trip() {
        let judge = json!({ "method": "runs.add", "params": { "batch_id": "prb_1", "runs": [
            { "key": "c_1/judge", "agent_id": "agt_judge", "tools": "none", "input": [
                { "kind": "text", "text": "Compare A and B." },
                { "kind": "run_output", "key": "c_1/baseline" },
                { "kind": "run_output", "key": "c_1/var_1" },
                { "kind": "session_record", "session_id": "ses_1" }] }] } });
        let propose = json!({ "method": "definitions.propose", "params": {
            "target": { "kind": "limit",
                        "limit": { "kind": "agent_max_turns", "agent_id": "agt_writer" } },
            "proposed": "12", "reason": "It ran out of turns twice.", "group": "ses_1",
            "evidence": { "session_id": "ses_1", "run_ids": ["run_1"] },
            "author_agent_id": "agt_coach", "expected_before": "8" } });
        let calls = [
            batch_request(),
            judge,
            json!({ "method": "runs.get", "params": { "batch_id": "prb_1" } }),
            json!({ "method": "runs.list", "params": { "group": "lab_1" } }),
            json!({ "method": "runs.list", "params": {} }),
            json!({ "method": "runs.output", "params": { "batch_id": "prb_1", "key": "c_1/var_1" } }),
            json!({ "method": "runs.cancel", "params": { "batch_id": "prb_1" } }),
            json!({ "method": "definitions.settings",
                    "params": { "agent_ids": ["agt_writer"], "prompts_only": true } }),
            propose,
            json!({ "method": "definitions.proposals", "params": {} }),
        ];
        for call in calls {
            assert_eq!(round_trip::<PluginHostCall>(&call), Some(call));
        }
        let refused = json!({ "answer": "refused", "value": { "code": "grant_missing",
                                                              "grant": "records.read" } });
        let not_reserved = json!({ "answer": "refused",
                                   "value": { "code": "not_reserved", "key": "c_1/judge" } });
        let stale = json!({ "answer": "refused",
                            "value": { "code": "preflight_changed", "preflight_hash": "h2" } });
        let output = json!({ "answer": "output", "value": { "batch_id": "prb_1", "key": "k",
            "run_id": "run_1", "text": "Hello.", "truncated": true } });
        for answer in [refused, not_reserved, stale, output] {
            assert_eq!(round_trip::<PluginHostAnswer>(&answer), Some(answer));
        }
    }

    #[test]
    fn starting_proposing_and_reading_records_each_need_their_grant() {
        let call = |v: Value| serde_json::from_value::<PluginHostCall>(v).ok();
        let grants = |v: Value| call(v).map(|c| c.required_grants());
        let text_only = json!({ "method": "runs.request", "params": {
            "title": "T", "limits": { "max_runs": 1 },
            "runs": [{ "key": "a", "agent_id": "agt_writer",
                       "input": [{ "kind": "text", "text": "Hi." },
                                 { "kind": "run_output", "key": "b" }] }] } });
        assert_eq!(
            grants(text_only.clone()),
            Some(vec![PluginHostGrant::RunsStart])
        );
        // Follow-ups reserved to read records need the grant at the request already.
        let mut reserving = text_only;
        reserving["params"]["follow_ups"] =
            json!([{ "agent_id": "agt_judge", "runs": 1, "reads_records": true }]);
        assert_eq!(
            grants(reserving),
            Some(vec![
                PluginHostGrant::RunsStart,
                PluginHostGrant::RecordsRead
            ])
        );
        // The batch of the other tests names a recorded invocation: starting runs alone does
        // not let a plugin put the project's records in front of its agent.
        let with_records = Some(vec![
            PluginHostGrant::RunsStart,
            PluginHostGrant::RecordsRead,
        ]);
        assert_eq!(grants(batch_request()), with_records);
        let add = json!({ "method": "runs.add", "params": { "batch_id": "b", "runs": [
            { "key": "j", "agent_id": "agt_judge",
              "input": [{ "kind": "session_record", "session_id": "ses_1" }] }] } });
        assert_eq!(grants(add), with_records);
        assert_eq!(
            grants(json!({ "method": "definitions.settings", "params": {} })),
            Some(vec![PluginHostGrant::DefinitionsPropose])
        );
        assert_eq!(
            grants(json!({ "method": "runs.cancel", "params": { "batch_id": "b" } })),
            Some(Vec::new())
        );
    }

    #[test]
    fn a_batch_and_its_events_round_trip() {
        let preflight = json!({ "runs": 2, "follow_up_runs": 1, "runs_with_write_tools": 2,
            "runs_reading_records": 1,
            "runs_per_plan": [{ "harness_id": "claude", "plan_label": "Max", "runs": 3 }],
            "estimated_tokens": { "input_tokens": 100, "output_tokens": 100 },
            "exceeded_limits": [], "preflight_hash": "h" });
        let run = json!({ "key": "c_1/baseline", "agent_id": "agt_writer", "harness_id": "claude",
            "state": "succeeded", "run_id": "run_1", "starts": 1, "duration_ms": 1200,
            "usage": { "input_tokens": 10, "output_tokens": 20 }, "finished_at_utc_ms": 9 });
        let skipped = json!({ "key": "c_1/var_1", "agent_id": "agt_writer", "state": "skipped",
            "reason": { "kind": "limit", "limit": "tokens" }, "starts": 0 });
        let batch = json!({ "batch_id": "prb_1", "plugin_id": "prompt-lab", "title": "T",
            "group": "lab_1", "state": "paused", "reason": "quota",
            "limits": { "max_runs": 12 }, "preflight": preflight, "runs": [run, skipped],
            "follow_ups_left": [{ "agent_id": "agt_judge", "model": "small", "tools": "none",
                                  "runs": 1 }],
            "starts": 1,
            "spent_tokens": { "input_tokens": 10, "output_tokens": 20 },
            "requested_at_utc_ms": 1, "confirmed_at_utc_ms": 2 });
        assert_eq!(
            round_trip::<PluginRunBatchView>(&batch),
            Some(batch.clone())
        );
        let events = [
            json!({ "event": "batch_confirmed", "batch": batch }),
            json!({ "event": "run_ended", "batch_id": "prb_1", "group": "lab_1", "run": run,
                    "output": { "batch_id": "prb_1", "key": "c_1/baseline", "run_id": "run_1",
                                "text": "Hello." } }),
        ];
        for event in events {
            assert_eq!(round_trip::<PluginHostEvent>(&event), Some(event));
        }
    }

    #[test]
    fn a_proposal_and_a_notice_round_trip() {
        let proposal = json!({ "proposal_id": "ppr_1", "plugin_id": "prompt-lab",
            "target": { "kind": "flow_node_task", "flow_id": "flw_1", "node_id": "n_1" },
            "proposed": "Be warm.", "diff": "@@ -0,0 +1 @@\n+Be warm.", "reason": "R",
            "status": "accepted_after_edit", "app_wide": true, "applied": "Be warm!",
            "produced_revision": 4,
            "created_at_utc_ms": 1, "accepted_at_utc_ms": 2, "settled_at_utc_ms": 2 });
        let view = json!({ "proposal": proposal, "impact": {
            "before": { "runs": 9, "succeeded": 7, "outputs_refused": 1, "stuck": 0,
                        "fallback_moves": 0 },
            "after": { "runs": 3, "succeeded": 3, "outputs_refused": 0, "stuck": 0,
                       "fallback_moves": 0 },
            "min_runs_threshold": 5 } });
        let notice = json!({ "plugin_id": "prompt-lab", "name": "Prompt Lab", "version": "1.0.0",
            "author": "Someone", "runs_programs": ["node server.mjs"],
            "requested_grants": ["runs.start", "records.read", "definitions.propose"],
            "spends_quota": true, "reads_records": true, "reviewed_by_prometheon": false,
            "notice_hash": "h" });
        assert_eq!(round_trip::<PluginProposalView>(&view), Some(view));
        assert_eq!(round_trip::<PluginThirdPartyNotice>(&notice), Some(notice));
    }
}
