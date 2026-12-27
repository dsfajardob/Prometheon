#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! A card's review history (REVIEW-03): every decision at a gate that names the card, read from
//! `session_gate_decisions`, with the round its gate opened in and, after an approval, the commit
//! of the card's merge as the event log has it. Never stored; read-only: the store is opened for
//! a read, nothing is written, no Git is run.

use std::{collections::BTreeMap, num::NonZeroU32};

use axum::{
    Json, Router,
    extract::{Path as AxumPath, State},
    routing::get,
};
use flow_contracts::{
    CardExecutionState, CardId, CardReviewEntry, EventPayload, FlowGraph, GateDecision,
    GateDecisionRecord, GateId, MergeOutcome, OutputKind, RunDetailsResponse, SessionEvent,
    SessionId, StepId, TurnStatus, session_runtime::CardAdvice,
};
use flow_engine::session_engine::{
    advice::advisers,
    run_graph::{session_run_graph, turn_steps},
    state::read_verdict,
};

use crate::{
    error::Spec002ApiError, routes::AppState, session_driver::verdict_note, trial_runs::step_value,
};

pub fn card_reviews_router() -> Router<AppState> {
    Router::new()
        .route("/sessions/{id}/cards/{card_id}/reviews", get(card_reviews))
        .route("/sessions/{id}/cards/{card_id}/advice", get(card_advice))
}

/// What one workspace store answers for the session: whether the card is one of its cards and,
/// when it is, its history.
enum Found {
    NoCard,
    History(Vec<CardReviewEntry>),
}

/// `GET /api/sessions/{id}/cards/{card_id}/reviews`: the card's review history, oldest first.
/// 404 for an unknown session, then for a card the session does not have.
pub(crate) async fn card_reviews(
    State(state): State<AppState>,
    AxumPath((id, card_id)): AxumPath<(String, String)>,
) -> Result<Json<Vec<CardReviewEntry>>, Spec002ApiError> {
    let (sid, card_id) = (SessionId::new(id), CardId::new(card_id));
    let found = (state.workspaces)
        .search(&state.db, false, |_, store| {
            let (sid, card_id) = (sid.clone(), card_id.clone());
            async move {
                let pool = store.db().pool();
                // 1. The session, whether it has the card, and its round.
                let row: Option<(bool, i64)> = sqlx::query_as(
                    "SELECT EXISTS(SELECT 1 FROM json_each(session_json, '$.cards')
                        WHERE json_extract(value, '$.id') = ?2),
                        COALESCE(json_extract(session_json, '$.current_round'), 0)
                     FROM sessions WHERE id = ?1",
                )
                .bind(sid.as_str())
                .bind(card_id.as_str())
                .fetch_optional(pool)
                .await
                .map_err(crate::error::DaemonError::from)?;
                let Some((has_card, round)) = row else {
                    return Ok(None);
                };
                if !has_card {
                    return Ok(Some(Found::NoCard));
                }
                // 2. The decisions of the gates that name the card, oldest first.
                let decisions: Vec<(String,)> = sqlx::query_as(
                    "SELECT d.decision_json FROM session_gate_decisions d
                     JOIN session_gates g ON g.gate_id = d.gate_id
                     WHERE d.session_id = ?1 AND g.session_id = ?1 AND g.card_id = ?2
                     ORDER BY d.decided_at_utc_ms, d.version, d.rowid",
                )
                .bind(sid.as_str())
                .bind(card_id.as_str())
                .fetch_all(pool)
                .await
                .map_err(crate::error::DaemonError::from)?;
                // 3. The events that give a gate its round and a card its merge, in log order.
                let events: Vec<(i64, String)> = sqlx::query_as(
                    "SELECT ts_utc_ms, payload_json FROM events WHERE session_id = ?1
                     AND kind IN ('session.round_started', 'session.gate_opened',
                        'session.card_merged')
                     ORDER BY seq",
                )
                .bind(sid.as_str())
                .fetch_all(pool)
                .await
                .map_err(crate::error::DaemonError::from)?;
                let decisions = (decisions.iter())
                    .map(|(raw,)| serde_json::from_str(raw))
                    .collect::<Result<Vec<GateDecisionRecord>, _>>()
                    .map_err(crate::error::DaemonError::from)?;
                let mut logged = Vec::with_capacity(events.len());
                for (ts, raw) in &events {
                    let payload: EventPayload =
                        serde_json::from_str(raw).map_err(crate::error::DaemonError::from)?;
                    if let EventPayload::Session(event) = payload {
                        logged.push((*ts, event));
                    }
                }
                let round = u32::try_from(round).unwrap_or(0);
                let history = card_history(&card_id, round, decisions, &logged);
                Ok(Some(Found::History(history)))
            }
        })
        .await?;
    match found.into_write_result(format!("Session '{sid}' not found"))? {
        Found::History(history) => Ok(Json(history)),
        Found::NoCard => Err(Spec002ApiError::not_found(format!(
            "Card '{card_id}' not found in session '{sid}'"
        ))),
    }
}

