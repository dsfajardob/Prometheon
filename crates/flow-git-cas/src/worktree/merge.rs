//! Identity-scoped Git commits, hidden-ref checkpoints, snapshot merges, and branch refs.

use std::path::Path;

use flow_contracts::{AssetKind, ContractError, ContractResult, GitSnapshot, WorktreeMergeOutcome};
use tokio::process::Command;
use tracing::debug;

use crate::{
    git_cmd::{
        apply_envs, base_command, run_git_checked as run_git, run_git_probe_env,
        run_git_stdout_trimmed,
    },
    identity::IdentityEnv,
    repo_inspect::list_active_hooks,
};

use super::{
    GitWorktreeDriver,
    checkout::{check_submodules_clean, ensure_ignored_unstaged},
    refs::{
        checkpoint_message, checkpoint_ref, combine_diff_output, parse_producer_node_from_ref,
        resolve_base_ref, resolve_git_workspace, validate_hidden_ref,
    },
};

/// A git command in `top` with the configuration `env` names and no identity from the
/// daemon's environment; the fallback identity where that configuration has none.
async fn git_cmd_with_identity(top: &Path, env: &IdentityEnv) -> Command {
    let envs = env.vars();
    let mut cmd = base_command(top);
    apply_envs(&mut cmd, &envs);
    // IDENTITY-FALLBACK: a snapshot or merge in a repository without an identity is made as
    // "Prometheon <prometheon@local>"; whether to keep that is a separate product decision.
    if run_git_probe_env(top, &["config", "--get", "user.name"], &envs)
        .await
        .is_none()
    {
        cmd.args(["-c", "user.name=Prometheon"]);
    }
    if run_git_probe_env(top, &["config", "--get", "user.email"], &envs)
        .await
        .is_none()
    {
        cmd.args(["-c", "user.email=prometheon@local"]);
    }
    cmd
}

async fn classify_commit_or_merge_err(
    top: &Path,
    stderr: &str,
    stdout: &str,
    hooks_enabled: bool,
    signing: bool,
) -> Option<ContractError> {
    let combined = match (stderr.trim(), stdout.trim()) {
        ("", s) | (s, "") => s.to_owned(),
        (e, o) => format!("{e}\n{o}"),
    };
    let low = combined.to_ascii_lowercase();
    let sign_err = [
        "gpg failed to sign",
        "failed to write commit object",
        "signing failed",
        "signingkey",
        "pinentry",
        "ssh-keygen",
        "secret key",
    ]
    .iter()
    .any(|n| low.contains(n));
    if signing && (sign_err || !hooks_enabled) {
        return Some(ContractError::GitSigningBlocked { reason: combined });
    }
    if hooks_enabled {
        let active = list_active_hooks(top).await;
        let hook = ["commit-msg", "prepare-commit-msg", "pre-commit"]
            .into_iter()
            .find(|n| combined.contains(n))
            .or_else(|| {
                ["pre-commit", "prepare-commit-msg", "commit-msg"]
                    .into_iter()
                    .find(|n| active.iter().any(|h| h == n))
            });
        if let Some(h) = hook {
            return Some(ContractError::GitHookRejected {
                hook: h.to_owned(),
                output: combined,
            });
        }
    }
    None
}

async fn commit_with_options(
    top: &Path,
    msg: &str,
    hooks_enabled: bool,
    env: &IdentityEnv,
) -> ContractResult<()> {
    let gpgsign = ["config", "--bool", "--get", "commit.gpgsign"];
    let signing = run_git_probe_env(top, &gpgsign, &env.vars())
        .await
        .as_deref()
        == Some("true");
    let mut cmd = git_cmd_with_identity(top, env).await;
    cmd.arg("commit");
    if !hooks_enabled {
        cmd.arg("--no-verify");
    }
    cmd.args(["--allow-empty", "-m", msg]);
    let out = cmd.output().await.map_err(|e| {
        ContractError::Git(format!(
            "failed to spawn git commit in '{}': {e}",
            top.display()
        ))
    })?;
    if out.status.success() {
        return Ok(());
    }
    let (se, so) = (
        String::from_utf8_lossy(&out.stderr),
        String::from_utf8_lossy(&out.stdout),
    );
    if let Some(err) = classify_commit_or_merge_err(top, &se, &so, hooks_enabled, signing).await {
        return Err(err);
    }
    Err(ContractError::Git(format!(
        "git commit in '{}' failed (status {:?}): stderr='{}' stdout='{}'",
        top.display(),
        out.status.code(),
        se.trim(),
        so.trim()
    )))
}

