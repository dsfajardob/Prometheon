#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! The one place a work or consult invocation runs: capped tools and budgets, a tool ticket per
//! attempt, a final output check with one same-session repair, and the trace kept in the
//! workspace store and CAS (HC8). Failures end as an error class, never as an `Err`.

use std::{collections::BTreeMap, num::NonZeroU32, path::PathBuf, sync::Arc, time::Duration};

use flow_contracts::{
    harness::AdapterErrorClass as Class, projects_agents::SubmitOutputPayload, session_runtime::*,
    traits::ToolAccess, *,
};
use flow_engine::{
    invocation_rules::{
        aggregate_usage_by_model, classify_invocation_outcome, effective_tool_grants,
        effective_tool_permissions, may_consult, remaining_timeout,
    },
    output_checks::{RepairDecision, decide_repair},
};
use flow_harnesses::{runner::StreamSummary, tool_transport::plan_tool_run};
use tokio::{sync::mpsc, time::Instant};
use tokio_util::sync::CancellationToken;

use crate::{
    AgentToolService, ToolContext, WorkspaceStore,
    output_probe::{OutputProbeAdapter, OutputProbeRequest},
    trial_runs::classify_file,
};

/// How long the linked folder's check command may run in the final output check.
const CHECK_TIMEOUT: Duration = Duration::from_secs(120);
/// How long a ticket outlives the time budget, so a late tool call is refused, not lost.
const TICKET_GRACE: Duration = Duration::from_secs(30);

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
}

type Failure = (Class, String);

/// Everything an invocation's streams said, across its attempts (`turns*`: this attempt only).
#[derive(Default)]
struct Trace {
    raw: Vec<u8>,
    summary: StreamSummary,
    usage: Vec<InvocationModelUsage>,
    session_id: Option<String>,
    reasoning: String,
    first_output_at: Option<i64>,
    turns: u32,
    turns_exceeded: bool,
    records: Vec<OutputValidationRecord>,
}

impl Trace {
    fn line(&mut self, b: &dyn CliHarnessBackend, line: &str, src: StreamSource, model: &str) {
        use HarnessStreamEvent as E;
        let events = b.parse_stream_line(line.trim_end(), src);
        for event in &events {
            if let E::Usage {
                usage,
                scope,
                model: reported,
                cache_write_tokens,
                cached_input_tokens,
                reasoning_tokens,
                cost_usd,
            } = event
            {
                let model = reported.clone().unwrap_or_else(|| model.to_owned());
                if matches!(scope, UsageScope::Total) {
                    self.usage.retain(|u| u.model != model);
                }
                self.usage.push(InvocationModelUsage {
                    model,
                    usage: *usage,
                    cached_input_tokens: cached_input_tokens.unwrap_or(0),
                    cache_write_tokens: cache_write_tokens.unwrap_or(0),
                    reasoning_tokens: reasoning_tokens.unwrap_or(0),
                    cost_usd: *cost_usd,
                });
            } else if let E::SessionStarted { session_id: id, .. } = event {
                self.session_id = Some(id.clone());
            } else if let E::Conversation { conversation_id } = event {
                self.session_id = Some(conversation_id.clone());
            } else if let E::Reasoning { text } | E::ReasoningDelta { text } = event {
                self.reasoning.push_str(text);
            } else if let E::ToolCall { .. } = event {
                self.turns = self.turns.saturating_add(1);
            }
        }
        self.summary.fold_events(src, events);
    }
}

/// Reads one attempt's log into `trace`; cancels it once it used more tool turns than allowed.
async fn consume(
    mut rx: mpsc::Receiver<RawLogChunk>,
    backend: Arc<dyn CliHarnessBackend>,
    max_turns: Option<NonZeroU32>,
    cancel: CancellationToken,
    model: String,
    mut trace: Trace,
) -> Trace {
    let (mut out, mut err) = (String::new(), String::new());
    while let Some(chunk) = rx.recv().await {
        trace.raw.extend_from_slice(&chunk.bytes);
        let (pending, src) = match chunk.stream {
            LogStream::Stdout => (&mut out, StreamSource::Stdout),
            LogStream::Stderr => (&mut err, StreamSource::Stderr),
            LogStream::System => continue,
        };
        trace.first_output_at.get_or_insert_with(now_utc_ms);
        pending.push_str(&String::from_utf8_lossy(&chunk.bytes));
        while let Some(pos) = pending.find('\n') {
            let line: String = pending.drain(..=pos).collect();
            trace.line(backend.as_ref(), &line, src, &model);
        }
        if max_turns.is_some_and(|cap| trace.turns > cap.get()) && !trace.turns_exceeded {
            trace.turns_exceeded = true;
            cancel.cancel();
        }
    }
    for (rest, src) in [(out, StreamSource::Stdout), (err, StreamSource::Stderr)] {
        if !rest.trim().is_empty() {
            trace.line(backend.as_ref(), &rest, src, &model);
        }
    }
    trace
}

