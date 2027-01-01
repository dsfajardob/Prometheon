//! Session driver `cards` domain submodule.

use std::collections::{BTreeMap, BTreeSet};

use flow_contracts::{
    Actor, AgentId, BoardColumn, BreakReason, CardExecutionState as Cp, CardId, CardKind,
    CardMoveReason, CardSize, CardWorktree, DeliveryDriver, EventPayload, EventStore,
    FlowEngineBackend, FlowGraph, FlowValue, GateKind, HarnessId, MergeOutcome, NewEvent, NodeId,
    NodeKind, OutputKind, RunDetailsResponse, RunId, RunStatus, Session, SessionCard,
    SessionCommand, SessionEvent, SessionStatus, StepId, StructuredCardDraft, TurnId, TurnStatus,
    UpdateSessionCardRequest, now_utc_ms,
    session_runtime::{CardDependencyEdit, GateDecision},
};
use flow_engine::{
    TurnRoundFlowEngine,
    attention::check_failed,
    session_engine::{
        card_loop::{LoopOutcome, card_loop, left_line_move, loop_outcome, step_writers},
        cards::{
            CardLocked, MoveRefused, Mover, asks_changed, check_delete, check_edit, check_move_for,
            in_work,
        },
        decide::EngineCommand,
        delivery::DeliveryTrigger,
        first_version::guard_card_delete,
        gates::EngineGate,
        integration::{
            FollowUp, IntegrationEnd, MAX_FOLLOW_UPS, follow_up_blocks_duplicate, follow_up_card,
            follow_ups, integration_card, integration_due, integration_end, regression_of,
        },
        lifecycle::is_ended,
        routing::{checks_owners, resolve_fix_card_owner, route_of},
        state::{EngineCard, EngineEvent, SessionState, UnitKey, UnitPhase, read_verdict},
    },
};
use flow_git_cas::delivery::CardBranchDeletion;

use crate::{
    breakpoints_routes::release_run,
    db::WorkspaceDb,
    definitions::ensure_no_secret,
    error::{DaemonError, Spec002ApiError},
    session_estimates,
    sessions_db::{apply_turn_status_transition, make_activity_item_at, next_card_code},
    sessions_routes::{
        CardDraftsApply, apply_card_drafts, card_refused, card_routing,
        load_probed_project_folders, locked_code, update_session_card_once,
    },
    trial_runs::step_value,
};

use super::{
    Along, Answer, Driver, DriverRefusal, Halt, PREREQUISITE_CUT, RETURNED_CUT, ReturnCardOutcome,
    UnitSlot,
    delivery::{DeliveryFolder, card_repos, own_card_branch},
    git_merge::{
        MergeRefusal, clean_card_checkout, conflict_blocked_sentence, conflict_brief,
        conflict_by_hand_sentence, record_folder_commits, remove_clean_card_worktree,
    },
    pass::{EDIT_TRIES, edit_session, edit_session_logged},
    run_lifecycle::{
        ASKS_CHANGED_NOTE, CHANGED_AT_REVIEW, CHANGED_NO_STEP, CHANGED_WHILE_FINISHING,
    },
};

/// How [`Driver::rework_card`] sends a card back to work: its line on the turn (`text`), what
/// its move and its first step's next run say (`brief`), the events logged with the move, the
/// branch heads a person reviewed, and whether the card's one retry after a conflict is spent.
pub(super) struct Rework<'a> {
    pub(super) text: String,
    pub(super) brief: String,
    pub(super) events: Vec<SessionEvent>,
    pub(super) reviewed: &'a [(String, String)],
    pub(super) conflict_retry: bool,
}

impl Driver {
    /// A card every step that covers it approved goes Done (`finished`) only with its work in
    /// the session branch: its `CardMerged` is committed with the move, then the AfterCard
    /// delivery runs. A merge only the user can unblock leaves it in Blocked ("Needs you"), not
    /// Done, not rejected and with no run started; the merge is tried again on the next pass.
    /// One its agent can fix (a conflict, a forbidden file, a locked document) sends the card
    /// back to work once; a second refusal moves it to Blocked without repeating Conflict events
    /// on later passes.
    pub(super) async fn finish_card(&mut self, card_id: &CardId) -> Result<bool, DaemonError> {
        let found = self.state.cards.iter().find(|c| &c.id == card_id);
        let Some((from, kind)) = found.map(|c| (c.column, c.kind)) else {
            return Ok(false);
        };
        if self.clean_integration_card(card_id) {
            Box::pin(self.remove_card_worktrees(card_id)).await?;
            let finished = CardMoveReason::Finished;
            let moved = self.move_card(card_id, finished, Mover::Run, None, None, |_| {});
            return Ok(moved_or_gone(moved.await)? == Some(true));
        }
        let reviewed = if from == BoardColumn::HumanReview && self.card_approved_at_gate(card_id) {
            self.card_branch_heads(card_id).await?
        } else {
            Vec::new()
        };
        // What the card asks changed after its work read it (at its review, say, or between its
        // last run and now): that work does not make it Done, this finish merges none of it, and
        // the card runs again with what it asks now. Edits reach the card through this driver,
        // so none lands between this check and the move.
        if Box::pin(self.asks_changed(card_id)).await? {
            if Box::pin(self.run_card_again(card_id, &reviewed)).await? {
                self.replan = true;
                return Ok(true);
            }
            // No step of its own to run again: it waits for the person, never Done on work
            // that read the old text.
            self.merge_held = true;
            if from != BoardColumn::Blocked {
                let comment =
                    "It waits in Blocked: return it to the Backlog to run it with what it asks now";
                let why = CHANGED_NO_STEP.to_owned();
                let block = self.block_card(
                    card_id,
                    why,
                    Some(comment.to_owned()),
                    Vec::new(),
                    &reviewed,
                );
                Box::pin(block).await?;
            }
            return Ok(false);
        }
        let (refused, merges, merged_pairs) = Box::pin(self.merge_before_done(card_id)).await?;
        if let Some(refusal) = refused {
            let retry_used = (self.session().await?.cards.iter())
                .find(|c| &c.id == card_id)
                .and_then(|c| c.conflict_retry_used)
                == Some(true);
            let is_conflict = !refusal.conflicts.is_empty();
            // A conflict is its builder's to fix only when its CLI can run git: Antigravity's
            // cannot, so the card waits for the person, told so.
            let no_git = match self.card_rerun_slots(card_id).first() {
                Some((_, (turn_id, _))) if is_conflict => {
                    Box::pin(self.writer_without_git(&turn_id.clone())).await
                }
                Some(_) | None => None,
            };
            let may_retry = refusal.agents && !retry_used && no_git.is_none();
            if may_retry
                && Box::pin(self.send_card_back(card_id, &refusal, &merges, &reviewed)).await?
            {
                self.replan = true;
                return Ok(true);
            }
            self.merge_held = true;
            if from == BoardColumn::Blocked {
                for event in self.new_blocked_merge_events(card_id, merges).await? {
                    self.event(event, None).await?;
                }
            } else {
                let comment = match &no_git {
                    Some(cli) => Some(conflict_by_hand_sentence(cli, &refusal.conflicts)),
                    None if is_conflict => Some(conflict_blocked_sentence(&refusal.conflicts)),
                    None => refusal.blocked.clone(),
                };
                Box::pin(self.block_card(card_id, refusal.why, comment, merges, &reviewed)).await?;
            }
            return Ok(false);
        }
        // Recorded with the move below: what a unit's end merged is carried no further.
        self.merged_pairs.remove(card_id);
        let sid = &self.sid;
        let events = (merges.into_iter())
            .map(|e| NewEvent::session(sid.clone(), None, e))
            .collect();
        let along = Along {
            events,
            ..Along::default()
        };
        let finished = CardMoveReason::Finished;
        let moved = self.move_card_with(
            card_id,
            finished,
            Mover::Run,
            None,
            |s| {
                if let Some(card) = s.cards.iter_mut().find(|c| &c.id == card_id) {
                    record_folder_commits(card, &reviewed, &merged_pairs);
                }
            },
            along,
        );
        if moved.await?.is_ok() {
            let merged = DeliveryTrigger::CardMerged {
                regression: kind == CardKind::Regression,
            };
            Box::pin(self.deliver_when_due(&[merged])).await;
        }
        Ok(true)
    }

    /// A person returns the card to the Backlog ([`check_move`] from its stored column, or out
    /// of this round's selection if it has not started yet): each run of it going is cut as a
    /// cancel cuts a run, its attempt recorded as stopped by the return (never retried, holding
    /// nothing), then the card moves with its `CardMoved` and the engine lets go of it for this
    /// round ([`EngineEvent::CardReturned`]). A card chosen by this round's selection gate that
    /// has not started leaves the round with a `CardMoved` from the Backlog to the Backlog
    /// (reason `Returned`) and no column change. Its branch, worktree and commits stay.
    /// Refused, with nothing changed, as the rule refuses.
    pub(super) async fn return_card(
        &mut self,
        card_id: &CardId,
        comment: Option<String>,
        from_chat: bool,
    ) -> Result<Result<ReturnCardOutcome, DriverRefusal>, DaemonError> {
        let session = self.session().await?;
        let card = session.cards.iter().find(|c| &c.id == card_id);
        let card = card.ok_or_else(|| DaemonError::NotFound(format!("Card '{card_id}'")))?;
        let run = (!is_ended(session.status)).then_some(&self.state);
        if from_chat {
            let kind = card.kind.unwrap_or_default();
            let has_live_run = (self.run_ids.iter())
                .any(|(k, r)| k.card_id.as_ref() == Some(card_id) && self.live.contains(r));
            let has_running_work = !is_ended(session.status)
                && (card.column == BoardColumn::InProgress
                    || in_work(&self.state, card_id)
                    || has_live_run
                    || self.starts.iter().any(|st| &st.card_id == card_id));
            if kind != CardKind::Integration && card.column != BoardColumn::Done && has_running_work
            {
                let staged = comment.unwrap_or_default();
                let mut changed = false;
                edit_session(self.store.db(), &self.sid, self.ended, |s| {
                    let Some(c) = s.cards.iter_mut().find(|c| &c.id == card_id) else {
                        return Ok(false);
                    };
                    if c.kind == Some(CardKind::Integration) || c.column == BoardColumn::Done {
                        return Ok(false);
                    }
                    let next = Some(staged.clone());
                    changed = c.pending_chat_return != next;
                    c.pending_chat_return = next;
                    c.updated_at_utc_ms = now_utc_ms();
                    Ok(true)
                })
                .await?;
                if changed {
                    self.event(
                        SessionEvent::CardUpdated {
                            card_id: card_id.clone(),
                            changed_fields: vec!["pending_chat_return".to_owned()],
                            column: None,
                        },
                        None,
                    )
                    .await?;
                }
                return Ok(Ok(ReturnCardOutcome::StagedPendingConfirm));
            }
        }
        if check_edit(card, run) == Err(CardLocked::Chosen) {
            // Logged as a return that leaves the card where it is: a restarted driver and the
            // session's read leave it out of the round from the log.
            let returned = SessionEvent::CardMoved {
                card_id: card_id.clone(),
                from: card.column,
                to: card.column,
                by: Actor::User,
                previous_branch_head: None,
                reason: Some(CardMoveReason::Returned),
                comment,
            };
            self.event(returned, None).await?;
            let card_id = card_id.clone();
            self.apply(EngineEvent::CardReturned { card_id })?;
            return Ok(Ok(ReturnCardOutcome::Returned));
        }
        let returned = CardMoveReason::Returned;
        let kind = card.kind.unwrap_or_default();
        if let Err(refused) = check_move_for(kind, returned, Mover::Person, card.column) {
            return Ok(Err(("card_not_returned", refused.to_string())));
        }
        let cut = Box::pin(self.cut_card_runs(card_id, RETURNED_CUT)).await?;
        // Only a written return lets go of its cut runs; else they end as a cancelled run does.
        let moved = self.move_card(card_id, returned, Mover::Person, comment, None, |_| {});
        if let Err(refused) = moved.await? {
            return Ok(Err(("card_not_returned", refused.to_string())));
        }
        self.returned_runs.extend(cut);
        let card_id = card_id.clone();
        self.apply(EngineEvent::CardReturned { card_id })?;
        Ok(Ok(ReturnCardOutcome::Returned))
    }

