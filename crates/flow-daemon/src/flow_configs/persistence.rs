//! File-first persistence, settings preservation, index hashing, and disk-to-SQLite sync for
//! declarative flow config files.

use std::{
    collections::{HashMap, HashSet},
    num::NonZeroU32,
    path::Path,
};

use flow_contracts::{
    FLOW_FILE_SCHEMA_VERSION, FlowAppetitePolicy, FlowConfigFile, FlowConfigFileDocument,
    FlowEngineBackend, FlowGraph, FlowGraphUiMeta, FlowId, FlowSettings, YoloConfig,
};
use flow_engine::{TurnRoundFlowEngine, prepare_flow_export};

use crate::{
    db::DaemonDb,
    definitions::{
        atomic_write_file, collect_definition_sources, content_hash, definition_sort_key,
        ensure_flow_graph_cli_ids, ensure_no_secret, rollback_file, validate_definition_source,
        write_legacy_export_file,
    },
    error::DaemonError,
    stored_files::definition_file_body,
};

use super::{
    FLOWS_SUBDIR, flow_config_path, map_safe_id_err,
    templates::valid_flow_templates,
    validate_safe_flow_id,
    validation::{
        check_subflow_tree, json_flow_id, parse_valid_flow_config,
        parse_valid_flow_config_value_with_dir, refuse_first,
    },
};

/// The settings of a stored flow file (its current text, if any); None when it has none.
fn stored_flow_settings(stored_file: Option<&str>) -> Option<FlowSettings> {
    stored_file
        .and_then(|text| serde_json::from_str::<serde_json::Value>(text).ok())
        .and_then(|mut value| value.get_mut("settings").map(serde_json::Value::take))
        .and_then(|value| serde_json::from_value::<FlowSettings>(value).ok())
}

/// The appetite policy of a stored flow file (its current text, if any); None when it has none.
/// It travels with the file like its settings: the graph does not carry it.
fn stored_flow_appetite(stored_file: Option<&str>) -> Option<FlowAppetitePolicy> {
    stored_file
        .and_then(|text| serde_json::from_str::<serde_json::Value>(text).ok())
        .and_then(|mut value| value.get_mut("appetite").map(serde_json::Value::take))
        .and_then(|value| serde_json::from_value::<FlowAppetitePolicy>(value).ok())
}

/// The `definition_version` of a stored flow or agent file (its current text, if any); None when
/// it has none. A write whose config carries no version keeps this one.
pub(crate) fn stored_definition_version(stored_file: Option<&str>) -> Option<NonZeroU32> {
    stored_file
        .and_then(|text| serde_json::from_str::<serde_json::Value>(text).ok())
        .and_then(|mut value| {
            value
                .get_mut("definition_version")
                .map(serde_json::Value::take)
        })
        .and_then(|value| flow_contracts::deserialize_definition_version(value).ok())
        .flatten()
}

/// What a flow file carries that its graph does not: the settings beyond the YOLO part, the
/// appetite policy and the definition version. Taken from the file a flow is made from (import,
/// duplicate, template, restored version), or else from the stored file being written over.
pub(crate) struct FlowFileSource {
    pub(crate) settings: Option<FlowSettings>,
    pub(crate) appetite: Option<FlowAppetitePolicy>,
    pub(crate) definition_version: Option<NonZeroU32>,
}

impl FlowFileSource {
    /// The settings (whole), the appetite policy and the definition version of `config`.
    pub(crate) fn of(config: &FlowConfigFile) -> Self {
        Self {
            settings: Some(config.settings.clone().unwrap_or_default()),
            appetite: config.appetite,
            definition_version: config.definition_version,
        }
    }

    /// The settings, the appetite policy and the definition version of a stored flow file's text.
    pub(crate) fn stored(stored_file: Option<&str>) -> Self {
        Self {
            settings: stored_flow_settings(stored_file),
            appetite: stored_flow_appetite(stored_file),
            definition_version: stored_definition_version(stored_file),
        }
    }
}

