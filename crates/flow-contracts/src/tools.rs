//! Agent tool contracts (IMPLEMENTATION_PLAN.md §2.3): what an agent can ask the app to do
//! while it runs, and how a running CLI reaches the service that answers.
//!
//! A run proves who it is with a [`RunTicket`]. A ticket lives in the daemon's memory and in
//! the environment of the one process it was issued for. It is never written to disk, which is
//! why it has no serde or specta derive, and it never enters a type that has: the adapter sets
//! it on the process it spawns, under the variable name the transport declares.
//!
//! This module holds types only. No logic, no I/O.

use std::{collections::BTreeMap, fmt, path::PathBuf};

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{
    AgentId, ArtifactType, AssetFolder, AssetHandle, AssetTemplateId, AssetTemplateSummary,
    AssetWay, Blake3Hash, EnvChanges, FlowValue, McpServerSpec, NodeId, PictureSize, QuestionId,
    RunId, SessionId, TurnId, projects_agents::SubmitOutputPayload,
};

/// The tools the app offers to agents. Which of them a step's agents get is declared in the
/// flow or, for the five asset tools, by the agent's own `asset_worker` settings; never decided
/// by an agent's name or role.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type,
)]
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
    /// Report a named KPI for the current round's dashboard.
    ReportKpi,
    /// A host module's tool, as its calls are logged. Never granted: a module's tools are offered
    /// where its plugin is on, not through a grant.
    HostModuleTool,
    /// A plugin's tool called through the `prometheon-tool plugin` helper, as its calls are
    /// logged. Never granted: a plugin's tools reach a node only where the plugin is on for it.
    PluginTool,
    /// The templates an asset worker may fill.
    ListTemplates,
    /// Make a file from a template and the values given for it.
    FillTemplate,
    /// Open a try at a picture the agent's own CLI makes. Starts no process.
    MakePicture,
    /// Ask the person to make a picture. The run ends and is run again when the picture is there.
    AskForPicture,
    /// Hand in the files the agent made for one asset.
    SaveAsset,
    /// A command called on the session coordinator's `/api/orchestrator/mcp` server, as its calls
    /// are logged. Never granted: commands come only from the coordinator ticket's declared set.
    CoordinatorCommand,
}

/// One call an agent makes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(tag = "tool", rename_all = "snake_case")]
pub enum AgentToolCall {
    /// Consult another agent of the flow and wait for its answer.
    AskAgent {
        agent_id: AgentId,
        question: String,
    },
    /// Ask the person running the session. `choices` is empty for a free answer.
    AskUser {
        question: String,
        choices: Vec<String>,
    },
    /// Hand in the output of the agent's node.
    SubmitOutput {
        value: FlowValue,
    },
    /// Keep a piece of text under a name for later steps.
    SaveArtifact {
        name: String,
        mime: String,
        text: String,
    },
    GetArtifact {
        name: String,
    },
    /// Read a value the flow keeps between rounds.
    StateGet {
        key: String,
    },
    StateSet {
        key: String,
        value: serde_json::Value,
    },
    /// Read a context file pinned to the flow or project.
    OpenContext {
        name: String,
    },
    /// Ask again for the answer to a question that was still pending. Allowed whenever
    /// `AskUser` or `AskAgent` is, and only for a question the same run asked.
    GetAnswer {
        question_id: QuestionId,
    },
    /// Report a named KPI value for the current session round.
    ReportKpi {
        name: String,
        value: serde_json::Value,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        unit: Option<String>,
    },
}

/// The answer to one tool call. `Refused` is an answer too: the agent reads the reason and
/// can act on it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum AgentToolResult {
    Answer {
        text: String,
        /// The `conv_…` thread of an `ask_agent` answer, to pass back for a follow-up.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        conversation_id: Option<String>,
    },
    /// The question is waiting for its answer, which can take longer than a tool call may.
    /// The agent asks again with `AgentToolCall::GetAnswer`.
    Pending {
        question_id: QuestionId,
    },
    Accepted {
        /// Set when the acceptance is provisional, saying which check is still to come.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
    },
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
    Templates {
        templates: Vec<AssetTemplateSummary>,
    },
    /// A try at a picture is open: the agent makes the files and hands them in with `save_asset`.
    PictureTry {
        name: String,
        try_number: u32,
        tries_left: u32,
        /// How many candidates the agent may hand in.
        candidates: u32,
        /// Files the app made. Empty: the agent's own CLI makes them.
        files: Vec<String>,
    },
    AssetSaved {
        /// Where the taken file is, relative to the agent's working folder.
        path: String,
        asset: AssetHandle,
        try_number: u32,
        tries_left: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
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

/// How one run reaches the tool service. It names the variable that carries the ticket and
/// never the ticket itself, so it is safe to log and to show.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ToolWiring {
    /// Name of the environment variable in which the adapter hands the run its ticket. The
    /// adapter refuses an empty name.
    pub ticket_var: String,
    /// Other environment changes for the run's process (the service address, for example).
    pub env: EnvChanges,
    /// Folders put in front of `PATH` so the agent finds the helper program.
    pub path_prepend: Vec<PathBuf>,
    /// MCP servers for `AgentInvocation::mcp_servers`. Each harness class writes them in its
    /// own CLI's way.
    pub mcp_servers: Vec<McpServerSpec>,
    /// Extra lines for the agent's prompt explaining how to call each tool.
    pub prompt_note: BTreeMap<AgentToolName, String>,
}

