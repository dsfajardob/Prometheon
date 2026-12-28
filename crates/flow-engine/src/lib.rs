#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! Flow graph validator, pure loop-breaker evaluator, and actor-driven async
//! cyclic execution engine.

pub mod activity_calendar;
pub mod agent_binding;
pub mod agent_profile_rules;
pub mod agent_score;
pub mod art_direction;
pub mod artifact_rules;
pub mod asset_collection;
pub mod asset_measures;
pub mod asset_paths;
pub mod asset_probe;
pub mod asset_templates;
pub mod asset_worker;
pub mod attention;
pub mod backup_rules;
pub mod branch_gate;
pub mod break_rules;
pub mod builder_draft;
pub mod cas_pictures;
pub mod catalog_rules;
pub mod clean_code;
pub mod code_output;
pub mod concurrency_queue;
pub mod conditions;
pub mod consultations;
pub mod consumption;
pub mod context_files;
pub mod coordinator;
pub mod custom_program;
pub mod custom_turns;
pub mod dashboard_pins;
pub mod default_cli;
pub mod diagnostics_rules;
pub mod disabled_effects;
pub mod disclaimer_rules;
pub mod documents_sync;
pub mod env_filter;
pub mod executors;
pub mod expr;
pub mod extension_pack;
pub mod fallback;
pub mod flow_context;
pub mod flow_engine_class;
pub mod flow_overview;
pub mod flow_portability;
pub mod flow_tree_bundle;
pub mod flow_validation;
pub mod folder_rules;
pub mod git_identity;
pub mod handover;
pub mod invocation_rules;
pub mod lab_scoring;
pub mod language_pack;
pub mod library_inject;
pub mod library_scan;
pub mod local_models;
pub mod loop_eval;
pub mod loop_guard;
pub mod media_review;
pub mod mixed_flow;
pub mod orphan_reaper;
pub mod output_checks;
pub mod overrides;
pub mod plan_meter;
pub mod plugin_enablement;
pub mod plugin_manifest;
pub mod plugin_notice;
pub mod preferences;
pub mod preview_policy;
pub mod pricing;
pub mod project_dashboard;
pub mod project_rules;
pub mod prompt_accounting;
pub mod prompt_composer;
pub mod prompt_history;
pub mod prompt_lab;
pub mod question_rules;
pub mod replay_keys;
pub mod retention_rules;
pub mod review_comments;
pub mod run_processes;
pub mod sanitize;
pub mod secret_mask;
pub mod secret_mask_json;
pub mod session_compare;
pub mod session_engine;
pub mod session_summary;
pub mod spec_rules;
pub mod storage_compat;
pub mod sub_runs;
pub mod subflow_validation;
pub mod template_instantiate;
pub mod test_results;
pub mod theme_compile;
pub mod theme_contract;
pub mod theme_contrast;
pub mod theme_effects;
pub mod theme_frames;
pub mod theme_pack;
pub mod theme_raw_css;
pub mod theme_sketch;
pub mod theme_values;
pub mod timeline;
pub mod timeline_replay;
pub mod trial_flow;
pub mod triggers;
pub mod usage_rules;
pub mod validator;
pub mod version_diff;

