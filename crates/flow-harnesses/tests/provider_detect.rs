#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
// Several cases are Unix-only (`#[cfg(unix)]`).
#![cfg_attr(not(unix), allow(unused_imports))]

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use flow_contracts::{
    AgentInvocation, CliHarnessBackend, CliProviderDetector, ConversationMode, EffortId,
    HarnessAdapter, HarnessCommandOutput, HarnessCommandSpec, HarnessDetection, HarnessId,
    HarnessRegistry, HarnessReportSection, HarnessRequest, LoginState, McpServerSpec, NodeId,
    QuotaStatus, RawLogChunk, ReportMeter, ReportTone, RunId, TokenUsage, ToolPermissions,
};
use flow_harnesses::{
    AntigravityHarness, ClaudeCodeHarness, DefaultHarnessRegistry, HeadlessHarnessAdapter,
    HostCliProviderDetector, MAX_COMMAND_STREAM_BYTES, is_process_alive,
    provider_detect::with_checked_version_notice, run_harness_command,
};
use tempfile::TempDir;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

fn fake_cli_provider_script() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/fake-cli-provider.mjs")
}

fn install_fake_cli_shim(
    bin_dir: &Path,
    binary_name: &str,
    extra_args: &[&str],
) -> Result<PathBuf, std::io::Error> {
    let fixture = fake_cli_provider_script();
    let fixture_str = fixture.to_string_lossy();

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        let shim_path = bin_dir.join(binary_name);
        let quoted_extra = extra_args
            .iter()
            .map(|arg| format!("'{}'", arg.replace('\'', "'\\''")))
            .collect::<Vec<_>>()
            .join(" ");
        let script = if quoted_extra.is_empty() {
            format!(
                "#!/usr/bin/env sh\nexec node '{fixture_str}' --provider '{binary_name}' \"$@\"\n"
            )
        } else {
            format!(
                "#!/usr/bin/env sh\nexec node '{fixture_str}' --provider '{binary_name}' {quoted_extra} \"$@\"\n"
            )
        };
        std::fs::write(&shim_path, script)?;
        std::fs::set_permissions(&shim_path, std::fs::Permissions::from_mode(0o755))?;
        Ok(shim_path)
    }

    #[cfg(windows)]
    {
        let shim_path = bin_dir.join(format!("{binary_name}.cmd"));
        let joined_extra = extra_args.join(" ");
        let script = if joined_extra.is_empty() {
            format!("@node \"{fixture_str}\" --provider {binary_name} %*\r\n")
        } else {
            format!("@node \"{fixture_str}\" --provider {binary_name} {joined_extra} %*\r\n")
        };
        std::fs::write(&shim_path, script)?;
        Ok(shim_path)
    }
}

fn find_detection<'a>(
    detections: &'a [HarnessDetection],
    id: &str,
) -> Result<&'a HarnessDetection, String> {
    detections
        .iter()
        .find(|item| item.harness_id.as_str() == id)
        .ok_or_else(|| format!("missing detection entry for {id}"))
}

#[tokio::test]
async fn detects_installed_and_missing_providers_on_controlled_path()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = TempDir::new()?;
    let bin_dir = tmp.path().join("bin");
    std::fs::create_dir_all(&bin_dir)?;

    let claude_path = install_fake_cli_shim(&bin_dir, "claude", &[])?;
    let codex_path = install_fake_cli_shim(&bin_dir, "codex", &["--version-stderr"])?;
    // Non-zero exit on --version must be reported as not installed.
    install_fake_cli_shim(&bin_dir, "pi", &["--exit-code", "2"])?;
    // A directory named `hermes` must never be treated as an executable binary.
    std::fs::create_dir_all(bin_dir.join("hermes"))?;

    // On Unix, a non-executable file named `opencode` must be ignored.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        let non_exec = bin_dir.join("opencode");
        std::fs::write(&non_exec, "#!/usr/bin/env sh\necho opencode 1.0.0\n")?;
        std::fs::set_permissions(&non_exec, std::fs::Permissions::from_mode(0o644))?;
    }

    let detector = HostCliProviderDetector::with_options(
        Some(vec![bin_dir.clone()]),
        Duration::from_millis(1_500),
    );

    let detected = detector.detect().await;
    assert_eq!(
        detected.len(),
        DefaultHarnessRegistry::default().all().len()
    );

    let claude = find_detection(&detected, "ClaudeCode")?;
    assert!(claude.installed);
    assert_eq!(claude.version.as_deref(), Some("claude 2.1.0-fake"));
    assert_eq!(claude.resolved_path.as_ref(), Some(&claude_path));

    let codex = find_detection(&detected, "Codex")?;
    assert!(codex.installed);
    assert_eq!(codex.version.as_deref(), Some("codex 0.114.0-fake"));
    assert_eq!(codex.resolved_path.as_ref(), Some(&codex_path));

    for missing_id in ["Antigravity", "Pi", "Hermes", "OpenCode"] {
        let entry = find_detection(&detected, missing_id)?;
        assert!(
            !entry.installed,
            "expected {missing_id} to be reported as not installed"
        );
        assert_eq!(entry.version, None);
        assert_eq!(entry.resolved_path, None);
    }

    Ok(())
}

