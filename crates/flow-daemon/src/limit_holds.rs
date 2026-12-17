#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! Holds on CLIs that hit a limit. Each hold is a `limit_events` row in the workspace store
//! (HC8), so holds and their next tries are rebuilt from the stores when the daemon starts. One
//! probe per held CLI runs at its next try; when it passes the hold clears in every workspace,
//! later runs start on their primary model again and invocations waiting for the CLI go on.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use async_trait::async_trait;
use flow_contracts::{
    session_runtime::{LimitHoldReason, LimitHoldSummary, LimitWaitingInvocation},
    traits::{HarnessOutcome, HarnessRequest},
    *,
};
use flow_engine::fallback::{LimitHit, LimitHold, LimitWhy, merge_concurrent_limit_hit};
use sqlx::SqlitePool;
use tokio::{
    sync::{mpsc, oneshot},
    task::AbortHandle,
};
use tokio_util::sync::CancellationToken;

use crate::{DaemonDb, WorkspaceLookup, WorkspaceStore, WorkspaceStores};

/// How long one probe of a held CLI may run.
const PROBE_TIMEOUT: Duration = Duration::from_secs(120);
/// The whole prompt of a probe: the smallest piece of work that tells whether the CLI answers.
const PROBE_PROMPT: &str = "Reply with OK.";

/// What a probe of a held CLI found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProbeResult {
    Clear,
    Held { reset_at_utc_ms: Option<i64> },
}

/// Tries a held CLI once. Swappable, so tests probe scripted fakes and never a real CLI.
#[async_trait]
pub trait LimitProbe: Send + Sync {
    async fn probe(&self, harness_id: &HarnessId, paths: &WorkspacePaths) -> ProbeResult;
}

/// The probe of a running daemon: one tiny read-only run of the CLI through the harness adapter,
/// in a scratch folder of the workspace that is removed afterwards.
pub struct AdapterProbe {
    pub harnesses: Arc<dyn HarnessRegistry>,
    pub adapter: Arc<dyn HarnessAdapter>,
}

#[async_trait]
impl LimitProbe for AdapterProbe {
    async fn probe(&self, harness_id: &HarnessId, paths: &WorkspacePaths) -> ProbeResult {
        let held = ProbeResult::Held {
            reset_at_utc_ms: None,
        };
        let run_id = RunId::new(format!("limit_probe_{}", uuid::Uuid::new_v4().simple()));
        let node_id = NodeId::new(harness_id.as_str());
        let (Some(backend), Some(scratch), Some(logs), Some(run_dir)) = (
            self.harnesses.get(harness_id),
            paths.run_scratch_dir(&run_id, &node_id),
            paths.run_logs_dir(&run_id),
            paths.run_dir(&run_id),
        ) else {
            return held;
        };
        let made = tokio::fs::create_dir_all(&scratch).await;
        if made.and(tokio::fs::create_dir_all(&logs).await).is_err() {
            return held;
        }
        let invocation = AgentInvocation {
            model: None,
            effort: None,
            system_prompt: String::new(),
            prompt: PROBE_PROMPT.to_owned(),
            conversation: ConversationMode::Fresh,
            permissions: ToolPermissions {
                read: false,
                edit: false,
                shell: false,
                web: false,
                library_item_ids: Vec::new(),
            },
            working_dir: scratch.clone(),
            extra_dirs: Vec::new(),
            mcp_servers: Vec::new(),
            scratch_dir: scratch.clone(),
            resume_session_id: None,
            fork_session: None,
            stdin_prompt: None,
            workspace_root: Some(paths.workspace_root.clone()),
        };
        let req = HarnessRequest {
            run_id,
            node_id,
            iteration: 1,
            harness_id: Some(harness_id.clone()),
            command_line: backend.build_invocation(&invocation),
            output_globs: Vec::new(),
            workdir: scratch.clone(),
            scratch_dir: scratch,
            log_file: logs.join("probe.log"),
            inputs: BTreeMap::new(),
            tool_access: None,
        };
        let (log_tx, mut log_rx) = mpsc::channel(64);
        let drain = tokio::spawn(async move { while log_rx.recv().await.is_some() {} });
        let cancel = CancellationToken::new();
        let exec = self.adapter.execute(req, log_tx, cancel.clone());
        let outcome = tokio::time::timeout(PROBE_TIMEOUT, exec).await;
        cancel.cancel();
        drain.abort();
        if let Err(err) = tokio::fs::remove_dir_all(&run_dir).await {
            tracing::debug!(error = %err, "probe folder not removed");
        }
        match outcome {
            Ok(Ok(HarnessOutcome { exit_code: 0, .. })) => ProbeResult::Clear,
            Ok(Ok(HarnessOutcome {
                quota_status: QuotaStatus::Exhausted { reset_unix_ms, .. },
                ..
            })) => ProbeResult::Held {
                reset_at_utc_ms: reset_unix_ms.and_then(|r| i64::try_from(r).ok()),
            },
            Ok(Ok(_) | Err(_)) | Err(_) => held,
        }
    }
}