impl GitWorktreeDriver {
    /// The diff of HEAD when HEAD is the same node's submit checkpoint of the same run
    /// (`refs/flows/<run>/<node>/submit_<n>` next to the asked `.../iter_<n>`); `None` otherwise.
    async fn submit_diff(
        &self,
        toplevel: &Path,
        hidden_ref: &str,
    ) -> ContractResult<Option<flow_contracts::AssetHandle>> {
        let Some((node_prefix, _)) = hidden_ref.rsplit_once('/') else {
            return Ok(None);
        };
        let Ok(message) = run_git_stdout_trimmed(toplevel, ["log", "-1", "--format=%B"]).await
        else {
            return Ok(None);
        };
        let submit = format!("{node_prefix}/submit_");
        if !checkpoint_ref(&message).is_some_and(|r| r.starts_with(&submit)) {
            return Ok(None);
        }
        let (Ok(stat), Ok(patch)) = (
            run_git(toplevel, ["diff", "--stat", "HEAD^", "HEAD"]).await,
            run_git(toplevel, ["diff", "HEAD^", "HEAD"]).await,
        ) else {
            return Ok(None);
        };
        let Some(combined) = combine_diff_output(&stat, &patch) else {
            return Ok(None);
        };
        let producer = parse_producer_node_from_ref(hidden_ref);
        let handle = self
            .asset_store
            .put_bytes(
                &combined,
                "diff.patch",
                AssetKind::Text,
                "text/x-diff",
                &producer,
            )
            .await?;
        Ok(Some(handle))
    }

    pub(super) async fn checkpoint_impl(
        &self,
        worktree: &Path,
        hidden_ref: &str,
    ) -> ContractResult<GitSnapshot> {
        validate_hidden_ref(hidden_ref)?;
        let git_info = resolve_git_workspace(worktree).await?;
        let toplevel = &git_info.toplevel;
        let opts_key = Self::opts_key(toplevel).await;
        let options = self
            .worktree_options
            .lock()
            .await
            .get(&opts_key)
            .cloned()
            .unwrap_or_default();

        if !options.allow_submodule_commits {
            check_submodules_clean(toplevel).await?;
        }

        run_git(toplevel, ["add", "-A"]).await?;
        ensure_ignored_unstaged(toplevel, &options.ignored_files_to_copy).await?;

        let stat_out = run_git(toplevel, ["diff", "--cached", "--stat"]).await?;
        let patch_out = run_git(toplevel, ["diff", "--cached"]).await?;

        let diff_asset = if let Some(combined) = combine_diff_output(&stat_out, &patch_out) {
            let producer = parse_producer_node_from_ref(hidden_ref);
            let handle = self
                .asset_store
                .put_bytes(
                    &combined,
                    "diff.patch",
                    AssetKind::Text,
                    "text/x-diff",
                    &producer,
                )
                .await?;
            Some(handle)
        } else {
            None
        };
        // A shell-less agent's work was already committed by its own submit checkpoint, so this
        // one stages nothing: the node keeps that commit's diff, so the Inspector still shows it.
        let diff_asset = match diff_asset {
            Some(handle) => Some(handle),
            None => self.submit_diff(toplevel, hidden_ref).await?,
        };

        // Nothing staged: no commit is made, so no empty one reaches the user's history on
        // delivery; the ref names the commit the worktree stands at (its node's own commit, a
        // submit checkpoint or where it started). A worktree with no commit yet still gets one.
        // Read from the index itself, not from diff output, which a config such as
        // `diff.ignoreSubmodules` can leave blank for a staged change.
        let born = run_git_stdout_trimmed(toplevel, ["rev-parse", "--verify", "HEAD"]).await;
        let staged = match &born {
            Ok(_) => {
                let index = run_git_stdout_trimmed(toplevel, ["write-tree"]).await?;
                let head = run_git_stdout_trimmed(toplevel, ["rev-parse", "HEAD^{tree}"]).await?;
                index != head
            }
            Err(_) => true,
        };
        if staged || born.is_err() {
            let commit_msg = checkpoint_message(hidden_ref);
            let env = &self.identity_env;
            commit_with_options(toplevel, &commit_msg, options.hooks_enabled, env).await?;
        }

        let commit_sha = run_git_stdout_trimmed(toplevel, ["rev-parse", "HEAD"]).await?;

        {
            let repo_lock = self.repo_lock(&git_info.common_dir).await;
            let _guard = repo_lock.lock().await;
            run_git(
                toplevel,
                ["update-ref", "--no-deref", hidden_ref, &commit_sha],
            )
            .await?;
        }

        debug!(
            repo_root = %toplevel.display(),
            worktree = %worktree.display(),
            hidden_ref,
            commit_sha,
            has_diff = diff_asset.is_some(),
            "checkpointed detached worktree snapshot"
        );

        Ok(GitSnapshot {
            repo_root: git_info.toplevel,
            commit_sha,
            hidden_ref: hidden_ref.to_owned(),
            diff_asset,
            folder_heads: None,
        })
    }

