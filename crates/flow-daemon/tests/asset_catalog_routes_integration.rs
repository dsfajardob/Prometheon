//! ASSETPATH-04F: the read-only routes of a session's collected files on a daemon that finds no
//! CLI: the list in pages, one file with its versions, its try and its scene, whether the folder
//! still holds it, and its bytes with headers that let nothing run.

#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

mod support;

use std::path::PathBuf;

use axum::{
    body::{Body, to_bytes},
    http::{HeaderMap, Method, Request, StatusCode, header},
};
use flow_contracts::{
    AgentId, AssetCatalogRecord, AssetDetailResponse, AssetHandle, AssetInProject, AssetKind,
    AssetMadeBy, AssetSource, AssetStore, Blake3Hash, NodeId, RunId, SceneFile, SceneManifest,
    SessionAssetsResponse, SessionId, TurnId,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon,
    asset_catalog_db::{CollectedFile, CollectedNodeRun},
    asset_tries_db::NewAssetTry,
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";

struct Http {
    tmp: TempDir,
    daemon: RunningDaemon,
    root: PathBuf,
    folder_id: String,
    project_id: String,
    sid: SessionId,
}

async fn boot() -> TestResult<Http> {
    let tmp = TempDir::new()?;
    let dir = tmp.path().join("proj");
    std::fs::create_dir_all(&dir)?;
    let daemon = support::start_daemon_without_clis(support::accepted(DaemonConfig {
        data_dir: tmp.path().join("data"),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    }))
    .await?;
    let body = json!({ "name": "Assets", "description": "", "root_path": dir });
    let project: Value = post(&daemon, "/api/projects", body).await?;
    let root = PathBuf::from(project["root_path"].as_str().ok_or("no root")?);
    let folder_id = project["linked_folders"][0]["id"]
        .as_str()
        .ok_or("no folder")?;
    let project_id = project["id"].as_str().ok_or("no id")?.to_owned();
    let sid = new_session(&daemon, &project_id).await?;
    Ok(Http {
        folder_id: folder_id.to_owned(),
        project_id,
        tmp,
        daemon,
        root,
        sid,
    })
}

async fn post(daemon: &RunningDaemon, uri: &str, body: Value) -> TestResult<Value> {
    let req = Request::builder()
        .method(Method::POST)
        .uri(uri)
        .header(header::HOST, daemon.addr().to_string())
        .header(header::ORIGIN, daemon.origin())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(serde_json::to_vec(&body)?))?;
    let resp = daemon.router().oneshot(req).await?;
    assert_eq!(resp.status(), StatusCode::CREATED, "POST {uri}");
    Ok(serde_json::from_slice(
        &to_bytes(resp.into_body(), 1 << 20).await?,
    )?)
}

async fn new_session(daemon: &RunningDaemon, project_id: &str) -> TestResult<SessionId> {
    let body = json!({ "project_id": project_id, "title": "S", "brief": "B",
        "yolo_enabled": false, "turns": [] });
    let session = post(daemon, "/api/sessions", body).await?;
    Ok(SessionId::new(session["id"].as_str().ok_or("no id")?))
}

/// A GET from the app's own origin, or with the `Origin` / `Sec-Fetch-Site` given.
async fn get(
    h: &Http,
    uri: &str,
    origin: Option<&str>,
    site: Option<&str>,
) -> TestResult<(StatusCode, HeaderMap, Vec<u8>)> {
    let mut req = Request::builder()
        .uri(uri)
        .header(header::HOST, h.daemon.addr().to_string());
    match (origin, site) {
        (None, None) => req = req.header(header::ORIGIN, h.daemon.origin()),
        (Some(origin), _) => req = req.header(header::ORIGIN, origin),
        (None, Some(site)) => req = req.header("sec-fetch-site", site),
    }
    let resp = h.daemon.router().oneshot(req.body(Body::empty())?).await?;
    let (status, headers) = (resp.status(), resp.headers().clone());
    Ok((
        status,
        headers,
        to_bytes(resp.into_body(), 1 << 20).await?.to_vec(),
    ))
}

async fn get_json<T: DeserializeOwned>(h: &Http, uri: &str) -> TestResult<T> {
    let (status, _, raw) = get(h, uri, None, None).await?;
    assert_eq!(
        status,
        StatusCode::OK,
        "{uri}: {}",
        String::from_utf8_lossy(&raw)
    );
    Ok(serde_json::from_slice(&raw)?)
}

