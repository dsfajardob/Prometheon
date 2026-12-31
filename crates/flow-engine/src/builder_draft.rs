//! Pure Builder draft reducer, validation, preview diffing, conflict/permission extraction,
//! and atomic save-plan builder (zero I/O, `#![forbid(unsafe_code)]`).

use std::collections::{BTreeMap, BTreeSet};

use flow_contracts::{
    AgentBackingKind, AgentConfigFile, AgentId, AgentProfile, AgentRuntimeConfig, AgentUiMetadata,
    BuilderConflictChoice, BuilderDraft, BuilderDraftAgent, BuilderDraftFlow, BuilderDraftId,
    BuilderDraftSnapshot, BuilderDraftStep, BuilderElementRationale, BuilderMessage,
    BuilderMessageId, BuilderPermissionKind, BuilderProposedPermission, BuilderSaveConflict,
    BuilderSavePreview, BuilderSaveRequest, BuilderStepId, FlowConfigFile, FlowEngineBackend as _,
    FlowGraph, FlowId, HarnessDescriptor, HarnessDetection, HarnessId, HarnessOverview, LoginState,
    NodeId, OutputContract, ToolPermissions, ValidateFlowResponse, ValidationDiagnostic,
    ValidationSeverity, generate_prefixed_ulid,
};
use serde::Serialize;
use serde_json::{Value, json};
use thiserror::Error;

use crate::{
    TurnRoundFlowEngine,
    agent_profile_rules::validate_env_names,
    flow_validation::{ValidationContext, validate_flow_diagnostics},
    project_rules::validate_agent_profile_fields,
    subflow_validation::{subflow_given_warnings, validate_subflow_tree},
    version_diff::{diff_definitions, summarize_agent_diff, summarize_flow_diff},
};

#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum BuilderDraftError {
    #[error("step '{0}' not found")]
    StepNotFound(BuilderStepId),
    #[error("no snapshot before '{0}'")]
    MessageStepNotFound(BuilderMessageId),
    #[error("save blocked ({} error(s), {} conflict(s))", .validation_errors.len(), .unresolved_conflicts.len())]
    SaveBlocked {
        validation_errors: Vec<ValidationDiagnostic>,
        unresolved_conflicts: Vec<BuilderSaveConflict>,
    },
    #[error("flow '{0}': {1}")]
    FlowCompileFailed(FlowId, String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum BuilderDraftPatch {
    UpsertAgent(Box<BuilderDraftAgent>, Option<String>),
    RemoveAgent(AgentId),
    UpsertFlow(Box<BuilderDraftFlow>, Option<String>),
    RemoveFlow(FlowId),
    SetRationale(BuilderElementRationale),
    RemoveRationale(String, String),
}

#[derive(Clone, Debug)]
pub struct BuilderValidationContext<'a> {
    pub existing_agents: &'a BTreeMap<AgentId, AgentProfile>,
    pub harnesses: &'a BTreeMap<HarnessId, HarnessDescriptor>,
    pub installed_harnesses: &'a BTreeSet<HarnessId>,
    pub disabled_nodes: &'a BTreeSet<NodeId>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ExistingTargetMeta<T> {
    pub name: String,
    pub revision: u32,
    pub scope: String,
    pub config: Option<T>,
}

#[derive(Clone, Debug)]
pub struct BuilderPreviewContext<'a> {
    pub validation: BuilderValidationContext<'a>,
    pub existing_agent_configs: &'a BTreeMap<AgentId, ExistingTargetMeta<AgentConfigFile>>,
    pub existing_flow_configs: &'a BTreeMap<FlowId, ExistingTargetMeta<FlowConfigFile>>,
    pub declared_plugin_switches: &'a [(
        &'a flow_contracts::PluginId,
        &'a [flow_contracts::PluginAgentSwitchDef],
    )],
}

