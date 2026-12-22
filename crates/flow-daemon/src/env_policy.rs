#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! The run environment at the daemon (FTR-ENVIRONMENT): the catalog in effect and the start
//! warnings, both read once at start, and the project policy, start preview and health routes;
//! and which variables each process the daemon starts for a run or a check inherits
//! ([`process_env`]).
//!
//! Names only: no value of a variable is stored, answered, logged or put into an error. The
//! preview reads the daemon's own environment, runs the pure filter
//! (`flow_engine::env_filter`) and answers counts and names. The policy is the `environment`
//! key of `<workspace>/.prometheon/settings.json`; the GET routes read it without a lock and
//! start nothing.

use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsString,
    path::{Path, PathBuf},
};

use axum::{
    Json,
    extract::{Path as AxumPath, Query, State},
};
use flow_contracts::{
    AgentId, ENV_CATALOG_SCHEMA_VERSION, EnvAuditSummary, EnvCatalogFile, EnvCliReadName,
    EnvFilterRequest, EnvScope, EnvStartPreview, FieldValidationError, HarnessEnvFacts, HarnessId,
    HarnessRegistry, ProjectAgentOverride, ProjectEnvPolicy, ProjectEnvironmentResponse, ProjectId,
    StartupWarning, StartupWarningKind, WorkspacePaths,
};
use flow_engine::env_filter::{filter_process_env, validate_env_patterns};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Map, Value, error::Category};

use crate::{
    definitions::{merge_json_objects, resolve_definitions_root},
    error::{DaemonError, Spec002ApiError},
    overrides_db::ALL_AGENTS_SCOPE_KEY,
    projects_routes::open_project_store_for_write,
    routes::AppState,
    secret_scan::{ensure_no_secret, key_variable_names},
    stored_files::update_project_settings_file,
};

/// The catalog's file name, in `definitions/` and in the app's data folder.
const CATALOG_FILE: &str = "environment.json";
/// The copy built into the daemon, used when the shipped file cannot be found or read.
const EMBEDDED_CATALOG_JSON: &str = include_str!("../../../definitions/environment.json");

/// What the daemon reads about the run environment once, at start.
#[derive(Clone, Debug, Default)]
pub struct StartupEnvironment {
    /// The catalog in effect: the shipped file, the user's file laid over it, the key variable
    /// names of `secret-patterns.json` added to `secret_names`.
    pub catalog: EnvCatalogFile,
    /// What was found wrong with where the daemon was started, served by `GET /api/health`.
    pub warnings: Vec<StartupWarning>,
}

impl StartupEnvironment {
    /// Loads the catalog and looks for the start warnings of the daemon using `data_dir`. Never
    /// fails: a user file that is refused is skipped with a warning in the log.
    #[must_use]
    pub fn load(data_dir: &Path) -> Self {
        Self {
            catalog: load_catalog(resolve_definitions_root().as_deref(), Some(data_dir), true),
            warnings: data_dir_in_git_repo(data_dir).into_iter().collect(),
        }
    }
}

/// Why a JSON text was refused, quoting none of it (serde's own messages can quote the text).
fn json_reason(err: &serde_json::Error) -> String {
    match err.classify() {
        Category::Io => "it could not be read".to_owned(),
        Category::Syntax | Category::Eof => format!(
            "it is not valid JSON (line {}, column {})",
            err.line(),
            err.column()
        ),
        Category::Data => "a value has the wrong type or a required key is missing".to_owned(),
    }
}

/// `raw` laid over `base` key by key (a list replaces the list below it whole), parsed and
/// checked. The error is the reason, naming at most a field.
fn overlay_catalog(
    base: &Map<String, Value>,
    raw: &str,
) -> Result<(Map<String, Value>, EnvCatalogFile), String> {
    let overlay: Map<String, Value> = serde_json::from_str(raw).map_err(|e| json_reason(&e))?;
    let mut merged = base.clone();
    merge_json_objects(&mut merged, overlay, false);
    let catalog: EnvCatalogFile =
        serde_json::from_value(Value::Object(merged.clone())).map_err(|e| json_reason(&e))?;
    if catalog.schema_version != ENV_CATALOG_SCHEMA_VERSION {
        return Err(format!(
            "schema_version must be {ENV_CATALOG_SCHEMA_VERSION}"
        ));
    }
    let lists = [
        ("secret_name_patterns", &catalog.secret_name_patterns),
        ("secret_names", &catalog.secret_names),
        ("not_secret_names", &catalog.not_secret_names),
        ("strict_names", &catalog.strict_names),
    ];
    let refused = (lists.iter())
        .flat_map(|(field, patterns)| validate_env_patterns(field, patterns))
        .next()
        .or_else(|| ensure_no_secret(&catalog).err());
    match refused {
        Some(err) => Err(format!("{} is refused ({})", err.field, err.code)),
        None => Ok((merged, catalog)),
    }
}

