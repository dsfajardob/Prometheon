//! Card run intervals and the session estimate (FTR-ESTIMATE). The driver stores one
//! `card_run_intervals` row per finished run of a card in the workspace store and keeps
//! `card_done` with the card's column; [`session_estimate`] turns the session and this
//! workspace's history into the estimate of its cards still to do, without the driver, so a
//! read-only route computes the same thing.
//!
//! Human Review, a wait for an answer, a pause and the queue lie outside every run, so a row's
//! span (run start to run end) is active work as it is.

use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroU32,
};

use flow_contracts::{
    AgentId, AgentOverride, BoardColumn, CardId, CardSize, FlowGraph, FlowId, HarnessId,
    HarnessRegistry, NodeId, NodeKind, ProjectId, RunDetailsResponse, RunId, Session, SessionId,
    StepId, StepMode, session_runtime::SessionEstimate,
};
use flow_engine::session_engine::{
    estimates::{
        CardContext, DoneCardSample, Span, estimate_card, estimate_session,
        merge_overlapping_intervals,
    },
    routing::route_of,
    run_graph::session_run_graph,
    waves::compute_waves,
};
use sqlx::{Row, SqlitePool};

/// One row of `card_run_intervals`: one finished run of a card.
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
    /// The run's nodes of the step reported no tokens at all.
    pub usage_missing: bool,
    pub project_id: Option<ProjectId>,
    pub flow_id: Option<FlowId>,
    pub agent_id: Option<AgentId>,
    /// The card is in Done.
    pub card_done: bool,
}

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

fn to_i64(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

fn to_u64(value: i64) -> u64 {
    u64::try_from(value).unwrap_or(0)
}

/// Stores one finished run of a card.
///
/// # Errors
/// The store refused the write.
pub async fn insert_interval(pool: &SqlitePool, row: &IntervalRow) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO card_run_intervals (session_id, card_id, run_id, card_size, harness_id, \
         model, started_at_utc_ms, ended_at_utc_ms, input_tokens, output_tokens, \
         cache_read_tokens, usage_missing, project_id, flow_id, agent_id, card_done) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
    )
    .bind(row.session_id.as_str())
    .bind(row.card_id.as_str())
    .bind(row.run_id.as_str())
    .bind(size_label(row.size))
    .bind(row.harness_id.as_ref().map(HarnessId::as_str))
    .bind(row.model.as_deref())
    .bind(row.started_at_utc_ms)
    .bind(row.ended_at_utc_ms)
    .bind(to_i64(row.input_tokens))
    .bind(to_i64(row.output_tokens))
    .bind(to_i64(row.cache_read_tokens))
    .bind(row.usage_missing)
    .bind(row.project_id.as_ref().map(ProjectId::as_str))
    .bind(row.flow_id.as_ref().map(FlowId::as_str))
    .bind(row.agent_id.as_ref().map(AgentId::as_str))
    .bind(row.card_done)
    .execute(pool)
    .await
    .map(|_| ())
}

/// Marks every row of `card_id` as in Done (`done`) or out of it.
///
/// # Errors
/// The store refused the write.
pub async fn set_card_done(
    pool: &SqlitePool,
    card_id: &CardId,
    done: bool,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE card_run_intervals SET card_done = ?1 WHERE card_id = ?2")
        .bind(done)
        .bind(card_id.as_str())
        .execute(pool)
        .await
        .map(|_| ())
}

/// This workspace's Done cards as estimate history.
///
/// # Errors
/// The store could not be read.
pub async fn load_history(pool: &SqlitePool) -> Result<Vec<DoneCardSample>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT session_id, card_id, run_id, card_size, harness_id, model, started_at_utc_ms, \
         ended_at_utc_ms, input_tokens, output_tokens, cache_read_tokens, usage_missing, \
         project_id, flow_id, agent_id, card_done FROM card_run_intervals \
         WHERE card_done = 1 ORDER BY id",
    )
    .fetch_all(pool)
    .await?;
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
    Ok(done_samples(&read))
}

/// One sample per Done card in `rows` (oldest row first): its runs' spans merged, tokens
/// summed, the runs that reported no usage named; size, model, agent, project and flow from
/// its latest row.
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
                agent_id: latest.agent_id.clone(),
                model: latest.model.clone(),
                size: latest.size,
                active_ms: merge_overlapping_intervals(&spans, &[]),
                input_tokens: sum(|r| r.input_tokens),
                output_tokens: sum(|r| r.output_tokens),
                cache_read_tokens: sum(|r| r.cache_read_tokens),
                runs_missing_usage: (runs.iter())
                    .filter(|r| r.usage_missing)
                    .map(|r| r.run_id.clone())
                    .collect(),
            })
        })
        .collect()
}

