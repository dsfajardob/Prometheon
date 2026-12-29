#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! Agents, flows and session templates a plugin contributes (`contributes.agents`, `flows`,
//! `session_templates`): a read-only layer of the definitions between the shipped files and the
//! user's (a user file wins by id), present while the plugin is installed, approved for its files
//! as they are now and on at app level. The files are read from the plugin's package and never
//! written: an edit through the API writes the user's own copy. Contributed flows are flow
//! templates, under the user's `flow-templates` files. A contributed file brings no host grant
//! and no YOLO switch (those start at their safe value) and may not be a custom program; the
//! plugin changes it names stay an agent-file or flow-node layer, which the enablement resolver
//! never lets turn a plugin on or raise a permission setting. Only local and bundled packages
//! contribute: a Git plugin's files exist only as copies inside projects.

use std::{
    collections::{BTreeMap, BTreeSet},
    io::Read,
    path::{Path, PathBuf},
};

use flow_contracts::{
    AgentConfigFile, AgentId, AgentProfile, FieldValidationError, FlowId, HarnessRegistry,
    InstalledPluginRecord, LibrarySourceKind, LibrarySourcesConfigFile, PluginContributions,
    PluginId, PluginState, PrometheonPluginManifest, SessionTemplateConfigFile,
    is_safe_relative_path,
};
use serde_json::Value;

use crate::{
    agent_configs::agent_profile_from_config_file,
    definitions::{
        ensure_no_secret, json_stem, load_agent_definition_entries, load_flow_definition_entries,
        load_session_definition_entries,
    },
    error::DaemonError,
    flow_configs::parse_valid_flow_config_value,
    library_db::LibraryConfigStore,
    plugins_routes::{listed_in, open_package_file},
    routes::AppState,
    sessions_routes::validate_session_template_config,
};

/// Labels of contributed sources start with this, then `<plugin id>/<file>`.
const LABEL_PREFIX: &str = "plugin:";
const MAX_DEFINITION_BYTES: u64 = 10 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DefKind {
    Agents,
    Flows,
    SessionTemplates,
}

impl DefKind {
    const ALL: [Self; 3] = [Self::Agents, Self::Flows, Self::SessionTemplates];

    fn files(self, c: &PluginContributions) -> &[String] {
        match self {
            Self::Agents => &c.agents,
            Self::Flows => &c.flows,
            Self::SessionTemplates => &c.session_templates,
        }
    }

    fn field(self) -> &'static str {
        match self {
            Self::Agents => "contributes.agents",
            Self::Flows => "contributes.flows",
            Self::SessionTemplates => "contributes.session_templates",
        }
    }

    /// The `{FLOW_DATA_DIR}` folders of the user's own files of this kind.
    fn user_dirs(self) -> &'static [&'static str] {
        match self {
            Self::Agents => &["agents"],
            Self::Flows => &["flow-templates", "flows"],
            Self::SessionTemplates => &["session-templates"],
        }
    }

    fn shipped(self) -> Vec<(String, String)> {
        match self {
            Self::Agents => load_agent_definition_entries(),
            Self::Flows => load_flow_definition_entries(),
            Self::SessionTemplates => load_session_definition_entries(),
        }
    }

    /// The kind whose index is rebuilt from the user folder `dir`, if any.
    pub(crate) fn of_user_dir(dir: &Path) -> Option<Self> {
        (dir.file_name()? == "agents").then_some(Self::Agents)
    }
}

/// A contributed file as read from the package.
#[derive(Clone, Debug)]
pub(crate) struct Contributed {
    kind: DefKind,
    rel: String,
    raw: String,
}

fn stem(rel: &str) -> Option<&str> {
    json_stem(Path::new(rel).file_name()?.to_str()?)
}

fn contributions(m: Option<&PrometheonPluginManifest>) -> Option<&PluginContributions> {
    m?.contributes.as_ref()
}

