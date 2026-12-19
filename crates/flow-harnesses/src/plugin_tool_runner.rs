//! Bounded stdio runner for host-to-plugin tool calls (PLUGHOST-01, D-078).
//!
//! One call starts the plugin's declared MCP server in its own process group (a Job Object on
//! Windows), sends `initialize`, one `tools/call`, then closes stdin and ends the whole process
//! tree. A wall-clock timeout, a 1 MiB cap on everything the server writes (stdout and stderr
//! together) and a cancellation token bound the call; each ends the tree and comes back as a
//! typed [`PluginToolOutcome`]. Replies are read newline-delimited or `Content-Length` framed.
//!
//! The child gets a cleared environment: OS essentials, the plugin runtime variables and the
//! values of the variable names its manifest declares. No value is logged or returned (HC2).

use std::{
    path::PathBuf,
    process::Stdio,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use flow_contracts::{
    PluginCallReason, PluginId, PluginMcpServerDef, PluginToolOutcome, PluginToolResult, RunId,
    WorkspacePaths,
};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    process::Command,
};
use tokio_util::sync::CancellationToken;

use crate::{
    custom_program_runner::is_os_baseline_env,
    platform::{ProcessTreeGuard, configure_process_group, terminate_process_tree},
    runner::drain_reader_task,
};

/// Bound of a call that declares none.
pub const DEFAULT_PLUGIN_CALL_TIMEOUT: Duration = Duration::from_secs(30);
/// No call runs longer than this, whatever it declares.
pub const MAX_PLUGIN_CALL_TIMEOUT: Duration = Duration::from_secs(600);
/// Everything the server writes (stdout and stderr together) during one call.
pub const MAX_PLUGIN_OUTPUT_BYTES: usize = 1024 * 1024;

const MCP_PROTOCOL_VERSION: &str = "2024-11-05";
/// How long a server that answered may take to exit by itself once stdin is closed.
const SHUTDOWN_WAIT: Duration = Duration::from_millis(200);
const TERMINATE_GRACE_MS: u64 = 500;
const ROOT_PLACEHOLDERS: [&str; 2] = ["${PROMETHEON_PLUGIN_ROOT}", "${CLAUDE_PLUGIN_ROOT}"];

/// A plugin's declared server and the context it runs in.
#[derive(Clone, Debug)]
pub struct PluginServerSpec {
    pub plugin_id: PluginId,
    pub server: PluginMcpServerDef,
    /// The plugin's installed folder: the server's working directory and
    /// `${PROMETHEON_PLUGIN_ROOT}` in its command and arguments.
    pub plugin_root: PathBuf,
    pub workspace_root: PathBuf,
    /// The workspace whose `.prometheon/plugins/<id>/` is the plugin's data folder, when it is not
    /// `workspace_root` (a node in a Git worktree keeps the project's data folder).
    pub plugin_data_root: Option<PathBuf>,
    /// The plugin's effective settings as one JSON object.
    pub settings_json: String,
    pub run_id: Option<RunId>,
    /// The manifest's `env_names`: only these variables' values pass from the host.
    pub env_names: Vec<String>,
}

/// How long one call may run, and the token that cancels it.
#[derive(Clone, Debug)]
pub struct PluginCallLimits {
    pub timeout: Duration,
    pub cancel: CancellationToken,
}

impl PluginCallLimits {
    /// `timeout_seconds` as a manifest declares it: 30 s when missing, 600 s at most.
    #[must_use]
    pub fn from_seconds(timeout_seconds: Option<u32>, cancel: CancellationToken) -> Self {
        let timeout = timeout_seconds.map_or(DEFAULT_PLUGIN_CALL_TIMEOUT, |s| {
            Duration::from_secs(u64::from(s))
        });
        Self {
            timeout: timeout.min(MAX_PLUGIN_CALL_TIMEOUT),
            cancel,
        }
    }
}

impl Default for PluginCallLimits {
    fn default() -> Self {
        Self::from_seconds(None, CancellationToken::new())
    }
}

/// Why a conversation stopped before the tool answered.
enum Stop {
    Failed(String),
    TooLarge,
}

/// Counts the bytes the server wrote on both streams; trips `over` past the cap.
struct OutputMeter {
    total: AtomicUsize,
    over: CancellationToken,
}

impl OutputMeter {
    fn add(&self, bytes: usize) -> Result<(), Stop> {
        let total = self.total.fetch_add(bytes, Ordering::Relaxed) + bytes;
        if total > MAX_PLUGIN_OUTPUT_BYTES {
            self.over.cancel();
            return Err(Stop::TooLarge);
        }
        Ok(())
    }
}

