//! Card run intervals and the session estimate (FTR-ESTIMATE). When a card's run ends, the
//! driver copies each invocation of that run from `invocations` into `card_run_intervals` in the
//! workspace store; [`refresh_session_estimate`] keeps `card_done` with the Board and the
//! session's estimate current, from the driver and from every route that changes cards without
//! the driver. [`session_estimate`] needs neither, so a read-only route computes the same thing.
//!
//! An invocation's clock starts after its run slot is granted and stops when its CLI ends, so a
//! wait in line, a breakpoint hold, Human Review, a wait for an answer and a pause all lie
//! outside every row: a row's span is active work as it is.

use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroU32,
};

use flow_contracts::{
    AgentId, AgentOverride, BoardColumn, CardId, CardSize, FlowConfigFile, FlowEngineBackend,
    FlowGraph, FlowId, FlowTurnDef, HarnessId, HarnessRegistry, ModelPrice, NodeId, NodeKind,
    ProjectFlowBinding, ProjectId, RunId, Session, SessionCard, SessionEvent, SessionId, StepMode,
    session_runtime::{CardActual, CardEstimate, SessionEstimate, UsdMissing},
};
use flow_engine::session_engine::{
    decide::CardsAtOnce,
    estimates::{
        CardContext, DoneCardSample, Span, estimate_card, estimate_session,
        merge_overlapping_intervals,
    },
    routing::route_of,
    run_graph::session_run_graph,
    waves::compute_waves,
};
use flow_engine::{TurnRoundFlowEngine, project_rules::apply_slot_assignments};
use sqlx::{Row, SqlitePool};

use crate::{
    error::DaemonError, run_manager::RunManager, session_driver::commit_session_event,
    workspace_stores::WorkspaceStore,
};

/// One row of `card_run_intervals`: one invocation of a finished run of a card.
#[derive(Clone, Debug, PartialEq)]
pub struct IntervalRow {
    pub session_id: SessionId,
    pub card_id: CardId,
    pub run_id: RunId,
    pub size: CardSize,
    pub harness_id: Option<HarnessId>,
    pub model: Option<String>,
    pub started_at_utc_ms: i64,
    pub ended_at_utc_ms: i64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    /// The invocation reported no tokens at all.
    pub usage_missing: bool,
    pub project_id: Option<ProjectId>,
    pub flow_id: Option<FlowId>,
    pub agent_id: Option<AgentId>,
    /// The card is in Done.
    pub card_done: bool,
}

/// The CLI and the model of each agent with a CLI.
pub type AgentClis = BTreeMap<AgentId, (HarnessId, String)>;

/// The agent a node of the session's graph runs, with its harness and model as far as the
/// session knows them (`None` when it does not: a model is never guessed).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NodeAgent {
    pub agent_id: Option<AgentId>,
    pub harness_id: Option<HarnessId>,
    pub model: Option<String>,
}

const fn size_label(size: CardSize) -> &'static str {
    match size {
        CardSize::S => "S",
        CardSize::M => "M",
        CardSize::L => "L",
    }
}

fn parse_size(label: &str) -> Option<CardSize> {
    match label {
        "S" => Some(CardSize::S),
        "M" => Some(CardSize::M),
        "L" => Some(CardSize::L),
        _ => None,
    }
}

fn to_u64(value: i64) -> u64 {
    u64::try_from(value).unwrap_or(0)
}

