//! CLI limit holds, kept as `limit_events` rows in the workspace stores (HC8) and rebuilt at
//! start. One probe per held CLI at its next try; a pass clears the hold and wakes its waiters.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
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

use crate::{
    DaemonDb, HarnessDetectionCache, WorkspaceLookup, WorkspaceStore, WorkspaceStores,
    attention_watch::AttentionWatch,
    emergency_stop::{EmergencyStopCoordinator, LooseClis},
    env_policy::{EnvFor, StartupEnvironment, log_billing_names, workspace_process_env},
};

/// How long one probe may run.
const PROBE_TIMEOUT: Duration = Duration::from_secs(120);
/// How long an interrupted probe is allowed to finish process-tree teardown after cancel.
const PROBE_CANCEL_GRACE: Duration = Duration::from_secs(5);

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

/// The daemon's probe: one tiny run of the CLI through the adapter, in a throwaway run folder.
pub struct AdapterProbe {
    pub harnesses: Arc<dyn HarnessRegistry>,
    pub adapter: Arc<dyn HarnessAdapter>,
    /// Where the CLI was found. It runs from there, as every run does; a CLI detection did not
    /// find is never started (its hold stays), whatever is on the daemon's `PATH`.
    pub detection: HarnessDetectionCache,
    /// Where the probe registers its CLI, so the emergency stop ends it; no probe starts while a
    /// stop is under way.
    pub loose_clis: Arc<LooseClis>,
    /// The run environment catalog in effect: the probe inherits what the rules of the held
    /// project pass to a run of its CLI.
    pub environment: Arc<StartupEnvironment>,
}

#[async_trait]
impl LimitProbe for AdapterProbe {
    async fn probe(&self, harness_id: &HarnessId, paths: &WorkspacePaths) -> ProbeResult {
        let reset_at_utc_ms = None;
        let held = ProbeResult::Held { reset_at_utc_ms };
        let run_id = RunId::new(format!("limit_probe_{}", uuid::Uuid::new_v4().simple()));
        let (Some(backend), Some(dir)) = (self.harnesses.get(harness_id), paths.run_dir(&run_id))
        else {
            return held;
        };
        let Some(program) = self.detection.binary(harness_id).await else {
            tracing::debug!(harness = %harness_id, "limit probe skipped: the CLI is not detected");
            return held;
        };
        // The same variables as the runs it gates: the project's rules and ticks, read now. Rules
        // that cannot be read keep the hold, and nothing starts.
        let probe = EnvFor {
            scope: EnvScope::Agent,
            agent_id: None,
            keep_names: &[],
            own_names: &[],
            harness: Some(harness_id),
            only: None,
        };
        let (catalog, registry) = (&self.environment.catalog, self.harnesses.as_ref());
        let root = &paths.workspace_root;
        let audit = match workspace_process_env(catalog, Some(registry), root, &probe).await {
            Ok(audit) => audit,
            Err(reason) => {
                tracing::warn!(harness = %harness_id, reason, "limit probe not started");
                return held;
            }
        };
        log_billing_names("limit check", harness_id, &audit);
        // Registered before the CLI starts: a stop under way refuses it, and a later stop ends it.
        let Some(cli) = self.loose_clis.start() else {
            tracing::debug!(harness = %harness_id, "limit probe refused: an emergency stop is under way");
            return held;
        };
        if tokio::fs::create_dir_all(&dir).await.is_err() {
            return held;
        }
        let invocation = AgentInvocation {
            read_only_dirs: None,
            model: None,
            effort: None,
            system_prompt: String::new(),
            prompt: "Reply with OK.".to_owned(),
            conversation: ConversationMode::Fresh,
            // Read-only, so every CLI gets its read-only or sandbox flag.
            permissions: ToolPermissions {
                read: true,
                edit: false,
                shell: false,
                web: false,
                library_item_ids: Vec::new(),
            },
            working_dir: dir.clone(),
            extra_dirs: Vec::new(),
            mcp_servers: Vec::new(),
            scratch_dir: dir.clone(),
            resume_session_id: None,
            fork_session: None,
            stdin_prompt: None,
            workspace_root: Some(paths.workspace_root.clone()),
            // A probe starts no sub-agent.
            sub_agents: Some(false),
        };
        let mut command_line = HarnessCommandLine {
            program: program.to_string_lossy().into_owned(),
            ..backend.build_invocation(&invocation)
        };
        command_line.env.inherit_only = Some(audit.passed);
        let req = HarnessRequest {
            run_id,
            node_id: NodeId::new(harness_id.as_str()),
            iteration: 1,
            harness_id: Some(harness_id.clone()),
            command_line,
            output_globs: Vec::new(),
            workdir: dir.clone(),
            scratch_dir: dir.clone(),
            log_file: dir.join("probe.log"),
            inputs: BTreeMap::new(),
            tool_access: None,
        };
        // The log is not read: the adapter writes it to the run folder and ignores a closed channel.
        let (log_tx, _) = mpsc::channel(1);
        let cancel = cli.token();
        let outcome = run_adapter_probe_with_timeout(
            self.adapter.as_ref(),
            req,
            log_tx,
            &cancel,
            PROBE_TIMEOUT,
            PROBE_CANCEL_GRACE,
        )
        .await;
        cancel.cancel();
        drop(cli);
        if let Err(err) = tokio::fs::remove_dir_all(&dir).await {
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
            Ok(Ok(_) | Err(_)) | Err(()) => held,
        }
    }
}

