//! Five-layer agent override provenance resolver (HC1/HC7 pure core, zero I/O).

use std::collections::{BTreeMap, BTreeSet};

use flow_contracts::{
    AgentId, AgentOverride, AgentProfile, AgentRuntimeConfig, ContextMode, EffortId,
    FieldProvenance, HarnessDescriptor, HarnessId, LibraryItemId, NodeId, OverrideLayer,
    ResolvedAgentSettings, ToolPermissions,
};

use crate::asset_paths::resolve_output_path;

#[rustfmt::skip]
const KEYS: [&str; 16] = [
    "provider", "model", "effort", "temperature", "system_prompt", "main_prompt", "tools",
    "sub_agents", "multi_agent", "library_item_ids", "budgets",
    "fallback_models", "context_mode", "env_names", "enabled", "asset_output_path",
];

fn set_layer(prov: &mut BTreeMap<String, FieldProvenance>, key: &str, layer: OverrideLayer) {
    if let Some(entry) = prov.get_mut(key) {
        entry.layer = layer;
    }
}

fn deny(prov: &mut BTreeMap<String, FieldProvenance>, key: &str, reason: String) {
    if let Some(entry) = prov.get_mut(key) {
        entry.supported = false;
        entry.unsupported_reason = Some(reason);
    }
}

fn dedupe_ids(raw: &[String]) -> Vec<LibraryItemId> {
    let mut out = Vec::with_capacity(raw.len());
    for item in raw {
        if !item.trim().is_empty() {
            let id = LibraryItemId::new(item.clone());
            if !out.contains(&id) {
                out.push(id);
            }
        }
    }
    out
}

fn apply_library_items(
    items: &mut Vec<LibraryItemId>,
    tools: &mut ToolPermissions,
    ov: &AgentOverride,
) -> bool {
    let before = items.clone();
    if let Some(t) = &ov.tools {
        (tools.read, tools.edit, tools.shell, tools.web) = (t.read, t.edit, t.shell, t.web);
        if !t.library_item_ids.is_empty() {
            *items = dedupe_ids(&t.library_item_ids);
        }
    }
    if let Some(removed) = &ov.items_removed {
        items.retain(|id| !removed.contains(id));
    }
    if let Some(added) = &ov.items_added {
        for item in added {
            if !item.as_str().trim().is_empty() && !items.contains(item) {
                items.push(item.clone());
            }
        }
    }
    *items != before
}

/// The CLI an agent runs on and the model and effort that go to it, after its override layers:
/// the one resolution behind what the app says a node uses ([`resolve_agent_settings`]) and
/// what a run starts (`resolve_agent`, the binder).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CliChoice {
    pub provider: HarnessId,
    /// `None`: the CLI's own default model.
    pub model: Option<String>,
    pub effort: Option<EffortId>,
    pub provider_layer: OverrideLayer,
    pub model_layer: OverrideLayer,
    pub effort_layer: OverrideLayer,
    /// Why the effort a layer set was dropped: the model (or the CLI) does not take it.
    pub effort_dropped: Option<String>,
    /// The CLI whose model `model` is, when `provider` does not offer it: such an agent does
    /// not run ([`model_of_other_cli_reason`]).
    pub model_of_other_cli: Option<HarnessId>,
}

