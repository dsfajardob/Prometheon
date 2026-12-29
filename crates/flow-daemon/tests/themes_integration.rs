#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! Theme packs (EPC-025, PACK-01; `docs/plan/LINE-C-THEMES.md` §6): store, preview, install,
//! replace, remove, compile and serve theme pack assets, plus picture metadata/trailing-byte
//! stripping, bidi/format consent notice refusal, `dev` origin labeling, `needs_newer_core`
//! preview vs install, `report.ignored` carriage, and strict read-only GET behavior. No CLI is
//! probed or run.

mod support;

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime},
};

use axum::{
    body::{Body, to_bytes},
    http::{HeaderMap, Method, Request, StatusCode, header},
};
use flow_daemon::{
    ActiveThemeIcon, DaemonConfig, RunningDaemon, resolve_active_theme_icon,
    start_daemon_with_detector_and_platform,
};
use flow_engine::media_review::encode_base64;
use flow_harnesses::{FakePlatformServices, HostCliProviderDetector};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const SENTINEL_FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../tests/fixtures/themes/sentinel"
);
const EXTREME_FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../tests/fixtures/themes/extreme"
);
const RICH_FIXTURE_JSON: &str = include_str!("../../../tests/fixtures/themes/hostile/_rich.json");
const UNPROCESSABLE: StatusCode = StatusCode::UNPROCESSABLE_ENTITY;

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

async fn send_raw(
    d: &RunningDaemon,
    method: Method,
    uri: &str,
    body: String,
) -> TestResult<(StatusCode, HeaderMap, Vec<u8>)> {
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body))?;
    let response = d.router().oneshot(request).await?;
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = to_bytes(response.into_body(), 32 << 20).await?.to_vec();
    Ok((status, headers, bytes))
}

