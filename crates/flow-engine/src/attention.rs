//! "Needs you" and "What happened", derived (FTR-ATTENTION).
//!
//! The daemon reads what waits from every known workspace and from the definition files and
//! hands it in as [`AttentionSources`]; [`derive_attention_snapshot`] turns it into the lists a
//! person reads, and is the only place that decides what is listed, in which order, with which
//! sentence and which button. Pure: no I/O and no clock, so the same sources always give the
//! same lists.

use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroU32,
};

use flow_contracts::{
    ACTIVITY_FEED_MAX_ITEMS, ActivityFeedItem, ActivityKind, Actor, AgentId, AgentProfile,
    AppetiteChoice, AttentionItem, AttentionKind as Kind, AttentionSnapshot, BoardColumn, CardId,
    CardMoveReason, DeliveryOutcome, EventPayload, FailureInfo, FlowId, GateDecision, GateId,
    GateKind, LimitKind, OpenGate, PauseReason, PictureRequest, PictureRequestState, ProjectId,
    Session, SessionCard, SessionEvent, SessionId, SessionStatus, SessionTurn, SpecCheckAttempt,
    StoredEvent, TurnId, TurnStatus, UserQuestion,
    catalog::RemovedModelWarning,
    session_runtime::{BreakpointTarget, HeldBreakpoint, LimitHoldReason, LimitHoldSummary},
    triggers::TriggerId,
};

use crate::failure_rules::{self, failure_of_session, failure_of_turn};
use crate::session_engine::{
    appetite::appetite_minutes,
    appetite_plan::{held_to, size_label},
    lifecycle::is_ended,
};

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
    /// The pictures agents asked the person to make that are not handed in yet.
    pub pictures: &'a [PictureRequest],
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
        | SessionStatus::Paused
        | SessionStatus::BetweenRounds => return None,
    };
    Some(format!("'{title}' {how}"))
}

fn decided_sentence(title: &str, decision: &GateDecision, prompt: Option<&str>) -> String {
    let what = (prompt.and_then(reason)).map_or_else(String::new, |p| format!(": {p}"));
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
    let (stored, title) = (&source.event, name(&source.session_title));
    let session_id = stored.session_id.as_ref()?;
    let EventPayload::Session(event) = &stored.payload else {
        return None;
    };
    let mut turn_id = stored.turn_id.clone();
    // A session inside ends into its flow step: its parent tells what came of it.
    let inside = (stored.top_session_id.as_ref()).is_some_and(|top| top != session_id);
    let (kind, sentence) = if let SessionEvent::SessionFinished { status } = event {
        if inside {
            return None;
        }
        (ActivityKind::SessionEnded, ended_sentence(&title, *status)?)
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
        let sentence = format!("'{title}' passed its {size} size of {limit}. Work goes on.");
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
        let sentence = decided_sentence(&title, decision, prompt);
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
        session_title: title,
        project_id: source.project_id.clone(),
        project_name: name(&source.project_name),
        turn_id,
        at_utc_ms: stored.ts_utc_ms,
        failure: None,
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

/// The most rows of "Needs you" one snapshot holds, the newest kept: ten times what Home shows
/// before "Show all", and a bound on what one answer and one frame carry.
pub const ATTENTION_ITEMS_MAX: usize = 500;
/// The most notices one snapshot holds, the newest kept.
pub const ATTENTION_NOTICES_MAX: usize = 100;
/// A quota window kept on an agent and used this far, in percent, is told as a notice.
const QUOTA_WARNING_PERCENT: u8 = 95;
/// The most characters a row shows of a name taken from a record.
const NAME_CHARS: usize = 100;
/// The most characters a row shows of a reason, a question or a gate's own sentence.
const REASON_CHARS: usize = 200;

/// What a turn says when a person let its output go on without a passing check.
pub const WENT_ON_UNCHECKED: &str = "Went on without a passing check";

/// The turn waits for a person because its last check failed with no retry left and nobody
/// let it go on since: a "go on anyway" given in an earlier round does not answer a later one.
#[must_use]
pub fn check_failed(turn: &SessionTurn) -> Option<&SpecCheckAttempt> {
    let last = turn.spec_checks.as_ref().and_then(|c| c.last())?;
    let went_on = (turn.activity.iter())
        .any(|a| a.text == WENT_ON_UNCHECKED && a.timestamp_utc_ms >= last.checked_at_utc_ms);
    (!last.passed && turn.status == TurnStatus::WaitingForYou && !went_on).then_some(last)
}

/// `text` as one line of at most `max` characters: the marks that turn the direction of text
/// are dropped, every run of white space or control characters is one space, and a longer
/// text is cut on a character boundary and ends with `…`.
fn clip(text: &str, max: usize) -> String {
    let turns = |c: char| matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}');
    let text = text.replace(turns, "").replace(char::is_control, " ");
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= max {
        return line;
    }
    let mut cut: String = line.chars().take(max.saturating_sub(1)).collect();
    cut.push('…');
    cut
}

fn name(text: &str) -> String {
    clip(text, NAME_CHARS)
}

/// A reason as a row shows it; none when it says nothing.
fn reason(text: &str) -> Option<String> {
    Some(clip(text, REASON_CHARS)).filter(|r| !r.is_empty())
}

/// `1 <one>` or `<n> <many>`.
fn count(n: usize, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {many}")
    }
}

/// Whether a session still asks things of the person: it has not ended, or it failed (a
/// failed session keeps its failed turn).
fn is_live(status: SessionStatus) -> bool {
    !is_ended(status) || status == SessionStatus::Failed
}

/// A row of no session and no project; the rule that builds it fills in what it is about.
fn row(id: String, kind: Kind, text: String, act: &str, at: i64) -> AttentionItem {
    AttentionItem {
        id,
        kind,
        session_id: SessionId::new(""),
        session_title: String::new(),
        project_id: None,
        project_name: String::new(),
        turn_id: None,
        card_code: None,
        sentence: text,
        action_label: act.to_owned(),
        waiting_since_utc_ms: at,
        gate: None,
        trigger_id: None,
        breakpoint_id: None,
        reason: None,
        card_id: None,
        agent_id: None,
        harness_id: None,
        flow_id: None,
        top_session_id: None,
        session_path_titles: None,
        failure: None,
    }
}

fn in_project(item: AttentionItem, id: Option<&ProjectId>, project_name: &str) -> AttentionItem {
    AttentionItem {
        project_id: id.cloned(),
        project_name: name(project_name),
        ..item
    }
}

fn of_session(item: AttentionItem, s: &Session) -> AttentionItem {
    AttentionItem {
        session_id: s.id.clone(),
        session_title: name(&s.title),
        ..in_project(item, s.project_id.as_ref(), &s.project_name)
    }
}

fn find_card<'s>(s: &'s Session, id: Option<&CardId>) -> Option<&'s SessionCard> {
    id.and_then(|id| s.cards.iter().find(|c| &c.id == id))
}

fn card_label(card: &SessionCard) -> String {
    format!("Card {} '{}'", name(&card.code), name(&card.title))
}

/// Rule 1: a gate that holds its session, with the button its kind asks for.
fn gate_row(gate: &OpenGate, s: &Session) -> AttentionItem {
    let card = find_card(s, gate.card_id.as_ref());
    let turn = (gate.turn_id.as_ref()).and_then(|id| s.turns.iter().find(|t| &t.id == id));
    let sentence = match (reason(&gate.prompt), card) {
        (Some(prompt), _) => prompt,
        (None, Some(card)) => format!("{} is ready for review", card_label(card)),
        (None, None) => {
            let title = turn.map_or(&s.title, |t| &t.title);
            format!("'{}' waits for your decision", name(title))
        }
    };
    let action = match gate.kind {
        GateKind::SelectItems => "Select cards",
        GateKind::ApproveCard => "Review",
        GateKind::ApproveOutput | GateKind::ApproveFix | GateKind::NodeHumanReview => "Approve",
        GateKind::ConfirmDelivery => "Deliver",
        GateKind::LimitDecision => "Decide",
        GateKind::PreTurnWaitForMe => "Continue",
    };
    let id = format!("att_gate_{}", gate.gate_id);
    let at = gate.opened_at_utc_ms;
    let mut item = row(id, Kind::HumanReviewGate, sentence, action, at);
    item.gate = Some(gate.clone());
    item.turn_id.clone_from(&gate.turn_id);
    item.card_id.clone_from(&gate.card_id);
    item.card_code = card.map(|c| c.code.clone());
    of_session(item, s)
}

/// Rules 2 and 3: a turn that waits for the person, or that failed. A waiting turn that a
/// listed gate or a pending question stands for gives no row, unless its check failed; nor
/// does a review step the session's cards hold (a card blocked, whose own row says what to
/// do, or still at work): no gate of it is open, so there is nothing to review yet.
fn turn_row(s: &Session, t: &SessionTurn, taken: &BTreeSet<&TurnId>) -> Option<AttentionItem> {
    let check = check_failed(t);
    let held_by_cards = || {
        (s.cards.iter()).any(|c| {
            matches!(
                c.column,
                BoardColumn::Blocked | BoardColumn::InProgress | BoardColumn::ToTest
            )
        })
    };
    let (kind, what, action) = match t.status {
        TurnStatus::Failed => (Kind::FailedTurn, "failed", "Retry"),
        TurnStatus::WaitingForYou if check.is_some() => (Kind::FailedTurn, "", "Decide"),
        TurnStatus::WaitingForYou if taken.contains(&t.id) => return None,
        TurnStatus::WaitingForYou if t.human_gate && held_by_cards() => return None,
        TurnStatus::WaitingForYou if t.human_gate => {
            (Kind::HumanReviewGate, "requires human review", "Review")
        }
        TurnStatus::WaitingForYou => (
            Kind::TurnWaitingForYou,
            "is waiting for your input",
            "Continue",
        ),
        TurnStatus::Pending | TurnStatus::Running | TurnStatus::Done | TurnStatus::Skipped => {
            return None;
        }
    };
    let (title, failed) = (name(&t.title), t.status == TurnStatus::Failed);
    let sentence = check.map_or_else(
        || format!("Turn '{title}' {what}"),
        |c| match c.attempt.get() {
            1 => format!("The check of turn '{title}' failed once. Revise it or go on anyway"),
            n => format!("The check of turn '{title}' failed {n} times. Revise it or go on anyway"),
        },
    );
    let infix = if failed { "failed_" } else { "" };
    // Without its own time, the session's creation: a time that no later write moves.
    let (end, start) = (t.ended_at_utc_ms, t.started_at_utc_ms);
    let at = (if failed { end } else { start }).unwrap_or(s.created_at_utc_ms);
    let id = format!("att_turn_{infix}{}", t.id);
    let mut item = row(id, kind, sentence, action, at);
    item.turn_id = Some(t.id.clone());
    item.reason = (check.and_then(|c| c.findings.first())).and_then(|f| reason(&f.message));
    // A failed turn says why in plain words: its failure's own summary, not the raw finding
    // (when anything was said of it at all).
    if failed {
        item.failure = failure_of_turn(t);
        let said = t.failure.is_some() || failure_rules::said_anything(t);
        if let Some(f) = item.failure.as_ref().filter(|_| said) {
            item.reason = reason(&f.summary);
        }
    }
    Some(of_session(item, s))
}

