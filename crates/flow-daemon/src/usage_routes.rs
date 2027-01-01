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
    LiveRunningInvocation, MAX_CHILD_DEPTH, ProjectId, Session, SessionEvent, SessionId,
    SessionStatus, SessionTurn, SessionUsageReport, TimeFigures, UsageGroupBy, UsageResponse,
    UsageTotals, now_utc_ms,
};
use flow_engine::time_figures::{
    RunSpan, SessionClock, StepFacts, StepSpan, TimeScope, step_span, time_figures,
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
    report.times = Some(read_session_times(store.db(), &session).await?);
    Ok(Json(report))
}

/// The sessions inside `session`, a level at a time, at most [`MAX_CHILD_DEPTH`] levels down.
async fn sessions_inside(
    db: &crate::WorkspaceDb,
    session: &SessionId,
) -> Result<Vec<SessionId>, DaemonError> {
    let (mut inside, mut level) = (Vec::new(), vec![session.clone()]);
    for _ in 0..MAX_CHILD_DEPTH {
        let mut below = Vec::new();
        for parent in &level {
            below.extend(db.child_session_ids(parent, false).await?);
        }
        if below.is_empty() {
            break;
        }
        inside.extend(below.iter().cloned());
        level = below;
    }
    Ok(inside)
}

/// The session's times now: its runs and those of the sessions inside it, as their records
/// keep them, and the runs going now. The running list is taken first and the records read
/// after it in one transaction, so a run that ends meanwhile is counted once.
async fn read_session_times(
    db: &crate::WorkspaceDb,
    session: &Session,
) -> Result<TimeFigures, DaemonError> {
    let inside = sessions_inside(db, &session.id).await?;
    let live = db.event_store();
    let mut running: Vec<(LiveRunningInvocation, bool)> = (live.running_invocations(&session.id))
        .into_iter()
        .map(|r| (r, false))
        .collect();
    for id in &inside {
        running.extend(live.running_invocations(id).into_iter().map(|r| (r, true)));
    }
    let ids: Vec<&str> = (running.iter())
        .map(|(r, _)| r.invocation_id.as_str())
        .collect();
    let (mut runs, recorded) = usage_db::session_spans(db.pool(), &session.id, &inside, &ids)
        .await
        .map_err(DaemonError::from)?;
    runs.extend(live_spans(&running, &recorded));
    Ok(session_times(session, &runs, now_utc_ms()))
}

/// The runs going now as spans from their start, those with a record left out (the record
/// counts them). The holds on a CLI limit are no work, as its record will leave them out: a run
/// held now stands, its time before the hold less the holds it came back from; a run back from
/// holds counts on, less them.
fn live_spans(
    running: &[(LiveRunningInvocation, bool)],
    recorded: &std::collections::HashSet<String>,
) -> Vec<RunSpan> {
    (running.iter())
        .filter(|(r, _)| !recorded.contains(&r.invocation_id))
        .map(|(r, inside)| {
            let held_ms = r.held_ms.unwrap_or(0);
            let held = i64::try_from(held_ms).unwrap_or(i64::MAX);
            let start = r.started_at_utc_ms;
            let end = (r.held_since_utc_ms).map(|since| since.saturating_sub(held).max(start));
            RunSpan {
                agent_id: r.agent_id.clone(),
                start,
                end,
                inside: *inside,
                held_ms: if end.is_some() { 0 } else { held_ms },
            }
        })
        .collect()
}

/// Whether the session's time goes on: not while paused (it stands at the pause), between
/// rounds or ended (it stands at its end).
fn session_clock(session: &Session) -> SessionClock {
    match session.status {
        SessionStatus::Paused => SessionClock::Paused {
            since: session.paused_at_utc_ms,
        },
        SessionStatus::BetweenRounds => SessionClock::Stopped { end: None },
        SessionStatus::Completed
        | SessionStatus::Failed
        | SessionStatus::Stopped
        | SessionStatus::StoppedAtLimit
        | SessionStatus::Cancelled => SessionClock::Stopped {
            end: Some(session.updated_at_utc_ms),
        },
        SessionStatus::Running
        | SessionStatus::NeedsYou
        | SessionStatus::BlockedNeedsYou
        | SessionStatus::Pausing => SessionClock::Going,
    }
}

