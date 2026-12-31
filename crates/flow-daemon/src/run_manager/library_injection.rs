//! Workspace library, plugin enablement, local model server, and prompt/tool injection.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::{Path, PathBuf},
    sync::Arc,
};

use flow_contracts::{
    AgentId, AgentInvocation, AgentOverride, AgentProfile, AgentRuntimeConfig, ComposedPromptPart,
    ComposedSystemPrompt, ConversationMode, FieldValidationError, FlowGraph, HarnessCommandLine,
    HarnessRegistry, LibraryItemId, LibraryItemKind, LibrarySourceKind, LibrarySourceRecord,
    LibrarySourcesConfigFile, LocalServerProbe, McpServerSpec, NodeId, NodeKind, OutputKind,
    OverrideLayer, PluginId, PluginRunKind, PluginState, Project, ProjectAgentOverride,
    ProjectSettingsFile, PromptPartOrigin, RunId, SessionId, ToolEndpoint, ToolGrantSet, TurnId,
    WorkspacePaths, is_safe_relative_path,
    session_runtime::{ExecutionLane, InvocationKind},
};
use flow_engine::{
    InstalledPluginInput, LOCAL_MODEL_PREFIX, LibraryInjectionItem, PluginLayerInputs,
    PluginOverrides, PluginRunContext, RunAgentChanges, RunFolder, assemble_library_injection,
    asset_paths::{output_path_problem, resolve_output_path},
    compose_system_prompt_with_runtime_parts,
    coordinator::NodePermitFacts,
    find_agents_blocked_by_local_server, label_plugin_skill_parts,
    library_inject::RunPlugin,
    library_scan::scan_library_tree,
    resolve_agent, resolve_effective_plugins,
};
use flow_git_cas::worktree::probe_git_workspace;
use flow_harnesses::{runner::LOCAL_MODEL_SERVER_URL_VAR, tool_transport::plan_tool_run};

use crate::{
    agent_executor::PlannedNode,
    error::Spec002ApiError,
    library_db::{InstalledPluginExclusions, LibraryConfigStore},
    library_fetch::walk_library_files,
    overrides_db::{ALL_AGENTS_SCOPE_KEY, merge_plugin_overrides},
    plugin_context::{PluginHold, PluginInFlight, SavedPluginLayers},
    plugins_routes,
    settings::read_local_model_server_url,
};

use super::StartRunError;

fn extract_mcp_spec(raw: &str, name: &str) -> Option<McpServerSpec> {
    let root: serde_json::Map<String, serde_json::Value> = serde_json::from_str(raw).ok()?;
    let srv = root.get("mcpServers").or_else(|| root.get("servers"));
    let obj = srv
        .and_then(|s| s.get(name))
        .and_then(|v| v.as_object())
        .unwrap_or(&root);
    let command = obj.get("command")?.as_str()?.trim().to_owned();
    (!command.is_empty()).then_some(())?;
    let strs = |k| {
        obj.get(k)
            .into_iter()
            .filter_map(|v| v.as_array())
            .flatten()
            .filter_map(|v| v.as_str().map(str::to_owned))
    };
    let mut envs: BTreeSet<String> = strs("env_names").collect();
    if let Some(map) = obj.get("env").and_then(|v| v.as_object()) {
        envs.extend(map.keys().cloned());
    }
    Some(McpServerSpec {
        name: name.to_owned(),
        command,
        args: strs("args").collect(),
        env_names: envs.into_iter().collect(),
    })
}

fn load_source_items(src: &LibrarySourceRecord, dir: &Path) -> Vec<LibraryInjectionItem> {
    let Ok((files, _)) = walk_library_files(dir, src.subpath.as_deref()) else {
        return Vec::new();
    };
    let fmap: HashMap<&str, &str> = files
        .iter()
        .filter_map(|f| Some((f.rel_path.as_str(), f.content.as_deref()?)))
        .collect();
    let (items, _, _) = scan_library_tree(&src.id, &files, &[], &BTreeMap::new());
    let scan_root = src
        .subpath
        .as_deref()
        .filter(|s| is_safe_relative_path(s))
        .map_or_else(|| dir.to_path_buf(), |s| dir.join(s));
    items
        .into_iter()
        .filter_map(|mut item| {
            item.enabled = src.enabled_item_ids.contains(&item.id);
            let parent = item.rel_path.rsplit_once('/').map_or("", |(p, _)| p);
            let item_dir = if parent.is_empty() {
                scan_root.clone()
            } else {
                scan_root.join(parent)
            };
            let (mut content, mut mcp_def) = (None, None);
            match item.kind {
                LibraryItemKind::Plugin => {
                    if let Some(m) = item.plugin_manifest.as_mut() {
                        if let Some(mcp) = m.mcp_server.as_mut() {
                            for arg in &mut mcp.args {
                                let rel = arg
                                    .strip_prefix(&format!("{parent}/"))
                                    .unwrap_or(arg.as_str());
                                if !arg.starts_with('-')
                                    && is_safe_relative_path(rel)
                                    && item_dir.join(rel).is_file()
                                {
                                    *arg = item_dir.join(rel).to_string_lossy().into_owned();
                                }
                            }
                        }
                        content = m.skill_file.as_deref().and_then(|sf| {
                            let rel = if parent.is_empty() {
                                sf.to_owned()
                            } else {
                                format!("{parent}/{sf}")
                            };
                            fmap.get(rel.as_str()).map(|s| (*s).to_owned())
                        });
                    }
                }
                LibraryItemKind::Skill | LibraryItemKind::Command | LibraryItemKind::Rule => {
                    content = fmap.get(item.rel_path.as_str()).map(|s| (*s).to_owned());
                }
                LibraryItemKind::McpServer => {
                    mcp_def = fmap
                        .get(item.rel_path.as_str())
                        .and_then(|r| extract_mcp_spec(r, &item.name));
                }
                LibraryItemKind::AgentTemplate | LibraryItemKind::CustomAgent => return None,
            }
            Some(LibraryInjectionItem {
                item,
                resolved_content: content,
                resolved_root_dir: Some(item_dir),
                mcp_def,
            })
        })
        .collect()
}

/// The skill, rule and command texts a node's composed system prompt carries. Plugin texts come
/// only from the injection's effective plugins (`plugin_skills`), never from catalog flags.
fn node_skills_and_rules<'a>(
    attached: &'a [LibraryInjectionItem],
    plugin_skills: &'a [(String, String)],
) -> Vec<(&'a str, &'a str)> {
    let library = attached
        .iter()
        .filter(|e| e.item.enabled)
        .filter_map(|e| match e.item.kind {
            LibraryItemKind::Skill | LibraryItemKind::Rule | LibraryItemKind::Command => e
                .resolved_content
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|body| (e.item.name.as_str(), body)),
            LibraryItemKind::Plugin
            | LibraryItemKind::McpServer
            | LibraryItemKind::AgentTemplate
            | LibraryItemKind::CustomAgent => None,
        });
    let plugins = plugin_skills.iter().map(|(n, b)| (n.as_str(), b.as_str()));
    library.chain(plugins).collect()
}

fn compose_agent_and_skills_without_project(
    agent_system_prompt: &str,
    agent_name: &str,
    skills_and_rules: &[(&str, &str)],
    runtime_parts: &[ComposedPromptPart],
) -> Option<ComposedSystemPrompt> {
    let mut parts = Vec::new();
    let trimmed_agent = agent_system_prompt.trim();
    if !trimmed_agent.is_empty() {
        let source = (!agent_name.trim().is_empty()).then(|| agent_name.trim().to_owned());
        parts.push(ComposedPromptPart {
            origin: PromptPartOrigin::AgentSystem,
            source,
            content: trimmed_agent.to_owned(),
        });
    }
    for &(label, body) in skills_and_rules {
        let trimmed = body.trim();
        if !trimmed.is_empty() {
            let source = (!label.trim().is_empty()).then(|| label.trim().to_owned());
            parts.push(ComposedPromptPart {
                origin: PromptPartOrigin::SkillsAndRules,
                source,
                content: trimmed.to_owned(),
            });
        }
    }
    parts.extend(runtime_parts.iter().cloned());
    if parts.is_empty() {
        return None;
    }
    let rendered = parts
        .iter()
        .map(|p| p.content.as_str())
        .collect::<Vec<_>>()
        .join("\n\n");
    Some(ComposedSystemPrompt { parts, rendered })
}

