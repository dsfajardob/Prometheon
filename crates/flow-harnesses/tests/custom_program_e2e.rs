#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    time::Duration,
};

use flow_contracts::{LogStream, NodeId, RawLogChunk};
use flow_harnesses::{
    CustomInvocationKind, CustomProgramError, CustomProgramPaths, CustomProgramRequest,
    CustomProgramRunner, CustomProgramStdinPayload, FACTORY_AGENT_PY,
    custom_program_runner::custom_program_basic_env_names, has_pep723_script_metadata,
    is_process_alive, prepare_custom_program,
};
use serde::Deserialize;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

fn fake_uv_script() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/fake-uv.mjs")
}

fn install_fake_uv_shim(bin_dir: &Path) -> Result<PathBuf, std::io::Error> {
    std::fs::create_dir_all(bin_dir)?;
    let fixture = fake_uv_script();
    let fixture_str = fixture.to_string_lossy();

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        let shim_path = bin_dir.join("uv");
        let escaped = fixture_str.replace('\'', "'\\''");
        let script = format!("#!/usr/bin/env sh\nexec node '{escaped}' \"$@\"\n");
        std::fs::write(&shim_path, script)?;
        std::fs::set_permissions(&shim_path, std::fs::Permissions::from_mode(0o755))?;
        Ok(shim_path)
    }

    #[cfg(windows)]
    {
        let shim_path = bin_dir.join("uv.cmd");
        let script = format!("@node \"{fixture_str}\" %*\r\n");
        std::fs::write(&shim_path, script)?;
        Ok(shim_path)
    }
}

fn sample_paths(base: &Path) -> Result<CustomProgramPaths, std::io::Error> {
    let workspace_root = base.join("workspace");
    let working_dir = workspace_root.join("worktree");
    let scratch_dir = workspace_root.join(".prometheon/scratch/run_01");
    std::fs::create_dir_all(&working_dir)?;
    Ok(CustomProgramPaths {
        workspace_root,
        working_dir,
        scratch_dir,
    })
}

fn sample_payload(
    paths: CustomProgramPaths,
    kind: CustomInvocationKind,
) -> CustomProgramStdinPayload {
    CustomProgramStdinPayload {
        kind,
        run_key: "run_01:node_custom:2".to_owned(),
        turn_id: Some("turn_01".to_owned()),
        iteration: 2,
        prompt: "Summarize metrics".to_owned(),
        system_prompt: "Return valid JSON output".to_owned(),
        inputs: json!({ "dataset": "q4_events", "limit": 10 }),
        paths,
        model: Some("claude-sonnet-4-5".to_owned()),
        local_model_server_url: None,
        brain_write: true,
    }
}

#[tokio::test]
async fn work_and_consult_stdin_payloads_enforce_brain_write_and_zero_keys()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = TempDir::new()?;
    let uv_bin = install_fake_uv_shim(&tmp.path().join("bin"))?;
    let paths = sample_paths(tmp.path())?;
    let script_path = tmp.path().join("agent.py");
    std::fs::write(
        &script_path,
        "# fake-uv: write-marker=ran_in_workdir.txt\nprint('placeholder')\n",
    )?;

    let runner = CustomProgramRunner::with_uv_bin(&uv_bin);

    // 1. Work invocation preserves brain_write = true and model name hint with zero secret fields.
    let (tx_work, _rx_work) = mpsc::channel(16);
    let work_outcome = runner
        .run(
            CustomProgramRequest {
                node_id: NodeId::from("node_custom"),
                source_path: script_path.clone(),
                declared_env_names: custom_program_basic_env_names(),
                timeout: Duration::from_secs(10),
                payload: sample_payload(paths.clone(), CustomInvocationKind::Work),
            },
            tx_work,
            CancellationToken::new(),
        )
        .await?;

    assert_eq!(work_outcome.exit_code, 0);
    assert!(!work_outcome.timed_out);
    assert!(paths.scratch_dir.is_dir());
    assert!(paths.working_dir.join("ran_in_workdir.txt").is_file());

    let parsed_work: Value = serde_json::from_str(&work_outcome.stdout)?;
    let echo_work = &parsed_work["output"]["echo_stdin"];
    assert_eq!(echo_work["kind"], "work");
    assert_eq!(echo_work["run_key"], "run_01:node_custom:2");
    assert_eq!(echo_work["turn_id"], "turn_01");
    assert_eq!(echo_work["iteration"], 2);
    assert_eq!(echo_work["prompt"], "Summarize metrics");
    assert_eq!(echo_work["system_prompt"], "Return valid JSON output");
    assert_eq!(echo_work["inputs"]["dataset"], "q4_events");
    assert_eq!(echo_work["model"], "claude-sonnet-4-5");
    assert_eq!(echo_work["brain_write"], true);
    assert_eq!(
        echo_work["paths"]["working_dir"],
        paths.working_dir.to_string_lossy().as_ref()
    );

    let keys: BTreeSet<&str> = echo_work
        .as_object()
        .ok_or("expected echo_stdin object")?
        .keys()
        .map(String::as_str)
        .collect();
    let expected_keys: BTreeSet<&str> = [
        "brain_write",
        "inputs",
        "iteration",
        "kind",
        "model",
        "paths",
        "prompt",
        "run_key",
        "system_prompt",
        "turn_id",
    ]
    .into_iter()
    .collect();
    assert_eq!(keys, expected_keys);

    // 2. Consult invocation forces brain_write = false even when caller sets brain_write = true.
    let (tx_consult, _rx_consult) = mpsc::channel(16);
    let consult_outcome = runner
        .run(
            CustomProgramRequest {
                node_id: NodeId::from("node_custom"),
                source_path: script_path,
                declared_env_names: custom_program_basic_env_names(),
                timeout: Duration::from_secs(10),
                payload: sample_payload(paths, CustomInvocationKind::Consult),
            },
            tx_consult,
            CancellationToken::new(),
        )
        .await?;

    assert_eq!(consult_outcome.exit_code, 0);
    let parsed_consult: Value = serde_json::from_str(&consult_outcome.stdout)?;
    let echo_consult = &parsed_consult["output"]["echo_stdin"];
    assert_eq!(echo_consult["kind"], "consult");
    assert_eq!(echo_consult["brain_write"], false);
    Ok(())
}