/// What a waiting invocation does next.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Resume {
    /// Its CLI is clear: it goes on where it is.
    Primary,
    /// The user moved it to this model.
    Switch(FallbackEntry),
}

struct Waiter {
    harness_id: HarnessId,
    agent_id: AgentId,
    tx: oneshot::Sender<Resume>,
}

#[derive(Default)]
struct State {
    /// The one pending probe per held CLI, with the time it runs at.
    timers: HashMap<HarnessId, (i64, AbortHandle)>,
    probing: HashSet<HarnessId>,
    waiters: HashMap<String, Waiter>,
    affected: Agents,
    moved: Agents,
}

type Agents = HashMap<HarnessId, BTreeSet<AgentId>>;

struct Inner {
    db: DaemonDb,
    workspaces: Arc<WorkspaceStores>,
    probe: Arc<dyn LimitProbe>,
    state: Mutex<State>,
    /// Read, merge and write of a hold happen one at a time.
    write_gate: tokio::sync::Mutex<()>,
}

/// One active `limit_events` row and the workspace it belongs to.
struct HoldRow {
    id: String,
    root: PathBuf,
    hold: LimitHold,
}

const fn why_name(why: LimitWhy) -> &'static str {
    match why {
        LimitWhy::Quota => "quota",
        LimitWhy::Outage => "outage",
        LimitWhy::LoginGone => "login_gone",
    }
}

fn why_from(raw: &str) -> LimitWhy {
    match raw {
        "outage" => LimitWhy::Outage,
        "login_gone" => LimitWhy::LoginGone,
        _ => LimitWhy::Quota,
    }
}

type RawRow = (String, String, String, Option<i64>, i64, i64, i64);

async fn read_rows(
    pool: &SqlitePool,
    root: &Path,
    harness: Option<&HarnessId>,
) -> Result<Vec<HoldRow>, sqlx::Error> {
    let rows: Vec<RawRow> = sqlx::query_as(
        "SELECT id, harness_id, why, reset_at_utc_ms, next_try_at_utc_ms, tries,
            updated_at_utc_ms FROM limit_events
         WHERE active = 1 AND (?1 IS NULL OR harness_id = ?1) ORDER BY next_try_at_utc_ms",
    )
    .bind(harness.map(HarnessId::as_str))
    .fetch_all(pool)
    .await?;
    let rows = rows
        .into_iter()
        .map(|(id, h, why, reset, next, tries, at)| {
            let hold = LimitHold {
                harness_id: HarnessId::new(h),
                why: why_from(&why),
                reset_at_utc_ms: reset,
                next_try_at_utc_ms: next,
                tries: u32::try_from(tries).unwrap_or(0),
                updated_at_utc_ms: at,
            };
            let root = root.to_path_buf();
            HoldRow { id, root, hold }
        });
    Ok(rows.collect())
}

