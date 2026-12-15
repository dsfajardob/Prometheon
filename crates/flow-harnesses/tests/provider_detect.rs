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
    AgentInvocation, CliHarnessBackend, CliProviderDetector, ConversationMode, DetectedProvider,
    EffortId, HarnessAdapter, HarnessCommandOutput, HarnessCommandSpec, HarnessId,
    HarnessRegistry, HarnessReportSection, HarnessRequest, NodeId, QuotaStatus, RawLogChunk,
    ReportMeter, ReportTone, RunId, TokenUsage, ToolPermissions,
};
use flow_harnesses::{
    AntigravityHarness, ClaudeCodeHarness, DEFAULT_CACHE_TTL, DefaultHarnessRegistry,
    HeadlessHarnessAdapter, HostCliProviderDetector, MAX_COMMAND_STREAM_BYTES, is_process_alive,
    run_harness_command,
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

fn find_provider<'a>(
    providers: &'a [DetectedProvider],
    id: &str,
) -> Result<&'a DetectedProvider, String> {
    providers
        .iter()
        .find(|item| item.id.as_str() == id)
        .ok_or_else(|| format!("missing provider entry for {id}"))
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
        DEFAULT_CACHE_TTL,
        Duration::from_millis(1_500),
    );

    let detected = detector.detect_providers(false).await;
    assert_eq!(detected.len(), DefaultHarnessRegistry::default().all().len());

    let claude = find_provider(&detected, "ClaudeCode")?;
    assert!(claude.installed);
    assert_eq!(claude.version.as_deref(), Some("claude 2.1.0-fake"));
    assert_eq!(claude.resolved_path.as_ref(), Some(&claude_path));

    let codex = find_provider(&detected, "Codex")?;
    assert!(codex.installed);
    assert_eq!(codex.version.as_deref(), Some("codex 0.114.0-fake"));
    assert_eq!(codex.resolved_path.as_ref(), Some(&codex_path));

    for missing_id in ["Antigravity", "Pi", "Hermes", "OpenCode"] {
        let provider = find_provider(&detected, missing_id)?;
        assert!(
            !provider.installed,
            "expected {missing_id} to be reported as not installed"
        );
        assert_eq!(provider.version, None);
        assert_eq!(provider.resolved_path, None);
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
        let fixture = fake_cli_provider_script();
        let script = format!(
            "#!/usr/bin/env sh\necho $$ > '{}'\nexec node '{}' --provider agy --sleep-ms 10000 \"$@\"\n",
            pid_file.display(),
            fixture.display()
        );
        std::fs::write(&hanging_path, script)?;
        std::fs::set_permissions(&hanging_path, std::fs::Permissions::from_mode(0o755))?;
    }

    #[cfg(windows)]
    {
        let _ = &pid_file;
        install_fake_cli_shim(&bin_dir, "agy", &["--sleep-ms", "10000"])?;
    }

    let detector = HostCliProviderDetector::with_options(
        Some(vec![bin_dir]),
        Duration::from_secs(30),
        Duration::from_millis(450),
    );

    let started = Instant::now();
    let detected = detector.detect_providers(true).await;
    let elapsed = started.elapsed();

    assert!(
        elapsed >= Duration::from_millis(400) && elapsed < Duration::from_millis(1_500),
        "hanging probe should abort near 450 ms timeout, took {elapsed:?}"
    );

    let agy = find_provider(&detected, "Antigravity")?;
    assert!(!agy.installed);
    assert_eq!(agy.version, None);
    assert_eq!(agy.resolved_path, None);

    // Concurrent healthy probe must still succeed despite sibling hanging.
    let claude = find_provider(&detected, "ClaudeCode")?;
    assert!(claude.installed);
    assert_eq!(claude.resolved_path.as_ref(), Some(&claude_path));

    #[cfg(unix)]
    {
        let raw_pid = std::fs::read_to_string(&pid_file)?;
        let pid: u32 = raw_pid.trim().parse()?;
        assert!(
            !is_process_alive(pid),
            "timed-out probe process {pid} must be terminated with zero orphans"
        );
    }

    Ok(())
}

