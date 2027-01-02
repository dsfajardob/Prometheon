//! Declarative session templates, cross-project doc copy, and live spec revision routes.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    path::{Component, Path, PathBuf},
    sync::Arc,
};

use axum::{
    Json,
    extract::{Path as AxumPath, State},
    http::StatusCode,
};
use flow_contracts::session_runtime::SessionCommand;
use flow_contracts::{
    AgentProfile, CardId, CopySessionDocsRequest, CopySessionDocsResponse, FieldValidationError,
    FlowGraph, FolderAccessMode, FolderLinkStatus, NodeKind, OutputContract, OutputKind,
    ProjectSpecDetail, ProjectSpecStatus, ReviseSessionSpecRequest, ReviseSessionSpecResponse,
    SESSION_TEMPLATE_FILE_SCHEMA_VERSION, Session, SessionId, SessionTemplateConfigFile,
    SessionTemplateDocument, SpecDocument, TurnConversationItem, TurnId, TurnOutputRecord,
    TurnStatus, WorkspacePaths, generate_prefixed_ulid, is_safe_relative_path, now_utc_ms,
};
use flow_engine::{normalize_spec_doc_path, plan_spec_revision};
use tokio::io::AsyncWriteExt;

use crate::{
    agent_configs::preconfigured_agent_profiles,
    definitions::{
        definition_sort_key, ensure_no_secret, load_session_definition_entries, parse_json_defs,
        scan_json_defs,
    },
    error::Spec002ApiError,
    flow_configs::list_flow_template_graphs,
    routes::AppState,
    session_driver::{Answer, remove_cards},
    session_estimates::refreshed_session,
    session_storage::SessionStorage,
    sessions_db::{apply_turn_status_transition, make_activity_item_at},
    stored_files::definition_file_body,
    workspace_stores::WorkspaceStore,
};

use super::{
    SessionTries,
    cards::resolve_flow_graph_for_lookup,
    conflict_field,
    control::{wake_driver, with_stopped_by},
    field_err, find_session_store_for_write,
    launch::{
        find_spec_version, load_non_archived_spec, materialize_session_spec_docs,
        resolve_validated_spec_content, version_docs_or_fallback,
    },
    load_agents_vec_for_scope, load_probed_project_folders,
    recompute_status_preserving_explicit_pause, trim_opt, unprocessable_field, write_session,
};

const SESSION_TEMPLATES_SUBDIR: &str = "session-templates";

// ─── DECLARATIVE SESSION TEMPLATES ──────────────────────────────────────────

fn validate_safe_session_template_id(template_id: &str) -> Result<&str, String> {
    if !template_id.is_empty()
        && template_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        Ok(template_id)
    } else {
        Err(format!(
            "Invalid session template_id '{template_id}'; only ASCII alphanumeric, '_', and '-' are allowed"
        ))
    }
}

fn session_template_path(data_dir: &Path, template_id: &str) -> PathBuf {
    data_dir
        .join(SESSION_TEMPLATES_SUBDIR)
        .join(format!("{template_id}.json"))
}

async fn atomic_write_session_template(path: &Path, contents: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }

    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("session-template.json");
    let tmp_name = format!(".{file_name}.{}.tmp", uuid::Uuid::new_v4());
    let tmp_path = path.with_file_name(tmp_name);

    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp_path)
        .await?;
    file.write_all(contents.as_bytes()).await?;
    file.sync_all().await?;
    drop(file);

    if let Err(err) = tokio::fs::rename(&tmp_path, path).await {
        let _ = tokio::fs::remove_file(&tmp_path).await;
        return Err(err);
    }

    Ok(())
}