/// What the permit pool needs of each agent node: a judge (verdict output) goes first, a local
/// model counts against the local cap, and a node holds the one-at-a-time tools of its agent.
pub(super) fn node_permit_facts(
    planned: &BTreeMap<NodeId, PlannedNode>,
    mut one_at_a_time: BTreeMap<NodeId, Vec<LibraryItemId>>,
) -> BTreeMap<NodeId, NodePermitFacts> {
    (planned.iter())
        .map(|(id, node)| {
            let judge = node.snapshot.output_contract.kind() == OutputKind::Verdict;
            let facts = NodePermitFacts {
                lane: if judge {
                    ExecutionLane::Judge
                } else {
                    ExecutionLane::Normal
                },
                local_model: node.snapshot.model.starts_with(LOCAL_MODEL_PREFIX),
                exclusive_items: one_at_a_time.remove(id).unwrap_or_default(),
            };
            (id.clone(), facts)
        })
        .collect()
}

/// What the project's settings file changes in its agents (`agent_overrides`): its change for
/// every agent and its change for each. A file that cannot be read changes nothing, as for the
/// nodes it switches off.
pub(crate) async fn read_project_agent_changes(
    settings_file: &Path,
) -> (Option<AgentOverride>, Vec<(AgentId, AgentOverride)>) {
    match crate::overrides_db::read_settings_file_overrides(settings_file).await {
        Ok((all, rows)) => (
            all.map(|row| row.override_patch),
            (rows.into_iter())
                .filter_map(|row| Some((row.agent_id?, row.override_patch)))
                .collect(),
        ),
        Err(err) => {
            tracing::warn!(error = %err, "the project's agent overrides cannot be read");
            (None, Vec::new())
        }
    }
}

/// Points every agent on a `local/<id>` model at the local model server of the app settings:
/// its harness class writes its own per-run config, and the address (never a key) marks the
/// run, so a failure is checked against that address before it can read as a quota.
///
/// # Errors
/// A field error naming each agent on a `local/<id>` model when no address is saved.
pub(super) async fn apply_local_model_server(
    flow: &mut FlowGraph,
    workspace: &WorkspacePaths,
    data_dir: &Path,
    run_id: &RunId,
    agents: &BTreeMap<AgentId, AgentProfile>,
    (node_overrides, changes): (&BTreeMap<NodeId, AgentOverride>, RunAgentChanges<'_>),
    harness_registry: &dyn HarnessRegistry,
) -> Result<(), StartRunError> {
    let url = read_local_model_server_url(data_dir).await;
    for node in &mut flow.nodes {
        let NodeKind::Harness {
            agent_id: Some(aid),
            harness_id: Some(hid),
            env,
            scratch_files,
            ..
        } = &mut node.kind
        else {
            continue;
        };
        let (Some(profile), Some(harness)) = (agents.get(aid), harness_registry.get(hid)) else {
            continue;
        };
        let layers = changes.layers(&node.id, Some(aid), node_overrides.get(&node.id));
        let harnesses = flow_engine::descriptors_by_id(harness_registry);
        let resolved = resolve_agent(profile, &layers, &harnesses);
        let Some(model_id) = resolved
            .model
            .as_deref()
            .and_then(|m| m.strip_prefix(LOCAL_MODEL_PREFIX))
        else {
            continue;
        };
        let Some(url) = url.as_deref() else {
            let mut effective = profile.clone();
            if let AgentRuntimeConfig::CliHarness { model, .. } = &mut effective.runtime {
                *model = resolved.model.clone().unwrap_or_default();
            }
            let fields = find_agents_blocked_by_local_server(
                &[effective],
                &LocalServerProbe::NotConfigured,
            )
            .into_iter()
            .map(|_| FieldValidationError {
                field: format!("nodes.{}", node.id),
                code: "local_server_not_configured".to_owned(),
                message: format!(
                    "{} uses a local model, but no local model server address is saved in Settings.",
                    profile.name
                ),
            })
            .collect::<Vec<_>>();
            if fields.is_empty() {
                continue;
            }
            return Err(StartRunError::Diagnostics {
                validation_errors: Vec::new(),
                fields,
            });
        };
        if !harness.harness_capabilities().local_model_server {
            continue;
        }
        let Some(scratch_dir) = workspace.run_scratch_dir(run_id, &node.id) else {
            continue;
        };
        let mut cmd = HarnessCommandLine {
            env: env.take().unwrap_or_default(),
            scratch_files: scratch_files.take().unwrap_or_default(),
            ..HarnessCommandLine::default()
        };
        harness.attach_local_model_server(&mut cmd, &scratch_dir, url, model_id);
        cmd.env
            .set
            .insert(LOCAL_MODEL_SERVER_URL_VAR.to_owned(), url.to_owned());
        *env = Some(cmd.env);
        *scratch_files = (!cmd.scratch_files.is_empty()).then_some(cmd.scratch_files);
    }
    Ok(())
}

/// What a run's nodes need to reach the agent tool service: each node's grant, and the
/// daemon's endpoint and helper program.
pub(super) struct NodeToolWiring<'a> {
    pub(super) planned: &'a BTreeMap<NodeId, PlannedNode>,
    pub(super) question_parts: &'a BTreeMap<NodeId, (ComposedPromptPart, ComposedPromptPart)>,
    pub(super) endpoint: &'a ToolEndpoint,
    pub(super) helper: &'a Path,
    /// Offered each node's effective plugins, for the helper's plugin form.
    pub(super) plugins: &'a crate::tool_service::PluginOffers,
    /// Held for each plugin the run uses, from here to the run's end.
    pub(super) inflight: &'a Arc<PluginInFlight>,
}

impl NodeToolWiring<'_> {
    /// The node's grant, when it grants at least one tool.
    fn granted(&self, node_id: &NodeId) -> Option<&ToolGrantSet> {
        let grants = self.planned.get(node_id).map(|node| &node.grants);
        grants.filter(|g| !g.tools.is_empty())
    }
}

/// The project's change to every agent (`"__all__"`) and then to this agent: a user layer.
pub(crate) fn project_agent_plugins(
    agent_id: &AgentId,
    ps: &ProjectSettingsFile,
) -> Option<PluginOverrides> {
    let changes = |id: &str| {
        (ps.agent_overrides.iter().flatten())
            .find(|o| o.agent_id.as_str() == id)
            .and_then(|o| o.changes.plugins.as_ref())
    };
    merge_plugin_overrides(changes(ALL_AGENTS_SCOPE_KEY), changes(agent_id.as_str()))
}

/// The plugins effective for one kind of invocation, each with its installed source.
fn run_plugins_for(
    installed: &[InstalledPluginInput<'_>],
    layers: &PluginLayerInputs<'_>,
    kind: PluginRunKind,
    definitions_approved: bool,
) -> Vec<RunPlugin> {
    let effective = resolve_effective_plugins(installed, layers, kind, definitions_approved);
    (effective.into_iter().zip(installed))
        .filter(|(p, _)| p.enabled)
        .map(|(plugin, i)| RunPlugin {
            plugin,
            source_id: i.record.source_id.clone(),
        })
        .collect()
}

/// What one run's library injection hands back: the composed prompts for work and, where
/// plugins resolve differently for a consult, for consults; activity notes by node; the plugin
/// MCP server each node's command carries; and the holds of the plugins the run uses.
#[derive(Default)]
pub(super) struct InjectionOutput {
    pub(super) composed_prompts: BTreeMap<NodeId, ComposedSystemPrompt>,
    /// A consult's system parts per node: an empty list when the consult resolution adds nothing,
    /// so a consult never falls back to the work parts (which can carry plugin skills).
    pub(super) consult_prompts: BTreeMap<NodeId, Vec<ComposedPromptPart>>,
    pub(super) plugin_notes: Vec<(NodeId, String)>,
    pub(super) plugin_servers: BTreeMap<NodeId, crate::agent_executor::WiredPluginServer>,
    pub(super) plugin_holds: Vec<PluginHold>,
    /// The library and plugin MCP servers each node's command line was built with.
    pub(super) mcp: BTreeMap<NodeId, Vec<McpServerSpec>>,
    /// The local tools with "one at a time" on that each node's agent has (after its overrides).
    pub(super) one_at_a_time: BTreeMap<NodeId, Vec<LibraryItemId>>,
    /// The library text put in front of each node's prompt template, for a CLI whose class takes
    /// no system prompt (`HarnessCapabilities::system_prompt`): recorded once, as system parts.
    pub(super) prepends: BTreeMap<NodeId, String>,
}

/// Borrowed inputs for workspace library and plugin injection across all nodes of a run.
pub(super) struct LibraryInjectionContext<'a> {
    pub(super) workspace: &'a WorkspacePaths,
    pub(super) data_dir: Option<&'a Path>,
    pub(super) run_id: &'a RunId,
    pub(super) agents: &'a BTreeMap<AgentId, AgentProfile>,
    pub(super) node_overrides: &'a BTreeMap<NodeId, AgentOverride>,
    pub(super) project: Option<&'a Project>,
    pub(super) harness_registry: &'a dyn HarnessRegistry,
    pub(super) tools: NodeToolWiring<'a>,
    pub(super) scope: PluginRunScope<'a>,
}

