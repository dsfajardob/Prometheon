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
    mut output: impl Write,
) -> std::io::Result<()> {
    for line in input.lines() {
        let line = line?;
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
