//! "Needs you" and "What happened" (FTR-ATTENTION): what waits for the person in every known
//! workspace, and what happened there without them.
//!
//! Nothing of this is stored. Both lists are derived on request from records that already
//! exist: the sessions, gates, questions, deliveries, CLI holds and trigger runs of each
//! workspace store (`<workspace>/.prometheon/store.db`), and the agent and flow definition
//! files. An item is there while its record waits and gone when that record is settled: there
//! is no "seen" and no "dismissed", and nothing is kept in the app's data folder.
//!
//! One route answers with the lists (`GET /api/attention`, an [`AttentionSnapshot`]) and one
//! frame of the global stream keeps them current (`attention.changed`, an
//! [`AttentionChangedFrame`]). The lists are built in one place only, the pure
//! `flow_engine::attention::derive_attention_snapshot`.
//!
//! This module holds types only. No logic, no I/O.

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{AttentionItem, ProjectId, SessionId, TurnId};

/// The most rows of "What happened" one snapshot holds.
pub const ACTIVITY_FEED_MAX_ITEMS: u32 = 50;
/// How far back "What happened" looks: three days, in milliseconds.
pub const ACTIVITY_FEED_WINDOW_MS: i64 = 3 * 24 * 60 * 60 * 1000;

/// What a row of "What happened" tells. These only inform: none of them waits for the person.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ActivityKind {
    /// A session ended: it finished, failed, was stopped (by the person or at its round
    /// limit) or was cancelled.
    SessionEnded,
    /// A session's active work went past its appetite; work goes on.
    AppetiteExceeded,
    /// A session's work reached a folder's target branch.
    Delivered,
    /// Something was decided without the person: a gate resolved by the session's own rules,
    /// or a question answered by an agent or by its default.
    DecidedForYou,
}

/// One row of "What happened". Derived from one stored event and never stored itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ActivityFeedItem {
    /// Stable for the event it comes from, and unique across every workspace.
    pub id: String,
    pub kind: ActivityKind,
    /// What happened, in one sentence a person understands.
    pub sentence: String,
    /// The session to open; missing when the row belongs to no session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<SessionId>,
    pub session_title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<ProjectId>,
    pub project_name: String,
    /// The turn it happened in, when it happened in one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<TurnId>,
    #[specta(type = specta_typescript::Number)]
    pub at_utc_ms: i64,
    /// Why the session failed, on the newest `SessionEnded` row of a session that is `Failed`
    /// now: its first failed turn's failure (`turn_id` names that turn).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<crate::FailureInfo>,
}

/// What `GET /api/attention` answers: everything that waits for the person and what happened
/// lately, over every known workspace.
///
/// Order, the same in each list: newest first (`waiting_since_utc_ms`, or `at_utc_ms`,
/// descending), then by `id`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AttentionSnapshot {
    /// What waits for the person. Its length is the number beside Home in the sidebar and in
    /// the title of the browser's tab.
    pub items: Vec<AttentionItem>,
    /// What the person should know and that asks nothing of them (`AppetiteExceeded`,
    /// `QuotaWarning`): shown after `items`, never counted.
    pub notices: Vec<AttentionItem>,
    /// "What happened": at most [`ACTIVITY_FEED_MAX_ITEMS`] rows of the last
    /// [`ACTIVITY_FEED_WINDOW_MS`].
    pub activity: Vec<ActivityFeedItem>,
}

/// `attention.changed`: the frame the global stream sends a client that asked for it
/// (`GET /ws/global?attention=1`) when what waits for the person, or what happened, is no
/// longer what was last sent.
///
/// It carries the whole new snapshot, so a client replaces its lists and reads nothing again.
/// It is not an event of any store: it is never written, never replayed and has no sequence
/// number (`seq` is 0, as on every frame that is not a stored event). A client reads
/// `GET /api/attention` once when its socket opens and is kept current by these frames. It is
/// told from the stream's other frames by its `attention` field.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AttentionChangedFrame {
    #[specta(type = specta_typescript::Number)]
    pub seq: u64,
    #[specta(type = specta_typescript::Number)]
    pub ts_utc_ms: i64,
    pub attention: AttentionSnapshot,
}

