//! Worktree checkout acquisition, ignored-file copying, inspection, reset, and lease release.

use std::{
    collections::BTreeMap,
    ffi::OsString,
    path::{Path, PathBuf},
    process::Stdio,
    sync::atomic::Ordering,
};

use flow_contracts::{
    ContractError, ContractResult, GitSnapshot, NodeId, RunId, WorktreeOptions,
    is_safe_relative_path,
};
use tokio::process::Command;
use tracing::{debug, warn};

use crate::{
    git_cmd::{
        GIT_PROBE_TIMEOUT, base_command, run_git_bytes, run_git_checked as run_git, run_git_probe,
        run_git_stdout_trimmed,
    },
    leases::{
        WorktreeLease, delete_lease, delete_lease_by_id, get_lease, lease_id_for, list_all_leases,
        list_expired_leases, now_unix_ms, upsert_lease,
    },
    repo_inspect::{repo_uses_lfs, submodule_paths},
};

use super::{
    GitWorktreeDriver,
    refs::{
        EXCLUDE_TMP_SEQ, GitWorkspaceInfo, ensure_git_exclude_lines, ensure_workspace_git_exclude,
        is_valid_worktree_for_common_dir, join_worktree_prefix, plain_rev, relative_to_prefix,
        resolve_base_ref, resolve_git_workspace, validate_branch_ref, validate_hidden_ref,
    },
};

impl GitWorktreeDriver {
    pub(super) async fn force_remove_worktree_locked(
        repo_root: Option<&Path>,
        worktree_path: &Path,
        remove_empty_parent: bool,
    ) {
        if let Some(root) = repo_root
            && tokio::fs::try_exists(root).await.unwrap_or(false)
        {
            let args: [OsString; 4] = [
                OsString::from("worktree"),
                OsString::from("remove"),
                OsString::from("--force"),
                worktree_path.as_os_str().to_os_string(),
            ];
            if let Err(err) = run_git(root, &args).await {
                debug!(
                    repo_root = %root.display(),
                    worktree = %worktree_path.display(),
                    error = %err,
                    "git worktree remove returned non-zero (continuing cleanup)"
                );
            }
        }

        if tokio::fs::try_exists(worktree_path).await.unwrap_or(false)
            && let Err(err) = tokio::fs::remove_dir_all(worktree_path).await
        {
            warn!(
                worktree = %worktree_path.display(),
                error = %err,
                "failed to remove leftover worktree directory"
            );
        }

        if let Some(root) = repo_root
            && tokio::fs::try_exists(root).await.unwrap_or(false)
            && let Err(err) = run_git(root, ["worktree", "prune"]).await
        {
            warn!(
                repo_root = %root.display(),
                error = %err,
                "git worktree prune returned non-zero"
            );
        }

        if remove_empty_parent && let Some(parent) = worktree_path.parent() {
            let _ = tokio::fs::remove_dir(parent).await;
        }
    }
    pub(super) async fn resolve_branch_target(
        workspace_root: &Path,
        branch_name: &str,
        commit_sha: &str,
    ) -> ContractResult<(String, String, GitWorkspaceInfo)> {
        let full_ref = validate_branch_ref(branch_name)?;
        let trimmed_sha = commit_sha.trim();
        if trimmed_sha.is_empty() {
            return Err(ContractError::InvalidInput(
                "branch commit_sha must not be empty".to_owned(),
            ));
        }
        let rev = resolve_base_ref(trimmed_sha)?.to_owned();
        let workspace_path = tokio::fs::canonicalize(workspace_root)
            .await
            .map_err(|err| {
                ContractError::Git(format!(
                    "failed to canonicalize workspace_root '{}': {err}",
                    workspace_root.display()
                ))
            })?;
        let git_info = resolve_git_workspace(&workspace_path).await?;
        Ok((full_ref, rev, git_info))
    }

    pub(super) async fn opts_key(p: &Path) -> PathBuf {
        tokio::fs::canonicalize(p)
            .await
            .unwrap_or_else(|_| p.to_path_buf())
    }

    /// The commit `HEAD` points at in `worktree`.
    ///
    /// # Errors
    /// Fails when `worktree` is not a Git checkout or has no commit.
    pub async fn head_rev(worktree: &Path) -> ContractResult<String> {
        run_git_stdout_trimmed(worktree, ["rev-parse", "--verify", "HEAD^{commit}"]).await
    }

