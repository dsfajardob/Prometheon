//! The computer's own services as the daemon uses them (FTR-PLATFORM): what this OS provides,
//! the keep-awake guard that running sessions share, desktop notifications, and opening a
//! folder or a local address with the user's apps. The one preference is the
//! `keep_awake_while_running` key of the app settings file; nothing else is stored.

use std::{
    collections::{BTreeSet, VecDeque},
    net::IpAddr,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
};

use axum::{
    Json, Router,
    extract::State,
    http::{StatusCode, Uri},
    routing::{get, post},
};
use flow_contracts::{
    AppSettings, AttentionKind, CapabilityAvailability, DesktopNotification, KeepAwakeGuard,
    KeepAwakeStatus, NotificationKind, NotificationPreferences, OpenOutcome, OpenRequest,
    PlatformCapabilities, PlatformCapability, PlatformServices, SessionId, SessionStatus,
    UpdateKeepAwakeRequest,
};
use flow_harnesses::platform::paths;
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
    icon_sync: Mutex<IconSyncQueue>,
    icon_sync_idle: tokio::sync::Notify,
}

#[derive(Default)]
struct IconSyncQueue {
    running: bool,
    pending: VecDeque<Option<PathBuf>>,
}

#[derive(Default)]
struct HubState {
    keep_awake: bool,
    notifications: Option<NotificationPreferences>,
    /// The sessions holding the computer awake.
    holders: BTreeSet<SessionId>,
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
    /// A tab watches "Needs you" and shows it there: never twice on the desktop.
    InTab,
}

