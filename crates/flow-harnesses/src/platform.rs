#![deny(unsafe_op_in_unsafe_fn)]

use std::{collections::BTreeSet, path::PathBuf};

use flow_contracts::{
    CapabilityAvailability, ContractError, ContractResult, HostTool, KeepAwakeGuard, OpenOutcome,
    OpenRequest, PlatformCapabilities, PlatformCapability, PlatformCapabilityReport,
    PlatformServices, ProcessTree,
};
use tokio::process::Command;

/// The methods every backend shares, written into its `impl PlatformServices`: the process
/// tree, opening through its own `open`, and the probes of [`paths`].
macro_rules! shared_platform_methods {
    () => {
        fn isolate(&self, command: &mut std::process::Command) {
            $crate::platform::isolate_command(command);
        }
        fn adopt(&self, pid: u32) -> ContractResult<Box<dyn flow_contracts::ProcessTree>> {
            $crate::platform::adopt_tree(pid)
        }
        fn open_path(&self, path: &std::path::Path) -> ContractResult<()> {
            let path = path.to_path_buf();
            $crate::platform::opened(self.open(&OpenRequest::Path { path }))
        }
        fn open_url(&self, url: &str) -> ContractResult<()> {
            $crate::platform::opened(self.open(&OpenRequest::Url { url: url.into() }))
        }
        fn os_data_dir(&self) -> Option<std::path::PathBuf> {
            $crate::platform::paths::os_data_dir()
        }
        fn home_dir(&self) -> Option<std::path::PathBuf> {
            $crate::platform::paths::home_dir()
        }
        fn is_writable_dir(&self, dir: &std::path::Path) -> ContractResult<bool> {
            Ok($crate::platform::paths::is_writable_dir(dir)?)
        }
        fn is_executable(&self, path: &std::path::Path) -> ContractResult<bool> {
            Ok($crate::platform::paths::is_executable(path)?)
        }
    };
}

#[forbid(unsafe_code)]
pub mod fake;
#[forbid(unsafe_code)]
#[cfg(any(windows, test))]
pub(crate) mod ico;
#[forbid(unsafe_code)]
#[cfg(any(all(unix, not(target_os = "macos")), all(test, unix)))]
mod linux;
#[forbid(unsafe_code)]
#[cfg(any(target_os = "macos", all(test, unix)))]
mod macos;
#[forbid(unsafe_code)]
pub mod paths;
#[cfg(windows)]
mod windows;

/// Maximum theme application icon file size accepted for OS icon sync (4 MiB).
#[cfg(any(windows, all(unix, not(target_os = "macos")), test))]
pub(crate) const MAX_ICON_PNG_BYTES: usize = 4 * 1024 * 1024;

#[cfg(any(all(unix, not(target_os = "macos")), test))]
const PNG_MAGIC: &[u8; 8] = b"\x89PNG\r\n\x1a\n";

/// Returns `true` when `bytes` begins with the 8-byte PNG file signature.
#[cfg(any(all(unix, not(target_os = "macos")), test))]
pub(crate) fn is_png_signature(bytes: &[u8]) -> bool {
    bytes.starts_with(PNG_MAGIC)
}

/// Reads a regular, non-symlink file into memory with a strict byte cap.
///
/// On Unix this opens with `O_NOFOLLOW | O_NONBLOCK` to avoid symlink-swap TOCTOU races and
/// blocking on FIFOs, then verifies `file.metadata()?.is_file()` on the opened descriptor.
#[cfg(any(windows, all(unix, not(target_os = "macos")), test))]
pub(crate) fn read_bounded_regular_file(
    path: &std::path::Path,
    max_bytes: usize,
) -> ContractResult<Vec<u8>> {
    use std::io::Read as _;

    #[cfg(unix)]
    let file = {
        use std::os::unix::fs::OpenOptionsExt as _;
        std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)
            .map_err(|err| {
                if err.raw_os_error() == Some(libc::ELOOP) {
                    ContractError::InvalidInput("theme app icon must be a regular file".to_owned())
                } else {
                    ContractError::Io(err)
                }
            })?
    };

    #[cfg(not(unix))]
    let file = {
        let meta = std::fs::symlink_metadata(path)?;
        if meta.file_type().is_symlink() || !meta.is_file() {
            return Err(ContractError::InvalidInput(
                "theme app icon must be a regular file".to_owned(),
            ));
        }
        std::fs::File::open(path)?
    };

    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(ContractError::InvalidInput(
            "theme app icon must be a regular file".to_owned(),
        ));
    }
    let cap = u64::try_from(max_bytes).unwrap_or(u64::MAX);
    if meta.len() > cap {
        return Err(ContractError::InvalidInput(format!(
            "theme app icon exceeds {max_bytes} bytes"
        )));
    }
    let mut bytes = Vec::new();
    file.take(cap.saturating_add(1)).read_to_end(&mut bytes)?;
    if bytes.len() > max_bytes {
        return Err(ContractError::InvalidInput(format!(
            "theme app icon exceeds {max_bytes} bytes"
        )));
    }
    Ok(bytes)
}

#[cfg(any(windows, all(unix, not(target_os = "macos")), test))]
static ATOMIC_TEMP_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Writes `bytes` to a unique sibling temp file (`create_new`), flushes to disk (`sync_all`),
/// and atomically renames it into place at `dest`, removing the temp file on any error.
#[cfg(any(windows, all(unix, not(target_os = "macos")), test))]
pub(crate) fn write_file_atomically(dest: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;

    let parent = dest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| std::path::Path::new("."));
    let file_name = dest
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("prometheon-icon");
    let seq = ATOMIC_TEMP_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = parent.join(format!(".{file_name}.tmp.{}.{seq}", std::process::id()));

    let write_res = (|| -> std::io::Result<()> {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&tmp, dest)?;
        Ok(())
    })();
    if write_res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    write_res
}

/// Disables OS application icon updates when set to `"1"` or `"true"`.
pub const DISABLE_OS_ICON_SYNC_ENV: &str = "PROMETHEON_DISABLE_OS_ICON_SYNC";

/// Overrides macOS `.app` bundle discovery for OS application icon sync when non-empty.
pub const APP_BUNDLE_PATH_ENV: &str = "PROMETHEON_APP_BUNDLE_PATH";

pub(crate) fn is_os_icon_sync_disabled(env: &impl Fn(&str) -> Option<std::ffi::OsString>) -> bool {
    env(DISABLE_OS_ICON_SYNC_ENV)
        .and_then(|value| value.into_string().ok())
        .is_some_and(|raw| {
            let trimmed = raw.trim();
            trimmed == "1" || trimmed.eq_ignore_ascii_case("true")
        })
}

#[cfg(unix)]
pub(crate) fn touch_modified(path: &std::path::Path) {
    if let Ok(file) = std::fs::File::open(path) {
        let _ = file.set_modified(std::time::SystemTime::now());
    }
}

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

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn unknown_identity(pid: u32) -> flow_contracts::OsProcessIdentity {
    flow_contracts::OsProcessIdentity {
        pid,
        pgid: None,
        start_token: None,
        started_at_utc_ms: None,
        executable: None,
    }
}

/// The most processes one listing of a run returns; [`RunProcessList::more`] counts the rest.
/// It is above the process watch's default `max_per_run` (200), so a watch at its bound still
/// sees every process it keeps.
pub const RUN_PROCESSES_LISTED_MAX: usize = 256;

/// The most pids one listing takes from the OS before it sorts and cuts (4 KB of pids on macOS,
/// 8 KB on Windows); a run with more at one moment has `more` as a lower bound. Linux has no
/// such bound: it reads the `stat` of every process on the machine and keeps the run's.
#[cfg(any(target_os = "macos", windows, test))]
const RUN_PROCESSES_SCANNED_MAX: usize = 1024;

/// One process of a run, as the OS gives it WITHOUT its arguments or its environment: nothing
/// here was read from a command line, so nothing here can hold one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunProcess {
    pub pid: u32,
    /// `None` on Windows (a Job Object does not give it) and for a macOS group member this user
    /// may not read, listed with its pid alone. A process that cannot be read is left out on
    /// Linux and Windows, and on macOS outside the group.
    pub parent_pid: Option<u32>,
    /// The same text [`inspect_process_identity`] gives for this pid, which tells the process
    /// from a later one with the same pid.
    pub start_token: Option<String>,
    /// When it was created, on macOS and Windows; `None` on Linux.
    pub started_at_utc_ms: Option<i64>,
    /// The executable's file name (on Linux `comm` when the `exe` link cannot be read), never
    /// with a folder and never taken from the arguments; without control characters, at most
    /// [`flow_contracts::PROCESS_COMMAND_MAX_CHARS`] characters. `None` for a process listed with
    /// its pid alone, or when Windows refuses the image path.
    pub program: Option<String>,
    /// The run's cleanup ends it: a member of the run's process group (Unix) or Job Object
    /// (Windows). `false` for a descendant that moved to a group of its own, which outlives it.
    pub in_run_group: bool,
}

/// One listing of a run's processes: oldest first, at most [`RUN_PROCESSES_LISTED_MAX`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RunProcessList {
    pub processes: Vec<RunProcess>,
    /// The processes of the run beyond the bound: counted, not listed.
    pub more: u32,
}

impl RunProcess {
    fn from_identity(
        identity: flow_contracts::OsProcessIdentity,
        parent_pid: Option<u32>,
        in_run_group: bool,
    ) -> Self {
        Self {
            pid: identity.pid,
            parent_pid,
            start_token: identity.start_token,
            started_at_utc_ms: identity.started_at_utc_ms,
            program: identity.executable,
            in_run_group,
        }
    }
}

/// Pure. Oldest first (start time, then a numeric start token, then pid), cut at
/// [`RUN_PROCESSES_LISTED_MAX`]; `unseen` counts processes the OS reported but did not hand over.
/// The one way out of every OS's listing, so each `program` is made printable and bounded here.
fn bounded_listing(mut processes: Vec<RunProcess>, unseen: usize) -> RunProcessList {
    processes.sort_by_key(|p| {
        let ticks = p.start_token.as_deref().and_then(|t| t.parse::<u64>().ok());
        (p.started_at_utc_ms, ticks, p.pid)
    });
    let cut = processes.len().saturating_sub(RUN_PROCESSES_LISTED_MAX);
    processes.truncate(RUN_PROCESSES_LISTED_MAX);
    for process in &mut processes {
        let name = process.program.take().unwrap_or_default();
        let printable = name.chars().filter(|c| !c.is_control());
        let name: String = printable
            .take(flow_contracts::PROCESS_COMMAND_MAX_CHARS)
            .collect();
        process.program = (!name.is_empty()).then_some(name);
    }
    RunProcessList {
        processes,
        more: u32::try_from(cut.saturating_add(unseen)).unwrap_or(u32::MAX),
    }
}

/// Pure. Whether the run's group id still names the run: no live process has it (the leader
/// ended, its group may live on), or the live one has the start token read at attach.
#[cfg(any(unix, test))]
fn still_the_run(
    live: Option<&flow_contracts::OsProcessIdentity>,
    token_at_attach: Option<&str>,
) -> bool {
    live.is_none_or(|now| {
        now.start_token.is_some() && now.start_token.as_deref() == token_at_attach
    })
}

/// Pure. The name of a Linux process: the file name of its `exe` link without the ` (deleted)`
/// the kernel adds once the file was replaced; `comm` only when the link cannot be read, as a
/// process sets `comm` itself (npm puts its arguments there). A script reads as its interpreter.
#[cfg(any(target_os = "linux", test))]
fn linux_program(comm: Option<String>, exe: Option<&str>) -> Option<String> {
    exe.map(|path| path.strip_suffix(" (deleted)").unwrap_or(path))
        .and_then(extract_basename)
        .or(comm)
}

#[cfg(any(target_os = "linux", test))]
fn parse_linux_proc_stat(
    pid: u32,
    stat_contents: &[u8],
    exe_basename: Option<&str>,
) -> Option<flow_contracts::OsProcessIdentity> {
    parse_linux_stat_row(pid, stat_contents, exe_basename).map(|(identity, _)| identity)
}

