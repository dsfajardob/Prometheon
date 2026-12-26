#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! `POST /mcp`: the stateless MCP (JSON-RPC 2.0) endpoint through which a running agent calls
//! the app's tools, authenticated by its run ticket (`Authorization: Bearer <ticket>`). It is
//! separate from the builder's `POST /api/builder/mcp`. Also `GET /api/invocations/{id}/tool-calls`,
//! which reads every known workspace store read-only.

use axum::{
    Json, Router,
    body::Bytes,
    extract::{Path as AxumPath, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use flow_contracts::{
    ASSET_DESCRIPTION_MAX_CHARS, AgentToolName, QUESTION_CHOICE_MAX_CHARS, QUESTION_CHOICES_MAX,
    QUESTION_TEXT_MAX_CHARS, QUESTIONS_PER_ASKING_MAX, TASK_PROGRESS_TOOL_NAME,
    TASK_SUB_ENDED_TOOL_NAME, TASK_SUB_STARTED_TOOL_NAME, ToolCallRecord,
};
use flow_engine::NO_PROSE_QUESTIONS_RULE;
use serde_json::{Value, json};

use crate::{
    error::{DaemonError, Spec002ApiError},
    routes::AppState,
    tool_service::{SERVED_TOOLS, ToolCallError, ToolReply, tool_to_str},
    workspace_stores::WorkspaceLookup,
};

/// The path of the agent tool endpoint, outside `/api`.
pub const MCP_PATH: &str = "/mcp";

pub fn mcp_router() -> Router<AppState> {
    Router::new().route(MCP_PATH, post(mcp_post))
}

pub fn tool_calls_router() -> Router<AppState> {
    Router::new().route("/invocations/{id}/tool-calls", get(list_tool_calls))
}

pub(crate) fn bearer(headers: &HeaderMap) -> Option<&str> {
    let mut values = headers.get_all(header::AUTHORIZATION).iter();
    let (Some(value), None) = (values.next(), values.next()) else {
        return None;
    };
    let (scheme, token) = value.to_str().ok()?.trim().split_once(' ')?;
    let token = token.trim();
    (scheme.eq_ignore_ascii_case("bearer") && !token.is_empty()).then_some(token)
}

pub(crate) fn status_error(status: StatusCode, code: &str, message: &str) -> Response {
    (status, Json(json!({ "code": code, "message": message }))).into_response()
}

pub(crate) fn rpc_ok(id: Value, result: Value) -> Response {
    Json(json!({ "jsonrpc": "2.0", "id": id, "result": result })).into_response()
}

pub(crate) fn rpc_err(id: Value, code: i64, message: impl Into<String>) -> Response {
    let error = json!({ "code": code, "message": message.into() });
    Json(json!({ "jsonrpc": "2.0", "id": id, "error": error })).into_response()
}

pub(crate) fn tool_result(reply: ToolReply) -> Value {
    let text = serde_json::to_string(&reply.payload).unwrap_or_default();
    json!({
        "content": [{ "type": "text", "text": text }],
        "structuredContent": reply.payload,
        "isError": reply.is_error,
    })
}

/// The `tools/list` entry of a tool: its name, one sentence and the JSON schema of its arguments.
fn tool_def(tool: AgentToolName) -> Value {
    let string = json!({ "type": "string" });
    let side = json!({ "type": "integer", "minimum": 16, "maximum": 4096 });
    let size = json!({
        "type": "object",
        "properties": { "width": side, "height": side },
        "required": ["width", "height"]
    });
    let folder =
        json!({ "type": "string", "description": "A folder below your output path, like icons." });
    let line = json!({ "type": "string", "maxLength": ASSET_DESCRIPTION_MAX_CHARS, "description": "One line about the file." });
    let (description, properties, required): (String, Value, Value) = match tool {
        AgentToolName::SubmitOutput => (
            format!(
                "Hand in this step's output once, in the shape its kind calls for. {NO_PROSE_QUESTIONS_RULE}"
            ),
            json!({
                "output": {
                    "type": "object",
                    "description": "kind text: {text}; cards: {cards}; code: {summary}; verdict: {passed, reason}; data: {value}; asset: {paths}.",
                    "properties": {
                        "kind": { "type": "string", "enum": ["text", "cards", "code", "verdict", "data", "asset"] },
                        "text": string, "summary": string, "reason": string,
                        "passed": { "type": "boolean" },
                        "cards": { "type": "array", "items": { "type": "object" } },
                        "value": {},
                        "paths": { "type": "array", "items": string }
                    },
                    "required": ["kind"]
                },
                "decisions": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": { "summary": string, "rationale": string },
                        "required": ["summary"]
                    }
                }
            }),
            json!(["output"]),
        ),
        AgentToolName::AskUser => (
            "Ask the person every open question of this run in one call, then stop at once without output; you will run again once answered.".to_owned(),
            json!({
                "questions": {
                    "type": "array",
                    "minItems": 1,
                    "maxItems": QUESTIONS_PER_ASKING_MAX,
                    "items": {
                        "type": "object",
                        "properties": {
                            "question": {
                                "type": "string",
                                "maxLength": QUESTION_TEXT_MAX_CHARS,
                                "description": "The question for the person."
                            },
                            "why": {
                                "type": "string",
                                "maxLength": QUESTION_TEXT_MAX_CHARS,
                                "description": "Why you need to know."
                            },
                            "choices": {
                                "type": "array",
                                "items": {
                                    "type": "string",
                                    "maxLength": QUESTION_CHOICE_MAX_CHARS
                                },
                                "maxItems": QUESTION_CHOICES_MAX,
                                "description": "Leave out or empty for a free answer, or give 2 to 4 distinct choices."
                            },
                            "default_answer": {
                                "type": "string",
                                "maxLength": QUESTION_TEXT_MAX_CHARS,
                                "description": "The answer you would take if nobody answered (must be one of choices when choices are given)."
                            }
                        },
                        "required": ["question", "why", "default_answer"]
                    }
                }
            }),
            json!(["questions"]),
        ),
        AgentToolName::SaveArtifact => (
            "Write a text file at a path relative to the workspace and record it as an artifact."
                .to_owned(),
            json!({
                "path": string,
                "text": string,
                "type": { "type": "string", "enum": ["document", "plan", "brief", "code_diff", "test_report", "review", "log_bundle", "image", "structured_output", "attachment"] }
            }),
            json!(["path", "text"]),
        ),
        AgentToolName::GetArtifact => (
            "Read a text file (up to 1 MiB) at a path relative to the workspace.".to_owned(),
            json!({ "path": string }),
            json!(["path"]),
        ),
        AgentToolName::AskAgent => (
            "Consult a peer agent of this step and wait for its answer; pass conversation_id from an earlier answer to follow up."
                .to_owned(),
            json!({ "agent_id": string, "question": string, "conversation_id": string }),
            json!(["agent_id", "question"]),
        ),
        AgentToolName::ReportKpi => (
            "Report a named KPI value for the current session round; may be called any number of times."
                .to_owned(),
            json!({
                "name": string,
                "value": {},
                "unit": string
            }),
            json!(["name", "value"]),
        ),
        AgentToolName::ListTemplates => (
            "List the templates you may fill: each one's id, what it draws and its values."
                .to_owned(),
            json!({}),
            json!([]),
        ),
        AgentToolName::FillTemplate => (
            "Make an SVG file from a template: it is written at <your output path>/<folder>/<name>.svg."
                .to_owned(),
            json!({
                "template_id": string,
                "name": { "type": "string", "description": "1 to 80 letters, digits, '-' or '_'." },
                "values": { "type": "object", "additionalProperties": string },
                "folder": folder, "description": line
            }),
            json!(["template_id", "name"]),
        ),
        AgentToolName::MakePicture => (
            "Say which picture you make with your own CLI's picture maker; hand its files in with save_asset, with the same folder."
                .to_owned(),
            json!({
                "name": string, "prompt": string, "seed": string,
                "size": size,
                "references": { "type": "array", "items": string },
                "folder": folder
            }),
            json!(["name", "prompt"]),
        ),
        AgentToolName::AskForPicture => (
            "Ask the person to make a picture, then stop: you are run again when it is there."
                .to_owned(),
            json!({
                "name": string, "prompt": string,
                "size": size,
                "references": { "type": "array", "items": string },
                "folder": folder
            }),
            json!(["name", "prompt"]),
        ),
        AgentToolName::SaveAsset => (
            "Hand in the files you made for one asset; take says which one is kept (from 0)."
                .to_owned(),
            json!({
                "name": string,
                "files": { "type": "array", "items": string },
                "take": { "type": "integer", "minimum": 0 },
                "way": { "type": "string", "enum": ["code", "tool"] },
                "folder": folder, "description": line
            }),
            json!(["name", "files"]),
        ),
        AgentToolName::OpenContext => (
            "Read the project's context: with no name, the list of its context files and specifications; with a name, that file's text or that specification."
                .to_owned(),
            json!({ "name": string }),
            json!([]),
        ),
        AgentToolName::StateGet
        | AgentToolName::StateSet
        | AgentToolName::HostModuleTool
        | AgentToolName::PluginTool
        | AgentToolName::CoordinatorCommand => (
            "Not served by this daemon yet.".to_owned(),
            json!({}),
            json!([]),
        ),
    };
    json!({
        "name": tool_to_str(tool),
        "description": description,
        "inputSchema": { "type": "object", "properties": properties, "required": required }
    })
}

