#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! HTTP/WS routes for Builder chats, drafts, save previews, and atomic definition saves.

use std::{collections::*, path::PathBuf, sync::Arc};

use axum::{
    Json, Router,
    extract::{Path as AxumPath, Query, State, ws::*},
    http::StatusCode,
    routing::{get, post},
};
use flow_contracts::{FlowEngineBackend as _, *};
use flow_engine::{TurnRoundFlowEngine, builder_draft::*};
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    agent_configs::*,
    builder_db::*,
    builder_runner::*,
    db::now_unix_ms,
    definition_history::*,
    definitions::*,
    error::{DaemonError, Spec002ApiError},
    flow_configs::*,
    projects_db::*,
    projects_routes::*,
    routes::AppState,
    stored_files::definition_file_body,
    workspace_stores::*,
};

#[derive(Debug, Default, Deserialize)]
struct BQ {
    project_id: Option<String>,
    #[serde(default)]
    include_archived: bool,
}
#[derive(Debug, Deserialize)]
struct CreateReq {
    title: String,
    project_id: Option<ProjectId>,
    orchestrator_agent_id: Option<AgentId>,
    target_flow_id: Option<FlowId>,
    target_agent_id: Option<AgentId>,
}
#[derive(Debug, Deserialize)]
struct UpdateReq {
    title: Option<String>,
    archived: Option<bool>,
    #[serde(default, deserialize_with = "dbl")]
    orchestrator_agent_id: Option<Option<AgentId>>,
    project_id: Option<ProjectId>,
}
#[derive(Debug, Deserialize)]
struct MsgReq {
    content: String,
    project_id: Option<ProjectId>,
    /// An agent for this message; `null` clears the chat's picked agent (the default CLI runs).
    #[serde(default, deserialize_with = "dbl")]
    orchestrator_agent_id: Option<Option<AgentId>>,
}
fn dbl<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    de: D,
) -> Result<Option<Option<T>>, D::Error> {
    Option::<T>::deserialize(de).map(Some)
}

pub fn builder_router() -> Router<AppState> {
    Router::new()
        .route("/builder/chats", get(list_chats).post(create_chat))
        .route(
            "/builder/chats/{id}",
            get(get_chat).patch(update_chat).delete(delete_chat),
        )
        .route("/builder/chats/{id}/messages", post(send_message))
        .route("/builder/chats/{id}/ws", get(ws_chat))
        .route(
            "/builder/drafts/{id}",
            get(get_draft).put(update_draft).delete(drop_draft),
        )
        .route("/builder/drafts/{id}/revert/{step_id}", post(revert_draft))
        .route("/builder/drafts/{id}/save-preview", get(get_save_preview))
        .route("/builder/drafts/{id}/save", post(save_draft))
}

fn opt_pid(r: Option<&str>) -> Option<ProjectId> {
    r.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ProjectId::from)
}
async fn pub_draft(st: &AppState, d: &BuilderDraft) {
    st.builder_streams
        .publish(&d.chat_id, &json!({ "type": "draft_updated", "draft": d }))
        .await;
}
async fn rb_files(w: Vec<(PathBuf, Option<String>)>) {
    for (p, prev) in w.into_iter().rev() {
        rollback_file(&p, prev.as_deref()).await;
    }
}

async fn locate(
    st: &AppState,
    pid: Option<&ProjectId>,
    w: bool,
    cid: Option<&str>,
    did: Option<&str>,
) -> Result<
    (
        WorkspaceListEntry,
        Arc<WorkspaceStore>,
        Option<BuilderChat>,
        Option<BuilderDraft>,
    ),
    Spec002ApiError,