/// Reads the files the manifest contributes from the package in `dir`; else the refused field
/// and why.
pub(crate) fn read_contributed(
    dir: &Path,
    m: &PrometheonPluginManifest,
) -> Result<Vec<Contributed>, (String, String)> {
    let mut out = Vec::new();
    let Some(c) = contributions(Some(m)) else {
        return Ok(out);
    };
    for kind in DefKind::ALL {
        for rel in kind.files(c) {
            let read = || {
                let mut raw = String::new();
                let file = open_package_file(&dir.join(rel)).ok()?;
                file.take(MAX_DEFINITION_BYTES)
                    .read_to_string(&mut raw)
                    .ok()?;
                Some(raw)
            };
            let raw = (is_safe_relative_path(rel) && stem(rel).is_some())
                .then(read)
                .flatten()
                .ok_or_else(|| {
                    let reason = format!("'{rel}' cannot be read as a JSON definition file.");
                    (format!("{}.{rel}", kind.field()), reason)
                })?;
            out.push(Contributed {
                kind,
                rel: rel.clone(),
                raw,
            });
        }
    }
    Ok(out)
}

/// The checks the definition import routes and the index make: no secret, the schema, a safe
/// id (equal to the file's stem, as the index keys files), CLI ids, `harness_class` and
/// `engine_class`, the flow's visual-only End. Returns the id.
fn validate(c: &Contributed, registry: &dyn HarnessRegistry) -> Result<String, String> {
    let value: Value = serde_json::from_str(&c.raw).map_err(|e| e.to_string())?;
    ensure_no_secret(&value).map_err(|e| e.message)?;
    let id = match c.kind {
        DefKind::Agents => {
            let cfg: AgentConfigFile = serde_json::from_value(value).map_err(|e| e.to_string())?;
            // A plugin may not bring host code, pre-approved or not.
            if cfg.runtime_kind.as_deref() == Some("custom_program") {
                return Err("a contributed agent may not be a custom program".to_owned());
            }
            agent_profile_from_config_file(&cfg, registry, 0)?;
            cfg.agent_id.to_string()
        }
        DefKind::Flows => parse_valid_flow_config_value(value, Some(false))?
            .0
            .flow_id
            .to_string(),
        DefKind::SessionTemplates => {
            let cfg: SessionTemplateConfigFile =
                serde_json::from_value(value).map_err(|e| e.to_string())?;
            validate_session_template_config(&cfg).map_err(|errs| {
                (errs.into_iter().map(|e| e.message))
                    .collect::<Vec<_>>()
                    .join("; ")
            })?;
            cfg.template_id
        }
    };
    if stem(&c.rel) != Some(id.as_str()) {
        return Err(format!("the file name does not match the id '{id}'"));
    }
    Ok(id)
}

/// Validates plugin `own`'s contributed files at preview, install, update and roll back: 422
/// naming the file of an invalid definition, or of an id (or an agent name, trimmed and case
/// ignored) a shipped definition, the user's own file or another installed plugin already
/// defines (with that owner).
pub(crate) fn check_contributed(
    st: &AppState,
    own: &str,
    files: &[Contributed],
) -> Result<(), DaemonError> {
    check_contributed_in(&st.data_dir, st.harness_registry.as_ref(), own, files)
}

