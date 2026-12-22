#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! Extracts and persists Round Dashboard pin snapshots and unpinned KPIs when a round completes.

use std::collections::HashMap;

use flow_contracts::{
    EventPayload, FlowGraph, FlowValue, NodeId, NodeRunStatus, OutputContract, OutputKind, PortId,
    RunDetailsResponse, RunId, Session, SessionEvent, SessionId, TokenUsage, TurnId, now_utc_ms,
    ports,
};
use flow_engine::{
    dashboard_pins::{RoundExtractionInput, RoundOutputSample, extract_round_dashboard_points},
    flow_context::node_contract,
    session_engine::state::PlannedTurn,
};
use serde::Deserialize;
use sqlx::Row;

use crate::{db::WorkspaceDb, error::DaemonError, trial_runs::step_value};

const MAX_POINT_VALUE_BYTES: usize = 16 * 1024;

#[derive(Deserialize)]
struct AgentSnapshot {
    output_contract: OutputContract,
}

struct RoundSpan {
    intervals: Vec<(i64, Option<i64>)>,
    round_start_ms: Option<i64>,
}

async fn find_round_span(
    db: &WorkspaceDb,
    sid: &SessionId,
    round: u32,
) -> Result<RoundSpan, DaemonError> {
    let rows = sqlx::query(
        "SELECT seq, ts_utc_ms, payload_json FROM events
         WHERE session_id = ?1 AND kind = 'session.round_started'
         ORDER BY seq ASC",
    )
    .bind(sid.as_str())
    .fetch_all(db.pool())
    .await?;

    let mut current_round: u32 = 1;
    let mut seg_start: i64 = 0;
    let mut round_start_ms: Option<i64> = None;
    let mut intervals: Vec<(i64, Option<i64>)> = Vec::new();

    for row in rows {
        let seq: i64 = row.try_get("seq")?;
        let ts_utc_ms: i64 = row.try_get("ts_utc_ms")?;
        let payload_json: String = row.try_get("payload_json")?;
        let Ok(EventPayload::Session(SessionEvent::RoundStarted { round: r })) =
            serde_json::from_str::<EventPayload>(&payload_json)
        else {
            continue;
        };
        if r == round {
            round_start_ms = Some(ts_utc_ms);
        }
        if r != current_round {
            if current_round == round {
                intervals.push((seg_start, Some(seq)));
            }
            current_round = r;
            seg_start = seq;
        }
    }
    if current_round == round {
        intervals.push((seg_start, None));
    }

    Ok(RoundSpan {
        intervals,
        round_start_ms,
    })
}

async fn list_step_runs_for_span(
    db: &WorkspaceDb,
    sid: &SessionId,
    span: &RoundSpan,
) -> Result<Vec<(TurnId, RunId)>, DaemonError> {
    let mut runs = Vec::new();
    for &(start_seq, end_seq) in &span.intervals {
        let rows = sqlx::query(
            "SELECT payload_json FROM events
             WHERE session_id = ?1 AND kind = 'session.step_run_started'
               AND seq >= ?2 AND (?3 IS NULL OR seq < ?3)
             ORDER BY seq ASC",
        )
        .bind(sid.as_str())
        .bind(start_seq)
        .bind(end_seq)
        .fetch_all(db.pool())
        .await?;

        for row in rows {
            let payload_json: String = row.try_get("payload_json")?;
            if let Ok(EventPayload::Session(SessionEvent::StepRunStarted { turn_id, run_id })) =
                serde_json::from_str::<EventPayload>(&payload_json)
            {
                runs.push((turn_id, run_id));
            }
        }
    }
    Ok(runs)
}

/// Lists the distinct `RunId`s started during `(sid, round)` from `events`.
pub(crate) async fn list_round_run_ids(
    db: &WorkspaceDb,
    sid: &SessionId,
    round: u32,
) -> Result<Vec<RunId>, DaemonError> {
    let span = find_round_span(db, sid, round).await?;
    let step_runs = list_step_runs_for_span(db, sid, &span).await?;
    Ok(step_runs.into_iter().map(|(_, run_id)| run_id).collect())
}

async fn load_work_contracts(
    db: &WorkspaceDb,
    run_id: &RunId,
    session_id: Option<&SessionId>,
    turn_id: Option<&TurnId>,
    finished_at_ms: Option<u64>,
) -> Result<HashMap<NodeId, OutputContract>, DaemonError> {
    let cutoff_ms = finished_at_ms.and_then(|ms| i64::try_from(ms).ok());
    let rows = sqlx::query(
        "SELECT node_id, agent_snapshot_json FROM invocations
         WHERE kind = 'work'
           AND (
             run_id = ?1
             OR (
               ?2 IS NOT NULL
               AND ?3 IS NOT NULL
               AND session_id = ?2
               AND turn_id = ?3
               AND (?4 IS NULL OR started_at_utc_ms <= ?4)
             )
           )
         ORDER BY (run_id = ?1) ASC, started_at_utc_ms ASC, iteration ASC, id ASC",
    )
    .bind(run_id.as_str())
    .bind(session_id.map(SessionId::as_str))
    .bind(turn_id.map(TurnId::as_str))
    .bind(cutoff_ms)
    .fetch_all(db.pool())
    .await?;

    let mut contracts = HashMap::new();
    for row in rows {
        let node_id: String = row.try_get("node_id")?;
        let raw: Option<String> = row.try_get("agent_snapshot_json")?;
        if let Some(json_str) = raw
            && let Ok(snap) = serde_json::from_str::<AgentSnapshot>(&json_str)
        {
            contracts.insert(NodeId::new(node_id), snap.output_contract);
        }
    }
    Ok(contracts)
}

