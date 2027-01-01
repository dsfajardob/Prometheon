//! Session driver `delivery` domain submodule.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

use crate::card_git::{announce_card_git, read_card_git};
use flow_contracts::{
    BoardColumn, CardId, CardKind, CardMoveReason, ContractError, DeliverRequest, DeliveryDriver,
    DeliveryId, DeliveryOutcome, DeliveryPolicy, DeliveryRecord, EventFilter, EventPayload,
    EventStore, FlowTurnDef, FolderAccessMode, FolderDeliveryResult, GitIdentitySource,
    LinkedFolder, MergeOutcome, NewEvent, NotificationKind, Session, SessionBranch, SessionCard,
    SessionCommand, SessionEvent, SessionId, SessionStatus, TakeBackBlocked, TakeBackOutcome,
    TakeBackRequest, TakenBackMark, TurnStatus, card_branch_name, generate_prefixed_ulid,
    meeting_branch_name, now_utc_ms, session_branch_name, session_runtime::OpenGate,
};
use flow_contracts::{ChangeSetId, ChangeSetRecord};
use flow_engine::session_engine::{
    cards::Mover,
    change_sets::{delivered_change_sets as engine_delivered_change_sets, review_holding_delivery},
    decide::decide,
    delivery::{
        BringTargetStep, DeliveryCard, DeliveryDecision, DeliveryTrigger, DeliveryView, Reopen,
        branches_in_use, bring_target_in as engine_bring_target_in, decide_delivery,
        reopen_for_requeued, round_left,
    },
    first_version::{FirstVersionFacts, record_first_version},
    integration::integration_step,
    lifecycle::{Lifecycle, LifecycleRequest, is_ended, transition},
    run_graph::{session_run_graph, turn_steps},
    state::{EngineEvent, PlannedTurn},
    take_back::cards_to_mark,
};
use flow_git_cas::{GitDeliveryDriver, delivery::CardBranchDeletion};

use crate::{
    db::WorkspaceDb, error::DaemonError, sessions_db::make_activity_item_at,
    sessions_routes::load_probed_project_folders, subflow_driver::DELIVERED_BY_ITS_STEP,
    workspace_stores::WorkspaceStore,
};

use super::{
    Answer, Driver, DriverRefusal, ReturnCardOutcome,
    cards::add_fix_card,
    git_merge::{clean_card_checkout, git_text, remove_clean_card_worktree},
    pass::edit_session_as,
    registry::{bring_target_refusal, requeue_refusal},
};

impl Driver {
    /// Delivers each writable Git folder whose timing calls for it after `triggers`
    /// (DELIVERY-02 rules). A failure is noted on the session and never stops the driver.
    pub(super) async fn deliver_when_due(&mut self, triggers: &[DeliveryTrigger]) {
        if let Err(err) = Box::pin(self.try_deliver_when_due(triggers)).await {
            self.note(
                flow_contracts::ActivityLevel::Error,
                format!("The delivery could not be carried out: {err}"),
            )
            .await;
        }
    }

    pub(super) async fn try_deliver_when_due(
        &mut self,
        triggers: &[DeliveryTrigger],
    ) -> Result<(), DaemonError> {
        let session = self.session().await?;
        // A session inside is delivered by the step that runs it, never on its own.
        if session.child_of.is_some() {
            return Ok(());
        }
        let folders = session_folders(&self.store, &session).await?;
        let writable = (folders.into_iter())
            .filter(|f| f.access == FolderAccessMode::ReadWrite && f.is_git_repo == Some(true));
        for folder in writable {
            // Boxed: what is due reads and recovers deliveries, a large future to hold inline.
            if Box::pin(self.due(&session, &folder.id, triggers)).await? {
                let delivery_id = DeliveryId::new(generate_prefixed_ulid("dlv"));
                let result = self.deliver_folder(delivery_id, &folder.id).await?;
                if let (None, DeliveryOutcome::Refused { reason, .. }) =
                    (&result.delivery_id, &result.outcome)
                {
                    self.note(flow_contracts::ActivityLevel::HeldUp, reason)
                        .await;
                }
            }
        }
        Ok(())
    }

    /// Whether the session's timing calls for delivering the folder after one of `triggers`.
    pub(super) async fn due(
        &self,
        session: &Session,
        folder_id: &str,
        triggers: &[DeliveryTrigger],
    ) -> Result<bool, DaemonError> {
        self.recover_deliveries().await;
        let db = self.store.db();
        let records = db.list_session_deliveries(&self.sid).await?;
        let last = last_outcomes(db, &self.sid).await?;
        let steps = step_work(db, &self.sid).await?;
        let completing = triggers.contains(&DeliveryTrigger::SessionCompleted);
        let view = delivery_view(session, &records, &last, &steps, folder_id, completing);
        Ok((triggers.iter()).any(|t| decide_delivery(&view, *t) == DeliveryDecision::Deliver))
    }

    /// Carries out what routes asked of this session, in order, and answers each.
    pub(super) async fn serve(&mut self) {
        let mut answered = Vec::new();
        for ask in self.asks.take() {
            // Its route stopped waiting (timed out or went away): nothing is done for it.
            if ask.reply.is_closed() {
                continue;
            }
            let answer = Box::pin(self.carry_out(ask.command)).await;
            answered.push((ask.reply, answer));
        }
        if answered.is_empty() {
            return;
        }
        // The card branches the commands changed are stored once, before the routes answer.
        self.refresh_card_git().await;
        for (reply, answer) in answered {
            let _ = reply.send(answer.map_err(|e| e.to_string()));
        }
    }

    /// Reads each card's Git state (its branch still there, its commits not yet in the
    /// session's branches) and stores what changed. When Git cannot be read the stored
    /// values stay; it never stops the driver.
    pub(super) async fn refresh_card_git(&mut self) {
        self.card_git_dirty = false;
        let session = match self.session().await {
            Ok(session) => session,
            Err(err) => {
                tracing::debug!(session = %self.sid, "card branches not read: {err}");
                return;
            }
        };
        let delivery = self.runs.delivery_driver();
        let cache = &mut self.card_commits;
        let read = match read_card_git(&self.store, &delivery, &session, cache).await {
            Ok(Some(read)) => read,
            Ok(None) => return,
            Err(err) => {
                tracing::debug!(session = %self.sid, "card branches not read: {err}");
                return;
            }
        };
        // A compare-and-swap that leaves the session's status as stored, then `CardGitUpdated`.
        if let Err(err) = announce_card_git(self.store.db(), &self.sid, &read, None).await {
            tracing::warn!(session = %self.sid, error = %err, "card branches not stored");
        }
    }

    pub(super) async fn carry_out(
        &mut self,
        command: SessionCommand,
    ) -> Result<Answer, DaemonError> {
        // A session inside is delivered by the step that runs it, never on its own.
        let delivery = matches!(
            command,
            SessionCommand::Deliver { .. }
                | SessionCommand::BringTargetIn { .. }
                | SessionCommand::TidyBranches { .. }
                | SessionCommand::TakeBack { .. }
                | SessionCommand::RequeueTakenBack { .. }
        );
        if delivery && self.session().await?.child_of.is_some() {
            let why = ("session_inside", DELIVERED_BY_ITS_STEP.to_owned());
            if let SessionCommand::TakeBack { .. } = command {
                return Ok(Answer::TakenBack(Err(why)));
            }
            if let SessionCommand::RequeueTakenBack { .. } = command {
                return Ok(Answer::Requeued(Err(why)));
            }
            return Err(DaemonError::Conflict {
                message: why.1,
                current_version: 0,
            });
        }
        if let SessionCommand::Deliver {
            delivery_id,
            folder_id,
        } = command
        {
            // A delivery record that was lost is kept again first, even while this driver
            // keeps running (a new driver does it when it starts).
            self.recover_deliveries().await;
            Ok(Answer::Delivered(
                self.deliver_folder(delivery_id, &folder_id).await?,
            ))
        } else if let SessionCommand::BringTargetIn { folder_id } = command {
            Ok(Answer::BroughtIn(
                Box::pin(self.bring_target_in(&folder_id)).await?,
            ))
        } else if let SessionCommand::TidyBranches { folder_id } = command {
            let session = self.session().await?;
            let folder = delivery_folder(&self.store, &session, &folder_id).await?;
            let folder = folder.map_err(DaemonError::Unprocessable)?;
            let delivery = self.runs.delivery_driver();
            // The person asked: a squashed session branch goes too.
            Ok(Answer::Tidied(
                tidy_folder(self.store.db(), &delivery, &session, &folder, true).await?,
            ))
        } else if let SessionCommand::CommitDocuments { turn_id, title } = command {
            self.commit_documents_out(&turn_id, &title).await;
            Ok(Answer::Committed)
        } else if let SessionCommand::DeleteCard {
            card_id,
            confirm_delete_commits,
        } = command
        {
            let deleted = self.delete_card(&card_id, confirm_delete_commits).await?;
            Ok(Answer::CardDeleted(deleted))
        } else if let SessionCommand::TakeBack { delivery_id } = command {
            Ok(Answer::TakenBack(
                Box::pin(self.take_back(&delivery_id)).await?,
            ))
        } else if let SessionCommand::RequeueTakenBack { card_ids } = command {
            let outcome = self
                .requeue_taken_back(card_ids)
                .await?
                .map(|()| ReturnCardOutcome::Returned);
            Ok(Answer::Requeued(outcome))
        } else if let SessionCommand::ReturnCard {
            card_id,
            comment,
            from_chat,
        } = command
        {
            Ok(Answer::Requeued(
                self.return_card(&card_id, comment, from_chat == Some(true))
                    .await?,
            ))
        } else if let SessionCommand::EditCard { .. } | SessionCommand::MergeCard { .. } = command {
            self.change_card(command).await
        } else if let SessionCommand::CheckWorkSettled = command {
            Ok(Answer::Settled(self.work_settled()))
        } else if let SessionCommand::DeliveryTimingChanged = command {
            Box::pin(self.deliver_when_due(&[DeliveryTrigger::TimingChanged])).await;
            Ok(Answer::TimingApplied)
        } else if let SessionCommand::ResumeAfterQuestions {
            turn_id,
            card_id,
            node_id: _,
        } = command
        {
            self.resume_after_questions(turn_id, card_id).await?;
            Ok(Answer::TimingApplied)
        } else if let SessionCommand::Notify { kind, text } = command {
            let kind = if kind == flow_contracts::AttentionKind::QuotaExhausted {
                NotificationKind::QuotaExhausted
            } else {
                NotificationKind::NeedsYou
            };
            self.platform.tell(kind, text);
            Ok(Answer::TimingApplied)
        } else {
            Err(DaemonError::BadRequest(format!(
                "{command:?} is not delivery work"
            )))
        }
    }

