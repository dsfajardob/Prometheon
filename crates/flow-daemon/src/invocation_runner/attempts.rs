//! Attempt execution, same-session repair loop, tool-context/ticket wiring,
//! environment filtering, and final output checking.

use std::{collections::BTreeMap, num::NonZeroU32, path::Path, sync::Arc, time::Duration};

use flow_contracts::{
    harness::AdapterErrorClass as Class, projects_agents::SubmitOutputPayload, session_runtime::*,
    traits::ToolAccess, *,
};
use flow_engine::{
    asset_collection::{asset_problem_findings, stray_file_findings},
    invocation_rules::{
        effective_tool_grants, effective_tool_permissions, may_consult, remaining_timeout,
    },
    loop_guard::{LoopGuardSettings, LoopGuardTracker},
    output_checks::{RepairDecision, decide_repair},
};
use flow_harnesses::tool_transport::{ToolRunPlan, plan_coordinator_run, plan_tool_run};
use tokio::{sync::mpsc, time::Instant};
use tokio_util::sync::CancellationToken;

use crate::{
    ToolContext, WorkspaceStore,
    asset_collector::{self, AssetLook, AssetScope},
    coordinator_tools::CoordinatorScope,
    env_policy::{EnvFor, workspace_process_env},
    live_progress::LIVE_INPUT_SLOTS,
    output_probe::{OutputProbeAdapter, OutputProbeRequest},
    settings::settings_file_path,
};

use super::{
    CoordinatorReply, Failure, InvocationRequest, InvocationRunner,
    telemetry::{AttemptStart, Trace, Watch, consume},
};

/// How long the linked folder's check command may run in the final output check.
const CHECK_TIMEOUT: Duration = Duration::from_secs(120);
/// How long the ticket outlives the time budget, so a late tool call is refused, not lost.
const TICKET_GRACE: Duration = Duration::from_secs(30);

/// The sub-agents setting a run's CLI is sent, and so the one its record keeps: a consult (a
/// question or a chat reply) asks for none, a work run what its layers say; either only when the
/// CLI offers the switch, else nothing is asked (`None`).
pub(super) const fn sent_sub_agents(
    kind: InvocationKind,
    layers_say: Option<bool>,
    cli_offers_switch: bool,
) -> Option<bool> {
    let desired = match kind {
        InvocationKind::Consult => Some(false),
        InvocationKind::Work => layers_say,
    };
    flow_engine::invocation_sub_agents(desired, cli_offers_switch)
}

