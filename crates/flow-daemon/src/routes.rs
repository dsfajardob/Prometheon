use std::{
    collections::BTreeMap,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use axum::{
    Json, Router,
    body::{Body, Bytes},
    extract::{
        Path as AxumPath, Query, Request, State,
        ws::{CloseFrame, Message, Utf8Bytes, WebSocket, WebSocketUpgrade, close_code},
    },
    http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header, uri::Authority},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use flow_contracts::{
    ApiErrorResponse, Blake3Hash, CancelRunResponse, CliProviderDetector, EventFilter, EventStore,
    FieldValidationError, FlowGraph, FlowId, FlowOverviewResponse, FlowSummary, HarnessAdapter,
    HarnessDetection, HarnessRegistry, RunDetailsResponse, RunId, StartRunRequest, StoredEvent,
    ValidateFlowRequest, ValidateFlowResponse,
};
use flow_git_cas::validate_blake3_hash;
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use tokio::sync::{broadcast::error::RecvError, watch};
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;
use tower_http::{
    cors::{AllowOrigin, CorsLayer},
    services::{ServeDir, ServeFile},
    trace::TraceLayer,
};

use crate::{
    agent_configs::harness_templates_router,
    avatar::avatar_router,
    builder_mcp::{BuilderTokenStore, builder_mcp_router},
    builder_routes::builder_router,
    builder_runner::BuilderStreamHub,
    code_routes::code_routes_router,
    custom_agents_routes::custom_agents_router,
    db::DaemonDb,
    definition_history::{
        check_if_match_response, current_revision, etag_header, flow_history_dir, history_router,
        lock_definition_writes, map_path_err,
    },
    error::{DaemonError, Spec002ApiError},
    event_store::{WorkspaceEventStore, event_matches_filter},
    flow_configs::{
        delete_flow_handler, flow_config_path, flow_configs_router, parse_create_flow_payload,
        persist_flow_file_first, validate_flow_for_write, validate_flow_graph_with_state,
    },
    fs_browse::fs_browse_router,
    lock::DirectoryLock,
    projects_routes::spec002_router,
    run_manager::{
        RunLaunch, RunManager, RunSubscription, StartRunError, is_terminal_stored_run_event,
    },
    sessions_routes::sessions_router,
    settings::settings_router,
    settings_routes::local_models_router,
    trial_runs::trial_router,
    workspace_stores::{WorkspaceLookup, WorkspaceStores},
};

const IMMUTABLE_CACHE_CONTROL: &str = "public, max-age=31536000, immutable";
const SEC_FETCH_SITE: header::HeaderName = header::HeaderName::from_static("sec-fetch-site");

/// Built-in Tauri v2 desktop WebView origins for the current platform:
/// `http(s)://tauri.localhost` on Windows WebView2 and `tauri://localhost` elsewhere.
#[cfg(windows)]
pub const TAURI_APP_ORIGINS: &[&str] = &["http://tauri.localhost", "https://tauri.localhost"];

/// Built-in Tauri v2 desktop WebView origins for the current platform:
/// `http(s)://tauri.localhost` on Windows WebView2 and `tauri://localhost` elsewhere.
#[cfg(not(windows))]
pub const TAURI_APP_ORIGINS: &[&str] = &["tauri://localhost"];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum OriginScheme {
    Http,
    Https,
    Tauri,
}

impl OriginScheme {
    fn parse(raw: &str) -> Option<Self> {
        if raw.eq_ignore_ascii_case("http") {
            Some(Self::Http)
        } else if raw.eq_ignore_ascii_case("https") {
            Some(Self::Https)
        } else if raw.eq_ignore_ascii_case("tauri") {
            Some(Self::Tauri)
        } else {
            None
        }
    }

    const fn default_port(self) -> Option<u16> {
        match self {
            Self::Http => Some(80),
            Self::Https => Some(443),
            Self::Tauri => None,
        }
    }
}

/// Strictly validated, canonicalized browser `Origin` (`scheme://host[:port]`).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct NormalizedOrigin {
    scheme: OriginScheme,
    host: String,
    port: Option<u16>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct HostAuthority {
    host: String,
    port: u16,
}

fn parse_authority(auth: &Authority, default_port: u16) -> Option<HostAuthority> {
    let raw = auth.as_str();
    if raw.contains('@') {
        return None;
    }

    let raw_host = auth.host();
    if raw_host.is_empty() || raw_host.contains('*') {
        return None;
    }

    let suffix = &raw[raw_host.len()..];
    let port = if suffix.is_empty() {
        default_port
    } else if suffix.starts_with(':') {
        auth.port_u16().filter(|&p| p > 0)?
    } else {
        return None;
    };

    let host = if let Some(inner) = raw_host.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        format!("[{}]", inner.parse::<Ipv6Addr>().ok()?)
    } else {
        raw_host.to_ascii_lowercase()
    };

    Some(HostAuthority { host, port })
}

fn parse_host_header(raw: &str) -> Option<HostAuthority> {
    let auth: Authority = raw.parse().ok()?;
    parse_authority(&auth, 80)
}

impl NormalizedOrigin {
    /// Parses a raw HTTP `Origin` header value strictly (no path, query, fragment, userinfo,
    /// port 0, `"null"`, or `"*"`).
    #[must_use]
    pub fn parse_header(raw: &str) -> Option<Self> {
        if raw.ends_with('/') {
            return None;
        }
        let uri: Uri = raw.parse().ok()?;
        if uri.path() != "/" || uri.query().is_some() {
            return None;
        }
        let scheme = OriginScheme::parse(uri.scheme_str()?)?;
        let auth = uri.authority()?;

        match scheme {
            OriginScheme::Tauri => {
                if auth.as_str().contains('@') || auth.as_str().contains(':') {
                    return None;
                }
                let host = auth.host();
                if host.is_empty() || host.contains('*') {
                    return None;
                }
                Some(Self {
                    scheme,
                    host: host.to_ascii_lowercase(),
                    port: None,
                })
            }
            OriginScheme::Http | OriginScheme::Https => {
                let parsed = parse_authority(auth, scheme.default_port()?)?;
                Some(Self {
                    scheme,
                    host: parsed.host,
                    port: Some(parsed.port),
                })
            }
        }
    }