    /// Cuts each run of the card going as a cancel cuts a run, its attempt recorded as stopped
    /// with `text` (never retried, holding nothing). Answers the runs cut: added to
    /// `returned_runs`, they let go of the card once they end.
    pub(super) async fn cut_card_runs(
        &mut self,
        card_id: &CardId,
        text: &str,
    ) -> Result<Vec<RunId>, DaemonError> {
        let going: Vec<(UnitKey, RunId)> = (self.run_ids.iter())
            .filter(|(k, run)| k.card_id.as_ref() == Some(card_id) && self.live.contains(*run))
            .map(|(k, run)| (k.clone(), run.clone()))
            .collect();
        let mut cut = Vec::new();
        for (key, run_id) in going {
            let _ = self.runs.cancel_run(&run_id).await;
            self.live.remove(&run_id);
            self.card_runs.remove(&run_id);
            self.save_attempt(&key, Cp::Failed, Some(text.to_owned()), None)
                .await?;
            cut.push(run_id);
        }
        Ok(cut)
    }

    /// A chosen card whose prerequisite can no longer finish
    /// ([`SessionState::prerequisites_lost`]) goes to Blocked (`prerequisite_blocked`, by the
    /// run) with a comment naming the card it waited for. A run of it going is cut first, as a
    /// return cuts one, and the engine lets go of its work this round. Nothing takes it out of
    /// Blocked but a person's return to the Backlog. A card gone from the store moves nothing.
    pub(super) async fn block_waiting(&mut self, card_id: CardId) -> Result<bool, DaemonError> {
        let mut lost = self.state.prerequisites_lost().into_iter();
        let Some((_, code)) = lost.find(|(c, _)| c == &card_id) else {
            return Ok(false);
        };
        let session = self.session().await?;
        let waited = session.cards.iter().find(|c| c.code == code);
        let comment = waiting_comment(&code, waited.map(|w| w.title.as_str()));
        let cut = Box::pin(self.cut_card_runs(&card_id, PREREQUISITE_CUT)).await?;
        if !cut.is_empty() {
            let card_id = card_id.clone();
            self.apply(EngineEvent::CardReturned { card_id })?;
        }
        let reason = CardMoveReason::PrerequisiteBlocked;
        let moved = self.move_card(&card_id, reason, Mover::Run, Some(comment), None, |_| {});
        let moved = moved_or_gone(Box::pin(moved).await)?;
        self.returned_runs.extend(cut);
        Ok(moved == Some(true))
    }

    /// A person's change of a card ([`Self::edit_card`], [`Self::retry_merge`]).
    pub(super) async fn change_card(
        &mut self,
        command: SessionCommand,
    ) -> Result<Answer, DaemonError> {
        let changed = if let SessionCommand::EditCard {
            card_id,
            edit,
            dependency,
        } = &command
        {
            self.edit_card(card_id, edit, dependency.as_ref()).await?
        } else if let SessionCommand::MergeCard { card_id } = &command {
            Box::pin(self.retry_merge(card_id)).await?
        } else {
            let why = format!("{command:?} is not a change of a card");
            return Err(DaemonError::BadRequest(why));
        };
        Ok(Answer::CardChanged(changed))
    }

    /// A person's edit of the card ([`update_session_card_once`]), decided on this driver's
    /// engine state (nothing held once the session ended) and written under the version read:
    /// the run cannot take the card between the check and the write.
    pub(super) async fn edit_card(
        &self,
        card_id: &CardId,
        edit: &UpdateSessionCardRequest,
        dependency: Option<&CardDependencyEdit>,
    ) -> Result<Result<(), Spec002ApiError>, DaemonError> {
        for _ in 0..EDIT_TRIES {
            let session = self.session().await?;
            let before = session.cards.iter().find(|c| &c.id == card_id).cloned();
            let run = (!is_ended(session.status)).then_some(&self.state);
            let (edit, store) = (edit.clone(), &self.store);
            let edited = update_session_card_once(store, session, card_id, edit, dependency, run);
            match edited.await {
                Ok(None) => {}
                Ok(Some(after)) => {
                    if let Some(ev) = card_updated_ev(card_id, before.as_ref(), &after.cards) {
                        self.event(ev, None).await?;
                    }
                    return Ok(Ok(()));
                }
                Err(refused) => return Ok(Err(refused)),
            }
        }
        Err(DaemonError::Internal(format!(
            "Card '{card_id}' was not edited: the session kept changing"
        )))
    }

    /// Tries the merge of a card that a failed merge left in Blocked again, as a pass does
    /// ([`EngineCommand::MoveCard`]): Done once its work is in the session branch, else still
    /// Blocked. Refused when the session has ended, or the card is not Blocked with its last
    /// `CardMoved` in the log a `merge_blocked` one.
    pub(super) async fn retry_merge(
        &mut self,
        card_id: &CardId,
    ) -> Result<Result<(), Spec002ApiError>, DaemonError> {
        let session = self.session().await?;
        let card = session.cards.iter().find(|c| &c.id == card_id);
        let card = card.ok_or_else(|| DaemonError::NotFound(format!("Card '{card_id}'")))?;
        let refused = |why: &str| Ok(Err(card_refused("not_blocked_by_merge", why.to_owned())));
        if is_ended(session.status) {
            return refused("The session has ended; it merges no more cards.");
        }
        let log = self.replay_session_events().await?;
        let last = log.into_iter().rev().find_map(|e| {
            if let EventPayload::Session(SessionEvent::CardMoved {
                card_id: moved,
                reason,
                ..
            }) = e.payload
                && &moved == card_id
            {
                Some(reason)
            } else {
                None
            }
        });
        let merge_blocked = last == Some(Some(CardMoveReason::MergeBlocked));
        if card.column != BoardColumn::Blocked || !merge_blocked {
            return refused("The card is not blocked by a merge; there is no merge to try again.");
        }
        // Trying again runs a failed re-test's command again, and nothing else.
        self.retest_again(card_id);
        let (card_id, to) = (card_id.clone(), BoardColumn::Done);
        Box::pin(self.exec(EngineCommand::MoveCard { card_id, to })).await?;
        Ok(Ok(()))
    }

    /// Whether what the card asks (its brief or acceptance criteria) changed after its last
    /// run read it ([`asks_changed`]), as the session stands now.
    pub(super) async fn asks_changed(&self, card_id: &CardId) -> Result<bool, DaemonError> {
        let session = self.session().await?;
        Ok((session.cards.iter()).any(|c| &c.id == card_id && asks_changed(c)))
    }

    /// Keeps on the card what it asks as the run starting now read it (`asks_read_hash`); no
    /// write when it is what the last run read.
    pub(super) async fn note_asks_read(
        &self,
        card_id: &CardId,
        read: String,
    ) -> Result<(), DaemonError> {
        let session = self.session().await?;
        let known = (session.cards.iter())
            .any(|c| &c.id == card_id && c.asks_read_hash.as_ref() == Some(&read));
        if known {
            return Ok(());
        }
        self.edit(|s| {
            if let Some(card) = s.cards.iter_mut().find(|c| &c.id == card_id) {
                card.asks_read_hash = Some(read.clone());
            }
        })
        .await
    }

    /// When the run of `key` that ended was cut by a return to the Backlog: the review gates
    /// and holds it waited at go with it, and nothing else is recorded. `false` for any other
    /// run.
    pub(super) async fn let_go(&mut self, key: &UnitKey) -> Result<bool, DaemonError> {
        let Some(run_id) = self.run_ids.get(key).cloned() else {
            return Ok(false);
        };
        if !self.returned_runs.remove(&run_id) {
            return Ok(false);
        }
        let _ = self.runs.attempt_end(&run_id).await;
        release_run(&self.held, self.store.db(), &self.sid, &run_id).await;
        self.close_run_gates(key).await?;
        self.sync_node_gates().await?;
        self.repairing.remove(key);
        self.branches.remove(key);
        self.folder_branches.remove(key);
        Ok(true)
    }

    /// Whether the card runs now or is about to: a run of it is going, or its unit of this
    /// round has not ended.
    pub(super) fn card_busy(&self, card_id: &CardId) -> bool {
        let live = (self.run_ids.iter())
            .any(|(k, run)| k.card_id.as_ref() == Some(card_id) && self.live.contains(run));
        live || (self.state.units.iter()).any(|((_, card), unit)| {
            card.as_ref() == Some(card_id)
                && unit.round == self.state.round
                && !matches!(unit.phase, UnitPhase::Succeeded | UnitPhase::Failed)
        })
    }