fn skip_catalog_file(path: &Path, reason: &str) {
    tracing::warn!(path = %path.display(), reason, "run environment catalog file skipped");
}

/// The shipped catalog (else the built-in copy) with `{data_dir}/environment.json` laid over
/// it, then the key variable names added to `secret_names`.
fn load_catalog(
    definitions_root: Option<&Path>,
    data_dir: Option<&Path>,
    warn: bool,
) -> EnvCatalogFile {
    let skip = |path: &Path, reason: &str| {
        if warn {
            skip_catalog_file(path, reason);
        }
    };
    let empty = Map::new();
    let shipped = definitions_root.and_then(|root| {
        let path = root.join(CATALOG_FILE);
        let raw = std::fs::read_to_string(&path).ok()?;
        (overlay_catalog(&empty, &raw).map_err(|reason| skip(&path, &reason))).ok()
    });
    let Some((base, mut catalog)) =
        shipped.or_else(|| overlay_catalog(&empty, EMBEDDED_CATALOG_JSON).ok())
    else {
        // Unreachable while the built-in copy passes its unit test; holds every variable back
        // rather than none.
        if warn {
            tracing::error!("the built-in run environment catalog does not load");
        }
        return EnvCatalogFile {
            schema_version: ENV_CATALOG_SCHEMA_VERSION,
            secret_name_patterns: vec!["*".to_owned()],
            ..EnvCatalogFile::default()
        };
    };
    if let Some(data_dir) = data_dir {
        let user = data_dir.join(CATALOG_FILE);
        match std::fs::read_to_string(&user) {
            Ok(raw) => match overlay_catalog(&base, &raw) {
                Ok((_, merged)) => catalog = merged,
                Err(reason) => skip(&user, &reason),
            },
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => skip(&user, &format!("it could not be read ({})", err.kind())),
        }
    }
    for name in key_variable_names() {
        if !catalog
            .secret_names
            .iter()
            .any(|n| n.eq_ignore_ascii_case(name))
        {
            catalog.secret_names.push(name.clone());
        }
    }
    catalog
}

/// The warning when `data_dir` lies inside a Git repository: a `.git` entry in it or in a
/// folder above it (no `git` process is started). Logged once.
fn data_dir_in_git_repo(data_dir: &Path) -> Option<StartupWarning> {
    let folder = std::fs::canonicalize(data_dir).unwrap_or_else(|_| data_dir.to_path_buf());
    let repository = folder.ancestors().find(|dir| dir.join(".git").exists())?;
    tracing::warn!(
        data_dir = %folder.display(),
        repository = %repository.display(),
        "the data folder lies inside a Git repository"
    );
    Some(StartupWarning {
        kind: StartupWarningKind::DataDirInGitRepo,
        message: format!(
            "The data folder is inside the Git repository at {}, so its files could be committed with that repository: start Prometheon with a data folder outside any repository.",
            repository.display()
        ),
        path: Some(folder.display().to_string()),
    })
}

/// The workspace folder of project `id`, from the app's list of projects (no store opened).
async fn project_root(state: &AppState, id: String) -> Result<PathBuf, Spec002ApiError> {
    let project_id = ProjectId::new(id);
    match state.db.get_workspace(&project_id).await? {
        Some(entry) => Ok(entry.root_path),
        None => Err(Spec002ApiError::not_found(format!(
            "Project '{project_id}' not found"
        ))),
    }
}

/// The `environment` key of the project's settings file, read without a lock: the default
/// policy when the file or the key is missing.
pub(crate) async fn read_project_policy(root: &Path) -> Result<ProjectEnvPolicy, DaemonError> {
    let path = WorkspacePaths::of(root).settings_file;
    settings_key(&mut read_settings_keys(&path).await?, &path, "environment")
}

