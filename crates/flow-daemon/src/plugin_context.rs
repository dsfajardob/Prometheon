#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! Opt-in plugin context providers (PLUGHOST-03, D-078): before a session step's work runs, the
//! host calls each provider an agent or its step opted in to (`PluginOverride::context_providers`)
//! once, through the bounded plugin runner, with the brief as the query. Its text becomes a
//! `PluginContext` part that opens the main prompt; a provider that fails adds one notice line
//! and a warning instead, and never fails the run.
//!
//! A provider starts only for a plugin that passes [`plugin_still_allowed`] for that agent (the
//! one check every plugin call after run start makes), only for work (never a consult or a trial
//! run), and only after its files are hashed again against the approved content hash. It gets the
//! environment of the host's one builder (`plugin_server_env`), the query on stdin inside the tool
//! call (never as an argument), the runner's output cap, a 30 s bound and the run's stop, and
//! holds the plugin's in-flight guard ([`PluginInFlight`]) while it runs. Its text is framed as
//! plugin output. No opt-in, no process.
//!
//! This module also holds what every plugin call shares: the in-flight guard that keeps an
//! uninstall from deleting a plugin's data under a live call, and the "still allowed" check.

use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
    sync::{
        Arc, LazyLock, Mutex, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
};

use flow_contracts::{
    AgentId, EffectivePlugin, InstalledPluginRecord, LibrarySourceId, LibrarySourceKind,
    LibrarySourcesConfigFile, NodeId, PLUGIN_CONTEXT_DEFAULT_MAX_TOKENS, PluginAgentSwitchDef,
    PluginCallReason, PluginContextProviderDef, PluginId, PluginListEntry, PluginRunKind,
    PluginServerEnv, PluginState, PluginToolOutcome, ProjectSettingsFile, PrometheonPluginManifest,
    RunId, SessionId, TurnId, UnknownKeys, WorkspacePaths,
};
use flow_engine::{
    InstalledPluginInput, PluginLayerInputs, PluginOverrides,
    library_inject::{
        PLUGIN_ACTION_INVOCATION_KIND, PluginEnvContext, plugin_invocation_kind, plugin_server_env,
    },
    plugin_enablement::{has_non_switch_plugin_changes, migrate_legacy_switches},
    prompt_composer::cut_plugin_context,
    resolve_effective_plugins,
};
use flow_harnesses::{PluginCallLimits, PluginServerSpec, run_plugin_tool};
use futures_util::future::join_all;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::{
    library_db::LibraryConfigStore,
    plugins_routes::{installed_entries, installed_entry_for, package_content_hash},
    run_manager::project_agent_plugins,
};

/// What holds a plugin right now, by plugin id: a count of live holds, or an uninstall.
enum Slot {
    Held(usize),
    Removing,
}

/// The per-plugin in-flight guard: a run holds it from its library injection to its end, and
/// every plugin call (an action and its task, a context provider, a helper call, a module tool
/// call, a session hook) for as long as it runs. An uninstall takes the plugin only while no one
/// holds it, and no one can hold it while it is being removed.
#[derive(Default)]
pub struct PluginInFlight(Mutex<HashMap<PluginId, Slot>>);

/// One hold of a plugin; released when dropped.
pub struct PluginHold {
    registry: Arc<PluginInFlight>,
    id: PluginId,
}

/// An uninstall's claim on a plugin; released when dropped.
pub struct PluginRemoval {
    registry: Arc<PluginInFlight>,
    id: PluginId,
}

impl PluginInFlight {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<PluginId, Slot>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A hold of `id`; `None` while the plugin is being uninstalled.
    #[must_use]
    pub fn hold(self: &Arc<Self>, id: &PluginId) -> Option<PluginHold> {
        let mut slots = self.lock();
        match slots.entry(id.clone()).or_insert(Slot::Held(0)) {
            Slot::Held(n) => *n += 1,
            Slot::Removing => return None,
        }
        Some(PluginHold {
            registry: Arc::clone(self),
            id: id.clone(),
        })
    }