/// The agent's own contract when it is of the expected kind, else the plain one of that kind.
fn output_contract(plan: &InvocationPlan) -> Option<OutputContract> {
    let kind = plan.expected_output?;
    let own = &plan.agent_snapshot.output_contract;
    if own.kind() == kind {
        return Some(own.clone());
    }
    let plain = serde_json::json!({ "kind": kind, "expected_files": [], "accepted_mimes": [] });
    serde_json::from_value(plain).ok()
}

fn classify_error(err: &ContractError) -> Class {
    let msg = err.to_string();
    if matches!(err, ContractError::Cancelled) {
        Class::Cancelled
    } else if msg.contains("local_server_unreachable") {
        Class::LocalServerUnreachable
    } else if msg.contains("tool_server_unreachable") {
        Class::ToolServerUnreachable
    } else {
        Class::InternalError
    }
}

async fn emit(events: &dyn EventStore, event: NewEvent) -> Result<(), String> {
    let stored = events.append(event).await;
    stored
        .map(drop)
        .map_err(|err| format!("An event could not be stored: {err}"))
}

/// The node's state, for published work invocations only: a consult runs for another node's
/// question, and a flow node's state is the coordinator's.
async fn node_state(
    events: &dyn EventStore,
    req: &InvocationRequest,
    status: NodeRunStatus,
    error: Option<String>,
) -> Result<(), String> {
    let plan = &req.plan;
    if plan.kind == InvocationKind::Consult || !req.publish_node_events {
        return Ok(());
    }
    let event = RunEvent::NodeStateChanged {
        run_id: plan.run_id.clone(),
        node_id: plan.node_id.clone(),
        status,
        iteration: plan.iteration,
        timestamp_unix_ms: u64::try_from(now_utc_ms()).unwrap_or(0),
        error,
    };
    let session = plan.session_id.clone();
    emit(events, NewEvent::run(plan.run_id.clone(), session, event)).await
}

