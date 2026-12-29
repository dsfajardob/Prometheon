use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fmt::Write as _,
    path::{Path, PathBuf},
};

use flow_contracts::{
    AgentId, AgentNotRunnableReason, AgentOverride, AgentProfile, AgentRuntimeConfig,
    AvailableRoutesResponse, Blake3Hash, ComposedPromptBundle, ComposedPromptPart,
    ComposedSystemPrompt, EdgeInteraction, EdgeKind, EffortId, FallbackList, FieldValidationError,
    FlowAgentBindingDef, FlowConfigFile, FlowEngineBackend, FlowGraph, FlowNode, FlowRoleSlot,
    FlowSlotEdge, FlowSlotLoopBack, FlowTemplate, FlowTemplateId, FlowValue, FolderAccessMode,
    HarnessDetection, HarnessId, HarnessModelDef, HarnessOverview, HarnessRegistry, NodeId,
    NodeKind, OutputContract, OutputKind, OverrideLayer, Project, ProjectFlowBinding,
    ProjectSettings, PromptPartOrigin, PromptPartRecord, RagStrategyInfo, SlotReadiness, StepId,
    ValidationError, documents_of_record_paths, ports,
};

use crate::{
    TurnRoundFlowEngine,
    agent_binding::bind_agent_nodes_with_lookup,
    custom_program::is_valid_env_var_name,
    flow_portability::collect_secret_pattern_hits,
    overrides::RunAgentChanges,
    prompt_composer::{InvocationPromptInput, compose_invocation_prompt},
    session_engine::routing::describe_routes,
};

/// Character count threshold above which the Project Core System Instruction
/// editor displays a non-blocking token-budget warning banner.
pub const CORE_INSTRUCTION_WARN_CHARS: usize = 8_000;

/// Default Markdown headings seeded in every new Project's `core_instruction`.
pub const DEFAULT_INSTRUCTION_HEADINGS: [&str; 3] = [
    "## Global rules",
    "## Architecture guidelines",
    "## Working with the folders",
];

/// Supported template placeholder keys for agent `main_prompt` rendering.
pub const SUPPORTED_PROMPT_VARIABLES: [&str; 6] = [
    "brief",
    "requirement",
    "project.name",
    "project.root_path",
    "iteration",
    "max_iterations",
];

/// Result of evaluating a project's Base Flow slot bindings against a template,
/// the available agent roster, and host-detected CLI providers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FlowBindingEvaluation {
    pub validation_errors: Vec<FieldValidationError>,
    pub slot_readiness: Vec<SlotReadiness>,
    pub ready_to_run: bool,
}

// ─── 1. CORE INSTRUCTION & TOKEN HELPERS ────────────────────────────────────

/// Returns `true` when `md` contains no user prose beyond whitespace and the
/// three seeded default Markdown headings (`## Global rules`,
/// `## Architecture guidelines`, `## Working with the folders`).
#[must_use]
pub fn is_effectively_empty_instruction(md: &str) -> bool {
    md.strip_prefix('\u{feff}')
        .unwrap_or(md)
        .lines()
        .map(str::trim)
        .all(|line| line.is_empty() || DEFAULT_INSTRUCTION_HEADINGS.contains(&line))
}

/// Estimates token count using the SPEC-002 heuristic (`chars / 4`).
#[must_use]
pub fn estimate_token_count(text: &str) -> usize {
    text.chars().count() / 4
}

// ─── 2. DETERMINISTIC 4-LAYER SYSTEM PROMPT COMPOSER ────────────────────────

fn compose_system_prompt_inner(
    agent_system_prompt: &str,
    agent_name: Option<&str>,
    project: &Project,
    skills_and_rules: &[(&str, &str)],
    root_override: Option<&Path>,
) -> ComposedSystemPrompt {
    let mut parts = Vec::with_capacity(3 + skills_and_rules.len());

    let trimmed_agent = agent_system_prompt.trim();
    if !trimmed_agent.is_empty() {
        let source = agent_name
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_owned);
        parts.push(ComposedPromptPart {
            origin: PromptPartOrigin::AgentSystem,
            source,
            content: trimmed_agent.to_owned(),
        });
    }

    if !is_effectively_empty_instruction(&project.core_instruction) {
        let project_source =
            (!project.name.trim().is_empty()).then(|| project.name.trim().to_owned());
        parts.push(ComposedPromptPart {
            origin: PromptPartOrigin::ProjectInstruction,
            source: project_source,
            content: project.core_instruction.trim().to_owned(),
        });
    }

    let linked_count = project.linked_folders.len();
    let folders_source = format!(
        "{linked_count} linked folder{}",
        if linked_count == 1 { "" } else { "s" }
    );
    parts.push(ComposedPromptPart {
        origin: PromptPartOrigin::ProjectFolders,
        source: Some(folders_source),
        content: render_project_folders_summary(project, root_override),
    });

    for &(source_label, body) in skills_and_rules {
        let trimmed_body = body.trim();
        if trimmed_body.is_empty() {
            continue;
        }
        let source = (!source_label.trim().is_empty()).then(|| source_label.trim().to_owned());
        parts.push(ComposedPromptPart {
            origin: PromptPartOrigin::SkillsAndRules,
            source,
            content: trimmed_body.to_owned(),
        });
    }

    let rendered = parts
        .iter()
        .map(|part| part.content.as_str())
        .collect::<Vec<_>>()
        .join("\n\n");

    ComposedSystemPrompt { parts, rendered }
}

/// Deterministically assembles a worker's system prompt in exact 4-layer order:
/// 1. `PromptPartOrigin::AgentSystem` — `agent_system_prompt.trim()` (if non-empty)
/// 2. `PromptPartOrigin::ProjectInstruction` — `project.core_instruction.trim()`
///    (only when `!is_effectively_empty_instruction(&project.core_instruction)`)
/// 3. `PromptPartOrigin::ProjectFolders` — deterministic Markdown summary of
///    `root_path`, `asset_output_subdir`, and `linked_folders`.
/// 4. `PromptPartOrigin::SkillsAndRules` — non-empty attached library skills/rules
///    items in order, carrying their `source` label.
#[must_use]
pub fn compose_system_prompt_with_skills(
    agent_system_prompt: &str,
    agent_name: Option<&str>,
    project: &Project,
    skills_and_rules: &[(&str, &str)],
) -> ComposedSystemPrompt {
    compose_system_prompt_inner(
        agent_system_prompt,
        agent_name,
        project,
        skills_and_rules,
        None,
    )
}

/// Appended to the system prompt of every agent whose output is code, so a session leaves
/// nothing in the repository but the work itself (CON-002).
pub const CLEAN_REPO_FOOTER: &str = "## Keep the repository clean\n\
Commit only the work itself: source code, tests, and the project files the task asks you to \
change. Do not create or commit files about yourself or your work, such as agent \
instructions, prompts, plans, task lists, notes, scratch files or progress reports, unless \
the task names that exact file. Keep such notes in your reply instead.";

/// [`compose_system_prompt_with_skills`] for an agent with the given output kind: when it is
/// [`OutputKind::Code`], [`CLEAN_REPO_FOOTER`] is appended as the last part
/// ([`PromptPartOrigin::RuntimeFooter`]).
#[must_use]
pub fn compose_system_prompt_for_output(
    agent_system_prompt: &str,
    agent_name: Option<&str>,
    project: &Project,
    skills_and_rules: &[(&str, &str)],
    output_kind: OutputKind,
) -> ComposedSystemPrompt {
    let mut composed = compose_system_prompt_with_skills(
        agent_system_prompt,
        agent_name,
        project,
        skills_and_rules,
    );
    if output_kind == OutputKind::Code {
        composed.parts.push(ComposedPromptPart {
            origin: PromptPartOrigin::RuntimeFooter,
            source: None,
            content: CLEAN_REPO_FOOTER.to_owned(),
        });
        composed.rendered.push_str("\n\n");
        composed.rendered.push_str(CLEAN_REPO_FOOTER);
    }
    composed
}

/// [`compose_system_prompt_for_output`] followed by `runtime_parts` in order, each its own part
/// and joined to `rendered` after a blank line as the footer is (the question parts of
/// [`crate::question_rules`] go here). With no runtime parts it is exactly
/// [`compose_system_prompt_for_output`], so a caller that gives none gets the bytes it got before.
#[must_use]
pub fn compose_system_prompt_with_runtime_parts(
    agent_system_prompt: &str,
    agent_name: Option<&str>,
    project: &Project,
    skills_and_rules: &[(&str, &str)],
    output_kind: OutputKind,
    runtime_parts: &[ComposedPromptPart],
) -> ComposedSystemPrompt {
    let mut composed = compose_system_prompt_for_output(
        agent_system_prompt,
        agent_name,
        project,
        skills_and_rules,
        output_kind,
    );
    for part in runtime_parts {
        composed.rendered.push_str("\n\n");
        composed.rendered.push_str(&part.content);
        composed.parts.push(part.clone());
    }
    composed
}

/// The owner routes a Cards or Verdict agent is told, one line per folder, so each card or
/// finding it hands in carries a tag that reaches an owner of its folder
/// ([`PromptPartOrigin::RuntimeFooter`]). `None` for other outputs or when there are no routes.
#[must_use]
pub fn owner_routes_part(
    output_kind: OutputKind,
    routes: &[AvailableRoutesResponse],
) -> Option<ComposedPromptPart> {
    match output_kind {
        OutputKind::Cards | OutputKind::Verdict => {}
        OutputKind::Any
        | OutputKind::Text
        | OutputKind::Code
        | OutputKind::Data
        | OutputKind::Asset => return None,
    }
    let mut content = String::from(
        "## Card owners\nTag each card with a route of its folder; a card no route takes is \
         refused.",
    );
    for folder in routes.iter().filter(|f| !f.routes.is_empty()) {
        let name = folder
            .folder_id
            .as_deref()
            .map_or_else(|| "No folder".to_owned(), |id| format!("Folder `{id}`"));
        let _ = write!(content, "\n- {name}: {}", describe_routes(&folder.routes));
    }
    content.contains("\n- ").then(|| ComposedPromptPart {
        origin: PromptPartOrigin::RuntimeFooter,
        source: Some("owner routes".to_owned()),
        content,
    })
}

/// Deterministically assembles a worker's system prompt without attached
/// skills/rules (delegates to [`compose_system_prompt_with_skills`]).
#[must_use]
pub fn compose_system_prompt(agent_system_prompt: &str, project: &Project) -> ComposedSystemPrompt {
    compose_system_prompt_with_skills(agent_system_prompt, None, project, &[])
}

/// Rendered system and main prompt strings paired with their ordered,
/// origin-labeled [`ComposedPromptBundle`] and [`PromptPartRecord`] segments.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComposedInvocationPrompts {
    pub system_prompt: String,
    pub main_prompt: String,
    pub bundle: ComposedPromptBundle,
    pub parts: Vec<PromptPartRecord>,
}

fn non_empty_trimmed(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

fn join_prompt_parts(parts: &[ComposedPromptPart]) -> String {
    parts
        .iter()
        .map(|part| part.content.trim())
        .filter(|content| !content.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// Composes rendered `system_prompt` and `main_prompt` strings together with ordered,
/// origin-labeled [`PromptPartRecord`] segments for invocation persistence and inspection.
///
/// Reuses [`compose_invocation_prompt`] for template, card, plugin, and footer composition,
/// stamps source attribution onto `AgentSystem`, `ProjectInstruction`, `MainTemplate`, and
/// `HandoffBrief`, and inserts an optional `PeerQuestion` main-prompt segment ahead of the
/// runtime footer for `ask_agent` consultations.
#[must_use]
pub fn compose_origin_labeled_prompts(
    input: &InvocationPromptInput<'_>,
    brief_source_agent: Option<&str>,
    peer_question: Option<(&str, &str)>,
) -> ComposedInvocationPrompts {
    let mut bundle = compose_invocation_prompt(input);
    let agent_source = non_empty_trimmed(input.agent_name);
    let project_source = non_empty_trimmed(Some(input.project.name.as_str()));
    let brief_source = non_empty_trimmed(brief_source_agent);

    for part in bundle
        .system_parts
        .iter_mut()
        .chain(bundle.main_parts.iter_mut())
    {
        match part.origin {
            PromptPartOrigin::AgentSystem | PromptPartOrigin::MainTemplate => {
                part.source.clone_from(&agent_source);
            }
            PromptPartOrigin::ProjectInstruction => {
                part.source.clone_from(&project_source);
            }
            PromptPartOrigin::HandoffBrief => {
                part.source.clone_from(&brief_source);
            }
            PromptPartOrigin::ProjectFolders
            | PromptPartOrigin::SkillsAndRules
            | PromptPartOrigin::LibrarySkills
            | PromptPartOrigin::PinnedContext
            | PromptPartOrigin::PluginContext
            | PromptPartOrigin::PluginSkill
            | PromptPartOrigin::CardContext
            | PromptPartOrigin::PeerQuestion
            | PromptPartOrigin::RuntimeFooter
            | PromptPartOrigin::ArtDirection
            | PromptPartOrigin::HandedInput => {}
        }
    }

    if let Some((asking_agent_name, question_text)) = peer_question {
        let trimmed_question = question_text.trim();
        if !trimmed_question.is_empty() {
            let peer_part = ComposedPromptPart {
                origin: PromptPartOrigin::PeerQuestion,
                source: non_empty_trimmed(Some(asking_agent_name)),
                content: trimmed_question.to_owned(),
            };
            let insert_at = bundle
                .main_parts
                .iter()
                .position(|part| part.origin == PromptPartOrigin::RuntimeFooter)
                .unwrap_or(bundle.main_parts.len());
            bundle.main_parts.insert(insert_at, peer_part);
        }
    }

    let system_prompt = join_prompt_parts(&bundle.system_parts);
    let main_prompt = join_prompt_parts(&bundle.main_parts);
    let parts = bundle.to_prompt_part_records();

    ComposedInvocationPrompts {
        system_prompt,
        main_prompt,
        bundle,
        parts,
    }
}

fn render_project_folders_summary(project: &Project, root_override: Option<&Path>) -> String {
    let display_root = root_override.unwrap_or(&project.root_path);
    let mut out = String::new();
    let _ = writeln!(out, "## Project Folders");
    let _ = writeln!(out, "- Root path: `{}`", display_root.display());
    let subdir = project.asset_output_subdir.trim();
    let display_subdir = if subdir.is_empty() { "." } else { subdir };
    let _ = write!(out, "- Asset output subdir: `{display_subdir}`");

    if !project.linked_folders.is_empty() {
        let _ = write!(out, "\n- Linked folders:");
        for folder in &project.linked_folders {
            let folder_path = match root_override {
                Some(placeholder) if folder.path == project.root_path => placeholder,
                Some(_) | None => &folder.path,
            };
            let access_str = match folder.access {
                FolderAccessMode::ReadWrite => "ReadWrite",
                FolderAccessMode::ReadOnly => "ReadOnly",
            };
            let label = folder.label.trim();
            if label.is_empty() {
                let _ = write!(out, "\n  - `{}` [{access_str}]", folder_path.display());
            } else {
                let _ = write!(
                    out,
                    "\n  - **{label}** (`{}`) [{access_str}]",
                    folder_path.display()
                );
            }
            if folder.is_primary_output {
                let _ = write!(out, " [primary output]");
            }
            if folder.access == FolderAccessMode::ReadWrite && folder.is_git_repo == Some(false) {
                let _ = write!(
                    out,
                    " (not a Git repository: work there lands in the folder itself, one run at a time)"
                );
            }
            if let Some(branch) = &folder.git_branch {
                let trimmed_branch = branch.trim();
                if !trimmed_branch.is_empty() {
                    let _ = write!(out, " (git branch: `{trimmed_branch}`)");
                }
            }
            let desc = folder.description.trim();
            if !desc.is_empty() {
                let _ = write!(out, " — {desc}");
            }
        }
    }

    out
}

/// A file the person attached at launch, as an agent's brief names it. `picture` is its
/// workspace CAS address when it is a picture stored there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BriefAttachment {
    pub name: String,
    pub picture: Option<Blake3Hash>,
}

/// The brief with the launch's attached files: an agent whose CLI reads pictures is handed each
/// stored picture as its picture line `![name](cas:<hash>)`, which points at its read-only copy
/// when the node starts (one way for every picture, [`crate::cas_pictures`]); every other file,
/// and every file for an agent that cannot, is named by its file name. No attachment leaves the
/// brief as it is.
#[must_use]
fn brief_with_attachments(brief: &str, files: &[BriefAttachment], reads_images: bool) -> String {
    if files.is_empty() {
        return brief.to_owned();
    }
    let (pictures, named): (Vec<&BriefAttachment>, Vec<&BriefAttachment>) =
        (files.iter()).partition(|f| reads_images && f.picture.is_some());
    let mut out = brief.trim_end().to_owned();
    let mut section = |heading: &str, items: Vec<String>| {
        if items.is_empty() {
            return;
        }
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str(heading);
        for item in items {
            out.push_str("\n- ");
            out.push_str(&item);
        }
    };
    let lines = (pictures.iter())
        .filter_map(|f| {
            Some(crate::cas_pictures::cas_picture_line(
                &f.name,
                f.picture.as_ref()?,
            ))
        })
        .collect();
    section("## Attached pictures (open each file to see it)", lines);
    section(
        "## Attached files",
        named.iter().map(|f| f.name.clone()).collect(),
    );
    out
}

/// Names the launch's attached files in the brief of each agent node in `reads_images` (the
/// planned ones): pictures by their picture line where the value is `true`, every file by its
/// name otherwise. A node with no brief is left alone.
pub fn attach_files_to_briefs(
    flow: &mut FlowGraph,
    files: &[BriefAttachment],
    reads_images: &BTreeMap<NodeId, bool>,
) {
    if files.is_empty() {
        return;
    }
    for node in &mut flow.nodes {
        let (
            NodeKind::Harness {
                static_vars: Some(vars),
                ..
            },
            Some(&reads),
        ) = (&mut node.kind, reads_images.get(&node.id))
        else {
            continue;
        };
        let Some(brief) = vars.get_mut("brief") else {
            continue;
        };
        *brief = brief_with_attachments(brief, files, reads);
    }
}

// ─── 3. PROMPT TEMPLATE RENDERER ────────────────────────────────────────────

/// Pure single-pass `{{var}}` template renderer for agent `main_prompt` strings.
///
/// Substitutes keys found in `vars` (such as `brief`, `requirement`,
/// `project.name`, `project.root_path`, `iteration`, `max_iterations`), leaves
/// unknown placeholders verbatim, and never recursively re-expands substituted
/// values.
#[must_use]
pub fn render_agent_main_prompt(template: &str, vars: &HashMap<&str, String>) -> String {
    render_template_with_lookup(template, |key| vars.get(key).map(String::as_str))
}

/// The variables a node's prompt is rendered with, before the run's own (`iteration`,
/// `workdir`, ...): its static variables, then its text inputs by port, then `brief` and
/// `requirement` from the prompt port when no static variable sets them. The executor and a
/// held breakpoint both use it, so what a person sees is what the CLI gets.
#[must_use]
pub fn node_prompt_variables<'a>(
    static_vars: Option<&'a BTreeMap<String, String>>,
    inputs: &'a BTreeMap<flow_contracts::PortId, FlowValue>,
) -> HashMap<&'a str, String> {
    let mut vars: HashMap<&str, String> = static_vars
        .into_iter()
        .flatten()
        .map(|(key, value)| (key.as_str(), value.clone()))
        .collect();
    for (port_id, value) in inputs {
        match value {
            FlowValue::Text(text) => {
                vars.insert(port_id.as_str(), text.clone());
            }
            // A port handed a Skip puts nothing in the prompt, never its placeholder.
            FlowValue::Skip => {
                vars.entry(port_id.as_str()).or_default();
            }
            FlowValue::Json(_) | FlowValue::Asset(_) | FlowValue::Workspace(_) => {}
        }
    }
    if let Some(FlowValue::Text(prompt)) =
        inputs.get(&flow_contracts::PortId::from(ports::HARNESS_IN_PROMPT))
    {
        vars.entry("brief").or_insert_with(|| prompt.clone());
        vars.entry("requirement").or_insert_with(|| prompt.clone());
    }
    // A slot for what a loop hands back (`handed_back.<port>`, the binder's static variable)
    // shows the port's value under its heading: a text as it is, anything else as compact JSON.
    for key in static_vars.into_iter().flatten().map(|(key, _)| key) {
        let Some(port) = key.strip_prefix(HANDED_BACK_SLOT) else {
            continue;
        };
        let shown = match inputs.get(&flow_contracts::PortId::from(port)) {
            Some(FlowValue::Text(text)) => text.trim().to_owned(),
            Some(FlowValue::Json(value)) => value.to_string(),
            Some(FlowValue::Asset(_) | FlowValue::Workspace(_) | FlowValue::Skip) | None => {
                String::new()
            }
        };
        if !shown.is_empty() {
            vars.insert(key.as_str(), format!("\n\n{HANDED_BACK_HEADING}\n{shown}"));
        }
    }
    vars
}

