//! Run environment contracts (FTR-ENVIRONMENT): which of the user's environment variables a
//! process started by Prometheon inherits, and the record of what one process was given.
//!
//! Names only, everywhere (zero-credential rule): no type here has a field for the value of a
//! variable, and nothing built from them stores, sends or logs one. The filter looks at values
//! in memory for a single test (an address with a password in it) and returns names.
//!
//! A **name pattern** is a variable name in which `*` stands for any run of characters (also
//! none), compared with the whole name without regard to case: `PATH`, `LC_*`, `*TOKEN*`.
//!
//! This module holds types and constants. The filter itself is the pure
//! `flow_engine::env_filter::filter_process_env`; the daemon calls it and the harness adapter
//! applies its answer (`EnvChanges::inherit_only`).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{AgentId, HarnessId};

/// Current `schema_version` of `definitions/environment.json`.
pub const ENV_CATALOG_SCHEMA_VERSION: u32 = 1;

/// `definitions/environment.json`: the name patterns that decide what looks like a secret and
/// the short list a strict project keeps. The file ships with the app; a file of the same name
/// in the app's data folder (`{FLOW_DATA_DIR}/environment.json`, app-level configuration) is
/// laid over it key by key, a list replacing the shipped list whole. The daemon also treats
/// every `key_variables` name of `definitions/secret-patterns.json` as a `secret_names` entry,
/// so the two files cannot drift apart.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct EnvCatalogFile {
    pub schema_version: u32,
    /// Name patterns that say "secret" (`*KEY*`, `*TOKEN*`, `*SECRET*`, `*PASSWORD*`,
    /// `*CREDENTIAL*`).
    pub secret_name_patterns: Vec<String>,
    /// Known secret names (or patterns) the patterns above do not catch.
    #[serde(default)]
    pub secret_names: Vec<String>,
    /// Names (or patterns) the two lists above would hold back but that are no secrets. Wins
    /// over both, never over a billing variable of the CLI about to run or a project's
    /// `hold_back`.
    #[serde(default)]
    pub not_secret_names: Vec<String>,
    /// What a strict project still passes on: the paths a process needs to start, the shell,
    /// the temporary folder, language and time zone, proxies.
    pub strict_names: Vec<String>,
}

/// What one group of processes is passed or denied beyond the filter's own rules. Name
/// patterns only. Inside one group `hold_back` wins over `pass`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct EnvNameRules {
    /// Passed on even where the filter or strict mode would hold it back. Never passes a
    /// billing variable to a CLI that declares it: only `ProjectEnvPolicy::billing_opt_in` does.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pass: Vec<String>,
    /// Held back even where the filter would pass it on.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hold_back: Vec<String>,
}

/// A project's environment policy: `environment` of `<workspace>/.prometheon/settings.json`
/// (`ProjectSettingsFile`, path from `WorkspacePaths::settings_file`). A missing policy is the
/// default: not strict, no rules, nothing ticked.
///
/// How one variable is decided, first match wins:
/// 1. A billing variable of the harness about to run (its `HarnessEnvFacts::billing_env_vars`)
///    is held back unless its name is in `billing_opt_in`, strict or not. No `pass` rule and no
///    kept name passes it. For every other process (another harness, a code node, a check) the
///    name is an ordinary one and the levels below decide.
/// 2. The agent's own rules (`agents[<id>]`, then the agent definition's `env_names` as `pass`).
/// 3. The rules of the process kind: `check` or `preview` when set, else `pass`/`hold_back`.
/// 4. A login name of the harness about to run (`HarnessEnvFacts::login_env_names`) is passed.
/// 5. Strict mode: a name outside `EnvCatalogFile::strict_names` is held back.
/// 6. Otherwise the catalog: a secret name, or a value that is an address with a password in
///    it, is held back; everything else is passed.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ProjectEnvPolicy {
    /// Strict: only the catalog's short list, the CLI's login names and what this policy names
    /// are passed on. `false` when missing.
    #[serde(default)]
    pub strict_mode: bool,
    /// Passed on to every process of the project (see [`EnvNameRules::pass`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pass: Vec<String>,
    /// Held back from every process of the project.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hold_back: Vec<String>,
    /// Rules for chosen agents, read before the project's own.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub agents: BTreeMap<AgentId, EnvNameRules>,
    /// Rules of check commands, in place of `pass`/`hold_back`. `None`: the same as the agents'.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<EnvNameRules>,
    /// Rules of previews, in place of `pass`/`hold_back`. `None`: the same as the agents'.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<EnvNameRules>,
    /// Exact names of the billing variables the user ticked: each makes its CLI bill another
    /// account than the user's plan, and without a tick is held back from the runs of a CLI
    /// that declares it. A tick changes nothing for any other process.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub billing_opt_in: Vec<String>,
}

