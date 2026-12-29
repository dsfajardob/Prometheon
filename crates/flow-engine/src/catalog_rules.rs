//! Pure model catalog layer merging, CLI refresh diffing, and removed-model
//! warning detection. No filesystem, process, or network I/O lives here.

use std::collections::{BTreeMap, BTreeSet};

use flow_contracts::catalog::{
    CatalogDiffModelEntry, CatalogEntryProvenance, CatalogHarnessEntry, CatalogModelChange,
    CatalogModelEntry, CatalogRefreshDiff, HarnessModelDef, MergedHarnessCatalog,
    RemovedModelWarning,
};
use flow_contracts::{AgentConfigFile, AgentProfile, AgentRuntimeConfig, HarnessId, TokenUsage};

/// Estimates the USD cost of `usage` on `harness` and `model` (or the catalog's default model)
/// from the catalog's `price_per_mtok`; `None` when the model has no catalog price.
#[must_use]
pub fn estimate_cost_usd(
    catalogs: &BTreeMap<HarnessId, HarnessCatalogView>,
    harness: &HarnessId,
    model: Option<&str>,
    usage: TokenUsage,
) -> Option<f64> {
    let catalog = catalogs.get(harness)?;
    let model = model.or(catalog.default_model.as_deref())?;
    let price = catalog
        .entries
        .iter()
        .find(|e| e.model.id == model)?
        .model
        .price_per_mtok?;
    #[allow(clippy::cast_precision_loss)]
    let cost = (usage.input_tokens as f64)
        .mul_add(price.input, usage.output_tokens as f64 * price.output)
        / 1_000_000.0;
    Some(cost)
}

/// Lightweight read-only view of an agent's model binding for catalog checks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentModelRef {
    pub agent_id: String,
    pub agent_name: String,
    pub harness_id: Option<HarnessId>,
    pub model: String,
}

impl From<&AgentProfile> for AgentModelRef {
    fn from(profile: &AgentProfile) -> Self {
        let (harness_id, model) = match &profile.runtime {
            AgentRuntimeConfig::CliHarness {
                provider, model, ..
            } => (Some(provider.clone()), model.clone()),
            AgentRuntimeConfig::CustomProgram { .. } => (None, String::new()),
        };
        Self {
            agent_id: profile.id.as_str().to_owned(),
            agent_name: profile.name.clone(),
            harness_id,
            model,
        }
    }
}

impl From<&AgentConfigFile> for AgentModelRef {
    fn from(config: &AgentConfigFile) -> Self {
        let is_non_harness = matches!(
            config.runtime_kind.as_deref(),
            Some("custom_program" | "code_node")
        );
        Self {
            agent_id: config.agent_id.as_str().to_owned(),
            agent_name: config.name.clone(),
            harness_id: (!is_non_harness).then(|| config.provider.clone()),
            model: if is_non_harness {
                String::new()
            } else {
                config.model.clone()
            },
        }
    }
}

/// Active merged catalog entries and optional default model for a single harness.
#[derive(Clone, Debug, PartialEq)]
pub struct HarnessCatalogView {
    pub entries: Vec<CatalogModelEntry>,
    pub default_model: Option<String>,
}

impl HarnessCatalogView {
    #[must_use]
    pub fn new(entries: Vec<CatalogModelEntry>, default_model: Option<String>) -> Self {
        Self {
            entries,
            default_model,
        }
    }

    #[must_use]
    pub fn from_shipped_models(models: &[HarnessModelDef], default_model: Option<String>) -> Self {
        Self {
            entries: merge_catalog_layers(models, None, None),
            default_model,
        }
    }
}

