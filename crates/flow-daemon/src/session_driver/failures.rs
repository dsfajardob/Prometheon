//! Records why a step failed, once, where it failed: on its turn (`SessionTurn::failure`), on
//! each agent whose own run failed (`TurnAgentExecution::failure`) and on the failed attempt
//! (`SessionCheckpoint::failure`, which is a card's own record), from what the run already
//! knows (each failed node's error and quota state, and the last lines of its log). The words
//! are sorted into a kind by the pure [`classify_failure`]; the screens explain the kind.
//! Best effort: a record that cannot be written leaves the failure as it was, unexplained.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use flow_contracts::{
    AgentId, AssetKind, CardExecutionState as Cp, FailureInfo, FlowGraph, NodeExecutionSnapshot,
    NodeId, NodeKind, NodeRunStatus, QuotaStatus, RunId, SessionCheckpoint, TurnId, now_utc_ms,
    session_runtime::NodeContinuationMode,
};
use flow_engine::failure_rules::{FailureSignals, TOOL_BRIDGE, classify_failure};
use flow_engine::loop_body_nodes_map;
use flow_engine::session_engine::state::UnitKey;
use tokio::io::{AsyncReadExt, AsyncSeekExt};

use super::{Driver, RunResult, UnitBranch};

/// How much of the end of a node's log is read, in bytes.
const TAIL_BYTES: u64 = 64 * 1024;
/// How many of its last lines are looked at.
const TAIL_LINES: usize = 60;

/// How many failed attempts back a Try again looks for an agent's saved try.
const EARLIER_TRIES_LOOKED_AT: u32 = 4;

/// The nodes of `graph` whose failed try's files a Try again carries: its agents, a loop's
/// members too when they start each round from the loop's carried work (their loop starts
/// again from round 1, and their try's files, kept since they first started in the failed run,
/// are where that round starts: see `first_starts` in
/// [`crate::agent_executor::InvocationBridge`]). A member handed another member's work each
/// round (a reviewer of the builder's) carries nothing: its try's folder holds that member's
/// work of a round the retry does again.
fn carried_agents(graph: &FlowGraph) -> BTreeSet<NodeId> {
    let fed = flow_engine::loop_members_fed_from_inside(graph);
    (graph.nodes.iter())
        .filter(|n| matches!(n.kind, NodeKind::Agent { .. } | NodeKind::Harness { .. }))
        .map(|n| n.id.clone())
        .filter(|id| !fed.contains(id))
        .collect()
}

/// The members of a loop of `graph` among `nodes`.
pub(super) fn loop_members<'a>(graph: &FlowGraph, nodes: &'a BTreeSet<NodeId>) -> Vec<&'a NodeId> {
    let bodies = loop_body_nodes_map(graph);
    (nodes.iter())
        .filter(|id| bodies.values().any(|body| body.contains(*id)))
        .collect()
}

impl Driver {
    /// What each agent node of `graph` wrote in the failed attempts before `of` (a Try again of
    /// them, [`Self::after_plain_failure`]), to continue from: the patch of its latest saved try
    /// (an agent stopped because another one failed saves none, so its try before that one
    /// counts), kept in the workspace's CAS and replayed at the top of its new folder
    /// ([`crate::recovery::continue_cut_work`]). Only the workspace's own folder, on the unit's
    /// branch `branch`; a loop's member gets its files at its first start, in round 1 of its
    /// loop (which starts again), and its later rounds start from their round's base as ever (a
    /// member handed another member's work gets none, [`carried_agents`]); a node with no saved
    /// try, or whose saved try no longer fitted, is not listed and its retry runs as before.
    pub(super) async fn earlier_try_work(
        &self,
        of: &SessionCheckpoint,
        checkpoints: &[SessionCheckpoint],
        graph: &FlowGraph,
        branch: Option<&UnitBranch>,
    ) -> BTreeMap<NodeId, NodeContinuationMode> {
        let mut carried = BTreeMap::new();
        let Some(branch) = branch else {
            return carried;
        };
        let mut agents = carried_agents(graph);
        let same = |c: &&SessionCheckpoint| {
            c.turn_id == of.turn_id && c.card_id == of.card_id && c.round == of.round
        };
        // The failed attempts right before this one, latest first (a few at most).
        let mut runs = Vec::new();
        for back in 1..=EARLIER_TRIES_LOOKED_AT {
            let Some(n) = of.attempt.get().checked_sub(back).filter(|n| *n > 0) else {
                break;
            };
            let found = (checkpoints.iter().filter(same)).find(|c| c.attempt.get() == n);
            match found
                .filter(|c| c.state == Cp::Failed)
                .and_then(|c| c.run_id.clone())
            {
                Some(run) => runs.push(run),
                None => break,
            }
        }
        use flow_contracts::AssetStore as _;
        for run in &runs {
            if agents.is_empty() {
                break;
            }
            let found = crate::recovery::earlier_try_patches(&branch.repo, run, &agents).await;
            let (patches, reached) = found;
            // A node that got further than a stop in this run never reaches further back.
            agents.retain(|node| !reached.contains(node));
            for (node, failed_ref, bytes) in patches {
                let name = format!("{node}.earlier-try.patch");
                let assets = self.store.asset_store();
                let put = assets.put_bytes(&bytes, &name, AssetKind::Code, "text/x-diff", &node);
                match put.await {
                    Ok(handle) => {
                        let mode = NodeContinuationMode::ReplayFromPatch {
                            patch_asset_hash: handle.hash,
                            base_checkpoint_ref: failed_ref,
                        };
                        carried.insert(node, mode);
                    }
                    Err(err) => tracing::warn!(%node, error = %err, "earlier try's files not kept"),
                }
            }
        }
        carried
    }