/// Stores one row per invocation of the finished run `run_id` of `card_id`, and of the card's
/// earlier runs that never finished (cut by a pause, a stop or a restart: the run that replaced
/// them did not repeat their work, so it is the card's too). A run whose rows are already there
/// adds nothing (one statement: a repeat inserts nothing), and a run still going is left for
/// its own end. A run cut before any agent started has no invocation. Returns the rows stored.
///
/// # Errors
/// The store refused the write.
pub async fn insert_run_intervals(
    pool: &SqlitePool,
    session: &Session,
    (card_id, run_id): (&CardId, &RunId),
    harness_of: &BTreeMap<AgentId, HarnessId>,
) -> Result<u64, sqlx::Error> {
    let Some(card) = session.cards.iter().find(|c| &c.id == card_id) else {
        return Ok(0);
    };
    let harnesses: BTreeMap<&str, &str> = (harness_of.iter())
        .map(|(a, h)| (a.as_str(), h.as_str()))
        .collect();
    let harnesses = serde_json::to_string(&harnesses).unwrap_or_else(|_| "{}".to_owned());
    let done = sqlx::query(
        "INSERT INTO card_run_intervals (session_id, card_id, run_id, card_size, harness_id, \
         model, started_at_utc_ms, ended_at_utc_ms, input_tokens, output_tokens, \
         cache_read_tokens, usage_missing, project_id, flow_id, agent_id, card_done) \
         SELECT ?1, ?2, i.run_id, ?3, (SELECT h.value FROM json_each(?4) h WHERE h.key = i.agent_id), \
         (SELECT CASE WHEN COUNT(*) = 1 THEN NULLIF(TRIM(MAX(u.model)), '') END \
          FROM invocation_usage u WHERE u.invocation_id = i.id), \
         i.started_at_utc_ms, i.started_at_utc_ms + i.duration_ms, i.input_tokens, i.output_tokens, \
         (SELECT COALESCE(SUM(u.cached_input_tokens), 0) FROM invocation_usage u \
          WHERE u.invocation_id = i.id), \
         i.input_tokens + i.output_tokens = 0, ?5, ?6, i.agent_id, ?7 \
         FROM invocations i WHERE (i.run_id = ?8 OR (i.session_id = ?1 AND i.card_id = ?2 \
          AND NOT EXISTS (SELECT 1 FROM runs r WHERE r.id = i.run_id AND r.status IN (?9, ?10)))) \
         AND NOT EXISTS (SELECT 1 FROM card_run_intervals c WHERE c.run_id = i.run_id) \
         ORDER BY i.started_at_utc_ms, i.id",
    )
    .bind(session.id.as_str())
    .bind(card_id.as_str())
    .bind(size_label(card.size))
    .bind(harnesses)
    .bind(session.project_id.as_ref().map(ProjectId::as_str))
    .bind(session.flow_id.as_ref().map(FlowId::as_str))
    .bind(card.column == BoardColumn::Done)
    .bind(run_id.as_str())
    .bind(crate::db::run_status_to_str(flow_contracts::RunStatus::Queued))
    .bind(crate::db::run_status_to_str(flow_contracts::RunStatus::Running))
    .execute(pool)
    .await?;
    Ok(done.rows_affected())
}

/// Makes `card_done` of every row of `session` whose card it still has say whether that card
/// is in Done now: the rows of a deleted card stay as they were, like those of a deleted session.
///
/// # Errors
/// The store refused the write.
pub async fn sync_card_done(pool: &SqlitePool, session: &Session) -> Result<(), sqlx::Error> {
    let ids = |done_only: bool| {
        let ids: Vec<&str> = (session.cards.iter())
            .filter(|c| !done_only || c.column == BoardColumn::Done)
            .map(|c| c.id.as_str())
            .collect();
        serde_json::to_string(&ids).unwrap_or_else(|_| "[]".to_owned())
    };
    sqlx::query(
        "UPDATE card_run_intervals SET card_done = (card_id IN (SELECT value FROM json_each(?1))) \
         WHERE session_id = ?2 AND card_id IN (SELECT value FROM json_each(?3))",
    )
    .bind(ids(true))
    .bind(session.id.as_str())
    .bind(ids(false))
    .execute(pool)
    .await
    .map(|_| ())
}

/// The session's active work in seconds: the spans of all its rows, Done or not, with work side
/// by side counted once.
///
/// # Errors
/// The store could not be read.
pub(crate) async fn session_active_secs(
    pool: &SqlitePool,
    session_id: &SessionId,
) -> Result<u64, sqlx::Error> {
    let rows: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT started_at_utc_ms, ended_at_utc_ms FROM card_run_intervals WHERE session_id = ?1",
    )
    .bind(session_id.as_str())
    .fetch_all(pool)
    .await?;
    let spans: Vec<Span> = (rows.into_iter())
        .map(|(start_ms, end_ms)| Span { start_ms, end_ms })
        .collect();
    Ok(merge_overlapping_intervals(&spans, &[]) / 1_000)
}

/// The columns of an [`IntervalRow`], as [`read_rows`] reads them.
macro_rules! row_columns {
    () => {
        "session_id, card_id, run_id, card_size, harness_id, model, started_at_utc_ms, \
         ended_at_utc_ms, input_tokens, output_tokens, cache_read_tokens, usage_missing, \
         project_id, flow_id, agent_id, card_done"
    };
}

/// This workspace's Done cards as estimate history.
///
/// # Errors
/// The store could not be read.
pub async fn load_history(pool: &SqlitePool) -> Result<Vec<DoneCardSample>, sqlx::Error> {
    let rows = sqlx::query(concat!(
        "SELECT ",
        row_columns!(),
        " FROM card_run_intervals WHERE card_done = 1 ORDER BY id"
    ))
    .fetch_all(pool)
    .await?;
    Ok(done_samples(&read_rows(rows)?))
}