    /// Parses a configured allowed origin string (trimming surrounding whitespace and trailing
    /// slashes, while still rejecting paths, wildcards, and opaque origins).
    #[must_use]
    pub fn parse_configured(raw: &str) -> Option<Self> {
        Self::parse_header(raw.trim().trim_end_matches('/'))
    }
}

fn is_loopback_host(host: &str) -> bool {
    if host == "localhost" {
        return true;
    }
    if let Ok(v4) = host.parse::<Ipv4Addr>() {
        return v4.is_loopback();
    }
    host.strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .and_then(|s| s.parse::<Ipv6Addr>().ok())
        .is_some_and(|v6| v6.is_loopback())
}

fn host_matches_bound_addr(host: &str, bound_addr: SocketAddr) -> bool {
    let bound_ip = bound_addr.ip();
    if bound_ip.is_loopback() || bound_ip.is_unspecified() {
        return is_loopback_host(host);
    }
    match bound_ip {
        IpAddr::V4(v4) => host.parse::<Ipv4Addr>().ok() == Some(v4),
        IpAddr::V6(v6) => {
            host.strip_prefix('[')
                .and_then(|inner| inner.strip_suffix(']'))
                .and_then(|inner| inner.parse::<Ipv6Addr>().ok())
                == Some(v6)
        }
    }
}

/// Immutable Host/Origin-boundary policy enforced on every HTTP and WebSocket request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OriginPolicy {
    bound_addr: SocketAddr,
    allowed_origins: Vec<NormalizedOrigin>,
}

impl OriginPolicy {
    /// Builds a policy for a daemon listening on `bound_addr` plus any explicitly configured
    /// allowed origins (e.g., platform Tauri origins or a configured dev server). Malformed or
    /// wildcard entries in `configured_origins` are ignored with a warning.
    #[must_use]
    pub fn new(bound_addr: SocketAddr, configured_origins: &[String]) -> Self {
        let mut allowed_origins = Vec::new();
        for raw in configured_origins {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                continue;
            }
            match NormalizedOrigin::parse_configured(trimmed) {
                Some(parsed) => {
                    if !allowed_origins.contains(&parsed) {
                        allowed_origins.push(parsed);
                    }
                }
                None => {
                    tracing::warn!(
                        configured_origin = %trimmed,
                        "ignoring invalid or wildcard entry in allowed_origins"
                    );
                }
            }
        }
        Self {
            bound_addr,
            allowed_origins,
        }
    }

    /// Returns the parsed, deduplicated explicitly allowed origins.
    #[must_use]
    pub fn allowed_origins(&self) -> &[NormalizedOrigin] {
        &self.allowed_origins
    }

    fn is_host_allowed(&self, target_host: &HostAuthority) -> bool {
        target_host.port == self.bound_addr.port()
            && host_matches_bound_addr(&target_host.host, self.bound_addr)
    }

    fn is_origin_allowed(&self, origin: &NormalizedOrigin, target_host: &HostAuthority) -> bool {
        self.allowed_origins.contains(origin)
            || (origin.scheme == OriginScheme::Http
                && origin.host == target_host.host
                && origin.port == Some(target_host.port))
    }
}

/// Pure result of evaluating a request against an [`OriginPolicy`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OriginDecision {
    Allow,
    Reject(&'static str),
}

fn is_websocket_upgrade(headers: &HeaderMap) -> bool {
    if headers.contains_key(header::SEC_WEBSOCKET_KEY)
        || headers.contains_key(header::SEC_WEBSOCKET_VERSION)
    {
        return true;
    }

    headers.get_all(header::UPGRADE).iter().any(|value| {
        value.to_str().is_ok_and(|raw| {
            raw.split(',')
                .any(|token| token.trim().eq_ignore_ascii_case("websocket"))
        })
    })
}

fn single_header<'a>(
    headers: &'a HeaderMap,
    name: &header::HeaderName,
) -> Result<Option<&'a str>, &'static str> {
    let mut values = headers.get_all(name).iter();
    let Some(first) = values.next() else {
        return Ok(None);
    };
    if values.next().is_some() {
        return Err("Duplicate security header is not permitted");
    }
    first
        .to_str()
        .map(Some)
        .map_err(|_| "Request header is not valid UTF-8")
}

fn is_immutable_asset_path(path: &str) -> bool {
    path.strip_prefix("/api/assets/")
        .is_some_and(|hash| validate_blake3_hash(&Blake3Hash::new(hash)).is_ok())
}

/// Pure decision function enforcing the local Host, Origin, and `Sec-Fetch-Site` boundary across
/// HTTP and WebSocket requests.
#[must_use]
pub fn evaluate_origin_request(
    method: &Method,
    path: &str,
    host: Option<&str>,
    origin: Option<&str>,
    sec_fetch_site: Option<&str>,
    is_websocket: bool,
    policy: &OriginPolicy,
) -> OriginDecision {
    let Some(host_auth) = host.and_then(parse_host_header) else {
        return OriginDecision::Reject("Host header is missing or malformed");
    };
    if !policy.is_host_allowed(&host_auth) {
        return OriginDecision::Reject("Host header does not match this local daemon");
    }

    let Some(raw_origin) = origin else {
        if is_websocket {
            return OriginDecision::Reject("WebSocket upgrades require an allowed Origin header");
        }
        if *method != Method::GET
            && *method != Method::HEAD
            && !(*method == Method::POST
                && (path == "/api/builder/mcp" || path == crate::mcp_routes::MCP_PATH))
        {
            return OriginDecision::Reject(
                "State-changing requests require an allowed Origin header",
            );
        }
        if !is_immutable_asset_path(path)
            && let Some(site) = sec_fetch_site
            && !site.trim().eq_ignore_ascii_case("same-origin")
            && !site.trim().eq_ignore_ascii_case("none")
        {
            return OriginDecision::Reject("Cross-site requests without Origin are not allowed");
        }
        return OriginDecision::Allow;
    };

    let Some(parsed_origin) = NormalizedOrigin::parse_header(raw_origin) else {
        return OriginDecision::Reject("Origin header is malformed or opaque");
    };
    if !policy.is_origin_allowed(&parsed_origin, &host_auth) {
        return OriginDecision::Reject("Origin is not allowed for this local daemon");
    }
    OriginDecision::Allow
}