impl InvocationRunner {
    /// Runs `req.plan` once (plus at most one same-session repair) and records it in `store`.
    pub async fn run(&self, store: &WorkspaceStore, req: InvocationRequest) -> InvocationResult {
        let plan = &req.plan;
        let events: &dyn EventStore = store.db().event_store().as_ref();
        let (started_at, clock) = (now_utc_ms(), Instant::now());
        let started = node_state(events, &req, NodeRunStatus::Running, None).await;
        let contract = output_contract(plan);
        let (mut trace, mut repair, mut output) = (Trace::default(), None, None);
        let mut execution = started.map_err(|msg| (Class::InternalError, msg));
        let attempts = execution.is_ok().then_some([1, 2]).into_iter().flatten();
        for attempt in attempts.filter_map(NonZeroU32::new) {
            let (c, fix) = (contract.as_ref(), repair.take());
            let submitted = match self.attempt(store, &req, c, fix, &mut trace, clock).await {
                Ok(submitted) => submitted,
                Err(failure) => {
                    execution = Err(failure);
                    break;
                }
            };
            output = submitted.clone().or(output);
            let Some(contract) = &contract else { break };
            let record = final_check(&req, contract, submitted.as_ref(), attempt).await;
            let decision = decide_repair(&record);
            trace.records.push(record);
            match decision {
                RepairDecision::Retry { message } => repair = Some(message),
                RepairDecision::Accept | RepairDecision::InvalidOutput { .. } => break,
            }
        }
        let class = execution.as_ref().map_err(|(class, _)| *class).copied();
        let outcome = classify_invocation_outcome(class, plan.expected_output, &trace.records);
        let error_message = match &execution {
            Err((_, message)) => Some(message.clone()),
            Ok(()) => outcome.error_class().map(|_| {
                let last = trace
                    .records
                    .last()
                    .map_or(&[][..], |r| r.errors.as_slice());
                let errors: Vec<&str> = last.iter().map(|f| f.message.as_str()).collect();
                format!("Output contract not met: {}", errors.join("; "))
            }),
        };
        let harness_id = &plan.agent_snapshot.provider;
        let usage = aggregate_usage_by_model(trace.usage.iter().map(|u| (harness_id, u)));
        let cut = matches!(
            outcome.error_class(),
            Some(Class::Timeout | Class::Cancelled)
        );
        let mut result = InvocationResult {
            invocation_id: plan.invocation_id.clone(),
            error_class: outcome.error_class(),
            error_message,
            started_at_utc_ms: started_at,
            first_output_at_utc_ms: trace.first_output_at,
            duration_ms: u64::try_from(clock.elapsed().as_millis()).unwrap_or(u64::MAX),
            cli_session_id: trace.session_id.clone(),
            final_text: Some(trace.summary.text.clone()).filter(|t| !t.is_empty()),
            reasoning_text: Some(trace.reasoning.clone()).filter(|t| !t.is_empty()),
            output_validation: trace.records.clone(),
            usage: usage.into_iter().map(|(_, u)| u).collect(),
            meant_harness_id: None,
            meant_model: None,
            moved_reason: None,
            attempt: None,
            usage_incomplete: cut.then_some(true),
            cut_patch_artifact_id: None,
            stuck: None,
        };
        let mut stored = persist(store, events, &req, contract.as_ref(), &result, &trace.raw).await;
        if let Some(payload) = &output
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
            stored = node_state(events, &req, status, result.error_message.clone()).await;
        }
        if let Err(message) = stored {
            // A lost event fails the invocation, as a lost event fails a flow run.
            result.error_class = Some(Class::InternalError);
            result.error_message = Some(message);
        }
        result
    }

    /// One run of the harness: its tools capped, its ticket issued and revoked, its stream read.
    async fn attempt(
        &self,
        store: &WorkspaceStore,
        req: &InvocationRequest,
        contract: Option<&OutputContract>,
        repair: Option<String>,
        trace: &mut Trace,
        clock: Instant,
    ) -> Result<Option<SubmitOutputPayload>, Failure> {
        let (plan, budgets) = (&req.plan, &req.plan.budgets);
        let Some(remaining) = remaining_timeout(budgets, clock.elapsed()) else {
            let msg = format!("The {}s time budget is spent.", budgets.timeout_secs);
            return Err((Class::Timeout, msg));
        };
        let provider = &plan.agent_snapshot.provider;
        let Some(backend) = self.harnesses.get(provider) else {
            let msg = format!("No harness '{provider}' is registered.");
            return Err((Class::ProviderNotSupported, msg));
        };
        let consults = store.db().count_consults(&plan.invocation_id).await;
        let consults = consults.unwrap_or(u32::MAX); // fail closed
        let mut grants = effective_tool_grants(plan.kind, &plan.grants);
        if !may_consult(budgets, consults) {
            grants.tools.retain(|tool| *tool != AgentToolName::AskAgent);
            grants.ask_agents.clear();
        }
        let mut invocation = plan.invocation.clone();
        invocation.permissions = effective_tool_permissions(plan.kind, &invocation.permissions);
        if let Some(message) = repair {
            invocation.prompt = match trace.session_id.clone() {
                Some(conversation_id) => {
                    invocation.resume_session_id = Some(conversation_id.clone());
                    invocation.conversation = ConversationMode::Resume { conversation_id };
                    message
                }
                None => format!("{}\n\n{message}", invocation.prompt),
            };
            let prompt = &invocation.prompt;
            invocation.stdin_prompt = invocation.stdin_prompt.as_ref().map(|_| prompt.clone());
        }
        let (b, ep) = (&*backend, &self.endpoint);
        let run = plan_tool_run(b, plan.kind, &invocation, &grants, ep, &self.helper);
        let ctx = ToolContext {
            invocation_id: plan.invocation_id.clone(),
            run_id: plan.run_id.clone(),
            node_id: plan.node_id.clone(),
            session_id: plan.session_id.clone(),
            turn_id: plan.turn_id.clone(),
            card_id: plan.card_id.clone(),
            workspace_root: store.paths().workspace_root.clone(),
            grants: run.grants.clone(),
            output_contract: contract.cloned().unwrap_or(OutputContract::Any),
        };
        // A ticket only when the run has a tool it could call with it.
        let ttl = remaining.saturating_add(TICKET_GRACE);
        let ticket = (!run.grants.tools.is_empty()).then(|| self.tools.issue(ctx, ttl));
        let logs = store.paths().run_logs_dir(&plan.run_id);
        let hex = blake3::hash(plan.invocation_id.as_bytes()).to_hex();
        let log_name = format!("{}.{}.log", &hex[..16], trace.records.len() + 1);
        (trace.turns, trace.turns_exceeded) = (0, false);
        let cancel = req.cancel.child_token();
        let (log_tx, log_rx) = mpsc::channel(256);
        let model = invocation.model.clone();
        let model = model.unwrap_or_else(|| plan.agent_snapshot.model.clone());
        let consumer = tokio::spawn(consume(
            log_rx,
            Arc::clone(&backend),
            budgets.max_turns,
            cancel.clone(),
            model,
            std::mem::take(trace),
        ));
        let harness_req = HarnessRequest {
            run_id: plan.run_id.clone(),
            node_id: plan.node_id.clone(),
            iteration: plan.iteration,
            harness_id: Some(provider.clone()),
            command_line: run.command_line,
            output_globs: Vec::new(),
            workdir: invocation.working_dir.clone(),
            scratch_dir: invocation.scratch_dir.clone(),
            log_file: logs
                .unwrap_or_else(|| invocation.scratch_dir.clone())
                .join(log_name),
            inputs: BTreeMap::new(),
            tool_access: ticket.clone().map(|ticket| ToolAccess {
                wiring: run.wiring,
                ticket,
            }),
        };
        let exec = self.adapter.execute(harness_req, log_tx, cancel.clone());
        tokio::pin!(exec);
        let mut timed_out = false;
        let executed = match tokio::time::timeout(remaining, &mut exec).await {
            Ok(executed) => executed,
            Err(_elapsed) => {
                timed_out = true;
                cancel.cancel();
                exec.await
            }
        };
        let submitted = ticket.and_then(|ticket| self.tools.revoke(&ticket));
        *trace = consumer.await.unwrap_or_default();
        if timed_out {
            let msg = format!("Ran past its {}s time budget.", budgets.timeout_secs);
            Err((Class::Timeout, msg))
        } else if trace.turns_exceeded {
            let cap = budgets.max_turns.map_or(0, NonZeroU32::get);
            Err((Class::Timeout, format!("Used more than its {cap} turns.")))
        } else if req.cancel.is_cancelled() {
            Err((Class::Cancelled, "The invocation was cancelled.".to_owned()))
        } else {
            match executed {
                Ok(HarnessOutcome { exit_code: 0, .. }) => Ok(submitted),
                Ok(out) => {
                    let quota = matches!(out.quota_status, QuotaStatus::Exhausted { .. });
                    let class = if quota {
                        Class::RateLimit
                    } else {
                        Class::InternalError
                    };
                    let msg = format!("The CLI exited with status {}.", out.exit_code);
                    Err((class, msg))
                }
                Err(err) => Err((classify_error(&err), err.to_string())),
            }
        }
    }
}