/// The project's changes to its agents (`agent_overrides` of `.prometheon/settings.json`),
/// read only when an asset worker is planned. A file that cannot be read replaces nothing.
pub(super) async fn project_agent_overrides(
    settings: &Path,
    planned: &BTreeMap<NodeId, PlannedNode>,
) -> Vec<ProjectAgentOverride> {
    if !planned.values().any(|p| p.snapshot.asset_worker.is_some()) {
        return Vec::new();
    }
    let raw = tokio::fs::read_to_string(settings)
        .await
        .unwrap_or_default();
    (serde_json::from_str::<ProjectSettingsFile>(&raw).ok())
        .and_then(|ps| ps.agent_overrides)
        .unwrap_or_default()
}

/// Pure. Each planned asset worker's output path: its agent's own, or the last layer that
/// replaces it (the flow node, the project for every agent and for this one, the session's
/// start). The winner goes into the node's snapshot; one a run cannot use fails the start with
/// its sentence.
pub(super) fn place_output_paths(
    planned: &mut BTreeMap<NodeId, PlannedNode>,
    node_overrides: &BTreeMap<NodeId, AgentOverride>,
    project: &[ProjectAgentOverride],
    session: Option<&BTreeMap<NodeId, AgentOverride>>,
) -> Result<(), StartRunError> {
    let changes_of = |id: &str| {
        (project.iter())
            .find(|o| o.agent_id.as_str() == id)
            .map(|o| &o.changes)
    };
    let mut fields = Vec::new();
    for (node_id, plan) in planned.iter_mut() {
        let agent_id = plan.snapshot.agent_id.as_str();
        let Some(worker) = plan.snapshot.asset_worker.as_mut() else {
            continue;
        };
        let layers: Vec<_> = [
            (OverrideLayer::FlowNode, node_overrides.get(node_id)),
            (
                OverrideLayer::ProjectAllAgents,
                changes_of(ALL_AGENTS_SCOPE_KEY),
            ),
            (OverrideLayer::Project, changes_of(agent_id)),
            (OverrideLayer::Session, session.and_then(|s| s.get(node_id))),
        ]
        .into_iter()
        .filter_map(|(layer, ov)| ov.map(|ov| (layer, ov)))
        .collect();
        let (path, _) = resolve_output_path(&worker.output_path, &layers);
        if let Some((code, message)) = output_path_problem(&path) {
            fields.push(FieldValidationError {
                field: format!("nodes.{node_id}.asset_output_path"),
                code: code.to_owned(),
                message,
            });
        }
        worker.output_path = path;
    }
    match fields.first().map(|f| f.message.clone()) {
        Some(message) => Err(StartRunError::Spec002(Spec002ApiError::unprocessable(
            message, fields,
        ))),
        None => Ok(()),
    }
}

/// Pure. The installed plugins some layer of this run turns on (the app, the project, the
/// project's change to its agents, an agent file of the flow, a flow node): only these can be
/// effective, so only their packages are read and hashed at run start.
fn plugins_some_layer_turns_on(
    cfg: &LibrarySourcesConfigFile,
    ps: &ProjectSettingsFile,
    flow: &FlowGraph,
    agents: &BTreeMap<AgentId, AgentProfile>,
    node_overrides: &BTreeMap<NodeId, AgentOverride>,
) -> BTreeSet<PluginId> {
    let on = |layer: Option<&PluginOverrides>| -> Vec<PluginId> {
        (layer.into_iter().flatten())
            .filter(|(_, o)| o.enabled == Some(true))
            .map(|(id, _)| id.clone())
            .collect()
    };
    let mut ids: BTreeSet<PluginId> = (cfg.installed_plugins.iter().flatten())
        .filter(|r| r.app_enabled)
        .map(|r| r.plugin_id.clone())
        .collect();
    ids.extend(on(ps.plugins.as_ref()));
    for o in ps.agent_overrides.iter().flatten() {
        ids.extend(on(o.changes.plugins.as_ref()));
    }
    for node in &flow.nodes {
        if let NodeKind::Harness {
            agent_id: Some(aid),
            ..
        } = &node.kind
        {
            let file = agents.get(aid).and_then(|p| p.ui_meta.as_ref());
            ids.extend(on(file.and_then(|m| m.plugins.as_ref())));
        }
        ids.extend(on(node_overrides
            .get(&node.id)
            .and_then(|o| o.plugins.as_ref())));
    }
    ids
}

/// Who runs a node's plugins: the session and turn ids, and whether nodes work in Git worktrees.
#[derive(Clone, Copy)]
pub(super) struct PluginRunScope<'a> {
    pub(super) session: Option<(&'a SessionId, &'a TurnId)>,
    /// The project's and the session's changes laid over each node's own.
    pub(super) changes: RunAgentChanges<'a>,
    pub(super) is_git_workspace: bool,
    /// The run's other writable Git folders, named in each node's prompt by its worktree of
    /// each; and those reached inside the node's own worktree (folder id, path in the repository).
    pub(super) folders: (&'a [RunFolder], &'a [(String, PathBuf)]),
}

/// `project` as one node of a run sees it: each other writable Git folder of the run at the
/// node's run worktree of it ([`WorkspacePaths::run_folder_worktree`]), or inside the node's own
/// worktree ([`WorkspacePaths::run_worktree`]) for one its own branch holds; never the user's.
fn on_run_worktrees(
    project: &Project,
    (folders, inside): (&[RunFolder], &[(String, PathBuf)]),
    workspace: &WorkspacePaths,
    run_id: &RunId,
    node_id: &NodeId,
) -> Project {
    let join = |tree: PathBuf, rel: &Path| {
        if rel.as_os_str().is_empty() {
            tree
        } else {
            tree.join(rel)
        }
    };
    let mut seen = project.clone();
    for linked in &mut seen.linked_folders {
        let own = (folders.iter()).find(|f| f.id == linked.id).and_then(|f| {
            let tree = workspace.run_folder_worktree(run_id, node_id, &f.slug)?;
            Some(join(tree, &f.prefix))
        });
        let within = (inside.iter())
            .find(|(id, _)| *id == linked.id)
            .and_then(|(_, rel)| Some(join(workspace.run_worktree(run_id, node_id)?, rel)));
        if let Some(path) = own.or(within) {
            linked.path = path;
        }
    }
    seen
}

/// The project's other writable Git folders, each with the commit a run's nodes start from
/// there: the session unit's branch head (`bases`, which also names the folders a session's run
/// works on), else the folder's `HEAD`. A plain folder of the workspace's own checkout, and in a
/// session any folder of its repository (they share the session's branches), is reached inside
/// the node's own worktree instead (folder id, its path in the repository).
pub(super) async fn run_folders(
    project: &Project,
    root: &Path,
    bases: Option<&BTreeMap<String, String>>,
) -> (Vec<RunFolder>, Vec<(String, PathBuf)>) {
    let own = probe_git_workspace(root).await;
    let root = tokio::fs::canonicalize(root)
        .await
        .unwrap_or_else(|_| root.to_path_buf());
    let (mut folders, mut inside): (Vec<RunFolder>, _) = (Vec::new(), Vec::new());
    let writable = (project.linked_folders.iter())
        .filter(|f| f.access == flow_contracts::FolderAccessMode::ReadWrite);
    for folder in writable {
        let Some(info) = probe_git_workspace(&folder.path).await else {
            continue;
        };
        let repo =
            (tokio::fs::canonicalize(&folder.path).await).unwrap_or_else(|_| folder.path.clone());
        let shared = own.as_ref().filter(|o| o.common_dir == info.common_dir);
        if repo == root {
            continue;
        }
        if let Some(own) = shared
            && (own.toplevel == info.toplevel || bases.is_some())
        {
            inside.push((folder.id.clone(), info.prefix));
            continue;
        }
        let base = match bases {
            Some(bases) => match bases.get(&folder.id) {
                Some(base) => base.clone(),
                None => continue,
            },
            None => info.head_commit,
        };
        let slug: String = (folder.label.trim().chars())
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c.to_ascii_lowercase()
                } else {
                    '-'
                }
            })
            .collect();
        let slug = slug.trim_matches('-');
        let taken = slug.is_empty() || folders.iter().any(|f| f.slug == slug);
        folders.push(RunFolder {
            id: folder.id.clone(),
            slug: if taken {
                folder.id.clone()
            } else {
                slug.to_owned()
            },
            repo,
            prefix: info.prefix,
            base,
            in_workspace_repo: shared.is_some(),
        });
    }
    (folders, inside)
}

