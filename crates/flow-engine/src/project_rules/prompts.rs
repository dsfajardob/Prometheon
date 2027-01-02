//! System prompt composition, brief attachment formatting, and prompt template rendering.

use std::{
    collections::{BTreeMap, HashMap},
    fmt::Write as _,
    path::Path,
};

use flow_contracts::{
    AvailableRoutesResponse, Blake3Hash, ComposedPromptBundle, ComposedPromptPart,
    ComposedSystemPrompt, FlowGraph, FlowValue, FolderAccessMode, NodeId, NodeKind, OutputKind,
    Project, PromptPartOrigin, PromptPartRecord, ports,
};

use crate::{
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

pub(super) fn compose_system_prompt_inner(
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
    let agent_source = crate::flow_context::non_empty_trimmed(input.agent_name).map(str::to_owned);
    let project_source = crate::flow_context::non_empty_trimmed(Some(input.project.name.as_str()))
        .map(str::to_owned);
    let brief_source =
        crate::flow_context::non_empty_trimmed(brief_source_agent).map(str::to_owned);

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
                source: crate::flow_context::non_empty_trimmed(Some(asking_agent_name))
                    .map(str::to_owned),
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

pub(super) fn render_project_folders_summary(
    project: &Project,
    root_override: Option<&Path>,
) -> String {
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
pub(super) fn brief_with_attachments(
    brief: &str,
    files: &[BriefAttachment],
    reads_images: bool,
) -> String {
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