    /// Claims `id` for an uninstall; `None` while anything holds it.
    #[must_use]
    pub fn begin_removal(self: &Arc<Self>, id: &PluginId) -> Option<PluginRemoval> {
        let mut slots = self.lock();
        match slots.get(id) {
            Some(Slot::Held(n)) if *n > 0 => return None,
            Some(Slot::Removing) => return None,
            Some(Slot::Held(_)) | None => {}
        }
        slots.insert(id.clone(), Slot::Removing);
        Some(PluginRemoval {
            registry: Arc::clone(self),
            id: id.clone(),
        })
    }

    /// Whether anything holds `id` now (or an uninstall claims it).
    #[must_use]
    pub fn is_held(&self, id: &PluginId) -> bool {
        match self.lock().get(id) {
            Some(Slot::Held(n)) => *n > 0,
            Some(Slot::Removing) => true,
            None => false,
        }
    }
}

impl Drop for PluginHold {
    fn drop(&mut self) {
        let mut slots = self.registry.lock();
        if let Some(Slot::Held(n)) = slots.get_mut(&self.id) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                slots.remove(&self.id);
            }
        }
    }
}

impl Drop for PluginRemoval {
    fn drop(&mut self) {
        self.registry.lock().remove(&self.id);
    }
}

type NodeSwitchKey = (RunId, NodeId, PluginRunKind);
type NodeSwitchMap = BTreeMap<PluginId, BTreeMap<String, bool>>;
type NodeSwitchEntry = (u64, PluginRunKind, NodeSwitchMap);

static NEXT_SWITCH_GEN: AtomicU64 = AtomicU64::new(1);
static SAVED_NODE_SWITCHES: LazyLock<Mutex<HashMap<NodeSwitchKey, NodeSwitchEntry>>> =
    LazyLock::new(Default::default);

/// Removes one saved node switch entry when its `SavedPluginLayers` drops.
#[derive(Debug)]
pub struct SavedNodeSwitches(NodeSwitchKey, u64);

impl PartialEq for SavedNodeSwitches {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0 && self.1 == other.1
    }
}

impl Drop for SavedNodeSwitches {
    fn drop(&mut self) {
        let mut map = SAVED_NODE_SWITCHES
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if map.get(&self.0).is_some_and(|(g, _, _)| *g == self.1) {
            map.remove(&self.0);
        }
    }
}

fn lookup_saved_switches(
    run_id: &RunId,
    node_id: &NodeId,
    kind: PluginRunKind,
    plugin_id: &PluginId,
) -> Option<(PluginRunKind, BTreeMap<String, bool>)> {
    SAVED_NODE_SWITCHES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&(run_id.clone(), node_id.clone(), kind))
        .map(|(_, effective_kind, by_plugin)| {
            (
                *effective_kind,
                by_plugin.get(plugin_id).cloned().unwrap_or_default(),
            )
        })
}

/// All installed plugins declaring `contributes.agent_switches`, as `(plugin_id, switches)`.
pub(crate) fn installed_plugin_switches(
    data_dir: &Path,
) -> Vec<(PluginId, Vec<PluginAgentSwitchDef>)> {
    let Ok(cfg) = LibraryConfigStore::new(data_dir).load() else {
        return Vec::new();
    };
    cfg.installed_plugins
        .into_iter()
        .flatten()
        .filter_map(|r| {
            let switches = r.manifest?.contributes?.agent_switches;
            (!switches.is_empty()).then_some((r.plugin_id, switches))
        })
        .collect()
}

/// Deterministic sorted `(plugin_id, switch_id)` signature of installed plugins' declared
/// `agent_switches`. Mixed into disk definition index hashes so legacy files indexed before a
/// switch-declaring plugin was installed re-index and migrate automatically after install.
pub(crate) fn installed_plugin_switches_signature(data_dir: &Path) -> String {
    let mut pairs: Vec<(String, String)> = installed_plugin_switches(data_dir)
        .into_iter()
        .flat_map(|(pid, defs)| {
            defs.into_iter()
                .map(move |d| (pid.as_str().to_owned(), d.id))
        })
        .collect();
    pairs.sort();
    pairs.dedup();
    pairs
        .into_iter()
        .map(|(p, s)| format!("{p}:{s}"))
        .collect::<Vec<_>>()
        .join(",")
}

