//! PATH helper transport: for a harness without per-run MCP servers, the run's `PATH` starts
//! with the folder of `prometheon-tool`, and the agent runs `prometheon-tool <command> '<json>'`
//! through its shell tool. The helper reads the ticket and the endpoint from its environment
//! and calls `POST /mcp` on loopback only.

use std::{
    io::{Read, Write},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream},
    path::PathBuf,
    time::Duration,
};

use flow_contracts::{
    AgentToolName, AgentToolTransport, HarnessCapabilities, ToolEndpoint, ToolWiring,
};
use serde_json::{Value, json};

use super::{HELPER_COMMANDS, HELPER_NAME, base_wiring, helper_dir, tool_wire_name};

/// How long the helper waits for the endpoint. A question to a person can take a while.
const TOOL_CALL_TIMEOUT: Duration = Duration::from_secs(600);
/// Maximum time allowed for loopback TCP connection establishment.
const TOOL_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Maximum time allowed for writing the HTTP request body to the loopback endpoint.
const TOOL_WRITE_TIMEOUT: Duration = Duration::from_secs(30);
/// Maximum raw HTTP response bytes read from the tool endpoint (32 MiB).
pub const MAX_TOOL_RESPONSE_BYTES: usize = 32 * 1024 * 1024;

/// Wires a run through the `prometheon-tool` helper on a per-run `PATH`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PathHelperToolTransport {
    helper: PathBuf,
}

impl PathHelperToolTransport {
    /// `helper` is the absolute path of the `prometheon-tool` program.
    #[must_use]
    pub fn new(helper: PathBuf) -> Self {
        Self { helper }
    }
}

impl AgentToolTransport for PathHelperToolTransport {
    fn name(&self) -> &'static str {
        "path_helper"
    }

    fn supports(&self, _capabilities: &HarnessCapabilities) -> bool {
        true
    }

    fn wiring(&self, endpoint: &ToolEndpoint, tools: &[AgentToolName]) -> ToolWiring {
        let mut wiring = base_wiring(endpoint);
        wiring.path_prepend = helper_dir(&self.helper);
        for (command, tool) in HELPER_COMMANDS {
            if tools.contains(&tool) {
                wiring.prompt_note.insert(
                    tool,
                    format!(
                        "Run `{HELPER_NAME} {command} '<json arguments>'` (or pipe the JSON on stdin) to call `{}`.",
                        tool_wire_name(tool)
                    ),
                );
            }
        }
        wiring
    }
}

/// Error of one call to the tool endpoint.
#[derive(Debug, thiserror::Error)]
pub enum ToolCallError {
    #[error("the tool endpoint must be http://127.0.0.1, localhost or [::1]: {0}")]
    NotLoopback(String),
    #[error("tool endpoint unreachable: {0}")]
    Io(#[from] std::io::Error),
    #[error("malformed answer from the tool endpoint")]
    Malformed,
}

fn contains_header_control_chars(value: &str) -> bool {
    value.bytes().any(|b| matches!(b, b'\r' | b'\n' | b'\0'))
}

/// Splits a loopback `http://host:port/path` URL into a socket address, host header, and path.
fn loopback_target(url: &str) -> Result<(SocketAddr, String, String), ToolCallError> {
    let refuse = || ToolCallError::NotLoopback(url.to_owned());
    if contains_header_control_chars(url) {
        return Err(refuse());
    }
    let rest = url.strip_prefix("http://").ok_or_else(refuse)?;
    let (authority, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let (host, port) = authority.rsplit_once(':').ok_or_else(refuse)?;
    let port: u16 = port.parse().map_err(|_| refuse())?;
    let (ip, host_header) = match host {
        "127.0.0.1" | "localhost" => (IpAddr::V4(Ipv4Addr::LOCALHOST), format!("127.0.0.1:{port}")),
        "[::1]" => (IpAddr::V6(Ipv6Addr::LOCALHOST), format!("[::1]:{port}")),
        _ => return Err(refuse()),
    };
    let path = if path.is_empty() { "/" } else { path };
    if path.bytes().any(|b| b.is_ascii_whitespace()) {
        return Err(refuse());
    }
    Ok((SocketAddr::new(ip, port), host_header, path.to_owned()))
}

/// Posts one JSON-RPC body to the loopback endpoint with the run's ticket. Returns the HTTP
/// status and the response body.
pub fn post_mcp(url: &str, ticket: &str, body: &str) -> Result<(u16, String), ToolCallError> {
    post_mcp_with_cap(url, ticket, body, MAX_TOOL_RESPONSE_BYTES)
}

fn post_mcp_with_cap(
    url: &str,
    ticket: &str,
    body: &str,
    max_response_bytes: usize,
) -> Result<(u16, String), ToolCallError> {
    if contains_header_control_chars(ticket) {
        return Err(ToolCallError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "tool ticket must not contain CR, LF, or NUL",
        )));
    }
    let (sock_addr, host_header, path) = loopback_target(url)?;
    let mut stream = TcpStream::connect_timeout(&sock_addr, TOOL_CONNECT_TIMEOUT)?;
    stream.set_read_timeout(Some(TOOL_CALL_TIMEOUT))?;
    stream.set_write_timeout(Some(TOOL_WRITE_TIMEOUT))?;
    write!(
        stream,
        "POST {path} HTTP/1.1\r\nHost: {host_header}\r\nAuthorization: Bearer {ticket}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )?;
    stream.flush()?;
    let cap = u64::try_from(max_response_bytes).unwrap_or(u64::MAX);
    let mut raw = Vec::new();
    stream.take(cap.saturating_add(1)).read_to_end(&mut raw)?;
    if raw.len() > max_response_bytes {
        return Err(ToolCallError::Io(std::io::Error::new(
            std::io::ErrorKind::FileTooLarge,
            format!("tool endpoint response exceeded {max_response_bytes} bytes"),
        )));
    }
    let raw = String::from_utf8_lossy(&raw);
    let (head, payload) = raw.split_once("\r\n\r\n").ok_or(ToolCallError::Malformed)?;
    let status = head
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse().ok())
        .ok_or(ToolCallError::Malformed)?;
    Ok((status, payload.to_owned()))
}

