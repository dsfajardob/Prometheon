//! The pure rules of the plugin host API (D-093, `docs/PLUGINS.md` §7): what a ticket allows,
//! the grants a call needs, how a follow-up run is held to its reservation, the figures and the
//! hash of a batch's preflight, the limits a running batch stops at, and the one setting of an
//! agent or a flow a proposal reads and writes, with the check that it still holds the value a
//! request rests on.
//!
//! No I/O: the daemon gathers the definitions, the catalog and the past runs, and stores what
//! these functions answer.

use std::{collections::BTreeMap, num::NonZeroU32};

use flow_contracts::{
    AgentId, AgentOverride, AgentProfile, AgentRuntimeConfig, Blake3Hash, EffortId, FlowGraph,
    FlowId, HarnessId, ModelPrice, NodeId, NodeKind, PLUGIN_HOST_KEY_MAX_CHARS,
    PluginDefinitionLimit, PluginDefinitionTarget, PluginHostCall, PluginHostGrant, PluginId,
    PluginImpactRecord, PluginProposalImpact, PluginRunBatchId, PluginRunFlowNode,
    PluginRunInputPart, PluginRunLimitKind, PluginRunLimits, PluginRunPreflight,
    PluginRunReservation, PluginRunSpec, PluginRunTools, PluginRunsPerPlan, ProjectId, TokenUsage,
};
use serde::Serialize;

use crate::{MIN_RUNS_FOR_STATS, adds_hidden_char, collect_secret_pattern_hits};

/// The domain of a preflight hash: no other hash of the app hashes alike.
pub const PLUGIN_RUN_PREFLIGHT_DOMAIN: &str = "prometheon.plugin-run-preflight.v1";
/// The longest a ticket lives, whatever the call it was made for.
pub const PLUGIN_HOST_TICKET_MAX_SECS: u64 = 600;

const DIFF_CONTEXT_LINES: usize = 3;
const MAX_DIFF_CELLS: usize = 1_000_000;

// ── Keys ────────────────────────────────────────────────────────────────────────────────────

/// A run's key or a group: 1 to [`PLUGIN_HOST_KEY_MAX_CHARS`] of `A-Z a-z 0-9 . _ - : /`.
#[must_use]
pub fn is_host_key(key: &str) -> bool {
    let chars = key.chars().count();
    (1..=PLUGIN_HOST_KEY_MAX_CHARS).contains(&chars)
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | ':' | '/'))
}

/// A model or effort id that could be read as a CLI option or split on a command line.
#[must_use]
pub fn is_unsafe_cli_id(id: &str) -> bool {
    id.trim().is_empty() || id.starts_with('-') || id.chars().any(char::is_whitespace)
}

// ── Tickets and grants ──────────────────────────────────────────────────────────────────────

/// The call a ticket was made for, which decides what it allows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostTicketCall {
    /// An action the user clicked.
    Action,
    /// `batch_confirmed` or `run_ended` of this batch.
    BatchEvent(PluginRunBatchId),
    /// `batch_ended` or `proposal_settled`.
    Settled,
}

/// Whether a ticket made for `ticket` allows `call`: an action allows every method but
/// `runs.add`; a batch's own `batch_confirmed` and `run_ended` every method but `runs.request`,
/// and `runs.add` for that batch only; `batch_ended` and `proposal_settled` neither.
#[must_use]
pub fn ticket_allows(ticket: &HostTicketCall, call: &PluginHostCall) -> bool {
    let (request, add) = match call {
        PluginHostCall::RunsRequest(_) => (true, None),
        PluginHostCall::RunsAdd(add) => (false, Some(&add.batch_id)),
        PluginHostCall::RunsGet { .. }
        | PluginHostCall::RunsList { .. }
        | PluginHostCall::RunsOutput { .. }
        | PluginHostCall::RunsCancel { .. }
        | PluginHostCall::DefinitionsSettings(_)
        | PluginHostCall::DefinitionsPropose(_)
        | PluginHostCall::DefinitionsProposals { .. } => (false, None),
    };
    match ticket {
        HostTicketCall::Action => add.is_none(),
        HostTicketCall::BatchEvent(batch) => !request && add.is_none_or(|id| id == batch),
        HostTicketCall::Settled => !request && add.is_none(),
    }
}

/// The first grant `call` needs ([`PluginHostCall::required_grants`]) that is not among the
/// grants that hold; `None` when it needs none or every one holds.
#[must_use]
pub fn missing_grant(
    call: &PluginHostCall,
    holding: &[PluginHostGrant],
) -> Option<PluginHostGrant> {
    call.required_grants()
        .into_iter()
        .find(|grant| !holding.contains(grant))
}

// ── Follow-up runs ──────────────────────────────────────────────────────────────────────────

/// Whether `run` states what `reservation` reserved: the same agent, model (a missing one
/// matches only a run that names none), tools and flow node; a record in its input only when
/// the reservation `reads_records`; and no plugin changes, which no reservation holds.
#[must_use]
pub fn reservation_matches(reservation: &PluginRunReservation, run: &PluginRunSpec) -> bool {
    let reads = run.input.iter().any(PluginRunInputPart::reads_records);
    reservation.agent_id == run.agent_id
        && reservation.model == run.model
        && reservation.tools == run.tools
        && reservation.flow_node == run.flow_node
        && (reservation.reads_records || !reads)
        && run.plugins.as_ref().is_none_or(BTreeMap::is_empty)
}

/// What is left of `left` once each of `runs` took one run off the first matching reservation
/// with runs left; a reservation with none left is dropped. All or nothing: `Err` names the key
/// of the first run no reservation holds, and then no run is taken.
///
/// # Errors
/// The key of the first run that matches no reservation with runs left.
pub fn take_follow_ups(
    left: &[PluginRunReservation],
    runs: &[PluginRunSpec],
) -> Result<Vec<PluginRunReservation>, String> {
    let mut left = left.to_vec();
    for run in runs {
        let slot = left
            .iter_mut()
            .find(|r| r.runs > 0 && reservation_matches(r, run))
            .ok_or_else(|| run.key.clone())?;
        slot.runs -= 1;
    }
    left.retain(|r| r.runs > 0);
    Ok(left)
}

// ── Preflight ───────────────────────────────────────────────────────────────────────────────

/// The batch a preflight is for.
#[derive(Clone, Copy, Debug)]
pub struct PreflightHead<'a> {
    pub plugin_id: &'a PluginId,
    pub project_id: &'a ProjectId,
    pub title: &'a str,
    pub group: Option<&'a str>,
}