    /// Whether no card or step work of the session is going on: no run is live (a card's, a
    /// step's or a step check's), none has ended unrecorded and no card's run is about to start.
    /// A merge is carried out inside one pass, so none goes on while the driver answers. What
    /// the status reads is not asked: a round waiting at one card's gate may run another card.
    pub(super) fn work_settled(&self) -> Result<(), DriverRefusal> {
        let idle = self.live.is_empty()
            && self.running.is_empty()
            && self.checking.is_empty()
            && self.starts.is_empty();
        if idle {
            return Ok(());
        }
        let why = "A card or a step is still running; pause the session or let it finish first";
        Err(("session_running", why.to_owned()))
    }

    /// Delivers the folder's session branch into the target branch it was launched with. A
    /// target that moved is always logged (`DeliveryFinished`) before anything else; a record
    /// that cannot be kept is noted and does not undo it. With the project's tidy-up on, a
    /// delivery is followed by one. While a step of this round with a change in the folder
    /// waits for its review, the folder is refused before anything is logged.
    pub(super) async fn deliver_folder(
        &mut self,
        delivery_id: DeliveryId,
        folder_id: &str,
    ) -> Result<FolderDeliveryResult, DaemonError> {
        let session = self.session().await?;
        let (changes, gates) = step_work(self.store.db(), &self.sid).await?;
        let found = delivery_folder(&self.store, &session, folder_id).await?;
        let held = |f: &DeliveryFolder| {
            let turn = review_holding_delivery(&gates, &changes, &f.id, session.current_round)?;
            let step = session.turns.iter().find(|t| t.id == turn);
            let title = step.map_or(turn.as_str(), |t| t.title.as_str());
            Some(format!(
                "{} was not delivered: '{title}' waits for your review",
                f.label
            ))
        };
        let folder = match found.and_then(|f| held(&f).map_or(Ok(f), Err)) {
            Ok(folder) => folder,
            Err(reason) => {
                return Ok(FolderDeliveryResult {
                    folder_id: folder_id.to_owned(),
                    delivery_id: None,
                    outcome: DeliveryOutcome::Refused {
                        reason,
                        files: None,
                    },
                });
            }
        };
        let started = SessionEvent::DeliveryStarted {
            delivery_id: delivery_id.clone(),
            folder_id: folder.id.clone(),
            target_branch: folder.target.clone(),
        };
        self.event(started, None).await?;
        let delivery = self.runs.delivery_driver();
        let source = (delivery.identity(&folder.repo).await.ok().flatten()).map(|r| r.source);
        // A card landing on Done (after each card, with no step's change riding along) is one
        // commit named for it; any other delivery is named for the session and lists its steps.
        let records = self.store.db().list_session_deliveries(&self.sid).await?;
        let landing = landing_cards(&session, &folder.id, &records);
        let one_card = session.delivery_policy == DeliveryPolicy::AfterEachCard
            && undelivered_change_sets(&changes, &records, &folder.id).is_empty();
        let req = DeliverRequest {
            delivery_id: delivery_id.clone(),
            repo: folder.repo.clone(),
            session_branch: folder.session_branch.clone(),
            target_branch: folder.target.clone(),
            message: delivery_message(&session, &landing, one_card),
            author_mode: session.commit_author_mode,
            session_id: Some(self.sid.clone()),
        };
        let outcome = (delivery.deliver(&req).await).unwrap_or_else(|e| DeliveryOutcome::Refused {
            reason: e.to_string(),
            files: None,
        });
        let finished = SessionEvent::DeliveryFinished {
            delivery_id: delivery_id.clone(),
            outcome: outcome.clone(),
        };
        self.event(finished, None).await?;
        if let DeliveryOutcome::Delivered {
            previous_head,
            delivered_head,
        } = &outcome
        {
            // Without its record, the delivery's cards are found again from the card branches
            // too: a tidy-up waits until the record is kept.
            let mut recorded = true;
            if previous_head != delivered_head {
                let heads = (previous_head.as_str(), delivered_head.as_str());
                let at = now_utc_ms();
                let kept =
                    self.keep_delivery(&delivery, &folder, &delivery_id, heads, (source, at));
                if let Err(err) = kept.await {
                    recorded = false;
                    let target = &folder.target;
                    self.note(flow_contracts::ActivityLevel::Warning, format!("Delivery {delivery_id} reached {target}, but its record was not kept: {err}")).await;
                }
            }
            let project = self.store.db().get_workspace_project().await;
            let project = project.map_err(|e| DaemonError::Internal(e.to_string()))?;
            let tidy = (project.and_then(|p| p.settings)).and_then(|s| s.tidy_up) == Some(true);
            if tidy && recorded {
                let db = self.store.db();
                if let Err(err) = tidy_folder(db, &delivery, &session, &folder, false).await {
                    self.note(
                        flow_contracts::ActivityLevel::Warning,
                        format!("Tidy-up left the branches: {err}"),
                    )
                    .await;
                }
            }
            if let Err(err) = self.unblock_fixed(&folder.id).await {
                self.note(
                    flow_contracts::ActivityLevel::HeldUp,
                    format!("The session stays blocked on its fix card: {err}"),
                )
                .await;
            }
        }
        Ok(FolderDeliveryResult {
            folder_id: folder.id,
            delivery_id: Some(delivery_id),
            outcome,
        })
    }

    /// Keeps the delivery, made at `at` with the identity from `identity_source`, with the
    /// folder's `Done` cards whose merged work it brought and the folder's change sets recorded
    /// by then that no earlier delivery brought: a delivery takes the whole session branch, and
    /// a squash leaves no ancestry to read this from later.
    pub(super) async fn keep_delivery(
        &self,
        delivery: &GitDeliveryDriver,
        folder: &DeliveryFolder,
        delivery_id: &DeliveryId,
        (previous, delivered): (&str, &str),
        (identity_source, at): (Option<GitIdentitySource>, i64),
    ) -> Result<(), DaemonError> {
        let session = self.session().await?;
        let mut cards = Vec::new();
        for card in session.cards.iter().filter(|c| {
            c.column == BoardColumn::Done
                && c.taken_back_delivery_id.is_none()
                && merged_in(c, &folder.id)
        }) {
            let Some(branch) = &card.branch_name else {
                continue;
            };
            let card_of = (branch.as_str(), card.code.as_str());
            if delivery
                .brought_card(&folder.repo, card_of, previous, delivered)
                .await?
            {
                cards.push(card.id.clone());
            }
        }
        let db = self.store.db();
        let mut changes = db.list_change_sets(&self.sid).await?;
        changes.retain(|c| c.recorded_at_utc_ms <= at);
        let records = db.list_session_deliveries(&self.sid).await?;
        let carried = undelivered_change_sets(&changes, &records, &folder.id);
        let record = DeliveryRecord {
            delivery_id: delivery_id.clone(),
            repo: folder.repo.clone(),
            target_branch: folder.target.clone(),
            previous_head: previous.to_owned(),
            delivered_head: delivered.to_owned(),
            delivered_at_utc_ms: at,
            session_id: Some(self.sid.clone()),
            folder_id: Some(folder.id.clone()),
            cards: Some(cards),
            change_sets: (!carried.is_empty()).then_some(carried),
            identity_source,
            taken_back: None,
        };
        self.store.db().save_delivery(&record).await?;
        // The record is kept: a status read from now on sees what the delivery brought.
        let recorded = SessionEvent::DeliveryRecorded {
            delivery_id: delivery_id.clone(),
        };
        if let Err(err) = self.event(recorded, None).await {
            tracing::warn!(session = %self.sid, error = %err, "the kept delivery was not announced");
        }
        // Sessions have no parent session yet: every session is a top-level one.
        let first = record_first_version(FirstVersionFacts {
            recorded_at_utc_ms: session.first_version_at_utc_ms,
            top_level: true,
            done_cards_delivered: u32::try_from(record.cards.iter().flatten().count())
                .unwrap_or(u32::MAX),
            delivered_at_utc_ms: at,
        });
        // Set only while unset, so a replayed or recovered delivery never records it again. The
        // delivery's record is kept already: a failure here is only noted.
        if let Some(at) = first
            && let Err(err) = self.first_version(delivery_id, at).await
        {
            self.note(
                flow_contracts::ActivityLevel::Warning,
                format!("The first version was not recorded: {err}"),
            )
            .await;
        }
        Ok(())
    }