pub use agent_binding::{
    authored_graph, authored_graph_from_json, bind_agent_nodes, detected_binaries, detected_binary,
    invocation_sub_agents, resolve_agent,
};
pub use agent_score::{
    AgentRunSample, MIN_RUNS_FOR_STATS, agent_level_scale_tiers, compute_agent_level,
    compute_agent_performance_record, compute_tightest_plan_health,
};
pub use artifact_rules::{
    ARTIFACT_DB_MAX_BYTES, is_safe_inline_mime, passive_mime, truncate_for_db_utf8,
    validate_artifact_filter,
};
pub use backup_rules::{
    BackupValidationError, RestoreTargetContext, is_daily_backup_due, validate_backup_manifest,
};
pub use builder_draft::{
    BuilderAtomicSavePlan, BuilderDraftError, BuilderDraftPatch, BuilderPreviewContext,
    BuilderSavedAgentPayload, BuilderSavedFlowPayload, BuilderValidationContext,
    ExistingTargetMeta, apply_draft_patches, apply_snapshot_patches, build_atomic_save_plan,
    compute_draft_preview, draft_agent_to_provisional_profile, revert_before_message,
    undo_draft_to_step, validate_builder_draft,
};
pub use catalog_rules::{
    AgentModelRef, HarnessCatalogView, active_catalog_models, compute_catalog_refresh_diff,
    compute_harness_catalog_refresh_diff, find_agent_configs_with_removed_models,
    find_agent_profiles_with_removed_models, find_agents_with_removed_models, merge_catalog_layers,
    merge_harness_catalog,
};
pub use clean_code::{
    PathChange, effective_clean_code_patterns, evaluate_added_paths, parse_clean_code_defaults,
    propose_gitignore,
};
pub use code_output::{ParsedCodeOutput, parse_code_output};
pub use concurrency_queue::{
    Admitted, ConcurrencyQueueState, EnqueueOutcome, QueuePosition, QueueTicket,
};
pub use consultations::{
    ConsultPermit, ConsultRefusal, ConsultRequest, ConsultablePeer, DEFAULT_MAX_CONSULTS,
    DEFAULT_TALK_MAX_MESSAGES, MAX_CONSULT_DEPTH, ResolvedTalkLine, check_consultation_guards,
    format_talk_roster, resolve_talk_line,
};
pub use coordinator::{
    CoordinatorConfig, CoordinatorServices, EngineError, FlowCoordinator, NoopEventSink,
    RunExecutionReport, compute_folder_result_branches, compute_result_branches,
    loop_body_nodes_map,
};
pub use custom_program::{
    CustomProgramUsage, ParsedCustomProgramOutput, ParsedPythonAgentDeclaration,
    RESERVED_PROTOCOL_KEYS, detect_python_framework, has_breaking_contract_diff,
    is_valid_env_var_name, parse_custom_program_stdout, parse_python_agent_declaration,
};
pub use dashboard_pins::{
    DashboardPinError, PinBackfillResult, ROUND_SECONDS_PIN, ROUND_TOKENS_PIN, RetentionResult,
    RoundExtractionInput, RoundOutputSample, UNPINNED_KPI_RETENTION_ROUNDS,
    available_unpinned_kpis, extract_round_dashboard_points, infer_value_kind,
    min_retained_unpinned_round, pin_metric_with_backfill, prune_unpinned_points,
    resolve_field_path, value_kind_for_data_field,
};
pub use default_cli::resolve_default_cli;
pub use disabled_effects::{bypass_disabled_nodes, predict_disabled_node_effects};
pub use disclaimer_rules::{
    disclaimer_status, is_disclaimer_accepted, parse_disclaimer_definition,
};
pub use documents_sync::{
    DocumentFileFacts, DocumentSkipReason, DocumentSyncBlock, DocumentSyncPlan, DocumentWrite,
    SkippedDocument, document_target_path, plan_document_sync, resolve_documents_folder,
};
pub use executors::{
    AgentExecutor, DefaultNodeExecutorRegistry, FlowGateRequest, GateExecutor, GateHook,
    InputExecutor, LeaseTrackingWorktreeDriver, LoopControllerExecutor, NodeKindKey,
    RouterExecutor, RunFolder, RunGates, StartExecutor, UnregisteredNodeKindError,
    format_unregistered_executor_errors, validate_registered_executors, wait_for_me_steps,
};
pub use expr::{Expr, eval_expr, eval_when, parse_expr};
pub use extension_pack::{
    PackTextProblem, check_pack_manifest_text, extension_compatibility, is_safe_pack_file_name,
    is_windows_device_name, pack_notice_hash, parse_core_version, parse_running_core_version,
};
pub use fallback::{
    FallbackAction, FallbackChoice, FallbackContext, FallbackHarnessFacts, FallbackNeeds,
    FallbackSignal, LimitHit, LimitHold, LimitWhy, compute_backoff_next_try,
    decide_fallback_action, merge_concurrent_limit_hit, validate_fallback_entries,
};
pub use flow_engine_class::{TurnRoundFlowEngine, default_flow_engine};
pub use flow_overview::build_flow_overview;
pub use flow_portability::{
    collect_secret_pattern_hits, has_secret_line_marker, prepare_flow_export,
    quarantine_imported_flow, quarantine_imported_graph,
};
pub use flow_tree_bundle::{
    BundledFlowImportPlan, PlannedBundledFlow, build_flow_tree_bundle, compute_flow_use_counts,
    plan_bundled_flow_import,
};
pub use flow_validation::{
    ValidationContext, validate_flow_diagnostics, validate_step_diagnostics,
};
pub use folder_rules::{
    EXCESSIVE_PATH_LEN, FolderPreflightFacts, LOW_DISK_FAIL_MB, LOW_DISK_WARN_MB,
    PartialGroupSelectionWarning, evaluate_folder_preflight, find_partial_group_selections,
    validate_card_folder_scope, validate_ignored_files_to_copy, validate_linked_card_groups,
};
pub use git_identity::{
    GitConfigEntry, differs_from_global, identity_commands, identity_source, missing_git_identity,
    parse_config_listing, parse_ident, resolve_git_identity,
};
pub use lab_scoring::{
    MIN_SCORED_CASES, RUBRIC_PASS_SCORE, check_rubric_reading, rubric_criteria, score_experiment,
    validate_rubric,
};
pub use language_pack::{
    LanguagePackInstallFiles, check_language_catalog, check_language_pack_file_size,
    check_language_pack_sizes, effective_language_catalog, is_safe_language_tag,
    is_safe_message_key, language_catalog_hash, language_pack_install_files, language_pack_notice,
    message_placeholders, read_language_pack_json, validate_language_manifest,
};
pub use library_inject::{
    AssembledLibraryInjection, LibraryInjectionItem, PluginRunContext, adds_hidden_char,
    assemble_library_injection, label_plugin_skill_parts,
};
pub use library_scan::*;
pub use local_models::{
    LOCAL_MODEL_PREFIX, LocalServerUrlError, classify_openai_models_response,
    find_agents_blocked_by_local_server, validate_local_server_url,
};
pub use loop_eval::evaluate_loop_break;
pub use loop_guard::{
    DEFAULT_CYCLE_REPEAT_THRESHOLD, GuardSignal, GuardVerdict, LoopGuardSettings, LoopGuardTracker,
    default_polling_tools,
};
pub use media_review::{
    MediaBriefContext, MediaCommentAssetInfo, ReportAssetInput, build_report_asset_manifest,
    encode_base64, format_media_anchor, format_timestamp_ms, is_passive_raster_image_mime,
    validate_media_anchor,
};
pub use orphan_reaper::{classify_tracked_process, command_basename};
pub use output_checks::{
    AnyOutputCheck, AssetOutputCheck, CardsOutputCheck, CodeOutputCheck, DataOutputCheck,
    TextOutputCheck, VerdictOutputCheck, contract_met, output_check_for, verdict_approval,
};
pub use overrides::{
    ProjectAgentChanges, RunAgentChanges, node_agent_layers, resolve_agent_settings,
};
pub use plugin_enablement::{
    InstalledPluginInput, PluginLayerInputs, PluginOverrides, invalid_plugin_settings,
    resolve_effective_plugins,
};
pub use plugin_manifest::{
    PluginManifestError, SUPPORTED_PLUGIN_SCHEMA_VERSIONS, build_trust_review,
    check_plugin_compatibility, diff_trust_reviews, trust_review_hash, validate_plugin_manifest,
};
pub use plugin_notice::{
    plugin_notice_text_problem, plugin_third_party_notice, requested_host_grants,
};
pub use preferences::{MAX_DISPLAY_NAME_CHARS, resolve_preferences, validate_preferences};
pub use preview_policy::{
    MAX_ACTIVE_PREVIEWS_TOTAL, MAX_PREVIEWS_PER_WORKTREE, PREVIEW_IDLE_TIMEOUT_MS, PreviewRefusal,
    PreviewStartDecision, accept_proposed_preview_command, build_loopback_preview_url,
    expired_preview_ids, is_preview_active, validate_preview_start,
};
pub use project_dashboard::{
    MeasureSources, bucket_starts, dashboard_csv, session_measures, split_series, tile_view,
};
pub use project_rules::{
    CLEAN_REPO_FOOTER, CORE_INSTRUCTION_WARN_CHARS, ComposedInvocationPrompts,
    DEFAULT_INSTRUCTION_HEADINGS, FlowBindingEvaluation, ResolvedFallbacks,
    SUPPORTED_PROMPT_VARIABLES, bind_flow_config, bind_flow_graph, compose_origin_labeled_prompts,
    compose_system_prompt, compose_system_prompt_for_output,
    compose_system_prompt_with_runtime_parts, compose_system_prompt_with_skills,
    estimate_token_count, evaluate_flow_binding, flow_outputs_code, flow_template_from_config,
    is_effectively_empty_instruction, is_safe_relative_path, list_rag_strategies,
    render_agent_main_prompt, resolve_agent_fallbacks, validate_agent_profile_fields,
    validate_asset_output_subdir, validate_folderless_session, validate_project_settings,
};
pub use prompt_accounting::{
    aggregate_prompt_source_shares, categorize_prompt_part, measure_prompt_bundle,
    merge_prompt_source_shares, split_main_template,
};
pub use prompt_composer::{
    CardHolder, InvocationPromptInput, compose_invocation_prompt, extract_edge_handoff,
};
pub use prompt_lab::{
    BlindJudgePrompt, LabPlanStep, LabPreflightInput, LabRefusal, baseline_agent,
    build_lab_execution_plan, compute_lab_preflight, estimate_cost_usd, prepare_blind_judge_prompt,
    resolve_variant_agent, unblind_judge_verdict,
};
pub use question_rules::{
    AcceptedAsking, NO_PROSE_QUESTIONS_RULE, QuestionInputError, answers_part,
    effective_question_policy, is_ask_user_enabled, question_cap, question_dedup_key,
    question_instructions, validate_and_dedup_questions, validate_question_answer,
};
pub use replay_keys::{
    HANDOFF_INLINE_MAX_CHARS, HandoffPayload, RecordedOutput, handoff_hash, lookup_reusable_output,
    plan_reuse, prepare_handoff_payload,
};
pub use review_comments::{open_comments_brief, open_comments_brief_with_media, reanchor_comments};
pub use run_processes::{DEFAULT_PROCESS_KINDS, ProcessKindRow, describe_process};
pub use sanitize::{
    ENV_VALUE_MARK, HOME_MARK, MIN_ENV_VALUE_LEN, RedactionContext, redact_json, redact_text,
    resolve_import_collision_name,
};
pub use secret_mask::{MaskedStream, SECRET_REMOVED_MARK, mask_secrets};
pub use secret_mask_json::{mask_json_text, mask_json_value, mend_masked_json};
pub use session_engine::gates::{
    GateConflictError, evaluate_gate_decision, pick_checkpoint, review_feeders,
    send_back_checkpoints,
};
pub use session_engine::launch::{
    PreflightFacts, build_turns_from_flow, compute_launch_defaults, derive_session_title,
    effective_disabled_nodes, evaluate_session_preflight, off_by_flow_design, skipped_step_ids,
};
pub use session_engine::resolve_agent::{resolve_agent_with_snapshot, snapshot_from_agent_config};
pub use session_summary::{SummarySources, render_summary_markdown, summarize_session};
pub use spec_rules::{
    DEFAULT_SPEC_DOC_PATH, SpecRevisionPlan, compute_spec_progress, compute_spec_version_diff,
    is_manual_card_author, is_replaceable_generated_card, map_spec_documents_for_session,
    normalize_spec_doc_path, plan_spec_revision, validate_spec_documents,
};
pub use storage_compat::{
    PRE_MIGRATION_BACKUPS_KEPT, PreMigrationBackup, SchemaCompatibility,
    evaluate_schema_compatibility, overlay_json_value, select_backups_to_prune,
};
pub use sub_runs::{
    SUB_RUN_MAX_DEPTH, SUB_RUN_TEXT_MAX_BYTES, SUB_RUN_TOOL_CALLS_KEPT,
    SUB_RUNS_MAX_PER_INVOCATION, SubAgentReconciliation, SubRunChange, SubRunFold,
    join_sub_agent_usage, reconcile_sub_agent_usage, session_sub_agent_share, started_while_off,
};
pub use template_instantiate::{
    PlannedAgentCreation, PlannedTemplateInstantiation, TemplateInstantiateError,
    TemplateInstantiationInput, plan_template_instantiation,
};
pub use test_results::{
    ParsedTestOutput, compute_test_delta, format_test_delta, parse_test_output,
};
pub use timeline::{
    PERSON_LANE, TimelineSources, progress_of, project_session_timeline, project_turn_line,
    turn_facts,
};
pub use timeline_replay::{project_card_timeline, project_replay};
pub use trial_flow::{TRIAL_AGENT_NODE_ID, trial_flow};
pub use triggers::{
    DayZones, TriggerFireDecision, TriggerFireFacts, TriggerRenderContext, TriggerRuleError,
    ZoneOffsets, call_idempotency_key, compute_next_fire_times, detect_missed_runs,
    evaluate_trigger_fire, file_idempotency_key, local_time_to_utc, render_trigger_input,
    render_trigger_launch, schedule_idempotency_key, validate_trigger_config,
};
pub use validator::{
    hands_on_within_round, plain_run_waits_forever, validate_authored_flow, validate_conditions,
    validate_flow,
};

