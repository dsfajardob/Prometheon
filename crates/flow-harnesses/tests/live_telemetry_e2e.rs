#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! Live telemetry (FTR-LIVE) of every harness class: what its stream shows while it runs, and,
//! through the real adapter on the fake CLI (`tests/fixtures/fake-cli-provider.mjs`), runs cut by
//! a cancel or by a dropped future that keep the tokens they reported, and the session record
//! follower of Codex. The record lives under a temp `CODEX_HOME` and `HOME`. Every wait is for a
//! condition with a deadline.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use flow_contracts::{
    CliHarnessBackend, ContractError, HarnessAdapter, HarnessId, HarnessOutcome, HarnessRegistry,
    HarnessRequest, HarnessStreamEvent, HarnessTelemetryNote, LiveWorkerState, LogStream, NodeId,
    RawLogChunk, RunId, StreamSource, TelemetryReportingState, TokenUsage, UsageScope,
    live_last_action,
};
use flow_harnesses::{
    AntigravityHarness, ClaudeCodeHarness, CodexHarness, DefaultHarnessRegistry,
    HeadlessHarnessAdapter, HermesHarness, OpenCodeHarness, PiHarness, is_process_alive,
    preview_invocation, runner::StreamSummary,
};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::{sync::mpsc, task::JoinHandle};
use tokio_util::sync::CancellationToken;

type TestResult = Result<(), Box<dyn std::error::Error>>;
type Run = JoinHandle<Result<HarnessOutcome, ContractError>>;

const DEADLINE: Duration = Duration::from_secs(15);

fn act(action: Value) -> String {
    Value::Object(serde_json::Map::from_iter([(
        "fake_cli".to_owned(),
        action,
    )]))
    .to_string()
}

/// A line of a Codex session record with the session's running count.
fn token_count(input: u64, cached: u64, output: u64) -> String {
    let total =
        json!({"input_tokens": input, "cached_input_tokens": cached, "output_tokens": output});
    let payload = json!({"type": "token_count", "info": {"total_token_usage": total}});
    json!({"timestamp": "2026-12-21T10:00:05Z", "type": "event_msg", "payload": payload})
        .to_string()
}

/// A Codex count line that also carries the plan's 5-hour window at `used` percent.
fn windows_line(used: f64, input: u64, output: u64) -> String {
    let total = json!({"input_tokens": input, "cached_input_tokens": 0, "output_tokens": output});
    let primary = json!({"used_percent": used, "window_minutes": 300, "resets_at": 1_797_916_375});
    let payload = json!({"type": "token_count", "info": {"total_token_usage": total}, "rate_limits": {"primary": primary}});
    json!({"timestamp": "2026-12-21T10:00:05Z", "type": "event_msg", "payload": payload})
        .to_string()
}

/// The plan window shares a note carries.
fn shares(note: &HarnessTelemetryNote) -> Vec<f64> {
    (note.events.iter())
        .filter_map(|e| {
            if let HarnessStreamEvent::PlanWindow { sample } = e {
                sample.used_percent
            } else {
                None
            }
        })
        .collect()
}

fn tokens(input_tokens: u64, output_tokens: u64) -> TokenUsage {
    TokenUsage {
        input_tokens,
        output_tokens,
    }
}

