#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! Replay safety in the workspace store (HC8): every agent and code node of a session's unit
//! runs under its run key, and its row of `node_runs` records the key and the hash of what it
//! was handed (`run_key`, `handoff_hash`), so a later try of the same work finds what it
//! recorded. A run outside a session's unit is not keyed: its rows hold neither, and its
//! processes get no [`flow_contracts::RUN_KEY_ENV_VAR`]. A retry after a plain failure goes on
//! from the recorded nodes whose answer still holds ([`RunKeying::plan_after_failure`]).

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use async_trait::async_trait;
use flow_contracts::{
    Blake3Hash, ContractResult, FlowGateRole, FlowGraph, FlowValue, NodeExecutionRequest,
    NodeExecutionResult, NodeExecutor, NodeId, NodeRunStatus, PortId, QuotaStatus, RunId, RunKey,
    RunKeyScope, StepId,
};
use flow_engine::{
    coordinator::RunCheckpoint,
    loop_body_nodes_map,
    replay_keys::{RecordedOutput, handoff_hash, plan_reuse},
};
use serde_json::json;
use sqlx::Row;

use crate::{
    WorkspaceDb,
    agent_executor::SessionRunContext,
    db::{node_run_status_to_str, row_to_node_snapshot},
    error::DaemonError,
    session_driver::git_text,
};

/// How many words [`asked_with`] gives.
pub const ASKED_WITH_LEN: usize = 5;

/// The words a unit's work was asked with, at the positions `handoff_hash` (and `plan_reuse`)
/// take them. This one function gives them where a node's row is recorded and where a retry
/// plans what it takes again, so the two always agree. A position never moves (a new word is
/// added at the end) and an absent word is `""` at its own position, never left out:
/// 0. the fix the step's output check asked for ([`SessionRunContext::repair`]);
/// 1. what the person asked to change when they sent the work back
///    ([`SessionRunContext::feedback`]);
/// 2. the session's brief, as the session holds it;
/// 3. the card's text: its code, title, brief, acceptance criteria and the codes of the cards
///    it depends on (all that its prompt prints of it) as one JSON array;
/// 4. the commit the run's nodes start from when no workspace value feeds them (`base`: the
///    unit's branch head, or the checkout's), `""` in a folder that is not a Git repository.
///
/// A row recorded with fewer words (before position 4) hashes apart and is never taken.
#[must_use]
pub fn asked_with(ctx: &SessionRunContext, base: Option<&str>) -> [String; ASKED_WITH_LEN] {
    let card = ctx.card.as_ref().map(|c| {
        let criteria = c.acceptance_criteria.as_deref().unwrap_or_default();
        json!([c.code, c.title, c.brief, criteria, c.depends_on_codes]).to_string()
    });
    [
        ctx.repair.clone().unwrap_or_default(),
        ctx.feedback.clone().unwrap_or_default(),
        ctx.brief.clone(),
        card.unwrap_or_default(),
        base.unwrap_or_default().to_owned(),
    ]
}

/// What a session unit's run keys its nodes with: the run's store, the unit's scope and the
/// words it was asked with.
pub struct RunKeying {
    db: WorkspaceDb,
    scope: RunKeyScope,
    asked_with: [String; ASKED_WITH_LEN],
}

impl RunKeying {
    /// The keying of a run for `ctx` whose nodes start from `base` ([`asked_with`]); `None` when
    /// it does no unit's work (no `key_scope`). Shared, so a run starting holds one pointer of
    /// it across its awaits.
    #[must_use]
    pub fn of(db: &WorkspaceDb, ctx: &SessionRunContext, base: Option<&str>) -> Option<Arc<Self>> {
        Some(Arc::new(Self {
            db: db.clone(),
            scope: ctx.key_scope.clone()?,
            asked_with: asked_with(ctx, base),
        }))
    }

    /// `inner` running each of its nodes under its key, or `inner` itself for a run that is not
    /// keyed. Put it around the agent and the code executor only: no controller row is keyed.
    #[must_use]
    pub fn wrap(keying: Option<&Arc<Self>>, inner: Arc<dyn NodeExecutor>) -> Arc<dyn NodeExecutor> {
        match keying {
            Some(keying) => Arc::new(Keyed {
                inner,
                keying: Arc::clone(keying),
            }),
            None => inner,
        }
    }

