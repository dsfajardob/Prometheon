#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! IDENTITY-02 over the daemon's router, with fixed identity readings: no test reads the
//! developer's own Git identity.

use std::{
    path::Path,
    process::Stdio,
    sync::{Arc, Mutex},
};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    ApiErrorEnvelope, CliProviderDetector, ContractResult, GitIdentity, GitIdentityReading,
    GitIdentitySource, HarnessDetection, Project,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, git_identity_cache::IdentityProbe,
    start_daemon_with_identity_probe,
};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

struct NoClis;

#[async_trait]
impl CliProviderDetector for NoClis {
    async fn detect(&self) -> Vec<HarnessDetection> {
        Vec::new()
    }
}

/// The global identity is "Ada"; every folder commits as `folder` (`None`: no identity).
struct Fixed {
    folder: Mutex<Option<&'static str>>,
}

fn reading(name: &str, source: GitIdentitySource) -> GitIdentityReading {
    GitIdentityReading {
        identity: GitIdentity {
            name: name.to_owned(),
            email: format!("{}@example.invalid", name.to_lowercase()),
        },
        source,
        origin: None,
    }
}

#[async_trait]
impl IdentityProbe for Fixed {
    async fn global(&self) -> ContractResult<Option<GitIdentityReading>> {
        Ok(Some(reading("Ada", GitIdentitySource::Global)))
    }

    async fn folder(&self, _repo: &Path) -> ContractResult<Option<GitIdentityReading>> {
        let name = *self
            .folder
            .lock()
            .map_err(|_| flow_contracts::ContractError::Other("lock".into()))?;
        Ok(name.map(|n| reading(n, GitIdentitySource::Local)))
    }
}

/// `git init` with a sandboxed HOME and global config, never the developer's.
fn git_init(dir: &Path, home: &Path) -> TestResult {
    std::fs::create_dir_all(dir)?;
    let status = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["init", "-q"])
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home)
        .env("GIT_CONFIG_GLOBAL", home.join(".gitconfig"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .stdin(Stdio::null())
        .status()?;
    assert!(status.success());
    Ok(())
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
    let body = body.map_or_else(Body::empty, |b| Body::from(b.to_string()));
    let response = daemon.router().oneshot(builder.body(body)?).await?;
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 1 << 22).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

#[tokio::test]
async fn identity_routes_and_launch_guard() -> TestResult {
    let tmp = TempDir::new()?;
    let (home, repo) = (tmp.path().join("home"), tmp.path().join("repo"));
    std::fs::create_dir_all(&home)?;
    git_init(&repo, &home)?;
    let probe = Arc::new(Fixed {
        folder: Mutex::new(Some("Bob")),
    });
    let config = DaemonConfig {
        data_dir: tmp.path().join("data"),
        port: 0,
        ..DaemonConfig::default()
    };
    let daemon = start_daemon_with_identity_probe(config, Arc::new(NoClis), probe.clone()).await?;
    let (st, project) = send(
        &daemon,
        Method::POST,
        "/api/projects",
        Some(json!({ "name": "Id", "description": "", "root_path": repo })),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);
    let project: Project = serde_json::from_value(project)?;
    let uri = format!("/api/git/identity?project_id={}", project.id);

    // (method, folder identity Git has now, folder name answered): a GET keeps a fresh reading,
    // the POST reads again.
    for (method, now, want) in [
        (Method::GET, "Bob", "Bob"),
        (Method::GET, "Cy", "Bob"),
        (Method::POST, "Cy", "Cy"),
    ] {
        *probe.folder.lock().map_err(|_| "lock")? = Some(now);
        let path = if method == Method::POST {
            uri.replace("identity?", "identity/read?")
        } else {
            uri.clone()
        };
        let (st, view) = send(&daemon, method, &path, None).await?;
        assert_eq!(st, StatusCode::OK, "{view}");
        assert_eq!(view["global"]["identity"]["name"], "Ada");
        assert_eq!(view["folders"][0]["reading"]["identity"]["name"], want);
        assert_eq!(view["folders"][0]["reading"]["source"], "local");
        assert_eq!(view["folders"][0]["differs_from_global"], true);
    }

    // A code flow cannot start in a Git folder without an identity; a non-code one can.
    *probe.folder.lock().map_err(|_| "lock")? = None;
    let read = uri.replace("identity?", "identity/read?");
    let (_, view) = send(&daemon, Method::POST, &read, None).await?;
    assert_eq!(view["folders"][0].get("reading"), None);
    let turn = json!({ "title": "Work", "round": 1, "requires": "", "human_gate": false,
        "agent_names": [], "loop_label": null,
        "output_spec": { "requirement": "Optional", "expected_kind": "Text", "description": "" } });
    for (flow, want) in [
        ("tpl_software_factory", StatusCode::UNPROCESSABLE_ENTITY),
        ("tpl_research_report", StatusCode::CREATED),
    ] {
        let (st, body) = send(
            &daemon,
            Method::POST,
            "/api/sessions",
            Some(
                json!({ "project_id": project.id, "flow_id": flow, "title": "S", "brief": "b",
                "yolo_enabled": false, "turns": [turn] }),
            ),
        )
        .await?;
        assert_eq!(st, want, "{flow}: {body}");
        if st == StatusCode::UNPROCESSABLE_ENTITY {
            let err: ApiErrorEnvelope = serde_json::from_value(body)?;
            let field = err
                .fields
                .iter()
                .find(|f| f.code == "missing_git_identity")
                .ok_or("no blocker")?;
            assert!(
                field.message.contains("config user.email '<your email>'"),
                "{}",
                field.message
            );
        }
    }
    daemon.shutdown().await;
    Ok(())
}