/// Pure. One `/proc/<pid>/stat` file as the identity and the parent pid; `None` for a zombie,
/// a process that is ending, or a cut line. Bytes, as the kernel cuts `comm` at 15 bytes, inside
/// a character if need be: the cut is replaced, the process kept.
#[cfg(any(target_os = "linux", test))]
fn parse_linux_stat_row(
    pid: u32,
    stat_contents: &[u8],
    exe_basename: Option<&str>,
) -> Option<(flow_contracts::OsProcessIdentity, u32)> {
    let stat_contents = String::from_utf8_lossy(stat_contents);
    let (open_paren, close_paren) = (stat_contents.find('(')?, stat_contents.rfind(')')?);
    if close_paren <= open_paren || stat_contents[..open_paren].trim().parse::<u32>().ok()? != pid {
        return None;
    }
    let comm = stat_contents[open_paren + 1..close_paren].trim();
    let mut fields = stat_contents[close_paren + 1..].split_whitespace();
    if matches!(fields.next()?, "Z" | "X" | "x") {
        return None;
    }
    let ppid: u32 = fields.next()?.parse().ok()?;
    let pgid: u32 = fields.next()?.parse().ok()?;
    let start_ticks = fields
        .nth(16)
        .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))?;
    let identity = flow_contracts::OsProcessIdentity {
        pid,
        pgid: Some(pgid),
        start_token: Some(start_ticks.to_owned()),
        started_at_utc_ms: None,
        executable: linux_program(extract_basename(comm), exe_basename),
    };
    Some((identity, ppid))
}

/// Pure. The run's rows of a whole process table: the members of group `pgid`, `root` and
/// every descendant of either through the parent pids.
#[cfg(any(target_os = "linux", all(test, unix)))]
fn select_run_rows(
    rows: Vec<(flow_contracts::OsProcessIdentity, u32)>,
    root: u32,
    pgid: u32,
) -> Vec<RunProcess> {
    let mut children_by_ppid: std::collections::HashMap<u32, Vec<usize>> =
        std::collections::HashMap::with_capacity(rows.len());
    let mut keep = vec![false; rows.len()];
    let mut parents = Vec::new();
    for (idx, (id, ppid)) in rows.iter().enumerate() {
        children_by_ppid.entry(*ppid).or_default().push(idx);
        if id.pid == root || id.pgid == Some(pgid) {
            keep[idx] = true;
            parents.push(id.pid);
        }
    }
    parents.push(root);
    while let Some(parent) = parents.pop() {
        if let Some(child_indices) = children_by_ppid.get(&parent) {
            for &idx in child_indices {
                if !keep[idx] {
                    keep[idx] = true;
                    parents.push(rows[idx].0.pid);
                }
            }
        }
    }
    rows.into_iter()
        .zip(keep)
        .filter(|(_, kept)| *kept)
        .map(|((id, ppid), _)| {
            let in_group = id.pgid == Some(pgid);
            RunProcess::from_identity(id, Some(ppid), in_group)
        })
        .collect()
}