/// [`check_contributed`] against the app data folder `data_dir` and `registry` (the offline
/// plugin check passes an empty temporary folder).
pub(crate) fn check_contributed_in(
    data_dir: &Path,
    registry: &dyn HarnessRegistry,
    own: &str,
    files: &[Contributed],
) -> Result<(), DaemonError> {
    let cfg = LibraryConfigStore::new(data_dir).load()?;
    let mut seen = BTreeSet::new();
    let mut taken = None;
    let mut own_names: Vec<(String, String)> = Vec::new();
    for c in files {
        let field = format!("{}.{}", c.kind.field(), c.rel);
        let refuse = |code: &str, message: String| {
            DaemonError::FieldValidation(vec![FieldValidationError {
                field: field.clone(),
                code: code.to_owned(),
                message,
            }])
        };
        let id = validate(c, registry)
            .map_err(|m| refuse("invalid_definition", format!("'{}' is refused: {m}", c.rel)))?;
        let shipped = || (c.kind.shipped().iter()).any(|(n, _)| json_stem(n) == Some(&id));
        let user = || {
            let file = format!("{id}.json");
            (c.kind.user_dirs().iter()).any(|d| data_dir.join(d).join(&file).exists())
        };
        let defines = |r: &&InstalledPluginRecord| {
            contributions(r.manifest.as_ref())
                .is_some_and(|k| (c.kind.files(k).iter()).any(|f| stem(f) == Some(&id)))
        };
        let mut plugins = cfg.installed_plugins.iter().flatten();
        let other = plugins
            .clone()
            .filter(|r| r.plugin_id.as_str() != own)
            .find(defines);
        // An update keeps the ids its installed version brought, whatever copy the user made.
        let kept = plugins.any(|r| r.plugin_id.as_str() == own && defines(&r));
        let owner = if !seen.insert((c.kind as u8, id.clone())) {
            Some("another file of this plugin".to_owned())
        } else if shipped() {
            Some("a shipped definition".to_owned())
        } else if !kept && user() {
            Some("your own definition".to_owned())
        } else {
            other.map(|r| format!("the plugin '{}'", r.plugin_id))
        };
        if let Some(owner) = owner {
            let message = format!("The id '{id}' is already defined by {owner}.");
            return Err(refuse("definition_collision", message));
        }
        // Agent names are unique too: the index keeps one agent per name.
        let Some((_, name, key)) = (c.kind == DefKind::Agents)
            .then(|| agent_name(&c.raw))
            .flatten()
        else {
            continue;
        };
        let names = taken.get_or_insert_with(|| taken_agent_names(data_dir, &cfg, own));
        let holder = (names.iter())
            .find(|(k, other_id, _)| *k == key && *other_id != id)
            .map(|(_, other_id, owner)| format!("the agent '{other_id}' ({owner})"))
            .or_else(|| (own_names.iter().find(|(k, _)| *k == key)).map(|(_, f)| f.clone()));
        if let Some(holder) = holder {
            let message = format!("The name '{name}' is already used by {holder}.");
            return Err(refuse("definition_collision", message));
        }
        own_names.push((key, format!("another file of this plugin ('{}')", c.rel)));
    }
    Ok(())
}

/// The id, the name and the name as compared (trimmed, case ignored) of the agent file `raw`.
fn agent_name(raw: &str) -> Option<(String, String, String)> {
    let v: Value = serde_json::from_str(raw).ok()?;
    let name = v.get("name")?.as_str()?.trim().to_owned();
    let key = name.to_lowercase();
    Some((v.get("agent_id")?.as_str()?.to_owned(), name, key))
}

/// Every agent name a contributed agent of plugin `own` may not take, as `(compared name, id,
/// owner)`: the shipped agents, the user's own files and every other installed plugin's
/// contributed agents, on or off.
fn taken_agent_names(
    data_dir: &Path,
    cfg: &LibrarySourcesConfigFile,
    own: &str,
) -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    let mut add = |raw: &str, owner: &str| {
        if let Some((id, _, key)) = agent_name(raw) {
            out.push((key, id, owner.to_owned()));
        }
    };
    for (_, raw) in DefKind::Agents.shipped() {
        add(&raw, "a shipped definition");
    }
    let user = std::fs::read_dir(data_dir.join("agents"))
        .into_iter()
        .flatten();
    for path in user.flatten().map(|e| e.path()) {
        let is_json = path
            .file_name()
            .and_then(|n| json_stem(n.to_str()?))
            .is_some();
        if let Some(raw) = is_json
            .then(|| std::fs::read_to_string(&path).ok())
            .flatten()
        {
            add(&raw, "your own definition");
        }
    }
    for r in (cfg.installed_plugins.iter().flatten()).filter(|r| r.plugin_id.as_str() != own) {
        let (Some(dir), Some(m)) = (package_dir(cfg, r), r.manifest.as_ref()) else {
            continue;
        };
        let owner = format!("the plugin '{}'", r.plugin_id);
        for c in
            (read_contributed(&dir, m).into_iter().flatten()).filter(|c| c.kind == DefKind::Agents)
        {
            add(&c.raw, &owner);
        }
    }
    out
}

/// The package folder of `r` on this machine: a local or bundled plugin's (a Git plugin's files
/// exist only as copies inside projects).
fn package_dir(cfg: &LibrarySourcesConfigFile, r: &InstalledPluginRecord) -> Option<PathBuf> {
    match cfg.sources.iter().find(|s| s.id == r.source_id) {
        Some(s) if matches!(s.kind, LibrarySourceKind::LocalFolder) => Some(s.location.clone()),
        Some(s) if matches!(s.kind, LibrarySourceKind::BuiltinPlugin) => Some(s.location.clone()),
        Some(_) | None => None,
    }
    .map(PathBuf::from)
}

