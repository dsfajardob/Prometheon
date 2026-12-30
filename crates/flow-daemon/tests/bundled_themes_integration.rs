#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! Boot-time installation of bundled theme packs, removal persistence, refused-pack diagnostics,
//! read-only GET guarantees, `scripts/release/bundle-themes.mjs`, and the no-sibling-repo-path
//! rule (EPC-025, PACK-05; D-108).

mod support;

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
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

const BIN: &str = env!("CARGO_BIN_EXE_flow-daemon");
const SENTINEL_FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../tests/fixtures/themes/sentinel"
);
const BUNDLE_SCRIPT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../scripts/release/bundle-themes.mjs"
);
const BUNDLED_LIST_FILE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../definitions/bundled-themes.json"
);

async fn boot(data_dir: &Path, bundled_dir: Option<PathBuf>) -> TestResult<RunningDaemon> {
    let config = DaemonConfig {
        data_dir: data_dir.to_path_buf(),
        port: 0,
        plugin_clone_dir: data_dir.join("clones"),
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    Ok(flow_daemon::start_daemon_without_clis_with_bundled_themes(config, bundled_dir).await?)
}

async fn send(
    d: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Option<Value>,
) -> TestResult<(StatusCode, Value)> {
    let mut req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin());
    if body.is_some() {
        req = req.header(header::CONTENT_TYPE, "application/json");
    }
    let payload = body.map_or_default(|v| v.to_string());
    let resp = d.router().oneshot(req.body(Body::from(payload))?).await?;
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 16 << 20).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

