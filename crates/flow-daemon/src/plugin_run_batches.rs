#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! A plugin's run batches (D-093, `docs/PLUGINS.md` §7.4, §7.5): asked for in an action, shown
//! with the host's preflight, confirmed by the user against the hash of the figures shown, then
//! run one after the other as ordinary trial runs of the project, each marked with its plugin,
//! batch and key. The plugin's host listener hears of the confirmation, of each run's end and of
//! the batch's end, and may add the follow-up runs it reserved.
//!
//! A batch is a row of the host's own tables (`plugin_host_db`). While it is open the host keeps
//! it in memory too ([`LiveBatch`]): that holds the plugin, so it cannot be uninstalled, and
//! carries the cancel that the user's cancel, Emergency Stop and the plugin's own cancel use. A
//! batch a stopped daemon left open is ended `app_stopped` at the next start.

use std::{
    collections::{BTreeMap, HashMap},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use axum::{
    Json, Router,
    extract::{
        Path as AxumPath, Query, State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    response::{IntoResponse, Response},
    routing::{get, post},
};
use flow_contracts::{
    AgentId, AgentProfile, AgentRuntimeConfig, AgentUiMetadata, ComposedPromptBundle,
    ConfirmPluginRunBatchRequest, ContractResult, EmergencyStopCounts, FlowValue, HarnessId,
    NodeKind, PLUGIN_RUN_BATCH_MAX_RUNS, PLUGIN_RUN_CONFIRM_TIMEOUT_SECS,
    PLUGIN_RUN_INPUT_MAX_BYTES, PLUGIN_RUN_OUTPUT_MAX_BYTES, PluginHostEvent, PluginHostGrant,
    PluginHostProjectRequest, PluginHostRefusal, PluginId, PluginRunAddRequest,
    PluginRunBatchEvent, PluginRunBatchId, PluginRunBatchRequest, PluginRunBatchStatus,
    PluginRunBatchView, PluginRunBatchesQuery, PluginRunBatchesResponse, PluginRunInputPart,
    PluginRunOutput, PluginRunRef, PluginRunReservation, PluginRunSpec, PluginRunState,
    PluginRunStopReason, PluginRunTools, PluginRunView, PortId, QuotaStatus, RunId, RunStatus,
    TokenUsage, TrialRunView, now_utc_ms, ports, session_runtime::LimitHoldReason,
    traits::EmergencyStopHook,
};
use flow_engine::{
    HarnessCatalogView, TRIAL_AGENT_NODE_ID,
    agent_binding::ensure_prompt_input_placeholder,
    estimate_cost_usd, estimate_token_count, merge_harness_catalog,
    plugin_host_rules::{
        HostTicketCall, PlannedReservation, PlannedRun, PreflightHead, agent_at_node,
        apply_run_tools, average_usage, compute_preflight, estimate_run_tokens, is_host_key,
        is_unsafe_cli_id, keeps_write_tools, limit_reached, take_follow_ups, text_hash,
    },
    render_agent_main_prompt,
};
use sqlx::Row;
use tokio::{
    sync::{broadcast, watch},
    time::Instant,
};
use tokio_util::sync::CancellationToken;

use crate::{
    catalog_routes::read_catalog,
    error::Spec002ApiError,
    plugin_context::PluginHold,
    plugin_host_api::{
        HostCtx, failed, first_secret, host_refused, invalid, lock, on_with_grants, project_ctx,
        secret_in,
    },
    plugin_host_db::{StoredBatch, is_open},
    plugin_host_routes::{PluginScope, call_host_listener, effective_for, scope_agent},
    routes::AppState,
    run_manager::RunLaunch,
    workspace_stores::{WorkspaceLookup, WorkspaceStore},
};

type Refused<T> = Result<T, PluginHostRefusal>;

const TICK: Duration = Duration::from_millis(100);
/// How many past invocations of an agent its estimate reads.
const PAST_RUNS: i64 = 20;
/// How long a cancel of a running batch waits for its run to end before it answers.
const CANCEL_WAIT: Duration = Duration::from_secs(10);
const TITLE_MAX_CHARS: usize = 200;

/// An open batch, in memory: what stops it and what it holds.
pub(crate) struct LiveBatch {
    ctx: HostCtx,
    cancel: CancellationToken,
    /// Why it was cancelled (first reason wins).
    stop: Mutex<Option<PluginRunStopReason>>,
    /// Set once the user confirmed it: only a confirmed batch has runs to stop.
    confirmed: AtomicBool,
    /// Held across every read-modify-write of its rows.
    write: tokio::sync::Mutex<()>,
    feed: broadcast::Sender<PluginRunBatchEvent>,
    ended: watch::Sender<bool>,
    /// The plugin, held until the batch ends: no uninstall while a batch is open.
    _hold: PluginHold,
}

impl LiveBatch {
    fn stop_with(&self, reason: PluginRunStopReason) {
        lock(&self.stop).get_or_insert(reason);
        self.cancel.cancel();
    }

    fn stop_reason(&self) -> PluginRunStopReason {
        lock(&self.stop)
            .clone()
            .unwrap_or(PluginRunStopReason::UserStopped)
    }

    fn changed(&self, view: &PluginRunBatchView) {
        drop(self.feed.send(PluginRunBatchEvent::Changed {
            batch: Box::new(view.clone()),
        }));
    }
}

/// Who cancels a batch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Canceller {
    User,
    Plugin,
}

// ── Reading and writing a batch ─────────────────────────────────────────────────────────────

fn live_of(st: &AppState, ctx: &HostCtx, id: &PluginRunBatchId) -> Option<Arc<LiveBatch>> {
    let batches = lock(&st.plugin_host.batches);
    batches
        .get(id)
        .filter(|b| b.ctx.plugin_id == ctx.plugin_id && b.ctx.project_id == ctx.project_id)
        .cloned()
}

fn forget(st: &AppState, id: &PluginRunBatchId) {
    lock(&st.plugin_host.batches).remove(id);
}

/// The project's store as a read sees it (never opened to write); `None` when it has none yet.
async fn read_store(st: &AppState, ctx: &HostCtx) -> Refused<Option<Arc<WorkspaceStore>>> {
    match st.workspaces.lookup(&ctx.root).await {
        Ok(WorkspaceLookup::Open(store)) => Ok(Some(store)),
        Ok(
            WorkspaceLookup::Uninitialized(_)
            | WorkspaceLookup::Outdated(_)
            | WorkspaceLookup::Unavailable(_),
        ) => Ok(None),
        Err(err) => Err(failed("project", err)),
    }
}

async fn write_store(st: &AppState, ctx: &HostCtx) -> Refused<Arc<WorkspaceStore>> {
    st.workspaces
        .open(&ctx.root)
        .await
        .map_err(|e| failed("project", e))
}

/// The batch of `ctx`'s plugin in its project, as stored.
async fn stored(st: &AppState, ctx: &HostCtx, id: &PluginRunBatchId) -> Refused<StoredBatch> {
    let store = read_store(st, ctx)
        .await?
        .ok_or(PluginHostRefusal::UnknownBatch)?;
    let found = store.db().plugin_batch(&ctx.plugin_id, id).await;
    let found = found.map_err(|e| failed("batch_id", e))?;
    found
        .filter(|b| b.project_id == ctx.project_id)
        .ok_or(PluginHostRefusal::UnknownBatch)
}

async fn save(
    st: &AppState,
    ctx: &HostCtx,
    view: &PluginRunBatchView,
    new_specs: &[PluginRunSpec],
) -> Refused<()> {
    let store = write_store(st, ctx).await?;
    let saved = store
        .db()
        .save_plugin_batch(&ctx.project_id, view, new_specs)
        .await;
    saved.map_err(|e| failed("batch", e))
}

/// Reads, changes and writes `live`'s batch under its write lock, and tells the stream.
async fn update(
    st: &AppState,
    live: &LiveBatch,
    id: &PluginRunBatchId,
    change: impl FnOnce(&mut PluginRunBatchView),
) -> Refused<PluginRunBatchView> {
    let _w = live.write.lock().await;
    let mut view = stored(st, &live.ctx, id).await?.view;
    change(&mut view);
    save(st, &live.ctx, &view, &[]).await?;
    live.changed(&view);
    Ok(view)
}

fn run_mut<'v>(view: &'v mut PluginRunBatchView, key: &str) -> Option<&'v mut PluginRunView> {
    view.runs.iter_mut().find(|r| r.key == key)
}

/// Ends `view`: its status, its end time, and every run that did not end skipped with `skip`.
fn end_view(
    view: &mut PluginRunBatchView,
    status: PluginRunBatchStatus,
    skip: Option<&PluginRunStopReason>,
) {
    view.status = status;
    view.ended_at_utc_ms = Some(now_utc_ms());
    let Some(reason) = skip else { return };
    for run in &mut view.runs {
        if matches!(run.state, PluginRunState::Queued | PluginRunState::Running) {
            run.state = PluginRunState::Skipped {
                reason: reason.clone(),
            };
        }
    }
}