/// The keys of the settings file at `path`, read without a lock: none when it is missing.
async fn read_settings_keys(path: &Path) -> Result<Map<String, Value>, DaemonError> {
    let raw = match tokio::fs::read_to_string(path).await {
        Ok(raw) => raw,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Map::new()),
        Err(err) => {
            return Err(DaemonError::Unprocessable(format!(
                "{} could not be read ({}). Fix or remove it; it is left as it is.",
                path.display(),
                err.kind()
            )));
        }
    };
    serde_json::from_str(&raw).map_err(|err| unreadable_settings(path, &err))
}

/// Key `key` of `file` (the settings file at `path`): the default when missing or null.
fn settings_key<T: DeserializeOwned + Default>(
    file: &mut Map<String, Value>,
    path: &Path,
    key: &str,
) -> Result<T, DaemonError> {
    match file.remove(key) {
        None | Some(Value::Null) => Ok(T::default()),
        Some(value) => serde_json::from_value(value).map_err(|err| unreadable_settings(path, &err)),
    }
}

fn unreadable_settings(path: &Path, err: &serde_json::Error) -> DaemonError {
    DaemonError::Unprocessable(format!(
        "{} could not be read ({}). Fix or remove it; it is left as it is.",
        path.display(),
        json_reason(err)
    ))
}

/// The environment facts of every registered harness that declares any.
pub(crate) fn harness_facts(
    registry: &dyn HarnessRegistry,
) -> BTreeMap<HarnessId, HarnessEnvFacts> {
    (registry.all().iter())
        .filter_map(|harness| {
            let id = harness.harness_id();
            registry.env_facts(&id).map(|facts| (id, facts))
        })
        .collect()
}

fn billing_names(facts: &HarnessEnvFacts) -> Vec<String> {
    (facts.billing_env_vars.iter())
        .map(|var| var.name.clone())
        .collect()
}

/// The billing names every registered harness declares: what a tick is checked against when
/// the policy is saved, and what a CLI with no list of its own is held to.
pub(crate) fn all_billing_names(facts: &BTreeMap<HarnessId, HarnessEnvFacts>) -> Vec<String> {
    facts.values().flat_map(billing_names).collect()
}

/// The sign-in names of the CLI `id` and the billing names its runs are held to: its own, or
/// every declared one when its file has no list (an empty list is one: it reads none).
fn cli_names(facts: &BTreeMap<HarnessId, HarnessEnvFacts>, id: &HarnessId) -> [Vec<String>; 2] {
    let own = facts.get(id);
    let login = own.map(|f| f.login_env_names.clone()).unwrap_or_default();
    match own {
        Some(f) if !f.billing_undeclared => [login, billing_names(f)],
        Some(_) | None => [login, all_billing_names(facts)],
    }
}

fn environment_response(
    state: &AppState,
    policy: ProjectEnvPolicy,
    harnesses: BTreeMap<HarnessId, HarnessEnvFacts>,
) -> ProjectEnvironmentResponse {
    ProjectEnvironmentResponse {
        policy,
        catalog: state.environment.catalog.clone(),
        harnesses,
    }
}