    pub(super) async fn merge_snapshot_impl(
        &self,
        worktree: &Path,
        other: &GitSnapshot,
    ) -> ContractResult<WorktreeMergeOutcome> {
        let git_info = resolve_git_workspace(worktree).await?;
        let opts_key = Self::opts_key(&git_info.toplevel).await;
        let options = self
            .worktree_options
            .lock()
            .await
            .get(&opts_key)
            .cloned()
            .unwrap_or_default();
        let raw_rev = if other.commit_sha.trim().is_empty() {
            other.hidden_ref.as_str()
        } else {
            other.commit_sha.as_str()
        };
        if raw_rev.trim().is_empty() {
            return Err(ContractError::InvalidInput(
                "cannot merge empty GitSnapshot revision".to_owned(),
            ));
        }
        let rev = resolve_base_ref(raw_rev)?;
        let requires_signing = run_git_probe_env(
            &git_info.toplevel,
            &["config", "--bool", "--get", "commit.gpgsign"],
            &self.identity_env.vars(),
        )
        .await
        .as_deref()
            == Some("true");

        let mut cmd = git_cmd_with_identity(&git_info.toplevel, &self.identity_env).await;
        cmd.args(["merge", "--no-edit"]);
        if !options.hooks_enabled {
            cmd.arg("--no-verify");
        }
        cmd.arg(rev).env("GIT_EDITOR", "true");

        let output = cmd.output().await.map_err(|err| {
            ContractError::Git(format!(
                "failed to spawn git merge in '{}': {err}",
                git_info.toplevel.display()
            ))
        })?;

        if output.status.success() {
            if !git_info.prefix.as_os_str().is_empty() {
                tokio::fs::create_dir_all(git_info.toplevel.join(&git_info.prefix)).await?;
            }
            return Ok(WorktreeMergeOutcome::Clean);
        }

        let unmerged = run_git_stdout_trimmed(&git_info.toplevel, ["ls-files", "-u"])
            .await
            .unwrap_or_default();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        let is_conflict = !unmerged.is_empty()
            || stdout.contains("CONFLICT")
            || stderr.contains("Automatic merge failed");
        let _ = run_git(&git_info.toplevel, ["merge", "--abort"]).await;
        if is_conflict {
            return Ok(WorktreeMergeOutcome::Conflict);
        }
        if let Some(err) = classify_commit_or_merge_err(
            &git_info.toplevel,
            &stderr,
            &stdout,
            options.hooks_enabled,
            requires_signing,
        )
        .await
        {
            return Err(err);
        }

        Err(ContractError::Git(format!(
            "git merge {rev} in '{}' failed (status {:?}): stderr='{}' stdout='{}'",
            git_info.toplevel.display(),
            output.status.code(),
            stderr.trim(),
            stdout.trim()
        )))
    }

    pub(super) async fn publish_branch_impl(
        &self,
        workspace_root: &Path,
        branch_name: &str,
        commit_sha: &str,
    ) -> ContractResult<()> {
        let (full_ref, rev, git_info) =
            Self::resolve_branch_target(workspace_root, branch_name, commit_sha).await?;
        let repo_lock = self.repo_lock(&git_info.common_dir).await;
        let _guard = repo_lock.lock().await;
        run_git(
            &git_info.toplevel,
            [
                "update-ref",
                "--no-deref",
                full_ref.as_str(),
                rev.as_str(),
                "",
            ],
        )
        .await
        .map_err(|err| {
            ContractError::Git(format!("failed to publish branch '{branch_name}': {err}"))
        })?;
        Ok(())
    }

    pub(super) async fn delete_branch_impl(
        &self,
        workspace_root: &Path,
        branch_name: &str,
        expected_commit_sha: &str,
    ) -> ContractResult<()> {
        let (full_ref, rev, git_info) =
            Self::resolve_branch_target(workspace_root, branch_name, expected_commit_sha).await?;
        let repo_lock = self.repo_lock(&git_info.common_dir).await;
        let _guard = repo_lock.lock().await;
        run_git(
            &git_info.toplevel,
            [
                "update-ref",
                "--no-deref",
                "-d",
                full_ref.as_str(),
                rev.as_str(),
            ],
        )
        .await?;
        Ok(())
    }
}
