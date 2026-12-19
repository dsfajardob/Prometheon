#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! Ephemeral in-memory ticket store and `POST /api/builder/mcp` JSON-RPC 2.0 server (HC2, HC8).

use std::{collections::*, path::*, sync::Arc, time::*};

use axum::{
    Json, Router,
    body::Bytes,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::post,
};
use flow_contracts::*;
use flow_engine::{TurnRoundFlowEngine, builder_draft::*, library_scan::*};
use serde_json::{Value, json};
use tokio::sync::RwLock;

use crate::{
    agent_configs::*,
    definitions::ensure_no_secret,
    flow_configs::*,
    library_db::{InstalledPluginExclusions, LibraryConfigStore},
    library_fetch::walk_library_files,
    projects_routes::*,
    routes::AppState,
    workspace_stores::*,
};

pub const DEFAULT_MAX_TOOL_ROUNDS: u32 = 30;
pub const DEFAULT_TICKET_TTL: Duration = Duration::from_secs(1800);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BuilderRunTicket {
    pub workspace_path: PathBuf,
    pub chat_id: BuilderChatId,
    pub draft_id: BuilderDraftId,
    pub max_tool_rounds: u32,
    pub used_rounds: u32,
    pub expires_at: Instant,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BuilderTicketError {
    InvalidOrExpired,
    RoundLimitExceeded { used: u32, max: u32 },
}

/// Ephemeral in-memory store for Builder MCP run tickets (never persisted or logged).
#[derive(Clone, Default)]
pub struct BuilderTokenStore {
    tickets: Arc<RwLock<HashMap<String, BuilderRunTicket>>>,
    summaries: Arc<RwLock<HashMap<String, Vec<BuilderToolCallSummary>>>>,
}

impl BuilderTokenStore {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn issue_ticket(
        &self,
        workspace_path: PathBuf,
        chat_id: BuilderChatId,
        draft_id: BuilderDraftId,
        max_rounds: Option<u32>,
        ttl: Option<Duration>,
    ) -> String {
        let now = Instant::now();
        let (a, b) = (uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple());
        let tok = format!("bmc_{a}{b}");
        let max_tool_rounds = max_rounds.unwrap_or(DEFAULT_MAX_TOOL_ROUNDS);
        let expires_at = now + ttl.unwrap_or(DEFAULT_TICKET_TTL);
        let ticket = BuilderRunTicket {
            workspace_path,
            chat_id,
            draft_id,
            max_tool_rounds,
            used_rounds: 0,
            expires_at,
        };
        let mut g = self.tickets.write().await;
        g.retain(|_, v| v.expires_at > now);
        g.insert(tok.clone(), ticket);
        tok
    }

    pub async fn revoke_ticket(&self, tok: &str) -> bool {
        let rm = self.tickets.write().await.remove(tok).is_some();
        self.summaries.write().await.remove(tok);
        rm
    }

    pub async fn record_tool_summary(&self, tok: &str, sum: BuilderToolCallSummary) {
        self.summaries
            .write()
            .await
            .entry(tok.to_owned())
            .or_default()
            .push(sum);
    }

    pub async fn revoke_ticket_with_summaries(&self, tok: &str) -> Vec<BuilderToolCallSummary> {
        let _ = self.tickets.write().await.remove(tok);
        self.summaries.write().await.remove(tok).unwrap_or_default()
    }

    pub async fn authenticate(&self, tok: &str) -> Option<BuilderRunTicket> {
        let now = Instant::now();
        if let Some(t) = self
            .tickets
            .read()
            .await
            .get(tok)
            .filter(|t| t.expires_at > now)
        {
            return Some(t.clone());
        }
        let mut g = self.tickets.write().await;
        if g.get(tok).is_some_and(|t| t.expires_at <= now) {
            g.remove(tok);
        }
        None
    }

    pub async fn consume_round(&self, tok: &str) -> Result<BuilderRunTicket, BuilderTicketError> {
        let now = Instant::now();
        let mut g = self.tickets.write().await;
        let t = g.get_mut(tok).ok_or(BuilderTicketError::InvalidOrExpired)?;
        if t.expires_at <= now {
            g.remove(tok);
            return Err(BuilderTicketError::InvalidOrExpired);
        }
        if t.used_rounds >= t.max_tool_rounds {
            return Err(BuilderTicketError::RoundLimitExceeded {
                used: t.used_rounds,
                max: t.max_tool_rounds,
            });
        }
        t.used_rounds += 1;
        Ok(t.clone())
    }
}

pub fn builder_mcp_router() -> Router<AppState> {
    Router::new().route("/builder/mcp", post(mcp_post))
}

fn hdr_one<'a>(h: &'a HeaderMap, k: &str) -> Result<Option<&'a str>, ()> {
    let mut it = h.get_all(k).iter();
    match (it.next(), it.next()) {
        (Some(v), None) => v.to_str().map(Some).map_err(|_| ()),
        (None, None) => Ok(None),
        _ => Err(()),
    }
}