/// The kind of process an environment is decided for. A code node and a custom program count
/// as `Agent`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum EnvScope {
    #[default]
    Agent,
    Check,
    Preview,
}

/// Why a variable was not passed on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum EnvHeldBackReason {
    /// Its name looks like a secret (the catalog's patterns and known names).
    SecretName,
    /// Its value is an address with a password in it.
    PasswordUrl,
    /// It changes who pays and is not ticked for this CLI.
    Billing,
    /// The project is strict and nothing names it.
    Strict,
    /// A `hold_back` rule of the project names it.
    ProjectRule,
}

/// One variable that was held back, by name.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct EnvHeldBack {
    pub name: String,
    pub reason: EnvHeldBackReason,
}

/// What the filter decided for one process: the answer of `filter_process_env` and, stored with
/// an invocation (`invocations.env_audit_json` in the workspace store), the record shown on its
/// page. Covers the variables the process would inherit from the user; variables Prometheon
/// sets itself (run ids, the scratch folder, a harness's clean-run switches) are not listed.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct EnvAuditSummary {
    pub scope: EnvScope,
    /// Whether the project was strict when the process started.
    pub strict_mode: bool,
    /// Names passed on, sorted. The adapter inherits exactly these.
    pub passed: Vec<String>,
    /// Names held back and why, sorted by name.
    pub held_back: Vec<EnvHeldBack>,
    /// The names in `passed` that are ticked billing variables.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub billing_passed: Vec<String>,
}

/// What the pure filter is told about one process, besides the catalog and the project's
/// policy. Never stored and never on the wire.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EnvFilterRequest {
    pub scope: EnvScope,
    /// The agent whose `ProjectEnvPolicy::agents` rules apply. `None` for a process of no
    /// agent (a code node, a check command, a preview).
    pub agent_id: Option<AgentId>,
    /// Exact names the process keeps anyway: an agent's `env_names` with every layer applied,
    /// or the names a code node or custom program declares.
    pub keep_names: Vec<String>,
    /// `login_env_names` of the harness about to run. Empty when the process is no CLI harness.
    pub login_env_names: Vec<String>,
    /// Billing variable names the harness about to run is held to: its own, or every declared
    /// one when its file has no list. Held back unless ticked. Empty when the process is no CLI
    /// harness.
    pub harness_billing_names: Vec<String>,
}

/// One environment variable that changes who pays for a CLI's work, as its harness definition
/// file names it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct BillingEnvVar {
    pub name: String,
    /// One sentence saying what passing it on does, shown beside its tick box.
    pub effect: String,
}

/// What a CLI's own stream says about how a run is paid, as its harness class reads it
/// (FTR-PRICING): only the class it derives is kept, never the value the CLI printed.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct BillingSignalDef {
    /// Where in the stream it is, in words (`apiKeySource` of the init line).
    pub field: String,
    /// CLI versions the reading was checked with; empty: not confirmed.
    #[serde(default)]
    pub checked_versions: String,
}

/// The environment facts of one harness definition file, read through
/// `HarnessRegistry::env_facts`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct HarnessEnvFacts {
    /// Names the CLI reads to find the user's own sign-in. Passed on to this CLI's runs only,
    /// in a strict project too.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub login_env_names: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub billing_env_vars: Vec<BillingEnvVar>,
    /// The file has no `billing_env_vars` at all (an empty list is a list): nobody said which
    /// keys change who pays for this CLI, so its runs hold back every name any CLI declares.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub billing_undeclared: bool,
    /// What this CLI cannot be told to leave out of a run, one plain sentence each.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub isolation_limits: Vec<String>,
}

/// `GET` and `PUT /api/projects/{id}/environment`. `PUT` takes a [`ProjectEnvPolicy`] as its
/// body, replaces the stored policy whole and answers with this.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ProjectEnvironmentResponse {
    pub policy: ProjectEnvPolicy,
    /// The catalog in effect: the shipped file with the user's file over it.
    pub catalog: EnvCatalogFile,
    /// The environment facts of every registered harness that declares any.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub harnesses: BTreeMap<HarnessId, HarnessEnvFacts>,
}

