//! Workspace-scoped process registry and orphan-sweep contracts (`<workspace>/.prometheon/store.db`).
//!
//! Every spawned work process is recorded in SQLite before launch (`Launching`), updated with its
//! [`OsProcessIdentity`] immediately after spawn (`Running`), and closed when reaped normally or
//! resolved by a startup / periodic orphan sweep (hard constraint 8). Records carry executable
//! names only—never command-line arguments or environment values (hard constraint 2).
//!
//! This module holds types only. No I/O.

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{AgentId, CardId, HarnessId, NodeId, RunId, SessionId, TurnId};

/// OS-reported identity of one process at a point in time, captured right after launch and
/// re-queried before an orphan sweep signals a process so a recycled PID is never killed.
///
/// Holds no command-line arguments or environment values (hard constraint 2).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct OsProcessIdentity {
    pub pid: u32,
    /// Unix process group ID (`PGID == pid` for isolated group leaders); absent on Windows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pgid: Option<u32>,
    /// Opaque OS creation-time fingerprint (such as Unix `lstart` / `/proc/<pid>/stat` start ticks
    /// or Windows creation `FILETIME`) that distinguishes a reused PID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_token: Option<String>,
    /// Wall-clock process start time in UTC milliseconds when reported by the OS.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub started_at_utc_ms: Option<i64>,
    /// Executable basename or binary name reported by the OS (never arguments or env).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub executable: Option<String>,
}

/// Lifecycle state of a work process row in `<workspace>/.prometheon/store.db`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum TrackedProcessState {
    /// Written to SQLite before `spawn()` so a crash during launch leaves a durable record.
    Launching,
    /// Spawned on the OS with `pid` (and `os_identity` when available) recorded.
    Running,
    /// Exited and reaped normally by its owning runner.
    Exited,
    /// Verified leftover process tree terminated by a startup or periodic orphan sweep.
    TerminatedOrphan,
    /// Closed without signaling (never finished spawning, already gone on the OS, or PID reused).
    Retired,
}

impl TrackedProcessState {
    /// Whether this registry row still awaits normal exit or orphan sweep resolution.
    #[must_use]
    pub const fn is_open(self) -> bool {
        match self {
            Self::Launching | Self::Running => true,
            Self::Exited | Self::TerminatedOrphan | Self::Retired => false,
        }
    }
}

/// Durable workspace registry row (`<workspace>/.prometheon/store.db`) for one work process.
///
/// Inserted in [`TrackedProcessState::Launching`] before the OS child is spawned, updated to
/// [`TrackedProcessState::Running`] with [`OsProcessIdentity`] right after spawn, and closed on
/// normal exit or orphan sweep. Never stores command-line arguments or environment values (HC2).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct TrackedProcessRecord {
    pub id: String,
    /// PID of the `flow-daemon` instance that registered this process.
    pub daemon_pid: u32,
    /// Binary or executable name being launched (never arguments or env values).
    pub executable: String,
    pub state: TrackedProcessState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pgid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub os_identity: Option<OsProcessIdentity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub working_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<RunId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<SessionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<TurnId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_id: Option<CardId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_id: Option<NodeId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<AgentId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness_id: Option<HarnessId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invocation_id: Option<String>,
    #[specta(type = specta_typescript::Number)]
    pub registered_at_utc_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub spawned_at_utc_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub finished_at_utc_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution_note: Option<String>,
}