    /// Records `at` as the session's first version, with its `FirstVersionDelivered`, unless one
    /// is recorded already.
    pub(super) async fn first_version(
        &self,
        delivery_id: &DeliveryId,
        at: i64,
    ) -> Result<(), DaemonError> {
        if self.store.db().set_first_version(&self.sid, at).await? {
            let delivery_id = delivery_id.clone();
            let first = SessionEvent::FirstVersionDelivered { delivery_id };
            self.event(first, None).await?;
        }
        Ok(())
    }

    /// Keeps again, from the log, every delivery that moved a target branch and has no record
    /// (`DeliveryFinished` was logged, then keeping the record failed): `DeliveryStarted` says
    /// the folder and target, `DeliveryFinished` the two heads, and the cards are those it
    /// brought. A failure is noted and never stops the driver.
    pub(super) async fn recover_deliveries(&self) {
        if let Err(err) = self.try_recover_deliveries().await {
            self.note(
                flow_contracts::ActivityLevel::Warning,
                format!("A lost delivery record could not be kept again: {err}"),
            )
            .await;
        }
    }

    pub(super) async fn try_recover_deliveries(&self) -> Result<(), DaemonError> {
        let db = self.store.db();
        let kept: BTreeSet<DeliveryId> = (db.list_session_deliveries(&self.sid).await?)
            .into_iter()
            .map(|r| r.delivery_id)
            .collect();
        let (mut started, mut lost, mut first_logged) = (BTreeMap::new(), Vec::new(), false);
        let mut taken_logged = BTreeSet::new();
        for stored in self.replay_session_events().await? {
            let EventPayload::Session(event) = stored.payload else {
                continue;
            };
            first_logged |= matches!(event, SessionEvent::FirstVersionDelivered { .. });
            if let SessionEvent::DeliveryTakenBack { delivery_id, .. } = &event {
                taken_logged.insert(delivery_id.clone());
            }
            if let SessionEvent::DeliveryStarted {
                delivery_id,
                folder_id,
                target_branch,
            } = event
            {
                started.insert(delivery_id, (folder_id, target_branch));
            } else if let SessionEvent::DeliveryFinished {
                delivery_id,
                outcome:
                    DeliveryOutcome::Delivered {
                        previous_head,
                        delivered_head,
                    },
            } = event
                && previous_head != delivered_head
                && !kept.contains(&delivery_id)
                && let Some((folder_id, target)) = started.get(&delivery_id)
            {
                let heads = (previous_head, delivered_head);
                let at = stored.ts_utc_ms;
                lost.push((delivery_id, folder_id.clone(), target.clone(), heads, at));
            }
        }
        // A first version recorded without its event (or not at all, though a kept delivery
        // brought cards) is completed from the earliest such delivery.
        if !first_logged {
            let records = db.list_session_deliveries(&self.sid).await?;
            let earliest = (records.iter())
                .filter(|r| r.cards.as_ref().is_some_and(|c| !c.is_empty()))
                .min_by_key(|r| r.delivered_at_utc_ms);
            if let Some(record) = earliest {
                let session = self.session().await?;
                let at = (session.first_version_at_utc_ms).unwrap_or(record.delivered_at_utc_ms);
                let delivery_id = record.delivery_id.clone();
                // A failure here is noted and retried at the next check; it never holds back
                // the recovery of lost deliveries below.
                let recorded = match db.set_first_version(&self.sid, at).await {
                    Ok(_) => {
                        self.event(SessionEvent::FirstVersionDelivered { delivery_id }, None)
                            .await
                    }
                    Err(err) => Err(err),
                };
                if let Err(err) = recorded {
                    tracing::warn!(session = %self.sid, error = %err, "first version not recorded yet");
                }
            }
        }
        // A take-back whose mark was kept but whose cards and event were not is finished now.
        for record in db.list_session_deliveries(&self.sid).await? {
            if record.taken_back.is_some() && !taken_logged.contains(&record.delivery_id) {
                self.mark_taken_back(&record).await?;
            }
        }
        if lost.is_empty() {
            return Ok(());
        }
        let session = self.session().await?;
        let folders = session_folders(&self.store, &session).await?;
        let delivery = self.runs.delivery_driver();
        for (delivery_id, folder_id, target, (previous, delivered), at) in lost {
            let Some(found) = folders.iter().find(|f| f.id == folder_id) else {
                continue;
            };
            let binding =
                (session.folder_bindings.iter().flatten()).find(|b| b.folder_id == folder_id);
            let folder = DeliveryFolder {
                id: folder_id,
                label: found.label.clone(),
                repo: found.path.clone(),
                target,
                session_branch: (binding.and_then(|b| b.session_branch.clone()))
                    .unwrap_or_default(),
            };
            let heads = (previous.as_str(), delivered.as_str());
            self.keep_delivery(&delivery, &folder, &delivery_id, heads, (None, at))
                .await?;
            tracing::info!(session = %self.sid, delivery = %delivery_id, "a lost delivery record was kept again");
        }
        Ok(())
    }

    /// Takes the delivery back with one revert commit ([`DeliveryDriver::take_back`]). Refused,
    /// with nothing changed, as that refuses, when it was taken back already, or while any run
    /// of the session is live. `DeliveryTakeBackStarted` is logged before Git is written, so a
    /// stop before the record is kept is reconciled at the next start
    /// ([`Self::recover_take_backs`]). The mark is kept on the record first, then the cards are
    /// marked and `DeliveryTakenBack` logged; a revert Git already holds for a record without
    /// its mark is kept the same way. Then the documents of record go onto the session branch
    /// again, when the project syncs them. Asked again for a delivery taken back, the session
    /// branch still gets a revert it missed, and the answer is `already_taken_back`.
    pub(super) async fn take_back(
        &mut self,
        delivery_id: &DeliveryId,
    ) -> Result<Result<DeliveryRecord, DriverRefusal>, DaemonError> {
        let session = self.session().await?;
        let records = self.store.db().list_session_deliveries(&self.sid).await?;
        let Some(record) = records.into_iter().find(|r| &r.delivery_id == delivery_id) else {
            let sid = &self.sid;
            let why = format!("Delivery '{delivery_id}' not found in session '{sid}'");
            return Err(DaemonError::NotFound(why));
        };
        if !self.live.is_empty() {
            let why = "A step of the session is running; take it back once it has finished";
            return Ok(Err(("session_busy", why.to_owned())));
        }
        let req = take_back_request(&session, record, &self.sid);
        if req.record.taken_back.is_none() {
            // A take-back Git would refuse is answered before anything is logged, so a refusal
            // leaves no started take-back for every later start to look up again. `take_back`
            // checks again under the repository lock.
            let preview = self.runs.delivery_driver().preview_take_back(&req).await?;
            match preview.blocked {
                Some(TakeBackBlocked::Conflict { files }) => {
                    let why = format!("Later commits change the same lines: {}", files.join(", "));
                    return Ok(Err(("later_commits_conflict", why)));
                }
                Some(TakeBackBlocked::Refused { reason, files }) if !files.is_empty() => {
                    let why = format!("{reason}: {}", files.join(", "));
                    return Ok(Err(("changes_in_the_way", why)));
                }
                Some(TakeBackBlocked::Refused { reason, .. }) => {
                    return Ok(Err(("take_back_refused", reason)));
                }
                Some(TakeBackBlocked::AlreadyTakenBack { .. }) | None => {}
            }
            let started = SessionEvent::DeliveryTakeBackStarted {
                delivery_id: delivery_id.clone(),
            };
            self.event(started, None).await?;
        }
        let (revert_commit, left) = match self.runs.delivery_driver().take_back(&req).await? {
            TakeBackOutcome::TakenBack { revert_commit }
            | TakeBackOutcome::AlreadyTakenBack { revert_commit } => (revert_commit, None),
            TakeBackOutcome::SessionBranchNotReverted {
                revert_commit,
                reason,
            } => (revert_commit, Some(reason)),
            TakeBackOutcome::Conflict { files } => {
                let why = format!("Later commits change the same lines: {}", files.join(", "));
                return Ok(Err(("later_commits_conflict", why)));
            }
            TakeBackOutcome::Refused { reason, files } if !files.is_empty() => {
                let why = format!("{reason}: {}", files.join(", "));
                return Ok(Err(("changes_in_the_way", why)));
            }
            TakeBackOutcome::Refused { reason, .. } => {
                return Ok(Err(("take_back_refused", reason)));
            }
        };
        if let Some(reason) = &left {
            let text = format!("Delivery {delivery_id} was taken back, but {reason}");
            self.note(flow_contracts::ActivityLevel::Warning, text)
                .await;
        }
        // A session branch a tidy-up deleted gets no revert: the target was taken back alone.
        // Git has written the revert: a failed read here never keeps the record from being kept.
        let delivery = self.runs.delivery_driver();
        let (repo, branch) = (&req.record.repo, &req.session_branch);
        let gone = matches!(delivery.branch_head(repo, branch).await, Ok(None));
        if gone && req.record.taken_back.is_none() {
            let target = &req.record.target_branch;
            self.note(
                flow_contracts::ActivityLevel::Warning,
                format!(
                    "Delivery {delivery_id} was taken back on {target} only: the session branch \
                 {branch} was tidied away"
                ),
            )
            .await;
        }
        if let Some(mark) = &req.record.taken_back {
            let why = format!(
                "Delivery {delivery_id} was taken back by {}",
                mark.revert_commit
            );
            return Ok(Err(("already_taken_back", why)));
        }
        let mut record = req.record;
        record.taken_back = Some(TakenBackMark {
            revert_commit,
            taken_back_at_utc_ms: now_utc_ms(),
        });
        self.store.db().save_delivery(&record).await?;
        self.mark_taken_back(&record).await?;
        let first = session.turns.first().map(|t| t.id.clone());
        if let Some(turn_id) = session.active_turn_id.clone().or(first).filter(|_| !gone) {
            let title = format!("after taking back {delivery_id}");
            self.commit_documents_out(&turn_id, &title).await;
        }
        Ok(Ok(record))
    }

