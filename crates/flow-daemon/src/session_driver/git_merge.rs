//! Session driver `git_merge` domain submodule.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::{Path, PathBuf},
};

use flow_contracts::{
    APP_BRANCH_PREFIX, ActivityLevel, CardFolderCommits, CardId, CardWorktree, CommitAuthorMode,
    DeliveryDriver, EventPayload, FindingSeverity, FlowGraph, FlowValue, FolderAccessMode,
    GateKind, MergeCardRequest, MergeOutcome, NodeId, NodeKind, OutputFinding, PortId,
    RunDetailsResponse, RunId, RunResultBranch, Session, SessionCard, SessionEvent, TurnId,
    card_branch_name, session_branch_name, session_runtime::GateDecision, session_short_hash,
};
use flow_engine::{
    CodeOutputCheck, PathChange,
    asset_collection::stray_asset_findings,
    asset_paths::effective_asset_paths,
    evaluate_added_paths,
    session_engine::{card_loop::passes_line, state::EngineEvent},
};
use flow_git_cas::{
    GitDeliveryDriver, delivery::squashed_card_head, ensure_card_checkout, git_raw_below,
};

use crate::{
    error::DaemonError, run_manager::RunManager, sessions_routes::load_probed_project_folders,
    workspace_stores::WorkspaceStore,
};

use super::{
    Driver, Moved, UnitBranch,
    delivery::{one_line, session_folders},
    retest::{BeforeMerge, Retested},
};

impl Driver {
    /// Merges each card that `after` (engine events about to be applied) finishes into the
    /// session branch of every writable Git folder its branch is in, then removes its worktree;
    /// returns the findings its agent must fix (forbidden files, conflicts), with `turn_id`
    /// told why. A card not merged leaves the session branch as it was. A refusal only the user
    /// can resolve returns nothing here: the card passes, and `merge_before_done` holds it.
    /// The pairs of each card merged are kept for its move to Done (`merged_pairs`).
    /// First each card `after` takes off its per-card line with every check passed (a gated
    /// one before anyone reviews it) is re-tested with what landed meanwhile (`run_id`: the
    /// unit's run that ended); a card that fails it, or whose landed work conflicts, is its
    /// agent's to fix, and nothing is merged.
    pub(super) async fn merge_done_cards(
        &mut self,
        turn_id: &TurnId,
        after: &[EngineEvent],
        run_id: Option<&RunId>,
    ) -> Result<DoneMerge, DaemonError> {
        let mut next = self.state.clone();
        for event in after {
            let applied = flow_engine::session_engine::state::apply(next, event);
            next = applied.map_err(|e| DaemonError::Internal(format!("{e:?}")))?;
        }
        let done: Vec<CardId> = (next.open_cards())
            .filter(|c| next.card_approved(&c.id) && !self.state.card_approved(&c.id))
            .map(|c| c.id.clone())
            .collect();
        let passing: Vec<CardId> = (next.open_cards())
            .filter(|c| passes_line(&next, &c.id) && !passes_line(&self.state, &c.id))
            .map(|c| c.id.clone())
            .collect();
        let retested = Box::pin(self.retest_passing(turn_id, &passing, run_id)).await?;
        if !retested.is_empty() {
            return Ok(retested);
        }
        if done.is_empty() {
            return Ok(DoneMerge::default());
        }
        let Some((merges, patterns, _)) = self.card_merges(&done).await? else {
            return Ok(DoneMerge::default());
        };
        let delivery = self.runs.delivery_driver();
        let merged = merge_all_or_none(&delivery, &merges, &patterns, self).await;
        let (refused, mut notes, commits, outcomes) = merged;
        if refused.is_empty() {
            Box::pin(self.refresh_check_offers(&merges)).await?;
        }
        for (card_id, pair) in self.merged_pairs_of(&outcomes) {
            let kept = self.merged_pairs.entry(card_id).or_default();
            *kept = carry_pairs(std::mem::take(kept), std::slice::from_ref(&pair));
        }
        for event in self.merge_events(outcomes) {
            self.event(event, None).await?;
        }
        let unit: Vec<&str> = done.iter().map(CardId::as_str).collect();
        let mut found = (self.documents_back(Some(turn_id), &unit.join(", "), &commits)).await;
        for (m, refusal) in refused {
            let why = refusal.why(&m.session_branch);
            if let Some(findings) = refusal.into_findings(&m.session_branch) {
                let text = format!("{} was not merged into {}: {why}", m.code, m.session_branch);
                notes.push((ActivityLevel::HeldUp, text));
                found.extend(findings);
            }
        }
        for (level, text) in notes {
            self.push_turn_activity_at(level, turn_id, &text).await?;
        }
        Ok(DoneMerge {
            findings: found,
            retested: Vec::new(),
        })
    }

    /// Merges an approved card into its session branches right before it goes Done (nothing to
    /// merge when it is in already), with the `CardMerged` of each merge tried and the merged
    /// `(folder_id, merged_base_sha, merged_head_sha)` pairs to record with the move to Done.
    /// `Some(refusal)` when it cannot be: `agents` when every refusal is its agent's to fix
    /// (forbidden files, conflicts), with any conflicting `(session_branch, files)` carried as
    /// data.
    pub(super) async fn merge_before_done(
        &mut self,
        card_id: &CardId,
    ) -> Result<(Option<MergeRefusal>, Vec<SessionEvent>, Vec<MergedPair>), DaemonError> {
        let ids = std::slice::from_ref(card_id);
        let Some((merges, patterns, session)) = self.card_merges(ids).await? else {
            return Ok((None, Vec::new(), Vec::new()));
        };
        let delivery = self.runs.delivery_driver();
        // Re-tested right before it lands, with what landed while it was built or reviewed.
        let merged = merge_all_or_none(&delivery, &merges, &patterns, self).await;
        let (refused, notes, commits, outcomes) = merged;
        if refused.is_empty() {
            Box::pin(self.refresh_check_offers(&merges)).await?;
        }
        let carried = self.merged_pairs.get(card_id).cloned().unwrap_or_default();
        let resolved = self.resolve_merge_outcomes(card_id, outcomes, &carried);
        let (events, pairs) = resolved.await?;
        let turn = self.card_turn(card_id, &session);
        let locked = (self.documents_back(turn.as_ref(), card_id.as_str(), &commits)).await;
        let mut why = (refused.iter())
            .map(|(m, refusal)| {
                format!(
                    "{} was not merged into {}: {}",
                    m.code,
                    m.session_branch,
                    refusal.why(&m.session_branch)
                )
            })
            .collect::<Vec<_>>();
        // A change to a locked document is its agent's to undo.
        why.extend(locked.into_iter().map(|f| f.message));
        let agents = (refused.iter()).all(|(_, r)| {
            matches!(
                r,
                Refusal::Agent(_) | Refusal::Conflict(_) | Refusal::Retest { .. }
            )
        });
        let conflicts: Vec<(String, Vec<String>)> = (refused.iter())
            .filter_map(|(m, r)| match r {
                Refusal::Conflict(files) => Some((m.session_branch.clone(), files.clone())),
                Refusal::Agent(_) | Refusal::User(_) | Refusal::Retest { .. } => None,
            })
            .collect();
        let mut landed: Vec<String> = Vec::new();
        for (m, r) in &refused {
            if matches!(r, Refusal::Conflict(_)) {
                for code in self.landed_for(m, &session).await {
                    if !landed.contains(&code) {
                        landed.push(code);
                    }
                }
            }
        }
        let retests: Vec<(&str, &[String], &flow_contracts::CheckCommandEvidence)> = (refused
            .iter())
        .filter_map(|(_, r)| match r {
            Refusal::Retest {
                brief,
                with_cards,
                evidence,
            } => Some((brief.as_str(), with_cards.as_slice(), evidence)),
            Refusal::Agent(_) | Refusal::User(_) | Refusal::Conflict(_) => None,
        })
        .collect();
        let brief = (!retests.is_empty()).then(|| {
            retests
                .iter()
                .map(|(b, _, _)| *b)
                .collect::<Vec<_>>()
                .join("\n\n")
        });
        let blocked = retests.first().map(|(_, with, evidence)| {
            flow_engine::session_engine::retest::retest_blocked_sentence(
                with,
                evidence,
                flow_engine::session_engine::retest::CHECK_TIMEOUT_SECS,
            )
        });
        if let Some(turn_id) = turn {
            for (level, text) in notes {
                self.push_turn_activity_at(level, &turn_id, &text).await?;
            }
        }
        let refusal = (!why.is_empty()).then(|| MergeRefusal {
            why: why.join("; "),
            agents,
            conflicts,
            landed,
            brief,
            blocked,
        });
        let pairs = if refusal.is_some() { Vec::new() } else { pairs };
        Ok((refusal, events, pairs))
    }

    /// Whether `card_id` has an approved card review gate in the current round.
    pub(super) fn card_approved_at_gate(&self, card_id: &CardId) -> bool {
        self.state.gates.iter().any(|g| {
            g.round == self.state.round
                && g.gate.kind == GateKind::ApproveCard
                && g.gate.card_id.as_ref() == Some(card_id)
                && g.decision == Some(GateDecision::Approve)
        })
    }

    /// The head of `card_id`'s branch in each writable Git folder of the session that has it.
    pub(super) async fn card_branch_heads(
        &self,
        card_id: &CardId,
    ) -> Result<Vec<(String, String)>, DaemonError> {
        let Some(session) = self.store.db().get_session(&self.sid, None).await? else {
            return Ok(Vec::new());
        };
        let Some(card) = session.cards.iter().find(|c| &c.id == card_id) else {
            return Ok(Vec::new());
        };
        let Some(card_branch) = card_branch_name(&self.sid, &card.code) else {
            return Ok(Vec::new());
        };
        let delivery = self.runs.delivery_driver();
        let folders = session_folders(&self.store, &session).await?;
        let mut heads = Vec::new();
        for folder in folders
            .into_iter()
            .filter(|f| f.access == FolderAccessMode::ReadWrite && f.is_git_repo == Some(true))
        {
            if let Some(head) = delivery.branch_head(&folder.path, &card_branch).await? {
                heads.push((folder.id, head));
            }
        }
        Ok(heads)
    }

    /// The commit SHAs of every `CardMerged::Merged` already logged for `card_id` in this session.
    pub(super) async fn logged_merge_commits(
        &self,
        card_id: &CardId,
    ) -> Result<BTreeSet<String>, DaemonError> {
        let log = self.replay_session_events().await?;
        Ok(log
            .into_iter()
            .filter_map(|stored| match stored.payload {
                EventPayload::Session(SessionEvent::CardMerged {
                    card_id: id,
                    outcome: MergeOutcome::Merged { commit },
                }) if &id == card_id => Some(commit),
                EventPayload::Session(_) | EventPayload::Run(_) => None,
            })
            .collect())
    }

    /// Turns each merge outcome of `card_id` into the `CardMerged` event to log (if any) and the
    /// merged `(folder_id, merged_base_sha, merged_head_sha)` pairs. When `NothingToMerge` comes
    /// back for a card whose branch is already merged on the session branch, recovers the merge
    /// commit and its parent shas if no `Merged` event for that commit was logged yet; after a
    /// logged `Merged`, emits no event. A card squashed in (`UseGitConfig`) is no ancestor of
    /// the session branch: its pair is read from the squash's `Prometheon-Card-Head` trailer.
    /// `carried` are the pairs a unit's end merged this pass ([`Self::merge_done_cards`], its
    /// `Merged` logged then): each wins for its folder, and no log is read for it.
    pub(super) async fn resolve_merge_outcomes(
        &self,
        card_id: &CardId,
        outcomes: Outcomes<'_>,
        carried: &[MergedPair],
    ) -> Result<(Vec<SessionEvent>, Vec<MergedPair>), DaemonError> {
        // Read once, and only where a merge commit is found for a folder nothing was carried
        // for: squash mode finds none.
        let mut logged: Option<BTreeSet<String>> = None;
        let mut events = Vec::with_capacity(outcomes.len());
        let mut pairs = Vec::new();
        for (m, outcome, before) in outcomes {
            match outcome {
                MergeOutcome::Merged { commit } => {
                    if let Some((base, head)) = before {
                        pairs.push((m.folder_id.clone(), base, head));
                    }
                    events.push(SessionEvent::CardMerged {
                        card_id: card_id.clone(),
                        outcome: MergeOutcome::Merged { commit },
                    });
                }
                MergeOutcome::NothingToMerge => {
                    if let Some((commit, base, head)) =
                        find_card_merge_commit(&m.repo, &m.session_branch, &m.card_branch).await
                    {
                        pairs.push((m.folder_id.clone(), base, head));
                        let is_carried = carried.iter().any(|(f, _, _)| f == &m.folder_id);
                        if !is_carried && logged.is_none() {
                            logged = Some(self.logged_merge_commits(card_id).await?);
                        }
                        let was_logged =
                            is_carried || logged.as_ref().is_some_and(|l| l.contains(&commit));
                        if !was_logged {
                            events.push(SessionEvent::CardMerged {
                                card_id: card_id.clone(),
                                outcome: MergeOutcome::Merged { commit },
                            });
                        }
                    } else {
                        if m.mode == CommitAuthorMode::UseGitConfig
                            && let Some((base, head)) =
                                find_card_squash(&m.repo, &m.session_branch, &m.card_branch).await
                        {
                            pairs.push((m.folder_id.clone(), base, head));
                        }
                        events.push(SessionEvent::CardMerged {
                            card_id: card_id.clone(),
                            outcome: MergeOutcome::NothingToMerge,
                        });
                    }
                }
                MergeOutcome::Conflict { files } => {
                    events.push(SessionEvent::CardMerged {
                        card_id: card_id.clone(),
                        outcome: MergeOutcome::Conflict { files },
                    });
                }
            }
        }
        Ok((events, carry_pairs(pairs, carried)))
    }

    /// The `(card, pair)` of each `Merged` outcome, for a card the engine knows by its code.
    pub(super) fn merged_pairs_of(&self, outcomes: &Outcomes<'_>) -> Vec<(CardId, MergedPair)> {
        let card_of = |code: &str| (self.state.cards.iter()).find(|c| c.code == code);
        (outcomes.iter())
            .filter(|(_, outcome, _)| matches!(outcome, MergeOutcome::Merged { .. }))
            .filter_map(|(m, _, before)| {
                let (base, head) = before.clone()?;
                let card_id = card_of(&m.code)?.id.clone();
                Some((card_id, (m.folder_id.clone(), base, head)))
            })
            .collect()
    }

    /// The `CardMerged` of each card merge tried, for a card the engine knows by its code.
    pub(super) fn merge_events(&self, outcomes: Outcomes<'_>) -> Vec<SessionEvent> {
        let card_of = |code: &str| (self.state.cards.iter()).find(|c| c.code == code);
        (outcomes.into_iter())
            .filter_map(|(m, outcome, _)| {
                let card_id = card_of(&m.code)?.id.clone();
                Some(SessionEvent::CardMerged { card_id, outcome })
            })
            .collect()
    }

    /// The merges of `cards` into the session branch of each writable Git folder they may be
    /// in, with the clean-code patterns in force and the session; `None` without a session.
    pub(super) async fn card_merges(
        &self,
        cards: &[CardId],
    ) -> Result<Option<(Vec<CardMerge>, Vec<String>, Session)>, DaemonError> {
        let db = self.store.db();
        let Some(session) = db.get_session(&self.sid, None).await? else {
            return Ok(None);
        };
        let project = db.get_workspace_project().await;
        let project = project.map_err(|e| DaemonError::Internal(e.to_string()))?;
        let patterns = (project.and_then(|p| p.settings)).and_then(|s| s.clean_code_patterns);
        let patterns = flow_engine::effective_clean_code_patterns(patterns);
        let folders = load_probed_project_folders(&self.store, session.project_id.as_ref(), 0)
            .await
            .map_err(|e| DaemonError::Internal(e.0.detail))?;
        let bindings = session.folder_bindings.as_deref().unwrap_or(&[]);
        let mut merges = Vec::new();
        for card in session.cards.iter().filter(|c| cards.contains(&c.id)) {
            let Some(card_branch) = card_branch_name(&self.sid, &card.code) else {
                continue;
            };
            let writable = (folders.iter())
                .filter(|f| f.access == FolderAccessMode::ReadWrite && f.is_git_repo == Some(true));
            for folder in writable {
                let binding = bindings.iter().find(|b| b.folder_id == folder.id);
                if binding.is_none() && !bindings.is_empty() {
                    continue;
                }
                let paths = self.store.paths();
                let Some(worktree) = paths.card_worktree(&self.sid, &folder.id, &card.id) else {
                    continue;
                };
                merges.push(CardMerge {
                    folder_id: folder.id.clone(),
                    repo: folder.path.clone(),
                    session_branch: (binding.and_then(|b| b.session_branch.clone()))
                        .unwrap_or_else(|| session_branch_name(&self.sid)),
                    code: card.code.clone(),
                    title: card.title.clone(),
                    agent: card.assigned_agent_name.clone(),
                    card_branch: card_branch.clone(),
                    worktree,
                    mode: session.commit_author_mode,
                    asset_paths: effective_asset_paths(folder.asset_rules.as_ref()),
                });
            }
        }
        Ok(Some((merges, patterns, session)))
    }
}

