//! FILES-02: a project's context files are kept in its own workspace, read to text (UTF-8 and
//! PDF), held to 20 MB a file and 200 KB of pinned text, replaced by name with their id and pin,
//! left in place when the project leaves the list, and served by `open_context` with the
//! project's own specifications only.

#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

mod support;

use std::{io::Write as _, path::Path};

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    ContextFileListResponse, ContextFileRecord, OpenContextToolArgs, WorkspacePaths,
};
use flow_contracts::{ContextFileType, ContextTextExtractor};
use flow_daemon::{
    DaemonConfig, RunningDaemon,
    context_files::{
        ContextTextReader, PDF_LIMITS, PDF_NO_TEXT, PdfLimits, extract_pdf_text, open_context,
    },
};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

async fn send(
    d: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Body,
    json_body: bool,
) -> TestResult<(StatusCode, Value)> {
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .header(
            header::CONTENT_TYPE,
            if json_body {
                "application/json"
            } else {
                "application/octet-stream"
            },
        )
        .body(body)?;
    let resp = d.router().oneshot(req).await?;
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 4 << 20).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

async fn send_json(
    d: &RunningDaemon,
    method: Method,
    uri: &str,
    body: &Value,
) -> TestResult<(StatusCode, Value)> {
    send(d, method, uri, Body::from(serde_json::to_vec(body)?), true).await
}

async fn upload(
    d: &RunningDaemon,
    pid: &str,
    name: &str,
    bytes: Vec<u8>,
    pinned: Option<bool>,
) -> TestResult<(StatusCode, Value)> {
    let pin = pinned.map_or(String::new(), |p| format!("&pinned={p}"));
    let uri = format!("/api/projects/{pid}/context-files?filename={name}{pin}");
    send(d, Method::POST, &uri, Body::from(bytes), false).await
}

async fn list(d: &RunningDaemon, pid: &str) -> TestResult<ContextFileListResponse> {
    let uri = format!("/api/projects/{pid}/context-files");
    let (status, body) = send(d, Method::GET, &uri, Body::empty(), false).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    Ok(serde_json::from_value(body)?)
}

async fn project(d: &RunningDaemon, name: &str, root: &Path) -> TestResult<String> {
    let body = json!({"name": name, "description": "", "root_path": root});
    let (status, project) = send_json(d, Method::POST, "/api/projects", &body).await?;
    assert_eq!(status, StatusCode::CREATED, "{project}");
    Ok(project["id"].as_str().ok_or("no project id")?.to_owned())
}

async fn spec(d: &RunningDaemon, pid: &str, title: &str, body: &str) -> TestResult<String> {
    let req = json!({"title": title, "markdown_body": body, "author_label": null});
    let uri = format!("/api/projects/{pid}/specs");
    let (status, spec) = send_json(d, Method::POST, &uri, &req).await?;
    assert_eq!(status, StatusCode::CREATED, "{spec}");
    Ok(spec["spec"]["id"].as_str().ok_or("no spec id")?.to_owned())
}

/// A one-page PDF whose text is drawn by `content`, compressed with FlateDecode.
fn pdf(content: &[u8]) -> TestResult<Vec<u8>> {
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    z.write_all(content)?;
    let data = z.finish()?;
    let mut out = b"%PDF-1.4\n1 0 obj << /Type /Font /Subtype /Type1 >> endobj\n".to_vec();
    out.extend_from_slice(
        format!(
            "2 0 obj << /Filter /FlateDecode /Length {} >>\nstream\n",
            data.len()
        )
        .as_bytes(),
    );
    out.extend_from_slice(&data);
    out.extend_from_slice(b"\nendstream\nendobj\ntrailer << >>\n%%EOF\n");
    Ok(out)
}