    /// At start: a take-back logged as started whose record has no mark (the daemon stopped
    /// between Git's revert and keeping the record) is looked up in Git. When the target holds
    /// its revert, the session branch gets its own revert if it missed it (the daemon stopped
    /// between the two refs), through the same path as a second take-back, and the revert is
    /// kept on the record; [`Self::recover_deliveries`] then marks its cards and logs it. A
    /// target without the revert is left alone. A failure is noted and never stops the driver.
    pub(super) async fn recover_take_backs(&self) {
        if let Err(err) = self.try_recover_take_backs().await {
            self.note(
                flow_contracts::ActivityLevel::Warning,
                format!("A take-back could not be reconciled: {err}"),
            )
            .await;
        }
    }

    pub(super) async fn try_recover_take_backs(&self) -> Result<(), DaemonError> {
        let db = self.store.db();
        let mut started = BTreeSet::new();
        for stored in self.replay_session_events().await? {
            if let EventPayload::Session(SessionEvent::DeliveryTakeBackStarted { delivery_id }) =
                stored.payload
            {
                started.insert(delivery_id);
            }
        }
        let records = db.list_session_deliveries(&self.sid).await?;
        let lost: Vec<DeliveryRecord> = (records.into_iter())
            .filter(|r| r.taken_back.is_none() && started.contains(&r.delivery_id))
            .collect();
        let (session, delivery) = (self.session().await?, self.runs.delivery_driver());
        for record in lost {
            let req = take_back_request(&session, record, &self.sid);
            let preview = delivery.preview_take_back(&req).await?;
            if let Some(TakeBackBlocked::AlreadyTakenBack { revert_commit }) = preview.blocked {
                if let TakeBackOutcome::SessionBranchNotReverted { reason, .. } =
                    delivery.take_back(&req).await?
                {
                    let id = &req.record.delivery_id;
                    self.note(
                        flow_contracts::ActivityLevel::Warning,
                        format!("Delivery {id} was taken back, but {reason}"),
                    )
                    .await;
                }
                let mut record = req.record;
                record.taken_back = Some(TakenBackMark {
                    revert_commit,
                    taken_back_at_utc_ms: now_utc_ms(),
                });
                db.save_delivery(&record).await?;
            }
        }
        Ok(())
    }

    /// Marks the Done cards of the taken-back `record` (they stay in Done), then logs its
    /// `DeliveryTakenBack`.
    pub(super) async fn mark_taken_back(&self, record: &DeliveryRecord) -> Result<(), DaemonError> {
        let id = &record.delivery_id;
        let to_mark = cards_to_mark(record, &self.session().await?.cards);
        self.edit(|s| {
            let cards = s.cards.iter_mut().filter(|c| to_mark.contains(&c.id));
            cards.for_each(|c| c.taken_back_delivery_id = Some(id.clone()));
        })
        .await?;
        let session = self.session().await?;
        let marked =
            (session.cards.iter()).filter(|c| c.taken_back_delivery_id.as_ref() == Some(id));
        let event = SessionEvent::DeliveryTakenBack {
            delivery_id: id.clone(),
            revert_commit: record.taken_back.as_ref().map(|m| m.revert_commit.clone()),
            cards: Some(marked.map(|c| c.id.clone()).collect()),
        };
        self.event(event, None).await
    }

    /// Puts taken-back cards (`card_ids`, else every one) from Done back on the Backlog, each
    /// to start again on a fresh branch from the session's head: its own branch, whose work the
    /// take-back reverted, is deleted with its checkout in every Git folder of the session.
    /// Everything is checked first, and a refusal (its code naming the card) changes nothing:
    /// a session that ended any way but `Completed` or has no round left, a card not taken
    /// back, a session branch a
    /// tidy-up deleted, a card running, with commits not in the session, or with uncommitted
    /// changes in its checkout. Then each session branch gets the revert of the delivery it may
    /// have missed (refused `session_not_reverted` when it cannot), so no card branches from
    /// work that was taken back. A branch that moved or is open elsewhere when it is deleted
    /// stops there (the cards before it are put back). A live session takes them at its next
    /// round ([`Self::pick_up_requeued`]), never in the one going on; a `Completed` one is
    /// reopened for its next round.
    pub(super) async fn requeue_taken_back(
        &mut self,
        card_ids: Option<Vec<CardId>>,
    ) -> Result<Result<(), DriverRefusal>, DaemonError> {
        let session = self.session().await?;
        if let Some(why) = requeue_refusal(session.status) {
            return Ok(Err(("session_ended", why.to_owned())));
        }
        // The cards run only in a round the session has left; its limit is never raised.
        if !round_left(&self.state) {
            let why = "This session has used all its rounds; start a new session to redo these \
                       cards";
            return Ok(Err(("no_round_left", why.to_owned())));
        }
        let taken =
            |c: &&SessionCard| c.column == BoardColumn::Done && c.taken_back_delivery_id.is_some();
        let cards: Vec<SessionCard> = match card_ids {
            Some(ids) => {
                let not: Vec<&str> = (ids.iter())
                    .filter(|id| !session.cards.iter().filter(taken).any(|c| &c.id == *id))
                    .map(|id| {
                        let card = session.cards.iter().find(|c| &c.id == id);
                        card.map_or(id.as_str(), |c| c.code.as_str())
                    })
                    .collect();
                if !not.is_empty() {
                    let why = format!("Not taken back, so not put back: {}", not.join(", "));
                    return Ok(Err(("not_taken_back", why)));
                }
                (session.cards.iter().filter(|c| ids.contains(&c.id)))
                    .cloned()
                    .collect()
            }
            None => session.cards.iter().filter(taken).cloned().collect(),
        };
        let delivery = self.runs.delivery_driver();
        // The take-backs of these cards, one per delivery and folder.
        let ids: BTreeSet<&DeliveryId> = (cards.iter())
            .filter_map(|c| c.taken_back_delivery_id.as_ref())
            .collect();
        let records = self.store.db().list_session_deliveries(&self.sid).await?;
        let reqs: Vec<TakeBackRequest> = (records.into_iter())
            .filter(|r| r.taken_back.is_some() && ids.contains(&r.delivery_id))
            .map(|r| take_back_request(&session, r, &self.sid))
            .collect();
        for req in &reqs {
            let (repo, branch) = (&req.record.repo, &req.session_branch);
            if delivery.branch_head(repo, branch).await?.is_none() {
                let why = format!(
                    "The session branch {branch} was tidied away; start a new session to redo \
                     these cards"
                );
                return Ok(Err(("session_branch_gone", why)));
            }
        }
        let repos = card_repos(&self.store, &session).await?;
        // Per card: (repo, its branch, the head counted, its checkout when there is one).
        let mut plans = Vec::with_capacity(cards.len());
        for card in &cards {
            let code = card.code.as_str();
            if self.card_busy(&card.id) {
                let why = format!("Card {code} is running; stop it before putting it back");
                return Ok(Err(("card_running", why)));
            }
            let mut plan = Vec::new();
            let branch = own_card_branch(&self.sid, card);
            let pairs: Vec<(&CardRepo, &String)> = (branch.iter())
                .flat_map(|b| repos.iter().map(move |r| (r, b)))
                .collect();
            for (r, branch) in pairs {
                let bases: Vec<&str> = r.bases.iter().map(String::as_str).collect();
                let Some((head, count)) = delivery.card_commits(&r.repo, branch, &bases).await?
                else {
                    continue;
                };
                if count > 0 {
                    let why = format!(
                        "Card {code}'s branch {branch} holds {count} commit(s) not in the \
                         session; delete or merge them before putting it back"
                    );
                    return Ok(Err(("card_has_commits", why)));
                }
                let dest = (self.store.paths()).card_worktree(&self.sid, &r.folder_id, &card.id);
                let wt = match &dest {
                    Some(dest) => tokio::fs::canonicalize(dest).await.ok(),
                    None => None,
                };
                if let Some(wt) = &wt {
                    let card_ref = format!("refs/heads/{branch}");
                    let clean = clean_card_checkout(&r.repo, wt, &card_ref).await;
                    if !clean.map_err(DaemonError::Unprocessable)? {
                        let why = format!("Card {code}'s checkout has uncommitted changes");
                        return Ok(Err(("uncommitted_changes", why)));
                    }
                }
                plan.push((r.repo.clone(), branch.clone(), head, wt));
            }
            plans.push(plan);
        }
        // A session branch the take-back did not revert (its swap failed, or the daemon stopped
        // between the two refs) gets that revert now, as a second take-back gives it.
        for req in &reqs {
            let left = match delivery.take_back(req).await? {
                TakeBackOutcome::TakenBack { .. } | TakeBackOutcome::AlreadyTakenBack { .. } => {
                    continue;
                }
                TakeBackOutcome::SessionBranchNotReverted { reason, .. }
                | TakeBackOutcome::Refused { reason, .. } => reason,
                TakeBackOutcome::Conflict { files } => {
                    format!("later commits change the same lines: {}", files.join(", "))
                }
            };
            let why = format!(
                "The session branch {} still holds the work of delivery {}: {left}",
                req.session_branch, req.record.delivery_id
            );
            return Ok(Err(("session_not_reverted", why)));
        }
        for (card, plan) in cards.iter().zip(plans) {
            let code = card.code.as_str();
            let mut previous_branch_head = None;
            for (repo, branch, head, wt) in plan {
                if let Some(wt) = wt {
                    let removed = remove_clean_card_worktree(&delivery, &repo, &wt, &branch);
                    removed.await.map_err(DaemonError::Unprocessable)?;
                }
                match delivery.delete_card_branch(&repo, &branch, &head).await {
                    Ok(CardBranchDeletion::Moved) => {
                        let why = format!("Card {code}'s branch {branch} moved; look again");
                        return Ok(Err(("card_branch_moved", why)));
                    }
                    Ok(CardBranchDeletion::Deleted | CardBranchDeletion::Gone) => {}
                    Err(ContractError::InvalidInput(why)) => {
                        let why = format!("Card {code}'s branch {branch}: {why}");
                        return Ok(Err(("card_branch_in_use", why)));
                    }
                    Err(err) => return Err(err.into()),
                }
                previous_branch_head = Some(head);
            }
            // The engine still has the card in Done: it joins at the next round's start.
            let requeued = CardMoveReason::Requeued;
            let moved = self.move_card(
                &card.id,
                requeued,
                Mover::Person,
                None,
                previous_branch_head,
                |s| {
                    for c in s.cards.iter_mut().filter(|c| c.id == card.id) {
                        (c.taken_back_delivery_id, c.branch_name) = (None, None);
                        (c.commits_count, c.branch_gone) = (0, None);
                        c.folder_commits = None;
                    }
                },
            );
            if let Err(refused) = moved.await? {
                return Ok(Err(("not_taken_back", format!("Card {code}: {refused}"))));
            }
        }
        if session.status == SessionStatus::Completed && !cards.is_empty() {
            self.reopen_requeued(&cards).await?;
        }
        Ok(Ok(()))
    }

