#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! The flow tree over HTTP (TREE-01C): which flows and templates run which
//! (`GET /api/flows/use-counts`, read from the definition files and the index only), archiving a
//! flow that others may run, and a flow exported with every flow it runs and imported again as
//! one (`?bundle=true` on the export, a bundle given to `POST /api/flows/import`). An import
//! checks every flow of the bundle before it writes any, and writes all of them or none.

use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroU32,
};

use axum::{
    Json, Router,
    extract::{Path as AxumPath, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use flow_contracts::{
    ArchiveFlowRequest, ArchiveFlowResponse, BundledFlowImportResponse, FlowConfigFile,
    FlowConsumerRef, FlowGraph, FlowId, FlowTreeBundle, FlowUseCountsEntry, MAX_BUNDLE_FLOWS,
    NodeKind, now_utc_ms,
};
use flow_engine::flow_tree_bundle::{
    build_flow_tree_bundle, compute_flow_use_counts, plan_bundled_flow_import,
};
use serde_json::{Value, json};

use crate::{
    definitions::ensure_no_secret,
    error::DaemonError,
    flow_configs::{
        FLOWS_SUBDIR, FlowAt, FlowFileSource, delete_flow_config_file_on_disk,
        list_valid_flow_configs, load_flow_at, persist_flow_file_first,
        persist_flow_file_with_settings, prepare_imported_flow, refuse_broken_flow_trees,
        validate_safe_flow_id,
    },
    routes::AppState,
};

pub fn flow_tree_router() -> Router<AppState> {
    Router::new()
        .route("/flows/use-counts", get(get_flow_use_counts))
        .route("/flows/{id}/archive", post(archive_flow))
}

/// Per flow or template, the flows it runs and those that run it, at any depth. Reads only.
async fn get_flow_use_counts(
    State(state): State<AppState>,
) -> Result<Json<Vec<FlowUseCountsEntry>>, DaemonError> {
    let flows = list_valid_flow_configs(&state.db, &state.data_dir).await?;
    Ok(Json(compute_flow_use_counts(&flows)))
}

/// The flows and templates that run `flow_id`, at any depth.
pub(crate) async fn flow_used_by(
    state: &AppState,
    flow_id: &FlowId,
) -> Result<Vec<FlowConsumerRef>, DaemonError> {
    let flows = list_valid_flow_configs(&state.db, &state.data_dir).await?;
    let entry = (compute_flow_use_counts(&flows).into_iter()).find(|e| &e.flow_id == flow_id);
    Ok(entry.map(|e| e.used_by).unwrap_or_default())
}

/// Archives the created flow `id`, or brings it back, in its file first and then in the index.
/// A flow others run is archived all the same; `used_by` names them.
pub(crate) async fn archive_flow(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<ArchiveFlowRequest>,
) -> Result<Json<ArchiveFlowResponse>, DaemonError> {
    let _write_guard = crate::definition_history::lock_definition_writes().await;
    let flow_id = FlowId::new(id);
    validate_safe_flow_id(&flow_id).map_err(|err| DaemonError::BadRequest(err.to_string()))?;
    let Some(mut graph) = state.db.get_flow(&flow_id).await? else {
        return Err(DaemonError::NotFound(format!("flow '{flow_id}' not found")));
    };
    let meta = graph.ui_meta.get_or_insert_with(Default::default);
    let archived_at_utc_ms =
        (req.archived).then(|| meta.archived_at_utc_ms.unwrap_or_else(now_utc_ms));
    if meta.archived_at_utc_ms != archived_at_utc_ms {
        meta.archived_at_utc_ms = archived_at_utc_ms;
        persist_flow_file_first(&state.db, &state.data_dir, &graph, None).await?;
    }
    let used_by = flow_used_by(&state, &flow_id).await?;
    Ok(Json(ArchiveFlowResponse {
        flow_id,
        archived_at_utc_ms,
        used_by,
    }))
}

/// `root` with every flow it runs, at any depth, as `build_flow_tree_bundle` writes it; the
/// flows are read as their exports are (created flows, else templates), a flow that a step pins
/// at the version it pins, one past the most a bundle holds so a bigger tree is refused. A
/// bundle holds one version of each flow: a tree that runs one flow at two versions is refused.
pub(crate) async fn flow_tree_bundle(
    state: &AppState,
    root: &FlowConfigFile,
) -> Result<FlowTreeBundle, DaemonError> {
    let runs = |flow: &FlowConfigFile| -> Vec<(FlowId, Option<NonZeroU32>)> {
        (flow.subflow_nodes.iter().flatten())
            .map(|step| (step.flow_id.clone(), step.pinned_version))
            .collect()
    };
    let (mut loaded, mut at, mut next) = (BTreeMap::new(), BTreeMap::new(), runs(root));
    while let Some((id, pin)) = next.pop() {
        if loaded.len() > MAX_BUNDLE_FLOWS || id == root.flow_id {
            continue;
        }
        if let Some(seen) = at.get(&id) {
            if *seen != pin {
                return Err(DaemonError::Unprocessable(format!(
                    "This tree runs the flow '{id}' at two versions ({} and {}): a bundle holds \
                     one version of each flow. Run it at one version everywhere, then export again.",
                    version_words(*seen),
                    version_words(pin)
                )));
            }
            continue;
        }
        at.insert(id.clone(), pin);
        if let Some(flow) = load_flow_at(&state.db, &state.data_dir, &(id.clone(), pin)).await? {
            next.extend(runs(&flow));
            loaded.insert(id, flow);
        }
    }
    build_flow_tree_bundle(root, &|id| loaded.get(id))
        .map_err(|whys| DaemonError::Unprocessable(whys.join("\n")))
}

/// "version 2", or "its latest version" for a step that pins none.
fn version_words(pin: Option<NonZeroU32>) -> String {
    pin.map_or_else(
        || "its latest version".to_owned(),
        |v| format!("version {v}"),
    )
}

/// The flow steps of `graph` that pin a flow of the bundle, pinned instead at the version its
/// import wrote (`written`).
fn pin_to_imported(graph: &mut FlowGraph, written: &BTreeMap<FlowId, NonZeroU32>) {
    for node in &mut graph.nodes {
        if let NodeKind::SubFlow {
            flow_id,
            pinned_version: pin @ Some(_),
            ..
        } = &mut node.kind
            && let Some(rev) = written.get(&*flow_id)
        {
            *pin = Some(*rev);
        }
    }
}

/// Each flow of `configs` that a step of another one pins, found at that pin: before the
/// import writes it, the version a step pins is the one the bundle carries.
fn bundled_at_pins(configs: &[FlowConfigFile]) -> Vec<(FlowAt, FlowConfigFile)> {
    let steps = configs
        .iter()
        .flat_map(|c| c.subflow_nodes.iter().flatten());
    (steps.filter(|step| step.pinned_version.is_some()))
        .filter_map(|step| {
            let child = configs.iter().find(|c| c.flow_id == step.flow_id)?;
            Some(((step.flow_id.clone(), step.pinned_version), child.clone()))
        })
        .collect()
}

/// Whether an imported JSON is a bundle rather than one flow file.
pub(crate) fn is_flow_bundle(raw: &Value) -> bool {
    raw.get("root_flow_id").is_some() || raw.get("flows").is_some()
}

/// The ids no flow of an import may take (created flows, their files, templates) and the
/// names of the created flows.
async fn taken_ids_and_names(
    state: &AppState,
) -> Result<(BTreeSet<FlowId>, BTreeSet<String>), DaemonError> {
    let created = state.db.list_flows().await?;
    let mut ids: BTreeSet<FlowId> = created.iter().map(|f| f.id.clone()).collect();
    let names = created.into_iter().map(|f| f.name).collect();
    let configs = list_valid_flow_configs(&state.db, &state.data_dir).await?;
    ids.extend(configs.into_iter().map(|f| f.flow_id));
    if let Ok(files) = std::fs::read_dir(state.data_dir.join(FLOWS_SUBDIR)) {
        let stems = files.flatten().filter_map(|f| {
            let path = f.path();
            Some(FlowId::new(path.file_stem()?.to_str()?))
        });
        ids.extend(stems);
    }
    Ok((ids, names))
}

/// A refusal of the flow at `at` of a bundle, saying which.
fn in_flow(at: usize, err: DaemonError) -> DaemonError {
    if let DaemonError::Unprocessable(why) = err {
        return DaemonError::Unprocessable(format!("flows[{at}]: {why}"));
    }
    err
}

/// Takes back a flow an import wrote: its file, its index row and its history.
async fn forget_flow(state: &AppState, flow_id: &FlowId) {
    let file = delete_flow_config_file_on_disk(&state.data_dir, flow_id).await;
    let row = state.db.delete_flow(flow_id).await.map(|_| ());
    let history = crate::definition_history::flow_history_dir(&state.data_dir, flow_id);
    if let Ok(dir) = history {
        let _ = tokio::fs::remove_dir_all(dir).await;
    }
    if file.is_err() || row.is_err() {
        tracing::warn!(flow = %flow_id, "could not take back a flow of a failed bundle import");
    }
}

/// `POST /api/flows/import` given a [`FlowTreeBundle`]: the bundle checked as a whole (no
/// credential, 422 naming the field; its order, size and depth), then each flow as one imported
/// alone is (structure, safe id, raw command nodes, agent refs, quarantine) under the id and
/// name it is written as, then the tree of each, before any file is written. The flows are
/// written children first, each file before its index row; a failed write takes back the ones
/// written before it.
pub(crate) async fn import_flow_bundle(
    state: &AppState,
    raw: Value,
) -> Result<Response, DaemonError> {
    ensure_no_secret(&raw)?;
    let (taken_ids, taken_names) = taken_ids_and_names(state).await?;
    let plan = plan_bundled_flow_import(&raw, &taken_ids, &taken_names)
        .map_err(|whys| DaemonError::Unprocessable(whys.join("\n")))?;
    let raw_flows = (raw.get("flows").and_then(Value::as_array)).map_or(&[][..], Vec::as_slice);
    let mut prepared = Vec::with_capacity(plan.flows.len());
    for (at, (planned, raw_flow)) in plan.flows.into_iter().zip(raw_flows).enumerate() {
        let mut raw_flow = raw_flow.clone();
        if let Some(obj) = raw_flow.as_object_mut() {
            obj.insert("flow_id".to_owned(), json!(planned.config.flow_id));
            obj.insert("name".to_owned(), json!(planned.config.name));
            if let Some(steps) = &planned.config.subflow_nodes {
                obj.insert("subflow_nodes".to_owned(), serde_json::to_value(steps)?);
            }
        }
        let (config, graph, quarantine) = (prepare_imported_flow(state, raw_flow, false).await)
            .map_err(|err| in_flow(at, err))?;
        let entry = flow_contracts::BundledFlowImportEntry {
            quarantine,
            ..planned.entry
        };
        prepared.push((config, graph, entry));
    }
    let configs: Vec<FlowConfigFile> = prepared.iter().map(|(c, ..)| c.clone()).collect();
    let pinned = bundled_at_pins(&configs);
    refuse_broken_flow_trees(&state.db, &state.data_dir, &configs, pinned).await?;

    // Children first: a step that pins a flow of the bundle pins the version its import wrote.
    let mut written: Vec<FlowId> = Vec::with_capacity(prepared.len());
    let mut revisions = BTreeMap::new();
    for (config, graph, _) in &mut prepared {
        pin_to_imported(graph, &revisions);
        let source = Some(FlowFileSource::of(config));
        let (db, dir) = (&state.db, &state.data_dir);
        match persist_flow_file_with_settings(db, dir, graph, None, source, None).await {
            Ok(rev) => {
                if let Some(rev) = NonZeroU32::new(rev) {
                    revisions.insert(graph.id.clone(), rev);
                }
            }
            Err(err) => {
                for id in &written {
                    forget_flow(state, id).await;
                }
                return Err(err);
            }
        }
        written.push(graph.id.clone());
    }
    let mut flows = Vec::with_capacity(prepared.len());
    let mut root = None;
    for (_, graph, entry) in prepared {
        root = Some(graph);
        flows.push(entry);
    }
    let flow =
        root.ok_or_else(|| DaemonError::Unprocessable("The bundle holds no flow.".into()))?;
    let body = BundledFlowImportResponse { flow, flows };
    Ok((StatusCode::CREATED, Json(body)).into_response())
}