/// The `tools/list` entry of `task_progress`, which every ticket is offered (FTR-LIVE).
fn task_progress_def() -> Value {
    let count = json!({ "type": "integer", "minimum": 0 });
    // A flat object with a `type`: a client that rewrites a schema for a narrower dialect keeps
    // it. The type in Rust refuses a `tool_call` without `tool_name`, with a reason.
    json!({
        "name": TASK_PROGRESS_TOOL_NAME,
        "description": "Say what this run is doing now. It is shown live, at most twice a second, and never stored.",
        "inputSchema": { "type": "object", "required": [], "properties": {
            "state": { "type": "object", "description": "Thinking, writing, or calling the tool named.", "properties": {
                "kind": { "type": "string", "enum": ["thinking", "writing", "tool_call"] },
                "tool_name": { "type": "string", "description": "Needed when kind is tool_call." }
            }, "required": ["kind"] },
            "last_action": { "type": "string", "description": "One line; longer text is cut." },
            "reported_tokens": { "type": "object", "description": "Tokens used so far in this run: the running total.",
                "properties": { "input_tokens": count, "output_tokens": count }, "required": ["input_tokens", "output_tokens"] },
            "model_turns": count
        } }
    })
}

/// The `tools/list` entries of `task_sub_started` and `task_sub_ended`, whose arguments are
/// `SubAgentStart` and `SubAgentEnd`, offered to every ticket beside `task_progress`.
fn task_sub_defs() -> [Value; 2] {
    let (string, count) = (
        json!({ "type": "string" }),
        json!({ "type": "integer", "minimum": 0 }),
    );
    let cli_ref = json!({ "type": "string", "description": "Your own id for the sub-agent, unique in this run." });
    let tokens = json!({ "type": "object", "description": "Its whole usage at its end; leave out what you do not know.", "properties": {
        "input_tokens": count, "output_tokens": count, "cached_input_tokens": count,
        "cache_write_tokens": count, "reasoning_tokens": count, "total_tokens": count,
        "cost_usd": { "type": "number", "minimum": 0 }
    } });
    let def = |name: &str, description: &str, properties: Value| {
        json!({ "name": name, "description": description,
            "inputSchema": { "type": "object", "required": ["cli_ref"], "properties": properties } })
    };
    [
        def(
            TASK_SUB_STARTED_TOOL_NAME,
            "Say that this run started a sub-agent. It is shown live and kept with this run.",
            json!({
                "cli_ref": cli_ref,
                "parent_cli_ref": { "type": "string", "description": "The cli_ref of the sub-agent that started it; leave out when this run did." },
                "kind": string, "name": string,
                "task": { "type": "string", "description": "What it is asked to do, in one line." },
                "prompt": string,
                "mode": { "type": "string", "enum": ["sync", "background"] },
                "model": string
            }),
        ),
        def(
            TASK_SUB_ENDED_TOOL_NAME,
            "Say that a sub-agent of this run ended, with what it gave back and what it used.",
            json!({
                "cli_ref": cli_ref,
                "ok": { "type": "boolean", "description": "false when it failed." },
                "result": string, "tokens": tokens, "model": string
            }),
        ),
    ]
}

