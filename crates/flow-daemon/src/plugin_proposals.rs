#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! A plugin's proposals (D-093, `docs/PLUGINS.md` §7.6): one setting of one agent or flow, read
//! through `definitions.settings`, proposed through `definitions.propose` and settled only by the
//! user. Accepting writes the definition as a new version of its history (for a shipped or
//! contributed definition, the user's own copy); undo writes the value before back as another
//! version, and only while the setting still holds what the acceptance wrote (`applied`), so it
//! never throws away a later change.
//!
//! Proposals are rows of the host's own table (`plugin_host_db`); every write of a definition
//! runs under the one definition lock, from reading the setting to writing it.

use std::path::Path;

use axum::{
    Json, Router,
    extract::{Path as AxumPath, Query, State},
    routing::{get, post},
};
use flow_contracts::{
    AcceptPluginProposalRequest, AgentId, AgentProfile, AgentRuntimeConfig, AgentUiMetadata,
    FlowGraph, FlowId, HarnessModelDef, LabProposalId, NodeId, PLUGIN_PROPOSAL_TEXT_MAX_BYTES,
    PLUGIN_PROPOSALS_MAX_PENDING, PluginDefinitionLimit, PluginDefinitionQuery,
    PluginDefinitionSetting, PluginDefinitionTarget, PluginHostEvent, PluginHostProjectRequest,
    PluginHostRefusal, PluginId, PluginProposal, PluginProposalId, PluginProposalImpact,
    PluginProposalRequest, PluginProposalStatus as S, PluginProposalView, PluginProposalsQuery,
    PluginProposalsResponse, ProjectId, RunId, VersionOrigin, now_utc_ms,
};
use flow_engine::plugin_host_rules::{
    HostDefinition, HostImpactSample, HostTicketCall, SettingProblem, check_setting_value,
    is_host_key, proposal_impact, read_setting, restore_setting, setting_holds, settings_of,
    unified_diff, write_setting,
};
use sqlx::Row;

use crate::{
    db::WorkspaceDb,
    definition_history::{
        agent_history_dir_for, current_revision, flow_history_dir, lock_definition_writes,
    },
    error::{DaemonError, Spec002ApiError},
    plugin_host_api::{HostCtx, failed, host_refused, invalid, project_ctx, secret_in},
    plugin_host_routes::call_host_listener,
    projects_db::WorkspaceListEntry,
    projects_routes::{find_agent_location, save_agent},
    routes::{AppState, save_flow_update},
    workspace_stores::{WorkspaceLookup, WorkspaceSearch, WorkspaceStore},
};

type Refused<T> = Result<T, PluginHostRefusal>;

/// A target's work runs in the project's sessions (never a demo, trial, lab or review run): `?1`
/// an agent's; else those of flow `?2`, at the nodes of the JSON array `?3` (`NULL`: all).
const SAMPLES: &str = "SELECT started_at_utc_ms, succeeded, stuck_json IS NOT NULL AS stuck, \
     moved_reason IS NOT NULL AS moved, EXISTS (SELECT 1 FROM json_each(CASE WHEN \
     json_valid(output_validation_json) THEN output_validation_json ELSE '[]' END) \
     WHERE json_extract(value, '$.passed') = 0) AS refused FROM invocations \
     WHERE is_demo = 0 AND kind = 'work' AND session_id IS NOT NULL AND CASE WHEN ?1 IS NOT NULL \
     THEN agent_id = ?1 ELSE session_id IN (SELECT id FROM sessions WHERE flow_id = ?2) \
     AND (?3 IS NULL OR node_id IN (SELECT value FROM json_each(?3))) END";

/// What a target's work is.
enum Behind<'t> {
    Agent(&'t AgentId),
    /// A flow's runs at one node, or at every node (a loop's round limit).
    Nodes(&'t FlowId, Option<&'t NodeId>),
    Line(&'t FlowId, &'t str),
}