/// Moves the unit's branch from the commit its run started at to the run's final snapshot with
/// a compare-and-swap (`--no-deref`). A snapshot at that commit, or one another snapshot holds,
/// adds nothing and is left out. Several snapshots left are combined in one commit whose first
/// parent is the snapshot of `last` (the node that gives the step's output). They are folded in
/// the order the run's `graph` runs their nodes, each over what it shares with those before it
/// (so a file a later node removed does not come back): where one node is reachable from the other,
/// the later one's lines win a conflict; a conflict with a node that has no path to it names its
/// paths and fails the unit. Work that started behind the branch's tip is merged on top of it
/// ([`on_top_of`]), or refused with why. A branch that moved under this compare-and-swap, is
/// symbolic, or is open in another checkout is left as it is and fails the unit. The card's
/// worktree then shows the new head, unless it holds uncommitted changes (they are kept); when
/// it does not, the note returned says so. The user's checkout is never touched. Runs under
/// the repository's lock, as every ref write of the app does.
pub(super) async fn move_unit_branch(
    delivery: &GitDeliveryDriver,
    unit: &UnitBranch,
    details: &RunDetailsResponse,
    last: Option<&NodeId>,
    graph: &FlowGraph,
) -> Result<Moved, String> {
    let (repo, name, base) = (&unit.repo, &unit.name, unit.base.as_str());
    let _repo = (delivery.lock_repo(repo).await).map_err(|e| e.to_string())?;
    let folder = unit.extra.then_some(unit.folder_id.as_str());
    let mut snaps: Vec<&RunResultBranch> = (details.result_branches.iter().flatten())
        .filter(|b| b.folder_id.as_deref() == folder)
        .collect();
    snaps.sort_by_key(|b| Some(&b.node_id) != last);
    let mut unique: Vec<&RunResultBranch> = Vec::new();
    for snap in snaps {
        if !unique.iter().any(|p| p.commit == snap.commit) {
            unique.push(snap);
        }
    }
    // A snapshot that stands where the run started, or that another snapshot already holds (a
    // reader that changed nothing beside a writer that went on from the same work, an earlier
    // node's in a chain), adds nothing of its own; folded, it would read the other's later
    // removals and changes as its own additions and bring them back. Left out, a single
    // snapshot left moves the branch to it as it is, with no merge commit. This is read on the
    // commits as the run made them, before any goes on top of the tip below: put on top, each
    // is a new merge commit that no other one holds, and two of them share both the tip and
    // the run's own earlier commit, of which Git's merge base picks one by commit date.
    let mut held = Vec::with_capacity(unique.len());
    for snap in &unique {
        let mut inside = snap.commit == base;
        for other in unique.iter().filter(|o| o.commit != snap.commit) {
            if inside {
                break;
            }
            inside = holds(repo, &other.commit, &snap.commit).await;
        }
        held.push(inside);
    }
    // The fold below merges each snapshot over what it shares with the ones before it, never
    // over the tip's newer work. One that does not follow the tip (a sibling's from before an
    // ask moved the branch, a node seeded from before a pause) goes on top of the tip on its own
    // first, and one the tip already holds is left out: never is the tip's newer work read as
    // removed. `made` keeps the commit the run made for each parent. Every node whose work the
    // tip did not hold yet counts as one whose work the move holds, a left-out one included.
    let mut named: Vec<NodeId> = Vec::with_capacity(unique.len());
    let mut parents: Vec<RunResultBranch> = Vec::with_capacity(unique.len());
    let mut made: BTreeMap<String, String> = BTreeMap::new();
    let (mut put_on_top, mut replayed) = (false, false);
    for (snap, inside) in unique.into_iter().zip(held) {
        if inside {
            if !holds(repo, base, &snap.commit).await {
                named.push(snap.node_id.clone());
            }
            continue;
        }
        if holds(repo, &snap.commit, base).await {
            made.insert(snap.commit.clone(), snap.commit.clone());
            parents.push(snap.clone());
            named.push(snap.node_id.clone());
        } else if let Some((commit, own)) = on_top_of(delivery, unit, &snap.commit).await? {
            (put_on_top, replayed) = (true, replayed || own);
            made.insert(commit.clone(), snap.commit.clone());
            parents.push(RunResultBranch {
                commit,
                ..snap.clone()
            });
            named.push(snap.node_id.clone());
        }
    }
    let target = match &parents[..] {
        [] => return Ok(Moved::default()),
        [one] => one.commit.clone(),
        [..] => {
            let order = RunOrder::of(graph);
            let mut fold = parents.clone();
            fold.sort_by_key(|b| order.rank(&b.node_id));
            let mut tree = String::new();
            for (at, snap) in fold.iter().enumerate() {
                if at == 0 {
                    tree.clone_from(&snap.commit);
                    continue;
                }
                // Merged over what it shares with the snapshots folded so far (Git's merge base
                // of it and their merge), not over `base`: work they share beyond `base` (an
                // upstream node's, which a later node changed or removed) is no addition of the
                // side that still holds it. When the commits the run made share work the tip
                // does not hold, that work is what they share: put on top of the tip, they share
                // the tip as well, and over the tip the upstream work would read as added.
                let mut shared = vec!["merge-base", snap.commit.as_str()];
                shared.extend(fold[..at].iter().map(|o| o.commit.as_str()));
                let mut own = vec!["merge-base", made_of(&made, snap)];
                own.extend(fold[..at].iter().map(|o| made_of(&made, o)));
                let shared = match git_text(repo, &own).await {
                    Ok(own) if !holds(repo, base, &own).await => own,
                    Ok(_) | Err(_) => {
                        (git_text(repo, &shared).await).unwrap_or_else(|_| base.to_owned())
                    }
                };
                let shared = shared.as_str();
                tree = match merge_trees(repo, shared, &tree, &snap.commit, false).await? {
                    Ok(merged) => merged,
                    Err(paths) => {
                        // Only the work of a node with no path to this one makes it a conflict:
                        // what that node changed from where its commit meets `shared` (a node
                        // that started before the commit the others share did not change the
                        // files that commit added).
                        let mut apart: Vec<String> = Vec::new();
                        for other in &fold[..at] {
                            if order.related(&other.node_id, &snap.node_id) {
                                continue;
                            }
                            let work = made_of(&made, other);
                            let from = ["merge-base", shared, work];
                            let from =
                                (git_text(repo, &from).await).unwrap_or_else(|_| base.to_owned());
                            let mut args = vec!["diff", "--name-only", &from, work, "--"];
                            args.extend(paths.iter().map(String::as_str));
                            let touched = git_text(repo, &args).await?;
                            apart.extend(touched.lines().map(str::to_owned));
                        }
                        apart.sort();
                        apart.dedup();
                        let theirs = if apart.is_empty() {
                            merge_trees(repo, shared, &tree, &snap.commit, true).await?
                        } else {
                            Err(apart)
                        };
                        theirs.map_err(|paths| {
                            format!(
                                "The run's snapshots conflict in {}, so its work was not put on {name}",
                                paths.join(", ")
                            )
                        })?
                    }
                };
            }
            let commits: Vec<&str> = parents.iter().map(|p| p.commit.as_str()).collect();
            let message = format!("Combine the work of the run on {name}");
            let combined = delivery.commit_tree(repo, &tree, &commits, &message).await;
            combined.map_err(|e| format!("The run's snapshots could not be combined: {e}"))?
        }
    };
    if target == base {
        return Ok(Moved::default());
    }
    // Work that started behind the branch's tip goes on top of it as a merge (`None`: the
    // branch already holds it).
    let (target, merged) = match on_top_of(delivery, unit, &target).await? {
        Some((on_top, own)) => {
            replayed |= own;
            let merged = put_on_top || on_top != target;
            (on_top, merged)
        }
        None => return Ok(Moved::default()),
    };
    // A move that changes no file (a checkpoint of a run that wrote nothing) is no change.
    let base_tree = git_text(repo, &["rev-parse", &format!("{base}^{{tree}}")]).await;
    let target_tree = git_text(repo, &["rev-parse", &format!("{target}^{{tree}}")]).await;
    let same = matches!((base_tree, target_tree), (Ok(a), Ok(b)) if a == b);
    if unit.worktree.is_some() && same {
        return Ok(Moved::default());
    }
    let full = format!("refs/heads/{name}");
    if git_text(repo, &["symbolic-ref", "-q", &full]).await.is_ok() {
        return Err(format!(
            "{name} is a symbolic ref; the run's work was not put on it"
        ));
    }
    let own = match &unit.worktree {
        Some(wt) => tokio::fs::canonicalize(wt).await.ok(),
        None => None,
    };
    let listed = git_text(repo, &["worktree", "list", "--porcelain"]).await?;
    for block in listed.split("\n\n") {
        let path = block.lines().find_map(|l| l.strip_prefix("worktree "));
        let open = block
            .lines()
            .any(|l| l.strip_prefix("branch ") == Some(full.as_str()));
        let path = path.map(PathBuf::from);
        let here = match &path {
            Some(p) => tokio::fs::canonicalize(p).await.ok(),
            None => None,
        };
        if open && (here.is_none() || here != own) {
            let at = path.unwrap_or_default();
            return Err(format!(
                "{name} is checked out at {}; the run's work was not put on it",
                at.display()
            ));
        }
    }
    // Read before the branch moves (after it, the checkout differs from its new head).
    let clean = match &own {
        Some(own) => clean_card_checkout(repo, own, &full).await,
        None => Err("it is not there".to_owned()),
    };
    let swap = ["update-ref", "--no-deref", &full, &target, base];
    git_text(repo, &swap).await.map_err(|e| {
        format!("{name} moved while the run worked, so its work ({target}) was not put on it: {e}")
    })?;
    let order = RunOrder::of(graph);
    let mut nodes = named;
    nodes.sort_by_key(|n| order.rank(n));
    // Rewritten commits and a branch moved back are said as warnings; a run that only started
    // before the latest work is not.
    let warns = merged && (replayed || unit.fresh);
    let merged = merged.then(|| {
        if replayed {
            format!(
                "The run rewrote commits it started on (an amend or a rebase), so its work was \
                 put on {name} as a new commit on top of {}",
                short_commit(base)
            )
        } else if unit.fresh {
            format!(
                "The run's agent moved {name} back to an earlier commit and worked from there, \
                 so its work was merged on top of {} and the work already on {name} was kept",
                short_commit(base)
            )
        } else {
            format!(
                "The run started before the latest work on {name} ({}), so its work was merged \
                 on top",
                short_commit(base)
            )
        }
    });
    let mut moved = Moved {
        note: merged.clone(),
        note_warns: warns,
        head: (!same).then_some(target),
        nodes,
    };
    let Some(wt) = &unit.worktree else {
        return Ok(moved);
    };
    // Only a checkout proven to be this card's own, with nothing uncommitted, is reset: never
    // the user's files, nor edits someone made in it.
    let synced = match (&own, &clean) {
        (Some(own), Ok(true)) => {
            let reset = git_out(own, &["reset", "--hard", "--quiet"], Some(own)).await;
            matches!(reset, Ok((true, _, _)))
        }
        (Some(_) | None, Ok(_) | Err(_)) => false,
    };
    let shown = match (synced, clean) {
        (true, _) => None,
        (false, Ok(false)) => Some(format!(
            "{name} holds the run's work, but its worktree {} has uncommitted changes, so it \
             was left as it is; commit or discard them there to see the run's work",
            wt.display()
        )),
        (false, Ok(true) | Err(_)) => Some(format!(
            "{name} holds the run's work, but its worktree {} still shows the earlier files",
            wt.display()
        )),
    };
    moved.note_warns |= shown.is_some();
    moved.note = match (merged, shown) {
        (Some(merged), Some(shown)) => Some(format!("{merged}. {shown}")),
        (merged, shown) => merged.or(shown),
    };
    Ok(moved)
}

/// The first characters of a commit id, as Git shows it.
fn short_commit(commit: &str) -> &str {
    commit.get(..8).unwrap_or(commit)
}

/// The commit the run made for `parent` of a fold (one put on top of the tip is a new commit;
/// `made` maps it to the run's).
fn made_of<'a>(made: &'a BTreeMap<String, String>, parent: &'a RunResultBranch) -> &'a str {
    made.get(&parent.commit)
        .map_or(parent.commit.as_str(), String::as_str)
}

/// Whether `tip` holds `commit` (it is `tip` or an earlier commit of it): `commit` is in the
/// tip's history, and a commit made from `tip` follows it.
async fn holds(repo: &Path, tip: &str, commit: &str) -> bool {
    let args = ["merge-base", "--is-ancestor", commit, tip];
    git_text(repo, &args).await.is_ok()
}

/// Where the run's work `target` goes on the unit's branch `name`, whose tip is `base`: `target`
/// itself when it follows `base`; `None` when `base` already holds it. Work of a run that
/// started every node at the tip ([`UnitBranch::fresh`]), that does not follow it and whose
/// history still holds where the unit's first run of the round started
/// ([`UnitBranch::first_base`]) rewrote only the unit's own commits (an agent that amended the
/// checkpoint of the work it left uncommitted, or rebased it): what it changed from the tip is
/// its whole work, put on top of the tip as one commit with its tree and its message, the tip's
/// history kept ([`replayed_on_tip`]; `true` with the commit). Else the run's work stands on an
/// older commit (it was handed one, or its agent moved the branch back to one): it goes on top
/// as a merge commit (the tip its first parent, the run's work its second) when the two changed
/// different lines since the commit they share, so the tip's work is never dropped. Work that
/// changed the same lines, or shares no history with the branch, is refused with which commits
/// and files, and what the person can do. Runs under the repository's lock (the caller's).
async fn on_top_of(
    delivery: &GitDeliveryDriver,
    unit: &UnitBranch,
    target: &str,
) -> Result<Option<(String, bool)>, String> {
    let (repo, name, base) = (unit.repo.as_path(), unit.name.as_str(), unit.base.as_str());
    if git_text(repo, &["merge-base", "--is-ancestor", base, target])
        .await
        .is_ok()
    {
        return Ok(Some((target.to_owned(), false)));
    }
    if git_text(repo, &["merge-base", "--is-ancestor", target, base])
        .await
        .is_ok()
    {
        return Ok(None);
    }
    let shared = git_text(repo, &["merge-base", base, target]).await;
    let first = unit.first_base.as_deref().unwrap_or(base);
    let own_only = match &shared {
        Ok(shared) => holds(repo, shared, first).await,
        Err(_) => false,
    };
    if unit.fresh && own_only {
        let replayed = replayed_on_tip(delivery, unit, target).await?;
        return Ok(replayed.map(|commit| (commit, true)));
    }
    let (tip, work) = (short_commit(base), short_commit(target));
    let Ok(start) = git_text(repo, &["merge-base", base, target]).await else {
        return Err(format!(
            "The run's work ({work}) shares no history with {name} ({tip}), so it was not put \
             on it; retry the step to run it again from {name}"
        ));
    };
    match merge_trees(repo, &start, base, target, false).await? {
        Ok(tree) => {
            let tip_tree = git_text(repo, &["rev-parse", &format!("{base}^{{tree}}")]).await?;
            if tree == tip_tree {
                return Ok(None);
            }
            let message = format!("Put the run's work on {name}");
            let made = delivery
                .commit_tree(repo, &tree, &[base, target], &message)
                .await;
            made.map(|commit| Some((commit, false)))
                .map_err(|e| format!("The run's work could not be merged into {name}: {e}"))
        }
        Err(paths) => {
            const SHOWN: usize = 5;
            let range = format!("{start}..{base}");
            let count = git_text(repo, &["rev-list", "--count", &range]).await;
            let since = match count.as_deref().map(str::trim) {
                Ok("1") => " (1 commit)".to_owned(),
                Ok(n) if !n.is_empty() => format!(" ({n} commits)"),
                Ok(_) | Err(_) => String::new(),
            };
            let more = paths.len().saturating_sub(SHOWN);
            let files = paths.get(..SHOWN).unwrap_or(&paths).join(", ");
            let files = if more > 0 {
                format!("{files} and {more} more")
            } else {
                files
            };
            // The advice first: a turn keeps only the start of a long reason.
            let why = if unit.fresh {
                format!(
                    "its agent moved the branch back to {}, behind {name}'s latest work at \
                     {tip}{since}, and both changed {files}",
                    short_commit(&start)
                )
            } else {
                format!(
                    "the run started from {} and {name} moved on to {tip} meanwhile{since}, \
                     and both changed {files}",
                    short_commit(&start)
                )
            };
            Err(format!(
                "Retry the step to run it again from {name}'s latest work: the run's work \
                 ({work}) was not put on {name}, because {why}"
            ))
        }
    }
}

/// The work `target` of a run that started at the tip `base` of the unit's branch and rewrote
/// commits it started on, put on top of the tip as one new commit: its tree (what the run left,
/// counted from where it started) with the tip as its only parent, and the message of the
/// run's own last commit (a checkpoint's message, which names a hidden ref of an earlier run,
/// is never copied). `None` when its tree is the tip's: it changed nothing.
async fn replayed_on_tip(
    delivery: &GitDeliveryDriver,
    unit: &UnitBranch,
    target: &str,
) -> Result<Option<String>, String> {
    let (repo, name, base) = (unit.repo.as_path(), unit.name.as_str(), unit.base.as_str());
    let tree = git_text(repo, &["rev-parse", &format!("{target}^{{tree}}")]).await?;
    let tip_tree = git_text(repo, &["rev-parse", &format!("{base}^{{tree}}")]).await?;
    if tree == tip_tree {
        return Ok(None);
    }
    let own = git_text(repo, &["log", "-1", "--format=%B", target]).await;
    let message = match own {
        Ok(text) if !text.trim().is_empty() && flow_git_cas::checkpoint_ref(&text).is_none() => {
            text
        }
        Ok(_) | Err(_) => format!("Put the run's work on {name}"),
    };
    let made = delivery.commit_tree(repo, &tree, &[base], &message).await;
    made.map(Some)
        .map_err(|e| format!("The run's work could not be put on {name}: {e}"))
}