/// Migrates any legacy top-level boolean keys in `legacy` that match an installed plugin's
/// declared `agent_switches` into `overrides[plugin_id].switches[id]`.
pub(crate) fn migrate_legacy_for_installed(
    data_dir: &Path,
    legacy: &mut UnknownKeys,
    overrides: &mut Option<PluginOverrides>,
) -> bool {
    if legacy.is_empty() {
        return false;
    }
    let declared = installed_plugin_switches(data_dir);
    let refs: Vec<(&PluginId, &[PluginAgentSwitchDef])> = declared
        .iter()
        .map(|(id, defs)| (id, defs.as_slice()))
        .collect();
    migrate_legacy_switches(legacy, overrides, &refs)
}

/// What a run saved at its start about one node's plugins: the agent whose project layer is read
/// again, and the definition layers (agent file, flow node) the run started with.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SavedPluginLayers {
    /// `None` for a Code node: no agent layers.
    pub agent_id: Option<AgentId>,
    pub agent_file: Option<PluginOverrides>,
    pub flow_node: Option<PluginOverrides>,
    pub effective_kind: Option<PluginRunKind>,
    pub switches_guard: Option<Arc<SavedNodeSwitches>>,
}

impl SavedPluginLayers {
    #[must_use]
    pub fn with_plugin_switches(
        mut self,
        key: (&RunId, &NodeId, PluginRunKind),
        effective_kind: PluginRunKind,
        switches: NodeSwitchMap,
    ) -> Self {
        let k = (key.0.clone(), key.1.clone(), key.2);
        let generation = NEXT_SWITCH_GEN.fetch_add(1, Ordering::Relaxed);
        SAVED_NODE_SWITCHES
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(k.clone(), (generation, effective_kind, switches));
        self.effective_kind = Some(effective_kind);
        self.switches_guard = Some(Arc::new(SavedNodeSwitches(k, generation)));
        self
    }
}

/// A plugin that [`plugin_still_allowed`] let through, as it is now.
pub struct StillAllowed {
    pub cfg: LibrarySourcesConfigFile,
    pub entry: PluginListEntry,
    /// The resolver's result now, with the settings the plugin is effective with now.
    pub plugin: EffectivePlugin,
}

impl StillAllowed {
    pub(crate) fn record(&self) -> Option<&InstalledPluginRecord> {
        self.entry.record.as_ref()
    }
}

