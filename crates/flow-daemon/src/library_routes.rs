//! HTTP routes for Library sources, items, local MCP servers, and plugin settings (HC1, HC2, HC8).

use crate::{
    agent_configs::*,
    custom_agents_routes::{CustomProfileSpec, build_custom_profile, save_custom_agent},
    definition_history::lock_definition_writes,
    definitions::*,
    error::*,
    library_db::{InstalledPluginExclusions, LibraryConfigStore},
    library_fetch::*,
    plugins_routes,
    projects_db::*,
    projects_routes::*,
    routes::AppState,
    workspace_stores::WorkspaceLookup,
};
use axum::{
    Json, Router,
    extract::{Path as AxumPath, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{delete, get, post, put},
};
use flow_contracts::*;
use flow_engine::{agent_profile_rules::validate_env_names, library_scan::*};
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    path::{Path, PathBuf},
};

#[derive(Deserialize)]
struct Pq {
    project_id: Option<ProjectId>,
}
#[derive(Deserialize)]
struct PlugBody {
    enabled: Option<bool>,
    settings: Value,
    project_id: Option<ProjectId>,
}

struct RouteErr(Response);
impl IntoResponse for RouteErr {
    fn into_response(self) -> Response {
        self.0
    }
}
impl<E: Into<DaemonError>> From<E> for RouteErr {
    fn from(e: E) -> Self {
        Self(e.into().into_response())
    }
}
impl From<Spec002ApiError> for RouteErr {
    fn from(e: Spec002ApiError) -> Self {
        Self(e.into_response())
    }
}
impl From<ProjectsDbError> for RouteErr {
    fn from(e: ProjectsDbError) -> Self {
        Self(Spec002ApiError::from(e).into_response())
    }
}
type Res<T> = Result<T, RouteErr>;
type HCaps = (
    Vec<HarnessDescriptor>,
    BTreeMap<HarnessId, HarnessCapabilities>,
);