    /// How many commits `HEAD` has that `start_ref` does not.
    ///
    /// # Errors
    /// Fails on an option-like or unknown `start_ref`, or when Git fails.
    pub async fn commits_since(worktree: &Path, start_ref: &str) -> ContractResult<u32> {
        let range = format!("{}..HEAD", plain_rev(start_ref)?);
        let count =
            run_git_stdout_trimmed(worktree, ["rev-list", "--count", range.as_str()]).await?;
        count
            .parse()
            .map_err(|err| ContractError::Git(format!("bad rev-list count '{count}': {err}")))
    }

    /// `true` when at least one commit was made on top of `start_ref`.
    ///
    /// # Errors
    /// See [`Self::commits_since`].
    pub async fn has_new_commit_since(worktree: &Path, start_ref: &str) -> ContractResult<bool> {
        Ok(Self::commits_since(worktree, start_ref).await? > 0)
    }

    /// `true` when no tracked change and no untracked, non-ignored file is left in `worktree`.
    ///
    /// # Errors
    /// Fails when `worktree` is not a Git checkout.
    pub async fn is_clean_worktree(worktree: &Path) -> ContractResult<bool> {
        let stdout = run_git(worktree, ["status", "--porcelain", "--untracked-files=all"]).await?;
        Ok(stdout.iter().all(u8::is_ascii_whitespace))
    }

    /// Paths that differ from `start_ref` anywhere in the repository (committed, staged or
    /// unstaged changes, plus untracked files that are not ignored), sorted and relative to
    /// `worktree`: when it is a subfolder of the repository, a file outside it reads `../...`.
    ///
    /// # Errors
    /// Fails on an option-like or unknown `start_ref`, or when Git fails.
    pub async fn changed_files_since(
        worktree: &Path,
        start_ref: &str,
    ) -> ContractResult<Vec<String>> {
        let rev = plain_rev(start_ref)?;
        let prefix = run_git_stdout_trimmed(worktree, ["rev-parse", "--show-prefix"]).await?;
        let diff = run_git(
            worktree,
            [
                "diff",
                "--name-only",
                "--no-relative",
                "--no-renames",
                "-z",
                rev,
                "--",
            ],
        )
        .await?;
        let untracked = run_git(
            worktree,
            [
                "ls-files",
                "--others",
                "--exclude-standard",
                "--full-name",
                "-z",
                "--",
                ":/",
            ],
        )
        .await?;
        let mut files: Vec<String> = diff
            .split(|b| *b == 0)
            .chain(untracked.split(|b| *b == 0))
            .filter(|p| !p.is_empty())
            .map(|p| relative_to_prefix(&String::from_utf8_lossy(p), &prefix))
            .collect();
        files.sort();
        files.dedup();
        Ok(files)
    }

    /// The binary patch from `start_ref` to the whole repository as it is now: its commits,
    /// staged and unstaged edits and untracked files that are not ignored. A throwaway index
    /// leaves the real one untouched, so reading the patch changes nothing in the folder.
    /// `None` when nothing changed.
    ///
    /// # Errors
    /// Fails on an option-like or unknown `start_ref`, or when Git fails.
    pub async fn patch_since(worktree: &Path, start_ref: &str) -> ContractResult<Option<Vec<u8>>> {
        let rev = plain_rev(start_ref)?;
        let git_dir = run_git_stdout_trimmed(worktree, ["rev-parse", "--absolute-git-dir"]).await?;
        let seq = EXCLUDE_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let index = Path::new(&git_dir).join(format!(
            "prometheon-patch-{}-{seq}.index",
            std::process::id()
        ));
        let steps = [
            vec!["read-tree", rev],
            vec!["add", "-A", "--", ":/"],
            vec!["diff", "--cached", "--binary", "--no-color", rev],
        ];
        let mut patch = Vec::new();
        for args in steps {
            let mut cmd = base_command(worktree);
            cmd.args(&args).env("GIT_INDEX_FILE", &index);
            let err = match cmd.output().await {
                Ok(out) if out.status.success() => {
                    patch = out.stdout;
                    None
                }
                Ok(out) => Some(String::from_utf8_lossy(&out.stderr).trim().to_owned()),
                Err(err) => Some(err.to_string()),
            };
            if let Some(err) = err {
                let _ = tokio::fs::remove_file(&index).await;
                return Err(ContractError::Git(format!(
                    "git {} failed: {err}",
                    args.join(" ")
                )));
            }
        }
        let _ = tokio::fs::remove_file(&index).await;
        Ok((!patch.iter().all(u8::is_ascii_whitespace)).then_some(patch))
    }

