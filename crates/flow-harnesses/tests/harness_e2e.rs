#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use flow_contracts::{
    ContractError, FlowValue, HarnessAdapter, HarnessRequest, LogStream, NodeId, PortId,
    QuotaStatus, RawLogChunk, RunId, TokenUsage,
};
use flow_harnesses::{
    CoalescedLogFrame, HeadlessHarnessAdapter, LOG_COALESCE_INTERVAL_MS, is_process_alive,
    spawn_log_coalescer,
};
use serde_json::json;
use tempfile::TempDir;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

fn fake_harness_bin() -> PathBuf {
    let script = if cfg!(windows) {
        "fake-harness.cmd"
    } else {
        "fake-harness"
    };
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .join(script)
}

fn base_request(
    workdir: &Path,
    scratch_dir: &Path,
    log_file: &Path,
    iteration: u32,
    args_template: Vec<String>,
) -> HarnessRequest {
    HarnessRequest {
        run_id: RunId::from("run-e2e"),
        node_id: NodeId::from("harness-node"),
        iteration,
        cli_bin: fake_harness_bin().to_string_lossy().into_owned(),
        args_template,
        prompt_template: "Execute step {{iteration}} for {{node_id}}".to_owned(),
        output_globs: Vec::new(),
        workdir: workdir.to_path_buf(),
        scratch_dir: scratch_dir.to_path_buf(),
        log_file: log_file.to_path_buf(),
        inputs: BTreeMap::new(),
        env_overrides: BTreeMap::new(),
    }
}

#[tokio::test]
async fn e2e_edits_file_captures_globs_tokens_result_json_and_logs()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = TempDir::new()?;
    let workdir = tmp.path().join("workdir");
    let scratch_dir = tmp.path().join("scratch");
    let log_file = tmp.path().join("logs").join("node.log");
    tokio::fs::create_dir_all(&workdir).await?;

    let mut req = base_request(
        &workdir,
        &scratch_dir,
        &log_file,
        1,
        vec![
            "--prompt".to_owned(),
            "{{prompt}}".to_owned(),
            "--edit".to_owned(),
            "src/generated.txt".to_owned(),
            "--write-artifact".to_owned(),
            "artifacts/report.md".to_owned(),
            "--artifact-content".to_owned(),
            "# Report\nOK\n".to_owned(),
            "--write-artifact".to_owned(),
            "artifacts/nested/summary.txt".to_owned(),
            "--tokens-in".to_owned(),
            "210".to_owned(),
            "--tokens-out".to_owned(),
            "90".to_owned(),
            "--result-json".to_owned(),
            r#"{"status":"ok","score":98}"#.to_owned(),
        ],
    );
    req.inputs
        .insert(PortId::from("goal"), FlowValue::Text("Ship B3".to_owned()));
    req.prompt_template = "Goal: {{goal}} (iter {{iteration}})".to_owned();
    req.output_globs = vec![
        "artifacts/**/*".to_owned(),
        "artifacts/report.md".to_owned(), // duplicate pattern to verify deduplication
    ];

    let (log_tx, mut log_rx) = mpsc::channel::<RawLogChunk>(64);
    let adapter = HeadlessHarnessAdapter::default();

    let outcome = adapter
        .execute(req, log_tx, CancellationToken::new())
        .await?;

    assert_eq!(outcome.exit_code, 0);
    assert_eq!(
        outcome.token_usage,
        TokenUsage {
            input_tokens: 210,
            output_tokens: 90,
        }
    );
    assert_eq!(outcome.quota_status, QuotaStatus::Healthy);
    assert_eq!(
        outcome.stdout_json,
        Some(json!({ "status": "ok", "score": 98 }))
    );
    assert!(outcome.stdout_text.contains("Goal: Ship B3 (iter 1)"));

    let edited_contents = tokio::fs::read_to_string(workdir.join("src/generated.txt")).await?;
    assert!(edited_contents.contains("harness-node"));
    assert!(edited_contents.contains("iteration 1"));
    assert!(scratch_dir.is_dir(), "scratch_dir should be created by adapter");

    let expected_files = vec![
        workdir.join("artifacts/nested/summary.txt"),
        workdir.join("artifacts/report.md"),
    ];
    assert_eq!(outcome.captured_files, expected_files);

    let log_disk = tokio::fs::read_to_string(&log_file).await?;
    assert!(log_disk.contains("Goal: Ship B3 (iter 1)"));
    assert!(log_disk.contains(r#""input_tokens":210"#));

    let mut streamed_bytes = Vec::new();
    while let Some(chunk) = log_rx.recv().await {
        streamed_bytes.extend_from_slice(&chunk.bytes);
    }
    let streamed_text = String::from_utf8_lossy(&streamed_bytes);
    assert!(streamed_text.contains("Goal: Ship B3 (iter 1)"));

    Ok(())
}

#[tokio::test]
async fn e2e_quota_exhaustion_triggers_on_iteration_three()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = TempDir::new()?;
    let workdir = tmp.path().join("workdir");
    let scratch_dir = tmp.path().join("scratch");
    let log_file = tmp.path().join("logs").join("quota.log");
    tokio::fs::create_dir_all(&workdir).await?;

    let adapter = HeadlessHarnessAdapter::default();

    // Iteration 2: quota warning + tests_passed=true (not yet exhausted)
    let req_iter2 = base_request(
        &workdir,
        &scratch_dir,
        &log_file,
        2,
        vec![
            "--tokens-in".to_owned(),
            "40".to_owned(),
            "--tokens-out".to_owned(),
            "20".to_owned(),
            "--pass-on-iteration".to_owned(),
            "2".to_owned(),
            "--quota-warning-on-iteration".to_owned(),
            "2".to_owned(),
            "--quota-exhausted-on-iteration".to_owned(),
            "3".to_owned(),
        ],
    );
    let (log_tx2, _log_rx2) = mpsc::channel::<RawLogChunk>(32);
    let outcome2 = adapter
        .execute(req_iter2, log_tx2, CancellationToken::new())
        .await?;
    assert_eq!(outcome2.exit_code, 0);
    assert_eq!(
        outcome2.quota_status,
        QuotaStatus::Warning {
            message: "Approaching subscription quota".to_owned(),
        }
    );
    assert_eq!(
        outcome2.stdout_json,
        Some(json!({ "tests_passed": true, "iteration": 2 }))
    );

    // Iteration 3: quota exhausted (both structured JSON stdout and HTTP 429 stderr)
    let req_iter3 = base_request(
        &workdir,
        &scratch_dir,
        &log_file,
        3,
        vec![
            "--tokens-in".to_owned(),
            "50".to_owned(),
            "--tokens-out".to_owned(),
            "10".to_owned(),
            "--quota-exhausted-on-iteration".to_owned(),
            "3".to_owned(),
        ],
    );
    let (log_tx3, _log_rx3) = mpsc::channel::<RawLogChunk>(32);
    let outcome3 = adapter
        .execute(req_iter3, log_tx3, CancellationToken::new())
        .await?;

    assert_ne!(outcome3.exit_code, 0);
    assert_eq!(
        outcome3.token_usage,
        TokenUsage {
            input_tokens: 50,
            output_tokens: 10,
        }
    );
    assert_eq!(
        outcome3.quota_status,
        QuotaStatus::Exhausted {
            provider: "fake-cli".to_owned(),
            reset_unix_ms: Some(1_799_999_999_000),
        }
    );

    let log_disk = tokio::fs::read_to_string(&log_file).await?;
    assert!(log_disk.contains("HTTP 429: subscription quota exhausted"));

    Ok(())
}

