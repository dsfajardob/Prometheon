use std::{collections::HashMap, fmt, sync::Arc};

use flow_contracts::{
    CliHarnessBackend, HarnessCommandDef, HarnessCommandSpec, HarnessDefinitionFile,
    HarnessDescriptor, HarnessId, HarnessRegistry,
};

use crate::classes::{
    AntigravityHarness, ClaudeCodeHarness, CodexHarness, HermesHarness, OpenCodeHarness, PiHarness,
};

/// Pure conversion from a harness definition's command entries to wire [`HarnessCommandSpec`]s
/// with derived `cli_args_preview` strings.
#[must_use]
pub fn harness_commands_to_specs(
    binary_name: &str,
    commands: &[HarnessCommandDef],
) -> Vec<HarnessCommandSpec> {
    commands
        .iter()
        .map(|cmd| HarnessCommandSpec {
            command: cmd.command.clone(),
            label: cmd.label.clone(),
            description: cmd.description.clone(),
            cli_args_preview: match cmd.args.as_deref() {
                Some([]) => binary_name.to_owned(),
                Some(args) => format!("{binary_name} {}", args.join(" ")),
                None => cmd.command.clone(),
            },
            supports_inline_run: cmd.args.is_some(),
            args: cmd.args.clone(),
            output_parser: cmd.output_parser.clone(),
        })
        .collect()
}

fn built_in_backends() -> Vec<Arc<dyn CliHarnessBackend>> {
    vec![
        Arc::new(ClaudeCodeHarness),
        Arc::new(CodexHarness),
        Arc::new(AntigravityHarness),
        Arc::new(PiHarness),
        Arc::new(HermesHarness),
        Arc::new(OpenCodeHarness),
    ]
}

type RegistrySortKey = (u8, bool, u32, String, usize);

struct RegisteredHarness {
    backend: Arc<dyn CliHarnessBackend>,
    descriptor: HarnessDescriptor,
}

/// Immutable [`HarnessRegistry`] built once from the concrete [`CliHarnessBackend`] classes and
/// their loaded [`HarnessDefinitionFile`] entries.
pub struct DefaultHarnessRegistry {
    entries: Vec<RegisteredHarness>,
    by_id: HashMap<HarnessId, usize>,
}

impl fmt::Debug for DefaultHarnessRegistry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let ids: Vec<&str> = self
            .entries
            .iter()
            .map(|entry| entry.descriptor.harness_id.as_str())
            .collect();
        f.debug_struct("DefaultHarnessRegistry")
            .field("harnesses", &ids)
            .finish()
    }
}

impl Default for DefaultHarnessRegistry {
    fn default() -> Self {
        Self::new(Vec::new())
    }
}

impl DefaultHarnessRegistry {
    #[must_use]
    pub fn new(definitions: Vec<HarnessDefinitionFile>) -> Self {
        Self::with_backends(built_in_backends(), definitions)
    }