#[tokio::test]
async fn declared_env_names_allowlist_forwards_only_declared_host_vars()
-> Result<(), Box<dyn std::error::Error>> {
    // Child helper branch invoked below with controlled host environment variables (safe in Rust 2024).
    if std::env::var_os("FLOW_CUSTOM_ENV_FILTER_CHILD").is_some() {
        let tmp = TempDir::new()?;
        let uv_bin = install_fake_uv_shim(&tmp.path().join("bin"))?;
        let paths = sample_paths(tmp.path())?;
        let script_path = tmp.path().join("env_agent.py");
        std::fs::write(
            &script_path,
            "# fake-uv: check-env=PROMETHEON_ALLOWED_ENDPOINT,PROMETHEON_DROPPED_VAR,PROMETHEON_UNDECLARED_VAR,PROMETHEON_UNSET_DECLARED\n",
        )?;

        let runner = CustomProgramRunner::with_uv_bin(&uv_bin);
        let (tx, _rx) = mpsc::channel(16);
        let outcome = runner
            .run(
                CustomProgramRequest {
                    node_id: NodeId::from("env_node"),
                    source_path: script_path,
                    declared_env_names: [
                        custom_program_basic_env_names(),
                        vec![
                            "PROMETHEON_ALLOWED_ENDPOINT".to_owned(),
                            "PROMETHEON_UNSET_DECLARED".to_owned(),
                        ],
                    ]
                    .concat(),
                    timeout: Duration::from_secs(10),
                    payload: sample_payload(paths, CustomInvocationKind::Work),
                },
                tx,
                CancellationToken::new(),
            )
            .await?;

        assert_eq!(outcome.exit_code, 0);
        let parsed: Value = serde_json::from_str(&outcome.stdout)?;
        let present = &parsed["output"]["env_present"];
        let values = &parsed["output"]["env_values"];
        assert_eq!(present["PROMETHEON_ALLOWED_ENDPOINT"], true);
        assert_eq!(
            values["PROMETHEON_ALLOWED_ENDPOINT"],
            "https://internal.prometheon.test"
        );
        assert_eq!(present["PROMETHEON_DROPPED_VAR"], false);
        assert_eq!(present["PROMETHEON_UNDECLARED_VAR"], false);
        assert_eq!(present["PROMETHEON_UNSET_DECLARED"], false);
        return Ok(());
    }

    // Spawn self with controlled host environment variables and run this exact test in isolation.
    let current_exe = std::env::current_exe()?;
    let status = tokio::process::Command::new(current_exe)
        .arg("--exact")
        .arg("declared_env_names_allowlist_forwards_only_declared_host_vars")
        .arg("--nocapture")
        .env("FLOW_CUSTOM_ENV_FILTER_CHILD", "1")
        .env(
            "PROMETHEON_ALLOWED_ENDPOINT",
            "https://internal.prometheon.test",
        )
        .env("PROMETHEON_DROPPED_VAR", "dropped-from-agent-spec")
        .env("PROMETHEON_UNDECLARED_VAR", "never-forward-me")
        .env_remove("PROMETHEON_UNSET_DECLARED")
        .status()
        .await?;
    assert!(status.success(), "isolated env-filtering child test failed");

    // Also verify malformed env names fail validation before spawning.
    let tmp = TempDir::new()?;
    let uv_bin = install_fake_uv_shim(&tmp.path().join("bin"))?;
    let paths = sample_paths(tmp.path())?;
    let script_path = tmp.path().join("noop.py");
    std::fs::write(&script_path, "pass\n")?;
    let runner = CustomProgramRunner::with_uv_bin(&uv_bin);
    let (tx, _rx) = mpsc::channel(4);
    let err = runner
        .run(
            CustomProgramRequest {
                node_id: NodeId::from("env_node"),
                source_path: script_path,
                declared_env_names: vec!["BAD=ASSIGNMENT".to_owned()],
                timeout: Duration::from_secs(5),
                payload: sample_payload(paths, CustomInvocationKind::Work),
            },
            tx,
            CancellationToken::new(),
        )
        .await;
    assert!(matches!(
        err,
        Err(CustomProgramError::InvalidEnvVarName { .. })
    ));
    Ok(())
}