/// Merges shipped, CLI-refreshed, and user-override model layers key-by-key by
/// `model.id`. Precedence is `User > Cli > Shipped`, preserving shipped/base
/// order first, then newly added CLI models, then newly added user models.
#[must_use]
pub fn merge_catalog_layers(
    shipped: &[HarnessModelDef],
    cli_refreshed: Option<&[HarnessModelDef]>,
    user_overrides: Option<&[HarnessModelDef]>,
) -> Vec<CatalogModelEntry> {
    let cli_by_id = index_models_by_id(cli_refreshed.unwrap_or(&[]));
    let user_by_id = index_models_by_id(user_overrides.unwrap_or(&[]));

    let mut seen: BTreeSet<&str> = BTreeSet::new();
    let mut merged = Vec::new();
    let layers = [
        (shipped, CatalogEntryProvenance::Shipped),
        (cli_refreshed.unwrap_or(&[]), CatalogEntryProvenance::Cli),
        (user_overrides.unwrap_or(&[]), CatalogEntryProvenance::User),
    ];
    for (models, default_prov) in layers {
        for model in models {
            let id = model.id.as_str();
            if !seen.insert(id) {
                continue;
            }
            let (chosen, provenance) = if let Some(&user_model) = user_by_id.get(id) {
                (user_model, CatalogEntryProvenance::User)
            } else if let Some(&cli_model) = cli_by_id.get(id) {
                (cli_model, CatalogEntryProvenance::Cli)
            } else {
                (model, default_prov)
            };
            merged.push(CatalogModelEntry {
                model: chosen.clone(),
                provenance,
                removed: None,
            });
        }
    }

    merged
}

/// Merges a harness's shipped models with an optional persisted
/// [`CatalogHarnessEntry`], marking entries in `removed_model_ids` unless
/// explicitly kept in `user_overrides`.
#[must_use]
pub fn merge_harness_catalog(
    shipped: &[HarnessModelDef],
    entry: Option<&CatalogHarnessEntry>,
) -> Vec<CatalogModelEntry> {
    let Some(entry) = entry else {
        return merge_catalog_layers(shipped, None, None);
    };
    let cli = (!entry.cli_models.is_empty()).then_some(entry.cli_models.as_slice());
    let user = (!entry.user_overrides.is_empty()).then_some(entry.user_overrides.as_slice());
    let mut merged = merge_catalog_layers(shipped, cli, user);

    if entry.removed_model_ids.is_empty() {
        return merged;
    }
    let removed_ids: BTreeSet<&str> = entry.removed_model_ids.iter().map(String::as_str).collect();
    let user_ids: BTreeSet<&str> = entry
        .user_overrides
        .iter()
        .map(|model| model.id.as_str())
        .collect();
    for item in &mut merged {
        let id = item.model.id.as_str();
        if removed_ids.contains(id) && !user_ids.contains(id) {
            item.removed = Some(true);
        }
    }
    merged
}

/// A harness's merged catalog plus the ordered replacements to suggest for a model it no
/// longer lists. The saved default model wins over the shipped one.
#[must_use]
pub fn merged_harness_catalog_with_suggestions(
    shipped: &[HarnessModelDef],
    shipped_default_model: Option<&str>,
    entry: Option<&CatalogHarnessEntry>,
) -> MergedHarnessCatalog {
    let entries = merge_harness_catalog(shipped, entry);
    let default_model = entry
        .and_then(|entry| entry.default_model.as_deref())
        .or(shipped_default_model);
    let suggestions =
        order_suggested_replacements(&collect_active_model_ids(&entries), default_model);
    MergedHarnessCatalog {
        entries,
        suggestions,
    }
}

/// A CLI's model listing says which ids exist, nothing more: an id already in `current`
/// keeps its entry (label, efforts, price), a new id gets a bare entry.
#[must_use]
pub fn cli_listing_as_models(
    current: &[HarnessModelDef],
    listed_ids: &[String],
) -> Vec<HarnessModelDef> {
    let current_by_id = index_models_by_id(current);
    listed_ids
        .iter()
        .map(|id| {
            current_by_id
                .get(id.as_str())
                .map_or_else(|| bare_model(id), |model| (*model).clone())
        })
        .collect()
}

fn bare_model(id: &str) -> HarnessModelDef {
    HarnessModelDef {
        id: id.to_owned(),
        label: id.to_owned(),
        efforts: Vec::new(),
        default_effort: None,
        price_per_mtok: None,
        supports_vision: None,
        local: None,
        tokenizer: None,
    }
}

/// Extracts non-removed models from a merged catalog in order.
#[must_use]
pub fn active_catalog_models(entries: &[CatalogModelEntry]) -> Vec<HarnessModelDef> {
    entries
        .iter()
        .filter(|entry| entry.removed != Some(true))
        .map(|entry| entry.model.clone())
        .collect()
}

