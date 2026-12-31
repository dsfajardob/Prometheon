#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use flow_contracts::{
    CliHarnessBackend, ContractError, EffortId, EnvChanges, FlowValue, HarnessAdapter,
    HarnessCapabilities, HarnessCommandLine, HarnessDescriptor, HarnessId, HarnessRegistry,
    HarnessRequest, LogStream, NodeId, PortId, QuotaStatus, RawLogChunk, RunId, RunTicket,
    ScratchFile, TokenUsage, ToolWiring, traits::ToolAccess,
};
use flow_harnesses::{
    CoalescedLogFrame, DEFAULT_GRACE_PERIOD_MS, DefaultHarnessRegistry, HeadlessHarnessAdapter,
    LOG_COALESCE_INTERVAL_MS, is_process_alive, preview_invocation, spawn_log_coalescer,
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
    args: Vec<String>,
) -> HarnessRequest {
    HarnessRequest {
        run_id: RunId::from("run-e2e"),
        node_id: NodeId::from("harness-node"),
        iteration,
        harness_id: None,
        command_line: HarnessCommandLine {
            program: fake_harness_bin().to_string_lossy().into_owned(),
            args,
            ..HarnessCommandLine::default()
        },
        output_globs: Vec::new(),
        workdir: workdir.to_path_buf(),
        scratch_dir: scratch_dir.to_path_buf(),
        log_file: log_file.to_path_buf(),
        inputs: BTreeMap::new(),
        tool_access: None,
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
            "Goal: Ship B3 (iter 1)".to_owned(),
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
    assert!(
        scratch_dir.is_dir(),
        "scratch_dir should be created by adapter"
    );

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
async fn e2e_quota_exhaustion_triggers_on_iteration_three() -> Result<(), Box<dyn std::error::Error>>
{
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

/// Runs a 100-line burst (50 on stdout, 50 on stderr) through the adapter and the coalescer:
/// the frame count and what the frames held on each stream.
async fn burst_frames() -> Result<(usize, String, String), Box<dyn std::error::Error>> {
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
    Ok((frame_count, stdout_combined, stderr_combined))
}

#[tokio::test]
async fn e2e_log_burst_coalesces_without_data_loss() -> Result<(), Box<dyn std::error::Error>> {
    let (frame_count, stdout_combined, stderr_combined) = burst_frames().await?;
    // Never more frames than lines; how few depends on the machine's load (see the timing test).
    assert!(frame_count > 0 && frame_count <= 100);
    assert_eq!(stdout_combined.lines().count(), 50);
    assert_eq!(stderr_combined.lines().count(), 50);
    assert!(stdout_combined.contains("[burst] stdout line 0"));
    assert!(stdout_combined.contains("[burst] stdout line 98"));
    assert!(stderr_combined.contains("[burst] stderr line 1"));
    assert!(stderr_combined.contains("[burst] stderr line 99"));

    Ok(())
}

#[tokio::test]
#[ignore = "timing: coalescing into few frames depends on machine load; run with --ignored on an idle machine"]
async fn timing_log_burst_coalesces_into_few_frames() -> Result<(), Box<dyn std::error::Error>> {
    let (frame_count, _, _) = burst_frames().await?;
    assert!(frame_count > 0 && frame_count <= 8, "{frame_count} frames");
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

/// Starts the fake harness with a grandchild that sleeps 30 s (`extra` flags first), cancels the
/// run once the grandchild is up, and checks the run ends cancelled with the whole tree dead.
/// Returns how long the cancellation took; only the timing tests bound it from above.
async fn cancel_tree(
    extra: &[&str],
    grace_period_ms: u64,
) -> Result<Duration, Box<dyn std::error::Error>> {
    let tmp = TempDir::new()?;
    let workdir = tmp.path().join("workdir");
    let scratch_dir = tmp.path().join("scratch");
    let log_file = tmp.path().join("logs").join("cancel.log");
    let pid_file = tmp.path().join("gc.pid");
    tokio::fs::create_dir_all(&workdir).await?;

    let mut args: Vec<String> = extra.iter().map(|a| (*a).to_owned()).collect();
    args.extend([
        "--spawn-grandchild-sleep".to_owned(),
        "30000".to_owned(),
        "--pid-file".to_owned(),
        pid_file.to_string_lossy().into_owned(),
    ]);
    let req = base_request(&workdir, &scratch_dir, &log_file, 1, args);

    let (log_tx, _log_rx) = mpsc::channel::<RawLogChunk>(64);
    let cancel = CancellationToken::new();
    let cancel_for_exec = cancel.clone();
    let adapter = HeadlessHarnessAdapter::new(grace_period_ms);

    let exec_handle =
        tokio::spawn(async move { adapter.execute(req, log_tx, cancel_for_exec).await });

    let gc_pid = wait_for_pid_file(&pid_file, Duration::from_secs(30))
        .await
        .map_err(std::io::Error::other)?;
    assert!(
        is_process_alive(gc_pid),
        "grandchild pid {gc_pid} should be alive prior to cancellation"
    );

    let cancel_started = Instant::now();
    cancel.cancel();

    let result = tokio::time::timeout(Duration::from_secs(60), exec_handle).await??;
    let cancel_elapsed = cancel_started.elapsed();

    assert!(
        matches!(result, Err(ContractError::Cancelled)),
        "expected ContractError::Cancelled, got {result:?}"
    );
    assert!(
        !is_process_alive(gc_pid),
        "grandchild pid {gc_pid} must be dead after cancellation (zero orphans)"
    );
    Ok(cancel_elapsed)
}

#[tokio::test]
async fn e2e_cancellation_terminates_child_and_grandchild_with_zero_orphans()
-> Result<(), Box<dyn std::error::Error>> {
    cancel_tree(&[], DEFAULT_GRACE_PERIOD_MS).await?;
    Ok(())
}

#[tokio::test]
#[ignore = "timing: the 2 s cleanup bound depends on machine load; run with --ignored on an idle machine"]
async fn timing_cancellation_cleans_up_within_two_seconds() -> Result<(), Box<dyn std::error::Error>>
{
    let elapsed = cancel_tree(&[], DEFAULT_GRACE_PERIOD_MS).await?;
    assert!(
        elapsed < Duration::from_millis(2_000),
        "expected cancellation cleanup within 2000 ms, took {elapsed:?}"
    );
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn e2e_cancellation_escalates_to_sigkill_when_sigterm_is_ignored()
-> Result<(), Box<dyn std::error::Error>> {
    // Short grace period to keep test fast while still verifying SIGTERM -> SIGKILL escalation.
    // A loaded machine only makes it later, so the lower bound holds anywhere.
    let elapsed = cancel_tree(&["--ignore-sigterm"], 200).await?;
    assert!(
        elapsed >= Duration::from_millis(180),
        "the stubborn tree was killed before the 200 ms grace period ended: {elapsed:?}"
    );
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
#[ignore = "timing: the escalation's upper bound depends on machine load; run with --ignored on an idle machine"]
async fn timing_sigkill_escalation_follows_the_grace_period_closely()
-> Result<(), Box<dyn std::error::Error>> {
    let elapsed = cancel_tree(&["--ignore-sigterm"], 200).await?;
    assert!(
        elapsed < Duration::from_millis(1_500),
        "expected SIGKILL escalation shortly after 200 ms grace period, took {elapsed:?}"
    );
    Ok(())
}

struct TestCleanEnvHarness;

impl CliHarnessBackend for TestCleanEnvHarness {
    fn harness_id(&self) -> HarnessId {
        HarnessId::new("TestCli")
    }
    fn class_name(&self) -> &'static str {
        "TestCleanEnvHarness"
    }
    fn display_name(&self) -> &'static str {
        "Test CLI"
    }
    fn binary_name(&self) -> &'static str {
        "test-cli"
    }
    fn capabilities(&self) -> Vec<String> {
        Vec::new()
    }
    fn build_agent_invocation_args(
        &self,
        _model: &str,
        _effort: Option<EffortId>,
        _sys: &str,
        _main: &str,
        _caps: &[String],
    ) -> Vec<String> {
        Vec::new()
    }
    fn clean_run_env(&self) -> EnvChanges {
        EnvChanges {
            set: BTreeMap::from([
                ("PROMETHEON_CLEAN_KEEP".to_owned(), "kept".to_owned()),
                ("PROMETHEON_TO_REMOVE".to_owned(), "from_clean".to_owned()),
                ("PROMETHEON_ENV_ORDER".to_owned(), "from_clean".to_owned()),
            ]),
            remove: vec!["PROMETHEON_CLEAN_KEEP".to_owned()],
            inherit_only: None,
        }
    }
}

struct TestCleanEnvRegistry(Arc<dyn CliHarnessBackend>);

impl HarnessRegistry for TestCleanEnvRegistry {
    fn get(&self, id: &HarnessId) -> Option<Arc<dyn CliHarnessBackend>> {
        (id.as_str() == "TestCli").then(|| Arc::clone(&self.0))
    }
    fn all(&self) -> Vec<Arc<dyn CliHarnessBackend>> {
        vec![Arc::clone(&self.0)]
    }
    fn descriptor(&self, id: &HarnessId) -> Option<HarnessDescriptor> {
        (id.as_str() == "TestCli").then(|| HarnessDescriptor {
            multi_agent: None,
            harness_id: HarnessId::new("TestCli"),
            harness_class: "TestCleanEnvHarness".to_owned(),
            display_name: "Test CLI".to_owned(),
            binary_name: "test-cli".to_owned(),
            capabilities: HarnessCapabilities::default(),
            commands: Vec::new(),
            models: Vec::new(),
            default_model: None,
            install_hint: None,
            checked_versions: None,
            polling_tools: Vec::new(),
        })
    }
}

fn collect_files_recursively(dir: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            collect_files_recursively(&path, out)?;
        } else {
            out.push(path);
        }
    }
    Ok(())
}

#[tokio::test]
async fn e2e_runs_command_line_with_tool_access_and_never_leaks_ticket()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = TempDir::new()?;
    let run_dir = tmp.path().join("run");
    let (workdir, scratch_dir, log_file) = (
        run_dir.join("workdir"),
        run_dir.join("scratch"),
        run_dir.join("logs/node.log"),
    );
    let (bin_dir, tool_dir) = (tmp.path().join("bin"), tmp.path().join("tools"));
    for dir in [&workdir, &bin_dir, &tool_dir] {
        std::fs::create_dir_all(dir)?;
    }

    let probe_mjs = bin_dir.join("probe.mjs");
    std::fs::write(
        &probe_mjs,
        "import { execFileSync } from 'node:child_process';\n\
         import fs from 'node:fs';\n\
         import path from 'node:path';\n\
         const t = process.env.PROMETHEON_RUN_TICKET ?? '';\n\
         let h = 0x811c9dc5;\n\
         for (const b of Buffer.from(t)) { h ^= b; h = Math.imul(h, 0x01000193) >>> 0; }\n\
         const stdin = fs.readFileSync(0, 'utf8');\n\
         const staged = fs.readFileSync(path.join(process.env.TMPDIR, 'cfg/mcp.json'), 'utf8');\n\
         const helper = process.platform === 'win32' ? 'prometheon-tool-probe.cmd' : 'prometheon-tool-probe';\n\
         const toolOut = execFileSync(helper, { encoding: 'utf8', shell: process.platform === 'win32' }).trim();\n\
         const inherited = Boolean(process.env.HOME || process.env.USERPROFILE);\n\
         const msg = `len=${t.length}|fnv=${h}|inh=${inherited}|keep=${process.env.PROMETHEON_CLEAN_KEEP ?? ''}|rm=${process.env.PROMETHEON_TO_REMOVE ?? 'gone'}|ord=${process.env.PROMETHEON_ENV_ORDER ?? ''}|url=${process.env.PROMETHEON_TOOL_URL ?? ''}|tool=${toolOut}|staged=${staged}|stdin=${stdin}`;\n\
         fs.writeFileSync('out.txt', `${msg}\\n`);\n\
         console.log(msg);\n",
    )?;

    let cli_shim = if cfg!(windows) {
        std::fs::write(
            tool_dir.join("prometheon-tool-probe.cmd"),
            "@echo tool-path-ok\r\n",
        )?;
        let shim = bin_dir.join("test-cli.cmd");
        std::fs::write(&shim, format!("@node \"{}\" %*\r\n", probe_mjs.display()))?;
        shim
    } else {
        let helper = tool_dir.join("prometheon-tool-probe");
        std::fs::write(&helper, "#!/usr/bin/env sh\nprintf 'tool-path-ok\\n'\n")?;
        let shim = bin_dir.join("test-cli");
        std::fs::write(
            &shim,
            format!(
                "#!/usr/bin/env sh\nexec node '{}' \"$@\"\n",
                probe_mjs.display()
            ),
        )?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o755))?;
            std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755))?;
        }
        shim
    };

    let secret_ticket = "tkt_fnd16_secret_canary_8b71d4e92a3c";
    let expected_fnv = secret_ticket.bytes().fold(0x811c_9dc5_u32, |h, b| {
        (h ^ u32::from(b)).wrapping_mul(0x0100_0193)
    });

    let mut req = base_request(&workdir, &scratch_dir, &log_file, 1, Vec::new());
    req.command_line = HarnessCommandLine {
        program: cli_shim.to_string_lossy().into_owned(),
        args: Vec::new(),
        env: EnvChanges {
            set: BTreeMap::from([("PROMETHEON_ENV_ORDER".to_owned(), "from_cmd".to_owned())]),
            remove: vec!["PROMETHEON_TO_REMOVE".to_owned()],
            inherit_only: None,
        },
        scratch_files: vec![ScratchFile {
            relative_path: "cfg/mcp.json".to_owned(),
            contents: "{\"server\":\"local\"}".to_owned(),
        }],
        stdin: Some("hello-from-stdin".to_owned()),
    };
    req.tool_access = Some(ToolAccess {
        wiring: ToolWiring {
            ticket_var: "PROMETHEON_RUN_TICKET".to_owned(),
            env: EnvChanges {
                set: BTreeMap::from([(
                    "PROMETHEON_TOOL_URL".to_owned(),
                    "http://127.0.0.1:49152".to_owned(),
                )]),
                remove: Vec::new(),
                inherit_only: None,
            },
            path_prepend: vec![tool_dir],
            ..ToolWiring::default()
        },
        ticket: RunTicket::new(secret_ticket),
    });
    assert!(!format!("{req:?}").contains(secret_ticket));

    let (log_tx, mut log_rx) = mpsc::channel::<RawLogChunk>(64);
    let registry = Arc::new(TestCleanEnvRegistry(Arc::new(TestCleanEnvHarness)));
    let outcome = HeadlessHarnessAdapter::with_registry(registry)
        .execute(req, log_tx, CancellationToken::new())
        .await?;

    assert_eq!(outcome.exit_code, 0);
    let expected_summary = format!(
        "len={}|fnv={expected_fnv}|inh=true|keep=kept|rm=gone|ord=from_cmd|url=http://127.0.0.1:49152|tool=tool-path-ok|staged={{\"server\":\"local\"}}|stdin=hello-from-stdin",
        secret_ticket.len()
    );
    assert_eq!(outcome.stdout_text.trim(), expected_summary);
    assert!(!format!("{outcome:?}").contains(secret_ticket));

    let mut streamed = Vec::new();
    while let Some(chunk) = log_rx.recv().await {
        streamed.extend_from_slice(&chunk.bytes);
    }
    assert!(!String::from_utf8_lossy(&streamed).contains(secret_ticket));

    let mut run_files = Vec::new();
    collect_files_recursively(&run_dir, &mut run_files)?;
    assert!(run_files.len() >= 3);
    for file in run_files {
        let bytes = std::fs::read(&file)?;
        assert!(
            !String::from_utf8_lossy(&bytes).contains(secret_ticket),
            "ticket leaked into {}",
            file.display()
        );
    }
    Ok(())
}