/// Runs one adapter probe with a timeout that cancels the adapter's token and awaits clean
/// process-tree teardown before dropping the future.
async fn run_adapter_probe_with_timeout(
    adapter: &dyn HarnessAdapter,
    req: HarnessRequest,
    log_tx: mpsc::Sender<RawLogChunk>,
    cancel: &CancellationToken,
    timeout: Duration,
    cancel_grace: Duration,
) -> Result<ContractResult<HarnessOutcome>, ()> {
    let exec = adapter.execute(req, log_tx, cancel.clone());
    tokio::pin!(exec);
    tokio::select! {
        res = &mut exec => Ok(res),
        () = tokio::time::sleep(timeout) => {
            cancel.cancel();
            let _ = tokio::time::timeout(cancel_grace, &mut exec).await;
            Err(())
        }
    }
}

/// What a waiting invocation does next: go on where it is (its CLI is clear), or move to the
/// model the user picked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Resume {
    Primary,
    Switch(FallbackEntry),
}

struct Waiter {
    harness_id: HarnessId,
    agent_id: AgentId,
    tx: oneshot::Sender<Resume>,
}

#[derive(Default)]
struct State {
    shutting_down: bool,
    next_probe_id: u64,
    timers: HashMap<HarnessId, (i64, AbortHandle)>,
    active_probes: HashMap<u64, AbortHandle>,
    probing: HashSet<HarnessId>,
    /// CLIs whose automatic probe came due while the emergency stop held triggers back; each is
    /// probed when the person turns triggers on again.
    parked: HashSet<HarnessId>,
    waiters: HashMap<String, Waiter>,
    affected: Agents,
    moved: Agents,
}

/// Ensures `probing` releases `harness` even if a probe panics or its task is aborted.
struct ProbingGuard {
    state: Arc<Mutex<State>>,
    harness: HarnessId,
}

impl Drop for ProbingGuard {
    fn drop(&mut self) {
        crate::lock::lock_mutex(&self.state)
            .probing
            .remove(&self.harness);
    }
}

/// Removes a finished, panicked, or aborted probe's abort handle from `active_probes`.
struct ActiveProbeGuard {
    state: Arc<Mutex<State>>,
    probe_id: u64,
}

impl Drop for ActiveProbeGuard {
    fn drop(&mut self) {
        crate::lock::lock_mutex(&self.state)
            .active_probes
            .remove(&self.probe_id);
    }
}

type Agents = HashMap<HarnessId, Vec<AgentId>>;

struct HoldRow {
    id: String,
    root: PathBuf,
    hold: LimitHold,
    created_at_utc_ms: i64,
}

