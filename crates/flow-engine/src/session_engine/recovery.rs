//! Recovery after the app stopped: which runs and sessions it left interrupted, and how each
//! cut node continues its work. Pure rules (HC7): the daemon reads the workspace store, keeps
//! the clock and applies the plan.

use std::{collections::BTreeSet, num::NonZeroU32};

use flow_contracts::{
    NodeId, RunId, RunStatus, SessionId, SessionStatus,
    session_runtime::{CutRunReason, CutRunRecord, NodeContinuationMode, PauseReason},
};

use super::{
    lifecycle::{Lifecycle, LifecycleRequest, transition},
    state::SessionState,
};
use crate::coordinator::CutDetails;

/// The input port a cut node's continuation reaches it on, as JSON of a
/// [`NodeContinuationMode`] (`FlowCoordinator::execute_flow_from_checkpoint`).
pub const CONTINUATION_PORT: &str = "_continuation";

/// A node that was running when the app stopped, with what it left to resume from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunningNode {
    pub node_id: NodeId,
    /// Which attempt of the node was running, from 1.
    pub attempt: NonZeroU32,
    pub details: CutDetails,
}

/// A session's run as the workspace store left it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredRun {
    pub session_id: SessionId,
    pub run_id: RunId,
    pub status: RunStatus,
    pub running_nodes: Vec<RunningNode>,
    /// Cut runs already recorded for this run (a clean shutdown records them first).
    pub cut_runs: Vec<CutRunRecord>,
}

/// What reconciliation changes; anything it does not name stays as it is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReconciliationPlan {
    /// Runs the app stopped: they end `Cancelled`, and their cut nodes wait in `cut_runs`.
    pub stopped_runs: Vec<RunId>,
    /// One server-stopped cut run ([`CutRunReason::Shutdown`]) per node that was running.
    pub cut_runs: Vec<CutRunRecord>,
    /// Sessions that were advancing, now paused with [`PauseReason::Restart`].
    pub paused_sessions: Vec<(SessionId, Lifecycle)>,
}

/// Plans what a restart (or a clean shutdown) does with interrupted work. Runs still queued
/// or running are stopped and their running nodes kept as cut runs; sessions that were running,
/// pausing or between rounds are paused, and so are sessions waiting for the person (`NeedsYou`,
/// `BlockedNeedsYou`) that had work going (`working`: a card or turn still running beside the
/// one that waits). Runs that ended (a user cancel included), sessions waiting with nothing
/// going, paused or ended are left untouched. Planning again over the result changes nothing.
#[must_use]
pub fn plan_startup_reconciliation(
    sessions: &[(SessionId, Lifecycle)],
    working: &BTreeSet<SessionId>,
    runs: &[StoredRun],
    now_utc_ms: i64,
) -> ReconciliationPlan {
    let mut plan = ReconciliationPlan::default();
    for run in runs {
        match run.status {
            RunStatus::Queued | RunStatus::Running => {}
            RunStatus::Succeeded
            | RunStatus::Failed
            | RunStatus::Cancelled
            | RunStatus::Interrupted => continue,
        }
        plan.stopped_runs.push(run.run_id.clone());
        let recorded = |node: &RunningNode| {
            run.cut_runs
                .iter()
                .any(|c| c.node_id == node.node_id && c.attempt == node.attempt)
        };
        plan.cut_runs.extend(
            run.running_nodes
                .iter()
                .filter(|node| !recorded(node))
                .map(|node| CutRunRecord {
                    session_id: run.session_id.clone(),
                    run_id: run.run_id.clone(),
                    node_id: node.node_id.clone(),
                    attempt: node.attempt,
                    cli_session_id: node.details.cli_session_id.clone(),
                    patch_asset_hash: node.details.patch_asset_hash.clone(),
                    cut_reason: CutRunReason::Shutdown,
                    cut_at_utc_ms: now_utc_ms,
                }),
        );
    }
    let stop = LifecycleRequest::StopNow {
        reason: PauseReason::Restart,
    };
    let no_turns = SessionState::new(Vec::new(), NonZeroU32::MIN);
    for (session_id, lifecycle) in sessions {
        match lifecycle.status {
            SessionStatus::Running | SessionStatus::Pausing | SessionStatus::BetweenRounds => {}
            SessionStatus::NeedsYou | SessionStatus::BlockedNeedsYou
                if working.contains(session_id) => {}
            SessionStatus::NeedsYou
            | SessionStatus::BlockedNeedsYou
            | SessionStatus::Paused
            | SessionStatus::Completed
            | SessionStatus::Failed
            | SessionStatus::Stopped
            | SessionStatus::StoppedAtLimit
            | SessionStatus::Cancelled => continue,
        }
        if let Ok(paused) = transition(lifecycle, &stop, &no_turns) {
            plan.paused_sessions.push((session_id.clone(), paused));
        }
    }
    plan
}