/// Folds `layers`, in the order given, over the agent's own CLI, model and effort (`base`).
/// A layer that changes the CLI without naming a model resets the model to the new CLI's
/// default (`None` when its catalogue names none), and one that names no effort clears the
/// effort, so neither a model nor an effort of the old CLI goes to the new one. An effort is
/// dropped only on what the catalogue says ([`CliChoice::effort_dropped`]): the resolved
/// model's entry lists efforts and not this one, or lists none while another model of the CLI
/// lists some. A CLI whose catalogue lists efforts for no model (its probe does not report
/// them) keeps the effort asked for. A model that the CLI's catalogue does not list but another
/// CLI's does is reported in [`CliChoice::model_of_other_cli`]; a model no catalogue knows is
/// left alone (catalogues come from the CLIs themselves and may be missing or late).
#[must_use]
pub fn resolve_cli_choice(
    base: (&HarnessId, Option<&str>, Option<&EffortId>),
    layers: &[(OverrideLayer, &AgentOverride)],
    harnesses: &BTreeMap<HarnessId, HarnessDescriptor>,
) -> CliChoice {
    let (provider, model, effort) = base;
    let mut c = CliChoice {
        provider: provider.clone(),
        model: model
            .map(str::trim)
            .filter(|m| !m.is_empty())
            .map(str::to_owned),
        effort: effort.filter(|e| !e.as_str().trim().is_empty()).cloned(),
        provider_layer: OverrideLayer::Agent,
        model_layer: OverrideLayer::Agent,
        effort_layer: OverrideLayer::Agent,
        effort_dropped: None,
        model_of_other_cli: None,
    };
    for &(layer, ov) in layers {
        if let Some(p) = &ov.provider
            && !p.as_str().trim().is_empty()
        {
            let changed = *p != c.provider;
            let old = std::mem::replace(&mut c.provider, p.clone());
            c.provider_layer = layer;
            if changed && ov.model.is_none() {
                c.model = (harnesses.get(&c.provider))
                    .and_then(|d| d.default_model.as_deref())
                    .map(str::trim)
                    .filter(|m| !m.is_empty())
                    .map(str::to_owned);
                c.model_layer = layer;
            }
            if changed && ov.effort.is_none() {
                if let Some(e) = c.effort.take() {
                    let name = |id: &HarnessId| {
                        (harnesses.get(id))
                            .map_or_else(|| id.to_string(), |d| d.display_name.clone())
                    };
                    c.effort_dropped = Some(format!(
                        "The effort '{e}' was set for {}; {} uses its own default",
                        name(&old),
                        name(&c.provider)
                    ));
                }
                c.effort_layer = layer;
            }
        }
        if let Some(m) = &ov.model {
            c.model = (!m.trim().is_empty()).then(|| m.clone());
            c.model_layer = layer;
        }
        if let Some(e) = &ov.effort {
            c.effort = (!e.as_str().trim().is_empty()).then(|| e.clone());
            c.effort_layer = layer;
            c.effort_dropped = None;
        }
    }
    let Some(desc) = harnesses.get(&c.provider) else {
        return c;
    };
    let known = |d: &HarnessDescriptor, id: &str| d.models.iter().any(|m| m.id == id);
    if let Some(mid) = c.model.as_deref()
        && !desc.models.is_empty()
        && !known(desc, mid)
    {
        c.model_of_other_cli = (harnesses.iter())
            .find(|(id, d)| **id != c.provider && known(d, mid))
            .map(|(id, _)| id.clone());
    }
    let dropped = c
        .effort
        .as_ref()
        .and_then(|cur| unsupported_effort(desc, c.model.as_deref(), cur));
    if let Some(msg) = dropped {
        c.effort = None;
        c.effort_layer = c.effort_layer.max(c.model_layer);
        c.effort_dropped = Some(msg);
    }
    c
}

/// Why `effort` does not go to `model` of the CLI `desc`, from what its catalogue says: the
/// model's entry lists efforts and not this one, or lists none while another model of the CLI
/// lists some. `None` when the catalogue does not say (no model, a model it does not list, or
/// a CLI whose catalogue lists efforts for no model): the effort goes to the CLI as asked.
#[must_use]
pub fn unsupported_effort(
    desc: &HarnessDescriptor,
    model: Option<&str>,
    effort: &EffortId,
) -> Option<String> {
    let mid = model.map(str::trim).filter(|m| !m.is_empty())?;
    let mdef = desc.models.iter().find(|m| m.id == mid)?;
    if mdef.efforts.is_empty() {
        let others = desc.models.iter().any(|m| !m.efforts.is_empty());
        return others.then(|| format!("Model '{}' does not support reasoning effort", mdef.id));
    }
    (!mdef.efforts.contains(effort))
        .then(|| format!("Effort '{effort}' is not supported by model '{}'", mdef.id))
}

