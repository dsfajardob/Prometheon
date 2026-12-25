//! Pure timeline projections of a session (FTR-TIMELINE): the turn line, the per-agent lanes
//! with their arrows and marks, a card's timeline by iteration, and the replay frames.
//!
//! Everything is computed from stored events and invocation records on each read; nothing is
//! cached and nothing here starts work.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use flow_contracts::OutputKind;
use flow_contracts::session_runtime::InvocationKind;
use flow_contracts::{
    AgentId, CardId, CardTimelineEntry, CardTimelineEntryKind, CardTimelineIteration,
    CardTimelineResponse, DeliveryOutcome, EventPayload, FlowValue, InvocationRecord, NodeId,
    NodeRunStatus, ReplayFrame, ReplayFrameKind, RunEvent, SessionEvent, SessionReplayResponse,
    SessionRoundRecord, SessionTimelineResponse, SessionTimelineSpan, SessionTurn, StoredEvent,
    TimelineArrow, TimelineLane, TimelineLaneSpan, TimelineMark, TimelineMarkKind,
    TimelineSpanKind, TurnId, TurnLineEntry, TurnLineResponse, TurnProgressFigure, TurnStatus,
};

/// The lane of the person: gates and waits for an answer.
pub const PERSON_LANE: &str = "You";
/// The longest preview of an emitted value in a replay frame.
const VALUE_PREVIEW_CHARS: usize = 80;

/// What the session timeline is projected from.
#[derive(Clone, Copy, Debug)]
pub struct TimelineSources<'a> {
    /// The session's stored events, in sequence order.
    pub events: &'a [StoredEvent],
    /// The session's ended invocations.
    pub invocations: &'a [InvocationRecord],
    /// Spans the session stored itself (queue waits, breakpoint holds, instruction updates).
    pub stored_spans: &'a [SessionTimelineSpan],
    /// Node id to agent name; it names the lanes.
    pub node_names: &'a BTreeMap<NodeId, String>,
    /// Agent id to agent name, for an invocation whose node is not named.
    pub agent_names: &'a BTreeMap<AgentId, String>,
    /// The nodes that run code rather than an agent.
    pub code_nodes: &'a BTreeSet<NodeId>,
    /// When the timeline is read: open spans end here.
    pub now_utc_ms: i64,
}

impl TimelineSources<'_> {
    fn lane_of(&self, node_id: &NodeId, agent_id: Option<&AgentId>) -> String {
        (self.node_names.get(node_id))
            .or_else(|| agent_id.and_then(|a| self.agent_names.get(a)))
            .cloned()
            .unwrap_or_else(|| node_id.to_string())
    }
}

// ─── Turn line ──────────────────────────────────────────────────────────────

/// The one definition of a turn's progress. `reported` is the last `TurnProgress` event of
/// the turn (the driver's count of cards that moved on), which wins while the turn has one.
#[must_use]
pub fn progress_of(turn: &SessionTurn, reported: Option<TurnProgressFigure>) -> TurnProgressFigure {
    if let Some(figure) = reported {
        return figure;
    }
    if let Some(cards) = &turn.card_progress {
        return TurnProgressFigure {
            done: cards.moved_on,
            total: cards.selected,
        };
    }
    if turn.agents.is_empty() {
        let done = u32::from(matches!(
            turn.status,
            TurnStatus::Done | TurnStatus::Skipped
        ));
        return TurnProgressFigure { done, total: 1 };
    }
    let finished = (turn.agents.iter())
        .filter(|a| {
            matches!(
                a.status,
                TurnStatus::Done | TurnStatus::Skipped | TurnStatus::Failed
            )
        })
        .count();
    TurnProgressFigure {
        done: count(finished),
        total: count(turn.agents.len()),
    }
}

/// Short facts of a turn, made from its output contract and records, never from its name.
#[must_use]
pub fn turn_facts(turn: &SessionTurn) -> Vec<String> {
    let mut facts = Vec::new();
    let cards = (turn.outputs.iter())
        .filter(|o| o.kind == OutputKind::Cards || o.card_code.is_some())
        .count();
    if turn.output_spec.expected_kind == Some(OutputKind::Cards) || cards > 0 {
        facts.push(plural(cards, "card", "cards"));
    } else if !turn.outputs.is_empty() {
        facts.push(plural(turn.outputs.len(), "output", "outputs"));
    }
    if let Some(progress) = &turn.card_progress {
        facts.push(format!(
            "{} of {} moved on",
            progress.moved_on, progress.selected
        ));
    }
    let failed = (turn.agents.iter())
        .filter(|a| a.status == TurnStatus::Failed)
        .count();
    if failed > 0 {
        facts.push(format!("{failed} failed"));
    }
    if let Some(last) = turn.spec_checks.as_ref().and_then(|c| c.last()) {
        facts.push(
            if last.passed {
                "check passed"
            } else {
                "check failed"
            }
            .to_owned(),
        );
    }
    facts
}

