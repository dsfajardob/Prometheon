use tokio::process::Command;

/// Configures `cmd` prior to spawning so the child and all of its descendants form an isolated
/// OS process tree.
///
/// - On Unix, assigns the child to a fresh process group (`PGID == PID`) using safe `process_group(0)`.
/// - On Windows, this is a no-op before spawn because the child is attached to a Job Object
///   immediately after spawn via [`ProcessTreeGuard::attach`].
pub fn configure_process_group(cmd: &mut Command) {
    #[cfg(unix)]
    {
        cmd.process_group(0);
    }

    #[cfg(windows)]
    {
        let _ = cmd;
    }
}

pub(crate) fn extract_basename(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_end_matches(['/', '\\']);
    let base = trimmed.rsplit(['/', '\\']).next().unwrap_or(trimmed).trim();
    (!base.is_empty() && base != "." && base != "..").then(|| base.to_owned())
}

fn unknown_identity(pid: u32) -> flow_contracts::OsProcessIdentity {
    flow_contracts::OsProcessIdentity {
        pid,
        pgid: None,
        start_token: None,
        started_at_utc_ms: None,
        executable: None,
    }
}

#[cfg(any(target_os = "linux", test))]
fn parse_linux_proc_stat(
    pid: u32,
    stat_contents: &str,
    exe_basename: Option<&str>,
) -> Option<flow_contracts::OsProcessIdentity> {
    let (open_paren, close_paren) = (stat_contents.find('(')?, stat_contents.rfind(')')?);
    if close_paren <= open_paren || stat_contents[..open_paren].trim().parse::<u32>().ok()? != pid {
        return None;
    }
    let comm = stat_contents[open_paren + 1..close_paren].trim();
    let mut fields = stat_contents[close_paren + 1..].split_whitespace();
    if matches!(fields.next()?, "Z" | "X" | "x") {
        return None;
    }
    let _ppid = fields.next()?;
    let pgid: u32 = fields.next()?.parse().ok()?;
    let start_ticks = fields
        .nth(16)
        .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))?;
    let executable = match (
        extract_basename(comm),
        exe_basename.and_then(extract_basename),
    ) {
        (Some(c), Some(exe)) if c.len() >= 15 && exe.starts_with(&c) => Some(exe),
        (Some(c), _) => Some(c),
        (None, exe) => exe,
    };
    Some(flow_contracts::OsProcessIdentity {
        pid,
        pgid: Some(pgid),
        start_token: Some(start_ticks.to_owned()),
        started_at_utc_ms: None,
        executable,
    })
}

#[cfg(unix)]
mod imp {
    use std::time::Duration;

    use tokio::{
        process::Child,
        time::{Instant, sleep},
    };

    const POLL_INTERVAL_MS: u64 = 10;
    const POST_KILL_SETTLE_MS: u64 = 250;

    /// OS handle tracking a spawned harness process tree so cancellation or drop never leaks orphans.
    #[derive(Debug)]
    pub struct ProcessTreeGuard {
        pgid: Option<libc::pid_t>,
    }

    impl ProcessTreeGuard {
        /// Attaches a process-group guard to the spawned Unix child (`PGID == child PID`).
        ///
        /// # Errors
        /// Returns an error if the child PID exceeds `pid_t` bounds.
        pub fn attach(child: &Child) -> std::io::Result<Self> {
            let pgid = match child.id() {
                Some(pid) => {
                    let converted = libc::pid_t::try_from(pid).map_err(|_| {
                        std::io::Error::new(
                            std::io::ErrorKind::InvalidInput,
                            format!("child pid {pid} exceeds pid_t range"),
                        )
                    })?;
                    (converted > 0).then_some(converted)
                }
                None => None,
            };
            Ok(Self { pgid })
        }

        /// Disarms drop-time cleanup once the child process has exited and been reaped normally.
        pub fn disarm(&mut self) {
            self.pgid = None;
        }
    }

    impl Drop for ProcessTreeGuard {
        fn drop(&mut self) {
            if let Some(pgid) = self.pgid.take() {
                let _ = send_signal_to_group(pgid, libc::SIGKILL);
            }
        }
    }