/// Linux: the run's processes from a `/proc` table (`proc_dir` is `/proc`; a test gives a
/// folder of its own). Only `<pid>/stat` of each process and `<pid>/exe` of a kept one are
/// read: never `cmdline` and never `environ`, which alone hold arguments and environment.
#[cfg(any(target_os = "linux", all(test, unix)))]
fn list_linux_run(proc_dir: &std::path::Path, root: u32, pgid: u32) -> RunProcessList {
    let Ok(entries) = std::fs::read_dir(proc_dir) else {
        return RunProcessList::default();
    };
    let rows = entries
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let pid = entry.file_name().to_str()?.parse::<u32>().ok()?;
            let stat = std::fs::read(entry.path().join("stat")).ok()?;
            parse_linux_stat_row(pid, &stat, None)
        })
        .collect();
    let processes = select_run_rows(rows, root, pgid)
        .into_iter()
        .map(|mut process| {
            let exe = std::fs::read_link(proc_dir.join(process.pid.to_string()).join("exe")).ok();
            let exe = exe.as_deref().map(std::path::Path::to_string_lossy);
            process.program = linux_program(process.program.take(), exe.as_deref());
            process
        })
        .collect();
    bounded_listing(processes, 0)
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
        /// The child's start token at attach: tells a later process with its pid (and so the
        /// group id) from it.
        root_start_token: Option<String>,
        /// The group was ended through a shared guard: its id is never signalled or listed again.
        ended: std::sync::atomic::AtomicBool,
    }

    impl ProcessTreeGuard {
        /// Attaches a process-group guard to the spawned Unix child (`PGID == child PID`).
        ///
        /// # Errors
        /// Returns an error if the child PID exceeds `pid_t` bounds.
        pub fn attach(child: &Child) -> std::io::Result<Self> {
            Self::attach_pid(child.id())
        }

        /// [`Self::attach`] for a child known by its pid only.
        pub(crate) fn attach_pid(pid: Option<u32>) -> std::io::Result<Self> {
            let pgid = match pid {
                Some(pid) => {
                    let converted = libc::pid_t::try_from(pid).map_err(|_| {
                        std::io::Error::new(
                            std::io::ErrorKind::InvalidInput,
                            format!("child pid {pid} exceeds pid_t range"),
                        )
                    })?;
                    (converted > 1).then_some(converted)
                }
                None => None,
            };
            let root_start_token = pid
                .and_then(inspect_process_identity)
                .and_then(|identity| identity.start_token);
            Ok(Self {
                pgid,
                root_start_token,
                ended: std::sync::atomic::AtomicBool::default(),
            })
        }

        /// Disarms drop-time cleanup once the child process has exited and been reaped normally.
        pub fn disarm(&mut self) {
            self.pgid = None;
        }

        /// Ends the run's group now (`SIGKILL`) through a shared guard, once: `false`, and no
        /// signal, when it was ended or disarmed before.
        pub(crate) fn end_group(&self) -> bool {
            let ordering = std::sync::atomic::Ordering::AcqRel;
            let Some(pgid) = self.pgid.filter(|_| !self.ended.swap(true, ordering)) else {
                return false;
            };
            let _ = send_signal_to_group(pgid, libc::SIGKILL);
            true
        }

        /// [`terminate_process_tree`] through a shared guard (the process watch's looks hold one):
        /// on time whoever else holds it, and the id is never signalled after.
        pub(crate) async fn end_tree(&self, child: &mut Child, grace_ms: u64) {
            end_process_tree(child, self, grace_ms).await;
        }

        /// The processes of this run now: the members of its process group and every descendant
        /// of the child reached through parent pids (the child is the group's leader). Never
        /// another run's or user's: a whole table is filtered here, and when the child's pid now
        /// names a later process (the group ended and its id was given again) the list is empty.
        /// A process outside the group is reached only through its parent: once that parent ends
        /// (so every one of them once the child itself has ended) it is out of reach and not
        /// looked for. An ended group, a disarmed guard or an OS that refuses gives an empty
        /// list, never an error.
        ///
        /// Never a process's arguments or environment, by the calls made:
        /// - macOS: `proc_listpgrppids` and `proc_listchildpids` return arrays of pids;
        ///   `proc_pidinfo(PROC_PIDTBSDINFO)` a fixed struct of ids, state, start time and the
        ///   kernel's short names (set at `exec` from the executable's file name);
        ///   `proc_pidpath` the executable's path. Arguments and environment live in the
        ///   process's memory, reachable only through `sysctl(KERN_PROCARGS2)`, never called.
        /// - Linux: `/proc/<pid>/stat` and the `/proc/<pid>/exe` link, never `cmdline` or
        ///   `environ`. NOT RUN on the machine this was written on beyond its `/proc` reader,
        ///   which the tests drive over a folder of their own.
        ///
        /// Cost: no process started. macOS: two calls for the child's identity, one
        /// `proc_listpgrppids`, one `proc_listchildpids` per process seen and two per process
        /// read (about 20 calls and a few KB of stack for five processes). Linux: every
        /// process's `stat` (about 300 bytes each) and one `exe` link per kept process.
        /// Blocking, well under a millisecond on macOS.
        #[must_use]
        pub fn list_run_processes(&self) -> super::RunProcessList {
            let ended = self.ended.load(std::sync::atomic::Ordering::Acquire);
            let Some(pgid) = self
                .pgid
                .filter(|_| !ended)
                .and_then(|p| u32::try_from(p).ok())
                .filter(|&p| p > 1)
            else {
                return super::RunProcessList::default();
            };
            let live = inspect_process_identity(pgid);
            if !super::still_the_run(live.as_ref(), self.root_start_token.as_deref()) {
                return super::RunProcessList::default();
            }
            #[cfg(target_os = "macos")]
            {
                list_macos_run(pgid)
            }
            #[cfg(target_os = "linux")]
            {
                super::list_linux_run(std::path::Path::new("/proc"), pgid, pgid)
            }
            #[cfg(not(any(target_os = "macos", target_os = "linux")))]
            {
                super::RunProcessList::default()
            }
        }
    }

    /// One of libproc's pid lists (`proc_listpgrppids`, `proc_listchildpids`) of `of`: pids
    /// only, at most [`super::RUN_PROCESSES_SCANNED_MAX`], and whether the buffer came back full
    /// (the kernel then holds pids back without a sign).
    #[cfg(target_os = "macos")]
    fn pid_table(
        list: unsafe extern "C" fn(libc::pid_t, *mut libc::c_void, libc::c_int) -> libc::c_int,
        of: u32,
    ) -> (Vec<u32>, bool) {
        let mut buf = [0 as libc::pid_t; super::RUN_PROCESSES_SCANNED_MAX];
        let (Ok(of), Ok(size)) = (
            libc::pid_t::try_from(of),
            libc::c_int::try_from(size_of_val(&buf)),
        ) else {
            return (Vec::new(), false);
        };
        // SAFETY: `list` is a libproc PID-listing function (`proc_listpgrppids` or
        // `proc_listchildpids`); `buf` is aligned for `libc::pid_t` with `size` writable bytes,
        // and the returned count is clamped to `buf.len()`.
        let filled = unsafe { list(of, buf.as_mut_ptr().cast(), size) };
        // libproc gives a count of pids (`libproc.c` divides the kernel's bytes by `sizeof(int)`).
        let filled = usize::try_from(filled).unwrap_or(0).min(buf.len());
        let pids = buf[..filled]
            .iter()
            .filter_map(|&pid| u32::try_from(pid).ok())
            .filter(|&pid| pid > 0)
            .collect();
        (pids, filled == buf.len())
    }

    /// Pure over its readers. The leader, the group's members, then the children of each process
    /// seen (breadth first); a list that came back full counts as at least one more. A row is
    /// kept only if the identity just read still belongs (its group is the run's, or its parent
    /// was seen), so a pid given again between a list and its read is left out; one this user
    /// may not read is kept, with its pid alone, only when the group's list named it.
    #[cfg(any(target_os = "macos", test))]
    pub(super) fn list_run_from(
        pgid: u32,
        (group, mut full): (Vec<u32>, bool),
        mut children_of: impl FnMut(u32) -> (Vec<u32>, bool),
        mut read: impl FnMut(u32) -> Option<(flow_contracts::OsProcessIdentity, Option<u32>)>,
    ) -> super::RunProcessList {
        let group_set: std::collections::HashSet<u32> = group.iter().copied().collect();
        let mut seen = Vec::with_capacity(group.len() + 1);
        let mut seen_set = std::collections::HashSet::with_capacity(group.len() + 1);
        seen.push(pgid);
        seen_set.insert(pgid);
        for &pid in &group {
            if seen_set.insert(pid) {
                seen.push(pid);
            }
        }
        let mut next = 0;
        while let Some(&parent) = seen.get(next) {
            next += 1;
            if seen.len() >= super::RUN_PROCESSES_SCANNED_MAX {
                break;
            }
            let (children, children_full) = children_of(parent);
            full |= children_full;
            for child in children {
                if seen_set.insert(child) {
                    seen.push(child);
                }
            }
        }
        let unseen = seen.len().saturating_sub(super::RUN_PROCESSES_SCANNED_MAX);
        if seen.len() > super::RUN_PROCESSES_SCANNED_MAX {
            for &dropped in &seen[super::RUN_PROCESSES_SCANNED_MAX..] {
                seen_set.remove(&dropped);
            }
            seen.truncate(super::RUN_PROCESSES_SCANNED_MAX);
        }
        let processes = seen
            .iter()
            .filter_map(|&pid| {
                let (identity, parent_pid) = read(pid)?;
                let in_group = identity
                    .pgid
                    .map_or(group_set.contains(&pid), |g| g == pgid);
                let belongs = in_group || parent_pid.is_some_and(|p| seen_set.contains(&p));
                belongs.then(|| super::RunProcess::from_identity(identity, parent_pid, in_group))
            })
            .collect();
        super::bounded_listing(processes, unseen.max(usize::from(full)))
    }

    /// macOS: the run's pids from libproc's lists, each read by `proc_pidinfo`.
    #[cfg(target_os = "macos")]
    fn list_macos_run(pgid: u32) -> super::RunProcessList {
        let group = pid_table(libc::proc_listpgrppids, pgid);
        let children_of = |parent| pid_table(libc::proc_listchildpids, parent);
        list_run_from(pgid, group, children_of, read_bsd_identity)
    }

    impl Drop for ProcessTreeGuard {
        fn drop(&mut self) {
            let _ = self.end_group();
        }
    }

    pub(super) fn send_signal_to_group(
        pgid: libc::pid_t,
        signal: libc::c_int,
    ) -> std::io::Result<()> {
        // Never `kill(-1)`: that signals every process of the user.
        if pgid <= 1 {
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
        if pgid <= 1 {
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
        end_process_tree(child, guard, grace_ms).await;
        guard.disarm();
    }

    async fn end_process_tree(child: &mut Child, guard: &ProcessTreeGuard, grace_ms: u64) {
        let ended = guard.ended.load(std::sync::atomic::Ordering::Acquire);
        let Some(pgid) = guard.pgid.filter(|_| !ended) else {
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

        let release = std::sync::atomic::Ordering::Release;
        guard.ended.store(true, release);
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

    /// macOS: the identity and the parent pid of `pid` from `proc_pidinfo(PROC_PIDTBSDINFO)` and
    /// `proc_pidpath`; `None` for a zombie or a process that is gone. A process this user may
    /// not read gives its pid alone.
    #[cfg(target_os = "macos")]
    fn read_bsd_identity(pid: u32) -> Option<(flow_contracts::OsProcessIdentity, Option<u32>)> {
        let pid_t = libc::pid_t::try_from(pid).ok().filter(|&p| p > 0)?;
        // SAFETY: `proc_bsdinfo` is a plain C POD struct initialized to zero bytes.
        let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
        let info_size = libc::c_int::try_from(size_of::<libc::proc_bsdinfo>()).ok()?;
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
            return is_eperm.then(|| (super::unknown_identity(pid), None));
        }
        if info.pbi_status == 5 {
            return None;
        }
        const PROC_PIDPATH_BUF_SIZE: usize = 4096;
        const PROC_PIDPATH_BUF_LEN: u32 = 4096;
        const _: () = assert!(PROC_PIDPATH_BUF_SIZE == PROC_PIDPATH_BUF_LEN as usize);
        let mut path_buf = [0_u8; PROC_PIDPATH_BUF_SIZE];
        // SAFETY: `path_buf` has `PROC_PIDPATH_BUF_LEN` writable bytes; queries executable vnode
        // path only and `path_len` is clamped to `path_buf.len()`.
        let path_len = unsafe {
            libc::proc_pidpath(pid_t, path_buf.as_mut_ptr().cast(), PROC_PIDPATH_BUF_LEN)
        };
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
        let identity = flow_contracts::OsProcessIdentity {
            pid,
            pgid: Some(info.pbi_pgid),
            start_token: Some(format!(
                "{}.{:06}",
                info.pbi_start_tvsec, info.pbi_start_tvusec
            )),
            started_at_utc_ms: i64::try_from(ms).ok(),
            executable,
        };
        Some((identity, Some(info.pbi_ppid)))
    }

    /// Reads OS process identity (`pid`, `pgid`, creation `start_token`, and executable basename)
    /// without inspecting process arguments or environment variables (hard constraint 2).
    #[must_use]
    pub fn inspect_process_identity(pid: u32) -> Option<flow_contracts::OsProcessIdentity> {
        #[cfg(target_os = "macos")]
        {
            read_bsd_identity(pid).map(|(identity, _)| identity)
        }

        #[cfg(target_os = "linux")]
        {
            if pid == 0 || libc::pid_t::try_from(pid).is_err() {
                return None;
            }
            let stat_contents = match std::fs::read(format!("/proc/{pid}/stat")) {
                Ok(bytes) => bytes,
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
            let _ = pid;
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
        Foundation::{CloseHandle, ERROR_MORE_DATA, FILETIME, HANDLE, STILL_ACTIVE},
        System::{
            JobObjects::{
                AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
                JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectBasicProcessIdList,
                JobObjectExtendedLimitInformation, QueryInformationJobObject,
                SetInformationJobObject, TerminateJobObject,
            },
            Threading::{
                GetExitCodeProcess, GetProcessTimes, OpenProcess,
                PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_QUOTA, PROCESS_TERMINATE,
                QueryFullProcessImageNameW, TerminateProcess,
            },
        },
    };

    /// RAII wrapper around a non-null Win32 kernel `HANDLE` closed via `CloseHandle` on drop.
    struct OwnedHandle(HANDLE);

    impl OwnedHandle {
        fn new(raw: HANDLE) -> Option<Self> {
            (!raw.is_null()).then_some(Self(raw))
        }

        const fn as_raw(&self) -> HANDLE {
            self.0
        }
    }

    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            // SAFETY: `self.0` is a valid non-null Win32 handle owned exclusively by this wrapper
            // and closed exactly once on drop.
            unsafe {
                CloseHandle(self.0);
            }
        }
    }

    /// OS handle wrapping a Windows Job Object configured with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`.
    #[derive(Debug)]
    pub struct ProcessTreeGuard {
        /// Stored as `usize` so the guard remains `Send + Sync` across async await points.
        job_handle: Option<usize>,
        /// The job was ended through a shared guard; its handle is closed only on drop.
        ended: std::sync::atomic::AtomicBool,
    }

    impl ProcessTreeGuard {
        /// Creates a Windows Job Object with `KILL_ON_JOB_CLOSE` and assigns `child` to it.
        ///
        /// # Errors
        /// Returns an I/O error if Job Object creation, configuration, or assignment fails.
        pub fn attach(child: &Child) -> std::io::Result<Self> {
            Self::attach_parts(child.raw_handle(), child.id())
        }

        /// [`Self::attach`] for a child known by its pid only.
        pub(crate) fn attach_pid(pid: Option<u32>) -> std::io::Result<Self> {
            Self::attach_parts(None, pid)
        }

        fn attach_parts(raw_handle: Option<HANDLE>, pid: Option<u32>) -> std::io::Result<Self> {
            // SAFETY: Null security attributes and null name create an anonymous Job Object.
            let job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
            if job.is_null() {
                return Err(std::io::Error::last_os_error());
            }

            let mut guard = Self {
                job_handle: Some(job as usize),
                ended: std::sync::atomic::AtomicBool::default(),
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

            let _owned_process_handle;
            let process_handle = if let Some(raw) = raw_handle {
                _owned_process_handle = None;
                raw
            } else if let Some(pid) = pid {
                // SAFETY: Opens the spawned child process handle for Job Object assignment;
                // wrapped immediately in `OwnedHandle` so it is closed on every exit path.
                let opened = unsafe { OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, 0, pid) };
                let Some(owned) = OwnedHandle::new(opened) else {
                    let err = std::io::Error::last_os_error();
                    guard.close_handle();
                    return Err(err);
                };
                let raw = owned.as_raw();
                _owned_process_handle = Some(owned);
                raw
            } else {
                guard.close_handle();
                return Ok(guard);
            };

            // Note: Tokio's `Command` does not expose `CREATE_SUSPENDED` + `ResumeThread`, so a
            // narrow spawn-to-assign window exists on Windows before `AssignProcessToJobObject`.
            // SAFETY: Both `job` and `process_handle` are valid open kernel handles.
            let assigned = unsafe { AssignProcessToJobObject(job, process_handle) };
            let assign_err = (assigned == 0).then(std::io::Error::last_os_error);
            drop(_owned_process_handle);

            if let Some(err) = assign_err {
                guard.close_handle();
                return Err(err);
            }

            Ok(guard)
        }

        /// Closes the Job Object handle cleanly after normal process exit.
        pub fn disarm(&mut self) {
            self.close_handle();
        }

        /// Ends the run's job now through a shared guard, once: `false` when it was ended or
        /// closed before. The handle stays open until the guard is dropped.
        pub(crate) fn end_group(&self) -> bool {
            let ordering = std::sync::atomic::Ordering::AcqRel;
            let Some(raw) = self.job_handle.filter(|_| !self.ended.swap(true, ordering)) else {
                return false;
            };
            // SAFETY: `raw` is the guard's open Job Object handle, closed only through `&mut self`.
            unsafe {
                TerminateJobObject(raw as HANDLE, 1);
            }
            true
        }

        /// [`terminate_process_tree`] through a shared guard (the process watch's looks hold one).
        pub(crate) async fn end_tree(&self, child: &mut Child, grace_ms: u64) {
            const WINDOWS_FINAL_WAIT: Duration = Duration::from_secs(5);
            let _ = child.start_kill();
            let _ = tokio::time::timeout(Duration::from_millis(grace_ms), child.wait()).await;
            let _ = self.end_group();
            if tokio::time::timeout(WINDOWS_FINAL_WAIT, child.wait())
                .await
                .is_err()
            {
                tracing::warn!(
                    pid = child.id(),
                    "timed out waiting for Windows child exit after TerminateJobObject"
                );
            }
        }

        /// The processes of this run now: the members of its Job Object (every descendant of
        /// the child, which cannot break away from it). A process started for it by a service
        /// (not a descendant) is out of reach. A closed job or a refused call gives an empty
        /// list, never an error. `parent_pid` is `None`: the job does not give it.
        ///
        /// Never a process's arguments or environment: `QueryInformationJobObject` with
        /// `JobObjectBasicProcessIdList` returns pids, then [`inspect_process_identity`] reads the
        /// image file's path and the creation time. The command line lives in the process's
        /// memory, readable only through `NtQueryInformationProcess` and `ReadProcessMemory`,
        /// never called. NOT RUN on the machine this was written on (no Windows target there).
        ///
        /// Cost: no process started; one job query, then per process one `OpenProcess` and
        /// three reads. A pid may end between the job's list and its read and be skipped.
        #[must_use]
        pub fn list_run_processes(&self) -> super::RunProcessList {
            // Layout-compatible with Win32 `JOBOBJECT_BASIC_PROCESS_ID_LIST`:
            // `DWORD NumberOfAssignedProcesses`, `DWORD NumberOfProcessIdsInList`,
            // followed by a flexible `ULONG_PTR ProcessIdList[N]` array.
            #[repr(C)]
            struct PidList {
                assigned: u32,
                listed: u32,
                pids: [usize; super::RUN_PROCESSES_SCANNED_MAX],
            }
            let ended = self.ended.load(std::sync::atomic::Ordering::Acquire);
            let Some(job) = self.job_handle.filter(|_| !ended) else {
                return super::RunProcessList::default();
            };
            let mut list = PidList {
                assigned: 0,
                listed: 0,
                pids: [0; super::RUN_PROCESSES_SCANNED_MAX],
            };
            let Ok(size) = u32::try_from(std::mem::size_of::<PidList>()) else {
                return super::RunProcessList::default();
            };
            // SAFETY: `job` is the guard's open Job Object handle; `list` has the layout of
            // `JOBOBJECT_BASIC_PROCESS_ID_LIST` with room for its pids and `size` writable bytes.
            let ok = unsafe {
                QueryInformationJobObject(
                    job as HANDLE,
                    JobObjectBasicProcessIdList,
                    (&raw mut list).cast(),
                    size,
                    std::ptr::null_mut(),
                )
            };
            let more_data = std::io::Error::last_os_error().raw_os_error()
                == Some(ERROR_MORE_DATA.cast_signed());
            if ok == 0 && !more_data {
                return super::RunProcessList::default();
            }
            let listed = usize::try_from(list.listed)
                .unwrap_or(0)
                .min(list.pids.len());
            let processes = list.pids[..listed]
                .iter()
                .filter_map(|&pid| u32::try_from(pid).ok())
                .filter_map(inspect_process_identity)
                .map(|identity| super::RunProcess::from_identity(identity, None, true))
                .collect();
            let unseen = usize::try_from(list.assigned.saturating_sub(list.listed)).unwrap_or(0);
            super::bounded_listing(processes, unseen)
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
        // SAFETY: Queries read-only exit status for `pid`; `OwnedHandle` closes it on drop.
        let Some(handle) =
            OwnedHandle::new(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) })
        else {
            return false;
        };
        let mut exit_code: u32 = 0;
        // SAFETY: `handle` is valid and `exit_code` points to initialized writable stack memory.
        let ok = unsafe { GetExitCodeProcess(handle.as_raw(), &raw mut exit_code) };
        ok != 0 && exit_code == STILL_ACTIVE.cast_unsigned()
    }

    #[must_use]
    pub fn inspect_process_identity(pid: u32) -> Option<flow_contracts::OsProcessIdentity> {
        const IMAGE_NAME_BUF_LEN: usize = 2048;
        const IMAGE_NAME_BUF_LEN_U32: u32 = 2048;
        const _: () = assert!(IMAGE_NAME_BUF_LEN == IMAGE_NAME_BUF_LEN_U32 as usize);

        if pid == 0 {
            return None;
        }
        // SAFETY: Opens a read-only limited process query handle; `OwnedHandle` closes on drop.
        let handle =
            OwnedHandle::new(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) })?;
        let mut exit_code: u32 = 0;
        // SAFETY: `handle` is valid and `exit_code` points to initialized writable stack memory.
        let status_ok = unsafe { GetExitCodeProcess(handle.as_raw(), &raw mut exit_code) };
        if status_ok == 0 || exit_code != STILL_ACTIVE.cast_unsigned() {
            return None;
        }
        let (mut creation, mut exited, mut kernel, mut user) = (
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
        );
        // SAFETY: `handle` is valid and all four `FILETIME` out-pointers reference initialized stack storage.
        let times_ok = unsafe {
            GetProcessTimes(
                handle.as_raw(),
                &raw mut creation,
                &raw mut exited,
                &raw mut kernel,
                &raw mut user,
            )
        };
        if times_ok == 0 {
            return None;
        }
        let (mut name_buf, mut name_len) = ([0_u16; IMAGE_NAME_BUF_LEN], IMAGE_NAME_BUF_LEN_U32);
        // SAFETY: `handle` is valid and `name_buf` has `name_len` writable `u16` elements.
        let image_ok = unsafe {
            QueryFullProcessImageNameW(handle.as_raw(), 0, name_buf.as_mut_ptr(), &raw mut name_len)
        };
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
        // SAFETY: Opens target process strictly for termination; `OwnedHandle` closes on drop.
        let Some(handle) = OwnedHandle::new(unsafe { OpenProcess(PROCESS_TERMINATE, 0, pid) })
        else {
            return if is_process_alive(pid) {
                Err(std::io::Error::last_os_error())
            } else {
                Ok(())
            };
        };
        // SAFETY: `handle` is an open handle with `PROCESS_TERMINATE` access.
        let ok = unsafe { TerminateProcess(handle.as_raw(), 1) };
        let err = (ok == 0).then(std::io::Error::last_os_error);
        drop(handle);
        if let Some(err) = err
            && is_process_alive(pid)
        {
            return Err(err);
        }
        Ok(())
    }
}

