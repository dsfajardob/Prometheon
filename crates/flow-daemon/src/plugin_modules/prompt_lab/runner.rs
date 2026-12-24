//! The Prompt Lab runner: the confirmed plan, one step at a time, each run a trial run (a scratch
//! repository under the workspace) of the arm's candidate agent, held in memory only. Lab runs take
//! a place from the run pool like any run and are marked as lab in their trial record; a run its
//! CLI's limit hold or quota cut pauses the experiment until the hold clears, then runs again; every
//! CLI start, a start again included, counts against the confirmed run count. Only an explicit
//! call starts it (D-088); a cancel ends the running step within 5 seconds and starts no further
//! step. It holds its plugin for its whole life (no uninstall meanwhile), and once the plugin is
//! off for the project it starts no further step. Plans, candidates, judge prompts, verdicts and
//! costs all come from the pure rules of `flow_engine::prompt_lab`.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::PathBuf,
    time::Duration,
};

use flow_contracts::{
    AgentOverride, AgentProfile, AgentRuntimeConfig, Blake3Hash, FlowValue, HarnessId,
    JudgeVerdict, LabArm, LabCaseId, LabCaseInput, LabCell, LabCellStatus, LabExperiment,
    LabLimitKind, LabLimits, LabPlannedRun, LabPreflight, LabRunEvent, LabRunRef, LabRunsPerPlan,
    LabStopReason, PluginId, PortId, QuotaStatus, RunId, RunStatus, TokenUsage, TrialRunView,
    ports, session_runtime::LimitHoldReason,
};
use flow_engine::{
    HarnessCatalogView, LabPlanStep, LabPreflightInput, LabRefusal, TRIAL_AGENT_NODE_ID,
    agent_binding::ensure_prompt_input_placeholder, baseline_agent, build_lab_execution_plan,
    check_rubric_reading, estimate_cost_usd, estimate_token_count, prepare_blind_judge_prompt,
    render_agent_main_prompt, resolve_variant_agent, rubric_criteria, unblind_judge_verdict,
};
use tokio::{sync::broadcast, task::JoinHandle, time::Instant};
use tokio_util::sync::CancellationToken;

use super::store::LabStore;
use crate::{
    plugin_context::PluginHold,
    plugin_host_routes::{PluginScope, effective_for},
    routes::AppState,
    run_manager::RunLaunch,
};

const TICK: Duration = Duration::from_millis(100);

/// Everything one experiment run reads, gathered by its caller after the user confirmed the
/// preflight; the same inputs give the same plan and hash.
pub struct LabJob {
    pub workspace_root: PathBuf,
    pub plugin_id: PluginId,
    pub experiment: LabExperiment,
    pub baseline_revision: u32,
    pub target_agent: AgentProfile,
    pub node_override: Option<AgentOverride>,
    pub judge_agent: Option<AgentProfile>,
    pub catalogs: BTreeMap<HarnessId, HarnessCatalogView>,
    pub plan_labels: BTreeMap<HarnessId, String>,
    pub past_runs: Vec<TokenUsage>,
    pub recorded_input_tokens: BTreeMap<String, u64>,
    /// The input of each recorded-invocation case, already read.
    pub recorded_inputs: BTreeMap<LabCaseId, String>,
    pub confirmed_hash: Blake3Hash,
}

impl LabJob {
    pub(super) fn input(&self) -> LabPreflightInput<'_> {
        LabPreflightInput {
            experiment: &self.experiment,
            baseline_revision: self.baseline_revision,
            target_agent: &self.target_agent,
            node_override: self.node_override.as_ref(),
            judge_agent: self.judge_agent.as_ref(),
            catalogs: &self.catalogs,
            plan_labels: &self.plan_labels,
            past_runs: &self.past_runs,
            recorded_input_tokens: &self.recorded_input_tokens,
        }
    }

    fn case_input(&self, id: &LabCaseId) -> String {
        let case = self.experiment.cases.iter().find(|c| &c.case_id == id);
        match case.map(|c| &c.input) {
            Some(LabCaseInput::Written { text }) => text.clone(),
            Some(LabCaseInput::RecordedInvocation { .. }) | None => {
                self.recorded_inputs.get(id).cloned().unwrap_or_default()
            }
        }
    }
}

