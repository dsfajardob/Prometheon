//! Gathers the facts an output check needs (files, Git state, the linked folder's check
//! command) and hands them to the pure checks in `flow_engine::output_checks`. No pass or fail
//! decision is made here.

use std::{num::NonZeroU32, path::Path, process::Stdio, time::Duration};

use crate::trial_runs::classify_file;
use flow_contracts::{
    AssetHandle, AssetOutputEvidence, Blake3Hash, CheckCommandEvidence, ContractResult,
    GitEvidence, NodeId, OutputContract, OutputEvidence, OutputValidationRecord, SubmittedOutput,
    is_safe_relative_path,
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
    /// The node whose output is checked (the producer of the files found).
    pub node_id: &'a NodeId,
    /// The commit the agent started from; `None` when the folder is not a Git checkout.
    pub start_ref: Option<&'a str>,
    /// Files the contract names (a text contract's `expected_files`).
    pub expected_files: &'a [String],
    /// The node's owned paths, when it has any.
    pub owned_paths: Option<Vec<String>>,
    /// The linked folder's `check_command`.
    pub check_command: Option<&'a str>,
    /// The only variables of the daemon's environment the check command inherits, by name: what
    /// the run environment filter passed for checks.
    pub check_env: &'a [String],
    pub check_timeout: Duration,
    /// What the look under an asset worker's output paths found (`asset_collector::look`).
    pub asset_output: Option<AssetOutputEvidence>,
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
        let mut evidence = Self::collect(req).await?;
        if let Some(SubmittedOutput::Asset { paths, .. }) = submitted {
            for handle in file_handles(req.folder, paths, req.node_id).await {
                if !evidence
                    .assets
                    .iter()
                    .any(|a| a.filename == handle.filename)
                {
                    evidence.assets.push(handle);
                }
            }
        }
        Ok(validate_submission(contract, submitted, evidence, attempt))
    }

    /// Gathers changed files, the expected files (size and type), Git state and the check
    /// command's result as plain data.
    ///
    /// # Errors
    /// Fails when Git cannot be read in a folder that has a `start_ref`.
    pub async fn collect(req: &OutputProbeRequest<'_>) -> ContractResult<OutputEvidence> {
        let assets = file_handles(req.folder, req.expected_files, req.node_id).await;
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
            None => (assets.iter().map(|a| a.filename.clone()).collect(), None),
        };
        let check_command = match req.check_command.map(str::trim) {
            Some(cmd) if !cmd.is_empty() => {
                let env = req.check_env;
                Some(run_check_command(req.folder, cmd, env, req.check_timeout).await)
            }
            Some(_) | None => None,
        };
        Ok(OutputEvidence {
            changed_files,
            check_command,
            assets,
            card_drafts: Vec::new(),
            git,
            owned_paths: req.owned_paths.clone(),
            owner_routes: None,
            asset_output: req.asset_output.clone(),
        })
    }
}

/// Describes each of `paths` that is a regular file inside `folder` (size, type, hash); a path
/// that escapes `folder`, through `..` or a symlink, is left out. Whether a file is acceptable
/// (empty, wrong type) is for the pure check to judge.
async fn file_handles(folder: &Path, paths: &[String], producer: &NodeId) -> Vec<AssetHandle> {
    let Ok(root) = tokio::fs::canonicalize(folder).await else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for rel in paths
        .iter()
        .map(|p| p.trim())
        .filter(|r| is_safe_relative_path(r))
    {
        let full = folder.join(rel);
        let Ok(meta) = tokio::fs::symlink_metadata(&full).await else {
            continue;
        };
        let inside = tokio::fs::canonicalize(&full)
            .await
            .is_ok_and(|real| real.starts_with(&root));
        if !meta.file_type().is_file() || !inside {
            continue;
        }
        let Some(hash) = hash_file(&full).await else {
            continue;
        };
        let (kind, mime) = classify_file(&full);
        out.push(AssetHandle {
            hash,
            kind,
            mime: mime.to_owned(),
            size_bytes: meta.len(),
            filename: rel.to_owned(),
            producer_node: producer.clone(),
        });
    }
    out
}

