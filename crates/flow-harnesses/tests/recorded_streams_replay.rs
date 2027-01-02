#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! Replays the recorded CLI streams of `tests/fixtures/recordings/<harness id>/` (QUALITY-01)
//! through every registered harness: each line through `parse_stream_line`, and each case end to
//! end through `HeadlessHarnessAdapter` on the fake CLI's `--replay`. What a case must yield is in
//! its `<case>.expect.json`, written from the recording and the contracts, never from a parser.
//! A case whose `known` names a gap between the two is checked by the ignored test only.
//! No real CLI runs and nothing touches the network.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use flow_contracts::{
    CliHarnessBackend, HarnessAdapter, HarnessOutcome, HarnessRegistry, HarnessRequest,
    HarnessStreamEvent, LogStream, NodeId, QuotaStatus, RawLogChunk, RunId, StreamSource,
};
use flow_engine::flow_portability::collect_secret_pattern_hits;
use flow_harnesses::{
    AntigravityHarness, DefaultHarnessRegistry, HeadlessHarnessAdapter, preview_invocation,
};
use serde_json::Value;
use tempfile::TempDir;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

/// The cases every harness has, recorded or synthetic (acceptance 1).
const CASES: [&str; 6] = [
    "normal",
    "usage",
    "tool",
    "quota_warning",
    "quota_exhausted",
    "unknown",
];

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures")
}

struct Case {
    harness: Arc<dyn CliHarnessBackend>,
    name: &'static str,
    /// `<dir>/<case>`: the fake CLI's `--replay` argument.
    prefix: PathBuf,
    stdout: String,
    stderr: String,
    expect: Value,
}

impl Case {
    fn label(&self) -> String {
        format!("{}/{}", self.harness.harness_id().as_str(), self.name)
    }
}

/// Every case of every registered harness; `known` picks the cases with (true) or without
/// (false) a `known` gap.
fn cases(known: bool) -> TestResult<Vec<Case>> {
    let mut all = Vec::new();
    for harness in DefaultHarnessRegistry::default().all() {
        let dir = fixtures()
            .join("recordings")
            .join(harness.harness_id().as_str());
        for name in CASES {
            let prefix = dir.join(name);
            let read = |ext: &str| std::fs::read_to_string(format!("{}.{ext}", prefix.display()));
            let expect: Value = serde_json::from_str(&read("expect.json")?)?;
            if expect.get("known").is_some() == known {
                let (stdout, stderr) = (read("stdout")?, read("stderr").unwrap_or_default());
                all.push(Case {
                    harness: Arc::clone(&harness),
                    name,
                    prefix,
                    stdout,
                    stderr,
                    expect,
                });
            }
        }
    }
    Ok(all)
}

fn tag(event: &HarnessStreamEvent) -> String {
    let wire = serde_json::to_value(event).unwrap_or_default();
    wire["type"].as_str().unwrap_or_default().to_owned()
}

const fn quota_name(status: &QuotaStatus) -> &'static str {
    match status {
        QuotaStatus::Healthy => "healthy",
        QuotaStatus::Warning { .. } => "warning",
        QuotaStatus::Exhausted { .. } => "exhausted",
    }
}

