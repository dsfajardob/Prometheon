//! Agent tool contracts (IMPLEMENTATION_PLAN.md §2.3): what an agent can ask the app to do
//! while it runs, and how a running CLI reaches the service that answers.
//!
//! A run proves who it is with a [`RunTicket`]. A ticket lives in the daemon's memory and in
//! the environment of the one process it was issued for. It is never written to disk, which is
//! why it has no serde or specta derive.
//!
//! This module holds types only. No logic, no I/O.

use std::{collections::BTreeMap, fmt, path::PathBuf};

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{AgentId, Blake3Hash, EnvChanges, FlowValue, NodeId, RunId, SessionId, TurnId};

/// The tools the app offers to agents. Which of them a step's agents get is declared in the
/// flow, never decided by an agent's name or role.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum AgentToolName {
    AskAgent,
    AskUser,
    SubmitOutput,
    SaveArtifact,
    GetArtifact,
    StateGet,
    StateSet,
    OpenContext,
}

/// One call an agent makes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(tag = "tool", rename_all = "snake_case")]
pub enum AgentToolCall {
    /// Consult another agent of the flow and wait for its answer.
    AskAgent { agent_id: AgentId, question: String },
    /// Ask the person running the session. `choices` is empty for a free answer.
    AskUser {
        question: String,
        choices: Vec<String>,
    },
    /// Hand in the output of the agent's node.
    SubmitOutput { value: FlowValue },
    /// Keep a piece of text under a name for later steps.
    SaveArtifact {
        name: String,
        mime: String,
        text: String,
    },
    GetArtifact { name: String },
    /// Read a value the flow keeps between rounds.
    StateGet { key: String },
    StateSet {
        key: String,
        value: serde_json::Value,
    },
    /// Read a context file pinned to the flow or project.
    OpenContext { name: String },
}

/// The answer to one tool call. `Refused` is an answer too: the agent reads the reason and
/// can act on it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum AgentToolResult {
    Answer {
        text: String,
    },
    Accepted,
    ArtifactSaved {
        hash: Blake3Hash,
    },
    Artifact {
        name: String,
        mime: String,
        text: String,
    },
    State {
        /// `None` when the key was never set.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value: Option<serde_json::Value>,
    },
    Context {
        name: String,
        text: String,
    },
    Refused {
        reason: String,
    },
}

/// The run a ticket stands for, and what that run may call.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ToolCaller {
    pub run_id: RunId,
    pub node_id: NodeId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<SessionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<TurnId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<AgentId>,
    pub allowed: Vec<AgentToolName>,
}

/// Proof that a tool call comes from a particular run. Memory only: no serde, no specta, and
/// `Debug` prints a placeholder so it cannot leak into a log.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct RunTicket(String);

impl RunTicket {
    #[must_use]
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// The ticket's value. Only for handing it to the run's process environment and for
    /// comparing an incoming call.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for RunTicket {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RunTicket(..)")
    }
}

/// Where a run's helper process reaches the tool service: the daemon's own local address.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ToolEndpoint {
    pub base_url: String,
}

/// What a transport prepared for one run. The adapter merges it into the run's command line.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ToolWiring {
    /// Environment of the run's process. The ticket travels here and nowhere else.
    pub env: EnvChanges,
    /// Folders put in front of `PATH` so the agent finds the helper program.
    pub path_prepend: Vec<PathBuf>,
    /// Per-run MCP config for `AgentInvocation::mcp_config_path`. It names the helper to
    /// start and never contains the ticket.
    pub mcp_config_path: Option<PathBuf>,
    /// Extra lines for the agent's prompt explaining how to call the tools.
    pub prompt_note: BTreeMap<AgentToolName, String>,
}