/// The template key prefix of the slot the binder gives an input port a loop hands a value
/// back on ([`crate::agent_binding::with_handed_back_slots`]).
pub(crate) const HANDED_BACK_SLOT: &str = "handed_back.";
/// The heading a handed-back value is shown under.
pub const HANDED_BACK_HEADING: &str = "## What the check of the last round found";

/// A node's prompt from its template, without the line breaks an empty value leaves at its
/// ends (indents and spaces stay); an empty render falls back to the prompt input. A slot for
/// what a loop hands back shows nothing before round 2: in round 1 its port holds the value
/// the loop started with, not a check's answer.
#[must_use]
pub fn render_node_prompt(template: &str, vars: &HashMap<&str, String>) -> String {
    let first_round = (vars.get("iteration")).is_none_or(|i| i.parse::<u32>().unwrap_or(0) <= 1);
    let rendered = render_template_with_lookup(template, |key| {
        if first_round && key.starts_with(HANDED_BACK_SLOT) {
            Some("")
        } else {
            vars.get(key).map(String::as_str)
        }
    });
    let trimmed = rendered.trim_matches(['\r', '\n']);
    if trimmed.is_empty()
        && let Some(prompt) = vars.get(ports::HARNESS_IN_PROMPT)
    {
        return prompt.clone();
    }
    trimmed.to_owned()
}

pub(crate) fn render_template_with_lookup<'a>(
    template: &str,
    mut lookup: impl FnMut(&str) -> Option<&'a str>,
) -> String {
    let mut output = String::with_capacity(template.len());
    let mut pos = 0;

    while let Some(tail) = template.get(pos..) {
        let Some(open_rel) = tail.find("{{") else {
            output.push_str(tail);
            break;
        };

        let open = pos + open_rel;
        if let Some(prefix) = template.get(pos..open) {
            output.push_str(prefix);
        }

        if template
            .get(open..)
            .is_some_and(|rest| rest.starts_with("{{{"))
        {
            output.push('{');
            pos = open + 1;
            continue;
        }

        let after_open = open + 2;
        let Some(close_rel) = template.get(after_open..).and_then(|rest| rest.find("}}")) else {
            if let Some(rest) = template.get(open..) {
                output.push_str(rest);
            }
            break;
        };

        let close = after_open + close_rel;
        if let Some(inner) = template.get(after_open..close) {
            if let Some(nested_open_rel) = inner.find("{{") {
                let nested_open = after_open + nested_open_rel;
                if let Some(literal) = template.get(open..nested_open) {
                    output.push_str(literal);
                }
                pos = nested_open;
                continue;
            }

            let key = inner.trim();
            if !key.is_empty()
                && let Some(value) = lookup(key)
            {
                output.push_str(value);
            } else if let Some(raw_placeholder) = template.get(open..close + 2) {
                output.push_str(raw_placeholder);
            }
        }

        pos = close + 2;
    }

    output
}

// ─── 4. SAFE RELATIVE PATH VALIDATOR ────────────────────────────────────────

pub use flow_contracts::is_safe_relative_path;

/// Validates a project's `asset_output_subdir`, accepting `"."` or any safe
/// relative path (returned trimmed).
pub fn validate_asset_output_subdir(raw: &str) -> Result<String, FieldValidationError> {
    let trimmed = raw.trim();
    if trimmed == "." {
        return Ok(".".to_owned());
    }
    if is_safe_relative_path(trimmed) {
        return Ok(trimmed.to_owned());
    }
    Err(FieldValidationError {
        field: "asset_output_subdir".to_owned(),
        code: "invalid_relative_path".to_owned(),
        message: "Asset output subdirectory must be '.' or a safe relative path without '..' or absolute prefixes".to_owned(),
    })
}

// ─── 5. AGENT PROFILE FIELD VALIDATOR ───────────────────────────────────────

fn provider_not_installed_message(
    agent_name: Option<&str>,
    provider: &HarnessId,
    harnesses: &[HarnessOverview],
) -> String {
    let (display_name, binary_name) = harnesses
        .iter()
        .find(|h| h.descriptor.harness_id == *provider)
        .map_or((provider.as_str(), provider.as_str()), |h| {
            (
                h.descriptor.display_name.as_str(),
                h.descriptor.binary_name.as_str(),
            )
        });
    match agent_name {
        Some(name) => format!(
            "Agent '{name}' requires CLI provider '{display_name}' ({binary_name}) which is not installed"
        ),
        None => {
            format!("CLI provider '{display_name}' ({binary_name}) is not installed on this host")
        }
    }
}

fn field_err(
    field: impl Into<String>,
    code: &str,
    message: impl Into<String>,
) -> FieldValidationError {
    FieldValidationError {
        field: field.into(),
        code: code.to_owned(),
        message: message.into(),
    }
}

/// Pure field-level validator for creating or updating an [`AgentProfile`].
///
/// Collects all validation failures deterministically in a single pass.
#[must_use]
pub fn validate_agent_profile_fields(
    name: &str,
    role: &str,
    runtime: &AgentRuntimeConfig,
    output_contract: &OutputContract,
    harnesses: &[HarnessOverview],
) -> Vec<FieldValidationError> {
    let mut errors = Vec::new();

    if name.trim().is_empty() {
        errors.push(field_err("name", "required", "Agent name is required"));
    }

    if role.trim().is_empty() {
        errors.push(field_err("role", "required", "Agent role is required"));
    }

    match runtime {
        AgentRuntimeConfig::CliHarness {
            provider,
            model,
            effort,
            system_prompt: _,
            main_prompt: _,
            tools,
            asset_worker,
        } => {
            let matched = harnesses
                .iter()
                .find(|h| h.descriptor.harness_id == *provider);
            if let Some(config) = asset_worker {
                errors.extend(crate::asset_worker::validate_asset_worker(
                    config,
                    tools,
                    output_contract,
                    matched.map(|h| &h.descriptor.capabilities),
                ));
            }
            match matched {
                None => {
                    let known: Vec<&str> = harnesses
                        .iter()
                        .map(|h| h.descriptor.harness_id.as_str())
                        .collect();
                    errors.push(field_err(
                        "runtime.provider",
                        "unknown_harness",
                        format!(
                            "Unknown CLI harness '{}' (known harnesses: {})",
                            provider,
                            known.join(", ")
                        ),
                    ));
                }
                Some(h) if !h.detection.installed => {
                    errors.push(field_err(
                        "runtime.provider",
                        "provider_not_installed",
                        provider_not_installed_message(None, provider, harnesses),
                    ));
                }
                Some(_) => {}
            }

            let trimmed_model = model.trim();
            if trimmed_model.is_empty() {
                errors.push(field_err("runtime.model", "required", "Model is required"));
            } else {
                let catalog_models: &[HarnessModelDef] =
                    matched.map_or(&[], |h| h.descriptor.models.as_slice());

                if let Some(catalog_model) = catalog_models.iter().find(|m| m.id == trimmed_model)
                    && let Some(requested_effort) = effort
                {
                    if catalog_model.efforts.is_empty() {
                        errors.push(field_err(
                            "runtime.effort",
                            "unsupported_effort",
                            format!(
                                "Model '{}' does not support effort level selection",
                                catalog_model.id
                            ),
                        ));
                    } else if !catalog_model.efforts.contains(requested_effort) {
                        let accepted: Vec<&str> =
                            catalog_model.efforts.iter().map(EffortId::as_str).collect();
                        errors.push(field_err(
                            "runtime.effort",
                            "unsupported_effort",
                            format!(
                                "Effort level '{requested_effort}' is not supported by model '{}' (accepted efforts: {})",
                                catalog_model.id,
                                accepted.join(", ")
                            ),
                        ));
                    }
                }
            }
        }
        AgentRuntimeConfig::CustomProgram {
            source_path,
            approved_hash,
            enabled,
            declared_env_names,
            ..
        } => {
            if source_path.as_os_str().is_empty() {
                errors.push(field_err(
                    "runtime.source_path",
                    "required",
                    "Custom program source_path is required",
                ));
            }
            if *enabled
                && approved_hash
                    .as_deref()
                    .is_none_or(|hash| hash.trim().is_empty())
            {
                errors.push(field_err(
                    "runtime.approved_hash",
                    "missing_approved_hash",
                    "Enabled custom program requires a non-empty approved_hash",
                ));
            }
            if let Some(names) = declared_env_names {
                for name in names {
                    if !is_valid_env_var_name(name) {
                        errors.push(field_err(
                            "runtime.declared_env_names",
                            "invalid_env_name",
                            format!(
                                "Environment variable name '{name}' must be a bare ASCII identifier without '='"
                            ),
                        ));
                    }
                }
            }
        }
    }

    match output_contract {
        OutputContract::Text { expected_files } => {
            for path in expected_files {
                if !is_safe_relative_path(path) {
                    errors.push(field_err(
                        "output_contract.expected_files",
                        "invalid_relative_path",
                        format!(
                            "Expected file '{path}' must be a safe relative path without '..' or absolute prefixes"
                        ),
                    ));
                }
            }
        }
        OutputContract::Asset { accepted_mimes } => {
            for mime in accepted_mimes {
                if mime.trim().is_empty() {
                    errors.push(field_err(
                        "output_contract.accepted_mimes",
                        "invalid_mime",
                        "Accepted MIME types must not be empty",
                    ));
                }
            }
        }
        OutputContract::Any
        | OutputContract::Code { .. }
        | OutputContract::Data { .. }
        | OutputContract::Verdict
        | OutputContract::Cards { .. } => {}
    }

    errors.extend(crate::agent_profile_rules::validate_output_contract(
        output_contract,
    ));

    errors
}

// ─── 6. BASE FLOW BINDING VALIDATOR & PREFLIGHT READINESS ───────────────────

/// Evaluates `slot_assignments` for a [`FlowTemplate`], producing both save-time
/// `validation_errors` and per-slot runtime preflight `slot_readiness`.
///
/// When `strict_provider_installed` is `true` (e.g., on `PUT` binding updates),
/// assigning an agent whose CLI provider is missing also pushes a
/// `provider_not_installed` entry into `validation_errors` (causing `422`).
/// When `false` (e.g., on `GET` workspace readiness checks), missing CLIs only
/// mark the slot invalid in `slot_readiness` so existing configurations remain
/// inspectable with an amber `"CLI Missing"` warning.
#[must_use]
pub fn evaluate_flow_binding(
    template: &FlowTemplate,
    slot_assignments: &HashMap<String, AgentId>,
    agents: &HashMap<AgentId, AgentProfile>,
    harnesses: &[HarnessOverview],
    strict_provider_installed: bool,
) -> FlowBindingEvaluation {
    let mut validation_errors = Vec::new();
    let known_slots: BTreeSet<&str> = template
        .role_slots
        .iter()
        .map(|slot| slot.slot_key.as_str())
        .collect();

    let mut unknown_keys: Vec<&str> = slot_assignments
        .keys()
        .map(String::as_str)
        .filter(|key| !known_slots.contains(key))
        .collect();
    unknown_keys.sort_unstable();

    for key in unknown_keys {
        validation_errors.push(field_err(
            format!("slot_assignments.{key}"),
            "unknown_slot",
            format!(
                "Slot '{key}' does not exist in flow template '{}'",
                template.id
            ),
        ));
    }

    let mut slot_readiness = Vec::with_capacity(template.role_slots.len());

    for slot in &template.role_slots {
        let field = format!("slot_assignments.{}", slot.slot_key);
        let Some(agent_id) = slot_assignments.get(&slot.slot_key) else {
            let issues = if slot.required {
                vec![field_err(
                    field,
                    "unassigned_slot",
                    format!("Required role slot '{}' has no assigned agent", slot.label),
                )]
            } else {
                Vec::new()
            };
            slot_readiness.push(SlotReadiness {
                slot_key: slot.slot_key.clone(),
                agent_id: None,
                valid: !slot.required,
                issues,
            });
            continue;
        };

        let mut issues = Vec::new();
        let Some(agent) = agents.get(agent_id) else {
            let err = field_err(
                field,
                "agent_not_found",
                format!("Assigned agent '{agent_id}' does not exist"),
            );
            validation_errors.push(err.clone());
            issues.push(err);
            slot_readiness.push(SlotReadiness {
                slot_key: slot.slot_key.clone(),
                agent_id: Some(agent_id.clone()),
                valid: false,
                issues,
            });
            continue;
        };

        if let Some(required_kind) = slot.required_output {
            let actual_kind = agent.output_contract.kind();
            if actual_kind != required_kind && actual_kind != OutputKind::Any {
                let err = field_err(
                    field.clone(),
                    "incompatible_output_contract",
                    format!(
                        "Slot '{}' requires output kind '{required_kind:?}', but agent '{}' outputs '{actual_kind:?}'",
                        slot.slot_key, agent.name
                    ),
                );
                validation_errors.push(err.clone());
                issues.push(err);
            }
        }

        match &agent.runtime {
            AgentRuntimeConfig::CliHarness { provider, .. } => {
                let matched = harnesses
                    .iter()
                    .find(|h| h.descriptor.harness_id == *provider);
                if matched.is_none_or(|h| !h.detection.installed) {
                    let err = field_err(
                        field,
                        "provider_not_installed",
                        provider_not_installed_message(Some(&agent.name), provider, harnesses),
                    );
                    if strict_provider_installed {
                        validation_errors.push(err.clone());
                    }
                    issues.push(err);
                }
            }
            AgentRuntimeConfig::CustomProgram {
                enabled,
                approved_hash,
                ..
            } => {
                let has_approved_hash = approved_hash
                    .as_deref()
                    .is_some_and(|hash| !hash.trim().is_empty());
                if !*enabled || !has_approved_hash {
                    let err = field_err(
                        field,
                        "custom_program_not_enabled",
                        format!(
                            "Custom program agent '{}' must be enabled and approved before running",
                            agent.name
                        ),
                    );
                    validation_errors.push(err.clone());
                    issues.push(err);
                }
            }
        }

        let valid = issues.is_empty();
        slot_readiness.push(SlotReadiness {
            slot_key: slot.slot_key.clone(),
            agent_id: Some(agent_id.clone()),
            valid,
            issues,
        });
    }

    let ready_to_run = slot_readiness.iter().all(|slot| slot.valid);

    FlowBindingEvaluation {
        validation_errors,
        slot_readiness,
        ready_to_run,
    }
}

