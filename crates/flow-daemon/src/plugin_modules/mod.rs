#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! Host modules (PLUGHOST-04, D-073): first-party features compiled into the daemon that stay
//! dormant until an installed, approved and compatible plugin naming them (`host_module`) is on.
//! The registry below is the one list of modules. Every request under `/api/modules/{module id}`
//! passes one gate first, except a module's stop routes, which only stop what it already started;
//! a module's tools reach an agent only through the tool service and only
//! where its plugin is on for that node; its session hook runs only where its plugin is on. A
//! module keeps its records in files in its plugin's data folder, read here without creating
//! anything or following a symlink; it adds no table to any store.

pub mod prompt_lab;
#[cfg(feature = "test-support")]
pub mod test_module;

#[cfg(all(feature = "test-support", not(debug_assertions)))]
compile_error!("the `test-support` feature adds a test-only host module: never in a release build");

use std::{
    collections::HashMap,
    path::PathBuf,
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
    InstalledPluginRecord, LibrarySourcesConfigFile, NodeId, PluginHostModuleId, PluginId,
    PluginRefusal, PluginRunKind, ProjectId, RunId, SessionId, WorkspacePaths,
    session_runtime::InvocationKind,
    traits::{HostModuleScope, HostModuleToolSpec, PluginHostModule},
};
use serde::Deserialize;

use crate::{
    error::Spec002ApiError,
    library_db::LibraryConfigStore,
    plugin_context::PluginInFlight,
    plugin_host_routes::{PluginScope, ReadErr, effective_for, read_capped, safe_segments},
    routes::AppState,
};

/// A host module as this daemon mounts it.
pub type DaemonHostModule = dyn PluginHostModule<Routes = Router<AppState>>;

