#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! The asset tools an asset worker's run calls, answered for the tool service. `list_templates`
//! and `fill_template` make a file from a template; `make_picture` opens a try at a picture the
//! agent's own CLI makes; `save_asset` takes the files the agent made. Every file handed in is
//! kept in the workspace's store of files, the taken one is written at
//! `<output_path>/<name>.<ending>` in the agent's own folder, the other candidates leave the
//! folder, and the try is recorded (`asset_tries`, HC8). Nothing here starts a process.

use std::path::{Path, PathBuf};

use flow_contracts::{
    ASSET_FILE_MAX_BYTES, AgentId, AgentToolResult, AssetHandle, AssetKind, AssetSource,
    AssetStore as _, AssetTaken, AssetTemplate, AssetTryId, AssetWay, AssetWorkerConfig,
    FillTemplateToolArgs, MakePictureToolArgs, OutputContract, PICTURE_PROMPT_MAX_CHARS,
    PICTURE_REFERENCES_MAX, PICTURE_SIDE_MAX_PX, PICTURE_SIDE_MIN_PX, SaveAssetToolArgs,
    now_utc_ms,
};
use flow_engine::{
    asset_probe::{ProbedFile, probe_file_type, usual_extension},
    asset_templates::{render_asset_template, template_summary},
    asset_worker::{
        AssetRefusal, TryDecision, asset_target_path, check_asset_file, choose_candidate,
        evaluate_try, safe_asset_name,
    },
};
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::io::AsyncReadExt as _;

use crate::{
    asset_templates::load_asset_templates,
    asset_tries_db::NewAssetTry,
    definitions::atomic_write_bytes,
    error::DaemonError,
    secret_scan::detect_secret_pattern,
    session_storage::checked,
    tool_service::{ToolContext, ToolReply, refused, reply},
    workspace_stores::WorkspaceStore,
};

/// Who the asset tools of one invocation work for: the agent and its asset settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AssetWorkerTools {
    pub agent_id: AgentId,
    pub config: AssetWorkerConfig,
    /// Whether the class of the CLI that runs the agent makes pictures itself
    /// (`asset_generation`): `make_picture` works only then.
    pub makes_pictures: bool,
}

/// A file of the agent's folder, read once: where it is, its bytes and its type by content.
struct HandedIn {
    rel: String,
    at: PathBuf,
    bytes: Vec<u8>,
    probed: Option<ProbedFile>,
    extension: String,
}

fn parse<T: DeserializeOwned>(args: Value) -> Result<T, String> {
    serde_json::from_value(args).map_err(|err| format!("Invalid arguments: {err}"))
}

fn fail(err: DaemonError) -> String {
    err.to_string()
}

fn answer(result: Result<AgentToolResult, String>) -> ToolReply {
    match result {
        Ok(answer) => reply(&answer, false),
        Err(reason) => refused(reason),
    }
}

/// The asset worker when its settings allow `way`.
fn worker_for(ctx: &ToolContext, way: AssetWay) -> Result<&AssetWorkerTools, String> {
    (ctx.asset_worker.as_ref())
        .filter(|w| w.config.ways.contains(way))
        .ok_or_else(|| AssetRefusal::WayNotAllowed { way }.to_string())
}

/// Refused when every try at `name` in this run and node is used, whichever tool opened them.
async fn try_left(
    store: &WorkspaceStore,
    ctx: &ToolContext,
    config: &AssetWorkerConfig,
    name: &str,
) -> Result<(), String> {
    let db = store.db();
    let earlier = (db.count_asset_tries(&ctx.run_id, &ctx.node_id, name).await).map_err(fail)?;
    match evaluate_try(config.max_tries, earlier, false) {
        TryDecision::Allowed { .. } => Ok(()),
        TryDecision::Refused { used } => Err(AssetRefusal::NoTriesLeft {
            name: name.to_owned(),
            used,
            max: config.max_tries.get(),
        }
        .to_string()),
    }
}

/// The type `name` was first made as in the session.
async fn first_type(
    store: &WorkspaceStore,
    ctx: &ToolContext,
    name: &str,
) -> Result<Option<String>, String> {
    match &ctx.session_id {
        Some(sid) => store.db().earlier_mime(sid, name).await.map_err(fail),
        None => Ok(None),
    }
}