/// Projects a declarative [`FlowConfigFile`] into a [`FlowTemplate`] view whose role slots,
/// forward handoff edges, and loop-backs derive strictly from the definition.
#[must_use]
pub fn flow_template_from_config<'a>(
    config: &'a FlowConfigFile,
    agents: &HashMap<AgentId, AgentProfile>,
) -> FlowTemplate {
    let turn_meta: HashMap<&str, (&str, &str, Option<OutputKind>)> = config
        .turns
        .iter()
        .map(|turn| {
            (
                turn.id.as_str(),
                (
                    turn.title.as_str(),
                    turn.description.as_str(),
                    turn.output_kind,
                ),
            )
        })
        .collect();
    let loop_members: HashSet<&str> = config
        .loops
        .iter()
        .flat_map(|lp| lp.member_node_ids.iter().map(NodeId::as_str))
        .collect();
    let agent_ids: HashSet<&str> = config
        .agents
        .iter()
        .map(|agent| agent.node_id.as_str())
        .collect();

    let role_slots: Vec<FlowRoleSlot> = config
        .agents
        .iter()
        .map(|agent| {
            let profile = agent.agent_id.as_ref().and_then(|id| agents.get(id));
            let label = if !agent.label.trim().is_empty() {
                agent.label.clone()
            } else if let Some(found) = profile {
                found.name.clone()
            } else {
                agent.node_id.as_str().to_owned()
            };
            let turn_entry = agent
                .turn_id
                .as_ref()
                .and_then(|tid| turn_meta.get(tid.as_str()).copied());
            let turn_title = turn_entry.map(|(title, _, _)| title.to_owned());
            let description = turn_entry
                .map(|(_, desc, _)| desc.trim())
                .filter(|desc| !desc.is_empty())
                .map_or_else(|| label.clone(), str::to_owned);
            let required_output = agent
                .output_kind
                .or_else(|| turn_entry.and_then(|(_, _, kind)| kind))
                .filter(|kind| *kind != OutputKind::Any);
            let in_loop =
                agent.parent_loop_id.is_some() || loop_members.contains(agent.node_id.as_str());

            FlowRoleSlot {
                slot_key: agent.node_id.as_str().to_owned(),
                label,
                description,
                required_output,
                // A node that is off in the flow file is shown but needs no agent.
                required: agent.enabled != Some(false),
                turn_title,
                is_loop_member: if in_loop { Some(true) } else { None },
            }
        })
        .collect();

    let loop_ids: HashSet<&str> = config.loops.iter().map(|lp| lp.node_id.as_str()).collect();
    let mut slot_edges: Vec<FlowSlotEdge> = Vec::new();
    let mut seen_edges: HashSet<(&str, &str)> = HashSet::new();
    let mut push_slot_edge = |from: &'a str, to: &'a str| {
        if from != to && seen_edges.insert((from, to)) {
            slot_edges.push(FlowSlotEdge {
                from_slot_key: from.to_owned(),
                to_slot_key: to.to_owned(),
            });
        }
    };

    for conn in &config.connections {
        if conn.kind != EdgeKind::Forward || conn.interaction != EdgeInteraction::OutputHandoff {
            continue;
        }
        let from = conn.from_node.as_str();
        let to = conn.to_node.as_str();
        if agent_ids.contains(from) && agent_ids.contains(to) {
            push_slot_edge(from, to);
        } else if agent_ids.contains(from) && loop_ids.contains(to) {
            for c in &config.connections {
                if c.kind == EdgeKind::Forward
                    && c.from_node.as_str() == to
                    && c.from_port.as_str() == ports::LOOP_CONTINUE
                    && agent_ids.contains(c.to_node.as_str())
                {
                    push_slot_edge(from, c.to_node.as_str());
                }
            }
        } else if loop_ids.contains(from)
            && conn.from_port.as_str() == ports::LOOP_EXIT
            && agent_ids.contains(to)
        {
            for c in &config.connections {
                if c.kind == EdgeKind::LoopBack
                    && c.to_node.as_str() == from
                    && agent_ids.contains(c.from_node.as_str())
                {
                    push_slot_edge(c.from_node.as_str(), to);
                }
            }
        }
    }

    let loop_backs: Vec<FlowSlotLoopBack> = config
        .loops
        .iter()
        .filter_map(|lp| {
            let members: Vec<&str> = lp
                .member_node_ids
                .iter()
                .map(NodeId::as_str)
                .filter(|id| agent_ids.contains(id))
                .collect();
            let first = *members.first()?;
            let last = *members.last()?;
            Some(FlowSlotLoopBack {
                from_slot_key: last.to_owned(),
                to_slot_key: first.to_owned(),
                label: lp.label.clone(),
            })
        })
        .collect();

    FlowTemplate {
        id: FlowTemplateId::new(config.flow_id.as_str()),
        name: config.name.clone(),
        summary: config.description.clone(),
        role_slots,
        slot_edges: Some(slot_edges),
        loop_backs: if loop_backs.is_empty() {
            None
        } else {
            Some(loop_backs)
        },
    }
}

fn compose_run_project_system_prompt(project: &Project) -> String {
    compose_system_prompt_inner(
        "",
        None,
        project,
        &[],
        Some(Path::new("{{project.root_path}}")),
    )
    .rendered
}

/// Puts on each agent node of `graph` the agent its project's binding for `graph`'s flow (the
/// one of `bindings` whose template id is the graph's id) assigns to it, and returns that
/// binding. The node keeps its own overrides. A run start and every estimate of the cards a run
/// will work apply it, so both name the agent that really starts.
pub fn apply_slot_assignments<'a>(
    graph: &mut FlowGraph,
    bindings: &'a [ProjectFlowBinding],
) -> Option<&'a ProjectFlowBinding> {
    let binding = (bindings.iter()).find(|b| b.flow_template_id.as_str() == graph.id.as_str())?;
    for node in &mut graph.nodes {
        if let NodeKind::Agent { agent_id, .. } = &mut node.kind
            && let Some(assigned_id) = binding.slot_assignments.get(node.id.as_str())
        {
            *agent_id = Some(assigned_id.clone());
        }
    }
    Some(binding)
}

struct BindGraphEnv<'a, F> {
    workspace_root: &'a Path,
    project: Option<&'a Project>,
    binding: Option<&'a ProjectFlowBinding>,
    agent_lookup: F,
    binaries: &'a BTreeMap<HarnessId, PathBuf>,
    registry: &'a dyn HarnessRegistry,
    brief: Option<&'a str>,
    changes: RunAgentChanges<'a>,
}

fn bind_flow_graph_with_lookup<'a, F>(
    mut graph: FlowGraph,
    env: BindGraphEnv<'a, F>,
) -> Result<FlowGraph, Vec<ValidationError>>
where
    F: Fn(&AgentId) -> Option<&'a AgentProfile>,
{
    if let Some(b) = env.binding {
        for node in &mut graph.nodes {
            let NodeKind::Agent {
                agent_id,
                output_globs,
                ..
            } = &mut node.kind
            else {
                continue;
            };
            if let Some(assigned_id) = b.slot_assignments.get(node.id.as_str()) {
                *agent_id = Some(assigned_id.clone());
            }
            if let Some(profile) = agent_id.as_ref().and_then(&env.agent_lookup) {
                if b.slot_assignments.contains_key(node.id.as_str()) {
                    node.label.clone_from(&profile.name);
                }
                if output_globs.is_empty()
                    && let OutputContract::Text { expected_files } = &profile.output_contract
                {
                    *output_globs = expected_files
                        .iter()
                        .map(|s| s.trim())
                        .filter(|s| is_safe_relative_path(s))
                        .map(str::to_owned)
                        .collect();
                }
            }
        }
    }

    let mut static_vars = BTreeMap::new();
    if let Some(proj) = env.project {
        static_vars.insert("project.name".to_owned(), proj.name.clone());
    } else if let Some(name) = env
        .workspace_root
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|n| !n.is_empty())
    {
        static_vars.insert("project.name".to_owned(), name.to_owned());
    }

    let resolved_brief = if let Some(explicit) = env.brief {
        Some(explicit)
    } else {
        let mut text_inputs = graph.nodes.iter().filter_map(|node| {
            if let NodeKind::Input {
                value: FlowValue::Text(text),
            } = &node.kind
            {
                Some(text.as_str())
            } else {
                None
            }
        });
        match (text_inputs.next(), text_inputs.next()) {
            (Some(single), None) => Some(single),
            _ => None,
        }
    };
    if let Some(b) = resolved_brief {
        static_vars.insert("brief".to_owned(), b.to_owned());
        static_vars.insert("requirement".to_owned(), b.to_owned());
    }

    let project_sys = env.project.map(compose_run_project_system_prompt);
    bind_agent_nodes_with_lookup(
        &graph,
        env.agent_lookup,
        env.registry,
        env.binaries,
        project_sys.as_deref(),
        &static_vars,
        env.changes,
    )
}

/// Shared pure binder applying optional project slot assignments, project system prompt (naming the
/// node's runtime working directory rather than the user's checkout), static variables, and cached
/// CLI provider binaries to an authored [`FlowGraph`] in one [`bind_agent_nodes_under`] pass, each
/// agent under the run's project and session `changes`.
#[allow(clippy::too_many_arguments)]
pub fn bind_flow_graph(
    graph: FlowGraph,
    workspace_root: &Path,
    project: Option<&Project>,
    binding: Option<&ProjectFlowBinding>,
    agents: &BTreeMap<AgentId, AgentProfile>,
    detections: &[HarnessDetection],
    registry: &dyn HarnessRegistry,
    brief: Option<&str>,
    changes: RunAgentChanges<'_>,
) -> Result<FlowGraph, Vec<ValidationError>> {
    let binaries = crate::agent_binding::detected_binaries(detections);
    bind_flow_graph_with_lookup(
        graph,
        BindGraphEnv {
            workspace_root,
            project,
            binding,
            agent_lookup: |id: &AgentId| agents.get(id),
            binaries: &binaries,
            registry,
            brief,
            changes,
        },
    )
}

/// Pure binder rewriting a [`FlowConfigFile`] with a project's assigned slot agents, composed
/// 3-layer system prompts, brief text, and workspace root, then delegating agent CLI invocation
/// binding to [`bind_flow_graph`] while preserving agent-to-agent handoff edges.
#[allow(clippy::too_many_arguments)]
pub fn bind_flow_config(
    config: &FlowConfigFile,
    binding: &ProjectFlowBinding,
    agents: &HashMap<AgentId, AgentProfile>,
    harnesses: &[HarnessOverview],
    registry: &dyn HarnessRegistry,
    project: &Project,
    brief: &str,
    changes: RunAgentChanges<'_>,
) -> Result<FlowGraph, Vec<FieldValidationError>> {
    let template = flow_template_from_config(config, agents);
    let evaluation = evaluate_flow_binding(
        &template,
        &binding.slot_assignments,
        agents,
        harnesses,
        true,
    );
    if !evaluation.ready_to_run {
        let mut fields = evaluation.validation_errors;
        for slot in evaluation.slot_readiness {
            for issue in slot.issues {
                if !fields.contains(&issue) {
                    fields.push(issue);
                }
            }
        }
        return Err(fields);
    }

    let mut staged = config.clone();
    let project_has_git = project.linked_folders.iter().any(|folder| {
        (folder.is_primary_output || folder.path == project.root_path)
            && folder.git_branch.is_some()
    });
    let mut skipped_ws_inputs: HashSet<NodeId> = HashSet::new();
    for input in &mut staged.inputs {
        match &mut input.value {
            FlowValue::Text(text) => {
                brief.clone_into(text);
            }
            FlowValue::Workspace(snap) => {
                if project_has_git {
                    snap.repo_root.clone_from(&project.root_path);
                } else {
                    input.value = FlowValue::Skip;
                    skipped_ws_inputs.insert(input.node_id.clone());
                }
            }
            FlowValue::Asset(_) | FlowValue::Json(_) | FlowValue::Skip => {}
        }
    }
    if !skipped_ws_inputs.is_empty() {
        staged.connections.retain(|conn| {
            !(skipped_ws_inputs.contains(&conn.from_node)
                && conn.to_port.as_str() == ports::HARNESS_IN_WORKSPACE)
        });
    }

    let authored = TurnRoundFlowEngine
        .compile_config_to_graph(&staged)
        .map_err(|err| {
            vec![FieldValidationError {
                field: "flow".to_owned(),
                code: "invalid_flow_config".to_owned(),
                message: err.to_string(),
            }]
        })?;

    let binaries: BTreeMap<HarnessId, PathBuf> = harnesses
        .iter()
        .filter_map(|h| {
            let path = h
                .detection
                .resolved_path
                .as_ref()
                .filter(|p| h.detection.installed && p.is_absolute())?;
            Some((h.detection.harness_id.clone(), path.clone()))
        })
        .collect();
    bind_flow_graph_with_lookup(
        authored,
        BindGraphEnv {
            workspace_root: &project.root_path,
            project: Some(project),
            binding: Some(binding),
            agent_lookup: |id: &AgentId| agents.get(id),
            binaries: &binaries,
            registry,
            brief: Some(brief),
            changes,
        },
    )
    .map_err(|errs| {
        errs.into_iter()
            .map(|err| match err {
                ValidationError::AgentNotChosen { node_id } => FieldValidationError {
                    field: format!("slot_assignments.{node_id}"),
                    code: "unassigned_slot".to_owned(),
                    message: format!("Required role slot '{node_id}' has no assigned agent"),
                },
                ValidationError::UnknownAgent { node_id, agent_id } => FieldValidationError {
                    field: format!("slot_assignments.{node_id}"),
                    code: "agent_not_found".to_owned(),
                    message: format!("Assigned agent '{agent_id}' does not exist"),
                },
                ValidationError::AgentNotRunnable {
                    node_id,
                    agent_id,
                    reason,
                } => {
                    let (code, message) = match reason {
                        AgentNotRunnableReason::UnknownHarness { harness_id } => (
                            "unknown_harness",
                            format!(
                                "Agent '{agent_id}' references unknown CLI harness '{harness_id}'"
                            ),
                        ),
                        AgentNotRunnableReason::HarnessNotInstalled { harness_id } => {
                            let subject = agents
                                .get(&agent_id)
                                .map_or(agent_id.as_str(), |agent| agent.name.as_str());
                            (
                                "provider_not_installed",
                                provider_not_installed_message(
                                    Some(subject),
                                    &harness_id,
                                    harnesses,
                                ),
                            )
                        }
                        AgentNotRunnableReason::CustomProgram => (
                            "unsupported_runtime_kind",
                            "CustomProgram execution arrives in SPEC-003".to_owned(),
                        ),
                    };
                    FieldValidationError {
                        field: format!("slot_assignments.{node_id}"),
                        code: code.to_owned(),
                        message,
                    }
                }
                ValidationError::DuplicateNodeId { .. }
                | ValidationError::DuplicateEdgeId { .. }
                | ValidationError::MissingNode { .. }
                | ValidationError::MissingPort { .. }
                | ValidationError::IncompatiblePortTypes { .. }
                | ValidationError::InvalidLoopBackTarget { .. }
                | ValidationError::InvalidEndConnection { .. }
                | ValidationError::UnguardedCycle { .. }
                | ValidationError::RawCommandNode { .. }
                | ValidationError::InvalidOutputGlob { .. }
                | ValidationError::InvalidStopsYolo { .. } => FieldValidationError {
                    field: "flow".to_owned(),
                    code: "validation_failed".to_owned(),
                    message: format!("{err:?}"),
                },
            })
            .collect::<Vec<_>>()
    })
}