pub use imp::{
    ProcessTreeGuard, inspect_process_identity, is_process_alive, terminate_process_group,
    terminate_process_tree,
};

/// The most arguments of one command line returned; [`MaskedCommandLine::more`] counts more.
pub const COMMAND_LINE_ARGUMENTS_MAX: usize = 64;
/// The most bytes (UTF-8, after cleaning) of one command line returned, all arguments together.
pub const COMMAND_LINE_BYTES_MAX: usize = 4096;
/// Shown after `NAME=` in place of the value of a trailing `NAME=value` argument.
pub const COMMAND_LINE_HIDDEN_VALUE: &str = "…";

/// The command line of one running process, read at the moment a person asked for it.
///
/// UNMASKED: AN ARGUMENT MAY BE A KEY. NOTHING LEAVES BUT THROUGH [`Self::into_masked`]; ITS
/// BYTES ARE ZEROED WHEN IT IS DROPPED. It holds what the system reports as arguments, as `ps`
/// shows them to the same user. A program that changed its title can shift its environment into
/// them, at their END, so the name check, the hidden values of trailing `NAME=value` arguments
/// and the caller's mask are the nets; what stays is text glued into an argument, a read on an
/// `exec`, and a secret of no known shape. No `Clone`; `Debug` prints the count only.
#[derive(Default)]
pub struct UnmaskedCommandLine {
    /// `argv[0]` first, each cleaned UTF-8 (see `printable`), never grown after it was filled.
    arguments: Vec<Vec<u8>>,
    cut: bool,
    more: u32,
}

/// A command line after the caller's mask: what may be sent, and still never stored or logged.
pub struct MaskedCommandLine {
    /// `argv[0]` first, each through the mask.
    pub arguments: Vec<String>,
    /// The last argument was cut at the byte bound (on a character boundary): its tail is gone.
    pub cut: bool,
    /// The arguments past the bounds: counted, not returned.
    pub more: u32,
}

impl UnmaskedCommandLine {
    /// The only way out: `mask` is called once per argument, IN ORDER (a promise). A program that
    /// changed its title can show its environment at the end of its arguments, so each of the
    /// trailing `NAME=value` ones (empty ones skipped, never `argv[0]`) reaches it as `NAME=` and
    /// [`COMMAND_LINE_HIDDEN_VALUE`]: the value never shows, the name stays. Zeroed at the end.
    #[must_use]
    pub fn into_masked(self, mut mask: impl FnMut(&str) -> String) -> MaskedCommandLine {
        let all = &self.arguments;
        let other = |a: &Vec<u8>| !a.is_empty() && assignment(a).is_none();
        let hidden_from = all.iter().rposition(other).map_or(1, |at| at + 1);
        let arguments = all.iter().enumerate().map(|(at, argument)| {
            match assignment(argument).filter(|_| at >= hidden_from) {
                Some(name) => mask(&format!("{name}{COMMAND_LINE_HIDDEN_VALUE}")),
                None => mask(std::str::from_utf8(argument).unwrap_or_default()),
            }
        });
        MaskedCommandLine {
            arguments: arguments.collect(),
            cut: self.cut,
            more: self.more,
        }
    }

    fn wipe(&mut self) {
        self.arguments.iter_mut().for_each(|a| drop(ZeroOnDrop(a)));
    }
}

/// Pure. `NAME=` of an argument that reads `NAME=…` (a letter or `_`, then letters, digits, `_`).
fn assignment(argument: &[u8]) -> Option<&str> {
    let end = argument
        .iter()
        .position(|&b| !b.is_ascii_alphanumeric() && b != b'_')?;
    let word = end > 0 && argument.first().is_some_and(|b| !b.is_ascii_digit());
    let name = argument.get(..=end).filter(|n| word && n.ends_with(b"="))?;
    std::str::from_utf8(name).ok()
}

impl Drop for UnmaskedCommandLine {
    fn drop(&mut self) {
        self.wipe();
    }
}

impl std::fmt::Debug for UnmaskedCommandLine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "UnmaskedCommandLine({} arguments)", self.arguments.len())
    }
}

/// Why no command line is given; it carries no text of the process or of the OS.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandLineUnavailable {
    /// No process has the pid, or it names another process now (another start token).
    Ended,
    /// Linux, Windows, another user's process, a zombie, an odd layout, or a name-check hit.
    NotAvailable,
    /// Not read within the caller's timeout; what the read gives later is dropped.
    TimedOut,
    /// Pid 0, pid 1, the daemon's own pid, a row without a start token, or one this user cannot read.
    Refused,
}

/// Pure. Kept in an argument: no control, line separator, direction mark or invisible format.
#[cfg(any(target_os = "macos", test))]
fn printable(c: char) -> bool {
    let invisible = matches!(u32::from(c), 0xAD | 0x61C | 0x200B..=0x200F | 0x2028..=0x202E);
    let format = matches!(u32::from(c), 0x2060..=0x2069 | 0xFEFF | 0xE0000..=0xE007F);
    !c.is_control() && !invisible && !format
}

/// Pure. The arguments of `area` (each ends with a NUL, the last may not; an empty area has
/// none) within the bounds: the one that meets the byte bound is cut on a character boundary and
/// the rest counted. Each is decoded in place, never grown, so no copy is left in freed memory.
#[cfg(any(target_os = "macos", test))]
fn bounded_command_line(area: &[u8]) -> UnmaskedCommandLine {
    let mut line = UnmaskedCommandLine::default();
    let body = area.strip_suffix(&[0]).unwrap_or(area);
    let pieces = (!area.is_empty()).then(|| body.split(|&b| b == 0));
    let mut room = COMMAND_LINE_BYTES_MAX;
    for piece in pieces.into_iter().flatten() {
        if line.cut || room == 0 || line.arguments.len() == COMMAND_LINE_ARGUMENTS_MAX {
            line.more = line.more.saturating_add(1);
            continue;
        }
        let mut argument = Vec::with_capacity(room.min(piece.len().saturating_mul(3)));
        let chars = piece.utf8_chunks().flat_map(|chunk| {
            let bad = (!chunk.invalid().is_empty()).then_some(char::REPLACEMENT_CHARACTER);
            chunk.valid().chars().chain(bad)
        });
        for c in chars.filter(|&c| printable(c)) {
            let Some(left) = room.checked_sub(c.len_utf8()) else {
                line.cut = true;
                break;
            };
            room = left;
            argument.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
        }
        line.arguments.push(argument);
    }
    line
}

/// Pure. The arguments in a `KERN_PROCARGS2` buffer: a native-endian `int` argc, the path the
/// process was started from, NULs up to a multiple of 8 bytes (the kernel's layout, seen on
/// macOS 27), argc NUL-ended strings, then the environment. The walk stops at the argc-th NUL
/// (where a rewritten area ends its arguments it cannot see). Anything else (argc below 0 or over
/// 4096, another padding, an empty first argument, too few strings) is `NotAvailable`.
#[cfg(any(target_os = "macos", test))]
fn parse_procargs2(buffer: &[u8]) -> Result<UnmaskedCommandLine, CommandLineUnavailable> {
    const ARGC_MAX: usize = 4096;
    let unavailable = CommandLineUnavailable::NotAvailable;
    let (argc, rest) = buffer.split_first_chunk::<4>().ok_or(unavailable)?;
    let argc = usize::try_from(i32::from_ne_bytes(*argc))
        .ok()
        .filter(|&n| n <= ARGC_MAX)
        .ok_or(unavailable)?;
    let path_end = rest.iter().position(|&b| b == 0).ok_or(unavailable)?;
    let first = (path_end + 1).next_multiple_of(8);
    let padding = rest.get(path_end..first).ok_or(unavailable)?;
    if padding.iter().any(|&b| b != 0) || (argc > 0 && rest.get(first) == Some(&0)) {
        return Err(unavailable);
    }
    let mut end = first;
    for _ in 0..argc {
        let tail = rest.get(end..).ok_or(unavailable)?;
        end += tail.iter().position(|&b| b == 0).ok_or(unavailable)? + 1;
    }
    let area = rest.get(first..end).ok_or(unavailable)?;
    Ok(bounded_command_line(area))
}

/// Pure. Whether an argument reads `NAME=…` for a NAME of `names` (exact bytes) or starting with
/// `PROMETHEON_` (a run's own): the walk took environment (or it is `env HOME=x cmd`).
fn reaches_environment(arguments: &[Vec<u8>], names: &BTreeSet<Vec<u8>>) -> bool {
    arguments.iter().any(|argument| {
        let name = argument.iter().position(|&b| b == b'=');
        let name = name.and_then(|end| argument.get(..end));
        name.is_some_and(|name| name.starts_with(b"PROMETHEON_") || names.contains(name))
    })
}

/// Zeroes the bytes it borrows when dropped (every way out) by `write_volatile`, which the compiler
/// must keep (a `fill(0)` before a free is a dead store it may remove; `black_box` is a hint).
struct ZeroOnDrop<'a>(&'a mut [u8]);

impl Drop for ZeroOnDrop<'_> {
    fn drop(&mut self) {
        for byte in self.0.iter_mut() {
            // SAFETY: `byte` is an exclusive, aligned reference to an initialized byte: writable.
            unsafe { std::ptr::write_volatile(byte, 0) };
        }
        std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
    }
}

/// One `sysctl` read of `mib` into `out`: the count of bytes written, `None` when refused.
#[cfg(target_os = "macos")]
fn sysctl_read(mib: &mut [libc::c_int], out: &mut [u8]) -> Option<usize> {
    let (names, capacity) = (libc::c_uint::try_from(mib.len()).ok()?, out.len());
    let (name, into, mut len) = (mib.as_mut_ptr(), out.as_mut_ptr().cast(), capacity);
    // SAFETY: `name` points to `names` ints; `into` to `len` writable bytes, of which the kernel
    // writes at most `len`, then sets `len` to the count written; no new value is set.
    let rc = unsafe { libc::sysctl(name, names, into, &raw mut len, std::ptr::null_mut(), 0) };
    (rc == 0).then_some(len.min(capacity))
}

/// macOS: `sysctl(KERN_PROCARGS2)` copies the whole argument area, arguments AND environment,
/// into a buffer that never leaves this function: lent to the call and to `inspect` (which must
/// not copy it out), never returned, kept, formatted or logged, zeroed on every way out by the
/// guard declared after it. It is `KERN_ARGMAX` long; the kernel fills it whole, from inside, for
/// a longer area without an error, so a copy that comes near its end is refused.
#[cfg(target_os = "macos")]
fn procargs2<T>(pid: u32, inspect: impl FnOnce(&[u8]) -> T) -> Result<T, CommandLineUnavailable> {
    const BUFFER_MAX: usize = 4 << 20; // A bound on the allocation: `KERN_ARGMAX` is 1 MiB.
    const SLACK: usize = 4096;
    let unavailable = CommandLineUnavailable::NotAvailable;
    let pid = libc::c_int::try_from(pid).map_err(|_| unavailable)?;
    let mut argmax = [0_u8; 4];
    let read = sysctl_read(&mut [libc::CTL_KERN, libc::KERN_ARGMAX], &mut argmax);
    let size = usize::try_from(i32::from_ne_bytes(argmax))
        .ok()
        .filter(|&n| read == Some(4) && n > SLACK && n <= BUFFER_MAX)
        .ok_or(unavailable)?;
    let mut storage = vec![0_u8; size];
    let buffer = ZeroOnDrop(&mut storage);
    let len = sysctl_read(&mut [libc::CTL_KERN, libc::KERN_PROCARGS2, pid], buffer.0)
        .filter(|&len| len <= size - SLACK)
        .ok_or(unavailable)?;
    Ok(inspect(buffer.0.get(..len).ok_or(unavailable)?))
}

