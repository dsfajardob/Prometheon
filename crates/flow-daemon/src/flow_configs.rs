#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

use axum::{
    Json, Router,
    extract::{Path as AxumPath, State},
    http::StatusCode,
    routing::{delete, get, post},
};
use flow_contracts::{
    FlowConfigFile, FlowConfigFileDocument, FlowEngineBackend, FlowGraph, FlowId,
    ValidationError, generate_prefixed_ulid,
};
use flow_engine::{TurnRoundFlowEngine, validate_flow};
use tokio::io::AsyncWriteExt;

use crate::{
    agent_configs::preconfigured_flow_template_configs_from,
    db::DaemonDb,
    definitions::{
        definition_sort_key, detect_secret_pattern, embedded_flow_definition_entries,
    },
    error::DaemonError,
    routes::AppState,
};

pub const FLOWS_SUBDIR: &str = "flows";
pub const FLOW_TEMPLATES_SUBDIR: &str = "flow-templates";
const FLOW_TEMPLATES_SEEDED_MARKER: &str = ".seeded";
const FLOW_TEMPLATES_SEEDED_V2_HEADER: &str = "seeded-v2";
const FLOW_TEMPLATES_LAYOUT_V5_MARKER: &str = ".layout-v5";

/// Validates that `flow_id` contains only safe ASCII alphanumeric, `_`, or `-` characters,
/// preventing directory traversal in config file paths.
pub fn validate_safe_flow_id(flow_id: &FlowId) -> std::io::Result<&str> {
    let raw = flow_id.as_str();
    if !raw.is_empty()
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        Ok(raw)
    } else {
        Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("Invalid flow id '{raw}' for config file path"),
        ))
    }
}

fn safe_stem_or_sanitized(flow_id: &FlowId) -> String {
    match validate_safe_flow_id(flow_id) {
        Ok(valid) => valid.to_owned(),
        Err(_) => {
            let sanitized: String = flow_id
                .as_str()
                .chars()
                .map(|ch| {
                    if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
                        ch
                    } else {
                        '_'
                    }
                })
                .collect();
            if sanitized.is_empty() {
                "invalid_flow".to_owned()
            } else {
                sanitized
            }
        }
    }
}

/// Returns `{data_dir}/flows/{flow_id}.json`, neutralizing unsafe characters.
#[must_use]
pub fn flow_config_path(data_dir: &Path, flow_id: &FlowId) -> PathBuf {
    let safe_stem = safe_stem_or_sanitized(flow_id);
    data_dir.join(FLOWS_SUBDIR).join(format!("{safe_stem}.json"))
}

/// Returns `{data_dir}/flow-templates/{template_id}.json`, neutralizing unsafe characters.
#[must_use]
pub fn flow_template_config_path(data_dir: &Path, template_id: &FlowId) -> PathBuf {
    let safe_stem = safe_stem_or_sanitized(template_id);
    data_dir
        .join(FLOW_TEMPLATES_SUBDIR)
        .join(format!("{safe_stem}.json"))
}

async fn atomic_write_text(path: &Path, contents: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }

    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("flow.json");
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

fn map_safe_id_err(err: std::io::Error) -> DaemonError {
    if err.kind() == std::io::ErrorKind::InvalidInput {
        DaemonError::BadRequest(err.to_string())
    } else {
        DaemonError::Io(err)
    }
}

/// Extracts a declarative [`FlowConfigFile`] using [`TurnRoundFlowEngine`] and writes
/// `{data_dir}/flows/{flow_id}.json` atomically.
pub async fn sync_flow_config_file_on_disk(
    data_dir: &Path,
    graph: &FlowGraph,
) -> Result<PathBuf, DaemonError> {
    let _ = validate_safe_flow_id(&graph.id).map_err(map_safe_id_err)?;
    let path = flow_config_path(data_dir, &graph.id);
    let config = TurnRoundFlowEngine.extract_config_file(graph, false);
    let pretty = serde_json::to_string_pretty(&config)?;
    atomic_write_text(&path, &format!("{pretty}\n")).await?;
    Ok(path)
}

/// Removes `{data_dir}/flows/{flow_id}.json` if present.
pub async fn delete_flow_config_file_on_disk(
    data_dir: &Path,
    flow_id: &FlowId,
) -> Result<(), DaemonError> {
    let _ = validate_safe_flow_id(flow_id).map_err(map_safe_id_err)?;
    let path = flow_config_path(data_dir, flow_id);
    match tokio::fs::remove_file(&path).await {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(DaemonError::Io(err)),
    }
}

/// Loads the [`FlowConfigFileDocument`] for a persisted created flow, generating
/// `{data_dir}/flows/{id}.json` on demand if missing on disk.
pub async fn load_flow_config_document(
    data_dir: &Path,
    graph: &FlowGraph,
) -> Result<FlowConfigFileDocument, DaemonError> {
    let safe_id = validate_safe_flow_id(&graph.id)
        .map_err(map_safe_id_err)?
        .to_owned();
    let path = flow_config_path(data_dir, &graph.id);

    let raw_json = match tokio::fs::read_to_string(&path).await {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            let _ = sync_flow_config_file_on_disk(data_dir, graph).await?;
            tokio::fs::read_to_string(&path).await?
        }
        Err(err) => return Err(DaemonError::Io(err)),
    };

    let config: FlowConfigFile = serde_json::from_str(&raw_json)?;
    Ok(FlowConfigFileDocument {
        flow_id: graph.id.clone(),
        is_template: false,
        engine_class: config.engine_class.clone(),
        file_path: format!("{FLOWS_SUBDIR}/{safe_id}.json"),
        config,
        raw_json,
    })
}