#[tokio::test]
async fn caches_detection_results_for_ttl_and_honors_force_refresh()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = TempDir::new()?;
    let bin_dir = tmp.path().join("bin");
    std::fs::create_dir_all(&bin_dir)?;

    let claude_path = install_fake_cli_shim(&bin_dir, "claude", &[])?;

    let detector = HostCliProviderDetector::with_options(
        Some(vec![bin_dir.clone()]),
        Duration::from_secs(30),
        Duration::from_millis(1_500),
    );

    // First call populates the 30s cache.
    let first = detector.detect_providers(false).await;
    assert!(find_provider(&first, "ClaudeCode")?.installed);
    assert!(!find_provider(&first, "Codex")?.installed);

    // Mutate binaries on disk: remove `claude`, add `codex`.
    std::fs::remove_file(&claude_path)?;
    let codex_path = install_fake_cli_shim(&bin_dir, "codex", &[])?;

    // Without force_refresh, cached result is still returned.
    let cached = detector.detect_providers(false).await;
    assert!(find_provider(&cached, "ClaudeCode")?.installed);
    assert!(!find_provider(&cached, "Codex")?.installed);

    // With force_refresh = true, disk changes are observed immediately.
    let refreshed = detector.detect_providers(true).await;
    assert!(!find_provider(&refreshed, "ClaudeCode")?.installed);
    assert_eq!(find_provider(&refreshed, "ClaudeCode")?.resolved_path, None);
    let codex = find_provider(&refreshed, "Codex")?;
    assert!(codex.installed);
    assert_eq!(codex.resolved_path.as_ref(), Some(&codex_path));

    // Verify TTL expiration refreshes automatically without force_refresh.
    let short_ttl_detector = HostCliProviderDetector::with_options(
        Some(vec![bin_dir]),
        Duration::from_millis(50),
        Duration::from_millis(1_500),
    );
    let initial = short_ttl_detector.detect_providers(false).await;
    assert!(find_provider(&initial, "Codex")?.installed);

    std::fs::remove_file(&codex_path)?;
    tokio::time::sleep(Duration::from_millis(80)).await;

    let expired = short_ttl_detector.detect_providers(false).await;
    assert!(!find_provider(&expired, "Codex")?.installed);

    Ok(())
}

#[tokio::test]
async fn all_six_providers_expose_metadata_in_provider_order()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = TempDir::new()?;
    let empty_dir = tmp.path().join("empty");
    std::fs::create_dir_all(&empty_dir)?;

    let detector = HostCliProviderDetector::with_options(
        Some(vec![empty_dir]),
        DEFAULT_CACHE_TTL,
        Duration::from_millis(1_500),
    );

    let detected = detector.detect_providers(false).await;
    assert_eq!(detected.len(), 6);

    let registry = DefaultHarnessRegistry::default();
    let expected_descriptors = registry.descriptors();
    let ordered_ids: Vec<HarnessId> = detected.iter().map(|entry| entry.id.clone()).collect();
    let expected_ids: Vec<HarnessId> = expected_descriptors
        .iter()
        .map(|d| d.harness_id.clone())
        .collect();
    assert_eq!(ordered_ids, expected_ids);

    for (entry, desc) in detected.iter().zip(expected_descriptors) {
        assert_eq!(entry.display_name, desc.display_name);
        assert_eq!(entry.binary_name, desc.binary_name);
        assert!(entry.catalog_models.is_empty());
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
    let fixture_path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/command-output/agy-usage.txt");
    let raw_fixture = std::fs::read_to_string(fixture_path)?;
    assert_eq!(AntigravityHarness.output_parsers(), &["usage"]);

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
        (&usage_spec, Some(0), false, "unrecognized plain text line\n"),
        (&usage_spec, Some(1), false, "Gemini Models\tWeekly Limit Remaining\t50%\t\n"),
        (&usage_spec, None, true, "Gemini Models\tWeekly Limit Remaining\t50%\t\n"),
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
        assert!(out.is_empty(), "expected unparsed empty sections for {stdout:?}");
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
    let agy_def: flow_contracts::HarnessDefinitionFile = serde_json::from_str(
        &std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../definitions/harnesses/Antigravity.json"),
        )?,
    )?;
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