/// Rules 4 and 5: a card in Human review, or blocked, that no listed gate or pending question
/// stands for.
fn card_row(s: &Session, c: &SessionCard, taken: &BTreeSet<&CardId>) -> Option<AttentionItem> {
    let (on, kind, how, action) = match c.column {
        BoardColumn::HumanReview => (
            "review",
            Kind::HumanReviewGate,
            "is ready for human review",
            "Review",
        ),
        BoardColumn::Blocked => ("blocked", Kind::BlockedCard, "is blocked", "Look"),
        BoardColumn::Backlog
        | BoardColumn::InProgress
        | BoardColumn::ToTest
        | BoardColumn::Done => {
            return None;
        }
    };
    if taken.contains(&c.id) {
        return None;
    }
    let sentence = format!("{} {how}", card_label(c));
    let id = format!("att_card_{on}_{}", c.id);
    let mut item = row(id, kind, sentence, action, c.updated_at_utc_ms);
    item.card_id = Some(c.id.clone());
    item.card_code = Some(c.code.clone());
    // A card its failed work left Blocked says why: its latest attempt's failure (the daemon
    // keeps only those of cards whose last move was that one, [`blocked_by_failure`]).
    if kind == Kind::BlockedCard
        && let Some(f) = (s.card_failures.as_deref()).and_then(|all| all.get(&c.id))
    {
        item.reason = reason(&f.summary);
        item.failure = Some(f.clone());
    }
    Some(of_session(item, s))
}

/// Of the cards' latest failed attempts (`Session::card_failures`), the ones that say why a
/// card is Blocked: those of cards whose last move (in `moves`, a session's events oldest first)
/// is the failed-work move (`CardMoveReason::Failed`). A card blocked for another reason (a lost
/// prerequisite, a merge left to the person) keeps its row's own sentence: a failed attempt it
/// also has, a run cut by the block or an older try, is not why it waits. `None`: none is left.
#[must_use]
pub fn blocked_by_failure(
    failures: BTreeMap<CardId, FailureInfo>,
    moves: &[SessionEvent],
) -> Option<BTreeMap<CardId, FailureInfo>> {
    let mut last: BTreeMap<&CardId, Option<CardMoveReason>> = BTreeMap::new();
    for event in moves {
        if let SessionEvent::CardMoved {
            card_id, reason, ..
        } = event
        {
            last.insert(card_id, *reason);
        }
    }
    let failed = |card: &CardId| last.get(card) == Some(&Some(CardMoveReason::Failed));
    let kept: BTreeMap<CardId, FailureInfo> = (failures.into_iter())
        .filter(|(card, _)| failed(card))
        .collect();
    (!kept.is_empty()).then_some(kept)
}

/// Rule 6: the pending questions, one row per card they wait on, else one per turn, waiting
/// since the earliest of them, whose text is the row's reason.
fn question_rows(pending: &[(&UserQuestion, &Session)]) -> Vec<AttentionItem> {
    let mut groups: BTreeMap<&str, (usize, &UserQuestion, &Session)> = BTreeMap::new();
    for &(q, s) in pending {
        let on = find_card(s, q.card_id.as_ref()).map_or(q.turn_id.as_str(), |c| c.id.as_str());
        let group = groups.entry(on).or_insert((0, q, s));
        group.0 += 1;
        if (q.asked_at_utc_ms, &q.id) < (group.1.asked_at_utc_ms, &group.1.id) {
            group.1 = q;
        }
    }
    let item = |(on, (n, first, s)): (&str, (usize, &UserQuestion, &Session))| {
        let card = find_card(s, first.card_id.as_ref());
        let who = match (card, s.turns.iter().find(|t| t.id == first.turn_id)) {
            (Some(card), _) => card_label(card),
            (None, Some(turn)) => format!("Turn '{}'", name(&turn.title)),
            (None, None) => format!("'{}'", name(&s.title)),
        };
        let what = if n == 1 {
            "your answer".to_owned()
        } else {
            format!("{n} answers")
        };
        let (sentence, at) = (format!("{who} waits for {what}"), first.asked_at_utc_ms);
        let id = format!("att_question_{on}");
        let mut item = row(id, Kind::AgentQuestion, sentence, "Answer", at);
        item.reason = reason(&first.prompt_text);
        item.turn_id = Some(first.turn_id.clone());
        item.card_id = card.map(|c| c.id.clone());
        item.card_code = card.map(|c| c.code.clone());
        of_session(item, s)
    };
    groups.into_iter().map(item).collect()
}

/// Rule 7: a session that is paused; never one still pausing, nor one that never started.
fn paused_row(s: &Session) -> Option<AttentionItem> {
    let since = (s.paused_at_utc_ms).or(s.pause_reason.as_ref().map(|_| s.created_at_utc_ms));
    let since = since.filter(|_| s.status == SessionStatus::Paused)?;
    let what = match &s.pause_reason {
        None | Some(PauseReason::User) => "is paused",
        Some(PauseReason::Restart) => "was paused when Prometheon restarted",
        Some(PauseReason::EmergencyStop) => "was paused when everything was stopped",
        Some(PauseReason::Quota { .. }) => "is paused: a CLI ran out of quota",
        Some(PauseReason::Limit {
            kind: LimitKind::BilledCost,
        }) => "is paused: its billed runs reached its cost limit",
        Some(PauseReason::Limit { .. }) => "is paused at a limit",
        Some(PauseReason::Failure { .. }) => "is paused after a failure",
        Some(PauseReason::DisclaimerRequired) => "is paused until you accept the disclaimer",
    };
    let sentence = format!("'{}' {what}", name(&s.title));
    let id = format!("att_paused_{}", s.id);
    let mut item = row(id, Kind::SessionPaused, sentence, "Resume", since);
    if let Some(PauseReason::Failure { message }) = &s.pause_reason {
        item.reason = reason(message);
    }
    Some(of_session(item, s))
}

/// Rule 8: the latest delivery into a folder did not go through, whatever the session's state.
fn delivery_row(fact: &DeliveryWaitFact, s: &Session) -> Option<AttentionItem> {
    let t = name(&s.title);
    let sentence = match &fact.outcome {
        DeliveryOutcome::Delivered { .. } => return None,
        DeliveryOutcome::Conflict { files } if files.is_empty() => {
            format!("The work of '{t}' could not be delivered because of a conflict")
        }
        DeliveryOutcome::Conflict { files } => {
            let n = count(files.len(), "file conflicts", "files conflict");
            format!("The work of '{t}' could not be delivered: {n}")
        }
        DeliveryOutcome::Refused { .. } => format!("The work of '{t}' was not delivered"),
    };
    let id = format!("att_delivery_{}_{}", s.id, fact.folder_id);
    let at = fact.since_utc_ms;
    let mut item = row(id, Kind::DeliveryWaiting, sentence, "Look", at);
    if let DeliveryOutcome::Refused { reason: why, .. } = &fact.outcome {
        item.reason = reason(why);
    }
    Some(of_session(item, s))
}

/// Rule 9: a CLI held in a project. Its next try is never said: it changes with the clock.
fn hold_row(fact: &LimitHoldFact) -> AttentionItem {
    let what = match fact.hold.why {
        LimitHoldReason::Quota => "is out of quota",
        LimitHoldReason::Outage => "does not answer",
        LimitHoldReason::LoginGone => "is logged out",
    };
    let project = Some(name(&fact.project_name)).filter(|p| !p.is_empty());
    let place = project.map_or_default(|p| format!(" in '{p}'"));
    let sentence = format!("{} {what}{place}", name(&fact.harness_name));
    let key =
        (fact.project_id.as_ref()).map_or(fact.hold.workspace_root.as_str(), ProjectId::as_str);
    let id = format!("att_quota_{key}_{}", fact.hold.harness_id);
    let at = fact.since_utc_ms;
    let mut item = row(id, Kind::QuotaExhausted, sentence, "Try now", at);
    item.harness_id = Some(fact.hold.harness_id.clone());
    let waiting = fact.hold.waiting.len();
    item.reason = (waiting > 0).then(|| count(waiting, "run waits", "runs wait"));
    in_project(item, fact.project_id.as_ref(), &fact.project_name)
}

/// Rule 10: a trigger that is on and whose latest firing did not start its session.
fn trigger_row(fact: &BlockedTriggerFact) -> AttentionItem {
    let trigger = name(&fact.trigger_name);
    let sentence = format!("Trigger '{trigger}' did not start its session");
    let id = format!("att_trigger_{}", fact.trigger_id);
    let at = fact.fired_at_utc_ms;
    let mut item = row(id, Kind::BlockedTrigger, sentence, "Look", at);
    item.reason = fact.detail.as_deref().and_then(reason);
    item.trigger_id = Some(fact.trigger_id.clone());
    in_project(item, fact.project_id.as_ref(), &fact.project_name)
}

/// Rule 11: an agent whose model its CLI no longer lists, with the first model to try instead.
fn removed_model_row(fact: &RemovedModelFact) -> AttentionItem {
    let w = &fact.warning;
    let instead = (w.suggested_replacements.first()).map(|m| format!(" Try '{}'.", name(m)));
    let sentence = format!(
        "Agent '{}' uses model '{}', which {} no longer lists.{}",
        name(&w.agent_name),
        name(&w.missing_model),
        name(&fact.harness_name),
        instead.unwrap_or_default()
    );
    let id = format!("att_model_removed_{}", w.agent_id);
    let at = fact.since_utc_ms;
    let mut item = row(id, Kind::ModelRemoved, sentence, "Choose another", at);
    item.agent_id = Some(AgentId::new(w.agent_id.as_str()));
    item.harness_id = Some(w.harness_id.clone());
    in_project(item, fact.project_id.as_ref(), &fact.project_name)
}

/// Rule 12: a custom agent whose program nobody approved as it is now.
fn program_row(fact: &UnreadProgramFact) -> AttentionItem {
    let agent = name(&fact.agent_name);
    let sentence = if fact.changed {
        format!("The program of agent '{agent}' changed since you approved it")
    } else {
        format!("Nobody has read the program of agent '{agent}'")
    };
    let id = format!("att_program_{}", fact.agent_id);
    let at = fact.since_utc_ms;
    let mut item = row(id, Kind::UnreadProgram, sentence, "Read", at);
    item.agent_id = Some(fact.agent_id.clone());
    in_project(item, fact.project_id.as_ref(), &fact.project_name)
}