/// What one workspace store answers for the session's card advice.
enum FoundAdvice {
    NoCard,
    Advice(Vec<CardAdvice>),
}

const fn is_finished_attempt(state: CardExecutionState) -> bool {
    match state {
        CardExecutionState::Succeeded | CardExecutionState::Failed => true,
        CardExecutionState::Pending | CardExecutionState::Running | CardExecutionState::Skipped => {
            false
        }
    }
}

/// Reads each adviser's verdict and finding for `step_id` from `details` (the latest run of a
/// card's unit in that step). An adviser whose verdict cannot be read counts as a rejection,
/// and its finding says so.
#[must_use]
pub(crate) fn read_step_advice(
    graph: &FlowGraph,
    step_id: &StepId,
    attempt: NonZeroU32,
    details: Option<&RunDetailsResponse>,
) -> Vec<CardAdvice> {
    advisers(graph, step_id)
        .into_iter()
        .map(|adviser| {
            let agent_label = graph
                .nodes
                .iter()
                .find(|n| n.id == adviser.node_id)
                .map_or_else(|| adviser.node_id.as_str().to_owned(), |n| n.label.clone());
            let value = details
                .and_then(|d| {
                    d.nodes
                        .iter()
                        .rev()
                        .find(|n| n.node_id == adviser.node_id && !n.outputs.is_empty())
                })
                .and_then(|n| step_value(OutputKind::Verdict, &n.outputs));
            let (approved, finding) = match read_verdict(value.as_ref()) {
                Ok(true) => (true, verdict_note(value.as_ref(), true)),
                Ok(false) => (false, verdict_note(value.as_ref(), false)),
                Err(err) => (false, Some(err.message)),
            };
            CardAdvice {
                step_id: step_id.clone(),
                node_id: adviser.node_id,
                agent_label,
                approved,
                finding,
                stops_yolo: adviser.stops_yolo,
                attempt,
            }
        })
        .collect()
}

