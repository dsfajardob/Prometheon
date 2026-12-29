#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! `flow-daemon theme check`, `pack` and `reset`, `definitions/bundled-themes.json`, effective
//! `appearance.theme_pack` / `appearance.effects`, and `GET /api/diagnostics` / `doctor --json`
//! `extensions.themes` (EPC-025, PACK-02; `docs/plan/LINE-C-THEMES.md` §6.5, §6.7, §6.9).
//! No real CLI is probed or started.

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
const EXTREME_FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../tests/fixtures/themes/extreme"
);
const CONTRACT_FILE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../definitions/theme-contract.json"
);
const BUNDLED_THEMES_FILE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../definitions/bundled-themes.json"
);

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

async fn preview_and_install(d: &RunningDaemon, folder: &Path) -> TestResult<Value> {
    let source = json!({ "kind": "folder", "path": folder });
    let (ps, preview) = send(d, Method::POST, "/api/themes/preview", Some(source.clone())).await?;
    assert_eq!(ps, StatusCode::OK, "{preview}");
    let req = json!({
        "source": source,
        "confirmed_notice_hash": preview["notice"]["notice_hash"],
        "replace": preview["replaces_version"].is_string(),
    });
    let (is, installed) = send(d, Method::POST, "/api/themes", Some(req)).await?;
    assert!(is.is_success(), "{is}: {installed}");
    Ok(installed)
}

fn minimal_pack(dir: &Path, id: &str, theme: Value, extra_manifest: Option<Value>) -> TestResult {
    fs::create_dir_all(dir)?;
    let mut manifest = json!({
        "schema_version": 1,
        "id": id,
        "name": format!("Theme {id}"),
        "version": "1.0.0",
        "author": "Test Author",
        "core": { "min": "0.1.0" },
        "contract": 1,
        "modes": ["dark"],
        "theme": "theme.json",
        "touches": ["tokens"]
    });
    if let (Some(obj), Some(extra)) = (manifest.as_object_mut(), extra_manifest)
        && let Some(extra_obj) = extra.as_object()
    {
        for (k, v) in extra_obj {
            obj.insert(k.clone(), v.clone());
        }
    }
    fs::write(
        dir.join("prometheon-theme.json"),
        serde_json::to_vec_pretty(&manifest)?,
    )?;
    fs::write(dir.join("theme.json"), serde_json::to_vec_pretty(&theme)?)?;
    Ok(())
}

async fn run_cli_async(
    args: &[&str],
    data_dir: &Path,
) -> TestResult<(Option<i32>, String, String)> {
    let out = tokio::process::Command::new(BIN)
        .args(args)
        .env("FLOW_DATA_DIR", data_dir)
        .stdin(Stdio::null())
        .output()
        .await?;
    Ok((
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    ))
}