const WHYS: [(LimitWhy, &str, LimitHoldReason); 3] = [
    (LimitWhy::Quota, "quota", LimitHoldReason::Quota),
    (LimitWhy::Outage, "outage", LimitHoldReason::Outage),
    (
        LimitWhy::LoginGone,
        "login_gone",
        LimitHoldReason::LoginGone,
    ),
];

fn why_row(why: LimitWhy) -> (LimitWhy, &'static str, LimitHoldReason) {
    WHYS.into_iter().find(|w| w.0 == why).unwrap_or(WHYS[0])
}

type RawRow = (String, String, String, Option<i64>, i64, i64, i64, i64);

async fn read_rows(
    pool: &SqlitePool,
    root: &Path,
    harness: Option<&HarnessId>,
) -> Result<Vec<HoldRow>, sqlx::Error> {
    let rows: Vec<RawRow> = sqlx::query_as(
        "SELECT id, harness_id, why, reset_at_utc_ms, next_try_at_utc_ms, tries,
            created_at_utc_ms, updated_at_utc_ms FROM limit_events
         WHERE active = 1 AND (?1 IS NULL OR harness_id = ?1) ORDER BY next_try_at_utc_ms, id",
    )
    .bind(harness.map(HarnessId::as_str))
    .fetch_all(pool)
    .await?;
    let rows = rows
        .into_iter()
        .map(|(id, h, why, reset, next, tries, created, at)| {
            let hold = LimitHold {
                harness_id: HarnessId::new(h),
                why: WHYS.into_iter().find(|w| w.1 == why).unwrap_or(WHYS[0]).0,
                reset_at_utc_ms: reset,
                next_try_at_utc_ms: next,
                tries: u32::try_from(tries).unwrap_or(0),
                updated_at_utc_ms: at,
            };
            HoldRow {
                id,
                root: root.to_path_buf(),
                hold,
                created_at_utc_ms: created,
            }
        });
    Ok(rows.collect())
}

/// Writes `hold` over the row `id`, or as a new active row.
/// The active holds of one workspace store (unreadable rows read as none).
pub(crate) async fn active_holds(pool: &SqlitePool) -> Vec<LimitHold> {
    let rows = read_rows(pool, Path::new(""), None)
        .await
        .unwrap_or_default();
    rows.into_iter().map(|r| r.hold).collect()
}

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
    .bind(why_row(hold.why).1)
    .bind(hold.reset_at_utc_ms)
    .bind(hold.next_try_at_utc_ms)
    .bind(i64::from(hold.tries))
    .bind(hold.updated_at_utc_ms)
    .execute(pool)
    .await
    .map(drop)
}

/// Keeps the CLI holds, one pending probe per held CLI, and the invocations waiting for them.
#[derive(Clone)]
pub struct LimitHoldScheduler {
    db: DaemonDb,
    workspaces: Arc<WorkspaceStores>,
    probe: Arc<dyn LimitProbe>,
    state: Arc<Mutex<State>>,
    write_gate: Arc<tokio::sync::Mutex<()>>,
    /// Counts the holds cleared, so work parked on a hold can wake.
    cleared: Arc<tokio::sync::watch::Sender<u64>>,
    /// While it holds triggers back, no automatic probe starts a CLI (Try now still does).
    emergency_stop: Option<Arc<EmergencyStopCoordinator>>,
    /// Woken when a hold is recorded, cleared, or its waiting runs change.
    attention: Option<Arc<AttentionWatch>>,
    /// Counts the saves of plan readings and limit hits (FTR-METER): every global stream sends
    /// one `plans_changed` frame when it moves, and the app reads `GET /api/plans` again.
    plans: Arc<tokio::sync::watch::Sender<u64>>,
}

impl LimitHoldScheduler {
    pub fn new(db: DaemonDb, workspaces: Arc<WorkspaceStores>, probe: Arc<dyn LimitProbe>) -> Self {
        let (state, write_gate) = (Arc::default(), Arc::default());
        let cleared = Arc::new(tokio::sync::watch::Sender::new(0));
        Self {
            db,
            workspaces,
            probe,
            state,
            write_gate,
            cleared,
            emergency_stop: None,
            attention: None,
            plans: Arc::new(tokio::sync::watch::Sender::new(0)),
        }
    }

