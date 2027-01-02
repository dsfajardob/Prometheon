//! Pure projections of what happened, for revisiting it without running anything again
//! (FTR-TIMELINE): a card's history grouped by iteration, and the frames a session replay plays.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use flow_contracts::session_runtime::InvocationKind;
use flow_contracts::{
    AgentId, BoardColumn, CardId, CardTimelineEntry, CardTimelineEntryKind, CardTimelineIteration,
    CardTimelineResponse, EventPayload, FlowValue, InvocationRecord, MergeOutcome, ReplayFrame,
    ReplayFrameKind, RetestOutcome, RunEvent, SessionEvent, SessionReplayResponse,
    SessionRoundRecord, StoredEvent,
};

use crate::session_engine::retest::{
    CHECK_TIMEOUT_SECS, retest_finished_line, retest_started_line,
};
use crate::timeline::wire_name;

/// The longest preview of an emitted value in a replay frame.
const VALUE_PREVIEW_CHARS: usize = 80;

// ─── Card timeline ──────────────────────────────────────────────────────────

/// The line of a change to what a card asks (its brief, its acceptance criteria) made while it
/// stood in `column`; `None` when neither changed.
fn asks_changed_label(changed_fields: &[String], column: BoardColumn) -> Option<String> {
    let has = |f: &str| changed_fields.iter().any(|c| c == f);
    let what = match (has("brief"), has("acceptance_criteria")) {
        (true, true) => "Description and acceptance criteria changed",
        (true, false) => "Description changed",
        (false, true) => "Acceptance criteria changed",
        (false, false) => return None,
    };
    Some(format!("{what} while it was {}", column_words(column)))
}

/// A column as a person reads it on the Board.
const fn column_words(column: BoardColumn) -> &'static str {
    match column {
        BoardColumn::Backlog => "in the Backlog",
        BoardColumn::InProgress => "in progress",
        BoardColumn::ToTest => "to test",
        BoardColumn::HumanReview => "waiting for your review",
        BoardColumn::Done => "done",
        BoardColumn::Blocked => "blocked",
    }
}

