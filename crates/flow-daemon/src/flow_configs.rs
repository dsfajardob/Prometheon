#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

use std::path::{Path, PathBuf};

use axum::{
    Json, Router,
    extract::{Path as AxumPath, State},
    http::StatusCode,
    routing::{delete, get, post},
};
use flow_contracts::{
    FlowConfigFile, FlowConfigFileDocument, FlowEngineBackend, FlowGraph, FlowId,
    generate_prefixed_ulid,
};
use flow_engine::{TurnRoundFlowEngine, validate_flow};
use tokio::io::AsyncWriteExt;

use crate::{
    agent_configs::preconfigured_flow_graph_templates, error::DaemonError, routes::AppState,
};

pub const FLOWS_SUBDIR: &str = "flows";
pub const FLOW_TEMPLATES_SUBDIR: &str = "flow-templates";
const FLOW_TEMPLATES_SEEDED_MARKER: &str = ".seeded";
const FLOW_TEMPLATES_LAYOUT_V3_MARKER: &str = ".layout-v3";

const CANONICAL_TEMPLATE_ORDER: [&str; 4] = [
    "tpl_software_factory",
    "tpl_nano_banana_studio",
    "tpl_code_qa_loop",
    "tpl_direct_cli_harness",
];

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

/// Seeds `{data_dir}/flow-templates/*.json` once when `.seeded` is absent, and migrates
/// existing template files once when `.layout-v3` is absent without restoring deleted templates.
pub async fn ensure_flow_templates_seeded(data_dir: &Path) -> Result<(), DaemonError> {
    let templates_dir = data_dir.join(FLOW_TEMPLATES_SUBDIR);
    let marker_path = templates_dir.join(FLOW_TEMPLATES_SEEDED_MARKER);
    let layout_v3_path = templates_dir.join(FLOW_TEMPLATES_LAYOUT_V3_MARKER);
    let engine = TurnRoundFlowEngine;

    if !marker_path.exists() {
        tokio::fs::create_dir_all(&templates_dir).await?;
        for template in preconfigured_flow_graph_templates() {
            let path = flow_template_config_path(data_dir, &template.id);
            let config = engine.extract_config_file(&template, true);
            let pretty = serde_json::to_string_pretty(&config)?;
            atomic_write_text(&path, &format!("{pretty}\n")).await?;
        }

        atomic_write_text(&marker_path, "seeded\n").await?;
        atomic_write_text(&layout_v3_path, "layout-v3\n").await?;
        return Ok(());
    }

    if !layout_v3_path.exists() {
        for template in preconfigured_flow_graph_templates() {
            let path = flow_template_config_path(data_dir, &template.id);
            if path.exists() {
                let config = engine.extract_config_file(&template, true);
                let pretty = serde_json::to_string_pretty(&config)?;
                atomic_write_text(&path, &format!("{pretty}\n")).await?;
            }
        }
        atomic_write_text(&layout_v3_path, "layout-v3\n").await?;
    }

    Ok(())
}

fn canonical_template_rank(flow_id: &FlowId) -> (usize, &str) {
    let rank = CANONICAL_TEMPLATE_ORDER
        .iter()
        .position(|candidate| *candidate == flow_id.as_str())
        .unwrap_or(CANONICAL_TEMPLATE_ORDER.len());
    (rank, flow_id.as_str())
}

