//! Follows the record a CLI keeps of its own session, for a CLI whose stream has no token counts
//! before the end (Codex). It calls only `session_record_locator` and `parse_session_record_line`
//! of the class, so it knows no CLI. The record is the CLI's: it is opened read-only, never
//! written or stored, and only counts and plan windows leave it, never prompts or answers. They
//! go to the live log channel as `HarnessTelemetryNote` lines, at most one per
//! [`INVOCATION_PROGRESS_MIN_INTERVAL_MS`] and only when a count changed. No record within a
//! bounded number of looks: nothing is sent.

use std::{
    ffi::OsString,
    io::SeekFrom,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime},
};

use flow_contracts::{
    CliHarnessBackend, HarnessStreamEvent, HarnessTelemetryNote,
    INVOCATION_PROGRESS_MIN_INTERVAL_MS, NodeId, RawLogChunk,
};
use tokio::{
    io::{AsyncReadExt, AsyncSeekExt},
    sync::{mpsc, oneshot},
    task::JoinHandle,
};
use tokio_util::sync::CancellationToken;

use crate::runner::system_chunk;

/// The time between two reads of the record, and so the shortest time between two notes.
const POLL_INTERVAL: Duration = Duration::from_millis(INVOCATION_PROGRESS_MIN_INTERVAL_MS);
/// How many times the record is looked for, one look per interval, before the follower gives up.
const MAX_LOOKS: u32 = 20;
/// How many folder levels below a search folder are looked through (Codex: `YYYY/MM/DD`).
const MAX_SEARCH_DEPTH: usize = 4;
/// The most folder entries one look reads, so a large folder cannot hold a run up.
const MAX_ENTRIES_PER_LOOK: usize = 50_000;
/// The most bytes of the record one read takes in; the rest waits for the next read.
const MAX_READ_BYTES: u64 = 8 * 1024 * 1024;
/// How long a cut run waits for the follower's last read.
const LAST_READ_TIMEOUT: Duration = Duration::from_secs(1);

/// The environment the CLI's process was started with: what its command sets or removes, else
/// the daemon's own. Used only to find the record's folder.
pub(crate) struct ChildEnv(Vec<(OsString, Option<OsString>)>);

impl ChildEnv {
    /// `hidden` (the run ticket's variable) is left out: no record folder is named by it.
    pub(crate) fn of(cmd: &std::process::Command, hidden: Option<&str>) -> Self {
        Self(
            cmd.get_envs()
                .filter(|(name, _)| hidden.is_none_or(|hidden| *name != hidden))
                .map(|(name, value)| (name.to_owned(), value.map(ToOwned::to_owned)))
                .collect(),
        )
    }

    fn var(&self, name: &str) -> Option<OsString> {
        let value = match self.0.iter().find(|(key, _)| key == name) {
            Some((_, value)) => value.clone(),
            None => std::env::var_os(name),
        };
        value.filter(|value| !value.is_empty())
    }

    /// One `SessionRecordLocator::search_dirs` entry as an absolute folder: `~/` is the home
    /// folder and `$NAME/` the variable's value. `None` when it names no absolute folder.
    fn resolve(&self, dir: &str) -> Option<PathBuf> {
        let path = if let Some(rest) = dir.strip_prefix("~/") {
            PathBuf::from(self.var("HOME").or_else(|| self.var("USERPROFILE"))?).join(rest)
        } else if let Some(rest) = dir.strip_prefix('$') {
            let (name, rest) = rest.split_once('/').unwrap_or((rest, ""));
            PathBuf::from(self.var(name)?).join(rest)
        } else {
            PathBuf::from(dir)
        };
        path.is_absolute().then_some(path)
    }
}

/// The follower of one run's session record.
pub(crate) struct RecordFollower {
    pub(crate) backend: Arc<dyn CliHarnessBackend>,
    pub(crate) env: ChildEnv,
    /// The session id of the stream's first `SessionStarted`.
    pub(crate) session: oneshot::Receiver<String>,
    /// When the run began: a record made before it holds what earlier runs of a resumed
    /// session counted, and is read from where it ends.
    pub(crate) run_started: SystemTime,
    /// Cancelled when the run is cut: the follower reads once more and returns what changed.
    pub(crate) stop: CancellationToken,
    pub(crate) log_tx: mpsc::Sender<RawLogChunk>,
    pub(crate) node_id: NodeId,
}

impl RecordFollower {
    /// Follows until `stop`, then returns the newest count it read, sent before or not (empty
    /// when none), for the cut run's last note. The run aborts it instead when it ends by itself.
    pub(crate) fn spawn(self) -> JoinHandle<Vec<HarnessStreamEvent>> {
        tokio::spawn(self.follow())
    }

