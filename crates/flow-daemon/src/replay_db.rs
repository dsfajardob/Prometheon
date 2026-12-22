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
//! processes get no [`flow_contracts::RUN_KEY_ENV_VAR`].

use std::sync::Arc;

use async_trait::async_trait;
use flow_contracts::{
    Blake3Hash, ContractResult, NodeExecutionRequest, NodeExecutionResult, NodeExecutor, NodeId,
    NodeRunStatus, QuotaStatus, RunId, RunKey, RunKeyScope,
};
use flow_engine::replay_keys::{RecordedOutput, handoff_hash};
use serde_json::json;
use sqlx::Row;

use crate::{
    WorkspaceDb,
    agent_executor::SessionRunContext,
    db::{node_run_status_to_str, row_to_node_snapshot},
    error::DaemonError,
};

/// How many words [`asked_with`] gives.
pub const ASKED_WITH_LEN: usize = 4;

/// The words a unit's work was asked with, at the positions `handoff_hash` (and `plan_reuse`)
/// take them. This one function gives them where a node's row is recorded and where a retry
/// plans what it takes again, so the two always agree. A position never moves (a new word is
/// added at the end) and an absent word is `""` at its own position, never left out:
/// 0. the fix the step's output check asked for ([`SessionRunContext::repair`]);
/// 1. what the person asked to change when they sent the work back
///    ([`SessionRunContext::feedback`]);
/// 2. the session's brief, as the session holds it;
/// 3. the card's text: its code, title, brief, acceptance criteria and the codes of the cards
///    it depends on (all that its prompt prints of it) as one JSON array.
#[must_use]
pub fn asked_with(ctx: &SessionRunContext) -> [String; ASKED_WITH_LEN] {
    let card = ctx.card.as_ref().map(|c| {
        let criteria = c.acceptance_criteria.as_deref().unwrap_or_default();
        json!([c.code, c.title, c.brief, criteria, c.depends_on_codes]).to_string()
    });
    [
        ctx.repair.clone().unwrap_or_default(),
        ctx.feedback.clone().unwrap_or_default(),
        ctx.brief.clone(),
        card.unwrap_or_default(),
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
    /// The keying of a run for `ctx`; `None` when it does no unit's work (no `key_scope`).
    /// Shared, so a run starting holds one pointer of it across its awaits.
    #[must_use]
    pub fn of(db: &WorkspaceDb, ctx: &SessionRunContext) -> Option<Arc<Self>> {
        Some(Arc::new(Self {
            db: db.clone(),
            scope: ctx.key_scope.clone()?,
            asked_with: asked_with(ctx),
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
    /// by their run's `runs.started_at_ms` descending (a node row has no time of its own), and
    /// rows of runs started at the same time by their own order, the last written first. This
    /// order is what "newest" means to `lookup_reusable_output` and `plan_reuse`. Only a read:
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
             ORDER BY r.started_at_ms DESC, nr.rowid DESC",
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
        let [.., words] = asked_with(&ctx(&card));
        assert_eq!(
            words,
            r#"["C-2","Login","Add the form","It logs in",["C-1"]]"#
        );

        let unwritten = SessionCard {
            acceptance_criteria: None,
            ..card.clone()
        };
        let [.., words] = asked_with(&ctx(&unwritten));
        assert_eq!(words, r#"["C-2","Login","Add the form","",["C-1"]]"#);

        // A dependency changed between a failure and its retry: the same inputs hash apart.
        let inputs = BTreeMap::from([(PortId::from("prompt"), FlowValue::Text("start".into()))]);
        let hash = |card: &SessionCard| {
            let asked = asked_with(&ctx(card));
            handoff_hash(&inputs, &asked.each_ref().map(String::as_str))
        };
        let moved = SessionCard {
            depends_on_codes: vec!["C-0".to_owned()],
            ..card.clone()
        };
        assert_ne!(hash(&card), hash(&moved));
    }
}
