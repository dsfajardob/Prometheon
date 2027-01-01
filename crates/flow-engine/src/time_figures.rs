//! Where the time of some runs went (the usage times): the wall time from the first start to
//! the end, the worked time (the union of the runs, so waiting for the person and idle gaps are
//! left out), every run's time added up, each agent's time and each step's. Pure: the caller
//! reads the runs and steps; a run or step still going is counted up to `at`.

use std::collections::BTreeMap;

use flow_contracts::{AgentId, AgentTime, StepTime, TimeFigures};

/// One agent run, from `start` to `end`; `end` is `None` while it runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunSpan {
    pub agent_id: AgentId,
    pub start: i64,
    pub end: Option<i64>,
}

/// One step of a session, from `start` to `end`; `end` is `None` while it goes on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StepSpan {
    pub key: String,
    pub label: String,
    pub start: i64,
    pub end: Option<i64>,
}

/// Whose time is counted: one session (with a wall time, growing while it has not ended) or
/// runs across sessions (no wall time: each session has its own).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimeScope {
    Session { open: bool },
    AcrossSessions,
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

/// The time figures of `runs` and `steps` at `at`: a run or step still going ends at `at`.
/// In a session the wall time runs from the first start (of a step or a run) to the last end,
/// or to `at` while the session is open. Agents are ranked by their time, the longest first;
/// steps keep their order.
#[must_use]
pub fn time_figures(
    runs: &[RunSpan],
    steps: &[StepSpan],
    scope: TimeScope,
    at: i64,
) -> TimeFigures {
    let end_of = |start: i64, end: Option<i64>| end.unwrap_or(at).max(start);
    let mut spans: Vec<(i64, i64)> = runs
        .iter()
        .map(|r| (r.start, end_of(r.start, r.end)))
        .collect();
    let mut agent_ms = 0_u64;
    let mut running = 0_u32;
    let mut by_agent: BTreeMap<&AgentId, AgentTime> = BTreeMap::new();
    for (run, &(start, end)) in runs.iter().zip(spans.iter()) {
        let spent = ms(start, end);
        agent_ms = agent_ms.saturating_add(spent);
        let live = u32::from(run.end.is_none());
        running = running.saturating_add(live);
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
            running: s.end.is_none(),
        })
        .collect();
    let (wall_ms, open) = match scope {
        TimeScope::AcrossSessions => (None, false),
        TimeScope::Session { open } => {
            let starts = (runs.iter().map(|r| r.start)).chain(steps.iter().map(|s| s.start));
            let ends =
                (spans.iter().map(|&(_, e)| e)).chain(steps.iter().map(|s| end_of(s.start, s.end)));
            let wall = starts.min().map(|first| {
                let last = if open {
                    at
                } else {
                    ends.max().unwrap_or(first)
                };
                ms(first, last.max(first))
            });
            (wall, open)
        }
    };
    TimeFigures {
        at_utc_ms: at,
        wall_ms,
        open,
        worked_ms: union_ms(&mut spans),
        agent_ms,
        running,
        agents,
        steps: step_times,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN: i64 = 60_000;

    fn run(agent: &str, start: i64, end: Option<i64>) -> RunSpan {
        RunSpan {
            agent_id: AgentId::new(agent),
            start,
            end,
        }
    }

    fn step(key: &str, start: i64, end: Option<i64>) -> StepSpan {
        StepSpan {
            key: key.to_owned(),
            label: key.to_uppercase(),
            start,
            end,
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
        let t = time_figures(&runs, &[], TimeScope::Session { open: false }, 99 * MIN);
        assert_eq!(t.agent_ms, 30 * MIN as u64);
        assert_eq!(t.worked_ms, 10 * MIN as u64);
        assert_eq!(t.wall_ms, Some(10 * MIN as u64));
        assert_eq!((t.running, t.open), (0, false));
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
        let t = time_figures(&runs, &steps, TimeScope::Session { open: false }, 50 * MIN);
        assert_eq!(t.wall_ms, Some(30 * MIN as u64));
        assert_eq!(t.worked_ms, 18 * MIN as u64);
        let steps: Vec<_> = t
            .steps
            .iter()
            .map(|s| (s.key.as_str(), s.ms, s.running))
            .collect();
        assert_eq!(
            steps,
            [
                ("spec", 20 * MIN as u64, false),
                ("build", 10 * MIN as u64, false)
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
        assert_eq!((t.wall_ms, t.open), (None, false));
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
        let t = time_figures(&runs, &steps, TimeScope::Session { open: true }, 10 * MIN);
        assert_eq!(t.wall_ms, Some(10 * MIN as u64));
        assert_eq!(t.worked_ms, 9 * MIN as u64);
        assert_eq!(t.agent_ms, (4 + 5 + 4) * MIN as u64);
        assert_eq!((t.running, t.open, t.at_utc_ms), (2, true, 10 * MIN));
        let dev = t.agents.iter().find(|a| a.agent_id.as_str() == "dev");
        assert_eq!(dev.map(|a| (a.ms, a.running)), Some((5 * MIN as u64, 1)));
        assert_eq!(
            t.steps.last().map(|s| (s.ms, s.running)),
            Some((5 * MIN as u64, true))
        );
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
        let t = time_figures(
            &[],
            &steps,
            TimeScope::Session { open: false },
            t0 + 9_000_000,
        );
        assert_eq!(t.wall_ms, Some(4_787_809));
        let times: Vec<u64> = t.steps.iter().map(|s| s.ms).collect();
        assert_eq!(times, [506_082, 172_053, 3_177_031, 3_013_615, 768_997]);
    }

    #[test]
    fn an_ended_session_stops_at_its_last_end_and_nothing_started_has_no_wall_time() {
        let steps = [step("spec", 2 * MIN, Some(7 * MIN))];
        let runs = [run("pm", 3 * MIN, Some(9 * MIN))];
        let t = time_figures(&runs, &steps, TimeScope::Session { open: false }, 60 * MIN);
        assert_eq!(t.wall_ms, Some(7 * MIN as u64));
        let none = time_figures(&[], &[], TimeScope::Session { open: true }, 60 * MIN);
        assert_eq!((none.wall_ms, none.worked_ms, none.agent_ms), (None, 0, 0));
    }
}
