//! The daemon's executor of agent nodes. It keeps the engine's work around a node (worktree,
//! fan-in merge, inputs, checkpoint, captured files) and hands the CLI run itself to the
//! [`InvocationRunner`], so every node run has its budgets and its record in the workspace store.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    num::NonZeroU32,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use async_trait::async_trait;
use flow_contracts::{
    harness::AdapterErrorClass as Class,
    session_runtime::{InvocationKind, InvocationPlan},
    traits::{HarnessOutcome, HarnessRequest},
    *,
};
use flow_engine::{
    CardHolder, InvocationPromptInput,
    agent_binding::with_handed_text_slot,
    asset_collection::assets_brief_part,
    asset_paths::{OutputPathNames, expand_output_path, output_paths_of},
    asset_worker::{asset_tool_grants, asset_worker_instructions, handed_in_part},
    cas_pictures::{cas_picture_hashes, with_picture_paths},
    compose_invocation_prompt,
    consultations::{ConsultablePeer, ResolvedTalkLine, format_talk_roster, resolve_talk_line},
    effective_question_policy,
    executors::{AgentExecutor as EngineAgentExecutor, LeaseTrackingWorktreeDriver, RunFolder},
    invocation_rules::may_consult,
    is_ask_user_enabled,
    overrides::RunAgentChanges,
    prompt_composer::node_output_contract,
    question_instructions, question_instructions_others_ask, resolve_agent,
    session_engine::slice_compiler::AnswerOnlyPeer,
    step_asks_the_person,
};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::{
    ConsultScope, InvocationRequest, InvocationRunner, WorkspaceStore,
    agent_configs::export_agent_config_file,
    inside_fold::inside_note,
    live_progress::telemetry_note,
    overrides_db::merge_agent_override,
    plugin_context::{PinnedContext, plugin_still_allowed},
    tool_service::SERVED_TOOLS,
};

/// A plugin MCP server wired into a node's command line at run start: the plugin, the source the
/// run took it from, and every MCP server the command was built with (to write its config again
/// without the plugin's server).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WiredPluginServer {
    pub plugin_id: PluginId,
    pub source_id: LibrarySourceId,
    pub servers: Vec<McpServerSpec>,
}

/// The template value that carries a session's context into a node's prompt. Filled in the
/// engine's one rendering pass, so text written by the user is never expanded again.
const SESSION_CONTEXT_VAR: &str = "session.context";

/// The template value where a session node fed by other agent nodes of its run is told the files
/// they kept. It holds [`ASSETS_BEFORE_MARK`] when the command line is built; the bridge puts the
/// list, or nothing, in its place when the node starts, after those nodes ran.
const ASSETS_BEFORE_VAR: &str = "assets.before";

/// Where the list of files made before goes, until the node starts.
const ASSETS_BEFORE_MARK: &str = "\u{2063}files made before you\u{2063}";

/// The template value that opens a session node's prompt with its pinned context files and its
/// pinned plugin context.
const PLUGIN_CONTEXT_VAR: &str = "plugin.context";

/// The template value that lists a node's consultable peers in a run without a session.
const TALK_ROSTER_VAR: &str = "talk.peers";

/// The template value that tells an asset worker how it makes assets with its tools.
const ASSET_TOOLS_VAR: &str = "asset.tools";

/// The template value that carries a project's or session's art direction into an asset node.
const ART_DIRECTION_VAR: &str = "art.direction";

/// The template value that ends a work run's prompt with its CLI's Multi-agent line
/// ([`apply_multi_agent`]).
const MULTI_AGENT_VAR: &str = "multi_agent.line";

/// The source of the record's part that holds the Multi-agent line, the prompt's last.
const MULTI_AGENT_SOURCE: &str = "multi-agent";

/// How long a flow node's CLI may run when its node sets no time of its own
/// ([`PlannedNode::timeout_secs`]): a flow node never takes its agent's own budgets, which are
/// for the agent's sessions (12 turns and 5 minutes would stop a normal coding node).
const FLOW_NODE_TIMEOUT: NonZeroU32 = match NonZeroU32::new(24 * 60 * 60) {
    Some(secs) => secs,
    None => NonZeroU32::MIN,
};

/// The capability of a harness class whose CLI can be told not to write in a folder (D-058).
const READ_ONLY_CAPABILITY: &str = "read-only-folders";

/// One self-contained `--name=value` option.
fn is_flag_with_value(token: &str) -> bool {
    (token.strip_prefix("--").and_then(|t| t.split_once('='))).is_some_and(|(name, _)| {
        !name.is_empty()
            && !name.starts_with('-')
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    })
}

/// Puts the class's read-only arguments in front of a node's prepared command line (made at run
/// start, before the run knew its folders). Fails closed when a class that can protect folders
/// passes none, or passes one that is not a self-contained `--name=value` option.
fn add_read_only_args(
    cmd: &mut HarnessCommandLine,
    backend: &dyn CliHarnessBackend,
    invocation: &AgentInvocation,
) -> ContractResult<()> {
    let cli = backend.display_name();
    let tokens = backend.read_only_args(invocation)?;
    if tokens.is_empty() {
        let msg = format!("{cli} passed no rule to keep this run's folders read-only.");
        return Err(ContractError::Harness(msg));
    }
    if let Some(bad) = tokens.iter().find(|t| !is_flag_with_value(t)) {
        let msg = format!("{cli} passed the read-only argument '{bad}', not one --name=value.");
        return Err(ContractError::Harness(msg));
    }
    cmd.args.splice(0..0, tokens);
    Ok(())
}

/// What an agent node's invocations are planned from: the agent as resolved and its prompts.
#[derive(Clone, Debug)]
pub struct PlannedNode {
    pub snapshot: AgentConfigFile,
    pub prompt: ComposedPromptBundle,
    /// The system prompt parts a consult of this node gets when its plugins resolve differently
    /// for a consult; `None`: the work ones (`prompt.system_parts`).
    pub consult_system_parts: Option<Vec<ComposedPromptPart>>,
    /// The agent tools its runs may call; empty: no ticket, no tool server, no helper.
    pub grants: ToolGrantSet,
    /// The library and plugin MCP servers its command line was built with at run start: the
    /// names they declare are kept names of its runs.
    pub mcp_servers: Vec<McpServerSpec>,
    /// What the merged override layers explicitly set for `sub_agents` (`None`: unset).
    pub sub_agents: Option<bool>,
    /// What the merged override layers explicitly set for `multi_agent`, the node's Multi-agent
    /// switch (`None`: unset, so off).
    pub multi_agent: Option<bool>,
    /// Its prompt template as the run renders it, with its static values, for the record of
    /// what each launch sent ([`refresh_main_parts`]); `None` until the run is planned.
    pub template: Option<PlannedTemplate>,
    /// Whether its main prompt is its node's own words: set on the flow node or by the session's
    /// change for it. Only those open a consult of it; the agent's own task template (or a
    /// project's change for the agent) is its work, which a consult is never told.
    pub own_main_prompt: bool,
    /// How long its CLI may run, as its node sets it (`budgets.timeout_secs` on the flow's node,
    /// or the session's change for it); `None`: the flow bound ([`FLOW_NODE_TIMEOUT`]). The
    /// project's change for the agent, like the agent's own budget, is not its node's.
    pub timeout_secs: Option<NonZeroU32>,
}

/// A node's prompt template as the engine renders it (without library text put in front of it)
/// and its static values: at launch the record splits it into the template's own words and the
/// text handed into its slots ([`flow_engine::split_main_template`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PlannedTemplate {
    pub template: String,
    pub vars: BTreeMap<String, String>,
}

fn parts(origin: PromptPartOrigin, content: &str) -> Vec<ComposedPromptPart> {
    let part = ComposedPromptPart {
        origin,
        source: None,
        content: content.to_owned(),
    };
    (!content.trim().is_empty())
        .then_some(part)
        .into_iter()
        .collect()
}

/// Plans one agent node; `prompt_template` `None` takes the main prompt its layers resolve to (an
/// answer-only peer, which no graph node carries, keeps its own words for its consults). Its
/// consults are told that prompt only when the flow node or the session set it.
fn plan_one_node(
    agent_id: &AgentId,
    prompt_template: Option<&str>,
    layers: &[(OverrideLayer, &AgentOverride)],
    agents: &BTreeMap<AgentId, AgentProfile>,
    registry: &dyn HarnessRegistry,
) -> Option<PlannedNode> {
    let profile = agents.get(agent_id)?;
    let mut snapshot = export_agent_config_file(profile, registry)?;
    let resolved = resolve_agent(profile, layers, &flow_engine::descriptors_by_id(registry));
    let backend = registry.get(&resolved.harness_id);
    if let Some(backend) = &backend {
        backend.class_name().clone_into(&mut snapshot.harness_class);
    }
    let sub_agents = layers.iter().rev().find_map(|(_, ov)| ov.sub_agents);
    let multi_agent = layers.iter().rev().find_map(|(_, ov)| ov.multi_agent);
    let own_main_prompt = matches!(
        resolved.origins.main_prompt,
        OverrideLayer::FlowNode | OverrideLayer::Session
    );
    let timeout_secs = (layers.iter().rev())
        .filter(|(layer, _)| matches!(layer, OverrideLayer::FlowNode | OverrideLayer::Session))
        .find_map(|(_, ov)| ov.budgets.as_ref().map(|b| b.timeout_secs));
    let system_parts = parts(PromptPartOrigin::AgentSystem, &resolved.system_prompt);
    let main_parts = parts(
        PromptPartOrigin::MainTemplate,
        prompt_template.unwrap_or(&resolved.main_prompt),
    );
    snapshot.provider = resolved.harness_id;
    snapshot.model = resolved.model.unwrap_or_default();
    snapshot.effort = resolved.effort;
    snapshot.system_prompt = resolved.system_prompt;
    snapshot.tools = resolved.tools;
    snapshot.budgets = resolved.budgets;
    // A node's names replace the agent's own, as every override layer does.
    if resolved.origins.env_names != OverrideLayer::Agent {
        snapshot.env_names = Some(resolved.env_names);
    }
    let prompt = ComposedPromptBundle {
        system_parts,
        main_parts,
        warnings: Vec::new(),
    };
    Some(PlannedNode {
        snapshot,
        prompt,
        consult_system_parts: None,
        grants: ToolGrantSet::default(),
        mcp_servers: Vec::new(),
        sub_agents,
        multi_agent,
        template: None,
        own_main_prompt,
        timeout_secs,
    })
}

/// Resolves each planned node's `supports_vision` from the optional user catalog merged over
/// the harness descriptor.
#[must_use]
pub fn resolve_planned_vision(
    planned: &BTreeMap<NodeId, PlannedNode>,
    catalog: Option<&catalog::ModelCatalogOverridesFile>,
    registry: &dyn HarnessRegistry,
) -> BTreeMap<NodeId, Option<bool>> {
    planned
        .iter()
        .map(|(id, plan)| {
            let vision = crate::run_media::resolve_model_supports_vision(
                catalog,
                registry,
                &plan.snapshot.provider,
                &plan.snapshot.model,
            );
            (id.clone(), vision)
        })
        .collect()
}

/// Resolves whether each planned node's CLI harness supports native picture generation.
#[must_use]
pub fn resolve_planned_asset_generation(
    planned: &BTreeMap<NodeId, PlannedNode>,
    registry: &dyn HarnessRegistry,
) -> BTreeMap<NodeId, bool> {
    planned
        .iter()
        .map(|(id, plan)| {
            let can = registry
                .get(&plan.snapshot.provider)
                .is_some_and(|b| b.harness_capabilities().asset_generation);
            (id.clone(), can)
        })
        .collect()
}

/// The planned agent of every bound agent node of `flow`, with its node overrides and the run's
/// `changes` over them applied. Its system prompt parts are the agent's own until
/// [`set_system_prompts`] puts in the ones composed for the run.
#[must_use]
pub fn plan_nodes(
    flow: &FlowGraph,
    agents: &BTreeMap<AgentId, AgentProfile>,
    overrides: &BTreeMap<NodeId, AgentOverride>,
    registry: &dyn HarnessRegistry,
    changes: RunAgentChanges<'_>,
) -> BTreeMap<NodeId, PlannedNode> {
    let mut planned = BTreeMap::new();
    for node in &flow.nodes {
        let NodeKind::Harness {
            agent_id: Some(agent_id),
            prompt_template,
            ..
        } = &node.kind
        else {
            continue;
        };
        // A conversation's later turn is its speaker again (UIFIX-CONVO).
        let origin = flow_engine::session_engine::conversation::origin_of(&node.id);
        let merged_ov = match (
            overrides.get(&origin),
            node.ui_meta
                .as_ref()
                .and_then(|m| m.override_patch.as_ref()),
        ) {
            (Some(base), Some(patch)) => Some(merge_agent_override(base, patch)),
            (Some(ov), None) | (None, Some(ov)) => Some(ov.clone()),
            (None, None) => None,
        };
        let layers = changes.layers(&origin, Some(agent_id), merged_ov.as_ref());
        let template = Some(prompt_template.as_str());
        if let Some(plan) = plan_one_node(agent_id, template, &layers, agents, registry) {
            planned.insert(node.id.clone(), plan);
        }
    }
    planned
}

/// Plans the answer-only peers handed alongside a slice: never graph nodes, never scheduled,
/// and given no work grants. Each keeps the main prompt its node's layers resolve to, which its
/// consults are told as its part in the flow when its node or the session set it.
#[must_use]
pub fn plan_answer_only_peers(
    peers: &[AnswerOnlyPeer],
    agents: &BTreeMap<AgentId, AgentProfile>,
    registry: &dyn HarnessRegistry,
    changes: RunAgentChanges<'_>,
) -> BTreeMap<NodeId, PlannedNode> {
    let mut planned = BTreeMap::new();
    for peer in peers {
        let Some(agent_id) = peer.agent_id.as_ref() else {
            continue;
        };
        let layers = changes.layers(&peer.node_id, Some(agent_id), peer.overrides.as_ref());
        if let Some(plan) = plan_one_node(agent_id, None, &layers, agents, registry) {
            planned.insert(peer.node_id.clone(), plan);
        }
    }
    planned
}