> {
    let entries = match pid {
        Some(id) => vec![
            st.db
                .get_workspace(id)
                .await?
                .ok_or_else(|| Spec002ApiError::not_found(format!("Project '{id}' not found")))?,
        ],
        None => st.db.list_workspaces().await?,
    };
    for e in entries {
        let lk = if w {
            st.workspaces.lookup_for_write_search(&e.root_path).await?
        } else {
            st.workspaces.lookup(&e.root_path).await?
        };
        let WorkspaceLookup::Open(ro) = lk else {
            continue;
        };
        let c = match cid {
            Some(id) => ro.db().get_chat(&BuilderChatId::new(id)).await?,
            None => None,
        };
        let d = match did {
            Some(id) => ro.db().get_draft(&BuilderDraftId::new(id)).await?,
            None => None,
        };
        if (cid.is_some() && c.is_some()) || (did.is_some() && d.is_some()) {
            let s = if w {
                open_project_store_for_write(st, &e.root_path).await?
            } else {
                ro
            };
            return Ok((e, s, c, d));
        }
    }
    Err(Spec002ApiError::not_found("Builder item not found"))
}
async fn chat_ws(
    st: &AppState,
    pid: Option<&ProjectId>,
    id: &str,
    w: bool,
) -> Result<(WorkspaceListEntry, Arc<WorkspaceStore>, BuilderChat), Spec002ApiError> {
    let (e, s, c, _) = locate(st, pid, w, Some(id), None).await?;
    Ok((
        e,
        s,
        c.ok_or_else(|| Spec002ApiError::not_found("Builder chat not found"))?,
    ))
}
async fn draft_ws(
    st: &AppState,
    pid: Option<&ProjectId>,
    id: &str,
    w: bool,
) -> Result<(WorkspaceListEntry, Arc<WorkspaceStore>, BuilderDraft), Spec002ApiError> {
    let (e, s, _, d) = locate(st, pid, w, None, Some(id)).await?;
    Ok((
        e,
        s,
        d.ok_or_else(|| Spec002ApiError::not_found("Builder draft not found"))?,
    ))
}

async fn list_chats(
    State(st): State<AppState>,
    Query(q): Query<BQ>,
) -> Result<Json<Vec<BuilderChat>>, Spec002ApiError> {
    let entries = match opt_pid(q.project_id.as_deref()) {
        Some(id) => st.db.get_workspace(&id).await?.into_iter().collect(),
        None => st.db.list_workspaces().await?,
    };
    let mut out = Vec::new();
    for e in entries {
        if let WorkspaceLookup::Open(s) = st.workspaces.lookup(&e.root_path).await? {
            out.extend(s.db().list_chats(q.include_archived).await?);
        }
    }
    out.sort_by(|a, b| {
        b.updated_at_utc_ms
            .cmp(&a.updated_at_utc_ms)
            .then_with(|| a.id.cmp(&b.id))
    });
    Ok(Json(out))
}

async fn create_chat(
    State(st): State<AppState>,
    Query(q): Query<BQ>,
    Json(req): Json<CreateReq>,
) -> Result<(StatusCode, Json<Value>), Spec002ApiError> {
    if req.title.trim().is_empty() {
        return Err(err422("title", "required", "Chat title is required"));
    }
    let entry = match req.project_id.or_else(|| opt_pid(q.project_id.as_deref())) {
        Some(id) => st
            .db
            .get_workspace(&id)
            .await?
            .ok_or_else(|| Spec002ApiError::not_found(format!("Project '{id}' not found")))?,
        None => {
            let mut ws = st.db.list_workspaces().await?;
            if ws.len() == 1 {
                ws.remove(0)
            } else {
                return Err(err422(
                    "project_id",
                    "required",
                    "Builder chat requires a project workspace",
                ));
            }
        }
    };
    let s = open_project_store_for_write(&st, &entry.root_path).await?;
    let p = CreateBuilderChatParams {
        title: req.title.trim().into(),
        summary: None,
        orchestrator_agent_id: req.orchestrator_agent_id,
        target_flow_id: req.target_flow_id,
        target_agent_id: req.target_agent_id,
    };
    let (chat, draft) = s.db().create_chat(p).await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "chat": chat, "draft": draft })),
    ))
}

async fn get_chat(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<BQ>,
) -> Result<Json<Value>, Spec002ApiError> {
    let (_, s, chat) = chat_ws(&st, opt_pid(q.project_id.as_deref()).as_ref(), &id, false).await?;
    let msgs = s.db().list_messages(&chat.id).await?;
    let draft = match &chat.draft_id {
        Some(did) => s.db().get_draft(did).await?,
        None => None,
    };
    Ok(Json(
        json!({ "chat": chat, "messages": msgs, "draft": draft }),
    ))
}

