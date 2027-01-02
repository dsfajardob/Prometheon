//! ASSET-03B: asset templates are loaded from the shipped folder and the person's own
//! `{FLOW_DATA_DIR}/asset-templates`, and listed by `GET /api/asset-templates`. No CLI is
//! detected or started.

#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

mod support;

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, header},
};
use flow_daemon::{
    DaemonConfig, RunningDaemon,
    asset_templates::{ASSET_TEMPLATES_SUBDIR, load_asset_templates},
};
use flow_engine::asset_templates::{render_asset_template, template_summary};
use serde_json::Value;
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const SHIPPED: [&str; 5] = ["icon", "button", "tile", "banner", "sprite_sheet"];
const CHILD: &str = "PROMETHEON_ASSET_TEMPLATES_CHILD";

async fn list(d: &RunningDaemon) -> TestResult<Vec<Value>> {
    let req = Request::builder()
        .method(Method::GET)
        .uri("/api/asset-templates")
        .header(header::HOST, d.addr().to_string())
        .body(Body::empty())?;
    let resp = d.router().oneshot(req).await?;
    assert_eq!(resp.status(), 200);
    let body: Value = serde_json::from_slice(&to_bytes(resp.into_body(), 4 << 20).await?)?;
    Ok(body["templates"].as_array().cloned().unwrap_or_default())
}

fn ids(templates: &[Value]) -> Vec<&str> {
    templates.iter().filter_map(|t| t["id"].as_str()).collect()
}

fn files(root: &Path) -> TestResult<BTreeMap<PathBuf, Vec<u8>>> {
    let mut out = BTreeMap::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir)? {
            let path = entry?.path();
            if path.is_dir() {
                stack.push(path);
            } else {
                out.insert(path.clone(), std::fs::read(&path)?);
            }
        }
    }
    Ok(out)
}

/// The shipped icon as a file `<id>.json` in `dir`, changed by `edit`.
fn write_icon(dir: &Path, id: &str, edit: impl FnOnce(&mut Value)) -> TestResult {
    let shipped = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../definitions/asset-templates");
    let mut icon: Value =
        serde_json::from_str(&std::fs::read_to_string(shipped.join("icon.json"))?)?;
    icon["id"] = id.into();
    edit(&mut icon);
    std::fs::write(dir.join(format!("{id}.json")), icon.to_string())?;
    Ok(())
}

#[tokio::test]
async fn shipped_templates_are_listed_and_a_persons_file_wins_is_added_or_is_skipped() -> TestResult
{
    let tmp = TempDir::new()?;
    let data = tmp.path().join("data");
    let config = DaemonConfig {
        data_dir: data.clone(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d = support::start_daemon_without_clis(config).await?;

    let listed = list(&d).await?;
    assert_eq!(ids(&listed), SHIPPED);
    for t in &listed {
        assert!(t.get("shapes").is_none(), "{t}");
        assert!(t["params"].as_array().is_some_and(|p| !p.is_empty()), "{t}");
    }
    assert_eq!(
        (
            listed[0]["width_px"].as_u64(),
            listed[0]["height_px"].as_u64()
        ),
        (Some(256), Some(256))
    );

    let dir = data.join(ASSET_TEMPLATES_SUBDIR);
    std::fs::create_dir_all(&dir)?;
    write_icon(&dir, "icon", |t| t["name"] = "My icon".into())?;
    write_icon(&dir, "badge", |t| t["sort_index"] = 60.into())?;
    write_icon(&dir, "big", |t| {
        t["description"] = "x".repeat(70_000).into();
    })?;
    write_icon(&dir, "bad", |t| t["script"] = "alert(1)".into())?;
    let key = "sk-ant-api03-abcdefghijklmnopqrstuvwxyz0123456789";
    write_icon(&dir, "leaky", |t| t["description"] = key.into())?;
    write_icon(&dir, "none_paint", |t| {
        t["shapes"][0]["style"]["fill"] = serde_json::json!({ "none": null });
    })?;
    let before = files(&data)?;

    let listed = list(&d).await?;
    let mut expected = SHIPPED.to_vec();
    expected.push("badge");
    assert_eq!(ids(&listed), expected);
    assert_eq!(listed[0]["name"], "My icon");
    assert_eq!(files(&data)?, before, "the GET changed the data folder");
    d.shutdown().await;
    Ok(())
}

#[test]
fn every_shipped_template_renders_with_its_defaults() -> TestResult {
    let tmp = TempDir::new()?;
    let templates = load_asset_templates(tmp.path());
    assert_eq!(templates.len(), SHIPPED.len());
    for template in &templates {
        let made = render_asset_template(template, &BTreeMap::new())?;
        let summary = template_summary(template);
        assert_eq!(
            (made.width_px, made.height_px),
            (summary.width_px, summary.height_px)
        );
        assert!(
            made.svg.starts_with("<svg ") && made.svg.ends_with("</svg>"),
            "{}",
            template.id
        );
    }
    Ok(())
}

/// Runs in a child pointed at an empty definitions folder, so only the built-in copy is left.
#[test]
fn with_no_definitions_folder_the_built_in_copy_is_listed() -> TestResult {
    let tmp = TempDir::new()?;
    if std::env::var_os(CHILD).is_none() {
        let out = std::process::Command::new(std::env::current_exe()?)
            .args([
                "--exact",
                "with_no_definitions_folder_the_built_in_copy_is_listed",
            ])
            .env(CHILD, "1")
            .env("FLOW_DEFINITIONS_DIR", tmp.path())
            .output()?;
        let log = String::from_utf8_lossy(&out.stdout).into_owned()
            + &String::from_utf8_lossy(&out.stderr);
        assert!(
            out.status.success() && log.contains("1 passed"),
            "child failed:\n{log}"
        );
        return Ok(());
    }
    let listed: Vec<String> = load_asset_templates(tmp.path())
        .into_iter()
        .map(|t| t.id.to_string())
        .collect();
    assert_eq!(listed, SHIPPED);
    Ok(())
}