/// Over [`flow_harnesses::FakePlatformServices`], for tests only: a state a test builds by hand
/// reaches no service of the OS, and no release build can ship a hub that notifies nobody.
#[cfg(any(test, feature = "test-support"))]
impl Default for PlatformHub {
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
            icon_sync: Mutex::default(),
            icon_sync_idle: tokio::sync::Notify::new(),
        }
    }

    #[must_use]
    pub fn services(&self) -> &Arc<dyn PlatformServices> {
        &self.services
    }

    fn lock(&self) -> MutexGuard<'_, HubState> {
        crate::lock::lock_mutex(&self.inner)
    }

    /// Puts the keep-awake and notification preferences of `settings` into effect: turning
    /// keep-awake off lets the computer sleep at once.
    pub fn apply_settings(&self, settings: &AppSettings) {
        self.change(|s| {
            s.keep_awake = settings.keep_awake_while_running == Some(true);
            s.notifications.clone_from(&settings.notifications);
        });
    }

    /// Whether session `sid` holds its share of the keep-awake guard: while work is in flight
    /// or its status says it is still going ([`keeps_awake`]). Idempotent; a session that
    /// holds nothing takes no guard.
    pub fn hold_for(&self, sid: &SessionId, holds: bool) {
        self.change(|s| {
            if holds {
                s.holders.insert(sid.clone());
            } else {
                s.holders.remove(sid);
            }
        });
    }

    /// Whether the computer is kept awake now.
    #[must_use]
    pub fn held(&self) -> bool {
        self.lock().guard.is_some()
    }

    fn change(&self, edit: impl FnOnce(&mut HubState)) {
        let (released, need_guard) = {
            let mut s = self.lock();
            edit(&mut s);
            if !s.keep_awake || s.holders.is_empty() {
                (s.guard.take(), false)
            } else {
                (None, s.guard.is_none())
            }
        };
        if let Some(old_guard) = released {
            drop_keep_awake_guard(old_guard);
        }
        if need_guard {
            match self.services.keep_awake() {
                Ok(new_guard) => {
                    let surplus = {
                        let mut s = self.lock();
                        if s.keep_awake && !s.holders.is_empty() && s.guard.is_none() {
                            s.guard = Some(new_guard);
                            None
                        } else {
                            Some(new_guard)
                        }
                    };
                    if let Some(extra) = surplus {
                        drop_keep_awake_guard(extra);
                    }
                }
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

    /// Tells the user that something of `kind` needs them ([`Self::notify`]).
    pub fn notify_attention(&self, kind: AttentionKind, text: &str) -> Notified {
        let kind = if kind == AttentionKind::QuotaExhausted {
            NotificationKind::QuotaExhausted
        } else {
            NotificationKind::NeedsYou
        };
        self.notify(kind, text)
    }

    /// [`Self::notify`] off the async threads (a notifier may take seconds), not waited for.
    pub fn tell(self: &Arc<Self>, kind: NotificationKind, text: String) {
        let hub = Arc::clone(self);
        drop(tokio::task::spawn_blocking(move || hub.notify(kind, &text)));
    }

    /// Synchronizes the OS application icon on a serialized blocking worker so rapid theme
    /// changes always apply in exact FIFO order without blocking HTTP handlers.
    pub fn sync_app_icon(self: &Arc<Self>, icon: Option<PathBuf>) {
        {
            let mut queue = crate::lock::lock_mutex(&self.icon_sync);
            queue.pending.push_back(icon);
            if queue.running {
                return;
            }
            queue.running = true;
        }
        let hub = Arc::clone(self);
        drop(tokio::task::spawn_blocking(move || {
            let mut guard = IconSyncGuard {
                hub: Arc::clone(&hub),
                completed: false,
            };
            loop {
                let next = {
                    let mut queue = crate::lock::lock_mutex(&hub.icon_sync);
                    if let Some(icon) = queue.pending.pop_front() {
                        icon
                    } else {
                        queue.running = false;
                        guard.completed = true;
                        drop(queue);
                        hub.icon_sync_idle.notify_waiters();
                        return;
                    }
                };
                if let Err(err) = hub.services.set_app_icon(next.as_deref()) {
                    tracing::warn!(
                        error = %err,
                        icon = ?next,
                        "failed to synchronize OS application icon"
                    );
                }
            }
        }));
    }

    /// Waits until all queued OS application icon updates have finished executing.
    pub async fn wait_app_icon_sync_idle(&self) {
        loop {
            let notified = self.icon_sync_idle.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            {
                let queue = crate::lock::lock_mutex(&self.icon_sync);
                if !queue.running && queue.pending.is_empty() {
                    return;
                }
            }
            notified.await;
        }
    }

    /// Tells the user about `kind`, as their notification preferences allow: in an open tab
    /// when one watches "Needs you", else on the desktop when this computer can, else in the
    /// browser. Blocks while the notifier runs.
    pub fn notify(&self, kind: NotificationKind, text: &str) -> Notified {
        let prefs = self.lock().notifications.clone().unwrap_or_default();
        let wanted = prefs
            .kinds
            .as_ref()
            .is_none_or(|kinds| kinds.contains(&kind));
        if prefs.enabled != Some(true) || !wanted {
            return Notified::Off;
        }
        if self.attention.has_tabs() {
            return Notified::InTab;
        }
        let title = match kind {
            NotificationKind::SessionEnded => "A session ended",
            NotificationKind::NeedsYou | NotificationKind::QuotaExhausted => "Needs you",
        };
        let notification = DesktopNotification {
            kind,
            title: title.to_owned(),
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

/// Whether a session in `status` keeps the computer awake with no work in flight: it runs,
/// waits between rounds or is parked on a plan limit. A paused, waiting or ended one does not.
#[must_use]
pub const fn keeps_awake(status: SessionStatus) -> bool {
    match status {
        SessionStatus::Running | SessionStatus::BetweenRounds => true,
        SessionStatus::Pausing
        | SessionStatus::Paused
        | SessionStatus::NeedsYou
        | SessionStatus::BlockedNeedsYou
        | SessionStatus::Completed
        | SessionStatus::Cancelled
        | SessionStatus::Stopped
        | SessionStatus::StoppedAtLimit
        | SessionStatus::Failed => false,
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

/// Opens the app's data folder, a project folder or a folder inside them (never a file nor a
/// bundle, which the OS would start) or a loopback address; anything else is refused (403).
/// A folder is opened by its checked, canonical path.
async fn open(
    State(state): State<AppState>,
    Json(req): Json<OpenRequest>,
) -> Result<Json<OpenOutcome>, Spec002ApiError> {
    let req = match req {
        OpenRequest::Path { path } => {
            let folder = allowed_folder(&state, &path).await?;
            folder.map(|path| OpenRequest::Path { path })
        }
        OpenRequest::Url { url } => is_loopback_url(&url).then_some(OpenRequest::Url { url }),
    };
    let Some(req) = req else {
        return Err(Spec002ApiError::new(
            StatusCode::FORBIDDEN,
            "Only the app's data folder, a project folder or a local address can be opened.",
            Vec::new(),
        ));
    };
    let services = Arc::clone(state.platform().services());
    let opened = tokio::task::spawn_blocking(move || services.open(&req)).await;
    opened
        .map(Json)
        .map_err(|err| Spec002ApiError::internal(format!("opening failed: {err}")))
}

/// The canonical path of `path` when it is a folder (not a bundle) inside the data folder or a
/// project folder, Windows' `\\?\` prefix taken off. A network share or a path without a drive
/// is refused before the disk is looked at.
async fn allowed_folder(state: &AppState, path: &Path) -> Result<Option<PathBuf>, Spec002ApiError> {
    if !paths::is_local_full_path(path) {
        return Ok(None);
    }
    let Ok(path) = tokio::fs::canonicalize(path).await else {
        return Ok(None);
    };
    let folder = tokio::fs::metadata(&path).await.is_ok_and(|m| m.is_dir());
    if !folder || paths::is_bundle(&path) {
        return Ok(None);
    }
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
            return Ok(Some(paths::without_verbatim_prefix(path)));
        }
    }
    Ok(None)
}

/// Whether `url` is an `http(s)` address on this computer's loopback (`localhost` or a loopback
/// IP) with a port and no user part, holding no whitespace, control character or `"` (which
/// an opener's command line could split at).
fn is_loopback_url(url: &str) -> bool {
    let unsafe_char = |c: char| c.is_whitespace() || c.is_control() || c == '"';
    if url.chars().any(unsafe_char) {
        return false;
    }
    let Ok(uri) = url.parse::<Uri>() else {
        return false;
    };
    let Some(authority) = uri.authority() else {
        return false;
    };
    let host = authority.host();
    let ip = host.trim_start_matches('[').trim_end_matches(']');
    (url.starts_with("http://") || url.starts_with("https://"))
        && !authority.as_str().contains('@')
        && authority.port_u16().is_some_and(|port| port > 0)
        && (host.eq_ignore_ascii_case("localhost")
            || ip.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback()))
}

/// Releases a keep-awake guard off the async executor thread (dropping OS inhibitors like
/// `caffeinate` or `systemd-inhibit` reaps a child process synchronously).
fn drop_keep_awake_guard(guard: Box<dyn KeepAwakeGuard>) {
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        drop(handle.spawn_blocking(move || drop(guard)));
    } else {
        drop(guard);
    }
}

/// Ensures [`PlatformHub::icon_sync`] resets `running` and wakes [`PlatformHub::wait_app_icon_sync_idle`]
/// even if `PlatformServices::set_app_icon` panics inside the blocking worker.
struct IconSyncGuard {
    hub: Arc<PlatformHub>,
    completed: bool,
}

impl Drop for IconSyncGuard {
    fn drop(&mut self) {
        if self.completed {
            return;
        }
        let dropped_pending = {
            let mut queue = crate::lock::lock_mutex(&self.hub.icon_sync);
            queue.running = false;
            let count = queue.pending.len();
            queue.pending.clear();
            count
        };
        tracing::error!(
            dropped_pending,
            "OS application icon sync worker panicked; cleared queue"
        );
        self.hub.icon_sync_idle.notify_waiters();
    }
}

#[cfg(test)]
mod tests {
    use std::{
        sync::atomic::{AtomicBool, AtomicUsize, Ordering},
        time::Duration,
    };

    use flow_contracts::{ContractResult, ProcessTree};

    use super::*;

    struct PanickingIconServices {
        calls: AtomicUsize,
        guard_dropped_outside_lock: Arc<AtomicBool>,
        hub_lock_probe: Mutex<Option<Arc<PlatformHub>>>,
    }

    struct ProbeGuard {
        dropped_outside_lock: Arc<AtomicBool>,
        hub: Option<Arc<PlatformHub>>,
    }

    impl KeepAwakeGuard for ProbeGuard {}

    impl Drop for ProbeGuard {
        fn drop(&mut self) {
            if let Some(hub) = &self.hub {
                // `try_lock` succeeds only when `PlatformHub::inner` is NOT held during drop.
                if hub.inner.try_lock().is_ok() {
                    self.dropped_outside_lock.store(true, Ordering::SeqCst);
                }
            }
        }
    }

    impl PlatformServices for PanickingIconServices {
        fn isolate(&self, _command: &mut std::process::Command) {}
        fn adopt(&self, _pid: u32) -> ContractResult<Box<dyn ProcessTree>> {
            Err(flow_contracts::ContractError::Other("unused".into()))
        }
        fn notify(&self, _title: &str, _body: &str) -> ContractResult<()> {
            Ok(())
        }
        fn keep_awake(&self) -> ContractResult<Box<dyn KeepAwakeGuard>> {
            let hub = crate::lock::lock_mutex(&self.hub_lock_probe).clone();
            Ok(Box::new(ProbeGuard {
                dropped_outside_lock: Arc::clone(&self.guard_dropped_outside_lock),
                hub,
            }))
        }
        fn open_path(&self, _path: &Path) -> ContractResult<()> {
            Ok(())
        }
        fn open_url(&self, _url: &str) -> ContractResult<()> {
            Ok(())
        }
        fn set_app_icon(&self, _icon: Option<&Path>) -> ContractResult<()> {
            let n = self.calls.fetch_add(1, Ordering::SeqCst);
            assert!(n != 0, "simulated icon sync panic");
            Ok(())
        }
    }

    #[tokio::test]
    async fn panicking_icon_sync_does_not_wedge_wait_idle_and_keep_awake_drops_off_lock()
    -> Result<(), Box<dyn std::error::Error>> {
        let dropped_outside_lock = Arc::new(AtomicBool::new(false));
        let services = Arc::new(PanickingIconServices {
            calls: AtomicUsize::new(0),
            guard_dropped_outside_lock: Arc::clone(&dropped_outside_lock),
            hub_lock_probe: Mutex::new(None),
        });
        let hub = Arc::new(PlatformHub::new(
            Arc::clone(&services) as Arc<dyn PlatformServices>,
            Arc::default(),
        ));
        *crate::lock::lock_mutex(&services.hub_lock_probe) = Some(Arc::clone(&hub));

        // Trigger a panicking icon update and ensure `wait_app_icon_sync_idle` resolves quickly,
        // then a subsequent icon update executes normally.
        hub.sync_app_icon(Some(PathBuf::from("a.png")));
        tokio::time::timeout(Duration::from_secs(2), hub.wait_app_icon_sync_idle()).await?;
        hub.sync_app_icon(Some(PathBuf::from("b.png")));
        tokio::time::timeout(Duration::from_secs(2), hub.wait_app_icon_sync_idle()).await?;
        assert_eq!(services.calls.load(Ordering::SeqCst), 2);

        // Verify keep-awake guard drops without holding `PlatformHub::inner`.
        hub.apply_settings(&AppSettings {
            keep_awake_while_running: Some(true),
            ..AppSettings::default()
        });
        let sid = SessionId::new("ses_awake");
        hub.hold_for(&sid, true);
        assert!(hub.held());
        hub.hold_for(&sid, false);
        assert!(!hub.held());
        for _ in 0..40 {
            if dropped_outside_lock.load(Ordering::SeqCst) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(
            dropped_outside_lock.load(Ordering::SeqCst),
            "keep-awake guard must drop without holding hub mutex"
        );
        Ok(())
    }
}