async fn update_chat(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<BQ>,
    Json(req): Json<UpdateReq>,
) -> Result<Json<BuilderChat>, Spec002ApiError> {
    let title = match req.title.as_deref() {
        Some(t) if t.trim().is_empty() => {
            return Err(err422("title", "required", "Chat title cannot be empty"));
        }
        Some(t) => Some(t.trim().to_owned()),
        None => None,
    };
    let (_, s, chat) = chat_ws(
        &st,
        req.project_id
            .or_else(|| opt_pid(q.project_id.as_deref()))
            .as_ref(),
        &id,
        true,
    )
    .await?;
    let orch = req.orchestrator_agent_id.as_ref().map(|o| o.as_ref());
    Ok(Json(
        s.db()
            .update_chat(&chat.id, title.as_deref(), req.archived, orch)
            .await?
            .ok_or_else(|| Spec002ApiError::not_found("Builder chat not found"))?,
    ))
}

async fn delete_chat(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<BQ>,
) -> Result<StatusCode, Spec002ApiError> {
    let (_, s, chat) = chat_ws(&st, opt_pid(q.project_id.as_deref()).as_ref(), &id, true).await?;
    if !s.db().delete_chat(&chat.id).await? {
        return Err(Spec002ApiError::not_found("Builder chat not found"));
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn ws_chat(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<BQ>,
    ws: WebSocketUpgrade,
) -> Result<axum::response::Response, Spec002ApiError> {
    let (_, _, chat) = chat_ws(&st, opt_pid(q.project_id.as_deref()).as_ref(), &id, false).await?;
    let mut rx = st.builder_streams.subscribe(&chat.id).await;
    Ok(ws.on_upgrade(move |sock: WebSocket| async move {
        let (mut tx, mut wrx) = sock.split();
        loop {
            tokio::select! {
                inc = wrx.next() => if matches!(inc, None | Some(Ok(Message::Close(_)) | Err(_))) { break; },
                msg = rx.recv() => match msg {
                    Ok(f) => if tx.send(Message::Text(f.into())).await.is_err() { break; },
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        }
    }))
}

async fn send_message(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<BQ>,
    Json(req): Json<MsgReq>,
) -> Result<Json<Value>, Spec002ApiError> {
    if req.content.trim().is_empty() {
        return Err(err422("content", "required", "Message cannot be empty"));
    }
    let (_, s, chat) = chat_ws(
        &st,
        req.project_id
            .or_else(|| opt_pid(q.project_id.as_deref()))
            .as_ref(),
        &id,
        true,
    )
    .await?;
    let orch = match &req.orchestrator_agent_id {
        Some(picked) => picked.clone(),
        None => chat.orchestrator_agent_id.clone(),
    };
    if req.orchestrator_agent_id == Some(None) && chat.orchestrator_agent_id.is_some() {
        let _ = s.db().update_chat(&chat.id, None, None, Some(None)).await?;
    }
    let cli = match orch {
        Some(orch) => match find_agent_location(&st, &orch, false).await? {
            WorkspaceSearch::Found((_, a)) => BuilderCli::from_agent(&a)?,
            WorkspaceSearch::NotFound => {
                return Err(Spec002ApiError::not_found(format!(
                    "Agent '{orch}' not found"
                )));
            }
            WorkspaceSearch::Unavailable(u) => {
                return Err(WorkspaceUnavailable::many_into_api_error(&u));
            }
        },
        None => default_builder_cli(&st, &s).await?,
    };
    let _ = resolve_mcp_backend(&st, &cli)?;
    let draft = s
        .db()
        .ensure_draft_for_chat(&chat.id)
        .await?
        .ok_or_else(|| Spec002ApiError::not_found("Builder chat not found"))?;
    let (sb, old_n, ed) = (
        draft.steps.last().map(|x| x.step_id.clone()),
        draft.steps.len(),
        s.db().consume_edited_by_hand_note(&draft.id).await?,
    );
    let um_p = AppendBuilderMessageParams {
        chat_id: chat.id.clone(),
        role: BuilderMessageRole::User,
        content: req.content.clone(),
        tool_summaries: Vec::new(),
        changed_items: Vec::new(),
        step_id_before: sb.clone(),
        token_usage: None,
    };
    // Registered before the message is stored: a stop under way refuses it, and a later stop
    // ends its CLI.
    let Some(stoppable) = st.emergency_stop.loose_clis().start() else {
        let msg = "An emergency stop is under way; send the message again when it has finished.";
        return Err(Spec002ApiError::conflict(msg, Vec::new()));
    };
    let u_msg = s.db().append_message(um_p).await?;
    let message = TurnMessage {
        content: &req.content,
        edited: ed,
        stoppable: &stoppable,
    };
    let turn = run_builder_turn(&st, &s, &chat, &draft.id, &cli, message).await?;
    drop(stoppable);
    let same_cli = chat.cli_conversation_harness_id.as_ref() == Some(&cli.harness_id);
    let conv = turn
        .conv_id
        .or_else(|| chat.cli_conversation_id.clone().filter(|_| same_cli));
    let _ = s
        .db()
        .set_chat_conversation_id(&chat.id, conv.as_deref(), Some(&cli.harness_id))
        .await?;
    let latest = s.db().get_draft(&draft.id).await?;
    let changed = latest
        .as_ref()
        .map(|d| {
            d.steps
                .get(old_n..)
                .unwrap_or(&[])
                .iter()
                .map(|x| x.label.clone())
                .collect()
        })
        .unwrap_or_default();
    let am_p = AppendBuilderMessageParams {
        chat_id: chat.id.clone(),
        role: BuilderMessageRole::Assistant,
        content: turn.content,
        tool_summaries: turn.tools,
        changed_items: changed,
        step_id_before: sb,
        token_usage: turn.tokens,
    };
    let a_msg = s.db().append_message(am_p).await?;
    st.builder_streams
        .publish(
            &chat.id,
            &json!({ "type": "message_complete", "message": a_msg, "draft": latest }),
        )
        .await;
    Ok(Json(
        json!({ "user_message": u_msg, "assistant_message": a_msg, "draft": latest }),
    ))
}

/// The default CLI of the chat's project (D-064). One that cannot run Builder chat refuses with
/// its reason on `default_cli`; nothing ever runs on another CLI instead (D-065).
async fn default_builder_cli(
    st: &AppState,
    store: &WorkspaceStore,
) -> Result<BuilderCli, Spec002ApiError> {
    let project = store
        .db()
        .get_workspace_project()
        .await?
        .and_then(|r| r.settings)
        .and_then(|s| s.preferences);
    let res = crate::preferences_routes::effective_preferences(st, project.as_ref())
        .await?
        .default_cli;
    let named = res.chosen.as_ref().or(res.effective.as_ref());
    let name = named.map_or_else(
        || "No CLI".to_owned(),
        |c| {
            st.harness_registry
                .get(&c.harness_id)
                .map_or_else(|| c.harness_id.to_string(), |b| b.display_name().to_owned())
        },
    );
    if res.can_run_builder
        && let Some(c) = res.effective
    {
        return Ok(BuilderCli {
            harness_id: c.harness_id,
            model: c.model,
            effort: c.effort,
            system_prompt: String::new(),
        });
    }
    let (code, msg) = match res.status {
        DefaultCliStatus::NotInstalled => (
            "not_installed",
            format!("The default CLI {name} is not installed"),
        ),
        DefaultCliStatus::ModelUnavailable => (
            "model_unavailable",
            format!(
                "The default CLI {name} no longer offers the model {}",
                res.chosen.and_then(|c| c.model).unwrap_or_default()
            ),
        ),
        DefaultCliStatus::NoneInstalled => (
            "none_installed",
            if named.is_some() {
                format!("No CLI is installed, so the default CLI {name} cannot run")
            } else {
                "No CLI is installed. Install one, then choose it as the default CLI in Settings"
                    .to_owned()
            },
        ),
        DefaultCliStatus::Ready | DefaultCliStatus::NotSet => (
            "mcp_unsupported",
            format!("The default CLI {name} cannot run Builder chat: it has no MCP support"),
        ),
    };
    Err(err422(
        "default_cli",
        code,
        format!("{msg}. Choose another default CLI in Settings, or pick an agent for this chat."),
    ))
}

async fn get_draft(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<BQ>,
) -> Result<Json<BuilderDraft>, Spec002ApiError> {
    Ok(Json(
        draft_ws(&st, opt_pid(q.project_id.as_deref()).as_ref(), &id, false)
            .await?
            .2,
    ))
}

fn check_snap(snap: &BuilderDraftSnapshot) -> Result<(), Spec002ApiError> {
    ensure_no_secret(snap)?;
    for da in &snap.agents {
        validate_safe_agent_id(&da.agent_id)
            .map_err(|e| err422("agents", "invalid_id", e.to_string()))?;
    }
    for df in &snap.flows {
        validate_safe_flow_id(&df.flow_id)
            .map_err(|e| err422("flows", "invalid_id", e.to_string()))?;
        if !detect_raw_command_nodes_in_json(
            &serde_json::to_value(&df.config).map_err(DaemonError::from)?,
        )
        .is_empty()
        {
            return Err(err422(
                "flows",
                "raw_command_disallowed",
                "Raw command nodes are disallowed",
            ));
        }
    }
    Ok(())
}

async fn update_draft(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<BQ>,
    Json(snap): Json<BuilderDraftSnapshot>,
) -> Result<Json<BuilderDraft>, Spec002ApiError> {
    check_snap(&snap)?;
    let (_, s, d) = draft_ws(&st, opt_pid(q.project_id.as_deref()).as_ref(), &id, true).await?;
    let updated = s.db().update_draft_by_hand(&d.id, snap).await?;
    pub_draft(&st, &updated).await;
    Ok(Json(updated))
}

async fn revert_draft(
    State(st): State<AppState>,
    AxumPath((id, sid)): AxumPath<(String, String)>,
    Query(q): Query<BQ>,
) -> Result<Json<BuilderDraft>, Spec002ApiError> {
    let (_, s, d) = draft_ws(&st, opt_pid(q.project_id.as_deref()).as_ref(), &id, true).await?;
    let updated = s
        .db()
        .revert_draft_to_step(&d.id, &BuilderStepId::new(sid))
        .await?;
    pub_draft(&st, &updated).await;
    Ok(Json(updated))
}

async fn drop_draft(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<BQ>,
) -> Result<StatusCode, Spec002ApiError> {
    let (_, s, d) = draft_ws(&st, opt_pid(q.project_id.as_deref()).as_ref(), &id, true).await?;
    if !s.db().drop_draft(&d.id).await? {
        return Err(Spec002ApiError::not_found("Builder draft not found"));
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn with_ctx<R, F: FnOnce(&BuilderPreviewContext<'_>) -> R>(
    st: &AppState,
    entry: &WorkspaceListEntry,
    draft: &BuilderDraft,
    f: F,
) -> Result<R, Spec002ApiError> {
    let reg = st.harness_registry.as_ref();
    let (mut ex_a, mut a_m, mut f_m, mut dis) = (
        BTreeMap::new(),
        BTreeMap::new(),
        BTreeMap::new(),
        BTreeSet::new(),
    );
    for p in list_agents_for_scope(st, Some(&entry.id)).await? {
        let ip = p.project_id.is_some();
        let rev = agent_history_dir_for(&st.data_dir, ip.then_some(entry), &p.id)
            .map(|d| current_revision(&d))
            .unwrap_or(0);
        let cfg =
            export_agent_config_file(&p, reg).or_else(|| export_custom_program_config_file(&p));
        let sc = if ip { "project" } else { "global" }.to_owned();
        a_m.insert(
            p.id.clone(),
            ExistingTargetMeta {
                name: p.name.clone(),
                revision: rev,
                scope: sc,
                config: cfg,
            },
        );
        ex_a.insert(p.id.clone(), p);
    }
    for s in st.db.list_flows().await? {
        if let Some(g) = st.db.get_flow(&s.id).await? {
            let rev = flow_history_dir(&st.data_dir, &s.id)
                .map(|d| current_revision(&d))
                .unwrap_or(0);
            let cfg = TurnRoundFlowEngine.extract_config_file(&g, false).ok();
            f_m.insert(
                s.id.clone(),
                ExistingTargetMeta {
                    name: g.name.clone(),
                    revision: rev,
                    scope: "global".into(),
                    config: cfg,
                },
            );
        }
    }
    let sp = &WorkspacePaths::of(&entry.root_path).settings_file;
    for df in &draft.current.flows {
        dis.extend(read_disabled_nodes_for_flow(sp, &df.flow_id).await);
    }
    let hs: BTreeMap<_, _> = reg
        .descriptors()
        .into_iter()
        .map(|d| (d.harness_id.clone(), d))
        .collect();
    let inst: BTreeSet<_> = st
        .detection_cache
        .get()
        .await
        .into_iter()
        .filter(|d| d.installed)
        .map(|d| d.harness_id)
        .collect();
    let val = BuilderValidationContext {
        existing_agents: &ex_a,
        harnesses: &hs,
        installed_harnesses: &inst,
        disabled_nodes: &dis,
    };
    let declared_switches = crate::plugin_context::installed_plugin_switches(&st.data_dir);
    let declared_refs: Vec<(
        &flow_contracts::PluginId,
        &[flow_contracts::PluginAgentSwitchDef],
    )> = declared_switches
        .iter()
        .map(|(id, defs)| (id, defs.as_slice()))
        .collect();
    Ok(f(&BuilderPreviewContext {
        validation: val,
        existing_agent_configs: &a_m,
        existing_flow_configs: &f_m,
        declared_plugin_switches: &declared_refs,
    }))
}

async fn get_save_preview(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<BQ>,
) -> Result<Json<BuilderSavePreview>, Spec002ApiError> {
    let (entry, _, draft) =
        draft_ws(&st, opt_pid(q.project_id.as_deref()).as_ref(), &id, false).await?;
    Ok(Json(
        with_ctx(&st, &entry, &draft, |ctx| {
            compute_draft_preview(&draft, ctx)
        })
        .await?,
    ))
}

fn map_block(e: BuilderDraftError) -> Spec002ApiError {
    match e {
        BuilderDraftError::SaveBlocked {
            validation_errors, ..
        } if !validation_errors.is_empty() => {
            let fs = validation_errors
                .into_iter()
                .map(|x| FieldValidationError {
                    field: x.node_id.map_or_else(|| "draft".into(), |n| n.0),
                    code: x.code,
                    message: x.message,
                })
                .collect();
            Spec002ApiError::unprocessable("Builder draft validation failed", fs)
        }
        BuilderDraftError::SaveBlocked {
            unresolved_conflicts,
            ..
        } => Spec002ApiError::conflict(
            unresolved_conflicts
                .iter()
                .map(|c| c.reason.as_str())
                .collect::<Vec<_>>()
                .join("; "),
            Vec::new(),
        ),
        BuilderDraftError::StepNotFound(_)
        | BuilderDraftError::MessageStepNotFound(_)
        | BuilderDraftError::FlowCompileFailed(..) => {
            Spec002ApiError::unprocessable(e.to_string(), Vec::new())
        }
    }
}

struct SavedAgentWrite {
    profile: AgentProfile,
    config: AgentConfigFile,
    path: Option<PathBuf>,
    body: String,
    hash: String,
    is_project: bool,
}

struct SavedFlowWrite {
    graph: FlowGraph,
    config: FlowConfigFile,
    path: PathBuf,
    body: String,
    hash: String,
}

async fn save_draft(
    State(st): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<BQ>,
    Json(req): Json<BuilderSaveRequest>,
) -> Result<Json<BuilderSaveResponse>, Spec002ApiError> {
    let _wg = lock_definition_writes().await;
    let (entry, store, draft) =
        draft_ws(&st, opt_pid(q.project_id.as_deref()).as_ref(), &id, true).await?;
    check_snap(&draft.current)?;
    let (plan_r, ex_a) = with_ctx(&st, &entry, &draft, |c| {
        (
            build_atomic_save_plan(&draft, &req, c, now_utc_ms()),
            c.validation.existing_agents.clone(),
        )
    })
    .await?;
    let plan = plan_r.map_err(map_block)?;
    let (mut agents, mut flows) = (
        Vec::with_capacity(plan.agents.len()),
        Vec::with_capacity(plan.flows.len()),
    );
    for a in plan.agents {
        let (mut p, mut proj) = (a.profile, false);
        if !a.is_new
            && let Some(ex) = ex_a.get(&a.agent_id)
        {
            (proj, p.project_id, p.avatar_cas_hash, p.created_at_utc_ms) = (
                ex.project_id.is_some(),
                ex.project_id.clone(),
                ex.avatar_cas_hash.clone(),
                ex.created_at_utc_ms,
            );
            if let (Some(nu), Some(pu)) = (&mut p.ui_meta, &ex.ui_meta) {
                (nu.avatar_file, nu.archived, nu.quota_windows) = (
                    pu.avatar_file.clone(),
                    pu.archived,
                    pu.quota_windows.clone(),
                );
            }
        }
        let path = (!proj).then(|| agent_config_path(&st.data_dir, &p.id));
        let stored = match &path {
            Some(path) => tokio::fs::read_to_string(path).await.ok(),
            None => None,
        };
        let mut config = a.config;
        // A global agent keeps its stored file's version (none included); only a first copy of a
        // shipped agent takes the shipped one. A project agent has no file.
        if path.is_some() {
            config.definition_version = crate::definition_updates::version_to_write(
                crate::definition_updates::ShippedKind::Agents,
                p.id.as_str(),
                config.definition_version,
                stored.as_deref(),
                None,
            );
        }
        let body = definition_file_body(
            &config,
            stored.as_deref(),
            &format!("agent '{}'", p.id),
            flow_contracts::AGENT_FILE_SCHEMA_VERSION,
        )?;
        let hash = content_hash(&body);
        agents.push(SavedAgentWrite {
            profile: p,
            config,
            path,
            body,
            hash,
            is_project: proj,
        });
    }
    for f in plan.flows {
        let mut g = flow_engine::authored_graph(f.graph);
        validate_flow_for_write(&g)?;
        let path = flow_config_path(&st.data_dir, &g.id);
        let stored = tokio::fs::read_to_string(&path).await.ok();
        let (cfg, body) = builder_flow_file_for_save(
            &mut g,
            f.config.settings,
            f.config.appetite,
            f.config.definition_version,
            stored.as_deref(),
        )?;
        let hash = flow_index_hash(&body);
        flows.push(SavedFlowWrite {
            graph: g,
            config: cfg,
            path,
            body,
            hash,
        });
    }
    let cfgs: Vec<FlowConfigFile> = flows.iter().map(|x| x.config.clone()).collect();
    crate::flow_configs::refuse_broken_flow_trees(&st.db, &st.data_dir, &cfgs, Vec::new()).await?;
    let mut written = Vec::new();
    for (path, body) in agents
        .iter()
        .filter_map(|x| x.path.as_ref().map(|p| (p, x.body.as_str())))
        .chain(flows.iter().map(|x| (&x.path, x.body.as_str())))
    {
        let prev = tokio::fs::read_to_string(path).await.ok();
        if let Err(err) = atomic_write_file(path, body).await {
            rb_files(written).await;
            return Err(Spec002ApiError::internal(format!("Write failed: {err}")));
        }
        written.push((path.clone(), prev));
    }
    let mut tx = st.db.pool().begin().await.map_err(DaemonError::from)?;
    let tx_res = upsert_saved_tx(&mut tx, &agents, &flows).await;
    if tx_res.is_err() || tx.commit().await.is_err() {
        rb_files(written).await;
        return Err(tx_res
            .err()
            .unwrap_or_else(|| Spec002ApiError::internal("SQLite commit failed")));
    }
    for a in &agents {
        if a.is_project {
            let _ = store.db().update_agent(&a.profile).await?;
        }
    }
    let prov = Some(draft.chat_id.as_str());
    for a in &agents {
        let _ = record_version_with_provenance(
            agent_history_dir_for(&st.data_dir, a.is_project.then_some(&entry), &a.profile.id),
            serde_json::to_value(&a.config),
            None,
            prov,
        )
        .await;
    }
    for f in &flows {
        let _ = record_version_with_provenance(
            flow_history_dir(&st.data_dir, &f.graph.id),
            serde_json::to_value(&f.config),
            None,
            prov,
        )
        .await;
    }
    Ok(Json(BuilderSaveResponse {
        saved_agent_ids: agents.into_iter().map(|x| x.profile.id).collect(),
        saved_flow_ids: flows.into_iter().map(|x| x.graph.id).collect(),
    }))
}

async fn upsert_saved_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    agents: &[SavedAgentWrite],
    flows: &[SavedFlowWrite],
) -> Result<(), Spec002ApiError> {
    for a in agents.iter().filter(|a| !a.is_project) {
        let p = &a.profile;
        let (rt, oc, bg) = (
            serde_json::to_string(&p.runtime).map_err(DaemonError::from)?,
            serde_json::to_string(&p.output_contract).map_err(DaemonError::from)?,
            serde_json::to_string(&p.budgets).map_err(DaemonError::from)?,
        );
        sqlx::query("INSERT INTO agent_profiles (id,name,role,avatar_cas_hash,runtime_json,output_contract_json,budgets_json,created_at_utc_ms,updated_at_utc_ms,content_hash) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10) ON CONFLICT(id) DO UPDATE SET name=excluded.name,role=excluded.role,avatar_cas_hash=excluded.avatar_cas_hash,runtime_json=excluded.runtime_json,output_contract_json=excluded.output_contract_json,budgets_json=excluded.budgets_json,updated_at_utc_ms=excluded.updated_at_utc_ms,content_hash=excluded.content_hash")
            .bind(p.id.as_str()).bind(&p.name).bind(&p.role).bind(p.avatar_cas_hash.as_deref()).bind(rt).bind(oc).bind(bg).bind(p.created_at_utc_ms).bind(p.updated_at_utc_ms).bind(&a.hash)
            .execute(&mut **tx).await.map_err(|e| Spec002ApiError::conflict(e.to_string(), Vec::new()))?;
        if let Some(ui) = &p.ui_meta {
            let uj = serde_json::to_string(ui).map_err(DaemonError::from)?;
            sqlx::query("INSERT INTO agent_ui_metadata (agent_id, ui_meta_json) VALUES (?1,?2) ON CONFLICT(agent_id) DO UPDATE SET ui_meta_json=excluded.ui_meta_json").bind(p.id.as_str()).bind(uj).execute(&mut **tx).await.map_err(DaemonError::from)?;
        }
    }
    let now_u = i64::try_from(now_unix_ms()).unwrap_or(i64::MAX);
    for f in flows {
        let g = &f.graph;
        let (gj, nc, ec) = (
            serde_json::to_string(g).map_err(DaemonError::from)?,
            i64::try_from(g.nodes.len()).unwrap_or(i64::MAX),
            i64::try_from(g.edges.len()).unwrap_or(i64::MAX),
        );
        sqlx::query("INSERT INTO flows (id,name,description,graph_json,node_count,edge_count,updated_at_ms,content_hash) VALUES (?1,?2,?3,?4,?5,?6,?7,?8) ON CONFLICT(id) DO UPDATE SET name=excluded.name,description=excluded.description,graph_json=excluded.graph_json,node_count=excluded.node_count,edge_count=excluded.edge_count,updated_at_ms=excluded.updated_at_ms,content_hash=excluded.content_hash")
            .bind(g.id.as_str()).bind(&g.name).bind(&g.description).bind(gj).bind(nc).bind(ec).bind(now_u).bind(&f.hash).execute(&mut **tx).await.map_err(DaemonError::from)?;
    }
    Ok(())
}