/// Resolves whether `model_id` supports vision from merged catalog entries (active entries
/// checked first) or `HarnessDescriptor.models` (`descriptor_models`). Returns `None` when
/// the model is unknown or its `supports_vision` flag is unset; never hardcodes model IDs.
#[must_use]
pub fn model_supports_vision(
    model_id: &str,
    catalog_entries: Option<&[CatalogModelEntry]>,
    descriptor_models: Option<&[HarnessModelDef]>,
) -> Option<bool> {
    let trimmed = model_id.trim();
    if trimmed.is_empty() {
        return None;
    }
    let from_catalog = catalog_entries.and_then(|entries| {
        entries
            .iter()
            .find(|entry| entry.removed != Some(true) && entry.model.id == trimmed)
            .and_then(|entry| entry.model.supports_vision)
    });
    from_catalog.or_else(|| {
        descriptor_models.and_then(|models| {
            models
                .iter()
                .find(|model| model.id == trimmed)
                .and_then(|model| model.supports_vision)
        })
    })
}

/// Computes `added`, `changed`, and `removed` models between `current` and
/// `refreshed`, skipping any model ID in `user_locked_ids` so user overrides are
/// never clobbered or reported as removed by a CLI refresh.
#[must_use]
pub fn compute_catalog_refresh_diff(
    current: &[HarnessModelDef],
    refreshed: &[HarnessModelDef],
    user_locked_ids: &BTreeSet<String>,
) -> CatalogRefreshDiff {
    let current_by_id = index_models_by_id(current);
    let refreshed_by_id = index_models_by_id(refreshed);

    let mut added = Vec::new();
    let mut changed = Vec::new();
    let mut removed = Vec::new();

    let mut seen_refreshed: BTreeSet<&str> = BTreeSet::new();
    for model in refreshed {
        let id = model.id.as_str();
        if !seen_refreshed.insert(id) || user_locked_ids.contains(id) {
            continue;
        }
        let latest_refreshed = refreshed_by_id.get(id).map_or(model, |latest| *latest);
        match current_by_id.get(id) {
            None => added.push(CatalogDiffModelEntry {
                harness_id: None,
                model: latest_refreshed.clone(),
                provenance: Some(CatalogEntryProvenance::Cli),
            }),
            Some(prev) => {
                if *prev != latest_refreshed {
                    changed.push(CatalogModelChange {
                        harness_id: None,
                        before: (*prev).clone(),
                        after: latest_refreshed.clone(),
                    });
                }
            }
        }
    }

    let mut seen_current: BTreeSet<&str> = BTreeSet::new();
    for model in current {
        let id = model.id.as_str();
        if !seen_current.insert(id) || user_locked_ids.contains(id) {
            continue;
        }
        if !refreshed_by_id.contains_key(id) {
            let latest_current = current_by_id.get(id).map_or(model, |latest| *latest);
            removed.push(CatalogDiffModelEntry {
                harness_id: None,
                model: latest_current.clone(),
                provenance: None,
            });
        }
    }

    CatalogRefreshDiff {
        harness_id: None,
        added,
        changed,
        removed,
    }
}

/// Harness-tagged variant of [`compute_catalog_refresh_diff`].
#[must_use]
pub fn compute_harness_catalog_refresh_diff(
    harness_id: &HarnessId,
    current: &[HarnessModelDef],
    refreshed: &[HarnessModelDef],
    user_locked_ids: &BTreeSet<String>,
) -> CatalogRefreshDiff {
    let mut diff = compute_catalog_refresh_diff(current, refreshed, user_locked_ids);
    diff.harness_id = Some(harness_id.clone());
    for entry in &mut diff.added {
        entry.harness_id = Some(harness_id.clone());
    }
    for change in &mut diff.changed {
        change.harness_id = Some(harness_id.clone());
    }
    for entry in &mut diff.removed {
        entry.harness_id = Some(harness_id.clone());
    }
    diff
}

