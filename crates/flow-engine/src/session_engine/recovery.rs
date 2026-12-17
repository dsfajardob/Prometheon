//! Recovery after the app stopped: which runs and sessions it left interrupted, and how each
//! cut node continues its work. Pure rules (HC7): the daemon reads the workspace store, keeps
//! the clock and applies the plan.

use std::num::NonZeroU32;

use flow_contracts::{
    HarnessCapabilities, NodeId, RunId, RunStatus, SessionId, SessionStatus,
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
/// or running are stopped and their running nodes kept as cut runs; sessions that were running
/// or pausing are paused. Runs that ended (a user cancel included) and sessions waiting at a
/// gate, paused or ended are left untouched. Planning again over the result changes nothing.
#[must_use]
pub fn plan_startup_reconciliation(
    sessions: &[(SessionId, Lifecycle)],
    runs: &[StoredRun],
    now_utc_ms: i64,
) -> ReconciliationPlan {
    let mut plan = ReconciliationPlan::default();
    for run in runs {
        match run.status {
            RunStatus::Queued | RunStatus::Running => {}
            RunStatus::Succeeded | RunStatus::Failed | RunStatus::Cancelled => continue,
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
            SessionStatus::Running | SessionStatus::Pausing => {}
            // A blocked session waits for the person like NeedsYou: nothing of it was running.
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

/// How `node_id` continues after its cut runs: the CLI's own conversation when the harness
/// can resume one (descriptor data, never a harness name), otherwise a fresh start from
/// `base_checkpoint_ref` with the patch of the cut work replayed. The latest cut decides, so
/// a node stopped again and again still gets one continuation; `None` reruns it from scratch.
#[must_use]
pub fn plan_cut_run_continuation(
    cuts: &[CutRunRecord],
    node_id: &NodeId,
    capabilities: &HarnessCapabilities,
    base_checkpoint_ref: &str,
) -> Option<NodeContinuationMode> {
    let mut mine: Vec<&CutRunRecord> = cuts.iter().filter(|c| &c.node_id == node_id).collect();
    mine.sort_by_key(|c| (c.attempt, c.cut_at_utc_ms));
    let latest = mine.last()?;
    let cli_session = mine.iter().rev().find_map(|c| c.cli_session_id.clone());
    match (capabilities.resume, cli_session, &latest.patch_asset_hash) {
        (true, Some(cli_session_id), _) => Some(NodeContinuationMode::ResumeCliSession {
            cli_session_id,
            recovery_brief: recovery_brief(latest.cut_reason),
        }),
        (_, _, Some(patch)) => Some(NodeContinuationMode::ReplayFromPatch {
            patch_asset_hash: patch.clone(),
            base_checkpoint_ref: base_checkpoint_ref.to_owned(),
        }),
        (_, _, None) => None,
    }
}

fn recovery_brief(reason: CutRunReason) -> String {
    let why = match reason {
        CutRunReason::UserStop => "the user stopped it",
        CutRunReason::Pause => "the session was paused",
        CutRunReason::Timeout => "it reached its time limit",
        CutRunReason::TokenBudget => "it reached its token budget",
        CutRunReason::Quota => "the subscription quota ran out",
        CutRunReason::Superseded => "its result was no longer wanted",
        CutRunReason::Shutdown => "the app stopped",
    };
    format!(
        "Your previous attempt at this task ended before it finished because {why}. Continue \
         from where you left off; check the working folder first, since changes you had not \
         committed may be missing."
    )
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
        use SessionStatus::{Cancelled, NeedsYou, Paused, Pausing, Running};
        let sessions: Vec<_> = [Running, Pausing, NeedsYou, Paused, Cancelled]
            .into_iter()
            .map(|s| (SessionId::new(format!("{s:?}")), lc(s)))
            .collect();
        let plan = plan_startup_reconciliation(&sessions, &runs, 42);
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
                ("Pausing", Paused, restart)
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
            plan_startup_reconciliation(&again_sessions, &after, 43),
            ReconciliationPlan::default()
        );
    }

    #[test]
    fn continuation_resumes_the_cli_session_or_replays_the_patch() {
        let resumes = HarnessCapabilities {
            resume: true,
            ..HarnessCapabilities::default()
        };
        let fresh = HarnessCapabilities::default();
        let patch = || Blake3Hash("p".repeat(64));
        let replay = Some(NodeContinuationMode::ReplayFromPatch {
            patch_asset_hash: patch(),
            base_checkpoint_ref: "refs/flows/run_1/a/iter_1".to_owned(),
        });
        // (cuts, capabilities, expected mode: Some(cli session) resumes, else as given)
        let cases = [
            (vec![cut("a", 1, Some("s1"), Some("p"))], resumes, Ok("s1")),
            (
                vec![cut("a", 1, Some("s1"), Some("p"))],
                fresh,
                Err(replay.clone()),
            ),
            (
                vec![cut("a", 1, None, Some("p"))],
                resumes,
                Err(replay.clone()),
            ),
            (vec![cut("a", 1, None, None)], fresh, Err(None)),
            (vec![cut("b", 1, Some("s1"), Some("p"))], resumes, Err(None)),
            // Stopped again: the latest cut decides, and the CLI session carries over.
            (
                vec![
                    cut("a", 2, None, Some("p")),
                    cut("a", 1, Some("s1"), Some("q")),
                ],
                resumes,
                Ok("s1"),
            ),
            (
                vec![cut("a", 1, None, Some("q")), cut("a", 2, None, Some("p"))],
                fresh,
                Err(replay),
            ),
        ];
        for (cuts, caps, want) in cases {
            let got = plan_cut_run_continuation(
                &cuts,
                &NodeId::from("a"),
                &caps,
                "refs/flows/run_1/a/iter_1",
            );
            match want {
                Ok(session) => {
                    let Some(NodeContinuationMode::ResumeCliSession {
                        cli_session_id,
                        recovery_brief,
                    }) = &got
                    else {
                        panic!("expected a CLI resume for {cuts:?}, got {got:?}");
                    };
                    assert_eq!(cli_session_id, session);
                    assert!(recovery_brief.contains("the app stopped"));
                }
                Err(mode) => assert_eq!(got, mode, "{cuts:?}"),
            }
            // The same cuts always give the same continuation.
            let again = plan_cut_run_continuation(
                &cuts,
                &NodeId::from("a"),
                &caps,
                "refs/flows/run_1/a/iter_1",
            );
            assert_eq!(got, again);
        }
    }
}
