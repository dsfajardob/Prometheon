#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! Host modules (PLUGHOST-04, D-073): first-party features compiled into the daemon that stay
//! dormant until an installed, approved and compatible plugin naming them (`host_module`) is on.
//! The registry below is the one list of modules. Every request under `/api/modules/{module id}`
//! passes one gate first; a module's tools reach an agent only through the tool service and only
//! where its plugin is on for that node; its session hook runs only where its plugin is on. A
//! module keeps its records in files in its plugin's data folder, read here without creating
//! anything or following a symlink; it adds no table to any store.

#[cfg(feature = "test-support")]
pub mod test_module;

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
};

use axum::{
    Router,
    extract::{Query, Request, State},
    http::StatusCode,
    middleware::{self, Next},
    response::{IntoResponse, Response},
};
use flow_contracts::{
    InstalledPluginRecord, LibrarySourcesConfigFile, NodeId, PluginEnablementScope,
    PluginHostModuleId, PluginId, PluginRefusal, ProjectId, RunId, SessionId, WorkspacePaths,
    traits::{HostModuleScope, HostModuleToolSpec, PluginHostModule},
};
use serde::Deserialize;
use serde_json::Value;

use crate::{
    error::Spec002ApiError,
    library_db::LibraryConfigStore,
    plugin_host_routes::{ReadErr, effective_at, read_capped, safe_segments},
    plugins_routes::ensure_can_turn_on,
    routes::AppState,
};

/// A host module as this daemon mounts it.
pub type DaemonHostModule = dyn PluginHostModule<Routes = Router<AppState>>;

/// Every module compiled into this daemon: none ships yet (a first-party module is listed here),
/// so only the test build has one.
fn compiled_modules() -> Vec<Arc<DaemonHostModule>> {
    test_modules()
}

#[cfg(feature = "test-support")]
fn test_modules() -> Vec<Arc<DaemonHostModule>> {
    vec![Arc::new(test_module::TestRecordsModule)]
}

#[cfg(not(feature = "test-support"))]
const fn test_modules() -> Vec<Arc<DaemonHostModule>> {
    Vec::new()
}

/// The ids a manifest's `host_module` may name and stay compatible.
pub(crate) fn known_module_ids() -> Vec<PluginHostModuleId> {
    compiled_modules().iter().map(|m| m.module_id()).collect()
}

/// A plugin that names a module and is on for a node: `(plugin, module)`.
type Offer = (PluginId, PluginHostModuleId);

/// The daemon's host modules, built once at start, and the modules offered to each live node.
#[derive(Default)]
pub struct HostModuleRegistry {
    modules: Vec<Arc<DaemonHostModule>>,
    offered: Mutex<HashMap<(RunId, NodeId), Vec<Offer>>>,
}

impl HostModuleRegistry {
    #[must_use]
    pub fn compiled() -> Self {
        Self {
            modules: compiled_modules(),
            offered: Mutex::default(),
        }
    }

    fn get(&self, id: &str) -> Option<&Arc<DaemonHostModule>> {
        self.modules.iter().find(|m| m.module_id().as_str() == id)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<(RunId, NodeId), Vec<Offer>>> {
        self.offered.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Offers the node the modules its effective plugins name (`(plugin, its host_module)`);
    /// a module this daemon does not have, or a plugin naming none, offers nothing.
    pub fn offer(&self, run: &RunId, node: &NodeId, on: &[(PluginId, Option<PluginHostModuleId>)]) {
        let offers: Vec<Offer> = (on.iter())
            .filter_map(|(p, m)| Some((p.clone(), m.clone()?)))
            .filter(|(_, m)| self.get(m.as_str()).is_some())
            .collect();
        if !offers.is_empty() {
            self.lock().insert((run.clone(), node.clone()), offers);
        }
    }

    /// Ends every offer of a run.
    pub fn withdraw(&self, run: &RunId) {
        self.lock().retain(|(r, _), _| r != run);
    }

    /// The modules offered to a node, with the plugin that turned each on.
    fn offered_to(&self, run: &RunId, node: &NodeId) -> Vec<(PluginId, Arc<DaemonHostModule>)> {
        let offers = self.lock().get(&(run.clone(), node.clone())).cloned();
        (offers.into_iter().flatten())
            .filter_map(|(p, m)| Some((p, Arc::clone(self.get(m.as_str())?))))
            .collect()
    }

    /// The module tools offered to a node.
    #[must_use]
    pub fn tool_specs(&self, run: &RunId, node: &NodeId) -> Vec<HostModuleToolSpec> {
        (self.offered_to(run, node).iter())
            .flat_map(|(_, m)| m.tool_specs())
            .collect()
    }

    /// Runs an offered module tool for a node of the workspace at `root`; `None` when no
    /// module offered to the node has a tool of that name. `Ok((payload, is_error))`.
    pub async fn call_tool(
        &self,
        (run, node, root): (&RunId, &NodeId, &Path),
        name: &str,
        args: Value,
    ) -> Option<(Value, bool)> {
        let offered = self.offered_to(run, node);
        let (plugin_id, module) =
            (offered.into_iter()).find(|(_, m)| m.tool_specs().iter().any(|t| t.name == name))?;
        let scope = HostModuleScope {
            plugin_id,
            workspace_root: Some(root.to_path_buf()),
        };
        Some(match module.call_tool(&scope, name, args).await {
            Ok(payload) => (payload, false),
            Err(e) => (
                serde_json::json!({ "status": "refused", "reason": e.to_string() }),
                true,
            ),
        })
    }
}

/// The installed plugin whose reviewed manifest names `module`.
fn naming<'a>(
    cfg: &'a LibrarySourcesConfigFile,
    module: &str,
) -> Option<&'a InstalledPluginRecord> {
    let names = |r: &&InstalledPluginRecord| {
        let m = r.manifest.as_ref().and_then(|m| m.host_module.as_ref());
        m.is_some_and(|m| m.as_str() == module)
    };
    cfg.installed_plugins.iter().flatten().find(names)
}