    /// Reopens a `Completed` session for the `cards` just put back on the Backlog: its next
    /// round, one it has left, starts and they run in it ([`reopen_for_requeued`]).
    pub(super) async fn reopen_requeued(
        &mut self,
        cards: &[SessionCard],
    ) -> Result<(), DaemonError> {
        self.pick_up_requeued().await?;
        let reopened = reopen_for_requeued(self.state.clone());
        let reopened = reopened.map_err(|e| DaemonError::Internal(format!("{e:?}")))?;
        let Some((state, reopen)) = reopened else {
            return Ok(());
        };
        self.state = state;
        let codes: Vec<&str> = cards.iter().map(|c| c.code.as_str()).collect();
        let reason = format!(
            "Round {} started to redo {}, put back on the Backlog after a take-back",
            reopen.round,
            codes.join(", ")
        );
        let ids = cards.iter().map(|c| c.id.clone()).collect();
        let level = flow_contracts::ActivityLevel::Info;
        self.reopen(
            SessionStatus::Completed,
            &reopen,
            (level, reason),
            Some(ids),
        )
        .await
    }

    /// Cards on the Backlog that the engine still has in Done (put back after a take-back)
    /// join it; `true` when any did. Called only where a round ends.
    pub(super) async fn pick_up_requeued(&mut self) -> Result<bool, DaemonError> {
        let session = self.session().await?;
        let mut any = false;
        for card in (session.cards.iter()).filter(|c| c.column == BoardColumn::Backlog) {
            let engine = self.state.cards.iter().find(|c| c.id == card.id);
            if engine.is_some_and(|c| c.column == BoardColumn::Done) {
                let (card_id, to) = (card.id.clone(), BoardColumn::Backlog);
                self.apply(EngineEvent::CardMoved { card_id, to })?;
                any = true;
            }
        }
        Ok(any)
    }

    /// A delivery of the folder succeeded: the conflict-fix cards of that folder no longer
    /// block the session, and a `Completed` session blocked only by them is `Completed` again.
    pub(super) async fn unblock_fixed(&mut self, folder_id: &str) -> Result<(), DaemonError> {
        let Some(blocked) = self.blocked.clone() else {
            return Ok(());
        };
        let mut fixes = BTreeSet::new();
        for stored in self.replay_session_events().await? {
            if let EventPayload::Session(SessionEvent::ConflictFixCardAdded {
                card_id,
                folder_id: of,
                ..
            }) = stored.payload
                && of == folder_id
            {
                fixes.insert(card_id);
            }
        }
        let left: Vec<CardId> = (blocked.iter())
            .filter(|c| !fixes.contains(*c))
            .cloned()
            .collect();
        if left.len() == blocked.len() {
            return Ok(());
        }
        self.blocked = (!left.is_empty()).then_some(left);
        let completed = self.finished && self.ended.is_none();
        let ended = (completed && self.blocked.is_none()).then_some(SessionStatus::Completed);
        let block = self.blocked.clone();
        edit_session_as(
            self.store.db(),
            &self.sid,
            ended,
            Some(&block),
            false,
            |_| Ok(true),
        )
        .await
    }

    /// Merges the folder's target branch into the session branch after a delivery conflicted
    /// (`TargetBroughtIn`), then does what the pure rules say follows: deliver again when the
    /// timing calls for it, or, on a conflict, add a Backlog card that fixes it, selected. A
    /// `Completed` session with a selection gate is reopened with one more round, in which the
    /// card runs once that gate is decided again; without one it is blocked on that card. When
    /// no step of the session takes cards, no card is added and the session stays as it was: the
    /// turn says to settle the files in Git on the session branch. A session that ended any
    /// other way is refused before any Git work.
    pub(super) async fn bring_target_in(
        &mut self,
        folder_id: &str,
    ) -> Result<MergeOutcome, DaemonError> {
        let session = self.session().await?;
        if let Some(why) = bring_target_refusal(session.status) {
            return Err(DaemonError::Unprocessable(why.to_owned()));
        }
        let folder = delivery_folder(&self.store, &session, folder_id).await?;
        let folder = folder.map_err(DaemonError::Unprocessable)?;
        let head = format!("refs/heads/{}^{{commit}}", folder.session_branch);
        let head_commit = git_text(&folder.repo, &["rev-parse", "--verify", &head]).await;
        let branch = SessionBranch {
            name: folder.session_branch.clone(),
            head_commit: head_commit.map_err(DaemonError::Internal)?,
            base_branch: folder.target.clone(),
        };
        let message = format!("Bring {} into {}", folder.target, folder.session_branch);
        let delivery = self.runs.delivery_driver();
        let outcome = delivery
            .bring_target_in(&folder.repo, &branch, &message)
            .await?;
        let brought = SessionEvent::TargetBroughtIn {
            folder_id: folder.id.clone(),
            outcome: outcome.clone(),
        };
        self.event(brought, None).await?;
        let takes_cards = self.state.turns.iter().any(PlannedTurn::per_card);
        // A fix card asks its builder to bring the target in: one on a CLI that cannot run git
        // (Antigravity) never could, so none is added and the person settles it by hand.
        let first_card_step = (self.state.turns.iter().filter(|t| t.per_card()))
            .min_by_key(|t| t.step.order_index)
            .map(|t| t.turn_id.clone());
        let no_git = match first_card_step {
            Some(turn_id) if matches!(outcome, MergeOutcome::Conflict { .. }) => {
                Box::pin(self.writer_without_git(&turn_id)).await
            }
            Some(_) | None => None,
        };
        let takes_cards = takes_cards && no_git.is_none();
        let (card_id, code) = match &outcome {
            MergeOutcome::Conflict { files } if takes_cards => {
                // After a squash the target itself would merge from before the first delivery.
                let meeting = meeting_branch_name(&folder.session_branch);
                let mut merge_from = folder.target.clone();
                if let Some(name) = meeting {
                    let full = format!("refs/heads/{name}");
                    let args = ["rev-parse", "--verify", "--quiet", full.as_str()];
                    if git_text(&folder.repo, &args).await.is_ok() {
                        merge_from = name;
                    }
                }
                let db = self.store.db();
                let added = add_fix_card(db, &session, &folder, files, &merge_from).await?;
                // The fix card is new work: the estimate takes it in.
                Box::pin(self.refresh_estimate()).await;
                added
            }
            MergeOutcome::Conflict { .. }
            | MergeOutcome::Merged { .. }
            | MergeOutcome::NothingToMerge => (CardId::generate(), String::new()),
        };
        let status = session.status;
        let stepped = engine_bring_target_in(
            self.state.clone(),
            &outcome,
            status,
            card_id.clone(),
            code,
            takes_cards,
        );
        let (state, step) = stepped.map_err(|e| DaemonError::Internal(format!("{e:?}")))?;
        self.state = state;
        match step {
            BringTargetStep::DeliverAgain => {
                let merged = [DeliveryTrigger::CardMerged { regression: false }];
                if Box::pin(self.due(&session, &folder.id, &merged)).await? {
                    let delivery_id = DeliveryId::new(generate_prefixed_ulid("dlv"));
                    self.deliver_folder(delivery_id, &folder.id).await?;
                }
            }
            BringTargetStep::FixConflicts {
                reopen: Some(reopen),
                ..
            } => {
                let (max_rounds, target) = (reopen.max_rounds, &folder.target);
                let reason = format!(
                    "Round {max_rounds} added to fix the conflict brought in from {target}"
                );
                let level = flow_contracts::ActivityLevel::Warning;
                self.reopen(status, &reopen, (level, reason), None).await?;
            }
            BringTargetStep::FixConflicts { reopen: None, .. }
                if status == SessionStatus::Completed =>
            {
                self.blocked = Some(vec![card_id]);
                let block = self.blocked.clone();
                let db = self.store.db();
                edit_session_as(db, &self.sid, None, Some(&block), false, |s| {
                    s.status = SessionStatus::BlockedNeedsYou;
                    Ok(true)
                })
                .await?;
            }
            BringTargetStep::SettleByHand { files } => {
                let (target, branch) = (&folder.target, &folder.session_branch);
                let files = files.join(", ");
                let why = match &no_git {
                    Some(cli) => format!("{cli} cannot merge branches"),
                    None => "No step of this flow takes cards".to_owned(),
                };
                self.note(
                    flow_contracts::ActivityLevel::HeldUp,
                    format!(
                        "{target} conflicts with {branch} in {files}. {why}, so no card was added. \
                     Settle it in Git on {branch}, then deliver again."
                    ),
                )
                .await;
            }
            BringTargetStep::FixConflicts { reopen: None, .. } => {}
        }
        Ok(outcome)
    }