fn fve(f: &str, c: &str, m: impl Into<String>) -> FieldValidationError {
    FieldValidationError {
        field: f.into(),
        code: c.into(),
        message: m.into(),
    }
}
fn fv(f: &str, c: &str, m: impl Into<String>) -> RouteErr {
    DaemonError::FieldValidation(vec![fve(f, c, m)]).into()
}
fn seg(s: &str, f: &str, c: &str) -> Res<()> {
    let ch = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.');
    let ok = !s.is_empty() && !matches!(s, "." | "..") && s.bytes().all(ch);
    ok.then_some(()).ok_or_else(|| fv(f, c, "Bad id"))
}
fn git_ov(h: &HeaderMap) -> Res<Option<String>> {
    let Some(v) = h.get("x-prometheon-test-git-origin") else {
        return Ok(None);
    };
    let r = v
        .to_str()
        .map_err(|_| fv("header", "bad", "Non-UTF8"))?
        .trim();
    let p = Path::new(r);
    if r.is_empty() || r.starts_with('-') || !p.is_absolute() || !p.is_dir() {
        return Err(fv("header", "bad", "Bad origin"));
    }
    Ok(Some(r.into()))
}
fn h_caps(st: &AppState) -> HCaps {
    let d = st.harness_registry.descriptors();
    let m = d
        .iter()
        .map(|x| (x.harness_id.clone(), x.capabilities))
        .collect();
    (d, m)
}
async fn wss_for(st: &AppState, pid: Option<&ProjectId>) -> Res<Vec<WorkspaceListEntry>> {
    let Some(id) = pid else {
        return Ok(st.db.list_workspaces().await?);
    };
    let msg = format!("Project '{id}' not found");
    let e = st
        .db
        .get_workspace(id)
        .await?
        .ok_or(DaemonError::NotFound(msg))?;
    Ok(vec![e])
}
fn dir_ro(s: &LibrarySourceRecord, wss: &[WorkspaceListEntry]) -> Option<PathBuf> {
    if s.kind == LibrarySourceKind::GitHub {
        return wss.iter().find_map(|e| {
            WorkspacePaths::of(&e.root_path)
                .library_source_dir(&s.id)
                .filter(|d| d.is_dir())
        });
    }
    (s.kind != LibrarySourceKind::LocalMcp)
        .then(|| PathBuf::from(&s.location))
        .filter(|p| p.is_dir())
}
async fn agents_ro(st: &AppState, wss: &[WorkspaceListEntry]) -> Res<Vec<AgentProfile>> {
    let mut out = st.db.list_agents().await?;
    for e in wss {
        if let WorkspaceLookup::Open(ws) = st.workspaces.lookup(&e.root_path).await? {
            out.extend(ws.db().list_project_agents(&e.id).await?);
        }
    }
    Ok(out)
}
fn find_src(
    st: &AppState,
    raw: &str,
) -> Res<(LibraryConfigStore, LibrarySourceId, LibrarySourceRecord)> {
    seg(raw, "source_id", "bad_id")?;
    let (sid, store) = (
        LibrarySourceId::new(raw),
        LibraryConfigStore::new(&st.data_dir),
    );
    let msg = format!("Source '{sid}' not found");
    let cfg = store.load()?;
    refuse_installed_plugin_source(&cfg, &sid)?;
    let src = cfg
        .sources
        .into_iter()
        .find(|s| s.id == sid)
        .ok_or(DaemonError::NotFound(msg))?;
    Ok((store, sid, src))
}
/// An installed plugin's source (EPC-024) is managed from `/api/plugins` only: the legacy source
/// routes never update, replace or delete it.
fn refuse_installed_plugin_source(
    cfg: &LibrarySourcesConfigFile,
    sid: &LibrarySourceId,
) -> Res<()> {
    let installed = InstalledPluginExclusions::of(cfg).source_ids;
    if (installed.iter()).any(|s| s.as_str().eq_ignore_ascii_case(sid.as_str())) {
        let detail = "this source belongs to an installed plugin; manage it from Plugins";
        return Err(Spec002ApiError::conflict(detail, vec![]).into());
    }
    Ok(())
}
fn merged_srcs(st: &AppState) -> Res<(Vec<LocalMcpServerConfig>, Vec<LibrarySourceRecord>)> {
    let store = LibraryConfigStore::new(&st.data_dir);
    let (cfg, b) = (store.load()?, store.discover_builtin_plugin_sources());
    let bids: HashSet<_> = b.iter().map(|(s, _)| &s.id).collect();
    let installed = InstalledPluginExclusions::of(&cfg);
    let mut out: Vec<_> = cfg
        .sources
        .into_iter()
        .filter(|s| !bids.contains(&s.id) && !installed.source_ids.contains(&s.id))
        .collect();
    out.extend(b.into_iter().map(|(s, _)| s));
    Ok((cfg.local_mcp_servers, out))
}
async fn list_sources(State(st): State<AppState>) -> Res<Json<Vec<LibrarySourceRecord>>> {
    Ok(Json(merged_srcs(&st)?.1))
}
async fn preview_source(
    State(st): State<AppState>,
    h: HeaderMap,
    Json(req): Json<PreviewLibrarySourceRequest>,
) -> Res<Json<LibraryScanPreview>> {
    ensure_no_secret(&req)?;
    let (ov, (d, c)) = (git_ov(&h)?, h_caps(&st));
    Ok(Json(
        preview_library_source(&req.location, &d, &c, ov.as_deref()).await?,
    ))
}
async fn create_templates(st: &AppState, tpls: &[String]) -> Res<()> {
    if tpls.is_empty() {
        return Ok(());
    }
    let _g = lock_definition_writes().await;
    let mut names = HashSet::new();
    for a in st.db.list_agents().await? {
        names.insert(a.name.trim().to_lowercase());
    }
    let (descs, det) = (
        st.harness_registry.descriptors(),
        st.detection_cache.get().await,
    );
    let set_h = crate::preferences_routes::chosen_default_harness(st).await;
    let inst = |x: &&HarnessDescriptor| {
        det.iter()
            .any(|k| k.installed && k.harness_id == x.harness_id)
    };
    let d = set_h
        .and_then(|id| descs.iter().find(|x| x.harness_id == id))
        .or_else(|| descs.iter().find(inst))
        .or(descs.first())
        .ok_or_else(|| DaemonError::Unprocessable("No harnesses.".into()))?;
    let def_m = d.models.first().map(|m| m.id.clone());
    let model = d
        .default_model
        .clone()
        .or(def_m)
        .unwrap_or_else(|| "default".into());
    let (reg, ts, mut profiles) = (st.harness_registry.as_ref(), now_utc_ms(), vec![]);
    fn bad_tpl<E>(_: E) -> RouteErr {
        fv("selected_item_ids", "bad_tpl", "Bad template")
    }
    for raw in tpls {
        let mut c: AgentConfigFile = serde_json::from_str(raw).map_err(bad_tpl)?;
        ensure_no_secret(&c)?;
        if !names.insert(c.name.trim().to_lowercase()) {
            return Err(ProjectsDbError::DuplicateAgentName.into());
        }
        (c.agent_id, c.backing_kind) = (AgentId::generate(), Some(AgentBackingKind::ConfigFile));
        (c.provider, c.harness_class) = (d.harness_id.clone(), d.harness_class.clone());
        (c.model, c.effort) = (model.clone(), None);
        c.output_contract = OutputContract::Text {
            expected_files: vec![],
        };
        profiles.push(agent_profile_from_config_file(&c, reg, ts).map_err(bad_tpl)?);
    }
    for p in &profiles {
        persist_global_agent_profile_file_first(&st.db, &st.data_dir, p, reg, false, None).await?;
    }
    Ok(())
}
async fn create_custom_agents(
    st: &AppState,
    specs: &[(LibraryItemId, String, PathBuf, String)],
) -> Res<()> {
    if specs.is_empty() {
        return Ok(());
    }
    let _g = lock_definition_writes().await;
    let mut names: HashSet<_> = st
        .db
        .list_agents()
        .await?
        .into_iter()
        .map(|a| a.name.trim().to_lowercase())
        .collect();
    let ts = now_utc_ms();
    let mut profiles = Vec::with_capacity(specs.len());
    for (id, rel, path, code) in specs {
        let p = build_custom_profile(CustomProfileSpec {
            id: AgentId::generate(),
            project_id: None,
            source_path: path.clone(),
            code,
            approved_hash: None,
            enabled: false,
            library_item_id: Some(id.clone()),
            entry_rel_path: Some(rel.clone()),
            ts,
        })?;
        if !names.insert(p.name.trim().to_lowercase()) {
            return Err(ProjectsDbError::DuplicateAgentName.into());
        }
        profiles.push(p);
    }
    for p in &profiles {
        save_custom_agent(st, None, p, false).await?;
    }
    Ok(())
}
async fn disable_source_custom_agents(
    st: &AppState,
    sid: &LibrarySourceId,
    wss: &[WorkspaceListEntry],
) -> Res<()> {
    let _g = lock_definition_writes().await;
    let pfx = format!("{sid}--");
    let mut targets: Vec<_> = st
        .db
        .list_agents()
        .await?
        .into_iter()
        .map(|a| (None, a))
        .collect();
    for e in wss {
        if let WorkspaceLookup::Open(ws) = st.workspaces.lookup(&e.root_path).await? {
            targets.extend(
                ws.db()
                    .list_project_agents(&e.id)
                    .await?
                    .into_iter()
                    .map(|a| (Some(e.clone()), a)),
            );
        }
    }
    for (entry_opt, mut a) in targets {
        if let AgentRuntimeConfig::CustomProgram {
            library_item_id: Some(ref lid),
            ref mut enabled,
            ref mut approved_hash,
            ..
        } = a.runtime
            && lid.as_str().starts_with(&pfx)
        {
            (*enabled, *approved_hash) = (false, None);
            a.updated_at_utc_ms = now_utc_ms().max(a.created_at_utc_ms.saturating_add(1));
            save_custom_agent(st, entry_opt.as_ref(), &a, true).await?;
        }
    }
    Ok(())
}
async fn install_source(
    State(st): State<AppState>,
    AxumPath(raw): AxumPath<String>,
    Query(q): Query<Pq>,
    h: HeaderMap,
    Json(req): Json<InstallLibrarySourceRequest>,
) -> Res<Json<LibrarySourceRecord>> {
    seg(&raw, "source_id", "bad_id")?;
    if raw.to_ascii_lowercase().starts_with("src_plugin_") {
        return Err(fv(
            "source_id",
            "reserved_id",
            "src_plugin_ ids belong to installed plugins.",
        ));
    }
    let sid = LibrarySourceId::new(raw.as_str());
    refuse_installed_plugin_source(&LibraryConfigStore::new(&st.data_dir).load()?, &sid)?;
    ensure_no_secret(&req)?;
    let bad_c =
        |c: &str| c.trim().is_empty() || c.starts_with('-') || c.contains(char::is_whitespace);
    if req.pinned_commit.as_deref().is_some_and(bad_c) {
        return Err(fv("pinned_commit", "bad", "Bad commit"));
    }
    let parsed = parse_library_location(&req.location).map_err(|m| fv("location", "bad_loc", m))?;
    if parsed.kind == LibrarySourceKind::LocalMcp {
        return Err(fv("location", "bad_loc", "Invalid kind"));
    }
    let (ov, (descs, caps)) = (git_ov(&h)?, h_caps(&st));
    let loc = parsed
        .local_path
        .unwrap_or_else(|| req.location.trim().into());
    let rec = LibrarySourceRecord {
        id: LibrarySourceId::new(raw),
        kind: parsed.kind,
        location: loc,
        subpath: parsed.subpath,
        git_ref: parsed.git_ref,
        pinned_commit: req.pinned_commit,
        enabled_item_ids: req.selected_item_ids.clone(),
        added_at_utc_ms: now_utc_ms(),
    };
    let root = if rec.kind == LibrarySourceKind::GitHub {
        let mut r = None;
        for e in wss_for(&st, q.project_id.as_ref()).await? {
            if e.root_path.is_dir() {
                let wp = WorkspacePaths::of(&e.root_path);
                r.get_or_insert(ensure_workspace_source_dir(&wp, &rec, ov.as_deref()).await?);
            }
        }
        r
    } else {
        let d = PathBuf::from(&rec.location);
        if !d.is_dir() {
            return Err(fv("location", "not_found", "Missing dir"));
        }
        Some(d)
    };
    let sel: HashSet<_> = req.selected_item_ids.iter().collect();
    if !sel.is_empty() {
        let (mut tpls, mut custom) = (vec![], vec![]);
        if let Some(d) = root {
            let scan_root = rec
                .subpath
                .as_deref()
                .map_or_else(|| d.clone(), |s| d.join(s));
            let files = walk_library_files(&d, rec.subpath.as_deref())?.0;
            for it in scan_library_tree(&rec.id, &files, &descs, &caps).0 {
                if !sel.contains(&it.id) {
                    continue;
                }
                let text = files
                    .iter()
                    .find(|f| f.rel_path == it.rel_path)
                    .and_then(|f| f.content.clone());
                if it.kind == LibraryItemKind::AgentTemplate {
                    tpls.extend(text);
                } else if it.kind == LibraryItemKind::CustomAgent {
                    let code = text.ok_or_else(|| {
                        fv(
                            "selected_item_ids",
                            "unreadable",
                            "Missing custom agent source",
                        )
                    })?;
                    custom.push((
                        it.id,
                        it.rel_path.clone(),
                        scan_root.join(&it.rel_path),
                        code,
                    ));
                }
            }
        } else {
            let prev = preview_library_source(&req.location, &descs, &caps, ov.as_deref()).await?;
            for it in prev.items {
                let tail = it.id.as_str().split_once("--").map_or("", |(_, r)| r);
                let alt = LibraryItemId::new(format!("{}--{tail}", rec.id));
                if !(sel.contains(&it.id) || sel.contains(&alt)) {
                    continue;
                }
                if it.kind == LibraryItemKind::AgentTemplate {
                    tpls.extend(it.content_preview);
                } else if it.kind == LibraryItemKind::CustomAgent {
                    return Err(fv(
                        "selected_item_ids",
                        "no_workspace",
                        "Workspace required",
                    ));
                }
            }
        }
        create_templates(&st, &tpls).await?;
        create_custom_agents(&st, &custom).await?;
    }
    LibraryConfigStore::new(&st.data_dir).upsert_source(rec.clone())?;
    Ok(Json(rec))
}
async fn update_source(
    State(st): State<AppState>,
    AxumPath(raw): AxumPath<String>,
    Query(q): Query<Pq>,
    h: HeaderMap,
    Json(req): Json<UpdateLibrarySourceRequest>,
) -> Res<Json<LibraryUpdateDiff>> {
    let (store, sid, mut src) = find_src(&st, &raw)?;
    let (ov, (descs, caps), wss) = (
        git_ov(&h)?,
        h_caps(&st),
        wss_for(&st, q.project_id.as_ref()).await?,
    );
    let has_g = |ws: &WorkspacePaths| {
        ws.library_source_dir(&sid)
            .is_some_and(|d| d.join(".git").exists())
    };
    let primary = if src.kind == LibrarySourceKind::GitHub {
        wss.iter()
            .map(|e| WorkspacePaths::of(&e.root_path))
            .find(has_g)
            .or_else(|| {
                wss.iter()
                    .find(|e| e.root_path.is_dir())
                    .map(|e| WorkspacePaths::of(&e.root_path))
            })
            .ok_or_else(|| DaemonError::Unprocessable("No workspace.".into()))?
    } else {
        WorkspacePaths::of(Path::new(&src.location))
    };
    let diff = compute_source_update_diff(
        &store,
        &primary,
        &mut src,
        req.apply,
        &descs,
        &caps,
        ov.as_deref(),
    )
    .await?;
    if req.apply {
        if src.kind == LibrarySourceKind::GitHub {
            for e in &wss {
                let ws = WorkspacePaths::of(&e.root_path);
                if ws.workspace_root != primary.workspace_root && has_g(&ws) {
                    let _ = ensure_workspace_source_dir(&ws, &src, ov.as_deref()).await?;
                }
            }
        }
        disable_source_custom_agents(&st, &sid, &wss).await?;
    }
    Ok(Json(diff))
}
async fn delete_source(
    State(st): State<AppState>,
    AxumPath(raw): AxumPath<String>,
) -> Res<StatusCode> {
    let _g = lock_definition_writes().await;
    let (store, sid, src) = find_src(&st, &raw)?;
    let (wss, (descs, caps)) = (st.db.list_workspaces().await?, h_caps(&st));
    let mut ids: HashSet<_> = src.enabled_item_ids.iter().map(|i| i.0.clone()).collect();
    if let Some(d) = dir_ro(&src, &wss)
        && let Ok((f, _)) = walk_library_files(&d, src.subpath.as_deref())
    {
        for i in scan_library_tree(&sid, &f, &descs, &caps).0 {
            ids.insert(i.id.0);
        }
    }
    let pfx = format!("{sid}--");
    let mut refs = BTreeSet::new();
    for a in agents_ro(&st, &wss).await? {
        if let AgentRuntimeConfig::CliHarness { tools, .. } = &a.runtime
            && tools
                .library_item_ids
                .iter()
                .any(|l| ids.contains(l) || l.starts_with(&pfx))
        {
            refs.insert(a.name);
        } else if let AgentRuntimeConfig::CustomProgram {
            library_item_id: Some(l),
            ..
        } = &a.runtime
            && (ids.contains(l.as_str()) || l.as_str().starts_with(&pfx))
        {
            refs.insert(a.name);
        }
    }
    if !refs.is_empty() {
        let j = refs.into_iter().collect::<Vec<_>>().join(", ");
        let body = ApiErrorResponse {
            code: "SOURCE_IN_USE".into(),
            message: format!("Source '{sid}' referenced by agents: {j}"),
            validation_errors: vec![],
            fields: Some(vec![fve("referencing_agents", "in_use", j)]),
        };
        return Err(RouteErr((StatusCode::CONFLICT, Json(body)).into_response()));
    }
    store.remove_source(&sid)?;
    for e in wss {
        if let Some(d) = WorkspacePaths::of(&e.root_path).library_source_dir(&sid) {
            let _ = tokio::fs::remove_dir_all(&d).await;
        }
    }
    Ok(StatusCode::NO_CONTENT)
}
fn count_agent_library_usage(agents: Vec<AgentProfile>) -> BTreeMap<String, u32> {
    let mut counts: BTreeMap<String, u32> = BTreeMap::new();
    for a in agents {
        match a.runtime {
            AgentRuntimeConfig::CliHarness { mut tools, .. } => {
                tools.library_item_ids.sort_unstable();
                tools.library_item_ids.dedup();
                for lid in tools.library_item_ids {
                    *counts.entry(lid).or_insert(0) += 1;
                }
            }
            AgentRuntimeConfig::CustomProgram {
                library_item_id: Some(l),
                ..
            } => {
                *counts.entry(l.0).or_insert(0) += 1;
            }
            AgentRuntimeConfig::CustomProgram {
                library_item_id: None,
                ..
            } => {}
        }
    }
    counts
}

