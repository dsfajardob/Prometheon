//! The usage reads (FTR-USAGE): `GET /api/usage` over the known workspaces and
//! `GET /api/sessions/{id}/usage` for one session. Both read the stores read-only (a GET never
//! changes state) and sum in SQL; a count no CLI reported stays "not reported", never 0.

use std::collections::BTreeMap;

use axum::{
    Json, Router,
    extract::{Path as AxumPath, Query, State},
    routing::get,
};
use flow_contracts::{
    LiveRunningInvocation, ProjectId, Session, SessionEvent, SessionId, SessionStatus, SessionTurn,
    SessionUsageReport, TimeFigures, TurnStatus, UsageGroupBy, UsageResponse, UsageTotals,
    now_utc_ms,
};
use flow_engine::time_figures::{RunSpan, StepSpan, TimeScope, time_figures};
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

const TOP_CARDS: u32 = 10;

pub fn usage_router() -> Router<AppState> {
    Router::new()
        .route("/usage", get(get_usage))
        .route("/sessions/{id}/usage", get(get_session_usage))
}

#[derive(Debug, Default, Deserialize)]
struct UsageQuery {
    project_id: Option<String>,
    session_id: Option<String>,
    flow_id: Option<String>,
    group_by: Option<String>,
    /// Records started at or after this time.
    since_utc_ms: Option<i64>,
    /// Records started before this time.
    until_utc_ms: Option<i64>,
    /// How many groups are listed (default 200, at most 1000); the rest are summed as one row.
    limit: Option<u32>,
}

/// How many groups a read lists unless it asks for another number.
const DEFAULT_GROUP_LIMIT: u32 = 200;
/// The most groups a read lists, whatever it asks: the rest are summed as one row.
const MAX_GROUP_LIMIT: u32 = 1000;

/// `group_by` as the query gives it: `agent`, `provider` (or `harness`), `card`, `turn`,
/// `round`, `session`, `flow` or `source`.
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

/// The groups most tokens first, `limit` of them, and the rest summed as one row.
fn cut(
    groups: impl IntoIterator<Item = UsageTotals>,
    limit: usize,
) -> (Vec<UsageTotals>, Option<UsageTotals>) {
    let mut out: Vec<UsageTotals> = groups.into_iter().collect();
    out.sort_by(|a, b| {
        (reported_sum(&b.tokens).cmp(&reported_sum(&a.tokens))).then_with(|| a.key.cmp(&b.key))
    });
    let left = out.split_off(limit.min(out.len()));
    let rest = (!left.is_empty()).then(|| {
        let mut rest = UsageTotals::default();
        for group in &left {
            add_totals(&mut rest, group);
        }
        rest
    });
    (out, rest)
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
    let project_id = q
        .project_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ProjectId::from);
    let filter = UsageFilter {
        session_id: q.session_id.filter(|s| !s.is_empty()).map(SessionId::new),
        flow_id: q.flow_id.filter(|f| !f.is_empty()),
        since_utc_ms: q.since_utc_ms,
        until_utc_ms: q.until_utc_ms,
    };
    let limit = q.limit.unwrap_or(DEFAULT_GROUP_LIMIT).min(MAX_GROUP_LIMIT);
    let limit = usize::try_from(limit).unwrap_or(usize::MAX);
    let mut totals = UsageTotals::default();
    let mut groups: BTreeMap<Option<String>, UsageTotals> = BTreeMap::new();
    let mut left_out = 0_u32;
    for entry in state.db.list_workspaces().await? {
        if project_id.as_ref().is_some_and(|pid| pid != &entry.id) {
            continue;
        }
        // A store not made yet has no records; an older or unavailable one is counted as left
        // out, as is one whose read fails (the others still answer).
        let store = match state.workspaces.lookup(&entry.root_path).await? {
            WorkspaceLookup::Open(store) => store,
            WorkspaceLookup::Uninitialized(_) => continue,
            WorkspaceLookup::Outdated(_) | WorkspaceLookup::Unavailable(_) => {
                left_out = left_out.saturating_add(1);
                continue;
            }
        };
        let pool = store.db().pool();
        let Some(group) = group_by else {
            match usage_db::totals(pool, &filter).await {
                Ok(found) => add_totals(&mut totals, &found),
                Err(err) => {
                    tracing::warn!(error = %err, root = %entry.root_path.display(), "usage read failed");
                    left_out = left_out.saturating_add(1);
                }
            }
            continue;
        };
        // Every group of each store: one group can be large in one store and small in another,
        // so the limit is applied once all are summed.
        let found = match usage_db::groups(pool, &filter, group, None, false).await {
            Ok(found) => found,
            Err(err) => {
                tracing::warn!(error = %err, root = %entry.root_path.display(), "usage read failed");
                left_out = left_out.saturating_add(1);
                continue;
            }
        };
        for row in found.kept {
            let key = row.key.clone();
            let into = groups.entry(key.clone()).or_insert_with(|| UsageTotals {
                key,
                ..UsageTotals::default()
            });
            add_totals(into, &row);
        }
    }
    if group_by.is_some() {
        // The totals are those of the group rows, so the two never disagree.
        for group in groups.values() {
            add_totals(&mut totals, group);
        }
    }
    let (groups, rest) = cut(groups.into_values(), limit);
    Ok(Json(UsageResponse {
        group_by,
        totals,
        groups,
        rest,
        stores_left_out: (left_out > 0).then_some(left_out),
    }))
}