    /// Reopens a `Completed` session for its fix card, or for the cards put back on the Backlog
    /// (`requeued_cards`), for `reason` (said on the turn at its `level`): `SessionReopened` is logged first, then the session
    /// gets its added round (in the stored snapshot too) and goes on; for a fix card the
    /// selection gate opens again in that round.
    pub(super) async fn reopen(
        &mut self,
        status: SessionStatus,
        reopen: &Reopen,
        (level, reason): (flow_contracts::ActivityLevel, String),
        requeued_cards: Option<Vec<CardId>>,
    ) -> Result<(), DaemonError> {
        let now = Lifecycle {
            status,
            pause_reason: None,
            finishing_runs: 0,
        };
        let next = transition(&now, &LifecycleRequest::Reopen, &self.state);
        let next = next.map_err(|e| DaemonError::Unprocessable(format!("{e:?}")))?;
        let (max_rounds, round) = (reopen.max_rounds, reopen.round);
        let reopened = SessionEvent::SessionReopened {
            session_id: self.sid.clone(),
            max_rounds,
            reason: reason.clone(),
            requeued_cards,
        };
        self.event(reopened, None).await?;
        (self.finished, self.ended, self.ends_tree) = (false, None, false);
        self.reopened_at = Some(now_utc_ms());
        let db = self.store.db();
        db.raise_snapshot_max_rounds(&self.sid, max_rounds).await?;
        self.edit(|s| {
            s.status = next.status;
            s.finished_by_user_at_utc_ms = None;
            s.current_round = round;
            if let Some(snapshot) = s.launch_snapshot.as_mut() {
                snapshot.max_rounds = Some(max_rounds);
            }
            let now = now_utc_ms();
            let turn = s.turns.iter_mut().find(|t| t.id == reopen.turn_id);
            if let Some(t) = turn {
                t.activity
                    .push(make_activity_item_at(level, reason.clone(), now));
            }
        })
        .await?;
        self.event(SessionEvent::RoundStarted { round }, None)
            .await?;
        for command in decide(&self.state) {
            // Boxed: a reopen runs inside a route's command (`serve` -> `carry_out`), not inside
            // another `exec`; there is one `exec` on this path, but a debug build keeps a copy of
            // a callee's future in each caller above it, so it is kept on the heap.
            Box::pin(self.exec(command)).await?;
        }
        Ok(())
    }
}

/// A Git folder of the session ready for a delivery: its session branch was made from the
/// target branch the session was launched with, the only branch its work is delivered to.
pub(super) struct DeliveryFolder {
    pub(super) id: String,
    pub(super) label: String,
    pub(super) repo: PathBuf,
    pub(super) target: String,
    pub(super) session_branch: String,
}

/// A Git folder of the session where its cards have branches: the repository and the branches
/// a card's commits count against (the session branch, then the target it was launched with).
pub(crate) struct CardRepo {
    pub(crate) folder_id: String,
    pub(crate) repo: PathBuf,
    pub(crate) bases: Vec<String>,
}

/// The session's writable Git folders that have a binding.
pub(crate) async fn card_repos(
    store: &WorkspaceStore,
    session: &Session,
) -> Result<Vec<CardRepo>, DaemonError> {
    let folders = session_folders(store, session).await?;
    let git = (folders.into_iter())
        .filter(|f| f.access == FolderAccessMode::ReadWrite && f.is_git_repo == Some(true));
    Ok(git
        .filter_map(|f| {
            let binding =
                (session.folder_bindings.iter().flatten()).find(|b| b.folder_id == f.id)?;
            let bases = [&binding.session_branch, &binding.target_branch];
            let bases = bases.into_iter().flatten().cloned().collect();
            Some(CardRepo {
                folder_id: f.id,
                repo: f.path,
                bases,
            })
        })
        .collect())
}

/// The card's own branch: the one it recorded, when it is the name the app gives it.
pub(crate) fn own_card_branch(sid: &SessionId, card: &SessionCard) -> Option<String> {
    let name = card_branch_name(sid, &card.code)?;
    (card.branch_name.as_deref() == Some(name.as_str())).then_some(name)
}

/// The project's folders the session works in: those its bindings name (all without any).
pub(crate) async fn session_folders(
    store: &WorkspaceStore,
    session: &Session,
) -> Result<Vec<LinkedFolder>, DaemonError> {
    let folders = load_probed_project_folders(store, session.project_id.as_ref(), 0).await;
    let folders = folders.map_err(|e| DaemonError::Internal(e.0.detail))?;
    let bindings = session.folder_bindings.as_deref().unwrap_or_default();
    let bound =
        |f: &LinkedFolder| bindings.is_empty() || bindings.iter().any(|b| b.folder_id == f.id);
    Ok(folders.into_iter().filter(bound).collect())
}

/// The session's folder `folder_id` as a delivery works on it, or why it cannot be delivered.
/// The target is only ever the one its binding recorded at launch, never the branch the
/// checkout has open now.
pub(super) async fn delivery_folder(
    store: &WorkspaceStore,
    session: &Session,
    folder_id: &str,
) -> Result<Result<DeliveryFolder, String>, DaemonError> {
    let folders = session_folders(store, session).await?;
    let Some(folder) = folders.into_iter().find(|f| f.id == folder_id) else {
        return Ok(Err(format!(
            "'{folder_id}' is not a folder of this session"
        )));
    };
    let binding = (session.folder_bindings.iter().flatten()).find(|b| b.folder_id == folder.id);
    let session_branch = binding.and_then(|b| b.session_branch.clone());
    let target = binding.and_then(|b| b.target_branch.clone());
    let why = if folder.access != FolderAccessMode::ReadWrite {
        "it is read-only"
    } else if folder.is_git_repo != Some(true) {
        "it is not a Git repository"
    } else if session_branch.is_none() {
        "no step has worked in it yet, so it has no session branch"
    } else if target.is_none() {
        "the session recorded no target branch for it at launch"
    } else {
        ""
    };
    Ok(match (session_branch, target) {
        (Some(session_branch), Some(target)) if why.is_empty() => Ok(DeliveryFolder {
            id: folder.id,
            label: folder.label,
            repo: folder.path,
            target,
            session_branch,
        }),
        (Some(_) | None, Some(_) | None) => {
            Err(format!("{} was not delivered: {why}", folder.label))
        }
    })
}

/// What taking `record` back asks of the delivery driver: its folder's session branch and the
/// message of the revert commits.
pub(crate) fn take_back_request(
    session: &Session,
    record: DeliveryRecord,
    sid: &SessionId,
) -> TakeBackRequest {
    let message = format!("Take back {}: {}", record.delivery_id, session.title);
    TakeBackRequest {
        session_branch: take_back_branch(session, &record, sid),
        record,
        message,
    }
}

/// The session branch of the folder `record` delivered: its binding's, else the session's name.
pub(crate) fn take_back_branch(
    session: &Session,
    record: &DeliveryRecord,
    sid: &SessionId,
) -> String {
    let binding = (session.folder_bindings.iter().flatten())
        .find(|b| Some(&b.folder_id) == record.folder_id.as_ref());
    (binding.and_then(|b| b.session_branch.clone())).unwrap_or_else(|| session_branch_name(sid))
}

