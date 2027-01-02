use std::{
    collections::{BTreeSet, HashSet, VecDeque},
    ffi::OsStr,
    path::{Path, PathBuf},
    process::Stdio,
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

use flow_contracts::{ContractError, ContractResult, GitInitPreview};
use flow_engine::folder_rules::detect_cloud_sync_in_path;
use tokio::{io::AsyncWriteExt, process::Command};

use crate::{
    git_cmd::{
        base_command, git_bytes_capped, run_git_bytes, run_git_probe, run_git_stdout_trimmed,
    },
    worktree::ensure_workspace_git_exclude,
};

static WRITE_SEQ: AtomicU64 = AtomicU64::new(0);

/// Raw directory and Git repository facts probed on disk for folder preflight evaluation.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RepoPreflightFacts {
    pub path: String,
    pub directory_exists: bool,
    pub is_writable: bool,
    pub is_git_repo: bool,
    pub is_bare_repo: bool,
    pub is_linked_worktree: bool,
    pub is_shallow_clone: bool,
    pub is_sparse_checkout: bool,
    pub has_submodules: bool,
    pub uses_git_lfs: bool,
    pub has_nested_git_repo: bool,
    pub unborn_head: bool,
    pub detached_head: bool,
    pub active_git_operation: Option<String>,
    pub object_count: Option<u64>,
    pub repo_size_kb: Option<u64>,
    pub is_large_repo: bool,
    pub has_active_hooks: bool,
    pub active_hooks: Vec<String>,
    pub requires_commit_signing: bool,
    pub core_autocrlf: Option<String>,
    pub has_mixed_line_endings_config: bool,
    pub current_branch: Option<String>,
    pub default_branch: Option<String>,
    pub has_case_insensitive_collisions: bool,
    pub max_path_len: Option<usize>,
    pub is_network_mount: bool,
    pub cloud_sync_provider: Option<String>,
    pub free_disk_mb: Option<u64>,
}

async fn check_writable(dir: &Path) -> bool {
    let seq = WRITE_SEQ.fetch_add(1, Ordering::Relaxed);
    let probe = dir.join(format!(".prometheon_wp_{}_{seq}", std::process::id()));
    let ok = tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
        .await
        .is_ok();
    if ok {
        let _ = tokio::fs::remove_file(&probe).await;
    }
    ok
}

async fn is_dir(path: &Path) -> bool {
    tokio::fs::metadata(path)
        .await
        .is_ok_and(|meta| meta.is_dir())
}

async fn is_file(path: &Path) -> bool {
    tokio::fs::metadata(path)
        .await
        .is_ok_and(|meta| meta.is_file())
}

#[cfg(unix)]
async fn probe_disk(dir: &Path) -> (bool, Option<u64>) {
    let mut cmd = Command::new("df");
    cmd.args(["-kP"])
        .arg(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let Ok(Ok(out)) =
        tokio::time::timeout(Duration::from_secs(5), cmd.kill_on_drop(true).output()).await
    else {
        return (false, None);
    };
    let txt = String::from_utf8_lossy(&out.stdout);
    let cols: Vec<&str> = out
        .status
        .success()
        .then(|| txt.lines().nth(1))
        .flatten()
        .map_or_else(Vec::new, |l| l.split_whitespace().collect());
    let net = cols
        .first()
        .is_some_and(|fs| fs.starts_with("//") || fs.contains(":/"));
    let free = cols
        .iter()
        .position(|c| c.ends_with('%'))
        .and_then(|i| cols.get(i.checked_sub(1)?))
        .and_then(|s| s.parse::<u64>().ok())
        .map(|k| k / 1024);
    (net, free)
}

#[cfg(not(unix))]
async fn probe_disk(_dir: &Path) -> (bool, Option<u64>) {
    (false, None)
}

fn join_rel(base: &Path, raw: &str) -> PathBuf {
    let p = Path::new(raw);
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        base.join(p)
    }
}