/// Starts the plugin's server, calls `tool` once with `arguments` and ends the server's whole
/// process tree. Every way the call can end is a typed outcome in the returned result.
pub async fn run_plugin_tool(
    spec: &PluginServerSpec,
    tool: &str,
    arguments: Value,
    reason: PluginCallReason,
    limits: &PluginCallLimits,
) -> PluginToolResult {
    let started = Instant::now();
    let outcome = run_bounded(spec, tool, arguments, limits).await;
    PluginToolResult {
        plugin_id: spec.plugin_id.clone(),
        tool: tool.to_owned(),
        reason,
        outcome,
        duration_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
    }
}

async fn run_bounded(
    spec: &PluginServerSpec,
    tool: &str,
    arguments: Value,
    limits: &PluginCallLimits,
) -> PluginToolOutcome {
    let failed = |message: String| PluginToolOutcome::Failed { message };
    if spec.server.transport != "stdio" {
        return failed(format!(
            "unsupported plugin server transport '{}'",
            spec.server.transport
        ));
    }
    let mut cmd = Command::new(substitute_root(&spec.server.command, spec));
    cmd.args(spec.server.args.iter().map(|a| substitute_root(a, spec)))
        .current_dir(&spec.plugin_root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    apply_plugin_env(&mut cmd, spec);
    configure_process_group(&mut cmd);

    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(err) => return failed(format!("could not start the plugin server: {err}")),
    };
    let mut guard = match ProcessTreeGuard::attach(&child) {
        Ok(guard) => guard,
        Err(err) => {
            let _ = child.start_kill();
            let _ = child.wait().await;
            return failed(format!("could not isolate the plugin server: {err}"));
        }
    };
    let (Some(mut stdin), Some(stdout), stderr) =
        (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        terminate_process_tree(&mut child, &mut guard, TERMINATE_GRACE_MS).await;
        return failed("the plugin server has no stdio".to_owned());
    };

    let meter = Arc::new(OutputMeter {
        total: AtomicUsize::new(0),
        over: CancellationToken::new(),
    });
    let stderr_task = tokio::spawn(count_stderr(stderr, Arc::clone(&meter)));
    let mut reader = FrameReader {
        inner: stdout,
        buf: Vec::new(),
    };
    let timeout = limits.timeout.min(MAX_PLUGIN_CALL_TIMEOUT);

    let outcome = tokio::select! {
        result = converse(&mut stdin, &mut reader, &meter, tool, arguments) => match result {
            Ok((content, is_error)) => PluginToolOutcome::Ok { content, is_error },
            Err(Stop::Failed(message)) => PluginToolOutcome::Failed { message },
            Err(Stop::TooLarge) => PluginToolOutcome::OutputTooLarge,
        },
        () = meter.over.cancelled() => PluginToolOutcome::OutputTooLarge,
        () = limits.cancel.cancelled() => PluginToolOutcome::Cancelled,
        () = tokio::time::sleep(timeout) => PluginToolOutcome::TimedOut,
    };

    // Shutdown over stdio is closing stdin; the tree is ended either way.
    drop(stdin);
    if matches!(outcome, PluginToolOutcome::Ok { .. }) {
        let _ = tokio::time::timeout(SHUTDOWN_WAIT, child.wait()).await;
    }
    terminate_process_tree(&mut child, &mut guard, TERMINATE_GRACE_MS).await;
    drop(reader);
    let _ = drain_reader_task(stderr_task).await;
    outcome
}

fn substitute_root(raw: &str, spec: &PluginServerSpec) -> String {
    let root = spec.plugin_root.to_string_lossy();
    ROOT_PLACEHOLDERS
        .iter()
        .fold(raw.to_owned(), |acc, placeholder| {
            acc.replace(placeholder, &root)
        })
}

fn is_env_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// OS essentials, then the declared names' values, then the plugin runtime variables.
fn apply_plugin_env(cmd: &mut Command, spec: &PluginServerSpec) {
    cmd.env_clear();
    for (key, value) in std::env::vars_os() {
        if key.to_str().is_some_and(is_os_baseline_env) {
            cmd.env(key, value);
        }
    }
    for name in spec.env_names.iter().filter(|name| is_env_name(name)) {
        if let Some(value) = std::env::var_os(name) {
            cmd.env(name, value);
        }
    }
    cmd.env("PROMETHEON_PLUGIN_ROOT", &spec.plugin_root)
        .env("PROMETHEON_WORKSPACE_ROOT", &spec.workspace_root)
        .env("PROMETHEON_PLUGIN_SETTINGS_JSON", &spec.settings_json);
    let data_root = spec
        .plugin_data_root
        .as_ref()
        .unwrap_or(&spec.workspace_root);
    if let Some(dir) = WorkspacePaths::of(data_root).plugin_data_dir(spec.plugin_id.as_str()) {
        cmd.env("PROMETHEON_PLUGIN_DATA_DIR", dir);
    }
    if let Some(run_id) = &spec.run_id {
        cmd.env("PROMETHEON_RUN_ID", run_id.as_str());
    }
}

