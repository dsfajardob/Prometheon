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
    let mut keep: Vec<bool> = rows
        .iter()
        .map(|(id, _)| id.pid == root || id.pgid == Some(pgid))
        .collect();
    let mut parents: Vec<u32> = rows
        .iter()
        .zip(&keep)
        .filter_map(|((id, _), kept)| kept.then_some(id.pid))
        .chain([root])
        .collect();
    while let Some(parent) = parents.pop() {
        for ((id, ppid), kept) in rows.iter().zip(keep.iter_mut()) {
            if *ppid == parent && !*kept {
                *kept = true;
                parents.push(id.pid);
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
            let root_start_token = child
                .id()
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
            libc::c_int::try_from(std::mem::size_of_val(&buf)),
        ) else {
            return (Vec::new(), false);
        };
        // SAFETY: `buf` has `size` writable bytes and the call writes pids into it, no more.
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
        let mut seen = vec![pgid];
        seen.extend(group.iter().copied().filter(|&pid| pid != pgid));
        let mut next = 0;
        while let Some(&parent) = seen.get(next) {
            next += 1;
            if seen.len() >= super::RUN_PROCESSES_SCANNED_MAX {
                break;
            }
            let (children, children_full) = children_of(parent);
            full |= children_full;
            for child in children {
                if !seen.contains(&child) {
                    seen.push(child);
                }
            }
        }
        let unseen = seen.len().saturating_sub(super::RUN_PROCESSES_SCANNED_MAX);
        seen.truncate(super::RUN_PROCESSES_SCANNED_MAX);
        let processes = seen
            .iter()
            .filter_map(|&pid| {
                let (identity, parent_pid) = read(pid)?;
                let in_group = identity.pgid.map_or(group.contains(&pid), |g| g == pgid);
                let belongs = in_group || parent_pid.is_some_and(|p| seen.contains(&p));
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
        let info_size = libc::c_int::try_from(std::mem::size_of::<libc::proc_bsdinfo>()).ok()?;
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
            let _ = child.start_kill();
            let _ = tokio::time::timeout(Duration::from_millis(grace_ms), child.wait()).await;
            let _ = self.end_group();
            let _ = child.wait().await;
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
}