/// Where the session's time went at `at`: `runs` (its own and those of the sessions inside
/// it), its steps of this round from their start to their end, each agent named as the
/// session's steps name it.
fn session_times(session: &Session, runs: &[RunSpan], at: i64) -> TimeFigures {
    let clock = session_clock(session);
    let mut turns: Vec<&SessionTurn> = session.turns.iter().collect();
    turns.sort_by_key(|t| t.order_index);
    let steps: Vec<StepSpan> = (turns.iter())
        .filter_map(|t| {
            let facts = StepFacts {
                key: t.id.as_str(),
                label: &t.title,
                status: t.status,
                started_at: t.started_at_utc_ms,
                ended_at: t.ended_at_utc_ms,
            };
            step_span(facts, clock)
        })
        .collect();
    let mut times = time_figures(runs, &steps, TimeScope::Session(clock), at);
    // A session that repeats keeps only this round's turns.
    times.steps_round = (session.repeat_state.is_some() && session.current_round > 1)
        .then_some(session.current_round);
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
    use flow_contracts::StepState;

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

    /// A session in `status` (paused at `paused`, in round `round`) with its turns as
    /// `(id, status, started, ended)`.
    fn session_of(
        status: SessionStatus,
        paused: Option<i64>,
        round: u32,
        turns: &[(&str, &str, Option<i64>, Option<i64>)],
    ) -> Session {
        let turns: Vec<_> = (turns.iter().enumerate())
            .map(|(i, (id, status, started, ended))| {
                serde_json::json!({
                    "id": id, "session_id": "ses_t", "order_index": i, "round": round,
                    "title": id.to_uppercase(), "requires": "", "human_gate": false,
                    "output_spec": {"requirement": "Optional", "expected_kind": null, "description": ""},
                    "loop_label": null, "status": status, "started_at_utc_ms": started,
                    "ended_at_utc_ms": ended, "duration_ms": 0,
                    "tokens": {"input_tokens": 0, "output_tokens": 0},
                    "agents": [], "outputs": [], "conversation": [], "activity": []
                })
            })
            .collect();
        serde_json::from_value(serde_json::json!({
            "id": "ses_t", "project_name": "P", "title": "S", "brief": "", "status": status,
            "paused_at_utc_ms": paused, "yolo_enabled": false, "delivered_round": 0,
            "current_round": round, "delivery_policy": "Manual",
            "commit_author_mode": "KeepAgentName", "turns": turns, "cards": [],
            "timeline": [], "assets": [], "created_at_utc_ms": 1, "updated_at_utc_ms": 90
        }))
        .unwrap_or_else(|e| panic!("a test session deserializes: {e}"))
    }

    #[test]
    fn a_session_s_steps_follow_their_status_and_its_clock_stops_when_paused() {
        let turns = [
            ("trn_spec", "Done", Some(0), Some(10)),
            // Sent back: it runs again with the end of its first run still kept.
            ("trn_build", "Running", Some(10), Some(30)),
            ("trn_ask", "WaitingForYou", Some(40), None),
            ("trn_next", "Pending", None, None),
        ];
        let going = session_of(SessionStatus::NeedsYou, None, 1, &turns);
        let times = session_times(&going, &[], 100);
        let steps: Vec<_> = (times.steps.iter())
            .map(|s| (s.key.as_str(), s.ms, s.state))
            .collect();
        assert_eq!(
            steps,
            [
                ("trn_spec", 10, StepState::Done),
                ("trn_build", 90, StepState::Running),
                ("trn_ask", 60, StepState::WaitingForYou),
            ]
        );
        assert_eq!(
            (times.wall_ms, times.ticking, times.steps_round),
            (Some(100), true, None)
        );

        let mut paused = session_of(SessionStatus::Paused, Some(50), 3, &turns);
        paused.repeat_state = Some(flow_contracts::SessionRepeatState::default());
        let times = session_times(&paused, &[], 100);
        let steps: Vec<_> = (times.steps.iter()).map(|s| (s.ms, s.state)).collect();
        assert_eq!(
            steps,
            [
                (10, StepState::Done),
                (40, StepState::Paused),
                (10, StepState::Paused)
            ]
        );
        assert_eq!(
            (times.wall_ms, times.ticking, times.steps_round),
            (Some(50), false, Some(3))
        );
        // A session that does not repeat keeps every round's turns: no round to name.
        let rounds = session_of(SessionStatus::Paused, Some(50), 3, &turns);
        assert_eq!(session_times(&rounds, &[], 100).steps_round, None);

        // Ended, saved last at 90: its wall time stands at the end of its work (10).
        let ended = session_of(SessionStatus::Completed, None, 1, &turns[..1]);
        let times = session_times(&ended, &[], 500);
        assert_eq!((times.wall_ms, times.ticking), (Some(10), false));
    }

    fn live(id: &str, agent: &str, started: i64) -> LiveRunningInvocation {
        LiveRunningInvocation {
            invocation_id: id.to_owned(),
            node_id: flow_contracts::NodeId::new("n"),
            agent_id: flow_contracts::AgentId::new(agent),
            turn_id: None,
            card_id: None,
            started_at_utc_ms: started,
            kind: None,
            harness_id: None,
            held_ms: None,
            held_since_utc_ms: None,
        }
    }

    #[test]
    fn a_live_run_counts_to_the_read_once_and_not_while_it_is_held() {
        let held_now = LiveRunningInvocation {
            held_ms: Some(30),
            held_since_utc_ms: Some(500),
            ..live("inv_held", "agt_qa", 100)
        };
        let back = LiveRunningInvocation {
            held_ms: Some(40),
            ..live("inv_back", "agt_dev", 200)
        };
        let running = [
            (live("inv_live", "agt_pm", 300), false),
            // Ended during the read: its record counts it.
            (live("inv_done", "agt_pm", 50), false),
            (held_now, false),
            (back, true),
        ];
        let recorded = std::iter::once("inv_done".to_owned()).collect();
        let spans: Vec<_> = live_spans(&running, &recorded)
            .into_iter()
            .map(|r| {
                (
                    r.agent_id.as_str().to_owned(),
                    r.start,
                    r.end,
                    r.held_ms,
                    r.inside,
                )
            })
            .collect();
        let own = |a: &str, start, end, held| (a.to_owned(), start, end, held, false);
        assert_eq!(
            spans,
            [
                own("agt_pm", 300, None, 0),
                // Held since 500 after 30 held before: it stands, no running time.
                own("agt_qa", 100, Some(470), 0),
                // Back from a 40 ms hold, in a session inside: it counts on, less the hold.
                ("agt_dev".to_owned(), 200, None, 40, true),
            ]
        );
        let times = time_figures(
            &live_spans(&running, &recorded),
            &[],
            TimeScope::Session(SessionClock::Going),
            1_000,
        );
        // 100-470 and 200-960 and 300-1000: 100-1000 worked; 370 + 760 + 700 of agent time.
        assert_eq!(
            (times.running, times.worked_ms, times.agent_ms),
            (2, 900, 1_830)
        );
    }
}
