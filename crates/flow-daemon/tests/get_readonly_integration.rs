#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

mod support;

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, SystemTime},
};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    ART_REFERENCE_PRODUCER, AgentProfile, ApiErrorEnvelope, ArtDirection, ArtReference,
    ArtReferenceId, AssetFolder, AssetHandle, AssetKind, AssetMadeBy, AssetStore,
    CheckDirectoryRequest, CheckDirectoryResponse, CliProviderDetector, DEFAULT_CHAT_ID_PREFIX,
    FlowGraph, FlowId, FlowNode, FlowTemplateId, FlowValue, GitSnapshot, HarnessDefinitionFile,
    HarnessDetection, HarnessOverview, InstalledThemePack, LoginState, NodeId, NodeKind,
    NodePosition, Project, ProjectFlowBinding, ProjectSpecDetail, ReviewComment,
    ReviewCommentAnchorStatus, RunDetailsResponse, RunStatus, SceneFile, SceneManifest, Session,
    StartRunResponse, ThemePackPreview, TurnId, WorkspacePaths, default_ports_for_kind,
};
use flow_daemon::{
    DaemonConfig, LOCK_OWNER_FILE_NAME, PersistingAssetStore, RunningDaemon, WorkspaceDb,
    WorkspaceLookup, acquire_dir_lock,
    agent_configs::agent_config_path,
    asset_catalog_db::{CollectedFile, CollectedNodeRun},
    flow_configs::flow_config_path,
    picture_requests_db::NewPictureRequest,
    start_daemon_with_detector,
};
use flow_harnesses::HostCliProviderDetector;
use serde::de::DeserializeOwned;
use serde_json::json;
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

struct CountingDetector {
    inner: HostCliProviderDetector,
    calls: Arc<AtomicUsize>,
}

#[async_trait]
impl CliProviderDetector for CountingDetector {
    async fn detect(&self) -> Vec<HarnessDetection> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.inner.detect().await
    }
}

fn snapshot_tree(root: &Path) -> TestResult<BTreeMap<PathBuf, (bool, u64, SystemTime)>> {
    let mut out = BTreeMap::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(path) = stack.pop() {
        let meta = std::fs::symlink_metadata(&path)?;
        out.insert(
            path.strip_prefix(root)?.to_path_buf(),
            (meta.is_dir(), meta.len(), meta.modified()?),
        );
        if meta.is_dir() {
            for entry in std::fs::read_dir(&path)? {
                stack.push(entry?.path());
            }
        }
    }
    Ok(out)
}

fn is_workspace_open_handle_sidecar(rel: &Path) -> bool {
    matches!(
        rel.to_str(),
        Some(
            ".prometheon"
                | ".prometheon/.writer.lock"
                | ".prometheon/.writer.lock.owner"
                | ".prometheon/store.db-shm"
                | ".prometheon/store.db-wal"
        )
    )
}
/// Scans every router module recursively under `crates/flow-daemon/src/` so adding a GET route
/// in any nested route module cannot escape this test.
fn discover_source_get_routes() -> TestResult<BTreeSet<String>> {
    let src_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut routes = BTreeSet::new();
    let mut stack = vec![src_dir];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir)? {
            let path = entry?.path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            if path.extension().and_then(|e| e.to_str()) != Some("rs") {
                continue;
            }
            let body = std::fs::read_to_string(&path)?;
            let mut cursor = body.as_str();
            while let Some(idx) = cursor.find(".route(") {
                cursor = &cursor[idx + 7..];
                let mut depth = 1usize;
                let Some(end) = cursor.char_indices().find_map(|(i, c)| {
                    match c {
                        '(' => depth += 1,
                        ')' => {
                            depth -= 1;
                            if depth == 0 {
                                return Some(i);
                            }
                        }
                        _ => {}
                    }
                    None
                }) else {
                    break;
                };
                let snippet = &cursor[..end];
                if let Some(q1) = snippet.find('"')
                    && let Some(q2) = snippet[q1 + 1..].find('"')
                {
                    let route_path = &snippet[q1 + 1..q1 + 1 + q2];
                    let after_path = &snippet[q1 + 2 + q2..];
                    if after_path.contains("get(") {
                        let full = if route_path.starts_with("/ws/") {
                            route_path.to_owned()
                        } else {
                            format!("/api{route_path}")
                        };
                        routes.insert(full);
                    }
                }
            }
        }
    }
    Ok(routes)
}

async fn send_raw(
    daemon: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Option<serde_json::Value>,
) -> TestResult<(StatusCode, Vec<u8>)> {
    let builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, daemon.addr().to_string())
        .header(header::ORIGIN, daemon.origin());
    let req = match body {
        Some(val) => builder
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(serde_json::to_vec(&val)?))?,
        None => builder.body(Body::empty())?,
    };
    let resp = daemon.router().oneshot(req).await?;
    Ok((
        resp.status(),
        to_bytes(resp.into_body(), 8 * 1024 * 1024).await?.to_vec(),
    ))
}

async fn send_json<T: DeserializeOwned>(
    daemon: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Option<serde_json::Value>,
) -> TestResult<(StatusCode, T)> {
    let (status, bytes) = send_raw(daemon, method, uri, body).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).map_err(|err| {
            format!(
                "{uri} ({status}): {err}; body={}",
                String::from_utf8_lossy(&bytes)
            )
        })?,
    ))
}

