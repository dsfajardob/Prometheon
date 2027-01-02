//! Pure project rules: prompt composition, agent/settings validation, flow binding, and fallbacks.

mod binding;
mod prompts;
mod settings;
mod validation;

pub use binding::{
    FlowBindingEvaluation, apply_slot_assignments, bind_flow_config, bind_flow_graph,
    evaluate_flow_binding, flow_template_from_config,
};
pub use flow_contracts::is_safe_relative_path;
pub use prompts::{
    BriefAttachment, CLEAN_REPO_FOOTER, CORE_INSTRUCTION_WARN_CHARS, ComposedInvocationPrompts,
    DEFAULT_INSTRUCTION_HEADINGS, HANDED_BACK_HEADING, SUPPORTED_PROMPT_VARIABLES,
    attach_files_to_briefs, compose_origin_labeled_prompts, compose_system_prompt,
    compose_system_prompt_for_output, compose_system_prompt_with_runtime_parts,
    compose_system_prompt_with_skills, estimate_token_count, is_effectively_empty_instruction,
    node_prompt_variables, owner_routes_part, render_agent_main_prompt, render_node_prompt,
};
pub(crate) use prompts::{HANDED_BACK_SLOT, render_template_with_lookup};
pub use settings::{
    ResolvedFallbacks, flow_outputs_code, list_rag_strategies, resolve_agent_fallbacks,
    step_documents_of_record, validate_folderless_session, validate_project_settings,
};
pub use validation::{validate_agent_profile_fields, validate_asset_output_subdir};

#[cfg(test)]
mod tests {
    use std::{
        collections::{BTreeMap, BTreeSet, HashMap},
        num::NonZeroU32,
        path::PathBuf,
        sync::Arc,
    };

    use flow_contracts::{
        AgentId, AgentInvocation, AgentProfile, AgentRuntimeConfig, AvailableRoutesResponse,
        Blake3Hash, CliHarnessBackend, ComposedPromptPart, DEFAULT_CORE_INSTRUCTION, EffortId,
        FlowAgentBindingDef, FlowConfigFile, FlowGraph, FlowNode, FlowRoleSlot, FlowSlotEdge,
        FlowTemplate, FlowTemplateId, FlowValue, FolderAccessMode, GitSnapshot, HarnessCommandLine,
        HarnessDescriptor, HarnessDetection, HarnessId, HarnessModelDef, HarnessOverview,
        HarnessRegistry, InvocationBudgets, LinkedFolder, NodeId, NodeKind, OutputContract,
        OutputKind, Project, ProjectFlowBinding, ProjectId, ProjectSettings, PromptPartOrigin,
        StepId, ToolPermissions, ports,
    };

    use super::*;
    use crate::{InvocationPromptInput, overrides::RunAgentChanges, validate_flow};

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
                multi_agent: None,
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
            !uninstalled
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
                    program: None,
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
        let text = include_str!("../../../../definitions/flows/tpl_software_factory.json");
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
