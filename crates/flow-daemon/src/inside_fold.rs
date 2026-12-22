#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! The live inside of one running invocation (FTR-INSIDE): folds [`SubAgentStreamEvent`]s per
//! attempt through [`SubRunFold`], throttles `inside.changed` ephemeral frames to at most once
//! every [`INVOCATION_PROGRESS_MIN_INTERVAL_MS`] when the live picture differs, feeds sub-agent
//! activity to the stall/repeat guard without counting parent turns, persists changed `sub_runs`
//! rows before emitting session sub-agent events, and reconciles sub-agent tokens once per
//! attempt so no token is counted twice.

use std::{collections::BTreeMap, path::Path};

use flow_contracts::{
    CardId, EventStore, HarnessInsideNote, HarnessStreamEvent, INVOCATION_PROGRESS_MIN_INTERVAL_MS,
    InsideChangedEvent, InvocationSubAgentUsage, LiveToolCall, LogStream, NodeId, RawLogChunk,
    RunId, SessionEvent, SessionId, SubAgentStreamEvent, SubAgentTokenAccounting, SubRunId,
    SubRunRecord, SubRunState, TurnId, live_line, session_runtime::InvocationModelUsage,
};
use flow_engine::{
    SUB_RUN_TEXT_MAX_BYTES, SubRunChange, SubRunFold, join_sub_agent_usage,
    loop_guard::{GuardSignal, GuardVerdict, LoopGuardSettings, LoopGuardTracker},
    reconcile_sub_agent_usage,
};

use crate::{WorkspaceDb, event_store::scoped_ev, invocation_runner::guard_signal};

/// The inside note a log chunk is, or `None`. Only a whole one-line chunk of the adapter's own
/// `LogStream::System` stream counts: a line a CLI printed on `Stdout` or `Stderr`, or a line
/// inside a longer quoted chunk, never is.
#[must_use]
pub fn inside_note(chunk: &RawLogChunk) -> Option<HarnessInsideNote> {
    let text = std::str::from_utf8(&chunk.bytes).ok()?;
    let line = text.strip_suffix('\n').unwrap_or(text);
    if chunk.stream != LogStream::System || line.contains(['\n', '\r']) {
        return None;
    }
    HarnessInsideNote::from_log_line(line)
}

/// Generates a unique [`SubRunId`] for a newly observed sub-agent.
#[must_use]
pub fn new_sub_run_id() -> SubRunId {
    SubRunId::new(format!("sub_{}", uuid::Uuid::new_v4().simple()))
}

/// Scope for persisting changed `sub_runs` rows and ordered session events.
pub struct InsidePersistContext<'a> {
    pub run_id: &'a RunId,
    pub node_id: &'a NodeId,
    pub invocation_id: &'a str,
    pub session_id: Option<&'a SessionId>,
    pub turn_id: Option<&'a TurnId>,
    pub card_id: Option<&'a CardId>,
}

fn one_line_ref(cli_ref: &str) -> String {
    let kept: String = cli_ref
        .chars()
        .filter(|c| c.is_whitespace() || !c.is_control())
        .collect();
    live_line(&kept)
}

fn append_transcript(buf: &mut String, text: &str, block: bool) {
    if text.is_empty() || buf.len() >= SUB_RUN_TEXT_MAX_BYTES {
        return;
    }
    if block && !buf.is_empty() && !buf.ends_with('\n') {
        buf.push('\n');
    }
    let room = SUB_RUN_TEXT_MAX_BYTES.saturating_sub(buf.len());
    let mut end = room.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    buf.push_str(&text[..end]);
}

/// Tracks sub-agent folds across an invocation's attempts, throttling ephemeral `InsideChanged`
/// frames and joining reconciled sub-agent usage summaries across attempts.
#[derive(Debug, Default)]
pub struct InsideTracker {
    fold: Option<SubRunFold>,
    transcripts: BTreeMap<SubRunId, String>,
    guard_settings: Option<LoopGuardSettings>,
    guards: BTreeMap<SubRunId, LoopGuardTracker>,
    usage: Option<InvocationSubAgentUsage>,
    last_sent: InsideChangedEvent,
    sent_at_ms: Option<u64>,
}