    /// Deletes the card from the board with its own worktree and its own branch in every Git
    /// folder of the session, once everything is checked: refused (with its code) while the
    /// card runs or is about to, while its branch holds commits not in the session or its
    /// checkout holds uncommitted changes unless `confirm` says the user accepts losing them,
    /// when its branch moved since it was counted, or when Git lists its checkout at a folder
    /// that is gone and cannot forget it.
    pub(super) async fn delete_card(
        &mut self,
        card_id: &CardId,
        confirm: bool,
    ) -> Result<Result<(), DriverRefusal>, DaemonError> {
        let session = self.session().await?;
        let Some(card) = session.cards.iter().find(|c| &c.id == card_id).cloned() else {
            return Err(DaemonError::NotFound(format!(
                "Card '{card_id}' not found in session '{}'",
                self.sid
            )));
        };
        let code = card.code.as_str();
        if self.card_busy(card_id) {
            let why = format!(
                "Card {code} is running in a step; return it to the Backlog before deleting it"
            );
            return Ok(Err(("card_running", why)));
        }
        let run = (!is_ended(session.status)).then_some(&self.state);
        if let Err(locked) = check_delete(&card, &session.cards, run) {
            return Ok(Err((locked_code(&locked), locked.to_string())));
        }
        let delivery = self.runs.delivery_driver();
        // (repo, the card's checkout there, whether it exists, the branch head counted)
        let mut found = Vec::new();
        let (mut commits, mut dirty) = (0_u32, false);
        if let Some(branch) = own_card_branch(&self.sid, &card) {
            let card_ref = format!("refs/heads/{branch}");
            for r in card_repos(&self.store, &session).await? {
                let bases: Vec<&str> = r.bases.iter().map(String::as_str).collect();
                let counted = delivery.card_commits(&r.repo, &branch, &bases).await?;
                commits = commits.saturating_add(counted.as_ref().map_or(0, |c| c.1));
                let dest = (self.store.paths()).card_worktree(&self.sid, &r.folder_id, card_id);
                let wt = match &dest {
                    Some(dest) => tokio::fs::canonicalize(dest).await.ok(),
                    None => None,
                };
                if let Some(wt) = &wt {
                    let clean = clean_card_checkout(&r.repo, wt, &card_ref).await;
                    dirty |= !clean.map_err(DaemonError::Unprocessable)?;
                }
                found.push((r.repo, dest, wt, counted.map(|c| c.0)));
            }
            if let Err(refusal) = guard_card_delete(commits, confirm) {
                return Ok(Err(("card_has_commits", format!("Card {code}: {refusal}"))));
            }
            if dirty && !confirm {
                let why = format!(
                    "Card {code}'s checkout has uncommitted changes; confirm to delete them"
                );
                return Ok(Err(("uncommitted_changes_would_be_lost", why)));
            }
            for (repo, dest, wt, head) in found {
                if let Some(wt) = wt {
                    let clean = clean_card_checkout(&repo, &wt, &card_ref).await;
                    if clean.map_err(DaemonError::Unprocessable)? {
                        let removed = remove_clean_card_worktree(&delivery, &repo, &wt, &branch);
                        removed.await.map_err(DaemonError::Unprocessable)?;
                    } else {
                        // Confirmed: forced only once it is proven this card's own checkout.
                        let checkout = CardWorktree {
                            path: wt,
                            branch: branch.clone(),
                        };
                        delivery.remove_card_worktree(&repo, &checkout).await?;
                    }
                } else if let Some(dest) = dest
                    && let Err(err) = delivery
                        .forget_missing_worktree(&repo, &dest, &branch)
                        .await
                {
                    let why = format!(
                        "Git still lists Card {code}'s checkout at {}, a folder that is gone, \
                         and could not forget it: {err}",
                        dest.display()
                    );
                    return Ok(Err(("worktree_missing_but_registered", why)));
                }
                let Some(head) = head else {
                    continue;
                };
                let deleted = delivery.delete_card_branch(&repo, &branch, &head).await?;
                if deleted == CardBranchDeletion::Moved {
                    let why = format!(
                        "Card {code}'s branch {branch} moved since it was counted; look again \
                         before deleting it"
                    );
                    return Ok(Err(("card_branch_moved", why)));
                }
            }
        }
        // No card waits for it ([`check_delete`]), on the board as this write reads it too: a
        // card added meanwhile that waits for it keeps it.
        let mut waited_for = None;
        self.try_edit(|s| {
            let card = s.cards.iter().find(|c| &c.id == card_id);
            waited_for = card.and_then(|c| match check_delete(c, &s.cards, None) {
                Err(locked @ CardLocked::DependedOn(_)) => Some(locked),
                Ok(())
                | Err(CardLocked::NotInBacklog(_) | CardLocked::Working | CardLocked::Chosen) => {
                    None
                }
            });
            if waited_for.is_none() {
                remove_cards(s, &[card_id]);
            }
            Ok(waited_for.is_none())
        })
        .await?;
        if let Some(locked) = waited_for {
            return Ok(Err((locked_code(&locked), locked.to_string())));
        }
        let code = card.code.clone();
        self.state.cards.retain(|c| &c.id != card_id);
        (self.state.units).retain(|(_, card), _| card.as_ref() != Some(card_id));
        self.event(
            SessionEvent::CardDeleted {
                card_id: card_id.clone(),
                code,
            },
            None,
        )
        .await?;
        Ok(Ok(()))
    }

    /// A per-card unit's attempt failed for good: its card goes to Blocked (`failed`) with one
    /// plain sentence on what happened: `said` when its check gave one in plain words, else how
    /// its run `ended` (`None`: it ended as no run). The engine's own words stay in the
    /// attempt's error.
    pub(super) async fn card_failed(
        &mut self,
        key: &UnitKey,
        ran: Option<RunStatus>,
        saved: bool,
        said: Option<&str>,
    ) -> Result<(), DaemonError> {
        let Some(card_id) = key.card_id.as_ref() else {
            return Ok(());
        };
        let step_id = &self.step_ref(&key.turn_id)?.id;
        let session = self.session().await?;
        let card = session.cards.iter().find(|c| &c.id == card_id);
        let unrouted = card.is_some_and(|c| {
            let (tag, folder) = (c.owner_tag.as_deref(), c.folder_id.as_deref());
            checks_owners(&self.graph, step_id)
                && route_of(&self.graph, step_id, tag, folder).is_empty()
        });
        // Its own reason when the check gave one in plain words, else how its run ended.
        let why = said.unwrap_or_else(|| failed_sentence(unrouted, ran, saved));
        let (failed, why) = (CardMoveReason::Failed, Some(why.to_owned()));
        let moved = self.move_card(card_id, failed, Mover::Run, why, None, |_| {});
        // A card already Blocked or Done stays (the refusal is logged by `move_card`), and one
        // removed from the store meanwhile has nothing to move.
        moved_or_gone(moved.await).map(drop)
    }

    /// A per-card unit succeeded: when its step ends the card's per-card line, the card's move
    /// ([`left_line_move`], asked once the unit's check and verdict are folded) with what its
    /// step's loop `ended` as written on the card in the same store write ([`loop_fields`]);
    /// with no move (or a refused one) those fields alone. A step with no loop changes no field,
    /// so the rounds an earlier step counted stay. A card no longer in the store moves nothing.
    pub(super) async fn end_card_loop(
        &mut self,
        key: &UnitKey,
        ended: Option<(u32, LoopOutcome)>,
    ) -> Result<(), DaemonError> {
        let Some(card_id) = key.card_id.as_ref() else {
            return Ok(());
        };
        let last = self.state.card_line().last().map(|t| &t.turn_id);
        let reason = (last == Some(&key.turn_id))
            .then(|| left_line_move(&self.state, card_id))
            .flatten();
        let comment = match &ended {
            Some((limit, LoopOutcome::NotPassed { reason, .. })) => {
                Some(not_passed_note(*limit, reason.as_ref()))
            }
            Some((_, LoopOutcome::Approved { .. } | LoopOutcome::NoChecker)) | None => None,
        };
        let fields = |s: &mut Session| {
            if let Some((_, outcome)) = &ended
                && let Some(c) = s.cards.iter_mut().find(|c| &c.id == card_id)
            {
                loop_fields(c, outcome);
            }
        };
        let refused = match reason {
            Some(reason) => {
                let moved = self.move_card(card_id, reason, Mover::Run, comment, None, fields);
                moved_or_gone(Box::pin(moved).await)? == Some(false)
            }
            None => true,
        };
        if refused && ended.is_some() {
            self.edit(fields).await?;
        }
        Ok(())
    }

    /// The per-card units of this round that ran `card_id` and succeeded (an integration
    /// card's integration unit among them), by their step's order: the ones a send back to
    /// work runs again, the first of them told why.
    fn card_rerun_slots(&self, card_id: &CardId) -> Vec<(u32, UnitSlot)> {
        let round = self.state.round;
        let mut slots: Vec<(u32, UnitSlot)> = (self.state.units.iter())
            .filter(|((t, c), u)| {
                let matches_card = c.as_ref() == Some(card_id)
                    || (c.is_none() && self.integration_card_id(t).as_ref() == Some(card_id));
                matches_card && u.round == round && u.phase == UnitPhase::Succeeded
            })
            .filter_map(|((t, c), _)| {
                let turn = self
                    .state
                    .turn(t)
                    .filter(|p| p.per_card() || self.state.is_integration_turn(p))?;
                Some((turn.step.order_index, (t.clone(), c.clone())))
            })
            .collect();
        slots.sort();
        slots
    }

    /// The name of a CLI one of the writers of `turn_id`'s step runs on that cannot run git
    /// (`CliHarnessBackend::commits_own_work`), as the session's layers set it: such a writer
    /// can never bring another branch in. `None` when every writer can, or when it cannot be
    /// read.
    pub(super) async fn writer_without_git(&mut self, turn_id: &TurnId) -> Option<String> {
        let step = self.state.turn(turn_id).map(|t| t.step.id.clone())?;
        let writers = step_writers(&self.graph, &step);
        let clis = Box::pin(self.node_clis()).await.ok()?;
        let registry = self.runs.harnesses();
        (writers.iter().filter_map(|n| clis.get(n))).find_map(|(_, harness, _)| {
            let backend = registry.get(harness).filter(|b| !b.commits_own_work())?;
            Some(backend.display_name().to_owned())
        })
    }

    /// Sends an approved card whose work its agent must fix back to work: in one store write
    /// moves it to In progress (`sent_back_to_fix`) with the rework reason as its comment,
    /// marks `conflict_retry_used`, reopens its per-card turns, and commits the merge events.
    /// Spends the round's card-gate approval in engine state (so a new card gate opens once its
    /// steps pass again, while the stored gate decision stays closed) and gives the rework
    /// reason to its builder through `feedback` (or `merge_repairs` without a card gate).
    /// `false` when it has no per-card unit to rerun.
    pub(super) async fn send_card_back(
        &mut self,
        card_id: &CardId,
        refusal: &MergeRefusal,
        merges: &[SessionEvent],
        reviewed: &[(String, String)],
    ) -> Result<bool, DaemonError> {
        let text = format!(
            "{}. Its agent is asked to fix that: the card runs again",
            refusal.why
        );
        let brief = match &refusal.brief {
            Some(brief) => brief.clone(),
            None if refusal.conflicts.is_empty() => text.clone(),
            None => conflict_brief(&refusal.conflicts, &refusal.landed),
        };
        let rework = Rework {
            text,
            brief,
            events: merges.to_vec(),
            reviewed,
            conflict_retry: true,
        };
        Box::pin(self.rework_card(card_id, rework)).await
    }

    /// Sends a card whose work read what it asks before it changed back to work instead of
    /// Done, as a merge its agent can fix does ([`Self::send_card_back`]): the card, its turn
    /// and its `CardRunsAgain` say why (and, in a finishing session, that it runs only once the
    /// session is reopened), and its first step's next run is told to read what it asks again.
    /// Its one retry after a conflict stays unused. `false` when it has no per-card unit to run
    /// again.
    pub(super) async fn run_card_again(
        &mut self,
        card_id: &CardId,
        reviewed: &[(String, String)],
    ) -> Result<bool, DaemonError> {
        let reason = if self.finishing_now().await? {
            CHANGED_WHILE_FINISHING
        } else {
            CHANGED_AT_REVIEW
        };
        let again = SessionEvent::CardRunsAgain {
            card_id: card_id.clone(),
            reason: reason.to_owned(),
            note: ASKS_CHANGED_NOTE.to_owned(),
        };
        let rework = Rework {
            text: reason.to_owned(),
            brief: ASKS_CHANGED_NOTE.to_owned(),
            events: vec![again],
            reviewed,
            conflict_retry: false,
        };
        Box::pin(self.rework_card(card_id, rework)).await
    }

    /// Whether the person asked the session to finish: nothing new starts, so a card sent back
    /// to work now runs only once the session is reopened.
    pub(super) async fn finishing_now(&mut self) -> Result<bool, DaemonError> {
        let session = self.session().await?;
        Ok(self.halt(&session) == Some(Halt::Finishing))
    }

    /// Whether `slot` is the first step of the card's work this round: no per-card step of
    /// the card ran before it (a check after its build is not).
    pub(super) fn is_card_first_slot(&self, card_id: &CardId, slot: &UnitSlot) -> bool {
        let Some(order) = self.state.turn(&slot.0).map(|t| t.step.order_index) else {
            return true;
        };
        let round = self.state.round;
        !(self.state.units.iter()).any(|((t, c), u)| {
            c.as_ref() == Some(card_id)
                && u.round == round
                && self
                    .state
                    .turn(t)
                    .is_some_and(|p| p.per_card() && p.step.order_index < order)
        })
    }

