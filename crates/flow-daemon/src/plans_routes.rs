//! What the user pays and may spend (EPC-013 FTR-PRICING): plan prices (app settings, written
//! through the settings path), a model's price in the user's harness file, and the billed cost
//! limit a person sets for one session (its workspace store).

use std::collections::BTreeMap;

use axum::{
    Json, Router,
    extract::{Path as AxumPath, Query, State},
    routing::{get, post, put},
};
use flow_contracts::{
    FieldValidationError, HarnessId, LoginState, ModelPrice, MoneyBreakdown, PlanCliFacts,
    PlanMeterThresholds, PlanPriceEntry, PlanWindowState, PlanWorthResponse, PlanWorthRow,
    PlansOverviewResponse, SessionCostLimit, SessionCostLimitView, SessionId, UsageGroupBy,
    now_utc_ms,
};
use flow_engine::plan_meter::{has_reset, is_stale, limit_holds_until, window_level};
use flow_engine::{
    pricing::{compute_plan_worth, plan_worth_months},
    usage_rules::add_money,
};
use serde::Deserialize;

use crate::{
    error::{DaemonError, Spec002ApiError},
    routes::AppState,
    usage_db::{self, UsageFilter},
    workspace_stores::WorkspaceLookup,
};

type ApiResult<T> = Result<T, Spec002ApiError>;

pub fn plans_router() -> Router<AppState> {
    Router::new()
        .route("/plans", get(get_plans))
        .route("/plans/refresh", post(refresh_plans))
        .route("/plans/thresholds", put(put_plan_thresholds))
        .route("/plans/prices", get(get_plan_prices).put(put_plan_prices))
        .route("/plans/worth", get(get_plan_worth))
        .route("/harnesses/{id}/models/{model}/price", put(put_model_price))
        .route(
            "/sessions/{id}/cost-limit",
            get(get_session_cost_limit).put(put_session_cost_limit),
        )
}

fn refused(field: &str, message: String) -> Spec002ApiError {
    let fields = vec![FieldValidationError {
        field: field.to_owned(),
        code: "out_of_range".to_owned(),
        message: message.clone(),
    }];
    Spec002ApiError::unprocessable(message, fields)
}

/// The newest limit hits the Plans page lists; older ones still count for a window's level.
const HITS_SHOWN: usize = 20;

/// Every CLI's plan windows, limit hits and facts over the known workspaces and live quota cache
/// (FTR-METER): only what CLIs printed and the daemon already cached; nothing is probed, nothing
/// forecast, and nothing is written (a GET). A store that cannot be read is left out and counted.
async fn get_plans(State(state): State<AppState>) -> ApiResult<Json<PlansOverviewResponse>> {
    build_plans_overview(&state).await.map(Json)
}

/// Runs read-only live quota probes for installed CLIs (`claude`, `agy`, `codex`), updates the
/// daemon's in-memory quota cache, notifies WebSocket subscribers if anything changed, and returns
/// the fresh [`PlansOverviewResponse`].
async fn refresh_plans(State(state): State<AppState>) -> ApiResult<Json<PlansOverviewResponse>> {
    let _guard = state.detection_cache.quota_cache().lock_refresh().await;
    let detected = state.detection_cache.get().await;
    let probed = state.provider_detector.probe_quotas(&detected).await;
    if state.detection_cache.quota_cache().merge(probed) {
        state.limit_holds.plans_changed();
    }
    build_plans_overview(&state).await.map(Json)
}

