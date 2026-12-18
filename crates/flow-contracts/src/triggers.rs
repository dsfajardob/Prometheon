//! Trigger contracts: a project session that starts on its own, on a local schedule, when a file
//! dropped in a workspace folder has stayed unchanged for [`FILE_WATCH_STABLE_SECONDS`], or when a
//! local API or CLI call asks for it.
//!
//! A trigger is a workspace record (hard constraint 8), as is every run it made. It holds no
//! credential of any kind (hard constraint 2): there is no mail or outside webhook trigger and so
//! no secret to keep. This module holds types only. No logic, no I/O.

use std::{fmt, num::NonZeroU32};

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{CreateSessionRequest, ProjectId, SessionId, impl_branded_id};

/// Seconds a dropped file must stay unchanged in size and time before it starts a session.
pub const FILE_WATCH_STABLE_SECONDS: u32 = 5;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type)]
#[serde(transparent)]
pub struct TriggerId(pub String);
impl_branded_id!(TriggerId);

/// A day of the week, for a schedule that runs on some days only.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum Weekday {
    Mon,
    Tue,
    Wed,
    Thu,
    Fri,
    Sat,
    Sun,
}

/// When a schedule trigger fires, in the computer's local time.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "every", rename_all = "snake_case")]
pub enum TriggerSchedule {
    /// Every `minutes` minutes from the moment the trigger is turned on.
    Interval { minutes: NonZeroU32 },
    /// At `at_local` (`HH:MM`, 24-hour) on the `weekdays` named; none named means every day.
    Daily {
        at_local: String,
        #[serde(default)]
        weekdays: Vec<Weekday>,
    },
}

/// What starts a trigger. Local sources only: no mail and no outside webhook.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TriggerKind {
    Schedule {
        schedule: TriggerSchedule,
    },
    /// A file dropped in `folder` (relative to the workspace) that matches `pattern` (a glob on
    /// the file name; none means every file).
    FileWatch {
        folder: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pattern: Option<String>,
        /// Also start for files already in the folder when the trigger was saved; by default
        /// only files dropped later count.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        include_existing: Option<bool>,
    },
    /// A call to the daemon's local API or to the `prometheon` command line.
    LocalCall,
}

/// What a trigger does when it fires while a session it started earlier is still going.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum TriggerOverlapPolicy {
    /// Wait and start once the earlier session ends.
    #[default]
    Queue,
    /// Do not start; the run is recorded as skipped.
    Skip,
}

/// One trigger of a project, kept in `<workspace>/.prometheon/store.db`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct TriggerConfig {
    pub id: TriggerId,
    pub project_id: ProjectId,
    pub name: String,
    pub enabled: bool,
    pub kind: TriggerKind,
    /// The session each run starts. `title` and `brief` may hold placeholders that are filled
    /// in when the trigger fires (the file name, the date).
    pub launch: CreateSessionRequest,
    #[serde(default)]
    pub overlap: TriggerOverlapPolicy,
    /// Sessions the trigger may start per local day. Required: a trigger never runs unbounded.
    pub daily_ceiling: NonZeroU32,
    #[specta(type = specta_typescript::Number)]
    pub created_at_utc_ms: i64,
    #[specta(type = specta_typescript::Number)]
    pub updated_at_utc_ms: i64,
}

/// What became of one firing of a trigger.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum TriggerRunOutcome {
    Started,
    /// Waiting for the earlier session to end (`TriggerOverlapPolicy::Queue`).
    Queued,
    /// A session it started earlier was still going (`TriggerOverlapPolicy::Skip`).
    SkippedOverlap,
    /// The daily ceiling was reached.
    BlockedCeiling,
    /// The checks before launch failed; the user is asked in Needs you.
    BlockedPreflight,
    Failed,
    /// Schedule starts that passed while the computer slept or the app was closed: one record
    /// per wake, never started.
    Missed,
}

/// One firing of a trigger. A firing is recorded once per `(trigger_id, idempotency_key)`, also
/// across restarts, so the same schedule slot, file or call never starts two sessions: a repeat
/// is refused by the store and leaves no record.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct TriggerRunRecord {
    pub trigger_id: TriggerId,
    /// The schedule slot, the file and its size and time, or the key the caller gave.
    pub idempotency_key: String,
    pub outcome: TriggerRunOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<SessionId>,
    /// What fired it or why it did not start, in words (the file name, the failed check).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[specta(type = specta_typescript::Number)]
    pub fired_at_utc_ms: i64,
}

/// A trigger as the editor sends it to create or replace one; the id, project and times are
/// the daemon's.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct TriggerDraft {
    pub name: String,
    pub enabled: bool,
    pub kind: TriggerKind,
    pub launch: CreateSessionRequest,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overlap: Option<TriggerOverlapPolicy>,
    pub daily_ceiling: NonZeroU32,
}