/// Raise when what the `flows` index keeps of a flow file changes (`2`: the graph carries the
/// flow's default YOLO switches). It is mixed into the hash stored with each row, so a row indexed
/// before the change no longer matches its file and is brought up to date once at start.
const FLOW_INDEX_VERSION: &str = "flow-index-2";

/// The hash the `flows` index keeps for a flow file's text `body`.
pub(crate) fn flow_index_hash(body: &str) -> String {
    content_hash(&format!("{FLOW_INDEX_VERSION}\n{body}"))
}

/// [`flow_index_hash`] mixed with installed plugins' declared `agent_switches` signature so
/// legacy flow files indexed before a switch plugin was installed re-index and migrate on install.
fn flow_index_hash_for(data_dir: &Path, body: &str) -> String {
    let sig = crate::plugin_context::installed_plugin_switches_signature(data_dir);
    if sig.is_empty() {
        flow_index_hash(body)
    } else {
        content_hash(&format!("{FLOW_INDEX_VERSION}\n{body}\n#switches:{sig}"))
    }
}

/// Puts the YOLO switches of `settings` on `graph` (`FlowGraphUiMeta::default_yolo`), the way
/// compiling a flow file with those settings does.
fn set_graph_default_yolo(graph: &mut FlowGraph, settings: Option<&FlowSettings>) {
    let yolo = settings
        .map(|s| YoloConfig {
            auto_resolve_gates: s.auto_resolve_gates.clone(),
            auto_answer_questions: s.auto_answer_questions,
        })
        .filter(|yolo| *yolo != YoloConfig::default());
    match (&mut graph.ui_meta, yolo) {
        (Some(meta), yolo) => meta.default_yolo = yolo,
        (None, Some(yolo)) => {
            graph.ui_meta = Some(FlowGraphUiMeta {
                default_yolo: Some(yolo),
                unapproved_write_switch_node_ids: None,
                ..FlowGraphUiMeta::default()
            });
        }
        (None, None) => {}
    }
}

/// The flow file to write for `graph`. A graph carries only the YOLO part of the flow's
/// settings, so the other settings (rounds cap, delivery, commit author) come from `base`: the
/// stored file being written over, or the file a flow is imported or duplicated from. The YOLO
/// switches are the graph's. The appetite policy and the definition version come from the same
/// place as `base`.
fn flow_config_for_save(
    graph: &FlowGraph,
    source: FlowFileSource,
) -> Result<FlowConfigFile, DaemonError> {
    let mut config = TurnRoundFlowEngine.extract_config_file(graph, false)?;
    config.appetite = source.appetite;
    config.definition_version = source.definition_version;
    if let Some(base) = source.settings {
        let from_graph = config.settings.take().unwrap_or_default();
        let merged = FlowSettings {
            auto_resolve_gates: from_graph.auto_resolve_gates,
            auto_answer_questions: from_graph.auto_answer_questions,
            ..base
        };
        config.settings = (merged != FlowSettings::default()).then_some(merged);
    }
    Ok(config)
}

/// The flow file a builder draft saves for `graph`. Settings the draft writes (`written`) are
/// taken as written: its graph carries the same YOLO part. A draft without settings keeps the
/// stored file's settings (`stored_file`) whole, YOLO included, and `graph` gets that YOLO part.
/// The appetite policy and the definition version likewise: the draft's (`written_appetite`,
/// `written_version`), or else the stored file's.
fn builder_flow_config_for_save(
    graph: &mut FlowGraph,
    written: Option<FlowSettings>,
    written_appetite: Option<FlowAppetitePolicy>,
    written_version: Option<NonZeroU32>,
    stored_file: Option<&str>,
) -> Result<FlowConfigFile, DaemonError> {
    let settings = if let Some(written) = written {
        written
    } else {
        let kept = stored_flow_settings(stored_file).unwrap_or_default();
        set_graph_default_yolo(graph, Some(&kept));
        kept
    };
    let source = FlowFileSource {
        settings: Some(settings),
        appetite: written_appetite.or_else(|| stored_flow_appetite(stored_file)),
        definition_version: written_version.or_else(|| stored_definition_version(stored_file)),
    };
    flow_config_for_save(graph, source)
}

