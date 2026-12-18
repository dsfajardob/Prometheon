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
}

#[cfg(windows)]
mod imp {
    use std::time::Duration;

    use tokio::process::Child;
    use windows_sys::Win32::{
        Foundation::{CloseHandle, HANDLE, STILL_ACTIVE},
        System::{
            JobObjects::{
                AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
                JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
                SetInformationJobObject, TerminateJobObject,
            },
            Threading::{
                GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
                PROCESS_SET_QUOTA, PROCESS_TERMINATE,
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
}

pub use imp::{ProcessTreeGuard, is_process_alive, terminate_process_tree};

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
