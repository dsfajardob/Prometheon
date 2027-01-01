//! Pure delivery rules of one linked folder (HC7, zero I/O): when the session branch's work
//! goes into the user's target branch ([`decide_delivery`]), what the delivery status bar says
//! ([`delivery_status`]), what follows bringing the target in after a conflict
//! ([`bring_target_in`]) and which app branches a tidy-up may delete ([`plan_tidy`]). The
//! daemon does the Git work and feeds the facts back.
//!
//! Flows with an Integration step wait on [`round_integration_clean`] before round-end delivery;
//! flows without one keep delivering cleanly at round end. Nothing here is derived from agent or
//! step names.

use std::{collections::BTreeSet, num::NonZeroU32};

use flow_contracts::{
    APP_BRANCH_PREFIX, BoardColumn, CardId, CardKind, DeliveryOutcome, DeliveryPolicy,
    DeliveryRecord, GateKind, MergeOutcome, Session, SessionEvent, SessionId, SessionStatus,
    TurnId, card_branch_name, session_branch_name, session_runtime::GateDecision,
};

use super::{
    gates::declared_gates,
    integration::IntegrationEnd,
    state::{ApplyError, EngineCard, EngineEvent, Reopened, SessionState, apply},
};

/// What the delivery rules know of one `Done` card of the folder. Cards taken back are left
/// out by the caller: their work is no longer on the session branch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeliveryCard {
    pub id: CardId,
    /// A delivery brought the card's work into the target branch.
    pub delivered: bool,
    /// The card fixes a regression the round's Integration found: it is never delivered on
    /// its own, only once a clean Integration pass covered it.
    pub regression: bool,
    /// A clean Integration pass covered the card's work.
    pub verified: bool,
}

/// The facts of one folder the delivery rules read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeliveryView {
    /// The session's timing now; the user may switch it mid-session.
    pub policy: DeliveryPolicy,
    pub cards: Vec<DeliveryCard>,
    /// How the folder's latest delivery ended, if there was one.
    pub last_outcome: Option<DeliveryOutcome>,
    /// The flow has an Integration step whose pass verifies delivered work.
    pub has_integration: bool,
    /// The session is `Completed`.
    pub completed: bool,
    /// Change sets of steps without a card in this folder that no delivery brought yet.
    pub undelivered_changes: u32,
    /// A step with a change in this folder and round waits for the user's review: nothing is
    /// delivered until it is decided.
    pub review_waits: Option<TurnId>,
}

/// What just happened that may call for a delivery.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeliveryTrigger {
    /// A card's work was merged into the session branch.
    CardMerged {
        regression: bool,
    },
    /// The round's Integration finished; `clean` when it passed and found no regression.
    RoundIntegrated {
        clean: bool,
    },
    SessionCompleted,
    /// The user switched the timing; work already waiting is judged by the new one.
    TimingChanged,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeliveryDecision {
    /// Deliver the session branch into the folder's target branch now.
    Deliver,
    Wait,
}

/// Why work that is `Done` has not reached the target branch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeliveryWait {
    /// The latest delivery conflicted on these files: bring the target in to fix them.
    Conflict { files: Vec<String> },
    /// The latest delivery changed nothing, for this reason.
    Refused { reason: String, files: Vec<String> },
    /// Due now: the timing calls for it and nothing blocks it.
    Due,
    /// Waits for a clean Integration pass of the round.
    RoundIntegration,
    /// Waits for the session's last turn.
    FinalTurn,
    /// Waits for the user to deliver (`Manual`).
    You,
    /// Waits while this step, which changed the folder this round, waits for the user's review.
    Review { turn_id: TurnId },
}

/// What the delivery status bar shows for one folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeliveryStatus {
    pub delivered: Vec<CardId>,
    pub undelivered: Vec<CardId>,
    /// How many change sets of steps without a card wait for a delivery.
    pub undelivered_changes: u32,
    /// Why the undelivered work waits; `None` when everything is delivered.
    pub waiting: Option<DeliveryWait>,
    /// Some delivered work has not been through a clean Integration pass yet.
    pub unverified_by_integration: bool,
}

/// Whether the current round's integration cleared delivery: always `true` for a flow without
/// an integration step (keeping today's rule), and for a flow with one, `true` only when this
/// round's integration ended `Clean` or its fixes card was approved and moved `Done` (never
/// when the round was passed over or left a Regression card).
#[must_use]
pub fn round_integration_clean(state: &SessionState) -> bool {
    let Some(turn_id) = state.integration_turn.as_ref() else {
        return true;
    };
    if !state.succeeded(turn_id, None) {
        return false;
    }
    let card = state.round_integration_card();
    if card.is_some_and(|c| c.kind == CardKind::Regression) {
        return false;
    }
    match state.integration_end_for(turn_id) {
        Some(IntegrationEnd::Clean) => card.is_none_or(|c| c.column == BoardColumn::Done),
        None => card.is_some_and(|c| c.column == BoardColumn::Done),
        Some(IntegrationEnd::FixesToReview) => match card {
            Some(c) => {
                c.column == BoardColumn::Done
                    && state.card_gate(turn_id, &c.id).map(|g| &g.decision)
                        == Some(&Some(GateDecision::Approve))
            }
            None => false,
        },
        Some(IntegrationEnd::NotFixed { .. }) => false,
    }
}

/// The round-end delivery trigger derived from `state`: `RoundIntegrated { clean }` where
/// `clean` comes from [`round_integration_clean`].
#[must_use]
pub fn round_integrated_trigger(state: &SessionState) -> DeliveryTrigger {
    DeliveryTrigger::RoundIntegrated {
        clean: round_integration_clean(state),
    }
}

/// Whether `trigger` calls for a delivery under the view's timing. A regression card's merge,
/// the `Manual` timing and a step waiting for review never do. An undelivered change set is
/// undelivered work as a card is: it goes at a clean end of round or when the session completes.
#[must_use]
pub fn decide_delivery(view: &DeliveryView, trigger: DeliveryTrigger) -> DeliveryDecision {
    let undelivered = view.cards.iter().any(|c| !c.delivered) || view.undelivered_changes > 0;
    let deliver = match (view.policy, trigger) {
        (DeliveryPolicy::AfterEachCard, DeliveryTrigger::CardMerged { regression }) => {
            !regression && !regression_waits(view)
        }
        (
            DeliveryPolicy::AfterEachCard | DeliveryPolicy::AfterEachRoundIntegration,
            DeliveryTrigger::RoundIntegrated { clean },
        ) => clean && undelivered,
        (DeliveryPolicy::AfterFinalTurn, DeliveryTrigger::SessionCompleted) => undelivered,
        (
            DeliveryPolicy::AfterEachCard
            | DeliveryPolicy::AfterEachRoundIntegration
            | DeliveryPolicy::AfterFinalTurn,
            DeliveryTrigger::TimingChanged,
        ) => delivery_status(view).waiting == Some(DeliveryWait::Due),
        (DeliveryPolicy::Manual, _)
        | (
            DeliveryPolicy::AfterEachCard | DeliveryPolicy::AfterEachRoundIntegration,
            DeliveryTrigger::SessionCompleted,
        )
        | (
            DeliveryPolicy::AfterEachRoundIntegration | DeliveryPolicy::AfterFinalTurn,
            DeliveryTrigger::CardMerged { .. },
        )
        | (DeliveryPolicy::AfterFinalTurn, DeliveryTrigger::RoundIntegrated { .. }) => false,
    };
    if deliver && view.review_waits.is_none() {
        DeliveryDecision::Deliver
    } else {
        DeliveryDecision::Wait
    }
}

