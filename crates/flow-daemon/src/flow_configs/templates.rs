//! Flow template seeding, `.seeded` marker reconciliation, read-only listing, duplication, and
//! on-disk deletion.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::Path,
};

use flow_contracts::{
    FlowConfigFile, FlowConfigFileDocument, FlowEngineBackend, FlowGraph, FlowId,
    FlowTemplateListEntry, PluginId, generate_prefixed_ulid,
};
use flow_engine::TurnRoundFlowEngine;

use crate::{
    agent_configs::preconfigured_flow_template_configs_from,
    definitions::{
        atomic_write_file, collect_definition_sources, content_hash, definition_sort_key,
        ensure_flow_config_cli_ids, ensure_no_secret, json_stem, load_flow_definition_entries_from,
        validate_definition_source,
    },
    error::DaemonError,
    plugin_definitions,
};

use super::{
    FLOW_TEMPLATES_SEEDED_MARKER, FLOW_TEMPLATES_SUBDIR, flow_template_config_path,
    map_safe_id_err,
    persistence::sanitize_flow_document,
    validate_safe_flow_id,
    validation::{
        detect_raw_command_nodes_in_json, json_flow_id, parse_valid_flow_config_value_with_dir,
    },
};

const FLOW_TEMPLATES_SEEDED_V2_HEADER: &str = "seeded-v2";
const FLOW_TEMPLATES_SEEDED_V3_HEADER: &str = "seeded-v3";
const FLOW_TEMPLATES_LAYOUT_V5_MARKER: &str = ".layout-v5";

pub(crate) fn parse_seeded_marker(contents: &str) -> Option<HashMap<String, Option<String>>> {
    let mut lines = contents.lines().map(str::trim).filter(|l| !l.is_empty());
    match lines.next()? {
        FLOW_TEMPLATES_SEEDED_V2_HEADER => Some(lines.map(|id| (id.to_owned(), None)).collect()),
        FLOW_TEMPLATES_SEEDED_V3_HEADER => Some(
            lines
                .map(|line| match line.split_once('\t') {
                    Some((id, hash)) => {
                        (id.to_owned(), (!hash.is_empty()).then(|| hash.to_owned()))
                    }
                    None => (line.to_owned(), None),
                })
                .collect(),
        ),
        _ => None,
    }
}

pub(crate) fn format_seeded_marker(seeded: &HashMap<String, Option<String>>) -> String {
    let mut sorted: Vec<(&str, Option<&str>)> = seeded
        .iter()
        .map(|(id, hash)| (id.as_str(), hash.as_deref()))
        .collect();
    sorted.sort_unstable_by_key(|(id, _)| *id);
    let mut out = String::from(FLOW_TEMPLATES_SEEDED_V3_HEADER);
    out.push('\n');
    for (id, hash_opt) in sorted {
        out.push_str(id);
        if let Some(hash) = hash_opt {
            out.push('\t');
            out.push_str(hash);
        }
        out.push('\n');
    }
    out
}

/// The text the seeding writes for the shipped template `config` (its hash is the one `.seeded`
/// keeps for an unedited copy). Split out of [`ensure_flow_templates_seeded_from`].
pub(crate) fn seeded_template_body(config: &FlowConfigFile) -> Result<String, serde_json::Error> {
    Ok(format!("{}\n", serde_json::to_string_pretty(config)?))
}

/// The one rule that tells an unedited copy of a shipped template: the hash of its parsed
/// config as the seeding writes it ([`seeded_template_body`]), so any serialisation of the same
/// config (key order, spacing, as a re-import writes it) has the hash `.seeded` keeps. `None`
/// for a text that is not a flow config (an edited copy).
pub(crate) fn template_content_hash(text: &str) -> Option<String> {
    let config: FlowConfigFile = serde_json::from_str(text).ok()?;
    seeded_template_body(&config)
        .ok()
        .map(|body| content_hash(&body))
}