/// Writes `hold` over the row `id`, or as a new active row.
async fn save(pool: &SqlitePool, id: Option<&str>, hold: &LimitHold) -> Result<(), sqlx::Error> {
    let new_id = || format!("lim_{}", uuid::Uuid::new_v4().simple());
    sqlx::query(
        "INSERT INTO limit_events (id, harness_id, why, reset_at_utc_ms, next_try_at_utc_ms,
            tries, active, created_at_utc_ms, updated_at_utc_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, ?7, ?7)
         ON CONFLICT(id) DO UPDATE SET why = excluded.why,
            reset_at_utc_ms = excluded.reset_at_utc_ms,
            next_try_at_utc_ms = excluded.next_try_at_utc_ms, tries = excluded.tries,
            updated_at_utc_ms = excluded.updated_at_utc_ms",
    )
    .bind(id.map_or_else(new_id, str::to_owned))
    .bind(hold.harness_id.as_str())
    .bind(why_name(hold.why))
    .bind(hold.reset_at_utc_ms)
    .bind(hold.next_try_at_utc_ms)
    .bind(i64::from(hold.tries))
    .bind(hold.updated_at_utc_ms)
    .execute(pool)
    .await
    .map(drop)
}

/// Keeps every CLI hold, runs one probe per held CLI at its next try, and wakes the invocations
/// waiting for a CLI when it clears or when the user moves them to another model.
#[derive(Clone)]
pub struct LimitHoldScheduler {
    inner: Arc<Inner>,
}

