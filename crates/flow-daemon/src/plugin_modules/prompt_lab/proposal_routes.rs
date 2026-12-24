//! A person's answer to the coach's proposals (FTR-COACH): accept (the proposed value or their
//! own), refuse, undo; only through the app's write routes, never through an agent's tools. Accept
//! and undo write a definition only through the daemon's update path for an agent or a flow
//! (`save_agent` / `save_flow_update`, as `PUT`: file first, schema and secret checks, then a
//! version naming the proposal or the undo), under the definition lock, once the lab's record is
//! known to be writable, and only while the target, read once there, still holds the value the
//! proposal was made against (an undo: what the acceptance wrote). A shipped agent or flow is
//! saved, as by any edit, as the user's file that wins by id; its undo writes the shipped value
//! back into that file. The record is then settled from the status read under the same lock (of
//! two clicks one wins) and `ProposalSettled` is logged last in the reviewed session.

use std::path::Path;

use axum::{
    Extension, Json, Router,
    extract::{Path as AxumPath, State},
    routing::post,
};
use flow_contracts::{
    AgentId, AgentProfile, AgentRuntimeConfig, AgentUiMetadata, FlowGraph, FlowId, HarnessModelDef,
    LabProposalId, NodeId, Proposal, ProposalAcceptRequest, ProposalEvidence, ProposalImpact,
    ProposalLimit, ProposalStatus as S, ProposalTarget, VersionOrigin, now_utc_ms,
    session_runtime::{NewEvent, SessionEvent},
    traits::{EventStore, HostModuleScope},
};
use flow_engine::{
    ImpactSample, PatchedDefinition, ProposalRefusal, ReviewSnapshot, apply_proposal,
    compute_proposal_impact, render_proposal_diff, revert_proposal, target_value,
};
use sqlx::Row;

use super::{proposals, review_runner::conflict, routes, store::LabStore};
use crate::{
    WorkspaceDb,
    definition_history::{
        StoredVersionFile, agent_history_dir_for, flow_history_dir, lock_definition_writes,
        read_versions_ascending,
    },
    error::{DaemonError, Spec002ApiError},
    projects_db::WorkspaceListEntry,
    projects_routes::{find_agent_location, save_agent},
    routes::{AppState, save_flow_update},
    secret_scan::ensure_no_secret,
    trial_runs::field_err,
    workspace_stores::{WorkspaceLookup, WorkspaceSearch, WorkspaceUnavailable},
};

type ApiResult<T> = Result<T, Spec002ApiError>;
type Scope = Extension<HostModuleScope>;
type Id = AxumPath<LabProposalId>;
type Answer = ApiResult<Json<Proposal>>;

const CHANGED: &str = "This changed since the proposal was made, so nothing was written.";
const GONE: &str = "The agent, flow, node or talk line this proposal changes is no longer there, so nothing was written.";
const SETTLED: &str = "This proposal was already settled.";
const HIDDEN: &str =
    "The text holds a hidden character that the comparison does not show. Remove it and try again.";
const APPLIED: &str =
    "This proposal was already applied with another text, so nothing was written.";

/// A target's work runs in the workspace's sessions (so never a demo, trial, lab or review run):
/// `?1` an agent's; else those of flow `?2`, at the nodes of the JSON array `?3` (`NULL`: all).
const SAMPLES: &str = "SELECT started_at_utc_ms, succeeded, stuck_json IS NOT NULL AS stuck, \
     moved_reason IS NOT NULL AS moved, EXISTS (SELECT 1 FROM json_each(CASE WHEN \
     json_valid(output_validation_json) THEN output_validation_json ELSE '[]' END) \
     WHERE json_extract(value, '$.passed') = 0) AS refused FROM invocations \
     WHERE is_demo = 0 AND kind = 'work' AND session_id IS NOT NULL AND CASE WHEN ?1 IS NOT NULL \
     THEN agent_id = ?1 ELSE session_id IN (SELECT id FROM sessions WHERE flow_id = ?2) \
     AND (?3 IS NULL OR node_id IN (SELECT value FROM json_each(?3))) END";

pub(super) fn router() -> Router<AppState> {
    Router::new()
        .route("/proposals/{id}/accept", post(accept))
        .route("/proposals/{id}/refuse", post(refuse))
        .route("/proposals/{id}/undo", post(undo))
}