/// What `case` failed to yield through `parse_stream_line`: each `events` entry ("a|b" means
/// either) must be among the tags its stdout and stderr lines parse into.
fn parse_failures(case: &Case) -> Vec<String> {
    let lines = (case.stdout.lines().map(|l| (l, StreamSource::Stdout)))
        .chain(case.stderr.lines().map(|l| (l, StreamSource::Stderr)));
    let tags: BTreeSet<String> = lines
        .flat_map(|(line, source)| case.harness.parse_stream_line(line, source))
        .map(|event| tag(&event))
        .collect();
    let wanted = case.expect["events"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    (wanted.iter().filter_map(Value::as_str))
        .filter(|want| !want.split('|').any(|one| tags.contains(one)))
        .map(|want| format!("{}: no {want} event, got {tags:?}", case.label()))
        .collect()
}

/// Runs the recording at `prefix` through the adapter on the fake CLI replaying it, with
/// `harness`'s own command line: the outcome and the stdout and stderr the run logged.
async fn replay(
    harness: &Arc<dyn CliHarnessBackend>,
    prefix: &Path,
    exit_code: i64,
) -> TestResult<(HarnessOutcome, String, String)> {
    let tmp = TempDir::new()?;
    let fake = fixtures().join("fake-cli-provider.mjs").canonicalize()?;
    let mut line = harness.build_invocation(&preview_invocation(
        None,
        None,
        String::new(),
        "Replay it.".to_owned(),
    ));
    let mut args = vec![
        fake.display().to_string(),
        "--provider".to_owned(),
        harness.binary_name().to_owned(),
    ];
    args.extend([
        "--replay".to_owned(),
        prefix.display().to_string(),
        format!("--exit-code={exit_code}"),
    ]);
    args.append(&mut line.args);
    (line.program, line.args) = ("node".to_owned(), args);
    let workdir = tmp.path().join("work");
    std::fs::create_dir_all(&workdir)?;
    let req = HarnessRequest {
        run_id: RunId::from("run-replay"),
        node_id: NodeId::from("replay-node"),
        iteration: 1,
        harness_id: Some(harness.harness_id()),
        command_line: line,
        output_globs: Vec::new(),
        workdir,
        scratch_dir: tmp.path().join("scratch"),
        log_file: tmp.path().join("logs/run.log"),
        inputs: BTreeMap::new(),
        tool_access: None,
    };
    let (log_tx, mut log_rx) = mpsc::channel::<RawLogChunk>(64);
    let logged = tokio::spawn(async move {
        let (mut out, mut err) = (Vec::new(), Vec::new());
        while let Some(chunk) = log_rx.recv().await {
            match chunk.stream {
                LogStream::Stdout => out.extend_from_slice(&chunk.bytes),
                LogStream::Stderr => err.extend_from_slice(&chunk.bytes),
                LogStream::System => {}
            }
        }
        (
            String::from_utf8_lossy(&out).into_owned(),
            String::from_utf8_lossy(&err).into_owned(),
        )
    });
    let adapter = HeadlessHarnessAdapter::default();
    let run = adapter.execute(req, log_tx, CancellationToken::new());
    // A bound against a hang only; nothing here is timed.
    let outcome = tokio::time::timeout(Duration::from_secs(120), run).await??;
    let (stdout, stderr) = logged.await?;
    Ok((outcome, stdout, stderr))
}

/// Runs `case` through the adapter on the fake CLI replaying it, with the class's own command
/// line, and names what the outcome or the logged streams got wrong.
async fn replay_failures(case: &Case) -> TestResult<Vec<String>> {
    let exit_code = case.expect["exit_code"].as_i64().unwrap_or_default();
    let (outcome, stdout, stderr) = replay(&case.harness, &case.prefix, exit_code).await?;
    let label = case.label();
    let mut failures = Vec::new();
    let mut check = |what: &str, got: String, want: String| {
        if got != want {
            failures.push(format!("{label}: {what} {got:?}, expected {want:?}"));
        }
    };
    check(
        "exit code",
        outcome.exit_code.to_string(),
        exit_code.to_string(),
    );
    check(
        "quota",
        quota_name(&outcome.quota_status).to_owned(),
        case.expect["quota"].as_str().unwrap_or_default().to_owned(),
    );
    for (field, got) in [
        ("input_tokens", outcome.token_usage.input_tokens),
        ("output_tokens", outcome.token_usage.output_tokens),
    ] {
        if let Some(want) = case.expect[field].as_u64() {
            check(field, got.to_string(), want.to_string());
        }
    }
    check("logged stdout", stdout, case.stdout.clone());
    check("logged stderr", stderr, case.stderr.clone());
    Ok(failures)
}

/// An e-mail address: a name, `@`, and a domain with a dot.
fn has_email(text: &str) -> bool {
    let named = |c: char| c.is_ascii_alphanumeric() || "._%+-".contains(c);
    text.match_indices('@').any(|(at, _)| {
        let (before, after) = (&text[..at], &text[at + 1..]);
        let domain: String = after
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || ".-".contains(*c))
            .collect();
        before.chars().next_back().is_some_and(named)
            && domain.rsplit_once('.').is_some_and(|(host, tld)| {
                !host.is_empty() && tld.len() >= 2 && tld.chars().all(|c| c.is_ascii_alphabetic())
            })
    })
}

