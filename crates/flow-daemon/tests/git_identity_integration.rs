#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! IDENTITY-02 over the daemon's router, with real git and a sandboxed global config: no test
//! reads the developer's own Git identity.

mod support;

use std::{path::Path, process::Stdio, sync::Arc};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    ApiErrorEnvelope, CliProviderDetector, HarnessDetection, IdentityOverview, Project,
    SessionPreflightResponse,
};
use flow_daemon::{DaemonConfig, RunningDaemon, start_daemon_with_detector};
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

/// git with the sandbox as HOME and global config, never the developer's.
fn git(dir: &Path, home: &Path, args: &[&str]) -> TestResult {
    let status = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home)
        .env("GIT_CONFIG_GLOBAL", home.join(".gitconfig"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .stdin(Stdio::null())
        .status()?;
    assert!(status.success(), "git {args:?}");
    Ok(())
}

async fn send(
    daemon: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Option<Value>,
) -> TestResult<(StatusCode, Value)> {
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, daemon.addr().to_string())
        .header(header::ORIGIN, daemon.origin())
        .header(header::CONTENT_TYPE, "application/json")
        .body(body.map_or_else(Body::empty, |b| Body::from(b.to_string())))?;
    let response = daemon.router().oneshot(request).await?;
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 1 << 22).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

fn folder_name(view: &IdentityOverview) -> Option<&str> {
    let folder = view.folders.first()?;
    folder.reading.as_ref().map(|r| r.identity.name.as_str())
}

#[tokio::test]
async fn identity_routes_and_launch_guard() -> TestResult {
    let tmp = TempDir::new()?;
    let (home, repo) = (tmp.path().join("home"), tmp.path().join("repo"));
    std::fs::create_dir_all(&home)?;
    std::fs::create_dir_all(&repo)?;
    let gitconfig = home.join(".gitconfig");
    std::fs::write(
        &gitconfig,
        "[user]\n\tname = Ada\n\temail = ada@example.invalid\n",
    )?;
    git(&repo, &home, &["init", "-q"])?;
    git(&repo, &home, &["config", "user.name", "Bob"])?;
    let config = DaemonConfig {
        data_dir: tmp.path().join("data"),
        port: 0,
        git_config_global: Some(gitconfig.clone()),
        ..DaemonConfig::default()
    };
    let daemon = start_daemon_with_detector(support::accepted(config), Arc::new(NoClis)).await?;
    let (st, project) = send(
        &daemon,
        Method::POST,
        "/api/projects",
        Some(json!({ "name": "Id", "description": "", "root_path": repo })),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);
    let project: Project = serde_json::from_value(project)?;
    let get = format!("/api/git/identity?project_id={}", project.id);
    let post = get.replace("identity?", "identity/read?");

    // (method, local user.name now, folder name answered, stale): a GET only looks, so a folder
    // never read is stale and a change shows only after the POST reads it again.
    for (method, now, want, stale) in [
        (Method::GET, "Bob", None, true),
        (Method::POST, "Bob", Some("Bob"), false),
        (Method::GET, "Cy", Some("Bob"), false),
        (Method::POST, "Cy", Some("Cy"), false),
    ] {
        git(&repo, &home, &["config", "user.name", now])?;
        let uri = if method == Method::POST { &post } else { &get };
        let (st, view) = send(&daemon, method, uri, None).await?;
        assert_eq!(st, StatusCode::OK, "{view}");
        let view: IdentityOverview = serde_json::from_value(view)?;
        assert_eq!(
            view.global.as_ref().map(|g| g.identity.name.as_str()),
            Some("Ada")
        );
        assert_eq!((folder_name(&view), view.folders[0].stale), (want, stale));
        assert_eq!(view.folders[0].read, want.is_some());
        assert!(view.read && view.commands[0].contains("--global"));
        assert!(view.folders[0].differs_from_global);
    }

    // Without any identity a code flow cannot start (and its preflight says so); a non-code
    // flow can.
    std::fs::write(&gitconfig, "")?;
    git(&repo, &home, &["config", "--unset", "user.name"])?;
    let (_, view) = send(&daemon, Method::POST, &post, None).await?;
    let view: IdentityOverview = serde_json::from_value(view)?;
    assert_eq!(folder_name(&view), None);
    // Known missing, not unknown: read, with nothing found.
    assert!(view.read && view.global.is_none() && view.folders[0].read);
    let launch = |flow: &str| {
        json!({ "project_id": project.id, "flow_id": flow, "title": "S", "brief": "b",
            "yolo_enabled": false, "turns": [{ "title": "Work", "round": 1, "requires": "",
            "human_gate": false, "agent_names": [], "loop_label": null,
            "output_spec": { "requirement": "Optional", "expected_kind": "Text",
                "description": "" } }] })
    };
    let (st, body) = send(
        &daemon,
        Method::POST,
        "/api/sessions/preflight",
        Some(launch("tpl_software_factory")),
    )
    .await?;
    assert_eq!(st, StatusCode::OK, "{body}");
    let preflight: SessionPreflightResponse = serde_json::from_value(body)?;
    assert_eq!(preflight.missing_git_identity.map(|m| m.len()), Some(1));
    for (flow, want) in [
        ("tpl_software_factory", StatusCode::UNPROCESSABLE_ENTITY),
        ("tpl_research_report", StatusCode::CREATED),
    ] {
        let (st, body) = send(&daemon, Method::POST, "/api/sessions", Some(launch(flow))).await?;
        assert_eq!(st, want, "{flow}: {body}");
        if st == StatusCode::UNPROCESSABLE_ENTITY {
            let err: ApiErrorEnvelope = serde_json::from_value(body)?;
            let field = err.fields.iter().find(|f| f.code == "missing_git_identity");
            let message = field.map(|f| f.message.as_str()).unwrap_or_default();
            // The commands travel as data, never inside the message.
            assert!(
                !message.contains('\n') && !message.contains("git "),
                "{err:?}"
            );
            let missing = err.missing_git_identity.unwrap_or_default();
            assert_eq!(missing.len(), 1);
            assert!(
                missing[0].commands[1].ends_with("config user.email '<your email>'"),
                "{missing:?}"
            );
        }
    }
    daemon.shutdown().await;
    Ok(())
}