/// A run of `harness`'s own command line on the fake CLI, which plays `script`.
fn request(
    dir: &Path,
    harness: &str,
    script: &[String],
    env: &[(&str, &Path)],
) -> Result<HarnessRequest, Box<dyn std::error::Error>> {
    let backend = (DefaultHarnessRegistry::default())
        .get(&HarnessId::new(harness))
        .ok_or("no such harness")?;
    let fake = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/fake-cli-provider.mjs")
        .canonicalize()?;
    let (workdir, fixture) = (dir.join("work"), dir.join("stream.jsonl"));
    std::fs::create_dir_all(&workdir)?;
    std::fs::write(&fixture, script.join("\n"))?;
    let task = preview_invocation(None, None, String::new(), "Live run.".to_owned());
    let mut command_line = backend.build_invocation(&task);
    let mut args = vec![
        fake.to_string_lossy().into_owned(),
        "--provider".to_owned(),
        backend.binary_name().to_owned(),
    ];
    args.append(&mut command_line.args);
    (command_line.program, command_line.args) = ("node".to_owned(), args);
    let set = &mut command_line.env.set;
    set.insert("FAKE_CLI_NO_DELIVERABLE".to_owned(), "1".to_owned());
    set.insert(
        "FAKE_CLI_STREAM_FIXTURE".to_owned(),
        fixture.to_string_lossy().into_owned(),
    );
    for (name, value) in env {
        set.insert((*name).to_owned(), value.to_string_lossy().into_owned());
    }
    Ok(HarnessRequest {
        run_id: RunId::from("run-live"),
        node_id: NodeId::from("live-node"),
        iteration: 1,
        harness_id: Some(backend.harness_id()),
        command_line,
        output_globs: Vec::new(),
        workdir,
        scratch_dir: dir.join("scratch"),
        log_file: dir.join("logs/run.log"),
        inputs: BTreeMap::new(),
        tool_access: None,
    })
}

fn start(req: HarnessRequest, cancel: &CancellationToken) -> (Run, mpsc::Receiver<RawLogChunk>) {
    let (log_tx, log_rx) = mpsc::channel(256);
    let cancel = cancel.clone();
    let run = tokio::spawn(async move {
        HeadlessHarnessAdapter::new(200)
            .execute(req, log_tx, cancel)
            .await
    });
    (run, log_rx)
}

/// What a run sent on its live log channel, in order.
#[derive(Default)]
struct Seen {
    stdout: String,
    system: String,
    notes: Vec<HarnessTelemetryNote>,
    times: Vec<HarnessTelemetryNote>,
    /// Whether the last chunk of all was a telemetry note.
    ends_with_note: bool,
}

impl Seen {
    fn add(&mut self, chunk: &RawLogChunk) {
        let text = String::from_utf8_lossy(&chunk.bytes).into_owned();
        self.ends_with_note = false;
        match chunk.stream {
            LogStream::Stdout => self.stdout.push_str(&text),
            LogStream::Stderr => {}
            LogStream::System => {
                for note in text.lines().filter_map(HarnessTelemetryNote::from_log_line) {
                    // The run's times (FTR-USAGE) come in a note of their own once the CLI exits.
                    if note.times.is_some() {
                        self.times.push(note);
                        continue;
                    }
                    self.notes.push(note);
                    self.ends_with_note = true;
                }
                self.system.push_str(&text);
            }
        }
    }

    /// Receives until `done` holds (or, with `None`, until the channel closes).
    async fn until(
        &mut self,
        rx: &mut mpsc::Receiver<RawLogChunk>,
        done: Option<&dyn Fn(&Self) -> bool>,
    ) -> TestResult {
        let deadline = Instant::now() + DEADLINE;
        while !done.is_some_and(|done| done(self)) {
            let left = deadline.saturating_duration_since(Instant::now());
            match tokio::time::timeout(left, rx.recv()).await {
                Ok(Some(chunk)) => self.add(&chunk),
                Ok(None) if done.is_none() => return Ok(()),
                Ok(None) => return Err("the log channel closed first".into()),
                Err(_) => return Err(format!("timed out; stdout so far: {}", self.stdout).into()),
            }
        }
        Ok(())
    }
}

/// The interim count a note carries from a session record (scope `Total`).
fn record_usage(note: &HarnessTelemetryNote) -> Option<TokenUsage> {
    note.events.iter().find_map(|event| {
        if let HarnessStreamEvent::Usage { usage, scope, .. } = event {
            assert_eq!(*scope, UsageScope::Total);
            Some(*usage)
        } else {
            None
        }
    })
}