    async fn follow(mut self) -> Vec<HarnessStreamEvent> {
        let session_id = tokio::select! {
            () = self.stop.cancelled() => return Vec::new(),
            id = &mut self.session => match id {
                Ok(id) => id,
                Err(_) => return Vec::new(),
            },
        };
        let Some(locator) = self.backend.session_record_locator(&session_id) else {
            return Vec::new();
        };
        // Only the first folder that resolves, as the CLI does: with its home variable set, the
        // default folder is never looked through.
        let resolved = locator
            .search_dirs
            .iter()
            .find_map(|dir| self.env.resolve(dir));
        let Some(dir) = resolved else {
            return Vec::new();
        };
        let (mut found, started) = (None, self.run_started);
        for look in 0..MAX_LOOKS {
            if look > 0 && wait_or_stop(&self.stop).await {
                return Vec::new();
            }
            let (dir, suffix) = (dir.clone(), locator.file_name_suffix.clone());
            let search = move || find_record(&dir, &suffix, started);
            found = tokio::task::spawn_blocking(search).await.ok().flatten();
            if found.is_some() {
                break;
            }
        }
        // A record made before the run is a resumed session's: its counts are the whole
        // session's, not this run's, so the run's count is not reported until the end.
        let Some(Some(mut record)) = found else {
            return Vec::new();
        };
        let mut sent = Picture::default();
        loop {
            let stopped = wait_or_stop(&self.stop).await;
            record.read_new(self.backend.as_ref()).await;
            if stopped {
                return record.picture.events();
            }
            if record.picture != sent {
                sent = record.picture.clone();
                let note = HarnessTelemetryNote {
                    events: sent.events(),
                    partial: None,
                };
                // Only to the live channel: a line written into the log file beside the CLI's
                // bytes could split one of its lines.
                let chunk = note
                    .to_log_line()
                    .map(|line| system_chunk(&self.node_id, &line));
                if let Some(chunk) = chunk
                    && self.log_tx.send(chunk).await.is_err()
                {
                    return Vec::new();
                }
            }
        }
    }
}

/// Stops the follower of a cut run and returns its last read, waiting a bounded time for it.
pub(crate) async fn last_record_read(
    stop: &CancellationToken,
    mut task: JoinHandle<Vec<HarnessStreamEvent>>,
) -> Vec<HarnessStreamEvent> {
    stop.cancel();
    match tokio::time::timeout(LAST_READ_TIMEOUT, &mut task).await {
        Ok(Ok(events)) => events,
        Ok(Err(_)) | Err(_) => {
            task.abort();
            Vec::new()
        }
    }
}

/// Waits one interval. `true`: the run was cut, now or during the wait.
async fn wait_or_stop(stop: &CancellationToken) -> bool {
    tokio::select! {
        () = stop.cancelled() => true,
        () = tokio::time::sleep(POLL_INTERVAL) => false,
    }
}

/// The newest token count and plan window of the record. A record states the session's count
/// (scope `Total`), so the newest one is the whole picture.
#[derive(Clone, Default, PartialEq)]
struct Picture {
    usage: Option<HarnessStreamEvent>,
    quota: Option<HarnessStreamEvent>,
}

impl Picture {
    /// Keeps `event` when it is a count or a plan window; nothing else leaves the record.
    fn take(&mut self, event: HarnessStreamEvent) {
        if matches!(event, HarnessStreamEvent::Usage { .. }) {
            self.usage = Some(event);
        } else if matches!(event, HarnessStreamEvent::Quota { .. }) {
            self.quota = Some(event);
        }
    }

    fn events(&self) -> Vec<HarnessStreamEvent> {
        self.usage.iter().chain(&self.quota).cloned().collect()
    }
}

/// The record being followed: where its next read starts and what it has shown so far.
struct Record {
    path: PathBuf,
    offset: u64,
    /// The start of a line the CLI has not finished writing.
    pending: Vec<u8>,
    /// An overlong line's start was dropped: the rest of it, to its line break, is dropped too.
    skipping: bool,
    picture: Picture,
}