impl CliChoice {
    /// Whether a layer chose the CLI or the model, so the pair is not the agent's own.
    #[must_use]
    pub fn layer_chose_cli_or_model(&self) -> bool {
        self.provider_layer != OverrideLayer::Agent || self.model_layer != OverrideLayer::Agent
    }
}

/// Why an agent whose model belongs to another CLI ([`CliChoice::model_of_other_cli`]) does
/// not run, in the words a person reads: the run is refused rather than the model swapped, so
/// nothing runs (or is billed) on a model nobody chose. Only where a layer chose the CLI or the
/// model: the agent's own pair runs as it always did (a CLI may still run a model its list no
/// longer names that another CLI lists), and the launch check only warns about it.
#[must_use]
pub fn model_of_other_cli_reason(
    choice: &CliChoice,
    harnesses: &BTreeMap<HarnessId, HarnessDescriptor>,
) -> Option<String> {
    let owner = choice.model_of_other_cli.as_ref()?;
    let model = choice.model.as_deref()?;
    if !choice.layer_chose_cli_or_model() {
        return None;
    }
    let name = |id: &HarnessId| {
        harnesses
            .get(id)
            .map_or_else(|| id.as_str().to_owned(), |d| d.display_name.clone())
    };
    let cli = name(&choice.provider);
    Some(format!(
        "The model '{model}' is a {} model, and {cli} cannot run it. Choose a {cli} model, or \
         leave the model empty to use {cli}'s default.",
        name(owner)
    ))
}

fn check_capabilities(
    s: &mut ResolvedAgentSettings,
    choice: &CliChoice,
    harnesses: &BTreeMap<HarnessId, HarnessDescriptor>,
) {
    if let Some(msg) = &choice.effort_dropped {
        deny(&mut s.provenance, "effort", msg.clone());
    }
    if let Some(reason) = model_of_other_cli_reason(choice, harnesses) {
        deny(&mut s.provenance, "model", reason);
    }
    let Some(desc) = harnesses.get(&s.provider) else {
        return;
    };
    let (cap, name) = (&desc.capabilities, &desc.display_name);
    if !cap.system_prompt {
        deny(
            &mut s.provenance,
            "system_prompt",
            format!("Harness '{name}' does not support a separate system prompt"),
        );
    }
    if !cap.sub_agents {
        s.sub_agents = false;
        deny(
            &mut s.provenance,
            "sub_agents",
            format!("'{name}' has no switch for its own sub-agents"),
        );
    }
    if desc.multi_agent.is_none() {
        deny(
            &mut s.provenance,
            "multi_agent",
            format!("'{name}' has no way to split a task between agents of its own"),
        );
    }
    if s.context_mode == ContextMode::Resume && !cap.resume {
        deny(
            &mut s.provenance,
            "context_mode",
            format!("Harness '{name}' does not support session resume"),
        );
    }
}

fn base_settings(profile: &AgentProfile) -> (ResolvedAgentSettings, bool) {
    let ui = profile.ui_meta.as_ref();
    let provenance = KEYS
        .into_iter()
        .map(|k| {
            (
                k.to_owned(),
                FieldProvenance {
                    layer: OverrideLayer::Agent,
                    supported: true,
                    unsupported_reason: None,
                },
            )
        })
        .collect();
    let mut s = ResolvedAgentSettings {
        agent_id: profile.id.clone(),
        provider: HarnessId::new(String::new()),
        model: None,
        effort: None,
        temperature: None,
        system_prompt: String::new(),
        main_prompt: String::new(),
        tools: ToolPermissions {
            read: false,
            edit: false,
            shell: false,
            web: false,
            library_item_ids: Vec::new(),
        },
        sub_agents: false,
        library_item_ids: Vec::new(),
        budgets: profile.budgets.clone(),
        fallback_models: ui.map_or_default(|m| m.fallback_models.clone()),
        context_mode: ui.and_then(|m| m.context_mode).unwrap_or_default(),
        env_names: ui.and_then(|m| m.env_names.clone()).unwrap_or_default(),
        enabled: true,
        runnable: false,
        not_runnable_reason: None,
        asset_output_path: None,
        provenance,
    };
    let is_custom = match &profile.runtime {
        AgentRuntimeConfig::CliHarness {
            provider,
            model,
            effort,
            system_prompt,
            main_prompt,
            tools,
            asset_worker: _,
        } => {
            s.provider = provider.clone();
            s.model = (!model.trim().is_empty()).then(|| model.clone());
            s.effort = effort
                .as_ref()
                .filter(|e| !e.as_str().trim().is_empty())
                .cloned();
            s.system_prompt.clone_from(system_prompt);
            s.main_prompt.clone_from(main_prompt);
            s.tools = tools.clone();
            s.library_item_ids = dedupe_ids(&tools.library_item_ids);
            false
        }
        AgentRuntimeConfig::CustomProgram { enabled, .. } => {
            s.enabled = *enabled;
            true
        }
    };
    (s, is_custom)
}