/// Ends a batch here (no run of it is going): writes it, lets go of it, and tells the listener.
async fn end_here(
    st: &AppState,
    live: &Arc<LiveBatch>,
    mut view: PluginRunBatchView,
    status: PluginRunBatchStatus,
    skip: Option<&PluginRunStopReason>,
) -> Refused<PluginRunBatchView> {
    end_view(&mut view, status, skip);
    save(st, &live.ctx, &view, &[]).await?;
    live.changed(&view);
    forget(st, &view.batch_id);
    live.ended.send_replace(true);
    let (st, ctx, ended) = (st.clone(), live.ctx.clone(), view.clone());
    tokio::spawn(async move {
        let event = PluginHostEvent::BatchEnded { batch: ended };
        if let Err(err) = call_host_listener(&st, &ctx, HostTicketCall::Settled, &event).await {
            tracing::info!(plugin = %ctx.plugin_id, error = %err, "the host listener failed");
        }
    });
    Ok(view)
}

// ── Planning ────────────────────────────────────────────────────────────────────────────────

/// What a run starts with: the agent as this run runs it.
struct Prepared {
    agent: AgentProfile,
}

/// Each CLI's model catalog: its descriptor's models with the user's saved catalog over them.
async fn catalogs(st: &AppState) -> Refused<BTreeMap<HarnessId, HarnessCatalogView>> {
    let saved = read_catalog(&st.data_dir)
        .await
        .map_err(|e| failed("catalog", e.0.detail))?;
    Ok((st.harness_registry.descriptors().into_iter())
        .map(|d| {
            let entry = saved.harnesses.get(&d.harness_id);
            let default = entry
                .and_then(|e| e.default_model.clone())
                .or(d.default_model);
            let models = merge_harness_catalog(&d.models, entry);
            (d.harness_id, HarnessCatalogView::new(models, default))
        })
        .collect())
}

/// Whether `model` is a model of `harness`'s catalog (any model when the catalog lists none).
fn model_listed(
    catalogs: &BTreeMap<HarnessId, HarnessCatalogView>,
    harness: &HarnessId,
    model: &str,
) -> bool {
    let Some(catalog) = catalogs.get(harness) else {
        return true;
    };
    let mut active = catalog.entries.iter().filter(|e| e.removed != Some(true));
    catalog.entries.is_empty() || active.any(|e| e.model.id == model)
}

/// The CLI and model (`None` for the CLI's default) an agent runs on.
fn cli_of(agent: &AgentProfile) -> Option<(&HarnessId, Option<&str>)> {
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

/// The active plan label per CLI from the user's plan prices (latest entry effective on or
/// before today).
async fn plan_labels(st: &AppState) -> BTreeMap<HarnessId, String> {
    let Ok(settings) = crate::settings::read_user_settings(&st.data_dir).await else {
        return BTreeMap::new();
    };
    let today = flow_engine::pricing::price_date_of(now_utc_ms());
    let prices = settings.plan_prices.unwrap_or_default();
    let mut best: BTreeMap<HarnessId, (flow_contracts::PriceDate, String)> = BTreeMap::new();
    for p in prices {
        if today.is_some_and(|d| p.effective_from > d) || p.plan_name.trim().is_empty() {
            continue;
        }
        let newer = best
            .get(&p.harness_id)
            .is_none_or(|(date, _)| p.effective_from >= *date);
        if newer {
            best.insert(p.harness_id, (p.effective_from, p.plan_name));
        }
    }
    best.into_iter().map(|(h, (_, name))| (h, name)).collect()
}

/// Plans runs and reservations against the definitions, the catalog and the project's records as
/// they are now.
struct Planner<'a> {
    st: &'a AppState,
    ctx: &'a HostCtx,
    catalogs: BTreeMap<HarnessId, HarnessCatalogView>,
    plans: BTreeMap<HarnessId, String>,
    store: Option<Arc<WorkspaceStore>>,
    past: HashMap<AgentId, Vec<TokenUsage>>,
}

impl<'a> Planner<'a> {
    async fn new(st: &'a AppState, ctx: &'a HostCtx) -> Refused<Self> {
        Ok(Self {
            st,
            ctx,
            catalogs: catalogs(st).await?,
            plans: plan_labels(st).await,
            store: read_store(st, ctx).await?,
            past: HashMap::new(),
        })
    }

    /// How many past invocations the estimates were read from.
    fn past_count(&self) -> Option<u32> {
        let n: usize = self.past.values().map(Vec::len).sum();
        u32::try_from(n).ok().filter(|n| *n > 0)
    }

    async fn past_of(&mut self, agent: &AgentId) -> Option<TokenUsage> {
        if !self.past.contains_key(agent) {
            let mut found = Vec::new();
            if let Some(store) = &self.store {
                let rows = sqlx::query(
                    "SELECT input_tokens, output_tokens FROM invocations WHERE agent_id = ?1 \
                     AND succeeded = 1 AND is_demo = 0 ORDER BY started_at_utc_ms DESC LIMIT ?2",
                )
                .bind(agent.as_str())
                .bind(PAST_RUNS)
                .fetch_all(store.db().pool())
                .await
                .unwrap_or_default();
                let tokens = |v: i64| u64::try_from(v).unwrap_or(0);
                for r in rows {
                    let (input, output): (i64, i64) = (
                        r.try_get(0).unwrap_or_default(),
                        r.try_get(1).unwrap_or_default(),
                    );
                    found.push(TokenUsage {
                        input_tokens: tokens(input),
                        output_tokens: tokens(output),
                    });
                }
            }
            self.past.insert(agent.clone(), found);
        }
        self.past.get(agent).and_then(|p| average_usage(p))
    }

    /// The agent `id` as it runs here (at `node` of a flow when named): a global agent or the
    /// project's own, a CLI agent, of a plugin that is on when a plugin brought it.
    async fn agent(
        &self,
        id: &AgentId,
        node: Option<&flow_contracts::PluginRunFlowNode>,
        field: &str,
    ) -> Refused<AgentProfile> {
        let not_runnable = || PluginHostRefusal::AgentNotRunnable {
            agent_id: id.clone(),
        };
        let saved = scope_agent(self.st, &self.ctx.project_id, &self.ctx.root, id)
            .await
            .map_err(|_| not_runnable())?;
        let Some((harness, _)) = cli_of(&saved) else {
            return Err(not_runnable());
        };
        if !(self.st.harness_registry.descriptors().iter()).any(|d| &d.harness_id == harness) {
            return Err(not_runnable());
        }
        let source = saved
            .ui_meta
            .as_ref()
            .and_then(|m| m.source_plugin_id.as_ref());
        if let Some(plugin) = source {
            let scope = PluginScope::Project(&self.ctx.root);
            if effective_for(&self.st.data_dir, scope, plugin.as_str())
                .await
                .is_none()
            {
                return Err(not_runnable());
            }
        }
        let Some(node) = node else {
            return Ok(saved);
        };
        let at = format!("{field}.flow_node");
        let flow = self.st.db.get_flow(&node.flow_id).await;
        let flow = flow.map_err(|e| failed(&at, e))?;
        let flow = flow.ok_or_else(|| invalid(&at, format!("No flow '{}'.", node.flow_id)))?;
        let found = flow.nodes.into_iter().find(|n| n.id == node.node_id);
        match found.map(|n| n.kind) {
            Some(NodeKind::Agent {
                agent_id: Some(agent_id),
                overrides,
                ..
            }) if &agent_id == id => Ok(agent_at_node(&saved, overrides.as_ref())),
            Some(_) | None => Err(invalid(
                at,
                format!(
                    "The flow has no agent node '{}' of this agent.",
                    node.node_id
                ),
            )),
        }
    }

    /// `agent` with a model of its CLI: refused when the id is unsafe or not in the catalog.
    fn set_model(&self, agent: &mut AgentProfile, model: &str, field: &str) -> Refused<()> {
        let AgentRuntimeConfig::CliHarness {
            provider, model: m, ..
        } = &mut agent.runtime
        else {
            return Ok(());
        };
        if is_unsafe_cli_id(model) {
            return Err(invalid(
                field,
                "A model id may not start with '-' or hold spaces.",
            ));
        }
        if !model_listed(&self.catalogs, provider, model) {
            return Err(invalid(
                field,
                format!("'{model}' is not a model of {provider}."),
            ));
        }
        model.clone_into(m);
        Ok(())
    }

    fn cost(&self, agent: &AgentProfile, usage: TokenUsage) -> Option<f64> {
        cli_of(agent).and_then(|(h, m)| estimate_cost_usd(&self.catalogs, h, m, usage))
    }

    /// The recorded input of a past invocation of this project.
    async fn recorded(&self, id: &str) -> Option<String> {
        let store = self.store.as_ref()?;
        let sql = "SELECT prompt_parts_json FROM invocations WHERE id = ?1";
        let row: Option<(Option<String>,)> = sqlx::query_as(sql)
            .bind(id)
            .fetch_optional(store.db().pool())
            .await
            .ok()?;
        let prompt: Option<ComposedPromptBundle> =
            row?.0.and_then(|p| serde_json::from_str(&p).ok());
        let parts = prompt?.main_parts;
        let text: Vec<String> = parts.into_iter().map(|p| p.content).collect();
        Some(text.join("\n\n"))
    }