#[cfg(target_os = "macos")]
fn read_command_line(pid: u32) -> Result<UnmaskedCommandLine, CommandLineUnavailable> {
    procargs2(pid, parse_procargs2)?
}

/// Linux and Windows: not available for now. On Linux a process that rewrote its title gives
/// its environment glued into ONE string of `cmdline`, which the name check cannot see; on
/// Windows the command line lives in the process's memory (`ReadProcessMemory`).
#[cfg(not(target_os = "macos"))]
fn read_command_line(_pid: u32) -> Result<UnmaskedCommandLine, CommandLineUnavailable> {
    Err(CommandLineUnavailable::NotAvailable)
}

/// Pure over its readers. The start token before the read (another, none, no process: nothing is
/// read) and after it (another: what was read is dropped), then the names, gathered once.
fn read_checked(
    pid: u32,
    start_token: &str,
    mut identity: impl FnMut(u32) -> Option<flow_contracts::OsProcessIdentity>,
    read: impl FnOnce(u32) -> Result<UnmaskedCommandLine, CommandLineUnavailable>,
    names: impl FnOnce() -> BTreeSet<Vec<u8>>,
) -> Result<UnmaskedCommandLine, CommandLineUnavailable> {
    if pid <= 1 || pid == std::process::id() || start_token.is_empty() {
        return Err(CommandLineUnavailable::Refused);
    }
    let mut same = || match identity(pid).map(|now| now.start_token) {
        Some(None) => Err(CommandLineUnavailable::Refused),
        Some(Some(now)) if now == start_token => Ok(()),
        None | Some(Some(_)) => Err(CommandLineUnavailable::Ended),
    };
    same()?;
    let line = read(pid);
    same()?;
    let line = line?;
    if reaches_environment(&line.arguments, &names()) {
        return Err(CommandLineUnavailable::NotAvailable);
    }
    Ok(line)
}

/// The command line of ONE running process of a run, read at the moment a person asks for it:
/// the process of the caller's row, `pid` with the `start_token` that row holds (none: refused),
/// checked before and after the read, then against the NAMES (never values) of the daemon's
/// environment. Nothing is stored, logged or kept; the watch never calls it; the result leaves
/// only through a mask. No process is started; given up after `timeout`; macOS only for now.
///
/// # Errors
/// [`CommandLineUnavailable`], never a text of the process or the OS.
pub async fn read_process_command_line(
    pid: u32,
    start_token: &str,
    timeout: std::time::Duration,
) -> Result<UnmaskedCommandLine, CommandLineUnavailable> {
    let token = start_token.to_owned();
    let read = tokio::task::spawn_blocking(move || {
        let names = || {
            std::env::vars_os()
                .map(|(name, _)| name.into_encoded_bytes())
                .collect()
        };
        let os = (inspect_process_identity, read_command_line);
        read_checked(pid, &token, os.0, os.1, names)
    });
    match tokio::time::timeout(timeout, read).await {
        Ok(Ok(line)) => line,
        Ok(Err(_)) => Err(CommandLineUnavailable::NotAvailable),
        Err(_) => Err(CommandLineUnavailable::TimedOut),
    }
}

#[cfg(target_os = "macos")]
type NativePlatform = macos::MacosPlatform;
#[cfg(all(unix, not(target_os = "macos")))]
type NativePlatform = linux::LinuxPlatform;
#[cfg(windows)]
type NativePlatform = windows::WindowsPlatform;

/// The [`PlatformServices`] of this computer: the backend of the OS this build targets.
#[must_use]
pub fn native_platform_services() -> std::sync::Arc<dyn PlatformServices> {
    std::sync::Arc::new(NativePlatform::default())
}

/// The app's data folder when no `--data-dir` was given: [`paths::DATA_DIR_ENV`] (read through
/// `env`) when it is set and not empty, else the OS folder of `platform`.
#[must_use]
pub fn platform_data_dir(
    platform: &dyn PlatformServices,
    env: impl Fn(&str) -> Option<std::ffi::OsString>,
) -> Option<PathBuf> {
    let named = env(paths::DATA_DIR_ENV).filter(|dir| !dir.is_empty());
    named.map(PathBuf::from).or_else(|| platform.os_data_dir())
}

/// [`PlatformServices::keep_awake`] of [`native_platform_services`].
///
/// # Errors
/// The OS has no keep-awake service here, or it could not be started.
pub fn keep_awake() -> ContractResult<Box<dyn KeepAwakeGuard>> {
    native_platform_services().keep_awake()
}

impl ProcessTree for ProcessTreeGuard {
    fn kill(&self) -> ContractResult<()> {
        self.end_group();
        Ok(())
    }
}

/// [`PlatformServices::isolate`] of every backend: its own process group on Unix; on Windows
/// the child joins a Job Object in [`adopt_tree`].
fn isolate_command(command: &mut std::process::Command) {
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(command, 0);
    #[cfg(windows)]
    let _ = command;
}

/// [`PlatformServices::adopt`] of every backend. A pid of 1 or less is refused: on Unix its
/// group would be every process of the user (`kill(-1)`), and 0 is the caller's own group.
fn adopt_tree(child_pid: u32) -> ContractResult<Box<dyn ProcessTree>> {
    if child_pid <= 1 {
        return Err(ContractError::InvalidInput(format!(
            "pid {child_pid} is not a started child"
        )));
    }
    Ok(Box::new(ProcessTreeGuard::attach_pid(Some(child_pid))?))
}

fn other(message: impl std::fmt::Display) -> ContractError {
    ContractError::Other(message.to_string())
}

/// How long an opener or a notifier may take before it is left to finish on its own.
const HOST_TOOL_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

/// Maximum concurrent detached reaper threads waiting on slow host tools (>5s).
const MAX_HOST_TOOL_REAPERS: usize = 16;

static ACTIVE_HOST_TOOL_REAPERS: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

struct HostToolReaperSlot;

impl HostToolReaperSlot {
    fn try_acquire() -> Option<Self> {
        use std::sync::atomic::Ordering;
        ACTIVE_HOST_TOOL_REAPERS
            .try_update(Ordering::AcqRel, Ordering::Acquire, |current| {
                (current < MAX_HOST_TOOL_REAPERS).then_some(current + 1)
            })
            .ok()
            .map(|_| Self)
    }
}

impl Drop for HostToolReaperSlot {
    fn drop(&mut self) {
        ACTIVE_HOST_TOOL_REAPERS.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
    }
}

