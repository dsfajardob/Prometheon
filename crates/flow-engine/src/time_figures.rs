//! Where the time of some runs went (the usage times): the wall time from the first start to
//! the end, the worked time (the union of the runs, so waiting for the person and idle gaps are
//! left out), every run's time added up, each agent's time and each step's. Pure: the caller
//! reads the runs and steps; a run or step still going is counted up to `at`.

use std::collections::BTreeMap;

use flow_contracts::{AgentId, AgentTime, StepState, StepTime, TimeFigures, TurnStatus};

/// One agent run, from `start` to `end`; `end` is `None` while it works.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunSpan {
    pub agent_id: AgentId,
    pub start: i64,
    pub end: Option<i64>,
    /// A run of a session inside this one: in the totals and the wall time, not in the agents.
    pub inside: bool,
    /// The time a run still going was held on a CLI limit and came back from: no work, so
    /// it counts up to that much before the read.
    pub held_ms: u64,
}

/// One step of a session, from `start` to `end`; `end` is `None` while it goes on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StepSpan {
    pub key: String,
    pub label: String,
    pub start: i64,
    pub end: Option<i64>,
    pub state: StepState,
}

/// Whether a session's time goes on at the read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionClock {
    /// It goes on: its wall time and its going steps count to the read.
    Going,
    /// Paused at `since`: its going steps stand there (a paused session does not count), its
    /// wall time there or at the last end of a run still finishing after it.
    Paused { since: Option<i64> },
    /// Between rounds, or ended at `end`: nothing goes on; the wall time stands at the last end
    /// of a run or step, else at `end`, where a step left going stands too.
    Stopped { end: Option<i64> },
}

/// Whose time is counted: one session (with a wall time) or runs across sessions (no wall
/// time: each session has its own).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimeScope {
    Session(SessionClock),
    AcrossSessions,
}

/// What a step's time is read from: its turn as the session holds it.
#[derive(Clone, Copy, Debug)]
pub struct StepFacts<'a> {
    pub key: &'a str,
    pub label: &'a str,
    pub status: TurnStatus,
    pub started_at: Option<i64>,
    pub ended_at: Option<i64>,
}

/// A step's span, or `None` when it has no time to tell (never started, or waiting to run
/// again with no end kept). Its status wins over an end kept from before: a turn that runs
/// again (a card sent back, a retry) goes on, whatever end its last run left.
#[must_use]
pub fn step_span(step: StepFacts<'_>, clock: SessionClock) -> Option<StepSpan> {
    let start = step.started_at?;
    let kept_end = step.ended_at.filter(|end| *end >= start);
    let going = match step.status {
        TurnStatus::Running => Some(StepState::Running),
        TurnStatus::WaitingForYou => Some(StepState::WaitingForYou),
        TurnStatus::Pending | TurnStatus::Done | TurnStatus::Skipped | TurnStatus::Failed => None,
    };
    let (end, state) = match (going, clock) {
        (None, _) => (Some(kept_end?), StepState::Done),
        (Some(state), SessionClock::Going) => (None, state),
        (Some(_), SessionClock::Paused { since }) => (
            Some(since.map(|s| s.max(start)).or(kept_end)?),
            StepState::Paused,
        ),
        (Some(_), SessionClock::Stopped { end }) => (
            Some(kept_end.or(end.map(|e| e.max(start)))?),
            StepState::Done,
        ),
    };
    Some(StepSpan {
        key: step.key.to_owned(),
        label: step.label.to_owned(),
        start,
        end,
        state,
    })
}

/// A span's milliseconds; one that ends before it starts counts nothing.
fn ms(start: i64, end: i64) -> u64 {
    u64::try_from(end.saturating_sub(start)).unwrap_or(0)
}

/// The time covered by at least one of `spans` (`[start, end)` pairs): overlaps count once,
/// gaps not at all.
#[must_use]
pub fn union_ms(spans: &mut [(i64, i64)]) -> u64 {
    spans.sort_unstable();
    let mut total = 0_u64;
    let mut current: Option<(i64, i64)> = None;
    for &(start, end) in spans.iter() {
        let end = end.max(start);
        current = match current {
            Some((s, e)) if start <= e => Some((s, e.max(end))),
            Some((s, e)) => {
                total = total.saturating_add(ms(s, e));
                Some((start, end))
            }
            None => Some((start, end)),
        };
    }
    if let Some((s, e)) = current {
        total = total.saturating_add(ms(s, e));
    }
    total
}