    /// The record of a session of this project, as the host writes it for an agent.
    async fn session(&self, id: &flow_contracts::SessionId) -> Option<String> {
        let store = self.store.as_ref()?;
        store.db().get_session(id, None).await.ok()??;
        let (root, text) = crate::session_summary_routes::session_record(self.st, id)
            .await
            .ok()?;
        crate::plugin_host_api::same_folder(&root, &self.ctx.root).then_some(text)
    }

    /// The input of `spec`, its parts filled in: the outputs of earlier runs from `outputs`
    /// (`None` while planning, when they do not exist yet). With the text of each part for the
    /// hash in order.
    async fn input(
        &self,
        spec: &PluginRunSpec,
        field: &str,
        earlier: &[&str],
        outputs: Option<&BTreeMap<String, String>>,
    ) -> Refused<(String, String)> {
        let (mut text, mut hashed) = (Vec::new(), Vec::new());
        for (j, part) in spec.input.iter().enumerate() {
            let at = format!("{field}.input[{j}]");
            match part {
                PluginRunInputPart::Text { text: t } => {
                    hashed.push(format!("text:{}", text_hash(t)));
                    text.push(t.clone());
                }
                PluginRunInputPart::RecordedInvocation { invocation_id } => {
                    let Some(t) = self.recorded(invocation_id).await else {
                        let reason = format!("No recorded invocation '{invocation_id}' here.");
                        return Err(invalid(format!("{at}.invocation_id"), reason));
                    };
                    hashed.push(format!("invocation:{invocation_id}:{}", text_hash(&t)));
                    text.push(t);
                }
                PluginRunInputPart::SessionRecord { session_id } => {
                    let Some(t) = self.session(session_id).await else {
                        let reason = format!("No session '{session_id}' in this project.");
                        return Err(invalid(format!("{at}.session_id"), reason));
                    };
                    hashed.push(format!("session:{session_id}:{}", text_hash(&t)));
                    text.push(t);
                }
                PluginRunInputPart::RunOutput { key } => {
                    if !earlier.contains(&key.as_str()) {
                        let reason = format!("No earlier run '{key}' in this batch.");
                        return Err(invalid(format!("{at}.key"), reason));
                    }
                    hashed.push(format!("run_output:{key}"));
                    if let Some(outputs) = outputs {
                        let Some(out) = outputs.get(key) else {
                            let reason = format!("Run '{key}' has no output to read.");
                            return Err(invalid(format!("{at}.key"), reason));
                        };
                        text.push(out.clone());
                    }
                }
            }
        }
        let text = text.join("\n\n");
        if text.len() > PLUGIN_RUN_INPUT_MAX_BYTES {
            return Err(invalid(
                format!("{field}.input"),
                "A run's input is at most 1 MiB.",
            ));
        }
        Ok((text, hashed.join("\n")))
    }

    /// One run as it would run now, and what it starts with.
    async fn run(
        &mut self,
        spec: &PluginRunSpec,
        field: &str,
        earlier: &[&str],
        outputs: Option<&BTreeMap<String, String>>,
    ) -> Refused<(PlannedRun, Prepared, String)> {
        if !is_host_key(&spec.key) {
            let reason = "A key is 1 to 64 of A-Z a-z 0-9 . _ - : /";
            return Err(invalid(format!("{field}.key"), reason));
        }
        let mut agent = self
            .agent(&spec.agent_id, spec.flow_node.as_ref(), field)
            .await?;
        if let Some(model) = &spec.model {
            self.set_model(&mut agent, model, &format!("{field}.model"))?;
        }
        let mut replaced = Vec::new();
        if let AgentRuntimeConfig::CliHarness {
            effort,
            system_prompt,
            main_prompt,
            ..
        } = &mut agent.runtime
        {
            if let Some(e) = &spec.effort {
                if is_unsafe_cli_id(e.as_str()) {
                    let reason = "An effort id may not start with '-' or hold spaces.";
                    return Err(invalid(format!("{field}.effort"), reason));
                }
                *effort = Some(e.clone());
            }
            if let Some(p) = &spec.system_prompt {
                replaced.push(format!("system:{}", text_hash(p)));
                p.clone_into(system_prompt);
            }
            if let Some(p) = &spec.main_prompt {
                replaced.push(format!("main:{}", text_hash(p)));
                p.clone_into(main_prompt);
            }
        }
        apply_run_tools(&mut agent, spec.tools, false);
        // No CLI turns reading off for the host yet: `none` keeps reading, and the preflight says so.
        let enforced = match spec.tools {
            PluginRunTools::None => PluginRunTools::ReadOnly,
            PluginRunTools::Agent | PluginRunTools::ReadOnly => spec.tools,
        };
        if let Some(overrides) = &spec.plugins {
            for (plugin, ov) in overrides {
                let scope = PluginScope::Project(&self.ctx.root);
                let on = effective_for(&self.st.data_dir, scope, plugin.as_str()).await;
                if ov.enabled == Some(true) && on.is_none() {
                    let reason = "A run can turn on only a plugin that is on for the project.";
                    return Err(invalid(format!("{field}.plugins.{plugin}"), reason));
                }
            }
            let meta = agent.ui_meta.get_or_insert_with(AgentUiMetadata::default);
            let merged = meta.plugins.get_or_insert_with(BTreeMap::new);
            merged.extend(overrides.iter().map(|(k, v)| (k.clone(), v.clone())));
        }
        let (input, input_hash) = self.input(spec, field, earlier, outputs).await?;
        let (harness, model, effort, prompts) = match &agent.runtime {
            AgentRuntimeConfig::CliHarness {
                provider,
                model,
                effort,
                system_prompt,
                main_prompt,
                ..
            } => (
                provider.clone(),
                Some(model.clone()).filter(|m| !m.trim().is_empty()),
                effort.as_ref().map(|e| e.as_str().to_owned()),
                format!("{system_prompt}\n{main_prompt}"),
            ),
            AgentRuntimeConfig::CustomProgram { .. } => {
                return Err(PluginHostRefusal::AgentNotRunnable {
                    agent_id: spec.agent_id.clone(),
                });
            }
        };
        let words = u64::try_from(estimate_token_count(&format!("{prompts}\n{input}")));
        let past = self.past_of(&spec.agent_id).await;
        let estimate = estimate_run_tokens(words.unwrap_or(u64::MAX), past);
        let plan_label = self.plans.get(&harness).cloned();
        let planned = PlannedRun {
            key: spec.key.clone(),
            agent_id: spec.agent_id.clone(),
            harness_id: harness,
            plan_label,
            model,
            effort,
            tools_asked: spec.tools,
            tools_enforced: enforced,
            flow_node: spec.flow_node.clone(),
            input_hash: text_hash(&input_hash),
            replaced_prompt_hashes: replaced,
            plugin_changes: serde_json::to_string(&spec.plugins).unwrap_or_default(),
            write_tools: keeps_write_tools(&agent),
            reads_records: spec.input.iter().any(PluginRunInputPart::reads_records),
            estimate,
            estimated_cost_usd: self.cost(&agent, estimate),
        };
        Ok((planned, Prepared { agent }, input))
    }

    /// Every run of `specs` in order, each reading only the runs before it (and `before`).
    async fn runs(
        &mut self,
        specs: &[PluginRunSpec],
        before: &[&str],
        field: &str,
    ) -> Refused<Vec<PlannedRun>> {
        let mut earlier: Vec<&str> = before.to_vec();
        let mut planned = Vec::with_capacity(specs.len());
        for (i, spec) in specs.iter().enumerate() {
            let at = format!("{field}[{i}]");
            if earlier.contains(&spec.key.as_str()) {
                return Err(invalid(format!("{at}.key"), "Each run's key is its own."));
            }
            planned.push(self.run(spec, &at, &earlier, None).await?.0);
            earlier.push(spec.key.as_str());
        }
        Ok(planned)
    }

    async fn reservations(
        &mut self,
        list: &[PluginRunReservation],
    ) -> Refused<Vec<PlannedReservation>> {
        let mut out = Vec::with_capacity(list.len());
        for (i, r) in list.iter().enumerate() {
            let field = format!("follow_ups[{i}]");
            if r.runs == 0 {
                return Err(invalid(
                    format!("{field}.runs"),
                    "A reservation holds a run at least.",
                ));
            }
            let mut agent = self
                .agent(&r.agent_id, r.flow_node.as_ref(), &field)
                .await?;
            if let Some(model) = &r.model {
                self.set_model(&mut agent, model, &format!("{field}.model"))?;
            }
            apply_run_tools(&mut agent, r.tools, false);
            let Some((harness, _)) = cli_of(&agent) else {
                return Err(PluginHostRefusal::AgentNotRunnable {
                    agent_id: r.agent_id.clone(),
                });
            };
            let harness = harness.clone();
            let past = self.past_of(&r.agent_id).await;
            let estimate = estimate_run_tokens(0, past);
            let plan_label = self.plans.get(&harness).cloned();
            out.push(PlannedReservation {
                reservation: r.clone(),
                harness_id: harness,
                plan_label,
                write_tools: keeps_write_tools(&agent),
                estimate_per_run: estimate,
                cost_per_run: self.cost(&agent, estimate),
            });
        }
        Ok(out)
    }
}