/// Reads a project's settings file: missing is the default, unreadable is `None` (fail closed).
async fn read_project_settings(workspace_root: &Path) -> Option<ProjectSettingsFile> {
    let file = WorkspacePaths::of(workspace_root).settings_file;
    match tokio::fs::read_to_string(&file).await {
        Ok(raw) => serde_json::from_str(&raw).ok(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(ProjectSettingsFile::default()),
        Err(_) => None,
    }
}

/// The one "still allowed" check every plugin call after run start makes (a helper call, a module
/// tool call, a context provider, each invocation launch that carries the plugin's MCP server):
/// the plugin is still installed from the source the run took, its files are still the approved
/// ones (the plugin list for this project shows it Off or On, which hashes them again; every
/// other state is refused), and the resolver, run again with the app and project layers as they
/// are now plus the run's saved definition layers, still turns it on for `kind`. `Err` is the
/// reason in words.
pub async fn plugin_still_allowed(
    app_data_dir: &Path,
    workspace_root: &Path,
    plugin_id: &PluginId,
    source_id: &LibrarySourceId,
    saved: &SavedPluginLayers,
    kind: PluginRunKind,
) -> Result<StillAllowed, String> {
    let Ok(cfg) = LibraryConfigStore::new(app_data_dir).load() else {
        return Err("the installed plugins cannot be read".to_owned());
    };
    let (c, root, (id, src)) = (
        cfg.clone(),
        workspace_root.to_path_buf(),
        (plugin_id.clone(), source_id.clone()),
    );
    let read = move || installed_entry_for(&c, &root, &id, &src);
    let entry = tokio::task::spawn_blocking(read).await.ok().flatten();
    let Some(entry) = entry.filter(|e| e.record.is_some()) else {
        return Err("it is no longer installed".to_owned());
    };
    if !matches!(entry.state, PluginState::Off | PluginState::On) {
        let why = (entry.state_reason.clone()).unwrap_or_else(|| "it is not approved".to_owned());
        return Err(why);
    }
    let Some(ps) = read_project_settings(workspace_root).await else {
        return Err("the project's .prometheon/settings.json cannot be read".to_owned());
    };
    let agent = (saved.agent_id.as_ref()).and_then(|a| project_agent_plugins(a, &ps));
    let (agent_file, flow_node) = (saved.agent_file.as_ref(), saved.flow_node.as_ref());
    let layers = PluginLayerInputs {
        app_settings: &cfg.plugin_settings,
        project: &ps,
        agent_file,
        agent: agent.as_ref(),
        flow_node,
        session: None,
    };
    let approved =
        !has_non_switch_plugin_changes(agent_file) && !has_non_switch_plugin_changes(flow_node);
    let kind = saved.effective_kind.unwrap_or(kind);
    let plugin = {
        let Some(record) = entry.record.as_ref() else {
            return Err("it is no longer installed".to_owned());
        };
        let input = InstalledPluginInput {
            record,
            manifest: &entry.manifest,
            compatibility: &entry.compatibility,
            review_hash: &entry.review_hash,
            pin_matches: true,
        };
        resolve_effective_plugins(&[input], &layers, kind, approved)
            .into_iter()
            .find(|p| p.enabled)
    };
    let Some(plugin) = plugin else {
        return Err("it is not on here any more".to_owned());
    };
    Ok(StillAllowed { cfg, entry, plugin })
}

/// The longest failure message a warning keeps of what a plugin said.
const MAX_WARNING_CHARS: usize = 300;

/// One agent node of a run, with the layers that may opt it in to context providers.
#[derive(Clone, Copy, Debug)]
pub struct ContextNode<'a> {
    pub node_id: &'a NodeId,
    pub agent_id: &'a AgentId,
    /// The agent file's `plugins` (a definition layer).
    pub agent_file: Option<&'a PluginOverrides>,
    /// The flow node's (its step's) `plugins` (a definition layer).
    pub flow_node: Option<&'a PluginOverrides>,
}

/// What a node's providers gave: `(<plugin>/<provider>, text)` parts, in order, and warnings.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PinnedContext {
    pub parts: Vec<(String, String)>,
    pub warnings: Vec<String>,
    /// The project's pinned context files as `(file name, text)`, for a node whose agent has
    /// knowledge on (FTR-FILES); they open its main prompt ahead of the plugin parts.
    pub files: Vec<(String, String)>,
}

fn opts_in(layer: Option<&PluginOverrides>) -> bool {
    (layer.into_iter().flat_map(BTreeMap::values))
        .any(|o| o.context_providers.as_ref().is_some_and(|c| !c.is_empty()))
}

/// Whether a provider id is safe to name in a prompt label, a notice or a warning.
fn is_safe_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && (id.chars()).all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// A provider call: the installed plugin, its provider and the settings it runs with.
type CallKey = (usize, usize, String);
type CallResult = Result<String, (&'static str, String)>;
/// A call a node wants, with its `<plugin>/<provider>` label.
type Wanted = (CallKey, String);

/// The run a provider call is for: its id, session and turn, and the in-flight guards it holds.
#[derive(Clone, Copy)]
pub struct ContextRun<'a> {
    pub run_id: Option<&'a RunId>,
    pub session: Option<(&'a SessionId, &'a TurnId)>,
    pub inflight: &'a Arc<PluginInFlight>,
}

