//! The appetite while a session runs (EPC-007 FTR-SIZE, SIZE-02B): the one warning when active
//! work passes it, and its item in the attention list.
//!
//! The minutes come from the flow the session was launched with (its `appetite`, else the
//! default policy). The session is held to its resolved appetite, else the one chosen, and an
//! `Auto` still unresolved counts as Medium. Nothing here pauses or stops a session.

use flow_contracts::{
    AppetiteChoice, AttentionItem, AttentionKind, FlowAppetitePolicy, Session, SessionEvent,
};
use flow_engine::session_engine::{
    appetite::{appetite_minutes, appetite_overrun},
    lifecycle::is_ended,
};
use sqlx::SqlitePool;

use crate::session_estimates::session_active_secs;

fn policy(session: &Session) -> FlowAppetitePolicy {
    let snap = session.launch_snapshot.as_ref();
    snap.and_then(|s| s.flow.appetite).unwrap_or_default()
}

/// The size the session is held to now.
fn held_to(session: &Session) -> AppetiteChoice {
    let chosen = session.appetite.filter(|a| *a != AppetiteChoice::Auto);
    (session.resolved_appetite.or(chosen)).unwrap_or(AppetiteChoice::Medium)
}

const fn label(appetite: AppetiteChoice) -> &'static str {
    match appetite {
        AppetiteChoice::Auto => "Auto",
        AppetiteChoice::Small => "Small",
        AppetiteChoice::Medium => "Medium",
        AppetiteChoice::Large => "Large",
    }
}

/// `minutes` as people say them: `15 min`, `4 h`, `1 h 30 min`.
fn duration(minutes: u64) -> String {
    match (minutes / 60, minutes % 60) {
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m} min"),
    }
}

/// The warning `session` is due now, with its line for the turn's activity: `None` when it was
/// told already or its cards' active work (`card_run_intervals`, work side by side counted
/// once) has not passed its appetite. Reads only.
///
/// # Errors
/// The workspace store could not be read.
pub(crate) async fn appetite_warning(
    pool: &SqlitePool,
    session: &Session,
) -> Result<Option<(SessionEvent, String)>, sqlx::Error> {
    if session.appetite_warned_at_utc_ms.is_some() {
        return Ok(None);
    }
    let active = session_active_secs(pool, &session.id).await?;
    let held = Some(held_to(session));
    let Some(
        event @ SessionEvent::AppetiteExceeded {
            appetite,
            appetite_minutes,
            active_secs,
        },
    ) = appetite_overrun(&policy(session), held, active, false)
    else {
        return Ok(None);
    };
    let line = format!(
        "The cards have taken {} of active work, past the {} appetite of {}. Work goes on.",
        duration(active_secs.div_ceil(60)),
        label(appetite),
        duration(u64::from(appetite_minutes)),
    );
    Ok(Some((event, line)))
}

/// One `AppetiteExceeded` item per session that was warned and has not ended, waiting since
/// the warning. Built from the sessions as stored; it goes away when the session ends.
#[must_use]
pub(crate) fn appetite_attention_items(sessions: &[Session]) -> Vec<AttentionItem> {
    let item = |s: &Session| {
        let since = s
            .appetite_warned_at_utc_ms
            .filter(|_| !is_ended(s.status))?;
        let held = held_to(s);
        let minutes = appetite_minutes(&policy(s), held)?;
        Some(AttentionItem {
            id: format!("att_appetite_{}", s.id),
            kind: AttentionKind::AppetiteExceeded,
            session_id: s.id.clone(),
            session_title: s.title.clone(),
            project_id: s.project_id.clone(),
            project_name: s.project_name.clone(),
            turn_id: s.active_turn_id.clone(),
            card_code: None,
            sentence: format!(
                "The work has taken more than its {} appetite of {}; it goes on.",
                label(held),
                duration(u64::from(minutes)),
            ),
            action_label: "Open session".to_owned(),
            waiting_since_utc_ms: since,
            gate: None,
            trigger_id: None,
            breakpoint_id: None,
        })
    };
    sessions.iter().filter_map(item).collect()
}