/// The texts a plugin sent, scanned for credentials, and its title and group checked.
fn check_texts(
    title: Option<&str>,
    group: Option<&str>,
    runs: &[PluginRunSpec],
    follow_ups: &[PluginRunReservation],
    field: &str,
) -> Refused<()> {
    if let Some(title) = title {
        if title.trim().is_empty() || title.chars().count() > TITLE_MAX_CHARS {
            return Err(invalid("title", "A title is 1 to 200 characters."));
        }
        secret_in("title", title)?;
    }
    if let Some(group) = group
        && !is_host_key(group)
    {
        return Err(invalid(
            "group",
            "A group is 1 to 64 of A-Z a-z 0-9 . _ - : /",
        ));
    }
    for (i, run) in runs.iter().enumerate() {
        let at = format!("{field}[{i}]");
        let texts = [
            ("label", run.label.as_deref()),
            ("system_prompt", run.system_prompt.as_deref()),
            ("main_prompt", run.main_prompt.as_deref()),
        ];
        for (name, text) in texts {
            if let Some(text) = text {
                secret_in(&format!("{at}.{name}"), text)?;
            }
        }
        for (j, part) in run.input.iter().enumerate() {
            if let PluginRunInputPart::Text { text } = part {
                secret_in(&format!("{at}.input[{j}].text"), text)?;
            }
        }
        if let Some(plugins) = &run.plugins {
            let value = serde_json::to_value(plugins).unwrap_or_default();
            if let Some((f, pattern_id)) = first_secret(&format!("{at}.plugins"), &value) {
                return Err(PluginHostRefusal::SecretFound {
                    field: f,
                    pattern_id,
                });
            }
        }
    }
    for (i, r) in follow_ups.iter().enumerate() {
        if let Some(label) = &r.label {
            secret_in(&format!("follow_ups[{i}].label"), label)?;
        }
    }
    Ok(())
}

fn queued(spec: &PluginRunSpec, planned: &PlannedRun) -> PluginRunView {
    PluginRunView {
        key: spec.key.clone(),
        label: spec.label.clone(),
        agent_id: spec.agent_id.clone(),
        harness_id: Some(planned.harness_id.clone()),
        model: planned.model.clone(),
        state: PluginRunState::Queued,
        run_id: None,
        starts: 0,
        output_check: None,
        duration_ms: None,
        usage: None,
        estimated_cost_usd: None,
        finished_at_utc_ms: None,
    }
}

fn reads_records(runs: &[PluginRunSpec]) -> bool {
    (runs.iter()).any(|r| r.input.iter().any(PluginRunInputPart::reads_records))
}

// ── The plugin's calls ──────────────────────────────────────────────────────────────────────

/// `runs.request`: plans the batch, keeps it `awaiting_confirmation` with its preflight, holds
/// the plugin and drops the batch when nobody answers within the hour. Nothing starts.
pub(crate) async fn request(
    st: &AppState,
    ctx: &HostCtx,
    holding: &[PluginHostGrant],
    req: PluginRunBatchRequest,
) -> Refused<PluginRunBatchView> {
    check_texts(
        Some(&req.title),
        req.group.as_deref(),
        &req.runs,
        &req.follow_ups,
        "runs",
    )?;
    let reserves_records = req.follow_ups.iter().any(|r| r.reads_records);
    if (reserves_records || reads_records(&req.runs))
        && !holding.contains(&PluginHostGrant::RecordsRead)
    {
        return Err(PluginHostRefusal::GrantMissing {
            grant: PluginHostGrant::RecordsRead,
        });
    }
    if req.limits.max_runs.get() > PLUGIN_RUN_BATCH_MAX_RUNS {
        return Err(invalid(
            "limits.max_runs",
            "A batch holds at most 200 runs.",
        ));
    }
    if req.runs.is_empty() {
        return Err(invalid("runs", "A batch holds at least one run."));
    }
    let reserved = (req.follow_ups.iter()).fold(0_u32, |n, r| n.saturating_add(r.runs));
    let asked = u32::try_from(req.runs.len())
        .unwrap_or(u32::MAX)
        .saturating_add(reserved);
    if asked > PLUGIN_RUN_BATCH_MAX_RUNS {
        return Err(PluginHostRefusal::TooManyRuns {
            asked,
            allowed: PLUGIN_RUN_BATCH_MAX_RUNS,
        });
    }
    if let Some(open) = open_batch(st, ctx) {
        return Err(PluginHostRefusal::BatchOpen { batch_id: open });
    }
    let title = req.title.trim();
    let mut planner = Planner::new(st, ctx).await?;
    let planned = planner.runs(&req.runs, &[], "runs").await?;
    let reservations = planner.reservations(&req.follow_ups).await?;
    let head = PreflightHead {
        plugin_id: &ctx.plugin_id,
        project_id: &ctx.project_id,
        title,
        group: req.group.as_deref(),
    };
    let preflight = compute_preflight(
        head,
        &planned,
        &reservations,
        &req.limits,
        planner.past_count(),
    );
    let hold = (st.tool_service.plugin_inflight)
        .hold(&ctx.plugin_id)
        .ok_or(PluginHostRefusal::PluginNotEnabled)?;
    let batch_id = PluginRunBatchId::new(format!("prb_{}", uuid::Uuid::new_v4().simple()));
    let view = PluginRunBatchView {
        batch_id: batch_id.clone(),
        plugin_id: ctx.plugin_id.clone(),
        title: title.to_owned(),
        group: req.group.clone(),
        status: PluginRunBatchStatus::AwaitingConfirmation,
        limits: req.limits.clone(),
        preflight,
        runs: (req.runs.iter().zip(&planned))
            .map(|(s, p)| queued(s, p))
            .collect(),
        follow_ups_left: req.follow_ups.clone(),
        starts: 0,
        spent_tokens: TokenUsage::default(),
        spent_cost_usd: Some(0.0),
        requested_at_utc_ms: now_utc_ms(),
        confirmed_at_utc_ms: None,
        ended_at_utc_ms: None,
        notes: Vec::new(),
    };
    let (feed, _) = broadcast::channel(64);
    let live = Arc::new(LiveBatch {
        ctx: ctx.clone(),
        cancel: CancellationToken::new(),
        stop: Mutex::new(None),
        confirmed: AtomicBool::new(false),
        write: tokio::sync::Mutex::new(()),
        feed,
        ended: watch::channel(false).0,
        _hold: hold,
    });
    {
        // The one open batch per plugin and project, checked and taken in one step.
        let mut batches = lock(&st.plugin_host.batches);
        let mine = |b: &Arc<LiveBatch>| {
            b.ctx.plugin_id == ctx.plugin_id && b.ctx.project_id == ctx.project_id
        };
        if let Some((open, _)) = batches.iter().find(|(_, b)| mine(b)) {
            return Err(PluginHostRefusal::BatchOpen {
                batch_id: open.clone(),
            });
        }
        batches.insert(batch_id.clone(), Arc::clone(&live));
    }
    if let Err(refusal) = save(st, ctx, &view, &req.runs).await {
        forget(st, &batch_id);
        return Err(refusal);
    }
    let (st2, id) = (st.clone(), batch_id);
    tokio::spawn(async move {
        let stop = st2.plugin_host.stop.clone();
        tokio::select! {
            () = tokio::time::sleep(Duration::from_secs(PLUGIN_RUN_CONFIRM_TIMEOUT_SECS)) => {
                drop_unanswered(&st2, &id).await;
            }
            () = stop.cancelled() => {}
        }
    });
    Ok(view)
}

/// The open batch of `ctx`'s plugin in its project.
fn open_batch(st: &AppState, ctx: &HostCtx) -> Option<PluginRunBatchId> {
    let batches = lock(&st.plugin_host.batches);
    let mine =
        |b: &Arc<LiveBatch>| b.ctx.plugin_id == ctx.plugin_id && b.ctx.project_id == ctx.project_id;
    batches
        .iter()
        .find(|(_, b)| mine(b))
        .map(|(id, _)| id.clone())
}

/// Declines a batch still waiting for the user after the hour.
async fn drop_unanswered(st: &AppState, id: &PluginRunBatchId) {
    let live = lock(&st.plugin_host.batches).get(id).cloned();
    let Some(live) = live else { return };
    let _w = live.write.lock().await;
    let Ok(batch) = stored(st, &live.ctx, id).await else {
        return;
    };
    if batch.view.status == PluginRunBatchStatus::AwaitingConfirmation {
        let ended = end_here(st, &live, batch.view, PluginRunBatchStatus::Declined, None);
        if let Err(err) = ended.await {
            tracing::warn!(?err, "an unanswered batch was not dropped");
        }
    }
}