/// Library and plugin injection for every agent node. Built and boxed in its own frame so
/// [`super::launch`] (on the take-back/requeue stack path) does not hold the injection future on
/// its own stack.
pub(super) fn apply_workspace_library_injection_boxed<'a>(
    flow: &'a mut FlowGraph,
    ctx: LibraryInjectionContext<'a>,
) -> std::pin::Pin<Box<dyn Future<Output = InjectionOutput> + Send + 'a>> {
    Box::pin(apply_workspace_library_injection(flow, ctx))
}

struct ResolvedNodePlugins {
    run_plugins: BTreeMap<NodeId, Vec<RunPlugin>>,
    consult_plugins: BTreeMap<NodeId, Vec<RunPlugin>>,
    node_work_switches: BTreeMap<NodeId, BTreeMap<PluginId, BTreeMap<String, bool>>>,
    node_consult_switches: BTreeMap<NodeId, BTreeMap<PluginId, BTreeMap<String, bool>>>,
    one_at_a_time: BTreeMap<NodeId, Vec<LibraryItemId>>,
    holds: Vec<PluginHold>,
    has_refs: bool,
    any_granted: bool,
}

/// Resolves per-node plugins, switch overrides, `PluginOffers`, and exclusive local MCP tools.
fn resolve_node_plugins(
    flow: &FlowGraph,
    ctx: &LibraryInjectionContext<'_>,
    cfg: &LibrarySourcesConfigFile,
    ps: &ProjectSettingsFile,
    listed: &[flow_contracts::PluginListEntry],
    holds: Vec<(PluginId, PluginHold)>,
    notes: &mut Vec<(NodeId, String)>,
) -> ResolvedNodePlugins {
    let harnesses = flow_engine::descriptors_by_id(ctx.harness_registry);
    let res_agent = |p: &AgentProfile, nid: &NodeId| {
        resolve_agent(
            p,
            &(ctx.scope.changes).layers(nid, Some(&p.id), ctx.node_overrides.get(nid)),
            &harnesses,
        )
    };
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
    // A Git plugin some node would have on, but whose files this project has no copy of yet:
    // said in the run instead of dropped in silence.
    let unfetched: Vec<InstalledPluginInput<'_>> = (listed.iter())
        .filter(|e| e.state_reason.as_deref() == Some(plugins_routes::NOT_FETCHED))
        .filter_map(|e| {
            Some(InstalledPluginInput {
                record: e.record.as_ref()?,
                manifest: &e.manifest,
                compatibility: &e.compatibility,
                review_hash: &e.review_hash,
                pin_matches: true,
            })
        })
        .collect();
    let mut note_unfetched = |node: &NodeId, layers: &PluginLayerInputs<'_>, approved: bool| {
        for p in run_plugins_for(&unfetched, layers, PluginRunKind::Work, approved) {
            let id = &p.plugin.plugin_id;
            notes.push((
                node.clone(),
                format!("Plugin {id} is not fetched into this project yet; turn it on again or update it."),
            ));
        }
    };
    let unapproved_write_switch_ids = flow
        .ui_meta
        .as_ref()
        .and_then(|m| m.unapproved_write_switch_node_ids.as_deref())
        .unwrap_or(&[]);
    let merged_node_ov = |node: &flow_contracts::FlowNode| match (
        ctx.node_overrides.get(&node.id),
        node.ui_meta
            .as_ref()
            .and_then(|m| m.override_patch.as_ref()),
    ) {
        (Some(base), Some(patch)) => Some(crate::overrides_db::merge_agent_override(base, patch)),
        (Some(ov), None) | (None, Some(ov)) => Some(ov.clone()),
        (None, None) => None,
    };
    let resolve_switches_for = |switch_layers: &[(OverrideLayer, &AgentOverride)],
                                kind: PluginRunKind,
                                unapproved: bool|
     -> BTreeMap<PluginId, BTreeMap<String, bool>> {
        let mut by_plugin = BTreeMap::new();
        for p in &installed {
            let declared = p
                .manifest
                .contributes
                .as_ref()
                .map_or(&[][..], |c| c.agent_switches.as_slice());
            if declared.is_empty() {
                continue;
            }
            let resolved = flow_engine::plugin_enablement::resolve_plugin_switches(
                &p.record.plugin_id,
                declared,
                switch_layers,
                kind,
                unapproved,
            );
            by_plugin.insert(p.record.plugin_id.clone(), resolved.values);
        }
        by_plugin
    };

    let mut run_plugins: BTreeMap<NodeId, Vec<RunPlugin>> = BTreeMap::new();
    let mut consult_plugins: BTreeMap<NodeId, Vec<RunPlugin>> = BTreeMap::new();
    let mut node_work_switches: BTreeMap<NodeId, BTreeMap<PluginId, BTreeMap<String, bool>>> =
        BTreeMap::new();
    let mut node_consult_switches: BTreeMap<NodeId, BTreeMap<PluginId, BTreeMap<String, bool>>> =
        BTreeMap::new();
    let mut code_plugins: Vec<Vec<RunPlugin>> = Vec::new();
    for node in &flow.nodes {
        let session_plugins = ctx
            .scope
            .changes
            .session
            .and_then(|by_node| by_node.get(&node.id))
            .and_then(|o| o.plugins.as_ref());
        // A Code node reaches the plugins on for its own work (no agent layers) through the helper.
        if matches!(node.kind, NodeKind::Code { .. }) && !installed.is_empty() {
            let node_ov = merged_node_ov(node);
            let flow_node = node_ov.as_ref().and_then(|o| o.plugins.as_ref());
            let layers = PluginLayerInputs {
                app_settings: &cfg.plugin_settings,
                project: ps,
                agent_file: None,
                agent: None,
                flow_node,
                session: session_plugins,
            };
            let approved =
                !flow_engine::plugin_enablement::has_non_switch_plugin_changes(flow_node);
            note_unfetched(&node.id, &layers, approved);
            let work = run_plugins_for(&installed, &layers, PluginRunKind::Work, approved);
            let switch_layers = (ctx.scope.changes).layers(&node.id, None, node_ov.as_ref());
            let unapproved = unapproved_write_switch_ids.contains(&node.id);
            let switches = resolve_switches_for(&switch_layers, PluginRunKind::Work, unapproved);
            let saved = SavedPluginLayers {
                agent_id: None,
                agent_file: None,
                flow_node: flow_node.cloned(),
                ..SavedPluginLayers::default()
            }
            .with_plugin_switches(
                (ctx.run_id, &node.id, PluginRunKind::Work),
                PluginRunKind::Work,
                switches,
            );
            (ctx.tools.plugins).offer((ctx.run_id, &node.id, PluginRunKind::Work), &work, saved);
            code_plugins.push(work);
        }
        let NodeKind::Harness {
            agent_id: Some(aid),
            ..
        } = &node.kind
        else {
            continue;
        };
        let Some(profile) = ctx.agents.get(aid).filter(|_| !installed.is_empty()) else {
            continue;
        };
        let node_ov = merged_node_ov(node);
        let agent = project_agent_plugins(&profile.id, ps);
        let agent_file = profile.ui_meta.as_ref().and_then(|m| m.plugins.as_ref());
        let flow_node = node_ov.as_ref().and_then(|o| o.plugins.as_ref());
        let layers = PluginLayerInputs {
            app_settings: &cfg.plugin_settings,
            project: ps,
            agent_file,
            agent: agent.as_ref(),
            flow_node,
            session: session_plugins,
        };
        // Approved only while neither definition file changes plugin enablement/settings/providers:
        // switches alone on an agent or flow step do not turn a plugin on.
        let approved = !flow_engine::plugin_enablement::has_non_switch_plugin_changes(agent_file)
            && !flow_engine::plugin_enablement::has_non_switch_plugin_changes(flow_node);
        note_unfetched(&node.id, &layers, approved);
        let resolve = |kind| run_plugins_for(&installed, &layers, kind, approved);
        let work = resolve(PluginRunKind::Work);
        let consult = resolve(PluginRunKind::Consult);
        let agent_base = AgentOverride {
            plugins: agent_file.cloned(),
            legacy_fields: profile
                .ui_meta
                .as_ref()
                .map_or_default(|m| m.legacy_fields.clone()),
            ..AgentOverride::default()
        };
        let mut switch_layers = vec![(OverrideLayer::Agent, &agent_base)];
        switch_layers.extend((ctx.scope.changes).layers(
            &node.id,
            Some(&profile.id),
            node_ov.as_ref(),
        ));
        // Only persisted quarantine entries force write switches off over higher layers.
        let unapproved = unapproved_write_switch_ids.contains(&node.id);
        let work_switches = resolve_switches_for(&switch_layers, PluginRunKind::Work, unapproved);
        let consult_switches =
            resolve_switches_for(&switch_layers, PluginRunKind::Consult, unapproved);
        let id = &node.id;
        let saved = SavedPluginLayers {
            agent_id: Some(profile.id.clone()),
            agent_file: agent_file.cloned(),
            flow_node: flow_node.cloned(),
            ..SavedPluginLayers::default()
        };
        (ctx.tools.plugins).offer(
            (ctx.run_id, id, PluginRunKind::Work),
            &work,
            saved.clone().with_plugin_switches(
                (ctx.run_id, id, PluginRunKind::Work),
                PluginRunKind::Work,
                work_switches.clone(),
            ),
        );
        (ctx.tools.plugins).offer(
            (ctx.run_id, id, PluginRunKind::Consult),
            &consult,
            saved.with_plugin_switches(
                (ctx.run_id, id, PluginRunKind::Consult),
                PluginRunKind::Consult,
                consult_switches.clone(),
            ),
        );
        if !work.is_empty() {
            node_work_switches.insert(node.id.clone(), work_switches);
            node_consult_switches.insert(node.id.clone(), consult_switches);
            consult_plugins.insert(node.id.clone(), consult);
            run_plugins.insert(node.id.clone(), work);
        }
    }

    // A node holds each tool of its agent that only one run may use at a time: an enabled local
    // MCP server with "one at a time" on, unless the node's override takes it away.
    let exclusive: Vec<&LibraryItemId> = (cfg.local_mcp_servers.iter())
        .filter(|m| m.enabled && m.one_at_a_time == Some(true))
        .map(|m| &m.id)
        .collect();
    let one_at_a_time: BTreeMap<NodeId, Vec<LibraryItemId>> = (flow.nodes.iter())
        .filter(|_| !exclusive.is_empty())
        .filter_map(|n| {
            let NodeKind::Harness {
                agent_id: Some(aid),
                ..
            } = &n.kind
            else {
                return None;
            };
            let ids = res_agent(ctx.agents.get(aid)?, &n.id)
                .tools
                .library_item_ids;
            let held: Vec<LibraryItemId> = (exclusive.iter())
                .filter(|tool| ids.iter().any(|id| id == tool.as_str()))
                .map(|tool| (*tool).clone())
                .collect();
            (!held.is_empty()).then(|| (n.id.clone(), held))
        })
        .collect();
    let has_refs = flow.nodes.iter().any(|n| {
        matches!(
            &n.kind,
            NodeKind::Harness {
                agent_id: Some(aid),
                ..
            } if ctx.agents.get(aid).is_some_and(|p| !res_agent(p, &n.id).tools.library_item_ids.is_empty())
        )
    });
    let any_granted = (flow.nodes.iter()).any(|n| ctx.tools.granted(&n.id).is_some());
    // Only the plugins some node's work, consult or Code node uses stay held for the run.
    let used: BTreeSet<&PluginId> = (run_plugins.values().chain(consult_plugins.values()))
        .chain(&code_plugins)
        .flatten()
        .map(|p| &p.plugin.plugin_id)
        .collect();
    let holds: Vec<PluginHold> = (holds.into_iter())
        .filter(|(id, _)| used.contains(id))
        .map(|(_, hold)| hold)
        .collect();

    ResolvedNodePlugins {
        run_plugins,
        consult_plugins,
        node_work_switches,
        node_consult_switches,
        one_at_a_time,
        holds,
        has_refs,
        any_granted,
    }
}

