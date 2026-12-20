#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! TEAM-02: a shipped flow template or agent whose `definition_version` is higher than the user's
//! copy is reported (`GET /api/definition-updates`, `update_available_version`), an unedited
//! template copy follows the shipped file, and a copy keeps the version it was made from. Shipped
//! definitions are temporary folders built from the repository's own files under made-up ids.

mod support;

use std::{num::NonZeroU32, path::Path, sync::Arc};

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    AgentId, CliProviderDetector, DefinitionUpdate, DefinitionUpdates, FlowConfigFileDocument,
    HarnessDetection, HarnessRegistry, LoginState,
};
use flow_daemon::{
    DaemonConfig, DaemonDb, RunningDaemon,
    agent_configs::seed_preconfigured_agents_from_dir,
    definition_updates::{ShippedKind, definition_updates, version_to_write},
    definitions::{
        build_harness_registry, load_agent_definition_entries_from,
        load_flow_definition_entries_from,
    },
    flow_configs::{FLOW_TEMPLATES_SUBDIR, ensure_flow_templates_seeded_from},
    start_daemon_with_detector,
};
use flow_harnesses::DefaultHarnessRegistry;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

/// The repository's first shipped flow template, or its first agent backed by a config file: a
/// valid body to rename.
fn base_body(flows: bool) -> TestResult<Value> {
    let entries = if flows {
        load_flow_definition_entries_from(None)
    } else {
        load_agent_definition_entries_from(None)
    };
    (entries.iter())
        .filter_map(|(_, body)| serde_json::from_str::<Value>(body).ok())
        .find(|v| flows || v["backing_kind"] == "ConfigFile")
        .ok_or_else(|| "no shipped definition to start from".into())
}

/// A shipped definitions folder with `ids` at `version` (each named `<id> v<version>`).
fn shipped_root(dir: &Path, flows: bool, ids: &[&str], version: u32) -> TestResult {
    let (sub, id_key) = if flows {
        ("flows", "flow_id")
    } else {
        ("agents", "agent_id")
    };
    std::fs::create_dir_all(dir.join(sub))?;
    for id in ids {
        let mut body = base_body(flows)?;
        body[id_key] = json!(id);
        body["name"] = json!(format!("{id} v{version}"));
        body["definition_version"] = json!(version);
        std::fs::write(dir.join(sub).join(format!("{id}.json")), body.to_string())?;
    }
    Ok(())
}

fn version_of(path: &Path) -> TestResult<Value> {
    let v: Value = serde_json::from_str(&std::fs::read_to_string(path)?)?;
    Ok(v.get("definition_version").cloned().unwrap_or(Value::Null))
}

fn update(id: &str, installed: u32, available: u32) -> TestResult<DefinitionUpdate> {
    Ok(DefinitionUpdate {
        id: id.to_owned(),
        installed_version: NonZeroU32::new(installed).ok_or("zero")?,
        available_version: NonZeroU32::new(available).ok_or("zero")?,
    })
}

#[tokio::test]
async fn flow_template_copies_follow_or_are_offered_the_shipped_version() -> TestResult {
    let (data, v1, v2) = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let ids = ["tpl_up_kept", "tpl_up_edited", "tpl_up_deleted"];
    shipped_root(v1.path(), true, &ids, 1)?;
    shipped_root(v2.path(), true, &ids, 2)?;
    let dir = data.path().join(FLOW_TEMPLATES_SUBDIR);
    let file = |id: &str| dir.join(format!("{id}.json"));

    // Seeded once: a second start with the same shipped files changes nothing.
    ensure_flow_templates_seeded_from(data.path(), Some(v1.path())).await?;
    let first = std::fs::read_to_string(file(ids[0]))?;
    ensure_flow_templates_seeded_from(data.path(), Some(v1.path())).await?;
    assert_eq!(std::fs::read_to_string(file(ids[0]))?, first);
    let marker = std::fs::read_to_string(dir.join(".seeded"))?;
    assert!(ids.iter().all(|id| marker.contains(id)), "{marker}");
    assert_eq!(
        definition_updates(data.path(), Some(v1.path())).await,
        DefinitionUpdates::default()
    );

    let mut edited: Value = serde_json::from_str(&std::fs::read_to_string(file(ids[1]))?)?;
    edited["name"] = json!("my own name");
    std::fs::write(file(ids[1]), edited.to_string())?;
    std::fs::remove_file(file(ids[2]))?;

    ensure_flow_templates_seeded_from(data.path(), Some(v2.path())).await?;
    let updates = definition_updates(data.path(), Some(v2.path())).await;
    for (id, version, offered) in [(ids[0], json!(2), false), (ids[1], json!(1), true)] {
        assert_eq!(version_of(&file(id))?, version, "{id}");
        assert_eq!(
            updates.flow_templates.iter().any(|u| u.id == id),
            offered,
            "{id}"
        );
    }
    assert!(std::fs::read_to_string(file(ids[1]))?.contains("my own name"));
    assert!(!file(ids[2]).exists(), "a deleted copy came back");
    assert_eq!(updates.flow_templates, vec![update(ids[1], 1, 2)?]);
    assert!(updates.agents.is_empty());

    // A file that does not parse is skipped, never failing the list.
    std::fs::write(dir.join("tpl_up_kept.json"), "{ not json")?;
    let updates = definition_updates(data.path(), Some(v2.path())).await;
    assert_eq!(updates.flow_templates, vec![update(ids[1], 1, 2)?]);
    Ok(())
}