/// `runs.add`: follow-up runs of a running batch, each taken off a reservation with runs left;
/// all or none.
pub(crate) async fn add(
    st: &AppState,
    ctx: &HostCtx,
    holding: &[PluginHostGrant],
    req: PluginRunAddRequest,
) -> Refused<PluginRunBatchView> {
    check_texts(None, None, &req.runs, &[], "runs")?;
    if reads_records(&req.runs) && !holding.contains(&PluginHostGrant::RecordsRead) {
        return Err(PluginHostRefusal::GrantMissing {
            grant: PluginHostGrant::RecordsRead,
        });
    }
    let Some(live) = live_of(st, ctx, &req.batch_id) else {
        let batch = stored(st, ctx, &req.batch_id).await?;
        return Err(PluginHostRefusal::BatchState {
            status: batch.view.status,
        });
    };
    let _w = live.write.lock().await;
    let batch = stored(st, ctx, &req.batch_id).await?;
    let mut view = batch.view;
    if !matches!(
        view.status,
        PluginRunBatchStatus::Running | PluginRunBatchStatus::Paused { .. }
    ) {
        return Err(PluginHostRefusal::BatchState {
            status: view.status,
        });
    }
    let left = take_follow_ups(&view.follow_ups_left, &req.runs)
        .map_err(|key| PluginHostRefusal::NotReserved { key })?;
    let before: Vec<&str> = view.runs.iter().map(|r| r.key.as_str()).collect();
    let mut planner = Planner::new(st, ctx).await?;
    let planned = planner.runs(&req.runs, &before, "runs").await?;
    view.follow_ups_left = left;
    let added = req.runs.iter().zip(&planned).map(|(s, p)| queued(s, p));
    view.runs.extend(added);
    save(st, ctx, &view, &req.runs).await?;
    live.changed(&view);
    Ok(view)
}

pub(crate) async fn get_batch(
    st: &AppState,
    ctx: &HostCtx,
    id: &PluginRunBatchId,
) -> Refused<PluginRunBatchView> {
    Ok(stored(st, ctx, id).await?.view)
}

/// The batches of `ctx`'s plugin in its project, newest first.
pub(crate) async fn list(
    st: &AppState,
    ctx: &HostCtx,
    group: Option<&str>,
    open_only: bool,
) -> Refused<Vec<PluginRunBatchView>> {
    let Some(store) = read_store(st, ctx).await? else {
        return Ok(Vec::new());
    };
    let found = store
        .db()
        .plugin_batches(Some(&ctx.plugin_id), group, open_only)
        .await;
    found.map_err(|e| failed("batches", e))
}

/// The text a trial run's agent answered.
fn text_of(view: &TrialRunView) -> String {
    let node = (view.run.nodes.iter()).find(|n| n.node_id.as_str() == TRIAL_AGENT_NODE_ID);
    match node.and_then(|n| n.outputs.get(&PortId::from(ports::HARNESS_OUT_TEXT))) {
        Some(FlowValue::Text(text)) => text.clone(),
        Some(_) | None => String::new(),
    }
}

/// `text`, cut at a character boundary to `max` bytes, and whether it was cut.
fn cut(text: String, max: usize) -> (String, bool) {
    if text.len() <= max {
        return (text, false);
    }
    let mut end = max;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    (text[..end].to_owned(), true)
}

async fn output_of(
    st: &AppState,
    batch_id: &PluginRunBatchId,
    run: &PluginRunView,
) -> Option<PluginRunOutput> {
    let (Some(run_id), PluginRunState::Succeeded) = (&run.run_id, &run.state) else {
        return None;
    };
    let view = st.run_manager.get_trial_run_view(run_id).await.ok()??;
    let (text, truncated) = cut(text_of(&view), PLUGIN_RUN_OUTPUT_MAX_BYTES);
    Some(PluginRunOutput {
        batch_id: batch_id.clone(),
        key: run.key.clone(),
        run_id: run_id.clone(),
        text,
        truncated,
    })
}

/// `runs.output`: what a run that succeeded answered, 1 MiB at most.
pub(crate) async fn output(
    st: &AppState,
    ctx: &HostCtx,
    id: &PluginRunBatchId,
    key: &str,
) -> Refused<PluginRunOutput> {
    let batch = stored(st, ctx, id).await?;
    let run = (batch.view.runs.iter())
        .find(|r| r.key == key)
        .ok_or(PluginHostRefusal::UnknownRun)?;
    output_of(st, id, run)
        .await
        .ok_or_else(|| invalid("key", "This run has no output: it did not succeed."))
}

/// A cancel: a batch still waiting ends at once; a running one ends after its run is cut, and
/// the answer waits for that a little. Works also while the plugin is off.
pub(crate) async fn cancel(
    st: &AppState,
    ctx: &HostCtx,
    id: &PluginRunBatchId,
    who: Canceller,
) -> Refused<PluginRunBatchView> {
    let reason = match who {
        Canceller::User => PluginRunStopReason::UserStopped,
        Canceller::Plugin => PluginRunStopReason::PluginCancelled,
    };
    let Some(live) = live_of(st, ctx, id) else {
        let batch = stored(st, ctx, id).await?;
        if !is_open(&batch.view.status) {
            return Err(PluginHostRefusal::BatchState {
                status: batch.view.status,
            });
        }
        // Open in the store but not here (written by a daemon that stopped): end it now.
        let mut view = batch.view;
        let status = PluginRunBatchStatus::Stopped {
            reason: reason.clone(),
        };
        end_view(&mut view, status, Some(&reason));
        save(st, ctx, &view, &[]).await?;
        return Ok(view);
    };
    let guard = live.write.lock().await;
    let view = stored(st, ctx, id).await?.view;
    match view.status {
        PluginRunBatchStatus::AwaitingConfirmation => {
            let status = PluginRunBatchStatus::Stopped {
                reason: reason.clone(),
            };
            let ended = end_here(st, &live, view, status, Some(&reason)).await;
            drop(guard);
            ended
        }
        PluginRunBatchStatus::Running | PluginRunBatchStatus::Paused { .. } => {
            drop(guard);
            live.stop_with(reason);
            let mut ended = live.ended.subscribe();
            let wait = ended.wait_for(|done| *done);
            drop(tokio::time::timeout(CANCEL_WAIT, wait).await);
            get_batch(st, ctx, id).await
        }
        PluginRunBatchStatus::Finished
        | PluginRunBatchStatus::Stopped { .. }
        | PluginRunBatchStatus::Declined => Err(PluginHostRefusal::BatchState {
            status: view.status,
        }),
    }
}

/// The user declines a batch that waits for them.
pub(crate) async fn decline(
    st: &AppState,
    ctx: &HostCtx,
    id: &PluginRunBatchId,
) -> Refused<PluginRunBatchView> {
    let Some(live) = live_of(st, ctx, id) else {
        let batch = stored(st, ctx, id).await?;
        return Err(PluginHostRefusal::BatchState {
            status: batch.view.status,
        });
    };
    let _w = live.write.lock().await;
    let view = stored(st, ctx, id).await?.view;
    if view.status != PluginRunBatchStatus::AwaitingConfirmation {
        return Err(PluginHostRefusal::BatchState {
            status: view.status,
        });
    }
    end_here(st, &live, view, PluginRunBatchStatus::Declined, None).await
}

/// The user confirms the count they saw: refused `preflight_changed` (with the current hash,
/// and the fresh figures kept on the batch) when anything changed since, `over_limits` when the
/// estimate passes a limit. Then the batch runs.
pub(crate) async fn confirm(
    st: &AppState,
    ctx: &HostCtx,
    id: &PluginRunBatchId,
    confirmed: &flow_contracts::Blake3Hash,
) -> Refused<PluginRunBatchView> {
    let Some(live) = live_of(st, ctx, id) else {
        let batch = stored(st, ctx, id).await?;
        return Err(PluginHostRefusal::BatchState {
            status: batch.view.status,
        });
    };
    let (_, holding) = on_with_grants(st, ctx).await?;
    if !holding.contains(&PluginHostGrant::RunsStart) {
        return Err(PluginHostRefusal::GrantMissing {
            grant: PluginHostGrant::RunsStart,
        });
    }
    let guard = live.write.lock().await;
    let batch = stored(st, ctx, id).await?;
    let mut view = batch.view;
    if view.status != PluginRunBatchStatus::AwaitingConfirmation {
        return Err(PluginHostRefusal::BatchState {
            status: view.status,
        });
    }
    let reserves_records = view.follow_ups_left.iter().any(|r| r.reads_records);
    if (reserves_records || reads_records(&batch.specs))
        && !holding.contains(&PluginHostGrant::RecordsRead)
    {
        return Err(PluginHostRefusal::GrantMissing {
            grant: PluginHostGrant::RecordsRead,
        });
    }
    let mut planner = Planner::new(st, ctx).await?;
    let planned = planner.runs(&batch.specs, &[], "runs").await?;
    let reservations = planner.reservations(&view.follow_ups_left).await?;
    let head = PreflightHead {
        plugin_id: &ctx.plugin_id,
        project_id: &ctx.project_id,
        title: &view.title,
        group: view.group.as_deref(),
    };
    let preflight = compute_preflight(
        head,
        &planned,
        &reservations,
        &view.limits,
        planner.past_count(),
    );
    if &preflight.preflight_hash != confirmed {
        let current = preflight.preflight_hash.clone();
        view.preflight = preflight;
        save(st, ctx, &view, &[]).await?;
        live.changed(&view);
        return Err(PluginHostRefusal::PreflightChanged {
            preflight_hash: current,
        });
    }
    if !preflight.exceeded_limits.is_empty() {
        return Err(PluginHostRefusal::OverLimits {
            limits: preflight.exceeded_limits,
        });
    }
    view.preflight = preflight;
    view.status = PluginRunBatchStatus::Running;
    view.confirmed_at_utc_ms = Some(now_utc_ms());
    save(st, ctx, &view, &[]).await?;
    live.confirmed.store(true, Ordering::SeqCst);
    live.changed(&view);
    drop(guard);
    let (st, runner, id) = (st.clone(), Arc::clone(&live), id.clone());
    tokio::spawn(Box::pin(
        Runner {
            st,
            live: runner,
            id,
        }
        .run(),
    ));
    Ok(view)
}