/// Every module compiled into this daemon (the test build adds one of its own).
fn compiled_modules() -> Vec<Arc<DaemonHostModule>> {
    let mut modules: Vec<Arc<DaemonHostModule>> =
        vec![Arc::new(prompt_lab::PromptLabModule::default())];
    modules.extend(test_modules());
    modules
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
/// A live node and the kind of invocation (work or consult) its offers are for.
type OfferKey = (RunId, NodeId, PluginRunKind);

/// The daemon's host modules, built once at start, and the modules offered to each live node.
#[derive(Default)]
pub struct HostModuleRegistry {
    modules: Vec<Arc<DaemonHostModule>>,
    offered: Mutex<HashMap<OfferKey, Vec<Offer>>>,
}

/// The plugin resolution an invocation kind runs with.
#[must_use]
pub const fn run_kind(kind: InvocationKind) -> PluginRunKind {
    match kind {
        InvocationKind::Work => PluginRunKind::Work,
        InvocationKind::Consult => PluginRunKind::Consult,
    }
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

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<OfferKey, Vec<Offer>>> {
        self.offered.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Offers a node's invocations of `kind` the modules their effective plugins name
    /// (`(plugin, its host_module)`); a module this daemon does not have, a module with no tool
    /// (nothing to wire into the CLI), or a plugin naming none, offers nothing, and an empty
    /// offer removes the node's entry.
    pub fn offer(
        &self,
        (run, node, kind): (&RunId, &NodeId, PluginRunKind),
        on: &[(PluginId, Option<PluginHostModuleId>)],
    ) {
        let offers: Vec<Offer> = (on.iter())
            .filter_map(|(p, m)| Some((p.clone(), m.clone()?)))
            .filter(|(_, m)| {
                self.get(m.as_str())
                    .is_some_and(|m| !m.tool_specs().is_empty())
            })
            .collect();
        let key = (run.clone(), node.clone(), kind);
        if offers.is_empty() {
            self.lock().remove(&key);
        } else {
            self.lock().insert(key, offers);
        }
    }

    /// Ends every offer of a run.
    pub fn withdraw(&self, run: &RunId) {
        self.lock().retain(|(r, _, _), _| r != run);
    }

    /// Whether a node's invocations of `kind` are offered any module.
    #[must_use]
    pub fn has_offers(&self, run: &RunId, node: &NodeId, kind: PluginRunKind) -> bool {
        self.lock().contains_key(&(run.clone(), node.clone(), kind))
    }

    /// The modules offered to a node's invocations of `kind`, with the plugin of each.
    fn offered_to(
        &self,
        run: &RunId,
        node: &NodeId,
        kind: PluginRunKind,
    ) -> Vec<(PluginId, Arc<DaemonHostModule>)> {
        let offers = self.lock().get(&(run.clone(), node.clone(), kind)).cloned();
        (offers.into_iter().flatten())
            .filter_map(|(p, m)| Some((p, Arc::clone(self.get(m.as_str())?))))
            .collect()
    }

    /// The module tools offered to a node's invocations of `kind`.
    #[must_use]
    pub fn tool_specs(
        &self,
        run: &RunId,
        node: &NodeId,
        kind: PluginRunKind,
    ) -> Vec<HostModuleToolSpec> {
        (self.offered_to(run, node, kind).iter())
            .flat_map(|(_, m)| m.tool_specs())
            .collect()
    }

    /// The offered module with a tool named `name`, and the plugin that turned it on.
    pub(crate) fn module_tool(
        &self,
        (run, node, kind): (&RunId, &NodeId, PluginRunKind),
        name: &str,
    ) -> Option<(PluginId, Arc<DaemonHostModule>)> {
        (self.offered_to(run, node, kind).into_iter())
            .find(|(_, m)| m.tool_specs().iter().any(|t| t.name == name))
    }
}

/// Withdraws a run's offers when dropped: on every early return after they were made, and
/// when the run's task ends.
pub(crate) struct OfferGuard {
    pub(crate) modules: Arc<HostModuleRegistry>,
    pub(crate) run: RunId,
}

impl Drop for OfferGuard {
    fn drop(&mut self) {
        self.modules.withdraw(&self.run);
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
pub(crate) async fn open_scope(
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
            let known = st.db.list_workspaces().await.ok()?;
            let known: Vec<PathBuf> = known.into_iter().map(|w| w.root_path).collect();
            effective_for(&st.data_dir, PluginScope::App { known: &known }, id).await?;
            None
        }
        Some(project) => {
            let root = st.db.get_workspace(project).await.ok()??.root_path;
            effective_for(&st.data_dir, PluginScope::Project(&root), id).await?;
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

pub(crate) fn not_enabled(module: &str) -> Response {
    let detail = format!("No plugin naming module '{module}' is on here");
    let mut err = Spec002ApiError::new(StatusCode::NOT_FOUND, detail, vec![]);
    err.0.plugin_refusal = Some(Box::new(PluginRefusal::PluginNotEnabled));
    err.into_response()
}

/// The gate of one module, on every request under `/api/modules/{module id}`: unless the
/// module's plugin is on, 404 `plugin_not_enabled` and no handler runs; otherwise the handler
/// finds the [`HostModuleScope`] in the request's extensions.
async fn gate(
    State((st, module)): State<(AppState, String)>,
    mut req: Request,
    next: Next,
) -> Response {
    // A malformed query closes the gate like any other refusal.
    let query = Query::<ScopeQuery>::try_from_uri(req.uri()).ok();
    let scope = match query {
        Some(Query(q)) => open_scope(&st, &module, q.project_id.as_ref()).await,
        None => None,
    };
    match scope {
        Some(scope) => {
            req.extensions_mut().insert(scope);
            next.run(req).await
        }
        None => not_enabled(&module),
    }
}

/// Any other path under `/api/modules`: an unknown module, refused like a closed gate.
async fn unknown_module(req: Request) -> Response {
    let path = req.uri().path().trim_start_matches('/');
    let path = path.strip_prefix("modules/").unwrap_or(path);
    not_enabled(path.split('/').next().unwrap_or_default())
}

/// A path an open module does not serve: the same envelope as every other refusal.
async fn unknown_route(req: Request) -> Response {
    let detail = format!("No route '{}' in this module", req.uri().path());
    Spec002ApiError::not_found(detail).into_response()
}

/// `/modules/{module id}/…`: each module's routes behind its own [`gate`], and beside them its
/// stop routes, which the gate does not close.
pub fn modules_router(state: &AppState) -> Router<AppState> {
    let mut inner = Router::new().fallback(unknown_module);
    for m in &state.tool_service.host_modules.modules {
        let id = m.module_id().to_string();
        let gate = middleware::from_fn_with_state((state.clone(), id.clone()), gate);
        let mut routes = m.router().fallback(unknown_route).layer(gate);
        if let Some(stop) = m.stop_router() {
            routes = routes.merge(stop);
        }
        inner = inner.nest(&format!("/{id}"), routes);
    }
    Router::new().nest("/modules", inner)
}

/// A record file of a module, read-only: `rel` below the plugin's data folder of the scope's
/// workspace, opened only now, through no symlink, at most 2 MiB. Creates nothing; `Ok(None)`
/// when it is not there; `Err` (the one error envelope) for an unsafe path, an app-wide scope or
/// a file over the cap.
pub async fn read_record(
    scope: &HostModuleScope,
    rel: &str,
) -> Result<Option<Vec<u8>>, Spec002ApiError> {
    let app_wide = || Spec002ApiError::not_found("Records are read in a project only");
    let root = scope.workspace_root.clone().ok_or_else(app_wide)?;
    let data = WorkspacePaths::of(&root).plugin_data_dir(scope.plugin_id.as_str());
    let data = data.ok_or_else(app_wide)?;
    let data_rel: Vec<String> = (data.strip_prefix(&root).map_err(|_| app_wide())?)
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    let unsafe_path = || {
        let mut err = Spec002ApiError::unprocessable(format!("'{rel}' is not a safe path"), vec![]);
        err.0.plugin_refusal = Some(Box::new(PluginRefusal::DataPathRefused));
        err
    };
    let parts: Vec<String> = (safe_segments(rel).ok_or_else(unsafe_path)?)
        .into_iter()
        .map(str::to_owned)
        .collect();
    let read = tokio::task::spawn_blocking(move || {
        let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
        read_capped(&root, &data_rel, &parts)
    });
    let read = read
        .await
        .map_err(|e| Spec002ApiError::internal(e.to_string()))?;
    match read {
        Ok(bytes) => Ok(Some(bytes)),
        Err(ReadErr::Missing) => Ok(None),
        Err(ReadErr::TooLarge) => {
            let mut err = Spec002ApiError::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                "The record file is over 2 MiB.",
                vec![],
            );
            err.0.plugin_refusal = Some(Box::new(PluginRefusal::DataFileTooLarge));
            Err(err)
        }
    }
}

/// Calls `on_session_ended` of each module whose plugin is on for the workspace at `root`, off
/// the caller's task; an error is logged and changes nothing.
pub(crate) fn session_ended(
    (modules, inflight): (Arc<HostModuleRegistry>, Arc<PluginInFlight>),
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
            // Held while the hook runs, so no uninstall deletes the records it writes.
            let Some(_hold) = inflight.hold(&record.plugin_id) else {
                continue;
            };
            let scope = PluginScope::Project(&root);
            if effective_for(&app_data_dir, scope, id).await.is_none() {
                continue;
            }
            let scope = HostModuleScope {
                plugin_id: record.plugin_id.clone(),
                workspace_root: Some(root.clone()),
            };
            let ended = m.on_session_ended(&scope, &session);
            match tokio::time::timeout(flow_harnesses::DEFAULT_PLUGIN_CALL_TIMEOUT, ended).await {
                Ok(Ok(())) => {}
                Ok(Err(err)) => {
                    let module = m.module_id();
                    tracing::warn!(%module, %session, error = %err, "host module session hook failed");
                }
                Err(_) => {
                    let module = m.module_id();
                    tracing::warn!(%module, %session, "host module session hook timed out");
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_module_without_tools_is_never_offered() {
        let registry = HostModuleRegistry {
            modules: vec![Arc::new(prompt_lab::PromptLabModule::default())],
            offered: Mutex::default(),
        };
        let (run, node) = (RunId::new("run_1"), NodeId::new("n_1"));
        let module = PluginHostModuleId::new(prompt_lab::MODULE_ID);
        let on = [(PluginId::new("prompt-lab"), Some(module))];
        registry.offer((&run, &node, PluginRunKind::Work), &on);
        assert!(!registry.has_offers(&run, &node, PluginRunKind::Work));
    }
}