fn extract_ticket(h: &HeaderMap) -> Option<String> {
    let auth = hdr_one(h, "authorization").ok()?;
    let bearer = match auth {
        Some(r) => {
            let (s, t) = r.trim().split_once(' ')?;
            (s.eq_ignore_ascii_case("bearer") && !t.trim().is_empty()).then(|| t.trim().into())?
        }
        None => String::new(),
    };
    let custom = hdr_one(h, "x-builder-token")
        .ok()?
        .map(|s| s.trim().to_owned());
    if custom.as_deref() == Some("") {
        return None;
    }
    match (bearer.is_empty(), custom) {
        (false, Some(c)) => (bearer == c).then_some(c),
        (false, None) => Some(bearer),
        (true, Some(c)) => Some(c),
        (true, None) => None,
    }
}

fn unauth(msg: &str) -> Response {
    (
        StatusCode::UNAUTHORIZED,
        Json(json!({ "code": "UNAUTHORIZED", "message": msg })),
    )
        .into_response()
}
fn rpc_ok(id: Option<Value>, res: Value) -> Response {
    Json(json!({ "jsonrpc": "2.0", "id": id.unwrap_or(Value::Null), "result": res }))
        .into_response()
}
fn rpc_err(id: Option<Value>, code: i64, msg: impl Into<String>) -> Response {
    let e = json!({ "code": code, "message": msg.into() });
    Json(json!({ "jsonrpc": "2.0", "id": id.unwrap_or(Value::Null), "error": e })).into_response()
}
fn tool_reply(payload: Value, is_err: bool) -> Value {
    let text = serde_json::to_string(&payload).unwrap_or_else(|_| "{}".into());
    json!({ "content": [{ "type": "text", "text": text }], "structuredContent": payload, "isError": is_err })
}

