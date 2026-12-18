use std::{
    collections::{BTreeSet, HashSet, VecDeque},
    path::{Path, PathBuf},
    process::Stdio,
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

use flow_contracts::{ContractError, ContractResult, GitInitPreview};
use tokio::process::Command;

use crate::worktree::{
    ensure_workspace_git_exclude, run_git, run_git_bytes, run_git_probe, run_git_stdout_trimmed,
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

fn cloud_provider(path: &str) -> Option<String> {
    const MAP: [(&str, &str); 6] = [
        ("Mobile Documents", "iCloud"),
        ("iCloud Drive", "iCloud"),
        ("iCloud", "iCloud"),
        ("Dropbox", "Dropbox"),
        ("OneDrive", "OneDrive"),
        ("Google Drive", "Google Drive"),
    ];
    path.split(['/', '\\'])
        .find_map(|s| MAP.iter().find(|(k, _)| s.eq_ignore_ascii_case(k)))
        .map(|(_, v)| (*v).to_owned())
}

fn check_writable(dir: &Path) -> bool {
    let seq = WRITE_SEQ.fetch_add(1, Ordering::Relaxed);
    let p = dir.join(format!(".prometheon_wp_{}_{seq}", std::process::id()));
    let ok = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&p)
        .is_ok();
    if ok {
        let _ = std::fs::remove_file(&p);
    }
    ok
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
        .map(|l| l.split_whitespace().collect())
        .unwrap_or_default();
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
    common_dir.join("lfs").is_dir()
        || std::fs::read_to_string(top.join(".gitattributes"))
            .is_ok_and(|s| s.contains("filter=lfs"))
        || run_git_probe(
            top,
            &["grep", "-q", "filter=lfs", "--", ":(glob)**/.gitattributes"],
        )
        .await
        .is_some()
}

pub(crate) async fn list_active_hooks(repo: &Path) -> Vec<String> {
    let Some(raw) = run_git_probe(repo, &["rev-parse", "--git-path", "hooks"]).await else {
        return Vec::new();
    };
    let mut names: Vec<String> = std::fs::read_dir(join_rel(repo, raw.trim()))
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

fn has_nested_git(root: &Path, sub_rels: &[String]) -> bool {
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

/// Probes real directory and Git repository facts for folder preflight evaluation.
pub async fn inspect_repo_facts(path: &Path) -> RepoPreflightFacts {
    let ps = path.to_string_lossy().into_owned();
    let mut f = RepoPreflightFacts {
        cloud_sync_provider: cloud_provider(&ps),
        path: ps,
        ..Default::default()
    };
    f.directory_exists = path.is_dir();
    if !f.directory_exists {
        return f;
    }
    f.is_writable = check_writable(path);
    (f.is_network_mount, f.free_disk_mb) = probe_disk(path).await;

    let rev_args = [
        "rev-parse",
        "--is-bare-repository",
        "--is-inside-work-tree",
        "--git-dir",
        "--git-common-dir",
    ];
    let Some(rev_txt) = run_git_probe(path, &rev_args).await else {
        f.has_nested_git_repo = has_nested_git(path, &[]);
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
    let (cgd, ccd) = (
        std::fs::canonicalize(&gd).unwrap_or(gd),
        std::fs::canonicalize(&cd).unwrap_or(cd),
    );
    let top = if inside {
        run_git_probe(path, &["rev-parse", "--show-toplevel"])
            .await
            .map(PathBuf::from)
            .unwrap_or_else(|| path.to_path_buf())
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
    f.is_shallow_clone = ccd.join("shallow").is_file() || cgd.join("shallow").is_file();
    f.is_sparse_checkout = cfg_val("core.sparsecheckout").as_deref() == Some("true")
        || cgd.join("info/sparse-checkout").is_file();
    f.has_submodules = top.join(".gitmodules").is_file();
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
    f.active_git_operation = [
        ("rebase-merge", "rebase"),
        ("rebase-apply", "rebase"),
        ("MERGE_HEAD", "merge"),
        ("CHERRY_PICK_HEAD", "cherry-pick"),
        ("REVERT_HEAD", "revert"),
        ("BISECT_LOG", "bisect"),
    ]
    .into_iter()
    .find_map(|(m, op)| cgd.join(m).exists().then(|| op.to_owned()));

    if let Some(txt) = run_git_probe(path, &["count-objects", "-v"]).await {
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
        (f.object_count, f.repo_size_kb) = (Some(objs), Some(kb));
        f.is_large_repo = objs > 100_000 || kb > 512_000;
    }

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

    let mut sub_paths = Vec::new();
    if inside {
        if let Some(bytes) = run_git_bytes(&top, &["ls-files", "-z"]).await {
            let mut seen = HashSet::new();
            for raw in bytes
                .split(|b| *b == 0)
                .filter(|b| !b.is_empty())
                .take(50_000)
            {
                let p = String::from_utf8_lossy(raw);
                f.max_path_len = Some(
                    f.max_path_len
                        .map_or(p.chars().count(), |c| c.max(p.chars().count())),
                );
                if !f.has_case_insensitive_collisions && !seen.insert(p.to_lowercase()) {
                    f.has_case_insensitive_collisions = true;
                }
            }
        }
        sub_paths = submodule_paths(&top).await;
    }
    f.has_nested_git_repo = has_nested_git(&top, &sub_paths);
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
    if !std::fs::metadata(path)?.is_dir() {
        return Err(ContractError::InvalidInput(format!(
            "cannot preview git init for non-directory '{}'",
            path.display()
        )));
    }
    let existing = std::fs::read_to_string(path.join(".gitignore")).ok();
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
        let mut children: Vec<_> = std::fs::read_dir(&dir)?.collect::<Result<Vec<_>, _>>()?;
        children.sort_by_key(|e| e.file_name());
        for ent in children {
            let name = ent.file_name().to_string_lossy().into_owned();
            let ft = ent.file_type()?;
            let is_dir = ft.is_dir() && !ft.is_symlink();
            let rel = ent
                .path()
                .strip_prefix(path)
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .unwrap_or_else(|_| name.clone());
            let rel_key = if is_dir {
                format!("{rel}/")
            } else {
                rel.clone()
            };
            if is_ignored(&name) {
                ignored_count = ignored_count.saturating_add(1);
                continue;
            }
            if existing.is_none() && !propose(std::slice::from_ref(&rel_key)).is_empty() {
                ignored_count = ignored_count.saturating_add(1);
                proposed_for.push(rel_key);
                continue;
            }
            if is_dir {
                stack.push(ent.path());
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
        proposed_gitignore: Some(if existing.is_none() {
            propose(&proposed_for)
        } else {
            Vec::new()
        }),
    })
}

/// Fails, naming what is missing, when Git has no configured identity to commit with in `path`.
/// `user.useConfigOnly` (a flag, never a config write) stops Git from making one up.
async fn require_git_identity(path: &Path) -> ContractResult<()> {
    for var in ["GIT_AUTHOR_IDENT", "GIT_COMMITTER_IDENT"] {
        if run_git_probe(path, &["-c", "user.useConfigOnly=true", "var", var])
            .await
            .is_none()
        {
            return Err(ContractError::InvalidInput(format!(
                "missing Git identity: no user.name and user.email to make the initial commit in \
                 '{}' with; run git config --global user.name \"<your name>\" and git config \
                 --global user.email \"<your email>\"",
                path.display()
            )));
        }
    }
    Ok(())
}

/// Initializes a Git repository on branch `main`, excludes `.prometheon/` in `.git/info/exclude`,
/// writes `gitignore` (the accepted proposal) as a new `.gitignore` when it is not empty, and
/// makes the initial commit (empty when the folder is) as the user's own Git identity. Writes no
/// Git config. Only call after explicit user confirmation.
pub async fn confirm_git_init(path: &Path, gitignore: &[String]) -> ContractResult<String> {
    if !std::fs::metadata(path)?.is_dir() {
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
    require_git_identity(path).await?;
    if run_git(path, ["init", "-b", "main"]).await.is_err() {
        run_git(path, ["init"]).await?;
        run_git(path, ["checkout", "-b", "main"]).await?;
    }
    ensure_workspace_git_exclude(path).await?;
    if !gitignore.is_empty() {
        use std::io::Write as _;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path.join(".gitignore"))?;
        file.write_all(format!("{}\n", gitignore.join("\n")).as_bytes())?;
    }
    run_git(path, ["add", "-A"]).await?;
    run_git(
        path,
        [
            "-c",
            "user.useConfigOnly=true",
            "commit",
            "--allow-empty",
            "-m",
            "Initial commit",
        ],
    )
    .await?;
    run_git_stdout_trimmed(path, ["rev-parse", "HEAD"]).await
}