#[derive(Clone, Debug, PartialEq)]
pub struct BuilderSavedAgentPayload {
    pub agent_id: AgentId,
    pub config: AgentConfigFile,
    pub profile: AgentProfile,
    pub is_new: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BuilderSavedFlowPayload {
    pub flow_id: FlowId,
    pub config: FlowConfigFile,
    pub graph: FlowGraph,
    pub is_new: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BuilderAtomicSavePlan {
    pub draft_id: BuilderDraftId,
    pub agents: Vec<BuilderSavedAgentPayload>,
    pub flows: Vec<BuilderSavedFlowPayload>,
    pub skipped_targets: Vec<String>,
}

fn put_rat(rats: &mut Vec<BuilderElementRationale>, k: &str, id: &str, txt: Option<&str>) {
    rats.retain(|r| !(r.target_kind == k && r.target_id == id));
    if let Some(t) = txt.map(str::trim).filter(|s| !s.is_empty()) {
        rats.push(BuilderElementRationale {
            target_kind: k.into(),
            target_id: id.into(),
            rationale: t.into(),
        });
    }
}

#[must_use]
pub fn apply_snapshot_patches(
    snap: &BuilderDraftSnapshot,
    patches: &[BuilderDraftPatch],
) -> BuilderDraftSnapshot {
    use BuilderDraftPatch as P;
    let mut n = snap.clone();
    for p in patches {
        match p {
            P::UpsertAgent(a, r) => {
                n.agents.retain(|x| x.agent_id != a.agent_id);
                n.agents.push((**a).clone());
                if r.is_some() {
                    put_rat(
                        &mut n.rationales,
                        "agent",
                        a.agent_id.as_str(),
                        r.as_deref(),
                    );
                }
            }
            P::RemoveAgent(id) => {
                n.agents.retain(|a| &a.agent_id != id);
                put_rat(&mut n.rationales, "agent", id.as_str(), None);
            }
            P::UpsertFlow(f, r) => {
                n.flows.retain(|x| x.flow_id != f.flow_id);
                n.flows.push((**f).clone());
                if r.is_some() {
                    put_rat(&mut n.rationales, "flow", f.flow_id.as_str(), r.as_deref());
                }
            }
            P::RemoveFlow(id) => {
                n.flows.retain(|f| &f.flow_id != id);
                put_rat(&mut n.rationales, "flow", id.as_str(), None);
            }
            P::SetRationale(r) => put_rat(
                &mut n.rationales,
                &r.target_kind,
                &r.target_id,
                Some(&r.rationale),
            ),
            P::RemoveRationale(k, id) => put_rat(&mut n.rationales, k, id, None),
        }
    }
    n
}

fn draft_with_state(
    d: &BuilderDraft,
    current: BuilderDraftSnapshot,
    steps: Option<Vec<BuilderDraftStep>>,
    now: i64,
) -> BuilderDraft {
    BuilderDraft {
        id: d.id.clone(),
        chat_id: d.chat_id.clone(),
        current,
        steps: steps.unwrap_or_else(|| d.steps.clone()),
        edited_by_hand_pending_note: false,
        updated_at_utc_ms: now,
    }
}

#[must_use]
pub fn apply_draft_patches(
    d: &BuilderDraft,
    patches: &[BuilderDraftPatch],
    sid: BuilderStepId,
    mid: Option<BuilderMessageId>,
    lbl: impl Into<String>,
    now: i64,
) -> BuilderDraft {
    let cur = apply_snapshot_patches(&d.current, patches);
    let mut steps = d.steps.clone();
    steps.push(BuilderDraftStep {
        step_id: sid,
        message_id: mid,
        label: lbl.into(),
        snapshot: cur.clone(),
        created_at_utc_ms: now,
    });
    draft_with_state(d, cur, Some(steps), now)
}

pub fn undo_draft_to_step(
    d: &BuilderDraft,
    sid: &BuilderStepId,
    now: i64,
) -> Result<BuilderDraft, BuilderDraftError> {
    let s = d
        .steps
        .iter()
        .find(|s| &s.step_id == sid)
        .ok_or_else(|| BuilderDraftError::StepNotFound(sid.clone()))?;
    Ok(draft_with_state(d, s.snapshot.clone(), None, now))
}

pub fn revert_before_message(
    d: &BuilderDraft,
    msg: &BuilderMessage,
    now: i64,
) -> Result<BuilderDraft, BuilderDraftError> {
    if let Some(sid) = &msg.step_id_before {
        return undo_draft_to_step(d, sid, now);
    }
    let i = d
        .steps
        .iter()
        .position(|s| s.message_id.as_ref() == Some(&msg.id))
        .ok_or_else(|| BuilderDraftError::MessageStepNotFound(msg.id.clone()))?;
    let current = if i == 0 {
        BuilderDraftSnapshot::default()
    } else {
        d.steps[i - 1].snapshot.clone()
    };
    Ok(draft_with_state(d, current, None, now))
}

#[must_use]
pub fn draft_agent_to_provisional_profile(c: &AgentConfigFile, now: i64) -> AgentProfile {
    let runtime = if c.runtime_kind.as_deref() == Some("custom_program") {
        AgentRuntimeConfig::CustomProgram {
            source_path: c.source_path.as_deref().unwrap_or_default().trim().into(),
            approved_hash: c.approved_hash.clone(),
            recognized_framework: c.recognized_framework.clone(),
            enabled: c.custom_program_enabled.unwrap_or(false),
            library_item_id: c.library_item_id.clone(),
            entry_rel_path: c.entry_rel_path.clone(),
            declared_env_names: c.declared_env_names.clone(),
            declared_timeout_secs: c.declared_timeout_secs,
            model_hint: c.model_hint.clone(),
            declaration_hash: c.declaration_hash.clone(),
            declared_inputs: c.declared_inputs.clone(),
            declared_outputs: c.declared_outputs.clone(),
        }
    } else {
        AgentRuntimeConfig::CliHarness {
            provider: c.provider.clone(),
            model: c.model.trim().into(),
            effort: c.effort.clone(),
            system_prompt: c.system_prompt.clone(),
            main_prompt: c.main_prompt.clone(),
            tools: c.tools.clone(),
            asset_worker: None,
        }
    };
    let ui = AgentUiMetadata {
        category: c.category,
        stop_on_repeat: true,
        fallback_models: c.fallback_models.clone(),
        fallback_when_judging: c.fallback_when_judging,
        backing_kind: Some(c.backing_kind.unwrap_or(AgentBackingKind::ConfigFile)),
        harness_class: Some(c.harness_class.clone()),
        context_mode: c.context_mode,
        env_names: c.env_names.clone().or_else(|| c.declared_env_names.clone()),
        sort_index: c.sort_index,
        plugins: c.plugins.clone(),
        ..AgentUiMetadata::default()
    };
    AgentProfile {
        id: c.agent_id.clone(),
        project_id: None,
        name: c.name.trim().into(),
        role: c.role.trim().into(),
        avatar_cas_hash: None,
        runtime,
        output_contract: c.output_contract.clone(),
        budgets: c.budgets.clone(),
        ui_meta: Some(ui),
        created_at_utc_ms: now,
        updated_at_utc_ms: now,
        loop_guard: c.loop_guard,
        archived_at_utc_ms: None,
        deleted_at_utc_ms: None,
    }
}

fn diag(c: &str, m: String) -> ValidationDiagnostic {
    ValidationDiagnostic {
        severity: ValidationSeverity::Error,
        code: c.into(),
        message: m,
        node_id: None,
        edge_id: None,
        turn_id: None,
        loop_id: None,
    }
}

#[must_use]
pub fn validate_builder_draft(
    snapshot: &BuilderDraftSnapshot,
    ctx: &BuilderValidationContext<'_>,
) -> ValidateFlowResponse {
    let mut merged = ctx.existing_agents.clone();
    let ovs: Vec<_> = ctx
        .harnesses
        .values()
        .map(|d| HarnessOverview {
            descriptor: d.clone(),
            detection: HarnessDetection {
                harness_id: d.harness_id.clone(),
                installed: ctx.installed_harnesses.contains(&d.harness_id),
                resolved_path: None,
                version: None,
                login: LoginState::Unknown,
                checked_versions: None,
                checked_version_notice: None,
            },
        })
        .collect();
    let (mut errors, mut warnings) = (Vec::new(), Vec::new());

    for da in &snapshot.agents {
        let prof = draft_agent_to_provisional_profile(&da.config, 0);
        let lbl = if prof.name.is_empty() {
            da.agent_id.as_str()
        } else {
            prof.name.as_str()
        };
        if da.config.schema_version != flow_contracts::AGENT_FILE_SCHEMA_VERSION {
            errors.push(diag(
                "invalid_schema_version",
                format!("Agent '{lbl}' schema_version {}", da.config.schema_version),
            ));
        }
        if !da.config.harness_class.trim().is_empty()
            && let Some(d) = ctx.harnesses.get(&da.config.provider)
            && da.config.harness_class != d.harness_class
        {
            errors.push(diag(
                "harness_class_mismatch",
                format!("Agent '{lbl}' harness_class mismatch"),
            ));
        }
        for e in validate_agent_profile_fields(
            &prof.name,
            &prof.role,
            &prof.runtime,
            &prof.output_contract,
            &ovs,
        ) {
            let c = match (e.field.as_str(), e.code.as_str()) {
                ("runtime.model", "required") => "missing_agent_model",
                (_, "provider_not_installed") => "harness_not_installed",
                (_, c) => c,
            };
            errors.push(diag(c, format!("Agent '{lbl}': {}", e.message)));
        }
        for e in da
            .config
            .env_names
            .as_deref()
            .map(validate_env_names)
            .into_iter()
            .flatten()
        {
            errors.push(diag(&e.code, format!("Agent '{lbl}': {}", e.message)));
        }
        merged.insert(da.agent_id.clone(), prof);
    }
    let fctx = ValidationContext {
        agents: &merged,
        harnesses: ctx.harnesses,
        installed_harnesses: ctx.installed_harnesses,
        disabled_nodes: ctx.disabled_nodes,
    };
    // The flows of the draft, each under the id it is saved as, so a flow step finds a flow of
    // the same draft before any is saved.
    let drafts: Vec<std::borrow::Cow<'_, FlowConfigFile>> = snapshot
        .flows
        .iter()
        .map(|df| {
            if df.config.flow_id == df.flow_id {
                std::borrow::Cow::Borrowed(&df.config)
            } else {
                std::borrow::Cow::Owned(FlowConfigFile {
                    flow_id: df.flow_id.clone(),
                    ..df.config.clone()
                })
            }
        })
        .collect();
    let load = |id: &FlowId, _: Option<std::num::NonZeroU32>| {
        drafts.iter().map(AsRef::as_ref).find(|f| &f.flow_id == id)
    };
    for (df, flow) in snapshot.flows.iter().zip(&drafts) {
        match TurnRoundFlowEngine.compile_config_to_graph(&df.config) {
            Ok(g) => {
                let r = validate_flow_diagnostics(&g, &fctx);
                errors.extend(r.errors);
                warnings.extend(r.warnings);
            }
            Err(e) => errors.push(diag(
                "flow_compile_error",
                format!("Flow '{}': {e}", df.flow_id),
            )),
        }
        // A flow outside the draft is a saved one, checked when the draft is saved.
        let tree = validate_subflow_tree(flow.as_ref(), &load).into_iter();
        errors.extend(tree.filter(|d| d.code != "subflow_target_missing"));
        warnings.extend(subflow_given_warnings(flow.as_ref(), &load));
    }
    ValidateFlowResponse {
        valid: errors.is_empty(),
        errors,
        warnings,
    }
}

fn has_enabled_plugin_switch(
    plugins: Option<&BTreeMap<flow_contracts::PluginId, flow_contracts::PluginOverride>>,
    legacy: &flow_contracts::UnknownKeys,
    declared: &[(
        &flow_contracts::PluginId,
        &[flow_contracts::PluginAgentSwitchDef],
    )],
) -> bool {
    let in_plugins = plugins.into_iter().flatten().any(|(pid, ov)| {
        ov.switches.as_ref().is_some_and(|s| {
            s.0.iter().any(|(sid, &v)| {
                v && crate::plugin_enablement::switch_may_write(pid, sid, declared)
            })
        })
    });
    let in_legacy = legacy.iter().any(|(k, v)| {
        v.as_bool() == Some(true) && crate::plugin_enablement::legacy_switch_may_write(k, declared)
    });
    in_plugins || in_legacy
}

fn disable_plugin_switches(
    plugins: Option<&mut BTreeMap<flow_contracts::PluginId, flow_contracts::PluginOverride>>,
    legacy: &mut flow_contracts::UnknownKeys,
    declared: &[(
        &flow_contracts::PluginId,
        &[flow_contracts::PluginAgentSwitchDef],
    )],
) {
    if let Some(map) = plugins {
        for (pid, ov) in map.iter_mut() {
            if let Some(switches) = &mut ov.switches {
                for (sid, v) in &mut switches.0 {
                    if *v && crate::plugin_enablement::switch_may_write(pid, sid, declared) {
                        *v = false;
                    }
                }
            }
        }
    }
    legacy.retain(|k, v| {
        !(v.as_bool() == Some(true)
            && crate::plugin_enablement::legacy_switch_may_write(k, declared))
    });
}

fn extract_perms(
    snap: &BuilderDraftSnapshot,
    declared: &[(
        &flow_contracts::PluginId,
        &[flow_contracts::PluginAgentSwitchDef],
    )],
) -> Vec<BuilderProposedPermission> {
    use BuilderPermissionKind as P;
    let mut out = Vec::new();
    let mut add = |ok: bool, pfx: &str, t: (&str, &str, &str), pk: P| {
        let (slug, desc) = match pk {
            P::Shell => ("shell", "Run shell"),
            P::Edit => ("edit", "Edit files"),
            P::Web => ("web", "Web access"),
            P::PluginWriteSwitch => ("plugin_write_switch", "Plugin write switch"),
            P::CodeNode => ("code_node", "Code check"),
            P::CustomProgram => ("custom_program", "Custom program"),
        };
        let id = format!("{pfx}:{slug}");
        if ok && !out.iter().any(|x: &BuilderProposedPermission| x.id == id) {
            out.push(BuilderProposedPermission {
                id,
                target_kind: t.0.into(),
                target_id: t.1.into(),
                target_name: t.2.into(),
                permission: pk,
                description: desc.into(),
                approved: Some(false),
            });
        }
    };
    for a in &snap.agents {
        let (aid, pfx) = (a.agent_id.as_str(), format!("agent:{}", a.agent_id));
        let t = (
            "agent",
            aid,
            if a.config.name.trim().is_empty() {
                aid
            } else {
                a.config.name.trim()
            },
        );
        let code = matches!(&a.config.output_contract, OutputContract::Code { check_command: Some(c) } if !c.trim().is_empty())
            || a.config.runtime_kind.as_deref() == Some("code_node");
        let cust = a.config.runtime_kind.as_deref() == Some("custom_program")
            || a.config.custom_program_enabled == Some(true);
        for (ok, pk) in [
            (a.config.tools.shell, P::Shell),
            (a.config.tools.edit, P::Edit),
            (a.config.tools.web, P::Web),
            (
                has_enabled_plugin_switch(a.config.plugins.as_ref(), &a.config.extra, declared),
                P::PluginWriteSwitch,
            ),
            (code, P::CodeNode),
            (cust, P::CustomProgram),
        ] {
            add(ok, &pfx, t, pk);
        }
    }
    for f in &snap.flows {
        for n in &f.config.agents {
            let (tid, pfx) = (
                format!("{}:{}", f.flow_id, n.node_id),
                format!("flow:{}:{}", f.flow_id, n.node_id),
            );
            let t = ("flow_node", tid.as_str(), n.label.as_str());
            for ov in [&n.overrides, &n.override_patch].into_iter().flatten() {
                if let Some(tp) = &ov.tools {
                    for (ok, pk) in [(tp.shell, P::Shell), (tp.edit, P::Edit), (tp.web, P::Web)] {
                        add(ok, &pfx, t, pk);
                    }
                }
                add(
                    has_enabled_plugin_switch(ov.plugins.as_ref(), &ov.legacy_fields, declared),
                    &pfx,
                    t,
                    P::PluginWriteSwitch,
                );
            }
        }
    }
    out
}

struct NameRow<'a> {
    id: &'a str,
    name: &'a str,
    revision: u32,
    scope: &'a str,
}

struct ConflictTarget<'a, T> {
    kind: &'a str,
    id: &'a str,
    name: &'a str,
    is_new: bool,
    base: Option<u32>,
    existing: Option<&'a ExistingTargetMeta<T>>,
}

