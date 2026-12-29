#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! TREE-01C, no CLI: which flows run which, a flow others run refused deletion (409) and
//! archived with their names, and a flow exported with the flows it runs and imported again as
//! one: every flow checked before any is written, all written or none.

mod support;

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{FlowConfigFile, FlowEngineBackend as _};
use flow_daemon::{DaemonConfig, RunningDaemon};
use flow_engine::TurnRoundFlowEngine;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

async fn send(
    d: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Value,
) -> TestResult<(StatusCode, Value)> {
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .header(header::CONTENT_TYPE, "application/json");
    let body = if body.is_null() {
        Body::empty()
    } else {
        Body::from(body.to_string())
    };
    let resp = d.router().oneshot(req.body(body)?).await?;
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 1 << 24).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

/// A one-step flow file: an agent node when `runs` is `None`, else a flow step running `runs`.
fn flow_file(id: &str, agent: &str, runs: Option<&str>) -> Value {
    let at = json!({ "x": 0, "y": 0 });
    let (agents, subflows) = match runs {
        None => (
            json!([{ "node_id": "n", "label": "n", "agent_id": agent, "turn_id": "step", "position": at }]),
            json!([]),
        ),
        Some(flow) => (
            json!([]),
            json!([{ "node_id": "n", "label": "Sub", "flow_id": flow, "output_kind": "Any",
                "turn_id": "step", "position": at }]),
        ),
    };
    json!({ "schema_version": 1, "flow_id": id, "name": id, "description": "",
        "is_template": false, "engine_class": "TurnRoundFlowEngine",
        "start_node": { "node_id": "start", "label": "Start", "position": at },
        "end_node": { "node_id": "end", "label": "End", "position": at },
        "turns": [{ "id": "step", "order_index": 1, "title": "step", "description": "", "output_kind": "Any" }],
        "inputs": [], "loops": [], "agents": agents, "subflow_nodes": subflows,
        "connections": [{ "id": "c0", "from_node": "start", "from_port": "out", "to_node": "n",
            "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff" }] })
}

