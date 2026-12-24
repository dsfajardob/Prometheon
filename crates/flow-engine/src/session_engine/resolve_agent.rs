#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! Pure per-invocation agent resolution with immutable [`AgentDefinitionSnapshot`] capture
//! (INSPECT-02). Zero I/O.

use flow_contracts::{
    AgentCategory, AgentConfigFile, AgentDefinitionSnapshot, AgentId, AgentOverride, AgentProfile,
    OverrideLayer, ResolvedAgent,
};

const fn category_role_label(category: AgentCategory) -> Option<&'static str> {
    match category {
        AgentCategory::None => None,
        AgentCategory::Cli => Some("cli"),
        AgentCategory::Dev => Some("dev"),
        AgentCategory::Artist => Some("artist"),
        AgentCategory::Product => Some("product"),
        AgentCategory::Qa => Some("qa"),
        AgentCategory::Research => Some("research"),
        AgentCategory::Writer => Some("writer"),
    }
}

fn resolved_role(profile: &AgentProfile, base_config: Option<&AgentConfigFile>) -> String {
    if !profile.role.trim().is_empty() {
        return profile.role.clone();
    }
    if let Some(cfg_role) = base_config
        .map(|cfg| cfg.role.as_str())
        .filter(|role| !role.trim().is_empty())
    {
        return cfg_role.to_owned();
    }
    profile
        .ui_meta
        .as_ref()
        .and_then(|meta| category_role_label(meta.category))
        .or_else(|| base_config.and_then(|cfg| category_role_label(cfg.category)))
        .unwrap_or_default()
        .to_owned()
}

/// Resolves scoped [`AgentOverride`] layers over `profile` in canonical [`OverrideLayer`] order
/// (`Agent -> FlowNode -> ProjectAllAgents -> Project -> Session`) and captures an owned,
/// immutable [`AgentDefinitionSnapshot`] for per-invocation persistence before any later agent
/// edit can occur.
#[must_use]
pub fn resolve_agent_with_snapshot(
    profile: &AgentProfile,
    layers: &[(OverrideLayer, &AgentOverride)],
    base_config: Option<&AgentConfigFile>,
) -> (ResolvedAgent, AgentDefinitionSnapshot) {
    let mut sorted_layers: Vec<(OverrideLayer, &AgentOverride)> = layers.to_vec();
    sorted_layers.sort_by_key(|(layer, _)| *layer);
    let resolved = crate::agent_binding::resolve_agent(profile, &sorted_layers);

    let role = resolved_role(profile, base_config);
    let model = resolved.model.clone().unwrap_or_default();

    let snapshot = match base_config {
        Some(base) => {
            let mut cfg = base.clone();
            cfg.agent_id = resolved.agent_id.clone();
            cfg.name = resolved.name.clone();
            cfg.role = role;
            cfg.provider = resolved.harness_id.clone();
            cfg.model = model;
            cfg.effort = resolved.effort.clone();
            cfg.system_prompt = resolved.system_prompt.clone();
            cfg.main_prompt = resolved.main_prompt.clone();
            cfg.output_contract = resolved.output_contract.clone();
            cfg.tools = resolved.tools.clone();
            cfg.budgets = resolved.budgets.clone();
            if resolved.origins.fallback_models != OverrideLayer::Agent || profile.ui_meta.is_some()
            {
                cfg.fallback_models = resolved.fallback_models.clone();
            }
            if resolved.origins.context_mode != OverrideLayer::Agent {
                cfg.context_mode = Some(resolved.context_mode);
            }
            if resolved.origins.env_names != OverrideLayer::Agent {
                cfg.env_names = Some(resolved.env_names.clone());
            }
            snapshot_from_agent_config(&resolved.agent_id, &cfg)
        }
        None => AgentDefinitionSnapshot {
            agent_id: resolved.agent_id.clone(),
            name: resolved.name.clone(),
            role,
            harness_id: resolved.harness_id.clone(),
            model,
            effort: resolved.effort.clone(),
            system_prompt: resolved.system_prompt.clone(),
            main_prompt: resolved.main_prompt.clone(),
            output_contract: resolved.output_contract.clone(),
            config: None,
        },
    };

    (resolved, snapshot)
}