fn copy_dir_all(src: &Path, dst: &Path) -> TestResult {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let target = dst.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir_all(&entry.path(), &target)?;
        } else {
            fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

/// Builds a valid theme folder based on the `sentinel` fixture with `id`.
fn make_valid_folder(root: &Path, id: &str) -> TestResult<PathBuf> {
    let dir = root.join(id);
    copy_dir_all(Path::new(SENTINEL_FIXTURE), &dir)?;
    let manifest_path = dir.join("prometheon-theme.json");
    let mut manifest: Value = serde_json::from_str(&fs::read_to_string(&manifest_path)?)?;
    manifest["id"] = json!(id);
    manifest["name"] = json!(format!("Bundled {id}"));
    fs::write(&manifest_path, serde_json::to_vec_pretty(&manifest)?)?;
    Ok(dir)
}

/// Packs `folder` into `<out_dir>/<out_name>.prometheon-theme-pack.json` using the CLI.
fn pack_folder(folder: &Path, out_file: &Path) -> TestResult {
    let out = Command::new(BIN)
        .args([
            "theme",
            "pack",
            &folder.to_string_lossy(),
            "-o",
            &out_file.to_string_lossy(),
        ])
        .stdin(Stdio::null())
        .output()?;
    assert!(
        out.status.success(),
        "theme pack failed\nstdout:{}\nstderr:{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(())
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
async fn bundled_packs_install_once_respect_removal_and_never_install_on_get() -> TestResult {
    let tmp = TempDir::new()?;
    let src_root = tmp.path().join("src");
    let bundled_dir = tmp.path().join("bundled");
    let data_dir = tmp.path().join("data");
    fs::create_dir_all(&bundled_dir)?;

    // Single-file pack for `kiln`, folder pack for `ink`, and an unlisted pack that must be ignored.
    let kiln_src = make_valid_folder(&src_root, "kiln")?;
    pack_folder(
        &kiln_src,
        &bundled_dir.join("kiln.prometheon-theme-pack.json"),
    )?;
    let _ink_dir = make_valid_folder(&bundled_dir, "ink")?;
    let unlisted_src = make_valid_folder(&src_root, "not-listed")?;
    pack_folder(
        &unlisted_src,
        &bundled_dir.join("not-listed.prometheon-theme-pack.json"),
    )?;

    // First boot installs `kiln` and `ink` with `origin: bundled`, ignores `not-listed`.
    let d1 = boot(&data_dir, Some(bundled_dir.clone())).await?;
    let (status, list) = send(&d1, Method::GET, "/api/themes", None).await?;
    assert_eq!(status, StatusCode::OK, "{list}");
    let installed = list["installed"]
        .as_array()
        .ok_or("missing installed array")?;
    let ids: Vec<&str> = installed
        .iter()
        .filter_map(|p| p["manifest"]["id"].as_str())
        .collect();
    assert_eq!(ids, vec!["ink", "kiln"]);
    let kiln_entry = installed
        .iter()
        .find(|p| p["manifest"]["id"] == "kiln")
        .ok_or("missing kiln")?;
    assert_eq!(kiln_entry["record"]["origin"], json!("bundled"));
    assert!(kiln_entry["record"]["confirmed_raw_css_notice_hash"].is_null());
    let kiln_installed_at = kiln_entry["record"]["installed_at_utc_ms"]
        .as_i64()
        .ok_or("missing installed_at_utc_ms")?;

    // Diagnostics marks configured default `kiln` as active and reports no refused bundled packs.
    let (ds, diag) = send(&d1, Method::GET, "/api/diagnostics", None).await?;
    assert_eq!(ds, StatusCode::OK, "{diag}");
    let themes_diag = &diag["extensions"]["themes"];
    assert!(
        themes_diag["refused_bundled"].is_null()
            || themes_diag["refused_bundled"]
                .as_array()
                .is_some_and(Vec::is_empty),
        "{themes_diag}"
    );
    let active_ids: Vec<&str> = themes_diag["packs"]
        .as_array()
        .ok_or("missing diagnostics packs")?
        .iter()
        .filter(|p| p["active"] == json!(true))
        .filter_map(|p| p["id"].as_str())
        .collect();
    assert_eq!(active_ids, vec!["kiln"]);
    d1.shutdown().await;

    // Second boot leaves already-installed `kiln` untouched.
    let d2 = boot(&data_dir, Some(bundled_dir.clone())).await?;
    let (status, kiln_after) = send(&d2, Method::GET, "/api/themes/kiln", None).await?;
    assert_eq!(status, StatusCode::OK, "{kiln_after}");
    assert_eq!(
        kiln_after["record"]["installed_at_utc_ms"].as_i64(),
        Some(kiln_installed_at)
    );

    // User removes `kiln`.
    let (del_status, _) = send(&d2, Method::DELETE, "/api/themes/kiln", None).await?;
    assert_eq!(del_status, StatusCode::NO_CONTENT);
    d2.shutdown().await;

    // Third boot must NOT reinstall `kiln`, and GET routes must write nothing under themes/.
    let d3 = boot(&data_dir, Some(bundled_dir.clone())).await?;
    let before_gets = snapshot(&data_dir.join("themes"));
    let (s1, list3) = send(&d3, Method::GET, "/api/themes", None).await?;
    let (s2, diag3) = send(&d3, Method::GET, "/api/diagnostics", None).await?;
    let (s3, _settings3) = send(&d3, Method::GET, "/api/settings", None).await?;
    assert_eq!(
        (s1, s2, s3),
        (StatusCode::OK, StatusCode::OK, StatusCode::OK)
    );
    let after_gets = snapshot(&data_dir.join("themes"));
    assert_eq!(
        before_gets, after_gets,
        "GET routes must never write themes/"
    );

    let ids3: Vec<&str> = list3["installed"]
        .as_array()
        .ok_or("missing installed array")?
        .iter()
        .filter_map(|p| p["manifest"]["id"].as_str())
        .collect();
    assert_eq!(ids3, vec!["ink"]);
    // With default `kiln` removed, no installed pack is active (app runs on `base`).
    let active3: Vec<&str> = diag3["extensions"]["themes"]["packs"]
        .as_array()
        .ok_or("missing diagnostics packs")?
        .iter()
        .filter(|p| p["active"] == json!(true))
        .filter_map(|p| p["id"].as_str())
        .collect();
    assert!(
        active3.is_empty(),
        "expected base fallback, got {active3:?}"
    );
    d3.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn refused_bundled_packs_are_reported_in_diagnostics_and_boot_falls_back_to_base()
-> TestResult {
    let tmp = TempDir::new()?;
    let bundled_dir = tmp.path().join("bundled");
    let data_dir = tmp.path().join("data");
    fs::create_dir_all(&bundled_dir)?;

    // 1. `kiln`: low-contrast pack (must be refused by normal checks).
    let kiln_dir = make_valid_folder(&bundled_dir, "kiln")?;
    let kiln_theme_path = kiln_dir.join("theme.json");
    let mut kiln_theme: Value = serde_json::from_str(&fs::read_to_string(&kiln_theme_path)?)?;
    kiln_theme["tokens"]["dark"]["color"]["foreground"] = json!("oklch(0.18 0.01 274)");
    kiln_theme["tokens"]["dark"]["color"]["background"] = json!("oklch(0.16 0.01 274)");
    fs::write(&kiln_theme_path, serde_json::to_vec_pretty(&kiln_theme)?)?;

    // 2. `ink`: manifest id does not match bundled entry id.
    let src_root = tmp.path().join("src");
    let wrong_id_src = make_valid_folder(&src_root, "wrong-id")?;
    pack_folder(
        &wrong_id_src,
        &bundled_dir.join("ink.prometheon-theme-pack.json"),
    )?;

    // 3. `bitfire`: symlink must be refused without leaking the host target path.
    #[cfg(unix)]
    {
        let target_pack = tmp
            .path()
            .join("secret-host-path.prometheon-theme-pack.json");
        let bitfire_src = make_valid_folder(&src_root, "bitfire")?;
        pack_folder(&bitfire_src, &target_pack)?;
        std::os::unix::fs::symlink(
            &target_pack,
            bundled_dir.join("bitfire.prometheon-theme-pack.json"),
        )?;
    }

    let d = boot(&data_dir, Some(bundled_dir)).await?;
    let (ls, list) = send(&d, Method::GET, "/api/themes", None).await?;
    assert_eq!(ls, StatusCode::OK, "{list}");
    assert_eq!(list["installed"], json!([]));

    let (ds, diag) = send(&d, Method::GET, "/api/diagnostics", None).await?;
    assert_eq!(ds, StatusCode::OK, "{diag}");
    let refused = diag["extensions"]["themes"]["refused_bundled"]
        .as_array()
        .ok_or("expected refused_bundled entries")?;
    let refused_map: BTreeMap<&str, &str> = refused
        .iter()
        .filter_map(|e| Some((e["id"].as_str()?, e["refusal"]["code"].as_str()?)))
        .collect();
    assert_eq!(refused_map.get("kiln").copied(), Some("low_contrast"));
    assert_eq!(refused_map.get("ink").copied(), Some("invalid_manifest"));
    #[cfg(unix)]
    assert_eq!(refused_map.get("bitfire").copied(), Some("unreadable"));

    // No host filesystem path leaks into diagnostics.
    let diag_text = diag["extensions"]["themes"]["refused_bundled"].to_string();
    assert!(
        !diag_text.contains(&tmp.path().to_string_lossy().into_owned()),
        "diagnostics leaked temp path: {diag_text}"
    );
    assert!(!diag_text.contains("secret-host-path"), "{diag_text}");

    // `kiln` was refused, so effective active pack falls back to `base` (no installed pack active).
    assert_eq!(diag["extensions"]["themes"]["packs"], json!([]));
    d.shutdown().await;
    Ok(())
}

#[test]
fn release_bundle_script_validates_ids_duplicates_symlinks_and_copies() -> TestResult {
    let tmp = TempDir::new()?;
    let src_root = tmp.path().join("src");
    let packs_dir = tmp.path().join("packs");
    let out_dir = tmp.path().join("out");
    fs::create_dir_all(&packs_dir)?;

    let kiln_pack = packs_dir.join("kiln.prometheon-theme-pack.json");
    let bored_pack = packs_dir.join("bored.prometheon-theme-pack.json");
    let ink_pack = packs_dir.join("ink.prometheon-theme-pack.json");
    let faceplate_pack = packs_dir.join("faceplate.prometheon-theme-pack.json");
    let unlisted_pack = packs_dir.join("galley.prometheon-theme-pack.json");
    pack_folder(&make_valid_folder(&src_root, "kiln")?, &kiln_pack)?;
    pack_folder(&make_valid_folder(&src_root, "bored")?, &bored_pack)?;
    pack_folder(&make_valid_folder(&src_root, "ink")?, &ink_pack)?;
    pack_folder(&make_valid_folder(&src_root, "faceplate")?, &faceplate_pack)?;
    pack_folder(&make_valid_folder(&src_root, "galley")?, &unlisted_pack)?;

    let run_script = |args: &[&str]| -> TestResult<(Option<i32>, String, String)> {
        let out = Command::new("node")
            .arg(BUNDLE_SCRIPT)
            .args(args)
            .stdin(Stdio::null())
            .output()?;
        Ok((
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        ))
    };

    // No args -> exit 2.
    let (code, _, _) = run_script(&[])?;
    assert_eq!(code, Some(2));

    // Unlisted id -> exit 1, nothing written.
    let (code, _, stderr) = run_script(&[
        "--list",
        BUNDLED_LIST_FILE,
        "--out",
        &out_dir.to_string_lossy(),
        &kiln_pack.to_string_lossy(),
        &unlisted_pack.to_string_lossy(),
    ])?;
    assert_eq!(code, Some(1), "{stderr}");
    assert!(stderr.contains("not listed"), "{stderr}");
    assert!(!out_dir.exists(), "must not write output on refusal");

    // Duplicate id -> exit 1, nothing written.
    let (code, _, stderr) = run_script(&[
        "--list",
        BUNDLED_LIST_FILE,
        "--out",
        &out_dir.to_string_lossy(),
        &kiln_pack.to_string_lossy(),
        &kiln_pack.to_string_lossy(),
    ])?;
    assert_eq!(code, Some(1), "{stderr}");
    assert!(stderr.contains("duplicate"), "{stderr}");
    assert!(!out_dir.exists());

    // Symlink -> exit 1.
    #[cfg(unix)]
    {
        let link_pack = packs_dir.join("kiln-link.prometheon-theme-pack.json");
        std::os::unix::fs::symlink(&kiln_pack, &link_pack)?;
        let (code, _, stderr) = run_script(&[
            "--list",
            BUNDLED_LIST_FILE,
            "--out",
            &out_dir.to_string_lossy(),
            &link_pack.to_string_lossy(),
        ])?;
        assert_eq!(code, Some(1), "{stderr}");
        assert!(stderr.contains("symlink"), "{stderr}");
        assert!(!out_dir.exists());
    }

    // Valid listed packs -> exit 0, files copied as <id>.prometheon-theme-pack.json.
    let (code, stdout, stderr) = run_script(&[
        "--list",
        BUNDLED_LIST_FILE,
        "--out",
        &out_dir.to_string_lossy(),
        &kiln_pack.to_string_lossy(),
        &bored_pack.to_string_lossy(),
        &ink_pack.to_string_lossy(),
        &faceplate_pack.to_string_lossy(),
    ])?;
    assert_eq!(code, Some(0), "stdout:{stdout}\nstderr:{stderr}");
    assert_eq!(
        fs::read(out_dir.join("kiln.prometheon-theme-pack.json"))?,
        fs::read(&kiln_pack)?
    );
    assert_eq!(
        fs::read(out_dir.join("bored.prometheon-theme-pack.json"))?,
        fs::read(&bored_pack)?
    );
    assert_eq!(
        fs::read(out_dir.join("ink.prometheon-theme-pack.json"))?,
        fs::read(&ink_pack)?
    );
    assert_eq!(
        fs::read(out_dir.join("faceplate.prometheon-theme-pack.json"))?,
        fs::read(&faceplate_pack)?
    );
    Ok(())
}

#[test]
fn crates_and_release_scripts_never_name_sibling_themes_repo() -> TestResult {
    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let forbidden = ["..", "themes"].join("/");
    let mut hits = Vec::new();
    for rel in ["crates", "scripts/release"] {
        let mut stack = vec![repo_root.join(rel)];
        while let Some(dir) = stack.pop() {
            if !dir.exists() {
                continue;
            }
            for entry in fs::read_dir(&dir)? {
                let entry = entry?;
                let path = entry.path();
                if entry.file_type()?.is_dir() {
                    stack.push(path);
                } else if let Ok(text) = fs::read_to_string(&path)
                    && text.contains(&forbidden)
                {
                    hits.push(path);
                }
            }
        }
    }
    assert!(hits.is_empty(), "found sibling themes path in: {hits:?}");
    Ok(())
}

#[tokio::test]
async fn updated_bundled_packs_refresh_while_user_packs_stay_untouched() -> TestResult {
    let tmp = TempDir::new()?;
    let src_root = tmp.path().join("src");
    let bundled_dir = tmp.path().join("bundled");
    let data_dir = tmp.path().join("data");
    fs::create_dir_all(&bundled_dir)?;

    let kiln_src = make_valid_folder(&src_root, "kiln")?;
    let kiln_pack = bundled_dir.join("kiln.prometheon-theme-pack.json");
    pack_folder(&kiln_src, &kiln_pack)?;

    // Boot 1 installs bundled `kiln`; user installs a custom `ink` pack via POST /api/themes.
    let d1 = boot(&data_dir, Some(bundled_dir.clone())).await?;
    let (st, kiln_v1) = send(&d1, Method::GET, "/api/themes/kiln", None).await?;
    assert_eq!(st, StatusCode::OK, "{kiln_v1}");
    assert_eq!(kiln_v1["manifest"]["name"], json!("Bundled kiln"));
    assert_eq!(kiln_v1["record"]["origin"], json!("bundled"));
    let kiln_v1_hash = kiln_v1["record"]["content_hash"]
        .as_str()
        .ok_or("missing kiln v1 content_hash")?
        .to_owned();

    let user_ink_dir = make_valid_folder(&src_root, "ink")?;
    let user_ink_manifest_path = user_ink_dir.join("prometheon-theme.json");
    let mut user_ink_manifest: Value =
        serde_json::from_str(&fs::read_to_string(&user_ink_manifest_path)?)?;
    user_ink_manifest["name"] = json!("User Custom Ink");
    fs::write(
        &user_ink_manifest_path,
        serde_json::to_vec_pretty(&user_ink_manifest)?,
    )?;
    let user_source = json!({ "kind": "folder", "path": user_ink_dir });
    let (pst, preview) = send(
        &d1,
        Method::POST,
        "/api/themes/preview",
        Some(user_source.clone()),
    )
    .await?;
    assert_eq!(pst, StatusCode::OK, "{preview}");
    let install_req = json!({
        "source": user_source,
        "confirmed_notice_hash": preview["notice"]["notice_hash"],
        "replace": false,
        "dev": false,
    });
    let (ist, installed_ink) = send(&d1, Method::POST, "/api/themes", Some(install_req)).await?;
    assert_eq!(ist, StatusCode::CREATED, "{installed_ink}");
    let user_ink_hash = installed_ink["record"]["content_hash"]
        .as_str()
        .ok_or("missing user ink content_hash")?
        .to_owned();
    assert_eq!(installed_ink["record"]["origin"], json!("user"));
    d1.shutdown().await;

    // Update bundled `kiln` pack content AND add a different bundled `ink` pack.
    let kiln_manifest_path = kiln_src.join("prometheon-theme.json");
    let mut kiln_manifest: Value = serde_json::from_str(&fs::read_to_string(&kiln_manifest_path)?)?;
    kiln_manifest["name"] = json!("Bundled kiln v2");
    fs::write(
        &kiln_manifest_path,
        serde_json::to_vec_pretty(&kiln_manifest)?,
    )?;
    pack_folder(&kiln_src, &kiln_pack)?;

    let bundled_ink_src = make_valid_folder(&tmp.path().join("src-bundled-ink"), "ink")?;
    pack_folder(
        &bundled_ink_src,
        &bundled_dir.join("ink.prometheon-theme-pack.json"),
    )?;

    // Boot 2 refreshes `kiln` (bundled + hash changed) and leaves user-installed `ink` untouched.
    let d2 = boot(&data_dir, Some(bundled_dir.clone())).await?;
    let (st, kiln_v2) = send(&d2, Method::GET, "/api/themes/kiln", None).await?;
    assert_eq!(st, StatusCode::OK, "{kiln_v2}");
    assert_eq!(kiln_v2["manifest"]["name"], json!("Bundled kiln v2"));
    assert_eq!(kiln_v2["record"]["origin"], json!("bundled"));
    let kiln_v2_hash = kiln_v2["record"]["content_hash"]
        .as_str()
        .ok_or("missing kiln v2 content_hash")?
        .to_owned();
    assert_ne!(
        kiln_v2_hash, kiln_v1_hash,
        "refreshed bundled pack should have updated content_hash"
    );

    let (st, ink_after) = send(&d2, Method::GET, "/api/themes/ink", None).await?;
    assert_eq!(st, StatusCode::OK, "{ink_after}");
    assert_eq!(ink_after["manifest"]["name"], json!("User Custom Ink"));
    assert_eq!(ink_after["record"]["origin"], json!("user"));
    assert_eq!(
        ink_after["record"]["content_hash"].as_str(),
        Some(user_ink_hash.as_str()),
        "user-installed theme pack must never be overwritten by a bundled pack"
    );
    d2.shutdown().await;

    // Boot 3 with a broken updated bundled `kiln` folder keeps v2 intact and records refusal.
    fs::remove_file(&kiln_pack)?;
    let broken_kiln_dir = make_valid_folder(&bundled_dir, "kiln")?;
    let kiln_theme_path = broken_kiln_dir.join("theme.json");
    let mut kiln_theme: Value = serde_json::from_str(&fs::read_to_string(&kiln_theme_path)?)?;
    kiln_theme["tokens"]["dark"]["color"]["foreground"] = json!("oklch(0.18 0.01 274)");
    kiln_theme["tokens"]["dark"]["color"]["background"] = json!("oklch(0.16 0.01 274)");
    fs::write(&kiln_theme_path, serde_json::to_vec_pretty(&kiln_theme)?)?;

    let d3 = boot(&data_dir, Some(bundled_dir)).await?;
    let (st, kiln_v3) = send(&d3, Method::GET, "/api/themes/kiln", None).await?;
    assert_eq!(st, StatusCode::OK, "{kiln_v3}");
    assert_eq!(kiln_v3["manifest"]["name"], json!("Bundled kiln v2"));
    assert_eq!(
        kiln_v3["record"]["content_hash"].as_str(),
        Some(kiln_v2_hash.as_str())
    );
    let (ds, diag) = send(&d3, Method::GET, "/api/diagnostics", None).await?;
    assert_eq!(ds, StatusCode::OK, "{diag}");
    let refused = diag["extensions"]["themes"]["refused_bundled"]
        .as_array()
        .ok_or("expected refused_bundled after broken refresh")?;
    assert!(
        refused
            .iter()
            .any(|e| e["id"] == "kiln" && e["refusal"]["code"] == "low_contrast"),
        "{refused:?}"
    );
    d3.shutdown().await;
    Ok(())
}
