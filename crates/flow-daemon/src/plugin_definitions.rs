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
//! written: an edit through the API writes the user's own copy. Contributed flows join the
//! created-flows index. A contributed file brings no host grant and no YOLO switch (those start
//! at their safe value); the plugin changes it names stay an agent-file or flow-node layer, which
//! the enablement resolver never lets turn a plugin on or raise a permission setting.

use std::{
    collections::BTreeSet,
    io::Read,
    path::{Path, PathBuf},
};

use axum::http::StatusCode;
use flow_contracts::{
    AgentConfigFile, AgentId, FieldValidationError, FlowId, HarnessRegistry, InstalledPluginRecord,
    LibrarySourceKind, NodeKind, PluginContributions, PluginId, PluginRefusal, PluginState,
    PrometheonPluginManifest, SessionTemplateConfigFile, is_safe_relative_path,
};
use serde_json::Value;

use crate::{
    agent_configs::{agent_profile_from_config_file, seed_preconfigured_agents},
    definitions::{
        ensure_no_secret, json_stem, load_agent_definition_entries, load_flow_definition_entries,
        load_session_definition_entries,
    },
    error::{DaemonError, Spec002ApiError},
    flow_configs::{parse_valid_flow_config_value, sync_disk_flows_into_db},
    library_db::LibraryConfigStore,
    plugins_routes::{listed_in, open_package_file},
    routes::AppState,
    sessions_routes::validate_session_template_config,
    workspace_stores::WorkspaceLookup,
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
            Self::Flows => &["flows", "flow-templates"],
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
        match dir.file_name()?.to_str()? {
            "agents" => Some(Self::Agents),
            "flows" => Some(Self::Flows),
            _ => None,
        }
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

/// Validates plugin `own`'s contributed files at preview, install and update: 422 naming the
/// file of an invalid definition, or of an id a shipped definition, the user's own file or
/// another installed plugin already defines (with that owner).
pub(crate) fn check_contributed(
    st: &AppState,
    own: &str,
    files: &[Contributed],
) -> Result<(), DaemonError> {
    let cfg = LibraryConfigStore::new(&st.data_dir).load()?;
    let mut seen = BTreeSet::new();
    for c in files {
        let field = format!("{}.{}", c.kind.field(), c.rel);
        let refuse = |code: &str, message: String| {
            DaemonError::FieldValidation(vec![FieldValidationError {
                field: field.clone(),
                code: code.to_owned(),
                message,
            }])
        };
        let id = validate(c, st.harness_registry.as_ref())
            .map_err(|m| refuse("invalid_definition", format!("'{}' is refused: {m}", c.rel)))?;
        let shipped = || (c.kind.shipped().iter()).any(|(n, _)| json_stem(n) == Some(&id));
        let user = || {
            let file = format!("{id}.json");
            (c.kind.user_dirs().iter()).any(|d| st.data_dir.join(d).join(&file).exists())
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
    }
    Ok(())
}

/// `raw` with every host grant and YOLO switch at its safe value.
fn safe_defaults(kind: DefKind, raw: &str) -> String {
    let Ok(mut v) = serde_json::from_str::<Value>(raw) else {
        return raw.to_owned();
    };
    if let Some(o) = v.as_object_mut() {
        match kind {
            DefKind::Agents => {
                o.remove("brain_write");
                o.remove("custom_program_enabled");
            }
            DefKind::Flows => {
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
    let Ok(cfg) = LibraryConfigStore::new(data_dir).load() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for r in (cfg.installed_plugins.iter().flatten()).filter(|r| r.app_enabled) {
        if contributions(r.manifest.as_ref()).is_none_or(|c| kind.files(c).is_empty()) {
            continue;
        }
        let dir = match cfg.sources.iter().find(|s| s.id == r.source_id) {
            Some(s) if matches!(s.kind, LibrarySourceKind::LocalFolder) => &s.location,
            Some(s) if matches!(s.kind, LibrarySourceKind::BuiltinPlugin) => &s.location,
            Some(_) | None => continue,
        };
        let id = r.plugin_id.as_str();
        let Some(e) = listed_in(&cfg, &[], false, id) else {
            continue;
        };
        if e.state != PluginState::On || e.manifest.plugin_id != id {
            continue;
        }
        let Ok(files) = read_contributed(&PathBuf::from(dir), &e.manifest) else {
            continue;
        };
        for c in files.into_iter().filter(|c| c.kind == kind) {
            let label = format!("{LABEL_PREFIX}{id}/{}", c.rel);
            out.push((label, safe_defaults(kind, &c.raw)));
        }
    }
    out
}

/// The plugin a source label of [`layer`] names.
pub(crate) fn source_plugin_id(label: &str) -> Option<PluginId> {
    let rest = label.strip_prefix(LABEL_PREFIX)?;
    Some(PluginId::new(rest.split_once('/')?.0))
}

/// Rebuilds the agent and created-flow index, so the layer follows the plugins' state.
pub(crate) async fn reindex(st: &AppState) -> Result<(), DaemonError> {
    let _guard = crate::definition_history::lock_definition_writes().await;
    seed_preconfigured_agents(&st.db, &st.data_dir, st.harness_registry.as_ref()).await?;
    sync_disk_flows_into_db(&st.db, &st.data_dir).await
}

/// The contributed agents and flows no user file overrides: what leaves the index with the
/// plugin.
pub(crate) fn live_ids(
    data_dir: &Path,
    m: Option<&PrometheonPluginManifest>,
) -> (Vec<AgentId>, Vec<FlowId>) {
    let ids = |kind: DefKind| -> Vec<String> {
        let files = contributions(m).map_or(&[][..], |c| kind.files(c));
        let user = |id: &str| {
            data_dir
                .join(kind.user_dirs()[0])
                .join(format!("{id}.json"))
        };
        (files.iter().filter_map(|f| stem(f)))
            .filter(|id| !user(id).exists())
            .map(str::to_owned)
            .collect()
    };
    let agents = ids(DefKind::Agents).into_iter().map(AgentId::new);
    let flows = ids(DefKind::Flows).into_iter().map(FlowId::new);
    (agents.collect(), flows.collect())
}

/// 409 `in_use` naming the created flows and unfinished sessions (in any known workspace) that
/// still name one of the plugin's live contributed agents or flows. Reads only: workspace stores
/// are opened read-only and one that cannot be read is skipped.
pub(crate) async fn ensure_layer_unused(
    st: &AppState,
    m: Option<&PrometheonPluginManifest>,
) -> Result<(), Spec002ApiError> {
    let (agents, own_flows) = live_ids(&st.data_dir, m);
    if agents.is_empty() && own_flows.is_empty() {
        return Ok(());
    }
    let names_agent = |a: &Option<AgentId>| a.as_ref().is_some_and(|a| agents.contains(a));
    let mut flows = Vec::new();
    for f in st.db.list_flows().await? {
        let graph = if own_flows.contains(&f.id) {
            None
        } else {
            st.db.get_flow(&f.id).await?
        };
        let uses =
            |k: &NodeKind| matches!(k, NodeKind::Agent { agent_id, .. } if names_agent(agent_id));
        if graph.is_some_and(|g| g.nodes.iter().any(|n| uses(&n.kind))) {
            flows.push(f.id);
        }
    }
    let mut sessions = Vec::new();
    for w in st.db.list_workspaces().await? {
        let WorkspaceLookup::Open(ws) = st.workspaces.lookup(&w.root_path).await? else {
            continue;
        };
        for s in ws.db().list_sessions(None).await? {
            let names_flow = s.flow_id.as_ref().is_some_and(|f| own_flows.contains(f));
            let snapshot = s.launch_snapshot.as_ref();
            let named =
                snapshot.is_some_and(|l| l.flow.agents.iter().any(|a| names_agent(&a.agent_id)));
            if s.finished_by_user_at_utc_ms.is_none() && (names_flow || named) {
                sessions.push(s.title);
            }
        }
    }
    if flows.is_empty() && sessions.is_empty() {
        return Ok(());
    }
    let mut named: Vec<String> = flows.iter().map(ToString::to_string).collect();
    named.extend(sessions);
    let detail = format!(
        "Flows or sessions still use this plugin's agents or flows: {}.",
        named.join(", ")
    );
    let mut err = Spec002ApiError::new(StatusCode::CONFLICT, detail, vec![]);
    err.0.plugin_refusal = Some(PluginRefusal::InUse { agents, flows });
    Err(err)
}
