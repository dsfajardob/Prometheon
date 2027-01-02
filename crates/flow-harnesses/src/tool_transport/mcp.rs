//! MCP transport: the CLI starts `prometheon-tool mcp` as a per-run stdio MCP server (listed in
//! the run's own MCP config, which the harness class writes to the run's scratch folder). The
//! bridge forwards each JSON-RPC line to the loopback `/mcp` endpoint. The config names the
//! ticket variable only (`env_names`), so the ticket never reaches disk.

use std::{
    io::{BufRead, Write},
    path::PathBuf,
};

use flow_contracts::{
    AgentToolName, AgentToolTransport, HarnessCapabilities, McpServerSpec, ToolEndpoint, ToolWiring,
};

use super::{TICKET_VAR, URL_VAR, base_wiring, path_helper::post_mcp, tool_wire_name};

/// The MCP server name the CLI sees, and the prefix of the tools it lists (`mcp__prometheon__*`
/// in CLIs that name MCP tools that way).
pub const MCP_SERVER_NAME: &str = "prometheon";

/// Maximum JSON-RPC line length accepted on stdio (16 MiB). Lines exceeding this are drained
/// without buffering and answered with JSON-RPC `-32600` (Invalid Request).
pub const MAX_STDIO_LINE_BYTES: usize = 16 * 1024 * 1024;

enum BoundedLine {
    Eof,
    Line(String),
    TooLong,
}

fn read_bounded_line(input: &mut impl BufRead, max_bytes: usize) -> std::io::Result<BoundedLine> {
    let mut buf = Vec::new();
    let mut exceeded = false;
    loop {
        let available = input.fill_buf()?;
        if available.is_empty() {
            if exceeded {
                return Ok(BoundedLine::TooLong);
            }
            if buf.is_empty() {
                return Ok(BoundedLine::Eof);
            }
            break;
        }
        if let Some(nl_pos) = available.iter().position(|&b| b == b'\n') {
            if !exceeded {
                let take = nl_pos;
                if buf.len().saturating_add(take) > max_bytes {
                    exceeded = true;
                    buf.clear();
                } else if let Some(slice) = available.get(..take) {
                    buf.extend_from_slice(slice);
                }
            }
            input.consume(nl_pos + 1);
            if exceeded {
                return Ok(BoundedLine::TooLong);
            }
            break;
        }
        let len = available.len();
        if !exceeded {
            if buf.len().saturating_add(len) > max_bytes {
                exceeded = true;
                buf.clear();
            } else {
                buf.extend_from_slice(available);
            }
        }
        input.consume(len);
    }
    if buf.last() == Some(&b'\r') {
        buf.pop();
    }
    let line = String::from_utf8(buf).map_err(|err| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("invalid UTF-8 on stdio: {err}"),
        )
    })?;
    Ok(BoundedLine::Line(line))
}

/// Wires a run through a per-run MCP server, for harnesses whose capabilities say `mcp`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct McpToolTransport {
    helper: PathBuf,
}

impl McpToolTransport {
    /// `helper` is the absolute path of the `prometheon-tool` program.
    #[must_use]
    pub fn new(helper: PathBuf) -> Self {
        Self { helper }
    }
}

impl AgentToolTransport for McpToolTransport {
    fn name(&self) -> &'static str {
        "mcp"
    }

    fn supports(&self, capabilities: &HarnessCapabilities) -> bool {
        capabilities.mcp
    }

    fn wiring(&self, endpoint: &ToolEndpoint, tools: &[AgentToolName]) -> ToolWiring {
        let mut wiring = base_wiring(endpoint);
        wiring.mcp_servers.push(McpServerSpec {
            name: MCP_SERVER_NAME.to_owned(),
            command: self.helper.to_string_lossy().into_owned(),
            args: vec!["mcp".to_owned()],
            env_names: vec![TICKET_VAR.to_owned(), URL_VAR.to_owned()],
        });
        for tool in tools {
            wiring.prompt_note.insert(
                *tool,
                format!(
                    "Call the `{}` tool of the `{MCP_SERVER_NAME}` MCP server.",
                    tool_wire_name(*tool)
                ),
            );
        }
        wiring
    }
}

/// Runs the stdio side of the MCP server: one JSON-RPC message per line in, the endpoint's
/// answer per line out. A notification (answered `202` with no body) prints nothing. A failed
/// request is answered with a JSON-RPC error so the CLI does not wait for it.
pub fn run_stdio_bridge(
    url: &str,
    ticket: &str,
    input: impl BufRead,
    output: impl Write,
) -> std::io::Result<()> {
    run_stdio_bridge_with_limit(url, ticket, input, output, MAX_STDIO_LINE_BYTES)
}

fn run_stdio_bridge_with_limit(
    url: &str,
    ticket: &str,
    mut input: impl BufRead,
    mut output: impl Write,
    max_line_bytes: usize,
) -> std::io::Result<()> {
    loop {
        let line = match read_bounded_line(&mut input, max_line_bytes)? {
            BoundedLine::Eof => break,
            BoundedLine::TooLong => {
                let err_reply = serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": serde_json::Value::Null,
                    "error": {
                        "code": -32600,
                        "message": format!("JSON-RPC line exceeded maximum size of {max_line_bytes} bytes")
                    }
                })
                .to_string();
                writeln!(output, "{err_reply}")?;
                output.flush()?;
                continue;
            }
            BoundedLine::Line(line) => line,
        };
        if line.trim().is_empty() {
            continue;
        }
        let forwarded = match post_mcp(url, ticket, &line) {
            Ok((202, _)) => continue,
            Ok((200, body)) => Ok(body),
            Ok((status, body)) => Err(format!("tool endpoint answered {status}: {}", body.trim())),
            Err(err) => Err(err.to_string()),
        };
        let reply = match forwarded {
            Ok(body) => body,
            Err(message) => {
                let id = serde_json::from_str::<serde_json::Value>(&line)
                    .ok()
                    .and_then(|req| req.get("id").cloned())
                    .unwrap_or(serde_json::Value::Null);
                serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": { "code": -32603, "message": message }
                })
                .to_string()
            }
        };
        writeln!(output, "{}", reply.trim())?;
        output.flush()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stdio_bridge_rejects_oversized_line_with_32600_and_recovers_for_next_line()
    -> Result<(), Box<dyn std::error::Error>> {
        let oversized = format!("{}\n\n", "a".repeat(128));
        let mut out = Vec::new();
        run_stdio_bridge_with_limit(
            "http://127.0.0.1:1/mcp",
            "tkt",
            oversized.as_bytes(),
            &mut out,
            64,
        )?;
        let reply: serde_json::Value = serde_json::from_slice(&out)?;
        assert_eq!(reply["error"]["code"], -32600);
        assert_eq!(reply["id"], serde_json::Value::Null);
        Ok(())
    }
}
