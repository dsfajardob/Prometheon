#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! A session write that meets another write it could not have known of (the driver's, another
//! request's) is read again and redone: a caller that sent no version never gets 409 for it,
//! nothing is lost, and nothing done before the session write is done twice. A caller's own
//! stale version (`If-Match`) is still refused.

mod support;

use std::collections::BTreeSet;

use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_daemon::{DaemonConfig, RunningDaemon};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

async fn send(
    router: Router,
    (host, origin): (String, String),
    method: Method,
    uri: String,
    body: Option<Value>,
) -> TestResult<(StatusCode, Value)> {
    let builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, host)
        .header(header::ORIGIN, origin)
        .header(header::CONTENT_TYPE, "application/json");
    let request = builder.body(body.map_or_else(Body::empty, |b| Body::from(b.to_string())))?;
    let response = router.oneshot(request).await?;
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 16 * 1024 * 1024).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

/// Sends every request at once and answers their statuses and bodies, in order.
async fn send_all(
    daemon: &RunningDaemon,
    requests: Vec<(Method, String, Option<Value>)>,
) -> TestResult<Vec<(StatusCode, Value)>> {
    let addr = (daemon.addr().to_string(), daemon.origin());
    let tasks: Vec<_> = (requests.into_iter())
        .map(|(m, uri, body)| tokio::spawn(send(daemon.router(), addr.clone(), m, uri, body)))
        .collect();
    let mut answers = Vec::new();
    for task in tasks {
        answers.push(task.await??);
    }
    Ok(answers)
}

async fn one(
    daemon: &RunningDaemon,
    m: Method,
    uri: &str,
    body: Option<Value>,
) -> TestResult<Value> {
    let mut answers = send_all(daemon, vec![(m, uri.to_owned(), body)]).await?;
    let (status, body) = answers.pop().ok_or("no answer")?;
    if !status.is_success() {
        return Err(format!("{uri} answered {status}: {body}").into());
    }
    Ok(body)
}

fn card(title: &str) -> Value {
    json!({"title": title, "brief": "", "column": "Backlog", "tags": [], "depends_on_codes": []})
}

/// The requests refused, by their place in the batch.
fn refused(answers: &[(StatusCode, Value)]) -> Vec<String> {
    let failed = answers
        .iter()
        .enumerate()
        .filter(|(_, (s, _))| !s.is_success());
    failed.map(|(i, (s, b))| format!("#{i} {s}: {b}")).collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn card_writes_with_no_version_all_land_and_a_stale_version_is_refused() -> TestResult {
    let (data, folder) = (TempDir::new()?, TempDir::new()?);
    let daemon = support::start_daemon_without_clis(support::accepted(DaemonConfig {
        data_dir: data.path().to_path_buf(),
        host: "127.0.0.1".to_owned(),
        port: 0,
        static_dir: None,
        allowed_origins: Vec::new(),
        plugin_clone_dir: std::env::temp_dir(),
        git_config_global: support::test_git_config(),
    }))
    .await?;
    let project = json!({"name": "Race", "description": "", "root_path": folder.path()});
    let project = one(&daemon, Method::POST, "/api/projects", Some(project)).await?;
    let spec = json!({"title": "Spec", "markdown_body": "# v1\n"});
    let specs = format!(
        "/api/projects/{}/specs",
        project["id"].as_str().unwrap_or_default()
    );
    let spec = one(&daemon, Method::POST, &specs, Some(spec)).await?;
    let spec_id = spec["spec"]["id"].as_str().unwrap_or_default().to_owned();
    let session = json!({"project_id": project["id"], "title": "Race", "brief": "B",
        "yolo_enabled": false, "turns": [], "spec_id": spec_id});
    let session = one(&daemon, Method::POST, "/api/sessions", Some(session)).await?;
    let path = format!(
        "/api/sessions/{}",
        session["id"].as_str().unwrap_or_default()
    );

    // 1. Twenty new cards at once, no version sent: every one lands, each with its own code.
    let posts = (0..20).map(|i| {
        (
            Method::POST,
            format!("{path}/cards"),
            Some(card(&format!("C{i}"))),
        )
    });
    let answers = send_all(&daemon, posts.collect()).await?;
    assert_eq!(
        refused(&answers),
        Vec::<String>::new(),
        "a card write was refused"
    );
    let read = one(&daemon, Method::GET, &path, None).await?;
    let cards = read["cards"].as_array().cloned().unwrap_or_default();
    let codes: BTreeSet<_> = cards.iter().filter_map(|c| c["code"].as_str()).collect();
    assert_eq!(
        (cards.len(), codes.len()),
        (20, 20),
        "lost or doubled cards: {codes:?}"
    );

    // 2. Updates of some cards raced with the delete of another: all of them land.
    let id = |i: usize| {
        cards
            .get(i)
            .and_then(|c| c["id"].as_str())
            .unwrap_or_default()
            .to_owned()
    };
    let mut mixed: Vec<_> = (0..6)
        .map(|i| {
            (
                Method::PATCH,
                format!("{path}/cards/{}", id(i)),
                Some(json!({"title": format!("U{i}")})),
            )
        })
        .collect();
    mixed.push((Method::DELETE, format!("{path}/cards/{}", id(19)), None));
    assert_eq!(
        refused(&send_all(&daemon, mixed).await?),
        Vec::<String>::new()
    );
    let read = one(&daemon, Method::GET, &path, None).await?;
    let titles: BTreeSet<_> = (read["cards"].as_array().into_iter().flatten())
        .filter_map(|c| c["title"].as_str())
        .collect();
    assert_eq!(titles.len(), 19);
    assert!(
        (0..6).all(|i| titles.contains(format!("U{i}").as_str())),
        "{titles:?}"
    );

    // 3. The caller's own stale version is still its 409 `stale_version`.
    let stale = Request::builder()
        .method(Method::PATCH)
        .uri(&path)
        .header(header::HOST, daemon.addr().to_string())
        .header(header::ORIGIN, daemon.origin())
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::IF_MATCH, "1")
        .body(Body::from(json!({"title": "Late"}).to_string()))?;
    let response = daemon.router().oneshot(stale).await?;
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let body: Value = serde_json::from_slice(&to_bytes(response.into_body(), 1 << 20).await?)?;
    assert_eq!(body["fields"][0]["code"], "stale_version", "{body}");

    // 4a. Each spec revision raced with card writes lands, with exactly one new version each.
    let stored = async || -> TestResult<usize> {
        let spec = one(&daemon, Method::GET, &format!("/api/specs/{spec_id}"), None).await?;
        Ok(spec["versions"].as_array().map_or(0, Vec::len))
    };
    for v in 2..7 {
        let revise = json!({"markdown_body": format!("# v{v}\n")});
        let mut race = vec![(Method::POST, format!("{path}/spec/revise"), Some(revise))];
        let cards = (0..6).map(|i| {
            (
                Method::POST,
                format!("{path}/cards"),
                Some(card(&format!("R{v}.{i}"))),
            )
        });
        race.extend(cards);
        let answers = send_all(&daemon, race).await?;
        assert_eq!(refused(&answers), Vec::<String>::new(), "revision to v{v}");
        assert_eq!(answers[0].1["spec_version"].as_u64(), Some(v));
        assert_eq!(
            stored().await?,
            usize::try_from(v)?,
            "versions stored after v{v}"
        );
    }

    // 4b. Five revisions at once: none fails on the store; each lands or is told that another
    // revision came first, and the session never goes back below the highest version answered.
    let race = (0..5).map(|i| {
        (
            Method::POST,
            format!("{path}/spec/revise"),
            Some(json!({"markdown_body": format!("# c{i}\n")})),
        )
    });
    let answers = send_all(&daemon, race.collect()).await?;
    let mut answered = Vec::new();
    for (status, body) in &answers {
        match body["spec_version"].as_u64() {
            Some(v) if status.is_success() => answered.push(v),
            _ => assert_eq!(
                (*status, &body["fields"][0]["code"]),
                (StatusCode::CONFLICT, &json!("spec_revised_meanwhile")),
                "{body}"
            ),
        }
    }
    let read = one(&daemon, Method::GET, &path, None).await?;
    assert_eq!(
        read["spec_version"].as_u64(),
        answered.iter().copied().max(),
        "answered {answered:?}"
    );
    daemon.shutdown().await;
    Ok(())
}

