#![cfg(unix)]
#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! The process watch of a run, end to end with the fake CLI (INSIDE-05B). A shell starts the
//! children and then becomes the fake CLI (`exec`), so they are the CLI's own children.

use std::{
    collections::BTreeMap,
    error::Error,
    num::NonZeroU32,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use flow_contracts::{
    ContractError, ContractResult, HARNESS_INSIDE_LINE_PREFIX, HarnessAdapter, HarnessCommandLine,
    HarnessInsideNote, HarnessOutcome, HarnessRequest, LogStream, NodeId, ProcessEndedBy,
    ProcessKind, ProcessWatchPolicy, ProcessWatchSettings, RawLogChunk, RunId, RunProcessRecord,
};
use flow_harnesses::{HeadlessHarnessAdapter, inspect_process_identity};
use tempfile::TempDir;
use tokio::{sync::mpsc, task::JoinHandle};
use tokio_util::sync::CancellationToken;

type TestResult = Result<(), Box<dyn Error>>;

const MARKER: &str = "watch-marker-7f3a";

/// The program's name as given; the run's CLI is `Cli`. Notes any command line it is given.
#[derive(Default)]
struct NamesOnly {
    given_a_command_line: AtomicBool,
}

impl ProcessWatchPolicy for NamesOnly {
    fn settings(&self) -> ProcessWatchSettings {
        ProcessWatchSettings {
            poll_secs: NonZeroU32::MIN,
            min_duration_secs: 2,
            max_per_run: 200,
        }
    }

    fn describe(
        &self,
        program: &str,
        line: Option<&str>,
        is_run_cli: bool,
    ) -> (ProcessKind, String) {
        if line.is_some() {
            self.given_a_command_line.store(true, Ordering::SeqCst);
        }
        let kind = if is_run_cli {
            ProcessKind::Cli
        } else {
            ProcessKind::Program
        };
        (kind, program.to_owned())
    }
}

/// Ends the test's processes by their own pid, only while that pid has the start token read
/// first, also when an assertion fails.
struct EndOnDrop(Vec<(u32, Option<String>)>);

impl EndOnDrop {
    fn of(pids: &[u32]) -> Self {
        Self(pids.iter().map(|&pid| (pid, token_of(pid))).collect())
    }

    fn alive(&self, pid: u32) -> bool {
        let first = self
            .0
            .iter()
            .find(|(p, _)| *p == pid)
            .and_then(|(_, t)| t.clone());
        first.is_some() && token_of(pid) == first
    }

    async fn ended(&self, pid: u32) -> bool {
        for _ in 0..300 {
            if !self.alive(pid) {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        false
    }
}

impl Drop for EndOnDrop {
    fn drop(&mut self) {
        for (pid, _) in &self.0 {
            if self.alive(*pid) {
                let pid = pid.to_string();
                let _ = std::process::Command::new("kill")
                    .args(["-KILL", &pid])
                    .status();
            }
        }
    }
}

fn token_of(pid: u32) -> Option<String> {
    inspect_process_identity(pid).and_then(|identity| identity.start_token)
}

/// `/bin/sh -c script`, with the fake CLI as `$0` and `args` from `$1`.
fn request(dir: &Path, script: &str, args: &[&str]) -> HarnessRequest {
    let fake = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/fake-harness");
    let mut all = vec!["-c".to_owned(), script.to_owned()];
    all.push(fake.to_string_lossy().into_owned());
    all.extend(args.iter().map(|arg| (*arg).to_owned()));
    HarnessRequest {
        run_id: RunId::from("run-watch"),
        node_id: NodeId::from("watch-node"),
        iteration: 1,
        harness_id: None,
        command_line: HarnessCommandLine {
            program: "/bin/sh".to_owned(),
            args: all,
            ..HarnessCommandLine::default()
        },
        output_globs: Vec::new(),
        workdir: dir.to_path_buf(),
        scratch_dir: dir.to_path_buf(),
        log_file: dir.join("logs/watch.log"),
        inputs: BTreeMap::new(),
        tool_access: None,
    }
}

type Run = JoinHandle<ContractResult<HarnessOutcome>>;

fn start(
    adapter: HeadlessHarnessAdapter,
    req: HarnessRequest,
) -> (Run, mpsc::Receiver<RawLogChunk>, CancellationToken) {
    let (log_tx, log_rx) = mpsc::channel(256);
    let cancel = CancellationToken::new();
    let stop = cancel.clone();
    let run = tokio::spawn(async move { adapter.execute(req, log_tx, stop).await });
    (run, log_rx, cancel)
}

fn watched(policy: &Arc<NamesOnly>) -> HeadlessHarnessAdapter {
    HeadlessHarnessAdapter::new(100).with_process_watch(Arc::<NamesOnly>::clone(policy))
}

/// The next note on the live channel; `None` once it closed.
async fn next_note(rx: &mut mpsc::Receiver<RawLogChunk>) -> Option<String> {
    loop {
        let chunk = tokio::time::timeout(Duration::from_secs(30), rx.recv())
            .await
            .ok()??;
        let text = String::from_utf8_lossy(&chunk.bytes);
        let line = text
            .lines()
            .find(|l| l.starts_with(HARNESS_INSIDE_LINE_PREFIX));
        if let (LogStream::System, Some(line)) = (chunk.stream, line) {
            return Some(line.to_owned());
        }
    }
}

async fn all_notes(rx: &mut mpsc::Receiver<RawLogChunk>) -> Vec<String> {
    let mut lines = Vec::new();
    while let Some(line) = next_note(rx).await {
        lines.push(line);
    }
    lines
}

/// The rows the notes give, the newest of each.
fn rows(lines: &[String]) -> Vec<RunProcessRecord> {
    let mut rows = BTreeMap::new();
    for note in lines
        .iter()
        .filter_map(|l| HarnessInsideNote::from_log_line(l))
    {
        for row in note.processes {
            rows.insert((row.pid, row.first_seen_utc_ms), row);
        }
    }
    rows.into_values().collect()
}

fn row(rows: &[RunProcessRecord], pid: u32) -> Result<&RunProcessRecord, String> {
    rows.iter()
        .find(|r| r.pid == pid)
        .ok_or_else(|| format!("no row {pid}: {rows:?}"))
}

/// The pid a child's shell wrote to `file`.
async fn pid_in(file: &Path) -> Result<u32, String> {
    for _ in 0..500 {
        let raw = std::fs::read_to_string(file).unwrap_or_default();
        if let Some(pid) = raw.strip_suffix('\n').and_then(|p| p.parse().ok()) {
            return Ok(pid);
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    Err(format!("no pid in {}", file.display()))
}

const QUIET: &str = "</dev/null >/dev/null 2>&1";

#[tokio::test]
async fn a_long_child_is_kept_a_short_one_is_not_and_no_argument_is_told() -> TestResult {
    let tmp = TempDir::new()?;
    let (short, long) = (tmp.path().join("short.pid"), tmp.path().join("long.pid"));
    let script = format!(
        r#"sleep 1 {QUIET} & echo $! > "$2"; sleep 5 {QUIET} & echo $! > "$3"; exec "$0" --sleep-ms 6000 --prompt "$1""#
    );
    let paths = [short.to_string_lossy(), long.to_string_lossy()];
    let req = request(tmp.path(), &script, &[MARKER, &paths[0], &paths[1]]);
    let policy = Arc::new(NamesOnly::default());
    let (run, mut rx, _cancel) = start(watched(&policy), req);
    let (short, long) = (pid_in(&short).await?, pid_in(&long).await?);
    let _end = EndOnDrop::of(&[short, long]);

    let lines = all_notes(&mut rx).await;
    assert_eq!(run.await??.exit_code, 0);
    let rows = rows(&lines);
    assert!(rows.iter().all(|r| r.pid != short), "{rows:?}");
    let long = row(&rows, long)?;
    assert_eq!(
        (long.kind, long.command.as_str()),
        (ProcessKind::Program, "sleep")
    );
    assert!(!long.left_running && long.ended_by.is_none(), "{long:?}");
    let cli = rows.iter().find(|r| r.kind == ProcessKind::Cli);
    assert_eq!(cli.map(|r| r.command.as_str()), Some("node"), "{rows:?}");
    // The CLI's own arguments hold the marker: no note does.
    assert!(lines.iter().all(|line| !line.contains(MARKER)), "{lines:?}");
    assert!(!policy.given_a_command_line.load(Ordering::SeqCst));
    Ok(())
}

/// `set -m` puts the second child in a group of its own, which the run's cleanup does not end.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_child_alive_at_the_end_is_left_running_and_ended_only_when_in_the_group() -> TestResult {
    let tmp = TempDir::new()?;
    let (inside, outside) = (tmp.path().join("in.pid"), tmp.path().join("out.pid"));
    let script = format!(
        r#"sleep 20 {QUIET} & echo $! > "$1"; set -m; sleep 21 {QUIET} & echo $! > "$2"; exec "$0" --sleep-ms 3000"#
    );
    let paths = [inside.to_string_lossy(), outside.to_string_lossy()];
    let req = request(tmp.path(), &script, &[&paths[0], &paths[1]]);
    let (run, mut rx, _cancel) = start(watched(&Arc::default()), req);
    let (inside, outside) = (pid_in(&inside).await?, pid_in(&outside).await?);
    let end = EndOnDrop::of(&[inside, outside]);

    let lines = all_notes(&mut rx).await;
    assert_eq!(run.await??.exit_code, 0);
    let rows = rows(&lines);
    let (kept_inside, kept_outside) = (row(&rows, inside)?, row(&rows, outside)?);
    assert_eq!(
        (kept_inside.left_running, kept_inside.ended_by),
        (true, Some(ProcessEndedBy::Run))
    );
    assert_eq!(
        (kept_outside.left_running, kept_outside.ended_by),
        (true, None)
    );
    assert!(end.ended(inside).await, "the run's cleanup ends its group");
    assert!(
        end.alive(outside),
        "the process that left the group lives on"
    );
    Ok(())
}

enum Stop {
    Cancel,
    Cut,
}

/// The run is stopped once its child is kept; its last note tells the child was alive.
async fn the_last_note_comes_after(stop: Stop) -> TestResult {
    let tmp = TempDir::new()?;
    let file = tmp.path().join("child.pid");
    let script = format!(r#"sleep 20 {QUIET} & echo $! > "$1"; exec "$0" --sleep-ms 20000"#);
    let req = request(tmp.path(), &script, &[&file.to_string_lossy()]);
    let (run, mut rx, cancel) = start(watched(&Arc::default()), req);
    let child = pid_in(&file).await?;
    let end = EndOnDrop::of(&[child]);
    loop {
        let line = next_note(&mut rx)
            .await
            .ok_or("the run ended before its child was kept")?;
        if rows(&[line]).iter().any(|r| r.pid == child) {
            break;
        }
    }
    match stop {
        Stop::Cancel => cancel.cancel(),
        Stop::Cut => run.abort(),
    }
    let after = all_notes(&mut rx).await;
    let rows = rows(&after);
    let last = row(&rows, child)?;
    assert_eq!(
        (last.left_running, last.ended_by),
        (true, Some(ProcessEndedBy::Run))
    );
    let result = run.await;
    match stop {
        Stop::Cancel => assert!(matches!(result, Ok(Err(ContractError::Cancelled)))),
        Stop::Cut => assert!(result.is_err_and(|err| err.is_cancelled())),
    }
    assert!(end.ended(child).await, "the run's group is ended");
    Ok(())
}

#[tokio::test]
async fn a_cancelled_run_sends_its_last_note() -> TestResult {
    the_last_note_comes_after(Stop::Cancel).await
}

#[tokio::test]
async fn a_cut_run_sends_its_last_note() -> TestResult {
    the_last_note_comes_after(Stop::Cut).await
}

#[tokio::test]
async fn without_a_policy_nothing_is_watched() -> TestResult {
    let tmp = TempDir::new()?;
    let file = tmp.path().join("child.pid");
    let script = format!(r#"sleep 3 {QUIET} & echo $! > "$1"; exec "$0" --sleep-ms 3000"#);
    let req = request(tmp.path(), &script, &[&file.to_string_lossy()]);
    let (run, mut rx, _cancel) = start(HeadlessHarnessAdapter::new(100), req);
    let _end = EndOnDrop::of(&[pid_in(&file).await?]);
    assert_eq!(all_notes(&mut rx).await, Vec::<String>::new());
    assert_eq!(run.await??.exit_code, 0);
    Ok(())
}