    /// The send back to work of [`Self::send_card_back`], [`Self::run_card_again`] and a later
    /// step's run whose card changed (`run_unit_again`).
    pub(super) async fn rework_card(
        &mut self,
        card_id: &CardId,
        rework: Rework<'_>,
    ) -> Result<bool, DaemonError> {
        let Rework {
            text,
            brief,
            events,
            reviewed,
            conflict_retry,
        } = rework;
        let round = self.state.round;
        let slots = self.card_rerun_slots(card_id);
        let Some((_, first)) = slots.first().cloned() else {
            return Ok(false);
        };
        let reopened: BTreeSet<TurnId> = slots.iter().map(|(_, (t, _))| t.clone()).collect();
        let sid = &self.sid;
        let logged = !events.is_empty();
        let along = Along {
            events: (events.into_iter())
                .map(|e| NewEvent::session(sid.clone(), None, e))
                .collect(),
            ..Along::default()
        };
        let update = |s: &mut Session| {
            let now = now_utc_ms();
            if let Some(card) = s.cards.iter_mut().find(|c| &c.id == card_id) {
                if conflict_retry {
                    card.conflict_retry_used = Some(true);
                }
                record_folder_commits(card, reviewed, &[]);
            }
            for turn_id in &reopened {
                if let Some(t) = s.turns.iter_mut().find(|t| &t.id == turn_id) {
                    if t.status == TurnStatus::Done {
                        apply_turn_status_transition(t, TurnStatus::Pending, now);
                    }
                    if turn_id == &first.0 {
                        t.activity.push(make_activity_item_at(
                            flow_contracts::ActivityLevel::HeldUp,
                            text.clone(),
                            now,
                        ));
                    }
                }
            }
        };
        let back = CardMoveReason::SentBackToFix;
        let moved = self
            .move_card_with(
                card_id,
                back,
                Mover::Run,
                Some(brief.clone()),
                update,
                along,
            )
            .await?;
        if moved.is_err() && !logged {
            self.edit(update).await?;
        }
        for turn_id in &reopened {
            self.state.completed.remove(turn_id);
        }
        let mut spent_gate = false;
        for g in &mut self.state.gates {
            if g.round == round
                && g.gate.kind == GateKind::ApproveCard
                && g.gate.card_id.as_ref() == Some(card_id)
                && g.decision == Some(GateDecision::Approve)
            {
                g.decision = Some(GateDecision::SendBack {
                    note: brief.clone(),
                });
                spent_gate = true;
            }
        }
        if !spent_gate {
            self.merge_repairs.insert(first.clone(), brief);
        }
        for (_, slot) in slots {
            self.next_attempt(slot).await?;
        }
        Ok(true)
    }

    /// Moves a card whose merge waits for the user to Blocked (a "Needs you" item), with its
    /// merge events and a note on its turn in one store write.
    pub(super) async fn block_card(
        &mut self,
        card_id: &CardId,
        why: String,
        comment: Option<String>,
        events: Vec<SessionEvent>,
        reviewed: &[(String, String)],
    ) -> Result<(), DaemonError> {
        let session = self.store.db().get_session(&self.sid, None).await?;
        let turn_id = session.and_then(|s| self.card_turn(card_id, &s));
        let text = match &comment {
            Some(sentence) => format!("{why}. {sentence}"),
            None => format!(
                "{why}. The card waits in Blocked until that is fixed; its merge is tried again \
                 when the session goes on"
            ),
        };
        let comment = Some(comment.unwrap_or(why));
        let sid = &self.sid;
        let along = Along {
            events: (events.into_iter())
                .map(|e| NewEvent::session(sid.clone(), None, e))
                .collect(),
            ..Along::default()
        };
        let blocked = CardMoveReason::MergeBlocked;
        let moved = self.move_card_with(
            card_id,
            blocked,
            Mover::Run,
            comment,
            |s| {
                if let Some(card) = s.cards.iter_mut().find(|c| &c.id == card_id) {
                    record_folder_commits(card, reviewed, &[]);
                }
                let turn = s.turns.iter_mut().find(|t| Some(&t.id) == turn_id.as_ref());
                if let Some(t) = turn {
                    t.activity.push(make_activity_item_at(
                        flow_contracts::ActivityLevel::HeldUp,
                        text.clone(),
                        now_utc_ms(),
                    ));
                }
            },
            along,
        );
        let _ = moved.await?;
        Ok(())
    }

    /// The merge events of a card already in Blocked that were not already logged since it last
    /// entered Blocked: a pass finding the same conflict again writes nothing.
    pub(super) async fn new_blocked_merge_events(
        &self,
        card_id: &CardId,
        merges: Vec<SessionEvent>,
    ) -> Result<Vec<SessionEvent>, DaemonError> {
        if merges.is_empty() {
            return Ok(Vec::new());
        }
        let log = self.replay_session_events().await?;
        let mut seen = Vec::new();
        for stored in log.into_iter().rev() {
            let EventPayload::Session(event) = stored.payload else {
                continue;
            };
            if let SessionEvent::CardMoved {
                card_id: moved,
                to: BoardColumn::Blocked,
                ..
            } = &event
                && moved == card_id
            {
                break;
            }
            if let SessionEvent::CardMerged {
                card_id: merged,
                outcome,
            } = event
                && &merged == card_id
            {
                seen.push(outcome);
            }
        }
        Ok(merges
            .into_iter()
            .filter(|e| {
                if let SessionEvent::CardMerged {
                    card_id: merged,
                    outcome: outcome @ MergeOutcome::Conflict { .. },
                } = e
                    && merged == card_id
                {
                    !seen.contains(outcome)
                } else {
                    true
                }
            })
            .collect())
    }

    /// The turn of the card's latest work (its notes go there), else the session's first.
    pub(super) fn card_turn(&self, card_id: &CardId, session: &Session) -> Option<TurnId> {
        let units = self.state.units.iter();
        let latest = units
            .filter(|((t, c), _)| {
                c.as_ref() == Some(card_id)
                    || (c.is_none() && self.integration_card_id(t).as_ref() == Some(card_id))
            })
            .max_by_key(|(_, u)| u.seq)
            .map(|((t, _), _)| t.clone());
        latest.or_else(|| session.turns.first().map(|t| t.id.clone()))
    }

    /// Work on cards done again (sent back or retried): their earlier QA result and its
    /// not-passed flag no longer stand, so YOLO neither approves nor holds them on it.
    pub(super) async fn clear_qa(&self, key: &UnitKey) -> Result<(), DaemonError> {
        let redone: Vec<CardId> = if let Some(card_id) = self.unit_card_id(key) {
            vec![card_id]
        } else {
            let turn = self.state.turn(&key.turn_id);
            let covered = |c: &&EngineCard| turn.is_some_and(|t| self.state.covered(t, &c.id));
            (self.state.cards.iter().filter(covered))
                .map(|c| c.id.clone())
                .collect()
        };
        self.try_edit(|s| {
            let stale = s.cards.iter_mut().filter(|c| {
                redone.contains(&c.id) && (c.qa_passed.is_some() || c.qa_not_passed_flag.is_some())
            });
            let mut any = false;
            for c in stale {
                (c.qa_passed, c.qa_not_passed_flag) = (None, None);
                any = true;
            }
            Ok(any)
        })
        .await
    }

    /// Puts the cards a Cards step delivered on the board the way a card sync does; the
    /// per-card steps after it then run over them.
    ///
    /// On a board that already holds cards a new card must name its size. The plan must fit
    /// the appetite: past it, the first attempt is refused and a later one puts the cards past
    /// the limit off for later (SIZE-02).
    pub(super) async fn put_cards_on_board(
        &self,
        turn_id: &TurnId,
        drafts: Vec<StructuredCardDraft>,
        attempt: u32,
    ) -> Result<(), String> {
        let db = self.store.db();
        let session = db.get_session(&self.sid, None).await.ok().flatten();
        let project = session.as_ref().and_then(|s| s.project_id.clone());
        let now = now_utc_ms();
        let folders = load_probed_project_folders(&self.store, project.as_ref(), now).await;
        let folders = folders.map_err(|e| e.0.detail)?;
        // Codes of deleted cards are never issued again (read once; it only grows).
        let issued = db.card_code_high(&self.sid).await;
        let issued = issued.map_err(|e| e.to_string())?;
        let history = Box::pin(session_estimates::load_history(db.pool())).await;
        let history = history.unwrap_or_else(|err| {
            tracing::warn!(session = %self.sid, error = %err, "estimate history not read");
            Vec::new()
        });
        let root = &self.store.paths().workspace_root;
        // Each agent on the CLI and model the session's layers give its node, as runs start.
        let agents = match &session {
            Some(s) => Box::pin(self.runs.session_agent_clis_and_bindings(root, s)).await,
            None => Box::pin(self.runs.agent_clis_and_bindings(root)).await,
        };
        let (clis, bindings) = agents.ok().unwrap_or_default();
        let registry = self.runs.harnesses();
        let estimator = crate::appetite_planning::Estimator {
            history: &history,
            agents: (&clis, &bindings),
            registry,
        };
        let (mut refused, mut note, mut card_evs) = (None, None, Vec::new());
        let edited = self
            .try_edit(|s| {
                (refused, note) = (None, None);
                card_evs.clear();
                let Some(idx) = s.turns.iter().position(|t| &t.id == turn_id) else {
                    return Ok(false);
                };
                refused =
                    flow_engine::session_engine::appetite_plan::missing_sizes(&s.cards, &drafts);
                if refused.is_some() {
                    return Ok(false);
                }
                let before = s.cards.clone();
                let put = apply_card_drafts(
                    s,
                    idx,
                    drafts.clone(),
                    &CardDraftsApply {
                        author_name: "Agent",
                        linked_folders: &folders,
                        now,
                        issued,
                        run: Some(&self.state),
                    },
                );
                refused = put.err().map(|e| e.0.detail);
                if refused.is_none() {
                    match crate::appetite_planning::fit_plan(s, &estimator, attempt) {
                        Ok(said) => {
                            note = said;
                            card_evs = plan_card_evs(turn_id, &before, &s.cards);
                        }
                        Err(why) => refused = Some(why),
                    }
                }
                Ok(refused.is_none())
            })
            .await;
        edited.map_err(|e| e.to_string())?;
        if refused.is_none() {
            for ev in card_evs {
                let r = self.scoped((None, Some(turn_id), None), ev).await;
                r.map_err(|e| e.to_string())?;
            }
            if let Some(text) = note {
                Box::pin(self.note(flow_contracts::ActivityLevel::Warning, text)).await;
            }
            Box::pin(self.refresh_estimate()).await;
        }
        refused.map_or(Ok(()), Err)
    }

    /// Brings the engine's column of a known card in line with `stored`, the store's. A card
    /// put back on the Backlog after a take-back stays Done in the engine until the next round
    /// starts ([`Self::pick_up_requeued`]).
    pub(super) fn align_card(
        &mut self,
        card_id: &CardId,
        stored: BoardColumn,
    ) -> Result<(), DaemonError> {
        let known = self.state.cards.iter().find(|c| &c.id == card_id);
        let Some(known) = known.map(|c| c.column) else {
            return Ok(());
        };
        let requeued = known == BoardColumn::Done && stored == BoardColumn::Backlog;
        if known == stored || requeued {
            return Ok(());
        }
        let (card_id, to) = (card_id.clone(), stored);
        self.apply(EngineEvent::CardMoved { card_id, to })
    }