fn behind(target: &PluginDefinitionTarget) -> Behind<'_> {
    use PluginDefinitionLimit as L;
    use PluginDefinitionTarget as T;
    match target {
        T::AgentSystemPrompt { agent_id }
        | T::AgentMainPrompt { agent_id }
        | T::AgentModel { agent_id }
        | T::AgentEffort { agent_id }
        | T::Limit {
            limit:
                L::AgentTimeoutSecs { agent_id }
                | L::AgentMaxTurns { agent_id }
                | L::AgentMaxConsults { agent_id },
        } => Behind::Agent(agent_id),
        T::FlowNodeTask { flow_id, node_id } => Behind::Nodes(flow_id, Some(node_id)),
        T::Limit {
            limit: L::LoopMaxIterations { flow_id, .. },
        } => Behind::Nodes(flow_id, None),
        T::TalkLine {
            flow_id,
            talk_line_id: id,
        }
        | T::Limit {
            limit:
                L::TalkLineMaxMessages {
                    flow_id,
                    talk_line_id: id,
                },
        } => Behind::Line(flow_id, id),
    }
}

/// The one definition a target lives in, as saved now.
enum Def {
    Agent(Option<WorkspaceListEntry>, Box<AgentProfile>),
    Flow(Box<FlowGraph>),
}

impl Def {
    fn host(&self) -> HostDefinition {
        match self {
            Self::Agent(_, a) => HostDefinition::Agent(a.clone()),
            Self::Flow(f) => HostDefinition::Flow(f.clone()),
        }
    }

    fn name(&self) -> String {
        match self {
            Self::Agent(_, a) => a.name.clone(),
            Self::Flow(f) => f.name.clone(),
        }
    }

    fn revision(&self, st: &AppState) -> Option<u32> {
        let dir = match self {
            Self::Agent(entry, a) => agent_history_dir_for(&st.data_dir, entry.as_ref(), &a.id),
            Self::Flow(f) => flow_history_dir(&st.data_dir, &f.id),
        };
        dir.ok().map(|d| current_revision(&d)).filter(|r| *r > 0)
    }

    /// Whether the definition is the app's, so a change reaches every project.
    fn app_wide(&self) -> bool {
        match self {
            Self::Agent(_, a) => a.project_id.is_none(),
            Self::Flow(_) => true,
        }
    }

    /// Saves `changed` by the path an edit takes, `origin` on its version; the revision written.
    async fn write(
        self,
        st: &AppState,
        changed: HostDefinition,
        origin: VersionOrigin,
        field: &str,
    ) -> Refused<u32> {
        match (self, changed) {
            (Self::Agent(entry, _), HostDefinition::Agent(mut agent)) => {
                agent.updated_at_utc_ms =
                    now_utc_ms().max(agent.created_at_utc_ms.saturating_add(1));
                // As with any edit, a plugin's agent becomes the user's own copy.
                let own = |meta| AgentUiMetadata {
                    source_plugin_id: None,
                    ..meta
                };
                agent.ui_meta = agent.ui_meta.map(own);
                let save = save_agent(st, entry.as_ref(), *agent, true, None, Some(origin));
                let saved = Box::pin(save).await;
                saved
                    .map(|(_, rev)| rev)
                    .map_err(|e| invalid(field, e.0.detail))
            }
            (Self::Flow(_), HostDefinition::Flow(graph)) => {
                let save = save_flow_update(st, *graph, Some(origin));
                let saved = Box::pin(save).await;
                saved
                    .map(|(_, rev)| rev)
                    .map_err(|e| invalid(field, e.to_string()))
            }
            (Self::Agent(..), HostDefinition::Flow(_))
            | (Self::Flow(_), HostDefinition::Agent(_)) => Err(failed(field, "mismatched target")),
        }
    }
}