    #[must_use]
    pub fn with_backends(
        backends: Vec<Arc<dyn CliHarnessBackend>>,
        definitions: Vec<HarnessDefinitionFile>,
    ) -> Self {
        let mut defs_by_id: HashMap<HarnessId, HarnessDefinitionFile> =
            HashMap::with_capacity(definitions.len());
        for def in definitions {
            defs_by_id.insert(def.harness_id.clone(), def);
        }

        let mut staged: Vec<(RegistrySortKey, RegisteredHarness)> =
            Vec::with_capacity(backends.len());

        for (builtin_idx, backend) in backends.into_iter().enumerate() {
            let id = backend.harness_id();
            let class_name = backend.class_name();
            let matched_def = defs_by_id.remove(&id).filter(|def| {
                if def.harness_class != class_name {
                    tracing::warn!(
                        harness_id = %id,
                        expected_class = class_name,
                        found_class = %def.harness_class,
                        "ignoring harness definition with mismatched harness_class"
                    );
                    return false;
                }
                true
            });

            let (sort_key, descriptor) = match matched_def {
                Some(def) => {
                    let key = (
                        0_u8,
                        def.sort_index.is_none(),
                        def.sort_index.unwrap_or(0),
                        id.as_str().to_owned(),
                        builtin_idx,
                    );
                    let desc = HarnessDescriptor {
                        harness_id: id,
                        harness_class: class_name.to_owned(),
                        display_name: def.display_name,
                        binary_name: def.binary_name.clone(),
                        capabilities: backend.harness_capabilities(),
                        commands: harness_commands_to_specs(&def.binary_name, &def.commands),
                        models: def.models,
                        default_model: def.default_model,
                        install_hint: def.install_hint,
                        checked_versions: def.checked_versions,
                    };
                    (key, desc)
                }
                None => {
                    let key = (1_u8, false, 0_u32, String::new(), builtin_idx);
                    let desc = HarnessDescriptor {
                        harness_id: id,
                        harness_class: class_name.to_owned(),
                        display_name: backend.display_name().to_owned(),
                        binary_name: backend.binary_name().to_owned(),
                        capabilities: backend.harness_capabilities(),
                        commands: Vec::new(),
                        models: Vec::new(),
                        default_model: None,
                        install_hint: None,
                        checked_versions: None,
                    };
                    (key, desc)
                }
            };

            staged.push((sort_key, RegisteredHarness { backend, descriptor }));
        }

        staged.sort_by(|(key_a, _), (key_b, _)| key_a.cmp(key_b));

        let mut entries = Vec::with_capacity(staged.len());
        let mut by_id = HashMap::with_capacity(staged.len());
        for (_, item) in staged {
            let idx = entries.len();
            by_id.insert(item.descriptor.harness_id.clone(), idx);
            entries.push(item);
        }

        Self { entries, by_id }
    }
}

impl HarnessRegistry for DefaultHarnessRegistry {
    fn get(&self, id: &HarnessId) -> Option<Arc<dyn CliHarnessBackend>> {
        self.by_id
            .get(id)
            .and_then(|&idx| self.entries.get(idx))
            .map(|entry| Arc::clone(&entry.backend))
    }

    fn all(&self) -> Vec<Arc<dyn CliHarnessBackend>> {
        self.entries
            .iter()
            .map(|entry| Arc::clone(&entry.backend))
            .collect()
    }

    fn descriptor(&self, id: &HarnessId) -> Option<HarnessDescriptor> {
        self.by_id
            .get(id)
            .and_then(|&idx| self.entries.get(idx))
            .map(|entry| entry.descriptor.clone())
    }
}

/// Returns the ordered list of registered harness IDs in `registry`.
#[must_use]
pub fn known_harness_ids(registry: &dyn HarnessRegistry) -> Vec<String> {
    registry
        .all()
        .into_iter()
        .map(|backend| backend.harness_id().as_str().to_owned())
        .collect()
}

/// Resolves the [`CliHarnessBackend`] in `registry` whose binary name matches `cli_bin`
/// (accepting bare binary names, full paths, and Windows `.exe`/`.cmd`/`.bat` shims).
#[must_use]
pub fn find_harness_by_binary(
    registry: &dyn HarnessRegistry,
    cli_bin: &str,
) -> Option<Arc<dyn CliHarnessBackend>> {
    let trimmed = cli_bin.trim();
    let filename = trimmed.rsplit(['/', '\\']).next().unwrap_or(trimmed);
    let lower = filename.to_ascii_lowercase();
    let stem = lower
        .strip_suffix(".exe")
        .or_else(|| lower.strip_suffix(".cmd"))
        .or_else(|| lower.strip_suffix(".bat"))
        .unwrap_or(&lower);
    if stem.is_empty() {
        return None;
    }

    registry
        .descriptors()
        .into_iter()
        .find(|desc| desc.binary_name.eq_ignore_ascii_case(stem))
        .and_then(|desc| registry.get(&desc.harness_id))
}

