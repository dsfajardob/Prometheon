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
use flow_contracts::{AgentToolName, ToolCallRecord};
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

fn bearer(headers: &HeaderMap) -> Option<&str> {
    let mut values = headers.get_all(header::AUTHORIZATION).iter();
    let (Some(value), None) = (values.next(), values.next()) else {
        return None;
    };
    let (scheme, token) = value.to_str().ok()?.trim().split_once(' ')?;
    let token = token.trim();
    (scheme.eq_ignore_ascii_case("bearer") && !token.is_empty()).then_some(token)
}

fn status_error(status: StatusCode, code: &str, message: &str) -> Response {
    (status, Json(json!({ "code": code, "message": message }))).into_response()
}

fn rpc_ok(id: Value, result: Value) -> Response {
    Json(json!({ "jsonrpc": "2.0", "id": id, "result": result })).into_response()
}

fn rpc_err(id: Value, code: i64, message: impl Into<String>) -> Response {
    let error = json!({ "code": code, "message": message.into() });
    Json(json!({ "jsonrpc": "2.0", "id": id, "error": error })).into_response()
}

fn tool_result(reply: ToolReply) -> Value {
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
    let (description, properties, required) = match tool {
        AgentToolName::SubmitOutput => (
            "Hand in this step's output once, in the shape its kind calls for.",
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
        AgentToolName::SaveArtifact => (
            "Write a text file at a path relative to the workspace and record it as an artifact.",
            json!({
                "path": string,
                "text": string,
                "type": { "type": "string", "enum": ["document", "plan", "brief", "code_diff", "test_report", "review", "log_bundle", "image", "structured_output", "attachment"] }
            }),
            json!(["path", "text"]),
        ),
        AgentToolName::GetArtifact => (
            "Read a text file (up to 1 MiB) at a path relative to the workspace.",
            json!({ "path": string }),
            json!(["path"]),
        ),
        AgentToolName::AskAgent => (
            "Consult a peer agent of this step and wait for its answer; pass conversation_id from an earlier answer to follow up.",
            json!({ "agent_id": string, "question": string, "conversation_id": string }),
            json!(["agent_id", "question"]),
        ),
        AgentToolName::ReportKpi => (
            "Report a named KPI value for the current session round; may be called any number of times.",
            json!({
                "name": string,
                "value": {},
                "unit": string
            }),
            json!(["name", "value"]),
        ),
        AgentToolName::ListTemplates => (
            "List the templates you may fill: each one's id, what it draws and its values.",
            json!({}),
            json!([]),
        ),
        AgentToolName::FillTemplate => (
            "Make an SVG file from a template: it is written at <your asset folder>/<name>.svg.",
            json!({
                "template_id": string,
                "name": { "type": "string", "description": "1 to 80 letters, digits, '-' or '_'." },
                "values": { "type": "object", "additionalProperties": string }
            }),
            json!(["template_id", "name"]),
        ),
        AgentToolName::MakePicture => (
            "Say which picture you make with your own CLI's picture maker; hand its files in with save_asset.",
            json!({
                "name": string, "prompt": string, "seed": string,
                "size": size,
                "references": { "type": "array", "items": string }
            }),
            json!(["name", "prompt"]),
        ),
        AgentToolName::AskForPicture => (
            "Ask the person to make a picture, then stop: you are run again when it is there.",
            json!({
                "name": string, "prompt": string,
                "size": size,
                "references": { "type": "array", "items": string }
            }),
            json!(["name", "prompt"]),
        ),
        AgentToolName::SaveAsset => (
            "Hand in the files you made for one asset; take says which one is kept (from 0).",
            json!({
                "name": string,
                "files": { "type": "array", "items": string },
                "take": { "type": "integer", "minimum": 0 },
                "way": { "type": "string", "enum": ["code", "tool"] }
            }),
            json!(["name", "files"]),
        ),
        AgentToolName::AskUser
        | AgentToolName::StateGet
        | AgentToolName::StateSet
        | AgentToolName::OpenContext
        | AgentToolName::HostModuleTool
        | AgentToolName::PluginTool => ("Not served by this daemon yet.", json!({}), json!([])),
    };
    json!({
        "name": tool_to_str(tool),
        "description": description,
        "inputSchema": { "type": "object", "properties": properties, "required": required }
    })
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
            // A host module's tools, only where its plugin is on for this node.
            let kind = crate::plugin_modules::run_kind(ctx.kind);
            let modules =
                (state.tool_service.host_modules).tool_specs(&ctx.run_id, &ctx.node_id, kind);
            let modules = modules.into_iter().map(|t| {
                json!({ "name": t.name, "description": t.description, "inputSchema": t.input_schema })
            });
            let tools: Vec<Value> = tools.into_iter().chain(modules).collect();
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
