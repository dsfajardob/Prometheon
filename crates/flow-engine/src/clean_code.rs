//! Pure clean-code rules: which files a change may not leave behind (the project's
//! `clean_code_patterns`) and which build or environment folders a new repository should ignore.
//!
//! Paths are relative to the repository root with `/` separators. Patterns are
//! case-insensitive globs: `*` and `?` stay inside one path part, `**` crosses parts. A pattern
//! without `/` matches any single part of a path (`notes*.md`, `node_modules`); one with `/`
//! matches the path from the root or a folder at its start (`docs/agent/`, `**/prompt.md`).
//! A trailing `/` matches folders only.
//!
//! A project that sets no patterns gets the shipped defaults (`definitions/clean-code-patterns.json`,
//! read at compile time); an explicit empty list turns the check off.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use flow_contracts::{CleanCodeCheck, CleanCodeViolation};
use serde::Deserialize;

const SHIPPED_CLEAN_CODE_PATTERNS_JSON: &str =
    include_str!("../../../definitions/clean-code-patterns.json");

#[derive(Deserialize)]
struct CleanCodeDefaults {
    schema_version: u32,
    patterns: Vec<CleanCodeDefault>,
}

#[derive(Deserialize)]
struct CleanCodeDefault {
    pattern: String,
}

/// Parses a `clean-code-patterns.json` document into its list of patterns.
///
/// # Errors
/// When the JSON is invalid, its `schema_version` is not 1 or a pattern is blank.
pub fn parse_clean_code_defaults(json: &str) -> Result<Vec<String>, String> {
    let parsed: CleanCodeDefaults = serde_json::from_str(json)
        .map_err(|err| format!("invalid clean-code-patterns.json: {err}"))?;
    if parsed.schema_version != 1 {
        return Err(format!(
            "unsupported clean-code-patterns schema_version {}",
            parsed.schema_version
        ));
    }
    let patterns: Vec<String> = parsed.patterns.into_iter().map(|p| p.pattern).collect();
    if patterns.iter().any(|p| p.trim().is_empty()) {
        return Err("clean-code-patterns.json has a blank pattern".to_owned());
    }
    Ok(patterns)
}

static SHIPPED_DEFAULTS: OnceLock<Result<Vec<String>, String>> = OnceLock::new();

fn shipped_defaults() -> &'static Result<Vec<String>, String> {
    SHIPPED_DEFAULTS.get_or_init(|| parse_clean_code_defaults(SHIPPED_CLEAN_CODE_PATTERNS_JSON))
}

/// The patterns a project's change is checked against: the project's own list when it sets one
/// (an empty list turns the check off), the shipped defaults when it sets none. A shipped file
/// that does not parse leaves no defaults and logs a warning.
#[must_use]
pub fn effective_clean_code_patterns(project: Option<Vec<String>>) -> Vec<String> {
    if let Some(patterns) = project {
        return patterns;
    }
    match shipped_defaults() {
        Ok(defaults) => defaults.clone(),
        Err(err) => {
            tracing::warn!("no default clean-code patterns: {err}");
            Vec::new()
        }
    }
}

/// One change to one path, as the commits of a change report it (`git log --name-status`, oldest
/// first; a rename is a `Removed` of the old path and an `Added` of the new one).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PathChange {
    Added(String),
    Modified(String),
    Removed(String),
}

/// Checks the files a change adds against `patterns`. Only files new at the end of the change
/// count: a path whose first change is not `Added` was already in the repository, and a path
/// whose last change is `Removed` is gone at the end.
#[must_use]
pub fn evaluate_added_paths(changes: &[PathChange], patterns: &[String]) -> CleanCodeCheck {
    // path -> (new in this change, present at its end)
    let mut paths: BTreeMap<&str, (bool, bool)> = BTreeMap::new();
    for change in changes {
        let (path, added, present) = match change {
            PathChange::Added(p) => (p, true, true),
            PathChange::Modified(p) => (p, false, true),
            PathChange::Removed(p) => (p, false, false),
        };
        paths.entry(norm(path)).or_insert((added, present)).1 = present;
    }
    let violations = paths
        .into_iter()
        .filter(|(_, (new, present))| *new && *present)
        .filter_map(|(path, _)| {
            let pattern = patterns.iter().find(|p| path_matches(p, path))?;
            Some(CleanCodeViolation {
                path: path.to_owned(),
                pattern: pattern.trim().to_owned(),
            })
        })
        .collect();
    CleanCodeCheck { violations }
}

/// Build output and environment folders (and the `.env` file) worth ignoring.
const IGNORE_CANDIDATES: &[&str] = &[
    "node_modules/",
    "target/",
    "dist/",
    "build/",
    ".next/",
    ".nuxt/",
    ".turbo/",
    ".gradle/",
    "coverage/",
    "__pycache__/",
    ".pytest_cache/",
    ".mypy_cache/",
    ".venv/",
    "venv/",
    ".env",
];