pub(crate) async fn repo_uses_lfs(top: &Path, common_dir: &Path) -> bool {
    if is_dir(&common_dir.join("lfs")).await {
        return true;
    }
    if tokio::fs::read_to_string(top.join(".gitattributes"))
        .await
        .is_ok_and(|s| s.contains("filter=lfs"))
    {
        return true;
    }
    run_git_probe(
        top,
        &["grep", "-q", "filter=lfs", "--", ":(glob)**/.gitattributes"],
    )
    .await
    .is_some()
}

/// How many paths one `git check-attr` call is asked about.
const CHECK_ATTR_PATHS_PER_CALL: usize = 256;

/// The paths among `paths` (relative to `worktree`) whose `filter` attribute is `lfs`, as the
/// folder's attribute files say: one `git check-attr -z filter` call per 256 paths, every path
/// after `--`, so none is read as an option. No `git lfs` program is run. A folder that is no
/// Git checkout answers an empty set.
///
/// # Errors
/// `Git` when `git check-attr` fails, `InvalidInput` when it answers more than its paths need.
pub async fn lfs_tracked_paths<S: AsRef<str>>(
    worktree: &Path,
    paths: &[S],
) -> ContractResult<BTreeSet<String>> {
    let mut tracked = BTreeSet::new();
    let checkout = run_git_probe(worktree, &["rev-parse", "--is-inside-work-tree"]).await;
    if paths.is_empty() || checkout.as_deref() != Some("true") {
        return Ok(tracked);
    }
    let envs = [("GIT_NO_LAZY_FETCH", Some(OsStr::new("1")))];
    for chunk in paths.chunks(CHECK_ATTR_PATHS_PER_CALL) {
        let mut args = vec![
            "-c",
            "core.fsmonitor=false",
            "check-attr",
            "-z",
            "filter",
            "--",
        ];
        args.extend(chunk.iter().map(AsRef::as_ref));
        let cap = chunk.iter().map(|p| p.as_ref().len() + 256).sum();
        let out = git_bytes_capped(worktree, &args, &envs, cap)
            .await?
            .ok_or_else(|| {
                ContractError::InvalidInput("git check-attr answered more than asked".to_owned())
            })?;
        if out.code != Some(0) {
            return Err(ContractError::Git(format!(
                "git check-attr in '{}' failed (status {:?}): {}",
                worktree.display(),
                out.code,
                out.stderr.trim()
            )));
        }
        let text = String::from_utf8_lossy(&out.stdout);
        let fields: Vec<&str> = text.split('\0').collect();
        for triple in fields.as_chunks::<3>().0 {
            if let [path, _, "lfs"] = triple {
                tracked.insert((*path).to_owned());
            }
        }
    }
    Ok(tracked)
}

pub(crate) async fn list_active_hooks(repo: &Path) -> Vec<String> {
    let Some(raw) = run_git_probe(repo, &["rev-parse", "--git-path", "hooks"]).await else {
        return Vec::new();
    };
    let hooks_dir = join_rel(repo, raw.trim());
    tokio::task::spawn_blocking(move || scan_active_hooks(&hooks_dir))
        .await
        .unwrap_or_default()
}

fn scan_active_hooks(hooks_dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(hooks_dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let meta = (!name.ends_with(".sample"))
                .then(|| e.metadata().ok())
                .flatten()?;
            #[cfg(unix)]
            let ok = meta.is_file() && {
                use std::os::unix::fs::PermissionsExt;
                meta.permissions().mode() & 0o111 != 0
            };
            #[cfg(not(unix))]
            let ok = meta.is_file();
            ok.then_some(name)
        })
        .collect();
    names.sort();
    names
}

pub(crate) async fn submodule_paths(repo: &Path) -> Vec<String> {
    let Some(stage) = run_git_probe(repo, &["ls-files", "--stage"]).await else {
        return Vec::new();
    };
    stage
        .lines()
        .filter_map(|ln| {
            Some(
                ln.strip_prefix("160000 ")?
                    .split_once('\t')?
                    .1
                    .trim()
                    .to_owned(),
            )
            .filter(|s| !s.is_empty())
        })
        .collect()
}

