//! "Needs you" and "What happened", derived (FTR-ATTENTION).
//!
//! The daemon reads what waits from every known workspace and from the definition files and
//! hands it in as [`AttentionSources`]; this module turns it into the lists a person reads.
//! Pure: no I/O and no clock, so the same sources always give the same lists.

use std::{collections::BTreeMap, num::NonZeroU32};

use flow_contracts::{
    ACTIVITY_FEED_MAX_ITEMS, ActivityFeedItem, ActivityKind, Actor, AgentId, AgentProfile,
    DeliveryOutcome, EventPayload, FlowId, GateDecision, GateId, OpenGate, ProjectId, Session,
    SessionEvent, SessionId, SessionStatus, StoredEvent, UserQuestion,
    catalog::RemovedModelWarning,
    session_runtime::{HeldBreakpoint, LimitHoldSummary},
    triggers::TriggerId,
};

use crate::session_engine::appetite_plan::size_label;

/// Everything the lists are derived from. Every part may be empty; a part the daemon could
/// not read (one workspace's store) is left out and the rest still shows.
#[derive(Clone, Copy, Debug, Default)]
pub struct AttentionSources<'a> {
    /// The sessions that may hold something that waits: every one that has not ended, every
    /// one that failed and every one a delivery fact names, each with its project's id and
    /// name filled in.
    pub sessions: &'a [Session],
    /// The gates that still hold their session: no decision closed them, and neither did the
    /// end of the session, the deletion of their turn or their card leaving Human review.
    pub gates: &'a [OpenGate],
    /// The questions that have no answer yet.
    pub questions: &'a [UserQuestion],
    /// The nodes held at a breakpoint that nobody has decided.
    pub breakpoints: &'a [HeldBreakpoint],
    pub deliveries: &'a [DeliveryWaitFact],
    pub limit_holds: &'a [LimitHoldFact],
    pub triggers: &'a [BlockedTriggerFact],
    pub removed_models: &'a [RemovedModelFact],
    pub unread_programs: &'a [UnreadProgramFact],
    pub unread_code: &'a [UnreadCodeFact],
    /// The agents whose quota windows are read for `QuotaWarning`.
    pub agents: &'a [AgentProfile],
    /// The stored events "What happened" is read from.
    pub feed: &'a [FeedEvent],
}

/// How the latest delivery of a session's work into one folder's target branch ended. A
/// conflict or a refusal leaves the work waiting on the session's branch, for the person.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeliveryWaitFact {
    pub session_id: SessionId,
    /// The linked folder (`LinkedFolder::id`).
    pub folder_id: String,
    pub outcome: DeliveryOutcome,
    /// When that delivery ended.
    pub since_utc_ms: i64,
}

/// A CLI that is held in one workspace, with the project that workspace is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LimitHoldFact {
    pub project_id: Option<ProjectId>,
    pub project_name: String,
    /// The CLI's name as people read it (its descriptor's display name).
    pub harness_name: String,
    pub hold: LimitHoldSummary,
    /// When the CLI was first held.
    pub since_utc_ms: i64,
}

/// A trigger that is on and whose latest firing did not start its session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockedTriggerFact {
    pub project_id: Option<ProjectId>,
    pub project_name: String,
    pub trigger_id: TriggerId,
    pub trigger_name: String,
    /// Why it did not start, in the words of that firing.
    pub detail: Option<String>,
    pub fired_at_utc_ms: i64,
}

/// An agent whose model its CLI's catalog no longer lists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemovedModelFact {
    pub warning: RemovedModelWarning,
    /// The CLI's name as people read it (its descriptor's display name).
    pub harness_name: String,
    /// The project of a project agent; none for a global one.
    pub project_id: Option<ProjectId>,
    pub project_name: String,
    /// When that CLI's catalog was last refreshed.
    pub since_utc_ms: i64,
}

/// A custom agent whose program the person has not read and approved as it is now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnreadProgramFact {
    pub agent_id: AgentId,
    pub agent_name: String,
    /// The project of a project agent; none for a global one.
    pub project_id: Option<ProjectId>,
    pub project_name: String,
    /// The program was approved once and its file has changed since.
    pub changed: bool,
    /// When the agent was last changed.
    pub since_utc_ms: i64,
}

