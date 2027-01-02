//! The run environment filter (FTR-ENVIRONMENT): which of the user's environment variables a
//! process started by Prometheon inherits, decided over variable names.
//!
//! Pure: the caller reads the host environment and hands it in; nothing here reads `std::env`,
//! a file or a clock. A value is looked at in memory for one test only (an address with a
//! password in it) and never leaves this module: the answer and the errors hold names alone.
//!
//! The levels, first match wins, are the doc comment of `ProjectEnvPolicy`: billing (for the
//! harness about to run only: a key changes who pays only for the CLI that reads it), the
//! agent's rules, the rules of the process kind, the harness's login names, strict mode, the
//! catalog. Inside one level `hold_back` beats `pass`. In the catalog level `not_secret_names`
//! overrides the two secret name lists (`EnvCatalogFile::not_secret_names`), not the address
//! test: an address with a password in it is held back whatever its name.

use std::collections::BTreeSet;

use flow_contracts::{
    EnvAuditSummary, EnvCatalogFile, EnvFilterRequest, EnvHeldBack, EnvHeldBackReason, EnvScope,
    FieldValidationError, ProjectEnvPolicy,
};

use crate::custom_program::is_valid_env_var_name;

/// What one variable gets.
enum Verdict {
    Pass,
    /// Passed because the user ticked this billing variable for the harness about to run.
    PassBilling,
    Hold(EnvHeldBackReason),
}

/// Decides every variable of `host` for one process and returns names only: `passed` (what
/// the adapter inherits) and `held_back` with the reason, both sorted by name.
#[must_use]
pub fn filter_process_env(
    host: &[(String, String)],
    catalog: &EnvCatalogFile,
    policy: &ProjectEnvPolicy,
    request: &EnvFilterRequest,
) -> EnvAuditSummary {
    let mut audit = EnvAuditSummary {
        scope: request.scope,
        strict_mode: policy.strict_mode,
        ..EnvAuditSummary::default()
    };
    for (name, value) in host {
        match decide(name, value, catalog, policy, request) {
            Verdict::Pass => audit.passed.push(name.clone()),
            Verdict::PassBilling => {
                audit.passed.push(name.clone());
                audit.billing_passed.push(name.clone());
            }
            Verdict::Hold(reason) => audit.held_back.push(EnvHeldBack {
                name: name.clone(),
                reason,
            }),
        }
    }
    audit.passed.sort();
    audit.billing_passed.sort();
    audit.held_back.sort_by(|a, b| a.name.cmp(&b.name));
    audit
}

fn decide(
    name: &str,
    value: &str,
    catalog: &EnvCatalogFile,
    policy: &ProjectEnvPolicy,
    request: &EnvFilterRequest,
) -> Verdict {
    // 1. A billing variable of the harness about to run: only a tick passes it, strict or not;
    // no rule and no kept name does. To any other process it is an ordinary name.
    if has_name(&request.harness_billing_names, name) {
        return if has_name(&policy.billing_opt_in, name) {
            Verdict::PassBilling
        } else {
            Verdict::Hold(EnvHeldBackReason::Billing)
        };
    }
    // 2. The agent's own rules, then the names the process keeps anyway.
    let agent_rules = (request.agent_id.as_ref()).and_then(|id| policy.agents.get(id));
    if let Some(verdict) = agent_rules.and_then(|r| rules_verdict(&r.pass, &r.hold_back, name)) {
        return verdict;
    }
    if has_name(&request.keep_names, name) {
        return Verdict::Pass;
    }
    // 3. The rules of the process kind, else the project's.
    let kind_rules = match request.scope {
        EnvScope::Agent => None,
        EnvScope::Check => policy.check.as_ref(),
        EnvScope::Preview => policy.preview.as_ref(),
    };
    let (pass, hold_back) = kind_rules.map_or((&policy.pass, &policy.hold_back), |r| {
        (&r.pass, &r.hold_back)
    });
    if let Some(verdict) = rules_verdict(pass, hold_back, name) {
        return verdict;
    }
    // 4. The sign-in names of the harness about to run.
    if has_name(&request.login_env_names, name) {
        return Verdict::Pass;
    }
    // 5. Strict mode keeps the catalog's short list (which still meets the catalog below).
    if policy.strict_mode && !any_match(&catalog.strict_names, name) {
        return Verdict::Hold(EnvHeldBackReason::Strict);
    }
    // 6. The catalog.
    let secret_name = (any_match(&catalog.secret_name_patterns, name)
        || any_match(&catalog.secret_names, name))
        && !any_match(&catalog.not_secret_names, name);
    if secret_name {
        Verdict::Hold(EnvHeldBackReason::SecretName)
    } else if has_password_url(value) {
        Verdict::Hold(EnvHeldBackReason::PasswordUrl)
    } else {
        Verdict::Pass
    }
}

