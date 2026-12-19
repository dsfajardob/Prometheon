#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

use std::{collections::BTreeMap, path::Path};

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, header},
};
use flow_daemon::{DaemonConfig, RunningDaemon, start_daemon};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const CHILD: &str = "PROMETHEON_DISCLAIMER_CHILD";

async fn send(
    d: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Value,
) -> TestResult<(u16, Value)> {
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(serde_json::to_vec(&body)?))?;
    let resp = d.router().oneshot(req).await?;
    let status = resp.status().as_u16();
    let bytes = to_bytes(resp.into_body(), 1 << 20).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let path = entry?.path();
        let target = to.join(path.file_name().unwrap_or_default());
        if path.is_dir() {
            copy_dir(&path, &target)?
        } else {
            std::fs::copy(&path, &target).map(drop)?
        }
    }
    Ok(())
}

/// Every file under `roots` but SQLite's shared-memory index (readers write to it).
fn snapshot(roots: &[&Path]) -> BTreeMap<String, Vec<u8>> {
    fn walk(dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        for path in std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
        {
            if path.is_dir() {
                walk(&path, out);
            } else if !path.to_string_lossy().ends_with("-shm") {
                out.insert(
                    path.display().to_string(),
                    std::fs::read(&path).unwrap_or_default(),
                );
            }
        }
    }
    let mut out = BTreeMap::new();
    roots.iter().for_each(|root| walk(root, &mut out));
    out
}

/// Each launch path, blocked before acceptance, past the gate after it, and blocked again once
/// the disclaimer's version is raised. Runs in a child pointed at a copy of the definitions.
#[tokio::test]
async fn launches_need_the_current_disclaimer_version_accepted() -> TestResult {
    let tmp = TempDir::new()?;
    if std::env::var_os(CHILD).is_none() {
        let defs = tmp.path().join("definitions");
        copy_dir(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../definitions"),
            &defs,
        )?;
        let out = std::process::Command::new(std::env::current_exe()?)
            .args([
                "--exact",
                "launches_need_the_current_disclaimer_version_accepted",
            ])
            .env(CHILD, "1")
            .env("FLOW_DEFINITIONS_DIR", &defs)
            .output()?;
        let log = String::from_utf8_lossy(&out.stdout).into_owned()
            + &String::from_utf8_lossy(&out.stderr);
        return if out.status.success() {
            Ok(())
        } else {
            Err(format!("child failed:\n{log}").into())
        };
    }
    let (data, ws) = (tmp.path().join("data"), tmp.path().join("ws"));
    std::fs::create_dir_all(&ws)?;
    let config = DaemonConfig {
        data_dir: data.clone(),
        port: 0,
        ..DaemonConfig::default()
    };
    let d = start_daemon(config).await?;
    let (st, project) = send(
        &d,
        Method::POST,
        "/api/projects",
        json!({"name": "P", "description": "", "root_path": ws}),
    )
    .await?;
    assert_eq!(st, 201, "{project}");
    let turn = json!({"title": "T", "round": 1, "requires": "", "human_gate": false, "loop_label": null, "agent_names": [],
        "output_spec": {"requirement": "None", "expected_kind": null, "description": ""}});
    let session = json!({"project_id": project["id"], "project_name": null, "title": "S", "brief": "", "yolo_enabled": false, "turns": [turn]});
    let pid = project["id"].as_str().unwrap_or_default();
    let launches = [
        ("/api/sessions".to_owned(), session.clone()),
        ("/api/flows/flw_x/runs".to_owned(), json!({})),
        (format!("/api/projects/{pid}/flows/flw_x/runs"), json!({})),
        ("/api/sessions/ses_x/resume".to_owned(), json!({})),
        (
            "/api/sessions/ses_x/turns/trn_x/retry".to_owned(),
            json!({}),
        ),
        ("/api/triggers/trg_x/run".to_owned(), json!({})),
        ("/api/agents/agt_x/test".to_owned(), json!({})),
        ("/api/flows/flw_x/nodes/n1/test-run".to_owned(), json!({})),
        ("/api/recovery/resume-all".to_owned(), json!({})),
        ("/api/builder/chats/bch_x/messages".to_owned(), json!({})),
    ];
    let required = |body: &Value| body["fields"][0]["code"] == "DISCLAIMER_REQUIRED";
    for (uri, body) in &launches {
        let (st, answer) = send(&d, Method::POST, uri, body.clone()).await?;
        assert!(
            st == 409 && required(&answer),
            "{uri} before acceptance: {st} {answer}"
        );
    }
    let (_, view) = send(&d, Method::GET, "/api/disclaimer", Value::Null).await?;
    assert_eq!(
        (
            view["status"]["status"].as_str(),
            view["disclaimer"]["text_version"].as_u64()
        ),
        (Some("not_accepted"), Some(1))
    );

    // Accepting another version is refused; accepting the current one writes only the settings.
    let (st, _) = send(
        &d,
        Method::POST,
        "/api/disclaimer/accept",
        json!({"text_version": 2}),
    )
    .await?;
    assert_eq!(st, 409);
    let before = snapshot(&[&data, &ws]);
    let (st, view) = send(
        &d,
        Method::POST,
        "/api/disclaimer/accept",
        json!({"text_version": 1}),
    )
    .await?;
    assert_eq!(
        (st, view["status"]["status"].as_str()),
        (200, Some("accepted")),
        "{view}"
    );
    let after = snapshot(&[&data, &ws]);
    let changed: Vec<_> = after
        .iter()
        .filter(|(k, v)| before.get(*k) != Some(*v))
        .map(|(k, _)| k.clone())
        .collect();
    assert_eq!(
        changed,
        vec![data.join("settings.json").display().to_string()]
    );
    // A settings write keeps the acceptance.
    let (st, _) = send(
        &d,
        Method::PATCH,
        "/api/settings",
        json!({"start_page": "flows"}),
    )
    .await?;
    assert_eq!(st, 200);
    let stored: Value =
        serde_json::from_str(&std::fs::read_to_string(data.join("settings.json"))?)?;
    assert_eq!(stored["disclaimer_acceptance"]["text_version"], 1);

    for (uri, body) in &launches {
        let (st, answer) = send(&d, Method::POST, uri, body.clone()).await?;
        assert!(!required(&answer), "{uri} after acceptance: {st} {answer}");
        if uri == "/api/sessions" {
            assert_eq!(st, 201, "{answer}");
        }
    }

    // A raised version needs a new acceptance.
    let file = Path::new(&std::env::var("FLOW_DEFINITIONS_DIR")?).join("disclaimer.json");
    std::fs::write(
        &file,
        std::fs::read_to_string(&file)?.replacen("\"text_version\": 1", "\"text_version\": 2", 1),
    )?;
    let (_, view) = send(&d, Method::GET, "/api/disclaimer", Value::Null).await?;
    assert_eq!(view["status"]["status"], "outdated_version", "{view}");
    let (st, answer) = send(&d, Method::POST, "/api/sessions", session).await?;
    assert!(
        st == 409 && required(&answer),
        "after the bump: {st} {answer}"
    );
    d.shutdown().await;
    Ok(())
}