/// What a project changes in its agents (`settings.json` `agent_overrides`): its change for
/// every agent and its change for each one.
#[derive(Clone, Copy, Debug, Default)]
pub struct ProjectAgentChanges<'a> {
    pub all_agents: Option<&'a AgentOverride>,
    pub by_agent: &'a [(AgentId, AgentOverride)],
}

/// The override layers the agent `agent_id` of a flow node runs with, in the order OVERRIDES-02
/// applies them: the node's own changes (`flow_node`, in order), the project's change for every
/// agent, the project's change for `agent_id`, then the session's change for the node. A run
/// and the coordinator take an agent's layers from here alone, so both resolve it alike.
#[must_use]
pub fn node_agent_layers<'a>(
    agent_id: Option<&AgentId>,
    flow_node: &[&'a AgentOverride],
    project: ProjectAgentChanges<'a>,
    session: Option<&'a AgentOverride>,
) -> Vec<(OverrideLayer, &'a AgentOverride)> {
    let node = flow_node.iter().map(|ov| (OverrideLayer::FlowNode, *ov));
    let all = (project.all_agents).map(|ov| (OverrideLayer::ProjectAllAgents, ov));
    let own = (project.by_agent.iter())
        .filter(|(id, _)| agent_id == Some(id))
        .map(|(_, ov)| (OverrideLayer::Project, ov));
    let session = session.map(|ov| (OverrideLayer::Session, ov));
    node.chain(all).chain(own).chain(session).collect()
}

/// What a run lays over each flow node's own change: the project's changes and, in a session's
/// run, the session's change for each node.
#[derive(Clone, Copy, Debug, Default)]
pub struct RunAgentChanges<'a> {
    pub project: ProjectAgentChanges<'a>,
    pub session: Option<&'a BTreeMap<NodeId, AgentOverride>>,
}

impl<'a> RunAgentChanges<'a> {
    /// [`node_agent_layers`] for the node `node_id` running `agent_id` with its own change
    /// `flow_node`. A session's change may already be laid into `flow_node`; laid again on top
    /// it gives the same fields, now above the project's.
    #[must_use]
    pub fn layers<'b>(
        &self,
        node_id: &NodeId,
        agent_id: Option<&AgentId>,
        flow_node: Option<&'b AgentOverride>,
    ) -> Vec<(OverrideLayer, &'b AgentOverride)>
    where
        'a: 'b,
    {
        let own: Vec<&AgentOverride> = flow_node.into_iter().collect();
        let session = self.session.and_then(|by_node| by_node.get(node_id));
        node_agent_layers(agent_id, &own, self.project, session)
    }
}

