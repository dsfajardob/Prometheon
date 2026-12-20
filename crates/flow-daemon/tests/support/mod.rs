//! Shared by the daemon's integration tests (`mod support;`): every test daemon boots with a
//! sandboxed Git identity ([`test_git_config`]) and, where it starts runs or sessions, with the
//! execution disclaimer accepted ([`accepted`]). A test that needs no CLI boots with
//! [`start_daemon_without_clis`], so detection never looks at, or runs, the CLIs on the real
//! `PATH`.

use std::{path::PathBuf, sync::Arc, sync::OnceLock, time::Duration};

use async_trait::async_trait;
use flow_contracts::{CliProviderDetector, HarnessDetection, HarnessId, LoginState};
use flow_daemon::{
    DaemonConfig, DaemonError, HarnessDetectionCache, RunningDaemon, start_daemon_with_detector,
};
use flow_harnesses::HostCliProviderDetector;
use tokio_util::sync::CancellationToken;

/// Every harness in `.0` installed at `/nonexistent/prometheon-test/<id>`, its sign-in unknown.
struct Nowhere(Vec<String>);

#[async_trait]
impl CliProviderDetector for Nowhere {
    async fn detect(&self) -> Vec<HarnessDetection> {
        (self.0.iter())
            .map(|id| HarnessDetection {
                harness_id: HarnessId::new(id.as_str()),
                installed: true,
                version: None,
                resolved_path: Some(format!("/nonexistent/prometheon-test/{id}").into()),
                login: LoginState::Unknown,
                checked_versions: None,
                checked_version_notice: None,
            })
            .collect()
    }
}

/// A detection cache for an `InvocationRunner` over a scripted adapter: `ids` are installed at
/// absolute paths that do not exist, so a command line always names a detected path and nothing
/// real could start even if an adapter tried.
#[allow(
    dead_code,
    reason = "only the tests that build their own InvocationRunner use it"
)]
pub fn nowhere_detection(ids: &[&str]) -> HarnessDetectionCache {
    let ids = ids.iter().map(|id| (*id).to_owned()).collect();
    HarnessDetectionCache::spawn_warmup(Arc::new(Nowhere(ids)), CancellationToken::new())
}

/// [`flow_daemon::start_daemon`] with the host detector searching no folder: every CLI is
/// listed as not installed, none is looked up on the test process's `PATH` or started, and so
/// nothing the daemon does can reach a real CLI (the test process cannot change its own `PATH`
/// for the in-process daemon without `unsafe`).
#[allow(
    dead_code,
    reason = "only the tests that would otherwise boot with the host's own detection use it"
)]
pub async fn start_daemon_without_clis(config: DaemonConfig) -> Result<RunningDaemon, DaemonError> {
    let none = HostCliProviderDetector::with_options(Some(Vec::new()), Duration::from_secs(1));
    start_daemon_with_detector(config, Arc::new(none)).await
}

/// The fixed commit identity of every test daemon.
pub const TEST_GIT_CONFIG: &str =
    "[user]\n\tname = Prometheon Test\n\temail = test@prometheon.invalid\n";

/// A sandbox global Git config holding [`TEST_GIT_CONFIG`], for
/// `DaemonConfig::git_config_global`, so no test reads the developer's own Git identity. One per
/// test process.
/// Panics when the sandbox cannot be written: a test must never fall back to the developer's
/// own Git configuration. Always `Some`, for the `Option` field.
#[must_use]
#[allow(
    dead_code,
    reason = "a test with its own sandboxed Git config (git_identity) uses only `accepted`"
)]
pub fn test_git_config() -> Option<PathBuf> {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    let path = PATH.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!("prometheon-test-git-{}", std::process::id()));
        let file = dir.join(".gitconfig");
        if let Err(err) =
            std::fs::create_dir_all(&dir).and_then(|()| std::fs::write(&file, TEST_GIT_CONFIG))
        {
            panic!(
                "cannot write the sandbox Git config {}: {err}",
                file.display()
            );
        }
        file
    });
    Some(path.clone())
}

/// Accepts the shipped execution disclaimer in `config`'s data directory the way the user's
/// `POST /api/disclaimer/accept` stores it (the `disclaimer_acceptance` key of
/// `settings.json`, other keys kept), and hands the config back to boot with.
#[allow(
    dead_code,
    reason = "a test that checks a fresh data folder has no settings.json (worker_settings_avatar) boots without it"
)]
pub fn accepted(config: DaemonConfig) -> DaemonConfig {
    let shipped = include_str!("../../../../definitions/disclaimer.json");
    let version = flow_engine::parse_disclaimer_definition(shipped)
        .map(|file| file.text_version.get())
        .unwrap_or(1);
    let path = config.data_dir.join("settings.json");
    let mut settings = std::fs::read_to_string(&path)
        .ok()
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
        .filter(serde_json::Value::is_object)
        .unwrap_or_else(|| serde_json::json!({}));
    settings["disclaimer_acceptance"] =
        serde_json::json!({ "text_version": version, "accepted_at_utc_ms": 1_700_000_000_000_i64 });
    let written = std::fs::create_dir_all(&config.data_dir)
        .and_then(|()| std::fs::write(&path, settings.to_string()));
    assert!(
        written.is_ok(),
        "accepting the disclaimer failed: {written:?}"
    );
    config
}

/// Puts a session card in `column` straight in the workspace store, as a test's stand-in for
/// work that moved it (no route moves a card there). A write that met the driver's is read and
/// made again.
#[allow(
    dead_code,
    reason = "only the tests that need a card in a given column use it"
)]
pub async fn set_card_column(
    store: &flow_daemon::WorkspaceStore,
    session_id: &flow_contracts::SessionId,
    card_id: &flow_contracts::CardId,
    column: flow_contracts::BoardColumn,
) -> Result<(), Box<dyn std::error::Error>> {
    for _ in 0..20 {
        let db = store.db();
        let mut session = db
            .get_session(session_id, None)
            .await?
            .ok_or("no session")?;
        let read = session.updated_at_utc_ms;
        let card = session.cards.iter_mut().find(|c| &c.id == card_id);
        card.ok_or("no card")?.column = column;
        match db.update_session(&session, read).await {
            Err(flow_daemon::DaemonError::Conflict { .. }) => {}
            written => return written.map(drop).map_err(Into::into),
        }
    }
    Err("the session kept changing".into())
}