/// The agent `id` as this project sees it: a global agent or the project's own.
async fn agent_def(st: &AppState, ctx: &HostCtx, id: &AgentId, write: bool) -> Refused<Def> {
    match find_agent_location(st, id, write).await {
        Ok(WorkspaceSearch::Found((entry, agent))) => {
            if entry.as_ref().is_some_and(|e| e.id != ctx.project_id) {
                return Err(PluginHostRefusal::UnknownTarget);
            }
            Ok(Def::Agent(entry, Box::new(agent)))
        }
        Ok(WorkspaceSearch::NotFound) => Err(PluginHostRefusal::UnknownTarget),
        Ok(WorkspaceSearch::Unavailable(_)) => Err(failed("target", "a project is unavailable")),
        Err(e) => Err(failed("target", e.0.detail)),
    }
}

async fn flow_def(st: &AppState, id: &FlowId) -> Refused<Def> {
    let flow = st.db.get_flow(id).await.map_err(|e| failed("target", e))?;
    flow.map(|f| Def::Flow(Box::new(f)))
        .ok_or(PluginHostRefusal::UnknownTarget)
}

async fn definition(
    st: &AppState,
    ctx: &HostCtx,
    target: &PluginDefinitionTarget,
    write: bool,
) -> Refused<Def> {
    match behind(target) {
        Behind::Agent(id) => agent_def(st, ctx, id, write).await,
        Behind::Nodes(id, _) | Behind::Line(id, _) => flow_def(st, id).await,
    }
}

fn problem(field: &str, p: SettingProblem) -> PluginHostRefusal {
    match p {
        SettingProblem::UnknownTarget => PluginHostRefusal::UnknownTarget,
        SettingProblem::Invalid(reason) => invalid(field, reason),
        SettingProblem::Secret(pattern_id) => PluginHostRefusal::SecretFound {
            field: field.to_owned(),
            pattern_id,
        },
    }
}

/// A value or a reason the host keeps: 256 KiB at most, no credential.
fn kept_text(field: &str, text: &str) -> Refused<()> {
    if text.len() > PLUGIN_PROPOSAL_TEXT_MAX_BYTES {
        return Err(invalid(
            field,
            "A proposed value or a reason is at most 256 KiB.",
        ));
    }
    secret_in(field, text)
}

/// A model or an effort must be listed by the catalog of the agent's CLI; an effort for the
/// agent's model (the CLI's default when unset), or any model when that one is not listed.
async fn listed(
    st: &AppState,
    def: &Def,
    target: &PluginDefinitionTarget,
    field: &str,
    value: &str,
) -> Refused<()> {
    let model = matches!(target, PluginDefinitionTarget::AgentModel { .. });
    let effort = matches!(target, PluginDefinitionTarget::AgentEffort { .. });
    let (Def::Agent(_, agent), true) = (def, model || effort) else {
        return Ok(());
    };
    let AgentRuntimeConfig::CliHarness {
        provider,
        model: current,
        ..
    } = &agent.runtime
    else {
        return Ok(());
    };
    let saved = crate::catalog_routes::read_catalog(&st.data_dir).await;
    let saved = saved.map_err(|e| failed(field, e.0.detail))?;
    let descriptor =
        (st.harness_registry.descriptors().into_iter()).find(|d| &d.harness_id == provider);
    let Some(d) = descriptor else {
        return Ok(());
    };
    let entry = saved.harnesses.get(&d.harness_id);
    let default = entry
        .and_then(|e| e.default_model.clone())
        .or(d.default_model.clone());
    let catalog = flow_engine::HarnessCatalogView::new(
        flow_engine::merge_harness_catalog(&d.models, entry),
        default,
    );
    let active: Vec<&HarnessModelDef> = (catalog.entries.iter())
        .filter(|e| e.removed != Some(true))
        .map(|e| &e.model)
        .collect();
    let default = catalog.default_model.as_deref();
    let current = Some(current.as_str()).filter(|m| !m.is_empty()).or(default);
    let of = |m: &HarnessModelDef| Some(m.id.as_str()) == current;
    let known = active.iter().any(|m| of(m));
    let found = if model {
        active.iter().any(|m| m.id == value)
    } else {
        let mut pool = active.iter().filter(|m| !known || of(m));
        pool.any(|m| m.efforts.iter().any(|e| e.as_str() == value))
    };
    if found || active.is_empty() {
        return Ok(());
    }
    let what = if model { "model" } else { "effort" };
    Err(invalid(
        field,
        format!("The {what} '{value}' is not in the catalog of {provider}."),
    ))
}