    /// Whether Try again continues from files the failed try of `node` in `run` wrote (in the
    /// repository `repo`): it is an agent whose files are carried ([`carried_agents`]; a
    /// conversation's later turn as its speaker) and its try saved some.
    async fn keeps_files(&self, repo: &Path, run: &RunId, node: &NodeId) -> bool {
        let origin = flow_engine::session_engine::conversation::origin_of(node);
        let one = BTreeSet::from([node.clone()]);
        carried_agents(&self.graph).contains(&origin)
            && !crate::recovery::earlier_try_patches(repo, run, &one)
                .await
                .0
                .is_empty()
    }

    /// Records why the step of `key` failed: the first failed node's failure (in its CLI's own
    /// words when its log holds them), else the step's own finding (its work could not be put
    /// on its branch, its output was missing or failed its check). Each agent of the turn gets
    /// its own node's failure, or none when its run did not fail itself. The attempt's
    /// checkpoint (saved `Failed` with `finding` as its error) keeps the same record: a card's
    /// failure is read from there, and a later attempt never wears an earlier one's.
    pub(super) async fn record_step_failure(
        &self,
        key: &UnitKey,
        result: &RunResult,
        finding: &str,
        repo: Option<&Path>,
    ) {
        let at = now_utc_ms();
        let mut nodes: Vec<(Option<AgentId>, FailureInfo)> = Vec::new();
        let mut run_id = None;
        if let Ok(details) = result {
            let id = &details.summary.run_id;
            run_id = Some(id.clone());
            // A node failed itself when it failed, was rolled back, or its CLI's plan ran out (a
            // run whose quota is used up can still end as succeeded, with nothing handed in).
            let own = |n: &&NodeExecutionSnapshot| {
                matches!(n.status, NodeRunStatus::Failed | NodeRunStatus::RolledBack)
                    || matches!(n.quota_status, QuotaStatus::Exhausted { .. })
            };
            for node in details.nodes.iter().filter(own) {
                let mut info = self.node_failure(id, node, at).await;
                if let Some(repo) = repo
                    && self.keeps_files(repo, id, &node.node_id).await
                {
                    info.keeps_files = Some(true);
                }
                nodes.push((self.agent_of(&node.node_id), info));
            }
        }
        let turn = nodes.first().map(|(_, info)| info.clone()).or_else(|| {
            let finding = finding.trim();
            (!finding.is_empty()).then(|| {
                let mut info = classify_failure(&FailureSignals {
                    error: Some(finding),
                    at_utc_ms: at,
                    ..FailureSignals::default()
                });
                info.run_id.clone_from(&run_id);
                info
            })
        });
        let Some(turn) = turn else { return };
        let recorded = self.put_failure(&key.turn_id, turn, &nodes).await;
        let mut attempt = self.attempt_record(key, Cp::Failed, Some(finding.to_owned()), None);
        attempt.failure = Some(recorded);
        if let Err(err) = self.store.db().save_checkpoint(&attempt).await {
            let turn_id = &key.turn_id;
            tracing::warn!(session = %self.sid, %turn_id, error = %err, "attempt failure not kept");
        }
    }

