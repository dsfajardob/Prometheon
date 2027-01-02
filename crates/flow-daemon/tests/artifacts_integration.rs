#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

mod support;

use axum::{
    body::{Body, to_bytes},
    http::{HeaderMap, Method, Request, StatusCode, header},
};
use flow_contracts::{
    ArtifactRecord, ArtifactType, AssetStore, Blake3Hash, CardId, Project, SessionId, TurnId,
};
use flow_daemon::{DaemonConfig, RunningDaemon};
use serde_json::json;
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

async fn get(daemon: &RunningDaemon, uri: &str) -> TestResult<(StatusCode, HeaderMap, Vec<u8>)> {
    let req = Request::builder()
        .method(Method::GET)
        .uri(uri)
        .header(header::HOST, daemon.addr().to_string())
        .body(Body::empty())?;
    let resp = daemon.router().oneshot(req).await?;
    let (status, headers) = (resp.status(), resp.headers().clone());
    Ok((
        status,
        headers,
        to_bytes(resp.into_body(), 1 << 22).await?.to_vec(),
    ))
}

fn record(
    id: &str,
    ty: ArtifactType,
    mime: &str,
    name: &str,
    chat: Option<&str>,
) -> ArtifactRecord {
    ArtifactRecord {
        id: id.to_owned(),
        session_id: SessionId::new("ses_a"),
        turn_id: TurnId::new(if chat.is_some() { "trn_2" } else { "trn_1" }),
        card_id: (id == "art_md").then(|| CardId::new("crd_1")),
        chat_id: chat.map(str::to_owned),
        invocation_id: None,
        producer: "node_1".to_owned(),
        iteration: 1,
        name: name.to_owned(),
        relative_path: format!("artifacts/{name}"),
        artifact_type: ty,
        mime: mime.to_owned(),
        blake3_hash: Blake3Hash::new(""),
        size_bytes: 0,
        created_at_utc_ms: 1,
    }
}

#[tokio::test]
async fn artifacts_are_filtered_sandboxed_and_offloaded_above_64_kb() -> TestResult {
    let tmp = TempDir::new()?;
    let project_dir = tmp.path().join("proj");
    tokio::fs::create_dir_all(&project_dir).await?;
    let daemon = support::start_daemon_without_clis(support::accepted(DaemonConfig {
        data_dir: tmp.path().join("data"),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    }))
    .await?;
    let req = Request::builder()
        .method(Method::POST)
        .uri("/api/projects")
        .header(header::HOST, daemon.addr().to_string())
        .header(header::ORIGIN, daemon.origin())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(serde_json::to_vec(
            &json!({ "name": "A", "description": "", "root_path": project_dir }),
        )?))?;
    let resp = daemon.router().oneshot(req).await?;
    let bytes = to_bytes(resp.into_body(), 1 << 20).await?;
    let project: Project = serde_json::from_slice(&bytes)
        .map_err(|e| format!("{e}: {}", String::from_utf8_lossy(&bytes)))?;

    let store = daemon.state().workspaces.open(&project.root_path).await?;
    let assets = store.paths().assets.clone();
    let big = "é".repeat(40 * 1024) + "end";
    let seeds = [
        (
            "art_md",
            ArtifactType::Document,
            "text/markdown",
            "a.md",
            None,
            "# Hi".to_owned(),
        ),
        (
            "art_html",
            ArtifactType::Attachment,
            "text/html",
            "p a.html",
            None,
            "<script>1</script>".to_owned(),
        ),
        (
            "art_svg",
            ArtifactType::Image,
            "image/svg+xml",
            "i.svg",
            Some("chat_1"),
            "<svg/>".to_owned(),
        ),
        (
            "art_big",
            ArtifactType::LogBundle,
            "text/plain",
            "big.log",
            Some("chat_1"),
            big.clone(),
        ),
    ];
    for (id, ty, mime, name, chat, text) in seeds {
        let stored = store
            .db()
            .store_text_with_64k_offload(&assets, record(id, ty, mime, name, chat), &text)
            .await?;
        assert_eq!(stored.offloaded, id == "art_big", "{id}");
        assert_eq!(stored.record.size_bytes, text.len() as u64);
    }
    let big_row = store
        .db()
        .get_artifact("art_big")
        .await?
        .ok_or("missing big")?;
    assert!(big_row.content_text.len() <= 64 * 1024 && big.starts_with(&big_row.content_text));
    assert!(
        store
            .asset_store()
            .blob_path(&big_row.record.blake3_hash)
            .is_ok()
    );

    // Filter enforcement.
    let (st, _, _) = get(&daemon, "/api/artifacts").await?;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let filters: [(&str, &[&str]); 6] = [
        (
            "session_id=ses_a",
            &["art_md", "art_html", "art_svg", "art_big"],
        ),
        ("turn_id=trn_1", &["art_md", "art_html"]),
        ("card_id=crd_1", &["art_md"]),
        ("chat_id=chat_1", &["art_svg", "art_big"]),
        ("type=log_bundle", &["art_big"]),
        ("session_id=ses_other", &[]),
    ];
    for (query, expected) in filters {
        let (st, _, body) = get(&daemon, &format!("/api/artifacts?{query}")).await?;
        assert_eq!(st, StatusCode::OK, "{query}");
        let rows: Vec<ArtifactRecord> = serde_json::from_slice(&body)?;
        let mut ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
        let mut want = expected.to_vec();
        ids.sort_unstable();
        want.sort_unstable();
        assert_eq!(ids, want, "{query}");
    }

    // Sandbox headers, inline allowlist, attachment download and offload round-trip.
    let cases = [
        ("art_md", "inline", b"# Hi".to_vec()),
        (
            "art_html",
            "attachment; filename=\"p_a.html\"",
            b"<script>1</script>".to_vec(),
        ),
        (
            "art_svg",
            "attachment; filename=\"i.svg\"",
            b"<svg/>".to_vec(),
        ),
        ("art_big", "inline", big.as_bytes().to_vec()),
    ];
    for (id, disposition, body_want) in cases {
        let (st, headers, body) = get(&daemon, &format!("/api/artifacts/{id}/content")).await?;
        assert_eq!(st, StatusCode::OK, "{id}");
        assert_eq!(headers[header::CONTENT_SECURITY_POLICY], "sandbox", "{id}");
        assert_eq!(headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff", "{id}");
        assert_eq!(headers["cross-origin-resource-policy"], "same-site", "{id}");
        assert_eq!(headers[header::CONTENT_DISPOSITION], disposition, "{id}");
        assert_eq!(body, body_want, "{id}");
    }
    // `?download=1` forces an attachment even for an inline-safe type, keeping the sandbox.
    let (st, headers, body) = get(&daemon, "/api/artifacts/art_md/content?download=1").await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        headers[header::CONTENT_DISPOSITION],
        "attachment; filename=\"a.md\""
    );
    assert_eq!(headers[header::CONTENT_SECURITY_POLICY], "sandbox");
    assert_eq!(headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
    assert_eq!(body, b"# Hi".to_vec());
    let (st, _, _) = get(&daemon, "/api/artifacts/art_none/content").await?;
    assert_eq!(st, StatusCode::NOT_FOUND);

    daemon.shutdown().await;
    Ok(())
}
