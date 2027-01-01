//! Shared host-native `git` subprocess execution helpers for `flow-git-cas`.
//!
//! Every `git` invocation clears parent repository environment variables (`GIT_DIR`,
//! `GIT_WORK_TREE`, etc.), closes stdin, disables terminal prompts, and kills the child on drop.

use std::{
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use flow_contracts::{ContractError, ContractResult};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Command,
};

/// Git environment variables cleared on every `git -C <path>` invocation so parent hooks or
/// enclosing worktrees never hijack the target repository.
pub(crate) const ISOLATED_GIT_ENV_KEYS: [&str; 6] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_COMMON_DIR",
];

/// Config flags for strictly read-only / hardened Git invocations (`core.fsmonitor` off, no
/// signature verification).
pub(crate) const SAFE_GIT_LEAD: [&str; 4] = [
    "-c",
    "core.fsmonitor=false",
    "-c",
    "log.showSignature=false",
];

/// Environment overrides that prevent remote fetches, transport execution, replaced objects, and
/// inherited CLI config parameters.
pub(crate) fn safe_git_env() -> [(&'static str, Option<&'static OsStr>); 5] {
    [
        ("GIT_CONFIG_PARAMETERS", None),
        ("GIT_CONFIG_COUNT", None),
        ("GIT_NO_LAZY_FETCH", Some(OsStr::new("1"))),
        ("GIT_NO_REPLACE_OBJECTS", Some(OsStr::new("1"))),
        ("GIT_ALLOW_PROTOCOL", Some(OsStr::new("none"))),
    ]
}

/// The longest any standard git process may run before being stopped.
pub(crate) const GIT_TIMEOUT: Duration = Duration::from_secs(120);

/// Timeout for larger worktree/checkout/bundle git operations in [`run_git_checked`].
pub(crate) const GIT_CHECKED_TIMEOUT: Duration = Duration::from_secs(300);

/// Maximum stderr bytes retained from a single git invocation (excess bytes are drained and
/// discarded so verbose hooks never cause pipe deadlock or unbounded memory growth).
pub(crate) const MAX_GIT_STDERR_BYTES: usize = 1024 * 1024;

const STDERR_TRUNCATION_MARKER: &str = "\n[stderr truncated at 1 MiB]";

/// Timeout for lightweight metadata probes (`rev-parse`, `config --get`, etc.).
pub(crate) const GIT_PROBE_TIMEOUT: Duration = Duration::from_secs(5);

/// Timeout for `git merge --ff-only` advancing the user's open checkout.
pub(crate) const CHECKOUT_FF_TIMEOUT: Duration = Duration::from_mins(30);

/// Grace period after `SIGTERM` before `SIGKILL` when stopping a timed-out git process.
pub(crate) const STOP_GRACE: Duration = Duration::from_secs(5);

/// How one git process ended: its exit code and its trimmed output.
pub struct GitOut {
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

/// How a git process ended, with its stdout untouched (raw bytes).
pub(crate) struct GitBytes {
    pub(crate) code: Option<i32>,
    pub(crate) stdout: Vec<u8>,
    pub(crate) stderr: String,
}

impl GitBytes {
    pub(crate) fn trimmed(self) -> GitOut {
        GitOut {
            code: self.code,
            stdout: String::from_utf8_lossy(&self.stdout).trim().to_owned(),
            stderr: self.stderr,
        }
    }
}

/// Whether a git process runs repository hooks (its own process group, plus an optional allowlist
/// of variable names to inherit from the daemon environment).
#[derive(Clone, Copy)]
pub(crate) enum Hooks<'a> {
    Off,
    On(Option<&'a [String]>),
}

/// Applies `Some(val)` sets and `None` removals to `cmd`.
pub(crate) fn apply_envs(cmd: &mut Command, envs: &[(&str, Option<&OsStr>)]) {
    for (key, value) in envs {
        match value {
            Some(value) => cmd.env(key, value),
            None => cmd.env_remove(key),
        };
    }
}

/// Builds an isolated `git -C <cwd>` command with stdin closed, `kill_on_drop(true)`, no terminal
/// prompt, and parent `GIT_*` routing variables stripped.
pub(crate) fn base_command(cwd: &Path) -> Command {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(cwd)
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .env("GIT_TERMINAL_PROMPT", "0");
    for key in ISOLATED_GIT_ENV_KEYS {
        cmd.env_remove(key);
    }
    cmd
}

/// Kills a process group when dropped, unless disarmed once its leader ended normally.
#[cfg(unix)]
struct GroupGuard(Option<rustix::process::Pid>);

#[cfg(unix)]
impl Drop for GroupGuard {
    fn drop(&mut self) {
        if let Some(pid) = self.0 {
            let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::KILL);
        }
    }
}