/// `GET /api/projects/{id}/environment`: the stored policy, the catalog in effect and the
/// harness facts. Reads the settings file only.
pub(crate) async fn get_environment(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<ProjectEnvironmentResponse>, Spec002ApiError> {
    let policy = read_project_policy(&project_root(&state, id).await?).await?;
    let facts = harness_facts(state.harness_registry.as_ref());
    Ok(Json(environment_response(&state, policy, facts)))
}

/// Every problem of `policy`, each naming its field (`<field>[i]`) and never the text in it: a
/// list that is not valid name patterns, a ticked name no harness declares as billing.
fn policy_errors(policy: &ProjectEnvPolicy, billing: &[String]) -> Vec<FieldValidationError> {
    let mut groups = vec![(String::new(), &policy.pass, &policy.hold_back)];
    for (agent, rules) in &policy.agents {
        groups.push((format!("agents.{agent}."), &rules.pass, &rules.hold_back));
    }
    for (prefix, rules) in [("check.", &policy.check), ("preview.", &policy.preview)] {
        if let Some(rules) = rules {
            groups.push((prefix.to_owned(), &rules.pass, &rules.hold_back));
        }
    }
    let mut errors: Vec<FieldValidationError> = (groups.iter())
        .flat_map(|(prefix, pass, hold_back)| {
            let mut found = validate_env_patterns(&format!("{prefix}pass"), pass);
            found.extend(validate_env_patterns(
                &format!("{prefix}hold_back"),
                hold_back,
            ));
            found
        })
        .collect();
    for (index, name) in policy.billing_opt_in.iter().enumerate() {
        if !billing.iter().any(|b| b.eq_ignore_ascii_case(name)) {
            errors.push(FieldValidationError {
                field: format!("billing_opt_in[{index}]"),
                code: "unknown_billing_name".to_owned(),
                message: "Only a billing variable that a CLI declares can be ticked.".to_owned(),
            });
        }
    }
    errors
}

/// `PUT /api/projects/{id}/environment`: replaces the stored policy whole. Refused with 422
/// naming the field (never its text) before anything is written; then the settings file is
/// changed under its lock (a newer file refused, unknown keys kept, written atomically).
pub(crate) async fn put_environment(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<Value>,
) -> Result<Json<ProjectEnvironmentResponse>, Spec002ApiError> {
    let root = project_root(&state, id).await?;
    let policy: ProjectEnvPolicy = serde_json::from_value(body).map_err(|_| FieldValidationError {
        field: "body".to_owned(),
        code: "invalid_policy".to_owned(),
        message: "The body is not an environment policy: `strict_mode` true or false and lists of name patterns.".to_owned(),
    })?;
    let facts = harness_facts(state.harness_registry.as_ref());
    let errors = policy_errors(&policy, &all_billing_names(&facts));
    if let Some(first) = errors.first() {
        return Err(Spec002ApiError::unprocessable(
            first.message.clone(),
            errors,
        ));
    }
    ensure_no_secret(&policy)?;
    let store = open_project_store_for_write(&state, &root).await?;
    let stored = policy.clone();
    update_project_settings_file(&store, move |file| {
        file.environment = Some(stored);
        Ok(())
    })
    .await?;
    Ok(Json(environment_response(&state, policy, facts)))
}

#[derive(Debug, Deserialize)]
pub(crate) struct PreviewQuery {
    /// Harness ids separated by commas; missing or empty: every registered harness.
    #[serde(default)]
    harnesses: Option<String>,
}

/// Who a process the daemon starts is for, as the code that starts it knows it. The pure
/// filter's request is built only in [`process_env`], so the order of the rules lives in
/// `flow_engine::env_filter` and nowhere else.
#[derive(Clone, Copy, Debug)]
pub(crate) struct EnvFor<'a> {
    pub scope: EnvScope,
    /// The agent whose own rules (`ProjectEnvPolicy::agents`) apply.
    pub agent_id: Option<&'a AgentId>,
    /// Names the process keeps anyway: what a wired MCP server, a code node or a custom program
    /// declares.
    pub keep_names: &'a [String],
    /// The agent's own names (its definition, or a node's override), also kept unless a
    /// project `agent_overrides` entry sets names: those stand in their place.
    pub own_names: &'a [String],
    /// The CLI about to run: its sign-in names pass, and its billing names only when ticked.
    /// `None` (no CLI): no name is a billing one, the later levels decide.
    pub harness: Option<&'a HarnessId>,
    /// The only names the process could inherit (a code node or a custom program starts from an
    /// empty environment); `None`: the daemon's whole environment.
    pub only: Option<&'a [String]>,
}

/// How the OS compares variable names: case ignored on Windows only.
fn same_name(a: &str, b: &str) -> bool {
    if cfg!(windows) {
        a.eq_ignore_ascii_case(b)
    } else {
        a == b
    }
}

/// Which of the daemon's variables a process for `target` inherits, by name: the pure filter
/// over the daemon's environment with the catalog in effect and `policy`. A variable whose name
/// or value is not UTF-8 is never passed. Values stay in memory here.
pub(crate) fn process_env(
    catalog: &EnvCatalogFile,
    registry: Option<&dyn HarnessRegistry>,
    policy: &ProjectEnvPolicy,
    target: &EnvFor<'_>,
) -> EnvAuditSummary {
    let (mut host, _) = host_environment();
    if let Some(only) = target.only {
        host.retain(|(name, _)| only.iter().any(|n| same_name(n, name)));
    }
    // Only the CLI about to run: a key changes who pays only for the CLI that declares it, and
    // a process of no CLI (a code node, a custom program, a check) gets no billing rule.
    let [login, billing] = match (target.harness, registry) {
        (Some(id), Some(registry)) => cli_names(&harness_facts(registry), id),
        (Some(_) | None, _) => Default::default(),
    };
    let request = EnvFilterRequest {
        scope: target.scope,
        agent_id: target.agent_id.cloned(),
        keep_names: target.keep_names.to_vec(),
        login_env_names: login,
        harness_billing_names: billing,
    };
    filter_process_env(&host, catalog, policy, &request)
}

