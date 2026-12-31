use std::{
    collections::BTreeMap,
    fmt,
    sync::{Arc, RwLock},
};

use flow_contracts::{
    CliHarnessBackend, DiscoveredModels, HarnessCommandDef, HarnessCommandSpec,
    HarnessDefinitionFile, HarnessDescriptor, HarnessEnvFacts, HarnessId, HarnessRegistry,
    ModelPrice,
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

struct RegisteredHarness {
    backend: Arc<dyn CliHarnessBackend>,
    descriptor: HarnessDescriptor,
    estimate_defaults: Option<flow_contracts::catalog::HarnessEstimateDefaults>,
    env_facts: Option<HarnessEnvFacts>,
    sub_agent_token_accounting: Option<flow_contracts::SubAgentTokenAccounting>,
}

impl RegisteredHarness {
    fn from_backend(backend: Arc<dyn CliHarnessBackend>) -> Self {
        let descriptor = HarnessDescriptor {
            multi_agent: backend.multi_agent_way(),
            harness_id: backend.harness_id(),
            harness_class: backend.class_name().to_owned(),
            display_name: backend.display_name().to_owned(),
            binary_name: backend.binary_name().to_owned(),
            capabilities: backend.harness_capabilities(),
            commands: Vec::new(),
            models: Vec::new(),
            default_model: None,
            install_hint: None,
            checked_versions: None,
            polling_tools: Vec::new(),
        };
        Self {
            backend,
            descriptor,
            estimate_defaults: None,
            env_facts: None,
            sub_agent_token_accounting: None,
        }
    }
}

/// [`HarnessRegistry`] built at daemon start from the concrete [`CliHarnessBackend`] classes
/// and their loaded [`HarnessDefinitionFile`] entries, overlaying live CLI-discovered models
/// and user-saved model prices as they arrive.
pub struct DefaultHarnessRegistry {
    entries: Vec<RegisteredHarness>,
    /// Model prices the user saved since start (FTR-PRICING): they are served at once.
    saved_prices: RwLock<Vec<(HarnessId, String, ModelPrice)>>,
    /// Live models discovered from installed CLIs at boot warm-up or `POST /api/harnesses/refresh`.
    discovered_models: RwLock<BTreeMap<HarnessId, DiscoveredModels>>,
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
    /// Builds the registry once at daemon start by pairing the concrete [`CliHarnessBackend`]
    /// classes with `definitions`. Like every other definition file, models or settings added to a
    /// user's harness definition file appear after a daemon restart (no live reloading).
    ///
    /// When a definition's `binary_name` collides with one already accepted (or another harness
    /// class's default binary), a warning naming both harness IDs is logged and that harness is
    /// registered from its class's own defaults (ignoring that file's data).
    #[must_use]
    pub fn new(mut definitions: Vec<HarnessDefinitionFile>) -> Self {
        let backends = built_in_backends();
        let mut claimed_bins: Vec<(String, HarnessId)> = backends
            .iter()
            .map(|b| (b.binary_name().trim().to_owned(), b.harness_id()))
            .collect();
        let mut paired: Vec<(Arc<dyn CliHarnessBackend>, Option<HarnessDefinitionFile>)> =
            Vec::with_capacity(backends.len());

        for backend in backends {
            let id = backend.harness_id();
            let class_name = backend.class_name();
            let matched_def = definitions
                .iter()
                .position(|def| def.harness_id == id)
                .map(|idx| definitions.swap_remove(idx))
                .filter(|def| {
                    if def.harness_class != class_name {
                        tracing::warn!(
                            harness_id = %id,
                            expected_class = class_name,
                            found_class = %def.harness_class,
                            "ignoring harness definition with mismatched harness_class"
                        );
                        return false;
                    }
                    let supported_parsers = backend.output_parsers();
                    if let Some(bad_cmd) = def.commands.iter().find(|cmd| {
                        cmd.output_parser
                            .as_deref()
                            .is_some_and(|parser| !supported_parsers.contains(&parser))
                    }) {
                        tracing::warn!(
                            harness_id = %id,
                            command = %bad_cmd.command,
                            output_parser = ?bad_cmd.output_parser,
                            "ignoring harness definition with unsupported output_parser"
                        );
                        return false;
                    }
                    true
                });
            paired.push((backend, matched_def));
        }

        for def in &definitions {
            tracing::warn!(
                harness_id = %def.harness_id,
                harness_class = %def.harness_class,
                "ignoring harness definition with no matching harness class"
            );
        }

        paired.sort_by_key(|(_, def)| def.as_ref().and_then(|d| d.sort_index).unwrap_or(u32::MAX));

        let mut staged: Vec<(Option<u32>, RegisteredHarness)> = Vec::with_capacity(paired.len());
        for (backend, matched_def) in paired {
            match matched_def {
                Some(def) => {
                    let id = backend.harness_id();
                    let candidate_bin = def.binary_name.trim();
                    if let Some((_, existing_id)) = claimed_bins.iter().find(|(bin, owner)| {
                        *owner != id && bin.eq_ignore_ascii_case(candidate_bin)
                    }) {
                        tracing::warn!(
                            binary_name = %def.binary_name,
                            existing_harness_id = %existing_id,
                            colliding_harness_id = %id,
                            "ignoring harness definition for '{}' with duplicate binary_name '{}' already claimed by '{}'",
                            id,
                            def.binary_name,
                            existing_id
                        );
                        staged.push((None, RegisteredHarness::from_backend(backend)));
                    } else {
                        if let Some((slot, _)) =
                            claimed_bins.iter_mut().find(|(_, owner)| *owner == id)
                        {
                            candidate_bin.clone_into(slot);
                        }
                        let env_facts = def.env_facts();
                        let descriptor = HarnessDescriptor {
                            multi_agent: backend.multi_agent_way(),
                            harness_id: id,
                            harness_class: backend.class_name().to_owned(),
                            display_name: def.display_name,
                            binary_name: def.binary_name.clone(),
                            capabilities: backend.harness_capabilities(),
                            commands: harness_commands_to_specs(&def.binary_name, &def.commands),
                            models: def.models,
                            default_model: def.default_model,
                            install_hint: def.install_hint,
                            checked_versions: def.checked_versions,
                            polling_tools: def.polling_tools,
                        };
                        staged.push((
                            def.sort_index,
                            RegisteredHarness {
                                backend,
                                descriptor,
                                estimate_defaults: def.estimate_defaults,
                                env_facts,
                                sub_agent_token_accounting: def.sub_agent_token_accounting,
                            },
                        ));
                    }
                }
                None => staged.push((None, RegisteredHarness::from_backend(backend))),
            }
        }

        staged.sort_by_key(|(sort_index, _)| sort_index.unwrap_or(u32::MAX));
        let entries = staged.into_iter().map(|(_, entry)| entry).collect();
        Self {
            entries,
            saved_prices: RwLock::new(Vec::new()),
            discovered_models: RwLock::new(BTreeMap::new()),
        }
    }
}

impl HarnessRegistry for DefaultHarnessRegistry {
    fn get(&self, id: &HarnessId) -> Option<Arc<dyn CliHarnessBackend>> {
        self.entries
            .iter()
            .find(|entry| entry.descriptor.harness_id == *id)
            .map(|entry| Arc::clone(&entry.backend))
    }

    fn all(&self) -> Vec<Arc<dyn CliHarnessBackend>> {
        self.entries
            .iter()
            .map(|entry| Arc::clone(&entry.backend))
            .collect()
    }

    fn descriptor(&self, id: &HarnessId) -> Option<HarnessDescriptor> {
        let mut descriptor = (self.entries.iter())
            .find(|entry| entry.descriptor.harness_id == *id)
            .map(|entry| entry.descriptor.clone())?;
        if let Ok(discovered_map) = self.discovered_models.read()
            && let Some(discovered) = discovered_map.get(id)
            && !discovered.models.is_empty()
        {
            let static_by_id: BTreeMap<String, flow_contracts::HarnessModelDef> = descriptor
                .models
                .iter()
                .map(|m| (m.id.clone(), m.clone()))
                .collect();
            descriptor.models = discovered
                .models
                .iter()
                .cloned()
                .map(|mut live| {
                    if let Some(prev) = static_by_id.get(&live.id) {
                        if live.price_per_mtok.is_none() {
                            live.price_per_mtok = prev.price_per_mtok;
                        }
                        if live.local.is_none() {
                            live.local = prev.local;
                        }
                        if live.tokenizer.is_none() {
                            live.tokenizer.clone_from(&prev.tokenizer);
                        }
                        if live.supports_vision.is_none() {
                            live.supports_vision = prev.supports_vision;
                        }
                    }
                    live
                })
                .collect();
            descriptor.default_model = discovered.default_model.clone().or_else(|| {
                descriptor
                    .default_model
                    .filter(|d| descriptor.models.iter().any(|m| &m.id == d))
            });
        }
        if let Ok(saved) = self.saved_prices.read() {
            for (_, model, price) in saved.iter().filter(|(h, _, _)| h == id) {
                if let Some(m) = descriptor.models.iter_mut().find(|m| &m.id == model) {
                    m.price_per_mtok = Some(*price);
                }
            }
        }
        Some(descriptor)
    }

    fn set_model_price(&self, id: &HarnessId, model: &str, price: ModelPrice) {
        if let Ok(mut saved) = self.saved_prices.write() {
            saved.retain(|(h, m, _)| !(h == id && m == model));
            saved.push((id.clone(), model.to_owned(), price));
        }
    }

    fn set_discovered_models(&self, discovered: BTreeMap<HarnessId, DiscoveredModels>) {
        if let Ok(mut slot) = self.discovered_models.write() {
            *slot = discovered;
        }
    }

    fn estimate_defaults(
        &self,
        id: &HarnessId,
    ) -> Option<flow_contracts::catalog::HarnessEstimateDefaults> {
        self.entries
            .iter()
            .find(|entry| entry.descriptor.harness_id == *id)
            .and_then(|entry| entry.estimate_defaults)
    }

    fn env_facts(&self, id: &HarnessId) -> Option<HarnessEnvFacts> {
        self.entries
            .iter()
            .find(|entry| entry.descriptor.harness_id == *id)
            .and_then(|entry| entry.env_facts.clone())
    }

    fn sub_agent_token_accounting(
        &self,
        id: &HarnessId,
    ) -> flow_contracts::SubAgentTokenAccounting {
        self.entries
            .iter()
            .find(|entry| entry.descriptor.harness_id == *id)
            .and_then(|entry| entry.sub_agent_token_accounting)
            .unwrap_or_default()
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
    use flow_contracts::{
        EffortId, HarnessCapabilities, HarnessCommandDef, HarnessModelDef, SubAgentTokenAccounting,
    };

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
                polling_tools: Vec::new(),
                estimate_defaults: None,
                login_env_names: None,
                billing_env_vars: None,
                isolation_limits: None,
                sub_agent_token_accounting: None,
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
                    supports_vision: None,
                    local: None,
                    tokenizer: None,
                }],
                default_model: Some("gpt-5.4".to_owned()),
                sort_index: Some(1),
                billing_mode: None,
                billing_signal: None,
            },
            HarnessDefinitionFile {
                schema_version: 1,
                harness_id: HarnessId::new("ClaudeCode"),
                harness_class: "ClaudeCodeHarness".to_owned(),
                display_name: "Claude Code".to_owned(),
                binary_name: "claude".to_owned(),
                install_hint: None,
                checked_versions: None,
                polling_tools: Vec::new(),
                estimate_defaults: None,
                login_env_names: None,
                billing_env_vars: None,
                isolation_limits: None,
                sub_agent_token_accounting: None,
                commands: Vec::new(),
                models: Vec::new(),
                default_model: None,
                sort_index: Some(2),
                billing_mode: None,
                billing_signal: None,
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
        assert!(codex_desc.commands[0].args.is_some());
        assert_eq!(codex_desc.commands[1].cli_args_preview, "/compact");
        assert!(codex_desc.commands[1].args.is_none());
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

    #[test]
    fn registry_ignores_colliding_binary_name_and_keeps_all_six_harnesses()
    -> Result<(), Box<dyn std::error::Error>> {
        let defs = vec![
            HarnessDefinitionFile {
                schema_version: 1,
                harness_id: HarnessId::new("ClaudeCode"),
                harness_class: "ClaudeCodeHarness".to_owned(),
                display_name: "Claude Custom".to_owned(),
                binary_name: "claude".to_owned(),
                install_hint: None,
                checked_versions: None,
                polling_tools: Vec::new(),
                estimate_defaults: None,
                login_env_names: None,
                billing_env_vars: None,
                isolation_limits: None,
                sub_agent_token_accounting: None,
                commands: Vec::new(),
                models: Vec::new(),
                default_model: None,
                sort_index: Some(10),
                billing_mode: None,
                billing_signal: None,
            },
            HarnessDefinitionFile {
                schema_version: 1,
                harness_id: HarnessId::new("Codex"),
                harness_class: "CodexHarness".to_owned(),
                display_name: "Codex Colliding".to_owned(),
                binary_name: "claude".to_owned(),
                install_hint: Some("ignored".to_owned()),
                checked_versions: None,
                polling_tools: Vec::new(),
                estimate_defaults: None,
                login_env_names: None,
                billing_env_vars: None,
                isolation_limits: None,
                sub_agent_token_accounting: None,
                commands: Vec::new(),
                models: Vec::new(),
                default_model: None,
                sort_index: Some(1),
                billing_mode: None,
                billing_signal: None,
            },
        ];

        let registry = DefaultHarnessRegistry::new(defs);
        let ids = known_harness_ids(&registry);
        assert_eq!(ids.len(), 6);
        for expected in [
            "ClaudeCode",
            "Codex",
            "Antigravity",
            "Pi",
            "Hermes",
            "OpenCode",
        ] {
            assert!(
                ids.iter().any(|id| id == expected),
                "missing harness '{expected}' in {ids:?}"
            );
        }

        let codex = registry
            .descriptor(&HarnessId::new("Codex"))
            .ok_or("missing Codex descriptor")?;
        assert_eq!(codex.display_name, "Codex");
        assert_eq!(codex.binary_name, "codex");
        assert!(codex.install_hint.is_none());

        let claude = registry
            .descriptor(&HarnessId::new("ClaudeCode"))
            .ok_or("missing ClaudeCode descriptor")?;
        assert_eq!(claude.display_name, "Claude Custom");
        assert_eq!(claude.binary_name, "claude");

        assert_eq!(
            find_harness_by_binary(&registry, "claude").map(|h| h.harness_id()),
            Some(HarnessId::new("ClaudeCode"))
        );
        assert_eq!(
            find_harness_by_binary(&registry, "codex").map(|h| h.harness_id()),
            Some(HarnessId::new("Codex"))
        );
        Ok(())
    }

    #[test]
    fn registry_descriptors_carry_class_capabilities() -> Result<(), Box<dyn std::error::Error>> {
        let defs = vec![HarnessDefinitionFile {
            schema_version: 1,
            harness_id: HarnessId::new("Antigravity"),
            harness_class: "AntigravityHarness".to_owned(),
            display_name: "Antigravity".to_owned(),
            binary_name: "agy".to_owned(),
            install_hint: None,
            checked_versions: None,
            polling_tools: Vec::new(),
            estimate_defaults: None,
            login_env_names: None,
            billing_env_vars: None,
            isolation_limits: None,
            sub_agent_token_accounting: Some(SubAgentTokenAccounting::IncludedInParent),
            commands: Vec::new(),
            models: Vec::new(),
            default_model: None,
            sort_index: Some(1),
            billing_mode: None,
            billing_signal: None,
        }];
        let registry = DefaultHarnessRegistry::new(defs);

        for backend in registry.all() {
            let desc = registry
                .descriptor(&backend.harness_id())
                .ok_or("missing descriptor")?;
            assert_eq!(desc.capabilities, backend.harness_capabilities());
        }
        let agy = registry
            .descriptor(&HarnessId::new("Antigravity"))
            .ok_or("missing Antigravity descriptor")?;
        assert_eq!(
            agy.capabilities,
            HarnessCapabilities {
                structured_stream: true,
                plan_windows: true,
                list_models: true,
                asset_generation: true,
                ..HarnessCapabilities::default()
            }
        );
        // The file's accounting is read through the registry; a harness whose file does not
        // say, or that has no file, is not reported.
        let accounting = |id: &str| registry.sub_agent_token_accounting(&HarnessId::new(id));
        assert_eq!(
            accounting("Antigravity"),
            SubAgentTokenAccounting::IncludedInParent
        );
        assert_eq!(
            accounting("ClaudeCode"),
            SubAgentTokenAccounting::NotReported
        );
        assert_eq!(accounting("nope"), SubAgentTokenAccounting::NotReported);
        Ok(())
    }
}