#[tokio::test]
async fn timeout_guard_aborts_hanging_probe_promptly_without_orphans()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = TempDir::new()?;
    let bin_dir = tmp.path().join("bin");
    std::fs::create_dir_all(&bin_dir)?;

    let claude_path = install_fake_cli_shim(&bin_dir, "claude", &[])?;
    let pid_file = tmp.path().join("hanging-agy.pid");

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        let hanging_path = bin_dir.join("agy");
        let script = format!(
            "#!/usr/bin/env sh\necho $$ > '{}'\nexec sleep 10\n",
            pid_file.display(),
        );
        std::fs::write(&hanging_path, script)?;
        std::fs::set_permissions(&hanging_path, std::fs::Permissions::from_mode(0o755))?;
    }

    #[cfg(windows)]
    {
        let _ = &pid_file;
        install_fake_cli_shim(&bin_dir, "agy", &["--sleep-ms", "10000"])?;
    }

    let detector =
        HostCliProviderDetector::with_options(Some(vec![bin_dir]), Duration::from_millis(450));

    let started = Instant::now();
    let detected = detector.detect().await;
    let elapsed = started.elapsed();

    assert!(
        elapsed >= Duration::from_millis(400) && elapsed < Duration::from_millis(3_500),
        "hanging probe should abort near 450 ms timeout, took {elapsed:?}"
    );

    let agy = find_detection(&detected, "Antigravity")?;
    assert!(!agy.installed);
    assert_eq!(agy.version, None);
    assert_eq!(agy.resolved_path, None);

    // Concurrent healthy probe must still succeed despite sibling hanging.
    let claude = find_detection(&detected, "ClaudeCode")?;
    assert!(claude.installed);
    assert_eq!(claude.resolved_path.as_ref(), Some(&claude_path));

    #[cfg(unix)]
    {
        let raw_pid = std::fs::read_to_string(&pid_file)?;
        let pid: u32 = raw_pid.trim().parse()?;
        let mut alive = is_process_alive(pid);
        for _ in 0..25 {
            if !alive {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
            alive = is_process_alive(pid);
        }
        assert!(
            !alive,
            "timed-out probe process {pid} must be terminated with zero orphans"
        );
    }

    Ok(())
}

#[tokio::test]
async fn detect_probes_live_without_a_second_ttl_cache() -> Result<(), Box<dyn std::error::Error>> {
    let tmp = TempDir::new()?;
    let bin_dir = tmp.path().join("bin");
    std::fs::create_dir_all(&bin_dir)?;

    let claude_path = install_fake_cli_shim(&bin_dir, "claude", &[])?;

    let detector = HostCliProviderDetector::with_options(
        Some(vec![bin_dir.clone()]),
        Duration::from_millis(1_500),
    );

    let first = detector.detect().await;
    assert!(find_detection(&first, "ClaudeCode")?.installed);
    assert!(!find_detection(&first, "Codex")?.installed);

    // Mutate binaries on disk: remove `claude`, add `codex`.
    std::fs::remove_file(&claude_path)?;
    let codex_path = install_fake_cli_shim(&bin_dir, "codex", &[])?;

    // Every detect() call probes live; caching is owned solely by the daemon.
    let refreshed = detector.detect().await;
    assert!(!find_detection(&refreshed, "ClaudeCode")?.installed);
    assert_eq!(
        find_detection(&refreshed, "ClaudeCode")?.resolved_path,
        None
    );
    let codex = find_detection(&refreshed, "Codex")?;
    assert!(codex.installed);
    assert_eq!(codex.resolved_path.as_ref(), Some(&codex_path));

    Ok(())
}

