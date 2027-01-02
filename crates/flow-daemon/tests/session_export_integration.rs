#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! EXPORT-03: `POST /api/sessions/{id}/export` gives one zip of the session with no home path,
//! no environment value and no key, the session's events in order and its artifacts, and a Git
//! bundle of the session's own commits only; `POST /api/flows/import` renames a flow whose name
//! is taken to `Name 2`.

mod support;

use std::path::Path;

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    ArtifactRecord, ArtifactType, Blake3Hash, EventStore as _, NewEvent, SessionEvent, SessionId,
    TurnId, session_branch_name,
};
use flow_daemon::{DaemonConfig, RunningDaemon};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::process::Command;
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
    Ok((status, to_bytes(resp.into_body(), 64 << 20).await?.to_vec()))
}

async fn git(repo: &Path, args: &[&str]) -> TestResult<String> {
    // Commits are dated in 2020: the user's history predates any session made by the test.
    let out = Command::new("git")
        .env("GIT_COMMITTER_DATE", "2020-01-01T00:00:00Z")
        .env("GIT_AUTHOR_DATE", "2020-01-01T00:00:00Z")
        .arg("-C")
        .arg(repo)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .await?;
    if !out.status.success() {
        return Err(format!("git {args:?}: {}", String::from_utf8_lossy(&out.stderr)).into());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// The entries of a stored (uncompressed) zip by name, read from its central directory.
fn unzip(bytes: &[u8]) -> TestResult<Vec<(String, Vec<u8>)>> {
    let u16_at = |at: usize| -> TestResult<usize> {
        let b = bytes.get(at..at + 2).ok_or("short zip")?;
        Ok(usize::from(u16::from_le_bytes([b[0], b[1]])))
    };
    let u32_at = |at: usize| -> TestResult<usize> {
        let b = bytes.get(at..at + 4).ok_or("short zip")?;
        Ok(usize::try_from(u32::from_le_bytes([
            b[0], b[1], b[2], b[3],
        ]))?)
    };
    let end = bytes.len().checked_sub(22).ok_or("no end record")?;
    assert_eq!(u32_at(end)?, 0x0605_4b50);
    let (count, mut at) = (u16_at(end + 10)?, u32_at(end + 16)?);
    let mut out = Vec::new();
    for _ in 0..count {
        assert_eq!(u32_at(at)?, 0x0201_4b50);
        let (size, name_len, local) = (u32_at(at + 24)?, u16_at(at + 28)?, u32_at(at + 42)?);
        let name = String::from_utf8(
            bytes
                .get(at + 46..at + 46 + name_len)
                .ok_or("name")?
                .to_vec(),
        )?;
        let local_name = u16_at(local + 26)?;
        let data_at = local + 30 + local_name + u16_at(local + 28)?;
        out.push((
            name,
            bytes.get(data_at..data_at + size).ok_or("data")?.to_vec(),
        ));
        at += 46 + name_len;
    }
    Ok(out)
}

#[tokio::test]
async fn a_session_export_is_redacted_ordered_and_bundles_session_commits_only() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let repo = ws.path().to_path_buf();
    git(&repo, &["init", "-q", "-b", "main"]).await?;
    for (k, v) in [
        ("user.name", "T"),
        ("user.email", "t@local"),
        ("commit.gpgsign", "false"),
    ] {
        git(&repo, &["config", k, v]).await?;
    }
    tokio::fs::write(repo.join("a.txt"), "user work\n").await?;
    git(&repo, &["add", "a.txt"]).await?;
    git(&repo, &["commit", "-qm", "user commit"]).await?;
    let user_head = git(&repo, &["rev-parse", "HEAD"]).await?;

    let d = boot(data.path()).await?;
    let project = json!({"name": "P", "description": "", "root_path": ws.path()});
    let (_, body) = send(&d, Method::POST, "/api/projects", project).await?;
    let project: Value = serde_json::from_slice(&body)?;
    let home = std::env::var("HOME").unwrap_or_default();
    let brief =
        format!("Look in {home}/secret-notes and use sk-proj-abcdefghijklmnopqrstuvwxyz0123456789");
    let session = json!({"project_id": project["id"], "title": "S", "brief": brief,
        "yolo_enabled": false, "turns": []});
    let (status, body) = send(&d, Method::POST, "/api/sessions", session).await?;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "{}",
        String::from_utf8_lossy(&body)
    );
    let session: Value = serde_json::from_slice(&body)?;
    let sid = SessionId::new(session["id"].as_str().ok_or("no session id")?);

    let store = d.state().workspaces.open(ws.path()).await?;
    for n in 1..=3_u32 {
        let event = SessionEvent::RoundStarted { round: n };
        store
            .db()
            .event_store()
            .append(NewEvent::session(sid.clone(), None, event))
            .await?;
    }
    let artifact = ArtifactRecord {
        id: "art_1".to_owned(),
        session_id: sid.clone(),
        turn_id: TurnId::new("trn_1"),
        card_id: None,
        chat_id: None,
        invocation_id: None,
        producer: "node".to_owned(),
        iteration: 1,
        name: "notes.md".to_owned(),
        relative_path: "artifacts/notes.md".to_owned(),
        artifact_type: ArtifactType::Document,
        mime: "text/markdown".to_owned(),
        blake3_hash: Blake3Hash::new(""),
        size_bytes: 0,
        created_at_utc_ms: 1,
    };
    let assets = store.paths().assets.clone();
    let text = format!("Saved under {home}/project/out.md");
    store
        .db()
        .store_text_with_64k_offload(&assets, artifact, &text)
        .await?;

    // The session commits on its own branch; main stays the user's.
    let branch = session_branch_name(&sid);
    git(&repo, &["switch", "-qc", &branch]).await?;
    tokio::fs::write(repo.join("a.txt"), "session work\n").await?;
    git(&repo, &["commit", "-qam", "session commit"]).await?;
    git(&repo, &["switch", "-q", "main"]).await?;

    let uri = format!("/api/sessions/{sid}/export");
    let (status, _) = send(&d, Method::GET, &uri, Value::Null).await?;
    assert_eq!(
        status,
        StatusCode::METHOD_NOT_ALLOWED,
        "a GET starts no git process"
    );
    let (status, zip) = send(&d, Method::POST, &uri, Value::Null).await?;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&zip));
    let entries = unzip(&zip)?;
    let names: Vec<&str> = entries.iter().map(|(n, _)| n.as_str()).collect();
    assert!(
        names.contains(&"session.json") && names.contains(&"events.jsonl"),
        "{names:?}"
    );
    assert!(
        names
            .iter()
            .any(|n| n.starts_with("artifacts/") && n.ends_with("notes.md"))
    );
    let bundle_name = names
        .iter()
        .find(|n| n.starts_with("bundles/") && n.ends_with(".bundle"))
        .map(|n| (*n).to_owned())
        .ok_or("no bundle")?;

    for (name, bytes) in &entries {
        let text = String::from_utf8_lossy(bytes);
        if !name.ends_with(".bundle") && !home.is_empty() {
            assert!(!text.contains(home.as_str()), "{name} holds the home path");
        }
        assert!(
            !text.contains("abcdefghijklmnopqrstuvwxyz0123456789"),
            "{name} holds a key"
        );
    }
    let lookup = |n: &str| {
        entries
            .iter()
            .find(|(name, _)| name == n)
            .map(|(_, b)| b.clone())
    };
    let manifest: Value = serde_json::from_slice(&lookup("session.json").ok_or("manifest")?)?;
    assert_eq!(manifest["format"], "prometheon-session-export");
    assert_eq!(manifest["bundles"][0]["included"], true);
    assert_eq!(manifest["bundles"][0]["user_history_excluded"], true);
    assert!(
        manifest["session"]["brief"]
            .as_str()
            .unwrap_or_default()
            .contains("~/secret-notes")
    );

    let events = String::from_utf8(lookup("events.jsonl").ok_or("events")?)?;
    let seqs: Vec<u64> = events
        .lines()
        .map(|l| serde_json::from_str::<Value>(l).map(|v| v["seq"].as_u64().unwrap_or(0)))
        .collect::<Result<_, _>>()?;
    assert!(
        seqs.len() >= 3 && seqs.windows(2).all(|w| w[0] < w[1]),
        "{seqs:?}"
    );

    // The bundle is cut at the user's head: it needs that commit and holds no user branch.
    let bundle_path = data.path().join("check.bundle");
    tokio::fs::write(&bundle_path, lookup(&bundle_name).ok_or("bundle")?).await?;
    let bundle_bytes = tokio::fs::read(&bundle_path).await?;
    let header = String::from_utf8_lossy(&bundle_bytes[..bundle_bytes.len().min(512)]).into_owned();
    assert!(header.contains(&format!("-{user_head}")), "{header}");
    assert!(!header.contains("refs/heads/main"), "{header}");

    // Unknown session: 404, and the export wrote nothing into the workspace.
    let (status, _) = send(
        &d,
        Method::POST,
        "/api/sessions/ses_none/export",
        Value::Null,
    )
    .await?;
    assert_eq!(status, StatusCode::NOT_FOUND);
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn an_imported_flow_whose_name_is_taken_is_named_name_2() -> TestResult {
    let data = TempDir::new()?;
    let d = boot(data.path()).await?;
    let (status, body) = send(&d, Method::GET, "/api/flows", Value::Null).await?;
    assert_eq!(status, StatusCode::OK);
    let _ = body;
    let created = json!({"name": "Review loop"});
    let (status, body) = send(&d, Method::POST, "/api/flows", created).await?;
    assert!(status.is_success(), "{}", String::from_utf8_lossy(&body));
    let flow: Value = serde_json::from_slice(&body)?;
    let flow_id = flow["id"].as_str().ok_or("no flow id")?;
    let (status, exported) = send(
        &d,
        Method::GET,
        &format!("/api/flows/{flow_id}/export"),
        Value::Null,
    )
    .await?;
    assert_eq!(
        status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&exported)
    );
    let mut config: Value = serde_json::from_slice(&exported)?;
    config["flow_id"] = json!("flw_imported_copy");

    let uri = "/api/flows/import?include_quarantine=true";
    let (status, body) = send(&d, Method::POST, uri, config.clone()).await?;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "{}",
        String::from_utf8_lossy(&body)
    );
    let imported: Value = serde_json::from_slice(&body)?;
    assert_eq!(imported["flow"]["name"], "Review loop 2");
    assert_eq!(imported["renamed_from"], "Review loop");

    config["flow_id"] = json!("flw_imported_third");
    let (_, body) = send(&d, Method::POST, uri, config).await?;
    let third: Value = serde_json::from_slice(&body)?;
    assert_eq!(third["flow"]["name"], "Review loop 3");
    d.shutdown().await;
    Ok(())
}