/// The turn line of a session: its turns in order with progress, facts and open gates.
#[must_use]
pub fn project_turn_line(
    turns: &[SessionTurn],
    events: &[StoredEvent],
    live_turn_id: Option<&TurnId>,
    agent_names: BTreeMap<NodeId, String>,
) -> TurnLineResponse {
    let mut reported: HashMap<&TurnId, TurnProgressFigure> = HashMap::new();
    let mut open_gates: BTreeMap<String, Option<&TurnId>> = BTreeMap::new();
    for event in events {
        match session_event(event) {
            Some(SessionEvent::TurnProgress {
                turn_id,
                done,
                total,
            }) => {
                reported.insert(
                    turn_id,
                    TurnProgressFigure {
                        done: *done,
                        total: *total,
                    },
                );
            }
            Some(SessionEvent::GateOpened {
                gate_id, turn_id, ..
            }) => {
                open_gates.insert(gate_id.to_string(), turn_id.as_ref());
            }
            Some(SessionEvent::GateResolved { gate_id, .. }) => {
                open_gates.remove(&gate_id.to_string());
            }
            _ => {}
        }
    }
    let mut ordered: Vec<&SessionTurn> = turns.iter().collect();
    ordered.sort_by_key(|t| (t.round, t.order_index));
    let entries = ordered.into_iter().map(|turn| TurnLineEntry {
        turn_id: turn.id.clone(),
        order_index: turn.order_index,
        round: turn.round,
        title: turn.title.clone(),
        status: turn.status,
        human_gate: turn.human_gate,
        gate_waiting: open_gates.values().any(|t| *t == Some(&turn.id)),
        progress: progress_of(turn, reported.get(&turn.id).copied()),
        facts: turn_facts(turn),
        started_at_utc_ms: turn.started_at_utc_ms,
        ended_at_utc_ms: turn.ended_at_utc_ms,
        duration_ms: turn.duration_ms,
        tokens: turn.tokens.total(),
    });
    TurnLineResponse {
        turns: entries.collect(),
        live_turn_id: live_turn_id.cloned(),
        last_seq: events.last().map_or(0, |e| e.seq),
        agent_names,
    }
}

// ─── Session timeline ───────────────────────────────────────────────────────

/// The kind of an ended invocation's bar. A consult is a question answered; a stuck run, a
/// fallback move and a second try after a failure each have their own kind.
fn invocation_span_kind(record: &InvocationRecord, retried: bool) -> TimelineSpanKind {
    if record.kind == Some(InvocationKind::Consult) {
        TimelineSpanKind::QuestionAnswer
    } else if record.stuck.is_some() {
        TimelineSpanKind::Stuck
    } else if record.moved.is_some() {
        TimelineSpanKind::FallbackModel
    } else if retried {
        TimelineSpanKind::Retry
    } else {
        TimelineSpanKind::Work
    }
}

