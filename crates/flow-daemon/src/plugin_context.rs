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
//! (never as an argument), the runner's output cap and a 30 s bound. No opt-in, no process.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use flow_contracts::{
    AgentId, EffectivePlugin, LibrarySourceKind, LibrarySourcesConfigFile, NodeId,
    PLUGIN_CONTEXT_DEFAULT_MAX_TOKENS, PluginCallReason, PluginContextProviderDef, PluginRunKind,
    PluginState, PluginToolOutcome, ProjectSettingsFile, WorkspacePaths,
};
use flow_engine::{
    InstalledPluginInput, PluginLayerInputs, PluginOverrides, prompt_composer::cut_plugin_context,
    resolve_effective_plugins,
};
use flow_harnesses::{PluginCallLimits, PluginServerSpec, run_plugin_tool};
use serde_json::{Value, json};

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

/// Runs the providers each node opted in to with `query`, for work only. Nodes without a
/// provider are left out; with no opt-in anywhere nothing is read past the settings file and no
/// process starts.
pub async fn pinned_plugin_context(
    kind: PluginRunKind,
    nodes: &[ContextNode<'_>],
    workspace: &WorkspacePaths,
    data_dir: Option<&Path>,
    query: &str,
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
    let installed: Vec<InstalledPluginInput<'_>> = (listed.iter())
        .filter_map(|e| {
            Some(InstalledPluginInput {
                record: e.record.as_ref()?,
                manifest: &e.manifest,
                compatibility: &e.compatibility,
                review_hash: &e.review_hash,
                pin_matches: matches!(e.state, PluginState::Off | PluginState::On),
            })
        })
        .collect();
    for (node, agent) in nodes.iter().zip(&agents) {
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
        let effective = resolve_effective_plugins(&installed, &layers, kind, approved);
        let mut pinned = PinnedContext::default();
        for (plugin, input) in effective.iter().zip(&installed).filter(|(p, _)| p.enabled) {
            // The narrowest layer that names this plugin's providers decides.
            let chosen = [node.flow_node, agent.as_ref(), node.agent_file]
                .into_iter()
                .find_map(|l| l?.get(&plugin.plugin_id)?.context_providers.clone())
                .unwrap_or_default();
            let contributes = input.manifest.contributes.as_ref();
            let defs = contributes.map_or(&[][..], |c| c.context_providers.as_slice());
            for def in defs.iter().filter(|d| chosen.contains(&d.id)) {
                let source = format!("{}/{}", plugin.plugin_id, def.id);
                match run_provider(&cfg, input, plugin, def, workspace, query).await {
                    Ok(text) => pinned.parts.push((source, text)),
                    Err((notice, detail)) => {
                        let line = format!(
                            "[Context from plugin provider {source} is missing: {notice}.]"
                        );
                        pinned.parts.push((source.clone(), line));
                        let warning = format!("Plugin context provider {source}: {detail}");
                        pinned.warnings.push(warning);
                    }
                }
            }
        }
        if !pinned.parts.is_empty() {
            out.insert(node.node_id.clone(), pinned);
        }
    }
    out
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
) -> Result<String, (&'static str, String)> {
    let fail = |notice: &'static str| (notice, notice.to_owned());
    let server =
        (input.manifest.mcp_server.clone()).ok_or_else(|| fail("the plugin has no server"))?;
    let src = (cfg.sources.iter())
        .find(|s| s.id == input.record.source_id)
        .ok_or_else(|| fail("the plugin's source is gone"))?;
    let plugin_root = match src.kind {
        LibrarySourceKind::LocalFolder | LibrarySourceKind::BuiltinPlugin => {
            Some(PathBuf::from(&src.location))
        }
        LibrarySourceKind::GitHub => workspace.library_source_dir(&src.id),
        LibrarySourceKind::LocalMcp => None,
    };
    let plugin_root = plugin_root.ok_or_else(|| fail("the plugin's files are gone"))?;
    // The files must still be the approved ones right before the provider starts.
    let dir = plugin_root.clone();
    let hash = tokio::task::spawn_blocking(move || package_content_hash(&dir));
    let hash = hash.await.ok().flatten();
    if hash.is_none() || hash.as_ref() != input.record.content_hash.as_ref() {
        return Err(fail("the plugin's files changed since they were approved"));
    }
    let budget = def.max_tokens.unwrap_or(PLUGIN_CONTEXT_DEFAULT_MAX_TOKENS);
    let settings_json = serde_json::to_string(&plugin.settings)
        .map_err(|_| fail("the plugin's settings cannot be written"))?;
    let spec = PluginServerSpec {
        plugin_id: plugin.plugin_id.clone(),
        server,
        plugin_root,
        workspace_root: workspace.workspace_root.clone(),
        settings_json,
        run_id: None,
        env_names: input.manifest.env_names.clone(),
    };
    let args =
        json!({ "query": query, "token_budget": budget, "workspace": workspace.workspace_root });
    let reason = PluginCallReason::ContextProvider;
    let limits = PluginCallLimits::default();
    match run_plugin_tool(&spec, &def.tool, args, reason, &limits)
        .await
        .outcome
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

/// The text items of an MCP tool result's content, one after the other.
fn content_text(content: &Value) -> String {
    let items = content.as_array().map_or(&[][..], Vec::as_slice);
    let texts = items.iter().filter(|i| i["type"] == "text");
    let texts: Vec<&str> = texts.filter_map(|i| i["text"].as_str()).collect();
    texts.join("\n")
}
