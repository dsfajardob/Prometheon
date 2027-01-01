//! Pause, stop now, resume and cancel of a session: pure transitions over its status, and the
//! guard limits that pause it before it runs away. The driver keeps the clock and the CLI runs
//! and feeds back what happened; this says which status follows.

use flow_contracts::{
    SessionStatus,
    session_runtime::{CutRunReason, LimitKind, PauseReason, SessionGuardLimits},
};

use super::state::SessionState;

/// Where a session stands between running and paused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lifecycle {
    pub status: SessionStatus,
    /// Why the session is `Pausing` or `Paused`.
    pub pause_reason: Option<PauseReason>,
    /// CLI runs still finishing while the session is `Pausing`.
    pub finishing_runs: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LifecycleRequest {
    /// Pause: no new run starts; the `finishing_runs` already started finish first.
    Pause {
        reason: PauseReason,
        finishing_runs: u32,
    },
    /// One of the runs a pause waits for finished (or reached a gate, which counts).
    RunDrained,
    /// Stop now: the running CLI runs are cut and the session is paused at once.
    StopNow {
        reason: PauseReason,
    },
    Resume,
    Cancel,
    /// A `Completed` session goes on again: a card was added to fix a delivery conflict.
    Reopen,
}

/// Why a request does not fit the session's status.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LifecycleError {
    /// The session has ended; nothing moves it again.
    Ended(SessionStatus),
    /// Only a paused session can resume.
    NotPaused(SessionStatus),
}

/// Whether the session has ended for good.
#[must_use]
pub const fn is_ended(status: SessionStatus) -> bool {
    match status {
        SessionStatus::Completed
        | SessionStatus::Failed
        | SessionStatus::Stopped
        | SessionStatus::StoppedAtLimit
        | SessionStatus::Cancelled => true,
        SessionStatus::Running
        | SessionStatus::NeedsYou
        | SessionStatus::BlockedNeedsYou
        | SessionStatus::Pausing
        | SessionStatus::Paused
        | SessionStatus::BetweenRounds => false,
    }
}

/// The lifecycle after `request`. Resume reads `state` only to find gates still open: they
/// stay as they are and the session goes back to `NeedsYou` while one waits.
pub fn transition(
    current: &Lifecycle,
    request: &LifecycleRequest,
    state: &SessionState,
) -> Result<Lifecycle, LifecycleError> {
    let status = current.status;
    if *request == LifecycleRequest::Reopen && status == SessionStatus::Completed {
        return Ok(Lifecycle {
            status: SessionStatus::Running,
            pause_reason: None,
            finishing_runs: 0,
        });
    }
    if is_ended(status) {
        return Err(LifecycleError::Ended(status));
    }
    let paused = |reason: &PauseReason| Lifecycle {
        status: SessionStatus::Paused,
        pause_reason: Some(reason.clone()),
        finishing_runs: 0,
    };
    // A `Paused` with no reason is only a session between turns, not a pause: asking for one
    // records it.
    let held = current.pause_reason.is_some();
    let next = match (request, status) {
        (LifecycleRequest::Pause { .. }, SessionStatus::Pausing | SessionStatus::Paused)
        | (LifecycleRequest::StopNow { .. }, SessionStatus::Paused)
            if held =>
        {
            current.clone()
        }
        (LifecycleRequest::Pause { reason, .. }, _) if pending(request) == 0 => paused(reason),
        (
            LifecycleRequest::Pause {
                reason,
                finishing_runs,
            },
            _,
        ) => Lifecycle {
            status: SessionStatus::Pausing,
            pause_reason: Some(reason.clone()),
            finishing_runs: *finishing_runs,
        },
        (LifecycleRequest::RunDrained, SessionStatus::Pausing) => {
            match current.finishing_runs.saturating_sub(1) {
                0 => Lifecycle {
                    status: SessionStatus::Paused,
                    finishing_runs: 0,
                    ..current.clone()
                },
                left => Lifecycle {
                    finishing_runs: left,
                    ..current.clone()
                },
            }
        }
        (LifecycleRequest::StopNow { reason }, _) => paused(reason),
        (LifecycleRequest::Resume, SessionStatus::Paused) => {
            let waiting = state.gates.iter().any(|g| g.decision.is_none());
            Lifecycle {
                status: if waiting {
                    SessionStatus::NeedsYou
                } else {
                    SessionStatus::Running
                },
                pause_reason: None,
                finishing_runs: 0,
            }
        }
        (LifecycleRequest::Resume, _) => return Err(LifecycleError::NotPaused(status)),
        // Only an ended session reopens; a drain outside Pausing also leaves state untouched.
        (LifecycleRequest::RunDrained | LifecycleRequest::Reopen, _) => current.clone(),
        (LifecycleRequest::Cancel, _) => Lifecycle {
            status: SessionStatus::Cancelled,
            pause_reason: None,
            finishing_runs: 0,
        },
    };
    Ok(next)
}

