//! How a running CLI reaches the daemon's agent tool service (`POST /mcp` on loopback).
//!
//! Two transports, chosen by the harness's capabilities, never by its id: a harness that takes
//! per-run MCP servers gets [`McpToolTransport`]; every other harness gets
//! [`PathHelperToolTransport`], the `prometheon-tool` helper on a per-run `PATH`. Both hand the
//! run ticket to the process through its environment only ([`TICKET_VAR`]); the helper reads it
//! there and calls the endpoint named by [`URL_VAR`].

pub mod mcp;
pub mod path_helper;

use std::path::{Path, PathBuf};

use flow_contracts::{
    AgentInvocation, AgentToolName, AgentToolTransport, CliHarnessBackend, HarnessCommandLine,
    ToolEndpoint, ToolGrantSet, ToolWiring, session_runtime::InvocationKind,
};

pub use mcp::McpToolTransport;
pub use path_helper::PathHelperToolTransport;

/// Environment variable that carries the run ticket into the CLI and on to the helper.
pub const TICKET_VAR: &str = "PROMETHEON_RUN_TICKET";
/// Environment variable that carries the full loopback URL of the tool endpoint.
pub const URL_VAR: &str = "PROMETHEON_TOOL_URL";
/// File name of the helper program, without the platform's executable suffix.
pub const HELPER_NAME: &str = "prometheon-tool";

/// The helper subcommand of each tool the helper offers, as the agent types it.
pub const HELPER_COMMANDS: [(&str, AgentToolName); 10] = [
    ("submit", AgentToolName::SubmitOutput),
    ("ask", AgentToolName::AskAgent),
    ("ask-user", AgentToolName::AskUser),
    ("save-artifact", AgentToolName::SaveArtifact),
    ("get-artifact", AgentToolName::GetArtifact),
    ("list-templates", AgentToolName::ListTemplates),
    ("fill-template", AgentToolName::FillTemplate),
    ("make-picture", AgentToolName::MakePicture),
    ("ask-for-picture", AgentToolName::AskForPicture),
    ("save-asset", AgentToolName::SaveAsset),
];

/// The tool's name on `/mcp` (its snake_case wire name).
#[must_use]
pub fn tool_wire_name(tool: AgentToolName) -> String {
    serde_json::to_value(tool)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default()
}

/// The loopback URL of the tool endpoint for a daemon address.
#[must_use]
pub fn endpoint_url(endpoint: &ToolEndpoint) -> String {
    format!("{}/mcp", endpoint.base_url.trim_end_matches('/'))
}

fn base_wiring(endpoint: &ToolEndpoint) -> ToolWiring {
    let mut wiring = ToolWiring {
        ticket_var: TICKET_VAR.to_owned(),
        ..ToolWiring::default()
    };
    wiring
        .env
        .set
        .insert(URL_VAR.to_owned(), endpoint_url(endpoint));
    wiring
}

/// One agent run, ready to spawn: its command line, how it reaches the tool service, and the
/// grants its ticket must be issued with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolRunPlan {
    pub command_line: HarnessCommandLine,
    pub wiring: ToolWiring,
    pub grants: ToolGrantSet,
    pub transport: &'static str,
}

/// Pure. Wires one run to the tool service and builds its command line through the harness
/// class, which alone knows its CLI's permission flags and MCP config format. A consult never
/// gets an MCP server (neither the run's nor the agent's own), so it falls back to the helper
/// transport.
#[must_use]
pub fn plan_tool_run(
    backend: &dyn CliHarnessBackend,
    kind: InvocationKind,
    invocation: &AgentInvocation,
    grants: &ToolGrantSet,
    endpoint: &ToolEndpoint,
    helper: &Path,
) -> ToolRunPlan {
    let mut invocation = invocation.clone();
    let mcp = McpToolTransport::new(helper.to_path_buf());
    let path = PathHelperToolTransport::new(helper.to_path_buf());
    let is_work = matches!(kind, InvocationKind::Work);
    let transport: &dyn AgentToolTransport =
        if is_work && mcp.supports(&backend.harness_capabilities()) {
            &mcp
        } else {
            &path
        };
    let wiring = transport.wiring(endpoint, &grants.tools);
    if !is_work {
        invocation.mcp_servers.clear();
    }
    // The tool server replaces a server of the same name the run already had: never two.
    (invocation.mcp_servers).retain(|s| wiring.mcp_servers.iter().all(|w| w.name != s.name));
    invocation.mcp_servers.extend(wiring.mcp_servers.clone());
    ToolRunPlan {
        command_line: backend.build_invocation(&invocation),
        wiring,
        grants: grants.clone(),
        transport: transport.name(),
    }
}

/// Pure. Wires a session chat reply to the coordinator's tool server at `url` (the full
/// loopback URL of its MCP endpoint): one MCP server, the `prometheon-tool mcp` stdio bridge,
/// and no other (neither the run's nor the agent's own). `None` when the harness takes no
/// MCP server: the reply then runs without commands.
#[must_use]
pub fn plan_coordinator_run(
    backend: &dyn CliHarnessBackend,
    invocation: &AgentInvocation,
    url: &str,
    helper: &Path,
) -> Option<ToolRunPlan> {
    let mcp = McpToolTransport::new(helper.to_path_buf());
    if !mcp.supports(&backend.harness_capabilities()) {
        return None;
    }
    let base_url = String::new();
    let mut wiring = mcp.wiring(&ToolEndpoint { base_url }, &[]);
    (wiring.env.set).insert(URL_VAR.to_owned(), url.to_owned());
    let mut invocation = invocation.clone();
    invocation.mcp_servers.clone_from(&wiring.mcp_servers);
    Some(ToolRunPlan {
        command_line: backend.build_invocation(&invocation),
        wiring,
        grants: ToolGrantSet::default(),
        transport: mcp.name(),
    })
}

/// The folder the helper is put in front of `PATH` from.
fn helper_dir(helper: &Path) -> Vec<PathBuf> {
    helper.parent().map(Path::to_path_buf).into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use flow_contracts::HarnessCapabilities;

    #[test]
    fn helper_commands_include_ask_user_and_emit_path_helper_prompt_note() {
        assert_eq!(HELPER_COMMANDS.len(), 10);
        assert!(HELPER_COMMANDS.contains(&("ask-user", AgentToolName::AskUser)));
        assert_eq!(tool_wire_name(AgentToolName::AskUser), "ask_user");

        let transport = PathHelperToolTransport::new(PathBuf::from("/opt/bin/prometheon-tool"));
        assert!(transport.supports(&HarnessCapabilities::default()));
        let endpoint = ToolEndpoint {
            base_url: "http://127.0.0.1:4000".to_owned(),
        };
        let wiring = transport.wiring(&endpoint, &[AgentToolName::AskUser]);
        let note = wiring
            .prompt_note
            .get(&AgentToolName::AskUser)
            .cloned()
            .unwrap_or_default();
        assert!(
            note.contains("prometheon-tool ask-user") && note.contains("`ask_user`"),
            "{note}"
        );
    }
}
