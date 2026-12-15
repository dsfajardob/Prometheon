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

use async_trait::async_trait;
use flow_contracts::{
    AgentId, CliHarnessBackend, ContractError, ContractResult, EffortId, EnvChanges,
    ExecuteHarnessCommandResponse, FlowValue, HarnessAdapter, HarnessCapabilities,
    HarnessCommandLine, HarnessDescriptor, HarnessId, HarnessRegistry, HarnessRequest, LogStream,
    NodeId, PortId, QuotaStatus, RawLogChunk, RunId, RunTicket, ScratchFile, TokenUsage,
    ToolWiring, traits::ToolAccess,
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
    args: Vec<String>,
) -> HarnessRequest {
    HarnessRequest {
        run_id: RunId::from("run-e2e"),
        node_id: NodeId::from("harness-node"),
        iteration,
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

struct TestCleanEnvHarness;

#[async_trait]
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
        _system_prompt: &str,
        _rendered_main_prompt: &str,
        _capabilities: &[String],
    ) -> Vec<String> {
        Vec::new()
    }
    async fn execute_personalized_command(
        &self,
        _agent_id: &AgentId,
        _command: &str,
        _extra_args: Option<&str>,
        _resolved_binary: Option<&Path>,
    ) -> ContractResult<ExecuteHarnessCommandResponse> {
        Err(ContractError::InvalidInput("unused".to_owned()))
    }
    fn clean_run_env(&self) -> EnvChanges {
        EnvChanges {
            set: BTreeMap::from([
                ("PROMETHEON_CLEAN_KEEP".to_owned(), "kept".to_owned()),
                ("PROMETHEON_TO_REMOVE".to_owned(), "from_clean".to_owned()),
                ("PROMETHEON_ENV_ORDER".to_owned(), "from_clean".to_owned()),
            ]),
            remove: vec!["PROMETHEON_CLEAN_KEEP".to_owned()],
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
    let workdir = run_dir.join("workdir");
    let scratch_dir = run_dir.join("scratch");
    let log_file = run_dir.join("logs/node.log");
    let bin_dir = tmp.path().join("bin");
    let tool_dir = tmp.path().join("tools");
    std::fs::create_dir_all(&workdir)?;
    std::fs::create_dir_all(&bin_dir)?;
    std::fs::create_dir_all(&tool_dir)?;

    let fake_mjs = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/fake-harness.mjs")
        .canonicalize()?;
    let probe_mjs = bin_dir.join("probe.mjs");
    std::fs::write(
        &probe_mjs,
        format!(
            "import {{ execFileSync }} from 'node:child_process';\n\
             import fs from 'node:fs';\n\
             import path from 'node:path';\n\
             const t = process.env.PROMETHEON_RUN_TICKET ?? '';\n\
             let h = 0x811c9dc5;\n\
             for (const b of Buffer.from(t)) {{ h ^= b; h = Math.imul(h, 0x01000193) >>> 0; }}\n\
             const stdin = fs.readFileSync(0, 'utf8');\n\
             const staged = fs.readFileSync(path.join(process.env.TMPDIR, 'cfg/mcp.json'), 'utf8');\n\
             const helper = process.platform === 'win32' ? 'prometheon-tool-probe.cmd' : 'prometheon-tool-probe';\n\
             const toolOut = execFileSync(helper, {{ encoding: 'utf8', shell: process.platform === 'win32' }}).trim();\n\
             const inherited = Boolean(process.env.HOME || process.env.USERPROFILE);\n\
             const msg = `len=${{t.length}}|fnv=${{h}}|inh=${{inherited}}|keep=${{process.env.PROMETHEON_CLEAN_KEEP ?? ''}}|rm=${{process.env.PROMETHEON_TO_REMOVE ?? 'gone'}}|ord=${{process.env.PROMETHEON_ENV_ORDER ?? ''}}|url=${{process.env.PROMETHEON_TOOL_URL ?? ''}}|tool=${{toolOut}}|staged=${{staged}}|stdin=${{stdin}}`;\n\
             execFileSync(process.execPath, [{:?}, '--prompt', msg, '--edit', 'out.txt', '--tokens-in', '12', '--tokens-out', '4'], {{ stdio: 'inherit' }});\n",
            fake_mjs.to_string_lossy()
        ),
    )?;

    let cli_shim = if cfg!(windows) {
        std::fs::write(tool_dir.join("prometheon-tool-probe.cmd"), "@echo tool-path-ok\r\n")?;
        let shim = bin_dir.join("test-cli.cmd");
        std::fs::write(&shim, format!("@node \"{}\" %*\r\n", probe_mjs.display()))?;
        shim
    } else {
        let helper = tool_dir.join("prometheon-tool-probe");
        std::fs::write(&helper, "#!/usr/bin/env sh\nprintf 'tool-path-ok\\n'\n")?;
        let shim = bin_dir.join("test-cli");
        std::fs::write(&shim, format!("#!/usr/bin/env sh\nexec node '{}' \"$@\"\n", probe_mjs.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o755))?;
            std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755))?;
        }
        shim
    };

    let secret_ticket = "tkt_fnd16_secret_canary_8b71d4e92a3c";
    let expected_fnv = secret_ticket
        .bytes()
        .fold(0x811c_9dc5_u32, |h, b| (h ^ u32::from(b)).wrapping_mul(0x0100_0193));

    let mut req = base_request(&workdir, &scratch_dir, &log_file, 1, Vec::new());
    req.command_line = HarnessCommandLine {
        program: cli_shim.to_string_lossy().into_owned(),
        args: Vec::new(),
        env: EnvChanges {
            set: BTreeMap::from([("PROMETHEON_ENV_ORDER".to_owned(), "from_cmd".to_owned())]),
            remove: vec!["PROMETHEON_TO_REMOVE".to_owned()],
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
            },
            path_prepend: vec![tool_dir],
            ..ToolWiring::default()
        },
        ticket: RunTicket::new(secret_ticket),
    });
    let req_debug = format!("{req:?}");
    assert!(!req_debug.contains(secret_ticket));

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
    assert!(
        outcome.stdout_text.contains(&expected_summary),
        "unexpected stdout: {}",
        outcome.stdout_text
    );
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