/// Puts the system prompt composed for the run (rules, skills, project) into its nodes.
pub fn set_system_prompts(
    planned: &mut BTreeMap<NodeId, PlannedNode>,
    prompts: &BTreeMap<NodeId, ComposedSystemPrompt>,
) {
    for (id, composed) in prompts {
        if let Some(node) = planned.get_mut(id) {
            node.prompt.system_parts.clone_from(&composed.parts);
        }
    }
}

/// Sets each planned node's main template part, in its place, to its node's prompt template
/// as the run renders it, and keeps that template with its static values for the record of each
/// launch. The library text injection put in front of the template for a CLI without a system
/// prompt (`prepends`, by node) is left out: the node's system parts hold it, labelled by its
/// source, so the record holds each text once. The command line is not changed.
pub fn refresh_main_parts(
    flow: &FlowGraph,
    prepends: &BTreeMap<NodeId, String>,
    planned: &mut BTreeMap<NodeId, PlannedNode>,
) {
    for node in &flow.nodes {
        let (
            NodeKind::Harness {
                prompt_template,
                static_vars,
                ..
            },
            Some(plan),
        ) = (&node.kind, planned.get_mut(&node.id))
        else {
            continue;
        };
        let prepend = prepends.get(&node.id).filter(|p| !p.is_empty());
        let template = prepend
            .and_then(|p| prompt_template.strip_prefix(p.as_str()))
            .map_or(prompt_template.as_str(), |rest| {
                rest.strip_prefix("\n\n").unwrap_or(rest)
            });
        replace_main_template(
            &mut plan.prompt.main_parts,
            parts(PromptPartOrigin::MainTemplate, template),
        );
        plan.template = Some(PlannedTemplate {
            template: template.to_owned(),
            vars: static_vars.clone().unwrap_or_default(),
        });
    }
}

/// Puts `with` where the main template parts of `main` are, keeping the source the first of
/// them had; with none, after the pinned and plugin context that open the prompt.
fn replace_main_template(main: &mut Vec<ComposedPromptPart>, mut with: Vec<ComposedPromptPart>) {
    let is_template = |p: &ComposedPromptPart| p.origin == PromptPartOrigin::MainTemplate;
    let at = main.iter().position(is_template).unwrap_or_else(|| {
        let opens = |p: &ComposedPromptPart| {
            matches!(
                p.origin,
                PromptPartOrigin::PinnedContext | PromptPartOrigin::PluginContext
            )
        };
        main.iter().take_while(|p| opens(p)).count()
    });
    let source = (main.get(at).filter(|p| is_template(p))).and_then(|p| p.source.clone());
    for part in with.iter_mut().filter(|p| is_template(p)) {
        part.source.clone_from(&source);
    }
    main.retain(|p| !is_template(p));
    let at = at.min(main.len());
    main.splice(at..at, with);
}

/// The template slots whose text a part of its own records: the session's context, pinned and
/// plugin context, the files made before, the peers, the asset tools, the art direction, the
/// Multi-agent line and the card. A brief is one too when the prompt has its handoff part.
pub(crate) fn slot_recorded_apart(key: &str, has_brief_part: bool) -> bool {
    [
        SESSION_CONTEXT_VAR,
        PLUGIN_CONTEXT_VAR,
        ASSETS_BEFORE_VAR,
        TALK_ROSTER_VAR,
        ASSET_TOOLS_VAR,
        ART_DIRECTION_VAR,
        MULTI_AGENT_VAR,
    ]
    .contains(&key)
        || key.starts_with("card.")
        || (has_brief_part && matches!(key, "brief" | "requirement"))
}

/// Records what this launch's main template sent (SEEN review 8): the template's own words, and
/// the text handed into its slots (its text inputs, and the run's brief when no handoff part
/// holds it) as parts of their own, rendered with the values the engine renders it with.
fn record_sent_template(
    prompt: &mut ComposedPromptBundle,
    planned: &PlannedTemplate,
    req: &HarnessRequest,
) {
    let mut vars =
        flow_engine::project_rules::node_prompt_variables(Some(&planned.vars), &req.inputs);
    let workdir = req.workdir.to_string_lossy().into_owned();
    vars.insert("iteration", req.iteration.to_string());
    vars.insert("workdir", workdir.clone());
    vars.insert("project.root_path", workdir);
    vars.insert("node_id", req.node_id.as_str().to_owned());
    vars.insert("run_id", req.run_id.as_str().to_owned());
    let has_brief_part =
        (prompt.main_parts.iter()).any(|p| p.origin == PromptPartOrigin::HandoffBrief);
    let text_input =
        |key: &str| matches!(req.inputs.get(&PortId::from(key)), Some(FlowValue::Text(_)));
    let handed = |key: &str| {
        !slot_recorded_apart(key, has_brief_part)
            && (text_input(key) || matches!(key, "brief" | "requirement"))
    };
    let apart = |key: &str| slot_recorded_apart(key, has_brief_part);
    let sent = flow_engine::split_main_template(&planned.template, &vars, handed, apart);
    replace_main_template(&mut prompt.main_parts, sent);
}

/// The talk lines each planned node of `flow` may use in its step, to planned peers and to
/// `answer_only_peers` reached along `extra_lines`.
#[must_use]
pub fn talk_lines(
    flow: &FlowGraph,
    planned: &BTreeMap<NodeId, PlannedNode>,
    extra_lines: &[FlowTalkLineDef],
    answer_only_peers: &BTreeMap<NodeId, PlannedNode>,
) -> BTreeMap<NodeId, Vec<ResolvedTalkLine>> {
    let ui = flow.ui_meta.as_ref();
    let (steps, lines) = ui.map_or((&[][..], &[][..]), |m| {
        (m.turns.as_slice(), m.talk_lines.as_deref().unwrap_or(&[]))
    });
    let mut talk = BTreeMap::new();
    for node in flow.nodes.iter().filter(|n| planned.contains_key(&n.id)) {
        let step_id = node.ui_meta.as_ref().and_then(|m| m.turn_id.as_ref());
        let step = step_id.and_then(|id| steps.iter().find(|s| &s.id == id));
        let origin = flow_engine::session_engine::conversation::origin_of(&node.id);
        let usable: Vec<_> = (lines.iter().chain(extra_lines.iter()))
            .filter_map(|l| resolve_talk_line(l, step, &origin))
            .filter(|l| planned.contains_key(&l.peer) || answer_only_peers.contains_key(&l.peer))
            .collect();
        if !usable.is_empty() {
            talk.insert(node.id.clone(), usable);
        }
    }
    talk
}

/// Grants `ask_agent` to the peers of each node's talk lines, before its command line is built,
/// so the node's CLI gets the tool server (or the helper) and its runs a ticket. A node whose
/// budget allows no consult is granted nothing, as the runner would leave it no tool: never a
/// tool server without its ticket. No line, no grant. The lines of a node left without a grant
/// are dropped, so its prompt names no peer it could not ask.
pub fn grant_talk_lines(
    planned: &mut BTreeMap<NodeId, PlannedNode>,
    answer_only_peers: &BTreeMap<NodeId, PlannedNode>,
    talk: &mut BTreeMap<NodeId, Vec<ResolvedTalkLine>>,
) {
    talk.retain(|id, lines| {
        let mut ask_agents: Vec<AgentId> = (lines.iter())
            .filter_map(|l| {
                let peer = planned
                    .get(&l.peer)
                    .or_else(|| answer_only_peers.get(&l.peer))?;
                Some(peer.snapshot.agent_id.clone())
            })
            .collect();
        ask_agents.sort();
        ask_agents.dedup();
        let Some(node) = planned.get_mut(id) else {
            return false;
        };
        if ask_agents.is_empty() || !may_consult(&node.snapshot.budgets, 0) {
            return false;
        }
        if !node.grants.tools.contains(&AgentToolName::AskAgent) {
            node.grants.tools.push(AgentToolName::AskAgent);
        }
        node.grants.ask_agents = ask_agents;
        true
    });
}

/// Grants each asset worker's node the asset tools its settings and its step's `app_tools`
/// allow (`asset_tool_grants`, the ones this daemon serves), beside what [`grant_talk_lines`]
/// granted (call it after that, which replaces a node's grants). Its prompt is told about
/// exactly those tools, from the same list, so the grant and the words never disagree.
pub fn grant_asset_tools(
    flow: &mut FlowGraph,
    planned: &mut BTreeMap<NodeId, PlannedNode>,
    in_session: bool,
) {
    let has_prompt_in = prompt_in_targets(flow);
    let steps = flow
        .ui_meta
        .as_ref()
        .map_or(&[][..], |m| m.turns.as_slice());
    for node in &mut flow.nodes {
        let (
            NodeKind::Harness {
                prompt_template,
                static_vars,
                ..
            },
            Some(plan),
        ) = (&mut node.kind, planned.get_mut(&node.id))
        else {
            continue;
        };
        let Some(config) = &plan.snapshot.asset_worker else {
            continue;
        };
        let step = node.ui_meta.as_ref().and_then(|m| m.turn_id.as_ref());
        let step = step.and_then(|id| steps.iter().find(|s| &s.id == id));
        let app_tools = step.and_then(|s| s.app_tools.as_deref());
        let granted: Vec<AgentToolName> =
            asset_tool_grants(config, InvocationKind::Work, in_session, app_tools)
                .into_iter()
                .filter(|tool| SERVED_TOOLS.contains(tool))
                .collect();
        if granted.is_empty() {
            continue;
        }
        for tool in &granted {
            if !plan.grants.tools.contains(tool) {
                plan.grants.tools.push(*tool);
            }
        }
        let part = asset_worker_instructions(config, &granted);
        let vars = static_vars.get_or_insert_with(BTreeMap::new);
        vars.insert(ASSET_TOOLS_VAR.to_owned(), part.content.clone());
        let prompt_in = has_prompt_in.contains(&node.id);
        *prompt_template = with_slot(prompt_template, ASSET_TOOLS_VAR, prompt_in);
        plan.prompt.main_parts.push(part);
    }
}

/// Grants each planned node of `flow` the app tools its step lists in `app_tools` that the tool
/// service answers, before its command line is built. `ask_agent` still comes only with talk
/// lines ([`grant_talk_lines`]) and `ask_user` only where [`is_ask_user_enabled`] holds
/// ([`grant_question_asking`]). A step that lists none grants nothing here, so its runs keep
/// the tools, the ticket and the prompt they had.
pub fn grant_step_app_tools(flow: &FlowGraph, planned: &mut BTreeMap<NodeId, PlannedNode>) {
    let steps = flow
        .ui_meta
        .as_ref()
        .map_or(&[][..], |m| m.turns.as_slice());
    for node in &flow.nodes {
        let Some(plan) = planned.get_mut(&node.id) else {
            continue;
        };
        let step_id = node.ui_meta.as_ref().and_then(|m| m.turn_id.as_ref());
        let step = step_id.and_then(|id| steps.iter().find(|s| &s.id == id));
        let listed = step
            .and_then(|s| s.app_tools.as_deref())
            .unwrap_or_default();
        for tool in listed {
            // `ask_agent`, `ask_user` and the asset tools each come only through their own rule.
            let own_rule = matches!(
                tool,
                AgentToolName::AskAgent
                    | AgentToolName::AskUser
                    | AgentToolName::ListTemplates
                    | AgentToolName::FillTemplate
                    | AgentToolName::MakePicture
                    | AgentToolName::AskForPicture
                    | AgentToolName::SaveAsset
            );
            let served = SERVED_TOOLS.contains(tool);
            if served && !own_rule && !plan.grants.tools.contains(tool) {
                plan.grants.tools.push(*tool);
            }
        }
    }
}

/// What a node answers when its run handed in `output` through `submit_output`: the text the
/// step's output check reads, in the shape the check reads for that kind. `None` for files,
/// which the check finds in the folder.
fn handed_in_answer(output: &SubmittedOutput) -> Option<String> {
    match output {
        SubmittedOutput::Text { text } => Some(text.clone()),
        SubmittedOutput::Code { summary } => Some(summary.clone()),
        SubmittedOutput::Cards { cards } => {
            serde_json::to_string(&serde_json::json!({ "cards": cards })).ok()
        }
        SubmittedOutput::Verdict { passed, reason } => {
            serde_json::to_string(&serde_json::json!({ "passed": passed, "reason": reason })).ok()
        }
        SubmittedOutput::Data { value } => serde_json::to_string(value).ok(),
        SubmittedOutput::Asset { .. } => None,
    }
}

/// Grants `ask_user` to each planned work node of `authored_flow` where
/// [`is_ask_user_enabled`] holds, and returns each node's `(work, consult)` runtime question
/// prompt parts from that exact same decision so grant and prompt instructions never disagree.
pub fn grant_question_asking(
    authored_flow: &FlowGraph,
    planned: &mut BTreeMap<NodeId, PlannedNode>,
) -> BTreeMap<NodeId, (ComposedPromptPart, ComposedPromptPart)> {
    let ui = authored_flow.ui_meta.as_ref();
    let flow_policy = ui.and_then(|m| m.question_policy);
    let steps = ui.map_or(&[][..], |m| m.turns.as_slice());
    let mut out = BTreeMap::new();
    for (node_id, plan) in planned.iter_mut() {
        let node = authored_flow.nodes.iter().find(|n| &n.id == node_id);
        let step = node
            .and_then(|n| n.ui_meta.as_ref()?.turn_id.as_ref())
            .and_then(|id| steps.iter().find(|s| &s.id == id));
        let (policy, step_asks, work_offered, consult_offered) = match (node, step) {
            (Some(node), Some(step)) => (
                effective_question_policy(flow_policy, step.question_policy),
                step_asks_the_person(authored_flow, step),
                is_ask_user_enabled(authored_flow, step, node, InvocationKind::Work),
                is_ask_user_enabled(authored_flow, step, node, InvocationKind::Consult),
            ),
            _ => (
                effective_question_policy(flow_policy, None),
                false,
                false,
                false,
            ),
        };
        if work_offered && !plan.grants.tools.contains(&AgentToolName::AskUser) {
            plan.grants.tools.push(AgentToolName::AskUser);
        }
        // A run that may not ask in a step whose other agents do hands open points on.
        let part = |offered: bool| {
            if !offered && step_asks {
                question_instructions_others_ask()
            } else {
                question_instructions(policy, offered)
            }
        };
        out.insert(node_id.clone(), (part(work_offered), part(consult_offered)));
    }
    out
}

