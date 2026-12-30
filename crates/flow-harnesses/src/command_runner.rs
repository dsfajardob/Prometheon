use std::{
    path::Path,
    process::Stdio,
    sync::{Arc, Mutex},
    time::Duration,
};

use flow_contracts::{
    CliHarnessBackend, EnvChanges, HarnessCommandLine, HarnessCommandOutput, HarnessCommandReport,
    HarnessCommandSpec, HarnessDescriptor, HarnessId, HarnessRegistry, now_utc_ms,
};
use thiserror::Error;
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    process::Command,
    sync::Notify,
};

use crate::{
    platform::{ProcessTreeGuard, configure_process_group},
    registry::known_harness_ids,
    runner::{AbortOnDrop, DEFAULT_GRACE_PERIOD_MS, cleanup_process_group_and_drain},
};

/// Bounded wall-clock timeout for a personalized harness command.
pub const DEFAULT_COMMAND_TIMEOUT: Duration = Duration::from_secs(20);

/// Maximum bytes retained per stream (stdout and stderr each) for a personalized command.
pub const MAX_COMMAND_STREAM_BYTES: usize = 256 * 1024;

const TRUNCATION_NOTICE: &str = "[output truncated at 256 KiB]";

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
    #[error(
        "Command '{command}' needs a provider or model before {display_name} can run it: add \
         --provider or --model to its arguments in the harness definition"
    )]
    NeedsArguments {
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

/// Combines `stdout` followed by `stderr` into the report's `raw` text, appending one
/// `[output truncated at 256 KiB]` line when the 256 KiB per-stream cap was reached.
fn combine_raw_output(stdout: &str, stderr: &str, truncated: bool) -> String {
    let mut combined = match (stdout.is_empty(), stderr.is_empty()) {
        (_, true) => stdout.to_owned(),
        (true, false) => stderr.to_owned(),
        (false, false) if stdout.ends_with('\n') => format!("{stdout}{stderr}"),
        (false, false) => format!("{stdout}\n{stderr}"),
    };
    if truncated {
        if !combined.is_empty() && !combined.ends_with('\n') {
            combined.push('\n');
        }
        combined.push_str(TRUNCATION_NOTICE);
        combined.push('\n');
    }
    combined
}

/// Pure builder converting a finished [`HarnessCommandOutput`] into a [`HarnessCommandReport`].
///
/// In the returned report, `raw` contains `stdout` followed by `stderr`, with a trailing
/// `[output truncated at 256 KiB]` line when `truncated` is true (the readers set it when a
/// stream reached [`MAX_COMMAND_STREAM_BYTES`]).
#[must_use]
pub fn build_command_report(
    backend: &dyn CliHarnessBackend,
    descriptor: &HarnessDescriptor,
    spec: &HarnessCommandSpec,
    cmd_line: &HarnessCommandLine,
    output: &HarnessCommandOutput,
    truncated: bool,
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
        raw: combine_raw_output(&output.stdout, &output.stderr, truncated),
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

#[derive(Default)]
struct StreamCapture {
    bytes: Vec<u8>,
    truncated: bool,
}

fn take_stream_capture(capture: &Mutex<StreamCapture>) -> StreamCapture {
    match capture.lock() {
        Ok(mut guard) => std::mem::take(&mut *guard),
        Err(poisoned) => std::mem::take(&mut *poisoned.into_inner()),
    }
}

async fn read_bounded<R>(
    reader: Option<R>,
    capture: Arc<Mutex<StreamCapture>>,
    max_bytes: usize,
    notify: Option<Arc<Notify>>,
) where
    R: AsyncRead + Unpin,
{
    let Some(mut reader) = reader else {
        return;
    };
    let mut chunk = [0_u8; 4096];
    loop {
        match reader.read(&mut chunk).await {
            Ok(0) | Err(_) => break,
            Ok(bytes_read) => {
                let mut guard = match capture.lock() {
                    Ok(guard) => guard,
                    Err(poisoned) => poisoned.into_inner(),
                };
                let remaining = max_bytes.saturating_sub(guard.bytes.len());
                let keep = bytes_read.min(remaining);
                if keep > 0
                    && let Some(slice) = chunk.get(..keep)
                {
                    guard.bytes.extend_from_slice(slice);
                }
                if bytes_read > keep {
                    guard.truncated = true;
                }
                drop(guard);
                if let Some(ref wake) = notify {
                    wake.notify_one();
                }
            }
        }
    }
}

/// Resolves `harness_id` and `command` in `registry` and runs the real CLI subcommand at
/// `resolved_binary` with stdin closed, in the OS temporary directory, bounded by `timeout`.
///
/// In the returned [`HarnessCommandReport`], `raw` contains stdout followed by stderr, with
/// `[output truncated at 256 KiB]` appended on its own line when the 256 KiB cap is reached.
pub async fn run_harness_command(
    registry: &dyn HarnessRegistry,
    harness_id: &HarnessId,
    command: &str,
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

    let Some(cmd_line) = backend.command_invocation(spec, &[]) else {
        // A command with arguments runs from the shell; the class refused only what they lack.
        if spec.args.is_some() {
            return Err(RunHarnessCommandError::NeedsArguments {
                harness_id: descriptor.harness_id,
                display_name: descriptor.display_name,
                command: spec.command.clone(),
            });
        }
        return Err(RunHarnessCommandError::InteractiveOnly {
            harness_id: descriptor.harness_id,
            display_name: descriptor.display_name,
            command: spec.command.clone(),
        });
    };

    let bin_path = match resolved_binary {
        Some(path) if tokio::fs::metadata(path).await.is_ok_and(|m| m.is_file()) => path,
        _ => {
            return Err(RunHarnessCommandError::NotInstalled {
                harness_id: descriptor.harness_id,
                display_name: descriptor.display_name,
                binary_name: descriptor.binary_name,
            });
        }
    };

    let has_stdin = cmd_line.stdin.is_some();
    let mut cmd = Command::new(bin_path);
    cmd.args(&cmd_line.args)
        .current_dir(std::env::temp_dir())
        .stdin(if has_stdin {
            Stdio::piped()
        } else {
            Stdio::null()
        })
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

    let mut stdin_pipe = child.stdin.take();
    if let (Some(payload), Some(pipe)) = (cmd_line.stdin.as_deref(), stdin_pipe.as_mut()) {
        let _ = pipe.write_all(payload.as_bytes()).await;
        let _ = pipe.flush().await;
    }

    let stdout_capture = Arc::new(Mutex::new(StreamCapture::default()));
    let stderr_capture = Arc::new(Mutex::new(StreamCapture::default()));
    let stdout_notify = has_stdin.then(|| Arc::new(Notify::new()));
    let stdout_task = tokio::spawn(read_bounded(
        child.stdout.take(),
        Arc::clone(&stdout_capture),
        MAX_COMMAND_STREAM_BYTES,
        stdout_notify.clone(),
    ));
    let stderr_task = tokio::spawn(read_bounded(
        child.stderr.take(),
        Arc::clone(&stderr_capture),
        MAX_COMMAND_STREAM_BYTES,
        None,
    ));
    let _abort_readers =
        AbortOnDrop::from_handles([stdout_task.abort_handle(), stderr_task.abort_handle()]);

    let wait_outcome = match tokio::time::timeout(timeout, async {
        if let Some(ref notify) = stdout_notify {
            loop {
                let parsed_ready = {
                    let bytes = match stdout_capture.lock() {
                        Ok(slot) => slot.bytes.clone(),
                        Err(poisoned) => poisoned.into_inner().bytes.clone(),
                    };
                    let partial = HarnessCommandOutput {
                        exit_code: Some(0),
                        timed_out: false,
                        stdout: String::from_utf8_lossy(&bytes).into_owned(),
                        stderr: String::new(),
                    };
                    !backend.parse_command_output(spec, &partial).is_empty()
                };
                if parsed_ready {
                    return Ok((Some(0), false));
                }
                tokio::select! {
                    status = child.wait() => {
                        return match status {
                            Ok(s) => Ok((s.code(), false)),
                            Err(err) => Err(RunHarnessCommandError::Execution(err.to_string())),
                        };
                    }
                    () = notify.notified() => {}
                }
            }
        }
        match child.wait().await {
            Ok(status) => Ok((status.code(), false)),
            Err(err) => Err(RunHarnessCommandError::Execution(err.to_string())),
        }
    })
    .await
    {
        Ok(res) => res,
        Err(_) => Ok((None, true)),
    };

    drop(stdin_pipe);

    let _ = cleanup_process_group_and_drain(
        &mut child,
        &mut guard,
        DEFAULT_GRACE_PERIOD_MS,
        Some(stdout_task),
        Some(stderr_task),
    )
    .await;

    let (exit_code, timed_out) = wait_outcome?;
    let stdout_captured = take_stream_capture(&stdout_capture);
    let stderr_captured = take_stream_capture(&stderr_capture);

    let output = HarnessCommandOutput {
        exit_code,
        timed_out,
        stdout: String::from_utf8_lossy(&stdout_captured.bytes).into_owned(),
        stderr: String::from_utf8_lossy(&stderr_captured.bytes).into_owned(),
    };

    Ok(build_command_report(
        backend.as_ref(),
        &descriptor,
        spec,
        &cmd_line,
        &output,
        stdout_captured.truncated || stderr_captured.truncated,
        now_utc_ms(),
    ))
}

#[cfg(test)]
mod tests {
    use tokio::io::AsyncWriteExt;

    use super::*;
    use crate::runner::drain_reader_task;

    #[tokio::test]
    async fn drain_cutoff_preserves_already_read_bytes_and_aborts_reader()
    -> Result<(), Box<dyn std::error::Error>> {
        let (reader, mut writer) = tokio::io::duplex(256);
        let capture = Arc::new(Mutex::new(StreamCapture::default()));
        let task = tokio::spawn(read_bounded(
            Some(reader),
            Arc::clone(&capture),
            MAX_COMMAND_STREAM_BYTES,
            None,
        ));

        writer.write_all(b"partial before cutoff\n").await?;
        writer.flush().await?;
        tokio::time::sleep(Duration::from_millis(20)).await;

        // Keep `writer` open so EOF never arrives; drain_reader_task must cut off and abort.
        assert!(drain_reader_task(task).await);
        assert_eq!(
            Arc::strong_count(&capture),
            1,
            "reader task must be aborted"
        );
        let captured = take_stream_capture(&capture);
        assert_eq!(captured.bytes, b"partial before cutoff\n");
        assert!(!captured.truncated);
        Ok(())
    }
}