async fn mcp_post(State(st): State<AppState>, headers: HeaderMap, body: Bytes) -> Response {
    let Some(tok) = extract_ticket(&headers) else {
        return unauth("Missing builder ticket");
    };
    if st.builder_tokens.authenticate(&tok).await.is_none() {
        return unauth("Invalid or expired ticket");
    }
    let Ok(req) = serde_json::from_slice::<Value>(&body) else {
        return rpc_err(None, -32700, "Parse error");
    };
    let id = req.get("id").cloned().filter(|v| !v.is_null());
    let Some(m) = req.get("method").and_then(Value::as_str) else {
        return rpc_err(id, -32600, "Invalid Request");
    };
    if req.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return rpc_err(id, -32600, "Invalid Request");
    }
    if id.is_none() {
        return StatusCode::ACCEPTED.into_response();
    }
    match m {
        "initialize" => rpc_ok(
            id,
            json!({
                "protocolVersion": "2024-11-05", "capabilities": { "tools": { "listChanged": false } },
                "serverInfo": { "name": "prometheon-builder-mcp", "version": env!("CARGO_PKG_VERSION") }
            }),
        ),
        "ping" => rpc_ok(id, json!({})),
        "tools/list" => rpc_ok(id, json!({ "tools": tool_defs() })),
        "tools/call" => {
            let p = req.get("params").cloned().unwrap_or(Value::Null);
            let Some(name) = p.get("name").and_then(Value::as_str) else {
                return rpc_err(id, -32602, "Invalid params");
            };
            let args = p.get("arguments").cloned().unwrap_or_else(|| json!({}));
            let ticket = match st.builder_tokens.consume_round(&tok).await {
                Ok(t) => t,
                Err(BuilderTicketError::InvalidOrExpired) => return unauth("Invalid or expired"),
                Err(BuilderTicketError::RoundLimitExceeded { used, max }) => {
                    return rpc_err(
                        id,
                        -32000,
                        format!("Max tool rounds reached ({used}/{max})"),
                    );
                }
            };
            match exec_tool(&st, &ticket, name, args).await {
                Ok(Some(v)) => {
                    let s = v
                        .get("step")
                        .and_then(|x| x.get("label"))
                        .and_then(Value::as_str);
                    let sum = BuilderToolCallSummary {
                        tool_name: name.into(),
                        summary: s.unwrap_or("ok").into(),
                        succeeded: true,
                    };
                    st.builder_tokens
                        .record_tool_summary(&tok, sum.clone())
                        .await;
                    st.builder_streams
                        .publish(
                            &ticket.chat_id,
                            &json!({ "type": "tool_summary", "summary": sum }),
                        )
                        .await;
                    rpc_ok(id, tool_reply(v, false))
                }
                Err(msg) => {
                    let sum = BuilderToolCallSummary {
                        tool_name: name.into(),
                        summary: msg.clone(),
                        succeeded: false,
                    };
                    st.builder_tokens
                        .record_tool_summary(&tok, sum.clone())
                        .await;
                    st.builder_streams
                        .publish(
                            &ticket.chat_id,
                            &json!({ "type": "tool_summary", "summary": sum }),
                        )
                        .await;
                    rpc_ok(id, tool_reply(json!({ "error": msg }), true))
                }
                Ok(None) => rpc_err(id, -32601, format!("Unknown builder MCP tool '{name}'")),
            }
        }
        other => rpc_err(id, -32601, format!("Method '{other}' not found")),
    }
}

fn tool_defs() -> Value {
    let emp = json!({ "type": "object", "properties": {}, "additionalProperties": false });
    let id_s = |k: &str| json!({ "type": "object", "properties": { k: { "type": "string" } }, "required": [k] });
    let dr_s = |k: &str| json!({ "type": "object", "properties": { "config": { "type": "object" }, k: { "type": "string" }, "is_new": { "type": "boolean" }, "base_revision": { "type": "integer" }, "rationale": { "type": "string" }, "label": { "type": "string" }, "remove": { "type": "boolean" } } });
    const SPEC: &str = "list_agents,get_agent:agent_id,list_flows,get_flow:flow_id,list_templates,list_models,list_library,read_draft,draft_agent*agent_id,draft_flow*flow_id,validate_draft";
    Value::Array(
        SPEC.split(',')
            .map(|entry| {
                let (name, schema) = if let Some((n, k)) = entry.split_once(':') {
                    (n, id_s(k))
                } else if let Some((n, k)) = entry.split_once('*') {
                    (n, dr_s(k))
                } else {
                    (entry, emp.clone())
                };
                json!({ "name": name, "description": name, "inputSchema": schema })
            })
            .collect(),
    )
}

async fn resolve_pid(st: &AppState, ws: &Path) -> Result<Option<ProjectId>, String> {
    let canon = tokio::fs::canonicalize(ws)
        .await
        .unwrap_or_else(|_| ws.to_path_buf());
    for e in st.db.list_workspaces().await.map_err(|e| e.to_string())? {
        let ec = tokio::fs::canonicalize(&e.root_path)
            .await
            .unwrap_or_else(|_| e.root_path.clone());
        if e.root_path == ws || ec == canon {
            return Ok(Some(e.id));
        }
    }
    Ok(None)
}