/// The nodes whose prompt port has an incoming edge.
fn prompt_in_targets(flow: &FlowGraph) -> Vec<NodeId> {
    (flow.edges.iter())
        .filter(|e| e.target_port.as_str() == ports::HARNESS_IN_PROMPT)
        .map(|e| e.target_node.clone())
        .collect()
}

/// `template` followed by the slot of the template value `var`; an empty template keeps the
/// prompt its prompt port hands it.
fn with_slot(template: &str, var: &str, has_prompt_in: bool) -> String {
    let slot = format!("{{{{{var}}}}}");
    match template.trim() {
        "" if has_prompt_in => format!("{{{{prompt}}}}\n\n{slot}"),
        "" => slot,
        _ => format!("{template}\n\n{slot}"),
    }
}

/// The peers a node's talk lines name, as its prompt lists them.
fn consultable_peers<'a>(
    lines: &'a [ResolvedTalkLine],
    names: &'a BTreeMap<NodeId, String>,
) -> Vec<ConsultablePeer<'a>> {
    (lines.iter())
        .map(|l| ConsultablePeer {
            name: names.get(&l.peer).map_or(l.peer.as_str(), String::as_str),
            purpose: l.purpose.as_deref(),
            remaining_messages: l.max_messages,
        })
        .collect()
}

fn agent_names(
    planned: &BTreeMap<NodeId, PlannedNode>,
    answer_only_peers: &BTreeMap<NodeId, PlannedNode>,
) -> BTreeMap<NodeId, String> {
    planned
        .iter()
        .chain(answer_only_peers.iter())
        .map(|(id, p)| (id.clone(), p.snapshot.agent_id.to_string()))
        .collect()
}

/// Lists each node's consultable peers in its prompt in a run without a session: one runtime
/// part in its bundle, carried to the CLI through a template value.
pub fn apply_talk_roster(
    flow: &mut FlowGraph,
    planned: &mut BTreeMap<NodeId, PlannedNode>,
    answer_only_peers: &BTreeMap<NodeId, PlannedNode>,
    talk: &BTreeMap<NodeId, Vec<ResolvedTalkLine>>,
) {
    let has_prompt_in = prompt_in_targets(flow);
    let names = agent_names(planned, answer_only_peers);
    for node in &mut flow.nodes {
        let (
            NodeKind::Harness {
                prompt_template,
                static_vars,
                ..
            },
            Some(plan),
            Some(lines),
        ) = (
            &mut node.kind,
            planned.get_mut(&node.id),
            talk.get(&node.id),
        )
        else {
            continue;
        };
        let roster = format_talk_roster(&consultable_peers(lines, &names));
        if roster.is_empty() {
            continue;
        }
        let vars = static_vars.get_or_insert_with(BTreeMap::new);
        vars.insert(TALK_ROSTER_VAR.to_owned(), roster.clone());
        let prompt_in = has_prompt_in.contains(&node.id);
        *prompt_template = with_slot(prompt_template, TALK_ROSTER_VAR, prompt_in);
        plan.prompt.main_parts.push(ComposedPromptPart {
            origin: PromptPartOrigin::RuntimeFooter,
            source: Some("peers".to_owned()),
            content: roster,
        });
    }
}

/// What a session hands every agent of one step run.
#[derive(Clone, Debug)]
pub struct SessionRunContext {
    pub session_id: SessionId,
    pub turn_id: TurnId,
    pub brief: String,
    pub card: Option<SessionCard>,
    /// What the step's last output check asked to fix, when this run repairs it.
    pub repair: Option<String>,
    /// What the person asked to change when they sent the step back at a gate.
    pub feedback: Option<String>,
    /// The step's review nodes that no step of the session feeds: they cannot send back.
    pub no_send_back: BTreeSet<NodeId>,
    /// The interrupted run this one replaces, whose review gates carry over.
    pub resume: Option<RunId>,
    /// Where the run holds before nodes start; `None` holds nowhere.
    pub breakpoints: Option<crate::breakpoints_routes::SessionBreakpoints>,
    /// Session-layer node overrides (`OverrideLayer::Session`), kept distinct from flow defaults.
    pub node_overrides: BTreeMap<NodeId, AgentOverride>,
    /// The owners a card may get in each folder, told to Cards and Verdict agents.
    pub owner_routes: Vec<AvailableRoutesResponse>,
    /// The session's appetite, told to its spec and planning steps.
    pub appetite: Option<ComposedPromptPart>,
    /// The nodes not told `appetite`: in a spec step, the writers another writer of it feeds.
    pub no_appetite: BTreeSet<NodeId>,
    /// The values the session was given (`given.<name>`), told to its step ([`given_values_part`]).
    pub given: Option<ComposedPromptPart>,
    /// The output kind each agent node asks for itself (`required_output`): its prompt names
    /// that kind as the expected output ([`node_output_contract`]).
    pub node_kinds: BTreeMap<NodeId, OutputKind>,
    /// The work of the unit this run does: its agent and code nodes run under their run keys
    /// ([`crate::replay_db::RunKeying`]). `None` (a step's checker) runs unkeyed.
    pub key_scope: Option<RunKeyScope>,
    /// The pictures the person handed in for this unit, by the node that asked: each is put in
    /// place in its node's folder before the CLI starts, and named in its prompt.
    pub handed_in: BTreeMap<NodeId, Vec<PictureRequest>>,
    /// The whole session flow this step's run is a slice of: what its flow steps hand their
    /// flows may name the nodes of its earlier steps. `None` checks the run as a flow of its own.
    pub session_flow: Option<Arc<FlowGraph>>,
    /// What the round (or, at the session's end, the session) finished and delivered, told
    /// only to the agents of an after step; `None` for every other run.
    pub round_report: Option<ComposedPromptPart>,
    /// The commit each other writable Git folder of the unit starts at (folder id → its card's
    /// or session's branch head there): the folders its run works on in run worktrees.
    pub folder_bases: BTreeMap<String, String>,
    /// The session's snapshotted art direction (`None` when empty or for a step's verdict check).
    pub art_direction: Option<ArtDirection>,
    /// The nodes that continue from the files their failed earlier try wrote (a Try again):
    /// their brief says so ([`crate::recovery::earlier_try_line`]).
    pub earlier_tries: BTreeSet<NodeId>,
}

/// The output kind each agent node of an authored `flow` asks for itself, for
/// [`SessionRunContext::node_kinds`].
#[must_use]
pub fn node_kinds(flow: &FlowGraph) -> BTreeMap<NodeId, OutputKind> {
    (flow.nodes.iter())
        .filter_map(|n| {
            let NodeKind::Agent {
                required_output, ..
            } = &n.kind
            else {
                return None;
            };
            let task_kind = n.ui_meta.as_ref().and_then(|m| {
                let tid = m.turn_id.as_ref()?;
                m.turn_tasks
                    .as_deref()?
                    .iter()
                    .find(|t| &t.turn_id == tid)?
                    .output_kind
            });
            Some((n.id.clone(), task_kind.or(*required_output)?))
        })
        .collect()
}

/// The output each planned node of the bound `flow` is checked for, as its prompt names it
/// ([`node_output_contract`]): the kind its node asks for itself (`node_kinds`, by the node a
/// conversation's copy speaks for), over its agent's own contract.
#[must_use]
pub fn planned_output_kinds(
    flow: &FlowGraph,
    planned: &BTreeMap<NodeId, PlannedNode>,
    node_kinds: &BTreeMap<NodeId, OutputKind>,
) -> BTreeMap<NodeId, OutputKind> {
    (flow.nodes.iter())
        .filter_map(|node| {
            let NodeKind::Harness { output_globs, .. } = &node.kind else {
                return None;
            };
            let plan = planned.get(&node.id)?;
            let origin = flow_engine::session_engine::conversation::origin_of(&node.id);
            let asked = (node_kinds.get(&node.id).or_else(|| node_kinds.get(&origin))).copied();
            let contract =
                node_output_contract(&plan.snapshot.output_contract, asked, output_globs);
            Some((node.id.clone(), contract.kind()))
        })
        .collect()
}

/// `text` between backtick fences longer than any run of backticks in it.
pub(crate) fn fenced(text: &str) -> String {
    let run = text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat(run.max(2).saturating_add(1));
    format!("{fence}\n{text}\n{fence}")
}

/// The values a session was `given`, fenced and masked, for its `step` of a flow of `steps`:
/// every step of a flow that works no cards, and the steps before the first per-card step of
/// one that does. The step's input from `given` narrows them as it narrows any value.
#[must_use]
pub fn given_values_part(
    steps: &[FlowTurnDef],
    step: &FlowTurnDef,
    given: Option<&BTreeMap<String, String>>,
) -> Option<ComposedPromptPart> {
    let per_card = |s: &&FlowTurnDef| s.step_mode == Some(StepMode::PerCardLoop);
    let cards_from = steps.iter().filter(per_card).map(|s| s.order_index).min();
    if cards_from.is_some_and(|at| step.order_index >= at) {
        return None;
    }
    let narrowed = (step.inputs.iter().flatten()).find(|i| i.source() == "given");
    let kept: BTreeMap<&String, &String> = (given.into_iter().flatten())
        .filter(|(name, _)| match narrowed {
            None | Some(StepInputDef::Whole { .. }) => true,
            Some(StepInputDef::SelectedFields { fields, .. }) => fields.contains(name),
            Some(StepInputDef::None { .. }) => false,
        })
        .collect();
    let text = (!kept.is_empty()).then(|| serde_json::to_string_pretty(&kept).ok())??;
    let content = format!(
        "## Given values\n{}",
        fenced(&flow_engine::mask_secrets(&text))
    );
    Some(ComposedPromptPart {
        origin: PromptPartOrigin::RuntimeFooter,
        source: Some("given".to_owned()),
        content,
    })
}

/// Puts `art` into the main prompt of every planned work node of `flow` that
/// [`flow_engine::art_direction::gets_art_direction`] selects (an asset worker, or a node whose
/// output is [`OutputKind::Asset`]), carried through its own template value so user text in `art`
/// is never expanded again, and recorded as [`PromptPartOrigin::ArtDirection`] on its bundle.
pub fn apply_art_direction(
    flow: &mut FlowGraph,
    planned: &mut BTreeMap<NodeId, PlannedNode>,
    node_kinds: &BTreeMap<NodeId, OutputKind>,
    art: &ArtDirection,
    art_dir: Option<&str>,
    supports_vision: &BTreeMap<NodeId, Option<bool>>,
) {
    if art.is_empty() {
        return;
    }
    let has_prompt_in = prompt_in_targets(flow);
    for node in &mut flow.nodes {
        let (
            NodeKind::Harness {
                prompt_template,
                static_vars,
                output_globs,
                ..
            },
            Some(plan),
        ) = (&mut node.kind, planned.get_mut(&node.id))
        else {
            continue;
        };
        let output = node_output_contract(
            &plan.snapshot.output_contract,
            node_kinds.get(&node.id).copied(),
            output_globs,
        )
        .kind();
        let is_worker = plan.snapshot.asset_worker.is_some();
        if !flow_engine::art_direction::gets_art_direction(is_worker, output, InvocationKind::Work)
        {
            continue;
        }
        let vision = supports_vision.get(&node.id).copied().flatten();
        let Some(part) = flow_engine::art_direction::art_direction_part(art, art_dir, vision)
        else {
            continue;
        };
        let vars = static_vars.get_or_insert_with(BTreeMap::new);
        vars.insert(ART_DIRECTION_VAR.to_owned(), part.content.clone());
        let prompt_in = has_prompt_in.contains(&node.id);
        *prompt_template = with_slot(prompt_template, ART_DIRECTION_VAR, prompt_in);
        plan.prompt.main_parts.push(part);
    }
}

/// Ends the prompt of each planned node whose Multi-agent switch is on with its CLI's line
/// (`CliHarnessBackend::multi_agent_way`), by the rule [`invocation_multi_agent`] over what its
/// layers say (every layer, the session's included): its last template slot, and its record's
/// part. Called after every other part of the prompt is in place, so the line comes last; a
/// node whose switch is off or unset, or whose CLI has no way, is left exactly as it was, and so
/// is a gate decider ([`multi_agent_reaches`]: workers and checkers, never a gate, though the
/// project's every-agent switch reaches every node's layers). The command line is not changed.
///
/// [`invocation_multi_agent`]: flow_engine::agent_binding::invocation_multi_agent
/// [`multi_agent_reaches`]: flow_engine::agent_binding::multi_agent_reaches
pub fn apply_multi_agent(
    flow: &mut FlowGraph,
    planned: &mut BTreeMap<NodeId, PlannedNode>,
    registry: &dyn HarnessRegistry,
) {
    let has_prompt_in = prompt_in_targets(flow);
    for node in &mut flow.nodes {
        let (
            NodeKind::Harness {
                prompt_template,
                static_vars,
                ..
            },
            Some(plan),
        ) = (&mut node.kind, planned.get_mut(&node.id))
        else {
            continue;
        };
        let gate_role = node.ui_meta.as_ref().and_then(|m| m.gate_role);
        if !flow_engine::agent_binding::multi_agent_reaches(gate_role) {
            continue;
        }
        let way = (registry.get(&plan.snapshot.provider)).and_then(|cli| cli.multi_agent_way());
        let (multi, sub) = (plan.multi_agent, plan.sub_agents);
        let on = flow_engine::agent_binding::invocation_multi_agent(
            multi,
            sub,
            InvocationKind::Work,
            way.is_some(),
        );
        let Some(line) = way.filter(|_| on).map(|w| w.prompt_line) else {
            continue;
        };
        let vars = static_vars.get_or_insert_with(BTreeMap::new);
        vars.insert(MULTI_AGENT_VAR.to_owned(), line.clone());
        let prompt_in = has_prompt_in.contains(&node.id);
        *prompt_template = with_slot(prompt_template, MULTI_AGENT_VAR, prompt_in);
        plan.prompt.main_parts.push(ComposedPromptPart {
            origin: PromptPartOrigin::RuntimeFooter,
            source: Some(MULTI_AGENT_SOURCE.to_owned()),
            content: line,
        });
    }
}