/// The real check at the end of an attempt, with the folder's files, Git and check command.
async fn final_check(
    req: &InvocationRequest,
    contract: &OutputContract,
    submitted: Option<&SubmitOutputPayload>,
    attempt: NonZeroU32,
) -> OutputValidationRecord {
    let plan = &req.plan;
    use OutputContract as C;
    let expected_files: &[String] = match contract {
        C::Text { expected_files } => expected_files,
        C::Any | C::Code { .. } | C::Data { .. } | C::Verdict | C::Asset { .. } => &[],
        C::Cards { .. } => &[],
    };
    let probe = OutputProbeRequest {
        folder: &plan.invocation.working_dir,
        node_id: &plan.node_id,
        start_ref: plan.start_ref.as_deref(),
        expected_files,
        owned_paths: req.owned_paths.clone(),
        check_command: req.check_command.as_deref(),
        check_timeout: CHECK_TIMEOUT,
    };
    let output = submitted.map(|p| &p.output);
    let checked = OutputProbeAdapter::check(contract, output, &probe, attempt).await;
    checked.unwrap_or_else(|err| OutputValidationRecord {
        expected_kind: contract.kind(),
        delivered_kind: output.map(|o| o.kind()),
        passed: false,
        errors: vec![OutputFinding {
            severity: FindingSeverity::Error,
            message: format!("The output could not be checked: {err}"),
            path: None,
        }],
        attempt,
    })
}

