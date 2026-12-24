//! The appetite while a session runs (EPC-007 FTR-SIZE, SIZE-02B): the one warning when active
//! work passes it (its notice in the attention list is the engine's, `flow_engine::attention`).
//!
//! The minutes come from the flow the session was launched with (its `appetite`, else the
//! default policy). The session is held to its resolved appetite, else the one chosen, and an
//! `Auto` still unresolved counts as Medium. Nothing here pauses or stops a session.

use flow_contracts::{AppetiteChoice, Session, SessionEvent};
use flow_engine::{
    attention::minutes_label,
    session_engine::{appetite::appetite_overrun, appetite_plan::size_label, lifecycle::is_ended},
};
use sqlx::SqlitePool;

use crate::{
    appetite_planning::{held, policy_of},
    session_estimates::session_active_secs,
};

/// The warning `session` is due now, with its line for the turn's activity: `None` when it was
/// told already, it has ended, or its cards' active work (`card_run_intervals`, work side by
/// side counted once) has not passed its appetite. Reads only.
///
/// # Errors
/// The workspace store could not be read.
pub(crate) async fn appetite_warning(
    pool: &SqlitePool,
    session: &Session,
) -> Result<Option<(SessionEvent, String)>, sqlx::Error> {
    if session.appetite_warned_at_utc_ms.is_some() || is_ended(session.status) {
        return Ok(None);
    }
    let active = session_active_secs(pool, &session.id).await?;
    let held = Some(held(session).unwrap_or(AppetiteChoice::Medium));
    let Some(
        event @ SessionEvent::AppetiteExceeded {
            appetite,
            appetite_minutes,
            active_secs,
        },
    ) = appetite_overrun(&policy_of(session), held, active, false)
    else {
        return Ok(None);
    };
    let line = format!(
        "The cards have taken {} of active work, past the {} appetite of {}. Work goes on.",
        minutes_label(active_secs.div_ceil(60)),
        size_label(appetite),
        minutes_label(u64::from(appetite_minutes)),
    );
    Ok(Some((event, line)))
}

#[cfg(test)]
mod tests {
    use flow_contracts::{Session, SessionStatus};
    use serde_json::json;

    use super::appetite_warning;

    /// The first words of the warning line; the Turn view's test reads the same file.
    const NOTE_FIXTURE: &str = include_str!("../../../tests/fixtures/appetite-note.json");

    /// A Small session with 16 minutes of active work: warned while it runs, never once it has
    /// ended. The Turn view gives the warning tone to the note that starts with the fixture's
    /// `warning_start`: a reworded line must change the fixture, and so the screen, too.
    #[tokio::test]
    async fn the_warning_line_keeps_its_first_words_and_an_ended_session_gets_none()
    -> Result<(), Box<dyn std::error::Error>> {
        let fixture: serde_json::Value = serde_json::from_str(NOTE_FIXTURE)?;
        let start = fixture["warning_start"]
            .as_str()
            .ok_or("appetite-note.json has no warning_start")?;
        let one = sqlx::sqlite::SqlitePoolOptions::new().max_connections(1);
        let pool = one.connect("sqlite::memory:").await?;
        sqlx::query(
            "CREATE TABLE card_run_intervals (session_id TEXT, started_at_utc_ms INTEGER, \
             ended_at_utc_ms INTEGER)",
        )
        .execute(&pool)
        .await?;
        sqlx::query("INSERT INTO card_run_intervals VALUES ('ses_1', 0, 960000)")
            .execute(&pool)
            .await?;
        let session = |status: SessionStatus| -> serde_json::Result<Session> {
            serde_json::from_value(
                json!({"id": "ses_1", "project_id": null, "project_name": "A",
                "title": "T", "brief": "", "status": status, "yolo_enabled": false,
                "delivered_round": 0, "current_round": 1, "delivery_policy": "Manual",
                "commit_author_mode": "KeepAgentName", "active_turn_id": null,
                "linked_run_id": null, "turns": [], "cards": [], "timeline": [], "assets": [],
                "created_at_utc_ms": 1, "updated_at_utc_ms": 2, "appetite": "small"}),
            )
        };
        let cases = [
            (SessionStatus::Running, true),
            (SessionStatus::Completed, false),
            (SessionStatus::Stopped, false),
        ];
        for (status, warned) in cases {
            let due = appetite_warning(&pool, &session(status)?).await?;
            let line = due.map(|(_, line)| line).unwrap_or_default();
            assert_eq!(line.starts_with(start), warned, "{status:?}: {line}");
        }
        Ok(())
    }
}