/// Puts the Multi-agent line's part last in the record, where the line is in the prompt: the
/// list of files made before, put in at launch, comes before it.
fn keep_multi_agent_last(prompt: &mut ComposedPromptBundle) {
    let is_line = |p: &ComposedPromptPart| {
        p.origin == PromptPartOrigin::RuntimeFooter
            && p.source.as_deref() == Some(MULTI_AGENT_SOURCE)
    };
    if let Some(at) = prompt.main_parts.iter().position(is_line) {
        let part = prompt.main_parts.remove(at);
        prompt.main_parts.push(part);
    }
}

/// The session side of a step run's invocations: their ids.
#[derive(Clone, Debug)]
pub struct BridgeSession {
    pub session_id: SessionId,
    pub turn_id: TurnId,
    pub card_id: Option<CardId>,
    /// The card's code and round, put into an asset worker's output path.
    pub card_names: Option<(String, u32)>,
    /// [`SessionRunContext::handed_in`].
    pub handed_in: BTreeMap<NodeId, Vec<PictureRequest>>,
    /// The agent nodes of the run that feed each node: the files they kept are listed in its
    /// prompt when it starts.
    pub fed_by: BTreeMap<NodeId, Vec<NodeId>>,
}

/// The other planned nodes each planned node of `flow` has an edge from.
fn planned_feeders(
    flow: &FlowGraph,
    planned: &BTreeMap<NodeId, PlannedNode>,
) -> BTreeMap<NodeId, Vec<NodeId>> {
    let mut fed: BTreeMap<NodeId, Vec<NodeId>> = BTreeMap::new();
    for edge in &flow.edges {
        let (from, to) = (&edge.source_node, &edge.target_node);
        if from != to && planned.contains_key(from) && planned.contains_key(to) {
            let feeders = fed.entry(to.clone()).or_default();
            if !feeders.contains(from) {
                feeders.push(from.clone());
            }
        }
    }
    fed
}

/// Puts the session's brief, card, consultable peers, an after step's round report, send-back
/// feedback and repair message into the prompt of every planned agent node of `flow`, through
/// the invocation prompt composer: each node's bundle gets them as parts, and its template
/// slots and session context value carry them to the CLI. A node's pinned plugin context opens
/// those parts and its warnings go on its bundle. Returns what the bridge needs for the
/// session's invocations.
pub fn apply_session_context(
    flow: &mut FlowGraph,
    planned: &mut BTreeMap<NodeId, PlannedNode>,
    ctx: &SessionRunContext,
    project: &Project,
    talk: &BTreeMap<NodeId, Vec<ResolvedTalkLine>>,
    pinned: &BTreeMap<NodeId, PinnedContext>,
) -> BridgeSession {
    apply_session_context_with_peers(flow, planned, &BTreeMap::new(), ctx, project, talk, pinned)
}

/// [`apply_session_context`] with answer-only peers included in each node's consultable roster.
pub fn apply_session_context_with_peers(
    flow: &mut FlowGraph,
    planned: &mut BTreeMap<NodeId, PlannedNode>,
    answer_only_peers: &BTreeMap<NodeId, PlannedNode>,
    ctx: &SessionRunContext,
    project: &Project,
    talk: &BTreeMap<NodeId, Vec<ResolvedTalkLine>>,
    pinned: &BTreeMap<NodeId, PinnedContext>,
) -> BridgeSession {
    let empty_answers = BTreeMap::new();
    apply_session_context_with_media(
        flow,
        planned,
        answer_only_peers,
        &SessionPromptContext {
            session: ctx,
            project,
            talk,
            pinned,
            answered_questions: &empty_answers,
            rework_media: None,
            has_session_assets: false,
        },
    )
}

/// Bundled session, project, consultation, pinned-context, Q&A, and rework-media inputs for
/// [`apply_session_context_with_media`].
pub struct SessionPromptContext<'a> {
    pub session: &'a SessionRunContext,
    pub project: &'a Project,
    pub talk: &'a BTreeMap<NodeId, Vec<ResolvedTalkLine>>,
    pub pinned: &'a BTreeMap<NodeId, PinnedContext>,
    pub answered_questions: &'a BTreeMap<NodeId, Vec<UserQuestion>>,
    pub rework_media: Option<&'a ReworkMediaContext>,
    pub has_session_assets: bool,
}

/// Open review comments and kept session assets used to enrich rework briefs with
/// media anchors, pixel dimensions, `source_path` reminders, and in-place edit hints.
#[derive(Clone, Debug, Default)]
pub struct ReworkMediaContext {
    pub comments: Vec<ReviewComment>,
    pub assets: Vec<AssetCatalogRecord>,
    pub asset_generation: BTreeMap<NodeId, bool>,
}

/// Enriches a send-back `feedback` brief with media metadata from `rework`: upgrades any
/// plain `open_comments_brief` block to `open_comments_brief_with_media` (pixel dimensions,
/// `source_path`, and `asset_generation` edit hint) and appends `source_path` reminders for
/// kept assets not already mentioned.
#[must_use]
pub fn enhance_feedback_with_media(
    feedback: &str,
    rework: &ReworkMediaContext,
    asset_generation: bool,
) -> String {
    use std::fmt::Write as _;

    let plain = flow_engine::review_comments::open_comments_brief(&rework.comments);
    let media_ctx = flow_engine::media_review::MediaBriefContext::from_records(
        &rework.assets,
        asset_generation,
    );
    let rich =
        flow_engine::review_comments::open_comments_brief_with_media(&rework.comments, &media_ctx);
    let mut out = if !plain.is_empty() && feedback.contains(&plain) && rich != plain {
        feedback.replacen(&plain, &rich, 1)
    } else {
        feedback.to_owned()
    };
    let mut seen_paths = BTreeSet::new();
    for record in &rework.assets {
        if !seen_paths.insert(record.relative_path.as_str()) {
            continue;
        }
        if let Some(src) = record
            .source_path
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            && !out.contains(src)
        {
            let _ = write!(
                out,
                "\n\nSource file: {src} (edit the source file and re-export {}).",
                record.relative_path
            );
        }
    }
    out
}

/// Applies session context, answered questions, media rework enrichment (`source_path` /
/// media-anchored comment enrichment), and session catalog asset brief slot wiring.
pub fn apply_session_context_with_media(
    flow: &mut FlowGraph,
    planned: &mut BTreeMap<NodeId, PlannedNode>,
    answer_only_peers: &BTreeMap<NodeId, PlannedNode>,
    input: &SessionPromptContext<'_>,
) -> BridgeSession {
    let SessionPromptContext {
        session: ctx,
        project,
        talk,
        pinned,
        answered_questions,
        rework_media,
        has_session_assets,
    } = *input;
    let has_prompt_in = prompt_in_targets(flow);
    let names = agent_names(planned, answer_only_peers);
    let bodies = flow_engine::loop_body_nodes_map(flow);
    let looped = |id: &NodeId| bodies.values().any(|body| body.contains(id));
    let repair = ctx.repair.as_deref().map(|message| ComposedPromptPart {
        origin: PromptPartOrigin::RuntimeFooter,
        source: Some("repair".to_owned()),
        content: format!("## Fix your last output\n{}", message.trim()),
    });
    let raw_feedback = ctx
        .feedback
        .as_deref()
        .map(str::trim)
        .filter(|note| !note.is_empty());
    // The graph as bound, for the binder's rule run again with the session's brief.
    let bound = flow.clone();
    let fed_by = planned_feeders(flow, planned);
    for node in &mut flow.nodes {
        let (
            NodeKind::Harness {
                prompt_template,
                static_vars,
                output_globs,
                ..
            },
            Some(plan),
        ) = (&mut node.kind, planned.get_mut(&node.id))
        else {
            continue;
        };
        // What the session keys by node, a conversation's later turn reads as its speaker's.
        let origin = flow_engine::session_engine::conversation::origin_of(&node.id);
        // The session's layer is the top one: what it sets wins, for the CLI's own sub-agents
        // and for the node's Multi-agent switch ([`apply_multi_agent`] decides from both).
        if let Some(ov) = ctx.node_overrides.get(&origin) {
            plan.sub_agents = ov.sub_agents.or(plan.sub_agents);
            plan.multi_agent = ov.multi_agent.or(plan.multi_agent);
        }
        let vars = static_vars.get_or_insert_with(BTreeMap::new);
        if !ctx.brief.trim().is_empty() {
            vars.insert("brief".to_owned(), ctx.brief.trim().to_owned());
        }
        // A conversation's turn hears the turn before it, under its own heading.
        *prompt_template = flow_engine::session_engine::conversation::with_turn_note(
            &bound,
            &node.id,
            prompt_template,
        );
        if let Some(n) = bound.nodes.iter().find(|n| n.id == node.id) {
            *prompt_template = with_handed_text_slot(&bound, n, prompt_template, vars);
        }
        let kind = ctx.node_kinds.get(&origin).copied();
        let contract = node_output_contract(&plan.snapshot.output_contract, kind, output_globs);
        let node_lines = talk.get(&node.id).map_or(&[][..], Vec::as_slice);
        let peers = consultable_peers(node_lines, &names);
        let pin = pinned.get(&origin);
        let plugin_context: Vec<(&str, &str)> = (pin.iter().flat_map(|p| &p.parts))
            .map(|(source, text)| (source.as_str(), text.as_str()))
            .collect();
        let pinned_files: Vec<(&str, &str)> = (pin.iter().flat_map(|p| &p.files))
            .map(|(name, text)| (name.as_str(), text.as_str()))
            .collect();
        let bundle = compose_invocation_prompt(&InvocationPromptInput {
            agent_system_prompt: "",
            agent_name: None,
            project,
            attached_rules: &[],
            library_skills: &[],
            plugin_context: &plugin_context,
            pinned_files: &pinned_files,
            is_orchestrator: false,
            include_pinned_context: true,
            is_trial_run: false,
            main_prompt: prompt_template,
            vars: &HashMap::new(),
            effective_brief: Some(&ctx.brief),
            card: (ctx.card.as_ref()).map(|card| CardHolder {
                card,
                first_holder: false,
            }),
            consultable_peers: &peers,
            output_contract: &contract,
            owner_routes: &ctx.owner_routes,
        });
        // Pinned files, then plugin context, open the prompt through their own value, never
        // through session.context.
        let (plugin_parts, mut extra): (Vec<_>, Vec<_>) = (bundle.main_parts.into_iter())
            .filter(|p| p.origin != PromptPartOrigin::MainTemplate)
            .partition(|p| {
                matches!(
                    p.origin,
                    PromptPartOrigin::PinnedContext | PromptPartOrigin::PluginContext
                )
            });
        extra.extend(
            ctx.appetite
                .clone()
                .filter(|_| !ctx.no_appetite.contains(&origin)),
        );
        extra.extend(ctx.given.clone());
        extra.extend(ctx.round_report.clone());
        let node_feedback = raw_feedback.map(|note| {
            let body = match rework_media {
                Some(rework) => {
                    let asset_gen = rework
                        .asset_generation
                        .get(&origin)
                        .copied()
                        .unwrap_or(false);
                    enhance_feedback_with_media(note, rework, asset_gen)
                }
                None => note.to_owned(),
            };
            ComposedPromptPart {
                origin: PromptPartOrigin::RuntimeFooter,
                source: Some("feedback".to_owned()),
                content: format!("## Feedback from the person\n{body}"),
            }
        });
        extra.extend(node_feedback);
        extra.extend(repair.clone());
        extra.extend(
            answered_questions
                .get(&origin)
                .and_then(|rows| flow_engine::answers_part(rows)),
        );
        extra.extend(ctx.handed_in.get(&origin).and_then(|r| handed_in_part(r)));
        // A run's own earlier try (a conversation turn's copy keeps its own saved try).
        extra.extend(ctx.earlier_tries.contains(&node.id).then(|| {
            ComposedPromptPart {
                origin: PromptPartOrigin::RuntimeFooter,
                source: Some("earlier try".to_owned()),
                content: crate::recovery::earlier_try_line(
                    !ctx.folder_bases.is_empty(),
                    looped(&node.id),
                )
                .to_owned(),
            }
        }));
        let vars = static_vars.get_or_insert_with(BTreeMap::new);
        if let Some(card) = &ctx.card {
            let criteria = card.acceptance_criteria.clone().unwrap_or_default();
            vars.insert("card.code".to_owned(), card.code.clone());
            vars.insert("card.title".to_owned(), card.title.clone());
            vars.insert("card.brief".to_owned(), card.brief.clone());
            vars.insert("card.acceptance_criteria".to_owned(), criteria);
        }
        // The brief goes in by its own slot, so a brief edited at a breakpoint is what runs.
        let brief_part = |p: &&ComposedPromptPart| p.origin == PromptPartOrigin::HandoffBrief;
        let slots_brief = extra.iter().any(|p| brief_part(&p));
        let rest = extra.iter().filter(|p| !brief_part(p));
        let text: Vec<_> = rest.map(|p| p.content.as_str()).collect();
        vars.insert(SESSION_CONTEXT_VAR.to_owned(), text.join("\n\n"));
        let prompt_in = has_prompt_in.contains(&node.id);
        if slots_brief {
            *prompt_template = with_slot(prompt_template, "brief", prompt_in);
        }
        *prompt_template = with_slot(prompt_template, SESSION_CONTEXT_VAR, prompt_in);
        if fed_by.contains_key(&node.id) || has_session_assets {
            vars.insert(ASSETS_BEFORE_VAR.to_owned(), ASSETS_BEFORE_MARK.to_owned());
            *prompt_template = with_slot(prompt_template, ASSETS_BEFORE_VAR, prompt_in);
        }
        if !plugin_parts.is_empty() {
            let text: Vec<_> = plugin_parts.iter().map(|p| p.content.as_str()).collect();
            vars.insert(PLUGIN_CONTEXT_VAR.to_owned(), text.join("\n\n"));
            *prompt_template = format!("{{{{{PLUGIN_CONTEXT_VAR}}}}}\n\n{prompt_template}");
        }
        plan.prompt.main_parts.extend(extra);
        plan.prompt.main_parts.splice(0..0, plugin_parts);
        (plan.prompt.warnings).extend(pin.iter().flat_map(|p| p.warnings.iter().cloned()));
    }
    BridgeSession {
        session_id: ctx.session_id.clone(),
        turn_id: ctx.turn_id.clone(),
        card_id: ctx.card.as_ref().map(|c| c.id.clone()),
        card_names: (ctx.card.as_ref()).map(|c| (c.code.clone(), c.round)),
        handed_in: ctx.handed_in.clone(),
        fed_by,
    }
}