/// Rows selected with `row_columns!()`; a row of an unknown size is left out.
fn read_rows(rows: Vec<sqlx::sqlite::SqliteRow>) -> Result<Vec<IntervalRow>, sqlx::Error> {
    let mut read = Vec::with_capacity(rows.len());
    for row in rows {
        let text = |column: &str| row.try_get::<Option<String>, _>(column);
        let size: String = row.try_get("card_size")?;
        let Some(size) = parse_size(&size) else {
            continue;
        };
        read.push(IntervalRow {
            session_id: SessionId::new(row.try_get::<String, _>("session_id")?),
            card_id: CardId::new(row.try_get::<String, _>("card_id")?),
            run_id: RunId::new(row.try_get::<String, _>("run_id")?),
            size,
            harness_id: text("harness_id")?.map(HarnessId::new),
            model: text("model")?,
            started_at_utc_ms: row.try_get("started_at_utc_ms")?,
            ended_at_utc_ms: row.try_get("ended_at_utc_ms")?,
            input_tokens: to_u64(row.try_get("input_tokens")?),
            output_tokens: to_u64(row.try_get("output_tokens")?),
            cache_read_tokens: to_u64(row.try_get("cache_read_tokens")?),
            usage_missing: row.try_get("usage_missing")?,
            project_id: text("project_id")?.map(ProjectId::new),
            flow_id: text("flow_id")?.map(FlowId::new),
            agent_id: text("agent_id")?.map(AgentId::new),
            card_done: row.try_get("card_done")?,
        });
    }
    Ok(read)
}

/// What each card `session` has now took so far, from every row of its runs (a card with no
/// row has no entry). Read only.
///
/// # Errors
/// The store could not be read.
pub async fn load_actuals(
    pool: &SqlitePool,
    session: &Session,
    registry: &dyn HarnessRegistry,
) -> Result<BTreeMap<CardId, CardActual>, sqlx::Error> {
    let rows = sqlx::query(concat!(
        "SELECT ",
        row_columns!(),
        " FROM card_run_intervals WHERE session_id = ?1 ORDER BY id"
    ))
    .bind(session.id.as_str())
    .fetch_all(pool)
    .await?;
    let cards: BTreeSet<&CardId> = session.cards.iter().map(|c| &c.id).collect();
    let rows: Vec<IntervalRow> = (read_rows(rows)?.into_iter())
        .filter(|r| cards.contains(&r.card_id))
        .collect();
    Ok(card_actuals(&rows, |h, m| model_price(registry, h, m)))
}