async fn read_store(st: &AppState, root: &Path) -> Option<std::sync::Arc<WorkspaceStore>> {
    match st.workspaces.lookup(root).await {
        Ok(WorkspaceLookup::Open(store)) => Some(store),
        Ok(
            WorkspaceLookup::Uninitialized(_)
            | WorkspaceLookup::Outdated(_)
            | WorkspaceLookup::Unavailable(_),
        )
        | Err(_) => None,
    }
}

async fn proposal(st: &AppState, ctx: &HostCtx, id: &PluginProposalId) -> Refused<PluginProposal> {
    let store = read_store(st, &ctx.root)
        .await
        .ok_or(PluginHostRefusal::UnknownProposal)?;
    let found = store.db().plugin_proposal(&ctx.plugin_id, id).await;
    found
        .map_err(|e| failed("proposal_id", e))?
        .ok_or(PluginHostRefusal::UnknownProposal)
}

async fn save(st: &AppState, ctx: &HostCtx, p: &PluginProposal) -> Refused<()> {
    let store = st.workspaces.open(&ctx.root).await;
    let store = store.map_err(|e| failed("proposal", e))?;
    let saved = store.db().save_plugin_proposal(&ctx.project_id, p).await;
    saved.map_err(|e| failed("proposal", e))
}

// ── The plugin's calls ──────────────────────────────────────────────────────────────────────

/// `definitions.settings`: the settings a proposal can change, as saved now, for the agents and
/// flows named and those of the session named.
pub(crate) async fn settings(
    st: &AppState,
    ctx: &HostCtx,
    q: &PluginDefinitionQuery,
) -> Refused<Vec<PluginDefinitionSetting>> {
    let (mut agents, mut flows) = (q.agent_ids.clone(), q.flow_ids.clone());
    if let Some(sid) = &q.session_id {
        let store = read_store(st, &ctx.root).await;
        let session = match store {
            Some(store) => store.db().get_session(sid, None).await.ok().flatten(),
            None => None,
        };
        let Some(session) = session else {
            return Err(invalid(
                "session_id",
                format!("No session '{sid}' in this project."),
            ));
        };
        flows.extend(session.flow_id.clone());
        let named = session.turns.iter().flat_map(|t| &t.agents);
        agents.extend(named.filter_map(|a| a.agent_id.clone()));
    }
    agents.sort();
    agents.dedup();
    flows.sort();
    flows.dedup();
    let mut defs = Vec::new();
    for id in &agents {
        defs.push(agent_def(st, ctx, id, false).await?);
    }
    for id in &flows {
        defs.push(flow_def(st, id).await?);
    }
    let mut out = Vec::new();
    for def in &defs {
        let (host, name, revision) = (def.host(), def.name(), def.revision(st));
        for target in settings_of(&host, q.prompts_only) {
            out.push(PluginDefinitionSetting {
                value: read_setting(&host, &target).ok().flatten(),
                target,
                definition_name: name.clone(),
                revision,
            });
        }
    }
    Ok(out)
}