/// The Git evidence of a code step's unit once its run's work is on the unit branch: its
/// commits when the branch changed anything since the run started, and a clean tree when no
/// node of the step left changes uncommitted (its checkpoint committed none for it). A code
/// agent that cannot run a shell had its changes committed when it handed them in. A flow
/// step's `workspace` is no checkpoint but the head of its child's branch, the work the child
/// delivered from its own base (and checked at its handover): it is never read as leftovers.
/// Nor is the checkpoint of a program that writes code (a Code node with `writes_code`): a
/// program commits nothing itself, and what it wrote is its work, which its checkpoint commits
/// for it (a Code node that does not write code has its writes thrown away before it hands on,
/// so it never has a checkpoint of its own to read).
/// Only a node's own checkpoint of this run counts for it: a node that changed nothing stands
/// on the commit it started from, which may be another node's checkpoint or one a child
/// session's node made, and that is not its leftovers.
pub(super) async fn unit_git(
    delivery: &GitDeliveryDriver,
    unit: &UnitBranch,
    details: &RunDetailsResponse,
    (graph, in_step): (&FlowGraph, impl Fn(&NodeId) -> bool),
) -> Result<flow_contracts::GitEvidence, String> {
    // Whose head is its work, never leftovers: a flow step and a program that writes code.
    let delivers = |id: &NodeId| {
        (graph.nodes.iter()).any(|n| {
            &n.id == id
                && matches!(
                    n.kind,
                    NodeKind::SubFlow { .. }
                        | NodeKind::Code {
                            writes_code: true,
                            ..
                        }
                )
        })
    };
    let (repo, head) = (&unit.repo, format!("refs/heads/{}", unit.name));
    let changed = git_text(repo, &["diff", "--quiet", &unit.base, &head])
        .await
        .is_err();
    let range = format!("{}..{head}", unit.base);
    let count = git_text(repo, &["rev-list", "--count", &range]).await?;
    let mut tree_clean = true;
    let workspace = PortId::from(flow_contracts::ports::HARNESS_OUT_WORKSPACE);
    // A flow step's head in every folder (its `commit_sha` here, its `folder_heads` elsewhere)
    // is its child's delivered work, never a checkpoint, and a code-writing program's
    // checkpoint holds what it wrote: only the other nodes are read.
    let checkpoints =
        (details.nodes.iter()).filter(|n| in_step(&n.node_id) && !delivers(&n.node_id));
    for node in checkpoints {
        let Some(FlowValue::Workspace(snap)) = node.outputs.get(&workspace) else {
            continue;
        };
        // In another folder, the node's head there; one it left as it was is no checkpoint.
        let heads = snap.folder_heads.as_ref();
        // A node that changed nothing stands where the run started: no checkpoint of its own.
        let head = if unit.extra {
            heads.and_then(|h| h.get(&unit.folder_id))
        } else {
            Some(&snap.commit_sha)
        };
        let head = head.filter(|h| **h != unit.base);
        if let Some(head) = head.filter(|h| !h.is_empty()) {
            let named = if unit.extra {
                flow_contracts::folder_worktree_node(&node.node_id, &unit.folder_id)
            } else {
                node.node_id.clone()
            };
            let own = format!("refs/flows/{}/{named}/", details.summary.run_id);
            let message = git_text(repo, &["log", "-1", "--format=%B", head, "--"]).await?;
            let mine = flow_git_cas::checkpoint_ref(&message).is_some_and(|r| r.starts_with(&own));
            if mine {
                let left = delivery.left_uncommitted(repo, head).await;
                tree_clean &= !left.map_err(|e| e.to_string())?;
            }
        }
    }
    Ok(flow_contracts::GitEvidence {
        commits_after_start: if changed {
            count.parse().unwrap_or(0)
        } else {
            0
        },
        tree_clean,
    })
}

/// Whether `wt` is the checkout of `full_ref` in `repo` (see [`card_checkout`]) with nothing
/// uncommitted, untracked files included; an error when it is not that checkout.
pub(super) async fn clean_card_checkout(
    repo: &Path,
    wt: &Path,
    full_ref: &str,
) -> Result<bool, String> {
    card_checkout(repo, wt, full_ref).await?;
    let status = ["status", "--porcelain", "--untracked-files=all"];
    match git_out(wt, &status, Some(wt)).await? {
        (true, out, _) => Ok(out.is_empty()),
        (false, _, err) => Err(err),
    }
}

/// Merges `theirs` into `ours` (trees or commits) over `base` without touching any checkout:
/// the merged tree, or the conflicting paths. With `prefer_theirs`, `theirs` wins conflicting
/// lines.
pub(super) async fn merge_trees(
    repo: &Path,
    base: &str,
    ours: &str,
    theirs: &str,
    prefer_theirs: bool,
) -> Result<Result<String, Vec<String>>, String> {
    let mut args = vec!["merge-tree", "--write-tree", "--name-only"];
    if prefer_theirs {
        args.extend(["-X", "theirs"]);
    }
    args.extend(["--merge-base", base, ours, theirs]);
    let (ok, out, err) = git_out(repo, &args, None).await?;
    let mut lines = out.lines();
    let tree = lines.next().unwrap_or_default().to_owned();
    if ok {
        return Ok(Ok(tree));
    }
    let paths: Vec<String> = lines
        .take_while(|l| !l.is_empty())
        .map(str::to_owned)
        .collect();
    if paths.is_empty() {
        Err(format!("git merge-tree failed: {err}"))
    } else {
        Ok(Err(paths))
    }
}

/// The order a run's graph runs its nodes in: a topological order of its forward edges (a
/// loop's members in the order each round runs them), and which nodes reach which by any path.
pub(super) struct RunOrder {
    pub(super) rank: BTreeMap<NodeId, usize>,
    pub(super) reaches: BTreeMap<NodeId, BTreeSet<NodeId>>,
}

impl RunOrder {
    pub(super) fn of(graph: &FlowGraph) -> Self {
        let mut next: BTreeMap<&NodeId, Vec<&NodeId>> = BTreeMap::new();
        let mut incoming: BTreeMap<&NodeId, usize> =
            graph.nodes.iter().map(|n| (&n.id, 0)).collect();
        // Forward edges only: a LoopBack edge would make two members that run side by side
        // in one round look related (C, round N -> loop -> B, round N + 1), and their
        // conflicting lines would then be resolved silently instead of failing the card.
        for edge in &graph.edges {
            if edge.kind == flow_contracts::EdgeKind::Forward {
                next.entry(&edge.source_node)
                    .or_default()
                    .push(&edge.target_node);
                *incoming.entry(&edge.target_node).or_default() += 1;
            }
        }
        let mut rank = BTreeMap::new();
        let mut ready: Vec<&NodeId> = (graph.nodes.iter().map(|n| &n.id))
            .filter(|id| incoming.get(id) == Some(&0))
            .collect();
        while let Some(id) = ready.pop() {
            rank.insert(id.clone(), rank.len());
            let forward = graph
                .edges
                .iter()
                .filter(|e| &e.source_node == id && e.kind == flow_contracts::EdgeKind::Forward);
            for edge in forward {
                if let Some(left) = incoming.get_mut(&edge.target_node) {
                    *left = left.saturating_sub(1);
                    if *left == 0 {
                        ready.push(&edge.target_node);
                    }
                }
            }
        }
        let reaches = reach_sets(graph.nodes.iter().map(|n| &n.id), &next);
        Self { rank, reaches }
    }

    /// Where `node` comes in the run (a node on a cycle of forward edges comes last).
    pub(super) fn rank(&self, node: &NodeId) -> usize {
        self.rank.get(node).copied().unwrap_or(usize::MAX)
    }

    /// Whether one of the two nodes reaches the other.
    pub(super) fn related(&self, a: &NodeId, b: &NodeId) -> bool {
        let reach =
            |from: &NodeId, to: &NodeId| self.reaches.get(from).is_some_and(|r| r.contains(to));
        reach(a, b) || reach(b, a)
    }
}

/// Which nodes each node reaches through `next` (its forward edges), by any path.
pub(super) fn reach_sets<'a>(
    nodes: impl Iterator<Item = &'a NodeId>,
    next: &BTreeMap<&'a NodeId, Vec<&'a NodeId>>,
) -> BTreeMap<NodeId, BTreeSet<NodeId>> {
    let mut reaches = BTreeMap::new();
    for node in nodes {
        let mut seen = BTreeSet::new();
        let mut todo = vec![node];
        while let Some(at) = todo.pop() {
            for to in next.get(at).into_iter().flatten() {
                if seen.insert((*to).clone()) {
                    todo.push(to);
                }
            }
        }
        reaches.insert(node.clone(), seen);
    }
    reaches
}

/// One finished card to merge into the session branch of one repository.
pub(super) struct CardMerge {
    pub(super) folder_id: String,
    pub(super) repo: PathBuf,
    pub(super) session_branch: String,
    pub(super) code: String,
    pub(super) title: String,
    pub(super) agent: Option<String>,
    pub(super) card_branch: String,
    /// Where `WorkspacePaths::card_worktree` puts the card's checkout in this repository.
    pub(super) worktree: PathBuf,
    pub(super) mode: CommitAuthorMode,
    /// The folder's asset paths: a new binary file outside them is refused; empty checks none.
    pub(super) asset_paths: Vec<String>,
}

pub(super) fn finding(message: String, path: Option<String>) -> OutputFinding {
    OutputFinding {
        severity: FindingSeverity::Error,
        message,
        path,
    }
}

/// Why a card could not be merged before going Done.
/// What [`Driver::merge_done_cards`] found its unit's agent must fix.
#[derive(Default)]
pub(super) struct DoneMerge {
    /// Conflicts, forbidden files and the like.
    pub(super) findings: Vec<OutputFinding>,
    /// The cards whose check failed on the combined code (R1), each with the refusal a send
    /// back takes and its findings (the brief).
    pub(super) retested: Vec<(CardId, MergeRefusal, Vec<OutputFinding>)>,
}

impl DoneMerge {
    pub(super) fn is_empty(&self) -> bool {
        self.findings.is_empty() && self.retested.is_empty()
    }

    /// Every finding, a failed re-test's brief among them: what a unit's end repairs.
    pub(super) fn all_findings(self) -> Vec<OutputFinding> {
        let briefs = (self.retested.into_iter()).flat_map(|(_, _, found)| found);
        self.findings.into_iter().chain(briefs).collect()
    }
}

/// The refusal a card sent back after its check failed on the combined code takes (R1):
/// its agent's to fix, with the brief, and the sentence a second failure leaves in Blocked.
pub(super) fn retest_merge_refusal(m: &CardMerge, refusal: &Refusal) -> Option<MergeRefusal> {
    let Refusal::Retest {
        brief,
        with_cards,
        evidence,
    } = refusal
    else {
        return None;
    };
    let why = format!(
        "{} cannot land on {} yet: {}",
        m.code,
        m.session_branch,
        refusal.why(&m.session_branch)
    );
    let timeout = flow_engine::session_engine::retest::CHECK_TIMEOUT_SECS;
    Some(MergeRefusal {
        why,
        agents: true,
        conflicts: Vec::new(),
        landed: with_cards.clone(),
        brief: Some(brief.clone()),
        blocked: Some(
            flow_engine::session_engine::retest::retest_blocked_sentence(
                with_cards, evidence, timeout,
            ),
        ),
    })
}

pub(super) struct MergeRefusal {
    pub(super) why: String,
    pub(super) agents: bool,
    pub(super) conflicts: Vec<(String, Vec<String>)>,
    /// The cards that landed on the session branch while it was built, for a conflict's words.
    pub(super) landed: Vec<String>,
    /// What its builder is told when it goes back to work (a failed re-test); `None`: the
    /// conflict brief or `why`.
    pub(super) brief: Option<String>,
    /// The sentence a failed re-test leaves on the card when it goes to Blocked instead.
    pub(super) blocked: Option<String>,
}

