#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]
#![cfg(unix)]

//! Language packs (C1, `docs/LANGUAGES.md`): the six routes, an install that writes exactly the
//! checked pack through a staged folder, the refusals, the check of every read against this
//! core's English, and `flow-daemon language check`. The fixture pack is
//! `tests/fixtures/languages/es` (`prometheon-language.json` and `catalog.json`). No CLI is
//! probed or run.

mod support;

use std::{
    collections::BTreeMap,
    fs,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    process::Command,
    time::SystemTime,
};

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_daemon::{DaemonConfig, RunningDaemon};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../tests/fixtures/languages/es"
);
const ENGLISH: &str = include_str!("../../../definitions/languages/en.json");
const THREE_MIB: usize = 3 * 1024 * 1024;
const UNPROCESSABLE: StatusCode = StatusCode::UNPROCESSABLE_ENTITY;

fn secret() -> String {
    format!("sk-ant-api03-{}", "A".repeat(40))
}

async fn boot(data: &Path) -> TestResult<RunningDaemon> {
    let config = DaemonConfig {
        data_dir: data.to_path_buf(),
        port: 0,
        plugin_clone_dir: data.join("clones"),
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    Ok(support::start_daemon_without_clis(config).await?)
}

async fn send(
    d: &RunningDaemon,
    method: Method,
    uri: &str,
    body: String,
) -> TestResult<(StatusCode, Value)> {
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body))?;
    let response = d.router().oneshot(request).await?;
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 8 << 20).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

async fn get(d: &RunningDaemon, uri: &str) -> TestResult<(StatusCode, Value)> {
    send(d, Method::GET, uri, String::new()).await
}

async fn post(d: &RunningDaemon, uri: &str, body: &Value) -> TestResult<(StatusCode, Value)> {
    send(d, Method::POST, uri, body.to_string()).await
}

fn folder(path: impl AsRef<Path>) -> Value {
    json!({ "kind": "folder", "path": path.as_ref() })
}

/// Previews `source`, then installs it with the hash of the notice the preview showed.
async fn install(
    d: &RunningDaemon,
    source: &Value,
    replace: bool,
) -> TestResult<(StatusCode, Value)> {
    let (status, preview) = post(d, "/api/languages/preview", source).await?;
    assert_eq!(status, StatusCode::OK, "{preview}");
    let request = json!({ "source": source, "replace": replace,
                          "confirmed_notice_hash": preview["notice"]["notice_hash"] });
    post(d, "/api/languages", &request).await
}

fn code(body: &Value) -> &Value {
    &body["language_refusal"]["code"]
}

/// The names in `dir`, sorted; none when it is missing.
fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = (fs::read_dir(dir).into_iter().flatten().flatten())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// Every entry under `dir` with its bytes and modification time.
fn snapshot(dir: &Path) -> BTreeMap<PathBuf, (Vec<u8>, Option<SystemTime>)> {
    let mut seen = BTreeMap::new();
    let mut folders = vec![dir.to_path_buf()];
    while let Some(next) = folders.pop() {
        for entry in fs::read_dir(&next).into_iter().flatten().flatten() {
            let path = entry.path();
            let meta = fs::symlink_metadata(&path).ok();
            if meta.as_ref().is_some_and(fs::Metadata::is_dir) {
                folders.push(path.clone());
            }
            let modified = meta.and_then(|m| m.modified().ok());
            seen.insert(
                path.clone(),
                (fs::read(&path).unwrap_or_default(), modified),
            );
        }
    }
    seen
}

fn manifest(tag: &str, min: &str, extra: &str) -> String {
    format!(
        r#"{{ "schema_version": 1, "language": "{tag}", "name": "Pack {tag}", "version": "1.0.0",
             "author": "Ada", "core": {{ "min": "{min}" }}, "catalog": "catalog.json"{extra} }}"#
    )
}

/// A pack folder holding `manifest` and `catalog` as raw text.
fn write_pack(dir: &Path, manifest: &str, catalog: &str) -> TestResult<PathBuf> {
    fs::create_dir_all(dir)?;
    fs::write(dir.join("prometheon-language.json"), manifest)?;
    fs::write(dir.join("catalog.json"), catalog)?;
    Ok(dir.to_path_buf())
}