#[tokio::test]
async fn all_six_harnesses_report_detections_in_registry_order()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = TempDir::new()?;
    let empty_dir = tmp.path().join("empty");
    std::fs::create_dir_all(&empty_dir)?;

    let detector =
        HostCliProviderDetector::with_options(Some(vec![empty_dir]), Duration::from_millis(1_500));

    let detected = detector.detect().await;
    assert_eq!(detected.len(), 6);

    let registry = DefaultHarnessRegistry::default();
    let expected_descriptors = registry.descriptors();
    let ordered_ids: Vec<HarnessId> = detected
        .iter()
        .map(|entry| entry.harness_id.clone())
        .collect();
    let expected_ids: Vec<HarnessId> = expected_descriptors
        .iter()
        .map(|d| d.harness_id.clone())
        .collect();
    assert_eq!(ordered_ids, expected_ids);

    for entry in &detected {
        assert!(!entry.installed);
        assert_eq!(entry.version, None);
        assert_eq!(entry.resolved_path, None);
        assert_eq!(entry.login, LoginState::Unknown);
    }

    Ok(())
}

#[tokio::test]
async fn single_agent_invocation_against_fake_cli_writes_deliverable_and_reports_usage()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = TempDir::new()?;
    let bin_dir = tmp.path().join("bin");
    let workdir = tmp.path().join("project-root");
    let scratch_dir = tmp.path().join("scratch");
    let log_file = tmp.path().join("logs/single-agent.log");
    std::fs::create_dir_all(&bin_dir)?;
    std::fs::create_dir_all(&workdir)?;

    let claude_bin = install_fake_cli_shim(
        &bin_dir,
        "claude",
        &[
            "--deliverable",
            "outputs/summary.md",
            "--tokens-in",
            "180",
            "--tokens-out",
            "65",
        ],
    )?;

    let invocation = AgentInvocation {
        read_only_dirs: None,
        model: Some("claude-sonnet-4-6".to_owned()),
        effort: Some(EffortId::new("high")),
        system_prompt: "You are a disciplined Rust engineer.".to_owned(),
        prompt: "Generate a concise summary deliverable.".to_owned(),
        conversation: ConversationMode::Fresh,
        permissions: ToolPermissions {
            read: true,
            edit: true,
            shell: false,
            web: false,
            library_item_ids: Vec::new(),
        },
        working_dir: workdir.clone(),
        extra_dirs: Vec::new(),
        mcp_servers: Vec::new(),
        scratch_dir: scratch_dir.clone(),
        resume_session_id: None,
        fork_session: None,
        stdin_prompt: None,
        workspace_root: None,
        sub_agents: None,
    };

    let mut command_line = ClaudeCodeHarness.build_invocation(&invocation);
    command_line.program = claude_bin.to_string_lossy().into_owned();
    let req = HarnessRequest {
        run_id: RunId::from("run-single-agent"),
        node_id: NodeId::from("worker"),
        iteration: 1,
        harness_id: None,
        command_line,
        output_globs: vec!["outputs/**/*.md".to_owned()],
        workdir: workdir.clone(),
        scratch_dir,
        log_file,
        inputs: BTreeMap::new(),
        tool_access: None,
    };

    let (log_tx, _log_rx) = mpsc::channel::<RawLogChunk>(64);
    let adapter = HeadlessHarnessAdapter::default();
    let outcome = adapter
        .execute(req, log_tx, CancellationToken::new())
        .await?;

    assert_eq!(outcome.exit_code, 0);
    assert_eq!(
        outcome.token_usage,
        TokenUsage {
            input_tokens: 180,
            output_tokens: 65,
        }
    );
    assert_eq!(outcome.quota_status, QuotaStatus::Healthy);
    assert_eq!(
        outcome.captured_files,
        vec![workdir.join("outputs/summary.md")]
    );

    let deliverable_text = tokio::fs::read_to_string(workdir.join("outputs/summary.md")).await?;
    assert!(deliverable_text.contains("claude-sonnet-4-6"));
    assert!(deliverable_text.contains("high"));
    assert!(deliverable_text.contains("You are a disciplined Rust engineer."));
    assert!(deliverable_text.contains("Generate a concise summary deliverable."));

    Ok(())
}