/// BLAKE3 of the file's bytes, read without copying the file anywhere.
async fn hash_file(path: &Path) -> Option<Blake3Hash> {
    let mut file = tokio::fs::File::open(path).await.ok()?;
    let (mut hasher, mut buf) = (blake3::Hasher::new(), vec![0_u8; 64 * 1024]);
    loop {
        let n = file.read(&mut buf).await.ok()?;
        if n == 0 {
            break;
        }
        hasher.update(buf.get(..n)?);
    }
    Some(Blake3Hash(hasher.finalize().to_hex().to_string()))
}

/// Runs `command` through the shell inside `folder`, stdin closed, stderr merged into stdout,
/// in its own process tree that is ended after `timeout`. Of the daemon's environment it gets
/// only the variables named in `env`.
async fn run_check_command(
    folder: &Path,
    command: &str,
    env: &[String],
    timeout: Duration,
) -> CheckCommandEvidence {
    run_check_command_captured(folder, command, env, timeout, 0)
        .await
        .0
}

/// Runs `command` like [`run_check_command`], also returning up to `max_capture_bytes` of
/// combined output alongside the trailing [`OUTPUT_TAIL_BYTES`] in [`CheckCommandEvidence`].
pub(crate) async fn run_check_command_captured(
    folder: &Path,
    command: &str,
    env: &[String],
    timeout: Duration,
    max_capture_bytes: usize,
) -> (CheckCommandEvidence, Vec<u8>) {
    let failed = |why: String| {
        let raw = why.as_bytes().to_vec();
        let ev = CheckCommandEvidence {
            command: command.to_owned(),
            exit_code: None,
            timed_out: false,
            output_tail: why,
        };
        (ev, raw)
    };
    #[cfg(unix)]
    let mut cmd = {
        let mut c = Command::new("sh");
        c.arg("-c").arg(format!("exec 2>&1\n{command}"));
        c
    };
    // `raw_arg`: `arg` would escape inner quotes as `\"`, which cmd does not understand.
    // With `/S`, cmd strips exactly the outer pair of quotes.
    #[cfg(windows)]
    let mut cmd = {
        let mut c = Command::new("cmd");
        c.arg("/D")
            .arg("/S")
            .arg("/C")
            .raw_arg(format!("\"({command}) 2>&1\""));
        c
    };
    cmd.current_dir(folder)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .env_clear();
    for name in env {
        if let Some(value) = std::env::var_os(name) {
            cmd.env(name, value);
        }
    }
    configure_process_group(&mut cmd);
    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(err) => return failed(format!("The check command could not start: {err}")),
    };
    let mut guard = match ProcessTreeGuard::attach(&child) {
        Ok(guard) => guard,
        Err(err) => return failed(format!("The check command could not be guarded: {err}")),
    };
    let reader: Option<JoinHandle<(Vec<u8>, Vec<u8>)>> = child
        .stdout
        .take()
        .map(|out| tokio::spawn(tail(out, max_capture_bytes)));
    let (exit_code, timed_out) = match tokio::time::timeout(timeout, child.wait()).await {
        Ok(Ok(status)) => (status.code(), false),
        Ok(Err(_)) => (None, false),
        Err(_) => (None, true),
    };
    terminate_process_tree(&mut child, &mut guard, DEFAULT_GRACE_PERIOD_MS).await;
    let (captured, bytes) = match reader {
        Some(mut task) => {
            if let Ok(res) = tokio::time::timeout(DRAIN_TIMEOUT, &mut task).await {
                res.unwrap_or_default()
            } else {
                task.abort();
                (Vec::new(), Vec::new())
            }
        }
        None => (Vec::new(), Vec::new()),
    };
    let ev = CheckCommandEvidence {
        command: command.to_owned(),
        exit_code,
        timed_out,
        output_tail: String::from_utf8_lossy(&bytes).into_owned(),
    };
    (ev, captured)
}