/// Scans builtin, folder, GitHub, and local MCP library sources on a blocking thread.
fn load_library_catalog(
    workspace: &WorkspacePaths,
    data_dir: Option<&Path>,
    cfg: &LibrarySourcesConfigFile,
) -> Vec<LibraryInjectionItem> {
    let store = LibraryConfigStore::new(data_dir.unwrap_or_else(|| Path::new("")));
    let mut catalog = Vec::new();
    let installed_sources = InstalledPluginExclusions::of(cfg);
    catalog.extend(
        store
            .discover_builtin_plugin_sources()
            .into_iter()
            .flat_map(|(s, d)| load_source_items(&s, &d)),
    );
    for src in &cfg.sources {
        let dir = match src.kind {
            LibrarySourceKind::LocalFolder | LibrarySourceKind::BuiltinPlugin => {
                Some(PathBuf::from(&src.location)).filter(|p| p.is_dir())
            }
            // An installed Git plugin loads only from a Git copy.
            LibrarySourceKind::GitHub => workspace.library_source_dir(&src.id).filter(|p| {
                p.is_dir()
                    && (!installed_sources.source_ids.contains(&src.id) || p.join(".git").is_dir())
            }),
            LibrarySourceKind::LocalMcp => None,
        };
        if let Some(d) = dir {
            catalog.extend(load_source_items(src, &d));
        }
    }
    // An installed plugin's package adds only its plugin entry, and only through the
    // resolver (the assembler matches it to an effective plugin of the same source).
    catalog.retain(|e| {
        e.item.kind == LibraryItemKind::Plugin
            || !installed_sources.excludes(&e.item.source_id, e.item.plugin_manifest.as_ref())
    });
    catalog.extend(
        cfg.local_mcp_servers
            .iter()
            .map(LibraryInjectionItem::from_local_mcp),
    );
    catalog
}

fn with_root_placeholder(proj: &Project) -> Project {
    let mut rp = proj.clone();
    let ph = PathBuf::from("{{project.root_path}}");
    rp.linked_folders
        .iter_mut()
        .filter(|f| f.path == proj.root_path)
        .for_each(|f| f.path.clone_from(&ph));
    rp.root_path = ph;
    rp
}

