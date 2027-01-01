//! Pure timeline projections of a session (FTR-TIMELINE): the turn line, the per-agent lanes
//! with their arrows and marks.
//!
//! Everything is computed from stored events and invocation records on each read; nothing is
//! cached and nothing here starts work.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use flow_contracts::OutputKind;
use flow_contracts::session_runtime::{GateId, InvocationKind};
use flow_contracts::{
    AgentId, CardId, DeliveryOutcome, EventPayload, InvocationRecord, NodeId, NodeRunStatus,
    RunEvent, RunId, SessionEvent, SessionTimelineResponse, SessionTimelineSpan, SessionTurn,
    StoredEvent, TimelineArrow, TimelineLane, TimelineLaneSpan, TimelineMark, TimelineMarkKind,
    TimelineSpanKind, TurnId, TurnLineEntry, TurnLineResponse, TurnProgressFigure, TurnStatus,
};

/// The lane of the person: gates and waits for an answer.
pub const PERSON_LANE: &str = "You";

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
    // One card counts once, however many attempts returned an output for it (a candidate swap
    // is one more); an output of cards with no code is one each.
    let coded: BTreeSet<&str> = (turn.outputs.iter())
        .filter_map(|o| o.card_code.as_deref())
        .collect();
    let uncoded = (turn.outputs.iter())
        .filter(|o| o.kind == OutputKind::Cards && o.card_code.is_none())
        .count();
    let cards = coded.len() + uncoded;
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
    let mut open_gates: BTreeMap<&GateId, Option<&TurnId>> = BTreeMap::new();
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
                open_gates.insert(gate_id, turn_id.as_ref());
            }
            Some(SessionEvent::GateResolved { gate_id, .. }) => {
                open_gates.remove(gate_id);
            }
            // Not on the turn line. Named one by one so a new event has to be placed.
            None
            | Some(
                SessionEvent::SessionStarted { .. }
                | SessionEvent::SettingsChanged { .. }
                | SessionEvent::SessionPausing { .. }
                | SessionEvent::SessionPaused { .. }
                | SessionEvent::SessionResumed { .. }
                | SessionEvent::SessionFinished { .. }
                | SessionEvent::SessionReopened { .. }
                | SessionEvent::RoundStarted { .. }
                | SessionEvent::RoundEnded { .. }
                | SessionEvent::StopAsked { .. }
                | SessionEvent::TurnStarted { .. }
                | SessionEvent::TurnFinished { .. }
                | SessionEvent::TurnHeld { .. }
                | SessionEvent::StepRunStarted { .. }
                | SessionEvent::StepRunFinished { .. }
                | SessionEvent::RunCut { .. }
                | SessionEvent::OutputSubmitted { .. }
                | SessionEvent::OutputChecked { .. }
                | SessionEvent::SpecChecked { .. }
                | SessionEvent::CardCreated { .. }
                | SessionEvent::CardMoved { .. }
                | SessionEvent::CardRunStarted { .. }
                | SessionEvent::CardRunFinished { .. }
                | SessionEvent::CardMerged { .. }
                | SessionEvent::CardRetestStarted { .. }
                | SessionEvent::CardRetestFinished { .. }
                | SessionEvent::QuestionAsked { .. }
                | SessionEvent::QuestionRouted { .. }
                | SessionEvent::QuestionAnswered { .. }
                | SessionEvent::DeliveryStarted { .. }
                | SessionEvent::DeliveryFinished { .. }
                | SessionEvent::DeliveryTakeBackStarted { .. }
                | SessionEvent::DeliveryTakenBack { .. }
                | SessionEvent::TargetBroughtIn { .. }
                | SessionEvent::ConflictFixCardAdded { .. }
                | SessionEvent::IntegrationCardAdded { .. }
                | SessionEvent::FollowUpCardAdded { .. }
                | SessionEvent::CardBecameRegression { .. }
                | SessionEvent::BranchesTidied { .. }
                | SessionEvent::CardGitUpdated { .. }
                | SessionEvent::FirstVersionDelivered { .. }
                | SessionEvent::DeliveryRecorded { .. }
                | SessionEvent::PlanEstimated { .. }
                | SessionEvent::AppetiteExceeded { .. }
                | SessionEvent::GitIdentityChanged { .. }
                | SessionEvent::DocumentsSynced { .. }
                | SessionEvent::LimitReached { .. }
                | SessionEvent::UsageRecorded { .. }
                | SessionEvent::ConversationRecorded { .. }
                | SessionEvent::AgentOverrideChanged { .. }
                | SessionEvent::NodeQueueUpdated { .. }
                | SessionEvent::NodeQueueAdmitted { .. }
                | SessionEvent::BreakpointReached { .. }
                | SessionEvent::BreakpointResolved { .. }
                | SessionEvent::OrphanProcessTerminated { .. }
                | SessionEvent::TurnSkipped { .. }
                | SessionEvent::CardUpdated { .. }
                | SessionEvent::CardRunsAgain { .. }
                | SessionEvent::CardsAtOnceChanged { .. }
                | SessionEvent::CardDeleted { .. }
                | SessionEvent::LoopIteration { .. }
                | SessionEvent::InvocationStarted { .. }
                | SessionEvent::InvocationFinished { .. }
                | SessionEvent::ToolCalled { .. }
                | SessionEvent::ToolReturned { .. }
                | SessionEvent::ConsultAsked { .. }
                | SessionEvent::ConsultAnswered { .. }
                | SessionEvent::HandoffSent { .. }
                | SessionEvent::IntegrationResult { .. }
                | SessionEvent::ArtifactCreated { .. }
                | SessionEvent::AssetSaved { .. }
                | SessionEvent::LimitHit { .. }
                | SessionEvent::LimitCleared { .. }
                | SessionEvent::SubagentStarted { .. }
                | SessionEvent::SubagentEnded { .. }
                | SessionEvent::ProcessLeftRunning { .. }
                | SessionEvent::ErrorOccurred { .. }
                | SessionEvent::ChatMessage { .. }
                | SessionEvent::OldTextsCleaned { .. }
                | SessionEvent::ChangeSetRecorded { .. }
                | SessionEvent::ChildSessionStarted { .. }
                | SessionEvent::ChildSessionEnded { .. }
                | SessionEvent::HandoverMade { .. }
                | SessionEvent::PictureRequested { .. }
                | SessionEvent::PictureFulfilled { .. }
                | SessionEvent::AssetsCollected { .. },
            ) => {}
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