/// A card's history grouped by iteration: its moves (with why), invocations, consults, briefs,
/// output checks, artifacts, human decisions, merges, limits, integration results and errors,
/// oldest first.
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
    let mut own_invocations: BTreeSet<&str> = records.keys().copied().collect();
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
            reason: None,
            succeeded: None,
            error_class: None,
            duration_ms: None,
            tokens: None,
        };
        let (iteration, item) = match session {
            SessionEvent::InvocationStarted {
                invocation_id,
                card_id: Some(c),
                iteration,
                ..
            } if c == card_id => {
                own_invocations.insert(invocation_id.as_str());
                current = (*iteration).max(1);
                continue;
            }
            SessionEvent::LoopIteration {
                card_id: Some(c),
                iteration,
                ..
            } if c == card_id => {
                current = (*iteration).max(1);
                continue;
            }
            SessionEvent::CardMoved {
                card_id: c,
                to,
                comment,
                reason,
                ..
            } if c == card_id => {
                let mut item = entry(
                    CardTimelineEntryKind::Moved,
                    comment.clone().unwrap_or_default(),
                );
                item.column = Some(*to);
                item.reason = *reason;
                (current, item)
            }
            SessionEvent::CardMerged {
                card_id: c,
                outcome,
            } if c == card_id => {
                let (label, succeeded) = match outcome {
                    MergeOutcome::Merged { commit } => {
                        (commit.chars().take(7).collect(), Some(true))
                    }
                    MergeOutcome::Conflict { files } => (files.join(", "), Some(false)),
                    MergeOutcome::NothingToMerge => (String::new(), None),
                };
                let mut item = entry(CardTimelineEntryKind::Merge, label);
                item.succeeded = succeeded;
                (current, item)
            }
            SessionEvent::LimitHit { detail, .. } if on_card => (
                current,
                entry(CardTimelineEntryKind::Limit, limit_word(detail.as_deref())),
            ),
            SessionEvent::InvocationFinished {
                invocation_id,
                succeeded,
                duration_ms,
                output_summary,
                error_class,
                ..
            } if own_invocations.contains(invocation_id.as_str()) => {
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
                item.error_class = (*error_class).filter(|_| !*succeeded);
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
            SessionEvent::ConsultAsked {
                from_invocation_id,
                preview,
                consult_invocation_id,
                ..
            } if on_card
                || from_invocation_id
                    .as_deref()
                    .is_some_and(|i| own_invocations.contains(i)) =>
            {
                if let Some(id) = consult_invocation_id {
                    own_invocations.insert(id.as_str());
                }
                let mut item = entry(CardTimelineEntryKind::Consult, preview.clone());
                item.invocation_id.clone_from(consult_invocation_id);
                (current, item)
            }
            SessionEvent::HandoffSent {
                card_id: Some(c),
                preview,
                ..
            } if c == card_id => (
                current,
                entry(CardTimelineEntryKind::Brief, preview.clone()),
            ),
            SessionEvent::OutputChecked { result, .. } if on_card => {
                let mut item = entry(CardTimelineEntryKind::OutputCheck, String::new());
                item.succeeded = Some(result.passed());
                (current, item)
            }
            SessionEvent::ArtifactCreated { artifact }
                if artifact.card_id.as_ref() == Some(card_id) =>
            {
                let mut item = entry(CardTimelineEntryKind::Artifact, artifact.name.clone());
                item.artifact_id = Some(artifact.id.clone());
                item.agent_name = Some(artifact.producer.clone());
                (artifact.iteration.max(1), item)
            }
            SessionEvent::GateResolved { decision, .. } if on_card => (
                current,
                entry(CardTimelineEntryKind::HumanAction, wire_name(decision)),
            ),
            SessionEvent::IntegrationResult {
                card_id: Some(c),
                passed,
                summary,
                ..
            } if c == card_id => {
                let mut item = entry(
                    CardTimelineEntryKind::Integration,
                    summary.clone().unwrap_or_default(),
                );
                item.succeeded = Some(*passed);
                (current, item)
            }
            SessionEvent::ErrorOccurred { message, .. } if on_card => (
                current,
                entry(CardTimelineEntryKind::Error, message.clone()),
            ),
            SessionEvent::CardRetestStarted {
                card_id: c,
                with_cards,
                ..
            } if c == card_id => (
                current,
                entry(
                    CardTimelineEntryKind::Retest,
                    retest_started_line(with_cards),
                ),
            ),
            SessionEvent::CardRetestFinished {
                card_id: c,
                with_cards,
                outcome,
                ..
            } if c == card_id => {
                let label = retest_finished_line(with_cards, outcome, CHECK_TIMEOUT_SECS);
                let mut item = entry(CardTimelineEntryKind::Retest, label);
                item.succeeded = Some(matches!(outcome, RetestOutcome::Passed));
                (current, item)
            }
            // What the card asks changed once it had left the Backlog: a plain line, so the
            // change made while its work went on is seen.
            SessionEvent::CardUpdated {
                card_id: c,
                changed_fields,
                column: Some(column),
            } if c == card_id && *column != BoardColumn::Backlog => {
                let Some(label) = asks_changed_label(changed_fields, *column) else {
                    continue;
                };
                (current, entry(CardTimelineEntryKind::Brief, label))
            }
            SessionEvent::CardRunsAgain {
                card_id: c, reason, ..
            } if c == card_id => (current, entry(CardTimelineEntryKind::Brief, reason.clone())),
            // A variant above whose guard did not hold, or an event never on a card's line.
            // Named one by one so a new event has to be placed.
            SessionEvent::InvocationStarted { .. }
            | SessionEvent::LoopIteration { .. }
            | SessionEvent::CardMoved { .. }
            | SessionEvent::CardMerged { .. }
            | SessionEvent::LimitHit { .. }
            | SessionEvent::InvocationFinished { .. }
            | SessionEvent::ConsultAsked { .. }
            | SessionEvent::HandoffSent { .. }
            | SessionEvent::OutputChecked { .. }
            | SessionEvent::ArtifactCreated { .. }
            | SessionEvent::GateResolved { .. }
            | SessionEvent::IntegrationResult { .. }
            | SessionEvent::ErrorOccurred { .. }
            | SessionEvent::SessionStarted { .. }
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
            | SessionEvent::SpecChecked { .. }
            | SessionEvent::GateOpened { .. }
            | SessionEvent::CardCreated { .. }
            | SessionEvent::CardRunStarted { .. }
            | SessionEvent::CardRunFinished { .. }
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
            | SessionEvent::TurnProgress { .. }
            | SessionEvent::CardUpdated { .. }
            | SessionEvent::CardRunsAgain { .. }
            | SessionEvent::CardsAtOnceChanged { .. }
            | SessionEvent::CardDeleted { .. }
            | SessionEvent::ToolCalled { .. }
            | SessionEvent::ToolReturned { .. }
            | SessionEvent::ConsultAnswered { .. }
            | SessionEvent::AssetSaved { .. }
            | SessionEvent::LimitCleared { .. }
            | SessionEvent::SubagentStarted { .. }
            | SessionEvent::SubagentEnded { .. }
            | SessionEvent::ProcessLeftRunning { .. }
            | SessionEvent::ChatMessage { .. }
            | SessionEvent::OldTextsCleaned { .. }
            | SessionEvent::ChangeSetRecorded { .. }
            | SessionEvent::ChildSessionStarted { .. }
            | SessionEvent::ChildSessionEnded { .. }
            | SessionEvent::HandoverMade { .. }
            | SessionEvent::PictureRequested { .. }
            | SessionEvent::PictureFulfilled { .. }
            | SessionEvent::AssetsCollected { .. } => continue,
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

/// The word a limit line or mark shows: what the runner said held the CLI back (its `Debug`
/// name, lower-cased), or nothing when it is not one of the words a screen knows.
pub(crate) fn limit_word(detail: Option<&str>) -> String {
    match detail.unwrap_or_default() {
        "quota" => "quota",
        "outage" => "outage",
        "logingone" | "login_gone" => "login_gone",
        _ => "",
    }
    .to_owned()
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
        let make = |kind,
                    label,
                    node_id: Option<&flow_contracts::NodeId>,
                    node_status,
                    card_id: Option<&CardId>,
                    column,
                    turn_id: Option<&flow_contracts::TurnId>| ReplayFrame {
            seq: event.seq,
            at_utc_ms: event.ts_utc_ms,
            kind,
            round,
            label,
            node_id: node_id.or(event.node_id.as_ref()).cloned(),
            node_status,
            card_id: card_id.or(event.card_id.as_ref()).cloned(),
            column,
            turn_id: turn_id.or(event.turn_id.as_ref()).cloned(),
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
            }) => make(
                ReplayFrameKind::NodeState,
                wire_name(status),
                Some(node_id),
                Some(*status),
                None,
                None,
                None,
            ),
            EventPayload::Run(RunEvent::NodeOutputProduced { node_id, value, .. }) => make(
                ReplayFrameKind::ValueEmitted,
                value_preview(value),
                Some(node_id),
                None,
                None,
                None,
                None,
            ),
            EventPayload::Session(SessionEvent::CardMoved { card_id, to, .. }) => make(
                ReplayFrameKind::CardMoved,
                wire_name(to),
                None,
                None,
                Some(card_id),
                Some(*to),
                None,
            ),
            EventPayload::Session(SessionEvent::TurnStarted { turn_id, .. }) => make(
                ReplayFrameKind::TurnStarted,
                String::new(),
                None,
                None,
                None,
                None,
                Some(turn_id),
            ),
            EventPayload::Session(SessionEvent::TurnFinished { turn_id, status }) => make(
                ReplayFrameKind::TurnFinished,
                wire_name(status),
                None,
                None,
                None,
                None,
                Some(turn_id),
            ),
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
            // The round is in `round`; the line says it once.
            label: String::new(),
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

fn value_preview(value: &FlowValue) -> String {
    let owned;
    let text = match value {
        FlowValue::Text(text) => text.as_str(),
        FlowValue::Json(json) => {
            owned = json.to_string();
            owned.as_str()
        }
        FlowValue::Asset(asset) => asset.filename.as_str(),
        FlowValue::Workspace(_) => "workspace",
        FlowValue::Skip => "skipped",
    };
    text.chars().take(VALUE_PREVIEW_CHARS).collect()
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use flow_contracts::session_runtime::{Actor, CardMoveReason};
    use flow_contracts::{BoardColumn, NodeId, RoundSummary};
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

    /// A change to what the card asks reads on its line once it has left the Backlog, a
    /// change of anything else or in the Backlog does not, and a rerun says why.
    #[test]
    fn a_card_timeline_says_what_the_card_asks_changed_while_it_worked() -> TestResult {
        let card = CardId("crd_1".to_owned());
        let updated = |fields: &[&str], column| SessionEvent::CardUpdated {
            card_id: card.clone(),
            changed_fields: fields.iter().map(|f| (*f).to_owned()).collect(),
            column,
        };
        let events = vec![
            session(
                1,
                10,
                updated(&["acceptance_criteria"], Some(BoardColumn::Backlog)),
            )?,
            session(2, 20, updated(&["title"], Some(BoardColumn::InProgress)))?,
            session(3, 30, updated(&["acceptance_criteria"], None))?,
            session(
                4,
                40,
                updated(
                    &["brief", "acceptance_criteria"],
                    Some(BoardColumn::InProgress),
                ),
            )?,
            session(
                5,
                50,
                SessionEvent::CardRunsAgain {
                    card_id: card.clone(),
                    reason: "running again".to_owned(),
                    note: "Read them again".to_owned(),
                },
            )?,
            session(6, 60, updated(&["brief"], Some(BoardColumn::HumanReview)))?,
        ];
        let line = project_card_timeline(&card, &events, &[], &BTreeMap::new());
        let labels: Vec<(&str, CardTimelineEntryKind)> = (line.iterations.iter())
            .flat_map(|i| &i.entries)
            .map(|e| (e.label.as_str(), e.kind))
            .collect();
        assert_eq!(
            labels,
            vec![
                (
                    "Description and acceptance criteria changed while it was in progress",
                    CardTimelineEntryKind::Brief
                ),
                ("running again", CardTimelineEntryKind::Brief),
                (
                    "Description changed while it was waiting for your review",
                    CardTimelineEntryKind::Brief
                ),
            ]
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

    /// A card's re-test on the combined code is one entry when it starts (running) and one
    /// when it ends: passed, or failed with the command and how it ended (a warning).
    #[test]
    fn a_retest_shows_on_the_card_timeline_as_it_starts_and_ends() -> TestResult {
        let card = CardId("crd_1".to_owned());
        let with_cards = vec!["K-1".to_owned()];
        let evidence = flow_contracts::CheckCommandEvidence {
            command: "npm test".to_owned(),
            exit_code: Some(1),
            timed_out: false,
            output_tail: String::new(),
        };
        let on_card = |seq, event| stored(seq, 1, Some("crd_1"), EventPayload::Session(event));
        let events = vec![
            on_card(
                1,
                SessionEvent::CardRetestStarted {
                    card_id: card.clone(),
                    folder_id: "f".to_owned(),
                    with_cards: with_cards.clone(),
                    session_head: "s".to_owned(),
                    card_head: "c".to_owned(),
                },
            )?,
            on_card(
                2,
                SessionEvent::CardRetestFinished {
                    card_id: card.clone(),
                    folder_id: "f".to_owned(),
                    with_cards: with_cards.clone(),
                    outcome: RetestOutcome::Failed {
                        evidence,
                        commit: None,
                    },
                },
            )?,
            on_card(
                3,
                SessionEvent::CardRetestFinished {
                    card_id: card.clone(),
                    folder_id: "f".to_owned(),
                    with_cards,
                    outcome: RetestOutcome::Passed,
                },
            )?,
        ];
        let timeline = project_card_timeline(&card, &events, &[], &BTreeMap::new());
        let entries: Vec<(CardTimelineEntryKind, &str, Option<bool>)> =
            (timeline.iterations.iter())
                .flat_map(|i| i.entries.iter())
                .map(|e| (e.kind, e.label.as_str(), e.succeeded))
                .collect();
        use CardTimelineEntryKind::Retest;
        assert_eq!(
            entries,
            [
                (Retest, "Re-testing with K-1", None),
                (
                    Retest,
                    "Re-test failed: `npm test` exited with 1",
                    Some(false)
                ),
                (Retest, "Passed with K-1", Some(true)),
            ]
        );
        Ok(())
    }

    #[test]
    fn a_card_timeline_says_why_a_card_moved_what_its_merge_did_and_which_limit_cut_it()
    -> TestResult {
        let card = CardId("crd_1".to_owned());
        let blocked = SessionEvent::CardMoved {
            card_id: card.clone(),
            from: BoardColumn::ToTest,
            to: BoardColumn::Blocked,
            by: Actor::System,
            previous_branch_head: None,
            reason: Some(CardMoveReason::MergeBlocked),
            comment: None,
        };
        let merged = |outcome| SessionEvent::CardMerged {
            card_id: card.clone(),
            outcome,
        };
        let conflict = MergeOutcome::Conflict {
            files: vec!["src/a.rs".into(), "src/b.rs".into()],
        };
        let limit = SessionEvent::LimitHit {
            harness_id: "claude".into(),
            reset_at_utc_ms: None,
            // The runner's word for a lost sign-in, read as the word a screen knows.
            detail: Some("logingone".into()),
        };
        let events = vec![
            session(1, 10, merged(conflict))?,
            session(2, 11, blocked)?,
            stored(3, 12, Some("crd_1"), EventPayload::Session(limit.clone()))?,
            // Another card's limit stays off this card's line.
            stored(4, 13, Some("crd_2"), EventPayload::Session(limit))?,
            session(
                5,
                14,
                merged(MergeOutcome::Merged {
                    commit: "0123456789abcdef".into(),
                }),
            )?,
        ];
        let timeline = project_card_timeline(&card, &events, &[], &BTreeMap::new());
        let entries: Vec<_> = timeline
            .iterations
            .iter()
            .flat_map(|i| &i.entries)
            .collect();
        use CardTimelineEntryKind as E;
        let shape: Vec<_> = (entries.iter())
            .map(|e| (e.kind, e.label.as_str(), e.succeeded, e.reason))
            .collect();
        assert_eq!(
            shape,
            [
                (E::Merge, "src/a.rs, src/b.rs", Some(false), None),
                (E::Moved, "", None, Some(CardMoveReason::MergeBlocked)),
                (E::Limit, "login_gone", None, None),
                (E::Merge, "0123456", Some(true), None),
            ]
        );
        Ok(())
    }

    #[test]
    fn two_summarized_rounds_play_as_two_lines_that_name_their_round_once() -> TestResult {
        let pruned = |number: u32, start: i64, outputs: u32| -> Option<SessionRoundRecord> {
            Some(SessionRoundRecord {
                number: NonZeroU32::new(number)?,
                started_at_utc_ms: start,
                ended_at_utc_ms: Some(start + 5),
                ending: None,
                reason: None,
                tokens: Default::default(),
                summary: Some(RoundSummary {
                    outputs,
                    output_bytes: 1,
                }),
            })
        };
        let rounds = [pruned(1, 1, 2), pruned(2, 10, 3)];
        let rounds: Vec<SessionRoundRecord> = rounds.into_iter().flatten().collect();
        let events = [
            session(1, 1, SessionEvent::RoundStarted { round: 1 })?,
            session(2, 10, SessionEvent::RoundStarted { round: 2 })?,
        ];
        let replay = project_replay(&events, &rounds);
        let lines: Vec<(ReplayFrameKind, u32, &str, Option<u32>)> = (replay.frames.iter())
            .map(|f| {
                let outputs = f.round_summary.map(|r| r.outputs);
                (f.kind, f.round, f.label.as_str(), outputs)
            })
            .collect();
        use ReplayFrameKind::RoundLine;
        assert_eq!(
            lines,
            [(RoundLine, 1, "", Some(2)), (RoundLine, 2, "", Some(3))]
        );
        Ok(())
    }
}