#[test]
fn antigravity_usage_parser_extracts_meters_and_flags_unparsed_output()
-> Result<(), Box<dyn std::error::Error>> {
    let fixture_path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/command-output/agy-usage.txt");
    let raw_fixture = std::fs::read_to_string(fixture_path)?;
    assert_eq!(AntigravityHarness.output_parsers(), &["usage", "models"]);

    let usage_spec = HarnessCommandSpec {
        command: "/usage".to_owned(),
        label: "Usage & Rolling Windows".to_owned(),
        description: "Show 5h and weekly token/quota usage windows".to_owned(),
        cli_args_preview: "agy usage".to_owned(),
        args: Some(vec!["usage".to_owned()]),
        output_parser: Some("usage".to_owned()),
    };

    let sections = AntigravityHarness.parse_command_output(
        &usage_spec,
        &HarnessCommandOutput {
            exit_code: Some(0),
            timed_out: false,
            stdout: raw_fixture,
            stderr: String::new(),
        },
    );
    assert_eq!(
        sections,
        vec![
            HarnessReportSection::Meters {
                title: "Gemini Models".to_owned(),
                meters: vec![
                    ReportMeter {
                        label: "Weekly Limit".to_owned(),
                        used_percent: 51,
                        resets_at_utc_ms: Some(1_797_730_349_000),
                        note: None,
                        tone: ReportTone::Good,
                    },
                    ReportMeter {
                        label: "Five Hour Limit".to_owned(),
                        used_percent: 27,
                        resets_at_utc_ms: Some(1_797_336_833_000),
                        note: None,
                        tone: ReportTone::Good,
                    },
                ],
            },
            HarnessReportSection::Meters {
                title: "Claude and GPT models".to_owned(),
                meters: vec![
                    ReportMeter {
                        label: "Weekly Limit".to_owned(),
                        used_percent: 0,
                        resets_at_utc_ms: None,
                        note: None,
                        tone: ReportTone::Good,
                    },
                    ReportMeter {
                        label: "Five Hour Limit".to_owned(),
                        used_percent: 0,
                        resets_at_utc_ms: None,
                        note: None,
                        tone: ReportTone::Good,
                    },
                ],
            },
        ]
    );

    let freeform_reset = AntigravityHarness.parse_command_output(
        &usage_spec,
        &HarnessCommandOutput {
            exit_code: Some(0),
            timed_out: false,
            stdout: "Gemini Models\tWeekly Limit  remaining\t15%\tresets in 3h 12m\nGemini Models\tDaily Quota\t40%\t\n"
                .to_owned(),
            stderr: String::new(),
        },
    );
    assert_eq!(
        freeform_reset,
        vec![HarnessReportSection::Meters {
            title: "Gemini Models".to_owned(),
            meters: vec![
                ReportMeter {
                    label: "Weekly Limit".to_owned(),
                    used_percent: 85,
                    resets_at_utc_ms: None,
                    note: Some("resets in 3h 12m".to_owned()),
                    tone: ReportTone::Warning,
                },
                ReportMeter {
                    label: "Daily Quota".to_owned(),
                    used_percent: 40,
                    resets_at_utc_ms: None,
                    note: None,
                    tone: ReportTone::Good,
                },
            ],
        }]
    );

    let unparsed_cases = [
        (
            &usage_spec,
            Some(0),
            false,
            "unrecognized plain text line\n",
        ),
        (
            &usage_spec,
            Some(1),
            false,
            "Gemini Models\tWeekly Limit Remaining\t50%\t\n",
        ),
        (
            &usage_spec,
            None,
            true,
            "Gemini Models\tWeekly Limit Remaining\t50%\t\n",
        ),
    ];
    for (spec, exit_code, timed_out, stdout) in unparsed_cases {
        let out = AntigravityHarness.parse_command_output(
            spec,
            &HarnessCommandOutput {
                exit_code,
                timed_out,
                stdout: stdout.to_owned(),
                stderr: String::new(),
            },
        );
        assert!(
            out.is_empty(),
            "expected unparsed empty sections for {stdout:?}"
        );
    }

    Ok(())
}