/// [`builder_flow_config_for_save`] and the text to write over the stored file `stored_file`
/// (see [`flow_file_body`]).
pub(crate) fn builder_flow_file_for_save(
    graph: &mut FlowGraph,
    written: Option<FlowSettings>,
    written_appetite: Option<FlowAppetitePolicy>,
    written_version: Option<NonZeroU32>,
    stored_file: Option<&str>,
) -> Result<(FlowConfigFile, String), DaemonError> {
    let config = builder_flow_config_for_save(
        graph,
        written,
        written_appetite,
        written_version,
        stored_file,
    )?;
    let body = flow_file_body(&config, stored_file)?;
    Ok((config, body))
}

/// The text to write for `config` over the stored flow file (`stored`: its text, when there is
/// one); every write over a user's flow file goes through here (see
/// [`definition_file_body`]): a newer file is refused, the keys this writer does not own are kept.
pub(super) fn flow_file_body(
    config: &FlowConfigFile,
    stored: Option<&str>,
) -> Result<String, DaemonError> {
    definition_file_body(
        config,
        stored,
        &format!("flow '{}'", config.flow_id),
        FLOW_FILE_SCHEMA_VERSION,
    )
}

/// `stored` is the text of the file being written over (see [`flow_file_body`]).
fn build_flow_config(
    graph: &FlowGraph,
    source: FlowFileSource,
    stored: Option<&str>,
) -> Result<(FlowConfigFile, String), DaemonError> {
    let _ = validate_safe_flow_id(&graph.id).map_err(map_safe_id_err)?;
    ensure_no_secret(graph)?;
    ensure_flow_graph_cli_ids(graph)?;
    let config = flow_config_for_save(graph, source)?;
    let body = flow_file_body(&config, stored)?;
    Ok((config, body))
}

fn render_flow_config_json(graph: &FlowGraph) -> Result<String, DaemonError> {
    let source = FlowFileSource {
        settings: None,
        appetite: None,
        definition_version: None,
    };
    Ok(build_flow_config(graph, source, None)?.1)
}

/// Writes `{data_dir}/flows/{flow_id}.json` first, upserts the SQLite index row (rolling back on
/// DB failure), and records an immutable version in `{data_dir}/flows/.history/{flow_id}/`.
/// The settings and the appetite policy the graph does not carry stay as the stored file has them.
pub async fn persist_flow_file_first(
    db: &DaemonDb,
    data_dir: &Path,
    graph: &FlowGraph,
    restored_from: Option<u32>,
) -> Result<u32, DaemonError> {
    persist_flow_file_with_settings(db, data_dir, graph, restored_from, None, None).await
}