/// Logs which billing names a start whose audit is not stored (a Builder turn, a limit check)
/// passed to `harness` and which it held back as billing: names only, as the audit has them.
pub(crate) fn log_billing_names(start: &str, harness: &HarnessId, audit: &EnvAuditSummary) {
    let held: Vec<&str> = (audit.held_back.iter())
        .filter(|held| held.reason == flow_contracts::EnvHeldBackReason::Billing)
        .map(|held| held.name.as_str())
        .collect();
    let passed = &audit.billing_passed;
    tracing::info!(start, harness = %harness, billing_passed = ?passed, billing_held_back = ?held, "billing names of a start");
}

/// [`process_env`] under the rules of the workspace at `root`, read now: an edit counts from
/// the next process on. An agent's process also keeps the project-wide `env_names`, and the
/// `agent_overrides` entry for it (else for all agents) replaces its own names.
/// A settings file that cannot be read stops the process (its rules are never skipped); the
/// reason names the file, never a value.
pub(crate) async fn workspace_process_env(
    catalog: &EnvCatalogFile,
    registry: Option<&dyn HarnessRegistry>,
    root: &Path,
    target: &EnvFor<'_>,
) -> Result<EnvAuditSummary, String> {
    let path = WorkspacePaths::of(root).settings_file;
    let rules = async {
        let mut file = read_settings_keys(&path).await?;
        let policy: ProjectEnvPolicy = settings_key(&mut file, &path, "environment")?;
        let mut keep = target.keep_names.to_vec();
        if let Some(agent) = target.agent_id {
            keep.extend(settings_key::<Vec<String>>(&mut file, &path, "env_names")?);
            let layers: Vec<ProjectAgentOverride> =
                settings_key(&mut file, &path, "agent_overrides")?;
            // This agent's entry wins over the one for all agents; an empty list keeps none.
            let set = |id: &str| {
                (layers.iter().filter(|o| o.agent_id.as_str() == id))
                    .find_map(|o| o.changes.env_names.as_deref())
            };
            let own = set(agent.as_str()).or_else(|| set(ALL_AGENTS_SCOPE_KEY));
            keep.extend_from_slice(own.unwrap_or(target.own_names));
        } else {
            keep.extend_from_slice(target.own_names);
        }
        Ok::<_, DaemonError>((policy, keep))
    };
    let (policy, keep) = (rules.await)
        .map_err(|err| format!("The project's environment rules could not be read: {err}"))?;
    let target = EnvFor {
        keep_names: &keep,
        ..*target
    };
    Ok(process_env(catalog, registry, &policy, &target))
}

/// The variable names a Git commit that runs the repository's hooks in the project at `root`
/// may inherit: what the project's `check` rules pass (`EnvScope::Check`), with no CLI and no
/// agent. Nothing is stored and nothing is logged; an unreadable project settings file refuses
/// the commit with the sentence naming the file before `git` starts.
pub async fn workspace_hook_env(
    data_dir: Option<&Path>,
    root: &Path,
) -> Result<Vec<String>, String> {
    let catalog = load_catalog(resolve_definitions_root().as_deref(), data_dir, false);
    let target = EnvFor {
        scope: EnvScope::Check,
        agent_id: None,
        keep_names: &[],
        own_names: &[],
        harness: None,
        only: None,
    };
    let audit = workspace_process_env(&catalog, None, root, &target).await?;
    Ok(audit.passed)
}

/// The daemon's own environment as text, and how many variables were left out (held back): a
/// name or a value that is not UTF-8 (the filter cannot read it), or a name the adapter refuses
/// to pass, such as the hidden `=C:` of a Windows shell.
fn host_environment() -> (Vec<(String, String)>, u32) {
    readable_environment(std::env::vars_os())
}