/// Core bounded git runner shared across delivery, diff, documents, and identity probes.
/// `(stdout_cap, input)`: at most that much stdout is read, and `input` is written to stdin.
pub(crate) async fn git_exec<I, S>(
    cwd: &Path,
    args: I,
    ceiling: Option<&Path>,
    envs: &[(&str, Option<&OsStr>)],
    timeout: Duration,
    hooks: Hooks<'_>,
    (stdout_cap, input): (Option<usize>, Option<&[u8]>),
) -> ContractResult<GitBytes>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let own_group = matches!(hooks, Hooks::On(_));
    let mut cmd = Command::new("git");
    if let Hooks::On(Some(names)) = hooks {
        cmd.env_clear();
        for name in names {
            if let Some(value) = std::env::var_os(name) {
                cmd.env(name, value);
            }
        }
    }
    if let Some(ceiling) = ceiling {
        cmd.env("GIT_CEILING_DIRECTORIES", ceiling);
    }
    #[cfg(unix)]
    if own_group {
        cmd.process_group(0);
    }
    cmd.arg("-C")
        .arg(cwd)
        .args(args)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .kill_on_drop(true)
        .env("GIT_TERMINAL_PROMPT", "0");
    for key in ISOLATED_GIT_ENV_KEYS {
        cmd.env_remove(key);
    }
    apply_envs(&mut cmd, envs);
    let mut child = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| {
            ContractError::Git(format!("failed to spawn git in '{}': {err}", cwd.display()))
        })?;
    #[cfg(unix)]
    let mut group = GroupGuard(
        child
            .id()
            .filter(|_| own_group)
            .and_then(|id| i32::try_from(id).ok())
            .and_then(rustix::process::Pid::from_raw),
    );
    #[cfg(not(unix))]
    let _ = own_group;
    let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
    // What git reads on stdin, written whole, then stdin closed. A git that stopped reading
    // (it failed early) closes the pipe: its exit status and stderr then say why.
    let stdin = child.stdin.take();
    let feed = async move {
        if let (Some(mut pipe), Some(bytes)) = (stdin, input) {
            let written = match pipe.write_all(bytes).await {
                Ok(()) => pipe.shutdown().await,
                Err(err) => Err(err),
            };
            if let Err(err) = written
                && err.kind() != std::io::ErrorKind::BrokenPipe
            {
                return Err(err);
            }
        }
        Ok::<(), std::io::Error>(())
    };
    let finished = async {
        tokio::try_join!(
            child.wait(),
            read_pipe(stdout, stdout_cap),
            read_pipe_bounded_drain(stderr, MAX_GIT_STDERR_BYTES),
            feed
        )
    };
    let Ok(finished) = tokio::time::timeout(timeout, finished).await else {
        #[cfg(unix)]
        if let Some(pid) = group.0 {
            // The hooks too: SIGTERM to the group; the guard kills what is left.
            let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::TERM);
        }
        stop(&mut child).await;
        return Err(ContractError::Git(format!(
            "git in '{}' took longer than {} s and was stopped{}",
            cwd.display(),
            timeout.as_secs(),
            leftover_index_lock(cwd).await
        )));
    };
    let (status, stdout, (stderr_bytes, stderr_truncated), ()) = finished?;
    #[cfg(unix)]
    {
        group.0 = None;
    }
    let mut stderr = String::from_utf8_lossy(&stderr_bytes).trim().to_owned();
    if stderr_truncated {
        stderr.push_str(STDERR_TRUNCATION_MARKER);
    }
    Ok(GitBytes {
        code: status.code(),
        stdout,
        stderr,
    })
}