    /// The binary patch from commit `from` to commit `to` in the repository `repo`, byte for
    /// byte as Git writes it (never decoded or trimmed, so a CRLF line, a blank context line at
    /// its end or a file that is not UTF-8 apply as they were). `None` when they hold the same
    /// files. Nothing in the repository changes.
    ///
    /// # Errors
    /// Fails on an option-like or unknown revision, or when Git fails.
    pub async fn patch_between(
        repo: &Path,
        from: &str,
        to: &str,
    ) -> ContractResult<Option<Vec<u8>>> {
        let (from, to) = (plain_rev(from)?, plain_rev(to)?);
        let args = [
            "diff",
            "--binary",
            "--full-index",
            "--no-color",
            "--no-ext-diff",
            "--no-renames",
            "--no-textconv",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            from,
            to,
            "--",
        ];
        let patch = run_git(repo, args).await?;
        Ok((!patch.iter().all(u8::is_ascii_whitespace)).then_some(patch))
    }

    /// Applies the patch file `patch` at the top of the checkout `dir` is in (never from a
    /// subfolder, where Git would skip every path outside it), whole or not at all.
    ///
    /// # Errors
    /// Fails with Git's own words when the patch does not apply.
    pub async fn apply_patch(dir: &Path, patch: &Path) -> ContractResult<()> {
        let top = run_git_stdout_trimmed(dir, ["rev-parse", "--show-toplevel"]).await?;
        let mut cmd = base_command(Path::new(&top));
        cmd.args(["apply", "--whitespace=nowarn", "--"]).arg(patch);
        let out = cmd.output().await?;
        if out.status.success() {
            return Ok(());
        }
        Err(ContractError::Git(
            String::from_utf8_lossy(&out.stderr).trim().to_owned(),
        ))
    }

    /// Puts an app-managed checkout back at `start_ref`, dropping its commits, edits and
    /// untracked files. Refuses any checkout whose repository lies outside `managed_root`
    /// (`<workspace>/.prometheon/`), so the user's own folder and branches are never reset.
    ///
    /// # Errors
    /// Fails on a folder that is not managed, an option-like `start_ref`, or when Git fails.
    pub async fn reset_managed_to(
        worktree: &Path,
        start_ref: &str,
        managed_root: &Path,
    ) -> ContractResult<()> {
        let rev = plain_rev(start_ref)?;
        let info = resolve_git_workspace(worktree).await?;
        let root = tokio::fs::canonicalize(managed_root).await?;
        let top = tokio::fs::canonicalize(&info.toplevel).await?;
        if top == root || !top.starts_with(&root) {
            return Err(ContractError::InvalidInput(format!(
                "'{}' is not a checkout Prometheon manages",
                worktree.display()
            )));
        }
        run_git(&top, ["reset", "--hard", rev]).await?;
        run_git(&top, ["clean", "-fd"]).await?;
        Ok(())
    }