fn parse_seeded_marker(contents: &str) -> Option<HashSet<String>> {
    let mut lines = contents.lines().map(str::trim).filter(|l| !l.is_empty());
    if lines.next()? != FLOW_TEMPLATES_SEEDED_V2_HEADER {
        return None;
    }
    Some(lines.map(str::to_owned).collect())
}

fn format_seeded_marker(seeded_ids: &HashSet<String>) -> String {
    let mut sorted: Vec<&str> = seeded_ids.iter().map(String::as_str).collect();
    sorted.sort_unstable();
    let mut out = String::from(FLOW_TEMPLATES_SEEDED_V2_HEADER);
    out.push('\n');
    for id in sorted {
        out.push_str(id);
        out.push('\n');
    }
    out
}

async fn collect_legacy_seeded_template_ids(templates_dir: &Path) -> HashSet<String> {
    let mut ids = HashSet::new();

    for (_name, raw_json) in embedded_flow_definition_entries() {
        if let Ok(config) = serde_json::from_str::<FlowConfigFile>(raw_json) {
            ids.insert(config.flow_id.as_str().to_owned());
        }
    }

    if let Ok(mut entries) = tokio::fs::read_dir(templates_dir).await {
        while let Ok(Some(entry)) = entries.next_entry().await {
            let path = entry.path();
            let file_name = entry.file_name();
            let name_str = file_name.to_string_lossy();
            if name_str.starts_with('.') {
                continue;
            }
            if !path.is_file() || path.extension().and_then(|ext| ext.to_str()) != Some("json") {
                continue;
            }
            if let Ok(raw_json) = tokio::fs::read_to_string(&path).await
                && let Ok(config) = serde_json::from_str::<FlowConfigFile>(&raw_json)
            {
                ids.insert(config.flow_id.as_str().to_owned());
            } else if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                ids.insert(stem.to_owned());
            }
        }
    }

    ids
}

/// Seeds `{data_dir}/flow-templates/*.json` from `custom_definitions_root` (or the resolved
/// definitions root / build-time embedded fallback). Records seeded template IDs in `.seeded` so
/// user-deleted templates are never restored while newly dropped files in `definitions/flows/`
/// appear automatically after a restart, and runs the one-time `.layout-v5` refresh on existing
/// templates without restoring deleted ones.
pub async fn ensure_flow_templates_seeded_from(
    data_dir: &Path,
    custom_definitions_root: Option<&Path>,
) -> Result<(), DaemonError> {
    let templates_dir = data_dir.join(FLOW_TEMPLATES_SUBDIR);
    let marker_path = templates_dir.join(FLOW_TEMPLATES_SEEDED_MARKER);
    let layout_v5_path = templates_dir.join(FLOW_TEMPLATES_LAYOUT_V5_MARKER);
    let templates = preconfigured_flow_template_configs_from(custom_definitions_root);

    if !marker_path.exists() {
        tokio::fs::create_dir_all(&templates_dir).await?;
        let mut seeded_ids = HashSet::with_capacity(templates.len());
        for (config, _graph) in &templates {
            if resolve_existing_flow_template_path(data_dir, &config.flow_id)
                .await?
                .is_none()
            {
                let path = flow_template_config_path(data_dir, &config.flow_id);
                let pretty = serde_json::to_string_pretty(config)?;
                atomic_write_text(&path, &format!("{pretty}\n")).await?;
            }
            seeded_ids.insert(config.flow_id.as_str().to_owned());
        }

        atomic_write_text(&marker_path, &format_seeded_marker(&seeded_ids)).await?;
        atomic_write_text(&layout_v5_path, "layout-v5\n").await?;
        return Ok(());
    }

    let raw_marker = tokio::fs::read_to_string(&marker_path)
        .await
        .unwrap_or_default();
    let (mut seeded_ids, mut marker_dirty) = match parse_seeded_marker(&raw_marker) {
        Some(ids) => (ids, false),
        None => (collect_legacy_seeded_template_ids(&templates_dir).await, true),
    };

    for (config, _graph) in &templates {
        let id_str = config.flow_id.as_str();
        if !seeded_ids.contains(id_str) {
            if resolve_existing_flow_template_path(data_dir, &config.flow_id)
                .await?
                .is_none()
            {
                let path = flow_template_config_path(data_dir, &config.flow_id);
                let pretty = serde_json::to_string_pretty(config)?;
                atomic_write_text(&path, &format!("{pretty}\n")).await?;
            }
            seeded_ids.insert(id_str.to_owned());
            marker_dirty = true;
        }
    }

    if !layout_v5_path.exists() {
        for (config, _graph) in &templates {
            let path = flow_template_config_path(data_dir, &config.flow_id);
            if path.exists() {
                let pretty = serde_json::to_string_pretty(config)?;
                atomic_write_text(&path, &format!("{pretty}\n")).await?;
            }
        }
        atomic_write_text(&layout_v5_path, "layout-v5\n").await?;
    }

    if marker_dirty {
        atomic_write_text(&marker_path, &format_seeded_marker(&seeded_ids)).await?;
    }

    Ok(())
}

/// Seeds `{data_dir}/flow-templates/*.json` once when `.seeded` is absent, and migrates
/// existing template files once when `.layout-v4` is absent without restoring deleted templates.
pub async fn ensure_flow_templates_seeded(data_dir: &Path) -> Result<(), DaemonError> {
    ensure_flow_templates_seeded_from(data_dir, None).await
}

