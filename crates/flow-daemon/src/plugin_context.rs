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
//! A provider starts only for a plugin that is installed, approved for its current files and on
//! for that agent, only for work (never a consult or a trial run), and only after its files are
//! hashed again against the approved content hash. It gets the OS baseline environment plus the
//! names its manifest declares (the runner's rule), the query on stdin inside the tool call
//! (never as an argument), the runner's output cap, a 30 s bound and the run's stop. Its text is
//! framed as plugin output. No opt-in, no process.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use flow_contracts::{
    AgentId, EffectivePlugin, InstalledPluginRecord, LibrarySourceKind, LibrarySourcesConfigFile,
    NodeId, PLUGIN_CONTEXT_DEFAULT_MAX_TOKENS, PluginCallReason, PluginContextProviderDef,
    PluginRunKind, PluginState, PluginToolOutcome, ProjectSettingsFile, PrometheonPluginManifest,
    RunId, WorkspacePaths,
};
use flow_engine::{
    InstalledPluginInput, PluginLayerInputs, PluginOverrides, prompt_composer::cut_plugin_context,
    resolve_effective_plugins,
};
use flow_harnesses::{PluginCallLimits, PluginServerSpec, run_plugin_tool};
use futures_util::future::join_all;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::{
    library_db::LibraryConfigStore,
    plugins_routes::{installed_entries, package_content_hash},
    run_manager::project_agent_plugins,
};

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
    cancel: &CancellationToken,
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
    let mut calls: BTreeMap<CallKey, (&EffectivePlugin, bool)> = BTreeMap::new();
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
                calls.entry(key.clone()).or_insert((plugin, pinned));
                wanted.push((key, format!("{}/{}", plugin.plugin_id, def.id)));
            }
        }
        per_node.push((node.node_id, wanted, warnings));
    }
    let (installed, cfg) = (&installed, &cfg);
    let run = calls.iter().map(|(key, &(plugin, pinned))| async move {
        let input = installed.get(key.0);
        let def = input.and_then(|i| {
            i.manifest
                .contributes
                .as_ref()?
                .context_providers
                .get(key.1)
        });
        let result = match (input, def) {
            (Some(_), Some(_)) if !pinned => Err(changed()),
            (Some(input), Some(def)) => {
                run_provider(cfg, input, plugin, def, workspace, query, cancel).await
            }
            (None, _) | (_, None) => Err(("it is not declared", "it is not declared".to_owned())),
        };
        (key, result)
    });
    let results: BTreeMap<&CallKey, CallResult> = join_all(run).await.into_iter().collect();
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
            out.insert(node_id.clone(), PinnedContext { parts, warnings });
        }
    }
    out
}

fn changed() -> (&'static str, String) {
    let notice = "the plugin's files changed since they were approved";
    (notice, notice.to_owned())
}

/// One provider call. `Err((notice, detail))`: a short reason for the prompt and the full one
/// (with the plugin's own message, cut) for the warning.
async fn run_provider(
    cfg: &LibrarySourcesConfigFile,
    input: &InstalledPluginInput<'_>,
    plugin: &EffectivePlugin,
    def: &PluginContextProviderDef,
    workspace: &WorkspacePaths,
    query: &str,
    cancel: &CancellationToken,
) -> CallResult {
    let fail = |notice: &'static str| (notice, notice.to_owned());
    let budget = def.max_tokens.unwrap_or(PLUGIN_CONTEXT_DEFAULT_MAX_TOKENS);
    let target = PluginCallTarget {
        cfg,
        record: input.record,
        manifest: input.manifest,
        plugin,
        workspace,
        server_root: None,
        run_id: None,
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
    pub run_id: Option<&'a RunId>,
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
    let src = (target.cfg.sources.iter())
        .find(|s| s.id == target.record.source_id)
        .ok_or("the plugin's source is gone")?;
    let plugin_root = match src.kind {
        LibrarySourceKind::LocalFolder | LibrarySourceKind::BuiltinPlugin => {
            Some(PathBuf::from(&src.location))
        }
        LibrarySourceKind::GitHub => workspace.library_source_dir(&src.id),
        LibrarySourceKind::LocalMcp => None,
    };
    let plugin_root = plugin_root.ok_or("the plugin's files are gone")?;
    // The files must still be the approved ones right before the server starts.
    let dir = plugin_root.clone();
    let hash = tokio::task::spawn_blocking(move || package_content_hash(&dir));
    let hash = hash.await.ok().flatten();
    if hash.is_none() || hash.as_ref() != target.record.content_hash.as_ref() {
        return Err(changed().0);
    }
    let settings_json = serde_json::to_string(&target.plugin.settings)
        .map_err(|_| "the plugin's settings cannot be written")?;
    let spec = PluginServerSpec {
        plugin_id: target.plugin.plugin_id.clone(),
        server,
        plugin_root,
        workspace_root: (target.server_root)
            .unwrap_or(&workspace.workspace_root)
            .to_path_buf(),
        plugin_data_root: Some(workspace.workspace_root.clone()),
        settings_json,
        run_id: target.run_id.cloned(),
        env_names: manifest.env_names.clone(),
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