async fn has_nested_git(root: &Path, sub_rels: Vec<String>) -> bool {
    let root = root.to_path_buf();
    tokio::task::spawn_blocking(move || has_nested_git_sync(&root, &sub_rels))
        .await
        .unwrap_or(false)
}

fn has_nested_git_sync(root: &Path, sub_rels: &[String]) -> bool {
    let subs: BTreeSet<PathBuf> = sub_rels.iter().map(PathBuf::from).collect();
    let (mut q, mut visited) = (VecDeque::from([(root.to_path_buf(), 0usize)]), 0usize);
    while let Some((dir, depth)) = q.pop_front() {
        if depth >= 4 || visited >= 2_000 {
            break;
        }
        visited += 1;
        for ent in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            if matches!(
                ent.file_name().to_string_lossy().as_ref(),
                ".git" | ".prometheon" | "target" | "node_modules"
            ) {
                continue;
            }
            if let Ok(ft) = ent.file_type()
                && ft.is_dir()
                && !ft.is_symlink()
            {
                let child = ent.path();
                if child.strip_prefix(root).is_ok_and(|rel| subs.contains(rel)) {
                    continue;
                }
                if child.join(".git").exists() {
                    return true;
                }
                q.push_back((child, depth + 1));
            }
        }
    }
    false
}

async fn probe_object_stats(path: &Path, facts: &mut RepoPreflightFacts) {
    let Some(txt) = run_git_probe(path, &["count-objects", "-v"]).await else {
        return;
    };
    let (mut objs, mut kb) = (0u64, 0u64);
    for ln in txt.lines() {
        if let Some((k, v)) = ln.split_once(':')
            && let Ok(n) = v.trim().parse::<u64>()
        {
            match k.trim() {
                "count" | "in-pack" => objs = objs.saturating_add(n),
                "size" | "size-pack" => kb = kb.saturating_add(n),
                _ => {}
            }
        }
    }
    (facts.object_count, facts.repo_size_kb) = (Some(objs), Some(kb));
    facts.is_large_repo = objs > 100_000 || kb > 512_000;
}

async fn probe_tracked_paths(top: &Path, facts: &mut RepoPreflightFacts) {
    let Some(bytes) = run_git_bytes(top, &["ls-files", "-z"]).await else {
        return;
    };
    let mut seen = HashSet::new();
    for raw in bytes
        .split(|b| *b == 0)
        .filter(|b| !b.is_empty())
        .take(50_000)
    {
        let p = String::from_utf8_lossy(raw);
        let len = p.chars().count();
        facts.max_path_len = Some(facts.max_path_len.map_or(len, |c| c.max(len)));
        if !facts.has_case_insensitive_collisions && !seen.insert(p.to_lowercase()) {
            facts.has_case_insensitive_collisions = true;
        }
    }
}

async fn active_git_operation(cgd: &Path) -> Option<String> {
    for (marker, op) in [
        ("rebase-merge", "rebase"),
        ("rebase-apply", "rebase"),
        ("MERGE_HEAD", "merge"),
        ("CHERRY_PICK_HEAD", "cherry-pick"),
        ("REVERT_HEAD", "revert"),
        ("BISECT_LOG", "bisect"),
    ] {
        if tokio::fs::try_exists(cgd.join(marker))
            .await
            .unwrap_or(false)
        {
            return Some(op.to_owned());
        }
    }
    None
}