/// The types the agent's output takes; empty: any.
fn accepted(ctx: &ToolContext) -> &[String] {
    if let OutputContract::Asset { accepted_mimes } = &ctx.output_contract {
        accepted_mimes
    } else {
        &[]
    }
}

fn new_try(
    ctx: &ToolContext,
    worker: &AssetWorkerTools,
    name: String,
    source: AssetSource,
) -> NewAssetTry {
    NewAssetTry {
        session_id: ctx.session_id.clone(),
        turn_id: ctx.turn_id.clone(),
        card_id: ctx.card_id.clone(),
        run_id: ctx.run_id.clone(),
        node_id: ctx.node_id.clone(),
        invocation_id: ctx.invocation_id.clone(),
        agent_id: worker.agent_id.clone(),
        name,
        source,
    }
}

/// Until ASSETPATH-04G: in a folder the app did not check out for the run, a file already at
/// `target` is replaced only when it is the file being saved or still the one an earlier try of
/// the session took there. Anything else is the person's and stays.
async fn spare_persons_file(
    store: &WorkspaceStore,
    ctx: &ToolContext,
    path: &str,
    target: &Path,
    bytes: &[u8],
) -> Result<(), String> {
    if ctx.working_dir.starts_with(&store.paths().worktrees) {
        return Ok(());
    }
    let Ok(meta) = tokio::fs::symlink_metadata(target).await else {
        return Ok(());
    };
    let there = if meta.is_file() && meta.len() <= ASSET_FILE_MAX_BYTES {
        tokio::fs::read(target).await.ok()
    } else {
        None
    };
    let hash = there.map(|there| blake3::hash(&there).to_hex().to_string());
    let mut ours = hash.as_deref() == Some(blake3::hash(bytes).to_hex().as_str());
    if let (Some(sid), Some(hash), false) = (&ctx.session_id, &hash, ours) {
        let tries = store
            .db()
            .list_session_asset_tries(sid)
            .await
            .map_err(fail)?;
        ours = (tries.iter())
            .filter_map(|t| t.taken.as_ref().filter(|taken| taken.relative_path == path))
            .filter_map(|t| t.candidates.get(usize::try_from(t.taken_index).ok()?))
            .any(|file| file.hash.as_str() == hash);
    }
    if ours {
        Ok(())
    } else {
        Err(format!(
            "A file is already at '{path}' and this agent did not make it. Save under another name."
        ))
    }
}

/// Opens `at` once without following a link and reads it from that one handle: a regular file
/// of at most [`ASSET_FILE_MAX_BYTES`], so what is checked is what is read.
async fn read_plain(at: &Path, rel: &str) -> Result<Vec<u8>, String> {
    let not_file = || format!("'{rel}' is not a file in your folder.");
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let flags = rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::NONBLOCK;
        options.custom_flags(i32::try_from(flags.bits()).map_err(|_| not_file())?);
    }
    #[cfg(windows)]
    {
        // FILE_FLAG_OPEN_REPARSE_POINT: a link is opened itself, and is no regular file.
        std::os::windows::fs::OpenOptionsExt::custom_flags(&mut options, 0x0020_0000);
    }
    let file = tokio::fs::OpenOptions::from(options).open(at).await;
    let file = file.map_err(|_| not_file())?;
    let meta = file.metadata().await.map_err(|_| not_file())?;
    if !meta.is_file() {
        return Err(not_file());
    }
    let too_large = || AssetRefusal::TooLarge.to_string();
    if meta.len() > ASSET_FILE_MAX_BYTES {
        return Err(too_large());
    }
    let mut bytes = Vec::new();
    let read = file
        .take(ASSET_FILE_MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .await;
    read.map_err(|err| format!("Could not read '{rel}': {err}"))?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > ASSET_FILE_MAX_BYTES {
        return Err(too_large());
    }
    Ok(bytes)
}