/// Builds an owned, immutable [`AgentDefinitionSnapshot`] directly from an already-resolved
/// [`AgentConfigFile`] (such as `InvocationPlan::agent_snapshot`).
#[must_use]
pub fn snapshot_from_agent_config(
    agent_id: &AgentId,
    config: &AgentConfigFile,
) -> AgentDefinitionSnapshot {
    let resolved_agent_id = if agent_id.as_str().trim().is_empty() {
        config.agent_id.clone()
    } else {
        agent_id.clone()
    };
    let mut cloned_config = config.clone();
    cloned_config.agent_id = resolved_agent_id.clone();
    let role = if config.role.trim().is_empty() {
        category_role_label(config.category)
            .unwrap_or_default()
            .to_owned()
    } else {
        config.role.clone()
    };
    cloned_config.role = role.clone();

    AgentDefinitionSnapshot {
        agent_id: resolved_agent_id,
        name: config.name.clone(),
        role,
        harness_id: config.provider.clone(),
        model: config.model.clone(),
        effort: config.effort.clone(),
        system_prompt: config.system_prompt.clone(),
        main_prompt: config.main_prompt.clone(),
        output_contract: config.output_contract.clone(),
        config: Some(cloned_config),
    }
}

#[cfg(test)]
mod tests {
    use flow_contracts::{AgentRuntimeConfig, ContextMode, EffortId, HarnessId, OutputContract};

    use super::*;

    fn fixtures() -> Result<(AgentProfile, AgentConfigFile), serde_json::Error> {
        let profile: AgentProfile = serde_json::from_value(serde_json::json!({
            "id": "agt_dev", "project_id": null, "name": "Developer",
            "role": "Implements features", "avatar_cas_hash": null,
            "runtime": {
                "runtime_kind": "cli_harness", "provider": "ClaudeCode",
                "model": "claude-sonnet-4-6", "effort": "medium",
                "system_prompt": "Base system prompt.", "main_prompt": "Base main prompt.",
                "tools": { "read": true, "edit": true, "shell": false, "web": false, "library_item_ids": ["skill-base"] }
            },
            "output_contract": { "kind": "code", "check_command": null },
            "budgets": { "timeout_secs": 300, "max_turns": 8, "max_consults": 2 },
            "ui_meta": {
                "category": "Dev", "archived": false, "icon_glyph": null, "icon_color": null,
                "brain_write": false, "stop_on_repeat": false,
                "fallback_models": ["claude-haiku-4-5"], "fallback_when_judging": false, "quota_windows": []
            },
            "created_at_utc_ms": 1, "updated_at_utc_ms": 1
        }))?;
        let config: AgentConfigFile = serde_json::from_value(serde_json::json!({
            "schema_version": 1, "agent_id": "agt_dev", "name": "Developer", "role": "Config role",
            "category": "Dev", "harness_class": "ClaudeCodeHarness", "provider": "ClaudeCode",
            "model": "claude-sonnet-4-6", "effort": "medium",
            "system_prompt": "Base system prompt.", "main_prompt": "Base main prompt.",
            "output_contract": { "kind": "code", "check_command": null },
            "tools": { "read": true, "edit": true, "shell": false, "web": false, "library_item_ids": ["skill-base"] },
            "fallback_models": ["claude-haiku-4-5"], "fallback_when_judging": false,
            "capabilities": ["code"], "budgets": { "timeout_secs": 300, "max_turns": 8, "max_consults": 2 },
            "context_mode": "fresh", "env_names": ["CARGO_HOME"]
        }))?;
        Ok((profile, config))
    }