#[tokio::test]
async fn streams_live_stderr_chunks_over_channel_before_process_exit()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = TempDir::new()?;
    let uv_bin = install_fake_uv_shim(&tmp.path().join("bin"))?;
    let paths = sample_paths(tmp.path())?;
    let script_path = tmp.path().join("stream_agent.py");
    std::fs::write(
        &script_path,
        "# fake-uv: stderr-chunk=step-1:booting\n# fake-uv: sleep-ms=300\n# fake-uv: stderr-chunk=step-2:done\n",
    )?;

    let runner = CustomProgramRunner::with_uv_bin(&uv_bin);
    let (tx, mut rx) = mpsc::channel::<RawLogChunk>(32);
    let req = CustomProgramRequest {
        node_id: NodeId::from("stream_node"),
        source_path: script_path,
        declared_env_names: custom_program_basic_env_names(),
        timeout: Duration::from_secs(10),
        payload: sample_payload(paths, CustomInvocationKind::Work),
    };

    let run_handle =
        tokio::spawn(async move { runner.run(req, tx, CancellationToken::new()).await });

    let first_chunk = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await?
        .ok_or("expected live stderr chunk before exit")?;
    assert_eq!(first_chunk.node_id, NodeId::from("stream_node"));
    assert_eq!(first_chunk.stream, LogStream::Stderr);
    assert!(
        !run_handle.is_finished(),
        "first stderr chunk should arrive live while child is still sleeping"
    );

    let mut streamed = first_chunk.bytes;
    while let Some(chunk) = rx.recv().await {
        assert_eq!(chunk.stream, LogStream::Stderr);
        streamed.extend_from_slice(&chunk.bytes);
    }

    let outcome = run_handle.await??;
    assert_eq!(outcome.exit_code, 0);
    let streamed_str = String::from_utf8_lossy(&streamed);
    assert!(streamed_str.contains("step-1:booting"));
    assert!(streamed_str.contains("step-2:done"));
    assert!(outcome.stderr.contains("step-1:booting"));
    assert!(outcome.stderr.contains("step-2:done"));
    Ok(())
}

#[derive(Deserialize)]
struct SpawnedPids {
    child_pid: u32,
    grandchild_pid: u32,
}

#[tokio::test]
async fn timeout_terminates_child_and_grandchild_process_tree_cleanly()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = TempDir::new()?;
    let uv_bin = install_fake_uv_shim(&tmp.path().join("bin"))?;
    let paths = sample_paths(tmp.path())?;
    let pid_file = tmp.path().join("pids.json");
    let script_path = tmp.path().join("hanging_agent.py");
    std::fs::write(
        &script_path,
        format!(
            "# fake-uv: ignore-sigterm\n# fake-uv: spawn-grandchild-pid-file={}\n# fake-uv: stderr-chunk=hanging-now\n# fake-uv: sleep-ms=30000\n",
            pid_file.display()
        ),
    )?;

    let runner = CustomProgramRunner::with_uv_bin(&uv_bin).with_grace_period_ms(100);
    let (tx, _rx) = mpsc::channel(16);
    let outcome = runner
        .run(
            CustomProgramRequest {
                node_id: NodeId::from("timeout_node"),
                source_path: script_path,
                declared_env_names: custom_program_basic_env_names(),
                timeout: Duration::from_millis(450),
                payload: sample_payload(paths, CustomInvocationKind::Work),
            },
            tx,
            CancellationToken::new(),
        )
        .await?;

    assert!(outcome.timed_out);
    assert_eq!(outcome.exit_code, -1);
    assert!(outcome.stderr.contains("hanging-now"));

    let pid_raw = tokio::fs::read_to_string(&pid_file).await?;
    let pids: SpawnedPids = serde_json::from_str(&pid_raw)?;
    assert!(pids.child_pid > 0);
    assert!(pids.grandchild_pid > 0);

    // Allow OS process table a brief settle window, then assert zero surviving processes.
    for _ in 0..25 {
        if !is_process_alive(pids.child_pid) && !is_process_alive(pids.grandchild_pid) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        !is_process_alive(pids.child_pid),
        "timed-out child process {} should be terminated",
        pids.child_pid
    );
    assert!(
        !is_process_alive(pids.grandchild_pid),
        "timed-out grandchild process {} should be terminated",
        pids.grandchild_pid
    );
    Ok(())
}