/// What one run may do through the tool service. The daemon builds it from the flow when it
/// issues the run's ticket and checks every call against it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ToolGrantSet {
    pub tools: Vec<AgentToolName>,
    /// Agents of the flow this run may consult with `ask_agent`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ask_agents: Vec<AgentId>,
    /// Folders, relative to the workspace, where `save_artifact` may write (`.`, `./docs` and
    /// `docs/` are normalised). A path that leaves them (or the workspace) is refused. Empty:
    /// anywhere in the workspace except `.prometheon/`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub writable_paths: Vec<String>,
}

/// Arguments of the `submit_output` tool as they arrive on `/mcp`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct SubmitOutputToolArgs {
    #[serde(flatten)]
    pub payload: SubmitOutputPayload,
}

/// Arguments of the `ask_agent` tool.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AskAgentToolArgs {
    pub agent_id: AgentId,
    pub question: String,
    /// The `conv_…` thread of an earlier answer, to follow up on it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation_id: Option<String>,
}

/// Arguments of the `save_artifact` tool: the agent names the file it writes and its text.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SaveArtifactToolArgs {
    /// Path relative to the workspace.
    pub path: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none", rename = "type")]
    pub artifact_type: Option<ArtifactType>,
}

/// Arguments of the `get_artifact` tool.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct GetArtifactToolArgs {
    /// Path relative to the workspace.
    pub path: String,
}

/// Arguments of the `report_kpi` tool.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct ReportKpiToolArgs {
    pub name: String,
    pub value: serde_json::Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
}

/// Arguments of the `fill_template` tool.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct FillTemplateToolArgs {
    pub template_id: AssetTemplateId,
    /// The asset's name, without a folder or an ending.
    pub name: String,
    #[serde(default)]
    pub values: BTreeMap<String, String>,
    /// A place below the output path. It cannot leave it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<AssetFolder>,
    /// One line about the file, at most 300 characters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// Arguments of the `make_picture` tool.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct MakePictureToolArgs {
    pub name: String,
    pub prompt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<PictureSize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<String>,
    /// Pictures to go by: paths in the agent's working folder.
    #[serde(default)]
    pub references: Vec<String>,
    /// A place below the output path. It cannot leave it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<AssetFolder>,
}

/// Arguments of the `ask_for_picture` tool.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AskForPictureToolArgs {
    pub name: String,
    pub prompt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<PictureSize>,
    /// Pictures to go by: paths in the agent's working folder.
    #[serde(default)]
    pub references: Vec<String>,
    /// A place below the output path. It cannot leave it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<AssetFolder>,
}

/// Arguments of the `save_asset` tool.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SaveAssetToolArgs {
    pub name: String,
    /// The candidates: one path in the agent's working folder each, at most the agent's
    /// `candidate_count`.
    pub files: Vec<String>,
    /// Which of `files` to take, from 0. Left out: the first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub take: Option<u32>,
    /// `code` or `tool`. Left out after `make_picture`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub way: Option<AssetWay>,
    /// A place below the output path. It cannot leave it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<AssetFolder>,
    /// One line about the file, at most 300 characters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// The file in the working folder the asset was exported from (a `.blend`, an `.aseprite`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_path: Option<String>,
    /// A picture in the working folder that shows the asset where its own file cannot be shown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_file: Option<String>,
}