/// Each card's actual in `rows`: spans merged (work side by side counts once), tokens summed,
/// the runs that reported no usage named. USD is the sum of the rows at `price_of` (harness,
/// model); `None` with `UsageMissing` when a run reported no usage, else with `NoPrice` when a
/// row with tokens has no model or its model no price.
#[must_use]
pub fn card_actuals(
    rows: &[IntervalRow],
    price_of: impl Fn(Option<&HarnessId>, Option<&str>) -> Option<ModelPrice>,
) -> BTreeMap<CardId, CardActual> {
    let mut by_card: BTreeMap<&CardId, Vec<&IntervalRow>> = BTreeMap::new();
    for row in rows {
        by_card.entry(&row.card_id).or_default().push(row);
    }
    let actual = |runs: Vec<&IntervalRow>| {
        let spans: Vec<Span> = (runs.iter())
            .map(|r| Span {
                start_ms: r.started_at_utc_ms,
                end_ms: r.ended_at_utc_ms,
            })
            .collect();
        let sum = |of: fn(&IntervalRow) -> u64| {
            runs.iter().map(|r| of(r)).fold(0_u64, u64::saturating_add)
        };
        let missing: Vec<RunId> = (runs.iter().filter(|r| r.usage_missing))
            .map(|r| r.run_id.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let mut usd = Ok(0.0);
        for row in runs.iter().filter(|r| sum_tokens(r) > 0) {
            let price = price_of(row.harness_id.as_ref(), row.model.as_deref());
            match (price, &mut usd) {
                (Some(p), Ok(total)) => {
                    let cached = p.cached_input.unwrap_or(p.input);
                    *total += (row.input_tokens as f64 * p.input
                        + row.cache_read_tokens as f64 * cached
                        + row.output_tokens as f64 * p.output)
                        / 1_000_000.0;
                }
                (None, Ok(_)) => usd = Err(row.model.clone()),
                (Some(_) | None, Err(_)) => {}
            }
        }
        let (usd, usd_missing) = if missing.is_empty() {
            match usd {
                Ok(total) => (Some(total), None),
                Err(model) => (None, Some(UsdMissing::NoPrice { model })),
            }
        } else {
            let run_ids = missing.clone();
            (None, Some(UsdMissing::UsageMissing { run_ids }))
        };
        CardActual {
            active_secs: merge_overlapping_intervals(&spans, &[]).saturating_add(500) / 1000,
            input_tokens: sum(|r| r.input_tokens),
            output_tokens: sum(|r| r.output_tokens),
            cache_read_tokens: sum(|r| r.cache_read_tokens),
            usd,
            usd_missing,
            runs_missing_usage: missing,
        }
    };
    (by_card.into_iter())
        .map(|(id, runs)| (id.clone(), actual(runs)))
        .collect()
}

fn sum_tokens(row: &IntervalRow) -> u64 {
    (row.input_tokens)
        .saturating_add(row.output_tokens)
        .saturating_add(row.cache_read_tokens)
}

/// The price per million tokens of `model` in the definition file of `harness`, if it sets one.
#[must_use]
pub fn model_price(
    registry: &dyn HarnessRegistry,
    harness: Option<&HarnessId>,
    model: Option<&str>,
) -> Option<ModelPrice> {
    let model = model?;
    (registry.descriptor(harness?)?.models.into_iter())
        .find(|m| m.id == model)
        .and_then(|m| m.price_per_mtok)
}

/// One sample per Done card in `rows` (oldest row first): its rows' spans merged, tokens
/// summed, the runs that reported no usage named; agent and model from its earliest row (the
/// owner works first, a QA or review agent later), size, project and flow from its latest.
#[must_use]
pub fn done_samples(rows: &[IntervalRow]) -> Vec<DoneCardSample> {
    let mut by_card: BTreeMap<&CardId, Vec<&IntervalRow>> = BTreeMap::new();
    for row in rows.iter().filter(|row| row.card_done) {
        by_card.entry(&row.card_id).or_default().push(row);
    }
    by_card
        .into_values()
        .filter_map(|runs| {
            let latest = *runs.last()?;
            let first = *runs.iter().min_by_key(|r| r.started_at_utc_ms)?;
            let spans: Vec<Span> = (runs.iter())
                .map(|r| Span {
                    start_ms: r.started_at_utc_ms,
                    end_ms: r.ended_at_utc_ms,
                })
                .collect();
            let sum = |of: fn(&IntervalRow) -> u64| {
                runs.iter().map(|r| of(r)).fold(0_u64, u64::saturating_add)
            };
            Some(DoneCardSample {
                session_id: latest.session_id.clone(),
                project_id: latest.project_id.clone(),
                flow_id: latest.flow_id.clone(),
                agent_id: first.agent_id.clone(),
                model: first.model.clone(),
                size: latest.size,
                active_ms: merge_overlapping_intervals(&spans, &[]),
                input_tokens: sum(|r| r.input_tokens),
                output_tokens: sum(|r| r.output_tokens),
                cache_read_tokens: sum(|r| r.cache_read_tokens),
                runs_missing_usage: (runs.iter())
                    .filter(|r| r.usage_missing)
                    .map(|r| r.run_id.clone())
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect(),
            })
        })
        .collect()
}

/// The agent of `node_id`, its harness and model: the node's own and the session's overrides
/// (the session's last), else the agent's CLI and model (`clis`), else the model its turns
/// name (with no session: the node's own override only).
#[must_use]
pub fn node_agent(
    session: Option<&Session>,
    graph: &FlowGraph,
    node_id: &NodeId,
    clis: &AgentClis,
) -> NodeAgent {
    let node = graph.nodes.iter().find(|n| &n.id == node_id);
    let (agent_id, own) = match node.map(|n| &n.kind) {
        Some(NodeKind::Agent {
            agent_id,
            overrides,
            ..
        }) => (agent_id.clone(), overrides.as_ref()),
        Some(
            NodeKind::Start {}
            | NodeKind::End {}
            | NodeKind::Input { .. }
            | NodeKind::Code { .. }
            | NodeKind::Harness { .. }
            | NodeKind::LoopController { .. }
            | NodeKind::Router { .. }
            | NodeKind::SubFlow { .. },
        )
        | None => (None, None),
    };
    let Some(id) = agent_id else {
        return NodeAgent::default();
    };
    let snap = session.and_then(|s| s.launch_snapshot.as_ref());
    let changes = (snap
        .and_then(|s| s.node_overrides.as_ref())
        .into_iter()
        .flatten())
    .filter(|o| &o.node_id == node_id)
    .map(|o| &o.changes);
    let layers: Vec<&AgentOverride> = own.into_iter().chain(changes).collect();
    let cli = clis.get(&id);
    let harness_id = (layers.iter().rev().find_map(|o| o.provider.clone()))
        .or_else(|| cli.map(|(h, _)| h.clone()));
    let named = (session.into_iter())
        .flat_map(|s| s.turns.iter().flat_map(|t| t.agents.iter()))
        .find(|a| a.agent_id.as_ref() == Some(&id))
        .map(|a| a.model_label.clone());
    let own = layers.iter().rev().find_map(|o| o.model.clone());
    let model = [own, cli.map(|(_, m)| m.clone()), named]
        .into_iter()
        .flatten()
        .find(|m| !m.trim().is_empty());
    NodeAgent {
        agent_id: Some(id),
        harness_id,
        model,
    }
}

/// The estimate of the session's cards still to do (every card not in Done), in the plan's
/// waves (cards in none last), or `None` for a session without cards. A card's agent is the
/// owner its route gives at the session's first per-card step, as the session's project
/// assigns it (`bindings`, as at run start); a card with none is unestimated.
#[must_use]
pub fn session_estimate(
    session: &Session,
    history: &[DoneCardSample],
    (clis, bindings): (&AgentClis, &[ProjectFlowBinding]),
    registry: &dyn HarnessRegistry,
    now_utc_ms: i64,
) -> Option<SessionEstimate> {
    if session.cards.is_empty() {
        return None;
    }
    let snap = session.launch_snapshot.as_ref();
    let steps = snap.map_or_default(|s| s.flow.turns.as_slice());
    let plan = compute_waves(
        session.id.clone(),
        &session.cards,
        steps,
        CardsAtOnce::of(session),
    );
    let id_of = |code: &String| (session.cards.iter().find(|c| &c.code == code)).map(|c| &c.id);
    let mut waves: Vec<Vec<CardId>> = (plan.waves.iter())
        .map(|w| w.card_codes.iter().filter_map(id_of).cloned().collect())
        .collect();
    let placed: BTreeSet<CardId> = waves.iter().flatten().cloned().collect();
    let to_do = || (session.cards.iter()).filter(|c| c.column != BoardColumn::Done);
    waves.push(
        to_do()
            .filter(|c| !placed.contains(&c.id))
            .map(|c| c.id.clone())
            .collect(),
    );
    let cards = estimate_cards(session, to_do(), history, (clis, bindings), registry);
    let slots = plan.max_parallel_cards.unwrap_or(NonZeroU32::MIN);
    Some(estimate_session(&waves, &cards, slots, now_utc_ms))
}

/// The estimate of each of `cards` (of `session`) that has one: its agent is the owner its
/// route gives at the session's first per-card step, as the project assigns it; a card with
/// none is unestimated.
pub(crate) fn estimate_cards<'a>(
    session: &Session,
    to_do: impl Iterator<Item = &'a SessionCard>,
    history: &[DoneCardSample],
    (clis, bindings): (&AgentClis, &[ProjectFlowBinding]),
    registry: &dyn HarnessRegistry,
) -> BTreeMap<CardId, CardEstimate> {
    let snap = session.launch_snapshot.as_ref();
    let steps = snap.map_or_default(|s| s.flow.turns.as_slice());
    let graph = snap.and_then(|s| session_run_graph(s).ok()).map(|mut g| {
        apply_slot_assignments(&mut g, bindings);
        g
    });
    let step = first_per_card_step(steps);
    let mut cards = BTreeMap::new();
    for card in to_do {
        let (Some(graph), Some(step)) = (graph.as_ref(), step) else {
            break;
        };
        let routes = route_of(
            graph,
            &step.id,
            card.owner_tag.as_deref(),
            card.folder_id.as_deref(),
        );
        let Some(owner) = routes.first() else {
            continue;
        };
        let agent = node_agent(Some(session), graph, &owner.node_id, clis);
        let defaults =
            (agent.harness_id.as_ref()).and_then(|h| Some((h, registry.estimate_defaults(h)?)));
        let price = model_price(registry, agent.harness_id.as_ref(), agent.model.as_deref());
        let context = CardContext {
            session_id: Some(&session.id),
            project_id: session.project_id.as_ref(),
            flow_id: session.flow_id.as_ref(),
            agent_id: agent.agent_id.as_ref(),
            model: agent.model.as_deref(),
            size: card.size,
            defaults: defaults.as_ref().map(|(h, d)| (*h, d)),
            price,
        };
        if let Some(estimate) = estimate_card(&context, history) {
            cards.insert(card.id.clone(), estimate);
        }
    }
    cards
}