async fn pid_of(file: &Path) -> Result<u32, Box<dyn std::error::Error>> {
    let deadline = Instant::now() + DEADLINE;
    loop {
        if let Ok(text) = tokio::fs::read_to_string(file).await {
            return Ok(text.trim().parse()?);
        }
        if Instant::now() > deadline {
            return Err("the fake CLI never started".into());
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn assert_gone(pid: u32) {
    let deadline = Instant::now() + DEADLINE;
    while is_process_alive(pid) && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(!is_process_alive(pid), "the CLI ({pid}) is still running");
}

#[tokio::test]
async fn every_harness_cut_mid_run_keeps_the_tokens_it_reported() -> TestResult {
    let tmp = TempDir::new()?;
    let (codex_home, home) = (tmp.path().join("codex-home"), tmp.path().join("home"));
    // A resumed Codex session: its record already holds an earlier run's count.
    let record = codex_home.join("sessions/2026/12/20/rollout-2026-12-20T09-00-00-thr_old.jsonl");
    std::fs::create_dir_all(record.parent().ok_or("no folder")?)?;
    std::fs::write(&record, format!("{}\n", token_count(9000, 0, 900)))?;
    // While it runs, a real CLI appends the session's count to it: the whole session's, not the run's.
    let resumed = [
        act(json!({ "sleep_ms": 600 })),
        act(json!({ "append_file": record, "line": token_count(9400, 0, 940) })),
        act(json!({ "sleep_ms": 600 })),
    ];
    let env = [
        ("CODEX_HOME", codex_home.as_path()),
        ("HOME", home.as_path()),
    ];

    let rows: [(&str, &[&str], Option<TokenUsage>); 6] = [
        (
            "ClaudeCode",
            &[
                r#"{"type":"system","subtype":"init","session_id":"ses_c1"}"#,
                r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Read","input":{}}],"usage":{"input_tokens":100,"output_tokens":10}}}"#,
                r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"ok"}]}}"#,
                r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Half done."}],"usage":{"input_tokens":20,"output_tokens":5}}}"#,
            ],
            Some(tokens(120, 15)),
        ),
        (
            "OpenCode",
            &[
                r#"{"type":"step_start","sessionID":"ses_o1","part":{"type":"step-start"}}"#,
                r#"{"type":"step_finish","sessionID":"ses_o1","part":{"type":"step-finish","reason":"tool-calls","tokens":{"input":50,"output":5}}}"#,
                r#"{"type":"tool_use","sessionID":"ses_o1","part":{"type":"tool","tool":"bash","callID":"c1","state":{"status":"running","title":"Half done."}}}"#,
            ],
            Some(tokens(50, 5)),
        ),
        (
            "Pi",
            &[
                r#"{"type":"session","version":3,"id":"ses_p1","cwd":"/work"}"#,
                r#"{"type":"message_end","message":{"role":"assistant","content":[],"usage":{"input":40,"output":6},"stopReason":"toolUse"}}"#,
                r#"{"type":"tool_execution_start","toolCallId":"k1","toolName":"read","args":"Half done."}"#,
            ],
            Some(tokens(40, 6)),
        ),
        ("Antigravity", &[], None),
        ("Hermes", &["Half done."], None),
        (
            "Codex",
            &[
                r#"{"type":"thread.started","thread_id":"thr_old"}"#,
                r#"{"type":"item.started","item":{"id":"c1","type":"command_execution","command":"Half done."}}"#,
            ],
            None,
        ),
    ];
    for (harness, lines, partial) in rows {
        let dir = tmp.path().join(harness);
        let pid_file = dir.join("cli.pid");
        let mut script = vec![act(json!({ "pid_file": pid_file }))];
        if let Some((first, rest)) = lines.split_first() {
            script.push((*first).to_owned());
            if harness == "Codex" {
                script.extend(resumed.iter().cloned());
            }
            script.extend(rest.iter().map(|line| (*line).to_owned()));
        }
        script.push(act(json!({ "sleep_ms": 30_000 })));
        let cancel = CancellationToken::new();
        let (run, mut rx) = start(request(&dir, harness, &script, &env)?, &cancel);

        let pid = pid_of(&pid_file).await?;
        let marker = if lines.is_empty() { "" } else { "Half done." };
        let mut seen = Seen::default();
        seen.until(&mut rx, Some(&|seen: &Seen| seen.stdout.contains(marker)))
            .await?;
        cancel.cancel();
        let result = tokio::time::timeout(DEADLINE, run).await??;
        assert!(
            matches!(result, Err(ContractError::Cancelled)),
            "{harness}: {result:?}"
        );
        seen.until(&mut rx, None).await?;
        assert_gone(pid).await;

        // One last note with the folded totals, only when the stream reported any. The resumed
        // Codex record was made before the run, so it is not followed: the session's count it
        // states during the run shows nowhere and is not kept for the cut run.
        let expected: Vec<_> = partial.into_iter().collect();
        let got: Vec<_> = seen.notes.iter().filter_map(|note| note.partial).collect();
        assert_eq!(got, expected, "{harness}");
        assert_eq!(seen.notes.len(), expected.len(), "{harness}");
        assert_eq!(seen.ends_with_note, partial.is_some(), "{harness}");
        assert!(
            seen.notes.iter().all(|note| note.events.is_empty()),
            "{harness}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn a_dropped_or_failed_run_still_hands_over_its_tokens() -> TestResult {
    let tmp = TempDir::new()?;
    let pid_file = tmp.path().join("cli.pid");
    let script = [
        act(json!({ "pid_file": pid_file })),
        r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Half done."}],"usage":{"input_tokens":100,"output_tokens":10}}}"#.to_owned(),
        act(json!({ "sleep_ms": 30_000 })),
    ];
    let (run, mut rx) = start(
        request(tmp.path(), "ClaudeCode", &script, &[])?,
        &CancellationToken::new(),
    );
    let pid = pid_of(&pid_file).await?;
    let mut seen = Seen::default();
    seen.until(
        &mut rx,
        Some(&|seen: &Seen| seen.stdout.contains("Half done.")),
    )
    .await?;

    // The caller gives up on the run: its future is dropped, not cancelled.
    run.abort();
    assert!(run.await.is_err_and(|err| err.is_cancelled()));
    seen.until(&mut rx, None).await?;
    let partials: Vec<_> = seen.notes.iter().filter_map(|note| note.partial).collect();
    assert_eq!(partials, vec![tokens(100, 10)]);
    assert!(seen.ends_with_note);
    assert_gone(pid).await;

    // A run that exits by itself and then fails (here an output glob that does not parse).
    let dir = tmp.path().join("fails");
    let mut req = request(&dir, "ClaudeCode", &script[1..2], &[])?;
    req.output_globs = vec!["out/[".to_owned()];
    let (run, mut rx) = start(req, &CancellationToken::new());
    assert!(tokio::time::timeout(DEADLINE, run).await??.is_err());
    let mut seen = Seen::default();
    seen.until(&mut rx, None).await?;
    let partials: Vec<_> = seen.notes.iter().filter_map(|note| note.partial).collect();
    assert_eq!(partials, vec![tokens(100, 10)]);
    assert!(seen.ends_with_note);
    Ok(())
}

#[tokio::test]
async fn the_codex_record_is_followed_and_never_counted_twice() -> TestResult {
    let tmp = TempDir::new()?;
    let (codex_home, home) = (tmp.path().join("codex-home"), tmp.path().join("home"));
    let env = [
        ("CODEX_HOME", codex_home.as_path()),
        ("HOME", home.as_path()),
    ];
    let record = |id: &str| -> PathBuf {
        codex_home.join(format!(
            "sessions/2026/12/21/rollout-2026-12-21T10-00-00-{id}.jsonl"
        ))
    };
    let first_note = |seen: &Seen| !seen.notes.is_empty();

    // The fake CLI holds a count for two intervals after the test saw it, so a follower that sent
    // an unchanged count again would add a note.
    let hold = act(json!({ "sleep_ms": 1_100 }));

    // 1. The run ends by itself: the record's count shows while it runs, once (it does not
    //    change), and the stream's own count at the end replaces it rather than adding to it.
    let (new, go) = (record("thr_new"), tmp.path().join("go"));
    let prompt = r#"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"PRIVATE-PROMPT token_count"}]}}"#;
    let script = [
        r#"{"type":"thread.started","thread_id":"thr_new"}"#.to_owned(),
        act(json!({ "append_file": new, "line": token_count(500, 100, 50) })),
        act(json!({ "append_file": new, "line": prompt })),
        act(json!({ "wait_for_file": go, "timeout_ms": 15_000 })),
        hold.clone(),
        r#"{"type":"item.completed","item":{"id":"m1","type":"agent_message","text":"Green."}}"#
            .to_owned(),
        r#"{"type":"turn.completed","usage":{"input_tokens":500,"cached_input_tokens":100,"output_tokens":50}}"#.to_owned(),
    ];
    let dir = tmp.path().join("ends");
    let (run, mut rx) = start(
        request(&dir, "Codex", &script, &env)?,
        &CancellationToken::new(),
    );
    let mut seen = Seen::default();
    seen.until(&mut rx, Some(&first_note)).await?;
    std::fs::write(&go, "")?;
    let outcome = tokio::time::timeout(DEADLINE, run).await???;
    seen.until(&mut rx, None).await?;
    assert_eq!(outcome.exit_code, 0);
    assert_eq!(outcome.token_usage, tokens(400, 50), "counted twice");
    assert_eq!(seen.notes.len(), 1);
    // One note of the run's times, in order: taken, started, first output, exited.
    let times = seen
        .times
        .first()
        .and_then(|note| note.times)
        .ok_or("no times")?;
    let first = times.first_output_at_utc_ms.ok_or("no first output")?;
    let started = times.started_at_utc_ms.ok_or("no start")?;
    assert!(times.queued_at_utc_ms <= started && started <= first);
    assert!(first <= times.finished_at_utc_ms && seen.times.len() == 1);
    assert_eq!(
        seen.notes.first().and_then(record_usage),
        Some(tokens(400, 50))
    );
    assert_eq!(seen.notes.first().and_then(|note| note.partial), None);
    assert!(!seen.system.contains("PRIVATE"), "a prompt left the record");

    // 2. The run is cut after its second count was shown: the cut note carries the newest count
    //    again, though it was already sent. The stream reported nothing, so no partial.
    let (cut, go_on, pid_file) = (
        record("thr_cut"),
        tmp.path().join("go-on"),
        tmp.path().join("cut.pid"),
    );
    let script = [
        act(json!({ "pid_file": pid_file })),
        r#"{"type":"thread.started","thread_id":"thr_cut"}"#.to_owned(),
        act(json!({ "append_file": cut, "line": token_count(300, 0, 30) })),
        act(json!({ "wait_for_file": go_on, "timeout_ms": 15_000 })),
        hold,
        act(json!({ "append_file": cut, "line": token_count(700, 0, 70) })),
        r#"{"type":"item.started","item":{"id":"c2","type":"command_execution","command":"cargo build"}}"#.to_owned(),
        act(json!({ "sleep_ms": 30_000 })),
    ];
    let cancel = CancellationToken::new();
    let (run, mut rx) = start(
        request(&tmp.path().join("cut"), "Codex", &script, &env)?,
        &cancel,
    );
    let pid = pid_of(&pid_file).await?;
    let mut seen = Seen::default();
    seen.until(&mut rx, Some(&first_note)).await?;
    assert_eq!(
        seen.notes.first().and_then(record_usage),
        Some(tokens(300, 30))
    );
    std::fs::write(&go_on, "")?;
    let second_note = |seen: &Seen| seen.notes.len() > 1;
    seen.until(&mut rx, Some(&second_note)).await?;
    cancel.cancel();
    let result = tokio::time::timeout(DEADLINE, run).await??;
    assert!(
        matches!(result, Err(ContractError::Cancelled)),
        "{result:?}"
    );
    seen.until(&mut rx, None).await?;
    assert_gone(pid).await;
    let counts: Vec<_> = seen.notes.iter().map(record_usage).collect();
    let (newest, shown) = (Some(tokens(700, 70)), Some(tokens(300, 30)));
    assert_eq!(
        counts,
        vec![shown, newest, newest],
        "two while running, then the cut note"
    );
    assert!(seen.ends_with_note);
    assert!(seen.notes.iter().all(|note| note.partial.is_none()));

    // 3. A resumed conversation: its record was made before the run. Its counts are the whole
    //    session's and never shown; its plan windows are read from where it ended, so the
    //    earlier run's 10% is not, and 88% then 97% are, live.
    let (resumed, go_more) = (record("thr_old"), tmp.path().join("go-more"));
    std::fs::create_dir_all(resumed.parent().ok_or("no folder")?)?;
    std::fs::write(&resumed, format!("{}\n", windows_line(10.0, 9_000, 900)))?;
    let hold = act(json!({ "sleep_ms": 1_100 }));
    let script = [
        r#"{"type":"thread.started","thread_id":"thr_old"}"#.to_owned(),
        // A model turn takes a moment before its count line: the record is found by then.
        act(json!({ "sleep_ms": 600 })),
        act(json!({ "append_file": resumed, "line": windows_line(88.0, 9_500, 950) })),
        act(json!({ "wait_for_file": go_more, "timeout_ms": 15_000 })),
        act(json!({ "append_file": resumed, "line": windows_line(97.0, 9_900, 990) })),
        hold,
        r#"{"type":"turn.completed","usage":{"input_tokens":400,"cached_input_tokens":0,"output_tokens":40}}"#.to_owned(),
    ];
    let (run, mut rx) = start(
        request(&tmp.path().join("resumed"), "Codex", &script, &env)?,
        &CancellationToken::new(),
    );
    let mut seen = Seen::default();
    seen.until(&mut rx, Some(&first_note)).await?;
    std::fs::write(&go_more, "")?;
    let second_note = |seen: &Seen| seen.notes.len() > 1;
    seen.until(&mut rx, Some(&second_note)).await?;
    let outcome = tokio::time::timeout(DEADLINE, run).await???;
    seen.until(&mut rx, None).await?;
    let live: Vec<Vec<f64>> = seen.notes.iter().take(2).map(shares).collect();
    assert_eq!(live, [vec![88.0], vec![97.0]]);
    assert!(
        seen.notes.iter().all(|note| record_usage(note).is_none()),
        "a session count was shown"
    );
    assert_eq!(outcome.token_usage, tokens(400, 40));
    Ok(())
}

// What a running worker shows comes from its class's `parse_stream_line` alone, read with the
// contract's `LiveWorkerState::after` and `live_last_action`; tokens fold by scope (`Delta` adds,
// `Total` replaces).

type Tokens = Option<(u64, u64)>;

/// A class; how it reports usage; a run's lines before its end and at its end; the states they
/// walk through; its last action; its tokens before the end and at the end.
type Case = (
    Arc<dyn CliHarnessBackend>,
    TelemetryReportingState,
    &'static [&'static str],
    &'static [&'static str],
    Vec<LiveWorkerState>,
    Option<&'static str>,
    Tokens,
    Tokens,
);