/// The time figures of `runs` and `steps` at `at`: a run or step still going ends at `at` (one
/// that would start after it counts nothing). In a session the wall time runs from the first
/// start (of a step or a run) to `at` while it goes on, else to where its clock stopped or the
/// last end. Agents (the runs not `inside`) are ranked by their time, the longest first; steps
/// keep their order.
#[must_use]
pub fn time_figures(
    runs: &[RunSpan],
    steps: &[StepSpan],
    scope: TimeScope,
    at: i64,
) -> TimeFigures {
    let end_of = |start: i64, end: Option<i64>| end.unwrap_or(at).max(start);
    let held = |ms: u64| i64::try_from(ms).unwrap_or(i64::MAX);
    let mut spans: Vec<(i64, i64)> = (runs.iter())
        .map(|r| {
            let end = r.end.unwrap_or_else(|| at.saturating_sub(held(r.held_ms)));
            (r.start, end.max(r.start))
        })
        .collect();
    let (mut agent_ms, mut running) = (0_u64, 0_u32);
    let mut by_agent: BTreeMap<&AgentId, AgentTime> = BTreeMap::new();
    for (run, &(start, end)) in runs.iter().zip(spans.iter()) {
        let spent = ms(start, end);
        agent_ms = agent_ms.saturating_add(spent);
        let live = u32::from(run.end.is_none());
        running = running.saturating_add(live);
        if run.inside {
            continue;
        }
        let agent = by_agent.entry(&run.agent_id).or_insert_with(|| AgentTime {
            agent_id: run.agent_id.clone(),
            label: None,
            ms: 0,
            runs: 0,
            running: 0,
        });
        agent.ms = agent.ms.saturating_add(spent);
        agent.runs = agent.runs.saturating_add(1);
        agent.running = agent.running.saturating_add(live);
    }
    let mut agents: Vec<AgentTime> = by_agent.into_values().collect();
    agents.sort_by(|a, b| b.ms.cmp(&a.ms).then_with(|| a.agent_id.cmp(&b.agent_id)));
    let step_times = (steps.iter())
        .map(|s| StepTime {
            key: s.key.clone(),
            label: s.label.clone(),
            ms: ms(s.start, end_of(s.start, s.end)),
            state: s.state,
        })
        .collect();
    let (wall_ms, ticking) = match scope {
        TimeScope::AcrossSessions => (None, false),
        TimeScope::Session(clock) => {
            let starts = (runs.iter().map(|r| r.start)).chain(steps.iter().map(|s| s.start));
            let last_end = (spans.iter().map(|&(_, e)| e))
                .chain(steps.iter().map(|s| end_of(s.start, s.end)))
                .max();
            let stop = match clock {
                SessionClock::Going => Some(at),
                SessionClock::Paused { since } => since.max(last_end),
                SessionClock::Stopped { end } => last_end.or(end),
            };
            let wall = starts
                .min()
                .map(|first| ms(first, stop.unwrap_or(first).max(first)));
            (wall, clock == SessionClock::Going)
        }
    };
    TimeFigures {
        at_utc_ms: at,
        wall_ms,
        ticking,
        worked_ms: union_ms(&mut spans),
        agent_ms,
        runs: u32::try_from(runs.len()).unwrap_or(u32::MAX),
        running,
        agents,
        steps: step_times,
        steps_round: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN: i64 = 60_000;
    const STOPPED: TimeScope = TimeScope::Session(SessionClock::Stopped { end: None });
    const GOING: TimeScope = TimeScope::Session(SessionClock::Going);

    fn run(agent: &str, start: i64, end: Option<i64>) -> RunSpan {
        RunSpan {
            agent_id: AgentId::new(agent),
            start,
            end,
            inside: false,
            held_ms: 0,
        }
    }

    fn step(key: &str, start: i64, end: Option<i64>) -> StepSpan {
        StepSpan {
            key: key.to_owned(),
            label: key.to_uppercase(),
            start,
            end,
            state: if end.is_some() {
                StepState::Done
            } else {
                StepState::Running
            },
        }
    }

    fn facts(
        status: TurnStatus,
        started_at: Option<i64>,
        ended_at: Option<i64>,
    ) -> StepFacts<'static> {
        StepFacts {
            key: "trn",
            label: "Build",
            status,
            started_at,
            ended_at,
        }
    }

    #[test]
    fn the_union_counts_overlaps_once_and_gaps_not_at_all() {
        // [0, 10) and [5, 15) overlap; [20, 30) after a gap; [22, 25) inside it; [40, 40) empty.
        let mut spans = [(20, 30), (0, 10), (5, 15), (22, 25), (40, 40)];
        assert_eq!(union_ms(&mut spans), 25);
        assert_eq!(union_ms(&mut []), 0);
        // A span that ends before it starts counts nothing.
        assert_eq!(union_ms(&mut [(10, 5)]), 0);
    }

    #[test]
    fn three_agents_ten_minutes_each_make_thirty_minutes_of_agent_time() {
        let runs = [
            run("pm", 0, Some(10 * MIN)),
            run("dev", 0, Some(10 * MIN)),
            run("qa", 0, Some(10 * MIN)),
        ];
        let t = time_figures(&runs, &[], STOPPED, 99 * MIN);
        assert_eq!(t.agent_ms, 30 * MIN as u64);
        assert_eq!(t.worked_ms, 10 * MIN as u64);
        assert_eq!(t.wall_ms, Some(10 * MIN as u64));
        assert_eq!((t.runs, t.running, t.ticking), (3, 0, false));
    }

    #[test]
    fn waiting_for_the_person_is_wall_time_not_worked_time() {
        // Spec runs 0-8 min, the person answers at 20, Build runs 20-30.
        let runs = [
            run("pm", 0, Some(8 * MIN)),
            run("dev", 20 * MIN, Some(30 * MIN)),
        ];
        let steps = [
            step("spec", 0, Some(20 * MIN)),
            step("build", 20 * MIN, Some(30 * MIN)),
        ];
        let t = time_figures(&runs, &steps, STOPPED, 50 * MIN);
        assert_eq!(t.wall_ms, Some(30 * MIN as u64));
        assert_eq!(t.worked_ms, 18 * MIN as u64);
        let steps: Vec<_> = (t.steps.iter())
            .map(|s| (s.key.as_str(), s.ms, s.state))
            .collect();
        assert_eq!(
            steps,
            [
                ("spec", 20 * MIN as u64, StepState::Done),
                ("build", 10 * MIN as u64, StepState::Done)
            ]
        );
    }

    #[test]
    fn agents_are_ranked_by_their_time_the_longest_first() {
        let runs = [
            run("qa", 0, Some(5 * MIN)),
            run("dev", 0, Some(20 * MIN)),
            run("qa", 30 * MIN, Some(40 * MIN)),
            run("arch", 0, Some(15 * MIN)),
        ];
        let t = time_figures(&runs, &[], TimeScope::AcrossSessions, 60 * MIN);
        let ranked: Vec<_> = (t.agents.iter())
            .map(|a| (a.agent_id.as_str(), a.ms, a.runs))
            .collect();
        // qa 15 and arch 15 tie: by id.
        assert_eq!(
            ranked,
            [
                ("dev", 20 * MIN as u64, 1),
                ("arch", 15 * MIN as u64, 1),
                ("qa", 15 * MIN as u64, 2)
            ]
        );
        // Across sessions there is no wall time.
        assert_eq!((t.wall_ms, t.ticking), (None, false));
        assert_eq!(t.worked_ms, 30 * MIN as u64);
    }

    #[test]
    fn a_running_session_counts_its_running_runs_and_step_up_to_now() {
        let runs = [
            run("pm", 0, Some(4 * MIN)),
            run("dev", 5 * MIN, None),
            run("qa", 6 * MIN, None),
        ];
        let steps = [step("spec", 0, Some(5 * MIN)), step("build", 5 * MIN, None)];
        let t = time_figures(&runs, &steps, GOING, 10 * MIN);
        assert_eq!(t.wall_ms, Some(10 * MIN as u64));
        assert_eq!(t.worked_ms, 9 * MIN as u64);
        assert_eq!(t.agent_ms, (4 + 5 + 4) * MIN as u64);
        assert_eq!((t.running, t.ticking, t.at_utc_ms), (2, true, 10 * MIN));
        let dev = t.agents.iter().find(|a| a.agent_id.as_str() == "dev");
        assert_eq!(dev.map(|a| (a.ms, a.running)), Some((5 * MIN as u64, 1)));
        assert_eq!(
            t.steps.last().map(|s| (s.ms, s.state)),
            Some((5 * MIN as u64, StepState::Running))
        );
    }

    #[test]
    fn a_run_back_from_a_hold_counts_from_its_start_less_the_hold() {
        let back = RunSpan {
            held_ms: 5 * MIN as u64,
            ..run("dev", 10 * MIN, None)
        };
        let runs = [run("pm", 0, Some(12 * MIN)), back];
        let t = time_figures(&runs, &[], GOING, 30 * MIN);
        // dev: 10-25 (15 min worked of 20), overlapping pm's 10-12.
        assert_eq!(
            (t.agent_ms, t.worked_ms, t.running),
            (27 * MIN as u64, 25 * MIN as u64, 1)
        );
    }

    #[test]
    fn the_runs_of_the_sessions_inside_count_in_the_totals_not_in_the_agents() {
        let inside = RunSpan {
            inside: true,
            ..run("art", 20 * MIN, None)
        };
        let runs = [run("pm", 0, Some(10 * MIN)), inside];
        let t = time_figures(&runs, &[], GOING, 30 * MIN);
        assert_eq!(
            (t.worked_ms, t.agent_ms),
            (20 * MIN as u64, 20 * MIN as u64)
        );
        assert_eq!(
            (t.runs, t.running, t.wall_ms),
            (2, 1, Some(30 * MIN as u64))
        );
        let agents: Vec<_> = t.agents.iter().map(|a| a.agent_id.as_str()).collect();
        assert_eq!(agents, ["pm"]);
    }

    #[test]
    fn a_span_that_ends_before_it_starts_or_a_live_run_after_the_read_counts_nothing() {
        // A record that ends before it starts, and a live run stamped after `at` (clocks apart).
        let runs = [
            run("pm", 10 * MIN, Some(5 * MIN)),
            run("dev", 40 * MIN, None),
        ];
        let t = time_figures(&runs, &[], GOING, 30 * MIN);
        assert_eq!((t.worked_ms, t.agent_ms), (0, 0));
        assert!(t.agents.iter().all(|a| a.ms == 0), "{t:?}");
        // The wall time never goes below nothing either.
        assert_eq!(t.wall_ms, Some(20 * MIN as u64));
    }

    #[test]
    fn overlapping_steps_count_once_in_the_wall_time() {
        // The person's "alfredito" session: Review ran beside Implementation; its steps add up
        // to 127 minutes, but it took 80.
        let t0 = 1_798_762_442_151;
        let steps = [
            step("spec", t0, Some(t0 + 506_082)),
            step("planning", t0 + 506_112, Some(t0 + 678_165)),
            step("implementation", t0 + 678_204, Some(t0 + 3_855_235)),
            step("review", t0 + 1_005_030, Some(t0 + 4_018_645)),
            step("integration", t0 + 4_018_812, Some(t0 + 4_787_809)),
        ];
        let t = time_figures(&[], &steps, STOPPED, t0 + 9_000_000);
        assert_eq!(t.wall_ms, Some(4_787_809));
        let times: Vec<u64> = t.steps.iter().map(|s| s.ms).collect();
        assert_eq!(times, [506_082, 172_053, 3_177_031, 3_013_615, 768_997]);
    }

    #[test]
    fn an_ended_session_stops_at_its_last_end_and_nothing_started_has_no_wall_time() {
        let steps = [step("spec", 2 * MIN, Some(7 * MIN))];
        let runs = [run("pm", 3 * MIN, Some(9 * MIN))];
        let t = time_figures(&runs, &steps, STOPPED, 60 * MIN);
        assert_eq!(t.wall_ms, Some(7 * MIN as u64));
        // Ended at its last save (12): the wall time still stands at the last end of its work.
        let ended = TimeScope::Session(SessionClock::Stopped {
            end: Some(12 * MIN),
        });
        let t = time_figures(&runs, &steps, ended, 60 * MIN);
        assert_eq!(t.wall_ms, Some(7 * MIN as u64));
        // A step left going when it ended stands at its end, and the wall time with it.
        let end = SessionClock::Stopped {
            end: Some(12 * MIN),
        };
        let left: Vec<StepSpan> = step_span(facts(TurnStatus::Running, Some(2 * MIN), None), end)
            .into_iter()
            .collect();
        let t = time_figures(&runs, &left, TimeScope::Session(end), 60 * MIN);
        assert_eq!(t.wall_ms, Some(10 * MIN as u64));
        let none = time_figures(&[], &[], GOING, 60 * MIN);
        assert_eq!((none.wall_ms, none.worked_ms, none.agent_ms), (None, 0, 0));
    }

    #[test]
    fn a_paused_session_stops_its_wall_time_and_its_going_step_at_the_pause() {
        let paused = SessionClock::Paused {
            since: Some(12 * MIN),
        };
        let build = step_span(facts(TurnStatus::Running, Some(5 * MIN), None), paused);
        assert_eq!(
            build.as_ref().map(|s| (s.end, s.state)),
            Some((Some(12 * MIN), StepState::Paused))
        );
        let steps: Vec<StepSpan> = build.into_iter().collect();
        let runs = [run("dev", 5 * MIN, Some(11 * MIN))];
        let t = time_figures(&runs, &steps, TimeScope::Session(paused), 60 * MIN);
        assert_eq!((t.wall_ms, t.ticking), (Some(7 * MIN as u64), false));
        assert_eq!(t.steps.first().map(|s| s.ms), Some(7 * MIN as u64));
        // A run still finishing after the pause keeps the wall time from going back.
        let late = [run("dev", 5 * MIN, Some(14 * MIN))];
        let t = time_figures(&late, &steps, TimeScope::Session(paused), 60 * MIN);
        assert_eq!(t.wall_ms, Some(9 * MIN as u64));
        // Between rounds, nothing goes on: the wall time stands at the last end.
        let between = TimeScope::Session(SessionClock::Stopped { end: None });
        let t = time_figures(&runs, &[], between, 60 * MIN);
        assert_eq!((t.wall_ms, t.ticking), (Some(6 * MIN as u64), false));
    }

    #[test]
    fn a_step_is_told_by_its_status_before_any_end_kept_from_an_earlier_run() {
        // A turn that runs again (a card sent back, a retry) keeps the end of its last run.
        let again = step_span(
            facts(TurnStatus::Running, Some(0), Some(8 * MIN)),
            SessionClock::Going,
        );
        assert_eq!(
            again.map(|s| (s.end, s.state)),
            Some((None, StepState::Running))
        );
        let waiting = step_span(
            facts(TurnStatus::WaitingForYou, Some(0), None),
            SessionClock::Going,
        );
        assert_eq!(waiting.map(|s| s.state), Some(StepState::WaitingForYou));
        let done = step_span(
            facts(TurnStatus::Done, Some(0), Some(8 * MIN)),
            SessionClock::Going,
        );
        assert_eq!(
            done.map(|s| (s.end, s.state)),
            Some((Some(8 * MIN), StepState::Done))
        );
        // Never started, or waiting to run again with no end: no time to tell.
        assert_eq!(
            step_span(facts(TurnStatus::Pending, None, None), SessionClock::Going),
            None
        );
        assert_eq!(
            step_span(
                facts(TurnStatus::Pending, Some(0), None),
                SessionClock::Going
            ),
            None
        );
        // An ended session whose turn still says it runs: it stands at the session's end.
        let ended = SessionClock::Stopped {
            end: Some(20 * MIN),
        };
        let left = step_span(facts(TurnStatus::Running, Some(5 * MIN), None), ended);
        assert_eq!(
            left.map(|s| (s.end, s.state)),
            Some((Some(20 * MIN), StepState::Done))
        );
    }
}
