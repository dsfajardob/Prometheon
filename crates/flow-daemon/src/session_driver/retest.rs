//! Re-testing merged code (W7-RETEST): right before a card may land (and once earlier, at the
//! end of its build, before anyone reviews it), the work that landed on the session branch
//! while the card was built is merged into the card's own branch and the folder's check
//! command runs there. A pass lands it, with the tree it tested; a failure sends it back to
//! its builder. Nothing runs when nothing landed the card lacks; no agent runs for the re-test.

use std::path::Path;

use flow_contracts::{
    ActivityLevel, BringInOutcome, BringSessionInRequest, CardId, CardRetest, CardRetestState,
    CheckCommandEvidence, CommitAuthorMode, DeliveryDriver, LinkedFolder, NodeId, OutputKind,
    RetestNotRun, RetestOutcome, RunId, Session, SessionEvent, SessionFolderOffer, TurnId,
    card_branch_name, now_utc_ms,
};
use flow_engine::readme_check::readme_test_command;
use flow_engine::session_engine::retest::{
    CHECK_TIMEOUT_SECS, LANDED_LOG_FORMAT, RetestEntry, RetestFacts, RetestPlan, check_end_words,
    landed_cards, landed_words, not_retested_note, retest_brief, retest_finished_line, retest_plan,
    retest_started_line,
};
use futures_util::future::BoxFuture;

use crate::{
    error::DaemonError, event_store::scoped_ev, sessions_db::make_activity_item_at,
    test_results_db::RetestCheck,
};

use super::{
    Driver,
    git_merge::{
        CardMerge, DoneMerge, MergeRefusal, Refusal, card_checkout, git_out, git_text, merge_trees,
        retest_merge_refusal,
    },
    pass::edit_session_logged,
};

/// What a re-test decided for one (card, folder).
pub(super) enum Retested {
    /// The card may land: its merge lands only this head of its branch (the one tested, or read
    /// when nothing needed testing); `None` when it has no branch there.
    Lands(Option<String>),
    /// It must not land: the landed work conflicts, or the check command failed on it.
    Refused(Refusal),
}

/// What runs right before each card's merges, with each folder's session head as the checks
/// saw it (the re-test; `forced`: run it whatever Git says): a refusal stops the merges there
/// as a failed merge does.
pub(super) trait BeforeMerge: Send {
    fn before_merge<'a>(
        &'a mut self,
        m: &'a CardMerge,
        session_head: &'a str,
        forced: bool,
    ) -> BoxFuture<'a, Result<Retested, DaemonError>>;
}

/// Nothing before a merge (tests of the merge itself).
#[cfg(test)]
pub(super) struct NoRetest;

#[cfg(test)]
impl BeforeMerge for NoRetest {
    fn before_merge<'a>(
        &'a mut self,
        _: &'a CardMerge,
        _: &'a str,
        _: bool,
    ) -> BoxFuture<'a, Result<Retested, DaemonError>> {
        Box::pin(async { Ok(Retested::Lands(None)) })
    }
}

impl BeforeMerge for Driver {
    fn before_merge<'a>(
        &'a mut self,
        m: &'a CardMerge,
        session_head: &'a str,
        forced: bool,
    ) -> BoxFuture<'a, Result<Retested, DaemonError>> {
        Box::pin(self.retest_card_folder(m, Some(session_head), None, forced))
    }
}

/// The card's head in `m`'s repository, and the session branch's (`known` when the caller
/// read it), or `None` when the card has no branch there.
async fn heads(m: &CardMerge, known: Option<&str>) -> Result<Option<(String, String)>, String> {
    let card_ref = format!("refs/heads/{}^{{commit}}", m.card_branch);
    let Ok(card_head) = git_text(&m.repo, &["rev-parse", "--verify", "--quiet", &card_ref]).await
    else {
        return Ok(None);
    };
    let session_head = if let Some(head) = known {
        head.to_owned()
    } else {
        let session_ref = format!("refs/heads/{}^{{commit}}", m.session_branch);
        git_text(&m.repo, &["rev-parse", "--verify", &session_ref]).await?
    };
    Ok(Some((session_head, card_head)))
}

