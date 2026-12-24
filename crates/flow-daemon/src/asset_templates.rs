//! `GET /api/asset-templates` (ASSET-03B): the shipped asset templates with the person's own
//! `{FLOW_DATA_DIR}/asset-templates/*.json` on top (a file wins by id). The files are read at
//! each call, so a new file shows without a restart; nothing is kept and nothing is written.

use std::path::Path;

use axum::{Json, Router, extract::State, routing::get};
use flow_contracts::{
    ASSET_TEMPLATE_FILE_MAX_BYTES, ASSET_TEMPLATES_MAX, AssetTemplate, AssetTemplatesResponse,
};
use flow_engine::asset_templates::{parse_asset_template, template_summary};
use serde_json::Value;

use crate::{
    definitions::{
        collect_definition_sources, definition_sort_key, load_asset_template_definition_entries,
        validate_definition_source,
    },
    error::DaemonError,
    routes::AppState,
};

/// The folder of the person's own templates, under the data folder.
pub const ASSET_TEMPLATES_SUBDIR: &str = "asset-templates";

pub fn asset_templates_router() -> Router<AppState> {
    Router::new().route("/asset-templates", get(list_asset_templates))
}

/// The templates as they are listed: no shapes, the size with every default. The files are read
/// off the async workers.
async fn list_asset_templates(
    State(state): State<AppState>,
) -> Result<Json<AssetTemplatesResponse>, DaemonError> {
    let data_dir = state.data_dir.clone();
    let templates = tokio::task::spawn_blocking(move || load_asset_templates(&data_dir))
        .await
        .map_err(|e| DaemonError::Internal(e.to_string()))?;
    Ok(Json(AssetTemplatesResponse {
        templates: templates.iter().map(template_summary).collect(),
    }))
}

/// Every valid template: the shipped ones, then the person's files on top by id, sorted by
/// `sort_index` then id, at most [`ASSET_TEMPLATES_MAX`]. A file over
/// [`ASSET_TEMPLATE_FILE_MAX_BYTES`], one whose name is not its id, one that holds a key-shaped
/// value and one that fails the check are each skipped with one warning.
#[must_use]
pub fn load_asset_templates(data_dir: &Path) -> Vec<AssetTemplate> {
    let shipped = load_asset_template_definition_entries();
    let user_dir = data_dir.join(ASSET_TEMPLATES_SUBDIR);
    let (sources, _) = collect_definition_sources(shipped, Some(&user_dir));
    let mut templates: Vec<AssetTemplate> = (sources.into_iter())
        .filter_map(|(stem, source)| {
            let (label, raw) = source?;
            if u64::try_from(raw.len()).unwrap_or(u64::MAX) > ASSET_TEMPLATE_FILE_MAX_BYTES {
                tracing::warn!(file = %label, "skipping an asset template file over 64 KiB");
                return None;
            }
            validate_definition_source(&stem, &label, &raw, template_id, |value: Value| {
                if writes_none_as_object(value.get("shapes")) {
                    return Err("a paint of 'none' is written \"none\", not as an object".into());
                }
                parse_asset_template(&raw).map_err(|e| e.to_string())
            })
        })
        .collect();
    templates.sort_by(|a, b| {
        definition_sort_key(a.sort_index, a.id.as_str())
            .cmp(&definition_sort_key(b.sort_index, b.id.as_str()))
    });
    let max = usize::try_from(ASSET_TEMPLATES_MAX).unwrap_or(usize::MAX);
    if templates.len() > max {
        tracing::warn!(
            count = templates.len(),
            "listing only the first 200 asset templates"
        );
        templates.truncate(max);
    }
    templates
}

fn template_id(value: &Value) -> &str {
    value.get("id").and_then(Value::as_str).unwrap_or("")
}

/// Whether a shape's `fill` or `stroke` (in groups too) is written `{"none": …}`: serde reads
/// it as `Paint::None`, `scripts/sync-definitions.mjs` refuses it, and so does the loader.
fn writes_none_as_object(shapes: Option<&Value>) -> bool {
    let shapes = shapes
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    shapes.iter().any(|shape| {
        let style = shape.get("style");
        let none_object = |key: &str| {
            let paint = style.and_then(|style| style.get(key));
            paint
                .and_then(Value::as_object)
                .is_some_and(|paint| paint.contains_key("none"))
        };
        none_object("fill") || none_object("stroke") || writes_none_as_object(shape.get("shapes"))
    })
}