/// The [`HarnessAdapter`] the engine's agent executor runs CLIs through: each call becomes one
/// work invocation of the [`InvocationRunner`] against the run's workspace store.
pub struct InvocationBridge {
    runner: InvocationRunner,
    store: Arc<WorkspaceStore>,
    nodes: BTreeMap<NodeId, PlannedNode>,
    session: Option<BridgeSession>,
    /// The talk lines of each granted node, with or without a session.
    talk: BTreeMap<NodeId, Vec<ResolvedTalkLine>>,
    /// Answer-only peers outside the run's graph (another step, or another owner of the step).
    answer_only_peers: BTreeMap<NodeId, PlannedNode>,
    /// The project's read-only folders, set on every invocation.
    read_only: Vec<PathBuf>,
    /// Whether a shell-less code agent's work is committed when it hands it in (the run's
    /// workspace is a Git workspace, so its nodes work in run worktrees).
    submit_commits: bool,
    /// The plugin MCP server each node's command line carries, checked again at every launch.
    plugin_servers: BTreeMap<NodeId, WiredPluginServer>,
    /// The run's event sink, so a cancelled asking run still records its token telemetry on the run.
    event_sink: Option<Arc<crate::run_manager::DaemonEventSink>>,
    /// The run's other writable Git folders, committed with the node's own worktree when it asks
    /// and, for a code agent without a shell, when it hands its work in.
    folders: Vec<RunFolder>,
    /// Per-node resolved `supports_vision` (`Some(false)` skips reviewer media materialization).
    supports_vision: BTreeMap<NodeId, Option<bool>>,
    /// Where each session agent of the run first started (a loop's member: its round 1), so a
    /// try that fails in a later round keeps all it wrote since, to fit the loop's restart.
    first_starts: Mutex<BTreeMap<NodeId, String>>,
    /// The loop members handed another member's work each round: each of their tries notes
    /// where it started itself ([`flow_engine::loop_members_fed_from_inside`]).
    fed_in_loops: BTreeSet<NodeId>,
    /// The output each planned node is checked for ([`planned_output_kinds`]); a node not in it
    /// is checked for its agent's own.
    output_kinds: BTreeMap<NodeId, OutputKind>,
}

impl InvocationBridge {
    #[must_use]
    pub fn new(
        runner: InvocationRunner,
        store: Arc<WorkspaceStore>,
        nodes: BTreeMap<NodeId, PlannedNode>,
    ) -> Self {
        Self {
            runner,
            store,
            nodes,
            session: None,
            talk: BTreeMap::new(),
            answer_only_peers: BTreeMap::new(),
            read_only: Vec::new(),
            submit_commits: false,
            plugin_servers: BTreeMap::new(),
            event_sink: None,
            folders: Vec::new(),
            supports_vision: BTreeMap::new(),
            first_starts: Mutex::new(BTreeMap::new()),
            fed_in_loops: BTreeSet::new(),
            output_kinds: BTreeMap::new(),
        }
    }

    /// Sets the output each planned node is checked for ([`planned_output_kinds`]): a code
    /// node's work is committed on submit by it, whatever its agent's own contract says.
    #[must_use]
    pub fn with_output_kinds(mut self, kinds: BTreeMap<NodeId, OutputKind>) -> Self {
        self.output_kinds = kinds;
        self
    }

    /// The output `node_id` is checked for: its node's, else its agent's own.
    fn output_kind(&self, node_id: &NodeId, agent: &AgentConfigFile) -> OutputKind {
        (self.output_kinds.get(node_id).copied()).unwrap_or_else(|| agent.output_contract.kind())
    }

    /// The contract `node_id`'s prompt names ([`node_output_contract`]): its node's kind over
    /// its agent's, and the exact files among its node's output `globs` over the agent's own.
    fn output_contract(
        &self,
        node_id: &NodeId,
        agent: &AgentConfigFile,
        globs: &[String],
    ) -> OutputContract {
        let kind = self.output_kinds.get(node_id).copied();
        node_output_contract(&agent.output_contract, kind, globs)
    }

    /// Sets the loop members handed another member's work each round (the run's graph's
    /// [`flow_engine::loop_members_fed_from_inside`]): their failed tries note their own start.
    #[must_use]
    pub fn with_loop_members_fed_from_inside(mut self, nodes: BTreeSet<NodeId>) -> Self {
        self.fed_in_loops = nodes;
        self
    }

    /// Sets per-node model vision capabilities for reviewer media materialization.
    #[must_use]
    pub fn with_supports_vision(mut self, map: BTreeMap<NodeId, Option<bool>>) -> Self {
        self.supports_vision = map;
        self
    }

    /// Attaches the run's event sink so cancelled asking invocations emit their token telemetry.
    #[must_use]
    pub fn with_event_sink(mut self, sink: Arc<crate::run_manager::DaemonEventSink>) -> Self {
        self.event_sink = Some(sink);
        self
    }

    /// With `on` (a run in a Git workspace), commits the run worktree changes of each code
    /// agent that cannot run a shell (so cannot commit) once its CLI succeeded.
    #[must_use]
    pub fn with_submit_commits(mut self, on: bool, folders: Vec<RunFolder>) -> Self {
        self.submit_commits = on;
        self.folders = folders;
        self
    }

    /// Sets `dirs` as the read-only folders of every invocation.
    #[must_use]
    pub fn with_read_only(mut self, dirs: Vec<PathBuf>) -> Self {
        self.read_only = dirs;
        self
    }

    /// Checks each node's plugin MCP server again before every launch of its command.
    #[must_use]
    pub fn with_plugin_servers(mut self, servers: BTreeMap<NodeId, WiredPluginServer>) -> Self {
        self.plugin_servers = servers;
        self
    }

    /// Why the node's plugin server may not start with this launch, by the one "still allowed"
    /// check; `None` when it may.
    async fn plugin_server_refusal(
        &self,
        req: &HarnessRequest,
        wired: &WiredPluginServer,
    ) -> Option<String> {
        let Some(data_dir) = self.runner.data_dir.as_deref() else {
            return Some("the installed plugins cannot be read".to_owned());
        };
        let key = (&req.run_id, &req.node_id, PluginRunKind::Work);
        let offers = &self.runner.tools.plugin_offers;
        let Some((_, layers)) = offers.get(key, wired.plugin_id.as_str()) else {
            return Some("it is not on for this step".to_owned());
        };
        let root = &self.store.paths().workspace_root;
        let (id, source, kind) = (&wired.plugin_id, &wired.source_id, PluginRunKind::Work);
        plugin_still_allowed(data_dir, root, id, source, &layers, kind)
            .await
            .err()
    }

    /// Runs every invocation as session work, with its session ids.
    #[must_use]
    pub fn with_session(mut self, session: Option<BridgeSession>) -> Self {
        self.session = session;
        self
    }

    /// Lets each granted node `ask_agent` along its talk lines.
    #[must_use]
    pub fn with_talk(mut self, talk: BTreeMap<NodeId, Vec<ResolvedTalkLine>>) -> Self {
        self.talk = talk;
        self
    }

    /// Supplies answer-only peers outside the run's graph for `ask_agent` consultations.
    #[must_use]
    pub fn with_answer_only_peers(mut self, peers: BTreeMap<NodeId, PlannedNode>) -> Self {
        self.answer_only_peers = peers;
        self
    }
}

impl InvocationBridge {
    /// Whether an agent of the CLI `harness` commits its own work (an unknown CLI is taken to).
    fn cli_commits_own_work(&self, harness: &HarnessId) -> bool {
        (self.runner.harnesses.get(harness)).is_none_or(|backend| backend.commits_own_work())
    }

    fn ensure_harness_matches(
        &self,
        req: &HarnessRequest,
        node: &PlannedNode,
    ) -> ContractResult<()> {
        if req.harness_id.as_ref() == Some(&node.snapshot.provider) {
            return Ok(());
        }
        let name = |id: &HarnessId| {
            self.runner
                .harnesses
                .get(id)
                .map_or_else(|| id.to_string(), |b| b.display_name().to_owned())
        };
        let step = req
            .harness_id
            .as_ref()
            .map_or_else(|| "no CLI".to_owned(), name);
        let msg = format!(
            "This step would start {step}, but its agent runs {}; it was not started.",
            name(&node.snapshot.provider)
        );
        Err(ContractError::Harness(msg))
    }

    async fn enforce_plugin_server_allowance(
        &self,
        req: &mut HarnessRequest,
        mcp_servers: &mut Vec<McpServerSpec>,
        log_tx: &mpsc::Sender<RawLogChunk>,
    ) -> ContractResult<()> {
        let wired = self.plugin_servers.get(&req.node_id);
        let refusal = match wired {
            Some(wired) => self
                .plugin_server_refusal(req, wired)
                .await
                .zip(Some(wired)),
            None => None,
        };
        let Some((why, wired)) = refusal else {
            return Ok(());
        };
        let (cmd, id) = (&mut req.command_line, wired.plugin_id.as_str());
        if !flow_harnesses::drop_mcp_server(cmd, &wired.servers, id) {
            let msg = format!(
                "Plugin {id} is not allowed here any more ({why}), and its server cannot be taken out of this CLI's command."
            );
            return Err(ContractError::Harness(msg));
        }
        mcp_servers.retain(|server| server.name != id);
        let env = &mut cmd.env;
        for key in flow_engine::library_inject::PLUGIN_ENV_KEYS {
            if env.set.remove(key).is_some() {
                env.remove.push(key.to_owned());
            }
        }
        let note = format!("Plugin {id}'s server was not started for this step: {why}.\n");
        let chunk = RawLogChunk {
            node_id: req.node_id.clone(),
            stream: LogStream::System,
            bytes: note.into_bytes(),
            timestamp_unix_ms: u64::try_from(now_utc_ms()).unwrap_or_default(),
        };
        let _ = log_tx.send(chunk).await;
        Ok(())
    }

    async fn collect_prior_assets(
        &self,
        req: &HarnessRequest,
    ) -> ContractResult<Vec<AssetCatalogRecord>> {
        let feeders = (self.session.as_ref()).and_then(|s| s.fed_by.get(&req.node_id));
        let mut made_before = Vec::new();
        for feeder in feeders.into_iter().flatten() {
            let kept = self.store.db().list_run_assets(&req.run_id, feeder).await;
            made_before.extend(kept.map_err(|e| {
                ContractError::Other(format!("The files made before it could not be read: {e}"))
            })?);
        }
        if made_before.is_empty()
            && let Some(bridge) = self.session.as_ref()
            && let Ok(page) = self
                .store
                .db()
                .list_session_assets(&bridge.session_id, None, ASSETS_IN_BRIEF_MAX)
                .await
        {
            let mut seen_paths = BTreeSet::new();
            for rec in page.assets {
                if rec.run_id == req.run_id {
                    continue;
                }
                if let Some(cid) = &bridge.card_id
                    && rec.card_id.as_ref().is_some_and(|rc| rc != cid)
                {
                    continue;
                }
                if seen_paths.insert(rec.relative_path.clone()) {
                    made_before.push(rec);
                }
            }
        }
        Ok(made_before)
    }