/// Rule 13: a created flow with scripts nobody has read.
fn code_row(fact: &UnreadCodeFact) -> AttentionItem {
    let n = usize::try_from(fact.unread.get()).unwrap_or(usize::MAX);
    let (flow, scripts) = (name(&fact.flow_name), count(n, "script", "scripts"));
    let sentence = format!("Flow '{flow}' has {scripts} nobody has read");
    let (id, at) = (format!("att_code_{}", fact.flow_id), fact.since_utc_ms);
    let mut item = row(id, Kind::UnreadCodeNode, sentence, "Read", at);
    item.flow_id = Some(fact.flow_id.clone());
    item
}

/// Rule 14: a node held at a breakpoint, named by its agent's label in the flow as launched,
/// else by its turn's title, else by its session's: never by an id.
fn breakpoint_row(held: &HeldBreakpoint, s: &Session) -> AttentionItem {
    let state = &held.held;
    let mut agents = s.launch_snapshot.iter().flat_map(|l| &l.flow.agents);
    let agent = agents.find(|a| a.node_id == state.node_id);
    let turn = (state.turn_id.as_ref()).and_then(|id| s.turns.iter().find(|t| &t.id == id));
    let label = agent.map_or(turn.map_or(&s.title, |t| &t.title), |a| &a.label);
    let sentence = format!("'{}' waits at a breakpoint before it runs", name(label));
    let id = format!("att_bkp_{}", held.breakpoint_id);
    let at = state.held_at_utc_ms;
    let mut item = row(id, Kind::BreakpointReached, sentence, "Look", at);
    item.breakpoint_id = Some(held.breakpoint_id.clone());
    item.turn_id.clone_from(&state.turn_id);
    if let BreakpointTarget::Card { card_id } = &state.target {
        item.card_code = find_card(s, Some(card_id)).map(|c| c.code.clone());
        item.card_id = Some(card_id.clone());
    }
    of_session(item, s)
}

/// Rule 15: a picture an agent asked the person to make. The reason is the agent's name: its
/// profile's, else its label in the flow as launched.
fn picture_row(p: &PictureRequest, s: &Session, agents: &[AgentProfile]) -> AttentionItem {
    let profile = agents.iter().find(|a| a.id == p.agent_id).map(|a| &a.name);
    let mut in_flow = s.launch_snapshot.iter().flat_map(|l| &l.flow.agents);
    let node = in_flow.find(|a| a.node_id == p.node_id || a.agent_id.as_ref() == Some(&p.agent_id));
    let sentence = format!("Make this picture: {}", name(&p.name));
    let id = format!("att_pic_{}", p.id);
    let mut item = row(
        id,
        Kind::PictureWanted,
        sentence,
        "Hand in",
        p.asked_at_utc_ms,
    );
    let who = profile.or(node.map(|a| &a.label));
    item.reason = who.map(|n| name(n)).filter(|n| !n.is_empty());
    item.turn_id = Some(p.turn_id.clone());
    item.card_code = find_card(s, p.card_id.as_ref()).map(|c| c.code.clone());
    item.card_id.clone_from(&p.card_id);
    item.agent_id = Some(p.agent_id.clone());
    of_session(item, s)
}

/// Notice N1: a session that has not ended went past its size. Work goes on.
fn size_notice(s: &Session) -> Option<AttentionItem> {
    let since = (s.appetite_warned_at_utc_ms).filter(|_| !is_ended(s.status))?;
    let size = held_to(s.appetite, s.resolved_appetite).filter(|a| *a != AppetiteChoice::Auto);
    let size = size.unwrap_or(AppetiteChoice::Medium);
    let policy = (s.launch_snapshot.as_ref()).and_then(|l| l.flow.appetite);
    let minutes = appetite_minutes(&policy.unwrap_or_default(), size);
    let limit = minutes.map(|m| format!(" of {}", minutes_label(u64::from(m))));
    let sentence = format!(
        "The work has taken more than its {} size{}; it goes on.",
        size_label(size),
        limit.unwrap_or_default()
    );
    let id = format!("att_appetite_{}", s.id);
    let mut item = row(id, Kind::AppetiteExceeded, sentence, "Look", since);
    item.turn_id.clone_from(&s.active_turn_id);
    Some(of_session(item, s))
}

/// Notice N2: each quota window a person keeps on `agent` that is nearly used up.
fn quota_notices(agent: &AgentProfile) -> impl Iterator<Item = AttentionItem> + '_ {
    let windows = agent.ui_meta.iter().flat_map(|m| &m.quota_windows);
    let nearly_used = windows.filter(|w| w.used_percent >= QUOTA_WARNING_PERCENT);
    nearly_used.map(move |w| {
        let (who, label) = (name(&agent.name), name(&w.label));
        let resets = reason(&w.reset_note).map(|n| format!(" ({n})"));
        let used = format!("'{who}' has used {}% of '{label}'", w.used_percent);
        let sentence = format!("{used}{}", resets.unwrap_or_default());
        let id = format!("att_quota_warning_{}_{label}", agent.id);
        let at = agent.updated_at_utc_ms;
        let mut item = row(id, Kind::QuotaWarning, sentence, "Look", at);
        item.agent_id = Some(agent.id.clone());
        item.project_id.clone_from(&agent.project_id);
        item
    })
}

/// `item` with the tree of its session when that session is inside another: its top session
/// and the titles above it, an unknown one as `…`.
fn in_tree(sessions: &BTreeMap<&SessionId, &Session>, item: AttentionItem) -> AttentionItem {
    let link = (sessions.get(&item.session_id)).and_then(|s| s.child_of.as_ref());
    let Some(link) = link else {
        return item;
    };
    let title = |id: &SessionId| {
        sessions
            .get(id)
            .map_or_else(|| "…".to_owned(), |s| name(&s.title))
    };
    AttentionItem {
        top_session_id: Some(link.top_session_id.clone()),
        session_path_titles: Some(link.session_path.iter().map(title).collect()),
        ..item
    }
}

/// Newest first, then by id; one row per id; at most `max` rows.
fn ordered(mut rows: Vec<AttentionItem>, max: usize) -> Vec<AttentionItem> {
    rows.sort_by(|a, b| {
        (b.waiting_since_utc_ms.cmp(&a.waiting_since_utc_ms)).then_with(|| a.id.cmp(&b.id))
    });
    let mut seen = BTreeSet::new();
    rows.retain(|r| seen.insert(r.id.clone()));
    rows.truncate(max);
    rows
}

/// Everything that waits for the person (`items`, by the sixteen rules of the FTR-ATTENTION
/// note, §3.1, and a wanted picture), what they should only know (`notices`, never counted: a passed size, a quota
/// window nearly used up) and "What happened" ([`derive_activity_feed`] of `src.feed`).
///
/// A session that ended gives only its delivery rows; a failed one keeps its failed turn. A
/// row whose session is not in `src` is dropped. `items` and `notices` go newest first
/// (`waiting_since_utc_ms`), then by `id`; an id is listed once, and at most
/// [`ATTENTION_ITEMS_MAX`] and [`ATTENTION_NOTICES_MAX`] are kept. No sentence holds a time
/// that changes with the clock, so the same sources, in any order, give the same snapshot.
/// A row of a session inside another names its top session and the titles above it; such a
/// session's end is not news of "What happened" (its parent goes on).
#[must_use]
pub fn derive_attention_snapshot(src: &AttentionSources<'_>) -> AttentionSnapshot {
    let sessions: BTreeMap<&SessionId, &Session> =
        src.sessions.iter().map(|s| (&s.id, s)).collect();
    let live = |id: &SessionId| sessions.get(id).copied().filter(|s| is_live(s.status));
    let gates: Vec<_> = (src.gates.iter())
        .filter_map(|g| Some((g, live(&g.session_id)?)))
        .collect();
    let pending: Vec<_> = (src.questions.iter())
        .filter(|q| q.answered_by.is_none())
        .filter_map(|q| Some((q, live(&q.session_id)?)))
        .collect();
    let pictures: Vec<_> = (src.pictures.iter())
        .filter(|p| p.state == PictureRequestState::Pending)
        .filter_map(|p| Some((p, live(&p.session_id)?)))
        .collect();
    let turns: BTreeSet<&TurnId> = (gates.iter().filter_map(|(g, _)| g.turn_id.as_ref()))
        .chain(pending.iter().map(|(q, _)| &q.turn_id))
        .chain(pictures.iter().map(|(p, _)| &p.turn_id))
        .collect();
    let cards: BTreeSet<&CardId> = (gates.iter().filter_map(|(g, _)| g.card_id.as_ref()))
        .chain(pending.iter().filter_map(|(q, _)| q.card_id.as_ref()))
        .chain(pictures.iter().filter_map(|(p, _)| p.card_id.as_ref()))
        .collect();

    let mut items: Vec<AttentionItem> = gates.iter().map(|(g, s)| gate_row(g, s)).collect();
    items.extend(question_rows(&pending));
    items.extend(pictures.iter().map(|(p, s)| picture_row(p, s, src.agents)));
    for s in sessions.values().copied().filter(|s| is_live(s.status)) {
        items.extend(s.turns.iter().filter_map(|t| turn_row(s, t, &turns)));
        items.extend(s.cards.iter().filter_map(|c| card_row(s, c, &cards)));
        items.extend(paused_row(s));
    }
    // Only the newest fact of a folder counts, so a delivery that went through settles the
    // conflict before it. A fact of no known folder is never merged with another.
    let mut newest: BTreeMap<(&SessionId, &String), i64> = BTreeMap::new();
    for d in src.deliveries.iter().filter(|d| !d.folder_id.is_empty()) {
        let at = (newest.entry((&d.session_id, &d.folder_id))).or_insert(d.since_utc_ms);
        *at = (*at).max(d.since_utc_ms);
    }
    let last = |d: &&DeliveryWaitFact| {
        (newest.get(&(&d.session_id, &d.folder_id))).is_none_or(|at| *at == d.since_utc_ms)
    };
    let delivery = |d: &DeliveryWaitFact| delivery_row(d, sessions.get(&d.session_id)?);
    items.extend(src.deliveries.iter().filter(last).filter_map(delivery));
    let ongoing = |id: &SessionId| sessions.get(id).copied().filter(|s| !is_ended(s.status));
    let held = |b: &HeldBreakpoint| Some(breakpoint_row(b, ongoing(&b.held.session_id)?));
    items.extend(src.breakpoints.iter().filter_map(held));
    items.extend(src.limit_holds.iter().map(hold_row));
    items.extend(src.triggers.iter().map(trigger_row));
    items.extend(src.removed_models.iter().map(removed_model_row));
    items.extend(src.unread_programs.iter().map(program_row));
    items.extend(src.unread_code.iter().map(code_row));

    let notices = (sessions.values().copied().filter_map(size_notice))
        .chain(src.agents.iter().flat_map(quota_notices))
        .collect();
    let tree = |rows: Vec<AttentionItem>| -> Vec<AttentionItem> {
        rows.into_iter().map(|i| in_tree(&sessions, i)).collect()
    };
    let (items, notices) = (tree(items), tree(notices));
    AttentionSnapshot {
        items: ordered(items, ATTENTION_ITEMS_MAX),
        notices: ordered(notices, ATTENTION_NOTICES_MAX),
        activity: with_session_failures(derive_activity_feed(src.feed), &sessions),
    }
}