/// What the delivery rules see of one folder of the session: its `Done` cards not taken back,
/// which of them a delivery not taken back brought into the target, and how the folder's last
/// delivery ended. The session counts as completed once it is, or while it is completing.
/// Until the flows have an Integration step, no card is a regression or verified. The change
/// sets of steps without a card count as undelivered work until a delivery brings them, and a
/// step of this round with a change in the folder whose review is open holds the folder back.
/// The driver decides with it and the delivery status bar's read shows it, so the two never
/// disagree.
pub(crate) fn delivery_view(
    session: &Session,
    records: &[DeliveryRecord],
    last: &BTreeMap<String, DeliveryOutcome>,
    (changes, open_gates): &(Vec<ChangeSetRecord>, Vec<OpenGate>),
    folder_id: &str,
    completing: bool,
) -> DeliveryView {
    let has_integration = session
        .launch_snapshot
        .as_ref()
        .and_then(|snap| session_run_graph(snap).ok().map(|g| (g, &snap.flow.turns)))
        .is_some_and(|(graph, steps)| {
            let steps: Vec<FlowTurnDef> = turn_steps(&session.turns, steps)
                .into_iter()
                .filter_map(|(t, s)| (t.status != TurnStatus::Skipped).then_some(s).flatten())
                .cloned()
                .collect();
            integration_step(&graph, &steps).is_some()
        });
    let mut verified_ids: BTreeSet<CardId> = BTreeSet::new();
    for int_card in &session.cards {
        if int_card.kind != Some(CardKind::Integration) || int_card.column != BoardColumn::Done {
            continue;
        }
        let mut visited: BTreeSet<CardId> = BTreeSet::new();
        let mut stack: Vec<CardId> = vec![int_card.id.clone()];
        while let Some(cur_id) = stack.pop() {
            if !visited.insert(cur_id.clone()) {
                continue;
            }
            verified_ids.insert(cur_id.clone());
            if let Some(cur) = session.cards.iter().find(|c| c.id == cur_id)
                && cur.column == BoardColumn::Done
                && matches!(cur.kind, Some(CardKind::Integration | CardKind::Regression))
            {
                for rel_id in cur.related_card_ids.iter().flatten() {
                    if !visited.contains(rel_id)
                        && session
                            .cards
                            .iter()
                            .any(|c| &c.id == rel_id && c.round <= int_card.round)
                    {
                        stack.push(rel_id.clone());
                    }
                }
            }
        }
    }
    let verified_by = |card: &SessionCard| verified_ids.contains(&card.id);
    let delivered = delivered_cards(records, folder_id);
    let cards = done_cards(session, folder_id, &delivered).map(|card| DeliveryCard {
        delivered: delivered.contains(&card.id),
        id: card.id.clone(),
        regression: card.kind == Some(CardKind::Regression),
        verified: verified_by(card),
    });
    DeliveryView {
        policy: session.delivery_policy,
        cards: cards.collect(),
        last_outcome: last.get(folder_id).cloned(),
        has_integration,
        completed: completing || session.status == SessionStatus::Completed,
        undelivered_changes: u32::try_from(
            undelivered_change_sets(changes, records, folder_id).len(),
        )
        .unwrap_or(u32::MAX),
        review_waits: review_holding_delivery(
            open_gates,
            changes,
            folder_id,
            session.current_round,
        ),
    }
}

/// What the delivery rules read of a session's steps: its change sets, oldest first, and its
/// gates still open. Read from the store alone.
pub(crate) async fn step_work(
    db: &WorkspaceDb,
    sid: &SessionId,
) -> Result<(Vec<ChangeSetRecord>, Vec<OpenGate>), DaemonError> {
    let gates = db.list_gates(Some(sid)).await?.into_iter();
    let open = gates
        .filter_map(|(gate, open)| open.then_some(gate))
        .collect();
    Ok((db.list_change_sets(sid).await?, open))
}

/// The folder's change sets that no delivery brought. One whose delivery was taken back is not
/// waiting either: the take-back took its work off the session branch.
pub(crate) fn undelivered_change_sets(
    changes: &[ChangeSetRecord],
    records: &[DeliveryRecord],
    folder_id: &str,
) -> Vec<ChangeSetId> {
    let brought = engine_delivered_change_sets(records, folder_id);
    (changes.iter())
        .filter(|c| c.folder_id == folder_id && !brought.contains_key(&c.id))
        .map(|c| c.id.clone())
        .collect()
}

/// The folder's change sets that a delivery not taken back brought into its target, oldest
/// first.
pub(crate) fn delivered_change_sets(
    changes: &[ChangeSetRecord],
    records: &[DeliveryRecord],
    folder_id: &str,
) -> Vec<ChangeSetId> {
    let brought = engine_delivered_change_sets(records, folder_id);
    (changes.iter())
        .filter(|c| c.folder_id == folder_id)
        .filter(|c| {
            brought
                .get(&c.id)
                .is_some_and(|(_, taken_back)| !taken_back)
        })
        .map(|c| c.id.clone())
        .collect()
}

/// Whether the card's work was merged into the session branch in `folder_id`: its merge there
/// recorded a head. A card whose loop ended with nothing to commit, a clean Integration card, or
/// a card of another folder has none there: it has nothing to land in that folder.
pub(super) fn merged_in(card: &SessionCard, folder_id: &str) -> bool {
    (card.folder_commits.iter().flatten())
        .any(|fc| fc.folder_id == folder_id && fc.merged_head_sha.is_some())
}

/// The `Done` cards of `folder_id` a delivery counts: those whose work was merged there (see
/// [`merged_in`]) and those a delivery not taken back brought (`delivered`), taken-back ones
/// left out.
pub(super) fn done_cards<'a>(
    session: &'a Session,
    folder_id: &'a str,
    delivered: &'a BTreeSet<CardId>,
) -> impl Iterator<Item = &'a SessionCard> + 'a {
    (session.cards.iter()).filter(move |c| {
        c.column == BoardColumn::Done
            && c.taken_back_delivery_id.is_none()
            && (merged_in(c, folder_id) || delivered.contains(&c.id))
    })
}

/// The cards whose work a delivery not taken back brought into the folder's target.
pub(super) fn delivered_cards(records: &[DeliveryRecord], folder_id: &str) -> BTreeSet<CardId> {
    (records.iter())
        .filter(|r| r.folder_id.as_deref() == Some(folder_id) && r.taken_back.is_none())
        .flat_map(|r| r.cards.clone().unwrap_or_default())
        .collect()
}

/// How the latest delivery of each folder ended, from the session's log.
pub(crate) async fn last_outcomes(
    db: &WorkspaceDb,
    sid: &SessionId,
) -> Result<BTreeMap<String, DeliveryOutcome>, DaemonError> {
    let filter = EventFilter {
        session_id: Some(sid.clone()),
        run_id: None,
    };
    let (mut folder_of, mut last) = (BTreeMap::new(), BTreeMap::new());
    for stored in db.event_store().replay(&filter, 0, u32::MAX).await? {
        let EventPayload::Session(event) = stored.payload else {
            continue;
        };
        if let SessionEvent::DeliveryStarted {
            delivery_id,
            folder_id,
            ..
        } = event
        {
            folder_of.insert(delivery_id, folder_id);
        } else if let SessionEvent::DeliveryFinished {
            delivery_id,
            outcome,
        } = event
            && let Some(folder_id) = folder_of.get(&delivery_id)
        {
            last.insert(folder_id.clone(), outcome);
        }
    }
    Ok(last)
}

/// Deletes the session's app branches of the folder that are proven merged into its target
/// and that the session no longer works on (until it has ended, completed, stopped or
/// otherwise: its session branch and open cards), and those of every session inside it, each
/// attempt's (a session inside is tidied with its top, never alone); logs `BranchesTidied` and
/// returns them. A session branch whose work reached the target only as a squash is deleted
/// only when the person `asked`.
pub(super) async fn tidy_folder(
    db: &WorkspaceDb,
    delivery: &GitDeliveryDriver,
    session: &Session,
    folder: &DeliveryFolder,
    asked: bool,
) -> Result<Vec<String>, DaemonError> {
    let mut names = tidy_names(session, folder.session_branch.clone());
    for inside in db.session_tree(&session.id, None).await?.iter().skip(1) {
        let binding = (inside.folder_bindings.iter().flatten()).find(|b| b.folder_id == folder.id);
        let own = binding.and_then(|b| b.session_branch.clone());
        names.extend(tidy_names(
            inside,
            own.unwrap_or_else(|| session_branch_name(&inside.id)),
        ));
    }
    let deleted = delivery
        .tidy_branches_asked(&folder.repo, &folder.target, &names, asked)
        .await?;
    if !deleted.is_empty() {
        let tidied = SessionEvent::BranchesTidied {
            folder_id: folder.id.clone(),
            deleted: deleted.clone(),
        };
        let new = NewEvent::session(session.id.clone(), None, tidied);
        db.event_store().append(new).await?;
    }
    Ok(deleted)
}

/// The app branches of `session` a tidy-up may delete in a folder: `own` (its session branch
/// there) and its cards' branches, except those it still works on (until it has ended) and those
/// of an unfinished card the user keeps.
pub(super) fn tidy_names(session: &Session, own: String) -> Vec<String> {
    let open: Vec<&str> = (session.cards.iter())
        .filter(|c| c.column != BoardColumn::Done)
        .map(|c| c.code.as_str())
        .collect();
    let in_use = if is_ended(session.status) {
        BTreeSet::new()
    } else {
        branches_in_use(&session.id, &open)
    };
    let kept =
        |c: &&SessionCard| c.keep_unfinished_branch == Some(true) && c.column != BoardColumn::Done;
    let cards = session.cards.iter().filter(|c| !kept(c));
    let meeting = meeting_branch_name(&own);
    let names = std::iter::once(own)
        .chain(meeting)
        .chain(cards.filter_map(|c| c.branch_name.clone()));
    names.filter(|n| !in_use.contains(n)).collect()
}

