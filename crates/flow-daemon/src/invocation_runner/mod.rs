//! The one place a work or consult invocation runs: capped tools and budgets, a tool ticket per
//! attempt, a final output check with one same-session repair, and the trace kept in the
//! workspace store and CAS (HC8). Failures end as an error class, never as an `Err`. A live
//! loop and stall guard stops an attempt that is stuck: it is tried once more with a hint, then
//! moved to a fallback (never for a judge) or ended as stuck.

mod attempts;
mod fallback;
mod telemetry;

use std::{path::PathBuf, sync::Arc};

use flow_contracts::{
    harness::AdapterErrorClass as Class, projects_agents::SubmitOutputPayload, session_runtime::*,
    *,
};
use flow_engine::{
    fallback::limit_why_for,
    invocation_rules::{aggregate_usage_by_model, classify_invocation_outcome},
    mask_secrets,
};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::{
    AgentToolService, HarnessDetectionCache, WorkspaceStore,
    asset_collector::{self, AssetScope},
    coordinator_tools::CoordinatorChatRef,
    env_policy::StartupEnvironment,
    event_store::WorkspaceEventStore,
    inside_db::InvocationInsideColumns,
    inside_fold::InsidePersistContext,
    limit_holds::LimitHoldScheduler,
};

pub(crate) use attempts::invocation_asked;
pub(crate) use telemetry::guard_signal;

use attempts::{output_contract, sent_sub_agents};
use fallback::{HoldOutcome, Moves, cut_back, retry_with_hint};
use telemetry::{
    Trace, emit, mask_serde, node_state, persist, record_prompt_parts, reported_usage,
};

/// What the caller knows about the node besides the plan.
#[derive(Clone, Debug)]
pub struct InvocationRequest {
    pub plan: InvocationPlan,
    /// The node's owned paths, handed to the Code check as evidence.
    pub owned_paths: Option<Vec<String>>,
    /// The linked folder's check command.
    pub check_command: Option<String>,
    /// Whether the runner publishes the node's state and sealed log itself (sessions and
    /// consults). A flow run's coordinator owns its nodes' events, so its bridge passes `false`.
    pub publish_node_events: bool,
    pub cancel: CancellationToken,
    /// A session chat reply: its CLI is given the coordinator's tool server when it declares
    /// commands. `None` for every other run.
    pub coordinator: Option<CoordinatorReply>,
}

/// A coordinator run's session, the served commands its agent declares and, for a chat reply,
/// the message it answers (`None`: its commands' notes go to no chat).
#[derive(Clone, Debug)]
pub struct CoordinatorReply {
    pub session_id: SessionId,
    pub commands: Vec<CoordinatorCommandKind>,
    pub chat: Option<CoordinatorChatRef>,
}

/// Runs invocations. Harness classes come from a swappable [`HarnessRegistry`] and processes
/// from a swappable [`HarnessAdapter`], so tests run scripted fakes through the same path.
#[derive(Clone)]
pub struct InvocationRunner {
    pub harnesses: Arc<dyn HarnessRegistry>,
    pub adapter: Arc<dyn HarnessAdapter>,
    pub tools: AgentToolService,
    pub endpoint: ToolEndpoint,
    pub helper: PathBuf,
    /// The app's data folder, read for the stall thresholds; `None` uses the defaults.
    pub data_dir: Option<PathBuf>,
    /// Records limit hits and lets held work wait for its CLI; `None`: held work fails at once.
    pub holds: Option<LimitHoldScheduler>,
    /// The daemon's detected CLIs: every CLI runs from the path detection found for it (one not
    /// found does not run), and a fallback that is not installed or is signed out is never
    /// chosen. `None`: no CLI runs at all.
    pub detection: Option<HarnessDetectionCache>,
    /// The run environment catalog in effect: with the project's rules, read at each attempt,
    /// it decides which of the user's variables the CLI and a check command inherit.
    pub environment: Arc<StartupEnvironment>,
}

pub(super) type Failure = (Class, String);

/// Takes the invocation out of the store's running list when `run` ends, however it ends: a
/// panic or an early return never reaches the end of its stream, which does it otherwise.
struct ForgetRunning<'a>(&'a WorkspaceEventStore, String);

impl Drop for ForgetRunning<'_> {
    fn drop(&mut self) {
        self.0.forget_running(&self.1);
    }
}