/// The check command `m`'s folder is offered: the one test command the README.md on its session
/// branch names ([`readme_test_command`]), when it holds no secret. Read only, never run.
pub(super) async fn readme_offer(m: &CardMerge) -> Option<SessionFolderOffer> {
    let readme = format!("refs/heads/{}:README.md", m.session_branch);
    let text = git_text(&m.repo, &["show", &readme]).await.ok()?;
    let command = readme_test_command(&text)?;
    crate::definitions::ensure_no_secret(&command).ok()?;
    Some(SessionFolderOffer {
        folder_id: m.folder_id.clone(),
        check_command: command,
    })
}

/// Puts `offer` as the check command offered for `folder_id` (`None`: none is), in place of the
/// one it had; `false` when that changes nothing.
fn put_offer(s: &mut Session, folder_id: &str, offer: Option<&SessionFolderOffer>) -> bool {
    let had = (s.check_offers.as_deref().into_iter().flatten()).find(|o| o.folder_id == folder_id);
    if had == offer {
        return false;
    }
    let offers = s.check_offers.get_or_insert_with(Box::default);
    offers.retain(|o| o.folder_id != folder_id);
    offers.extend(offer.cloned());
    if offers.is_empty() {
        s.check_offers = None;
    }
    true
}

/// Whether `a` is `b` or an ancestor of it.
async fn is_ancestor(repo: &Path, a: &str, b: &str) -> bool {
    git_text(repo, &["merge-base", "--is-ancestor", a, b])
        .await
        .is_ok()
}

/// The card head the session branch's last squash of card `m` took (squashed cards only).
async fn squashed_head(m: &CardMerge, session_head: &str) -> Result<Option<String>, String> {
    if m.mode != CommitAuthorMode::UseGitConfig {
        return Ok(None);
    }
    let squashed =
        flow_git_cas::delivery::squashed_card_head(&m.repo, session_head, &m.card_branch);
    squashed.await.map_err(|e| e.to_string())
}

/// Where merging the session head into the card merges from, as the card's own merge does: a
/// squashed card from the head its last squash took (when the card still holds it), else where
/// the two branches meet.
async fn retest_base(m: &CardMerge, session_head: &str, card_head: &str) -> Result<String, String> {
    if let Some(from) = squashed_head(m, session_head).await?
        && is_ancestor(&m.repo, &from, card_head).await
    {
        return Ok(from);
    }
    git_text(&m.repo, &["merge-base", session_head, card_head]).await
}

/// Whether card `m` has nothing to land in its folder, as its own merge would find
/// (`NothingToMerge`): its head is in the session branch already, its last squash took this
/// very head, or merging it changes no file there (a card with no commits in this folder, or
/// one that landed earlier in this pass). A conflict is left to the merge.
async fn nothing_to_land(
    m: &CardMerge,
    session_head: &str,
    card_head: &str,
) -> Result<bool, String> {
    if is_ancestor(&m.repo, card_head, session_head).await {
        return Ok(true);
    }
    let squashed = squashed_head(m, session_head).await?;
    if squashed.as_deref() == Some(card_head) {
        return Ok(true);
    }
    let base = match squashed {
        Some(from) if is_ancestor(&m.repo, &from, card_head).await => from,
        Some(_) | None => git_text(&m.repo, &["merge-base", session_head, card_head]).await?,
    };
    match merge_trees(&m.repo, &base, session_head, card_head, false).await? {
        Err(_) => Ok(false),
        Ok(tree) => {
            let session_tree = format!("{session_head}^{{tree}}");
            Ok(git_text(&m.repo, &["rev-parse", &session_tree]).await? == tree)
        }
    }
}

/// What Git says of the card against the session head, reading only: the session branch holds
/// nothing the card lacks (or merging it changes no file of the card), the files that would
/// conflict, or work to bring in (`moved`).
enum Gain {
    Nothing,
    Conflict,
    Moved,
}