    /// The one path that moves a card. On the session as stored it asks the pure rule
    /// ([`check_move`]) with the card's stored column, sets the new column and when the card
    /// entered it, applies `also` (what else the move changes) and writes the session with its
    /// `CardMoved` in one transaction under the version read (a write that lost the race reads
    /// and decides again). Only then does the engine follow the store, and the event is
    /// broadcast after the commit. A refused move writes nothing and only brings the engine in
    /// line with the stored column. Answers the column the card left, or the refusal. The return
    /// route of a session with no flow (`return_session_card`) repeats this body: the two change
    /// together.
    pub(super) async fn move_card(
        &mut self,
        card_id: &CardId,
        reason: CardMoveReason,
        by: Mover,
        comment: Option<String>,
        previous_branch_head: Option<String>,
        also: impl FnMut(&mut Session),
    ) -> Result<Result<BoardColumn, MoveRefused>, DaemonError> {
        let along = Along {
            previous_branch_head,
            ..Along::default()
        };
        Box::pin(self.move_card_with(card_id, reason, by, comment, also, along)).await
    }

    /// [`Self::move_card`] that writes `along` in the same transaction: its events after the
    /// `CardMoved` and the gate it opens. With events or a gate, `also`, the events and the
    /// gate are written whether or not the card moves (and when it is gone from the store).
    pub(super) async fn move_card_with(
        &mut self,
        card_id: &CardId,
        reason: CardMoveReason,
        by: Mover,
        comment: Option<String>,
        mut also: impl FnMut(&mut Session),
        along: Along<'_>,
    ) -> Result<Result<BoardColumn, MoveRefused>, DaemonError> {
        let actor = match by {
            Mover::Run => Actor::System,
            Mover::Person => Actor::User,
        };
        // The driver's note for the card goes with its next move of the run that says nothing.
        let note = match by {
            Mover::Run => self.card_notes.get(card_id).cloned(),
            Mover::Person => None,
        };
        let comment = comment.or(note);
        let (sid, mut outcome) = (&self.sid, None);
        let anyway = along.gate.is_some() || !along.events.is_empty();
        let freed = Box::pin(self.turns_only_its_review_held(card_id)).await?;
        let written = edit_session_logged(
            self.store.db(),
            &self.sid,
            self.ended,
            Some(&self.blocked),
            (!self.finished, along.gate),
            |s| {
                let card = s.cards.iter_mut().find(|c| &c.id == card_id);
                let Some(card) = card else {
                    outcome = None;
                    if anyway {
                        also(s);
                    }
                    return Ok(anyway.then(|| along.events.clone()));
                };
                let from = card.column;
                let kind = card.kind.unwrap_or_default();
                // A requeue holds only for a card whose delivery is still marked taken back.
                let unmarked =
                    reason == CardMoveReason::Requeued && card.taken_back_delivery_id.is_none();
                let moved = if unmarked {
                    Err(MoveRefused::WrongColumn { reason, from })
                } else {
                    check_move_for(kind, reason, by, from)
                };
                outcome = Some((from, moved));
                let Ok(to) = moved else {
                    if anyway {
                        also(s);
                    }
                    return Ok(anyway.then(|| along.events.clone()));
                };
                let now = now_utc_ms();
                (card.column, card.column_entered_at_utc_ms) = (to, Some(now));
                if matches!(to, BoardColumn::Backlog | BoardColumn::Done) {
                    card.pending_chat_return = None;
                }
                card.updated_at_utc_ms = now;
                also(s);
                // Out of Human review: a turn its review gate alone held waits no more (no
                // "requires human review" while no gate is open). A paused session's waits, and
                // so does an ended one's: nothing will run it.
                if from == BoardColumn::HumanReview && to != BoardColumn::HumanReview {
                    let ended = matches!(
                        s.status,
                        SessionStatus::Completed
                            | SessionStatus::Stopped
                            | SessionStatus::StoppedAtLimit
                            | SessionStatus::Cancelled
                            | SessionStatus::Failed
                    );
                    let driving =
                        s.pause_reason.is_none() && s.status != SessionStatus::Pausing && !ended;
                    let back = if driving {
                        TurnStatus::Running
                    } else {
                        TurnStatus::Pending
                    };
                    let waiting = s.turns.iter_mut().filter(|t| {
                        freed.contains(&t.id)
                            && t.status == TurnStatus::WaitingForYou
                            && check_failed(t).is_none()
                    });
                    waiting.for_each(|t| apply_turn_status_transition(t, back, now));
                }
                let event = SessionEvent::CardMoved {
                    card_id: card_id.clone(),
                    from,
                    to,
                    by: actor.clone(),
                    previous_branch_head: along.previous_branch_head.clone(),
                    reason: Some(reason),
                    comment: comment.clone(),
                };
                let moved = NewEvent::session(sid.clone(), None, event);
                Ok(Some([vec![moved], along.events.clone()].concat()))
            },
        );
        written.await?;
        let Some((from, moved)) = outcome else {
            return Err(DaemonError::NotFound(format!("Card '{card_id}'")));
        };
        self.align_card(card_id, moved.unwrap_or(from))?;
        if moved.is_ok() && by == Mover::Run {
            self.card_notes.remove(card_id);
        }
        match moved {
            // Boxed: the driver's futures stay as small as before.
            Ok(_) => {
                Box::pin(self.refresh_estimate()).await;
                Box::pin(self.sync_turn_progress()).await?;
            }
            Err(refused) => {
                tracing::info!(session = %self.sid, card = %card_id, %refused, "card not moved");
            }
        }
        Ok(moved.map(|_| from))
    }

    /// The turns whose review gate of `card_id` was all that held them: no other gate of
    /// theirs waits for a decision, and no question or picture request of theirs for an answer.
    async fn turns_only_its_review_held(
        &self,
        card_id: &CardId,
    ) -> Result<BTreeSet<TurnId>, DaemonError> {
        let of_card = |g: &&EngineGate| {
            g.gate.kind == GateKind::ApproveCard && g.gate.card_id.as_ref() == Some(card_id)
        };
        let held: BTreeSet<&TurnId> = (self.state.gates.iter())
            .filter(of_card)
            .filter_map(|g| g.gate.turn_id.as_ref())
            .collect();
        if held.is_empty() {
            return Ok(BTreeSet::new());
        }
        let open: BTreeSet<&TurnId> = (self.state.gates.iter())
            .filter(|g| g.decision.is_none() && !of_card(g) && !self.gone.contains(&g.gate.gate_id))
            .filter_map(|g| g.gate.turn_id.as_ref())
            .collect();
        let db = self.store.db();
        let asked = db.list_pending_questions(Some(&self.sid)).await?;
        let pictures = db.list_pending_picture_requests(Some(&self.sid)).await?;
        let waits = |t: &TurnId| {
            open.contains(t)
                || asked.iter().any(|q| &q.turn_id == t)
                || pictures.iter().any(|p| &p.turn_id == t)
        };
        Ok(held.into_iter().filter(|t| !waits(t)).cloned().collect())
    }

    pub(super) async fn ensure_integration_card(
        &mut self,
        turn_id: &TurnId,
        round: u32,
    ) -> Result<(), DaemonError> {
        let linked_id = self.state.integration_cards.get(&round).cloned();
        let is_round_int = |c: &SessionCard| {
            c.round == round
                && (c.kind == Some(CardKind::Integration) || Some(&c.id) == linked_id.as_ref())
        };
        let session = self.session().await?;
        if let Some(existing) = session.cards.iter().find(|c| is_round_int(c)).cloned() {
            if !self.state.cards.iter().any(|c| c.id == existing.id) {
                self.apply(EngineEvent::CardAdded {
                    card: engine_card(&existing),
                })?;
            }
            if self.state.integration_cards.get(&round) != Some(&existing.id) {
                self.apply(EngineEvent::IntegrationCardLinked {
                    round,
                    card_id: existing.id,
                })?;
            }
            return Ok(());
        }
        let related = integration_due(&self.state).unwrap_or_default();
        let step = self.step(turn_id)?;
        let limit = card_loop(&self.graph, &step.id).map_or(1, |l| l.max_iterations);
        let issued = self.store.db().card_code_high(&self.sid).await?;
        let (mut chosen, mut added) = (None, false);
        edit_session_logged(
            self.store.db(),
            &self.sid,
            self.ended,
            Some(&self.blocked),
            (!self.finished, None),
            |s| {
                if let Some(existing) = s.cards.iter().find(|c| is_round_int(c)).cloned() {
                    chosen = Some(existing);
                    added = false;
                    return Ok(None);
                }
                let code = next_card_code(&s.id, &s.cards, issued);
                let card = integration_card(
                    s.id.clone(),
                    round,
                    code.clone(),
                    related.clone(),
                    limit,
                    now_utc_ms(),
                );
                let created = SessionEvent::CardCreated {
                    card_id: card.id.clone(),
                    turn_id: turn_id.clone(),
                    code,
                    draft: card_draft(&card),
                };
                let int_added = SessionEvent::IntegrationCardAdded {
                    card_id: card.id.clone(),
                    round,
                    related_card_ids: related.clone(),
                };
                let events = [created, int_added]
                    .into_iter()
                    .map(|e| NewEvent::session(s.id.clone(), None, e))
                    .collect();
                s.cards.push(card.clone());
                chosen = Some(card);
                added = true;
                Ok(Some(events))
            },
        )
        .await?;
        if let Some(card) = chosen {
            if !self.state.cards.iter().any(|c| c.id == card.id) {
                self.apply(EngineEvent::CardAdded {
                    card: engine_card(&card),
                })?;
            }
            if self.state.integration_cards.get(&round) != Some(&card.id) {
                self.apply(EngineEvent::IntegrationCardLinked {
                    round,
                    card_id: card.id.clone(),
                })?;
            }
            if added {
                Box::pin(self.refresh_estimate()).await;
            }
        }
        Ok(())
    }