async fn load_agents(
    st: &AppState,
    pid: Option<&ProjectId>,
) -> Result<BTreeMap<AgentId, AgentProfile>, String> {
    Ok(list_agents_for_scope(st, pid)
        .await
        .map_err(|e| format!("{e:?}"))?
        .into_iter()
        .map(|a| (a.id.clone(), a))
        .collect())
}

async fn validate_snap(
    st: &AppState,
    ws: &Path,
    snap: &BuilderDraftSnapshot,
    ex: &BTreeMap<AgentId, AgentProfile>,
) -> ValidateFlowResponse {
    let harnesses = st
        .harness_registry
        .descriptors()
        .into_iter()
        .map(|d| (d.harness_id.clone(), d))
        .collect();
    let installed = st
        .detection_cache
        .get()
        .await
        .into_iter()
        .filter(|d| d.installed)
        .map(|d| d.harness_id)
        .collect();
    let sp = WorkspacePaths::of(ws).settings_file;
    let mut dis = BTreeSet::new();
    for df in &snap.flows {
        dis.extend(read_disabled_nodes_for_flow(&sp, &df.flow_id).await);
    }
    validate_builder_draft(
        snap,
        &BuilderValidationContext {
            existing_agents: ex,
            harnesses: &harnesses,
            installed_harnesses: &installed,
            disabled_nodes: &dis,
        },
    )
}

async fn list_library_ro(st: &AppState, ws: &Path) -> Result<Vec<LibraryScannedItem>, String> {
    let store = LibraryConfigStore::new(&st.data_dir);
    let cfg = store.load().map_err(|e| e.to_string())?;
    let installed = InstalledPluginExclusions::of(&cfg);
    let builtins = store.discover_builtin_plugin_sources();
    let b_ids: HashSet<_> = builtins.iter().map(|(s, _)| s.id.clone()).collect();
    let srcs = cfg
        .sources
        .into_iter()
        .filter(|s| !b_ids.contains(&s.id) && !installed.source_ids.contains(&s.id))
        .chain(builtins.into_iter().map(|(s, _)| s));
    let descs = st.harness_registry.descriptors();
    let caps: BTreeMap<_, _> = descs
        .iter()
        .map(|d| (d.harness_id.clone(), d.capabilities))
        .collect();
    let plug_s: HashSet<String> = std::fs::read_to_string(WorkspacePaths::of(ws).settings_file)
        .ok()
        .and_then(|r| serde_json::from_str::<ProjectSettingsFile>(&r).ok())
        .map(|p| p.enabled_plugins.into_iter().collect())
        .unwrap_or_default();
    let mut items = Vec::new();
    for src in srcs {
        let dir = (src.kind == LibrarySourceKind::GitHub)
            .then(|| WorkspacePaths::of(ws).library_source_dir(&src.id))
            .flatten()
            .or_else(|| {
                (src.kind != LibrarySourceKind::LocalMcp).then(|| PathBuf::from(&src.location))
            })
            .filter(|p| p.is_dir());
        let Some((files, _)) =
            dir.and_then(|d| walk_library_files(&d, src.subpath.as_deref()).ok())
        else {
            continue;
        };
        let en: HashSet<_> = src.enabled_item_ids.iter().collect();
        for mut it in scan_library_tree(&src.id, &files, &descs, &caps).0 {
            if installed.excludes(&it.source_id, it.plugin_manifest.as_ref()) {
                continue;
            }
            it.enabled = en.contains(&it.id)
                || it
                    .plugin_manifest
                    .as_ref()
                    .is_some_and(|m| plug_s.contains(&m.plugin_id));
            items.push(it);
        }
    }
    let sup: Vec<_> = descs
        .iter()
        .map(|d| compute_cli_support(LibraryItemKind::McpServer, &d.harness_id, &d.capabilities))
        .collect();
    for m in cfg.local_mcp_servers {
        let preview = Some(format!("{} {}", m.command, m.args.join(" ")).trim().into());
        let desc = format!("Local MCP ({})", m.command);
        items.push(LibraryScannedItem {
            rel_path: format!("local-mcp/{}", m.id),
            usage_count: 0,
            content_preview: preview,
            id: m.id,
            source_id: LibrarySourceId::new("local_mcp"),
            kind: LibraryItemKind::McpServer,
            name: m.name,
            description: desc,
            env_names: m.env_names,
            warnings: vec![LibraryWarningKind::RunsLocalProcess],
            enabled: m.enabled,
            cli_support: sup.clone(),
            plugin_manifest: None,
        });
    }
    Ok(items)
}