async fn session_gain(
    m: &CardMerge,
    base: &str,
    session_head: &str,
    card_head: &str,
) -> Result<Gain, String> {
    if is_ancestor(&m.repo, session_head, card_head).await {
        return Ok(Gain::Nothing);
    }
    match merge_trees(&m.repo, base, card_head, session_head, false).await? {
        Err(_) => Ok(Gain::Conflict),
        Ok(tree) => {
            let card_tree = format!("{card_head}^{{tree}}");
            let own = git_text(&m.repo, &["rev-parse", &card_tree]).await?;
            Ok(if own == tree {
                Gain::Nothing
            } else {
                Gain::Moved
            })
        }
    }
}

/// Whether the card's worktree is its own checkout of its branch with no change to a tracked
/// file (untracked files, test reports and installed dependencies among them, are fine).
async fn worktree_takes_it(m: &CardMerge) -> bool {
    let Ok(wt) = tokio::fs::canonicalize(&m.worktree).await else {
        return false;
    };
    let card_ref = format!("refs/heads/{}", m.card_branch);
    if card_checkout(&m.repo, &wt, &card_ref).await.is_err() {
        return false;
    }
    let status = ["status", "--porcelain", "--untracked-files=no"];
    matches!(git_out(&wt, &status, Some(&wt)).await, Ok((true, out, _)) if out.is_empty())
}

impl Driver {
    /// Re-tests card `m`'s work in its folder with what landed on the session branch while it
    /// was built (`session_head`: the head the merge checks saw; `None`: read it now), as
    /// [`retest_plan`] decides (`forced`: as owed, whatever Git says); `run_id` is the unit's
    /// run that just ended, else the card's latest. Refused when the card must not land: the
    /// landed work conflicts (today's conflict path) or the check command fails on the combined
    /// code. A re-test that could not run never holds the card, nor a failure on a line that
    /// writes no code.
    pub(super) async fn retest_card_folder(
        &mut self,
        m: &CardMerge,
        session_head: Option<&str>,
        run_id: Option<&RunId>,
        forced: bool,
    ) -> Result<Retested, DaemonError> {
        let Some(card_id) = (self.state.cards.iter())
            .find(|c| c.code == m.code)
            .map(|c| c.id.clone())
        else {
            return Ok(Retested::Lands(None));
        };
        let Some((session_head, card_head)) = heads(m, session_head)
            .await
            .map_err(DaemonError::Internal)?
        else {
            return Ok(Retested::Lands(None));
        };
        let lands = Retested::Lands(Some(card_head.clone()));
        // Nothing of the card lands in this folder: nothing to test with what landed.
        let nothing = nothing_to_land(m, &session_head, &card_head).await;
        if nothing.map_err(DaemonError::Internal)? {
            return Ok(lands);
        }
        let key = (card_id.clone(), m.folder_id.clone());
        let entry = self.retest_owed.get(&key).cloned();
        let base = retest_base(m, &session_head, &card_head).await;
        let base = base.map_err(DaemonError::Internal)?;
        let gain = session_gain(m, &base, &session_head, &card_head).await;
        let moved = match gain.map_err(DaemonError::Internal)? {
            Gain::Nothing => forced,
            Gain::Moved => true,
            // Today's conflict path: the card's merge finds it, its agent's to fix, never
            // reported as a re-test.
            Gain::Conflict => return Ok(lands),
        };
        if !moved
            && !matches!(
                entry,
                Some(RetestEntry::Pending { .. } | RetestEntry::Failed { .. })
            )
        {
            return Ok(lands);
        }
        let session = self.session().await?;
        let mut with_cards = self.landed_since(m, &session, &base, &session_head).await;
        // Owed from before a restart, on a branch that already holds the landed work: still
        // named for the cards it was started for.
        if with_cards.is_empty()
            && let Some(
                RetestEntry::Pending {
                    with_cards: owed, ..
                }
                | RetestEntry::Failed {
                    with_cards: owed, ..
                },
            ) = &entry
        {
            with_cards.clone_from(owed);
        }
        let folder = self.linked_folder(&m.folder_id).await?;
        let command = (folder.as_ref())
            .and_then(|f| f.check_command.as_deref())
            .map(str::trim)
            .filter(|c| !c.is_empty())
            .map(str::to_owned);
        let worktree_ok = command.is_some() && worktree_takes_it(m).await;
        let facts = RetestFacts {
            moved,
            session_head: &session_head,
            card_head: &card_head,
            has_check: command.is_some(),
            worktree_ok,
            with_cards: &with_cards,
            entry: entry.as_ref(),
        };
        let label = folder
            .as_ref()
            .map_or(m.folder_id.as_str(), |f| f.label.as_str());
        match retest_plan(&facts) {
            RetestPlan::Skip => Ok(lands),
            RetestPlan::NotRun(reason) => {
                self.retest_not_run(&card_id, m, &session, &with_cards, label, reason)
                    .await?;
                Ok(lands)
            }
            // Judged as the unit's own check is: it holds the card only when its line writes
            // code.
            RetestPlan::SameFailure if !self.line_writes_code() => Ok(lands),
            RetestPlan::SameFailure => Ok(match entry {
                Some(RetestEntry::Failed {
                    evidence,
                    commit,
                    with_cards,
                    ..
                }) => {
                    let tested = commit.unwrap_or(card_head);
                    let refusal = self.retest_refusal(m, &session, with_cards, evidence, &tested);
                    Retested::Refused(refusal)
                }
                Some(RetestEntry::Pending { .. } | RetestEntry::NotRun { .. }) | None => lands,
            }),
            RetestPlan::Run => {
                let (Some(folder), Some(command)) = (folder, command) else {
                    return Ok(lands);
                };
                let heads = (session_head, card_head);
                let run = (&card_id, &folder, command.as_str(), run_id);
                Box::pin(self.run_retest(m, &session, run, heads, with_cards)).await
            }
        }
    }