fn validate_flow_config_structure(
    config: &FlowConfigFile,
    require_one_based_order: bool,
) -> Result<(), DaemonError> {
    if config.schema_version != 1 {
        return Err(DaemonError::Unprocessable(format!(
            "Unsupported flow schema_version {}; expected 1",
            config.schema_version
        )));
    }

    if let Err(err) = validate_safe_flow_id(&config.flow_id) {
        return Err(DaemonError::Unprocessable(err.to_string()));
    }

    if config.name.trim().is_empty() {
        return Err(DaemonError::Unprocessable(
            "Flow 'name' must not be empty".to_owned(),
        ));
    }

    let expected_engine = TurnRoundFlowEngine.class_name();
    if config.engine_class != expected_engine {
        return Err(DaemonError::Unprocessable(format!(
            "Unsupported flow engine_class '{}'; expected '{expected_engine}'",
            config.engine_class
        )));
    }

    if config.start_node.node_id.as_str().trim().is_empty() {
        return Err(DaemonError::Unprocessable(
            "Flow 'start_node.node_id' must not be empty".to_owned(),
        ));
    }
    if config.end_node.node_id.as_str().trim().is_empty() {
        return Err(DaemonError::Unprocessable(
            "Flow 'end_node.node_id' must not be empty".to_owned(),
        ));
    }
    if config.start_node.node_id == config.end_node.node_id {
        return Err(DaemonError::Unprocessable(format!(
            "Flow 'start_node.node_id' and 'end_node.node_id' must be distinct (both are '{}')",
            config.start_node.node_id
        )));
    }

    // Explicitly reject any connection touching end_node BEFORE compile_config_to_graph strips legacy edges.
    let end_errors: Vec<ValidationError> = config
        .connections
        .iter()
        .filter(|conn| {
            conn.from_node == config.end_node.node_id || conn.to_node == config.end_node.node_id
        })
        .map(|conn| ValidationError::InvalidEndConnection {
            edge_id: conn.id.clone(),
            node_id: config.end_node.node_id.clone(),
        })
        .collect();
    if !end_errors.is_empty() {
        return Err(DaemonError::Validation(end_errors));
    }

    let mut turn_ids: HashSet<&str> = HashSet::with_capacity(config.turns.len());
    for (idx, turn) in config.turns.iter().enumerate() {
        let tid = turn.id.as_str();
        if tid.trim().is_empty() {
            return Err(DaemonError::Unprocessable(format!(
                "turns[{idx}].id must not be empty"
            )));
        }
        if !turn_ids.insert(tid) {
            return Err(DaemonError::Unprocessable(format!(
                "Duplicate turn id '{tid}' in flow config"
            )));
        }
        if require_one_based_order && turn.order_index < 1 {
            return Err(DaemonError::Unprocessable(format!(
                "Turn '{tid}' order_index must be >= 1 (got {})",
                turn.order_index
            )));
        }
        if turn.title.trim().is_empty() {
            return Err(DaemonError::Unprocessable(format!(
                "Turn '{tid}' title must not be empty"
            )));
        }
    }

    let mut round_ids: HashSet<&str> = HashSet::with_capacity(config.rounds.len());
    for (idx, round) in config.rounds.iter().enumerate() {
        let rid = round.id.as_str();
        if rid.trim().is_empty() {
            return Err(DaemonError::Unprocessable(format!(
                "rounds[{idx}].id must not be empty"
            )));
        }
        if !round_ids.insert(rid) {
            return Err(DaemonError::Unprocessable(format!(
                "Duplicate round id '{rid}' in flow config"
            )));
        }
        if require_one_based_order && round.order_index < 1 {
            return Err(DaemonError::Unprocessable(format!(
                "Round '{rid}' order_index must be >= 1 (got {})",
                round.order_index
            )));
        }
        if round.title.trim().is_empty() {
            return Err(DaemonError::Unprocessable(format!(
                "Round '{rid}' title must not be empty"
            )));
        }
        for turn_id in &round.turn_ids {
            if !turn_ids.contains(turn_id.as_str()) {
                return Err(DaemonError::Unprocessable(format!(
                    "Round '{rid}' references unknown turn_id '{turn_id}'"
                )));
            }
        }
    }

    let agent_node_ids: HashSet<&str> = config
        .agents
        .iter()
        .map(|agent| agent.node_id.as_str())
        .collect();
    let loop_node_ids: HashSet<&str> = config
        .loops
        .iter()
        .map(|lp| lp.node_id.as_str())
        .collect();

    for input in &config.inputs {
        if let Some(ref tid) = input.turn_id
            && !turn_ids.contains(tid.as_str())
        {
            return Err(DaemonError::Unprocessable(format!(
                "Input node '{}' references unknown turn_id '{tid}'",
                input.node_id
            )));
        }
    }

    for agent in &config.agents {
        if let Some(ref tid) = agent.turn_id
            && !turn_ids.contains(tid.as_str())
        {
            return Err(DaemonError::Unprocessable(format!(
                "Agent node '{}' references unknown turn_id '{tid}'",
                agent.node_id
            )));
        }
        if let Some(ref rid) = agent.round_id
            && !round_ids.contains(rid.as_str())
        {
            return Err(DaemonError::Unprocessable(format!(
                "Agent node '{}' references unknown round_id '{rid}'",
                agent.node_id
            )));
        }
        if let Some(ref lid) = agent.parent_loop_id
            && !loop_node_ids.contains(lid.as_str())
        {
            return Err(DaemonError::Unprocessable(format!(
                "Agent node '{}' references unknown parent_loop_id '{lid}'",
                agent.node_id
            )));
        }
    }

    for lp in &config.loops {
        if let Some(ref tid) = lp.turn_id
            && !turn_ids.contains(tid.as_str())
        {
            return Err(DaemonError::Unprocessable(format!(
                "Loop node '{}' references unknown turn_id '{tid}'",
                lp.node_id
            )));
        }
        if let Some(ref rid) = lp.round_id
            && !round_ids.contains(rid.as_str())
        {
            return Err(DaemonError::Unprocessable(format!(
                "Loop node '{}' references unknown round_id '{rid}'",
                lp.node_id
            )));
        }
        for member_id in &lp.member_node_ids {
            if !agent_node_ids.contains(member_id.as_str()) {
                return Err(DaemonError::Unprocessable(format!(
                    "Loop node '{}' references unknown member_node_id '{member_id}'",
                    lp.node_id
                )));
            }
        }
    }

    Ok(())
}