    /// Tells the open tabs that plan readings or a limit hit were saved (after the commit).
    pub fn plans_changed(&self) {
        self.plans.send_modify(|n| *n = n.wrapping_add(1));
    }

    /// Moves on each [`Self::plans_changed`].
    #[must_use]
    pub fn watch_plans(&self) -> tokio::sync::watch::Receiver<u64> {
        self.plans.subscribe()
    }

    /// Holds the automatic probes back while `stop` holds triggers back.
    #[must_use]
    pub fn held_by(self, stop: Arc<EmergencyStopCoordinator>) -> Self {
        Self {
            emergency_stop: Some(stop),
            ..self
        }
    }

    /// Returns the attached emergency-stop coordinator, when configured.
    #[must_use]
    pub(crate) fn emergency_stop(&self) -> Option<&Arc<EmergencyStopCoordinator>> {
        self.emergency_stop.as_ref()
    }

    /// Wakes `attention` whenever a hold or its waiting runs change.
    #[must_use]
    pub fn with_attention(self, attention: Arc<AttentionWatch>) -> Self {
        Self {
            attention: Some(attention),
            ..self
        }
    }

    fn poke_attention(&self) {
        if let Some(attention) = &self.attention {
            attention.poke();
        }
    }

    fn held_back(&self) -> bool {
        (self.emergency_stop.as_ref()).is_some_and(|stop| stop.triggers_suspended())
    }

    /// Probes now every CLI whose automatic probe came due while triggers were held back.
    pub fn resume_parked(&self) {
        let parked: Vec<HarnessId> = self.lock().parked.drain().collect();
        for harness in parked {
            self.schedule(&harness, now_utc_ms());
        }
    }

    /// Changes each time a hold clears.
    pub fn cleared(&self) -> tokio::sync::watch::Receiver<u64> {
        self.cleared.subscribe()
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        crate::lock::lock_mutex(&self.state)
    }

    /// The active holds of every known workspace, read-only, optionally of one CLI.
    async fn rows(&self, harness: Option<&HarnessId>) -> Vec<HoldRow> {
        let entries = self.db.list_workspaces().await.unwrap_or_default();
        let mut out = Vec::new();
        for entry in entries {
            let lookup = self.workspaces.lookup(&entry.root_path).await;
            let Ok(WorkspaceLookup::Open(store)) = lookup else {
                continue;
            };
            let root = &store.paths().workspace_root;
            out.extend(
                read_rows(store.db().pool(), root, harness)
                    .await
                    .unwrap_or_default(),
            );
        }
        out
    }

    /// Rebuilds the probe timers from the holds kept in the workspace stores (daemon start).
    pub async fn reload(&self) {
        for row in self.rows(None).await {
            self.schedule(&row.hold.harness_id, row.hold.next_try_at_utc_ms);
        }
        // Reading cached the stores read-only: a daemon that just started keeps none open.
        for entry in self.db.list_workspaces().await.unwrap_or_default() {
            self.workspaces.evict(&entry.root_path).await;
        }
    }

    /// Stops every pending and active probe (daemon shutdown).
    pub fn shutdown(&self) {
        let (timers, probes): (Vec<AbortHandle>, Vec<AbortHandle>) = {
            let mut state = self.lock();
            state.shutting_down = true;
            let timers = state.timers.drain().map(|(_, (_, timer))| timer).collect();
            let probes = state
                .active_probes
                .drain()
                .map(|(_, handle)| handle)
                .collect();
            (timers, probes)
        };
        for handle in timers.into_iter().chain(probes) {
            handle.abort();
        }
    }