/// The step of `steps` that works the cards: the first per-card step.
fn first_per_card_step(steps: &[FlowTurnDef]) -> Option<&FlowTurnDef> {
    (steps.iter())
        .filter(|s| s.step_mode == Some(StepMode::PerCardLoop))
        .min_by_key(|s| s.order_index)
}

/// The agent that will work the cards of `flow` before any session has them, found as
/// [`session_estimate`] finds a card's: the owner the route of the first per-card step gives a
/// card with no tag and no folder, as a project's `bindings` assign it. `None` when the flow
/// has no agent that works cards.
#[must_use]
pub fn flow_card_agent(
    flow: &FlowConfigFile,
    clis: &AgentClis,
    bindings: &[ProjectFlowBinding],
) -> Option<NodeAgent> {
    let mut graph = TurnRoundFlowEngine.compile_config_to_graph(flow).ok()?;
    apply_slot_assignments(&mut graph, bindings);
    let step = first_per_card_step(&flow.turns)?;
    let owner = route_of(&graph, &step.id, None, None).into_iter().next()?;
    let agent = node_agent(None, &graph, &owner.node_id, clis);
    agent.agent_id.is_some().then_some(agent)
}

/// `estimate` when it differs from `stored` apart from its time (or nothing is stored).
#[must_use]
pub fn changed(
    estimate: SessionEstimate,
    stored: Option<&SessionEstimate>,
) -> Option<SessionEstimate> {
    let same = stored.is_some_and(|stored| {
        SessionEstimate {
            computed_at_utc_ms: stored.computed_at_utc_ms,
            ..estimate.clone()
        } == *stored
    });
    (!same).then_some(estimate)
}

