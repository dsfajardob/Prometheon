//! The asset tools an asset worker's run calls, answered for the tool service. `list_templates`
//! and `fill_template` make a file from a template; `make_picture` opens a try at a picture the
//! agent's own CLI makes; `save_asset` takes the files the agent made; `ask_for_picture` asks
//! the person to make one and ends the run, whose node runs again with the picture in place.
//! Every file handed in is kept in the workspace's store of files, the taken one is written at
//! `<output path of its way>[/<folder>]/<name>.<ending>` in the agent's own folder (never over a
//! file the app cannot give back), the other candidates leave the folder, and the try is
//! recorded with the agent's line about it (`asset_tries`, HC8). Nothing here starts a process.

use std::path::{Path, PathBuf};

use flow_contracts::{
    ASSET_DESCRIPTION_MAX_CHARS, ASSET_FILE_MAX_BYTES, ASSET_RELATIVE_PATH_MAX_CHARS, AgentId,
    AgentToolResult, ArtDirection, AskForPictureToolArgs, AssetFileProblem, AssetFolder,
    AssetHandle, AssetKind, AssetSource, AssetStore as _, AssetTaken, AssetTemplate, AssetTryId,
    AssetWay, AssetWorkerConfig, FillTemplateToolArgs, MakePictureToolArgs, OutputContract,
    PICTURE_PROMPT_MAX_CHARS, PICTURE_REFERENCES_MAX, PICTURE_REQUESTS_PER_RUN_MAX,
    PICTURE_SIDE_MAX_PX, PICTURE_SIDE_MIN_PX, PictureRequest, PictureRequestState, PictureSize,
    SaveAssetToolArgs, is_safe_relative_path, now_utc_ms, session_runtime::InvocationKind,
};
use flow_engine::{
    art_direction::references_for_picture,
    asset_collection::asset_problem_sentence,
    asset_paths::{
        FoundAtTarget, WritePlace, asset_target_path_in, case_clashes, decide_asset_write,
        output_path_for_way, portable_path_problem,
    },
    asset_probe::{ProbedFile, probe_file_type, usual_extension},
    asset_templates::{bind_template_palette, render_asset_template, template_summary},
    asset_worker::{
        AssetRefusal, TryDecision, check_asset_file, choose_candidate, evaluate_try,
        safe_asset_name,
    },
    mask_json_value,
    media_review::is_passive_raster_image_mime,
    session_engine::lifecycle::is_ended,
};
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::{
    asset_catalog_db::asset_place_key,
    asset_collector::{ReadPlainError, read_for_a_key, read_plain_bounded},
    asset_templates::load_asset_templates,
    asset_tries_db::NewAssetTry,
    definitions::atomic_write_bytes,
    error::DaemonError,
    picture_requests_db::NewPictureRequest,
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
    /// Whether the invocation's model supports reading pictures (`None`: unknown).
    pub supports_vision: Option<bool>,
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

/// The agent's line about a file as its try keeps it: control characters become spaces, it is
/// trimmed, at most [`ASSET_DESCRIPTION_MAX_CHARS`] long and never holds a key-shaped value.
fn description_of(raw: Option<&str>) -> Result<Option<String>, String> {
    let spaced: String = (raw.unwrap_or_default().chars())
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let text = spaced.trim();
    if text.is_empty() {
        return Ok(None);
    }
    if detect_secret_pattern(text).is_some() {
        return Err(
            "The description holds what looks like a key or a token. Take it out.".to_owned(),
        );
    }
    if text.chars().count() > ASSET_DESCRIPTION_MAX_CHARS as usize {
        return Err(format!(
            "A description has at most {ASSET_DESCRIPTION_MAX_CHARS} characters."
        ));
    }
    Ok(Some(text.to_owned()))
}

/// Where a file of `way` goes, relative to the agent's folder: below that way's output path, in
/// `folder` when one is given, under a name that works on every system.
fn target_path(
    config: &AssetWorkerConfig,
    way: AssetWay,
    folder: Option<&AssetFolder>,
    name: &str,
    ending: &str,
) -> Result<String, String> {
    let output_path = output_path_for_way(&config.output_path, way).map_err(|e| e.to_string())?;
    let path = asset_target_path_in(&output_path, folder, name, ending);
    let Some(reason) = portable_path_problem(&path) else {
        return Ok(path);
    };
    let problem = AssetFileProblem::UnsafeName { path, reason };
    Err(format!(
        "{} Choose another name.",
        asset_problem_sentence(&problem)
    ))
}

/// Refused when the target's folder holds a name that differs from the target's only by upper
/// and lower case: where the file system folds case, that is the same file.
async fn refuse_case_clash(target: &Path, path: &str) -> Result<(), String> {
    let (Some(dir), Some((folder, name))) = (target.parent(), path.rsplit_once('/')) else {
        return Ok(());
    };
    let Ok(mut entries) = tokio::fs::read_dir(dir).await else {
        return Ok(());
    };
    let mut found = vec![name.to_owned()];
    while let Ok(Some(entry)) = entries.next_entry().await {
        found.push(entry.file_name().to_string_lossy().into_owned());
    }
    let names: Vec<&str> = found.iter().map(String::as_str).collect();
    match case_clashes(&names)
        .into_iter()
        .find(|(first, _)| first == name)
    {
        Some((_, other)) => Err(AssetRefusal::CaseClash {
            path: path.to_owned(),
            other: format!("{folder}/{other}"),
        }
        .to_string()),
        None => Ok(()),
    }
}

/// Whether the app can give back the file at `target`: it holds the bytes being written, the
/// newest bytes kept at `path` (in the line of the folder the node works in, else of its session
/// or run), or the file an earlier try of the session took there.
async fn kept_here(
    store: &WorkspaceStore,
    ctx: &ToolContext,
    path: &str,
    target: &Path,
    bytes: &[u8],
) -> Result<bool, String> {
    let Ok(there) = read_plain(target, path).await else {
        return Ok(false);
    };
    if there.as_slice() == bytes {
        return Ok(true);
    }
    let hash = blake3::hash(&there).to_hex().to_string();
    let db = store.db();
    let folders = db.list_linked_folders().await.map_err(|e| e.to_string())?;
    let folder = (folders.iter()).find(|f| f.path == ctx.working_dir);
    let mut places = vec![asset_place_key(None, ctx.session_id.as_ref(), &ctx.run_id)];
    places.extend(folder.map(|f| asset_place_key(Some(f.id.as_str()), None, &ctx.run_id)));
    for place in &places {
        let newest = db.latest_kept_at(place, path).await.map_err(fail)?;
        if newest.is_some_and(|kept| kept.file.hash.as_str() == hash) {
            return Ok(true);
        }
    }
    let Some(sid) = &ctx.session_id else {
        return Ok(false);
    };
    let tries = db.list_session_asset_tries(sid).await.map_err(fail)?;
    Ok((tries.iter())
        .filter_map(|t| t.taken.as_ref().filter(|taken| taken.relative_path == path))
        .filter_map(|t| t.candidates.get(usize::try_from(t.taken_index).ok()?))
        .any(|file| file.hash.as_str() == hash))
}

/// The place `path` is written at, once it may be: no name in its folder differs from it only by
/// case, and a file already there is replaced only where the app can give it back (a checkout
/// the app made, where Git holds it, or a file the app kept there).
async fn write_target(
    store: &WorkspaceStore,
    ctx: &ToolContext,
    path: &str,
    bytes: &[u8],
) -> Result<PathBuf, String> {
    let target = checked(&ctx.working_dir, path).await?;
    refuse_case_clash(&target, path).await?;
    let place = if ctx.working_dir.starts_with(&store.paths().worktrees) {
        WritePlace::AppCheckout
    } else {
        WritePlace::PersonsFolder
    };
    let found = match tokio::fs::symlink_metadata(&target).await {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => FoundAtTarget::Nothing,
        Ok(meta) if meta.is_file() => FoundAtTarget::PlainFile {
            kept_here: place == WritePlace::AppCheckout
                || kept_here(store, ctx, path, &target, bytes).await?,
        },
        Ok(_) | Err(_) => FoundAtTarget::SomethingElse,
    };
    decide_asset_write(place, found, path).map_err(|e| e.to_string())?;
    Ok(target)
}

/// Opens `at` once without following a link and reads it from that one handle: a regular file
/// of at most [`ASSET_FILE_MAX_BYTES`], so what is checked is what is read.
async fn read_plain(at: &Path, rel: &str) -> Result<Vec<u8>, String> {
    read_plain_bounded(at, ASSET_FILE_MAX_BYTES)
        .await
        .map_err(|err| match err {
            ReadPlainError::NotRegularFile => format!("'{rel}' is not a file in your folder."),
            ReadPlainError::TooLarge => AssetRefusal::TooLarge.to_string(),
            ReadPlainError::Io(io_err) => format!("Could not read '{rel}': {io_err}"),
        })
}

/// `raw` as a path relative to `root`: as it is when relative; an absolute path only when it
/// names a place below `root` (as written, or below the folder's real path), with no `..` on
/// the way. What it then names is checked as any relative path is (no link on its way).
async fn relative_inside(root: &Path, raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    let path = Path::new(trimmed);
    if !path.is_absolute() {
        return Ok(trimmed.to_owned());
    }
    let outside = || {
        format!(
            "'{trimmed}' is not inside your folder {}: give a path inside it, relative to it (like assets/hero.png).",
            root.display()
        )
    };
    let real = tokio::fs::canonicalize(root).await.ok();
    let below = (path.strip_prefix(root).ok())
        .or_else(|| {
            real.as_deref()
                .and_then(|real| path.strip_prefix(real).ok())
        })
        .ok_or_else(outside)?;
    let mut parts = Vec::new();
    for part in below.components() {
        match part {
            std::path::Component::Normal(name) => parts.push(name.to_str().ok_or_else(outside)?),
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir
            | std::path::Component::RootDir
            | std::path::Component::Prefix(_) => return Err(outside()),
        }
    }
    if parts.is_empty() {
        return Err(format!(
            "'{trimmed}' is your folder itself, not a file in it."
        ));
    }
    Ok(parts.join("/"))
}

/// The file at `rel` in the agent's folder, inside `folder` when one is given. An absolute path
/// inside the agent's folder is taken as the relative path it names.
async fn handed_in(ctx: &ToolContext, rel: &str, folder: Option<&str>) -> Result<HandedIn, String> {
    let rel = relative_inside(&ctx.working_dir, rel).await?;
    let rel = rel.as_str();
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
        .map_or_default(|e| e.to_string_lossy().to_ascii_lowercase());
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
pub async fn fill_template(
    store: &WorkspaceStore,
    ctx: &ToolContext,
    data_dir: Option<&Path>,
    args: Value,
) -> ToolReply {
    answer(fill(store, ctx, data_dir, args).await)
}

/// The art direction in force for `ctx`: a session run's launch snapshot, else the project's.
async fn art_direction(store: &WorkspaceStore, ctx: &ToolContext) -> Result<ArtDirection, String> {
    let db = store.db();
    let art = match &ctx.session_id {
        Some(sid) => (db.get_session(sid, None).await.map_err(fail)?)
            .and_then(|s| s.launch_snapshot)
            .and_then(|s| s.art_direction),
        None => (db.get_art_direction().await.map_err(fail)?).map(|(art, _, _)| art),
    };
    Ok(art.unwrap_or_default())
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
    let description = description_of(args.description.as_deref())?;
    let all = templates(data_dir).await;
    let Some(template) = all.iter().find(|t| t.id == args.template_id) else {
        return Err(format!(
            "There is no template '{}'. list_templates names the ones you may fill.",
            args.template_id
        ));
    };
    try_left(store, ctx, config, &name).await?;
    let art = art_direction(store, ctx).await?;
    let values = bind_template_palette(template, &args.values, &art.palette);
    let rendered = render_asset_template(template, &values).map_err(|e| e.to_string())?;
    let bytes = rendered.svg.into_bytes();
    let probed = probe_file_type(&bytes);
    let first = first_type(store, ctx, &name).await?;
    let size = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
    let (probe, first) = (probed.as_ref(), first.as_deref());
    let mime = check_asset_file(&name, "svg", probe, first, size, accepted(ctx))
        .map_err(|e| e.to_string())?;
    let folder = args.folder.as_ref();
    let path = target_path(config, AssetWay::Template, folder, &name, "svg")?;
    let target = write_target(store, ctx, &path, &bytes).await?;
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
        description,
        source_path: None,
        preview_file: None,
    };
    let made = db.finish_asset_try(&opened.id, taken).await.map_err(fail)?;
    crate::asset_collector::list_handed_in(store, &ctx.working_dir, &made).await;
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
    // The raw words are read only to refuse a key-shaped one, so the agent hears why; what the
    // try keeps and what the run is told come from the masked arguments.
    let asked: MakePictureToolArgs = parse(args.clone())?;
    let texts = (asked.prompt.as_str(), asked.seed.as_deref());
    check_picture(texts, asked.size, asked.references.len())?;
    let args: MakePictureToolArgs = parse(mask_json_value(args))?;
    let name = safe_asset_name(&args.name).map_err(|e| e.to_string())?;
    // The files come with save_asset; a name no system can hold is refused before a try is spent.
    target_path(
        config,
        AssetWay::Picture,
        args.folder.as_ref(),
        &name,
        "png",
    )?;
    try_left(store, ctx, config, &name).await?;
    let own = kept_references(store, ctx, &args.references).await?;
    let art = art_direction(store, ctx).await?;
    let references = references_for_picture(&art, own);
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

/// The words and the size of a picture asked for, checked before anything is kept: a prompt of
/// 1 to [`PICTURE_PROMPT_MAX_CHARS`] characters, no key-shaped value in it or in the seed, each
/// side inside the limits and at most [`PICTURE_REFERENCES_MAX`] references.
fn check_picture(
    (prompt, seed): (&str, Option<&str>),
    size: Option<PictureSize>,
    references: usize,
) -> Result<(), String> {
    let chars = prompt.trim().chars().count();
    if chars == 0 || chars > PICTURE_PROMPT_MAX_CHARS as usize {
        return Err(format!(
            "A prompt has 1 to {PICTURE_PROMPT_MAX_CHARS} characters."
        ));
    }
    let texts = [Some(prompt), seed];
    if (texts.into_iter().flatten()).any(|text| detect_secret_pattern(text).is_some()) {
        return Err("The prompt holds what looks like a key or a token. Take it out.".to_owned());
    }
    let sides = PICTURE_SIDE_MIN_PX..=PICTURE_SIDE_MAX_PX;
    if size.is_some_and(|s| !sides.contains(&s.width) || !sides.contains(&s.height)) {
        return Err(format!(
            "Each side of a picture is {PICTURE_SIDE_MIN_PX} to {PICTURE_SIDE_MAX_PX} pixels."
        ));
    }
    if references > PICTURE_REFERENCES_MAX as usize {
        return Err(format!(
            "At most {PICTURE_REFERENCES_MAX} references for one picture."
        ));
    }
    Ok(())
}

/// Each reference read from the agent's folder (a picture by content), then kept in the store
/// of files: none is kept when one of them is refused.
async fn kept_references(
    store: &WorkspaceStore,
    ctx: &ToolContext,
    references: &[String],
) -> Result<Vec<AssetHandle>, String> {
    let mut read = Vec::new();
    for rel in references {
        let file = handed_in(ctx, rel, None).await?;
        let mime =
            (file.probed.map(|p| p.mime)).ok_or_else(|| format!("'{rel}' is not a picture."))?;
        read.push((file, mime));
    }
    let mut kept = Vec::new();
    for (file, mime) in &read {
        kept.push(keep(store, ctx, file, mime).await?);
    }
    Ok(kept)
}

/// What an asking run is told: it ends here and runs again once the picture is in place.
const STOP_NOTE: &str =
    "Stop now. You will be run again when the person has handed in the picture.";

/// `ask_for_picture`: asks the person to make a picture (the way "by hand"), only in a work run
/// of a session's step or card. The request is kept with its open try and the run is told to
/// stop: it ends, and its unit waits without failing until the picture is handed in. Asked
/// again for a name its step and node asked for, the request kept is the answer and nothing is
/// stored: the picture handed in, or the stop again.
pub async fn ask_for_picture(store: &WorkspaceStore, ctx: &ToolContext, args: Value) -> ToolReply {
    answer(ask(store, ctx, args).await)
}

async fn ask(
    store: &WorkspaceStore,
    ctx: &ToolContext,
    args: Value,
) -> Result<AgentToolResult, String> {
    let (Some(session_id), Some(turn_id), InvocationKind::Work) =
        (&ctx.session_id, &ctx.turn_id, ctx.kind)
    else {
        return Err("ask_for_picture works only in a run of a session's step or card.".to_owned());
    };
    let worker = worker_for(ctx, AssetWay::ByHand)?;
    let config = &worker.config;
    // As in `make_picture`: the raw words only to refuse a key-shaped one, the masked ones kept.
    let asked: AskForPictureToolArgs = parse(args.clone())?;
    check_picture((&asked.prompt, None), asked.size, asked.references.len())?;
    let args: AskForPictureToolArgs = parse(mask_json_value(args))?;
    let name = safe_asset_name(&args.name).map_err(|e| e.to_string())?;
    // The ending comes with the picture handed in; the checks of the name do not depend on it.
    let path = target_path(config, AssetWay::ByHand, args.folder.as_ref(), &name, "png")?;
    let target_stem = path.strip_suffix(".png").unwrap_or(&path).to_owned();
    let db = store.db();
    let session = db.get_session(session_id, None).await.map_err(fail)?;
    let Some(session) = session.filter(|s| !is_ended(s.status)) else {
        return Err("This session has ended.".to_owned());
    };
    if waiting_in_run(store, ctx, &name).await? >= PICTURE_REQUESTS_PER_RUN_MAX {
        return Err(format!(
            "This run already waits for {PICTURE_REQUESTS_PER_RUN_MAX} pictures. {STOP_NOTE}"
        ));
    }
    try_left(store, ctx, config, &name).await?;
    let own = kept_references(store, ctx, &args.references).await?;
    let art = (session.launch_snapshot)
        .and_then(|s| s.art_direction)
        .unwrap_or_default();
    let references = references_for_picture(&art, own);
    let new = NewPictureRequest {
        session_id: session_id.clone(),
        turn_id: turn_id.clone(),
        card_id: ctx.card_id.clone(),
        run_id: ctx.run_id.clone(),
        node_id: ctx.node_id.clone(),
        invocation_id: ctx.invocation_id.clone(),
        agent_id: worker.agent_id.clone(),
        target_stem,
        name,
        prompt: args.prompt.trim().to_owned(),
        size: args.size,
        references,
        watch_folder: config.watch_folder.clone(),
    };
    let request = db.record_picture_request(new).await.map_err(fail)?;
    let PictureRequestState::Fulfilled { file, .. } = &request.state else {
        let note = Some(STOP_NOTE.to_owned());
        return Ok(AgentToolResult::Accepted { note });
    };
    let made = db.get_asset_try(&request.try_id).await.map_err(fail)?;
    let try_number = made.map_or(1, |t| t.try_number);
    Ok(AgentToolResult::AssetSaved {
        path: handed_in_path(&request, file),
        asset: file.clone(),
        try_number,
        tries_left: config.max_tries.get().saturating_sub(try_number),
        note: Some("The person made this picture: it is in place in your folder.".to_owned()),
    })
}

/// How many pictures the run waits for, other than `name` of this node (asked again, it is no
/// new request).
async fn waiting_in_run(
    store: &WorkspaceStore,
    ctx: &ToolContext,
    name: &str,
) -> Result<u32, String> {
    let waiting: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM picture_requests WHERE run_id = ?1 AND state = 'pending'
         AND NOT (node_id = ?2 AND name = ?3)",
    )
    .bind(ctx.run_id.as_str())
    .bind(ctx.node_id.as_str())
    .bind(name)
    .fetch_one(store.db().pool())
    .await
    .map_err(|err| err.to_string())?;
    Ok(u32::try_from(waiting).unwrap_or(u32::MAX))
}

/// Where a handed-in picture goes in the node's folder: its stem and the ending of its real type.
fn handed_in_path(request: &PictureRequest, file: &AssetHandle) -> String {
    let ending = usual_extension(&file.mime).map_or_else(String::new, |e| format!(".{e}"));
    format!("{}{ending}", request.target_stem)
}

/// Puts each picture the person handed in for a node at its place in the node's folder `dir`,
/// before its CLI starts; a file already there is left as it is. The first time, its try ends
/// taken with that file, which writes `asset_saved`. Fails on the first picture that cannot be
/// put in place.
pub(crate) async fn put_handed_in_pictures(
    store: &WorkspaceStore,
    dir: &Path,
    requests: &[PictureRequest],
) -> Result<(), String> {
    let db = store.db();
    for request in requests {
        let PictureRequestState::Fulfilled { file, .. } = &request.state else {
            continue;
        };
        let rel = handed_in_path(request, file);
        let at = checked(dir, &rel).await?;
        if tokio::fs::symlink_metadata(&at).await.is_err() {
            let put = store.asset_store().materialize(&file.hash, &at).await;
            put.map_err(|e| format!("The picture '{}' was not put in place: {e}", request.name))?;
        }
        let made = db.get_asset_try(&request.try_id).await.map_err(fail)?;
        if made.is_some_and(|t| t.taken.is_none()) {
            let taken = AssetTaken {
                relative_path: rel,
                candidates: vec![file.clone()],
                taken_index: 0,
                notice: None,
                at_utc_ms: now_utc_ms(),
                description: None,
                source_path: None,
                preview_file: None,
            };
            let made = db.finish_asset_try(&request.try_id, taken).await;
            let made = made.map_err(fail)?;
            crate::asset_collector::list_handed_in(store, dir, &made).await;
        }
    }
    Ok(())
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

/// Validates the syntax of an optional `source_path` (safe relative path, `/` separators,
/// portable name, bounded length, no control chars or secret patterns).
pub(crate) fn validate_source_path_syntax(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("source_path cannot be empty.".to_owned());
    }
    if trimmed.chars().any(|c| c.is_control() || c == '\\')
        || trimmed.chars().count() > ASSET_RELATIVE_PATH_MAX_CHARS as usize
        || !is_safe_relative_path(trimmed)
    {
        return Err(format!("'{trimmed}' is not a safe relative source_path."));
    }
    if detect_secret_pattern(trimmed).is_some() {
        return Err("source_path holds what looks like a key or a token. Take it out.".to_owned());
    }
    if let Some(reason) = portable_path_problem(trimmed) {
        let problem = AssetFileProblem::UnsafeName {
            path: trimmed.to_owned(),
            reason,
        };
        return Err(asset_problem_sentence(&problem));
    }
    Ok(trimmed.to_owned())
}

async fn validated_source_path(
    ctx: &ToolContext,
    raw: Option<&str>,
) -> Result<Option<String>, String> {
    let Some(trimmed) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let relative = relative_inside(&ctx.working_dir, trimmed).await?;
    let clean = validate_source_path_syntax(&relative)?;
    let at = checked(&ctx.working_dir, &clean).await?;
    let meta = tokio::fs::symlink_metadata(&at)
        .await
        .map_err(|_| format!("source_path '{clean}' is not a file in your folder."))?;
    if !meta.file_type().is_file() {
        return Err(format!("source_path '{clean}' is not a plain file."));
    }
    Ok(Some(clean))
}

async fn validated_preview_file(
    ctx: &ToolContext,
    raw: Option<&str>,
) -> Result<Option<(HandedIn, &'static str)>, String> {
    let Some(trimmed) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let file = handed_in(ctx, trimmed, None).await?;
    let mime = file
        .probed
        .map(|p| p.mime)
        .filter(|m| is_passive_raster_image_mime(m))
        .ok_or_else(|| {
            format!("preview_file '{trimmed}' must be a PNG, JPEG, GIF or WebP picture.")
        })?;
    Ok(Some((file, mime)))
}

/// Every check comes before anything is stored or written: the way, the name, the count, the
/// tries left, each file, optional source_path/preview_file and the place of the taken one.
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
    let description = description_of(args.description.as_deref())?;
    let source_path = validated_source_path(ctx, args.source_path.as_deref()).await?;
    let preview = validated_preview_file(ctx, args.preview_file.as_deref()).await?;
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
    let pick =
        choose_candidate(count, args.take, worker.supports_vision).map_err(|e| e.to_string())?;
    if open.is_none() {
        try_left(store, ctx, config, &name).await?;
    }
    let first = first_type(store, ctx, &name).await?;
    let output_path = output_path_for_way(&config.output_path, way).map_err(|e| e.to_string())?;
    let mut files: Vec<(HandedIn, &'static str)> = Vec::new();
    for rel in &args.files {
        let file = handed_in(ctx, rel, Some(output_path.as_str())).await?;
        if file.extension.is_empty() {
            return Err(format!(
                "'{rel}' needs an ending that says its type, like .png."
            ));
        }
        let size = u64::try_from(file.bytes.len()).unwrap_or(u64::MAX);
        let (probe, first) = (file.probed.as_ref(), first.as_deref());
        let mime = check_asset_file(&name, &file.extension, probe, first, size, accepted(ctx))
            .map_err(|e| e.to_string())?;
        // As the collector reads it: a text file (an SVG too) holding a key is not kept, since
        // the try's file is served as it is.
        let kind = file.probed.map_or(AssetKind::Binary, |p| p.kind);
        if read_for_a_key(mime, kind, size)
            && detect_secret_pattern(&String::from_utf8_lossy(&file.bytes)).is_some()
        {
            let path = rel.clone();
            return Err(asset_problem_sentence(&AssetFileProblem::HoldsAKey {
                path,
            }));
        }
        // Any candidate may be taken later in place of this one: all are of one type.
        if let Some(&(_, one)) = files.first()
            && one != mime
        {
            let (first, other) = (one.to_owned(), mime.to_owned());
            return Err(AssetRefusal::CandidateOfOtherType { first, other }.to_string());
        }
        files.push((file, mime));
    }
    let index = usize::try_from(pick.index).unwrap_or(usize::MAX);
    let Some((taken, mime)) = files.get(index) else {
        return Err(AssetRefusal::NoSuchCandidate { count }.to_string());
    };
    let extension = usual_extension(mime).map_or_else(|| taken.extension.clone(), str::to_owned);
    let path = target_path(config, way, args.folder.as_ref(), &name, &extension)?;
    let target = write_target(store, ctx, &path, &taken.bytes).await?;

    let mut candidates = Vec::new();
    for (file, mime) in &files {
        candidates.push(keep(store, ctx, file, mime).await?);
    }
    let preview_file = match &preview {
        Some((file, mime)) => Some(keep(store, ctx, file, mime).await?),
        None => None,
    };
    let written = atomic_write_bytes(&target, &taken.bytes).await;
    written.map_err(|err| format!("Could not write the file: {err}"))?;
    let id = if let Some(id) = open {
        id
    } else {
        let source = if way == AssetWay::Tool {
            AssetSource::Tool
        } else {
            AssetSource::Code
        };
        let new = new_try(ctx, worker, name, source);
        store.db().open_asset_try(new).await.map_err(fail)?.id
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
        description,
        source_path,
        preview_file,
    };
    let made = store
        .db()
        .finish_asset_try(&id, taken)
        .await
        .map_err(fail)?;
    crate::asset_collector::list_handed_in(store, &ctx.working_dir, &made).await;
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

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    #[tokio::test]
    async fn an_absolute_path_inside_the_folder_is_taken_as_its_relative_path() -> Result<(), String>
    {
        let dir = TempDir::new().map_err(|e| e.to_string())?;
        let root = dir.path().join("work");
        let outside = dir.path().join("elsewhere");
        for d in [root.join("assets/sprites"), outside.clone()] {
            std::fs::create_dir_all(&d).map_err(|e| e.to_string())?;
        }
        std::fs::write(root.join("assets/sprites/hero.png"), b"png").map_err(|e| e.to_string())?;
        let at = |p: &Path| p.to_string_lossy().into_owned();

        // Relative paths are left to the usual check; an absolute one inside is made relative,
        // also when written below the folder's real path (macOS: /var is /private/var).
        assert_eq!(
            relative_inside(&root, " assets/hero.png ").await?,
            "assets/hero.png"
        );
        let hero = root.join("assets/./sprites/hero.png");
        assert_eq!(
            relative_inside(&root, &at(&hero)).await?,
            "assets/sprites/hero.png"
        );
        let real = std::fs::canonicalize(&root).map_err(|e| e.to_string())?;
        let real_hero = real.join("assets/sprites/hero.png");
        assert_eq!(
            relative_inside(&root, &at(&real_hero)).await?,
            "assets/sprites/hero.png"
        );
        assert_eq!(
            checked(&root, &relative_inside(&root, &at(&hero)).await?).await?,
            root.join("assets/sprites/hero.png")
        );

        // Outside, out by `..`, or the folder itself: refused, naming the folder.
        let out = relative_inside(&root, &at(&outside.join("x.png"))).await;
        assert!(
            out.as_ref()
                .is_err_and(|e| e.contains("is not inside your folder")),
            "{out:?}"
        );
        let escape = format!("{}/assets/../../elsewhere/x.png", at(&root));
        assert!(relative_inside(&root, &escape).await.is_err());
        assert!(relative_inside(&root, &at(&root)).await.is_err());

        // A link inside the folder that points out is not followed: the usual check refuses it.
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside, root.join("assets/out"))
                .map_err(|e| e.to_string())?;
            std::fs::write(outside.join("secret.png"), b"no").map_err(|e| e.to_string())?;
            let linked = relative_inside(&root, &at(&root.join("assets/out/secret.png"))).await?;
            assert_eq!(linked, "assets/out/secret.png");
            let refused = checked(&root, &linked).await;
            assert!(
                refused.as_ref().is_err_and(|e| e.contains("symbolic link")),
                "{refused:?}"
            );
        }
        Ok(())
    }
}