// ─── 7. PROJECT SETTINGS, CODE FLOW DETECTION & RAG STRATEGIES ──────────────

const MAX_PROJECT_NOTE_LIMIT: u32 = 100_000;

fn push_secret_hit_error(field: &str, value: &str, errors: &mut Vec<FieldValidationError>) {
    let hits = collect_secret_pattern_hits(value);
    if !hits.is_empty() {
        errors.push(field_err(
            field,
            "forbidden_secret",
            format!(
                "Field must not contain credentials or secret patterns ({})",
                hits.join(", ")
            ),
        ));
    }
}

/// Pure validator for [`ProjectSettings`], enforcing safe relative `documents_folder` paths,
/// bounded `note_limit` values, bare POSIX `env_names`, and zero-credential secret checks.
pub fn validate_project_settings(
    settings: &ProjectSettings,
) -> Result<(), Vec<FieldValidationError>> {
    let mut errors = Vec::new();

    if let Some(folder) = &settings.documents_folder {
        if !is_safe_relative_path(folder) {
            errors.push(field_err(
                "documents_folder",
                "invalid_relative_path",
                "Documents folder must be a safe relative path without '..' or absolute prefixes",
            ));
        }
        push_secret_hit_error("documents_folder", folder, &mut errors);
    }

    if let Some(limit) = settings.note_limit
        && (limit == 0 || limit > MAX_PROJECT_NOTE_LIMIT)
    {
        errors.push(field_err(
            "note_limit",
            "invalid_note_limit",
            format!("Note limit must be between 1 and {MAX_PROJECT_NOTE_LIMIT}"),
        ));
    }

    if let Some(env_names) = &settings.env_names {
        for (idx, name) in env_names.iter().enumerate() {
            let field = format!("env_names[{idx}]");
            if !is_valid_env_var_name(name) {
                errors.push(field_err(
                    field.as_str(),
                    "invalid_env_name",
                    format!(
                        "Environment variable name '{name}' must be a bare ASCII identifier without '=' or whitespace"
                    ),
                ));
            }
            push_secret_hit_error(&field, name, &mut errors);
        }
    }

    if let Some(git_name) = &settings.git_name {
        push_secret_hit_error("git_name", git_name, &mut errors);
    }
    if let Some(git_email) = &settings.git_email {
        push_secret_hit_error("git_email", git_email, &mut errors);
    }
    if let Some(patterns) = &settings.clean_code_patterns {
        for (idx, pattern) in patterns.iter().enumerate() {
            push_secret_hit_error(&format!("clean_code_patterns[{idx}]"), pattern, &mut errors);
        }
    }

    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

fn is_flow_node_disabled(node: &FlowNode, disabled_nodes: &BTreeSet<NodeId>) -> bool {
    let ui = node.ui_meta.as_ref();
    let override_disabled = matches!(
        &node.kind,
        NodeKind::Agent {
            overrides: Some(ov),
            ..
        } if ov.enabled == Some(false)
    );
    disabled_nodes.contains(&node.id)
        || ui.is_some_and(|m| {
            m.enabled == Some(false)
                || m.override_patch
                    .as_ref()
                    .is_some_and(|o| o.enabled == Some(false))
        })
        || override_disabled
}

/// Purely determines whether `graph` declares or actively produces [`OutputKind::Code`]
/// via declarative step metadata, active `Agent` nodes/profiles, or active `Code` nodes.
#[must_use]
pub fn flow_outputs_code(
    graph: &FlowGraph,
    agents: &BTreeMap<AgentId, AgentProfile>,
    disabled_nodes: &BTreeSet<NodeId>,
) -> bool {
    if graph.ui_meta.as_ref().is_some_and(|meta| {
        meta.turns
            .iter()
            .any(|turn| turn.output_kind == Some(OutputKind::Code))
    }) {
        return true;
    }

    graph
        .nodes
        .iter()
        .filter(|node| !is_flow_node_disabled(node, disabled_nodes))
        .any(|node| match &node.kind {
            NodeKind::Agent {
                agent_id,
                required_output,
                ..
            } => {
                *required_output == Some(OutputKind::Code)
                    || node
                        .ui_meta
                        .as_ref()
                        .and_then(|meta| meta.turn_tasks.as_ref())
                        .is_some_and(|tasks| {
                            tasks
                                .iter()
                                .any(|task| task.output_kind == Some(OutputKind::Code))
                        })
                    || agent_id
                        .as_ref()
                        .and_then(|id| agents.get(id))
                        .is_some_and(|profile| {
                            matches!(profile.output_contract, OutputContract::Code { .. })
                        })
            }
            NodeKind::Code {
                output_kind,
                writes_code,
                ..
            } => *output_kind == OutputKind::Code || *writes_code,
            NodeKind::SubFlow { output_kind, .. } => *output_kind == OutputKind::Code,
            NodeKind::Start {}
            | NodeKind::End {}
            | NodeKind::Input { .. }
            | NodeKind::Harness { .. }
            | NodeKind::LoopController { .. }
            | NodeKind::Router { .. } => false,
        })
}

/// The documents of record a step's own agents declare now (`OutputContract::Text` files),
/// which a passing step check may lock. `agents` are the known agents; one not found declares
/// none.
#[must_use]
pub fn step_documents_of_record(
    bindings: &[FlowAgentBindingDef],
    step_id: &StepId,
    agents: &[AgentProfile],
) -> Vec<String> {
    documents_of_record_paths(
        bindings
            .iter()
            .filter(|binding| binding.turn_id.as_ref() == Some(step_id))
            .filter_map(|binding| binding.agent_id.as_ref())
            .filter_map(|id| agents.iter().find(|agent| &agent.id == id))
            .map(|agent| &agent.output_contract),
    )
}

/// Validates whether a session may run without scoped project folders.
/// Folderless sessions are permitted only when the flow does not produce code.
pub fn validate_folderless_session(
    has_scoped_folders: bool,
    flow_returns_code: bool,
) -> Result<(), String> {
    if !has_scoped_folders && flow_returns_code {
        return Err(
            "Flows that produce code require at least one scoped project folder".to_owned(),
        );
    }
    Ok(())
}

/// Returns the deterministic catalog of retrieval strategies and their host availability.
#[must_use]
pub fn list_rag_strategies(
    local_embeddings_available: bool,
    graph_rag_plugin_enabled: bool,
) -> Vec<RagStrategyInfo> {
    [
        ("none", "None", "Disable retrieval-augmented context and rely only on explicit project files and prompts.", true, ""),
        ("fts", "Keyword Search (FTS)", "Local full-text keyword search across project notes and documents without external models.", true, ""),
        ("embeddings", "Local Embeddings", "Semantic vector similarity search across indexed project documents and notes.", local_embeddings_available, "No local embeddings model or vector index runtime is available on this host."),
        ("graph_rag", "Graph RAG", "Entity and relationship graph retrieval powered by the Graph RAG library plugin.", graph_rag_plugin_enabled, "Enable the Graph RAG plugin in the Library to use graph-based retrieval."),
    ]
    .into_iter()
    .map(|(id, label, description, available, reason)| RagStrategyInfo {
        id: id.to_owned(),
        label: label.to_owned(),
        description: description.to_owned(),
        available,
        unavailable_reason: (!available).then(|| reason.to_owned()),
    })
    .collect()
}

/// An agent's typed fallbacks and whether it may move while it judges, every layer applied.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ResolvedFallbacks {
    pub fallbacks: FallbackList,
    pub fallback_when_judging: bool,
}

/// Folds the override layers over the agent's own fallbacks in [`OverrideLayer`] order: a
/// layer that sets a list replaces the one below, and so does a layer that sets the judging
/// switch.
#[must_use]
pub fn resolve_agent_fallbacks(
    profile: &AgentProfile,
    layers: &[(OverrideLayer, &AgentOverride)],
) -> ResolvedFallbacks {
    let ui = profile.ui_meta.as_ref();
    let mut fallbacks = ui.and_then(|m| m.fallbacks.as_ref());
    let mut fallback_when_judging = ui.is_some_and(|m| m.fallback_when_judging);
    let mut sorted = layers.to_vec();
    sorted.sort_by_key(|(layer, _)| *layer);
    for (_, ov) in sorted {
        if let Some(list) = &ov.fallbacks {
            fallbacks = Some(list);
        }
        if let Some(judging) = ov.fallback_when_judging {
            fallback_when_judging = judging;
        }
    }
    ResolvedFallbacks {
        fallbacks: fallbacks.cloned().unwrap_or_default(),
        fallback_when_judging,
    }
}

#[cfg(test)]
mod tests {
    use std::{num::NonZeroU32, path::PathBuf, sync::Arc};

    use flow_contracts::{
        AgentInvocation, CliHarnessBackend, DEFAULT_CORE_INSTRUCTION, EffortId, FlowRoleSlot,
        FlowTemplateId, GitSnapshot, HarnessCommandLine, HarnessDescriptor, HarnessId,
        InvocationBudgets, LinkedFolder, NodeKind, OutputKind, ProjectId, ToolPermissions,
    };

    use super::*;
    use crate::validate_flow;

    /// Stored pictures go by their CAS path to an agent that reads pictures; every other file,
    /// and every file for one that cannot, goes by its name; an agent not planned, or with no
    /// brief, and a launch with no file change nothing.
    #[test]
    fn attached_files_go_into_each_brief_by_path_or_by_name() {
        let agent = |id: &str, brief: Option<&str>| {
            let statics = brief
                .map(|b| ("brief".to_owned(), b.to_owned()))
                .into_iter();
            let kind = NodeKind::Harness {
                cli_bin: "fake-cli".to_owned(),
                args_template: Vec::new(),
                prompt_template: "{{brief}}".to_owned(),
                output_globs: Vec::new(),
                agent_id: None,
                harness_id: None,
                env: None,
                scratch_files: None,
                stdin: None,
                static_vars: Some(statics.collect()),
            };
            let (inputs, outputs) = flow_contracts::default_ports_for_kind(&kind);
            FlowNode {
                id: NodeId::from(id),
                label: id.to_owned(),
                position: flow_contracts::NodePosition::default(),
                kind,
                inputs,
                outputs,
                ui_meta: None,
            }
        };
        let ids = ["sees", "blind", "unplanned", "no_brief"];
        let mut flow = FlowGraph {
            nodes: ids
                .map(|id| agent(id, (id != "no_brief").then_some("Fix it\n")))
                .to_vec(),
            id: flow_contracts::FlowId::from("flw_attach"),
            name: String::new(),
            description: String::new(),
            edges: Vec::new(),
            ui_meta: None,
        };
        let reads = [("sees", true), ("blind", false), ("no_brief", true)]
            .map(|(id, reads)| (NodeId::from(id), reads));
        let files = [
            BriefAttachment {
                name: "shot.png".to_owned(),
                picture: Some(Blake3Hash::new("ab".repeat(32))),
            },
            BriefAttachment {
                name: "notes.md".to_owned(),
                picture: None,
            },
        ];
        let reads = BTreeMap::from(reads);
        attach_files_to_briefs(&mut flow, &files, &reads);
        let pictures = format!(
            "## Attached pictures (open each file to see it)\n- ![shot.png](cas:{})",
            "ab".repeat(32)
        );
        let brief_of = |flow: &FlowGraph, id: &str| match &flow
            .nodes
            .iter()
            .find(|n| n.id.as_str() == id)
            .map(|n| &n.kind)
        {
            Some(NodeKind::Harness { static_vars, .. }) => {
                static_vars.as_ref().and_then(|v| v.get("brief").cloned())
            }
            _ => None,
        };
        let expected = [
            (
                "sees",
                Some(format!(
                    "Fix it\n\n{pictures}\n\n## Attached files\n- notes.md"
                )),
            ),
            (
                "blind",
                Some("Fix it\n\n## Attached files\n- shot.png\n- notes.md".to_owned()),
            ),
            ("unplanned", Some("Fix it\n".to_owned())),
            ("no_brief", None),
        ];
        for (id, brief) in expected {
            assert_eq!(brief_of(&flow, id), brief, "{id}");
        }
        let before = flow.clone();
        attach_files_to_briefs(&mut flow, &[], &reads);
        assert_eq!(flow, before);
    }

    fn sample_project(core_instruction: &str) -> Project {
        Project {
            id: ProjectId::from("prj_01TESTPROJECT00000000000000"),
            name: "Prometheon".to_owned(),
            description: "Orchestrator workspace".to_owned(),
            root_path: PathBuf::from("/workspace/prometheon"),
            asset_output_subdir: "outputs".to_owned(),
            linked_folders: vec![
                LinkedFolder {
                    id: "fld_01PRIMARY00000000000000000".to_owned(),
                    path: PathBuf::from("/workspace/prometheon"),
                    label: "Main Repo".to_owned(),
                    is_primary_output: true,
                    access: FolderAccessMode::ReadWrite,
                    is_writable_on_disk: true,
                    git_branch: Some("feat/002-projects-flows-agents".to_owned()),
                    description: "Primary repository".to_owned(),
                    default_target_branch: None,
                    check_command: None,
                    junit_report_path: None,
                    preview_command: None,
                    preview_path: None,
                    proposed_preview_command: None,
                    preview_command_read_at_utc_ms: None,
                    preview_first_start_warned_at_utc_ms: None,
                    hooks_enabled: None,
                    allow_submodule_commits: None,
                    ignored_files_to_copy: None,
                    is_git_repo: None,
                    link_status: None,
                    asset_rules: None,
                },
                LinkedFolder {
                    id: "fld_01DESIGN000000000000000000".to_owned(),
                    path: PathBuf::from("/workspace/design-refs"),
                    label: "Design Refs".to_owned(),
                    is_primary_output: false,
                    access: FolderAccessMode::ReadOnly,
                    is_writable_on_disk: false,
                    git_branch: None,
                    description: String::new(),
                    default_target_branch: None,
                    check_command: None,
                    junit_report_path: None,
                    preview_command: None,
                    preview_path: None,
                    proposed_preview_command: None,
                    preview_command_read_at_utc_ms: None,
                    preview_first_start_warned_at_utc_ms: None,
                    hooks_enabled: None,
                    allow_submodule_commits: None,
                    ignored_files_to_copy: None,
                    is_git_repo: None,
                    link_status: None,
                    asset_rules: None,
                },
            ],
            core_instruction: core_instruction.to_owned(),
            created_at_utc_ms: 1_700_000_000_000,
            updated_at_utc_ms: 1_700_000_000_000,
            available: None,
            settings: None,
            archived_at_utc_ms: None,
            deleted_at_utc_ms: None,
        }
    }

    fn harness_overview(provider: &str, installed: bool) -> HarnessOverview {
        let (display_name, binary_name, models) = match provider {
            "ClaudeCode" => (
                "Claude Code",
                "claude",
                vec![
                    HarnessModelDef {
                        id: "claude-opus-4-6".to_owned(),
                        label: "Claude Opus 4.6".to_owned(),
                        efforts: vec![
                            EffortId::new("low"),
                            EffortId::new("medium"),
                            EffortId::new("high"),
                            EffortId::new("max"),
                        ],
                        default_effort: None,
                        price_per_mtok: None,
                        supports_vision: None,
                        local: None,
                        tokenizer: None,
                    },
                    HarnessModelDef {
                        id: "claude-sonnet-4-6".to_owned(),
                        label: "Claude Sonnet 4.6".to_owned(),
                        efforts: vec![
                            EffortId::new("low"),
                            EffortId::new("medium"),
                            EffortId::new("high"),
                        ],
                        default_effort: None,
                        price_per_mtok: None,
                        supports_vision: None,
                        local: None,
                        tokenizer: None,
                    },
                    HarnessModelDef {
                        id: "claude-haiku-4-5".to_owned(),
                        label: "Claude Haiku 4.5".to_owned(),
                        efforts: Vec::new(),
                        default_effort: None,
                        price_per_mtok: None,
                        supports_vision: None,
                        local: None,
                        tokenizer: None,
                    },
                ],
            ),
            "Codex" => (
                "Codex",
                "codex",
                vec![HarnessModelDef {
                    id: "gpt-5.4".to_owned(),
                    label: "GPT-5.4".to_owned(),
                    efforts: vec![
                        EffortId::new("low"),
                        EffortId::new("medium"),
                        EffortId::new("high"),
                        EffortId::new("max"),
                    ],
                    default_effort: None,
                    price_per_mtok: None,
                    supports_vision: None,
                    local: None,
                    tokenizer: None,
                }],
            ),
            "Antigravity" => ("Antigravity", "agy", Vec::new()),
            "Pi" => ("Pi", "pi", Vec::new()),
            "Hermes" => ("Hermes", "hermes", Vec::new()),
            "OpenCode" => ("OpenCode", "opencode", Vec::new()),
            other => (other, other, Vec::new()),
        };
        let harness_id = HarnessId::new(provider);
        HarnessOverview {
            descriptor: HarnessDescriptor {
                harness_id: harness_id.clone(),
                harness_class: format!("{provider}Harness"),
                display_name: display_name.to_owned(),
                binary_name: binary_name.to_owned(),
                capabilities: flow_contracts::HarnessCapabilities::default(),
                commands: Vec::new(),
                models,
                default_model: None,
                install_hint: None,
                checked_versions: None,
                polling_tools: Vec::new(),
            },
            detection: HarnessDetection {
                harness_id,
                installed,
                version: installed.then(|| "1.0.0".to_owned()),
                resolved_path: installed
                    .then(|| PathBuf::from(format!("/usr/local/bin/{binary_name}"))),
                login: flow_contracts::LoginState::Unknown,
                checked_versions: None,
                checked_version_notice: None,
            },
        }
    }