// ── Running a batch ─────────────────────────────────────────────────────────────────────────

struct Runner {
    st: AppState,
    live: Arc<LiveBatch>,
    id: PluginRunBatchId,
}

/// How one run ended.
enum Ran {
    /// It reached its end (whatever its state): the listener hears of it.
    Ended,
    /// The batch stops here, with this reason.
    Stop(PluginRunStopReason),
}

enum Waited {
    Ended(Option<Box<TrialRunView>>),
    Cancelled,
    TimedOut(Option<Box<TrialRunView>>),
}

/// Whether the CLI's quota cut the run.
fn quota_cut(view: Option<&TrialRunView>) -> bool {
    let nodes = view.map_or(&[][..], |v| v.run.nodes.as_slice());
    (nodes.iter()).any(|n| matches!(n.quota_status, QuotaStatus::Exhausted { .. }))
}

fn succeeded(view: Option<&TrialRunView>) -> bool {
    view.is_some_and(|v| v.run.summary.status == RunStatus::Succeeded) && !quota_cut(view)
}

/// The agent's main prompt holding the run's input: a trial runs its brief in place of the main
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

fn add_cost(a: Option<f64>, b: Option<f64>) -> Option<f64> {
    a.zip(b).map(|(a, b)| a + b)
}

impl Runner {
    fn ctx(&self) -> &HostCtx {
        &self.live.ctx
    }

    async fn update(
        &self,
        change: impl FnOnce(&mut PluginRunBatchView),
    ) -> Refused<PluginRunBatchView> {
        update(&self.st, &self.live, &self.id, change).await
    }

    /// Tells the listener of `event`; a failure is noted on the batch, which goes on. Then the
    /// app hears that the plugin's data may have changed.
    async fn tell(&self, event: PluginHostEvent, call: HostTicketCall) {
        let told = call_host_listener(&self.st, self.ctx(), call, &event).await;
        match told {
            Ok(true) => {
                drop(self.live.feed.send(PluginRunBatchEvent::DataChanged {
                    plugin_id: self.ctx().plugin_id.clone(),
                }));
            }
            Ok(false) => {}
            Err(err) => {
                let note = format!("The plugin's host listener failed: {err}");
                drop(self.update(|v| v.notes.push(note)).await);
            }
        }
    }

    async fn run(self) {
        let call = HostTicketCall::BatchEvent(self.id.clone());
        if let Ok(batch) = get_batch(&self.st, self.ctx(), &self.id).await {
            self.tell(PluginHostEvent::BatchConfirmed { batch }, call.clone())
                .await;
        }
        let (status, skip) = loop {
            let batch = match stored(&self.st, self.ctx(), &self.id).await {
                Ok(batch) => batch,
                Err(err) => {
                    tracing::warn!(?err, "a running batch could not be read");
                    let reason = PluginRunStopReason::AppStopped;
                    break (
                        PluginRunBatchStatus::Stopped {
                            reason: reason.clone(),
                        },
                        Some(reason),
                    );
                }
            };
            let next = batch
                .view
                .runs
                .iter()
                .position(|r| r.state == PluginRunState::Queued);
            let Some(pos) = next else {
                break (PluginRunBatchStatus::Finished, None);
            };
            let (Some(spec), Some(run)) = (batch.specs.get(pos), batch.view.runs.get(pos)) else {
                break (PluginRunBatchStatus::Finished, None);
            };
            if let Some(reason) = self.why_stop(&batch.view, spec).await {
                break (
                    PluginRunBatchStatus::Stopped {
                        reason: reason.clone(),
                    },
                    Some(reason),
                );
            }
            match Box::pin(self.one(spec, &batch.view)).await {
                Ran::Ended => {
                    let view = get_batch(&self.st, self.ctx(), &self.id).await;
                    let ended = view
                        .ok()
                        .and_then(|v| v.runs.into_iter().find(|r| r.key == run.key));
                    if let Some(run) = ended {
                        let output = output_of(&self.st, &self.id, &run).await;
                        let event = PluginHostEvent::RunEnded {
                            batch_id: self.id.clone(),
                            group: batch.view.group.clone(),
                            run,
                            output,
                        };
                        self.tell(event, call.clone()).await;
                    }
                }
                Ran::Stop(reason) => {
                    break (
                        PluginRunBatchStatus::Stopped {
                            reason: reason.clone(),
                        },
                        Some(reason),
                    );
                }
            }
        };
        let ended = self.update(|v| end_view(v, status, skip.as_ref())).await;
        forget(&self.st, &self.id);
        self.live.ended.send_replace(true);
        match ended {
            // No plugin starts while the app stops.
            Ok(_) if skip == Some(PluginRunStopReason::AppStopped) => {}
            Ok(batch) => {
                self.tell(
                    PluginHostEvent::BatchEnded { batch },
                    HostTicketCall::Settled,
                )
                .await;
            }
            Err(err) => tracing::warn!(?err, "a batch's end was not written"),
        }
    }

    /// Why no further run may start: a cancel, the plugin off or missing a grant this run needs,
    /// or a limit.
    async fn why_stop(
        &self,
        view: &PluginRunBatchView,
        spec: &PluginRunSpec,
    ) -> Option<PluginRunStopReason> {
        if self.live.cancel.is_cancelled() {
            return Some(self.live.stop_reason());
        }
        let needs_records = spec.input.iter().any(PluginRunInputPart::reads_records);
        match on_with_grants(&self.st, self.ctx()).await {
            Ok((_, holding))
                if holding.contains(&PluginHostGrant::RunsStart)
                    && (!needs_records || holding.contains(&PluginHostGrant::RecordsRead)) => {}
            Ok(_) | Err(_) => return Some(PluginRunStopReason::PluginOff),
        }
        let limit = limit_reached(
            &view.limits,
            view.starts,
            view.spent_tokens,
            view.spent_cost_usd,
        );
        limit.map(|limit| PluginRunStopReason::Limit { limit })
    }

