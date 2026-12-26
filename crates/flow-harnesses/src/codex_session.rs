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
    INVOCATION_PROGRESS_MIN_INTERVAL_MS, NodeId, RawLogChunk, SubAgentEnd, SubAgentStart,
    SubAgentStreamEvent, SubRunTokens, UsageScope, live_line,
};
use serde_json::{Map, Value};
use tokio::{
    io::{AsyncReadExt, AsyncSeekExt},
    sync::{mpsc, oneshot},
    task::JoinHandle,
};
use tokio_util::sync::CancellationToken;

use crate::{classes::build_usage_event, parser::first_non_empty_str, runner::system_chunk};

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
        // The session id first: a run shorter than one look has both by its end, and its
        // record is still read once.
        let session_id = tokio::select! {
            biased;
            id = &mut self.session => match id {
                Ok(id) => id,
                Err(_) => return Vec::new(),
            },
            () = self.stop.cancelled() => return Vec::new(),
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
            // Once the run stops, one last look: a run shorter than a look made its record by now.
            let stopped = look > 0 && wait_or_stop(&self.stop).await;
            let (dir, suffix) = (dir.clone(), locator.file_name_suffix.clone());
            let search = move || find_record(&dir, &suffix, started);
            found = tokio::task::spawn_blocking(search).await.ok().flatten();
            if found.is_some() || stopped {
                break;
            }
        }
        let Some(mut record) = found else {
            return Vec::new();
        };
        let mut sent = Vec::new();
        loop {
            let stopped = wait_or_stop(&self.stop).await;
            record.read_new(self.backend.as_ref()).await;
            if stopped {
                return record.events();
            }
            let now = record.events();
            if now != sent {
                sent = now;
                let note = HarnessTelemetryNote {
                    events: sent.clone(),
                    partial: None,
                    times: None,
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
    /// The newest reading of each plan window, by its key (FTR-METER).
    windows: Vec<HarnessStreamEvent>,
}

impl Picture {
    /// Keeps `event` when it is a count or a plan window; nothing else leaves the record.
    fn take(&mut self, event: HarnessStreamEvent) {
        if matches!(event, HarnessStreamEvent::Usage { .. }) {
            self.usage = Some(event);
        } else if matches!(event, HarnessStreamEvent::Quota { .. }) {
            self.quota = Some(event);
        } else if let HarnessStreamEvent::PlanWindow { sample } = &event {
            let key = sample.window_key.clone();
            self.windows.retain(|kept| {
                !matches!(kept, HarnessStreamEvent::PlanWindow { sample } if sample.window_key == key)
            });
            self.windows.push(event);
        }
    }

    fn events(&self) -> Vec<HarnessStreamEvent> {
        (self.usage.iter().chain(&self.quota).chain(&self.windows))
            .cloned()
            .collect()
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
    /// A record made before the run (a resumed session's): read from where it ended when the
    /// run started, and only its plan windows are given, its counts being the whole session's.
    windows_only: bool,
}

impl Record {
    /// What the record shows of this run.
    fn events(&self) -> Vec<HarnessStreamEvent> {
        if self.windows_only {
            self.picture.windows.clone()
        } else {
            self.picture.events()
        }
    }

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
/// The record to follow: from its start when it was made during the run, else (a resumed
/// session's) from its size now, for its plan windows only. It is found as soon as the stream
/// names its session, which Codex does before a model turn writes its first count line. On a file system that keeps whole
/// seconds a new record can look older than the run, and one that keeps no creation time
/// cannot tell: both are read as resumed, and the run's count waits for its end.
fn find_record(dir: &Path, suffix: &str, run_started: SystemTime) -> Option<Record> {
    let (mut budget, mut newest) = (MAX_ENTRIES_PER_LOOK, None);
    walk(dir, suffix, MAX_SEARCH_DEPTH, &mut budget, &mut newest);
    let (_, path) = newest?;
    let meta = std::fs::metadata(&path).ok()?;
    let made = meta.created().ok();
    let resumed = made.is_none_or(|made| made < run_started);
    Some(Record {
        path,
        offset: if resumed { meta.len() } else { 0 },
        pending: Vec::new(),
        skipping: false,
        picture: Picture::default(),
        windows_only: resumed,
    })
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

fn codex_cache_write(u: &Map<String, Value>) -> Option<u64> {
    u.get("cache_write_input_tokens")
        .or_else(|| u.get("cache_creation_input_tokens"))
        .or_else(|| u.get("cache_write_tokens"))
        .and_then(Value::as_u64)
}

fn codex_reasoning(u: &Map<String, Value>) -> Option<u64> {
    u.get("reasoning_tokens")
        .or_else(|| u.get("reasoning_output_tokens"))
        .and_then(Value::as_u64)
        .or_else(|| {
            u.get("output_tokens_details")
                .and_then(Value::as_object)
                .and_then(|d| d.get("reasoning_tokens"))
                .and_then(Value::as_u64)
        })
}

fn clean_line(map: &Map<String, Value>, keys: &[&str]) -> Option<String> {
    first_non_empty_str(map, keys)
        .map(live_line)
        .filter(|s| !s.is_empty())
}

fn json_lines(jsonl: &str) -> impl Iterator<Item = Map<String, Value>> + '_ {
    jsonl
        .lines()
        .filter_map(|raw| serde_json::from_str::<Map<String, Value>>(raw.trim()).ok())
}

pub(crate) fn codex_usage_event_from_obj(
    u: &Map<String, Value>,
    model: Option<String>,
    scope: UsageScope,
) -> Option<HarnessStreamEvent> {
    let cached = u.get("cached_input_tokens").and_then(Value::as_u64);
    let fresh_input = u
        .get("input_tokens")
        .and_then(Value::as_u64)
        .map(|raw| raw.saturating_sub(cached.unwrap_or(0)));
    build_usage_event(
        fresh_input,
        u.get("output_tokens").and_then(Value::as_u64),
        codex_cache_write(u),
        cached,
        codex_reasoning(u),
        u.get("cost_usd").and_then(Value::as_f64),
        model,
        scope,
    )
}

/// Pure. Reads a Codex usage object into [`SubRunTokens`] using the same uncached-input split
/// as [`HarnessStreamEvent::Usage`]. Any count the object does not hold stays `None` (never `0`).
#[must_use]
pub fn codex_sub_run_tokens(u: &Map<String, Value>) -> Option<SubRunTokens> {
    let (cached, cache_write) = (
        u.get("cached_input_tokens").and_then(Value::as_u64),
        codex_cache_write(u),
    );
    let input_tokens = u.get("input_tokens").and_then(Value::as_u64).map(|raw| {
        raw.saturating_sub(cached.unwrap_or(0))
            .saturating_add(cache_write.unwrap_or(0))
    });
    let output_tokens = u.get("output_tokens").and_then(Value::as_u64);
    let total_tokens = (input_tokens.is_none() && output_tokens.is_none())
        .then(|| u.get("total_tokens").and_then(Value::as_u64))
        .flatten();
    let tokens = SubRunTokens {
        input_tokens,
        output_tokens,
        cached_input_tokens: cached,
        cache_write_tokens: cache_write,
        reasoning_tokens: codex_reasoning(u),
        total_tokens,
        cost_usd: u.get("cost_usd").and_then(Value::as_f64),
    };
    (tokens != SubRunTokens::default()).then_some(tokens)
}

pub(crate) fn parse_sub_agent_activity_item(
    item: &Map<String, Value>,
    parent_cli_ref: Option<String>,
) -> Vec<SubAgentStreamEvent> {
    let Some(cli_ref) = clean_line(item, &["agent_thread_id"]) else {
        return Vec::new();
    };
    if parent_cli_ref.as_deref() == Some(cli_ref.as_str()) {
        return Vec::new();
    }
    let (task, model) = (
        clean_line(item, &["agent_path"]),
        clean_line(item, &["model"]),
    );
    let tokens = item
        .get("usage")
        .or_else(|| item.get("token_usage"))
        .and_then(Value::as_object)
        .and_then(codex_sub_run_tokens);
    match item.get("kind").and_then(Value::as_str) {
        Some("started") => vec![SubAgentStreamEvent::Started(SubAgentStart {
            cli_ref,
            parent_cli_ref,
            task,
            model,
            ..SubAgentStart::default()
        })],
        Some(kind @ ("completed" | "failed" | "errored")) => {
            vec![SubAgentStreamEvent::Ended(SubAgentEnd {
                cli_ref,
                ok: Some(kind == "completed"),
                tokens,
                model,
                ..SubAgentEnd::default()
            })]
        }
        Some(_) | None => Vec::new(),
    }
}

struct ScannedChild {
    cli_ref: String,
    start: SubAgentStart,
    model: Option<String>,
    tokens: Option<SubRunTokens>,
    activities: Vec<SubAgentStreamEvent>,
    ended: Option<(Option<bool>, Option<String>)>,
}

fn parse_child_meta(record_jsonl: &str) -> Option<(String, u64, SubAgentStart)> {
    for map in json_lines(record_jsonl) {
        if map.get("type").and_then(Value::as_str) != Some("session_meta") {
            continue;
        }
        let Some(p) = map.get("payload").and_then(Value::as_object) else {
            continue;
        };
        let sub = p
            .get("source")
            .and_then(Value::as_object)
            .and_then(|s| s.get("subagent"));
        if p.get("thread_source").and_then(Value::as_str) != Some("subagent") && sub.is_none() {
            continue;
        }
        let cli_ref = clean_line(p, &["id"])?;
        let start_ord = p
            .get("subagent_history_start_ordinal")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let sp = sub
            .and_then(Value::as_object)
            .and_then(|s| s.get("thread_spawn"))
            .and_then(Value::as_object);
        let field = |k: &[&str]| clean_line(p, k).or_else(|| sp.and_then(|s| clean_line(s, k)));
        let parent_id = sp
            .and_then(|s| clean_line(s, &["parent_thread_id"]))
            .or_else(|| clean_line(p, &["parent_thread_id"]));
        let nested = match sp.and_then(|s| s.get("depth")).and_then(Value::as_u64) {
            Some(d) => d > 1,
            None => {
                clean_line(p, &["session_id"]).is_some_and(|sid| parent_id.as_ref() != Some(&sid))
            }
        };
        let start = SubAgentStart {
            cli_ref: cli_ref.clone(),
            parent_cli_ref: parent_id.filter(|_| nested),
            kind: sp
                .and_then(|s| clean_line(s, &["agent_role"]))
                .or_else(|| clean_line(p, &["agent_role"])),
            name: field(&["agent_nickname"]),
            task: field(&["agent_path"]),
            ..SubAgentStart::default()
        };
        return Some((cli_ref, start_ord, start));
    }
    None
}

fn parse_child_item(cli_ref: &str, item: &Map<String, Value>) -> Vec<SubAgentStreamEvent> {
    let act = |event| SubAgentStreamEvent::Activity {
        cli_ref: cli_ref.to_owned(),
        event,
    };
    match item.get("type").and_then(Value::as_str) {
        Some("AgentMessage") => item
            .get("content")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_object)
            .filter(|p| matches!(p.get("type").and_then(Value::as_str), Some("Text" | "text")))
            .filter_map(|p| first_non_empty_str(p, &["text"]))
            .map(|t| act(HarnessStreamEvent::Text { text: t.to_owned() }))
            .collect(),
        Some("Reasoning") => first_non_empty_str(item, &["text"])
            .map(|t| act(HarnessStreamEvent::Reasoning { text: t.to_owned() }))
            .into_iter()
            .collect(),
        Some("CommandExecution") => {
            let call_id = first_non_empty_str(item, &["id"]).map(str::to_owned);
            let cmd = first_non_empty_str(item, &["command"]).map_or_else(
                || {
                    item.get("command")
                        .and_then(Value::as_array)
                        .map(|a| {
                            a.iter()
                                .filter_map(Value::as_str)
                                .collect::<Vec<_>>()
                                .join(" ")
                        })
                        .unwrap_or_default()
                },
                str::to_owned,
            );
            let ok = item.get("exit_code").and_then(Value::as_i64) == Some(0);
            let out = item
                .get("aggregated_output")
                .and_then(Value::as_str)
                .map_or_else(|| cmd.clone(), str::to_owned);
            let name = "command_execution".to_owned();
            vec![
                act(HarnessStreamEvent::ToolCall {
                    name: name.clone(),
                    summary: cmd,
                    call_id: call_id.clone(),
                }),
                act(HarnessStreamEvent::ToolResult {
                    name,
                    ok,
                    summary: out,
                    call_id,
                }),
            ]
        }
        Some("SubAgentActivity") => parse_sub_agent_activity_item(item, Some(cli_ref.to_owned())),
        Some(_) | None => Vec::new(),
    }
}

fn scan_child_record(record_jsonl: &str) -> Option<ScannedChild> {
    let (cli_ref, start_ord, start) = parse_child_meta(record_jsonl)?;
    let (mut model, mut tokens, mut activities, mut ended) = (None, None, Vec::new(), None);
    for map in json_lines(record_jsonl) {
        let after_fork = match map.get("ordinal").and_then(Value::as_u64) {
            Some(ord) => ord >= start_ord,
            None => start_ord == 0,
        };
        if !after_fork {
            continue;
        }
        let Some(p) = map.get("payload").and_then(Value::as_object) else {
            continue;
        };
        let own_thread = first_non_empty_str(p, &["thread_id"]).is_none_or(|tid| tid == cli_ref);
        match map.get("type").and_then(Value::as_str) {
            Some("turn_context") if model.is_none() => model = clean_line(p, &["model"]),
            Some("token_usage_record") if own_thread => {
                if model.is_none() {
                    model = clean_line(p, &["model"]);
                }
                tokens = p
                    .get("thread_token_usage")
                    .or_else(|| p.get("turn_token_usage"))
                    .and_then(Value::as_object)
                    .and_then(codex_sub_run_tokens)
                    .or(tokens);
            }
            Some("event_msg") => match p.get("type").and_then(Value::as_str) {
                Some("token_count") => {
                    tokens = p
                        .get("info")
                        .and_then(|i| i.get("total_token_usage"))
                        .and_then(Value::as_object)
                        .and_then(codex_sub_run_tokens)
                        .or(tokens);
                }
                Some("item_completed") if own_thread => {
                    if let Some(item) = p.get("item").and_then(Value::as_object) {
                        activities.extend(parse_child_item(&cli_ref, item));
                    }
                }
                Some("task_complete") => {
                    ended = Some((
                        Some(true),
                        first_non_empty_str(p, &["last_agent_message"]).map(str::to_owned),
                    ));
                }
                Some("turn_aborted") => {
                    ended = Some((
                        Some(false),
                        first_non_empty_str(p, &["reason"]).map(str::to_owned),
                    ));
                }
                Some(_) | None => {}
            },
            Some(_) | None => {}
        }
    }
    Some(ScannedChild {
        cli_ref,
        start,
        model,
        tokens,
        activities,
        ended,
    })
}

/// Pure. Reads a Codex sub-agent's own token usage from its child session record JSONL.
/// Returns `None` (never `0`) when the record is not a sub-agent record or holds no counts.
#[must_use]
pub fn parse_codex_child_session_tokens(record_jsonl: &str) -> Option<SubRunTokens> {
    scan_child_record(record_jsonl).and_then(|s| s.tokens)
}

/// Pure. Reads a Codex child session record JSONL into [`SubAgentStreamEvent`]s (`Started`,
/// `Activity` without partial `Usage`, and `Ended` carrying the child's final `tokens` when
/// `task_complete` or `turn_aborted` occurred after `subagent_history_start_ordinal`).
#[must_use]
pub fn parse_codex_child_session_events(record_jsonl: &str) -> Vec<SubAgentStreamEvent> {
    let Some(mut s) = scan_child_record(record_jsonl) else {
        return Vec::new();
    };
    s.start.model.clone_from(&s.model);
    let mut events = Vec::with_capacity(s.activities.len() + 2);
    events.push(SubAgentStreamEvent::Started(s.start));
    events.extend(s.activities);
    if let Some((ok, result)) = s.ended {
        events.push(SubAgentStreamEvent::Ended(SubAgentEnd {
            cli_ref: s.cli_ref,
            ok,
            result,
            tokens: s.tokens,
            model: s.model,
        }));
    }
    events
}

/// Pure. Reads `SubAgentActivity` items (`started` and `completed` with `agent_thread_id`)
/// from one line of a parent Codex session record (`codex-session-record-parent.jsonl`).
#[must_use]
pub fn parse_codex_parent_session_sub_agent_line(line: &str) -> Vec<SubAgentStreamEvent> {
    let Ok(Value::Object(map)) = serde_json::from_str::<Value>(line.trim()) else {
        return Vec::new();
    };
    let item = (map.get("type").and_then(Value::as_str) == Some("event_msg"))
        .then(|| map.get("payload").and_then(Value::as_object))
        .flatten()
        .filter(|p| p.get("type").and_then(Value::as_str) == Some("item_completed"))
        .and_then(|p| p.get("item").and_then(Value::as_object))
        .filter(|i| i.get("type").and_then(Value::as_str) == Some("SubAgentActivity"));
    item.map_or_else(Vec::new, |i| parse_sub_agent_activity_item(i, None))
}

/// Pure. Reads each turn's own usage (`(turn_id, HarnessStreamEvent::Usage)`) from a Codex
/// session record's `token_usage_record` lines (`turn_token_usage`).
#[must_use]
pub fn parse_codex_session_turn_usages(record_jsonl: &str) -> Vec<(String, HarnessStreamEvent)> {
    let mut turns: Vec<(String, HarnessStreamEvent)> = Vec::new();
    for map in json_lines(record_jsonl) {
        if map.get("type").and_then(Value::as_str) != Some("token_usage_record") {
            continue;
        }
        let Some(p) = map.get("payload").and_then(Value::as_object) else {
            continue;
        };
        let Some(turn_id) = first_non_empty_str(p, &["turn_id"]).map(str::to_owned) else {
            continue;
        };
        let model = first_non_empty_str(p, &["model"]).map(str::to_owned);
        let Some(usage) = p
            .get("turn_token_usage")
            .and_then(Value::as_object)
            .and_then(|u| codex_usage_event_from_obj(u, model, UsageScope::Total))
        else {
            continue;
        };
        match turns.iter_mut().find(|(id, _)| *id == turn_id) {
            Some(slot) => slot.1 = usage,
            None => turns.push((turn_id, usage)),
        }
    }
    turns
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_record_is_found_below_the_resolved_folder_and_one_made_before_the_run_is_read_from_its_end()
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
        // Made before the run: a resumed session, whose counts are the whole session's: read
        // from its end, for its windows only.
        let found = find_record(&sessions, "-thr_1.jsonl", SystemTime::now()).ok_or("none")?;
        assert_eq!((found.offset, found.windows_only), (15, true));
        // Made during the run: all of it is this run's.
        let found = find_record(&sessions, "-thr_1.jsonl", SystemTime::UNIX_EPOCH).ok_or("-")?;
        assert_eq!(
            (found.path, found.offset, found.windows_only),
            (record, 0, false)
        );
        assert!(find_record(&sessions, "-thr_2.jsonl", SystemTime::now()).is_none());
        assert!(find_record(&sessions, "-thr_9.jsonl", SystemTime::now()).is_none());
        Ok(())
    }
}