/// Keeps `card_done` with the Board, recomputes the session's estimate and, when it changed,
/// writes it (`first_estimate` once, status untouched) and logs `PlanEstimated`. The agents and
/// the project's slot assignments are read as a run start reads them. A failure is logged and
/// never fails the caller.
pub(crate) async fn refresh_session_estimate(
    store: &WorkspaceStore,
    runs: &RunManager,
    sid: &SessionId,
) {
    let refreshed = async {
        let root = &store.paths().workspace_root;
        let db = store.db();
        let Some(launched) = db.get_session(sid, None).await? else {
            return Ok(());
        };
        // Each agent on the CLI and model the session's layers give its node, as runs start.
        let (clis, bindings) = runs
            .session_agent_clis_and_bindings(root, &launched)
            .await?;
        for _ in 0..16 {
            let Some(mut session) = db.get_session(sid, None).await? else {
                return Ok(());
            };
            sync_card_done(db.pool(), &session).await?;
            let history = load_history(db.pool()).await?;
            let now = flow_contracts::now_utc_ms();
            let agents = (&clis, bindings.as_slice());
            let stored = session.current_estimate.as_ref();
            // A session whose last card is gone keeps no estimate of it.
            let none_left = || estimate_session(&[], &BTreeMap::new(), NonZeroU32::MIN, now);
            let estimate = session_estimate(&session, &history, agents, runs.harnesses(), now)
                .or_else(|| stored.map(|_| none_left()));
            let read_version = session.updated_at_utc_ms;
            let Some(estimate) = estimate.and_then(|e| changed(e, stored)) else {
                // A change since the read (a Board move) may have synced `card_done` before
                // this sync from the older session: then read and sync again.
                let fresh = db.get_session(sid, None).await?;
                if fresh.is_some_and(|s| s.updated_at_utc_ms != read_version) {
                    continue;
                }
                return Ok(());
            };
            // The first estimate is the first that could estimate a card.
            if session.first_estimate.is_none() && !estimate.cards.is_empty() {
                session.first_estimate = Some(estimate.clone());
            }
            session.current_estimate = Some(estimate.clone());
            session.updated_at_utc_ms = now;
            match db.update_session(&session, read_version).await {
                Err(DaemonError::Conflict { .. }) => {}
                written => {
                    written?;
                    let event = SessionEvent::PlanEstimated { estimate };
                    return commit_session_event(store, runs, sid, None, event).await;
                }
            }
        }
        Err(DaemonError::Internal(format!(
            "Session '{sid}' kept changing"
        )))
    };
    if let Err(err) = refreshed.await {
        tracing::warn!(session = %sid, error = %err, "session estimate not kept");
    }
}