/// The agent of `node_id`, its harness and model: the node's own and the session's overrides
/// (the session's last), else the agent's CLI (`harness_of`) and the model its turns name.
#[must_use]
pub fn node_agent(
    session: &Session,
    graph: &FlowGraph,
    node_id: &NodeId,
    harness_of: &BTreeMap<AgentId, HarnessId>,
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
            | NodeKind::Router { .. },
        )
        | None => (None, None),
    };
    let Some(id) = agent_id else {
        return NodeAgent::default();
    };
    let snap = session.launch_snapshot.as_ref();
    let changes = (snap
        .and_then(|s| s.node_overrides.as_ref())
        .into_iter()
        .flatten())
    .filter(|o| &o.node_id == node_id)
    .map(|o| &o.changes);
    let layers: Vec<&AgentOverride> = own.into_iter().chain(changes).collect();
    let harness_id = (layers.iter().rev().find_map(|o| o.provider.clone()))
        .or_else(|| harness_of.get(&id).cloned());
    let named = (session.turns.iter().flat_map(|t| t.agents.iter()))
        .find(|a| a.agent_id.as_ref() == Some(&id))
        .map(|a| a.model_label.clone());
    let model = (layers.iter().rev().find_map(|o| o.model.clone()))
        .or(named)
        .filter(|m| !m.trim().is_empty());
    NodeAgent {
        agent_id: Some(id),
        harness_id,
        model,
    }
}

/// The row of a finished run of `card_id` at `step_id`, or `None` when the card is gone. Its
/// tokens are those of the run's nodes of the step; its agent is the step's first agent that
/// ran.
#[must_use]
pub fn interval_row(
    session: &Session,
    (graph, step_id, card_id): (&FlowGraph, &StepId, &CardId),
    details: &RunDetailsResponse,
    harness_of: &BTreeMap<AgentId, HarnessId>,
    now_utc_ms: i64,
) -> Option<IntervalRow> {
    let card = session.cards.iter().find(|c| &c.id == card_id)?;
    let in_step = |id: &NodeId| {
        let node = graph.nodes.iter().find(|n| &n.id == id);
        node.and_then(|n| n.ui_meta.as_ref())
            .and_then(|m| m.turn_id.as_ref())
            == Some(step_id)
    };
    let nodes: Vec<_> = details
        .nodes
        .iter()
        .filter(|n| in_step(&n.node_id))
        .collect();
    let agent = (nodes.iter())
        .map(|n| node_agent(session, graph, &n.node_id, harness_of))
        .find(|a| a.agent_id.is_some())
        .unwrap_or_default();
    let input = nodes.iter().map(|n| n.token_usage.input_tokens);
    let output = nodes.iter().map(|n| n.token_usage.output_tokens);
    let (input, output) = (
        input.fold(0_u64, u64::saturating_add),
        output.fold(0_u64, u64::saturating_add),
    );
    let ended = details.summary.finished_at_ms.map_or(now_utc_ms, to_i64);
    Some(IntervalRow {
        session_id: session.id.clone(),
        card_id: card_id.clone(),
        run_id: details.summary.run_id.clone(),
        size: card.size,
        harness_id: agent.harness_id,
        model: agent.model,
        started_at_utc_ms: to_i64(details.summary.started_at_ms),
        ended_at_utc_ms: ended,
        input_tokens: input,
        output_tokens: output,
        // The runs' node reports carry no cache reads apart from input.
        cache_read_tokens: 0,
        usage_missing: input == 0 && output == 0,
        project_id: session.project_id.clone(),
        flow_id: session.flow_id.clone(),
        agent_id: agent.agent_id,
        card_done: card.column == BoardColumn::Done,
    })
}

/// The estimate of the session's cards still to do (every card not in Done), in the plan's
/// waves (cards in none last), or `None` for a session without cards. A card's agent is the
/// owner its route gives at the session's first per-card step; a card with none is
/// unestimated.
#[must_use]
pub fn session_estimate(
    session: &Session,
    history: &[DoneCardSample],
    harness_of: &BTreeMap<AgentId, HarnessId>,
    registry: &dyn HarnessRegistry,
    now_utc_ms: i64,
) -> Option<SessionEstimate> {
    if session.cards.is_empty() {
        return None;
    }
    let snap = session.launch_snapshot.as_ref();
    let steps = snap.map(|s| s.flow.turns.as_slice()).unwrap_or_default();
    let default = snap.and_then(|s| s.default_max_parallel_cards);
    let plan = compute_waves(session.id.clone(), &session.cards, steps, default);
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
    let graph = snap.and_then(|s| session_run_graph(s).ok());
    let step = (steps.iter())
        .filter(|s| s.step_mode == Some(StepMode::PerCardLoop))
        .min_by_key(|s| s.order_index);
    let mut cards = BTreeMap::new();
    for card in to_do() {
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
        let agent = node_agent(session, graph, &owner.node_id, harness_of);
        let defaults =
            (agent.harness_id.as_ref()).and_then(|h| Some((h, registry.estimate_defaults(h)?)));
        let price = (agent.harness_id.as_ref())
            .and_then(|h| registry.descriptor(h))
            .and_then(|d| {
                d.models
                    .into_iter()
                    .find(|m| Some(&m.id) == agent.model.as_ref())
            })
            .and_then(|m| m.price_per_mtok);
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
    let slots = plan.max_parallel_cards.unwrap_or(NonZeroU32::MIN);
    Some(estimate_session(&waves, &cards, slots, now_utc_ms))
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
            [(2_500, 15, 15, Some("model-run_3".to_owned()), vec!["run_2"])]
        );
    }
}