/// Probes real directory and Git repository facts for folder preflight evaluation.
pub async fn inspect_repo_facts(path: &Path) -> RepoPreflightFacts {
    let ps = path.to_string_lossy().into_owned();
    let mut f = RepoPreflightFacts {
        cloud_sync_provider: detect_cloud_sync_in_path(&ps).map(str::to_owned),
        path: ps,
        ..Default::default()
    };
    f.directory_exists = is_dir(path).await;
    if !f.directory_exists {
        return f;
    }
    f.is_writable = check_writable(path).await;
    (f.is_network_mount, f.free_disk_mb) = probe_disk(path).await;

    let rev_args = [
        "rev-parse",
        "--is-bare-repository",
        "--is-inside-work-tree",
        "--git-dir",
        "--git-common-dir",
    ];
    let Some(rev_txt) = run_git_probe(path, &rev_args).await else {
        f.has_nested_git_repo = has_nested_git(path, Vec::new()).await;
        return f;
    };
    let l: Vec<&str> = rev_txt.lines().map(str::trim).collect();
    f.is_bare_repo = l.first().copied() == Some("true");
    let inside = l.get(1).copied() == Some("true");
    f.is_git_repo = f.is_bare_repo || inside;
    let (gd, cd) = (
        join_rel(path, l.get(2).copied().unwrap_or(".git")),
        join_rel(path, l.get(3).copied().unwrap_or(".git")),
    );
    let cgd = tokio::fs::canonicalize(&gd).await.unwrap_or(gd);
    let ccd = tokio::fs::canonicalize(&cd).await.unwrap_or(cd);
    let top = if inside {
        run_git_probe(path, &["rev-parse", "--show-toplevel"])
            .await
            .map_or_else(|| path.to_path_buf(), PathBuf::from)
    } else {
        path.to_path_buf()
    };

    let cfg_re = "^(core\\.(sparsecheckout|autocrlf)|commit\\.gpgsign|init\\.defaultbranch)$";
    let cfg = run_git_probe(path, &["config", "--get-regexp", cfg_re])
        .await
        .unwrap_or_default();
    let cfg_val = |k: &str| {
        cfg.lines().rev().find_map(|ln| {
            let (key, val) = ln.split_once(' ').unwrap_or((ln, ""));
            key.eq_ignore_ascii_case(k).then(|| val.trim().to_owned())
        })
    };

    f.is_linked_worktree = inside && cgd != ccd;
    f.is_shallow_clone = is_file(&ccd.join("shallow")).await || is_file(&cgd.join("shallow")).await;
    f.is_sparse_checkout = cfg_val("core.sparsecheckout").as_deref() == Some("true")
        || is_file(&cgd.join("info/sparse-checkout")).await;
    f.has_submodules = is_file(&top.join(".gitmodules")).await;
    f.uses_git_lfs = repo_uses_lfs(&top, &ccd).await;
    f.current_branch = run_git_probe(path, &["symbolic-ref", "--short", "-q", "HEAD"]).await;
    let has_head = run_git_probe(path, &["rev-parse", "--verify", "-q", "HEAD"])
        .await
        .is_some();
    f.unborn_head = !has_head;
    f.detached_head = has_head && f.current_branch.is_none();
    f.default_branch = run_git_probe(
        path,
        &["symbolic-ref", "--short", "-q", "refs/remotes/origin/HEAD"],
    )
    .await
    .map(|r| r.strip_prefix("origin/").unwrap_or(&r).to_owned())
    .or_else(|| cfg_val("init.defaultbranch"))
    .or_else(|| f.current_branch.clone());
    f.active_git_operation = active_git_operation(&cgd).await;

    probe_object_stats(path, &mut f).await;

    f.active_hooks = list_active_hooks(path).await;
    f.has_active_hooks = !f.active_hooks.is_empty();
    f.requires_commit_signing = cfg_val("commit.gpgsign").as_deref() == Some("true");
    f.core_autocrlf = cfg_val("core.autocrlf");
    f.has_mixed_line_endings_config = matches!(
        f.core_autocrlf
            .as_deref()
            .map(str::to_ascii_lowercase)
            .as_deref(),
        Some("true" | "input")
    );

    let sub_paths = if inside {
        probe_tracked_paths(&top, &mut f).await;
        submodule_paths(&top).await
    } else {
        Vec::new()
    };
    f.has_nested_git_repo = has_nested_git(&top, sub_paths).await;
    f
}