fn tool(name: &str) -> LiveWorkerState {
    LiveWorkerState::ToolCall {
        tool_name: name.to_owned(),
    }
}

/// Parses `lines` as a run does; returns the events and the states they walk through.
fn read(
    backend: &dyn CliHarnessBackend,
    lines: &[&str],
) -> (Vec<HarnessStreamEvent>, Vec<LiveWorkerState>) {
    let events: Vec<_> = (lines.iter())
        .flat_map(|line| backend.parse_stream_line(line, StreamSource::Stdout))
        .collect();
    let mut states: Vec<LiveWorkerState> = Vec::new();
    for state in events.iter().filter_map(LiveWorkerState::after) {
        if states.last() != Some(&state) {
            states.push(state);
        }
    }
    (events, states)
}

fn folded(events: &[HarnessStreamEvent]) -> Tokens {
    let mut summary = StreamSummary::default();
    summary.fold_events(StreamSource::Stdout, events.to_vec());
    let reported = events
        .iter()
        .any(|e| matches!(e, HarnessStreamEvent::Usage { .. }));
    let TokenUsage {
        input_tokens,
        output_tokens,
    } = summary.token_usage;
    reported.then_some((input_tokens, output_tokens))
}

#[test]
fn every_class_shows_its_live_activity_and_folds_its_tokens() {
    use LiveWorkerState::{CheckingOutput, Thinking, Writing};
    use TelemetryReportingState::{NotReportedUntilEnd, Reported, Unreported};
    let cases: Vec<Case> = vec![
        // Claude: every message's usage as it goes, then the result's total replaces their sum.
        (
            Arc::new(ClaudeCodeHarness),
            Reported,
            &[
                r#"{"type":"system","subtype":"init","session_id":"ses_c1"}"#,
                r#"{"type":"assistant","message":{"content":[{"type":"thinking","thinking":"Plan."}],"usage":{"input_tokens":100,"output_tokens":10}}}"#,
                r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Read","input":{"file_path":"src/lib.rs"}}],"usage":{"input_tokens":20,"output_tokens":5}}}"#,
                r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"ok"}]}}"#,
                r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Done."}],"usage":{"input_tokens":30,"output_tokens":8}}}"#,
            ],
            &[
                r#"{"type":"result","subtype":"success","is_error":false,"result":"Done.","usage":{"input_tokens":140,"output_tokens":21}}"#,
            ],
            vec![Thinking, tool("Read"), Thinking, Writing, CheckingOutput],
            Some(r#"Read {"file_path":"src/lib.rs"}"#),
            Some((150, 23)),
            Some((140, 21)),
        ),
        // OpenCode: each step's usage, summed.
        (
            Arc::new(OpenCodeHarness),
            Reported,
            &[
                r#"{"type":"step_start","sessionID":"ses_o1","part":{"type":"step-start"}}"#,
                r#"{"type":"tool_use","sessionID":"ses_o1","part":{"type":"tool","tool":"bash","callID":"c1","state":{"status":"running","title":"cargo check"}}}"#,
                r#"{"type":"step_finish","sessionID":"ses_o1","part":{"type":"step-finish","reason":"tool-calls","tokens":{"input":50,"output":5}}}"#,
                r#"{"type":"text","sessionID":"ses_o1","part":{"type":"text","text":"Checked."}}"#,
            ],
            &[
                r#"{"type":"step_finish","sessionID":"ses_o1","part":{"type":"step-finish","reason":"stop","tokens":{"input":30,"output":4}}}"#,
            ],
            vec![tool("bash"), Writing, CheckingOutput],
            Some("bash cargo check"),
            Some((50, 5)),
            Some((80, 9)),
        ),
        // Antigravity: one object at the end, its usage summed over the run's responses.
        (
            Arc::new(AntigravityHarness),
            NotReportedUntilEnd,
            &[],
            &[
                r#"{"conversation_id":"ses_a1","status":"SUCCESS","response":"Banner ready.","num_turns":3,"usage":{"input_tokens":190,"output_tokens":60}}"#,
            ],
            vec![CheckingOutput],
            None,
            None,
            Some((190, 60)),
        ),
        // Pi: each assistant message's usage, summed.
        (
            Arc::new(PiHarness),
            Reported,
            &[
                r#"{"type":"session","version":3,"id":"ses_p1","cwd":"/work"}"#,
                r#"{"type":"message_update","assistantMessageEvent":{"type":"thinking_end","content":"Look first."}}"#,
                r#"{"type":"message_end","message":{"role":"assistant","content":[],"usage":{"input":40,"output":6},"stopReason":"toolUse"}}"#,
                r#"{"type":"tool_execution_start","toolCallId":"k1","toolName":"read","args":{"path":"src/lib.rs"}}"#,
                r#"{"type":"tool_execution_end","toolCallId":"k1","toolName":"read","result":"ok","isError":false}"#,
                r#"{"type":"message_update","assistantMessageEvent":{"type":"text_delta","delta":"All good."}}"#,
            ],
            &[
                r#"{"type":"message_end","message":{"role":"assistant","content":[{"type":"text","text":"All good."}],"usage":{"input":10,"output":3},"stopReason":"stop"}}"#,
                r#"{"type":"agent_settled"}"#,
            ],
            vec![Thinking, tool("read"), Thinking, Writing, CheckingOutput],
            Some(r#"read {"path":"src/lib.rs"}"#),
            Some((40, 6)),
            Some((50, 9)),
        ),
        // Hermes: plain text, no usage at all.
        (
            Arc::new(HermesHarness),
            Unreported,
            &["Checking the invariants."],
            &["All invariants hold."],
            vec![Writing],
            None,
            None,
            None,
        ),
        // Codex: usage only with `turn.completed`; its session record counts in between.
        (
            Arc::new(CodexHarness),
            NotReportedUntilEnd,
            &[
                r#"{"type":"thread.started","thread_id":"thr_1"}"#,
                r#"{"type":"item.completed","item":{"id":"r1","type":"reasoning","text":"Run the tests."}}"#,
                r#"{"type":"item.started","item":{"id":"c1","type":"command_execution","command":"cargo test"}}"#,
                r#"{"type":"item.completed","item":{"id":"c1","type":"command_execution","command":"cargo test","aggregated_output":"ok","exit_code":0}}"#,
                r#"{"type":"item.completed","item":{"id":"m1","type":"agent_message","text":"Green."}}"#,
            ],
            &[
                r#"{"type":"turn.completed","usage":{"input_tokens":320,"cached_input_tokens":120,"output_tokens":90}}"#,
            ],
            vec![
                Thinking,
                tool("command_execution"),
                Thinking,
                Writing,
                CheckingOutput,
            ],
            Some("command_execution cargo test"),
            None,
            Some((200, 90)),
        ),
    ];
    assert_eq!(cases.len(), DefaultHarnessRegistry::default().all().len());

    for (backend, reporting, mid, end, states, last_action, interim, total) in cases {
        let label = backend.class_name();
        assert_eq!(backend.live_usage_reporting(), reporting, "{label}");
        let (mid_events, _) = read(backend.as_ref(), mid);
        // A class says `Reported` exactly when its stream counts tokens before the end.
        assert_eq!(
            folded(&mid_events),
            interim,
            "{label}: tokens before the end"
        );
        assert_eq!(interim.is_some(), reporting == Reported, "{label}");

        let all: Vec<&str> = mid.iter().chain(end).copied().collect();
        let (events, walked) = read(backend.as_ref(), &all);
        assert_eq!(walked, states, "{label}: states");
        let action = events.iter().filter_map(live_last_action).next_back();
        assert_eq!(action.as_deref(), last_action, "{label}: last action");
        assert_eq!(folded(&events), total, "{label}: tokens at the end");
    }
}