fn evaluate_request_headers(
    method: &Method,
    uri: &Uri,
    headers: &HeaderMap,
    policy: &OriginPolicy,
) -> OriginDecision {
    let host = match single_header(headers, &header::HOST) {
        Ok(Some(value)) => Some(value),
        Ok(None) => uri.authority().map(Authority::as_str),
        Err(reason) => return OriginDecision::Reject(reason),
    };
    let origin = match single_header(headers, &header::ORIGIN) {
        Ok(value) => value,
        Err(reason) => return OriginDecision::Reject(reason),
    };
    let sec_fetch_site = match single_header(headers, &SEC_FETCH_SITE) {
        Ok(value) => value,
        Err(reason) => return OriginDecision::Reject(reason),
    };

    evaluate_origin_request(
        method,
        uri.path(),
        host,
        origin,
        sec_fetch_site,
        is_websocket_upgrade(headers),
        policy,
    )
}

async fn enforce_origin_boundary(
    State(policy): State<OriginPolicy>,
    req: Request<Body>,
    next: Next,
) -> Response {
    match evaluate_request_headers(req.method(), req.uri(), req.headers(), &policy) {
        OriginDecision::Allow => next.run(req).await,
        OriginDecision::Reject(reason) => {
            tracing::warn!(
                method = %req.method(),
                path = %req.uri().path(),
                reason,
                "refused request failing local origin boundary"
            );
            let body = ApiErrorResponse {
                code: "ORIGIN_FORBIDDEN".to_owned(),
                message: reason.to_owned(),
                validation_errors: Vec::new(),
                fields: None,
            };
            (StatusCode::FORBIDDEN, Json(body)).into_response()
        }
    }
}

/// Ensures the warm-up cache slot is always populated (with an empty list on panic or cancellation)
/// so callers waiting in [`HarnessDetectionCache::get`] always wake.
struct WarmupSlotGuard(Arc<watch::Sender<Option<Vec<HarnessDetection>>>>);

impl WarmupSlotGuard {
    fn fill_if_empty(&self, detected: Vec<HarnessDetection>) {
        self.0.send_if_modified(|slot| {
            if slot.is_none() {
                *slot = Some(detected);
                true
            } else {
                false
            }
        });
    }
}

impl Drop for WarmupSlotGuard {
    fn drop(&mut self) {
        self.fill_if_empty(Vec::new());
    }
}

/// Single daemon-owned cache of detected CLI harnesses so GET endpoints never spawn probes.
#[derive(Clone)]
pub struct HarnessDetectionCache {
    detections: Arc<watch::Sender<Option<Vec<HarnessDetection>>>>,
}

impl HarnessDetectionCache {
    /// Spawns a one-time daemon-boot probe on `detector` (cancelled via `shutdown`) so initial GET
    /// requests see detected harnesses without ever spawning probes themselves.
    #[must_use]
    pub fn spawn_warmup(
        detector: Arc<dyn CliProviderDetector>,
        shutdown: CancellationToken,
    ) -> Self {
        let (tx, _) = watch::channel(None);
        let cache = Self {
            detections: Arc::new(tx),
        };
        let guard = WarmupSlotGuard(Arc::clone(&cache.detections));
        tokio::spawn(async move {
            let detected = tokio::select! {
                () = shutdown.cancelled() => return,
                found = detector.detect() => found,
            };
            guard.fill_if_empty(detected);
        });
        cache
    }

    /// Returns the last cached detection list, waiting only while the boot warm-up is in flight.
    pub async fn get(&self) -> Vec<HarnessDetection> {
        let mut rx = self.detections.subscribe();
        let _ = rx.wait_for(Option::is_some).await;
        rx.borrow().clone().unwrap_or_default()
    }

    /// Replaces the cached detection list after an explicit `POST /api/harnesses/refresh`.
    pub fn set(&self, detections: Vec<HarnessDetection>) {
        self.detections.send_replace(Some(detections));
    }
}

async fn reject_builder_tokens_outside_mcp(req: Request<Body>, next: Next) -> Response {
    let path = req.uri().path();
    let run_ticket_allowed =
        path == crate::mcp_routes::MCP_PATH && !req.headers().contains_key("x-builder-token");
    if path != "/api/builder/mcp"
        && !run_ticket_allowed
        && (req.headers().contains_key("x-builder-token")
            || req.headers().contains_key(header::AUTHORIZATION))
    {
        let body = ApiErrorResponse {
            code: "BUILDER_TOKEN_SCOPE_FORBIDDEN".to_owned(),
            message: "Builder tickets are only valid on POST /api/builder/mcp".to_owned(),
            validation_errors: Vec::new(),
            fields: None,
        };
        return (StatusCode::FORBIDDEN, Json(body)).into_response();
    }
    next.run(req).await
}

/// Shared Axum application state injected into every HTTP and WebSocket handler.
#[derive(Clone)]
pub struct AppState {
    pub data_dir: PathBuf,
    pub listen_addr: SocketAddr,
    pub db: DaemonDb,
    pub workspaces: Arc<WorkspaceStores>,
    pub dir_lock: Arc<DirectoryLock>,
    pub run_manager: Arc<RunManager>,
    pub harness_adapter: Arc<dyn HarnessAdapter>,
    pub harness_registry: Arc<dyn HarnessRegistry>,
    pub provider_detector: Arc<dyn CliProviderDetector>,
    pub detection_cache: HarnessDetectionCache,
    pub builder_tokens: BuilderTokenStore,
    pub builder_streams: BuilderStreamHub,
    /// In-memory run tickets and the agent tool dispatcher behind `POST /mcp`.
    pub tool_service: crate::tool_service::AgentToolService,
}

#[derive(Serialize)]
struct HealthResponse {
    status: &'static str,
}