    pub(super) async fn acquire_worktree_with_options_impl(
        &self,
        run_id: &RunId,
        node_id: &NodeId,
        base: &GitSnapshot,
        dest: &Path,
        exclusive_handoff: bool,
        options: &WorktreeOptions,
    ) -> ContractResult<PathBuf> {
        if base.repo_root.as_os_str().is_empty() || !base.repo_root.is_absolute() {
            return Err(ContractError::InvalidInput(format!(
                "workspace repo_root must be an explicit absolute path: '{}'",
                base.repo_root.display()
            )));
        }
        if dest.as_os_str().is_empty() || !dest.is_absolute() {
            return Err(ContractError::InvalidInput(format!(
                "worktree destination must be an explicit absolute path: '{}'",
                dest.display()
            )));
        }
        let normalized_ignored = normalize_ignored_paths(&options.ignored_files_to_copy)?;
        let workspace_path = tokio::fs::canonicalize(&base.repo_root)
            .await
            .map_err(|err| {
                ContractError::Git(format!(
                    "failed to canonicalize repo_root '{}': {err}",
                    base.repo_root.display()
                ))
            })?;
        let git_info = resolve_git_workspace(&workspace_path).await?;
        let base_ref = resolve_base_ref(&base.commit_sha)?;
        let worktree_path = dest.to_path_buf();
        let toplevel_ignored = prefix_rels(&git_info.prefix, &normalized_ignored);
        let stored_opts = WorktreeOptions {
            ignored_files_to_copy: toplevel_ignored.clone(),
            ..options.clone()
        };

        let repo_lock = self.repo_lock(&git_info.common_dir).await;
        let _guard = repo_lock.lock().await;

        // A checkout kept inside the repository's folder is kept out of its status; another
        // linked folder's run worktree lives in the workspace's folder, never in its own.
        let kept_inside = [&base.repo_root, &workspace_path, &git_info.toplevel];
        if kept_inside.iter().any(|dir| dest.starts_with(dir)) {
            ensure_workspace_git_exclude(&workspace_path).await?;
        }

        let now_ms = now_unix_ms();
        let expires_at_ms = now_ms.saturating_add(self.ttl_ms_i64());

        if exclusive_handoff
            && is_valid_worktree_for_common_dir(&worktree_path, &git_info.common_dir).await
        {
            let existing = get_lease(&self.pool, run_id, node_id).await?;
            let (id, created_at_ms) = match existing {
                Some(prev) => (prev.id, prev.created_at_ms),
                None => (lease_id_for(run_id, node_id), now_ms),
            };
            let refreshed = WorktreeLease {
                id,
                run_id: run_id.clone(),
                node_id: node_id.clone(),
                repo_root: git_info.common_dir.clone(),
                worktree_path: worktree_path.clone(),
                pid: i64::from(std::process::id()),
                created_at_ms,
                expires_at_ms,
            };
            upsert_lease(&self.pool, &refreshed).await?;
            debug!(
                run_id = %run_id,
                node_id = %node_id,
                worktree = %worktree_path.display(),
                "reused existing worktree via exclusive handoff"
            );
            let target_dir = join_worktree_prefix(worktree_path.clone(), &git_info.prefix).await?;
            apply_ignored(
                &workspace_path,
                &worktree_path,
                &target_dir,
                &normalized_ignored,
                &toplevel_ignored,
            )
            .await?;
            let opts_key = Self::opts_key(&worktree_path).await;
            self.worktree_options
                .lock()
                .await
                .insert(opts_key, stored_opts);
            return Ok(target_dir);
        }

        if let Some(parent) = worktree_path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }

        // Persist the lease row BEFORE invoking `git worktree add` for crash safety.
        let lease = WorktreeLease {
            id: lease_id_for(run_id, node_id),
            run_id: run_id.clone(),
            node_id: node_id.clone(),
            repo_root: git_info.common_dir.clone(),
            worktree_path: worktree_path.clone(),
            pid: i64::from(std::process::id()),
            created_at_ms: now_ms,
            expires_at_ms,
        };
        upsert_lease(&self.pool, &lease).await?;

        if tokio::fs::try_exists(&worktree_path).await.unwrap_or(false) {
            Self::force_remove_worktree_locked(Some(&git_info.common_dir), &worktree_path, false)
                .await;
        } else if let Err(err) = run_git(&git_info.common_dir, ["worktree", "prune"]).await {
            debug!(
                common_dir = %git_info.common_dir.display(),
                error = %err,
                "pre-acquire git worktree prune returned non-zero"
            );
        }

        let add_args: [OsString; 7] = [
            OsString::from("-c"),
            OsString::from("core.longpaths=true"),
            OsString::from("worktree"),
            OsString::from("add"),
            OsString::from("--detach"),
            worktree_path.as_os_str().to_os_string(),
            OsString::from(base_ref),
        ];

        if let Err(err) = run_git(&workspace_path, &add_args).await {
            let _ = delete_lease(&self.pool, run_id, node_id).await;
            if tokio::fs::try_exists(&worktree_path).await.unwrap_or(false) {
                let _ = tokio::fs::remove_dir_all(&worktree_path).await;
            }
            return Err(err);
        }

        if tokio::fs::metadata(worktree_path.join(".gitmodules"))
            .await
            .is_ok_and(|m| m.is_file())
        {
            run_git(
                &worktree_path,
                [
                    "-c",
                    "protocol.file.allow=always",
                    "submodule",
                    "update",
                    "--init",
                    "--recursive",
                ],
            )
            .await?;
        }
        if repo_uses_lfs(&worktree_path, &git_info.common_dir).await && has_git_lfs().await {
            run_git(&worktree_path, ["lfs", "pull"]).await?;
        }