/// Reconciles `{data_dir}/flow-templates/*.json` from `custom_definitions_root` (or the resolved
/// definitions root / build-time embedded fallback). Records `(flow_id, seeded_hash)` in `.seeded`
/// so user-deleted or user-edited templates win, while updated or newly added shipped templates in
/// `definitions/flows/` take effect automatically at the next start.
///
/// Known limit of installs from before `seeded-v3` (where `.seeded` entries had no hash): an older
/// seeded copy on disk that differs from the current shipped version cannot be distinguished from a
/// user edit once `.layout-v5` is present, so that copy is kept. Deleting only the `.json` copy
/// keeps it deleted (because its id remains in `.seeded`); removing both the `.json` copy and its
/// entry in `.seeded` (or `.seeded` itself) restores the shipped template at the next start.
pub async fn ensure_flow_templates_seeded_from(
    data_dir: &Path,
    custom_definitions_root: Option<&Path>,
) -> Result<(), DaemonError> {
    let templates_dir = data_dir.join(FLOW_TEMPLATES_SUBDIR);
    let marker_path = templates_dir.join(FLOW_TEMPLATES_SEEDED_MARKER);
    let layout_v5_path = templates_dir.join(FLOW_TEMPLATES_LAYOUT_V5_MARKER);
    let shipped_stems: HashSet<String> = load_flow_definition_entries_from(custom_definitions_root)
        .into_iter()
        .filter_map(|(name, _)| {
            Path::new(&name)
                .file_stem()
                .and_then(|s| s.to_str())
                .map(str::to_owned)
        })
        .collect();
    let templates = preconfigured_flow_template_configs_from(custom_definitions_root);
    let first_seed = !marker_path.exists();
    let layout_v5_exists = layout_v5_path.exists();

    tokio::fs::create_dir_all(&templates_dir).await?;
    let (mut seeded, mut marker_dirty) = if first_seed {
        (HashMap::with_capacity(templates.len()), true)
    } else {
        let raw_marker = tokio::fs::read_to_string(&marker_path)
            .await
            .unwrap_or_default();
        match parse_seeded_marker(&raw_marker) {
            Some(map) => (
                map,
                !raw_marker.starts_with(FLOW_TEMPLATES_SEEDED_V3_HEADER),
            ),
            None => (HashMap::new(), true),
        }
    };

    let known_seeded: Vec<(String, Option<String>)> =
        seeded.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    for (id, last_hash_opt) in known_seeded {
        if !shipped_stems.contains(&id) {
            let path = flow_template_config_path(data_dir, &FlowId::new(id.clone()));
            if let Some(last_hash) = last_hash_opt {
                if let Ok(disk_text) = tokio::fs::read_to_string(&path).await
                    && template_content_hash(&disk_text) == Some(last_hash)
                {
                    let _ = tokio::fs::remove_file(&path).await;
                    seeded.remove(&id);
                    marker_dirty = true;
                }
            } else if !path.exists() {
                seeded.remove(&id);
                marker_dirty = true;
            }
        }
    }

    for (config, _graph) in &templates {
        let id_str = config.flow_id.as_str();
        let path = flow_template_config_path(data_dir, &config.flow_id);
        let body = seeded_template_body(config)?;
        let shipped_hash = template_content_hash(&body).unwrap_or_else(|| content_hash(&body));

        match seeded.get(id_str).cloned() {
            None => {
                let recorded_hash = if path.exists() {
                    None
                } else {
                    atomic_write_file(&path, &body).await?;
                    Some(shipped_hash)
                };
                seeded.insert(id_str.to_owned(), recorded_hash);
                marker_dirty = true;
            }
            Some(last_seeded_hash) if path.exists() => {
                if !first_seed && !layout_v5_exists {
                    atomic_write_file(&path, &body).await?;
                    seeded.insert(id_str.to_owned(), Some(shipped_hash));
                    marker_dirty = true;
                } else if let Ok(disk_text) = tokio::fs::read_to_string(&path).await {
                    let disk_hash = template_content_hash(&disk_text);
                    if disk_hash.is_some()
                        && last_seeded_hash == disk_hash
                        && disk_hash.as_ref() != Some(&shipped_hash)
                    {
                        atomic_write_file(&path, &body).await?;
                        seeded.insert(id_str.to_owned(), Some(shipped_hash));
                        marker_dirty = true;
                    } else if last_seeded_hash.is_none()
                        && disk_hash.as_ref() == Some(&shipped_hash)
                    {
                        seeded.insert(id_str.to_owned(), Some(shipped_hash));
                        marker_dirty = true;
                    }
                }
            }
            Some(_) => {}
        }
    }

    if first_seed || !layout_v5_exists {
        atomic_write_file(&layout_v5_path, "layout-v5\n").await?;
    }
    if marker_dirty {
        atomic_write_file(&marker_path, &format_seeded_marker(&seeded)).await?;
    }

    Ok(())
}