impl InsideTracker {
    /// Starts a fresh per-attempt [`SubRunFold`] while preserving ephemeral frame pacing and
    /// earlier attempts' joined usage summary.
    pub fn begin_attempt(&mut self, invocation_id: &str, mut guard_settings: LoopGuardSettings) {
        guard_settings.silence_stop = false;
        self.fold = Some(SubRunFold::new(invocation_id));
        self.transcripts.clear();
        self.guards.clear();
        self.guard_settings = Some(guard_settings);
    }

    /// Folds one [`SubAgentStreamEvent`] at `now_utc_ms` and feeds activity into `parent_guard`
    /// at `guard_now_ms` using isolated per-sub-agent repeat history.
    pub fn observe(
        &mut self,
        event: SubAgentStreamEvent,
        now_utc_ms: i64,
        guard_now_ms: i64,
        parent_guard: &mut LoopGuardTracker,
        new_id: &mut impl FnMut() -> SubRunId,
    ) -> Vec<SubRunChange> {
        let Some(fold) = &mut self.fold else {
            return Vec::new();
        };
        let activity = match &event {
            SubAgentStreamEvent::Activity { cli_ref, event } => {
                Some((one_line_ref(cli_ref), event.clone()))
            }
            SubAgentStreamEvent::Started(_) | SubAgentStreamEvent::Ended(_) => None,
        };
        let ended_ok = matches!(&event, SubAgentStreamEvent::Ended(end) if end.ok != Some(false));
        let changes = fold.observe(event, now_utc_ms, new_id);
        parent_guard.observe(GuardSignal::Output, guard_now_ms);
        if let Some((cli_ref, inner)) = activity
            && let Some(id) = fold
                .records()
                .iter()
                .find(|r| r.cli_ref.as_deref() == Some(cli_ref.as_str()) && r.state.is_active())
                .map(|r| r.id.clone())
        {
            match &inner {
                HarnessStreamEvent::TextDelta { text }
                | HarnessStreamEvent::ReasoningDelta { text } => {
                    append_transcript(self.transcripts.entry(id.clone()).or_default(), text, false);
                }
                HarnessStreamEvent::Text { text } | HarnessStreamEvent::Reasoning { text } => {
                    append_transcript(self.transcripts.entry(id.clone()).or_default(), text, true);
                }
                HarnessStreamEvent::ToolCall { .. }
                | HarnessStreamEvent::ToolResult { .. }
                | HarnessStreamEvent::Asset { .. }
                | HarnessStreamEvent::LogLine { .. }
                | HarnessStreamEvent::Usage { .. }
                | HarnessStreamEvent::Quota { .. }
                | HarnessStreamEvent::LimitHit { .. }
                | HarnessStreamEvent::Conversation { .. }
                | HarnessStreamEvent::SessionStarted { .. }
                | HarnessStreamEvent::Result { .. }
                | HarnessStreamEvent::Final { .. }
                | HarnessStreamEvent::Error { .. }
                | HarnessStreamEvent::Unknown { .. }
                | HarnessStreamEvent::UnknownEvent { .. } => {}
            }
            let clear = match &self.guard_settings {
                Some(settings) => {
                    let sub = self
                        .guards
                        .entry(id)
                        .or_insert_with(|| LoopGuardTracker::new(settings.clone(), guard_now_ms));
                    sub.observe(guard_signal(&inner), guard_now_ms);
                    matches!(sub.check(guard_now_ms), GuardVerdict::Clear)
                }
                None => true,
            };
            if matches!(inner, HarnessStreamEvent::Asset { .. }) {
                parent_guard.observe(GuardSignal::FileChanged, guard_now_ms);
            } else if clear
                && matches!(
                    inner,
                    HarnessStreamEvent::ToolCall { .. }
                        | HarnessStreamEvent::ToolResult { .. }
                        | HarnessStreamEvent::Text { .. }
                        | HarnessStreamEvent::TextDelta { .. }
                )
            {
                parent_guard.observe(GuardSignal::PeerReplied, guard_now_ms);
            }
        }
        for change in &changes {
            if let SubRunChange::Ended(id) = change {
                self.guards.remove(id);
            }
        }
        if ended_ok && changes.iter().any(|c| matches!(c, SubRunChange::Ended(_))) {
            parent_guard.observe(GuardSignal::PeerReplied, guard_now_ms);
        }
        changes
    }