    /// Records why a pass that failed stopped the turns it was running: `reason` is the pass's
    /// own error, so the kind comes from its words (most often a problem inside the app).
    pub(super) async fn record_pass_failure(&self, turn_id: &TurnId, reason: &str) {
        let info = classify_failure(&FailureSignals {
            error: Some(reason),
            at_utc_ms: now_utc_ms(),
            ..FailureSignals::default()
        });
        let _ = self.put_failure(turn_id, info, &[]).await;
    }

    async fn node_failure(
        &self,
        run_id: &RunId,
        node: &NodeExecutionSnapshot,
        at: i64,
    ) -> FailureInfo {
        let log = (self.store.paths().run_logs_dir(run_id))
            .map(|dir| dir.join(format!("{}.log", node.node_id.as_str())));
        let tail = match log {
            Some(path) => read_log_tail(&path).await,
            None => Vec::new(),
        };
        let mut info = classify_failure(&FailureSignals {
            error: node.error.as_deref(),
            quota: Some(&node.quota_status),
            log_tail: &tail,
            at_utc_ms: at,
        });
        info.run_id = Some(run_id.clone());
        info.node_id = Some(node.node_id.clone());
        // The app's tool bridge is looked for next to the daemon's own program: name that place.
        if info.hint.as_deref() == Some(TOOL_BRIDGE)
            && let Some(dir) = std::env::current_exe()
                .ok()
                .and_then(|p| p.parent().map(Path::to_path_buf))
        {
            info.hint = Some(dir.join(TOOL_BRIDGE).display().to_string());
        }
        info
    }

    /// The agent bound to graph node `id`, when it is an agent node with one.
    pub(super) fn agent_of(&self, id: &NodeId) -> Option<AgentId> {
        let node = self.graph.nodes.iter().find(|n| &n.id == id)?;
        match &node.kind {
            NodeKind::Agent { agent_id, .. } => agent_id.clone(),
            NodeKind::Start {}
            | NodeKind::End {}
            | NodeKind::Input { .. }
            | NodeKind::Code { .. }
            | NodeKind::Harness { .. }
            | NodeKind::LoopController { .. }
            | NodeKind::Router { .. }
            | NodeKind::SubFlow { .. } => None,
        }
    }

    /// Puts `turn` on the turn and each agent's own failure on it; answers the turn's failure
    /// as recorded (named after the agent whose run failed, when one did).
    async fn put_failure(
        &self,
        turn_id: &TurnId,
        turn: FailureInfo,
        nodes: &[(Option<AgentId>, FailureInfo)],
    ) -> FailureInfo {
        let mut recorded = turn.clone();
        let edited = self.edit_turn(turn_id, |t, _| {
            let mut failure = turn.clone();
            for agent in &mut t.agents {
                let own = (agent.agent_id.as_ref())
                    .and_then(|id| (nodes.iter()).find(|(a, _)| a.as_ref() == Some(id)));
                agent.failure = own.map(|(_, info)| FailureInfo {
                    agent_name: Some(agent.agent_name.clone()),
                    ..info.clone()
                });
                if failure.agent_name.is_none()
                    && failure.node_id.is_some()
                    && own.is_some_and(|(_, info)| info.node_id == failure.node_id)
                {
                    failure.agent_name = Some(agent.agent_name.clone());
                }
            }
            // The turn may still be moving to `Failed`: a read shows it only once it is there.
            recorded.clone_from(&failure);
            t.failure = Some(failure);
        });
        if let Err(err) = edited.await {
            tracing::warn!(session = %self.sid, %turn_id, error = %err, "failure not recorded");
        }
        recorded
    }
}

/// The last lines of the log at `path`, oldest first; none when it cannot be read.
async fn read_log_tail(path: &Path) -> Vec<String> {
    let Ok(mut file) = tokio::fs::File::open(path).await else {
        return Vec::new();
    };
    let len = file.metadata().await.map_or(0, |m| m.len());
    let start = len.saturating_sub(TAIL_BYTES);
    if file.seek(std::io::SeekFrom::Start(start)).await.is_err() {
        return Vec::new();
    }
    let mut bytes = Vec::new();
    if file.read_to_end(&mut bytes).await.is_err() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&bytes);
    let mut lines: Vec<&str> = text.lines().collect();
    // A read that starts inside the file starts inside a line: that piece is dropped.
    if start > 0 && !lines.is_empty() {
        lines.remove(0);
    }
    let from = lines.len().saturating_sub(TAIL_LINES);
    lines
        .get(from..)
        .unwrap_or_default()
        .iter()
        .map(|l| (*l).to_owned())
        .collect()
}