async fn count_stderr<R: AsyncRead + Unpin>(stderr: Option<R>, meter: Arc<OutputMeter>) {
    let Some(mut stderr) = stderr else {
        return;
    };
    let mut chunk = [0_u8; 4096];
    while let Ok(read @ 1..) = stderr.read(&mut chunk).await {
        if meter.add(read).is_err() {
            return;
        }
    }
}

async fn send<W: AsyncWrite + Unpin>(stdin: &mut W, message: &Value) -> Result<(), Stop> {
    let mut line = message.to_string();
    line.push('\n');
    let closed = |_| Stop::Failed("the plugin server closed its input".to_owned());
    stdin.write_all(line.as_bytes()).await.map_err(closed)?;
    stdin.flush().await.map_err(closed)
}

async fn converse<W, R>(
    stdin: &mut W,
    reader: &mut FrameReader<R>,
    meter: &OutputMeter,
    tool: &str,
    arguments: Value,
) -> Result<(Value, bool), Stop>
where
    W: AsyncWrite + Unpin,
    R: AsyncRead + Unpin,
{
    let client = json!({ "name": "prometheon", "version": env!("CARGO_PKG_VERSION") });
    let init = json!({ "protocolVersion": MCP_PROTOCOL_VERSION, "capabilities": {}, "clientInfo": client });
    send(
        stdin,
        &json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": init }),
    )
    .await?;
    reader.reply_to(1, meter).await?;
    send(
        stdin,
        &json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
    )
    .await?;
    let call = json!({ "name": tool, "arguments": arguments });
    send(
        stdin,
        &json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": call }),
    )
    .await?;
    let result = reader.reply_to(2, meter).await?;
    let is_error = result
        .get("isError")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    Ok((
        result.get("content").cloned().unwrap_or(Value::Null),
        is_error,
    ))
}

struct FrameReader<R> {
    inner: R,
    buf: Vec<u8>,
}

impl<R: AsyncRead + Unpin> FrameReader<R> {
    /// Reads messages until the reply to `id`. Anything with a `method` is the server's own
    /// request or notification, never a reply, even when its id matches: it is skipped.
    async fn reply_to(&mut self, id: u64, meter: &OutputMeter) -> Result<Value, Stop> {
        loop {
            let message = self.next_message(meter).await?;
            if message.get("method").is_some()
                || message.get("id").and_then(Value::as_u64) != Some(id)
            {
                continue;
            }
            if let Some(result) = message.get("result") {
                return Ok(result.clone());
            }
            let text = message
                .get("error")
                .map(|e| e.get("message").and_then(Value::as_str))
                .map_or(
                    "the plugin server answered with neither a result nor an error",
                    |t| t.unwrap_or("the plugin server answered with an error"),
                );
            return Err(Stop::Failed(text.to_owned()));
        }
    }

    async fn next_message(&mut self, meter: &OutputMeter) -> Result<Value, Stop> {
        let mut chunk = [0_u8; 8192];
        loop {
            while let Some(frame) = take_frame(&mut self.buf) {
                if let Some(message) = frame {
                    return Ok(message);
                }
            }
            let read = match self.inner.read(&mut chunk).await {
                Ok(0) | Err(_) => {
                    return Err(Stop::Failed(
                        "the plugin server ended before it answered".to_owned(),
                    ));
                }
                Ok(read) => read,
            };
            meter.add(read)?;
            self.buf
                .extend_from_slice(chunk.get(..read).unwrap_or_default());
        }
    }
}

/// Pure. Takes one complete frame off the front of `buf`: `Some(Some(message))` for a JSON
/// message, `Some(None)` for a line that is not one, `None` when the frame is still incomplete.
fn take_frame(buf: &mut Vec<u8>) -> Option<Option<Value>> {
    const HEADER: &[u8] = b"content-length:";
    let head = buf.get(..HEADER.len().min(buf.len()))?;
    let framed = head.eq_ignore_ascii_case(HEADER.get(..head.len())?);
    if framed && !head.is_empty() {
        if head.len() < HEADER.len() {
            return None;
        }
        let end = buf.windows(4).position(|w| w == b"\r\n\r\n")?;
        let headers = String::from_utf8_lossy(buf.get(..end)?).into_owned();
        let length = headers.lines().find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.trim()
                .eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse::<usize>().ok())?
        });
        let start = end + 4;
        let Some(length) = length else {
            buf.drain(..start);
            return Some(None);
        };
        let body = buf.get(start..start.checked_add(length)?)?;
        let message = serde_json::from_slice(body).ok();
        buf.drain(..start + length);
        return Some(message);
    }
    let newline = buf.iter().position(|b| *b == b'\n')?;
    let message = serde_json::from_slice(buf.get(..newline)?).ok();
    buf.drain(..=newline);
    Some(message)
}
