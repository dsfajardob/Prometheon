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
use serde::Deserialize;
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

/// Content-Security-Policy sent with the daemon-served app page so neither a theme nor raw CSS
/// can fetch pictures, fonts, media, stylesheets, scripts, or frames from outside this origin.
pub const APP_CONTENT_SECURITY_POLICY: &str = "default-src 'self'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; font-src 'self' data:; media-src 'self' blob:; connect-src 'self'; object-src 'none'; base-uri 'self'; form-action 'self'; frame-src 'none'; frame-ancestors 'none'";

async fn set_app_csp_header(mut response: Response) -> Response {
    response
        .headers_mut()
        .entry(header::CONTENT_SECURITY_POLICY)
        .or_insert_with(|| HeaderValue::from_static(APP_CONTENT_SECURITY_POLICY));
    response
}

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
    if let Some(hash) = path.strip_prefix("/api/assets/") {
        return validate_blake3_hash(&Blake3Hash::new(hash)).is_ok();
    }
    let Some(rest) = path.strip_prefix("/api/themes/") else {
        return false;
    };
    let mut parts = rest.split('/');
    match (parts.next(), parts.next(), parts.next(), parts.next()) {
        (Some(id), Some("assets"), Some(file), None) => {
            crate::themes_routes::is_theme_asset_file(id, file)
        }
        (Some(id), Some("raw"), Some(file), None) => {
            crate::themes_routes::is_theme_raw_css_file(id, file)
        }
        _ => false,
    }
}