    pub(super) fn send_signal_to_group(
        pgid: libc::pid_t,
        signal: libc::c_int,
    ) -> std::io::Result<()> {
        if pgid <= 0 {
            return Ok(());
        }
        // SAFETY: `libc::kill` with a negative pid targets the isolated process group `pgid`
        // created exclusively for this child via `Command::process_group(0)`.
        let rc = unsafe { libc::kill(-pgid, signal) };
        if rc == 0 {
            Ok(())
        } else {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::ESRCH) {
                Ok(())
            } else {
                Err(err)
            }
        }
    }

    fn is_process_group_alive(pgid: libc::pid_t) -> bool {
        if pgid <= 0 {
            return false;
        }
        // SAFETY: signal 0 checks whether any process still belongs to process group `pgid`
        // without delivering a signal.
        let rc = unsafe { libc::kill(-pgid, 0) };
        if rc == 0 {
            true
        } else {
            std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
        }
    }

    /// Terminates the entire Unix process group: sends `SIGTERM` to `-pgid`, waits up to
    /// `grace_ms` for both the direct child and all descendants to exit, then escalates to
    /// `SIGKILL` against `-pgid` and reaps the child.
    pub async fn terminate_process_tree(
        child: &mut Child,
        guard: &mut ProcessTreeGuard,
        grace_ms: u64,
    ) {
        let Some(pgid) = guard.pgid else {
            let _ = child.kill().await;
            let _ = child.wait().await;
            return;
        };

        tracing::debug!(pgid, grace_ms, "sending SIGTERM to harness process group");
        if let Err(err) = send_signal_to_group(pgid, libc::SIGTERM) {
            tracing::warn!(pgid, error = %err, "failed to send SIGTERM to process group");
        }

        let deadline = Instant::now() + Duration::from_millis(grace_ms);
        let child_exited_gracefully = tokio::time::timeout_at(deadline, child.wait())
            .await
            .is_ok();

        if child_exited_gracefully {
            while is_process_group_alive(pgid) && Instant::now() < deadline {
                sleep(Duration::from_millis(POLL_INTERVAL_MS)).await;
            }
        }

        if !child_exited_gracefully || is_process_group_alive(pgid) {
            tracing::debug!(pgid, "escalating harness process group cleanup to SIGKILL");
            if let Err(err) = send_signal_to_group(pgid, libc::SIGKILL) {
                tracing::warn!(pgid, error = %err, "failed to send SIGKILL to process group");
            }
            if !child_exited_gracefully {
                let _ = child.kill().await;
                let _ = child.wait().await;
            }

            let settle_deadline = Instant::now() + Duration::from_millis(POST_KILL_SETTLE_MS);
            while is_process_group_alive(pgid) && Instant::now() < settle_deadline {
                sleep(Duration::from_millis(POLL_INTERVAL_MS)).await;
            }
        }

        guard.disarm();
    }

    /// Returns `true` if the OS reports that a process with `pid` currently exists.
    #[must_use]
    pub fn is_process_alive(pid: u32) -> bool {
        let Ok(pid_t) = libc::pid_t::try_from(pid) else {
            return false;
        };
        if pid_t <= 0 {
            return false;
        }
        // SAFETY: `libc::kill` with signal 0 queries process existence without sending a signal.
        let rc = unsafe { libc::kill(pid_t, 0) };
        if rc == 0 {
            true
        } else {
            std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
        }
    }

    #[cfg(target_os = "macos")]
    fn c_chars_to_basename(chars: &[libc::c_char]) -> Option<String> {
        let bytes: Vec<u8> = chars
            .iter()
            .copied()
            .take_while(|&c| c != 0)
            .map(|c| c.to_ne_bytes()[0])
            .collect();
        super::extract_basename(&String::from_utf8_lossy(&bytes))
    }

    /// Reads OS process identity (`pid`, `pgid`, creation `start_token`, and executable basename)
    /// without inspecting process arguments or environment variables (hard constraint 2).
    #[must_use]
    pub fn inspect_process_identity(pid: u32) -> Option<flow_contracts::OsProcessIdentity> {
        let pid_t = libc::pid_t::try_from(pid).ok().filter(|&p| p > 0)?;

        #[cfg(target_os = "macos")]
        {
            // SAFETY: `proc_bsdinfo` is a plain C POD struct initialized to zero bytes.
            let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
            let info_size =
                libc::c_int::try_from(std::mem::size_of::<libc::proc_bsdinfo>()).ok()?;
            // SAFETY: `info` has `info_size` writable bytes; `PROC_PIDTBSDINFO` reads kernel BSD
            // metadata only and never touches `KERN_PROCARGS2`, CLI args, or process env.
            let ret = unsafe {
                libc::proc_pidinfo(
                    pid_t,
                    libc::PROC_PIDTBSDINFO,
                    0,
                    (&raw mut info).cast(),
                    info_size,
                )
            };
            if ret < info_size {
                let is_eperm = std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM);
                return is_eperm.then(|| super::unknown_identity(pid));
            }
            if info.pbi_status == 5 {
                return None;
            }
            let mut path_buf = [0_u8; 4096];
            // SAFETY: `path_buf` has 4096 writable bytes; queries executable vnode path only.
            let path_len = unsafe { libc::proc_pidpath(pid_t, path_buf.as_mut_ptr().cast(), 4096) };
            let executable = usize::try_from(path_len)
                .ok()
                .filter(|&len| len > 0)
                .and_then(|len| {
                    let slice = &path_buf[..len.min(path_buf.len())];
                    let trimmed = slice.split(|&b| b == 0).next().unwrap_or(slice);
                    super::extract_basename(&String::from_utf8_lossy(trimmed))
                })
                .or_else(|| c_chars_to_basename(&info.pbi_name))
                .or_else(|| c_chars_to_basename(&info.pbi_comm));
            let ms = info
                .pbi_start_tvsec
                .saturating_mul(1_000)
                .saturating_add(info.pbi_start_tvusec / 1_000);
            Some(flow_contracts::OsProcessIdentity {
                pid,
                pgid: Some(info.pbi_pgid),
                start_token: Some(format!(
                    "{}.{:06}",
                    info.pbi_start_tvsec, info.pbi_start_tvusec
                )),
                started_at_utc_ms: i64::try_from(ms).ok(),
                executable,
            })
        }

        #[cfg(target_os = "linux")]
        {
            let stat_contents = match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
                Ok(text) => text,
                Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => {
                    return is_process_alive(pid).then(|| super::unknown_identity(pid));
                }
                Err(_) => return None,
            };
            let exe_name = std::fs::read_link(format!("/proc/{pid}/exe"))
                .ok()
                .and_then(|p| p.file_name().map(|f| f.to_string_lossy().into_owned()));
            super::parse_linux_proc_stat(pid, &stat_contents, exe_name.as_deref())
        }

        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        {
            None
        }
    }

    async fn await_group_exit(pgid: u32, pgid_t: libc::pid_t, timeout_ms: u64) {
        let deadline = Instant::now() + Duration::from_millis(timeout_ms);
        while is_process_group_alive(pgid_t) && Instant::now() < deadline {
            if inspect_process_identity(pgid).is_none() && send_signal_to_group(pgid_t, 0).is_err()
            {
                break;
            }
            sleep(Duration::from_millis(POLL_INTERVAL_MS)).await;
        }
    }

    /// Terminates a verified Unix process group (`-pgid`) with `SIGTERM` followed by `SIGKILL`
    /// after `grace_ms`, refusing reserved PGIDs and the caller's own process group.
    pub async fn terminate_process_group(pgid: u32, grace_ms: u64) -> std::io::Result<()> {
        let pgid_t = libc::pid_t::try_from(pgid)
            .ok()
            .filter(|&p| p > 1)
            .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid pgid"))?;
        // SAFETY: `getpgrp` has no preconditions and returns the caller's process group ID.
        if pgid_t == unsafe { libc::getpgrp() } {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "refusing to terminate caller process group",
            ));
        }
        if !is_process_group_alive(pgid_t) {
            return Ok(());
        }
        let check_signal = |res: std::io::Result<()>| match res {
            Ok(()) => Ok(true),
            Err(e)
                if e.raw_os_error() == Some(libc::EPERM)
                    && inspect_process_identity(pgid).is_none() =>
            {
                Ok(false)
            }
            Err(e) => Err(e),
        };
        if !check_signal(send_signal_to_group(pgid_t, libc::SIGTERM))? {
            return Ok(());
        }
        await_group_exit(pgid, pgid_t, grace_ms).await;
        if is_process_group_alive(pgid_t)
            && check_signal(send_signal_to_group(pgid_t, libc::SIGKILL))?
        {
            await_group_exit(pgid, pgid_t, POST_KILL_SETTLE_MS).await;
        }
        Ok(())
    }
}