#[test]
fn every_harness_has_sanitized_recordings_of_every_case() -> TestResult {
    let registry = DefaultHarnessRegistry::default();
    assert!(!registry.all().is_empty());
    for harness in registry.all() {
        let dir = fixtures()
            .join("recordings")
            .join(harness.harness_id().as_str());
        for name in CASES {
            for ext in ["stdout", "expect.json"] {
                let file = dir.join(format!("{name}.{ext}"));
                assert!(file.is_file(), "missing {}", file.display());
            }
        }
        for entry in std::fs::read_dir(&dir)? {
            let path = entry?.path();
            let text = std::fs::read_to_string(&path)?;
            let shown = path.display();
            assert_eq!(
                collect_secret_pattern_hits(&text),
                Vec::<String>::new(),
                "{shown}"
            );
            for home in ["/Users/", "/home/", "C:\\Users", "\\Users\\"] {
                assert!(
                    !text.contains(home),
                    "{shown} holds a machine path ({home})"
                );
            }
            assert!(!has_email(&text), "{shown} holds an e-mail address");
        }
    }
    Ok(())
}

#[test]
fn every_recorded_line_parses_into_the_events_its_case_expects() -> TestResult {
    let failures: Vec<String> = cases(false)?.iter().flat_map(parse_failures).collect();
    assert!(failures.is_empty(), "{failures:#?}");
    Ok(())
}

#[tokio::test]
async fn every_case_replays_end_to_end_through_the_headless_adapter() -> TestResult {
    let mut failures = Vec::new();
    for case in cases(false)? {
        failures.extend(replay_failures(&case).await?);
    }
    assert!(failures.is_empty(), "{failures:#?}");
    Ok(())
}

#[tokio::test]
#[ignore = "KNOWN: Antigravity tool step_updates yield no ToolCall or ToolResult (recordings/Antigravity/tool.expect.json)"]
async fn known_gaps_still_fail_against_the_spec() -> TestResult {
    let mut failures = Vec::new();
    for case in cases(true)? {
        failures.extend(parse_failures(&case));
        failures.extend(replay_failures(&case).await?);
    }
    assert!(failures.is_empty(), "{failures:#?}");
    Ok(())
}

/// Bug 45 end to end: an Antigravity run of several messages hands in its last one only, while
/// its log keeps every line as agy printed it, the progress notes too.
#[tokio::test]
async fn an_antigravity_run_of_several_messages_hands_in_its_last_one() -> TestResult {
    let recorded = std::fs::read_to_string(fixtures().join("subagents/agy-messages.stdout.jsonl"))?;
    let tmp = TempDir::new()?;
    let prefix = tmp.path().join("messages");
    std::fs::write(tmp.path().join("messages.stdout"), &recorded)?;
    let harness: Arc<dyn CliHarnessBackend> = Arc::new(AntigravityHarness);
    let (outcome, stdout, _) = replay(&harness, &prefix, 0).await?;
    assert_eq!(outcome.exit_code, 0);
    let answer = outcome.stdout_text.as_str();
    assert!(
        answer.starts_with("Both files have been created"),
        "{answer}"
    );
    assert!(
        answer.ends_with("(file:///scratch/agy-messages/colors.json)\n"),
        "{answer}"
    );
    assert!(!answer.contains("Waiting for both to finish"), "{answer}");
    assert_eq!(stdout, recorded);
    let response = (outcome.stdout_json.as_ref()).and_then(|v| v["response"].as_str());
    assert!(
        response.is_some_and(|r| r.contains("Waiting for both to finish") && r.ends_with(answer))
    );
    Ok(())
}