/// One listed run as the host resolved it.
#[derive(Clone, Debug, PartialEq)]
pub struct PlannedRun {
    pub key: String,
    pub agent_id: AgentId,
    pub harness_id: HarnessId,
    pub plan_label: Option<String>,
    /// `None`: the CLI's default model.
    pub model: Option<String>,
    pub effort: Option<String>,
    pub tools_asked: PluginRunTools,
    /// What its CLI is held to: `ReadOnly` where `None` was asked and reading cannot be turned
    /// off.
    pub tools_enforced: PluginRunTools,
    pub flow_node: Option<PluginRunFlowNode>,
    /// [`text_hash`] of the resolved input.
    pub input_hash: String,
    /// [`text_hash`] of each prompt the run replaces, in the order system, main.
    pub replaced_prompt_hashes: Vec<String>,
    /// The run's plugin changes as JSON (`""` without any).
    pub plugin_changes: String,
    /// The agent keeps an edit or a shell tool.
    pub write_tools: bool,
    pub reads_records: bool,
    pub estimate: TokenUsage,
    pub estimated_cost_usd: Option<f64>,
}

/// One reservation as the host resolved it.
#[derive(Clone, Debug, PartialEq)]
pub struct PlannedReservation {
    pub reservation: PluginRunReservation,
    pub harness_id: HarnessId,
    pub plan_label: Option<String>,
    pub write_tools: bool,
    pub estimate_per_run: TokenUsage,
    pub cost_per_run: Option<f64>,
}

/// The hash of a text that the preflight covers instead of the text itself.
#[must_use]
pub fn text_hash(text: &str) -> String {
    blake3::hash(text.as_bytes()).to_hex().to_string()
}

/// The mean of `past`; `None` without any.
#[must_use]
pub fn average_usage(past: &[TokenUsage]) -> Option<TokenUsage> {
    let n = u64::try_from(past.len()).ok().filter(|n| *n > 0)?;
    let (input, output) = past.iter().fold((0_u64, 0_u64), |(i, o), u| {
        (
            i.saturating_add(u.input_tokens),
            o.saturating_add(u.output_tokens),
        )
    });
    Some(TokenUsage {
        input_tokens: input / n,
        output_tokens: output / n,
    })
}

/// The estimate of one run: the mean of the agent's past runs when there are any (they carry
/// what its CLI adds), else the text's own tokens in and as many out.
#[must_use]
pub fn estimate_run_tokens(text_tokens: u64, past: Option<TokenUsage>) -> TokenUsage {
    past.map_or(
        TokenUsage {
            input_tokens: text_tokens,
            output_tokens: text_tokens,
        },
        |p| TokenUsage {
            input_tokens: p.input_tokens.max(text_tokens),
            output_tokens: p.output_tokens,
        },
    )
}

/// The estimated cost in US dollars of `usage` at `price` per million tokens; `None` without a
/// price.
#[must_use]
pub fn estimate_cost_usd(usage: TokenUsage, price: Option<&ModelPrice>) -> Option<f64> {
    let price = price?;
    #[allow(clippy::cast_precision_loss)]
    let cost = (usage.input_tokens as f64)
        .mul_add(price.input, usage.output_tokens as f64 * price.output)
        / 1_000_000.0;
    Some(cost)
}

fn add_cost(a: Option<f64>, b: Option<f64>) -> Option<f64> {
    a.zip(b).map(|(a, b)| a + b)
}

/// The limits a batch would pass as estimated: `Runs` past `max_runs`, `Tokens` past
/// `max_tokens`, `Cost` past `max_cost_usd` or with a cost limit and no estimate.
#[must_use]
pub fn exceeded_limits(
    limits: &PluginRunLimits,
    runs: u32,
    tokens: TokenUsage,
    cost: Option<f64>,
) -> Vec<PluginRunLimitKind> {
    let mut out = Vec::new();
    if runs > limits.max_runs.get() {
        out.push(PluginRunLimitKind::Runs);
    }
    if limits.max_tokens.is_some_and(|max| tokens.total() > max) {
        out.push(PluginRunLimitKind::Tokens);
    }
    if let Some(max) = limits.max_cost_usd
        && cost.is_none_or(|c| c > max)
    {
        out.push(PluginRunLimitKind::Cost);
    }
    out
}

/// The figures of a batch and the hash over them and every fact behind them.
#[must_use]
pub fn compute_preflight(
    head: PreflightHead<'_>,
    runs: &[PlannedRun],
    reservations: &[PlannedReservation],
    limits: &PluginRunLimits,
    past_runs: Option<u32>,
) -> PluginRunPreflight {
    let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    let reserved: u32 = reservations
        .iter()
        .fold(0, |n, r| n.saturating_add(r.reservation.runs));
    let reserved_where = |pick: fn(&PlannedReservation) -> bool| {
        reservations
            .iter()
            .filter(|r| pick(r))
            .fold(0_u32, |n, r| n.saturating_add(r.reservation.runs))
    };
    let mut per_plan: BTreeMap<(HarnessId, Option<String>), u32> = BTreeMap::new();
    for run in runs {
        let slot = per_plan
            .entry((run.harness_id.clone(), run.plan_label.clone()))
            .or_default();
        *slot = slot.saturating_add(1);
    }
    for r in reservations {
        let slot = per_plan
            .entry((r.harness_id.clone(), r.plan_label.clone()))
            .or_default();
        *slot = slot.saturating_add(r.reservation.runs);
    }
    let mut tokens = TokenUsage::default();
    let mut cost = Some(0.0);
    for run in runs {
        tokens = tokens.saturating_add(&run.estimate);
        cost = add_cost(cost, run.estimated_cost_usd);
    }
    for r in reservations {
        for _ in 0..r.reservation.runs {
            tokens = tokens.saturating_add(&r.estimate_per_run);
            cost = add_cost(cost, r.cost_per_run);
        }
    }
    let file_access = runs
        .iter()
        .filter(|r| r.tools_asked != r.tools_enforced)
        .map(|r| {
            format!(
                "Run '{}' asked for no file tools, but {} cannot turn reading off: it can still read the project's files.",
                r.key, r.harness_id
            )
        })
        .collect();
    let mut preflight = PluginRunPreflight {
        runs: count(runs.len()),
        follow_up_runs: reserved,
        runs_with_write_tools: count(runs.iter().filter(|r| r.write_tools).count())
            .saturating_add(reserved_where(|r| r.write_tools)),
        runs_reading_records: count(runs.iter().filter(|r| r.reads_records).count())
            .saturating_add(reserved_where(|r| r.reservation.reads_records)),
        runs_per_plan: per_plan
            .into_iter()
            .map(|((harness_id, plan_label), runs)| PluginRunsPerPlan {
                harness_id,
                plan_label,
                runs,
            })
            .collect(),
        estimated_tokens: tokens,
        estimated_cost_usd: cost,
        estimated_from_past_runs: past_runs.filter(|n| *n > 0),
        exceeded_limits: Vec::new(),
        file_access,
        preflight_hash: Blake3Hash::new(String::new()),
    };
    preflight.exceeded_limits = exceeded_limits(
        limits,
        preflight.runs.saturating_add(reserved),
        tokens,
        cost,
    );
    preflight.preflight_hash = preflight_hash(head, runs, reservations, limits, &preflight);
    preflight
}