/// Scans `{data_dir}/flows/*.json` on startup and registers any valid disk-defined flows
/// not yet present in SQLite.
pub async fn sync_disk_flows_into_db(db: &DaemonDb, data_dir: &Path) -> Result<(), DaemonError> {
    let flows_dir = data_dir.join(FLOWS_SUBDIR);
    if !flows_dir.is_dir() {
        return Ok(());
    }

    let mut entries = tokio::fs::read_dir(&flows_dir).await?;
    let mut paths = Vec::new();
    while let Some(entry) = entries.next_entry().await? {
        let path = entry.path();
        let file_name = entry.file_name();
        let name_str = file_name.to_string_lossy();
        if name_str.starts_with('.') {
            continue;
        }
        if path.is_file() && path.extension().and_then(|ext| ext.to_str()) == Some("json") {
            paths.push(path);
        }
    }
    paths.sort();

    let engine = TurnRoundFlowEngine;
    let mut parsed_flows: Vec<(Option<u32>, FlowGraph)> = Vec::new();
    for path in paths {
        let Ok(raw_json) = tokio::fs::read_to_string(&path).await else {
            continue;
        };
        if detect_secret_pattern(&raw_json).is_some() {
            tracing::warn!(
                path = %path.display(),
                "ignoring disk flow json containing forbidden secret pattern"
            );
            continue;
        }
        let Ok(mut config) = serde_json::from_str::<FlowConfigFile>(&raw_json) else {
            tracing::warn!(path = %path.display(), "ignoring malformed disk flow json");
            continue;
        };
        if let Err(err) = validate_flow_config_structure(&config, false) {
            tracing::warn!(
                path = %path.display(),
                error = %err,
                "ignoring disk flow json that failed structural validation"
            );
            continue;
        }
        config.is_template = false;
        let sort_index = config.sort_index;
        let Ok(graph) = engine.compile_config_to_graph(&config) else {
            tracing::warn!(path = %path.display(), "ignoring disk flow json that failed compilation");
            continue;
        };
        if validate_flow(&graph).is_err() {
            tracing::warn!(path = %path.display(), "ignoring disk flow json that failed validation");
            continue;
        }
        parsed_flows.push((sort_index, graph));
    }

    parsed_flows.sort_by(|(sort_a, graph_a), (sort_b, graph_b)| {
        definition_sort_key(*sort_a, graph_a.id.as_str())
            .cmp(&definition_sort_key(*sort_b, graph_b.id.as_str()))
    });

    for (_, graph) in parsed_flows {
        if db.get_flow(&graph.id).await?.is_none() {
            let _ = db.upsert_flow(&graph).await?;
        }
    }

    Ok(())
}

async fn resolve_existing_flow_template_path(
    data_dir: &Path,
    template_id: &FlowId,
) -> Result<Option<PathBuf>, DaemonError> {
    let direct = flow_template_config_path(data_dir, template_id);
    if direct.is_file() {
        return Ok(Some(direct));
    }

    let templates_dir = data_dir.join(FLOW_TEMPLATES_SUBDIR);
    if !templates_dir.is_dir() {
        return Ok(None);
    }

    let mut entries = tokio::fs::read_dir(&templates_dir).await?;
    let mut paths = Vec::new();
    while let Some(entry) = entries.next_entry().await? {
        let path = entry.path();
        let file_name = entry.file_name();
        let name_str = file_name.to_string_lossy();
        if name_str.starts_with('.') {
            continue;
        }
        if path.is_file() && path.extension().and_then(|ext| ext.to_str()) == Some("json") {
            paths.push(path);
        }
    }
    paths.sort();

    for path in paths {
        let Ok(raw_json) = tokio::fs::read_to_string(&path).await else {
            continue;
        };
        if detect_secret_pattern(&raw_json).is_some() {
            continue;
        }
        if let Ok(config) = serde_json::from_str::<FlowConfigFile>(&raw_json)
            && config.flow_id == *template_id
        {
            return Ok(Some(path));
        }
    }

    Ok(None)
}