#[tokio::test]
async fn a_pack_installs_whole_serves_its_messages_and_is_removed() -> TestResult {
    let data = TempDir::new()?;
    let d = boot(data.path()).await?;
    let langs = data.path().join("languages");

    // English only, from the exported catalog; a read creates nothing.
    let (status, list) = get(&d, "/api/languages").await?;
    assert_eq!(status, StatusCode::OK, "{list}");
    let english: serde_json::Map<String, Value> = serde_json::from_str(ENGLISH)?;
    assert_eq!(list["core_version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(
        list["builtin"],
        json!({ "language": "en", "name": "English", "keys": english.len() })
    );
    assert_eq!(list["installed"], json!([]));
    assert!(!langs.exists());

    // The preview reports and writes nothing.
    let source = folder(FIXTURE);
    let (status, preview) = post(&d, "/api/languages/preview", &source).await?;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert_eq!(preview["compatibility"]["status"], "compatible");
    assert_eq!(preview["notice"]["author"], "Prometheon test fixture");
    assert_eq!(preview["notice"]["reviewed_by_prometheon"], false);
    assert_eq!(preview["report"]["translated"], 2);
    assert_eq!(
        preview["report"]["unknown_keys"],
        json!(["language.retired"])
    );
    assert_eq!(preview["report"]["missing"], english.len() - 2);
    assert!(preview.get("replaces_version").is_none() && preview.get("unchanged").is_none());
    assert!(!langs.exists());

    // A notice the user did not confirm installs nothing.
    let stale = json!({ "source": source, "confirmed_notice_hash": "stale" });
    let (status, refused) = post(&d, "/api/languages", &stale).await?;
    assert_eq!(
        (status, code(&refused)),
        (StatusCode::CONFLICT, &json!("notice_not_confirmed"))
    );
    assert!(names(&langs).is_empty());

    let (status, installed) = install(&d, &source, false).await?;
    assert_eq!(status, StatusCode::CREATED, "{installed}");
    assert_eq!(
        installed["record"]["confirmed_notice_hash"],
        preview["notice"]["notice_hash"]
    );
    // Only the pack's folder is left: no staged folder.
    assert_eq!(names(&langs), ["es"]);
    let files = ["catalog.json", "install.json", "prometheon-language.json"];
    assert_eq!(names(&langs.join("es")), files);

    // The same content again: unchanged, and installing it changes nothing.
    let (_, again) = post(&d, "/api/languages/preview", &source).await?;
    assert_eq!(
        (&again["unchanged"], &again["replaces_version"]),
        (&json!(true), &json!("1.0.0"))
    );
    let before = snapshot(&langs);
    let (status, _) = install(&d, &source, false).await?;
    assert_eq!(status, StatusCode::OK);
    // Reads change nothing either.
    for uri in [
        "/api/languages",
        "/api/languages/es",
        "/api/languages/es/catalog",
    ] {
        let (status, body) = get(&d, uri).await?;
        assert_eq!(status, StatusCode::OK, "{uri}: {body}");
    }
    assert_eq!(snapshot(&langs), before);

    // Only the messages the core uses are served.
    let (_, served) = get(&d, "/api/languages/es/catalog").await?;
    let messages = json!({ "language.changed": "La aplicación ahora habla {language}.",
                           "language.label": "Idioma" });
    assert_eq!(
        (&served["language"], &served["messages"]),
        (&json!("es"), &messages)
    );
    assert!(served["messages_hash"].is_string());
    let (_, list) = get(&d, "/api/languages").await?;
    assert_eq!(list["installed"][0]["manifest"]["name"], "Español");

    let (status, _) = send(&d, Method::DELETE, "/api/languages/es", String::new()).await?;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(names(&langs).is_empty());
    for uri in ["/api/languages/es", "/api/languages/es/catalog"] {
        let (status, gone) = get(&d, uri).await?;
        assert_eq!(
            (status, code(&gone)),
            (StatusCode::NOT_FOUND, &json!("not_installed"))
        );
    }
    let (status, _) = send(&d, Method::DELETE, "/api/languages/es", String::new()).await?;
    assert_eq!(status, StatusCode::NOT_FOUND);
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn an_install_writes_the_checked_pack_never_the_source_bytes() -> TestResult {
    let data = TempDir::new()?;
    let d = boot(data.path()).await?;
    let src = TempDir::new()?;
    let secret = secret();
    // A credential in a manifest field the core does not know, and in the first of two equal
    // keys: neither is checked, because neither is part of the pack the core reads.
    let note = format!(r#", "note": "{secret}""#);
    let twice = format!(r#"{{ "language.label": "{secret}", "language.label": "Idioma" }}"#);
    let pack = write_pack(
        &src.path().join("es"),
        &manifest("es", "0.1.0", &note),
        &twice,
    )?;
    let (status, installed) = install(&d, &folder(&pack), false).await?;
    assert_eq!(status, StatusCode::CREATED, "{installed}");
    let file = src.path().join("pt-BR.prometheon-language-pack.json");
    let single = format!(
        r#"{{ "manifest": {}, "catalog": {twice} }}"#,
        manifest("pt-BR", "0.1.0", &note)
    );
    fs::write(&file, single)?;
    let source = json!({ "kind": "file", "path": file });
    let (status, installed) = install(&d, &source, false).await?;
    assert_eq!(status, StatusCode::CREATED, "{installed}");

    let langs = data.path().join("languages");
    let written = snapshot(&langs);
    assert_eq!(written.len(), 2 + 2 * 3, "{:?}", written.keys());
    for (path, (bytes, _)) in &written {
        let text = String::from_utf8_lossy(bytes);
        assert!(
            !text.contains(&secret) && !text.contains("note"),
            "{path:?}: {text}"
        );
    }
    for tag in ["es", "pt-BR"] {
        let catalog: Value =
            serde_json::from_slice(&fs::read(langs.join(tag).join("catalog.json"))?)?;
        assert_eq!(catalog, json!({ "language.label": "Idioma" }));
    }
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn every_read_checks_the_installed_files_again_and_a_second_install_repairs_them()
-> TestResult {
    let data = TempDir::new()?;
    let d = boot(data.path()).await?;
    let langs = data.path().join("languages");
    let (status, _) = install(&d, &folder(FIXTURE), false).await?;
    assert_eq!(status, StatusCode::CREATED);
    let catalog = langs.join("es").join("catalog.json");

    // A hand edit that drops a placeholder: the next read reports it, the message reads in
    // English, and the files no longer hold the pack, so a preview is not unchanged.
    fs::write(
        &catalog,
        r#"{ "language.changed": "Cambiado.", "language.label": "Idioma" }"#,
    )?;
    let (_, pack) = get(&d, "/api/languages/es").await?;
    assert_eq!(pack["report"]["mismatched"], 1);
    assert!(pack.get("unusable_reason").is_none(), "{pack}");
    let (_, served) = get(&d, "/api/languages/es/catalog").await?;
    assert_eq!(served["messages"], json!({ "language.label": "Idioma" }));
    let (_, preview) = post(&d, "/api/languages/preview", &folder(FIXTURE)).await?;
    assert!(preview.get("unchanged").is_none(), "{preview}");
    assert_eq!(preview["replaces_version"], "1.0.0");

    // A credential written in by hand: listed as unusable, never served, never repeated.
    fs::write(
        &catalog,
        format!(r#"{{ "language.label": "{}" }}"#, secret()),
    )?;
    let (_, list) = get(&d, "/api/languages").await?;
    let reason = list["installed"][0]["unusable_reason"]
        .as_str()
        .unwrap_or("");
    assert!(
        reason.contains("credential") && !reason.contains("sk-ant"),
        "{list}"
    );
    let (status, refused) = get(&d, "/api/languages/es/catalog").await?;
    assert_eq!(
        (status, code(&refused)),
        (UNPROCESSABLE, &json!("secret_found"))
    );

    // Another install needs `replace`, and repairs the pack.
    let (status, refused) = install(&d, &folder(FIXTURE), false).await?;
    assert_eq!(
        (status, code(&refused)),
        (StatusCode::CONFLICT, &json!("already_installed"))
    );
    let (status, repaired) = install(&d, &folder(FIXTURE), true).await?;
    assert_eq!(status, StatusCode::CREATED, "{repaired}");
    assert!(repaired.get("unusable_reason").is_none(), "{repaired}");
    assert_eq!(repaired["report"]["translated"], 2);
    let (_, preview) = post(&d, "/api/languages/preview", &folder(FIXTURE)).await?;
    assert_eq!(preview["unchanged"], true);

    // A manifest of a format this core does not read lists as that and is unusable; a version no
    // check passed is never repeated, and such a pack is replaced without `replace`.
    let installed = langs.join("es").join("prometheon-language.json");
    let format_2 =
        fs::read_to_string(&installed)?.replace(r#""schema_version": 1"#, r#""schema_version": 2"#);
    fs::write(&installed, format_2)?;
    let (_, list) = get(&d, "/api/languages").await?;
    let es = &list["installed"][0];
    assert_eq!(
        es["compatibility"],
        json!({ "status": "unsupported_schema_version", "schema_version": 2 })
    );
    assert!(es["unusable_reason"].is_string(), "{es}");
    let hand_edited = manifest("es", "0.1.0", "").replace("1.0.0", "language.label");
    fs::write(&installed, hand_edited)?;
    let (_, preview) = post(&d, "/api/languages/preview", &folder(FIXTURE)).await?;
    assert!(preview.get("replaces_version").is_none(), "{preview}");
    let (status, repaired) = install(&d, &folder(FIXTURE), false).await?;
    assert_eq!(status, StatusCode::CREATED, "{repaired}");

    // A pack folder put there by hand was never installed through the app: it is unusable.
    write_pack(
        &langs.join("fr"),
        &manifest("fr", "0.1.0", ""),
        r#"{ "language.label": "Langue" }"#,
    )?;
    let (_, list) = get(&d, "/api/languages").await?;
    let fr = &list["installed"][1];
    assert_eq!(fr["manifest"]["language"], "fr");
    let reason = fr["unusable_reason"].as_str().unwrap_or("");
    assert!(reason.contains("install record"), "{fr}");
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn links_relative_paths_large_files_and_newer_cores_are_refused() -> TestResult {
    let data = TempDir::new()?;
    let d = boot(data.path()).await?;
    let src = TempDir::new()?;
    let preview = |source: Value| {
        let d = &d;
        async move { post(d, "/api/languages/preview", &source).await }
    };

    let relative = [
        json!({ "kind": "folder", "path": "tests/fixtures/languages/es" }),
        json!({ "kind": "file", "path": "es.prometheon-language-pack.json" }),
    ];
    // A link: the folder itself, the manifest inside a real folder, a single file.
    let linked = src.path().join("linked");
    symlink(FIXTURE, &linked)?;
    let half = src.path().join("half");
    fs::create_dir(&half)?;
    let fixture = Path::new(FIXTURE);
    symlink(
        fixture.join("prometheon-language.json"),
        half.join("prometheon-language.json"),
    )?;
    fs::copy(fixture.join("catalog.json"), half.join("catalog.json"))?;
    let single = src.path().join("es.prometheon-language-pack.json");
    let catalog = fs::read_to_string(fixture.join("catalog.json"))?;
    fs::write(
        &single,
        format!(
            r#"{{ "manifest": {}, "catalog": {catalog} }}"#,
            manifest("es", "0.1.0", "")
        ),
    )?;
    let linked_file = src.path().join("link.prometheon-language-pack.json");
    symlink(&single, &linked_file)?;
    let (status, body) = preview(json!({ "kind": "file", "path": single })).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    let links = [
        folder(&linked),
        folder(&half),
        json!({ "kind": "file", "path": linked_file }),
    ];
    for (source, says) in (relative.iter().map(|s| (s, "not an absolute path")))
        .chain(links.iter().map(|s| (s, "is a link")))
    {
        let (status, body) = preview(source.clone()).await?;
        assert_eq!(
            (status, code(&body)),
            (UNPROCESSABLE, &json!("unreadable")),
            "{source}"
        );
        assert!(
            body["detail"].as_str().is_some_and(|d| d.contains(says)),
            "{body}"
        );
    }

    // A FIFO in the place of a file is refused at once, never waited on.
    let fifo = src.path().join("fifo");
    fs::create_dir(&fifo)?;
    let made = Command::new("mkfifo")
        .arg(fifo.join("prometheon-language.json"))
        .status()?;
    assert!(made.success());
    let (status, body) = preview(folder(&fifo)).await?;
    assert_eq!((status, code(&body)), (UNPROCESSABLE, &json!("unreadable")));
    assert!(
        body["detail"]
            .as_str()
            .is_some_and(|d| d.contains("not a file")),
        "{body}"
    );

    // A single-file pack is measured in its compact form, as an inline one is: spaces past
    // 3 MiB pass, and a file more than 16 KiB over is refused before it is read.
    let padded = src.path().join("padded.prometheon-language-pack.json");
    let mut text = fs::read_to_string(&single)?;
    text.push_str(&" ".repeat(THREE_MIB + 1 - text.len()));
    fs::write(&padded, text)?;
    let (status, body) = preview(json!({ "kind": "file", "path": padded })).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    let big = src.path().join("big.prometheon-language-pack.json");
    let over = THREE_MIB + 16 * 1024 + 1;
    fs::write(&big, vec![b' '; over])?;
    let (status, body) = preview(json!({ "kind": "file", "path": big })).await?;
    assert_eq!(status, UNPROCESSABLE);
    let too_large = json!({ "code": "pack_file_too_large", "bytes": over, "max": THREE_MIB });
    assert_eq!(body["language_refusal"], too_large);

    // A pack for a newer core is previewed, so the user reads which core it needs, and refused.
    let newer = write_pack(
        &src.path().join("newer"),
        &manifest("de", "999.0.0", ""),
        r#"{ "language.label": "Sprache" }"#,
    )?;
    let (status, shown) = preview(folder(&newer)).await?;
    assert_eq!(status, StatusCode::OK, "{shown}");
    assert_eq!(shown["compatibility"]["status"], "needs_newer_core");
    assert_eq!(shown["compatibility"]["min"], "999.0.0");
    let request = json!({ "source": folder(&newer),
                          "confirmed_notice_hash": shown["notice"]["notice_hash"] });
    let (status, refused) = post(&d, "/api/languages", &request).await?;
    assert_eq!(
        (status, code(&refused)),
        (UNPROCESSABLE, &json!("needs_newer_core"))
    );
    assert!(names(&data.path().join("languages")).is_empty());
    d.shutdown().await;
    Ok(())
}

/// The daemon stopped in the middle of a replacement: the old pack moved aside, the new one
/// staged, a removal half done. The next start puts the old pack back and leaves nothing else.
#[tokio::test]
async fn a_write_the_daemon_did_not_finish_is_put_back_at_the_next_start() -> TestResult {
    let data = TempDir::new()?;
    let langs = data.path().join("languages");
    let d = boot(data.path()).await?;
    let (status, _) = install(&d, &folder(FIXTURE), false).await?;
    assert_eq!(status, StatusCode::CREATED);
    d.shutdown().await;

    let uuid = "0b6e8c1a-1b2c-4d3e-8f90-123456789abc";
    fs::rename(langs.join("es"), langs.join(format!(".replaced-{uuid}-es")))?;
    let staged = langs.join(format!(".staging-{uuid}"));
    fs::create_dir(&staged)?;
    fs::write(staged.join("catalog.json"), "{ \"language.lab")?;
    fs::create_dir(langs.join(format!(".removed-{uuid}")))?;
    // Only folders the store names are touched.
    fs::write(langs.join(".keep"), "")?;

    let d = boot(data.path()).await?;
    assert_eq!(names(&langs), [".keep", "es"]);
    let (_, list) = get(&d, "/api/languages").await?;
    let es = &list["installed"][0];
    assert_eq!(es["manifest"]["version"], "1.0.0");
    assert!(es.get("unusable_reason").is_none(), "{es}");
    let (_, preview) = post(&d, "/api/languages/preview", &folder(FIXTURE)).await?;
    assert_eq!(preview["unchanged"], true);
    d.shutdown().await;
    Ok(())
}

/// The data folder is trusted, links included: a `languages` folder kept elsewhere and linked in
/// is written and read through its link alike, so its packs are usable.
#[tokio::test]
async fn a_linked_languages_folder_is_written_and_read_alike() -> TestResult {
    let (data, elsewhere) = (TempDir::new()?, TempDir::new()?);
    symlink(elsewhere.path(), data.path().join("languages"))?;
    let d = boot(data.path()).await?;
    let (status, installed) = install(&d, &folder(FIXTURE), false).await?;
    assert_eq!(status, StatusCode::CREATED, "{installed}");
    assert!(installed.get("unusable_reason").is_none(), "{installed}");
    assert_eq!(names(elsewhere.path()), ["es"]);
    let (status, served) = get(&d, "/api/languages/es/catalog").await?;
    assert_eq!(status, StatusCode::OK, "{served}");
    let (status, _) = install(&d, &folder(FIXTURE), false).await?;
    assert_eq!(status, StatusCode::OK);
    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn the_install_route_takes_a_three_mib_body_and_no_more() -> TestResult {
    let data = TempDir::new()?;
    let d = boot(data.path()).await?;
    let manifest: Value = serde_json::from_str(&manifest("it", "0.1.0", ""))?;
    let source = json!({ "kind": "inline",
                         "pack": { "manifest": manifest, "catalog": { "language.label": "Lingua" } } });
    let (status, preview) = post(&d, "/api/languages/preview", &source).await?;
    assert_eq!(status, StatusCode::OK, "{preview}");
    let request =
        json!({ "source": source, "confirmed_notice_hash": preview["notice"]["notice_hash"] });
    let mut body = request.to_string();
    body.push_str(&" ".repeat(THREE_MIB - body.len()));
    let (status, installed) = send(&d, Method::POST, "/api/languages", body).await?;
    assert_eq!(status, StatusCode::CREATED, "{installed}");
    assert_eq!(installed["manifest"]["language"], "it");

    let over = format!("{}{{}}", " ".repeat(THREE_MIB + 64 * 1024));
    let (status, refused) = send(&d, Method::POST, "/api/languages", over).await?;
    assert_eq!(
        (status, code(&refused)),
        (StatusCode::PAYLOAD_TOO_LARGE, &json!("pack_file_too_large"))
    );
    d.shutdown().await;
    Ok(())
}

#[test]
fn language_check_prints_the_report_touches_no_data_folder_and_exits_0_1_or_2() -> TestResult {
    let scratch = TempDir::new()?;
    let data = scratch.path().join("data");
    let run = |args: &[&str]| -> std::io::Result<(Option<i32>, String)> {
        let out = Command::new(env!("CARGO_BIN_EXE_flow-daemon"))
            .arg("language")
            .args(args)
            .env("FLOW_DATA_DIR", &data)
            .output()?;
        let text = String::from_utf8_lossy(&out.stdout) + String::from_utf8_lossy(&out.stderr);
        Ok((out.status.code(), text.into_owned()))
    };
    let (code, out) = run(&["check", FIXTURE])?;
    assert_eq!(code, Some(0), "{out}");
    assert!(
        out.contains("Español (es) 1.0.0") && out.contains("Translated: 2 of"),
        "{out}"
    );
    assert!(
        out.contains("Unknown, ignored: 1\n  language.retired"),
        "{out}"
    );
    assert_eq!(run(&["check", FIXTURE, "--strict"])?.0, Some(1));

    // Against the English of another core version, here exactly the pack's keys, it is whole.
    let english = scratch.path().join("en.json");
    fs::write(
        &english,
        r#"{ "language.changed": "Now {language}.", "language.label": "Language", "language.retired": "Gone" }"#,
    )?;
    // A link is followed there: it is the developer's reference, not pack content.
    let linked = scratch.path().join("linked-en.json");
    symlink(&english, &linked)?;
    for english in [&english, &linked] {
        let english = english.to_str().unwrap_or_default();
        let (code, out) = run(&["check", FIXTURE, "--strict", "--english", english])?;
        assert_eq!(code, Some(0), "{out}");
    }

    let bad = scratch.path().join("bad");
    write_pack(
        &bad,
        &manifest("es", "0.1.0", ""),
        &format!(r#"{{ "language.label": "{}" }}"#, secret()),
    )?;
    let (code, out) = run(&["check", bad.to_str().unwrap_or_default()])?;
    assert_eq!(code, Some(1), "{out}");
    assert!(
        out.contains("secret_found") && !out.contains("sk-ant"),
        "{out}"
    );

    assert_eq!(run(&["check", "/nonexistent/prometheon-pack"])?.0, Some(2));
    assert_eq!(run(&["check"])?.0, Some(2));
    assert_eq!(
        run(&["check", FIXTURE, "--english", "/nonexistent/en.json"])?.0,
        Some(2)
    );
    assert!(!data.exists());
    Ok(())
}