/// Seeds `{data_dir}/flow-templates/*.json` once when `.seeded` is absent, and migrates
/// existing template files once when `.layout-v4` is absent without restoring deleted templates.
pub async fn ensure_flow_templates_seeded(data_dir: &Path) -> Result<(), DaemonError> {
    ensure_flow_templates_seeded_from(data_dir, None).await
}

/// Reads and compiles all `{data_dir}/flow-templates/*.json` files via [`TurnRoundFlowEngine`],
/// seeding from `custom_definitions_root` if provided, ordered by optional `sort_index` then
/// ascending `flow_id`.
pub async fn list_flow_template_graphs_from(
    data_dir: &Path,
    custom_definitions_root: Option<&Path>,
) -> Result<Vec<FlowGraph>, DaemonError> {
    ensure_flow_templates_seeded_from(data_dir, custom_definitions_root).await?;
    list_flow_template_graphs(data_dir).await
}

/// Reads and compiles all `{data_dir}/flow-templates/*.json` files on disk via
/// [`TurnRoundFlowEngine`], sorted deterministically without writing to disk.
pub async fn list_flow_template_graphs(data_dir: &Path) -> Result<Vec<FlowGraph>, DaemonError> {
    let entries = list_flow_template_entries(data_dir).await?;
    Ok(entries.into_iter().map(|e| e.graph).collect())
}

/// [`list_flow_template_graphs`], each with the plugin a contributed template comes from.
pub async fn list_flow_template_entries(
    data_dir: &Path,
) -> Result<Vec<FlowTemplateListEntry>, DaemonError> {
    let mut graphs: Vec<(Option<u32>, FlowTemplateListEntry)> = valid_flow_templates(data_dir)
        .await?
        .into_iter()
        .map(|(cfg, graph, source_plugin_id)| {
            let entry = FlowTemplateListEntry {
                graph,
                source_plugin_id,
            };
            (cfg.sort_index, entry)
        })
        .collect();

    graphs.sort_by(|(sort_a, a), (sort_b, b)| {
        definition_sort_key(*sort_a, a.graph.id.as_str())
            .cmp(&definition_sort_key(*sort_b, b.graph.id.as_str()))
    });
    Ok(graphs.into_iter().map(|(_, entry)| entry).collect())
}

/// The flow template sources: the templates plugins on at app level contribute, then the
/// `{data_dir}/flow-templates/*.json` files on top (a file wins by id), keyed by id.
fn flow_template_sources(data_dir: &Path) -> BTreeMap<String, Option<(String, String)>> {
    let contributed = plugin_definitions::layer(data_dir, plugin_definitions::DefKind::Flows);
    collect_definition_sources(contributed, Some(&data_dir.join(FLOW_TEMPLATES_SUBDIR))).0
}