/// Applies library, plugin, system/consult prompt, and tool command-line injection to one harness node.
fn inject_harness_node(
    node: &mut flow_contracts::FlowNode,
    ctx: &LibraryInjectionContext<'_>,
    resolved_plugins: &ResolvedNodePlugins,
    catalog: &[LibraryInjectionItem],
    baseline: &[String],
    out: &mut InjectionOutput,
) {
    let NodeKind::Harness {
        agent_id: Some(aid),
        harness_id: Some(hid),
        args_template,
        prompt_template,
        env,
        scratch_files,
        stdin,
        ..
    } = &mut node.kind
    else {
        return;
    };
    let (Some(profile), Some(harness)) = (ctx.agents.get(aid), ctx.harness_registry.get(hid))
    else {
        return;
    };
    let resolved = resolve_agent(
        profile,
        &(ctx.scope.changes).layers(
            &node.id,
            Some(&profile.id),
            ctx.node_overrides.get(&node.id),
        ),
        &flow_engine::descriptors_by_id(ctx.harness_registry),
    );
    // Each other writable Git folder is named by this node's worktree of it.
    let node_project = ctx
        .project
        .map(|p| on_run_worktrees(p, ctx.scope.folders, ctx.workspace, ctx.run_id, &node.id));
    let (project, run_project) = (
        node_project.as_ref(),
        node_project.as_ref().map(with_root_placeholder),
    );
    let plugins = resolved_plugins
        .run_plugins
        .get(&node.id)
        .map_or(&[][..], Vec::as_slice);
    let effective = |e: &LibraryInjectionItem| {
        let m = e.item.plugin_manifest.as_ref();
        m.is_some_and(|m| {
            (plugins.iter()).any(|p| {
                p.plugin.plugin_id.as_str() == m.plugin_id && p.source_id == e.item.source_id
            })
        })
    };
    let attached: Vec<_> = catalog
        .iter()
        .filter(|e| {
            (resolved.tools.library_item_ids.iter()).any(|id| id == e.item.id.as_str())
                || (e.item.kind == LibraryItemKind::Plugin && effective(e))
        })
        .cloned()
        .collect();

    let caps = harness.harness_capabilities();
    let assemble = |kind, plugins: &[RunPlugin], plugin_switches| {
        let pctx = PluginRunContext {
            node_id: &node.id,
            agent_id: Some(aid),
            session_id: ctx.scope.session.map(|(s, _)| s),
            turn_id: ctx.scope.session.map(|(_, t)| t),
            kind,
            plugins,
            baseline_env_names: if plugins.is_empty() { &[] } else { baseline },
        };
        match plugin_switches {
            Some(s) => flow_engine::library_inject::assemble_library_injection_with_switches(
                &resolved.tools,
                &attached,
                &caps,
                ctx.workspace,
                ctx.run_id,
                &pctx,
                Some(s),
            ),
            None => assemble_library_injection(
                &resolved.tools,
                &attached,
                &caps,
                ctx.workspace,
                ctx.run_id,
                &pctx,
            ),
        }
    };
    let mut asm = assemble(
        PluginRunKind::Work,
        plugins,
        resolved_plugins.node_work_switches.get(&node.id),
    );
    out.plugin_notes
        .extend(asm.withheld_plugin_servers.iter().map(|id| {
        let note = format!(
            "Plugin {id}'s server was not started for this step: one plugin server runs per step."
        );
        (node.id.clone(), note)
    }));
    // A node working in a Git worktree gives its plugin server that worktree as its
    // workspace root; the plugin's data folder stays the project's one folder.
    if let Some(root) = asm.env.set.get_mut("PROMETHEON_WORKSPACE_ROOT")
        && ctx.scope.is_git_workspace
        && let Some(tree) = ctx.workspace.run_worktree(ctx.run_id, &node.id)
    {
        *root = tree.to_string_lossy().into_owned();
    }
    let node_questions = ctx.tools.question_parts.get(&node.id);
    let work_runtime: &[ComposedPromptPart] = match node_questions {
        Some((work_part, _)) => std::slice::from_ref(work_part),
        None => &[],
    };
    let consult_runtime: &[ComposedPromptPart] = match node_questions {
        Some((_, consult_part)) => std::slice::from_ref(consult_part),
        None => &[],
    };
    let skills_and_rules = node_skills_and_rules(&attached, &asm.plugin_skills);
    let compose = |skills: &[(&str, &str)], runtime: &[ComposedPromptPart]| match project {
        Some(proj) => Some(compose_system_prompt_with_runtime_parts(
            &resolved.system_prompt,
            Some(&resolved.name),
            proj,
            skills,
            resolved.output_contract.kind(),
            runtime,
        )),
        None => compose_agent_and_skills_without_project(
            &resolved.system_prompt,
            &resolved.name,
            skills,
            runtime,
        ),
    };
    if let Some(mut composed) = compose(&skills_and_rules, work_runtime) {
        label_plugin_skill_parts(&mut composed.parts, &asm);
        out.composed_prompts.insert(node.id.clone(), composed);
    }
    // A consult of this node gets the plugins and question rules resolved for a consult,
    // never the work ones.
    if let Some(consult) = resolved_plugins.consult_plugins.get(&node.id) {
        let consult_asm = assemble(
            PluginRunKind::Consult,
            consult,
            resolved_plugins.node_consult_switches.get(&node.id),
        );
        let skills = node_skills_and_rules(&attached, &consult_asm.plugin_skills);
        let mut parts = compose(&skills, consult_runtime).map_or_else(Vec::new, |c| c.parts);
        label_plugin_skill_parts(&mut parts, &consult_asm);
        out.consult_prompts.insert(node.id.clone(), parts);
    } else if !consult_runtime.is_empty() {
        let mut parts =
            compose(&skills_and_rules, consult_runtime).map_or_else(Vec::new, |c| c.parts);
        label_plugin_skill_parts(&mut parts, &asm);
        out.consult_prompts.insert(node.id.clone(), parts);
    }

    let granted = ctx.tools.granted(&node.id);
    if attached.is_empty() && run_project.is_none() && granted.is_none() && work_runtime.is_empty()
    {
        return;
    }

    let sys = if let Some(ref rp) = run_project {
        let exec_skills: &[(&str, &str)] = if caps.system_prompt {
            &skills_and_rules
        } else {
            &[]
        };
        compose_system_prompt_with_runtime_parts(
            &resolved.system_prompt,
            Some(&resolved.name),
            rp,
            exec_skills,
            resolved.output_contract.kind(),
            work_runtime,
        )
        .rendered
    } else {
        let mut s = resolved.system_prompt.clone();
        if !asm.system_prompt_append.is_empty() {
            if !s.trim().is_empty() {
                s.push_str("\n\n");
            }
            s.push_str(&asm.system_prompt_append);
        }
        for part in work_runtime {
            if !s.trim().is_empty() {
                s.push_str("\n\n");
            }
            s.push_str(&part.content);
        }
        s
    };
    let invocation = AgentInvocation {
        read_only_dirs: None,
        model: resolved.model.clone(),
        effort: resolved.effort.clone(),
        system_prompt: sys,
        prompt: "{{prompt}}".into(),
        conversation: ConversationMode::Fresh,
        permissions: asm.permissions,
        working_dir: PathBuf::new(),
        extra_dirs: Vec::new(),
        mcp_servers: asm.mcp_servers,
        scratch_dir: ctx
            .workspace
            .run_scratch_dir(ctx.run_id, &node.id)
            .unwrap_or_default(),
        resume_session_id: None,
        fork_session: None,
        stdin_prompt: None,
        workspace_root: Some(ctx.workspace.workspace_root.clone()),
        // The node's layers as its agent was resolved with: the project's switch counts.
        sub_agents: flow_engine::invocation_sub_agents(
            (ctx.scope.changes.layers(
                &node.id,
                Some(&profile.id),
                ctx.node_overrides.get(&node.id),
            ))
            .iter()
            .rev()
            .find_map(|(_, ov)| ov.sub_agents),
            caps.sub_agents,
        ),
    };
    // A granted node reaches the tool service the way every invocation does: the tool MCP
    // server beside its library ones when its CLI takes MCP (else the runner's PATH helper).
    // The plugin whose MCP server this command carries (at most one per step).
    let wired = plugins.iter().find(|p| {
        let id = p.plugin.plugin_id.as_str();
        invocation.mcp_servers.iter().any(|s| s.name == id)
    });
    if !invocation.mcp_servers.is_empty() {
        out.mcp
            .insert(node.id.clone(), invocation.mcp_servers.clone());
    }
    let (cmd, servers) = match granted {
        Some(grants) => {
            let (endpoint, helper) = (ctx.tools.endpoint, ctx.tools.helper);
            let kind = InvocationKind::Work;
            let plan = plan_tool_run(
                harness.as_ref(),
                kind,
                &invocation,
                grants,
                endpoint,
                helper,
            );
            // As `plan_tool_run` built it: the tool server replaces a server of its name.
            let wiring = &plan.wiring.mcp_servers;
            let mut servers = invocation.mcp_servers;
            servers.retain(|s| wiring.iter().all(|w| w.name != s.name));
            servers.extend(wiring.iter().cloned());
            (plan.command_line, servers)
        }
        None => (
            harness.build_invocation(&invocation),
            invocation.mcp_servers,
        ),
    };
    if let Some(p) = wired.filter(|p| {
        servers
            .iter()
            .any(|s| s.name == p.plugin.plugin_id.as_str())
    }) {
        let server = crate::agent_executor::WiredPluginServer {
            plugin_id: p.plugin.plugin_id.clone(),
            source_id: p.source_id.clone(),
            servers,
        };
        out.plugin_servers.insert(node.id.clone(), server);
    }
    *args_template = cmd.args;
    *stdin = cmd.stdin;
    let mut menv = cmd.env;
    menv.remove.extend(asm.env.remove);
    menv.set.extend(asm.env.set);
    *env = (!menv.set.is_empty() || !menv.remove.is_empty()).then_some(menv);
    let mut msf = cmd.scratch_files;
    msf.extend(asm.scratch_files);
    *scratch_files = (!msf.is_empty()).then_some(msf);
    if !asm.task_prompt_prepend.is_empty() {
        *prompt_template = if prompt_template.trim().is_empty() {
            asm.task_prompt_prepend.clone()
        } else {
            format!("{}\n\n{prompt_template}", asm.task_prompt_prepend)
        };
        out.prepends
            .insert(node.id.clone(), asm.task_prompt_prepend);
    }
}