    fn all_installed_overviews() -> Vec<HarnessOverview> {
        [
            "ClaudeCode",
            "Codex",
            "Antigravity",
            "Pi",
            "Hermes",
            "OpenCode",
        ]
        .into_iter()
        .map(|p| harness_overview(p, true))
        .collect()
    }

    fn default_tools() -> ToolPermissions {
        ToolPermissions {
            read: true,
            edit: true,
            shell: true,
            web: false,
            library_item_ids: Vec::new(),
        }
    }

    fn sample_agent(
        id: &str,
        name: &str,
        provider: &str,
        model: &str,
        effort: Option<&str>,
        output_contract: OutputContract,
    ) -> AgentProfile {
        AgentProfile {
            id: AgentId::from(id),
            project_id: None,
            name: name.to_owned(),
            role: "Engineer".to_owned(),
            avatar_cas_hash: None,
            runtime: AgentRuntimeConfig::CliHarness {
                provider: HarnessId::new(provider),
                model: model.to_owned(),
                effort: effort.map(EffortId::new),
                system_prompt: "You are a disciplined engineer.".to_owned(),
                main_prompt:
                    "Project {{project.name}} ({{project.root_path}}): complete {{brief}}."
                        .to_owned(),
                tools: default_tools(),
                asset_worker: None,
            },
            output_contract,
            budgets: InvocationBudgets {
                timeout_secs: NonZeroU32::MIN.saturating_add(299),
                max_turns: None,
                max_consults: None,
            },
            ui_meta: None,
            created_at_utc_ms: 1_700_000_000_000,
            updated_at_utc_ms: 1_700_000_000_000,
            loop_guard: None,
            archived_at_utc_ms: None,
            deleted_at_utc_ms: None,
        }
    }

    #[test]
    fn empty_instruction_detects_default_headings_whitespace_and_crlf() {
        assert!(is_effectively_empty_instruction(""));
        assert!(is_effectively_empty_instruction("   \t\r\n  \n"));
        assert!(is_effectively_empty_instruction(DEFAULT_CORE_INSTRUCTION));
        assert!(is_effectively_empty_instruction(
            "  ## Global rules  \r\n\r\n\t## Architecture guidelines\t\r\n## Working with the folders  \r\n"
        ));
        assert!(is_effectively_empty_instruction(
            "\u{feff}## Global rules\n## Working with the folders"
        ));

        assert!(!is_effectively_empty_instruction(
            "## Global rules\n- Prefer pure functions.\n## Architecture guidelines\n## Working with the folders"
        ));
        assert!(!is_effectively_empty_instruction(
            "## Global rules: extra text on same line"
        ));
        assert!(!is_effectively_empty_instruction("## Custom heading"));
    }

    #[test]
    fn estimate_token_count_uses_char_count_div_four() {
        assert_eq!(estimate_token_count(""), 0);
        assert_eq!(estimate_token_count("abc"), 0);
        assert_eq!(estimate_token_count("abcd"), 1);
        assert_eq!(estimate_token_count("a".repeat(8_000).as_str()), 2_000);
        // 4 multi-byte UTF-8 chars -> 1 token (char count, not byte length).
        assert_eq!(estimate_token_count("éééé"), 1);
        assert_eq!(CORE_INSTRUCTION_WARN_CHARS, 8_000);
    }

    #[test]
    fn compose_system_prompt_preserves_three_layer_order_and_omits_empty_instruction() {
        // 1. All 3 layers present when core_instruction contains prose.
        let project_with_rules = sample_project(
            "## Global rules\n- Never commit secrets.\n\n## Architecture guidelines\n\n## Working with the folders\n",
        );
        let composed = compose_system_prompt("  Follow strict typing.  ", &project_with_rules);
        assert_eq!(composed.parts.len(), 3);
        assert_eq!(composed.parts[0].origin, PromptPartOrigin::AgentSystem);
        assert_eq!(composed.parts[0].content, "Follow strict typing.");
        assert_eq!(
            composed.parts[1].origin,
            PromptPartOrigin::ProjectInstruction
        );
        assert!(composed.parts[1].content.contains("Never commit secrets."));
        assert_eq!(composed.parts[2].origin, PromptPartOrigin::ProjectFolders);
        assert!(composed.parts[2].content.contains("/workspace/prometheon"));
        assert!(composed.parts[2].content.contains("outputs"));
        assert!(composed.parts[2].content.contains("Main Repo"));
        assert!(composed.parts[2].content.contains("ReadWrite"));
        assert!(composed.parts[2].content.contains("[primary output]"));
        assert!(
            composed.parts[2]
                .content
                .contains("feat/002-projects-flows-agents")
        );
        assert!(composed.parts[2].content.contains("Primary repository"));
        assert!(composed.parts[2].content.contains("Design Refs"));
        assert!(composed.parts[2].content.contains("ReadOnly"));

        let expected_joined = format!(
            "{}\n\n{}\n\n{}",
            composed.parts[0].content, composed.parts[1].content, composed.parts[2].content
        );
        assert_eq!(composed.rendered, expected_joined);

        // 2. Empty default headings omit ProjectInstruction layer completely.
        let project_default = sample_project(DEFAULT_CORE_INSTRUCTION);
        let composed_no_instr = compose_system_prompt("Be concise.", &project_default);
        assert_eq!(composed_no_instr.parts.len(), 2);
        assert_eq!(
            composed_no_instr.parts[0].origin,
            PromptPartOrigin::AgentSystem
        );
        assert_eq!(
            composed_no_instr.parts[1].origin,
            PromptPartOrigin::ProjectFolders
        );
        assert!(!composed_no_instr.rendered.contains("## Global rules"));

        // 3. Empty agent prompt + default headings leaves only ProjectFolders.
        let composed_folders_only = compose_system_prompt("   \n\t ", &project_default);
        assert_eq!(composed_folders_only.parts.len(), 1);
        assert_eq!(
            composed_folders_only.parts[0].origin,
            PromptPartOrigin::ProjectFolders
        );

        // 4. Project with no linked folders still emits root_path and asset_output_subdir cleanly.
        let mut no_linked = sample_project(DEFAULT_CORE_INSTRUCTION);
        no_linked.linked_folders.clear();
        let composed_minimal = compose_system_prompt("", &no_linked);
        assert_eq!(composed_minimal.parts.len(), 1);
        assert!(composed_minimal.rendered.contains("/workspace/prometheon"));
        assert!(composed_minimal.rendered.contains("outputs"));
        assert!(!composed_minimal.rendered.contains("Linked folders:"));
    }

    #[test]
    fn clean_repo_footer_closes_the_prompt_of_code_agents_only() {
        let project = sample_project("");
        let base = compose_system_prompt_with_skills("Build it.", None, &project, &[]);
        let kinds = [
            (OutputKind::Code, true),
            (OutputKind::Any, false),
            (OutputKind::Text, false),
            (OutputKind::Cards, false),
        ];
        for (kind, footer) in kinds {
            let composed = compose_system_prompt_for_output("Build it.", None, &project, &[], kind);
            let last = composed.parts.last().map(|part| part.origin);
            assert_eq!(
                last == Some(PromptPartOrigin::RuntimeFooter),
                footer,
                "{kind:?}"
            );
            assert_eq!(
                composed.rendered.ends_with(CLEAN_REPO_FOOTER),
                footer,
                "{kind:?}"
            );
            if !footer {
                assert_eq!(composed, base);
            }
        }
        for forbidden in ["agent instructions", "prompts", "plans", "task lists"] {
            assert!(CLEAN_REPO_FOOTER.contains(forbidden), "{forbidden}");
        }
    }

    #[test]
    fn runtime_parts_close_the_prompt_in_order_and_none_change_nothing() {
        let project = sample_project("");
        let ask = crate::question_instructions(flow_contracts::QuestionAskingPolicy::Always, true);
        let parts = [
            ask.clone(),
            ComposedPromptPart {
                source: None,
                ..ask
            },
        ];
        for kind in [OutputKind::Code, OutputKind::Text] {
            let before = compose_system_prompt_for_output("Build it.", None, &project, &[], kind);
            let with = |runtime: &[ComposedPromptPart]| {
                compose_system_prompt_with_runtime_parts(
                    "Build it.",
                    None,
                    &project,
                    &[],
                    kind,
                    runtime,
                )
            };
            assert_eq!(with(&[]), before, "{kind:?}");
            let after = with(&parts);
            let tail = format!("\n\n{}\n\n{}", parts[0].content, parts[1].content);
            assert_eq!(
                after.rendered,
                format!("{}{tail}", before.rendered),
                "{kind:?}"
            );
            assert_eq!(after.parts[before.parts.len()..], parts, "{kind:?}");
        }
    }

    #[test]
    fn owner_routes_reach_cards_and_verdict_prompts_only() {
        let route = |tag: &str| flow_contracts::RouteTarget {
            tag: (!tag.is_empty()).then(|| tag.to_owned()),
            node_id: NodeId::from("dev"),
            agent_name: "Web Dev".to_owned(),
            step_id: None,
        };
        let folder = |id: Option<&str>, routes| AvailableRoutesResponse {
            session_id: flow_contracts::SessionId::new("ses_1"),
            folder_id: id.map(str::to_owned),
            routes,
            owners_checked: Some(true),
        };
        let routes = [
            folder(Some("web"), vec![route("ui"), route("")]),
            folder(None, Vec::new()),
        ];
        let text = "## Card owners\nTag each card with a route of its folder; a card no route \
                    takes is refused.\n- Folder `web`: `ui` → Web Dev, any tag → Web Dev";
        // (output kind, routes, prompt part)
        let cases = [
            (OutputKind::Cards, &routes[..], Some(text)),
            (OutputKind::Verdict, &routes[..], Some(text)),
            (OutputKind::Code, &routes[..], None),
            (OutputKind::Cards, &routes[1..], None),
        ];
        for (kind, routes, want) in cases {
            let part = owner_routes_part(kind, routes);
            assert_eq!(part.as_ref().map(|p| p.content.as_str()), want, "{kind:?}");
        }
    }

    #[test]
    fn compose_system_prompt_with_skills_orders_four_layers_and_carries_sources() {
        let project_with_rules = sample_project("## Global rules\n- Enforce strict contracts.\n");
        let composed = compose_system_prompt_with_skills(
            "  Always verify invariants.  ",
            Some("Architect"),
            &project_with_rules,
            &[
                ("rust-style", "Prefer pure functions."),
                ("ignored-empty", "   \n\t "),
                ("security-rules", "Never log credentials."),
            ],
        );

        assert_eq!(composed.parts.len(), 5);
        assert_eq!(composed.parts[0].origin, PromptPartOrigin::AgentSystem);
        assert_eq!(composed.parts[0].source.as_deref(), Some("Architect"));
        assert_eq!(composed.parts[0].content, "Always verify invariants.");

        assert_eq!(
            composed.parts[1].origin,
            PromptPartOrigin::ProjectInstruction
        );
        assert_eq!(composed.parts[1].source.as_deref(), Some("Prometheon"));
        assert!(
            composed.parts[1]
                .content
                .contains("Enforce strict contracts.")
        );

        assert_eq!(composed.parts[2].origin, PromptPartOrigin::ProjectFolders);
        assert_eq!(
            composed.parts[2].source.as_deref(),
            Some("2 linked folders")
        );

        assert_eq!(composed.parts[3].origin, PromptPartOrigin::SkillsAndRules);
        assert_eq!(composed.parts[3].source.as_deref(), Some("rust-style"));
        assert_eq!(composed.parts[3].content, "Prefer pure functions.");

        assert_eq!(composed.parts[4].origin, PromptPartOrigin::SkillsAndRules);
        assert_eq!(composed.parts[4].source.as_deref(), Some("security-rules"));
        assert_eq!(composed.parts[4].content, "Never log credentials.");

        let expected_joined = composed
            .parts
            .iter()
            .map(|p| p.content.as_str())
            .collect::<Vec<_>>()
            .join("\n\n");
        assert_eq!(composed.rendered, expected_joined);

        // Default-heading-only instruction omits ProjectInstruction with zero tokens
        // while keeping AgentSystem, ProjectFolders, and SkillsAndRules in order.
        let mut default_only = sample_project(DEFAULT_CORE_INSTRUCTION);
        default_only.linked_folders.truncate(1);
        let omitted = compose_system_prompt_with_skills(
            "Focus on tests.",
            Some("QA"),
            &default_only,
            &[("qa-checklist", "Run cargo test.")],
        );
        assert_eq!(omitted.parts.len(), 3);
        assert_eq!(omitted.parts[0].origin, PromptPartOrigin::AgentSystem);
        assert_eq!(omitted.parts[1].origin, PromptPartOrigin::ProjectFolders);
        assert_eq!(omitted.parts[1].source.as_deref(), Some("1 linked folder"));
        assert_eq!(omitted.parts[2].origin, PromptPartOrigin::SkillsAndRules);
        assert_eq!(omitted.parts[2].source.as_deref(), Some("qa-checklist"));
        assert!(!omitted.rendered.contains("## Global rules"));
        assert!(!omitted.rendered.contains("## Architecture guidelines"));
    }

    #[test]
    fn render_agent_main_prompt_single_pass_no_recursive_expansion() {
        let mut vars = HashMap::new();
        vars.insert("brief", "Implement {{requirement}}".to_owned());
        vars.insert("requirement", "SPEC-002".to_owned());
        vars.insert("project.name", "Prometheon".to_owned());
        vars.insert("project.root_path", "/repo".to_owned());
        vars.insert("iteration", "2".to_owned());
        vars.insert("max_iterations", "5".to_owned());

        let template = "Brief: {{brief}} | Req: {{requirement}} | Proj: {{project.name}} @ {{project.root_path}} ({{iteration}}/{{max_iterations}}) | Keep: {{unknown}} | Empty: {{}}";
        let rendered = render_agent_main_prompt(template, &vars);

        assert_eq!(
            rendered,
            "Brief: Implement {{requirement}} | Req: SPEC-002 | Proj: Prometheon @ /repo (2/5) | Keep: {{unknown}} | Empty: {{}}"
        );

        // Unclosed, nested braces, and multi-byte UTF-8 characters do not panic.
        assert_eq!(
            render_agent_main_prompt(
                "🚀 {{{requirement}}} — 日本語 {{unclosed {{iteration}}",
                &vars
            ),
            "🚀 {SPEC-002} — 日本語 {{unclosed 2"
        );
    }

    #[test]
    fn safe_relative_path_and_asset_output_subdir_reject_traversals_and_absolutes() {
        assert!(is_safe_relative_path("docs/product-spec.md"));
        assert!(is_safe_relative_path("./docs/spec.md"));
        assert!(is_safe_relative_path("README.md"));
        assert!(is_safe_relative_path("a/b/c.txt"));

        // Invalid relative paths
        assert!(!is_safe_relative_path(""));
        assert!(!is_safe_relative_path("   \t "));
        assert!(!is_safe_relative_path("."));
        assert!(!is_safe_relative_path("./"));
        assert!(!is_safe_relative_path("../escape.md"));
        assert!(!is_safe_relative_path("docs/../../etc/passwd"));
        assert!(!is_safe_relative_path("docs\\..\\secret.txt"));
        assert!(!is_safe_relative_path("/etc/passwd"));
        assert!(!is_safe_relative_path("\\Windows\\System32\\cmd.exe"));
        assert!(!is_safe_relative_path("C:\\Users\\admin"));
        assert!(!is_safe_relative_path("c:/temp/file.txt"));
        assert!(!is_safe_relative_path("D:relative.txt"));
        assert!(!is_safe_relative_path("docs/spec\0.md"));

        // Asset output subdir accepts "." or safe relative paths (trimmed).
        assert_eq!(validate_asset_output_subdir("."), Ok(".".to_owned()));
        assert_eq!(validate_asset_output_subdir(" . "), Ok(".".to_owned()));
        assert_eq!(
            validate_asset_output_subdir("  outputs/assets  "),
            Ok("outputs/assets".to_owned())
        );

        for bad in ["", "  ", "../outside", "/tmp/out", "C:\\out", "out\0bad"] {
            let err = validate_asset_output_subdir(bad);
            assert!(err.is_err(), "expected error for '{bad}'");
            if let Err(e) = err {
                assert_eq!(e.field, "asset_output_subdir");
                assert_eq!(e.code, "invalid_relative_path");
            }
        }
    }