/// A created flow with code nodes that are not reviewed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnreadCodeFact {
    pub flow_id: FlowId,
    pub flow_name: String,
    /// How many of its code nodes are not reviewed.
    pub unread: NonZeroU32,
    /// When the flow was last changed.
    pub since_utc_ms: i64,
}

/// One stored event with the names its row of "What happened" is shown with.
#[derive(Clone, Debug, PartialEq)]
pub struct FeedEvent {
    pub event: StoredEvent,
    pub session_title: String,
    pub project_id: Option<ProjectId>,
    pub project_name: String,
}

/// `minutes` as people say them: `15 min`, `4 h`, `1 h 30 min`.
#[must_use]
pub fn minutes_label(minutes: u64) -> String {
    match (minutes / 60, minutes % 60) {
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m} min"),
    }
}

fn ended_sentence(title: &str, status: SessionStatus) -> Option<String> {
    let how = match status {
        SessionStatus::Completed => "finished",
        SessionStatus::Failed => "failed",
        SessionStatus::Stopped => "was stopped",
        SessionStatus::StoppedAtLimit => "stopped at its round limit",
        SessionStatus::Cancelled => "was cancelled",
        SessionStatus::Running
        | SessionStatus::NeedsYou
        | SessionStatus::BlockedNeedsYou
        | SessionStatus::Pausing
        | SessionStatus::Paused => return None,
    };
    Some(format!("'{title}' {how}"))
}

fn decided_sentence(title: &str, decision: &GateDecision, prompt: Option<&str>) -> String {
    let what = prompt.map(|p| format!(": {p}")).unwrap_or_default();
    match decision {
        GateDecision::Approve => format!("Approved for you in '{title}'{what}"),
        GateDecision::SendBack { .. } => format!("Sent back for you in '{title}'{what}"),
        GateDecision::Select { .. } => format!("Cards were chosen for you in '{title}'"),
        GateDecision::Stop => format!("'{title}' was stopped for you at a decision"),
    }
}

/// The row one event gives, or none: only a session's event that informs has one. A decision
/// or an answer of the person's own is not news to them, and a delivery that did not go
/// through waits for them under "Needs you".
fn feed_row(
    source: &FeedEvent,
    prompts: &BTreeMap<(&SessionId, &GateId), &str>,
) -> Option<ActivityFeedItem> {
    let (stored, title) = (&source.event, source.session_title.as_str());
    let session_id = stored.session_id.as_ref()?;
    let EventPayload::Session(event) = &stored.payload else {
        return None;
    };
    let mut turn_id = stored.turn_id.clone();
    let (kind, sentence) = if let SessionEvent::SessionFinished { status } = event {
        (ActivityKind::SessionEnded, ended_sentence(title, *status)?)
    } else if let SessionEvent::AppetiteExceeded {
        appetite,
        appetite_minutes,
        ..
    } = event
    {
        let (size, limit) = (
            size_label(*appetite),
            minutes_label(u64::from(*appetite_minutes)),
        );
        let sentence = format!("'{title}' passed its {size} appetite of {limit}. Work goes on.");
        (ActivityKind::AppetiteExceeded, sentence)
    } else if let SessionEvent::DeliveryFinished {
        outcome: DeliveryOutcome::Delivered { .. },
        ..
    } = event
    {
        let sentence = format!("The work of '{title}' was delivered");
        (ActivityKind::Delivered, sentence)
    } else if let SessionEvent::GateResolved {
        gate_id,
        decision,
        by,
        turn_id: gate_turn,
        ..
    } = event
        && !matches!(by, Actor::User)
    {
        turn_id = turn_id.or_else(|| gate_turn.clone());
        let prompt = prompts.get(&(session_id, gate_id)).copied();
        let sentence = decided_sentence(title, decision, prompt);
        (ActivityKind::DecidedForYou, sentence)
    } else if let SessionEvent::QuestionAnswered { by, .. } = event {
        let sentence = match by {
            Actor::User => return None,
            Actor::Agent { .. } => format!("A question was answered for you in '{title}'"),
            Actor::System => format!("A question took its default answer in '{title}'"),
        };
        (ActivityKind::DecidedForYou, sentence)
    } else {
        return None;
    };
    Some(ActivityFeedItem {
        id: format!("act_{session_id}_{}", stored.seq),
        kind,
        sentence,
        session_id: Some(session_id.clone()),
        session_title: source.session_title.clone(),
        project_id: source.project_id.clone(),
        project_name: source.project_name.clone(),
        turn_id,
        at_utc_ms: stored.ts_utc_ms,
    })
}