/// Builds the complete Axum router with an explicit [`OriginPolicy`] covering every HTTP route,
/// WebSocket upgrade, and optional SPA static fallback.
pub fn build_router(
    state: AppState,
    static_dir: Option<&Path>,
    origin_policy: OriginPolicy,
) -> Router {
    let api_router = Router::new()
        .route("/health", get(health_check))
        .route("/flows", get(list_flows).post(create_flow))
        .route(
            "/flows/{id}",
            get(get_flow).put(put_flow).delete(delete_flow_handler),
        )
        .route("/flows/{id}/overview", get(get_flow_overview))
        .route("/flows/{id}/validate", post(validate_flow_handler))
        .route("/flows/{id}/runs", post(start_flow_run))
        .route("/runs/{id}", get(get_run_details))
        .route("/runs/{id}/cancel", post(cancel_run))
        .route("/runs/{id}/invocations", get(list_run_invocations))
        .route("/invocations/{id}", get(get_invocation))
        .route("/runs/{id}/ws", get(ws_run_events))
        .route("/runs/{id}/events", get(ws_run_events))
        .route("/assets/{hash}", get(get_asset))
        .merge(spec002_router())
        .merge(harness_templates_router())
        .merge(flow_configs_router())
        .merge(code_routes_router())
        .merge(fs_browse_router())
        .merge(sessions_router())
        .merge(settings_router())
        .merge(local_models_router())
        .merge(crate::catalog_routes::catalog_router())
        .merge(avatar_router())
        .merge(trial_router())
        .merge(custom_agents_router())
        .merge(history_router())
        .merge(crate::agent_cards_routes::agent_cards_router())
        .merge(crate::overrides_routes::overrides_router())
        .merge(crate::library_routes::library_router())
        .merge(builder_mcp_router())
        .merge(builder_router())
        .merge(crate::artifacts_routes::artifacts_router())
        .merge(crate::mcp_routes::tool_calls_router())
        .fallback(api_not_found)
        .with_state(state.clone());

    let mut router = Router::new()
        .nest("/api", api_router)
        .merge(crate::mcp_routes::mcp_router().with_state(state));

    if let Some(dir) = static_dir
        && dir.exists()
    {
        let index_html = dir.join("index.html");
        let spa_service = ServeDir::new(dir).fallback(ServeFile::new(index_html));
        router = router.fallback_service(spa_service);
    }

    let cors = CorsLayer::new()
        .allow_origin(AllowOrigin::mirror_request())
        .allow_methods([
            Method::GET,
            Method::HEAD,
            Method::POST,
            Method::PUT,
            Method::PATCH,
            Method::DELETE,
            Method::OPTIONS,
        ])
        .allow_headers([
            header::CONTENT_TYPE,
            header::ACCEPT,
            header::RANGE,
            header::IF_NONE_MATCH,
            header::IF_MODIFIED_SINCE,
        ])
        .expose_headers([
            header::CONTENT_LENGTH,
            header::CONTENT_RANGE,
            header::ACCEPT_RANGES,
        ])
        .max_age(Duration::from_secs(600));

    router
        .layer(cors)
        .layer(middleware::from_fn(reject_builder_tokens_outside_mcp))
        .layer(middleware::from_fn_with_state(
            origin_policy,
            enforce_origin_boundary,
        ))
        .layer(TraceLayer::new_for_http())
}

async fn api_not_found() -> DaemonError {
    DaemonError::NotFound("API endpoint not found".to_owned())
}

async fn health_check() -> Json<HealthResponse> {
    Json(HealthResponse { status: "ok" })
}

async fn list_flows(State(state): State<AppState>) -> Result<Json<Vec<FlowSummary>>, DaemonError> {
    let mut summaries = state.db.list_flows().await?;
    if summaries.is_empty() {
        return Ok(Json(summaries));
    }

    let mut session_counts: BTreeMap<String, u32> = BTreeMap::new();
    let mut last_runs: BTreeMap<String, u64> = BTreeMap::new();
    for entry in state
        .db
        .list_workspaces()
        .await
        .map_err(|err| DaemonError::Database(err.to_string()))?
    {
        if let WorkspaceLookup::Open(store) = state.workspaces.lookup(&entry.root_path).await? {
            let (ws_sessions, ws_runs) = store.db().collect_flow_usage().await?;
            for (flow_id, count) in ws_sessions {
                let total = session_counts.entry(flow_id).or_insert(0);
                *total = total.saturating_add(count);
            }
            for (flow_id, ts) in ws_runs {
                last_runs
                    .entry(flow_id)
                    .and_modify(|prev| *prev = (*prev).max(ts))
                    .or_insert(ts);
            }
        }
    }

    for summary in &mut summaries {
        let rev = flow_history_dir(&state.data_dir, &summary.id)
            .ok()
            .map(|dir| current_revision(&dir))
            .unwrap_or(0);
        summary.current_version_id = if rev > 0 {
            Some(format!("v{rev}"))
        } else if flow_config_path(&state.data_dir, &summary.id).is_file() {
            Some("v1".to_owned())
        } else {
            None
        };
        summary.session_count = Some(
            session_counts
                .get(summary.id.as_str())
                .copied()
                .unwrap_or(0),
        );
        summary.last_run_at_utc_ms = last_runs.get(summary.id.as_str()).copied();
    }

    Ok(Json(summaries))
}

async fn create_flow(
    State(state): State<AppState>,
    Json(raw_value): Json<serde_json::Value>,
) -> Result<Response, Spec002ApiError> {
    let mut graph = parse_create_flow_payload(raw_value)?;
    let _write_guard = lock_definition_writes().await;

    if state.db.get_flow(&graph.id).await?.is_some() {
        let message = format!("Flow '{}' already exists", graph.id);
        return Err(Spec002ApiError::conflict(
            message.clone(),
            vec![FieldValidationError {
                field: "id".to_owned(),
                code: "duplicate_id".to_owned(),
                message,
            }],
        ));
    }

    validate_flow_for_write(&graph)?;
    graph = flow_engine::authored_graph(graph);

    let rev = persist_flow_file_first(&state.db, &state.data_dir, &graph, None).await?;
    Ok((StatusCode::CREATED, etag_header(rev), Json(graph)).into_response())
}