#[tokio::test]
#[cfg(unix)]
async fn run_harness_command_handles_timeout_large_output_and_background_stdout_holder()
-> Result<(), Box<dyn std::error::Error>> {
    use std::os::unix::fs::PermissionsExt;

    enum CaseKind {
        Hang,
        Over256KiB,
        BackgroundStdoutHolder,
    }

    let tmp = TempDir::new()?;
    let agy_def: flow_contracts::HarnessDefinitionFile =
        serde_json::from_str(&std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../definitions/harnesses/Antigravity.json"),
        )?)?;
    let registry = DefaultHarnessRegistry::new(vec![agy_def]);
    let harness_id = HarnessId::new("Antigravity");
    let cases = [
        ("hang", CaseKind::Hang),
        ("over_256_kib", CaseKind::Over256KiB),
        ("background_holder", CaseKind::BackgroundStdoutHolder),
    ];

    for (name, kind) in cases {
        let bin_path = tmp.path().join(format!("agy-{name}"));
        let pid_file = tmp.path().join(format!("{name}.pid"));
        let script = match kind {
            CaseKind::Hang => format!(
                "#!/usr/bin/env sh\necho $$ > '{}'\nexec node -e 'setTimeout(() => {{}}, 10000)'\n",
                pid_file.display()
            ),
            CaseKind::Over256KiB => {
                "#!/usr/bin/env sh\nexec node -e 'process.stdout.write(\"A\".repeat(300 * 1024)); process.stderr.write(\"STDERR_TAIL\\n\");'\n"
                    .to_owned()
            }
            CaseKind::BackgroundStdoutHolder => format!(
                "#!/usr/bin/env sh\nprintf 'captured before background holder\\n'\nnode -e 'setTimeout(() => {{}}, 60000)' &\necho $! > '{}'\nexit 0\n",
                pid_file.display()
            ),
        };
        std::fs::write(&bin_path, script)?;
        std::fs::set_permissions(&bin_path, std::fs::Permissions::from_mode(0o755))?;

        let started = Instant::now();
        let report = run_harness_command(
            &registry,
            &harness_id,
            "/usage",
            Some(&bin_path),
            Duration::from_secs(1),
        )
        .await?;
        let elapsed = started.elapsed();

        match kind {
            CaseKind::Hang => {
                assert!(report.timed_out);
                assert_eq!(report.exit_code, None);
                assert!(report.sections.is_empty());
                assert!(
                    elapsed >= Duration::from_millis(900) && elapsed < Duration::from_secs(4),
                    "1s timeout case took {elapsed:?}"
                );
                let pid: u32 = std::fs::read_to_string(&pid_file)?.trim().parse()?;
                assert!(!is_process_alive(pid), "timed-out pid {pid} still alive");
            }
            CaseKind::Over256KiB => {
                assert!(!report.timed_out);
                assert_eq!(report.exit_code, Some(0));
                let expected_prefix = "A".repeat(MAX_COMMAND_STREAM_BYTES);
                assert!(report.raw.starts_with(&expected_prefix));
                assert!(!report.raw.starts_with(&format!("{expected_prefix}A")));
                assert!(report.raw.contains("\nSTDERR_TAIL\n"));
                assert!(report.raw.ends_with("[output truncated at 256 KiB]\n"));
            }
            CaseKind::BackgroundStdoutHolder => {
                assert!(!report.timed_out);
                assert_eq!(report.exit_code, Some(0));
                assert_eq!(report.raw, "captured before background holder\n");
                let bg_pid: u32 = std::fs::read_to_string(&pid_file)?.trim().parse()?;
                let reap_deadline = Instant::now() + Duration::from_millis(500);
                while is_process_alive(bg_pid) && Instant::now() < reap_deadline {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                assert!(
                    !is_process_alive(bg_pid),
                    "background stdout-holder pid {bg_pid} must be killed with process group"
                );
            }
        }
    }

    Ok(())
}