/// The lanes, arrows and marks of a session, from its events and invocations alone.
#[must_use]
pub fn project_session_timeline(src: &TimelineSources<'_>) -> SessionTimelineResponse {
    let mut lanes: BTreeMap<String, Vec<TimelineLaneSpan>> = BTreeMap::new();
    let mut ended: BTreeSet<&str> = BTreeSet::new();

    let mut records: Vec<&InvocationRecord> = src.invocations.iter().collect();
    records.sort_by(|a, b| (a.started_at_utc_ms, &a.id).cmp(&(b.started_at_utc_ms, &b.id)));
    let mut failed_before: BTreeSet<(String, String, Option<String>, u32)> = BTreeSet::new();
    for record in records {
        let key = (
            record.run_id.to_string(),
            record.node_id.to_string(),
            record.card_id.as_ref().map(ToString::to_string),
            record.iteration,
        );
        let kind = invocation_span_kind(record, failed_before.contains(&key));
        if !record.succeeded {
            failed_before.insert(key);
        }
        ended.insert(record.id.as_str());
        let start = record.started_at_utc_ms;
        let end = start.saturating_add(i64::try_from(record.duration_ms).unwrap_or(i64::MAX));
        let lane = src.lane_of(&record.node_id, Some(&record.agent_id));
        lanes.entry(lane).or_default().push(TimelineLaneSpan {
            kind,
            label: record.error_message.clone().unwrap_or_default(),
            start_utc_ms: start,
            end_utc_ms: end,
            open: false,
            turn_id: record.turn_id.clone(),
            card_id: record.card_id.clone(),
            card_code: None,
            invocation_id: Some(record.id.clone()),
        });
    }

    let mut arrows: Vec<TimelineArrow> = Vec::new();
    let mut marks: Vec<TimelineMark> = Vec::new();
    let mut gates: BTreeMap<String, (i64, Option<TurnId>, Option<CardId>, String)> =
        BTreeMap::new();
    let mut code_runs: BTreeMap<(String, NodeId), (i64, Option<String>)> = BTreeMap::new();
    let mut finished: BTreeMap<&str, i64> = BTreeMap::new();
    let mut started: Vec<(&StoredEvent, &SessionEvent)> = Vec::new();
    for event in src.events {
        let at = event.ts_utc_ms;
        match &event.payload {
            EventPayload::Run(RunEvent::NodeStateChanged {
                run_id,
                node_id,
                status,
                invocation_id,
                ..
            }) if src.code_nodes.contains(node_id) => {
                let key = (run_id.to_string(), node_id.clone());
                if *status == NodeRunStatus::Running {
                    code_runs.insert(key, (at, invocation_id.clone()));
                } else if let Some((start, invocation)) = code_runs.remove(&key) {
                    lanes
                        .entry(src.lane_of(node_id, None))
                        .or_default()
                        .push(TimelineLaneSpan {
                            kind: TimelineSpanKind::CodeNode,
                            label: String::new(),
                            start_utc_ms: start,
                            end_utc_ms: at,
                            open: false,
                            turn_id: event.turn_id.clone(),
                            card_id: event.card_id.clone(),
                            card_code: None,
                            invocation_id: invocation,
                        });
                }
            }
            EventPayload::Run(_) => {}
            EventPayload::Session(session) => match Some(session) {
                Some(SessionEvent::InvocationStarted { .. }) => started.push((event, session)),
                Some(SessionEvent::InvocationFinished { invocation_id, .. }) => {
                    finished.insert(invocation_id.as_str(), at);
                }
                Some(SessionEvent::ConsultAsked {
                    thread_id,
                    from_node,
                    to_node,
                    preview,
                    ..
                }) => {
                    arrows.push(TimelineArrow {
                        thread_id: thread_id.clone(),
                        from_lane: src.lane_of(from_node, None),
                        to_lane: src.lane_of(to_node, None),
                        asked_at_utc_ms: at,
                        answered_at_utc_ms: None,
                        preview: preview.clone(),
                    });
                }
                Some(SessionEvent::ConsultAnswered { thread_id, .. }) => {
                    let open = (arrows.iter_mut().rev())
                        .find(|a| &a.thread_id == thread_id && a.answered_at_utc_ms.is_none());
                    if let Some(arrow) = open {
                        arrow.answered_at_utc_ms = Some(at);
                    }
                }
                Some(SessionEvent::GateOpened {
                    gate_id,
                    turn_id,
                    card_id,
                    prompt,
                    ..
                }) => {
                    let value = (at, turn_id.clone(), card_id.clone(), prompt.clone());
                    gates.insert(gate_id.to_string(), value);
                }
                Some(SessionEvent::GateResolved { gate_id, .. }) => {
                    if let Some(gate) = gates.remove(&gate_id.to_string()) {
                        lanes
                            .entry(PERSON_LANE.to_owned())
                            .or_default()
                            .push(gate_span(gate, at, false));
                    }
                }
                Some(SessionEvent::DeliveryFinished { outcome, .. }) => marks.push(TimelineMark {
                    kind: TimelineMarkKind::Delivery,
                    at_utc_ms: at,
                    label: wire_name(outcome),
                    succeeded: Some(matches!(outcome, DeliveryOutcome::Delivered { .. })),
                }),
                Some(SessionEvent::LimitHit {
                    harness_id, detail, ..
                }) => marks.push(TimelineMark {
                    kind: TimelineMarkKind::Limit,
                    at_utc_ms: at,
                    label: detail.clone().unwrap_or_else(|| harness_id.to_string()),
                    succeeded: None,
                }),
                Some(SessionEvent::LimitReached { detail, .. }) => marks.push(TimelineMark {
                    kind: TimelineMarkKind::Limit,
                    at_utc_ms: at,
                    label: detail.clone(),
                    succeeded: None,
                }),
                Some(SessionEvent::RoundStarted { round, .. }) => marks.push(TimelineMark {
                    kind: TimelineMarkKind::Round,
                    at_utc_ms: at,
                    label: format!("Round {round}"),
                    succeeded: None,
                }),
                _ => {}
            },
        }
    }

    // Invocations that have no record yet: still running, or ended moments ago.
    for (event, session) in started {
        let SessionEvent::InvocationStarted {
            invocation_id,
            kind,
            node_id,
            agent_id,
            turn_id,
            card_id,
            ..
        } = session
        else {
            continue;
        };
        if ended.contains(invocation_id.as_str()) {
            continue;
        }
        let end = finished.get(invocation_id.as_str()).copied();
        let kind = match kind {
            InvocationKind::Consult => TimelineSpanKind::QuestionAnswer,
            InvocationKind::Work => TimelineSpanKind::Work,
        };
        lanes
            .entry(src.lane_of(node_id, Some(agent_id)))
            .or_default()
            .push(TimelineLaneSpan {
                kind,
                label: String::new(),
                start_utc_ms: event.ts_utc_ms,
                end_utc_ms: end.unwrap_or(src.now_utc_ms),
                open: end.is_none(),
                turn_id: turn_id.clone(),
                card_id: card_id.clone(),
                card_code: None,
                invocation_id: Some(invocation_id.clone()),
            });
    }
    for gate in gates.into_values() {
        lanes
            .entry(PERSON_LANE.to_owned())
            .or_default()
            .push(gate_span(gate, src.now_utc_ms, true));
    }
    for ((_, node), (start, invocation)) in code_runs {
        lanes
            .entry(src.lane_of(&node, None))
            .or_default()
            .push(TimelineLaneSpan {
                kind: TimelineSpanKind::CodeNode,
                label: String::new(),
                start_utc_ms: start,
                end_utc_ms: src.now_utc_ms,
                open: true,
                turn_id: None,
                card_id: None,
                card_code: None,
                invocation_id: invocation,
            });
    }
    for span in src.stored_spans {
        lanes
            .entry(span.agent_name.clone())
            .or_default()
            .push(TimelineLaneSpan {
                kind: span.kind,
                label: span.label.clone(),
                start_utc_ms: span.start_utc_ms,
                end_utc_ms: span.end_utc_ms,
                open: false,
                turn_id: span.turn_id.clone(),
                card_id: None,
                card_code: span.card_code.clone(),
                invocation_id: None,
            });
    }

    let lanes = lanes.into_iter().map(|(name, mut spans)| {
        spans.sort_by_key(|s| (s.start_utc_ms, s.end_utc_ms));
        TimelineLane { name, spans }
    });
    SessionTimelineResponse {
        lanes: lanes.collect(),
        arrows,
        marks,
    }
}