/// Runs one helper command (`submit`, `ask`, `save-artifact`, `get-artifact`) with its JSON
/// arguments against the endpoint. Returns the exit code and the text to print: the tool's
/// answer on success, the reason otherwise.
#[must_use]
pub fn run_helper_command(
    command: &str,
    args_json: &str,
    url: &str,
    ticket: &str,
) -> (i32, String) {
    let Some((_, tool)) = HELPER_COMMANDS.iter().find(|(name, _)| *name == command) else {
        let names: Vec<&str> = HELPER_COMMANDS.iter().map(|(name, _)| *name).collect();
        return (
            2,
            format!(
                "usage: {HELPER_NAME} <{}> '<json>' | {HELPER_NAME} plugin <plugin id> <tool> '<json>'",
                names.join("|")
            ),
        );
    };
    let reply = object_args(args_json)
        .and_then(|arguments| call_tool(&tool_wire_name(*tool), &arguments, url, ticket));
    match reply {
        Ok((is_error, result)) => {
            let text = result
                .get("structuredContent")
                .map_or_else(|| result.to_string(), Value::to_string);
            (i32::from(is_error), text)
        }
        Err(failure) => failure,
    }
}

/// Runs the plugin form, `prometheon-tool plugin <plugin id> <tool> ['<json>']`: one tool of a
/// plugin that is on for this run's node, through the daemon. Both ids must be plain ids and the
/// JSON arguments are data only. Prints the text the tool answered.
#[must_use]
pub fn run_plugin_command(
    plugin_id: &str,
    tool: &str,
    args_json: &str,
    url: &str,
    ticket: &str,
) -> (i32, String) {
    if let Err(usage) = check_plugin_ids(plugin_id, tool) {
        return (2, usage);
    }
    let call = |arguments| {
        let arguments = json!({ "plugin_id": plugin_id, "tool": tool, "arguments": arguments });
        let name = tool_wire_name(AgentToolName::PluginTool);
        call_tool(&name, &arguments, url, ticket)
    };
    // A tool that takes no arguments may be called without any.
    let args_json = if args_json.trim().is_empty() {
        "{}"
    } else {
        args_json
    };
    match object_args(args_json).and_then(call) {
        Ok((is_error, result)) => {
            let content = result.get("structuredContent").unwrap_or(&Value::Null);
            let texts: Vec<&str> = (content.as_array().into_iter().flatten())
                .filter_map(|item| item.get("text").and_then(Value::as_str))
                .collect();
            let text = if texts.is_empty() {
                content.to_string()
            } else {
                texts.join("\n")
            };
            (i32::from(is_error), text)
        }
        Err(failure) => failure,
    }
}

