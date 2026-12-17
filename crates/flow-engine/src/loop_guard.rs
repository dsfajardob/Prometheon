//! Pure loop and stall guard for one running invocation.
//!
//! The daemon feeds a [`LoopGuardTracker`] what it sees on the agent's stream (tool calls,
//! their results, progress such as a changed file) and asks it, with the current time, whether
//! the agent is fine, counting toward a limit, or stuck. No clock reads, no I/O.

use std::collections::{BTreeMap, hash_map::DefaultHasher};
use std::hash::{Hash, Hasher};
use std::num::NonZeroU32;

use flow_contracts::{
    AgentToolName, AppSettings, HarnessCapabilities,
    projects_agents::LoopGuardConfig,
    session_runtime::{RepeatedToolCall, StuckDetails, StuckReason},
};

/// Times a cycle of two to four calls may repeat before the guard trips.
pub const DEFAULT_CYCLE_REPEAT_THRESHOLD: NonZeroU32 = match NonZeroU32::new(5) {
    Some(n) => n,
    None => NonZeroU32::MIN,
};
/// Shortest and longest cycle the guard looks for.
const CYCLE_LENGTHS: std::ops::RangeInclusive<usize> = 2..=4;
/// A warning shows this many repeats before the limit.
const WARN_BEFORE_LIMIT: u32 = 2;
/// Longest argument summary kept for a repeated call.
const SUMMARY_CHARS: usize = 80;
const MINUTE_MS: i64 = 60_000;

/// Thresholds in force for one invocation, built by the caller from config.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoopGuardSettings {
    /// Off: repeated calls never trip; silence is still watched.
    pub repeat_enabled: bool,
    pub repeat_threshold: NonZeroU32,
    pub cycle_threshold: NonZeroU32,
    pub stall_warn_minutes: NonZeroU32,
    pub stall_stop_minutes: NonZeroU32,
    /// Tool names of intentional polling calls, never counted as repeats. A pattern may start
    /// or end with `*` to match a suffix or a prefix.
    pub polling_tools: Vec<String>,
    /// The program makes no tool calls: watch it for silence only.
    pub silence_only: bool,
    /// Silence past the stop stops the program. Only for a stream that shows a tool call when
    /// it starts: otherwise a long call looks silent, and silence only warns.
    pub silence_stop: bool,
}

impl LoopGuardSettings {
    /// Settings from an agent's loop guard, the app settings, the harness's polling tools and
    /// its capabilities. `polling_tools` extends [`default_polling_tools`].
    #[must_use]
    pub fn new(
        config: &LoopGuardConfig,
        app: &AppSettings,
        polling_tools: Vec<String>,
        caps: &HarnessCapabilities,
    ) -> Self {
        let mut all = default_polling_tools();
        all.extend(polling_tools);
        Self {
            repeat_enabled: config.enabled,
            repeat_threshold: config.repeat_threshold,
            cycle_threshold: DEFAULT_CYCLE_REPEAT_THRESHOLD,
            stall_warn_minutes: app.stall_warn_minutes_or_default(),
            stall_stop_minutes: app.stall_stop_minutes_or_default(),
            polling_tools: all,
            silence_only: !caps.structured_stream,
            silence_stop: caps.live_tool_events,
        }
    }
}

/// The app's own polling tools, bare and as an MCP-prefixed name.
#[must_use]
pub fn default_polling_tools() -> Vec<String> {
    serde_json::to_value(AgentToolName::StateGet)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .map(|name| vec![format!("*__{name}"), name])
        .unwrap_or_default()
}

fn matches_pattern(pattern: &str, name: &str) -> bool {
    match (pattern.strip_prefix('*'), pattern.strip_suffix('*')) {
        (Some(suffix), _) => name.ends_with(suffix),
        (None, Some(prefix)) => name.starts_with(prefix),
        (None, None) => name == pattern,
    }
}

/// What the daemon saw on an invocation's stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GuardSignal<'a> {
    /// Any other output: the program is not silent.
    Output,
    ToolStarted {
        call_id: &'a str,
        name: &'a str,
        args: &'a str,
    },
    ToolFinished {
        call_id: &'a str,
        result: &'a str,
    },
    FileChanged,
    PeerReplied,
    OutputSubmitted,
}