#[cfg(test)]
mod tests {
    use flow_contracts::{EffortId, HarnessCommandDef, HarnessModelDef};

    use super::*;

    #[test]
    fn registry_merges_class_identity_with_definition_data_and_resolves_binaries()
    -> Result<(), Box<dyn std::error::Error>> {
        let defs = vec![
            HarnessDefinitionFile {
                schema_version: 1,
                harness_id: HarnessId::new("Codex"),
                harness_class: "CodexHarness".to_owned(),
                display_name: "Codex Custom".to_owned(),
                binary_name: "codex-custom".to_owned(),
                install_hint: Some("npm i -g @openai/codex".to_owned()),
                checked_versions: Some(">=0.114".to_owned()),
                commands: vec![
                    HarnessCommandDef {
                        command: "/usage".to_owned(),
                        label: "Usage".to_owned(),
                        description: "Show usage".to_owned(),
                        args: Some(vec!["usage".to_owned(), "--json".to_owned()]),
                        output_parser: None,
                    },
                    HarnessCommandDef {
                        command: "/compact".to_owned(),
                        label: "Compact".to_owned(),
                        description: "Interactive only".to_owned(),
                        args: None,
                        output_parser: None,
                    },
                ],
                models: vec![HarnessModelDef {
                    id: "gpt-5.4".to_owned(),
                    label: "GPT-5.4".to_owned(),
                    efforts: vec![EffortId::new("low"), EffortId::new("xhigh")],
                    default_effort: Some(EffortId::new("xhigh")),
                    price_per_mtok: None,
                }],
                default_model: Some("gpt-5.4".to_owned()),
                sort_index: Some(1),
            },
            HarnessDefinitionFile {
                schema_version: 1,
                harness_id: HarnessId::new("ClaudeCode"),
                harness_class: "ClaudeCodeHarness".to_owned(),
                display_name: "Claude Code".to_owned(),
                binary_name: "claude".to_owned(),
                install_hint: None,
                checked_versions: None,
                commands: Vec::new(),
                models: Vec::new(),
                default_model: None,
                sort_index: Some(2),
            },
        ];

        let registry = DefaultHarnessRegistry::new(defs);
        let ids = known_harness_ids(&registry);
        assert_eq!(&ids[..2], &["Codex", "ClaudeCode"]);
        assert!(registry.get(&HarnessId::new("UnknownHarness")).is_none());

        let codex_desc = registry
            .descriptor(&HarnessId::new("Codex"))
            .ok_or("missing Codex descriptor")?;
        assert_eq!(codex_desc.harness_class, "CodexHarness");
        assert_eq!(codex_desc.display_name, "Codex Custom");
        assert_eq!(codex_desc.binary_name, "codex-custom");
        assert_eq!(codex_desc.default_model.as_deref(), Some("gpt-5.4"));
        assert_eq!(codex_desc.checked_versions.as_deref(), Some(">=0.114"));
        assert_eq!(codex_desc.commands.len(), 2);
        assert_eq!(
            codex_desc.commands[0].cli_args_preview,
            "codex-custom usage --json"
        );
        assert!(codex_desc.commands[0].supports_inline_run);
        assert_eq!(codex_desc.commands[1].cli_args_preview, "/compact");
        assert!(!codex_desc.commands[1].supports_inline_run);
        assert_eq!(
            codex_desc.models[0].efforts,
            vec![EffortId::new("low"), EffortId::new("xhigh")]
        );

        let by_bin = find_harness_by_binary(&registry, "/opt/bin/codex-custom.cmd")
            .ok_or("expected codex-custom binary match")?;
        assert_eq!(by_bin.harness_id(), HarnessId::new("Codex"));
        assert!(find_harness_by_binary(&registry, "/opt/bin/nonexistent").is_none());

        Ok(())
    }
}