/// A resumed session whose YOLO block still holds (`blocked`: `Session::blocked_by` names
/// cards) waits for the person as `BlockedNeedsYou`: a resume never drops the block.
#[must_use]
pub fn keep_block(resumed: Lifecycle, blocked: bool) -> Lifecycle {
    match resumed.status {
        SessionStatus::Running | SessionStatus::NeedsYou if blocked => Lifecycle {
            status: SessionStatus::BlockedNeedsYou,
            ..resumed
        },
        SessionStatus::Running
        | SessionStatus::NeedsYou
        | SessionStatus::BlockedNeedsYou
        | SessionStatus::Pausing
        | SessionStatus::Paused
        | SessionStatus::BetweenRounds
        | SessionStatus::Completed
        | SessionStatus::Failed
        | SessionStatus::Stopped
        | SessionStatus::StoppedAtLimit
        | SessionStatus::Cancelled => resumed,
    }
}

/// When a session's work stopped, after it moves from `from` to `to` at `now`: stamped as it
/// becomes `Paused`, kept while it stays `Paused`, cleared otherwise (its work goes on, or it
/// never paused).
#[must_use]
pub fn work_stopped_at(
    from: SessionStatus,
    to: SessionStatus,
    held: Option<i64>,
    now: i64,
) -> Option<i64> {
    match (from, to) {
        (SessionStatus::Paused, SessionStatus::Paused) => held.or(Some(now)),
        (_, SessionStatus::Paused) => Some(now),
        _ => None,
    }
}

const fn pending(request: &LifecycleRequest) -> u32 {
    match request {
        LifecycleRequest::Pause { finishing_runs, .. } => *finishing_runs,
        LifecycleRequest::RunDrained
        | LifecycleRequest::StopNow { .. }
        | LifecycleRequest::Resume
        | LifecycleRequest::Cancel
        | LifecycleRequest::Reopen => 0,
    }
}

/// What a session has used so far, as its guard limits count it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GuardUsage {
    /// The round about to run, from 1; 0 checks no round limit.
    pub round: u32,
    pub tokens: u64,
    pub elapsed_ms: u64,
}

/// The first limit `usage` reaches, if any: rounds past `max_rounds`, or the time or the
/// tokens used up.
#[must_use]
pub fn guard_breach(limits: &SessionGuardLimits, usage: GuardUsage) -> Option<LimitKind> {
    if limits.max_rounds.is_some_and(|max| usage.round > max.get()) {
        Some(LimitKind::Rounds)
    } else if limits
        .max_duration_ms
        .is_some_and(|max| usage.elapsed_ms >= max)
    {
        Some(LimitKind::WallClock)
    } else if limits.max_tokens.is_some_and(|max| usage.tokens >= max) {
        Some(LimitKind::TokenBudget)
    } else {
        None
    }
}