#[tokio::test]
async fn an_agent_follows_the_shipped_version_unless_the_user_has_a_file() -> TestResult {
    let (data, v1, v2) = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let ids = ["agt_up_shipped_only", "agt_up_user_file"];
    shipped_root(v1.path(), false, &ids, 1)?;
    shipped_root(v2.path(), false, &ids, 2)?;
    let agents = data.path().join("agents");
    std::fs::create_dir_all(&agents)?;
    let mut user: Value = serde_json::from_str(&std::fs::read_to_string(
        v1.path().join("agents/agt_up_user_file.json"),
    )?)?;
    user["name"] = json!("my agent");
    user.as_object_mut()
        .ok_or("not an object")?
        .remove("definition_version");
    std::fs::write(agents.join("agt_up_user_file.json"), user.to_string())?;

    let db = DaemonDb::connect(data.path()).await?;
    let registry = build_harness_registry(None);
    seed_preconfigured_agents_from_dir(&db, data.path(), Some(v2.path()), registry.as_ref())
        .await?;
    for (id, name) in [(ids[0], "agt_up_shipped_only v2"), (ids[1], "my agent")] {
        let agent = db.get_agent(&AgentId::new(id)).await?.ok_or(id)?;
        assert_eq!(agent.name, name);
    }
    assert!(!agents.join("agt_up_shipped_only.json").exists());
    let updates = definition_updates(data.path(), Some(v2.path())).await;
    assert_eq!(updates.agents, vec![update(ids[1], 1, 2)?]);

    // What a save, an import, a builder save or an export writes: a first copy (no file) takes
    // the shipped 2; the existing copy without a version stays without one, so it is still offered.
    let user_text = std::fs::read_to_string(agents.join("agt_up_user_file.json"))?;
    let v2_root = Some(v2.path());
    for (id, stored, incoming, written) in [
        (ids[0], None, None, NonZeroU32::new(2)),
        (ids[1], Some(user_text.as_str()), None, None),
        (
            ids[1],
            Some(user_text.as_str()),
            NonZeroU32::new(3),
            NonZeroU32::new(3),
        ),
    ] {
        let got = version_to_write(ShippedKind::Agents, id, incoming, stored, v2_root);
        assert_eq!(got, written, "{id} {incoming:?}");
    }
    Ok(())
}

/// Every harness listed as installed at a path that does not exist: an agent passes the checks
/// of a save, and nothing real could start (this test runs nothing).
struct InstalledNowhere;

#[async_trait::async_trait]
impl CliProviderDetector for InstalledNowhere {
    async fn detect(&self) -> Vec<HarnessDetection> {
        (DefaultHarnessRegistry::default().descriptors().into_iter())
            .map(|desc| HarnessDetection {
                resolved_path: Some(
                    format!("/nonexistent/prometheon-test/{}", desc.binary_name).into(),
                ),
                harness_id: desc.harness_id,
                installed: true,
                version: None,
                login: LoginState::Unknown,
                checked_versions: None,
                checked_version_notice: None,
            })
            .collect()
    }
}