fn opt_str(args: &Value, k: &str) -> Option<String> {
    args.get(k)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}
fn req_str(args: &Value, k: &str) -> Result<String, String> {
    opt_str(args, k).ok_or_else(|| format!("{k} required"))
}

async fn exec_tool(
    st: &AppState,
    ticket: &BuilderRunTicket,
    name: &str,
    args: Value,
) -> Result<Option<Value>, String> {
    let pid = resolve_pid(st, &ticket.workspace_path).await?;
    Ok(Some(match name {
        "list_agents" => {
            let mut list: Vec<_> = load_agents(st, pid.as_ref()).await?.into_values().collect();
            list.sort_by(|a, b| {
                a.name
                    .to_lowercase()
                    .cmp(&b.name.to_lowercase())
                    .then_with(|| a.id.cmp(&b.id))
            });
            json!({ "agents": list })
        }
        "get_agent" => {
            let aid = AgentId::new(req_str(&args, "agent_id")?);
            let reg = st.harness_registry.as_ref();
            match find_agent_location(st, &aid, false)
                .await
                .map_err(|e| format!("{e:?}"))?
            {
                WorkspaceSearch::Found((_, a)) => {
                    json!({ "agent": a, "config": export_agent_config_file(&a, reg).or_else(|| export_custom_program_config_file(&a)) })
                }
                WorkspaceSearch::NotFound => return Err(format!("Agent '{aid}' not found")),
                WorkspaceSearch::Unavailable(u) => {
                    return Err(format!("Workspace unavailable: {}", u.len()));
                }
            }
        }
        "list_flows" => json!({ "flows": st.db.list_flows().await.map_err(|e| e.to_string())? }),
        "get_flow" => {
            let fid = FlowId::new(req_str(&args, "flow_id")?);
            let flow = st
                .db
                .get_flow(&fid)
                .await
                .map_err(|e| e.to_string())?
                .ok_or_else(|| format!("Flow '{fid}' not found"))?;
            json!({ "flow": flow, "config": TurnRoundFlowEngine.extract_config_file(&flow, false).ok() })
        }
        "list_templates" => {
            json!({ "templates": list_flow_template_graphs(&st.data_dir).await.map_err(|e| e.to_string())? })
        }
        "list_models" => {
            json!({ "harnesses": build_harness_overviews(st.harness_registry.descriptors(), st.detection_cache.get().await) })
        }
        "list_library" => json!({ "items": list_library_ro(st, &ticket.workspace_path).await? }),
        "read_draft" | "validate_draft" => {
            let WorkspaceLookup::Open(store) = st
                .workspaces
                .lookup(&ticket.workspace_path)
                .await
                .map_err(|e| e.to_string())?
            else {
                return Err("Workspace store unavailable".into());
            };
            let draft = store
                .db()
                .get_draft(&ticket.draft_id)
                .await
                .map_err(|e| e.to_string())?
                .ok_or("Draft not found")?;
            let val = validate_snap(
                st,
                &ticket.workspace_path,
                &draft.current,
                &load_agents(st, pid.as_ref()).await?,
            )
            .await;
            if name == "read_draft" {
                json!({ "draft": draft, "validation": val })
            } else {
                json!({ "draft_id": draft.id, "validation": val })
            }
        }
        "draft_agent" | "draft_flow" => {
            draft_patch_tool(st, ticket, pid.as_ref(), args, name == "draft_agent").await?
        }
        _ => return Ok(None),
    }))
}