/// One level's rules: `hold_back` beats `pass`; `None` when neither names the variable.
fn rules_verdict(pass: &[String], hold_back: &[String], name: &str) -> Option<Verdict> {
    if any_match(hold_back, name) {
        Some(Verdict::Hold(EnvHeldBackReason::ProjectRule))
    } else if any_match(pass, name) {
        Some(Verdict::Pass)
    } else {
        None
    }
}

/// An exact name in `names`, case ignored.
fn has_name(names: &[String], name: &str) -> bool {
    names.iter().any(|n| n.eq_ignore_ascii_case(name))
}

fn any_match(patterns: &[String], name: &str) -> bool {
    patterns.iter().any(|p| env_name_matches(p, name))
}

/// Whether the name pattern `pattern` matches the whole of `name`, ASCII case ignored. `*`
/// stands for any run of characters, also none; every other character stands for itself.
#[must_use]
pub fn env_name_matches(pattern: &str, name: &str) -> bool {
    let (pattern, name) = (pattern.as_bytes(), name.as_bytes());
    let (mut p, mut n) = (0, 0);
    // After the last `*` seen: where the pattern resumes and where the star's run ends.
    let mut star: Option<(usize, usize)> = None;
    while let Some(&byte) = name.get(n) {
        match pattern.get(p) {
            Some(b'*') => {
                p += 1;
                star = Some((p, n));
            }
            Some(c) if c.eq_ignore_ascii_case(&byte) => (p, n) = (p + 1, n + 1),
            Some(_) | None => match star {
                // Let the last star take one more character and try again.
                Some((resume, run_end)) => {
                    (p, n) = (resume, run_end + 1);
                    star = Some((resume, run_end + 1));
                }
                None => return false,
            },
        }
    }
    pattern
        .get(p..)
        .is_some_and(|rest| rest.iter().all(|&c| c == b'*'))
}

/// Whether `value` holds an address with a non-empty password: `scheme://user:password@host`.
/// Every `://` is looked at. The authority ends at the first `/`, `?`, `#` or white space and
/// the user part at its last `@`, so a password that holds `@` or `:` still counts.
fn has_password_url(value: &str) -> bool {
    value.match_indices("://").any(|(at, sep)| {
        let rest = value.get(at + sep.len()..).unwrap_or_default();
        let authority = (rest.split(|c: char| matches!(c, '/' | '?' | '#') || c.is_whitespace()))
            .next()
            .unwrap_or_default();
        (authority.rsplit_once('@'))
            .and_then(|(user_info, _host)| user_info.split_once(':'))
            .is_some_and(|(_user, password)| !password.is_empty())
    })
}

