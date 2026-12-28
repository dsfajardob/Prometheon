#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! Daemon raw CSS serving, two-key consent (`appearance.raw_theme_css` + per-version notice hash
//! in `install.json`), settings import refusal, diagnostics reporting, and `theme reset`
//! (EPC-025 RAW-01; `docs/plan/LINE-C-THEMES.md` §4.6, §6.5). No CLI is probed or run.

mod support;

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    time::SystemTime,
};

use axum::{
    body::{Body, to_bytes},
    http::{HeaderMap, Method, Request, StatusCode, header},
};
use flow_contracts::ThemePackId;
use flow_daemon::{DaemonConfig, RunningDaemon};
use flow_engine::theme_raw_css::raw_css_notice_hash;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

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
    let bytes = to_bytes(response.into_body(), 16 << 20).await?.to_vec();
    Ok((status, headers, bytes))
}

async fn send(
    d: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Option<&Value>,
) -> TestResult<(StatusCode, Value)> {
    let (status, _, bytes) = send_raw(
        d,
        method,
        uri,
        body.map_or_else(String::new, ToString::to_string),
    )
    .await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

fn refusal_code(body: &Value) -> &Value {
    &body["theme_refusal"]["code"]
}

fn raw_pack_source(id: &str, version: &str, raw_css: Option<&str>) -> Value {
    let mut manifest = json!({
        "schema_version": 1,
        "id": id,
        "name": format!("Theme {id}"),
        "version": version,
        "author": "Ada",
        "core": { "min": "0.1.0" },
        "contract": 1,
        "modes": ["dark"],
        "theme": "theme.json",
        "touches": if raw_css.is_some() { json!(["tokens", "raw_css"]) } else { json!(["tokens"]) }
    });
    if raw_css.is_some() {
        manifest["raw_css"] = json!("raw.css");
    }
    let mut pack = json!({
        "manifest": manifest,
        "theme": { "tokens": { "shared": { "radius": { "md": 6 } } } }
    });
    if let Some(css) = raw_css {
        pack["raw_css"] = json!(css);
    }
    json!({ "kind": "inline", "pack": pack })
}

fn snapshot(dir: &Path) -> BTreeMap<PathBuf, (Vec<u8>, Option<SystemTime>)> {
    let mut seen = BTreeMap::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(next) = stack.pop() {
        for entry in fs::read_dir(&next).into_iter().flatten().flatten() {
            let path = entry.path();
            let meta = fs::symlink_metadata(&path).ok();
            if meta.as_ref().is_some_and(fs::Metadata::is_dir) {
                stack.push(path.clone());
            }
            seen.insert(
                path.clone(),
                (
                    fs::read(&path).unwrap_or_default(),
                    meta.and_then(|m| m.modified().ok()),
                ),
            );
        }
    }
    seen
}

#[tokio::test]
async fn switch_default_save_effective_and_import_never_enables_raw_css() -> TestResult {
    let data = TempDir::new()?;
    let d = boot(data.path()).await?;

    // Off by default when missing in settings.json.
    let (st, raw_settings) = send(&d, Method::GET, "/api/settings", None).await?;
    assert_eq!(st, StatusCode::OK);
    assert!(raw_settings.pointer("/appearance/raw_theme_css").is_none());
    let (st, eff) = send(&d, Method::GET, "/api/settings/effective", None).await?;
    assert_eq!(st, StatusCode::OK, "{eff}");
    assert_eq!(eff["settings"]["appearance"]["raw_theme_css"], false);
    assert_eq!(eff["sources"]["appearance.raw_theme_css"], "app_default");

    // Settings import never turns raw_theme_css on (CONTRACT-02), even when alone under appearance.
    let (st, _) = send(
        &d,
        Method::PATCH,
        "/api/settings",
        Some(&json!({ "appearance": { "theme": "dark" } })),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    let import_only_raw = json!({
        "schema_version": 1,
        "kind": "prometheon_settings",
        "exported_at_utc_ms": 0,
        "settings": { "appearance": { "raw_theme_css": true } }
    });
    let (st, imported) = send(
        &d,
        Method::POST,
        "/api/settings/import",
        Some(&import_only_raw),
    )
    .await?;
    assert_eq!(st, StatusCode::OK, "{imported}");
    assert_eq!(imported["refused"][0]["field"], "appearance.raw_theme_css");
    assert_eq!(imported["refused"][0]["code"], "not_imported");
    let (_, eff) = send(&d, Method::GET, "/api/settings/effective", None).await?;
    assert_eq!(eff["settings"]["appearance"]["raw_theme_css"], false);
    assert_eq!(eff["settings"]["appearance"]["theme"], "dark");

    // PATCH turns the switch on, off, and clears it cleanly.
    let (st, saved) = send(
        &d,
        Method::PATCH,
        "/api/settings",
        Some(&json!({ "appearance": { "raw_theme_css": true } })),
    )
    .await?;
    assert_eq!(st, StatusCode::OK, "{saved}");
    assert_eq!(saved["appearance"]["raw_theme_css"], true);
    let (_, eff) = send(&d, Method::GET, "/api/settings/effective", None).await?;
    assert_eq!(eff["settings"]["appearance"]["raw_theme_css"], true);
    assert_eq!(eff["sources"]["appearance.raw_theme_css"], "user");

    let (st, _) = send(
        &d,
        Method::PATCH,
        "/api/settings",
        Some(&json!({ "appearance": { "raw_theme_css": null } })),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    let (_, eff) = send(&d, Method::GET, "/api/settings/effective", None).await?;
    assert_eq!(eff["settings"]["appearance"]["raw_theme_css"], false);
    assert_eq!(eff["sources"]["appearance.raw_theme_css"], "app_default");

    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn raw_css_two_key_consent_serving_headers_diagnostics_and_withdrawal() -> TestResult {
    let data = TempDir::new()?;
    let d = boot(data.path()).await?;

    let css_v1 = "[data-part=\"card\"] { letter-spacing: 0.04em; }\n";
    let expected_raw_hash = blake3::hash(css_v1.as_bytes()).to_hex().to_string();
    let expected_notice_hash =
        raw_css_notice_hash(&ThemePackId::new("neon_raw"), "1.0.0", css_v1).0;
    let src_v1 = raw_pack_source("neon_raw", "1.0.0", Some(css_v1));

    // 1. Switch OFF: preview exposes notice.raw_css.css (include_css: true), report.raw_css.used = false,
    //    and compiled.raw_css_path is never set on preview.
    let (st, preview) = send(&d, Method::POST, "/api/themes/preview", Some(&src_v1)).await?;
    assert_eq!(st, StatusCode::OK, "{preview}");
    assert_eq!(preview["notice"]["raw_css"]["css"], css_v1);
    assert_eq!(preview["notice"]["raw_css"]["bytes"], css_v1.len());
    assert_eq!(
        preview["notice"]["raw_css"]["notice_hash"],
        expected_notice_hash
    );
    assert_eq!(preview["report"]["raw_css"]["used"], false);
    assert!(preview["compiled"].get("raw_css_path").is_none());

    // Sending raw CSS consent on install while switch is OFF -> 422 raw_css_off, nothing written.
    let (st, refused) = send(
        &d,
        Method::POST,
        "/api/themes",
        Some(&json!({
            "source": src_v1,
            "confirmed_notice_hash": preview["notice"]["notice_hash"],
            "confirmed_raw_css_notice_hash": expected_notice_hash,
        })),
    )
    .await?;
    assert_eq!(
        (st, refusal_code(&refused)),
        (UNPROCESSABLE, &json!("raw_css_off"))
    );
    assert!(!data.path().join("themes").exists());

    // Install without raw consent while switch is OFF -> 201 Created, unused.
    let (st, installed) = send(
        &d,
        Method::POST,
        "/api/themes",
        Some(&json!({
            "source": src_v1,
            "confirmed_notice_hash": preview["notice"]["notice_hash"],
        })),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED, "{installed}");
    assert_eq!(installed["report"]["raw_css"]["used"], false);
    assert_eq!(installed["raw_css"]["css"], css_v1);
    assert!(
        installed["record"]
            .get("confirmed_raw_css_notice_hash")
            .is_none()
    );

    // List omits raw_css.css; GET /{id} includes it; compiled omits raw_css_path; raw route is 404.
    let (_, list) = send(&d, Method::GET, "/api/themes", None).await?;
    assert_eq!(list["installed"][0]["report"]["raw_css"]["used"], false);
    assert!(list["installed"][0]["raw_css"].get("css").is_none());
    let (_, one) = send(&d, Method::GET, "/api/themes/neon_raw", None).await?;
    assert_eq!(one["raw_css"]["css"], css_v1);
    let (_, compiled_before) = send(&d, Method::GET, "/api/themes/neon_raw/compiled", None).await?;
    assert!(compiled_before.get("raw_css_path").is_none());
    let compiled_hash_before = compiled_before["compiled_hash"].clone();

    let raw_uri = format!("/api/themes/neon_raw/raw/{expected_raw_hash}.css");
    let (st, _, _) = send_raw(&d, Method::GET, &raw_uri, String::new()).await?;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // PUT /raw-css refused with raw_css_off while developer switch is OFF (both use: true and false).
    for body in [
        json!({ "use": true, "confirmed_notice_hash": expected_notice_hash }),
        json!({ "use": false }),
    ] {
        let (st, err) = send(&d, Method::PUT, "/api/themes/neon_raw/raw-css", Some(&body)).await?;
        assert_eq!(
            (st, refusal_code(&err)),
            (UNPROCESSABLE, &json!("raw_css_off"))
        );
    }

    // 2. Turn developer switch ON: pack installed while off STILL stays unused until consented!
    let (st, _) = send(
        &d,
        Method::PATCH,
        "/api/settings",
        Some(&json!({ "appearance": { "raw_theme_css": true, "theme_pack": "neon_raw" } })),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    let (_, one) = send(&d, Method::GET, "/api/themes/neon_raw", None).await?;
    assert_eq!(one["report"]["raw_css"]["used"], false);
    let (_, compiled_unconsented) =
        send(&d, Method::GET, "/api/themes/neon_raw/compiled", None).await?;
    assert!(compiled_unconsented.get("raw_css_path").is_none());
    let (st, _, _) = send_raw(&d, Method::GET, &raw_uri, String::new()).await?;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (_, diag) = send(&d, Method::GET, "/api/diagnostics", None).await?;
    assert_eq!(diag["extensions"]["themes"]["raw_css_enabled"], true);
    assert_eq!(diag["extensions"]["themes"]["packs"][0]["active"], true);
    assert_eq!(
        diag["extensions"]["themes"]["packs"][0]["raw_css_used"],
        false
    );

    // 3. PUT /raw-css validation: unknown pack -> 404, missing/wrong hash -> 409 notice_not_confirmed.
    let (st, err) = send(
        &d,
        Method::PUT,
        "/api/themes/nonexistent/raw-css",
        Some(&json!({ "use": true, "confirmed_notice_hash": expected_notice_hash })),
    )
    .await?;
    assert_eq!(
        (st, refusal_code(&err)),
        (StatusCode::NOT_FOUND, &json!("not_installed"))
    );
    for bad_body in [
        json!({ "use": true }),
        json!({ "use": true, "confirmed_notice_hash": "0".repeat(64) }),
    ] {
        let (st, err) = send(
            &d,
            Method::PUT,
            "/api/themes/neon_raw/raw-css",
            Some(&bad_body),
        )
        .await?;
        assert_eq!(
            (st, refusal_code(&err)),
            (StatusCode::CONFLICT, &json!("notice_not_confirmed"))
        );
    }

    // Confirm consent via PUT /api/themes/{id}/raw-css -> 200 OK, recorded in install.json.
    let (st, consented) = send(
        &d,
        Method::PUT,
        "/api/themes/neon_raw/raw-css",
        Some(&json!({ "use": true, "confirmed_notice_hash": expected_notice_hash })),
    )
    .await?;
    assert_eq!(st, StatusCode::OK, "{consented}");
    assert_eq!(consented["report"]["raw_css"]["used"], true);
    assert_eq!(consented["raw_css"]["css"], css_v1);
    assert_eq!(
        consented["record"]["confirmed_raw_css_notice_hash"],
        expected_notice_hash
    );
    assert_eq!(consented["record"]["origin"], "user");
    let install_json: Value = serde_json::from_str(&fs::read_to_string(
        data.path().join("themes/neon_raw/install.json"),
    )?)?;
    assert_eq!(
        install_json["confirmed_raw_css_notice_hash"],
        expected_notice_hash
    );

    // Compiled names the raw file (without changing compiled_hash), list/get report used: true,
    // diagnostics reports enabled + used, and GET /raw/{hash}.css serves the checked CSS with
    // exact headers while modifying nothing on disk.
    let before_gets = snapshot(data.path());
    let (_, list) = send(&d, Method::GET, "/api/themes", None).await?;
    assert_eq!(list["installed"][0]["report"]["raw_css"]["used"], true);
    assert!(list["installed"][0]["raw_css"].get("css").is_none());

    let (_, compiled_active) = send(&d, Method::GET, "/api/themes/neon_raw/compiled", None).await?;
    assert_eq!(compiled_active["compiled_hash"], compiled_hash_before);
    assert_eq!(compiled_active["raw_css_path"], raw_uri);

    let (st, headers, bytes) = send_raw(&d, Method::GET, &raw_uri, String::new()).await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(bytes, css_v1.as_bytes());
    assert_eq!(
        headers
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
        Some("text/css; charset=utf-8")
    );
    assert_eq!(
        headers
            .get(header::X_CONTENT_TYPE_OPTIONS)
            .and_then(|v| v.to_str().ok()),
        Some("nosniff")
    );
    assert_eq!(
        headers
            .get(header::CACHE_CONTROL)
            .and_then(|v| v.to_str().ok()),
        Some("public, max-age=31536000, immutable")
    );

    // Cross-site/same-site CSS @import without Origin succeeds for valid hash.css, while wrong
    // hash returns 404 and foreign Origin is rejected with 403.
    let subresource_req = Request::builder()
        .method(Method::GET)
        .uri(&raw_uri)
        .header(header::HOST, d.addr().to_string())
        .header("sec-fetch-site", "same-site")
        .body(Body::empty())?;
    assert_eq!(
        d.router().oneshot(subresource_req).await?.status(),
        StatusCode::OK
    );

    let wrong_hash_uri = format!("/api/themes/neon_raw/raw/{}.css", "0".repeat(64));
    let (st, _, _) = send_raw(&d, Method::GET, &wrong_hash_uri, String::new()).await?;
    assert_eq!(st, StatusCode::NOT_FOUND);

    let foreign_req = Request::builder()
        .method(Method::GET)
        .uri(&raw_uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, "https://evil.example")
        .body(Body::empty())?;
    assert_eq!(
        d.router().oneshot(foreign_req).await?.status(),
        StatusCode::FORBIDDEN
    );

    let (_, diag) = send(&d, Method::GET, "/api/diagnostics", None).await?;
    assert_eq!(diag["extensions"]["themes"]["raw_css_enabled"], true);
    assert_eq!(
        diag["extensions"]["themes"]["packs"][0]["raw_css_used"],
        true
    );
    assert_eq!(snapshot(data.path()), before_gets, "GETs must not write");

    // 4. Turning the developer switch OFF drops raw CSS everywhere at once.
    let (st, _) = send(
        &d,
        Method::PATCH,
        "/api/settings",
        Some(&json!({ "appearance": { "raw_theme_css": false } })),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    let (_, one_off) = send(&d, Method::GET, "/api/themes/neon_raw", None).await?;
    assert_eq!(one_off["report"]["raw_css"]["used"], false);
    let (_, compiled_off) = send(&d, Method::GET, "/api/themes/neon_raw/compiled", None).await?;
    assert!(compiled_off.get("raw_css_path").is_none());
    let (st, _, _) = send_raw(&d, Method::GET, &raw_uri, String::new()).await?;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (_, diag_off) = send(&d, Method::GET, "/api/diagnostics", None).await?;
    assert_eq!(diag_off["extensions"]["themes"]["raw_css_enabled"], false);
    assert_eq!(
        diag_off["extensions"]["themes"]["packs"][0]["raw_css_used"],
        false
    );

    // 5. Turning switch back ON and withdrawing consent via PUT /raw-css { use: false }.
    let (st, _) = send(
        &d,
        Method::PATCH,
        "/api/settings",
        Some(&json!({ "appearance": { "raw_theme_css": true } })),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    let (st, withdrawn) = send(
        &d,
        Method::PUT,
        "/api/themes/neon_raw/raw-css",
        Some(&json!({ "use": false })),
    )
    .await?;
    assert_eq!(st, StatusCode::OK, "{withdrawn}");
    assert_eq!(withdrawn["report"]["raw_css"]["used"], false);
    assert!(
        withdrawn["record"]
            .get("confirmed_raw_css_notice_hash")
            .is_none()
    );
    let (_, compiled_withdrawn) =
        send(&d, Method::GET, "/api/themes/neon_raw/compiled", None).await?;
    assert!(compiled_withdrawn.get("raw_css_path").is_none());
    let (st, _, _) = send_raw(&d, Method::GET, &raw_uri, String::new()).await?;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // A pack without raw.css refuses use: true (409) and accepts use: false as a no-op.
    let plain_src = raw_pack_source("plain_pack", "1.0.0", None);
    let (_, plain_prev) = send(&d, Method::POST, "/api/themes/preview", Some(&plain_src)).await?;
    let (st, _) = send(
        &d,
        Method::POST,
        "/api/themes",
        Some(&json!({
            "source": plain_src,
            "confirmed_notice_hash": plain_prev["notice"]["notice_hash"],
        })),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);
    let (st, err) = send(
        &d,
        Method::PUT,
        "/api/themes/plain_pack/raw-css",
        Some(&json!({ "use": true, "confirmed_notice_hash": expected_notice_hash })),
    )
    .await?;
    assert_eq!(
        (st, refusal_code(&err)),
        (StatusCode::CONFLICT, &json!("notice_not_confirmed"))
    );
    let (st, _) = send(
        &d,
        Method::PUT,
        "/api/themes/plain_pack/raw-css",
        Some(&json!({ "use": false })),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);

    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn install_with_consent_version_update_tampering_and_theme_reset() -> TestResult {
    let data = TempDir::new()?;
    let d = boot(data.path()).await?;

    // Turn developer switch ON.
    let (st, _) = send(
        &d,
        Method::PATCH,
        "/api/settings",
        Some(&json!({ "appearance": { "raw_theme_css": true } })),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);

    let css_v1 = "[data-part=\"button\"] { letter-spacing: 0.05em; }\n";
    let src_v1 = raw_pack_source("update_raw", "1.0.0", Some(css_v1));
    let (_, prev_v1) = send(&d, Method::POST, "/api/themes/preview", Some(&src_v1)).await?;
    let raw_hash_v1 = prev_v1["notice"]["raw_css"]["notice_hash"].clone();

    // Wrong raw CSS notice hash at install -> 409 notice_not_confirmed, nothing written.
    let (st, err) = send(
        &d,
        Method::POST,
        "/api/themes",
        Some(&json!({
            "source": src_v1,
            "confirmed_notice_hash": prev_v1["notice"]["notice_hash"],
            "confirmed_raw_css_notice_hash": "0".repeat(64),
        })),
    )
    .await?;
    assert_eq!(
        (st, refusal_code(&err)),
        (StatusCode::CONFLICT, &json!("notice_not_confirmed"))
    );
    assert!(!data.path().join("themes").exists());

    // Install with switch ON and NO raw consent -> 201 Created, unused.
    let (st, inst_no_consent) = send(
        &d,
        Method::POST,
        "/api/themes",
        Some(&json!({
            "source": src_v1,
            "confirmed_notice_hash": prev_v1["notice"]["notice_hash"],
        })),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(inst_no_consent["report"]["raw_css"]["used"], false);

    // Re-installing identical content WITH confirmed_raw_css_notice_hash records consent (200 OK).
    let (st, inst_with_consent) = send(
        &d,
        Method::POST,
        "/api/themes",
        Some(&json!({
            "source": src_v1,
            "confirmed_notice_hash": prev_v1["notice"]["notice_hash"],
            "confirmed_raw_css_notice_hash": raw_hash_v1,
        })),
    )
    .await?;
    assert_eq!(st, StatusCode::OK, "{inst_with_consent}");
    assert_eq!(inst_with_consent["report"]["raw_css"]["used"], true);
    let (_, comp_v1) = send(&d, Method::GET, "/api/themes/update_raw/compiled", None).await?;
    let raw_path_v1 = comp_v1["raw_css_path"]
        .as_str()
        .ok_or("missing v1 raw_css_path")?
        .to_owned();
    let (st, _, body_v1) = send_raw(&d, Method::GET, &raw_path_v1, String::new()).await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(body_v1, css_v1.as_bytes());

    // Version bump 1.1.0 with identical CSS still changes raw_css notice_hash:
    // old v1.0.0 consent hash is refused (409), and updating without consent resets used to false.
    let src_v2 = raw_pack_source("update_raw", "1.1.0", Some(css_v1));
    let (_, prev_v2) = send(&d, Method::POST, "/api/themes/preview", Some(&src_v2)).await?;
    let raw_hash_v2 = prev_v2["notice"]["raw_css"]["notice_hash"].clone();
    assert_ne!(raw_hash_v1, raw_hash_v2);

    let (st, err) = send(
        &d,
        Method::POST,
        "/api/themes",
        Some(&json!({
            "source": src_v2,
            "confirmed_notice_hash": prev_v2["notice"]["notice_hash"],
            "confirmed_raw_css_notice_hash": raw_hash_v1,
            "replace": true,
        })),
    )
    .await?;
    assert_eq!(
        (st, refusal_code(&err)),
        (StatusCode::CONFLICT, &json!("notice_not_confirmed"))
    );

    let (st, inst_v2_unconsented) = send(
        &d,
        Method::POST,
        "/api/themes",
        Some(&json!({
            "source": src_v2,
            "confirmed_notice_hash": prev_v2["notice"]["notice_hash"],
            "replace": true,
        })),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(inst_v2_unconsented["report"]["raw_css"]["used"], false);
    let (st, _, _) = send_raw(&d, Method::GET, &raw_path_v1, String::new()).await?;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // Confirm v1.1.0 consent with new hash -> active again.
    let (st, inst_v2_consented) = send(
        &d,
        Method::PUT,
        "/api/themes/update_raw/raw-css",
        Some(&json!({ "use": true, "confirmed_notice_hash": raw_hash_v2 })),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(inst_v2_consented["report"]["raw_css"]["used"], true);

    // Tampering with raw.css on disk (valid different CSS) invalidates consent immediately -> 404.
    let tampered_css = "[data-part=\"button\"] { letter-spacing: 0.09em; }\n";
    let tampered_hash = blake3::hash(tampered_css.as_bytes()).to_hex().to_string();
    fs::write(data.path().join("themes/update_raw/raw.css"), tampered_css)?;
    let (_, one_tampered) = send(&d, Method::GET, "/api/themes/update_raw", None).await?;
    assert_eq!(one_tampered["report"]["raw_css"]["used"], false);
    let (_, comp_tampered) = send(&d, Method::GET, "/api/themes/update_raw/compiled", None).await?;
    assert!(comp_tampered.get("raw_css_path").is_none());
    let (st, _, _) = send_raw(
        &d,
        Method::GET,
        &format!("/api/themes/update_raw/raw/{tampered_hash}.css"),
        String::new(),
    )
    .await?;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // Tampering with raw.css into hostile CSS (`url(...)`) makes the pack unusable -> 404 on raw
    // route and 422 raw_css_invalid on PUT /raw-css.
    let hostile_css = "body { background: url(https://evil.example/leak.png); }\n";
    let hostile_hash = blake3::hash(hostile_css.as_bytes()).to_hex().to_string();
    fs::write(data.path().join("themes/update_raw/raw.css"), hostile_css)?;
    let (st, _, _) = send_raw(
        &d,
        Method::GET,
        &format!("/api/themes/update_raw/raw/{hostile_hash}.css"),
        String::new(),
    )
    .await?;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, err) = send(
        &d,
        Method::PUT,
        "/api/themes/update_raw/raw-css",
        Some(&json!({ "use": true, "confirmed_notice_hash": raw_hash_v2 })),
    )
    .await?;
    assert_eq!(
        (st, refusal_code(&err)),
        (UNPROCESSABLE, &json!("raw_css_invalid"))
    );

    // Repair by reinstalling v1.1.0 with consent, apply it, then run `theme reset`:
    // theme_pack becomes `base`, raw_theme_css turns off, raw CSS route returns 404, diagnostics
    // reports raw_css_enabled: false and raw_css_used: false.
    let (st, _) = send(
        &d,
        Method::POST,
        "/api/themes",
        Some(&json!({
            "source": src_v2,
            "confirmed_notice_hash": prev_v2["notice"]["notice_hash"],
            "confirmed_raw_css_notice_hash": raw_hash_v2,
            "replace": true,
        })),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);
    let (st, _) = send(
        &d,
        Method::PATCH,
        "/api/settings",
        Some(&json!({ "appearance": { "theme_pack": "update_raw" } })),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    let (st, _, _) = send_raw(&d, Method::GET, &raw_path_v1, String::new()).await?;
    assert_eq!(st, StatusCode::OK);

    flow_daemon::cli::theme_reset(data.path())
        .await
        .map_err(|e| format!("theme_reset failed: {e}"))?;

    let (_, settings_after) = send(&d, Method::GET, "/api/settings", None).await?;
    assert_eq!(settings_after["appearance"]["theme_pack"], "base");
    assert_eq!(settings_after["appearance"]["raw_theme_css"], false);
    let (st, _, _) = send_raw(&d, Method::GET, &raw_path_v1, String::new()).await?;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (_, comp_after) = send(&d, Method::GET, "/api/themes/update_raw/compiled", None).await?;
    assert!(comp_after.get("raw_css_path").is_none());
    let (_, diag_after) = send(&d, Method::GET, "/api/diagnostics", None).await?;
    assert_eq!(diag_after["extensions"]["themes"]["raw_css_enabled"], false);
    assert_eq!(
        diag_after["extensions"]["themes"]["packs"][0]["raw_css_used"],
        false
    );

    d.shutdown().await;
    Ok(())
}