/// `POST /proposals/{id}/accept`: 200 accepted (or after an edit) | 404 | 409 `target_changed`,
/// `already_settled`, `already_applied` | 422 on `proposed` or `edited_value`
/// (`control_characters`, `hidden_character`, `forbidden_secret`, `no_change`, `empty`,
/// `out_of_range`, `unsafe_id`, `not_in_catalog`, or a check of the definition's own save). Every
/// refusal leaves the proposal pending.
async fn accept(
    st: State<AppState>,
    scope: Scope,
    id: Id,
    req: Json<ProposalAcceptRequest>,
) -> Answer {
    settle(st, scope, id, Move::Accept(req.0.edited_value)).await
}

/// `POST /proposals/{id}/refuse`: 200 | 404 | 409 `already_settled`. Writes the record only.
async fn refuse(st: State<AppState>, scope: Scope, id: Id) -> Answer {
    settle(st, scope, id, Move::Refuse).await
}

/// `POST /proposals/{id}/undo`: 200 | 404 | 409 `target_changed` (the target no longer holds what
/// the acceptance wrote), `not_accepted` (also once undone).
async fn undo(st: State<AppState>, scope: Scope, id: Id) -> Answer {
    settle(st, scope, id, Move::Undo).await
}

enum Move {
    Accept(Option<String>),
    Refuse,
    Undo,
}

/// One move on one proposal, under the definition lock from reading the proposal to settling it.
async fn settle(State(st): State<AppState>, scope: Scope, AxumPath(id): Id, act: Move) -> Answer {
    let settled = async {
        let root = routes::root(&scope)?;
        let store = routes::lab_store(&scope).await?;
        let _hold = routes::hold(&st, &scope).await?;
        let _writes = lock_definition_writes().await;
        let missing = || Spec002ApiError::not_found(format!("Proposal '{id}' not found"));
        let p = proposals::proposal(&store, &id)
            .await?
            .ok_or_else(missing)?;
        let (from, now) = (p.status, now_utc_ms());
        // A record that cannot be written (read-only, or from a newer build) refuses before any
        // definition changes.
        drop(store.write().await?);
        let done = match act {
            Move::Accept(edited) => Box::pin(accepted(&st, p, edited, now)).await?,
            Move::Refuse if from == S::Pending => Proposal {
                status: S::Refused,
                settled_at_utc_ms: Some(now),
                ..p
            },
            Move::Refuse => return Err(conflict("status", "already_settled", SETTLED)),
            Move::Undo => Box::pin(undone(&st, p, now)).await?,
        };
        let Some(done) = proposals::settle_proposal(&store, &done, from).await? else {
            return Err(conflict("status", "already_settled", SETTLED));
        };
        log(&st, root, &done).await;
        Ok::<_, Spec002ApiError>(done)
    };
    settled.await.map(Json).map_err(plain)
}

