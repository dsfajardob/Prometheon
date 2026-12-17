//! Human review nodes in a session's step runs: the node waits at a gate the person decides
//! like any other (its row, its "Needs you" item, a versioned decision and its audit row).
//! Approve runs the node, send back ends the attempt so the driver runs the step again with
//! the note, Stop ends the run and the driver ends the session.

use std::{collections::BTreeMap, num::NonZeroU32, sync::Arc, time::Duration};

use async_trait::async_trait;
use flow_contracts::{
    CardId, ContractError, ContractResult, EventStore, GateKind, NewEvent, NodeId, SessionEvent,
    SessionId, TurnId, TurnStatus, generate_prefixed_ulid, now_utc_ms,
    session_runtime::{GateDecision, GateId, OpenGate},
};
use flow_engine::{FlowGateRequest, GateHook};
use tokio::sync::broadcast::error::RecvError;

use crate::{
    error::DaemonError,
    session_driver::edit_session,
    sessions_db::{apply_turn_status_transition, keeps_ended_status, make_turn_activity_item},
    workspace_stores::WorkspaceStore,
};

/// How long the wait goes without an event before it reads the gate again.
const RECHECK: Duration = Duration::from_secs(2);

/// The gate hook of one session step run.
pub struct NodeReviewHook {
    pub store: Arc<WorkspaceStore>,
    pub session_id: SessionId,
    pub turn_id: TurnId,
    pub card_id: Option<CardId>,
    /// Each node's label, for the question the person is asked.
    pub labels: BTreeMap<NodeId, String>,
}

#[async_trait]
impl GateHook for NodeReviewHook {
    async fn wait_for_decision(&self, request: FlowGateRequest) -> ContractResult<GateDecision> {
        // "Wait for me" is the session's own gate, decided before the step's run started.
        if request.kind != GateKind::NodeHumanReview {
            return Ok(GateDecision::Approve);
        }
        match self.wait(&request.node_id).await {
            Ok(Some(decision)) => Ok(decision),
            Ok(None) => Err(ContractError::Cancelled),
            Err(err) => Err(ContractError::Other(err.to_string())),
        }
    }
}

impl NodeReviewHook {
    /// Opens the node's gate and waits for its decision; `None` when the gate closed without
    /// one (its turn stopped waiting, was deleted, or the session ended).
    async fn wait(&self, node_id: &NodeId) -> Result<Option<GateDecision>, DaemonError> {
        let db = self.store.db();
        let mut events = db.event_store().subscribe();
        let label = self
            .labels
            .get(node_id)
            .map_or(node_id.as_str(), String::as_str);
        let prompt = format!("Review the work before '{label}' goes on");
        let gate = OpenGate {
            gate_id: GateId::new(generate_prefixed_ulid("gat")),
            session_id: self.session_id.clone(),
            kind: GateKind::NodeHumanReview,
            version: NonZeroU32::MIN,
            prompt: prompt.clone(),
            turn_id: Some(self.turn_id.clone()),
            card_id: self.card_id.clone(),
            node_id: Some(node_id.clone()),
            opened_at_utc_ms: now_utc_ms(),
            closed_note: None,
        };
        // The turn waits before the gate exists: a node gate on a turn that does not wait is
        // closed (`gate_closed_by`).
        self.set_turn(TurnStatus::WaitingForYou, Some(&prompt))
            .await?;
        db.open_gate(&gate).await?;
        let opened = SessionEvent::GateOpened {
            gate_id: gate.gate_id.clone(),
            kind: gate.kind,
            turn_id: gate.turn_id.clone(),
            card_id: gate.card_id.clone(),
            prompt,
        };
        let event = NewEvent::session(self.session_id.clone(), None, opened);
        db.event_store().append(event).await?;
        loop {
            let gates = db.list_gates(Some(&self.session_id)).await?;
            let decisions = db.list_gate_decisions(&self.session_id).await?;
            if let Some(record) = decisions.into_iter().find(|d| d.gate_id == gate.gate_id) {
                let others_wait = gates.iter().any(|(g, open)| {
                    *open && g.gate_id != gate.gate_id && g.turn_id == gate.turn_id
                });
                if record.decision != GateDecision::Stop && !others_wait {
                    self.set_turn(TurnStatus::Running, None).await?;
                }
                return Ok(Some(record.decision));
            }
            if !gates
                .iter()
                .any(|(g, open)| *open && g.gate_id == gate.gate_id)
            {
                return Ok(None);
            }
            if let Ok(Err(RecvError::Closed)) = tokio::time::timeout(RECHECK, events.recv()).await {
                tokio::time::sleep(RECHECK).await;
            }
        }
    }

    /// Moves the turn to `status` (back to running only from waiting), with `note` in its
    /// activity; an ended session is left as it is.
    async fn set_turn(&self, status: TurnStatus, note: Option<&str>) -> Result<(), DaemonError> {
        let db = self.store.db();
        edit_session(db, &self.session_id, None, |s| {
            if keeps_ended_status(s) {
                return Ok(false);
            }
            let Some(t) = s.turns.iter_mut().find(|t| t.id == self.turn_id) else {
                return Ok(false);
            };
            let back = status == TurnStatus::Running && t.status != TurnStatus::WaitingForYou;
            if back {
                return Ok(false);
            }
            let now = now_utc_ms();
            if t.status != status {
                apply_turn_status_transition(t, status, now);
            }
            if let Some(note) = note {
                t.activity
                    .push(make_turn_activity_item(note.to_owned(), now));
            }
            Ok(true)
        })
        .await
    }
}