#[test]
fn codex_reads_only_the_session_count_out_of_its_record() {
    let locator = CodexHarness.session_record_locator("thr_9");
    assert_eq!(
        locator.map(|l| (l.search_dirs, l.file_name_suffix)),
        Some((
            vec![
                "$CODEX_HOME/sessions".to_owned(),
                "~/.codex/sessions".to_owned()
            ],
            "-thr_9.jsonl".to_owned()
        ))
    );
    let count = r#"{"timestamp":"2026-12-21T10:00:05Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":500,"cached_input_tokens":100,"output_tokens":50,"reasoning_output_tokens":20,"total_tokens":550},"last_token_usage":{"input_tokens":5,"output_tokens":1}},"rate_limits":null}}"#;
    assert_eq!(
        CodexHarness.parse_session_record_line(count),
        vec![HarnessStreamEvent::Usage {
            usage: TokenUsage {
                input_tokens: 400,
                output_tokens: 50,
            },
            scope: UsageScope::Total,
            model: None,
            cache_write_tokens: None,
            cached_input_tokens: Some(100),
            reasoning_tokens: Some(20),
            cost_usd: None,
            not_reported: None,
        }]
    );
    // A prompt that mentions the word, an answer, and a count line without numbers yield nothing.
    for line in [
        r#"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"what is \"token_count\"?"}]}}"#,
        r#"{"type":"event_msg","payload":{"type":"agent_message","message":"Done."}}"#,
        r#"{"type":"event_msg","payload":{"type":"token_count","info":null}}"#,
        "not json \"token_count\"",
    ] {
        assert_eq!(
            CodexHarness.parse_session_record_line(line),
            Vec::new(),
            "{line}"
        );
    }
}