#[tokio::test]
async fn runner_pipes_stdin_prompt_and_fast_fails_when_a_tool_server_does_not_attach()
-> Result<(), Box<dyn std::error::Error>> {
    // (fake CLI extra args, expected deliverable text or expected error text)
    let cases: [(&[&str], Result<&str, &str>); 2] = [
        (&[], Ok("- Prompt: Piped stdin prompt")),
        (
            &["--mcp-fail", "prometheon-tools"],
            Err("tool_server_unreachable: MCP server 'prometheon-tools' failed to attach"),
        ),
    ];
    for (extra_args, expected) in cases {
        let tmp = TempDir::new()?;
        let (bin_dir, workdir) = (tmp.path().join("bin"), tmp.path().join("work"));
        std::fs::create_dir_all(&bin_dir)?;
        std::fs::create_dir_all(&workdir)?;
        let claude_bin = install_fake_cli_shim(&bin_dir, "claude", extra_args)?;
        let invocation = AgentInvocation {
            read_only_dirs: None,
            model: None,
            effort: None,
            system_prompt: String::new(),
            prompt: "Argument prompt".to_owned(),
            conversation: ConversationMode::Fresh,
            permissions: ToolPermissions {
                read: true,
                edit: true,
                shell: false,
                web: false,
                library_item_ids: Vec::new(),
            },
            working_dir: workdir.clone(),
            extra_dirs: Vec::new(),
            // The fast-fail is armed only when the run attaches a tool server of its own.
            mcp_servers: if extra_args.is_empty() {
                Vec::new()
            } else {
                vec![McpServerSpec {
                    name: "prometheon-tools".to_owned(),
                    command: "prometheon-tools".to_owned(),
                    args: Vec::new(),
                    env_names: Vec::new(),
                }]
            },
            scratch_dir: tmp.path().join("scratch"),
            resume_session_id: None,
            fork_session: None,
            stdin_prompt: Some("Piped stdin prompt".to_owned()),
            workspace_root: None,
            sub_agents: None,
        };
        let mut command_line = ClaudeCodeHarness.build_invocation(&invocation);
        command_line.program = claude_bin.to_string_lossy().into_owned();
        let req = HarnessRequest {
            run_id: RunId::from("run-provider-03"),
            node_id: NodeId::from("worker"),
            iteration: 1,
            harness_id: Some(HarnessId::new("ClaudeCode")),
            command_line,
            output_globs: Vec::new(),
            workdir: workdir.clone(),
            scratch_dir: tmp.path().join("scratch"),
            log_file: tmp.path().join("logs/run.log"),
            inputs: BTreeMap::new(),
            tool_access: None,
        };
        let (log_tx, _log_rx) = mpsc::channel::<RawLogChunk>(64);
        let started = Instant::now();
        let outcome = tokio::time::timeout(
            Duration::from_secs(10),
            HeadlessHarnessAdapter::default().execute(req, log_tx, CancellationToken::new()),
        )
        .await?;
        match (outcome, expected) {
            (Ok(done), Ok(text)) => {
                assert_eq!(done.exit_code, 0);
                let deliverable = std::fs::read_to_string(workdir.join("agent-output.md"))?;
                assert!(deliverable.contains(text), "got {deliverable}");
            }
            (Err(err), Err(text)) => {
                assert!(err.to_string().contains(text), "got {err}");
                // The fake CLI hangs for 30 s after the report; the runner must not wait.
                assert!(started.elapsed() < Duration::from_secs(8));
            }
            (got, _) => return Err(format!("unexpected outcome: {got:?}").into()),
        }
    }
    Ok(())
}