/// Proposes `.gitignore` lines for the build and environment folders found among `paths` (a
/// folder may be listed with a trailing `/`) that `existing_gitignore` does not already name.
#[must_use]
pub fn propose_gitignore(paths: &[String], existing_gitignore: &str) -> Vec<String> {
    let existing: Vec<&str> = existing_gitignore
        .lines()
        .map(|l| l.trim().trim_matches('/'))
        .collect();
    IGNORE_CANDIDATES
        .iter()
        .filter(|c| !existing.contains(&c.trim_end_matches('/')))
        .filter(|c| paths.iter().any(|p| path_matches(c, norm(p))))
        .map(|c| (*c).to_owned())
        .collect()
}

fn norm(path: &str) -> &str {
    path.trim().trim_start_matches("./")
}

/// `true` when `path` (a file, or a folder when it ends with `/`) matches `pattern`.
pub(crate) fn path_matches(pattern: &str, path: &str) -> bool {
    let pattern = norm(pattern).to_lowercase();
    let folders_only = pattern.ends_with('/');
    let pattern = pattern.trim_matches('/');
    let anchored = pattern.contains('/');
    let glob_chars: Vec<char> = pattern.chars().collect();
    let path = path.to_lowercase();
    let is_folder = path.ends_with('/');
    let parts: Vec<&str> = path.trim_end_matches('/').split('/').collect();
    if pattern.is_empty() {
        return false;
    }
    // The last part is a file unless the path names a folder; a folder pattern skips it.
    let usable = if folders_only && !is_folder {
        parts.len().saturating_sub(1)
    } else {
        parts.len()
    };
    if anchored {
        (1..=usable).any(|k| {
            let prefix: Vec<char> = parts
                .iter()
                .take(k)
                .copied()
                .collect::<Vec<_>>()
                .join("/")
                .chars()
                .collect();
            glob(&glob_chars, &prefix)
        })
    } else {
        parts.iter().take(usable).any(|part| {
            let part: Vec<char> = part.chars().collect();
            glob(&glob_chars, &part)
        })
    }
}