#[tokio::test]
async fn e2e_dash_prefixed_prompt_arrives_as_prompt_across_harnesses()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = TempDir::new()?;
    let fake_cli = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/fake-cli-provider.mjs")
        .canonicalize()?
        .to_string_lossy()
        .into_owned();

    // `--quota-exhausted` is a real flag of fake-cli-provider.mjs: if parsed as an option
    // instead of the prompt, the run fails with exit code 1 and omits the prompt from the deliverable.
    let prompt = "--quota-exhausted";
    let adapter = HeadlessHarnessAdapter::default();

    for backend in DefaultHarnessRegistry::default().all() {
        let label = backend.harness_id();
        let workdir = tmp.path().join(format!("work-{}", label.as_str()));
        std::fs::create_dir_all(&workdir)?;

        let mut command_line = backend.build_invocation(&preview_invocation(
            None,
            None,
            String::new(),
            prompt.to_owned(),
        ));
        let mut args = vec![
            fake_cli.clone(),
            "--provider".to_owned(),
            backend.binary_name().to_owned(),
            "--deliverable".to_owned(),
            "deliverable.md".to_owned(),
        ];
        args.extend(command_line.args);
        command_line.program = "node".to_owned();
        command_line.args = args;

        let mut req = base_request(
            &workdir,
            &tmp.path().join(format!("scratch-{}", label.as_str())),
            &tmp.path().join(format!("logs/{}.log", label.as_str())),
            1,
            Vec::new(),
        );
        req.harness_id = Some(label.clone());
        req.command_line = command_line;

        let (log_tx, _log_rx) = mpsc::channel::<RawLogChunk>(64);
        let outcome = tokio::time::timeout(
            Duration::from_secs(60),
            adapter.execute(req, log_tx, CancellationToken::new()),
        )
        .await??;

        assert_eq!(
            outcome.exit_code, 0,
            "dash prompt treated as flag for {label}"
        );
        assert_eq!(outcome.quota_status, QuotaStatus::Healthy);
        let deliverable = tokio::fs::read_to_string(workdir.join("deliverable.md")).await?;
        // Whole, or as the last paragraph after the class's own first one (agy's git note).
        assert!(
            deliverable.contains(&format!("- Prompt: {prompt}"))
                || deliverable.contains(&format!("\n\n{prompt}\n")),
            "expected prompt '{prompt}' in deliverable for {label}, got:\n{deliverable}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn e2e_leftover_stdout_holder_is_killed_after_child_exit_and_cancel_ends_run()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = TempDir::new()?;
    let script = tmp.path().join("stdout-holder.mjs");
    std::fs::write(
        &script,
        "import { spawn } from 'node:child_process';\n\
         import fs from 'node:fs';\n\
         const [pidFile, holdParentMs] = process.argv.slice(2);\n\
         const bg = spawn(process.execPath, ['-e', 'setTimeout(() => {}, 30000);'], {\n\
           stdio: ['ignore', 'inherit', 'inherit'],\n\
         });\n\
         fs.writeFileSync(`${pidFile}.tmp`, `${bg.pid}\\n`);\n\
         fs.renameSync(`${pidFile}.tmp`, pidFile);\n\
         fs.writeSync(1, 'output before exit\\n');\n\
         const delay = Number(holdParentMs || 0);\n\
         if (delay > 0) {\n\
           setTimeout(() => process.exit(0), delay);\n\
         } else {\n\
           bg.unref();\n\
           process.exit(0);\n\
         }\n",
    )?;
    let script_arg = script.to_string_lossy().into_owned();
    let adapter = HeadlessHarnessAdapter::new(200);

    // 1. Child exits immediately while a background grandchild holds stdout open:
    //    the run must finish promptly with the output read so far and kill the leftover process.
    let (work1, log1, pid1) = (
        tmp.path().join("work1"),
        tmp.path().join("logs/exit.log"),
        tmp.path().join("bg-exit.pid"),
    );
    std::fs::create_dir_all(&work1)?;
    let mut req1 = base_request(&work1, &tmp.path().join("scratch1"), &log1, 1, Vec::new());
    req1.command_line.program = "node".to_owned();
    req1.command_line.args = vec![
        script_arg.clone(),
        pid1.to_string_lossy().into_owned(),
        "0".to_owned(),
    ];

    let (tx1, _rx1) = mpsc::channel::<RawLogChunk>(64);
    let outcome = tokio::time::timeout(
        Duration::from_secs(20),
        adapter.execute(req1, tx1, CancellationToken::new()),
    )
    .await??;

    let bg_pid1 = wait_for_pid_file(&pid1, Duration::from_secs(1))
        .await
        .map_err(std::io::Error::other)?;
    assert_eq!(outcome.exit_code, 0);
    assert!(outcome.stdout_text.contains("output before exit"));
    assert!(
        tokio::fs::read_to_string(&log1)
            .await?
            .contains("output before exit")
    );
    assert!(
        !is_process_alive(bg_pid1),
        "leftover process {bg_pid1} still alive"
    );

    // 2. Cancelling a run whose child spawned a stdout-holding background process ends the run.
    let (work2, pid2) = (tmp.path().join("work2"), tmp.path().join("bg-cancel.pid"));
    std::fs::create_dir_all(&work2)?;
    let mut req2 = base_request(
        &work2,
        &tmp.path().join("scratch2"),
        &tmp.path().join("logs/cancel.log"),
        1,
        Vec::new(),
    );
    req2.command_line.program = "node".to_owned();
    req2.command_line.args = vec![
        script_arg,
        pid2.to_string_lossy().into_owned(),
        "30000".to_owned(),
    ];

    let (tx2, _rx2) = mpsc::channel::<RawLogChunk>(64);
    let cancel = CancellationToken::new();
    let cancel_for_exec = cancel.clone();
    let exec_handle =
        tokio::spawn(async move { adapter.execute(req2, tx2, cancel_for_exec).await });

    let bg_pid2 = wait_for_pid_file(&pid2, Duration::from_secs(30))
        .await
        .map_err(std::io::Error::other)?;
    assert!(is_process_alive(bg_pid2));

    cancel.cancel();
    let res = tokio::time::timeout(Duration::from_secs(20), exec_handle).await??;
    assert!(matches!(res, Err(ContractError::Cancelled)), "got {res:?}");
    assert!(
        !is_process_alive(bg_pid2),
        "leftover process {bg_pid2} still alive after cancel"
    );
    Ok(())
}