async fn start(data_dir: &Path) -> TestResult<RunningDaemon> {
    let config = support::accepted(DaemonConfig {
        data_dir: data_dir.to_path_buf(),
        host: "127.0.0.1".to_owned(),
        port: 0,
        static_dir: None,
        allowed_origins: Vec::new(),
        plugin_clone_dir: std::env::temp_dir(),
        git_config_global: support::test_git_config(),
    });
    Ok(start_daemon_with_detector(config, Arc::new(InstalledNowhere)).await?)
}

async fn send(
    daemon: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Option<Value>,
) -> TestResult<(StatusCode, Value)> {
    let builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, daemon.addr().to_string())
        .header(header::ORIGIN, daemon.origin())
        .header(header::CONTENT_TYPE, "application/json");
    let request = builder.body(body.map_or_else(Body::empty, |b| Body::from(b.to_string())))?;
    let response = daemon.router().oneshot(request).await?;
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 16 * 1024 * 1024).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

#[tokio::test]
async fn a_copy_keeps_the_version_it_was_made_from() -> TestResult {
    let data = TempDir::new()?;
    let daemon = start(data.path()).await?;
    let shipped = base_body(false)?;
    let id = shipped["agent_id"]
        .as_str()
        .ok_or("no agent id")?
        .to_owned();
    let shipped_version = shipped
        .get("definition_version")
        .cloned()
        .unwrap_or(Value::Null);

    // An export of the shipped agent and its first user copy carry the shipped version.
    let (status, exported) = send(
        &daemon,
        Method::GET,
        &format!("/api/agents/{id}/export"),
        None,
    )
    .await?;
    assert_eq!(status, StatusCode::OK, "{exported}");
    assert_eq!(
        exported
            .get("definition_version")
            .cloned()
            .unwrap_or(Value::Null),
        shipped_version
    );
    let mut copy = shipped.clone();
    copy.as_object_mut()
        .ok_or("not an object")?
        .remove("definition_version");
    let (status, body) = send(&daemon, Method::POST, "/api/agents/import", Some(copy)).await?;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(
        version_of(&data.path().join(format!("agents/{id}.json")))?,
        shipped_version
    );

    // A restore brings back the version of the restored revision (none included), not the
    // current file's.
    let probe = "agt_up_restore_probe";
    for version in [Value::Null, json!(2), json!(3)] {
        let mut cfg = shipped.clone();
        cfg["agent_id"] = json!(probe);
        cfg["name"] = json!(probe);
        cfg["definition_version"] = version;
        let (status, body) = send(&daemon, Method::POST, "/api/agents/import", Some(cfg)).await?;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let file = data.path().join(format!("agents/{probe}.json"));
    assert_eq!(version_of(&file)?, json!(3));
    for (revision, version) in [(2, json!(2)), (1, Value::Null)] {
        let uri = format!("/api/agents/{probe}/versions/{revision}/restore");
        let (status, body) = send(&daemon, Method::POST, &uri, None).await?;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(version_of(&file)?, version, "restored revision {revision}");
    }
    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn definition_updates_route_answers_for_the_daemons_own_definitions() -> TestResult {
    let data = TempDir::new()?;
    let daemon = start(data.path()).await?;
    let (status, templates) = send(&daemon, Method::GET, "/api/flow-graph-templates", None).await?;
    assert_eq!(status, StatusCode::OK, "{templates}");
    let (status, body) = send(&daemon, Method::GET, "/api/definition-updates", None).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    let updates: DefinitionUpdates = serde_json::from_value(body)?;
    assert_eq!(updates, DefinitionUpdates::default());

    let seeded = (std::fs::read_dir(data.path().join(FLOW_TEMPLATES_SUBDIR))?.flatten())
        .filter_map(|e| {
            e.file_name()
                .to_str()
                .and_then(|n| n.strip_suffix(".json"))
                .map(str::to_owned)
        })
        .find(|n| !n.starts_with('.'))
        .ok_or("no seeded template")?;
    let uri = format!("/api/flow-graph-templates/{seeded}/config-file");
    let (status, body) = send(&daemon, Method::GET, &uri, None).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    let doc: FlowConfigFileDocument = serde_json::from_value(body)?;
    assert_eq!(doc.update_available_version, None);
    daemon.shutdown().await;
    Ok(())
}
