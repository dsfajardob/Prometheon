#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! The shipped Standard product team (`tpl_software_factory`, its five role agents) in a fresh
//! data directory: seeded once across restarts, and at a higher shipped version an unedited copy
//! follows it while an edited copy is kept and offered the update. Runs no CLI.

mod support;

use std::path::Path;

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{AgentId, DefinitionUpdate, DefinitionUpdates};
use flow_daemon::{
    DaemonConfig, DaemonDb, RunningDaemon,
    agent_configs::seed_preconfigured_agents_from_dir,
    definition_updates::definition_updates,
    definitions::{
        build_harness_registry, load_agent_definition_entries_from,
        load_flow_definition_entries_from,
    },
    flow_configs::{FLOW_TEMPLATES_SUBDIR, ensure_flow_templates_seeded_from},
};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const TEAM: &str = "tpl_software_factory";
const AGENTS: [&str; 5] = [
    "agt_starter_pm",
    "agt_starter_architect",
    "agt_starter_backend",
    "agt_starter_frontend",
    "agt_starter_qa",
];

async fn get(d: &RunningDaemon, uri: &str) -> TestResult<Value> {
    let req = Request::builder()
        .uri(uri)
        .method(Method::GET)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .body(Body::empty())?;
    let resp = d.router().oneshot(req).await?;
    let status = resp.status();
    let body: Value = serde_json::from_slice(&to_bytes(resp.into_body(), 16 << 20).await?)?;
    assert_eq!(status, StatusCode::OK, "{uri}: {body}");
    Ok(body)
}

/// Starts a daemon on `data` (no CLI detected) and checks it lists the team's template and
/// each of its agents exactly once.
async fn listed_once(data: &Path) -> TestResult {
    let config = DaemonConfig {
        data_dir: data.to_path_buf(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d = support::start_daemon_without_clis(support::accepted(config)).await?;
    let templates = get(&d, "/api/flow-graph-templates").await;
    let agents = get(&d, "/api/agents").await;
    d.shutdown().await;
    let (templates, agents) = (templates?, agents?);
    let count = |list: &Value, id: &str| {
        (list.as_array().into_iter().flatten())
            .filter(|v| v["id"] == id)
            .count()
    };
    assert_eq!(count(&templates, TEAM), 1, "{templates}");
    for id in AGENTS {
        assert_eq!(count(&agents, id), 1, "{id}");
    }
    Ok(())
}

/// A shipped definitions folder holding every shipped flow and agent, the team's `bump` above
/// their shipped version. Returns the team template's version there.
fn shipped_root(root: &Path, bump: u64) -> TestResult<u64> {
    let mut team_version = 0;
    for (sub, id_key, entries, team) in [
        (
            "flows",
            "flow_id",
            load_flow_definition_entries_from(None),
            &[TEAM][..],
        ),
        (
            "agents",
            "agent_id",
            load_agent_definition_entries_from(None),
            &AGENTS[..],
        ),
    ] {
        std::fs::create_dir_all(root.join(sub))?;
        for (name, text) in entries {
            let mut body: Value = serde_json::from_str(&text)?;
            let id = body[id_key].as_str().unwrap_or_default().to_owned();
            if team.contains(&id.as_str()) {
                let shipped = body["definition_version"].as_u64().ok_or("no version")?;
                body["definition_version"] = json!(shipped + bump);
                if id == TEAM {
                    team_version = shipped + bump;
                }
            }
            std::fs::write(root.join(sub).join(name), body.to_string())?;
        }
    }
    Ok(team_version)
}

fn read_json(path: &Path) -> TestResult<Value> {
    Ok(serde_json::from_str(&std::fs::read_to_string(path)?)?)
}

fn offer(id: &str, installed: u64, available: u64) -> TestResult<DefinitionUpdate> {
    let offer = json!({"id": id, "installed_version": installed, "available_version": available});
    Ok(serde_json::from_value(offer)?)
}

#[tokio::test]
async fn the_team_is_seeded_once_and_follows_a_newer_shipped_version_unless_edited() -> TestResult {
    let (data, v_next, v_after) = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    // A fresh data directory, started twice: the team and its agents once, the copy untouched.
    listed_once(data.path()).await?;
    let template = (data.path().join(FLOW_TEMPLATES_SUBDIR)).join(format!("{TEAM}.json"));
    let seeded = std::fs::read_to_string(&template)?;
    listed_once(data.path()).await?;
    assert_eq!(std::fs::read_to_string(&template)?, seeded);

    // The PM gets a user file (an edited copy); the other four agents follow the shipped files.
    let pm = (load_agent_definition_entries_from(None).into_iter())
        .filter_map(|(_, text)| serde_json::from_str::<Value>(&text).ok())
        .find(|v| v["agent_id"] == AGENTS[0])
        .ok_or("no shipped PM")?;
    let installed = pm["definition_version"].as_u64().ok_or("no PM version")?;
    let mut edited = pm;
    edited["name"] = json!("My PM");
    let agent_file = |id: &str| data.path().join(format!("agents/{id}.json"));
    std::fs::create_dir_all(data.path().join("agents"))?;
    std::fs::write(agent_file(AGENTS[0]), edited.to_string())?;
    let pm_text = std::fs::read_to_string(agent_file(AGENTS[0]))?;

    // A higher shipped version: what a daemon start seeds from it.
    let version = shipped_root(v_next.path(), 1)?;
    ensure_flow_templates_seeded_from(data.path(), Some(v_next.path())).await?;
    let db = DaemonDb::connect(data.path()).await?;
    let registry = build_harness_registry(None);
    seed_preconfigured_agents_from_dir(&db, data.path(), Some(v_next.path()), registry.as_ref())
        .await?;
    // The unedited template copy follows it; the edited PM is kept and offered it, the other
    // agents have nothing to offer.
    assert_eq!(read_json(&template)?["definition_version"], json!(version));
    let updates = definition_updates(data.path(), Some(v_next.path())).await;
    let want = DefinitionUpdates {
        flow_templates: Vec::new(),
        agents: vec![offer(AGENTS[0], installed, installed + 1)?],
    };
    assert_eq!(updates, want);
    assert_eq!(std::fs::read_to_string(agent_file(AGENTS[0]))?, pm_text);
    for id in AGENTS {
        let name = db.get_agent(&AgentId::new(id)).await?.ok_or(id)?.name;
        let own = id == AGENTS[0];
        assert_eq!(
            (name == "My PM", agent_file(id).exists()),
            (own, own),
            "{id}: {name}"
        );
    }

    // Edited now, the template copy is left as it is at the next shipped version, and offered.
    let mut mine = read_json(&template)?;
    mine["name"] = json!("Our product team");
    std::fs::write(&template, mine.to_string())?;
    let next = shipped_root(v_after.path(), 2)?;
    ensure_flow_templates_seeded_from(data.path(), Some(v_after.path())).await?;
    let kept = read_json(&template)?;
    assert_eq!(
        (&kept["name"], &kept["definition_version"]),
        (&json!("Our product team"), &json!(version))
    );
    let updates = definition_updates(data.path(), Some(v_after.path())).await;
    assert_eq!(updates.flow_templates, vec![offer(TEAM, version, next)?]);
    Ok(())
}