    async fn prepare_invocation_runtime(
        &self,
        req: &mut HarnessRequest,
        node: &PlannedNode,
        snapshot: &AgentConfigFile,
        prompt: &mut ComposedPromptBundle,
        mcp_servers: Vec<McpServerSpec>,
        log_tx: &mpsc::Sender<RawLogChunk>,
    ) -> ContractResult<(AgentInvocation, Option<Vec<PathBuf>>)> {
        let mut made_before = self.collect_prior_assets(req).await?;
        let mut read_only_list = self.read_only.clone();
        let node_vision = self.supports_vision.get(&req.node_id).copied().flatten();
        if node_vision != Some(false) && !made_before.is_empty() {
            let materialized = crate::run_media::materialize_run_media(
                self.store.paths(),
                self.store.asset_store().as_ref(),
                &req.run_id,
                &req.workdir,
                &made_before,
            )
            .await
            .map_err(ContractError::Other)?;
            if let Some(media) = materialized {
                for dir in media.read_only_dirs {
                    if !read_only_list.contains(&dir) {
                        read_only_list.push(dir);
                    }
                }
                for rec in &mut made_before {
                    if let Some(media_path) = media.paths_by_asset.get(&rec.id) {
                        rec.relative_path = format!(
                            "{} (read-only copy: {})",
                            rec.relative_path,
                            media_path.display()
                        );
                    }
                }
            }
        }
        put_assets_before(
            (prompt, &mut req.command_line),
            assets_brief_part(&made_before),
        );

        let mut invocation = AgentInvocation {
            read_only_dirs: None,
            model: (!snapshot.model.is_empty()).then(|| snapshot.model.clone()),
            effort: snapshot.effort.clone(),
            system_prompt: snapshot.system_prompt.clone(),
            prompt: String::new(),
            conversation: ConversationMode::Fresh,
            permissions: snapshot.tools.clone(),
            working_dir: req.workdir.clone(),
            extra_dirs: Vec::new(),
            // Already in the node's own command line; here so the runner keeps their names.
            mcp_servers,
            scratch_dir: req.scratch_dir.clone(),
            resume_session_id: None,
            fork_session: None,
            stdin_prompt: None,
            workspace_root: Some(self.store.paths().workspace_root.clone()),
            sub_agents: node.sub_agents,
        };
        let backend = self.runner.harnesses.get(&snapshot.provider);
        let system_line = |line: String| RawLogChunk {
            node_id: req.node_id.clone(),
            stream: LogStream::System,
            bytes: line.into_bytes(),
            timestamp_unix_ms: u64::try_from(now_utc_ms()).unwrap_or_default(),
        };
        // A picture the brief names by its CAS address reaches the CLI as its read-only copy,
        // only when the CLI can keep the media folder read-only; else its `cas:` lines stay.
        let media = self.store.paths().run_media_dir(&req.run_id);
        let refused = (backend.as_ref().zip(media)).filter(|(backend, dir)| {
            let probe = AgentInvocation {
                read_only_dirs: Some(vec![dir.clone()]),
                ..invocation.clone()
            };
            backend.validate_invocation(&probe).is_err()
        });
        let wants = node_vision != Some(false) && !cas_hashes_of(&req.command_line).is_empty();
        if let (true, Some((backend, dir))) = (wants, refused) {
            let (cli, dir) = (backend.display_name(), dir.display());
            let line = format!("Pictures not handed over: {cli} cannot keep {dir} read-only\n");
            let _ = log_tx.send(system_line(line)).await;
        } else if wants {
            let (paths, assets) = (self.store.paths(), self.store.asset_store().as_ref());
            let handed =
                hand_cas_pictures(paths, assets, &req.run_id, (prompt, &mut req.command_line))
                    .await;
            for dir in handed.map_err(ContractError::Other)? {
                if !read_only_list.contains(&dir) {
                    read_only_list.push(dir);
                }
            }
        }
        let read_only_dirs = (!read_only_list.is_empty()).then_some(read_only_list);
        invocation.read_only_dirs = read_only_dirs.clone();
        invocation.prompt = req.command_line.stdin.clone().unwrap_or_default();
        // A folder the CLI's write-deny form cannot hold fails the node; a CLI without one runs
        // and its log says which folders it cannot protect.
        if let (Some(backend), Some(dirs)) = (backend, &read_only_dirs) {
            backend.validate_invocation(&invocation)?;
            if backend
                .capabilities()
                .iter()
                .any(|c| c == READ_ONLY_CAPABILITY)
            {
                add_read_only_args(&mut req.command_line, &*backend, &invocation)?;
            } else {
                let names: Vec<_> = dirs.iter().map(|d| d.display().to_string()).collect();
                let line = format!(
                    "{} cannot keep these folders read-only: {}\n",
                    backend.display_name(),
                    names.join(", ")
                );
                let _ = log_tx.send(system_line(line)).await;
            }
        }
        // A cut node picks up its work: its CLI conversation, or its patch replayed.
        crate::recovery::continue_cut_work(&self.store, &req.inputs, &req.workdir, &mut invocation)
            .await
            .map_err(ContractError::Other)?;
        // The pictures the person handed in for this node are in its folder before its CLI starts.
        if let Some(pictures) = self.session.as_ref().and_then(|s| {
            let origin = flow_engine::session_engine::conversation::origin_of(&req.node_id);
            s.handed_in.get(&origin)
        }) {
            let put =
                crate::asset_tools::put_handed_in_pictures(&self.store, &req.workdir, pictures);
            put.await.map_err(ContractError::Other)?;
        }
        Ok((invocation, read_only_dirs))
    }

    async fn save_worktree_snapshots(
        &self,
        run_id: &RunId,
        node_id: &NodeId,
        workdir: &Path,
        ref_suffix: &str,
        fail_on_error: bool,
    ) -> ContractResult<()> {
        let paths = self.store.paths();
        let runs = paths.worktrees.join("runs");
        let hidden = format!("refs/flows/{run_id}/{node_id}/{ref_suffix}");
        // Each other folder under its own ref (`<node>@<folder id>`).
        let folders = (self.folders.iter()).filter_map(|f| {
            let tree = paths.run_folder_worktree(run_id, node_id, &f.slug)?;
            let node = folder_worktree_node(node_id, &f.id);
            Some((tree, format!("refs/flows/{run_id}/{node}/{ref_suffix}")))
        });
        let driver = self.store.worktree_driver().as_ref();
        for (tree, hidden) in std::iter::once((workdir.to_path_buf(), hidden)).chain(folders) {
            let saved = flow_git_cas::commit_on_submit(driver, &runs, &tree, &hidden).await;
            if let Err(err) = saved {
                if fail_on_error {
                    return Err(err);
                }
                tracing::warn!(
                    %run_id,
                    %node_id,
                    error = %err,
                    "pre-ask worktree snapshot not saved"
                );
            }
        }
        Ok(())
    }

    /// Tells, as a warning, each of `declared` (the files the agent was asked to write, for its
    /// node's output `kind`) that is not in `workdir` once its run ended well: on the run's output
    /// check, so its Inspect shows it, and in its step's activity. It never fails the run nor
    /// changes its step.
    async fn warn_missing_files(
        &self,
        snapshot: &AgentConfigFile,
        (workdir, kind): (&Path, OutputKind),
        declared: Vec<String>,
        result: &mut session_runtime::InvocationResult,
    ) {
        let agent = match snapshot.name.trim() {
            "" => snapshot.agent_id.as_str(),
            name => name,
        };
        let missing = missing_files(workdir, declared).await;
        let findings = missing_file_findings(agent, &missing);
        if findings.is_empty() {
            return;
        }
        let record = OutputValidationRecord {
            expected_kind: kind,
            delivered_kind: Some(kind),
            passed: true,
            errors: findings.clone(),
            attempt: NonZeroU32::MIN,
        };
        let db = self.store.db();
        if let Err(err) = db.add_output_check(&result.invocation_id, &record).await {
            tracing::warn!(error = %err, "the missing-file warning was not stored");
        }
        result.output_validation.push(record);
        let Some(session) = self.session.as_ref() else {
            return;
        };
        let turn_id = &session.turn_id;
        let noted = crate::session_driver::edit_session(db, &session.session_id, None, |s| {
            let Some(turn) = s.turns.iter_mut().find(|t| &t.id == turn_id) else {
                return Ok(false);
            };
            let now = now_utc_ms();
            for finding in &findings {
                let level = match finding.severity {
                    FindingSeverity::Error => ActivityLevel::Error,
                    FindingSeverity::Warning => ActivityLevel::Warning,
                };
                let text = finding.message.clone();
                let item = crate::sessions_db::make_activity_item_at(level, text, now);
                turn.activity.push(item);
            }
            Ok(true)
        });
        if let Err(err) = noted.await {
            tracing::warn!(error = %err, "the missing-file warning was not put on its step");
        }
    }

    async fn finalize_execution_outcome(
        &self,
        node: &PlannedNode,
        snapshot: &AgentConfigFile,
        (run_id, node_id, workdir, iteration): (&RunId, &NodeId, &Path, u32),
        result: session_runtime::InvocationResult,
        mut outcome: Option<HarnessOutcome>,
    ) -> ContractResult<HarnessOutcome> {
        // An output handed in through `submit_output` is the node's answer, so the step's
        // output check reads it exactly as an answer the CLI printed.
        if result.error_class.is_none()
            && node.grants.tools.contains(&AgentToolName::SubmitOutput)
            && let Some(outcome) = outcome.as_mut()
        {
            let handed = self
                .store
                .db()
                .invocation_output(&result.invocation_id)
                .await
                .map_err(|e| {
                    ContractError::Other(format!("The output it handed in could not be read: {e}"))
                })?;
            if let Some(answer) = handed.and_then(|p| handed_in_answer(&p.output)) {
                outcome.stdout_text = answer;
            }
        }
        match (result.error_class, outcome) {
            (Some(Class::Cancelled), _) => {
                if crate::invocation_runner::invocation_asked(
                    self.store.db(),
                    &result.invocation_id,
                )
                .await
                {
                    let used = result
                        .usage
                        .iter()
                        .fold(TokenUsage::default(), |acc, u| acc.saturating_add(&u.usage));
                    if let Some(sink) = &self.event_sink {
                        sink.record_cancelled_node_tokens(run_id, node_id, iteration, used)
                            .await;
                    }
                    if self.submit_commits {
                        let suffix = format!("ask_{iteration}");
                        let _ = self
                            .save_worktree_snapshots(run_id, node_id, workdir, &suffix, false)
                            .await;
                    }
                }
                Err(ContractError::Cancelled)
            }
            // Its CLI is held for its quota: nothing ran, and the engine takes the quota break
            // (and its rollback) as for a quota signal from the CLI itself.
            (Some(Class::RateLimit), None) => Ok(HarnessOutcome {
                exit_code: 1,
                token_usage: TokenUsage::default(),
                quota_status: QuotaStatus::Exhausted {
                    provider: snapshot.provider.to_string(),
                    reset_unix_ms: None,
                },
                stdout_json: None,
                stdout_text: result.error_message.unwrap_or_default(),
                captured_files: Vec::new(),
            }),
            // An asset worker whose files failed their check twice fails the node.
            (Some(Class::Timeout | Class::InvalidOutput), _) | (_, None) => {
                Err(ContractError::Harness(
                    result
                        .error_message
                        .unwrap_or_else(|| "The CLI did not run.".to_owned()),
                ))
            }
            // A code node (by its own kind, over its agent's contract) whose agent cannot run a
            // shell, or whose CLI does not commit its own work (Antigravity, told to leave Git
            // to the app), has its work committed on submit, through the worktree driver's
            // checkpoint, in its run worktree and in each other folder's: its edits are then the
            // node's work, never leftovers.
            (None, Some(outcome))
                if self.submit_commits
                    && outcome.exit_code == 0
                    && !matches!(outcome.quota_status, QuotaStatus::Exhausted { .. })
                    && (!snapshot.tools.shell
                        || !self.cli_commits_own_work(&snapshot.provider))
                    && self.output_kind(node_id, snapshot) == OutputKind::Code =>
            {
                let suffix = format!("submit_{iteration}");
                self.save_worktree_snapshots(run_id, node_id, workdir, &suffix, true)
                    .await?;
                Ok(outcome)
            }
            // A non-zero exit or a quota signal is the engine's to judge, as before.
            (_, Some(outcome)) => Ok(outcome),
        }
    }
}

#[async_trait]
impl HarnessAdapter for InvocationBridge {
    async fn execute(
        &self,
        mut req: HarnessRequest,
        log_tx: mpsc::Sender<RawLogChunk>,
        cancel: CancellationToken,
    ) -> ContractResult<HarnessOutcome> {
        let Some(node) = self.nodes.get(&req.node_id) else {
            let msg = format!("node '{}' has no agent to invoke", req.node_id);
            return Err(ContractError::InvalidInput(msg));
        };
        // The environment is chosen for the agent's CLI: a step set to start another CLI fails.
        self.ensure_harness_matches(&req, node)?;
        // A plugin server starts only while the plugin is still allowed here: otherwise this
        // launch goes without it (its config written again without it) and the run says why.
        let mut mcp_servers = node.mcp_servers.clone();
        self.enforce_plugin_server_allowance(&mut req, &mut mcp_servers, &log_tx)
            .await?;

        let (mut snapshot, mut prompt) = (node.snapshot.clone(), node.prompt.clone());
        if let Some(planned) = &node.template {
            record_sent_template(&mut prompt, planned, &req);
        }
        let card = (self.session.as_ref()).and_then(|s| s.card_names.as_ref());
        place_output_path(
            &mut snapshot,
            (&mut prompt, &mut req.command_line),
            &req.workdir,
            card,
            req.iteration,
        )
        .await?;

        let (invocation, read_only_dirs) = self
            .prepare_invocation_runtime(
                &mut req,
                node,
                &snapshot,
                &mut prompt,
                mcp_servers,
                &log_tx,
            )
            .await?;
        keep_multi_agent_last(&mut prompt);

        let lines = self.talk.get(&req.node_id).cloned().unwrap_or_default();
        let peers: BTreeMap<NodeId, PlannedNode> = (lines.iter())
            .filter_map(|l| {
                let peer = self
                    .nodes
                    .get(&l.peer)
                    .or_else(|| self.answer_only_peers.get(&l.peer))?;
                Some((l.peer.clone(), peer.clone()))
            })
            .collect();
        // The grant was made at run start (`ask_agent` along talk lines, see `grant_talk_lines`).
        let asks = node.grants.tools.contains(&AgentToolName::AskAgent);
        let invocation_id = format!("inv_{}", uuid::Uuid::new_v4().simple());
        let _scope = (asks && !peers.is_empty()).then(|| {
            let scope = ConsultScope {
                chain: vec![req.node_id.clone()],
                asker_agent_id: snapshot.agent_id.clone(),
                lines,
                max_consults: snapshot.budgets.max_consults,
                peers,
                working_dir: req.workdir.clone(),
                read_only_dirs,
                runner: self.runner.clone(),
                cancel: cancel.clone(),
            };
            (self.runner.tools.consultations).register(&invocation_id, scope)
        });
        let session = self.session.as_ref();
        let plan = InvocationPlan {
            invocation_id,
            kind: InvocationKind::Work,
            run_id: req.run_id.clone(),
            node_id: req.node_id.clone(),
            agent_id: snapshot.agent_id.clone(),
            iteration: req.iteration,
            session_id: session.map(|s| s.session_id.clone()),
            turn_id: session.map(|s| s.turn_id.clone()),
            card_id: session.and_then(|s| s.card_id.clone()),
            parent_invocation_id: None,
            conversation_id: None,
            agent_snapshot: snapshot.clone(),
            prompt,
            invocation,
            budgets: InvocationBudgets {
                max_turns: None,
                timeout_secs: node.timeout_secs.unwrap_or(FLOW_NODE_TIMEOUT),
                ..snapshot.budgets.clone()
            },
            grants: node.grants.clone(),
            expected_output: None,
            start_ref: None,
        };
        let (workdir, node_id, iteration) =
            (req.workdir.clone(), req.node_id.clone(), req.iteration);
        let run_id = req.run_id.clone();
        // Where a session agent's try starts, so a failed one keeps what it wrote: a loop's
        // member, since it first started in this run (its loop starts again from round 1).
        let start = if self.submit_commits && self.session.is_some() {
            let head = flow_git_cas::GitWorktreeDriver::head_rev(&workdir).await;
            head.ok().map(|head| self.first_start(&node_id, head))
        } else {
            None
        };
        let contract = self.output_contract(&req.node_id, &snapshot, &req.output_globs);
        let (declared, kind) = (
            declared_files(&contract, &req.output_globs),
            contract.kind(),
        );
        let prepared = Arc::new(PreparedRun {
            inner: Arc::clone(&self.runner.adapter),
            wired: !node.grants.tools.is_empty(),
            request: req,
            live_log: log_tx,
            outcome: Mutex::new(None),
        });
        let runner = InvocationRunner {
            adapter: Arc::clone(&prepared) as Arc<dyn HarnessAdapter>,
            ..self.runner.clone()
        };
        let request = InvocationRequest {
            plan,
            owned_paths: None,
            check_command: None,
            publish_node_events: false,
            cancel,
            coordinator: None,
        };
        let mut result = runner.run(&self.store, request).await;
        let outcome = prepared.outcome.lock().ok().and_then(|mut o| o.take());
        // A run that ended well is told, as a warning, of each file it was asked to write and
        // did not: its step's status is not changed by it.
        let ended_well = result.error_class.is_none()
            && outcome.as_ref().is_some_and(|o| {
                o.exit_code == 0 && !matches!(o.quota_status, QuotaStatus::Exhausted { .. })
            });
        if ended_well {
            let at = (workdir.as_path(), kind);
            self.warn_missing_files(&snapshot, at, declared, &mut result)
                .await;
        }
        let at = (&run_id, &node_id, workdir.as_path(), iteration);
        let finalized =
            (self.finalize_execution_outcome(node, &snapshot, at, result, outcome)).await;
        let failed = match &finalized {
            Ok(o) => o.exit_code != 0 && !matches!(o.quota_status, QuotaStatus::Exhausted { .. }),
            Err(err) => !matches!(err, ContractError::Cancelled),
        };
        if let Some(start) = start.filter(|_| failed) {
            self.keep_failed_work(at, &start).await;
        }
        finalized
    }
}