/// "What happened": one row per event of `events` that informs (see [`ActivityKind`]), newest
/// first and then by id, at most [`ACTIVITY_FEED_MAX_ITEMS`] rows. The events may come in any
/// order and from several workspaces; how far back they reach is the caller's read. A gate's
/// own sentence is taken from its `GateOpened` event when `events` holds it.
#[must_use]
pub fn derive_activity_feed(events: &[FeedEvent]) -> Vec<ActivityFeedItem> {
    let mut prompts = BTreeMap::new();
    for source in events {
        if let (
            Some(session_id),
            EventPayload::Session(SessionEvent::GateOpened {
                gate_id, prompt, ..
            }),
        ) = (source.event.session_id.as_ref(), &source.event.payload)
        {
            prompts.insert((session_id, gate_id), prompt.as_str());
        }
    }
    let mut rows: Vec<ActivityFeedItem> = events
        .iter()
        .filter_map(|source| feed_row(source, &prompts))
        .collect();
    rows.sort_by(|a, b| b.at_utc_ms.cmp(&a.at_utc_ms).then_with(|| a.id.cmp(&b.id)));
    rows.truncate(usize::try_from(ACTIVITY_FEED_MAX_ITEMS).unwrap_or(usize::MAX));
    rows
}

#[cfg(test)]
mod tests {
    use flow_contracts::{
        AppetiteChoice, DeliveryId, GateKind, QuestionId, RunEvent, RunId, RunStatus,
    };

    use super::*;

    fn stored(seq: u64, at: i64, session: &str, event: SessionEvent) -> FeedEvent {
        FeedEvent {
            event: StoredEvent {
                seq,
                ts_utc_ms: at,
                session_id: Some(SessionId::new(session)),
                run_id: None,
                turn_id: None,
                card_id: None,
                node_id: None,
                invocation_id: None,
                top_session_id: None,
                session_path: None,
                payload: EventPayload::Session(event),
            },
            session_title: format!("T-{session}"),
            project_id: Some(ProjectId::new("prj_1")),
            project_name: "Shop".to_owned(),
        }
    }

    fn finished(status: SessionStatus) -> SessionEvent {
        SessionEvent::SessionFinished { status }
    }

    fn resolved(gate: &str, decision: GateDecision, by: Actor) -> SessionEvent {
        SessionEvent::GateResolved {
            gate_id: GateId::new(gate),
            decision,
            by,
            turn_id: None,
            version: None,
        }
    }

    fn answered(by: Actor) -> SessionEvent {
        SessionEvent::QuestionAnswered {
            question_id: QuestionId::new("qst_1"),
            by,
            text: String::new(),
            question: None,
        }
    }

    fn delivery(outcome: DeliveryOutcome) -> SessionEvent {
        SessionEvent::DeliveryFinished {
            delivery_id: DeliveryId::new("dlv_1"),
            outcome,
        }
    }