impl AttentionChangedFrame {
    /// The frame for `attention` as derived at `ts_utc_ms`.
    #[must_use]
    pub const fn new(ts_utc_ms: i64, attention: AttentionSnapshot) -> Self {
        Self {
            seq: 0,
            ts_utc_ms,
            attention,
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::AttentionKind;

    /// An item written before this feature (none of the optional fields) still reads, the new
    /// kinds go by their names, and an item writes only the fields it has.
    #[test]
    fn items_stay_readable_and_new_kinds_and_fields_are_optional() -> Result<(), serde_json::Error>
    {
        let old = json!({
            "id": "att_turn_trn_1", "kind": "TurnWaitingForYou", "session_id": "ses_1",
            "session_title": "Checkout", "project_id": null, "project_name": "Shop",
            "turn_id": "trn_1", "card_code": null, "sentence": "'Spec' waits for you",
            "action_label": "Continue", "waiting_since_utc_ms": 5
        });
        let item: AttentionItem = serde_json::from_value(old.clone())?;
        assert_eq!(
            (&item.reason, &item.card_id, &item.agent_id),
            (&None, &None, &None)
        );
        assert_eq!(serde_json::to_value(&item)?, old);

        for (kind, name) in [
            (AttentionKind::SessionPaused, "SessionPaused"),
            (AttentionKind::DeliveryWaiting, "DeliveryWaiting"),
            (AttentionKind::QuotaExhausted, "QuotaExhausted"),
            (AttentionKind::UnreadProgram, "UnreadProgram"),
            (AttentionKind::UnreadCodeNode, "UnreadCodeNode"),
        ] {
            assert_eq!(serde_json::to_value(kind)?, json!(name));
        }

        let held: AttentionItem = serde_json::from_value(json!({
            "id": "att_quota_prj_1_ClaudeCode", "kind": "QuotaExhausted", "session_id": "",
            "session_title": "", "project_id": "prj_1", "project_name": "Shop", "turn_id": null,
            "card_code": null, "sentence": "ClaudeCode is out of quota in Shop",
            "action_label": "Try now", "waiting_since_utc_ms": 9, "harness_id": "ClaudeCode",
            "reason": "2 runs wait"
        }))?;
        assert_eq!(held.harness_id, Some(crate::HarnessId::new("ClaudeCode")));
        assert_eq!(held.reason.as_deref(), Some("2 runs wait"));
        Ok(())
    }

    /// A snapshot keeps its three lists apart, and the frame that carries one is told by its
    /// `attention` field and never has a sequence number.
    #[test]
    fn the_snapshot_and_its_frame_round_trip() -> Result<(), serde_json::Error> {
        let row = ActivityFeedItem {
            id: "act_ses_1_7".to_owned(),
            kind: ActivityKind::SessionEnded,
            sentence: "'Checkout' finished".to_owned(),
            session_id: Some(SessionId::new("ses_1")),
            session_title: "Checkout".to_owned(),
            project_id: None,
            project_name: "Shop".to_owned(),
            turn_id: None,
            at_utc_ms: 7,
            failure: None,
        };
        let frame = AttentionChangedFrame::new(
            8,
            AttentionSnapshot {
                activity: vec![row],
                ..AttentionSnapshot::default()
            },
        );
        let wire = serde_json::to_value(&frame)?;
        assert_eq!(wire["seq"], json!(0));
        assert_eq!(wire["attention"]["items"], json!([]));
        assert_eq!(wire["attention"]["notices"], json!([]));
        assert_eq!(
            wire["attention"]["activity"][0]["kind"],
            json!("session_ended")
        );
        assert!(wire["attention"]["activity"][0].get("turn_id").is_none());
        assert_eq!(
            serde_json::from_value::<AttentionChangedFrame>(wire)?,
            frame
        );
        Ok(())
    }
}
