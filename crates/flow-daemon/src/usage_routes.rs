//! The usage reads (FTR-USAGE): `GET /api/usage` over the known workspaces and
//! `GET /api/sessions/{id}/usage` for one session. Both read the stores read-only (a GET never
//! changes state) and sum in SQL; a count no CLI reported stays "not reported", never 0.

#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

use std::collections::BTreeMap;

use axum::{
    Json, Router,
    extract::{Path as AxumPath, Query, State},
    routing::get,
};
use flow_contracts::{
    EventFilter, EventPayload, EventStore as _, SessionEvent, SessionId, SessionUsageReport,
    UsageGroupBy, UsageResponse, UsageTotals, now_utc_ms,
};
use flow_engine::usage_rules::{add_totals, column_durations, gate_waits, reported_sum};
use serde::Deserialize;

use crate::{
    error::{DaemonError, Spec002ApiError},
    routes::AppState,
    session_export::find_session_ro,
    usage_db::{self, UsageFilter},
    workspace_stores::WorkspaceLookup,
};

type ApiResult<T> = Result<T, Spec002ApiError>;

const EVENT_PAGE: u32 = 1000;
const TOP_CARDS: u32 = 10;

pub fn usage_router() -> Router<AppState> {
    Router::new()
        .route("/usage", get(get_usage))
        .route("/sessions/{id}/usage", get(get_session_usage))
}

#[derive(Debug, Default, Deserialize)]
struct UsageQuery {
    session_id: Option<String>,
    flow_id: Option<String>,
    group_by: Option<String>,
}

/// `group_by` as the query gives it: `agent`, `provider` (or `harness`), `card`, `turn`,
/// `round`, `session` or `flow`.
fn group_of(word: &str) -> Option<UsageGroupBy> {
    match word {
        "agent" => Some(UsageGroupBy::Agent),
        "provider" | "harness" => Some(UsageGroupBy::Harness),
        "card" => Some(UsageGroupBy::Card),
        "turn" => Some(UsageGroupBy::Turn),
        "round" => Some(UsageGroupBy::Round),
        "session" => Some(UsageGroupBy::Session),
        "flow" => Some(UsageGroupBy::Flow),
        "source" => Some(UsageGroupBy::Source),
        _ => None,
    }
}

fn by_tokens(groups: impl IntoIterator<Item = UsageTotals>) -> Vec<UsageTotals> {
    let mut out: Vec<UsageTotals> = groups.into_iter().collect();
    out.sort_by(|a, b| {
        (reported_sum(&b.tokens).cmp(&reported_sum(&a.tokens))).then_with(|| a.key.cmp(&b.key))
    });
    out
}

async fn get_usage(
    State(state): State<AppState>,
    Query(q): Query<UsageQuery>,
) -> ApiResult<Json<UsageResponse>> {
    let group_by = match q.group_by.as_deref().filter(|g| !g.is_empty()) {
        None => None,
        Some(word) => Some(group_of(word).ok_or_else(|| {
            Spec002ApiError::bad_request(format!(
                "group_by '{word}' is not one of agent, provider, card, turn, round, session, flow, source"
            ))
        })?),
    };
    let filter = UsageFilter {
        session_id: q.session_id.filter(|s| !s.is_empty()).map(SessionId::new),
        flow_id: q.flow_id.filter(|f| !f.is_empty()),
    };
    let mut totals = UsageTotals::default();
    let mut groups: BTreeMap<Option<String>, UsageTotals> = BTreeMap::new();
    for entry in state.db.list_workspaces().await? {
        // A store that is missing, older or not made yet has no usage records to read.
        let store = match state.workspaces.lookup(&entry.root_path).await? {
            WorkspaceLookup::Open(store) => store,
            WorkspaceLookup::Outdated(_)
            | WorkspaceLookup::Unavailable(_)
            | WorkspaceLookup::Uninitialized(_) => continue,
        };
        let pool = store.db().pool();
        let found = usage_db::totals(pool, &filter)
            .await
            .map_err(DaemonError::from)?;
        add_totals(&mut totals, &found);
        if let Some(group) = group_by {
            let rows =
                (usage_db::groups(pool, &filter, group, None).await).map_err(DaemonError::from)?;
            for row in rows {
                let key = row.key.clone();
                let into = groups.entry(key.clone()).or_insert_with(|| UsageTotals {
                    key,
                    ..UsageTotals::default()
                });
                add_totals(into, &row);
            }
        }
    }
    Ok(Json(UsageResponse {
        group_by,
        totals,
        groups: by_tokens(groups.into_values()),
    }))
}

async fn get_session_usage(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<Json<SessionUsageReport>> {
    let sid = SessionId::new(id);
    let (store, _session) = find_session_ro(&state, &sid).await?;
    let pool = store.db().pool();
    let filter = UsageFilter {
        session_id: Some(sid.clone()),
        flow_id: None,
    };
    let group = |g| usage_db::groups(pool, &filter, g, None);
    let report = async {
        Ok::<_, sqlx::Error>(SessionUsageReport {
            session_id: sid.clone(),
            totals: usage_db::totals(pool, &filter).await?,
            incomplete_agents: usage_db::incomplete_agents(pool, &sid).await?,
            by_agent: group(UsageGroupBy::Agent).await?,
            by_harness: group(UsageGroupBy::Harness).await?,
            by_turn: group(UsageGroupBy::Turn).await?,
            by_round: group(UsageGroupBy::Round).await?,
            top_cards: usage_db::groups(pool, &filter, UsageGroupBy::Card, Some(TOP_CARDS)).await?,
            consults: usage_db::consults(pool, &sid).await?,
            column_durations: Vec::new(),
            gate_waits: Vec::new(),
        })
    };
    let mut report = report.await.map_err(DaemonError::from)?;
    // Column and gate times come from the session's events.
    let filter = EventFilter {
        session_id: Some(sid.clone()),
        run_id: None,
    };
    let (mut events, mut since) = (Vec::new(), 0_u64);
    loop {
        let page = (store.db().event_store())
            .replay(&filter, since, EVENT_PAGE)
            .await
            .map_err(DaemonError::from)?;
        let full = page.len() == usize::try_from(EVENT_PAGE).unwrap_or(usize::MAX);
        let Some(last) = page.last() else { break };
        since = last.seq;
        events.extend(page.into_iter().filter_map(|e| {
            let EventPayload::Session(
                event @ (SessionEvent::CardMoved { .. }
                | SessionEvent::GateOpened { .. }
                | SessionEvent::GateResolved { .. }),
            ) = e.payload
            else {
                return None;
            };
            Some((e.ts_utc_ms, event))
        }));
        if !full {
            break;
        }
    }
    let now = now_utc_ms();
    let moves: Vec<_> = (events.iter())
        .filter_map(|(ts, e)| {
            let SessionEvent::CardMoved {
                card_id, from, to, ..
            } = e
            else {
                return None;
            };
            Some((*ts, card_id.clone(), *from, *to))
        })
        .collect();
    let gates: Vec<_> = events.iter().map(|(ts, e)| (*ts, e)).collect();
    report.column_durations = column_durations(&moves, now);
    report.gate_waits = gate_waits(&gates, now);
    Ok(Json(report))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn group_words_read_and_refuse() {
        assert_eq!(group_of("provider"), Some(UsageGroupBy::Harness));
        assert_eq!(group_of("card"), Some(UsageGroupBy::Card));
        assert_eq!(group_of("model"), None);
    }
}
