#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! The computer's own services as the daemon uses them (FTR-PLATFORM): what this OS provides,
//! the keep-awake guard that running sessions share, desktop notifications, and opening a
//! folder or a local address with the user's apps. The one preference is the
//! `keep_awake_while_running` key of the app settings file; nothing else is stored.

use std::{
    net::IpAddr,
    path::Path,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use axum::{
    Json, Router,
    extract::State,
    http::StatusCode,
    routing::{get, post},
};
use flow_contracts::{
    AppSettings, AttentionKind, CapabilityAvailability, DesktopNotification, KeepAwakeGuard,
    KeepAwakeStatus, NotificationKind, NotificationPreferences, OpenOutcome, OpenRequest,
    PlatformCapabilities, PlatformCapability, PlatformServices, UpdateKeepAwakeRequest,
};
use serde_json::json;

use crate::{attention_watch::AttentionWatch, error::Spec002ApiError, routes::AppState, settings};

/// What the sessions and the routes share of the platform: its services, the preferences in
/// effect and the one keep-awake guard, held while a session runs and the user asked for it.
pub struct PlatformHub {
    services: Arc<dyn PlatformServices>,
    /// Told when a notification can show in the browser only: every open tab reads "Needs
    /// you" again and its own notifier shows what is new.
    attention: Arc<AttentionWatch>,
    inner: Mutex<HubState>,
}

#[derive(Default)]
struct HubState {
    keep_awake: bool,
    notifications: Option<NotificationPreferences>,
    /// Running sessions holding the computer awake.
    holders: usize,
    guard: Option<Box<dyn KeepAwakeGuard>>,
}

/// How a notification went out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Notified {
    /// The user's notification preferences leave this kind out.
    Off,
    Desktop,
    /// This computer shows notifications in the browser only (or the desktop one failed).
    BrowserOnly,
}

impl Default for PlatformHub {
    /// Over [`flow_harnesses::FakePlatformServices`]: a state a test builds by hand reaches no
    /// service of the OS.
    fn default() -> Self {
        let fake = flow_harnesses::FakePlatformServices::new();
        Self::new(Arc::new(fake), Arc::default())
    }
}

impl PlatformHub {
    #[must_use]
    pub fn new(services: Arc<dyn PlatformServices>, attention: Arc<AttentionWatch>) -> Self {
        Self {
            services,
            attention,
            inner: Mutex::default(),
        }
    }

    #[must_use]
    pub fn services(&self) -> &Arc<dyn PlatformServices> {
        &self.services
    }

    fn lock(&self) -> MutexGuard<'_, HubState> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Puts the keep-awake and notification preferences of `settings` into effect: turning
    /// keep-awake off lets the computer sleep at once.
    pub fn apply_settings(&self, settings: &AppSettings) {
        self.change(|s| {
            s.keep_awake = settings.keep_awake_while_running == Some(true);
            s.notifications.clone_from(&settings.notifications);
        });
    }

    /// One running session's share of the keep-awake guard, until it is dropped.
    #[must_use]
    pub fn hold(self: &Arc<Self>) -> AwakeHold {
        self.change(|s| s.holders += 1);
        AwakeHold(Arc::clone(self))
    }

    /// Whether the computer is kept awake now.
    #[must_use]
    pub fn held(&self) -> bool {
        self.lock().guard.is_some()
    }

    fn change(&self, edit: impl FnOnce(&mut HubState)) {
        let mut s = self.lock();
        edit(&mut s);
        if !s.keep_awake || s.holders == 0 {
            s.guard = None;
        } else if s.guard.is_none() {
            match self.services.keep_awake() {
                Ok(guard) => s.guard = Some(guard),
                Err(err) => tracing::warn!(error = %err, "the computer cannot be kept awake"),
            }
        }
    }

    /// How far this computer provides `capability`.
    #[must_use]
    pub fn availability(&self, capability: PlatformCapability) -> CapabilityAvailability {
        let reports = self.services.capabilities().capabilities.into_iter();
        let found = reports.into_iter().find(|r| r.capability == capability);
        found.map_or_else(
            || CapabilityAvailability::Unsupported {
                manual_guidance: format!("{capability:?} is not provided on this computer"),
            },
            |r| r.availability,
        )
    }