fn gate_span(
    (start, turn_id, card_id, prompt): (i64, Option<TurnId>, Option<CardId>, String),
    end: i64,
    open: bool,
) -> TimelineLaneSpan {
    TimelineLaneSpan {
        kind: TimelineSpanKind::GateWait,
        label: prompt,
        start_utc_ms: start,
        end_utc_ms: end,
        open,
        turn_id,
        card_id,
        card_code: None,
        invocation_id: None,
    }
}

// ─── Card timeline ──────────────────────────────────────────────────────────

/// A card's history grouped by iteration: its moves, invocations, consults, briefs, output
/// checks, artifacts, human decisions, integration results and errors, oldest first.
#[must_use]
pub fn project_card_timeline(
    card_id: &CardId,
    events: &[StoredEvent],
    invocations: &[InvocationRecord],
    agent_names: &BTreeMap<AgentId, String>,
) -> CardTimelineResponse {
    let records: HashMap<&str, &InvocationRecord> = (invocations.iter())
        .filter(|r| r.card_id.as_ref() == Some(card_id))
        .map(|r| (r.id.as_str(), r))
        .collect();
    let mut own_invocations: BTreeSet<String> = records.keys().map(|id| (*id).to_owned()).collect();
    let mut iterations: BTreeMap<u32, Vec<CardTimelineEntry>> = BTreeMap::new();
    let mut current = 1_u32;
    for event in events {
        let EventPayload::Session(session) = &event.payload else {
            continue;
        };
        let on_card = event.card_id.as_ref() == Some(card_id);
        let entry = |kind, label: String| CardTimelineEntry {
            seq: event.seq,
            at_utc_ms: event.ts_utc_ms,
            kind,
            label,
            agent_name: None,
            invocation_id: None,
            artifact_id: None,
            column: None,
            succeeded: None,
            duration_ms: None,
            tokens: None,
        };
        let (iteration, item) = match Some(session) {
            Some(SessionEvent::InvocationStarted {
                invocation_id,
                card_id: Some(c),
                iteration,
                ..
            }) if c == card_id => {
                own_invocations.insert(invocation_id.clone());
                current = (*iteration).max(1);
                continue;
            }
            Some(SessionEvent::LoopIteration {
                card_id: Some(c),
                iteration,
                ..
            }) if c == card_id => {
                current = (*iteration).max(1);
                continue;
            }
            Some(SessionEvent::CardMoved {
                card_id: c,
                to,
                comment,
                ..
            }) if c == card_id => {
                let mut item = entry(
                    CardTimelineEntryKind::Moved,
                    comment.clone().unwrap_or_default(),
                );
                item.column = Some(*to);
                (current, item)
            }
            Some(SessionEvent::InvocationFinished {
                invocation_id,
                succeeded,
                duration_ms,
                output_summary,
                ..
            }) if own_invocations.contains(invocation_id) => {
                let record = records.get(invocation_id.as_str());
                let consult = record.is_some_and(|r| r.kind == Some(InvocationKind::Consult));
                let kind = if consult {
                    CardTimelineEntryKind::Consult
                } else {
                    CardTimelineEntryKind::Invocation
                };
                let mut item = entry(kind, output_summary.clone().unwrap_or_default());
                item.invocation_id = Some(invocation_id.clone());
                item.succeeded = Some(*succeeded);
                item.duration_ms = Some(*duration_ms);
                if let Some(r) = record {
                    item.agent_name = Some(
                        agent_names
                            .get(&r.agent_id)
                            .cloned()
                            .unwrap_or_else(|| r.agent_id.to_string()),
                    );
                    item.tokens = Some(r.input_tokens.saturating_add(r.output_tokens));
                }
                (record.map_or(current, |r| r.iteration.max(1)), item)
            }
            Some(SessionEvent::ConsultAsked {
                from_invocation_id,
                preview,
                consult_invocation_id,
                ..
            }) if on_card
                || from_invocation_id
                    .as_ref()
                    .is_some_and(|i| own_invocations.contains(i)) =>
            {
                if let Some(id) = consult_invocation_id {
                    own_invocations.insert(id.clone());
                }
                let mut item = entry(CardTimelineEntryKind::Consult, preview.clone());
                item.invocation_id.clone_from(consult_invocation_id);
                (current, item)
            }
            Some(SessionEvent::HandoffSent {
                card_id: Some(c),
                preview,
                ..
            }) if c == card_id => (
                current,
                entry(CardTimelineEntryKind::Brief, preview.clone()),
            ),
            Some(SessionEvent::OutputChecked { result, .. }) if on_card => {
                let mut item = entry(CardTimelineEntryKind::OutputCheck, String::new());
                item.succeeded = Some(result.passed());
                (current, item)
            }
            Some(SessionEvent::ArtifactCreated { artifact })
                if artifact.card_id.as_ref() == Some(card_id) =>
            {
                let mut item = entry(CardTimelineEntryKind::Artifact, artifact.name.clone());
                item.artifact_id = Some(artifact.id.clone());
                item.agent_name = Some(artifact.producer.clone());
                (artifact.iteration.max(1), item)
            }
            Some(SessionEvent::GateResolved { decision, .. }) if on_card => (
                current,
                entry(CardTimelineEntryKind::HumanAction, wire_name(decision)),
            ),
            Some(SessionEvent::IntegrationResult {
                card_id: Some(c),
                passed,
                summary,
                ..
            }) if c == card_id => {
                let mut item = entry(
                    CardTimelineEntryKind::Integration,
                    summary.clone().unwrap_or_default(),
                );
                item.succeeded = Some(*passed);
                (current, item)
            }
            Some(SessionEvent::ErrorOccurred { message, .. }) if on_card => (
                current,
                entry(CardTimelineEntryKind::Error, message.clone()),
            ),
            _ => continue,
        };
        iterations.entry(iteration).or_default().push(item);
    }
    let iterations = iterations.into_iter().map(|(iteration, mut entries)| {
        entries.sort_by_key(|e| e.seq);
        CardTimelineIteration { iteration, entries }
    });
    CardTimelineResponse {
        card_id: card_id.clone(),
        iterations: iterations.collect(),
    }
}