/// The scope a call to `module` runs in, or `None` (the gate stays closed). With a project the
/// plugin must be on for that project; without one only the app scope counts.
async fn open_scope(
    st: &AppState,
    module: &str,
    project: Option<&ProjectId>,
) -> Option<HostModuleScope> {
    st.tool_service.host_modules.get(module)?;
    let cfg = LibraryConfigStore::new(&st.data_dir).load().ok()?;
    let record = naming(&cfg, module)?;
    let id = record.plugin_id.as_str();
    let workspace_root = match project {
        None => {
            let app = ensure_can_turn_on(st, id, &PluginEnablementScope::App).await;
            (record.app_enabled && app.is_ok()).then_some(None)?
        }
        Some(project) => {
            let root = st.db.get_workspace(project).await.ok()??.root_path;
            effective_at(&st.data_dir, root.clone(), id).await.ok()?;
            Some(root)
        }
    };
    Some(HostModuleScope {
        plugin_id: record.plugin_id.clone(),
        workspace_root,
    })
}

#[derive(Deserialize)]
struct ScopeQuery {
    project_id: Option<ProjectId>,
}

/// The gate on every request under `/api/modules`: unless the module's plugin is on, 404
/// `plugin_not_enabled` and no handler runs; otherwise the handler finds the
/// [`HostModuleScope`] in the request's extensions.
async fn gate(
    State(st): State<AppState>,
    Query(q): Query<ScopeQuery>,
    mut req: Request,
    next: Next,
) -> Response {
    let path = req.uri().path().trim_start_matches('/');
    let module = path.strip_prefix("modules/").unwrap_or(path);
    let module = module.split('/').next().unwrap_or_default().to_owned();
    match open_scope(&st, &module, q.project_id.as_ref()).await {
        Some(scope) => {
            req.extensions_mut().insert(scope);
            next.run(req).await
        }
        None => {
            let detail = format!("No plugin naming module '{module}' is on here");
            let mut err = Spec002ApiError::new(StatusCode::NOT_FOUND, detail, vec![]);
            err.0.plugin_refusal = Some(PluginRefusal::PluginNotEnabled);
            err.into_response()
        }
    }
}

/// `/modules/{module id}/…`: each module's routes, all behind [`gate`].
pub fn modules_router(state: &AppState) -> Router<AppState> {
    let mut inner = Router::new().fallback(|| async { StatusCode::NOT_FOUND });
    for m in &state.tool_service.host_modules.modules {
        inner = inner.nest(&format!("/{}", m.module_id()), m.router());
    }
    let inner = inner.layer(middleware::from_fn_with_state(state.clone(), gate));
    Router::new().nest("/modules", inner)
}

/// A record file of a module, read-only: `rel` below the plugin's data folder of the scope's
/// workspace, opened only now, through no symlink, at most 2 MiB. Creates nothing; `Ok(None)`
/// when it is not there; `Err` for an unsafe path, an app-wide scope or a file over the cap.
pub async fn read_record(
    scope: &HostModuleScope,
    rel: &str,
) -> Result<Option<Vec<u8>>, StatusCode> {
    let root = scope.workspace_root.clone().ok_or(StatusCode::NOT_FOUND)?;
    let data = WorkspacePaths::of(&root).plugin_data_dir(scope.plugin_id.as_str());
    let data = data.ok_or(StatusCode::NOT_FOUND)?;
    let data_rel: Vec<String> = (data
        .strip_prefix(&root)
        .map_err(|_| StatusCode::NOT_FOUND)?)
    .components()
    .map(|c| c.as_os_str().to_string_lossy().into_owned())
    .collect();
    let parts: Vec<String> = (safe_segments(rel).ok_or(StatusCode::UNPROCESSABLE_ENTITY)?)
        .into_iter()
        .map(str::to_owned)
        .collect();
    let read = tokio::task::spawn_blocking(move || {
        let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
        read_capped(&root, &data_rel, &parts)
    });
    match read.await.map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)? {
        Ok(bytes) => Ok(Some(bytes)),
        Err(ReadErr::Missing) => Ok(None),
        Err(ReadErr::TooLarge) => Err(StatusCode::PAYLOAD_TOO_LARGE),
    }
}

/// Calls `on_session_ended` of each module whose plugin is on for the workspace at `root`, off
/// the caller's task; an error is logged and changes nothing.
pub(crate) fn session_ended(
    modules: Arc<HostModuleRegistry>,
    app_data_dir: Option<PathBuf>,
    root: PathBuf,
    session: SessionId,
) {
    let Some(app_data_dir) = app_data_dir.filter(|_| !modules.modules.is_empty()) else {
        return;
    };
    tokio::spawn(async move {
        let Ok(cfg) = LibraryConfigStore::new(&app_data_dir).load() else {
            return;
        };
        for m in &modules.modules {
            let Some(record) = naming(&cfg, m.module_id().as_str()) else {
                continue;
            };
            let id = record.plugin_id.as_str();
            if effective_at(&app_data_dir, root.clone(), id).await.is_err() {
                continue;
            }
            let scope = HostModuleScope {
                plugin_id: record.plugin_id.clone(),
                workspace_root: Some(root.clone()),
            };
            if let Err(err) = m.on_session_ended(&scope, &session).await {
                let module = m.module_id();
                tracing::warn!(%module, %session, error = %err, "host module session hook failed");
            }
        }
    });
}