fn run_cli(args: &[&str], data_dir: &Path) -> TestResult<(Option<i32>, String, String)> {
    let out = Command::new(BIN)
        .args(args)
        .env("FLOW_DATA_DIR", data_dir)
        .stdin(Stdio::null())
        .output()?;
    Ok((
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    ))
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

#[test]
fn bundled_themes_definition_names_five_themes_with_kiln_default() -> TestResult {
    let doc: Value = serde_json::from_str(&fs::read_to_string(BUNDLED_THEMES_FILE)?)?;
    assert_eq!(
        doc["bundled"],
        json!(["kiln", "bored", "ink", "faceplate", "bitfire"])
    );
    assert_eq!(doc["default"], json!("kiln"));
    Ok(())
}

#[test]
fn theme_check_lists_failing_advisory_pairs_beneath_header() -> TestResult {
    let tmp = TempDir::new()?;
    let untouched_data = tmp.path().join("must-not-exist");
    let pack_dir = tmp.path().join("advisory-pack");
    minimal_pack(
        &pack_dir,
        "advisory-pack",
        json!({
            "tokens": {
                "dark": {
                    "color": {
                        "term-background": "oklch(0.18 0.01 260)",
                        "term-ansi-4": "oklch(0.24 0.03 260)"
                    }
                }
            }
        }),
        None,
    )?;
    let arg = pack_dir.to_string_lossy().into_owned();
    let (code, stdout, stderr) = run_cli(&["theme", "check", &arg], &untouched_data)?;
    assert_eq!(code, Some(0), "stdout:{stdout}\nstderr:{stderr}");
    assert!(
        stdout.contains("Advisories (non-blocking):"),
        "expected advisory header in:\n{stdout}"
    );
    assert!(
        stdout.contains("  - dark term-ansi-4 on term-background = ") && stdout.contains(":1 < "),
        "expected detailed advisory pair line in:\n{stdout}"
    );
    Ok(())
}

#[test]
fn theme_check_flags_exit_codes_and_never_touches_data_dir() -> TestResult {
    let tmp = TempDir::new()?;
    let untouched_data = tmp.path().join("must-not-exist");

    // 1. Clean `sentinel` fixture passes with --strict (exit 0); `extreme` passes normal check
    // (exit 0) and fails --strict (exit 1) because its guarded-surface slots are reported ignored.
    let (code, stdout, stderr) = run_cli(
        &["theme", "check", SENTINEL_FIXTURE, "--strict"],
        &untouched_data,
    )?;
    assert_eq!(code, Some(0), "sentinel\nstdout:{stdout}\nstderr:{stderr}");
    assert!(stdout.contains("Compatible with this core"), "{stdout}");

    let (code, stdout, stderr) = run_cli(&["theme", "check", EXTREME_FIXTURE], &untouched_data)?;
    assert_eq!(code, Some(0), "extreme\nstdout:{stdout}\nstderr:{stderr}");
    assert!(stdout.contains("Ignored ("), "{stdout}");
    let (code, _, stderr) = run_cli(
        &["theme", "check", EXTREME_FIXTURE, "--strict"],
        &untouched_data,
    )?;
    assert_eq!(code, Some(1), "extreme --strict\nstderr:{stderr}");
    assert!(stderr.contains("Refused (--strict)"), "{stderr}");

    // 2. --contract notes that value-type bounds come from this core's compiled engine.
    let (code, stdout, stderr) = run_cli(
        &[
            "theme",
            "check",
            SENTINEL_FIXTURE,
            "--contract",
            CONTRACT_FILE,
        ],
        &untouched_data,
    )?;
    assert_eq!(code, Some(0), "stdout:{stdout}\nstderr:{stderr}");
    assert!(
        stdout.contains("value-type bounds and parsers come from this core's compiled engine"),
        "{stdout}"
    );

    // 3. --emit writes theme.css and runtime.json.
    let emit_dir = tmp.path().join("emitted");
    let emit_arg = emit_dir.to_string_lossy().into_owned();
    let (code, stdout, stderr) = run_cli(
        &["theme", "check", SENTINEL_FIXTURE, "--emit", &emit_arg],
        &untouched_data,
    )?;
    assert_eq!(code, Some(0), "stdout:{stdout}\nstderr:{stderr}");
    assert!(emit_dir.join("theme.css").is_file());
    let runtime: Value = serde_json::from_str(&fs::read_to_string(emit_dir.join("runtime.json"))?)?;
    assert!(runtime.is_object(), "{runtime}");

    // 4. Unknown entry passes normal check (exit 0), fails --strict (exit 1) and emits nothing.
    let unknown_dir = tmp.path().join("with-unknown");
    minimal_pack(
        &unknown_dir,
        "unknown-test",
        json!({
            "tokens": { "shared": { "radius": { "md": 4 } }, "future_mode": {} }
        }),
        None,
    )?;
    let unknown_arg = unknown_dir.to_string_lossy().into_owned();
    let (code, stdout, stderr) = run_cli(&["theme", "check", &unknown_arg], &untouched_data)?;
    assert_eq!(code, Some(0), "stdout:{stdout}\nstderr:{stderr}");
    assert!(stdout.contains("Unknown (1):"), "{stdout}");

    let strict_emit = tmp.path().join("strict-must-not-emit");
    let strict_emit_arg = strict_emit.to_string_lossy().into_owned();
    let (code, _, stderr) = run_cli(
        &[
            "theme",
            "check",
            &unknown_arg,
            "--strict",
            "--emit",
            &strict_emit_arg,
        ],
        &untouched_data,
    )?;
    assert_eq!(code, Some(1), "stderr:{stderr}");
    assert!(stderr.contains("Refused (--strict)"), "{stderr}");
    assert!(!strict_emit.exists(), "--strict failure must not emit");

    // 5. Refused pack (touches mismatch & bad raw CSS) exits 1 with refusal code.
    let bad_dir = tmp.path().join("bad-touches");
    minimal_pack(
        &bad_dir,
        "bad-touches",
        json!({ "tokens": { "shared": { "radius": { "md": 4 } } } }),
        Some(json!({ "touches": ["tokens", "fonts"] })),
    )?;
    let bad_arg = bad_dir.to_string_lossy().into_owned();
    let (code, _, stderr) = run_cli(&["theme", "check", &bad_arg], &untouched_data)?;
    assert_eq!(code, Some(1), "stderr:{stderr}");
    assert!(stderr.contains("touches_mismatch"), "{stderr}");

    let bad_css_dir = tmp.path().join("bad-css");
    minimal_pack(
        &bad_css_dir,
        "bad-css",
        json!({ "tokens": { "shared": { "radius": { "md": 4 } } } }),
        Some(json!({ "touches": ["tokens", "raw_css"], "raw_css": "raw.css" })),
    )?;
    fs::write(
        bad_css_dir.join("raw.css"),
        "@import url(\"https://evil.example/a.css\");\n",
    )?;
    let bad_css_arg = bad_css_dir.to_string_lossy().into_owned();
    let (code, _, stderr) = run_cli(&["theme", "check", &bad_css_arg], &untouched_data)?;
    assert_eq!(code, Some(1), "stderr:{stderr}");
    assert!(stderr.contains("raw_css_invalid"), "{stderr}");

    // 6. Bad usage (missing pack, missing --contract, --emit pointing to a file) exits 2.
    let missing = tmp.path().join("nope").to_string_lossy().into_owned();
    assert_eq!(
        run_cli(&["theme", "check", &missing], &untouched_data)?.0,
        Some(2)
    );
    assert_eq!(
        run_cli(
            &["theme", "check", SENTINEL_FIXTURE, "--contract", &missing],
            &untouched_data
        )?
        .0,
        Some(2)
    );
    let regular_file = tmp.path().join("not-a-dir");
    fs::write(&regular_file, "x")?;
    let file_arg = regular_file.to_string_lossy().into_owned();
    assert_eq!(
        run_cli(
            &["theme", "check", SENTINEL_FIXTURE, "--emit", &file_arg],
            &untouched_data
        )?
        .0,
        Some(2)
    );

    assert!(
        !untouched_data.exists(),
        "theme check must never create or touch FLOW_DATA_DIR"
    );
    Ok(())
}

#[tokio::test]
async fn theme_pack_writes_installable_single_file_pack_and_refuses_bad_packs() -> TestResult {
    let tmp = TempDir::new()?;
    let untouched_data = tmp.path().join("no-data");
    let out_file = tmp.path().join("sentinel.prometheon-theme-pack.json");
    let out_arg = out_file.to_string_lossy().into_owned();

    let (code, stdout, stderr) = run_cli(
        &["theme", "pack", SENTINEL_FIXTURE, "-o", &out_arg],
        &untouched_data,
    )?;
    assert_eq!(code, Some(0), "stdout:{stdout}\nstderr:{stderr}");
    assert!(out_file.is_file());
    assert!(
        !untouched_data.exists(),
        "theme pack never touches FLOW_DATA_DIR"
    );

    // The packaged file passes `theme check --strict`.
    let (code, stdout, stderr) =
        run_cli(&["theme", "check", &out_arg, "--strict"], &untouched_data)?;
    assert_eq!(code, Some(0), "stdout:{stdout}\nstderr:{stderr}");

    // And installs cleanly via POST /api/themes/preview + POST /api/themes (`kind: "file"`).
    let data = tmp.path().join("daemon-data");
    let d = boot(&data).await?;
    let source = json!({ "kind": "file", "path": out_file });
    let (ps, preview) = send(
        &d,
        Method::POST,
        "/api/themes/preview",
        Some(source.clone()),
    )
    .await?;
    assert_eq!(ps, StatusCode::OK, "{preview}");
    let (is, installed) = send(
        &d,
        Method::POST,
        "/api/themes",
        Some(json!({
            "source": source,
            "confirmed_notice_hash": preview["notice"]["notice_hash"],
        })),
    )
    .await?;
    assert_eq!(is, StatusCode::CREATED, "{installed}");
    assert_eq!(installed["manifest"]["id"], "sentinel");

    // Refused pack cannot be packaged (exit 1); missing folder exits 2.
    let bad_dir = tmp.path().join("bad");
    minimal_pack(
        &bad_dir,
        "base",
        json!({ "tokens": { "shared": { "radius": { "md": 4 } } } }),
        None,
    )?;
    let bad_arg = bad_dir.to_string_lossy().into_owned();
    assert_eq!(
        run_cli(
            &["theme", "pack", &bad_arg, "-o", &out_arg],
            &untouched_data
        )?
        .0,
        Some(1)
    );
    let missing = tmp
        .path()
        .join("missing-folder")
        .to_string_lossy()
        .into_owned();
    assert_eq!(
        run_cli(
            &["theme", "pack", &missing, "-o", &out_arg],
            &untouched_data
        )?
        .0,
        Some(2)
    );

    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn theme_reset_works_offline_and_against_live_daemon_preserving_other_settings() -> TestResult
{
    let tmp = TempDir::new()?;
    let data = tmp.path().join("data");
    fs::create_dir_all(&data)?;
    let settings_path = data.join("settings.json");

    // 1. Offline reset preserves sibling appearance keys, top-level settings and unknown keys.
    fs::write(
        &settings_path,
        serde_json::to_string_pretty(&json!({
            "schema_version": 1,
            "start_page": "flows",
            "future_unknown": { "keep": true },
            "appearance": {
                "theme": "dark",
                "density": "compact",
                "effects": "reduced",
                "theme_pack": "kiln",
                "raw_theme_css": true
            }
        }))?,
    )?;
    let (code, stdout, stderr) = run_cli(&["theme", "reset"], &data)?;
    assert_eq!(code, Some(0), "stdout:{stdout}\nstderr:{stderr}");
    let after: Value = serde_json::from_str(&fs::read_to_string(&settings_path)?)?;
    assert_eq!(after["start_page"], "flows");
    assert_eq!(after["future_unknown"], json!({ "keep": true }));
    assert_eq!(after["appearance"]["theme"], "dark");
    assert_eq!(after["appearance"]["density"], "compact");
    assert_eq!(after["appearance"]["effects"], "reduced");
    assert_eq!(after["appearance"]["theme_pack"], "base");
    assert_eq!(after["appearance"]["raw_theme_css"], false);

    // 2. Offline reset on a fresh data_dir with no settings.json creates one with base + raw off.
    let fresh = tmp.path().join("fresh-data");
    let (code, stdout, stderr) = run_cli(&["theme", "reset"], &fresh)?;
    assert_eq!(code, Some(0), "stdout:{stdout}\nstderr:{stderr}");
    let created: Value = serde_json::from_str(&fs::read_to_string(fresh.join("settings.json"))?)?;
    assert_eq!(created["appearance"]["theme_pack"], "base");
    assert_eq!(created["appearance"]["raw_theme_css"], false);

    // 3. Offline reset refuses a newer schema_version without overwriting it.
    let newer = tmp.path().join("newer-data");
    fs::create_dir_all(&newer)?;
    let newer_json = json!({ "schema_version": 999, "appearance": { "theme_pack": "kiln" } });
    fs::write(newer.join("settings.json"), newer_json.to_string())?;
    let (code, _, _) = run_cli(&["theme", "reset"], &newer)?;
    assert_ne!(code, Some(0));
    assert_eq!(
        serde_json::from_str::<Value>(&fs::read_to_string(newer.join("settings.json"))?)?,
        newer_json
    );

    // 4. Online reset against a live daemon updates via PATCH /api/settings.
    let d = boot(&data).await?;
    let (st, _) = send(
        &d,
        Method::PATCH,
        "/api/settings",
        Some(json!({ "appearance": { "theme_pack": "kiln", "raw_theme_css": true } })),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    let (code, stdout, stderr) = run_cli_async(&["theme", "reset"], &data).await?;
    assert_eq!(code, Some(0), "stdout:{stdout}\nstderr:{stderr}");
    let (_, current) = send(&d, Method::GET, "/api/settings", None).await?;
    assert_eq!(current["appearance"]["theme_pack"], "base");
    assert_eq!(current["appearance"]["raw_theme_css"], false);
    assert_eq!(current["appearance"]["theme"], "dark");

    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn effective_theme_pack_default_resolution_effects_and_diagnostics() -> TestResult {
    let tmp = TempDir::new()?;
    let data = tmp.path().join("data");
    let d = boot(&data).await?;

    // Strict read-only GETs before any theme is installed: effective is `base` (app_default),
    // `themes/` is never created, and `GET /api/themes` names `default_pack = "kiln"`.
    let before = snapshot(&data);
    let (st, eff) = send(&d, Method::GET, "/api/settings/effective", None).await?;
    assert_eq!(st, StatusCode::OK, "{eff}");
    assert_eq!(eff["settings"]["appearance"]["theme_pack"], "base");
    assert_eq!(eff["sources"]["appearance.theme_pack"], "app_default");
    assert_eq!(eff["settings"]["appearance"]["effects"], "auto");
    assert_eq!(eff["sources"]["appearance.effects"], "app_default");

    let (st, diag) = send(&d, Method::GET, "/api/diagnostics", None).await?;
    assert_eq!(st, StatusCode::OK, "{diag}");
    assert_eq!(diag["extensions"]["themes"]["packs"], json!([]));
    assert_eq!(diag["extensions"]["themes"]["raw_css_enabled"], false);
    assert!(!data.join("themes").exists());
    assert_eq!(snapshot(&data), before, "GETs must not touch disk");

    let (_, list) = send(&d, Method::GET, "/api/themes", None).await?;
    assert_eq!(list["default_pack"], "kiln");

    // `appearance.effects` saves cleanly and invalid `appearance.theme_pack` is refused (422).
    let (st, saved) = send(
        &d,
        Method::PATCH,
        "/api/settings",
        Some(json!({ "appearance": { "effects": "reduced" } })),
    )
    .await?;
    assert_eq!(st, StatusCode::OK, "{saved}");
    assert_eq!(saved["appearance"]["effects"], "reduced");
    let (_, eff) = send(&d, Method::GET, "/api/settings/effective", None).await?;
    assert_eq!(eff["settings"]["appearance"]["effects"], "reduced");
    assert_eq!(eff["sources"]["appearance.effects"], "user");

    for bad in ["../kiln", "KILN", "con", ""] {
        let (st, err) = send(
            &d,
            Method::PATCH,
            "/api/settings",
            Some(json!({ "appearance": { "theme_pack": bad } })),
        )
        .await?;
        assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY, "{bad}: {err}");
        assert_eq!(err["fields"][0]["field"], "appearance.theme_pack");
    }

    // Install a pack named `kiln` (the configured default in definitions/bundled-themes.json):
    // while `appearance.theme_pack` was never set, effective resolves to `kiln` (`app_default`)
    // and diagnostics marks `kiln` active!
    let kiln_dir = tmp.path().join("kiln-src");
    minimal_pack(
        &kiln_dir,
        "kiln",
        json!({ "tokens": { "shared": { "radius": { "md": 6 } } } }),
        None,
    )?;
    preview_and_install(&d, &kiln_dir).await?;

    let (_, eff) = send(&d, Method::GET, "/api/settings/effective", None).await?;
    assert_eq!(eff["settings"]["appearance"]["theme_pack"], "kiln");
    assert_eq!(eff["sources"]["appearance.theme_pack"], "app_default");

    let (_, diag) = send(&d, Method::GET, "/api/diagnostics", None).await?;
    let packs = diag["extensions"]["themes"]["packs"]
        .as_array()
        .ok_or("packs")?;
    assert_eq!(packs.len(), 1);
    assert_eq!(packs[0]["id"], "kiln");
    assert_eq!(packs[0]["active"], true);
    assert_eq!(packs[0]["origin"], "user");
    assert_eq!(packs[0]["raw_css_used"], false);

    // Explicitly choosing `base` overrides the configured default (`user` source) and deactivates `kiln`.
    let (st, _) = send(
        &d,
        Method::PATCH,
        "/api/settings",
        Some(json!({ "appearance": { "theme_pack": "base" } })),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    let (_, eff) = send(&d, Method::GET, "/api/settings/effective", None).await?;
    assert_eq!(eff["settings"]["appearance"]["theme_pack"], "base");
    assert_eq!(eff["sources"]["appearance.theme_pack"], "user");
    let (_, diag) = send(&d, Method::GET, "/api/diagnostics", None).await?;
    assert_eq!(diag["extensions"]["themes"]["packs"][0]["active"], false);

    // Choosing a missing pack keeps the setting, falls back to `base` (`app_default`), and
    // does NOT silently fall back to `kiln`.
    let (st, _) = send(
        &d,
        Method::PATCH,
        "/api/settings",
        Some(json!({ "appearance": { "theme_pack": "sentinel" } })),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    let (_, stored) = send(&d, Method::GET, "/api/settings", None).await?;
    assert_eq!(stored["appearance"]["theme_pack"], "sentinel");
    let (_, eff) = send(&d, Method::GET, "/api/settings/effective", None).await?;
    assert_eq!(eff["settings"]["appearance"]["theme_pack"], "base");
    assert_eq!(eff["sources"]["appearance.theme_pack"], "app_default");

    // Installing `sentinel` makes the saved setting immediately take effect (`user` source).
    preview_and_install(&d, Path::new(SENTINEL_FIXTURE)).await?;
    let (_, eff) = send(&d, Method::GET, "/api/settings/effective", None).await?;
    assert_eq!(eff["settings"]["appearance"]["theme_pack"], "sentinel");
    assert_eq!(eff["sources"]["appearance.theme_pack"], "user");

    let (_, diag) = send(&d, Method::GET, "/api/diagnostics", None).await?;
    let packs = diag["extensions"]["themes"]["packs"]
        .as_array()
        .ok_or("packs")?;
    assert_eq!(packs.len(), 2);
    let active_ids: Vec<&str> = packs
        .iter()
        .filter(|p| p["active"] == true)
        .filter_map(|p| p["id"].as_str())
        .collect();
    assert_eq!(active_ids, ["sentinel"]);

    // Corrupting `sentinel` on disk makes it unusable: effective falls back to `base` and
    // diagnostics reports `active: false` with a sanitized `unusable` refusal holding no host path.
    fs::write(data.join("themes/sentinel/theme.json"), "{not-valid-json")?;
    let (_, eff) = send(&d, Method::GET, "/api/settings/effective", None).await?;
    assert_eq!(eff["settings"]["appearance"]["theme_pack"], "base");
    assert_eq!(eff["sources"]["appearance.theme_pack"], "app_default");

    let (_, diag) = send(&d, Method::GET, "/api/diagnostics", None).await?;
    let sentinel = diag["extensions"]["themes"]["packs"]
        .as_array()
        .and_then(|arr| arr.iter().find(|p| p["id"] == "sentinel"))
        .ok_or("sentinel in diagnostics")?;
    assert_eq!(sentinel["active"], false);
    assert!(sentinel["unusable"].is_object(), "{sentinel}");
    let diag_str = serde_json::to_string(&sentinel["unusable"])?;
    assert!(
        !diag_str.contains(&data.display().to_string()),
        "diagnostics refusal must not leak host path: {diag_str}"
    );

    // `doctor --json` also carries `extensions.themes`.
    let (code, stdout, stderr) = run_cli_async(&["doctor", "--json", "--port", "0"], &data).await?;
    assert!(code == Some(0) || code == Some(1), "stderr:{stderr}");
    let doctor_json: Value = serde_json::from_str(&stdout)?;
    assert_eq!(
        doctor_json["extensions"]["themes"]["packs"]
            .as_array()
            .map(Vec::len),
        Some(2)
    );

    d.shutdown().await;
    Ok(())
}

#[test]
fn theme_check_and_pack_skip_repo_root_metadata_but_refuse_unlisted_assets_and_symlinks()
-> TestResult {
    let tmp = TempDir::new()?;
    let untouched_data = tmp.path().join("must-not-exist");
    let repo = tmp.path().join("repo-theme");
    minimal_pack(
        &repo,
        "repo-theme",
        json!({
            "tokens": { "shared": { "radius": { "md": 4 } } },
            "art": { "brand.mark": { "vector": "emblem" } }
        }),
        Some(json!({
            "modes": ["light", "dark"],
            "vectors": "vectors.json",
            "touches": ["tokens", "images"]
        })),
    )?;
    fs::write(
        repo.join("vectors.json"),
        serde_json::to_vec_pretty(&json!({
            "drawings": {
                "emblem": {
                    "view_box": [0, 0, 24, 24],
                    "paths": [{ "d": "M4 4 H20 V20 H4 Z", "stroke": "primary", "width": 2 }]
                }
            }
        }))?,
    )?;
    // Add full git/repo root metadata and authoring files.
    fs::create_dir_all(repo.join(".git/objects"))?;
    fs::write(repo.join(".git/HEAD"), b"ref: refs/heads/main\n")?;
    fs::write(repo.join(".git/objects/packfile"), vec![b'0'; 4096])?;
    fs::write(repo.join(".gitignore"), b"*.prometheon-theme-pack.json\n")?;
    fs::write(repo.join("README.md"), b"# Repo Theme\n")?;
    fs::write(repo.join("AGENTS.md"), b"# Agents\n")?;
    fs::write(repo.join("DESIGN.md"), b"# Design\n")?;
    fs::write(repo.join("LICENSE"), b"MIT\n")?;
    fs::write(repo.join("LICENSE-APACHE"), b"Apache-2.0\n")?;
    fs::create_dir_all(repo.join("LICENSES"))?;
    fs::write(repo.join("LICENSES/OFL-1.1.txt"), b"OFL\n")?;
    fs::create_dir_all(repo.join("tools"))?;
    fs::write(repo.join("tools/generate-assets.mjs"), b"// gen\n")?;
    fs::write(repo.join("test.sh"), b"#!/bin/sh\nexit 0\n")?;

    // 1. Direct `theme check --strict --emit` on the repo folder exits 0 and emits vector SVGs.
    let repo_arg = repo.to_string_lossy().into_owned();
    let emit_dir = tmp.path().join("emit-repo");
    let emit_arg = emit_dir.to_string_lossy().into_owned();
    let (code, stdout, stderr) = run_cli(
        &["theme", "check", &repo_arg, "--strict", "--emit", &emit_arg],
        &untouched_data,
    )?;
    assert_eq!(code, Some(0), "stdout:{stdout}\nstderr:{stderr}");
    let generated_svgs: Vec<_> = fs::read_dir(emit_dir.join("generated"))?
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(generated_svgs.len(), 2, "expected light+dark vector SVGs");
    assert!(generated_svgs.iter().all(|f| f.ends_with(".svg")));

    // 2. Direct `theme pack` on the repo folder exits 0 and packages only manifest files.
    let packed_file = tmp.path().join("repo-theme.prometheon-theme-pack.json");
    let packed_arg = packed_file.to_string_lossy().into_owned();
    let (code, stdout, stderr) = run_cli(
        &["theme", "pack", &repo_arg, "-o", &packed_arg],
        &untouched_data,
    )?;
    assert_eq!(code, Some(0), "stdout:{stdout}\nstderr:{stderr}");
    let (code, stdout, stderr) = run_cli(
        &["theme", "check", &packed_arg, "--strict"],
        &untouched_data,
    )?;
    assert_eq!(code, Some(0), "packed\nstdout:{stdout}\nstderr:{stderr}");

    // 3. Unlisted file under `assets/` (even named `README.md`) is STILL refused.
    fs::create_dir_all(repo.join("assets"))?;
    fs::write(repo.join("assets/README.md"), b"not allowed here")?;
    let (code, _, stderr) = run_cli(&["theme", "check", &repo_arg, "--strict"], &untouched_data)?;
    assert_eq!(code, Some(1), "stderr:{stderr}");
    assert!(stderr.contains("bad_asset"), "{stderr}");
    fs::remove_dir_all(repo.join("assets"))?;

    // 4. Arbitrary unknown file at repo root is STILL refused.
    fs::write(repo.join("notes.txt"), b"unlisted")?;
    let (code, _, stderr) = run_cli(&["theme", "check", &repo_arg, "--strict"], &untouched_data)?;
    assert_eq!(code, Some(1), "stderr:{stderr}");
    assert!(stderr.contains("bad_asset"), "{stderr}");
    fs::remove_file(repo.join("notes.txt"))?;

    // 5. Symlink at repo root (even with a skipped name like `README.md`) is STILL refused.
    #[cfg(unix)]
    {
        fs::remove_file(repo.join("README.md"))?;
        std::os::unix::fs::symlink(repo.join("theme.json"), repo.join("README.md"))?;
        let (code, _, stderr) =
            run_cli(&["theme", "check", &repo_arg, "--strict"], &untouched_data)?;
        assert_eq!(code, Some(1), "stderr:{stderr}");
        assert!(stderr.contains("bad_asset"), "{stderr}");
        assert!(stderr.contains("is a link"), "{stderr}");
    }
    Ok(())
}