/// `prometheon-tool host`: posts one host API call (`{ "method", "params" }`, D-093) to the URL
/// with the plugin's ticket, both from its server's environment. Prints the `PluginHostAnswer`
/// as the host wrote it; exits 1 when it is a refusal or the host cannot be reached, 2 on a call
/// that is not a JSON object.
#[must_use]
pub fn run_host_command(call_json: &str, url: &str, ticket: &str) -> (i32, String) {
    if !matches!(
        serde_json::from_str::<Value>(call_json),
        Ok(Value::Object(_))
    ) {
        let usage = format!(
            "usage: echo '{{\"method\":\"runs.list\",\"params\":{{}}}}' | {HELPER_NAME} host"
        );
        return (2, usage);
    }
    match post_mcp(url, ticket, call_json) {
        Ok((_, body)) => {
            let answer: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
            let kind = answer.get("answer").and_then(Value::as_str);
            let refused = kind.is_none_or(|k| k == "refused");
            (i32::from(refused), body)
        }
        Err(err) => (1, err.to_string()),
    }
}

/// The plugin form's ids, checked before anything is read: both must be plain ids.
pub fn check_plugin_ids(plugin_id: &str, tool: &str) -> Result<(), String> {
    if is_plain_id(plugin_id) && is_plain_id(tool) {
        return Ok(());
    }
    Err(format!(
        "usage: {HELPER_NAME} plugin <plugin id> <tool> '<json>' (ids are letters, digits, '-', '_', '.')"
    ))
}

/// 1 to 64 ASCII letters, digits, `-`, `_` or `.`, starting with a letter or a digit.
fn is_plain_id(id: &str) -> bool {
    let mut chars = id.chars();
    id.len() <= 64
        && chars.next().is_some_and(|c| c.is_ascii_alphanumeric())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// The arguments as one JSON object.
fn object_args(args_json: &str) -> Result<Value, (i32, String)> {
    match serde_json::from_str(args_json.trim()) {
        Ok(value @ Value::Object(_)) => Ok(value),
        Ok(_) | Err(_) => Err((2, "the arguments must be one JSON object".to_owned())),
    }
}

/// Calls one tool on the endpoint: `(is_error, result)`, or the exit code and reason.
fn call_tool(
    name: &str,
    arguments: &Value,
    url: &str,
    ticket: &str,
) -> Result<(bool, Value), (i32, String)> {
    let request = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": { "name": name, "arguments": arguments },
    });
    let (status, body) =
        post_mcp(url, ticket, &request.to_string()).map_err(|e| (2, e.to_string()))?;
    let reply: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    if status != 200 {
        let message = reply
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or(&body);
        return Err((1, format!("refused ({status}): {message}")));
    }
    if let Some(error) = reply.get("error") {
        return Err((1, error.to_string()));
    }
    let result = reply.get("result").cloned().unwrap_or(Value::Null);
    let is_error = result.get("isError").and_then(Value::as_bool) == Some(true);
    Ok((is_error, result))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_crlf_and_nul_in_url_path_and_ticket() {
        assert!(matches!(
            post_mcp("http://127.0.0.1:8080/mcp\r\nX-Injected: 1", "tkt", "{}"),
            Err(ToolCallError::NotLoopback(_))
        ));
        assert!(matches!(
            post_mcp("http://127.0.0.1:8080/mcp\nfoo", "tkt", "{}"),
            Err(ToolCallError::NotLoopback(_))
        ));
        assert!(matches!(
            post_mcp("http://127.0.0.1:8080/mcp", "bad\r\nheader", "{}"),
            Err(ToolCallError::Io(ref err)) if err.kind() == std::io::ErrorKind::InvalidInput
        ));
        assert!(matches!(
            post_mcp("http://127.0.0.1:8080/mcp", "bad\0ticket", "{}"),
            Err(ToolCallError::Io(ref err)) if err.kind() == std::io::ErrorKind::InvalidInput
        ));
    }

    #[test]
    fn post_mcp_rejects_oversized_response_body() -> Result<(), Box<dyn std::error::Error>> {
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };

        let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
        listener.set_nonblocking(true)?;
        let addr = listener.local_addr()?;
        let stop = Arc::new(AtomicBool::new(false));
        let stop_server = Arc::clone(&stop);
        let server = std::thread::spawn(move || {
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            while !stop_server.load(Ordering::Relaxed) && std::time::Instant::now() < deadline {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                        let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
                        let mut req = [0_u8; 512];
                        let _ = stream.read(&mut req);
                        let body = "x".repeat(512);
                        let _ = write!(
                            stream,
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        );
                        let _ = stream.flush();
                        return;
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => return,
                }
            }
        });
        let url = format!("http://{addr}/mcp");
        let res = post_mcp_with_cap(&url, "ok-ticket", "{}", 128);
        stop.store(true, Ordering::Relaxed);
        let _ = server.join();
        assert!(
            matches!(res, Err(ToolCallError::Io(ref err)) if err.kind() == std::io::ErrorKind::FileTooLarge),
            "expected FileTooLarge error, got {res:?}"
        );
        Ok(())
    }
}