fn reap_slow_host_tool(mut child: std::process::Child) {
    let Some(slot) = HostToolReaperSlot::try_acquire() else {
        tracing::warn!(
            cap = MAX_HOST_TOOL_REAPERS,
            "host tool reaper thread cap reached; terminating slow child"
        );
        let _ = child.kill();
        let _ = child.wait();
        return;
    };
    let shared = std::sync::Arc::new(std::sync::Mutex::new(Some(child)));
    let thread_child = std::sync::Arc::clone(&shared);
    let spawned = std::thread::Builder::new()
        .name("prometheon-host-reaper".into())
        .spawn(move || {
            let _slot = slot;
            let maybe_child = match thread_child.lock() {
                Ok(mut guard) => guard.take(),
                Err(poisoned) => poisoned.into_inner().take(),
            };
            if let Some(mut child) = maybe_child {
                let _ = child.wait();
            }
        });
    if spawned.is_err() {
        let maybe_child = match shared.lock() {
            Ok(mut guard) => guard.take(),
            Err(poisoned) => poisoned.into_inner().take(),
        };
        if let Some(mut child) = maybe_child {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// Runs a host tool with closed input and output; one still running after the wait is reaped
/// later by a bounded pool of at most [`MAX_HOST_TOOL_REAPERS`] background waiter threads.
fn run_host_tool(mut command: std::process::Command, check_exit: bool) -> ContractResult<()> {
    use std::process::Stdio;
    command.stdin(Stdio::null()).stdout(Stdio::null());
    let mut child = command.stderr(Stdio::null()).spawn()?;
    let deadline = std::time::Instant::now() + HOST_TOOL_WAIT;
    while std::time::Instant::now() < deadline {
        match child.try_wait()? {
            Some(status) if check_exit && !status.success() => {
                let tool = command.get_program().to_string_lossy();
                return Err(other(format!("'{tool}' ended with {status}")));
            }
            Some(_) => return Ok(()),
            None => std::thread::sleep(std::time::Duration::from_millis(20)),
        }
    }
    reap_slow_host_tool(child);
    Ok(())
}

/// What an opener is given: a full path or an http(s) address, so it can never be read as one
/// of the opener's own options.
fn open_target(request: &OpenRequest) -> Result<std::ffi::OsString, String> {
    match request {
        OpenRequest::Path { path } if path.is_absolute() => Ok(path.clone().into_os_string()),
        OpenRequest::Path { .. } => Err("only a full path can be opened".into()),
        OpenRequest::Url { url } if url.starts_with("https://") || url.starts_with("http://") => {
            Ok(url.into())
        }
        OpenRequest::Url { .. } => Err("only an http or https address can be opened".into()),
    }
}

/// [`PlatformServices::open`] through `opener`; without one the user is shown the target itself.
fn open_with(opener: Option<PathBuf>, request: &OpenRequest, check_exit: bool) -> OpenOutcome {
    let target = match open_target(request) {
        Ok(target) => target,
        Err(reason) => return OpenOutcome::Failed { reason },
    };
    let Some(opener) = opener else {
        let target = target.to_string_lossy();
        let manual_guidance = format!("This computer has no opener. Open it by hand: {target}");
        return OpenOutcome::Unsupported { manual_guidance };
    };
    let mut command = std::process::Command::new(opener);
    command.arg(target);
    match run_host_tool(command, check_exit) {
        Ok(()) => OpenOutcome::Opened,
        Err(err) => OpenOutcome::Failed {
            reason: err.to_string(),
        },
    }
}

/// [`OpenOutcome`] as the result of [`PlatformServices::open_path`] or `open_url`.
fn opened(outcome: OpenOutcome) -> ContractResult<()> {
    match outcome {
        OpenOutcome::Opened => Ok(()),
        OpenOutcome::Failed { reason } => Err(other(reason)),
        OpenOutcome::Unsupported { manual_guidance } => Err(other(manual_guidance)),
    }
}

/// Where a backend looks for the optional host tools it uses: `PATH`, or a folder a test gives.
#[derive(Clone, Debug, Default)]
struct ToolPath(Option<std::ffi::OsString>);

impl ToolPath {
    fn find(&self, name: &str) -> Option<PathBuf> {
        let path = self.0.clone().or_else(|| std::env::var_os("PATH"));
        paths::find_on_path(name, path.as_deref())
    }

    /// The tool `name` of `tools`, or the user's guidance as the error when it is missing.
    #[cfg(unix)]
    fn require(&self, tools: &[ToolUse], name: &str) -> ContractResult<PathBuf> {
        let tool = tools.iter().find(|tool| tool.name == name);
        self.find(name)
            .ok_or_else(|| other(tool.map_or(name, |tool| tool.guidance)))
    }
}

/// An optional host tool (never installed) and the guidance shown when it is missing.
#[cfg_attr(windows, allow(dead_code))] // The Windows backend uses no host tool.
struct ToolUse {
    name: &'static str,
    serves: &'static [PlatformCapability],
    fallback: bool,
    guidance: &'static str,
}

/// What a backend provides: the process tree, the data folder, `fixed`, and `tools` as found.
fn host_capabilities(
    fixed: Vec<(PlatformCapability, CapabilityAvailability)>,
    tools: &[ToolUse],
    path: &ToolPath,
) -> PlatformCapabilities {
    use CapabilityAvailability::{Fallback, Supported, Unsupported};
    let data_dir = match paths::os_data_dir() {
        Some(_) => Supported,
        None => Unsupported {
            manual_guidance: "Start Prometheon with --data-dir <folder> or set FLOW_DATA_DIR."
                .into(),
        },
    };
    let mut served = vec![
        (PlatformCapability::ProcessTree, Supported),
        (PlatformCapability::DataDir, data_dir),
    ];
    served.extend(fixed);
    let mut host_tools = Vec::new();
    for tool in tools {
        let found = path.find(tool.name).is_some();
        let availability = match (found, tool.fallback) {
            (true, _) => Supported,
            (false, true) => Fallback {
                note: tool.guidance.into(),
            },
            (false, false) => Unsupported {
                manual_guidance: tool.guidance.into(),
            },
        };
        for &capability in tool.serves {
            served.push((capability, availability.clone()));
            let name = tool.name.into();
            host_tools.push(HostTool {
                name,
                capability,
                found,
            });
        }
    }
    let capabilities = served.into_iter();
    PlatformCapabilities {
        os: flow_contracts::OsKind::current(),
        capabilities: capabilities
            .map(|(capability, availability)| PlatformCapabilityReport {
                capability,
                availability,
            })
            .collect(),
        host_tools,
    }
}

/// Keeps the computer awake while it lives (`caffeinate` on macOS, `systemd-inhibit` on Linux),
/// in its own process group. Both end by themselves when the daemon ends.
#[cfg(unix)]
struct HostKeepAwake(std::process::Child);

#[cfg(unix)]
impl KeepAwakeGuard for HostKeepAwake {}

#[cfg(unix)]
impl Drop for HostKeepAwake {
    fn drop(&mut self) {
        if let Ok(pgid) = libc::pid_t::try_from(self.0.id()) {
            let _ = imp::send_signal_to_group(pgid, libc::SIGKILL);
        }
        let _ = self.0.wait();
    }
}

/// Starts a keep-awake command in its own process group, with closed input and output.
#[cfg(unix)]
fn hold_awake(mut command: std::process::Command) -> ContractResult<Box<dyn KeepAwakeGuard>> {
    use std::process::Stdio;
    isolate_command(&mut command);
    command.stdin(Stdio::null()).stdout(Stdio::null());
    let child = command.stderr(Stdio::null()).spawn()?;
    Ok(Box::new(HostKeepAwake(child)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{process::Stdio, time::Duration};
    use tokio::time::{Instant, sleep};

    #[test]
    fn linux_proc_stat_parser_extracts_identity_and_ignores_zombies() {
        let running = "4242 (my worker) S 1 4242 4242 0 -1 4194304 10 0 0 0 1 2 0 0 20 0 1 0 987654321 1234 56\n";
        let got = parse_linux_proc_stat(4242, running.as_bytes(), None);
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
        let program = |exe| parse_linux_proc_stat(77, truncated.as_bytes(), exe)?.executable;
        assert_eq!(
            program(Some("/opt/bin/long-binary-name-cli")).as_deref(),
            Some("long-binary-name-cli")
        );
        assert_eq!(
            program(Some("/opt/bin/new-cli (deleted)")).as_deref(),
            Some("new-cli")
        );

        let zombie = "4242 (sh) Z 1 4242 4242 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 987654321 0 0\n";
        assert_eq!(parse_linux_proc_stat(4242, zombie.as_bytes(), None), None);
    }

    #[cfg(unix)]
    fn stat_line(pid: u32, comm: &[u8], state: &str, ppid: u32, pgid: u32, start: u64) -> Vec<u8> {
        let rest = format!(
            ") {state} {ppid} {pgid} {pgid} 0 -1 4194304 1 0 0 0 1 2 0 0 20 0 1 0 {start} 1234 56\n"
        );
        [format!("{pid} (").as_bytes(), comm, rest.as_bytes()].concat()
    }

    #[cfg(unix)]
    #[test]
    fn linux_table_lists_the_run_only_and_names_programs() -> Result<(), Box<dyn std::error::Error>>
    {
        let proc_dir = tempfile::TempDir::new()?;
        let cut_inside_a_letter = ["резервн".as_bytes(), &[0xD0_u8][..]].concat();
        let rows = [
            (100, stat_line(100, b"node", "S", 1, 100, 500)),
            (101, stat_line(101, b"my worker", "S", 100, 100, 510)),
            (102, stat_line(102, b"long-binary-nam", "S", 101, 100, 520)),
            (103, stat_line(103, b"sh", "Z", 100, 100, 530)),
            (104, stat_line(104, b"daemon", "S", 101, 104, 540)),
            (105, stat_line(105, b"nohup", "S", 1, 100, 505)),
            (106, stat_line(106, b"npm test --watc", "S", 100, 100, 550)),
            (
                107,
                stat_line(107, &cut_inside_a_letter, "S", 100, 100, 560),
            ),
            (200, stat_line(200, b"other", "S", 1, 200, 400)),
            (201, stat_line(201, b"other-child", "S", 200, 200, 410)),
            (300, b"300 (cut) S 1 100".to_vec()),
        ];
        for (pid, stat) in &rows {
            let dir = proc_dir.path().join(pid.to_string());
            std::fs::create_dir(&dir)?;
            std::fs::write(dir.join("stat"), stat)?;
        }
        std::fs::create_dir(proc_dir.path().join("self"))?;
        for (pid, exe) in [
            (102, "/opt/bin/long-binary-name-cli"),
            (106, "/usr/bin/node"),
        ] {
            std::os::unix::fs::symlink(exe, proc_dir.path().join(pid.to_string()).join("exe"))?;
        }

        let listing = list_linux_run(proc_dir.path(), 100, 100);
        let got: Vec<_> = listing
            .processes
            .iter()
            .map(|p| (p.pid, p.parent_pid, p.program.as_deref(), p.in_run_group))
            .collect();
        assert_eq!(
            got,
            [
                (100, Some(1), Some("node"), true),
                (105, Some(1), Some("nohup"), true),
                (101, Some(100), Some("my worker"), true),
                (102, Some(101), Some("long-binary-name-cli"), true),
                (104, Some(101), Some("daemon"), false),
                (106, Some(100), Some("node"), true),
                (107, Some(100), Some("резервн\u{FFFD}"), true),
            ]
        );
        assert_eq!(listing.more, 0);
        let root_token = parse_linux_proc_stat(100, &rows[0].1, None).and_then(|id| id.start_token);
        assert_eq!(listing.processes[0].start_token, root_token);

        let empty = tempfile::TempDir::new()?;
        assert_eq!(
            list_linux_run(empty.path(), 100, 100),
            RunProcessList::default()
        );
        let missing = empty.path().join("missing");
        assert_eq!(
            list_linux_run(&missing, 100, 100),
            RunProcessList::default()
        );
        Ok(())
    }

    #[test]
    fn a_listing_keeps_the_oldest_and_counts_the_rest() {
        let processes = (0..300_u32)
            .rev()
            .map(|i| RunProcess {
                pid: 1000 + i,
                parent_pid: Some(1),
                start_token: Some(i.to_string()),
                started_at_utc_ms: Some(i64::from(i)),
                program: Some("worker".to_owned()),
                in_run_group: true,
            })
            .collect();
        let listing = bounded_listing(processes, 7);
        assert_eq!(listing.processes.len(), RUN_PROCESSES_LISTED_MAX);
        assert_eq!(listing.more, 300 - 256 + 7);
        assert_eq!(listing.processes.first().map(|p| p.pid), Some(1000));
        assert_eq!(listing.processes.last().map(|p| p.pid), Some(1255));
    }

    #[test]
    fn a_listed_program_is_printable_and_bounded() {
        let named = |pid: u32, program: String| RunProcess {
            pid,
            parent_pid: Some(1),
            start_token: Some(pid.to_string()),
            started_at_utc_ms: None,
            program: Some(program),
            in_run_group: true,
        };
        let long = format!("evil\n\u{1b}[2Jname{}", "x".repeat(400));
        let listing = bounded_listing(vec![named(1, long), named(2, "\u{7}\t".to_owned())], 0);
        let programs: Vec<_> = listing
            .processes
            .iter()
            .map(|p| p.program.clone())
            .collect();
        let kept = "x".repeat(flow_contracts::PROCESS_COMMAND_MAX_CHARS - "evil[2Jname".len());
        assert_eq!(programs, [Some(format!("evil[2Jname{kept}")), None]);
    }

    #[test]
    fn the_group_id_names_the_run_only_with_the_token_read_at_attach() {
        let live = |token: &str| flow_contracts::OsProcessIdentity {
            pid: 10,
            pgid: Some(10),
            start_token: Some(token.to_owned()),
            started_at_utc_ms: None,
            executable: None,
        };
        assert!(still_the_run(Some(&live("5.000001")), Some("5.000001")));
        assert!(!still_the_run(Some(&live("9.000002")), Some("5.000001")));
        assert!(still_the_run(None, Some("5.000001")));
        assert!(!still_the_run(Some(&live("9.000002")), None));
    }

    #[cfg(unix)]
    #[test]
    fn a_run_is_walked_from_its_leader_and_keeps_what_still_belongs() {
        let row = |pid: u32, pgid: Option<u32>, parent: Option<u32>| {
            let start_token = pgid.map(|_| pid.to_string());
            let identity = flow_contracts::OsProcessIdentity {
                pid,
                pgid,
                start_token,
                started_at_utc_ms: None,
                executable: None,
            };
            Some((identity, parent))
        };
        // Group 10 is the leader 10 with 12, 11 and 15. 13 is 11's child in a group of its own;
        // 14 was 12's child, but its pid now names another process; 15 and 16 cannot be read.
        let children = |parent: u32| match parent {
            11 => (vec![13], false),
            12 => (vec![14], false),
            13 => (vec![16], false),
            _ => (Vec::new(), false),
        };
        let read = |pid: u32| match pid {
            10 => row(10, Some(10), Some(1)),
            11 | 12 => row(pid, Some(10), Some(10)),
            13 => row(13, Some(13), Some(11)),
            14 => row(14, Some(99), Some(98)),
            _ => row(pid, None, None),
        };
        let listing = imp::list_run_from(10, (vec![12, 11, 15], false), children, read);
        let got: Vec<_> = listing
            .processes
            .iter()
            .map(|p| (p.pid, p.parent_pid, p.in_run_group))
            .collect();
        let expected = [
            (15, None, true),
            (10, Some(1), true),
            (11, Some(10), true),
            (12, Some(10), true),
            (13, Some(11), false),
        ];
        assert_eq!(got, expected);
        assert_eq!(listing.more, 0);

        // A full group list: the leader is kept and the list counts as at least one more.
        let in_group = |pid: u32| row(pid, Some(5000), Some(1));
        let no_children = |_| (Vec::new(), false);
        let without_leader = ((5001..=6024).collect(), true);
        let full = imp::list_run_from(5000, without_leader, no_children, in_group);
        assert_eq!(full.processes.first().map(|p| p.pid), Some(5000));
        assert_eq!(full.more, 1024 - 256 + 1);
        let with_leader = ((5000..6024).collect(), true);
        let full = imp::list_run_from(5000, with_leader, no_children, in_group);
        assert_eq!(full.more, 1024 - 256 + 1);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn run_listing_names_programs_and_never_their_arguments()
    -> Result<(), Box<dyn std::error::Error>> {
        let secret_arg = format!("sk-live-{}{}", "Zq9XwV3mT8pL", std::process::id());
        let secret_env = format!("ghp_{}{}", std::process::id(), "Lk2PqR7sN4");
        let mut leader_cmd = Command::new("sh");
        leader_cmd
            .args([
                "-c",
                &format!("sleep 30 & wait # {secret_arg}"),
                &secret_arg,
            ])
            .env("FLOW_LISTING_MARKER", &secret_env)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        configure_process_group(&mut leader_cmd);
        let mut leader = leader_cmd.spawn()?;
        let mut guard = ProcessTreeGuard::attach(&leader)?;
        let leader_pid = leader.id().ok_or("missing leader pid")?;
        let mut tagged_cmd = Command::new("sleep");
        tagged_cmd
            .arg0(&secret_arg)
            .arg("30")
            .env("FLOW_LISTING_MARKER", &secret_env)
            .stdin(Stdio::null())
            .process_group(i32::try_from(leader_pid)?);
        let mut tagged = tagged_cmd.spawn()?;
        let tagged_pid = tagged.id().ok_or("missing tagged pid")?;

        let is_grandchild = |p: &RunProcess| {
            p.parent_pid == Some(leader_pid) && p.program.as_deref() == Some("sleep")
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        let listing = loop {
            let listing = guard.list_run_processes();
            if listing.processes.iter().any(is_grandchild) || Instant::now() >= deadline {
                break listing;
            }
            sleep(Duration::from_millis(10)).await;
        };
        let text = format!("{listing:?}");
        assert!(
            !text.contains(&secret_arg)
                && !text.contains(&secret_env)
                && !text.contains("FLOW_LISTING_MARKER"),
            "a listing must hold no argument and no environment: {text}"
        );
        let row = |pid: u32| listing.processes.iter().find(|p| p.pid == pid);
        let leader_row = row(leader_pid).ok_or("leader not listed")?;
        assert_eq!(leader_row.parent_pid, Some(std::process::id()));
        assert!(matches!(
            leader_row.program.as_deref(),
            Some("sh" | "bash" | "dash" | "zsh")
        ));
        let tagged_row = row(tagged_pid).ok_or("tagged sleep not listed")?;
        assert_eq!(tagged_row.program.as_deref(), Some("sleep"));
        assert_eq!(tagged_row.parent_pid, Some(std::process::id()));
        let grandchild = listing
            .processes
            .iter()
            .find(|p| is_grandchild(p))
            .ok_or(text.clone())?;
        assert!(listing.processes.iter().all(|p| p.in_run_group));
        assert_eq!(listing.processes.len(), 3, "{text}");
        assert_eq!(listing.more, 0);
        for process in &listing.processes {
            let now = inspect_process_identity(process.pid).and_then(|id| id.start_token);
            assert!(process.start_token.is_some());
            assert_eq!(now, process.start_token, "start token of {}", process.pid);
        }

        tagged.kill().await?;
        let next = guard.list_run_processes();
        assert!(!next.processes.iter().any(|p| p.pid == tagged_pid));
        assert!(next.processes.iter().any(|p| p.pid == grandchild.pid));

        terminate_process_group(leader_pid, 100).await?;
        let _ = leader.wait().await;
        let deadline = Instant::now() + Duration::from_secs(2);
        while !guard.list_run_processes().processes.is_empty() && Instant::now() < deadline {
            sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(guard.list_run_processes(), RunProcessList::default());
        guard.disarm();
        assert_eq!(guard.list_run_processes(), RunProcessList::default());
        Ok(())
    }

    /// A child moved to a group of its own (`set -m`) is found through its parent, outlives the
    /// run's cleanup, and is no longer found once that parent ended.
    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn a_child_outside_the_group_is_listed_while_its_parent_lives()
    -> Result<(), Box<dyn std::error::Error>> {
        /// Ends the process outside the group by its own pid, also when an assertion fails.
        struct EndOnDrop(u32, Option<String>);
        impl Drop for EndOnDrop {
            fn drop(&mut self) {
                if inspect_process_identity(self.0).and_then(|id| id.start_token) == self.1 {
                    let pid = self.0.to_string();
                    let _ = std::process::Command::new("kill")
                        .args(["-KILL", &pid])
                        .status();
                }
            }
        }
        let tmp = tempfile::TempDir::new()?;
        let pid_file = tmp.path().join("outside.pid");
        let script = format!(
            "set -m; sleep 31 & echo $! > '{}'; wait",
            pid_file.display()
        );
        let mut leader_cmd = Command::new("sh");
        leader_cmd
            .args(["-c", &script])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        configure_process_group(&mut leader_cmd);
        let mut leader = leader_cmd.spawn()?;
        let mut guard = ProcessTreeGuard::attach(&leader)?;
        let leader_pid = leader.id().ok_or("missing leader pid")?;

        let deadline = Instant::now() + Duration::from_secs(5);
        let outside_pid = loop {
            let raw = std::fs::read_to_string(&pid_file).unwrap_or_default();
            if let Some(pid) = raw.strip_suffix('\n').and_then(|p| p.parse::<u32>().ok()) {
                break pid;
            }
            if Instant::now() >= deadline {
                return Err("the shell wrote no pid".into());
            }
            sleep(Duration::from_millis(10)).await;
        };
        let token = inspect_process_identity(outside_pid).and_then(|id| id.start_token);
        let outside = EndOnDrop(outside_pid, token.clone());
        assert!(token.is_some());

        let is_outside =
            |p: &RunProcess| p.pid == outside_pid && p.program.as_deref() == Some("sleep");
        let deadline = Instant::now() + Duration::from_secs(5);
        let listing = loop {
            let listing = guard.list_run_processes();
            if listing.processes.iter().any(is_outside) || Instant::now() >= deadline {
                break listing;
            }
            sleep(Duration::from_millis(10)).await;
        };
        let text = format!("{listing:?}");
        let row = listing
            .processes
            .iter()
            .find(|p| is_outside(p))
            .ok_or(text)?;
        assert_eq!(row.parent_pid, Some(leader_pid));
        assert!(!row.in_run_group);
        assert_eq!(row.start_token, token);

        terminate_process_group(leader_pid, 100).await?;
        let _ = leader.wait().await;
        let after = guard.list_run_processes();
        assert!(
            !after.processes.iter().any(|p| p.pid == outside_pid),
            "{after:?}"
        );
        let alive = inspect_process_identity(outside_pid).and_then(|id| id.start_token);
        assert_eq!(
            alive, token,
            "the process outside the group outlives the run"
        );

        drop(outside);
        let deadline = Instant::now() + Duration::from_secs(2);
        let still = || inspect_process_identity(outside_pid).and_then(|id| id.start_token);
        while still() == token && Instant::now() < deadline {
            sleep(Duration::from_millis(10)).await;
        }
        assert_ne!(
            still(),
            token,
            "the process outside the group was not ended"
        );
        guard.disarm();
        Ok(())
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
        let listing = _guard.list_run_processes();
        let listed = format!("{listing:?}");
        let leader_listed = |p: &RunProcess| {
            p.pid == leader_pid && p.start_token.is_some() && p.start_token == identity.start_token
        };
        assert!(listing.processes.iter().any(leader_listed), "{listed}");
        assert!(
            !listed.contains(sentinel_env) && !listed.contains("FLOW_IDENTITY_SENTINEL"),
            "a listing must never include environment data: {listed}"
        );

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

    /// Ends the test's child and its group by the child's pid, only while that pid still has
    /// the start token read when it was started, also when an assertion fails.
    #[cfg(target_os = "macos")]
    struct EndGroupOnDrop(std::process::Child, Option<String>);

    #[cfg(target_os = "macos")]
    impl Drop for EndGroupOnDrop {
        fn drop(&mut self) {
            let pid = self.0.id();
            if inspect_process_identity(pid).and_then(|id| id.start_token) == self.1
                && let Ok(pgid) = libc::pid_t::try_from(pid)
            {
                let _ = imp::send_signal_to_group(pgid, libc::SIGKILL);
            }
            let _ = self.0.wait();
        }
    }

    const MARKER: (&str, &str) = ("PROMETHEON_TEST_MARKER_05C", "not-a-key-0123456789");
    #[cfg(target_os = "macos")]
    const CHILD_TEST: &str = "platform::tests::the_child_of_the_command_line_test";

    /// Not a test on its own: the child of the live test below, started from this test binary
    /// (the kernel leaves the environment out of the copy of a protected program like `/bin/sh`).
    #[test]
    #[ignore = "the child of the_command_line_of_a_running_child_holds_its_arguments"]
    fn the_child_of_the_command_line_test() {
        if std::env::var_os(MARKER.0).is_some() {
            std::thread::sleep(Duration::from_secs(30));
        }
    }

    /// The masked view with an identity mask: the only way a test reaches the content.
    fn shown(line: UnmaskedCommandLine) -> (Vec<String>, bool, u32) {
        let line = line.into_masked(str::to_owned);
        (line.arguments, line.cut, line.more)
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn the_command_line_of_a_running_child_holds_its_arguments_and_no_environment()
    -> Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::process::CommandExt as _;
        let exe = std::env::current_exe()?;
        let args = [
            "--ignored",
            "--exact",
            CHILD_TEST,
            "first argument",
            "sécond-ärg",
        ];
        let start = |big: usize| -> std::io::Result<(u32, String, EndGroupOnDrop)> {
            let mut cmd = std::process::Command::new(&exe);
            cmd.args(args)
                .env_clear()
                .env(MARKER.0, MARKER.1)
                .process_group(0);
            if big > 0 {
                cmd.env("BIG", "x".repeat(big));
            }
            let child = cmd
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            let child = child.spawn()?;
            let pid = child.id();
            let token = inspect_process_identity(pid).and_then(|id| id.start_token);
            let guard = EndGroupOnDrop(child, token.clone());
            Ok((pid, token.unwrap_or_default(), guard))
        };
        let (pid, token, _child) = start(0)?;
        let timeout = Duration::from_secs(2);
        let mut expected = vec![exe.to_string_lossy().into_owned()];
        expected.extend(args.map(str::to_owned));
        let marker = format!("{}={}", MARKER.0, MARKER.1);
        let in_raw_copy = |raw: &[u8]| raw.windows(marker.len()).any(|w| w == marker.as_bytes());

        let deadline = Instant::now() + Duration::from_secs(5);
        let (premise, (arguments, cut, more)) = loop {
            let premise = procargs2(pid, in_raw_copy);
            let line = read_process_command_line(pid, &token, timeout).await;
            let line = shown(line.map_err(|why| format!("{why:?}"))?);
            if (premise == Ok(true) && line.0 == expected) || Instant::now() >= deadline {
                break (premise, line);
            }
            sleep(Duration::from_millis(10)).await;
        };
        assert_eq!(premise, Ok(true), "the kernel's copy holds the environment");
        assert_eq!((&arguments, cut, more), (&expected, false, 0));
        let leaks = |a: &String| a.contains(MARKER.0) || a.contains(MARKER.1);
        assert!(!arguments.iter().any(leaks));

        let read = read_process_command_line;
        // The read takes milliseconds; it could only be ready at the first poll if this thread
        // lost the CPU for that long right after `spawn_blocking` (very unlikely).
        let zero = read(pid, &token, Duration::ZERO).await.err();
        assert_eq!(zero, Some(CommandLineUnavailable::TimedOut));
        assert_eq!(
            read(pid, "1.000001", timeout).await.err(),
            Some(CommandLineUnavailable::Ended)
        );
        assert_eq!(
            read(pid, "", timeout).await.err(),
            Some(CommandLineUnavailable::Refused)
        );
        let no_such_pid = read(2_147_483_647, "1.000001", timeout).await;
        assert_eq!(no_such_pid.err(), Some(CommandLineUnavailable::Ended));

        // An area within the slack of the buffer's end is refused against the real kernel.
        let (big_pid, big_token, _big) = start(1_047_000)?;
        let deadline = Instant::now() + Duration::from_secs(5);
        let big = loop {
            let big = read(big_pid, &big_token, timeout).await.err();
            if big == Some(CommandLineUnavailable::NotAvailable) || Instant::now() >= deadline {
                break big;
            }
            sleep(Duration::from_millis(10)).await;
        };
        assert_eq!(big, Some(CommandLineUnavailable::NotAvailable));
        Ok(())
    }

    #[test]
    fn the_start_token_is_checked_before_and_after_the_read() {
        use CommandLineUnavailable::{Ended, Refused};
        let identity = |token: Option<&str>| flow_contracts::OsProcessIdentity {
            pid: 7,
            pgid: Some(7),
            start_token: token.map(str::to_owned),
            started_at_utc_ms: None,
            executable: None,
        };
        let reads = std::cell::Cell::new(0);
        let counted = |_: u32| {
            reads.set(reads.get() + 1);
            Ok::<_, CommandLineUnavailable>(bounded_command_line(b"tool\0--flag\0"))
        };
        let run = |pid: u32, token: &str, looks: [Option<Option<&str>>; 2]| {
            let mut looks = looks.into_iter().map(|look| look.map(identity));
            let before = reads.get();
            let looked = |_| looks.next().flatten();
            let got = read_checked(pid, token, looked, counted, BTreeSet::new);
            (got.map(|line| shown(line).0), reads.get() - before)
        };
        let (t, other) = ("5.000001", "9.000002");
        let read = Ok(vec!["tool".to_owned(), "--flag".to_owned()]);
        assert_eq!(run(7, t, [Some(Some(t)), Some(Some(t))]), (read, 1));
        assert_eq!(run(7, t, [None, None]), (Err(Ended), 0));
        assert_eq!(run(7, t, [Some(Some(other)), None]), (Err(Ended), 0));
        assert_eq!(run(7, t, [Some(None), None]), (Err(Refused), 0));
        assert_eq!(
            run(7, t, [Some(Some(t)), Some(Some(other))]),
            (Err(Ended), 1)
        );
        assert_eq!(run(7, t, [Some(Some(t)), None]), (Err(Ended), 1));
        assert_eq!(run(7, "", [Some(Some("")), None]), (Err(Refused), 0));
        let own = std::process::id();
        for pid in [0, 1, own] {
            assert_eq!(
                run(pid, t, [Some(Some(t)), Some(Some(t))]),
                (Err(Refused), 0)
            );
        }
    }

    /// A `KERN_PROCARGS2` buffer laid out as the kernel does: argc, the path, its padding, strings.
    fn procargs(argc: i32, path: &[u8], strings: &[&[u8]]) -> Vec<u8> {
        let mut buffer = argc.to_ne_bytes().to_vec();
        buffer.extend_from_slice(path);
        buffer.resize(4 + (path.len() + 1).next_multiple_of(8), 0);
        for string in strings {
            buffer.extend_from_slice(string);
            buffer.push(0);
        }
        buffer
    }

    #[test]
    fn a_procargs2_buffer_gives_exactly_argc_arguments() {
        let env: &[&'static [u8]] = &[b"PROMETHEON_TEST_MARKER_05C=not-a-key-0123456789", b"A=1"];
        let with_env = |args: &[&'static [u8]]| [args, env].concat();
        let parse = |buffer: &[u8]| parse_procargs2(buffer).map(|line| shown(line).0);
        let three: &[&[u8]] = &[b"tool", b"--flag", b"caf\xE9"];
        for path in [&b"/usr/local/bin/tool"[..], &b"/bin/sh"[..]] {
            let got = parse(&procargs(3, path, &with_env(three)));
            assert_eq!(
                got,
                Ok(vec!["tool".into(), "--flag".into(), "caf\u{FFFD}".into()])
            );
        }
        assert_eq!(parse(&procargs(0, b"/bin/tool", env)), Ok(Vec::new()));

        let without_last_nul = {
            let mut buffer = procargs(3, b"/bin/tool", three);
            buffer.pop();
            buffer
        };
        let padded = procargs(2, b"/bin/tool", &[]);
        let many_nuls = [&padded[..], &[0_u8; 24][..], &b"tool\0a\0"[..]].concat();
        let dirty_padding = {
            let mut buffer = procargs(1, b"/bin/tool", &with_env(&[&b"tool"[..]]));
            buffer[15] = b'x';
            buffer
        };
        for buffer in [
            Vec::new(),
            vec![2, 0, 0],
            2_i32.to_ne_bytes().to_vec(),
            procargs(6, b"/bin/tool", &with_env(three)),
            procargs(-1, b"/bin/tool", &with_env(three)),
            procargs(i32::MAX, b"/bin/tool", &with_env(three)),
            procargs(4097, b"/bin/tool", &with_env(three)),
            without_last_nul,
            many_nuls,
            procargs(2, b"/bin/tool", &with_env(&[&b""[..], &b"tool"[..]])),
            dirty_padding,
        ] {
            assert_eq!(parse(&buffer), Err(CommandLineUnavailable::NotAvailable));
        }
    }

    /// A process that rewrote its argument area (a NUL gone, a title over the arguments) shifts
    /// the walk into its environment: refused when the string reached is a known name's.
    #[test]
    fn a_walk_that_reaches_the_environment_is_refused() {
        let names: BTreeSet<Vec<u8>> = [b"HOME".to_vec(), b"PATH".to_vec()].into();
        let same = |_| {
            let start_token = Some("5.000001".to_owned());
            let (pid, pgid, started_at_utc_ms, executable) = (7, Some(7), None, None);
            Some(flow_contracts::OsProcessIdentity {
                pid,
                pgid,
                start_token,
                started_at_utc_ms,
                executable,
            })
        };
        let through = |argc: i32, strings: &[&[u8]]| {
            let buffer = procargs(argc, b"/usr/local/bin/node", strings);
            let read = |_| parse_procargs2(&buffer);
            read_checked(7, "5.000001", same, read, || names.clone()).map(|line| shown(line).0)
        };
        let not_available = Err(CommandLineUnavailable::NotAvailable);
        // `node s.js` whose NUL between its arguments became a space, then its environment.
        assert_eq!(
            through(2, &[b"node s.js", b"HOME=/x", b"PROMETHEON_RUN_TICKET=t"]),
            not_available
        );
        // A title over both arguments, one NUL left: the first variables come back.
        assert_eq!(
            through(2, &[b"my-dev-server", b"PROMETHEON_TEST_MARKER_05C=v"]),
            not_available
        );
        // The cost: an ordinary `env HOME=/y tool` with a name the daemon has.
        assert_eq!(through(3, &[b"env", b"HOME=/y", b"tool"]), not_available);
        // Kept: an ordinary `NAME=value`, and (the limit) a variable the daemon does not have.
        let kept = |strings: &[&str]| Ok(strings.iter().map(|s| (*s).to_owned()).collect());
        assert_eq!(
            through(3, &[b"env", b"X=1", b"tool", b"HOME=/x"]),
            kept(&["env", "X=1", "tool"])
        );
        // A one-off variable first in the environment (`sh -c 'TOKEN=v exec node s.js'`) passes
        // the name check, but the value of a trailing `NAME=value` never shows; the name does.
        let foreign = through(2, &[b"node s.js", b"TOKEN=not-a-key-0123", b"HOME=/x"]);
        assert_eq!(foreign, kept(&["node s.js", "TOKEN=…"]));

        let hit = |argument: &str| reaches_environment(&[argument.as_bytes().to_vec()], &names);
        assert!(hit("HOME=/x") && hit("PATH=") && hit("PROMETHEON_ANY=1"));
        assert!(!hit("HOME") && !hit("=HOME") && !hit("home=/x") && !hit("--path=/x"));
    }

    #[test]
    fn an_argument_area_is_split_at_its_nuls() {
        let args = |bytes: &[u8]| shown(bounded_command_line(bytes)).0;
        assert!(args(b"").is_empty());
        assert_eq!(args(b"node\0server.js\0"), ["node", "server.js"]);
        assert_eq!(args(b"node\0server.js"), ["node", "server.js"]);
        assert_eq!(args(b"\0"), [""]);
        assert_eq!(args(b"a\0\0b\0"), ["a", "", "b"]);
        assert_eq!(args(b"caf\xE9\xFF\0"), ["caf\u{FFFD}\u{FFFD}"]);
    }

    #[test]
    fn a_command_line_is_printable_and_bounded() {
        let dirty = "run\n\u{1b}[2J\0\u{202E}txt.exe\u{2066}\0tab\there\0";
        assert_eq!(
            shown(bounded_command_line(dirty.as_bytes())),
            (
                vec!["run[2J".into(), "txt.exe".into(), "tabhere".into()],
                false,
                0
            )
        );
        let hidden =
            "a\u{2028}b\u{2029}c\0sk\u{200B}-\u{200C}k\u{200D}e\u{2060}y\u{FEFF}\u{AD}\u{E0041}\0";
        let hidden = shown(bounded_command_line(hidden.as_bytes())).0;
        assert_eq!(hidden, ["abc", "sk-key"]);

        let long = format!("{}\0next\0", "€".repeat(2000));
        let long = shown(bounded_command_line(long.as_bytes()));
        assert_eq!(
            long,
            (vec!["€".repeat(COMMAND_LINE_BYTES_MAX / 3)], true, 1)
        );

        let full = format!("{}\0b\0", "x".repeat(COMMAND_LINE_BYTES_MAX));
        let (full, cut, more) = shown(bounded_command_line(full.as_bytes()));
        assert_eq!((full.len(), cut, more), (1, false, 1));

        let mut many = String::new();
        for i in 0..100 {
            let _ = std::fmt::Write::write_fmt(&mut many, format_args!("a{i}\0"));
        }
        let (many, cut, more) = shown(bounded_command_line(many.as_bytes()));
        assert_eq!(many.len(), COMMAND_LINE_ARGUMENTS_MAX);
        assert_eq!(many.last().map(String::as_str), Some("a63"));
        assert_eq!((cut, more), (false, 36));
    }

    #[test]
    fn the_command_line_leaves_through_the_mask_and_is_zeroed() {
        let line = bounded_command_line(b"tool\0--token\0sk-value\0");
        assert_eq!(format!("{line:?}"), "UnmaskedCommandLine(3 arguments)");
        let mut after_token = false;
        let masked = line.into_masked(|a| {
            let shown = if after_token {
                "[key]".to_owned()
            } else {
                a.to_owned()
            };
            after_token = a == "--token";
            shown
        });
        assert_eq!(
            masked.arguments,
            ["tool", "--token", "[key]"],
            "called in order"
        );

        let trailing: [(&[u8], &[&str]); 7] = [
            (b"make\0CC=clang\0", &["make", "CC=…"]),
            (b"env\0X=1\0cmd\0", &["env", "X=1", "cmd"]),
            (b"title\0A=1\0B=2\0\0\0", &["title", "A=…", "B=…", "", ""]),
            (b"A=B\0", &["A=B"]),
            (b"A=B\0C=D\0", &["A=B", "C=…"]),
            (
                b"A=B\0--flag=value\0_x1=2\0",
                &["A=B", "--flag=value", "_x1=…"],
            ),
            (b"tool\x001A=x\0", &["tool", "1A=x"]),
        ];
        for (area, expected) in trailing {
            assert_eq!(shown(bounded_command_line(area)).0, expected);
        }

        let mut line = bounded_command_line(b"tool\0sk-value\0");
        line.wipe();
        assert_eq!(shown(line).0, ["\0".repeat(4), "\0".repeat(8)]);

        fn parse_guarded(bytes: &mut [u8]) -> Result<usize, CommandLineUnavailable> {
            let buffer = ZeroOnDrop(bytes);
            let line = parse_procargs2(buffer.0)?;
            Ok(shown(line).0.len())
        }
        let mut dropped = [0xA5_u8; 64];
        drop(ZeroOnDrop(&mut dropped));
        assert_eq!(dropped, [0; 64]);
        let strings: &[&[u8]] = &[b"tool", b"PROMETHEON_TEST_MARKER_05C=not-a-key-0123456789"];
        for (argc, parsed) in [(1, Ok(1)), (-1, Err(CommandLineUnavailable::NotAvailable))] {
            let mut bytes = procargs(argc, b"/bin/tool", strings);
            assert_eq!(parse_guarded(&mut bytes), parsed);
            assert!(bytes.iter().all(|&b| b == 0), "argc {argc}: not zeroed");
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_native_backend_ends_an_adopted_tree_and_reports_every_service()
    -> Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::process::ExitStatusExt;
        let platform = native_platform_services();
        let mut command = std::process::Command::new("sh");
        command.args(["-c", "sleep 30 & wait"]);
        command.stdin(Stdio::null());
        platform.isolate(&mut command);
        let mut child = command.spawn()?;
        let tree = platform.adopt(child.id())?;
        tree.kill()?;
        assert_eq!(child.wait()?.signal(), Some(libc::SIGKILL));
        let pgid = format!("-{}", child.id());
        let mut settled = false;
        for _ in 0..50 {
            let mut probe = std::process::Command::new("kill");
            probe.args(["-0", "--", &pgid]).stderr(Stdio::null());
            settled = !probe.status()?.success();
            if settled {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(settled, "the grandchild left the group alive");
        let report = platform.capabilities();
        let served: BTreeSet<_> = report.capabilities.iter().map(|r| r.capability).collect();
        assert_eq!(served.len(), 6);
        Ok(())
    }

    #[test]
    fn read_bounded_regular_file_and_write_file_atomically_enforce_safety_invariants()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempfile::tempdir()?;
        let ok_file = tmp.path().join("icon.png");
        write_file_atomically(&ok_file, b"\x89PNG\r\n\x1a\nhello")?;
        assert_eq!(
            read_bounded_regular_file(&ok_file, MAX_ICON_PNG_BYTES)?,
            b"\x89PNG\r\n\x1a\nhello"
        );
        // Atomic overwrite leaves no sibling temp files behind.
        write_file_atomically(&ok_file, b"\x89PNG\r\n\x1a\nupdated")?;
        assert_eq!(
            read_bounded_regular_file(&ok_file, MAX_ICON_PNG_BYTES)?,
            b"\x89PNG\r\n\x1a\nupdated"
        );
        let entries: Vec<_> = std::fs::read_dir(tmp.path())?.collect::<Result<Vec<_>, _>>()?;
        assert_eq!(entries.len(), 1);

        // Oversized file refused.
        let big = tmp.path().join("big.png");
        std::fs::write(&big, vec![0_u8; 64])?;
        assert!(read_bounded_regular_file(&big, 32).is_err());

        // Directory refused.
        assert!(read_bounded_regular_file(tmp.path(), MAX_ICON_PNG_BYTES).is_err());

        // Symlink refused.
        #[cfg(unix)]
        {
            let link = tmp.path().join("link.png");
            std::os::unix::fs::symlink(&ok_file, &link)?;
            assert!(read_bounded_regular_file(&link, MAX_ICON_PNG_BYTES).is_err());
        }
        Ok(())
    }

    #[test]
    fn host_tool_reaper_slot_enforces_hard_cap_and_releases_on_drop() {
        let mut slots = Vec::new();
        for _ in 0..MAX_HOST_TOOL_REAPERS {
            let Some(slot) = HostToolReaperSlot::try_acquire() else {
                break;
            };
            slots.push(slot);
        }
        assert!(HostToolReaperSlot::try_acquire().is_none());
        drop(slots);
        assert!(HostToolReaperSlot::try_acquire().is_some());
    }
}