/// [`refresh_session_estimate`] after a route saved `saved`, then the session as it is after
/// that (`saved` when it cannot be read again), so the route answers with the fresh estimate.
pub(crate) async fn refreshed_session(
    store: &WorkspaceStore,
    runs: &RunManager,
    saved: Session,
) -> Session {
    refresh_session_estimate(store, runs, &saved.id).await;
    let project = (saved.project_id.as_ref()).map(|p| (p, saved.project_name.as_str()));
    match store.db().get_session(&saved.id, project).await {
        Ok(Some(fresh)) => fresh,
        Ok(None) => saved,
        Err(err) => {
            tracing::warn!(session = %saved.id, error = %err, "session not read again");
            saved
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn row(card: &str, run: &str, span: (i64, i64), tokens: u64, done: bool) -> IntervalRow {
        IntervalRow {
            session_id: SessionId::new("ses_1"),
            card_id: CardId::new(card),
            run_id: RunId::new(run),
            size: CardSize::S,
            harness_id: Some(HarnessId::new("Hermes")),
            model: Some(format!("model-{run}")),
            started_at_utc_ms: span.0,
            ended_at_utc_ms: span.1,
            input_tokens: tokens,
            output_tokens: tokens,
            cache_read_tokens: 0,
            usage_missing: tokens == 0,
            project_id: None,
            flow_id: None,
            agent_id: Some(AgentId::new("agt")),
            card_done: done,
        }
    }

    #[test]
    fn rows_become_one_sample_per_done_card() {
        let rows = [
            // Two runs with a gate wait between them, and one overlapping the second.
            row("crd_a", "run_1", (0, 1_000), 10, true),
            row("crd_a", "run_2", (5_000, 6_000), 0, true),
            row("crd_a", "run_3", (5_500, 6_500), 5, true),
            row("crd_b", "run_4", (0, 9_000), 7, false),
        ];
        let samples = done_samples(&rows);
        let got: Vec<_> = (samples.iter())
            .map(|s| {
                let missing: Vec<&str> = s.runs_missing_usage.iter().map(RunId::as_str).collect();
                (
                    s.active_ms,
                    s.input_tokens,
                    s.output_tokens,
                    s.model.clone(),
                    missing,
                )
            })
            .collect();
        assert_eq!(
            got,
            [(2_500, 15, 15, Some("model-run_1".to_owned()), vec!["run_2"])]
        );
    }

    #[test]
    fn actuals_count_side_by_side_work_once_and_say_why_usd_is_missing() {
        let rows = [
            row("crd_a", "run_1", (0, 1_000), 10, false),
            row("crd_a", "run_2", (500, 2_000), 5, true),
            row("crd_b", "run_3", (0, 3_000), 7, false),
            row("crd_b", "run_4", (0, 500), 0, false),
            row("crd_c", "run_5", (0, 1_000), 4, false),
        ];
        let price = ModelPrice {
            input: 1.0,
            output: 3.0,
            cached_input: None,
            source: None,
            effective_date: None,
        };
        let actuals = card_actuals(&rows, |h, m| {
            (h.is_some() && m != Some("model-run_5")).then_some(price)
        });
        let got: Vec<_> = (actuals.iter())
            .map(|(id, a)| {
                let tokens = (a.input_tokens, a.output_tokens);
                let missing: Vec<&str> = a.runs_missing_usage.iter().map(RunId::as_str).collect();
                (
                    id.as_str(),
                    a.active_secs,
                    tokens,
                    a.usd,
                    a.usd_missing.clone(),
                    missing,
                )
            })
            .collect();
        let usage_missing = UsdMissing::UsageMissing {
            run_ids: vec![RunId::new("run_4")],
        };
        let no_price = UsdMissing::NoPrice {
            model: Some("model-run_5".to_owned()),
        };
        assert_eq!(
            got,
            [
                (
                    "crd_a",
                    2,
                    (15, 15),
                    Some(40.0 / 1e6 + 20.0 / 1e6),
                    None,
                    vec![]
                ),
                ("crd_b", 3, (7, 7), None, Some(usage_missing), vec!["run_4"]),
                ("crd_c", 1, (4, 4), None, Some(no_price), vec![]),
            ]
        );
    }

    fn session(column: &str) -> Result<Session, serde_json::Error> {
        let card = serde_json::json!({"id": "crd", "session_id": "ses", "code": "C-1", "title": "C",
            "brief": "", "column": column, "group_name": null, "tags": [], "depends_on_codes": [],
            "assigned_agent_name": null, "author_name": "A", "round": 1, "iteration": 1,
            "max_iterations": 3, "size": "M", "branch_name": null, "commits_count": 0,
            "passed_qa_first_try": false, "sent_back_count": 0, "total_tokens": 0, "updated_at_utc_ms": 1});
        serde_json::from_value(
            serde_json::json!({"id": "ses", "project_name": "P", "title": "S",
            "brief": "", "status": "Running", "yolo_enabled": false, "delivered_round": 0,
            "current_round": 1, "delivery_policy": "Manual", "commit_author_mode": "KeepAgentName",
            "turns": [], "cards": [card], "timeline": [], "assets": [],
            "created_at_utc_ms": 1, "updated_at_utc_ms": 1}),
        )
    }

    #[tokio::test]
    async fn a_runs_invocations_become_its_rows_once_and_the_owner_names_the_sample()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let db = crate::WorkspaceDb::connect(&dir.path().join("store.db")).await?;
        let pool = db.pool();
        // The QA agent works after the owner and reports two models.
        let invocations = [
            ("inv_qa", "agt_qa", 5_000, &["m-qa", "m-qa-2"][..]),
            ("inv_dev", "agt_dev", 1_000, &["m-dev"][..]),
        ];
        for (id, agent, start, models) in invocations {
            sqlx::query(
                "INSERT INTO invocations (id, run_id, node_id, agent_id, started_at_utc_ms, \
                 duration_ms, input_tokens, output_tokens) VALUES (?1, 'run_1', 'n', ?2, ?3, 2000, 5, 1)",
            )
            .bind(id)
            .bind(agent)
            .bind(start)
            .execute(pool)
            .await?;
            for model in models {
                sqlx::query(
                    "INSERT INTO invocation_usage (invocation_id, model, cached_input_tokens) \
                     VALUES (?1, ?2, 4)",
                )
                .bind(id)
                .bind(model)
                .execute(pool)
                .await?;
            }
        }
        let harness_of = BTreeMap::from([(AgentId::new("agt_dev"), HarnessId::new("Hermes"))]);
        let at = (&CardId::new("crd"), &RunId::new("run_1"));
        let done = session("Done")?;
        assert_eq!(insert_run_intervals(pool, &done, at, &harness_of).await?, 2);
        assert_eq!(insert_run_intervals(pool, &done, at, &harness_of).await?, 0);
        let rows: Vec<(Option<String>, Option<String>)> =
            sqlx::query_as("SELECT harness_id, model FROM card_run_intervals ORDER BY id")
                .fetch_all(pool)
                .await?;
        assert_eq!(
            rows,
            [
                (Some("Hermes".to_owned()), Some("m-dev".to_owned())),
                (None, None)
            ]
        );
        let history = load_history(pool).await?;
        let got: Vec<_> = (history.iter())
            .map(|s| {
                let agent = s.agent_id.as_ref().map(AgentId::as_str);
                let tokens = (s.input_tokens, s.cache_read_tokens);
                (agent, s.model.as_deref(), s.active_ms, tokens)
            })
            .collect();
        assert_eq!(got, [(Some("agt_dev"), Some("m-dev"), 4_000, (10, 12))]);
        // Taken out of Done on the Board: no longer history.
        sync_card_done(pool, &session("InProgress")?).await?;
        assert!(load_history(pool).await?.is_empty());
        // Back in Done, then deleted from the session: its rows stay history.
        sync_card_done(pool, &done).await?;
        let deleted = Session {
            cards: Vec::new(),
            ..done.clone()
        };
        sync_card_done(pool, &deleted).await?;
        assert_eq!(load_history(pool).await?.len(), 1);
        sync_card_done(pool, &session("InProgress")?).await?;
        // A run of the card that a pause cut never finishes: the card's next finished run takes
        // its work along. A run of the card that is still going keeps its work for its own end.
        for (id, run) in [
            ("inv_cut", "run_cut"),
            ("inv_live", "run_live"),
            ("inv_next", "run_2"),
        ] {
            sqlx::query(
                "INSERT INTO invocations (id, run_id, node_id, agent_id, session_id, card_id, \
                 started_at_utc_ms, duration_ms) VALUES (?1, ?2, 'n', 'agt_dev', 'ses', 'crd', 9000, 500)",
            )
            .bind(id)
            .bind(run)
            .execute(pool)
            .await?;
        }
        sqlx::query(
            "INSERT INTO runs (id, flow_id, flow_snapshot_json, status, started_at_ms) \
             VALUES ('run_live', 'flw', '{}', 'Running', 1)",
        )
        .execute(pool)
        .await?;
        let next = (&CardId::new("crd"), &RunId::new("run_2"));
        assert_eq!(
            insert_run_intervals(pool, &done, next, &harness_of).await?,
            2
        );
        let runs: Vec<(String,)> =
            sqlx::query_as("SELECT DISTINCT run_id FROM card_run_intervals ORDER BY run_id")
                .fetch_all(pool)
                .await?;
        let runs: Vec<&str> = runs.iter().map(|r| r.0.as_str()).collect();
        assert_eq!(runs, ["run_1", "run_2", "run_cut"]);
        Ok(())
    }
}