async fn send(
    d: &RunningDaemon,
    method: Method,
    uri: &str,
    body: String,
) -> TestResult<(StatusCode, Value)> {
    let (status, _, bytes) = send_raw(d, method, uri, body).await?;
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

fn refusal_code(body: &Value) -> &Value {
    &body["theme_refusal"]["code"]
}

async fn preview_and_install(
    d: &RunningDaemon,
    source: &Value,
    replace: bool,
    dev: bool,
) -> TestResult<(StatusCode, Value, Value)> {
    let (p_status, preview) = post(d, "/api/themes/preview", source).await?;
    assert_eq!(p_status, StatusCode::OK, "{preview}");
    let request = json!({
        "source": source,
        "confirmed_notice_hash": preview["notice"]["notice_hash"],
        "replace": replace,
        "dev": dev,
    });
    let (i_status, installed) = post(d, "/api/themes", &request).await?;
    Ok((i_status, installed, preview))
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

fn hex_bytes(text: &str) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    (0..text.len())
        .step_by(2)
        .map(|i| {
            Ok(u8::from_str_radix(
                text.get(i..i + 2).ok_or("odd hex")?,
                16,
            )?)
        })
        .collect()
}

/// Materializes `tests/fixtures/themes/hostile/_rich.json` into `dir` as a real pack folder.
fn write_rich_fixture(dir: &Path) -> TestResult {
    let doc: Value = serde_json::from_str(RICH_FIXTURE_JSON)?;
    let files = doc["files"].as_object().ok_or("no files")?;
    for (rel, spec) in files {
        let dest = dir.join(rel);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        let bytes = if let Some(h) = spec.get("$hex").and_then(Value::as_str) {
            hex_bytes(h)?
        } else if let Some(t) = spec.get("$text").and_then(Value::as_str) {
            t.as_bytes().to_vec()
        } else {
            serde_json::to_vec_pretty(spec)?
        };
        fs::write(dest, bytes)?;
    }
    Ok(())
}

fn png_chunk(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut out = u32::try_from(body.len())
        .unwrap_or(0)
        .to_be_bytes()
        .to_vec();
    out.extend_from_slice(kind);
    out.extend_from_slice(body);
    out.extend_from_slice(&[0xAE, 0x42, 0x60, 0x82]);
    out
}

fn minimal_png_with_metadata_and_trailing() -> Vec<u8> {
    let mut out = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    out.extend_from_slice(&png_chunk(
        b"IHDR",
        &[0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0],
    ));
    out.extend_from_slice(&png_chunk(b"tEXt", b"Author\0HiddenText"));
    out.extend_from_slice(&png_chunk(b"eXIf", b"Exif\0\0Coords"));
    out.extend_from_slice(&png_chunk(b"tIME", &[7, 234, 1, 2, 3, 4, 5]));
    out.extend_from_slice(&png_chunk(b"IDAT", &[]));
    out.extend_from_slice(&png_chunk(b"IEND", &[]));
    out.extend_from_slice(b"TRAILING_BYTES_AFTER_IEND");
    out
}

fn minimal_pack_folder(
    dir: &Path,
    id: &str,
    name: &str,
    author: &str,
    version: &str,
) -> TestResult {
    fs::create_dir_all(dir)?;
    let manifest = json!({
        "schema_version": 1,
        "id": id,
        "name": name,
        "version": version,
        "author": author,
        "core": { "min": "0.1.0" },
        "contract": 1,
        "modes": ["dark"],
        "theme": "theme.json",
        "touches": ["tokens"]
    });
    let theme = json!({
        "tokens": { "shared": { "radius": { "md": 4 } } }
    });
    fs::write(
        dir.join("prometheon-theme.json"),
        serde_json::to_vec_pretty(&manifest)?,
    )?;
    fs::write(dir.join("theme.json"), serde_json::to_vec_pretty(&theme)?)?;
    Ok(())
}

#[tokio::test]
async fn folder_preview_install_compiled_assets_strict_get_and_remove_lifecycle() -> TestResult {
    let data = TempDir::new()?;
    let d = boot(data.path()).await?;

    // Empty list: strict GET writes nothing (does not even create themes/).
    let (status, empty_list) = get(&d, "/api/themes").await?;
    assert_eq!(status, StatusCode::OK, "{empty_list}");
    assert_eq!(empty_list["builtin"]["id"], "base");
    assert_eq!(empty_list["installed"], json!([]));
    assert!(!data.path().join("themes").exists());

    // Preview writes nothing and returns preview assets as data URLs.
    let sentinel_src = folder(SENTINEL_FIXTURE);
    let (status, preview) = post(&d, "/api/themes/preview", &sentinel_src).await?;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert!(!data.path().join("themes").exists());
    assert_eq!(preview["manifest"]["id"], "sentinel");
    assert_eq!(preview["compatibility"]["status"], "compatible");
    assert!(preview.get("replaces_version").is_none());
    assert_ne!(preview["unchanged"], true);
    let preview_assets = preview["compiled"]["assets"]
        .as_array()
        .ok_or("preview compiled assets missing")?;
    assert_eq!(preview_assets.len(), 2);
    for asset in preview_assets {
        let path = asset["path"].as_str().unwrap_or("");
        assert!(
            path.starts_with("data:") && path.contains(";base64,"),
            "preview asset must be a data URL: {path}"
        );
    }

    // Wrong notice hash is refused (409) and writes nothing.
    let bad_req = json!({
        "source": sentinel_src,
        "confirmed_notice_hash": "0".repeat(64),
    });
    let (status, refused) = post(&d, "/api/themes", &bad_req).await?;
    assert_eq!(
        (status, refusal_code(&refused)),
        (StatusCode::CONFLICT, &json!("notice_not_confirmed"))
    );
    assert!(!data.path().join("themes").exists());

    // Confirm notice hash -> 201 Created, origin: user.
    let (status, installed, _) = preview_and_install(&d, &sentinel_src, false, false).await?;
    assert_eq!(status, StatusCode::CREATED, "{installed}");
    assert_eq!(installed["manifest"]["id"], "sentinel");
    assert_eq!(installed["record"]["origin"], "user");
    assert!(installed["compiled_hash"].is_string());
    assert!(installed.get("unusable").is_none());

    // Second preview of identical source reports unchanged: true and replaces_version.
    let (status, preview2) = post(&d, "/api/themes/preview", &sentinel_src).await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(preview2["unchanged"], true);
    assert_eq!(preview2["replaces_version"], "1.0.0");
    assert!(preview2.get("replaces_author").is_none());
    assert!(preview2.get("new_touches").is_none());

    // Installing identical content again changes nothing and answers 200 OK.
    let before_reinstall = snapshot(&data.path().join("themes"));
    let (status, again, _) = preview_and_install(&d, &sentinel_src, false, false).await?;
    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(snapshot(&data.path().join("themes")), before_reinstall);

    // Compiled route and asset route with immutable/nosniff/sandbox headers.
    let before_gets = snapshot(&data.path().join("themes"));
    let (status, list_resp) = get(&d, "/api/themes").await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list_resp["installed"].as_array().map(Vec::len), Some(1));

    let (status, one) = get(&d, "/api/themes/sentinel").await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(one["manifest"]["id"], "sentinel");

    let (status, compiled) = get(&d, "/api/themes/sentinel/compiled").await?;
    assert_eq!(status, StatusCode::OK, "{compiled}");
    assert_eq!(compiled["compiled_hash"], one["compiled_hash"]);
    assert!(compiled.get("raw_css_path").is_none());
    let assets = compiled["assets"].as_array().ok_or("no compiled assets")?;
    assert_eq!(assets.len(), 2);
    for asset in assets {
        let asset_path = asset["path"].as_str().ok_or("no asset path")?;
        assert!(asset_path.starts_with("/api/themes/sentinel/assets/"));
        let (a_status, headers, bytes) =
            send_raw(&d, Method::GET, asset_path, String::new()).await?;
        assert_eq!(a_status, StatusCode::OK, "{asset_path}");
        assert!(!bytes.is_empty());
        assert_eq!(
            headers
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok()),
            asset["media_type"].as_str()
        );
        assert_eq!(
            headers
                .get(header::X_CONTENT_TYPE_OPTIONS)
                .and_then(|v| v.to_str().ok()),
            Some("nosniff")
        );
        assert_eq!(
            headers
                .get(header::CONTENT_SECURITY_POLICY)
                .and_then(|v| v.to_str().ok()),
            Some("sandbox")
        );
        assert_eq!(
            headers
                .get(header::CACHE_CONTROL)
                .and_then(|v| v.to_str().ok()),
            Some("public, max-age=31536000, immutable")
        );
    }

    // Wrong extension or unknown hash returns 404.
    let bad_hash = "0".repeat(64);
    let (status, _) = get(&d, &format!("/api/themes/sentinel/assets/{bad_hash}.png")).await?;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = get(&d, &format!("/api/themes/sentinel/assets/{bad_hash}.html")).await?;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Immutable theme asset loads succeed without Origin (for <img> / CSS url()), while
    // non-asset routes reject foreign Origins.
    let first_asset_path = assets[0]["path"].as_str().ok_or("no asset path")?;
    let no_origin_req = Request::builder()
        .method(Method::GET)
        .uri(first_asset_path)
        .header(header::HOST, d.addr().to_string())
        .body(Body::empty())?;
    let no_origin_resp = d.router().oneshot(no_origin_req).await?;
    assert_eq!(no_origin_resp.status(), StatusCode::OK);
    let foreign_origin_req = Request::builder()
        .method(Method::GET)
        .uri("/api/themes/sentinel/compiled")
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, "https://evil.example")
        .body(Body::empty())?;
    let foreign_origin_resp = d.router().oneshot(foreign_origin_req).await?;
    assert_eq!(foreign_origin_resp.status(), StatusCode::FORBIDDEN);

    // Strict GET rule: zero disk modifications across all GET endpoints.
    assert_eq!(snapshot(&data.path().join("themes")), before_gets);

    // DELETE removes the theme cleanly; subsequent GET/DELETE answer 404.
    let (status, _) = send(&d, Method::DELETE, "/api/themes/sentinel", String::new()).await?;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, not_found) = get(&d, "/api/themes/sentinel").await?;
    assert_eq!(
        (status, refusal_code(&not_found)),
        (StatusCode::NOT_FOUND, &json!("not_installed"))
    );
    let (status, not_found_del) =
        send(&d, Method::DELETE, "/api/themes/sentinel", String::new()).await?;
    assert_eq!(
        (status, refusal_code(&not_found_del)),
        (StatusCode::NOT_FOUND, &json!("not_installed"))
    );

    // Extreme fixture also previews and installs cleanly.
    let (status, installed_ext, _) =
        preview_and_install(&d, &folder(EXTREME_FIXTURE), false, false).await?;
    assert_eq!(status, StatusCode::CREATED, "{installed_ext}");
    assert_eq!(installed_ext["manifest"]["id"], "extreme");

    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn rich_pack_carries_ignored_guarded_entries_and_hides_raw_css_in_list() -> TestResult {
    let data = TempDir::new()?;
    let scratch = TempDir::new()?;
    let rich_dir = scratch.path().join("rich_pack");
    write_rich_fixture(&rich_dir)?;

    let d = boot(data.path()).await?;
    let src = folder(&rich_dir);
    let (status, installed, preview) = preview_and_install(&d, &src, false, false).await?;
    assert_eq!(status, StatusCode::CREATED, "{installed}");

    // Dropped guarded entries are carried in report.ignored on preview, get, and list.
    let expected_ignored = json!([
        "theme.json#/annotations/anchors/1",
        "theme.json#/art/question.art",
        "theme.json#/parts/question-title",
        "theme.json#/slots/question.layout",
    ]);
    assert_eq!(preview["report"]["ignored"], expected_ignored);
    assert_eq!(installed["report"]["ignored"], expected_ignored);

    // Preview and GET /{id} carry raw_css.css; GET /api/themes list leaves it out.
    assert!(preview["notice"]["raw_css"]["css"].is_string());
    assert!(installed["raw_css"]["css"].is_string());
    assert_eq!(installed["report"]["raw_css"]["used"], false);
    assert!(
        installed["preview_path"]
            .as_str()
            .is_some_and(|p| p.starts_with("/api/themes/rich_pack/assets/"))
    );

    let (status, list) = get(&d, "/api/themes").await?;
    assert_eq!(status, StatusCode::OK);
    let entry = &list["installed"][0];
    assert!(entry["raw_css"].is_object());
    assert!(entry["raw_css"].get("css").is_none());
    assert_eq!(entry["report"]["ignored"], expected_ignored);

    // Sending raw CSS consent while developer switch is off -> 422 raw_css_off.
    let raw_req = json!({
        "source": src,
        "confirmed_notice_hash": preview["notice"]["notice_hash"],
        "confirmed_raw_css_notice_hash": preview["notice"]["raw_css"]["notice_hash"],
        "replace": true,
    });
    let (status, refused) = post(&d, "/api/themes", &raw_req).await?;
    assert_eq!(
        (status, refusal_code(&refused)),
        (UNPROCESSABLE, &json!("raw_css_off"))
    );

    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn picture_metadata_and_trailing_bytes_after_png_iend_are_stripped_at_install() -> TestResult
{
    let data = TempDir::new()?;
    let scratch = TempDir::new()?;
    let pack_dir = scratch.path().join("clean_pic");
    fs::create_dir_all(pack_dir.join("assets"))?;

    let dirty_png = minimal_png_with_metadata_and_trailing();
    fs::write(pack_dir.join("assets/bg.png"), &dirty_png)?;
    let manifest = json!({
        "schema_version": 1,
        "id": "clean_pic",
        "name": "Clean Pic",
        "version": "1.0.0",
        "author": "Ada",
        "core": { "min": "0.1.0" },
        "contract": 1,
        "modes": ["dark"],
        "theme": "theme.json",
        "touches": ["tokens", "images"],
        "assets": [{ "id": "bg", "kind": "image", "file": "assets/bg.png" }],
        "preview": "bg"
    });
    let theme = json!({ "tokens": { "shared": { "radius": { "md": 4 } } } });
    fs::write(
        pack_dir.join("prometheon-theme.json"),
        serde_json::to_vec_pretty(&manifest)?,
    )?;
    fs::write(
        pack_dir.join("theme.json"),
        serde_json::to_vec_pretty(&theme)?,
    )?;

    let d = boot(data.path()).await?;
    let src = folder(&pack_dir);
    let (status, installed, _) = preview_and_install(&d, &src, false, false).await?;
    assert_eq!(status, StatusCode::CREATED, "{installed}");

    let stored = fs::read(data.path().join("themes/clean_pic/assets/bg.png"))?;
    assert!(stored.len() < dirty_png.len());
    assert!(
        !stored
            .windows(4)
            .any(|w| w == b"tEXt" || w == b"eXIf" || w == b"tIME")
    );
    assert!(!stored.windows(8).any(|w| w == b"TRAILING"));
    // Ends immediately after IEND (4 bytes kind + 4 bytes CRC).
    let iend_pos = stored
        .windows(4)
        .position(|w| w == b"IEND")
        .ok_or("missing IEND")?;
    assert_eq!(stored.len(), iend_pos + 8);

    // Serving the asset returns the stripped bytes, and re-previewing the dirty source still sees
    // `unchanged: true` because both sides strip deterministically.
    let preview_path = installed["preview_path"]
        .as_str()
        .ok_or("no preview_path")?;
    let (status, _, served_bytes) = send_raw(&d, Method::GET, preview_path, String::new()).await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(served_bytes, stored);

    let (status, preview2) = post(&d, "/api/themes/preview", &src).await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(preview2["unchanged"], true);

    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn single_file_and_inline_packs_work_and_dev_only_labels_origin() -> TestResult {
    let data = TempDir::new()?;
    let scratch = TempDir::new()?;
    let dirty_png = minimal_png_with_metadata_and_trailing();
    let pack_file = json!({
        "manifest": {
            "schema_version": 1,
            "id": "packed_theme",
            "name": "Packed Theme",
            "version": "1.0.0",
            "author": "Ada",
            "core": { "min": "0.1.0" },
            "contract": 1,
            "modes": ["dark"],
            "theme": "theme.json",
            "touches": ["tokens", "images"],
            "assets": [{ "id": "tile", "kind": "image", "file": "assets/tile.png" }],
            "preview": "tile"
        },
        "theme": { "tokens": { "shared": { "radius": { "md": 6 } } } },
        "assets": { "tile": encode_base64(&dirty_png) }
    });
    let file_path = scratch
        .path()
        .join("packed_theme.prometheon-theme-pack.json");
    fs::write(&file_path, serde_json::to_vec_pretty(&pack_file)?)?;

    let d = boot(data.path()).await?;

    // `dev: true` still refuses wrong notice hash!
    let file_src = json!({ "kind": "file", "path": file_path });
    let (status, refused) = post(
        &d,
        "/api/themes",
        &json!({
            "source": file_src,
            "confirmed_notice_hash": "wrong",
            "dev": true,
        }),
    )
    .await?;
    assert_eq!(
        (status, refusal_code(&refused)),
        (StatusCode::CONFLICT, &json!("notice_not_confirmed"))
    );

    // Install from File with `dev: true` -> sets origin: dev, strips PNG metadata.
    let (status, installed, _) = preview_and_install(&d, &file_src, false, true).await?;
    assert_eq!(status, StatusCode::CREATED, "{installed}");
    assert_eq!(installed["record"]["origin"], "dev");
    let stored = fs::read(data.path().join("themes/packed_theme/assets/tile.png"))?;
    assert!(!stored.windows(8).any(|w| w == b"TRAILING"));

    // Update via Inline source: different author + new touch (layout).
    let mut updated_pack = pack_file;
    updated_pack["manifest"]["version"] = json!("1.1.0");
    updated_pack["manifest"]["author"] = json!("Bea");
    updated_pack["manifest"]["touches"] = json!(["tokens", "layout", "images"]);
    updated_pack["theme"]["slots"] = json!({ "nav.model": "topbar" });
    let inline_src = json!({ "kind": "inline", "pack": updated_pack });

    let (status, update_preview) = post(&d, "/api/themes/preview", &inline_src).await?;
    assert_eq!(status, StatusCode::OK, "{update_preview}");
    assert_eq!(update_preview["replaces_version"], "1.0.0");
    assert_eq!(update_preview["replaces_author"], "Ada");
    assert_eq!(update_preview["new_touches"], json!(["layout"]));
    assert_ne!(update_preview["unchanged"], true);

    // Without replace: true -> 409 already_installed (even with dev: true!).
    let (status, refused, _) = preview_and_install(&d, &inline_src, false, true).await?;
    assert_eq!(
        (status, refusal_code(&refused)),
        (StatusCode::CONFLICT, &json!("already_installed"))
    );

    // With replace: true -> 201 Created, version 1.1.0.
    let (status, replaced, _) = preview_and_install(&d, &inline_src, true, false).await?;
    assert_eq!(status, StatusCode::CREATED, "{replaced}");
    assert_eq!(replaced["manifest"]["version"], "1.1.0");
    assert_eq!(replaced["record"]["origin"], "user");

    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn bidi_notice_newer_core_links_tampering_and_duplicate_keys_are_enforced() -> TestResult {
    let data = TempDir::new()?;
    let scratch = TempDir::new()?;
    let d = boot(data.path()).await?;

    // 1. Bidi override / format character in consent notice (name & author) -> refused.
    let bidi_dir = scratch.path().join("bidi");
    minimal_pack_folder(&bidi_dir, "bidi_pack", "Clean", "Ada\u{202E}Evil", "1.0.0")?;
    let (status, refused) = post(&d, "/api/themes/preview", &folder(&bidi_dir)).await?;
    assert_eq!(
        (status, refusal_code(&refused)),
        (UNPROCESSABLE, &json!("invalid_manifest"))
    );
    assert_eq!(refused["theme_refusal"]["field"], "author");

    // 2. Duplicate JSON keys in an inline body -> refused.
    let dup_body = r#"{
        "kind": "inline",
        "pack": {
            "manifest": { "schema_version": 1, "id": "dup", "name": "Dup", "version": "1.0.0",
                          "author": "Ada", "core": { "min": "0.1.0" }, "contract": 1,
                          "modes": ["dark"], "theme": "theme.json", "touches": ["tokens"] },
            "theme": { "tokens": { "shared": { "radius": { "md": 4, "md": 8 } } } }
        }
    }"#;
    let (status, refused) =
        send(&d, Method::POST, "/api/themes/preview", dup_body.to_owned()).await?;
    assert_eq!(
        (status, refusal_code(&refused)),
        (UNPROCESSABLE, &json!("unreadable"))
    );

    // 3. Source folder containing `install.json` is refused as unlisted (`installed: false`).
    let forged = scratch.path().join("forged");
    minimal_pack_folder(&forged, "forged", "Forged", "Ada", "1.0.0")?;
    fs::write(forged.join("install.json"), br#"{"origin":"bundled"}"#)?;
    let (status, refused) = post(&d, "/api/themes/preview", &folder(&forged)).await?;
    assert_eq!(
        (status, refusal_code(&refused)),
        (UNPROCESSABLE, &json!("bad_asset"))
    );
    assert_eq!(refused["theme_refusal"]["cause"], "unlisted");

    // 4. Relative path is refused.
    let (status, refused) = post(
        &d,
        "/api/themes/preview",
        &json!({ "kind": "folder", "path": "relative/pack" }),
    )
    .await?;
    assert_eq!(
        (status, refusal_code(&refused)),
        (UNPROCESSABLE, &json!("unreadable"))
    );

    // 5. Symlink source folder & symlink file inside source folder are refused.
    #[cfg(unix)]
    {
        let real = scratch.path().join("real_pack");
        minimal_pack_folder(&real, "real_pack", "Real", "Ada", "1.0.0")?;
        let link_dir = scratch.path().join("link_pack");
        std::os::unix::fs::symlink(&real, &link_dir)?;
        let (status, refused) = post(&d, "/api/themes/preview", &folder(&link_dir)).await?;
        assert_eq!(
            (status, refusal_code(&refused)),
            (UNPROCESSABLE, &json!("unreadable"))
        );

        let link_inside = scratch.path().join("link_inside");
        minimal_pack_folder(&link_inside, "link_inside", "Inside", "Ada", "1.0.0")?;
        fs::remove_file(link_inside.join("theme.json"))?;
        std::os::unix::fs::symlink(real.join("theme.json"), link_inside.join("theme.json"))?;
        let (status, refused) = post(&d, "/api/themes/preview", &folder(&link_inside)).await?;
        assert_eq!(
            (status, refusal_code(&refused)),
            (UNPROCESSABLE, &json!("unreadable"))
        );
    }

    // 6. Pack written for a newer core previews with `needs_newer_core` and `compiled: None`,
    //    and is refused at install.
    let newer = scratch.path().join("future_pack");
    fs::create_dir_all(&newer)?;
    fs::write(
        newer.join("prometheon-theme.json"),
        serde_json::to_vec_pretty(&json!({
            "schema_version": 1,
            "id": "future_pack",
            "name": "Future Pack",
            "version": "1.0.0",
            "author": "Ada",
            "core": { "min": "99.0.0" },
            "contract": 1,
            "modes": ["dark"],
            "theme": "theme.json",
            "touches": ["tokens"]
        }))?,
    )?;
    fs::write(
        newer.join("theme.json"),
        serde_json::to_vec_pretty(&json!({
            "tokens": { "shared": { "radius": { "md": 4 } } }
        }))?,
    )?;
    let (status, preview) = post(&d, "/api/themes/preview", &folder(&newer)).await?;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert_eq!(preview["compatibility"]["status"], "needs_newer_core");
    assert!(preview.get("compiled").is_none());
    let (status, refused) = post(
        &d,
        "/api/themes",
        &json!({
            "source": folder(&newer),
            "confirmed_notice_hash": preview["notice"]["notice_hash"],
        }),
    )
    .await?;
    assert_eq!(
        (status, refusal_code(&refused)),
        (UNPROCESSABLE, &json!("needs_newer_core"))
    );

    // 7. Hand-editing an installed pack makes it unusable on read; re-installing repairs it.
    let good = scratch.path().join("good_pack");
    minimal_pack_folder(&good, "good_pack", "Good", "Ada", "1.0.0")?;
    let (status, installed, _) = preview_and_install(&d, &folder(&good), false, false).await?;
    assert_eq!(status, StatusCode::CREATED, "{installed}");

    // Tamper with theme.json on disk.
    fs::write(
        data.path().join("themes/good_pack/theme.json"),
        b"{ bad json",
    )?;
    let (status, tampered) = get(&d, "/api/themes/good_pack").await?;
    assert_eq!(status, StatusCode::OK, "{tampered}");
    assert!(tampered["unusable"].is_object());
    assert!(tampered.get("compiled_hash").is_none());
    let (status, comp_err) = get(&d, "/api/themes/good_pack/compiled").await?;
    assert_eq!(status, UNPROCESSABLE, "{comp_err}");

    // Preview sees unchanged: false and re-installing repairs it even without replace: true
    // because the corrupted manifest does not pass.
    let (status, repair_preview) = post(&d, "/api/themes/preview", &folder(&good)).await?;
    assert_eq!(status, StatusCode::OK);
    assert_ne!(repair_preview["unchanged"], true);
    let (status, repaired, _) = preview_and_install(&d, &folder(&good), false, false).await?;
    assert_eq!(status, StatusCode::CREATED, "{repaired}");
    assert!(repaired.get("unusable").is_none());
    assert!(repaired["compiled_hash"].is_string());

    // 8. Installing past the contract's `installed_themes` cap returns 409 too_many_packs.
    for i in 0..64 {
        fs::create_dir_all(data.path().join("themes").join(format!("slot_{i:02}")))?;
    }
    let overflow = scratch.path().join("overflow_pack");
    minimal_pack_folder(&overflow, "overflow_pack", "Overflow", "Ada", "1.0.0")?;
    let (status, refused, _) = preview_and_install(&d, &folder(&overflow), false, false).await?;
    assert_eq!(
        (status, refusal_code(&refused)),
        (StatusCode::CONFLICT, &json!("too_many_packs"))
    );
    assert_eq!(refused["theme_refusal"]["max"], 64);

    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn compiled_vector_art_and_graph_background_svgs_are_served_with_safe_headers() -> TestResult
{
    let data = TempDir::new()?;
    let scratch = TempDir::new()?;
    let rich_dir = scratch.path().join("rich_pack");
    write_rich_fixture(&rich_dir)?;
    // Add repo metadata directly in the source folder to verify HTTP preview/install skip it too.
    fs::create_dir_all(rich_dir.join(".git"))?;
    fs::write(rich_dir.join(".git/HEAD"), b"ref: refs/heads/main\n")?;
    fs::write(rich_dir.join("README.md"), b"# Rich\n")?;
    fs::write(rich_dir.join("LICENSE"), b"MIT\n")?;

    let d = boot(data.path()).await?;
    let src = folder(&rich_dir);
    let (status, installed, preview) = preview_and_install(&d, &src, false, true).await?;
    assert_eq!(status, StatusCode::CREATED, "{installed}");

    // Preview carries data: URLs for generated runtime vector SVGs.
    let preview_assets = preview["compiled"]["assets"]
        .as_array()
        .ok_or("preview assets")?;
    let prev_light = preview_assets
        .iter()
        .find(|a| a["id"] == "corner_light")
        .ok_or("missing preview corner_light")?;
    assert_eq!(prev_light["generated"], true);
    assert_eq!(prev_light["media_type"], "image/svg+xml");
    assert!(
        prev_light["path"]
            .as_str()
            .is_some_and(|p| p.starts_with("data:image/svg+xml;base64,"))
    );

    // Compiled endpoint exposes immutable asset paths for corner_light and corner_dark, and GET
    // serves both SVGs with sandbox CSP + nosniff.
    let (status, compiled) = get(&d, "/api/themes/rich_pack/compiled").await?;
    assert_eq!(status, StatusCode::OK, "{compiled}");
    assert_eq!(compiled["runtime"]["art"]["brand.mark"]["vector"], "corner");
    assert_eq!(
        compiled["runtime"]["graph"]["background"]["vector"],
        "corner"
    );
    let assets = compiled["assets"].as_array().ok_or("compiled assets")?;
    for id in ["corner_light", "corner_dark"] {
        let asset = assets
            .iter()
            .find(|a| a["id"] == id)
            .ok_or_else(|| format!("missing {id}"))?;
        assert_eq!(asset["generated"], true);
        let path = asset["path"].as_str().ok_or("asset path")?;
        let (st, headers, bytes) = send_raw(&d, Method::GET, path, String::new()).await?;
        assert_eq!(st, StatusCode::OK, "{id}: {path}");
        assert_eq!(
            headers
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok()),
            Some("image/svg+xml")
        );
        assert_eq!(
            headers
                .get(header::CONTENT_SECURITY_POLICY)
                .and_then(|v| v.to_str().ok()),
            Some("sandbox")
        );
        assert_eq!(
            headers
                .get(header::X_CONTENT_TYPE_OPTIONS)
                .and_then(|v| v.to_str().ok()),
            Some("nosniff")
        );
        let svg = std::str::from_utf8(&bytes)?;
        assert!(svg.starts_with("<svg ") && svg.contains("<path d=\"") && svg.ends_with("</svg>"));
    }

    d.shutdown().await;
    Ok(())
}

async fn boot_with_fake_platform(
    data: &Path,
    fake: &FakePlatformServices,
) -> TestResult<RunningDaemon> {
    let config = DaemonConfig {
        data_dir: data.to_path_buf(),
        port: 0,
        plugin_clone_dir: data.join("clones"),
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let detector = Arc::new(HostCliProviderDetector::with_options(
        Some(Vec::new()),
        Duration::from_secs(1),
    ));
    Ok(start_daemon_with_detector_and_platform(
        support::accepted(config),
        detector,
        Arc::new(fake.clone()),
    )
    .await?)
}

fn minimal_png_sized(width: u32, height: u32) -> Vec<u8> {
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    let mut out = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    out.extend_from_slice(&png_chunk(b"IHDR", &ihdr));
    out.extend_from_slice(&png_chunk(b"IDAT", &[]));
    out.extend_from_slice(&png_chunk(b"IEND", &[]));
    out
}

fn write_icon_pack(
    dir: &Path,
    id: &str,
    version: &str,
    with_app_icon: bool,
    png_bytes: &[u8],
) -> TestResult {
    fs::create_dir_all(dir.join("assets"))?;
    let mut manifest = json!({
        "schema_version": 1,
        "id": id,
        "name": format!("Theme {id}"),
        "version": version,
        "author": "Prometheon tests",
        "core": { "min": "0.1.0" },
        "contract": 1,
        "modes": ["dark"],
        "theme": "theme.json",
        "touches": ["tokens", "images"],
        "assets": [
            { "id": "preview_shot", "kind": "image", "file": "assets/preview.png" }
        ],
        "preview": "preview_shot"
    });
    fs::write(dir.join("assets/preview.png"), minimal_png_sized(8, 4))?;
    if with_app_icon {
        manifest["assets"]
            .as_array_mut()
            .ok_or("assets array")?
            .push(json!({ "id": "dock_icon", "kind": "image", "file": "assets/app-icon.png" }));
        manifest["app_icon"] = json!("dock_icon");
        fs::write(dir.join("assets/app-icon.png"), png_bytes)?;
    }
    fs::write(
        dir.join("prometheon-theme.json"),
        serde_json::to_vec_pretty(&manifest)?,
    )?;
    fs::write(
        dir.join("theme.json"),
        serde_json::to_vec_pretty(&json!({
            "tokens": { "shared": { "radius": { "md": 6 } } }
        }))?,
    )?;
    Ok(())
}

#[tokio::test]
async fn theme_app_icon_sync_tracks_active_pack_lifecycle() -> TestResult {
    let data = TempDir::new()?;
    let scratch = TempDir::new()?;
    let fake = FakePlatformServices::new();

    let alpha_dir = scratch.path().join("alpha");
    let beta_dir = scratch.path().join("beta");
    let preview_only_dir = scratch.path().join("preview_only");
    write_icon_pack(
        &alpha_dir,
        "alpha",
        "1.0.0",
        true,
        &minimal_png_sized(16, 16),
    )?;
    write_icon_pack(&beta_dir, "beta", "1.0.0", true, &minimal_png_sized(24, 24))?;
    write_icon_pack(
        &preview_only_dir,
        "preview_only",
        "1.0.0",
        false,
        &minimal_png_sized(16, 16),
    )?;

    let d = boot_with_fake_platform(data.path(), &fake).await?;
    d.state().platform().wait_app_icon_sync_idle().await;
    let mut rx = d.watch_theme_icon();
    assert_eq!(*rx.borrow_and_update(), ActiveThemeIcon::Default);
    // Startup syncs Default once.
    assert_eq!(fake.app_icons(), vec![None]);

    // Install alpha (inactive while base is active): must NOT overwrite the OS icon.
    let (st, installed_alpha, preview_alpha) =
        preview_and_install(&d, &folder(&alpha_dir), false, false).await?;
    assert_eq!(st, StatusCode::CREATED, "{installed_alpha}");
    d.state().platform().wait_app_icon_sync_idle().await;
    assert!(
        installed_alpha["app_icon_path"]
            .as_str()
            .is_some_and(|p| p.starts_with("/api/themes/alpha/assets/") && p.ends_with(".png")),
        "{installed_alpha}"
    );
    assert!(
        preview_alpha["compiled"]["app_icon_path"]
            .as_str()
            .is_some_and(|p| p.starts_with("data:image/png;base64,")),
        "{preview_alpha}"
    );
    assert_eq!(fake.app_icons(), vec![None]);

    // Switching to alpha applies alpha's canonical PNG path and notifies the watch channel.
    let (st, _) = send(
        &d,
        Method::PATCH,
        "/api/settings",
        json!({ "appearance": { "theme_pack": "alpha" } }).to_string(),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    d.state().platform().wait_app_icon_sync_idle().await;
    let expected_alpha_png =
        fs::canonicalize(data.path().join("themes/alpha/assets/app-icon.png"))?;
    assert_eq!(
        resolve_active_theme_icon(data.path(), Some(&"alpha".into())),
        ActiveThemeIcon::Custom {
            theme_id: "alpha".into(),
            png_path: expected_alpha_png.clone(),
        }
    );
    assert_eq!(
        *rx.borrow_and_update(),
        ActiveThemeIcon::Custom {
            theme_id: "alpha".into(),
            png_path: expected_alpha_png.clone(),
        }
    );
    assert_eq!(
        fake.app_icons(),
        vec![None, Some(expected_alpha_png.clone())]
    );

    // Unrelated settings patch does NOT trigger a redundant set_app_icon call.
    let (st, _) = send(
        &d,
        Method::PATCH,
        "/api/settings",
        json!({ "keep_awake_while_running": true }).to_string(),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    d.state().platform().wait_app_icon_sync_idle().await;
    assert_eq!(fake.app_icons().len(), 2);

    // Installing an INACTIVE pack with app_icon (beta) does NOT overwrite alpha's icon.
    let (st, installed_beta, _) = preview_and_install(&d, &folder(&beta_dir), false, false).await?;
    assert_eq!(st, StatusCode::CREATED, "{installed_beta}");
    d.state().platform().wait_app_icon_sync_idle().await;
    assert_eq!(fake.app_icons().len(), 2);

    // Replacing the ACTIVE pack (alpha) with new PNG bytes at the same path re-syncs and wakes watch!
    let alpha_v2 = scratch.path().join("alpha_v2");
    write_icon_pack(
        &alpha_v2,
        "alpha",
        "1.1.0",
        true,
        &minimal_png_sized(32, 32),
    )?;
    let (st, replaced_alpha, _) = preview_and_install(&d, &folder(&alpha_v2), true, false).await?;
    assert_eq!(st, StatusCode::CREATED, "{replaced_alpha}");
    d.state().platform().wait_app_icon_sync_idle().await;
    assert!(rx.has_changed()?);
    let _ = rx.borrow_and_update();
    assert_eq!(
        fake.app_icons(),
        vec![
            None,
            Some(expected_alpha_png.clone()),
            Some(expected_alpha_png.clone()),
        ]
    );

    // Switching to a pack with ONLY `preview` (no `app_icon`) restores Default (never stretches preview).
    let (st, installed_preview_only, _) =
        preview_and_install(&d, &folder(&preview_only_dir), false, false).await?;
    assert_eq!(st, StatusCode::CREATED, "{installed_preview_only}");
    assert!(installed_preview_only.get("app_icon_path").is_none());
    let (st, _) = send(
        &d,
        Method::PATCH,
        "/api/settings",
        json!({ "appearance": { "theme_pack": "preview_only" } }).to_string(),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    d.state().platform().wait_app_icon_sync_idle().await;
    assert_eq!(*rx.borrow_and_update(), ActiveThemeIcon::Default);
    assert_eq!(fake.app_icons().last(), Some(&None));

    // Switch back to beta, then switch to `base` -> restores Default.
    let (st, _) = send(
        &d,
        Method::PATCH,
        "/api/settings",
        json!({ "appearance": { "theme_pack": "beta" } }).to_string(),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    d.state().platform().wait_app_icon_sync_idle().await;
    let expected_beta_png = fs::canonicalize(data.path().join("themes/beta/assets/app-icon.png"))?;
    assert_eq!(
        fake.app_icons().last(),
        Some(&Some(expected_beta_png.clone()))
    );

    let (st, _) = send(
        &d,
        Method::PATCH,
        "/api/settings",
        json!({ "appearance": { "theme_pack": "base" } }).to_string(),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    d.state().platform().wait_app_icon_sync_idle().await;
    assert_eq!(*rx.borrow_and_update(), ActiveThemeIcon::Default);
    assert_eq!(fake.app_icons().last(), Some(&None));

    // Switch to beta again, then DELETE beta while active -> reverts cleanly to Default.
    let (st, _) = send(
        &d,
        Method::PATCH,
        "/api/settings",
        json!({ "appearance": { "theme_pack": "beta" } }).to_string(),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    d.state().platform().wait_app_icon_sync_idle().await;
    assert_eq!(fake.app_icons().last(), Some(&Some(expected_beta_png)));

    let (st, _) = send(&d, Method::DELETE, "/api/themes/beta", String::new()).await?;
    assert_eq!(st, StatusCode::NO_CONTENT);
    d.state().platform().wait_app_icon_sync_idle().await;
    assert_eq!(*rx.borrow_and_update(), ActiveThemeIcon::Default);
    assert_eq!(fake.app_icons().last(), Some(&None));

    // Re-select alpha and restart the daemon: startup must immediately sync alpha's icon!
    let (st, _) = send(
        &d,
        Method::PATCH,
        "/api/settings",
        json!({ "appearance": { "theme_pack": "alpha" } }).to_string(),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    d.shutdown().await;

    let fake_restart = FakePlatformServices::new();
    let restarted = boot_with_fake_platform(data.path(), &fake_restart).await?;
    restarted.state().platform().wait_app_icon_sync_idle().await;
    assert_eq!(
        *restarted.watch_theme_icon().borrow(),
        ActiveThemeIcon::Custom {
            theme_id: "alpha".into(),
            png_path: expected_alpha_png.clone(),
        }
    );
    assert_eq!(fake_restart.app_icons(), vec![Some(expected_alpha_png)]);
    restarted.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn github_theme_source_rejects_unsafe_urls_on_preview_and_install() -> TestResult {
    let data = TempDir::new()?;
    let d = boot(data.path()).await?;

    let hostile_sources = [
        json!({ "kind": "github", "url": "http://github.com/owner/repo" }),
        json!({ "kind": "github", "url": "file:///etc/passwd" }),
        json!({ "kind": "github", "url": "ssh://git@github.com/owner/repo.git" }),
        json!({ "kind": "github", "url": "https://user:pass@github.com/owner/repo" }),
        json!({ "kind": "github", "url": "https://evil.example/owner/repo" }),
        json!({ "kind": "github", "url": "https://127.0.0.1/owner/repo" }),
        json!({ "kind": "github", "url": "https://github.com/owner/repo/tree/main/../escape" }),
        json!({ "kind": "github", "url": "-u=evil/repo" }),
        json!({ "kind": "github", "url": "owner/repo", "git_ref": "--upload-pack=evil" }),
        json!({ "kind": "github", "url": "https://raw.githubusercontent.com/owner/repo/main/README.md" }),
    ];

    for source in hostile_sources {
        let (p_status, p_body) = post(&d, "/api/themes/preview", &source).await?;
        assert_eq!(
            (p_status, refusal_code(&p_body)),
            (UNPROCESSABLE, &json!("unreadable")),
            "preview should reject {source}: {p_body}"
        );
        let (i_status, i_body) = post(
            &d,
            "/api/themes",
            &json!({
                "source": source,
                "confirmed_notice_hash": "0".repeat(64),
            }),
        )
        .await?;
        assert_eq!(
            (i_status, refusal_code(&i_body)),
            (UNPROCESSABLE, &json!("unreadable")),
            "install should reject {source}: {i_body}"
        );
    }

    assert!(!data.path().join("themes").exists());
    assert!(!data.path().join("clones").exists());

    d.shutdown().await;
    Ok(())
}