    /// R1, the end of a card's build: re-tests each of `cards` in every folder it may be in
    /// (`run_id`: the unit's run that just ended), and answers what its agent must fix (a
    /// failed re-test, each card once with its folders' briefs, or landed work that
    /// conflicts), with a line on `turn_id`.
    pub(super) async fn retest_passing(
        &mut self,
        turn_id: &TurnId,
        cards: &[CardId],
        run_id: Option<&RunId>,
    ) -> Result<DoneMerge, DaemonError> {
        let mut found = DoneMerge::default();
        if cards.is_empty() {
            return Ok(found);
        }
        let Some((merges, _, _)) = self.card_merges(cards).await? else {
            return Ok(found);
        };
        for m in &merges {
            let retested = Box::pin(self.retest_card_folder(m, None, run_id, false)).await?;
            let Retested::Refused(refusal) = retested else {
                continue;
            };
            let why = refusal.why(&m.session_branch);
            let back = retest_merge_refusal(m, &refusal);
            let Some(findings) = refusal.into_findings(&m.session_branch) else {
                continue;
            };
            let text = format!("{} cannot land on {} yet: {why}", m.code, m.session_branch);
            self.push_turn_activity_at(ActivityLevel::Warning, turn_id, &text)
                .await?;
            let card_id = (self.state.cards.iter())
                .find(|c| c.code == m.code)
                .map(|c| c.id.clone());
            let (Some(back), Some(card_id)) = (back, card_id) else {
                found.findings.extend(findings);
                continue;
            };
            match found.retested.iter_mut().find(|(c, _, _)| c == &card_id) {
                Some((_, kept, briefs)) => {
                    kept.why = format!("{}; {}", kept.why, back.why);
                    kept.brief = match (kept.brief.take(), back.brief) {
                        (Some(a), Some(b)) => Some(format!("{a}\n\n{b}")),
                        (a, b) => a.or(b),
                    };
                    briefs.extend(findings);
                }
                None => found.retested.push((card_id, back, findings)),
            }
        }
        Ok(found)
    }