fn readable_environment(
    vars: impl Iterator<Item = (OsString, OsString)>,
) -> (Vec<(String, String)>, u32) {
    let mut unreadable = 0_u32;
    let host = vars
        .filter_map(|(name, value)| {
            if let (Ok(name), Ok(value)) = (name.into_string(), value.into_string())
                && adapter_takes(&name)
            {
                Some((name, value))
            } else {
                unreadable = unreadable.saturating_add(1);
                None
            }
        })
        .collect();
    (host, unreadable)
}

/// A name `flow-harnesses`' adapter passes to a child: not empty, no `=` or NUL in it, no space
/// around it.
fn adapter_takes(name: &str) -> bool {
    !name.is_empty() && name.trim() == name && !name.contains(['=', '\0'])
}

/// What agent runs of the project would not be given: the variables held back from at least
/// one of `asked`, counted, and those a CLI of `asked` reads, by name. The project's rules only
/// (no agent's own); `unreadable` variables count as held back.
fn start_preview(
    host: &[(String, String)],
    unreadable: u32,
    catalog: &EnvCatalogFile,
    policy: &ProjectEnvPolicy,
    facts: &BTreeMap<HarnessId, HarnessEnvFacts>,
    asked: &[HarnessId],
) -> EnvStartPreview {
    let mut held = BTreeSet::new();
    let mut cli_read = Vec::new();
    for harness_id in asked {
        let [login, billing] = cli_names(facts, harness_id);
        let request = EnvFilterRequest {
            scope: EnvScope::Agent,
            login_env_names: login.clone(),
            harness_billing_names: billing.clone(),
            ..EnvFilterRequest::default()
        };
        for entry in filter_process_env(host, catalog, policy, &request).held_back {
            let read_by_cli =
                (login.iter().chain(&billing)).any(|name| name.eq_ignore_ascii_case(&entry.name));
            if read_by_cli {
                cli_read.push(EnvCliReadName {
                    harness_id: harness_id.clone(),
                    name: entry.name.clone(),
                    reason: entry.reason,
                });
            }
            held.insert(entry.name);
        }
    }
    EnvStartPreview {
        strict_mode: policy.strict_mode,
        held_back_count: u32::try_from(held.len())
            .unwrap_or(u32::MAX)
            .saturating_add(unreadable),
        cli_read,
    }
}

/// `GET /api/projects/{id}/environment/preview?harnesses=<id>,<id>`: counts and names for the
/// Start Session dialog. Reads the settings file and the daemon's environment; starts nothing.
pub(crate) async fn get_environment_preview(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(query): Query<PreviewQuery>,
) -> Result<Json<EnvStartPreview>, Spec002ApiError> {
    let policy = read_project_policy(&project_root(&state, id).await?).await?;
    let registry = state.harness_registry.as_ref();
    let (facts, registered) = (harness_facts(registry), registry.all());
    let mut asked: Vec<HarnessId> = Vec::new();
    let wanted = (query.harnesses.as_deref().unwrap_or_default().split(','))
        .map(str::trim)
        .filter(|id| !id.is_empty());
    for (index, wanted_id) in wanted.enumerate() {
        let id = (registered.iter().map(|h| h.harness_id()))
            .find(|id| id.as_str() == wanted_id)
            .ok_or_else(|| FieldValidationError {
                field: format!("harnesses[{index}]"),
                code: "unknown_harness".to_owned(),
                message: "No CLI with this id is registered.".to_owned(),
            })?;
        if !asked.contains(&id) {
            asked.push(id);
        }
    }
    if asked.is_empty() {
        asked = registered.iter().map(|h| h.harness_id()).collect();
    }
    let (host, unreadable) = host_environment();
    let catalog = &state.environment.catalog;
    let preview = start_preview(&host, unreadable, catalog, &policy, &facts, &asked);
    Ok(Json(preview))
}

#[cfg(test)]
mod tests {
    use flow_contracts::{BillingEnvVar, EnvHeldBackReason};

    use super::*;