impl LimitHoldScheduler {
    #[must_use]
    pub fn new(db: DaemonDb, workspaces: Arc<WorkspaceStores>, probe: Arc<dyn LimitProbe>) -> Self {
        let inner = Inner {
            db,
            workspaces,
            probe,
            state: Mutex::new(State::default()),
            write_gate: tokio::sync::Mutex::new(()),
        };
        Self {
            inner: Arc::new(inner),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.inner
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// The active holds of every known workspace, read-only, optionally of one CLI.
    async fn rows(&self, harness: Option<&HarnessId>) -> Vec<HoldRow> {
        let entries = self.inner.db.list_workspaces().await.unwrap_or_default();
        let mut out = Vec::new();
        for entry in entries {
            let lookup = self.inner.workspaces.lookup(&entry.root_path).await;
            let Ok(WorkspaceLookup::Open(store)) = lookup else {
                continue;
            };
            let root = &store.paths().workspace_root;
            match read_rows(store.db().pool(), root, harness).await {
                Ok(rows) => out.extend(rows),
                Err(err) => tracing::warn!(error = %err, "limit holds not read"),
            }
        }
        out
    }

    /// Rebuilds the probe timers from the holds kept in the workspace stores (daemon start).
    pub async fn reload(&self) {
        let mut next: BTreeMap<HarnessId, i64> = BTreeMap::new();
        for row in self.rows(None).await {
            let at = row.hold.next_try_at_utc_ms;
            let slot = next.entry(row.hold.harness_id).or_insert(at);
            *slot = (*slot).min(at);
        }
        for (harness, at) in next {
            self.schedule(&harness, at);
        }
    }

    /// Stops every pending probe (daemon shutdown).
    pub fn shutdown(&self) {
        for (_, (_, timer)) in self.lock().timers.drain() {
            timer.abort();
        }
    }

    /// Keeps one probe of `harness` pending, at `at` unless an earlier one is already set.
    fn schedule(&self, harness: &HarnessId, at: i64) {
        let mut state = self.lock();
        let pending = state.timers.get(harness);
        if pending.is_some_and(|(t, timer)| *t <= at && !timer.is_finished()) {
            return;
        }
        let (me, id) = (self.clone(), harness.clone());
        let delay = u64::try_from(at.saturating_sub(now_utc_ms())).unwrap_or(0);
        let task = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(delay)).await;
            me.lock().timers.remove(&id);
            me.probe_now(&id).await;
        });
        if let Some((_, old)) = state
            .timers
            .insert(harness.clone(), (at, task.abort_handle()))
        {
            old.abort();
        }
    }

    /// Records a limit hit in `store` (concurrent hits count once) and keeps its probe pending.
    pub async fn record_hit(&self, store: &WorkspaceStore, agent_id: &AgentId, hit: LimitHit) {
        self.note(|s| &mut s.affected, &hit.harness_id, agent_id);
        let gate = self.inner.write_gate.lock().await;
        let (pool, root) = (store.db().pool(), &store.paths().workspace_root);
        let saved = async {
            let existing = read_rows(pool, root, Some(&hit.harness_id)).await?;
            let existing = existing.into_iter().next();
            let merged = merge_concurrent_limit_hit(existing.as_ref().map(|r| &r.hold), &hit);
            save(pool, existing.as_ref().map(|r| r.id.as_str()), &merged).await?;
            Ok::<_, sqlx::Error>(merged.next_try_at_utc_ms)
        };
        let saved = saved.await;
        drop(gate);
        match saved {
            Ok(at) => self.schedule(&hit.harness_id, at),
            Err(err) => tracing::warn!(error = %err, "limit hold not recorded"),
        }
    }

    /// Notes that `agent_id` moved off the held `harness` to a fallback.
    pub fn note_moved(&self, harness: &HarnessId, agent_id: &AgentId) {
        self.note(|s| &mut s.moved, harness, agent_id);
    }

    fn note(&self, set: fn(&mut State) -> &mut Agents, harness: &HarnessId, agent_id: &AgentId) {
        let mut state = self.lock();
        let agents = set(&mut state).entry(harness.clone()).or_default();
        agents.insert(agent_id.clone());
    }

    /// Probes `harness` now, unless a probe of it is already running.
    pub async fn try_now(&self, harness: &HarnessId) {
        if let Some((_, timer)) = self.lock().timers.remove(harness) {
            timer.abort();
        }
        self.probe_now(harness).await;
    }

    /// The one probe of a held CLI: clears its holds everywhere and wakes its waiters when it
    /// passes, otherwise backs every hold off and keeps the next probe pending.
    async fn probe_now(&self, harness: &HarnessId) {
        if !self.lock().probing.insert(harness.clone()) {
            return;
        }
        let rows = self.rows(Some(harness)).await;
        let result = match rows.first() {
            Some(row) => {
                let paths = WorkspacePaths::of(&row.root);
                self.inner.probe.probe(harness, &paths).await
            }
            None => ProbeResult::Clear,
        };
        let now = now_utc_ms();
        let mut next: Option<i64> = None;
        let gate = self.inner.write_gate.lock().await;
        for row in &rows {
            let store = match self.inner.workspaces.open(&row.root).await {
                Ok(store) => store,
                Err(err) => {
                    tracing::warn!(error = %err, "limit hold not updated");
                    continue;
                }
            };
            let pool = store.db().pool();
            let written = match result {
                ProbeResult::Clear => sqlx::query(
                    "UPDATE limit_events SET active = 0, updated_at_utc_ms = ?2 WHERE id = ?1",
                )
                .bind(&row.id)
                .bind(now)
                .execute(pool)
                .await
                .map(drop),
                ProbeResult::Held { reset_at_utc_ms } => {
                    let hit = LimitHit {
                        harness_id: harness.clone(),
                        why: row.hold.why,
                        reset_at_utc_ms,
                        started_at_utc_ms: now,
                        at_utc_ms: now,
                    };
                    let merged = merge_concurrent_limit_hit(Some(&row.hold), &hit);
                    let at = merged.next_try_at_utc_ms;
                    next = Some(next.map_or(at, |n| n.min(at)));
                    save(pool, Some(&row.id), &merged).await
                }
            };
            if let Err(err) = written {
                tracing::warn!(error = %err, "limit hold not updated");
            }
        }
        drop(gate);
        self.lock().probing.remove(harness);
        match (result, next) {
            (ProbeResult::Clear, _) => self.clear(harness),
            (ProbeResult::Held { .. }, Some(at)) => self.schedule(harness, at),
            (ProbeResult::Held { .. }, None) => {}
        }
    }

    /// Forgets what a cleared CLI stopped and lets its waiting invocations go on.
    fn clear(&self, harness: &HarnessId) {
        let mut state = self.lock();
        state.affected.remove(harness);
        state.moved.remove(harness);
        let ids: Vec<String> = (state.waiters.iter())
            .filter(|(_, w)| &w.harness_id == harness)
            .map(|(id, _)| id.clone())
            .collect();
        for id in ids {
            if let Some(waiter) = state.waiters.remove(&id) {
                drop(waiter.tx.send(Resume::Primary));
            }
        }
    }

    /// Waits until `harness` is clear in `store` or the user moves the invocation; `None` when
    /// it was cancelled first.
    pub async fn wait(
        &self,
        store: &WorkspaceStore,
        invocation_id: &str,
        agent_id: &AgentId,
        harness: &HarnessId,
        cancel: &CancellationToken,
    ) -> Option<Resume> {
        let (tx, rx) = oneshot::channel();
        let waiter = Waiter {
            harness_id: harness.clone(),
            agent_id: agent_id.clone(),
            tx,
        };
        self.lock().waiters.insert(invocation_id.to_owned(), waiter);
        let (pool, root) = (store.db().pool(), &store.paths().workspace_root);
        let held = read_rows(pool, root, Some(harness)).await;
        if held.is_ok_and(|rows| rows.is_empty()) {
            self.lock().waiters.remove(invocation_id);
            return Some(Resume::Primary);
        }
        tokio::select! {
            resume = rx => resume.ok(),
            () = cancel.cancelled() => {
                self.lock().waiters.remove(invocation_id);
                None
            }
        }
    }

    /// Moves a waiting invocation to `entry`; `false` when it is not waiting.
    pub fn switch_model(&self, invocation_id: &str, entry: FallbackEntry) -> bool {
        let waiter = self.lock().waiters.remove(invocation_id);
        waiter.is_some_and(|w| w.tx.send(Resume::Switch(entry)).is_ok())
    }

    /// Every active hold of every known workspace with what it stopped, read-only.
    pub async fn list(&self) -> Vec<LimitHoldSummary> {
        let rows = self.rows(None).await;
        let (state, now) = (self.lock(), now_utc_ms());
        let agents = |map: &Agents, h: &HarnessId| {
            map.get(h)
                .map(|s| s.iter().cloned().collect())
                .unwrap_or_default()
        };
        let summary = |row: HoldRow| {
            let (h, hold) = (&row.hold.harness_id, &row.hold);
            let waiting = (state.waiters.iter())
                .filter(|(_, w)| &w.harness_id == h)
                .map(|(id, w)| LimitWaitingInvocation {
                    invocation_id: id.clone(),
                    agent_id: w.agent_id.clone(),
                })
                .collect();
            LimitHoldSummary {
                harness_id: h.clone(),
                workspace_root: row.root.to_string_lossy().into_owned(),
                why: match hold.why {
                    LimitWhy::Quota => LimitHoldReason::Quota,
                    LimitWhy::Outage => LimitHoldReason::Outage,
                    LimitWhy::LoginGone => LimitHoldReason::LoginGone,
                },
                reset_at_utc_ms: hold.reset_at_utc_ms,
                next_try_at_utc_ms: hold.next_try_at_utc_ms,
                retry_in_ms: hold.next_try_at_utc_ms.saturating_sub(now).max(0),
                tries: hold.tries,
                affected_agents: agents(&state.affected, h),
                moved_agents: agents(&state.moved, h),
                waiting,
            }
        };
        rows.into_iter().map(summary).collect()
    }
}