    pub(super) async fn card_changed(&self, card_id: &CardId) -> Result<bool, DaemonError> {
        let session = self.session().await?;
        let Some(card) = session.cards.iter().find(|c| &c.id == card_id) else {
            return Ok(false);
        };
        let Some(branch) = own_card_branch(&self.sid, card) else {
            return Ok(false);
        };
        let delivery = self.runs.delivery_driver();
        for r in card_repos(&self.store, &session).await? {
            let bases: Vec<&str> = r.bases.iter().map(String::as_str).collect();
            if delivery
                .card_commits(&r.repo, &branch, &bases)
                .await?
                .is_some_and(|(_, count)| count > 0)
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(super) async fn end_integration_unit(
        &mut self,
        key: &UnitKey,
        details: Option<&RunDetailsResponse>,
    ) -> Result<(), DaemonError> {
        let step = self.step(&key.turn_id)?;
        let (outcome, last_verdict, drafts) = match (details, card_loop(&self.graph, &step.id)) {
            (Some(d), Some(l)) => {
                let checker_values: Vec<FlowValue> = d
                    .nodes
                    .iter()
                    .filter(|n| l.checkers.contains(&n.node_id) && !n.outputs.is_empty())
                    .filter_map(|n| step_value(OutputKind::Verdict, &n.outputs))
                    .collect();
                let drafts: Vec<FollowUp> = checker_values
                    .iter()
                    .flat_map(follow_ups)
                    .take(MAX_FOLLOW_UPS)
                    .collect();
                let last = checker_values
                    .iter()
                    .rev()
                    .find(|v| read_verdict(Some(*v)) == Ok(false))
                    .or_else(|| checker_values.last())
                    .cloned();
                (loop_outcome(&l, &d.nodes), last, drafts)
            }
            (Some(_) | None, Some(_) | None) => (LoopOutcome::NoChecker, None, Vec::new()),
        };
        let card_id = self.integration_card_id(&key.turn_id);
        if let Some(id) = &card_id
            && !drafts.is_empty()
            && let Err(err) = Box::pin(self.ensure_follow_up_cards(&key.turn_id, id, &drafts)).await
        {
            tracing::warn!(session = %self.sid, card = %id, error = %err, "follow-up cards not added");
        }
        let changed = match &card_id {
            Some(id) => self.card_changed(id).await?,
            None => false,
        };
        let mut end = integration_end(&outcome, changed, last_verdict.as_ref());
        if let IntegrationEnd::NotFixed { finding } = &mut end {
            *finding = sanitize_integration_finding(finding.take());
        }
        let mut unroutable = None;
        if let Some(id) = &card_id {
            match &end {
                IntegrationEnd::Clean | IntegrationEnd::FixesToReview => {
                    self.edit(|s| {
                        if let Some(c) = s.cards.iter_mut().find(|c| &c.id == id) {
                            loop_fields(c, &outcome);
                        }
                    })
                    .await?;
                }
                IntegrationEnd::NotFixed { finding } => {
                    unroutable =
                        Box::pin(self.turn_into_regression_card(id, &outcome, finding.as_deref()))
                            .await?;
                }
            }
        }
        let (passed, summary) = match &end {
            IntegrationEnd::Clean => (true, Some("Integration checks passed.".into())),
            IntegrationEnd::FixesToReview => {
                (true, Some("Integration checks passed after fixes.".into()))
            }
            IntegrationEnd::NotFixed { finding } => {
                (false, sanitize_integration_finding(finding.clone()))
            }
        };
        let r_used = match &outcome {
            LoopOutcome::Approved { rounds } | LoopOutcome::NotPassed { rounds, .. } => {
                rounds.saturating_sub(1)
            }
            LoopOutcome::NoChecker => 0,
        };
        let int_ev = SessionEvent::IntegrationResult {
            round: self.state.round,
            card_id: card_id.clone(),
            passed,
            fix_iterations_used: r_used.max(u32::from(changed)),
            summary,
        };
        self.scoped((self.run_ids.get(key), Some(&key.turn_id), None), int_ev)
            .await?;
        self.apply(EngineEvent::IntegrationEnded {
            key: key.clone(),
            end,
        })?;
        if let (Some(id), Some(why)) = (&card_id, unroutable) {
            let turn_id = &key.turn_id;
            let moved = self.move_card(
                id,
                CardMoveReason::Failed,
                Mover::Run,
                Some(why.clone()),
                None,
                |s| {
                    if let Some(t) = s.turns.iter_mut().find(|t| &t.id == turn_id) {
                        let level = flow_contracts::ActivityLevel::Error;
                        let said = make_activity_item_at(level, why.clone(), now_utc_ms());
                        t.activity.push(said);
                    }
                },
            );
            let _ = moved_or_gone(Box::pin(moved).await)?;
        }
        Ok(())
    }

    pub(super) async fn ensure_follow_up_cards(
        &mut self,
        turn_id: &TurnId,
        source_id: &CardId,
        drafts: &[FollowUp],
    ) -> Result<(), DaemonError> {
        let log = self.replay_session_events().await?;
        let mut created_by_id: BTreeMap<CardId, (String, Option<String>)> = BTreeMap::new();
        let mut existing_keys: BTreeSet<(String, Option<String>)> = BTreeSet::new();
        for stored in log {
            let EventPayload::Session(event) = stored.payload else {
                continue;
            };
            if let SessionEvent::CardCreated { card_id, draft, .. } = event {
                created_by_id.insert(
                    card_id,
                    normalize_follow_up_key(&draft.title, draft.folder_id.as_deref()),
                );
            } else if let SessionEvent::FollowUpCardAdded {
                card_id,
                from_card_id,
            } = event
                && &from_card_id == source_id
                && let Some(key) = created_by_id.get(&card_id)
            {
                existing_keys.insert(key.clone());
            }
        }
        let issued = self.store.db().card_code_high(&self.sid).await?;
        let mut added_cards = Vec::new();
        edit_session_logged(
            self.store.db(),
            &self.sid,
            self.ended,
            Some(&self.blocked),
            (!self.finished, None),
            |s| {
                added_cards.clear();
                let Some(source) = s.cards.iter().find(|c| &c.id == source_id).cloned() else {
                    return Ok(None);
                };
                let mut seen = existing_keys.clone();
                for c in &s.cards {
                    if follow_up_blocks_duplicate(c, source_id) {
                        seen.insert(normalize_follow_up_key(&c.title, c.folder_id.as_deref()));
                    }
                }
                let (now, mut events) = (now_utc_ms(), Vec::new());
                for draft in drafts {
                    if ensure_no_secret(&draft.title).is_err()
                        || ensure_no_secret(&draft.brief).is_err()
                        || draft.folder_id.as_ref().is_some_and(|f| {
                            ensure_no_secret(f).is_err()
                                || f.contains(flow_engine::secret_mask::SECRET_REMOVED_MARK)
                        })
                    {
                        continue;
                    }
                    let probe = follow_up_card(&source, String::new(), draft, now);
                    if !seen.insert(normalize_follow_up_key(
                        &probe.title,
                        probe.folder_id.as_deref(),
                    )) {
                        continue;
                    }
                    let code = next_card_code(&s.id, &s.cards, issued);
                    let card = SessionCard {
                        code: code.clone(),
                        ..probe
                    };
                    let created = SessionEvent::CardCreated {
                        card_id: card.id.clone(),
                        turn_id: turn_id.clone(),
                        code,
                        draft: card_draft(&card),
                    };
                    let fu_added = SessionEvent::FollowUpCardAdded {
                        card_id: card.id.clone(),
                        from_card_id: source_id.clone(),
                    };
                    events.extend(
                        [created, fu_added].map(|e| NewEvent::session(s.id.clone(), None, e)),
                    );
                    s.cards.push(card.clone());
                    added_cards.push(card);
                }
                Ok((!events.is_empty()).then_some(events))
            },
        )
        .await?;
        if !added_cards.is_empty() {
            for card in &added_cards {
                if !self.state.cards.iter().any(|c| c.id == card.id) {
                    self.apply(EngineEvent::CardAdded {
                        card: engine_card(card),
                    })?;
                }
            }
            Box::pin(self.refresh_estimate()).await;
        }
        Ok(())
    }

    /// Converts the current round's Integration card `id` into a preselected `Backlog`
    /// `Regression` card and logs `CardBecameRegression` in the same transaction as its
    /// `NextRound` move. Returns `Some(why)` when no active agent of the per-card line can take
    /// the regression card so the caller moves it to `Blocked`.
    pub(super) async fn turn_into_regression_card(
        &mut self,
        id: &CardId,
        outcome: &LoopOutcome,
        finding: Option<&str>,
    ) -> Result<Option<String>, DaemonError> {
        let session = self.session().await?;
        let Some(stored) = session.cards.iter().find(|c| &c.id == id) else {
            return Ok(None);
        };
        if stored.kind != Some(CardKind::Integration) {
            return Ok(None);
        }
        let routing = resolve_regression_routing(&session, stored, &self.state, &self.graph);
        let event_finding = finding
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Integration ended without approval.")
            .to_owned();
        let became = SessionEvent::CardBecameRegression {
            card_id: id.clone(),
            round: self.state.round,
            finding: event_finding,
        };
        let along = Along {
            events: vec![NewEvent::session(self.sid.clone(), None, became)],
            ..Along::default()
        };
        let (owner_tag, resolved_folder, blocked_why) = match routing {
            Ok((tag, folder)) => (tag, folder, None),
            Err((folder, why)) => (None, folder, Some(why)),
        };
        let moved = self.move_card_with(
            id,
            CardMoveReason::NextRound,
            Mover::Run,
            finding.map(str::to_owned),
            |s| {
                if let Some(c) = s
                    .cards
                    .iter_mut()
                    .find(|c| &c.id == id && c.kind == Some(CardKind::Integration))
                {
                    loop_fields(c, outcome);
                    let reg = regression_of(c, finding);
                    c.kind = reg.kind;
                    c.preselected = reg.preselected;
                    c.brief = reg.brief;
                    c.owner_tag.clone_from(&owner_tag);
                    if c.folder_id.is_none() {
                        c.folder_id.clone_from(&resolved_folder);
                    }
                }
            },
            along,
        );
        moved_or_gone(Box::pin(moved).await)?;
        Ok(blocked_why)
    }

    pub(super) async fn remove_card_worktrees(&self, card_id: &CardId) -> Result<(), DaemonError> {
        let Some((merges, _, _)) = self.card_merges(std::slice::from_ref(card_id)).await? else {
            return Ok(());
        };
        let delivery = self.runs.delivery_driver();
        for m in merges {
            let _ =
                remove_clean_card_worktree(&delivery, &m.repo, &m.worktree, &m.card_branch).await;
        }
        Ok(())
    }

    /// Stores the invocations of a card's finished run as its spans (FTR-ESTIMATE), then the
    /// estimate again. A failure is logged and never fails the session.
    pub(super) async fn record_card_run(&self, card_id: &CardId, run_id: &RunId) {
        let root = &self.store.paths().workspace_root;
        // Each agent on the CLI the session's layers give its node, as the run started it.
        let read = if self.node_clis.is_some() {
            None
        } else {
            let changes = (self.overrides.iter())
                .map(|o| (o.node_id.clone(), o.changes.clone()))
                .collect();
            (self.runs.node_clis(root, &self.graph, &changes).await).ok()
        };
        let harness_of: BTreeMap<AgentId, HarnessId> = (self.node_clis.as_ref().or(read.as_ref()))
            .into_iter()
            .flatten()
            .map(|(_, (agent, cli, _))| (agent.clone(), cli.clone()))
            .collect();
        let harness_of = &harness_of;
        let stored = async {
            let db = self.store.db();
            let Some(session) = db.get_session(&self.sid, None).await? else {
                return Ok(());
            };
            let at = (card_id, run_id);
            session_estimates::insert_run_intervals(db.pool(), &session, at, harness_of).await?;
            Ok::<(), DaemonError>(())
        };
        if let Err(err) = stored.await {
            tracing::warn!(session = %self.sid, error = %err, "card run intervals not kept");
        }
        session_estimates::refresh_session_estimate(&self.store, &self.runs, &self.sid).await;
        Box::pin(self.warn_appetite()).await;
    }
}

/// Takes the cards `ids` off the session's board: the one way a card leaves it (the driver's
/// delete, a person's delete in a session without a flow, a spec revision of a session whose
/// run does not go on).
pub(crate) fn remove_cards(session: &mut Session, ids: &[&CardId]) {
    session.cards.retain(|c| !ids.contains(&&c.id));
}

/// Adds a Backlog card that fixes the conflicting `files` on its own branch, and logs its
/// `CardCreated` and `ConflictFixCardAdded`. Returns its id and code. In a session whose cards
/// have owners the card gets one ([`resolve_fix_card_owner`] over the session's cards); when no
/// agent takes it, it is not added and the user is told. Its builder merges `merge_from`: the
/// target, or after a squash delivery the meeting branch that holds the target as the session
/// last met it.
pub(super) async fn add_fix_card(
    db: &WorkspaceDb,
    session: &Session,
    folder: &DeliveryFolder,
    files: &[String],
    merge_from: &str,
) -> Result<(CardId, String), DaemonError> {
    let owner_tag = match card_routing(session) {
        None => None,
        Some(routing) => {
            // A card with no folder is in the session's one writable folder, so in this one.
            let mut cards = session.cards.clone();
            for card in cards.iter_mut().filter(|c| c.folder_id.is_none()) {
                card.folder_id = Some(folder.id.clone());
            }
            let folder_id = Some(folder.id.as_str());
            let owner = resolve_fix_card_owner(&routing.graph, &routing.steps, folder_id, &cards);
            let Some(owner) = owner else {
                return Err(DaemonError::Unprocessable(format!(
                    "No agent can take a card that fixes the conflicts with {} in this folder, \
                     so none was added. Resolve them by hand on {}.",
                    folder.target, folder.session_branch
                )));
            };
            owner.tag
        }
    };
    let issued = db.card_code_high(&session.id).await?;
    let card_id = CardId::generate();
    let title = format!("Fix conflicts with {}", folder.target);
    let what = if merge_from == folder.target {
        merge_from.to_owned()
    } else {
        format!(
            "{merge_from} (that is {} as this session last met it)",
            folder.target
        )
    };
    let brief = format!(
        "Merge {what} into this branch and resolve the conflicts in: {}",
        files.join(", ")
    );
    let mut code = String::new();
    let ended = is_ended(session.status).then_some(session.status);
    edit_session(db, &session.id, ended, |s| {
        code = next_card_code(&s.id, &s.cards, issued);
        s.cards.push(SessionCard {
            owner_tag: owner_tag.clone(),
            column_entered_at_utc_ms: None,
            id: card_id.clone(),
            session_id: s.id.clone(),
            code: code.clone(),
            title: title.clone(),
            brief: brief.clone(),
            acceptance_criteria: None,
            column: BoardColumn::Backlog,
            group_name: None,
            folder_id: Some(folder.id.clone()),
            group_id: None,
            tags: Vec::new(),
            depends_on_codes: Vec::new(),
            assigned_agent_name: None,
            author_name: "Prometheon".to_owned(),
            round: s.current_round,
            iteration: 1,
            max_iterations: crate::sessions_routes::card_round_limit(session),
            size: CardSize::default(),
            branch_name: None,
            commits_count: 0,
            branch_gone: None,
            passed_qa_first_try: false,
            sent_back_count: 0,
            auto_approved: None,
            qa_passed: None,
            qa_not_passed_flag: None,
            total_tokens: 0,
            updated_at_utc_ms: now_utc_ms(),
            stopped_by: None,
            keep_unfinished_branch: None,
            taken_back_delivery_id: None,
            later: None,
            preselected: None,
            conflict_retry_used: None,
            folder_commits: None,
            kind: Some(CardKind::ConflictFix),
            related_card_ids: None,
            chosen_for_round: None,
            chat_draft: None,
            pending_chat_return: None,
            retest: None,
            asks_read_hash: None,
            asks_changed: None,
        });
        Ok(true)
    })
    .await?;
    let first = session.turns.first().map(|t| t.id.clone());
    let log = |event| {
        db.event_store()
            .append(NewEvent::session(session.id.clone(), None, event))
    };
    if let Some(turn_id) = session.active_turn_id.clone().or(first) {
        let draft = StructuredCardDraft {
            code: Some(code.clone()),
            title,
            brief,
            acceptance_criteria: None,
            tags: Vec::new(),
            depends_on_codes: Vec::new(),
            assigned_agent_name: None,
            group_name: None,
            folder_id: Some(folder.id.clone()),
            group_id: None,
            size: Some(CardSize::default()),
            later: None,
        };
        let created = SessionEvent::CardCreated {
            card_id: card_id.clone(),
            turn_id,
            code: code.clone(),
            draft,
        };
        log(created).await?;
    }
    let added = SessionEvent::ConflictFixCardAdded {
        card_id: card_id.clone(),
        folder_id: folder.id.clone(),
        files: files.to_vec(),
    };
    log(added).await?;
    Ok((card_id, code))
}

pub(super) fn engine_card(card: &SessionCard) -> EngineCard {
    let kind = card.kind.unwrap_or_default();
    let chat_draft = card.chat_draft == Some(true);
    let (id, code, depends_on_codes) = (
        card.id.clone(),
        card.code.clone(),
        card.depends_on_codes.clone(),
    );
    EngineCard {
        id,
        code,
        depends_on_codes,
        column: card.column,
        selected: !chat_draft && !matches!(kind, CardKind::Integration | CardKind::FollowUp),
        kind,
        chat_draft,
    }
}

pub(super) const SECRET_FINDING_REPLACEMENT: &str =
    "The verifier's finding was withheld because it looked like a secret.";

pub(super) fn sanitize_integration_finding(finding: Option<String>) -> Option<String> {
    finding.map(|raw| match ensure_no_secret(&raw) {
        Ok(()) => raw,
        Err(_) => SECRET_FINDING_REPLACEMENT.to_owned(),
    })
}

pub(super) fn regression_cards_to_select(log: &[SessionEvent]) -> Vec<CardId> {
    let (mut selection_gates, mut cards) = (Vec::new(), Vec::new());
    for event in log {
        if let SessionEvent::GateOpened {
            gate_id,
            kind: GateKind::SelectItems,
            ..
        } = event
        {
            selection_gates.push(gate_id);
        } else if let SessionEvent::GateResolved { gate_id, .. } = event
            && selection_gates.contains(&gate_id)
        {
            cards.clear();
        } else if let SessionEvent::CardBecameRegression { card_id, .. } = event
            && !cards.contains(card_id)
        {
            cards.push(card_id.clone());
        }
    }
    cards
}

pub(super) fn card_draft(card: &SessionCard) -> StructuredCardDraft {
    StructuredCardDraft {
        code: Some(card.code.clone()),
        title: card.title.clone(),
        brief: card.brief.clone(),
        acceptance_criteria: None,
        tags: Vec::new(),
        depends_on_codes: Vec::new(),
        assigned_agent_name: None,
        group_name: None,
        folder_id: card.folder_id.clone(),
        group_id: None,
        size: Some(card.size),
        later: None,
    }
}

pub(super) type RegressionRouting =
    Result<(Option<String>, Option<String>), (Option<String>, String)>;

/// Resolves `(owner_tag, resolved_folder)` for an Integration card turning into a Regression
/// card so the next round's per-card line can build it, or `Err((resolved_folder, sentence))`
/// when `resolve_fix_card_owner` finds no owner or the resolved owner is switched off.
pub(super) fn resolve_regression_routing(
    session: &Session,
    card: &SessionCard,
    state: &SessionState,
    run_graph: &FlowGraph,
) -> RegressionRouting {
    let line = state.card_line();
    let related_ids = card.related_card_ids.as_deref().unwrap_or_default();
    let round_cards: Vec<SessionCard> = session
        .cards
        .iter()
        .filter(|c| {
            if related_ids.is_empty() {
                c.id != card.id
                    && !matches!(c.kind, Some(CardKind::Integration | CardKind::FollowUp))
            } else {
                related_ids.contains(&c.id)
            }
        })
        .cloned()
        .collect();
    let resolved_folder = card.folder_id.clone().or_else(|| {
        let mut counts: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
        for (idx, c) in round_cards.iter().enumerate() {
            if let Some(fid) = c.folder_id.as_deref() {
                counts.entry(fid).or_insert((0, idx)).0 += 1;
            }
        }
        counts
            .into_iter()
            .max_by(|a, b| a.1.0.cmp(&b.1.0).then(b.1.1.cmp(&a.1.1)))
            .map(|(fid, _)| fid.to_owned())
    });
    let folder = resolved_folder.as_deref();
    let blocked = |why: String| Err((resolved_folder.clone(), why));
    if line.is_empty() {
        return blocked(format!(
            "No active per-card step can take regression card {}.",
            card.code
        ));
    }
    let compiled = session
        .launch_snapshot
        .as_ref()
        .and_then(|snap| TurnRoundFlowEngine.compile_config_to_graph(&snap.flow).ok())
        .unwrap_or_else(|| run_graph.clone());
    let active: BTreeSet<&NodeId> = run_graph.nodes.iter().map(|n| &n.id).collect();
    for turn in line.iter().filter(|t| !t.gates_cards()) {
        let step_id = &turn.step.id;
        let has_agent = run_graph.nodes.iter().any(|n| {
            matches!(n.kind, NodeKind::Agent { .. } | NodeKind::Harness { .. })
                && n.ui_meta.as_ref().and_then(|m| m.turn_id.as_ref()) == Some(step_id)
        });
        if !has_agent {
            return blocked(format!(
                "No active agent in step '{}' can take regression card {}.",
                turn.step.title, card.code
            ));
        }
        if !checks_owners(&compiled, step_id) {
            let owners = route_of(&compiled, step_id, None, folder);
            if !owners.is_empty() && !owners.iter().any(|o| active.contains(&o.node_id)) {
                return blocked(format!(
                    "No active agent in step '{}' can take regression card {}: {} is switched off.",
                    turn.step.title, card.code, owners[0].agent_name
                ));
            }
        }
    }
    let checked: Vec<StepId> = line
        .iter()
        .map(|t| t.step.id.clone())
        .filter(|id| checks_owners(&compiled, id))
        .collect();
    let mut owner_tag = None;
    if !checked.is_empty() {
        let Some(owner) = resolve_fix_card_owner(&compiled, &checked, folder, &round_cards) else {
            return blocked(format!(
                "No agent in the per-card steps can take regression card {}.",
                card.code
            ));
        };
        let tag = owner.tag.as_deref();
        for step_id in &checked {
            let targets = route_of(&compiled, step_id, tag, folder);
            let any_active = targets.iter().any(|t| active.contains(&t.node_id));
            let run_ok = !checks_owners(run_graph, step_id)
                || !route_of(run_graph, step_id, tag, folder).is_empty();
            if !active.contains(&owner.node_id) || !any_active || !run_ok {
                let who = targets
                    .first()
                    .map_or(owner.agent_name.as_str(), |t| &t.agent_name);
                return blocked(format!(
                    "No active agent can take regression card {}: {who} is switched off.",
                    card.code
                ));
            }
        }
        owner_tag = owner.tag;
    }
    Ok((owner_tag, resolved_folder))
}

pub(super) fn plan_card_evs(
    tid: &TurnId,
    before: &[SessionCard],
    after: &[SessionCard],
) -> Vec<SessionEvent> {
    after
        .iter()
        .filter_map(|c| match before.iter().find(|b| b.id == c.id) {
            None => Some(SessionEvent::CardCreated {
                card_id: c.id.clone(),
                turn_id: tid.clone(),
                code: c.code.clone(),
                draft: card_draft(c),
            }),
            old => card_updated_ev(&c.id, old, after),
        })
        .collect()
}

pub(super) fn card_updated_ev(
    id: &CardId,
    a: Option<&SessionCard>,
    cs: &[SessionCard],
) -> Option<SessionEvent> {
    let (serde_json::Value::Object(ma), serde_json::Value::Object(mb)) = (
        serde_json::to_value(a?).ok()?,
        serde_json::to_value(cs.iter().find(|c| &c.id == id)?).ok()?,
    ) else {
        return None;
    };
    let keys: BTreeSet<_> = ma.keys().chain(mb.keys()).collect();
    let changed_fields: Vec<_> = keys
        .into_iter()
        .filter(|k| k.as_str() != "updated_at_utc_ms" && ma.get(*k) != mb.get(*k))
        .cloned()
        .collect();
    (!changed_fields.is_empty()).then(|| SessionEvent::CardUpdated {
        card_id: id.clone(),
        changed_fields,
        column: a.map(|c| c.column),
    })
}

pub(super) const fn start_count(limit: Option<u32>, now: (u32, u32)) -> (u32, u32) {
    match limit {
        Some(limit) => (1, limit),
        None => now,
    }
}

/// The rejection a loop that ended not passed folds on the unit `key`.
pub(super) fn not_passed(key: &UnitKey, ended: Option<&(u32, LoopOutcome)>) -> Option<EngineEvent> {
    matches!(ended, Some((_, LoopOutcome::NotPassed { .. }))).then(|| EngineEvent::VerdictGiven {
        key: key.clone(),
        approved: false,
    })
}

/// What a card's loop ended as, on the card: its rounds, whether its checks passed (none when
/// nothing checked it), the not-passed flag, and whether they passed in its first round.
pub(super) fn loop_fields(card: &mut SessionCard, outcome: &LoopOutcome) {
    let (rounds, passed) = match outcome {
        LoopOutcome::Approved { rounds } => (*rounds, Some(true)),
        LoopOutcome::NotPassed { rounds, .. } => (*rounds, Some(false)),
        LoopOutcome::NoChecker => (0, None),
    };
    if rounds > 0 {
        card.iteration = rounds;
    }
    card.qa_passed = passed;
    card.qa_not_passed_flag = (passed == Some(false)).then_some(true);
    card.passed_qa_first_try = passed == Some(true) && rounds == 1;
}

/// Why a card's checks did not pass, in a person's words: the limit its loop reached.
pub(super) fn not_passed_note(limit: u32, reason: Option<&BreakReason>) -> String {
    let said = "Its checker did not approve it";
    match reason {
        Some(BreakReason::MaxIterationsReached) => {
            format!("{said} within its round limit of {limit}")
        }
        Some(BreakReason::TimeoutReached) => format!("{said} before its time limit ran out"),
        Some(BreakReason::LoopTokenBudgetReached | BreakReason::RunTokenBudgetReached) => {
            format!("{said} before its token limit was reached")
        }
        Some(BreakReason::QuotaTriggered { .. }) => {
            format!("{said} before its CLI's usage quota ran low")
        }
        Some(BreakReason::DataConditionMet { .. }) | None => said.to_owned(),
    }
}

/// What a move of the run's answered: `Some(true)` moved, `Some(false)` refused, `None` when
/// the card is no longer in the store (removed outside the driver): nothing to move, never an
/// error that would stop the driver and cut the session's other runs.
pub(super) fn moved_or_gone(
    moved: Result<Result<BoardColumn, MoveRefused>, DaemonError>,
) -> Result<Option<bool>, DaemonError> {
    match moved {
        Ok(moved) => Ok(Some(moved.is_ok())),
        Err(DaemonError::NotFound(_)) => Ok(None),
        Err(err) => Err(err),
    }
}

/// Why a card waiting on `code` is Blocked: its prerequisite, named with its `title` when a
/// card of the board has that code, can no longer be finished, or is not on the board.
pub(super) fn waiting_comment(code: &str, title: Option<&str>) -> String {
    let then = "it stays Blocked until you return it to the Backlog.";
    match title {
        Some(title) => format!(
            "It waits for {code} '{title}', which can no longer be finished in this round; {then}"
        ),
        None => format!("It waits for {code}, which is not on the board; {then}"),
    }
}

/// Where `run_id`'s loop already left `card_id` in the store: the round reached and whether
/// that round's checker already moved the card (`Checking`). A run with no loop move logged
/// yet starts from round 1 unchecked (or the stored round of an Integration card, which never
/// moves on loop rounds).
pub(super) fn stored_round(
    log: &[SessionEvent],
    cards: &[SessionCard],
    card_id: &CardId,
    run_id: &RunId,
) -> (u32, bool) {
    let Some(started) = log
        .iter()
        .rposition(|e| matches!(e, SessionEvent::StepRunStarted { run_id: r, .. } if r == run_id))
    else {
        return (1, false);
    };
    let after = log.get(started + 1..).unwrap_or_default();
    let mut findings = 0_u32;
    let mut last = None;
    for event in after {
        if let SessionEvent::CardMoved {
            card_id: id,
            reason: Some(reason @ (CardMoveReason::Checking | CardMoveReason::FindingsReturned)),
            ..
        } = event
            && id == card_id
        {
            if *reason == CardMoveReason::FindingsReturned {
                findings = findings.saturating_add(1);
            }
            last = Some(*reason);
        }
    }
    let card = cards.iter().find(|c| &c.id == card_id);
    if let Some(last) = last {
        let round = 1_u32.saturating_add(findings);
        (round, last == CardMoveReason::Checking)
    } else if card.is_some_and(|c| c.kind == Some(CardKind::Integration)) {
        (card.map_or(1, |c| c.iteration.max(1)), false)
    } else {
        (1, false)
    }
}

/// Normalizes a follow-up card's dedup key so case/spacing drift across rounds does not add a
/// duplicate card while preserving the original trimmed title on creation.
pub(super) fn normalize_follow_up_key(
    title: &str,
    folder_id: Option<&str>,
) -> (String, Option<String>) {
    let normalized_title = title
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    let normalized_folder = folder_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    (normalized_title, normalized_folder)
}

/// The one plain sentence a failed card's move carries: `unrouted` when no agent of its step
/// takes it any more, `ran` how its run itself ended (`None` when it never ran), `saved` whether
/// the work of a run that succeeded reached its branch.
pub(super) fn failed_sentence(unrouted: bool, ran: Option<RunStatus>, saved: bool) -> &'static str {
    let succeeded = ran == Some(RunStatus::Succeeded);
    if unrouted {
        "No agent of its step takes this card any more."
    } else if succeeded && !saved {
        "Its work could not be saved to its branch."
    } else if succeeded {
        "Its output did not pass the check."
    } else if ran == Some(RunStatus::Cancelled) {
        "Its run was cancelled."
    } else {
        "Its agent's run ended with an error."
    }
}

#[cfg(test)]
mod card_write_tests {
    use super::*;