// ─── Replay ─────────────────────────────────────────────────────────────────

/// The frames a replay plays: nodes lighting up, cards moving, values emitted and turns
/// starting and ending, in stored order. A round whose details were removed plays as its one
/// summary line.
#[must_use]
pub fn project_replay(
    events: &[StoredEvent],
    rounds: &[SessionRoundRecord],
) -> SessionReplayResponse {
    let summarized: BTreeMap<u32, &SessionRoundRecord> = (rounds.iter())
        .filter(|r| r.summary.is_some())
        .map(|r| (r.number.get(), r))
        .collect();
    let mut frames = Vec::new();
    let mut round = 1_u32;
    for event in events {
        let frame = |kind, label: String| ReplayFrame {
            seq: event.seq,
            at_utc_ms: event.ts_utc_ms,
            kind,
            round,
            label,
            node_id: event.node_id.clone(),
            node_status: None,
            card_id: event.card_id.clone(),
            column: None,
            turn_id: event.turn_id.clone(),
            round_summary: None,
        };
        let item = match &event.payload {
            EventPayload::Session(SessionEvent::RoundStarted { round: number, .. }) => {
                round = *number;
                continue;
            }
            _ if summarized.contains_key(&round) => continue,
            EventPayload::Run(RunEvent::NodeStateChanged {
                node_id, status, ..
            }) => {
                let mut f = frame(ReplayFrameKind::NodeState, wire_name(status));
                f.node_id = Some(node_id.clone());
                f.node_status = Some(*status);
                f
            }
            EventPayload::Run(RunEvent::NodeOutputProduced { node_id, value, .. }) => {
                let mut f = frame(ReplayFrameKind::ValueEmitted, value_preview(value));
                f.node_id = Some(node_id.clone());
                f
            }
            EventPayload::Session(SessionEvent::CardMoved { card_id, to, .. }) => {
                let mut f = frame(ReplayFrameKind::CardMoved, wire_name(to));
                f.card_id = Some(card_id.clone());
                f.column = Some(*to);
                f
            }
            EventPayload::Session(SessionEvent::TurnStarted { turn_id, .. }) => {
                let mut f = frame(ReplayFrameKind::TurnStarted, String::new());
                f.turn_id = Some(turn_id.clone());
                f
            }
            EventPayload::Session(SessionEvent::TurnFinished { turn_id, status }) => {
                let mut f = frame(ReplayFrameKind::TurnFinished, wire_name(status));
                f.turn_id = Some(turn_id.clone());
                f
            }
            EventPayload::Run(_) | EventPayload::Session(_) => continue,
        };
        frames.push(item);
    }
    for record in summarized.values() {
        frames.push(ReplayFrame {
            seq: 0,
            at_utc_ms: record.started_at_utc_ms,
            kind: ReplayFrameKind::RoundLine,
            round: record.number.get(),
            label: format!("Round {}", record.number),
            node_id: None,
            node_status: None,
            card_id: None,
            column: None,
            turn_id: None,
            round_summary: record.summary,
        });
    }
    frames.sort_by_key(|f| (f.at_utc_ms, f.seq));
    SessionReplayResponse { frames }
}