/// Reads all of `pipe`, or at most `cap + 1` bytes returning `FileTooLarge` when `cap` is exceeded.
async fn read_pipe<R: tokio::io::AsyncRead + Unpin>(
    pipe: Option<R>,
    cap: Option<usize>,
) -> std::io::Result<Vec<u8>> {
    let mut buf = Vec::new();
    if let Some(pipe) = pipe {
        let limit = cap.map_or(u64::MAX, |c| {
            u64::try_from(c).unwrap_or(u64::MAX).saturating_add(1)
        });
        pipe.take(limit).read_to_end(&mut buf).await?;
    }
    if cap.is_some_and(|c| buf.len() > c) {
        return Err(std::io::ErrorKind::FileTooLarge.into());
    }
    Ok(buf)
}

/// Drains `pipe` to EOF while retaining at most `max_bytes` in memory, returning `(bytes, truncated)`.
/// Continuing to drain past `max_bytes` prevents pipe-full deadlocks when a noisy hook writes huge
/// stderr output.
async fn read_pipe_bounded_drain<R: tokio::io::AsyncRead + Unpin>(
    pipe: Option<R>,
    max_bytes: usize,
) -> std::io::Result<(Vec<u8>, bool)> {
    let Some(mut pipe) = pipe else {
        return Ok((Vec::new(), false));
    };
    let mut buf = Vec::new();
    let mut truncated = false;
    // Heap-allocate the scratch chunk so this async state machine does not embed a 4 KiB array
    // into every caller's future frame (which would bloat `clippy::large_futures` callers).
    let mut chunk = vec![0_u8; 4096];
    loop {
        let read = pipe.read(&mut chunk).await?;
        if read == 0 {
            break;
        }
        let remaining = max_bytes.saturating_sub(buf.len());
        let keep = read.min(remaining);
        if keep > 0
            && let Some(slice) = chunk.get(..keep)
        {
            buf.extend_from_slice(slice);
        }
        if read > keep {
            truncated = true;
        }
    }
    Ok((buf, truncated))
}

/// Stops a git process that ran too long: SIGTERM first, so git removes its lock files, then a
/// kill when it has not ended after [`STOP_GRACE`].
async fn stop(child: &mut tokio::process::Child) {
    #[cfg(unix)]
    if let Some(pid) = child
        .id()
        .and_then(|id| i32::try_from(id).ok())
        .and_then(rustix::process::Pid::from_raw)
    {
        let _ = rustix::process::kill_process(pid, rustix::process::Signal::TERM);
        if tokio::time::timeout(STOP_GRACE, child.wait()).await.is_ok() {
            return;
        }
    }
    let _ = child.kill().await;
}

/// Names the index lock a stopped git left behind in `cwd`'s checkout, if there is one.
async fn leftover_index_lock(cwd: &Path) -> String {
    let mut cmd = base_command(cwd);
    cmd.args([
        "rev-parse",
        "--path-format=absolute",
        "--git-path",
        "index.lock",
    ]);
    let Ok(Ok(out)) = tokio::time::timeout(STOP_GRACE, cmd.output()).await else {
        return String::new();
    };
    let lock = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    if out.status.success() && tokio::fs::try_exists(&lock).await.unwrap_or(false) {
        format!(
            "; it left '{}' behind, which must be removed before Git can work there",
            lock.display()
        )
    } else {
        String::new()
    }
}

/// Runs one git process, bounded by [`GIT_TIMEOUT`], and returns how it ended; a non-zero exit
/// is an answer for the caller to read.
pub(crate) async fn git_raw<I, S>(cwd: &Path, args: I) -> ContractResult<GitOut>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    git_raw_below(cwd, args, None).await
}