/// The agent's own contract when it is of the expected kind, else the plain one of that kind.
pub(super) fn output_contract(plan: &InvocationPlan) -> Option<OutputContract> {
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

/// The app settings in `data_dir`, or the defaults.
async fn app_settings(data_dir: Option<&Path>) -> AppSettings {
    let Some(dir) = data_dir else {
        return AppSettings::default();
    };
    let raw = tokio::fs::read_to_string(settings_file_path(dir)).await;
    raw.ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

/// The real check at the end of an attempt, with the folder's files, Git and check command
/// (which inherits only `check_env` of the user's variables). An asset worker's files are looked
/// at first; without a contract its look alone is the check.
async fn final_check(
    req: &InvocationRequest,
    (contract, scope): (Option<&OutputContract>, Option<&AssetScope>),
    (submitted, check_env): (Option<&SubmitOutputPayload>, &[String]),
    attempt: NonZeroU32,
) -> (OutputValidationRecord, Option<AssetLook>) {
    let plan = &req.plan;
    use OutputContract as C;
    let output = submitted.map(|p| &p.output);
    let record = |errors: Vec<OutputFinding>| OutputValidationRecord {
        expected_kind: contract.map_or(OutputKind::Asset, C::kind),
        delivered_kind: output.map(SubmittedOutput::kind),
        passed: errors.is_empty(),
        errors,
        attempt,
    };
    let failed = |err: ContractError| {
        record(vec![OutputFinding {
            severity: FindingSeverity::Error,
            message: format!("The output could not be checked: {err}"),
            path: None,
        }])
    };
    let mut look = None;
    if let Some(scope) = scope {
        let (paths, lines) = match output {
            Some(SubmittedOutput::Asset {
                paths,
                descriptions,
            }) => (paths.as_slice(), descriptions.clone().unwrap_or_default()),
            Some(_) | None => (&[][..], BTreeMap::new()),
        };
        let dir = &plan.invocation.working_dir;
        look = match asset_collector::look(dir, scope, paths).await {
            Ok((evidence, strays)) => Some(AssetLook {
                scope: scope.clone(),
                evidence,
                descriptions: lines,
                strays,
            }),
            Err(err) => return (failed(err), None),
        };
    }
    // A file left outside the output path beside the right output is told, never failed.
    let warnings = (look.as_ref()).map_or_else(Vec::new, |l| stray_file_findings(&l.strays));
    let Some(contract) = contract else {
        let errors = (look.as_ref()).map_or_else(Vec::new, |l| asset_problem_findings(&l.evidence));
        let mut checked = record(errors);
        checked.errors.extend(warnings);
        return (checked, look);
    };
    let expected_files: &[String] = match contract {
        C::Text { expected_files } => expected_files,
        C::Any
        | C::Code { .. }
        | C::Data { .. }
        | C::Verdict
        | C::Asset { .. }
        | C::Cards { .. } => &[],
    };
    let probe = OutputProbeRequest {
        folder: &plan.invocation.working_dir,
        node_id: &plan.node_id,
        start_ref: plan.start_ref.as_deref(),
        expected_files,
        owned_paths: req.owned_paths.clone(),
        check_command: req.check_command.as_deref(),
        check_env,
        check_timeout: CHECK_TIMEOUT,
        asset_output: look.as_ref().map(|l| l.evidence.clone()),
    };
    let checked = OutputProbeAdapter::check(contract, output, &probe, attempt).await;
    let mut checked = checked.unwrap_or_else(failed);
    checked.errors.extend(warnings);
    (checked, look)
}

/// Whether `invocation_id` asked the person: at least one `user_questions` row via `ask_user`,
/// or one picture request it stored via `ask_for_picture` (a request it was only answered with
/// was asked by an earlier run). Such a run ends without a repair and its unit waits.
pub(crate) async fn invocation_asked(db: &crate::WorkspaceDb, invocation_id: &str) -> bool {
    sqlx::query_scalar::<_, i64>(
        "SELECT EXISTS(SELECT 1 FROM user_questions WHERE invocation_id = ?1)
             OR EXISTS(SELECT 1 FROM picture_requests WHERE invocation_id = ?1)",
    )
    .bind(invocation_id)
    .fetch_one(db.pool())
    .await
    .unwrap_or(0)
        != 0
}

/// Prepares the attempt's effective tool grants and [`AgentInvocation`] (applying any repair prompt).
async fn prepare_attempt_invocation(
    store: &WorkspaceStore,
    plan: &InvocationPlan,
    backend: &dyn CliHarnessBackend,
    repair: Option<String>,
    trace: &Trace,
) -> (AgentInvocation, ToolGrantSet) {
    let consults = store
        .db()
        .count_consults(&plan.invocation_id)
        .await
        .unwrap_or(u32::MAX); // fail closed
    let mut grants = effective_tool_grants(plan.kind, &plan.grants);
    if !may_consult(&plan.budgets, consults) {
        grants.tools.retain(|tool| *tool != AgentToolName::AskAgent);
        grants.ask_agents.clear();
    }
    let mut invocation = plan.invocation.clone();
    invocation.permissions = effective_tool_permissions(plan.kind, &invocation.permissions);
    invocation.sub_agents = sent_sub_agents(
        plan.kind,
        invocation.sub_agents,
        backend.harness_capabilities().sub_agents,
    );
    if let Some(message) = repair {
        invocation.prompt = match trace.session_id.as_deref() {
            Some(conversation_id) => {
                invocation.resume_session_id = Some(conversation_id.to_owned());
                invocation.conversation = ConversationMode::Resume {
                    conversation_id: conversation_id.to_owned(),
                };
                message
            }
            None => format!("{}\n\n{message}", invocation.prompt),
        };
        let prompt = &invocation.prompt;
        invocation.stdin_prompt = invocation.stdin_prompt.as_ref().map(|_| prompt.clone());
    }
    (invocation, grants)
}

/// Maps the executed harness outcome, timeout, loop guard, turn cap, and ask-user state into
/// either the submitted output or a typed [`Failure`]. `silence` is the CLI's name and the
/// silent minutes after which the guard stops it, for the words of a silence stop.
async fn classify_attempt_outcome(
    store: &WorkspaceStore,
    req: &InvocationRequest,
    executed: ContractResult<HarnessOutcome>,
    (timed_out, silence): (bool, (&str, Option<u32>)),
    submitted: Option<SubmitOutputPayload>,
    trace: &mut Trace,
    cancel: &CancellationToken,
) -> Result<Option<SubmitOutputPayload>, Failure> {
    let (plan, budgets) = (&req.plan, &req.plan.budgets);
    trace.reset_at = match &executed {
        Ok(HarnessOutcome {
            quota_status: QuotaStatus::Exhausted { reset_unix_ms, .. },
            ..
        }) => reset_unix_ms.and_then(|r| i64::try_from(r).ok()),
        Ok(_) | Err(_) => None,
    };
    if invocation_asked(store.db(), &plan.invocation_id).await {
        trace.asked_clean_exit =
            matches!(&executed, Ok(HarnessOutcome { exit_code: 0, .. })) && !cancel.is_cancelled();
        return Err((
            Class::Cancelled,
            "Asked the person and stopped for the answers.".to_owned(),
        ));
    }
    if timed_out {
        let msg = format!(
            "Timed out after {} s: its CLI was stopped.",
            budgets.timeout_secs
        );
        Err((Class::Timeout, msg))
    } else if let Some(stuck) = &trace.stuck {
        let msg = match (stuck.reason, silence) {
            (StuckReason::RepeatedCalls, _) => {
                "It repeated the same tool calls without progress.".to_owned()
            }
            (StuckReason::Silence, (cli, Some(1))) => {
                format!("{cli} printed nothing for 1 minute, so it was stopped.")
            }
            (StuckReason::Silence, (cli, Some(n))) => {
                format!("{cli} printed nothing for {n} minutes, so it was stopped.")
            }
            (StuckReason::Silence, (cli, None)) => {
                format!("{cli} printed nothing for too long, so it was stopped.")
            }
        };
        Err((Class::Stuck, msg))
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

impl InvocationRunner {
    /// The attempts on the current target: the first and, when its output (or an asset
    /// worker's look) fails the check, one same-session repair.
    pub(super) async fn attempts(
        &self,
        store: &WorkspaceStore,
        req: &InvocationRequest,
        (contract, scope): (Option<&OutputContract>, Option<&AssetScope>),
        trace: &mut Trace,
        output: &mut Option<SubmitOutputPayload>,
        clock: Instant,
    ) -> Result<(), Failure> {
        let mut repair = None;
        // The check command inherits what the project's rules for checks pass, read now.
        let check_env = match req.check_command.as_deref().map(str::trim) {
            Some(cmd) if !cmd.is_empty() && contract.is_some() => {
                let check = EnvFor {
                    scope: EnvScope::Check,
                    agent_id: None,
                    keep_names: &[],
                    own_names: &[],
                    harness: None,
                    only: None,
                };
                Box::pin(self.process_env(store, check)).await?.passed
            }
            Some(_) | None => Vec::new(),
        };
        for attempt in [1, 2].into_iter().filter_map(NonZeroU32::new) {
            let fix = repair.take();
            let submitted = match self.attempt(store, req, contract, fix, trace, clock).await {
                Ok(submitted) => submitted,
                Err(err) => {
                    if invocation_asked(store.db(), &req.plan.invocation_id).await {
                        *output = None;
                        trace.records.clear();
                    }
                    return Err(err);
                }
            };
            if contract.is_none() && scope.is_none() {
                *output = submitted.or(output.take());
                break;
            }
            let checked = (submitted.as_ref(), check_env.as_slice());
            let (record, look) = final_check(req, (contract, scope), checked, attempt).await;
            *output = submitted.or(output.take());
            trace.asset_look = look;
            let decision = decide_repair(&record);
            trace.records.push(record);
            match decision {
                RepairDecision::Retry { message } => repair = Some(message),
                RepairDecision::Accept | RepairDecision::InvalidOutput { .. } => break,
            }
        }
        Ok(())
    }

    /// Which of the user's variables a process for `target` in `store`'s workspace inherits,
    /// under the project's rules read now. Boxed: it lives across the attempt's awaits.
    async fn process_env(
        &self,
        store: &WorkspaceStore,
        target: EnvFor<'_>,
    ) -> Result<Box<EnvAuditSummary>, Failure> {
        let (catalog, root) = (&self.environment.catalog, &store.paths().workspace_root);
        let registry = Some(self.harnesses.as_ref());
        let audit = workspace_process_env(catalog, registry, root, &target).await;
        audit
            .map(Box::new)
            .map_err(|msg| (Class::InternalError, msg))
    }

    /// Builds a [`ToolContext`] lazily only when the attempt issues a worker or coordinator ticket.
    async fn build_tool_context(
        &self,
        store: &WorkspaceStore,
        plan: &InvocationPlan,
        backend: &dyn CliHarnessBackend,
        invocation: &AgentInvocation,
        grants: ToolGrantSet,
        contract: Option<&OutputContract>,
    ) -> ToolContext {
        let provider = &plan.agent_snapshot.provider;
        let own = &plan.agent_snapshot.output_contract;
        // An asset worker hands its files in as for an asset contract: checked when it ends.
        let worker = plan.kind == InvocationKind::Work
            && plan.agent_snapshot.asset_worker.is_some()
            && own.kind() == OutputKind::Asset;
        let asset_worker = if let Some(config) = &plan.agent_snapshot.asset_worker {
            let catalog = match &self.data_dir {
                Some(dir) => crate::catalog_routes::read_catalog(dir).await.ok(),
                None => None,
            };
            let eff_model = invocation
                .model
                .as_deref()
                .unwrap_or(&plan.agent_snapshot.model);
            let supports_vision = crate::run_media::resolve_model_supports_vision(
                catalog.as_ref(),
                self.harnesses.as_ref(),
                provider,
                eff_model,
            );
            Some(crate::asset_tools::AssetWorkerTools {
                agent_id: plan.agent_id.clone(),
                config: config.clone(),
                makes_pictures: backend.harness_capabilities().asset_generation,
                supports_vision,
            })
        } else {
            None
        };
        ToolContext {
            invocation_id: plan.invocation_id.clone(),
            run_id: plan.run_id.clone(),
            node_id: plan.node_id.clone(),
            kind: plan.kind,
            session_id: plan.session_id.clone(),
            turn_id: plan.turn_id.clone(),
            card_id: plan.card_id.clone(),
            workspace_root: store.paths().workspace_root.clone(),
            working_dir: invocation.working_dir.clone(),
            asset_worker,
            grants,
            output_contract: (contract.cloned())
                .or_else(|| worker.then(|| own.clone()))
                .unwrap_or(OutputContract::Any),
        }
    }

    /// Plans the CLI command line, environment audit, and optional worker/coordinator tool ticket.
    async fn plan_attempt_command(
        &self,
        store: &WorkspaceStore,
        req: &InvocationRequest,
        backend: &dyn CliHarnessBackend,
        (invocation, grants): (&mut AgentInvocation, ToolGrantSet),
        (contract, ttl): (Option<&OutputContract>, Duration),
        trace: &mut Trace,
    ) -> Result<
        (
            ToolRunPlan,
            Option<RunTicket>,
            Option<Arc<CoordinatorScope>>,
            Box<EnvAuditSummary>,
        ),
        Failure,
    > {
        let plan = &req.plan;
        let provider = &plan.agent_snapshot.provider;
        // The CLI runs from where detection found it, never by its bare name from `PATH`; with
        // no detection at all, nothing runs.
        let detected = match &self.detection {
            Some(cache) => cache.binary(provider).await,
            None => None,
        };
        let Some(program) = detected else {
            let msg = format!(
                "{} is not installed on this computer. Install it, then refresh CLIs in Settings.",
                backend.display_name()
            );
            return Err((Class::ProviderNotSupported, msg));
        };
        // A chat reply declaring commands gets the coordinator's tool server and ticket; when
        // neither can be had it runs without commands, its prompt says so and so does the chat.
        let reply = req.coordinator.as_ref().filter(|r| !r.commands.is_empty());
        let (mut run, chat_ticket, scope, remaining_grants) = if let Some(reply) = reply {
            let same_session = plan.session_id.as_ref() == Some(&reply.session_id);
            let base = self.endpoint.base_url.trim_end_matches('/');
            let url = format!("{base}{}", crate::coordinator_tools::COORDINATOR_MCP_PATH);
            let planned_coord = same_session
                .then(|| plan_coordinator_run(backend, invocation, &url, &self.helper))
                .flatten();
            let coordinated = match planned_coord {
                Some(coord_run) => {
                    let ctx = self
                        .build_tool_context(store, plan, backend, invocation, grants, contract)
                        .await;
                    let at = trace.coordinator_changes;
                    self.issue_coordinated(coord_run, reply, ctx, ttl, at)
                        .ok_or_else(ToolGrantSet::default)
                }
                None => Err(grants),
            };
            match coordinated {
                Ok((run, ticket, scope)) => (run, Some(ticket), Some(scope), None),
                Err(grants) => {
                    let note = crate::coordinator_runner::NO_COMMANDS_THIS_REPLY;
                    invocation.system_prompt = format!("{}\n\n{note}", invocation.system_prompt);
                    if !std::mem::replace(&mut trace.commands_unreached, true) {
                        let id = &plan.invocation_id;
                        Box::pin(crate::coordinator_runner::note_no_commands(
                            store, reply, id,
                        ))
                        .await;
                    }
                    let run = plan_tool_run(
                        backend,
                        plan.kind,
                        invocation,
                        &grants,
                        &self.endpoint,
                        &self.helper,
                    );
                    (run, None, None, Some(grants))
                }
            }
        } else {
            let run = plan_tool_run(
                backend,
                plan.kind,
                invocation,
                &grants,
                &self.endpoint,
                &self.helper,
            );
            (run, None, None, Some(grants))
        };
        run.command_line.program = program.to_string_lossy().into_owned();
        // Only the names the run environment filter passes reach the CLI; the run's own
        // variables (ids, scratch folder, tool server and ticket) are set after them. Kept: the
        // agent's own names and those the MCP servers wired into its work declare.
        let work = matches!(plan.kind, InvocationKind::Work);
        let servers = work
            .then_some(&invocation.mcp_servers)
            .into_iter()
            .flatten();
        // A plugin's server also lists the OS basics: those meet the project's rules instead.
        let keep: Vec<String> = (servers.flat_map(|server| &server.env_names))
            .filter(|name| !flow_harnesses::is_os_baseline_env(name))
            .cloned()
            .collect();
        let agent = EnvFor {
            scope: EnvScope::Agent,
            agent_id: Some(&plan.agent_id),
            keep_names: &keep,
            own_names: plan.agent_snapshot.env_names.as_deref().unwrap_or_default(),
            harness: Some(provider),
            only: None,
        };
        let env_audit = Box::pin(self.process_env(store, agent)).await?;
        run.command_line.env.inherit_only = Some(env_audit.passed.clone());
        // A ticket only when the run has a tool it could call with it: a granted one, or a
        // plugin's through the helper. A chat reply has the coordinator's ticket or none.
        let kind = crate::tool_service::run_kind(plan.kind);
        // A CLI without MCP reaches the plugins on for it through the helper, with this ticket.
        let plugins = !backend.harness_capabilities().mcp
            && (self.tools.plugin_offers).has_offers(&plan.run_id, &plan.node_id, kind);
        let has_tools = !run.grants.tools.is_empty() || plugins;
        let worker = has_tools && req.coordinator.is_none();
        let ticket = match (chat_ticket, worker, remaining_grants) {
            (Some(t), _, _) => Some(t),
            (None, true, Some(grants)) => {
                let ctx = self
                    .build_tool_context(store, plan, backend, invocation, grants, contract)
                    .await;
                Some(self.tools.issue(ctx, ttl))
            }
            (None, _, _) => None,
        };
        Ok((run, ticket, scope, env_audit))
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
            let msg = format!(
                "Timed out after {} s: no time was left for another try.",
                budgets.timeout_secs
            );
            return Err((Class::Timeout, msg));
        };
        let provider = &plan.agent_snapshot.provider;
        let Some(backend) = self.harnesses.get(provider) else {
            let msg = format!("No harness '{provider}' is registered.");
            return Err((Class::ProviderNotSupported, msg));
        };
        let (mut invocation, grants) =
            prepare_attempt_invocation(store, plan, backend.as_ref(), repair, trace).await;
        let ttl = remaining.saturating_add(TICKET_GRACE);
        let (run, ticket, scope, env_audit) = self
            .plan_attempt_command(
                store,
                req,
                backend.as_ref(),
                (&mut invocation, grants),
                (contract, ttl),
                trace,
            )
            .await?;

        let logs = store.paths().run_logs_dir(&plan.run_id);
        let hex = blake3::hash(plan.invocation_id.as_bytes()).to_hex();
        let log_name = format!("{}.{}.log", &hex[..16], trace.records.len() + 1);
        (trace.turns, trace.turns_exceeded, trace.stuck) = (0, false, None);
        trace.attempt_usage_from = trace.usage.len();
        let snap = &plan.agent_snapshot;
        trace.attempt_starts.push(AttemptStart {
            from: trace.usage.len(),
            harness: snap.provider.clone(),
            model: snap.model.clone(),
            cli_says: None,
            billing_variable: !env_audit.billing_passed.is_empty(),
        });
        let watch = self.watch(store, plan, backend.as_ref(), clock).await;
        let stops_after = (watch.guard_settings.as_ref()).map(|s| s.stall_stop_minutes.get());
        let cancel = req.cancel.child_token();
        let (log_tx, log_rx) = mpsc::channel(256);
        let model = invocation
            .model
            .take()
            .unwrap_or_else(|| plan.agent_snapshot.model.clone());
        let declared_accounting = self.harnesses.sub_agent_token_accounting(provider);
        let consumer = tokio::spawn(consume(
            log_rx,
            Arc::clone(&backend),
            budgets.max_turns,
            cancel.clone(),
            (model, declared_accounting),
            (std::mem::take(trace), watch),
        ));
        let log_file = match logs {
            Some(dir) => dir.join(log_name),
            None => invocation.scratch_dir.join(log_name),
        };
        let harness_req = HarnessRequest {
            run_id: plan.run_id.clone(),
            node_id: plan.node_id.clone(),
            iteration: plan.iteration,
            harness_id: Some(provider.clone()),
            command_line: run.command_line,
            output_globs: Vec::new(),
            workdir: invocation.working_dir,
            scratch_dir: invocation.scratch_dir,
            log_file,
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
        trace.env_audit = Some(*env_audit);
        if let Some(scope) = scope {
            trace.coordinator_changes = scope.changes_made();
        }
        let silence = (backend.display_name(), stops_after);
        let ended = (timed_out, silence);
        classify_attempt_outcome(store, req, executed, ended, submitted, trace, &cancel).await
    }

    /// Issues a coordinator ticket for an already-planned coordinator run whose session has
    /// already been verified against the plan.
    fn issue_coordinated(
        &self,
        run: ToolRunPlan,
        reply: &CoordinatorReply,
        ctx: ToolContext,
        ttl: Duration,
        changes: u32,
    ) -> Option<(ToolRunPlan, RunTicket, Arc<CoordinatorScope>)> {
        let scope = CoordinatorScope::new(
            reply.session_id.clone(),
            reply.chat.clone(),
            reply.commands.clone(),
            changes,
        );
        let ticket = self.tools.issue_coordinator(ctx, scope, ttl)?;
        let Some((_, scope)) = self.tools.coordinator_context(ticket.expose()) else {
            self.tools.revoke(&ticket);
            return None;
        };
        Some((run, ticket, scope))
    }

    /// The guard of one attempt, from the agent's loop guard and the app's stall settings.
    async fn watch(
        &self,
        store: &WorkspaceStore,
        plan: &InvocationPlan,
        backend: &dyn CliHarnessBackend,
        clock: Instant,
    ) -> Watch {
        let app = app_settings(self.data_dir.as_deref()).await;
        let config = plan.agent_snapshot.loop_guard.unwrap_or_default();
        let polling =
            (self.harnesses.descriptor(&backend.harness_id())).map_or_default(|d| d.polling_tools);
        let caps = backend.harness_capabilities();
        let settings = LoopGuardSettings::new(&config, &app, polling, &caps);
        let (live_tx, live) = mpsc::channel(LIVE_INPUT_SLOTS);
        self.tools.attach_live(&plan.invocation_id, &live_tx);
        Watch {
            tracker: LoopGuardTracker::new(settings.clone(), 0),
            guard_settings: Some(settings),
            db: store.db().clone(),
            assets_dir: store.paths().assets.clone(),
            events: Arc::clone(store.db().event_store()),
            plan: (
                plan.run_id.clone(),
                plan.node_id.clone(),
                plan.invocation_id.clone(),
                plan.session_id.clone(),
            ),
            scope: (plan.turn_id.clone(), plan.card_id.clone()),
            started: Instant::now(),
            last: None,
            budgets: (plan.budgets.clone(), clock),
            checks: plan.expected_output.is_some(),
            live,
            plans: self.holds.clone(),
        }
    }
}
