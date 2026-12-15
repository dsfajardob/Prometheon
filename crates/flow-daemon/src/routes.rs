use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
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
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use flow_contracts::{
    ApiErrorResponse, AssetStore, Blake3Hash, CancelRunResponse, CliProviderDetector, FlowGraph,
    FlowId, FlowSummary, RunDetailsResponse, RunEvent, RunId, StartRunResponse,
};
use flow_engine::validate_flow;
use flow_git_cas::validate_blake3_hash;
use futures_util::{SinkExt, StreamExt};
use serde::Serialize;
use tokio::sync::broadcast::error::RecvError;
use tower::ServiceExt;
use tower_http::{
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
const ALLOWED_CORS_METHODS: &str = "GET, HEAD, POST, PUT, PATCH, DELETE, OPTIONS";
const ALLOWED_CORS_HEADERS: &str = "content-type, accept, range, if-none-match, if-modified-since";
const EXPOSED_CORS_HEADERS: &str = "content-length, content-range, accept-ranges";
const PREFLIGHT_MAX_AGE_SECS: &str = "600";

/// Built-in Tauri v2 desktop WebView origins across macOS/Linux (`tauri://localhost`)
/// and Windows WebView2 (`http://tauri.localhost`, `https://tauri.localhost`).
pub const TAURI_APP_ORIGINS: [&str; 3] = [
    "tauri://localhost",
    "http://tauri.localhost",
    "https://tauri.localhost",
];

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

fn is_valid_hostname_label_chars(host: &str) -> bool {
    !host.is_empty()
        && !host.starts_with('.')
        && !host.ends_with('.')
        && !host.starts_with('-')
        && !host.ends_with('-')
        && !host.contains("..")
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
}

fn parse_nonzero_port(raw: &str) -> Option<u16> {
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let port = raw.parse::<u16>().ok()?;
    (port > 0).then_some(port)
}

fn parse_host_and_port(authority: &str, default_port: u16) -> Option<HostAuthority> {
    if authority.is_empty()
        || authority
            .bytes()
            .any(|b| b.is_ascii_whitespace() || b.is_ascii_control())
        || authority.contains('/')
        || authority.contains('?')
        || authority.contains('#')
        || authority.contains('@')
    {
        return None;
    }

    if let Some(after_open) = authority.strip_prefix('[') {
        let (addr_str, rest) = after_open.split_once(']')?;
        let ipv6 = addr_str.parse::<Ipv6Addr>().ok()?;
        let port = if rest.is_empty() {
            default_port
        } else {
            let port_str = rest.strip_prefix(':')?;
            parse_nonzero_port(port_str)?
        };
        return Some(HostAuthority {
            host: format!("[{ipv6}]"),
            port,
        });
    }

    if authority.contains('[') || authority.contains(']') {
        return None;
    }

    let (host_part, port) = match authority.split_once(':') {
        Some((host, port_str)) => {
            if port_str.contains(':') {
                return None;
            }
            (host, parse_nonzero_port(port_str)?)
        }
        None => (authority, default_port),
    };

    if !is_valid_hostname_label_chars(host_part) {
        return None;
    }

    Some(HostAuthority {
        host: host_part.to_ascii_lowercase(),
        port,
    })
}

impl NormalizedOrigin {
    /// Parses a raw HTTP `Origin` header value strictly per RFC 6454 (no path, query, fragment,
    /// userinfo, whitespace, `"null"`, or `"*"`).
    #[must_use]
    pub fn parse_header(raw: &str) -> Option<Self> {
        if raw.is_empty()
            || raw.eq_ignore_ascii_case("null")
            || raw == "*"
            || raw
                .bytes()
                .any(|b| b.is_ascii_whitespace() || b.is_ascii_control())
        {
            return None;
        }

        let (scheme_raw, authority) = raw.split_once("://")?;
        let scheme = OriginScheme::parse(scheme_raw)?;

        match scheme {
            OriginScheme::Tauri => {
                if authority.contains(':')
                    || authority.contains('/')
                    || authority.contains('?')
                    || authority.contains('#')
                    || authority.contains('@')
                    || !is_valid_hostname_label_chars(authority)
                {
                    return None;
                }
                Some(Self {
                    scheme,
                    host: authority.to_ascii_lowercase(),
                    port: None,
                })
            }
            OriginScheme::Http | OriginScheme::Https => {
                let default_port = scheme.default_port()?;
                let parsed = parse_host_and_port(authority, default_port)?;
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
        let trimmed = raw.trim().trim_end_matches('/');
        Self::parse_header(trimmed)
    }
}

fn is_loopback_host(host: &str) -> bool {
    if host == "localhost" {
        return true;
    }
    if let Ok(v4) = host.parse::<Ipv4Addr>() {
        return v4.is_loopback();
    }
    if let Some(inner) = host.strip_prefix('[').and_then(|s| s.strip_suffix(']'))
        && let Ok(v6) = inner.parse::<Ipv6Addr>()
    {
        return v6.is_loopback();
    }
    false
}

fn canonical_ip_host(ip: IpAddr) -> String {
    match ip {
        IpAddr::V4(v4) => v4.to_string(),
        IpAddr::V6(v6) => format!("[{v6}]"),
    }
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

/// Immutable Origin-boundary policy enforced on every HTTP and WebSocket request.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OriginPolicy {
    bound_addr: Option<SocketAddr>,
    allowed_origins: Vec<NormalizedOrigin>,
}

impl OriginPolicy {
    /// Builds a policy for a daemon listening on `bound_addr` plus any explicitly configured
    /// additional origins (such as Tauri app origins or a configured dev server).
    #[must_use]
    pub fn for_bound_addr(bound_addr: SocketAddr, configured_origins: &[String]) -> Self {
        Self::new(Some(bound_addr), configured_origins)
    }

    /// Builds a policy with an optional bound address and explicitly configured allowed origins.
    /// Malformed or wildcard entries in `configured_origins` are ignored with a warning.
    #[must_use]
    pub fn new(bound_addr: Option<SocketAddr>, configured_origins: &[String]) -> Self {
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

    fn is_origin_allowed(
        &self,
        origin: &NormalizedOrigin,
        target_host: Option<&HostAuthority>,
    ) -> bool {
        if self.allowed_origins.contains(origin) {
            return true;
        }

        if origin.scheme != OriginScheme::Http {
            return false;
        }

        match (target_host, self.bound_addr) {
            (Some(host_auth), Some(bound)) => {
                origin.host == host_auth.host
                    && origin.port == Some(host_auth.port)
                    && host_auth.port == bound.port()
                    && host_matches_bound_addr(&host_auth.host, bound)
            }
            (Some(host_auth), None) => {
                origin.host == host_auth.host
                    && origin.port == Some(host_auth.port)
                    && is_loopback_host(&host_auth.host)
            }
            (None, Some(bound)) => {
                origin.port == Some(bound.port())
                    && origin.host == canonical_ip_host(bound.ip())
            }
            (None, None) => false,
        }
    }
}

/// Pure result of evaluating a request against an [`OriginPolicy`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OriginDecision {
    /// Safe read (`GET`/`HEAD`, non-WebSocket) with no `Origin` header.
    AllowWithoutCors,
    /// Request carried an allowed `Origin`; attach exact-origin CORS response headers.
    AllowWithOrigin { origin_header: String },
    /// Preflight `OPTIONS` request carried an allowed `Origin`; answer `204 No Content`.
    AllowPreflight { origin_header: String },
    /// Request failed the Origin boundary and must be refused with `403 Forbidden`.
    Reject { reason: String },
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

/// Pure decision function enforcing the local Origin boundary across HTTP and WebSocket requests.
#[must_use]
pub fn evaluate_origin_request(
    policy: &OriginPolicy,
    method: &Method,
    headers: &HeaderMap,
    uri_authority: Option<&str>,
) -> OriginDecision {
    let mut host_values = headers.get_all(header::HOST).iter();
    let target_host = match (host_values.next(), host_values.next()) {
        (Some(_), Some(_)) => {
            return OriginDecision::Reject {
                reason: "Multiple Host headers are not permitted".to_owned(),
            };
        }
        (Some(raw_host), None) => {
            let Ok(host_str) = raw_host.to_str() else {
                return OriginDecision::Reject {
                    reason: "Host header is not valid UTF-8".to_owned(),
                };
            };
            let Some(parsed) = parse_host_and_port(host_str, 80) else {
                return OriginDecision::Reject {
                    reason: "Host header is malformed".to_owned(),
                };
            };
            Some(parsed)
        }
        (None, _) => match uri_authority {
            Some(authority) => {
                let Some(parsed) = parse_host_and_port(authority, 80) else {
                    return OriginDecision::Reject {
                        reason: "Request authority is malformed".to_owned(),
                    };
                };
                Some(parsed)
            }
            None => None,
        },
    };

    let mut origin_values = headers.get_all(header::ORIGIN).iter();
    let raw_origin = match (origin_values.next(), origin_values.next()) {
        (Some(_), Some(_)) => {
            return OriginDecision::Reject {
                reason: "Multiple Origin headers are not permitted".to_owned(),
            };
        }
        (single, None) => single,
        (None, Some(_)) => None,
    };

    let is_ws = is_websocket_upgrade(headers);
    let is_preflight = *method == Method::OPTIONS;
    let is_safe_method = *method == Method::GET || *method == Method::HEAD;

    let Some(origin_value) = raw_origin else {
        if is_ws {
            return OriginDecision::Reject {
                reason: "WebSocket upgrades require an allowed Origin header".to_owned(),
            };
        }
        if is_preflight {
            return OriginDecision::Reject {
                reason: "CORS preflight requests require an allowed Origin header".to_owned(),
            };
        }
        if !is_safe_method {
            return OriginDecision::Reject {
                reason: format!(
                    "State-changing {method} requests require an allowed Origin header"
                ),
            };
        }
        return OriginDecision::AllowWithoutCors;
    };

    let Ok(origin_str) = origin_value.to_str() else {
        return OriginDecision::Reject {
            reason: "Origin header is not valid UTF-8".to_owned(),
        };
    };

    let Some(parsed_origin) = NormalizedOrigin::parse_header(origin_str) else {
        return OriginDecision::Reject {
            reason: format!("Origin '{origin_str}' is malformed or opaque"),
        };
    };

    if !policy.is_origin_allowed(&parsed_origin, target_host.as_ref()) {
        return OriginDecision::Reject {
            reason: format!("Origin '{origin_str}' is not allowed for this local daemon"),
        };
    }

    if is_preflight {
        OriginDecision::AllowPreflight {
            origin_header: origin_str.to_owned(),
        }
    } else {
        OriginDecision::AllowWithOrigin {
            origin_header: origin_str.to_owned(),
        }
    }
}

fn append_vary_token(headers: &mut HeaderMap, token: &str) {
    let already_present = headers.get_all(header::VARY).iter().any(|value| {
        value
            .to_str()
            .is_ok_and(|raw| raw.split(',').any(|part| part.trim().eq_ignore_ascii_case(token)))
    });
    if already_present {
        return;
    }

    let existing_parts: Option<Vec<&str>> = headers
        .get_all(header::VARY)
        .iter()
        .map(|value| value.to_str().ok())
        .collect();

    if let Some(parts) = existing_parts
        && !parts.is_empty()
        && let Ok(combined) = HeaderValue::from_str(&format!("{}, {token}", parts.join(", ")))
    {
        headers.insert(header::VARY, combined);
        return;
    }

    if let Ok(value) = HeaderValue::from_str(token) {
        headers.append(header::VARY, value);
    }
}

fn attach_allowed_origin_headers(headers: &mut HeaderMap, origin: &str) {
    if let Ok(origin_value) = HeaderValue::from_str(origin) {
        headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin_value);
    }
    headers.insert(
        header::ACCESS_CONTROL_EXPOSE_HEADERS,
        HeaderValue::from_static(EXPOSED_CORS_HEADERS),
    );
    append_vary_token(headers, "Origin");
}

async fn enforce_origin_boundary(
    State(policy): State<OriginPolicy>,
    req: Request<Body>,
    next: Next,
) -> Response {
    let decision = evaluate_origin_request(
        &policy,
        req.method(),
        req.headers(),
        req.uri()
            .authority()
            .map(axum::http::uri::Authority::as_str),
    );

    match decision {
        OriginDecision::AllowWithoutCors => {
            let mut response = next.run(req).await;
            if response.status() != StatusCode::SWITCHING_PROTOCOLS {
                append_vary_token(response.headers_mut(), "Origin");
            }
            response
        }
        OriginDecision::AllowWithOrigin { origin_header } => {
            let mut response = next.run(req).await;
            if response.status() != StatusCode::SWITCHING_PROTOCOLS {
                attach_allowed_origin_headers(response.headers_mut(), &origin_header);
            }
            response
        }
        OriginDecision::AllowPreflight { origin_header } => {
            let mut response = StatusCode::NO_CONTENT.into_response();
            let headers = response.headers_mut();
            if let Ok(origin_value) = HeaderValue::from_str(&origin_header) {
                headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin_value);
            }
            headers.insert(
                header::ACCESS_CONTROL_ALLOW_METHODS,
                HeaderValue::from_static(ALLOWED_CORS_METHODS),
            );
            headers.insert(
                header::ACCESS_CONTROL_ALLOW_HEADERS,
                HeaderValue::from_static(ALLOWED_CORS_HEADERS),
            );
            headers.insert(
                header::ACCESS_CONTROL_MAX_AGE,
                HeaderValue::from_static(PREFLIGHT_MAX_AGE_SECS),
            );
            append_vary_token(headers, "Origin");
            append_vary_token(headers, "Access-Control-Request-Method");
            append_vary_token(headers, "Access-Control-Request-Headers");
            response
        }
        OriginDecision::Reject { reason } => {
            tracing::warn!(
                method = %req.method(),
                path = %req.uri().path(),
                reason = %reason,
                "refused request failing local origin boundary"
            );
            let body = ApiErrorResponse {
                code: "ORIGIN_FORBIDDEN".to_owned(),
                message: reason,
                validation_errors: Vec::new(),
            };
            let mut response = (StatusCode::FORBIDDEN, Json(body)).into_response();
            append_vary_token(response.headers_mut(), "Origin");
            response
        }
    }
}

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
/// fallback, Origin boundary enforcement, and HTTP tracing.
pub fn build_router(state: AppState, static_dir: Option<&Path>) -> Router {
    build_router_with_origin_policy(state, static_dir, OriginPolicy::default())
}

/// Builds the complete Axum router with an explicit [`OriginPolicy`] covering every HTTP route,
/// WebSocket upgrade, and optional SPA static fallback.
pub fn build_router_with_origin_policy(
    state: AppState,
    static_dir: Option<&Path>,
    origin_policy: OriginPolicy,
) -> Router {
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

#[cfg(test)]
mod tests {
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

    use axum::http::{HeaderMap, HeaderValue, Method, header};

    use super::{
        NormalizedOrigin, OriginDecision, OriginPolicy, TAURI_APP_ORIGINS, evaluate_origin_request,
    };

    fn headers_with(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (name, value) in pairs {
            if let (Ok(header_name), Ok(header_value)) = (
                header::HeaderName::from_bytes(name.as_bytes()),
                HeaderValue::from_str(value),
            ) {
                map.append(header_name, header_value);
            }
        }
        map
    }

    #[test]
    fn normalized_origin_parses_valid_and_rejects_malformed_or_wildcard_values() {
        assert_eq!(
            NormalizedOrigin::parse_header("HTTP://127.0.0.1:80"),
            NormalizedOrigin::parse_header("http://127.0.0.1")
        );
        assert_eq!(
            NormalizedOrigin::parse_header("https://tauri.localhost:443"),
            NormalizedOrigin::parse_header("https://tauri.localhost")
        );
        assert_eq!(
            NormalizedOrigin::parse_header("http://[0:0:0:0:0:0:0:1]:5173"),
            NormalizedOrigin::parse_header("http://[::1]:5173")
        );
        assert!(NormalizedOrigin::parse_header("tauri://localhost").is_some());
        assert_eq!(
            NormalizedOrigin::parse_configured("  http://127.0.0.1:5173/  "),
            NormalizedOrigin::parse_header("http://127.0.0.1:5173")
        );

        for invalid in [
            "",
            "*",
            "null",
            "NULL",
            "http://127.0.0.1:5173/",
            "http://127.0.0.1:5173/path",
            "http://127.0.0.1:5173?q=1",
            "http://127.0.0.1:5173#frag",
            "http://user@127.0.0.1:5173",
            "http://127.0.0.1:0",
            "http://127.0.0.1:+80",
            "tauri://localhost:1234",
            "file://localhost",
            "javascript://alert(1)",
        ] {
            assert!(
                NormalizedOrigin::parse_header(invalid).is_none(),
                "expected '{invalid}' to be rejected"
            );
        }

        assert!(NormalizedOrigin::parse_configured("*").is_none());
        assert!(NormalizedOrigin::parse_configured("null").is_none());
        assert!(NormalizedOrigin::parse_configured("http://127.0.0.1:5173/api").is_none());
    }

    #[test]
    fn evaluate_origin_allows_target_address_tauri_and_configured_dev_server() {
        let bound = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 8421);
        let configured: Vec<String> = TAURI_APP_ORIGINS
            .iter()
            .copied()
            .chain(std::iter::once("http://127.0.0.1:5173"))
            .chain(std::iter::once("*"))
            .map(str::to_owned)
            .collect();
        let policy = OriginPolicy::for_bound_addr(bound, &configured);
        assert_eq!(policy.allowed_origins().len(), 4);

        // Exact bound address matching Host
        assert_eq!(
            evaluate_origin_request(
                &policy,
                &Method::POST,
                &headers_with(&[("host", "127.0.0.1:8421"), ("origin", "http://127.0.0.1:8421")]),
                None,
            ),
            OriginDecision::AllowWithOrigin {
                origin_header: "http://127.0.0.1:8421".to_owned()
            }
        );

        // localhost matching Host on same bound port
        assert_eq!(
            evaluate_origin_request(
                &policy,
                &Method::PUT,
                &headers_with(&[("host", "localhost:8421"), ("origin", "http://localhost:8421")]),
                None,
            ),
            OriginDecision::AllowWithOrigin {
                origin_header: "http://localhost:8421".to_owned()
            }
        );

        // Tauri origins and configured dev server
        for allowed in [
            "tauri://localhost",
            "http://tauri.localhost",
            "https://tauri.localhost",
            "http://127.0.0.1:5173",
        ] {
            assert_eq!(
                evaluate_origin_request(
                    &policy,
                    &Method::POST,
                    &headers_with(&[("host", "127.0.0.1:8421"), ("origin", allowed)]),
                    None,
                ),
                OriginDecision::AllowWithOrigin {
                    origin_header: allowed.to_owned()
                }
            );
            assert_eq!(
                evaluate_origin_request(
                    &policy,
                    &Method::OPTIONS,
                    &headers_with(&[("host", "127.0.0.1:8421"), ("origin", allowed)]),
                    None,
                ),
                OriginDecision::AllowPreflight {
                    origin_header: allowed.to_owned()
                }
            );
        }

        // IPv6 loopback target matching Host
        let bound_v6 = SocketAddr::new(IpAddr::V6(Ipv6Addr::LOCALHOST), 8421);
        let policy_v6 = OriginPolicy::for_bound_addr(bound_v6, &[]);
        assert_eq!(
            evaluate_origin_request(
                &policy_v6,
                &Method::POST,
                &headers_with(&[("host", "[::1]:8421"), ("origin", "http://[::1]:8421")]),
                None,
            ),
            OriginDecision::AllowWithOrigin {
                origin_header: "http://[::1]:8421".to_owned()
            }
        );
    }

    #[test]
    fn evaluate_origin_rejects_foreign_ports_missing_origin_writes_ws_and_dns_rebinding() {
        let bound = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 8421);
        let policy = OriginPolicy::for_bound_addr(bound, &[]);

        // Safe GET without Origin is allowed (browser navigation / media assets)
        assert_eq!(
            evaluate_origin_request(
                &policy,
                &Method::GET,
                &headers_with(&[("host", "127.0.0.1:8421")]),
                None,
            ),
            OriginDecision::AllowWithoutCors
        );

        // Missing Origin on state-changing routes is refused
        for method in [Method::POST, Method::PUT, Method::PATCH, Method::DELETE, Method::OPTIONS] {
            assert!(
                matches!(
                    evaluate_origin_request(
                        &policy,
                        &method,
                        &headers_with(&[("host", "127.0.0.1:8421")]),
                        None,
                    ),
                    OriginDecision::Reject { .. }
                ),
                "expected missing Origin to be rejected for {method}"
            );
        }

        // Missing Origin on WebSocket upgrade is refused
        assert!(matches!(
            evaluate_origin_request(
                &policy,
                &Method::GET,
                &headers_with(&[
                    ("host", "127.0.0.1:8421"),
                    ("upgrade", "websocket"),
                    ("connection", "Upgrade"),
                    ("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ=="),
                    ("sec-websocket-version", "13"),
                ]),
                None,
            ),
            OriginDecision::Reject { .. }
        ));

        // Foreign local port, host mismatch, external domain, null, DNS rebinding, spoofed Host port, duplicate Origin
        let rejected_cases = [
            vec![("host", "127.0.0.1:8421"), ("origin", "http://127.0.0.1:9999")],
            vec![("host", "127.0.0.1:8421"), ("origin", "http://127.0.0.1:5173")],
            vec![("host", "127.0.0.1:8421"), ("origin", "http://localhost:8421")],
            vec![("host", "127.0.0.1:8421"), ("origin", "https://127.0.0.1:8421")],
            vec![("host", "127.0.0.1:8421"), ("origin", "https://evil.example")],
            vec![("host", "127.0.0.1:8421"), ("origin", "null")],
            vec![("host", "evil.example:8421"), ("origin", "http://evil.example:8421")],
            vec![("host", "127.0.0.1:9999"), ("origin", "http://127.0.0.1:9999")],
            vec![
                ("host", "127.0.0.1:8421"),
                ("origin", "http://127.0.0.1:8421"),
                ("origin", "http://127.0.0.1:9999"),
            ],
        ];
        for case in rejected_cases {
            assert!(
                matches!(
                    evaluate_origin_request(&policy, &Method::GET, &headers_with(&case), None),
                    OriginDecision::Reject { .. }
                ),
                "expected headers {case:?} to be rejected"
            );
        }
    }
}