/// The guard's answer at one moment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GuardVerdict {
    Clear,
    /// Counting toward a limit: repeats seen so far, or silent minutes. `tool_name` names the
    /// repeating tool (the tools of a cycle, comma-separated); none for silence.
    Warning {
        reason: StuckReason,
        count: u32,
        limit: NonZeroU32,
        tool_name: Option<String>,
    },
    Stuck(StuckDetails),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct CallKey {
    hash: u64,
    name: String,
    summary: String,
}

/// Repeat and silence state of one invocation.
#[derive(Clone, Debug)]
pub struct LoopGuardTracker {
    settings: LoopGuardSettings,
    /// Counted calls since the last progress, oldest first, capped.
    history: Vec<CallKey>,
    in_flight: BTreeMap<String, Option<CallKey>>,
    last_results: BTreeMap<u64, u64>,
    last_activity_ms: i64,
}

fn hash_of(parts: &[&str]) -> u64 {
    let mut hasher = DefaultHasher::new();
    parts.hash(&mut hasher);
    hasher.finish()
}

fn summarize(args: &str) -> String {
    let mut summary: String = args.chars().take(SUMMARY_CHARS).collect();
    if args.chars().nth(SUMMARY_CHARS).is_some() {
        summary.push('…');
    }
    summary
}

impl LoopGuardTracker {
    /// A tracker for an invocation that started at `started_ms`.
    #[must_use]
    pub fn new(settings: LoopGuardSettings, started_ms: i64) -> Self {
        Self {
            settings,
            history: Vec::new(),
            in_flight: BTreeMap::new(),
            last_results: BTreeMap::new(),
            last_activity_ms: started_ms,
        }
    }

    fn history_cap(&self) -> usize {
        let cycles = self.settings.cycle_threshold.get() as usize * *CYCLE_LENGTHS.end();
        cycles.max(self.settings.repeat_threshold.get() as usize)
    }

    fn is_polling(&self, name: &str) -> bool {
        self.settings
            .polling_tools
            .iter()
            .any(|p| matches_pattern(p, name))
    }

    fn progress(&mut self) {
        self.history.clear();
    }

    /// Record one signal seen at `now_ms`.
    pub fn observe(&mut self, signal: GuardSignal<'_>, now_ms: i64) {
        self.last_activity_ms = self.last_activity_ms.max(now_ms);
        match signal {
            GuardSignal::Output => {}
            GuardSignal::FileChanged | GuardSignal::PeerReplied | GuardSignal::OutputSubmitted => {
                self.progress();
            }
            GuardSignal::ToolStarted {
                call_id,
                name,
                args,
            } => {
                let counted = !self.settings.silence_only && !self.is_polling(name);
                let key = counted.then(|| CallKey {
                    hash: hash_of(&[name, args]),
                    name: name.to_owned(),
                    summary: summarize(args),
                });
                if let Some(key) = &key {
                    self.history.push(key.clone());
                    let excess = self.history.len().saturating_sub(self.history_cap());
                    self.history.drain(..excess);
                }
                self.in_flight.insert(call_id.to_owned(), key);
            }
            GuardSignal::ToolFinished { call_id, result } => {
                // A call reported only when it is done (an edit, for one) is work, not a repeat.
                let Some(started) = self.in_flight.remove(call_id) else {
                    return self.progress();
                };
                let Some(key) = started else { return };
                let result_hash = hash_of(&[result]);
                // The same call answering differently means something moved.
                if let Some(before) = self.last_results.insert(key.hash, result_hash)
                    && before != result_hash
                {
                    self.progress();
                }
            }
        }
    }

    /// Identical calls at the end of the history.
    fn exact_repeat(&self) -> Option<RepeatedToolCall> {
        let last = self.history.last()?;
        let count = self
            .history
            .iter()
            .rev()
            .take_while(|k| k.hash == last.hash)
            .count();
        Some(RepeatedToolCall {
            name: last.name.clone(),
            summary: last.summary.clone(),
            count: NonZeroU32::new(u32::try_from(count).unwrap_or(u32::MAX))?,
        })
    }