    #[test]
    fn resolve_agent_with_snapshot_applies_layers_and_stays_immutable_after_edits()
    -> Result<(), serde_json::Error> {
        let (mut profile, mut base_config) = fixtures()?;
        let mut flow_ov = AgentOverride {
            main_prompt: Some("Flow step prompt.".to_owned()),
            effort: Some(EffortId::new("high")),
            ..AgentOverride::default()
        };
        let mut project_ov = AgentOverride {
            model: Some("claude-opus-4-6".to_owned()),
            system_prompt: Some("Project system prompt.".to_owned()),
            env_names: Some(vec!["RUST_LOG".to_owned()]),
            ..AgentOverride::default()
        };
        let mut session_ov = AgentOverride {
            effort: Some(EffortId::new("max")),
            context_mode: Some(ContextMode::Resume),
            ..AgentOverride::default()
        };

        // Pass unsorted layers to verify canonical Agent -> FlowNode -> Project -> Session order.
        let (resolved, snapshot) = resolve_agent_with_snapshot(
            &profile,
            &[
                (OverrideLayer::Session, &session_ov),
                (OverrideLayer::FlowNode, &flow_ov),
                (OverrideLayer::Project, &project_ov),
            ],
            Some(&base_config),
        );
        let direct = snapshot_from_agent_config(&AgentId::from("agt_override"), &base_config);
        let (snapshot_before, direct_before) = (snapshot.clone(), direct.clone());

        // Mutate every caller-owned input after capture; snapshots must remain 100% immutable.
        profile.name = "Mutated".to_owned();
        profile.role = "Mutated Role".to_owned();
        profile.output_contract = OutputContract::Verdict;
        if let AgentRuntimeConfig::CliHarness {
            model,
            system_prompt,
            main_prompt,
            ..
        } = &mut profile.runtime
        {
            *model = "mutated-model".to_owned();
            *system_prompt = "Mutated sys".to_owned();
            *main_prompt = "Mutated main".to_owned();
        }
        flow_ov.main_prompt = Some("Mutated flow".to_owned());
        project_ov.model = Some("mutated-proj".to_owned());
        session_ov.effort = Some(EffortId::new("low"));
        base_config.name = "Mutated Config".to_owned();
        base_config.model = "mutated-cfg-model".to_owned();

        assert_eq!(
            (
                resolved.model.as_deref(),
                resolved.effort.as_ref().map(EffortId::as_str),
                resolved.system_prompt.as_str(),
                resolved.main_prompt.as_str(),
                resolved.origins.model,
                resolved.origins.effort,
                resolved.origins.main_prompt,
            ),
            (
                Some("claude-opus-4-6"),
                Some("max"),
                "Project system prompt.",
                "Flow step prompt.",
                OverrideLayer::Project,
                OverrideLayer::Session,
                OverrideLayer::FlowNode,
            )
        );
        assert_eq!(snapshot, snapshot_before);
        assert_eq!(
            (
                snapshot.agent_id.as_str(),
                snapshot.name.as_str(),
                snapshot.role.as_str(),
                snapshot.harness_id.as_str(),
                snapshot.model.as_str(),
                snapshot.effort.as_ref().map(EffortId::as_str),
                snapshot.system_prompt.as_str(),
                snapshot.main_prompt.as_str(),
            ),
            (
                "agt_dev",
                "Developer",
                "Implements features",
                "ClaudeCode",
                "claude-opus-4-6",
                Some("max"),
                "Project system prompt.",
                "Flow step prompt.",
            )
        );
        let Some(cfg) = snapshot.config.as_ref() else {
            panic!("expected resolved AgentConfigFile inside snapshot");
        };
        assert_eq!(
            (
                cfg.provider.clone(),
                cfg.model.as_str(),
                cfg.effort.as_ref().map(EffortId::as_str),
                cfg.system_prompt.as_str(),
                cfg.main_prompt.as_str(),
                cfg.context_mode,
                cfg.env_names.as_deref(),
            ),
            (
                HarnessId::from("ClaudeCode"),
                "claude-opus-4-6",
                Some("max"),
                "Project system prompt.",
                "Flow step prompt.",
                Some(ContextMode::Resume),
                Some(&["RUST_LOG".to_owned()][..]),
            )
        );

        assert_eq!(direct, direct_before);
        assert_eq!(
            (
                direct.agent_id.as_str(),
                direct.name.as_str(),
                direct.role.as_str(),
                direct.model.as_str(),
                direct.config.as_ref().map(|c| c.agent_id.as_str()),
            ),
            (
                "agt_override",
                "Developer",
                "Config role",
                "claude-sonnet-4-6",
                Some("agt_override"),
            )
        );

        // Role fallback uses category when profile.role is empty and base_config is None.
        let mut roleless = fixtures()?.0;
        roleless.role.clear();
        let (_, no_cfg) = resolve_agent_with_snapshot(&roleless, &[], None);
        assert_eq!((no_cfg.role.as_str(), no_cfg.config), ("dev", None));
        Ok(())
    }
}