#[tokio::test]
async fn every_get_route_is_read_only_and_spawns_no_process() -> TestResult {
    #[cfg(unix)]
    if std::env::var_os("PROMETHEON_GET_AUDIT_CHILD").is_none() {
        use std::os::unix::fs::PermissionsExt;
        let spy_tmp = TempDir::new()?;
        let spy_bin = spy_tmp.path().join("bin");
        let spy_log = spy_tmp.path().join("spawns.log");
        std::fs::create_dir_all(&spy_bin)?;
        let log_str = spy_log.to_string_lossy();
        for name in ["git", "claude", "codex", "agy", "pi", "hermes", "opencode"] {
            let script = format!(
                "#!/bin/sh\nprintf '%s %s\\n' '{name}' \"$*\" >> '{log_str}'\necho '{name} 1.0.0-spy'\n"
            );
            let p = spy_bin.join(name);
            std::fs::write(&p, script)?;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755))?;
        }
        let old_path = std::env::var_os("PATH").unwrap_or_default();
        let new_path = std::env::join_paths(
            std::iter::once(spy_bin.clone()).chain(std::env::split_paths(&old_path)),
        )?;
        let out = std::process::Command::new(std::env::current_exe()?)
            .args([
                "--exact",
                "every_get_route_is_read_only_and_spawns_no_process",
                "--nocapture",
            ])
            .env("PATH", new_path)
            .env("PROMETHEON_GET_AUDIT_CHILD", "1")
            .env("PROMETHEON_SPY_BIN", &spy_bin)
            .env("PROMETHEON_SPY_LOG", &spy_log)
            .output()?;
        if !out.status.success() {
            return Err(format!(
                "child audit failed:\n{}\n{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            )
            .into());
        }
        return Ok(());
    }

    let tmp = TempDir::new()?;
    let (data_dir, browse_dir, project_dir) = (
        tmp.path().join("data"),
        tmp.path().join("browse"),
        tmp.path().join("proj"),
    );
    for (dir, branch) in [(&browse_dir, "feat/browse"), (&project_dir, "feat/proj")] {
        tokio::fs::create_dir_all(dir.join(".git")).await?;
        tokio::fs::write(dir.join(".git/HEAD"), format!("ref: refs/heads/{branch}\n")).await?;
    }

    let spy_log_opt = std::env::var_os("PROMETHEON_SPY_LOG").map(PathBuf::from);
    let detect_calls = Arc::new(AtomicUsize::new(0));
    let detector = Arc::new(CountingDetector {
        inner: HostCliProviderDetector::with_options(
            Some(
                std::env::var_os("PROMETHEON_SPY_BIN")
                    .map(PathBuf::from)
                    .into_iter()
                    .collect(),
            ),
            Duration::from_secs(2),
        ),
        calls: Arc::clone(&detect_calls),
    });
    let daemon = start_daemon_with_detector(
        support::accepted(DaemonConfig {
            data_dir: data_dir.clone(),
            port: 0,
            git_config_global: support::test_git_config(),
            ..DaemonConfig::default()
        }),
        detector,
    )
    .await?;

    // Wait for the one-time boot harness warm-up before clearing spy_log and auditing GET routes.
    assert_eq!(daemon.state().detection_cache.get().await.len(), 6);

    // Seed sample entities via POST/PUT so every GET exercises real data paths.
    let (_, project): (_, Project) = send_json(
        &daemon,
        Method::POST,
        "/api/projects",
        Some(json!({ "name": "Audit", "description": "", "root_path": project_dir })),
    )
    .await?;
    let (_, spec): (_, ProjectSpecDetail) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/projects/{}/specs", project.id),
        Some(json!({ "title": "Spec", "markdown_body": "# S\n" })),
    )
    .await?;
    let (_, agent): (_, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        Some(json!({
            "name": "Audit Agent",
            "role": "Tester",
            "runtime": {
                "runtime_kind": "cli_harness",
                "provider": "ClaudeCode",
                "model": "claude-sonnet-4-6",
                "system_prompt": "t",
                "main_prompt": "{{brief}}",
                "tools": {
                    "read": true,
                    "edit": false,
                    "shell": false,
                    "web": false,
                    "library_item_ids": []
                }
            },
            "output_contract": { "kind": "text", "expected_files": [] },
            "budgets": { "timeout_secs": 30 }
        })),
    )
    .await?;
    let custom_py = tmp.path().join("audit_custom_agent.py");
    tokio::fs::write(
        &custom_py,
        "AGENT = {\"name\": \"Audit Custom\", \"role\": \"Tester\", \"env_names\": [\"PATH\"]}\n",
    )
    .await?;
    let (custom_st, custom_agent): (_, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        "/api/agents/custom",
        Some(json!({ "source_path": custom_py })),
    )
    .await?;
    assert_eq!(custom_st, StatusCode::CREATED);

    let input_kind = NodeKind::Input {
        value: FlowValue::Workspace(GitSnapshot {
            repo_root: project_dir.clone(),
            commit_sha: String::new(),
            hidden_ref: String::new(),
            diff_asset: None,
            folder_heads: None,
        }),
    };
    let (inputs, outputs) = default_ports_for_kind(&input_kind);
    let flow = FlowGraph {
        id: FlowId::from("flw_get_audit"),
        name: "Audit".to_owned(),
        description: String::new(),
        nodes: vec![FlowNode {
            id: NodeId::from("in_1"),
            label: "In".to_owned(),
            kind: input_kind,
            inputs,
            outputs,
            position: NodePosition { x: 0.0, y: 0.0 },
            ui_meta: None,
        }],
        edges: Vec::new(),
        ui_meta: None,
    };
    let (st, _): (_, FlowGraph) = send_json(
        &daemon,
        Method::PUT,
        "/api/flows/flw_get_audit",
        Some(serde_json::to_value(&flow)?),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    let (_, started): (_, StartRunResponse) =
        send_json(&daemon, Method::POST, "/api/flows/flw_get_audit/runs", None).await?;
    for _ in 0..50 {
        let (_, details): (_, RunDetailsResponse) = send_json(
            &daemon,
            Method::GET,
            &format!("/api/runs/{}", started.run_id),
            None,
        )
        .await?;
        if details.summary.status == RunStatus::Succeeded {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(!data_dir.join("cas").exists());
    let (_, session): (_, Session) = send_json(
        &daemon,
        Method::POST,
        "/api/sessions",
        Some(json!({
            "project_id": project.id,
            "title": "S",
            "brief": "B",
            "yolo_enabled": false,
            "turns": []
        })),
    )
    .await?;
    let (_, with_card): (_, Session) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/sessions/{}/cards", session.id),
        Some(json!({"title": "C", "brief": "", "column": "Backlog", "tags": [], "depends_on_codes": []})),
    )
    .await?;
    let card_id = with_card.cards.first().ok_or("no card")?.id.clone();
    let (cmt_st, seeded_comment): (_, ReviewComment) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/sessions/{}/cards/{}/comments", session.id, card_id),
        Some(json!({
            "folder_id": project.linked_folders[0].id,
            "commit_sha": "deadbeef",
            "path": "README.md",
            "side": "New",
            "start_line": 1,
            "end_line": 1,
            "line_text": "# Audit",
            "body": "Read-only audit comment"
        })),
    )
    .await?;
    assert_eq!(cmt_st, StatusCode::CREATED);
    let (bchat_st, bchat_resp): (_, serde_json::Value) = send_json(
        &daemon,
        Method::POST,
        "/api/builder/chats",
        Some(json!({
            "project_id": project.id,
            "title": "Audit Builder Chat"
        })),
    )
    .await?;
    assert_eq!(bchat_st, StatusCode::CREATED);
    let bchat_id = bchat_resp["chat"]["id"]
        .as_str()
        .ok_or("missing builder chat id")?
        .to_owned();
    let bdraft_id = bchat_resp["draft"]["id"]
        .as_str()
        .ok_or("missing builder draft id")?
        .to_owned();

    // An effective plugin with a declared data file and a trace, so the plugin GETs read files.
    let pkg = tmp.path().join("plugin_pkg");
    tokio::fs::create_dir_all(&pkg).await?;
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/plugins/echo-plugin");
    let mut manifest: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(
        fixture.join("prometheon-plugin.json"),
    )?)?;
    manifest["capabilities"] = json!(["mcp_tools", "inspector_trace"]);
    manifest["inspector_trace"] = json!({ "label": "Trace", "relative_glob": "traces/*.json" });
    manifest["contributes"] = json!({ "data_globs": ["views/*.json"] });
    std::fs::write(pkg.join("prometheon-plugin.json"), manifest.to_string())?;
    std::fs::copy(fixture.join("server.mjs"), pkg.join("server.mjs"))?;
    let source = json!({ "kind": "local_folder", "path": pkg });
    let (_, shown) = send_raw(
        &daemon,
        Method::POST,
        "/api/plugins/preview",
        Some(source.clone()),
    )
    .await?;
    let shown: serde_json::Value = serde_json::from_slice(&shown)?;
    let install = json!({ "source": source, "approved_review_hash": shown["review_hash"], "expected_pin": shown["pin"],
        "confirmed_notice_hash": shown["notice"]["notice_hash"] });
    let (install_st, _) =
        send_raw(&daemon, Method::POST, "/api/plugins/install", Some(install)).await?;
    assert_eq!(install_st, StatusCode::CREATED);
    let enable =
        json!({ "scope": { "kind": "project", "workspace": project.root_path }, "enabled": true });
    let (enable_st, _) = send_raw(
        &daemon,
        Method::PUT,
        "/api/plugins/echo-plugin/enablement",
        Some(enable),
    )
    .await?;
    assert_eq!(enable_st, StatusCode::NO_CONTENT);
    let plugin_data = WorkspacePaths::of(&project.root_path)
        .plugin_data_dir("echo-plugin")
        .ok_or("plugin data dir")?;
    for (file, body) in [
        ("views/a.json", "{}"),
        ("traces/t.json", r#"{"run_id":"r"}"#),
    ] {
        let path = plugin_data.join(file);
        tokio::fs::create_dir_all(path.parent().ok_or("parent")?).await?;
        tokio::fs::write(path, body).await?;
    }

    // Wait for the setup run's background cleanup to finish and close all cached workspace stores
    // before the GET audit, then seed an asset and an expired worktree lease offline so the first
    // GET must open an uncached existing store via `lookup()` and would fail if `lookup()` pruned
    // leases or spawned `git worktree remove`.
    for _ in 0..50 {
        if daemon
            .state()
            .run_manager
            .evict_workspace(&project.root_path)
            .await
            .is_ok()
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    daemon.state().workspaces.close_all().await;
    let project_paths = WorkspacePaths::of(&project.root_path);
    let seed_db = WorkspaceDb::connect(&project_paths.store_db).await?;
    let asset = PersistingAssetStore::new(&project_paths.assets, seed_db.clone())
        .put_bytes(
            b"ok",
            "a.txt",
            AssetKind::Text,
            "text/plain",
            &NodeId::from("in_1"),
        )
        .await?;
    sqlx::query(
        "INSERT INTO worktree_leases (
            id, run_id, node_id, repo_root, worktree_path, pid, created_at_ms, expires_at_ms
         ) VALUES ('lease_stale', 'run_stale', 'node_stale', ?1, ?2, 999999, 1, 2)",
    )
    .bind(project.root_path.to_string_lossy().as_ref())
    .bind(
        project_paths
            .worktrees
            .join("runs/run_stale/node_stale")
            .to_string_lossy()
            .as_ref(),
    )
    .execute(seed_db.pool())
    .await?;
    seed_db
        .insert_trial_run(&started.run_id, &agent.id, "Audit trial")
        .await?;
    // A picture request watching `art/`, which holds one picture.
    tokio::fs::create_dir_all(project_dir.join("art")).await?;
    tokio::fs::write(
        project_dir.join("art/fox.png"),
        b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR",
    )
    .await?;
    let picture = seed_db
        .record_picture_request(NewPictureRequest {
            session_id: session.id.clone(),
            turn_id: TurnId::new("trn_audit"),
            card_id: None,
            run_id: started.run_id.clone(),
            node_id: NodeId::from("in_1"),
            invocation_id: "inv_audit".to_owned(),
            agent_id: agent.id.clone(),
            name: "fox".to_owned(),
            prompt: "A fox".to_owned(),
            size: None,
            references: Vec::new(),
            watch_folder: Some(AssetFolder::new("art")?),
            target_stem: "art/fox".to_owned(),
        })
        .await?;
    // A collected file of the session, kept at `art/fox.png` (which holds other bytes).
    let catalog_row = CollectedNodeRun {
        session_id: Some(session.id.clone()),
        turn_id: None,
        card_id: None,
        run_id: started.run_id.clone(),
        node_id: NodeId::from("in_1"),
        iteration: 1,
        invocation_id: None,
        agent_id: None,
        folder_id: None,
    };
    let collected = CollectedFile {
        relative_path: "art/fox.png".to_owned(),
        file: asset.clone(),
        measures: None,
        scene: None,
        description: None,
        made_by: AssetMadeBy::NotReported,
        in_lfs: false,
    };
    // A kept scene of one page, served from the same kept bytes.
    let scene = CollectedFile {
        relative_path: "art/scene".to_owned(),
        file: AssetHandle {
            kind: AssetKind::Scene,
            mime: "text/html".to_owned(),
            ..asset.clone()
        },
        scene: Some(SceneManifest {
            entry: "index.html".to_owned(),
            files: vec![SceneFile {
                path: "index.html".to_owned(),
                hash: asset.hash.clone(),
                mime: "text/html".to_owned(),
                size_bytes: asset.size_bytes,
            }],
        }),
        ..collected.clone()
    };
    let catalog = seed_db
        .keep_collected_assets(&catalog_row, vec![collected, scene])
        .await?;
    let catalog_id = catalog.first().ok_or("no catalog row")?.id.clone();
    let scene_id = catalog.get(1).ok_or("no scene row")?.id.clone();
    // A child's handover, so the handover GETs read a row (HANDOVER-03C).
    let handover = flow_contracts::HandoverRecord {
        child_session_id: flow_contracts::SessionId::new("ses_audit_child"),
        parent_session_id: session.id.clone(),
        top_session_id: session.id.clone(),
        parent_node_id: NodeId::from("sub"),
        parent_round: 1,
        parent_iteration: 1,
        attempt: std::num::NonZeroU32::MIN,
        flow_id: FlowId::from("flw_get_audit"),
        status: flow_contracts::ChildHandoverStatus::Completed,
        reason: None,
        values: BTreeMap::new(),
        deliveries: Vec::new(),
        assets: Vec::new(),
        deterministic_note: "Done.".to_owned(),
        open_items: Vec::new(),
        note_text: None,
        note_attribution: None,
        created_at_utc_ms: 1,
    };
    assert!(seed_db.insert_handover_with_event(&handover, None).await?);
    // That child as a session inside the top one, so /tree and /pipeline walk a tree (TREE-01E).
    let mut child = session.clone();
    child.id = handover.child_session_id.clone();
    child.child_of = Some(flow_contracts::ChildSessionLink {
        parent_session_id: session.id.clone(),
        top_session_id: session.id.clone(),
        parent_node_id: NodeId::from("sub"),
        parent_run_key: "key-audit".to_owned(),
        attempt: std::num::NonZeroU32::MIN,
        depth: std::num::NonZeroU32::MIN,
        session_path: vec![session.id.clone()],
        start_commits: BTreeMap::new(),
        read_only_status: None,
        card_code: None,
        paused_with_parent: None,
        given_values: None,
    });
    seed_db.create_session(&child).await?;
    // One art direction reference picture so GET .../references/{reference_id}/content streams real bytes.
    let art_ref_blob = PersistingAssetStore::new(&project_paths.assets, seed_db.clone())
        .put_bytes(
            b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR",
            "ref.png",
            AssetKind::Image,
            "image/png",
            &NodeId::from(ART_REFERENCE_PRODUCER),
        )
        .await?;
    let art_ref_id = ArtReferenceId::new("arf_audit");
    seed_db
        .save_art_direction(
            &ArtDirection {
                references: vec![ArtReference {
                    id: art_ref_id.clone(),
                    file: art_ref_blob,
                    note: None,
                    added_at_utc_ms: 1,
                }],
                ..ArtDirection::default()
            },
            Some(0),
        )
        .await?;
    seed_db.pool().close().await;
    drop(seed_db);

    // Seed one installed theme pack so all four theme GET routes return 200 OK read-only.
    let sentinel_dir =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/themes/sentinel");
    let (theme_prev_st, theme_prev): (_, ThemePackPreview) = send_json(
        &daemon,
        Method::POST,
        "/api/themes/preview",
        Some(json!({ "kind": "folder", "path": sentinel_dir })),
    )
    .await?;
    assert_eq!(theme_prev_st, StatusCode::OK);
    let (theme_inst_st, theme_inst): (_, InstalledThemePack) = send_json(
        &daemon,
        Method::POST,
        "/api/themes",
        Some(json!({
            "source": { "kind": "folder", "path": sentinel_dir },
            "confirmed_notice_hash": theme_prev.notice.notice_hash,
        })),
    )
    .await?;
    assert_eq!(theme_inst_st, StatusCode::CREATED);
    assert_eq!(theme_inst.manifest.id.0, "sentinel");
    let sentinel_tile_hash = blake3::hash(&std::fs::read(
        data_dir.join("themes/sentinel/assets/sentinel-tile.png"),
    )?)
    .to_hex()
    .to_string();

    // Seed a theme pack with checked raw CSS + switch + consent so GET /api/themes/{id}/raw/{file}
    // exercises its full 200 OK read-only path during the audit.
    let raw_css_text = "[data-part=\"card\"] { letter-spacing: 0.02em; }\n";
    let raw_pack_inline = json!({
        "kind": "inline",
        "pack": {
            "manifest": {
                "schema_version": 1,
                "id": "raw_audit",
                "name": "Raw Audit",
                "version": "1.0.0",
                "author": "Audit",
                "core": { "min": "0.1.0" },
                "contract": 1,
                "modes": ["dark"],
                "theme": "theme.json",
                "raw_css": "raw.css",
                "touches": ["tokens", "raw_css"]
            },
            "theme": { "tokens": { "shared": { "radius": { "md": 4 } } } },
            "raw_css": raw_css_text
        }
    });
    let (raw_sw_st, _) = send_raw(
        &daemon,
        Method::PATCH,
        "/api/settings",
        Some(json!({ "appearance": { "raw_theme_css": true } })),
    )
    .await?;
    assert_eq!(raw_sw_st, StatusCode::OK);
    let (raw_prev_st, raw_prev): (_, ThemePackPreview) = send_json(
        &daemon,
        Method::POST,
        "/api/themes/preview",
        Some(raw_pack_inline.clone()),
    )
    .await?;
    assert_eq!(raw_prev_st, StatusCode::OK);
    let raw_notice_hash = raw_prev
        .notice
        .raw_css
        .as_ref()
        .ok_or("missing raw_css notice")?
        .notice_hash
        .clone();
    let (raw_inst_st, raw_inst): (_, InstalledThemePack) = send_json(
        &daemon,
        Method::POST,
        "/api/themes",
        Some(json!({
            "source": raw_pack_inline,
            "confirmed_notice_hash": raw_prev.notice.notice_hash,
            "confirmed_raw_css_notice_hash": raw_notice_hash,
        })),
    )
    .await?;
    assert_eq!(raw_inst_st, StatusCode::CREATED);
    assert_eq!(raw_inst.manifest.id.0, "raw_audit");
    let raw_css_hash = blake3::hash(raw_css_text.as_bytes()).to_hex().to_string();

    // Remove disk config files so GET /config-file proves it renders in memory without writing.
    let _ = tokio::fs::remove_file(agent_config_path(&data_dir, &agent.id)).await;
    let _ = tokio::fs::remove_file(flow_config_path(&data_dir, &flow.id)).await;
    if let Some(ref spy_log) = spy_log_opt {
        assert!(spy_log.exists(), "setup POSTs must trigger spy binaries");
        tokio::fs::remove_file(spy_log).await?;
    }
    detect_calls.store(0, Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(25)).await;
    let (before_data, before_browse, before_project) = (
        snapshot_tree(&data_dir)?,
        snapshot_tree(&browse_dir)?,
        snapshot_tree(&project_dir)?,
    );

    let browse_q = browse_dir.to_string_lossy().replace('/', "%2F");
    let project_q = project_dir.to_string_lossy().replace('/', "%2F");
    let cases: Vec<(&str, String, StatusCode)> = vec![
        ("/api/health", "/api/health".to_owned(), StatusCode::OK),
        ("/api/examples", "/api/examples".to_owned(), StatusCode::OK),
        (
            "/api/diagnostics",
            "/api/diagnostics".to_owned(),
            StatusCode::OK,
        ),
        (
            "/api/platform/capabilities",
            "/api/platform/capabilities".to_owned(),
            StatusCode::OK,
        ),
        (
            "/api/platform/preferences",
            "/api/platform/preferences".to_owned(),
            StatusCode::OK,
        ),
        ("/api/flows", "/api/flows".to_owned(), StatusCode::OK),
        (
            "/api/flows/{id}",
            "/api/flows/flw_get_audit".to_owned(),
            StatusCode::OK,
        ),
        (
            "/api/flows/{id}/overview",
            "/api/flows/flw_get_audit/overview".to_owned(),
            StatusCode::OK,
        ),
        (
            "/api/flows/{id}/used-by",
            "/api/flows/flw_get_audit/used-by".to_owned(),
            StatusCode::OK,
        ),
        (
            "/api/flows/{id}/export",
            "/api/flows/flw_get_audit/export".to_owned(),
            StatusCode::OK,
        ),
        (
            "/api/flows/{id}/export",
            "/api/flows/flw_get_audit/export?bundle=true".to_owned(),
            StatusCode::OK,
        ),
        (
            "/api/flows/use-counts",
            "/api/flows/use-counts".to_owned(),
            StatusCode::OK,
        ),
        (
            "/api/flows/{id}/pre-run-estimate",
            format!(
                "/api/flows/flw_get_audit/pre-run-estimate?project_id={}",
                project.id
            ),
            StatusCode::OK,
        ),
        (
            "/api/flows/{id}/config-file",
            "/api/flows/flw_get_audit/config-file".to_owned(),
            StatusCode::OK,
        ),
        (
            "/api/flows/{id}/versions",
            "/api/flows/flw_get_audit/versions".to_owned(),
            StatusCode::OK,
        ),
        (
            "/api/flows/{id}/versions/{revision}",
            "/api/flows/flw_get_audit/versions/1".to_owned(),
            StatusCode::OK,
        ),
        (
            "/api/flows/{id}/versions/diff",
            "/api/flows/flw_get_audit/versions/diff?from=1&to=1".to_owned(),
            StatusCode::OK,
        ),
        (
            "/api/flow-graph-templates",
            "/api/flow-graph-templates".to_owned(),
            StatusCode::OK,
        ),
        (
            "/api/flow-graph-templates/{id}/export",
            "/api/flow-graph-templates/tpl_software_factory/export".to_owned(),
            StatusCode::OK,
        ),
        (
            "/api/flow-graph-templates/{id}/config-file",
            "/api/flow-graph-templates/tpl_software_factory/config-file".to_owned(),
            StatusCode::OK,
        ),
        (
            "/api/flow-graph-templates/{id}/versions",
            "/api/flow-graph-templates/tpl_software_factory/versions".to_owned(),
            StatusCode::OK,
        ),
        (
            "/api/runs/{id}",
            format!("/api/runs/{}", started.run_id),
            StatusCode::OK,
        ),
        (
            "/api/runs/{id}/ws",
            format!("/api/runs/{}/ws", started.run_id),
            StatusCode::BAD_REQUEST,
        ),
        (
            "/api/runs/{id}/events",
            format!("/api/runs/{}/events", started.run_id),
            StatusCode::BAD_REQUEST,
        ),
        (
            "/api/assets/{hash}",
            format!("/api/assets/{}", asset.hash),
            StatusCode::OK,
        ),
        (
            "/api/harnesses",
            "/api/harnesses".to_owned(),
            StatusCode::OK,
        ),
        ("/api/projects", "/api/projects".to_owned(), StatusCode::OK),
        // The kept readings only: no git process, nothing written.
        (
            "/api/git/identity",
            "/api/git/identity".to_owned(),
            StatusCode::OK,
        ),
        (
            "/api/git/identity",
            format!("/api/git/identity?project_id={}", project.id),
            StatusCode::OK,
        ),
        (
            "/api/projects/{id}",
            format!("/api/projects/{}", project.id),
            StatusCode::OK,
        ),
        (
            "/api/projects/{id}/dashboard",
            format!("/api/projects/{}/dashboard", project.id),
            StatusCode::OK,
        ),
        (
            "/api/projects/{id}/dashboard/csv",
            format!("/api/projects/{}/dashboard/csv", project.id),
            StatusCode::OK,
        ),
        (
            "/api/projects/{id}/dashboard/tiles",
            format!("/api/projects/{}/dashboard/tiles", project.id),
            StatusCode::OK,
        ),
        (
            "/api/projects/{id}/folders",
            format!("/api/projects/{}/folders", project.id),
            StatusCode::OK,
        ),
        (
            "/api/folders/{id}/branches",
            format!("/api/folders/{}/branches", project.linked_folders[0].id),
            StatusCode::OK,
        ),
        (
            "/api/projects/{id}/folders/{folder_id}/branches",
            format!(
                "/api/projects/{}/folders/{}/branches",
                project.id, project.linked_folders[0].id
            ),
            StatusCode::OK,
        ),
        (
            "/api/folders/{id}/preflight",
            format!("/api/folders/{}/preflight", project.linked_folders[0].id),
            StatusCode::OK,
        ),
        (
            "/api/projects/{id}/specs",
            format!("/api/projects/{}/specs", project.id),
            StatusCode::OK,
        ),
        (
            "/api/projects/{id}/triggers",
            format!("/api/projects/{}/triggers", project.id),
            StatusCode::OK,
        ),
        (
            "/api/triggers/{id}/runs",
            "/api/triggers/trg_missing/runs".to_owned(),
            StatusCode::NOT_FOUND,
        ),
        (
            "/api/specs/{id}",
            format!("/api/specs/{}", spec.spec.id),
            StatusCode::OK,
        ),
        (
            "/api/specs/{id}/versions/{a}/diff/{b}",
            format!("/api/specs/{}/versions/1/diff/1", spec.spec.id),
            StatusCode::OK,
        ),
        (
            "/api/specs/{id}/progress",
            format!("/api/specs/{}/progress", spec.spec.id),
            StatusCode::OK,
        ),
        (
            "/api/flow-templates",
            "/api/flow-templates".to_owned(),
            StatusCode::OK,
        ),
        (
            "/api/projects/{id}/flows",
            format!("/api/projects/{}/flows", project.id),
            StatusCode::OK,
        ),
        (
            "/api/projects/{id}/agent-overrides",
            format!("/api/projects/{}/agent-overrides", project.id),
            StatusCode::OK,
        ),
        (
            "/api/projects/{id}/art-direction",
            format!("/api/projects/{}/art-direction", project.id),
            StatusCode::OK,
        ),
        (
            "/api/projects/{id}/art-direction/references/{reference_id}/content",
            format!(
                "/api/projects/{}/art-direction/references/{}/content",
                project.id, art_ref_id
            ),
            StatusCode::OK,
        ),
        (
            "/api/projects/{id}/agents/{agent_id}/resolved",
            format!("/api/projects/{}/agents/{}/resolved", project.id, agent.id),
            StatusCode::OK,
        ),
        (
            "/api/projects/{id}/environment",
            format!("/api/projects/{}/environment", project.id),
            StatusCode::OK,
        ),
        (
            "/api/projects/{id}/environment/preview",
            format!("/api/projects/{}/environment/preview", project.id),
            StatusCode::OK,
        ),
        ("/api/agents", "/api/agents".to_owned(), StatusCode::OK),
        (
            "/api/agents/cards",
            "/api/agents/cards".to_owned(),
            StatusCode::OK,
        ),
        (
            "/api/agents/{id}",
            format!("/api/agents/{}", agent.id),
            StatusCode::OK,
        ),
        (
            "/api/agents/{id}/card",
            format!("/api/agents/{}/card", agent.id),
            StatusCode::OK,
        ),
        (
            "/api/agents/{id}/avatar",
            format!("/api/agents/{}/avatar", agent.id),
            StatusCode::NOT_FOUND,
        ),
        (
            "/api/agents/{id}/export",
            format!("/api/agents/{}/export", agent.id),
            StatusCode::OK,
        ),
        (
            "/api/agents/{id}/config-file",
            format!("/api/agents/{}/config-file", agent.id),
            StatusCode::OK,
        ),
        (
            "/api/agents/{id}/versions",
            format!("/api/agents/{}/versions", agent.id),
            StatusCode::OK,
        ),
        (
            "/api/agents/{id}/versions/{revision}",
            format!("/api/agents/{}/versions/1", agent.id),
            StatusCode::OK,
        ),
        (
            "/api/agents/{id}/versions/diff",
            format!("/api/agents/{}/versions/diff?from=1&to=1", agent.id),
            StatusCode::OK,
        ),
        (
            "/api/agents/{id}/code",
            format!("/api/agents/{}/code", custom_agent.id),
            StatusCode::OK,
        ),
        (
            "/api/agents/custom/helper/factory_agent.py",
            "/api/agents/custom/helper/factory_agent.py".to_owned(),
            StatusCode::OK,
        ),
        (
            "/api/agents/{id}/trials",
            format!("/api/agents/{}/trials?workspace_root={project_q}", agent.id),
            StatusCode::OK,
        ),
        (
            "/api/trials/{run_id}",
            format!("/api/trials/{}", started.run_id),
            StatusCode::OK,
        ),
        ("/api/settings", "/api/settings".to_owned(), StatusCode::OK),
        (
            "/api/environment/harnesses",
            "/api/environment/harnesses".to_owned(),
            StatusCode::OK,
        ),
        (
            "/api/settings/effective",
            format!("/api/settings/effective?project_id={}", project.id),
            StatusCode::OK,
        ),
        (
            "/api/settings/general",
            "/api/settings/general".to_owned(),
            StatusCode::OK,
        ),
        (
            "/api/settings/export",
            "/api/settings/export".to_owned(),
            StatusCode::OK,
        ),
        (
            "/api/settings/storage",
            "/api/settings/storage".to_owned(),
            StatusCode::OK,
        ),
        (
            "/api/recovery/banner",
            "/api/recovery/banner".to_owned(),
            StatusCode::OK,
        ),
        (
            "/api/settings/concurrency",
            "/api/settings/concurrency".to_owned(),
            StatusCode::OK,
        ),
        (
            "/api/settings/orchestrator",
            "/api/settings/orchestrator".to_owned(),
            StatusCode::OK,
        ),
        ("/api/catalog", "/api/catalog".to_owned(), StatusCode::OK),
        (
            "/api/fs/browse",
            format!("/api/fs/browse?path={browse_q}"),
            StatusCode::OK,
        ),
        (
            "/api/session-templates",
            "/api/session-templates".to_owned(),
            StatusCode::OK,
        ),
        (
            "/api/session-templates/{id}/export",
            "/api/session-templates/tpl_session_software_factory/export".to_owned(),
            StatusCode::OK,
        ),
        ("/api/sessions", "/api/sessions".to_owned(), StatusCode::OK),
        (
            "/api/sessions",
            "/api/sessions?top=true".to_owned(),
            StatusCode::OK,
        ),
        (
            "/api/sessions/{id}",
            format!("/api/sessions/{}", session.id),
            StatusCode::OK,
        ),
        (
            "/api/sessions/{id}/tree",
            format!("/api/sessions/{}/tree", session.id),
            StatusCode::OK,
        ),
        (
            "/api/sessions/{id}/pipeline",
            format!("/api/sessions/{}/pipeline", session.id),
            StatusCode::OK,
        ),
        (
            "/api/sessions/{id}/pipeline",
            "/api/sessions/ses_audit_child/pipeline".to_owned(),
            StatusCode::OK,
        ),
        (
            "/api/sessions/{id}/handovers",
            format!("/api/sessions/{}/handovers", session.id),
            StatusCode::OK,
        ),
        (
            "/api/sessions/{id}/handover",
            "/api/sessions/ses_audit_child/handover".to_owned(),
            StatusCode::OK,
        ),
        (
            "/api/sessions/{id}/cards/{card_id}/reviews",
            format!("/api/sessions/{}/cards/{}/reviews", session.id, card_id),
            StatusCode::OK,
        ),
        // A card with a comment: read and re-anchored read-only, no Git spawned, nothing written.
        (
            "/api/sessions/{id}/cards/{card_id}/comments",
            format!("/api/sessions/{}/cards/{}/comments", session.id, card_id),
            StatusCode::OK,
        ),
        (
            "/api/sessions/{id}/cards/{card_id}/advice",
            format!("/api/sessions/{}/cards/{}/advice", session.id, card_id),
            StatusCode::OK,
        ),
        (
            "/api/cards/{id}/test-results",
            format!("/api/cards/{card_id}/test-results"),
            StatusCode::OK,
        ),
        (
            "/api/sessions/{id}/cards/{card_id}/test-results",
            format!(
                "/api/sessions/{}/cards/{}/test-results",
                session.id, card_id
            ),
            StatusCode::OK,
        ),
        (
            "/api/sessions/{id}/test-results",
            format!("/api/sessions/{}/test-results", session.id),
            StatusCode::OK,
        ),
        (
            "/api/sessions/{id}/breakpoints/held",
            format!("/api/sessions/{}/breakpoints/held", session.id),
            StatusCode::OK,
        ),
        (
            "/api/sessions/{id}/dashboard",
            format!("/api/sessions/{}/dashboard", session.id),
            StatusCode::OK,
        ),
        (
            "/api/sessions/{id}/rounds",
            format!("/api/sessions/{}/rounds", session.id),
            StatusCode::OK,
        ),
        (
            "/api/dashboard/home-strip",
            "/api/dashboard/home-strip".to_owned(),
            StatusCode::OK,
        ),
        (
            "/api/dashboard",
            "/api/dashboard".to_owned(),
            StatusCode::OK,
        ),
        (
            "/api/dashboard.csv",
            "/api/dashboard.csv?preset=all_time".to_owned(),
            StatusCode::OK,
        ),
        (
            "/api/dashboard/recent",
            "/api/dashboard/recent?days=7".to_owned(),
            StatusCode::OK,
        ),
        (
            "/api/activity/calendar",
            "/api/activity/calendar?months=3".to_owned(),
            StatusCode::OK,
        ),
        (
            "/api/watch/active",
            "/api/watch/active".to_owned(),
            StatusCode::OK,
        ),
        (
            "/api/search",
            "/api/search?q=login".to_owned(),
            StatusCode::OK,
        ),
        (
            "/api/retention/recently-deleted",
            "/api/retention/recently-deleted".to_owned(),
            StatusCode::OK,
        ),
        (
            "/api/usage",
            "/api/usage?group_by=agent".to_owned(),
            StatusCode::OK,
        ),
        (
            "/api/projects/{id}/context-files",
            format!("/api/projects/{}/context-files", project.id),
            StatusCode::OK,
        ),
        ("/api/runs", "/api/runs?limit=5".to_owned(), StatusCode::OK),
        (
            "/api/events",
            format!("/api/events?project_id={}", project.id),
            StatusCode::OK,
        ),
        (
            "/api/activity/calendar/{day_iso}",
            format!(
                "/api/activity/calendar/{}",
                flow_engine::activity_calendar::day_iso(
                    flow_contracts::now_utc_ms().div_euclid(86_400_000)
                )
            ),
            StatusCode::OK,
        ),
        (
            "/api/sessions/{id}/summary",
            format!("/api/sessions/{}/summary", session.id),
            StatusCode::OK,
        ),
        (
            "/api/sessions/compare",
            format!("/api/sessions/compare?left={0}&right={0}", session.id),
            StatusCode::BAD_REQUEST,
        ),
        (
            "/api/sessions/{id}/turn-line",
            format!("/api/sessions/{}/turn-line", session.id),
            StatusCode::OK,
        ),
        (
            "/api/sessions/{id}/timeline",
            format!("/api/sessions/{}/timeline", session.id),
            StatusCode::OK,
        ),
        (
            "/api/sessions/{id}/code-nodes",
            format!("/api/sessions/{}/code-nodes", session.id),
            StatusCode::OK,
        ),
        (
            "/api/sessions/{id}/usage",
            format!("/api/sessions/{}/usage", session.id),
            StatusCode::OK,
        ),
        (
            "/api/sessions/{id}/replay",
            format!("/api/sessions/{}/replay", session.id),
            StatusCode::OK,
        ),
        (
            "/api/cards/{id}/timeline",
            format!("/api/cards/{card_id}/timeline"),
            StatusCode::OK,
        ),
        (
            "/api/sessions/{id}/deliveries",
            format!("/api/sessions/{}/deliveries", session.id),
            StatusCode::OK,
        ),
        (
            "/api/sessions/{id}/delivery-status",
            format!("/api/sessions/{}/delivery-status", session.id),
            StatusCode::OK,
        ),
        (
            "/api/sessions/{id}/documents",
            format!("/api/sessions/{}/documents", session.id),
            StatusCode::OK,
        ),
        (
            "/api/sessions/{id}/change-sets",
            format!("/api/sessions/{}/change-sets", session.id),
            StatusCode::OK,
        ),
        (
            "/api/sessions/{id}/change-sets/{change_set_id}/diff",
            format!("/api/sessions/{}/change-sets/chs_none/diff", session.id),
            StatusCode::NOT_FOUND,
        ),
        // An unknown card is answered before anything else is read; more lines of a file are a
        // POST (CHANGES-06).
        (
            "/api/sessions/{id}/cards/{card_id}/diff",
            format!("/api/sessions/{}/cards/crd_none/diff", session.id),
            StatusCode::NOT_FOUND,
        ),
        (
            "/api/sessions/{id}/cards/{card_id}/diff/raw",
            format!(
                "/api/sessions/{}/cards/crd_none/diff/raw?path=a&commit=b",
                session.id
            ),
            StatusCode::NOT_FOUND,
        ),
        (
            "/api/sessions/{id}/plan",
            format!("/api/sessions/{}/plan", session.id),
            StatusCode::OK,
        ),
        (
            "/api/sessions/{id}/estimate",
            format!("/api/sessions/{}/estimate", session.id),
            StatusCode::OK,
        ),
        (
            "/api/sessions/{id}/routes",
            format!("/api/sessions/{}/routes?folder=fld_x", session.id),
            StatusCode::OK,
        ),
        (
            "/api/sessions/{id}/turns/{turn_id}",
            format!("/api/sessions/{}/turns/trn_missing", session.id),
            StatusCode::NOT_FOUND,
        ),
        (
            "/api/sessions/{id}/turns/{turn_id}/comments",
            format!("/api/sessions/{}/turns/trn_x/comments?round=1", session.id),
            StatusCode::OK,
        ),
        (
            "/api/sessions/{id}/ws",
            format!("/api/sessions/{}/ws", session.id),
            StatusCode::BAD_REQUEST,
        ),
        (
            "/ws/sessions/{id}",
            format!("/ws/sessions/{}", session.id),
            StatusCode::BAD_REQUEST,
        ),
        (
            "/ws/global",
            "/ws/global".to_owned(),
            StatusCode::BAD_REQUEST,
        ),
        (
            "/ws/invocations/{id}",
            "/ws/invocations/inv_missing".to_owned(),
            StatusCode::BAD_REQUEST,
        ),
        (
            "/api/artifacts",
            format!("/api/artifacts?session_id={}", session.id),
            StatusCode::OK,
        ),
        (
            "/api/artifacts/{id}/content",
            "/api/artifacts/art_missing/content".to_owned(),
            StatusCode::NOT_FOUND,
        ),
        // The default thread is listed, and its messages read, before it is stored.
        (
            "/api/sessions/{id}/chats",
            format!("/api/sessions/{}/chats", session.id),
            StatusCode::OK,
        ),
        (
            "/api/sessions/{id}/cost-limit",
            format!("/api/sessions/{}/cost-limit", session.id),
            StatusCode::OK,
        ),
        (
            "/api/chats/{id}/messages",
            format!("/api/chats/{DEFAULT_CHAT_ID_PREFIX}{}/messages", session.id),
            StatusCode::OK,
        ),
        (
            "/api/sessions/{id}/questions",
            format!("/api/sessions/{}/questions", session.id),
            StatusCode::OK,
        ),
        (
            "/api/sessions/{id}/cards/{card_id}/questions",
            format!("/api/sessions/{}/cards/{}/questions", session.id, card_id),
            StatusCode::OK,
        ),
        (
            "/api/sessions/{id}/decisions",
            format!("/api/sessions/{}/decisions", session.id),
            StatusCode::OK,
        ),
        (
            "/api/projects/{id}/invocations",
            format!("/api/projects/{}/invocations", project.id),
            StatusCode::OK,
        ),
        (
            "/api/invocations/{id}",
            "/api/invocations/inv_missing".to_owned(),
            StatusCode::NOT_FOUND,
        ),
        (
            "/api/runs/{id}/invocations",
            format!("/api/runs/{}/invocations", started.run_id),
            StatusCode::OK,
        ),
        (
            "/api/sessions/{id}/invocations",
            format!("/api/sessions/{}/invocations", session.id),
            StatusCode::OK,
        ),
        (
            "/api/sessions/{id}/invocations/running",
            format!("/api/sessions/{}/invocations/running", session.id),
            StatusCode::OK,
        ),
        ("/api/limits", "/api/limits".to_owned(), StatusCode::OK),
        ("/api/plans", "/api/plans".to_owned(), StatusCode::OK),
        (
            "/api/plans/prices",
            "/api/plans/prices".to_owned(),
            StatusCode::OK,
        ),
        (
            "/api/plans/worth",
            "/api/plans/worth?from_utc_ms=0&to_utc_ms=2678400000".to_owned(),
            StatusCode::OK,
        ),
        ("/api/plugins", "/api/plugins".to_owned(), StatusCode::OK),
        (
            "/api/plugins/{id}/data/{*path}",
            format!(
                "/api/plugins/echo-plugin/data/views/a.json?project_id={}",
                project.id
            ),
            StatusCode::OK,
        ),
        (
            "/api/plugins/{id}/traces",
            format!("/api/plugins/echo-plugin/traces?project_id={}", project.id),
            StatusCode::OK,
        ),
        (
            "/api/plugins/scopes",
            format!("/api/plugins/scopes?project_id={}", project.id),
            StatusCode::OK,
        ),
        (
            "/api/plugins/{id}/data-usage",
            "/api/plugins/fixture-notes/data-usage".to_owned(),
            StatusCode::OK,
        ),
        (
            "/api/plugins/{id}/grants",
            format!("/api/plugins/echo-plugin/grants?project_id={}", project.id),
            StatusCode::OK,
        ),
        (
            "/api/plugins/{id}/run-batches",
            format!(
                "/api/plugins/echo-plugin/run-batches?project_id={}",
                project.id
            ),
            StatusCode::OK,
        ),
        (
            "/api/plugin-run-batches",
            format!("/api/plugin-run-batches?project_id={}", project.id),
            StatusCode::OK,
        ),
        (
            "/api/plugins/{id}/run-batches/{batch}",
            format!(
                "/api/plugins/echo-plugin/run-batches/prb_missing?project_id={}",
                project.id
            ),
            StatusCode::NOT_FOUND,
        ),
        (
            "/api/plugins/{id}/run-batches/{batch}/output",
            format!(
                "/api/plugins/echo-plugin/run-batches/prb_missing/output?project_id={}&key=a",
                project.id
            ),
            StatusCode::NOT_FOUND,
        ),
        (
            "/api/plugins/{id}/run-batches/{batch}/ws",
            format!(
                "/api/plugins/echo-plugin/run-batches/prb_missing/ws?project_id={}",
                project.id
            ),
            StatusCode::BAD_REQUEST,
        ),
        (
            "/api/plugins/{id}/proposals",
            format!(
                "/api/plugins/echo-plugin/proposals?project_id={}",
                project.id
            ),
            StatusCode::OK,
        ),
        (
            "/api/plugin-proposals",
            format!("/api/plugin-proposals?project_id={}", project.id),
            StatusCode::OK,
        ),
        (
            "/api/invocations/{id}/tool-calls",
            "/api/invocations/inv_missing/tool-calls".to_owned(),
            StatusCode::OK,
        ),
        (
            "/api/invocations/{id}/inside",
            "/api/invocations/inv_missing/inside".to_owned(),
            StatusCode::NOT_FOUND,
        ),
        (
            "/api/invocations/{id}/prompt-parts",
            "/api/invocations/inv_missing/prompt-parts".to_owned(),
            StatusCode::NOT_FOUND,
        ),
        (
            "/api/runs/{id}/prompt-parts",
            "/api/runs/run_missing/prompt-parts?node_id=dev".to_owned(),
            StatusCode::NOT_FOUND,
        ),
        (
            "/api/prompt-parts/summary",
            "/api/prompt-parts/summary?days=7".to_owned(),
            StatusCode::OK,
        ),
        (
            "/api/sub-runs/{id}",
            "/api/sub-runs/sub_missing".to_owned(),
            StatusCode::NOT_FOUND,
        ),
        (
            "/api/conversations",
            format!(
                "/api/conversations?session_id={}&turn_id=turn_x",
                session.id
            ),
            StatusCode::OK,
        ),
        (
            "/api/attention",
            "/api/attention".to_owned(),
            StatusCode::OK,
        ),
        (
            "/api/deleted-items",
            "/api/deleted-items".to_owned(),
            StatusCode::OK,
        ),
        (
            "/api/disclaimer",
            "/api/disclaimer".to_owned(),
            StatusCode::OK,
        ),
        (
            "/api/storage/usage",
            "/api/storage/usage".to_owned(),
            StatusCode::OK,
        ),
        (
            "/api/definition-updates",
            "/api/definition-updates".to_owned(),
            StatusCode::OK,
        ),
        (
            "/api/library/sources",
            "/api/library/sources".to_owned(),
            StatusCode::OK,
        ),
        (
            "/api/library/local-mcp",
            "/api/library/local-mcp".to_owned(),
            StatusCode::OK,
        ),
        (
            "/api/asset-templates",
            "/api/asset-templates".to_owned(),
            StatusCode::OK,
        ),
        (
            "/api/sessions/{id}/picture-requests",
            format!("/api/sessions/{}/picture-requests", session.id),
            StatusCode::OK,
        ),
        (
            "/api/sessions/{id}/picture-requests/{request_id}",
            format!(
                "/api/sessions/{}/picture-requests/{}",
                session.id, picture.id
            ),
            StatusCode::OK,
        ),
        (
            "/api/sessions/{id}/picture-requests/{request_id}/watched/{name}",
            format!(
                "/api/sessions/{}/picture-requests/{}/watched/fox.png",
                session.id, picture.id
            ),
            StatusCode::OK,
        ),
        (
            "/api/sessions/{id}/assets",
            format!("/api/sessions/{}/assets", session.id),
            StatusCode::OK,
        ),
        (
            "/api/sessions/{id}/assets",
            format!("/api/sessions/{}/assets?tree=true", session.id),
            StatusCode::OK,
        ),
        (
            "/api/sessions/{id}/assets/report-manifest",
            format!("/api/sessions/{}/assets/report-manifest", session.id),
            StatusCode::OK,
        ),
        (
            "/api/sessions/{id}/assets/{asset_id}",
            format!("/api/sessions/{}/assets/{catalog_id}", session.id),
            StatusCode::OK,
        ),
        (
            "/api/sessions/{id}/assets/{asset_id}/diff-pair",
            format!("/api/sessions/{}/assets/{catalog_id}/diff-pair", session.id),
            StatusCode::OK,
        ),
        (
            "/api/sessions/{id}/assets/{asset_id}/content",
            format!("/api/sessions/{}/assets/{catalog_id}/content", session.id),
            StatusCode::OK,
        ),
        (
            "/api/sessions/{id}/assets/{asset_id}/scene/{*path}",
            format!(
                "/api/sessions/{}/assets/{scene_id}/scene/index.html",
                session.id
            ),
            StatusCode::OK,
        ),
        (
            "/api/library/items",
            "/api/library/items".to_owned(),
            StatusCode::OK,
        ),
        (
            "/api/library/items/{id}",
            "/api/library/items/nonexistent_item".to_owned(),
            StatusCode::NOT_FOUND,
        ),
        (
            "/api/builder/chats",
            format!("/api/builder/chats?project_id={}", project.id),
            StatusCode::OK,
        ),
        (
            "/api/builder/chats/{id}",
            format!("/api/builder/chats/{bchat_id}"),
            StatusCode::OK,
        ),
        (
            "/api/builder/chats/{id}/ws",
            format!("/api/builder/chats/{bchat_id}/ws"),
            StatusCode::BAD_REQUEST,
        ),
        (
            "/api/builder/drafts/{id}",
            format!("/api/builder/drafts/{bdraft_id}"),
            StatusCode::OK,
        ),
        (
            "/api/builder/drafts/{id}/save-preview",
            format!("/api/builder/drafts/{bdraft_id}/save-preview"),
            StatusCode::OK,
        ),
        ("/api/previews", "/api/previews".to_owned(), StatusCode::OK),
        (
            "/api/previews/{id}/logs",
            "/api/previews/prv_missing/logs".to_owned(),
            StatusCode::NOT_FOUND,
        ),
        ("/api/themes", "/api/themes".to_owned(), StatusCode::OK),
        (
            "/api/themes/{id}",
            "/api/themes/sentinel".to_owned(),
            StatusCode::OK,
        ),
        (
            "/api/themes/{id}/compiled",
            "/api/themes/sentinel/compiled".to_owned(),
            StatusCode::OK,
        ),
        (
            "/api/themes/{id}/assets/{file}",
            format!("/api/themes/sentinel/assets/{sentinel_tile_hash}.png"),
            StatusCode::OK,
        ),
        (
            "/api/themes/{id}/raw/{file}",
            format!("/api/themes/raw_audit/raw/{raw_css_hash}.css"),
            StatusCode::OK,
        ),
        (
            "/api/languages",
            "/api/languages".to_owned(),
            StatusCode::OK,
        ),
        (
            "/api/languages/{tag}",
            "/api/languages/es".to_owned(),
            StatusCode::NOT_FOUND,
        ),
        (
            "/api/languages/{tag}/catalog",
            "/api/languages/es/catalog".to_owned(),
            StatusCode::NOT_FOUND,
        ),
    ];

    let covered: BTreeSet<String> = cases.iter().map(|(p, _, _)| (*p).to_owned()).collect();
    assert_eq!(
        covered,
        discover_source_get_routes()?,
        "every daemon GET route must be listed"
    );
    for (pattern, uri, expected) in &cases {
        let (status, _) = send_raw(&daemon, Method::GET, uri, None).await?;
        assert_eq!(status, *expected, "GET {pattern} ({uri})");
    }

    let (comments_st, listed_comments): (_, Vec<ReviewComment>) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/sessions/{}/cards/{}/comments", session.id, card_id),
        None,
    )
    .await?;
    assert_eq!(comments_st, StatusCode::OK);
    assert_eq!(listed_comments.len(), 1);
    assert_eq!(listed_comments[0].id, seeded_comment.id);

    let claude_def: HarnessDefinitionFile = serde_json::from_str(&std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../definitions/harnesses/ClaudeCode.json"),
    )?)?;
    let hermes_def: HarnessDefinitionFile = serde_json::from_str(&std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../definitions/harnesses/Hermes.json"),
    )?)?;
    assert!(!hermes_def.models.is_empty());

    let (get_harnesses_st, get_harnesses): (_, Vec<HarnessOverview>) =
        send_json(&daemon, Method::GET, "/api/harnesses", None).await?;
    assert_eq!(get_harnesses_st, StatusCode::OK);
    let claude_on_get = get_harnesses
        .iter()
        .find(|h| h.descriptor.harness_id.as_str() == "ClaudeCode")
        .ok_or("missing ClaudeCode on GET /api/harnesses")?;
    assert!(claude_on_get.detection.installed);
    assert_eq!(claude_on_get.descriptor.models, claude_def.models);
    let hermes_on_get = get_harnesses
        .iter()
        .find(|h| h.descriptor.harness_id.as_str() == "Hermes")
        .ok_or("missing Hermes on GET /api/harnesses")?;
    assert_eq!(hermes_on_get.descriptor.models, hermes_def.models);

    let (removed_get_st, _) = send_raw(&daemon, Method::GET, "/api/providers", None).await?;
    assert_eq!(removed_get_st, StatusCode::NOT_FOUND);
    let (removed_post_st, _) =
        send_raw(&daemon, Method::POST, "/api/providers/refresh", None).await?;
    assert_eq!(removed_post_st, StatusCode::NOT_FOUND);

    assert_eq!(
        snapshot_tree(&browse_dir)?,
        before_browse,
        "GET touched browse_dir"
    );
    let after_project: BTreeMap<_, _> = snapshot_tree(&project_dir)?
        .into_iter()
        .filter(|(rel, _)| !is_workspace_open_handle_sidecar(rel))
        .collect();
    let expected_project: BTreeMap<_, _> = before_project
        .into_iter()
        .filter(|(rel, _)| !is_workspace_open_handle_sidecar(rel))
        .collect();
    assert_eq!(after_project, expected_project, "GET touched project_dir");
    let warm_before_project = snapshot_tree(&project_dir)?;
    for (pattern, uri, expected) in &cases {
        let (status, _) = send_raw(&daemon, Method::GET, uri, None).await?;
        assert_eq!(status, *expected, "warm GET {pattern} ({uri})");
    }
    assert_eq!(
        snapshot_tree(&project_dir)?,
        warm_before_project,
        "warm GET touched project_dir"
    );
    assert_eq!(
        snapshot_tree(&data_dir)?,
        before_data,
        "GET wrote to data_dir"
    );
    assert_eq!(
        detect_calls.load(Ordering::SeqCst),
        0,
        "GET triggered provider detection"
    );
    if let Some(ref spy_log) = spy_log_opt {
        assert!(
            !spy_log.exists(),
            "GET spawned subprocess(es): {:?}",
            std::fs::read_to_string(spy_log)
        );
    }

    let WorkspaceLookup::Open(project_store) =
        daemon.state().workspaces.lookup(&project.root_path).await?
    else {
        return Err("expected project workspace store to be open after GET audit".into());
    };
    let stale_lease_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM worktree_leases WHERE id = 'lease_stale'")
            .fetch_one(project_store.db().pool())
            .await?;
    assert_eq!(
        stale_lease_count, 1,
        "GET routes must not prune expired worktree leases"
    );
    assert!(
        !project_store.is_writable(),
        "GET routes must open existing workspace stores read-only"
    );
    let stored_comments = project_store
        .db()
        .list_review_comments(&session.id, &card_id)
        .await?;
    assert_eq!(stored_comments.len(), 1);
    assert_eq!(stored_comments[0].id, seeded_comment.id);
    assert_eq!(
        stored_comments[0].anchor_status,
        ReviewCommentAnchorStatus::Anchored
    );
    assert!(
        !project_paths.root.join(LOCK_OWNER_FILE_NAME).exists(),
        "GET routes must not create a workspace lock owner file"
    );
    drop(acquire_dir_lock(&project_paths.root)?);

    // Both estimate GETs again, cold and warm, for a project that has a binding row of the flow
    // they read: they change nothing in the store or the data folder and start no process.
    drop(project_store);
    daemon.state().workspaces.close_all().await;
    let seed_db = WorkspaceDb::connect(&project_paths.store_db).await?;
    let binding = ProjectFlowBinding {
        project_id: project.id.clone(),
        flow_template_id: FlowTemplateId::new("flw_get_audit"),
        slot_assignments: HashMap::from([("in_1".to_owned(), agent.id.clone())]),
        updated_at_utc_ms: 1,
    };
    seed_db.upsert_project_flow_binding(&binding).await?;
    seed_db.pool().close().await;
    drop(seed_db);
    let unsidecared = |tree: BTreeMap<PathBuf, _>| -> BTreeMap<_, _> {
        (tree.into_iter())
            .filter(|(rel, _)| !is_workspace_open_handle_sidecar(rel))
            .collect()
    };
    let (before_data, before_project) = (
        snapshot_tree(&data_dir)?,
        unsidecared(snapshot_tree(&project_dir)?),
    );
    let estimates: Vec<_> = (cases.iter())
        .filter(|(pattern, _, _)| pattern.ends_with("estimate"))
        .collect();
    assert_eq!(estimates.len(), 2);
    for (pattern, uri, expected) in estimates.iter().chain(&estimates) {
        let (status, _) = send_raw(&daemon, Method::GET, uri, None).await?;
        assert_eq!(status, *expected, "bound GET {pattern} ({uri})");
    }
    assert_eq!(
        (
            snapshot_tree(&data_dir)?,
            unsidecared(snapshot_tree(&project_dir)?)
        ),
        (before_data, before_project),
        "an estimate GET of a bound project wrote"
    );
    assert_eq!(detect_calls.load(Ordering::SeqCst), 0);
    if let Some(ref spy_log) = spy_log_opt {
        assert!(!spy_log.exists(), "{:?}", std::fs::read_to_string(spy_log));
    }
    let WorkspaceLookup::Open(project_store) =
        daemon.state().workspaces.lookup(&project.root_path).await?
    else {
        return Err("expected the bound project's store to be open".into());
    };
    assert!(!project_store.is_writable());
    assert_eq!(
        project_store
            .db()
            .get_project_flow_bindings(&project.id)
            .await?,
        [binding]
    );
    drop(project_store);

    // POST counterparts check writability and refresh providers explicitly.
    let (st, checked): (_, CheckDirectoryResponse) = send_json(
        &daemon,
        Method::POST,
        "/api/fs/check",
        Some(serde_json::to_value(CheckDirectoryRequest {
            path: browse_dir.clone(),
        })?),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert!(checked.is_writable_on_disk);
    let (st, refreshed): (_, Vec<HarnessOverview>) =
        send_json(&daemon, Method::POST, "/api/harnesses/refresh", None).await?;
    assert_eq!(
        (st, refreshed.len(), detect_calls.load(Ordering::SeqCst)),
        (StatusCode::OK, 6, 1)
    );
    let claude_on_refresh = refreshed
        .iter()
        .find(|h| h.descriptor.harness_id.as_str() == "ClaudeCode")
        .ok_or("missing ClaudeCode on POST /api/harnesses/refresh")?;
    assert!(claude_on_refresh.detection.installed);
    assert_eq!(claude_on_refresh.descriptor.models, claude_def.models);
    let (st, cached): (_, Vec<HarnessOverview>) =
        send_json(&daemon, Method::GET, "/api/harnesses", None).await?;
    assert_eq!(
        (st, cached, detect_calls.load(Ordering::SeqCst)),
        (StatusCode::OK, refreshed, 1)
    );

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn legacy_schema_store_is_unavailable_and_byte_identical_on_get_until_write_upgrades()
-> TestResult {
    use sqlx::{SqlitePool, sqlite::SqliteConnectOptions};

    let tmp = TempDir::new()?;
    let (data_dir, legacy_ws) = (tmp.path().join("data"), tmp.path().join("legacy-ws"));
    tokio::fs::create_dir_all(&legacy_ws).await?;
    let detector = Arc::new(CountingDetector {
        // Searches no folder: never the real CLIs on the test process's PATH.
        inner: HostCliProviderDetector::with_options(Some(Vec::new()), Duration::from_secs(1)),
        calls: Arc::new(AtomicUsize::new(0)),
    });
    let cfg = DaemonConfig {
        data_dir: data_dir.clone(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };

    let daemon = start_daemon_with_detector(
        support::accepted(cfg.clone()),
        Arc::<CountingDetector>::clone(&detector),
    )
    .await?;
    let (st, proj): (_, Project) = send_json(
        &daemon,
        Method::POST,
        "/api/projects",
        Some(json!({ "name": "Legacy", "description": "", "root_path": legacy_ws })),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);
    daemon.shutdown().await;

    // Replace store.db with an older schema (missing `events`, `result_branches_json`, and old node_runs PK).
    let paths = WorkspacePaths::of(&proj.root_path);
    for file in [
        &paths.store_db,
        &paths.root.join("store.db-wal"),
        &paths.root.join("store.db-shm"),
        &paths.root.join(LOCK_OWNER_FILE_NAME),
    ] {
        let _ = tokio::fs::remove_file(file).await;
    }
    let legacy_pool = SqlitePool::connect_with(
        SqliteConnectOptions::new()
            .filename(&paths.store_db)
            .create_if_missing(true),
    )
    .await?;
    sqlx::raw_sql(
        "CREATE TABLE runs (id TEXT PRIMARY KEY, flow_id TEXT NOT NULL, flow_snapshot_json TEXT NOT NULL, \
         status TEXT NOT NULL, started_at_ms INTEGER NOT NULL, finished_at_ms INTEGER, \
         input_tokens INTEGER NOT NULL DEFAULT 0, output_tokens INTEGER NOT NULL DEFAULT 0, error TEXT); \
         CREATE TABLE node_runs (run_id TEXT NOT NULL, node_id TEXT NOT NULL, status TEXT NOT NULL, \
         iteration INTEGER NOT NULL, input_tokens INTEGER NOT NULL DEFAULT 0, output_tokens INTEGER NOT NULL DEFAULT 0, \
         quota_json TEXT NOT NULL, break_reason_json TEXT, outputs_json TEXT NOT NULL, log_asset_json TEXT, \
         error TEXT, PRIMARY KEY (run_id, node_id));",
    ).execute(&legacy_pool).await?;
    legacy_pool.close().await;
    let before_bytes = std::fs::read(&paths.store_db)?;

    // The start-up upgrade of older stores skips a folder whose lock another process holds.
    let held = acquire_dir_lock(&paths.root)?;
    let restarted = start_daemon_with_detector(support::accepted(cfg), detector).await?;
    restarted.boot_upgrades_done().await;
    held.release();
    let (p_st, fetched): (_, Project) = send_json(
        &restarted,
        Method::GET,
        &format!("/api/projects/{}", proj.id),
        None,
    )
    .await?;
    assert_eq!((p_st, fetched.available), (StatusCode::OK, Some(false)));
    let (sp_st, sp_err): (_, ApiErrorEnvelope) = send_json(
        &restarted,
        Method::GET,
        &format!("/api/projects/{}/specs", proj.id),
        None,
    )
    .await?;
    assert_eq!(sp_st, StatusCode::CONFLICT);
    assert!(
        sp_err
            .fields
            .iter()
            .any(|f| f.code == "workspace_unavailable")
    );
    assert_eq!(
        std::fs::read(&paths.store_db)?,
        before_bytes,
        "GET modified older-schema store.db"
    );
    assert!(!paths.root.join(LOCK_OWNER_FILE_NAME).exists());
    drop(acquire_dir_lock(&paths.root)?);

    // First write open acquires the lock and upgrades the schema in place.
    let (create_st, _): (_, ProjectSpecDetail) = send_json(
        &restarted,
        Method::POST,
        &format!("/api/projects/{}/specs", proj.id),
        Some(json!({ "title": "Upgraded", "markdown_body": "# OK" })),
    )
    .await?;
    assert_eq!(create_st, StatusCode::CREATED);
    assert!(paths.root.join(LOCK_OWNER_FILE_NAME).is_file());
    let (_, after_upgrade): (_, Project) = send_json(
        &restarted,
        Method::GET,
        &format!("/api/projects/{}", proj.id),
        None,
    )
    .await?;
    assert_eq!(after_upgrade.available, Some(true));

    restarted.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn older_schema_store_preserves_project_record_on_patch_and_upgrades_on_write_searches()
-> TestResult {
    use flow_contracts::HarnessId;
    use sqlx::{SqlitePool, sqlite::SqliteConnectOptions};

    struct InstalledHermesDetector;
    #[async_trait]
    impl CliProviderDetector for InstalledHermesDetector {
        async fn detect(&self) -> Vec<HarnessDetection> {
            vec![HarnessDetection {
                harness_id: HarnessId::from("Hermes"),
                installed: true,
                version: Some("1.0.0-test".to_owned()),
                resolved_path: Some(PathBuf::from("/usr/bin/true")),
                login: LoginState::Unknown,
                checked_versions: None,
                checked_version_notice: None,
            }]
        }
    }

    let tmp = TempDir::new()?;
    let (data_dir, ws_dir, extra_dir) = (
        tmp.path().join("data"),
        tmp.path().join("ws-older"),
        tmp.path().join("extra-folder"),
    );
    tokio::fs::create_dir_all(&ws_dir).await?;
    tokio::fs::create_dir_all(&extra_dir).await?;
    let detector: Arc<dyn CliProviderDetector> = Arc::new(InstalledHermesDetector);
    let cfg = DaemonConfig {
        data_dir,
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };

    let daemon =
        start_daemon_with_detector(support::accepted(cfg.clone()), Arc::clone(&detector)).await?;
    let (_, proj): (_, Project) = send_json(
        &daemon, Method::POST, "/api/projects",
        Some(json!({ "name": "Orig", "description": "Keep this desc", "root_path": ws_dir, "asset_output_subdir": "artifacts" })),
    ).await?;
    let (_, proj): (_, Project) = send_json(
        &daemon, Method::PATCH, &format!("/api/projects/{}", proj.id),
        Some(json!({
            "core_instruction": "Custom core instruction",
            "linked_folders": [
                { "id": proj.linked_folders[0].id, "path": proj.root_path, "label": "Root", "is_primary_output": true, "access": "ReadWrite", "description": "primary" },
                { "path": extra_dir, "label": "Docs", "is_primary_output": false, "access": "ReadOnly", "description": "docs" }
            ]
        })),
    ).await?;
    let (_, spec): (_, ProjectSpecDetail) = send_json(
        &daemon,
        Method::POST,
        &format!("/api/projects/{}/specs", proj.id),
        Some(json!({ "title": "Spec 1", "markdown_body": "# Body" })),
    )
    .await?;
    let (_, ses): (_, Session) = send_json(
        &daemon, Method::POST, "/api/sessions",
        Some(json!({ "project_id": proj.id, "title": "Ses 1", "brief": "B", "yolo_enabled": false, "turns": [] })),
    ).await?;
    let (_, agt): (_, AgentProfile) = send_json(
        &daemon, Method::POST, "/api/agents",
        Some(json!({
            "project_id": proj.id, "name": "Scoped", "role": "Dev",
            "runtime": { "runtime_kind": "cli_harness", "provider": "Hermes", "model": "hermes-default", "system_prompt": "", "main_prompt": "ok", "tools": { "read": true, "edit": false, "shell": false, "web": false, "library_item_ids": [] } },
            "output_contract": { "kind": "any" }, "budgets": { "timeout_secs": 30 }
        })),
    ).await?;
    daemon.shutdown().await;

    let store_db = WorkspacePaths::of(&proj.root_path).store_db;
    let reset_user_version = |path: PathBuf| async move {
        let pool = SqlitePool::connect_with(SqliteConnectOptions::new().filename(&path)).await?;
        sqlx::query("PRAGMA user_version = 0")
            .execute(&pool)
            .await?;
        pool.close().await;
        Ok::<(), sqlx::Error>(())
    };
    reset_user_version(store_db.clone()).await?;
    let before_bytes = std::fs::read(&store_db)?;

    // All tables exist, user_version == 0 -> GET reports unavailable and leaves store.db
    // byte-identical. The start-up upgrade of older stores skips it while its lock is held.
    let held = acquire_dir_lock(&WorkspacePaths::of(&proj.root_path).root)?;
    let daemon2 = start_daemon_with_detector(support::accepted(cfg), detector).await?;
    daemon2.boot_upgrades_done().await;
    let (_, fetched): (_, Project) = send_json(
        &daemon2,
        Method::GET,
        &format!("/api/projects/{}", proj.id),
        None,
    )
    .await?;
    assert_eq!(fetched.available, Some(false));
    assert_eq!(std::fs::read(&store_db)?, before_bytes);
    held.release();

    // PATCH /api/projects/{id} opens for write first, upgrades, and preserves existing fields.
    let (patch_st, patched): (_, Project) = send_json(
        &daemon2,
        Method::PATCH,
        &format!("/api/projects/{}", proj.id),
        Some(json!({ "name": "Renamed" })),
    )
    .await?;
    assert_eq!(patch_st, StatusCode::OK);
    assert_eq!(patched.name, "Renamed");
    assert_eq!(patched.description, "Keep this desc");
    assert_eq!(patched.core_instruction, "Custom core instruction");
    assert_eq!(patched.asset_output_subdir, "artifacts");
    assert_eq!(patched.linked_folders.len(), 2);

    // Write searches (spec, session, agent update/delete) also upgrade an outdated store instead of 409.
    for (method, uri, body, expected_st) in [
        (
            Method::PATCH,
            format!("/api/specs/{}", spec.spec.id),
            Some(json!({ "title": "Spec 2" })),
            StatusCode::OK,
        ),
        (
            Method::PATCH,
            format!("/api/sessions/{}", ses.id),
            Some(json!({ "title": "Ses 2" })),
            StatusCode::OK,
        ),
        (
            Method::PUT,
            format!("/api/agents/{}", agt.id),
            Some(json!({
                "name": "Scoped 2", "role": "Dev",
                "runtime": { "runtime_kind": "cli_harness", "provider": "Hermes", "model": "hermes-default", "system_prompt": "", "main_prompt": "ok", "tools": { "read": true, "edit": false, "shell": false, "web": false, "library_item_ids": [] } },
                "output_contract": { "kind": "any" }, "budgets": { "timeout_secs": 30 }
            })),
            StatusCode::OK,
        ),
        (
            Method::DELETE,
            format!("/api/agents/{}", agt.id),
            None,
            StatusCode::NO_CONTENT,
        ),
    ] {
        daemon2.state().workspaces.close_all().await;
        reset_user_version(store_db.clone()).await?;
        let (st, _) = send_raw(&daemon2, method, &uri, body).await?;
        assert_eq!(st, expected_st, "{uri}");
    }

    daemon2.shutdown().await;
    Ok(())
}
