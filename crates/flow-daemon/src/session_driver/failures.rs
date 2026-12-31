//! Records why a step failed, once, where it failed: on its turn (`SessionTurn::failure`), on
//! each agent whose own run failed (`TurnAgentExecution::failure`) and on the failed attempt
//! (`SessionCheckpoint::failure`, which is a card's own record), from what the run already
//! knows (each failed node's error and quota state, and the last lines of its log). The words
//! are sorted into a kind by the pure [`classify_failure`]; the screens explain the kind.
//! Best effort: a record that cannot be written leaves the failure as it was, unexplained.

use std::path::Path;

use flow_contracts::{
    AgentId, CardExecutionState as Cp, FailureInfo, NodeExecutionSnapshot, NodeKind, NodeRunStatus,
    QuotaStatus, RunId, TurnId, now_utc_ms,
};
use flow_engine::failure_rules::{FailureSignals, TOOL_BRIDGE, classify_failure};
use flow_engine::session_engine::state::UnitKey;
use tokio::io::{AsyncReadExt, AsyncSeekExt};

use super::{Driver, RunResult};

/// How much of the end of a node's log is read, in bytes.
const TAIL_BYTES: u64 = 64 * 1024;
/// How many of its last lines are looked at.
const TAIL_LINES: usize = 60;

impl Driver {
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
                let info = self.node_failure(id, node, at).await;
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
    fn agent_of(&self, id: &flow_contracts::NodeId) -> Option<AgentId> {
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