/// Checks a list of name patterns: the characters of a variable name plus `*`, at most 128,
/// not starting with a digit; not `*` alone (it would match every variable); no repeat, case
/// ignored. Each error names `<field>[<index>]` and never repeats the pattern itself.
#[must_use]
pub fn validate_env_patterns(field: &str, patterns: &[String]) -> Vec<FieldValidationError> {
    let mut seen = BTreeSet::new();
    let mut errors = Vec::new();
    for (index, pattern) in patterns.iter().enumerate() {
        let (code, message) = if !is_valid_env_var_name(&pattern.replace('*', "_")) {
            (
                "invalid_env_pattern",
                "A name pattern has 1 to 128 characters: ASCII letters, digits, `_` and `*` (any run of characters), and does not start with a digit.",
            )
        } else if pattern.bytes().all(|b| b == b'*') {
            (
                "env_pattern_matches_everything",
                "A pattern of `*` alone would match every variable: name the variables instead.",
            )
        } else if !seen.insert(pattern.to_ascii_uppercase()) {
            ("duplicate_env_pattern", "This pattern is already listed.")
        } else {
            continue;
        };
        errors.push(FieldValidationError {
            field: format!("{field}[{index}]"),
            code: code.to_owned(),
            message: message.to_owned(),
        });
    }
    errors
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use flow_contracts::EnvHeldBackReason::{
        Billing, PasswordUrl, ProjectRule, SecretName, Strict,
    };
    use flow_contracts::{AgentId, EnvNameRules};

    use super::*;

    type TestResult = Result<(), serde_json::Error>;
    /// `Ok(true)` passed as a ticked billing variable, `Ok(false)` passed, `Err` held back.
    type Outcome = Result<bool, EnvHeldBackReason>;

    const BILLING: &str = "ANTHROPIC_API_KEY";
    const LOGIN: &str = "CLAUDE_CODE_OAUTH_TOKEN";

    fn names(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

    fn rules(pass: &[&str], hold_back: &[&str]) -> EnvNameRules {
        EnvNameRules {
            pass: names(pass),
            hold_back: names(hold_back),
        }
    }

    /// A small catalog of its own, so the order tests do not move with the shipped file.
    fn catalog() -> EnvCatalogFile {
        EnvCatalogFile {
            schema_version: 1,
            secret_name_patterns: names(&["*KEY*", "*TOKEN*"]),
            secret_names: names(&["SENTRY_DSN"]),
            not_secret_names: names(&["KEYMAP"]),
            strict_names: names(&["PATH", "HTTPS_PROXY", "LC_*"]),
        }
    }

    fn agent_request(agent: &str) -> EnvFilterRequest {
        EnvFilterRequest {
            agent_id: Some(AgentId::from(agent)),
            login_env_names: names(&[LOGIN]),
            harness_billing_names: names(&[BILLING]),
            ..EnvFilterRequest::default()
        }
    }

    /// The verdict for one variable, alone in the host environment.
    fn verdict(
        (name, value): (&str, &str),
        catalog: &EnvCatalogFile,
        policy: &ProjectEnvPolicy,
        request: &EnvFilterRequest,
    ) -> Outcome {
        let host = [(name.to_owned(), value.to_owned())];
        let audit = filter_process_env(&host, catalog, policy, request);
        match audit.held_back.as_slice() {
            [held] => Err(held.reason),
            [] if audit.passed == [name] => Ok(audit.billing_passed == [name]),
            _ => panic!("one variable in, one verdict out"),
        }
    }

    #[test]
    fn default_mode_with_the_shipped_catalog_keeps_build_variables_and_holds_secrets() -> TestResult
    {
        let shipped: EnvCatalogFile =
            serde_json::from_str(include_str!("../../../definitions/environment.json"))?;
        for list in [
            &shipped.secret_name_patterns,
            &shipped.secret_names,
            &shipped.not_secret_names,
            &shipped.strict_names,
        ] {
            assert!(validate_env_patterns("catalog", list).is_empty());
        }
        let host: Vec<(String, String)> = [
            ("JAVA_HOME", "/opt/jdk"),
            ("PATH", "/usr/bin"),
            ("HTTPS_PROXY", "http://proxy.local:3128"),
            ("TOKENIZERS_PARALLELISM", "false"),
            ("CLAUDE_CODE_MAX_OUTPUT_TOKENS", "8000"),
            ("github_token", "not-a-real-one"),
            ("MYSQL_PWD", "not-a-real-one"),
            ("DATABASE_URL", "postgres://app:hunter2@db.local/app"),
            (BILLING, "not-a-real-one"),
        ]
        .iter()
        .map(|(n, v)| ((*n).to_owned(), (*v).to_owned()))
        .collect();
        let audit = filter_process_env(
            &host,
            &shipped,
            &ProjectEnvPolicy::default(),
            &agent_request("agt_any"),
        );
        let passed =
            "CLAUDE_CODE_MAX_OUTPUT_TOKENS HTTPS_PROXY JAVA_HOME PATH TOKENIZERS_PARALLELISM";
        assert_eq!(audit.passed.join(" "), passed);
        let held: Vec<(&str, EnvHeldBackReason)> = (audit.held_back.iter())
            .map(|h| (h.name.as_str(), h.reason))
            .collect();
        let expected = [
            (BILLING, Billing),
            ("DATABASE_URL", PasswordUrl),
            ("MYSQL_PWD", SecretName),
            ("github_token", SecretName),
        ];
        assert_eq!(held, expected);
        assert!(audit.billing_passed.is_empty() && !audit.strict_mode);
        Ok(())
    }

    #[test]
    fn strict_mode_passes_the_short_list_login_names_and_named_rules_of_each_scope() {
        let policy = ProjectEnvPolicy {
            strict_mode: true,
            pass: names(&["JAVA_HOME"]),
            agents: BTreeMap::from([(AgentId::from("agt_deploy"), rules(&["AWS_PROFILE"], &[]))]),
            check: Some(rules(&["CI"], &[])),
            preview: Some(rules(&["PORT"], &["LC_ALL"])),
            ..ProjectEnvPolicy::default()
        };
        let check = EnvFilterRequest {
            scope: EnvScope::Check,
            ..EnvFilterRequest::default()
        };
        let preview = EnvFilterRequest {
            scope: EnvScope::Preview,
            ..EnvFilterRequest::default()
        };
        let (deploy, other) = (agent_request("agt_deploy"), agent_request("agt_other"));
        let proxy_with_password = ("HTTPS_PROXY", "http://me:pw@proxy.local:3128");
        let cases: [(&EnvFilterRequest, (&str, &str), Outcome); 11] = [
            (&other, ("PATH", "/usr/bin"), Ok(false)),
            (&other, ("lc_all", "C"), Ok(false)),
            (&other, (LOGIN, "x"), Ok(false)),
            (&check, (LOGIN, "x"), Err(Strict)),
            (&other, ("EDITOR", "vim"), Err(Strict)),
            (&other, ("JAVA_HOME", "/opt/jdk"), Ok(false)),
            (&deploy, ("AWS_PROFILE", "dev"), Ok(false)),
            (&other, ("AWS_PROFILE", "dev"), Err(Strict)),
            (&check, ("CI", "1"), Ok(false)),
            (&check, ("JAVA_HOME", "/opt/jdk"), Err(Strict)),
            (&preview, ("LC_ALL", "C"), Err(ProjectRule)),
        ];
        for (request, variable, expected) in cases {
            let got = verdict(variable, &catalog(), &policy, request);
            assert_eq!(got, expected, "{} in {:?}", variable.0, request.scope);
        }
        // A name on the short list still meets the catalog.
        let got = verdict(proxy_with_password, &catalog(), &policy, &other);
        assert_eq!(got, Err(PasswordUrl));
    }

    /// One name that harness A declares as changing who pays: held from A's runs unless ticked,
    /// whatever else names it; to B's runs and a check an ordinary name the later levels decide,
    /// unless B declares it too.
    #[test]
    fn a_billing_variable_is_held_from_its_own_harness_unless_ticked_and_ordinary_elsewhere() {
        let policy = |strict: bool, ticked: bool, pass: &[&str], hold_back: &[&str]| {
            let ticks: &[&str] = if ticked { &["anthropic_api_key"] } else { &[] };
            ProjectEnvPolicy {
                strict_mode: strict,
                pass: names(pass),
                hold_back: names(hold_back),
                billing_opt_in: names(ticks),
                ..ProjectEnvPolicy::default()
            }
        };
        let passed_everywhere = ProjectEnvPolicy {
            agents: BTreeMap::from([(AgentId::from("agt_a"), rules(&[BILLING], &[]))]),
            ..policy(true, false, &["ANTHROPIC_*"], &[])
        };
        let run_of_a = agent_request("agt_a");
        let a_named = EnvFilterRequest {
            keep_names: names(&[BILLING]),
            ..run_of_a.clone()
        };
        let run_of_b = EnvFilterRequest {
            login_env_names: Vec::new(),
            harness_billing_names: names(&["OTHER_VENDOR_KEY"]),
            ..run_of_a.clone()
        };
        let b_named = EnvFilterRequest {
            keep_names: names(&[BILLING]),
            ..run_of_b.clone()
        };
        let b_declares_too = EnvFilterRequest {
            harness_billing_names: names(&["OTHER_VENDOR_KEY", BILLING]),
            ..b_named.clone()
        };
        let check = EnvFilterRequest {
            scope: EnvScope::Check,
            ..EnvFilterRequest::default()
        };
        let none = |strict| policy(strict, false, &[], &[]);
        let ticked = |strict| policy(strict, true, &[], &[]);
        let cases: [(&str, ProjectEnvPolicy, &EnvFilterRequest, Outcome); 16] = [
            ("A, not ticked", none(false), &run_of_a, Err(Billing)),
            ("A, ticked", ticked(false), &run_of_a, Ok(true)),
            ("A, strict, not ticked", none(true), &run_of_a, Err(Billing)),
            ("A, strict, ticked", ticked(true), &run_of_a, Ok(true)),
            ("A, its agent names it", none(false), &a_named, Err(Billing)),
            ("A, every pass", passed_everywhere, &a_named, Err(Billing)),
            ("B, default", none(false), &run_of_b, Err(SecretName)),
            ("B, ticked for A", ticked(false), &run_of_b, Err(SecretName)),
            ("B, its agent names it", none(false), &b_named, Ok(false)),
            ("B, strict, named", none(true), &b_named, Ok(false)),
            ("B, strict", ticked(true), &run_of_b, Err(Strict)),
            (
                "B, passed",
                policy(false, false, &[BILLING], &[]),
                &run_of_b,
                Ok(false),
            ),
            (
                "B, held",
                policy(false, false, &[], &["ANTHROPIC_*"]),
                &run_of_b,
                Err(ProjectRule),
            ),
            ("a check, ticked", ticked(false), &check, Err(SecretName)),
            (
                "B declares it too",
                none(false),
                &b_declares_too,
                Err(Billing),
            ),
            (
                "B declares it too, ticked",
                ticked(false),
                &b_declares_too,
                Ok(true),
            ),
        ];
        for (row, policy, request, expected) in cases {
            let got = verdict((BILLING, "x"), &catalog(), &policy, request);
            assert_eq!(got, expected, "{row}");
        }
    }

    /// Each row would answer otherwise if its two levels were swapped.
    #[test]
    fn levels_apply_in_order_and_hold_back_beats_pass_inside_one() {
        let ticked_but_project_held = ProjectEnvPolicy {
            hold_back: names(&["*KEY*"]),
            billing_opt_in: names(&[BILLING]),
            ..ProjectEnvPolicy::default()
        };
        let agent_beats_project = ProjectEnvPolicy {
            hold_back: names(&["AWS_*", "DEPLOY_*", "CLAUDE_*"]),
            agents: BTreeMap::from([(
                AgentId::from("agt_a"),
                rules(&["AWS_PROFILE", "NPM_*"], &["NPM_TOKEN", "SENTRY_*"]),
            )]),
            pass: names(&["GITHUB_TOKEN", "NPM_TOKEN"]),
            ..ProjectEnvPolicy::default()
        };
        let strict = ProjectEnvPolicy {
            strict_mode: true,
            pass: names(&["JAVA_HOME"]),
            ..ProjectEnvPolicy::default()
        };
        let request = EnvFilterRequest {
            keep_names: names(&["DEPLOY_HOST", "SENTRY_DSN"]),
            ..agent_request("agt_a")
        };
        let none = ProjectEnvPolicy::default();
        let cases: [(&ProjectEnvPolicy, &str, Outcome); 11] = [
            (&ticked_but_project_held, BILLING, Ok(true)), // 1 before 3
            (&agent_beats_project, "AWS_PROFILE", Ok(false)), // 2 before 3
            (&agent_beats_project, "DEPLOY_HOST", Ok(false)), // 2 (kept) before 3
            (&agent_beats_project, "NPM_TOKEN", Err(ProjectRule)), // inside 2, and 2 before 3
            (&agent_beats_project, "SENTRY_DSN", Err(ProjectRule)), // inside 2: rules before kept
            (&agent_beats_project, LOGIN, Err(ProjectRule)), // 3 before 4
            (&agent_beats_project, "GITHUB_TOKEN", Ok(false)), // 3 before 6
            (&strict, "JAVA_HOME", Ok(false)),             // 3 before 5
            (&strict, LOGIN, Ok(false)),                   // 4 before 5
            (&none, LOGIN, Ok(false)),                     // 4 before 6
            (&strict, "EDITOR", Err(Strict)),              // 5 before 6
        ];
        for (policy, name, expected) in cases {
            let got = verdict((name, "x"), &catalog(), policy, &request);
            assert_eq!(got, expected, "{name}");
        }
        // Inside level 3: a project's hold-back beats its pass.
        let both = ProjectEnvPolicy {
            pass: names(&["NPM_*"]),
            hold_back: names(&["NPM_CONFIG_CACHE"]),
            ..ProjectEnvPolicy::default()
        };
        let got = verdict(("NPM_CONFIG_CACHE", "x"), &catalog(), &both, &request);
        assert_eq!(got, Err(ProjectRule));
    }

    #[test]
    fn the_address_test_finds_a_password_only_in_the_authority() {
        let cases = [
            ("postgres://app:hunter2@db.local:5432/app", true),
            ("jdbc:postgresql://app:pw@db/app", true),
            ("redis://:pw@cache.local", true),
            ("smtp://user:p@ss@mail.local", true),
            ("smtp://user:pa:ss@mail.local", true),
            ("--url=amqp://u:p@q.local,amqp://q2.local", true),
            ("https://user@host.local", false),
            ("https://user:@host.local", false),
            ("http://proxy.local:3128", false),
            ("https://host.local/a:b@c", false),
            ("https://host.local/?u=a:b@c", false),
            ("https://registry.local/@scope/pkg", false),
            ("user:pw@host.local", false),
            ("", false),
        ];
        for (row, (value, expected)) in cases.into_iter().enumerate() {
            assert_eq!(has_password_url(value), expected, "row {row}");
        }
    }

    #[test]
    fn name_patterns_match_whole_names_case_ignored_and_a_lone_star_is_refused() {
        let cases = [
            ("", "", true),
            ("", "PATH", false),
            ("PATH", "path", true),
            ("PATH", "PATHEXT", false),
            ("PATHEXT", "PATH", false),
            ("LC_*", "LC_ALL", true),
            ("LC_*", "LC", false),
            ("*TOKEN*", "TOKEN", true),
            ("*TOKEN*", "github_token_ro", true),
            ("*_PWD", "OLDPWD", false),
            ("A*B*C", "AXXBYC", true),
            ("A*B*C", "AXXBYCD", false),
            ("A**B", "AB", true),
            ("**", "ANYTHING", true),
        ];
        for (pattern, name, expected) in cases {
            assert_eq!(
                env_name_matches(pattern, name),
                expected,
                "{pattern} ~ {name}"
            );
        }
        let too_long = "A".repeat(129);
        let patterns = names(&[
            "*KEY*", "LC_*", "_X", "*", "**", "", "1A*", "A-B", "A=B", "lc_*",
        ]);
        let patterns = [patterns, vec![too_long]].concat();
        let errors: Vec<(String, String)> = validate_env_patterns("check.pass", &patterns)
            .into_iter()
            .map(|e| (e.field, e.code))
            .collect();
        let expected: Vec<(String, String)> = [
            (3, "env_pattern_matches_everything"),
            (4, "env_pattern_matches_everything"),
            (5, "invalid_env_pattern"),
            (6, "invalid_env_pattern"),
            (7, "invalid_env_pattern"),
            (8, "invalid_env_pattern"),
            (9, "duplicate_env_pattern"),
            (10, "invalid_env_pattern"),
        ]
        .iter()
        .map(|(i, code)| (format!("check.pass[{i}]"), (*code).to_owned()))
        .collect();
        assert_eq!(errors, expected);
    }

    #[test]
    fn no_value_of_the_host_reaches_the_summary() -> TestResult {
        let values = [
            "postgres://app:v4lue-one@db.local/app",
            "v4lue-two",
            "v4lue-three",
            "v4lue-four",
            "v4lue-five",
        ];
        let host: Vec<(String, String)> =
            ["DATABASE_URL", "GITHUB_TOKEN", BILLING, "EDITOR", "PATH"]
                .iter()
                .zip(values)
                .map(|(n, v)| ((*n).to_owned(), v.to_owned()))
                .collect();
        let policies = [
            ProjectEnvPolicy::default(),
            ProjectEnvPolicy {
                strict_mode: true,
                pass: names(&["DATABASE_URL"]),
                billing_opt_in: names(&[BILLING]),
                ..ProjectEnvPolicy::default()
            },
        ];
        for policy in &policies {
            let audit = filter_process_env(&host, &catalog(), policy, &agent_request("agt_a"));
            assert_eq!(audit.passed.len() + audit.held_back.len(), host.len());
            // The messages never print the value they look for.
            for text in [serde_json::to_string(&audit)?, format!("{audit:?}")] {
                assert!(!text.contains("v4lue"), "a host value leaked");
            }
        }
        Ok(())
    }
}
