//! Declarative flow and flow-template configuration validation, file-first persistence,
//! template seeding, and REST handlers.

use std::path::{Path, PathBuf};

use flow_contracts::FlowId;

use crate::{
    definitions::{safe_config_stem, validate_safe_config_id},
    error::DaemonError,
};

mod persistence;
mod routes;
mod templates;
mod validation;

pub const FLOWS_SUBDIR: &str = "flows";
pub const FLOW_TEMPLATES_SUBDIR: &str = "flow-templates";
pub(crate) const FLOW_TEMPLATES_SEEDED_MARKER: &str = ".seeded";

pub(crate) use persistence::{
    FlowFileSource, builder_flow_file_for_save, flow_index_hash, persist_flow_file_with_settings,
    stored_definition_version,
};
pub use persistence::{
    delete_flow_config_file_on_disk, list_valid_flow_configs, load_flow_config_document,
    persist_flow_file_first, sync_disk_flows_into_db,
};
pub use routes::{delete_flow_handler, flow_configs_router};
pub(crate) use routes::{parse_create_flow_payload, prepare_imported_flow};
pub use templates::{
    delete_flow_template_on_disk, duplicate_flow_template_on_disk, ensure_flow_templates_seeded,
    ensure_flow_templates_seeded_from, list_flow_template_entries, list_flow_template_graphs,
    list_flow_template_graphs_from, load_flow_template_config_document,
};
pub(crate) use templates::{
    format_seeded_marker, parse_seeded_marker, seeded_template_body, template_content_hash,
};
pub use validation::detect_raw_command_nodes_in_json;
pub(crate) use validation::{
    FlowAt, compile_restored_flow_config, freeze_subflow_tree, load_flow_at,
    parse_valid_flow_config_value, read_disabled_nodes_for_flow, refuse_broken_flow_trees,
    validate_flow_for_write, validate_flow_graph_with_state,
};

/// Validates that `flow_id` contains only safe ASCII alphanumeric, `_`, or `-` characters,
/// preventing directory traversal in config file paths.
pub fn validate_safe_flow_id(flow_id: &FlowId) -> std::io::Result<&str> {
    validate_safe_config_id(flow_id.as_str(), "flow")
}

/// Returns `{data_dir}/flows/{flow_id}.json`, neutralizing unsafe characters.
#[must_use]
pub fn flow_config_path(data_dir: &Path, flow_id: &FlowId) -> PathBuf {
    let safe_stem = safe_config_stem(flow_id.as_str(), "invalid_flow");
    data_dir
        .join(FLOWS_SUBDIR)
        .join(format!("{safe_stem}.json"))
}

/// Returns `{data_dir}/flow-templates/{template_id}.json`, neutralizing unsafe characters.
#[must_use]
pub fn flow_template_config_path(data_dir: &Path, template_id: &FlowId) -> PathBuf {
    let safe_stem = safe_config_stem(template_id.as_str(), "invalid_flow");
    data_dir
        .join(FLOW_TEMPLATES_SUBDIR)
        .join(format!("{safe_stem}.json"))
}

pub(super) fn map_safe_id_err(err: std::io::Error) -> DaemonError {
    if err.kind() == std::io::ErrorKind::InvalidInput {
        DaemonError::BadRequest(err.to_string())
    } else {
        DaemonError::Io(err)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_safe_flow_ids_and_prevents_path_traversal() {
        assert!(validate_safe_flow_id(&FlowId::from("tpl_software_factory")).is_ok());
        assert!(validate_safe_flow_id(&FlowId::from("flow-alpha_01")).is_ok());
        assert!(validate_safe_flow_id(&FlowId::from("../escape")).is_err());
        assert!(validate_safe_flow_id(&FlowId::from("a/b")).is_err());
        assert!(validate_safe_flow_id(&FlowId::from("")).is_err());

        let base = Path::new("/tmp/prometheon-data");
        assert!(
            flow_config_path(base, &FlowId::from("../escape")).starts_with(base.join(FLOWS_SUBDIR))
        );
        assert!(
            flow_template_config_path(base, &FlowId::from("../escape"))
                .starts_with(base.join(FLOW_TEMPLATES_SUBDIR))
        );
    }
}