/// Collects the node output samples of one completed run (`details`), resolving each node's
/// effective [`OutputContract`] via [`node_contract`] from the agents as they ran (recovering
/// seeded nodes' contracts from earlier attempts of `(session_id, turn_id)` when present).
pub(crate) async fn run_samples(
    db: &WorkspaceDb,
    graph: &FlowGraph,
    turns: &[PlannedTurn],
    session_id: Option<&SessionId>,
    turn_id: Option<&TurnId>,
    details: &RunDetailsResponse,
) -> Result<Vec<RoundOutputSample>, DaemonError> {
    let work_contracts = load_work_contracts(
        db,
        &details.summary.run_id,
        session_id,
        turn_id,
        details.summary.finished_at_ms,
    )
    .await?;
    let turn_step = turn_id
        .and_then(|tid| turns.iter().find(|t| &t.turn_id == tid))
        .map(|t| &t.step);
    let mut outputs = Vec::new();
    for node in &details.nodes {
        if node.status != NodeRunStatus::Succeeded
            || node.outputs.is_empty()
            || node.outputs.values().all(FlowValue::is_skip)
        {
            continue;
        }
        let Some(graph_node) = graph.nodes.iter().find(|n| n.id == node.node_id) else {
            continue;
        };
        let step_id = graph_node
            .ui_meta
            .as_ref()
            .and_then(|m| m.turn_id.clone())
            .or_else(|| turn_step.map(|s| s.id.clone()));
        let step_kind = step_id
            .as_ref()
            .and_then(|sid| {
                turns
                    .iter()
                    .find(|t| &t.step.id == sid)
                    .map(|t| &t.step)
                    .or_else(|| {
                        graph
                            .ui_meta
                            .as_ref()
                            .and_then(|m| m.turns.iter().find(|s| &s.id == sid))
                    })
            })
            .or(turn_step)
            .and_then(|s| s.output_kind);
        let Some(contract) =
            node_contract(graph_node, work_contracts.get(&node.node_id), step_kind)
        else {
            continue;
        };
        let kind = if contract.kind() == OutputKind::Any {
            step_kind.unwrap_or(OutputKind::Any)
        } else {
            contract.kind()
        };
        let raw_value = step_value(kind, &node.outputs).or_else(|| {
            (kind == OutputKind::Data).then(|| {
                node.outputs
                    .get(&PortId::from(ports::HARNESS_OUT_TEXT))
                    .filter(|v| !v.is_skip())
                    .cloned()
                    .unwrap_or_else(|| FlowValue::Text(String::new()))
            })
        });
        let value = match raw_value {
            Some(FlowValue::Json(v)) => Some(v),
            Some(FlowValue::Text(s)) => serde_json::from_str::<serde_json::Value>(&s)
                .ok()
                .or(Some(serde_json::Value::String(s))),
            Some(FlowValue::Asset(_) | FlowValue::Workspace(_) | FlowValue::Skip) | None => None,
        };
        if let Some(value) = value {
            outputs.push(RoundOutputSample {
                step_id,
                node_id: Some(node.node_id.clone()),
                contract: Some(contract),
                value,
            });
        }
    }
    Ok(outputs)
}

/// Extracts and persists Round Dashboard pin snapshots and unpinned KPIs for a completed `round`.
pub async fn record_completed_round_dashboard(
    db: &WorkspaceDb,
    session: &Session,
    graph: &FlowGraph,
    turns: &[PlannedTurn],
    round: u32,
) -> Result<(), DaemonError> {
    if round == 0 {
        return Ok(());
    }
    let default_pins = session
        .launch_snapshot
        .as_ref()
        .and_then(|snap| snap.flow.default_pins.as_deref())
        .unwrap_or(&[]);
    let flow_version_id = session
        .launch_snapshot
        .as_ref()
        .and_then(|snap| snap.flow.definition_version)
        .map(|v| format!("v{v}"));
    let recorded_at_utc_ms = now_utc_ms();

    let span = find_round_span(db, &session.id, round).await?;
    let round_runs = list_step_runs_for_span(db, &session.id, &span).await?;
    let started_ms = span.round_start_ms.unwrap_or(session.created_at_utc_ms);
    let round_duration_ms =
        u64::try_from(recorded_at_utc_ms.saturating_sub(started_ms).max(0)).unwrap_or(0);

    let mut round_tokens = TokenUsage::default();
    let mut outputs = Vec::new();
    for (turn_id, run_id) in round_runs {
        let Some(details) = db.get_run_details(&run_id).await? else {
            continue;
        };
        round_tokens = round_tokens.saturating_add(&details.summary.total_tokens);
        outputs.extend(
            run_samples(
                db,
                graph,
                turns,
                Some(&session.id),
                Some(&turn_id),
                &details,
            )
            .await?,
        );
    }

    let reported_kpis = db.list_round_reported_kpis(&session.id, round).await?;
    let extracted: Vec<_> = extract_round_dashboard_points(&RoundExtractionInput {
        session_id: &session.id,
        round,
        flow_version_id: flow_version_id.as_deref(),
        recorded_at_utc_ms,
        round_tokens,
        round_duration_ms,
        default_pins,
        outputs: &outputs,
        reported_kpis: &reported_kpis,
    })
    .into_iter()
    .filter(|pt| pt.value_json.len() <= MAX_POINT_VALUE_BYTES)
    .collect();
    db.record_round_dashboard_points(&session.id, round, &extracted)
        .await
}