async fn accepted(
    st: &AppState,
    p: Proposal,
    edited: Option<String>,
    now: i64,
) -> ApiResult<Proposal> {
    if p.status != S::Pending {
        return Err(conflict("status", "already_settled", SETTLED));
    }
    let field = edited.as_ref().map_or("proposed", |_| "edited_value");
    let value = edited.unwrap_or_else(|| p.proposed.clone());
    writable(field, &value)?;
    let def = definition(st, &p.target).await?;
    let snapshot = def.snapshot();
    let held = target_value(&p.target, &snapshot).map_err(|r| refused(field, r))?;
    let origin = VersionOrigin::AcceptedProposal {
        proposal_id: p.proposal_id.clone(),
    };
    let rev = if held == p.before {
        let patched = apply_proposal(&p.target, Some(&value), &snapshot);
        let patched = patched.map_err(|r| refused(field, r))?;
        listed(st, &def, &p.target, field, &value).await?;
        def.write(st, patched, origin).await?
    } else {
        // Written but not recorded (the daemon stopped between the two): complete the record.
        match (def.latest(st), held) {
            (Some(v), Some(held)) if v.origin.as_ref() == Some(&origin) => {
                if held != value {
                    return Err(conflict(field, "already_applied", APPLIED));
                }
                v.revision
            }
            _ => return Err(conflict("target", "target_changed", CHANGED)),
        }
    };
    let edited = value != p.proposed;
    Ok(Proposal {
        diff: render_proposal_diff(p.before.as_deref(), &value),
        applied: Some(value),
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

async fn undone(st: &AppState, p: Proposal, now: i64) -> ApiResult<Proposal> {
    if !matches!(p.status, S::Accepted | S::AcceptedAfterEdit) {
        return Err(refused("status", ProposalRefusal::NotAccepted));
    }
    let def = definition(st, &p.target).await?;
    let snapshot = def.snapshot();
    let rev = match revert_proposal(&p, &snapshot) {
        Ok(patched) => def.write(st, patched, VersionOrigin::Restore).await?,
        // Written but not recorded (the daemon stopped between the two): complete the record.
        Err(ProposalRefusal::Changed(t)) => {
            let held = target_value(&p.target, &snapshot).ok().flatten();
            match def.latest(st) {
                Some(v) if held == p.before && v.origin == Some(VersionOrigin::Restore) => {
                    v.revision
                }
                _ => return Err(refused("applied", ProposalRefusal::Changed(t))),
            }
        }
        Err(r) => return Err(refused("applied", r)),
    };
    Ok(Proposal {
        status: S::Undone,
        undo_revision: (rev > 0).then_some(rev),
        settled_at_utc_ms: Some(now),
        ..p
    })
}

/// What a value may not hold, whoever wrote it: a control character (but a line break or a tab), a
/// key shape or a key variable with a value (the secret scan's sentence, which names the field,
/// never the value). A hidden character it adds is refused by the engine's patch.
fn writable(field: &str, value: &str) -> ApiResult<()> {
    if value
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
    {
        let msg = "The value holds control characters, which are not written into a definition.";
        return Err(field_err(field, "control_characters", msg));
    }
    let named: serde_json::Map<String, serde_json::Value> =
        std::iter::once((field.to_owned(), value.into())).collect();
    ensure_no_secret(&named).map_err(|e| Spec002ApiError::unprocessable(e.message.clone(), vec![e]))
}

/// A model or an effort must be listed by the catalog the daemon serves for the agent's CLI; an
/// effort for the agent's model (the CLI's default when unset), or any model when that one is not.
async fn listed(
    st: &AppState,
    def: &Def,
    target: &ProposalTarget,
    field: &str,
    value: &str,
) -> ApiResult<()> {
    let model = matches!(target, ProposalTarget::AgentModel { .. });
    let effort = matches!(target, ProposalTarget::AgentEffort { .. });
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
    let catalogs = routes::catalogs(st).await?;
    let catalog = catalogs.get(provider);
    let entries = catalog.into_iter().flat_map(|c| &c.entries);
    let active: Vec<_> = entries
        .filter(|e| e.removed != Some(true))
        .map(|e| &e.model)
        .collect();
    let default = catalog.and_then(|c| c.default_model.as_deref());
    let current = Some(current.as_str()).filter(|m| !m.is_empty()).or(default);
    let of = |m: &HarnessModelDef| Some(m.id.as_str()) == current;
    let known = active.iter().any(|m| of(m));
    let found = if model {
        active.iter().any(|m| m.id == value)
    } else {
        let mut pool = active.iter().filter(|m| !known || of(m));
        pool.any(|m| m.efforts.iter().any(|e| e.as_str() == value))
    };
    if found {
        return Ok(());
    }
    let what = if model { "model" } else { "effort" };
    let msg = format!("The {what} '{value}' is not in the catalog of {provider}.");
    Err(field_err(field, "not_in_catalog", msg))
}

/// A refusal of the engine as the answer the panel reads; none quotes the value.
fn refused(field: &str, r: ProposalRefusal) -> Spec002ApiError {
    use ProposalRefusal as R;
    let msg = r.to_string();
    let code = match r {
        R::NoSuchTarget(_) | R::NotSettable(_) => {
            return conflict("target", "target_changed", GONE);
        }
        R::Changed(_) => return conflict("target", "target_changed", &msg),
        R::NotAccepted => return conflict("status", "not_accepted", &msg),
        R::NoChange(_) => "no_change",
        R::EmptyValue(_) => "empty",
        R::OutOfRange { .. } => "out_of_range",
        R::UnsafeId(_) => "unsafe_id",
        R::Secret { .. } => "forbidden_secret",
        R::HiddenCharacter(_) => return field_err(field, "hidden_character", HIDDEN),
        R::ControlCharacter(_) => "control_characters",
        R::ProgramLimit(_) => "not_saved_here",
        R::ReplyTooLarge
        | R::ReplyNotReadable
        | R::TooManyProposals { .. }
        | R::Malformed(_)
        | R::DuplicateTarget(_) => "invalid",
    };
    field_err(field, code, msg)
}

/// A failure of the daemon itself answers one sentence; its text (a path, SQL) stays in the log.
fn plain(err: Spec002ApiError) -> Spec002ApiError {
    if err.0.status < 500 {
        return err;
    }
    tracing::warn!(error = %err.0.detail, "a proposal could not be settled");
    Spec002ApiError::internal("The proposal could not be settled: try again.")
}

/// `ProposalSettled` in the reviewed session (an experiment's proposal has none), committed before
/// it is broadcast; when it cannot be logged, the settled record stands and the miss is logged.
async fn log(st: &AppState, root: &Path, p: &Proposal) {
    let ProposalEvidence::Session { session_id, .. } = &p.evidence else {
        return;
    };
    let revision = match p.status {
        S::Undone => p.undo_revision,
        S::Accepted | S::AcceptedAfterEdit => p.produced_revision,
        S::Refused | S::Pending => None,
    };
    let (proposal_id, status) = (p.proposal_id.clone(), p.status);
    let settled = SessionEvent::ProposalSettled {
        proposal_id,
        status,
        revision,
    };
    let event = NewEvent::session(session_id.clone(), None, settled);
    let missed = match st.workspaces.open(root).await {
        Ok(ws) => ws
            .db()
            .event_store()
            .append(event)
            .await
            .err()
            .map(|e| e.to_string()),
        Err(e) => Some(e.to_string()),
    };
    if let Some(error) = missed {
        tracing::warn!(%error, "a settled proposal was not logged in its session");
    }
}

/// Where a target's setting lives, and which runs bear on it.
enum Behind<'t> {
    Agent(&'t AgentId),
    /// A flow's node; `None`: the whole flow (a loop's round limit bears on all of its steps).
    Nodes(&'t FlowId, Option<&'t NodeId>),
    Line(&'t FlowId, &'t str),
}

fn behind(target: &ProposalTarget) -> Behind<'_> {
    use ProposalLimit as L;
    use ProposalTarget as T;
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

/// The one definition a target lives in, read once under the definition lock.
enum Def {
    Agent(Option<WorkspaceListEntry>, Box<AgentProfile>),
    Flow(Box<FlowGraph>),
}

/// The definition `target` lives in, as saved now; 409 `target_changed` when it is gone.
async fn definition(st: &AppState, target: &ProposalTarget) -> ApiResult<Def> {
    let gone = || conflict("target", "target_changed", GONE);
    match behind(target) {
        Behind::Agent(id) => match find_agent_location(st, id, true).await? {
            WorkspaceSearch::Found((entry, agent)) => Ok(Def::Agent(entry, Box::new(agent))),
            WorkspaceSearch::NotFound => Err(gone()),
            WorkspaceSearch::Unavailable(u) => Err(WorkspaceUnavailable::many_into_api_error(&u)),
        },
        Behind::Nodes(id, _) | Behind::Line(id, _) => {
            let flow = st.db.get_flow(id).await?;
            flow.map(|f| Def::Flow(Box::new(f))).ok_or_else(gone)
        }
    }
}

impl Def {
    fn snapshot(&self) -> ReviewSnapshot<'_> {
        let (agents, flows) = match self {
            Self::Agent(_, agent) => (std::slice::from_ref(&**agent), &[][..]),
            Self::Flow(flow) => (&[][..], std::slice::from_ref(&**flow)),
        };
        ReviewSnapshot { agents, flows }
    }

    /// The latest version in the definition's history.
    fn latest(&self, st: &AppState) -> Option<StoredVersionFile> {
        let dir = match self {
            Self::Agent(entry, a) => agent_history_dir_for(&st.data_dir, entry.as_ref(), &a.id),
            Self::Flow(f) => flow_history_dir(&st.data_dir, &f.id),
        };
        read_versions_ascending(&dir.ok()?).pop()
    }

    /// Saves `patched` by the path `PUT` takes for this definition, `origin` on its version; the
    /// revision written.
    async fn write(
        self,
        st: &AppState,
        patched: PatchedDefinition,
        origin: VersionOrigin,
    ) -> ApiResult<u32> {
        match (self, patched) {
            (Self::Agent(entry, _), PatchedDefinition::Agent(mut agent)) => {
                agent.updated_at_utc_ms =
                    now_utc_ms().max(agent.created_at_utc_ms.saturating_add(1));
                // As with any edit, a plugin's agent becomes the user's own copy (PLUGDEF-01).
                let own = |meta| AgentUiMetadata {
                    source_plugin_id: None,
                    ..meta
                };
                agent.ui_meta = agent.ui_meta.map(own);
                let save = save_agent(st, entry.as_ref(), *agent, true, None, Some(origin));
                Ok(Box::pin(save).await?.1)
            }
            (Self::Flow(_), PatchedDefinition::Flow(graph)) => {
                let save = save_flow_update(st, *graph, Some(origin));
                Ok(Box::pin(save).await?.1)
            }
            (Self::Agent(..), PatchedDefinition::Flow(_))
            | (Self::Flow(_), PatchedDefinition::Agent(_)) => Err(Spec002ApiError::internal(
                "The proposal's target is not the definition read",
            )),
        }
    }
}

/// What each accepted or undone proposal changed: its target's work runs since the previous
/// accepted or undone change of the same target and before its acceptance, and from then until its
/// undo or the next such change, each outcome its own count; `None` for the others, and when the
/// runs cannot be read. A read: the workspace's store is looked up, never opened to write.
pub(super) async fn impacts(
    st: &AppState,
    root: &Path,
    store: &LabStore,
    all: &[Proposal],
) -> Vec<Option<ProposalImpact>> {
    let lookup = st.workspaces.lookup(root).await;
    let (Ok(WorkspaceLookup::Open(ws)), Ok(every)) =
        (lookup, proposals::proposals(store, None).await)
    else {
        return vec![None; all.len()];
    };
    let mut out = Vec::with_capacity(all.len());
    for p in all {
        let [Some(at), undone] = changes(p) else {
            out.push(None);
            continue;
        };
        let near = every
            .iter()
            .filter(|q| q.target == p.target && q.proposal_id != p.proposal_id);
        let times: Vec<i64> = near.flat_map(changes).flatten().collect();
        let since = times.iter().copied().filter(|t| *t < at).max();
        let until = times
            .iter()
            .copied()
            .filter(|t| *t > at)
            .chain(undone)
            .min();
        // A round limit's or a talk line's runs are those around it: no rate is drawn from them.
        let runs_around = matches!(behind(&p.target), Behind::Nodes(_, None) | Behind::Line(..));
        let found = samples(st, ws.db(), &p.target).await;
        let found = found.inspect_err(|error| tracing::warn!(%error, "an impact was not read"));
        out.push(found.ok().map(|s| ProposalImpact {
            runs_around,
            ..compute_proposal_impact(&s, since, at, until)
        }));
    }
    out
}

/// When `p` changed its target: its acceptance (once accepted) and its undo.
fn changes(p: &Proposal) -> [Option<i64>; 2] {
    let counted = matches!(p.status, S::Accepted | S::AcceptedAfterEdit | S::Undone);
    let undone = p.settled_at_utc_ms.filter(|_| p.status == S::Undone);
    [p.accepted_at_utc_ms.filter(|_| counted), undone]
}

async fn samples(
    st: &AppState,
    db: &WorkspaceDb,
    target: &ProposalTarget,
) -> Result<Vec<ImpactSample>, DaemonError> {
    let (agent, flow, nodes) = match behind(target) {
        Behind::Agent(id) => (Some(id.as_str()), None, None),
        Behind::Nodes(flow, node) => (
            None,
            Some(flow.as_str()),
            node.map(|n| vec![n.as_str().to_owned()]),
        ),
        Behind::Line(flow, line) => {
            let lines = st
                .db
                .get_flow(flow)
                .await?
                .and_then(|g| g.ui_meta?.talk_lines);
            let line = lines.into_iter().flatten().find(|l| l.id == line);
            let ends = line.map(|l| vec![l.from_node.to_string(), l.to_node.to_string()]);
            (None, Some(flow.as_str()), Some(ends.unwrap_or_default()))
        }
    };
    let nodes = nodes.map(|n| serde_json::to_string(&n)).transpose()?;
    let query = sqlx::query(SAMPLES).bind(agent).bind(flow).bind(nodes);
    let flag = |r: &sqlx::sqlite::SqliteRow, k: &str| r.try_get::<i64, _>(k).map(|n| n != 0);
    let rows = query.fetch_all(db.pool()).await?;
    let sample = |r: &sqlx::sqlite::SqliteRow| -> Result<ImpactSample, DaemonError> {
        Ok(ImpactSample {
            started_at_utc_ms: r.try_get("started_at_utc_ms")?,
            succeeded: flag(r, "succeeded")?,
            output_refused: flag(r, "refused")?,
            stuck: flag(r, "stuck")?,
            moved: flag(r, "moved")?,
        })
    };
    rows.iter().map(sample).collect()
}