/// Every valid flow template of [`flow_template_sources`] (a file whose name is not its id, or
/// that does not validate, is skipped with a warning), with the plugin a contributed one comes
/// from (`None` for a user file, which wins by id).
/// The packages and files are read off the async workers.
pub(super) async fn valid_flow_templates(
    data_dir: &Path,
) -> Result<Vec<(FlowConfigFile, FlowGraph, Option<PluginId>)>, DaemonError> {
    let data_dir = data_dir.to_path_buf();
    let read = tokio::task::spawn_blocking(move || {
        let sources = flow_template_sources(&data_dir).into_iter();
        let valid = sources.filter_map(|(stem, source)| {
            let (label, raw) = source?;
            let (cfg, graph) =
                validate_definition_source(&stem, &label, &raw, json_flow_id, |v| {
                    parse_valid_flow_config_value_with_dir(Some(&data_dir), v, None)
                })?;
            Some((cfg, graph, plugin_definitions::source_plugin_id(&label)))
        });
        valid.collect()
    });
    read.await.map_err(|e| DaemonError::Internal(e.to_string()))
}

/// The text of template `id` and the path it shows: its `{data_dir}/flow-templates` file, else
/// the template a plugin on at app level contributes.
pub(super) async fn read_flow_template(
    data_dir: &Path,
    id: &FlowId,
) -> Result<(String, String), DaemonError> {
    let safe_id = validate_safe_flow_id(id)
        .map_err(map_safe_id_err)?
        .to_owned();
    match tokio::fs::read_to_string(flow_template_config_path(data_dir, id)).await {
        Ok(text) => Ok((format!("{FLOW_TEMPLATES_SUBDIR}/{safe_id}.json"), text)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            let dir = data_dir.to_path_buf();
            let kind = plugin_definitions::DefKind::Flows;
            let read = tokio::task::spawn_blocking(move || plugin_definitions::layer(&dir, kind));
            let contributed = read
                .await
                .map_err(|e| DaemonError::Internal(e.to_string()))?;
            (contributed.into_iter())
                .find(|(label, _)| json_stem(label) == Some(safe_id.as_str()))
                .ok_or_else(|| DaemonError::NotFound(format!("flow template '{id}' not found")))
        }
        Err(err) => Err(DaemonError::Io(err)),
    }
}

/// Loads the [`FlowConfigFileDocument`] for a template under `{data_dir}/flow-templates/{id}.json`
/// directly from disk without writing.
pub async fn load_flow_template_config_document(
    data_dir: &Path,
    template_id: &FlowId,
) -> Result<FlowConfigFileDocument, DaemonError> {
    let (file_path, raw_json) = read_flow_template(data_dir, template_id).await?;
    let config: FlowConfigFile = serde_json::from_str(&raw_json)?;
    let source_plugin_id = plugin_definitions::source_plugin_id(&file_path);
    // A template a plugin contributes follows that plugin, not the shipped definitions.
    let update_available_version = source_plugin_id.is_none().then(|| {
        let kind = crate::definition_updates::ShippedKind::FlowTemplates;
        crate::definition_updates::offered_version(
            kind,
            template_id.as_str(),
            config.definition_version,
        )
    });
    let doc = sanitize_flow_document(template_id.clone(), true, file_path, &config)?;
    Ok(FlowConfigFileDocument {
        source_plugin_id,
        update_available_version: update_available_version.flatten(),
        ..doc
    })
}