/// `POST /api/triggers/{id}/run` and `/dry-run`: a local call. The caller's key makes a
/// retried call start nothing new; `input` fills `{call}` in the launch.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct RunTriggerRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idempotency_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<String>,
}

/// What a firing now would do, without recording or starting anything.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct TriggerDryRun {
    /// The next starts of a schedule; empty for the other kinds.
    #[specta(type = Vec<specta_typescript::Number>)]
    pub next_fire_utc_ms: Vec<i64>,
    pub launch: CreateSessionRequest,
    /// None when the trigger is off or the key already fired (`detail` says which).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<TriggerRunOutcome>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// `POST /api/sessions/{id}/to-trigger`: a trigger that starts the session's launch again,
/// saved off for the person to check and turn on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SessionToTriggerRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub kind: TriggerKind,
    pub daily_ceiling: NonZeroU32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overlap: Option<TriggerOverlapPolicy>,
}

/// The mark on a session a trigger started (`Session::trigger_attribution`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct TriggerAttribution {
    pub trigger_id: TriggerId,
    pub trigger_name: String,
    pub idempotency_key: String,
    #[specta(type = specta_typescript::Number)]
    pub fired_at_utc_ms: i64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trigger_kinds_are_local_only() -> Result<(), serde_json::Error> {
        let cases = [
            (
                r#"{"kind":"schedule","schedule":{"every":"daily","at_local":"07:30","weekdays":["mon"]}}"#,
                true,
            ),
            (
                r#"{"kind":"schedule","schedule":{"every":"interval","minutes":15}}"#,
                true,
            ),
            (r#"{"kind":"file_watch","folder":"inbox"}"#, true),
            (r#"{"kind":"local_call"}"#, true),
            (r#"{"kind":"webhook","url":"https://example.com"}"#, false),
            (r#"{"kind":"mail","address":"a@b.c"}"#, false),
            (
                r#"{"kind":"schedule","schedule":{"every":"interval","minutes":0}}"#,
                false,
            ),
        ];
        for (raw, ok) in cases {
            assert_eq!(
                serde_json::from_str::<TriggerKind>(raw).is_ok(),
                ok,
                "{raw}"
            );
        }
        let config: TriggerConfig = serde_json::from_str(
            r#"{"id":"trg_1","project_id":"prj_1","name":"Nightly","enabled":true,
                "kind":{"kind":"local_call"},
                "launch":{"project_id":"prj_1","project_name":null,"title":"t","brief":"b",
                          "yolo_enabled":false,"turns":[]},
                "daily_ceiling":3,"created_at_utc_ms":1,"updated_at_utc_ms":2}"#,
        )?;
        assert_eq!(config.overlap, TriggerOverlapPolicy::Queue);
        let without_ceiling = r#"{"id":"trg_1","project_id":"prj_1","name":"n","enabled":true,
            "kind":{"kind":"local_call"},"launch":{"project_id":null,"project_name":null,
            "title":"t","brief":"b","yolo_enabled":false,"turns":[]},
            "created_at_utc_ms":1,"updated_at_utc_ms":2}"#;
        assert!(serde_json::from_str::<TriggerConfig>(without_ceiling).is_err());
        Ok(())
    }

    #[test]
    fn sessions_carry_trigger_attribution_and_wake_lock_is_off_by_default()
    -> Result<(), serde_json::Error> {
        let session = r#"{"id":"ses_1","project_id":null,"project_name":"A","title":"T",
            "brief":"","status":"Running","yolo_enabled":false,"delivered_round":0,
            "current_round":1,"delivery_policy":"Manual","commit_author_mode":"KeepAgentName",
            "active_turn_id":null,"linked_run_id":null,"turns":[],"cards":[],"timeline":[],
            "assets":[],"created_at_utc_ms":1,"updated_at_utc_ms":2"#;
        let attribution = r#","trigger_attribution":{"trigger_id":"trg_1",
            "trigger_name":"Nightly","idempotency_key":"slot-1","fired_at_utc_ms":9}"#;
        // (session JSON, trigger it names): a session a person started has none.
        for (raw, trigger) in [
            (format!("{session}}}"), None),
            (
                format!("{session}{attribution}}}"),
                Some(TriggerId::new("trg_1")),
            ),
        ] {
            let parsed: crate::Session = serde_json::from_str(&raw)?;
            assert_eq!(parsed.trigger_attribution.map(|a| a.trigger_id), trigger);
        }
        assert_eq!(
            serde_json::from_str::<crate::AttentionKind>(r#""BlockedTrigger""#)?,
            crate::AttentionKind::BlockedTrigger
        );
        for (raw, keep_awake) in [
            ("{}", None),
            (r#"{"keep_awake_while_running":true}"#, Some(true)),
        ] {
            let settings: crate::AppSettings = serde_json::from_str(raw)?;
            assert_eq!(settings.keep_awake_while_running, keep_awake, "{raw}");
        }
        Ok(())
    }
}