impl InvocationBridge {
    /// Where `node` first started in this run: `head` (where this try starts) on its first try,
    /// else what its first try noted; a loop's member handed another member's work, `head`.
    fn first_start(&self, node: &NodeId, head: String) -> String {
        if self.fed_in_loops.contains(node) {
            return head;
        }
        match self.first_starts.lock() {
            Ok(mut firsts) => firsts.entry(node.clone()).or_insert(head).clone(),
            Err(_) => head,
        }
    }

    /// A session agent whose try failed keeps what it wrote for its step's Try again: all of
    /// its folder under the hidden ref `failed_<n>` (its commits and the files it left
    /// uncommitted), beside the commit `start` it first started from in this run (a loop's
    /// member: its round 1, so the patch holds its earlier rounds' work too). Best effort.
    async fn keep_failed_work(
        &self,
        (run_id, node_id, workdir, iteration): (&RunId, &NodeId, &Path, u32),
        start: &str,
    ) {
        let suffix = format!("{}{iteration}", crate::recovery::FAILED_TRY_TAG);
        let _ = (self.save_worktree_snapshots(run_id, node_id, workdir, &suffix, false)).await;
        let failed = format!("refs/flows/{run_id}/{node_id}/{suffix}");
        crate::recovery::note_failed_try_start(workdir, &failed, start).await;
    }
}

/// Puts the card's code and round (without a card, the node's iteration) and the agent's id
/// into an asset worker's output path and makes each of its folders, never through a link. The
/// snapshot (so its tools), its instructions and its command line then name that folder.
///
/// # Errors
/// The sentence when the path cannot be used for this run or a link is on its way: the CLI
/// does not start.
async fn place_output_path(
    snapshot: &mut AgentConfigFile,
    (prompt, command_line): (&mut ComposedPromptBundle, &mut HarnessCommandLine),
    workdir: &Path,
    card: Option<&(String, u32)>,
    iteration: u32,
) -> ContractResult<()> {
    let agent = snapshot.agent_id.as_str();
    let Some(worker) = snapshot.asset_worker.as_mut() else {
        return Ok(());
    };
    let names = OutputPathNames {
        card: card.map(|(code, _)| code.as_str()),
        round: Some(card.map_or(iteration, |(_, round)| *round)),
        agent: Some(agent),
    };
    let expanded = expand_output_path(&worker.output_path, &names)
        .map_err(|refusal| ContractError::Other(refusal.to_string()))?;
    for folder in output_paths_of(&expanded, &worker.ways) {
        let Ok(at) = crate::session_storage::checked(workdir, &folder).await else {
            return Err(ContractError::Other(format!(
                "The output path '{folder}' goes through a link. Choose a folder inside the project."
            )));
        };
        tokio::fs::create_dir_all(&at).await?;
    }
    let (from, to) = (worker.output_path.as_str(), expanded.as_str());
    let (from, to) = (format!("`{from}`"), format!("`{to}`"));
    // The words of `asset_worker_instructions`, already in the command line, name the folder.
    let parts = prompt.main_parts.iter_mut();
    for part in parts.filter(|p| from != to && p.source.as_deref() == Some("asset worker")) {
        let said = part.content.replacen(&from, &to, 1);
        let texts = (command_line.stdin.iter_mut()).chain(command_line.args.iter_mut());
        let files = command_line
            .scratch_files
            .iter_mut()
            .map(|f| &mut f.contents);
        for text in texts.chain(files) {
            *text = text.replace(&part.content, &said);
        }
        part.content = said;
    }
    worker.output_path = expanded;
    Ok(())
}

/// Puts the files the nodes feeding this one kept (`part`, or nothing) where its command line
/// holds [`ASSETS_BEFORE_MARK`], and the part beside the other handed parts of its prompt. The
/// list goes in after the one rendering pass, so its agents' lines are never expanded.
fn put_assets_before(
    (prompt, command_line): (&mut ComposedPromptBundle, &mut HarnessCommandLine),
    part: Option<ComposedPromptPart>,
) {
    let content = part.as_ref().map_or("", |p| p.content.as_str());
    let gap = if content.is_empty() { "" } else { "\n\n" };
    let (spaced, said) = (
        format!("\n\n{ASSETS_BEFORE_MARK}"),
        format!("{gap}{content}"),
    );
    let texts = (command_line.stdin.iter_mut()).chain(command_line.args.iter_mut());
    let files = (command_line.scratch_files.iter_mut()).map(|f| &mut f.contents);
    for text in texts
        .chain(files)
        .filter(|t| t.contains(ASSETS_BEFORE_MARK))
    {
        *text = text
            .replace(&spaced, &said)
            .replace(ASSETS_BEFORE_MARK, content);
    }
    prompt.main_parts.extend(part);
}

/// The CAS addresses the `cas:` picture lines of a node's command line name, each once.
fn cas_hashes_of(command_line: &HarnessCommandLine) -> Vec<Blake3Hash> {
    let mut hashes = Vec::new();
    let files = command_line.scratch_files.iter().map(|f| &f.contents);
    for text in (command_line.stdin.iter().chain(&command_line.args)).chain(files) {
        for hash in cas_picture_hashes(text) {
            if !hashes.contains(&hash) {
                hashes.push(hash);
            }
        }
    }
    hashes
}

/// Points each `cas:` picture line of the node's prompt (a launch picture, or one pasted in a
/// spec, a comment or an answer) at its read-only copy in the run's media folder, and returns
/// the folders the CLI reads only. The stored texts keep their `cas:` address; one that names
/// no picture of this workspace stays as it is.
async fn hand_cas_pictures(
    paths: &WorkspacePaths,
    assets: &dyn AssetStore,
    run: &RunId,
    (prompt, command_line): (&mut ComposedPromptBundle, &mut HarnessCommandLine),
) -> Result<Vec<PathBuf>, String> {
    let hashes = cas_hashes_of(command_line);
    if hashes.is_empty() {
        return Ok(Vec::new());
    }
    let Some(media) =
        crate::run_media::materialize_cas_pictures(paths, assets, run, &hashes).await?
    else {
        return Ok(Vec::new());
    };
    let shown = (media.paths_by_asset.iter())
        .map(|(hash, path)| (hash.clone(), path.display().to_string()))
        .collect();
    let texts = (command_line.stdin.iter_mut()).chain(command_line.args.iter_mut());
    let files = command_line
        .scratch_files
        .iter_mut()
        .map(|f| &mut f.contents);
    let parts = (prompt.system_parts.iter_mut()).chain(prompt.main_parts.iter_mut());
    for text in texts.chain(files).chain(parts.map(|p| &mut p.content)) {
        *text = with_picture_paths(text, &shown);
    }
    Ok(media.read_only_dirs)
}

/// The files an agent node was asked to write: the expected files of the text contract its
/// prompt names (`contract`, its node's over its agent's: [`node_output_contract`]), then its
/// node's output globs, each once.
fn declared_files(contract: &OutputContract, globs: &[String]) -> Vec<String> {
    let expected = match contract {
        OutputContract::Text { expected_files } => expected_files.as_slice(),
        OutputContract::Any
        | OutputContract::Code { .. }
        | OutputContract::Data { .. }
        | OutputContract::Verdict
        | OutputContract::Asset { .. }
        | OutputContract::Cards { .. } => &[],
    };
    let mut out: Vec<String> = Vec::new();
    for path in expected.iter().chain(globs).map(|p| p.trim()) {
        if !path.is_empty() && !out.iter().any(|o| o == path) {
            out.push(path.to_owned());
        }
    }
    out
}

/// Those of `declared` (paths or globs) that match no real file in `workdir`. One that cannot
/// be read as a glob is not counted: nothing can be said of it.
async fn missing_files(workdir: &Path, declared: Vec<String>) -> Vec<String> {
    if declared.is_empty() {
        return declared;
    }
    let dir = workdir.to_path_buf();
    let look = tokio::task::spawn_blocking(move || {
        let found = |p: &String| {
            flow_harnesses::runner::collect_output_globs(&dir, std::slice::from_ref(p), 1)
                .map_or(true, |files| !files.is_empty())
        };
        declared.into_iter().filter(|p| !found(p)).collect()
    });
    look.await.unwrap_or_default()
}

/// The warning, in plain words, for each file `agent` was asked to write and did not.
fn missing_file_findings(agent: &str, missing: &[String]) -> Vec<OutputFinding> {
    let is_glob = |p: &str| p.contains(['*', '?', '[', '{']);
    (missing.iter())
        .map(|path| OutputFinding {
            severity: FindingSeverity::Warning,
            message: if is_glob(path) {
                format!(
                    "{agent} was asked to write files matching {path}, but none is in its work."
                )
            } else {
                format!("{agent} was asked to write {path}, but the file is not in its work.")
            },
            path: None,
        })
        .collect()
}

/// Runs the node's own prepared command line (bound agent, library injection, local model
/// server) for the runner, copying its log to the engine's live log as well.
struct PreparedRun {
    inner: Arc<dyn HarnessAdapter>,
    /// Its command line carries the agent tools (tool server or helper) and so needs a ticket.
    wired: bool,
    request: HarnessRequest,
    live_log: mpsc::Sender<RawLogChunk>,
    outcome: Mutex<Option<HarnessOutcome>>,
}

#[async_trait]
impl HarnessAdapter for PreparedRun {
    async fn execute(
        &self,
        runner_request: HarnessRequest,
        log_tx: mpsc::Sender<RawLogChunk>,
        cancel: CancellationToken,
    ) -> ContractResult<HarnessOutcome> {
        // The runner's ticket (issued only with grants) reaches the node's own command line,
        // whose tool MCP server, when its CLI takes MCP, was wired in at run start. A command
        // wired for tools never runs without its ticket.
        if self.wired && runner_request.tool_access.is_none() {
            let msg = "The node's agent tools are wired but no run ticket was issued.";
            return Err(ContractError::Harness(msg.to_owned()));
        }
        let mut request = self.request.clone();
        request.tool_access = runner_request.tool_access;
        // So are the names of the user's variables the runner's filter passed for this attempt.
        request.command_line.env.inherit_only = runner_request.command_line.env.inherit_only;
        let (tx, mut rx) = mpsc::channel::<RawLogChunk>(256);
        let live = self.live_log.clone();
        let tee = tokio::spawn(async move {
            while let Some(chunk) = rx.recv().await {
                // Telemetry and inside notes are for the runner, never for the node's stored log.
                if telemetry_note(&chunk).is_none() && inside_note(&chunk).is_none() {
                    let _ = live.send(chunk.clone()).await;
                }
                let _ = log_tx.send(chunk).await;
            }
        });
        let executed = self.inner.execute(request, tx, cancel).await;
        let _ = tee.await;
        if let (Ok(outcome), Ok(mut slot)) = (&executed, self.outcome.lock()) {
            *slot = Some(outcome.clone());
        }
        executed
    }
}

/// [`NodeExecutor`] for bound agent nodes: the engine's agent executor with every CLI run going
/// through an [`InvocationBridge`].
pub struct AgentExecutor {
    inner: EngineAgentExecutor,
}