    /// A card a reviewer approved whose check failed on the combined code (R1 at the verdict)
    /// goes back to its builder with the brief, as a failed merge sends it back
    /// ([`Self::send_card_back`]): once, no review counted. After that one retry its merge's
    /// own re-test answers the same failure and holds it in Blocked. A card whose asks changed
    /// since its run read them runs again for that instead, uncounted, when it is finished
    /// (`run_card_again`).
    pub(super) async fn send_retested_back(
        &mut self,
        card_id: &CardId,
        refusal: &MergeRefusal,
    ) -> Result<(), DaemonError> {
        let session = self.session().await?;
        let card = session.cards.iter().find(|c| &c.id == card_id);
        let asks_changed = card.is_some_and(flow_engine::session_engine::cards::asks_changed);
        if asks_changed || card.is_none_or(|c| c.conflict_retry_used == Some(true)) {
            return Ok(());
        }
        if Box::pin(self.send_card_back(card_id, refusal, &[], &[])).await? {
            self.replan = true;
        }
        Ok(())
    }

    /// The cards that landed on the session branch since card `m` last met it, for words.
    pub(super) async fn landed_for(&self, m: &CardMerge, session: &Session) -> Vec<String> {
        let Ok(Some((session_head, card_head))) = heads(m, None).await else {
            return Vec::new();
        };
        let Ok(base) = retest_base(m, &session_head, &card_head).await else {
            return Vec::new();
        };
        self.landed_since(m, session, &base, &session_head).await
    }