/// Reads and compiles all `{data_dir}/flow-templates/*.json` files via [`TurnRoundFlowEngine`],
/// seeding from `custom_definitions_root` if provided, ordered by optional `sort_index` then
/// ascending `flow_id`.
pub async fn list_flow_template_graphs_from(
    data_dir: &Path,
    custom_definitions_root: Option<&Path>,
) -> Result<Vec<FlowGraph>, DaemonError> {
    ensure_flow_templates_seeded_from(data_dir, custom_definitions_root).await?;

    let templates_dir = data_dir.join(FLOW_TEMPLATES_SUBDIR);
    let mut entries = tokio::fs::read_dir(&templates_dir).await?;
    let engine = TurnRoundFlowEngine;
    let mut graphs: Vec<(Option<u32>, FlowGraph)> = Vec::new();

    while let Some(entry) = entries.next_entry().await? {
        let path = entry.path();
        let file_name = entry.file_name();
        let name_str = file_name.to_string_lossy();
        if name_str.starts_with('.') {
            continue;
        }
        if !path.is_file() || path.extension().and_then(|ext| ext.to_str()) != Some("json") {
            continue;
        }
        let raw_json = tokio::fs::read_to_string(&path).await?;
        if let Some(pattern) = detect_secret_pattern(&raw_json) {
            tracing::warn!(
                path = %path.display(),
                pattern,
                "skipping flow template json containing forbidden secret pattern"
            );
            continue;
        }
        let config: FlowConfigFile = match serde_json::from_str(&raw_json) {
            Ok(parsed) => parsed,
            Err(err) => {
                tracing::warn!(path = %path.display(), error = %err, "skipping malformed flow template json");
                continue;
            }
        };
        let sort_index = config.sort_index;
        let graph = match engine.compile_config_to_graph(&config) {
            Ok(compiled) => compiled,
            Err(err) => {
                tracing::warn!(path = %path.display(), error = %err, "skipping invalid flow template json");
                continue;
            }
        };
        graphs.push((sort_index, graph));
    }

    graphs.sort_by(|(sort_a, graph_a), (sort_b, graph_b)| {
        definition_sort_key(*sort_a, graph_a.id.as_str())
            .cmp(&definition_sort_key(*sort_b, graph_b.id.as_str()))
    });
    Ok(graphs.into_iter().map(|(_, graph)| graph).collect())
}

/// Reads and compiles all `{data_dir}/flow-templates/*.json` files via [`TurnRoundFlowEngine`],
/// ordered by optional `sort_index` then ascending `flow_id`.
pub async fn list_flow_template_graphs(data_dir: &Path) -> Result<Vec<FlowGraph>, DaemonError> {
    list_flow_template_graphs_from(data_dir, None).await
}

/// Loads the [`FlowConfigFileDocument`] for a template under `{data_dir}/flow-templates/`.
pub async fn load_flow_template_config_document(
    data_dir: &Path,
    template_id: &FlowId,
) -> Result<FlowConfigFileDocument, DaemonError> {
    ensure_flow_templates_seeded(data_dir).await?;
    let safe_id = validate_safe_flow_id(template_id)
        .map_err(map_safe_id_err)?
        .to_owned();
    let Some(path) = resolve_existing_flow_template_path(data_dir, template_id).await? else {
        return Err(DaemonError::NotFound(format!(
            "flow template '{template_id}' not found"
        )));
    };

    let raw_json = tokio::fs::read_to_string(&path).await?;
    let config: FlowConfigFile = serde_json::from_str(&raw_json)?;
    let relative_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .map_or_else(|| format!("{safe_id}.json"), str::to_owned);
    Ok(FlowConfigFileDocument {
        flow_id: template_id.clone(),
        is_template: true,
        engine_class: config.engine_class.clone(),
        file_path: format!("{FLOW_TEMPLATES_SUBDIR}/{relative_name}"),
        config,
        raw_json,
    })
}

/// Duplicates `{data_dir}/flow-templates/{id}.json` to `{data_dir}/flow-templates/{copy_id}.json`
/// and returns the compiled [`FlowGraph`].
pub async fn duplicate_flow_template_on_disk(
    data_dir: &Path,
    template_id: &FlowId,
) -> Result<FlowGraph, DaemonError> {
    ensure_flow_templates_seeded(data_dir).await?;
    let _ = validate_safe_flow_id(template_id).map_err(map_safe_id_err)?;
    let Some(source_path) = resolve_existing_flow_template_path(data_dir, template_id).await?
    else {
        return Err(DaemonError::NotFound(format!(
            "flow template '{template_id}' not found"
        )));
    };

    let raw_json = tokio::fs::read_to_string(&source_path).await?;

    let mut config: FlowConfigFile = serde_json::from_str(&raw_json)?;
    let copy_id = FlowId::new(generate_prefixed_ulid("tpl"));
    config.flow_id = copy_id.clone();
    config.name = format!("{} Copy", config.name);
    config.is_template = true;

    let compiled = TurnRoundFlowEngine.compile_config_to_graph(&config)?;
    let dest_path = flow_template_config_path(data_dir, &copy_id);
    let pretty = serde_json::to_string_pretty(&config)?;
    atomic_write_text(&dest_path, &format!("{pretty}\n")).await?;

    Ok(compiled)
}

/// Deletes a template file under `{data_dir}/flow-templates/` permanently, seeding first from
/// `custom_definitions_root` when provided.
pub async fn delete_flow_template_on_disk_from(
    data_dir: &Path,
    template_id: &FlowId,
    custom_definitions_root: Option<&Path>,
) -> Result<(), DaemonError> {
    ensure_flow_templates_seeded_from(data_dir, custom_definitions_root).await?;
    let _ = validate_safe_flow_id(template_id).map_err(map_safe_id_err)?;
    let Some(path) = resolve_existing_flow_template_path(data_dir, template_id).await? else {
        return Err(DaemonError::NotFound(format!(
            "flow template '{template_id}' not found"
        )));
    };
    match tokio::fs::remove_file(&path).await {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Err(DaemonError::NotFound(
            format!("flow template '{template_id}' not found"),
        )),
        Err(err) => Err(DaemonError::Io(err)),
    }
}