pub mod lab_review;
pub use lab_review::{
    ReviewDigest, ReviewSnapshot, build_experiment_digest, build_review_digest,
    compute_review_preflight, prepare_review_prompt,
};

pub mod lab_proposals;
pub use lab_proposals::{
    ImpactSample, PatchedDefinition, ProposalDraft, ProposalRefusal, apply_proposal,
    compute_proposal_impact, parse_and_validate_proposals, render_proposal_diff, revert_proposal,
    target_value,
};

pub mod chat_rules;
pub use chat_rules::{
    ChatInputError, chat_limits, chat_mention_targets, default_chat_id, default_chat_thread,
    resolve_chat_route, scrub_agent_chat_text, session_of_default_chat,
    validate_chat_message_input,
};

pub mod coordinator_rules;
pub use coordinator_rules::{
    COORDINATOR_QUOTE_MAX_CHARS, COORDINATOR_STATE_MAX_CHARS, CardsProducingStep,
    ResolvedCoordinator, ToolServerRule, build_coordinator_prompt,
    check_coordinator_session_eligibility, coordinator_attribution, coordinator_commands_in_order,
    find_cards_producing_step, forbidden_action_direction, read_only_reply,
    resolve_coordinator_profile, resolve_responder_profile, validate_coordinator_commands,
    validate_coordinator_settings,
};