async fn draft_patch_tool(
    st: &AppState,
    ticket: &BuilderRunTicket,
    pid: Option<&ProjectId>,
    args: Value,
    is_agent: bool,
) -> Result<Value, String> {
    let existing = load_agents(st, pid).await?;
    let remove = args.get("remove").and_then(Value::as_bool).unwrap_or(false);
    let (rat, lbl_in) = (opt_str(&args, "rationale"), opt_str(&args, "label"));
    let is_new_arg = args.get("is_new").and_then(Value::as_bool);
    let base_rev = args
        .get("base_revision")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok());
    let (patch, label) = match (is_agent, remove) {
        (true, true) => {
            let aid = AgentId::new(req_str(&args, "agent_id")?);
            (
                BuilderDraftPatch::RemoveAgent(aid.clone()),
                lbl_in.unwrap_or_else(|| format!("Remove draft agent '{aid}'")),
            )
        }
        (false, true) => {
            let fid = FlowId::new(req_str(&args, "flow_id")?);
            (
                BuilderDraftPatch::RemoveFlow(fid.clone()),
                lbl_in.unwrap_or_else(|| format!("Remove draft flow '{fid}'")),
            )
        }
        (true, false) => {
            let raw = args.get("config").cloned().ok_or("config required")?;
            let cfg: AgentConfigFile =
                serde_json::from_value(raw).map_err(|e| format!("Invalid AgentConfigFile: {e}"))?;
            ensure_no_secret(&cfg).map_err(|e| e.message)?;
            validate_safe_agent_id(&cfg.agent_id).map_err(|e| e.to_string())?;
            let is_new = is_new_arg.unwrap_or_else(|| !existing.contains_key(&cfg.agent_id));
            let lbl = lbl_in.unwrap_or_else(|| format!("Draft agent '{}'", cfg.name));
            let da = BuilderDraftAgent {
                agent_id: cfg.agent_id.clone(),
                config: cfg,
                base_revision: base_rev,
                is_new,
            };
            (BuilderDraftPatch::UpsertAgent(da, rat), lbl)
        }
        (false, false) => {
            let raw = args.get("config").cloned().ok_or("config required")?;
            ensure_no_secret(&raw).map_err(|e| e.message)?;
            if !detect_raw_command_nodes_in_json(&raw).is_empty() {
                return Err("Raw command nodes disallowed".into());
            }
            let cfg: FlowConfigFile =
                serde_json::from_value(raw).map_err(|e| format!("Invalid FlowConfigFile: {e}"))?;
            validate_safe_flow_id(&cfg.flow_id).map_err(|e| e.to_string())?;
            let is_new = match is_new_arg {
                Some(f) => f,
                None => st
                    .db
                    .get_flow(&cfg.flow_id)
                    .await
                    .map_err(|e| e.to_string())?
                    .is_none(),
            };
            let lbl = lbl_in.unwrap_or_else(|| format!("Draft flow '{}'", cfg.name));
            let df = BuilderDraftFlow {
                flow_id: cfg.flow_id.clone(),
                config: cfg,
                base_revision: base_rev,
                is_new,
            };
            (BuilderDraftPatch::UpsertFlow(df, rat), lbl)
        }
    };
    let store = st
        .workspaces
        .open(&ticket.workspace_path)
        .await
        .map_err(|e| e.to_string())?;
    let cur = store
        .db()
        .get_draft(&ticket.draft_id)
        .await
        .map_err(|e| e.to_string())?
        .ok_or("Draft not found")?;
    let next = apply_draft_patches(
        &cur,
        &[patch],
        BuilderStepId::generate(),
        None,
        label.clone(),
        now_utc_ms(),
    );
    let (saved, step) = store
        .db()
        .save_draft_snapshot(&ticket.draft_id, next.current, label, None)
        .await
        .map_err(|e| e.to_string())?;
    st.builder_streams
        .publish(
            &ticket.chat_id,
            &json!({ "type": "draft_updated", "draft": saved }),
        )
        .await;
    let validation = validate_snap(st, &ticket.workspace_path, &saved.current, &existing).await;
    Ok(json!({ "draft": saved, "step": step, "validation": validation }))
}