/// Runs the providers each node opted in to with `query`, for work only. Each distinct call runs
/// once for the run, all at the same time, so hanging providers hold the start back by one
/// timeout at most; `cancel` ends them. Nodes without a provider are left out; with no opt-in
/// anywhere nothing is read past the settings file and no process starts.
pub async fn pinned_plugin_context(
    kind: PluginRunKind,
    nodes: &[ContextNode<'_>],
    workspace: &WorkspacePaths,
    data_dir: Option<&Path>,
    query: &str,
    (run, cancel): (ContextRun<'_>, &CancellationToken),
) -> BTreeMap<NodeId, PinnedContext> {
    let mut out = BTreeMap::new();
    let Some(data_dir) = data_dir.filter(|_| kind == PluginRunKind::Work) else {
        return out;
    };
    // An unreadable settings file means no plugin (fail closed), as in a run.
    let ps: ProjectSettingsFile = match tokio::fs::read_to_string(&workspace.settings_file).await {
        Ok(raw) => match serde_json::from_str(&raw) {
            Ok(ps) => ps,
            Err(_) => return out,
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => ProjectSettingsFile::default(),
        Err(_) => return out,
    };
    let agents: Vec<_> = (nodes.iter())
        .map(|n| project_agent_plugins(n.agent_id, &ps))
        .collect();
    let asked = (nodes.iter().zip(&agents))
        .any(|(n, a)| opts_in(n.agent_file) || opts_in(a.as_ref()) || opts_in(n.flow_node));
    let Some(cfg) = asked
        .then(|| LibraryConfigStore::new(data_dir).load().ok())
        .flatten()
    else {
        return out;
    };
    let (c, root) = (cfg.clone(), workspace.workspace_root.clone());
    let listed = tokio::task::spawn_blocking(move || installed_entries(&c, &root));
    let listed = listed.await.unwrap_or_default();
    let listed: Vec<_> = (listed.iter())
        .filter_map(|e| Some((e, e.record.as_ref()?)))
        .collect();
    // Resolved as if the files were the pinned ones, so an opted-in plugin whose files changed
    // gets the notice; such a plugin never starts.
    let installed: Vec<InstalledPluginInput<'_>> = (listed.iter())
        .map(|(e, record)| InstalledPluginInput {
            record,
            manifest: &e.manifest,
            compatibility: &e.compatibility,
            review_hash: &e.review_hash,
            pin_matches: true,
        })
        .collect();
    let mut per_node: Vec<(&NodeId, Vec<Wanted>, Vec<String>)> = Vec::new();
    // Each call with the plugin, whether its files were the pinned ones, and the first node that
    // wants it (whose layers the "still allowed" check reads).
    let mut calls: BTreeMap<CallKey, (&EffectivePlugin, bool, &ContextNode<'_>)> = BTreeMap::new();
    let effective: Vec<Vec<EffectivePlugin>> = (nodes.iter().zip(&agents))
        .map(|(node, agent)| {
            let layers = PluginLayerInputs {
                app_settings: &cfg.plugin_settings,
                project: &ps,
                agent_file: node.agent_file,
                agent: agent.as_ref(),
                flow_node: node.flow_node,
                session: None,
            };
            // As in a run: a definition layer may turn a plugin off, never on.
            let approved = node.agent_file.is_none_or(BTreeMap::is_empty)
                && node.flow_node.is_none_or(BTreeMap::is_empty);
            resolve_effective_plugins(&installed, &layers, kind, approved)
        })
        .collect();
    for ((node, agent), effective) in nodes.iter().zip(&agents).zip(&effective) {
        let (mut wanted, mut warnings) = (Vec::new(), Vec::new());
        for (i, plugin) in effective.iter().enumerate().filter(|(_, p)| p.enabled) {
            let (Some(input), Some((entry, _))) = (installed.get(i), listed.get(i)) else {
                continue;
            };
            // The narrowest layer that names this plugin's providers decides.
            let chosen = [node.flow_node, agent.as_ref(), node.agent_file]
                .into_iter()
                .find_map(|l| l?.get(&plugin.plugin_id)?.context_providers.clone())
                .unwrap_or_default();
            let contributes = input.manifest.contributes.as_ref();
            let defs = contributes.map_or(&[][..], |c| c.context_providers.as_slice());
            for (d, def) in defs
                .iter()
                .enumerate()
                .filter(|(_, d)| chosen.contains(&d.id))
            {
                if !is_safe_id(&def.id) {
                    let id = &plugin.plugin_id;
                    warnings.push(format!("Plugin {id} has a context provider whose id is not safe to show; it was skipped."));
                    continue;
                }
                let settings = serde_json::to_string(&plugin.settings).unwrap_or_default();
                let key = (i, d, settings);
                let pinned = matches!(entry.state, PluginState::Off | PluginState::On);
                calls.entry(key.clone()).or_insert((plugin, pinned, node));
                wanted.push((key, format!("{}/{}", plugin.plugin_id, def.id)));
            }
        }
        per_node.push((node.node_id, wanted, warnings));
    }
    let (installed, data_dir) = (&installed, data_dir);
    let run_call = async move |key: &CallKey, plugin: &EffectivePlugin, node: &ContextNode<'_>| {
        let input = installed.get(key.0).ok_or_else(not_declared)?;
        let def = (input.manifest.contributes.as_ref())
            .and_then(|c| c.context_providers.get(key.1))
            .ok_or_else(not_declared)?;
        let uninstalling = "the plugin is being uninstalled";
        let _hold = (run.inflight.hold(&plugin.plugin_id))
            .ok_or((uninstalling, uninstalling.to_owned()))?;
        let saved = SavedPluginLayers {
            agent_id: Some(node.agent_id.clone()),
            agent_file: node.agent_file.cloned(),
            flow_node: node.flow_node.cloned(),
            ..SavedPluginLayers::default()
        };
        let root = &workspace.workspace_root;
        let (id, source) = (&plugin.plugin_id, &input.record.source_id);
        let allowed = plugin_still_allowed(data_dir, root, id, source, &saved, kind)
            .await
            .map_err(|why| ("the plugin is not allowed here any more", why))?;
        let ctx = ProviderCall {
            allowed: &allowed,
            node_id: node.node_id,
            agent_id: node.agent_id,
        };
        run_provider(&ctx, def, workspace, query, (run, cancel)).await
    };
    let run_call = &run_call;
    let futures = calls
        .iter()
        .map(|(key, &(plugin, pinned, node))| async move {
            let result = if pinned {
                run_call(key, plugin, node).await
            } else {
                Err(changed())
            };
            (key, result)
        });
    let results: BTreeMap<&CallKey, CallResult> = join_all(futures).await.into_iter().collect();
    for (node_id, wanted, mut warnings) in per_node {
        let mut parts = Vec::new();
        for (key, source) in wanted {
            match results.get(&key) {
                Some(Ok(text)) => parts.push((source, text.clone())),
                Some(Err((notice, detail))) => {
                    let line =
                        format!("[Context from plugin provider {source} is missing: {notice}.]");
                    warnings.push(format!("Plugin context provider {source}: {detail}"));
                    parts.push((source, line));
                }
                None => {}
            }
        }
        if !parts.is_empty() || !warnings.is_empty() {
            out.insert(
                node_id.clone(),
                PinnedContext {
                    parts,
                    warnings,
                    files: Vec::new(),
                },
            );
        }
    }
    out
}

fn not_declared() -> (&'static str, String) {
    ("it is not declared", "it is not declared".to_owned())
}

/// A provider call the "still allowed" check let through, and the node it is for.
struct ProviderCall<'a> {
    allowed: &'a StillAllowed,
    node_id: &'a NodeId,
    agent_id: &'a AgentId,
}

fn changed() -> (&'static str, String) {
    let notice = "the plugin's files changed since they were approved";
    (notice, notice.to_owned())
}

/// One provider call. `Err((notice, detail))`: a short reason for the prompt and the full one
/// (with the plugin's own message, cut) for the warning.
async fn run_provider(
    call: &ProviderCall<'_>,
    def: &PluginContextProviderDef,
    workspace: &WorkspacePaths,
    query: &str,
    (run, cancel): (ContextRun<'_>, &CancellationToken),
) -> CallResult {
    let fail = |notice: &'static str| (notice, notice.to_owned());
    let budget = def.max_tokens.unwrap_or(PLUGIN_CONTEXT_DEFAULT_MAX_TOKENS);
    let record = call
        .allowed
        .record()
        .ok_or_else(|| fail("it is not installed"))?;
    let target = PluginCallTarget {
        cfg: &call.allowed.cfg,
        record,
        manifest: &call.allowed.entry.manifest,
        plugin: &call.allowed.plugin,
        workspace,
        server_root: None,
        who: PluginCaller {
            run_id: run.run_id,
            node_id: Some(call.node_id),
            agent_id: Some(call.agent_id),
            session: run.session,
            kind: PluginRunKind::Work,
        },
    };
    let args =
        json!({ "query": query, "token_budget": budget, "workspace": workspace.workspace_root });
    let reason = PluginCallReason::ContextProvider;
    let limits = PluginCallLimits::from_seconds(None, cancel.clone());
    match call_plugin_tool(&target, &def.tool, args, reason, &limits)
        .await
        .map_err(fail)?
    {
        PluginToolOutcome::Ok {
            content,
            is_error: false,
        } => Ok(cut_plugin_context(&content_text(&content), budget)),
        PluginToolOutcome::Ok {
            content,
            is_error: true,
        } => {
            let said: String = content_text(&content)
                .chars()
                .take(MAX_WARNING_CHARS)
                .collect();
            Err((
                "it answered with an error",
                format!("it answered with an error: {said}"),
            ))
        }
        PluginToolOutcome::Failed { message } => {
            let said: String = message.chars().take(MAX_WARNING_CHARS).collect();
            Err(("it failed", format!("it failed: {said}")))
        }
        PluginToolOutcome::TimedOut => Err(fail("it timed out")),
        PluginToolOutcome::Cancelled => Err(fail("it was cancelled")),
        PluginToolOutcome::OutputTooLarge => Err(fail("its output was too large")),
    }
}

/// Who a plugin call is for: the run, node, agent, session and turn where they exist, and the
/// kind of invocation (`PROMETHEON_INVOCATION_KIND`).
#[derive(Clone, Copy)]
pub(crate) struct PluginCaller<'a> {
    pub run_id: Option<&'a RunId>,
    pub node_id: Option<&'a NodeId>,
    pub agent_id: Option<&'a AgentId>,
    pub session: Option<(&'a SessionId, &'a TurnId)>,
    pub kind: PluginRunKind,
}

/// An installed plugin effective for one call, and the workspace it runs for.
pub(crate) struct PluginCallTarget<'a> {
    pub cfg: &'a LibrarySourcesConfigFile,
    pub record: &'a InstalledPluginRecord,
    pub manifest: &'a PrometheonPluginManifest,
    pub plugin: &'a EffectivePlugin,
    /// The project: its data folder is the plugin's, and the plugin's source copy lives there.
    pub workspace: &'a WorkspacePaths,
    /// The folder the server works on when it is not the project (a node's Git worktree).
    pub server_root: Option<&'a Path>,
    pub who: PluginCaller<'a>,
}

/// The installed folder of a plugin's approved source in `workspace` (a Git plugin's copy there).
pub(crate) fn plugin_root_of(
    cfg: &LibrarySourcesConfigFile,
    record: &InstalledPluginRecord,
    workspace: &WorkspacePaths,
) -> Result<PathBuf, &'static str> {
    let src = (cfg.sources.iter())
        .find(|s| s.id == record.source_id)
        .ok_or("the plugin's source is gone")?;
    let plugin_root = match src.kind {
        LibrarySourceKind::LocalFolder | LibrarySourceKind::BuiltinPlugin => {
            Some(PathBuf::from(&src.location))
        }
        LibrarySourceKind::GitHub => workspace.library_source_dir(&src.id),
        LibrarySourceKind::LocalMcp => None,
    };
    plugin_root.ok_or("the plugin's files are gone")
}