async fn build_plans_overview(state: &AppState) -> ApiResult<PlansOverviewResponse> {
    let now = now_utc_ms();
    // Wait for one-time boot warm-up before reading the live quota cache (never spawns on GET).
    let detected = state.detection_cache.get().await;
    let settings = crate::settings::read_user_settings(&state.data_dir).await?;
    let thresholds = settings.plan_meter.unwrap_or_default();
    let mut latest = BTreeMap::new();
    let (mut hits, mut pools, mut stores_left_out) = (Vec::new(), Vec::new(), 0_u32);
    for (harness, sample, read_at) in state.detection_cache.quota_cache().snapshot() {
        let key = (harness, sample.window_key.clone());
        if latest.get(&key).is_none_or(|(_, at)| *at < read_at) {
            latest.insert(key, (sample, read_at));
        }
    }
    for entry in state.db.list_workspaces().await? {
        let store = match state.workspaces.lookup(&entry.root_path).await {
            Ok(WorkspaceLookup::Open(store)) => store,
            Ok(WorkspaceLookup::Uninitialized(_)) => continue,
            Ok(WorkspaceLookup::Outdated(_) | WorkspaceLookup::Unavailable(_)) | Err(_) => {
                stores_left_out += 1;
                continue;
            }
        };
        let pool = store.db().pool().clone();
        let (windows, found) = match crate::plans_db::read_plans(&pool, now).await {
            Ok(read) => read,
            Err(err) => {
                tracing::warn!(error = %err, "a workspace's plan windows could not be read");
                stores_left_out += 1;
                continue;
            }
        };
        for (harness, sample, read_at) in windows {
            let key = (harness, sample.window_key.clone());
            if latest.get(&key).is_none_or(|(_, at)| *at < read_at) {
                latest.insert(key, (sample, read_at));
            }
        }
        hits.extend(found);
        pools.push(pool);
    }
    hits.sort_by_key(|h| h.hit_at_utc_ms);
    let windows: Vec<PlanWindowState> = (latest.into_iter())
        .map(|((harness_id, key), (sample, read_at))| {
            let exhausted_until = (hits.iter())
                .filter(|h| {
                    h.harness_id == harness_id
                        && h.window_key.as_deref() == Some(key.as_str())
                        && h.hit_at_utc_ms >= read_at
                })
                .map(|h| {
                    let reset = sample.resets_at_utc_ms;
                    limit_holds_until(h.hit_at_utc_ms, h.resets_at_utc_ms, reset, read_at)
                })
                .max();
            PlanWindowState {
                level: window_level(&sample, exhausted_until, now, thresholds),
                stale: is_stale(read_at, now),
                reset_since: has_reset(&sample, now),
                exhausted_until_utc_ms: exhausted_until,
                harness_id,
                sample,
                read_at_utc_ms: read_at,
            }
        })
        .collect();
    let active = state.run_manager.active_clis().await;
    let mut ids: Vec<HarnessId> = (detected
        .iter()
        .filter(|d| d.installed)
        .map(|d| d.harness_id.clone()))
    .chain(windows.iter().map(|w| w.harness_id.clone()))
    .chain(hits.iter().map(|h| h.harness_id.clone()))
    .chain(active.iter().map(|(h, ..)| h.clone()))
    .collect();
    ids.sort();
    ids.dedup();
    // The spans whose tokens are summed: before each hit shown (since the CLI's hit before it)
    // and since each CLI's last hit, in one grouped query per workspace.
    let shown_from = hits.len().saturating_sub(HITS_SHOWN);
    let mut spans: Vec<(HarnessId, i64, Option<i64>)> = Vec::new();
    let mut before_span = Vec::new();
    for (i, hit) in hits.iter().enumerate().skip(shown_from) {
        let earlier = hits.get(..i).unwrap_or_default().iter().rev();
        let previous = earlier
            .filter(|h| h.harness_id == hit.harness_id)
            .map(|h| h.hit_at_utc_ms)
            .next();
        before_span.push(previous.map(|from| {
            spans.push((hit.harness_id.clone(), from, Some(hit.hit_at_utc_ms)));
            spans.len() - 1
        }));
    }
    let last_hits: Vec<Option<(i64, usize)>> = (ids.iter())
        .map(|id| {
            let last = hits
                .iter()
                .rev()
                .find(|h| h.harness_id == *id)?
                .hit_at_utc_ms;
            spans.push((id.clone(), last, None));
            Some((last, spans.len() - 1))
        })
        .collect();
    let mut sums = vec![0_u64; spans.len()];
    for pool in &pools {
        match crate::plans_db::tokens_in_spans(pool, &spans).await {
            Ok(found) => (sums.iter_mut().zip(found)).for_each(|(s, f)| *s = s.saturating_add(f)),
            Err(err) => tracing::warn!(error = %err, "a workspace's tokens could not be summed"),
        }
    }
    let sum_of = |i: usize| sums.get(i).copied().unwrap_or(0);
    let mut clis = Vec::with_capacity(ids.len());
    for (harness_id, last) in ids.into_iter().zip(last_hits) {
        let on: Vec<_> = active.iter().filter(|(h, ..)| *h == harness_id).collect();
        let mut active_sessions: Vec<SessionId> =
            on.iter().filter_map(|(_, s, _)| s.clone()).collect();
        let mut active_agents: Vec<_> = on.iter().map(|(.., a)| a.clone()).collect();
        active_sessions.sort();
        active_sessions.dedup();
        active_agents.sort();
        active_agents.dedup();
        let login = (detected.iter().find(|d| d.harness_id == harness_id))
            .map_or(LoginState::Unknown, |d| d.login);
        // A hit that named no window holds the CLI itself, until a reading of that CLI is newer
        // than it (as a window's hit ends with a newer reading of that window). So does a hit
        // on a window the CLI never printed a reading of: no window could show it.
        let newest_read = (windows.iter())
            .filter(|w| w.harness_id == harness_id)
            .map(|w| w.read_at_utc_ms)
            .max();
        let at_limit_until = (hits.iter())
            .filter(|h| h.harness_id == harness_id)
            .filter(|h| {
                (h.window_key.as_deref()).is_none_or(|key| {
                    !(windows.iter())
                        .any(|w| w.harness_id == harness_id && w.sample.window_key == key)
                })
            })
            .filter(|h| newest_read.is_none_or(|read_at| h.hit_at_utc_ms >= read_at))
            .map(|h| limit_holds_until(h.hit_at_utc_ms, h.resets_at_utc_ms, None, h.hit_at_utc_ms))
            .max()
            .filter(|until| *until > now);
        clis.push(PlanCliFacts {
            harness_id,
            login,
            active_sessions,
            active_agents,
            last_limit_at_utc_ms: last.map(|(at, _)| at),
            tokens_since_last_limit: last.map(|(_, i)| sum_of(i)),
            at_limit_until_utc_ms: at_limit_until,
        });
    }
    let limit_events_total = u32::try_from(hits.len()).unwrap_or(u32::MAX);
    let mut limit_events = hits.split_off(shown_from);
    for (hit, span) in limit_events.iter_mut().zip(before_span) {
        hit.tokens_before = span.map(sum_of);
    }
    Ok(PlansOverviewResponse {
        windows,
        limit_events,
        thresholds,
        clis,
        stores_left_out,
        limit_events_total: Some(limit_events_total),
    })
}