    /// Steps 2 to 6 of a re-test: logs its start, brings the session head into the card's
    /// branch, runs `command` in the card's worktree and logs how it ended, each with the
    /// card's Board line and the turn's line in the same store write.
    async fn run_retest(
        &mut self,
        m: &CardMerge,
        session: &Session,
        (card_id, folder, command, run_id): (&CardId, &LinkedFolder, &str, Option<&RunId>),
        (session_head, card_head): (String, String),
        with_cards: Vec<String>,
    ) -> Result<Retested, DaemonError> {
        let key = (card_id.clone(), m.folder_id.clone());
        let turn = self.card_turn(card_id, session);
        let started = SessionEvent::CardRetestStarted {
            card_id: card_id.clone(),
            folder_id: m.folder_id.clone(),
            with_cards: with_cards.clone(),
            session_head: session_head.clone(),
            card_head: card_head.clone(),
        };
        let running = CardRetest {
            state: CardRetestState::Running,
            with_cards: with_cards.clone(),
            folder_id: m.folder_id.clone(),
            summary: None,
            at_utc_ms: now_utc_ms(),
        };
        let line = format!("{}: {}", m.code, retest_started_line(&with_cards));
        let line = turn.clone().map(|t| (t, line));
        self.retest_write(card_id, started, Some(running), line, None)
            .await?;
        let pending = RetestEntry::Pending {
            session_head: session_head.clone(),
            card_head: card_head.clone(),
            with_cards: with_cards.clone(),
        };
        self.retest_owed.insert(key.clone(), pending);

        let codes = landed_words(&with_cards);
        let req = BringSessionInRequest {
            repo: m.repo.clone(),
            session_branch: m.session_branch.clone(),
            card_branch: m.card_branch.clone(),
            author_mode: m.mode,
            message: format!("Bring {codes} into {}", m.code),
            expected_session_head: Some(session_head.clone()),
            expected_card_head: Some(card_head.clone()),
        };
        let delivery = self.runs.delivery_driver();
        let tested = match delivery.bring_session_in(&req).await {
            Ok(BringInOutcome::UpToDate | BringInOutcome::Unchanged) => card_head.clone(),
            Ok(BringInOutcome::Brought { commit }) => {
                self.card_git_dirty = true;
                self.first_base_after_bring_in(card_id, &m.folder_id, &commit);
                commit
            }
            // Today's conflict path, no re-test to report: its Board line goes, and the log's
            // unfinished start is forgotten as the card goes back to work.
            Ok(BringInOutcome::Conflict { files }) => {
                self.retest_owed.remove(&key);
                self.edit(|s| {
                    if let Some(card) = s.cards.iter_mut().find(|c| &c.id == card_id) {
                        card.retest = None;
                    }
                })
                .await?;
                return Ok(Retested::Refused(Refusal::Conflict(files)));
            }
            Ok(BringInOutcome::InTheWay { .. }) => {
                let reason = RetestNotRun::WorktreeInUse;
                self.retest_not_run(card_id, m, session, &with_cards, &folder.label, reason)
                    .await?;
                return Ok(Retested::Lands(Some(card_head)));
            }
            Err(err) => {
                let (sid, code) = (&self.sid, &m.code);
                tracing::warn!(session = %sid, card = %code, error = %err, "the landed work could not be brought into the card for its re-test");
                let reason = RetestNotRun::WorktreeInUse;
                self.retest_not_run(card_id, m, session, &with_cards, &folder.label, reason)
                    .await?;
                return Ok(Retested::Lands(Some(card_head)));
            }
        };

        let run_id = match run_id {
            Some(run) => Some(run.clone()),
            None => self.card_run_id(card_id).await?,
        };
        let turn_id = turn.clone().unwrap_or_else(|| TurnId::new("retest"));
        let node_id = NodeId::from(turn_id.as_str());
        let check = RetestCheck {
            store: &self.store,
            session_id: &self.sid,
            run_id: run_id.as_ref(),
            card_id,
            turn_id: &turn_id,
            node_id: &node_id,
        };
        let data_dir = self.runs.data_dir();
        let ran = crate::test_results_db::run_retest_check(
            &check,
            folder,
            &m.worktree,
            command,
            data_dir,
        );
        let evidence = Box::pin(ran).await?;
        let failed = evidence.timed_out || evidence.exit_code != Some(0);
        // Judged as the unit's own check is: it holds the card only when its line writes code.
        let holds = failed && self.line_writes_code();
        let outcome = if failed {
            RetestOutcome::Failed {
                evidence: evidence.clone(),
                commit: Some(tested.clone()),
            }
        } else {
            RetestOutcome::Passed
        };
        // A failure that does not hold the card leaves no line on its Board.
        let shown = holds.then(|| CardRetest {
            state: CardRetestState::Failed,
            with_cards: with_cards.clone(),
            folder_id: m.folder_id.clone(),
            summary: Some(format!(
                "`{}` {}",
                evidence.command,
                check_end_words(&evidence, CHECK_TIMEOUT_SECS)
            )),
            at_utc_ms: now_utc_ms(),
        });
        let said = retest_finished_line(&with_cards, &outcome, CHECK_TIMEOUT_SECS);
        let line = turn.map(|t| (t, format!("{}: {said}", m.code)));
        let finished = SessionEvent::CardRetestFinished {
            card_id: card_id.clone(),
            folder_id: m.folder_id.clone(),
            with_cards: with_cards.clone(),
            outcome,
        };
        self.retest_write(card_id, finished, shown, line, None)
            .await?;
        if !failed {
            self.retest_owed.remove(&key);
            return Ok(Retested::Lands(Some(tested)));
        }
        let entry = RetestEntry::Failed {
            session_head,
            card_head,
            commit: Some(tested.clone()),
            evidence: evidence.clone(),
            with_cards: with_cards.clone(),
        };
        self.retest_owed.insert(key, entry);
        if !holds {
            return Ok(Retested::Lands(Some(tested)));
        }
        let refusal = self.retest_refusal(m, session, with_cards, evidence, &tested);
        Ok(Retested::Refused(refusal))
    }

    /// The re-test did not run (`reason`): logged once with the turn's note, and the card
    /// lands as it is.
    async fn retest_not_run(
        &mut self,
        card_id: &CardId,
        m: &CardMerge,
        session: &Session,
        with_cards: &[String],
        folder_label: &str,
        reason: RetestNotRun,
    ) -> Result<(), DaemonError> {
        let note = not_retested_note(&m.code, with_cards, folder_label, reason);
        let line = self.card_turn(card_id, session).map(|t| (t, note));
        let finished = SessionEvent::CardRetestFinished {
            card_id: card_id.clone(),
            folder_id: m.folder_id.clone(),
            with_cards: with_cards.to_vec(),
            outcome: RetestOutcome::NotRun { reason },
        };
        // With no check command, the one test command the folder's README names is offered (and
        // one it no longer names is taken back).
        let offer = if reason == RetestNotRun::NoCheckCommand {
            Some((m.folder_id.as_str(), Box::pin(readme_offer(m)).await))
        } else {
            None
        };
        self.retest_write(card_id, finished, None, line, offer)
            .await?;
        let entry = RetestEntry::NotRun {
            reason,
            with_cards: with_cards.to_vec(),
        };
        self.retest_owed
            .insert((card_id.clone(), m.folder_id.clone()), entry);
        Ok(())
    }