fn find_removed_models_iter<'a>(
    agents: impl IntoIterator<Item = (&'a str, &'a str, Option<&'a HarnessId>, &'a str)>,
    catalogs: &BTreeMap<HarnessId, HarnessCatalogView>,
) -> Vec<RemovedModelWarning> {
    let mut warnings = Vec::new();
    for (agent_id, agent_name, harness_id, model) in agents {
        let Some(harness_id) = harness_id else {
            continue;
        };
        let missing_model = model.trim();
        if missing_model.is_empty() {
            continue;
        }
        let Some(catalog) = catalogs.get(harness_id) else {
            continue;
        };

        let active_ids = collect_active_model_ids(&catalog.entries);
        if active_ids.contains(&missing_model) {
            continue;
        }

        let suggested_replacements =
            order_suggested_replacements(&active_ids, catalog.default_model.as_deref());
        warnings.push(RemovedModelWarning {
            agent_id: agent_id.to_owned(),
            agent_name: agent_name.to_owned(),
            harness_id: harness_id.clone(),
            missing_model: missing_model.to_owned(),
            suggested_replacements,
        });
    }
    warnings
}

/// Inspects agent model references against active per-harness catalogs without
/// mutating any agent. Ignores empty/unset models and agents without a harness
/// catalog (such as custom programs).
#[must_use]
pub fn find_agents_with_removed_models(
    agents: &[AgentModelRef],
    catalogs: &BTreeMap<HarnessId, HarnessCatalogView>,
) -> Vec<RemovedModelWarning> {
    find_removed_models_iter(
        agents.iter().map(|a| {
            (
                a.agent_id.as_str(),
                a.agent_name.as_str(),
                a.harness_id.as_ref(),
                a.model.as_str(),
            )
        }),
        catalogs,
    )
}

/// Convenience wrapper over [`find_agents_with_removed_models`] for [`AgentProfile`] slices.
#[must_use]
pub fn find_agent_profiles_with_removed_models(
    agents: &[AgentProfile],
    catalogs: &BTreeMap<HarnessId, HarnessCatalogView>,
) -> Vec<RemovedModelWarning> {
    find_removed_models_iter(
        agents.iter().map(|p| {
            let (harness_id, model) = match &p.runtime {
                AgentRuntimeConfig::CliHarness {
                    provider, model, ..
                } => (Some(provider), model.as_str()),
                AgentRuntimeConfig::CustomProgram { .. } => (None, ""),
            };
            (p.id.as_str(), p.name.as_str(), harness_id, model)
        }),
        catalogs,
    )
}

/// Convenience wrapper over [`find_agents_with_removed_models`] for [`AgentConfigFile`] slices.
#[must_use]
pub fn find_agent_configs_with_removed_models(
    agents: &[AgentConfigFile],
    catalogs: &BTreeMap<HarnessId, HarnessCatalogView>,
) -> Vec<RemovedModelWarning> {
    find_removed_models_iter(
        agents.iter().map(|c| {
            let is_non_harness = matches!(
                c.runtime_kind.as_deref(),
                Some("custom_program" | "code_node")
            );
            (
                c.agent_id.as_str(),
                c.name.as_str(),
                (!is_non_harness).then_some(&c.provider),
                if is_non_harness { "" } else { c.model.as_str() },
            )
        }),
        catalogs,
    )
}

fn index_models_by_id(models: &[HarnessModelDef]) -> BTreeMap<&str, &HarnessModelDef> {
    let mut by_id = BTreeMap::new();
    for model in models {
        by_id.insert(model.id.as_str(), model);
    }
    by_id
}

fn collect_active_model_ids(entries: &[CatalogModelEntry]) -> Vec<&str> {
    let mut seen = BTreeSet::new();
    let mut active = Vec::new();
    for entry in entries {
        if entry.removed == Some(true) {
            continue;
        }
        let trimmed = entry.model.id.trim();
        if trimmed.is_empty() || !seen.insert(trimmed) {
            continue;
        }
        active.push(trimmed);
    }
    active
}