    #[test]
    fn validate_agent_profile_enforces_installed_provider_catalog_effort_and_custom_models() {
        let providers = vec![
            harness_overview("ClaudeCode", true),
            harness_overview("Codex", false),
        ];

        // 1. Valid catalog model + supported effort.
        let ok_errors = validate_agent_profile_fields(
            "Architect",
            "System Architect",
            &AgentRuntimeConfig::CliHarness {
                provider: HarnessId::new("ClaudeCode"),
                model: "claude-sonnet-4-6".to_owned(),
                effort: Some(EffortId::new("High")),
                system_prompt: String::new(),
                main_prompt: String::new(),
                tools: default_tools(),
                asset_worker: None,
            },
            &OutputContract::Text {
                expected_files: vec!["docs/design.md".to_owned()],
            },
            &providers,
        );
        assert!(ok_errors.is_empty(), "unexpected errors: {ok_errors:?}");

        // 2. Catalog model that does NOT support max rejects max with accepted list.
        let bad_effort = validate_agent_profile_fields(
            "Architect",
            "System Architect",
            &AgentRuntimeConfig::CliHarness {
                provider: HarnessId::new("ClaudeCode"),
                model: "claude-sonnet-4-6".to_owned(),
                effort: Some(EffortId::new("max")),
                system_prompt: String::new(),
                main_prompt: String::new(),
                tools: default_tools(),
                asset_worker: None,
            },
            &OutputContract::Code {
                check_command: None,
            },
            &providers,
        );
        assert_eq!(bad_effort.len(), 1);
        assert_eq!(bad_effort[0].field, "runtime.effort");
        assert_eq!(bad_effort[0].code, "unsupported_effort");
        assert!(bad_effort[0].message.contains("low, medium, high"));

        // 3. Catalog model with empty supported_efforts rejects any Some(effort), accepts None.
        let haiku_with_effort = validate_agent_profile_fields(
            "Fast Worker",
            "Helper",
            &AgentRuntimeConfig::CliHarness {
                provider: HarnessId::new("ClaudeCode"),
                model: "claude-haiku-4-5".to_owned(),
                effort: Some(EffortId::new("low")),
                system_prompt: String::new(),
                main_prompt: String::new(),
                tools: default_tools(),
                asset_worker: None,
            },
            &OutputContract::Verdict,
            &providers,
        );
        assert_eq!(haiku_with_effort.len(), 1);
        assert_eq!(haiku_with_effort[0].field, "runtime.effort");
        assert_eq!(haiku_with_effort[0].code, "unsupported_effort");

        let haiku_none_effort = validate_agent_profile_fields(
            "Fast Worker",
            "Helper",
            &AgentRuntimeConfig::CliHarness {
                provider: HarnessId::new("ClaudeCode"),
                model: "claude-haiku-4-5".to_owned(),
                effort: None,
                system_prompt: String::new(),
                main_prompt: String::new(),
                tools: default_tools(),
                asset_worker: None,
            },
            &OutputContract::Verdict,
            &providers,
        );
        assert!(haiku_none_effort.is_empty());

        // 4. Custom free-text model allows any Option<EffortId>, including xhigh.
        let custom_model_ok = validate_agent_profile_fields(
            "Custom",
            "Researcher",
            &AgentRuntimeConfig::CliHarness {
                provider: HarnessId::new("ClaudeCode"),
                model: "my-custom-finetune-v2".to_owned(),
                effort: Some(EffortId::new("xhigh")),
                system_prompt: String::new(),
                main_prompt: String::new(),
                tools: default_tools(),
                asset_worker: None,
            },
            &OutputContract::Data {
                json_schema: None,
                fields: None,
            },
            &providers,
        );
        assert!(custom_model_ok.is_empty());

        // 5. Uninstalled provider, empty name/role/model, traversal expected_files, empty mime, and CustomProgram.
        let uninstalled = validate_agent_profile_fields(
            "  ",
            "",
            &AgentRuntimeConfig::CliHarness {
                provider: HarnessId::new("Codex"),
                model: "  ".to_owned(),
                effort: None,
                system_prompt: String::new(),
                main_prompt: String::new(),
                tools: default_tools(),
                asset_worker: None,
            },
            &OutputContract::Text {
                expected_files: vec!["../secret.md".to_owned(), "/abs/file.md".to_owned()],
            },
            &providers,
        );
        assert!(
            uninstalled
                .iter()
                .any(|e| e.field == "name" && e.code == "required")
        );
        assert!(
            uninstalled
                .iter()
                .any(|e| e.field == "role" && e.code == "required")
        );
        assert!(uninstalled.iter().any(|e| {
            e.field == "runtime.provider"
                && e.code == "provider_not_installed"
                && e.message == "CLI provider 'Codex' (codex) is not installed on this host"
        }));
        assert!(
            uninstalled
                .iter()
                .any(|e| e.field == "runtime.model" && e.code == "required")
        );
        assert_eq!(
            uninstalled
                .iter()
                .filter(|e| e.field == "output_contract.expected_files"
                    && e.code == "invalid_relative_path")
                .count(),
            2
        );

        let custom_program_err = validate_agent_profile_fields(
            "PyAgent",
            "Coder",
            &AgentRuntimeConfig::CustomProgram {
                source_path: PathBuf::from(""),
                approved_hash: None,
                recognized_framework: None,
                enabled: true,
                library_item_id: None,
                entry_rel_path: None,
                declared_env_names: Some(vec!["BAD=VALUE".to_owned()]),
                declared_timeout_secs: None,
                model_hint: None,
                declaration_hash: None,
                declared_inputs: None,
                declared_outputs: None,
            },
            &OutputContract::Asset {
                accepted_mimes: vec!["image/png".to_owned(), "   ".to_owned()],
            },
            &providers,
        );
        assert!(
            custom_program_err
                .iter()
                .any(|e| { e.field == "runtime.source_path" && e.code == "required" })
        );
        assert!(
            custom_program_err.iter().any(|e| {
                e.field == "runtime.approved_hash" && e.code == "missing_approved_hash"
            })
        );
        assert!(
            custom_program_err.iter().any(|e| {
                e.field == "runtime.declared_env_names" && e.code == "invalid_env_name"
            })
        );
        assert!(
            custom_program_err.iter().any(|e| {
                e.field == "output_contract.accepted_mimes" && e.code == "invalid_mime"
            })
        );

        let custom_program_ok = validate_agent_profile_fields(
            "PyAgentValid",
            "Coder",
            &AgentRuntimeConfig::CustomProgram {
                source_path: PathBuf::from("agent.py"),
                approved_hash: Some("deadbeef".to_owned()),
                recognized_framework: Some("ADK".to_owned()),
                enabled: true,
                library_item_id: None,
                entry_rel_path: None,
                declared_env_names: Some(vec!["CUSTOM_ENDPOINT_URL".to_owned()]),
                declared_timeout_secs: Some(60),
                model_hint: None,
                declaration_hash: Some("deadbeef".to_owned()),
                declared_inputs: None,
                declared_outputs: None,
            },
            &OutputContract::Data {
                json_schema: None,
                fields: None,
            },
            &providers,
        );
        assert!(custom_program_ok.is_empty());

        // 6. Uninstalled harness still checks effort against its descriptor models.
        let uninstalled_with_catalog = vec![harness_overview("ClaudeCode", false)];
        let fallback_err = validate_agent_profile_fields(
            "Fallback",
            "Engineer",
            &AgentRuntimeConfig::CliHarness {
                provider: HarnessId::new("ClaudeCode"),
                model: "claude-sonnet-4-6".to_owned(),
                effort: Some(EffortId::new("max")),
                system_prompt: String::new(),
                main_prompt: String::new(),
                tools: default_tools(),
                asset_worker: None,
            },
            &OutputContract::Code {
                check_command: None,
            },
            &uninstalled_with_catalog,
        );
        assert!(
            fallback_err
                .iter()
                .any(|e| { e.field == "runtime.provider" && e.code == "provider_not_installed" })
        );
        assert!(
            fallback_err
                .iter()
                .any(|e| { e.field == "runtime.effort" && e.code == "unsupported_effort" })
        );

        // 7. Unknown harness is rejected with the list of known ones.
        let unknown_err = validate_agent_profile_fields(
            "Mystery",
            "Engineer",
            &AgentRuntimeConfig::CliHarness {
                provider: HarnessId::new("UnknownCli"),
                model: "m1".to_owned(),
                effort: None,
                system_prompt: String::new(),
                main_prompt: String::new(),
                tools: default_tools(),
                asset_worker: None,
            },
            &OutputContract::Any,
            &providers,
        );
        assert!(unknown_err.iter().any(|e| {
            e.field == "runtime.provider"
                && e.code == "unknown_harness"
                && e.message.contains("ClaudeCode, Codex")
        }));
    }

    #[test]
    fn evaluate_flow_binding_rejects_incompatible_output_and_handles_missing_cli_modes() {
        let single_tpl = &FlowTemplate {
            id: FlowTemplateId::new("flw_single_agent"),
            name: "Single Agent Flow".to_owned(),
            summary: "Single worker test fixture".to_owned(),
            role_slots: vec![FlowRoleSlot {
                slot_key: "worker".to_owned(),
                label: "Worker Agent".to_owned(),
                description: "Worker slot".to_owned(),
                required_output: None,
                required: true,
                turn_title: None,
                is_loop_member: None,
            }],
            slot_edges: None,
            loop_backs: None,
        };
        let team_tpl = &FlowTemplate {
            id: FlowTemplateId::new("tpl_team_fixture"),
            name: "Team Flow Fixture".to_owned(),
            summary: "Two-slot test fixture".to_owned(),
            role_slots: vec![
                FlowRoleSlot {
                    slot_key: "spec_writer".to_owned(),
                    label: "Spec Writer".to_owned(),
                    description: "Spec slot".to_owned(),
                    required_output: Some(OutputKind::Text),
                    required: true,
                    turn_title: None,
                    is_loop_member: None,
                },
                FlowRoleSlot {
                    slot_key: "developer".to_owned(),
                    label: "Developer".to_owned(),
                    description: "Developer slot".to_owned(),
                    required_output: Some(OutputKind::Code),
                    required: true,
                    turn_title: None,
                    is_loop_member: None,
                },
            ],
            slot_edges: None,
            loop_backs: None,
        };

        let text_agent = sample_agent(
            "agt_text",
            "Spec Writer",
            "ClaudeCode",
            "claude-sonnet-4-6",
            Some("medium"),
            OutputContract::Text {
                expected_files: vec!["docs/spec.md".to_owned()],
            },
        );
        let code_agent = sample_agent(
            "agt_code",
            "Developer",
            "Codex",
            "gpt-5.4",
            Some("high"),
            OutputContract::Code {
                check_command: Some("cargo test".to_owned()),
            },
        );

        let mut agents = HashMap::new();
        agents.insert(text_agent.id.clone(), text_agent.clone());
        agents.insert(code_agent.id.clone(), code_agent.clone());

        // 1. Assigning Text agent to `developer` slot (requires Code) fails validation.
        let mut bad_team = HashMap::new();
        bad_team.insert("developer".to_owned(), text_agent.id.clone());
        bad_team.insert("ghost_slot".to_owned(), AgentId::from("agt_missing"));

        let eval_bad = evaluate_flow_binding(
            team_tpl,
            &bad_team,
            &agents,
            &all_installed_overviews(),
            true,
        );
        assert!(!eval_bad.ready_to_run);
        assert!(
            eval_bad
                .validation_errors
                .iter()
                .any(|e| { e.field == "slot_assignments.ghost_slot" && e.code == "unknown_slot" })
        );
        assert!(eval_bad.validation_errors.iter().any(|e| {
            e.field == "slot_assignments.developer" && e.code == "incompatible_output_contract"
        }));
        // Unassigned `spec_writer` is a readiness issue, NOT a save validation error.
        assert!(
            !eval_bad
                .validation_errors
                .iter()
                .any(|e| e.code == "unassigned_slot")
        );
        let spec_slot = eval_bad
            .slot_readiness
            .iter()
            .find(|s| s.slot_key == "spec_writer");
        assert!(spec_slot.is_some_and(|s| {
            !s.valid && s.agent_id.is_none() && s.issues.iter().any(|i| i.code == "unassigned_slot")
        }));

        let mut missing_agent_map = HashMap::new();
        missing_agent_map.insert("spec_writer".to_owned(), AgentId::from("agt_missing"));
        let eval_missing = evaluate_flow_binding(
            team_tpl,
            &missing_agent_map,
            &agents,
            &all_installed_overviews(),
            true,
        );
        assert!(
            eval_missing.validation_errors.iter().any(|e| {
                e.field == "slot_assignments.spec_writer" && e.code == "agent_not_found"
            })
        );

        // 2. Fully valid multi-slot binding has all slots valid and ready_to_run = true.
        let mut good_team = HashMap::new();
        good_team.insert("spec_writer".to_owned(), text_agent.id);
        good_team.insert("developer".to_owned(), code_agent.id.clone());

        let eval_good_team = evaluate_flow_binding(
            team_tpl,
            &good_team,
            &agents,
            &all_installed_overviews(),
            true,
        );
        assert!(eval_good_team.validation_errors.is_empty());
        assert!(eval_good_team.slot_readiness.iter().all(|s| s.valid));
        assert!(eval_good_team.ready_to_run);

        // 3. Single Agent Flow with installed worker is ready_to_run = true.
        let mut single_assign = HashMap::new();
        single_assign.insert("worker".to_owned(), code_agent.id.clone());
        let eval_single_ok = evaluate_flow_binding(
            single_tpl,
            &single_assign,
            &agents,
            &all_installed_overviews(),
            true,
        );
        assert!(eval_single_ok.validation_errors.is_empty());
        assert!(eval_single_ok.ready_to_run);

        // 4. Missing CLI provider: strict=true rejects save (validation_errors), strict=false only marks readiness invalid.
        let codex_missing = vec![
            harness_overview("ClaudeCode", true),
            harness_overview("Codex", false),
        ];
        let expected_missing_msg =
            "Agent 'Developer' requires CLI provider 'Codex' (codex) which is not installed";
        let eval_strict =
            evaluate_flow_binding(single_tpl, &single_assign, &agents, &codex_missing, true);
        assert!(!eval_strict.ready_to_run);
        assert!(eval_strict.validation_errors.iter().any(|e| {
            e.field == "slot_assignments.worker"
                && e.code == "provider_not_installed"
                && e.message == expected_missing_msg
        }));
        assert!(!eval_strict.slot_readiness[0].valid);

        let eval_lenient =
            evaluate_flow_binding(single_tpl, &single_assign, &agents, &codex_missing, false);
        assert!(!eval_lenient.ready_to_run);
        assert!(eval_lenient.validation_errors.is_empty());
        assert!(!eval_lenient.slot_readiness[0].valid);
        assert!(
            eval_lenient.slot_readiness[0]
                .issues
                .iter()
                .any(|i| i.code == "provider_not_installed" && i.message == expected_missing_msg)
        );

        // 5. Optional unassigned slot remains valid and ready_to_run stays true.
        let mut optional_tpl = single_tpl.clone();
        optional_tpl.role_slots.push(FlowRoleSlot {
            slot_key: "reviewer".to_owned(),
            label: "Optional Reviewer".to_owned(),
            description: "Optional second opinion".to_owned(),
            required_output: Some(OutputKind::Verdict),
            required: false,
            turn_title: None,
            is_loop_member: None,
        });
        let eval_optional = evaluate_flow_binding(
            &optional_tpl,
            &single_assign,
            &agents,
            &all_installed_overviews(),
            true,
        );
        assert!(eval_optional.validation_errors.is_empty());
        assert!(eval_optional.ready_to_run);
        assert_eq!(eval_optional.slot_readiness.len(), 2);
        assert!(eval_optional.slot_readiness[1].valid);
        assert!(eval_optional.slot_readiness[1].issues.is_empty());

        // 6. Disabled/unapproved CustomProgram agent reports custom_program_not_enabled; enabled + approved is ready.
        let mut custom_agent = code_agent;
        custom_agent.id = AgentId::from("agt_custom_py");
        custom_agent.runtime = AgentRuntimeConfig::CustomProgram {
            source_path: PathBuf::from("agent.py"),
            approved_hash: None,
            recognized_framework: None,
            enabled: false,
            library_item_id: None,
            entry_rel_path: None,
            declared_env_names: None,
            declared_timeout_secs: None,
            model_hint: None,
            declaration_hash: None,
            declared_inputs: None,
            declared_outputs: None,
        };
        agents.insert(custom_agent.id.clone(), custom_agent.clone());
        let mut custom_assign = HashMap::new();
        custom_assign.insert("worker".to_owned(), custom_agent.id.clone());
        let eval_custom = evaluate_flow_binding(
            single_tpl,
            &custom_assign,
            &agents,
            &all_installed_overviews(),
            false,
        );
        assert!(!eval_custom.ready_to_run);
        assert!(eval_custom.validation_errors.iter().any(|e| {
            e.field == "slot_assignments.worker" && e.code == "custom_program_not_enabled"
        }));

        if let Some(entry) = agents.get_mut(&custom_agent.id) {
            entry.runtime = AgentRuntimeConfig::CustomProgram {
                source_path: PathBuf::from("agent.py"),
                approved_hash: Some("deadbeef".to_owned()),
                recognized_framework: Some("Python".to_owned()),
                enabled: true,
                library_item_id: None,
                entry_rel_path: None,
                declared_env_names: None,
                declared_timeout_secs: None,
                model_hint: None,
                declaration_hash: Some("deadbeef".to_owned()),
                declared_inputs: None,
                declared_outputs: None,
            };
        }
        let eval_custom_enabled = evaluate_flow_binding(
            single_tpl,
            &custom_assign,
            &agents,
            &all_installed_overviews(),
            false,
        );
        assert!(eval_custom_enabled.ready_to_run);
        assert!(eval_custom_enabled.validation_errors.is_empty());
    }