    /// Keeps one probe of `harness` pending, at `at` unless an earlier one is already set.
    fn schedule(&self, harness: &HarnessId, at: i64) {
        let mut state = self.lock();
        if state.shutting_down {
            return;
        }
        let pending = state.timers.get(harness);
        if pending.is_some_and(|(t, timer)| *t <= at && !timer.is_finished()) {
            return;
        }
        let (me, id) = (self.clone(), harness.clone());
        let delay = u64::try_from(at.saturating_sub(now_utc_ms())).unwrap_or(0);
        let task = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(delay)).await;
            let mut state = me.lock();
            state.timers.remove(&id);
            if state.shutting_down {
                return;
            }
            // Held back with triggers: it waits, with no CLI started, for them to be turned on.
            if me.held_back() {
                state.parked.insert(id);
                return;
            }
            drop(state);
            drop(me.spawn_probe(&id));
        });
        let handle = (at, task.abort_handle());
        if let Some((_, old)) = state.timers.insert(harness.clone(), handle) {
            old.abort();
        }
    }

    /// Records a limit hit now by an attempt started then (concurrent hits count once). The hold
    /// is tried again a minute after `reset_at_utc_ms` when the CLI said it, else on backoff.
    pub async fn record_hit(
        &self,
        store: &WorkspaceStore,
        agent_id: &AgentId,
        harness: &HarnessId,
        why: LimitWhy,
        started_at_utc_ms: i64,
        reset_at_utc_ms: Option<i64>,
    ) {
        let (harness_id, at_utc_ms) = (harness.clone(), now_utc_ms());
        let hit = LimitHit {
            harness_id,
            why,
            reset_at_utc_ms,
            started_at_utc_ms,
            at_utc_ms,
        };
        self.note(|s| &mut s.affected, &hit.harness_id, agent_id);
        let gate = self.write_gate.lock().await;
        let (pool, root) = (store.db().pool(), &store.paths().workspace_root);
        let existing = read_rows(pool, root, Some(&hit.harness_id)).await;
        let existing = existing.unwrap_or_default().into_iter().next();
        let merged = merge_concurrent_limit_hit(existing.as_ref().map(|r| &r.hold), &hit);
        let id = existing.as_ref().map(|r| r.id.as_str());
        let saved = save(pool, id, &merged)
            .await
            .map(|()| merged.next_try_at_utc_ms);
        drop(gate);
        match saved {
            Ok(at) => {
                self.schedule(&hit.harness_id, at);
                self.poke_attention();
            }
            Err(err) => tracing::warn!(error = %err, "limit hold not recorded"),
        }
    }

    pub fn note_moved(&self, harness: &HarnessId, agent_id: &AgentId) {
        self.note(|s| &mut s.moved, harness, agent_id);
    }

    fn note(&self, set: fn(&mut State) -> &mut Agents, harness: &HarnessId, agent_id: &AgentId) {
        let mut state = self.lock();
        let agents = set(&mut state).entry(harness.clone()).or_default();
        if !agents.contains(agent_id) {
            agents.push(agent_id.clone());
        }
    }

    /// Probes `harness` now, unless a probe of it is already running.
    pub async fn try_now(&self, harness: &HarnessId) {
        let timer = {
            let mut state = self.lock();
            state.parked.remove(harness);
            state.timers.remove(harness)
        };
        if let Some((_, timer)) = timer {
            timer.abort();
        }
        if let Err(err) = self.spawn_probe(harness).await {
            tracing::warn!(error = %err, "limit probe did not finish");
        }
    }

    /// Runs the probe in its own task, so a dropped request or an aborted timer cannot cut it
    /// halfway and leave its CLI marked as probing.
    fn spawn_probe(&self, harness: &HarnessId) -> tokio::task::JoinHandle<()> {
        let probe_id = {
            let mut state = self.lock();
            if state.shutting_down {
                return tokio::spawn(async {});
            }
            let id = state.next_probe_id;
            state.next_probe_id = state.next_probe_id.wrapping_add(1);
            id
        };
        let (me, id) = (self.clone(), harness.clone());
        let task = tokio::spawn(async move {
            let _active_guard = ActiveProbeGuard {
                state: Arc::clone(&me.state),
                probe_id,
            };
            me.probe_now(&id).await;
        });
        let abort_handle = task.abort_handle();
        let mut state = self.lock();
        if state.shutting_down {
            drop(state);
            abort_handle.abort();
        } else if !task.is_finished() {
            state.active_probes.insert(probe_id, abort_handle);
        }
        task
    }

    /// The one probe of a held CLI: clears its holds and wakes its waiters, or backs them off.
    async fn probe_now(&self, harness: &HarnessId) {
        if !self.lock().probing.insert(harness.clone()) {
            return;
        }
        let probing_guard = ProbingGuard {
            state: Arc::clone(&self.state),
            harness: harness.clone(),
        };
        let rows = self.rows(Some(harness)).await;
        let result = match rows.first() {
            Some(row) => {
                let paths = WorkspacePaths::of(&row.root);
                self.probe.probe(harness, &paths).await
            }
            None => ProbeResult::Clear,
        };
        let now = now_utc_ms();
        let mut next: Option<i64> = None;
        let gate = self.write_gate.lock().await;
        for row in &rows {
            let Ok(store) = self.workspaces.open(&row.root).await else {
                continue;
            };
            let pool = store.db().pool();
            let written = match result {
                ProbeResult::Clear => {
                    let q = "UPDATE limit_events SET active = 0, updated_at_utc_ms = ?2 WHERE id = ?1 AND active = 1";
                    let res = sqlx::query(q).bind(&row.id).bind(now).execute(pool).await;
                    if res.as_ref().is_ok_and(|d| d.rows_affected() > 0) {
                        emit_limit_cleared(&store, harness.clone()).await;
                    }
                    res.map(drop)
                }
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
        drop(probing_guard);
        match (result, next) {
            (ProbeResult::Clear, _) => self.clear(harness),
            (ProbeResult::Held { .. }, Some(at)) => self.schedule(harness, at),
            (ProbeResult::Held { .. }, None) => {}
        }
    }

    fn clear(&self, harness: &HarnessId) {
        let mut state = self.lock();
        state.affected.remove(harness);
        state.moved.remove(harness);
        for (_, waiter) in state.waiters.extract_if(|_, w| &w.harness_id == harness) {
            drop(waiter.tx.send(Resume::Primary));
        }
        drop(state);
        self.cleared.send_modify(|n| *n = n.wrapping_add(1));
        self.poke_attention();
    }

    /// Waits until `harness` is clear or the user moves the invocation; `None` once cancelled.
    pub async fn wait(
        &self,
        store: &WorkspaceStore,
        invocation_id: &str,
        agent_id: &AgentId,
        harness: &HarnessId,
        cancel: &CancellationToken,
    ) -> Option<Resume> {
        let (tx, rx) = oneshot::channel();
        let (harness_id, agent_id) = (harness.clone(), agent_id.clone());
        let waiter = Waiter {
            harness_id,
            agent_id,
            tx,
        };
        self.lock().waiters.insert(invocation_id.to_owned(), waiter);
        let (pool, root) = (store.db().pool(), &store.paths().workspace_root);
        let held = read_rows(pool, root, Some(harness)).await;
        if held.is_ok_and(|rows| rows.is_empty()) {
            self.lock().waiters.remove(invocation_id);
            return Some(Resume::Primary);
        }
        self.poke_attention();
        tokio::select! {
            resume = rx => resume.ok(),
            () = cancel.cancelled() => {
                self.lock().waiters.remove(invocation_id);
                self.poke_attention();
                None
            }
        }
    }

    /// Moves a waiting invocation to `entry`; `false` when it is not waiting.
    pub fn switch_model(&self, invocation_id: &str, entry: FallbackEntry) -> bool {
        let Some(w) = self.lock().waiters.remove(invocation_id) else {
            return false;
        };
        self.note_moved(&w.harness_id, &w.agent_id);
        self.poke_attention();
        w.tx.send(Resume::Switch(entry)).is_ok()
    }

    fn summarize_rows(&self, rows: Vec<HoldRow>) -> Vec<(LimitHoldSummary, i64)> {
        let (state, now) = (self.lock(), now_utc_ms());
        let summary = |row: HoldRow| {
            let (h, hold) = (&row.hold.harness_id, &row.hold);
            let waiting = (state.waiters.iter())
                .filter(|(_, w)| &w.harness_id == h)
                .map(|(id, w)| LimitWaitingInvocation {
                    invocation_id: id.clone(),
                    agent_id: w.agent_id.clone(),
                })
                .collect();
            let item = LimitHoldSummary {
                harness_id: h.clone(),
                workspace_root: row.root.to_string_lossy().into_owned(),
                why: why_row(hold.why).2,
                reset_at_utc_ms: hold.reset_at_utc_ms,
                next_try_at_utc_ms: hold.next_try_at_utc_ms,
                retry_in_ms: hold.next_try_at_utc_ms.saturating_sub(now).max(0),
                tries: hold.tries,
                affected_agents: state.affected.get(h).cloned().unwrap_or_default(),
                moved_agents: state.moved.get(h).cloned().unwrap_or_default(),
                waiting,
            };
            (item, row.created_at_utc_ms)
        };
        rows.into_iter().map(summary).collect()
    }

    /// Active holds of one open workspace store, with when each was first recorded, read-only.
    pub(crate) async fn list_store_with_since(
        &self,
        store: &WorkspaceStore,
    ) -> Result<Vec<(LimitHoldSummary, i64)>, crate::error::DaemonError> {
        let rows = read_rows(store.db().pool(), &store.paths().workspace_root, None).await?;
        Ok(self.summarize_rows(rows))
    }

    /// Every active hold of every known workspace with what it stopped and when it was first
    /// recorded, read-only.
    pub async fn list_with_since(&self) -> Vec<(LimitHoldSummary, i64)> {
        self.summarize_rows(self.rows(None).await)
    }

    /// Every active hold of every known workspace with what it stopped, read-only.
    pub async fn list(&self) -> Vec<LimitHoldSummary> {
        self.list_with_since()
            .await
            .into_iter()
            .map(|(summary, _)| summary)
            .collect()
    }
}

async fn emit_limit_cleared(store: &WorkspaceStore, harness_id: HarnessId) {
    let q = "SELECT id FROM sessions WHERE status NOT IN ('Completed', 'Failed', 'Stopped', 'Cancelled')";
    let ids: Vec<(String,)> = sqlx::query_as(q)
        .fetch_all(store.db().pool())
        .await
        .unwrap_or_default();
    let ev = SessionEvent::LimitCleared {
        harness_id,
        detail: Some("CLI limit hold cleared.".into()),
    };
    let events = store.db().event_store();
    for (id,) in ids {
        let _ = events
            .append(NewEvent::session(SessionId::new(id), None, ev.clone()))
            .await;
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use tempfile::TempDir;

    use super::*;

    type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

    struct PanicOnceProbe {
        calls: AtomicUsize,
    }

    #[async_trait]
    impl LimitProbe for PanicOnceProbe {
        async fn probe(&self, _harness_id: &HarnessId, _paths: &WorkspacePaths) -> ProbeResult {
            let n = self.calls.fetch_add(1, Ordering::SeqCst);
            assert!(n != 0, "simulated probe panic");
            ProbeResult::Clear
        }
    }

    struct BlockingProbe {
        entered: Arc<tokio::sync::Notify>,
    }

    #[async_trait]
    impl LimitProbe for BlockingProbe {
        async fn probe(&self, _harness_id: &HarnessId, _paths: &WorkspacePaths) -> ProbeResult {
            self.entered.notify_waiters();
            std::future::pending::<ProbeResult>().await
        }
    }

    struct CancelObservingAdapter {
        cleaned_up: Arc<AtomicBool>,
    }

    #[async_trait]
    impl HarnessAdapter for CancelObservingAdapter {
        async fn execute(
            &self,
            _req: HarnessRequest,
            _log_tx: mpsc::Sender<RawLogChunk>,
            cancel: CancellationToken,
        ) -> ContractResult<HarnessOutcome> {
            cancel.cancelled().await;
            tokio::time::sleep(Duration::from_millis(25)).await;
            self.cleaned_up.store(true, Ordering::SeqCst);
            Err(ContractError::Cancelled)
        }
    }

    #[tokio::test]
    async fn panicking_probe_releases_probing_guard_for_subsequent_tries() -> TestResult {
        let (data, ws) = (TempDir::new()?, TempDir::new()?);
        let db = DaemonDb::connect(data.path()).await?;
        db.ensure_workspace_registered(ws.path()).await?;
        let workspaces = Arc::new(WorkspaceStores::with_data_dir(data.path().to_path_buf()));
        let store = workspaces.open(ws.path()).await?;
        let probe = Arc::new(PanicOnceProbe {
            calls: AtomicUsize::new(0),
        });
        let scheduler = LimitHoldScheduler::new(
            db,
            Arc::clone(&workspaces),
            Arc::clone(&probe) as Arc<dyn LimitProbe>,
        );
        let harness = HarnessId::new("Hermes");
        let agent = AgentId::new("agt_1");

        scheduler
            .record_hit(
                &store,
                &agent,
                &harness,
                LimitWhy::Quota,
                now_utc_ms(),
                None,
            )
            .await;
        scheduler.try_now(&harness).await;
        assert_eq!(probe.calls.load(Ordering::SeqCst), 1);
        assert!(!scheduler.lock().probing.contains(&harness));

        scheduler.try_now(&harness).await;
        assert_eq!(probe.calls.load(Ordering::SeqCst), 2);
        assert!(scheduler.list().await.is_empty());
        scheduler.shutdown();
        workspaces.close_all().await;
        Ok(())
    }

    #[tokio::test]
    async fn shutdown_aborts_active_probe_tasks_and_clears_probing_state() -> TestResult {
        let (data, ws) = (TempDir::new()?, TempDir::new()?);
        let db = DaemonDb::connect(data.path()).await?;
        db.ensure_workspace_registered(ws.path()).await?;
        let workspaces = Arc::new(WorkspaceStores::with_data_dir(data.path().to_path_buf()));
        let store = workspaces.open(ws.path()).await?;
        let entered = Arc::new(tokio::sync::Notify::new());
        let probe = Arc::new(BlockingProbe {
            entered: Arc::clone(&entered),
        });
        let scheduler = LimitHoldScheduler::new(db, Arc::clone(&workspaces), probe);
        let harness = HarnessId::new("Hermes");
        let agent = AgentId::new("agt_2");

        scheduler
            .record_hit(
                &store,
                &agent,
                &harness,
                LimitWhy::Quota,
                now_utc_ms(),
                None,
            )
            .await;
        let waiting_enter = entered.notified();
        tokio::pin!(waiting_enter);
        waiting_enter.as_mut().enable();
        let probe_handle = scheduler.spawn_probe(&harness);
        tokio::time::timeout(Duration::from_secs(2), waiting_enter).await?;

        scheduler.shutdown();
        let join = tokio::time::timeout(Duration::from_secs(2), probe_handle).await?;
        assert!(
            join.is_err(),
            "active probe task should be aborted on shutdown"
        );
        assert!(!scheduler.lock().probing.contains(&harness));
        assert!(scheduler.lock().active_probes.is_empty());
        workspaces.close_all().await;
        Ok(())
    }

    #[tokio::test]
    async fn adapter_probe_timeout_cancels_token_and_awaits_clean_teardown() {
        let cleaned_up = Arc::new(AtomicBool::new(false));
        let adapter = CancelObservingAdapter {
            cleaned_up: Arc::clone(&cleaned_up),
        };
        let req = HarnessRequest {
            run_id: RunId::new("probe_timeout_test"),
            node_id: NodeId::new("Hermes"),
            iteration: 1,
            harness_id: Some(HarnessId::new("Hermes")),
            command_line: HarnessCommandLine {
                program: "stub".to_owned(),
                args: Vec::new(),
                stdin: None,
                env: EnvChanges::default(),
                scratch_files: Vec::new(),
            },
            output_globs: Vec::new(),
            workdir: PathBuf::from("."),
            scratch_dir: PathBuf::from("."),
            log_file: PathBuf::from("probe.log"),
            inputs: BTreeMap::new(),
            tool_access: None,
        };
        let (log_tx, _) = mpsc::channel(1);
        let cancel = CancellationToken::new();
        let res = run_adapter_probe_with_timeout(
            &adapter,
            req,
            log_tx,
            &cancel,
            Duration::from_millis(20),
            Duration::from_secs(2),
        )
        .await;
        assert!(res.is_err());
        assert!(cancel.is_cancelled());
        assert!(
            cleaned_up.load(Ordering::SeqCst),
            "adapter teardown must complete after cancel before dropping future"
        );
    }
}