#[tokio::test]
async fn context_files_are_kept_read_capped_replaced_and_served() -> TestResult {
    let (data, ws_a, ws_b) = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let config = DaemonConfig {
        data_dir: data.path().to_path_buf(),
        port: 0,
        ..DaemonConfig::default()
    };
    let d = support::start_daemon_without_clis(support::accepted(config)).await?;
    let pid_a = project(&d, "Shop", ws_a.path()).await?;
    let pid_b = project(&d, "Blog", ws_b.path()).await?;

    // Text and PDF are read; the bytes go to the workspace, never the data directory.
    let (status, notes) = upload(&d, &pid_a, "notes.md", b"# Pay in steps".to_vec(), None).await?;
    assert_eq!(status, StatusCode::CREATED, "{notes}");
    let notes: ContextFileRecord = serde_json::from_value(notes)?;
    assert_eq!((notes.text_bytes, notes.pinned), (14, false));
    let page = pdf(b"BT /F1 12 Tf (Card numbers pass Luhn) Tj ET")?;
    let (status, guide) = upload(&d, &pid_a, "guide.pdf", page, Some(true)).await?;
    assert_eq!(status, StatusCode::CREATED, "{guide}");
    let guide: ContextFileRecord = serde_json::from_value(guide)?;
    assert_eq!(
        (guide.text_bytes, guide.pinned, guide.extraction_error),
        (22, true, None)
    );
    let dir = WorkspacePaths::of(ws_a.path()).context_files_dir();
    assert!(dir.join("notes.md").is_file() && dir.join("guide.pdf").is_file());
    assert!(!data.path().join("documents").exists());

    // A file whose text holds a key is refused, naming the file, and nothing is kept.
    let leaked = b"token: sk-ant-api03-abcdefghijklmnopqrstuvwxyz0123456789".to_vec();
    let (status, body) = upload(&d, &pid_a, "keys.txt", leaked, None).await?;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["fields"][0]["field"], "file", "{body}");
    assert!(
        body["detail"]
            .as_str()
            .is_some_and(|m| m.contains("keys.txt")),
        "{body}"
    );

    // A PDF with no readable text is kept, with the reason.
    let (status, blank) = upload(&d, &pid_a, "scan.pdf", pdf(b"BT ET")?, None).await?;
    assert_eq!(status, StatusCode::CREATED, "{blank}");
    assert_eq!(blank["extraction_error"], "PDF text could not be read");

    // Each project sees its own files only.
    let a = list(&d, &pid_a).await?;
    let names: Vec<_> = a.files.iter().map(|f| f.filename.as_str()).collect();
    assert_eq!(names, ["guide.pdf", "notes.md", "scan.pdf"]);
    assert!(!dir.join("keys.txt").exists());
    assert_eq!(
        (a.pinned_text_bytes, a.pinned_text_cap_bytes),
        (22, 200 * 1024)
    );
    assert!(list(&d, &pid_b).await?.files.is_empty());

    // 20 MB a file; a name that is not a safe file name is refused.
    let (status, _) = upload(
        &d,
        &pid_a,
        "big.txt",
        vec![b'a'; 20 * 1024 * 1024 + 1],
        None,
    )
    .await?;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (status, _) = upload(&d, &pid_a, "..%2Fescape.txt", b"x".to_vec(), None).await?;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    // 200 KB of pinned text: a pin over it, and a pinned file replaced past it, answer 422.
    let big = vec![b'b'; 190 * 1024];
    let (status, large) = upload(&d, &pid_a, "large.txt", big, None).await?;
    assert_eq!(status, StatusCode::CREATED, "{large}");
    let large_id = large["id"].as_str().ok_or("no id")?;
    let pin = json!({"pinned": true});
    let (status, _) = send_json(
        &d,
        Method::PATCH,
        &format!("/api/context-files/{large_id}"),
        &pin,
    )
    .await?;
    assert_eq!(status, StatusCode::OK);
    let (status, over) = upload(&d, &pid_a, "guide.pdf", pdf(&over_page())?, None).await?;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{over}");
    let (status, _) = upload(&d, &pid_a, "extra.txt", vec![b'c'; 20 * 1024], Some(true)).await?;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let unpin = json!({"pinned": false});
    let (status, _) = send_json(
        &d,
        Method::PATCH,
        &format!("/api/context-files/{large_id}"),
        &unpin,
    )
    .await?;
    assert_eq!(status, StatusCode::OK);

    // Same name: replaced, with its id and its pin.
    let newer = pdf(b"BT (Cards pass Luhn and expiry) Tj ET")?;
    let (status, replaced) = upload(&d, &pid_a, "guide.pdf", newer, None).await?;
    assert_eq!(status, StatusCode::OK, "{replaced}");
    let replaced: ContextFileRecord = serde_json::from_value(replaced)?;
    assert_eq!(
        (&replaced.id, replaced.pinned, replaced.text_bytes),
        (&guide.id, true, 26)
    );

    // Rename, then delete: the bytes follow.
    let rename = json!({"filename": "steps.md"});
    let (status, renamed) = send_json(
        &d,
        Method::PATCH,
        &format!("/api/context-files/{}", notes.id.0),
        &rename,
    )
    .await?;
    assert_eq!(
        (status, renamed["filename"].as_str()),
        (StatusCode::OK, Some("steps.md"))
    );
    assert!(dir.join("steps.md").is_file() && !dir.join("notes.md").exists());
    // Names are one in any case: an upload as STEPS.md replaces steps.md and keeps its name, and
    // a rename may change only the case.
    let (status, same) = upload(&d, &pid_a, "STEPS.md", b"# Pay in steps".to_vec(), None).await?;
    assert_eq!(status, StatusCode::OK, "{same}");
    assert_eq!(
        (same["id"].as_str(), same["filename"].as_str()),
        (Some(notes.id.0.as_str()), Some("steps.md"))
    );
    let notes_uri = format!("/api/context-files/{}", notes.id.0);
    for name in ["Steps.md", "steps.md"] {
        let (status, body) =
            send_json(&d, Method::PATCH, &notes_uri, &json!({"filename": name})).await?;
        assert_eq!(
            (status, body["filename"].as_str()),
            (StatusCode::OK, Some(name)),
            "{body}"
        );
    }
    // A key in a file name is refused too: the name goes into prompts.
    let keyed = "sk-ant-api03-abcdefghijklmnopqrstuvwxyz0123456789.md";
    let (status, body) = upload(&d, &pid_a, keyed, b"x".to_vec(), None).await?;
    assert_eq!(
        (status, body["fields"][0]["field"].as_str()),
        (StatusCode::UNPROCESSABLE_ENTITY, Some("filename"))
    );
    let (status, _) = send_json(&d, Method::PATCH, &notes_uri, &json!({"filename": keyed})).await?;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    // At most 1 MB of text is kept, without NUL.
    let (status, long) = upload(&d, &pid_a, "long.txt", vec![b'a'; 1536 * 1024], None).await?;
    assert_eq!(status, StatusCode::CREATED, "{long}");
    assert_eq!(long["text_bytes"], 1024 * 1024);
    assert_eq!(
        long["extraction_error"],
        "Only the first 1 MB of text is kept"
    );
    let (status, nul) = upload(&d, &pid_a, "zero-byte.txt", b"a\0b".to_vec(), None).await?;
    assert_eq!(
        (status, nul["text_bytes"].as_u64()),
        (StatusCode::CREATED, Some(2))
    );
    for gone in [&long, &nul] {
        let uri = format!("/api/context-files/{}", gone["id"].as_str().ok_or("no id")?);
        let (status, _) = send(&d, Method::DELETE, &uri, Body::empty(), false).await?;
        assert_eq!(status, StatusCode::NO_CONTENT);
    }
    let uri = format!("/api/context-files/{large_id}");
    let (status, _) = send(&d, Method::DELETE, &uri, Body::empty(), false).await?;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(!dir.join("large.txt").exists());
    let (status, _) = send(&d, Method::DELETE, &uri, Body::empty(), false).await?;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // open_context: the files, and this project's specifications that are not archived.
    let kept = spec(&d, &pid_a, "Checkout spec", "Steps: cart, address, pay").await?;
    let old = spec(&d, &pid_a, "Old spec", "Retired idea").await?;
    spec(&d, &pid_b, "Blog spec", "Posts and tags").await?;
    let archive = json!({"status": "Archived"});
    let (status, body) =
        send_json(&d, Method::PATCH, &format!("/api/specs/{old}"), &archive).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    let store = d.state().workspaces.open(ws_a.path()).await?;
    let open = |name: Option<&str>| OpenContextToolArgs {
        name: name.map(str::to_owned),
    };
    let listing = open_context(&store, open(None)).await?;
    assert!(
        listing.contains("guide.pdf (pinned") && listing.contains("steps.md"),
        "{listing}"
    );
    assert!(
        listing.contains("Checkout spec") && listing.contains(&kept),
        "{listing}"
    );
    assert!(
        !listing.contains("Old spec") && !listing.contains("Blog spec"),
        "{listing}"
    );
    assert_eq!(
        open_context(&store, open(Some("STEPS.md"))).await?,
        "# Pay in steps"
    );
    let read = open_context(&store, open(Some("checkout spec"))).await?;
    assert!(read.contains("Steps: cart, address, pay"), "{read}");
    for hidden in ["Old spec", "Blog spec"] {
        let answer = open_context(&store, open(Some(hidden))).await?;
        assert!(
            answer.starts_with("No context file or specification"),
            "{answer}"
        );
    }

    // The project turns specifications off: open_context offers files only.
    let settings = json!({"settings": {"include_specs_as_context": false}});
    let (status, body) = send_json(
        &d,
        Method::PATCH,
        &format!("/api/projects/{pid_a}"),
        &settings,
    )
    .await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(!list(&d, &pid_a).await?.include_specs_as_context);
    let listing = open_context(&store, open(None)).await?;
    assert!(
        !listing.contains("Checkout spec") && listing.contains("steps.md"),
        "{listing}"
    );

    // Removing the project from the list leaves its files with the folder.
    let (status, _) = send(
        &d,
        Method::DELETE,
        &format!("/api/projects/{pid_a}"),
        Body::empty(),
        false,
    )
    .await?;
    assert!(status.is_success(), "{status}");
    assert!(dir.join("guide.pdf").is_file() && dir.join("steps.md").is_file());
    drop(store);
    let url = format!(
        "sqlite://{}?mode=ro",
        WorkspacePaths::of(ws_a.path()).store_db.display()
    );
    let pool = sqlx::SqlitePool::connect(&url).await?;
    let rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM context_files")
        .fetch_one(&pool)
        .await?;
    assert_eq!(rows, 3);
    Ok(())
}

