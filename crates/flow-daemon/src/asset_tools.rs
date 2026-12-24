#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! The asset tools an asset worker's run calls, answered for the tool service: `list_templates`
//! and `fill_template`. A filled template is written at `<output_path>/<name>.svg` in the
//! agent's own folder, kept in the workspace's store of files and recorded as one finished try
//! (`asset_tries`, HC8). Nothing here starts a process.

use std::path::Path;

use flow_contracts::{
    AgentId, AgentToolResult, AssetKind, AssetSource, AssetStore as _, AssetTaken, AssetTemplate,
    AssetWay, AssetWorkerConfig, FillTemplateToolArgs, OutputContract, now_utc_ms,
};
use flow_engine::{
    asset_probe::probe_file_type,
    asset_templates::{render_asset_template, template_summary},
    asset_worker::{
        AssetRefusal, TryDecision, asset_target_path, check_asset_file, evaluate_try,
        safe_asset_name,
    },
};
use serde_json::Value;

use crate::{
    asset_templates::load_asset_templates,
    asset_tries_db::NewAssetTry,
    definitions::atomic_write_bytes,
    session_storage::checked,
    tool_service::{ToolContext, ToolReply, refused, reply},
    workspace_stores::WorkspaceStore,
};

/// Who the asset tools of one invocation work for: the agent and its asset settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AssetWorkerTools {
    pub agent_id: AgentId,
    pub config: AssetWorkerConfig,
}

/// Every template, read off the async workers; none without a data folder.
async fn templates(data_dir: Option<&Path>) -> Vec<AssetTemplate> {
    let Some(dir) = data_dir.map(Path::to_path_buf) else {
        return Vec::new();
    };
    tokio::task::spawn_blocking(move || load_asset_templates(&dir))
        .await
        .unwrap_or_default()
}

/// `list_templates`: the templates the agent may fill, without their shapes.
pub(crate) async fn list_templates(data_dir: Option<&Path>) -> ToolReply {
    let templates = templates(data_dir)
        .await
        .iter()
        .map(template_summary)
        .collect();
    reply(&AgentToolResult::Templates { templates }, false)
}

/// `fill_template`: renders a template with the values given, writes the file in the agent's
/// folder and records the try with the template's id and every value it was filled with.
pub(crate) async fn fill_template(
    store: &WorkspaceStore,
    ctx: &ToolContext,
    data_dir: Option<&Path>,
    args: Value,
) -> ToolReply {
    match fill(store, ctx, data_dir, args).await {
        Ok(saved) => reply(&saved, false),
        Err(reason) => refused(reason),
    }
}

/// Every check comes before anything is written: the way, the name, the template, the tries
/// left, the values and the path. Only then is the file stored, written and its try recorded.
async fn fill(
    store: &WorkspaceStore,
    ctx: &ToolContext,
    data_dir: Option<&Path>,
    args: Value,
) -> Result<AgentToolResult, String> {
    let worker = (ctx.asset_worker.as_ref())
        .filter(|w| w.config.ways.contains(AssetWay::Template))
        .ok_or_else(|| {
            AssetRefusal::WayNotAllowed {
                way: AssetWay::Template,
            }
            .to_string()
        })?;
    let config = &worker.config;
    let args: FillTemplateToolArgs =
        serde_json::from_value(args).map_err(|err| format!("Invalid arguments: {err}"))?;
    let name = safe_asset_name(&args.name).map_err(|e| e.to_string())?;
    let all = templates(data_dir).await;
    let Some(template) = all.iter().find(|t| t.id == args.template_id) else {
        return Err(format!(
            "There is no template '{}'. list_templates names the ones you may fill.",
            args.template_id
        ));
    };
    let db = store.db();
    let fail = |err: crate::error::DaemonError| err.to_string();
    let earlier = (db.count_asset_tries(&ctx.run_id, &ctx.node_id, &name).await).map_err(fail)?;
    if let TryDecision::Refused { used } = evaluate_try(config.max_tries, earlier, false) {
        let max = config.max_tries.get();
        return Err(AssetRefusal::NoTriesLeft { name, used, max }.to_string());
    }
    let rendered = render_asset_template(template, &args.values).map_err(|e| e.to_string())?;
    let bytes = rendered.svg.into_bytes();
    let probed = probe_file_type(&bytes);
    let first_mime = match &ctx.session_id {
        Some(sid) => db.earlier_mime(sid, &name).await.map_err(fail)?,
        None => None,
    };
    let accepted = if let OutputContract::Asset { accepted_mimes } = &ctx.output_contract {
        accepted_mimes.as_slice()
    } else {
        &[]
    };
    let size = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
    let mime = check_asset_file(
        &name,
        "svg",
        probed.as_ref(),
        first_mime.as_deref(),
        size,
        accepted,
    )
    .map_err(|e| e.to_string())?;
    let path = asset_target_path(config, &name, "svg");
    let target = checked(&ctx.working_dir, &path).await?;
    if let Some(parent) = target.parent() {
        let made = tokio::fs::create_dir_all(parent).await;
        made.map_err(|err| format!("Could not make the folder: {err}"))?;
    }
    let kind = probed.map_or(AssetKind::Image, |p| p.kind);
    let file_name = format!("{name}.svg");
    let asset = (store.asset_store())
        .put_bytes(&bytes, &file_name, kind, mime, &ctx.node_id)
        .await
        .map_err(|e| e.to_string())?;
    let written = atomic_write_bytes(&target, &bytes).await;
    written.map_err(|err| format!("Could not write the file: {err}"))?;
    let new = NewAssetTry {
        session_id: ctx.session_id.clone(),
        turn_id: ctx.turn_id.clone(),
        card_id: ctx.card_id.clone(),
        run_id: ctx.run_id.clone(),
        node_id: ctx.node_id.clone(),
        invocation_id: ctx.invocation_id.clone(),
        agent_id: worker.agent_id.clone(),
        name,
        source: AssetSource::Template {
            template_id: template.id.clone(),
            values: rendered.values,
        },
    };
    let opened = db.open_asset_try(new).await.map_err(fail)?;
    let taken = AssetTaken {
        relative_path: path.clone(),
        candidates: vec![asset.clone()],
        taken_index: 0,
        notice: None,
        at_utc_ms: now_utc_ms(),
    };
    let made = db.finish_asset_try(&opened.id, taken).await.map_err(fail)?;
    Ok(AgentToolResult::AssetSaved {
        path,
        asset,
        try_number: made.try_number,
        tries_left: config.max_tries.get().saturating_sub(made.try_number),
        note: None,
    })
}