    /// Each way a run can end gives its own sentence; a card no agent takes says so first.
    #[test]
    fn a_failed_card_says_in_one_sentence_how_its_run_ended() {
        let ok = Some(RunStatus::Succeeded);
        let cases = [
            (
                true,
                ok,
                true,
                "No agent of its step takes this card any more.",
            ),
            (
                false,
                ok,
                false,
                "Its work could not be saved to its branch.",
            ),
            (false, ok, true, "Its output did not pass the check."),
            (
                false,
                Some(RunStatus::Cancelled),
                false,
                "Its run was cancelled.",
            ),
            (
                false,
                Some(RunStatus::Failed),
                true,
                "Its agent's run ended with an error.",
            ),
            (false, None, false, "Its agent's run ended with an error."),
        ];
        for (unrouted, ran, saved, want) in cases {
            assert_eq!(
                failed_sentence(unrouted, ran, saved),
                want,
                "{ran:?} {saved}"
            );
        }
    }

    /// The prerequisite is named with its title, or said to be off the board.
    #[test]
    fn a_blocked_waiting_card_names_its_prerequisite() {
        let then = "it stays Blocked until you return it to the Backlog.";
        let cases = [
            (
                Some("Login"),
                format!(
                    "It waits for C-1 'Login', which can no longer be finished in this round; {then}"
                ),
            ),
            (
                None,
                format!("It waits for C-1, which is not on the board; {then}"),
            ),
        ];
        for (title, want) in cases {
            assert_eq!(waiting_comment("C-1", title), want);
        }
    }

