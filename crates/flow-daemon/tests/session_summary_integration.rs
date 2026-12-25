#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! SUMMARY-02: the summary is read from stored records, and the shareable report is one
//! self-contained HTML file with no web address, home folder or environment value in it, written
//! into the workspace and without the parts left out.

mod support;

use std::path::Path;

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    ArtifactRecord, ArtifactType, Blake3Hash, CardId, SessionId, SessionSummaryResponse,
    ShareableReportPart, ShareableReportPreview, TurnId,
};
use flow_daemon::{DaemonConfig, RunningDaemon};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

async fn boot(data: &Path) -> TestResult<RunningDaemon> {
    let config = DaemonConfig {
        data_dir: data.to_path_buf(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    Ok(support::start_daemon_without_clis(support::accepted(config)).await?)
}

async fn send(
    d: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Value,
) -> TestResult<(StatusCode, Vec<u8>)> {
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .header(header::CONTENT_TYPE, "application/json")
        .body(if body.is_null() {
            Body::empty()
        } else {
            Body::from(body.to_string())
        })?;
    let resp = d.router().oneshot(req).await?;
    let status = resp.status();
    Ok((status, to_bytes(resp.into_body(), 16 << 20).await?.to_vec()))
}

async fn json_of(d: &RunningDaemon, method: Method, uri: &str, body: Value) -> TestResult<Value> {
    let (status, bytes) = send(d, method, uri, body).await?;
    let value: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    assert!(status.is_success(), "{uri}: {status} {value}");
    Ok(value)
}

fn artifact(
    sid: &SessionId,
    id: &str,
    kind: ArtifactType,
    mime: &str,
    name: &str,
    card: Option<&CardId>,
) -> ArtifactRecord {
    ArtifactRecord {
        id: id.to_owned(),
        session_id: sid.clone(),
        turn_id: TurnId::new("trn_1"),
        card_id: card.cloned(),
        chat_id: None,
        invocation_id: None,
        producer: "node".to_owned(),
        iteration: 1,
        name: name.to_owned(),
        relative_path: format!("artifacts/{name}"),
        artifact_type: kind,
        mime: mime.to_owned(),
        blake3_hash: Blake3Hash::new(""),
        size_bytes: 0,
        created_at_utc_ms: 1,
    }
}

#[tokio::test]
async fn the_summary_reads_records_and_the_report_is_one_clean_file() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let d = boot(data.path()).await?;
    let project = json_of(
        &d,
        Method::POST,
        "/api/projects",
        json!({"name": "P", "description": "", "root_path": ws.path()}),
    )
    .await?;
    let session = json!({"project_id": project["id"], "title": "Form checks", "brief": "b", "yolo_enabled": false, "turns": []});
    let session = json_of(&d, Method::POST, "/api/sessions", session).await?;
    let sid = SessionId::new(session["id"].as_str().ok_or("no session id")?);
    let card =
        json!({"title": "T", "brief": "", "column": "Backlog", "tags": [], "depends_on_codes": []});
    let with_card = json_of(
        &d,
        Method::POST,
        &format!("/api/sessions/{sid}/cards"),
        card,
    )
    .await?;
    let cid = CardId::new(with_card["cards"][0]["id"].as_str().ok_or("no card id")?);

    // An environment value of this process, a home folder and a web address in the records.
    let home = std::env::var("HOME")?;
    let env_value = std::env::var("CARGO_PKG_NAME")?;
    let store = d.state().workspaces.open(ws.path()).await?;
    let assets = store.paths().assets.clone();
    let rows = [
        (artifact(&sid, "art_doc", ArtifactType::Document, "text/markdown", "notes.md", None), format!("See https://example.com/x, {home}/notes.txt and {env_value}.")),
        (artifact(&sid, "art_diff", ArtifactType::CodeDiff, "text/x-diff", "card.diff", Some(&cid)), "diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1 +1,2 @@\n-old\n+new\n+more\n".to_owned()),
        (artifact(&sid, "art_img", ArtifactType::Image, "image/png", "screen.png", Some(&cid)), "PNG".to_owned()),
    ];
    for (record, text) in rows {
        store
            .db()
            .store_text_with_64k_offload(&assets, record, &text)
            .await?;
    }

    let summary: SessionSummaryResponse = serde_json::from_value(
        json_of(
            &d,
            Method::GET,
            &format!("/api/sessions/{sid}/summary"),
            Value::Null,
        )
        .await?,
    )?;
    let files: Vec<_> = summary
        .report
        .changes
        .files
        .iter()
        .map(|f| (f.path.as_str(), f.insertions, f.deletions))
        .collect();
    assert_eq!(files, [("src/a.rs", 2, 1)]);
    assert_eq!(summary.report.unfinished.len(), 1);
    assert_eq!(
        summary
            .report
            .images
            .iter()
            .map(|i| i.name.as_str())
            .collect::<Vec<_>>(),
        ["screen.png"]
    );
    assert!(
        summary.markdown.starts_with("# Form checks"),
        "{}",
        summary.markdown
    );

    let preview: ShareableReportPreview = serde_json::from_value(
        json_of(
            &d,
            Method::POST,
            &format!("/api/sessions/{sid}/shareable-report/preview"),
            Value::Null,
        )
        .await?,
    )?;
    let items: Vec<_> = preview.sections.iter().map(|s| (s.part, s.items)).collect();
    assert_eq!(
        &items[..3],
        [
            (ShareableReportPart::Summary, 1),
            (ShareableReportPart::Documents, 1),
            (ShareableReportPart::Diffs, 1)
        ]
    );
    assert_eq!(items.last(), Some(&(ShareableReportPart::Screenshots, 1)));

    let (status, html) = send(
        &d,
        Method::POST,
        &format!("/api/sessions/{sid}/shareable-report"),
        json!({"exclude": ["replay", "diffs"]}),
    )
    .await?;
    assert_eq!(status, StatusCode::OK);
    let html = String::from_utf8(html)?;
    assert!(html.starts_with("<!DOCTYPE html>"));
    for part in [
        "<h2>Summary</h2>",
        "<h2>Documents</h2>",
        "<h2>Timeline</h2>",
        "<h2>What it looks like</h2>",
        "data:image/png;base64,UE5H",
    ] {
        assert!(html.contains(part), "missing {part}");
    }
    for left_out in ["<h2>Replay</h2>", "<h2>Changes</h2>"] {
        assert!(!html.contains(left_out), "kept {left_out}");
    }
    for leak in [
        "http://",
        "https://",
        "src=\"http",
        home.as_str(),
        env_value.as_str(),
    ] {
        assert!(!html.contains(leak), "the report holds {leak}");
    }
    let reports = ws
        .path()
        .join(".prometheon/sessions")
        .join(sid.as_str())
        .join("reports");
    let written: Vec<_> = std::fs::read_dir(&reports)?.collect::<Result<_, _>>()?;
    assert_eq!(written.len(), 1);
    assert_eq!(std::fs::read_to_string(written[0].path())?, html);
    Ok(())
}