/// Reads and compiles all `{data_dir}/flow-templates/*.json` files via [`TurnRoundFlowEngine`],
/// sorted deterministically.
pub async fn list_flow_template_graphs(data_dir: &Path) -> Result<Vec<FlowGraph>, DaemonError> {
    ensure_flow_templates_seeded(data_dir).await?;

    let templates_dir = data_dir.join(FLOW_TEMPLATES_SUBDIR);
    let mut entries = tokio::fs::read_dir(&templates_dir).await?;
    let engine = TurnRoundFlowEngine;
    let mut graphs = Vec::new();

    while let Some(entry) = entries.next_entry().await? {
        let path = entry.path();
        let file_name = entry.file_name();
        let name_str = file_name.to_string_lossy();
        if name_str.starts_with('.') {
            continue;
        }
        if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
            continue;
        }
        let raw_json = tokio::fs::read_to_string(&path).await?;
        let config: FlowConfigFile = serde_json::from_str(&raw_json)?;
        let graph = engine.compile_config_to_graph(&config)?;
        graphs.push(graph);
    }

    graphs.sort_by(|a, b| canonical_template_rank(&a.id).cmp(&canonical_template_rank(&b.id)));
    Ok(graphs)
}

/// Loads the [`FlowConfigFileDocument`] for a template under `{data_dir}/flow-templates/{id}.json`.
pub async fn load_flow_template_config_document(
    data_dir: &Path,
    template_id: &FlowId,
) -> Result<FlowConfigFileDocument, DaemonError> {
    ensure_flow_templates_seeded(data_dir).await?;
    let safe_id = validate_safe_flow_id(template_id)
        .map_err(map_safe_id_err)?
        .to_owned();
    let path = flow_template_config_path(data_dir, template_id);

    let raw_json = match tokio::fs::read_to_string(&path).await {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err(DaemonError::NotFound(format!(
                "flow template '{template_id}' not found"
            )));
        }
        Err(err) => return Err(DaemonError::Io(err)),
    };

    let config: FlowConfigFile = serde_json::from_str(&raw_json)?;
    Ok(FlowConfigFileDocument {
        flow_id: template_id.clone(),
        is_template: true,
        engine_class: config.engine_class.clone(),
        file_path: format!("{FLOW_TEMPLATES_SUBDIR}/{safe_id}.json"),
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
    let source_path = flow_template_config_path(data_dir, template_id);

    let raw_json = match tokio::fs::read_to_string(&source_path).await {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err(DaemonError::NotFound(format!(
                "flow template '{template_id}' not found"
            )));
        }
        Err(err) => return Err(DaemonError::Io(err)),
    };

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

/// Deletes `{data_dir}/flow-templates/{id}.json` permanently.
pub async fn delete_flow_template_on_disk(
    data_dir: &Path,
    template_id: &FlowId,
) -> Result<(), DaemonError> {
    ensure_flow_templates_seeded(data_dir).await?;
    let _ = validate_safe_flow_id(template_id).map_err(map_safe_id_err)?;
    let path = flow_template_config_path(data_dir, template_id);
    match tokio::fs::remove_file(&path).await {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Err(DaemonError::NotFound(
            format!("flow template '{template_id}' not found"),
        )),
        Err(err) => Err(DaemonError::Io(err)),
    }
}

// ─── REST ROUTER & HANDLERS ─────────────────────────────────────────────────

/// Sub-router for declarative flow & flow-template config files, duplication, and deletion
/// (nested under `/api`).
pub fn flow_configs_router() -> Router<AppState> {
    Router::new()
        .route("/flows/{id}/config-file", get(get_flow_config_file))
        .route("/flows/{id}/duplicate", post(duplicate_flow))
        .route("/flow-graph-templates", get(list_flow_graph_templates))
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
        assert!(tmp.path().join(FLOW_TEMPLATES_SUBDIR).join(FLOW_TEMPLATES_LAYOUT_V3_MARKER).exists());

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
    async fn layout_v3_migration_refreshes_existing_templates_without_restoring_deleted()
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
        assert!(templates_dir.join(FLOW_TEMPLATES_LAYOUT_V3_MARKER).exists());

        let sf = migrated
            .iter()
            .find(|t| t.id.as_str() == "tpl_software_factory")
            .ok_or("missing tpl_software_factory")?;
        assert!(sf.nodes.iter().any(|n| n.position.x >= 640.0));

        Ok(())
    }
}