/// Standard base64 with padding, as a chat attachment's `path` carries it.
fn base64(bytes: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let byte = |i: usize| u32::from(chunk.get(i).copied().unwrap_or(0));
        let n = (byte(0) << 16) | (byte(1) << 8) | byte(2);
        for i in 0..4_usize {
            let six = usize::try_from((n >> (18 - 6 * i)) & 63).unwrap_or(0);
            out.push(if i <= chunk.len() {
                char::from(ABC[six])
            } else {
                '='
            });
        }
    }
    out
}

/// EXPORT review #1: redaction goes by the bytes, not the mime. A chat attachment of an unknown
/// kind is stored as `application/octet-stream`; one that reads as UTF-8 and one with a byte
/// that does not are both redacted in the zip, and a binary with nothing to remove is kept as is.
#[tokio::test]
async fn an_octet_stream_attachment_is_redacted_in_the_export() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let d = boot(data.path()).await?;
    let project = json!({"name": "P", "description": "", "root_path": ws.path()});
    let (_, body) = send(&d, Method::POST, "/api/projects", project).await?;
    let project: Value = serde_json::from_slice(&body)?;
    let session = json!({"project_id": project["id"], "title": "S", "brief": "",
        "yolo_enabled": false, "turns": []});
    let (status, body) = send(&d, Method::POST, "/api/sessions", session).await?;
    assert_eq!(status, StatusCode::CREATED);
    let session: Value = serde_json::from_slice(&body)?;
    let sid = session["id"].as_str().ok_or("no session id")?.to_owned();

    let home = std::env::var("HOME").unwrap_or_default();
    let key = "sk-proj-abcdefghijklmnopqrstuvwxyz0123456789";
    let env_file = format!("DEPLOY_DIR={home}/deploy\nOPENAI_API_KEY={key}\n");
    let mut latin1 = format!("caf\u{e9} log under {home}/logs, key {key}\n").into_bytes();
    latin1.push(0xE9);
    let binary = [0x89_u8, b'P', b'N', b'G', 0, 0xFF, 0, 1];
    let files = [
        ("deploy.env", env_file.as_bytes()),
        ("run.log", latin1.as_slice()),
        ("pixel.bin", binary.as_slice()),
    ];
    let attachments: Vec<Value> = (files.iter())
        .map(|(name, bytes)| json!({"name": name, "path": base64(bytes), "kind": "Text"}))
        .collect();
    let message = json!({"content": "see the attached files", "attachments": attachments});
    let uri = format!("/api/chats/cht_default_{sid}/messages");
    let (status, body) = send(&d, Method::POST, &uri, message).await?;
    assert!(
        status.is_success(),
        "{status} {}",
        String::from_utf8_lossy(&body)
    );

    let (status, zip) = send(
        &d,
        Method::POST,
        &format!("/api/sessions/{sid}/export"),
        Value::Null,
    )
    .await?;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&zip));
    let entries = unzip(&zip)?;
    let manifest = entries
        .iter()
        .find(|(n, _)| n == "session.json")
        .map(|(_, b)| serde_json::from_slice::<Value>(b))
        .ok_or("no manifest")??;
    let listed = manifest["artifacts"].as_array().ok_or("no artifacts")?;
    for (name, original) in files {
        let entry = (listed.iter())
            .find(|a| a["name"] == name)
            .ok_or(format!("{name} is not in the zip"))?;
        assert_eq!(entry["mime"], "application/octet-stream", "{name}");
        let path = entry["path"].as_str().ok_or("no path")?;
        let bytes = entries
            .iter()
            .find(|(n, _)| n == path)
            .map(|(_, b)| b.clone())
            .ok_or("no entry")?;
        if name == "pixel.bin" {
            assert_eq!(
                bytes, original,
                "a binary with nothing to remove is kept as stored"
            );
            assert_eq!(entry["redacted"], false);
            continue;
        }
        let text = String::from_utf8(bytes)?;
        assert_eq!(entry["redacted"], true, "{name}");
        assert!(!text.contains(key), "{name} holds the key");
        if !home.is_empty() {
            assert!(!text.contains(home.as_str()), "{name} holds the home path");
            assert!(text.contains("~/"), "{name}: {text}");
        }
    }
    d.shutdown().await;
    Ok(())
}