#[cfg(windows)]
mod imp {
    use std::time::Duration;

    use tokio::process::Child;
    use windows_sys::Win32::{
        Foundation::{CloseHandle, FILETIME, HANDLE, STILL_ACTIVE},
        System::{
            JobObjects::{
                AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
                JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
                SetInformationJobObject, TerminateJobObject,
            },
            Threading::{
                GetExitCodeProcess, GetProcessTimes, OpenProcess,
                PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_QUOTA, PROCESS_TERMINATE,
                QueryFullProcessImageNameW, TerminateProcess,
            },
        },
    };

    /// OS handle wrapping a Windows Job Object configured with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`.
    #[derive(Debug)]
    pub struct ProcessTreeGuard {
        /// Stored as `usize` so the guard remains `Send + Sync` across async await points.
        job_handle: Option<usize>,
    }

    impl ProcessTreeGuard {
        /// Creates a Windows Job Object with `KILL_ON_JOB_CLOSE` and assigns `child` to it.
        ///
        /// # Errors
        /// Returns an I/O error if Job Object creation, configuration, or assignment fails.
        pub fn attach(child: &Child) -> std::io::Result<Self> {
            // SAFETY: Null security attributes and null name create an anonymous Job Object.
            let job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
            if job.is_null() {
                return Err(std::io::Error::last_os_error());
            }

            let mut guard = Self {
                job_handle: Some(job as usize),
            };

            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let info_len =
                u32::try_from(std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>())
                    .map_err(|_| {
                        std::io::Error::new(
                            std::io::ErrorKind::InvalidInput,
                            "JOBOBJECT_EXTENDED_LIMIT_INFORMATION size exceeds u32",
                        )
                    })?;

            // SAFETY: `job` is a valid Job Object handle and `info` is valid for `info_len` bytes.
            let configured = unsafe {
                SetInformationJobObject(
                    job,
                    JobObjectExtendedLimitInformation,
                    (&raw const info).cast(),
                    info_len,
                )
            };
            if configured == 0 {
                let err = std::io::Error::last_os_error();
                guard.close_handle();
                return Err(err);
            }

            let mut owned_process_handle: Option<HANDLE> = None;
            let process_handle = if let Some(raw) = child.raw_handle() {
                raw
            } else if let Some(pid) = child.id() {
                // SAFETY: Opens the spawned child process handle for Job Object assignment.
                let opened = unsafe { OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, 0, pid) };
                if opened.is_null() {
                    let err = std::io::Error::last_os_error();
                    guard.close_handle();
                    return Err(err);
                }
                owned_process_handle = Some(opened);
                opened
            } else {
                guard.close_handle();
                return Ok(guard);
            };