    /// The most repeated cycle of two to four different calls at the end of the history.
    fn cycle_repeat(&self) -> Option<(u32, Vec<RepeatedToolCall>)> {
        let h = &self.history;
        let n = h.len();
        CYCLE_LENGTHS
            .filter(|&k| n >= 2 * k)
            .filter(|&k| h[n - k..].iter().any(|c| c.hash != h[n - 1].hash))
            .filter_map(|k| {
                let mut periodic = k;
                while periodic < n && h[n - 1 - periodic].hash == h[n - 1 - periodic + k].hash {
                    periodic += 1;
                }
                let reps = u32::try_from(periodic / k).ok()?;
                let count = NonZeroU32::new(reps)?;
                let calls = h[n - k..]
                    .iter()
                    .map(|c| RepeatedToolCall {
                        name: c.name.clone(),
                        summary: c.summary.clone(),
                        count,
                    })
                    .collect();
                Some((reps, calls))
            })
            .max_by_key(|(reps, _)| *reps)
    }

    fn repeat_verdict(&self) -> GuardVerdict {
        if !self.settings.repeat_enabled {
            return GuardVerdict::Clear;
        }
        let exact = self
            .exact_repeat()
            .map(|c| (c.count.get(), self.settings.repeat_threshold, vec![c]));
        let cycle = self
            .cycle_repeat()
            .map(|(reps, calls)| (reps, self.settings.cycle_threshold, calls));
        let worst = [exact, cycle]
            .into_iter()
            .flatten()
            .max_by_key(|(count, limit, _)| i64::from(*count) - i64::from(limit.get()));
        let Some((count, limit, calls)) = worst else {
            return GuardVerdict::Clear;
        };
        if count >= limit.get() {
            GuardVerdict::Stuck(StuckDetails {
                reason: StuckReason::RepeatedCalls,
                repeated_calls: calls,
                patch_artifact_id: None,
                previous_patch_artifact_ids: Vec::new(),
            })
        } else if count >= 2 && count + WARN_BEFORE_LIMIT >= limit.get() {
            // Sorted: the window of a cycle rotates with each call, its name must not.
            let mut names: Vec<&str> = calls.iter().map(|call| call.name.as_str()).collect();
            names.sort_unstable();
            names.dedup();
            GuardVerdict::Warning {
                reason: StuckReason::RepeatedCalls,
                count,
                limit,
                tool_name: Some(names.join(", ")),
            }
        } else {
            GuardVerdict::Clear
        }
    }

    fn silence_verdict(&self, now_ms: i64) -> GuardVerdict {
        // A tool call still running is work, however long it takes.
        if !self.in_flight.is_empty() {
            return GuardVerdict::Clear;
        }
        let quiet = (now_ms - self.last_activity_ms).max(0) / MINUTE_MS;
        let minutes = u32::try_from(quiet).unwrap_or(u32::MAX);
        let limit = self.settings.stall_stop_minutes;
        if minutes >= limit.get() && self.settings.silence_stop {
            GuardVerdict::Stuck(StuckDetails {
                reason: StuckReason::Silence,
                repeated_calls: Vec::new(),
                patch_artifact_id: None,
                previous_patch_artifact_ids: Vec::new(),
            })
        } else if minutes >= self.settings.stall_warn_minutes.get() {
            GuardVerdict::Warning {
                reason: StuckReason::Silence,
                count: minutes,
                limit,
                tool_name: None,
            }
        } else {
            GuardVerdict::Clear
        }
    }