/// [`persist_flow_file_first`] for a flow made from another file (import, duplicate, template,
/// restored version): the settings and the appetite policy the graph does not carry come from
/// `source` instead of the stored file.
pub(crate) async fn persist_flow_file_with_settings(
    db: &DaemonDb,
    data_dir: &Path,
    graph: &FlowGraph,
    restored_from: Option<u32>,
    source: Option<FlowFileSource>,
    origin: Option<flow_contracts::VersionOrigin>,
) -> Result<u32, DaemonError> {
    let path = flow_config_path(data_dir, &graph.id);
    let previous = tokio::fs::read_to_string(&path).await.ok();
    let history = crate::definition_history::flow_history_dir(data_dir, &graph.id);
    // A flow changed for the first time (shipped, or from a plugin) keeps how it was as its
    // original version: its graph, with what its stored file carries beyond the graph.
    let original = if crate::definition_history::history_is_empty(&history) {
        db.get_flow(&graph.id).await?.map(|old| {
            flow_config_for_save(&old, FlowFileSource::stored(previous.as_deref()))
                .map_err(|err| serde::ser::Error::custom(err.to_string()))
                .and_then(|config| serde_json::to_value(&config))
        })
    } else {
        None
    };
    let mut source = source.unwrap_or_else(|| FlowFileSource::stored(previous.as_deref()));
    // A restore writes the restored version's own definition version, none included. Otherwise a
    // source without one keeps the stored file's (none included), and only a first copy of a
    // shipped flow takes the shipped one.
    if restored_from.is_none() {
        source.definition_version = crate::definition_updates::version_to_write(
            crate::definition_updates::ShippedKind::FlowTemplates,
            graph.id.as_str(),
            source.definition_version,
            previous.as_deref(),
            None,
        );
    }
    let (config, body) = build_flow_config(graph, source, previous.as_deref())?;
    refuse_first(check_subflow_tree(db, data_dir, &config).await?)?;
    let hash = flow_index_hash_for(data_dir, &body);
    atomic_write_file(&path, &body).await?;
    if let Err(err) = db.upsert_flow_with_hash(graph, &hash).await {
        rollback_file(&path, previous.as_deref()).await;
        return Err(err);
    }
    if let Some(original) = original {
        crate::definition_history::record_original(&history, original).await;
    }
    let rev = crate::definition_history::record_version_with_origin(
        history,
        serde_json::to_value(&config),
        restored_from,
        None,
        origin,
    )
    .await;
    Ok(rev)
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

pub(super) fn sanitize_flow_document(
    flow_id: FlowId,
    is_template: bool,
    file_path: String,
    config: &FlowConfigFile,
) -> Result<FlowConfigFileDocument, DaemonError> {
    let (sanitized, warnings) = prepare_flow_export(config);
    let raw_json = format!("{}\n", serde_json::to_string_pretty(&sanitized)?);
    Ok(FlowConfigFileDocument {
        flow_id,
        is_template,
        engine_class: sanitized.engine_class.clone(),
        file_path,
        config: sanitized,
        raw_json,
        secret_warnings: Some(warnings),
        source_plugin_id: None,
        update_available_version: None,
    })
}

/// Loads the [`FlowConfigFileDocument`] for a persisted created flow, rendering in memory
/// without writing to disk when `{data_dir}/flows/{id}.json` is absent.
pub async fn load_flow_config_document(
    data_dir: &Path,
    graph: &FlowGraph,
) -> Result<FlowConfigFileDocument, DaemonError> {
    let safe_id = validate_safe_flow_id(&graph.id)
        .map_err(map_safe_id_err)?
        .to_owned();
    let path = flow_config_path(data_dir, &graph.id);

    let config: FlowConfigFile = match tokio::fs::read_to_string(&path).await {
        Ok(text) => serde_json::from_str(&text)?,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            TurnRoundFlowEngine.extract_config_file(graph, false)?
        }
        Err(err) => return Err(DaemonError::Io(err)),
    };

    sanitize_flow_document(
        graph.id.clone(),
        false,
        format!("{FLOWS_SUBDIR}/{safe_id}.json"),
        &config,
    )
}