impl Record {
    /// Reads what the CLI added since the last read. A line counts once it is complete.
    async fn read_new(&mut self, backend: &dyn CliHarnessBackend) {
        let Ok(mut file) = tokio::fs::File::open(&self.path).await else {
            return;
        };
        if file.seek(SeekFrom::Start(self.offset)).await.is_err() {
            return;
        }
        let mut bytes = Vec::new();
        if file
            .take(MAX_READ_BYTES)
            .read_to_end(&mut bytes)
            .await
            .is_err()
        {
            return;
        }
        self.offset = self
            .offset
            .saturating_add(u64::try_from(bytes.len()).unwrap_or(MAX_READ_BYTES));
        self.pending.extend_from_slice(&bytes);
        // Split once at the last line break; the unfinished tail waits for the next read.
        if let Some(last) = self.pending.iter().rposition(|byte| *byte == b'\n') {
            let tail = self.pending.split_off(last + 1);
            let lines = std::mem::replace(&mut self.pending, tail);
            let skip = usize::from(std::mem::take(&mut self.skipping));
            for line in lines.split(|byte| *byte == b'\n').skip(skip) {
                let line = String::from_utf8_lossy(line);
                for event in backend.parse_session_record_line(line.trim_end()) {
                    self.picture.take(event);
                }
            }
        }
        if u64::try_from(self.pending.len()).unwrap_or(u64::MAX) > MAX_READ_BYTES {
            self.pending = Vec::new();
            self.skipping = true;
        }
    }
}

/// The newest file whose name ends with `suffix` below `dir`: `None` while there is none,
/// `Some(None)` when it was made before the run (it is not followed), else the record to read
/// from its start. On a file system that keeps whole seconds a new record can look older than
/// the run, and one that keeps no creation time cannot tell: neither is followed, and the run's
/// count waits for its end.
fn find_record(dir: &Path, suffix: &str, run_started: SystemTime) -> Option<Option<Record>> {
    let (mut budget, mut newest) = (MAX_ENTRIES_PER_LOOK, None);
    walk(dir, suffix, MAX_SEARCH_DEPTH, &mut budget, &mut newest);
    let (_, path) = newest?;
    let meta = std::fs::metadata(&path).ok()?;
    let made = meta.created().ok();
    Some(
        (!made.is_none_or(|made| made < run_started)).then(|| Record {
            path,
            offset: 0,
            pending: Vec::new(),
            skipping: false,
            picture: Picture::default(),
        }),
    )
}

fn walk(
    dir: &Path,
    suffix: &str,
    depth: usize,
    budget: &mut usize,
    newest: &mut Option<(SystemTime, PathBuf)>,
) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Some(left) = budget.checked_sub(1) else {
            return;
        };
        *budget = left;
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            if let Some(below) = depth.checked_sub(1) {
                walk(&entry.path(), suffix, below, budget, newest);
            }
        } else if kind.is_file() && entry.file_name().to_string_lossy().ends_with(suffix) {
            let modified = (entry.metadata().and_then(|meta| meta.modified()))
                .unwrap_or(SystemTime::UNIX_EPOCH);
            if newest.as_ref().is_none_or(|(seen, _)| modified > *seen) {
                *newest = Some((modified, entry.path()));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_record_is_found_below_the_resolved_folder_and_one_made_before_the_run_is_not_followed()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempfile::TempDir::new()?;
        let mut cmd = std::process::Command::new("cli");
        cmd.env("CODEX_HOME", tmp.path())
            .env("HOME", tmp.path().join("home"));
        let env = ChildEnv::of(&cmd, None);
        let sessions = tmp.path().join("sessions");
        assert_eq!(env.resolve("$CODEX_HOME/sessions"), Some(sessions.clone()));
        let home_dir = tmp.path().join("home/.codex/sessions");
        assert_eq!(env.resolve("~/.codex/sessions"), Some(home_dir));
        assert_eq!(env.resolve("relative/sessions"), None);

        let record = sessions.join("2026/12/20/rollout-2026-12-20T09-00-00-thr_1.jsonl");
        let too_deep = sessions.join("a/b/c/d/e/rollout-thr_2.jsonl");
        for file in [&record, &too_deep] {
            std::fs::create_dir_all(file.parent().ok_or("no folder")?)?;
            std::fs::write(file, "an earlier run\n")?;
        }
        // Made before the run: a resumed session, whose counts are the whole session's.
        let found = find_record(&sessions, "-thr_1.jsonl", SystemTime::now()).ok_or("none")?;
        assert!(found.is_none());
        // Made during the run: all of it is this run's.
        let found = find_record(&sessions, "-thr_1.jsonl", SystemTime::UNIX_EPOCH).ok_or("-")?;
        let found = found.ok_or("not followed")?;
        assert_eq!((found.path, found.offset), (record, 0));
        assert!(find_record(&sessions, "-thr_2.jsonl", SystemTime::now()).is_none());
        assert!(find_record(&sessions, "-thr_9.jsonl", SystemTime::now()).is_none());
        Ok(())
    }
}