    /// Closes open sub-agents of the current attempt, reconciles its sub-agent tokens under
    /// `declared`, joins its summary into the invocation's standing, and returns `(changes, add)`
    /// where `add` holds the single-count deltas to append under `AddedSeparately`.
    pub fn finish_attempt(
        &mut self,
        run_was_cut: bool,
        now_utc_ms: i64,
        declared: SubAgentTokenAccounting,
        run_model: &str,
    ) -> (Vec<SubRunChange>, Vec<InvocationModelUsage>) {
        let Some(fold) = &mut self.fold else {
            return (Vec::new(), Vec::new());
        };
        let changes = fold.finish(run_was_cut, now_utc_ms);
        self.guards.clear();
        let reconciled =
            reconcile_sub_agent_usage(declared, fold.records(), fold.omitted(), run_model);
        self.usage = Some(match self.usage.take() {
            Some(prev) => join_sub_agent_usage(prev, reconciled.usage),
            None => reconciled.usage,
        });
        (changes, reconciled.add)
    }

    /// Joined sub-agent usage across all attempts that ran, or a zero-count summary under
    /// `default_accounting` if no attempt ran.
    #[must_use]
    pub fn usage_or_default(
        &self,
        default_accounting: SubAgentTokenAccounting,
    ) -> InvocationSubAgentUsage {
        self.usage.unwrap_or(InvocationSubAgentUsage {
            accounting: default_accounting,
            ..InvocationSubAgentUsage::default()
        })
    }

    /// Snapshot of one kept sub-agent for [`WorkspaceDb::upsert_sub_run`].
    #[must_use]
    pub fn snapshot_for_store(
        &self,
        id: &SubRunId,
    ) -> Option<(&SubRunRecord, Vec<LiveToolCall>, Option<&str>)> {
        let fold = self.fold.as_ref()?;
        let record = fold.records().iter().find(|r| &r.id == id)?;
        let transcript = self
            .transcripts
            .get(id)
            .map(String::as_str)
            .filter(|t| !t.is_empty());
        Some((record, fold.tool_calls(id), transcript))
    }

    /// Current live sub-agent picture of the active attempt.
    #[must_use]
    pub fn live(&self) -> InsideChangedEvent {
        self.fold
            .as_ref()
            .map_or_else(InsideChangedEvent::default, SubRunFold::live)
    }

    /// How long a changed live picture waits for its frame at `now_ms`, `Some(0)` when due now;
    /// `None` when the live picture has not changed since the last frame sent.
    #[must_use]
    pub fn wait_ms(&self, now_ms: u64) -> Option<u64> {
        if self.live() == self.last_sent {
            return None;
        }
        let next = |at: u64| at.saturating_add(INVOCATION_PROGRESS_MIN_INTERVAL_MS);
        Some(
            self.sent_at_ms
                .map_or(0, |at| next(at).saturating_sub(now_ms)),
        )
    }

    /// Whether an `InsideChanged` frame should be emitted at `now_ms`.
    #[must_use]
    pub fn due(&self, now_ms: u64) -> bool {
        self.wait_ms(now_ms) == Some(0)
    }

    /// Marks the current live picture as sent at `now_ms` and returns it.
    pub fn frame(&mut self, now_ms: u64) -> InsideChangedEvent {
        let current = self.live();
        self.last_sent = current.clone();
        self.sent_at_ms = Some(now_ms);
        current
    }