/// `raw` with every write-capable (or unknown-plugin) switch and YOLO switch at its safe value.
fn safe_defaults(
    kind: DefKind,
    raw: &str,
    declared: &[(&PluginId, &[flow_contracts::PluginAgentSwitchDef])],
) -> String {
    let Ok(mut v) = serde_json::from_str::<Value>(raw) else {
        return raw.to_owned();
    };
    if let Some(o) = v.as_object_mut() {
        match kind {
            DefKind::Agents => {
                if let Some(plugins) = o.get_mut("plugins").and_then(Value::as_object_mut) {
                    for (pid, entry) in plugins.iter_mut() {
                        let plugin_id = PluginId::new(pid.clone());
                        if let Some(switches) =
                            entry.get_mut("switches").and_then(Value::as_object_mut)
                        {
                            for (sid, v) in switches.iter_mut() {
                                if v.as_bool() == Some(true)
                                    && flow_engine::plugin_enablement::switch_may_write(
                                        &plugin_id, sid, declared,
                                    )
                                {
                                    *v = Value::Bool(false);
                                }
                            }
                        }
                    }
                }
                if let Ok(parsed) = serde_json::from_value::<flow_contracts::AgentConfigFile>(
                    Value::Object(o.clone()),
                ) {
                    for (k, v) in &parsed.extra {
                        if v.as_bool() == Some(true)
                            && flow_engine::plugin_enablement::legacy_switch_may_write(k, declared)
                        {
                            o.remove(k);
                        }
                    }
                }
            }
            DefKind::Flows => {
                o.insert("is_template".to_owned(), Value::Bool(true));
                if let Some(s) = o.get_mut("settings").and_then(Value::as_object_mut) {
                    s.remove("auto_resolve_gates");
                    s.remove("auto_answer_questions");
                }
            }
            DefKind::SessionTemplates => {
                o.insert("yolo_default".to_owned(), Value::Bool(false));
            }
        }
    }
    v.to_string()
}

/// The contributed files of `kind` as `(label, json)` sources, from every plugin installed,
/// approved for its files as they are now and on at app level whose package is on this machine
/// (a local or bundled folder). Plugins that are off are not read at all.
pub(crate) fn layer(data_dir: &Path, kind: DefKind) -> Vec<(String, String)> {
    let declared = crate::plugin_context::installed_plugin_switches(data_dir);
    let declared_refs: Vec<(&PluginId, &[flow_contracts::PluginAgentSwitchDef])> = declared
        .iter()
        .map(|(id, defs)| (id, defs.as_slice()))
        .collect();
    let mut out = Vec::new();
    for (id, dir, manifest) in active(data_dir, kind) {
        let Ok(files) = read_contributed(&dir, &manifest) else {
            continue;
        };
        for c in files.into_iter().filter(|c| c.kind == kind) {
            let label = format!("{LABEL_PREFIX}{id}/{}", c.rel);
            out.push((label, safe_defaults(kind, &c.raw, &declared_refs)));
        }
    }
    out
}

/// The plugins whose contributions of `kind` [`layer`] reads: installed, on at app level, listed
/// On (approved for their files as they are now) and on this machine, with their package folder
/// and manifest as listed.
fn active(data_dir: &Path, kind: DefKind) -> Vec<(PluginId, PathBuf, PrometheonPluginManifest)> {
    let Ok(cfg) = LibraryConfigStore::new(data_dir).load() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for r in (cfg.installed_plugins.iter().flatten()).filter(|r| r.app_enabled) {
        if contributions(r.manifest.as_ref()).is_none_or(|c| kind.files(c).is_empty()) {
            continue;
        }
        let Some(dir) = package_dir(&cfg, r) else {
            continue;
        };
        let id = r.plugin_id.as_str();
        match listed_in(&cfg, &[], false, id) {
            Some(e) if e.state == PluginState::On && e.manifest.plugin_id == id => {
                out.push((r.plugin_id.clone(), dir, e.manifest));
            }
            Some(_) | None => {}
        }
    }
    out
}

/// Leaves out of `agents` those a plugin contributed that [`layer`] no longer reads (the plugin
/// is turned off, or its files changed and need approval), whatever the index still holds. Reads
/// the plugin list only when an agent came from a plugin; never reindexes.
pub(crate) async fn hide_inactive_agents(data_dir: &Path, agents: &mut Vec<AgentProfile>) {
    let inactive = inactive_agent_ids(data_dir, agents).await;
    agents.retain(|a| !inactive.contains_key(&a.id));
}

