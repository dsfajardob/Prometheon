//! Gathers the facts an output check needs (files, Git state, the linked folder's check
//! command) and hands them to the pure checks in `flow_engine::output_checks`. No pass or fail
//! decision is made here.

use std::{num::NonZeroU32, path::Path, process::Stdio, time::Duration};

use flow_contracts::{
    CheckCommandEvidence, ContractResult, GitEvidence, OutputContract, OutputEvidence,
    OutputValidationRecord, SubmittedOutput, is_safe_relative_path,
};
use flow_engine::output_checks::validate_submission;
use flow_git_cas::GitWorktreeDriver;
use flow_harnesses::{
    DEFAULT_GRACE_PERIOD_MS, ProcessTreeGuard, configure_process_group, terminate_process_tree,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::Command,
    task::JoinHandle,
};

/// Bytes of the check command's output kept for the evidence (the end of it).
const OUTPUT_TAIL_BYTES: usize = 8 * 1024;
const DRAIN_TIMEOUT: Duration = Duration::from_millis(250);

/// Where an agent worked and what to look at once it is done.
#[derive(Clone, Debug)]
pub struct OutputProbeRequest<'a> {
    /// The folder the agent worked in (its worktree, or the folder itself when not Git).
    pub folder: &'a Path,
    /// The commit the agent started from; `None` when the folder is not a Git checkout.
    pub start_ref: Option<&'a str>,
    /// Files the contract names (a text contract's `expected_files`).
    pub expected_files: &'a [String],
    /// The node's owned paths, when it has any.
    pub owned_paths: Option<Vec<String>>,
    /// The linked folder's `check_command`.
    pub check_command: Option<&'a str>,
    pub check_timeout: Duration,
}

/// Thin I/O adapter between a finished agent run and the pure output checks.
#[derive(Clone, Copy, Debug, Default)]
pub struct OutputProbeAdapter;

impl OutputProbeAdapter {
    /// Collects the evidence for `req` and lets the flow-engine check for `contract` judge it.
    ///
    /// # Errors
    /// Fails when Git cannot be read in a folder that has a `start_ref`.
    pub async fn check(
        contract: &OutputContract,
        submitted: Option<&SubmittedOutput>,
        req: &OutputProbeRequest<'_>,
        attempt: NonZeroU32,
    ) -> ContractResult<OutputValidationRecord> {
        let evidence = Self::collect(req).await?;
        Ok(validate_submission(contract, submitted, evidence, attempt))
    }

    /// Gathers changed files, Git state and the check command's result as plain data.
    ///
    /// # Errors
    /// Fails when Git cannot be read in a folder that has a `start_ref`.
    pub async fn collect(req: &OutputProbeRequest<'_>) -> ContractResult<OutputEvidence> {
        let (changed_files, git) = match req.start_ref {
            Some(start) => {
                let files = GitWorktreeDriver::changed_files_since(req.folder, start).await?;
                let git = GitEvidence {
                    commits_after_start: GitWorktreeDriver::commits_since(req.folder, start)
                        .await?,
                    tree_clean: GitWorktreeDriver::is_clean_worktree(req.folder).await?,
                };
                (files, Some(git))
            }
            None => (existing_files(req.folder, req.expected_files).await, None),
        };
        let check_command = match req.check_command.map(str::trim) {
            Some(cmd) if !cmd.is_empty() => {
                Some(run_check_command(req.folder, cmd, req.check_timeout).await)
            }
            Some(_) | None => None,
        };
        Ok(OutputEvidence {
            changed_files,
            check_command,
            git,
            owned_paths: req.owned_paths.clone(),
            ..OutputEvidence::default()
        })
    }
}

/// Without Git there is no diff: the named files that exist with content are what the agent
/// left behind.
async fn existing_files(folder: &Path, expected: &[String]) -> Vec<String> {
    let mut found = Vec::new();
    for rel in expected.iter().filter(|r| is_safe_relative_path(r)) {
        if tokio::fs::metadata(folder.join(rel))
            .await
            .is_ok_and(|m| m.is_file() && m.len() > 0)
        {
            found.push(rel.clone());
        }
    }
    found
}

/// Runs `command` through the shell inside `folder`, stdin closed, stderr merged into stdout,
/// in its own process tree that is ended after `timeout`.
async fn run_check_command(
    folder: &Path,
    command: &str,
    timeout: Duration,
) -> CheckCommandEvidence {
    let failed = |why: String| CheckCommandEvidence {
        command: command.to_owned(),
        exit_code: None,
        timed_out: false,
        output_tail: why,
    };
    #[cfg(unix)]
    let mut cmd = {
        let mut c = Command::new("sh");
        c.arg("-c").arg(format!("exec 2>&1\n{command}"));
        c
    };
    #[cfg(windows)]
    let mut cmd = {
        let mut c = Command::new("cmd");
        c.arg("/C").arg(format!("({command}) 2>&1"));
        c
    };
    cmd.current_dir(folder)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    configure_process_group(&mut cmd);
    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(err) => return failed(format!("The check command could not start: {err}")),
    };
    let mut guard = match ProcessTreeGuard::attach(&child) {
        Ok(guard) => guard,
        Err(err) => return failed(format!("The check command could not be guarded: {err}")),
    };
    let reader: Option<JoinHandle<Vec<u8>>> =
        child.stdout.take().map(|out| tokio::spawn(tail(out)));
    let (exit_code, timed_out) = match tokio::time::timeout(timeout, child.wait()).await {
        Ok(Ok(status)) => (status.code(), false),
        Ok(Err(_)) => (None, false),
        Err(_) => (None, true),
    };
    terminate_process_tree(&mut child, &mut guard, DEFAULT_GRACE_PERIOD_MS).await;
    let bytes = match reader {
        Some(mut task) => match tokio::time::timeout(DRAIN_TIMEOUT, &mut task).await {
            Ok(res) => res.unwrap_or_default(),
            Err(_) => {
                task.abort();
                Vec::new()
            }
        },
        None => Vec::new(),
    };
    CheckCommandEvidence {
        command: command.to_owned(),
        exit_code,
        timed_out,
        output_tail: String::from_utf8_lossy(&bytes).into_owned(),
    }
}