/// `definitions.propose`: reads the value now as `before`, writes the diff, checks the value and
/// keeps the proposal pending.
pub(crate) async fn propose(
    st: &AppState,
    ctx: &HostCtx,
    req: PluginProposalRequest,
) -> Refused<PluginProposal> {
    kept_text("proposed", &req.proposed)?;
    kept_text("reason", &req.reason)?;
    if req.reason.trim().is_empty() {
        return Err(invalid("reason", "A proposal says why."));
    }
    if let Some(e) = &req.expected_before {
        kept_text("expected_before", e)?;
    }
    if let Some(note) = req.evidence.as_ref().and_then(|e| e.note.as_ref()) {
        kept_text("evidence.note", note)?;
    }
    if let Some(group) = &req.group
        && !is_host_key(group)
    {
        return Err(invalid(
            "group",
            "A group is 1 to 64 of A-Z a-z 0-9 . _ - : /",
        ));
    }
    let store = read_store(st, &ctx.root).await;
    if let Some(store) = &store {
        let pending = store.db().pending_plugin_proposals(&ctx.plugin_id).await;
        if pending.map_err(|e| failed("proposal", e))? >= PLUGIN_PROPOSALS_MAX_PENDING {
            return Err(PluginHostRefusal::TooManyPending);
        }
    }
    let def = definition(st, ctx, &req.target, false).await?;
    let host = def.host();
    let before = read_setting(&host, &req.target).map_err(|p| problem("target", p))?;
    if let Some(expected) = &req.expected_before
        && !setting_holds(before.as_deref(), Some(expected))
    {
        return Err(PluginHostRefusal::TargetChanged);
    }
    check_setting_value(&host, &req.target, &req.proposed).map_err(|p| problem("proposed", p))?;
    listed(st, &def, &req.target, "proposed", &req.proposed).await?;
    let mut evidence = req.evidence;
    if let (Some(ev), Some(store)) = (&mut evidence, &store) {
        let mut kept: Vec<RunId> = Vec::new();
        for run in &ev.run_ids {
            let found = sqlx::query("SELECT 1 FROM runs WHERE id = ?1")
                .bind(run.as_str())
                .fetch_optional(store.db().pool())
                .await;
            if matches!(found, Ok(Some(_))) {
                kept.push(run.clone());
            }
        }
        ev.run_ids = kept;
    }
    let now = now_utc_ms();
    let p = PluginProposal {
        proposal_id: PluginProposalId::new(format!("ppr_{}", uuid::Uuid::new_v4().simple())),
        plugin_id: ctx.plugin_id.clone(),
        diff: unified_diff(before.as_deref(), &req.proposed),
        target: req.target,
        before,
        proposed: req.proposed,
        applied: None,
        reason: req.reason,
        group: req.group,
        evidence,
        author_agent_id: req.author_agent_id,
        status: S::Pending,
        app_wide: def.app_wide(),
        produced_revision: None,
        undo_revision: None,
        created_at_utc_ms: now,
        accepted_at_utc_ms: None,
        settled_at_utc_ms: None,
    };
    save(st, ctx, &p).await?;
    Ok(p)
}

/// `definitions.proposals`: the plugin's proposals in this project, newest first.
pub(crate) async fn list(
    st: &AppState,
    ctx: &HostCtx,
    group: Option<&str>,
) -> Refused<Vec<PluginProposal>> {
    let Some(store) = read_store(st, &ctx.root).await else {
        return Ok(Vec::new());
    };
    let found = store
        .db()
        .plugin_proposals(Some(&ctx.plugin_id), group, None)
        .await;
    found.map_err(|e| failed("proposals", e))
}

// ── The user's moves ────────────────────────────────────────────────────────────────────────

enum Move {
    Accept(Option<String>),
    Refuse,
    Undo,
}