            // SAFETY: Both `job` and `process_handle` are valid kernel handles.
            let assigned = unsafe { AssignProcessToJobObject(job, process_handle) };
            if let Some(opened) = owned_process_handle {
                // SAFETY: `opened` was returned by `OpenProcess` above and is closed once.
                unsafe {
                    CloseHandle(opened);
                }
            }

            if assigned == 0 {
                let err = std::io::Error::last_os_error();
                guard.close_handle();
                return Err(err);
            }

            Ok(guard)
        }

        /// Closes the Job Object handle cleanly after normal process exit.
        pub fn disarm(&mut self) {
            self.close_handle();
        }

        fn terminate_and_close(&mut self) {
            if let Some(raw) = self.job_handle.take() {
                let job = raw as HANDLE;
                // SAFETY: `job` is an owned valid Job Object handle closed immediately below.
                unsafe {
                    TerminateJobObject(job, 1);
                    CloseHandle(job);
                }
            }
        }

        fn close_handle(&mut self) {
            if let Some(raw) = self.job_handle.take() {
                let job = raw as HANDLE;
                // SAFETY: `job` is an owned valid Job Object handle closed exactly once.
                unsafe {
                    CloseHandle(job);
                }
            }
        }
    }

    impl Drop for ProcessTreeGuard {
        fn drop(&mut self) {
            self.close_handle();
        }
    }

    /// Terminates the Windows process tree by requesting child shutdown, waiting up to `grace_ms`,
    /// and terminating + closing the Job Object so all descendants exit with zero orphans.
    pub async fn terminate_process_tree(
        child: &mut Child,
        guard: &mut ProcessTreeGuard,
        grace_ms: u64,
    ) {
        let _ = child.start_kill();
        let _ = tokio::time::timeout(Duration::from_millis(grace_ms), child.wait()).await;
        guard.terminate_and_close();
        let _ = child.wait().await;
    }

    /// Returns `true` if Windows reports that process `pid` is still active.
    #[must_use]
    pub fn is_process_alive(pid: u32) -> bool {
        // SAFETY: Queries read-only exit status for `pid` and closes the handle immediately.
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if handle.is_null() {
            return false;
        }
        let mut exit_code: u32 = 0;
        // SAFETY: `handle` is valid and `exit_code` points to initialized writable stack memory.
        let ok = unsafe { GetExitCodeProcess(handle, &raw mut exit_code) };
        // SAFETY: `handle` is closed exactly once.
        unsafe {
            CloseHandle(handle);
        }
        ok != 0 && exit_code == STILL_ACTIVE.cast_unsigned()
    }

    #[must_use]
    pub fn inspect_process_identity(pid: u32) -> Option<flow_contracts::OsProcessIdentity> {
        if pid == 0 {
            return None;
        }
        // SAFETY: Opens read-only limited process query handle and closes it before return.
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if handle.is_null() {
            return None;
        }
        let mut exit_code: u32 = 0;
        let (mut creation, mut exited, mut kernel, mut user) = (
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
        );
        let (mut name_buf, mut name_len) = ([0_u16; 2048], 2048_u32);
        // SAFETY: `handle` is valid and all out-pointers reference initialized stack storage.
        let (status_ok, times_ok, image_ok) = unsafe {
            (
                GetExitCodeProcess(handle, &raw mut exit_code),
                GetProcessTimes(
                    handle,
                    &raw mut creation,
                    &raw mut exited,
                    &raw mut kernel,
                    &raw mut user,
                ),
                QueryFullProcessImageNameW(handle, 0, name_buf.as_mut_ptr(), &raw mut name_len),
            )
        };
        // SAFETY: `handle` is closed exactly once.
        unsafe { CloseHandle(handle) };
        if status_ok == 0 || exit_code != STILL_ACTIVE.cast_unsigned() || times_ok == 0 {
            return None;
        }
        let ticks = (u64::from(creation.dwHighDateTime) << 32) | u64::from(creation.dwLowDateTime);
        let started_at_utc_ms = ticks
            .checked_sub(116_444_736_000_000_000)
            .and_then(|ns| i64::try_from(ns / 10_000).ok());
        let executable = (image_ok != 0 && name_len > 0).then(|| {
            let len = usize::try_from(name_len).unwrap_or(0).min(name_buf.len());
            String::from_utf16_lossy(&name_buf[..len])
        });
        Some(flow_contracts::OsProcessIdentity {
            pid,
            pgid: None,
            start_token: Some(ticks.to_string()),
            started_at_utc_ms,
            executable: executable.as_deref().and_then(super::extract_basename),
        })
    }

    pub async fn terminate_process_group(pid: u32, _grace_ms: u64) -> std::io::Result<()> {
        if pid <= 4 || pid == std::process::id() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("refusing to terminate process {pid}"),
            ));
        }
        // SAFETY: Opens target process strictly for termination and closes handle immediately.
        let handle = unsafe { OpenProcess(PROCESS_TERMINATE, 0, pid) };
        if handle.is_null() {
            return if is_process_alive(pid) {
                Err(std::io::Error::last_os_error())
            } else {
                Ok(())
            };
        }
        // SAFETY: `handle` is valid and closed exactly once immediately after `TerminateProcess`.
        let terminated = unsafe {
            let ok = TerminateProcess(handle, 1);
            let err = std::io::Error::last_os_error();
            CloseHandle(handle);
            (ok, err)
        };
        if terminated.0 == 0 && is_process_alive(pid) {
            return Err(terminated.1);
        }
        Ok(())
    }
}