type OpenGateInfo<'a> = (i64, Option<&'a TurnId>, Option<&'a CardId>, &'a str);

struct OpenTimelineState<'a> {
    gates: BTreeMap<&'a GateId, OpenGateInfo<'a>>,
    code_runs: BTreeMap<(&'a RunId, &'a NodeId), (i64, Option<&'a str>)>,
    finished: BTreeMap<&'a str, i64>,
    started: Vec<(&'a StoredEvent, &'a SessionEvent)>,
}

fn collect_invocation_spans<'a>(
    src: &'a TimelineSources<'a>,
    lanes: &mut BTreeMap<String, Vec<TimelineLaneSpan>>,
) -> BTreeSet<&'a str> {
    let mut ended: BTreeSet<&'a str> = BTreeSet::new();
    let mut records: Vec<&InvocationRecord> = src.invocations.iter().collect();
    records.sort_by(|a, b| (a.started_at_utc_ms, &a.id).cmp(&(b.started_at_utc_ms, &b.id)));
    let mut failed_before: BTreeSet<(&RunId, &NodeId, Option<&CardId>, u32)> = BTreeSet::new();
    for record in records {
        let key = (
            &record.run_id,
            &record.node_id,
            record.card_id.as_ref(),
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
            succeeded: Some(record.succeeded),
            error_class: record.error_class.filter(|_| !record.succeeded),
        });
    }
    ended
}