// ─── Helpers ────────────────────────────────────────────────────────────────

fn session_event(event: &StoredEvent) -> Option<&SessionEvent> {
    match &event.payload {
        EventPayload::Session(session) => Some(session),
        EventPayload::Run(_) => None,
    }
}

/// The name an enum value has on the wire (`"Approve"`, `"send_back"`), for a label.
fn wire_name<T: serde::Serialize>(value: &T) -> String {
    match serde_json::to_value(value) {
        Ok(serde_json::Value::String(name)) => name,
        Ok(serde_json::Value::Object(map)) => (map.get("type").and_then(|t| t.as_str()))
            .map(str::to_owned)
            .or_else(|| map.keys().next().cloned())
            .unwrap_or_default(),
        Ok(_) | Err(_) => String::new(),
    }
}

fn value_preview(value: &FlowValue) -> String {
    let text = match value {
        FlowValue::Text(text) => text.clone(),
        FlowValue::Json(json) => json.to_string(),
        FlowValue::Asset(asset) => asset.filename.clone(),
        FlowValue::Workspace(_) => "workspace".to_owned(),
        FlowValue::Skip => "skipped".to_owned(),
    };
    text.chars().take(VALUE_PREVIEW_CHARS).collect()
}

fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use flow_contracts::session_runtime::{Actor, DeliveryId, GateDecision, GateId, GateKind};
    use flow_contracts::{BoardColumn, RoundSummary};
    use serde_json::{Value, json};

    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn stored(
        seq: u64,
        ts: i64,
        card: Option<&str>,
        payload: EventPayload,
    ) -> Result<StoredEvent, serde_json::Error> {
        serde_json::from_value(
            json!({ "seq": seq, "ts_utc_ms": ts, "card_id": card, "payload": payload }),
        )
    }

    fn session(seq: u64, ts: i64, event: SessionEvent) -> Result<StoredEvent, serde_json::Error> {
        stored(seq, ts, None, EventPayload::Session(event))
    }

    fn invocation(
        id: &str,
        node: &str,
        start: i64,
        extra: Value,
    ) -> Result<InvocationRecord, serde_json::Error> {
        let mut record = json!({
            "id": id, "run_id": "run1", "node_id": node, "agent_id": format!("agent-{node}"),
            "iteration": 1, "is_demo": false, "succeeded": true, "started_at_utc_ms": start,
            "duration_ms": 100, "input_tokens": 10, "output_tokens": 5, "incomplete_metrics": false,
        });
        if let (Some(base), Some(more)) = (record.as_object_mut(), extra.as_object()) {
            base.extend(more.clone());
        }
        serde_json::from_value(record)
    }

    fn turn(extra: Value) -> Result<SessionTurn, serde_json::Error> {
        let mut base = json!({
            "id": "trn_1", "session_id": "ses_1", "order_index": 0, "round": 1, "title": "Any title",
            "requires": "", "output_spec": { "requirement": "Optional", "expected_kind": null, "description": "" },
            "human_gate": false, "loop_label": null, "status": "Running", "started_at_utc_ms": 1,
            "ended_at_utc_ms": null, "duration_ms": 0, "tokens": { "input_tokens": 3, "output_tokens": 4 },
            "agents": [], "outputs": [], "conversation": [], "activity": [],
        });
        if let (Some(b), Some(more)) = (base.as_object_mut(), extra.as_object()) {
            b.extend(more.clone());
        }
        serde_json::from_value(base)
    }

    fn agent(status: &str) -> Value {
        json!({ "agent_id": null, "agent_name": "a", "agent_role": "r", "model_label": "m", "status": status,
            "duration_ms": 0, "tokens": { "input_tokens": 0, "output_tokens": 0 }, "cached_tokens": 0,
            "note": null, "consult_targets": [], "incomplete_metrics": false })
    }

    #[test]
    fn the_session_timeline_derives_every_span_kind_arrow_and_mark_from_stored_rows() -> TestResult
    {
        let node = |id: &str| NodeId::from(id.to_owned());
        let invocations = vec![
            invocation("i1", "dev", 1_000, json!({}))?,
            invocation(
                "i2",
                "dev",
                2_000,
                json!({ "iteration": 2, "succeeded": false }),
            )?,
            invocation("i3", "dev", 3_000, json!({ "iteration": 2 }))?,
            invocation("i4", "qa", 4_000, json!({ "kind": "consult" }))?,
            invocation(
                "i5",
                "qa",
                5_000,
                json!({ "moved": { "meant_harness_id": "a", "meant_model": "x",
                "harness_id": "b", "model": "y", "reason": "rate_limit" } }),
            )?,
            invocation(
                "i6",
                "qa",
                6_000,
                json!({ "stuck": { "reason": "silence" } }),
            )?,
        ];
        let gate = GateId("g1".to_owned());
        let events = vec![
            session(
                1,
                1_500,
                SessionEvent::ConsultAsked {
                    conversation_id: "c".into(),
                    thread_id: "t1".into(),
                    from_node: node("dev"),
                    to_node: node("qa"),
                    from_invocation_id: None,
                    consult_invocation_id: None,
                    preview: "why?".into(),
                },
            )?,
            session(
                2,
                1_700,
                SessionEvent::ConsultAnswered {
                    conversation_id: "c".into(),
                    thread_id: "t1".into(),
                    from_node: node("qa"),
                    to_node: node("dev"),
                    consult_invocation_id: None,
                    preview: "because".into(),
                },
            )?,
            session(
                3,
                7_000,
                SessionEvent::GateOpened {
                    gate_id: gate.clone(),
                    kind: GateKind::ApproveCard,
                    turn_id: None,
                    card_id: None,
                    prompt: "Approve?".into(),
                },
            )?,
            session(
                4,
                8_000,
                SessionEvent::GateResolved {
                    gate_id: gate,
                    decision: GateDecision::Approve,
                    by: Actor::User,
                    turn_id: None,
                    version: None,
                },
            )?,
            stored(
                5,
                8_100,
                None,
                EventPayload::Run(RunEvent::NodeStateChanged {
                    run_id: "run1".into(),
                    node_id: node("lint"),
                    status: NodeRunStatus::Running,
                    iteration: 1,
                    timestamp_unix_ms: 0,
                    error: None,
                    invocation_id: None,
                }),
            )?,
            stored(
                6,
                8_400,
                None,
                EventPayload::Run(RunEvent::NodeStateChanged {
                    run_id: "run1".into(),
                    node_id: node("lint"),
                    status: NodeRunStatus::Succeeded,
                    iteration: 1,
                    timestamp_unix_ms: 0,
                    error: None,
                    invocation_id: None,
                }),
            )?,
            session(
                7,
                9_000,
                SessionEvent::DeliveryFinished {
                    delivery_id: DeliveryId("d1".into()),
                    outcome: DeliveryOutcome::Delivered {
                        previous_head: "a".into(),
                        delivered_head: "b".into(),
                    },
                },
            )?,
        ];
        let names = BTreeMap::from([
            (node("dev"), "Builder".to_owned()),
            (node("qa"), "Checker".to_owned()),
        ]);
        let src = TimelineSources {
            events: &events,
            invocations: &invocations,
            stored_spans: &[],
            node_names: &names,
            agent_names: &BTreeMap::new(),
            code_nodes: &BTreeSet::from([node("lint")]),
            now_utc_ms: 10_000,
        };
        let first = project_session_timeline(&src);
        assert_eq!(
            first,
            project_session_timeline(&src),
            "the projection is deterministic"
        );
        let kinds = |lane: &str| -> Vec<TimelineSpanKind> {
            (first.lanes.iter().find(|l| l.name == lane))
                .map_or_else(Vec::new, |l| l.spans.iter().map(|s| s.kind).collect())
        };
        use TimelineSpanKind as K;
        assert_eq!(kinds("Builder"), [K::Work, K::Work, K::Retry]);
        assert_eq!(
            kinds("Checker"),
            [K::QuestionAnswer, K::FallbackModel, K::Stuck]
        );
        assert_eq!(kinds(PERSON_LANE), [K::GateWait]);
        assert_eq!(kinds("lint"), [K::CodeNode]);
        let arrow = first.arrows.first().ok_or("an arrow")?;
        assert_eq!(
            (
                arrow.from_lane.as_str(),
                arrow.to_lane.as_str(),
                arrow.answered_at_utc_ms
            ),
            ("Builder", "Checker", Some(1_700))
        );
        let mark = first.marks.first().ok_or("a mark")?;
        assert_eq!(
            (mark.kind, mark.succeeded, mark.at_utc_ms),
            (TimelineMarkKind::Delivery, Some(true), 9_000)
        );
        Ok(())
    }

    #[test]
    fn progress_of_and_facts_follow_the_output_contract_and_records_not_names() -> TestResult {
        let cards = turn(
            json!({ "output_spec": { "requirement": "Required", "expected_kind": "Cards", "description": "" },
            "outputs": [{ "id": "o1", "label": "", "kind": "Cards", "summary": "", "card_code": "C-1", "branch_or_path": null,
                "status_badge": null, "asset_hash": null, "created_at_utc_ms": 1 }],
            "card_progress": { "moved_on": 2, "selected": 3 } }),
        )?;
        assert_eq!(
            progress_of(&cards, None),
            TurnProgressFigure { done: 2, total: 3 }
        );
        let reported = TurnProgressFigure { done: 3, total: 3 };
        assert_eq!(
            progress_of(&cards, Some(reported)),
            reported,
            "the driver's count wins"
        );
        assert_eq!(turn_facts(&cards), ["1 card", "2 of 3 moved on"]);
        let agents = turn(json!({ "agents": [agent("Done"), agent("Failed"), agent("Running")] }))?;
        assert_eq!(
            progress_of(&agents, None),
            TurnProgressFigure { done: 2, total: 3 }
        );
        assert_eq!(turn_facts(&agents), ["1 failed"]);
        let skipped = turn(json!({ "status": "Skipped" }))?;
        assert_eq!(
            progress_of(&skipped, None),
            TurnProgressFigure { done: 1, total: 1 }
        );

        let gate = GateId("g1".to_owned());
        let turn_id = cards.id.clone();
        let events = vec![
            session(
                1,
                1,
                SessionEvent::TurnProgress {
                    turn_id: turn_id.clone(),
                    done: 1,
                    total: 3,
                },
            )?,
            session(
                2,
                2,
                SessionEvent::GateOpened {
                    gate_id: gate,
                    kind: GateKind::SelectItems,
                    turn_id: Some(turn_id.clone()),
                    card_id: None,
                    prompt: String::new(),
                },
            )?,
        ];
        let line = project_turn_line(&[cards], &events, Some(&turn_id), BTreeMap::new());
        let entry = line.turns.first().ok_or("one turn")?;
        assert_eq!(
            (
                entry.progress,
                entry.gate_waiting,
                entry.tokens,
                line.last_seq
            ),
            (TurnProgressFigure { done: 1, total: 3 }, true, 7, 2)
        );
        Ok(())
    }

    #[test]
    fn a_card_timeline_groups_by_iteration_and_a_replay_plays_summarized_rounds_as_one_line()
    -> TestResult {
        let card = CardId("crd_1".to_owned());
        let invocations = vec![
            invocation("i1", "dev", 10, json!({ "card_id": "crd_1" }))?,
            invocation(
                "i2",
                "dev",
                30,
                json!({ "card_id": "crd_1", "iteration": 2 }),
            )?,
        ];
        let started = |id: &str, iteration| SessionEvent::InvocationStarted {
            invocation_id: id.into(),
            kind: InvocationKind::Work,
            run_id: "run1".into(),
            node_id: NodeId::from("dev".to_owned()),
            agent_id: "agent-dev".into(),
            turn_id: None,
            card_id: Some(card.clone()),
            iteration,
            harness_id: "h".into(),
            model: None,
            expected_output: None,
        };
        let finished = |id: &str| SessionEvent::InvocationFinished {
            invocation_id: id.into(),
            run_id: "run1".into(),
            node_id: NodeId::from("dev".to_owned()),
            succeeded: true,
            duration_ms: 100,
            error_class: None,
            output_summary: None,
        };
        let moved = |to| SessionEvent::CardMoved {
            card_id: card.clone(),
            from: BoardColumn::Backlog,
            to,
            by: Actor::System,
            previous_branch_head: None,
            reason: None,
            comment: None,
        };
        let events = vec![
            session(1, 1, SessionEvent::RoundStarted { round: 1 })?,
            session(2, 5, moved(BoardColumn::InProgress))?,
            session(3, 10, started("i1", 1))?,
            session(4, 20, finished("i1"))?,
            session(5, 25, SessionEvent::RoundStarted { round: 2 })?,
            session(6, 30, started("i2", 2))?,
            session(7, 40, finished("i2"))?,
            stored(
                8,
                41,
                Some("crd_1"),
                EventPayload::Session(SessionEvent::ErrorOccurred {
                    scope: "s".into(),
                    message: "broke".into(),
                    details: None,
                }),
            )?,
            session(9, 50, moved(BoardColumn::Done))?,
        ];
        let timeline = project_card_timeline(&card, &events, &invocations, &BTreeMap::new());
        let shape: Vec<(u32, Vec<CardTimelineEntryKind>)> = (timeline.iterations.iter())
            .map(|i| (i.iteration, i.entries.iter().map(|e| e.kind).collect()))
            .collect();
        use CardTimelineEntryKind as E;
        assert_eq!(
            shape,
            [
                (1, vec![E::Moved, E::Invocation]),
                (2, vec![E::Invocation, E::Error, E::Moved])
            ]
        );

        let one = NonZeroU32::MIN;
        let rounds = [SessionRoundRecord {
            number: one,
            started_at_utc_ms: 1,
            ended_at_utc_ms: Some(24),
            ending: None,
            reason: None,
            tokens: Default::default(),
            summary: Some(RoundSummary {
                outputs: 2,
                output_bytes: 9,
            }),
        }];
        let replay = project_replay(&events, &rounds);
        assert_eq!(
            replay,
            project_replay(&events, &rounds),
            "the replay is deterministic"
        );
        let kinds: Vec<(ReplayFrameKind, u32)> =
            replay.frames.iter().map(|f| (f.kind, f.round)).collect();
        assert_eq!(
            kinds,
            [
                (ReplayFrameKind::RoundLine, 1),
                (ReplayFrameKind::CardMoved, 2)
            ]
        );
        let line = replay.frames.first().ok_or("a round line")?;
        assert_eq!(
            line.round_summary,
            Some(RoundSummary {
                outputs: 2,
                output_bytes: 9
            })
        );
        Ok(())
    }
}