/// BLAKE3 over [`PLUGIN_RUN_PREFLIGHT_DOMAIN`] and each part with its length before it: the
/// batch (plugin, project, title, group); each run (key, resolved agent, CLI, plan, model,
/// effort, the tools asked and those its CLI is held to, flow node, the hash of its resolved
/// input and of each prompt it replaces, its plugin changes); each reservation (agent, model,
/// tools, flow node, runs, whether it reads records); the limits; and the figures.
/// `figures.preflight_hash` is not read.
#[must_use]
pub fn preflight_hash(
    head: PreflightHead<'_>,
    runs: &[PlannedRun],
    reservations: &[PlannedReservation],
    limits: &PluginRunLimits,
    figures: &PluginRunPreflight,
) -> Blake3Hash {
    let mut p = Parts::new();
    p.text(head.plugin_id.as_str())
        .text(head.project_id.as_str())
        .text(head.title)
        .opt(head.group);
    p.num(runs.len() as u64);
    for run in runs {
        p.text(&run.key)
            .text(run.agent_id.as_str())
            .text(run.harness_id.as_str())
            .opt(run.plan_label.as_deref())
            .opt(run.model.as_deref())
            .opt(run.effort.as_deref())
            .json(&run.tools_asked)
            .json(&run.tools_enforced)
            .json(&run.flow_node)
            .text(&run.input_hash)
            .num(run.replaced_prompt_hashes.len() as u64);
        for hash in &run.replaced_prompt_hashes {
            p.text(hash);
        }
        p.text(&run.plugin_changes);
    }
    p.num(reservations.len() as u64);
    for r in reservations {
        let r = &r.reservation;
        p.text(r.agent_id.as_str())
            .opt(r.model.as_deref())
            .json(&r.tools)
            .json(&r.flow_node)
            .num(u64::from(r.runs))
            .num(u64::from(r.reads_records));
    }
    p.num(u64::from(limits.max_runs.get()))
        .opt_num(limits.max_tokens)
        .float(limits.max_cost_usd)
        .opt_num(limits.run_timeout_secs.map(|t| u64::from(t.get())));
    p.num(u64::from(figures.runs))
        .num(u64::from(figures.follow_up_runs))
        .num(u64::from(figures.runs_with_write_tools))
        .num(u64::from(figures.runs_reading_records))
        .num(figures.runs_per_plan.len() as u64);
    for plan in &figures.runs_per_plan {
        p.text(plan.harness_id.as_str())
            .opt(plan.plan_label.as_deref())
            .num(u64::from(plan.runs));
    }
    p.num(figures.estimated_tokens.input_tokens)
        .num(figures.estimated_tokens.output_tokens)
        .float(figures.estimated_cost_usd)
        .opt_num(figures.estimated_from_past_runs.map(u64::from))
        .json(&figures.exceeded_limits)
        .num(figures.file_access.len() as u64);
    for line in &figures.file_access {
        p.text(line);
    }
    Blake3Hash::new(p.0.finalize().to_hex().to_string())
}

/// The parts of a hash, each with its length before it.
struct Parts(blake3::Hasher);

impl Parts {
    fn new() -> Self {
        let mut hasher = blake3::Hasher::new();
        hasher.update(PLUGIN_RUN_PREFLIGHT_DOMAIN.as_bytes());
        Self(hasher)
    }

    fn part(&mut self, bytes: &[u8]) -> &mut Self {
        self.0.update(&(bytes.len() as u64).to_le_bytes());
        self.0.update(bytes);
        self
    }

    fn text(&mut self, text: &str) -> &mut Self {
        self.part(text.as_bytes())
    }

    /// A missing value and an empty one hash apart.
    fn opt(&mut self, text: Option<&str>) -> &mut Self {
        match text {
            None => self.part(&[0]),
            Some(text) => {
                let mut bytes = Vec::with_capacity(text.len() + 1);
                bytes.push(1);
                bytes.extend_from_slice(text.as_bytes());
                self.part(&bytes)
            }
        }
    }

    fn num(&mut self, n: u64) -> &mut Self {
        self.part(&n.to_le_bytes())
    }

    fn opt_num(&mut self, n: Option<u64>) -> &mut Self {
        match n {
            None => self.part(&[0]),
            Some(n) => self.part(&[[1].as_slice(), &n.to_le_bytes()].concat()),
        }
    }

    fn float(&mut self, f: Option<f64>) -> &mut Self {
        self.opt_num(f.map(f64::to_bits))
    }

    fn json<T: Serialize>(&mut self, value: &T) -> &mut Self {
        self.text(&serde_json::to_string(value).unwrap_or_default())
    }
}

// ── A running batch ─────────────────────────────────────────────────────────────────────────

/// The first limit a batch has reached with `starts` CLI starts, `spent` tokens and `cost`
/// (unknown once a run had no price): no further run starts. Tokens first, then cost, then the
/// run count.
#[must_use]
pub fn limit_reached(
    limits: &PluginRunLimits,
    starts: u32,
    spent: TokenUsage,
    cost: Option<f64>,
) -> Option<PluginRunLimitKind> {
    if limits.max_tokens.is_some_and(|max| spent.total() >= max) {
        return Some(PluginRunLimitKind::Tokens);
    }
    if limits
        .max_cost_usd
        .zip(cost)
        .is_some_and(|(max, c)| c >= max)
    {
        return Some(PluginRunLimitKind::Cost);
    }
    (starts >= limits.max_runs.get()).then_some(PluginRunLimitKind::Runs)
}

// ── Runs ────────────────────────────────────────────────────────────────────────────────────

/// The tools a run's agent keeps: `Agent` keeps its own; `ReadOnly` keeps reading only; `None`
/// keeps nothing where `cli_hides_reading`, else reading only.
pub fn apply_run_tools(agent: &mut AgentProfile, tools: PluginRunTools, cli_hides_reading: bool) {
    let AgentRuntimeConfig::CliHarness { tools: t, .. } = &mut agent.runtime else {
        return;
    };
    match tools {
        PluginRunTools::Agent => return,
        PluginRunTools::ReadOnly => t.read = true,
        PluginRunTools::None => t.read = !cli_hides_reading,
    }
    (t.edit, t.shell, t.web) = (false, false, false);
    t.library_item_ids.clear();
}

/// Whether the agent keeps an edit or a shell tool.
#[must_use]
pub fn keeps_write_tools(agent: &AgentProfile) -> bool {
    match &agent.runtime {
        AgentRuntimeConfig::CliHarness { tools, .. } => tools.edit || tools.shell,
        AgentRuntimeConfig::CustomProgram { .. } => false,
    }
}

/// `saved` as an agent node with `node` overrides runs it (its model, effort, prompts, tools and
/// budgets folded over the agent's own), or `saved` itself without overrides.
#[must_use]
pub fn agent_at_node(saved: &AgentProfile, node: Option<&AgentOverride>) -> AgentProfile {
    let mut agent = saved.clone();
    let Some(ov) = node else { return agent };
    let r = crate::resolve_agent(saved, &[(flow_contracts::OverrideLayer::FlowNode, ov)]);
    if let AgentRuntimeConfig::CliHarness {
        model,
        effort,
        system_prompt,
        main_prompt,
        tools,
        ..
    } = &mut agent.runtime
    {
        *model = r.model.unwrap_or_default();
        *effort = r.effort;
        *system_prompt = r.system_prompt;
        *main_prompt = r.main_prompt;
        *tools = r.tools;
    }
    agent.budgets = r.budgets;
    agent
}