/// How a run meets a limit: `None` lets the runs already started finish (the session pauses
/// before the next round); otherwise they are cut, for this reason.
#[must_use]
pub const fn guard_cut(kind: LimitKind) -> Option<CutRunReason> {
    match kind {
        LimitKind::Rounds | LimitKind::Conversation | LimitKind::BilledCost => None,
        LimitKind::WallClock => Some(CutRunReason::Timeout),
        LimitKind::TokenBudget => Some(CutRunReason::TokenBudget),
        LimitKind::Quota => Some(CutRunReason::Quota),
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use flow_contracts::{
        GateKind, SessionId,
        session_runtime::{GateDecision, GateId, OpenGate},
    };

    use super::super::gates::EngineGate;
    use super::*;

    #[test]
    fn work_stops_when_the_session_becomes_paused_and_is_kept_until_it_resumes() {
        use SessionStatus::{Paused, Pausing, Running};
        assert_eq!(work_stopped_at(Running, Pausing, None, 10), None);
        assert_eq!(work_stopped_at(Pausing, Paused, None, 20), Some(20));
        assert_eq!(work_stopped_at(Running, Paused, None, 30), Some(30));
        // A new reason for a session already paused keeps when its work stopped.
        assert_eq!(work_stopped_at(Paused, Paused, Some(20), 40), Some(20));
        assert_eq!(work_stopped_at(Paused, Running, Some(20), 50), None);
    }

    fn lc(status: SessionStatus, finishing_runs: u32) -> Lifecycle {
        Lifecycle {
            status,
            pause_reason: (status == SessionStatus::Paused || status == SessionStatus::Pausing)
                .then_some(PauseReason::User),
            finishing_runs,
        }
    }

    fn state_with_gate(decision: Option<GateDecision>) -> SessionState {
        let mut state = SessionState::new(Vec::new(), NonZeroU32::MIN);
        state.gates.push(EngineGate {
            gate: OpenGate {
                gate_id: GateId::new("gate_1"),
                session_id: SessionId::new("ses_1"),
                kind: GateKind::NodeHumanReview,
                version: NonZeroU32::MIN,
                prompt: String::new(),
                turn_id: None,
                card_id: None,
                node_id: None,
                opened_at_utc_ms: 1,
                closed_note: None,
                run_id: None,
                sends_back: None,
            },
            round: 1,
            decision,
        });
        state
    }

    #[test]
    fn pause_drains_then_resume_keeps_open_gates_and_refuses_ended_sessions() {
        let user = PauseReason::User;
        let pause = |finishing_runs| LifecycleRequest::Pause {
            reason: user.clone(),
            finishing_runs,
        };
        let stop = LifecycleRequest::StopNow {
            reason: user.clone(),
        };
        let open = state_with_gate(None);
        let decided = state_with_gate(Some(GateDecision::Approve));
        use LifecycleError::{Ended, NotPaused};
        use SessionStatus::{
            BetweenRounds, Cancelled, Completed, Failed, NeedsYou, Paused, Pausing, Running,
            Stopped, StoppedAtLimit,
        };
        // (from, finishing runs, request, gates, expected status or error, runs left)
        let cases = [
            (Running, 0, pause(2), &decided, Ok(Pausing), 2),
            (
                Pausing,
                2,
                LifecycleRequest::RunDrained,
                &decided,
                Ok(Pausing),
                1,
            ),
            (
                Pausing,
                1,
                LifecycleRequest::RunDrained,
                &decided,
                Ok(Paused),
                0,
            ),
            (NeedsYou, 0, pause(0), &decided, Ok(Paused), 0),
            // Between rounds no run is going: a pause holds at once, a cancel ends it.
            (BetweenRounds, 0, pause(0), &decided, Ok(Paused), 0),
            (
                BetweenRounds,
                0,
                LifecycleRequest::Cancel,
                &decided,
                Ok(Cancelled),
                0,
            ),
            (Pausing, 1, pause(3), &decided, Ok(Pausing), 1),
            (Pausing, 2, stop.clone(), &decided, Ok(Paused), 0),
            (Running, 0, stop, &decided, Ok(Paused), 0),
            (
                Paused,
                0,
                LifecycleRequest::Resume,
                &decided,
                Ok(Running),
                0,
            ),
            (Paused, 0, LifecycleRequest::Resume, &open, Ok(NeedsYou), 0),
            (
                Pausing,
                1,
                LifecycleRequest::Resume,
                &open,
                Err(NotPaused(Pausing)),
                0,
            ),
            (
                Running,
                0,
                LifecycleRequest::Resume,
                &open,
                Err(NotPaused(Running)),
                0,
            ),
            (
                Completed,
                0,
                LifecycleRequest::Resume,
                &open,
                Err(Ended(Completed)),
                0,
            ),
            (
                Stopped,
                0,
                LifecycleRequest::Resume,
                &open,
                Err(Ended(Stopped)),
                0,
            ),
            (
                Cancelled,
                0,
                LifecycleRequest::Resume,
                &open,
                Err(Ended(Cancelled)),
                0,
            ),
            (Failed, 0, pause(1), &open, Err(Ended(Failed)), 0),
            (
                StoppedAtLimit,
                0,
                LifecycleRequest::Cancel,
                &open,
                Err(Ended(StoppedAtLimit)),
                0,
            ),
            (Paused, 0, LifecycleRequest::Cancel, &open, Ok(Cancelled), 0),
            (
                Completed,
                0,
                LifecycleRequest::Reopen,
                &open,
                Ok(Running),
                0,
            ),
            (
                Stopped,
                0,
                LifecycleRequest::Reopen,
                &open,
                Err(Ended(Stopped)),
                0,
            ),
        ];
        for (from, runs, request, state, want, left) in cases {
            let got = transition(&lc(from, runs), &request, state);
            let label = format!("{from:?} + {request:?}");
            assert_eq!(
                got.as_ref().map(|l| l.status),
                want.as_ref().copied(),
                "{label}"
            );
            if let Ok(next) = got {
                assert_eq!(next.finishing_runs, left, "{label}");
                assert_eq!(
                    next.pause_reason.is_some(),
                    matches!(next.status, Paused | Pausing)
                );
            }
        }
        // A session paused only between turns (no reason) is really paused when asked.
        let between = Lifecycle {
            pause_reason: None,
            ..lc(Paused, 0)
        };
        for (runs, want) in [(0, Paused), (1, Pausing)] {
            let next = transition(&between, &pause(runs), &decided);
            let want = Lifecycle {
                status: want,
                pause_reason: Some(user.clone()),
                finishing_runs: runs,
            };
            assert_eq!(next, Ok(want));
        }
        let stopped = transition(
            &between,
            &LifecycleRequest::StopNow {
                reason: user.clone(),
            },
            &decided,
        );
        assert_eq!(stopped.map(|l| l.pause_reason), Ok(Some(PauseReason::User)));
        // Resume never decides or closes a gate.
        let resumed = transition(&lc(Paused, 0), &LifecycleRequest::Resume, &open);
        assert_eq!(resumed.map(|l| l.status), Ok(NeedsYou));
        assert!(open.gates.iter().all(|g| g.decision.is_none()));
        // A YOLO block that still holds comes back as it was, gates or not.
        for gates in [&open, &decided] {
            let resumed = transition(&lc(Paused, 0), &LifecycleRequest::Resume, gates);
            let kept = resumed.map(|l| keep_block(l, true).status);
            assert_eq!(kept, Ok(SessionStatus::BlockedNeedsYou));
        }
        let free = transition(&lc(Paused, 0), &LifecycleRequest::Resume, &decided);
        assert_eq!(free.map(|l| keep_block(l, false).status), Ok(Running));
    }

    #[test]
    fn guard_limits_pause_at_the_first_cap_reached() {
        let limits = SessionGuardLimits {
            max_rounds: NonZeroU32::new(2),
            max_duration_ms: Some(1_000),
            max_tokens: Some(500),
            ..SessionGuardLimits::default()
        };
        let usage = |round, tokens, elapsed_ms| GuardUsage {
            round,
            tokens,
            elapsed_ms,
        };
        // (usage, limit reached, how the running CLI runs end)
        let cases = [
            (usage(2, 499, 999), None, None),
            (usage(0, 0, 0), None, None),
            (usage(3, 0, 0), Some(LimitKind::Rounds), None),
            (
                usage(1, 0, 1_000),
                Some(LimitKind::WallClock),
                Some(CutRunReason::Timeout),
            ),
            (
                usage(1, 500, 0),
                Some(LimitKind::TokenBudget),
                Some(CutRunReason::TokenBudget),
            ),
        ];
        for (usage, kind, cut) in cases {
            assert_eq!(guard_breach(&limits, usage), kind, "{usage:?}");
            assert_eq!(kind.and_then(guard_cut), cut, "{usage:?}");
        }
        let none = SessionGuardLimits::default();
        assert_eq!(guard_breach(&none, usage(99, u64::MAX, u64::MAX)), None);
    }
}