async fn emit_invocation_started(
    events: &dyn EventStore,
    plan: &InvocationPlan,
    contract: Option<&OutputContract>,
) -> Result<(), Failure> {
    let Some(sid) = &plan.session_id else {
        return Ok(());
    };
    let m = plan
        .invocation
        .model
        .as_deref()
        .unwrap_or(&plan.agent_snapshot.model);
    let ev = SessionEvent::InvocationStarted {
        invocation_id: plan.invocation_id.clone(),
        kind: plan.kind,
        run_id: plan.run_id.clone(),
        node_id: plan.node_id.clone(),
        agent_id: plan.agent_id.clone(),
        turn_id: plan.turn_id.clone(),
        card_id: plan.card_id.clone(),
        iteration: plan.iteration,
        harness_id: plan.agent_snapshot.provider.clone(),
        model: (!m.is_empty()).then(|| m.to_owned()),
        expected_output: contract.map(OutputContract::kind),
    };
    emit(events, NewEvent::session(sid.clone(), None, ev))
        .await
        .map_err(|msg| (Class::InternalError, msg))
}

impl InvocationRunner {
    /// Runs `req.plan` once (plus at most one same-session repair) and records it in `store`.
    /// A quota or outage cut moves the work to the agent's next usable fallback (a consult once),
    /// keeping what the cut run changed as a patch; a judge waits for its CLI unless told not to.
    /// A stuck run keeps its patch and is tried once more on the same model with a hint; stuck
    /// again, it moves like a cut run (a judge never does) or ends as stuck. A flow node runs its
    /// prepared command line, which cannot carry the hint, so it ends as stuck at once.
    pub async fn run(&self, store: &WorkspaceStore, req: InvocationRequest) -> InvocationResult {
        let mut req = req;
        let _running = ForgetRunning(store.db().event_store(), req.plan.invocation_id.clone());
        let events: &dyn EventStore = store.db().event_store().as_ref();
        let (started_at, mut clock) = (now_utc_ms(), Instant::now());
        // The prompt is known before anything names the invocation: its parts are kept now, so
        // a live invocation answers them; the end counts them again for the model it ended on.
        record_prompt_parts(store, self.harnesses.as_ref(), &req.plan).await;
        let started = node_state(events, &req, NodeRunStatus::Running, None).await;
        let contract = output_contract(&req.plan);
        // An asset worker's files are looked at after each attempt: read before its CLI starts.
        let scope = asset_collector::scope_of(store, &req.plan).await;
        let (mut trace, mut output) = (Trace::default(), None);
        let mut execution = started.map_err(|msg| (Class::InternalError, msg));
        if execution.is_ok() {
            execution = emit_invocation_started(events, &req.plan, contract.as_ref()).await;
        }
        let mut moves = Moves::new(store, &req.plan).await;
        if execution.is_ok() {
            execution = moves.held_at_start(&req.plan);
        }
        if execution.is_ok() {
            self.resume_or_restart(store, &mut req, &mut moves).await;
        }

        execution = self
            .run_with_recovery(
                (store, events),
                &mut req,
                &mut moves,
                (contract.as_ref(), scope.as_ref()),
                (execution, &mut trace, &mut output),
                (started_at, &mut clock),
            )
            .await;

        let mut result = self
            .build_invocation_result(
                &req.plan,
                execution,
                scope.as_ref(),
                &mut trace,
                moves,
                (started_at, clock),
            )
            .await;
        self.finalize_and_persist(
            (store, events),
            &req,
            contract.as_ref(),
            &mut result,
            &mut trace,
            output.as_ref(),
        )
        .await;
        result
    }

