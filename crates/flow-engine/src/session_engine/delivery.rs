//! Pure delivery rules of one linked folder (HC7, zero I/O): when the session branch's work
//! goes into the user's target branch ([`decide_delivery`]), what the delivery status bar says
//! ([`delivery_status`]), what follows bringing the target in after a conflict
//! ([`bring_target_in`]) and which app branches a tidy-up may delete ([`plan_tidy`]). The
//! daemon does the Git work and feeds the facts back.

use std::collections::BTreeSet;

use flow_contracts::{
    APP_BRANCH_PREFIX, BoardColumn, CardId, DeliveryOutcome, DeliveryPolicy, GateKind,
    MergeOutcome, SessionId, SessionStatus, TurnId, card_branch_name, session_branch_name,
};

use super::{
    decide::EngineCommand,
    gates::declared_gates,
    state::{EngineCard, SessionState},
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
}

/// What the delivery status bar shows for one folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeliveryStatus {
    pub delivered: Vec<CardId>,
    pub undelivered: Vec<CardId>,
    /// Why the undelivered cards wait; `None` when every card is delivered.
    pub waiting: Option<DeliveryWait>,
    /// Some delivered work has not been through a clean Integration pass yet.
    pub unverified_by_integration: bool,
}

/// Whether `trigger` calls for a delivery under the view's timing. A regression card's merge
/// and the `Manual` timing never do.
#[must_use]
pub fn decide_delivery(view: &DeliveryView, trigger: DeliveryTrigger) -> DeliveryDecision {
    let undelivered = view.cards.iter().any(|c| !c.delivered);
    let deliver = match (view.policy, trigger) {
        (DeliveryPolicy::Manual, _) => false,
        (DeliveryPolicy::AfterEachCard, DeliveryTrigger::CardMerged { regression }) => !regression,
        (
            DeliveryPolicy::AfterEachCard | DeliveryPolicy::AfterEachRoundIntegration,
            DeliveryTrigger::RoundIntegrated { clean },
        ) => clean && undelivered,
        (DeliveryPolicy::AfterFinalTurn, DeliveryTrigger::SessionCompleted) => undelivered,
        (_, DeliveryTrigger::TimingChanged) => {
            delivery_status(view).waiting == Some(DeliveryWait::Due)
        }
        (DeliveryPolicy::AfterEachCard, DeliveryTrigger::SessionCompleted)
        | (
            DeliveryPolicy::AfterEachRoundIntegration | DeliveryPolicy::AfterFinalTurn,
            DeliveryTrigger::CardMerged { .. },
        )
        | (DeliveryPolicy::AfterEachRoundIntegration, DeliveryTrigger::SessionCompleted)
        | (DeliveryPolicy::AfterFinalTurn, DeliveryTrigger::RoundIntegrated { .. }) => false,
    };
    if deliver {
        DeliveryDecision::Deliver
    } else {
        DeliveryDecision::Wait
    }
}

/// Why one undelivered card waits under `policy`, before anything blocks it.
fn card_wait(view: &DeliveryView, card: &DeliveryCard) -> DeliveryWait {
    match view.policy {
        DeliveryPolicy::Manual => DeliveryWait::You,
        DeliveryPolicy::AfterFinalTurn if view.completed => DeliveryWait::Due,
        DeliveryPolicy::AfterFinalTurn => DeliveryWait::FinalTurn,
        DeliveryPolicy::AfterEachCard if !card.regression => DeliveryWait::Due,
        DeliveryPolicy::AfterEachCard | DeliveryPolicy::AfterEachRoundIntegration
            if card.verified =>
        {
            DeliveryWait::Due
        }
        DeliveryPolicy::AfterEachCard | DeliveryPolicy::AfterEachRoundIntegration => {
            DeliveryWait::RoundIntegration
        }
    }
}