/// [`git_raw`]; with `ceiling`, Git never looks above that folder for a repository, so a
/// checkout that lost its `.git` is never taken for the one around it. The one way the app's
/// delivery work runs Git: stdin closed, no terminal prompt, none of the `GIT_*` variables that
/// would point it at another repository, bounded in time.
///
/// # Errors
/// When git cannot be started or takes too long; a non-zero exit is an answer, not an error.
pub async fn git_raw_below<I, S>(
    cwd: &Path,
    args: I,
    ceiling: Option<&Path>,
) -> ContractResult<GitOut>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    git_run(cwd, args, ceiling, &[], GIT_TIMEOUT).await
}

/// [`git_raw`] with environment changes for the git process: `Some` sets a variable, `None`
/// removes it.
pub(crate) async fn git_raw_env<I, S>(
    cwd: &Path,
    args: I,
    envs: &[(&str, Option<&OsStr>)],
) -> ContractResult<GitOut>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    git_run(cwd, args, None, envs, GIT_TIMEOUT).await
}

/// [`git_raw_env`] with `input` written to git's stdin: a commit message read with `-F -`, so
/// no length limit of the command line applies and it is never taken for an option.
pub(crate) async fn git_raw_env_input<I, S>(
    cwd: &Path,
    args: I,
    envs: &[(&str, Option<&OsStr>)],
    input: &[u8],
) -> ContractResult<GitOut>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let out = git_exec(
        cwd,
        args,
        None,
        envs,
        GIT_TIMEOUT,
        Hooks::Off,
        (None, Some(input)),
    );
    Ok(out.await?.trimmed())
}

/// The one git runner behind [`git_raw_below`] and [`git_raw_env`], bounded by `timeout`.
pub(crate) async fn git_run<I, S>(
    cwd: &Path,
    args: I,
    ceiling: Option<&Path>,
    envs: &[(&str, Option<&OsStr>)],
    timeout: Duration,
) -> ContractResult<GitOut>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    Ok(
        git_exec(cwd, args, ceiling, envs, timeout, Hooks::Off, (None, None))
            .await?
            .trimmed(),
    )
}

/// [`git_raw_env`] with stdout untouched (not trimmed, not decoded).
pub(crate) async fn git_bytes<I, S>(
    cwd: &Path,
    args: I,
    envs: &[(&str, Option<&OsStr>)],
) -> ContractResult<GitBytes>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    git_exec(cwd, args, None, envs, GIT_TIMEOUT, Hooks::Off, (None, None)).await
}

/// [`git_bytes`] that reads at most `max` bytes of stdout: past that git is stopped and the
/// answer is `None`, so a huge output is never held in memory.
pub(crate) async fn git_bytes_capped<I, S>(
    cwd: &Path,
    args: I,
    envs: &[(&str, Option<&OsStr>)],
    max: usize,
) -> ContractResult<Option<GitBytes>>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    match git_exec(
        cwd,
        args,
        None,
        envs,
        GIT_TIMEOUT,
        Hooks::Off,
        (Some(max), None),
    )
    .await
    {
        Err(ContractError::Io(err)) if err.kind() == std::io::ErrorKind::FileTooLarge => Ok(None),
        other => other.map(Some),
    }
}

/// [`git_raw_env`] for a git that runs the user's hooks: on Unix it gets a process group of its
/// own, and the whole group is ended when it runs too long or the call is dropped. With
/// `inherit_only`, starts from a cleared environment and inherits only those variable names.
pub(crate) async fn git_with_hooks<I, S>(
    cwd: &Path,
    args: I,
    envs: &[(&str, Option<&OsStr>)],
    inherit_only: Option<&[String]>,
) -> ContractResult<GitOut>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    Ok(git_exec(
        cwd,
        args,
        None,
        envs,
        GIT_TIMEOUT,
        Hooks::On(inherit_only),
        (None, None),
    )
    .await?
    .trimmed())
}