fn fold_timeline_events<'a>(
    src: &'a TimelineSources<'a>,
    lanes: &mut BTreeMap<String, Vec<TimelineLaneSpan>>,
    arrows: &mut Vec<TimelineArrow>,
    marks: &mut Vec<TimelineMark>,
) -> OpenTimelineState<'a> {
    let mut state = OpenTimelineState {
        gates: BTreeMap::new(),
        code_runs: BTreeMap::new(),
        finished: BTreeMap::new(),
        started: Vec::new(),
    };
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
                let key = (run_id, node_id);
                if *status == NodeRunStatus::Running {
                    state.code_runs.insert(key, (at, invocation_id.as_deref()));
                } else if let Some((start, invocation)) = state.code_runs.remove(&key) {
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
                            invocation_id: invocation.map(str::to_owned),
                            succeeded: None,
                            error_class: None,
                        });
                }
            }
            EventPayload::Run(_) => {}
            EventPayload::Session(session) => match session {
                SessionEvent::InvocationStarted { .. } => state.started.push((event, session)),
                SessionEvent::InvocationFinished { invocation_id, .. } => {
                    state.finished.insert(invocation_id.as_str(), at);
                }
                SessionEvent::ConsultAsked {
                    thread_id,
                    from_node,
                    to_node,
                    preview,
                    ..
                } => {
                    arrows.push(TimelineArrow {
                        thread_id: thread_id.clone(),
                        from_lane: src.lane_of(from_node, None),
                        to_lane: src.lane_of(to_node, None),
                        asked_at_utc_ms: at,
                        answered_at_utc_ms: None,
                        preview: preview.clone(),
                    });
                }
                SessionEvent::ConsultAnswered { thread_id, .. } => {
                    let open = (arrows.iter_mut().rev())
                        .find(|a| &a.thread_id == thread_id && a.answered_at_utc_ms.is_none());
                    if let Some(arrow) = open {
                        arrow.answered_at_utc_ms = Some(at);
                    }
                }
                SessionEvent::GateOpened {
                    gate_id,
                    turn_id,
                    card_id,
                    prompt,
                    ..
                } => {
                    state
                        .gates
                        .insert(gate_id, (at, turn_id.as_ref(), card_id.as_ref(), prompt));
                }
                SessionEvent::GateResolved { gate_id, .. } => {
                    if let Some(gate) = state.gates.remove(gate_id) {
                        lanes
                            .entry(PERSON_LANE.to_owned())
                            .or_default()
                            .push(gate_span(gate, at, false));
                    }
                }
                SessionEvent::DeliveryFinished { outcome, .. } => marks.push(TimelineMark {
                    kind: TimelineMarkKind::Delivery,
                    at_utc_ms: at,
                    label: wire_name(outcome),
                    succeeded: Some(matches!(outcome, DeliveryOutcome::Delivered { .. })),
                }),
                SessionEvent::LimitHit {
                    harness_id, detail, ..
                } => {
                    // The word a screen puts in words (`quota`, `outage`, `login_gone`), else the CLI.
                    let word = crate::timeline_replay::limit_word(detail.as_deref());
                    marks.push(TimelineMark {
                        kind: TimelineMarkKind::Limit,
                        at_utc_ms: at,
                        label: if word.is_empty() {
                            harness_id.to_string()
                        } else {
                            word
                        },
                        succeeded: None,
                    });
                }
                SessionEvent::LimitReached { detail, .. } => marks.push(TimelineMark {
                    kind: TimelineMarkKind::Limit,
                    at_utc_ms: at,
                    label: detail.clone(),
                    succeeded: None,
                }),
                SessionEvent::RoundStarted { round, .. } => marks.push(TimelineMark {
                    kind: TimelineMarkKind::Round,
                    at_utc_ms: at,
                    label: format!("Round {round}"),
                    succeeded: None,
                }),
                SessionEvent::PictureRequested { request } => marks.push(asset_mark(
                    at,
                    format!(
                        "{} asked for a picture: {}",
                        src.lane_of(&request.node_id, Some(&request.agent_id)),
                        request.name
                    ),
                )),
                SessionEvent::PictureFulfilled { request } => marks.push(asset_mark(
                    at,
                    format!("Picture handed in: {}", request.name),
                )),
                SessionEvent::AssetsCollected { node_id, kept } => marks.push(asset_mark(
                    at,
                    format!(
                        "{kept} {} kept from {}",
                        if *kept == 1 { "file" } else { "files" },
                        src.lane_of(node_id, None)
                    ),
                )),
                // Not drawn on the timeline. Named one by one so a new event has to be placed.
                SessionEvent::SessionStarted { .. }
                | SessionEvent::SettingsChanged { .. }
                | SessionEvent::SessionPausing { .. }
                | SessionEvent::SessionPaused { .. }
                | SessionEvent::SessionResumed { .. }
                | SessionEvent::SessionFinished { .. }
                | SessionEvent::SessionReopened { .. }
                | SessionEvent::RoundEnded { .. }
                | SessionEvent::StopAsked { .. }
                | SessionEvent::TurnStarted { .. }
                | SessionEvent::TurnFinished { .. }
                | SessionEvent::TurnHeld { .. }
                | SessionEvent::StepRunStarted { .. }
                | SessionEvent::StepRunFinished { .. }
                | SessionEvent::RunCut { .. }
                | SessionEvent::OutputSubmitted { .. }
                | SessionEvent::OutputChecked { .. }
                | SessionEvent::SpecChecked { .. }
                | SessionEvent::CardCreated { .. }
                | SessionEvent::CardMoved { .. }
                | SessionEvent::CardRunStarted { .. }
                | SessionEvent::CardRunFinished { .. }
                | SessionEvent::CardMerged { .. }
                | SessionEvent::CardRetestStarted { .. }
                | SessionEvent::CardRetestFinished { .. }
                | SessionEvent::QuestionAsked { .. }
                | SessionEvent::QuestionRouted { .. }
                | SessionEvent::QuestionAnswered { .. }
                | SessionEvent::DeliveryStarted { .. }
                | SessionEvent::DeliveryTakeBackStarted { .. }
                | SessionEvent::DeliveryTakenBack { .. }
                | SessionEvent::TargetBroughtIn { .. }
                | SessionEvent::ConflictFixCardAdded { .. }
                | SessionEvent::IntegrationCardAdded { .. }
                | SessionEvent::FollowUpCardAdded { .. }
                | SessionEvent::CardBecameRegression { .. }
                | SessionEvent::BranchesTidied { .. }
                | SessionEvent::CardGitUpdated { .. }
                | SessionEvent::FirstVersionDelivered { .. }
                | SessionEvent::DeliveryRecorded { .. }
                | SessionEvent::PlanEstimated { .. }
                | SessionEvent::AppetiteExceeded { .. }
                | SessionEvent::GitIdentityChanged { .. }
                | SessionEvent::DocumentsSynced { .. }
                | SessionEvent::UsageRecorded { .. }
                | SessionEvent::ConversationRecorded { .. }
                | SessionEvent::AgentOverrideChanged { .. }
                | SessionEvent::NodeQueueUpdated { .. }
                | SessionEvent::NodeQueueAdmitted { .. }
                | SessionEvent::BreakpointReached { .. }
                | SessionEvent::BreakpointResolved { .. }
                | SessionEvent::OrphanProcessTerminated { .. }
                | SessionEvent::TurnSkipped { .. }
                | SessionEvent::TurnProgress { .. }
                | SessionEvent::CardUpdated { .. }
                | SessionEvent::CardRunsAgain { .. }
                | SessionEvent::CardsAtOnceChanged { .. }
                | SessionEvent::CardDeleted { .. }
                | SessionEvent::LoopIteration { .. }
                | SessionEvent::ToolCalled { .. }
                | SessionEvent::ToolReturned { .. }
                | SessionEvent::HandoffSent { .. }
                | SessionEvent::IntegrationResult { .. }
                | SessionEvent::ArtifactCreated { .. }
                | SessionEvent::AssetSaved { .. }
                | SessionEvent::LimitCleared { .. }
                | SessionEvent::SubagentStarted { .. }
                | SessionEvent::SubagentEnded { .. }
                | SessionEvent::ProcessLeftRunning { .. }
                | SessionEvent::ErrorOccurred { .. }
                | SessionEvent::ChatMessage { .. }
                | SessionEvent::OldTextsCleaned { .. }
                | SessionEvent::ChangeSetRecorded { .. }
                | SessionEvent::ChildSessionStarted { .. }
                | SessionEvent::ChildSessionEnded { .. }
                | SessionEvent::HandoverMade { .. } => {}
            },
        }
    }
    state
}