/// A page whose text, with the 190 KB pinned file, goes past 200 KB.
fn over_page() -> Vec<u8> {
    let mut page = b"BT (".to_vec();
    page.extend(std::iter::repeat_n(b'z', 20 * 1024));
    page.extend_from_slice(b") Tj ET");
    page
}

fn raw_pdf(content: &[u8], deflate: bool, extra: &str) -> Vec<u8> {
    let (data, filter) = if deflate {
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        let _ = z.write_all(content);
        (z.finish().unwrap_or_default(), "/Filter /FlateDecode ")
    } else {
        (content.to_vec(), "")
    };
    let mut out = b"%PDF-1.4\n".to_vec();
    out.extend_from_slice(format!("1 0 obj << /Type /Font {extra} >> endobj\n").as_bytes());
    out.extend_from_slice(
        format!("2 0 obj << {filter}/Length {} >>\nstream\n", data.len()).as_bytes(),
    );
    out.extend_from_slice(&data);
    out.extend_from_slice(b"\nendstream\nendobj\ntrailer << >>\n%%EOF\n");
    out
}

#[test]
fn the_reader_takes_text_from_plain_and_compressed_pdfs() {
    let page = b"BT /F1 12 Tf 72 700 Td (Hello \\(context\\)) Tj T* [(fi) -300 (les)] TJ ET";
    for deflate in [false, true] {
        let text = extract_pdf_text(&raw_pdf(page, deflate, "/Subtype /Type1"), PDF_LIMITS);
        assert_eq!(
            text.as_deref(),
            Ok("Hello (context)\nfi les"),
            "deflate {deflate}"
        );
    }
    assert_eq!(
        ContextTextReader
            .extract(ContextFileType::Markdown, b"\xEF\xBB\xBF# Hi")
            .ok()
            .as_deref(),
        Some("# Hi")
    );
    assert!(
        ContextTextReader
            .extract(ContextFileType::Text, b"\xff\xfe")
            .is_err()
    );
}