/// Applies workspace library and plugin injection across all nodes of `flow`. Plugins come only
/// from the enablement resolver: a plugin listed in any state other than Off or On, or that no
/// layer turns on, adds nothing.
async fn apply_workspace_library_injection(
    flow: &mut FlowGraph,
    ctx: LibraryInjectionContext<'_>,
) -> InjectionOutput {
    // A settings file that exists but cannot be read means no plugin for this run (fail closed).
    let (ps, ps_error) = match tokio::fs::read_to_string(&ctx.workspace.settings_file).await {
        Ok(raw) => match serde_json::from_str::<ProjectSettingsFile>(&raw) {
            Ok(ps) => (ps, None),
            Err(e) => (ProjectSettingsFile::default(), Some(e.to_string())),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            (ProjectSettingsFile::default(), None)
        }
        Err(e) => (ProjectSettingsFile::default(), Some(e.to_string())),
    };
    let cfg = match ctx.data_dir {
        Some(dir) => {
            let dir = dir.to_path_buf();
            tokio::task::spawn_blocking(move || {
                LibraryConfigStore::new(&dir).load().unwrap_or_default()
            })
            .await
            .unwrap_or_default()
        }
        None => LibrarySourcesConfigFile::default(),
    };
    let mut notes = Vec::new();
    let any_installed = cfg
        .installed_plugins
        .as_ref()
        .is_some_and(|l| !l.is_empty());
    if let Some(err) = ps_error.as_ref().filter(|_| any_installed) {
        let text = format!(
            "Plugins are off for this run: the project's .prometheon/settings.json cannot be read ({err})."
        );
        let agents = (flow.nodes.iter()).filter(|n| matches!(n.kind, NodeKind::Harness { .. }));
        notes.extend(agents.map(|n| (n.id.clone(), text.clone())));
    }
    // Each plugin some layer turns on is held first (one being uninstalled is left out), then
    // read as `GET /api/plugins` reads it for this workspace, off the async threads; a plugin no
    // layer turns on is neither read nor hashed.
    let candidates = if ps_error.is_some() || !any_installed {
        BTreeSet::new()
    } else {
        plugins_some_layer_turns_on(&cfg, &ps, flow, ctx.agents, ctx.node_overrides)
    };
    let mut holds: Vec<(PluginId, PluginHold)> = Vec::new();
    let agent_nodes: Vec<&NodeId> = (flow.nodes.iter())
        .filter(|n| matches!(n.kind, NodeKind::Harness { .. } | NodeKind::Code { .. }))
        .map(|n| &n.id)
        .collect();
    for id in candidates {
        if let Some(hold) = ctx.tools.inflight.hold(&id) {
            holds.push((id, hold));
        } else {
            let text = format!("Plugin {id} is being uninstalled, so this run goes without it.");
            notes.extend(agent_nodes.iter().map(|n| ((*n).clone(), text.clone())));
        }
    }
    let listed = if holds.is_empty() {
        Vec::new()
    } else {
        let (c, root) = (cfg.clone(), ctx.workspace.workspace_root.clone());
        let ids: BTreeSet<PluginId> = holds.iter().map(|(id, _)| id.clone()).collect();
        let read = move || plugins_routes::installed_entries_of(&c, &root, &ids);
        tokio::task::spawn_blocking(read).await.unwrap_or_default()
    };

    let resolved_plugins = resolve_node_plugins(flow, &ctx, &cfg, &ps, &listed, holds, &mut notes);
    if !resolved_plugins.has_refs
        && resolved_plugins.run_plugins.is_empty()
        && ctx.project.is_none()
        && !resolved_plugins.any_granted
        && ctx.tools.question_parts.is_empty()
    {
        return InjectionOutput {
            plugin_notes: notes,
            plugin_holds: resolved_plugins.holds,
            one_at_a_time: resolved_plugins.one_at_a_time,
            ..InjectionOutput::default()
        };
    }

    let catalog = if resolved_plugins.has_refs || !resolved_plugins.run_plugins.is_empty() {
        let ws = ctx.workspace.clone();
        let data_dir = ctx.data_dir.map(Path::to_path_buf);
        tokio::task::spawn_blocking(move || load_library_catalog(&ws, data_dir.as_deref(), &cfg))
            .await
            .unwrap_or_default()
    } else {
        Vec::new()
    };

    let mut out = InjectionOutput {
        plugin_notes: notes,
        plugin_holds: resolved_plugins.holds,
        one_at_a_time: resolved_plugins.one_at_a_time,
        ..InjectionOutput::default()
    };
    let resolved_plugins = ResolvedNodePlugins {
        holds: Vec::new(),
        one_at_a_time: BTreeMap::new(),
        ..resolved_plugins
    };
    // The OS baseline variable NAMES a plugin server inherits (never values).
    let baseline: Vec<String> = flow_harnesses::os_baseline_env_names()
        .map(str::to_owned)
        .collect();
    for node in &mut flow.nodes {
        inject_harness_node(node, &ctx, &resolved_plugins, &catalog, &baseline, &mut out);
    }
    out
}

#[cfg(test)]
mod tests {
    use flow_contracts::{FlowId, HarnessId};

    use super::*;

    #[test]
    fn an_off_plugin_leaves_the_composed_system_prompt_byte_identical() {
        let manifest: flow_contracts::PrometheonPluginManifest =
            serde_json::from_value(serde_json::json!({
                "schema_version": 2,
                "plugin_id": "knowledge",
                "name": "Knowledge",
                "version": "1.0.0",
                "description": "Fixture plugin",
                "capabilities": ["mcp_tools", "skill"],
                "env_names": [],
                "settings_schema": [],
                "mcp_server": {
                    "command": "node",
                    "args": ["${PROMETHEON_PLUGIN_ROOT}/server.mjs"],
                    "transport": "stdio"
                },
                "skill_file": "SKILL.md"
            }))
            .unwrap_or_else(|e| panic!("manifest: {e}"));
        let item = |id: &str, kind, text: &str| LibraryInjectionItem {
            item: flow_contracts::LibraryScannedItem {
                id: LibraryItemId::new(id),
                source_id: flow_contracts::LibrarySourceId::new("src"),
                kind,
                name: id.to_owned(),
                description: String::new(),
                rel_path: String::new(),
                env_names: Vec::new(),
                warnings: Vec::new(),
                // Turned on by a catalog flag (legacy `enabled_plugins`), not by the resolver.
                enabled: true,
                usage_count: 0,
                cli_support: Vec::new(),
                plugin_manifest: (kind == LibraryItemKind::Plugin).then(|| manifest.clone()),
                content_preview: None,
            },
            resolved_content: Some(text.to_owned()),
            resolved_root_dir: None,
            mcp_def: None,
        };
        let rule = item("rule", LibraryItemKind::Rule, "Keep it pure.");
        let with_plugin = [
            rule.clone(),
            item("knowledge", LibraryItemKind::Plugin, "Plugin text"),
        ];
        let (ws, run_id, node) = (
            WorkspacePaths::of(Path::new("/w")),
            RunId::from("run"),
            NodeId::from("n"),
        );
        let caps = flow_contracts::HarnessCapabilities {
            system_prompt: true,
            mcp: true,
            ..Default::default()
        };
        let compose = |attached: &[LibraryInjectionItem]| {
            let ctx = PluginRunContext {
                node_id: &node,
                agent_id: None,
                session_id: None,
                turn_id: None,
                kind: PluginRunKind::Work,
                plugins: &[],
                baseline_env_names: &[],
            };
            let perms = flow_contracts::ToolPermissions {
                read: true,
                edit: true,
                shell: true,
                web: true,
                library_item_ids: Vec::new(),
            };
            let asm = assemble_library_injection(&perms, attached, &caps, &ws, &run_id, &ctx);
            let skills = node_skills_and_rules(attached, &asm.plugin_skills);
            let composed = compose_agent_and_skills_without_project("Be brief.", "a", &skills, &[]);
            (composed, asm)
        };
        let (with, without) = (compose(&with_plugin), compose(&[rule]));
        assert_eq!(with, without);
        assert!(with.0.is_some_and(|c| !c.rendered.contains("Plugin text")));
    }