    /// Every kind of row has its sentence, newest first; what the person did themselves, what
    /// waits for them and what is no session's news give no row.
    #[test]
    fn each_informing_event_gives_its_row_and_nothing_else_does() {
        let agent = || Actor::Agent {
            agent_id: AgentId::new("agt_1"),
        };
        let delivered = DeliveryOutcome::Delivered {
            previous_head: "a".to_owned(),
            delivered_head: "b".to_owned(),
        };
        let opened = SessionEvent::GateOpened {
            gate_id: GateId::new("gat_1"),
            kind: GateKind::ApproveOutput,
            turn_id: None,
            card_id: None,
            prompt: "Approve the spec".to_owned(),
        };
        let exceeded = SessionEvent::AppetiteExceeded {
            appetite: AppetiteChoice::Medium,
            appetite_minutes: 240,
            active_secs: 15_000,
        };
        let mut run = stored(20, 99, "ses_1", finished(SessionStatus::Completed));
        run.event.payload = EventPayload::Run(RunEvent::RunStateChanged {
            run_id: RunId::new("run_1"),
            status: RunStatus::Succeeded,
            timestamp_unix_ms: 99,
            error: None,
        });
        let mut loose = stored(21, 99, "ses_1", finished(SessionStatus::Completed));
        loose.event.session_id = None;
        let events = [
            stored(1, 10, "ses_1", finished(SessionStatus::Completed)),
            stored(2, 20, "ses_2", finished(SessionStatus::StoppedAtLimit)),
            stored(3, 30, "ses_1", exceeded),
            stored(4, 40, "ses_1", delivery(delivered)),
            stored(5, 45, "ses_1", opened),
            stored(
                6,
                50,
                "ses_1",
                resolved("gat_1", GateDecision::Approve, Actor::System),
            ),
            stored(
                7,
                60,
                "ses_1",
                resolved("gat_2", GateDecision::Stop, agent()),
            ),
            stored(8, 70, "ses_1", answered(agent())),
            stored(9, 80, "ses_1", answered(Actor::System)),
            // No row: the person's own decision and answer, a delivery that waits, a session
            // that goes on, a run's event and an event of no session.
            stored(
                10,
                90,
                "ses_1",
                resolved("gat_3", GateDecision::Approve, Actor::User),
            ),
            stored(11, 91, "ses_1", answered(Actor::User)),
            stored(
                12,
                92,
                "ses_1",
                delivery(DeliveryOutcome::Conflict { files: vec![] }),
            ),
            stored(13, 93, "ses_1", finished(SessionStatus::Paused)),
            run,
            loose,
        ];
        let rows = derive_activity_feed(&events);
        let got: Vec<(&str, ActivityKind, &str)> = rows
            .iter()
            .map(|r| (r.id.as_str(), r.kind, r.sentence.as_str()))
            .collect();
        let decided = ActivityKind::DecidedForYou;
        assert_eq!(
            got,
            [
                (
                    "act_ses_1_9",
                    decided,
                    "A question took its default answer in 'T-ses_1'"
                ),
                (
                    "act_ses_1_8",
                    decided,
                    "A question was answered for you in 'T-ses_1'"
                ),
                (
                    "act_ses_1_7",
                    decided,
                    "'T-ses_1' was stopped for you at a decision"
                ),
                (
                    "act_ses_1_6",
                    decided,
                    "Approved for you in 'T-ses_1': Approve the spec"
                ),
                (
                    "act_ses_1_4",
                    ActivityKind::Delivered,
                    "The work of 'T-ses_1' was delivered"
                ),
                (
                    "act_ses_1_3",
                    ActivityKind::AppetiteExceeded,
                    "'T-ses_1' passed its Medium appetite of 4 h. Work goes on."
                ),
                (
                    "act_ses_2_2",
                    ActivityKind::SessionEnded,
                    "'T-ses_2' stopped at its round limit"
                ),
                (
                    "act_ses_1_1",
                    ActivityKind::SessionEnded,
                    "'T-ses_1' finished"
                ),
            ]
        );
        assert_eq!(rows[0].project_name, "Shop");
        assert_eq!(rows[0].session_id, Some(SessionId::new("ses_1")));
    }

    /// Rows of one moment are ordered by id, and the feed never holds more than its cap.
    #[test]
    fn ties_go_by_id_and_the_feed_is_capped() {
        let cap = usize::try_from(ACTIVITY_FEED_MAX_ITEMS).unwrap_or(usize::MAX);
        let events: Vec<FeedEvent> = (1..=cap as u64 + 5)
            .map(|seq| {
                let at = if seq <= 2 {
                    1_000
                } else {
                    i64::try_from(seq).unwrap_or(0)
                };
                stored(seq, at, "ses_1", finished(SessionStatus::Failed))
            })
            .collect();
        let rows = derive_activity_feed(&events);
        assert_eq!(rows.len(), cap);
        assert_eq!(rows[0].id, "act_ses_1_1");
        assert_eq!(rows[1].id, "act_ses_1_2");
        assert_eq!(rows[2].at_utc_ms, i64::try_from(cap).unwrap_or(0) + 5);
        assert_eq!(minutes_label(15), "15 min");
        assert_eq!(minutes_label(90), "1 h 30 min");
    }
}