    /// What a retry after a plain failure takes from the records of its work instead of running
    /// it: the checkpoint to seed, whole ([`plan_reuse`] over `flow`, the graph the run runs with
    /// its workspace Inputs rewritten), and the nodes it takes, in the flow's order; `None` when
    /// it takes none. Only the newest succeeded row of a key may answer, and only with an equal
    /// hash. Never taken, nor anything after them: a gate for the person (a review node, a node
    /// of a step that waits for them: they are asked again), a loop and what it feeds, a node
    /// whose newest row hands on a commit its folder no longer has. A record that cannot be read
    /// takes nothing (one warning, no value of it): the step then runs whole, as before.
    pub async fn plan_after_failure(
        &self,
        flow: &FlowGraph,
    ) -> Option<(RunCheckpoint, Vec<NodeId>)> {
        let Ok(mut recorded) = self.db.recorded_outputs(&self.scope).await else {
            let (session, turn) = (&self.scope.session_id, &self.scope.turn_id);
            tracing::warn!(%session, %turn, "the step's finished work was not read: it runs whole");
            return None;
        };
        let waits: BTreeSet<&StepId> = (flow.ui_meta.iter().flat_map(|m| &m.turns))
            .filter(|t| t.waits_for_me())
            .map(|t| &t.id)
            .collect();
        let bodies = loop_body_nodes_map(flow);
        let looped: BTreeSet<&NodeId> = bodies.keys().chain(bodies.values().flatten()).collect();
        let never: BTreeSet<&NodeId> = (flow.nodes.iter())
            .filter(|n| {
                let meta = n.ui_meta.as_ref();
                let review = meta.and_then(|m| m.gate_role) == Some(FlowGateRole::HumanReview);
                let step = meta.and_then(|m| m.turn_id.as_ref());
                looped.contains(&n.id) || review || step.is_some_and(|s| waits.contains(s))
            })
            .map(|n| &n.id)
            .collect();
        recorded.retain(|r| !never.contains(&r.node.node_id));
        // A key whose newest row lost its commit is not taken at all: an older row of it must
        // never answer in its place.
        let mut kept_commits = BTreeMap::new();
        for row in &recorded {
            if !kept_commits.contains_key(&row.run_key) {
                let kept = commits_kept(&row.node.outputs).await;
                kept_commits.insert(row.run_key.clone(), kept);
            }
        }
        recorded.retain(|r| kept_commits.get(&r.run_key) == Some(&true));
        let words = self.asked_with.each_ref().map(String::as_str);
        let completed = plan_reuse(flow, &self.scope, &words, &recorded);
        let taken = |id: &NodeId| recorded.iter().any(|r| &r.node.node_id == id);
        let kept: Vec<NodeId> = (flow.nodes.iter())
            .filter(|n| completed.contains_key(&n.id) && taken(&n.id))
            .map(|n| n.id.clone())
            .collect();
        let checkpoint = RunCheckpoint {
            completed,
            ..RunCheckpoint::default()
        };
        (!kept.is_empty()).then_some((checkpoint, kept))
    }
}

/// Whether every commit a recorded node hands on is still in its folder's repository (a value
/// of a folder that is not a Git repository names none).
async fn commits_kept(outputs: &BTreeMap<PortId, FlowValue>) -> bool {
    for value in outputs.values() {
        let FlowValue::Workspace(snap) = value else {
            continue;
        };
        let sha = snap.commit_sha.trim();
        if sha.is_empty() {
            continue;
        }
        let object = format!("{sha}^{{commit}}");
        let hex = sha.chars().all(|c| c.is_ascii_hexdigit());
        if !hex || git_text(&snap.repo_root, &["cat-file", "-e", &object]).await.is_err() {
            return false;
        }
    }
    true
}

/// Records a node's key and the hash of its handoff on its row, then runs it with the key.
struct Keyed {
    inner: Arc<dyn NodeExecutor>,
    keying: Arc<RunKeying>,
}

#[async_trait]
impl NodeExecutor for Keyed {
    async fn execute(&self, req: NodeExecutionRequest) -> ContractResult<NodeExecutionResult> {
        let RunKeying {
            db,
            scope,
            asked_with,
        } = self.keying.as_ref();
        let key = scope.node_key(&req.node.id, req.iteration);
        // Over the inputs as the node is handed them, before its executor renders or narrows one.
        let hash = handoff_hash(&req.inputs, &asked_with.each_ref().map(String::as_str));
        let (run, node) = (&req.run_id, &req.node.id);
        if let Err(err) = db
            .record_run_key(run, node, req.iteration, &key, &hash)
            .await
        {
            // Without the record a later try only finds less to take again: the node still runs.
            tracing::warn!(%run, %node, error = %err, "the node's run key was not recorded");
        }
        self.inner.execute(req.with_run_key(Some(key))).await
    }
}