/// The file at `rel` in the agent's folder, inside `folder` when one is given.
async fn handed_in(ctx: &ToolContext, rel: &str, folder: Option<&str>) -> Result<HandedIn, String> {
    let at = checked(&ctx.working_dir, rel).await?;
    if let Some(folder) = folder {
        let inside = ctx.working_dir.join(folder);
        if !at.starts_with(&inside) || at == inside {
            let output_path = folder.to_owned();
            return Err(AssetRefusal::OutsideOutputPath { output_path }.to_string());
        }
    }
    let bytes = read_plain(&at, rel).await?;
    let extension = (Path::new(rel.trim()).extension())
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    Ok(HandedIn {
        rel: rel.to_owned(),
        probed: probe_file_type(&bytes),
        at,
        bytes,
        extension,
    })
}

/// Keeps a handed-in file in the workspace's store of files.
async fn keep(
    store: &WorkspaceStore,
    ctx: &ToolContext,
    file: &HandedIn,
    mime: &str,
) -> Result<AssetHandle, String> {
    let name = (file.at.file_name()).map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    let kind = file.probed.map_or(AssetKind::Binary, |p| p.kind);
    (store.asset_store())
        .put_bytes(&file.bytes, &name, kind, mime, &ctx.node_id)
        .await
        .map_err(|e| e.to_string())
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
    answer(fill(store, ctx, data_dir, args).await)
}