/// The folder's delivered and undelivered `Done` cards and why the rest waits: a conflict or
/// refusal of the latest delivery first, else `Due` when any card is, else the timing's reason.
#[must_use]
pub fn delivery_status(view: &DeliveryView) -> DeliveryStatus {
    let (delivered, undelivered): (Vec<&DeliveryCard>, Vec<&DeliveryCard>) =
        view.cards.iter().partition(|c| c.delivered);
    let blocked = match &view.last_outcome {
        Some(DeliveryOutcome::Conflict { files }) => Some(DeliveryWait::Conflict {
            files: files.clone(),
        }),
        Some(DeliveryOutcome::Refused { reason, files }) => Some(DeliveryWait::Refused {
            reason: reason.clone(),
            files: files.clone().unwrap_or_default(),
        }),
        Some(DeliveryOutcome::Delivered { .. }) | None => None,
    };
    let waits: Vec<DeliveryWait> = undelivered.iter().map(|c| card_wait(view, c)).collect();
    let timing = waits
        .iter()
        .find(|w| **w == DeliveryWait::Due)
        .or_else(|| waits.first())
        .cloned();
    DeliveryStatus {
        waiting: timing.map(|t| blocked.unwrap_or(t)),
        unverified_by_integration: view.has_integration && delivered.iter().any(|c| !c.verified),
        delivered: delivered.into_iter().map(|c| c.id.clone()).collect(),
        undelivered: undelivered.into_iter().map(|c| c.id.clone()).collect(),
    }
}

/// What follows bringing the target branch into the session branch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BringTargetStep {
    /// The target is in the session branch: the delivery can be tried again.
    DeliverAgain,
    /// A conflict-fix card was added to the Backlog, already selected, for these files.
    /// `reopen` opens the selection gate again when the session had completed.
    FixConflicts {
        files: Vec<String>,
        reopen: Option<EngineCommand>,
    },
}

/// The pure transition after `bring_target_in`: on a conflict, adds the card `card_id` / `code`
/// (made by the driver) to the Backlog, selected, and reopens the selection gate of a
/// completed session on the turn that chose the cards.
#[must_use]
pub fn bring_target_in(
    mut state: SessionState,
    outcome: &MergeOutcome,
    status: SessionStatus,
    card_id: CardId,
    code: String,
) -> (SessionState, BringTargetStep) {
    let files = match outcome {
        MergeOutcome::Conflict { files } => files.clone(),
        MergeOutcome::Merged { .. } | MergeOutcome::NothingToMerge => {
            return (state, BringTargetStep::DeliverAgain);
        }
    };
    // Pushed directly: a card added through `apply` after a selection is left unselected.
    state.cards.push(EngineCard {
        id: card_id,
        code,
        depends_on_codes: Vec::new(),
        column: BoardColumn::Backlog,
        selected: true,
    });
    let reopen = (status == SessionStatus::Completed)
        .then(|| selection_turn(&state))
        .flatten()
        .map(|turn_id| EngineCommand::OpenGate {
            turn_id,
            kind: GateKind::SelectItems,
        });
    (state, BringTargetStep::FixConflicts { files, reopen })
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

    use super::super::decide::tests::{Res, opened, run, sess, turn};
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
        v.cards = vec![c("a", true, false, true)];
        let done = delivery_status(&v);
        assert_eq!(
            (done.waiting, done.unverified_by_integration),
            (None, false)
        );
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
        );
        assert_eq!((same, step), (s.clone(), BringTargetStep::DeliverAgain));
        let conflict = MergeOutcome::Conflict {
            files: vec!["x.rs".to_owned()],
        };
        for (status, reopen) in [
            (SessionStatus::Running, None),
            (
                SessionStatus::Completed,
                Some(EngineCommand::OpenGate {
                    turn_id: TurnId::new("trn_plan"),
                    kind: GateKind::SelectItems,
                }),
            ),
        ] {
            let (next, step) = bring_target_in(
                s.clone(),
                &conflict,
                status,
                CardId::new("crd_fix"),
                "FIX-1".to_owned(),
            );
            let card = next.cards.last().ok_or("no card")?;
            assert_eq!((card.column, card.selected), (BoardColumn::Backlog, true));
            let files = vec!["x.rs".to_owned()];
            assert_eq!(step, BringTargetStep::FixConflicts { files, reopen });
        }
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
}