/// Reads `reader` to its end, keeping only the last [`OUTPUT_TAIL_BYTES`].
async fn tail<R: AsyncRead + Unpin>(mut reader: R) -> Vec<u8> {
    let (mut out, mut buf) = (Vec::new(), [0_u8; 4096]);
    while let Ok(n) = reader.read(&mut buf).await {
        let Some(chunk) = buf.get(..n).filter(|c| !c.is_empty()) else {
            break;
        };
        out.extend_from_slice(chunk);
        let excess = out.len().saturating_sub(OUTPUT_TAIL_BYTES);
        out.drain(..excess);
    }
    out
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use flow_contracts::OutputKind;
    use tokio::process::Command;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    async fn git(dir: &Path, args: &[&str]) -> Result<String, Box<dyn std::error::Error>> {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .stdin(Stdio::null())
            .env("GIT_TERMINAL_PROMPT", "0")
            .output()
            .await?;
        if !out.status.success() {
            return Err(format!("git {args:?}: {}", String::from_utf8_lossy(&out.stderr)).into());
        }
        Ok(String::from_utf8(out.stdout)?.trim().to_owned())
    }

    #[tokio::test]
    async fn probe_feeds_git_facts_and_check_command_to_the_code_check() -> TestResult {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path();
        for args in [
            &["init", "-b", "main"][..],
            &["config", "user.name", "T"],
            &["config", "user.email", "t@local"],
            &["config", "commit.gpgsign", "false"],
        ] {
            git(dir, args).await?;
        }
        std::fs::create_dir_all(dir.join("src"))?;
        std::fs::write(dir.join("src/a.rs"), "0")?;
        git(dir, &["add", "-A"]).await?;
        git(dir, &["commit", "--no-verify", "-m", "start"]).await?;
        let start = GitWorktreeDriver::head_rev(dir).await?;
        std::fs::write(dir.join("src/a.rs"), "1")?;
        std::fs::write(dir.join("notes.md"), "x")?;
        git(dir, &["add", "-A"]).await?;
        git(dir, &["commit", "--no-verify", "-m", "work"]).await?;

        let contract = OutputContract::Code {
            check_command: None,
        };
        let one = NonZeroU32::MIN;
        // (check command, owned paths, dirty file, passes, finding that must appear)
        type Case<'a> = (Option<&'a str>, Option<Vec<String>>, bool, bool, &'a str);
        let cases: [Case; 5] = [
            (Some("echo ok"), None, false, true, ""),
            (
                Some("echo broken; exit 3"),
                None,
                false,
                false,
                "exited with 3.\nbroken",
            ),
            (Some("sleep 5"), None, false, false, "timed out"),
            (
                None,
                Some(vec!["src".into()]),
                false,
                false,
                "outside the paths",
            ),
            (None, None, true, false, "Uncommitted"),
        ];
        for (cmd, owned, dirty, passes, finding) in cases {
            if dirty {
                std::fs::write(dir.join("stray.txt"), "y")?;
            }
            let req = OutputProbeRequest {
                folder: dir,
                start_ref: Some(&start),
                expected_files: &[],
                owned_paths: owned,
                check_command: cmd,
                check_timeout: Duration::from_millis(300),
            };
            let record = OutputProbeAdapter::check(&contract, None, &req, one).await?;
            assert_eq!(record.expected_kind, OutputKind::Code);
            assert_eq!(record.passed, passes, "{cmd:?}: {:?}", record.errors);
            assert!(
                record.errors.iter().any(|e| e.message.contains(finding)) || passes,
                "{cmd:?}: {:?}",
                record.errors
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn probe_without_git_lists_expected_files_that_exist() -> TestResult {
        let tmp = tempfile::tempdir()?;
        std::fs::write(tmp.path().join("spec.md"), "text")?;
        std::fs::write(tmp.path().join("empty.md"), "")?;
        let expected = ["spec.md", "empty.md", "missing.md", "../escape.md"].map(String::from);
        let evidence = OutputProbeAdapter::collect(&OutputProbeRequest {
            folder: tmp.path(),
            start_ref: None,
            expected_files: &expected,
            owned_paths: None,
            check_command: None,
            check_timeout: Duration::from_secs(1),
        })
        .await?;
        assert_eq!(evidence.changed_files, vec!["spec.md".to_owned()]);
        assert_eq!(evidence.git, None);
        Ok(())
    }
}