/// `/api/sessions/<id>/assets/<asset id>/scene/<file>`: a file of a kept scene. Its own page is
/// sandboxed, so it loads these files from an opaque origin (`Sec-Fetch-Site: cross-site`, and
/// `Origin: null` for a load in CORS mode).
fn is_scene_path(path: &str) -> bool {
    let Some(rest) = path.strip_prefix("/api/sessions/") else {
        return false;
    };
    let mut parts = rest.splitn(5, '/');
    matches!(
        (parts.next(), parts.next(), parts.next(), parts.next(), parts.next()),
        (Some(sid), Some("assets"), Some(aid), Some("scene"), Some(file))
            if !sid.is_empty() && !aid.is_empty() && !file.is_empty()
    )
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

    // A scene's own page may read its files and nothing else; it can never write.
    let scene_read =
        !is_websocket && (*method == Method::GET || *method == Method::HEAD) && is_scene_path(path);
    let Some(raw_origin) = origin else {
        if is_websocket {
            return OriginDecision::Reject("WebSocket upgrades require an allowed Origin header");
        }
        if *method != Method::GET
            && *method != Method::HEAD
            && !(*method == Method::POST
                && (path == "/api/builder/mcp"
                    || path == crate::mcp_routes::MCP_PATH
                    || path == crate::coordinator_tools::COORDINATOR_MCP_PATH
                    || path == crate::plugin_host_api::PLUGIN_HOST_PATH))
        {
            return OriginDecision::Reject(
                "State-changing requests require an allowed Origin header",
            );
        }
        if !is_immutable_asset_path(path)
            && !scene_read
            && let Some(site) = sec_fetch_site
            && !site.trim().eq_ignore_ascii_case("same-origin")
            && !site.trim().eq_ignore_ascii_case("none")
        {
            return OriginDecision::Reject("Cross-site requests without Origin are not allowed");
        }
        return OriginDecision::Allow;
    };

    if scene_read && raw_origin == "null" {
        return OriginDecision::Allow;
    }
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

/// Key identifying a cached live quota window (`(harness_id, window_key)`).
type PlanQuotaKey = (flow_contracts::HarnessId, String);
/// Cached live quota sample alongside its UTC millisecond probe timestamp.
type PlanQuotaValue = (flow_contracts::PlanWindowSample, i64);
/// Map of cached live quota windows by harness and window key.
type PlanQuotaMap = BTreeMap<PlanQuotaKey, PlanQuotaValue>;
/// Flattened live quota reading `(harness_id, sample, read_at_utc_ms)`.
pub type PlanQuotaEntry = (
    flow_contracts::HarnessId,
    flow_contracts::PlanWindowSample,
    i64,
);

/// In-memory cache of live plan quota windows probed directly from installed CLIs at boot
/// warm-up, on `POST /api/plans/refresh`, or on the production background timer. `GET /api/plans`
/// reads this cache without ever starting a process.
#[derive(Clone, Default)]
pub struct PlanQuotaCache {
    windows: Arc<std::sync::RwLock<PlanQuotaMap>>,
    refresh_lock: Arc<tokio::sync::Mutex<()>>,
}

impl PlanQuotaCache {
    /// Merges newly probed plan windows into the cache, keeping the freshest reading per
    /// `(harness_id, window_key)`. Returns `true` when at least one entry changed or was added.
    pub fn merge(&self, entries: impl IntoIterator<Item = PlanQuotaEntry>) -> bool {
        let mut guard = crate::lock::write_rwlock(&self.windows);
        let mut changed = false;
        for (harness_id, sample, read_at) in entries {
            let key = (harness_id, sample.window_key.clone());
            let should_write = match guard.get(&key) {
                None => true,
                Some((_, existing_at)) => read_at >= *existing_at,
            };
            if should_write {
                guard.insert(key, (sample, read_at));
                changed = true;
            }
        }
        changed
    }

    /// Returns a point-in-time snapshot of all cached live quota readings.
    #[must_use]
    pub fn snapshot(&self) -> Vec<PlanQuotaEntry> {
        let guard = crate::lock::read_rwlock(&self.windows);
        guard
            .iter()
            .map(|((harness_id, _), (sample, read_at))| {
                (harness_id.clone(), sample.clone(), *read_at)
            })
            .collect()
    }

    /// Serializes live quota refreshes so concurrent `POST /api/plans/refresh` calls coalesce
    /// instead of stampeding local CLIs.
    pub async fn lock_refresh(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.refresh_lock.lock().await
    }
}

/// Single daemon-owned cache of detected CLI harnesses (and live probed plan quotas) so GET
/// endpoints never spawn probes.
#[derive(Clone)]
pub struct HarnessDetectionCache {
    detections: Arc<watch::Sender<Option<Vec<HarnessDetection>>>>,
    quota_cache: PlanQuotaCache,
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
            quota_cache: PlanQuotaCache::default(),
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

    /// Spawns the full daemon-boot warm-up: detects installed CLIs, discovers their live models
    /// into `harness_registry`, seeds live plan quota windows into [`Self::quota_cache`], and
    /// only then unblocks [`Self::get`].
    #[must_use]
    pub fn spawn_warmup_full(
        detector: Arc<dyn CliProviderDetector>,
        harness_registry: Arc<dyn HarnessRegistry>,
        shutdown: CancellationToken,
    ) -> Self {
        let (tx, _) = watch::channel(None);
        let quota_cache = PlanQuotaCache::default();
        let cache = Self {
            detections: Arc::new(tx),
            quota_cache: quota_cache.clone(),
        };
        let guard = WarmupSlotGuard(Arc::clone(&cache.detections));
        tokio::spawn(async move {
            let batch = tokio::select! {
                () = shutdown.cancelled() => return,
                found = detector.detect_full() => found,
            };
            if !batch.discovered_models.is_empty() {
                harness_registry.set_discovered_models(batch.discovered_models);
            }
            if !batch.plan_windows.is_empty() {
                let _ = quota_cache.merge(batch.plan_windows);
            }
            guard.fill_if_empty(batch.detections);
        });
        cache
    }

    /// Live CLI-probed plan quota cache populated during boot warm-up and explicit/periodic
    /// quota refreshes.
    #[must_use]
    pub fn quota_cache(&self) -> &PlanQuotaCache {
        &self.quota_cache
    }

    /// Returns the last cached detection list, waiting only while the boot warm-up is in flight.
    pub async fn get(&self) -> Vec<HarnessDetection> {
        let mut rx = self.detections.subscribe();
        let _ = rx.wait_for(Option::is_some).await;
        rx.borrow().clone().unwrap_or_default()
    }

    /// The program `harness_id` runs as ([`flow_engine::detected_binary`]): `None` when
    /// detection did not find it installed, and then nothing may start it.
    pub async fn binary(&self, harness_id: &flow_contracts::HarnessId) -> Option<PathBuf> {
        flow_engine::detected_binary(&self.get().await, harness_id)
    }

    /// Replaces the cached detection list after an explicit `POST /api/harnesses/refresh`.
    pub fn set(&self, detections: Vec<HarnessDetection>) {
        self.detections.send_replace(Some(detections));
    }
}

async fn reject_builder_tokens_outside_mcp(req: Request<Body>, next: Next) -> Response {
    let path = req.uri().path();
    let run_ticket_allowed = (path == crate::mcp_routes::MCP_PATH
        || path == crate::coordinator_tools::COORDINATOR_MCP_PATH
        || path == crate::plugin_host_api::PLUGIN_HOST_PATH)
        && !req.headers().contains_key("x-builder-token");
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
    /// CLI limit holds, their probes and the invocations waiting for them.
    pub limit_holds: crate::limit_holds::LimitHoldScheduler,
    /// One driver task per active session.
    pub session_drivers: crate::session_driver::SessionDrivers,
    /// The parts the emergency stop halts, and the app-wide hold on triggers.
    pub emergency_stop: Arc<crate::emergency_stop::EmergencyStopCoordinator>,
    /// The daemon-wide places to run agent processes, under the live concurrency caps.
    pub concurrency: Arc<crate::concurrency_pool::GlobalConcurrencyPool>,
    /// Held by every write of `settings.json`, so concurrent read-modify-writes cannot lose one.
    pub settings_writes: Arc<tokio::sync::Mutex<()>>,
    /// What the trigger ticks keep between them: schedules looked at, files settling, queues.
    pub triggers: Arc<crate::triggers_service::TriggerService>,
    /// The Git commit identities read so far, in memory only (IDENTITY-02).
    pub git_identity: crate::git_identity_cache::GitIdentityCache,
    /// Active command preview process trees and static preview opener (FTR-PREVIEW).
    pub previews: Arc<crate::preview_manager::PreviewManager>,
    /// `DaemonConfig::plugin_clone_dir`.
    pub plugin_clone_dir: PathBuf,
    /// The run environment catalog in effect and the warnings found at start, both read once
    /// at start (`env_policy`).
    pub environment: Arc<crate::env_policy::StartupEnvironment>,
    /// The one watch over "Needs you" that keeps every open tab current, in memory only.
    pub attention: Arc<crate::attention_watch::AttentionWatch>,
    /// Whoever answers session chat messages: the coordinator's responder. Production sets its
    /// maker once, at start; only tests clear or replace it. With none, a message is stored and
    /// nobody is asked (`dispatched: false`). The slot holds a maker and never a responder: a
    /// responder holds this state, and a state that held its own responder would never be
    /// dropped (its data folder would stay locked after a stop).
    pub chat_dispatch: Arc<std::sync::RwLock<Option<ChatDispatchMaker>>>,
    /// The Git version read at start and the launcher's stop request (`diagnostics`).
    pub install: Arc<crate::diagnostics::InstallState>,
    /// The plugin host API's memory: live tickets and open run batches (D-093).
    pub plugin_host: Arc<crate::plugin_host_api::PluginHost>,
    /// Live effective theme application icon watcher and OS-sync deduplication state.
    pub theme_icon: Arc<crate::themes_routes::ThemeIconWatch>,
}

/// Builds the chat responder from the state it works on, at each use.
pub type ChatDispatchMaker =
    Arc<dyn Fn(&AppState) -> Arc<dyn flow_contracts::ChatDispatchHook> + Send + Sync>;

impl AppState {
    /// The registered chat responder, if any.
    #[must_use]
    pub fn chat_dispatch_hook(&self) -> Option<Arc<dyn flow_contracts::ChatDispatchHook>> {
        let make = crate::lock::read_rwlock(&self.chat_dispatch).clone();
        make.map(|make| make(self))
    }

    /// Whether a chat responder is registered: reads the slot, builds nothing.
    #[must_use]
    pub fn has_chat_dispatch(&self) -> bool {
        crate::lock::read_rwlock(&self.chat_dispatch).is_some()
    }

    /// Registers `hook` as the chat responder in place of the one before (`None`: nobody); for
    /// tests only. The hook must not hold this state: the maker built here keeps it, which
    /// would bring back a state that holds itself. A hook that needs the state goes through
    /// [`Self::set_chat_dispatch_maker`].
    pub fn set_chat_dispatch(&self, hook: Option<Arc<dyn flow_contracts::ChatDispatchHook>>) {
        self.set_chat_dispatch_maker(
            hook.map(|hook| -> ChatDispatchMaker { Arc::new(move |_| Arc::clone(&hook)) }),
        );
    }

    /// Registers what builds the chat responder from this state (`None`: nobody).
    pub fn set_chat_dispatch_maker(&self, make: Option<ChatDispatchMaker>) {
        *crate::lock::write_rwlock(&self.chat_dispatch) = make;
    }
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
        .route("/runs/{id}/ws", get(ws_run_events))
        .route("/runs/{id}/events", get(ws_run_events))
        .route("/assets/{hash}", get(get_asset))
        .merge(spec002_router())
        .merge(crate::git_identity_routes::git_identity_router())
        .merge(crate::delivery_routes::delivery_router())
        .merge(crate::delivery_tools::delivery_tools_router())
        .merge(crate::subflow_routes::subflow_router())
        .merge(crate::session_pipeline_routes::session_pipeline_router())
        .merge(crate::handovers_routes::handovers_router())
        .merge(crate::change_sets_routes::change_sets_router())
        .merge(crate::card_reviews_routes::card_reviews_router())
        .merge(crate::card_comments_routes::card_comments_router())
        .merge(crate::step_comments_routes::step_comments_router())
        .merge(crate::test_results_db::test_results_router())
        .merge(crate::session_export::session_export_router())
        .merge(crate::media_routes::media_router())
        .merge(crate::diff_routes::diff_router())
        .merge(crate::preview_routes::preview_router())
        .merge(crate::timeline_routes::timeline_router())
        .merge(crate::session_summary_routes::session_summary_router())
        .merge(crate::dashboard_routes::project_dashboard_router())
        .merge(crate::dashboard_routes::activity_calendar_router())
        .merge(crate::ws_routes::watch_router())
        .merge(crate::search_routes::search_router())
        .merge(crate::usage_routes::usage_router())
        .merge(crate::plans_routes::plans_router())
        .merge(crate::consumption_routes::consumption_router())
        .merge(crate::retention::retention_router())
        .merge(harness_templates_router())
        .merge(flow_configs_router())
        .merge(crate::flow_tree_routes::flow_tree_router())
        .merge(code_routes_router())
        .merge(crate::code_node_views::code_node_views_router())
        .merge(fs_browse_router())
        .merge(sessions_router())
        .merge(crate::attention_routes::attention_router())
        .merge(crate::dashboard_routes::dashboard_router())
        .merge(crate::estimate_routes::estimate_router())
        .merge(crate::examples::examples_router())
        .merge(settings_router())
        .merge(crate::settings_portable::settings_portable_router())
        .merge(crate::backup_routes::backup_router())
        .merge(crate::preferences_routes::preferences_router())
        .merge(crate::recovery::recovery_router())
        .merge(crate::emergency_stop::emergency_stop_router())
        .merge(crate::triggers_routes::triggers_router())
        .merge(crate::concurrency_pool::concurrency_router())
        .merge(crate::git_init_routes::git_init_router())
        .merge(local_models_router())
        .merge(crate::catalog_routes::catalog_router())
        .merge(avatar_router())
        .merge(crate::asset_upload_routes::asset_upload_router())
        .merge(trial_router())
        .merge(custom_agents_router())
        .merge(history_router())
        .merge(crate::agent_cards_routes::agent_cards_router())
        .merge(crate::overrides_routes::overrides_router())
        .merge(crate::library_routes::library_router())
        .merge(crate::plugins_routes::plugins_router())
        .merge(crate::themes_routes::themes_router())
        .merge(crate::languages_routes::languages_router())
        .merge(crate::plugin_host_routes::plugin_host_router())
        .merge(crate::plugin_host_api::plugin_host_api_router())
        .merge(builder_mcp_router())
        .merge(builder_router())
        .merge(crate::artifacts_routes::artifacts_router())
        .merge(crate::art_direction_routes::art_direction_router())
        .merge(crate::asset_templates::asset_templates_router())
        .merge(crate::picture_requests_routes::picture_requests_router())
        .merge(crate::asset_catalog_routes::asset_catalog_router())
        .merge(crate::scene_routes::scene_router())
        .merge(crate::chat_routes::chat_router())
        .merge(crate::questions_routes::questions_router())
        .merge(crate::coordinator_tools::coordinator_tools_router())
        .merge(crate::coordinator_settings::coordinator_settings_router())
        .merge(crate::mcp_routes::tool_calls_router())
        .merge(crate::invocations_routes::invocations_router())
        .merge(crate::inside_routes::inside_router())
        .merge(crate::process_command_routes::process_command_router())
        .merge(crate::conversations_routes::conversations_router())
        .merge(crate::limits_routes::limits_router())
        .merge(crate::session_ws_routes::session_ws_router())
        .merge(crate::disclaimer::disclaimer_router())
        .merge(crate::definition_updates::definition_updates_router())
        .merge(crate::diagnostics::install_router())
        .merge(crate::platform_routes::platform_router())
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            crate::disclaimer::launch_gate,
        ))
        // Every API route, the plugins' module routes too, by what it answered.
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            crate::attention_watch::poke_after_write,
        ))
        .fallback(api_not_found)
        .with_state(state.clone());

    let mut router = Router::new()
        .nest("/api", api_router)
        .merge(crate::mcp_routes::mcp_router().with_state(state.clone()))
        .merge(crate::ws_routes::ws_router().with_state(state));

    if let Some(dir) = static_dir
        && dir.exists()
    {
        let index_html = dir.join("index.html");
        let spa_service = ServeDir::new(dir).fallback(ServeFile::new(index_html));
        let spa_router = Router::new()
            .fallback_service(spa_service)
            .layer(middleware::map_response(set_app_csp_header));
        router = router.fallback_service(spa_router);
    }

    // CORS answers only an Origin the boundary itself allows (never `*`, never mirrored), and
    // never the opaque `null` a scene's page sends, so no other page can read a scene's bytes.
    let cors_policy = origin_policy.clone();
    let cors = CorsLayer::new()
        .allow_origin(AllowOrigin::predicate(move |origin, parts| {
            origin.as_bytes() != b"null"
                && evaluate_request_headers(&parts.method, &parts.uri, &parts.headers, &cors_policy)
                    == OriginDecision::Allow
        }))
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