    /// The refusal of a card whose check command failed on the combined code `tested`, with
    /// what its builder is told.
    fn retest_refusal(
        &self,
        m: &CardMerge,
        session: &Session,
        with_cards: Vec<String>,
        evidence: CheckCommandEvidence,
        tested: &str,
    ) -> Refusal {
        let landed: Vec<(String, String)> = (with_cards.iter())
            .map(|code| {
                let title = session.cards.iter().find(|c| &c.code == code);
                (
                    code.clone(),
                    title.map_or_else(String::new, |c| c.title.clone()),
                )
            })
            .collect();
        let at = (m.card_branch.as_str(), tested);
        let brief = retest_brief(&m.code, &landed, at, &evidence, CHECK_TIMEOUT_SECS);
        Refusal::Retest {
            with_cards,
            evidence,
            brief,
        }
    }

    /// One store write: the re-test's event (on the card, and on `line`'s turn), the card's
    /// Board line (`shown`; `None` clears it), the turn's line and the check command offered for
    /// a folder (`offer`: the folder, and its offer in place of the one it had, or none).
    async fn retest_write(
        &self,
        card_id: &CardId,
        event: SessionEvent,
        shown: Option<CardRetest>,
        line: Option<(TurnId, String)>,
        offer: Option<(&str, Option<SessionFolderOffer>)>,
    ) -> Result<(), DaemonError> {
        let turn = line.as_ref().map(|(t, _)| t);
        // A re-test that failed or did not run is worth a look; one that started or passed is not.
        let worth_a_look = matches!(
            &event,
            SessionEvent::CardRetestFinished {
                outcome: RetestOutcome::Failed { .. } | RetestOutcome::NotRun { .. },
                ..
            }
        );
        let level = if worth_a_look {
            ActivityLevel::Warning
        } else {
            ActivityLevel::Info
        };
        let new = scoped_ev(&self.sid, (None, turn, Some(card_id)), event);
        let (db, on) = (self.store.db(), (!self.finished, None));
        edit_session_logged(db, &self.sid, self.ended, Some(&self.blocked), on, |s| {
            let now = now_utc_ms();
            if let Some(card) = s.cards.iter_mut().find(|c| &c.id == card_id) {
                card.retest.clone_from(&shown);
                card.updated_at_utc_ms = now;
            }
            if let Some((turn_id, text)) = &line
                && let Some(t) = s.turns.iter_mut().find(|t| &t.id == turn_id)
            {
                t.activity
                    .push(make_activity_item_at(level, text.clone(), now));
            }
            if let Some((folder_id, offer)) = &offer {
                put_offer(s, folder_id, offer.as_ref());
            }
            Ok(Some(vec![new.clone()]))
        })
        .await
    }

    /// After cards landed (`merges`): each of their folders with no check command of its own is
    /// offered the one test command its README on the session branch names now, or nothing when
    /// it names none. Read only, never run; the store is written only when an offer changes.
    pub(super) async fn refresh_check_offers(
        &self,
        merges: &[CardMerge],
    ) -> Result<(), DaemonError> {
        let mut read: Vec<(String, Option<SessionFolderOffer>)> = Vec::new();
        for m in merges {
            if read.iter().any(|(f, _)| f == &m.folder_id) {
                continue;
            }
            let folder = self.linked_folder(&m.folder_id).await?;
            let has_check = (folder.as_ref().and_then(|f| f.check_command.as_deref()))
                .is_some_and(|c| !c.trim().is_empty());
            let offer = if has_check {
                None
            } else {
                Box::pin(readme_offer(m)).await
            };
            read.push((m.folder_id.clone(), offer));
        }
        let mut probe = self.session().await?;
        let changes = (read.iter()).any(|(f, o)| put_offer(&mut probe, f, o.as_ref()));
        if changes {
            self.edit(|s| {
                for (folder_id, offer) in &read {
                    put_offer(s, folder_id, offer.as_ref());
                }
            })
            .await?;
        }
        Ok(())
    }