pub(crate) fn validate_session_template_config(
    config: &SessionTemplateConfigFile,
) -> Result<(), Vec<FieldValidationError>> {
    let mut errors = Vec::new();
    if config.schema_version != SESSION_TEMPLATE_FILE_SCHEMA_VERSION {
        errors.push(FieldValidationError {
            field: "schema_version".to_owned(),
            code: "unsupported_schema_version".to_owned(),
            message: format!(
                "Unsupported session template schema_version {}; expected \
                 {SESSION_TEMPLATE_FILE_SCHEMA_VERSION}",
                config.schema_version
            ),
        });
    }

    if let Err(msg) = validate_safe_session_template_id(&config.template_id) {
        errors.push(FieldValidationError {
            field: "template_id".to_owned(),
            code: "invalid_template_id".to_owned(),
            message: msg,
        });
    }

    if config.name.trim().is_empty() {
        errors.push(FieldValidationError {
            field: "name".to_owned(),
            code: "required".to_owned(),
            message: "Session template name must not be empty".to_owned(),
        });
    }

    if config.turns.is_empty() {
        errors.push(FieldValidationError {
            field: "turns".to_owned(),
            code: "required".to_owned(),
            message: "Session template must declare at least one turn".to_owned(),
        });
    }

    let mut seen_turn_ids: HashSet<&str> = HashSet::with_capacity(config.turns.len());
    for (idx, turn) in config.turns.iter().enumerate() {
        let trimmed_id = turn.id.trim();
        if trimmed_id.is_empty() {
            errors.push(FieldValidationError {
                field: format!("turns.{idx}.id"),
                code: "required".to_owned(),
                message: "Turn id must not be empty".to_owned(),
            });
        } else if !seen_turn_ids.insert(trimmed_id) {
            errors.push(FieldValidationError {
                field: format!("turns.{idx}.id"),
                code: "duplicate_turn_id".to_owned(),
                message: format!("Duplicate turn id '{}' in session template", turn.id),
            });
        }
        if turn.round < 1 {
            errors.push(FieldValidationError {
                field: format!("turns.{idx}.round"),
                code: "invalid_round".to_owned(),
                message: format!("Turn '{}' round must be >= 1 (got {})", turn.id, turn.round),
            });
        }
        if turn.title.trim().is_empty() {
            errors.push(FieldValidationError {
                field: format!("turns.{idx}.title"),
                code: "required".to_owned(),
                message: "Turn title must not be empty".to_owned(),
            });
        }
    }

    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

fn compute_session_template_has_cards_contract(
    config: &SessionTemplateConfigFile,
    agents_by_id: &HashMap<String, AgentProfile>,
    flows_by_id: &HashMap<String, FlowGraph>,
) -> bool {
    for turn in &config.turns {
        if turn.output_spec.expected_kind == Some(OutputKind::Cards) {
            return true;
        }
        for agent_id in &turn.agent_ids {
            if let Some(agent) = agents_by_id.get(agent_id.as_str())
                && matches!(agent.output_contract, OutputContract::Cards { .. })
            {
                return true;
            }
        }
    }

    if let Some(ref flow_id) = config.flow_id
        && let Some(flow) = flows_by_id.get(flow_id.as_str())
        && (flow.ui_meta.as_ref().is_some_and(|ui| {
            ui.turns
                .iter()
                .any(|t| t.output_kind == Some(OutputKind::Cards))
        }) || flow.nodes.iter().any(|node| {
            let node_agent_id = match &node.kind {
                NodeKind::Agent { agent_id, .. } | NodeKind::Harness { agent_id, .. } => {
                    agent_id.as_ref()
                }
                NodeKind::Start {}
                | NodeKind::End {}
                | NodeKind::Input { .. }
                | NodeKind::Code { .. }
                | NodeKind::LoopController { .. }
                | NodeKind::Router { .. }
                | NodeKind::SubFlow { .. } => None,
            };
            node_agent_id
                .and_then(|id| agents_by_id.get(id.as_str()))
                .is_some_and(|agent| matches!(agent.output_contract, OutputContract::Cards { .. }))
        }))
    {
        return true;
    }

    false
}

async fn load_contract_lookup_maps(
    state: &AppState,
) -> Result<(HashMap<String, AgentProfile>, HashMap<String, FlowGraph>), Spec002ApiError> {
    let mut agents_by_id: HashMap<String, AgentProfile> = preconfigured_agent_profiles()
        .into_iter()
        .map(|a| (a.id.as_str().to_owned(), a))
        .collect();
    for agent in state.db.list_agents().await? {
        agents_by_id.insert(agent.id.as_str().to_owned(), agent);
    }

    let mut flows_by_id: HashMap<String, FlowGraph> = HashMap::new();
    if let Ok(templates) = list_flow_template_graphs(&state.data_dir).await {
        for tpl in templates {
            flows_by_id.insert(tpl.id.as_str().to_owned(), tpl);
        }
    }
    if let Ok(summaries) = state.db.list_flows().await {
        for summary in summaries {
            if let Ok(Some(flow)) = state.db.get_flow(&summary.id).await {
                flows_by_id.insert(flow.id.as_str().to_owned(), flow);
            }
        }
    }

    Ok((agents_by_id, flows_by_id))
}

/// The session templates plugins on at app level contribute (their packages are read and
/// hashed off the async workers).
async fn contributed_session_templates(state: &AppState) -> Vec<(String, String)> {
    let data_dir = state.data_dir.clone();
    let kind = crate::plugin_definitions::DefKind::SessionTemplates;
    tokio::task::spawn_blocking(move || crate::plugin_definitions::layer(&data_dir, kind))
        .await
        .unwrap_or_default()
}

pub(super) async fn list_session_templates(
    State(state): State<AppState>,
) -> Result<Json<Vec<SessionTemplateDocument>>, Spec002ApiError> {
    let (agents_by_id, flows_by_id) = load_contract_lookup_maps(&state).await?;
    let mut by_id: HashMap<String, (String, SessionTemplateConfigFile, String)> = HashMap::new();

    for (file_name, config, raw_json) in parse_json_defs(
        load_session_definition_entries(),
        |_name, cfg: SessionTemplateConfigFile| {
            validate_session_template_config(&cfg)
                .map(|()| cfg)
                .map_err(|errs| format!("{errs:?}"))
        },
    ) {
        by_id.insert(
            config.template_id.clone(),
            (
                format!("definitions/sessions/{file_name}"),
                config,
                raw_json,
            ),
        );
    }

    let contributed = contributed_session_templates(&state).await;
    for (label, config, raw_json) in parse_json_defs(contributed, |_name, cfg| {
        validate_session_template_config(&cfg)
            .map(|()| cfg)
            .map_err(|errs: Vec<FieldValidationError>| format!("{errs:?}"))
    }) {
        by_id.insert(config.template_id.clone(), (label, config, raw_json));
    }

    let custom_dir = state.data_dir.join(SESSION_TEMPLATES_SUBDIR);
    for (_path, config, raw_json) in scan_json_defs(
        &custom_dir,
        |cfg: &SessionTemplateConfigFile| cfg.template_id.as_str(),
        |cfg| {
            validate_session_template_config(&cfg)
                .map(|()| cfg)
                .map_err(|errs| format!("{errs:?}"))
        },
    ) {
        let file_path = format!("{SESSION_TEMPLATES_SUBDIR}/{}.json", config.template_id);
        by_id.insert(config.template_id.clone(), (file_path, config, raw_json));
    }

    let mut docs: Vec<SessionTemplateDocument> = by_id
        .into_values()
        .map(|(file_path, config, raw_json)| {
            let has_cards_contract =
                compute_session_template_has_cards_contract(&config, &agents_by_id, &flows_by_id);
            SessionTemplateDocument {
                template_id: config.template_id.clone(),
                source_plugin_id: crate::plugin_definitions::source_plugin_id(&file_path),
                file_path,
                has_cards_contract,
                config,
                raw_json,
            }
        })
        .collect();

    docs.sort_by(|a, b| {
        definition_sort_key(a.config.sort_index, &a.template_id)
            .cmp(&definition_sort_key(b.config.sort_index, &b.template_id))
    });

    Ok(Json(docs))
}

pub(super) async fn import_session_template(
    State(state): State<AppState>,
    Json(raw_value): Json<serde_json::Value>,
) -> Result<(StatusCode, Json<SessionTemplateDocument>), Spec002ApiError> {
    ensure_no_secret(&raw_value)?;

    let config: SessionTemplateConfigFile = serde_json::from_value(raw_value).map_err(|err| {
        let message = format!("Invalid SessionTemplateConfigFile schema: {err}");
        Spec002ApiError::unprocessable(
            message.clone(),
            vec![FieldValidationError {
                field: "config".to_owned(),
                code: "invalid_schema".to_owned(),
                message,
            }],
        )
    })?;

    if let Err(errors) = validate_session_template_config(&config) {
        return Err(Spec002ApiError::unprocessable(
            "Session template validation failed",
            errors,
        ));
    }

    // One definition write at a time: the read, the merge and the write are not interleaved.
    let _write_guard = crate::definition_history::lock_definition_writes().await;
    let dest_path = session_template_path(&state.data_dir, &config.template_id);
    let stored = tokio::fs::read_to_string(&dest_path).await.ok();
    let raw_json = definition_file_body(
        &config,
        stored.as_deref(),
        &format!("session template '{}'", config.template_id),
        SESSION_TEMPLATE_FILE_SCHEMA_VERSION,
    )?;
    atomic_write_session_template(&dest_path, &raw_json)
        .await
        .map_err(|err| {
            Spec002ApiError::internal(format!("Failed to write session template file: {err}"))
        })?;

    let (agents_by_id, flows_by_id) = load_contract_lookup_maps(&state).await?;
    let has_cards_contract =
        compute_session_template_has_cards_contract(&config, &agents_by_id, &flows_by_id);

    let doc = SessionTemplateDocument {
        template_id: config.template_id.clone(),
        file_path: format!("{SESSION_TEMPLATES_SUBDIR}/{}.json", config.template_id),
        has_cards_contract,
        config,
        raw_json,
        source_plugin_id: None,
    };

    Ok((StatusCode::CREATED, Json(doc)))
}

pub(super) async fn export_session_template(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<SessionTemplateConfigFile>, Spec002ApiError> {
    if let Err(msg) = validate_safe_session_template_id(&id) {
        return Err(Spec002ApiError::bad_request(msg));
    }

    let disk_path = session_template_path(&state.data_dir, &id);
    if disk_path.is_file() {
        let raw = tokio::fs::read_to_string(&disk_path).await.map_err(|err| {
            Spec002ApiError::internal(format!("Failed to read session template file: {err}"))
        })?;
        let config: SessionTemplateConfigFile = serde_json::from_str(&raw).map_err(|err| {
            Spec002ApiError::internal(format!("Failed to parse session template file: {err}"))
        })?;
        return Ok(Json(config));
    }

    let contributed = contributed_session_templates(&state).await;
    for (_file_name, raw_json) in load_session_definition_entries()
        .into_iter()
        .chain(contributed)
    {
        if let Ok(config) = serde_json::from_str::<SessionTemplateConfigFile>(&raw_json)
            && config.template_id == id
        {
            return Ok(Json(config));
        }
    }

    Err(Spec002ApiError::not_found(format!(
        "Session template '{id}' not found"
    )))
}

// ─── COPY SESSION DOCS TO PROJECT FOLDER ────────────────────────────────────

fn normalize_safe_rel_path(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if !is_safe_relative_path(trimmed) {
        return None;
    }
    let segments: Vec<&str> = trimmed
        .split(['/', '\\'])
        .filter(|s| !s.is_empty() && *s != ".")
        .collect();
    let has_internal = segments
        .iter()
        .any(|s| s.eq_ignore_ascii_case(".git") || s.eq_ignore_ascii_case(".prometheon"));
    (!segments.is_empty() && !has_internal).then(|| segments.join("/"))
}

pub(super) fn is_single_normal_segment(raw: &str) -> bool {
    let mut comps = Path::new(raw).components();
    matches!(
        (comps.next(), comps.next()),
        (Some(Component::Normal(_)), None)
    )
}

fn turn_output_doc_rel_path(output: &TurnOutputRecord, turn_order: u32, idx: usize) -> String {
    if let Some(rel) = output
        .branch_or_path
        .as_deref()
        .and_then(normalize_safe_rel_path)
    {
        return rel;
    }
    let trimmed_label = output.label.trim();
    if (trimmed_label.ends_with(".md") || trimmed_label.ends_with(".txt"))
        && let Some(rel) = normalize_safe_rel_path(trimmed_label)
    {
        return rel;
    }
    let mut slug = String::new();
    let mut prev_dash = false;
    for ch in trimmed_label.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !slug.is_empty() {
            slug.push('-');
            prev_dash = true;
        }
    }
    let slug = slug.trim_matches('-');
    if slug.is_empty() {
        format!("turn-{}-{}.md", turn_order.saturating_add(1), idx + 1)
    } else {
        format!("{slug}.md")
    }
}

/// What a session can copy to the project by path: documents, cards and done turns' reports.
pub(crate) async fn collect_session_docs(
    paths: &WorkspacePaths,
    session: &Session,
) -> Result<BTreeMap<String, (flow_contracts::SessionDocumentItem, Vec<u8>)>, Spec002ApiError> {
    use flow_contracts::SessionDocumentKind::{Card, Report, Spec};
    let storage = SessionStorage::of(paths, &session.id).map_err(Spec002ApiError::bad_request)?;
    let held = storage.read_docs().await;
    let held = held.map_err(|why| unprocessable_field("documents", "unreadable", why))?;
    let mut docs = BTreeMap::new();
    let mut add = |relative_path: String, kind, title, bytes| {
        let item = flow_contracts::SessionDocumentItem {
            relative_path: relative_path.clone(),
            kind,
            title,
        };
        docs.entry(relative_path).or_insert((item, bytes));
    };
    for (rel, bytes) in held {
        if let Some(rel) = normalize_safe_rel_path(&rel) {
            let title = rel.rsplit('/').next().unwrap_or(&rel).to_owned();
            add(rel, Spec, title, bytes);
        }
    }
    for card in &session.cards {
        let title = format!("{}: {}", card.code, card.title);
        if let Some(rel) = normalize_safe_rel_path(&format!("cards/{}.md", card.code)) {
            let body = format!("# {title}\n\n{}\n", card.brief.trim_end());
            add(rel, Card, title, body.into_bytes());
        }
    }
    for turn in &session.turns {
        if turn.status != TurnStatus::Done {
            continue;
        }
        for (idx, output) in turn.outputs.iter().enumerate() {
            if !matches!(
                output.kind,
                OutputKind::Text | OutputKind::Any | OutputKind::Data | OutputKind::Verdict
            ) {
                continue;
            }
            let rel_path = turn_output_doc_rel_path(output, turn.order_index, idx);
            let body = if output.summary.trim_start().starts_with('#') {
                format!("{}\n", output.summary.trim_end())
            } else if output.summary.trim().is_empty() {
                format!("# {}\n", output.label.trim())
            } else {
                format!(
                    "# {}\n\n{}\n",
                    output.label.trim(),
                    output.summary.trim_end()
                )
            };
            let title = output.label.trim().to_owned();
            add(rel_path, Report, title, body.into_bytes());
        }
    }

    Ok(docs)
}

pub(super) async fn copy_session_to_project(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<CopySessionDocsRequest>,
) -> Result<(StatusCode, Json<CopySessionDocsResponse>), Spec002ApiError> {
    let session_id = SessionId::new(id);
    let (store, session) = find_session_store_for_write(&state, &session_id).await?;
    let linked_folders = load_probed_project_folders(
        &store,
        session.project_id.as_ref(),
        session.updated_at_utc_ms,
    )
    .await?;

    let target_fid = req.folder_id.trim();
    if target_fid.is_empty() {
        return Err(unprocessable_field(
            "folder_id",
            "required",
            "Target folder_id is required",
        ));
    }
    let Some(folder) = linked_folders.iter().find(|f| f.id == target_fid) else {
        return Err(unprocessable_field(
            "folder_id",
            "folder_not_found",
            format!("Folder '{target_fid}' does not belong to this project"),
        ));
    };
    if folder.link_status == Some(FolderLinkStatus::NotFound) {
        return Err(unprocessable_field(
            "folder_id",
            "folder_not_found",
            format!("Target folder '{}' does not exist on disk", folder.label),
        ));
    }
    if folder.access != FolderAccessMode::ReadWrite
        || folder.link_status == Some(FolderLinkStatus::NotWritable)
    {
        return Err(unprocessable_field(
            "folder_id",
            "folder_not_writable",
            format!(
                "Target folder '{}' is read-only or not writable",
                folder.label
            ),
        ));
    }

    let subdir = match req.target_subdir.as_deref().map(str::trim) {
        None | Some("") => "docs".to_owned(),
        Some(".") => ".".to_owned(),
        Some(raw) => normalize_safe_rel_path(raw).ok_or_else(|| {
            unprocessable_field(
                "target_subdir",
                "invalid_relative_path",
                "target_subdir must be '.' or a safe relative path",
            )
        })?,
    };
    let requested_filter = req
        .relative_paths
        .map(|paths| {
            paths
                .iter()
                .enumerate()
                .map(|(idx, raw)| {
                    normalize_safe_rel_path(raw).ok_or_else(|| {
                        unprocessable_field(
                            format!("relative_paths.{idx}"),
                            "invalid_relative_path",
                            format!("Relative path '{raw}' is unsafe or invalid"),
                        )
                    })
                })
                .collect::<Result<BTreeSet<_>, _>>()
        })
        .transpose()?;

    let docs = collect_session_docs(store.paths(), &session).await?;
    let files: Vec<(String, Vec<u8>)> = (docs.into_iter())
        .filter(|(rel, _)| requested_filter.as_ref().is_none_or(|f| f.contains(rel)))
        .map(|(rel, (_, bytes))| match subdir.as_str() {
            "." => (rel, bytes),
            dir => (format!("{dir}/{rel}"), bytes),
        })
        .collect();
    let storage = SessionStorage::of(store.paths(), &session_id);
    let storage = storage.map_err(Spec002ApiError::bad_request)?;
    let confirmed = req.confirm_overwrite.unwrap_or_default();
    let copy = storage.copy_to_folder(&folder.path, &files, &confirmed);
    let refused = |why| unprocessable_field("folder_id", "copy_refused", why);
    let copied = copy.await.map_err(refused)?;
    let (status, written_paths, existing_paths) = match copied {
        Ok(written) => (StatusCode::OK, written, None),
        Err(existing) => (StatusCode::CONFLICT, Vec::new(), Some(existing)),
    };
    let folder_id = folder.id.clone();
    let response = CopySessionDocsResponse {
        folder_id,
        written_paths,
        existing_paths,
    };
    Ok((status, Json(response)))
}

// ─── SESSION SPEC REVISION ──────────────────────────────────────────────────

async fn apply_spec_revision_version(
    store: &WorkspaceStore,
    session: &Session,
    detail: &ProjectSpecDetail,
    req: &ReviseSessionSpecRequest,
    now: i64,
) -> Result<(u32, bool), Spec002ApiError> {
    let project_id = session.project_id.as_ref().ok_or_else(|| {
        unprocessable_field(
            "project_id",
            "required",
            "Session requires a project workspace",
        )
    })?;
    let current_ver = session.spec_version.unwrap_or(detail.spec.current_version);
    let pinned_obj = detail.versions.iter().find(|v| v.version == current_ver);
    let old_docs = pinned_obj.map_or_default(version_docs_or_fallback);

    let (next_ver, rematerialize): (u32, Option<Vec<SpecDocument>>) = if req.documents.is_some()
        || req.markdown_body.is_some()
    {
        let (effective_md, validated_docs) =
            resolve_validated_spec_content(req.documents.as_deref(), req.markdown_body.as_deref())?;
        let norm_old: Vec<_> = old_docs
            .iter()
            .map(|d| SpecDocument {
                path: normalize_spec_doc_path(&d.path),
                content: d.content.clone(),
            })
            .collect();
        let differs = if req.documents.is_none() && old_docs.len() == 1 && validated_docs.len() == 1
        {
            old_docs[0].content != validated_docs[0].content
        } else {
            pinned_obj.is_none() || norm_old != validated_docs
        };
        if differs {
            let next_status = (detail.spec.status == ProjectSpecStatus::Draft)
                .then_some(ProjectSpecStatus::InProgress);
            let updated = store
                .db()
                .update_project_spec(
                    &detail.spec.id,
                    project_id,
                    None,
                    next_status,
                    Some((
                        effective_md,
                        Some(validated_docs.clone()),
                        "user".to_owned(),
                    )),
                    now,
                )
                .await?
                .ok_or_else(|| {
                    Spec002ApiError::not_found(format!("Spec '{}' not found", detail.spec.id))
                })?;
            (updated.spec.current_version, Some(validated_docs))
        } else {
            (current_ver, None)
        }
    } else if let Some(requested_ver) = req.spec_version {
        let target_obj = find_spec_version(detail, requested_ver)?;
        (
            requested_ver,
            (requested_ver != current_ver).then(|| version_docs_or_fallback(target_obj)),
        )
    } else {
        (current_ver, None)
    };

    let rewritten = rematerialize.is_some();
    if let Some(docs_to_write) = rematerialize {
        materialize_session_spec_docs(store.paths(), &session.id, Some(&old_docs), &docs_to_write)
            .await?;
    }
    Ok((next_ver, rewritten))
}

/// Revises the session's specification: the new specification version (and its documents) is
/// written once, then the session part ([`revise_session_once`]) is tried on the session as read
/// and, after a write by a card or a turn change, on the session read again. When the session
/// part does not land (another revision moved the session's specification version meanwhile,
/// 409 `spec_revised_meanwhile`; a run started since the driver was asked, 409
/// `session_running`; the target turn is gone, 422; the tries run out), the stored
/// specification version is left behind with no session pointing to it, as it always was when
/// the session write failed.
pub(super) async fn revise_session_spec(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<ReviseSessionSpecRequest>,
) -> Result<Json<ReviseSessionSpecResponse>, Spec002ApiError> {
    let session_id = SessionId::new(id);
    let (store, session) = find_session_store_for_write(&state, &session_id).await?;
    let linked_spec_id = session.spec_id.clone().ok_or_else(|| {
        unprocessable_field(
            "spec_id",
            "unlinked_spec",
            format!("Session '{session_id}' is not linked to a project spec"),
        )
    })?;
    if let Some(ref req_spec_id) = req.spec_id
        && req_spec_id != &linked_spec_id
    {
        return Err(unprocessable_field(
            "spec_id",
            "spec_mismatch",
            format!(
                "Request spec_id '{req_spec_id}' does not match session spec '{linked_spec_id}'"
            ),
        ));
    }
    let project_id = session.project_id.clone().ok_or_else(|| {
        unprocessable_field(
            "project_id",
            "required",
            "Session requires a project workspace",
        )
    })?;
    let detail = load_non_archived_spec(&store, &linked_spec_id, &project_id).await?;

    let trimmed_note = trim_opt(req.note.clone());
    if let Some(ref note_text) = trimmed_note
        && let Err(mut err) = ensure_no_secret(note_text)
    {
        "note".clone_into(&mut err.field);
        return Err(err.into());
    }
    if let Some(ref target_tid) = req.target_turn_id
        && !session.turns.iter().any(|t| &t.id == target_tid)
    {
        return Err(unprocessable_field(
            "target_turn_id",
            "turn_not_found",
            format!("Turn '{target_tid}' does not exist in session '{session_id}'"),
        ));
    }

    // Asked before the new version is written: a refusal leaves no version behind.
    refuse_while_working(&state, &store, &session).await?;
    let now = now_utc_ms();
    let (next_spec_version, rewritten) =
        apply_spec_revision_version(&store, &session, &detail, &req, now).await?;
    let flow_graph = match session.flow_id {
        Some(ref fid) => resolve_flow_graph_for_lookup(&state, fid).await,
        None => None,
    };
    let agents = load_agents_vec_for_scope(&state, Some(&project_id)).await?;
    // Only the session part is tried again: the new specification version is written once.
    let read_spec_version = session.spec_version;
    let mut tries = SessionTries::new(&store, session);
    let mut retry = false;
    let (saved, plan, comment_turn_id) = loop {
        let session = tries.next().await?;
        // Only a write met since the driver was asked (a run may have started) asks it again.
        if std::mem::replace(&mut retry, true) {
            refuse_while_working(&state, &store, &session).await?;
        }
        // Another revision that landed meanwhile is never set back to this one's version.
        if session.spec_version != read_spec_version {
            let now_at = session
                .spec_version
                .map_or_else(String::new, |v| format!(" (now v{v})"));
            let why =
                format!("The specification was revised meanwhile{now_at}; read the session again");
            let field = field_err("spec_version", "spec_revised_meanwhile", why.clone());
            return Err(Spec002ApiError::conflict(why, vec![field]));
        }
        if let Some(ref target_tid) = req.target_turn_id
            && !session.turns.iter().any(|t| &t.id == target_tid)
        {
            return Err(unprocessable_field(
                "target_turn_id",
                "turn_not_found",
                format!("Turn '{target_tid}' does not exist in session '{session_id}'"),
            ));
        }
        let note = trimmed_note.clone();
        let (graph, revision) = (flow_graph.as_ref(), next_spec_version);
        let tried = revise_session_once(&store, session, revision, graph, &agents, &req, note);
        if let Some(done) = tried.await? {
            break done;
        }
    };
    let saved = Box::pin(refreshed_session(&store, &state.run_manager, saved)).await;
    // With the project's sync on, the driver commits the new documents onto the session's own
    // branch; a failure is said on the turn and never refuses the revision.
    if let Some(turn_id) = comment_turn_id.filter(|_| rewritten) {
        let title = format!("Spec v{next_spec_version}");
        let command = SessionCommand::CommitDocuments { turn_id, title };
        let runs = Arc::clone(&state.run_manager);
        let asked = (state.session_drivers).ask(
            Arc::clone(&store),
            runs,
            session_id.clone(),
            vec![command],
        );
        let _ = asked.await;
    }
    wake_driver(&state, &store, &session_id).await;

    Ok(Json(ReviseSessionSpecResponse {
        session: with_stopped_by(&store, saved).await?,
        spec_version: Some(next_spec_version),
        reset_turn_id: plan.reset_turn_id,
        reopened_turn_ids: plan.reopened_turn_ids,
        preserved_card_ids: plan.preserved_card_ids,
        replaced_card_ids: plan.replaceable_card_ids,
    }))
}

/// A spec revision would take cards and turns away from work that goes on: 409
/// `session_running` while the session's driver still has a card or a step running, whatever
/// the status reads (a round waiting at one card's gate may run another). Paused, or waiting
/// only at gates, it is revised; with no driver alive (or no flow to drive) nothing runs.
async fn refuse_while_working(
    state: &AppState,
    store: &Arc<WorkspaceStore>,
    session: &Session,
) -> Result<(), Spec002ApiError> {
    let (drivers, sid) = (&state.session_drivers, &session.id);
    if session.launch_snapshot.is_none() || !drivers.driving(sid) {
        return Ok(());
    }
    let (store, runs) = (Arc::clone(store), Arc::clone(&state.run_manager));
    let command = vec![SessionCommand::CheckWorkSettled];
    match drivers.ask(store, runs, sid.clone(), command).await?.pop() {
        Some(Answer::Settled(Ok(()))) => Ok(()),
        Some(Answer::Settled(Err((code, why)))) => Err(conflict_field("status", code, why)),
        Some(
            Answer::Delivered(_)
            | Answer::BroughtIn(_)
            | Answer::Tidied(_)
            | Answer::Committed
            | Answer::CardDeleted(_)
            | Answer::TakenBack(_)
            | Answer::Requeued(_)
            | Answer::TimingApplied
            | Answer::CardChanged(_),
        )
        | None => Err(crate::delivery_routes::unexpected()),
    }
}

/// The session part of one try of [`revise_session_spec`] on `session` as read, at the spec
/// version `next_spec_version` already written: the turns it reopens, its note, the cards it
/// replaces. The saved session, the plan and the turn the note went on; `Ok(None)` when its write
/// met another write.
async fn revise_session_once(
    store: &WorkspaceStore,
    mut session: Session,
    next_spec_version: u32,
    flow_graph: Option<&FlowGraph>,
    agents: &[AgentProfile],
    req: &ReviseSessionSpecRequest,
    trimmed_note: Option<String>,
) -> Result<Option<(Session, flow_engine::SpecRevisionPlan, Option<TurnId>)>, Spec002ApiError> {
    let read = session.updated_at_utc_ms;
    let now = now_utc_ms();
    session.spec_version = Some(next_spec_version);
    let plan = plan_spec_revision(
        &session,
        flow_graph,
        agents,
        req.target_turn_id.as_ref(),
        req.reset_cards.unwrap_or(false),
    );

    let comment_turn_id = plan
        .reset_turn_id
        .clone()
        .or_else(|| session.active_turn_id.clone())
        .or_else(|| session.turns.first().map(|t| t.id.clone()));
    if let Some(ref tid) = comment_turn_id
        && let Some(turn) = session.turns.iter_mut().find(|t| &t.id == tid)
    {
        let act_text = match trimmed_note {
            Some(note_text) => {
                turn.conversation.push(TurnConversationItem {
                    id: generate_prefixed_ulid("cnv"),
                    speaker: "User".to_owned(),
                    role: "brief".to_owned(),
                    text: note_text.clone(),
                    timestamp_utc_ms: now,
                });
                format!("Spec revised to v{next_spec_version}: {note_text}")
            }
            None => format!("Spec revised to v{next_spec_version}"),
        };
        // The person's own note is in it: its words say nothing of how it went.
        let level = flow_contracts::ActivityLevel::Info;
        (turn.activity).push(make_activity_item_at(level, act_text, now));
    }

    let reopen_set: HashSet<&TurnId> = plan.reopened_turn_ids.iter().collect();
    for turn in session
        .turns
        .iter_mut()
        .filter(|t| reopen_set.contains(&t.id))
    {
        apply_turn_status_transition(turn, TurnStatus::Pending, now);
        turn.started_at_utc_ms = None;
        turn.ended_at_utc_ms = None;
        turn.duration_ms = 0;
    }
    if let Some(ref reset_tid) = plan.reset_turn_id {
        session.active_turn_id = Some(reset_tid.clone());
        if let Some(t) = session.turns.iter().find(|t| &t.id == reset_tid) {
            session.current_round = t.round;
        }
    }
    let replaced: Vec<&CardId> = plan.replaceable_card_ids.iter().collect();
    remove_cards(&mut session, &replaced);

    recompute_status_preserving_explicit_pause(&mut session, !plan.reopened_turn_ids.is_empty());
    session.updated_at_utc_ms = now;
    let written = write_session(store, &session, read).await?;
    Ok(written.map(|saved| (saved, plan, comment_turn_id)))
}