/// A held-back variable that a CLI is held to: one of its login names, or a billing name its
/// runs are held to (its own, or every declared one when its file has no list). Whether the
/// CLI reads it is not known.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct EnvCliReadName {
    pub harness_id: HarnessId,
    pub name: String,
    pub reason: EnvHeldBackReason,
}

/// `GET /api/projects/{id}/environment/preview?harnesses=<id>,<id>`: what agent runs of the
/// project would not be given if they started now, counted from the daemon's own environment.
/// Without `harnesses`, every registered harness is asked about.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct EnvStartPreview {
    pub strict_mode: bool,
    /// How many variables are held back from at least one of the harnesses asked about.
    pub held_back_count: u32,
    /// Those of them that are a login name or a billing name of a CLI asked about.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cli_read: Vec<EnvCliReadName>,
}

/// What the daemon found wrong with where it was started.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum StartupWarningKind {
    /// The app's data folder lies inside a Git repository.
    DataDirInGitRepo,
}

/// One warning found at daemon start, kept in memory and served by `GET /api/health`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct StartupWarning {
    pub kind: StartupWarningKind,
    /// One sentence for the banner.
    pub message: String,
    /// The folder the warning is about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

/// `GET /api/health`. `status` is `ok` while the daemon answers.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DaemonHealth {
    pub status: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub startup_warnings: Vec<StartupWarning>,
    /// The daemon's version: a page served by an older daemon offers to reload.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// The daemon's clock when it answered, for relative times in the browser.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub server_time_utc_ms: Option<i64>,
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::{EnvChanges, HarnessDefinitionFile, InvocationDetailResponse, ProjectSettingsFile};

    type TestResult = Result<(), serde_json::Error>;

    /// Every object key anywhere inside `value`.
    fn keys(value: &Value, out: &mut Vec<String>) {
        match value {
            Value::Object(map) => {
                for (key, inner) in map {
                    out.push(key.clone());
                    keys(inner, out);
                }
            }
            Value::Array(items) => items.iter().for_each(|item| keys(item, out)),
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {}
        }
    }

    fn rules(pass: &[&str], hold_back: &[&str]) -> EnvNameRules {
        EnvNameRules {
            pass: pass.iter().map(|s| (*s).to_owned()).collect(),
            hold_back: hold_back.iter().map(|s| (*s).to_owned()).collect(),
        }
    }

    fn full_policy() -> ProjectEnvPolicy {
        ProjectEnvPolicy {
            strict_mode: true,
            pass: vec!["JAVA_HOME".to_owned(), "NPM_CONFIG_*".to_owned()],
            hold_back: vec!["AWS_*".to_owned()],
            agents: BTreeMap::from([(AgentId::from("agt_deploy"), rules(&["AWS_PROFILE"], &[]))]),
            check: Some(rules(&["CI"], &["*_TOKEN"])),
            preview: Some(rules(&[], &["DATABASE_URL"])),
            billing_opt_in: vec!["ANTHROPIC_API_KEY".to_owned()],
        }
    }

    fn audit() -> EnvAuditSummary {
        EnvAuditSummary {
            scope: EnvScope::Agent,
            strict_mode: false,
            passed: vec!["HOME".to_owned(), "JAVA_HOME".to_owned()],
            held_back: vec![EnvHeldBack {
                name: "GITHUB_TOKEN".to_owned(),
                reason: EnvHeldBackReason::SecretName,
            }],
            billing_passed: Vec::new(),
        }
    }

    #[test]
    fn a_project_policy_round_trips_defaults_from_nothing_and_holds_names_only() -> TestResult {
        let policy = full_policy();
        let encoded = serde_json::to_value(&policy)?;
        assert_eq!(
            serde_json::from_value::<ProjectEnvPolicy>(encoded.clone())?,
            policy
        );
        assert_eq!(
            serde_json::from_str::<ProjectEnvPolicy>("{}")?,
            ProjectEnvPolicy::default()
        );
        assert_eq!(
            serde_json::to_value(ProjectEnvPolicy::default())?,
            json!({ "strict_mode": false })
        );

        // Zero value fields: the policy and the audit have keys for names and rules only.
        let mut found = Vec::new();
        keys(&encoded, &mut found);
        keys(&serde_json::to_value(audit())?, &mut found);
        found.sort();
        found.dedup();
        let known = "agents agt_deploy billing_opt_in check held_back hold_back name pass passed \
                     preview reason scope strict_mode";
        assert_eq!(found.join(" "), known);

        // A settings file written before the policy still reads, and none is written unasked.
        let old: ProjectSettingsFile =
            serde_json::from_str(r#"{"schema_version":1,"env_names":["CI"]}"#)?;
        assert_eq!(old.environment, None);
        assert!(!serde_json::to_string(&old)?.contains("environment"));
        let stored = ProjectSettingsFile {
            environment: Some(policy.clone()),
            ..old
        };
        let again: ProjectSettingsFile = serde_json::from_str(&serde_json::to_string(&stored)?)?;
        assert_eq!(again.environment, Some(policy));
        Ok(())
    }

    #[test]
    fn harness_files_and_invocations_gain_optional_environment_fields() -> TestResult {
        let base = json!({
            "schema_version": 1, "harness_id": "ClaudeCode", "harness_class": "ClaudeCodeHarness",
            "display_name": "Claude Code", "binary_name": "claude", "commands": [], "models": []
        });
        let old: HarnessDefinitionFile = serde_json::from_value(base.clone())?;
        assert_eq!(old.env_facts(), None);
        assert_eq!(serde_json::to_value(&old)?, base);

        let mut with_facts = base;
        with_facts["login_env_names"] = json!(["CLAUDE_CODE_OAUTH_TOKEN"]);
        with_facts["billing_env_vars"] = json!([{ "name": "ANTHROPIC_API_KEY", "effect": "Bills the key's account per token." }]);
        with_facts["isolation_limits"] = json!(["Reads the instruction files of the repository."]);
        let new: HarnessDefinitionFile = serde_json::from_value(with_facts.clone())?;
        assert_eq!(serde_json::to_value(&new)?, with_facts);
        let facts = new.env_facts().unwrap_or_default();
        assert_eq!(facts.login_env_names, ["CLAUDE_CODE_OAUTH_TOKEN"]);
        assert_eq!(facts.billing_env_vars.len(), 1);
        assert_eq!(facts.isolation_limits.len(), 1);

        // An invocation stored before the filter has no audit; one with an audit keeps it.
        let mut invocation = json!({
            "id": "inv_1", "run_id": "run_1", "node_id": "n1", "agent_id": "agt_1", "iteration": 1,
            "is_demo": false, "succeeded": true, "started_at_utc_ms": 1, "duration_ms": 2,
            "input_tokens": 3, "output_tokens": 4, "incomplete_metrics": false
        });
        let before: InvocationDetailResponse = serde_json::from_value(invocation.clone())?;
        assert_eq!(before.env_audit, None);
        assert!(!serde_json::to_string(&before)?.contains("env_audit"));
        invocation["env_audit"] = serde_json::to_value(audit())?;
        let after: InvocationDetailResponse = serde_json::from_value(invocation)?;
        assert_eq!(after.env_audit, Some(audit()));

        // A command line built before the filter inherits everything, as it did.
        let changes: EnvChanges = serde_json::from_str(r#"{"set":{"A":"1"},"remove":["B"]}"#)?;
        assert_eq!(changes.inherit_only, None);
        assert!(!serde_json::to_string(&changes)?.contains("inherit_only"));
        Ok(())
    }

    #[test]
    fn catalog_health_and_preview_bodies_read_minimal_payloads_and_use_snake_case() -> TestResult {
        let catalog: EnvCatalogFile = serde_json::from_value(json!({
            "schema_version": ENV_CATALOG_SCHEMA_VERSION,
            "secret_name_patterns": ["*TOKEN*"], "strict_names": ["PATH", "LC_*"]
        }))?;
        assert!(catalog.secret_names.is_empty() && catalog.not_secret_names.is_empty());

        let health: DaemonHealth = serde_json::from_str(r#"{"status":"ok"}"#)?;
        assert!(health.startup_warnings.is_empty());
        assert_eq!(serde_json::to_value(&health)?, json!({ "status": "ok" }));
        let preview: EnvStartPreview =
            serde_json::from_str(r#"{"strict_mode":false,"held_back_count":2}"#)?;
        assert!(preview.cli_read.is_empty());

        use EnvHeldBackReason::{Billing, PasswordUrl, ProjectRule, SecretName, Strict};
        let reasons = [SecretName, PasswordUrl, Billing, Strict, ProjectRule];
        let names = [
            "secret_name",
            "password_url",
            "billing",
            "strict",
            "project_rule",
        ];
        assert_eq!(serde_json::to_value(reasons)?, json!(names));
        let kinds = (EnvScope::Preview, StartupWarningKind::DataDirInGitRepo);
        let names = ["preview", "data_dir_in_git_repo"];
        assert_eq!(serde_json::to_value(kinds)?, json!(names));
        Ok(())
    }
}