fn handle(path: &str, hash: String, mime: &str, size_bytes: u64) -> AssetHandle {
    AssetHandle {
        hash: Blake3Hash::new(hash),
        kind: AssetKind::Image,
        mime: mime.to_owned(),
        size_bytes,
        filename: path.rsplit('/').next().unwrap_or(path).to_owned(),
        producer_node: NodeId::new("worker"),
    }
}

fn collected(path: &str, file: AssetHandle) -> CollectedFile {
    CollectedFile {
        relative_path: path.to_owned(),
        file,
        measures: None,
        scene: None,
        description: None,
        made_by: AssetMadeBy::NotReported,
        in_lfs: false,
    }
}

async fn keep(
    h: &Http,
    sid: &SessionId,
    folder: Option<&str>,
    files: Vec<CollectedFile>,
) -> TestResult<Vec<AssetCatalogRecord>> {
    let run = CollectedNodeRun {
        session_id: Some(sid.clone()),
        turn_id: Some(TurnId::new("trn_1")),
        card_id: None,
        run_id: RunId::new("run_1"),
        node_id: NodeId::new("worker"),
        iteration: 1,
        invocation_id: Some("inv_1".to_owned()),
        agent_id: Some(AgentId::new("agt_worker")),
        folder_id: folder.map(str::to_owned),
    };
    let store = h.daemon.state().workspaces.open(&h.root).await?;
    Ok(store.db().keep_collected_assets(&run, files).await?)
}

/// What the detail says of the folder, after checking that the record is as it was kept.
async fn in_project_of(h: &Http, kept: &AssetCatalogRecord) -> TestResult<AssetInProject> {
    let detail: AssetDetailResponse = get_json(h, &format!("{}/{}", assets_of(h), kept.id)).await?;
    assert_eq!(&detail.asset, kept, "the record does not change");
    Ok(detail.in_project)
}

fn assets_of(h: &Http) -> String {
    format!("/api/sessions/{}/assets", h.sid)
}