/// Whether Integration has nothing left to check on the card: a clean pass covered it, or the
/// flow has no Integration step.
fn verified(view: &DeliveryView, card: &DeliveryCard) -> bool {
    card.verified || !view.has_integration
}

/// A delivery takes the whole session branch, so an undelivered regression fix that no clean
/// Integration pass covered holds every delivery back.
fn regression_waits(view: &DeliveryView) -> bool {
    (view.cards.iter()).any(|c| !c.delivered && c.regression && !verified(view, c))
}

/// Why undelivered work waits under `policy`, before anything blocks it; `verified` when
/// Integration has nothing left to check on it. A change set waits as an unverified card does.
fn timing_wait(view: &DeliveryView, verified: bool) -> DeliveryWait {
    match view.policy {
        DeliveryPolicy::Manual => DeliveryWait::You,
        DeliveryPolicy::AfterFinalTurn if view.completed => DeliveryWait::Due,
        DeliveryPolicy::AfterFinalTurn => DeliveryWait::FinalTurn,
        DeliveryPolicy::AfterEachCard if !regression_waits(view) => DeliveryWait::Due,
        DeliveryPolicy::AfterEachRoundIntegration if verified => DeliveryWait::Due,
        DeliveryPolicy::AfterEachCard | DeliveryPolicy::AfterEachRoundIntegration => {
            DeliveryWait::RoundIntegration
        }
    }
}

/// The folder's delivered and undelivered `Done` cards, its undelivered change sets and why
/// the rest waits: a conflict or refusal of the latest delivery first, then a step waiting for
/// review, else `Due` when any work is, else the timing's reason.
#[must_use]
pub fn delivery_status(view: &DeliveryView) -> DeliveryStatus {
    let (delivered, undelivered): (Vec<&DeliveryCard>, Vec<&DeliveryCard>) =
        view.cards.iter().partition(|c| c.delivered);
    let changes = (view.undelivered_changes > 0).then(|| timing_wait(view, !view.has_integration));
    let mut timing: Option<DeliveryWait> = None;
    for wait in undelivered
        .iter()
        .map(|c| timing_wait(view, verified(view, c)))
        .chain(changes)
    {
        if wait == DeliveryWait::Due {
            timing = Some(wait);
            break;
        }
        if timing.is_none() {
            timing = Some(wait);
        }
    }
    let waiting = timing.map(|t| match &view.last_outcome {
        Some(DeliveryOutcome::Conflict { files }) => DeliveryWait::Conflict {
            files: files.clone(),
        },
        Some(DeliveryOutcome::Refused { reason, files }) => DeliveryWait::Refused {
            reason: reason.clone(),
            files: files.clone().unwrap_or_default(),
        },
        Some(DeliveryOutcome::Delivered { .. }) | None => match &view.review_waits {
            Some(turn_id) => DeliveryWait::Review {
                turn_id: turn_id.clone(),
            },
            None => t,
        },
    });
    DeliveryStatus {
        waiting,
        undelivered_changes: view.undelivered_changes,
        unverified_by_integration: view.has_integration && delivered.iter().any(|c| !c.verified),
        delivered: delivered.into_iter().map(|c| c.id.clone()).collect(),
        undelivered: undelivered.into_iter().map(|c| c.id.clone()).collect(),
    }
}

/// The latest round whose work a delivery of `session` that was not taken back brought into a
/// target branch: for each such record, the later of the latest round of the cards it brought
/// and the round the session was in when it was made (a card carried into a later round is
/// delivered in that round).
/// Read from the records alone, so a session delivered before the stored field was kept reads
/// right without a write. `None` while the session has no delivery record at all (the stored
/// value stands); `Some(0)` once every delivery was taken back.
#[must_use]
pub fn delivered_round(session: &Session, records: &[DeliveryRecord]) -> Option<u32> {
    let own = |r: &&DeliveryRecord| r.session_id.as_ref().is_none_or(|id| id == &session.id);
    let mut records = records.iter().filter(own).peekable();
    records.peek()?;
    let card_round = |id: &CardId| session.cards.iter().find(|c| &c.id == id).map(|c| c.round);
    let round_at = |at: i64| {
        (session.turns.iter())
            .filter(|t| t.started_at_utc_ms.is_some_and(|started| started <= at))
            .map(|t| t.round)
            .max()
    };
    let round_of = |r: &DeliveryRecord| {
        let cards = r.cards.iter().flatten().filter_map(card_round).max();
        cards.max(round_at(r.delivered_at_utc_ms)).unwrap_or(0)
    };
    Some(
        records
            .filter(|r| r.taken_back.is_none())
            .map(round_of)
            .max()
            .unwrap_or(0),
    )
}

/// What follows bringing the target branch into the session branch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BringTargetStep {
    /// The target is in the session branch: the delivery can be tried again.
    DeliverAgain,
    /// A conflict-fix card was added to the Backlog, already selected, for these files.
    /// `reopen` says how a completed session goes on to run it.
    FixConflicts {
        files: Vec<String>,
        reopen: Option<Reopen>,
    },
    /// No step of the session takes cards, so no card was added and nothing is reopened: the
    /// user settles these files in Git on the session branch, then delivers again.
    SettleByHand { files: Vec<String> },
}

/// A completed session reopened for its fix card: it was given one more round, `round`, with
/// `max_rounds` as its new limit, and waits there for the selection gate of `turn_id`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reopen {
    pub turn_id: TurnId,
    pub round: u32,
    pub max_rounds: NonZeroU32,
}

/// The pure transition after `bring_target_in`: on a conflict, adds the card `card_id` / `code`
/// (made by the driver) to the Backlog through `apply` and selects it with
/// [`select_fix_card`]. A completed session with a selection gate is reopened: exactly one
/// round is added and started, and nothing runs in it before that gate is decided again
/// (`SessionState::reopened`); the fix card then runs in that round. When no step of the session
/// `takes_cards`, no agent would take that card: the state is kept as it is (`SettleByHand`).
pub fn bring_target_in(
    state: SessionState,
    outcome: &MergeOutcome,
    status: SessionStatus,
    card_id: CardId,
    code: String,
    takes_cards: bool,
) -> Result<(SessionState, BringTargetStep), ApplyError> {
    let files = match outcome {
        MergeOutcome::Conflict { files } => files.clone(),
        MergeOutcome::Merged { .. } | MergeOutcome::NothingToMerge => {
            return Ok((state, BringTargetStep::DeliverAgain));
        }
    };
    if !takes_cards {
        return Ok((state, BringTargetStep::SettleByHand { files }));
    }
    let added = EngineEvent::CardAdded {
        card: EngineCard {
            id: card_id,
            code,
            depends_on_codes: Vec::new(),
            column: BoardColumn::Backlog,
            selected: true,
            kind: CardKind::ConflictFix,
            chat_draft: false,
        },
    };
    let state = apply(state, &added)?;
    let EngineEvent::CardAdded { card } = added else {
        return Ok((state, BringTargetStep::DeliverAgain));
    };
    let mut state = select_fix_card(state, &card.id)?;
    let turn = (status == SessionStatus::Completed)
        .then(|| selection_turn(&state))
        .flatten();
    let Some(turn_id) = turn else {
        let step = BringTargetStep::FixConflicts {
            files,
            reopen: None,
        };
        return Ok((state, step));
    };
    let round = state.round.saturating_add(1);
    state.max_rounds = state.max_rounds.saturating_add(1);
    let mut state = apply(state, &EngineEvent::RoundStarted { round })?;
    state.reopened = Some(Reopened {
        turn_id: turn_id.clone(),
        round,
    });
    let reopen = Reopen {
        turn_id,
        round,
        max_rounds: state.max_rounds,
    };
    let step = BringTargetStep::FixConflicts {
        files,
        reopen: Some(reopen),
    };
    Ok((state, step))
}