#[tokio::test]
async fn prepare_custom_program_installs_deps_reports_errors_and_embeds_helper()
-> Result<(), Box<dyn std::error::Error>> {
    assert!(!FACTORY_AGENT_PY.trim().is_empty());
    assert!(FACTORY_AGENT_PY.contains("def read_input()"));
    assert!(FACTORY_AGENT_PY.contains("def emit_output("));
    assert!(FACTORY_AGENT_PY.contains("def log("));
    assert!(FACTORY_AGENT_PY.contains("\"env_names\""));

    assert!(has_pep723_script_metadata(
        "# /// script\n# dependencies = [\"httpx\"]\n# ///\nprint('hi')\n"
    ));
    assert!(!has_pep723_script_metadata(
        "# just a regular comment\nprint('hi')\n"
    ));

    let tmp = TempDir::new()?;
    let uv_bin = install_fake_uv_shim(&tmp.path().join("bin"))?;

    // 1. Valid PEP 723 script prepares dependencies without executing agent main.
    let pep_dir = tmp.path().join("pep_ok");
    std::fs::create_dir_all(&pep_dir)?;
    let pep_script = pep_dir.join("agent.py");
    std::fs::write(
        &pep_script,
        "# /// script\n# dependencies = [\"pydantic>=2.0\"]\n# ///\n# fake-uv: write-marker=main_ran.txt\n",
    )?;
    let pep_ok = prepare_custom_program(
        Some(&uv_bin),
        &pep_script,
        Duration::from_secs(10),
        CancellationToken::new(),
    )
    .await?;
    assert!(pep_ok.ok);
    assert_eq!(pep_ok.exit_code, Some(0));
    assert!(!pep_ok.timed_out);
    assert!(
        !pep_dir.join("main_ran.txt").exists(),
        "prepare_custom_program must never execute the agent's main"
    );

    // 2. Broken PEP 723 dependency returns structured failure stderr.
    let pep_fail_dir = tmp.path().join("pep_fail");
    std::fs::create_dir_all(&pep_fail_dir)?;
    let pep_fail_script = pep_fail_dir.join("broken.py");
    std::fs::write(
        &pep_fail_script,
        "# /// script\n# dependencies = [\"nonexistent-broken-pkg>=9.9\"]\n# ///\n",
    )?;
    let pep_fail = prepare_custom_program(
        Some(&uv_bin),
        &pep_fail_script,
        Duration::from_secs(10),
        CancellationToken::new(),
    )
    .await?;
    assert!(!pep_fail.ok);
    assert_eq!(pep_fail.exit_code, Some(1));
    assert!(!pep_fail.timed_out);
    assert!(pep_fail.stderr.contains("No solution found"));
    assert!(pep_fail.stderr.contains("nonexistent-broken-pkg"));

    // 3. Adjacent requirements.txt (valid and failing).
    let req_dir = tmp.path().join("with_reqs");
    std::fs::create_dir_all(&req_dir)?;
    let req_script = req_dir.join("worker.py");
    std::fs::write(&req_script, "# fake-uv: write-marker=main_ran.txt\n")?;
    std::fs::write(req_dir.join("requirements.txt"), "httpx==0.27.0\n")?;

    let req_ok = prepare_custom_program(
        Some(&uv_bin),
        &req_script,
        Duration::from_secs(10),
        CancellationToken::new(),
    )
    .await?;
    assert!(req_ok.ok);
    assert_eq!(req_ok.exit_code, Some(0));
    assert!(!req_dir.join("main_ran.txt").exists());

    std::fs::write(
        req_dir.join("requirements.txt"),
        "nonexistent-broken-pkg==1.2.3\n",
    )?;
    let req_fail = prepare_custom_program(
        Some(&uv_bin),
        &req_script,
        Duration::from_secs(10),
        CancellationToken::new(),
    )
    .await?;
    assert!(!req_fail.ok);
    assert_eq!(req_fail.exit_code, Some(1));
    assert!(req_fail.stderr.contains("No solution found"));
    assert!(req_fail.stderr.contains("nonexistent-broken-pkg"));
    Ok(())
}