/// Rebuilds the SQLite `flows` index from `{data_dir}/flows/*.json` on startup: upserts rows whose
/// file content hash changed, skips invalid files with one warning (keeping any previous row), and
/// deletes rows whose `content_hash` is non-null when their file was removed (skipping prune when
/// `{data_dir}/flows` cannot be read).
///
/// Pre-upgrade rows (`content_hash IS NULL`) follow D-060 ("the row wins once"): never pruned and
/// never rebuilt from disk, exported once to `{data_dir}/flows/{id}.json` (renaming any differing
/// existing file to `.{id}.json.pre-upgrade`) and hash-stamped.
///
/// Known limit when a flow row is rebuilt from an edited file: because [`FlowConfigFile`] does not
/// hold custom node port specs or the active round yet, custom port specs reset to their defaults
/// and `active_round_id` is set to the last round.
pub async fn sync_disk_flows_into_db(db: &DaemonDb, data_dir: &Path) -> Result<(), DaemonError> {
    let existing = db.list_flow_hashes().await?;
    let (sources, can_prune) =
        collect_definition_sources(Vec::new(), Some(&data_dir.join(FLOWS_SUBDIR)));

    if can_prune {
        for (id, hash_opt) in &existing {
            if hash_opt.is_some() && !sources.contains_key(id) {
                let _ = db.delete_flow(&FlowId::new(id.clone())).await?;
            }
        }
    }

    let mut skip_rebuild: HashSet<String> = HashSet::new();
    for (id, hash_opt) in &existing {
        if hash_opt.is_none() {
            skip_rebuild.insert(id.clone());
            if !can_prune {
                continue;
            }
            let flow_id = FlowId::new(id.clone());
            if let Some(graph) = db.get_flow(&flow_id).await? {
                let export_res = match render_flow_config_json(&graph) {
                    Ok(body) => {
                        write_legacy_export_file(&flow_config_path(data_dir, &flow_id), &body)
                            .await
                            .map(|_| flow_index_hash(&body))
                            .map_err(DaemonError::Io)
                    }
                    Err(err) => Err(err),
                };
                match export_res {
                    Ok(hash) => db.set_flow_content_hash(&flow_id, &hash).await?,
                    Err(err) => {
                        tracing::warn!(flow_id = %flow_id, error = %err, "leaving legacy flow row unexported");
                    }
                }
            }
        }
    }

    let switch_sig = crate::plugin_context::installed_plugin_switches_signature(data_dir);
    for (stem, source_opt) in sources {
        if skip_rebuild.contains(&stem) {
            continue;
        }
        let Some((label, raw_json)) = source_opt else {
            continue;
        };
        let hash = if switch_sig.is_empty() {
            flow_index_hash(&raw_json)
        } else {
            content_hash(&format!(
                "{FLOW_INDEX_VERSION}\n{raw_json}\n#switches:{switch_sig}"
            ))
        };
        let stored_hash = existing.get(&stem).and_then(Option::as_deref);
        if stored_hash == Some(hash.as_str()) {
            continue;
        }
        // A row indexed from this very text before the index version changed (with no switch
        // migration pending): the row is still the richer graph (custom ports, active round), so
        // only the default YOLO switches the older index left off are added, from the file's
        // settings.
        if switch_sig.is_empty() && stored_hash == Some(content_hash(&raw_json).as_str()) {
            let flow_id = FlowId::new(stem.clone());
            if let Some(mut graph) = db.get_flow(&flow_id).await? {
                set_graph_default_yolo(&mut graph, stored_flow_settings(Some(&raw_json)).as_ref());
                let _ = db.upsert_flow_with_hash(&graph, &hash).await?;
                continue;
            }
        }
        if let Some(graph) = validate_definition_source(
            &stem,
            &label,
            &raw_json,
            json_flow_id,
            |raw_val: serde_json::Value| {
                parse_valid_flow_config_value_with_dir(Some(data_dir), raw_val, Some(false))
                    .map(|(_, g)| g)
            },
        ) {
            let _ = db.upsert_flow_with_hash(&graph, &hash).await?;
        }
    }

    Ok(())
}