fn order_suggested_replacements(active_ids: &[&str], default_model: Option<&str>) -> Vec<String> {
    let Some(default_trimmed) = default_model.map(str::trim).filter(|s| !s.is_empty()) else {
        return active_ids.iter().map(|&id| id.to_owned()).collect();
    };
    if !active_ids.contains(&default_trimmed) {
        return active_ids.iter().map(|&id| id.to_owned()).collect();
    }
    let mut ordered = Vec::with_capacity(active_ids.len());
    ordered.push(default_trimmed.to_owned());
    for &id in active_ids {
        if id != default_trimmed {
            ordered.push(id.to_owned());
        }
    }
    ordered
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;
    use std::path::PathBuf;

    use flow_contracts::catalog::EffortId;
    use flow_contracts::{
        AgentCategory, AgentId, InvocationBudgets, OutputContract, ToolPermissions,
    };

    use super::*;

    fn sample_model(id: &str, label: &str, efforts: &[&str]) -> HarnessModelDef {
        HarnessModelDef {
            id: id.to_owned(),
            label: label.to_owned(),
            efforts: efforts.iter().map(|e| EffortId::new(*e)).collect(),
            default_effort: efforts.first().map(|e| EffortId::new(*e)),
            price_per_mtok: None,
            supports_vision: None,
            local: None,
            tokenizer: None,
        }
    }

    fn sample_cli_agent(id: &str, name: &str, harness: &str, model: &str) -> AgentProfile {
        AgentProfile {
            id: AgentId::new(id),
            project_id: None,
            name: name.to_owned(),
            role: "Role".to_owned(),
            avatar_cas_hash: None,
            runtime: AgentRuntimeConfig::CliHarness {
                provider: HarnessId::new(harness),
                model: model.to_owned(),
                effort: None,
                system_prompt: String::new(),
                main_prompt: "{{brief}}".to_owned(),
                tools: ToolPermissions {
                    read: true,
                    edit: false,
                    shell: false,
                    web: false,
                    library_item_ids: Vec::new(),
                },
                asset_worker: None,
            },
            output_contract: OutputContract::Any,
            budgets: InvocationBudgets {
                timeout_secs: NonZeroU32::MIN,
                max_turns: None,
                max_consults: None,
            },
            ui_meta: Some(flow_contracts::AgentUiMetadata {
                category: AgentCategory::Dev,
                ..flow_contracts::AgentUiMetadata::default()
            }),
            created_at_utc_ms: 0,
            updated_at_utc_ms: 0,
            loop_guard: None,
            archived_at_utc_ms: None,
            deleted_at_utc_ms: None,
        }
    }

    #[test]
    fn merge_catalog_layers_enforces_user_over_cli_over_shipped_and_deterministic_order() {
        let shipped = vec![
            sample_model("m1", "Shipped 1", &["low"]),
            sample_model("m2", "Shipped 2", &["medium"]),
            sample_model("m3", "Shipped 3", &[]),
        ];
        let cli = vec![
            sample_model("m2", "CLI 2", &["high"]),
            sample_model("m4", "CLI 4", &["low"]),
        ];
        let user = vec![
            sample_model("m1", "User 1", &["xhigh"]),
            sample_model("m4", "User 4", &["high"]),
            sample_model("m5", "User 5", &[]),
        ];

        let merged = merge_catalog_layers(&shipped, Some(&cli), Some(&user));
        let ids: Vec<&str> = merged.iter().map(|e| e.model.id.as_str()).collect();
        assert_eq!(ids, vec!["m1", "m2", "m3", "m4", "m5"]);

        assert_eq!(merged[0].provenance, CatalogEntryProvenance::User);
        assert_eq!(merged[0].model.label, "User 1");
        assert_eq!(merged[1].provenance, CatalogEntryProvenance::Cli);
        assert_eq!(merged[1].model.label, "CLI 2");
        assert_eq!(merged[2].provenance, CatalogEntryProvenance::Shipped);
        assert_eq!(merged[2].model.label, "Shipped 3");
        assert_eq!(merged[3].provenance, CatalogEntryProvenance::User);
        assert_eq!(merged[3].model.label, "User 4");
        assert_eq!(merged[4].provenance, CatalogEntryProvenance::User);
        assert_eq!(merged[4].model.label, "User 5");
    }

    #[test]
    fn merge_harness_catalog_respects_removed_unless_in_user_overrides() {
        let shipped = vec![
            sample_model("m1", "Model 1", &[]),
            sample_model("m2", "Model 2", &[]),
        ];
        let entry = CatalogHarnessEntry {
            harness_id: HarnessId::new("ClaudeCode"),
            cli_models: Vec::new(),
            user_overrides: vec![sample_model("m2", "Pinned 2", &[])],
            removed_model_ids: vec!["m1".to_owned(), "m2".to_owned()],
            default_model: Some("m2".to_owned()),
            refreshed_at_utc_ms: None,
            login_status: None,
            cli_version: None,
        };

        let merged = merge_harness_catalog(&shipped, Some(&entry));
        assert_eq!(merged[0].model.id, "m1");
        assert_eq!(merged[0].removed, Some(true));
        assert_eq!(merged[1].model.id, "m2");
        assert_eq!(merged[1].removed, None);

        let active = active_catalog_models(&merged);
        assert_eq!(active.len(), 1);
        assert_eq!(active[0].id, "m2");
    }

    #[test]
    fn cli_listing_keeps_known_entries_and_suggestions_put_the_default_first() {
        let shipped = vec![
            sample_model("a", "Model A", &["low", "high"]),
            sample_model("b", "Model B", &["low"]),
            sample_model("c", "Model C", &[]),
        ];
        let listed = cli_listing_as_models(&shipped, &["b".to_owned(), "new".to_owned()]);
        assert_eq!(listed[0], shipped[1]);
        assert_eq!(listed[1].label, "new");
        assert!(listed[1].efforts.is_empty());
        let diff = compute_catalog_refresh_diff(&shipped, &listed, &BTreeSet::new());
        assert!(diff.changed.is_empty());
        assert_eq!(diff.added.len(), 1);
        assert_eq!(diff.removed.len(), 2);

        let entry = CatalogHarnessEntry {
            harness_id: HarnessId::new("ClaudeCode"),
            cli_models: Vec::new(),
            user_overrides: Vec::new(),
            removed_model_ids: vec!["a".to_owned()],
            default_model: Some("c".to_owned()),
            refreshed_at_utc_ms: None,
            login_status: None,
            cli_version: None,
        };
        let merged = merged_harness_catalog_with_suggestions(&shipped, Some("b"), Some(&entry));
        assert_eq!(merged.entries.len(), 3);
        assert_eq!(merged.suggestions, ["c", "b"]);
        let shipped_only = merged_harness_catalog_with_suggestions(&shipped, Some("b"), None);
        assert_eq!(shipped_only.suggestions, ["b", "a", "c"]);
    }

    #[test]
    fn compute_catalog_refresh_diff_classifies_added_changed_removed_and_respects_user_locks() {
        let current = vec![
            sample_model("keep-same", "Same", &["low"]),
            sample_model("changed-cli", "Old Label", &["low"]),
            sample_model("changed-locked", "User Label", &["high"]),
            sample_model("removed-cli", "Gone", &[]),
            sample_model("removed-locked", "User Kept", &[]),
        ];
        let refreshed = vec![
            sample_model("keep-same", "Same", &["low"]),
            sample_model("changed-cli", "New Label", &["low", "high"]),
            sample_model("changed-locked", "Upstream Label", &["low"]),
            sample_model("added-cli", "Fresh Model", &["medium"]),
            sample_model("added-locked", "User Defined Earlier", &[]),
        ];
        let locked: BTreeSet<String> = ["changed-locked", "removed-locked", "added-locked"]
            .into_iter()
            .map(str::to_owned)
            .collect();

        let diff = compute_catalog_refresh_diff(&current, &refreshed, &locked);
        assert_eq!(diff.added.len(), 1);
        assert_eq!(diff.added[0].model.id, "added-cli");
        assert_eq!(diff.added[0].provenance, Some(CatalogEntryProvenance::Cli));

        assert_eq!(diff.changed.len(), 1);
        assert_eq!(diff.changed[0].before.id, "changed-cli");
        assert_eq!(diff.changed[0].before.label, "Old Label");
        assert_eq!(diff.changed[0].after.label, "New Label");

        assert_eq!(diff.removed.len(), 1);
        assert_eq!(diff.removed[0].model.id, "removed-cli");
    }

    #[test]
    fn find_agents_with_removed_models_orders_suggestions_and_does_not_mutate_agents() {
        let claude = HarnessId::new("ClaudeCode");
        let codex = HarnessId::new("Codex");

        let mut catalogs = BTreeMap::new();
        catalogs.insert(
            claude.clone(),
            HarnessCatalogView::new(
                vec![
                    CatalogModelEntry {
                        model: sample_model("claude-haiku-4-5", "Haiku", &[]),
                        provenance: CatalogEntryProvenance::Shipped,
                        removed: None,
                    },
                    CatalogModelEntry {
                        model: sample_model("claude-sonnet-4-6", "Sonnet", &[]),
                        provenance: CatalogEntryProvenance::Cli,
                        removed: None,
                    },
                    CatalogModelEntry {
                        model: sample_model("claude-opus-4-6", "Opus", &[]),
                        provenance: CatalogEntryProvenance::Shipped,
                        removed: None,
                    },
                    CatalogModelEntry {
                        model: sample_model("claude-legacy", "Legacy", &[]),
                        provenance: CatalogEntryProvenance::Shipped,
                        removed: Some(true),
                    },
                ],
                Some("claude-sonnet-4-6".to_owned()),
            ),
        );
        catalogs.insert(
            codex,
            HarnessCatalogView::from_shipped_models(
                &[sample_model("gpt-5.4", "GPT 5.4", &[])],
                None,
            ),
        );

        let mut custom_agent = sample_cli_agent("agt_custom", "Custom", "ClaudeCode", "missing");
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

        let agents = vec![
            sample_cli_agent("agt_missing", "Reviewer", "ClaudeCode", "claude-legacy"),
            sample_cli_agent("agt_valid", "Coder", "ClaudeCode", "claude-opus-4-6"),
            sample_cli_agent("agt_empty", "Default", "ClaudeCode", "   "),
            sample_cli_agent("agt_unknown_harness", "Other", "UnknownCli", "anything"),
            custom_agent,
        ];
        let snapshot = agents.clone();

        let warnings = find_agent_profiles_with_removed_models(&agents, &catalogs);
        assert_eq!(agents, snapshot);
        assert_eq!(warnings.len(), 1);
        assert_eq!(warnings[0].agent_id, "agt_missing");
        assert_eq!(warnings[0].agent_name, "Reviewer");
        assert_eq!(warnings[0].harness_id, claude);
        assert_eq!(warnings[0].missing_model, "claude-legacy");
        assert_eq!(
            warnings[0].suggested_replacements,
            vec!["claude-sonnet-4-6", "claude-haiku-4-5", "claude-opus-4-6"]
        );
    }

    #[test]
    fn model_supports_vision_resolves_catalog_then_descriptor_without_hardcoding() {
        let m = |id: &str, v: Option<bool>| HarnessModelDef {
            supports_vision: v,
            ..sample_model(id, id, &[])
        };
        let shipped = [
            m("m-vis", Some(true)),
            m("m-blind", Some(false)),
            m("m-unset", None),
            m("m-rem", Some(false)),
        ];
        let entry = CatalogHarnessEntry {
            harness_id: HarnessId::new("CustomCli"),
            cli_models: vec![m("m-cli", Some(false))],
            user_overrides: vec![m("m-blind", Some(true)), m("m-vis", None)],
            removed_model_ids: vec!["m-rem".to_owned()],
            default_model: None,
            refreshed_at_utc_ms: None,
            login_status: None,
            cli_version: None,
        };
        let merged = merge_harness_catalog(&shipped, Some(&entry));
        for (id, cat, desc, want) in [
            ("m-vis", false, true, Some(true)),
            ("m-blind", false, true, Some(false)),
            ("m-unset", false, true, None),
            ("m-unknown", true, true, None),
            (" ", true, true, None),
            ("m-blind", true, true, Some(true)),
            ("m-vis", true, true, Some(true)),
            ("m-cli", true, false, Some(false)),
            ("m-rem", true, false, None),
            ("m-rem", true, true, Some(false)),
        ] {
            assert_eq!(
                model_supports_vision(id, cat.then_some(&merged), desc.then_some(&shipped)),
                want,
                "{id} {cat} {desc}"
            );
        }
    }
}