fn collect_target_conflicts<T>(
    target: &ConflictTarget<'_, T>,
    names: &[NameRow<'_>],
    out: &mut Vec<BuilderSaveConflict>,
) {
    let mut push = |reason: String, exp, cur| {
        out.push(BuilderSaveConflict {
            target_kind: target.kind.into(),
            target_id: target.id.into(),
            target_name: target.name.into(),
            reason,
            expected_revision: exp,
            current_revision: cur,
        });
    };
    if let Some(e) = target.existing {
        if target.is_new {
            push(
                format!("{} ID '{}' exists ({})", target.kind, target.id, e.scope),
                None,
                Some(e.revision),
            );
        } else if let Some(b) = target.base
            && b != e.revision
        {
            push(
                format!(
                    "{} '{}' changed ({b} -> {})",
                    target.kind, target.name, e.revision
                ),
                Some(b),
                Some(e.revision),
            );
        }
    }
    let norm = target.name.trim().to_ascii_lowercase();
    if !norm.is_empty() {
        for row in names {
            if row.id != target.id && row.name.trim().to_ascii_lowercase() == norm {
                push(
                    format!(
                        "Name '{}' collides with {} '{}'",
                        target.name, row.scope, row.name
                    ),
                    target.base,
                    (row.revision > 0).then_some(row.revision),
                );
            }
        }
    }
}

fn diff_json<T: Serialize>(
    cfg: &T,
    ex: Option<&ExistingTargetMeta<T>>,
) -> Vec<flow_contracts::VersionDiffEntry> {
    let b = ex
        .and_then(|e| e.config.as_ref())
        .and_then(|c| serde_json::to_value(c).ok())
        .unwrap_or_else(|| json!({}));
    diff_definitions(&b, &serde_json::to_value(cfg).unwrap_or(Value::Null))
}

fn agent_names<'a>(ctx: &'a BuilderPreviewContext<'a>) -> Vec<NameRow<'a>> {
    let mut out: Vec<NameRow<'a>> = ctx
        .existing_agent_configs
        .iter()
        .map(|(k, v)| NameRow {
            id: k.as_str(),
            name: v.name.as_str(),
            revision: v.revision,
            scope: v.scope.as_str(),
        })
        .collect();
    for (k, p) in ctx.validation.existing_agents {
        if !ctx.existing_agent_configs.contains_key(k) {
            out.push(NameRow {
                id: k.as_str(),
                name: p.name.as_str(),
                revision: 0,
                scope: "library",
            });
        }
    }
    out
}

fn flow_names<'a>(ctx: &'a BuilderPreviewContext<'a>) -> Vec<NameRow<'a>> {
    ctx.existing_flow_configs
        .iter()
        .map(|(k, v)| NameRow {
            id: k.as_str(),
            name: v.name.as_str(),
            revision: v.revision,
            scope: v.scope.as_str(),
        })
        .collect()
}

fn collect_draft_conflicts(
    snap: &BuilderDraftSnapshot,
    ctx: &BuilderPreviewContext<'_>,
    anames: &[NameRow<'_>],
    fnames: &[NameRow<'_>],
) -> Vec<BuilderSaveConflict> {
    let mut conflicts = Vec::new();
    for a in &snap.agents {
        collect_target_conflicts(
            &ConflictTarget {
                kind: "agent",
                id: a.agent_id.as_str(),
                name: &a.config.name,
                is_new: a.is_new,
                base: a.base_revision,
                existing: ctx.existing_agent_configs.get(&a.agent_id),
            },
            anames,
            &mut conflicts,
        );
    }
    for f in &snap.flows {
        collect_target_conflicts(
            &ConflictTarget {
                kind: "flow",
                id: f.flow_id.as_str(),
                name: &f.config.name,
                is_new: f.is_new,
                base: f.base_revision,
                existing: ctx.existing_flow_configs.get(&f.flow_id),
            },
            fnames,
            &mut conflicts,
        );
    }
    conflicts
}

#[must_use]
pub fn compute_draft_preview(
    draft: &BuilderDraft,
    ctx: &BuilderPreviewContext<'_>,
) -> BuilderSavePreview {
    let val = validate_builder_draft(&draft.current, &ctx.validation);
    let (mut sum, mut da, mut df) = (Vec::new(), Vec::new(), Vec::new());
    let (anames, fnames) = (agent_names(ctx), flow_names(ctx));
    let conflicts = collect_draft_conflicts(&draft.current, ctx, &anames, &fnames);
    for a in &draft.current.agents {
        let ex = ctx.existing_agent_configs.get(&a.agent_id);
        let e = diff_json(&a.config, ex);
        sum.push(if a.is_new || ex.is_none() {
            format!(
                "Create agent \"{}\" ({} · {})",
                a.config.name, a.config.provider, a.config.model
            )
        } else {
            format!(
                "Update agent \"{}\": {}",
                a.config.name,
                summarize_agent_diff(&e)
            )
        });
        da.push(json!({ "id": a.agent_id, "name": a.config.name, "action": if a.is_new { "create" } else { "update" }, "changes": e }));
    }
    for f in &draft.current.flows {
        let ex = ctx.existing_flow_configs.get(&f.flow_id);
        let e = diff_json(&f.config, ex);
        sum.push(if f.is_new || ex.is_none() {
            format!(
                "Create flow \"{}\" ({} step(s))",
                f.config.name,
                f.config.turns.len()
            )
        } else {
            format!(
                "Update flow \"{}\": {}",
                f.config.name,
                summarize_flow_diff(&e)
            )
        });
        df.push(json!({ "id": f.flow_id, "name": f.config.name, "action": if f.is_new { "create" } else { "update" }, "changes": e }));
    }
    let fmt = |d: &ValidationDiagnostic| format!("[{}] {}", d.code, d.message);
    BuilderSavePreview {
        draft_id: draft.id.clone(),
        valid: val.valid,
        errors: val.errors.iter().map(fmt).collect(),
        warnings: val.warnings.iter().map(fmt).collect(),
        human_summary: sum,
        json_diff: serde_json::to_string_pretty(&json!({ "agents": da, "flows": df }))
            .unwrap_or_else(|_| "{}".into()),
        proposed_permissions: extract_perms(&draft.current, ctx.declared_plugin_switches),
        conflicts,
    }
}

fn strip_tools(t: &mut ToolPermissions, pfx: &str, ok: &BTreeSet<(&str, &str)>) {
    if !ok.contains(&(pfx, "shell")) {
        t.shell = false;
    }
    if !ok.contains(&(pfx, "edit")) {
        t.edit = false;
    }
    if !ok.contains(&(pfx, "web")) {
        t.web = false;
    }
}

fn copy_name(base: &str, taken: &mut BTreeSet<String>) -> String {
    let first = format!("{base} (Copy)");
    if taken.insert(first.to_ascii_lowercase()) {
        return first;
    }
    for n in 2_u32.. {
        let s = format!("{base} (Copy {n})");
        if taken.insert(s.to_ascii_lowercase()) {
            return s;
        }
    }
    first
}

fn choice(
    map: &BTreeMap<String, BuilderConflictChoice>,
    k: &str,
    id: &str,
) -> Option<BuilderConflictChoice> {
    map.get(id)
        .or_else(|| map.get(&format!("{k}:{id}")))
        .copied()
}

pub fn build_atomic_save_plan(
    draft: &BuilderDraft,
    req: &BuilderSaveRequest,
    ctx: &BuilderPreviewContext<'_>,
    now: i64,
) -> Result<BuilderAtomicSavePlan, BuilderDraftError> {
    let val = validate_builder_draft(&draft.current, &ctx.validation);
    let (anames, fnames) = (agent_names(ctx), flow_names(ctx));
    let conflicts = collect_draft_conflicts(&draft.current, ctx, &anames, &fnames);
    let unresolved: Vec<_> = conflicts
        .into_iter()
        .filter(|c| choice(&req.conflict_resolutions, &c.target_kind, &c.target_id).is_none())
        .collect();
    if !val.valid || !unresolved.is_empty() {
        return Err(BuilderDraftError::SaveBlocked {
            validation_errors: val.errors,
            unresolved_conflicts: unresolved,
        });
    }
    let ok: BTreeSet<(&str, &str)> = req
        .approved_permission_ids
        .iter()
        .filter_map(|id| id.rsplit_once(':'))
        .collect();
    let mut ta: BTreeSet<_> = anames
        .iter()
        .map(|row| row.name.trim().to_ascii_lowercase())
        .collect();
    let mut tf: BTreeSet<_> = fnames
        .iter()
        .map(|row| row.name.trim().to_ascii_lowercase())
        .collect();
    let (mut copied, mut skipped, mut agents, mut flows) =
        (BTreeMap::new(), Vec::new(), Vec::new(), Vec::new());

    for da in &draft.current.agents {
        let res = choice(&req.conflict_resolutions, "agent", da.agent_id.as_str());
        if res == Some(BuilderConflictChoice::Skip) {
            skipped.push(format!("agent:{}", da.agent_id));
            continue;
        }
        let (mut cfg, pfx) = (da.config.clone(), format!("agent:{}", da.agent_id));
        strip_tools(&mut cfg.tools, &pfx, &ok);
        if has_enabled_plugin_switch(
            cfg.plugins.as_ref(),
            &cfg.extra,
            ctx.declared_plugin_switches,
        ) && !ok.contains(&(pfx.as_str(), "plugin_write_switch"))
        {
            disable_plugin_switches(
                cfg.plugins.as_mut(),
                &mut cfg.extra,
                ctx.declared_plugin_switches,
            );
        }
        if !ok.contains(&(pfx.as_str(), "code_node")) {
            if let OutputContract::Code { check_command } = &mut cfg.output_contract {
                *check_command = None;
            }
            if cfg.runtime_kind.as_deref() == Some("code_node") {
                cfg.runtime_kind = None;
            }
        }
        if !ok.contains(&(pfx.as_str(), "custom_program"))
            && (cfg.runtime_kind.as_deref() == Some("custom_program")
                || cfg.custom_program_enabled == Some(true))
        {
            cfg.custom_program_enabled = Some(false);
        }
        let is_new = if res == Some(BuilderConflictChoice::SaveAsCopy) {
            let nid = AgentId::generate();
            copied.insert(&da.agent_id, nid.clone());
            cfg.agent_id = nid;
            cfg.name = copy_name(cfg.name.trim(), &mut ta);
            true
        } else {
            cfg.agent_id.clone_from(&da.agent_id);
            da.is_new
        };
        agents.push(BuilderSavedAgentPayload {
            agent_id: cfg.agent_id.clone(),
            profile: draft_agent_to_provisional_profile(&cfg, now),
            config: cfg,
            is_new,
        });
    }
    for df in &draft.current.flows {
        let res = choice(&req.conflict_resolutions, "flow", df.flow_id.as_str());
        if res == Some(BuilderConflictChoice::Skip) {
            skipped.push(format!("flow:{}", df.flow_id));
            continue;
        }
        let mut cfg = df.config.clone();
        for node in &mut cfg.agents {
            if let Some(aid) = &mut node.agent_id
                && let Some(nid) = copied.get(aid)
            {
                aid.clone_from(nid);
            }
            let pfx = format!("flow:{}:{}", df.flow_id, node.node_id);
            for ov in [&mut node.overrides, &mut node.override_patch]
                .into_iter()
                .flatten()
            {
                if let Some(t) = &mut ov.tools {
                    strip_tools(t, &pfx, &ok);
                }
                if has_enabled_plugin_switch(
                    ov.plugins.as_ref(),
                    &ov.legacy_fields,
                    ctx.declared_plugin_switches,
                ) && !ok.contains(&(pfx.as_str(), "plugin_write_switch"))
                {
                    disable_plugin_switches(
                        ov.plugins.as_mut(),
                        &mut ov.legacy_fields,
                        ctx.declared_plugin_switches,
                    );
                }
            }
        }
        let is_new = if res == Some(BuilderConflictChoice::SaveAsCopy) {
            cfg.flow_id = FlowId::new(generate_prefixed_ulid("flw"));
            cfg.name = copy_name(cfg.name.trim(), &mut tf);
            true
        } else {
            cfg.flow_id.clone_from(&df.flow_id);
            df.is_new
        };
        let graph = TurnRoundFlowEngine
            .compile_config_to_graph(&cfg)
            .map_err(|e| {
                BuilderDraftError::FlowCompileFailed(cfg.flow_id.clone(), e.to_string())
            })?;
        flows.push(BuilderSavedFlowPayload {
            flow_id: cfg.flow_id.clone(),
            config: cfg,
            graph,
            is_new,
        });
    }
    Ok(BuilderAtomicSavePlan {
        draft_id: draft.id.clone(),
        agents,
        flows,
        skipped_targets: skipped,
    })
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use flow_contracts::{
        AgentCategory, BuilderChatId, BuilderMessageRole, EffortId, FlowAgentBindingDef,
        FlowConnectionDef, FlowEndpointNodeDef, FlowTurnDef, HarnessCapabilities, HarnessModelDef,
        InvocationBudgets, NodePosition, OutputKind, PortId, StepId, ToolPermissions, ports,
    };

    use super::*;

    fn test_harnesses() -> (BTreeMap<HarnessId, HarnessDescriptor>, BTreeSet<HarnessId>) {
        let mut map = BTreeMap::new();
        map.insert(
            HarnessId::new("ClaudeCode"),
            HarnessDescriptor {
                multi_agent: None,
                harness_id: HarnessId::new("ClaudeCode"),
                harness_class: "ClaudeCodeHarness".to_owned(),
                display_name: "Claude Code".to_owned(),
                binary_name: "claude".to_owned(),
                capabilities: HarnessCapabilities::default(),
                commands: Vec::new(),
                models: vec![HarnessModelDef {
                    id: "claude-sonnet-4-6".to_owned(),
                    label: "Claude Sonnet 4.6".to_owned(),
                    efforts: vec![EffortId::new("medium"), EffortId::new("high")],
                    default_effort: Some(EffortId::new("medium")),
                    price_per_mtok: None,
                    supports_vision: None,
                    local: None,
                    tokenizer: None,
                }],
                default_model: Some("claude-sonnet-4-6".to_owned()),
                install_hint: None,
                checked_versions: None,
                polling_tools: Vec::new(),
            },
        );
        let mut installed = BTreeSet::new();
        installed.insert(HarnessId::new("ClaudeCode"));
        (map, installed)
    }

    fn sample_agent_config(id: &str, name: &str) -> AgentConfigFile {
        AgentConfigFile {
            definition_version: None,
            extra: Default::default(),
            plugins: Some(BTreeMap::from([(
                flow_contracts::PluginId::new("notes"),
                flow_contracts::PluginOverride {
                    switches: Some(flow_contracts::PluginAgentSwitchValues(BTreeMap::from([(
                        "save_notes".to_owned(),
                        true,
                    )]))),
                    ..flow_contracts::PluginOverride::default()
                },
            )])),
            coordinator_commands: None,
            schema_version: 1,
            agent_id: AgentId::new(id),
            name: name.to_owned(),
            role: "Builder role".to_owned(),
            category: AgentCategory::Dev,
            backing_kind: Some(AgentBackingKind::ConfigFile),
            harness_class: "ClaudeCodeHarness".to_owned(),
            provider: HarnessId::new("ClaudeCode"),
            model: "claude-sonnet-4-6".to_owned(),
            effort: Some(EffortId::new("medium")),
            system_prompt: "Follow rules.".to_owned(),
            main_prompt: "Implement {{brief}}.".to_owned(),
            output_contract: OutputContract::Code {
                check_command: Some("cargo test".to_owned()),
            },
            tools: ToolPermissions {
                read: true,
                edit: true,
                shell: true,
                web: true,
                library_item_ids: Vec::new(),
            },
            fallback_models: Vec::new(),
            fallback_when_judging: false,
            fallbacks: None,
            capabilities: Vec::new(),
            budgets: InvocationBudgets {
                timeout_secs: NonZeroU32::MIN.saturating_add(299),
                max_turns: None,
                max_consults: None,
            },
            icon_glyph: None,
            icon_color: None,
            context_mode: None,
            env_names: None,
            sort_index: None,
            runtime_kind: None,
            source_path: None,
            approved_hash: None,
            recognized_framework: None,
            custom_program_enabled: None,
            library_item_id: None,
            entry_rel_path: None,
            declared_env_names: None,
            declared_timeout_secs: None,
            model_hint: None,
            declaration_hash: None,
            declared_inputs: None,
            declared_outputs: None,
            loop_guard: None,
            asset_worker: None,
        }
    }

    fn sample_flow_config(flow_id: &str, name: &str, agent_id: Option<&str>) -> FlowConfigFile {
        FlowConfigFile {
            appetite: None,
            default_pins: None,
            default_responder_agent_id: None,
            question_policy: None,
            max_questions_per_asking: None,
            repeat: None,
            interface: None,
            archived_at_utc_ms: None,
            definition_version: None,
            extra: Default::default(),
            schema_version: 1,
            flow_id: FlowId::new(flow_id),
            name: name.to_owned(),
            description: "Drafted flow".to_owned(),
            is_template: false,
            template_badge: None,
            engine_class: "TurnRoundFlowEngine".to_owned(),
            start_node: FlowEndpointNodeDef {
                node_id: NodeId::from("start"),
                label: "Start".to_owned(),
                position: NodePosition::default(),
            },
            end_node: FlowEndpointNodeDef {
                node_id: NodeId::from("end"),
                label: "End".to_owned(),
                position: NodePosition { x: 400.0, y: 0.0 },
            },
            rounds: Vec::new(),
            turns: vec![FlowTurnDef {
                wait_for_me: None,
                segment: None,
                after_cadence: None,
                inputs: None,
                allow_subflow: None,
                allow_off_round_consults: None,
                question_policy: None,
                id: StepId::from("step-1"),
                order_index: 0,
                title: "Build".to_owned(),
                description: "Build step".to_owned(),
                output_name: Some("code".to_owned()),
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
            inputs: Vec::new(),
            agents: vec![FlowAgentBindingDef {
                node_id: NodeId::from("node-build"),
                label: "Build Agent".to_owned(),
                agent_id: agent_id.map(AgentId::new),
                output_kind: Some(OutputKind::Code),
                turn_id: Some(StepId::from("step-1")),
                round_id: None,
                parent_loop_id: None,
                gate_role: None,
                consult_agent_names: None,
                output_globs: None,
                position: NodePosition { x: 200.0, y: 0.0 },
                overrides: Some(flow_contracts::AgentOverride {
                    tools: Some(ToolPermissions {
                        read: true,
                        edit: false,
                        shell: true,
                        web: false,
                        library_item_ids: Vec::new(),
                    }),
                    plugins: Some(BTreeMap::from([(
                        flow_contracts::PluginId::new("notes"),
                        flow_contracts::PluginOverride {
                            switches: Some(flow_contracts::PluginAgentSwitchValues(
                                BTreeMap::from([("save_notes".to_owned(), true)]),
                            )),
                            ..flow_contracts::PluginOverride::default()
                        },
                    )])),
                    ..flow_contracts::AgentOverride::default()
                }),
                override_patch: None,
                enabled: None,
                turn_tasks: None,
                owned_paths: None,
                stops_yolo: None,
            }],
            loops: Vec::new(),
            routers: None,
            code_nodes: None,
            subflow_nodes: None,
            connections: vec![FlowConnectionDef {
                id: "edge-start".to_owned(),
                from_node: NodeId::from("start"),
                from_port: PortId::from(ports::START_OUT),
                to_node: NodeId::from("node-build"),
                to_port: PortId::from(ports::HARNESS_IN_PROMPT),
                kind: flow_contracts::EdgeKind::Forward,
                interaction: flow_contracts::EdgeInteraction::OutputHandoff,
                when: None,
                is_default: None,
                fan_out: None,
                handoff_mode: None,
            }],
            talk_lines: None,
            prerequisites: None,
            settings: None,
            sort_index: None,
        }
    }

    fn empty_draft() -> BuilderDraft {
        BuilderDraft {
            id: BuilderDraftId::new("bdr_test"),
            chat_id: BuilderChatId::new("bch_test"),
            current: BuilderDraftSnapshot::default(),
            steps: Vec::new(),
            edited_by_hand_pending_note: false,
            updated_at_utc_ms: 1_000,
        }
    }

    #[test]
    fn patch_with_rationale_and_undo_to_step_or_before_message() -> Result<(), BuilderDraftError> {
        let draft0 = empty_draft();
        let (msg1_id, step1_id) = (BuilderMessageId::new("bmg_1"), BuilderStepId::new("bst_1"));
        let agent_v1 = BuilderDraftAgent {
            agent_id: AgentId::new("agt_draft_1"),
            config: sample_agent_config("agt_draft_1", "Planner v1"),
            base_revision: None,
            is_new: true,
        };
        let draft1 = apply_draft_patches(
            &draft0,
            &[BuilderDraftPatch::UpsertAgent(
                Box::new(agent_v1.clone()),
                Some("Initial planner agent for triage.".to_owned()),
            )],
            step1_id.clone(),
            Some(msg1_id.clone()),
            "Create planner",
            2_000,
        );
        assert_eq!(
            draft1.current.rationales[0].rationale,
            "Initial planner agent for triage."
        );

        let (msg2_id, step2_id) = (BuilderMessageId::new("bmg_2"), BuilderStepId::new("bst_2"));
        let mut agent_v2 = agent_v1;
        agent_v2.config.name = "Planner v2".to_owned();
        let draft2 = apply_draft_patches(
            &draft1,
            &[
                BuilderDraftPatch::UpsertAgent(
                    Box::new(agent_v2),
                    Some("Renamed planner after user feedback.".to_owned()),
                ),
                BuilderDraftPatch::UpsertFlow(
                    Box::new(BuilderDraftFlow {
                        flow_id: FlowId::new("flw_draft_1"),
                        config: sample_flow_config(
                            "flw_draft_1",
                            "Draft Flow",
                            Some("agt_draft_1"),
                        ),
                        base_revision: None,
                        is_new: true,
                    }),
                    Some("Single build step wires planner.".to_owned()),
                ),
            ],
            step2_id,
            Some(msg2_id.clone()),
            "Update planner and add flow",
            3_000,
        );
        assert_eq!(draft2.current.agents[0].config.name, "Planner v2");

        let undone = undo_draft_to_step(&draft2, &step1_id, 4_000)?;
        assert_eq!(undone.current.agents[0].config.name, "Planner v1");
        assert!(undone.current.flows.is_empty());

        let msg2 = BuilderMessage {
            id: msg2_id,
            chat_id: draft2.chat_id.clone(),
            role: BuilderMessageRole::Assistant,
            content: "Updated".to_owned(),
            tool_summaries: Vec::new(),
            changed_items: Vec::new(),
            step_id_before: None,
            token_usage: None,
            created_at_utc_ms: 3_000,
        };
        assert_eq!(
            revert_before_message(&draft2, &msg2, 4_500)?.current,
            draft1.current
        );
        let msg1 = BuilderMessage {
            id: msg1_id,
            step_id_before: None,
            ..msg2
        };
        assert_eq!(
            revert_before_message(&draft2, &msg1, 5_000)?.current,
            BuilderDraftSnapshot::default()
        );
        Ok(())
    }

    #[test]
    fn validate_builder_draft_reports_incomplete_agent_and_uninstalled_harness_as_diagnostics() {
        let (harnesses, installed_harnesses) = test_harnesses();
        let (existing_agents, disabled_nodes) = (BTreeMap::new(), BTreeSet::new());
        let ctx = BuilderValidationContext {
            existing_agents: &existing_agents,
            harnesses: &harnesses,
            installed_harnesses: &installed_harnesses,
            disabled_nodes: &disabled_nodes,
        };

        let mut incomplete = sample_agent_config("agt_incomplete", "Missing Role");
        incomplete.model = String::new();
        incomplete.role = String::new();
        let mut uninstalled = sample_agent_config("agt_uninstalled", "Missing CLI");
        uninstalled.provider = HarnessId::new("Codex");
        let mut invalid_flow = sample_flow_config("flw_bad", "Broken Flow", Some("agt_incomplete"));
        invalid_flow.turns.clear();

        let snapshot = BuilderDraftSnapshot {
            agents: vec![
                BuilderDraftAgent {
                    agent_id: AgentId::new("agt_incomplete"),
                    config: incomplete,
                    base_revision: None,
                    is_new: true,
                },
                BuilderDraftAgent {
                    agent_id: AgentId::new("agt_uninstalled"),
                    config: uninstalled,
                    base_revision: None,
                    is_new: true,
                },
            ],
            flows: vec![BuilderDraftFlow {
                flow_id: FlowId::new("flw_bad"),
                config: invalid_flow,
                base_revision: None,
                is_new: true,
            }],
            rationales: Vec::new(),
        };

        let res = validate_builder_draft(&snapshot, &ctx);
        assert!(!res.valid);
        let codes: Vec<&str> = res.errors.iter().map(|e| e.code.as_str()).collect();
        // Empty model ("CLI default") is allowed; missing role is still rejected.
        assert!(!codes.contains(&"missing_agent_model"));
        assert!(codes.contains(&"required"));
        assert!(codes.contains(&"unknown_harness"));
        assert!(codes.contains(&"unknown_turn"));
    }

    #[test]
    fn validate_builder_draft_finds_the_flows_its_flow_steps_run_in_the_same_draft()
    -> Result<(), serde_json::Error> {
        let (harnesses, installed_harnesses) = test_harnesses();
        let (existing_agents, disabled_nodes) = (BTreeMap::new(), BTreeSet::new());
        let ctx = BuilderValidationContext {
            existing_agents: &existing_agents,
            harnesses: &harnesses,
            installed_harnesses: &installed_harnesses,
            disabled_nodes: &disabled_nodes,
        };
        let draft = |id: &str, runs: Option<(&str, &str)>| -> Result<_, serde_json::Error> {
            let mut config = sample_flow_config(id, id, None);
            if let Some((flow, kind)) = runs {
                config.subflow_nodes = Some(vec![serde_json::from_value(json!({
                    "node_id": "node-sub", "label": "Sub", "flow_id": flow, "output_kind": kind,
                    "turn_id": "step-1", "position": { "x": 300.0, "y": 0.0 } }))?]);
            }
            let flow_id = FlowId::new(id);
            Ok(BuilderDraftFlow {
                flow_id,
                config,
                base_revision: None,
                is_new: true,
            })
        };
        for (about, flows, want) in [
            (
                "a flow of the draft",
                vec![
                    draft("flw_a", Some(("flw_b", "Code")))?,
                    draft("flw_b", None)?,
                ],
                vec![],
            ),
            (
                "what it cannot return",
                vec![
                    draft("flw_a", Some(("flw_b", "Verdict")))?,
                    draft("flw_b", None)?,
                ],
                vec!["subflow_output_mismatch"],
            ),
            (
                "a saved flow",
                vec![draft("flw_a", Some(("flw_saved", "Code")))?],
                vec![],
            ),
            (
                "two that run each other",
                vec![
                    draft("flw_a", Some(("flw_b", "Code")))?,
                    draft("flw_b", Some(("flw_a", "Code")))?,
                ],
                vec!["subflow_cycle", "subflow_cycle"],
            ),
        ] {
            let snapshot = BuilderDraftSnapshot {
                agents: Vec::new(),
                flows,
                rationales: Vec::new(),
            };
            let res = validate_builder_draft(&snapshot, &ctx);
            let codes: Vec<&str> = (res.errors.iter().map(|e| e.code.as_str()))
                .filter(|c| c.starts_with("subflow"))
                .collect();
            assert_eq!(codes, want, "{about}: {res:?}");
        }
        Ok(())
    }

    #[test]
    fn preview_detects_name_collisions_stale_revisions_and_extracts_unchecked_permissions() {
        let (harnesses, installed_harnesses) = test_harnesses();
        let mut custom = sample_agent_config("agt_custom", "Custom Runner");
        custom.runtime_kind = Some("custom_program".to_owned());
        custom.source_path = Some("scripts/worker.py".to_owned());
        custom.approved_hash = Some("blake3:abc".to_owned());
        custom.custom_program_enabled = Some(true);

        let mut agent_a = sample_agent_config("agt_existing", "Existing Planner");
        agent_a.system_prompt = "Updated prompt.".to_owned();

        let mut existing_agent_configs = BTreeMap::new();
        existing_agent_configs.insert(
            AgentId::new("agt_existing"),
            ExistingTargetMeta {
                name: "Existing Planner".to_owned(),
                revision: 3,
                scope: "workspace".to_owned(),
                config: Some(sample_agent_config("agt_existing", "Existing Planner")),
            },
        );
        existing_agent_configs.insert(
            AgentId::new("agt_other"),
            ExistingTargetMeta {
                name: "Custom Runner".to_owned(),
                revision: 1,
                scope: "global".to_owned(),
                config: None,
            },
        );
        let (existing_agents, existing_flow_configs, disabled_nodes) =
            (BTreeMap::new(), BTreeMap::new(), BTreeSet::new());
        let ctx = BuilderPreviewContext {
            validation: BuilderValidationContext {
                existing_agents: &existing_agents,
                harnesses: &harnesses,
                installed_harnesses: &installed_harnesses,
                disabled_nodes: &disabled_nodes,
            },
            existing_agent_configs: &existing_agent_configs,
            existing_flow_configs: &existing_flow_configs,
            declared_plugin_switches: &[],
        };

        let draft = BuilderDraft {
            current: BuilderDraftSnapshot {
                agents: vec![
                    BuilderDraftAgent {
                        agent_id: AgentId::new("agt_existing"),
                        config: agent_a,
                        base_revision: Some(2),
                        is_new: false,
                    },
                    BuilderDraftAgent {
                        agent_id: AgentId::new("agt_custom"),
                        config: custom,
                        base_revision: None,
                        is_new: true,
                    },
                ],
                flows: vec![BuilderDraftFlow {
                    flow_id: FlowId::new("flw_1"),
                    config: sample_flow_config("flw_1", "Build Flow", Some("agt_existing")),
                    base_revision: None,
                    is_new: true,
                }],
                rationales: Vec::new(),
            },
            ..empty_draft()
        };

        let preview = compute_draft_preview(&draft, &ctx);
        assert!(preview.valid);
        assert!(preview.json_diff.contains("system_prompt"));
        assert_eq!(preview.conflicts.len(), 2);
        assert!(
            preview
                .conflicts
                .iter()
                .any(|c| c.expected_revision == Some(2) && c.current_revision == Some(3))
        );
        assert!(
            preview
                .conflicts
                .iter()
                .any(|c| c.target_id == "agt_custom" && c.reason.contains("collides"))
        );

        let kinds: Vec<BuilderPermissionKind> = preview
            .proposed_permissions
            .iter()
            .map(|p| p.permission)
            .collect();
        assert!(kinds.contains(&BuilderPermissionKind::Shell));
        assert!(kinds.contains(&BuilderPermissionKind::Edit));
        assert!(kinds.contains(&BuilderPermissionKind::Web));
        assert!(kinds.contains(&BuilderPermissionKind::PluginWriteSwitch));
        assert!(kinds.contains(&BuilderPermissionKind::CodeNode));
        assert!(kinds.contains(&BuilderPermissionKind::CustomProgram));
        assert!(
            preview
                .proposed_permissions
                .iter()
                .all(|p| p.approved == Some(false))
        );
    }

    #[test]
    fn atomic_save_plan_blocks_invalid_or_conflicted_and_strips_unapproved_permissions()
    -> Result<(), Box<dyn std::error::Error>> {
        let (harnesses, installed_harnesses) = test_harnesses();
        let (existing_agents, existing_agent_configs, existing_flow_configs, disabled_nodes) = (
            BTreeMap::new(),
            BTreeMap::new(),
            BTreeMap::new(),
            BTreeSet::new(),
        );
        let ctx = BuilderPreviewContext {
            validation: BuilderValidationContext {
                existing_agents: &existing_agents,
                harnesses: &harnesses,
                installed_harnesses: &installed_harnesses,
                disabled_nodes: &disabled_nodes,
            },
            existing_agent_configs: &existing_agent_configs,
            existing_flow_configs: &existing_flow_configs,
            declared_plugin_switches: &[],
        };

        let draft = BuilderDraft {
            current: BuilderDraftSnapshot {
                agents: vec![BuilderDraftAgent {
                    agent_id: AgentId::new("agt_1"),
                    config: sample_agent_config("agt_1", "Worker"),
                    base_revision: None,
                    is_new: true,
                }],
                flows: vec![BuilderDraftFlow {
                    flow_id: FlowId::new("flw_1"),
                    config: sample_flow_config("flw_1", "Flow 1", Some("agt_1")),
                    base_revision: None,
                    is_new: true,
                }],
                rationales: Vec::new(),
            },
            ..empty_draft()
        };

        let plan = build_atomic_save_plan(
            &draft,
            &BuilderSaveRequest {
                approved_permission_ids: vec!["agent:agt_1:edit".to_owned()],
                conflict_resolutions: BTreeMap::new(),
            },
            &ctx,
            9_000,
        )?;
        let saved_agent = &plan.agents[0];
        assert!(
            saved_agent.config.tools.edit
                && !saved_agent.config.tools.shell
                && !saved_agent.config.tools.web
        );
        assert_eq!(
            saved_agent
                .config
                .plugins
                .as_ref()
                .and_then(|m| m.get(&flow_contracts::PluginId::new("notes")))
                .and_then(|p| p.switches.as_ref())
                .and_then(|s| s.0.get("save_notes")),
            Some(&false)
        );
        assert_eq!(
            saved_agent.config.output_contract,
            OutputContract::Code {
                check_command: None
            }
        );
        assert_eq!(
            saved_agent
                .profile
                .ui_meta
                .as_ref()
                .and_then(|m| m.plugins.as_ref())
                .and_then(|m| m.get(&flow_contracts::PluginId::new("notes")))
                .and_then(|p| p.switches.as_ref())
                .and_then(|s| s.0.get("save_notes")),
            Some(&false)
        );

        let saved_flow = &plan.flows[0];
        assert!(
            saved_flow.config.agents[0]
                .overrides
                .as_ref()
                .and_then(|ov| ov.tools.as_ref())
                .is_some_and(|t| !t.shell)
        );
        let graph_node = saved_flow
            .graph
            .nodes
            .iter()
            .find(|n| n.id.as_str() == "node-build")
            .ok_or("missing node-build")?;
        assert!(matches!(
            &graph_node.kind,
            flow_contracts::NodeKind::Agent { overrides: Some(ov), .. }
            if ov.tools.as_ref().is_some_and(|t| !t.shell)
                && ov.plugins.as_ref()
                    .and_then(|m| m.get(&flow_contracts::PluginId::new("notes")))
                    .and_then(|p| p.switches.as_ref())
                    .and_then(|s| s.0.get("save_notes")) == Some(&false)
        ));

        let mut bad_draft = draft;
        bad_draft.current.agents[0].config.role.clear();
        assert!(matches!(
            build_atomic_save_plan(
                &bad_draft,
                &BuilderSaveRequest {
                    approved_permission_ids: Vec::new(),
                    conflict_resolutions: BTreeMap::new()
                },
                &ctx,
                9_500
            ),
            Err(BuilderDraftError::SaveBlocked { .. })
        ));
        Ok(())
    }
}