/// Lists local Git branches (`refs/heads/*`) deterministically in sorted order.
pub async fn list_branches(path: &Path) -> ContractResult<Vec<String>> {
    let text = run_git_stdout_trimmed(
        path,
        ["for-each-ref", "--format=%(refname:short)", "refs/heads"],
    )
    .await?;
    let mut branches: Vec<String> = text
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    branches.sort();
    branches.dedup();
    Ok(branches)
}

/// Builds a strictly read-only summary of files in `path` before explicit Git initialization.
///
/// `propose` is the pure `.gitignore` proposal rule (given paths, folders ending with `/`). It is
/// used only when the folder has no `.gitignore` yet, since an existing one is never edited; an
/// entry it proposes to ignore is counted as ignored and not walked into.
pub async fn preview_git_init(
    path: &Path,
    propose: impl Fn(&[String]) -> Vec<String>,
) -> ContractResult<GitInitPreview> {
    if !tokio::fs::metadata(path).await?.is_dir() {
        return Err(ContractError::InvalidInput(format!(
            "cannot preview git init for non-directory '{}'",
            path.display()
        )));
    }
    let gitignore_path = path.join(".gitignore");
    // A `.gitignore` in any form (even unreadable or a folder) is the user's: never proposed over.
    let has_gitignore = tokio::fs::symlink_metadata(&gitignore_path).await.is_ok();
    let existing = tokio::fs::read_to_string(&gitignore_path).await.ok();
    let pats: Vec<String> = existing
        .iter()
        .flat_map(|s| s.lines())
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#') && !l.starts_with('!'))
        .map(str::to_owned)
        .collect();
    let is_ignored = |n: &str| {
        matches!(n, ".git" | ".prometheon")
            || pats.iter().any(|p| {
                let c = p.trim_matches('/');
                c.strip_prefix("*.")
                    .map_or_else(|| n == c, |e| n.ends_with(&format!(".{e}")))
            })
    };
    let (mut stack, mut files, mut ignored_count) = (vec![path.to_path_buf()], Vec::new(), 0u32);
    let mut proposed_for = Vec::new();
    while let Some(dir) = stack.pop() {
        let mut entries = tokio::fs::read_dir(&dir).await?;
        let mut children = Vec::new();
        while let Some(ent) = entries.next_entry().await? {
            let file_name = ent.file_name();
            let ft = ent.file_type().await?;
            children.push((file_name, ent.path(), ft));
        }
        children.sort_by(|a, b| a.0.cmp(&b.0));
        for (raw_name, child_path, ft) in children {
            let name = raw_name.to_string_lossy().into_owned();
            let is_dir = ft.is_dir() && !ft.is_symlink();
            let rel = child_path
                .strip_prefix(path)
                .map_or_else(|_| name.clone(), |p| p.to_string_lossy().replace('\\', "/"));
            let rel_key = if is_dir {
                format!("{rel}/")
            } else {
                rel.clone()
            };
            if is_ignored(&name) {
                ignored_count = ignored_count.saturating_add(1);
                continue;
            }
            if !has_gitignore && !propose(std::slice::from_ref(&rel_key)).is_empty() {
                ignored_count = ignored_count.saturating_add(1);
                proposed_for.push(rel_key);
                continue;
            }
            if is_dir {
                stack.push(child_path);
            } else if ft.is_file() {
                files.push(rel);
            }
        }
    }
    files.sort();
    let file_count = u32::try_from(files.len()).unwrap_or(u32::MAX);
    files.truncate(20);
    Ok(GitInitPreview {
        path: path.to_string_lossy().into_owned(),
        file_count,
        sample_files: files,
        ignored_count,
        proposed_branch: "main".to_owned(),
        proposed_gitignore: Some(if has_gitignore {
            Vec::new()
        } else {
            propose(&proposed_for)
        }),
    })
}