/// One logged tool call of an invocation, kept in the workspace store (`tool_calls`). A result
/// too long for the preview is kept whole in the CAS under `result_blob_hash`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ToolCallRecord {
    pub id: String,
    pub invocation_id: String,
    /// Order of the call within its invocation, from 1.
    pub seq: u32,
    pub tool: AgentToolName,
    pub args_json: String,
    pub result_preview: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_blob_hash: Option<Blake3Hash>,
    pub is_error: bool,
    #[specta(type = specta_typescript::Number)]
    pub started_at_utc_ms: i64,
    #[specta(type = specta_typescript::Number)]
    pub duration_ms: u64,
    /// `<module>/<tool>` when `tool` is `host_module_tool`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub module_tool: Option<String>,
    /// `<plugin>/<tool>` when `tool` is `plugin_tool`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin_tool: Option<String>,
    /// `<command>` when `tool` is `coordinator_command`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coordinator_command: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_args_and_records_read_their_wire_shape() -> Result<(), serde_json::Error> {
        let save: SaveArtifactToolArgs =
            serde_json::from_str(r#"{"path":"docs/plan.md","text":"Plan","type":"plan"}"#)?;
        assert_eq!(save.artifact_type, Some(ArtifactType::Plan));
        let get: GetArtifactToolArgs = serde_json::from_str(r#"{"path":"docs/plan.md"}"#)?;
        assert_eq!(get.path, "docs/plan.md");
        let ask: AskAgentToolArgs =
            serde_json::from_str(r#"{"agent_id":"agt_reviewer","question":"ok?"}"#)?;
        assert_eq!(ask.question, "ok?");
        let grants: ToolGrantSet = serde_json::from_str(r#"{"tools":["submit_output"]}"#)?;
        assert_eq!(grants.tools, [AgentToolName::SubmitOutput]);
        assert!(grants.writable_paths.is_empty());
        let submit: SubmitOutputToolArgs =
            serde_json::from_str(r#"{"output":{"kind":"text","text":"done"}}"#)?;
        assert_eq!(submit.payload.decisions, None);

        let record = ToolCallRecord {
            id: "tc_1".into(),
            invocation_id: "inv_1".into(),
            seq: 1,
            tool: AgentToolName::SaveArtifact,
            args_json: serde_json::to_string(&save)?,
            result_preview: "saved".into(),
            result_blob_hash: None,
            is_error: false,
            started_at_utc_ms: 1_000,
            duration_ms: 12,
            module_tool: None,
            plugin_tool: None,
            coordinator_command: None,
        };
        let encoded = serde_json::to_string(&record)?;
        assert!(!encoded.contains("coordinator_command"));
        let back: ToolCallRecord = serde_json::from_str(&encoded)?;
        assert_eq!(back, record);

        let coord = ToolCallRecord {
            tool: AgentToolName::CoordinatorCommand,
            coordinator_command: Some("session_state".into()),
            ..record
        };
        assert_eq!(
            serde_json::from_str::<ToolCallRecord>(&serde_json::to_string(&coord)?)?,
            coord
        );
        assert_eq!(
            serde_json::to_value(AgentToolName::CoordinatorCommand)?,
            serde_json::json!("coordinator_command")
        );

        let kpi_call = AgentToolCall::ReportKpi {
            name: "pass_rate".into(),
            value: serde_json::json!(98.5),
            unit: Some("%".into()),
        };
        let kpi_json = serde_json::to_value(&kpi_call)?;
        assert_eq!(kpi_json["tool"], "report_kpi");
        assert_eq!(serde_json::from_value::<AgentToolCall>(kpi_json)?, kpi_call);
        let kpi_args: ReportKpiToolArgs = serde_json::from_str(r#"{"name":"tests","value":42}"#)?;
        assert_eq!(kpi_args.unit, None);
        assert_eq!(
            serde_json::to_value(AgentToolName::ReportKpi)?,
            serde_json::json!("report_kpi")
        );
        Ok(())
    }

    #[test]
    fn asset_tools_have_their_names_arguments_and_answers() -> Result<(), serde_json::Error> {
        let names = [
            (AgentToolName::ListTemplates, "list_templates"),
            (AgentToolName::FillTemplate, "fill_template"),
            (AgentToolName::MakePicture, "make_picture"),
            (AgentToolName::AskForPicture, "ask_for_picture"),
            (AgentToolName::SaveAsset, "save_asset"),
        ];
        for (tool, wire) in names {
            assert_eq!(serde_json::to_value(tool)?, serde_json::json!(wire));
        }

        let fill: FillTemplateToolArgs =
            serde_json::from_str(r#"{"template_id":"icon","name":"logo"}"#)?;
        assert!(fill.values.is_empty());
        let make: MakePictureToolArgs =
            serde_json::from_str(r#"{"name":"logo","prompt":"a fox"}"#)?;
        assert_eq!(
            (make.size, make.seed, make.references.len()),
            (None, None, 0)
        );
        let ask: AskForPictureToolArgs = serde_json::from_str(
            r#"{"name":"logo","prompt":"a fox","size":{"width":64,"height":32}}"#,
        )?;
        assert_eq!(
            ask.size.map(|size| (size.width, size.height)),
            Some((64, 32))
        );
        let save: SaveAssetToolArgs =
            serde_json::from_str(r#"{"name":"logo","files":["assets/a.png"],"way":"code"}"#)?;
        assert_eq!((save.take, save.way), (None, Some(AssetWay::Code)));

        let answers = [
            r#"{"result":"templates","templates":[{"id":"icon","name":"Icon","description":"A square icon.","params":[],"width_px":64,"height_px":64}]}"#,
            r#"{"result":"picture_try","name":"logo","try_number":1,"tries_left":2,"candidates":1,"files":[]}"#,
            r#"{"result":"asset_saved","path":"assets/logo.png","asset":{"hash":"def","kind":"Image","mime":"image/png","size_bytes":512,"filename":"logo.png","producer_node":"art"},"try_number":1,"tries_left":2}"#,
        ];
        for raw in answers {
            let answer: AgentToolResult = serde_json::from_str(raw)?;
            assert_eq!(serde_json::to_string(&answer)?, raw);
        }
        Ok(())
    }
}
