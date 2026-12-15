//! Parts of the flow definition that steer a session (IMPLEMENTATION_PLAN.md §2.4): the gate a
//! step opens and the settings a flow runs with. They are data in `flows/<flow_id>.json`, so
//! when work waits for the user is decided by the flow and never by code.
//!
//! This module holds types only. No logic, no I/O.

use std::num::NonZeroU32;

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{CommitAuthorMode, DeliveryPolicy, GateKind};

/// The decision a step waits for once its output is in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct StepGateDef {
    pub kind: GateKind,
    /// What the user is asked, in one sentence. A default wording is used when missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
}

/// How a flow runs as a session. In a flow file every field is optional and a missing field
/// means "not set here". In a session's events the settings are resolved: every field is
/// present except `max_rounds`, where a missing value means there is no limit, and an empty
/// `auto_resolve_gates` means no gate resolves by itself.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct FlowSettings {
    /// Gates that resolve as approved without the user.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_resolve_gates: Option<Vec<GateKind>>,
    /// Let an agent of the flow answer questions meant for the user.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_answer_questions: Option<bool>,
    /// How many rounds the session may run before it stops and asks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_rounds: Option<NonZeroU32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery_policy: Option<DeliveryPolicy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit_author_mode: Option<CommitAuthorMode>,
}