/// Lists all structurally and semantically valid [`FlowConfigFile`] definitions from seeded
/// `{data_dir}/flow-templates/*.json` and the SQLite created-flows index without writing to disk.
pub async fn list_valid_flow_configs(
    db: &DaemonDb,
    data_dir: &Path,
) -> Result<Vec<FlowConfigFile>, DaemonError> {
    let mut by_id: HashMap<String, FlowConfigFile> = HashMap::new();
    for (cfg, _, _) in valid_flow_templates(data_dir).await? {
        by_id.insert(cfg.flow_id.as_str().to_owned(), cfg);
    }
    for summary in db.list_flows().await? {
        if let Some(graph) = db.get_flow(&summary.id).await?
            && let Ok(extracted) = TurnRoundFlowEngine.extract_config_file(&graph, false)
            && let Ok((cfg, _)) = parse_valid_flow_config(extracted)
        {
            by_id.insert(cfg.flow_id.as_str().to_owned(), cfg);
        }
    }

    let mut configs: Vec<FlowConfigFile> = by_id.into_values().collect();
    configs.sort_by(|a, b| {
        definition_sort_key(a.sort_index, a.flow_id.as_str())
            .cmp(&definition_sort_key(b.sort_index, b.flow_id.as_str()))
    });
    Ok(configs)
}

#[cfg(test)]
mod tests {
    use crate::agent_configs::preconfigured_flow_graph_templates;

    use super::*;

