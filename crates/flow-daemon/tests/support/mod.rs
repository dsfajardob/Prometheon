//! Shared by the integration tests that start runs or sessions.

use flow_daemon::DaemonConfig;

/// Accepts the shipped execution disclaimer in `config`'s data directory the way the user's
/// `POST /api/disclaimer/accept` stores it (the `disclaimer_acceptance` key of
/// `settings.json`, other keys kept), and hands the config back to boot with.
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