/// `GET /api/health`: `status` is `ok` while the daemon answers, with the warnings found at
/// start (none listed when there are none), the daemon's version and its clock.
async fn health_check(State(state): State<AppState>) -> Json<flow_contracts::DaemonHealth> {
    Json(flow_contracts::DaemonHealth {
        status: "ok".to_owned(),
        startup_warnings: state.environment.warnings.clone(),
        version: Some(env!("CARGO_PKG_VERSION").to_owned()),
        server_time_utc_ms: Some(flow_contracts::now_utc_ms()),
    })
}

#[derive(Debug, Deserialize)]
struct ListFlowsQuery {
    #[serde(default)]
    include_archived: bool,
}

/// The flows; an archived one only with `include_archived=true`.
async fn list_flows(
    State(state): State<AppState>,
    Query(query): Query<ListFlowsQuery>,
) -> Result<Json<Vec<FlowSummary>>, DaemonError> {
    let mut summaries = state.db.list_flows().await?;
    summaries.retain(|f| query.include_archived || f.archived_at_utc_ms.is_none());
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

    let data_dir = state.data_dir.clone();
    let flow_ids: Vec<FlowId> = summaries.iter().map(|s| s.id.clone()).collect();
    let version_ids = tokio::task::spawn_blocking(move || {
        flow_ids
            .into_iter()
            .map(|id| {
                let rev = flow_history_dir(&data_dir, &id)
                    .ok()
                    .map_or(0, |dir| current_revision(&dir));
                if rev > 0 {
                    Some(format!("v{rev}"))
                } else if flow_config_path(&data_dir, &id).is_file() {
                    Some("v1".to_owned())
                } else {
                    None
                }
            })
            .collect::<Vec<_>>()
    })
    .await
    .map_err(|err| DaemonError::Internal(format!("flow version lookup task failed: {err}")))?;

    for (summary, version_id) in summaries.iter_mut().zip(version_ids) {
        summary.current_version_id = version_id;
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
    let mut graph = parse_create_flow_payload(&raw_value)?;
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
    // What the flow each flow step runs takes and returns, at the version it is pinned to.
    let mut interfaces = BTreeMap::new();
    for node in &graph.nodes {
        if let flow_contracts::NodeKind::SubFlow {
            flow_id,
            pinned_version,
            ..
        } = &node.kind
        {
            let at = (flow_id.clone(), *pinned_version);
            let flow = crate::flow_configs::load_flow_at(&state.db, &state.data_dir, &at).await?;
            interfaces.insert(at, flow.and_then(|f| f.interface).map(|i| *i));
        }
    }
    let interface_of = |id: &FlowId, at: Option<std::num::NonZeroU32>| {
        interfaces.get(&(id.clone(), at)).cloned().flatten()
    };
    Ok(Json(flow_engine::build_flow_overview(
        &graph,
        &interface_of,
    )))
}

async fn get_flow(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<(HeaderMap, Json<FlowGraph>), DaemonError> {
    let flow_id = FlowId::new(id);
    match state.db.get_flow(&flow_id).await? {
        Some(graph) => {
            let rev =
                flow_history_dir(&state.data_dir, &flow_id).map_or(0, |dir| current_revision(&dir));
            Ok((etag_header(rev), Json(graph)))
        }
        None => Err(DaemonError::NotFound(format!("flow '{flow_id}' not found"))),
    }
}

async fn put_flow(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
    Json(flow_contracts::UpdateFlowRequest { mut graph, origin }): Json<
        flow_contracts::UpdateFlowRequest,
    >,
) -> Result<Response, DaemonError> {
    if let Some(err) = crate::definition_history::wire_origin_error(origin.as_ref()) {
        return Err(err.into());
    }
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

    let (graph, rev) = save_flow_update(&state, graph, origin).await?;
    Ok((etag_header(rev), Json(graph)).into_response())
}

/// Saves a changed flow as `PUT /api/flows/{id}` does: validated (secret scan included), file
/// first, then its version labelled with `origin`. The caller holds the definition write lock and
/// has checked `If-Match`.
pub(crate) async fn save_flow_update(
    state: &AppState,
    graph: FlowGraph,
    origin: Option<flow_contracts::VersionOrigin>,
) -> Result<(FlowGraph, u32), DaemonError> {
    validate_flow_for_write(&graph)?;
    let graph = flow_engine::authored_graph(graph);
    let rev = crate::flow_configs::persist_flow_file_with_settings(
        &state.db,
        &state.data_dir,
        &graph,
        None,
        None,
        origin,
    )
    .await?;
    Ok((graph, rev))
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
            flow: Box::new(flow),
            workspace_root,
            session: None,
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
        // The disclaimer refusal keeps its 409 and code.
        Err(StartRunError::Spec002(refused))
            if refused.0.status == StatusCode::CONFLICT.as_u16() =>
        {
            Ok(refused.into_response())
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

async fn cancel_run(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<CancelRunResponse>, DaemonError> {
    let run_id = RunId::new(id);
    // A flow step of the run stops the session inside it waits for, with what runs inside that.
    let subflows = state
        .run_manager
        .subflows
        .get()
        .and_then(std::sync::Weak::upgrade);
    let inside = subflows.map_or_default(|s| s.waited_by(&run_id));
    let response = state.run_manager.cancel_run(&run_id).await?;
    for (store, child) in &inside {
        Box::pin(crate::sessions_routes::stop_with_parent(
            &state, store, child,
        ))
        .await;
    }
    Ok(Json(response))
}

#[derive(Clone, Copy, Debug, Default, Deserialize)]
pub(crate) struct RunEventsQuery {
    #[serde(default)]
    pub(crate) since_seq: u64,
}

/// What one event socket streams: the stored events matching `filter`, closing cleanly after
/// the first event `is_terminal` accepts. `label` names the stream in logs.
pub(crate) struct EventScope {
    pub(crate) filter: EventFilter,
    pub(crate) label: String,
    pub(crate) is_terminal: fn(&StoredEvent) -> bool,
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

    let scope = EventScope {
        label: format!("run {run_id}"),
        filter: EventFilter {
            session_id: None,
            run_id: Some(run_id),
        },
        is_terminal: is_terminal_stored_run_event,
    };
    Ok(ws.on_upgrade(move |socket| {
        stream_stored_events(socket, scope, query.since_seq, subscription)
    }))
}

/// Replays the stored events of `scope` after `since_seq`, then streams live ones from the
/// subscription (taken before the replay watermark is read) without repeating a `seq`.
pub(crate) async fn stream_stored_events(
    socket: WebSocket,
    scope: EventScope,
    since_seq: u64,
    mut subscription: RunSubscription,
) {
    let (mut ws_tx, mut ws_rx) = socket.split();
    let EventScope {
        filter,
        label,
        is_terminal,
    } = scope;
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
                tracing::warn!(scope = %label, error = %err, "failed to read event store watermark");
                break 'stream None;
            }
        };

        match drain_stored_events(
            &mut ws_tx,
            &subscription.event_store,
            &filter,
            &mut last_sent_seq,
            Some(watermark),
            is_terminal,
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
                        tracing::debug!(scope = %label, error = %err, "websocket client read error");
                        break 'stream None;
                    }
                },
                recv_res = subscription.broadcast_rx.recv() => match recv_res {
                    Ok(stored) => {
                        if stored.seq <= last_sent_seq || !event_matches_filter(&stored, &filter) {
                            continue;
                        }
                        last_sent_seq = stored.seq;
                        if !send_stored_event_frame(&mut ws_tx, &stored).await {
                            break 'stream None;
                        }
                        if is_terminal(&stored) {
                            break 'stream Some(false);
                        }
                    }
                    Err(RecvError::Lagged(skipped)) => {
                        tracing::warn!(scope = %label, skipped, "websocket subscriber lagged; catching up from store");
                        match drain_stored_events(&mut ws_tx, &subscription.event_store, &filter, &mut last_sent_seq, None, is_terminal).await {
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
            is_terminal,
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
    is_terminal: fn(&StoredEvent) -> bool,
) -> Option<bool>
where
    S: SinkExt<Message, Error = axum::Error> + Unpin,
{
    if filter.run_id.is_none() && filter.session_id.is_none() {
        return Some(false);
    }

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
                tracing::warn!(scope = ?filter, error = %err, "failed to replay stored events");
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
            if !send_stored_event_frame(ws_tx, &stored).await {
                return None;
            }
            if is_terminal(&stored) {
                return Some(true);
            }
        }
        if u32::try_from(batch_len).unwrap_or(u32::MAX) < REPLAY_PAGE_LIMIT {
            return Some(false);
        }
    }
}

async fn send_stored_event_frame<S>(ws_tx: &mut S, event: &StoredEvent) -> bool
where
    S: SinkExt<Message, Error = axum::Error> + Unpin,
{
    match serde_json::to_string(event) {
        Ok(json) => ws_tx.send(Message::Text(json.into())).await.is_ok(),
        Err(err) => {
            tracing::error!(seq = event.seq, error = %err, "failed to serialize StoredEvent for websocket");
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

        let mime = metadata.as_ref().map_or("", |m| m.mime.as_str());
        if let Ok(content_type) = HeaderValue::from_str(mime)
            && !mime.is_empty()
        {
            response
                .headers_mut()
                .insert(header::CONTENT_TYPE, content_type);
        }
        // Same hardening as artifacts: nothing served here may run script on this origin.
        let headers = response.headers_mut();
        headers.insert(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        );
        headers.insert(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static("sandbox"),
        );
        if flow_engine::passive_mime(mime).is_none() {
            headers.insert(
                header::CONTENT_DISPOSITION,
                HeaderValue::from_static("attachment"),
            );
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
        use crate::coordinator_tools::COORDINATOR_MCP_PATH;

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
                "same-site GET theme asset link without Origin",
                Method::GET,
                "/api/themes/kiln/assets/0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef.png",
                Some("127.0.0.1:8421"),
                None,
                Some("same-site"),
                false,
                true,
            ),
            (
                "same-site GET theme compiled without Origin is blocked",
                Method::GET,
                "/api/themes/kiln/compiled",
                Some("127.0.0.1:8421"),
                None,
                Some("same-site"),
                false,
                false,
            ),
            (
                "same-site GET theme asset with bad extension without Origin is blocked",
                Method::GET,
                "/api/themes/kiln/assets/0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef.html",
                Some("127.0.0.1:8421"),
                None,
                Some("same-site"),
                false,
                false,
            ),
            (
                "same-site GET theme raw CSS without Origin",
                Method::GET,
                "/api/themes/kiln/raw/0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef.css",
                Some("127.0.0.1:8421"),
                None,
                Some("same-site"),
                false,
                true,
            ),
            (
                "same-site GET theme raw CSS with bad extension without Origin is blocked",
                Method::GET,
                "/api/themes/kiln/raw/0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef.html",
                Some("127.0.0.1:8421"),
                None,
                Some("same-site"),
                false,
                false,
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
                "CLI bridge POST to the chat's tool server without Origin",
                Method::POST,
                COORDINATOR_MCP_PATH,
                Some("127.0.0.1:8421"),
                None,
                None,
                false,
                true,
            ),
            (
                "cross-site POST to the chat's tool server without Origin",
                Method::POST,
                COORDINATOR_MCP_PATH,
                Some("127.0.0.1:8421"),
                None,
                Some("cross-site"),
                false,
                false,
            ),
            (
                "PUT to the chat's tool server without Origin",
                Method::PUT,
                COORDINATOR_MCP_PATH,
                Some("127.0.0.1:8421"),
                None,
                None,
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
