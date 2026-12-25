#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! SUMMARY-02: the summary is read from stored records, and the shareable report is one
//! self-contained HTML file with no web address, home folder, environment value or key-shaped
//! value in it (an SVG picture's text included), written into the workspace and without the parts
//! left out. A saved `code_diff` artifact gives no "What changed" (Line B SUMMARY review).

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

/// The bytes of a standard base64 text (the report's `data:` pictures).
fn unbase64(text: &str) -> Vec<u8> {
    const ABC: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let sextets: Vec<u32> = text
        .bytes()
        .filter_map(|c| ABC.iter().position(|&a| a == c))
        .filter_map(|i| u32::try_from(i).ok())
        .collect();
    let mut out = Vec::new();
    for chunk in sextets.chunks(4) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0_u32, |n, (i, s)| n | (s << (18 - 6 * i)));
        let bytes = n.to_be_bytes();
        out.extend_from_slice(bytes.get(1..chunk.len()).unwrap_or_default());
    }
    out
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
    // A key-shaped value, and an SVG picture holding it with a home folder and a web address.
    let key = "sk-test-0123456789abcdefABCDEF";
    let svg = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\"><text>{home}/chart.txt {key} https://example.com/t.png</text></svg>"
    );
    let rows = [
        (artifact(&sid, "art_doc", ArtifactType::Document, "text/markdown", "notes.md", None), format!("See https://example.com/x, {home}/notes.txt and {env_value}.")),
        (artifact(&sid, "art_diff", ArtifactType::CodeDiff, "text/x-diff", "card.diff", Some(&cid)), "diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1 +1,2 @@\n-old\n+new\n+more\n".to_owned()),
        (artifact(&sid, "art_img", ArtifactType::Image, "image/png", "screen.png", Some(&cid)), "PNG".to_owned()),
        (artifact(&sid, "art_svg", ArtifactType::Image, "image/svg+xml", "chart.svg", Some(&cid)), svg.clone()),
    ];
    for (record, text) in rows {
        store
            .db()
            .store_text_with_64k_offload(&assets, record, &text)
            .await?;
    }
    // The store masks keys on write; a picture stored before that, or by another path, may not.
    sqlx::query("UPDATE artifacts SET content_text = ?1 WHERE id = 'art_svg'")
        .bind(&svg)
        .execute(store.db().pool())
        .await?;

    let summary: SessionSummaryResponse = serde_json::from_value(
        json_of(
            &d,
            Method::GET,
            &format!("/api/sessions/{sid}/summary"),
            Value::Null,
        )
        .await?,
    )?;
    // The saved `code_diff` is a reset cut run's patch or a captured file, not what changed.
    assert!(
        summary.report.changes.files.is_empty(),
        "{:?}",
        summary.report.changes
    );
    assert_eq!(
        (
            summary.report.changes.insertions,
            summary.report.changes.deletions
        ),
        (0, 0)
    );
    assert!(
        !summary.markdown.contains("What changed"),
        "{}",
        summary.markdown
    );
    assert_eq!(summary.report.unfinished.len(), 1);
    assert_eq!(
        summary
            .report
            .images
            .iter()
            .map(|i| i.name.as_str())
            .collect::<Vec<_>>(),
        ["screen.png", "chart.svg"]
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
        &items[..2],
        [
            (ShareableReportPart::Summary, 1),
            (ShareableReportPart::Documents, 1),
        ]
    );
    assert!(
        items.iter().all(|(p, _)| *p != ShareableReportPart::Diffs),
        "{items:?}"
    );
    assert_eq!(items.last(), Some(&(ShareableReportPart::Screenshots, 2)));

    let (status, html) = send(
        &d,
        Method::POST,
        &format!("/api/sessions/{sid}/shareable-report"),
        json!({"exclude": ["replay"]}),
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
    for left_out in ["<h2>Replay</h2>", "<h2>Changes</h2>", "card.diff", "+more"] {
        assert!(!html.contains(left_out), "kept {left_out}");
    }
    for leak in [
        "http://",
        "https://",
        "src=\"http",
        home.as_str(),
        env_value.as_str(),
        key,
    ] {
        assert!(!html.contains(leak), "the report holds {leak}");
    }
    // The SVG is embedded redacted: no key, no home folder, no web address but its namespace.
    let (_, rest) = html
        .split_once("data:image/svg+xml;base64,")
        .ok_or("no SVG picture in the report")?;
    let picture = String::from_utf8(unbase64(rest.split('"').next().unwrap_or_default()))?;
    assert!(
        picture.starts_with("<svg xmlns=\"http://www.w3.org/2000/svg\">"),
        "{picture}"
    );
    assert!(picture.contains("~/chart.txt"), "{picture}");
    for leak in [key, home.as_str(), "https://"] {
        assert!(!picture.contains(leak), "the SVG holds {leak}: {picture}");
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