/// Folds scoped [`AgentOverride`] layers in canonical [`OverrideLayer`] order
/// (`Agent -> FlowNode -> ProjectAllAgents -> Project -> Session`), validating model/effort
/// pairing and harness capabilities and tracking per-field [`FieldProvenance`].
#[must_use]
pub fn resolve_agent_settings(
    profile: &AgentProfile,
    layers: &[(OverrideLayer, &AgentOverride)],
    harnesses: &BTreeMap<HarnessId, HarnessDescriptor>,
    installed_harnesses: &BTreeSet<HarnessId>,
) -> ResolvedAgentSettings {
    let (mut s, is_custom) = base_settings(profile);
    let mut sorted: Vec<(OverrideLayer, &AgentOverride)> = layers.to_vec();
    sorted.sort_by_key(|(layer, _)| *layer);
    let base = (&s.provider, s.model.as_deref(), s.effort.as_ref());
    let choice = resolve_cli_choice(base, &sorted, harnesses);
    s.provider.clone_from(&choice.provider);
    s.model.clone_from(&choice.model);
    s.effort.clone_from(&choice.effort);
    set_layer(&mut s.provenance, "provider", choice.provider_layer);
    set_layer(&mut s.provenance, "model", choice.model_layer);
    set_layer(&mut s.provenance, "effort", choice.effort_layer);

    for (layer, ov) in sorted {
        macro_rules! ov_set {
            ($src:expr, $dst:expr, $key:literal) => {
                if let Some(v) = $src {
                    $dst = v;
                    set_layer(&mut s.provenance, $key, layer);
                }
            };
        }
        macro_rules! ov_clone {
            ($src:expr, $dst:expr, $key:literal) => {
                if let Some(v) = &$src {
                    $dst.clone_from(v);
                    set_layer(&mut s.provenance, $key, layer);
                }
            };
        }
        if let Some(t) = ov.temperature {
            s.temperature = Some(t);
            set_layer(&mut s.provenance, "temperature", layer);
        }
        ov_clone!(ov.system_prompt, s.system_prompt, "system_prompt");
        ov_clone!(ov.main_prompt, s.main_prompt, "main_prompt");
        if ov.tools.is_some() {
            set_layer(&mut s.provenance, "tools", layer);
        }
        if apply_library_items(&mut s.library_item_ids, &mut s.tools, ov) {
            set_layer(&mut s.provenance, "library_item_ids", layer);
        }
        ov_set!(ov.sub_agents, s.sub_agents, "sub_agents");
        if ov.multi_agent.is_some() {
            set_layer(&mut s.provenance, "multi_agent", layer);
        }
        ov_clone!(ov.budgets, s.budgets, "budgets");
        ov_clone!(ov.fallback_models, s.fallback_models, "fallback_models");
        ov_set!(ov.context_mode, s.context_mode, "context_mode");
        ov_clone!(ov.env_names, s.env_names, "env_names");
        ov_set!(ov.enabled, s.enabled, "enabled");
    }
    if let AgentRuntimeConfig::CliHarness {
        asset_worker: Some(worker),
        ..
    } = &profile.runtime
    {
        let (path, layer) = resolve_output_path(&worker.output_path, layers);
        s.asset_output_path = Some(path);
        set_layer(&mut s.provenance, "asset_output_path", layer);
    }

    s.tools.library_item_ids = s
        .library_item_ids
        .iter()
        .map(|id| id.as_str().to_owned())
        .collect();
    check_capabilities(&mut s, &choice, harnesses);
    let other_cli = model_of_other_cli_reason(&choice, harnesses);
    (s.runnable, s.not_runnable_reason) = if !s.enabled {
        (false, Some("Agent is disabled".to_owned()))
    } else if is_custom {
        (
            false,
            Some("Custom program agents are not runnable".to_owned()),
        )
    } else if !installed_harnesses.contains(&s.provider) {
        (
            false,
            Some(format!("CLI harness '{}' is not installed", s.provider)),
        )
    } else if let Some(reason) = other_cli {
        (false, Some(reason))
    } else {
        (true, None)
    };
    s
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use flow_contracts::{
        AgentId, AgentUiMetadata, EffortId, HarnessCapabilities, HarnessModelDef,
        InvocationBudgets, OutputContract,
    };

    use super::*;

    fn test_profile() -> AgentProfile {
        AgentProfile {
            id: AgentId::from("agt_dev"),
            project_id: None,
            name: "Dev".to_owned(),
            role: "Developer".to_owned(),
            avatar_cas_hash: None,
            runtime: AgentRuntimeConfig::CliHarness {
                provider: HarnessId::from("ClaudeCode"),
                model: "claude-opus-4-6".to_owned(),
                effort: Some(EffortId::new("high")),
                system_prompt: "base sys".to_owned(),
                main_prompt: "base main".to_owned(),
                tools: ToolPermissions {
                    read: true,
                    edit: true,
                    shell: false,
                    web: false,
                    library_item_ids: vec!["skill-a".to_owned(), "skill-a".to_owned()],
                },
                asset_worker: None,
            },
            output_contract: OutputContract::Any,
            budgets: InvocationBudgets {
                timeout_secs: NonZeroU32::MIN.saturating_add(299),
                max_turns: None,
                max_consults: None,
            },
            ui_meta: Some(AgentUiMetadata {
                fallback_models: vec!["claude-sonnet-4-6".to_owned()],
                ..AgentUiMetadata::default()
            }),
            created_at_utc_ms: 0,
            updated_at_utc_ms: 0,
            loop_guard: None,
            archived_at_utc_ms: None,
            deleted_at_utc_ms: None,
        }
    }

    fn test_harnesses() -> BTreeMap<HarnessId, HarnessDescriptor> {
        let mut map = BTreeMap::new();
        map.insert(
            HarnessId::from("ClaudeCode"),
            HarnessDescriptor {
                multi_agent: Some(flow_contracts::MultiAgentWay {
                    prompt_line: "Use separate subagents.".to_owned(),
                    quota_heavy: false,
                }),
                harness_id: HarnessId::from("ClaudeCode"),
                harness_class: "ClaudeCodeHarness".to_owned(),
                display_name: "Claude Code".to_owned(),
                binary_name: "claude".to_owned(),
                capabilities: HarnessCapabilities {
                    structured_stream: true,
                    system_prompt: true,
                    resume: true,
                    sub_agents: true,
                    mcp: true,
                    ..HarnessCapabilities::default()
                },
                commands: Vec::new(),
                models: vec![
                    HarnessModelDef {
                        id: "claude-opus-4-6".to_owned(),
                        label: "Opus".to_owned(),
                        efforts: vec![
                            EffortId::new("low"),
                            EffortId::new("medium"),
                            EffortId::new("high"),
                            EffortId::new("max"),
                        ],
                        default_effort: Some(EffortId::new("high")),
                        price_per_mtok: None,
                        supports_vision: None,
                        local: None,
                        tokenizer: None,
                    },
                    HarnessModelDef {
                        id: "claude-sonnet-4-6".to_owned(),
                        label: "Sonnet".to_owned(),
                        efforts: vec![EffortId::new("low"), EffortId::new("high")],
                        default_effort: Some(EffortId::new("high")),
                        price_per_mtok: None,
                        supports_vision: None,
                        local: None,
                        tokenizer: None,
                    },
                ],
                default_model: Some("claude-opus-4-6".to_owned()),
                install_hint: None,
                checked_versions: None,
                polling_tools: Vec::new(),
            },
        );
        map.insert(
            HarnessId::from("OpenCode"),
            HarnessDescriptor {
                multi_agent: None,
                harness_id: HarnessId::from("OpenCode"),
                harness_class: "OpenCodeHarness".to_owned(),
                display_name: "OpenCode".to_owned(),
                binary_name: "opencode".to_owned(),
                capabilities: HarnessCapabilities {
                    structured_stream: true,
                    system_prompt: false,
                    resume: false,
                    sub_agents: false,
                    mcp: false,
                    ..HarnessCapabilities::default()
                },
                commands: Vec::new(),
                models: vec![HarnessModelDef {
                    id: "oc-default".to_owned(),
                    label: "Default".to_owned(),
                    efforts: Vec::new(),
                    default_effort: None,
                    price_per_mtok: None,
                    supports_vision: None,
                    local: None,
                    tokenizer: None,
                }],
                default_model: Some("oc-default".to_owned()),
                install_hint: None,
                checked_versions: None,
                polling_tools: Vec::new(),
            },
        );
        map
    }

    #[test]
    fn folds_all_five_layers_with_provenance_and_library_isolation() {
        let profile = test_profile();
        let harnesses = test_harnesses();
        let installed = BTreeSet::from([HarnessId::from("ClaudeCode")]);

        let flow_ov = AgentOverride {
            main_prompt: Some("node prompt".to_owned()),
            items_added: Some(vec![LibraryItemId::from("mcp-git")]),
            ..AgentOverride::default()
        };
        let all_agents_ov = AgentOverride {
            env_names: Some(vec!["RUST_LOG".to_owned()]),
            ..AgentOverride::default()
        };
        let project_ov = AgentOverride {
            temperature: Some(0.3),
            items_removed: Some(vec![LibraryItemId::from("skill-a")]),
            ..AgentOverride::default()
        };
        let session_ov = AgentOverride {
            effort: Some(EffortId::new("low")),
            sub_agents: Some(true),
            multi_agent: Some(true),
            ..AgentOverride::default()
        };

        let resolved = resolve_agent_settings(
            &profile,
            &[
                (OverrideLayer::Session, &session_ov),
                (OverrideLayer::Project, &project_ov),
                (OverrideLayer::ProjectAllAgents, &all_agents_ov),
                (OverrideLayer::FlowNode, &flow_ov),
            ],
            &harnesses,
            &installed,
        );

        assert_eq!(resolved.main_prompt, "node prompt");
        assert_eq!(resolved.temperature, Some(0.3));
        assert_eq!(resolved.effort, Some(EffortId::new("low")));
        assert!(resolved.sub_agents);
        assert_eq!(resolved.env_names, vec!["RUST_LOG".to_owned()]);
        assert_eq!(
            resolved.library_item_ids,
            vec![LibraryItemId::from("mcp-git")]
        );
        assert_eq!(resolved.tools.library_item_ids, vec!["mcp-git".to_owned()]);
        assert!(resolved.runnable);
        assert_eq!(resolved.not_runnable_reason, None);

        assert_eq!(
            resolved.provenance.get("model").map(|p| p.layer),
            Some(OverrideLayer::Agent)
        );
        assert_eq!(
            resolved.provenance.get("main_prompt").map(|p| p.layer),
            Some(OverrideLayer::FlowNode)
        );
        assert_eq!(
            resolved.provenance.get("env_names").map(|p| p.layer),
            Some(OverrideLayer::ProjectAllAgents)
        );
        assert_eq!(
            resolved.provenance.get("library_item_ids").map(|p| p.layer),
            Some(OverrideLayer::Project)
        );
        assert_eq!(
            resolved.provenance.get("effort").map(|p| p.layer),
            Some(OverrideLayer::Session)
        );
        assert_eq!(
            (resolved.provenance.get("multi_agent")).map(|p| (p.layer, p.supported)),
            Some((OverrideLayer::Session, true))
        );
    }

    #[test]
    fn provider_switch_resets_model_clears_unsupported_effort_and_flags_capabilities() {
        let profile = test_profile();
        let harnesses = test_harnesses();
        let installed =
            BTreeSet::from([HarnessId::from("ClaudeCode"), HarnessId::from("OpenCode")]);

        let project_ov = AgentOverride {
            provider: Some(HarnessId::from("OpenCode")),
            context_mode: Some(ContextMode::Resume),
            sub_agents: Some(true),
            multi_agent: Some(true),
            ..AgentOverride::default()
        };

        let resolved = resolve_agent_settings(
            &profile,
            &[(OverrideLayer::Project, &project_ov)],
            &harnesses,
            &installed,
        );

        assert_eq!(resolved.provider, HarnessId::from("OpenCode"));
        assert_eq!(resolved.model.as_deref(), Some("oc-default"));
        assert_eq!(resolved.effort, None);
        assert!(!resolved.sub_agents);
        assert_eq!(
            resolved.provenance.get("model").map(|p| p.layer),
            Some(OverrideLayer::Project)
        );
        assert_eq!(
            resolved
                .provenance
                .get("effort")
                .map(|p| (p.layer, p.supported)),
            Some((OverrideLayer::Project, false))
        );
        assert_eq!(
            resolved
                .provenance
                .get("system_prompt")
                .map(|p| p.supported),
            Some(false)
        );
        assert_eq!(
            resolved.provenance.get("sub_agents").map(|p| p.supported),
            Some(false)
        );
        // OpenCode's test descriptor has no way to split a task between agents of its own.
        assert_eq!(
            (resolved.provenance.get("multi_agent")).map(|p| (p.layer, p.supported)),
            Some((OverrideLayer::Project, false))
        );
        assert_eq!(
            resolved.provenance.get("context_mode").map(|p| p.supported),
            Some(false)
        );
    }

    #[test]
    fn model_change_clears_incompatible_effort_and_preserves_provider() {
        let profile = test_profile();
        let harnesses = test_harnesses();
        let installed = BTreeSet::from([HarnessId::from("ClaudeCode")]);

        let flow_ov = AgentOverride {
            effort: Some(EffortId::new("max")),
            ..AgentOverride::default()
        };
        let session_ov = AgentOverride {
            model: Some("claude-sonnet-4-6".to_owned()),
            ..AgentOverride::default()
        };

        let resolved = resolve_agent_settings(
            &profile,
            &[
                (OverrideLayer::FlowNode, &flow_ov),
                (OverrideLayer::Session, &session_ov),
            ],
            &harnesses,
            &installed,
        );

        assert_eq!(resolved.provider, HarnessId::from("ClaudeCode"));
        assert_eq!(resolved.model.as_deref(), Some("claude-sonnet-4-6"));
        assert_eq!(resolved.effort, None);
        assert_eq!(
            resolved
                .provenance
                .get("effort")
                .map(|p| (p.layer, p.supported)),
            Some((OverrideLayer::Session, false))
        );
    }

    #[test]
    fn disabled_agent_allows_uninstalled_cli_while_enabled_reports_missing_cli() {
        let profile = test_profile();
        let harnesses = test_harnesses();
        let installed = BTreeSet::new();

        let enabled_missing = resolve_agent_settings(&profile, &[], &harnesses, &installed);
        assert!(enabled_missing.enabled);
        assert!(!enabled_missing.runnable);
        assert_eq!(
            enabled_missing.not_runnable_reason.as_deref(),
            Some("CLI harness 'ClaudeCode' is not installed")
        );

        let disable_ov = AgentOverride {
            enabled: Some(false),
            ..AgentOverride::default()
        };
        let disabled_missing = resolve_agent_settings(
            &profile,
            &[(OverrideLayer::FlowNode, &disable_ov)],
            &harnesses,
            &installed,
        );
        assert!(!disabled_missing.enabled);
        assert!(!disabled_missing.runnable);
        assert_eq!(
            disabled_missing.not_runnable_reason.as_deref(),
            Some("Agent is disabled")
        );
    }

    #[test]
    fn an_asset_workers_output_path_names_the_layer_it_came_from()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut worker = test_profile();
        if let AgentRuntimeConfig::CliHarness { asset_worker, .. } = &mut worker.runtime {
            *asset_worker = Some(serde_json::from_value(
                serde_json::json!({"ways": ["code"], "output_path": "art"}),
            )?);
        }
        let path = |raw: &str| -> Result<AgentOverride, String> {
            Ok(AgentOverride {
                asset_output_path: Some(flow_contracts::AssetFolder::new(raw)?),
                ..AgentOverride::default()
            })
        };
        let (node, project) = (path("node/{card}")?, path("project")?);
        let cases = [
            (&worker, vec![], Some("art"), OverrideLayer::Agent),
            (
                &worker,
                vec![
                    (OverrideLayer::Project, &project),
                    (OverrideLayer::FlowNode, &node),
                ],
                Some("project"),
                OverrideLayer::Project,
            ),
            (
                &test_profile(),
                vec![(OverrideLayer::FlowNode, &node)],
                None,
                OverrideLayer::Agent,
            ),
        ];
        let (harnesses, installed) = (test_harnesses(), BTreeSet::new());
        for (profile, layers, wanted, layer) in cases {
            let resolved = resolve_agent_settings(profile, &layers, &harnesses, &installed);
            let got = resolved
                .asset_output_path
                .as_ref()
                .map(flow_contracts::AssetFolder::as_str);
            assert_eq!(got, wanted);
            let origin = resolved
                .provenance
                .get("asset_output_path")
                .map(|p| p.layer);
            assert_eq!(origin, Some(layer));
        }
        Ok(())
    }
}