    /// The outputs of the batch's runs that succeeded, for `run_output` parts.
    async fn outputs(
        &self,
        view: &PluginRunBatchView,
        spec: &PluginRunSpec,
    ) -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        for part in &spec.input {
            let PluginRunInputPart::RunOutput { key } = part else {
                continue;
            };
            let run = view.runs.iter().find(|r| &r.key == key);
            if let Some(run) = run
                && let Some(o) = output_of(&self.st, &self.id, run).await
            {
                out.insert(key.clone(), o.text);
            }
        }
        out
    }

    /// Runs one run of the batch to its end, starting it again after a CLI's limit hold.
    async fn one(&self, spec: &PluginRunSpec, view: &PluginRunBatchView) -> Ran {
        let key = spec.key.clone();
        let fail = |reason: String| {
            let key = key.clone();
            move |v: &mut PluginRunBatchView| {
                if let Some(r) = run_mut(v, &key) {
                    r.state = PluginRunState::Failed {
                        reason: Some(reason),
                    };
                    r.finished_at_utc_ms = Some(now_utc_ms());
                }
            }
        };
        let outputs = self.outputs(view, spec).await;
        let earlier: Vec<&str> = view
            .runs
            .iter()
            .take_while(|r| r.key != spec.key)
            .map(|r| r.key.as_str())
            .collect();
        let prepared = match Planner::new(&self.st, self.ctx()).await {
            Ok(mut planner) => planner.run(spec, "run", &earlier, Some(&outputs)).await,
            Err(refusal) => Err(refusal),
        };
        let (prepared, input) = match prepared {
            Ok((_, prepared, input)) => (prepared, input),
            Err(refusal) => {
                let reason = refusal_sentence(&refusal);
                drop(self.update(fail(reason)).await);
                return Ran::Ended;
            }
        };
        let agent = prepared.agent;
        let brief = trial_brief(&agent, &input);
        let harness = cli_of(&agent).map(|(h, _)| h.clone());
        let catalogs = catalogs(&self.st).await.unwrap_or_default();
        let cost_of = |usage: TokenUsage| {
            cli_of(&agent).and_then(|(h, m)| estimate_cost_usd(&catalogs, h, m, usage))
        };
        loop {
            if self.live.cancel.is_cancelled() {
                return self.skip(&key, self.live.stop_reason()).await;
            }
            let now = get_batch(&self.st, self.ctx(), &self.id).await;
            if let Ok(now) = &now
                && let Some(limit) = limit_reached(
                    &now.limits,
                    now.starts,
                    now.spent_tokens,
                    now.spent_cost_usd,
                )
            {
                return self.skip(&key, PluginRunStopReason::Limit { limit }).await;
            }
            let launch = RunLaunch::Trial {
                agent_id: agent.id.clone(),
                workspace_root: self.ctx().root.clone(),
                brief: brief.clone(),
                agent: Some(Box::new(agent.clone())),
                lab: None,
                review: None,
            };
            let mark = PluginRunRef {
                plugin_id: self.ctx().plugin_id.clone(),
                batch_id: self.id.clone(),
                key: key.clone(),
            };
            let run_id = match self.st.run_manager.start_plugin_trial(launch, mark).await {
                Ok(started) => started.run_id,
                Err(err) => {
                    tracing::warn!(error = ?err, "a plugin's run did not start");
                    drop(self.update(fail("The run did not start.".to_owned())).await);
                    return Ran::Ended;
                }
            };
            let started = run_id.clone();
            drop(
                self.update(|v| {
                    v.starts = v.starts.saturating_add(1);
                    if let Some(r) = run_mut(v, &key) {
                        r.state = PluginRunState::Running;
                        r.run_id = Some(started);
                        r.starts = r.starts.saturating_add(1);
                    }
                })
                .await,
            );
            let waited = self.wait(&run_id, view.limits.run_timeout_secs).await;
            let (trial, timed_out) = match waited {
                Waited::Ended(t) => (t, false),
                Waited::TimedOut(t) => (t, true),
                Waited::Cancelled => return self.skip(&key, self.live.stop_reason()).await,
            };
            let usage = trial.as_ref().map(|t| t.run.summary.total_tokens);
            let cost = usage.and_then(cost_of);
            let ok = succeeded(trial.as_deref());
            let cancelled = trial.as_ref().map(|t| t.run.summary.status)
                == Some(RunStatus::Cancelled)
                && !quota_cut(trial.as_deref());
            let held = if ok || timed_out || cancelled {
                None
            } else {
                self.held(harness.as_ref()).await
            };
            let (state, finished) = match (&held, timed_out, cancelled, ok) {
                (Some(_), ..) => (PluginRunState::Running, false),
                (None, true, ..) => (PluginRunState::TimedOut, true),
                (None, false, true, _) => (
                    PluginRunState::Skipped {
                        reason: PluginRunStopReason::UserStopped,
                    },
                    true,
                ),
                (None, false, false, true) => (PluginRunState::Succeeded, true),
                (None, false, false, false) => (PluginRunState::Failed { reason: None }, true),
            };
            let summary = trial.as_ref().map(|t| t.run.summary.clone());
            let output_check = trial.as_ref().and_then(|t| t.output_check.clone());
            let paused = held;
            drop(
                self.update(|v| {
                    if let Some(u) = usage {
                        v.spent_tokens = v.spent_tokens.saturating_add(&u);
                    }
                    v.spent_cost_usd = add_cost(v.spent_cost_usd, cost);
                    if let Some(reason) = paused {
                        v.status = PluginRunBatchStatus::Paused { reason };
                    }
                    if let Some(r) = run_mut(v, &key) {
                        if let Some(u) = usage {
                            r.usage = Some(r.usage.unwrap_or_default().saturating_add(&u));
                        }
                        r.estimated_cost_usd = match r.starts {
                            0 | 1 => cost,
                            _ => add_cost(r.estimated_cost_usd, cost),
                        };
                        r.state = state;
                        if finished {
                            r.output_check = output_check;
                            r.duration_ms = summary.as_ref().and_then(|s| {
                                let f = s.finished_at_ms?;
                                Some(f.saturating_sub(s.started_at_ms))
                            });
                            r.finished_at_utc_ms = Some(now_utc_ms());
                        }
                    }
                })
                .await,
            );
            if cancelled {
                return Ran::Stop(PluginRunStopReason::UserStopped);
            }
            if held.is_none() {
                return Ran::Ended;
            }
            // Paused on the CLI's hold: goes on by itself once it clears.
            if let Some(stop) = self.wait_out_hold(harness.as_ref()).await {
                return self.skip(&key, stop).await;
            }
            drop(
                self.update(|v| v.status = PluginRunBatchStatus::Running)
                    .await,
            );
        }
    }

    /// Marks the run skipped and stops the batch with `reason`.
    async fn skip(&self, key: &str, reason: PluginRunStopReason) -> Ran {
        let skipped = reason.clone();
        drop(
            self.update(|v| {
                if let Some(r) = run_mut(v, key) {
                    r.state = PluginRunState::Skipped { reason: skipped };
                    r.finished_at_utc_ms = Some(now_utc_ms());
                }
            })
            .await,
        );
        Ran::Stop(reason)
    }

    /// Waits for `run` to end, at most the batch's run timeout. A cancel or a timeout cuts it.
    async fn wait(&self, run: &RunId, timeout: Option<std::num::NonZeroU32>) -> Waited {
        let manager = &self.st.run_manager;
        let deadline = timeout.map(|t| Instant::now() + Duration::from_secs(u64::from(t.get())));
        loop {
            tokio::select! {
                () = self.live.cancel.cancelled() => {
                    drop(manager.cancel_run(run).await);
                    return Waited::Cancelled;
                }
                () = tokio::time::sleep(TICK) => {}
            }
            if !manager.runs_outside_sessions().await.contains(run) {
                let view = manager.get_trial_run_view(run).await.ok().flatten();
                return Waited::Ended(view.map(Box::new));
            }
            if deadline.is_some_and(|d| Instant::now() >= d) {
                drop(manager.cancel_run(run).await);
                let view = manager.get_trial_run_view(run).await.ok().flatten();
                return Waited::TimedOut(view.map(Box::new));
            }
        }
    }

    async fn held(&self, harness: Option<&HarnessId>) -> Option<LimitHoldReason> {
        let holds = self.st.limit_holds.list().await;
        holds
            .iter()
            .find(|h| Some(&h.harness_id) == harness)
            .map(|h| h.why)
    }

    /// Waits while `harness` is held; the reason to stop instead (a cancel, the plugin off).
    async fn wait_out_hold(&self, harness: Option<&HarnessId>) -> Option<PluginRunStopReason> {
        let mut cleared = self.st.limit_holds.cleared();
        while self.held(harness).await.is_some() {
            tokio::select! {
                () = self.live.cancel.cancelled() => return Some(self.live.stop_reason()),
                _ = cleared.changed() => {}
                () = tokio::time::sleep(Duration::from_secs(1)) => {}
            }
            match on_with_grants(&self.st, self.ctx()).await {
                Ok((_, holding)) if holding.contains(&PluginHostGrant::RunsStart) => {}
                Ok(_) | Err(_) => return Some(PluginRunStopReason::PluginOff),
            }
        }
        None
    }
}

/// One sentence for a refusal that ended a run before it started.
fn refusal_sentence(refusal: &PluginHostRefusal) -> String {
    match refusal {
        PluginHostRefusal::Invalid { field, reason } => format!("{field}: {reason}"),
        PluginHostRefusal::AgentNotRunnable { agent_id } => {
            format!("The agent '{agent_id}' cannot run here now.")
        }
        PluginHostRefusal::TicketRefused
        | PluginHostRefusal::PluginNotEnabled
        | PluginHostRefusal::GrantMissing { .. }
        | PluginHostRefusal::WrongCaller
        | PluginHostRefusal::SecretFound { .. }
        | PluginHostRefusal::TooManyRuns { .. }
        | PluginHostRefusal::NotReserved { .. }
        | PluginHostRefusal::BatchOpen { .. }
        | PluginHostRefusal::UnknownBatch
        | PluginHostRefusal::BatchState { .. }
        | PluginHostRefusal::PreflightChanged { .. }
        | PluginHostRefusal::OverLimits { .. }
        | PluginHostRefusal::UnknownRun
        | PluginHostRefusal::UnknownTarget
        | PluginHostRefusal::TargetChanged
        | PluginHostRefusal::TooManyPending
        | PluginHostRefusal::UnknownProposal
        | PluginHostRefusal::ProposalState { .. } => "The run could not start.".to_owned(),
    }
}

// ── Boot, shutdown and Emergency Stop ───────────────────────────────────────────────────────