/// A spec revision would take cards away from a running round: 409 `session_running`, nothing
/// changed. Paused, the session is revised.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_spec_revision_is_refused_while_the_session_runs_and_taken_when_paused() -> TestResult {
    let (data, folder) = (TempDir::new()?, TempDir::new()?);
    let daemon = support::start_daemon_without_clis(support::accepted(DaemonConfig {
        data_dir: data.path().to_path_buf(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    }))
    .await?;
    let project = json!({"name": "Run", "description": "", "root_path": folder.path()});
    let project = one(&daemon, Method::POST, "/api/projects", Some(project)).await?;
    let id = project["id"].as_str().unwrap_or_default();
    let spec = json!({"title": "Spec", "markdown_body": "# v1\n"});
    let spec = one(
        &daemon,
        Method::POST,
        &format!("/api/projects/{id}/specs"),
        Some(spec),
    )
    .await?;
    let session = json!({"project_id": id, "title": "Run", "brief": "B", "yolo_enabled": false,
        "turns": [], "spec_id": spec["spec"]["id"]});
    let session = one(&daemon, Method::POST, "/api/sessions", Some(session)).await?;
    let path = format!(
        "/api/sessions/{}",
        session["id"].as_str().unwrap_or_default()
    );
    one(
        &daemon,
        Method::POST,
        &format!("{path}/cards"),
        Some(card("Kept")),
    )
    .await?;
    let revise = json!({"markdown_body": "# v2\n", "reset_cards": true});
    for (status, answer) in [
        ("Running", StatusCode::CONFLICT),
        ("Paused", StatusCode::OK),
    ] {
        let set = json!({"status": status});
        one(&daemon, Method::PATCH, &path, Some(set)).await?;
        let uri = format!("{path}/spec/revise");
        let mut answers =
            send_all(&daemon, vec![(Method::POST, uri, Some(revise.clone()))]).await?;
        let (got, body) = answers.pop().ok_or("no answer")?;
        assert_eq!(got, answer, "{status}: {body}");
        if got == StatusCode::CONFLICT {
            assert_eq!(body["fields"][0]["code"], "session_running", "{body}");
            assert_eq!(
                body["detail"], "Pause the session to revise its spec",
                "{body}"
            );
            let read = one(&daemon, Method::GET, &path, None).await?;
            assert_eq!(read["cards"][0]["title"], "Kept", "{read}");
            assert_eq!(read["spec_version"], session["spec_version"], "{read}");
        }
    }
    daemon.shutdown().await;
    Ok(())
}
