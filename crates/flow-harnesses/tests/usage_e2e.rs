#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! Run usage (FTR-USAGE) through the real adapter on the fake CLI
//! (`tests/fixtures/fake-cli-provider.mjs`): its stream folded the way the daemon folds it keeps
//! a count the CLI left out as `None`, reads cached tokens and agent turns, and a custom agent's
//! KPIs come through its result.

use std::{collections::BTreeMap, path::Path, time::Duration};

use flow_contracts::{
    HarnessAdapter, HarnessId, HarnessRegistry, HarnessRequest, LogStream, NodeId, RawLogChunk,
    ReportedTokens, RunId, StreamSource,
};
use flow_engine::custom_program::parse_custom_program_stdout;
use flow_harnesses::{
    DefaultHarnessRegistry, HeadlessHarnessAdapter, preview_invocation, runner::StreamSummary,
};
use tempfile::TempDir;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// Runs Claude Code's command line on the fake CLI with `env`; its stdout folded as the daemon
/// folds it, and the stdout itself.
async fn run(env: &[(&str, &str)]) -> Result<(StreamSummary, String), Box<dyn std::error::Error>> {
    let tmp = TempDir::new()?;
    let backend = (DefaultHarnessRegistry::default())
        .get(&HarnessId::new("ClaudeCode"))
        .ok_or("no Claude Code harness")?;
    let fake = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/fake-cli-provider.mjs")
        .canonicalize()?;
    let workdir = tmp.path().join("work");
    std::fs::create_dir_all(&workdir)?;
    let task = preview_invocation(None, None, String::new(), "Count it.".to_owned());
    let mut command_line = backend.build_invocation(&task);
    let mut args = vec![fake.to_string_lossy().into_owned(), "--provider".to_owned()];
    args.push(backend.binary_name().to_owned());
    args.append(&mut command_line.args);
    (command_line.program, command_line.args) = ("node".to_owned(), args);
    let set = &mut command_line.env.set;
    set.insert("FAKE_CLI_NO_DELIVERABLE".to_owned(), "1".to_owned());
    for (name, value) in env {
        set.insert((*name).to_owned(), (*value).to_owned());
    }
    let req = HarnessRequest {
        run_id: RunId::from("run-usage"),
        node_id: NodeId::from("usage-node"),
        iteration: 1,
        harness_id: Some(backend.harness_id()),
        command_line,
        output_globs: Vec::new(),
        workdir,
        scratch_dir: tmp.path().join("scratch"),
        log_file: tmp.path().join("logs/run.log"),
        inputs: BTreeMap::new(),
        tool_access: None,
    };
    let (log_tx, mut log_rx) = mpsc::channel::<RawLogChunk>(256);
    let adapter = HeadlessHarnessAdapter::default();
    let run = adapter.execute(req, log_tx, CancellationToken::new());
    let outcome = tokio::time::timeout(Duration::from_secs(15), run).await??;
    assert_eq!(outcome.exit_code, 0);
    let mut stdout = String::new();
    while let Ok(chunk) = log_rx.try_recv() {
        if chunk.stream == LogStream::Stdout {
            stdout.push_str(&String::from_utf8_lossy(&chunk.bytes));
        }
    }
    let mut summary = StreamSummary::default();
    for line in stdout.lines() {
        summary.fold_events(
            StreamSource::Stdout,
            backend.parse_stream_line(line, StreamSource::Stdout),
        );
    }
    Ok((summary, stdout))
}

#[tokio::test]
async fn reported_counts_stay_apart_from_counts_left_out() -> TestResult {
    let reported = |input, output, cached| ReportedTokens {
        input_tokens: input,
        output_tokens: output,
        cached_tokens: cached,
    };
    // Complete usage: both counts, no cache reads reported, and the agent turns of the result.
    let (full, _) = run(&[
        ("FAKE_CLI_TOKENS_IN", "120"),
        ("FAKE_CLI_TOKENS_OUT", "45"),
        ("FAKE_CLI_NUM_TURNS", "3"),
    ])
    .await?;
    assert_eq!(full.reported_tokens, reported(Some(120), Some(45), None));
    assert_eq!(full.agent_turns(), Some(3));
    // The input count left out stays "not reported"; a reported 0 output stays 0.
    let (missing, _) = run(&[("FAKE_CLI_TOKENS_IN", "none"), ("FAKE_CLI_TOKENS_OUT", "0")]).await?;
    assert_eq!(missing.reported_tokens, reported(None, Some(0), None));
    assert_eq!(missing.agent_turns(), None);
    // Cache reads (`cache_read_input_tokens`) are read apart from fresh input.
    let (cached, _) = run(&[
        ("FAKE_CLI_TOKENS_IN", "80"),
        ("FAKE_CLI_CACHED_TOKENS", "300"),
    ])
    .await?;
    assert_eq!(
        cached.reported_tokens,
        reported(Some(80), Some(45), Some(300))
    );
    Ok(())
}

#[tokio::test]
async fn a_custom_agents_kpis_come_through_its_result() -> TestResult {
    let tmp = TempDir::new()?;
    let fixture = tmp.path().join("custom.jsonl");
    std::fs::write(
        &fixture,
        r#"{"type":"result","summary":"done","kpis":{"coverage":{"value":98.5,"unit":"%"},"files":4}}"#,
    )?;
    let path = fixture.to_string_lossy().into_owned();
    let (summary, stdout) = run(&[("FAKE_CLI_STREAM_FIXTURE", &path)]).await?;
    let parsed = parse_custom_program_stdout(&stdout)?;
    let kpis: Vec<_> = parsed
        .kpis
        .iter()
        .map(|k| (k.label.as_str(), k.value, k.unit.as_deref()))
        .collect();
    assert_eq!(kpis, [("coverage", 98.5, Some("%")), ("files", 4.0, None)]);
    // Nothing reported a count: every one stays `None`, never 0.
    assert_eq!(summary.reported_tokens, ReportedTokens::default());
    Ok(())
}