    /// A failed unit whose card was removed from the store meanwhile moves nothing and lets
    /// the driver go on; any other error still stops it.
    #[test]
    fn a_card_gone_from_the_store_is_nothing_to_move() {
        let refused = MoveRefused::AlreadyThere(BoardColumn::Blocked);
        let gone = DaemonError::NotFound("Card 'c1'".to_owned());
        let cases = [
            (Ok(Ok(BoardColumn::InProgress)), Some(Some(true))),
            (Ok(Err(refused)), Some(Some(false))),
            (Err(gone), Some(None)),
            (Err(DaemonError::Internal("disk".to_owned())), None),
        ];
        for (moved, want) in cases {
            assert_eq!(moved_or_gone(moved).ok(), want);
        }
    }

    /// A unit's start counts round 1 of its loop; a step with no loop leaves the count.
    #[test]
    fn a_start_counts_rounds_only_for_a_step_with_a_loop() {
        for (limit, now, want) in [(Some(3), (2, 3), (1, 3)), (None, (2, 3), (2, 3))] {
            assert_eq!(start_count(limit, now), want, "{limit:?}");
        }
    }

    /// A re-awaited run resumes watching from the last loop round and checker move logged
    /// since its `StepRunStarted`, ignoring earlier runs of the same card.
    #[test]
    fn stored_round_reads_the_last_logged_round_of_that_run() -> Result<(), String> {
        use CardMoveReason::{Checking, FindingsReturned, Started};
        let (cid, t, old, run) = (
            CardId::new("crd_b"),
            TurnId::new("trn_3"),
            RunId::new("run_1"),
            RunId::new("run_2"),
        );
        let started = |r: &RunId| SessionEvent::StepRunStarted {
            turn_id: t.clone(),
            run_id: r.clone(),
        };
        let mv = |reason| SessionEvent::CardMoved {
            card_id: cid.clone(),
            from: BoardColumn::InProgress,
            to: BoardColumn::ToTest,
            by: Actor::System,
            previous_branch_head: None,
            reason: Some(reason),
            comment: None,
        };
        let card = |iteration: u32, kind: Option<CardKind>| -> Result<SessionCard, String> {
            serde_json::from_value(serde_json::json!({
                "id": "crd_b", "session_id": "ses_1", "code": "B", "title": "B",
                "brief": "", "column": "InProgress", "group_name": null, "tags": [],
                "depends_on_codes": [], "author_name": "u", "round": 1,
                "iteration": iteration, "max_iterations": 3, "size": "M",
                "branch_name": null, "commits_count": 0, "passed_qa_first_try": false,
                "sent_back_count": 0, "total_tokens": 0, "updated_at_utc_ms": 0, "kind": kind,
            }))
            .map_err(|e| e.to_string())
        };
        let cases = [
            (vec![], 1, None, (1, false)),
            (
                vec![
                    started(&old),
                    mv(Checking),
                    mv(FindingsReturned),
                    started(&run),
                    mv(Started),
                ],
                1,
                None,
                (1, false),
            ),
            (vec![started(&run), mv(Checking)], 1, None, (1, true)),
            (vec![started(&run), mv(Checking)], 3, None, (1, true)),
            (
                vec![started(&run), mv(Checking), mv(FindingsReturned)],
                2,
                None,
                (2, false),
            ),
            (
                vec![
                    started(&run),
                    mv(Checking),
                    mv(FindingsReturned),
                    mv(Checking),
                ],
                2,
                None,
                (2, true),
            ),
            (
                vec![started(&run)],
                2,
                Some(CardKind::Integration),
                (2, false),
            ),
        ];
        for (log, iter, kind, want) in cases {
            let cards = [card(iter, kind)?];
            assert_eq!(
                stored_round(&log, &cards, &cid, &run),
                want,
                "{iter} {kind:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn normalize_follow_up_key_folds_case_and_whitespace() {
        assert_eq!(
            normalize_follow_up_key("  Tighten\t  CORS  ", Some("  fld_api ")),
            normalize_follow_up_key("tighten cors", Some("fld_api"))
        );
        assert_eq!(
            normalize_follow_up_key("Audit logs", Some("   ")),
            ("audit logs".to_owned(), None)
        );
    }
}