    /// A plugin's skill is labelled with its plugin, while a library skill of the same name keeps
    /// its label, and the composed prompt's bytes are the same as before the labels.
    #[test]
    fn plugin_skill_labels_name_their_own_plugin_and_leave_the_prompt_bytes_unchanged() {
        let skill = LibraryInjectionItem {
            item: flow_contracts::LibraryScannedItem {
                id: LibraryItemId::new("notes"),
                source_id: flow_contracts::LibrarySourceId::new("src"),
                kind: LibraryItemKind::Skill,
                name: "Brain notes".to_owned(),
                description: String::new(),
                rel_path: String::new(),
                env_names: Vec::new(),
                warnings: Vec::new(),
                enabled: true,
                usage_count: 0,
                cli_support: Vec::new(),
                plugin_manifest: None,
                content_preview: None,
            },
            resolved_content: Some("Library text".to_owned()),
            resolved_root_dir: None,
            mcp_def: None,
        };
        let (ws, run_id, node) = (
            WorkspacePaths::of(Path::new("/w")),
            RunId::from("run"),
            NodeId::from("n"),
        );
        let ctx = PluginRunContext {
            node_id: &node,
            agent_id: None,
            session_id: None,
            turn_id: None,
            kind: PluginRunKind::Work,
            plugins: &[],
            baseline_env_names: &[],
        };
        let perms = flow_contracts::ToolPermissions {
            read: true,
            edit: true,
            shell: true,
            web: true,
            library_item_ids: Vec::new(),
        };
        let caps = flow_contracts::HarnessCapabilities {
            system_prompt: true,
            ..Default::default()
        };
        let attached = [skill];
        let mut asm = assemble_library_injection(&perms, &attached, &caps, &ws, &run_id, &ctx);
        // Two plugins name a skill alike: each is labelled with its own plugin.
        for (plugin, text) in [("brain", " Plugin text "), ("other", "Other text")] {
            (asm.plugin_skills).push(("Brain notes".to_owned(), text.to_owned()));
            (asm.plugin_skill_owners).push(Some(PluginId::new(plugin)));
        }
        let skills = node_skills_and_rules(&attached, &asm.plugin_skills);
        let before = compose_agent_and_skills_without_project("Be brief.", "a", &skills, &[])
            .unwrap_or_else(|| panic!("composed"));
        let mut after = before.clone();
        label_plugin_skill_parts(&mut after.parts, &asm);
        let text = |c: &ComposedSystemPrompt| {
            (c.parts.iter().map(|p| p.content.as_str()))
                .collect::<Vec<_>>()
                .join("\n\n")
        };
        assert_eq!(
            (text(&after), &after.rendered),
            (text(&before), &before.rendered)
        );
        let labels: Vec<_> = (after.parts.iter())
            .map(|p| (p.origin, p.source.as_deref()))
            .collect();
        assert_eq!(
            labels,
            [
                (PromptPartOrigin::AgentSystem, Some("a")),
                (PromptPartOrigin::SkillsAndRules, Some("Brain notes")),
                (PromptPartOrigin::PluginSkill, Some("brain/Brain notes")),
                (PromptPartOrigin::PluginSkill, Some("other/Brain notes")),
            ]
        );
    }

    /// A consult of a node is composed from the plugins resolved for a consult, which never hold
    /// a plugin that is off for a consult.
    #[tokio::test]
    async fn a_consult_gets_the_plugins_resolved_for_a_consult() {
        let tmp = tempfile::TempDir::new().unwrap_or_else(|e| panic!("tmp: {e}"));
        let (data, ws, plugin) = (
            tmp.path().join("data"),
            tmp.path().join("ws"),
            tmp.path().join("p"),
        );
        for d in [&data, &ws, &plugin] {
            std::fs::create_dir_all(d).unwrap_or_else(|e| panic!("dir: {e}"));
        }
        let manifest = serde_json::json!({ "schema_version": 2, "plugin_id": "consult-probe",
            "name": "Probe", "version": "1.0.0", "description": "Probe.", "capabilities": ["skill"],
            "env_names": [], "skill_file": "SKILL.md", "settings_schema": [{ "key": "w",
            "label": "W", "field_type": "boolean", "default_value": false, "permission": true }] });
        std::fs::write(plugin.join("prometheon-plugin.json"), manifest.to_string())
            .and_then(|()| std::fs::write(plugin.join("SKILL.md"), "PROBE-SKILL\n"))
            .unwrap_or_else(|e| panic!("plugin: {e}"));
        let store = LibraryConfigStore::new(&data);
        let installed = plugins_routes::install_approved(&store, &plugin, true).await;
        assert_eq!(installed, Ok(()));

        let profile = (crate::agent_configs::preconfigured_agent_profiles().into_iter())
            .find(|p| matches!(&p.runtime, AgentRuntimeConfig::CliHarness { provider, .. } if provider.as_str() == "ClaudeCode"))
            .unwrap_or_else(|| panic!("a claude agent"));
        let node = NodeId::from("n");
        let kind = NodeKind::Harness {
            cli_bin: "claude".into(),
            args_template: Vec::new(),
            prompt_template: "{{prompt}}".into(),
            output_globs: Vec::new(),
            agent_id: Some(profile.id.clone()),
            harness_id: Some(HarnessId::new("ClaudeCode")),
            env: None,
            scratch_files: None,
            stdin: None,
            static_vars: None,
        };
        let (inputs, outputs) = flow_contracts::default_ports_for_kind(&kind);
        let mut flow = FlowGraph {
            id: FlowId::from("f"),
            name: "f".into(),
            description: String::new(),
            nodes: vec![flow_contracts::FlowNode {
                id: node.clone(),
                label: "n".into(),
                position: flow_contracts::NodePosition::default(),
                kind,
                inputs,
                outputs,
                ui_meta: None,
            }],
            edges: Vec::new(),
            ui_meta: None,
        };
        let agents = BTreeMap::from([(profile.id.clone(), profile)]);
        let registry = flow_harnesses::DefaultHarnessRegistry::default();
        let endpoint = ToolEndpoint {
            base_url: String::new(),
        };
        let out = apply_workspace_library_injection(
            &mut flow,
            LibraryInjectionContext {
                workspace: &WorkspacePaths::of(&ws),
                data_dir: Some(&data),
                run_id: &RunId::from("run"),
                agents: &agents,
                node_overrides: &BTreeMap::new(),
                project: None,
                harness_registry: &registry,
                tools: NodeToolWiring {
                    planned: &BTreeMap::new(),
                    question_parts: &BTreeMap::new(),
                    endpoint: &endpoint,
                    helper: Path::new(""),
                    plugins: &crate::tool_service::PluginOffers::default(),
                    inflight: &Arc::default(),
                },
                scope: PluginRunScope {
                    session: None,
                    changes: RunAgentChanges::default(),
                    is_git_workspace: false,
                    folders: (&[], &[]),
                },
            },
        )
        .await;
        let (work, consult, notes) = (out.composed_prompts, out.consult_prompts, out.plugin_notes);
        let rendered =
            |m: &BTreeMap<NodeId, ComposedSystemPrompt>| m.get(&node).map(|c| c.rendered.clone());
        assert!(
            rendered(&work).is_some_and(|r| r.contains("PROBE-SKILL")),
            "{work:?}"
        );
        // The consult prompt is composed from the consult resolution (here the same plugin, its
        // permission setting forced safe).
        let consult_text = consult.get(&node).map(|parts| {
            parts
                .iter()
                .map(|p| p.content.clone())
                .collect::<Vec<_>>()
                .join("\n")
        });
        assert!(
            consult_text.is_some_and(|r| r.contains("PROBE-SKILL")),
            "{consult:?}"
        );
        assert!(notes.is_empty());

        // A plugin off for a consult (a permission setting with no safe value: only a manifest
        // that skipped validation) is in the work resolution and not in the consult one.
        let no_safe: flow_contracts::PrometheonPluginManifest = serde_json::from_value(serde_json::json!({
            "schema_version": 2, "plugin_id": "p", "name": "P", "version": "1.0.0", "description": "P",
            "capabilities": ["skill"], "env_names": [], "settings_schema": [{ "key": "w",
            "label": "W", "field_type": "boolean", "permission": true }] }))
        .unwrap_or_else(|e| panic!("manifest: {e}"));
        let hash = flow_contracts::Blake3Hash::new("h");
        let record: flow_contracts::InstalledPluginRecord = serde_json::from_value(serde_json::json!({
            "plugin_id": "p", "source_id": "s", "version": "1.0.0",
            "pin": { "kind": "commit", "commit": "c" }, "app_enabled": true,
            "approval": { "status": "approved", "review": flow_contracts::PluginTrustReview::default(),
                "review_hash": "h", "approved_at_utc_ms": 1 } }))
        .unwrap_or_else(|e| panic!("record: {e}"));
        let installed = [InstalledPluginInput {
            record: &record,
            manifest: &no_safe,
            compatibility: &flow_contracts::PluginCompatibility::Compatible,
            review_hash: &hash,
            pin_matches: true,
        }];
        let ps = ProjectSettingsFile::default();
        let app = BTreeMap::new();
        let layers = PluginLayerInputs {
            app_settings: &app,
            project: &ps,
            agent_file: None,
            agent: None,
            flow_node: None,
            session: None,
        };
        let ids = |kind| run_plugins_for(&installed, &layers, kind, true).len();
        assert_eq!(
            (ids(PluginRunKind::Work), ids(PluginRunKind::Consult)),
            (1, 0)
        );
    }
}
