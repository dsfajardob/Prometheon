//! ASSET-04E: a scene an agent wrote, served for its own browser tab on a daemon that finds no
//! CLI: only the files of its stored list, from the kept bytes, under a sandbox that lets the
//! page run script and reach nothing; and a write sent with the origin of a sandboxed page is
//! refused.

#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

mod support;

use std::path::PathBuf;

use axum::{
    body::{Body, to_bytes},
    http::{HeaderMap, Method, Request, StatusCode, header},
};
use flow_contracts::{
    AssetHandle, AssetKind, AssetMadeBy, AssetStore, NodeId, RunId, SceneFile, SceneManifest,
    SessionId,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon,
    asset_catalog_db::{CollectedFile, CollectedNodeRun},
};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const POLICY: &str = "sandbox allow-scripts; default-src 'self'; connect-src 'none'; form-action 'none'; base-uri 'none'";

struct Http {
    tmp: TempDir,
    daemon: RunningDaemon,
    root: PathBuf,
    sid: SessionId,
}

type Answer = (StatusCode, HeaderMap, Vec<u8>);

/// A request with the headers `with` (an `Origin`, a `Sec-Fetch-Site`) beside the host.
async fn send_to(
    daemon: &RunningDaemon,
    method: Method,
    uri: &str,
    with: &[(&str, &str)],
    body: Value,
) -> TestResult<Answer> {
    let mut req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, daemon.addr().to_string())
        .header(header::CONTENT_TYPE, "application/json");
    for (name, value) in with {
        req = req.header(*name, *value);
    }
    let req = req.body(Body::from(serde_json::to_vec(&body)?))?;
    let resp = daemon.router().oneshot(req).await?;
    let (status, headers) = (resp.status(), resp.headers().clone());
    Ok((
        status,
        headers,
        to_bytes(resp.into_body(), 1 << 20).await?.to_vec(),
    ))
}

async fn send(
    h: &Http,
    method: Method,
    uri: &str,
    with: &[(&str, &str)],
    body: Value,
) -> TestResult<Answer> {
    send_to(&h.daemon, method, uri, with, body).await
}

async fn get(h: &Http, uri: &str) -> TestResult<Answer> {
    let origin = h.daemon.origin();
    send(h, Method::GET, uri, &[("origin", &origin)], Value::Null).await
}

async fn boot() -> TestResult<Http> {
    let tmp = TempDir::new()?;
    let dir = tmp.path().join("proj");
    std::fs::create_dir_all(&dir)?;
    let daemon = support::start_daemon_without_clis(support::accepted(DaemonConfig {
        data_dir: tmp.path().join("data"),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    }))
    .await?;
    let origin = daemon.origin();
    let body = json!({ "name": "Scenes", "description": "", "root_path": dir });
    let (_, _, raw) = send_to(
        &daemon,
        Method::POST,
        "/api/projects",
        &[("origin", &origin)],
        body,
    )
    .await?;
    let project: Value = serde_json::from_slice(&raw)?;
    let root = PathBuf::from(project["root_path"].as_str().ok_or("no root")?);
    let body = json!({ "project_id": project["id"], "title": "S", "brief": "B",
        "yolo_enabled": false, "turns": [] });
    let (_, _, raw) = send_to(
        &daemon,
        Method::POST,
        "/api/sessions",
        &[("origin", &origin)],
        body,
    )
    .await?;
    let session: Value = serde_json::from_slice(&raw)?;
    let sid = SessionId::new(session["id"].as_str().ok_or("no session")?);
    Ok(Http {
        tmp,
        daemon,
        root,
        sid,
    })
}

/// Keeps `files` (path, type, bytes) as one asset of the session at `assets/scene`, of `kind`,
/// with a scene list when `scene` is set; answers the address of its scene.
async fn keep(
    h: &Http,
    kind: AssetKind,
    scene: bool,
    files: &[(&str, &str, &[u8])],
) -> TestResult<String> {
    let store = h.daemon.state().workspaces.open(&h.root).await?;
    let node = NodeId::new("worker");
    let mut listed = Vec::new();
    for (path, mime, bytes) in files {
        let kept = store
            .asset_store()
            .put_bytes(bytes, "file", AssetKind::Code, mime, &node)
            .await?;
        listed.push(SceneFile {
            path: (*path).to_owned(),
            hash: kept.hash,
            mime: (*mime).to_owned(),
            size_bytes: kept.size_bytes,
        });
    }
    let entry = listed.first().ok_or("no files")?.clone();
    let file = AssetHandle {
        hash: entry.hash.clone(),
        kind,
        mime: entry.mime.clone(),
        size_bytes: entry.size_bytes,
        filename: entry.path.clone(),
        producer_node: node.clone(),
    };
    let run = CollectedNodeRun {
        session_id: Some(h.sid.clone()),
        turn_id: None,
        card_id: None,
        run_id: RunId::new("run_1"),
        node_id: node,
        iteration: 1,
        invocation_id: None,
        agent_id: None,
        folder_id: None,
    };
    let collected = CollectedFile {
        relative_path: "assets/scene".to_owned(),
        file,
        measures: None,
        scene: scene.then(|| SceneManifest {
            entry: entry.path.clone(),
            files: listed,
        }),
        description: None,
        made_by: AssetMadeBy::NotReported,
        in_lfs: false,
    };
    let kept = store
        .db()
        .keep_collected_assets(&run, vec![collected])
        .await?;
    Ok(format!(
        "/api/sessions/{}/assets/{}/scene",
        h.sid,
        kept.first().ok_or("not kept")?.id
    ))
}