/// A started experiment: cancel it, or wait for its last step.
pub struct LabRunHandle {
    pub cancel: CancellationToken,
    pub done: JoinHandle<()>,
}

struct Lab {
    state: AppState,
    job: LabJob,
    store: Option<LabStore>,
    arms: HashMap<LabArm, AgentProfile>,
    judge: Option<AgentProfile>,
    events: broadcast::Sender<LabRunEvent>,
    cancel: CancellationToken,
    /// Its plugin, held until the last step and write are done.
    _hold: PluginHold,
}

/// The judge with every tool but reading off, so its CLI gets its read-only or sandbox flag.
pub(super) fn read_only(mut agent: AgentProfile) -> AgentProfile {
    if let AgentRuntimeConfig::CliHarness { tools, .. } = &mut agent.runtime {
        (tools.read, tools.edit, tools.shell, tools.web) = (true, false, false, false);
        tools.library_item_ids.clear();
    }
    agent
}

pub(super) fn text_of(view: &TrialRunView) -> String {
    let node = view
        .run
        .nodes
        .iter()
        .find(|n| n.node_id.as_str() == TRIAL_AGENT_NODE_ID);
    match node.and_then(|n| n.outputs.get(&PortId::from(ports::HARNESS_OUT_TEXT))) {
        Some(FlowValue::Text(text)) => text.clone(),
        Some(_) | None => String::new(),
    }
}

/// Plans the confirmed experiment and starts running it, holding its plugin until it ends, or
/// refuses with nothing started.
///
/// # Errors
/// A refusal of the plan, a variant or the target.
pub fn start(
    state: AppState,
    job: LabJob,
    (events, hold): (broadcast::Sender<LabRunEvent>, PluginHold),
) -> Result<LabRunHandle, LabRefusal> {
    let steps = build_lab_execution_plan(&job.input(), &job.confirmed_hash)?;
    let (exp, saved, ov) = (
        &job.experiment,
        &job.target_agent,
        job.node_override.as_ref(),
    );
    let mut arms = HashMap::from([(LabArm::Baseline, baseline_agent(saved, &exp.target, ov)?)]);
    for v in &exp.variants {
        let arm = LabArm::Variant {
            variant_id: v.variant_id.clone(),
        };
        arms.insert(arm, resolve_variant_agent(saved, &exp.target, v, ov)?);
    }
    Ok(spawn(
        state,
        job,
        arms,
        (events, hold),
        (steps, HashMap::new()),
    ))
}

type Outputs = HashMap<(LabCaseId, LabArm), String>;

fn spawn(
    state: AppState,
    job: LabJob,
    arms: HashMap<LabArm, AgentProfile>,
    (events, hold): (broadcast::Sender<LabRunEvent>, PluginHold),
    (steps, outputs): (Vec<LabPlanStep>, Outputs),
) -> LabRunHandle {
    let cancel = CancellationToken::new();
    let lab = Lab {
        store: LabStore::of(&job.workspace_root, &job.plugin_id),
        judge: job.judge_agent.clone().map(read_only),
        state,
        job,
        arms,
        events,
        cancel: cancel.clone(),
        _hold: hold,
    };
    let done = tokio::spawn(lab.execute(steps, outputs));
    LabRunHandle { cancel, done }
}

/// The output of a stored succeeded cell, read back from its trial run.
pub struct StoredOutput {
    pub cell: LabRunRef,
    pub run_id: RunId,
    pub text: String,
}

/// The outputs of the experiment's succeeded cells, read-only from their trial runs.
pub async fn stored_outputs(state: &AppState, cells: Vec<LabCell>) -> Vec<StoredOutput> {
    let mut out = Vec::new();
    for c in cells {
        let (LabCellStatus::Succeeded, Some(run_id)) = (&c.status, c.run_id) else {
            continue;
        };
        let view = state.run_manager.get_trial_run_view(&run_id).await;
        if let Ok(Some(view)) = view {
            let text = text_of(&view);
            out.push(StoredOutput {
                cell: c.cell,
                run_id,
                text,
            });
        }
    }
    out
}

