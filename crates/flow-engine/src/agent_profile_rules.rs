//! Pure rules for the fields of an agent profile that the form and the definition file share.
//!
//! Called from `project_rules::validate_agent_profile_fields` and from the routes that take a
//! profile. Decisions only: no I/O.

use std::collections::BTreeSet;

use flow_contracts::{
    FieldValidationError, OutputContract,
    projects_agents::{DataFieldDef, LoopGuardConfig, MIN_LOOP_GUARD_REPEAT_THRESHOLD},
};

pub const RESERVED_DATA_FIELD_NAMES: [&str; 7] = [
    "type",
    "usage",
    "tool_calls",
    "reasoning",
    "kpis",
    "brief",
    "decisions",
];

const MAX_ENV_NAME_LEN: usize = 128;

fn is_valid_env_name(name: &str) -> bool {
    if name.len() > MAX_ENV_NAME_LEN {
        return false;
    }
    let mut bytes = name.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    if !(first.is_ascii_alphabetic() || first == b'_') {
        return false;
    }
    bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn is_valid_data_field_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    if !first.is_ascii_lowercase() {
        return false;
    }
    bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// Refuses a loop guard repeat threshold below [`MIN_LOOP_GUARD_REPEAT_THRESHOLD`].
#[must_use]
pub fn loop_guard_errors(guard: Option<&LoopGuardConfig>) -> Vec<FieldValidationError> {
    let threshold = guard.map_or(MIN_LOOP_GUARD_REPEAT_THRESHOLD, |g| {
        g.repeat_threshold.get()
    });
    if threshold >= MIN_LOOP_GUARD_REPEAT_THRESHOLD {
        return Vec::new();
    }
    vec![FieldValidationError {
        field: "loop_guard.repeat_threshold".to_owned(),
        code: "out_of_range".to_owned(),
        message: format!(
            "The repeat threshold must be at least {MIN_LOOP_GUARD_REPEAT_THRESHOLD} (got {threshold})."
        ),
    }]
}

#[must_use]
pub fn validate_env_names(names: &[String]) -> Vec<FieldValidationError> {
    let mut errors = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();

    for (index, name) in names.iter().enumerate() {
        if !is_valid_env_name(name) {
            errors.push(FieldValidationError {
                field: format!("env_names[{index}]"),
                code: "invalid_env_name".to_owned(),
                message: format!(
                    "Environment variable name '{name}' must be 1..={MAX_ENV_NAME_LEN} characters, start with an ASCII letter or underscore, and contain only ASCII letters, digits, and underscores."
                ),
            });
        } else if !seen.insert(name.to_ascii_uppercase()) {
            errors.push(FieldValidationError {
                field: format!("env_names[{index}]"),
                code: "duplicate_env_name".to_owned(),
                message: format!("Environment variable name '{name}' is already listed."),
            });
        }
    }

    errors
}

#[must_use]
pub fn validate_data_fields(fields: &[DataFieldDef]) -> Vec<FieldValidationError> {
    if fields.is_empty() {
        return vec![FieldValidationError {
            field: "output_contract.fields".to_owned(),
            code: "data_fields_empty".to_owned(),
            message: "Data output contract must declare at least one field.".to_owned(),
        }];
    }

    let mut errors = Vec::new();
    let mut seen: BTreeSet<&str> = BTreeSet::new();

    for (index, field_def) in fields.iter().enumerate() {
        if !is_valid_data_field_name(&field_def.name) {
            errors.push(FieldValidationError {
                field: format!("output_contract.fields[{index}].name"),
                code: "invalid_data_field_name".to_owned(),
                message: format!(
                    "Data field name '{}' must start with a lowercase letter and contain only lowercase letters, digits, and underscores.",
                    field_def.name
                ),
            });
        } else if RESERVED_DATA_FIELD_NAMES.contains(&field_def.name.as_str()) {
            errors.push(FieldValidationError {
                field: format!("output_contract.fields[{index}].name"),
                code: "reserved_data_field_name".to_owned(),
                message: format!(
                    "Data field name '{}' is reserved by the runtime envelope.",
                    field_def.name
                ),
            });
        } else if !seen.insert(field_def.name.as_str()) {
            errors.push(FieldValidationError {
                field: format!("output_contract.fields[{index}].name"),
                code: "duplicate_data_field_name".to_owned(),
                message: format!("Data field name '{}' is already declared.", field_def.name),
            });
        }

        if let Some(description) = &field_def.description
            && description.contains(['\n', '\r'])
        {
            errors.push(FieldValidationError {
                field: format!("output_contract.fields[{index}].description"),
                code: "data_field_description_multiline".to_owned(),
                message: "Data field description must be a single line.".to_owned(),
            });
        }
    }

    errors
}

#[must_use]
pub fn validate_output_contract(contract: &OutputContract) -> Vec<FieldValidationError> {
    match contract {
        OutputContract::Data {
            fields: Some(fields),
            ..
        } => validate_data_fields(fields),
        OutputContract::Data { fields: None, .. }
        | OutputContract::Any
        | OutputContract::Text { .. }
        | OutputContract::Code { .. }
        | OutputContract::Verdict
        | OutputContract::Asset { .. }
        | OutputContract::Cards { .. } => Vec::new(),
    }
}

#[must_use]
pub fn validate_library_item_ids(
    ids: &[String],
    registered: Option<&BTreeSet<String>>,
) -> Vec<FieldValidationError> {
    let Some(registered_ids) = registered else {
        return Vec::new();
    };

    let mut errors = Vec::new();
    for (index, id) in ids.iter().enumerate() {
        if !registered_ids.contains(id.as_str()) {
            errors.push(FieldValidationError {
                field: format!("runtime.tools.library_item_ids[{index}]"),
                code: "unknown_library_item".to_owned(),
                message: format!("Library item '{id}' is not registered."),
            });
        }
    }

    errors
}

#[cfg(test)]
mod tests {
    use super::*;
    use flow_contracts::{
        AgentRuntimeConfig, HarnessId, ToolPermissions, projects_agents::DataFieldType,
    };

    type ExpectedError<'a> = (&'a str, &'a str);

    fn field(name: &str, description: Option<&str>) -> DataFieldDef {
        DataFieldDef {
            name: name.to_owned(),
            field_type: DataFieldType::Text,
            required: true,
            description: description.map(str::to_owned),
        }
    }

    fn pairs(errors: Vec<FieldValidationError>) -> Vec<(String, String)> {
        errors.into_iter().map(|e| (e.field, e.code)).collect()
    }

    fn expected(items: &[ExpectedError<'_>]) -> Vec<(String, String)> {
        items
            .iter()
            .map(|(f, c)| ((*f).to_owned(), (*c).to_owned()))
            .collect()
    }

    #[test]
    fn validate_env_names_table() {
        let too_long = "A".repeat(MAX_ENV_NAME_LEN + 1);
        let max_len = "A".repeat(MAX_ENV_NAME_LEN);
        let cases: &[(&[&str], &[ExpectedError<'_>])] = &[
            (&[], &[]),
            (&["FOO", "_BAR_1", "a0", max_len.as_str()], &[]),
            (&[""], &[("env_names[0]", "invalid_env_name")]),
            (&["1ABC"], &[("env_names[0]", "invalid_env_name")]),
            (&["BAD-NAME"], &[("env_names[0]", "invalid_env_name")]),
            (&["FOO=bar"], &[("env_names[0]", "invalid_env_name")]),
            (
                &[too_long.as_str()],
                &[("env_names[0]", "invalid_env_name")],
            ),
            (
                &["FOO", "BAR", "FOO"],
                &[("env_names[2]", "duplicate_env_name")],
            ),
            (&["FOO", "foo"], &[("env_names[1]", "duplicate_env_name")]),
        ];
        for (names, exp) in cases {
            let owned: Vec<String> = names.iter().map(|s| (*s).to_owned()).collect();
            assert_eq!(
                pairs(validate_env_names(&owned)),
                expected(exp),
                "names={names:?}"
            );
        }
    }

    #[test]
    fn validate_data_fields_table() {
        let reserved: Vec<DataFieldDef> = RESERVED_DATA_FIELD_NAMES
            .iter()
            .map(|n| field(n, None))
            .collect();
        let reserved_exp: Vec<(String, String)> = (0..RESERVED_DATA_FIELD_NAMES.len())
            .map(|i| {
                (
                    format!("output_contract.fields[{i}].name"),
                    "reserved_data_field_name".to_owned(),
                )
            })
            .collect();
        assert_eq!(pairs(validate_data_fields(&reserved)), reserved_exp);

        let cases: Vec<(Vec<DataFieldDef>, &[ExpectedError<'_>])> = vec![
            (vec![], &[("output_contract.fields", "data_fields_empty")]),
            (
                vec![
                    field("score_1", Some("Single line")),
                    field("is_valid", None),
                ],
                &[],
            ),
            (
                vec![
                    field("Score", None),
                    field("_lead", None),
                    field("a-b", None),
                ],
                &[
                    ("output_contract.fields[0].name", "invalid_data_field_name"),
                    ("output_contract.fields[1].name", "invalid_data_field_name"),
                    ("output_contract.fields[2].name", "invalid_data_field_name"),
                ],
            ),
            (
                vec![field("summary", None), field("summary", Some("a\nb"))],
                &[
                    (
                        "output_contract.fields[1].name",
                        "duplicate_data_field_name",
                    ),
                    (
                        "output_contract.fields[1].description",
                        "data_field_description_multiline",
                    ),
                ],
            ),
            (
                vec![field("note", Some("a\rb"))],
                &[(
                    "output_contract.fields[0].description",
                    "data_field_description_multiline",
                )],
            ),
        ];
        for (fields, exp) in cases {
            assert_eq!(pairs(validate_data_fields(&fields)), expected(exp));
        }
    }

    #[test]
    fn validate_output_contract_and_profile_wiring() {
        let cases: Vec<(OutputContract, Vec<&str>)> = vec![
            (OutputContract::Any, vec![]),
            (OutputContract::Verdict, vec![]),
            (
                OutputContract::Data {
                    json_schema: None,
                    fields: None,
                },
                vec![],
            ),
            (
                OutputContract::Data {
                    json_schema: None,
                    fields: Some(vec![]),
                },
                vec!["data_fields_empty"],
            ),
            (
                OutputContract::Data {
                    json_schema: None,
                    fields: Some(vec![field("brief", None)]),
                },
                vec!["reserved_data_field_name"],
            ),
            (
                OutputContract::Data {
                    json_schema: None,
                    fields: Some(vec![field("score", Some("0..100"))]),
                },
                vec![],
            ),
        ];
        for (contract, exp_codes) in cases {
            let codes: Vec<String> = validate_output_contract(&contract)
                .into_iter()
                .map(|e| e.code)
                .collect();
            assert_eq!(codes, exp_codes);
        }

        let errs = crate::project_rules::validate_agent_profile_fields(
            "Analyst",
            "Data analyst",
            &AgentRuntimeConfig::CliHarness {
                provider: HarnessId::new("ClaudeCode"),
                model: "claude-sonnet-4-6".to_owned(),
                effort: None,
                system_prompt: String::new(),
                main_prompt: String::new(),
                tools: ToolPermissions {
                    read: true,
                    edit: false,
                    shell: false,
                    web: false,
                    library_item_ids: vec![],
                },
                asset_worker: None,
            },
            &OutputContract::Data {
                json_schema: None,
                fields: Some(vec![field("type", None)]),
            },
            &[],
        );
        assert!(
            errs.iter().any(|e| e.code == "reserved_data_field_name"
                && e.field == "output_contract.fields[0].name")
        );
    }

    #[test]
    fn validate_library_item_ids_table() {
        let registered: BTreeSet<String> = ["skill.rust", "mcp.git"]
            .into_iter()
            .map(str::to_owned)
            .collect();
        let ids: Vec<String> = ["skill.rust", "skill.missing", "mcp.git"]
            .into_iter()
            .map(str::to_owned)
            .collect();
        assert!(validate_library_item_ids(&ids, None).is_empty());
        assert_eq!(
            pairs(validate_library_item_ids(&ids, Some(&registered))),
            expected(&[("runtime.tools.library_item_ids[1]", "unknown_library_item")])
        );
    }
}