/// How `node_id` continues after its cut runs: a fresh start from `base_checkpoint_ref` with
/// the patch of the cut work replayed. The latest cut decides, so a node stopped again and
/// again still gets one continuation; `None` (no patch kept) reruns it from scratch.
#[must_use]
pub fn plan_cut_run_continuation(
    cuts: &[CutRunRecord],
    node_id: &NodeId,
    base_checkpoint_ref: &str,
) -> Option<NodeContinuationMode> {
    // TODO(resume-cli-continuation): plan ResumeCliSession once the node's command line is rebuilt with the CLI's resume flag and each CLI is checked to find its session from another folder.
    let latest = (cuts.iter().filter(|c| &c.node_id == node_id))
        .max_by_key(|c| (c.attempt, c.cut_at_utc_ms))?;
    let patch = latest.patch_asset_hash.clone()?;
    Some(NodeContinuationMode::ReplayFromPatch {
        patch_asset_hash: patch,
        base_checkpoint_ref: base_checkpoint_ref.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use flow_contracts::Blake3Hash;

    use super::*;

    fn lc(status: SessionStatus) -> Lifecycle {
        Lifecycle {
            status,
            pause_reason: (status == SessionStatus::Paused).then_some(PauseReason::User),
            finishing_runs: 0,
        }
    }

    fn cut(node: &str, attempt: u32, cli: Option<&str>, patch: Option<&str>) -> CutRunRecord {
        CutRunRecord {
            session_id: SessionId::new("ses_1"),
            run_id: RunId::from("run_1"),
            node_id: NodeId::from(node),
            attempt: NonZeroU32::new(attempt).unwrap_or(NonZeroU32::MIN),
            cli_session_id: cli.map(str::to_owned),
            patch_asset_hash: patch.map(|p| Blake3Hash(p.repeat(64))),
            cut_reason: CutRunReason::Shutdown,
            cut_at_utc_ms: i64::from(attempt),
        }
    }

    fn running(node: &str, attempt: u32, cli: Option<&str>) -> RunningNode {
        RunningNode {
            node_id: NodeId::from(node),
            attempt: NonZeroU32::new(attempt).unwrap_or(NonZeroU32::MIN),
            details: CutDetails {
                cli_session_id: cli.map(str::to_owned),
                patch_asset_hash: None,
            },
        }
    }

    #[test]
    fn reconciliation_stops_in_flight_work_and_keeps_cancelled_runs_and_gate_waits() {
        let run = |id: &str, status, running_nodes, cut_runs| StoredRun {
            session_id: SessionId::new("ses_1"),
            run_id: RunId::from(id),
            status,
            running_nodes,
            cut_runs,
        };
        let mut recorded = cut("b", 1, None, None);
        recorded.run_id = RunId::from("run_1");
        let runs = [
            run(
                "run_1",
                RunStatus::Running,
                vec![running("a", 2, Some("cli-a")), running("b", 1, None)],
                vec![recorded],
            ),
            run(
                "run_user",
                RunStatus::Cancelled,
                vec![running("x", 1, None)],
                Vec::new(),
            ),
            run("run_done", RunStatus::Succeeded, Vec::new(), Vec::new()),
        ];
        use SessionStatus::{
            BetweenRounds, BlockedNeedsYou, Cancelled, NeedsYou, Paused, Pausing, Running,
        };
        let mut sessions: Vec<_> = [Running, Pausing, BetweenRounds, NeedsYou, Paused, Cancelled]
            .into_iter()
            .map(|s| (SessionId::new(format!("{s:?}")), lc(s)))
            .collect();
        // Waiting for the person with a card or turn still going: paused like a running one.
        let working: BTreeSet<_> = ["NeedsYouWorking", "BlockedWorking", "Paused"]
            .map(SessionId::new)
            .into();
        sessions.push((SessionId::new("NeedsYouWorking"), lc(NeedsYou)));
        sessions.push((SessionId::new("BlockedWorking"), lc(BlockedNeedsYou)));
        let plan = plan_startup_reconciliation(&sessions, &working, &runs, 42);
        assert_eq!(plan.stopped_runs, [RunId::from("run_1")]);
        // Only `a` is new: `b` was already recorded by a clean shutdown.
        let cuts: Vec<_> = plan
            .cut_runs
            .iter()
            .map(|c| {
                (
                    c.node_id.as_str(),
                    c.attempt.get(),
                    c.cli_session_id.as_deref(),
                )
            })
            .collect();
        assert_eq!(cuts, [("a", 2, Some("cli-a"))]);
        assert!(
            plan.cut_runs
                .iter()
                .all(|c| c.cut_reason == CutRunReason::Shutdown && c.cut_at_utc_ms == 42)
        );
        let paused: Vec<_> = plan
            .paused_sessions
            .iter()
            .map(|(id, l)| (id.0.as_str(), l.status, l.pause_reason.clone()))
            .collect();
        let restart = Some(PauseReason::Restart);
        assert_eq!(
            paused,
            [
                ("Running", Paused, restart.clone()),
                ("Pausing", Paused, restart.clone()),
                ("BetweenRounds", Paused, restart.clone()),
                ("NeedsYouWorking", Paused, restart.clone()),
                ("BlockedWorking", Paused, restart)
            ]
        );
        // Planning again over the stored result changes nothing.
        let after: Vec<_> = runs
            .iter()
            .map(|r| StoredRun {
                status: if plan.stopped_runs.contains(&r.run_id) {
                    RunStatus::Cancelled
                } else {
                    r.status
                },
                ..r.clone()
            })
            .collect();
        let again_sessions: Vec<_> = sessions
            .iter()
            .map(|(id, l)| {
                let next = plan.paused_sessions.iter().find(|(p, _)| p == id);
                (
                    id.clone(),
                    next.map_or_else(|| l.clone(), |(_, l)| l.clone()),
                )
            })
            .collect();
        assert_eq!(
            plan_startup_reconciliation(&again_sessions, &working, &after, 43),
            ReconciliationPlan::default()
        );
    }

    #[test]
    fn continuation_replays_the_patch_even_when_a_cli_session_was_kept() {
        let replay = |p: &str| {
            Some(NodeContinuationMode::ReplayFromPatch {
                patch_asset_hash: Blake3Hash(p.repeat(64)),
                base_checkpoint_ref: "refs/flows/run_1/a/iter_1".to_owned(),
            })
        };
        // (cuts, expected): a CLI session id never makes it a CLI resume until that reaches
        // the CLI; with no patch the node reruns from scratch.
        let cases = [
            (vec![cut("a", 1, Some("s1"), Some("p"))], replay("p")),
            (vec![cut("a", 1, None, Some("p"))], replay("p")),
            (vec![cut("a", 1, Some("s1"), None)], None),
            (vec![cut("b", 1, Some("s1"), Some("p"))], None),
            // Stopped again: the latest cut decides.
            (
                vec![
                    cut("a", 2, None, Some("p")),
                    cut("a", 1, Some("s1"), Some("q")),
                ],
                replay("p"),
            ),
        ];
        for (cuts, want) in cases {
            let got =
                plan_cut_run_continuation(&cuts, &NodeId::from("a"), "refs/flows/run_1/a/iter_1");
            assert_eq!(got, want, "{cuts:?}");
        }
    }
}