/// Keeps the raw log (CAS), the row and usage, a passed text output's files as artifacts, events.
/// The raw log and the sealed log event only when the runner publishes the node's events: a
/// flow node's log is the coordinator's. A lost event is returned as the error.
async fn persist(
    store: &WorkspaceStore,
    events: &dyn EventStore,
    req: &InvocationRequest,
    contract: Option<&OutputContract>,
    result: &InvocationResult,
    raw_log: &[u8],
) -> Result<(), String> {
    let plan = &req.plan;
    let (run_id, node_id, session) = (&plan.run_id, &plan.node_id, &plan.session_id);
    if req.publish_node_events && !raw_log.is_empty() {
        let name = format!("{}.log", plan.invocation_id);
        let assets = store.asset_store();
        let put = assets.put_bytes(raw_log, &name, AssetKind::Log, "text/plain", node_id);
        match put.await {
            Ok(log_asset) => {
                let event = RunEvent::NodeLogSealed {
                    run_id: run_id.clone(),
                    node_id: node_id.clone(),
                    log_asset,
                };
                let new = NewEvent::run(run_id.clone(), session.clone(), event);
                emit(events, new).await?;
            }
            Err(err) => tracing::warn!(error = %err, "invocation log not stored"),
        }
    }
    if let Err(err) = store.db().record_invocation(plan, result).await {
        tracing::warn!(invocation_id = %plan.invocation_id, error = %err, "invocation not recorded");
    }
    let Some(session_id) = session else {
        return Ok(());
    };
    if let (Some(turn_id), Some(OutputContract::Text { expected_files }), None) =
        (&plan.turn_id, contract, result.error_class)
    {
        for rel in expected_files.iter().filter(|r| is_safe_relative_path(r)) {
            let path = plan.invocation.working_dir.join(rel);
            let Ok(text) = tokio::fs::read_to_string(&path).await else {
                continue;
            };
            let record = ArtifactRecord {
                id: format!("art_{}", uuid::Uuid::new_v4().simple()),
                session_id: session_id.clone(),
                turn_id: turn_id.clone(),
                card_id: plan.card_id.clone(),
                chat_id: None,
                invocation_id: Some(plan.invocation_id.clone()),
                producer: node_id.to_string(),
                iteration: plan.iteration,
                name: rel.rsplit('/').next().unwrap_or(rel).to_owned(),
                relative_path: rel.clone(),
                artifact_type: ArtifactType::Document,
                mime: classify_file(&path).1.to_owned(),
                blake3_hash: Blake3Hash::new(String::new()),
                size_bytes: 0,
                created_at_utc_ms: now_utc_ms(),
            };
            let (db, assets) = (store.db(), &store.paths().assets);
            if let Err(err) = db.store_text_with_64k_offload(assets, record, &text).await {
                tracing::warn!(error = %err, "text output artifact not stored");
            }
        }
    }
    for u in &result.usage {
        let event = SessionEvent::UsageRecorded {
            run_id: run_id.clone(),
            node_id: node_id.clone(),
            harness_id: plan.agent_snapshot.provider.clone(),
            usage: u.usage,
            agent_id: Some(plan.agent_id.clone()),
            model: Some(u.model.clone()),
            cached_input_tokens: Some(u.cached_input_tokens),
            reasoning_tokens: Some(u.reasoning_tokens),
            cost_usd: u.cost_usd,
        };
        let new = NewEvent::session(session_id.clone(), Some(run_id.clone()), event);
        emit(events, new).await?;
    }
    Ok(())
}