    /// Runs attempts with stuck-hint retry, limit-hit recording, fallback switching, and hold waits.
    async fn run_with_recovery(
        &self,
        (store, events): (&WorkspaceStore, &dyn EventStore),
        req: &mut InvocationRequest,
        moves: &mut Moves,
        (contract, scope): (Option<&OutputContract>, Option<&AssetScope>),
        (mut execution, trace, output): (
            Result<(), Failure>,
            &mut Trace,
            &mut Option<SubmitOutputPayload>,
        ),
        (mut tried_at, clock): (i64, &mut Instant),
    ) -> Result<(), Failure> {
        let mut hinted = false;
        loop {
            if execution.is_ok() {
                tried_at = now_utc_ms();
                execution = self
                    .attempts(store, req, (contract, scope), trace, output, *clock)
                    .await;
            }
            let Err((class, _)) = &execution else { break };
            let class = *class;
            let stuck = class == Class::Stuck;
            if stuck && req.publish_node_events && !std::mem::replace(&mut hinted, true) {
                moves.keep_patch(cut_back(store, &req.plan).await);
                retry_with_hint(&mut req.plan.invocation, trace.stuck.as_ref());
            } else {
                let why = limit_why_for(class).filter(|_| req.publish_node_events);
                self.record_limit_hit(
                    (store, events),
                    req,
                    (class, tried_at, moves.starting),
                    trace,
                )
                .await;
                if let (None, Some(cache)) = (&moves.detected, &self.detection) {
                    moves.detected = Some(cache.get().await);
                }
                let next = self.next_target(req, moves, class);
                if next.is_none() && stuck {
                    moves.keep_patch(cut_back(store, &req.plan).await);
                }
                let Some((to, entry)) = next else {
                    match self
                        .wait_on_limit_hold(store, req, moves, trace, (why, class), clock)
                        .await
                    {
                        HoldOutcome::Stop => break,
                        HoldOutcome::Cancelled(msg) => {
                            execution = Err((Class::Cancelled, msg));
                            break;
                        }
                        HoldOutcome::Continue => {
                            (execution, *output) = (Ok(()), None);
                            trace.records.clear();
                            continue;
                        }
                    }
                };
                if let (Some(holds), Some(_)) = (&self.holds, why) {
                    holds.note_moved(&req.plan.agent_snapshot.provider, &req.plan.agent_id);
                }
                moves.keep_patch(cut_back(store, &req.plan).await);
                (moves.reason, moves.current) = (Some(class), to);
                moves.count = moves.count.saturating_add(1);
                trace.billing = None;
                self.switch_to(&mut req.plan, entry);
            }
            (execution, *output) = (Ok(()), None);
            trace.session_id = None;
            trace.records.clear();
        }
        execution
    }

    /// Classifies the final invocation outcome, aggregates usage/cost, and masks fields by value.
    async fn build_invocation_result(
        &self,
        plan: &InvocationPlan,
        execution: Result<(), Failure>,
        scope: Option<&AssetScope>,
        trace: &mut Trace,
        moves: Moves,
        (started_at, clock): (i64, Instant),
    ) -> InvocationResult {
        let class = execution.as_ref().map_err(|(class, _)| *class).copied();
        // An asset worker is held to its look even where nothing else is expected of it.
        let expected = (plan.expected_output).or(scope.map(|_| OutputKind::Asset));
        let outcome = classify_invocation_outcome(class, expected, &trace.records);
        let error_message = match execution {
            Err((_, message)) => Some(message),
            Ok(()) => outcome.error_class().map(|_| {
                let last = trace
                    .records
                    .last()
                    .map_or(&[][..], |r| r.errors.as_slice());
                let errors: Vec<&str> = (last.iter())
                    .filter(|f| f.severity == FindingSeverity::Error)
                    .map(|f| f.message.as_str())
                    .collect();
                format!("Output contract not met: {}", errors.join("; "))
            }),
        };
        let harness_id = &plan.agent_snapshot.provider;
        let usage = aggregate_usage_by_model(trace.usage.iter().map(|u| (harness_id, u)));
        let structured = (self.harnesses.get(harness_id))
            .is_some_and(|b| b.harness_capabilities().structured_stream);
        let reported = reported_usage(trace, usage.iter().map(|(_, u)| u), structured);
        // A cut run's usage, and a failed run's that holds an interim count, may fall short.
        let incomplete = (!trace.asked_clean_exit
            && matches!(
                outcome.error_class(),
                Some(Class::Timeout | Class::Cancelled | Class::Stuck)
            ))
            || (outcome.error_class().is_some() && trace.live.interim_kept());
        let stuck = (outcome.error_class() == Some(Class::Stuck))
            .then(|| trace.stuck.take())
            .flatten()
            .map(|details| StuckDetails {
                patch_artifact_id: moves.patch.clone(),
                previous_patch_artifact_ids: moves.previous_patches,
                ..details
            })
            .map(mask_serde);
        let final_text = std::mem::take(&mut trace.summary.text);
        let reasoning = std::mem::take(&mut trace.reasoning);
        let records = std::mem::take(&mut trace.records);
        let meant = moves.reason.map(|_| moves.meant);
        let (meant_harness_id, meant_model) = match meant {
            Some(entry) => (
                Some(entry.harness_id),
                Some(mask_secrets(&entry.model).into_owned()),
            ),
            None => (None, None),
        };
        let mut result = InvocationResult {
            invocation_id: plan.invocation_id.clone(),
            error_class: outcome.error_class(),
            error_message: error_message.map(|m| mask_secrets(&m).into_owned()),
            started_at_utc_ms: started_at,
            first_output_at_utc_ms: trace.first_output_at,
            duration_ms: u64::try_from(clock.elapsed().as_millis()).unwrap_or(u64::MAX),
            cli_session_id: trace
                .session_id
                .as_deref()
                .map(|s| mask_secrets(s).into_owned()),
            final_text: (!final_text.is_empty()).then(|| mask_secrets(&final_text).into_owned()),
            reasoning_text: (!reasoning.is_empty()).then(|| mask_secrets(&reasoning).into_owned()),
            output_validation: mask_serde(records),
            usage: usage
                .into_iter()
                .map(|(_, mut u)| {
                    u.model = mask_secrets(&u.model).into_owned();
                    u
                })
                .collect(),
            meant_harness_id,
            meant_model,
            moved_reason: moves.reason,
            attempt: None,
            usage_incomplete: incomplete.then_some(true),
            cut_patch_artifact_id: moves.patch,
            stuck,
            reported: Some(reported),
            cost: None,
        };
        let attempts = trace.take_attempts_usage();
        let audit = trace.env_audit.as_ref();
        let dir = self.data_dir.clone();
        let moved = (attempts.iter()).any(|a| {
            a.harness != plan.agent_snapshot.provider || a.model != plan.agent_snapshot.model
        });
        result.cost = Some(if moved {
            crate::pricing_db::run_cost_by_attempt(dir, &attempts).await
        } else {
            crate::pricing_db::run_cost(dir, plan, &result, trace.billing, audit).await
        });
        result
    }