/// Deletes a template file under `{data_dir}/flow-templates/` permanently.
pub async fn delete_flow_template_on_disk(
    data_dir: &Path,
    template_id: &FlowId,
) -> Result<(), DaemonError> {
    delete_flow_template_on_disk_from(data_dir, template_id, None).await
}

// ─── REST ROUTER & HANDLERS ─────────────────────────────────────────────────

/// Sub-router for declarative flow & flow-template config files, import/export, duplication,
/// and deletion (nested under `/api`).
pub fn flow_configs_router() -> Router<AppState> {
    Router::new()
        .route("/flows/import", post(import_flow))
        .route("/flows/{id}/export", get(export_flow))
        .route("/flows/{id}/config-file", get(get_flow_config_file))
        .route("/flows/{id}/duplicate", post(duplicate_flow))
        .route("/flow-graph-templates", get(list_flow_graph_templates))
        .route(
            "/flow-graph-templates/import",
            post(import_flow_template),
        )
        .route(
            "/flow-graph-templates/{id}/export",
            get(export_flow_template),
        )
        .route(
            "/flow-graph-templates/{id}/config-file",
            get(get_flow_template_config_file),
        )
        .route(
            "/flow-graph-templates/{id}/duplicate",
            post(duplicate_flow_template),
        )
        .route("/flow-graph-templates/{id}", delete(delete_flow_template))
}

fn validate_and_compile_imported_flow(
    raw_value: serde_json::Value,
    is_template: bool,
) -> Result<(FlowConfigFile, FlowGraph), DaemonError> {
    let raw_text = serde_json::to_string(&raw_value)
        .map_err(|err| DaemonError::Unprocessable(format!("Invalid JSON payload: {err}")))?;
    if let Some(pattern) = detect_secret_pattern(&raw_text) {
        return Err(DaemonError::Unprocessable(format!(
            "Flow import rejected: forbidden secret/API-key pattern ({pattern}) detected"
        )));
    }

    let mut config: FlowConfigFile = serde_json::from_value(raw_value).map_err(|err| {
        DaemonError::Unprocessable(format!("Invalid FlowConfigFile schema: {err}"))
    })?;

    validate_flow_config_structure(&config, true)?;

    config.is_template = is_template;
    let graph = TurnRoundFlowEngine
        .compile_config_to_graph(&config)
        .map_err(|err| DaemonError::Unprocessable(err.to_string()))?;

    if let Err(errors) = validate_flow(&graph) {
        return Err(DaemonError::Validation(errors));
    }

    Ok((config, graph))
}

async fn import_flow(
    State(state): State<AppState>,
    Json(raw_value): Json<serde_json::Value>,
) -> Result<(StatusCode, Json<FlowGraph>), DaemonError> {
    let (_config, graph) = validate_and_compile_imported_flow(raw_value, false)?;
    state.db.upsert_flow(&graph).await?;
    let _ = sync_flow_config_file_on_disk(&state.data_dir, &graph).await?;
    Ok((StatusCode::CREATED, Json(graph)))
}