/// The agents of `agents` a plugin contributed that [`layer`] no longer reads, with that plugin.
pub(crate) async fn inactive_agent_ids(
    data_dir: &Path,
    agents: &[AgentProfile],
) -> BTreeMap<AgentId, PluginId> {
    let from_plugin = |a: &AgentProfile| a.ui_meta.as_ref()?.source_plugin_id.clone();
    let contributed: Vec<(AgentId, PluginId)> = (agents.iter())
        .filter_map(|a| Some((a.id.clone(), from_plugin(a)?)))
        .collect();
    if contributed.is_empty() {
        return BTreeMap::new();
    }
    let dir = data_dir.to_path_buf();
    let read = tokio::task::spawn_blocking(move || active(&dir, DefKind::Agents));
    let on: BTreeSet<PluginId> = (read.await.unwrap_or_default().into_iter())
        .map(|(id, _, _)| id)
        .collect();
    (contributed.into_iter())
        .filter(|(_, p)| !on.contains(p))
        .collect()
}

/// The session templates besides plugin `own`'s: the user's `session-templates` files and those
/// other plugins on at app level contribute (a template that cannot be read is left out).
pub(crate) fn session_templates_besides(
    data_dir: &Path,
    own: &PluginId,
) -> Vec<SessionTemplateConfigFile> {
    let kind = DefKind::SessionTemplates;
    let contributed = (layer(data_dir, kind).into_iter())
        .filter(|(label, _)| source_plugin_id(label).as_ref() != Some(own))
        .map(|(_, raw)| raw);
    let user = std::fs::read_dir(data_dir.join(kind.user_dirs()[0]));
    let user = (user.into_iter().flatten().flatten()).map(|e| e.path());
    let user = user
        .filter(|p| p.file_name().and_then(|n| json_stem(n.to_str()?)).is_some())
        .filter_map(|p| std::fs::read_to_string(p).ok());
    (contributed.chain(user))
        .filter_map(|raw| serde_json::from_str(&raw).ok())
        .collect()
}

/// The plugin a source label of [`layer`] names.
pub(crate) fn source_plugin_id(label: &str) -> Option<PluginId> {
    let rest = label.strip_prefix(LABEL_PREFIX)?;
    Some(PluginId::new(rest.split_once('/')?.0))
}

/// Rebuilds the agent and disk-flow indexes so contributed definitions and legacy switch
/// migrations follow the installed plugins' state.
pub(crate) async fn reindex(st: &AppState) -> Result<(), DaemonError> {
    let _guard = crate::definition_history::lock_definition_writes().await;
    let registry = st.harness_registry.as_ref();
    crate::agent_configs::seed_preconfigured_agents(&st.db, &st.data_dir, registry).await?;
    crate::flow_configs::sync_disk_flows_into_db(&st.db, &st.data_dir).await
}

fn contributed_ids(m: Option<&PrometheonPluginManifest>, kind: DefKind) -> Vec<String> {
    let files = contributions(m).map_or(&[][..], |c| kind.files(c));
    files
        .iter()
        .filter_map(|f| stem(f))
        .map(str::to_owned)
        .collect()
}

/// The contributed agents and flows of `m` no user file overrides and `next` (the version an
/// update or roll back moves to) no longer brings: what leaves the definitions with them.
pub(crate) fn live_ids(
    data_dir: &Path,
    m: Option<&PrometheonPluginManifest>,
    next: Option<&PrometheonPluginManifest>,
) -> (Vec<AgentId>, Vec<FlowId>) {
    let ids = |kind: DefKind| -> Vec<String> {
        let kept = contributed_ids(next, kind);
        let user = |id: &str| {
            data_dir
                .join(kind.user_dirs()[0])
                .join(format!("{id}.json"))
        };
        (contributed_ids(m, kind).into_iter())
            .filter(|id| !kept.contains(id) && !user(id).exists())
            .collect()
    };
    let agents = ids(DefKind::Agents).into_iter().map(AgentId::new);
    let flows = ids(DefKind::Flows).into_iter().map(FlowId::new);
    (agents.collect(), flows.collect())
}