#[tokio::test]
async fn e2e_log_burst_coalesces_without_data_loss() -> Result<(), Box<dyn std::error::Error>> {
    let tmp = TempDir::new()?;
    let workdir = tmp.path().join("workdir");
    let scratch_dir = tmp.path().join("scratch");
    let log_file = tmp.path().join("logs").join("burst.log");
    tokio::fs::create_dir_all(&workdir).await?;

    let req = base_request(
        &workdir,
        &scratch_dir,
        &log_file,
        1,
        vec!["--log-burst".to_owned(), "100".to_owned()],
    );

    let (raw_tx, raw_rx) = mpsc::channel::<RawLogChunk>(256);
    let (frame_tx, mut frame_rx) = mpsc::channel::<CoalescedLogFrame>(64);
    let coalescer_handle = spawn_log_coalescer(raw_rx, frame_tx, LOG_COALESCE_INTERVAL_MS);

    let adapter = HeadlessHarnessAdapter::default();
    let outcome = adapter
        .execute(req, raw_tx, CancellationToken::new())
        .await?;
    assert_eq!(outcome.exit_code, 0);

    let mut stdout_combined = String::new();
    let mut stderr_combined = String::new();
    let mut frame_count = 0_usize;
    while let Some(frame) = frame_rx.recv().await {
        frame_count += 1;
        match frame.stream {
            LogStream::Stdout => stdout_combined.push_str(&frame.text),
            LogStream::Stderr => stderr_combined.push_str(&frame.text),
            LogStream::System => {}
        }
    }
    coalescer_handle.await?;

    assert!(frame_count > 0 && frame_count <= 8);
    assert_eq!(stdout_combined.lines().count(), 50);
    assert_eq!(stderr_combined.lines().count(), 50);
    assert!(stdout_combined.contains("[burst] stdout line 0"));
    assert!(stdout_combined.contains("[burst] stdout line 98"));
    assert!(stderr_combined.contains("[burst] stderr line 1"));
    assert!(stderr_combined.contains("[burst] stderr line 99"));

    Ok(())
}