    #[test]
    fn bind_flow_config_populates_workspace_root_and_preserves_handoff_edges() {
        let Ok(config) = serde_json::from_value::<FlowConfigFile>(serde_json::json!({
            "schema_version": 1,
            "flow_id": "flw_two_step_handoff",
            "name": "Two Step Handoff",
            "description": "Verifies pure binding without mutating handoff edges",
            "is_template": false,
            "engine_class": "TurnRoundFlowEngine",
            "start_node": { "node_id": "node-start", "label": "Start", "position": { "x": 20.0, "y": 120.0 } },
            "end_node": { "node_id": "node-end", "label": "End", "position": { "x": 820.0, "y": 120.0 } },
            "rounds": [],
            "turns": [
                { "id": "turn_1", "order_index": 1, "title": "1 Build", "description": "Implement code in worktree", "output_name": "code", "output_kind": "Code" },
                { "id": "turn_2", "order_index": 2, "title": "2 Verify", "description": "Verify worktree diff", "output_name": "verdict", "output_kind": "Verdict" }
            ],
            "inputs": [
                { "node_id": "input-workspace", "label": "Workspace", "media_kind": "Workspace", "value": { "Workspace": { "repo_root": ".", "commit_sha": "HEAD", "hidden_ref": "HEAD", "diff_asset": null } }, "position": { "x": 140.0, "y": 80.0 } },
                { "node_id": "input-brief", "label": "Brief", "media_kind": "Text", "value": { "Text": "placeholder" }, "position": { "x": 140.0, "y": 180.0 } }
            ],
            "agents": [
                { "node_id": "builder", "label": "Builder", "agent_name": "Builder", "agent_role": "Coder", "output_kind": "Code", "turn_id": "turn_1", "position": { "x": 380.0, "y": 120.0 } },
                { "node_id": "verifier", "label": "Verifier", "agent_name": "Verifier", "agent_role": "Reviewer", "output_kind": "Verdict", "turn_id": "turn_2", "position": { "x": 600.0, "y": 120.0 } }
            ],
            "loops": [],
            "connections": [
                { "id": "e-ws", "from_node": "input-workspace", "from_port": "out", "to_node": "builder", "to_port": "workspace", "kind": "Forward", "interaction": "OutputHandoff" },
                { "id": "e-brief", "from_node": "input-brief", "from_port": "out", "to_node": "builder", "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff" },
                { "id": "e-handoff", "from_node": "builder", "from_port": "workspace", "to_node": "verifier", "to_port": "workspace", "kind": "Forward", "interaction": "OutputHandoff" }
            ]
        })) else {
            panic!("valid test config JSON");
        };

        let tpl = flow_template_from_config(&config, &HashMap::new());
        assert_eq!(tpl.role_slots[0].description, "Implement code in worktree");
        assert_eq!(tpl.role_slots[0].required_output, Some(OutputKind::Code));
        assert_eq!(tpl.role_slots[1].required_output, Some(OutputKind::Verdict));
        assert_eq!(
            tpl.slot_edges,
            Some(vec![FlowSlotEdge {
                from_slot_key: "builder".to_owned(),
                to_slot_key: "verifier".to_owned(),
            }])
        );

        let builder_agent = sample_agent(
            "agt_builder",
            "Rust Builder",
            "Codex",
            "gpt-5.4",
            Some("high"),
            OutputContract::Code {
                check_command: None,
            },
        );
        let verifier_agent = sample_agent(
            "agt_verifier",
            "QA Verifier",
            "ClaudeCode",
            "claude-sonnet-4-6",
            Some("medium"),
            OutputContract::Verdict,
        );
        let agents = HashMap::from([
            (builder_agent.id.clone(), builder_agent.clone()),
            (verifier_agent.id.clone(), verifier_agent.clone()),
        ]);
        let git_project = sample_project(DEFAULT_CORE_INSTRUCTION);
        let binding = ProjectFlowBinding {
            project_id: git_project.id.clone(),
            flow_template_id: FlowTemplateId::new("flw_two_step_handoff"),
            slot_assignments: HashMap::from([
                ("builder".to_owned(), builder_agent.id),
                ("verifier".to_owned(), verifier_agent.id),
            ]),
            updated_at_utc_ms: 1_700_000_000_000,
        };
        struct StubHarness(&'static str, &'static str);
        impl CliHarnessBackend for StubHarness {
            fn harness_id(&self) -> HarnessId {
                HarnessId::new(self.0)
            }
            fn class_name(&self) -> &'static str {
                self.0
            }
            fn display_name(&self) -> &'static str {
                self.0
            }
            fn binary_name(&self) -> &'static str {
                self.1
            }
            fn capabilities(&self) -> Vec<String> {
                Vec::new()
            }
            fn build_agent_invocation_args(
                &self,
                _model: &str,
                _effort: Option<EffortId>,
                _system_prompt: &str,
                _rendered_main_prompt: &str,
                _capabilities: &[String],
            ) -> Vec<String> {
                Vec::new()
            }
            fn build_invocation(&self, inv: &AgentInvocation) -> HarnessCommandLine {
                HarnessCommandLine {
                    program: self.1.to_owned(),
                    args: vec!["--prompt".to_owned(), inv.prompt.clone()],
                    ..HarnessCommandLine::default()
                }
            }
        }
        struct StubRegistry;
        impl HarnessRegistry for StubRegistry {
            fn get(&self, id: &HarnessId) -> Option<Arc<dyn CliHarnessBackend>> {
                match id.as_str() {
                    "Codex" => Some(Arc::new(StubHarness("Codex", "codex"))),
                    "ClaudeCode" => Some(Arc::new(StubHarness("ClaudeCode", "claude"))),
                    _ => None,
                }
            }
            fn all(&self) -> Vec<Arc<dyn CliHarnessBackend>> {
                vec![
                    Arc::new(StubHarness("Codex", "codex")),
                    Arc::new(StubHarness("ClaudeCode", "claude")),
                ]
            }
            fn descriptor(&self, _id: &HarnessId) -> Option<HarnessDescriptor> {
                None
            }
        }

        // 1. Git project: Workspace input gets project.root_path and all edges remain untouched.
        let bound_git = bind_flow_config(
            &config,
            &binding,
            &agents,
            &all_installed_overviews(),
            &StubRegistry,
            &git_project,
            "Ship clean flow engine",
            RunAgentChanges::default(),
        );
        assert!(bound_git.is_ok(), "unexpected error: {bound_git:?}");
        if let Ok(bound) = bound_git {
            assert_eq!(bound.edges.len(), config.connections.len());
            assert_eq!(
                bound.nodes[1].kind,
                NodeKind::Input {
                    value: FlowValue::Workspace(GitSnapshot {
                        repo_root: git_project.root_path.clone(),
                        commit_sha: "HEAD".to_owned(),
                        hidden_ref: "HEAD".to_owned(),
                        diff_asset: None,
                        folder_heads: None,
                    })
                }
            );
            assert_eq!(
                bound.nodes[2].kind,
                NodeKind::Input {
                    value: FlowValue::Text("Ship clean flow engine".to_owned())
                }
            );
            assert!(matches!(
                &bound.nodes[3].kind,
                NodeKind::Harness { cli_bin, .. } if cli_bin == "/usr/local/bin/codex"
            ));
            assert!(validate_flow(&bound).is_ok());
        }

        // 2. Non-Git project shortcut: Workspace entry input skips cleanly without rewriting agent-to-agent handoff.
        let mut plain_project = git_project;
        for folder in &mut plain_project.linked_folders {
            folder.git_branch = None;
        }
        let bound_plain = bind_flow_config(
            &config,
            &binding,
            &agents,
            &all_installed_overviews(),
            &StubRegistry,
            &plain_project,
            "Ship clean flow engine",
            RunAgentChanges::default(),
        );
        assert!(bound_plain.is_ok());
        if let Ok(bound) = bound_plain {
            assert_eq!(
                bound.nodes[1].kind,
                NodeKind::Input {
                    value: FlowValue::Skip
                }
            );
            assert!(bound.edges.iter().any(|e| {
                e.id == "e-handoff"
                    && e.source_port.as_str() == ports::HARNESS_OUT_WORKSPACE
                    && e.target_port.as_str() == ports::HARNESS_IN_WORKSPACE
            }));
            assert!(validate_flow(&bound).is_ok());
        }
    }

    #[test]
    fn slot_required_output_prefers_node_then_step_then_none() {
        let Ok(config) = serde_json::from_value::<FlowConfigFile>(serde_json::json!({
            "schema_version": 1,
            "flow_id": "flw_slot_req_precedence",
            "name": "Slot Requirement Precedence",
            "description": "",
            "is_template": true,
            "engine_class": "TurnRoundFlowEngine",
            "start_node": { "node_id": "node-start", "label": "Start", "position": { "x": 0.0, "y": 0.0 } },
            "end_node": { "node_id": "node-end", "label": "End", "position": { "x": 400.0, "y": 0.0 } },
            "rounds": [],
            "turns": [
                { "id": "t_code", "order_index": 1, "title": "1 Verify", "description": "", "output_kind": "Code" },
                { "id": "t_untyped", "order_index": 2, "title": "2 Open", "description": "" }
            ],
            "inputs": [],
            "agents": [
                { "node_id": "s_override", "label": "QA", "output_kind": "Verdict", "turn_id": "t_code", "position": { "x": 100.0, "y": 0.0 } },
                { "node_id": "s_from_step", "label": "Worker", "turn_id": "t_code", "position": { "x": 150.0, "y": 0.0 } },
                { "node_id": "s_any", "label": "Flexible", "output_kind": "Any", "turn_id": "t_code", "position": { "x": 200.0, "y": 0.0 } },
                { "node_id": "s_none", "label": "Open", "agent_id": "agt_code", "turn_id": "t_untyped", "position": { "x": 250.0, "y": 0.0 } }
            ],
            "loops": [],
            "connections": []
        })) else {
            panic!("valid test config JSON");
        };

        let code_agent = sample_agent(
            "agt_code",
            "Code Agent",
            "ClaudeCode",
            "claude-sonnet-4-6",
            None,
            OutputContract::Code {
                check_command: None,
            },
        );
        let agents = HashMap::from([(code_agent.id.clone(), code_agent)]);
        let tpl = flow_template_from_config(&config, &agents);
        let by_key: HashMap<&str, Option<OutputKind>> = tpl
            .role_slots
            .iter()
            .map(|slot| (slot.slot_key.as_str(), slot.required_output))
            .collect();
        assert_eq!(
            by_key.get("s_override").copied(),
            Some(Some(OutputKind::Verdict))
        );
        assert_eq!(
            by_key.get("s_from_step").copied(),
            Some(Some(OutputKind::Code))
        );
        assert_eq!(by_key.get("s_any").copied(), Some(None));
        assert_eq!(by_key.get("s_none").copied(), Some(None));
    }

    #[test]
    fn validate_project_settings_accepts_valid_and_rejects_paths_limits_env_and_secrets() {
        let valid = ProjectSettings {
            rag_strategy: Some("fts".to_owned()),
            git_name: Some("Prometheon Bot".to_owned()),
            git_email: Some("bot@example.com".to_owned()),
            clean_code_patterns: Some(vec!["*.tmp".to_owned(), "target/".to_owned()]),
            note_limit: Some(100_000),
            documents_folder: Some("docs/notes".to_owned()),
            env_names: Some(vec!["CARGO_HOME".to_owned(), "RUST_LOG".to_owned()]),
            ..Default::default()
        };
        assert_eq!(
            validate_project_settings(&ProjectSettings::default()),
            Ok(())
        );
        assert_eq!(validate_project_settings(&valid), Ok(()));

        for bad_folder in ["../escape", "/etc/passwd", "C:\\docs", ""] {
            let s = ProjectSettings {
                documents_folder: Some(bad_folder.to_owned()),
                ..Default::default()
            };
            let Err(errs) = validate_project_settings(&s) else {
                panic!("expected documents_folder '{bad_folder}' to fail");
            };
            assert!(
                errs.iter()
                    .any(|e| e.field == "documents_folder" && e.code == "invalid_relative_path"),
                "missing invalid_relative_path for '{bad_folder}': {errs:?}"
            );
        }

        for bad_limit in [0, 100_001] {
            let s = ProjectSettings {
                note_limit: Some(bad_limit),
                ..Default::default()
            };
            let Err(errs) = validate_project_settings(&s) else {
                panic!("expected note_limit {bad_limit} to fail");
            };
            assert!(
                errs.iter()
                    .any(|e| e.field == "note_limit" && e.code == "invalid_note_limit")
            );
        }

        let bad_env = ProjectSettings {
            env_names: Some(vec![
                "OPENAI_API_KEY=sk-test-123".to_owned(),
                "HAS SPACE".to_owned(),
                "1BAD".to_owned(),
                "ghp_a1a1a1a1a1a1a1a1a1a1".to_owned(),
            ]),
            git_name: Some("sk-ant-api03-a1a1a1a1a1a1a1a1a1a1".to_owned()),
            git_email: Some("Bearer abcdefghij123456".to_owned()),
            clean_code_patterns: Some(vec!["AIzaa1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a".to_owned()]),
            documents_folder: Some("docs/AKIA1234567890123456".to_owned()),
            ..Default::default()
        };
        let Err(errs) = validate_project_settings(&bad_env) else {
            panic!("expected invalid env_names and secret fields to fail");
        };
        assert!(
            errs.iter()
                .any(|e| e.field == "env_names[0]" && e.code == "invalid_env_name")
        );
        assert!(
            errs.iter()
                .any(|e| e.field == "env_names[1]" && e.code == "invalid_env_name")
        );
        assert!(
            errs.iter()
                .any(|e| e.field == "env_names[2]" && e.code == "invalid_env_name")
        );
        assert!(
            errs.iter()
                .any(|e| e.field == "env_names[3]" && e.code == "forbidden_secret")
        );
        assert!(
            errs.iter()
                .any(|e| e.field == "git_name" && e.code == "forbidden_secret")
        );
        assert!(
            errs.iter()
                .any(|e| e.field == "git_email" && e.code == "forbidden_secret")
        );
        assert!(
            errs.iter()
                .any(|e| e.field == "clean_code_patterns[0]" && e.code == "forbidden_secret")
        );
        assert!(
            errs.iter()
                .any(|e| e.field == "documents_folder" && e.code == "forbidden_secret")
        );
    }

    #[test]
    fn flow_outputs_code_respects_steps_agents_code_nodes_and_disabled_nodes() {
        use flow_contracts::{
            AgentOverride, CodeLanguage, FlowGraphUiMeta, FlowId, FlowNode, FlowNodeTurnTask,
            FlowNodeUiMeta, FlowTurnDef, NodePosition, StepId,
        };

        let make_node = |id: &str, kind: NodeKind, ui_meta: Option<FlowNodeUiMeta>| FlowNode {
            id: NodeId::from(id),
            label: id.to_owned(),
            kind,
            inputs: Vec::new(),
            outputs: Vec::new(),
            position: NodePosition { x: 0.0, y: 0.0 },
            ui_meta,
        };
        let base_graph = |nodes: Vec<FlowNode>, turns: Vec<FlowTurnDef>| FlowGraph {
            id: FlowId::from("flw_test"),
            name: "Neutral Flow".to_owned(),
            description: String::new(),
            nodes,
            edges: Vec::new(),
            ui_meta: Some(FlowGraphUiMeta {
                turns,
                ..Default::default()
            }),
        };

        let code_agent = sample_agent(
            "agt_writer",
            "Writer",
            "ClaudeCode",
            "claude-sonnet-4-6",
            None,
            OutputContract::Code {
                check_command: None,
            },
        );
        let text_agent = sample_agent(
            "agt_notes",
            "Notes",
            "ClaudeCode",
            "claude-sonnet-4-6",
            None,
            OutputContract::Text {
                expected_files: vec!["notes.md".to_owned()],
            },
        );
        let agents = BTreeMap::from([
            (code_agent.id.clone(), code_agent),
            (text_agent.id.clone(), text_agent),
        ]);
        let empty_disabled = BTreeSet::new();

        // 1. Declarative step declaring OutputKind::Code
        let step_code = base_graph(
            vec![make_node(
                "n_text",
                NodeKind::Agent {
                    agent_id: Some(AgentId::from("agt_notes")),
                    overrides: None,
                    output_globs: Vec::new(),
                    required_output: None,
                },
                None,
            )],
            vec![FlowTurnDef {
                wait_for_me: None,
                segment: None,
                after_cadence: None,
                inputs: None,
                allow_subflow: None,
                allow_off_round_consults: None,
                question_policy: None,
                id: StepId::from("step_1"),
                order_index: 1,
                title: "Build".to_owned(),
                description: String::new(),
                output_name: None,
                output_kind: Some(OutputKind::Code),
                conversation_turns: None,
                gate: None,
                requires: None,
                app_tools: None,
                optional: None,
                parallel_fan_out: None,
                conversations_allowed: None,
                skippable_when: None,
                step_mode: None,
                prerequisite_outputs: None,
                max_parallel_cards: None,
                check_by: None,
                max_check_retries: None,
                protected_documents: None,
                forbid_protected_doc_edits: None,
            }],
        );
        assert!(flow_outputs_code(&step_code, &agents, &empty_disabled));

        // 2. Active Agent via profile OutputContract::Code, disabled via disabled_nodes
        let profile_code = base_graph(
            vec![make_node(
                "n_coder",
                NodeKind::Agent {
                    agent_id: Some(AgentId::from("agt_writer")),
                    overrides: None,
                    output_globs: Vec::new(),
                    required_output: None,
                },
                None,
            )],
            Vec::new(),
        );
        assert!(flow_outputs_code(&profile_code, &agents, &empty_disabled));
        assert!(!flow_outputs_code(
            &profile_code,
            &agents,
            &BTreeSet::from([NodeId::from("n_coder")])
        ));

        // 3. Agent with required_output == Some(Code) and override enabled == Some(false)
        let req_code = base_graph(
            vec![make_node(
                "n_req",
                NodeKind::Agent {
                    agent_id: Some(AgentId::from("agt_notes")),
                    overrides: Some(AgentOverride {
                        enabled: Some(false),
                        ..Default::default()
                    }),
                    output_globs: Vec::new(),
                    required_output: Some(OutputKind::Code),
                },
                None,
            )],
            Vec::new(),
        );
        assert!(!flow_outputs_code(&req_code, &agents, &empty_disabled));

        // 4. Agent turn_tasks output_kind == Some(Code)
        let turn_task_code = base_graph(
            vec![make_node(
                "n_tt",
                NodeKind::Agent {
                    agent_id: Some(AgentId::from("agt_notes")),
                    overrides: None,
                    output_globs: Vec::new(),
                    required_output: None,
                },
                Some(FlowNodeUiMeta {
                    turn_tasks: Some(vec![FlowNodeTurnTask {
                        turn_id: StepId::from("step_1"),
                        task_prompt: None,
                        output_kind: Some(OutputKind::Code),
                        position: None,
                        parent_loop_id: None,
                    }]),
                    ..Default::default()
                }),
            )],
            Vec::new(),
        );
        assert!(flow_outputs_code(&turn_task_code, &agents, &empty_disabled));

        // 5. Code node with writes_code / output_kind == Code, plus non-Code flow
        let code_node_graph = base_graph(
            vec![make_node(
                "n_script",
                NodeKind::Code {
                    language: CodeLanguage::Python,
                    script: "print('hi')".to_owned(),
                    output_kind: OutputKind::Data,
                    writes_code: true,
                    timeout_secs: 30,
                    env_names: Vec::new(),
                    reviewed: true,
                    data_fields: None,
                },
                None,
            )],
            Vec::new(),
        );
        assert!(flow_outputs_code(
            &code_node_graph,
            &agents,
            &empty_disabled
        ));
        assert!(!flow_outputs_code(
            &code_node_graph,
            &agents,
            &BTreeSet::from([NodeId::from("n_script")])
        ));

        let non_code = base_graph(
            vec![make_node(
                "n_notes",
                NodeKind::Agent {
                    agent_id: Some(AgentId::from("agt_notes")),
                    overrides: None,
                    output_globs: Vec::new(),
                    required_output: Some(OutputKind::Text),
                },
                None,
            )],
            Vec::new(),
        );
        assert!(!flow_outputs_code(&non_code, &agents, &empty_disabled));
    }

    #[test]
    fn validate_folderless_session_and_list_rag_strategies() {
        assert_eq!(validate_folderless_session(false, false), Ok(()));
        assert_eq!(validate_folderless_session(true, false), Ok(()));
        assert_eq!(validate_folderless_session(true, true), Ok(()));
        assert!(validate_folderless_session(false, true).is_err());

        let none_enabled = list_rag_strategies(false, false);
        assert_eq!(
            none_enabled
                .iter()
                .map(|s| s.id.as_str())
                .collect::<Vec<_>>(),
            vec!["none", "fts", "embeddings", "graph_rag"]
        );
        assert!(none_enabled[0].available && none_enabled[0].unavailable_reason.is_none());
        assert!(none_enabled[1].available && none_enabled[1].unavailable_reason.is_none());
        assert!(
            !none_enabled[2].available
                && none_enabled[2]
                    .unavailable_reason
                    .as_deref()
                    .is_some_and(|r| !r.is_empty())
        );
        assert!(
            !none_enabled[3].available
                && none_enabled[3]
                    .unavailable_reason
                    .as_deref()
                    .is_some_and(|r| !r.is_empty())
        );

        let all_enabled = list_rag_strategies(true, true);
        assert!(
            all_enabled
                .iter()
                .all(|s| s.available && s.unavailable_reason.is_none())
        );
    }

    #[test]
    fn step_documents_of_record_reads_only_the_steps_own_agents() -> Result<(), serde_json::Error> {
        let text = |files: &[&str]| OutputContract::Text {
            expected_files: files.iter().map(|f| (*f).to_owned()).collect(),
        };
        let agents = [
            sample_agent(
                "agt_spec",
                "Spec",
                "ClaudeCode",
                "m",
                None,
                text(&["docs/spec.md"]),
            ),
            sample_agent(
                "agt_notes",
                "Notes",
                "ClaudeCode",
                "m",
                None,
                text(&["notes.md"]),
            ),
        ];
        let binding = |agent: &str, step: &str| {
            serde_json::from_value::<FlowAgentBindingDef>(serde_json::json!({"node_id": agent,
                "label": agent, "agent_id": agent, "turn_id": step,
                "position": {"x": 0.0, "y": 0.0}}))
        };
        let bindings = [
            binding("agt_spec", "spec")?,
            binding("agt_notes", "build")?,
            binding("agt_missing", "spec")?,
        ];
        assert_eq!(
            step_documents_of_record(&bindings, &StepId::from("spec"), &agents),
            vec!["docs/spec.md".to_owned()]
        );
        Ok(())
    }

    /// The project's binding for the graph's flow puts its agent on each assigned node, keeping
    /// the node's overrides; an unassigned node keeps its agent; an assignment naming an agent
    /// that does not exist is put as it is (the binder reports it); another flow's binding and
    /// no binding change nothing.
    #[test]
    fn apply_slot_assignments_puts_the_assigned_agent_on_each_assigned_node() {
        use flow_contracts::{AgentOverride, FlowId, FlowNode, NodePosition};
        let overrides = Some(AgentOverride {
            model: Some("own-model".to_owned()),
            ..AgentOverride::default()
        });
        let node = |id: &str, agent: &str| FlowNode {
            id: NodeId::from(id),
            label: id.to_owned(),
            kind: NodeKind::Agent {
                agent_id: Some(AgentId::from(agent)),
                overrides: overrides.clone(),
                output_globs: Vec::new(),
                required_output: None,
            },
            inputs: Vec::new(),
            outputs: Vec::new(),
            position: NodePosition { x: 0.0, y: 0.0 },
            ui_meta: None,
        };
        let graph = FlowGraph {
            id: FlowId::from("flw_bound"),
            name: "Bound".to_owned(),
            description: String::new(),
            nodes: vec![
                node("assigned", "agt_authored"),
                node("unassigned", "agt_authored"),
                node("ghost", "agt_authored"),
            ],
            edges: Vec::new(),
            ui_meta: None,
        };
        let binding = |flow: &str| ProjectFlowBinding {
            project_id: ProjectId::from("prj_01TESTPROJECT00000000000000"),
            flow_template_id: FlowTemplateId::new(flow),
            slot_assignments: HashMap::from([
                ("assigned".to_owned(), AgentId::from("agt_project")),
                ("ghost".to_owned(), AgentId::from("agt_does_not_exist")),
            ]),
            updated_at_utc_ms: 1,
        };
        let agents_of = |g: &FlowGraph| {
            (g.nodes.iter())
                .filter_map(|n| {
                    let NodeKind::Agent {
                        agent_id,
                        overrides,
                        ..
                    } = &n.kind
                    else {
                        return None;
                    };
                    Some((
                        n.id.as_str().to_owned(),
                        agent_id.clone(),
                        overrides.clone(),
                    ))
                })
                .collect::<Vec<_>>()
        };
        let authored = agents_of(&graph);
        let with =
            |id: &str, agent: &str| (id.to_owned(), Some(AgentId::from(agent)), overrides.clone());
        // (bindings, the binding applied, each node's agent after)
        let bound = [binding("flw_other"), binding("flw_bound")];
        let cases: [(&[ProjectFlowBinding], Option<&str>, Vec<_>); 3] = [
            (
                &bound,
                Some("flw_bound"),
                vec![
                    with("assigned", "agt_project"),
                    with("unassigned", "agt_authored"),
                    with("ghost", "agt_does_not_exist"),
                ],
            ),
            (&bound[..1], None, authored.clone()),
            (&[], None, authored),
        ];
        for (bindings, applied, want) in cases {
            let mut g = graph.clone();
            let got = apply_slot_assignments(&mut g, bindings);
            let got = got.map(|b| b.flow_template_id.as_str());
            assert_eq!((got, agents_of(&g)), (applied, want), "{bindings:?}");
        }
    }

    #[test]
    fn compose_origin_labeled_prompts_emits_rendered_text_and_all_origin_records()
    -> Result<(), serde_json::Error> {
        use flow_contracts::{PromptPartOrigin as O, PromptSection as S, SessionCard};

        use crate::{CardHolder, ConsultablePeer};

        let project = sample_project("## Global rules\n- Keep pure logic in flow-engine.\n");
        let card: SessionCard = serde_json::from_value(serde_json::json!({
            "id": "crd_C1", "session_id": "ses_01TEST", "code": "C-1",
            "title": "Build inspector", "brief": "Render origin chips.",
            "acceptance_criteria": "All origins visible.", "column": "InProgress",
            "group_name": null, "tags": [], "depends_on_codes": [],
            "assigned_agent_name": null, "author_name": "Planner",
            "round": 1, "iteration": 1, "max_iterations": 3, "size": "S",
            "branch_name": null, "commits_count": 0, "passed_qa_first_try": false,
            "sent_back_count": 0, "total_tokens": 0, "updated_at_utc_ms": 0
        }))?;
        let vars = HashMap::from([("project.name", project.name.clone())]);
        let contract = OutputContract::Text {
            expected_files: vec!["docs/report.md".to_owned()],
        };
        let peers = [ConsultablePeer {
            name: "Architect",
            purpose: Some("API shape"),
            remaining_messages: 2,
        }];
        let input = InvocationPromptInput {
            agent_system_prompt: "  Write clear technical specs.  ",
            agent_name: Some("  Frontend Dev "),
            project: &project,
            attached_rules: &[("design-rules", "Follow OKLCH tokens.")],
            library_skills: &[("tdd", "Add focused unit tests.")],
            plugin_context: &[("docs/index", "Schema v2 is active.")],
            pinned_files: &[],
            is_orchestrator: false,
            include_pinned_context: true,
            is_trial_run: false,
            main_prompt: "Complete the task for {{project.name}}.",
            vars: &vars,
            effective_brief: Some("Handoff notes from architecture review."),
            card: Some(CardHolder {
                card: &card,
                first_holder: false,
            }),
            consultable_peers: &peers,
            output_contract: &contract,
            owner_routes: &[],
        };

        let composed = compose_origin_labeled_prompts(
            &input,
            Some("  Architect "),
            Some(("  Backend Dev ", "  Which field name should we emit?  ")),
        );

        let got: Vec<_> = composed
            .parts
            .iter()
            .map(|p| (p.section, p.origin, p.source.as_deref()))
            .collect();
        assert_eq!(
            got,
            vec![
                (S::System, O::AgentSystem, Some("Frontend Dev")),
                (S::System, O::ProjectInstruction, Some("Prometheon")),
                (S::System, O::ProjectFolders, Some("2 linked folders")),
                (S::System, O::SkillsAndRules, Some("design-rules")),
                (S::System, O::LibrarySkills, Some("tdd")),
                (S::Main, O::PluginContext, Some("docs/index")),
                (S::Main, O::MainTemplate, Some("Frontend Dev")),
                (S::Main, O::HandoffBrief, Some("Architect")),
                (S::Main, O::CardContext, Some("C-1")),
                (S::Main, O::PeerQuestion, Some("Backend Dev")),
                (S::Main, O::RuntimeFooter, None),
            ]
        );
        assert_eq!(composed.parts, composed.bundle.to_prompt_part_records());
        let join = |sec| {
            composed
                .parts
                .iter()
                .filter(|p| p.section == sec)
                .map(|p| p.content.as_str())
                .collect::<Vec<_>>()
                .join("\n\n")
        };
        assert_eq!(composed.system_prompt, join(S::System));
        assert_eq!(composed.main_prompt, join(S::Main));
        assert!(composed.parts.iter().all(|p| !p.truncated
            && p.blob_hash.is_none()
            && p.size_bytes == u64::try_from(p.content.len()).ok()));

        // Blank peer question is omitted, blank brief source clears source, trial omits library skills.
        let trial_input = InvocationPromptInput {
            is_trial_run: true,
            ..input
        };
        let trial = compose_origin_labeled_prompts(&trial_input, Some("   "), Some(("Peer", "  ")));
        assert!(
            !trial
                .parts
                .iter()
                .any(|p| matches!(p.origin, O::LibrarySkills | O::PeerQuestion))
        );
        let brief_src = trial
            .parts
            .iter()
            .find(|p| p.origin == O::HandoffBrief)
            .and_then(|p| p.source.as_deref());
        assert_eq!(brief_src, None);
        Ok(())
    }

    /// A node that is off in the flow file is shown as an optional slot: binding the team with
    /// no agent for it leaves that slot valid, while every slot that runs still needs one.
    #[test]
    fn a_slot_whose_node_is_off_in_the_file_is_shown_but_not_required() -> Result<(), String> {
        let text = include_str!("../../../definitions/flows/tpl_software_factory.json");
        let config: FlowConfigFile = serde_json::from_str(text).map_err(|e| e.to_string())?;
        let tpl = flow_template_from_config(&config, &HashMap::new());
        let off: Vec<&str> = (tpl.role_slots.iter())
            .filter(|s| !s.required)
            .map(|s| s.slot_key.as_str())
            .collect();
        assert_eq!(off, ["agent-breaker"]);
        let eval = evaluate_flow_binding(&tpl, &HashMap::new(), &HashMap::new(), &[], false);
        for slot in &eval.slot_readiness {
            let optional = off.contains(&slot.slot_key.as_str());
            assert_eq!(slot.valid, optional, "{}", slot.slot_key);
            assert_eq!(slot.issues.is_empty(), optional, "{}", slot.slot_key);
        }
        Ok(())
    }
}