/// Runs git and returns its trimmed stdout, or an error when it exits non-zero.
pub(crate) async fn git<I, S>(cwd: &Path, args: I) -> ContractResult<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let out = git_raw(cwd, args).await?;
    if out.code == Some(0) {
        return Ok(out.stdout);
    }
    Err(ContractError::Git(format!(
        "git in '{}' failed (status {:?}): {}",
        cwd.display(),
        out.code,
        out.stderr
    )))
}

/// Runs git under [`GIT_CHECKED_TIMEOUT`] with `kill_on_drop(true)`, process-group isolation on
/// Unix, and bounded stderr capture ([`MAX_GIT_STDERR_BYTES`]), returning raw stdout on success or
/// a detailed `ContractError::Git` on failure.
pub(crate) async fn run_git_checked<I, S>(cwd: &Path, args: I) -> ContractResult<Vec<u8>>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let arg_list: Vec<OsString> = args
        .into_iter()
        .map(|arg| arg.as_ref().to_os_string())
        .collect();
    let out = git_exec(
        cwd,
        &arg_list,
        None,
        &[],
        GIT_CHECKED_TIMEOUT,
        Hooks::On(None),
        (None, None),
    )
    .await?;

    if out.code != Some(0) {
        let stdout = String::from_utf8_lossy(&out.stdout);
        let rendered_args: Vec<String> = arg_list
            .iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        return Err(ContractError::Git(format!(
            "git -C {} {} failed (status {:?}): stderr='{}' stdout='{}'",
            cwd.display(),
            rendered_args.join(" "),
            out.code,
            out.stderr.trim(),
            stdout.trim()
        )));
    }

    Ok(out.stdout)
}

/// Runs [`run_git_checked`] and returns UTF-8 trimmed stdout.
pub(crate) async fn run_git_stdout_trimmed<I, S>(cwd: &Path, args: I) -> ContractResult<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let stdout = run_git_checked(cwd, args).await?;
    let text = String::from_utf8(stdout)
        .map_err(|err| ContractError::Git(format!("non-UTF-8 git output: {err}")))?;
    Ok(text.trim().to_owned())
}

/// Lightweight 5-second bounded git probe returning raw stdout on exit 0.
pub(crate) async fn run_git_bytes(cwd: &Path, args: &[&str]) -> Option<Vec<u8>> {
    run_git_bytes_env(cwd, args, &[]).await
}

/// [`run_git_bytes`] with environment overrides.
pub(crate) async fn run_git_bytes_env(
    cwd: &Path,
    args: &[&str],
    envs: &[(&str, Option<&OsStr>)],
) -> Option<Vec<u8>> {
    let mut cmd = base_command(cwd);
    cmd.args(args).stdout(Stdio::piped()).stderr(Stdio::null());
    apply_envs(&mut cmd, envs);
    match tokio::time::timeout(GIT_PROBE_TIMEOUT, cmd.output()).await {
        Ok(Ok(out)) if out.status.success() => Some(out.stdout),
        _ => None,
    }
}

/// Lightweight 5-second bounded git probe returning trimmed stdout on exit 0.
pub(crate) async fn run_git_probe(cwd: &Path, args: &[&str]) -> Option<String> {
    run_git_probe_env(cwd, args, &[]).await
}

/// [`run_git_probe`] with environment overrides.
pub(crate) async fn run_git_probe_env(
    cwd: &Path,
    args: &[&str],
    envs: &[(&str, Option<&OsStr>)],
) -> Option<String> {
    Some(
        String::from_utf8_lossy(&run_git_bytes_env(cwd, args, envs).await?)
            .trim()
            .to_owned(),
    )
}