    #[test]
    fn builder_save_keeps_future_keys_drops_cleared_ones_and_refuses_newer_files()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut graph =
            (preconfigured_flow_graph_templates().into_iter().next()).ok_or("no template")?;
        let (config, body) = builder_flow_file_for_save(&mut graph, None, None, None, None)?;
        let mut stored: serde_json::Value = serde_json::from_str(&body)?;
        let future = serde_json::json!({ "nested": [1, "two"] });
        stored["future_key"] = future.clone();
        // A field the stored file has and the new content clears (an optional key left out).
        let (cleared, old) = [
            ("template_badge", serde_json::json!("b")),
            ("prerequisites", serde_json::json!(["x"])),
            ("sort_index", serde_json::json!(3)),
            ("routers", serde_json::json!([])),
            ("code_nodes", serde_json::json!([])),
            ("talk_lines", serde_json::json!([])),
            ("settings", serde_json::json!({ "max_rounds": 3 })),
        ]
        .into_iter()
        .find(|(key, _)| stored.get(*key).is_none())
        .ok_or_else(|| format!("no optional key left out: {stored}"))?;
        stored[cleared] = old;
        stored["description"] = serde_json::json!("old");
        for written in [None, Some(FlowSettings::default())] {
            let (_, saved) = builder_flow_file_for_save(
                &mut graph.clone(),
                written,
                None,
                None,
                Some(&stored.to_string()),
            )?;
            let saved: serde_json::Value = serde_json::from_str(&saved)?;
            assert_eq!(saved.get("future_key"), Some(&future));
            assert_eq!(saved.get(cleared), None);
            assert_eq!(saved["description"], serde_json::json!(config.description));
        }
        // A secret put into a kept key by hand is refused, never written back by the app.
        let mut with_secret = stored.clone();
        with_secret["future_key"] =
            serde_json::json!({ "token": format!("sk-{}", "a1B2c3D4e5F6g7H8i9J0k1L2m3N4o5P6") });
        let leaked = builder_flow_file_for_save(
            &mut graph.clone(),
            None,
            None,
            None,
            Some(&with_secret.to_string()),
        );
        assert!(
            leaked.is_err(),
            "a kept secret was written back: {leaked:?}"
        );
        stored["schema_version"] = serde_json::json!(2);
        let refused =
            builder_flow_file_for_save(&mut graph, None, None, None, Some(&stored.to_string()));
        assert!(matches!(refused, Err(DaemonError::NewerStore(_))));
        Ok(())
    }

    /// A builder save takes the draft's settings as written, and a draft without settings keeps
    /// the stored file's settings whole, YOLO included (on the file and on the graph).
    #[test]
    fn builder_save_takes_written_settings_or_keeps_the_stored_ones_whole()
    -> Result<(), Box<dyn std::error::Error>> {
        let file = |settings: serde_json::Value| -> Result<FlowConfigFile, serde_json::Error> {
            serde_json::from_value(serde_json::json!({
                "schema_version": 1, "flow_id": "flw_b", "name": "B", "description": "",
                "is_template": false, "engine_class": "TurnRoundFlowEngine",
                "start_node": {"node_id": "node_start", "label": "Start", "position": {"x": 0.0, "y": 0.0}},
                "end_node": {"node_id": "node_end", "label": "End", "position": {"x": 600.0, "y": 0.0}},
                "turns": [{"id": "turn_exec", "order_index": 1, "title": "Execute", "description": ""}],
                "inputs": [], "loops": [], "connections": [],
                "agents": [{"node_id": "node_worker", "label": "Worker", "agent_id": "agt_cli_claude",
                    "turn_id": "turn_exec", "position": {"x": 300.0, "y": 0.0}}],
                "settings": settings
            }))
        };
        let stored: FlowSettings = serde_json::from_value(serde_json::json!({
            "auto_resolve_gates": ["approve_card"], "auto_answer_questions": true,
            "max_rounds": 3, "delivery_policy": "Manual", "commit_author_mode": "UseGitConfig"
        }))?;
        let stored_text = serde_json::to_string(&file(serde_json::to_value(&stored)?)?)?;
        let written: FlowSettings = serde_json::from_value(serde_json::json!({
            "auto_resolve_gates": ["approve_output"], "max_rounds": 7
        }))?;

        let draft = file(serde_json::to_value(&written)?)?;
        let mut graph = TurnRoundFlowEngine.compile_config_to_graph(&draft)?;
        let saved = builder_flow_config_for_save(
            &mut graph,
            draft.settings,
            None,
            None,
            Some(&stored_text),
        )?;
        assert_eq!(saved.settings, Some(written));

        let mut draft = file(serde_json::Value::Null)?;
        draft.settings = None;
        let mut graph = TurnRoundFlowEngine.compile_config_to_graph(&draft)?;
        let saved = builder_flow_config_for_save(&mut graph, None, None, None, Some(&stored_text))?;
        assert_eq!(saved.settings, Some(stored));
        let yolo = graph.ui_meta.clone().and_then(|m| m.default_yolo);
        assert_eq!(
            yolo.and_then(|y| y.auto_resolve_gates),
            Some(vec![flow_contracts::GateKind::ApproveCard])
        );

        // The appetite policy likewise: the draft's when it has one, else the stored file's.
        let kept = FlowAppetitePolicy {
            large_minutes: 480,
            ..FlowAppetitePolicy::default()
        };
        let mut with_policy = file(serde_json::Value::Null)?;
        with_policy.appetite = Some(kept);
        let stored_text = serde_json::to_string(&with_policy)?;
        let saved = builder_flow_config_for_save(&mut graph, None, None, None, Some(&stored_text))?;
        assert_eq!(saved.appetite, Some(kept));
        let drafted = FlowAppetitePolicy {
            overflow_ratio: 2.0,
            ..kept
        };
        let saved = builder_flow_config_for_save(
            &mut graph,
            None,
            Some(drafted),
            None,
            Some(&stored_text),
        )?;
        assert_eq!(saved.appetite, Some(drafted));

        // The definition version likewise.
        let (v2, v3) = (NonZeroU32::new(2), NonZeroU32::new(3));
        with_policy.definition_version = v2;
        let stored_text = serde_json::to_string(&with_policy)?;
        let saved = builder_flow_config_for_save(&mut graph, None, None, None, Some(&stored_text))?;
        assert_eq!(saved.definition_version, v2);
        let saved = builder_flow_config_for_save(&mut graph, None, None, v3, Some(&stored_text))?;
        assert_eq!(saved.definition_version, v3);
        Ok(())
    }
}
