//! Code outputs: the work is judged from Git and the linked folder's check command, so a code
//! output passes without any `submit_output` call.

use flow_contracts::{
    CleanCodeCheck, OutputCheck, OutputCheckContext, OutputCheckResult, OutputContract, OutputKind,
    is_safe_relative_path,
};

use super::{CodeOutputCheck, NO_COMMIT_FINDING, err, mismatch, norm, one};

impl OutputCheck for CodeOutputCheck {
    fn kind(&self) -> OutputKind {
        OutputKind::Code
    }

    fn check(&self, ctx: &OutputCheckContext) -> OutputCheckResult {
        let OutputContract::Code { check_command: _ } = &ctx.contract else {
            return mismatch(OutputKind::Code, ctx.contract.kind());
        };
        // A legacy contract `check_command` is ignored: the linked folder's command is evidence.
        let Some(git) = &ctx.evidence.git else {
            return one("No Git evidence was collected for this output.", None);
        };
        let mut findings = Vec::new();
        if git.commits_after_start == 0 {
            findings.push(err(NO_COMMIT_FINDING, None));
        }
        if !git.tree_clean {
            findings.push(err(
                "Uncommitted changes are left in the working folder.",
                None,
            ));
        }
        if let Some(owned) = &ctx.evidence.owned_paths {
            // `.` is the whole working folder; empty, absolute or `..` paths limit nothing and
            // are refused instead of being read as "no limit".
            let whole = owned.iter().any(|o| matches!(o.trim(), "." | "./"));
            let mut valid = Vec::new();
            for o in owned.iter().filter(|o| !matches!(o.trim(), "." | "./")) {
                if is_safe_relative_path(o) {
                    valid.push(o.as_str());
                } else {
                    findings.push(err(
                        "Owned path must be relative to the working folder, without `..`.",
                        Some(o.clone()),
                    ));
                }
            }
            for file in ctx.evidence.changed_files.iter().filter(|_| !whole) {
                if !valid.iter().any(|o| is_under(file, o)) {
                    findings.push(err(
                        "File changed outside the paths this agent owns.",
                        Some(file.clone()),
                    ));
                }
            }
        }
        if let Some(cmd) = &ctx.evidence.check_command {
            let verdict = if cmd.timed_out {
                Some("The folder's check command timed out.".to_owned())
            } else {
                match cmd.exit_code {
                    Some(0) => None,
                    Some(code) => Some(format!("The folder's check command exited with {code}.")),
                    None => Some("The folder's check command was stopped.".to_owned()),
                }
            };
            if let Some(msg) = verdict {
                let tail = cmd.output_tail.trim();
                let msg = if tail.is_empty() {
                    msg
                } else {
                    format!("{msg}\n{tail}")
                };
                findings.push(err(msg, None));
            }
        }
        OutputCheckResult { findings }
    }
}

impl CodeOutputCheck {
    /// Turns the clean-code check of a change into one error per rejected file, each naming
    /// its path, so the agent's one retry is told exactly which files to remove.
    #[must_use]
    pub fn check_clean_code(&self, check: &CleanCodeCheck) -> OutputCheckResult {
        let findings = check
            .violations
            .iter()
            .map(|v| {
                err(
                    format!(
                        "Remove this file from your commits: it matches the project's clean-code pattern `{}`.",
                        v.pattern
                    ),
                    Some(v.path.clone()),
                )
            })
            .collect();
        OutputCheckResult { findings }
    }
}

/// `true` when `file` is `owned` itself or lies inside the folder `owned` (a safe relative path).
fn is_under(file: &str, owned: &str) -> bool {
    let (file, owned) = (norm(file), norm(owned).trim_end_matches('/'));
    file == owned
        || file
            .strip_prefix(owned)
            .is_some_and(|rest| rest.starts_with('/'))
}