impl WorkspaceDb {
    /// Writes `key` and `hash` on the row of `node_id` at `iteration` in `run_id`, and nothing
    /// else of it. A row the run has not written yet is created running with no outputs (every
    /// `NOT NULL` column given); `upsert_node_run` never lists the two columns, so its later
    /// writes keep them.
    pub async fn record_run_key(
        &self,
        run_id: &RunId,
        node_id: &NodeId,
        iteration: u32,
        key: &RunKey,
        hash: &Blake3Hash,
    ) -> Result<(), DaemonError> {
        let quota_json = serde_json::to_string(&QuotaStatus::default())?;
        sqlx::query(
            "INSERT INTO node_runs (run_id, node_id, status, iteration, quota_json, outputs_json,
                run_key, handoff_hash)
             VALUES (?1, ?2, ?3, ?4, ?5, '{}', ?6, ?7)
             ON CONFLICT(run_id, node_id, iteration) DO UPDATE SET
                run_key = excluded.run_key,
                handoff_hash = excluded.handoff_hash",
        )
        .bind(run_id.as_str())
        .bind(node_id.as_str())
        .bind(node_run_status_to_str(NodeRunStatus::Running))
        .bind(i64::from(iteration))
        .bind(&quota_json)
        .bind(key.to_string())
        .bind(hash.as_str())
        .execute(self.pool())
        .await?;
        Ok(())
    }

    /// The succeeded node rows recorded under `scope` (inside [`RunKeyScope::key_range`], read
    /// with the index on `node_runs.run_key`) across every run of the workspace, NEWEST FIRST:
    /// by the order their runs were written (`runs.rowid`, never a clock that can be set back),
    /// and rows of one run by their own order, the last written first. This order is what
    /// "newest" means to `lookup_reusable_output` and `plan_reuse`. Only a read:
    /// it works on a store opened read-only ([`WorkspaceDb::connect_readonly`]), takes no lock.
    pub async fn recorded_outputs(
        &self,
        scope: &RunKeyScope,
    ) -> Result<Vec<RecordedOutput>, DaemonError> {
        let (from, before) = scope.key_range();
        let rows = sqlx::query(
            "SELECT nr.run_key, nr.handoff_hash, nr.node_id, nr.status, nr.iteration,
                    nr.input_tokens, nr.output_tokens, nr.quota_json, nr.break_reason_json,
                    nr.outputs_json, nr.log_asset_json, nr.error, nr.composed_prompt_json
             FROM node_runs nr JOIN runs r ON r.id = nr.run_id
             WHERE nr.run_key >= ?1 AND nr.run_key < ?2 AND nr.handoff_hash IS NOT NULL
               AND nr.status = ?3
             ORDER BY r.rowid DESC, nr.rowid DESC",
        )
        .bind(from)
        .bind(before)
        .bind(node_run_status_to_str(NodeRunStatus::Succeeded))
        .fetch_all(self.pool())
        .await?;
        rows.iter()
            .map(|row| {
                Ok(RecordedOutput {
                    run_key: row.try_get("run_key")?,
                    handoff_hash: Blake3Hash::new(row.try_get::<String, _>("handoff_hash")?),
                    node: row_to_node_snapshot(row)?,
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use flow_contracts::{FlowValue, PortId, SessionCard, SessionId, TurnId};
    use flow_engine::session_engine::integration::integration_card;

    use super::*;

    #[test]
    fn the_card_is_asked_as_its_code_title_brief_criteria_and_dependencies() {
        let mut card = integration_card(SessionId::new("ses_1"), 1, "C-2".into(), vec![], 1, 0);
        card.title = "Login".to_owned();
        card.brief = "Add the form".to_owned();
        card.acceptance_criteria = Some("It logs in".to_owned());
        card.depends_on_codes = vec!["C-1".to_owned()];
        let ctx = |card: &SessionCard| SessionRunContext {
            session_id: SessionId::new("ses_1"),
            turn_id: TurnId::new("trn_1"),
            brief: "Goal".to_owned(),
            card: Some(card.clone()),
            repair: None,
            feedback: None,
            no_send_back: BTreeSet::new(),
            resume: None,
            breakpoints: None,
            node_overrides: BTreeMap::new(),
            owner_routes: Vec::new(),
            appetite: None,
            no_appetite: BTreeSet::new(),
            node_kinds: BTreeMap::new(),
            key_scope: None,
        };
        let [.., words, base] = asked_with(&ctx(&card), Some("c0ffee"));
        assert_eq!(
            (words.as_str(), base.as_str()),
            (r#"["C-2","Login","Add the form","It logs in",["C-1"]]"#, "c0ffee")
        );

        let unwritten = SessionCard {
            acceptance_criteria: None,
            ..card.clone()
        };
        let [.., words, base] = asked_with(&ctx(&unwritten), None);
        assert_eq!(words, r#"["C-2","Login","Add the form","",["C-1"]]"#);
        assert_eq!(base, "");

        // A dependency changed between a failure and its retry: the same inputs hash apart.
        let inputs = BTreeMap::from([(PortId::from("prompt"), FlowValue::Text("start".into()))]);
        let hash = |card: &SessionCard| {
            let asked = asked_with(&ctx(card), None);
            handoff_hash(&inputs, &asked.each_ref().map(String::as_str))
        };
        let moved = SessionCard {
            depends_on_codes: vec!["C-0".to_owned()],
            ..card.clone()
        };
        assert_ne!(hash(&card), hash(&moved));
    }
}
