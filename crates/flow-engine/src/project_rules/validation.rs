//! Safe relative path checks and agent profile field validation rules.

use flow_contracts::{
    AgentRuntimeConfig, EffortId, FieldValidationError, HarnessId, HarnessModelDef,
    HarnessOverview, OutputContract, is_safe_relative_path,
};

use crate::custom_program::is_valid_env_var_name;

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

pub(super) fn provider_not_installed_message(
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

pub(super) fn field_err(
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