// ── Definition settings ─────────────────────────────────────────────────────────────────────

/// The one definition a proposal's target lives in.
#[derive(Clone, Debug, PartialEq)]
pub enum HostDefinition {
    Agent(Box<AgentProfile>),
    Flow(Box<FlowGraph>),
}

/// Where a target's setting lives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TargetPlace<'t> {
    Agent(&'t AgentId),
    /// A node of a flow.
    Node(&'t FlowId, &'t NodeId),
    /// A talk line of a flow.
    Line(&'t FlowId, &'t str),
}

impl TargetPlace<'_> {
    /// The flow the setting belongs to; `None` for an agent's.
    #[must_use]
    pub const fn flow(&self) -> Option<&FlowId> {
        match self {
            Self::Agent(_) => None,
            Self::Node(flow, _) | Self::Line(flow, _) => Some(flow),
        }
    }
}

/// Why a setting cannot be read or written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SettingProblem {
    /// No such agent, flow, node or talk line, or the setting does not apply to it.
    UnknownTarget,
    /// The value does not fit: one sentence.
    Invalid(String),
    /// The value looks like a credential.
    Secret(String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Field {
    SystemPrompt,
    MainPrompt,
    Model,
    Effort,
    Timeout,
    MaxTurns,
    MaxConsults,
    Task,
    Rounds,
    Purpose,
    Messages,
}

/// Where the setting of `target` lives, and which it is.
fn parts(target: &PluginDefinitionTarget) -> (Field, TargetPlace<'_>) {
    use PluginDefinitionLimit as L;
    use PluginDefinitionTarget as T;
    match target {
        T::AgentSystemPrompt { agent_id } => (Field::SystemPrompt, TargetPlace::Agent(agent_id)),
        T::AgentMainPrompt { agent_id } => (Field::MainPrompt, TargetPlace::Agent(agent_id)),
        T::AgentModel { agent_id } => (Field::Model, TargetPlace::Agent(agent_id)),
        T::AgentEffort { agent_id } => (Field::Effort, TargetPlace::Agent(agent_id)),
        T::FlowNodeTask { flow_id, node_id } => (Field::Task, TargetPlace::Node(flow_id, node_id)),
        T::TalkLine {
            flow_id,
            talk_line_id,
        } => (Field::Purpose, TargetPlace::Line(flow_id, talk_line_id)),
        T::Limit { limit } => match limit {
            L::AgentTimeoutSecs { agent_id } => (Field::Timeout, TargetPlace::Agent(agent_id)),
            L::AgentMaxTurns { agent_id } => (Field::MaxTurns, TargetPlace::Agent(agent_id)),
            L::AgentMaxConsults { agent_id } => (Field::MaxConsults, TargetPlace::Agent(agent_id)),
            L::LoopMaxIterations { flow_id, node_id } => {
                (Field::Rounds, TargetPlace::Node(flow_id, node_id))
            }
            L::TalkLineMaxMessages {
                flow_id,
                talk_line_id,
            } => (Field::Messages, TargetPlace::Line(flow_id, talk_line_id)),
        },
    }
}

/// Where `target`'s setting lives.
#[must_use]
pub fn target_place(target: &PluginDefinitionTarget) -> TargetPlace<'_> {
    parts(target).1
}

/// Whether `target` is a prompt or a task (what `prompts_only` keeps).
#[must_use]
pub fn is_prompt_target(target: &PluginDefinitionTarget) -> bool {
    matches!(
        parts(target).0,
        Field::SystemPrompt | Field::MainPrompt | Field::Task | Field::Purpose
    )
}

/// Every setting a proposal may change of `def`, in a fixed order; with `prompts_only`, only
/// its prompts and tasks.
#[must_use]
pub fn settings_of(def: &HostDefinition, prompts_only: bool) -> Vec<PluginDefinitionTarget> {
    use PluginDefinitionLimit as L;
    use PluginDefinitionTarget as T;
    let mut out = Vec::new();
    match def {
        HostDefinition::Agent(agent) => {
            if !matches!(agent.runtime, AgentRuntimeConfig::CliHarness { .. }) {
                return out;
            }
            let agent_id = || agent.id.clone();
            out.push(T::AgentSystemPrompt {
                agent_id: agent_id(),
            });
            out.push(T::AgentMainPrompt {
                agent_id: agent_id(),
            });
            if !prompts_only {
                out.push(T::AgentModel {
                    agent_id: agent_id(),
                });
                out.push(T::AgentEffort {
                    agent_id: agent_id(),
                });
                for limit in [
                    L::AgentTimeoutSecs {
                        agent_id: agent_id(),
                    },
                    L::AgentMaxTurns {
                        agent_id: agent_id(),
                    },
                    L::AgentMaxConsults {
                        agent_id: agent_id(),
                    },
                ] {
                    out.push(T::Limit { limit });
                }
            }
        }
        HostDefinition::Flow(flow) => {
            for node in &flow.nodes {
                let (flow_id, node_id) = (flow.id.clone(), node.id.clone());
                match &node.kind {
                    NodeKind::Agent { .. } => out.push(T::FlowNodeTask { flow_id, node_id }),
                    NodeKind::LoopController { .. } if !prompts_only => out.push(T::Limit {
                        limit: L::LoopMaxIterations { flow_id, node_id },
                    }),
                    NodeKind::LoopController { .. }
                    | NodeKind::Start {}
                    | NodeKind::End {}
                    | NodeKind::Input { .. }
                    | NodeKind::Code { .. }
                    | NodeKind::Harness { .. }
                    | NodeKind::Router { .. }
                    | NodeKind::SubFlow { .. } => {}
                }
            }
            let lines = flow.ui_meta.as_ref().and_then(|m| m.talk_lines.as_ref());
            for line in lines.into_iter().flatten() {
                let (flow_id, talk_line_id) = (flow.id.clone(), line.id.clone());
                out.push(T::TalkLine {
                    flow_id: flow_id.clone(),
                    talk_line_id: talk_line_id.clone(),
                });
                if !prompts_only {
                    out.push(T::Limit {
                        limit: L::TalkLineMaxMessages {
                            flow_id,
                            talk_line_id,
                        },
                    });
                }
            }
        }
    }
    out
}