    /// The codes of the cards that landed on the session branch since `base`, oldest first.
    /// Words only: a history that cannot be read names none.
    async fn landed_since(
        &self,
        m: &CardMerge,
        session: &Session,
        base: &str,
        session_head: &str,
    ) -> Vec<String> {
        let range = format!("{base}..{session_head}");
        let args = ["log", "--first-parent", LANDED_LOG_FORMAT, &range, "--"];
        let Ok(log) = git_text(&m.repo, &args).await else {
            return Vec::new();
        };
        let cards: Vec<(String, String)> = (session.cards.iter())
            .filter_map(|c| Some((c.code.clone(), card_branch_name(&self.sid, &c.code)?)))
            .collect();
        landed_cards(&log, &cards, &m.code)
    }

    /// The linked folder `folder_id` as the store has it.
    async fn linked_folder(&self, folder_id: &str) -> Result<Option<LinkedFolder>, DaemonError> {
        let folders = self.store.db().list_linked_folders().await;
        let folders = folders.map_err(|e| DaemonError::Database(e.to_string()))?;
        Ok(folders.into_iter().find(|f| f.id == folder_id))
    }

    /// The run of the card's latest attempt that had one: the re-test's check run is filed
    /// under it.
    async fn card_run_id(&self, card_id: &CardId) -> Result<Option<RunId>, DaemonError> {
        let checkpoints = self.store.db().list_checkpoints(&self.sid).await?;
        Ok((checkpoints.into_iter().rev())
            .filter(|c| c.card_id.as_ref() == Some(card_id))
            .find_map(|c| c.run_id))
    }

    /// Whether a step of the per-card line writes code: only then does a failed check hold
    /// the card, as the unit's own check does.
    fn line_writes_code(&self) -> bool {
        (self.state.card_line().iter()).any(|t| t.step.output_kind == Some(OutputKind::Code))
    }

    /// After a bring-in, the card's units this round count their own commits from `commit`:
    /// a rerun that rewrote history behind it is never taken for one that rewrote only its
    /// own commits, so the landed work is never replayed over.
    fn first_base_after_bring_in(&mut self, card_id: &CardId, folder_id: &str, commit: &str) {
        let round = self.state.round;
        let slots: Vec<_> = (self.state.card_line().iter())
            .map(|t| (t.turn_id.clone(), Some(card_id.clone())))
            .collect();
        for slot in slots {
            let firsts = self.first_bases.entry((slot, round)).or_default();
            firsts.insert(folder_id.to_owned(), commit.to_owned());
        }
    }

    /// A person's "try the merge again" of a card whose re-test failed: each failure is owed
    /// again, so the command runs once more (a flaky test gets its second chance there).
    pub(super) fn retest_again(&mut self, card_id: &CardId) {
        for ((card, _), entry) in &mut self.retest_owed {
            if card == card_id
                && let RetestEntry::Failed {
                    session_head,
                    card_head,
                    with_cards,
                    ..
                } = entry
            {
                *entry = RetestEntry::Pending {
                    session_head: session_head.clone(),
                    card_head: card_head.clone(),
                    with_cards: with_cards.clone(),
                };
            }
        }
    }

    /// Whether the card's Board shows a re-test line (running, or failed until it runs again).
    pub(super) fn shows_retest(&self, card_id: &CardId) -> bool {
        (self.retest_owed.iter()).any(|((card, _), entry)| {
            card == card_id
                && matches!(
                    entry,
                    RetestEntry::Pending { .. } | RetestEntry::Failed { .. }
                )
        })
    }
}