/// The environment of one plugin server, from the host's one builder.
pub(crate) fn server_env(
    manifest: &PrometheonPluginManifest,
    plugin: &EffectivePlugin,
    (plugin_root, workspace_root, data_root): (&Path, &Path, &Path),
    who: PluginCaller<'_>,
    invocation_kind: &str,
) -> PluginServerEnv {
    let baseline: Vec<String> = flow_harnesses::os_baseline_env_names()
        .map(str::to_owned)
        .collect();
    let pid = PluginId::new(manifest.plugin_id.as_str());
    let saved = who
        .run_id
        .zip(who.node_id)
        .and_then(|(r, n)| lookup_saved_switches(r, n, who.kind, &pid));
    let invocation_kind = match saved {
        Some((k, _)) if invocation_kind != PLUGIN_ACTION_INVOCATION_KIND => {
            plugin_invocation_kind(k)
        }
        Some(_) | None => invocation_kind,
    };
    let resolved_switches = (invocation_kind != PLUGIN_ACTION_INVOCATION_KIND).then(|| {
        saved
            .map(|(_, s)| s)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| plugin.switches.clone())
    });
    plugin_server_env(
        manifest,
        &PluginEnvContext {
            plugin_root: Some(plugin_root),
            workspace_root,
            data_root,
            run_id: who.run_id,
            settings: &plugin.settings,
            switches: resolved_switches.as_ref(),
            node_id: who.node_id,
            agent_id: who.agent_id,
            session_id: who.session.map(|(s, _)| s),
            turn_id: who.session.map(|(_, t)| t),
            invocation_kind,
            baseline_env_names: &baseline,
        },
    )
}