fn glob(pattern: &[char], text: &[char]) -> bool {
    let rest = |n: usize| text.get(n..).unwrap_or_default();
    match pattern {
        [] => text.is_empty(),
        ['*', '*', tail @ ..] => {
            // `**/x` also matches `x` at the top.
            let after_slash = tail.strip_prefix(&['/']);
            after_slash.is_some_and(|t| glob(t, text))
                || (0..=text.len()).any(|i| glob(tail, rest(i)))
        }
        ['*', tail @ ..] => {
            for i in 0..=text.len() {
                if glob(tail, rest(i)) {
                    return true;
                }
                if text.get(i) == Some(&'/') {
                    return false;
                }
            }
            false
        }
        ['?', tail @ ..] => text.first().is_some_and(|c| *c != '/') && glob(tail, rest(1)),
        [c, tail @ ..] => text.first() == Some(c) && glob(tail, rest(1)),
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use flow_contracts::OutputKind;
    use flow_contracts::projects_agents::OutputValidationRecord;

    use super::*;
    use crate::output_checks::{CodeOutputCheck, RepairDecision, decide_repair};

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| (*x).to_owned()).collect()
    }

    fn added(paths: &[&str]) -> Vec<PathChange> {
        paths
            .iter()
            .map(|p| PathChange::Added((*p).to_owned()))
            .collect()
    }

    fn flagged(check: &CleanCodeCheck) -> Vec<(&str, &str)> {
        let v = &check.violations;
        v.iter()
            .map(|x| (x.path.as_str(), x.pattern.as_str()))
            .collect()
    }

    #[test]
    fn added_paths_match_patterns_case_insensitively() {
        let patterns = s(&[
            "notes*.md",
            "*.TMP",
            "docs/agent/",
            "**/prompt.md",
            ".scratch",
        ]);
        let cases: &[(&str, Option<&str>)] = &[
            ("NOTES.md", Some("notes*.md")),
            ("src/notes-2.MD", Some("notes*.md")),
            ("build/out.tmp", Some("*.TMP")),
            ("Docs/Agent/plan.md", Some("docs/agent/")),
            ("docs/agent", None),
            ("a/b/Prompt.md", Some("**/prompt.md")),
            ("prompt.md", Some("**/prompt.md")),
            ("x/.scratch/log.txt", Some(".scratch")),
            ("src/main.rs", None),
            ("docs/notes/readme.md", None),
        ];
        for (path, pattern) in cases {
            let check = evaluate_added_paths(&added(&[path]), &patterns);
            let expected: Vec<(&str, &str)> = pattern.iter().map(|p| (*path, *p)).collect();
            assert_eq!(flagged(&check), expected, "{path}");
            assert_eq!(check.passed(), pattern.is_none(), "{path}");
        }
    }

    #[test]
    fn only_files_new_at_the_end_of_the_change_count() {
        use PathChange::{Added, Modified, Removed};
        let patterns = s(&["*.tmp"]);
        let p = |x: &str| x.to_owned();
        let cases: Vec<(Vec<PathChange>, Vec<&str>)> = vec![
            (vec![Modified(p("old.tmp"))], vec![]),
            (vec![Removed(p("old.tmp")), Added(p("old.tmp"))], vec![]),
            (vec![Added(p("a.tmp")), Removed(p("a.tmp"))], vec![]),
            (vec![Added(p("a.tmp")), Modified(p("a.tmp"))], vec!["a.tmp"]),
            (
                vec![Added(p("a.tmp")), Removed(p("a.tmp")), Added(p("./a.tmp"))],
                vec!["a.tmp"],
            ),
        ];
        for (changes, expected) in cases {
            let check = evaluate_added_paths(&changes, &patterns);
            let paths: Vec<&str> = check.violations.iter().map(|v| v.path.as_str()).collect();
            assert_eq!(paths, expected, "{changes:?}");
        }
    }

    #[test]
    fn code_check_names_each_rejected_file_in_the_retry() {
        let check = evaluate_added_paths(
            &added(&["NOTES.md", "src/lib.rs", "x.tmp"]),
            &s(&["notes*.md", "*.tmp"]),
        );
        let result = CodeOutputCheck.check_clean_code(&check);
        let paths: Vec<Option<&str>> = result.findings.iter().map(|f| f.path.as_deref()).collect();
        assert_eq!(paths, [Some("NOTES.md"), Some("x.tmp")]);
        assert!(!result.passed());
        assert!(
            CodeOutputCheck
                .check_clean_code(&CleanCodeCheck::default())
                .passed()
        );
        let record = OutputValidationRecord {
            expected_kind: OutputKind::Code,
            delivered_kind: None,
            passed: false,
            errors: result.findings,
            attempt: NonZeroU32::MIN,
        };
        let RepairDecision::Retry { message } = decide_repair(&record) else {
            panic!("first failure must retry");
        };
        assert!(
            message.contains("(NOTES.md)") && message.contains("(x.tmp)"),
            "{message}"
        );
    }

    #[test]
    fn shipped_defaults_parse_and_apply_only_when_the_project_sets_none() {
        let shipped = parse_clean_code_defaults(SHIPPED_CLEAN_CODE_PATTERNS_JSON);
        let shipped = shipped.unwrap_or_else(|err| panic!("{err}"));
        assert!(shipped.contains(&".prometheon/".to_owned()), "{shipped:?}");
        assert_eq!(effective_clean_code_patterns(None), shipped);
        assert_eq!(
            effective_clean_code_patterns(Some(Vec::new())),
            Vec::<String>::new()
        );
        assert_eq!(
            effective_clean_code_patterns(Some(s(&["*.tmp"]))),
            s(&["*.tmp"])
        );

        let leftovers = added(&["foo.orig", ".prometheon/x", "src/a/.DS_Store", ".env.local"]);
        let defaults = evaluate_added_paths(&leftovers, &effective_clean_code_patterns(None));
        let paths: Vec<&str> = defaults
            .violations
            .iter()
            .map(|v| v.path.as_str())
            .collect();
        assert_eq!(
            paths,
            [".env.local", ".prometheon/x", "foo.orig", "src/a/.DS_Store"]
        );
        let off = effective_clean_code_patterns(Some(Vec::new()));
        assert!(evaluate_added_paths(&leftovers, &off).passed());

        let legit = added(&[
            ".env.example",
            ".env.sample",
            "src/main.rs",
            "docs/prometheon.md",
        ]);
        assert!(evaluate_added_paths(&legit, &shipped).passed());
    }

    #[test]
    fn invalid_defaults_files_fail_clearly() {
        let cases = [
            "not json",
            r#"{"schema_version": 2, "patterns": []}"#,
            r#"{"schema_version": 1, "patterns": [{"pattern": " "}]}"#,
        ];
        for json in cases {
            assert!(parse_clean_code_defaults(json).is_err(), "{json}");
        }
    }

    #[test]
    fn gitignore_proposal_lists_missing_build_and_env_folders() {
        let cases: &[(&[&str], &str, &[&str])] = &[
            (&["node_modules/", "src/a.ts"], "", &["node_modules/"]),
            (
                &["web/node_modules/x/index.js", "target/debug/app"],
                "",
                &["node_modules/", "target/"],
            ),
            (
                &[".venv/bin/python", ".env", "__pycache__/m.pyc"],
                "",
                &["__pycache__/", ".venv/", ".env"],
            ),
            (
                &["node_modules/", "dist/app.js"],
                "/node_modules/\n# build\n",
                &["dist/"],
            ),
            (&["src/target.rs", "docs/build.md", "env.example"], "", &[]),
        ];
        for (paths, existing, expected) in cases {
            assert_eq!(
                propose_gitignore(&s(paths), existing),
                s(expected),
                "{paths:?}"
            );
        }
    }
}