    /// Tells the user that something of `kind` needs them: on the desktop when this computer
    /// can, else in the browser, as the user's notification preferences allow.
    pub fn notify_attention(&self, kind: AttentionKind, text: &str) -> Notified {
        let kind = if kind == AttentionKind::QuotaExhausted {
            NotificationKind::QuotaExhausted
        } else {
            NotificationKind::NeedsYou
        };
        let prefs = self.lock().notifications.clone().unwrap_or_default();
        let wanted = prefs
            .kinds
            .as_ref()
            .is_none_or(|kinds| kinds.contains(&kind));
        if prefs.enabled != Some(true) || !wanted {
            return Notified::Off;
        }
        let notification = DesktopNotification {
            kind,
            title: "Needs you".to_owned(),
            body: flow_engine::mask_secrets(text).into_owned(),
        };
        let native = self.availability(PlatformCapability::Notifications)
            == CapabilityAvailability::Supported;
        let sent = native && {
            let sent = self.services.send_notification(&notification);
            sent.inspect_err(|err| tracing::warn!(error = %err, "no desktop notification"))
                .is_ok()
        };
        if sent {
            Notified::Desktop
        } else {
            self.attention.poke();
            Notified::BrowserOnly
        }
    }
}

/// A running session's share of the keep-awake guard; dropping it gives the share back.
pub struct AwakeHold(Arc<PlatformHub>);

impl Drop for AwakeHold {
    fn drop(&mut self) {
        self.0.change(|s| s.holders = s.holders.saturating_sub(1));
    }
}

impl AppState {
    /// The platform services and the keep-awake guard of this daemon.
    #[must_use]
    pub fn platform(&self) -> &Arc<PlatformHub> {
        self.session_drivers.platform()
    }
}

/// The platform routes (nested under `/api`), behind the same Origin check as every route.
pub fn platform_router() -> Router<AppState> {
    Router::new()
        .route("/platform/capabilities", get(capabilities))
        .route(
            "/platform/preferences",
            get(get_preferences).patch(patch_preferences),
        )
        .route("/platform/open", post(open))
}

async fn capabilities(State(state): State<AppState>) -> Json<PlatformCapabilities> {
    Json(state.platform().services().capabilities())
}

async fn keep_awake_status(state: &AppState) -> Result<KeepAwakeStatus, Spec002ApiError> {
    let settings = settings::read_user_settings(&state.data_dir).await?;
    let hub = state.platform();
    Ok(KeepAwakeStatus {
        while_running: settings.keep_awake_while_running == Some(true),
        held: hub.held(),
        availability: hub.availability(PlatformCapability::KeepAwake),
    })
}

async fn get_preferences(
    State(state): State<AppState>,
) -> Result<Json<KeepAwakeStatus>, Spec002ApiError> {
    keep_awake_status(&state).await.map(Json)
}

/// Sets `keep_awake_while_running` in the app settings file, every other key kept.
async fn patch_preferences(
    State(state): State<AppState>,
    Json(req): Json<UpdateKeepAwakeRequest>,
) -> Result<Json<KeepAwakeStatus>, Spec002ApiError> {
    {
        let _writing = state.settings_writes.lock().await;
        let patch = json!({ "keep_awake_while_running": req.while_running });
        settings::patch_settings_locked(&state, patch)
            .await
            .map(drop)?;
    }
    keep_awake_status(&state).await.map(Json)
}

/// Opens the app's data folder, a project folder (or what is inside them) or a loopback
/// address; anything else is refused (403).
async fn open(
    State(state): State<AppState>,
    Json(req): Json<OpenRequest>,
) -> Result<Json<OpenOutcome>, Spec002ApiError> {
    let allowed = match &req {
        OpenRequest::Path { path } => path_allowed(&state, path).await?,
        OpenRequest::Url { url } => is_loopback_url(url),
    };
    if !allowed {
        return Err(Spec002ApiError::new(
            StatusCode::FORBIDDEN,
            "Only the app's data folder, a project folder or a local address can be opened.",
            Vec::new(),
        ));
    }
    let services = Arc::clone(state.platform().services());
    let opened = tokio::task::spawn_blocking(move || services.open(&req)).await;
    opened
        .map(Json)
        .map_err(|err| Spec002ApiError::internal(format!("opening failed: {err}")))
}

async fn path_allowed(state: &AppState, path: &Path) -> Result<bool, Spec002ApiError> {
    let Ok(path) = tokio::fs::canonicalize(path).await else {
        return Ok(false);
    };
    let mut roots = vec![state.data_dir.clone()];
    roots.extend(
        state
            .db
            .list_workspaces()
            .await?
            .into_iter()
            .map(|w| w.root_path),
    );
    for root in roots {
        if tokio::fs::canonicalize(&root)
            .await
            .is_ok_and(|root| path.starts_with(root))
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether `url` is an `http(s)` address on this computer's loopback, with no user part.
fn is_loopback_url(url: &str) -> bool {
    let Some(rest) = (url.strip_prefix("http://")).or_else(|| url.strip_prefix("https://")) else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host = match authority.strip_prefix('[') {
        Some(v6) => v6.split_once(']').map_or("", |(host, _)| host),
        None => authority
            .split_once(':')
            .map_or(authority, |(host, _)| host),
    };
    !authority.contains('@')
        && (host.eq_ignore_ascii_case("localhost")
            || host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback()))
}