/// Reads `reader` to its end, capturing up to `max_capture_bytes` from the start and keeping only
/// the last [`OUTPUT_TAIL_BYTES`].
async fn tail<R: AsyncRead + Unpin>(mut reader: R, max_capture_bytes: usize) -> (Vec<u8>, Vec<u8>) {
    let (mut captured, mut out, mut buf) = (Vec::new(), Vec::new(), [0_u8; 4096]);
    while let Ok(n) = reader.read(&mut buf).await {
        let Some(chunk) = buf.get(..n).filter(|c| !c.is_empty()) else {
            break;
        };
        if captured.len() < max_capture_bytes {
            let take = (max_capture_bytes - captured.len()).min(chunk.len());
            if let Some(part) = chunk.get(..take) {
                captured.extend_from_slice(part);
            }
        }
        out.extend_from_slice(chunk);
        let excess = out.len().saturating_sub(OUTPUT_TAIL_BYTES);
        out.drain(..excess);
    }
    (captured, out)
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
        let path = ["PATH".to_owned()];
        for (cmd, owned, dirty, passes, finding) in cases {
            if dirty {
                std::fs::write(dir.join("stray.txt"), "y")?;
            }
            let req = OutputProbeRequest {
                folder: dir,
                node_id: &NodeId::from("coder"),
                start_ref: Some(&start),
                expected_files: &[],
                owned_paths: owned,
                check_command: cmd,
                check_env: &path,
                check_timeout: Duration::from_millis(300),
                asset_output: None,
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

    fn plain_req<'a>(
        folder: &'a Path,
        node: &'a NodeId,
        files: &'a [String],
    ) -> OutputProbeRequest<'a> {
        OutputProbeRequest {
            folder,
            node_id: node,
            start_ref: None,
            expected_files: files,
            owned_paths: None,
            check_command: None,
            check_env: &[],
            check_timeout: Duration::from_secs(1),
            asset_output: None,
        }
    }

    #[tokio::test]
    async fn probe_sizes_expected_files_so_a_text_contract_can_pass() -> TestResult {
        let tmp = tempfile::tempdir()?;
        let outside = tempfile::tempdir()?;
        std::fs::write(tmp.path().join("spec.md"), "text")?;
        std::fs::write(tmp.path().join("empty.md"), "")?;
        std::fs::write(outside.path().join("secret.md"), "x")?;
        std::os::unix::fs::symlink(outside.path().join("secret.md"), tmp.path().join("link.md"))?;
        let node = NodeId::from("writer");
        let text = |files: &[&str]| OutputContract::Text {
            expected_files: files.iter().map(|f| (*f).to_owned()).collect(),
        };
        let one = NonZeroU32::MIN;
        // (expected files, passes, finding that must appear)
        let cases: [(&[&str], bool, &str); 4] = [
            (&["spec.md"], true, ""),
            (&["empty.md"], false, "is empty"),
            (&["link.md"], false, "missing"),
            (&["../escape.md"], false, "missing"),
        ];
        for (files, passes, finding) in cases {
            let contract = text(files);
            let OutputContract::Text { expected_files } = &contract else {
                return Err("text contract".into());
            };
            let req = plain_req(tmp.path(), &node, expected_files);
            let record = OutputProbeAdapter::check(&contract, None, &req, one).await?;
            assert_eq!(record.passed, passes, "{files:?}: {:?}", record.errors);
            assert!(passes || record.errors.iter().any(|e| e.message.contains(finding)));
        }
        let all = ["spec.md", "empty.md", "link.md"].map(String::from);
        let evidence = OutputProbeAdapter::collect(&plain_req(tmp.path(), &node, &all)).await?;
        assert_eq!(evidence.changed_files, vec!["spec.md", "empty.md"]);
        assert_eq!(evidence.assets.first().map(|a| a.size_bytes), Some(4));
        assert_eq!(evidence.git, None);
        Ok(())
    }

    #[tokio::test]
    async fn probe_describes_submitted_asset_files() -> TestResult {
        let tmp = tempfile::tempdir()?;
        std::fs::write(tmp.path().join("hero.png"), [0x89, b'P', b'N', b'G'])?;
        let node = NodeId::from("artist");
        let contract = OutputContract::Asset {
            accepted_mimes: vec!["image/*".into()],
        };
        let req = plain_req(tmp.path(), &node, &[]);
        let one = NonZeroU32::MIN;
        let submit = |paths: &[&str]| SubmittedOutput::Asset {
            paths: paths.iter().map(|p| (*p).to_owned()).collect(),
            descriptions: None,
        };
        let ok =
            OutputProbeAdapter::check(&contract, Some(&submit(&["hero.png"])), &req, one).await?;
        assert!(ok.passed, "{:?}", ok.errors);
        let missing = OutputProbeAdapter::check(
            &contract,
            Some(&submit(&["hero.png", "gone.png"])),
            &req,
            one,
        )
        .await?;
        assert!(!missing.passed);
        assert_eq!(
            missing.errors.first().and_then(|e| e.path.as_deref()),
            Some("gone.png")
        );
        Ok(())
    }
}