    /// Persists inside sub-agent columns, sealed logs, documents, usage, and terminal node state.
    async fn finalize_and_persist(
        &self,
        (store, events): (&WorkspaceStore, &dyn EventStore),
        req: &InvocationRequest,
        contract: Option<&OutputContract>,
        result: &mut InvocationResult,
        trace: &mut Trace,
        output: Option<&SubmitOutputPayload>,
    ) {
        let plan = &req.plan;
        let harness_id = &plan.agent_snapshot.provider;
        let inside_ctx = InsidePersistContext {
            run_id: &plan.run_id,
            node_id: &plan.node_id,
            invocation_id: &plan.invocation_id,
            session_id: plan.session_id.as_ref(),
            turn_id: plan.turn_id.as_ref(),
            card_id: plan.card_id.as_ref(),
        };
        trace
            .inside
            .emit_left_running_events(events, &inside_ctx)
            .await;
        let inside_usage = trace
            .inside
            .usage_or_default(self.harnesses.sub_agent_token_accounting(harness_id));
        let inside_columns = InvocationInsideColumns {
            sub_agent_count: Some(inside_usage.sub_agents),
            accounting: Some(inside_usage.accounting),
            // What the CLI was asked, not the raw plan: a CLI with no switch was asked nothing.
            sub_agents_setting: sent_sub_agents(
                plan.kind,
                plan.invocation.sub_agents,
                (self.harnesses.get(harness_id))
                    .is_some_and(|b| b.harness_capabilities().sub_agents),
            ),
            processes_more: trace.inside.processes_more(),
        };
        let traced = (
            trace.raw.as_slice(),
            trace.env_audit.as_ref(),
            trace.asset_look.as_ref(),
        );
        let mut stored = persist(
            store,
            events,
            req,
            contract,
            result,
            traced,
            &inside_columns,
        )
        .await;
        record_prompt_parts(store, self.harnesses.as_ref(), plan).await;
        if let Some(payload) = output
            && let Err(err) = store
                .db()
                .record_invocation_output(&plan.invocation_id, payload)
                .await
        {
            tracing::warn!(invocation_id = %plan.invocation_id, error = %err, "output not recorded");
        }
        let status = match result.error_class {
            None => NodeRunStatus::Succeeded,
            Some(Class::Cancelled) => NodeRunStatus::Cancelled,
            Some(_) => NodeRunStatus::Failed,
        };
        if stored.is_ok() {
            stored = node_state(events, req, status, result.error_message.as_deref()).await;
        }
        if let Err(message) = stored {
            // A lost event fails the invocation, as a lost event fails a flow run.
            result.error_class = Some(Class::InternalError);
            result.error_message = Some(mask_secrets(&message).into_owned());
        }
    }
}
