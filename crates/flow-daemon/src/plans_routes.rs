#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! What the user pays and may spend (EPC-013 FTR-PRICING): plan prices (app settings, written
//! through the settings path), a model's price in the user's harness file, and the billed cost
//! limit a person sets for one session (its workspace store).

use std::collections::BTreeMap;

use axum::{
    Json, Router,
    extract::{Path as AxumPath, Query, State},
    routing::{get, put},
};
use flow_contracts::{
    FieldValidationError, HarnessId, ModelPrice, MoneyBreakdown, PlanPriceEntry, PlanWorthResponse,
    PlanWorthRow, SessionCostLimit, SessionCostLimitView, SessionId, UsageGroupBy, now_utc_ms,
};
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
    let written = crate::definitions::write_model_price(&state.data_dir, &harness, &model, price);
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