/// Duplicates `{data_dir}/flow-templates/{id}.json` to `{data_dir}/flow-templates/{copy_id}.json`
/// and returns the compiled [`FlowGraph`].
pub async fn duplicate_flow_template_on_disk(
    data_dir: &Path,
    template_id: &FlowId,
) -> Result<FlowGraph, DaemonError> {
    ensure_flow_templates_seeded(data_dir).await?;
    let (_, raw_json) = read_flow_template(data_dir, template_id).await?;
    let raw_val: serde_json::Value = serde_json::from_str(&raw_json)?;
    let raw_errors = detect_raw_command_nodes_in_json(&raw_val);
    if !raw_errors.is_empty() {
        return Err(DaemonError::Validation(raw_errors));
    }
    let mut config: FlowConfigFile = serde_json::from_value(raw_val)?;
    ensure_no_secret(&config)?;
    ensure_flow_config_cli_ids(&config)?;
    let copy_id = FlowId::new(generate_prefixed_ulid("tpl"));
    config.flow_id = copy_id.clone();
    config.name = format!("{} Copy", config.name);
    config.is_template = true;

    let compiled = TurnRoundFlowEngine.compile_config_to_graph(&config)?;
    let dest_path = flow_template_config_path(data_dir, &copy_id);
    let pretty = serde_json::to_string_pretty(&config)?;
    atomic_write_file(&dest_path, &format!("{pretty}\n")).await?;

    Ok(compiled)
}