        debug!(
            run_id = %run_id,
            node_id = %node_id,
            common_dir = %git_info.common_dir.display(),
            worktree = %worktree_path.display(),
            base_ref,
            "acquired isolated detached worktree"
        );
        let target_dir = join_worktree_prefix(worktree_path.clone(), &git_info.prefix).await?;
        apply_ignored(
            &workspace_path,
            &worktree_path,
            &target_dir,
            &normalized_ignored,
            &toplevel_ignored,
        )
        .await?;
        let opts_key = Self::opts_key(&worktree_path).await;
        self.worktree_options
            .lock()
            .await
            .insert(opts_key, stored_opts);
        Ok(target_dir)
    }

    pub(super) async fn rollback_impl(
        &self,
        worktree: &Path,
        hidden_ref: &str,
    ) -> ContractResult<()> {
        validate_hidden_ref(hidden_ref)?;
        let git_info = resolve_git_workspace(worktree).await?;
        run_git(&git_info.toplevel, ["reset", "--hard", hidden_ref]).await?;
        run_git(&git_info.toplevel, ["clean", "-fd"]).await?;
        if !git_info.prefix.as_os_str().is_empty() {
            tokio::fs::create_dir_all(git_info.toplevel.join(&git_info.prefix)).await?;
        }
        debug!(
            worktree = %worktree.display(),
            hidden_ref,
            "rolled back worktree to hidden ref"
        );
        Ok(())
    }

    pub(super) async fn release_impl(
        &self,
        run_id: &RunId,
        node_id: &NodeId,
    ) -> ContractResult<()> {
        let Some(lease) = get_lease(&self.pool, run_id, node_id).await? else {
            return Ok(());
        };
        let repo_lock = self.repo_lock(&lease.repo_root).await;
        let _guard = repo_lock.lock().await;
        Self::force_remove_worktree_locked(Some(&lease.repo_root), &lease.worktree_path, true)
            .await;
        let canonical = Self::opts_key(&lease.worktree_path).await;
        let mut map = self.worktree_options.lock().await;
        map.remove(&lease.worktree_path);
        map.remove(&canonical);
        drop(map);
        delete_lease(&self.pool, run_id, node_id).await?;
        Ok(())
    }

    pub(super) async fn prune_expired_leases_impl(&self) -> ContractResult<()> {
        let now_ms = now_unix_ms();
        let expired = list_expired_leases(&self.pool, now_ms).await?;
        let all_leases = list_all_leases(&self.pool).await?;

        let mut to_prune: BTreeMap<String, WorktreeLease> = BTreeMap::new();
        for lease in expired {
            to_prune.insert(lease.id.clone(), lease);
        }
        for lease in all_leases {
            if !to_prune.contains_key(&lease.id)
                && !tokio::fs::try_exists(&lease.worktree_path)
                    .await
                    .unwrap_or(false)
            {
                to_prune.insert(lease.id.clone(), lease);
            }
        }

        for lease in to_prune.into_values() {
            let repo_lock = self.repo_lock(&lease.repo_root).await;
            let _guard = repo_lock.lock().await;
            Self::force_remove_worktree_locked(Some(&lease.repo_root), &lease.worktree_path, true)
                .await;
            let canonical = Self::opts_key(&lease.worktree_path).await;
            let mut map = self.worktree_options.lock().await;
            map.remove(&lease.worktree_path);
            map.remove(&canonical);
            drop(map);
            delete_lease_by_id(&self.pool, &lease.id).await?;
        }

        Ok(())
    }

    pub(super) async fn head_differs_from_impl(
        &self,
        worktree: &Path,
        commit: &str,
    ) -> ContractResult<Option<bool>> {
        if commit.trim().is_empty() || commit.starts_with('-') {
            return Ok(None);
        }
        let tree = |rev: String| async move {
            run_git_stdout_trimmed(worktree, ["rev-parse", "--verify", rev.as_str()]).await
        };
        let head = tree("HEAD^{tree}".to_owned()).await?;
        Ok(Some(head != tree(format!("{commit}^{{tree}}")).await?))
    }
}

fn normalize_ignored_paths(paths: &[String]) -> ContractResult<Vec<String>> {
    let mut out = Vec::new();
    for raw in paths {
        let t = raw.trim();
        let segs: Vec<&str> = t
            .split(['/', '\\'])
            .filter(|s| !s.is_empty() && *s != ".")
            .collect();
        let bad = segs
            .iter()
            .any(|s| s.eq_ignore_ascii_case(".git") || s.eq_ignore_ascii_case(".prometheon"));
        if !is_safe_relative_path(t) || segs.is_empty() || bad {
            return Err(ContractError::InvalidInput(format!(
                "unsafe ignored_files_to_copy path: '{raw}'"
            )));
        }
        let norm = segs.join("/");
        if !out.contains(&norm) {
            out.push(norm);
        }
    }
    Ok(out)
}