/// Every check comes before anything is written: the way, the name, the template, the tries
/// left, the values and the path. Only then is the file stored, written and its try recorded.
async fn fill(
    store: &WorkspaceStore,
    ctx: &ToolContext,
    data_dir: Option<&Path>,
    args: Value,
) -> Result<AgentToolResult, String> {
    let worker = worker_for(ctx, AssetWay::Template)?;
    let config = &worker.config;
    let args: FillTemplateToolArgs = parse(args)?;
    let name = safe_asset_name(&args.name).map_err(|e| e.to_string())?;
    let all = templates(data_dir).await;
    let Some(template) = all.iter().find(|t| t.id == args.template_id) else {
        return Err(format!(
            "There is no template '{}'. list_templates names the ones you may fill.",
            args.template_id
        ));
    };
    try_left(store, ctx, config, &name).await?;
    let rendered = render_asset_template(template, &args.values).map_err(|e| e.to_string())?;
    let bytes = rendered.svg.into_bytes();
    let probed = probe_file_type(&bytes);
    let first = first_type(store, ctx, &name).await?;
    let size = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
    let (probe, first) = (probed.as_ref(), first.as_deref());
    let mime = check_asset_file(&name, "svg", probe, first, size, accepted(ctx))
        .map_err(|e| e.to_string())?;
    let path = asset_target_path(config, &name, "svg");
    let target = checked(&ctx.working_dir, &path).await?;
    spare_persons_file(store, ctx, &path, &target, &bytes).await?;
    let kind = probed.map_or(AssetKind::Image, |p| p.kind);
    let file_name = format!("{name}.svg");
    let asset = (store.asset_store())
        .put_bytes(&bytes, &file_name, kind, mime, &ctx.node_id)
        .await
        .map_err(|e| e.to_string())?;
    let written = atomic_write_bytes(&target, &bytes).await;
    written.map_err(|err| format!("Could not write the file: {err}"))?;
    let source = AssetSource::Template {
        template_id: template.id.clone(),
        values: rendered.values,
    };
    let db = store.db();
    let opened = (db.open_asset_try(new_try(ctx, worker, name, source)).await).map_err(fail)?;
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

/// `make_picture`: opens a try at a picture the agent's own CLI makes, with the prompt, size,
/// seed and references kept on it. Nothing is made or started here, so the answer lists no
/// file: the agent makes them and hands them in with `save_asset`.
pub async fn make_picture(store: &WorkspaceStore, ctx: &ToolContext, args: Value) -> ToolReply {
    answer(picture(store, ctx, args).await)
}

async fn picture(
    store: &WorkspaceStore,
    ctx: &ToolContext,
    args: Value,
) -> Result<AgentToolResult, String> {
    let worker = worker_for(ctx, AssetWay::Picture)?;
    if !worker.makes_pictures {
        return Err(AssetRefusal::PictureNotSupported.to_string());
    }
    let config = &worker.config;
    let args: MakePictureToolArgs = parse(args)?;
    let name = safe_asset_name(&args.name).map_err(|e| e.to_string())?;
    let chars = args.prompt.trim().chars().count();
    if chars == 0 || chars > PICTURE_PROMPT_MAX_CHARS as usize {
        return Err(format!(
            "A prompt has 1 to {PICTURE_PROMPT_MAX_CHARS} characters."
        ));
    }
    let texts = [Some(args.prompt.as_str()), args.seed.as_deref()];
    if (texts.into_iter().flatten()).any(|text| detect_secret_pattern(text).is_some()) {
        return Err("The prompt holds what looks like a key or a token. Take it out.".to_owned());
    }
    let sides = PICTURE_SIDE_MIN_PX..=PICTURE_SIDE_MAX_PX;
    if (args.size).is_some_and(|s| !sides.contains(&s.width) || !sides.contains(&s.height)) {
        return Err(format!(
            "Each side of a picture is {PICTURE_SIDE_MIN_PX} to {PICTURE_SIDE_MAX_PX} pixels."
        ));
    }
    if args.references.len() > PICTURE_REFERENCES_MAX as usize {
        return Err(format!(
            "At most {PICTURE_REFERENCES_MAX} references for one picture."
        ));
    }
    try_left(store, ctx, config, &name).await?;
    let mut read = Vec::new();
    for rel in &args.references {
        let file = handed_in(ctx, rel, None).await?;
        let mime =
            (file.probed.map(|p| p.mime)).ok_or_else(|| format!("'{rel}' is not a picture."))?;
        read.push((file, mime));
    }
    let mut references = Vec::new();
    for (file, mime) in &read {
        references.push(keep(store, ctx, file, mime).await?);
    }
    let source = AssetSource::Picture {
        prompt: args.prompt,
        size: args.size,
        seed: args.seed,
        references,
    };
    let new = new_try(ctx, worker, name.clone(), source);
    let opened = store.db().open_asset_try(new).await.map_err(fail)?;
    Ok(AgentToolResult::PictureTry {
        name,
        try_number: opened.try_number,
        tries_left: config.max_tries.get().saturating_sub(opened.try_number),
        candidates: u32::from(config.candidate_count.get()),
        files: Vec::new(),
    })
}

/// The latest try at `name` of this run and node that `make_picture` opened and nothing ended.
async fn open_picture_try(
    store: &WorkspaceStore,
    ctx: &ToolContext,
    name: &str,
) -> Result<Option<AssetTryId>, String> {
    let id: Option<String> = sqlx::query_scalar(
        "SELECT id FROM asset_tries WHERE run_id = ?1 AND node_id = ?2 AND name = ?3
         AND taken_json IS NULL AND json_extract(source_json, '$.from') = 'picture'
         ORDER BY try_number DESC LIMIT 1",
    )
    .bind(ctx.run_id.as_str())
    .bind(ctx.node_id.as_str())
    .bind(name)
    .fetch_optional(store.db().pool())
    .await
    .map_err(|err| err.to_string())?;
    Ok(id.map(AssetTryId::new))
}

/// The way of a file the agent made itself and did not name: its one way of code and tool.
fn made_way(config: &AssetWorkerConfig) -> Result<AssetWay, String> {
    let mut made = (config.ways.iter()).filter(|w| *w == AssetWay::Code || *w == AssetWay::Tool);
    match (made.next(), made.next()) {
        (Some(way), None) => Ok(way),
        (Some(_), Some(_)) => Err(AssetRefusal::WayUnsaid.to_string()),
        (None, _) => Err(AssetRefusal::WayNotAllowed {
            way: AssetWay::Code,
        }
        .to_string()),
    }
}

/// `save_asset`: takes the files the agent made for one asset. After `make_picture` they end
/// that try; otherwise they are one new try made by code or by a Library tool.
pub async fn save_asset(store: &WorkspaceStore, ctx: &ToolContext, args: Value) -> ToolReply {
    answer(save(store, ctx, args).await)
}

/// Every check comes before anything is stored or written: the way, the name, the count, the
/// tries left, each file and the place of the taken one.
async fn save(
    store: &WorkspaceStore,
    ctx: &ToolContext,
    args: Value,
) -> Result<AgentToolResult, String> {
    let args: SaveAssetToolArgs = parse(args)?;
    let Some(tools) = ctx.asset_worker.as_ref() else {
        let way = args.way.unwrap_or(AssetWay::Code);
        return Err(AssetRefusal::WayNotAllowed { way }.to_string());
    };
    let name = safe_asset_name(&args.name).map_err(|e| e.to_string())?;
    let open = match args.way {
        None | Some(AssetWay::Picture) => open_picture_try(store, ctx, &name).await?,
        Some(AssetWay::Template | AssetWay::Code | AssetWay::Tool | AssetWay::ByHand) => None,
    };
    let way = match (args.way, &open) {
        (_, Some(_)) => AssetWay::Picture,
        (Some(way @ (AssetWay::Code | AssetWay::Tool)), None) => way,
        (None, None) => made_way(&tools.config)?,
        (Some(AssetWay::Template | AssetWay::Picture | AssetWay::ByHand), None) => {
            return Err(AssetRefusal::WayUnsaid.to_string());
        }
    };
    let worker = worker_for(ctx, way)?;
    let config = &worker.config;
    let most = config.candidate_count.get();
    if args.files.len() > usize::from(most) {
        return Err(AssetRefusal::TooManyCandidates { max: most }.to_string());
    }
    if args.files.is_empty() {
        return Err("Hand in at least one file.".to_owned());
    }
    let count = u32::try_from(args.files.len()).unwrap_or(u32::MAX);
    let pick = choose_candidate(count, args.take, None).map_err(|e| e.to_string())?;
    if open.is_none() {
        try_left(store, ctx, config, &name).await?;
    }
    let first = first_type(store, ctx, &name).await?;
    let folder = config.output_path.as_str();
    let mut files = Vec::new();
    for rel in &args.files {
        let file = handed_in(ctx, rel, Some(folder)).await?;
        if file.extension.is_empty() {
            return Err(format!(
                "'{rel}' needs an ending that says its type, like .png."
            ));
        }
        let size = u64::try_from(file.bytes.len()).unwrap_or(u64::MAX);
        let (probe, first) = (file.probed.as_ref(), first.as_deref());
        let mime = check_asset_file(&name, &file.extension, probe, first, size, accepted(ctx))
            .map_err(|e| e.to_string())?;
        files.push((file, mime));
    }
    let index = usize::try_from(pick.index).unwrap_or(usize::MAX);
    let Some((taken, mime)) = files.get(index) else {
        return Err(AssetRefusal::NoSuchCandidate { count }.to_string());
    };
    let extension = usual_extension(mime).map_or_else(|| taken.extension.clone(), str::to_owned);
    let path = asset_target_path(config, &name, &extension);
    let target = checked(&ctx.working_dir, &path).await?;
    spare_persons_file(store, ctx, &path, &target, &taken.bytes).await?;

    let mut candidates = Vec::new();
    for (file, mime) in &files {
        candidates.push(keep(store, ctx, file, mime).await?);
    }
    let written = atomic_write_bytes(&target, &taken.bytes).await;
    written.map_err(|err| format!("Could not write the file: {err}"))?;
    let id = match open {
        Some(id) => id,
        None => {
            let source = if way == AssetWay::Tool {
                AssetSource::Tool
            } else {
                AssetSource::Code
            };
            let new = new_try(ctx, worker, name, source);
            store.db().open_asset_try(new).await.map_err(fail)?.id
        }
    };
    let asset = candidates.get(index).cloned();
    let asset = asset.ok_or_else(|| AssetRefusal::NoSuchCandidate { count }.to_string())?;
    let note = pick.notice.map(str::to_owned);
    let taken = AssetTaken {
        relative_path: path.clone(),
        candidates,
        taken_index: pick.index,
        notice: note.clone(),
        at_utc_ms: now_utc_ms(),
    };
    let made = store
        .db()
        .finish_asset_try(&id, taken)
        .await
        .map_err(fail)?;
    // The candidates leave the folder: only the taken one is part of the work, at its place.
    for (file, _) in &files {
        let still = checked(&ctx.working_dir, &file.rel).await;
        if still.is_ok_and(|at| at != target) {
            let _ = tokio::fs::remove_file(&file.at).await;
        }
    }
    Ok(AgentToolResult::AssetSaved {
        path,
        asset,
        try_number: made.try_number,
        tries_left: config.max_tries.get().saturating_sub(made.try_number),
        note,
    })
}