/// Deletes `{data_dir}/flow-templates/{id}.json` permanently.
pub async fn delete_flow_template_on_disk(
    data_dir: &Path,
    template_id: &FlowId,
) -> Result<(), DaemonError> {
    let _ = validate_safe_flow_id(template_id).map_err(map_safe_id_err)?;
    let path = flow_template_config_path(data_dir, template_id);
    match tokio::fs::remove_file(&path).await {
        Ok(()) => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err(DaemonError::NotFound(format!(
                "flow template '{template_id}' not found"
            )));
        }
        Err(err) => return Err(DaemonError::Io(err)),
    }
    // Its kept revisions go with it: a later template under the same id starts a history of its own.
    let history = (data_dir.join(FLOW_TEMPLATES_SUBDIR))
        .join(crate::definition_history::HISTORY_DIR)
        .join(template_id.as_str());
    if let Err(err) = tokio::fs::remove_dir_all(&history).await
        && err.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(path = %history.display(), error = %err, "could not remove a deleted template's history");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use crate::agent_configs::preconfigured_flow_graph_templates;

    use super::*;

    #[tokio::test]
    async fn seeded_templates_persist_once_and_respect_deletion()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = TempDir::new()?;
        ensure_flow_templates_seeded(tmp.path()).await?;
        let templates = list_flow_template_graphs(tmp.path()).await?;
        assert_eq!(templates.len(), 25);
        assert!(
            tmp.path()
                .join(FLOW_TEMPLATES_SUBDIR)
                .join(FLOW_TEMPLATES_SEEDED_MARKER)
                .exists()
        );
        assert!(
            tmp.path()
                .join(FLOW_TEMPLATES_SUBDIR)
                .join(FLOW_TEMPLATES_LAYOUT_V5_MARKER)
                .exists()
        );

        delete_flow_template_on_disk(tmp.path(), &FlowId::from("tpl_direct_cli_harness")).await?;
        ensure_flow_templates_seeded(tmp.path()).await?;
        let remaining = list_flow_template_graphs(tmp.path()).await?;
        assert_eq!(remaining.len(), 24);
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
        let seeded_ids: HashSet<String> = all_templates
            .iter()
            .map(|t| t.id.as_str().to_owned())
            .collect();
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
            let config = engine.extract_config_file(&template, true)?;
            let pretty = serde_json::to_string_pretty(&config)?;
            atomic_write_file(&path, &format!("{pretty}\n")).await?;
        }
        let mut legacy_v2 = String::from(FLOW_TEMPLATES_SEEDED_V2_HEADER);
        legacy_v2.push('\n');
        for id in &seeded_ids {
            legacy_v2.push_str(id);
            legacy_v2.push('\n');
        }
        atomic_write_file(
            &templates_dir.join(FLOW_TEMPLATES_SEEDED_MARKER),
            &legacy_v2,
        )
        .await?;

        ensure_flow_templates_seeded(tmp.path()).await?;
        let migrated = list_flow_template_graphs(tmp.path()).await?;
        assert_eq!(migrated.len(), 24);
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

    fn shipped_flow_template_with(
        flow_id: &str,
        name: &str,
        sort_index: Option<u32>,
    ) -> Result<String, Box<dyn std::error::Error>> {
        let base_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../definitions/flows/tpl_direct_cli_harness.json");
        let mut cfg: FlowConfigFile = serde_json::from_str(&std::fs::read_to_string(base_path)?)?;
        cfg.flow_id = FlowId::from(flow_id);
        cfg.name = name.to_owned();
        cfg.sort_index = sort_index;
        Ok(serde_json::to_string_pretty(&cfg)?)
    }

    #[tokio::test]
    async fn dropped_flow_template_in_definitions_or_data_dir_appears_after_restart_without_restoring_deleted()
    -> Result<(), Box<dyn std::error::Error>> {
        let defs = TempDir::new()?;
        let data_dir = TempDir::new()?;
        let defs_flows = defs.path().join("flows");
        let data_flows = data_dir.path().join(FLOW_TEMPLATES_SUBDIR);
        tokio::fs::create_dir_all(&defs_flows).await?;

        for (id, name, sort_index) in [
            ("tpl_one", "Shipped One", Some(10)),
            ("tpl_two", "Shipped Two", Some(20)),
        ] {
            tokio::fs::write(
                defs_flows.join(format!("{id}.json")),
                shipped_flow_template_with(id, name, sort_index)?,
            )
            .await?;
        }

        // Boot 1: seeds tpl_one and tpl_two while preserving sort_index on disk.
        let boot1 = list_flow_template_graphs_from(data_dir.path(), Some(defs.path())).await?;
        assert_eq!(
            boot1.iter().map(|g| g.id.as_str()).collect::<Vec<_>>(),
            vec!["tpl_one", "tpl_two"]
        );
        let seeded_cfg: FlowConfigFile = serde_json::from_str(
            &tokio::fs::read_to_string(flow_template_config_path(
                data_dir.path(),
                &FlowId::from("tpl_one"),
            ))
            .await?,
        )?;
        assert_eq!(seeded_cfg.sort_index, Some(10));

        // User deletes tpl_two.
        tokio::fs::remove_file(flow_template_config_path(
            data_dir.path(),
            &FlowId::from("tpl_two"),
        ))
        .await?;

        // Drop a new template into definitions/flows, another into {data_dir}/flow-templates,
        // a shipped + user pair with the same id (user file must win), and a mismatched-stem file.
        tokio::fs::write(
            defs_flows.join("tpl_from_defs.json"),
            shipped_flow_template_with("tpl_from_defs", "From Defs", Some(0))?,
        )
        .await?;
        tokio::fs::write(
            data_flows.join("tpl_from_data.json"),
            shipped_flow_template_with("tpl_from_data", "From Data", Some(1))?,
        )
        .await?;
        tokio::fs::write(
            defs_flows.join("tpl_override.json"),
            shipped_flow_template_with("tpl_override", "Shipped Override", Some(30))?,
        )
        .await?;
        tokio::fs::write(
            data_flows.join("tpl_override.json"),
            shipped_flow_template_with("tpl_override", "User Override", Some(2))?,
        )
        .await?;
        tokio::fs::write(
            data_flows.join("backup.json"),
            shipped_flow_template_with("tpl_one", "Stale Backup", Some(0))?,
        )
        .await?;

        // Boot 2 (restart): dropped templates appear in sort_index order, user override wins,
        // mismatched-stem backup is skipped, and deleted tpl_two stays deleted.
        let boot2 = list_flow_template_graphs_from(data_dir.path(), Some(defs.path())).await?;
        assert_eq!(
            boot2.iter().map(|g| g.id.as_str()).collect::<Vec<_>>(),
            vec!["tpl_from_defs", "tpl_from_data", "tpl_override", "tpl_one"]
        );
        let overridden = boot2
            .iter()
            .find(|g| g.id.as_str() == "tpl_override")
            .ok_or("missing tpl_override")?;
        assert_eq!(overridden.name, "User Override");

        Ok(())
    }
}