/// The one field of a definition a target names.
enum Slot<'d> {
    /// A text where empty means unset: a prompt or the model.
    Text(&'d mut String),
    OptText(&'d mut Option<String>),
    /// A node's task, inside its optional overrides.
    Task(&'d mut Option<AgentOverride>),
    Effort(&'d mut Option<EffortId>),
    Count(&'d mut NonZeroU32),
    OptCount(&'d mut Option<NonZeroU32>),
    OptWhole(&'d mut Option<u32>),
}

/// A whole number written the one way it prints, so the value read back is the value written.
fn whole(value: &str) -> Option<u32> {
    value.parse().ok().filter(|n: &u32| n.to_string() == value)
}

impl Slot<'_> {
    fn get(&self) -> Option<String> {
        match self {
            Self::Text(text) => Some((**text).clone()).filter(|t| !t.is_empty()),
            Self::OptText(text) => (**text).clone(),
            Self::Task(ov) => ov.as_ref().and_then(|ov| ov.main_prompt.clone()),
            Self::Effort(effort) => effort.as_ref().map(|e| e.as_str().to_owned()),
            Self::Count(n) => Some(n.to_string()),
            Self::OptCount(n) => n.map(|n| n.to_string()),
            Self::OptWhole(n) => n.map(|n| n.to_string()),
        }
    }

    /// Writes `value` (`None`: unset); `false` when the field cannot hold it.
    fn set(self, value: Option<&str>) -> bool {
        let text = value.map(str::to_owned);
        let whole = value.map(whole);
        let count = whole.map(|n| n.and_then(NonZeroU32::new));
        match self {
            Self::Text(t) => *t = text.unwrap_or_default(),
            Self::OptText(t) => *t = text,
            Self::Task(ov) => {
                let task = AgentOverride {
                    main_prompt: text,
                    ..ov.take().unwrap_or_default()
                };
                *ov = (task != AgentOverride::default()).then_some(task);
            }
            Self::Effort(effort) => *effort = text.map(EffortId::new),
            Self::Count(n) => return count.flatten().map(|c| *n = c).is_some(),
            Self::OptCount(n) if count != Some(None) => *n = count.flatten(),
            Self::OptWhole(n) if whole != Some(None) => *n = whole.flatten(),
            Self::OptCount(_) | Self::OptWhole(_) => return false,
        }
        true
    }

    /// The least whole number the field holds.
    const fn min(&self) -> u32 {
        match self {
            Self::OptWhole(_) => 0,
            Self::Text(_)
            | Self::OptText(_)
            | Self::Task(_)
            | Self::Effort(_)
            | Self::Count(_)
            | Self::OptCount(_) => 1,
        }
    }
}

fn slot<'d>(
    target: &PluginDefinitionTarget,
    def: &'d mut HostDefinition,
) -> Result<Slot<'d>, SettingProblem> {
    use AgentRuntimeConfig::CliHarness as Cli;
    let (field, place) = parts(target);
    let same = match (&*def, place) {
        (HostDefinition::Agent(agent), TargetPlace::Agent(id)) => &agent.id == id,
        (HostDefinition::Flow(flow), TargetPlace::Node(fid, _) | TargetPlace::Line(fid, _)) => {
            &flow.id == fid
        }
        (HostDefinition::Agent(_), TargetPlace::Node(..) | TargetPlace::Line(..))
        | (HostDefinition::Flow(_), TargetPlace::Agent(_)) => false,
    };
    if !same {
        return Err(SettingProblem::UnknownTarget);
    }
    let found = match (def, place) {
        (HostDefinition::Agent(agent), TargetPlace::Agent(_)) => {
            match (field, &mut agent.runtime) {
                (Field::SystemPrompt, Cli { system_prompt, .. }) => Some(Slot::Text(system_prompt)),
                (Field::MainPrompt, Cli { main_prompt, .. }) => Some(Slot::Text(main_prompt)),
                (Field::Model, Cli { model, .. }) => Some(Slot::Text(model)),
                (Field::Effort, Cli { effort, .. }) => Some(Slot::Effort(effort)),
                (Field::Timeout, _) => Some(Slot::Count(&mut agent.budgets.timeout_secs)),
                (Field::MaxTurns, _) => Some(Slot::OptCount(&mut agent.budgets.max_turns)),
                (Field::MaxConsults, _) => Some(Slot::OptWhole(&mut agent.budgets.max_consults)),
                _ => None,
            }
        }
        (HostDefinition::Flow(flow), TargetPlace::Node(_, id)) => {
            let node = flow.nodes.iter_mut().find(|n| &n.id == id);
            match (field, node.map(|n| &mut n.kind)) {
                (Field::Task, Some(NodeKind::Agent { overrides, .. })) => {
                    Some(Slot::Task(overrides))
                }
                (Field::Rounds, Some(NodeKind::LoopController { policy })) => {
                    Some(Slot::Count(&mut policy.max_iterations))
                }
                _ => None,
            }
        }
        (HostDefinition::Flow(flow), TargetPlace::Line(_, id)) => {
            let lines = flow.ui_meta.as_mut().and_then(|m| m.talk_lines.as_mut());
            let line = lines.into_iter().flatten().find(|line| line.id == id);
            match (field, line) {
                (Field::Purpose, Some(line)) => Some(Slot::OptText(&mut line.purpose)),
                (Field::Messages, Some(line)) => Some(Slot::OptCount(&mut line.max_messages)),
                _ => None,
            }
        }
        _ => None,
    };
    found.ok_or(SettingProblem::UnknownTarget)
}

/// The value `target`'s setting holds in `def` now; `None` when it is not set.
///
/// # Errors
/// [`SettingProblem::UnknownTarget`] when `def` has no such setting.
pub fn read_setting(
    def: &HostDefinition,
    target: &PluginDefinitionTarget,
) -> Result<Option<String>, SettingProblem> {
    let mut copy = def.clone();
    Ok(slot(target, &mut copy)?.get())
}

/// Whether the setting still holds the value a request rests on: the proposal's `before` for a
/// proposal or an acceptance, its `applied` for an undo. Only an exact match holds.
#[must_use]
pub fn setting_holds(now: Option<&str>, rests_on: Option<&str>) -> bool {
    now == rests_on
}

/// Checks `value` as the value of `target`'s setting would be checked on the agent or flow
/// itself: not empty, no added hidden character, no control character but a line break or a
/// tab, nothing credential-shaped, a model or effort id that is no CLI option (an effort in
/// lower case), a limit a whole number the field holds; and not the value it holds now.
///
/// # Errors
/// [`SettingProblem::Invalid`] or [`SettingProblem::Secret`], or
/// [`SettingProblem::UnknownTarget`] when `def` has no such setting.
pub fn check_setting_value(
    def: &HostDefinition,
    target: &PluginDefinitionTarget,
    value: &str,
) -> Result<(), SettingProblem> {
    write_setting(&mut def.clone(), target, value).map(|_| ())
}

/// Writes `value` into `target`'s setting of `def` after [`check_setting_value`]'s checks;
/// answers the value it held before.
///
/// # Errors
/// As [`check_setting_value`].
pub fn write_setting(
    def: &mut HostDefinition,
    target: &PluginDefinitionTarget,
    value: &str,
) -> Result<Option<String>, SettingProblem> {
    let field = parts(target).0;
    let slot = slot(target, def)?;
    let held = slot.get();
    let invalid = |s: &str| Err(SettingProblem::Invalid(s.to_owned()));
    if held.as_deref() == Some(value) {
        return invalid("The value is the one the setting holds now.");
    }
    if value.trim().is_empty() {
        return invalid("The value is empty.");
    }
    if adds_hidden_char(held.as_deref().unwrap_or(""), value) {
        return invalid("The value adds a hidden character.");
    }
    if value
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
    {
        return invalid("The value holds control characters.");
    }
    if let Some(pattern) = collect_secret_pattern_hits(value).into_iter().next() {
        return Err(SettingProblem::Secret(pattern));
    }
    let id = matches!(field, Field::Model | Field::Effort) && is_unsafe_cli_id(value);
    if id || (field == Field::Effort && value != value.to_ascii_lowercase()) {
        return invalid("The id could be read as a command-line option.");
    }
    let min = slot.min();
    if !slot.set(Some(value)) {
        return Err(SettingProblem::Invalid(format!(
            "The value must be a whole number from {min}."
        )));
    }
    Ok(held)
}

/// Writes `before` back (`None`: unsets the setting), as an undo does. No value check: it is
/// the value the setting held before the acceptance.
///
/// # Errors
/// [`SettingProblem::UnknownTarget`], or [`SettingProblem::Invalid`] when the field cannot be
/// unset.
pub fn restore_setting(
    def: &mut HostDefinition,
    target: &PluginDefinitionTarget,
    before: Option<&str>,
) -> Result<(), SettingProblem> {
    let slot = slot(target, def)?;
    if slot.set(before) {
        Ok(())
    } else {
        Err(SettingProblem::Invalid(
            "The value before cannot be written back.".to_owned(),
        ))
    }
}

/// A unified line diff from `before` (`None`: unset, no lines) to `after`: `@@` hunks with
/// three lines of context and `-`, `+` or space before each line, lines joined by `\n` (`\r\n`
/// reads as `\n`). The same values give the same text.
#[must_use]
pub fn unified_diff(before: Option<&str>, after: &str) -> String {
    let ops = line_ops(&diff_lines(before), &diff_lines(Some(after)));
    let near = |k: usize| {
        let window =
            k.saturating_sub(DIFF_CONTEXT_LINES)..(k + DIFF_CONTEXT_LINES + 1).min(ops.len());
        (ops.get(window).unwrap_or_default().iter()).any(|op| op.0 != ' ')
    };
    let count =
        |ops: &[(char, &str)], s: char| ops.iter().filter(|o| o.0 == ' ' || o.0 == s).count();
    let span = |skipped: usize, len: usize| match len {
        0 => format!("{skipped},0"),
        _ => format!("{},{len}", skipped + 1),
    };
    let (mut out, mut from) = (Vec::new(), 0);
    while let Some(start) = (from..ops.len()).find(|&k| near(k)) {
        from = (start..ops.len()).find(|&k| !near(k)).unwrap_or(ops.len());
        let head = ops.get(..start).unwrap_or_default();
        let hunk = ops.get(start..from).unwrap_or_default();
        let old = span(count(head, '-'), count(hunk, '-'));
        let new = span(count(head, '+'), count(hunk, '+'));
        out.push(format!("@@ -{old} +{new} @@"));
        out.extend(hunk.iter().map(|(tag, line)| format!("{tag}{line}")));
    }
    out.join("\n")
}

fn diff_lines(text: Option<&str>) -> Vec<&str> {
    (text.into_iter().flat_map(|t| t.split('\n')))
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect()
}

/// Each line of `a` and `b` tagged kept (space), removed (`-`) or added (`+`), from their
/// longest common subsequence while its table stays under [`MAX_DIFF_CELLS`]; past it, equal
/// lines are matched in order, which is still a correct diff.
fn line_ops<'t>(a: &[&'t str], b: &[&'t str]) -> Vec<(char, &'t str)> {
    let width = b.len() + 1;
    let cells = (a.len() + 1).saturating_mul(width);
    let mut lcs = vec![0_u32; if cells <= MAX_DIFF_CELLS { cells } else { 0 }];
    let cell = |lcs: &[u32], i: usize, j: usize| lcs.get(i * width + j).copied().unwrap_or(0);
    for i in (0..a.len()).rev().filter(|_| cells <= MAX_DIFF_CELLS) {
        for j in (0..b.len()).rev() {
            let value = if a.get(i) == b.get(j) {
                cell(&lcs, i + 1, j + 1) + 1
            } else {
                cell(&lcs, i + 1, j).max(cell(&lcs, i, j + 1))
            };
            if let Some(slot) = lcs.get_mut(i * width + j) {
                *slot = value;
            }
        }
    }
    let (mut ops, mut i, mut j) = (Vec::new(), 0, 0);
    loop {
        let (tag, line, di, dj) = match (a.get(i).copied(), b.get(j).copied()) {
            (Some(x), Some(y)) if x == y => (' ', x, 1, 1),
            (Some(x), Some(_)) if cell(&lcs, i + 1, j) >= cell(&lcs, i, j + 1) => ('-', x, 1, 0),
            (Some(x), None) => ('-', x, 1, 0),
            (Some(_) | None, Some(y)) => ('+', y, 0, 1),
            (None, None) => return ops,
        };
        ops.push((tag, line));
        (i, j) = (i + di, j + dj);
    }
}

// ── Impact ──────────────────────────────────────────────────────────────────────────────────

/// One work run behind a setting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HostImpactSample {
    pub started_at_utc_ms: i64,
    pub succeeded: bool,
    pub output_refused: bool,
    pub stuck: bool,
    pub moved: bool,
}

/// The record before and after a change accepted at `accepted_at_utc_ms`: before, the runs from
/// `since_utc_ms` (the previous change of the same setting; `None`: the start); after, those
/// until `until_utc_ms` (its undo or the next change; `None`: now). Each count on its own.
#[must_use]
pub fn proposal_impact(
    samples: &[HostImpactSample],
    since_utc_ms: Option<i64>,
    accepted_at_utc_ms: i64,
    until_utc_ms: Option<i64>,
    runs_around: bool,
) -> PluginProposalImpact {
    let (mut before, mut after) = (PluginImpactRecord::default(), PluginImpactRecord::default());
    for s in samples {
        let at = s.started_at_utc_ms;
        if since_utc_ms.is_some_and(|t| at < t) || until_utc_ms.is_some_and(|t| at >= t) {
            continue;
        }
        let side = if at < accepted_at_utc_ms {
            &mut before
        } else {
            &mut after
        };
        let add = |n: u32, yes: bool| n.saturating_add(u32::from(yes));
        side.runs = add(side.runs, true);
        side.succeeded = add(side.succeeded, s.succeeded);
        side.outputs_refused = add(side.outputs_refused, s.output_refused);
        side.stuck = add(side.stuck, s.stuck);
        side.fallback_moves = add(side.fallback_moves, s.moved);
    }
    PluginProposalImpact {
        before,
        after,
        min_runs_threshold: MIN_RUNS_FOR_STATS,
        runs_around,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn call(v: Value) -> PluginHostCall {
        serde_json::from_value(v).unwrap()
    }

    fn spec(key: &str, agent: &str, model: Option<&str>, tools: &str) -> PluginRunSpec {
        serde_json::from_value(json!({ "key": key, "agent_id": agent, "model": model,
            "tools": tools, "input": [{ "kind": "text", "text": "Hi." }] }))
        .unwrap()
    }

    #[test]
    fn each_ticket_allows_what_its_call_allows() {
        let request = call(json!({ "method": "runs.request", "params": {
            "title": "T", "runs": [], "limits": { "max_runs": 1 } } }));
        let add = |b: &str| {
            call(json!({ "method": "runs.add", "params": { "batch_id": b, "runs": [] } }))
        };
        let list = call(json!({ "method": "runs.list", "params": {} }));
        let propose = call(json!({ "method": "definitions.proposals", "params": {} }));
        let own = HostTicketCall::BatchEvent(PluginRunBatchId::new("prb_1"));
        let cases = [
            (HostTicketCall::Action, &request, true),
            (HostTicketCall::Action, &add("prb_1"), false),
            (HostTicketCall::Action, &list, true),
            (own.clone(), &request, false),
            (own.clone(), &add("prb_1"), true),
            (own.clone(), &add("prb_2"), false),
            (own, &propose, true),
            (HostTicketCall::Settled, &request, false),
            (HostTicketCall::Settled, &add("prb_1"), false),
            (HostTicketCall::Settled, &list, true),
        ];
        for (ticket, call, allowed) in cases {
            assert_eq!(ticket_allows(&ticket, call), allowed, "{ticket:?} {call:?}");
        }
    }

    #[test]
    fn a_run_naming_a_record_needs_records_read() {
        let c = call(json!({ "method": "runs.request", "params": { "title": "T",
            "limits": { "max_runs": 1 }, "runs": [{ "key": "a", "agent_id": "agt",
            "input": [{ "kind": "session_record", "session_id": "ses_1" }] }] } }));
        let start = [PluginHostGrant::RunsStart];
        assert_eq!(
            missing_grant(&c, &start),
            Some(PluginHostGrant::RecordsRead)
        );
        assert_eq!(missing_grant(&c, &[]), Some(PluginHostGrant::RunsStart));
        let both = [PluginHostGrant::RunsStart, PluginHostGrant::RecordsRead];
        assert_eq!(missing_grant(&c, &both), None);
    }

    #[test]
    fn follow_ups_are_held_to_their_reservation_all_or_nothing() {
        let judge: PluginRunReservation = serde_json::from_value(json!({
            "agent_id": "agt_judge", "model": "small", "tools": "none", "runs": 2 }))
        .unwrap();
        let left = vec![judge];
        let ok = take_follow_ups(&left, &[spec("j1", "agt_judge", Some("small"), "none")]);
        assert_eq!(ok.as_ref().map(|l| l[0].runs), Ok(1));
        // Another agent, another model, other tools or the agent's own model: refused, and the
        // run before it in the same call is not taken either.
        for other in [
            spec("x", "agt_writer", Some("small"), "none"),
            spec("x", "agt_judge", Some("large"), "none"),
            spec("x", "agt_judge", Some("small"), "agent"),
            spec("x", "agt_judge", None, "none"),
        ] {
            let both = [spec("j1", "agt_judge", Some("small"), "none"), other];
            assert_eq!(take_follow_ups(&left, &both), Err("x".to_owned()));
        }
        let three = [
            spec("j1", "agt_judge", Some("small"), "none"),
            spec("j2", "agt_judge", Some("small"), "none"),
            spec("j3", "agt_judge", Some("small"), "none"),
        ];
        assert_eq!(take_follow_ups(&left, &three), Err("j3".to_owned()));
        assert_eq!(take_follow_ups(&left, &three[..2]), Ok(Vec::new()));
    }

    #[test]
    fn a_follow_up_reads_a_record_only_where_reserved_and_changes_no_plugin() {
        let reserve = |reads: bool| -> Vec<PluginRunReservation> {
            vec![
                serde_json::from_value(json!({ "agent_id": "agt_judge", "tools": "none",
                "runs": 1, "reads_records": reads }))
                .unwrap(),
            ]
        };
        let mut reading = spec("r", "agt_judge", None, "none");
        reading.input =
            serde_json::from_value(json!([{ "kind": "session_record", "session_id": "ses_1" }]))
                .unwrap();
        assert_eq!(
            take_follow_ups(&reserve(false), std::slice::from_ref(&reading)),
            Err("r".to_owned())
        );
        assert_eq!(take_follow_ups(&reserve(true), &[reading]), Ok(Vec::new()));
        // A reservation that reads records still takes a run that reads none.
        let plain = spec("p", "agt_judge", None, "none");
        assert_eq!(
            take_follow_ups(&reserve(true), std::slice::from_ref(&plain)),
            Ok(Vec::new())
        );
        let mut changing = plain;
        changing.plugins =
            serde_json::from_value(json!({ "other": { "enabled": false } })).unwrap();
        assert_eq!(
            take_follow_ups(&reserve(true), &[changing]),
            Err("p".to_owned())
        );
    }

    fn planned(key: &str) -> PlannedRun {
        PlannedRun {
            key: key.to_owned(),
            agent_id: AgentId::new("agt"),
            harness_id: HarnessId::new("ClaudeCode"),
            plan_label: None,
            model: Some("m".to_owned()),
            effort: None,
            tools_asked: PluginRunTools::Agent,
            tools_enforced: PluginRunTools::Agent,
            flow_node: None,
            input_hash: text_hash("in"),
            replaced_prompt_hashes: Vec::new(),
            plugin_changes: String::new(),
            write_tools: true,
            reads_records: false,
            estimate: TokenUsage {
                input_tokens: 100,
                output_tokens: 50,
            },
            estimated_cost_usd: Some(0.5),
        }
    }

    #[test]
    fn the_preflight_counts_and_its_hash_covers_every_fact() {
        let (plugin, project) = (PluginId::new("p"), ProjectId::new("prj"));
        let head = PreflightHead {
            plugin_id: &plugin,
            project_id: &project,
            title: "T",
            group: Some("g"),
        };
        let limits: PluginRunLimits =
            serde_json::from_value(json!({ "max_runs": 3, "max_tokens": 1000 })).unwrap();
        let reservation = PlannedReservation {
            reservation: serde_json::from_value(
                json!({ "agent_id": "agt_judge", "tools": "none", "runs": 1, "reads_records": true }),
            )
            .unwrap(),
            harness_id: HarnessId::new("ClaudeCode"),
            plan_label: None,
            write_tools: false,
            estimate_per_run: TokenUsage {
                input_tokens: 10,
                output_tokens: 10,
            },
            cost_per_run: None,
        };
        let runs = [planned("a"), planned("b")];
        let p = compute_preflight(
            head,
            &runs,
            std::slice::from_ref(&reservation),
            &limits,
            None,
        );
        assert_eq!((p.runs, p.follow_up_runs), (2, 1));
        assert_eq!((p.runs_with_write_tools, p.runs_reading_records), (2, 1));
        assert_eq!(p.runs_per_plan.len(), 1);
        assert_eq!(p.estimated_tokens.total(), 320);
        // A reserved run has no price, so the cost is not known.
        assert_eq!(p.estimated_cost_usd, None);
        assert!(p.exceeded_limits.is_empty());
        let again = compute_preflight(
            head,
            &runs,
            std::slice::from_ref(&reservation),
            &limits,
            None,
        );
        assert_eq!(again.preflight_hash, p.preflight_hash);
        let mut changed = runs.clone();
        changed[1].input_hash = text_hash("other");
        let other = compute_preflight(
            head,
            &changed,
            std::slice::from_ref(&reservation),
            &limits,
            None,
        );
        assert_ne!(other.preflight_hash, p.preflight_hash);
        let mut model = runs.clone();
        model[0].model = None;
        let other = compute_preflight(
            head,
            &model,
            std::slice::from_ref(&reservation),
            &limits,
            None,
        );
        assert_ne!(other.preflight_hash, p.preflight_hash);
        // A reservation that reads no record is another confirmation.
        let mut plain = reservation.clone();
        plain.reservation.reads_records = false;
        let other = compute_preflight(head, &runs, &[plain], &limits, None);
        assert_eq!(other.runs_reading_records, 0);
        assert_ne!(other.preflight_hash, p.preflight_hash);
        let tight: PluginRunLimits = serde_json::from_value(
            json!({ "max_runs": 3, "max_tokens": 100, "max_cost_usd": 1.0 }),
        )
        .unwrap();
        let over = compute_preflight(head, &runs, &[reservation], &tight, None);
        assert_eq!(
            over.exceeded_limits,
            [PluginRunLimitKind::Tokens, PluginRunLimitKind::Cost]
        );
        assert_ne!(over.preflight_hash, p.preflight_hash);
    }

    #[test]
    fn a_batch_stops_at_its_first_limit() {
        let limits: PluginRunLimits = serde_json::from_value(
            json!({ "max_runs": 2, "max_tokens": 100, "max_cost_usd": 1.0 }),
        )
        .unwrap();
        let usage = |n| TokenUsage {
            input_tokens: n,
            output_tokens: 0,
        };
        assert_eq!(limit_reached(&limits, 1, usage(10), Some(0.1)), None);
        assert_eq!(
            limit_reached(&limits, 2, usage(10), Some(0.1)),
            Some(PluginRunLimitKind::Runs)
        );
        assert_eq!(
            limit_reached(&limits, 1, usage(100), Some(2.0)),
            Some(PluginRunLimitKind::Tokens)
        );
        assert_eq!(
            limit_reached(&limits, 1, usage(10), Some(1.0)),
            Some(PluginRunLimitKind::Cost)
        );
    }

    fn agent() -> AgentProfile {
        serde_json::from_value(json!({ "id": "agt", "project_id": null, "name": "A", "role": "R",
            "avatar_cas_hash": null, "output_contract": { "kind": "any" },
            "runtime": { "runtime_kind": "cli_harness", "provider": "ClaudeCode", "model": "m",
                "system_prompt": "Be careful.", "main_prompt": "Fix it.",
                "tools": { "read": true, "edit": true, "shell": true, "web": false, "library_item_ids": [] } },
            "budgets": { "timeout_secs": 60 }, "ui_meta": null,
            "created_at_utc_ms": 1, "updated_at_utc_ms": 1 }))
        .unwrap()
    }

    #[test]
    fn a_setting_is_read_written_and_held_exactly() {
        let mut def = HostDefinition::Agent(Box::new(agent()));
        let main = PluginDefinitionTarget::AgentMainPrompt {
            agent_id: AgentId::new("agt"),
        };
        assert_eq!(read_setting(&def, &main), Ok(Some("Fix it.".to_owned())));
        let other = PluginDefinitionTarget::AgentMainPrompt {
            agent_id: AgentId::new("nope"),
        };
        assert_eq!(
            read_setting(&def, &other),
            Err(SettingProblem::UnknownTarget)
        );
        assert_eq!(
            write_setting(&mut def, &main, "Fix it well."),
            Ok(Some("Fix it.".to_owned()))
        );
        let now = read_setting(&def, &main).unwrap();
        assert!(setting_holds(now.as_deref(), Some("Fix it well.")));
        assert!(!setting_holds(now.as_deref(), Some("Fix it.")));
        assert!(matches!(
            write_setting(&mut def, &main, "Fix it well."),
            Err(SettingProblem::Invalid(_))
        ));
        assert!(matches!(
            check_setting_value(&def, &main, "key sk-test0123456789abcdefXYZ"),
            Err(SettingProblem::Secret(_))
        ));
        let turns = PluginDefinitionTarget::Limit {
            limit: PluginDefinitionLimit::AgentMaxTurns {
                agent_id: AgentId::new("agt"),
            },
        };
        assert_eq!(read_setting(&def, &turns), Ok(None));
        for bad in ["0", "07", "x", "-1"] {
            assert!(
                matches!(
                    check_setting_value(&def, &turns, bad),
                    Err(SettingProblem::Invalid(_))
                ),
                "{bad}"
            );
        }
        write_setting(&mut def, &turns, "12").unwrap();
        restore_setting(&mut def, &turns, None).unwrap();
        assert_eq!(read_setting(&def, &turns), Ok(None));
        let model = PluginDefinitionTarget::AgentModel {
            agent_id: AgentId::new("agt"),
        };
        assert!(matches!(
            check_setting_value(&def, &model, "--danger"),
            Err(SettingProblem::Invalid(_))
        ));
        assert_eq!(settings_of(&def, true).len(), 2);
        assert_eq!(settings_of(&def, false).len(), 7);
    }

    #[test]
    fn the_diff_is_unified_and_stable() {
        assert_eq!(unified_diff(None, "Be warm."), "@@ -0,0 +1,1 @@\n+Be warm.");
        assert_eq!(
            unified_diff(Some("a\nb"), "a\nc"),
            "@@ -1,2 +1,2 @@\n a\n-b\n+c"
        );
    }

    #[test]
    fn tools_none_keeps_reading_where_the_cli_cannot_hide_it() {
        let mut a = agent();
        apply_run_tools(&mut a, PluginRunTools::None, false);
        assert!(!keeps_write_tools(&a));
        let AgentRuntimeConfig::CliHarness { tools, .. } = &a.runtime else {
            panic!("cli");
        };
        assert!(tools.read && !tools.edit && !tools.shell);
        let mut kept = agent();
        apply_run_tools(&mut kept, PluginRunTools::Agent, false);
        assert!(keeps_write_tools(&kept));
    }

    #[test]
    fn keys_are_short_plain_names() {
        assert!(is_host_key("case_2/variant-b:1.0"));
        assert!(!is_host_key(""));
        assert!(!is_host_key("a b"));
        assert!(!is_host_key(&"k".repeat(65)));
    }
}
