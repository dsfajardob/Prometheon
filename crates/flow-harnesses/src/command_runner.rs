use std::{path::Path, process::Stdio, time::Duration};

use flow_contracts::{
    CliHarnessBackend, EnvChanges, HarnessCommandLine, HarnessCommandOutput, HarnessCommandReport,
    HarnessCommandSpec, HarnessDescriptor, HarnessId, HarnessRegistry, now_utc_ms,
};
use thiserror::Error;
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::Command,
};

use crate::{
    platform::{ProcessTreeGuard, configure_process_group, terminate_process_tree},
    registry::known_harness_ids,
    runner::DEFAULT_GRACE_PERIOD_MS,
};

/// Bounded wall-clock timeout for a personalized harness command.
pub const DEFAULT_COMMAND_TIMEOUT: Duration = Duration::from_secs(20);

/// Maximum bytes retained per stream (stdout and stderr each) for a personalized command.
pub const MAX_COMMAND_STREAM_BYTES: usize = 256 * 1024;

const PIPE_DRAIN_TIMEOUT: Duration = Duration::from_millis(250);

/// Typed outcomes when resolving or spawning a personalized harness command.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum RunHarnessCommandError {
    #[error("Unknown harness '{harness_id}' (known harnesses: {})", known.join(", "))]
    UnknownHarness {
        harness_id: HarnessId,
        known: Vec<String>,
    },
    #[error("Command '{command}' is not listed for harness '{harness_id}'")]
    UnlistedCommand {
        harness_id: HarnessId,
        command: String,
    },
    #[error("Command '{command}' only exists inside {display_name}'s interactive session")]
    InteractiveOnly {
        harness_id: HarnessId,
        display_name: String,
        command: String,
    },
    #[error("{display_name} ('{binary_name}') is not installed on this host")]
    NotInstalled {
        harness_id: HarnessId,
        display_name: String,
        binary_name: String,
    },
    #[error("Invalid command arguments: {0}")]
    InvalidArgs(String),
    #[error("Failed to execute harness command: {0}")]
    Execution(String),
}

fn normalize_command_name(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.starts_with('/') {
        trimmed.to_owned()
    } else {
        format!("/{trimmed}")
    }
}

fn format_invoked(program: &str, args: &[String]) -> String {
    let mut parts = Vec::with_capacity(1 + args.len());
    parts.push(program.to_owned());
    for arg in args {
        if arg.is_empty() || arg.chars().any(char::is_whitespace) {
            parts.push(format!("{arg:?}"));
        } else {
            parts.push(arg.clone());
        }
    }
    parts.join(" ")
}

fn combine_raw_output(stdout: &str, stderr: &str) -> String {
    match (stdout.is_empty(), stderr.is_empty()) {
        (_, true) => stdout.to_owned(),
        (true, false) => stderr.to_owned(),
        (false, false) if stdout.ends_with('\n') => format!("{stdout}{stderr}"),
        (false, false) => format!("{stdout}\n{stderr}"),
    }
}

/// Pure builder converting a finished [`HarnessCommandOutput`] into a [`HarnessCommandReport`].
#[must_use]
pub fn build_command_report(
    backend: &dyn CliHarnessBackend,
    descriptor: &HarnessDescriptor,
    spec: &HarnessCommandSpec,
    cmd_line: &HarnessCommandLine,
    output: &HarnessCommandOutput,
    executed_at_utc_ms: i64,
) -> HarnessCommandReport {
    HarnessCommandReport {
        harness_id: descriptor.harness_id.clone(),
        command: spec.command.clone(),
        invoked: format_invoked(&descriptor.binary_name, &cmd_line.args),
        exit_code: output.exit_code,
        timed_out: output.timed_out,
        executed_at_utc_ms,
        sections: backend.parse_command_output(spec, output),
        raw: combine_raw_output(&output.stdout, &output.stderr),
    }
}

fn apply_env(cmd: &mut Command, changes: &EnvChanges) {
    for key in &changes.remove {
        if !key.is_empty() && !key.contains('=') && !key.contains('\0') {
            cmd.env_remove(key);
        }
    }
    for (key, value) in &changes.set {
        if !key.is_empty() && !key.contains('=') && !key.contains('\0') {
            cmd.env(key, value);
        }
    }
}