/// `GET /api/sessions/{id}/cards/{card_id}/advice`: each review adviser's latest verdict for
/// the card across its card-gating steps, computed from the card's unit runs when read.
/// 404 for an unknown session, then for a card the session does not have.
pub(crate) async fn card_advice(
    State(state): State<AppState>,
    AxumPath((id, card_id)): AxumPath<(String, String)>,
) -> Result<Json<Vec<CardAdvice>>, Spec002ApiError> {
    let (sid, card_id) = (SessionId::new(id), CardId::new(card_id));
    let found = (state.workspaces)
        .search(&state.db, false, |_, store| {
            let (sid, card_id) = (sid.clone(), card_id.clone());
            async move {
                let db = store.db();
                let Some(session) = db.get_session(&sid, None).await? else {
                    return Ok(None);
                };
                if !session.cards.iter().any(|c| c.id == card_id) {
                    return Ok(Some(FoundAdvice::NoCard));
                }
                let Some(snap) = session.launch_snapshot.as_ref() else {
                    return Ok(Some(FoundAdvice::Advice(Vec::new())));
                };
                let Ok(graph) = session_run_graph(snap) else {
                    return Ok(Some(FoundAdvice::Advice(Vec::new())));
                };
                let gated: Vec<_> = turn_steps(&session.turns, &snap.flow.turns)
                    .into_iter()
                    .filter_map(|(turn, step)| {
                        let step = step.filter(|_| turn.status != TurnStatus::Skipped)?;
                        (!advisers(&graph, &step.id).is_empty()).then_some((&turn.id, &step.id))
                    })
                    .collect();
                if gated.is_empty() {
                    return Ok(Some(FoundAdvice::Advice(Vec::new())));
                }
                let checkpoints = db.list_checkpoints(&sid).await?;
                let mut entries = Vec::new();
                for (turn_id, step_id) in gated {
                    let latest = checkpoints
                        .iter()
                        .filter(|cp| {
                            &cp.turn_id == turn_id
                                && cp.card_id.as_ref() == Some(&card_id)
                                && cp.run_id.is_some()
                                && is_finished_attempt(cp.state)
                        })
                        .max_by_key(|cp| (cp.round.unwrap_or(0), cp.attempt, cp.updated_at_utc_ms));
                    let Some(cp) = latest else {
                        continue;
                    };
                    let Some(run_id) = cp.run_id.as_ref() else {
                        continue;
                    };
                    let details = db.get_run_details(run_id).await?;
                    entries.extend(read_step_advice(
                        &graph,
                        step_id,
                        cp.attempt,
                        details.as_ref(),
                    ));
                }
                Ok(Some(FoundAdvice::Advice(entries)))
            }
        })
        .await?;
    match found.into_write_result(format!("Session '{sid}' not found"))? {
        FoundAdvice::Advice(entries) => Ok(Json(entries)),
        FoundAdvice::NoCard => Err(Spec002ApiError::not_found(format!(
            "Card '{card_id}' not found in session '{sid}'"
        ))),
    }
}