fn close_open_spans(
    src: &TimelineSources<'_>,
    open: OpenTimelineState<'_>,
    ended: &BTreeSet<&str>,
    lanes: &mut BTreeMap<String, Vec<TimelineLaneSpan>>,
) {
    // Invocations that have no record yet: still running, or ended moments ago.
    for (event, session) in open.started {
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
        let end = open.finished.get(invocation_id.as_str()).copied();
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
                succeeded: None,
                error_class: None,
            });
    }
    for gate in open.gates.into_values() {
        lanes
            .entry(PERSON_LANE.to_owned())
            .or_default()
            .push(gate_span(gate, src.now_utc_ms, true));
    }
    for ((_, node), (start, invocation)) in open.code_runs {
        lanes
            .entry(src.lane_of(node, None))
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
                invocation_id: invocation.map(str::to_owned),
                succeeded: None,
                error_class: None,
            });
    }
}

/// The lanes, arrows and marks of a session, from its events and invocations alone.
#[must_use]
pub fn project_session_timeline(src: &TimelineSources<'_>) -> SessionTimelineResponse {
    let mut lanes: BTreeMap<String, Vec<TimelineLaneSpan>> = BTreeMap::new();
    let ended = collect_invocation_spans(src, &mut lanes);
    let mut arrows: Vec<TimelineArrow> = Vec::new();
    let mut marks: Vec<TimelineMark> = Vec::new();
    let open = fold_timeline_events(src, &mut lanes, &mut arrows, &mut marks);
    close_open_spans(src, open, &ended, &mut lanes);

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
                succeeded: None,
                error_class: None,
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
    (start, turn_id, card_id, prompt): OpenGateInfo<'_>,
    end: i64,
    open: bool,
) -> TimelineLaneSpan {
    TimelineLaneSpan {
        kind: TimelineSpanKind::GateWait,
        label: prompt.to_owned(),
        start_utc_ms: start,
        end_utc_ms: end,
        open,
        turn_id: turn_id.cloned(),
        card_id: card_id.cloned(),
        card_code: None,
        invocation_id: None,
        succeeded: None,
        error_class: None,
    }
}

