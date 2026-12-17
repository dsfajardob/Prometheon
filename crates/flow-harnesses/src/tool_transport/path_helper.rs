//! PATH helper transport: for a harness without per-run MCP servers, the run's `PATH` starts
//! with the folder of `prometheon-tool`, and the agent runs `prometheon-tool <command> '<json>'`
//! through its shell tool. The helper reads the ticket and the endpoint from its environment
//! and calls `POST /mcp` on loopback only.

use std::{
    io::{Read, Write},
    net::TcpStream,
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

/// Splits a loopback `http://host:port/path` URL into a socket address and a path.
fn loopback_target(url: &str) -> Result<(String, String), ToolCallError> {
    let refuse = || ToolCallError::NotLoopback(url.to_owned());
    let rest = url.strip_prefix("http://").ok_or_else(refuse)?;
    let (authority, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let (host, port) = authority.rsplit_once(':').ok_or_else(refuse)?;
    let port: u16 = port.parse().map_err(|_| refuse())?;
    let ip = match host {
        "127.0.0.1" | "localhost" => "127.0.0.1",
        "[::1]" => "[::1]",
        _ => return Err(refuse()),
    };
    let path = if path.is_empty() { "/" } else { path };
    Ok((format!("{ip}:{port}"), path.to_owned()))
}

/// Posts one JSON-RPC body to the loopback endpoint with the run's ticket. Returns the HTTP
/// status and the response body.
pub fn post_mcp(url: &str, ticket: &str, body: &str) -> Result<(u16, String), ToolCallError> {
    let (addr, path) = loopback_target(url)?;
    let mut stream = TcpStream::connect(&addr)?;
    stream.set_read_timeout(Some(TOOL_CALL_TIMEOUT))?;
    write!(
        stream,
        "POST {path} HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {ticket}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )?;
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw)?;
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
            format!("usage: {HELPER_NAME} <{}> '<json>'", names.join("|")),
        );
    };
    let arguments: Value = match serde_json::from_str(args_json.trim()) {
        Ok(value @ Value::Object(_)) => value,
        Ok(_) | Err(_) => return (2, "the arguments must be one JSON object".to_owned()),
    };
    let request = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": { "name": tool_wire_name(*tool), "arguments": arguments },
    });
    let (status, body) = match post_mcp(url, ticket, &request.to_string()) {
        Ok(reply) => reply,
        Err(err) => return (2, err.to_string()),
    };
    let reply: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    if status != 200 {
        let message = reply
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or(&body);
        return (1, format!("refused ({status}): {message}"));
    }
    if let Some(error) = reply.get("error") {
        return (1, error.to_string());
    }
    let result = reply.get("result").cloned().unwrap_or(Value::Null);
    let text = result
        .get("structuredContent")
        .map_or_else(|| result.to_string(), Value::to_string);
    let is_error = result.get("isError").and_then(Value::as_bool) == Some(true);
    (i32::from(is_error), text)
}