async fn wait_for_pid_file(pid_file: &Path, timeout: Duration) -> Result<u32, String> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Ok(content) = tokio::fs::read_to_string(pid_file).await {
            let trimmed = content.trim();
            if let Ok(pid) = trimmed.parse::<u32>()
                && pid > 0
            {
                return Ok(pid);
            }
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "timed out waiting for valid grandchild PID in {}",
                pid_file.display()
            ));
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn e2e_cancellation_terminates_child_and_grandchild_with_zero_orphans()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = TempDir::new()?;
    let workdir = tmp.path().join("workdir");
    let scratch_dir = tmp.path().join("scratch");
    let log_file = tmp.path().join("logs").join("cancel.log");
    let pid_file = tmp.path().join("gc.pid");
    tokio::fs::create_dir_all(&workdir).await?;

    let req = base_request(
        &workdir,
        &scratch_dir,
        &log_file,
        1,
        vec![
            "--spawn-grandchild-sleep".to_owned(),
            "30000".to_owned(),
            "--pid-file".to_owned(),
            pid_file.to_string_lossy().into_owned(),
        ],
    );

    let (log_tx, _log_rx) = mpsc::channel::<RawLogChunk>(64);
    let cancel = CancellationToken::new();
    let cancel_for_exec = cancel.clone();
    let adapter = HeadlessHarnessAdapter::default();

    let exec_handle =
        tokio::spawn(async move { adapter.execute(req, log_tx, cancel_for_exec).await });

    let gc_pid = wait_for_pid_file(&pid_file, Duration::from_secs(5))
        .await
        .map_err(std::io::Error::other)?;
    assert!(
        is_process_alive(gc_pid),
        "grandchild pid {gc_pid} should be alive prior to cancellation"
    );

    let cancel_started = Instant::now();
    cancel.cancel();

    let result = exec_handle.await?;
    let cancel_elapsed = cancel_started.elapsed();

    assert!(
        matches!(result, Err(ContractError::Cancelled)),
        "expected ContractError::Cancelled, got {result:?}"
    );
    assert!(
        cancel_elapsed < Duration::from_millis(2_000),
        "expected cancellation cleanup within 2000 ms, took {cancel_elapsed:?}"
    );
    assert!(
        !is_process_alive(gc_pid),
        "grandchild pid {gc_pid} must be dead after cancellation (zero orphans)"
    );

    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn e2e_cancellation_escalates_to_sigkill_when_sigterm_is_ignored()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = TempDir::new()?;
    let workdir = tmp.path().join("workdir");
    let scratch_dir = tmp.path().join("scratch");
    let log_file = tmp.path().join("logs").join("cancel-sigkill.log");
    let pid_file = tmp.path().join("gc-stubborn.pid");
    tokio::fs::create_dir_all(&workdir).await?;

    let req = base_request(
        &workdir,
        &scratch_dir,
        &log_file,
        1,
        vec![
            "--ignore-sigterm".to_owned(),
            "--spawn-grandchild-sleep".to_owned(),
            "30000".to_owned(),
            "--pid-file".to_owned(),
            pid_file.to_string_lossy().into_owned(),
        ],
    );

    let (log_tx, _log_rx) = mpsc::channel::<RawLogChunk>(64);
    let cancel = CancellationToken::new();
    let cancel_for_exec = cancel.clone();
    // Short grace period to keep test fast while still verifying SIGTERM -> SIGKILL escalation.
    let adapter = HeadlessHarnessAdapter::new(200);

    let exec_handle =
        tokio::spawn(async move { adapter.execute(req, log_tx, cancel_for_exec).await });

    let gc_pid = wait_for_pid_file(&pid_file, Duration::from_secs(5))
        .await
        .map_err(std::io::Error::other)?;
    assert!(is_process_alive(gc_pid));

    let cancel_started = Instant::now();
    cancel.cancel();

    let result = exec_handle.await?;
    let cancel_elapsed = cancel_started.elapsed();

    assert!(matches!(result, Err(ContractError::Cancelled)));
    assert!(
        cancel_elapsed >= Duration::from_millis(180) && cancel_elapsed < Duration::from_millis(1_500),
        "expected SIGKILL escalation shortly after 200 ms grace period, took {cancel_elapsed:?}"
    );
    assert!(
        !is_process_alive(gc_pid),
        "stubborn grandchild pid {gc_pid} must be killed by SIGKILL escalation"
    );

    Ok(())
}