async fn collect_items_ro(
    st: &AppState,
    pid: Option<&ProjectId>,
    target: Option<&LibraryItemId>,
) -> Res<Vec<LibraryScannedItem>> {
    let (wss, (descs, caps)) = (wss_for(st, pid).await?, h_caps(st));
    let mut p_plug = HashSet::new();
    if pid.is_some()
        && let Some(e) = wss.first()
        && let Ok(r) =
            tokio::fs::read_to_string(WorkspacePaths::of(&e.root_path).settings_file).await
        && let Ok(p) = serde_json::from_str::<ProjectSettingsFile>(&r)
    {
        p_plug.extend(p.enabled_plugins);
    }
    let counts = count_agent_library_usage(agents_ro(st, &wss).await?);
    let (cfg_mcps, srcs) = merged_srcs(st)?;
    let installed = InstalledPluginExclusions::of(&LibraryConfigStore::new(&st.data_dir).load()?);
    let mut items = Vec::new();
    for src in srcs {
        let Some(dir) = dir_ro(&src, &wss) else {
            continue;
        };
        let Ok((files, _)) = walk_library_files(&dir, src.subpath.as_deref()) else {
            continue;
        };
        let en: HashSet<_> = src.enabled_item_ids.iter().collect();
        for mut it in scan_library_tree(&src.id, &files, &descs, &caps).0 {
            if installed.excludes(&it.source_id, it.plugin_manifest.as_ref()) {
                continue;
            }
            it.enabled = en.contains(&it.id)
                || it
                    .plugin_manifest
                    .as_ref()
                    .is_some_and(|m| p_plug.contains(&m.plugin_id));
            it.usage_count = counts.get(it.id.as_str()).copied().unwrap_or(0);
            if target == Some(&it.id) && it.kind != LibraryItemKind::McpServer {
                let c = if it.kind == LibraryItemKind::Plugin {
                    it.plugin_manifest
                        .as_ref()
                        .and_then(|m| serde_json::to_string_pretty(m).ok())
                } else {
                    files
                        .iter()
                        .find(|f| f.rel_path == it.rel_path)
                        .and_then(|f| f.content.clone())
                };
                it.content_preview = c.or(it.content_preview);
            }
            items.push(it);
        }
    }
    let sup: Vec<_> = descs
        .iter()
        .map(|d| compute_cli_support(LibraryItemKind::McpServer, &d.harness_id, &d.capabilities))
        .collect();
    for m in cfg_mcps {
        items.push(LibraryScannedItem {
            rel_path: format!("local-mcp/{}", m.id),
            usage_count: counts.get(m.id.as_str()).copied().unwrap_or(0),
            content_preview: Some(format!("{} {}", m.command, m.args.join(" ")).trim().into()),
            id: m.id,
            source_id: LibrarySourceId::new("local_mcp"),
            kind: LibraryItemKind::McpServer,
            name: m.name,
            description: format!("Local MCP ({})", m.command),
            env_names: m.env_names,
            warnings: vec![LibraryWarningKind::RunsLocalProcess],
            enabled: m.enabled,
            cli_support: sup.clone(),
            plugin_manifest: None,
        });
    }
    Ok(items)
}
async fn list_items(
    State(st): State<AppState>,
    Query(q): Query<Pq>,
) -> Res<Json<Vec<LibraryScannedItem>>> {
    Ok(Json(
        collect_items_ro(&st, q.project_id.as_ref(), None).await?,
    ))
}
async fn get_item(
    State(st): State<AppState>,
    AxumPath(raw): AxumPath<String>,
    Query(q): Query<Pq>,
) -> Res<Json<LibraryScannedItem>> {
    let id = LibraryItemId::new(raw);
    let item = collect_items_ro(&st, q.project_id.as_ref(), Some(&id))
        .await?
        .into_iter()
        .find(|i| i.id == id);
    item.map(Json)
        .ok_or_else(|| DaemonError::NotFound(format!("Item '{id}' not found")).into())
}
async fn list_local_mcp(State(st): State<AppState>) -> Res<Json<Vec<LocalMcpServerConfig>>> {
    Ok(Json(
        LibraryConfigStore::new(&st.data_dir)
            .load()?
            .local_mcp_servers,
    ))
}
async fn put_local_mcp(
    State(st): State<AppState>,
    Json(servers): Json<Vec<LocalMcpServerConfig>>,
) -> Res<Json<Vec<LocalMcpServerConfig>>> {
    ensure_no_secret(&servers)?;
    let mut seen = HashSet::new();
    for (i, s) in servers.iter().enumerate() {
        seg(s.id.as_str(), &format!("servers[{i}].id"), "bad_id")?;
        if !seen.insert(&s.id)
            || s.name.trim().is_empty()
            || s.command.trim().is_empty()
            || s.command.trim().starts_with('-')
        {
            return Err(fv("servers", "invalid", "Invalid MCP server"));
        }
        let errs = validate_env_names(&s.env_names);
        if !errs.is_empty() {
            return Err(DaemonError::FieldValidation(errs).into());
        }
    }
    let cfg = LibraryConfigStore::new(&st.data_dir).replace_local_mcps(servers)?;
    Ok(Json(cfg.local_mcp_servers))
}
/// The older settings route: settings and, for an installed plugin, enablement go through the
/// same code as `/api/plugins/{id}/settings` and `/enablement`. For a plugin with no install
/// record `enabled` is kept as a legacy entry, which never turns the plugin on by itself.
async fn put_plugin_settings(
    State(st): State<AppState>,
    AxumPath(pid_s): AxumPath<String>,
    Json(req): Json<PlugBody>,
) -> Res<StatusCode> {
    seg(&pid_s, "plugin_id", "bad_plugin_id")?;
    ensure_no_secret(&req.settings)?;
    let Value::Object(map) = req.settings else {
        return Err(fv("settings", "bad", "Must be object"));
    };
    let scope = match &req.project_id {
        Some(pid) => PluginEnablementScope::Project {
            workspace: wss_for(&st, Some(pid)).await?[0].root_path.clone(),
        },
        None => PluginEnablementScope::App,
    };
    // A request that will be refused writes nothing: the turn-on check runs before the
    // settings are saved.
    if req.enabled == Some(true) && plugins_routes::is_installed(&st, &pid_s)? {
        plugins_routes::ensure_can_turn_on(&st, &pid_s, &scope).await?;
    }
    let settings = map.into_iter().collect();
    let set = SetPluginSettingsRequest {
        scope: scope.clone(),
        settings,
    };
    plugins_routes::set_plugin_settings(&st, &pid_s, set).await?;
    let Some(en) = req.enabled else {
        return Ok(StatusCode::NO_CONTENT);
    };
    if plugins_routes::is_installed(&st, &pid_s)? {
        let enabled = Some(en);
        let req = SetPluginEnablementRequest { scope, enabled };
        plugins_routes::set_plugin_enablement(&st, &pid_s, &req).await?;
    } else if let PluginEnablementScope::Project { workspace } = scope {
        plugins_routes::edit_project_settings(&st, &workspace, |ps| {
            ps.enabled_plugins.retain(|p| p != &pid_s);
            if en {
                ps.enabled_plugins.push(pid_s);
            }
        })
        .await?;
    } else {
        let store = LibraryConfigStore::new(&st.data_dir);
        for it in collect_items_ro(&st, None, None).await? {
            let hit = it
                .plugin_manifest
                .as_ref()
                .is_some_and(|m| m.plugin_id == pid_s);
            let mut srcs = store.discover_builtin_plugin_sources().into_iter();
            if hit && let Some((mut s, _)) = srcs.find(|(s, _)| s.id == it.source_id) {
                s.enabled_item_ids.retain(|x| x != &it.id);
                if en {
                    s.enabled_item_ids.push(it.id);
                }
                store.upsert_source(s)?;
                break;
            }
        }
    }
    Ok(StatusCode::NO_CONTENT)
}