/// The card's history from its gate decisions (oldest first) and the session's `RoundStarted`,
/// `GateOpened` and `CardMerged` events with their times, in log order. A gate is in the round
/// last started before it opened (`current_round` when its opening was not logged). An
/// approval carries the commit of the first merged `CardMerged` of the card logged at or after
/// it and before the card's next decision; a conflict or nothing to merge carries none.
#[must_use]
pub fn card_history(
    card_id: &CardId,
    current_round: u32,
    decisions: Vec<GateDecisionRecord>,
    events: &[(i64, SessionEvent)],
) -> Vec<CardReviewEntry> {
    let (mut opened_in, mut merges, mut round) = (BTreeMap::<&GateId, u32>::new(), Vec::new(), 0);
    for (ts, event) in events {
        if let SessionEvent::RoundStarted { round: r } = event {
            round = *r;
        } else if let SessionEvent::GateOpened { gate_id, .. } = event {
            opened_in.insert(gate_id, round);
        } else if let SessionEvent::CardMerged {
            card_id: merged,
            outcome: MergeOutcome::Merged { commit },
        } = event
            && merged == card_id
        {
            merges.push((*ts, commit));
        }
    }
    let next_at: Vec<Option<i64>> = (decisions.iter().skip(1))
        .map(|d| Some(d.decided_at_utc_ms))
        .chain(std::iter::once(None))
        .collect();
    (decisions.into_iter().zip(next_at))
        .map(|(d, next)| {
            let merge_commit = matches!(d.decision, GateDecision::Approve)
                .then(|| {
                    merges
                        .iter()
                        .find(|(ts, _)| *ts >= d.decided_at_utc_ms && next.is_none_or(|n| *ts < n))
                })
                .flatten()
                .map(|(_, commit)| (*commit).clone());
            CardReviewEntry {
                round: opened_in.get(&d.gate_id).copied().unwrap_or(current_round),
                gate_id: d.gate_id,
                decision: d.decision,
                by: d.by,
                decided_at_utc_ms: d.decided_at_utc_ms,
                merge_commit,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use flow_contracts::{Actor, GateKind};

    use super::*;

    fn decided(gate: &str, at: i64, decision: GateDecision, by: Actor) -> GateDecisionRecord {
        GateDecisionRecord {
            gate_id: GateId::new(gate),
            session_id: SessionId::new("ses_1"),
            version: NonZeroU32::MIN,
            decision,
            by,
            decided_at_utc_ms: at,
        }
    }

    fn opened(gate: &str) -> SessionEvent {
        SessionEvent::GateOpened {
            gate_id: GateId::new(gate),
            kind: GateKind::ApproveCard,
            turn_id: None,
            card_id: None,
            prompt: String::new(),
        }
    }

    fn merged(card: &str, outcome: MergeOutcome) -> SessionEvent {
        let card_id = CardId::new(card);
        SessionEvent::CardMerged { card_id, outcome }
    }

    fn commit(sha: &str) -> MergeOutcome {
        MergeOutcome::Merged {
            commit: sha.to_owned(),
        }
    }

    #[test]
    fn an_approval_carries_only_its_own_merge_of_this_card() {
        let back = || GateDecision::SendBack {
            note: "fix it".to_owned(),
        };
        let conflict = MergeOutcome::Conflict {
            files: vec!["a.rs".to_owned()],
        };
        // (decisions, events, expected (round, merge commit) per decision)
        type Case = (
            &'static str,
            Vec<GateDecisionRecord>,
            Vec<(i64, SessionEvent)>,
            Vec<(u32, Option<&'static str>)>,
        );
        let cases: Vec<Case> = vec![
            (
                "two decisions and one merge",
                vec![
                    decided("g1", 10, back(), Actor::User),
                    decided("g2", 20, GateDecision::Approve, Actor::System),
                ],
                vec![
                    (1, SessionEvent::RoundStarted { round: 1 }),
                    (2, opened("g1")),
                    (5, merged("crd_a", commit("early"))),
                    (12, SessionEvent::RoundStarted { round: 2 }),
                    (13, opened("g2")),
                    (25, merged("crd_a", commit("abc"))),
                ],
                vec![(1, None), (2, Some("abc"))],
            ),
            (
                "an approval with no merge",
                vec![decided("g1", 10, GateDecision::Approve, Actor::User)],
                vec![(5, merged("crd_a", commit("before")))],
                vec![(7, None)],
            ),
            (
                "a merge of another card",
                vec![decided("g1", 10, GateDecision::Approve, Actor::User)],
                vec![(15, merged("crd_b", commit("other")))],
                vec![(7, None)],
            ),
            (
                "a conflict, then the next decision's merge",
                vec![
                    decided("g1", 10, GateDecision::Approve, Actor::User),
                    decided("g2", 20, GateDecision::Approve, Actor::User),
                ],
                vec![
                    (15, merged("crd_a", conflict)),
                    (25, merged("crd_a", commit("late"))),
                ],
                vec![(7, None), (7, Some("late"))],
            ),
        ];
        for (name, decisions, events, expected) in cases {
            let history = card_history(&CardId::new("crd_a"), 7, decisions, &events);
            let got: Vec<(u32, Option<&str>)> = (history.iter())
                .map(|e| (e.round, e.merge_commit.as_deref()))
                .collect();
            assert_eq!(got, expected, "{name}");
        }
    }

    #[test]
    fn read_step_advice_reads_verdicts_findings_and_unreadable_as_rejection() {
        use flow_contracts::{
            FlowGraphUiMeta, FlowId, FlowNode, FlowNodeUiMeta, FlowTurnDef, FlowValue, NodeId,
            NodeKind, NodePosition, NodeRunStatus, PortId, QuotaStatus, RunId, RunStatus,
            RunSummary, TokenUsage, default_ports_for_kind, ports,
        };
        use serde_json::json;

        let step: FlowTurnDef = serde_json::from_value(json!({
            "id": "step_review", "order_index": 1, "title": "Review", "description": "",
            "output_kind": "Verdict", "step_mode": "per_card_loop",
            "gate": { "kind": "approve_card" }
        }))
        .unwrap_or_else(|e| panic!("step fixture: {e}"));
        let mk_adviser = |id: &str, label: &str, stops_yolo: Option<bool>| {
            let kind = NodeKind::Agent {
                agent_id: None,
                overrides: None,
                output_globs: Vec::new(),
                required_output: Some(OutputKind::Verdict),
            };
            let (inputs, outputs) = default_ports_for_kind(&kind);
            FlowNode {
                id: NodeId::from(id),
                label: label.to_owned(),
                position: NodePosition::default(),
                kind,
                inputs,
                outputs,
                ui_meta: Some(FlowNodeUiMeta {
                    turn_id: Some(StepId::from("step_review")),
                    stops_yolo,
                    ..Default::default()
                }),
            }
        };
        let graph = FlowGraph {
            id: FlowId::from("flw_adv"),
            name: "Advice".to_owned(),
            description: String::new(),
            nodes: vec![
                mk_adviser("adv_ok", "Security", None),
                mk_adviser("adv_rej", "Style", Some(false)),
                mk_adviser("adv_bad", "Lint", Some(true)),
                mk_adviser("adv_missing", "Docs", Some(true)),
            ],
            edges: Vec::new(),
            ui_meta: Some(FlowGraphUiMeta {
                turns: vec![step],
                ..Default::default()
            }),
        };
        let snap = |id: &str, text: &str| flow_contracts::NodeExecutionSnapshot {
            node_id: NodeId::from(id),
            status: NodeRunStatus::Succeeded,
            iteration: 1,
            token_usage: TokenUsage::default(),
            quota_status: QuotaStatus::default(),
            break_reason: None,
            outputs: BTreeMap::from([(
                PortId::from(ports::HARNESS_OUT_TEXT),
                FlowValue::Text(text.to_owned()),
            )]),
            log_asset: None,
            error: None,
            composed_prompt: None,
        };
        let details = RunDetailsResponse {
            summary: RunSummary {
                run_id: RunId::from("run_1"),
                flow_id: FlowId::from("flw_adv"),
                status: RunStatus::Succeeded,
                started_at_ms: 0,
                finished_at_ms: Some(1),
                total_tokens: TokenUsage::default(),
            },
            nodes: vec![
                snap("adv_ok", "approved\nLooks solid."),
                snap("adv_rej", "rejected\nRename the helper."),
                snap("adv_bad", "Not sure about this change."),
            ],
            result_branches: None,
        };
        let attempt = NonZeroU32::MIN.saturating_add(1);
        let got = read_step_advice(
            &graph,
            &StepId::from("step_review"),
            attempt,
            Some(&details),
        );
        type SummaryRow<'a> = (&'a str, &'a str, bool, bool, Option<&'a str>, u32);
        let summary: Vec<SummaryRow<'_>> = got
            .iter()
            .map(|a| {
                (
                    a.node_id.as_str(),
                    a.agent_label.as_str(),
                    a.approved,
                    a.stops_yolo,
                    a.finding.as_deref(),
                    a.attempt.get(),
                )
            })
            .collect();
        let unreadable = "The verdict could not be read. Answer with the verdict word first, e.g. `Approved` or `Rejected: <reason>`.";
        assert_eq!(
            summary,
            vec![
                ("adv_ok", "Security", true, true, Some("Looks solid."), 2),
                (
                    "adv_rej",
                    "Style",
                    false,
                    false,
                    Some("Rename the helper."),
                    2
                ),
                ("adv_bad", "Lint", false, true, Some(unreadable), 2),
                ("adv_missing", "Docs", false, true, Some(unreadable), 2),
            ]
        );
    }
}