/// Hardened read-only git execution (`SAFE_GIT_LEAD` + `safe_git_env`) capped at `cap` bytes.
pub(crate) async fn read_only_raw(
    repo: &Path,
    args: &[&str],
    cap: usize,
) -> ContractResult<GitBytes> {
    let all = [&SAFE_GIT_LEAD[..], args].concat();
    let what = args.first().copied().unwrap_or_default();
    git_bytes_capped(repo, &all, &safe_git_env(), cap)
        .await?
        .ok_or_else(|| ContractError::Git(format!("git {what} printed more than {cap} bytes")))
}

/// [`read_only_raw`] that answers its output when git exits 0, an error otherwise.
pub(crate) async fn read_only_git(
    repo: &Path,
    args: &[&str],
    cap: usize,
) -> ContractResult<Vec<u8>> {
    let out = read_only_raw(repo, args, cap).await?;
    if out.code == Some(0) {
        return Ok(out.stdout);
    }
    let what = args.first().copied().unwrap_or_default();
    Err(ContractError::Git(format!(
        "git {what} in '{}' failed (status {:?}): {}",
        repo.display(),
        out.code,
        out.stderr
    )))
}

/// The NUL-separated paths git printed with `-z`.
pub(crate) fn nul_paths(out: &str) -> impl Iterator<Item = String> + '_ {
    out.split('\0')
        .map(str::trim)
        .filter(|path| !path.is_empty())
        .map(str::to_owned)
}

/// Git's output when it exits 0, as NUL-separated paths.
pub(crate) async fn git_paths(cwd: &Path, args: &[&str]) -> ContractResult<Vec<String>> {
    Ok(nul_paths(&git(cwd, args).await?).collect())
}

/// Whether `id` is a full 40-char (SHA-1) or 64-char (SHA-256) hexadecimal object id.
pub(crate) fn is_full_hex(id: &str) -> bool {
    matches!(id.len(), 40 | 64) && id.bytes().all(|b| b.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn read_pipe_bounded_drain_caps_memory_and_drains_without_deadlock()
    -> Result<(), Box<dyn std::error::Error>> {
        use tokio::io::AsyncWriteExt as _;

        let (reader, mut writer) = tokio::io::duplex(4096);
        let total_bytes = 256 * 1024;
        let producer = tokio::spawn(async move {
            let block = vec![b'x'; 8192];
            for _ in 0..(total_bytes / block.len()) {
                let _ = writer.write_all(&block).await;
            }
            let _ = writer.shutdown().await;
        });

        let (captured, truncated) = read_pipe_bounded_drain(Some(reader), 16 * 1024).await?;
        producer.await?;
        assert!(truncated);
        assert_eq!(captured.len(), 16 * 1024);
        assert!(captured.iter().all(|&b| b == b'x'));
        Ok(())
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn git_exec_caps_large_stderr_and_enforces_timeout()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let _ = run_git_checked(dir.path(), ["init", "-q"]).await?;

        // Emit >1 MiB to stderr from a git alias shell command; verify bounded cap and no hang.
        let alias_cmd = "!sh -c 'dd if=/dev/zero bs=4096 count=320 2>/dev/null | tr \"\\0\" \"e\" >&2; echo ok'";
        let out = git_exec(
            dir.path(),
            ["-c", &format!("alias.noisy={alias_cmd}"), "noisy"],
            None,
            &[],
            Duration::from_secs(15),
            Hooks::On(None),
            (None, None),
        )
        .await?;
        assert_eq!(out.code, Some(0));
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "ok");
        assert!(out.stderr.ends_with(STDERR_TRUNCATION_MARKER));
        assert!(out.stderr.len() <= MAX_GIT_STDERR_BYTES + STDERR_TRUNCATION_MARKER.len() + 16);

        // Verify timeout stops a hung git command promptly.
        let err = git_exec(
            dir.path(),
            ["-c", "alias.hang=!sh -c 'sleep 30'", "hang"],
            None,
            &[],
            Duration::from_millis(250),
            Hooks::On(None),
            (None, None),
        )
        .await;
        assert!(
            matches!(err, Err(ContractError::Git(ref msg)) if msg.contains("took longer than")),
            "expected git timeout error"
        );
        Ok(())
    }
}