/// One line of a delivery message: its words on one line, at most `max` characters.
pub(super) fn one_line(text: &str, max: usize) -> String {
    let words = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if words.chars().count() <= max {
        return words;
    }
    let cut: String = words.chars().take(max.saturating_sub(1)).collect();
    format!("{}…", cut.trim_end())
}

/// The folder's `Done` cards that no delivery in `records` not taken back brought: what its
/// next delivery lands.
pub(crate) fn landing_cards<'a>(
    session: &'a Session,
    folder_id: &str,
    records: &[DeliveryRecord],
) -> Vec<&'a SessionCard> {
    let landed = delivered_cards(records, folder_id);
    (session.cards.iter())
        .filter(|c| c.column == BoardColumn::Done && c.taken_back_delivery_id.is_none())
        .filter(|c| merged_in(c, folder_id) && !landed.contains(&c.id))
        .collect()
}

/// The message of a delivery's one commit (decision 3, squash on delivery) that lands `cards`.
/// With `one_card` and one card (a card landing on Done): its code and title, its brief, and the
/// acceptance criteria it met. Otherwise the session's title, then what it did in words: its
/// finished steps with their agents (latest round of each) and `cards`. Never an engine
/// checkpoint or a hidden ref; the driver adds the trailers (and makes the text safe above them).
pub(crate) fn delivery_message(
    session: &Session,
    cards: &[&SessionCard],
    one_card: bool,
) -> String {
    const MAX_LINES: usize = 40;
    if let (true, [card]) = (one_card, cards) {
        return card_message(card, MAX_LINES);
    }
    let title = one_line(&session.title, 72);
    let mut message = if title.is_empty() {
        "Prometheon session".to_owned()
    } else {
        title
    };
    let mut steps: Vec<(&str, Vec<&str>)> = Vec::new();
    let mut turns: Vec<_> = (session.turns.iter())
        .filter(|t| t.status == TurnStatus::Done)
        .collect();
    turns.sort_by_key(|t| (t.order_index, std::cmp::Reverse(t.round)));
    for turn in turns {
        if steps.iter().any(|(title, _)| *title == turn.title.as_str()) {
            continue;
        }
        let mut agents: Vec<&str> = Vec::new();
        for agent in &turn.agents {
            let name = agent.agent_name.trim();
            if !name.is_empty() && !agents.contains(&name) {
                agents.push(name);
            }
        }
        steps.push((turn.title.as_str(), agents));
    }
    let cards: Vec<String> = (cards.iter())
        .map(|c| one_line(&format!("{}: {}", c.code, c.title), 100))
        .collect();
    let mut section = |heading: &str, lines: Vec<String>| {
        if lines.is_empty() {
            return;
        }
        message.push_str("\n\n");
        message.push_str(heading);
        for line in lines.iter().take(MAX_LINES) {
            message.push_str("\n- ");
            message.push_str(line);
        }
        if lines.len() > MAX_LINES {
            let more = lines.len() - MAX_LINES;
            message.push_str("\n- and ");
            message.push_str(&more.to_string());
            message.push_str(" more");
        }
    };
    let steps = (steps.into_iter())
        .map(|(title, agents)| match agents.as_slice() {
            [] => one_line(title, 100),
            _ => one_line(&format!("{title} ({})", agents.join(", ")), 100),
        })
        .collect();
    section("Steps:", steps);
    section("Cards:", cards);
    message
}

/// The message of the commit that lands one card: `CODE: title`, then its brief (at most
/// `max_lines` lines), then "Acceptance criteria met:" with one line per criterion.
fn card_message(card: &SessionCard, max_lines: usize) -> String {
    let mut message = one_line(&format!("{}: {}", card.code, card.title), 72);
    let brief: Vec<&str> = (card.brief.lines().map(str::trim_end))
        .skip_while(|l| l.trim().is_empty())
        .take(max_lines)
        .collect();
    let brief = brief.join("\n");
    if !brief.trim().is_empty() {
        message.push_str("\n\n");
        message.push_str(brief.trim_end());
    }
    let criteria: Vec<String> = (card.acceptance_criteria.iter())
        .flat_map(|c| c.lines())
        .map(|l| l.trim().trim_start_matches(['-', '*']).trim())
        .filter(|l| !l.is_empty())
        .take(max_lines)
        .map(|l| one_line(l, 100))
        .collect();
    if !criteria.is_empty() {
        message.push_str("\n\nAcceptance criteria met:");
        for line in criteria {
            message.push_str("\n- ");
            message.push_str(&line);
        }
    }
    message
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// A Done card of `folder` (or of no folder) merged in the folders of `merged`.
    fn card(
        code: &str,
        folder: Option<&str>,
        merged: &[&str],
    ) -> Result<SessionCard, serde_json::Error> {
        let commits: Vec<_> = (merged.iter())
            .map(|f| json!({"folder_id": f, "reviewed_sha": "r", "merged_base_sha": "b", "merged_head_sha": "h"}))
            .collect();
        serde_json::from_value(json!({"id": format!("crd_{code}"), "session_id": "ses_1",
            "code": code, "title": format!("Title {code}"), "brief": "Brief", "column": "Done",
            "folder_id": folder, "tags": [], "depends_on_codes": [], "author_name": "Person",
            "round": 1, "iteration": 1, "max_iterations": 3, "size": "M", "commits_count": 1,
            "passed_qa_first_try": true, "sent_back_count": 0, "total_tokens": 0,
            "updated_at_utc_ms": 0, "folder_commits": commits}))
    }

    fn session(cards: Vec<SessionCard>, policy: &str) -> Result<Session, serde_json::Error> {
        let mut session: Session = serde_json::from_value(json!({
            "id": "ses_1", "project_id": null, "project_name": "p", "title": "The session",
            "brief": "", "status": "Running", "yolo_enabled": false, "delivered_round": 0,
            "current_round": 1, "delivery_policy": policy, "commit_author_mode": "KeepAgentName",
            "active_turn_id": null, "linked_run_id": null, "turns": [], "cards": [],
            "timeline": [], "assets": [], "created_at_utc_ms": 0, "updated_at_utc_ms": 0,
        }))?;
        session.cards = cards;
        Ok(session)
    }

    fn record(cards: &[&str]) -> Result<DeliveryRecord, serde_json::Error> {
        let ids: Vec<String> = cards.iter().map(|c| format!("crd_{c}")).collect();
        serde_json::from_value(json!({"delivery_id": "dlv_1", "repo": "/r",
            "target_branch": "main", "previous_head": "a", "delivered_head": "b",
            "delivered_at_utc_ms": 1, "session_id": "ses_1", "folder_id": "fld_a", "cards": ids}))
    }

    fn view_ids(
        session: &Session,
        records: &[DeliveryRecord],
        folder: &str,
    ) -> Vec<(String, bool)> {
        let steps = (Vec::new(), Vec::new());
        let view = delivery_view(session, records, &BTreeMap::new(), &steps, folder, false);
        (view.cards.into_iter())
            .map(|c| (c.id.as_str().to_owned(), c.delivered))
            .collect()
    }

    /// A Done card whose merge recorded no head in a folder (its work was already there, or it
    /// ran in another folder) has nothing to land there: it neither waits to land nor names
    /// that folder's commit. A card a kept delivery brought stays delivered.
    #[test]
    fn a_done_card_counts_only_in_the_folders_its_merge_reached() -> TestResult {
        let s = session(
            vec![
                card("A", Some("fld_a"), &["fld_a"])?,
                card("N", Some("fld_a"), &[])?,
                card("X", None, &["fld_b"])?,
                card("O", Some("fld_a"), &[])?,
            ],
            "AfterEachCard",
        )?;
        let kept = [record(&["O"])?];
        assert_eq!(
            view_ids(&s, &kept, "fld_a"),
            [("crd_A".to_owned(), false), ("crd_O".to_owned(), true)]
        );
        assert_eq!(view_ids(&s, &kept, "fld_b"), [("crd_X".to_owned(), false)]);
        let codes = |folder: &str| -> Vec<String> {
            (landing_cards(&s, folder, &kept).into_iter())
                .map(|c| c.code.clone())
                .collect()
        };
        assert_eq!(codes("fld_a"), ["A"]);
        assert_eq!(codes("fld_b"), ["X"]);
        Ok(())
    }

    /// One card landing after each card is named for the card; with a step's change riding
    /// along (or another timing) the delivery is named for the session and lists its cards.
    #[test]
    fn only_a_card_landing_alone_is_named_for_it() -> TestResult {
        let s = session(vec![card("A", Some("fld_a"), &["fld_a"])?], "AfterEachCard")?;
        let cards: Vec<&SessionCard> = s.cards.iter().collect();
        let alone = delivery_message(&s, &cards, true);
        assert!(alone.starts_with("A: Title A\n\nBrief"), "{alone}");
        let along = delivery_message(&s, &cards, false);
        assert!(
            along.starts_with("The session") && along.contains("A: Title A"),
            "{along}"
        );
        Ok(())
    }
}