/// Plain-sentence brief for the builder after a first merge conflict, naming each session
/// branch to bring in, the conflicting files and the cards that landed meanwhile (`landed`).
pub(super) fn conflict_brief(conflicts: &[(String, Vec<String>)], landed: &[String]) -> String {
    let with = if landed.is_empty() {
        String::new()
    } else {
        format!(" with work that landed meanwhile: {}", landed.join(", "))
    };
    (conflicts.iter())
        .map(|(branch, files)| {
            if files.is_empty() {
                format!(
                    "Your branch could not be merged into {branch} because of a merge \
                     conflict{with}. Bring {branch} into your branch, resolve the conflict, and \
                     commit the result."
                )
            } else {
                format!(
                    "Your branch could not be merged into {branch} because of conflicts in \
                     {}{with}. Bring {branch} into your branch, resolve the conflicts in those \
                     files, and commit the result.",
                    files.join(", ")
                )
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// One sentence explaining a second merge conflict that moved the card to Blocked, naming the
/// conflicting files and what the user can do next.
pub(super) fn conflict_blocked_sentence(conflicts: &[(String, Vec<String>)]) -> String {
    let mut files = Vec::new();
    for (_, list) in conflicts {
        for file in list {
            if !files.contains(file) {
                files.push(file.clone());
            }
        }
    }
    if files.is_empty() {
        "The merge still conflicts: return the card to the Backlog, or try the merge again once \
         the branch is fixed."
            .to_owned()
    } else {
        format!(
            "The merge still conflicts in {}: return the card to the Backlog, or try the merge \
             again once the branch is fixed.",
            files.join(", ")
        )
    }
}

/// One sentence for a merge conflict whose builder runs `cli`, a CLI that cannot run git: its
/// agent was not asked to fix it (it could not bring the branch in), and what the person can do.
pub(super) fn conflict_by_hand_sentence(cli: &str, conflicts: &[(String, Vec<String>)]) -> String {
    let mut files: Vec<&str> = Vec::new();
    for file in conflicts.iter().flat_map(|(_, list)| list) {
        if !files.contains(&file.as_str()) {
            files.push(file);
        }
    }
    let branches: Vec<&str> = conflicts.iter().map(|(b, _)| b.as_str()).collect();
    let within = if files.is_empty() {
        String::new()
    } else {
        format!(" in {}", files.join(", "))
    };
    format!(
        "{cli} cannot merge branches, so its agent was not asked to fix this. Bring {} into the \
         card's branch and resolve the conflicts{within} by hand, then try the merge again; or \
         return the card to the Backlog.",
        branches.join(" and ")
    )
}

/// Why a card was not merged.
pub(super) enum Refusal {
    /// Lines that conflict with the session branch: its agent's to fix once, then the user's.
    Conflict(Vec<String>),
    /// Files the clean-code patterns forbid: its agent's to fix.
    Agent(Vec<OutputFinding>),
    /// Anything its agent cannot fix (no Git identity, a session branch that is symbolic, open
    /// in a checkout or moved, a lost compare-and-swap, a Git error): the user's, in their words.
    User(String),
    /// The folder's check command fails on the card's work combined with what landed on the
    /// session branch while it was built (`with_cards`; that work is in the card's branch now):
    /// its builder's to fix, told `brief`. Not a conflict: no branch is left to bring in.
    Retest {
        with_cards: Vec<String>,
        evidence: flow_contracts::CheckCommandEvidence,
        brief: String,
    },
}

impl Refusal {
    pub(super) fn why(&self, session_branch: &str) -> String {
        match self {
            Self::Conflict(files) => (files.iter())
                .map(|path| format!("{path} (conflicts with {session_branch})"))
                .collect::<Vec<_>>()
                .join("; "),
            Self::Agent(findings) => (findings.iter())
                .map(|f| match &f.path {
                    Some(path) => format!("{path} ({})", f.message),
                    None => f.message.clone(),
                })
                .collect::<Vec<_>>()
                .join("; "),
            Self::User(why) => why.clone(),
            Self::Retest {
                with_cards,
                evidence,
                ..
            } => format!(
                "its check fails together with {}: `{}` {}",
                flow_engine::session_engine::retest::landed_words(with_cards),
                evidence.command,
                flow_engine::session_engine::retest::check_end_words(
                    evidence,
                    flow_engine::session_engine::retest::CHECK_TIMEOUT_SECS
                )
            ),
        }
    }

    pub(super) fn into_findings(self, session_branch: &str) -> Option<Vec<OutputFinding>> {
        match self {
            Self::Conflict(files) => {
                let conflict = format!("conflicts with {session_branch}");
                Some(
                    files
                        .into_iter()
                        .map(|f| finding(conflict.clone(), Some(f)))
                        .collect(),
                )
            }
            Self::Agent(findings) => Some(findings),
            Self::User(_) => None,
            Self::Retest { brief, .. } => Some(vec![finding(brief, None)]),
        }
    }
}

/// Merges every card of `merges`, in order, into its session branch (`Merge <code>: <title>`
/// keeping the agent's commits, or `<code>: <title>` squashed, as the repository's own
/// identity), or none of them. First every card is checked (see [`precheck_card`]); anything
/// refused merges nothing anywhere. A merge that then fails (a lost compare-and-swap) stops
/// there and leaves the rest unmerged; it is never forced. Only once every merge is in are the
/// cards' worktrees removed; their branches stay. Returns the refused cards with why, notes on
/// worktrees kept, the commits made and what each merge tried gave.
pub(super) type Commits = Vec<(PathBuf, String)>;

/// `(folder_id, merged_base_sha, merged_head_sha)` for one folder a card was merged in.
pub(super) type MergedPair = (String, String, String);

/// What each merge tried gave: its commit, nothing to merge, or the files of a conflict,
/// and for `Merged` the `(merged_base_sha, merged_head_sha)` read before the Git merge.
pub(super) type Outcomes<'a> = Vec<(&'a CardMerge, MergeOutcome, Option<(String, String)>)>;

/// `found` with each of `carried` in place of the pair `found` has for its folder (added when
/// it has none): what a unit's end merged wins over what Git is read for later.
pub(super) fn carry_pairs(found: Vec<MergedPair>, carried: &[MergedPair]) -> Vec<MergedPair> {
    let mut pairs: Vec<MergedPair> = (found.into_iter())
        .filter(|(folder, _, _)| !carried.iter().any(|(f, _, _)| f == folder))
        .collect();
    pairs.extend(carried.iter().cloned());
    pairs
}

/// Updates `card.folder_commits` with reviewed heads (`(folder_id, reviewed_sha)`) and merged
/// pairs (`(folder_id, merged_base_sha, merged_head_sha)`), keeping at most one entry per
/// folder and leaving untouched fields as they were.
pub(super) fn record_folder_commits(
    card: &mut SessionCard,
    reviewed: &[(String, String)],
    merged: &[MergedPair],
) {
    if reviewed.is_empty() && merged.is_empty() {
        return;
    }
    let entries = card.folder_commits.get_or_insert_with(Vec::new);
    for (folder_id, sha) in reviewed {
        if let Some(entry) = entries.iter_mut().find(|e| &e.folder_id == folder_id) {
            entry.reviewed_sha = Some(sha.clone());
        } else {
            entries.push(CardFolderCommits {
                folder_id: folder_id.clone(),
                reviewed_sha: Some(sha.clone()),
                merged_base_sha: None,
                merged_head_sha: None,
            });
        }
    }
    for (folder_id, base, head) in merged {
        if let Some(entry) = entries.iter_mut().find(|e| &e.folder_id == folder_id) {
            entry.merged_base_sha = Some(base.clone());
            entry.merged_head_sha = Some(head.clone());
        } else {
            entries.push(CardFolderCommits {
                folder_id: folder_id.clone(),
                reviewed_sha: None,
                merged_base_sha: Some(base.clone()),
                merged_head_sha: Some(head.clone()),
            });
        }
    }
}

/// When the newest squash of `card_branch` on `session_branch` took the card's head as it is
/// now, the merge base the card forked from and that head (`(merged_base_sha,
/// merged_head_sha)`): the card is in, squashed.
pub(super) async fn find_card_squash(
    repo: &Path,
    session_branch: &str,
    card_branch: &str,
) -> Option<(String, String)> {
    let card_ref = format!("refs/heads/{card_branch}^{{commit}}");
    let session_ref = format!("refs/heads/{session_branch}^{{commit}}");
    let card_head = git_text(repo, &["rev-parse", "--verify", "--quiet", &card_ref])
        .await
        .ok()?;
    let session_head = git_text(repo, &["rev-parse", "--verify", "--quiet", &session_ref])
        .await
        .ok()?;
    let squashed = squashed_card_head(repo, &session_head, card_branch).await;
    if squashed.ok().flatten().as_deref() != Some(card_head.as_str()) {
        return None;
    }
    let base = git_text(repo, &["merge-base", &session_head, &card_head])
        .await
        .ok()?;
    Some((base, card_head))
}

/// If `card_branch`'s head is an ancestor of `session_branch`, returns the first merge commit
/// on `session_branch` whose second parent is that head, together with the merge base of its
/// parents and the card head (`(merge_commit, merged_base_sha, merged_head_sha)`).
pub(super) async fn find_card_merge_commit(
    repo: &Path,
    session_branch: &str,
    card_branch: &str,
) -> Option<(String, String, String)> {
    let card_ref = format!("refs/heads/{card_branch}^{{commit}}");
    let session_ref = format!("refs/heads/{session_branch}^{{commit}}");
    let card_head = git_text(repo, &["rev-parse", "--verify", "--quiet", &card_ref])
        .await
        .ok()?;
    let session_head = git_text(repo, &["rev-parse", "--verify", "--quiet", &session_ref])
        .await
        .ok()?;
    git_text(
        repo,
        &["merge-base", "--is-ancestor", &card_head, &session_head],
    )
    .await
    .ok()?;
    let range = format!("{card_head}..{session_head}");
    let listed = git_text(
        repo,
        &[
            "rev-list",
            "--merges",
            "--ancestry-path",
            "--reverse",
            "--parents",
            &range,
        ],
    )
    .await
    .ok()?;
    let (merge_commit, parent1) = listed.lines().find_map(|line| {
        let mut parts = line.split_whitespace();
        let commit = parts.next()?;
        let p1 = parts.next()?;
        let p2 = parts.next()?;
        (p2 == card_head).then(|| (commit.to_owned(), p1.to_owned()))
    })?;
    let base = git_text(repo, &["merge-base", &parent1, &card_head])
        .await
        .ok()?;
    Some((merge_commit, base, card_head))
}

pub(super) async fn merge_all_or_none<'a>(
    delivery: &GitDeliveryDriver,
    merges: &'a [CardMerge],
    patterns: &[String],
    before: &mut dyn BeforeMerge,
) -> (
    Vec<(&'a CardMerge, Refusal)>,
    Vec<(ActivityLevel, String)>,
    Commits,
    Outcomes<'a>,
) {
    let (mut refused, mut todo, mut outcomes) = (Vec::new(), Vec::new(), Vec::new());
    let mut probed: HashMap<PathBuf, String> = HashMap::new();
    // Each repository's session head as the checks saw it: every merge must start from there
    // (or from the merge before it), so a branch moved in between merges nothing more.
    let mut heads: HashMap<PathBuf, String> = HashMap::new();
    for m in merges {
        match precheck_card(delivery, m, patterns, &mut probed, &mut heads).await {
            Ok(true) => todo.push(m),
            Ok(false) => {}
            Err(refusal) => {
                if let Refusal::Conflict(files) = &refusal {
                    outcomes.push((
                        m,
                        MergeOutcome::Conflict {
                            files: files.clone(),
                        },
                        None,
                    ));
                }
                refused.push((m, refusal));
            }
        }
    }
    if !refused.is_empty() {
        return (refused, Vec::new(), Vec::new(), outcomes);
    }
    let mut merged: Vec<&CardMerge> = Vec::new();
    let mut commits = Vec::new();
    // The cards merged before a refused one stay merged (a branch only moves forward): say so.
    let already = |merged: &[&CardMerge]| -> Vec<(ActivityLevel, String)> {
        (merged.iter())
            .map(|done| {
                let text = format!(
                    "{} is already in {} of {}",
                    done.code,
                    done.session_branch,
                    done.repo.display()
                );
                (ActivityLevel::Info, text)
            })
            .collect()
    };
    let mut retested: Option<&str> = None;
    // The card head each (card, folder) was judged on: its merge lands that head or nothing.
    let mut tested: HashMap<(&str, &Path), String> = HashMap::new();
    for (at, m) in todo.iter().enumerate() {
        // Each card's folders are re-tested before any of its merges, on the head its merges
        // start from (the card merged before it included).
        if retested != Some(m.code.as_str()) {
            retested = Some(m.code.as_str());
            for r in todo[at..].iter().take_while(|r| r.code == m.code) {
                match retest_before_merge(before, r, &mut heads).await {
                    Ok(judged) => {
                        if let Some(head) = judged {
                            tested.insert((r.code.as_str(), r.repo.as_path()), head);
                        }
                    }
                    Err(refusal) => {
                        return (vec![(*r, refusal)], already(&merged), commits, outcomes);
                    }
                }
            }
        }
        let m = *m;
        // One line: a title with line breaks could open a trailer block of its own.
        let (code, title) = (&m.code, one_line(&m.title, 200));
        let message = match m.mode {
            CommitAuthorMode::KeepAgentName => format!("Merge {code}: {title}"),
            CommitAuthorMode::UseGitConfig => format!("{code}: {title}"),
        };
        let card_ref = format!("refs/heads/{}^{{commit}}", m.card_branch);
        let before = match (
            heads.get(&m.repo),
            git_text(&m.repo, &["rev-parse", "--verify", "--quiet", &card_ref]).await,
        ) {
            (Some(session_head), Ok(card_head)) => {
                git_text(&m.repo, &["merge-base", session_head, &card_head])
                    .await
                    .ok()
                    .map(|base| (base, card_head))
            }
            (Some(_), Err(_)) | (None, Ok(_) | Err(_)) => None,
        };
        let req = MergeCardRequest {
            repo: m.repo.clone(),
            session_branch: m.session_branch.clone(),
            card_branch: m.card_branch.clone(),
            message,
            author_mode: m.mode,
            agent_name: m.agent.clone(),
            expected_session_head: heads.get(&m.repo).cloned(),
            expected_card_head: tested.get(&(m.code.as_str(), m.repo.as_path())).cloned(),
        };
        let outcome = delivery.merge_card(&req).await;
        if let Ok(outcome) = &outcome {
            let pair = matches!(outcome, MergeOutcome::Merged { .. })
                .then_some(())
                .and(before);
            outcomes.push((m, outcome.clone(), pair));
        }
        let failed = match outcome {
            Ok(MergeOutcome::Merged { commit }) => {
                commits.push((m.repo.clone(), commit.clone()));
                heads.insert(m.repo.clone(), commit);
                merged.push(m);
                continue;
            }
            Ok(MergeOutcome::NothingToMerge) => continue,
            Ok(MergeOutcome::Conflict { files }) => Refusal::Conflict(files),
            Err(err) => Refusal::User(err.to_string()),
        };
        return (vec![(m, failed)], already(&merged), commits, outcomes);
    }
    let mut notes = Vec::new();
    for m in merges {
        let removed = remove_clean_card_worktree(delivery, &m.repo, &m.worktree, &m.card_branch);
        if let Err(why) = removed.await {
            let wt = m.worktree.display();
            let text = format!("{} kept its worktree {wt}: {why}", m.code);
            notes.push((ActivityLevel::Warning, text));
        }
    }
    (Vec::new(), notes, commits, outcomes)
}

/// Runs `before` (the re-test) for `m` on its repository's head in `heads`, with the card head
/// it judged. When the session branch moved while it ran (nothing in this pass moves it,
/// something outside may), the head is read again and the re-test runs once more on it; when
/// the card's branch moved (a commit made meanwhile), it runs once more whatever Git says. A
/// branch that moves again is left to the merge's own compare-and-swap, which refuses it. A
/// store error refuses the merge as the user's to see (the merge is tried again on the next
/// pass).
async fn retest_before_merge(
    before: &mut dyn BeforeMerge,
    m: &CardMerge,
    heads: &mut HashMap<PathBuf, String>,
) -> Result<Option<String>, Refusal> {
    let session_ref = format!("refs/heads/{}^{{commit}}", m.session_branch);
    let card_ref = format!("refs/heads/{}^{{commit}}", m.card_branch);
    let mut forced = false;
    for again in [false, true] {
        let Some(head) = heads.get(&m.repo).cloned() else {
            return Ok(None);
        };
        let judged = match before.before_merge(m, &head, forced).await {
            Ok(Retested::Lands(judged)) => judged,
            Ok(Retested::Refused(refusal)) => return Err(refusal),
            Err(err) => return Err(Refusal::User(err.to_string())),
        };
        let now = git_text(&m.repo, &["rev-parse", "--verify", &session_ref]).await;
        let card_now = git_text(&m.repo, &["rev-parse", "--verify", &card_ref]).await;
        let card_moved = judged.is_some() && card_now.ok() != judged;
        let session_moved = matches!(&now, Ok(now) if now != &head);
        if again || !(card_moved || session_moved) {
            return Ok(judged);
        }
        if let Ok(now) = now {
            heads.insert(m.repo.clone(), now);
        }
        forced = card_moved;
    }
    Ok(None)
}

/// Checks, under the repository's lock, that a card can be merged without merging it: the
/// files its commits add against the clean-code patterns, a session branch that is not a
/// symbolic ref nor open in any checkout (the user's included), the repository's identity
/// (author and committer), the binary files the card adds against the folder's asset paths,
/// and a dry merge onto the session head with the cards before it in `probed` (each
/// repository's tree so far). `false` when the card's branch is not in this repository.
/// Forbidden files, stray binary files and conflicts are the agent's to fix; the rest is the
/// user's.
pub(super) async fn precheck_card(
    delivery: &GitDeliveryDriver,
    m: &CardMerge,
    patterns: &[String],
    probed: &mut HashMap<PathBuf, String>,
    heads: &mut HashMap<PathBuf, String>,
) -> Result<bool, Refusal> {
    let repo = m.repo.as_path();
    let _repo = (delivery.lock_repo(repo).await).map_err(|e| Refusal::User(e.to_string()))?;
    let card_ref = format!("refs/heads/{}^{{commit}}", m.card_branch);
    let session_ref = format!("refs/heads/{}", m.session_branch);
    let Ok(card_head) = git_text(repo, &["rev-parse", "--verify", "--quiet", &card_ref]).await
    else {
        return Ok(false);
    };
    if git_text(repo, &["symbolic-ref", "-q", &session_ref])
        .await
        .is_ok()
    {
        return Err(Refusal::User(format!(
            "{} is a symbolic ref; make it a plain branch (or delete it) in {}",
            m.session_branch,
            repo.display()
        )));
    }
    let listed = git_text(repo, &["worktree", "list", "--porcelain"]).await;
    let open_at = (listed.map_err(Refusal::User)?.split("\n\n"))
        .filter(|b| {
            b.lines()
                .any(|l| l.strip_prefix("branch ") == Some(session_ref.as_str()))
        })
        .find_map(|b| {
            b.lines()
                .find_map(|l| l.strip_prefix("worktree "))
                .map(str::to_owned)
        });
    if let Some(at) = open_at {
        return Err(Refusal::User(format!(
            "{} is checked out at {at}; close that checkout or switch it to another branch",
            m.session_branch
        )));
    }
    // Read as the merge commits: through the driver's Git configuration, never the daemon's
    // identity variables.
    (delivery.require_identity(repo).await).map_err(|e| Refusal::User(e.to_string()))?;
    let head = format!("{session_ref}^{{commit}}");
    let session_head = git_text(repo, &["rev-parse", "--verify", &head]).await;
    let session_head = session_head.map_err(Refusal::User)?;
    // One head per repository for the whole check: a branch that moves meanwhile is refused.
    let seen = heads
        .entry(repo.to_path_buf())
        .or_insert_with(|| session_head.clone());
    if *seen != session_head {
        let moved = format!("{} moved while the cards were checked", m.session_branch);
        return Err(Refusal::User(moved));
    }
    let range = format!("{session_head}..{card_head}");
    let log = ["log", "--reverse", "--name-status", "-M", "-z", "--format="];
    let log = git_text(repo, &[&log[..], &[&range, "--"]].concat()).await;
    let check = evaluate_added_paths(&path_changes(&log.map_err(Refusal::User)?), patterns);
    let rejected = CodeOutputCheck.check_clean_code(&check).findings;
    if !rejected.is_empty() {
        return Err(Refusal::Agent(rejected));
    }
    // A new file Git marks binary (`-\t-\t<path>` in numstat) outside the folder's asset paths
    // is its agent's to move. Git reads the trees: no file is opened here.
    if !m.asset_paths.is_empty() {
        let card_side = format!("{session_head}...{card_head}");
        let numstat = [
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            "--numstat",
            "-z",
            "--diff-filter=A",
            &card_side,
            "--",
        ];
        let listed = git_text(repo, &numstat).await.map_err(Refusal::User)?;
        let binary: Vec<String> = (listed.split('\0'))
            .filter_map(|record| record.trim_start().strip_prefix("-\t-\t"))
            .map(str::to_owned)
            .collect();
        let stray = stray_asset_findings(&binary, &m.asset_paths);
        if !stray.is_empty() {
            return Err(Refusal::Agent(stray));
        }
    }
    let is_ancestor = |a: String, b: String| async move {
        git_text(repo, &["merge-base", "--is-ancestor", &a, &b])
            .await
            .is_ok()
    };
    let squashed = match m.mode {
        CommitAuthorMode::KeepAgentName => None,
        CommitAuthorMode::UseGitConfig => {
            let read = squashed_card_head(repo, &session_head, &m.card_branch).await;
            read.map_err(|e| Refusal::User(e.to_string()))?
        }
    };
    let merged = is_ancestor(card_head.clone(), session_head.clone()).await;
    if merged || squashed.as_deref() == Some(card_head.as_str()) {
        return Ok(true);
    }
    // As merge_card does: a squashed card merges from the head its last squash took.
    let base = match squashed {
        Some(from) if is_ancestor(from.clone(), card_head.clone()).await => from,
        Some(_) | None => {
            let base = git_text(repo, &["merge-base", &session_head, &card_head]).await;
            base.map_err(Refusal::User)?
        }
    };
    let ours = probed.get(repo).cloned().unwrap_or(session_head);
    match merge_trees(repo, &base, &ours, &card_head, false)
        .await
        .map_err(Refusal::User)?
    {
        Ok(tree) => {
            probed.insert(repo.to_path_buf(), tree);
            Ok(true)
        }
        Err(paths) => Err(Refusal::Conflict(paths)),
    }
}

/// Removes a card's worktree `wt` of `repo`, only when it is proven the checkout of the card
/// branch `branch` with nothing uncommitted (untracked files included); its branch stays. An
/// absent worktree is nothing to remove. `Err` says why it was kept.
pub(crate) async fn remove_clean_card_worktree(
    delivery: &GitDeliveryDriver,
    repo: &Path,
    wt: &Path,
    branch: &str,
) -> Result<(), String> {
    let Ok(wt) = tokio::fs::canonicalize(wt).await else {
        return Ok(());
    };
    let card_ref = format!("refs/heads/{branch}");
    if !clean_card_checkout(repo, &wt, &card_ref).await? {
        return Err("it has uncommitted changes".to_owned());
    }
    let checkout = CardWorktree {
        path: wt.clone(),
        branch: branch.to_owned(),
    };
    (delivery.remove_card_worktree(repo, &checkout).await).map_err(|e| e.to_string())
}

/// The changes of `git log --name-status -M -z` output, oldest first as given; a rename is the
/// removal of its old path and the addition of its new one. Fields are NUL-separated, so a path
/// is taken exactly as it is.
pub(super) fn path_changes(log: &str) -> Vec<PathChange> {
    let mut fields = log.split('\0');
    let mut changes = Vec::new();
    while let Some(status) = fields.next() {
        let status = status.trim_start_matches('\n');
        let Some(kind) = status.chars().next() else {
            continue;
        };
        let Some(path) = fields.next().map(str::to_owned) else {
            break;
        };
        match kind {
            'R' | 'C' => {
                let Some(to) = fields.next().map(str::to_owned) else {
                    break;
                };
                if kind == 'R' {
                    changes.push(PathChange::Removed(path));
                }
                changes.push(PathChange::Added(to));
            }
            'A' => changes.push(PathChange::Added(path)),
            'D' => changes.push(PathChange::Removed(path)),
            _ => changes.push(PathChange::Modified(path)),
        }
    }
    changes
}

/// Removes the card worktrees a deleted session leaves: each checkout in
/// `.prometheon/worktrees/sessions/<session id>/<folder id>/` of a linked Git folder that is
/// proven the checkout of one of this session's card branches, with nothing uncommitted. Their
/// branches stay. A worktree with changes (or not proven) is kept, and logged; nothing outside
/// that session's folder is touched.
pub(crate) async fn remove_session_card_worktrees(
    store: &WorkspaceStore,
    runs: &RunManager,
    session: &Session,
) {
    let folders = load_probed_project_folders(store, session.project_id.as_ref(), 0).await;
    let folders = folders.unwrap_or_default();
    let delivery = runs.delivery_driver();
    let prefix = format!(
        "{APP_BRANCH_PREFIX}card-{}-",
        session_short_hash(&session.id)
    );
    let paths = store.paths();
    let probe = CardId::new("probe");
    let mut session_dir = None;
    for folder in folders.iter().filter(|f| f.is_git_repo == Some(true)) {
        let Some(dir) = paths.card_worktree(&session.id, &folder.id, &probe) else {
            continue;
        };
        let Some(dir) = dir.parent().map(Path::to_path_buf) else {
            continue;
        };
        let Some(this_session) = dir.parent().map(Path::to_path_buf) else {
            continue;
        };
        if !tokio::fs::try_exists(&dir).await.unwrap_or(false) {
            continue;
        }
        session_dir = Some(this_session.clone());
        // No level of the walk may be a link: it could lead to a checkout of the user's.
        let levels = [
            paths.worktrees.clone(),
            paths.worktrees.join("sessions"),
            this_session,
            dir.clone(),
        ];
        let mut linked = false;
        for level in &levels {
            linked |= is_link(level).await;
        }
        if linked {
            tracing::warn!(session = %session.id, "left the card worktrees of a deleted session: a link on their path");
            continue;
        }
        let Ok(real_dir) = tokio::fs::canonicalize(&dir).await else {
            continue;
        };
        let Ok(mut entries) = tokio::fs::read_dir(&dir).await else {
            continue;
        };
        while let Ok(Some(entry)) = entries.next_entry().await {
            let wt = entry.path();
            let inside = match tokio::fs::canonicalize(&wt).await {
                Ok(real) => real.parent() == Some(real_dir.as_path()),
                Err(_) => false,
            };
            if is_link(&wt).await || !inside {
                tracing::warn!(
                    session = %session.id,
                    entry = %wt.display(),
                    "left a link in the card worktrees of a deleted session"
                );
                continue;
            }
            let head = git_out(&wt, &["symbolic-ref", "--short", "HEAD"], Some(&wt)).await;
            let kept = match head {
                Ok((true, branch, _)) if branch.starts_with(&prefix) => {
                    remove_clean_card_worktree(&delivery, &folder.path, &wt, &branch).await
                }
                Ok(_) | Err(_) => Err("it is not a checkout of one of its card branches".into()),
            };
            if let Err(why) = kept {
                tracing::warn!(
                    session = %session.id,
                    worktree = %wt.display(),
                    why,
                    "kept a card worktree of a deleted session"
                );
            }
        }
        // Gone only when empty: a worktree kept stays where it is.
        let _ = tokio::fs::remove_dir(&dir).await;
    }
    if let Some(dir) = session_dir {
        let _ = tokio::fs::remove_dir(&dir).await;
    }
}

/// Whether `path` is a symbolic link itself (or cannot be read, so it is treated as one).
pub(super) async fn is_link(path: &Path) -> bool {
    tokio::fs::symlink_metadata(path)
        .await
        .map_or(true, |m| m.file_type().is_symlink())
}

/// Refuses unless `wt` (canonical) is a checkout of `repo`, at its own top level, with
/// `full_ref` open (flow-git-cas's own check).
pub(super) async fn card_checkout(repo: &Path, wt: &Path, full_ref: &str) -> Result<(), String> {
    let branch = full_ref.strip_prefix("refs/heads/").unwrap_or(full_ref);
    (ensure_card_checkout(repo, wt, branch).await).map_err(|e| e.to_string())
}

/// Runs git in `dir` the one way the app's Git work runs it (flow-git-cas's runner: stdin
/// closed, no prompt, no `GIT_*` variable pointing elsewhere, bounded in time) and returns
/// whether it succeeded, its trimmed output and its error text. With `ceiling`, Git never
/// looks above that folder for a repository, so a checkout that lost its `.git` is never taken
/// for the one around it.
pub(super) async fn git_out(
    dir: &Path,
    args: &[&str],
    ceiling: Option<&Path>,
) -> Result<(bool, String, String), String> {
    let out = git_raw_below(dir, args, ceiling.and_then(Path::parent)).await;
    let out = out.map_err(|e| e.to_string())?;
    Ok((out.code == Some(0), out.stdout, out.stderr))
}

/// A cut run picked up again goes on from its branches: a completed node's workspace whose
/// commit the unit's branch base already holds starts at that base, and so does each other
/// folder's head at its own folder's base, so the run never goes back behind what was handed on.
///
/// Every workspace a seeded node hands on follows, on whichever port: an agent's `workspace`
/// and a workspace Input's `out` alike. The session branch is where each run of a unit starts
/// (its tip when the run starts, `UnitBranch::base`); an attempt that asked put its work before
/// asking on that branch, so the attempt after the answers must start from there. A seeded
/// Input still naming the commit the asking attempt started from would start every agent of the
/// step behind the branch, and its work could then not be put on it.
pub(super) async fn follow_branch_bases(
    cp: &mut flow_engine::coordinator::RunCheckpoint,
    main: Option<&UnitBranch>,
    others: &[UnitBranch],
) {
    let workspaces = (cp.completed.values_mut()).flat_map(|snap| snap.outputs.values_mut());
    for value in workspaces {
        let FlowValue::Workspace(ws) = value else {
            continue;
        };
        if let Some(b) = main
            && behind_base(&b.repo, &ws.commit_sha, &b.base).await
        {
            ws.commit_sha.clone_from(&b.base);
        }
        for (folder, head) in ws.folder_heads.iter_mut().flatten() {
            let Some(b) = others.iter().find(|b| &b.folder_id == folder) else {
                continue;
            };
            if behind_base(&b.repo, head, &b.base).await {
                head.clone_from(&b.base);
            }
        }
    }
}

/// `snaps` when one of them changes a file against `base`, else none: snapshots that change no
/// file hold no work to put on a branch. All of them are kept once one has work, so a sibling's
/// unchanged snapshot is on the branch too and later follows it (left out, it would stay behind
/// the tip and its next fold would read the work put on the branch as removed). All of them
/// when `base` cannot be read.
pub(super) async fn with_changes(
    repo: &Path,
    base: &str,
    snaps: Vec<RunResultBranch>,
) -> Vec<RunResultBranch> {
    let tree_of = |commit: &str| format!("{commit}^{{tree}}");
    let Ok(base_tree) = git_text(repo, &["rev-parse", &tree_of(base)]).await else {
        return snaps;
    };
    for snap in &snaps {
        let tree = git_text(repo, &["rev-parse", &tree_of(&snap.commit)]).await;
        if tree.as_deref() != Ok(base_tree.as_str()) {
            return snaps;
        }
    }
    Vec::new()
}

/// Whether `head` is an earlier commit of `base` in `repo`.
pub(super) async fn behind_base(repo: &Path, head: &str, base: &str) -> bool {
    let args = ["merge-base", "--is-ancestor", head, base];
    !head.is_empty() && head != base && git_text(repo, &args).await.is_ok()
}

/// [`git_out`] with no ceiling: its output, or why it failed.
pub(crate) async fn git_text(dir: &Path, args: &[&str]) -> Result<String, String> {
    match git_out(dir, args, None).await? {
        (true, out, _) => Ok(out),
        (false, _, err) => Err(err),
    }
}

#[cfg(test)]
mod run_order_tests {
    use std::collections::{BTreeMap, BTreeSet};

    use flow_contracts::NodeId;

    use super::reach_sets;

    /// Inside a loop LC -> {B, C} (side by side, LoopBack C -> LC), B and C are not related:
    /// only forward edges count, so their conflicting lines fail the card.
    #[test]
    fn members_side_by_side_in_a_loop_are_not_related() {
        let [lc, b, c] = ["lc", "b", "c"].map(NodeId::new);
        let next: BTreeMap<&NodeId, Vec<&NodeId>> = BTreeMap::from([(&lc, vec![&b, &c])]);
        let reaches = reach_sets([&lc, &b, &c].into_iter(), &next);
        let of = |n: &NodeId| reaches.get(n).cloned().unwrap_or_default();
        assert_eq!(of(&lc), BTreeSet::from([b.clone(), c.clone()]));
        assert!(of(&b).is_empty() && of(&c).is_empty(), "{reaches:?}");
    }

    /// What a unit's end merged wins for its folder over what Git is read for when the card
    /// goes Done (a squash whose card head moved since finds no pair there); the other
    /// folders keep what Git gave, and a folder only carried is added.
    #[test]
    fn a_carried_merge_pair_wins_for_its_folder() {
        let pair =
            |f: &str, base: &str, head: &str| (f.to_owned(), base.to_owned(), head.to_owned());
        let found = vec![pair("f1", "b0", "stale"), pair("f2", "b2", "h2")];
        let carried = [pair("f1", "b1", "h1"), pair("f3", "b3", "h3")];
        let mut got = super::carry_pairs(found, &carried);
        got.sort();
        assert_eq!(
            got,
            [
                pair("f1", "b1", "h1"),
                pair("f2", "b2", "h2"),
                pair("f3", "b3", "h3")
            ]
        );
        assert_eq!(
            super::carry_pairs(Vec::new(), &carried[..1]),
            [pair("f1", "b1", "h1")]
        );
        assert_eq!(
            super::carry_pairs(vec![pair("f2", "b2", "h2")], &[]),
            [pair("f2", "b2", "h2")]
        );
    }
}

#[cfg(test)]
mod merge_tests {
    use std::path::Path;

    use flow_contracts::{CommitAuthorMode, FlowGraph, NodeId, RunDetailsResponse};
    use flow_git_cas::{GitDeliveryDriver, SharedRepoLocks};

    use super::{
        CardMerge, Refusal, UnitBranch, follow_branch_bases, merge_all_or_none, move_unit_branch,
        unit_git,
    };

    type Res = Result<(), Box<dyn std::error::Error>>;

    /// Git with no global or system config.
    fn git(dir: &Path, args: &[&str]) -> Result<String, Box<dyn std::error::Error>> {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .stdin(std::process::Stdio::null())
            .output()?;
        let text = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        let err = String::from_utf8_lossy(&out.stderr);
        out.status
            .success()
            .then_some(text)
            .ok_or_else(|| format!("git {args:?}: {err}").into())
    }

    /// Runs the test `name` again in a child process whose Git sees no global or system config
    /// and no identity from the environment (the driver's Git inherits the environment);
    /// `true` inside that child.
    fn isolated(name: &str) -> Result<bool, Box<dyn std::error::Error>> {
        if std::env::var_os("PROMETHEON_TEST_ISOLATED_GIT").is_some() {
            return Ok(true);
        }
        let home = tempfile::TempDir::new()?;
        let mut child = std::process::Command::new(std::env::current_exe()?);
        child.args([name, "--exact", "--test-threads=1"]);
        child.env("PROMETHEON_TEST_ISOLATED_GIT", "1");
        for (key, value) in [
            ("HOME", home.path().as_os_str()),
            ("XDG_CONFIG_HOME", home.path().as_os_str()),
        ] {
            child.env(key, value);
        }
        child
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1");
        for key in [
            "GIT_AUTHOR_NAME",
            "GIT_AUTHOR_EMAIL",
            "GIT_COMMITTER_NAME",
            "GIT_COMMITTER_EMAIL",
            "EMAIL",
        ] {
            child.env_remove(key);
        }
        let out = child.stdin(std::process::Stdio::null()).output()?;
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success() && text.contains("1 passed"), "{text}");
        Ok(false)
    }

    /// A cut run picked up again starts every folder at its branch's base when that base holds
    /// the head the cut run left there, not only the workspace's own; a head the base does not
    /// hold, or a folder with no branch, is left as it was.
    #[tokio::test]
    async fn a_cut_run_picks_every_folder_up_at_its_branch_base() -> Res {
        use std::collections::BTreeMap;

        use flow_contracts::{
            FlowValue, GitSnapshot, NodeExecutionSnapshot, NodeId, NodeRunStatus, PortId, ports,
        };

        let tmp = tempfile::TempDir::new()?;
        let root = std::fs::canonicalize(tmp.path())?;
        let mut commits = Vec::new();
        for name in ["main", "site"] {
            let repo = root.join(name);
            std::fs::create_dir_all(&repo)?;
            for args in [
                &["init", "-q", "-b", "main"][..],
                &["config", "user.name", "T"],
                &["config", "user.email", "t@example.invalid"],
                &["commit", "-q", "--allow-empty", "-m", "one"],
            ] {
                git(&repo, args)?;
            }
            let first = git(&repo, &["rev-parse", "HEAD"])?;
            git(&repo, &["commit", "-q", "--allow-empty", "-m", "two"])?;
            commits.push((repo.clone(), first, git(&repo, &["rev-parse", "HEAD"])?));
        }
        let [
            (main_repo, main_first, main_base),
            (site_repo, site_first, site_base),
        ] = <[_; 2]>::try_from(commits).map_err(|_| "two repositories")?;
        let branch = |repo: &Path, folder: &str, base: &str| UnitBranch {
            repo: repo.to_path_buf(),
            name: "prometheon/session-t".to_owned(),
            base: base.to_owned(),
            worktree: None,
            folder_id: folder.to_owned(),
            extra: folder != "f_main",
            fresh: false,
            first_base: None,
        };
        let main = branch(&main_repo, "f_main", &main_base);
        let others = [branch(&site_repo, "f_site", &site_base)];
        let heads = BTreeMap::from([
            ("f_site".to_owned(), site_first.clone()),
            ("f_gone".to_owned(), site_first.clone()),
        ]);
        let ws_port = PortId::from(ports::HARNESS_OUT_WORKSPACE);
        let workspace = GitSnapshot {
            repo_root: main_repo.clone(),
            commit_sha: main_first,
            hidden_ref: String::new(),
            diff_asset: None,
            folder_heads: Some(heads),
        };
        let done = NodeExecutionSnapshot {
            node_id: NodeId::new("dev"),
            status: NodeRunStatus::Succeeded,
            iteration: 1,
            token_usage: Default::default(),
            quota_status: Default::default(),
            break_reason: None,
            outputs: BTreeMap::from([(ws_port.clone(), FlowValue::Workspace(workspace))]),
            log_asset: None,
            error: None,
            composed_prompt: None,
        };
        // A workspace Input the cut run finished hands on the commit that run started from.
        let input_port = PortId::from(ports::INPUT_OUT);
        let input = NodeExecutionSnapshot {
            node_id: NodeId::new("input-workspace"),
            outputs: BTreeMap::from([(
                input_port.clone(),
                FlowValue::Workspace(GitSnapshot {
                    folder_heads: None,
                    ..match done.outputs.get(&ws_port) {
                        Some(FlowValue::Workspace(ws)) => ws.clone(),
                        _ => return Err("the workspace output".into()),
                    }
                }),
            )]),
            ..done.clone()
        };
        let mut cp = flow_engine::coordinator::RunCheckpoint::default();
        cp.completed.insert(NodeId::new("dev"), done);
        cp.completed.insert(NodeId::new("input-workspace"), input);
        follow_branch_bases(&mut cp, Some(&main), &others).await;
        let handed = cp.completed.remove(&NodeId::new("input-workspace"));
        let handed = handed.and_then(|s| s.outputs.get(&input_port).cloned());
        let Some(FlowValue::Workspace(handed)) = handed else {
            return Err("the input's workspace".into());
        };
        assert_eq!(
            handed.commit_sha, main_base,
            "the Input starts at the branch base too"
        );
        let workspace_of = |s: &NodeExecutionSnapshot| {
            if let Some(FlowValue::Workspace(ws)) = s.outputs.get(&ws_port) {
                Some(ws.clone())
            } else {
                None
            }
        };
        let ws = cp.completed.values().find_map(workspace_of);
        let ws = ws.ok_or("the workspace output")?;
        let heads = ws.folder_heads.unwrap_or_default();
        assert_eq!(
            (
                ws.commit_sha.as_str(),
                heads.get("f_site"),
                heads.get("f_gone")
            ),
            (main_base.as_str(), Some(&site_base), Some(&site_first))
        );
        // A base that does not hold the head (here: the head is newer) leaves it.
        let older = [branch(&site_repo, "f_site", &site_first)];
        let mut again = flow_engine::coordinator::RunCheckpoint::default();
        let mut snap = cp.completed.remove(&NodeId::new("dev")).ok_or("dev")?;
        if let Some(FlowValue::Workspace(ws)) = snap.outputs.get_mut(&ws_port) {
            ws.folder_heads = Some(BTreeMap::from([("f_site".to_owned(), site_base.clone())]));
        }
        again.completed.insert(NodeId::new("dev"), snap);
        follow_branch_bases(&mut again, None, &older).await;
        let kept = again.completed.values().find_map(workspace_of);
        let kept = kept.and_then(|ws| ws.folder_heads);
        assert_eq!(kept.unwrap_or_default().get("f_site"), Some(&site_base));
        Ok(())
    }

    /// Work that started behind the session branch's tip (here: before the work an agent put
    /// there before asking) is merged on top of it, both files kept and the note saying so;
    /// work the branch already holds moves nothing; work that changed the same lines is refused
    /// with the branch, the commits and the file named, and the branch stays where it was.
    #[tokio::test]
    async fn work_behind_the_branch_tip_is_merged_on_top_or_refused_with_why() -> Res {
        let name = "session_driver::git_merge::merge_tests::\
                    work_behind_the_branch_tip_is_merged_on_top_or_refused_with_why";
        if !isolated(name)? {
            return Ok(());
        }
        let tmp = tempfile::TempDir::new()?;
        let repo = std::fs::canonicalize(tmp.path())?.join("repo");
        std::fs::create_dir_all(&repo)?;
        let session = "prometheon/session-t";
        std::fs::write(repo.join("a.txt"), "base\n")?;
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["config", "user.name", "T"],
            &["config", "user.email", "t@example.invalid"],
            &["add", "a.txt"],
            &["commit", "-q", "-m", "base"],
        ] {
            git(&repo, args)?;
        }
        let start = git(&repo, &["rev-parse", "HEAD"])?;
        // A commit made from `start` on a branch of its own, which is then removed.
        let snapshot = |file: &str, text: &str| -> Result<String, Box<dyn std::error::Error>> {
            git(&repo, &["switch", "-q", "-c", "snap", &start])?;
            std::fs::write(repo.join(file), text)?;
            git(&repo, &["add", file])?;
            git(&repo, &["commit", "-q", "-m", "snapshot"])?;
            let made = git(&repo, &["rev-parse", "HEAD"])?;
            git(&repo, &["switch", "-q", "main"])?;
            git(&repo, &["branch", "-D", "snap"])?;
            Ok(made)
        };
        let tip = snapshot("pre-ask.txt", "asked\n")?;
        git(&repo, &["branch", session, &tip])?;
        let work = snapshot("work.txt", "work\n")?;
        let details = |commit: &str| -> Result<RunDetailsResponse, serde_json::Error> {
            serde_json::from_value(serde_json::json!({
                "summary": {"run_id": "r", "flow_id": "f", "status": "Succeeded",
                    "started_at_ms": 0, "finished_at_ms": null,
                    "total_tokens": {"input_tokens": 0, "output_tokens": 0}},
                "nodes": [],
                "result_branches": [{"node_id": "n", "branch": "x", "commit": commit}],
            }))
        };
        let graph: FlowGraph = serde_json::from_value(serde_json::json!({
            "id": "g", "name": "g", "description": "", "nodes": [], "edges": []
        }))?;
        let unit = |base: &str| UnitBranch {
            repo: repo.clone(),
            name: session.to_owned(),
            base: base.to_owned(),
            worktree: None,
            folder_id: "fld".to_owned(),
            extra: false,
            fresh: false,
            first_base: None,
        };
        let driver = GitDeliveryDriver::new(SharedRepoLocks::default());

        let moved = move_unit_branch(&driver, &unit(&tip), &details(&work)?, None, &graph).await?;
        let head = git(&repo, &["rev-parse", session])?;
        assert_eq!(moved.head.as_deref(), Some(head.as_str()));
        let parents = git(
            &repo,
            &["rev-parse", &format!("{head}^1"), &format!("{head}^2")],
        )?;
        assert_eq!(parents, format!("{tip}\n{work}"));
        for (file, text) in [
            ("pre-ask.txt", "asked"),
            ("work.txt", "work"),
            ("a.txt", "base"),
        ] {
            assert_eq!(git(&repo, &["show", &format!("{head}:{file}")])?, text);
        }
        let note = moved.note.unwrap_or_default();
        assert!(
            note.contains(session) && note.contains("merged on top"),
            "{note}"
        );

        let held = move_unit_branch(&driver, &unit(&head), &details(&work)?, None, &graph).await?;
        assert_eq!(
            (held.head, git(&repo, &["rev-parse", session])?),
            (None, head.clone())
        );

        git(&repo, &["switch", "-q", session])?;
        std::fs::write(repo.join("a.txt"), "ours\n")?;
        git(&repo, &["commit", "-q", "-am", "ours"])?;
        git(&repo, &["switch", "-q", "main"])?;
        let ours = git(&repo, &["rev-parse", session])?;
        let theirs = snapshot("a.txt", "theirs\n")?;
        let (unit, details) = (unit(&ours), details(&theirs)?);
        let refused = move_unit_branch(&driver, &unit, &details, None, &graph).await;
        let Err(reason) = refused else {
            return Err("work that changed the same lines must be refused".into());
        };
        for part in [
            session,
            "a.txt",
            &start[..8],
            &ours[..8],
            &theirs[..8],
            "Retry the step",
        ] {
            assert!(reason.contains(part), "{part} in {reason}");
        }
        assert_eq!(git(&repo, &["rev-parse", session])?, ours);
        Ok(())
    }

    /// A repair run starts at the tip of the session branch, the checkpoint of the work its
    /// agent left uncommitted, and the agent amends that checkpoint (#33): its work does not
    /// follow the tip, yet the run started there, so its tree goes on top of the tip as one
    /// commit with the agent's message, the checkpoint kept below it. The same work from a run
    /// that was handed older work is still refused, both having changed the same lines.
    #[tokio::test]
    async fn a_fresh_run_that_amended_the_tip_lands_on_top_of_it() -> Res {
        let name = "session_driver::git_merge::merge_tests::\
                    a_fresh_run_that_amended_the_tip_lands_on_top_of_it";
        if !isolated(name)? {
            return Ok(());
        }
        let tmp = tempfile::TempDir::new()?;
        let repo = std::fs::canonicalize(tmp.path())?.join("repo");
        std::fs::create_dir_all(&repo)?;
        let session = "prometheon/session-t";
        std::fs::write(repo.join("README.md"), "base\n")?;
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["config", "user.name", "T"],
            &["config", "user.email", "t@example.invalid"],
            &["add", "README.md"],
            &["commit", "-q", "-m", "base"],
        ] {
            git(&repo, args)?;
        }
        let start = git(&repo, &["rev-parse", "HEAD"])?;
        // The engine's checkpoint of the first try, on the session branch.
        git(&repo, &["switch", "-q", "-c", session])?;
        std::fs::write(repo.join("page.txt"), "first try\n")?;
        git(&repo, &["add", "page.txt"])?;
        let checkpoint = "Checkpoint: the work coder left uncommitted\n\n\
                          Prometheon-Checkpoint: refs/flows/r1/coder/iter_1";
        git(&repo, &["commit", "-q", "-m", checkpoint])?;
        let tip = git(&repo, &["rev-parse", "HEAD"])?;
        // The repair amends it from a detached checkout of the tip, as an agent does.
        git(&repo, &["switch", "-q", "--detach", &tip])?;
        std::fs::write(repo.join("page.txt"), "repaired\n")?;
        git(&repo, &["add", "page.txt"])?;
        git(&repo, &["commit", "-q", "--amend", "-m", "Add the page"])?;
        let amended = git(&repo, &["rev-parse", "HEAD"])?;
        git(&repo, &["switch", "-q", "main"])?;
        assert_eq!(git(&repo, &["rev-parse", &format!("{amended}^")])?, start);
        let details: RunDetailsResponse = serde_json::from_value(serde_json::json!({
            "summary": {"run_id": "r2", "flow_id": "f", "status": "Succeeded",
                "started_at_ms": 0, "finished_at_ms": null,
                "total_tokens": {"input_tokens": 0, "output_tokens": 0}},
            "nodes": [],
            "result_branches": [{"node_id": "coder", "branch": "x", "commit": amended}],
        }))?;
        let graph: FlowGraph = serde_json::from_value(serde_json::json!({
            "id": "g", "name": "g", "description": "", "nodes": [], "edges": []
        }))?;
        let unit = |fresh: bool| UnitBranch {
            repo: repo.clone(),
            name: session.to_owned(),
            base: tip.clone(),
            worktree: None,
            folder_id: "fld".to_owned(),
            extra: false,
            fresh,
            // The first try started at `start`: the checkpoint it left is the unit's own.
            first_base: Some(start.clone()),
        };
        let driver = GitDeliveryDriver::new(SharedRepoLocks::default());

        let handed_older = move_unit_branch(&driver, &unit(false), &details, None, &graph).await;
        let Err(reason) = handed_older else {
            return Err("work handed older commits that changed the same lines is refused".into());
        };
        assert!(reason.contains("page.txt"), "{reason}");
        assert_eq!(git(&repo, &["rev-parse", session])?, tip);

        let moved = move_unit_branch(&driver, &unit(true), &details, None, &graph).await?;
        let head = git(&repo, &["rev-parse", session])?;
        assert_eq!(moved.head.as_deref(), Some(head.as_str()));
        assert_eq!(
            git(&repo, &["rev-list", "--parents", "-n", "1", &head])?,
            format!("{head} {tip}")
        );
        assert_eq!(
            git(&repo, &["show", &format!("{head}:page.txt")])?,
            "repaired"
        );
        assert_eq!(
            git(&repo, &["log", "-1", "--format=%s", &head])?,
            "Add the page"
        );
        let note = moved.note.unwrap_or_default();
        assert!(note.contains(session) && note.contains("rewrote"), "{note}");
        Ok(())
    }

    /// A fresh run on a session branch that holds three earlier steps, whose agent moved its
    /// checkout back to the first commit (`git reset --hard`) and committed there: its work does
    /// not follow the tip, and the history it kept no longer holds where the unit started, so it
    /// is no amend of the unit's own work and its tree is never put on the tip as it is (which
    /// would delete the earlier steps' files). Work of its own that changed other files is
    /// merged on top, the three files kept; work that changed one of theirs is refused in words.
    #[tokio::test]
    async fn a_fresh_run_that_moved_the_branch_back_keeps_the_earlier_steps_work() -> Res {
        let name = "session_driver::git_merge::merge_tests::\
                    a_fresh_run_that_moved_the_branch_back_keeps_the_earlier_steps_work";
        if !isolated(name)? {
            return Ok(());
        }
        let tmp = tempfile::TempDir::new()?;
        let repo = std::fs::canonicalize(tmp.path())?.join("repo");
        std::fs::create_dir_all(&repo)?;
        let session = "prometheon/session-b";
        std::fs::write(repo.join("README.md"), "base\n")?;
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["config", "user.name", "T"],
            &["config", "user.email", "t@example.invalid"],
            &["add", "README.md"],
            &["commit", "-q", "-m", "base"],
        ] {
            git(&repo, args)?;
        }
        let start = git(&repo, &["rev-parse", "HEAD"])?;
        git(&repo, &["switch", "-q", "-c", session])?;
        for step in ["s1.txt", "s2.txt", "s3.txt"] {
            std::fs::write(repo.join(step), "earlier step\n")?;
            git(&repo, &["add", step])?;
            git(&repo, &["commit", "-q", "-m", step])?;
        }
        let tip = git(&repo, &["rev-parse", "HEAD"])?;
        // The agent's commit on the first commit, as after `git reset --hard <first>`.
        let moved_back = |file: &str| -> Result<String, Box<dyn std::error::Error>> {
            git(&repo, &["switch", "-q", "--detach", &tip])?;
            git(&repo, &["reset", "-q", "--hard", &start])?;
            std::fs::write(repo.join(file), "the run's work\n")?;
            git(&repo, &["add", file])?;
            git(&repo, &["commit", "-q", "-m", "The run's work"])?;
            let made = git(&repo, &["rev-parse", "HEAD"])?;
            git(&repo, &["switch", "-q", "main"])?;
            Ok(made)
        };
        let details = |commit: &str| -> Result<RunDetailsResponse, serde_json::Error> {
            serde_json::from_value(serde_json::json!({
                "summary": {"run_id": "r", "flow_id": "f", "status": "Succeeded",
                    "started_at_ms": 0, "finished_at_ms": null,
                    "total_tokens": {"input_tokens": 0, "output_tokens": 0}},
                "nodes": [],
                "result_branches": [{"node_id": "coder", "branch": "x", "commit": commit}],
            }))
        };
        let graph: FlowGraph = serde_json::from_value(serde_json::json!({
            "id": "g", "name": "g", "description": "", "nodes": [], "edges": []
        }))?;
        let unit = UnitBranch {
            repo: repo.clone(),
            name: session.to_owned(),
            base: tip.clone(),
            worktree: None,
            folder_id: "fld".to_owned(),
            extra: false,
            fresh: true,
            first_base: Some(tip.clone()),
        };
        let driver = GitDeliveryDriver::new(SharedRepoLocks::default());

        let clashing = moved_back("s2.txt")?;
        let refused = move_unit_branch(&driver, &unit, &details(&clashing)?, None, &graph).await;
        let Err(reason) = refused else {
            return Err("work that moved the branch back and changed s2.txt is refused".into());
        };
        assert!(
            reason.contains("moved the branch back") && reason.contains("s2.txt"),
            "{reason}"
        );
        assert_eq!(git(&repo, &["rev-parse", session])?, tip);

        let own = moved_back("new.txt")?;
        let moved = move_unit_branch(&driver, &unit, &details(&own)?, None, &graph).await?;
        let head = git(&repo, &["rev-parse", session])?;
        assert_eq!(moved.head.as_deref(), Some(head.as_str()));
        assert_eq!(
            git(&repo, &["rev-list", "--parents", "-n", "1", &head])?,
            format!("{head} {tip} {own}")
        );
        let files = git(&repo, &["ls-tree", "--name-only", &head])?;
        assert_eq!(files, "README.md\nnew.txt\ns1.txt\ns2.txt\ns3.txt");
        let note = moved.note.unwrap_or_default();
        assert!(note.contains("moved") && note.contains("kept"), "{note}");
        Ok(())
    }

    /// Agents side by side, one of whose snapshots started before the tip (here: a reader's,
    /// made before a writer put its pre-ask file on the branch): the tip's work is never read
    /// as removed. A snapshot the tip already holds adds nothing; one with work of its own goes
    /// on top of the tip first; the writer's work that follows the tip is kept with both.
    #[tokio::test]
    async fn a_sibling_snapshot_behind_the_tip_never_drops_the_tips_work() -> Res {
        let name = "session_driver::git_merge::merge_tests::\
                    a_sibling_snapshot_behind_the_tip_never_drops_the_tips_work";
        if !isolated(name)? {
            return Ok(());
        }
        let tmp = tempfile::TempDir::new()?;
        let repo = std::fs::canonicalize(tmp.path())?.join("repo");
        std::fs::create_dir_all(&repo)?;
        let session = "prometheon/session-s";
        std::fs::write(repo.join("a.txt"), "base\n")?;
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["config", "user.name", "T"],
            &["config", "user.email", "t@example.invalid"],
            &["add", "a.txt"],
            &["commit", "-q", "-m", "base"],
        ] {
            git(&repo, args)?;
        }
        let start = git(&repo, &["rev-parse", "HEAD"])?;
        // A commit made from `from`, writing `file` (none: an empty checkpoint).
        let commit_on = |from: &str,
                         file: Option<(&str, &str)>|
         -> Result<String, Box<dyn std::error::Error>> {
            git(&repo, &["switch", "-q", "-c", "snap", from])?;
            if let Some((file, text)) = file {
                std::fs::write(repo.join(file), text)?;
                git(&repo, &["add", file])?;
            }
            git(
                &repo,
                &["commit", "-q", "--allow-empty", "-m", "checkpoint"],
            )?;
            let made = git(&repo, &["rev-parse", "HEAD"])?;
            git(&repo, &["switch", "-q", "main"])?;
            git(&repo, &["branch", "-D", "snap"])?;
            Ok(made)
        };
        let tip = commit_on(&start, Some(("pre-ask.txt", "asked\n")))?;
        let writer = commit_on(&tip, Some(("spec.md", "spec\n")))?;
        let details = |snaps: &[(&str, &str)]| -> Result<RunDetailsResponse, serde_json::Error> {
            let branches: Vec<serde_json::Value> = (snaps.iter())
                .map(|(node, commit)| serde_json::json!({"node_id": node, "branch": "x", "commit": commit}))
                .collect();
            serde_json::from_value(serde_json::json!({
                "summary": {"run_id": "r", "flow_id": "f", "status": "Succeeded",
                    "started_at_ms": 0, "finished_at_ms": null,
                    "total_tokens": {"input_tokens": 0, "output_tokens": 0}},
                "nodes": [],
                "result_branches": branches,
            }))
        };
        let graph: FlowGraph = serde_json::from_value(serde_json::json!({
            "id": "g", "name": "g", "description": "", "nodes": [], "edges": []
        }))?;
        let unit = UnitBranch {
            repo: repo.clone(),
            name: session.to_owned(),
            base: tip.clone(),
            worktree: None,
            folder_id: "fld".to_owned(),
            extra: false,
            fresh: false,
            first_base: None,
        };
        let driver = GitDeliveryDriver::new(SharedRepoLocks::default());
        let files = |head: &str| git(&repo, &["ls-tree", "--name-only", head]);

        // The reader changed nothing, from the start commit: the writer's work goes on as it is.
        let reader = commit_on(&start, None)?;
        git(&repo, &["branch", "-f", session, &tip])?;
        let snaps = details(&[("writer", &writer), ("reader", &reader)])?;
        let moved = move_unit_branch(&driver, &unit, &snaps, None, &graph).await?;
        assert_eq!(moved.head.as_deref(), Some(writer.as_str()));
        assert_eq!(files(&writer)?, "a.txt\npre-ask.txt\nspec.md");

        // A reader that wrote a file of its own from the start commit: all three files stay.
        let noted = commit_on(&start, Some(("notes.txt", "read\n")))?;
        git(&repo, &["branch", "-f", session, &tip])?;
        let snaps = details(&[("writer", &writer), ("reader", &noted)])?;
        let moved = move_unit_branch(&driver, &unit, &snaps, None, &graph).await?;
        let head = moved.head.ok_or("the branch moves")?;
        assert_eq!(git(&repo, &["rev-parse", session])?, head);
        assert_eq!(files(&head)?, "a.txt\nnotes.txt\npre-ask.txt\nspec.md");
        assert!(moved.note.is_some_and(|n| n.contains("merged on top")));
        Ok(())
    }

    /// ENGINE2 review, major 2 and minor 4 (probes C and D): an upstream node wrote `draft.md`;
    /// the writer after it removed it and wrote `spec.md`; a reader beside the writer started
    /// from the same work. The file the writer removed never comes back on the branch, and a
    /// reader that adds nothing makes no merge commit.
    #[tokio::test]
    async fn a_file_a_later_node_removed_stays_removed() -> Res {
        let name =
            "session_driver::git_merge::merge_tests::a_file_a_later_node_removed_stays_removed";
        if !isolated(name)? {
            return Ok(());
        }
        let tmp = tempfile::TempDir::new()?;
        let repo = std::fs::canonicalize(tmp.path())?.join("repo");
        std::fs::create_dir_all(&repo)?;
        let session = "prometheon/session-s";
        std::fs::write(repo.join("a.txt"), "base\n")?;
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["config", "user.name", "T"],
            &["config", "user.email", "t@example.invalid"],
            &["add", "a.txt"],
            &["commit", "-q", "-m", "base"],
        ] {
            git(&repo, args)?;
        }
        let start = git(&repo, &["rev-parse", "HEAD"])?;
        // A commit made from `from` that writes `add` (path, text) and removes `remove`.
        let commit_on = |from: &str,
                         add: &[(&str, &str)],
                         remove: &[&str]|
         -> Result<String, Box<dyn std::error::Error>> {
            git(&repo, &["switch", "-q", "-c", "snap", from])?;
            for (file, text) in add {
                std::fs::write(repo.join(file), text)?;
                git(&repo, &["add", file])?;
            }
            for file in remove {
                git(&repo, &["rm", "-q", file])?;
            }
            git(&repo, &["commit", "-q", "-m", "work"])?;
            let made = git(&repo, &["rev-parse", "HEAD"])?;
            git(&repo, &["switch", "-q", "main"])?;
            git(&repo, &["branch", "-D", "snap"])?;
            Ok(made)
        };
        let upstream = commit_on(&start, &[("draft.md", "draft\n")], &[])?;
        let writer = commit_on(&upstream, &[("spec.md", "spec\n")], &["draft.md"])?;
        let details = |snaps: &[(&str, &str)]| -> Result<RunDetailsResponse, serde_json::Error> {
            let branches: Vec<serde_json::Value> = (snaps.iter())
                .map(|(node, commit)| serde_json::json!({"node_id": node, "branch": "x", "commit": commit}))
                .collect();
            serde_json::from_value(serde_json::json!({
                "summary": {"run_id": "r", "flow_id": "f", "status": "Succeeded",
                    "started_at_ms": 0, "finished_at_ms": null,
                    "total_tokens": {"input_tokens": 0, "output_tokens": 0}},
                "nodes": [],
                "result_branches": branches,
            }))
        };
        let graph: FlowGraph = serde_json::from_value(serde_json::json!({
            "id": "g", "name": "g", "description": "", "nodes": [], "edges": []
        }))?;
        let unit = UnitBranch {
            repo: repo.clone(),
            name: session.to_owned(),
            base: start.clone(),
            worktree: None,
            folder_id: "fld".to_owned(),
            extra: false,
            fresh: false,
            first_base: None,
        };
        let driver = GitDeliveryDriver::new(SharedRepoLocks::default());
        let files = |head: &str| git(&repo, &["ls-tree", "--name-only", head]);
        let log = || git(&repo, &["log", "--format=%h <- %p | %s", session]);

        // The reader changed nothing: it stands on the upstream node's commit, which the
        // writer's holds, so the branch moves to the writer's commit as it is.
        let snaps = details(&[("writer", &writer), ("reader", &upstream)])?;
        git(&repo, &["branch", "-f", session, &start])?;
        let moved = move_unit_branch(&driver, &unit, &snaps, None, &graph).await?;
        assert_eq!(moved.head.as_deref(), Some(writer.as_str()), "{}", log()?);
        assert_eq!(files(&writer)?, "a.txt\nspec.md");
        let mut nodes = moved.nodes.clone();
        nodes.sort();
        assert_eq!(nodes, [NodeId::new("reader"), NodeId::new("writer")]);

        // A reader at the start commit beside the writer: no merge commit either.
        let snaps = details(&[("writer", &writer), ("reader", &start)])?;
        git(&repo, &["branch", "-f", session, &start])?;
        let moved = move_unit_branch(&driver, &unit, &snaps, None, &graph).await?;
        assert_eq!(moved.head.as_deref(), Some(writer.as_str()), "{}", log()?);

        // A reader that wrote a note of its own from the upstream work: both nodes' work is
        // combined, and the draft the writer removed is still gone.
        let noted = commit_on(&upstream, &[("notes.txt", "read\n")], &[])?;
        let snaps = details(&[("writer", &writer), ("reader", &noted)])?;
        git(&repo, &["branch", "-f", session, &start])?;
        let moved = move_unit_branch(&driver, &unit, &snaps, None, &graph).await?;
        let head = moved.head.ok_or("the branch moves")?;
        assert_eq!(files(&head)?, "a.txt\nnotes.txt\nspec.md", "{}", log()?);
        Ok(())
    }

    /// A repository for fold cases whose commits carry set dates, so that which of two commits
    /// Git's merge base prints never depends on how fast the test runs.
    struct Dated {
        repo: std::path::PathBuf,
        start: String,
        _tmp: tempfile::TempDir,
    }

    impl Dated {
        /// A repository holding `a.txt` at `start`, the branch `main` checked out.
        fn new() -> Result<Self, Box<dyn std::error::Error>> {
            let tmp = tempfile::TempDir::new()?;
            let repo = std::fs::canonicalize(tmp.path())?.join("repo");
            std::fs::create_dir_all(&repo)?;
            std::fs::write(repo.join("a.txt"), "base\n")?;
            let mut dated = Self {
                repo,
                start: String::new(),
                _tmp: tmp,
            };
            for args in [
                &["init", "-q", "-b", "main"][..],
                &["config", "user.name", "T"],
                &["config", "user.email", "t@example.invalid"],
                &["add", "a.txt"],
                &["commit", "-q", "-m", "base"],
            ] {
                dated.at(0, args)?;
            }
            dated.start = dated.at(0, &["rev-parse", "HEAD"])?;
            Ok(dated)
        }

        /// Git at `date` seconds after a fixed past time, with no global or system config.
        fn at(&self, date: u64, args: &[&str]) -> Result<String, Box<dyn std::error::Error>> {
            let stamp = format!("{} +0000", 1_700_000_000 + date);
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(&self.repo)
                .args(args)
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_AUTHOR_DATE", &stamp)
                .env("GIT_COMMITTER_DATE", &stamp)
                .stdin(std::process::Stdio::null())
                .output()?;
            let text = String::from_utf8_lossy(&out.stdout).trim().to_owned();
            let err = String::from_utf8_lossy(&out.stderr);
            out.status
                .success()
                .then_some(text)
                .ok_or_else(|| format!("git {args:?}: {err}").into())
        }

        /// A commit at `date` on `from` (several: merged first, a merge commit when it changes
        /// nothing else) that writes `add` (path, text) and removes `remove`.
        fn commit(
            &self,
            date: u64,
            from: &[&str],
            add: &[(&str, &str)],
            remove: &[&str],
        ) -> Result<String, Box<dyn std::error::Error>> {
            let first = from.first().copied().ok_or("a commit to start from")?;
            self.at(date, &["switch", "-q", "-c", "snap", first])?;
            for other in from.iter().skip(1) {
                self.at(date, &["merge", "-q", "--no-ff", "-m", "Combine", other])?;
            }
            for (file, text) in add {
                std::fs::write(self.repo.join(file), text)?;
                self.at(date, &["add", file])?;
            }
            for file in remove {
                self.at(date, &["rm", "-q", file])?;
            }
            if !(add.is_empty() && remove.is_empty() && from.len() > 1) {
                self.at(date, &["commit", "-q", "--allow-empty", "-m", "work"])?;
            }
            let made = self.at(date, &["rev-parse", "HEAD"])?;
            self.at(date, &["switch", "-q", "main"])?;
            self.at(date, &["branch", "-q", "-D", "snap"])?;
            Ok(made)
        }

        /// The files of `commit`, space separated.
        fn files(&self, commit: &str) -> Result<String, Box<dyn std::error::Error>> {
            let listed = self.at(0, &["ls-tree", "-r", "--name-only", commit])?;
            Ok(listed.replace('\n', " "))
        }

        /// `move_unit_branch` of a run whose snapshots are `snaps` (node, commit), in a graph of
        /// agents `nodes` joined by forward `edges`, with the session branch at `tip`.
        async fn fold(
            &self,
            tip: &str,
            snaps: &[(&str, &str)],
            last: &str,
            (nodes, edges): (&[&str], &[(&str, &str)]),
        ) -> Result<Result<super::Moved, String>, Box<dyn std::error::Error>> {
            let session = "prometheon/session-s";
            self.at(0, &["branch", "-f", session, tip])?;
            let branches: Vec<serde_json::Value> = (snaps.iter())
                .map(|(node, commit)| {
                    serde_json::json!({"node_id": node, "branch": "x", "commit": commit})
                })
                .collect();
            let details: RunDetailsResponse = serde_json::from_value(serde_json::json!({
                "summary": {"run_id": "r", "flow_id": "f", "status": "Succeeded",
                    "started_at_ms": 0, "finished_at_ms": null,
                    "total_tokens": {"input_tokens": 0, "output_tokens": 0}},
                "nodes": [],
                "result_branches": branches,
            }))?;
            let nodes: Vec<serde_json::Value> = (nodes.iter())
                .map(|id| {
                    serde_json::json!({"id": id, "label": id, "position": {"x": 0.0, "y": 0.0},
                        "kind": {"Agent": {"agent_id": "agt_x", "output_globs": []}},
                        "inputs": [], "outputs": []})
                })
                .collect();
            let edges: Vec<serde_json::Value> = (edges.iter().enumerate())
                .map(|(i, (from, to))| {
                    serde_json::json!({"id": format!("e{i}"), "source_node": from,
                        "source_port": "text", "target_node": to, "target_port": "prompt",
                        "kind": "Forward"})
                })
                .collect();
            let graph: FlowGraph = serde_json::from_value(serde_json::json!({
                "id": "g", "name": "g", "description": "", "nodes": nodes, "edges": edges
            }))?;
            let unit = UnitBranch {
                repo: self.repo.clone(),
                name: session.to_owned(),
                base: tip.to_owned(),
                worktree: None,
                folder_id: "fld".to_owned(),
                extra: false,
                fresh: false,
                first_base: None,
            };
            let driver = GitDeliveryDriver::new(SharedRepoLocks::default());
            let last = NodeId::new(last);
            Ok(move_unit_branch(&driver, &unit, &details, Some(&last), &graph).await)
        }
    }

    /// ENGINE2 re-review, new 1 (probe E): a run's snapshots behind the branch's tip, two of
    /// which share work of the run that the tip does not hold. A file a later node removed stays
    /// removed whichever is newer, the tip or the commit they share, or both made in one second
    /// (two merges on top of the tip share both, and Git's merge base picks one by date). An
    /// earlier snapshot of a chain adds no commit: one merge puts the last one on top of the tip.
    #[tokio::test]
    async fn snapshots_behind_the_tip_keep_a_removed_file_removed_whatever_the_dates() -> Res {
        let name = "session_driver::git_merge::merge_tests::\
                    snapshots_behind_the_tip_keep_a_removed_file_removed_whatever_the_dates";
        if !isolated(name)? {
            return Ok(());
        }
        let d = Dated::new()?;
        let start = d.start.as_str();
        let x_w = (&["x", "w", "reader"][..], &[("x", "w")][..]);
        let chain = (&["s1", "s2"][..], &[("s1", "s2")][..]);
        let side = (
            &["u", "reader", "writer"][..],
            &[("u", "reader"), ("u", "writer")][..],
        );
        let dates = ["the shared commit newer", "the tip newer", "one second"];
        let mut wrong: Vec<String> = Vec::new();
        for (label, (d_tip, d_shared)) in dates.into_iter().zip([(10, 20), (30, 20), (20, 20)]) {
            // E1. The tip combines X's work before its question and a reader's note; X went on
            // from its question and added f.txt, and W after X removed it.
            let ask = d.commit(1, &[start], &[("x.txt", "x\n")], &[])?;
            let reader = d.commit(2, &[start], &[("notes.txt", "n\n")], &[])?;
            let tip = d.commit(d_tip, &[&ask, &reader], &[], &[])?;
            let x2 = d.commit(d_shared, &[&ask], &[("f.txt", "f\n")], &[])?;
            let w = d.commit(d_shared + 1, &[&x2], &[("g.txt", "g\n")], &["f.txt"])?;
            let snaps = [
                ("x", x2.as_str()),
                ("w", w.as_str()),
                ("reader", reader.as_str()),
            ];
            let e1 = (
                tip,
                snaps.map(|(n, c)| (n, c.to_owned())).to_vec(),
                "w",
                x_w,
            );
            let e1 = (e1, "a.txt g.txt notes.txt x.txt", Some(w.clone()));
            // E14. The branch moved on (t.txt); S1 added f.txt, S2 after it removed it.
            let tip = d.commit(d_tip, &[start], &[("t.txt", "t\n")], &[])?;
            let s1 = d.commit(d_shared, &[start], &[("f.txt", "f\n")], &[])?;
            let s2 = d.commit(d_shared + 1, &[&s1], &[("g.txt", "g\n")], &["f.txt"])?;
            let snaps = vec![("s1", s1), ("s2", s2.clone())];
            let e14 = ((tip, snaps, "s2", chain), "a.txt g.txt t.txt", Some(s2));
            // E15. The branch moved on (t.txt); upstream U wrote draft.md, and a reader with a
            // note and a writer that removed draft.md went on from U side by side.
            let tip = d.commit(d_tip, &[start], &[("t.txt", "t\n")], &[])?;
            let u = d.commit(d_shared, &[start], &[("draft.md", "draft\n")], &[])?;
            let reader = d.commit(d_shared + 5, &[&u], &[("notes.txt", "n\n")], &[])?;
            let writer = d.commit(d_shared + 6, &[&u], &[("spec.md", "s\n")], &["draft.md"])?;
            let snaps = vec![("reader", reader), ("writer", writer)];
            let e15 = (
                (tip, snaps, "writer", side),
                "a.txt notes.txt spec.md t.txt",
                None,
            );
            for (shape, ((tip, snaps, last, graph), files, after)) in
                [("E1", e1), ("E14", e14), ("E15", e15)]
            {
                let snaps: Vec<(&str, &str)> =
                    (snaps.iter()).map(|(n, c)| (*n, c.as_str())).collect();
                let moved = d.fold(&tip, &snaps, last, graph).await??;
                let head = moved.head.clone().unwrap_or_default();
                let got = d.files(&head).unwrap_or_default();
                let parents = d.at(0, &["rev-parse", &format!("{head}^@")]).ok();
                let one_merge = after.map(|last| format!("{tip}\n{last}"));
                if got != files || one_merge.is_some_and(|want| parents.as_ref() != Some(&want)) {
                    let log = d.at(0, &["log", "--format=%h <- %p | %s", &head])?;
                    wrong.push(format!(
                        "{shape} ({label}): files {got}, wanted {files}\n{log}"
                    ));
                }
                let note = moved.note.unwrap_or_default();
                if !note.contains("merged on top") {
                    wrong.push(format!("{shape} ({label}): the note {note:?}"));
                }
                if shape == "E1" && moved.nodes != [NodeId::new("x"), NodeId::new("w")] {
                    wrong.push(format!("{shape} ({label}): the nodes {:?}", moved.nodes));
                }
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
        Ok(())
    }

    /// ENGINE2 re-review, new 2: `a` and `b` (b after a in the graph) both went on from
    /// upstream's commit and changed one line of p.txt, so b's line wins. A third node `c` with
    /// no path to them never touched p.txt, wherever it started: it is not blamed for a
    /// conflict, from the run's start commit (which lacks p.txt) or from upstream's. When `c`
    /// did change p.txt, the conflict is refused with p.txt named and the branch stays.
    #[tokio::test]
    async fn a_conflict_is_never_blamed_on_a_node_that_did_not_touch_the_file() -> Res {
        let name = "session_driver::git_merge::merge_tests::\
                    a_conflict_is_never_blamed_on_a_node_that_did_not_touch_the_file";
        if !isolated(name)? {
            return Ok(());
        }
        let d = Dated::new()?;
        let start = d.start.as_str();
        let u = d.commit(1, &[start], &[("p.txt", "u\n")], &[])?;
        let a = d.commit(2, &[&u], &[("p.txt", "a\n")], &[])?;
        let b = d.commit(3, &[&u], &[("p.txt", "b\n")], &[])?;
        let graph = (
            &["u", "a", "b", "c"][..],
            &[("u", "a"), ("u", "b"), ("a", "b")][..],
        );
        for (from, c_add) in [
            (start, ("c.txt", "c\n")),
            (u.as_str(), ("c.txt", "c\n")),
            (u.as_str(), ("p.txt", "c\n")),
        ] {
            let c = d.commit(4, &[from], &[c_add], &[])?;
            let snaps = [("a", a.as_str()), ("b", b.as_str()), ("c", c.as_str())];
            let moved = d.fold(start, &snaps, "b", graph).await?;
            let at = d.at(0, &["rev-parse", "prometheon/session-s"])?;
            match (c_add.0, moved) {
                ("c.txt", Ok(moved)) => {
                    let head = moved.head.ok_or("the branch moves")?;
                    let p = d.at(0, &["show", &format!("{head}:p.txt")])?;
                    assert_eq!(p, "b", "c from {from}");
                    assert_eq!(d.files(&head)?, "a.txt c.txt p.txt", "c from {from}");
                }
                ("p.txt", Err(why)) => {
                    assert!(why.contains("conflict in p.txt"), "{why}");
                    assert_eq!(at, start, "a refused fold leaves the branch");
                }
                (_, got) => return Err(format!("c from {from}, {c_add:?}: {:?}", got.err()).into()),
            }
        }
        Ok(())
    }

    /// Two cards finish together and the second is refused (a forbidden file, or a conflict
    /// with the first): neither is merged and the session branch does not move.
    #[tokio::test]
    async fn when_one_card_is_refused_no_card_is_merged() -> Res {
        let name =
            "session_driver::git_merge::merge_tests::when_one_card_is_refused_no_card_is_merged";
        if !isolated(name)? {
            return Ok(());
        }
        // (file card B adds, its contents, the path its refusal names)
        let cases = [
            ("agent-notes.md", "b", "agent-notes.md"),
            ("a.txt", "b", "a.txt"),
        ];
        for (file, body, named) in cases {
            let tmp = tempfile::TempDir::new()?;
            let repo = std::fs::canonicalize(tmp.path())?;
            for args in [
                &["init", "-q", "-b", "main"][..],
                &["config", "user.name", "T"],
                &["config", "user.email", "t@example.invalid"],
                &["commit", "-q", "--allow-empty", "-m", "base"],
                &["branch", "prometheon/session-t"],
            ] {
                git(&repo, args)?;
            }
            let session = git(&repo, &["rev-parse", "prometheon/session-t"])?;
            for (card, file, body) in [("A", "a.txt", "a"), ("B", file, body)] {
                let branch = format!("prometheon/card-t-{card}");
                git(&repo, &["switch", "-q", "-c", &branch, "main"])?;
                std::fs::write(repo.join(file), body)?;
                git(&repo, &["add", "-A"])?;
                git(&repo, &["commit", "-q", "-m", card])?;
            }
            git(&repo, &["switch", "-q", "main"])?;
            let merge = |code: &str| CardMerge {
                folder_id: "f1".to_owned(),
                repo: repo.clone(),
                session_branch: "prometheon/session-t".to_owned(),
                code: code.to_owned(),
                title: code.to_owned(),
                agent: None,
                card_branch: format!("prometheon/card-t-{code}"),
                worktree: repo.join("none"),
                mode: CommitAuthorMode::KeepAgentName,
                asset_paths: Vec::new(),
            };
            let merges = [merge("A"), merge("B")];
            let driver = GitDeliveryDriver::new(SharedRepoLocks::default());
            let patterns = ["*notes*.md".to_owned()];
            let no_retest = &mut super::super::retest::NoRetest;
            let merged = merge_all_or_none(&driver, &merges, &patterns, no_retest).await;
            let (refused, _, _, _) = merged;
            let refused: Vec<_> = (refused.iter())
                .map(|(m, refusal)| {
                    let paths = match refusal {
                        Refusal::Conflict(files) => files.iter().map(String::as_str).collect(),
                        Refusal::Agent(f) => f.iter().filter_map(|f| f.path.as_deref()).collect(),
                        Refusal::User(why) => vec![why.as_str()],
                        Refusal::Retest { brief, .. } => vec![brief.as_str()],
                    };
                    (m.code.as_str(), paths)
                })
                .collect();
            assert_eq!(refused, [("B", vec![named])], "{file}");
            assert_eq!(
                git(&repo, &["rev-parse", "prometheon/session-t"])?,
                session,
                "{file}"
            );
        }
        Ok(())
    }

    /// The run's work moves a card's branch; its worktree then shows it, unless the worktree
    /// had uncommitted changes: those stay as they were, and the note names the folder.
    #[tokio::test]
    async fn a_card_worktree_with_changes_is_never_reset() -> Res {
        let name =
            "session_driver::git_merge::merge_tests::a_card_worktree_with_changes_is_never_reset";
        if !isolated(name)? {
            return Ok(());
        }
        for dirty in [true, false] {
            let tmp = tempfile::TempDir::new()?;
            let repo = std::fs::canonicalize(tmp.path())?.join("repo");
            std::fs::create_dir_all(&repo)?;
            let card = "prometheon/card-t-A";
            std::fs::write(repo.join("a.txt"), "base\n")?;
            for args in [
                &["init", "-q", "-b", "main"][..],
                &["config", "user.name", "T"],
                &["config", "user.email", "t@example.invalid"],
                &["add", "a.txt"],
                &["commit", "-q", "-m", "base"],
                &["branch", card],
                &["switch", "-q", "-c", "snap", card],
            ] {
                git(&repo, args)?;
            }
            std::fs::write(repo.join("new.txt"), "work\n")?;
            git(&repo, &["add", "new.txt"])?;
            git(&repo, &["commit", "-q", "-m", "snapshot"])?;
            let snap = git(&repo, &["rev-parse", "HEAD"])?;
            git(&repo, &["switch", "-q", "main"])?;
            git(&repo, &["branch", "-D", "snap"])?;
            let base = git(&repo, &["rev-parse", card])?;
            let wt = repo.parent().ok_or("no parent")?.join("wt");
            let wt_path = wt.to_str().ok_or("path")?;
            git(&repo, &["worktree", "add", "-q", wt_path, card])?;
            if dirty {
                // An edit of a tracked file, which a reset would throw away.
                std::fs::write(wt.join("a.txt"), "edit\n")?;
            }
            let details: RunDetailsResponse = serde_json::from_value(serde_json::json!({
                "summary": {"run_id": "r", "flow_id": "f", "status": "Succeeded", "started_at_ms": 0,
                    "finished_at_ms": null, "total_tokens": {"input_tokens": 0, "output_tokens": 0}},
                "nodes": [],
                "result_branches": [{"node_id": "n", "branch": "x", "commit": snap}],
            }))?;
            let graph: FlowGraph = serde_json::from_value(serde_json::json!({
                "id": "g", "name": "g", "description": "", "nodes": [], "edges": []
            }))?;
            let unit = UnitBranch {
                repo: repo.clone(),
                name: card.to_owned(),
                base,
                worktree: Some(wt.clone()),
                folder_id: "fld".to_owned(),
                extra: false,
                fresh: false,
                first_base: None,
            };
            let driver = GitDeliveryDriver::new(SharedRepoLocks::default());
            let note = (move_unit_branch(&driver, &unit, &details, None, &graph).await?).note;
            assert_eq!(git(&repo, &["rev-parse", card])?, snap, "{dirty}");
            if dirty {
                let note = note.unwrap_or_default();
                assert!(note.contains("uncommitted changes"), "{note}");
                assert!(note.contains(&wt.display().to_string()), "{note}");
                assert_eq!(std::fs::read_to_string(wt.join("a.txt"))?, "edit\n");
                assert!(!wt.join("new.txt").exists());
            } else {
                assert_eq!(note, None);
                assert_eq!(std::fs::read_to_string(wt.join("new.txt"))?, "work\n");
            }
        }
        Ok(())
    }

    /// A flow step's head (the child's delivered commit, its tree unlike its parent's) is the
    /// step's work, never changes left uncommitted, in the workspace's folder (`commit_sha`) and
    /// in another folder (its `folder_heads`); the same commit as an agent's round checkpoint
    /// (its message names the round's hidden ref) is, for that agent only: another agent that
    /// changed nothing and stands on it (a QA after a maker) left nothing of its own. A program
    /// that writes code (the blender-scene example's Render) commits nothing itself: the
    /// checkpoint of what it wrote is its work too, not leftovers an agent of its step must fix.
    /// One that does not write code never hands on a checkpoint that changed anything (its
    /// writes are thrown away first); were it to, that would still read as leftovers.
    #[tokio::test]
    async fn a_flow_steps_head_is_delivered_work_not_leftovers() -> Res {
        let tmp = tempfile::TempDir::new()?;
        let repo = std::fs::canonicalize(tmp.path())?;
        let card = "prometheon/card-t-G";
        std::fs::write(repo.join("README.md"), "# Hop\n")?;
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["config", "user.name", "T"],
            &["config", "user.email", "t@example.invalid"],
            &["add", "-A"],
            &["commit", "-q", "-m", "base"],
            &["switch", "-q", "-c", card],
        ] {
            git(&repo, args)?;
        }
        let base = git(&repo, &["rev-parse", "HEAD"])?;
        let driver = GitDeliveryDriver::new(SharedRepoLocks::default());
        for extra in [false, true] {
            // The round's checkpoint under the node's own hidden ref (`game@fld` in another
            // folder).
            git(&repo, &["reset", "-q", "--hard", &base])?;
            std::fs::write(repo.join("hop.js"), "// hop\n")?;
            git(&repo, &["add", "-A"])?;
            let node = if extra { "game@fld" } else { "game" };
            let hidden = format!("refs/flows/r/{node}/iter_1");
            let checkpoint = flow_git_cas::checkpoint_message(&hidden);
            git(&repo, &["commit", "-q", "-m", &checkpoint])?;
            let head = git(&repo, &["rev-parse", "HEAD"])?;
            let unit = UnitBranch {
                repo: repo.clone(),
                name: card.to_owned(),
                base: base.clone(),
                worktree: None,
                folder_id: "fld".to_owned(),
                extra,
                fresh: false,
                first_base: None,
            };
            // In another folder the run's head there is in `folder_heads`, not `commit_sha`.
            let ws = if extra {
                serde_json::json!({"Workspace": {"repo_root": repo, "commit_sha": "",
                    "hidden_ref": "", "diff_asset": null, "folder_heads": {"fld": head}}})
            } else {
                serde_json::json!({"Workspace": {"repo_root": repo, "commit_sha": head,
                    "hidden_ref": "", "diff_asset": null}})
            };
            let agent = serde_json::json!({"Agent": {"agent_id": "agt_x", "output_globs": []}});
            let program = |writes_code: bool| {
                serde_json::json!({"Code": {"language": "Python", "script": "",
                    "output_kind": "Data", "writes_code": writes_code}})
            };
            for (id, kind, clean) in [
                (
                    "game",
                    serde_json::json!({"SubFlow": {"flow_id": "flw_game", "output_kind": "Code"}}),
                    true,
                ),
                ("game", agent.clone(), false),
                ("qa", agent.clone(), true),
                ("game", program(true), true),
                ("game", program(false), false),
            ] {
                let graph: FlowGraph = serde_json::from_value(serde_json::json!({
                    "id": "g", "name": "g", "description": "", "edges": [],
                    "nodes": [{"id": id, "label": "Game", "position": {"x": 0.0, "y": 0.0},
                        "kind": kind, "inputs": [], "outputs": []}],
                }))?;
                let details: RunDetailsResponse = serde_json::from_value(serde_json::json!({
                    "summary": {"run_id": "r", "flow_id": "f", "status": "Succeeded",
                        "started_at_ms": 0, "finished_at_ms": null,
                        "total_tokens": {"input_tokens": 0, "output_tokens": 0}},
                    "nodes": [{"node_id": id, "status": "Succeeded", "iteration": 1,
                        "token_usage": {"input_tokens": 0, "output_tokens": 0},
                        "quota_status": "Healthy", "break_reason": null,
                        "outputs": {"workspace": ws}, "log_asset": null, "error": null}],
                }))?;
                let got = unit_git(&driver, &unit, &details, (&graph, |_: &_| true)).await?;
                assert_eq!(
                    (got.commits_after_start, got.tree_clean),
                    (1, clean),
                    "extra {extra}: {graph:?}"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn integration_regression_helpers_scrub_secrets_replay_selection_and_block_unroutable_owners()
    -> Res {
        use std::collections::BTreeSet;
        use std::num::NonZeroU32;

        use flow_contracts::{
            Actor, CardId, CardKind, FlowConfigFile, FlowEngineBackend as _, GateDecision, GateId,
            GateKind, NodeId, Session, SessionEvent, SessionId, SessionLaunchSnapshot, TurnId,
        };
        use flow_engine::{
            TurnRoundFlowEngine, bypass_disabled_nodes,
            session_engine::{
                integration::integration_card,
                state::{PlannedTurn, SessionState},
            },
        };

        use super::super::cards::{
            SECRET_FINDING_REPLACEMENT, regression_cards_to_select, resolve_regression_routing,
            sanitize_integration_finding,
        };

        // 1. Secret scan on integration findings.
        assert_eq!(sanitize_integration_finding(None), None);
        assert_eq!(
            sanitize_integration_finding(Some("Checkout 500.".to_owned())),
            Some("Checkout 500.".to_owned())
        );
        let leaked = format!("Found {}{} in logs", "sk-ant-api03-", "a1".repeat(12));
        assert_eq!(
            sanitize_integration_finding(Some(leaked)),
            Some(SECRET_FINDING_REPLACEMENT.to_owned())
        );

        // 2. Regression selection replay across selection gates.
        let (r1, r2) = (CardId::new("crd_r1"), CardId::new("crd_r2"));
        let g1 = GateId::new("gat_sel_1");
        let log = [
            SessionEvent::GateOpened {
                gate_id: g1.clone(),
                kind: GateKind::SelectItems,
                turn_id: None,
                card_id: None,
                prompt: String::new(),
            },
            SessionEvent::CardBecameRegression {
                card_id: r1,
                round: 1,
                finding: "f1".to_owned(),
            },
            SessionEvent::GateResolved {
                gate_id: g1,
                decision: GateDecision::Select {
                    item_ids: Vec::new(),
                },
                by: Actor::User,
                turn_id: None,
                version: Some(NonZeroU32::MIN),
            },
            SessionEvent::CardBecameRegression {
                card_id: r2.clone(),
                round: 2,
                finding: "f2".to_owned(),
            },
        ];
        assert_eq!(regression_cards_to_select(&log), vec![r2]);

        // 3. Owner routing for Regression cards: active owner, switched-off owner, and no route.
        let raw = include_str!("../../../../definitions/flows/tpl_software_factory.json");
        let mut flow: FlowConfigFile = serde_json::from_str(raw)?;
        let compiled = TurnRoundFlowEngine
            .compile_config_to_graph(&flow)
            .map_err(|e| format!("{e:?}"))?;
        let planned: Vec<PlannedTurn> = flow
            .turns
            .iter()
            .map(|s| PlannedTurn {
                turn_id: TurnId::new(format!("trn_{}", s.id)),
                step: s.clone(),
            })
            .collect();
        let state = SessionState::new(planned, NonZeroU32::MIN);
        let sid = SessionId::new("ses_1");
        let mut work_a = integration_card(sid.clone(), 1, "A".to_owned(), Vec::new(), 3, 0);
        work_a.kind = Some(CardKind::Work);
        work_a.owner_tag = Some("backend".to_owned());
        work_a.folder_id = Some("fld_1".to_owned());
        let int_card = integration_card(sid, 1, "INT-1".to_owned(), vec![work_a.id.clone()], 3, 0);
        let make_session = |f: &FlowConfigFile,
                            off: Option<Vec<NodeId>>|
         -> Result<Session, Box<dyn std::error::Error>> {
            let mut s: Session = serde_json::from_value(serde_json::json!({
                "id": "ses_1", "project_id": null, "project_name": "P", "title": "T", "brief": "",
                "status": "Running", "yolo_enabled": false, "delivered_round": 0,
                "current_round": 1, "delivery_policy": "Manual",
                "commit_author_mode": "KeepAgentName", "active_turn_id": null,
                "linked_run_id": null, "turns": [],
                "cards": [work_a.clone(), int_card.clone()], "assets": [], "timeline": [],
                "created_at_utc_ms": 0, "updated_at_utc_ms": 0
            }))?;
            s.launch_snapshot = Some(serde_json::from_value::<SessionLaunchSnapshot>(
                serde_json::json!({
                    "flow": f,
                    "skipped_step_ids": [],
                    "disabled_node_ids": off,
                    "launched_at_utc_ms": 0,
                }),
            )?);
            Ok(s)
        };

        // Active owner -> Ok((Some("backend"), Some("fld_1"))).
        let ok_sess = make_session(&flow, None)?;
        assert_eq!(
            resolve_regression_routing(&ok_sess, &int_card, &state, &compiled),
            Ok((Some("backend".to_owned()), Some("fld_1".to_owned())))
        );

        // Switched-off owner (Backend Dev disabled, even though bypass connects router -> QA) -> Err.
        let off = BTreeSet::from([NodeId::from("agent-backend-dev")]);
        let bypassed = bypass_disabled_nodes(&compiled, &off);
        let off_sess = make_session(&flow, Some(off.into_iter().collect()))?;
        let err = resolve_regression_routing(&off_sess, &int_card, &state, &bypassed)
            .err()
            .ok_or("expected switched-off owner to block")?;
        assert_eq!(err.0.as_deref(), Some("fld_1"));
        assert!(
            err.1.contains("switched off"),
            "unexpected reason: {}",
            err.1
        );

        // Router with no matching route (`resolve_fix_card_owner` gives None) -> Err.
        if let Some(routers) = flow.routers.as_mut()
            && let Some(r) = routers.first_mut()
        {
            for rule in &mut r.routes {
                rule.is_default = false;
            }
        }
        let strict_graph = TurnRoundFlowEngine
            .compile_config_to_graph(&flow)
            .map_err(|e| format!("{e:?}"))?;
        let mut strict_sess = make_session(&flow, None)?;
        strict_sess.cards[0].owner_tag = Some("docs".to_owned());
        let none_err = resolve_regression_routing(&strict_sess, &int_card, &state, &strict_graph)
            .err()
            .ok_or("expected unroutable tag to block")?;
        assert!(
            none_err.1.contains("No agent in the per-card steps"),
            "unexpected reason: {}",
            none_err.1
        );
        Ok(())
    }
}