/// Whether the session has a round left for cards put back on the Backlog: they run only in a
/// round within its limit, never in one added for them (bounded cycles).
#[must_use]
pub fn round_left(state: &SessionState) -> bool {
    state.round < state.max_rounds.get()
}

/// The pure transition when cards put back on the Backlog after a take-back reopen a completed
/// session: the next round, one it has left, is started and they run in it; the round limit is
/// never raised. The user chose them by putting them back, so that round waits for no
/// selection gate. `turn_id` of the answer is the first per-card turn (else the first turn),
/// where the reopening is noted; `None` when the session has no turn or no round left
/// ([`round_left`]).
pub fn reopen_for_requeued(
    state: SessionState,
) -> Result<Option<(SessionState, Reopen)>, ApplyError> {
    let turn = (state.turns.iter().find(|t| t.per_card())).or_else(|| state.turns.first());
    let Some(turn_id) = turn.map(|t| t.turn_id.clone()) else {
        return Ok(None);
    };
    if !round_left(&state) {
        return Ok(None);
    }
    let round = state.round.saturating_add(1);
    let mut state = apply(state, &EngineEvent::RoundStarted { round })?;
    state.reopened = None;
    let reopen = Reopen {
        turn_id,
        round,
        max_rounds: state.max_rounds,
    };
    Ok(Some((state, reopen)))
}

/// What the reopenings of `log` leave a rebuilt session with. Its round limit is the highest
/// of the stored one and every `SessionReopened` (a raise of the stored snapshot that was
/// missed loses no round). It is still reopened when a `SessionReopened` came after its last
/// `SessionFinished`: in the round after the one the log had then. Call it once the log's
/// gates are replayed, so the selection turn is found as [`bring_target_in`] found it. A
/// reopening for requeued cards ([`reopen_for_requeued`]) waits for no gate.
#[must_use]
pub fn restore_reopen(mut state: SessionState, log: &[SessionEvent]) -> SessionState {
    let mut round = 0;
    let mut reopened = None;
    for event in log {
        if let SessionEvent::RoundStarted { round: r } = event {
            round = round.max(*r);
        } else if let SessionEvent::SessionFinished { .. } = event {
            reopened = None;
        } else if let SessionEvent::SessionReopened {
            max_rounds,
            requeued_cards,
            ..
        } = event
        {
            state.max_rounds = state.max_rounds.max(*max_rounds);
            reopened = requeued_cards.is_none().then(|| round.saturating_add(1));
        }
    }
    if let Some(round) = reopened {
        state.reopened = selection_turn(&state).map(|turn_id| Reopened { turn_id, round });
    }
    state
}

/// Selects a conflict-fix card already on the board: `apply` leaves a card added after a
/// selection unselected, and a fix card goes on without the user choosing it again.
pub fn select_fix_card(
    mut state: SessionState,
    card_id: &CardId,
) -> Result<SessionState, ApplyError> {
    let card = state.cards.iter_mut().find(|c| &c.id == card_id);
    card.ok_or_else(|| ApplyError::UnknownCard(card_id.clone()))?
        .selected = true;
    Ok(state)
}

/// The conflict-fix cards of `log` to select again when a session is rebuilt: each
/// `ConflictFixCardAdded` that no later decision on a selection gate replaced. The driver
/// applies [`select_fix_card`] to them after replaying the log's gates.
#[must_use]
pub fn fix_cards_to_select(log: &[SessionEvent]) -> Vec<CardId> {
    let mut selection_gates = Vec::new();
    let mut cards = Vec::new();
    for event in log {
        if let SessionEvent::GateOpened {
            gate_id,
            kind: GateKind::SelectItems,
            ..
        } = event
        {
            selection_gates.push(gate_id);
        }
        if let SessionEvent::GateResolved { gate_id, .. } = event
            && selection_gates.contains(&gate_id)
        {
            cards.clear();
        }
        if let SessionEvent::ConflictFixCardAdded { card_id, .. } = event {
            cards.push(card_id.clone());
        }
    }
    cards
}

/// The turn of the latest selection gate, else the first turn that declares one.
fn selection_turn(state: &SessionState) -> Option<TurnId> {
    let opened = state.gates.iter().rev().find_map(|g| {
        (g.gate.kind == GateKind::SelectItems)
            .then(|| g.gate.turn_id.clone())
            .flatten()
    });
    opened.or_else(|| {
        let declared = state.turns.iter().find(|t| {
            let (before, after) = declared_gates(t);
            before.or(after) == Some(GateKind::SelectItems)
        });
        declared.map(|t| t.turn_id.clone())
    })
}

/// One branch a tidy-up may look at, with what `git merge-base --is-ancestor` proved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TidyCandidate {
    pub name: String,
    /// The branch is contained in the folder's target branch.
    pub merged: bool,
}

/// Why a tidy-up keeps a branch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TidyKeep {
    /// Not under `prometheon/`: the user's own branch, never touched.
    NotAppBranch,
    /// Not proven merged into the target: deleting it would lose work.
    NotMerged,
    /// A live session still works on it.
    InUse,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TidyPlan {
    pub delete: Vec<String>,
    pub keep: Vec<(String, TidyKeep)>,
}

/// The branches a live session still works on: its session branch and the branches of its
/// cards not yet `Done`.
#[must_use]
pub fn branches_in_use(session_id: &SessionId, open_card_codes: &[&str]) -> BTreeSet<String> {
    let cards = open_card_codes
        .iter()
        .filter_map(|code| card_branch_name(session_id, code));
    std::iter::once(session_branch_name(session_id))
        .chain(cards)
        .collect()
}