/// The host's one call of a plugin tool (context providers and the agent helper alike): the
/// server of the approved source, its files hashed again against the approved hash right before
/// it starts, the settings the plugin is effective with, bounded by `limits`. `Err` is a short
/// reason, and then no process started.
pub(crate) async fn call_plugin_tool(
    target: &PluginCallTarget<'_>,
    tool: &str,
    args: Value,
    reason: PluginCallReason,
    limits: &PluginCallLimits,
) -> Result<PluginToolOutcome, &'static str> {
    let (manifest, workspace) = (target.manifest, target.workspace);
    let server = (manifest.mcp_server.clone()).ok_or("the plugin has no server")?;
    let plugin_root = plugin_root_of(target.cfg, target.record, workspace)?;
    // The files must still be the approved ones right before the server starts.
    let dir = plugin_root.clone();
    let hash = tokio::task::spawn_blocking(move || package_content_hash(&dir));
    let hash = hash.await.ok().flatten();
    if hash.is_none() || hash.as_ref() != target.record.content_hash.as_ref() {
        return Err(changed().0);
    }
    let server_root = (target.server_root).unwrap_or(&workspace.workspace_root);
    let roots = (
        plugin_root.as_path(),
        server_root,
        workspace.workspace_root.as_path(),
    );
    let kind = plugin_invocation_kind(target.who.kind);
    let env = server_env(manifest, target.plugin, roots, target.who, kind);
    let spec = PluginServerSpec {
        plugin_id: target.plugin.plugin_id.clone(),
        server,
        plugin_root,
        env,
    };
    Ok(run_plugin_tool(&spec, tool, args, reason, limits)
        .await
        .outcome)
}

/// The text items of an MCP tool result's content, one after the other.
fn content_text(content: &Value) -> String {
    let items = content.as_array().map_or(&[][..], Vec::as_slice);
    let texts = items.iter().filter(|i| i["type"] == "text");
    let texts: Vec<&str> = texts.filter_map(|i| i["text"].as_str()).collect();
    texts.join("\n")
}