fn assert_sandboxed(headers: &HeaderMap, what: &str) {
    let value = |name: &str| {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
    };
    assert_eq!(value("content-security-policy"), POLICY, "{what}");
    assert_eq!(value("x-content-type-options"), "nosniff", "{what}");
    assert_eq!(value("referrer-policy"), "no-referrer", "{what}");
    assert_eq!(
        value("cross-origin-resource-policy"),
        "cross-origin",
        "{what}"
    );
    assert_eq!(value("content-disposition"), "", "{what}: opens in its tab");
}

#[tokio::test]
async fn every_listed_file_is_its_kept_bytes_with_its_type_under_the_sandbox() -> TestResult {
    let h = boot().await?;
    let files: [(&str, &str, &[u8]); 3] = [
        (
            "index.html",
            "text/html",
            b"<script src=\"js/app.js\"></script>",
        ),
        ("js/app.js", "text/javascript", b"document.title = 'fox';"),
        ("style.css", "text/css", b"body { margin: 0 }"),
    ];
    let scene = keep(&h, AssetKind::Scene, true, &files).await?;
    // The project's folder holds other bytes: they are never what is served.
    std::fs::create_dir_all(h.root.join("assets/scene/js"))?;
    std::fs::write(h.root.join("assets/scene/index.html"), "changed")?;
    for (path, mime, bytes) in files {
        let (status, headers, body) = get(&h, &format!("{scene}/{path}")).await?;
        assert_eq!((status, body.as_slice()), (StatusCode::OK, bytes), "{path}");
        assert_eq!(
            headers.get("content-type").and_then(|v| v.to_str().ok()),
            Some(mime)
        );
        assert_sandboxed(&headers, path);
    }
    Ok(())
}

#[tokio::test]
async fn what_is_not_a_plain_listed_file_of_a_scene_is_404_and_nothing_else_is_read() -> TestResult
{
    let h = boot().await?;
    let picture = keep(
        &h,
        AssetKind::Image,
        false,
        &[("index.html", "text/html", b"<p>")],
    )
    .await?;
    // A list that names what a scene can never hold: each is refused before the list is read.
    let scene = keep(
        &h,
        AssetKind::Scene,
        true,
        &[
            ("index.html", "text/html", b"<p>"),
            ("../up.txt", "text/plain", b"up"),
            ("/abs.txt", "text/plain", b"abs"),
            (".prometheon/store.db", "text/plain", b"db"),
        ],
    )
    .await?;
    std::fs::create_dir_all(h.root.join("assets/scene"))?;
    std::fs::write(h.tmp.path().join("outside.txt"), "outside")?;
    #[cfg(unix)]
    std::os::unix::fs::symlink(
        h.tmp.path().join("outside.txt"),
        h.root.join("assets/scene/link.txt"),
    )?;
    for uri in [
        format!("{picture}/index.html"),
        "/api/sessions/ses_missing/assets/asc_missing/scene/index.html".to_owned(),
        format!("{scene}/../up.txt"),
        format!("{scene}/..%2Fup.txt"),
        format!("{scene}/%2Fabs.txt"),
        format!("{scene}/.prometheon/store.db"),
        format!("{scene}/link.txt"),
        format!("{scene}/missing.js"),
    ] {
        let (status, headers, body) = get(&h, &uri).await?;
        assert_eq!(
            status,
            StatusCode::NOT_FOUND,
            "{uri}: {}",
            String::from_utf8_lossy(&body)
        );
        assert_sandboxed(&headers, &uri);
    }
    Ok(())
}

#[tokio::test]
async fn the_scenes_own_page_reads_its_files_and_can_write_nothing_nor_read_elsewhere() -> TestResult
{
    let h = boot().await?;
    let scene = keep(
        &h,
        AssetKind::Scene,
        true,
        &[("index.html", "text/html", b"<p>")],
    )
    .await?;
    let page = format!("{scene}/index.html");
    let session = format!("/api/sessions/{}", h.sid);
    let elsewhere = [scene.replace("/scene", "/content"), session.clone()];
    // What a sandboxed page sends: an opaque origin, in no-cors and in CORS mode.
    let opaque: [&[(&str, &str)]; 2] = [
        &[("sec-fetch-site", "cross-site")],
        &[("origin", "null"), ("sec-fetch-site", "cross-site")],
    ];
    for with in opaque {
        for method in [Method::GET, Method::HEAD] {
            let (status, headers, _) = send(&h, method.clone(), &page, with, Value::Null).await?;
            assert_eq!(status, StatusCode::OK, "{method} {with:?}");
            assert_sandboxed(&headers, &page);
            let cors = headers.get("access-control-allow-origin");
            assert!(cors.is_none(), "{method} {with:?}: readable by {cors:?}");
        }
        let body = json!({ "title": "Taken" });
        for method in [Method::POST, Method::PATCH, Method::DELETE] {
            for uri in [&page, &session, &"/api/sessions".to_owned()] {
                let (status, _, _) = send(&h, method.clone(), uri, with, body.clone()).await?;
                assert_eq!(status, StatusCode::FORBIDDEN, "{method} {uri} {with:?}");
            }
        }
        for uri in &elsewhere {
            let (status, _, _) = send(&h, Method::GET, uri, with, Value::Null).await?;
            assert_eq!(status, StatusCode::FORBIDDEN, "GET {uri} {with:?}");
        }
    }
    let (status, _, raw) = get(&h, &session).await?;
    let still: Value = serde_json::from_slice(&raw)?;
    assert_eq!(
        (status, still["title"].as_str()),
        (StatusCode::OK, Some("S"))
    );
    Ok(())
}