/// One move on one proposal, under the definition lock from reading the setting to writing it;
/// then the listener hears of it.
async fn settle(
    st: &AppState,
    ctx: &HostCtx,
    id: &PluginProposalId,
    act: Move,
) -> Refused<PluginProposal> {
    let done = {
        let _writes = lock_definition_writes().await;
        let p = proposal(st, ctx, id).await?;
        let now = now_utc_ms();
        let done = match act {
            Move::Accept(edited) => accepted(st, ctx, p, edited, now).await?,
            Move::Refuse if p.status == S::Pending => PluginProposal {
                status: S::Refused,
                settled_at_utc_ms: Some(now),
                ..p
            },
            Move::Refuse => {
                return Err(PluginHostRefusal::ProposalState { status: p.status });
            }
            Move::Undo => undone(st, ctx, p, now).await?,
        };
        save(st, ctx, &done).await?;
        done
    };
    let (st, ctx, settled) = (st.clone(), ctx.clone(), done.clone());
    tokio::spawn(async move {
        let event = PluginHostEvent::ProposalSettled { proposal: settled };
        if let Err(err) = call_host_listener(&st, &ctx, HostTicketCall::Settled, &event).await {
            tracing::info!(plugin = %ctx.plugin_id, error = %err, "the host listener failed");
        }
    });
    Ok(done)
}

async fn accepted(
    st: &AppState,
    ctx: &HostCtx,
    p: PluginProposal,
    edited: Option<String>,
    now: i64,
) -> Refused<PluginProposal> {
    if p.status != S::Pending {
        return Err(PluginHostRefusal::ProposalState { status: p.status });
    }
    let field = edited.as_ref().map_or("proposed", |_| "edited_value");
    let value = edited.unwrap_or_else(|| p.proposed.clone());
    kept_text(field, &value)?;
    let def = match definition(st, ctx, &p.target, true).await {
        Err(PluginHostRefusal::UnknownTarget) => return Err(PluginHostRefusal::TargetChanged),
        other => other?,
    };
    let mut host = def.host();
    let now_holds = read_setting(&host, &p.target).map_err(|_| PluginHostRefusal::TargetChanged)?;
    if !setting_holds(now_holds.as_deref(), p.before.as_deref()) {
        return Err(PluginHostRefusal::TargetChanged);
    }
    listed(st, &def, &p.target, field, &value).await?;
    let _ = write_setting(&mut host, &p.target, &value).map_err(|e| problem(field, e))?;
    let applied = read_setting(&host, &p.target).ok().flatten();
    let origin = VersionOrigin::AcceptedProposal {
        proposal_id: LabProposalId::new(p.proposal_id.as_str()),
    };
    let rev = def.write(st, host, origin, field).await?;
    let edited = value != p.proposed;
    Ok(PluginProposal {
        diff: unified_diff(p.before.as_deref(), &value),
        applied: applied.or(Some(value)),
        status: if edited {
            S::AcceptedAfterEdit
        } else {
            S::Accepted
        },
        produced_revision: (rev > 0).then_some(rev),
        accepted_at_utc_ms: Some(now),
        settled_at_utc_ms: Some(now),
        ..p
    })
}

async fn undone(
    st: &AppState,
    ctx: &HostCtx,
    p: PluginProposal,
    now: i64,
) -> Refused<PluginProposal> {
    if !matches!(p.status, S::Accepted | S::AcceptedAfterEdit) {
        return Err(PluginHostRefusal::ProposalState { status: p.status });
    }
    let def = match definition(st, ctx, &p.target, true).await {
        Err(PluginHostRefusal::UnknownTarget) => return Err(PluginHostRefusal::TargetChanged),
        other => other?,
    };
    let mut host = def.host();
    let holds = read_setting(&host, &p.target).map_err(|_| PluginHostRefusal::TargetChanged)?;
    // Only while the change in place is still this proposal's: a later edit is never undone.
    if !setting_holds(holds.as_deref(), p.applied.as_deref()) {
        return Err(PluginHostRefusal::TargetChanged);
    }
    restore_setting(&mut host, &p.target, p.before.as_deref()).map_err(|e| problem("before", e))?;
    let rev = def
        .write(st, host, VersionOrigin::Restore, "before")
        .await?;
    Ok(PluginProposal {
        status: S::Undone,
        undo_revision: (rev > 0).then_some(rev),
        settled_at_utc_ms: Some(now),
        ..p
    })
}