/// Validates non-empty `tools.library_item_ids` against registered library items for agent creation/update.
pub(crate) async fn check_agent_lib_ids(
    st: &AppState,
    pid: Option<&ProjectId>,
    rt: &AgentRuntimeConfig,
) -> Result<(), Spec002ApiError> {
    let AgentRuntimeConfig::CliHarness { tools, .. } = rt else {
        return Ok(());
    };
    if tools.library_item_ids.is_empty() {
        return Ok(());
    }
    let items = collect_items_ro(st, pid, None)
        .await
        .map_err(|_| Spec002ApiError::internal("Lookup failed"))?;
    let known: HashSet<_> = items.into_iter().map(|i| i.id.0).collect();
    let (f, c) = ("tools.library_item_ids", "unknown_library_item");
    let errs: Vec<_> = tools
        .library_item_ids
        .iter()
        .filter(|id| !known.contains(id.as_str()))
        .map(|id| fve(f, c, format!("Unknown '{id}'")))
        .collect();
    if errs.is_empty() {
        Ok(())
    } else {
        Err(agent_validation_error(errs))
    }
}
/// Sub-router for all `/api/library/*` endpoints.
pub fn library_router() -> Router<AppState> {
    let ps = "/library/plugins/{plugin_id}/settings";
    Router::new()
        .route("/library/sources", get(list_sources).post(preview_source))
        .route("/library/sources/{id}/install", post(install_source))
        .route("/library/sources/{id}/update", post(update_source))
        .route("/library/sources/{id}", delete(delete_source))
        .route("/library/items", get(list_items))
        .route("/library/items/{id}", get(get_item))
        .route("/library/local-mcp", get(list_local_mcp).put(put_local_mcp))
        .route(ps, put(put_plugin_settings))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cli_agent(id: &str, library_item_ids: Vec<&str>) -> AgentProfile {
        AgentProfile {
            id: AgentId::new(id),
            project_id: None,
            name: id.to_owned(),
            role: "builder".to_owned(),
            avatar_cas_hash: None,
            runtime: AgentRuntimeConfig::CliHarness {
                provider: HarnessId::new("claude"),
                model: String::new(),
                effort: None,
                system_prompt: String::new(),
                main_prompt: String::new(),
                tools: ToolPermissions {
                    read: true,
                    edit: false,
                    shell: false,
                    web: false,
                    library_item_ids: library_item_ids.into_iter().map(str::to_owned).collect(),
                },
                asset_worker: None,
            },
            output_contract: OutputContract::Any,
            budgets: InvocationBudgets {
                timeout_secs: std::num::NonZeroU32::MIN,
                max_turns: None,
                max_consults: None,
            },
            ui_meta: None,
            loop_guard: None,
            created_at_utc_ms: 0,
            updated_at_utc_ms: 0,
            archived_at_utc_ms: None,
            deleted_at_utc_ms: None,
        }
    }

    #[test]
    fn duplicate_library_ids_on_one_agent_count_once() {
        let agents = vec![
            cli_agent("a1", vec!["src--skill", "src--skill", "src--rule"]),
            cli_agent("a2", vec!["src--skill"]),
        ];
        let counts = count_agent_library_usage(agents);
        assert_eq!(counts.get("src--skill"), Some(&2));
        assert_eq!(counts.get("src--rule"), Some(&1));
    }
}