pub use imp::{
    ProcessTreeGuard, inspect_process_identity, is_process_alive, terminate_process_group,
    terminate_process_tree,
};

/// Keeps the computer awake while it lives (`caffeinate` on macOS, `systemd-inhibit` on Linux),
/// in its own process group. Both end by themselves when the daemon ends.
#[cfg(unix)]
struct HostKeepAwake(std::process::Child);

#[cfg(unix)]
impl flow_contracts::KeepAwakeGuard for HostKeepAwake {}

#[cfg(unix)]
impl Drop for HostKeepAwake {
    fn drop(&mut self) {
        if let Ok(pgid) = libc::pid_t::try_from(self.0.id()) {
            let _ = imp::send_signal_to_group(pgid, libc::SIGKILL);
        }
        let _ = self.0.wait();
    }
}

/// [`flow_contracts::PlatformServices::keep_awake`] on this computer: the computer may sleep
/// again once the guard is dropped.
///
/// # Errors
/// The OS has no keep-awake command here, or it could not be started.
pub fn keep_awake() -> flow_contracts::ContractResult<Box<dyn flow_contracts::KeepAwakeGuard>> {
    let unsupported = || flow_contracts::ContractError::Other("keep-awake is not supported".into());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let pid = std::process::id().to_string();
        let mut cmd = if cfg!(target_os = "macos") {
            let mut cmd = std::process::Command::new("caffeinate");
            cmd.args(["-i", "-w", &pid]);
            cmd
        } else if cfg!(target_os = "linux") {
            let mut cmd = std::process::Command::new("systemd-inhibit");
            let why = "--why=A Prometheon session is running";
            cmd.args(["--what=idle:sleep", "--who=Prometheon", why, "tail"]);
            cmd.args([format!("--pid={pid}").as_str(), "-f", "/dev/null"]);
            cmd
        } else {
            return Err(unsupported());
        };
        cmd.process_group(0).stdin(std::process::Stdio::null());
        cmd.stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        let child = cmd
            .spawn()
            .map_err(|err| flow_contracts::ContractError::Other(err.to_string()))?;
        Ok(Box::new(HostKeepAwake(child)))
    }
    #[cfg(not(unix))]
    Err(unsupported())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{process::Stdio, time::Duration};
    use tokio::time::{Instant, sleep};

    #[test]
    fn linux_proc_stat_parser_extracts_identity_and_ignores_zombies() {
        let running = "4242 (my worker) S 1 4242 4242 0 -1 4194304 10 0 0 0 1 2 0 0 20 0 1 0 987654321 1234 56\n";
        let got = parse_linux_proc_stat(4242, running, None);
        assert_eq!(
            got,
            Some(flow_contracts::OsProcessIdentity {
                pid: 4242,
                pgid: Some(4242),
                start_token: Some("987654321".to_owned()),
                started_at_utc_ms: None,
                executable: Some("my worker".to_owned()),
            })
        );

        let truncated = "77 (long-binary-nam) S 1 77 77 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 555 0 0\n";
        assert_eq!(
            parse_linux_proc_stat(77, truncated, Some("/opt/bin/long-binary-name-cli"))
                .and_then(|id| id.executable),
            Some("long-binary-name-cli".to_owned())
        );

        let zombie = "4242 (sh) Z 1 4242 4242 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 987654321 0 0\n";
        assert_eq!(parse_linux_proc_stat(4242, zombie, None), None);
    }

    #[tokio::test]
    async fn process_identity_test() -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempfile::TempDir::new()?;
        let descendant_pid_file = tmp.path().join("descendant.pid");
        let sentinel_env = "FLOW_IDENTITY_ENV_NEVER_INSPECTED_VALUE_9182";

        let mut cmd = if cfg!(windows) {
            let mut c = Command::new("cmd");
            c.args(["/C", "ping -n 30 127.0.0.1 >NUL"]);
            c
        } else {
            let mut c = Command::new("sh");
            c.args([
                "-c",
                &format!(
                    "sleep 30 & echo $! > '{}' && wait",
                    descendant_pid_file.display()
                ),
            ]);
            c
        };
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .env("FLOW_IDENTITY_SENTINEL", sentinel_env);
        configure_process_group(&mut cmd);

        let mut child = cmd.spawn()?;
        let mut _guard = ProcessTreeGuard::attach(&child)?;
        let leader_pid = child.id().ok_or("missing spawned child pid")?;

        let mut descendant_pid = None;
        if !cfg!(windows) {
            let deadline = Instant::now() + Duration::from_secs(3);
            while Instant::now() < deadline {
                if let Ok(raw) = std::fs::read_to_string(&descendant_pid_file)
                    && let Ok(parsed) = raw.trim().parse::<u32>()
                {
                    descendant_pid = Some(parsed);
                    break;
                }
                sleep(Duration::from_millis(10)).await;
            }
            assert!(descendant_pid.is_some(), "descendant pid was not recorded");
        }

        let identity =
            inspect_process_identity(leader_pid).ok_or("expected live process identity")?;
        assert_eq!(identity.pid, leader_pid);
        assert!(
            identity
                .start_token
                .as_deref()
                .is_some_and(|tok| !tok.is_empty()),
            "missing start_token: {identity:?}"
        );
        assert!(
            identity
                .executable
                .as_deref()
                .is_some_and(|exe| !exe.contains('/') && !exe.contains('\\')),
            "expected command basename only, got: {identity:?}"
        );
        let serialized = serde_json::to_string(&identity)?;
        assert!(
            !serialized.contains(sentinel_env) && !serialized.contains("FLOW_IDENTITY_SENTINEL"),
            "identity must never include environment data: {serialized}"
        );
        assert_eq!(inspect_process_identity(leader_pid), Some(identity.clone()));

        #[cfg(unix)]
        {
            assert_eq!(identity.pgid, Some(leader_pid));
            assert!(
                matches!(
                    identity.executable.as_deref(),
                    Some("sh" | "bash" | "dash" | "zsh")
                ),
                "unexpected shell basename: {:?}",
                identity.executable
            );
            if let Some(sub_pid) = descendant_pid {
                let exec_deadline = Instant::now() + Duration::from_secs(2);
                let sub_id = loop {
                    let current =
                        inspect_process_identity(sub_pid).ok_or("expected descendant identity")?;
                    if current.executable.as_deref() == Some("sleep")
                        || Instant::now() >= exec_deadline
                    {
                        break current;
                    }
                    sleep(Duration::from_millis(10)).await;
                };
                assert_eq!(sub_id.pgid, Some(leader_pid));
                assert_ne!(sub_id.pgid, Some(sub_pid));
                assert_eq!(sub_id.executable.as_deref(), Some("sleep"));
            }
            assert!(terminate_process_group(0, 50).await.is_err());
            assert!(terminate_process_group(1, 50).await.is_err());
            // SAFETY: getpgrp has no preconditions and always succeeds on Unix.
            let own_pgrp = u32::try_from(unsafe { libc::getpgrp() })?;
            assert!(terminate_process_group(own_pgrp, 50).await.is_err());
        }

        terminate_process_group(leader_pid, 100).await?;
        let _ = child.wait().await;
        _guard.disarm();

        let deadline = Instant::now() + Duration::from_secs(2);
        while is_process_alive(leader_pid) && Instant::now() < deadline {
            sleep(Duration::from_millis(10)).await;
        }
        assert!(!is_process_alive(leader_pid));
        assert_eq!(inspect_process_identity(leader_pid), None);
        if let Some(sub_pid) = descendant_pid {
            while is_process_alive(sub_pid) && Instant::now() < deadline {
                sleep(Duration::from_millis(10)).await;
            }
            assert!(!is_process_alive(sub_pid), "descendant process leaked");
        }
        Ok(())
    }
}