    /// Writes changed `sub_runs` rows first, then appends `SubagentStarted` / `SubagentEnded`
    /// session events (without `prompt` and `result`) when the invocation belongs to a session.
    pub async fn persist_changes(
        &self,
        db: &WorkspaceDb,
        assets_dir: &Path,
        events: &dyn EventStore,
        ctx: &InsidePersistContext<'_>,
        changes: &[SubRunChange],
    ) {
        let mut written: Vec<&SubRunId> = Vec::new();
        for change in changes {
            let id = match change {
                SubRunChange::Started(id) | SubRunChange::Changed(id) | SubRunChange::Ended(id) => {
                    id
                }
            };
            if written.contains(&id) {
                continue;
            }
            written.push(id);
            if let Some((record, calls, transcript)) = self.snapshot_for_store(id)
                && let Err(err) = db
                    .upsert_sub_run(Some(assets_dir), ctx.node_id, record, &calls, transcript)
                    .await
            {
                tracing::warn!(
                    invocation_id = %ctx.invocation_id,
                    sub_run_id = %id,
                    error = %err,
                    "sub-run row not stored"
                );
            }
        }
        let Some(session_id) = ctx.session_id else {
            return;
        };
        let Some(fold) = &self.fold else {
            return;
        };
        for change in changes {
            let session_ev = match change {
                SubRunChange::Changed(_) => continue,
                SubRunChange::Started(id) => {
                    let Some(record) = fold.records().iter().find(|r| &r.id == id) else {
                        continue;
                    };
                    let mut bare = record.clone();
                    (bare.prompt, bare.result) = (None, None);
                    if !bare.state.is_active() {
                        bare.state = SubRunState::Starting;
                        bare.ended_at_utc_ms = None;
                    }
                    let label = record.name.clone().or_else(|| record.kind.clone());
                    SessionEvent::SubagentStarted {
                        parent_invocation_id: ctx.invocation_id.to_owned(),
                        subagent_id: id.as_str().to_owned(),
                        label,
                        sub_run: Some(Box::new(bare)),
                    }
                }
                SubRunChange::Ended(id) => {
                    let Some(record) = fold.records().iter().find(|r| &r.id == id) else {
                        continue;
                    };
                    let mut bare = record.clone();
                    (bare.prompt, bare.result) = (None, None);
                    let duration_ms = record.ended_at_utc_ms.map(|end| {
                        u64::try_from((end - record.started_at_utc_ms).max(0)).unwrap_or(u64::MAX)
                    });
                    SessionEvent::SubagentEnded {
                        parent_invocation_id: ctx.invocation_id.to_owned(),
                        subagent_id: id.as_str().to_owned(),
                        succeeded: record.state == SubRunState::Done,
                        duration_ms,
                        sub_run: Some(Box::new(bare)),
                    }
                }
            };
            let new = scoped_ev(
                session_id,
                (Some(ctx.run_id), ctx.turn_id, ctx.card_id),
                session_ev,
            )
            .with_node(ctx.node_id.clone())
            .with_invocation(ctx.invocation_id);
            if let Err(err) = events.append(new).await {
                tracing::warn!(
                    invocation_id = %ctx.invocation_id,
                    error = %err,
                    "sub-agent session event not stored"
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use flow_contracts::{
        AppSettings, HarnessCapabilities, LiveWorkerState, SubAgentEnd, SubAgentStart,
        SubRunTokens, TokenUsage, projects_agents::LoopGuardConfig,
    };

    use super::*;

    fn settings() -> LoopGuardSettings {
        LoopGuardSettings::new(
            &LoopGuardConfig::default(),
            &AppSettings::default(),
            Vec::new(),
            &HarnessCapabilities {
                structured_stream: true,
                live_tool_events: true,
                ..HarnessCapabilities::default()
            },
        )
    }

    fn ids() -> impl FnMut() -> SubRunId {
        let mut n = 0_u32;
        move || {
            n += 1;
            SubRunId::new(format!("sub_{n}"))
        }
    }

    #[test]
    fn inside_note_accepts_only_whole_single_line_system_chunks() {
        let note = HarnessInsideNote {
            sub_agents: vec![SubAgentStreamEvent::Started(SubAgentStart {
                cli_ref: "s1".to_owned(),
                ..SubAgentStart::default()
            })],
            ..HarnessInsideNote::default()
        };
        let Some(line) = note.to_log_line() else {
            panic!("note line");
        };
        let chunk = |stream: LogStream, text: String| RawLogChunk {
            node_id: NodeId::from("n"),
            stream,
            bytes: text.into_bytes(),
            timestamp_unix_ms: 0,
        };
        assert_eq!(
            inside_note(&chunk(LogStream::System, format!("{line}\n"))),
            Some(note)
        );
        for (stream, text) in [
            (LogStream::Stdout, format!("{line}\n")),
            (LogStream::Stderr, format!("{line}\n")),
            (LogStream::System, format!("[harness] cli said:\n{line}\n")),
            (LogStream::System, format!("{line}\n{line}\n")),
        ] {
            assert_eq!(inside_note(&chunk(stream, text.clone())), None, "{text}");
        }
    }

    #[test]
    fn inside_frames_throttle_at_500_ms_only_when_picture_differs_and_join_attempts() {
        let mut tracker = InsideTracker::default();
        let mut guard = LoopGuardTracker::new(settings(), 0);
        let mut next_id = ids();
        tracker.begin_attempt("inv_1", settings());
        assert_eq!(tracker.wait_ms(0), None);

        tracker.observe(
            SubAgentStreamEvent::Started(SubAgentStart {
                cli_ref: "c1".to_owned(),
                model: Some("m-sub".to_owned()),
                ..SubAgentStart::default()
            }),
            100,
            100,
            &mut guard,
            &mut next_id,
        );
        assert!(tracker.due(10_000));
        let first = tracker.frame(10_000);
        assert_eq!(first.active_subagents, 1);
        assert_eq!(tracker.wait_ms(10_100), None);

        for n in 0..10_u64 {
            tracker.observe(
                SubAgentStreamEvent::Activity {
                    cli_ref: "c1".to_owned(),
                    event: HarnessStreamEvent::ToolCall {
                        name: "Read".to_owned(),
                        summary: format!("f{n}"),
                        call_id: Some(format!("call_{n}")),
                    },
                },
                120,
                120,
                &mut guard,
                &mut next_id,
            );
            assert!(!tracker.due(10_050 + n * 40));
        }
        assert_eq!(tracker.wait_ms(10_480), Some(20));
        assert!(tracker.due(10_500));
        let second = tracker.frame(10_500);
        assert_eq!(
            second.working.first().map(|w| &w.state),
            Some(&LiveWorkerState::ToolCall {
                tool_name: "Read".to_owned()
            })
        );

        tracker.observe(
            SubAgentStreamEvent::Ended(SubAgentEnd {
                cli_ref: "c1".to_owned(),
                ok: Some(true),
                tokens: Some(SubRunTokens {
                    input_tokens: Some(40),
                    output_tokens: Some(10),
                    ..SubRunTokens::default()
                }),
                ..SubAgentEnd::default()
            }),
            200,
            200,
            &mut guard,
            &mut next_id,
        );
        let (_, deltas_1) = tracker.finish_attempt(
            false,
            210,
            SubAgentTokenAccounting::AddedSeparately,
            "m-run",
        );
        assert_eq!(deltas_1.len(), 1);
        assert_eq!(
            (&deltas_1[0].model[..], deltas_1[0].usage),
            (
                "m-sub",
                TokenUsage {
                    input_tokens: 40,
                    output_tokens: 10
                }
            )
        );

        // Second attempt joins usage cleanly without losing the first attempt.
        tracker.begin_attempt("inv_1", settings());
        tracker.observe(
            SubAgentStreamEvent::Started(SubAgentStart {
                cli_ref: "c1".to_owned(),
                ..SubAgentStart::default()
            }),
            300,
            300,
            &mut guard,
            &mut next_id,
        );
        let (ended_2, deltas_2) = tracker.finish_attempt(
            true,
            350,
            SubAgentTokenAccounting::IncludedInParent,
            "m-run",
        );
        assert_eq!(ended_2.len(), 1);
        assert!(deltas_2.is_empty());
        let joined = tracker.usage_or_default(SubAgentTokenAccounting::NotReported);
        assert_eq!(
            (joined.sub_agents, joined.reported, joined.accounting),
            (2, 1, SubAgentTokenAccounting::AddedSeparately)
        );
    }

    #[test]
    fn sub_agent_activity_keeps_a_waiting_parent_unstuck_with_isolated_history() {
        let mut tracker = InsideTracker::default();
        let mut parent = LoopGuardTracker::new(settings(), 0);
        let mut next_id = ids();
        tracker.begin_attempt("inv_guard", settings());
        tracker.observe(
            SubAgentStreamEvent::Started(SubAgentStart {
                cli_ref: "worker".to_owned(),
                ..SubAgentStart::default()
            }),
            0,
            0,
            &mut parent,
            &mut next_id,
        );
        for round in 1..=8_i64 {
            let t = round * 3 * 60_000;
            let cid = format!("w{round}");
            parent.observe(
                GuardSignal::ToolStarted {
                    call_id: &cid,
                    name: "wait_agent",
                    args: "worker",
                },
                t,
            );
            parent.observe(
                GuardSignal::ToolFinished {
                    call_id: &cid,
                    result: "still running",
                },
                t,
            );
            tracker.observe(
                SubAgentStreamEvent::Activity {
                    cli_ref: "worker".to_owned(),
                    event: HarnessStreamEvent::ToolCall {
                        name: "Read".to_owned(),
                        summary: format!("part_{round}.rs"),
                        call_id: Some(format!("sub_{round}")),
                    },
                },
                t + 30_000,
                t + 30_000,
                &mut parent,
                &mut next_id,
            );
            assert_eq!(parent.check(t + 60_000), GuardVerdict::Clear);
        }
    }
}