// ── Impact ──────────────────────────────────────────────────────────────────────────────────

/// When `p` changed its target: its acceptance (once accepted) and its undo.
fn changes(p: &PluginProposal) -> [Option<i64>; 2] {
    let counted = matches!(p.status, S::Accepted | S::AcceptedAfterEdit | S::Undone);
    let undone = p.settled_at_utc_ms.filter(|_| p.status == S::Undone);
    [p.accepted_at_utc_ms.filter(|_| counted), undone]
}

async fn samples(
    st: &AppState,
    db: &WorkspaceDb,
    target: &PluginDefinitionTarget,
) -> Result<Vec<HostImpactSample>, DaemonError> {
    let (agent, flow, nodes) = match behind(target) {
        Behind::Agent(id) => (Some(id.as_str()), None, None),
        Behind::Nodes(flow, node) => (
            None,
            Some(flow.as_str()),
            node.map(|n| vec![n.as_str().to_owned()]),
        ),
        Behind::Line(flow, line) => {
            let lines = (st.db.get_flow(flow).await?).and_then(|g| g.ui_meta?.talk_lines);
            let line = lines.into_iter().flatten().find(|l| l.id == line);
            let ends = line.map(|l| vec![l.from_node.to_string(), l.to_node.to_string()]);
            (None, Some(flow.as_str()), Some(ends.unwrap_or_default()))
        }
    };
    let nodes = nodes.map(|n| serde_json::to_string(&n)).transpose()?;
    let query = sqlx::query(SAMPLES).bind(agent).bind(flow).bind(nodes);
    let flag = |r: &sqlx::sqlite::SqliteRow, k: &str| r.try_get::<i64, _>(k).map(|n| n != 0);
    let rows = query.fetch_all(db.pool()).await?;
    let sample = |r: &sqlx::sqlite::SqliteRow| -> Result<HostImpactSample, DaemonError> {
        Ok(HostImpactSample {
            started_at_utc_ms: r.try_get("started_at_utc_ms")?,
            succeeded: flag(r, "succeeded")?,
            output_refused: flag(r, "refused")?,
            stuck: flag(r, "stuck")?,
            moved: flag(r, "moved")?,
        })
    };
    rows.iter().map(sample).collect()
}

/// Each proposal with what its change did, when it was accepted or undone: its target's work
/// runs since the previous change of the same target and before its acceptance, and from then
/// until its undo or the next change. A read: the store is looked up, never opened to write.
async fn with_impacts(
    st: &AppState,
    root: &Path,
    all: Vec<PluginProposal>,
) -> Vec<PluginProposalView> {
    let store = read_store(st, root).await;
    let every = match &store {
        Some(s) => s
            .db()
            .plugin_proposals(None, None, None)
            .await
            .unwrap_or_default(),
        None => Vec::new(),
    };
    let mut out = Vec::with_capacity(all.len());
    for p in all {
        let impact = match (&store, changes(&p)) {
            (Some(store), [Some(at), undone]) => {
                let near = every
                    .iter()
                    .filter(|q| q.target == p.target && q.proposal_id != p.proposal_id);
                let times: Vec<i64> = near.flat_map(changes).flatten().collect();
                let since = times.iter().copied().filter(|t| *t < at).max();
                let until = (times.iter().copied().filter(|t| *t > at))
                    .chain(undone)
                    .min();
                let around = matches!(behind(&p.target), Behind::Nodes(_, None) | Behind::Line(..));
                let found = samples(st, store.db(), &p.target).await;
                let found =
                    found.inspect_err(|error| tracing::warn!(%error, "an impact was not read"));
                found
                    .ok()
                    .map(|s| proposal_impact(&s, since, at, until, around))
            }
            (Some(_) | None, _) => None,
        };
        out.push(PluginProposalView {
            proposal: p,
            impact: impact.map(|i: PluginProposalImpact| i),
        });
    }
    out
}