async fn mcp_post(State(state): State<AppState>, headers: HeaderMap, body: Bytes) -> Response {
    let unauthorized = || {
        status_error(
            StatusCode::UNAUTHORIZED,
            "UNAUTHORIZED",
            "Missing, unknown or expired run ticket",
        )
    };
    let Some(ticket) = bearer(&headers) else {
        return unauthorized();
    };
    let Some(ctx) = state.tool_service.context(ticket) else {
        return unauthorized();
    };
    let Ok(req) = serde_json::from_slice::<Value>(&body) else {
        return rpc_err(Value::Null, -32700, "Parse error");
    };
    let id = req.get("id").cloned().unwrap_or(Value::Null);
    let method = req.get("method").and_then(Value::as_str);
    if req.get("jsonrpc").and_then(Value::as_str) != Some("2.0") || method.is_none() {
        return rpc_err(id, -32600, "Invalid Request");
    }
    if id.is_null() {
        return StatusCode::ACCEPTED.into_response();
    }
    match method.unwrap_or_default() {
        "initialize" => rpc_ok(
            id,
            json!({
                "protocolVersion": "2024-11-05",
                "capabilities": { "tools": { "listChanged": false } },
                "serverInfo": { "name": "prometheon-tools", "version": env!("CARGO_PKG_VERSION") }
            }),
        ),
        "ping" => rpc_ok(id, json!({})),
        "tools/list" => {
            let tools: Vec<Value> = SERVED_TOOLS
                .iter()
                .filter(|tool| ctx.grants.tools.contains(tool))
                .map(|tool| tool_def(*tool))
                .collect();
            // A host module's tools, only where its plugin is on for this node. As at
            // `tools/call`, the app's own name wins: a module tool named so is never listed.
            let kind = crate::plugin_modules::run_kind(ctx.kind);
            let modules =
                (state.tool_service.host_modules).tool_specs(&ctx.run_id, &ctx.node_id, kind);
            let own_names = [
                TASK_PROGRESS_TOOL_NAME,
                TASK_SUB_STARTED_TOOL_NAME,
                TASK_SUB_ENDED_TOOL_NAME,
            ];
            let modules = modules
                .into_iter()
                .filter(|t| !own_names.contains(&t.name.as_str()));
            let modules = modules.map(|t| {
                json!({ "name": t.name, "description": t.description, "inputSchema": t.input_schema })
            });
            let own = std::iter::once(task_progress_def()).chain(task_sub_defs());
            let tools: Vec<Value> = tools.into_iter().chain(modules).chain(own).collect();
            rpc_ok(id, json!({ "tools": tools }))
        }
        "tools/call" => {
            let params = req.get("params").cloned().unwrap_or(Value::Null);
            let Some(name) = params.get("name").and_then(Value::as_str) else {
                return rpc_err(id, -32602, "Invalid params");
            };
            let args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            let service = &state.tool_service;
            let result = match serde_json::from_value::<AgentToolName>(json!(name)) {
                // Every ticket's own progress line, before any tool: no grant, no row, no event.
                _ if name == TASK_PROGRESS_TOOL_NAME => service.task_progress(ticket, args),
                // The sub-agents of its own run: no grant and no tool call row either.
                _ if name == TASK_SUB_STARTED_TOOL_NAME => service.task_sub_started(ticket, args),
                _ if name == TASK_SUB_ENDED_TOOL_NAME => service.task_sub_ended(ticket, args),
                // The helper's plugin form: a tool of a plugin that is on for this node.
                Ok(AgentToolName::PluginTool) => {
                    let (ws, data) = (&state.workspaces, &state.data_dir);
                    service.call_plugin(ws, data, ticket, args).await
                }
                Ok(tool) => service.call(&state.workspaces, ticket, tool, args).await,
                // Not a built-in tool: a host module tool offered to this node, if any.
                Err(_) => match service
                    .call_module(&state.workspaces, &state.data_dir, ticket, name, args)
                    .await
                {
                    Some(result) => result,
                    None => return rpc_err(id, -32601, format!("Unknown tool '{name}'")),
                },
            };
            match result {
                Ok(reply) => rpc_ok(id, tool_result(reply)),
                Err(ToolCallError::Unauthorized) => unauthorized(),
                Err(ToolCallError::Forbidden(_)) => status_error(
                    StatusCode::FORBIDDEN,
                    "TOOL_NOT_GRANTED",
                    &format!("This run was not granted the tool '{name}'"),
                ),
                Err(ToolCallError::Internal(err)) => err.into_response(),
            }
        }
        other => rpc_err(id, -32601, format!("Method '{other}' not found")),
    }
}

async fn list_tool_calls(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Vec<ToolCallRecord>>, Spec002ApiError> {
    let workspaces = state
        .db
        .list_workspaces()
        .await
        .map_err(|err| DaemonError::Database(err.to_string()))?;
    let mut out = Vec::new();
    for entry in workspaces {
        if let WorkspaceLookup::Open(store) = state.workspaces.lookup(&entry.root_path).await? {
            out.extend(store.db().list_tool_calls(&id).await?);
        }
    }
    Ok(Json(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_asset_tool_schemas_show_their_optional_arguments() {
        let both: &[&str] = &["folder", "description"];
        for (tool, keys) in [
            (AgentToolName::FillTemplate, both),
            (AgentToolName::SaveAsset, both),
            (AgentToolName::MakePicture, &["folder"]),
            (AgentToolName::AskForPicture, &["folder"]),
        ] {
            let schema = &tool_def(tool)["inputSchema"];
            for key in keys {
                let required = schema["required"].as_array().cloned().unwrap_or_default();
                assert!(
                    schema["properties"][key]["type"] == "string",
                    "{tool:?} {key}"
                );
                assert!(!required.contains(&json!(key)), "{tool:?} {key}");
            }
        }
    }
}