/// Pure classification of one open [`TrackedProcessRecord`] during a startup or periodic sweep.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "decision", rename_all = "snake_case")]
pub enum OrphanSweepDecision {
    /// Process is actively owned by a live run or still launching in the current daemon.
    KeepActive,
    /// Pre-launch reservation never recorded a live PID or the process has already exited on the
    /// OS: close the registry row without sending a signal.
    RetireAlreadyExited,
    /// A live OS process occupies `pid`, but its [`OsProcessIdentity`] does not match the
    /// recorded process (PID reuse): close the registry row without signaling.
    RetireIdentityMismatch {
        reason: String,
    },
    /// Verified leftover process or process group whose owner is gone: terminate the process
    /// group (`pgid` on Unix) or process tree (`pid`) and close the registry row.
    TerminateOrphan {
        pid: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pgid: Option<u32>,
        reason: String,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{RunStatus, SessionEvent, export::render_typescript};

    #[test]
    fn process_contracts_event_and_interrupted_status_round_trip_and_export()
    -> Result<(), Box<dyn std::error::Error>> {
        for (state, expected_open) in [
            (TrackedProcessState::Launching, true),
            (TrackedProcessState::Running, true),
            (TrackedProcessState::Exited, false),
            (TrackedProcessState::TerminatedOrphan, false),
            (TrackedProcessState::Retired, false),
        ] {
            assert_eq!(state.is_open(), expected_open);
            let json = serde_json::to_string(&state)?;
            assert_eq!(serde_json::from_str::<TrackedProcessState>(&json)?, state);
        }

        let identity = OsProcessIdentity {
            pid: 4242,
            pgid: Some(4242),
            start_token: Some("Sun Dec 20 01:53:45 2026".to_owned()),
            started_at_utc_ms: Some(1_797_749_625_000),
            executable: Some("claude".to_owned()),
        };
        let record = TrackedProcessRecord {
            id: "prc_01".to_owned(),
            daemon_pid: 1001,
            executable: "claude".to_owned(),
            state: TrackedProcessState::Running,
            pid: Some(4242),
            pgid: Some(4242),
            os_identity: Some(identity.clone()),
            working_dir: Some("/tmp/ws".to_owned()),
            run_id: Some(RunId::new("run_1")),
            session_id: Some(SessionId::new("ses_1")),
            turn_id: Some(TurnId::new("trn_1")),
            card_id: Some(CardId::new("crd_1")),
            node_id: Some(NodeId::new("node_1")),
            agent_id: Some(AgentId::new("agt_1")),
            harness_id: Some(HarnessId::new("claude")),
            invocation_id: Some("inv_1".to_owned()),
            registered_at_utc_ms: 1_797_749_624_900,
            spawned_at_utc_ms: Some(1_797_749_625_000),
            finished_at_utc_ms: None,
            resolution_note: None,
        };
        assert_eq!(
            serde_json::from_str::<TrackedProcessRecord>(&serde_json::to_string(&record)?)?,
            record
        );

        for decision in [
            OrphanSweepDecision::KeepActive,
            OrphanSweepDecision::RetireAlreadyExited,
            OrphanSweepDecision::RetireIdentityMismatch {
                reason: "start_token mismatch".to_owned(),
            },
            OrphanSweepDecision::TerminateOrphan {
                pid: 4242,
                pgid: Some(4242),
                reason: "crashed daemon process group".to_owned(),
            },
        ] {
            let encoded = serde_json::to_string(&decision)?;
            assert_eq!(
                serde_json::from_str::<OrphanSweepDecision>(&encoded)?,
                decision
            );
        }

        let event = SessionEvent::OrphanProcessTerminated {
            process_id: "prc_01".to_owned(),
            pid: 4242,
            pgid: Some(4242),
            executable: "claude".to_owned(),
            reason: "crashed daemon process group".to_owned(),
            run_id: Some(RunId::new("run_1")),
            turn_id: Some(TurnId::new("trn_1")),
            card_id: None,
            node_id: Some(NodeId::new("node_1")),
            agent_id: None,
        };
        assert_eq!(
            serde_json::from_str::<SessionEvent>(&serde_json::to_string(&event)?)?,
            event
        );
        assert_eq!(
            serde_json::to_string(&RunStatus::Interrupted)?,
            "\"Interrupted\""
        );
        assert_eq!(
            serde_json::from_str::<RunStatus>("\"Interrupted\"")?,
            RunStatus::Interrupted
        );

        let ts = render_typescript()?;
        for needle in [
            "export type TrackedProcessRecord",
            "export type TrackedProcessState",
            "export type OsProcessIdentity",
            "export type OrphanSweepDecision",
            "orphan_process_terminated",
            "\"Interrupted\"",
        ] {
            assert!(ts.contains(needle), "missing {needle} in specta output");
        }
        Ok(())
    }
}