fn prefix_rels(prefix: &Path, rels: &[String]) -> Vec<String> {
    let pfx = prefix.to_string_lossy().replace('\\', "/");
    let pfx = pfx.trim_matches('/');
    if pfx.is_empty() {
        rels.to_vec()
    } else {
        rels.iter().map(|r| format!("{pfx}/{r}")).collect()
    }
}

fn copy_safe_sync(src_root: &Path, src: &Path, dst: &Path) -> ContractResult<()> {
    let cs = std::fs::canonicalize(src)?;
    if !cs.starts_with(src_root) {
        return Err(ContractError::InvalidInput(format!(
            "ignored path escapes repo: '{}'",
            src.display()
        )));
    }
    let meta = std::fs::metadata(&cs)?;
    if meta.is_file() {
        if let Some(p) = dst.parent() {
            std::fs::create_dir_all(p)?;
        }
        std::fs::copy(&cs, dst)?;
    } else if meta.is_dir() {
        std::fs::create_dir_all(dst)?;
        for ent in std::fs::read_dir(&cs)?.flatten() {
            let n = ent.file_name();
            if !matches!(n.to_string_lossy().as_ref(), ".git" | ".prometheon") {
                copy_safe_sync(src_root, &ent.path(), &dst.join(n))?;
            }
        }
    }
    Ok(())
}

pub(super) async fn apply_ignored(
    ws: &Path,
    wt: &Path,
    target: &Path,
    rels: &[String],
    top_rels: &[String],
) -> ContractResult<()> {
    if rels.is_empty() {
        return Ok(());
    }
    let anchored: Vec<String> = top_rels.iter().map(|p| format!("/{p}")).collect();
    let refs: Vec<&str> = anchored.iter().map(String::as_str).collect();
    ensure_git_exclude_lines(wt, &refs).await?;
    let ws = ws.to_path_buf();
    let target = target.to_path_buf();
    let rels = rels.to_vec();
    tokio::task::spawn_blocking(move || {
        for rel in &rels {
            let src = ws.join(rel);
            if src.exists() {
                copy_safe_sync(&ws, &src, &target.join(rel))?;
            }
        }
        Ok::<(), ContractError>(())
    })
    .await
    .map_err(|err| ContractError::Git(format!("ignored-file copy join error: {err}")))??;
    Ok(())
}

pub(super) async fn has_git_lfs() -> bool {
    let mut cmd = Command::new("git-lfs");
    cmd.arg("version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    tokio::time::timeout(GIT_PROBE_TIMEOUT, cmd.kill_on_drop(true).status())
        .await
        .is_ok_and(|r| r.is_ok_and(|s| s.success()))
}

pub(super) async fn check_submodules_clean(top: &Path) -> ContractResult<()> {
    for sub in submodule_paths(top).await {
        let dp = run_git_probe(top, &["status", "--porcelain", "--", &sub])
            .await
            .is_some_and(|s| !s.is_empty());
        let sd = top.join(&sub);
        let di = tokio::fs::try_exists(sd.join(".git"))
            .await
            .unwrap_or(false)
            && run_git_probe(&sd, &["status", "--porcelain"])
                .await
                .is_some_and(|s| !s.is_empty());
        if dp || di {
            return Err(ContractError::Git(format!(
                "dirty submodule '{sub}' refused when allow_submodule_commits is false"
            )));
        }
    }
    Ok(())
}

pub(super) async fn ensure_ignored_unstaged(top: &Path, rels: &[String]) -> ContractResult<()> {
    if rels.is_empty() {
        return Ok(());
    }
    for rel in rels {
        let _ = run_git(top, ["reset", "-q", "HEAD", "--", rel]).await;
        let _ = run_git(top, ["reset", "-q", "--", rel]).await;
    }
    let Some(bytes) = run_git_bytes(top, &["diff", "--cached", "--name-only", "-z"]).await else {
        return Ok(());
    };
    for raw in bytes.split(|b| *b == 0).filter(|b| !b.is_empty()) {
        let staged = String::from_utf8_lossy(raw);
        if rels
            .iter()
            .any(|r| staged == r.as_str() || staged.starts_with(&format!("{r}/")))
        {
            return Err(ContractError::InvalidInput(format!(
                "ignored file '{staged}' must not be committed"
            )));
        }
    }
    Ok(())
}