    #[test]
    fn built_in_catalog_loads_and_a_refused_file_is_named_by_field_never_by_its_text()
    -> Result<(), String> {
        let (base, _) = overlay_catalog(&Map::new(), EMBEDDED_CATALOG_JSON)?;
        let marker = "Q9marker_never_echoed";
        for (raw, expected) in [
            (format!(r#"{{"secret_names": "{marker}"}}"#), "wrong type"),
            (
                format!(r#"{{"strict_names": ["{marker}-x"]}}"#),
                "strict_names[0]",
            ),
            (
                format!(r#"{{"schema_version": 2, "x": "{marker}"}}"#),
                "schema_version",
            ),
            (format!(r#"{{"strict_names": ["{marker}"#), "not valid JSON"),
        ] {
            let reason = overlay_catalog(&base, &raw).err().unwrap_or_default();
            assert!(
                reason.contains(expected) && !reason.contains(marker),
                "{reason}"
            );
        }
        Ok(())
    }

    #[test]
    fn a_name_the_adapter_refuses_is_left_out_and_counted_never_passed() {
        let vars = ["PATH", "=C:", " SPACED", "TRAILING ", ""]
            .map(|name| (OsString::from(name), OsString::from("v")));
        let (host, left_out) = readable_environment(vars.into_iter());
        assert_eq!(host, [("PATH".to_owned(), "v".to_owned())]);
        assert_eq!(left_out, 4);
    }

    #[test]
    fn preview_counts_held_back_names_and_lists_those_a_cli_reads() {
        let catalog = EnvCatalogFile {
            schema_version: 1,
            secret_name_patterns: vec!["*TOKEN*".to_owned()],
            ..EnvCatalogFile::default()
        };
        let facts = HarnessEnvFacts {
            login_env_names: vec!["CLI_LOGIN_TOKEN".to_owned()],
            billing_env_vars: vec![BillingEnvVar {
                name: "CLI_BILLING".to_owned(),
                effect: "Bills another account.".to_owned(),
            }],
            ..HarnessEnvFacts::default()
        };
        let host: Vec<(String, String)> = ["PATH", "GH_TOKEN", "CLI_LOGIN_TOKEN", "CLI_BILLING"]
            .iter()
            .map(|name| ((*name).to_owned(), "v".to_owned()))
            .collect();
        let (facts, asked) = (
            BTreeMap::from([(HarnessId::new("h1"), facts)]),
            [HarnessId::new("h1")],
        );
        let read = |preview: &EnvStartPreview| -> Vec<(String, EnvHeldBackReason)> {
            (preview.cli_read.iter())
                .map(|r| (r.name.clone(), r.reason))
                .collect()
        };

        let plain = start_preview(
            &host,
            1,
            &catalog,
            &ProjectEnvPolicy::default(),
            &facts,
            &asked,
        );
        assert_eq!(
            plain.held_back_count, 3,
            "GH_TOKEN, CLI_BILLING, one unreadable"
        );
        assert_eq!(
            read(&plain),
            [("CLI_BILLING".to_owned(), EnvHeldBackReason::Billing)]
        );

        let policy = ProjectEnvPolicy {
            hold_back: vec!["CLI_LOGIN_*".to_owned()],
            billing_opt_in: vec!["CLI_BILLING".to_owned()],
            ..ProjectEnvPolicy::default()
        };
        let ticked = start_preview(&host, 0, &catalog, &policy, &facts, &asked);
        assert_eq!(ticked.held_back_count, 2, "GH_TOKEN, CLI_LOGIN_TOKEN");
        assert_eq!(
            read(&ticked),
            [("CLI_LOGIN_TOKEN".to_owned(), EnvHeldBackReason::ProjectRule)]
        );
    }

    /// A run is told its own CLI's billing names only, but a tick is checked against every
    /// CLI's when the policy is saved.
    #[test]
    fn a_tick_is_refused_only_for_a_name_no_cli_declares() {
        let declares = |name: &str| HarnessEnvFacts {
            billing_env_vars: vec![BillingEnvVar {
                name: name.to_owned(),
                effect: "Bills another account.".to_owned(),
            }],
            ..HarnessEnvFacts::default()
        };
        let facts = BTreeMap::from([
            (HarnessId::new("a"), declares("A_KEY")),
            (HarnessId::new("b"), declares("B_KEY")),
        ]);
        let ticks = ["b_key", "NOBODY_KEY", "A_KEY"].map(str::to_owned).to_vec();
        let policy = ProjectEnvPolicy {
            billing_opt_in: ticks,
            ..ProjectEnvPolicy::default()
        };
        let refused: Vec<(String, String)> = policy_errors(&policy, &all_billing_names(&facts))
            .into_iter()
            .map(|e| (e.field, e.code))
            .collect();
        let expected = [("billing_opt_in[1]", "unknown_billing_name")];
        assert_eq!(refused, expected.map(|(f, c)| (f.to_owned(), c.to_owned())));
    }
}