#[test]
fn a_broken_or_hostile_pdf_ends_in_an_error_never_a_panic() {
    let good = raw_pdf(b"BT (Some words) Tj ET", true, "");
    // Cut anywhere: an error or the text before the cut, never a panic.
    for end in (0..good.len()).step_by(7) {
        let _ = extract_pdf_text(good.get(..end).unwrap_or_default(), PDF_LIMITS);
    }
    assert_eq!(
        extract_pdf_text(b"not a pdf", PDF_LIMITS),
        Err("not a PDF file".to_owned())
    );
    // A deflate bomb: a few kilobytes that unpack past the cap.
    let small = PdfLimits {
        inflated_max: 1024 * 1024,
        ..PDF_LIMITS
    };
    let bomb = raw_pdf(&vec![b' '; 8 * 1024 * 1024], true, "");
    assert!(bomb.len() < 64 * 1024);
    assert_eq!(
        extract_pdf_text(&bomb, small),
        Err("PDF unpacks to more than 1 MB".to_owned())
    );
    // A CID font's glyph ids are not text.
    let cid = raw_pdf(
        b"BT /F1 12 Tf <002B004C0051> Tj ET",
        false,
        "/Subtype /Type0 /Encoding /Identity-H",
    );
    assert_eq!(
        extract_pdf_text(&cid, PDF_LIMITS),
        Err(PDF_NO_TEXT.to_owned())
    );
    let few = PdfLimits {
        tokens_max: 3,
        ..PDF_LIMITS
    };
    assert!(extract_pdf_text(&good, few).is_err());
    let one = PdfLimits {
        streams_max: 0,
        ..PDF_LIMITS
    };
    assert_eq!(
        extract_pdf_text(&good, one),
        Err("PDF has too many streams".to_owned())
    );
}