async fn get_flow_overview(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<FlowOverviewResponse>, DaemonError> {
    let flow_id = FlowId::new(id);
    let Some(graph) = state.db.get_flow(&flow_id).await? else {
        return Err(DaemonError::NotFound(format!("flow '{flow_id}' not found")));
    };
    Ok(Json(flow_engine::build_flow_overview(&graph)))
}

async fn get_flow(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<(HeaderMap, Json<FlowGraph>), DaemonError> {
    let flow_id = FlowId::new(id);
    match state.db.get_flow(&flow_id).await? {
        Some(graph) => {
            let rev = flow_history_dir(&state.data_dir, &flow_id)
                .map(|dir| current_revision(&dir))
                .unwrap_or(0);
            Ok((etag_header(rev), Json(graph)))
        }
        None => Err(DaemonError::NotFound(format!("flow '{flow_id}' not found"))),
    }
}

async fn put_flow(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
    Json(mut graph): Json<FlowGraph>,
) -> Result<Response, DaemonError> {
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

    let _write_guard = lock_definition_writes().await;
    let history_dir = flow_history_dir(&state.data_dir, &graph.id).map_err(map_path_err)?;
    if let Some(resp) = check_if_match_response(
        &headers,
        &history_dir,
        flow_contracts::VersionedEntityKind::Flow,
    ) {
        return Ok(resp);
    }

    validate_flow_for_write(&graph)?;
    graph = flow_engine::authored_graph(graph);

    let rev = persist_flow_file_first(&state.db, &state.data_dir, &graph, None).await?;
    Ok((etag_header(rev), Json(graph)).into_response())
}

async fn validate_flow_handler(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    body: Bytes,
) -> Result<Json<ValidateFlowResponse>, DaemonError> {
    if id.trim().is_empty() {
        return Err(DaemonError::BadRequest(
            "flow id path parameter must not be empty".to_owned(),
        ));
    }
    let flow_id = FlowId::new(id);
    let req = if body.iter().all(u8::is_ascii_whitespace) {
        ValidateFlowRequest::default()
    } else {
        serde_json::from_slice::<ValidateFlowRequest>(&body).map_err(|err| {
            DaemonError::BadRequest(format!("invalid ValidateFlowRequest payload: {err}"))
        })?
    };

    let graph = match req.graph {
        Some(mut draft) => {
            draft.id = flow_id;
            draft
        }
        None => match state.db.get_flow(&flow_id).await? {
            Some(stored) => stored,
            None => return Err(DaemonError::NotFound(format!("flow '{flow_id}' not found"))),
        },
    };

    let response = validate_flow_graph_with_state(&state, &graph).await?;
    Ok(Json(response))
}

async fn start_flow_run(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    body: Option<Json<StartRunRequest>>,
) -> Result<Response, DaemonError> {
    let flow_id = FlowId::new(id);
    let Some(flow) = state.db.get_flow(&flow_id).await? else {
        return Err(DaemonError::NotFound(format!("flow '{flow_id}' not found")));
    };

    let (req_ws, req_pid) = match body {
        Some(Json(req)) => (req.workspace_root, req.project_id),
        None => (None, None),
    };
    let workspace_root = match (req_ws, req_pid) {
        (ws_opt, Some(pid)) => {
            let Some(entry) = state
                .db
                .get_workspace(&pid)
                .await
                .map_err(|err| DaemonError::Database(err.to_string()))?
            else {
                return Err(DaemonError::NotFound(format!("project '{pid}' not found")));
            };
            if let Some(ws) = ws_opt {
                let ws_canon = tokio::fs::canonicalize(&ws)
                    .await
                    .unwrap_or_else(|_| ws.clone());
                let entry_canon = tokio::fs::canonicalize(&entry.root_path)
                    .await
                    .unwrap_or_else(|_| entry.root_path.clone());
                if ws_canon != entry_canon {
                    return Err(DaemonError::Unprocessable(format!(
                        "workspace_root '{}' does not match project '{pid}' root '{}'",
                        ws.display(),
                        entry.root_path.display()
                    )));
                }
            }
            Some(entry.root_path)
        }
        (ws_opt, None) => ws_opt,
    };
    match state
        .run_manager
        .start_run(RunLaunch::Graph {
            flow,
            workspace_root,
        })
        .await
    {
        Ok(response) => Ok((StatusCode::ACCEPTED, Json(response)).into_response()),
        Err(StartRunError::Diagnostics {
            validation_errors,
            fields,
        }) => {
            let summary = fields
                .iter()
                .map(|f| format!("{}: {} ({})", f.field, f.message, f.code))
                .collect::<Vec<_>>()
                .join("; ");
            let body = ApiErrorResponse {
                code: "VALIDATION_FAILED".to_owned(),
                message: format!(
                    "Flow validation failed with {} error(s): {summary}",
                    fields.len()
                ),
                validation_errors,
                fields: Some(fields),
            };
            Ok((StatusCode::UNPROCESSABLE_ENTITY, Json(body)).into_response())
        }
        Err(err) => Err(DaemonError::from(err)),
    }
}

async fn get_run_details(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<RunDetailsResponse>, DaemonError> {
    let run_id = RunId::new(id);
    match state.run_manager.get_run_details(&run_id).await? {
        Some(details) => Ok(Json(details)),
        None => Err(DaemonError::NotFound(format!("run '{run_id}' not found"))),
    }
}

/// Which invocations [`read_invocations`] returns.
#[derive(Clone, Copy)]
enum InvocationScope {
    One,
    Run,
}

fn parse_json<T: serde::de::DeserializeOwned + Default>(raw: Option<String>) -> T {
    raw.and_then(|r| serde_json::from_str(&r).ok())
        .unwrap_or_default()
}

/// Invocation records of one workspace store, each with its tokens per model.
async fn read_invocations(
    db: &crate::WorkspaceDb,
    scope: InvocationScope,
    key: &str,
) -> Result<Vec<flow_contracts::InvocationRecord>, DaemonError> {
    use sqlx::Row;
    let by_run = match scope {
        InvocationScope::One => 0_i64,
        InvocationScope::Run => 1,
    };
    let sql =
        "SELECT id, run_id, node_id, agent_id, iteration, is_demo, succeeded, started_at_utc_ms,
            duration_ms, input_tokens, output_tokens, cost_usd, incomplete_metrics, reasoning_text,
            reported_tool_calls_json, custom_kpis_json, prompt_parts_json, output_validation_json,
            error_class, error_message
         FROM invocations WHERE (?2 = 0 AND id = ?1) OR (?2 = 1 AND run_id = ?1)
         ORDER BY started_at_utc_ms, id";
    let rows = sqlx::query(sql)
        .bind(key)
        .bind(by_run)
        .fetch_all(db.pool())
        .await?;
    let unsigned = |v: i64| u64::try_from(v).unwrap_or(0);
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let id: String = row.try_get("id")?;
        let usage_rows = sqlx::query(
            "SELECT model, input_tokens, output_tokens, cached_input_tokens, cache_write_tokens,
                reasoning_tokens, cost_usd FROM invocation_usage WHERE invocation_id = ?1 ORDER BY model",
        )
        .bind(&id)
        .fetch_all(db.pool())
        .await?;
        let mut usage = Vec::with_capacity(usage_rows.len());
        for u in usage_rows {
            usage.push(flow_contracts::session_runtime::InvocationModelUsage {
                model: u.try_get("model")?,
                usage: flow_contracts::TokenUsage {
                    input_tokens: unsigned(u.try_get("input_tokens")?),
                    output_tokens: unsigned(u.try_get("output_tokens")?),
                },
                cached_input_tokens: unsigned(u.try_get("cached_input_tokens")?),
                cache_write_tokens: unsigned(u.try_get("cache_write_tokens")?),
                reasoning_tokens: unsigned(u.try_get("reasoning_tokens")?),
                cost_usd: u.try_get("cost_usd")?,
            });
        }
        let error_class: Option<String> = row.try_get("error_class")?;
        let prompt: Option<String> = row.try_get("prompt_parts_json")?;
        out.push(flow_contracts::InvocationRecord {
            id,
            run_id: RunId::new(row.try_get::<String, _>("run_id")?),
            node_id: flow_contracts::NodeId::new(row.try_get::<String, _>("node_id")?),
            agent_id: flow_contracts::AgentId::new(row.try_get::<String, _>("agent_id")?),
            iteration: u32::try_from(row.try_get::<i64, _>("iteration")?).unwrap_or(1),
            is_demo: row.try_get::<i64, _>("is_demo")? != 0,
            succeeded: row.try_get::<i64, _>("succeeded")? != 0,
            started_at_utc_ms: row.try_get("started_at_utc_ms")?,
            duration_ms: unsigned(row.try_get("duration_ms")?),
            input_tokens: unsigned(row.try_get("input_tokens")?),
            output_tokens: unsigned(row.try_get("output_tokens")?),
            cost_usd: row.try_get("cost_usd")?,
            incomplete_metrics: row.try_get::<i64, _>("incomplete_metrics")? != 0,
            reasoning_text: row.try_get("reasoning_text")?,
            reported_tool_calls: parse_json(row.try_get("reported_tool_calls_json")?),
            custom_kpis: parse_json(row.try_get("custom_kpis_json")?),
            prompt: prompt.and_then(|p| serde_json::from_str(&p).ok()),
            output_validation: parse_json(row.try_get("output_validation_json")?),
            usage,
            error_class: error_class
                .and_then(|c| serde_json::from_value(serde_json::Value::String(c)).ok()),
            error_message: row.try_get("error_message")?,
        });
    }
    Ok(out)
}

/// Reads the invocations matching `key` from every known workspace store, read-only.
async fn invocations_everywhere(
    state: &AppState,
    scope: InvocationScope,
    key: &str,
) -> Result<Vec<flow_contracts::InvocationRecord>, DaemonError> {
    let workspaces =
        (state.db.list_workspaces().await).map_err(|err| DaemonError::Database(err.to_string()))?;
    let mut out = Vec::new();
    for entry in workspaces {
        if let WorkspaceLookup::Open(store) = state.workspaces.lookup(&entry.root_path).await? {
            out.extend(read_invocations(store.db(), scope, key).await?);
        }
    }
    Ok(out)
}

async fn get_invocation(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<flow_contracts::InvocationRecord>, DaemonError> {
    let found = invocations_everywhere(&state, InvocationScope::One, &id).await?;
    let record = found.into_iter().next();
    record
        .map(Json)
        .ok_or_else(|| DaemonError::NotFound(format!("invocation '{id}' not found")))
}

async fn list_run_invocations(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Vec<flow_contracts::InvocationRecord>>, DaemonError> {
    Ok(Json(
        invocations_everywhere(&state, InvocationScope::Run, &id).await?,
    ))
}

async fn cancel_run(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<CancelRunResponse>, DaemonError> {
    let run_id = RunId::new(id);
    let response = state.run_manager.cancel_run(&run_id).await?;
    Ok(Json(response))
}

#[derive(Clone, Copy, Debug, Default, Deserialize)]
struct RunEventsQuery {
    #[serde(default)]
    since_seq: u64,
}

const REPLAY_PAGE_LIMIT: u32 = 512;

async fn ws_run_events(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(query): Query<RunEventsQuery>,
    ws: WebSocketUpgrade,
) -> Result<Response, DaemonError> {
    let run_id = RunId::new(id);
    let Some(subscription) = state.run_manager.subscribe_run(&run_id).await? else {
        return Err(DaemonError::NotFound(format!("run '{run_id}' not found")));
    };

    Ok(ws
        .on_upgrade(move |socket| stream_run_events(socket, run_id, query.since_seq, subscription)))
}

async fn stream_run_events(
    socket: WebSocket,
    run_id: RunId,
    since_seq: u64,
    mut subscription: RunSubscription,
) {
    let (mut ws_tx, mut ws_rx) = socket.split();
    let filter = EventFilter {
        session_id: None,
        run_id: Some(run_id.clone()),
    };
    let mut last_sent_seq = since_seq;

    // `None` aborts without a normal close; `Some(drain_tail)` closes cleanly with code 1000
    // after optionally draining any remaining stored events.
    let finish_mode = 'stream: {
        let Some(mut done_rx) = subscription.done_rx.filter(|rx| !*rx.borrow()) else {
            break 'stream Some(true);
        };

        let watermark = match subscription.event_store.last_seq().await {
            Ok(seq) => seq,
            Err(err) => {
                tracing::warn!(%run_id, error = %err, "failed to read event store watermark");
                break 'stream None;
            }
        };

        match drain_stored_events(
            &mut ws_tx,
            &subscription.event_store,
            &filter,
            &mut last_sent_seq,
            Some(watermark),
        )
        .await
        {
            None => break 'stream None,
            Some(true) => break 'stream Some(false),
            Some(false) => last_sent_seq = last_sent_seq.max(watermark),
        }

        loop {
            tokio::select! {
                biased;
                incoming = ws_rx.next() => match incoming {
                    Some(Ok(Message::Close(_))) | None => break 'stream None,
                    Some(Ok(Message::Text(_) | Message::Binary(_) | Message::Ping(_) | Message::Pong(_))) => {}
                    Some(Err(err)) => {
                        tracing::debug!(%run_id, error = %err, "websocket client read error");
                        break 'stream None;
                    }
                },
                recv_res = subscription.broadcast_rx.recv() => match recv_res {
                    Ok(stored) => {
                        if stored.seq <= last_sent_seq || !event_matches_filter(&stored, &filter) {
                            continue;
                        }
                        last_sent_seq = stored.seq;
                        if !send_stored_event_frame(&mut ws_tx, &run_id, &stored).await {
                            break 'stream None;
                        }
                        if is_terminal_stored_run_event(&stored) {
                            break 'stream Some(false);
                        }
                    }
                    Err(RecvError::Lagged(skipped)) => {
                        tracing::warn!(%run_id, skipped, "websocket subscriber lagged; catching up from store");
                        match drain_stored_events(&mut ws_tx, &subscription.event_store, &filter, &mut last_sent_seq, None).await {
                            None => break 'stream None,
                            Some(true) => break 'stream Some(false),
                            Some(false) => {}
                        }
                    }
                    Err(RecvError::Closed) => break 'stream Some(true),
                },
                done_res = done_rx.changed() => {
                    if done_res.is_err() || *done_rx.borrow() {
                        break 'stream Some(true);
                    }
                }
            }
        }
    };

    let should_close = match finish_mode {
        None => false,
        Some(false) => true,
        Some(true) => drain_stored_events(
            &mut ws_tx,
            &subscription.event_store,
            &filter,
            &mut last_sent_seq,
            None,
        )
        .await
        .is_some(),
    };
    if should_close {
        let _ = ws_tx
            .send(Message::Close(Some(CloseFrame {
                code: close_code::NORMAL,
                reason: Utf8Bytes::default(),
            })))
            .await;
    }
}

/// Drains stored events for `filter` after `*last_sent_seq` (up to `max_seq` when set).
/// Returns `None` on store or write error, `Some(true)` on a terminal event, or `Some(false)` when caught up.
async fn drain_stored_events<S>(
    ws_tx: &mut S,
    event_store: &WorkspaceEventStore,
    filter: &EventFilter,
    last_sent_seq: &mut u64,
    max_seq: Option<u64>,
) -> Option<bool>
where
    S: SinkExt<Message, Error = axum::Error> + Unpin,
{
    let Some(run_id) = filter.run_id.as_ref() else {
        return Some(false);
    };

    loop {
        if max_seq.is_some_and(|cap| *last_sent_seq >= cap) {
            return Some(false);
        }
        let batch = match event_store
            .replay(filter, *last_sent_seq, REPLAY_PAGE_LIMIT)
            .await
        {
            Ok(events) => events,
            Err(err) => {
                tracing::warn!(%run_id, error = %err, "failed to replay stored run events");
                return None;
            }
        };
        if batch.is_empty() {
            return Some(false);
        }
        let batch_len = batch.len();
        for stored in batch {
            if max_seq.is_some_and(|cap| stored.seq > cap) {
                return Some(false);
            }
            *last_sent_seq = stored.seq;
            if !send_stored_event_frame(ws_tx, run_id, &stored).await {
                return None;
            }
            if is_terminal_stored_run_event(&stored) {
                return Some(true);
            }
        }
        if u32::try_from(batch_len).unwrap_or(u32::MAX) < REPLAY_PAGE_LIMIT {
            return Some(false);
        }
    }
}

async fn send_stored_event_frame<S>(ws_tx: &mut S, run_id: &RunId, event: &StoredEvent) -> bool
where
    S: SinkExt<Message, Error = axum::Error> + Unpin,
{
    match serde_json::to_string(event) {
        Ok(json) => ws_tx.send(Message::Text(json.into())).await.is_ok(),
        Err(err) => {
            tracing::error!(%run_id, error = %err, "failed to serialize StoredEvent for websocket");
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
    let (blob_path, metadata) = state
        .workspaces
        .resolve_asset(&state.db, &blake3_hash)
        .await?;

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

#[cfg(test)]
mod tests {
    use std::{
        net::{IpAddr, Ipv4Addr, SocketAddr},
        sync::Arc,
        time::Duration,
    };

    use async_trait::async_trait;
    use axum::http::Method;
    use flow_contracts::{CliProviderDetector, HarnessDetection};
    use tokio_util::sync::CancellationToken;

    use super::{
        HarnessDetectionCache, OriginDecision, OriginPolicy, TAURI_APP_ORIGINS,
        evaluate_origin_request,
    };

    #[test]
    fn evaluate_origin_request_enforces_host_origin_and_fetch_site() {
        let bound = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 8421);
        let mut configured: Vec<String> = TAURI_APP_ORIGINS
            .iter()
            .map(|origin| (*origin).to_owned())
            .collect();
        configured.push("  http://127.0.0.1:5173/  ".to_owned());
        configured.push("*".to_owned());
        configured.push("http://127.0.0.1:5173/api".to_owned());

        let policy = OriginPolicy::new(bound, &configured);
        assert_eq!(policy.allowed_origins().len(), TAURI_APP_ORIGINS.len() + 1);

        let allowed_tauri = if cfg!(windows) {
            "http://tauri.localhost"
        } else {
            "tauri://localhost"
        };
        let wrong_os_tauri = if cfg!(windows) {
            "tauri://localhost"
        } else {
            "http://tauri.localhost"
        };

        const ASSET_PATH: &str =
            "/api/assets/0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

        let cases = [
            (
                "bound address POST",
                Method::POST,
                "/api/flows",
                Some("127.0.0.1:8421"),
                Some("http://127.0.0.1:8421"),
                Some("same-origin"),
                false,
                true,
            ),
            (
                "localhost loopback POST",
                Method::POST,
                "/api/flows",
                Some("localhost:8421"),
                Some("http://localhost:8421"),
                None,
                false,
                true,
            ),
            (
                "platform Tauri POST",
                Method::POST,
                "/api/flows",
                Some("127.0.0.1:8421"),
                Some(allowed_tauri),
                Some("cross-site"),
                false,
                true,
            ),
            (
                "configured dev server POST",
                Method::POST,
                "/api/flows",
                Some("127.0.0.1:8421"),
                Some("http://127.0.0.1:5173"),
                Some("same-site"),
                false,
                true,
            ),
            (
                "GET without Origin (no Fetch-Site)",
                Method::GET,
                "/api/flows",
                Some("127.0.0.1:8421"),
                None,
                None,
                false,
                true,
            ),
            (
                "GET without Origin (same-origin)",
                Method::GET,
                "/api/flows",
                Some("127.0.0.1:8421"),
                None,
                Some("same-origin"),
                false,
                true,
            ),
            (
                "GET without Origin (none)",
                Method::GET,
                "/api/flows",
                Some("127.0.0.1:8421"),
                None,
                Some("none"),
                false,
                true,
            ),
            (
                "cross-site GET asset link without Origin",
                Method::GET,
                ASSET_PATH,
                Some("127.0.0.1:8421"),
                None,
                Some("cross-site"),
                false,
                true,
            ),
            (
                "same-site HEAD asset link without Origin",
                Method::HEAD,
                ASSET_PATH,
                Some("127.0.0.1:8421"),
                None,
                Some("same-site"),
                false,
                true,
            ),
            (
                "DNS rebinding Host on GET asset link",
                Method::GET,
                ASSET_PATH,
                Some("evil.example:8421"),
                None,
                Some("cross-site"),
                false,
                false,
            ),
            (
                "cross-site GET non-hash assets path without Origin",
                Method::GET,
                "/api/assets/not-a-hash",
                Some("127.0.0.1:8421"),
                None,
                Some("cross-site"),
                false,
                false,
            ),
            (
                "DNS rebinding Host on GET without Origin",
                Method::GET,
                "/api/flows",
                Some("evil.example:8421"),
                None,
                None,
                false,
                false,
            ),
            (
                "cross-site GET without Origin",
                Method::GET,
                "/api/flows",
                Some("127.0.0.1:8421"),
                None,
                Some("cross-site"),
                false,
                false,
            ),
            (
                "same-site GET without Origin",
                Method::GET,
                "/api/flows",
                Some("127.0.0.1:8421"),
                None,
                Some("same-site"),
                false,
                false,
            ),
            (
                "missing Origin on POST",
                Method::POST,
                "/api/flows",
                Some("127.0.0.1:8421"),
                None,
                None,
                false,
                false,
            ),
            (
                "missing Origin on WebSocket",
                Method::GET,
                "/api/runs/r1/ws",
                Some("127.0.0.1:8421"),
                None,
                None,
                true,
                false,
            ),
            (
                "foreign local port Origin",
                Method::POST,
                "/api/flows",
                Some("127.0.0.1:8421"),
                Some("http://127.0.0.1:9999"),
                Some("same-site"),
                false,
                false,
            ),
            (
                "wrong-OS Tauri origin",
                Method::POST,
                "/api/flows",
                Some("127.0.0.1:8421"),
                Some(wrong_os_tauri),
                Some("cross-site"),
                false,
                false,
            ),
            (
                "cross-site POST to /mcp with a foreign Origin",
                Method::POST,
                "/mcp",
                Some("127.0.0.1:8421"),
                Some("https://evil.example"),
                Some("cross-site"),
                false,
                false,
            ),
            (
                "cross-site POST to /mcp without Origin",
                Method::POST,
                "/mcp",
                Some("127.0.0.1:8421"),
                None,
                Some("cross-site"),
                false,
                false,
            ),
            (
                "userinfo origin rejected",
                Method::GET,
                "/api/flows",
                Some("127.0.0.1:8421"),
                Some("http://user@127.0.0.1:8421"),
                None,
                false,
                false,
            ),
        ];

        for (label, method, path, host, origin, sec_fetch_site, is_ws, expect_allow) in cases {
            let decision = evaluate_origin_request(
                &method,
                path,
                host,
                origin,
                sec_fetch_site,
                is_ws,
                &policy,
            );
            assert_eq!(
                decision == OriginDecision::Allow,
                expect_allow,
                "case '{label}' produced unexpected decision: {decision:?}"
            );
        }
    }

    struct PanickingDetector;

    #[async_trait]
    impl CliProviderDetector for PanickingDetector {
        async fn detect(&self) -> Vec<HarnessDetection> {
            tokio::task::yield_now().await;
            panic!("simulated harness warmup panic");
        }
    }

    struct PendingDetector;

    #[async_trait]
    impl CliProviderDetector for PendingDetector {
        async fn detect(&self) -> Vec<HarnessDetection> {
            std::future::pending().await
        }
    }

    #[tokio::test]
    async fn detection_cache_get_wakes_with_empty_list_on_warmup_panic_or_cancellation()
    -> Result<(), Box<dyn std::error::Error>> {
        let panicking_cache = HarnessDetectionCache::spawn_warmup(
            Arc::new(PanickingDetector),
            CancellationToken::new(),
        );
        let detections =
            tokio::time::timeout(Duration::from_secs(2), panicking_cache.get()).await?;
        assert!(detections.is_empty());

        let shutdown = CancellationToken::new();
        let cancelled_cache =
            HarnessDetectionCache::spawn_warmup(Arc::new(PendingDetector), shutdown.clone());
        let waiter = tokio::spawn({
            let cache = cancelled_cache.clone();
            async move { cache.get().await }
        });
        tokio::task::yield_now().await;
        shutdown.cancel();
        let cancelled = tokio::time::timeout(Duration::from_secs(2), waiter).await??;
        assert!(cancelled.is_empty());
        Ok(())
    }
}
