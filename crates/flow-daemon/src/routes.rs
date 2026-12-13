use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use axum::{
    Json, Router,
    body::Body,
    extract::{
        Path as AxumPath, Request, State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use flow_contracts::{
    AssetStore, Blake3Hash, CancelRunResponse, CliProviderDetector, FlowGraph, FlowId, FlowSummary,
    RunDetailsResponse, RunEvent, RunId, StartRunResponse,
};
use flow_engine::validate_flow;
use flow_git_cas::validate_blake3_hash;
use futures_util::{SinkExt, StreamExt};
use serde::Serialize;
use tokio::sync::broadcast::error::RecvError;
use tower::ServiceExt;
use tower_http::{
    cors::CorsLayer,
    services::{ServeDir, ServeFile},
    trace::TraceLayer,
};

use crate::{
    agent_configs::harness_templates_router,
    db::{DaemonDb, PersistingAssetStore},
    error::DaemonError,
    flow_configs::{delete_flow_handler, flow_configs_router, sync_flow_config_file_on_disk},
    fs_browse::fs_browse_router,
    projects_routes::spec002_router,
    run_manager::{RunManager, RunSubscription, is_terminal_run_event},
    sessions_routes::sessions_router,
};

const IMMUTABLE_CACHE_CONTROL: &str = "public, max-age=31536000, immutable";

/// Shared Axum application state injected into every HTTP and WebSocket handler.
#[derive(Clone)]
pub struct AppState {
    pub data_dir: PathBuf,
    pub db: DaemonDb,
    pub asset_store: Arc<PersistingAssetStore>,
    pub run_manager: Arc<RunManager>,
    pub provider_detector: Arc<dyn CliProviderDetector>,
}

#[derive(Serialize)]
struct HealthResponse {
    status: &'static str,
}

/// Builds the complete Axum router for the SPEC-001 & SPEC-002 HTTP/WS API, optional SPA static
/// fallback, permissive local CORS, and HTTP tracing.
pub fn build_router(state: AppState, static_dir: Option<&Path>) -> Router {
    let api_router = Router::new()
        .route("/health", get(health_check))
        .route("/flows", get(list_flows))
        .route(
            "/flows/{id}",
            get(get_flow).put(put_flow).delete(delete_flow_handler),
        )
        .route("/flows/{id}/runs", post(start_flow_run))
        .route("/runs/{id}", get(get_run_details))
        .route("/runs/{id}/cancel", post(cancel_run))
        .route("/runs/{id}/ws", get(ws_run_events))
        .route("/runs/{id}/events", get(ws_run_events))
        .route("/assets/{hash}", get(get_asset))
        .merge(spec002_router())
        .merge(harness_templates_router())
        .merge(flow_configs_router())
        .merge(fs_browse_router())
        .merge(sessions_router())
        .fallback(api_not_found)
        .with_state(state);

    let mut router = Router::new().nest("/api", api_router);

    if let Some(dir) = static_dir
        && dir.exists()
    {
        let index_html = dir.join("index.html");
        let spa_service = ServeDir::new(dir).fallback(ServeFile::new(index_html));
        router = router.fallback_service(spa_service);
    }

    router
        .layer(CorsLayer::permissive())
        .layer(TraceLayer::new_for_http())
}

async fn api_not_found() -> DaemonError {
    DaemonError::NotFound("API endpoint not found".to_owned())
}

async fn health_check() -> Json<HealthResponse> {
    Json(HealthResponse { status: "ok" })
}

async fn list_flows(State(state): State<AppState>) -> Result<Json<Vec<FlowSummary>>, DaemonError> {
    let summaries = state.db.list_flows().await?;
    Ok(Json(summaries))
}

async fn get_flow(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<FlowGraph>, DaemonError> {
    let flow_id = FlowId::new(id);
    match state.db.get_flow(&flow_id).await? {
        Some(graph) => Ok(Json(graph)),
        None => Err(DaemonError::NotFound(format!("flow '{flow_id}' not found"))),
    }
}

async fn put_flow(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(mut graph): Json<FlowGraph>,
) -> Result<Json<FlowGraph>, DaemonError> {
    if id.trim().is_empty() {
        return Err(DaemonError::BadRequest(
            "flow id path parameter must not be empty".to_owned(),
        ));
    }

    let path_flow_id = FlowId::new(id);
    if graph.id != path_flow_id {
        tracing::debug!(
            path_id = %path_flow_id,
            body_id = %graph.id,
            "normalizing FlowGraph.id to match PUT path parameter"
        );
        graph.id = path_flow_id;
    }

    if let Err(errors) = validate_flow(&graph) {
        return Err(DaemonError::Validation(errors));
    }

    state.db.upsert_flow(&graph).await?;
    let _ = sync_flow_config_file_on_disk(&state.data_dir, &graph).await?;
    Ok(Json(graph))
}

async fn start_flow_run(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<(StatusCode, Json<StartRunResponse>), DaemonError> {
    let flow_id = FlowId::new(id);
    let Some(flow) = state.db.get_flow(&flow_id).await? else {
        return Err(DaemonError::NotFound(format!("flow '{flow_id}' not found")));
    };

    let response = state.run_manager.start_run(flow).await?;
    Ok((StatusCode::ACCEPTED, Json(response)))
}

async fn get_run_details(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<RunDetailsResponse>, DaemonError> {
    let run_id = RunId::new(id);
    match state.db.get_run_details(&run_id).await? {
        Some(details) => Ok(Json(details)),
        None => Err(DaemonError::NotFound(format!("run '{run_id}' not found"))),
    }
}

async fn cancel_run(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<CancelRunResponse>, DaemonError> {
    let run_id = RunId::new(id);
    let response = state.run_manager.cancel_run(&run_id).await?;
    Ok(Json(response))
}

async fn ws_run_events(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    ws: WebSocketUpgrade,
) -> Result<Response, DaemonError> {
    let run_id = RunId::new(id);
    let Some(subscription) = state.run_manager.subscribe_run(&run_id).await? else {
        return Err(DaemonError::NotFound(format!("run '{run_id}' not found")));
    };

    Ok(ws.on_upgrade(move |socket| stream_run_events(socket, run_id, subscription)))
}

async fn stream_run_events(socket: WebSocket, run_id: RunId, subscription: RunSubscription) {
    let (mut ws_tx, mut ws_rx) = socket.split();

    match subscription {
        RunSubscription::Historical(events) => {
            for event in events {
                if !send_event_frame(&mut ws_tx, &run_id, &event).await {
                    return;
                }
            }
            let _ = ws_tx.send(Message::Close(None)).await;
        }
        RunSubscription::Live {
            mut broadcast_rx,
            history,
        } => {
            let mut last_sent_seq: u64 = 0;

            let initial_replay = { history.read().await.clone() };
            for item in initial_replay {
                last_sent_seq = item.seq;
                if !send_event_frame(&mut ws_tx, &run_id, &item.event).await {
                    return;
                }
                if is_terminal_run_event(&item.event) {
                    let _ = ws_tx.send(Message::Close(None)).await;
                    return;
                }
            }

            loop {
                tokio::select! {
                    biased;
                    incoming = ws_rx.next() => {
                        match incoming {
                            Some(Ok(Message::Close(_))) | None => break,
                            Some(Ok(Message::Text(_) | Message::Binary(_) | Message::Ping(_) | Message::Pong(_))) => {}
                            Some(Err(err)) => {
                                tracing::debug!(%run_id, error = %err, "websocket client read error");
                                break;
                            }
                        }
                    }
                    recv_res = broadcast_rx.recv() => {
                        match recv_res {
                            Ok(item) => {
                                if item.seq <= last_sent_seq {
                                    continue;
                                }
                                last_sent_seq = item.seq;
                                if !send_event_frame(&mut ws_tx, &run_id, &item.event).await {
                                    break;
                                }
                                if is_terminal_run_event(&item.event) {
                                    let _ = ws_tx.send(Message::Close(None)).await;
                                    break;
                                }
                            }
                            Err(RecvError::Lagged(skipped)) => {
                                tracing::warn!(
                                    %run_id,
                                    skipped,
                                    "websocket subscriber lagged; catching up from replay history"
                                );
                                let catchup: Vec<_> = {
                                    history
                                        .read()
                                        .await
                                        .iter()
                                        .filter(|item| item.seq > last_sent_seq)
                                        .cloned()
                                        .collect()
                                };
                                let mut hit_terminal = false;
                                for item in catchup {
                                    last_sent_seq = item.seq;
                                    if !send_event_frame(&mut ws_tx, &run_id, &item.event).await {
                                        return;
                                    }
                                    if is_terminal_run_event(&item.event) {
                                        hit_terminal = true;
                                        break;
                                    }
                                }
                                if hit_terminal {
                                    let _ = ws_tx.send(Message::Close(None)).await;
                                    break;
                                }
                            }
                            Err(RecvError::Closed) => {
                                let _ = ws_tx.send(Message::Close(None)).await;
                                break;
                            }
                        }
                    }
                }
            }
        }
    }
}

async fn send_event_frame<S>(ws_tx: &mut S, run_id: &RunId, event: &RunEvent) -> bool
where
    S: SinkExt<Message, Error = axum::Error> + Unpin,
{
    match serde_json::to_string(event) {
        Ok(json) => ws_tx.send(Message::Text(json.into())).await.is_ok(),
        Err(err) => {
            tracing::error!(%run_id, error = %err, "failed to serialize RunEvent for websocket");
            false
        }
    }
}

async fn get_asset(
    State(state): State<AppState>,
    AxumPath(hash): AxumPath<String>,
    req: Request<Body>,
) -> Result<Response, DaemonError> {
    let blake3_hash = Blake3Hash::new(hash);
    validate_blake3_hash(&blake3_hash)?;

    let blob_path = state.asset_store.blob_path(&blake3_hash)?;
    let metadata = state.db.get_asset_metadata(&blake3_hash).await?;

    let serve_result = ServeFile::new(&blob_path).oneshot(req).await;
    let serve_response = match serve_result {
        Ok(res) => res,
        Err(infallible) => match infallible {},
    };

    let mut response = serve_response.map(Body::new).into_response();
    let status = response.status();
    if status == StatusCode::OK
        || status == StatusCode::PARTIAL_CONTENT
        || status == StatusCode::NOT_MODIFIED
    {
        response.headers_mut().insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static(IMMUTABLE_CACHE_CONTROL),
        );

        if let Some(asset_meta) = metadata
            && let Ok(content_type) = HeaderValue::from_str(&asset_meta.mime)
        {
            response
                .headers_mut()
                .insert(header::CONTENT_TYPE, content_type);
        }
    }

    Ok(response)
}