/// A link planted at the context folder is never written through.
#[cfg(unix)]
#[tokio::test]
async fn an_upload_never_writes_through_a_planted_link() -> TestResult {
    let (data, ws, outside) = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let config = DaemonConfig {
        data_dir: data.path().to_path_buf(),
        port: 0,
        ..DaemonConfig::default()
    };
    let d = support::start_daemon_without_clis(support::accepted(config)).await?;
    let pid = project(&d, "Shop", ws.path()).await?;
    let paths = WorkspacePaths::of(ws.path());
    std::fs::create_dir_all(&paths.documents)?;
    std::os::unix::fs::symlink(outside.path(), paths.context_files_dir())?;
    let (status, body) = upload(&d, &pid, "notes.md", b"# hi".to_vec(), None).await?;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(std::fs::read_dir(outside.path())?.count(), 0);
    // A link at the file's own name is refused as well.
    std::fs::remove_file(paths.context_files_dir())?;
    std::fs::create_dir(paths.context_files_dir())?;
    let target = outside.path().join("victim.md");
    std::fs::write(&target, "keep me")?;
    std::os::unix::fs::symlink(&target, paths.context_files_dir().join("notes.md"))?;
    let (status, _) = upload(&d, &pid, "notes.md", b"# hi".to_vec(), None).await?;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(std::fs::read_to_string(&target)?, "keep me");
    Ok(())
}