/// Sets the shares at which a window warns and turns critical, checked and written as every
/// settings change is (file first): 0 < warning < critical <= 100.
async fn put_plan_thresholds(
    State(state): State<AppState>,
    Json(thresholds): Json<PlanMeterThresholds>,
) -> ApiResult<Json<PlanMeterThresholds>> {
    let _writing = state.settings_writes.lock().await;
    let patch = serde_json::json!({ "plan_meter": thresholds });
    let Json(saved) = crate::settings::patch_settings_locked(&state, patch).await?;
    Ok(Json(saved.plan_meter.unwrap_or_default()))
}

async fn get_plan_prices(State(state): State<AppState>) -> ApiResult<Json<Vec<PlanPriceEntry>>> {
    let settings = crate::settings::read_user_settings(&state.data_dir).await?;
    Ok(Json(settings.plan_prices.unwrap_or_default()))
}

/// Replaces the plan prices, checked and written as every settings change is (file first).
async fn put_plan_prices(
    State(state): State<AppState>,
    Json(prices): Json<Vec<PlanPriceEntry>>,
) -> ApiResult<Json<Vec<PlanPriceEntry>>> {
    let _writing = state.settings_writes.lock().await;
    let patch = serde_json::json!({ "plan_prices": prices });
    let Json(saved) = crate::settings::patch_settings_locked(&state, patch).await?;
    Ok(Json(saved.plan_prices.unwrap_or_default()))
}

/// Sets the user's price of one model; runs that end from now on are priced by it, those that
/// ended keep theirs.
async fn put_model_price(
    State(state): State<AppState>,
    AxumPath((id, model)): AxumPath<(String, String)>,
    Json(price): Json<ModelPrice>,
) -> ApiResult<Json<ModelPrice>> {
    let harness = HarnessId::new(id);
    // One lock over the file's read, change and write and the registry's copy: two saves of one
    // CLI never lose one, and the file and the registry always end with the same price.
    let _writing = crate::definition_history::lock_definition_writes().await;
    let live_models: Vec<String> = state
        .harness_registry
        .descriptor(&harness)
        .map_or_else(Vec::new, |d| d.models.into_iter().map(|m| m.id).collect());
    let written = crate::definitions::write_model_price_with_known(
        &state.data_dir,
        &harness,
        &model,
        price,
        &live_models,
    );
    let saved = written.await.map_err(|m| refused("price_per_mtok", m))?;
    // The harness list, the estimates and the editor read the saved price from now on.
    state
        .harness_registry
        .set_model_price(&harness, &model, saved);
    Ok(Json(saved))
}