/// The newest `SessionEnded` row of each session that is `Failed` now carries why: the failure
/// of its first failed turn, which the row then names.
fn with_session_failures(
    mut rows: Vec<ActivityFeedItem>,
    sessions: &BTreeMap<&SessionId, &Session>,
) -> Vec<ActivityFeedItem> {
    let mut seen = BTreeSet::new();
    for row in rows
        .iter_mut()
        .filter(|r| r.kind == ActivityKind::SessionEnded)
    {
        let Some(id) = row.session_id.clone() else {
            continue;
        };
        let Some(session) = sessions
            .get(&id)
            .filter(|s| s.status == SessionStatus::Failed)
        else {
            continue;
        };
        if !seen.insert(id) {
            continue;
        }
        if let Some((turn_id, failure)) = failure_of_session(session) {
            row.turn_id = Some(turn_id);
            row.failure = Some(failure);
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use flow_contracts::{
        AppetiteChoice, AssetHandle, AssetKind, AttentionKind, Blake3Hash, DeliveryId,
        FindingSeverity, GateKind, HarnessId, LimitKind, NodeId, OutputFinding, OutputKind,
        PictureHandedInBy, PictureRequestId, PlanQuotaWindow, QuestionAnsweredBy, QuestionId,
        QuotaStatus, RunEvent, RunId, RunStatus, TokenUsage, TurnActivityItem,
        TurnOutputRequirement, TurnOutputSpec,
        session_runtime::{BreakpointId, HeldBreakpointState, LimitWaitingInvocation},
    };
    use serde_json::json;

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
            prompt: "Approve\n   the spec".to_owned(),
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
                    "'T-ses_1' passed its Medium size of 4 h. Work goes on."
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

        // A title and a project's name are one bounded line; a gate with no sentence of its own
        // leaves no ": ".
        let approved = resolved("gat_4", GateDecision::Approve, Actor::System);
        let mut long = stored(1, 1, "ses_3", approved);
        long.session_title = format!("Long\n{}", "x".repeat(NAME_CHARS));
        long.project_name = "My\t shop".to_owned();
        let mut blank = long.clone();
        blank.event.payload = EventPayload::Session(SessionEvent::GateOpened {
            gate_id: GateId::new("gat_4"),
            kind: GateKind::ApproveOutput,
            turn_id: None,
            card_id: None,
            prompt: " \n ".to_owned(),
        });
        let cut = derive_activity_feed(&[blank, long]);
        let title = format!("Long {}…", "x".repeat(NAME_CHARS - 6));
        let sentence = format!("Approved for you in '{title}'");
        let got: Vec<_> = (cut.iter())
            .map(|r| (&r.sentence, &r.session_title, r.project_name.as_str()))
            .collect();
        assert_eq!(got, [(&sentence, &title, "My shop")]);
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

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// What the person reads of a row: a notice or not, id, kind, sentence, button, reason.
    type Row<'a> = (
        bool,
        &'a str,
        AttentionKind,
        &'a str,
        &'a str,
        Option<&'a str>,
    );

    fn view(notice: bool, i: &AttentionItem) -> Row<'_> {
        let (id, sentence) = (i.id.as_str(), i.sentence.as_str());
        let (action, why) = (i.action_label.as_str(), i.reason.as_deref());
        (notice, id, i.kind, sentence, action, why)
    }

    fn rows(snap: &AttentionSnapshot) -> Vec<Row<'_>> {
        let items = snap.items.iter().map(|i| view(false, i));
        items
            .chain(snap.notices.iter().map(|i| view(true, i)))
            .collect()
    }

    fn ids(items: &[AttentionItem]) -> Vec<&str> {
        items.iter().map(|i| i.id.as_str()).collect()
    }

    /// One live session "Checkout" of project "Shop", launched with a flow whose node `nod_1`
    /// is the agent "Writer" and whose Medium size is 4 h, and the records to add to it.
    #[derive(Clone)]
    struct World {
        sessions: Vec<Session>,
        gates: Vec<OpenGate>,
        questions: Vec<UserQuestion>,
        breakpoints: Vec<HeldBreakpoint>,
        deliveries: Vec<DeliveryWaitFact>,
        holds: Vec<LimitHoldFact>,
        triggers: Vec<BlockedTriggerFact>,
        models: Vec<RemovedModelFact>,
        programs: Vec<UnreadProgramFact>,
        code: Vec<UnreadCodeFact>,
        agents: Vec<AgentProfile>,
        pictures: Vec<PictureRequest>,
        card: SessionCard,
        question: UserQuestion,
        agent: AgentProfile,
        picture: PictureRequest,
    }

    impl World {
        fn new() -> Result<Self, serde_json::Error> {
            let at = json!({"x": 0, "y": 0});
            let flow = json!({"schema_version": 1, "flow_id": "flw_1", "name": "F",
                "description": "", "is_template": false, "engine_class": "TurnRoundFlowEngine",
                "start_node": {"node_id": "start", "label": "Start", "position": at},
                "end_node": {"node_id": "end", "label": "End", "position": at},
                "turns": [], "inputs": [], "loops": [], "connections": [],
                "agents": [{"node_id": "nod_1", "label": "Writer", "position": at}],
                "appetite": {"small_minutes": 15, "medium_minutes": 240, "large_minutes": 480,
                    "overflow_ratio": 1.5}});
            let session = json!({"id": "ses_1", "project_id": "prj_1", "project_name": "Shop",
                "title": "Checkout", "brief": "", "status": "Running", "yolo_enabled": false,
                "delivered_round": 0, "current_round": 1, "delivery_policy": "Manual",
                "commit_author_mode": "KeepAgentName", "active_turn_id": null,
                "linked_run_id": null, "turns": [], "cards": [], "timeline": [], "assets": [],
                "created_at_utc_ms": 1, "updated_at_utc_ms": 2,
                "launch_snapshot": {"flow": flow, "skipped_step_ids": [],
                    "launched_at_utc_ms": 1}});
            let card = json!({"id": "crd_0", "session_id": "ses_1", "code": "C-1",
                "title": "Login", "brief": "", "column": "Backlog", "group_name": null,
                "tags": [], "depends_on_codes": [], "author_name": "u", "round": 1,
                "iteration": 0, "max_iterations": 1, "size": "M", "branch_name": null,
                "commits_count": 0, "passed_qa_first_try": false, "sent_back_count": 0,
                "total_tokens": 0, "updated_at_utc_ms": 3});
            let question = json!({"id": "qst_0", "session_id": "ses_1", "turn_id": "trn_1",
                "node_id": "nod_1", "invocation_id": "inv_1", "round_number": 1,
                "dedup_key": "k", "prompt_text": "", "rationale": "r", "choices": [],
                "default_answer": "d", "asked_at_utc_ms": 0});
            let agent = json!({"id": "agt_1", "project_id": null, "name": "Writer",
                "role": "Writes", "avatar_cas_hash": null,
                "runtime": {"runtime_kind": "cli_harness", "provider": "FakeCli",
                    "model": "model-a", "effort": null, "system_prompt": "", "main_prompt": "",
                    "tools": {"read": true, "edit": false, "shell": false, "web": false,
                        "library_item_ids": []}},
                "output_contract": {"kind": "code", "check_command": null},
                "budgets": {"timeout_secs": 60, "max_turns": 1, "max_consults": 0},
                "ui_meta": {"category": "Dev", "archived": false, "icon_glyph": null,
                    "icon_color": null, "stop_on_repeat": false,
                    "fallback_models": [], "fallback_when_judging": false, "quota_windows": []},
                "created_at_utc_ms": 1, "updated_at_utc_ms": 4});
            let picture = json!({"id": "pic_0", "session_id": "ses_1", "turn_id": "trn_1",
                "card_id": null, "run_id": "run_1", "node_id": "nod_1", "invocation_id": "inv_1",
                "agent_id": "agt_9", "try_id": "atr_1", "name": "Hero banner",
                "prompt": "A fox", "size": null, "references": [], "watch_folder": null,
                "target_stem": "assets/hero", "asked_at_utc_ms": 0,
                "state": {"state": "pending"}});
            Ok(Self {
                sessions: vec![serde_json::from_value(session)?],
                gates: Vec::new(),
                questions: Vec::new(),
                breakpoints: Vec::new(),
                deliveries: Vec::new(),
                holds: Vec::new(),
                triggers: Vec::new(),
                models: Vec::new(),
                programs: Vec::new(),
                code: Vec::new(),
                agents: Vec::new(),
                pictures: Vec::new(),
                card: serde_json::from_value(card)?,
                question: serde_json::from_value(question)?,
                agent: serde_json::from_value(agent)?,
                picture: serde_json::from_value(picture)?,
            })
        }

        fn s(&mut self) -> &mut Session {
            &mut self.sessions[0]
        }

        fn add_turn(&mut self, id: &str, status: TurnStatus) -> &mut SessionTurn {
            let turns = &mut self.sessions[0].turns;
            turns.push(SessionTurn {
                id: TurnId::new(id),
                session_id: SessionId::new("ses_1"),
                order_index: 0,
                round: 1,
                title: "Spec".to_owned(),
                requires: String::new(),
                output_spec: TurnOutputSpec {
                    requirement: TurnOutputRequirement::Optional,
                    expected_kind: None,
                    description: String::new(),
                },
                human_gate: false,
                loop_label: None,
                status,
                started_at_utc_ms: Some(10),
                ended_at_utc_ms: Some(11),
                duration_ms: 0,
                tokens: TokenUsage::default(),
                agents: Vec::new(),
                outputs: Vec::new(),
                conversation: Vec::new(),
                activity: Vec::new(),
                step_id: None,
                stopped_by: None,
                spec_checks: None,
                spec_unchecked: None,
                card_progress: None,
                failure: None,
            });
            let last = turns.len() - 1;
            &mut turns[last]
        }

        fn add_card(&mut self, id: &str, column: BoardColumn) {
            let card = SessionCard {
                id: CardId::new(id),
                column,
                ..self.card.clone()
            };
            self.sessions[0].cards.push(card);
        }

        fn ask(&mut self, id: &str, turn: &str, card: Option<&str>, at: i64, text: &str) {
            self.questions.push(UserQuestion {
                id: QuestionId::new(id),
                turn_id: TurnId::new(turn),
                card_id: card.map(CardId::new),
                asked_at_utc_ms: at,
                prompt_text: text.to_owned(),
                ..self.question.clone()
            });
        }

        fn want_picture(&mut self, id: &str, turn: &str, card: Option<&str>, at: i64) {
            self.pictures.push(PictureRequest {
                id: PictureRequestId::new(id),
                turn_id: TurnId::new(turn),
                card_id: card.map(CardId::new),
                asked_at_utc_ms: at,
                ..self.picture.clone()
            });
        }

        /// Every wanted picture handed in.
        fn hand_in(&mut self) {
            let file = AssetHandle {
                hash: Blake3Hash::new("h"),
                kind: AssetKind::Image,
                mime: "image/png".to_owned(),
                size_bytes: 1,
                filename: "hero.png".to_owned(),
                producer_node: NodeId::new("nod_1"),
            };
            for p in &mut self.pictures {
                p.state = PictureRequestState::Fulfilled {
                    file: file.clone(),
                    by: PictureHandedInBy::Upload,
                    original_name: "hero.png".to_owned(),
                    at_utc_ms: 90,
                };
            }
        }

        fn watch_quota(&mut self, windows: Vec<PlanQuotaWindow>) {
            let mut agent = self.agent.clone();
            if let Some(meta) = agent.ui_meta.as_mut() {
                meta.quota_windows = windows;
            }
            self.agents.push(agent);
        }

        fn derive(&self) -> AttentionSnapshot {
            derive_attention_snapshot(&AttentionSources {
                sessions: &self.sessions,
                gates: &self.gates,
                questions: &self.questions,
                breakpoints: &self.breakpoints,
                deliveries: &self.deliveries,
                limit_holds: &self.holds,
                triggers: &self.triggers,
                removed_models: &self.models,
                unread_programs: &self.programs,
                unread_code: &self.code,
                agents: &self.agents,
                feed: &[],
                pictures: &self.pictures,
            })
        }
    }

    fn gate(id: &str, kind: GateKind, turn: Option<&str>, card: Option<&str>) -> OpenGate {
        OpenGate {
            gate_id: GateId::new(id),
            session_id: SessionId::new("ses_1"),
            kind,
            version: NonZeroU32::MIN,
            prompt: String::new(),
            turn_id: turn.map(TurnId::new),
            card_id: card.map(CardId::new),
            node_id: None,
            opened_at_utc_ms: 30,
            closed_note: None,
            run_id: None,
            sends_back: None,
        }
    }

    fn check(attempt: u32, finding: &str) -> SpecCheckAttempt {
        SpecCheckAttempt {
            attempt: NonZeroU32::MIN.saturating_add(attempt - 1),
            checker_node_id: NodeId::new("nod_chk"),
            passed: false,
            findings: vec![OutputFinding {
                severity: FindingSeverity::Error,
                message: finding.to_owned(),
                path: None,
            }],
            checked_at_utc_ms: 20,
        }
    }

    fn breakpoint(id: &str) -> HeldBreakpoint {
        HeldBreakpoint {
            breakpoint_id: BreakpointId::new(id),
            run_id: RunId::new("run_1"),
            held: HeldBreakpointState {
                session_id: SessionId::new("ses_1"),
                target: BreakpointTarget::Node {
                    node_id: NodeId::new("nod_1"),
                },
                node_id: NodeId::new("nod_1"),
                turn_id: None,
                brief: String::new(),
                named_values: BTreeMap::new(),
                resolved_prompt: String::new(),
                expected_output_kind: OutputKind::Text,
                can_manual_replace: true,
                held_at_utc_ms: 40,
            },
        }
    }

    fn conflict(files: &[&str]) -> DeliveryWaitFact {
        DeliveryWaitFact {
            session_id: SessionId::new("ses_1"),
            folder_id: "fld_1".to_owned(),
            outcome: DeliveryOutcome::Conflict {
                files: files.iter().map(|f| (*f).to_owned()).collect(),
            },
            since_utc_ms: 60,
        }
    }

    fn trigger(id: &str, at: i64) -> BlockedTriggerFact {
        BlockedTriggerFact {
            project_id: Some(ProjectId::new("prj_1")),
            project_name: "Shop".to_owned(),
            trigger_id: TriggerId::new(id),
            trigger_name: "Nightly".to_owned(),
            detail: Some("The folder\u{1b}has \t changes\u{202e}\nnobody committed".to_owned()),
            fired_at_utc_ms: at,
        }
    }

    fn window(label: &str, used_percent: u8, reset_note: &str) -> PlanQuotaWindow {
        PlanQuotaWindow {
            label: label.to_owned(),
            used_percent,
            reset_note: reset_note.to_owned(),
        }
    }

    type Edit = fn(&mut World);

    /// Every kind of row: the record that makes it gives exactly that row (a notice is never
    /// counted), and the change that settles it leaves nothing. No sentence says "appetite",
    /// an engine word or an id, and a CLI is named by its name, never by its id.
    #[test]
    fn each_kind_comes_with_its_record_and_goes_when_it_is_settled() -> TestResult {
        use AttentionKind as K;
        let first_turn: Edit = |w| w.s().turns[0].status = TurnStatus::Done;
        let cases: [(Edit, Edit, Row<'_>); 19] = [
            (
                |w| {
                    w.add_turn("trn_1", TurnStatus::Running);
                    let g = gate("gat_1", GateKind::ApproveOutput, Some("trn_1"), None);
                    w.gates.push(g);
                },
                |w| w.gates.clear(),
                (
                    false,
                    "att_gate_gat_1",
                    K::HumanReviewGate,
                    "'Spec' waits for your decision",
                    "Approve",
                    None,
                ),
            ),
            (
                |w| {
                    w.add_turn("trn_1", TurnStatus::WaitingForYou).spec_checks =
                        Some(vec![check(3, "Missing\n tests")]);
                },
                first_turn,
                (
                    false,
                    "att_turn_trn_1",
                    K::FailedTurn,
                    "The check of turn 'Spec' failed 3 times. Revise it or go on anyway",
                    "Decide",
                    Some("Missing tests"),
                ),
            ),
            (
                |w| w.add_turn("trn_1", TurnStatus::WaitingForYou).human_gate = true,
                first_turn,
                (
                    false,
                    "att_turn_trn_1",
                    K::HumanReviewGate,
                    "Turn 'Spec' requires human review",
                    "Review",
                    None,
                ),
            ),
            (
                |w| {
                    w.add_turn("trn_1", TurnStatus::WaitingForYou);
                },
                first_turn,
                (
                    false,
                    "att_turn_trn_1",
                    K::TurnWaitingForYou,
                    "Turn 'Spec' is waiting for your input",
                    "Continue",
                    None,
                ),
            ),
            (
                |w| {
                    w.add_turn("trn_1", TurnStatus::Failed);
                },
                |w| w.s().turns[0].status = TurnStatus::Running,
                (
                    false,
                    "att_turn_failed_trn_1",
                    K::FailedTurn,
                    "Turn 'Spec' failed",
                    "Retry",
                    None,
                ),
            ),
            (
                |w| w.add_card("crd_1", BoardColumn::HumanReview),
                |w| w.s().cards[0].column = BoardColumn::Done,
                (
                    false,
                    "att_card_review_crd_1",
                    K::HumanReviewGate,
                    "Card C-1 'Login' is ready for human review",
                    "Review",
                    None,
                ),
            ),
            (
                |w| w.add_card("crd_1", BoardColumn::Blocked),
                |w| w.s().cards[0].column = BoardColumn::InProgress,
                (
                    false,
                    "att_card_blocked_crd_1",
                    K::BlockedCard,
                    "Card C-1 'Login' is blocked",
                    "Look",
                    None,
                ),
            ),
            (
                |w| {
                    w.add_card("crd_1", BoardColumn::InProgress);
                    w.ask("qst_1", "trn_1", Some("crd_1"), 25, "Which database?");
                },
                |w| w.questions[0].answered_by = Some(QuestionAnsweredBy::Human),
                (
                    false,
                    "att_question_crd_1",
                    K::AgentQuestion,
                    "Card C-1 'Login' waits for your answer",
                    "Answer",
                    Some("Which database?"),
                ),
            ),
            (
                |w| {
                    w.s().status = SessionStatus::Paused;
                    w.s().pause_reason = Some(PauseReason::User);
                },
                |w| w.s().status = SessionStatus::Running,
                (
                    false,
                    "att_paused_ses_1",
                    K::SessionPaused,
                    "'Checkout' is paused",
                    "Resume",
                    None,
                ),
            ),
            (
                |w| w.deliveries.push(conflict(&["a", "b", "c"])),
                |w| {
                    w.deliveries[0].outcome = DeliveryOutcome::Delivered {
                        previous_head: "a".to_owned(),
                        delivered_head: "b".to_owned(),
                    };
                },
                (
                    false,
                    "att_delivery_ses_1_fld_1",
                    K::DeliveryWaiting,
                    "The work of 'Checkout' could not be delivered: 3 files conflict",
                    "Look",
                    None,
                ),
            ),
            (
                |w| {
                    let waiting = (0..2).map(|n| LimitWaitingInvocation {
                        invocation_id: format!("inv_{n}"),
                        agent_id: AgentId::new("agt_1"),
                    });
                    w.holds.push(LimitHoldFact {
                        project_id: Some(ProjectId::new("prj_1")),
                        project_name: "Shop".to_owned(),
                        harness_name: "Fake CLI".to_owned(),
                        hold: LimitHoldSummary {
                            harness_id: HarnessId::new("cli_x"),
                            workspace_root: "/w".to_owned(),
                            why: LimitHoldReason::Quota,
                            reset_at_utc_ms: Some(99),
                            next_try_at_utc_ms: 99,
                            retry_in_ms: 5_000,
                            tries: 1,
                            affected_agents: Vec::new(),
                            moved_agents: Vec::new(),
                            waiting: waiting.collect(),
                        },
                        since_utc_ms: 50,
                    });
                },
                |w| w.holds.clear(),
                (
                    false,
                    "att_quota_prj_1_cli_x",
                    K::QuotaExhausted,
                    "Fake CLI is out of quota in 'Shop'",
                    "Try now",
                    Some("2 runs wait"),
                ),
            ),
            (
                |w| w.triggers.push(trigger("trg_1", 70)),
                |w| w.triggers.clear(),
                (
                    false,
                    "att_trigger_trg_1",
                    K::BlockedTrigger,
                    "Trigger 'Nightly' did not start its session",
                    "Look",
                    Some("The folder has changes nobody committed"),
                ),
            ),
            (
                |w| {
                    w.models.push(RemovedModelFact {
                        warning: RemovedModelWarning {
                            agent_id: "agt_1".to_owned(),
                            agent_name: "Writer".to_owned(),
                            harness_id: HarnessId::new("cli_x"),
                            missing_model: "model-old".to_owned(),
                            suggested_replacements: vec!["model-new".to_owned()],
                        },
                        harness_name: "Fake CLI".to_owned(),
                        project_id: None,
                        project_name: String::new(),
                        since_utc_ms: 80,
                    });
                },
                |w| w.models.clear(),
                (
                    false,
                    "att_model_removed_agt_1",
                    K::ModelRemoved,
                    "Agent 'Writer' uses model 'model-old', which Fake CLI no longer lists. Try 'model-new'.",
                    "Choose another",
                    None,
                ),
            ),
            (
                |w| {
                    w.programs.push(UnreadProgramFact {
                        agent_id: AgentId::new("agt_1"),
                        agent_name: "Writer".to_owned(),
                        project_id: None,
                        project_name: String::new(),
                        changed: true,
                        since_utc_ms: 90,
                    });
                },
                |w| w.programs.clear(),
                (
                    false,
                    "att_program_agt_1",
                    K::UnreadProgram,
                    "The program of agent 'Writer' changed since you approved it",
                    "Read",
                    None,
                ),
            ),
            (
                |w| {
                    w.code.push(UnreadCodeFact {
                        flow_id: FlowId::new("flw_1"),
                        flow_name: "Build".to_owned(),
                        unread: NonZeroU32::MIN.saturating_add(1),
                        since_utc_ms: 95,
                    });
                },
                |w| w.code.clear(),
                (
                    false,
                    "att_code_flw_1",
                    K::UnreadCodeNode,
                    "Flow 'Build' has 2 scripts nobody has read",
                    "Read",
                    None,
                ),
            ),
            (
                |w| w.breakpoints.push(breakpoint("bkp_1")),
                |w| w.breakpoints.clear(),
                (
                    false,
                    "att_bkp_bkp_1",
                    K::BreakpointReached,
                    "'Writer' waits at a breakpoint before it runs",
                    "Look",
                    None,
                ),
            ),
            (
                |w| {
                    w.s().resolved_appetite = Some(AppetiteChoice::Medium);
                    w.s().appetite_warned_at_utc_ms = Some(100);
                },
                |w| w.s().status = SessionStatus::Completed,
                (
                    true,
                    "att_appetite_ses_1",
                    K::AppetiteExceeded,
                    "The work has taken more than its Medium size of 4 h; it goes on.",
                    "Look",
                    None,
                ),
            ),
            (
                |w| w.watch_quota(vec![window("Weekly", 96, "resets Monday")]),
                |w| {
                    let meta = w.agents[0].ui_meta.iter_mut();
                    meta.for_each(|m| m.quota_windows[0].used_percent = 90);
                },
                (
                    true,
                    "att_quota_warning_agt_1_Weekly",
                    K::QuotaWarning,
                    "'Writer' has used 96% of 'Weekly' (resets Monday)",
                    "Look",
                    None,
                ),
            ),
            (
                |w| w.want_picture("pic_1", "trn_1", None, 70),
                World::hand_in,
                (
                    false,
                    "att_pic_pic_1",
                    K::PictureWanted,
                    "Make this picture: Hero banner",
                    "Hand in",
                    Some("Writer"),
                ),
            ),
        ];
        let never = [
            "appetite",
            "gate",
            "invocation",
            "attention",
            "notice",
            "hold",
            "ses_",
            "trn_",
            "crd_",
            "agt_",
            "cli_x",
        ];
        for (make, settle, want) in cases {
            let mut w = World::new()?;
            make(&mut w);
            let snap = w.derive();
            assert_eq!(rows(&snap), [want], "{}", want.1);
            assert_eq!(snap.items.len(), usize::from(!want.0), "{}", want.1);
            let lower = want.3.to_lowercase();
            assert!(never.iter().all(|word| !lower.contains(word)), "{}", want.3);
            settle(&mut w);
            assert_eq!(
                w.derive(),
                AttentionSnapshot::default(),
                "{} settled",
                want.1
            );
        }
        Ok(())
    }

    /// A gate's button follows its kind and its own sentence is one line; a gate or a pending
    /// question stands for its turn and its card, which give no second row, while a failed
    /// check still shows, and a "go on anyway" after it settles the check.
    #[test]
    fn gates_and_questions_stand_for_their_turn_and_card() -> TestResult {
        let mut w = World::new()?;
        let buttons = [
            (GateKind::SelectItems, "Select cards"),
            (GateKind::ApproveCard, "Review"),
            (GateKind::ApproveOutput, "Approve"),
            (GateKind::ApproveFix, "Approve"),
            (GateKind::NodeHumanReview, "Approve"),
            (GateKind::ConfirmDelivery, "Deliver"),
            (GateKind::LimitDecision, "Decide"),
            (GateKind::PreTurnWaitForMe, "Continue"),
        ];
        for (n, (kind, _)) in buttons.iter().enumerate() {
            let mut g = gate(&format!("gat_{n}"), *kind, None, None);
            g.prompt = "Pick the\n   cards ".to_owned();
            w.gates.push(g);
        }
        w.add_turn("trn_1", TurnStatus::WaitingForYou);
        w.add_card("crd_1", BoardColumn::HumanReview);
        let on_card = gate(
            "gat_card",
            GateKind::ApproveCard,
            Some("trn_1"),
            Some("crd_1"),
        );
        w.gates.push(on_card);
        w.add_turn("trn_2", TurnStatus::WaitingForYou);
        w.ask("qst_1", "trn_2", None, 25, "Which port?");
        w.add_card("crd_2", BoardColumn::Blocked);
        w.ask("qst_2", "trn_1", Some("crd_2"), 26, "Which key?");
        let failed = w.add_turn("trn_3", TurnStatus::WaitingForYou);
        failed.spec_checks = Some(vec![check(1, "No tests")]);
        w.gates.push(gate(
            "gat_chk",
            GateKind::LimitDecision,
            Some("trn_3"),
            None,
        ));
        let went_on = w.add_turn("trn_4", TurnStatus::WaitingForYou);
        went_on.spec_checks = Some(vec![check(2, "No tests")]);
        went_on.activity.push(TurnActivityItem {
            id: "act_1".to_owned(),
            text: WENT_ON_UNCHECKED.to_owned(),
            timestamp_utc_ms: 21,
            level: None,
        });

        let snap = w.derive();
        let by_id: BTreeMap<&str, &AttentionItem> =
            snap.items.iter().map(|i| (i.id.as_str(), i)).collect();
        for (n, (_, button)) in buttons.iter().enumerate() {
            let item = by_id
                .get(format!("att_gate_gat_{n}").as_str())
                .ok_or("gate")?;
            let got = (item.action_label.as_str(), item.sentence.as_str());
            assert_eq!(got, (*button, "Pick the cards"));
            assert_eq!(item.gate.as_ref(), w.gates.get(n));
        }
        let card = by_id.get("att_gate_gat_card").ok_or("gate on a card")?;
        assert_eq!(
            (card.sentence.as_str(), card.card_code.as_deref()),
            ("Card C-1 'Login' is ready for review", Some("C-1"))
        );
        let rest: Vec<(&str, AttentionKind, &str)> = (snap.items.iter())
            .filter(|i| !i.id.starts_with("att_gate_"))
            .map(|i| (i.id.as_str(), i.kind, i.sentence.as_str()))
            .collect();
        assert_eq!(
            rest,
            [
                (
                    "att_question_crd_2",
                    AttentionKind::AgentQuestion,
                    "Card C-1 'Login' waits for your answer"
                ),
                (
                    "att_question_trn_2",
                    AttentionKind::AgentQuestion,
                    "Turn 'Spec' waits for your answer"
                ),
                (
                    "att_turn_trn_3",
                    AttentionKind::FailedTurn,
                    "The check of turn 'Spec' failed once. Revise it or go on anyway"
                ),
                (
                    "att_turn_trn_4",
                    AttentionKind::TurnWaitingForYou,
                    "Turn 'Spec' is waiting for your input"
                ),
            ]
        );
        Ok(())
    }

    /// Questions wait as one row per card, else per turn (a card that is gone counts as its
    /// turn), waiting since the earliest, whose text is the reason as one bounded line.
    #[test]
    fn questions_wait_as_one_row_per_card_else_per_turn() -> TestResult {
        let mut w = World::new()?;
        w.add_turn("trn_1", TurnStatus::Running);
        w.add_card("crd_1", BoardColumn::InProgress);
        let long = format!("Which\n  port   {}", "x".repeat(300));
        w.ask("qst_1", "trn_1", Some("crd_1"), 30, "Which database?");
        w.ask("qst_2", "trn_1", Some("crd_1"), 20, &long);
        w.ask("qst_3", "trn_1", None, 40, "Ship today?");
        w.ask("qst_4", "trn_1", Some("crd_gone"), 50, "Gone card?");
        w.ask("qst_5", "trn_1", Some("crd_1"), 5, "Answered");
        w.questions[4].answered_by = Some(QuestionAnsweredBy::DefaultFallback);
        let snap = w.derive();
        let got: Vec<(&str, &str, i64)> = (snap.items.iter())
            .map(|i| (i.id.as_str(), i.sentence.as_str(), i.waiting_since_utc_ms))
            .collect();
        assert_eq!(
            got,
            [
                ("att_question_trn_1", "Turn 'Spec' waits for 2 answers", 40),
                (
                    "att_question_crd_1",
                    "Card C-1 'Login' waits for 2 answers",
                    20
                ),
            ]
        );
        assert_eq!(snap.items[0].reason.as_deref(), Some("Ship today?"));
        let why = snap.items[1].reason.as_deref().unwrap_or_default();
        assert!(
            why.starts_with("Which port xxx") && why.ends_with('…'),
            "{why}"
        );
        assert_eq!(why.chars().count(), REASON_CHARS);
        assert_eq!(snap.items[1].card_code.as_deref(), Some("C-1"));
        Ok(())
    }

    /// A review step the session's cards hold (#19: "On hold: cards that cannot go on") has no
    /// gate open: it gives no "requires human review" row. A blocked card lists only itself,
    /// saying why, and a card still at work lists nothing.
    #[test]
    fn a_review_step_its_cards_hold_gives_no_row_of_its_own() -> TestResult {
        let mut w = World::new()?;
        w.add_turn("trn_1", TurnStatus::WaitingForYou).human_gate = true;
        w.add_card("crd_1", BoardColumn::Done);
        w.add_card("crd_2", BoardColumn::Blocked);
        let why: FailureInfo = serde_json::from_value(json!({"kind": "cli_exit",
            "summary": "The build failed.", "retryable": true, "at_utc_ms": 30}))?;
        let failures = BTreeMap::from([(CardId::new("crd_2"), why)]);
        w.s().card_failures = Some(Box::new(failures));
        let rows = |w: &World| -> Vec<(String, Option<String>)> {
            (w.derive().items.into_iter())
                .map(|i| (i.id, i.reason))
                .collect()
        };
        let blocked = (
            "att_card_blocked_crd_2".to_owned(),
            Some("The build failed.".to_owned()),
        );
        assert_eq!(rows(&w), [blocked]);
        w.s().cards[1].column = BoardColumn::InProgress;
        assert!(rows(&w).is_empty(), "{:?}", rows(&w));
        Ok(())
    }

    /// m5: a Blocked card's row gives its latest failed attempt as the reason only when its
    /// failed work moved it there; blocked for a lost prerequisite (its cut run saved as a failed
    /// attempt) or after an older failure, the row keeps its own sentence and no reason.
    #[test]
    fn a_blocked_card_says_its_failure_only_when_its_failed_work_blocked_it() -> TestResult {
        let moved = |card: &str, to: BoardColumn, reason: CardMoveReason| SessionEvent::CardMoved {
            card_id: CardId::new(card),
            from: BoardColumn::InProgress,
            to,
            by: Actor::System,
            previous_branch_head: None,
            reason: Some(reason),
            comment: None,
        };
        let why: FailureInfo = serde_json::from_value(json!({"kind": "cli_exit",
            "summary": "The build failed.", "retryable": true, "at_utc_ms": 30}))?;
        let cut: FailureInfo = serde_json::from_value(json!({"kind": "internal",
            "summary": "Stopped: a prerequisite of the card can no longer be finished",
            "retryable": false, "at_utc_ms": 40}))?;
        let failures = BTreeMap::from([
            (CardId::new("crd_1"), why.clone()),
            (CardId::new("crd_2"), cut),
            (CardId::new("crd_3"), why.clone()),
            (CardId::new("crd_4"), why.clone()),
        ]);
        let moves = [
            moved("crd_1", BoardColumn::InProgress, CardMoveReason::Started),
            moved("crd_1", BoardColumn::Blocked, CardMoveReason::Failed),
            moved(
                "crd_2",
                BoardColumn::Blocked,
                CardMoveReason::PrerequisiteBlocked,
            ),
            // Failed once, put back on the Backlog, then blocked by its prerequisite.
            moved("crd_3", BoardColumn::Blocked, CardMoveReason::Failed),
            moved("crd_3", BoardColumn::Backlog, CardMoveReason::Returned),
            moved(
                "crd_3",
                BoardColumn::Blocked,
                CardMoveReason::PrerequisiteBlocked,
            ),
            // crd_4 has no move logged: nothing says its failure blocked it.
        ];
        let kept = blocked_by_failure(failures, &moves).ok_or("crd_1 is kept")?;
        assert_eq!(kept, BTreeMap::from([(CardId::new("crd_1"), why)]));
        assert_eq!(blocked_by_failure(BTreeMap::new(), &moves), None);

        let mut w = World::new()?;
        w.add_card("crd_1", BoardColumn::Blocked);
        w.add_card("crd_2", BoardColumn::Blocked);
        w.s().card_failures = Some(Box::new(kept));
        let rows: Vec<(String, Option<String>)> = (w.derive().items.into_iter())
            .map(|i| (i.id, i.reason))
            .collect();
        let want = [
            ("att_card_blocked_crd_1", Some("The build failed.")),
            ("att_card_blocked_crd_2", None),
        ];
        let want: Vec<(String, Option<String>)> = (want.into_iter())
            .map(|(id, why)| (id.to_owned(), why.map(str::to_owned)))
            .collect();
        assert_eq!(rows, want);
        Ok(())
    }

    /// A paused session says why it waits; one still pausing, or paused before it ever
    /// started, gives no row.
    #[test]
    fn a_paused_session_says_why() -> TestResult {
        let paused = SessionStatus::Paused;
        let failure = PauseReason::Failure {
            message: "Disk\nfull".to_owned(),
        };
        let cases = [
            (
                paused,
                None,
                Some(9),
                Some(("'Checkout' is paused", None, 9)),
            ),
            (
                paused,
                Some(PauseReason::User),
                None,
                Some(("'Checkout' is paused", None, 1)),
            ),
            (
                paused,
                Some(PauseReason::Restart),
                Some(9),
                Some(("'Checkout' was paused when Prometheon restarted", None, 9)),
            ),
            (
                paused,
                Some(PauseReason::EmergencyStop),
                Some(9),
                Some(("'Checkout' was paused when everything was stopped", None, 9)),
            ),
            (
                paused,
                Some(PauseReason::Quota {
                    status: QuotaStatus::Healthy,
                }),
                Some(9),
                Some(("'Checkout' is paused: a CLI ran out of quota", None, 9)),
            ),
            (
                paused,
                Some(PauseReason::Limit {
                    kind: LimitKind::Rounds,
                }),
                Some(9),
                Some(("'Checkout' is paused at a limit", None, 9)),
            ),
            (
                paused,
                Some(failure),
                Some(9),
                Some(("'Checkout' is paused after a failure", Some("Disk full"), 9)),
            ),
            (
                paused,
                Some(PauseReason::DisclaimerRequired),
                Some(9),
                Some((
                    "'Checkout' is paused until you accept the disclaimer",
                    None,
                    9,
                )),
            ),
            (paused, None, None, None),
            (
                SessionStatus::Pausing,
                Some(PauseReason::User),
                Some(9),
                None,
            ),
        ];
        for (status, why, at, want) in cases {
            let mut w = World::new()?;
            let s = w.s();
            s.status = status;
            s.paused_at_utc_ms = at;
            s.pause_reason = why;
            let snap = w.derive();
            let got: Vec<_> = (snap.items.iter())
                .map(|i| {
                    (
                        i.sentence.as_str(),
                        i.reason.as_deref(),
                        i.waiting_since_utc_ms,
                    )
                })
                .collect();
            assert_eq!(
                got,
                want.into_iter().collect::<Vec<_>>(),
                "{status:?} {at:?}"
            );
        }
        Ok(())
    }

    /// A session that ended gives only its delivery rows; a failed one keeps its failed turn
    /// and what else waits there, but neither its breakpoint nor its size notice.
    #[test]
    fn an_ended_session_gives_only_its_delivery_rows() -> TestResult {
        let ended = [
            SessionStatus::Completed,
            SessionStatus::Stopped,
            SessionStatus::StoppedAtLimit,
            SessionStatus::Cancelled,
            SessionStatus::Failed,
        ];
        for status in ended {
            let mut w = World::new()?;
            w.s().status = status;
            w.s().appetite_warned_at_utc_ms = Some(100);
            w.add_turn("trn_1", TurnStatus::WaitingForYou);
            w.add_turn("trn_2", TurnStatus::Failed);
            w.add_card("crd_1", BoardColumn::Blocked);
            w.gates
                .push(gate("gat_1", GateKind::SelectItems, None, None));
            w.ask("qst_1", "trn_1", None, 25, "Port?");
            w.breakpoints.push(breakpoint("bkp_1"));
            w.deliveries.push(conflict(&[]));
            let snap = w.derive();
            let want: &[&str] = if status == SessionStatus::Failed {
                &[
                    "att_delivery_ses_1_fld_1",
                    "att_gate_gat_1",
                    "att_question_trn_1",
                    "att_turn_failed_trn_2",
                    "att_card_blocked_crd_1",
                ]
            } else {
                &["att_delivery_ses_1_fld_1"]
            };
            assert_eq!(ids(&snap.items), want, "{status:?}");
            let sentence = "The work of 'Checkout' could not be delivered because of a conflict";
            assert_eq!(snap.items[0].sentence, sentence);
            assert!(snap.notices.is_empty(), "{status:?}");
        }
        Ok(())
    }

    /// Only the newest fact of a folder counts: a delivery that went through after a conflict
    /// settles it, in any order; two folders of one session stay two rows, and a fact of no
    /// known folder is not merged with another.
    #[test]
    fn a_conflict_then_a_delivery_that_clears_it_gives_no_row() -> TestResult {
        let mut w = World::new()?;
        let went_through = DeliveryWaitFact {
            outcome: DeliveryOutcome::Delivered {
                previous_head: "a".to_owned(),
                delivered_head: "b".to_owned(),
            },
            since_utc_ms: 70,
            ..conflict(&[])
        };
        w.deliveries = vec![went_through.clone(), conflict(&["a"])];
        assert_eq!(w.derive(), AttentionSnapshot::default());
        let unknown = |d: DeliveryWaitFact| DeliveryWaitFact {
            folder_id: String::new(),
            ..d
        };
        w.deliveries
            .extend([unknown(went_through), unknown(conflict(&[]))]);
        w.deliveries.push(DeliveryWaitFact {
            folder_id: "fld_2".to_owned(),
            ..conflict(&[])
        });
        let snap = w.derive();
        let want = ["att_delivery_ses_1_", "att_delivery_ses_1_fld_2"];
        assert_eq!(ids(&snap.items), want);
        Ok(())
    }

    /// A node the flow as launched has no agent for is named by its turn, else by its session,
    /// never by its id.
    #[test]
    fn a_breakpoint_without_its_agent_is_named_by_its_turn() -> TestResult {
        let mut w = World::new()?;
        w.add_turn("trn_1", TurnStatus::Running);
        let mut held = breakpoint("bkp_1");
        held.held.node_id = NodeId::new("nod_gone");
        held.held.turn_id = Some(TurnId::new("trn_1"));
        w.breakpoints.push(held.clone());
        (held.breakpoint_id, held.held.turn_id) = (BreakpointId::new("bkp_2"), None);
        w.breakpoints.push(held);
        let snap = w.derive();
        let got: Vec<&str> = snap.items.iter().map(|i| i.sentence.as_str()).collect();
        let want = [
            "'Spec' waits at a breakpoint before it runs",
            "'Checkout' waits at a breakpoint before it runs",
        ];
        assert_eq!(got, want);
        Ok(())
    }

    /// A wanted picture is one row per request, named by its agent and carrying its session,
    /// turn, card and agent; the turn and the card it stands for give no row of their own, a
    /// picture of an ended session gives none, and the rows keep the one order.
    #[test]
    fn a_wanted_picture_stands_for_its_turn_and_card() -> TestResult {
        let mut w = World::new()?;
        w.add_turn("trn_1", TurnStatus::WaitingForYou);
        w.add_turn("trn_2", TurnStatus::WaitingForYou);
        w.add_card("crd_1", BoardColumn::Blocked);
        w.add_card("crd_2", BoardColumn::HumanReview);
        w.want_picture("pic_b", "trn_1", None, 50);
        w.want_picture("pic_a", "trn_1", Some("crd_1"), 50);
        w.want_picture("pic_c", "trn_9", Some("crd_2"), 60);
        w.agents.push(w.agent.clone());
        w.pictures[2].agent_id = AgentId::new("agt_1");
        let mut ended = w.picture.clone();
        (ended.id, ended.session_id) = (PictureRequestId::new("pic_x"), SessionId::new("ses_2"));
        w.pictures.push(ended);
        let mut halted = w.sessions[0].clone();
        (halted.id, halted.status) = (SessionId::new("ses_2"), SessionStatus::Stopped);
        w.sessions.push(halted);

        let snap = w.derive();
        let got: Vec<_> = (snap.items.iter())
            .map(|i| (i.id.as_str(), i.card_code.as_deref(), i.reason.as_deref()))
            .collect();
        let want = [
            ("att_pic_pic_c", Some("C-1"), Some("Writer")),
            ("att_pic_pic_a", Some("C-1"), Some("Writer")),
            ("att_pic_pic_b", None, Some("Writer")),
            ("att_turn_trn_2", None, None),
        ];
        assert_eq!(got, want);
        let a = &snap.items[1];
        let about = (&a.session_id, &a.turn_id, &a.card_id, &a.agent_id);
        let ids = (Some(TurnId::new("trn_1")), Some(CardId::new("crd_1")));
        let want = (
            &SessionId::new("ses_1"),
            &ids.0,
            &ids.1,
            &Some(AgentId::new("agt_9")),
        );
        assert_eq!(about, want);
        assert_eq!(
            (a.project_name.as_str(), a.waiting_since_utc_ms),
            ("Shop", 50)
        );
        Ok(())
    }

    /// Rows go newest first, then by id; an id is listed once; a row whose session was not
    /// read is dropped; and the same records in another order give the same snapshot.
    #[test]
    fn rows_go_newest_first_then_by_id_whatever_the_order_of_the_records() -> TestResult {
        let mut w = World::new()?;
        let mut billing = w.sessions[0].clone();
        (billing.id, billing.title) = (SessionId::new("ses_2"), "Billing".to_owned());
        w.add_turn("trn_1", TurnStatus::Failed);
        w.sessions.push(billing);
        w.sessions[1].turns = w.sessions[0].turns.clone();
        w.sessions[1].turns[0].id = TurnId::new("trn_9");
        for (id, at) in [("trg_b", 5), ("trg_a", 5), ("trg_c", 7), ("trg_a", 5)] {
            w.triggers.push(trigger(id, at));
        }
        w.deliveries.push(DeliveryWaitFact {
            session_id: SessionId::new("ses_2"),
            outcome: DeliveryOutcome::Refused {
                reason: "Uncommitted work in the way".to_owned(),
                files: None,
            },
            ..conflict(&["a"])
        });
        let mut lost = conflict(&["a"]);
        lost.session_id = SessionId::new("ses_unread");
        w.deliveries.push(lost);
        w.watch_quota(vec![
            window("b", 99, ""),
            window("a", 95, ""),
            window("c", 94, ""),
        ]);

        let snap = w.derive();
        assert_eq!(
            ids(&snap.items),
            [
                "att_delivery_ses_2_fld_1",
                "att_turn_failed_trn_1",
                "att_turn_failed_trn_9",
                "att_trigger_trg_c",
                "att_trigger_trg_a",
                "att_trigger_trg_b",
            ]
        );
        let refused = (
            snap.items[0].sentence.as_str(),
            snap.items[0].reason.as_deref(),
        );
        let why = Some("Uncommitted work in the way");
        assert_eq!(refused, ("The work of 'Billing' was not delivered", why));
        let notices = ids(&snap.notices);
        assert_eq!(
            notices,
            ["att_quota_warning_agt_1_a", "att_quota_warning_agt_1_b"]
        );
        assert_eq!(snap.notices[1].sentence, "'Writer' has used 99% of 'b'");

        let mut turned = w.clone();
        turned.sessions.reverse();
        turned.triggers.reverse();
        turned.deliveries.reverse();
        for agent in &mut turned.agents {
            agent
                .ui_meta
                .iter_mut()
                .for_each(|m| m.quota_windows.reverse());
        }
        assert_eq!(turned.derive(), snap);
        Ok(())
    }

    /// Notices are never counted, and every list and every text taken from a record is
    /// bounded: the newest rows are kept, and a name is one line cut on a character boundary.
    #[test]
    fn notices_are_not_counted_and_every_list_and_text_is_bounded() -> TestResult {
        let mut w = World::new()?;
        let many = ATTENTION_ITEMS_MAX + 20;
        w.triggers = (0..many)
            .map(|n| trigger(&format!("trg_{n:04}"), i64::try_from(n).unwrap_or(0)))
            .collect();
        if let Some(newest) = w.triggers.last_mut() {
            newest.trigger_name = format!("{}\nnext", "é".repeat(300));
        }
        let windows = (0..ATTENTION_NOTICES_MAX + 5).map(|n| window(&format!("w{n:03}"), 99, ""));
        w.watch_quota(windows.collect());
        let snap = w.derive();
        assert_eq!(snap.items.len(), ATTENTION_ITEMS_MAX);
        assert_eq!(snap.items[0].id, format!("att_trigger_trg_{:04}", many - 1));
        let name = format!("{}…", "é".repeat(NAME_CHARS - 1));
        let sentence = format!("Trigger '{name}' did not start its session");
        assert_eq!(snap.items[0].sentence, sentence);
        assert_eq!(snap.notices.len(), ATTENTION_NOTICES_MAX);
        assert!(
            snap.items
                .iter()
                .all(|i| i.kind == AttentionKind::BlockedTrigger)
        );
        assert_eq!(snap.notices[0].id, "att_quota_warning_agt_1_w000");
        Ok(())
    }

    /// A session inside `top`, below the sessions `above` (the top first).
    fn inside(top: &Session, id: &str, title: &str, above: &[&str]) -> Session {
        let depth = NonZeroU32::new(u32::try_from(above.len()).unwrap_or(0));
        let link = flow_contracts::ChildSessionLink {
            parent_session_id: SessionId::new(above.last().copied().unwrap_or_default()),
            top_session_id: top.id.clone(),
            parent_node_id: NodeId::new("nod_sub"),
            parent_run_key: format!("key-{id}"),
            attempt: NonZeroU32::MIN,
            depth: depth.unwrap_or(NonZeroU32::MIN),
            session_path: above.iter().copied().map(SessionId::new).collect(),
            start_commits: BTreeMap::new(),
            read_only_status: None,
            card_code: None,
            paused_with_parent: None,
            given_values: None,
        };
        Session {
            id: SessionId::new(id),
            title: title.to_owned(),
            child_of: Some(link),
            ..top.clone()
        }
    }

    /// Each item and notice of a session inside names its top session and the titles above
    /// it, the top first; one above that the sources lack reads "…"; a top session's row names
    /// no tree. A session inside ending is no news; its other events are.
    #[test]
    fn a_session_inside_names_its_path_and_its_end_is_no_news() -> TestResult {
        let mut w = World::new()?;
        let top = w.sessions[0].clone();
        let mut grand = inside(&top, "ses_3", "Grand", &["ses_1", "ses_2"]);
        (grand.status, grand.paused_at_utc_ms) = (SessionStatus::Paused, Some(5));
        grand.appetite_warned_at_utc_ms = Some(7);
        w.sessions
            .extend([inside(&top, "ses_2", "Kid\nwork", &["ses_1"]), grand]);
        let kid_gate = OpenGate {
            session_id: SessionId::new("ses_2"),
            ..gate("gat_k", GateKind::ApproveOutput, None, None)
        };
        w.gates = vec![kid_gate, gate("gat_t", GateKind::ApproveOutput, None, None)];
        let tree =
            |snap: &AttentionSnapshot| -> Vec<(String, Option<SessionId>, Option<Vec<String>>)> {
                (snap.items.iter().chain(&snap.notices))
                    .map(|i| {
                        (
                            i.id.clone(),
                            i.top_session_id.clone(),
                            i.session_path_titles.clone(),
                        )
                    })
                    .collect()
            };
        let (at_top, path) = (Some(SessionId::new("ses_1")), |t: &[&str]| {
            Some(t.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>())
        });
        let grand_path = path(&["Checkout", "Kid work"]);
        assert_eq!(
            tree(&w.derive()),
            [
                (
                    "att_gate_gat_k".to_owned(),
                    at_top.clone(),
                    path(&["Checkout"])
                ),
                ("att_gate_gat_t".to_owned(), None, None),
                (
                    "att_paused_ses_3".to_owned(),
                    at_top.clone(),
                    grand_path.clone()
                ),
                ("att_appetite_ses_3".to_owned(), at_top.clone(), grand_path),
            ]
        );
        w.sessions.remove(0);
        let lost = path(&["…", "Kid work"]);
        assert_eq!(
            tree(&w.derive()),
            [
                ("att_gate_gat_k".to_owned(), at_top.clone(), path(&["…"])),
                ("att_paused_ses_3".to_owned(), at_top.clone(), lost.clone()),
                ("att_appetite_ses_3".to_owned(), at_top.clone(), lost),
            ]
        );

        let mut kid_end = stored(2, 20, "ses_2", finished(SessionStatus::Completed));
        let decided = resolved("gat_k", GateDecision::Approve, Actor::System);
        let mut kid_decided = stored(3, 30, "ses_2", decided);
        (
            kid_end.event.top_session_id,
            kid_decided.event.top_session_id,
        ) = (at_top.clone(), at_top);
        let top_end = stored(1, 10, "ses_1", finished(SessionStatus::Completed));
        let feed = derive_activity_feed(&[top_end, kid_end, kid_decided]);
        let got: Vec<_> = feed.iter().map(|r| (r.id.as_str(), r.kind)).collect();
        assert_eq!(
            got,
            [
                ("act_ses_2_3", ActivityKind::DecidedForYou),
                ("act_ses_1_1", ActivityKind::SessionEnded)
            ]
        );
        Ok(())
    }
}