    /// Whether the invocation is fine, counting toward a limit, or stuck at `now_ms`.
    /// Stuck wins over a warning, and repeated calls over silence.
    #[must_use]
    pub fn check(&self, now_ms: i64) -> GuardVerdict {
        let verdicts = [self.repeat_verdict(), self.silence_verdict(now_ms)];
        let rank = |v: &GuardVerdict| match v {
            GuardVerdict::Stuck(_) => 2,
            GuardVerdict::Warning { .. } => 1,
            GuardVerdict::Clear => 0,
        };
        let top = verdicts.iter().map(rank).max().unwrap_or(0);
        verdicts
            .into_iter()
            .find(|v| rank(v) == top)
            .unwrap_or(GuardVerdict::Clear)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN: i64 = MINUTE_MS;
    type Call = (&'static str, &'static str, &'static str);

    fn settings(polling: &[&str], silence_only: bool) -> LoopGuardSettings {
        let caps = HarnessCapabilities {
            structured_stream: !silence_only,
            live_tool_events: true,
            ..HarnessCapabilities::default()
        };
        LoopGuardSettings::new(
            &LoopGuardConfig::default(),
            &AppSettings::default(),
            polling.iter().map(|p| (*p).to_owned()).collect(),
            &caps,
        )
    }

    /// Runs `calls` (name, args, result) one after another, each answered at once.
    fn run(tracker: &mut LoopGuardTracker, calls: &[(&str, &str, &str)]) -> GuardVerdict {
        for (i, (name, args, result)) in calls.iter().enumerate() {
            let id = format!("c{i}");
            tracker.observe(
                GuardSignal::ToolStarted {
                    call_id: &id,
                    name,
                    args,
                },
                0,
            );
            tracker.observe(
                GuardSignal::ToolFinished {
                    call_id: &id,
                    result,
                },
                0,
            );
        }
        tracker.check(0)
    }

    fn cycle(k: usize, reps: usize) -> Vec<Call> {
        let block = [
            ("read", "a.rs", "x"),
            ("grep", "foo", "y"),
            ("ls", ".", "z"),
            ("read", "b.rs", "w"),
        ];
        block[..k].iter().copied().cycle().take(k * reps).collect()
    }

    fn reason(v: &GuardVerdict) -> Option<(StuckReason, bool)> {
        match v {
            GuardVerdict::Stuck(d) => Some((d.reason, true)),
            GuardVerdict::Warning { reason, .. } => Some((*reason, false)),
            GuardVerdict::Clear => None,
        }
    }

    #[test]
    fn a_cycle_keeps_one_tool_name_as_its_window_rotates() {
        let name = |calls: &[Call]| match run(
            &mut LoopGuardTracker::new(settings(&[], false), 0),
            calls,
        ) {
            GuardVerdict::Warning { tool_name, .. } => tool_name,
            GuardVerdict::Clear | GuardVerdict::Stuck(_) => None,
        };
        let mut calls = cycle(2, 4);
        let even = name(&calls);
        calls.push(("read", "a.rs", "x"));
        assert_eq!(
            (even, name(&calls)),
            (Some("grep, read".to_owned()), Some("grep, read".to_owned()))
        );
    }

    #[test]
    fn repeats_and_cycles_trip_with_early_warnings() {
        let same = |n| vec![("read", "a.rs", "x"); n];
        let cases: Vec<(Vec<Call>, GuardVerdict)> = vec![
            (same(3), GuardVerdict::Clear),
            (
                same(4),
                GuardVerdict::Warning {
                    reason: StuckReason::RepeatedCalls,
                    count: 4,
                    limit: flow_contracts::projects_agents::DEFAULT_LOOP_GUARD_REPEAT_THRESHOLD,
                    tool_name: Some("read".to_owned()),
                },
            ),
            (
                cycle(2, 4),
                GuardVerdict::Warning {
                    reason: StuckReason::RepeatedCalls,
                    count: 4,
                    limit: DEFAULT_CYCLE_REPEAT_THRESHOLD,
                    tool_name: Some("grep, read".to_owned()),
                },
            ),
        ];
        for (calls, want) in cases {
            assert_eq!(
                run(&mut LoopGuardTracker::new(settings(&[], false), 0), &calls),
                want
            );
        }
        let GuardVerdict::Stuck(d) = run(
            &mut LoopGuardTracker::new(settings(&[], false), 0),
            &same(6),
        ) else {
            panic!("6 repeats must trip");
        };
        assert_eq!(
            (d.repeated_calls.len(), d.repeated_calls[0].count.get()),
            (1, 6)
        );
        for k in 2..=4 {
            let mut t = LoopGuardTracker::new(settings(&[], false), 0);
            let calls = cycle(k, 5);
            assert_eq!(run(&mut t, &calls[..calls.len() - 1]), t.check(0));
            assert!(
                !matches!(t.check(0), GuardVerdict::Stuck(_)),
                "cycle {k} trips early"
            );
            let GuardVerdict::Stuck(d) = run(&mut t, &calls[calls.len() - 1..]) else {
                panic!("cycle of {k} x5 must trip");
            };
            assert_eq!(
                (d.reason, d.repeated_calls.len()),
                (StuckReason::RepeatedCalls, k)
            );
        }
    }

    #[test]
    fn progress_resets_the_count() {
        let signals = [
            GuardSignal::FileChanged,
            GuardSignal::PeerReplied,
            GuardSignal::OutputSubmitted,
        ];
        for signal in signals {
            let mut t = LoopGuardTracker::new(settings(&[], false), 0);
            run(&mut t, &[("read", "a.rs", "x"); 5]);
            t.observe(signal, 0);
            assert_eq!(
                run(&mut t, &[("read", "a.rs", "x"); 3]),
                GuardVerdict::Clear
            );
        }
        // The same call answering differently is progress too.
        let mut t = LoopGuardTracker::new(settings(&[], false), 0);
        run(&mut t, &[("test", "", "1 failed"); 5]);
        assert_eq!(
            run(&mut t, &[("test", "", "0 failed")]),
            GuardVerdict::Clear
        );
    }

    #[test]
    fn polling_and_silence_only_programs_never_trip_on_repeats() {
        for (name, polling, silence_only) in [
            ("state_get", &[][..], false),
            ("mcp__app__state_get", &[], false),
            ("process_wait", &["process_wait*"], false),
            ("read", &[], true),
        ] {
            let mut t = LoopGuardTracker::new(settings(polling, silence_only), 0);
            assert_eq!(
                run(&mut t, &vec![(name, "{}", "same"); 12]),
                GuardVerdict::Clear,
                "{name}"
            );
        }
    }

    #[test]
    fn silence_warns_then_trips_unless_a_tool_is_running() {
        let mut t = LoopGuardTracker::new(settings(&[], true), 0);
        let silence = |count| GuardVerdict::Warning {
            reason: StuckReason::Silence,
            count,
            limit: AppSettings::default().stall_stop_minutes_or_default(),
            tool_name: None,
        };
        assert_eq!(t.check(4 * MIN), GuardVerdict::Clear);
        assert_eq!(t.check(5 * MIN), silence(5));
        assert_eq!(
            reason(&t.check(15 * MIN)),
            Some((StuckReason::Silence, true))
        );
        t.observe(GuardSignal::Output, 10 * MIN);
        assert_eq!(t.check(15 * MIN), silence(5));
        t.observe(
            GuardSignal::ToolStarted {
                call_id: "w",
                name: "build",
                args: "",
            },
            11 * MIN,
        );
        assert_eq!(t.check(60 * MIN), GuardVerdict::Clear);
        t.observe(
            GuardSignal::ToolFinished {
                call_id: "w",
                result: "ok",
            },
            60 * MIN,
        );
        assert_eq!(t.check(74 * MIN), silence(14));
        assert_eq!(
            reason(&t.check(75 * MIN)),
            Some((StuckReason::Silence, true))
        );
        // Without live tool starts, a long call looks silent: it only warns.
        let quiet = LoopGuardSettings {
            silence_stop: false,
            ..settings(&[], false)
        };
        let t = LoopGuardTracker::new(quiet, 0);
        assert_eq!(
            reason(&t.check(90 * MIN)),
            Some((StuckReason::Silence, false))
        );
    }

    #[test]
    fn calls_reported_only_when_done_are_progress() {
        let test = ("test", "cargo test", "1 failed");
        let mut t = LoopGuardTracker::new(settings(&[], false), 0);
        for round in 0..8 {
            assert_eq!(run(&mut t, &[test]), GuardVerdict::Clear, "round {round}");
            let id = format!("edit{round}");
            let edit = GuardSignal::ToolFinished {
                call_id: &id,
                result: "",
            };
            t.observe(edit, 0);
        }
        // Without the edits, the same run with the same output trips.
        let mut t = LoopGuardTracker::new(settings(&[], false), 0);
        assert!(matches!(run(&mut t, &[test; 6]), GuardVerdict::Stuck(_)));
    }
}