#[tokio::test]
async fn detected_versions_outside_checked_versions_get_non_blocking_notices()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = TempDir::new()?;
    let bin_dir = tmp.path().join("bin");
    std::fs::create_dir_all(&bin_dir)?;
    // (binary, fake version, checked_versions, notice expected)
    let cases = [
        (
            "claude",
            "claude 2.1.332 (Claude Code)",
            Some("2.1.332"),
            false,
        ),
        ("codex", "codex-cli 0.200.4", Some(">=0.114 <0.200"), true),
        ("opencode", "opencode 2.5.9", Some("2.5"), false),
        ("hermes", "hermes 0.9.0", None, true),
    ];
    let registry = DefaultHarnessRegistry::default();
    for (binary, version, checked, expect_notice) in cases {
        install_fake_cli_shim(&bin_dir, binary, &["--fake-version", version])?;
        let detector = HostCliProviderDetector::with_options(
            Some(vec![bin_dir.clone()]),
            Duration::from_secs(5),
        );
        let mut descriptor = registry
            .descriptors()
            .into_iter()
            .find(|desc| desc.binary_name == binary)
            .ok_or("missing descriptor")?;
        descriptor.checked_versions = checked.map(str::to_owned);
        let detection = detector
            .detect()
            .await
            .into_iter()
            .find(|item| item.harness_id == descriptor.harness_id)
            .ok_or("missing detection")?;
        assert!(detection.installed, "{binary} must stay usable");
        let checked_detection = with_checked_version_notice(&descriptor, detection);
        assert_eq!(
            checked_detection.checked_version_notice.is_some(),
            expect_notice,
            "{binary}: {checked_detection:?}"
        );
        assert_eq!(
            checked_detection.checked_versions.is_some(),
            checked.is_some()
        );
    }
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn antigravity_executes_against_fake_cli_rejecting_allowed_tools()
-> Result<(), Box<dyn std::error::Error>> {
    use std::os::unix::fs::PermissionsExt;

    let tmp = TempDir::new()?;
    let bin_dir = tmp.path().join("bin");
    let workdir = tmp.path().join("work");
    std::fs::create_dir_all(&bin_dir)?;
    std::fs::create_dir_all(&workdir)?;

    let agy_bin = bin_dir.join("agy");
    let fixture = fake_cli_provider_script();
    let script = format!(
        "#!/usr/bin/env sh\nfor arg in \"$@\"; do\n  case \"$arg\" in\n    --allowed-tools|--allowed-tools=*) echo \"unexpected flag: $arg\" >&2; exit 2 ;;\n  esac\ndone\nexec node '{}' --provider agy \"$@\"\n",
        fixture.display()
    );
    std::fs::write(&agy_bin, script)?;
    std::fs::set_permissions(&agy_bin, std::fs::Permissions::from_mode(0o755))?;

    let invocation = AgentInvocation {
        model: Some("gemini-4-neon".to_owned()),
        effort: None,
        system_prompt: String::new(),
        prompt: "Say ok.".to_owned(),
        conversation: ConversationMode::Fresh,
        permissions: ToolPermissions {
            read: true,
            edit: true,
            shell: true,
            web: true,
            library_item_ids: Vec::new(),
        },
        working_dir: workdir.clone(),
        extra_dirs: Vec::new(),
        mcp_servers: Vec::new(),
        scratch_dir: tmp.path().join("scratch"),
        resume_session_id: None,
        fork_session: None,
        stdin_prompt: None,
        read_only_dirs: None,
        workspace_root: None,
        sub_agents: None,
    };
    let mut command_line = AntigravityHarness.build_invocation(&invocation);
    command_line.program = agy_bin.to_string_lossy().into_owned();
    let req = HarnessRequest {
        run_id: RunId::from("run-agy-161"),
        node_id: NodeId::from("worker"),
        iteration: 1,
        harness_id: Some(HarnessId::new("Antigravity")),
        command_line,
        output_globs: Vec::new(),
        workdir,
        scratch_dir: tmp.path().join("scratch"),
        log_file: tmp.path().join("logs/run.log"),
        inputs: BTreeMap::new(),
        tool_access: None,
    };
    let (log_tx, _log_rx) = mpsc::channel::<RawLogChunk>(64);
    let outcome = tokio::time::timeout(
        Duration::from_secs(10),
        HeadlessHarnessAdapter::default().execute(req, log_tx, CancellationToken::new()),
    )
    .await??;
    assert_eq!(outcome.exit_code, 0);
    Ok(())
}