/// Fails, naming what is missing, when Git has no configured identity (author and committer)
/// to commit with in `path`. `user.useConfigOnly` (a flag, never a config write) stops Git from
/// making one up. The one check of the identity before the app commits as the user.
pub async fn require_git_identity(path: &Path) -> ContractResult<()> {
    for var in ["GIT_AUTHOR_IDENT", "GIT_COMMITTER_IDENT"] {
        if run_git_probe(path, &["-c", "user.useConfigOnly=true", "var", var])
            .await
            .is_none()
        {
            return Err(ContractError::InvalidInput(format!(
                "missing Git identity: no user.name and user.email to commit with in '{}'; run \
                 git config --global user.name \"<your name>\" and git config --global \
                 user.email \"<your email>\" (or the same without --global in that folder)",
                path.display()
            )));
        }
    }
    Ok(())
}

const INIT_STEP_TIMEOUT: Duration = Duration::from_secs(120);

/// Runs one step of the initial Git setup bounded in time (a gpg pinentry or a hook cannot hang
/// the request), with no terminal prompt and the process killed when it is dropped.
async fn init_step(path: &Path, step: &str, args: &[&str]) -> ContractResult<String> {
    let mut cmd = base_command(path);
    cmd.args(args).stdout(Stdio::piped()).stderr(Stdio::piped());
    let out = tokio::time::timeout(INIT_STEP_TIMEOUT, cmd.output())
        .await
        .map_err(|_| {
            ContractError::Git(format!(
                "git {step} in '{}' took longer than {} s and was stopped",
                path.display(),
                INIT_STEP_TIMEOUT.as_secs()
            ))
        })?
        .map_err(|err| ContractError::Git(format!("failed to spawn git {step}: {err}")))?;
    if !out.status.success() {
        return Err(ContractError::Git(format!(
            "git {step} in '{}' failed: {}",
            path.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// Initializes a Git repository on branch `main`, excludes `.prometheon/` in `.git/info/exclude`,
/// writes `gitignore` (the accepted proposal) as a new `.gitignore` when it is not empty, and
/// makes the initial commit (empty when the folder is) as the user's own Git identity. Writes no
/// Git config. On any failure after `git init`, removes the `.git` and `.gitignore` this call
/// made, leaving the folder as it was. Only call after explicit user confirmation.
pub async fn confirm_git_init(path: &Path, gitignore: &[String]) -> ContractResult<String> {
    if !tokio::fs::metadata(path).await?.is_dir() {
        return Err(ContractError::InvalidInput(format!(
            "cannot initialize git in non-directory '{}'",
            path.display()
        )));
    }
    if gitignore.iter().any(|l| l.contains(['\n', '\r'])) {
        return Err(ContractError::InvalidInput(
            "a .gitignore line cannot hold a line break".to_owned(),
        ));
    }
    let (git_dir, ignore_file) = (path.join(".git"), path.join(".gitignore"));
    if tokio::fs::symlink_metadata(&git_dir).await.is_ok() {
        return Err(ContractError::InvalidInput(format!(
            "'{}' already exists",
            git_dir.display()
        )));
    }
    if !gitignore.is_empty() && tokio::fs::symlink_metadata(&ignore_file).await.is_ok() {
        return Err(ContractError::InvalidInput(format!(
            "'{}' already exists and is never edited; accept no .gitignore lines",
            ignore_file.display()
        )));
    }
    require_git_identity(path).await?;
    // Claim `.git` before anything is written: only the call that creates the folder goes on
    // (`git init` fills an empty `.git`), so a second init of the same folder at the same time
    // is refused and never cleans up the first one's repository.
    if let Err(err) = tokio::fs::create_dir(&git_dir).await {
        return Err(if err.kind() == std::io::ErrorKind::AlreadyExists {
            ContractError::InvalidInput(format!("'{}' already exists", git_dir.display()))
        } else {
            ContractError::from(err)
        });
    }
    let mut wrote_ignore = false;
    let made = init_and_commit(path, gitignore, &mut wrote_ignore).await;
    if made.is_err() {
        let _ = tokio::fs::remove_dir_all(&git_dir).await;
        if wrote_ignore {
            let _ = tokio::fs::remove_file(&ignore_file).await;
        }
    }
    made
}

async fn init_and_commit(
    path: &Path,
    gitignore: &[String],
    wrote_ignore: &mut bool,
) -> ContractResult<String> {
    if init_step(path, "init", &["init", "-b", "main"])
        .await
        .is_err()
    {
        // Git older than 2.28 has no `init -b`.
        init_step(path, "init", &["init"]).await?;
        init_step(
            path,
            "symbolic-ref",
            &["symbolic-ref", "HEAD", "refs/heads/main"],
        )
        .await?;
    }
    ensure_workspace_git_exclude(path).await?;
    if !gitignore.is_empty() {
        let mut file = tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path.join(".gitignore"))
            .await?;
        *wrote_ignore = true;
        file.write_all(format!("{}\n", gitignore.join("\n")).as_bytes())
            .await?;
    }
    init_step(path, "add", &["add", "-A"]).await?;
    let commit = [
        "-c",
        "user.useConfigOnly=true",
        "commit",
        "--allow-empty",
        "-m",
        "Initial commit",
    ];
    init_step(path, "commit", &commit).await?;
    init_step(path, "rev-parse", &["rev-parse", "HEAD"]).await
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[tokio::test]
    async fn lfs_tracked_paths_reads_the_filter_attribute_of_every_path() -> TestResult {
        let repo = tempfile::TempDir::new()?;
        let init = Command::new("git")
            .arg("-C")
            .arg(repo.path())
            .args(["init", "-q"])
            .stdin(Stdio::null())
            .output()
            .await?;
        assert!(init.status.success(), "git init failed");
        let attributes = "*.psd filter=lfs diff=lfs merge=lfs -text\n*.txt filter=other\n";
        tokio::fs::write(repo.path().join(".gitattributes"), attributes).await?;

        // 300 paths take two calls; the dashed ones would be options before `--`.
        let mut paths: Vec<String> = (0..296).map(|i| format!("notes/n{i}.txt")).collect();
        paths.splice(0..0, ["-rf.psd".to_owned(), "--stdin.psd".to_owned()]);
        paths.extend(["art/hero.psd".to_owned(), "art/hero.png".to_owned()]);
        assert_eq!(paths.len(), 300);
        let tracked = lfs_tracked_paths(repo.path(), &paths).await?;
        let expected = ["--stdin.psd", "-rf.psd", "art/hero.psd"];
        assert_eq!(tracked, expected.map(str::to_owned).into());

        // A folder that is no Git checkout (or is not there) answers an empty set.
        let plain = tempfile::TempDir::new()?;
        tokio::fs::write(plain.path().join(".gitattributes"), attributes).await?;
        for folder in [plain.path().to_path_buf(), plain.path().join("missing")] {
            assert!(lfs_tracked_paths(&folder, &paths).await?.is_empty());
        }
        assert!(
            lfs_tracked_paths::<&str>(repo.path(), &[])
                .await?
                .is_empty()
        );
        Ok(())
    }

    #[tokio::test]
    async fn inspect_repo_facts_uses_shared_cloud_sync_detector_including_google_drive() {
        for (path, expected) in [
            (
                "/Users/dev/Google Drive/My Drive/repo",
                Some("Google Drive"),
            ),
            (r"C:\Users\dev\google drive\project", Some("Google Drive")),
            ("/Users/dev/Dropbox/project", Some("Dropbox")),
            (r"C:\Users\dev\OneDrive\project", Some("OneDrive")),
            (
                "/Users/dev/Library/Mobile Documents/com~apple~CloudDocs/repo",
                Some("iCloud"),
            ),
            ("/Users/dev/iCloud Drive/repo", Some("iCloud")),
            ("/Users/dev/src/local-repo", None),
        ] {
            let facts = inspect_repo_facts(Path::new(path)).await;
            assert_eq!(facts.cloud_sync_provider.as_deref(), expected, "{path}");
        }
    }
}