/// Which branches a tidy-up deletes: only app branches proven merged that no live session
/// uses. Every other branch is kept, with its reason.
#[must_use]
pub fn plan_tidy(candidates: &[TidyCandidate], in_use: &BTreeSet<String>) -> TidyPlan {
    let mut plan = TidyPlan::default();
    for c in candidates {
        let keep = if !c.name.starts_with(APP_BRANCH_PREFIX) {
            Some(TidyKeep::NotAppBranch)
        } else if !c.merged {
            Some(TidyKeep::NotMerged)
        } else if in_use.contains(&c.name) {
            Some(TidyKeep::InUse)
        } else {
            None
        };
        match keep {
            Some(reason) => plan.keep.push((c.name.clone(), reason)),
            None => plan.delete.push(c.name.clone()),
        }
    }
    plan
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use std::num::NonZeroU32;

    use flow_contracts::session_runtime::{Actor, GateDecision, GateId};

    use super::super::decide::{
        EngineCommand, HoldReason, decide,
        tests::{Res, card, key, opened, pass, run, sess, turn},
    };
    use super::*;

    fn c(id: &str, delivered: bool, regression: bool, verified: bool) -> DeliveryCard {
        DeliveryCard {
            id: CardId::new(id),
            delivered,
            regression,
            verified,
        }
    }

    fn view(policy: DeliveryPolicy, cards: Vec<DeliveryCard>) -> DeliveryView {
        DeliveryView {
            policy,
            cards,
            last_outcome: None,
            has_integration: true,
            completed: false,
            undelivered_changes: 0,
            review_waits: None,
        }
    }

    #[test]
    fn timing_modes_decide_when_to_deliver() {
        use DeliveryDecision::{Deliver, Wait};
        use DeliveryPolicy::{AfterEachCard, AfterEachRoundIntegration, AfterFinalTurn, Manual};
        use DeliveryTrigger::{CardMerged, RoundIntegrated, SessionCompleted, TimingChanged};
        let waiting = vec![c("a", false, false, false)];
        let merged = CardMerged { regression: false };
        let regression = CardMerged { regression: true };
        let clean = RoundIntegrated { clean: true };
        let dirty = RoundIntegrated { clean: false };
        for (policy, trigger, want) in [
            (AfterEachCard, merged, Deliver),
            (AfterEachCard, regression, Wait),
            (AfterEachCard, clean, Deliver),
            (AfterEachRoundIntegration, merged, Wait),
            (AfterEachRoundIntegration, clean, Deliver),
            (AfterEachRoundIntegration, dirty, Wait),
            (AfterFinalTurn, merged, Wait),
            (AfterFinalTurn, SessionCompleted, Deliver),
            (Manual, merged, Wait),
            (Manual, clean, Wait),
            (Manual, SessionCompleted, Wait),
            (Manual, TimingChanged, Wait),
        ] {
            let got = decide_delivery(&view(policy, waiting.clone()), trigger);
            assert_eq!(got, want, "{policy:?} on {trigger:?}");
        }
        // Mid-session switches judge the waiting work by the new timing.
        for (policy, cards, want) in [
            (AfterEachCard, vec![c("a", false, false, false)], Deliver),
            (AfterEachCard, vec![c("r", false, true, false)], Wait),
            (
                AfterEachRoundIntegration,
                vec![c("a", false, false, false)],
                Wait,
            ),
            (
                AfterEachRoundIntegration,
                vec![c("a", false, false, true)],
                Deliver,
            ),
            (AfterEachCard, vec![c("a", true, false, true)], Wait),
        ] {
            assert_eq!(decide_delivery(&view(policy, cards), TimingChanged), want);
        }
        // An unverified regression fix holds back the next card's delivery, unless the flow
        // has no Integration step.
        let mut v = view(
            AfterEachCard,
            vec![c("r", false, true, false), c("a", false, false, false)],
        );
        assert_eq!(decide_delivery(&v, merged), Wait);
        v.has_integration = false;
        assert_eq!(decide_delivery(&v, merged), Deliver);
    }

    #[test]
    fn status_names_delivered_undelivered_and_the_exact_wait() {
        let cards = vec![
            c("a", true, false, false),
            c("b", false, true, false),
            c("d", false, false, true),
        ];
        let conflict = DeliveryOutcome::Conflict {
            files: vec!["x.rs".to_owned()],
        };
        let refused = DeliveryOutcome::Refused {
            reason: "dirty".to_owned(),
            files: None,
        };
        for (policy, last, completed, want) in [
            (
                DeliveryPolicy::AfterEachCard,
                None,
                false,
                DeliveryWait::RoundIntegration,
            ),
            (
                DeliveryPolicy::AfterEachRoundIntegration,
                None,
                false,
                DeliveryWait::Due,
            ),
            (DeliveryPolicy::Manual, None, false, DeliveryWait::You),
            (
                DeliveryPolicy::AfterFinalTurn,
                None,
                false,
                DeliveryWait::FinalTurn,
            ),
            (
                DeliveryPolicy::AfterFinalTurn,
                None,
                true,
                DeliveryWait::Due,
            ),
            (
                DeliveryPolicy::AfterEachCard,
                Some(conflict),
                false,
                DeliveryWait::Conflict {
                    files: vec!["x.rs".to_owned()],
                },
            ),
            (
                DeliveryPolicy::Manual,
                Some(refused),
                false,
                DeliveryWait::Refused {
                    reason: "dirty".to_owned(),
                    files: Vec::new(),
                },
            ),
        ] {
            let mut v = view(policy, cards.clone());
            (v.last_outcome, v.completed) = (last, completed);
            let status = delivery_status(&v);
            assert_eq!(status.waiting, Some(want), "{policy:?}");
            assert_eq!(status.delivered, vec![CardId::new("a")]);
            assert_eq!(status.undelivered, vec![CardId::new("b"), CardId::new("d")]);
            assert!(status.unverified_by_integration);
        }
        let mut v = view(
            DeliveryPolicy::AfterEachCard,
            vec![c("r", false, true, false)],
        );
        assert_eq!(
            delivery_status(&v).waiting,
            Some(DeliveryWait::RoundIntegration)
        );
        v.has_integration = false;
        assert_eq!(delivery_status(&v).waiting, Some(DeliveryWait::Due));
        v.has_integration = true;
        v.cards = vec![c("a", false, false, false)];
        assert_eq!(delivery_status(&v).waiting, Some(DeliveryWait::Due));
        v.cards = vec![c("a", true, false, true)];
        let done = delivery_status(&v);
        assert_eq!(
            (done.waiting, done.unverified_by_integration),
            (None, false)
        );
    }

    /// Only change sets of steps without a card wait, in a folder of a flow with or without
    /// an Integration step.
    fn changes(policy: DeliveryPolicy, has_integration: bool, completed: bool) -> DeliveryView {
        DeliveryView {
            undelivered_changes: 1,
            has_integration,
            completed,
            ..view(policy, Vec::new())
        }
    }

    #[test]
    fn a_change_set_is_delivered_by_the_timing_as_a_card_is() {
        use DeliveryDecision::{Deliver, Wait};
        use DeliveryPolicy::{AfterEachCard, AfterEachRoundIntegration, AfterFinalTurn, Manual};
        use DeliveryTrigger::{CardMerged, RoundIntegrated, SessionCompleted, TimingChanged};
        let (clean, dirty) = (
            RoundIntegrated { clean: true },
            RoundIntegrated { clean: false },
        );
        let merged = CardMerged { regression: false };
        for (policy, trigger, integration, completed, want) in [
            (AfterEachCard, clean, false, false, Deliver),
            (AfterEachCard, dirty, true, false, Wait),
            (AfterEachRoundIntegration, clean, true, false, Deliver),
            (AfterEachRoundIntegration, dirty, true, false, Wait),
            (AfterEachRoundIntegration, merged, false, false, Wait),
            (AfterFinalTurn, clean, false, false, Wait),
            (AfterFinalTurn, SessionCompleted, false, true, Deliver),
            (Manual, clean, false, false, Wait),
            (Manual, SessionCompleted, false, true, Wait),
            (Manual, TimingChanged, false, true, Wait),
            // A changed timing delivers what is due under the new one.
            (AfterEachCard, TimingChanged, true, false, Deliver),
            (
                AfterEachRoundIntegration,
                TimingChanged,
                false,
                false,
                Deliver,
            ),
            (AfterEachRoundIntegration, TimingChanged, true, false, Wait),
            (AfterFinalTurn, TimingChanged, false, false, Wait),
            (AfterFinalTurn, TimingChanged, false, true, Deliver),
        ] {
            let v = changes(policy, integration, completed);
            assert_eq!(
                decide_delivery(&v, trigger),
                want,
                "{policy:?} on {trigger:?}"
            );
        }
        // Nothing waits: nothing is delivered.
        let none = view(AfterEachRoundIntegration, Vec::new());
        assert_eq!(decide_delivery(&none, clean), Wait);
    }

    #[test]
    fn a_step_waiting_for_review_holds_every_delivery_after_a_conflict_or_refusal() {
        use DeliveryPolicy::{AfterEachCard, AfterEachRoundIntegration, AfterFinalTurn, Manual};
        use DeliveryTrigger::{CardMerged, RoundIntegrated, SessionCompleted, TimingChanged};
        let turn_id = TurnId::new("trn_build");
        let review = Some(DeliveryWait::Review {
            turn_id: turn_id.clone(),
        });
        let triggers = [
            CardMerged { regression: false },
            RoundIntegrated { clean: true },
            SessionCompleted,
            TimingChanged,
        ];
        for policy in [
            AfterEachCard,
            AfterEachRoundIntegration,
            AfterFinalTurn,
            Manual,
        ] {
            let mut v = changes(policy, false, true);
            v.cards = vec![c("a", false, false, true)];
            v.review_waits = Some(turn_id.clone());
            for trigger in triggers {
                let got = decide_delivery(&v, trigger);
                assert_eq!(got, DeliveryDecision::Wait, "{policy:?} on {trigger:?}");
            }
            assert_eq!(delivery_status(&v).waiting, review, "{policy:?}");
        }
        let files = vec!["x.rs".to_owned()];
        let mut v = changes(AfterEachCard, false, false);
        v.review_waits = Some(turn_id);
        for (last, want) in [
            (
                DeliveryOutcome::Conflict {
                    files: files.clone(),
                },
                DeliveryWait::Conflict {
                    files: files.clone(),
                },
            ),
            (
                DeliveryOutcome::Refused {
                    reason: "dirty".to_owned(),
                    files: Some(files.clone()),
                },
                DeliveryWait::Refused {
                    reason: "dirty".to_owned(),
                    files,
                },
            ),
        ] {
            v.last_outcome = Some(last);
            assert_eq!(delivery_status(&v).waiting, Some(want));
        }
    }

    #[test]
    fn status_counts_change_sets_and_says_why_they_wait_when_no_card_does() {
        use DeliveryPolicy::{AfterEachCard, AfterEachRoundIntegration, AfterFinalTurn, Manual};
        for (policy, integration, completed, want) in [
            (AfterEachCard, true, false, DeliveryWait::Due),
            (AfterEachRoundIntegration, false, false, DeliveryWait::Due),
            (
                AfterEachRoundIntegration,
                true,
                false,
                DeliveryWait::RoundIntegration,
            ),
            (AfterFinalTurn, false, false, DeliveryWait::FinalTurn),
            (AfterFinalTurn, false, true, DeliveryWait::Due),
            (Manual, false, false, DeliveryWait::You),
        ] {
            let mut v = changes(policy, integration, completed);
            v.cards = vec![c("a", true, false, true)];
            let status = delivery_status(&v);
            assert_eq!(status.waiting, Some(want), "{policy:?}");
            assert_eq!(status.undelivered_changes, 1);
            assert!(status.undelivered.is_empty());
        }
        let status = delivery_status(&view(Manual, vec![c("a", true, false, true)]));
        assert_eq!((status.undelivered_changes, status.waiting), (0, None));
    }

    #[test]
    fn with_no_step_taking_cards_a_conflict_is_settled_by_hand() -> Res<()> {
        let plan = vec![turn(
            "plan",
            1,
            json!({ "gate": { "kind": "select_items" } }),
        )?];
        let s = run(
            sess(plan, &[])?,
            &[opened("g1", "plan", GateKind::SelectItems)?],
        )?;
        let files = vec!["x.rs".to_owned()];
        let conflict = MergeOutcome::Conflict {
            files: files.clone(),
        };
        for (outcome, status, want) in [
            (
                &conflict,
                SessionStatus::Completed,
                BringTargetStep::SettleByHand {
                    files: files.clone(),
                },
            ),
            (
                &conflict,
                SessionStatus::Running,
                BringTargetStep::SettleByHand { files },
            ),
            (
                &MergeOutcome::NothingToMerge,
                SessionStatus::Completed,
                BringTargetStep::DeliverAgain,
            ),
        ] {
            let fix = (CardId::new("crd_fix"), "FIX-1".to_owned());
            let (next, step) = bring_target_in(s.clone(), outcome, status, fix.0, fix.1, false)
                .map_err(|e| format!("{e:?}"))?;
            // No card is added, no round is started, the session is left as it was.
            assert_eq!((next, step), (s.clone(), want), "{status:?}");
        }
        Ok(())
    }

    #[test]
    fn bringing_the_target_in_adds_a_selected_fix_card_and_reopens_selection() -> Res<()> {
        let plan = vec![turn(
            "plan",
            1,
            json!({ "gate": { "kind": "select_items" } }),
        )?];
        let s = run(
            sess(plan, &[])?,
            &[opened("g1", "plan", GateKind::SelectItems)?],
        )?;
        let merged = MergeOutcome::NothingToMerge;
        let (same, step) = bring_target_in(
            s.clone(),
            &merged,
            SessionStatus::Completed,
            CardId::new("crd_fix"),
            "FIX-1".to_owned(),
            true,
        )
        .map_err(|e| format!("{e:?}"))?;
        assert_eq!((same, step), (s.clone(), BringTargetStep::DeliverAgain));
        let conflict = MergeOutcome::Conflict {
            files: vec!["x.rs".to_owned()],
        };
        for (status, reopen) in [
            (SessionStatus::Running, None),
            (
                SessionStatus::Completed,
                Some(Reopen {
                    turn_id: TurnId::new("trn_plan"),
                    round: 2,
                    max_rounds: NonZeroU32::new(2).ok_or("2")?,
                }),
            ),
        ] {
            let (next, step) = bring_target_in(
                s.clone(),
                &conflict,
                status,
                CardId::new("crd_fix"),
                "FIX-1".to_owned(),
                true,
            )
            .map_err(|e| format!("{e:?}"))?;
            let card = next.cards.last().ok_or("no card")?;
            assert_eq!((card.column, card.selected), (BoardColumn::Backlog, true));
            let files = vec!["x.rs".to_owned()];
            assert_eq!(step, BringTargetStep::FixConflicts { files, reopen });
        }
        Ok(())
    }

    #[test]
    fn a_reopened_session_runs_its_fix_card_after_the_selection() -> Res<()> {
        let plan = vec![
            turn(
                "plan",
                1,
                json!({ "output_kind": "Cards", "gate": { "kind": "select_items" } }),
            )?,
            turn("build", 2, json!({ "step_mode": "per_card_loop" }))?,
        ];
        // Round 1 of 1: the plan's cards were selected, built and moved Done.
        let mut s = sess(plan, &[card("a", &[])])?;
        s = pass(s, &key("plan", None, 1)?)?;
        let first = [
            opened("g1", "plan", GateKind::SelectItems)?,
            EngineEvent::GateDecided {
                gate_id: GateId::new("g1"),
                version: NonZeroU32::MIN,
                decision: GateDecision::Select {
                    item_ids: vec!["crd_a".to_owned()],
                },
            },
            EngineEvent::TurnCompleted {
                turn_id: TurnId::new("trn_plan"),
            },
        ];
        s = run(s, &first)?;
        s = pass(s, &key("build", Some("a"), 1)?)?;
        let done = [
            EngineEvent::CardMoved {
                card_id: CardId::new("crd_a"),
                to: BoardColumn::Done,
            },
            EngineEvent::TurnCompleted {
                turn_id: TurnId::new("trn_build"),
            },
        ];
        s = run(s, &done)?;
        assert_eq!((s.round, s.max_rounds.get()), (1, 1));
        assert_eq!(decide(&s), vec![EngineCommand::FinishSession]);

        let conflict = MergeOutcome::Conflict {
            files: vec!["x.rs".to_owned()],
        };
        let fix = CardId::new("crd_fix");
        let (s, _) = bring_target_in(
            s,
            &conflict,
            SessionStatus::Completed,
            fix.clone(),
            "FIX-1".to_owned(),
            true,
        )
        .map_err(|e| format!("{e:?}"))?;
        assert_eq!((s.round, s.max_rounds.get()), (2, 2));
        let moves = |cmds: &[EngineCommand]| {
            cmds.iter().any(|c| {
                matches!(
                    c,
                    EngineCommand::StartTurn { .. }
                        | EngineCommand::StartRound { .. }
                        | EngineCommand::FinishSession
                        | EngineCommand::EndSession { .. }
                )
            })
        };
        let gate = EngineCommand::OpenGate {
            turn_id: TurnId::new("trn_plan"),
            kind: GateKind::SelectItems,
            card_id: None,
        };
        assert_eq!(decide(&s), vec![gate]);
        let s = run(s, &[opened("g2", "plan", GateKind::SelectItems)?])?;
        let held = decide(&s);
        assert!(!moves(&held), "{held:?}");
        assert!(
            matches!(held.as_slice(), [EngineCommand::Hold { reason: HoldReason::Gate(g), .. }] if g.as_str() == "g2"),
            "{held:?}"
        );
        let select = EngineEvent::GateDecided {
            gate_id: GateId::new("g2"),
            version: NonZeroU32::MIN,
            decision: GateDecision::Select {
                item_ids: vec![fix.0],
            },
        };
        let s = run(s, &[select])?;
        let next = decide(&s);
        let start = EngineCommand::StartTurn {
            key: key("build", Some("fix"), 1)?,
            step_id: flow_contracts::StepId::new("build"),
            round: 2,
        };
        assert!(next.contains(&start), "{next:?}");
        let ends = |c: &EngineCommand| {
            matches!(
                c,
                EngineCommand::FinishSession | EngineCommand::EndSession { .. }
            )
        };
        assert!(!next.iter().any(ends), "{next:?}");
        Ok(())
    }

    /// EPC009-FIX: a card put back on the Backlog of a completed session runs in a round it has
    /// left, with no selection gate first, live and when rebuilt from the log; the round limit
    /// is never raised, and with no round left nothing is reopened.
    #[test]
    fn a_requeued_card_reopens_a_completed_session_and_runs_without_a_gate() -> Res<()> {
        let plan = vec![
            turn(
                "plan",
                1,
                json!({ "output_kind": "Cards", "gate": { "kind": "select_items" } }),
            )?,
            turn("build", 2, json!({ "step_mode": "per_card_loop" }))?,
        ];
        let mut s = sess(plan, &[card("a", &[])])?;
        s = pass(s, &key("plan", None, 1)?)?;
        let first = [
            opened("g1", "plan", GateKind::SelectItems)?,
            EngineEvent::GateDecided {
                gate_id: GateId::new("g1"),
                version: NonZeroU32::MIN,
                decision: GateDecision::Select {
                    item_ids: vec!["crd_a".to_owned()],
                },
            },
            EngineEvent::TurnCompleted {
                turn_id: TurnId::new("trn_plan"),
            },
        ];
        s = run(s, &first)?;
        s = pass(s, &key("build", Some("a"), 1)?)?;
        let done = [
            EngineEvent::CardMoved {
                card_id: CardId::new("crd_a"),
                to: BoardColumn::Done,
            },
            EngineEvent::TurnCompleted {
                turn_id: TurnId::new("trn_build"),
            },
        ];
        s = run(s, &done)?;
        assert_eq!(decide(&s), vec![EngineCommand::FinishSession]);
        let back = EngineEvent::CardMoved {
            card_id: CardId::new("crd_a"),
            to: BoardColumn::Backlog,
        };
        let mut s = run(s, &[back])?;
        assert_eq!((s.round, s.max_rounds.get()), (1, 1));
        assert!(!round_left(&s));
        assert!(
            reopen_for_requeued(s.clone())
                .map_err(|e| format!("{e:?}"))?
                .is_none()
        );
        s.max_rounds = NonZeroU32::new(2).ok_or("2")?;
        let (s, reopen) = reopen_for_requeued(s)
            .map_err(|e| format!("{e:?}"))?
            .ok_or("no turn")?;
        assert_eq!((s.round, s.max_rounds.get()), (2, 2));
        assert_eq!((reopen.round, reopen.max_rounds.get()), (2, 2));
        assert_eq!(reopen.turn_id, TurnId::new("trn_build"));
        let runs_a = |cmds: &[EngineCommand]| {
            cmds.iter().any(|c| matches!(c, EngineCommand::StartTurn { key, round: 2, .. } if key.card_id == Some(CardId::new("crd_a"))))
        };
        let next = decide(&s);
        assert!(runs_a(&next), "{next:?}");
        assert!(
            !next
                .iter()
                .any(|c| matches!(c, EngineCommand::OpenGate { .. })),
            "{next:?}"
        );
        // Rebuilt from the log: that reopening waits for no gate either.
        let log = [
            SessionEvent::RoundStarted { round: 1 },
            SessionEvent::SessionFinished {
                status: SessionStatus::Completed,
            },
            SessionEvent::SessionReopened {
                session_id: SessionId::new("ses_1"),
                max_rounds: reopen.max_rounds,
                reason: String::new(),
                requeued_cards: Some(vec![CardId::new("crd_a")]),
            },
        ];
        let rebuilt = restore_reopen(s, &log);
        assert_eq!(
            (rebuilt.reopened.clone(), rebuilt.max_rounds.get()),
            (None, 2)
        );
        Ok(())
    }

    #[test]
    fn a_rebuilt_reopened_session_waits_for_the_same_gate() -> Res<()> {
        let plan = vec![
            turn(
                "plan",
                1,
                json!({ "output_kind": "Cards", "gate": { "kind": "select_items" } }),
            )?,
            turn("build", 2, json!({ "step_mode": "per_card_loop" }))?,
        ];
        let base = run(
            sess(plan, &[])?,
            &[opened("g1", "plan", GateKind::SelectItems)?],
        )?;
        let reopened = SessionEvent::SessionReopened {
            session_id: SessionId::new("ses_1"),
            max_rounds: NonZeroU32::new(2).ok_or("2")?,
            reason: String::new(),
            requeued_cards: None,
        };
        let finished = SessionEvent::SessionFinished {
            status: SessionStatus::Completed,
        };
        let r1 = SessionEvent::RoundStarted { round: 1 };
        // A restart before the reopened round was logged starts it, then asks again.
        let log = [r1.clone(), finished.clone(), reopened.clone()];
        let s = restore_reopen(base.clone(), &log);
        assert_eq!(s.max_rounds.get(), 2);
        assert_eq!(decide(&s), vec![EngineCommand::StartRound { round: 2 }]);
        let s = run(s, &[EngineEvent::RoundStarted { round: 2 }])?;
        assert!(matches!(
            decide(&s).as_slice(),
            [EngineCommand::OpenGate { .. }]
        ));
        // A gate opened after the session finished, with no reopening, reopens nothing.
        let log = [r1, finished, SessionEvent::RoundStarted { round: 2 }];
        assert_eq!(restore_reopen(base.clone(), &log).reopened, None);
        let log = [
            reopened,
            SessionEvent::SessionFinished {
                status: SessionStatus::Completed,
            },
        ];
        assert_eq!(restore_reopen(base, &log).reopened, None);
        Ok(())
    }

    #[test]
    fn a_second_reopen_keeps_the_round_the_first_one_added() -> Res<()> {
        let plan = vec![turn(
            "plan",
            1,
            json!({ "output_kind": "Cards", "gate": { "kind": "select_items" } }),
        )?];
        // The stored limit is still 1: the first reopen's raise of the snapshot was missed.
        let base = sess(plan, &[])?;
        let finished = SessionEvent::SessionFinished {
            status: SessionStatus::Completed,
        };
        let log = [
            SessionEvent::RoundStarted { round: 1 },
            finished.clone(),
            SessionEvent::SessionReopened {
                session_id: SessionId::new("ses_1"),
                max_rounds: NonZeroU32::new(2).ok_or("2")?,
                reason: String::new(),
                requeued_cards: None,
            },
            SessionEvent::RoundStarted { round: 2 },
            finished,
        ];
        let s = restore_reopen(base, &log);
        assert_eq!((s.max_rounds.get(), s.reopened.clone()), (2, None));
        // The driver puts the logged round back; the first reopen's gate opened in it.
        let s = run(
            s,
            &[
                EngineEvent::RoundStarted { round: 2 },
                opened("g2", "plan", GateKind::SelectItems)?,
            ],
        )?;
        let conflict = MergeOutcome::Conflict {
            files: vec!["x.rs".to_owned()],
        };
        let (s, step) = bring_target_in(
            s,
            &conflict,
            SessionStatus::Completed,
            CardId::new("crd_fix2"),
            "FIX-2".to_owned(),
            true,
        )
        .map_err(|e| format!("{e:?}"))?;
        let BringTargetStep::FixConflicts {
            reopen: Some(reopen),
            ..
        } = step
        else {
            return Err("not reopened".into());
        };
        assert_eq!((reopen.max_rounds.get(), reopen.round), (3, 3));
        assert_eq!(s.max_rounds.get(), 3);
        Ok(())
    }

    #[test]
    fn a_fix_card_stays_selected_live_and_when_replayed() -> Res<()> {
        let plan = vec![turn(
            "plan",
            1,
            json!({ "gate": { "kind": "select_items" } }),
        )?];
        let select = GateDecision::Select {
            item_ids: vec!["crd_a".to_owned()],
        };
        let decided = EngineEvent::GateDecided {
            gate_id: GateId::new("g1"),
            version: NonZeroU32::MIN,
            decision: select.clone(),
        };
        let gate = [opened("g1", "plan", GateKind::SelectItems)?, decided];
        let s = run(sess(plan, &[card("a", &[])])?, &gate)?;
        let conflict = MergeOutcome::Conflict {
            files: vec!["x.rs".to_owned()],
        };
        let fix = CardId::new("crd_fix");
        let (live, _) = bring_target_in(
            s.clone(),
            &conflict,
            SessionStatus::Running,
            fix.clone(),
            "FIX-1".to_owned(),
            true,
        )
        .map_err(|e| format!("{e:?}"))?;
        let added = EngineCard {
            id: fix.clone(),
            code: "FIX-1".to_owned(),
            depends_on_codes: Vec::new(),
            column: BoardColumn::Backlog,
            selected: true,
            kind: CardKind::ConflictFix,
            chat_draft: false,
        };
        let mut rebuilt = run(s, &[EngineEvent::CardAdded { card: added }])?;
        let opened_ev = SessionEvent::GateOpened {
            gate_id: GateId::new("g1"),
            kind: GateKind::SelectItems,
            turn_id: None,
            card_id: None,
            prompt: String::new(),
        };
        let resolved = SessionEvent::GateResolved {
            gate_id: GateId::new("g1"),
            decision: select,
            by: Actor::User,
            turn_id: None,
            version: None,
        };
        let fixed = SessionEvent::ConflictFixCardAdded {
            card_id: fix.clone(),
            folder_id: "fld_1".to_owned(),
            files: Vec::new(),
        };
        let log = [opened_ev, resolved.clone(), fixed];
        for id in fix_cards_to_select(&log) {
            rebuilt = select_fix_card(rebuilt, &id).map_err(|e| format!("{e:?}"))?;
        }
        assert_eq!(live, rebuilt);
        assert!(live.cards.iter().any(|c| c.id == fix && c.selected));
        // A later decision on the selection gate replaces the pre-selection.
        let later = [log[0].clone(), log[2].clone(), resolved];
        assert_eq!(fix_cards_to_select(&later), Vec::<CardId>::new());
        let missing = select_fix_card(live, &CardId::new("crd_none"));
        assert_eq!(
            missing.err(),
            Some(ApplyError::UnknownCard(CardId::new("crd_none")))
        );
        Ok(())
    }

    #[test]
    fn tidy_deletes_only_merged_app_branches_no_session_uses() {
        let session = SessionId::new("ses_1");
        let live = session_branch_name(&session);
        let open = card_branch_name(&session, "C-1").unwrap_or_default();
        let done = card_branch_name(&session, "C-2").unwrap_or_default();
        let unmerged = card_branch_name(&session, "C-3").unwrap_or_default();
        let in_use = branches_in_use(&session, &["C-1"]);
        let branch = |name: &str, merged| TidyCandidate {
            name: name.to_owned(),
            merged,
        };
        let plan = plan_tidy(
            &[
                branch("main", true),
                branch(&live, true),
                branch(&open, true),
                branch(&done, true),
                branch(&unmerged, false),
            ],
            &in_use,
        );
        assert_eq!(plan.delete, vec![done]);
        assert_eq!(
            plan.keep,
            vec![
                ("main".to_owned(), TidyKeep::NotAppBranch),
                (live, TidyKeep::InUse),
                (open, TidyKeep::InUse),
                (unmerged, TidyKeep::NotMerged),
            ]
        );
    }

    #[test]
    fn after_each_round_integration_delivers_only_when_clean_or_approved_never_after_regression()
    -> Res<()> {
        use super::super::decide::tests::{card_opened, decided};
        use flow_contracts::StepId;
        let waiting = vec![c("a", false, false, false)];
        let policy = DeliveryPolicy::AfterEachRoundIntegration;
        let check = |state: &SessionState, has_integration: bool| {
            let mut v = view(policy, waiting.clone());
            v.has_integration = has_integration;
            decide_delivery(&v, round_integrated_trigger(state))
        };
        // Flow without an integration step keeps today's rule (clean = true -> Deliver).
        let no_int = sess(
            vec![turn("impl", 1, json!({ "step_mode": "per_card_loop" }))?],
            &[card("A", &[])],
        )?;
        assert!(round_integration_clean(&no_int));
        assert_eq!(check(&no_int, false), DeliveryDecision::Deliver);

        let setup = || -> Res<SessionState> {
            let plan = vec![
                turn("impl", 1, json!({ "step_mode": "per_card_loop" }))?,
                turn("int", 2, json!({ "output_kind": "Verdict" }))?,
            ];
            let mut s = SessionState::new(plan, NonZeroU32::MIN);
            s.set_integration_step(Some(&StepId::from("int")));
            run(s, &[card("A", &[]), EngineEvent::RoundStarted { round: 1 }])
        };
        let add_i1 = EngineEvent::CardAdded {
            card: EngineCard {
                id: CardId::new("crd_I1"),
                code: "I1".to_owned(),
                depends_on_codes: Vec::new(),
                column: BoardColumn::InProgress,
                selected: false,
                kind: CardKind::Integration,
                chat_draft: false,
            },
        };
        // Passed over (no integration run in this round): never due.
        let passed_over = setup()?;
        assert_eq!(check(&passed_over, true), DeliveryDecision::Wait);

        // Clean end: Wait while card is InProgress, Deliver once Done.
        let k = key("int", None, 1)?;
        let base = pass(run(setup()?, &[add_i1])?, &k)?;
        let clean = run(
            base.clone(),
            &[EngineEvent::IntegrationEnded {
                key: k.clone(),
                end: IntegrationEnd::Clean,
            }],
        )?;
        assert_eq!(check(&clean, true), DeliveryDecision::Wait);
        let clean_done = run(
            clean,
            &[EngineEvent::CardMoved {
                card_id: CardId::new("crd_I1"),
                to: BoardColumn::Done,
            }],
        )?;
        assert_eq!(check(&clean_done, true), DeliveryDecision::Deliver);

        // FixesToReview: Wait while open/sent back/not Done, Deliver once approved and Done.
        let fixes = run(
            base.clone(),
            &[
                EngineEvent::IntegrationEnded {
                    key: k.clone(),
                    end: IntegrationEnd::FixesToReview,
                },
                EngineEvent::CardMoved {
                    card_id: CardId::new("crd_I1"),
                    to: BoardColumn::HumanReview,
                },
                card_opened("g1", "int", "I1")?,
            ],
        )?;
        assert_eq!(check(&fixes, true), DeliveryDecision::Wait);
        let approved = run(fixes, &[decided("g1", 1, GateDecision::Approve)?])?;
        assert_eq!(check(&approved, true), DeliveryDecision::Wait);
        let approved_done = run(
            approved,
            &[EngineEvent::CardMoved {
                card_id: CardId::new("crd_I1"),
                to: BoardColumn::Done,
            }],
        )?;
        assert_eq!(check(&approved_done, true), DeliveryDecision::Deliver);

        // NotFixed (Regression card left): never due.
        let not_fixed = run(
            base,
            &[EngineEvent::IntegrationEnded {
                key: k,
                end: IntegrationEnd::NotFixed {
                    finding: Some("failed".into()),
                },
            }],
        )?;
        assert_eq!(check(&not_fixed, true), DeliveryDecision::Wait);

        // Missing integration end AND missing card (e.g. restart + deleted Regression card):
        // never treated as clean.
        let missing_both = pass(setup()?, &key("int", None, 1)?)?;
        assert!(!round_integration_clean(&missing_both));
        assert_eq!(check(&missing_both, true), DeliveryDecision::Wait);
        Ok(())
    }

    /// A squash delivery at the end of round 1 reads as round 1 delivered from its record alone,
    /// whatever the session stored; a session without a record keeps its stored value, and one
    /// whose every delivery was taken back reads 0.
    #[test]
    fn the_delivered_round_is_read_from_the_records() -> Result<(), serde_json::Error> {
        let session: Session = serde_json::from_value(json!({
            "id": "ses_1", "project_id": null, "project_name": "p", "title": "t", "brief": "",
            "status": "Completed", "yolo_enabled": false, "delivered_round": 0, "current_round": 2,
            "delivery_policy": "AfterEachRoundIntegration", "commit_author_mode": "KeepAgentName",
            "active_turn_id": null, "linked_run_id": null,
            "turns": [
                { "id": "trn_1", "session_id": "ses_1", "order_index": 0, "round": 1, "title": "Build",
                  "requires": "", "output_spec": { "requirement": "None", "expected_kind": null, "description": "" }, "human_gate": false,
                  "status": "Done", "started_at_utc_ms": 10, "ended_at_utc_ms": null, "duration_ms": 0,
                  "tokens": { "input_tokens": 0, "output_tokens": 0 }, "agents": [], "outputs": [],
                  "conversation": [], "activity": [] },
                { "id": "trn_2", "session_id": "ses_1", "order_index": 0, "round": 2, "title": "Build",
                  "requires": "", "output_spec": { "requirement": "None", "expected_kind": null, "description": "" }, "human_gate": false,
                  "status": "Done", "started_at_utc_ms": 50, "ended_at_utc_ms": null, "duration_ms": 0,
                  "tokens": { "input_tokens": 0, "output_tokens": 0 }, "agents": [], "outputs": [],
                  "conversation": [], "activity": [] },
            ],
            "cards": [], "timeline": [], "assets": [], "created_at_utc_ms": 0, "updated_at_utc_ms": 0,
        }))?;
        let record =
            |id: &str, at: i64, taken_back: bool| -> Result<DeliveryRecord, serde_json::Error> {
                let mut value = json!({ "delivery_id": id, "repo": "/r", "target_branch": "main",
                "previous_head": "a", "delivered_head": "b", "delivered_at_utc_ms": at,
                "session_id": "ses_1", "folder_id": "fld_1" });
                if taken_back {
                    value["taken_back"] =
                        json!({ "revert_commit": "c", "taken_back_at_utc_ms": at + 1 });
                }
                serde_json::from_value(value)
            };
        assert_eq!(delivered_round(&session, &[]), None);
        let round_one = record("dlv_1", 40, false)?;
        assert_eq!(
            delivered_round(&session, std::slice::from_ref(&round_one)),
            Some(1)
        );
        let round_two = record("dlv_2", 90, false)?;
        assert_eq!(
            delivered_round(&session, &[round_one.clone(), round_two]),
            Some(2)
        );
        let gone = record("dlv_2", 90, true)?;
        assert_eq!(
            delivered_round(&session, &[round_one, gone.clone()]),
            Some(1)
        );
        assert_eq!(delivered_round(&session, &[gone]), Some(0));
        // A card made in round 1 and delivered while round 2 ran is delivered in round 2; one
        // brought in round 1 stays there.
        let mut carried: Session = session.clone();
        let card: flow_contracts::SessionCard =
            serde_json::from_value(json!({"id": "crd_a", "session_id": "ses_1",
            "code": "A", "title": "A", "brief": "", "column": "Done", "tags": [],
            "depends_on_codes": [], "author_name": "Person", "round": 1, "iteration": 1,
            "max_iterations": 3, "size": "M", "commits_count": 1, "passed_qa_first_try": true,
            "sent_back_count": 0, "total_tokens": 0, "updated_at_utc_ms": 0}))?;
        carried.cards.push(card);
        let mut late = record("dlv_3", 90, false)?;
        late.cards = Some(vec![CardId::new("crd_a")]);
        assert_eq!(
            delivered_round(&carried, std::slice::from_ref(&late)),
            Some(2)
        );
        late.delivered_at_utc_ms = 40;
        assert_eq!(delivered_round(&carried, &[late]), Some(1));
        Ok(())
    }
}