/// When the daemon stops: every running batch ends `app_stopped` after its run is cut (waited
/// for a few seconds); a batch that waits for the user is ended so at the next start.
pub async fn shutdown(host: &crate::plugin_host_api::PluginHost) {
    host.stop.cancel();
    let running = || -> Vec<Arc<LiveBatch>> {
        let batches = lock(&host.batches);
        let confirmed = batches
            .values()
            .filter(|b| b.confirmed.load(Ordering::SeqCst));
        confirmed.cloned().collect()
    };
    for b in running() {
        b.stop_with(PluginRunStopReason::AppStopped);
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    while !running().is_empty() && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// At start: every batch a stopped daemon left open (waiting or running) ends `app_stopped`, its
/// runs that did not end skipped. Only a project that holds one is opened to write; no plugin is
/// started.
pub async fn end_left_open(st: &AppState) {
    let known = match st.db.list_workspaces().await {
        Ok(known) => known,
        Err(err) => {
            tracing::warn!(error = %err, "could not list projects to end their batches");
            return;
        }
    };
    for entry in known {
        let root = entry.root_path.clone();
        let Ok(WorkspaceLookup::Open(store)) = st.workspaces.lookup(&root).await else {
            continue;
        };
        let open = store.db().open_plugin_batches().await.unwrap_or_default();
        drop(store);
        if open.is_empty() {
            continue;
        }
        let store = match st.workspaces.open(&root).await {
            Ok(store) => store,
            Err(err) => {
                tracing::warn!(workspace = %root.display(), error = %err, "batches left open");
                continue;
            }
        };
        let reason = PluginRunStopReason::AppStopped;
        for (plugin, id) in open {
            let Ok(Some(batch)) = store.db().plugin_batch(&plugin, &id).await else {
                continue;
            };
            let mut view = batch.view;
            let status = PluginRunBatchStatus::Stopped {
                reason: reason.clone(),
            };
            end_view(&mut view, status, Some(&reason));
            let saved = store.db().save_plugin_batch(&batch.project_id, &view, &[]);
            if let Err(err) = saved.await {
                tracing::warn!(error = %err, "a batch left open was not ended");
            }
        }
        drop(store);
        st.workspaces.evict(&root).await;
    }
}

/// Emergency Stop ends every confirmed batch, also one paused on a hold or between two runs,
/// where there is no live run for the run hook to cut. A batch that waits for the user waits on.
pub struct PluginBatchesStopHook {
    pub state: AppState,
}

#[async_trait]
impl EmergencyStopHook for PluginBatchesStopHook {
    fn name(&self) -> &'static str {
        "plugin_run_batches"
    }

    async fn stop_within(
        &self,
        _deadline: std::time::Instant,
    ) -> ContractResult<EmergencyStopCounts> {
        let batches: Vec<Arc<LiveBatch>> = lock(&self.state.plugin_host.batches)
            .values()
            .cloned()
            .collect();
        for b in batches
            .iter()
            .filter(|b| b.confirmed.load(Ordering::SeqCst))
        {
            b.stop_with(PluginRunStopReason::UserStopped);
        }
        Ok(EmergencyStopCounts::default())
    }
}

// ── The user's routes ───────────────────────────────────────────────────────────────────────

type Answer<T> = Result<Json<T>, Spec002ApiError>;
type BatchPath = AxumPath<(String, String)>;

pub(crate) fn router() -> Router<AppState> {
    Router::new()
        .route("/plugins/{id}/run-batches", get(list_route))
        .route("/plugin-run-batches", get(list_all_route))
        .route("/plugins/{id}/run-batches/{batch}", get(get_route))
        .route(
            "/plugins/{id}/run-batches/{batch}/confirm",
            post(confirm_route),
        )
        .route(
            "/plugins/{id}/run-batches/{batch}/decline",
            post(decline_route),
        )
        .route(
            "/plugins/{id}/run-batches/{batch}/cancel",
            post(cancel_route),
        )
        .route(
            "/plugins/{id}/run-batches/{batch}/output",
            get(output_route),
        )
        .route("/plugins/{id}/run-batches/{batch}/ws", get(ws_route))
}

async fn ctx_of(
    st: &AppState,
    id: &str,
    project: &flow_contracts::ProjectId,
) -> Result<HostCtx, Spec002ApiError> {
    project_ctx(st, &PluginId::new(id), project).await
}

async fn list_route(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<PluginRunBatchesQuery>,
) -> Answer<PluginRunBatchesResponse> {
    let ctx = ctx_of(&st, &id, &q.project_id).await?;
    let batches = list(&st, &ctx, q.group.as_deref(), q.open_only).await;
    Ok(Json(PluginRunBatchesResponse {
        batches: batches.map_err(host_refused)?,
    }))
}

async fn list_all_route(
    State(st): State<AppState>,
    Query(q): Query<PluginRunBatchesQuery>,
) -> Answer<PluginRunBatchesResponse> {
    let ctx = ctx_of(&st, "-", &q.project_id).await?;
    let Some(store) = read_store(&st, &ctx).await.map_err(host_refused)? else {
        return Ok(Json(PluginRunBatchesResponse {
            batches: Vec::new(),
        }));
    };
    let found = store
        .db()
        .plugin_batches(None, q.group.as_deref(), q.open_only)
        .await?;
    Ok(Json(PluginRunBatchesResponse { batches: found }))
}

async fn get_route(
    State(st): State<AppState>,
    AxumPath((id, batch)): BatchPath,
    Query(q): Query<PluginHostProjectRequest>,
) -> Answer<PluginRunBatchView> {
    let ctx = ctx_of(&st, &id, &q.project_id).await?;
    let found = get_batch(&st, &ctx, &PluginRunBatchId::new(batch)).await;
    found.map(Json).map_err(host_refused)
}

async fn confirm_route(
    State(st): State<AppState>,
    AxumPath((id, batch)): BatchPath,
    Json(req): Json<ConfirmPluginRunBatchRequest>,
) -> Answer<PluginRunBatchView> {
    let ctx = ctx_of(&st, &id, &req.project_id).await?;
    let batch = PluginRunBatchId::new(batch);
    let done = confirm(&st, &ctx, &batch, &req.confirmed_preflight_hash).await;
    done.map(Json).map_err(host_refused)
}

async fn decline_route(
    State(st): State<AppState>,
    AxumPath((id, batch)): BatchPath,
    Json(req): Json<PluginHostProjectRequest>,
) -> Answer<PluginRunBatchView> {
    let ctx = ctx_of(&st, &id, &req.project_id).await?;
    let done = decline(&st, &ctx, &PluginRunBatchId::new(batch)).await;
    done.map(Json).map_err(host_refused)
}

async fn cancel_route(
    State(st): State<AppState>,
    AxumPath((id, batch)): BatchPath,
    Json(req): Json<PluginHostProjectRequest>,
) -> Answer<PluginRunBatchView> {
    let ctx = ctx_of(&st, &id, &req.project_id).await?;
    let done = cancel(&st, &ctx, &PluginRunBatchId::new(batch), Canceller::User).await;
    done.map(Json).map_err(host_refused)
}

#[derive(serde::Deserialize)]
struct OutputQuery {
    project_id: flow_contracts::ProjectId,
    key: String,
}

async fn output_route(
    State(st): State<AppState>,
    AxumPath((id, batch)): BatchPath,
    Query(q): Query<OutputQuery>,
) -> Answer<PluginRunOutput> {
    let ctx = ctx_of(&st, &id, &q.project_id).await?;
    let found = output(&st, &ctx, &PluginRunBatchId::new(batch), &q.key).await;
    found.map(Json).map_err(host_refused)
}

/// A stream of the batch's changes while it is open: its view first, then each change, then it
/// closes once the batch ended.
async fn ws_route(
    State(st): State<AppState>,
    AxumPath((id, batch)): BatchPath,
    Query(q): Query<PluginHostProjectRequest>,
    ws: WebSocketUpgrade,
) -> Result<Response, Spec002ApiError> {
    let ctx = ctx_of(&st, &id, &q.project_id).await?;
    let batch = PluginRunBatchId::new(batch);
    let live = live_of(&st, &ctx, &batch);
    let feed = live
        .as_ref()
        .map(|l| (l.feed.subscribe(), l.ended.subscribe()));
    let first = get_batch(&st, &ctx, &batch).await.map_err(host_refused)?;
    Ok(ws
        .on_upgrade(move |socket| stream(socket, first, feed))
        .into_response())
}

async fn stream(
    mut socket: WebSocket,
    first: PluginRunBatchView,
    feed: Option<(
        broadcast::Receiver<PluginRunBatchEvent>,
        watch::Receiver<bool>,
    )>,
) {
    let send = |event: &PluginRunBatchEvent| {
        serde_json::to_string(event)
            .map(|t| Message::Text(t.into()))
            .ok()
    };
    let open = is_open(&first.status);
    let event = PluginRunBatchEvent::Changed {
        batch: Box::new(first),
    };
    if let Some(m) = send(&event)
        && socket.send(m).await.is_err()
    {
        return;
    }
    let Some((mut rx, mut ended)) = feed.filter(|_| open) else {
        drop(socket.send(Message::Close(None)).await);
        return;
    };
    loop {
        tokio::select! {
            got = rx.recv() => match got {
                Ok(event) => {
                    if let Some(m) = send(&event)
                        && socket.send(m).await.is_err()
                    {
                        return;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => break,
            },
            changed = ended.changed() => {
                if changed.is_err() || *ended.borrow() {
                    // What was sent before the end is drained first.
                    while let Ok(event) = rx.try_recv() {
                        if let Some(m) = send(&event)
                            && socket.send(m).await.is_err()
                        {
                            return;
                        }
                    }
                    break;
                }
            }
        }
    }
    drop(socket.send(Message::Close(None)).await);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_output_is_cut_at_a_character_boundary() {
        let (text, cut_off) = cut("aé".repeat(3), 4);
        assert_eq!((text.as_str(), cut_off), ("aéa", true));
        assert_eq!(cut("short".to_owned(), 10), ("short".to_owned(), false));
    }
}