/// Each variant against the baseline, case by case, where both have a stored output.
fn judge_pairs<'a>(
    exp: &LabExperiment,
    outputs: &'a [StoredOutput],
) -> Vec<(LabCaseId, [&'a StoredOutput; 2])> {
    let find = |case: &LabCaseId, arm: &LabArm| {
        (outputs.iter()).find(|o| &o.cell.case_id == case && &o.cell.arm == arm)
    };
    let mut pairs = Vec::new();
    for case in &exp.cases {
        let Some(base) = find(&case.case_id, &LabArm::Baseline) else {
            continue;
        };
        for v in &exp.variants {
            let arm = LabArm::Variant {
                variant_id: v.variant_id.clone(),
            };
            if let Some(draft) = find(&case.case_id, &arm) {
                pairs.push((case.case_id.clone(), [base, draft]));
            }
        }
    }
    pairs
}

/// What a judge-only request would run and cost: no cell run, one judge run per compared pair,
/// each estimated from its own blind prompt. The hash covers everything the preflight shows and
/// sends: the experiment, the judge agent, the compared cells, each blind prompt (task and
/// outputs), the limits and the figures.
///
/// # Errors
/// No judge agent, or one that is not a CLI agent.
pub fn judge_preflight(job: &LabJob, outputs: &[StoredOutput]) -> Result<LabPreflight, LabRefusal> {
    let judge = job.judge_agent.as_ref().ok_or(LabRefusal::NotPromptAgent)?;
    let (harness, model) = cli(judge).ok_or(LabRefusal::NotPromptAgent)?;
    let exp = &job.experiment;
    let pairs = judge_pairs(exp, outputs);
    let (mut tokens, mut cost) = (TokenUsage::default(), Some(0.0));
    let mut prompts = Vec::with_capacity(pairs.len());
    let criteria = rubric_criteria(exp);
    for (case, [a, b]) in &pairs {
        let task = job.case_input(case);
        // Estimated from the prompt `judge` sends.
        let prompt = prepare_blind_judge_prompt(
            &exp.experiment_id,
            case,
            &task,
            &criteria,
            (&a.cell.arm, &a.text),
            (&b.cell.arm, &b.text),
        );
        let n = u64::try_from(estimate_token_count(&prompt.prompt)).unwrap_or(u64::MAX);
        prompts.push(blake3::hash(prompt.prompt.as_bytes()).to_hex().to_string());
        let usage = TokenUsage {
            input_tokens: n,
            output_tokens: n,
        };
        tokens = tokens.saturating_add(&usage);
        let one = estimate_cost_usd(&job.catalogs, harness, model, usage);
        cost = cost.zip(one).map(|(x, y)| x + y);
    }
    let judge_runs = u32::try_from(pairs.len()).unwrap_or(u32::MAX);
    let limits = &exp.limits;
    let mut exceeded = Vec::new();
    if judge_runs > limits.max_runs.get() {
        exceeded.push(LabLimitKind::Runs);
    }
    if limits
        .max_estimated_tokens
        .is_some_and(|max| tokens.total() > max)
    {
        exceeded.push(LabLimitKind::EstimatedTokens);
    }
    if let Some(max) = limits.max_estimated_cost_usd
        && cost.is_none_or(|c| c > max)
    {
        exceeded.push(LabLimitKind::EstimatedCost);
    }
    let compared: Vec<_> = (pairs.iter())
        .map(|(case, [a, b])| (case, [(&a.cell.arm, &a.run_id), (&b.cell.arm, &b.run_id)]))
        .collect();
    let runs_per_plan = vec![LabRunsPerPlan {
        harness_id: harness.clone(),
        plan_label: job.plan_labels.get(harness).cloned(),
        runs: judge_runs,
    }];
    let canonical = serde_json::json!([
        "judge",
        exp.experiment_id,
        judge,
        compared,
        prompts,
        limits,
        judge_runs,
        tokens,
        cost,
        runs_per_plan,
    ]);
    let hash = blake3::hash(canonical.to_string().as_bytes()).to_hex();
    Ok(LabPreflight {
        experiment_id: exp.experiment_id.clone(),
        baseline_revision: job.baseline_revision,
        runs: Vec::new(),
        judge_runs,
        runs_per_plan,
        estimated_tokens: tokens,
        estimated_cost_usd: cost,
        estimated_from_past_runs: None,
        exceeded_limits: exceeded,
        preflight_hash: Blake3Hash::new(hash.to_string()),
    })
}

/// Runs only the judge steps of a confirmed judge preflight over the stored outputs; no cell
/// runs again. Refused with nothing started when the preflight changed or passes a limit.
///
/// # Errors
/// [`LabRefusal::StalePreflight`], [`LabRefusal::OverLimits`] or a preflight refusal.
pub fn judge(
    state: AppState,
    job: LabJob,
    outputs: &[StoredOutput],
    events: (broadcast::Sender<LabRunEvent>, PluginHold),
) -> Result<LabRunHandle, LabRefusal> {
    let preflight = judge_preflight(&job, outputs)?;
    if preflight.preflight_hash != job.confirmed_hash {
        return Err(LabRefusal::StalePreflight);
    }
    if !preflight.exceeded_limits.is_empty() {
        return Err(LabRefusal::OverLimits {
            limits: preflight.exceeded_limits,
        });
    }
    let steps = (judge_pairs(&job.experiment, outputs).into_iter())
        .map(|(case_id, [a, b])| LabPlanStep::Judge {
            case_id,
            compared: [a.cell.arm.clone(), b.cell.arm.clone()],
        })
        .collect();
    let known = outputs.iter().map(|o| {
        let key = (o.cell.case_id.clone(), o.cell.arm.clone());
        (key, o.text.clone())
    });
    Ok(spawn(
        state,
        job,
        HashMap::new(),
        events,
        (steps, known.collect()),
    ))
}

/// How one lab trial went.
enum Ran {
    NotStarted,
    Cancelled,
    TimedOut,
    Ended(RunId, Option<Box<TrialRunView>>),
}

enum Waited {
    Ended(Option<Box<TrialRunView>>),
    Cancelled,
    /// The run was cut at the run timeout; its view, read after the cut, carries what it spent.
    TimedOut(Option<Box<TrialRunView>>),
}

/// Whether the CLI's quota cut the run (a held CLI starts nothing and reports this too).
pub(super) fn quota_cut(view: Option<&TrialRunView>) -> bool {
    let nodes = view.map_or(&[][..], |v| v.run.nodes.as_slice());
    (nodes.iter()).any(|n| matches!(n.quota_status, QuotaStatus::Exhausted { .. }))
}

pub(super) fn succeeded(view: Option<&TrialRunView>) -> bool {
    view.is_some_and(|v| v.run.summary.status == RunStatus::Succeeded) && !quota_cut(view)
}

/// The arm's main prompt holding the case input: a trial runs its brief in place of the main
/// prompt.
fn trial_brief(agent: &AgentProfile, input: &str) -> String {
    let main = match &agent.runtime {
        AgentRuntimeConfig::CliHarness { main_prompt, .. } => main_prompt.as_str(),
        AgentRuntimeConfig::CustomProgram { .. } => "",
    };
    let template = ensure_prompt_input_placeholder(main, &[], None, true);
    let vars = ["brief", "requirement", "prompt"].map(|k| (k, input.to_owned()));
    render_agent_main_prompt(&template, &HashMap::from(vars))
}

/// What the steps so far left behind.
struct Progress {
    outputs: Outputs,
    spent: TokenUsage,
    cost: Option<f64>,
    /// Every CLI start so far, a start again after a limit hold included.
    launched: u32,
    /// The cells this run already kept once (and so cleared their old marks and verdicts).
    kept: HashSet<(LabCaseId, LabArm)>,
    stopped: Option<LabStopReason>,
    failed: bool,
}

impl Progress {
    fn account(&mut self, usage: TokenUsage, cost: Option<f64>) {
        self.spent = self.spent.saturating_add(&usage);
        self.cost = self.cost.zip(cost).map(|(a, b)| a + b);
    }

    /// Past a token or known cost limit, or with every confirmed run started, nothing further
    /// starts.
    fn check(&mut self, limits: &LabLimits) {
        let tokens = (limits.max_estimated_tokens).is_some_and(|max| self.spent.total() > max);
        let cost = (limits.max_estimated_cost_usd.zip(self.cost)).is_some_and(|(max, c)| c > max);
        let runs = self.launched >= limits.max_runs.get();
        let limit = match (tokens, cost, runs) {
            (true, _, _) => LabLimitKind::EstimatedTokens,
            (false, true, _) => LabLimitKind::EstimatedCost,
            (false, false, true) => LabLimitKind::Runs,
            (false, false, false) => return,
        };
        self.stopped.get_or_insert(LabStopReason::Limit { limit });
    }
}

/// The CLI and model (`None` for the CLI's default) an agent runs on.
fn cli(agent: &AgentProfile) -> Option<(&HarnessId, Option<&str>)> {
    match &agent.runtime {
        AgentRuntimeConfig::CliHarness {
            provider, model, ..
        } => Some((
            provider,
            Some(model.as_str()).filter(|m| !m.trim().is_empty()),
        )),
        AgentRuntimeConfig::CustomProgram { .. } => None,
    }
}

impl Lab {
    /// Keeps `cell`; its first write in this run also removes the marks and verdicts given for
    /// the output it replaces.
    async fn record(&self, cell: LabCell, p: &mut Progress) {
        let first = p
            .kept
            .insert((cell.cell.case_id.clone(), cell.cell.arm.clone()));
        if let Some(store) = &self.store {
            let kept = if first {
                store.save_rerun_cell(&cell).await
            } else {
                store.save_cell(&cell).await
            };
            if let Err(err) = kept {
                tracing::warn!(error = %err, "a lab cell was not kept");
            }
        }
        drop(self.events.send(LabRunEvent::CellChanged { cell }));
    }

    /// Whether the lab's plugin is still on for its project.
    async fn plugin_on(&self) -> bool {
        let scope = PluginScope::Project(&self.job.workspace_root);
        let id = self.job.plugin_id.as_str();
        effective_for(&self.state.data_dir, scope, id)
            .await
            .is_some()
    }

    /// Whether a next step may start: the plugin is still on (else a user stop) and no limit is
    /// reached (else a limit stop).
    async fn may_go_on(&self, p: &mut Progress) -> bool {
        if p.stopped.is_none() && !self.plugin_on().await {
            p.stopped = Some(LabStopReason::UserStopped);
        }
        p.check(&self.job.experiment.limits);
        p.stopped.is_none()
    }

    /// Starts one lab trial of `agent` on `brief`; `None` when it could not start.
    async fn launch(&self, agent: &AgentProfile, brief: String, lab: LabRunRef) -> Option<RunId> {
        let launch = RunLaunch::Trial {
            agent_id: agent.id.clone(),
            workspace_root: self.job.workspace_root.clone(),
            brief,
            agent: Some(Box::new(agent.clone())),
            lab: Some(lab),
            review: None,
        };
        match self.state.run_manager.start_run(launch).await {
            Ok(started) => Some(started.run_id),
            Err(err) => {
                tracing::warn!(error = ?err, "a lab run did not start");
                None
            }
        }
    }

    /// Waits for `run` to end, at most the experiment's run timeout. A cancel or a timeout ends
    /// it through the usual run cancel, which waits at most 2 s.
    async fn wait(&self, run: &RunId) -> Waited {
        let manager = &self.state.run_manager;
        let timeout = self.job.experiment.limits.run_timeout_secs;
        let deadline = timeout.map(|t| Instant::now() + Duration::from_secs(u64::from(t.get())));
        loop {
            tokio::select! {
                () = self.cancel.cancelled() => {
                    drop(manager.cancel_run(run).await);
                    return Waited::Cancelled;
                }
                () = tokio::time::sleep(TICK) => {}
            }
            if !manager.runs_outside_sessions().await.contains(run) {
                return Waited::Ended(
                    manager
                        .get_trial_run_view(run)
                        .await
                        .ok()
                        .flatten()
                        .map(Box::new),
                );
            }
            if deadline.is_some_and(|d| Instant::now() >= d) {
                drop(manager.cancel_run(run).await);
                let view = manager.get_trial_run_view(run).await.ok().flatten();
                return Waited::TimedOut(view.map(Box::new));
            }
        }
    }

    /// Why any workspace holds `harness`, when one does.
    async fn held(&self, harness: Option<&HarnessId>) -> Option<LimitHoldReason> {
        let holds = self.state.limit_holds.list().await;
        let hold = holds.iter().find(|h| Some(&h.harness_id) == harness);
        hold.map(|h| h.why)
    }

    /// The estimated cost of `usage` on `agent`'s CLI and model.
    fn cost(&self, agent: &AgentProfile, usage: TokenUsage) -> Option<f64> {
        cli(agent).and_then(|(h, m)| estimate_cost_usd(&self.job.catalogs, h, m, usage))
    }

    /// Runs one lab trial to its end, sending `cell` as Running on each start; every run's usage
    /// counts. A run that fails while its CLI is held pauses the experiment (`Paused`, with the
    /// hold's reason) until the hold clears, then runs again. A cancel, here or of the run
    /// itself (Emergency Stop, a direct run cancel), is a user stop.
    async fn attempt(
        &self,
        agent: &AgentProfile,
        (brief, lab): (&str, &LabRunRef),
        mut cell: Option<&mut LabCell>,
        p: &mut Progress,
    ) -> Ran {
        let harness = cli(agent).map(|(h, _)| h);
        loop {
            if self.cancel.is_cancelled() {
                return Ran::Cancelled;
            }
            let Some(run) = self.launch(agent, brief.to_owned(), lab.clone()).await else {
                return Ran::NotStarted;
            };
            p.launched = p.launched.saturating_add(1);
            if let Some(cell) = cell.as_deref_mut() {
                (cell.status, cell.run_id) = (LabCellStatus::Running, Some(run.clone()));
                self.record(cell.clone(), p).await;
            }
            let view = match self.wait(&run).await {
                Waited::Ended(view) => view,
                Waited::Cancelled => return Ran::Cancelled,
                Waited::TimedOut(view) => {
                    if let Some(v) = &view {
                        let usage = v.run.summary.total_tokens;
                        p.account(usage, self.cost(agent, usage));
                    }
                    return Ran::TimedOut;
                }
            };
            if let Some(v) = &view {
                let usage = v.run.summary.total_tokens;
                p.account(usage, self.cost(agent, usage));
            }
            let status = view.as_ref().map(|v| v.run.summary.status);
            if status == Some(RunStatus::Cancelled) && !quota_cut(view.as_deref()) {
                return Ran::Cancelled;
            }
            let held = if succeeded(view.as_deref()) {
                None
            } else {
                self.held(harness).await
            };
            let Some(reason) = held else {
                return Ran::Ended(run, view);
            };
            let experiment_id = self.job.experiment.experiment_id.clone();
            drop(self.events.send(LabRunEvent::Paused {
                experiment_id,
                reason,
            }));
            let mut cleared = self.state.limit_holds.cleared();
            while self.held(harness).await.is_some() {
                tokio::select! {
                    () = self.cancel.cancelled() => return Ran::Cancelled,
                    _ = cleared.changed() => {}
                    () = tokio::time::sleep(Duration::from_secs(1)) => {}
                }
                if !self.plugin_on().await {
                    p.stopped.get_or_insert(LabStopReason::UserStopped);
                    return Ran::Ended(run, view);
                }
            }
            // No rerun once the plugin is off, past a token or cost limit the runs so far passed,
            // or with every confirmed run started: the cell keeps its last run, and the cells
            // after it are skipped.
            if !self.may_go_on(p).await {
                return Ran::Ended(run, view);
            }
        }
    }

    async fn cell(&self, planned: LabPlannedRun, p: &mut Progress) {
        let mut cell = LabCell {
            cell: planned.cell.clone(),
            status: LabCellStatus::Queued,
            run_id: None,
            output: None,
            output_check: None,
            duration_ms: None,
            usage: None,
            estimated_cost_usd: None,
        };
        let agent = self.arms.get(&planned.cell.arm);
        let (Some(agent), None) = (agent, &p.stopped) else {
            let reason = p.stopped.clone().unwrap_or(LabStopReason::UserStopped);
            cell.status = LabCellStatus::Skipped { reason };
            return self.record(cell, p).await;
        };
        let brief = trial_brief(agent, &self.job.case_input(&planned.cell.case_id));
        let view = match self
            .attempt(agent, (&brief, &planned.cell), Some(&mut cell), p)
            .await
        {
            Ran::Ended(_, view) => view,
            Ran::NotStarted | Ran::TimedOut => None,
            Ran::Cancelled => {
                p.stopped = Some(LabStopReason::UserStopped);
                cell.status = LabCellStatus::Skipped {
                    reason: LabStopReason::UserStopped,
                };
                return self.record(cell, p).await;
            }
        };
        let ok = succeeded(view.as_deref());
        p.failed |= !ok;
        cell.status = if ok {
            LabCellStatus::Succeeded
        } else {
            LabCellStatus::Failed
        };
        if let Some(view) = view {
            let summary = &view.run.summary;
            let usage = summary.total_tokens;
            let cost = self.cost(agent, usage);
            cell.duration_ms =
                (summary.finished_at_ms).map(|f| f.saturating_sub(summary.started_at_ms));
            (cell.usage, cell.estimated_cost_usd) = (Some(usage), cost);
            cell.output_check.clone_from(&view.output_check);
            if ok {
                let key = (planned.cell.case_id, planned.cell.arm);
                p.outputs.insert(key, text_of(&view));
            }
        }
        self.record(cell, p).await;
    }

    async fn judge(&self, case_id: LabCaseId, compared: [LabArm; 2], p: &mut Progress) {
        let output = |arm: &LabArm| p.outputs.get(&(case_id.clone(), arm.clone())).cloned();
        let (Some(judge), Some(a), Some(b), None) = (
            &self.judge,
            output(&compared[0]),
            output(&compared[1]),
            &p.stopped,
        ) else {
            return;
        };
        let exp = &self.job.experiment;
        let task = self.job.case_input(&case_id);
        // The rubric's criteria, or general quality without a rubric.
        let blind = prepare_blind_judge_prompt(
            &exp.experiment_id,
            &case_id,
            &task,
            &rubric_criteria(exp),
            (&compared[0], &a),
            (&compared[1], &b),
        );
        let lab = LabRunRef {
            experiment_id: exp.experiment_id.clone(),
            case_id: case_id.clone(),
            arm: compared[1].clone(),
        };
        let (run, view) = match self.attempt(judge, (&blind.prompt, &lab), None, p).await {
            Ran::Ended(run, Some(view)) if succeeded(Some(&view)) => (run, view),
            Ran::Ended(..) | Ran::NotStarted | Ran::TimedOut => {
                p.failed = true;
                return;
            }
            Ran::Cancelled => {
                p.stopped = Some(LabStopReason::UserStopped);
                return;
            }
        };
        let mut reading = unblind_judge_verdict(&blind.order, &text_of(&view));
        if let Some(rubric) = &exp.rubric {
            reading = check_rubric_reading(rubric, reading);
        }
        let verdict = JudgeVerdict {
            experiment_id: exp.experiment_id.clone(),
            case_id,
            outcome: reading.outcome,
            compared,
            judge_agent_id: judge.id.clone(),
            judge_run_id: run,
            scores: reading.scores,
            summary: reading.summary,
        };
        if let Some(store) = &self.store
            && let Err(err) = store.save_verdict(&verdict).await
        {
            tracing::warn!(error = %err, "a lab verdict was not kept");
        }
        drop(self.events.send(LabRunEvent::VerdictRecorded { verdict }));
    }

    async fn execute(self, steps: Vec<LabPlanStep>, outputs: Outputs) {
        let exp = &self.job.experiment;
        if let Some(store) = &self.store
            && let Err(err) = store.save_experiment(exp).await
        {
            tracing::warn!(error = %err, "a lab experiment was not kept");
        }
        let mut p = Progress {
            outputs,
            spent: TokenUsage::default(),
            cost: Some(0.0),
            launched: 0,
            kept: HashSet::new(),
            stopped: None,
            failed: false,
        };
        for step in steps {
            self.may_go_on(&mut p).await;
            match step {
                LabPlanStep::Cell(planned) => Box::pin(self.cell(planned, &mut p)).await,
                LabPlanStep::Judge { case_id, compared } => {
                    Box::pin(self.judge(case_id, compared, &mut p)).await;
                }
            }
        }
        let status = match (&p.stopped, p.failed) {
            (Some(_), _) => RunStatus::Cancelled,
            (None, true) => RunStatus::Failed,
            (None, false) => RunStatus::Succeeded,
        };
        drop(self.events.send(LabRunEvent::Finished {
            experiment_id: exp.experiment_id.clone(),
            status,
            stopped: p.stopped,
        }));
    }
}