/// Sets the session's own billed cost limit; a session paused at its limit goes on when the
/// person resumes it.
async fn put_session_cost_limit(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(limit): Json<SessionCostLimit>,
) -> ApiResult<Json<SessionCostLimit>> {
    if !(limit.max_billed_usd.is_finite() && limit.max_billed_usd > 0.0) {
        return Err(refused(
            "max_billed_usd",
            "A cost limit is more than 0.".to_owned(),
        ));
    }
    let sid = SessionId::new(id);
    let (store, _) = crate::sessions_routes::find_session_store_for_write(&state, &sid).await?;
    let pool = store.db().pool();
    // A limit at or below what is billed would not lift the pause: say so here, not at Resume.
    let view = crate::pricing_db::cost_limit_view(pool, Some(&state.data_dir), &sid).await?;
    if limit.max_billed_usd <= view.billed_usd {
        return Err(refused(
            "max_billed_usd",
            format!(
                "This session has billed ${:.2}: a new limit is more than that.",
                view.billed_usd
            ),
        ));
    }
    crate::pricing_db::set_session_cost_limit(pool, &sid, limit.max_billed_usd)
        .await
        .map_err(|e| Spec002ApiError::internal(e.to_string()))?;
    Ok(Json(limit))
}

/// The limit a session's billed runs are held to and what they cost so far. Reads only.
async fn get_session_cost_limit(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<Json<SessionCostLimitView>> {
    let sid = SessionId::new(id);
    let data_dir = state.data_dir.clone();
    let found = (state.workspaces)
        .search(&state.db, false, |entry, store| {
            let (sid, data_dir) = (sid.clone(), data_dir.clone());
            async move {
                let project = Some((&entry.id, entry.name.as_str()));
                if store.db().get_session(&sid, project).await?.is_none() {
                    return Ok(None);
                }
                let pool = store.db().pool();
                let view = crate::pricing_db::cost_limit_view(pool, Some(&data_dir), &sid).await?;
                Ok(Some(view))
            }
        })
        .await?;
    Ok(Json(
        found.into_write_result(format!("Session '{sid}' not found"))?,
    ))
}

#[derive(Debug, Deserialize)]
struct WorthQuery {
    from_utc_ms: i64,
    to_utc_ms: i64,
}

/// What each CLI with a plan price was worth over `[from, to)`, summed over the known
/// workspaces, or why it is not shown (only whole past months, checked before any store is
/// read). Reads only.
async fn get_plan_worth(
    State(state): State<AppState>,
    Query(q): Query<WorthQuery>,
) -> ApiResult<Json<PlanWorthResponse>> {
    let prices = (crate::settings::read_user_settings(&state.data_dir).await?)
        .plan_prices
        .unwrap_or_default();
    let mut clis: Vec<&HarnessId> = prices.iter().map(|p| &p.harness_id).collect();
    clis.sort();
    clis.dedup();
    let period = (q.from_utc_ms, q.to_utc_ms);
    let now = now_utc_ms();
    if let Err(why) = plan_worth_months(period, now) {
        let rows = clis.into_iter().map(|h| PlanWorthRow {
            harness_id: h.clone(),
            summary: None,
            omitted: Some(why),
        });
        return Ok(Json(PlanWorthResponse {
            rows: rows.collect(),
            workspaces_left_out: 0,
        }));
    }
    let filter = UsageFilter {
        since_utc_ms: Some(q.from_utc_ms),
        until_utc_ms: Some(q.to_utc_ms),
        ..UsageFilter::default()
    };
    let mut money: BTreeMap<String, MoneyBreakdown> = BTreeMap::new();
    let mut workspaces_left_out = 0_u32;
    for entry in state.db.list_workspaces().await? {
        let store = match state.workspaces.lookup(&entry.root_path).await? {
            WorkspaceLookup::Open(store) => store,
            WorkspaceLookup::Outdated(_)
            | WorkspaceLookup::Unavailable(_)
            | WorkspaceLookup::Uninitialized(_) => {
                workspaces_left_out = workspaces_left_out.saturating_add(1);
                continue;
            }
        };
        let pool = store.db().pool();
        let found = usage_db::groups(pool, &filter, UsageGroupBy::Harness, None, true).await;
        for row in found.map_err(DaemonError::from)?.kept {
            add_money(
                money.entry(row.key.unwrap_or_default()).or_default(),
                &row.money,
            );
        }
    }
    let rows = clis.into_iter().map(|h| {
        let spent = money.get(h.as_str()).cloned().unwrap_or_default();
        let worth = compute_plan_worth(h, &prices, &spent, period, now, false);
        PlanWorthRow {
            harness_id: h.clone(),
            omitted: worth.as_ref().err().copied(),
            summary: worth.ok(),
        }
    });
    Ok(Json(PlanWorthResponse {
        rows: rows.collect(),
        workspaces_left_out,
    }))
}