impl AgentExecutor {
    #[must_use]
    pub fn new(
        adapter: Arc<dyn HarnessAdapter>,
        worktree_driver: Arc<LeaseTrackingWorktreeDriver>,
        asset_store: Arc<dyn AssetStore>,
        event_sink: Arc<dyn RunEventSink>,
        workspace: (
            bool,
            Option<String>,
            BTreeMap<NodeId, String>,
            Vec<RunFolder>,
        ),
    ) -> Self {
        let (is_git, git_head, output_subdirs, folders) = workspace;
        let inner = EngineAgentExecutor::new(worktree_driver, asset_store, adapter, event_sink)
            .with_workspace_config(is_git, git_head, output_subdirs)
            .with_folders(folders);
        Self { inner }
    }
}

#[async_trait]
impl NodeExecutor for AgentExecutor {
    async fn execute(&self, req: NodeExecutionRequest) -> ContractResult<NodeExecutionResult> {
        self.inner.execute(req).await
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use flow_harnesses::classes::ClaudeCodeHarness;

    use super::*;

    /// A class that can protect folders and passes `tokens` for them.
    struct Passes(Vec<&'static str>);

    impl CliHarnessBackend for Passes {
        fn harness_id(&self) -> HarnessId {
            HarnessId::new("passes")
        }
        fn class_name(&self) -> &'static str {
            "Passes"
        }
        fn display_name(&self) -> &'static str {
            "Passes"
        }
        fn binary_name(&self) -> &'static str {
            "passes"
        }
        fn capabilities(&self) -> Vec<String> {
            vec![READ_ONLY_CAPABILITY.to_owned()]
        }
        fn build_agent_invocation_args(
            &self,
            _: &str,
            _: Option<EffortId>,
            _: &str,
            _: &str,
            _: &[String],
        ) -> Vec<String> {
            Vec::new()
        }
        fn read_only_args(&self, _: &AgentInvocation) -> ContractResult<Vec<String>> {
            Ok(self.0.iter().map(|t| (*t).to_owned()).collect())
        }
    }

    fn invocation(system_prompt: &str) -> AgentInvocation {
        AgentInvocation {
            read_only_dirs: Some(vec![PathBuf::from("/srv/ro")]),
            model: None,
            effort: None,
            system_prompt: system_prompt.to_owned(),
            prompt: "Go".to_owned(),
            conversation: ConversationMode::Fresh,
            permissions: ToolPermissions {
                read: true,
                edit: true,
                shell: false,
                web: false,
                library_item_ids: Vec::new(),
            },
            working_dir: PathBuf::from("/w"),
            extra_dirs: Vec::new(),
            mcp_servers: Vec::new(),
            scratch_dir: PathBuf::from("/s"),
            resume_session_id: None,
            fork_session: None,
            stdin_prompt: None,
            workspace_root: None,
            sub_agents: None,
        }
    }

    /// Claude Code (a Multi-agent way) and Pi (none), as the daemon's registry has them.
    struct TwoClis;

    impl HarnessRegistry for TwoClis {
        fn get(&self, id: &HarnessId) -> Option<Arc<dyn CliHarnessBackend>> {
            match id.as_str() {
                "ClaudeCode" => Some(Arc::new(ClaudeCodeHarness)),
                "Pi" => Some(Arc::new(flow_harnesses::classes::PiHarness)),
                _ => None,
            }
        }
        fn all(&self) -> Vec<Arc<dyn CliHarnessBackend>> {
            Vec::new()
        }
        fn descriptor(&self, _: &HarnessId) -> Option<HarnessDescriptor> {
            None
        }
    }

    /// One bound agent node on `provider` and its plan, with what its layers say for the
    /// Multi-agent switch and the CLI's own sub-agents.
    fn one_node(
        provider: &str,
        (multi_agent, sub_agents): (Option<bool>, Option<bool>),
        gate_role: Option<FlowGateRole>,
    ) -> Result<(FlowGraph, BTreeMap<NodeId, PlannedNode>), serde_json::Error> {
        let snapshot: AgentConfigFile = serde_json::from_value(serde_json::json!({
            "schema_version": 1, "agent_id": "agt_dev", "name": "Dev", "role": "Developer",
            "category": "Dev", "harness_class": "Cli", "provider": provider, "model": "m",
            "effort": null, "system_prompt": "", "main_prompt": "Do the task",
            "output_contract": {"kind": "any"},
            "tools": {"read": true, "edit": true, "shell": false, "web": false, "library_item_ids": []},
            "fallback_models": [], "fallback_when_judging": false, "capabilities": [],
            "budgets": {"timeout_secs": 60, "max_turns": null, "max_consults": null}
        }))?;
        let node = FlowNode {
            id: NodeId::new("dev"),
            label: "Dev".to_owned(),
            position: NodePosition::default(),
            kind: NodeKind::Harness {
                cli_bin: "/opt/cli".to_owned(),
                args_template: vec!["--".to_owned(), "{{prompt}}".to_owned()],
                prompt_template: "Do the task\n\n{{session.context}}".to_owned(),
                output_globs: Vec::new(),
                agent_id: Some(snapshot.agent_id.clone()),
                harness_id: Some(HarnessId::new(provider)),
                env: None,
                scratch_files: None,
                stdin: None,
                static_vars: Some(BTreeMap::from([(
                    SESSION_CONTEXT_VAR.to_owned(),
                    "## Feedback from the person\nShorter".to_owned(),
                )])),
            },
            inputs: Vec::new(),
            outputs: Vec::new(),
            ui_meta: gate_role.map(|role| FlowNodeUiMeta {
                gate_role: Some(role),
                ..Default::default()
            }),
        };
        let flow = FlowGraph {
            id: FlowId::new("flw_multi"),
            name: "Multi".to_owned(),
            description: String::new(),
            nodes: vec![node],
            edges: Vec::new(),
            ui_meta: None,
        };
        let plan = PlannedNode {
            snapshot,
            prompt: ComposedPromptBundle {
                system_parts: Vec::new(),
                main_parts: parts(PromptPartOrigin::MainTemplate, "Do the task"),
                warnings: Vec::new(),
            },
            consult_system_parts: None,
            grants: ToolGrantSet::default(),
            mcp_servers: Vec::new(),
            sub_agents,
            multi_agent,
            template: None,
            // Its node's own words: a consult of it opens with them.
            own_main_prompt: true,
            timeout_secs: None,
        };
        Ok((flow, BTreeMap::from([(NodeId::new("dev"), plan)])))
    }

    #[test]
    fn the_multi_agent_line_ends_the_prompt_only_when_the_switch_is_on()
    -> Result<(), Box<dyn std::error::Error>> {
        let id = NodeId::new("dev");
        // Unset, off, sub-agents off, a CLI without a way, a gate's decider: the node is left
        // exactly as it was.
        let decider = Some(FlowGateRole::AutoDecision);
        for (cli, layers, gate) in [
            ("ClaudeCode", (None, None), None),
            ("ClaudeCode", (Some(false), Some(true)), None),
            ("ClaudeCode", (Some(true), Some(false)), None),
            ("Pi", (Some(true), None), None),
            ("ClaudeCode", (Some(true), None), decider),
        ] {
            let (mut flow, mut planned) = one_node(cli, layers, gate)?;
            let before = (flow.clone(), planned.get(&id).map(|p| p.prompt.clone()));
            apply_multi_agent(&mut flow, &mut planned, &TwoClis);
            let after = (flow, planned.get(&id).map(|p| p.prompt.clone()));
            assert_eq!(after, before, "{cli} {layers:?}");
        }
        // On: the CLI's line is the prompt's last words and the record's last part.
        let (mut flow, mut planned) = one_node("ClaudeCode", (Some(true), None), None)?;
        apply_multi_agent(&mut flow, &mut planned, &TwoClis);
        let line = (ClaudeCodeHarness.multi_agent_way()).map(|w| w.prompt_line);
        let line = line.ok_or("Claude Code has a way")?;
        let Some(NodeKind::Harness {
            prompt_template,
            static_vars,
            ..
        }) = flow.nodes.first().map(|n| &n.kind)
        else {
            return Err("no bound node".into());
        };
        let no_inputs = BTreeMap::new();
        let vars =
            flow_engine::project_rules::node_prompt_variables(static_vars.as_ref(), &no_inputs);
        let sent = flow_engine::project_rules::render_node_prompt(prompt_template, &vars);
        let want = format!("Do the task\n\n## Feedback from the person\nShorter\n\n{line}");
        assert_eq!(sent, want);
        let prompt = planned.get(&id).map(|p| &p.prompt).ok_or("no plan")?;
        let last = prompt.main_parts.last().ok_or("no part")?;
        assert_eq!(
            (last.origin, last.source.as_deref(), last.content.as_str()),
            (
                PromptPartOrigin::RuntimeFooter,
                Some(MULTI_AGENT_SOURCE),
                line.as_str()
            )
        );
        // The record of what the template sent leaves the line to its own part.
        let template = PlannedTemplate {
            template: prompt_template.clone(),
            vars: static_vars.clone().unwrap_or_default(),
        };
        let mut recorded = prompt.clone();
        let req = HarnessRequest {
            run_id: RunId::new("run_multi"),
            node_id: id.clone(),
            iteration: 1,
            harness_id: None,
            command_line: HarnessCommandLine::default(),
            output_globs: Vec::new(),
            workdir: PathBuf::from("/w"),
            scratch_dir: PathBuf::from("/s"),
            log_file: PathBuf::from("/s/log"),
            inputs: BTreeMap::new(),
            tool_access: None,
        };
        record_sent_template(&mut recorded, &template, &req);
        let texts: Vec<&str> = recorded
            .main_parts
            .iter()
            .map(|p| p.content.as_str())
            .collect();
        assert_eq!(texts, ["Do the task", line.as_str()]);
        // A consult that opens with the node's own words leaves every slot recorded apart
        // empty, so it never carries the line (`consultations::standing_instructions`).
        let mut own = vars.clone();
        own.retain(|key, _| !slot_recorded_apart(key, true));
        let consulted = flow_engine::project_rules::render_node_prompt(prompt_template, &own);
        assert!(!consulted.contains(&line), "{consulted}");
        Ok(())
    }

    #[test]
    fn read_only_args_go_first_and_a_class_that_passes_none_or_a_bare_token_fails() {
        // A system prompt of `--` keeps its place right after `--system-prompt`.
        let inv = invocation("--");
        let bare = AgentInvocation {
            read_only_dirs: None,
            ..inv.clone()
        };
        let mut cmd = ClaudeCodeHarness.build_invocation(&bare);
        let prepared = cmd.args.clone();
        let added = add_read_only_args(&mut cmd, &ClaudeCodeHarness, &inv);
        assert!(added.is_ok(), "{added:?}");
        let rules = ClaudeCodeHarness.read_only_args(&inv).unwrap_or_default();
        assert_eq!(cmd.args, [rules, prepared].concat());
        let at = cmd.args.iter().position(|a| a == "--system-prompt");
        assert_eq!(
            at.and_then(|i| cmd.args.get(i + 1)).map(String::as_str),
            Some("--")
        );

        let failing = [
            vec![],
            vec!["--add-dir", "/srv/ro"],
            vec!["/srv/ro"],
            vec!["--=x"],
        ];
        for tokens in failing {
            let mut cmd = HarnessCommandLine::default();
            let added = add_read_only_args(&mut cmd, &Passes(tokens.clone()), &inv);
            assert!(
                matches!(added, Err(ContractError::Harness(_))),
                "{tokens:?}"
            );
            assert!(cmd.args.is_empty(), "{tokens:?}");
        }
    }

    /// Writes one line of its CLI and one telemetry note of its own, then ends.
    struct LineAndNote;

    #[async_trait]
    impl HarnessAdapter for LineAndNote {
        async fn execute(
            &self,
            req: HarnessRequest,
            log_tx: mpsc::Sender<RawLogChunk>,
            _: CancellationToken,
        ) -> ContractResult<HarnessOutcome> {
            let note = r#"[harness] telemetry {"events":[{"type":"usage","usage":{"input_tokens":9,"output_tokens":1},"scope":"total"}]}"#;
            for (stream, text) in [
                (LogStream::Stdout, "Half done.\n".to_owned()),
                (LogStream::System, format!("{note}\n")),
            ] {
                let chunk = RawLogChunk {
                    node_id: req.node_id.clone(),
                    stream,
                    bytes: text.into_bytes(),
                    timestamp_unix_ms: 0,
                };
                let _ = log_tx.send(chunk).await;
            }
            Ok(HarnessOutcome {
                exit_code: 0,
                token_usage: TokenUsage::default(),
                quota_status: QuotaStatus::Healthy,
                stdout_json: None,
                stdout_text: String::new(),
                captured_files: Vec::new(),
            })
        }
    }

    #[tokio::test]
    async fn a_telemetry_note_reaches_the_runner_but_never_the_flow_log() -> ContractResult<()> {
        let dir = PathBuf::from("/nonexistent/prepared");
        let request = HarnessRequest {
            run_id: RunId::from("run_tee"),
            node_id: NodeId::from("node_tee"),
            iteration: 1,
            harness_id: None,
            command_line: HarnessCommandLine::default(),
            output_globs: Vec::new(),
            workdir: dir.clone(),
            scratch_dir: dir.join("scratch"),
            log_file: dir.join("run.log"),
            inputs: BTreeMap::new(),
            tool_access: None,
        };
        let (live_log, mut flow_log) = mpsc::channel(8);
        let prepared = PreparedRun {
            inner: Arc::new(LineAndNote),
            wired: false,
            request: request.clone(),
            live_log,
            outcome: Mutex::new(None),
        };
        let (runner_tx, mut runner_log) = mpsc::channel(8);
        prepared
            .execute(request, runner_tx, CancellationToken::new())
            .await?;
        let streams = |rx: &mut mpsc::Receiver<RawLogChunk>| {
            std::iter::from_fn(|| rx.try_recv().ok())
                .map(|chunk| chunk.stream)
                .collect::<Vec<_>>()
        };
        assert_eq!(streams(&mut flow_log), [LogStream::Stdout]);
        assert_eq!(
            streams(&mut runner_log),
            [LogStream::Stdout, LogStream::System]
        );
        Ok(())
    }
}