/// "Of which sub-agents" for the session's own runs (not demo ones): each run that started one,
/// as `/inside` reads it, summed by its standing.
async fn session_sub_agents(
    db: &crate::WorkspaceDb,
    sid: &SessionId,
) -> Result<Option<flow_contracts::SubAgentShare>, DaemonError> {
    let ids: Vec<String> = sqlx::query_scalar(
        "SELECT i.id FROM invocations i
         WHERE i.session_id = ?1 AND i.is_demo = 0 AND (i.sub_agent_count > 0
            OR EXISTS (SELECT 1 FROM sub_runs s WHERE s.invocation_id = i.id))
         ORDER BY i.started_at_utc_ms, i.id",
    )
    .bind(sid.as_str())
    .fetch_all(db.pool())
    .await?;
    let mut runs = Vec::with_capacity(ids.len());
    for id in &ids {
        let columns = db.invocation_inside_columns(id).await?.unwrap_or_default();
        let sub_runs = db.list_sub_runs(id).await?;
        runs.extend(crate::inside_routes::stored_sub_agent_usage(
            &columns, &sub_runs,
        ));
    }
    Ok(flow_engine::session_sub_agent_share(&runs))
}

async fn get_session_usage(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<Json<SessionUsageReport>> {
    let sid = SessionId::new(id);
    let (store, session) = find_session_ro(&state, &sid).await?;
    let pool = store.db().pool();
    let filter = UsageFilter {
        session_id: Some(sid.clone()),
        ..UsageFilter::default()
    };
    let by = &filter;
    let group = |g| async move {
        Ok::<_, sqlx::Error>(usage_db::groups(pool, by, g, None, false).await?.kept)
    };
    let report = async {
        Ok::<_, sqlx::Error>(SessionUsageReport {
            session_id: sid.clone(),
            totals: usage_db::totals(pool, &filter).await?,
            incomplete_agents: usage_db::incomplete_agents(pool, &sid).await?,
            by_agent: group(UsageGroupBy::Agent).await?,
            by_harness: group(UsageGroupBy::Harness).await?,
            by_turn: group(UsageGroupBy::Turn).await?,
            by_round: group(UsageGroupBy::Round).await?,
            top_cards: (usage_db::groups(pool, &filter, UsageGroupBy::Card, Some(TOP_CARDS), true)
                .await?)
                .kept,
            consults: usage_db::consults(pool, &sid).await?,
            column_durations: Vec::new(),
            gate_waits: Vec::new(),
            sub_agents: None,
            times: None,
        })
    };
    let mut report = report.await.map_err(DaemonError::from)?;
    report.sub_agents = session_sub_agents(store.db(), &sid).await?;
    // Column and gate times come from the session's card moves and gates.
    let events = (store.db().event_store())
        .board_and_gate_events(&sid)
        .await
        .map_err(DaemonError::from)?;
    let now = times_end(session.status, session.updated_at_utc_ms, now_utc_ms());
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
    let runs = usage_db::run_spans(pool, &filter)
        .await
        .map_err(DaemonError::from)?;
    let mut running = store.db().event_store().running_invocations(&sid);
    let ids: Vec<&str> = running.iter().map(|r| r.invocation_id.as_str()).collect();
    let recorded = usage_db::recorded(pool, &ids)
        .await
        .map_err(DaemonError::from)?;
    running.retain(|r| !recorded.contains(&r.invocation_id));
    report.times = Some(session_times(&session, runs, &running, now_utc_ms()));
    Ok(Json(report))
}

/// Where the session's time went at `at`: its finished runs (as their records keep them) and
/// those running now (as the daemon holds them, none with a record yet), its steps from their
/// start to their end (one going on, while the session is open, to `at`), each agent named as
/// the session's steps name it.
fn session_times(
    session: &Session,
    runs: Vec<RunSpan>,
    running: &[LiveRunningInvocation],
    at: i64,
) -> TimeFigures {
    let open = !flow_engine::session_engine::lifecycle::is_ended(session.status);
    let live = running.iter().map(|r| RunSpan {
        agent_id: r.agent_id.clone(),
        start: r.started_at_utc_ms,
        end: None,
    });
    let spans: Vec<RunSpan> = runs.into_iter().chain(live).collect();
    let mut turns: Vec<&SessionTurn> = session.turns.iter().collect();
    turns.sort_by_key(|t| t.order_index);
    let steps: Vec<StepSpan> = (turns.iter())
        .filter_map(|t| {
            let start = t.started_at_utc_ms?;
            let going = matches!(t.status, TurnStatus::Running | TurnStatus::WaitingForYou);
            let end = match t.ended_at_utc_ms {
                Some(end) => Some(end),
                None if open && going => None,
                None => return None,
            };
            Some(StepSpan {
                key: t.id.as_str().to_owned(),
                label: t.title.clone(),
                start,
                end,
            })
        })
        .collect();
    let mut times = time_figures(&spans, &steps, TimeScope::Session { open }, at);
    for agent in &mut times.agents {
        agent.label = (session.turns.iter().flat_map(|t| &t.agents))
            .find(|a| a.agent_id.as_ref() == Some(&agent.agent_id))
            .map(|a| a.agent_name.clone());
    }
    times
}

/// Where a session's column and gate times stop: at an ended session's last change, never
/// "now", so "Done" and a gate left open stop growing when the session ends.
fn times_end(status: SessionStatus, updated_at_utc_ms: i64, now: i64) -> i64 {
    if flow_engine::session_engine::lifecycle::is_ended(status) {
        updated_at_utc_ms.min(now)
    } else {
        now
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_ended_sessions_times_stop_at_its_end() {
        assert_eq!(times_end(SessionStatus::Completed, 100, 900), 100);
        assert_eq!(times_end(SessionStatus::Cancelled, 100, 900), 100);
        assert_eq!(times_end(SessionStatus::NeedsYou, 100, 900), 900);
    }

    #[test]
    fn group_words_read_and_refuse() {
        assert_eq!(group_of("provider"), Some(UsageGroupBy::Harness));
        assert_eq!(group_of("card"), Some(UsageGroupBy::Card));
        assert_eq!(group_of("model"), None);
    }

    #[test]
    fn groups_past_the_limit_are_summed_as_one_row() {
        let group = |key: &str, input: u64| UsageTotals {
            key: Some(key.to_owned()),
            invocations: 1,
            tokens: flow_contracts::ReportedTokens {
                input_tokens: Some(input),
                ..Default::default()
            },
            ..UsageTotals::default()
        };
        let (kept, rest) = cut([group("a", 1), group("b", 30), group("c", 20)], 1);
        let keys: Vec<_> = kept.iter().filter_map(|g| g.key.as_deref()).collect();
        assert_eq!(keys, ["b"]);
        let rest = rest.unwrap_or_default();
        assert_eq!((rest.invocations, rest.tokens.input_tokens), (2, Some(21)));
        assert_eq!(cut([group("a", 1)], 5).1, None);
    }
}
