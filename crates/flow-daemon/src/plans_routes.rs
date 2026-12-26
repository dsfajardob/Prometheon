#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! What the user pays and may spend (EPC-013 FTR-PRICING): plan prices (app settings, written
//! through the settings path), a model's price in the user's harness file, and the billed cost
//! limit a person sets for one session (its workspace store).

use axum::{
    Json, Router,
    extract::{Path as AxumPath, State},
    routing::{get, put},
};
use flow_contracts::{
    FieldValidationError, HarnessId, ModelPrice, PlanPriceEntry, SessionCostLimit, SessionId,
};

use crate::{error::Spec002ApiError, routes::AppState};

type ApiResult<T> = Result<T, Spec002ApiError>;

pub fn plans_router() -> Router<AppState> {
    Router::new()
        .route("/plans/prices", get(get_plan_prices).put(put_plan_prices))
        .route("/harnesses/{id}/models/{model}/price", put(put_model_price))
        .route("/sessions/{id}/cost-limit", put(put_session_cost_limit))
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
    written
        .await
        .map(Json)
        .map_err(|m| refused("price_per_mtok", m))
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
    crate::pricing_db::set_session_cost_limit(pool, &sid, limit.max_billed_usd)
        .await
        .map_err(|e| Spec002ApiError::internal(e.to_string()))?;
    Ok(Json(limit))
}