/// A daemon holding `flw_leaf`, `flw_mid` (runs the leaf) and `flw_top` (runs mid); the agent id.
async fn fixture(tmp: &TempDir) -> TestResult<(RunningDaemon, String)> {
    let config = DaemonConfig {
        data_dir: tmp.path().join("data"),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d = support::start_daemon_without_clis(support::accepted(config)).await?;
    // Any agent the daemon knows; the flows never run.
    let (status, agents) = send(&d, Method::GET, "/api/agents", Value::Null).await?;
    assert_eq!(status, StatusCode::OK, "{agents}");
    let agent = agents[0]["id"].as_str().ok_or("no agent")?.to_owned();
    for (id, runs) in [
        ("flw_leaf", None),
        ("flw_mid", Some("flw_leaf")),
        ("flw_top", Some("flw_mid")),
    ] {
        let config: FlowConfigFile = serde_json::from_value(flow_file(id, &agent, runs))?;
        let graph = serde_json::to_value(TurnRoundFlowEngine.compile_config_to_graph(&config)?)?;
        let (status, body) = send(&d, Method::POST, "/api/flows", graph).await?;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    Ok((d, agent))
}

fn ids(list: &Value) -> Vec<&str> {
    (list.as_array().into_iter().flatten())
        .filter_map(|f| f["flow_id"].as_str())
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn use_counts_guard_delete_and_archive_names_who_runs_a_flow() -> TestResult {
    let tmp = TempDir::new()?;
    let (d, _) = fixture(&tmp).await?;
    let (status, counts) = send(&d, Method::GET, "/api/flows/use-counts", Value::Null).await?;
    assert_eq!(status, StatusCode::OK, "{counts}");
    let row = |id: &str| (counts.as_array().into_iter().flatten()).find(|r| r["flow_id"] == id);
    for (id, uses, used_by) in [
        ("flw_leaf", vec![], vec!["flw_mid", "flw_top"]),
        ("flw_mid", vec!["flw_leaf"], vec!["flw_top"]),
        ("flw_top", vec!["flw_mid", "flw_leaf"], vec![]),
    ] {
        let row = row(id).ok_or(id)?;
        assert_eq!((ids(&row["uses"]), ids(&row["used_by"])), (uses, used_by));
    }
    assert_eq!(row("flw_leaf").ok_or("leaf")?["used_by"][0]["direct"], true);
    assert_eq!(
        row("flw_leaf").ok_or("leaf")?["used_by"][1]["direct"],
        false
    );

    let (status, refused) = send(&d, Method::DELETE, "/api/flows/flw_leaf", Value::Null).await?;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["fields"][0]["code"], "flow_in_use_by_flow");
    let said = refused["detail"].as_str().unwrap_or_default();
    assert!(
        said.contains("flw_mid") && said.contains("flw_top"),
        "{said}"
    );

    let file = tmp.path().join("data/flows/flw_leaf.json");
    let archive = |on: bool| json!({ "archived": on });
    let uri = "/api/flows/flw_leaf/archive";
    let (status, archived) = send(&d, Method::POST, uri, archive(true)).await?;
    assert_eq!(status, StatusCode::OK, "{archived}");
    assert!(archived["archived_at_utc_ms"].is_i64());
    assert_eq!(ids(&archived["used_by"]), ["flw_mid", "flw_top"]);
    let on_disk: Value = serde_json::from_str(&std::fs::read_to_string(&file)?)?;
    assert_eq!(
        on_disk["archived_at_utc_ms"],
        archived["archived_at_utc_ms"]
    );
    let (_, graph) = send(&d, Method::GET, "/api/flows/flw_leaf", Value::Null).await?;
    assert_eq!(
        graph["ui_meta"]["archived_at_utc_ms"],
        archived["archived_at_utc_ms"]
    );
    // The list says when, and still does once the index is rebuilt from the files.
    let listed_at = |list: &Value| {
        (list.as_array().into_iter().flatten())
            .find(|f| f["id"] == "flw_leaf")
            .map(|f| f["archived_at_utc_ms"].clone())
    };
    let (_, list) = send(
        &d,
        Method::GET,
        "/api/flows?include_archived=true",
        Value::Null,
    )
    .await?;
    assert_eq!(
        listed_at(&list),
        Some(archived["archived_at_utc_ms"].clone())
    );
    d.shutdown().await;
    let config = DaemonConfig {
        data_dir: tmp.path().join("data"),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d = support::start_daemon_without_clis(support::accepted(config)).await?;
    let (_, list) = send(
        &d,
        Method::GET,
        "/api/flows?include_archived=true",
        Value::Null,
    )
    .await?;
    assert_eq!(
        listed_at(&list),
        Some(archived["archived_at_utc_ms"].clone())
    );
    let (status, back) = send(&d, Method::POST, uri, archive(false)).await?;
    assert_eq!(
        (status, back.get("archived_at_utc_ms")),
        (StatusCode::OK, None)
    );
    let on_disk: Value = serde_json::from_str(&std::fs::read_to_string(&file)?)?;
    assert!(on_disk.get("archived_at_utc_ms").is_none(), "{on_disk}");
    let (_, list) = send(&d, Method::GET, "/api/flows", Value::Null).await?;
    assert_eq!(listed_at(&list), Some(Value::Null));

    // Nobody runs the top flow: it goes.
    let (status, _) = send(&d, Method::DELETE, "/api/flows/flw_top", Value::Null).await?;
    assert_eq!(status, StatusCode::NO_CONTENT);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_bundle_exports_its_tree_and_imports_all_or_nothing() -> TestResult {
    let tmp = TempDir::new()?;
    let (d, agent) = fixture(&tmp).await?;
    let uri = "/api/flows/flw_top/export?bundle=true";
    let (status, bundle) = send(&d, Method::GET, uri, Value::Null).await?;
    assert_eq!(status, StatusCode::OK, "{bundle}");
    assert_eq!(
        (
            bundle["schema_version"].clone(),
            bundle["root_flow_id"].clone()
        ),
        (json!(1), json!("flw_top"))
    );
    assert_eq!(ids(&bundle["flows"]), ["flw_leaf", "flw_mid", "flw_top"]);

    let flow_count = || std::fs::read_dir(tmp.path().join("data/flows")).map(Iterator::count);
    let before = flow_count()?;
    let raw_node = json!([{ "id": "raw", "kind": { "Harness": {} } }]);
    for (about, change, says) in [
        (
            "a key",
            ("description", json!("ghp_0123456789abcdefghijABCDEFGHIJ")),
            "flows[2].description",
        ),
        ("a raw command node", ("nodes", raw_node), "RawCommandNode"),
    ] {
        let mut bad = bundle.clone();
        bad["flows"][2][change.0] = change.1;
        let (status, refused) = send(&d, Method::POST, "/api/flows/import", bad).await?;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{about}: {refused}"
        );
        assert!(refused.to_string().contains(says), "{about}: {refused}");
    }
    // A step running a flow neither bundled nor saved: the tree check refuses before any write.
    let lone = json!({ "schema_version": 1, "root_flow_id": "flw_lone",
        "flows": [flow_file("flw_lone_leaf", &agent, None), flow_file("flw_lone", &agent, Some("flw_nowhere"))] });
    let (status, refused) = send(&d, Method::POST, "/api/flows/import", lone).await?;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    assert!(refused.to_string().contains("was not found"), "{refused}");
    assert_eq!(flow_count()?, before, "a refused bundle writes no flow");

    let (status, imported) = send(&d, Method::POST, "/api/flows/import", bundle).await?;
    assert_eq!(status, StatusCode::CREATED, "{imported}");
    let entries = imported["flows"].as_array().ok_or("entries")?;
    let new_ids: Vec<&str> = entries
        .iter()
        .filter_map(|e| e["flow_id"].as_str())
        .collect();
    assert_eq!(new_ids.len(), 3);
    for (entry, from) in entries.iter().zip(["flw_leaf", "flw_mid", "flw_top"]) {
        assert_eq!(entry["remap"]["from_flow_id"], from);
        assert_eq!(entry["name"], format!("{from} 2"));
        assert!(entry["quarantine"].is_object());
    }
    assert_eq!(imported["flow"]["id"], new_ids[2]);
    for (at, id) in new_ids.iter().enumerate() {
        let text = std::fs::read_to_string(tmp.path().join(format!("data/flows/{id}.json")))?;
        let file: Value = serde_json::from_str(&text)?;
        let runs = file["subflow_nodes"][0]["flow_id"].as_str();
        assert_eq!(
            runs,
            at.checked_sub(1)
                .and_then(|below| new_ids.get(below).copied())
        );
    }
    Ok(())
}