// ─── Helpers ────────────────────────────────────────────────────────────────

/// A picture or a node's kept files: a quiet row, never a mark that says how it went.
fn asset_mark(at_utc_ms: i64, label: String) -> TimelineMark {
    TimelineMark {
        kind: TimelineMarkKind::Asset,
        at_utc_ms,
        label,
        succeeded: None,
    }
}

fn session_event(event: &StoredEvent) -> Option<&SessionEvent> {
    match &event.payload {
        EventPayload::Session(session) => Some(session),
        EventPayload::Run(_) => None,
    }
}

/// The name an enum value has on the wire (`"Approve"`, `"send_back"`), for a label.
pub(crate) fn wire_name<T: serde::Serialize>(value: &T) -> String {
    match serde_json::to_value(value) {
        Ok(serde_json::Value::String(name)) => name,
        Ok(serde_json::Value::Object(map)) => (map.get("type").and_then(|t| t.as_str()))
            .map(str::to_owned)
            .or_else(|| map.keys().next().cloned())
            .unwrap_or_default(),
        Ok(_) | Err(_) => String::new(),
    }
}

fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

#[cfg(test)]
mod tests {
    use flow_contracts::session_runtime::{Actor, DeliveryId, GateDecision, GateId, GateKind};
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
    fn pictures_and_kept_files_are_quiet_rows_on_the_timeline_and_stay_off_the_card_line()
    -> TestResult {
        let request = |state: Value| {
            json!({ "id": "pic_1", "session_id": "ses_1", "turn_id": "trn_1", "card_id": "crd_1",
                "run_id": "run_1", "node_id": "art", "invocation_id": "inv_1", "agent_id": "agt_1",
                "try_id": "ast_1", "name": "logo", "prompt": "a fox", "size": null, "references": [],
                "watch_folder": null, "target_stem": "assets/logo", "asked_at_utc_ms": 10, "state": state })
        };
        let file = json!({ "hash": "def", "kind": "Image", "mime": "image/png", "size_bytes": 512,
            "filename": "logo.png", "producer_node": "art" });
        let handed = json!({ "state": "fulfilled", "file": file, "by": "watched_folder",
            "original_name": "fox.png", "at_utc_ms": 30 });
        let on_card = |seq: u64, ts: i64, event: Value| -> Result<StoredEvent, serde_json::Error> {
            stored(
                seq,
                ts,
                Some("crd_1"),
                EventPayload::Session(serde_json::from_value(event)?),
            )
        };
        let events = vec![
            on_card(
                1,
                100,
                json!({ "type": "picture_requested", "request": request(json!({ "state": "pending" })) }),
            )?,
            on_card(
                2,
                200,
                json!({ "type": "picture_fulfilled", "request": request(handed) }),
            )?,
            on_card(
                3,
                300,
                json!({ "type": "assets_collected", "node_id": "art", "kept": 1 }),
            )?,
            on_card(
                4,
                400,
                json!({ "type": "assets_collected", "node_id": "art", "kept": 3 }),
            )?,
        ];
        let names = BTreeMap::from([(NodeId::from("art".to_owned()), "Artist".to_owned())]);
        let src = TimelineSources {
            events: &events,
            invocations: &[],
            stored_spans: &[],
            node_names: &names,
            agent_names: &BTreeMap::new(),
            code_nodes: &BTreeSet::new(),
            now_utc_ms: 1_000,
        };
        let timeline = project_session_timeline(&src);
        let rows: Vec<_> = (timeline.marks.iter())
            .map(|m| (m.kind, m.at_utc_ms, m.label.as_str(), m.succeeded))
            .collect();
        let quiet = TimelineMarkKind::Asset;
        assert_eq!(
            rows,
            [
                (quiet, 100, "Artist asked for a picture: logo", None),
                (quiet, 200, "Picture handed in: logo", None),
                (quiet, 300, "1 file kept from Artist", None),
                (quiet, 400, "3 files kept from Artist", None),
            ]
        );
        assert!(timeline.lanes.is_empty() && timeline.arrows.is_empty());
        let card = CardId::from("crd_1".to_owned());
        let line =
            crate::timeline_replay::project_card_timeline(&card, &events, &[], &BTreeMap::new());
        assert!(line.iterations.is_empty(), "{line:?}");
        Ok(())
    }