async fn export_flow(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<FlowConfigFile>, DaemonError> {
    let flow_id = FlowId::new(id);
    let _ = validate_safe_flow_id(&flow_id).map_err(map_safe_id_err)?;
    let Some(graph) = state.db.get_flow(&flow_id).await? else {
        return Err(DaemonError::NotFound(format!("flow '{flow_id}' not found")));
    };
    let config = TurnRoundFlowEngine.extract_config_file(&graph, false);
    Ok(Json(config))
}

async fn import_flow_template(
    State(state): State<AppState>,
    Json(raw_value): Json<serde_json::Value>,
) -> Result<(StatusCode, Json<FlowGraph>), DaemonError> {
    ensure_flow_templates_seeded(&state.data_dir).await?;
    let (config, graph) = validate_and_compile_imported_flow(raw_value, true)?;
    let path = flow_template_config_path(&state.data_dir, &config.flow_id);
    let pretty = serde_json::to_string_pretty(&config)?;
    atomic_write_text(&path, &format!("{pretty}\n")).await?;
    Ok((StatusCode::CREATED, Json(graph)))
}

async fn export_flow_template(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<FlowConfigFile>, DaemonError> {
    let template_id = FlowId::new(id);
    let doc = load_flow_template_config_document(&state.data_dir, &template_id).await?;
    Ok(Json(doc.config))
}

/// Deletes a persisted flow in SQLite and its `{data_dir}/flows/{id}.json` config file.
pub async fn delete_flow_handler(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<StatusCode, DaemonError> {
    let flow_id = FlowId::new(id);
    let _ = validate_safe_flow_id(&flow_id).map_err(map_safe_id_err)?;
    let deleted = state.db.delete_flow(&flow_id).await?;
    delete_flow_config_file_on_disk(&state.data_dir, &flow_id).await?;
    if deleted {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(DaemonError::NotFound(format!("flow '{flow_id}' not found")))
    }
}

async fn get_flow_config_file(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<FlowConfigFileDocument>, DaemonError> {
    let flow_id = FlowId::new(id);
    let _ = validate_safe_flow_id(&flow_id).map_err(map_safe_id_err)?;
    let Some(graph) = state.db.get_flow(&flow_id).await? else {
        return Err(DaemonError::NotFound(format!("flow '{flow_id}' not found")));
    };
    let doc = load_flow_config_document(&state.data_dir, &graph).await?;
    Ok(Json(doc))
}

async fn duplicate_flow(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<(StatusCode, Json<FlowGraph>), DaemonError> {
    let flow_id = FlowId::new(id);
    let _ = validate_safe_flow_id(&flow_id).map_err(map_safe_id_err)?;
    let Some(mut graph) = state.db.get_flow(&flow_id).await? else {
        return Err(DaemonError::NotFound(format!("flow '{flow_id}' not found")));
    };

    let new_id = FlowId::new(generate_prefixed_ulid("flw"));
    graph.id = new_id.clone();
    graph.name = format!("{} Copy", graph.name);
    if let Some(ref mut ui_meta) = graph.ui_meta {
        ui_meta.is_template = false;
        ui_meta.engine_class = Some(TurnRoundFlowEngine.class_name().to_owned());
        ui_meta.config_file_path = Some(format!("{FLOWS_SUBDIR}/{new_id}.json"));
    }

    if let Err(errors) = validate_flow(&graph) {
        return Err(DaemonError::Validation(errors));
    }

    state.db.upsert_flow(&graph).await?;
    let _ = sync_flow_config_file_on_disk(&state.data_dir, &graph).await?;

    Ok((StatusCode::CREATED, Json(graph)))
}

async fn list_flow_graph_templates(
    State(state): State<AppState>,
) -> Result<Json<Vec<FlowGraph>>, DaemonError> {
    let templates = list_flow_template_graphs(&state.data_dir).await?;
    Ok(Json(templates))
}

async fn get_flow_template_config_file(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<FlowConfigFileDocument>, DaemonError> {
    let template_id = FlowId::new(id);
    let doc = load_flow_template_config_document(&state.data_dir, &template_id).await?;
    Ok(Json(doc))
}

async fn duplicate_flow_template(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<(StatusCode, Json<FlowGraph>), DaemonError> {
    let template_id = FlowId::new(id);
    let duplicated = duplicate_flow_template_on_disk(&state.data_dir, &template_id).await?;
    Ok((StatusCode::CREATED, Json(duplicated)))
}

async fn delete_flow_template(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<StatusCode, DaemonError> {
    let template_id = FlowId::new(id);
    delete_flow_template_on_disk(&state.data_dir, &template_id).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use crate::agent_configs::preconfigured_flow_graph_templates;

    use super::*;

    #[test]
    fn validates_safe_flow_ids_and_prevents_path_traversal() {
        assert!(validate_safe_flow_id(&FlowId::from("tpl_software_factory")).is_ok());
        assert!(validate_safe_flow_id(&FlowId::from("flow-alpha_01")).is_ok());
        assert!(validate_safe_flow_id(&FlowId::from("../escape")).is_err());
        assert!(validate_safe_flow_id(&FlowId::from("a/b")).is_err());
        assert!(validate_safe_flow_id(&FlowId::from("")).is_err());

        let base = Path::new("/tmp/prometheon-data");
        assert!(flow_config_path(base, &FlowId::from("../escape")).starts_with(base.join(FLOWS_SUBDIR)));
        assert!(
            flow_template_config_path(base, &FlowId::from("../escape"))
                .starts_with(base.join(FLOW_TEMPLATES_SUBDIR))
        );
    }

    #[tokio::test]
    async fn seeded_templates_persist_once_and_respect_deletion()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = TempDir::new()?;
        let templates = list_flow_template_graphs(tmp.path()).await?;
        assert_eq!(templates.len(), 4);
        assert!(tmp.path().join(FLOW_TEMPLATES_SUBDIR).join(FLOW_TEMPLATES_SEEDED_MARKER).exists());
        assert!(tmp.path().join(FLOW_TEMPLATES_SUBDIR).join(FLOW_TEMPLATES_LAYOUT_V5_MARKER).exists());

        delete_flow_template_on_disk(tmp.path(), &FlowId::from("tpl_direct_cli_harness")).await?;
        let remaining = list_flow_template_graphs(tmp.path()).await?;
        assert_eq!(remaining.len(), 3);
        assert!(
            !remaining
                .iter()
                .any(|t| t.id.as_str() == "tpl_direct_cli_harness")
        );

        Ok(())
    }

    #[tokio::test]
    async fn layout_v4_migration_refreshes_existing_templates_without_restoring_deleted()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = TempDir::new()?;
        let templates_dir = tmp.path().join(FLOW_TEMPLATES_SUBDIR);
        tokio::fs::create_dir_all(&templates_dir).await?;

        let engine = TurnRoundFlowEngine;
        let all_templates = preconfigured_flow_graph_templates();
        for mut template in all_templates {
            if template.id.as_str() == "tpl_direct_cli_harness" {
                // Simulate previously deleted built-in template.
                continue;
            }
            for node in &mut template.nodes {
                node.position.x = 0.0;
                node.position.y = 0.0;
            }
            let path = flow_template_config_path(tmp.path(), &template.id);
            let config = engine.extract_config_file(&template, true);
            let pretty = serde_json::to_string_pretty(&config)?;
            atomic_write_text(&path, &format!("{pretty}\n")).await?;
        }
        atomic_write_text(&templates_dir.join(FLOW_TEMPLATES_SEEDED_MARKER), "seeded\n").await?;

        let migrated = list_flow_template_graphs(tmp.path()).await?;
        assert_eq!(migrated.len(), 3);
        assert!(
            !migrated
                .iter()
                .any(|t| t.id.as_str() == "tpl_direct_cli_harness")
        );
        assert!(templates_dir.join(FLOW_TEMPLATES_LAYOUT_V5_MARKER).exists());

        let sf = migrated
            .iter()
            .find(|t| t.id.as_str() == "tpl_software_factory")
            .ok_or("missing tpl_software_factory")?;
        assert!(sf.nodes.iter().any(|n| n.position.x >= 640.0));

        Ok(())
    }

    fn test_flow_template_json(flow_id: &str, sort_index: Option<u32>) -> serde_json::Value {
        let mut obj = serde_json::json!({
            "schema_version": 1,
            "flow_id": flow_id,
            "name": format!("Template {flow_id}"),
            "description": "Flow template for directory-scan ordering test",
            "is_template": true,
            "template_badge": null,
            "engine_class": "TurnRoundFlowEngine",
            "start_node": { "node_id": "node-start", "label": "Start", "position": { "x": 20.0, "y": 100.0 } },
            "end_node": { "node_id": "node-end", "label": "End", "position": { "x": 620.0, "y": 100.0 } },
            "rounds": [],
            "turns": [
                {
                    "id": "turn_1",
                    "order_index": 1,
                    "title": "1 Step",
                    "description": "Single step",
                    "output_name": "notes",
                    "output_kind": "Text"
                }
            ],
            "inputs": [],
            "agents": [
                {
                    "node_id": "node-worker",
                    "label": "Worker",
                    "agent_id": null,
                    "agent_name": "Worker",
                    "agent_role": "Dev",
                    "cli_bin": "codex",
                    "args_template": [],
                    "prompt_template": "Test",
                    "output_kind": "Text",
                    "turn_id": "turn_1",
                    "position": { "x": 300.0, "y": 100.0 }
                }
            ],
            "loops": [],
            "connections": [
                {
                    "id": "e_start_worker",
                    "from_node": "node-start",
                    "from_port": "out",
                    "to_node": "node-worker",
                    "to_port": "prompt",
                    "kind": "Forward",
                    "interaction": "OutputHandoff"
                }
            ]
        });
        if let Some(idx) = sort_index {
            obj["sort_index"] = serde_json::json!(idx);
        }
        obj
    }

    #[tokio::test]
    async fn flow_templates_order_by_sort_index_then_id_and_preserve_sort_index_on_seed()
    -> Result<(), Box<dyn std::error::Error>> {
        let defs = TempDir::new()?;
        let data_dir = TempDir::new()?;
        let defs_flows = defs.path().join("flows");
        tokio::fs::create_dir_all(&defs_flows).await?;

        for (id, sort_index) in [
            ("tpl_no_idx", None),
            ("tpl_z_first", Some(1)),
            ("tpl_b_tie", Some(2)),
            ("tpl_a_tie", Some(2)),
        ] {
            tokio::fs::write(
                defs_flows.join(format!("{id}.json")),
                serde_json::to_string_pretty(&test_flow_template_json(id, sort_index))?,
            )
            .await?;
        }

        let listed = list_flow_template_graphs_from(data_dir.path(), Some(defs.path())).await?;
        let ids: Vec<&str> = listed.iter().map(|g| g.id.as_str()).collect();
        assert_eq!(ids, vec!["tpl_z_first", "tpl_a_tie", "tpl_b_tie", "tpl_no_idx"]);

        let seeded_raw = tokio::fs::read_to_string(flow_template_config_path(
            data_dir.path(),
            &FlowId::from("tpl_z_first"),
        ))
        .await?;
        let seeded_cfg: FlowConfigFile = serde_json::from_str(&seeded_raw)?;
        assert_eq!(seeded_cfg.sort_index, Some(1));

        Ok(())
    }

    #[tokio::test]
    async fn dropped_flow_template_in_definitions_or_data_dir_appears_after_restart_without_restoring_deleted()
    -> Result<(), Box<dyn std::error::Error>> {
        let defs = TempDir::new()?;
        let data_dir = TempDir::new()?;
        let defs_flows = defs.path().join("flows");
        tokio::fs::create_dir_all(&defs_flows).await?;

        for (id, sort_index) in [("tpl_one", Some(10)), ("tpl_two", Some(20))] {
            tokio::fs::write(
                defs_flows.join(format!("{id}.json")),
                serde_json::to_string_pretty(&test_flow_template_json(id, sort_index))?,
            )
            .await?;
        }

        // Boot 1: seeds tpl_one and tpl_two.
        let boot1 = list_flow_template_graphs_from(data_dir.path(), Some(defs.path())).await?;
        assert_eq!(
            boot1.iter().map(|g| g.id.as_str()).collect::<Vec<_>>(),
            vec!["tpl_one", "tpl_two"]
        );

        // User deletes tpl_two.
        delete_flow_template_on_disk_from(
            data_dir.path(),
            &FlowId::from("tpl_two"),
            Some(defs.path()),
        )
        .await?;

        // Drop a new template into definitions/flows and another into {data_dir}/flow-templates.
        tokio::fs::write(
            defs_flows.join("tpl_from_defs.json"),
            serde_json::to_string_pretty(&test_flow_template_json("tpl_from_defs", Some(0)))?,
        )
        .await?;
        tokio::fs::write(
            data_dir
                .path()
                .join(FLOW_TEMPLATES_SUBDIR)
                .join("custom_filename.json"),
            serde_json::to_string_pretty(&test_flow_template_json("tpl_from_data", Some(1)))?,
        )
        .await?;

        // Boot 2 (restart): both dropped templates appear in sort_index order; deleted tpl_two stays deleted.
        let boot2 = list_flow_template_graphs_from(data_dir.path(), Some(defs.path())).await?;
        assert_eq!(
            boot2.iter().map(|g| g.id.as_str()).collect::<Vec<_>>(),
            vec!["tpl_from_defs", "tpl_from_data", "tpl_one"]
        );

        Ok(())
    }
}