#[tokio::test]
async fn the_list_pages_newest_first_at_most_200_and_an_unknown_id_is_404() -> TestResult {
    let h = boot().await?;
    let files = (0..201_u32)
        .map(|n| {
            let path = format!("assets/p{n:03}.png");
            collected(&path, handle(&path, format!("{n:064x}"), "image/png", 10))
        })
        .collect();
    keep(&h, &h.sid, None, files).await?;
    let first: SessionAssetsResponse =
        get_json(&h, &format!("{}?limit=900", assets_of(&h))).await?;
    let paths = |page: &SessionAssetsResponse| -> Vec<String> {
        (page.assets.iter())
            .map(|a| a.relative_path.clone())
            .collect()
    };
    assert_eq!(first.assets.len(), 200);
    assert_eq!(paths(&first)[..2], ["assets/p200.png", "assets/p199.png"]);
    let next = first.next_before.ok_or("no next page")?;
    let rest: SessionAssetsResponse =
        get_json(&h, &format!("{}?before={next}", assets_of(&h))).await?;
    assert_eq!(
        (paths(&rest), rest.next_before),
        (vec!["assets/p000.png".to_owned()], None)
    );

    let other = new_session(&h.daemon, &h.project_id).await?;
    let theirs = keep(
        &h,
        &other,
        None,
        vec![collected(
            "b.png",
            handle("b.png", "f".repeat(64), "image/png", 1),
        )],
    )
    .await?;
    let theirs = &theirs.first().ok_or("not kept")?.id;
    for uri in [
        "/api/sessions/ses_missing/assets".to_owned(),
        format!("{}/asc_missing", assets_of(&h)),
        format!("{}/asc_missing/content", assets_of(&h)),
        format!("{}/{theirs}", assets_of(&h)),
        format!("{}/{theirs}/content", assets_of(&h)),
    ] {
        assert_eq!(
            get(&h, &uri, None, None).await?.0,
            StatusCode::NOT_FOUND,
            "{uri}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn the_detail_gives_the_record_its_earlier_versions_its_try_and_a_scenes_files() -> TestResult
{
    let h = boot().await?;
    let store = h.daemon.state().workspaces.open(&h.root).await?;
    let made = (store.db())
        .open_asset_try(NewAssetTry {
            session_id: Some(h.sid.clone()),
            turn_id: Some(TurnId::new("trn_1")),
            card_id: None,
            run_id: RunId::new("run_1"),
            node_id: NodeId::new("worker"),
            invocation_id: "inv_1".to_owned(),
            agent_id: AgentId::new("agt_worker"),
            name: "fox".to_owned(),
            source: AssetSource::Code,
        })
        .await?;
    let fox = |hash: char| {
        collected(
            "assets/fox.png",
            handle(
                "assets/fox.png",
                hash.to_string().repeat(64),
                "image/png",
                10,
            ),
        )
    };
    let v1 = keep(&h, &h.sid, Some(&h.folder_id), vec![fox('a')]).await?;
    let by_try = CollectedFile {
        made_by: AssetMadeBy::Try {
            try_id: made.id.clone(),
        },
        ..fox('b')
    };
    let v2 = keep(&h, &h.sid, Some(&h.folder_id), vec![by_try]).await?;
    let manifest = SceneManifest {
        entry: "index.html".to_owned(),
        files: vec![SceneFile {
            path: "index.html".to_owned(),
            hash: Blake3Hash::new("c".repeat(64)),
            mime: "text/html".to_owned(),
            size_bytes: 3,
        }],
    };
    let scene = CollectedFile {
        scene: Some(manifest.clone()),
        ..collected(
            "assets/scene",
            handle("index.html", "c".repeat(64), "text/html", 3),
        )
    };
    let scene = keep(&h, &h.sid, Some(&h.folder_id), vec![scene]).await?;
    let (v1, v2, scene) = (
        v1.first().ok_or("v1")?,
        v2.first().ok_or("v2")?,
        scene.first().ok_or("scene")?,
    );

    let detail = |id: &str| format!("{}/{id}", assets_of(&h));
    let newest: AssetDetailResponse = get_json(&h, &detail(v2.id.as_str())).await?;
    assert_eq!(
        (&newest.asset, newest.versions.as_slice()),
        (v2, std::slice::from_ref(v1))
    );
    assert_eq!(newest.made.map(|t| t.id), Some(made.id));
    assert_eq!(
        (newest.scene, newest.in_project),
        (None, AssetInProject::NotThere)
    );
    let oldest: AssetDetailResponse = get_json(&h, &detail(v1.id.as_str())).await?;
    assert_eq!((oldest.versions.len(), oldest.made), (0, None));
    let of_scene: AssetDetailResponse = get_json(&h, &detail(scene.id.as_str())).await?;
    assert_eq!(of_scene.scene, Some(manifest));
    Ok(())
}

/// A path's versions are one line per linked folder: the earlier version another session made
/// is listed with this session's file (its detail's versions, the "before" of its diff pair)
/// and opens here with its bytes. The later one is not listed in the other session: 404 there.
#[tokio::test]
async fn an_earlier_version_another_session_made_opens_where_it_is_listed() -> TestResult {
    let h = boot().await?;
    let store = h.daemon.state().workspaces.open(&h.root).await?;
    let other = new_session(&h.daemon, &h.project_id).await?;
    let mut kept = Vec::new();
    for (sid, mark) in [(&other, b'a'), (&h.sid, b'b')] {
        let bytes = [PNG, &[mark][..]].concat();
        let node = NodeId::new("worker");
        let file = (store.asset_store())
            .put_bytes(&bytes, "fox.png", AssetKind::Image, "image/png", &node)
            .await?;
        let made = collected("assets/fox.png", file);
        let rows = keep(&h, sid, Some(&h.folder_id), vec![made]).await?;
        kept.push((rows.first().ok_or("not kept")?.clone(), bytes));
    }
    let [(theirs, their_bytes), (mine, _)] = kept.as_slice() else {
        return Err("two rows".into());
    };
    assert_eq!((theirs.version, mine.version), (1, 2));
    let at = |id: &str| format!("{}/{id}", assets_of(&h));
    let detail: AssetDetailResponse = get_json(&h, &at(mine.id.as_str())).await?;
    assert_eq!(detail.versions, vec![theirs.clone()]);
    let pair: Value = get_json(&h, &format!("{}/diff-pair", at(mine.id.as_str()))).await?;
    assert_eq!(
        (pair["change"].as_str(), pair["before"]["asset_id"].as_str()),
        (Some("modified"), Some(theirs.id.as_str())),
        "{pair}"
    );
    let earlier: AssetDetailResponse = get_json(&h, &at(theirs.id.as_str())).await?;
    assert_eq!(&earlier.asset, theirs);
    let content = format!("{}/content", at(theirs.id.as_str()));
    let (status, _, body) = get(&h, &content, None, None).await?;
    assert_eq!((status, &body), (StatusCode::OK, their_bytes));
    let later = format!("/api/sessions/{other}/assets/{}", mine.id);
    assert_eq!(get(&h, &later, None, None).await?.0, StatusCode::NOT_FOUND);
    Ok(())
}

#[tokio::test]
async fn in_project_says_same_then_changed_then_not_there_and_the_record_stays() -> TestResult {
    let h = boot().await?;
    let store = h.daemon.state().workspaces.open(&h.root).await?;
    let file = (store.asset_store())
        .put_bytes(
            PNG,
            "fox.png",
            AssetKind::Image,
            "image/png",
            &NodeId::new("worker"),
        )
        .await?;
    let at = h.root.join("assets/fox.png");
    std::fs::create_dir_all(h.root.join("assets"))?;
    std::fs::write(&at, PNG)?;
    let kept = keep(
        &h,
        &h.sid,
        Some(&h.folder_id),
        vec![collected("assets/fox.png", file)],
    )
    .await?;
    let kept = kept.first().ok_or("not kept")?;
    let seen = || in_project_of(&h, kept);
    assert_eq!(seen().await?, AssetInProject::Same);
    let mut edited = PNG.to_vec();
    edited[PNG.len() - 1] = b'X';
    std::fs::write(&at, &edited)?;
    assert_eq!(seen().await?, AssetInProject::Changed);
    #[cfg(unix)]
    {
        // A link to the very bytes kept, outside the project, is never followed.
        let outside = h.tmp.path().join("outside.png");
        std::fs::write(&outside, PNG)?;
        std::fs::remove_file(&at)?;
        std::os::unix::fs::symlink(&outside, &at)?;
        assert_eq!(seen().await?, AssetInProject::Changed);
    }
    std::fs::remove_file(&at)?;
    assert_eq!(seen().await?, AssetInProject::NotThere);
    Ok(())
}

#[tokio::test]
async fn the_content_is_the_kept_bytes_with_its_type_and_a_download_unless_passive() -> TestResult {
    let h = boot().await?;
    let store = h.daemon.state().workspaces.open(&h.root).await?;
    let cases: [(&str, &str, &[u8], bool); 4] = [
        ("fox.png", "image/png", PNG, false),
        (
            "logo.svg",
            "image/svg+xml",
            b"<svg xmlns='http://www.w3.org/2000/svg'/>",
            true,
        ),
        ("page.html", "text/html", b"<script>alert(1)</script>", true),
        ("font.woff2", "font/woff2", b"wOF2\0\x01\0\0", true),
    ];
    for (name, mime, bytes, download) in cases {
        let node = NodeId::new("worker");
        let file = (store.asset_store())
            .put_bytes(bytes, name, AssetKind::Binary, mime, &node)
            .await?;
        let kept = keep(
            &h,
            &h.sid,
            None,
            vec![collected(&format!("assets/{name}"), file)],
        )
        .await?;
        let uri = format!(
            "{}/{}/content",
            assets_of(&h),
            kept.first().ok_or("not kept")?.id
        );
        let (status, headers, body) = get(&h, &uri, None, None).await?;
        assert_eq!((status, body.as_slice()), (StatusCode::OK, bytes), "{name}");
        let value = |name: &str| {
            headers
                .get(name)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
        };
        assert_eq!(value("content-type"), mime);
        assert_eq!(value("x-content-type-options"), "nosniff");
        assert_eq!(value("content-security-policy"), "sandbox");
        assert_eq!(value("cross-origin-resource-policy"), "same-origin");
        let disposition = value("content-disposition");
        assert_eq!(
            disposition.starts_with("attachment"),
            download,
            "{name}: {disposition}"
        );

        // A request from another site is refused as for any other route.
        for (origin, site) in [
            (Some("http://evil.example"), None),
            (None, Some("cross-site")),
        ] {
            for uri in [uri.clone(), assets_of(&h)] {
                let refused = get(&h, &uri, origin, site).await?.0;
                assert_eq!(refused, StatusCode::FORBIDDEN, "{uri} {origin:?} {site:?}");
            }
        }
    }
    Ok(())
}