/// FINDINGS #27 (night-20261230): headless agy refused to read the worktree's `.git`, stopped
/// with an empty answer and still reported `SUCCESS` with `denied_actions`. The run fails with
/// that reason, and agy is handed a settings file that lets it read its own `.git`.
#[cfg(unix)]
#[tokio::test]
async fn antigravity_run_refused_a_permission_fails_and_is_told_to_leave_git_alone()
-> Result<(), Box<dyn std::error::Error>> {
    use std::os::unix::fs::PermissionsExt;

    let tmp = TempDir::new()?;
    let bin_dir = tmp.path().join("bin");
    let workdir = tmp.path().join("work");
    let scratch = tmp.path().join("scratch");
    std::fs::create_dir_all(&bin_dir)?;
    std::fs::create_dir_all(&workdir)?;
    let seen = tmp.path().join("seen-args.txt");
    // A fake agy: keeps the arguments it was given, then answers as 1.6.6 did that night.
    let agy_bin = bin_dir.join("agy");
    let script = format!(
        "#!/usr/bin/env sh\nfor arg in \"$@\"; do printf '%s\\n' \"$arg\" >> '{seen}'; done\n\
         echo '{{\"event\":\"init\",\"conversation_id\":\"c-27\",\"init\":{{\"permission_mode\":\"request-review\"}}}}'\n\
         echo 'agy: no output produced — a tool required the \"read_file\" permission that headless mode cannot prompt for, so it was auto-denied.' >&2\n\
         echo '{{\"event\":\"result\",\"result\":{{\"conversation_id\":\"c-27\",\"status\":\"SUCCESS\",\"response\":\"\",\"num_turns\":1,\"usage\":{{\"input_tokens\":15445,\"output_tokens\":375,\"total_tokens\":15820}},\"denied_actions\":[{{\"action\":\"read_file\",\"display_name\":\"ReadFile\"}}]}}}}'\n",
        seen = seen.display()
    );
    std::fs::write(&agy_bin, script)?;
    std::fs::set_permissions(&agy_bin, std::fs::Permissions::from_mode(0o755))?;

    let mut invocation =
        flow_harnesses::preview_invocation(None, None, String::new(), "Build it.".to_owned());
    invocation.permissions = ToolPermissions {
        read: true,
        edit: true,
        shell: true,
        web: false,
        library_item_ids: Vec::new(),
    };
    invocation.working_dir.clone_from(&workdir);
    invocation.scratch_dir.clone_from(&scratch);
    let mut command_line = AntigravityHarness.build_invocation(&invocation);
    command_line.program = agy_bin.to_string_lossy().into_owned();
    let req = HarnessRequest {
        run_id: RunId::from("run-agy-27"),
        node_id: NodeId::from("worker"),
        iteration: 1,
        harness_id: Some(HarnessId::new("Antigravity")),
        command_line,
        output_globs: Vec::new(),
        workdir: workdir.clone(),
        scratch_dir: scratch,
        log_file: tmp.path().join("logs/run.log"),
        inputs: BTreeMap::new(),
        tool_access: None,
    };
    let (log_tx, _log_rx) = mpsc::channel::<RawLogChunk>(64);
    let outcome = tokio::time::timeout(
        Duration::from_secs(10),
        HeadlessHarnessAdapter::default().execute(req, log_tx, CancellationToken::new()),
    )
    .await??;
    assert_eq!(outcome.exit_code, 1, "{outcome:?}");
    assert!(
        outcome
            .stdout_text
            .contains("it was not allowed to use read_file"),
        "{}",
        outcome.stdout_text
    );
    assert_eq!(outcome.token_usage.output_tokens, 375);
    let log = std::fs::read_to_string(tmp.path().join("logs/run.log"))?;
    assert!(
        log.contains("[harness] the CLI reported an error and exited 0: Antigravity stopped"),
        "{log}"
    );
    // No `--settings`: its `permissions` would replace the user's own rules for the run
    // (agy 1.6.7). The brief says what the sandbox cannot give: git and `.git` stay out of it.
    let args = std::fs::read_to_string(&seen)?;
    assert!(!args.contains("--settings"), "{args}");
    assert!(
        args.contains("do not run git or open `.git`, even where the instructions below ask"),
        "{args}"
    );
    Ok(())
}