    #[test]
    fn a_limit_mark_carries_the_word_a_screen_knows_or_else_the_cli() -> TestResult {
        let limit = |seq: u64, detail: Option<&str>| {
            session(
                seq,
                i64::try_from(seq)? * 100,
                SessionEvent::LimitHit {
                    harness_id: "claude".into(),
                    reset_at_utc_ms: None,
                    detail: detail.map(str::to_owned),
                },
            )
            .map_err(Box::<dyn std::error::Error>::from)
        };
        let events = vec![
            limit(1, Some("logingone"))?,
            limit(2, Some("quota"))?,
            limit(3, None)?,
        ];
        let src = TimelineSources {
            events: &events,
            invocations: &[],
            stored_spans: &[],
            node_names: &BTreeMap::new(),
            agent_names: &BTreeMap::new(),
            code_nodes: &BTreeSet::new(),
            now_utc_ms: 1_000,
        };
        let labels: Vec<_> = (project_session_timeline(&src).marks.iter())
            .map(|m| m.label.clone())
            .collect();
        assert_eq!(labels, ["login_gone", "quota", "claude"]);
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
        // A card whose attempt came back again (a swapped candidate) is still one card.
        let again = turn(
            json!({ "output_spec": { "requirement": "Required", "expected_kind": "Asset", "description": "" },
            "outputs": [
                { "id": "o1", "label": "", "kind": "Asset", "summary": "", "card_code": "C-1", "branch_or_path": null,
                    "status_badge": null, "asset_hash": null, "created_at_utc_ms": 1 },
                { "id": "o2", "label": "", "kind": "Asset", "summary": "", "card_code": "C-1", "branch_or_path": null,
                    "status_badge": null, "asset_hash": null, "created_at_utc_ms": 2 }] }),
        )?;
        assert_eq!(turn_facts(&again), ["1 card"]);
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
}