async fn read_bounded<R>(reader: Option<R>, max_bytes: usize) -> Vec<u8>
where
    R: AsyncRead + Unpin,
{
    let Some(mut reader) = reader else {
        return Vec::new();
    };
    let mut collected = Vec::new();
    let mut chunk = [0_u8; 4096];
    loop {
        match reader.read(&mut chunk).await {
            Ok(0) | Err(_) => break,
            Ok(bytes_read) => {
                let remaining = max_bytes.saturating_sub(collected.len());
                if remaining > 0
                    && let Some(slice) = chunk.get(..bytes_read.min(remaining))
                {
                    collected.extend_from_slice(slice);
                }
            }
        }
    }
    collected
}

/// Resolves `harness_id` and `command` in `registry` and runs the real CLI subcommand at
/// `resolved_binary` with stdin closed, in the OS temporary directory, bounded by `timeout`.
pub async fn run_harness_command(
    registry: &dyn HarnessRegistry,
    harness_id: &HarnessId,
    command: &str,
    extra_args: &[String],
    resolved_binary: Option<&Path>,
    timeout: Duration,
) -> Result<HarnessCommandReport, RunHarnessCommandError> {
    let (Some(backend), Some(descriptor)) =
        (registry.get(harness_id), registry.descriptor(harness_id))
    else {
        return Err(RunHarnessCommandError::UnknownHarness {
            harness_id: harness_id.clone(),
            known: known_harness_ids(registry),
        });
    };

    let normalized = normalize_command_name(command);
    let Some(spec) = descriptor
        .commands
        .iter()
        .find(|item| item.command == normalized)
    else {
        return Err(RunHarnessCommandError::UnlistedCommand {
            harness_id: descriptor.harness_id,
            command: normalized,
        });
    };

    if extra_args.iter().any(|arg| arg.contains('\0')) {
        return Err(RunHarnessCommandError::InvalidArgs(
            "extra_args must not contain NUL bytes".to_owned(),
        ));
    }

    let Some(cmd_line) = backend.command_invocation(spec, extra_args) else {
        return Err(RunHarnessCommandError::InteractiveOnly {
            harness_id: descriptor.harness_id,
            display_name: descriptor.display_name,
            command: spec.command.clone(),
        });
    };

    let Some(bin_path) = resolved_binary.filter(|path| path.is_file()) else {
        return Err(RunHarnessCommandError::NotInstalled {
            harness_id: descriptor.harness_id,
            display_name: descriptor.display_name,
            binary_name: descriptor.binary_name,
        });
    };

    let mut cmd = Command::new(bin_path);
    cmd.args(&cmd_line.args)
        .current_dir(std::env::temp_dir())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    apply_env(&mut cmd, &backend.clean_run_env());
    apply_env(&mut cmd, &cmd_line.env);
    configure_process_group(&mut cmd);

    let mut child = cmd
        .spawn()
        .map_err(|err| RunHarnessCommandError::Execution(err.to_string()))?;
    let mut guard = ProcessTreeGuard::attach(&child)
        .map_err(|err| RunHarnessCommandError::Execution(err.to_string()))?;

    let stdout_task = tokio::spawn(read_bounded(child.stdout.take(), MAX_COMMAND_STREAM_BYTES));
    let stderr_task = tokio::spawn(read_bounded(child.stderr.take(), MAX_COMMAND_STREAM_BYTES));

    let (exit_code, timed_out) = match tokio::time::timeout(timeout, child.wait()).await {
        Ok(Ok(status)) => {
            guard.disarm();
            (status.code(), false)
        }
        Ok(Err(err)) => {
            terminate_process_tree(&mut child, &mut guard, DEFAULT_GRACE_PERIOD_MS).await;
            stdout_task.abort();
            stderr_task.abort();
            return Err(RunHarnessCommandError::Execution(err.to_string()));
        }
        Err(_) => {
            terminate_process_tree(&mut child, &mut guard, DEFAULT_GRACE_PERIOD_MS).await;
            (None, true)
        }
    };

    let stdout_bytes = match tokio::time::timeout(PIPE_DRAIN_TIMEOUT, stdout_task).await {
        Ok(Ok(bytes)) => bytes,
        Ok(Err(_)) | Err(_) => Vec::new(),
    };
    let stderr_bytes = match tokio::time::timeout(PIPE_DRAIN_TIMEOUT, stderr_task).await {
        Ok(Ok(bytes)) => bytes,
        Ok(Err(_)) | Err(_) => Vec::new(),
    };

    let output = HarnessCommandOutput {
        exit_code,
        timed_out,
        stdout: String::from_utf8_lossy(&stdout_bytes).into_owned(),
        stderr: String::from_utf8_lossy(&stderr_bytes).into_owned(),
    };

    Ok(build_command_report(
        backend.as_ref(),
        &descriptor,
        spec,
        &cmd_line,
        &output,
        now_utc_ms(),
    ))
}