// ── The user's routes ───────────────────────────────────────────────────────────────────────

type Answer<T> = Result<Json<T>, Spec002ApiError>;
type ProposalPath = AxumPath<(String, String)>;

pub(crate) fn router() -> Router<AppState> {
    Router::new()
        .route("/plugins/{id}/proposals", get(list_route))
        .route("/plugin-proposals", get(list_all_route))
        .route(
            "/plugins/{id}/proposals/{proposal}/accept",
            post(accept_route),
        )
        .route(
            "/plugins/{id}/proposals/{proposal}/refuse",
            post(refuse_route),
        )
        .route("/plugins/{id}/proposals/{proposal}/undo", post(undo_route))
}

async fn ctx_of(st: &AppState, id: &str, project: &ProjectId) -> Result<HostCtx, Spec002ApiError> {
    project_ctx(st, &PluginId::new(id), project).await
}

async fn listed_views(
    st: &AppState,
    ctx: &HostCtx,
    plugin: Option<&PluginId>,
    q: &PluginProposalsQuery,
) -> Answer<PluginProposalsResponse> {
    let Some(store) = read_store(st, &ctx.root).await else {
        return Ok(Json(PluginProposalsResponse {
            proposals: Vec::new(),
        }));
    };
    let found = store
        .db()
        .plugin_proposals(plugin, q.group.as_deref(), q.status)
        .await?;
    let proposals = with_impacts(st, &ctx.root, found).await;
    Ok(Json(PluginProposalsResponse { proposals }))
}

async fn list_route(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<PluginProposalsQuery>,
) -> Answer<PluginProposalsResponse> {
    let ctx = ctx_of(&st, &id, &q.project_id).await?;
    listed_views(&st, &ctx, Some(&ctx.plugin_id), &q).await
}

async fn list_all_route(
    State(st): State<AppState>,
    Query(q): Query<PluginProposalsQuery>,
) -> Answer<PluginProposalsResponse> {
    let ctx = ctx_of(&st, "-", &q.project_id).await?;
    listed_views(&st, &ctx, None, &q).await
}

async fn answer(
    st: &AppState,
    ctx: &HostCtx,
    done: Refused<PluginProposal>,
) -> Answer<PluginProposalView> {
    let done = done.map_err(host_refused)?;
    let mut views = with_impacts(st, &ctx.root, vec![done]).await;
    views
        .pop()
        .map(Json)
        .ok_or_else(|| Spec002ApiError::internal("The proposal was not read back"))
}

async fn accept_route(
    State(st): State<AppState>,
    AxumPath((id, proposal)): ProposalPath,
    Json(req): Json<AcceptPluginProposalRequest>,
) -> Answer<PluginProposalView> {
    let ctx = ctx_of(&st, &id, &req.project_id).await?;
    let id = PluginProposalId::new(proposal);
    let done = settle(&st, &ctx, &id, Move::Accept(req.edited_value)).await;
    answer(&st, &ctx, done).await
}

async fn refuse_route(
    State(st): State<AppState>,
    AxumPath((id, proposal)): ProposalPath,
    Json(req): Json<PluginHostProjectRequest>,
) -> Answer<PluginProposalView> {
    let ctx = ctx_of(&st, &id, &req.project_id).await?;
    let done = settle(&st, &ctx, &PluginProposalId::new(proposal), Move::Refuse).await;
    answer(&st, &ctx, done).await
}

async fn undo_route(
    State(st): State<AppState>,
    AxumPath((id, proposal)): ProposalPath,
    Json(req): Json<PluginHostProjectRequest>,
) -> Answer<PluginProposalView> {
    let ctx = ctx_of(&st, &id, &req.project_id).await?;
    let done = settle(&st, &ctx, &PluginProposalId::new(proposal), Move::Undo).await;
    answer(&st, &ctx, done).await
}
