//! ASSET-04: picture requests are kept in the workspace store. A request is asked once for its
//! step, card, node and name with its open try, fulfilled once, and listed for the session and
//! for Needs you, the same after a restart. Direct calls on the store; no CLI is started.
//! ASSET-04B: the routes that show a request, its watched folder, and take an upload or a pick,
//! on a daemon that finds no CLI.

#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

mod support;

use std::{
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use axum::{
    body::{Body, to_bytes},
    http::{HeaderMap, Method, Request, StatusCode, header},
};
use flow_contracts::{
    AgentId, AssetFolder, AssetHandle, AssetKind, AssetSource, AssetStore, Blake3Hash, CardId,
    EventFilter, EventPayload, EventStore, HANDED_IN_PICTURE_MAX_BYTES, NodeId, PictureHandedInBy,
    PictureRequest, PictureRequestDetail, PictureRequestId, PictureRequestState, RunId,
    SessionEvent, SessionId, SessionPictureRequestsResponse, TurnId, WorkspacePaths,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, WorkspaceDb, error::DaemonError,
    picture_requests_db::NewPictureRequest,
};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const ASKED: &str = "SELECT COUNT(*) FROM events WHERE kind = 'session.picture_requested'";
const FULFILLED: &str = "SELECT COUNT(*) FROM events WHERE kind = 'session.picture_fulfilled'";

fn ask(session: &str, card: Option<&str>, run: &str, node: &str, name: &str) -> NewPictureRequest {
    NewPictureRequest {
        session_id: SessionId::new(session),
        turn_id: TurnId::new("trn_1"),
        card_id: card.map(CardId::new),
        run_id: RunId::new(run),
        node_id: NodeId::new(node),
        invocation_id: "inv_1".to_owned(),
        agent_id: AgentId::new("agt_worker"),
        name: name.to_owned(),
        prompt: "A red fox on a hill".to_owned(),
        size: None,
        references: Vec::new(),
        watch_folder: None,
        target_stem: format!("assets/{name}"),
    }
}

fn png(hash: &str) -> AssetHandle {
    AssetHandle {
        hash: Blake3Hash::new(hash),
        kind: AssetKind::Image,
        mime: "image/png".to_owned(),
        size_bytes: 10,
        filename: format!("{hash}.png"),
        producer_node: NodeId::new("worker"),
    }
}

async fn store(ws: &Path) -> TestResult<WorkspaceDb> {
    Ok(WorkspaceDb::connect(&WorkspacePaths::of(ws).store_db).await?)
}

async fn session(db: &WorkspaceDb, id: &str, status: &str) -> TestResult {
    sqlx::query(
        "INSERT INTO sessions (id, status, session_json, created_at_utc_ms, updated_at_utc_ms)
         VALUES (?1, ?2, '{}', 1, 1)",
    )
    .bind(id)
    .bind(status)
    .execute(db.pool())
    .await?;
    Ok(())
}

async fn count(db: &WorkspaceDb, sql: &'static str) -> TestResult<i64> {
    Ok(sqlx::query_scalar(sql).fetch_one(db.pool()).await?)
}

fn ids(requests: &[PictureRequest]) -> Vec<PictureRequestId> {
    requests.iter().map(|r| r.id.clone()).collect()
}

#[tokio::test]
async fn a_request_is_stored_with_its_open_try_and_one_event_kept_before_it_is_heard() -> TestResult
{
    let ws = TempDir::new()?;
    let db = store(ws.path()).await?;
    let (log, mut rx) = (
        std::sync::Arc::clone(db.event_store()),
        db.event_store().subscribe(),
    );
    let observer = tokio::spawn(async move {
        let heard = rx.recv().await.map_err(|e| e.to_string())?;
        let since = heard.seq.saturating_sub(1);
        let kept = log.replay(&EventFilter::default(), since, 1).await;
        let kept = kept.map_err(|e| e.to_string())?;
        Ok::<_, String>((heard, kept))
    });
    let asked = db
        .record_picture_request(ask("ses_1", Some("crd_1"), "run_1", "worker", "fox"))
        .await?;
    let (heard, kept) = observer.await??;
    assert_eq!(kept, vec![heard.clone()], "in the store before it is heard");
    let EventPayload::Session(SessionEvent::PictureRequested { request }) = heard.payload else {
        return Err("the event is not picture_requested".into());
    };
    assert_eq!(*request, asked);
    assert_eq!(asked.state, PictureRequestState::Pending);
    assert_eq!(
        db.get_picture_request(&asked.id).await?,
        Some(asked.clone())
    );
    assert_eq!(count(&db, ASKED).await?, 1);

    let opened = db.get_asset_try(&asked.try_id).await?.ok_or("no try")?;
    let by_hand = AssetSource::ByHand {
        request_id: asked.id.clone(),
    };
    assert_eq!(
        (opened.source, opened.taken, opened.try_number),
        (by_hand, None, 1)
    );
    assert_eq!(opened.card_id, Some(CardId::new("crd_1")));
    Ok(())
}

#[tokio::test]
async fn the_same_step_card_node_and_name_asked_again_stores_nothing() -> TestResult {
    let ws = TempDir::new()?;
    let db = store(ws.path()).await?;
    let first = db
        .record_picture_request(ask("ses_1", Some("crd_1"), "run_1", "worker", "fox"))
        .await?;
    // (asked, is the first one) — another run of the same step, card, node and name is the same.
    let cases = [
        (ask("ses_1", Some("crd_1"), "run_1", "worker", "fox"), true),
        (ask("ses_1", Some("crd_1"), "run_2", "worker", "fox"), true),
        (ask("ses_1", Some("crd_2"), "run_1", "worker", "fox"), false),
        (ask("ses_1", None, "run_1", "worker", "fox"), false),
        (
            ask("ses_1", Some("crd_1"), "run_1", "painter", "fox"),
            false,
        ),
        (ask("ses_1", Some("crd_1"), "run_1", "worker", "owl"), false),
        (ask("ses_2", Some("crd_1"), "run_1", "worker", "fox"), false),
    ];
    let mut stored = 1;
    for (new, same) in cases {
        let label = format!("{new:?}");
        let answer = db.record_picture_request(new).await?;
        stored += i64::from(!same);
        assert_eq!(answer == first, same, "{label}");
        assert_eq!(count(&db, ASKED).await?, stored, "{label}");
        let tries = count(&db, "SELECT COUNT(*) FROM asset_tries").await?;
        assert_eq!(tries, stored, "{label}");
    }

    let done = db
        .fulfil_picture_request(
            &first.id,
            png("aa"),
            PictureHandedInBy::Upload,
            "fox.png".into(),
        )
        .await?;
    let again = db
        .record_picture_request(ask("ses_1", Some("crd_1"), "run_3", "worker", "fox"))
        .await?;
    assert_eq!(again, done, "the answer is the stored request in its state");
    Ok(())
}

#[tokio::test]
async fn fulfilling_keeps_the_file_who_and_name_with_one_event_and_only_once() -> TestResult {
    let ws = TempDir::new()?;
    let db = store(ws.path()).await?;
    let asked = db
        .record_picture_request(ask("ses_1", None, "run_1", "worker", "fox"))
        .await?;
    let by = PictureHandedInBy::WatchedFolder;
    let done = db
        .fulfil_picture_request(&asked.id, png("aa"), by, "fox-final.png".into())
        .await?;
    let PictureRequestState::Fulfilled {
        file,
        by: who,
        original_name,
        ..
    } = &done.state
    else {
        return Err("the request is not fulfilled".into());
    };
    assert_eq!(
        (file, *who, original_name.as_str()),
        (&png("aa"), by, "fox-final.png")
    );
    assert_eq!(done.id, asked.id);
    assert_eq!(db.get_picture_request(&asked.id).await?, Some(done.clone()));

    let kinds: Vec<String> = sqlx::query_scalar("SELECT kind FROM events ORDER BY rowid")
        .fetch_all(db.pool())
        .await?;
    assert_eq!(
        kinds,
        ["session.picture_requested", "session.picture_fulfilled"]
    );
    let events = db
        .event_store()
        .replay(&EventFilter::default(), 0, 10)
        .await?;
    let Some(EventPayload::Session(SessionEvent::PictureFulfilled { request })) =
        events.last().map(|e| &e.payload)
    else {
        return Err("the last event is not picture_fulfilled".into());
    };
    assert_eq!(**request, done);

    let second = db
        .fulfil_picture_request(
            &asked.id,
            png("bb"),
            PictureHandedInBy::Upload,
            "x.png".into(),
        )
        .await;
    assert!(
        matches!(second, Err(DaemonError::Conflict { .. })),
        "{second:?}"
    );
    let unknown = PictureRequestId::new("pic_unknown");
    let missing = db
        .fulfil_picture_request(
            &unknown,
            png("bb"),
            PictureHandedInBy::Upload,
            "x.png".into(),
        )
        .await;
    assert!(
        matches!(missing, Err(DaemonError::NotFound(_))),
        "{missing:?}"
    );
    assert_eq!(count(&db, FULFILLED).await?, 1);
    assert_eq!(db.get_picture_request(&asked.id).await?, Some(done));
    Ok(())
}

#[tokio::test]
async fn pending_requests_are_oldest_first_at_most_200_none_ended_and_kept_on_restart() -> TestResult
{
    let ws = TempDir::new()?;
    let db = store(ws.path()).await?;
    session(&db, "ses_live", "Running").await?;
    session(&db, "ses_paused", "Paused").await?;
    session(&db, "ses_ended", "Completed").await?;
    db.record_picture_request(ask("ses_ended", None, "run_0", "worker", "gone"))
        .await?;
    let mut live = Vec::new();
    for n in 0..202 {
        let sid = if n % 2 == 0 { "ses_live" } else { "ses_paused" };
        let name = format!("pic_{n}");
        live.push(
            db.record_picture_request(ask(sid, None, "run_1", "worker", &name))
                .await?,
        );
    }
    let done = live.remove(0);
    db.fulfil_picture_request(
        &done.id,
        png("aa"),
        PictureHandedInBy::Upload,
        "a.png".into(),
    )
    .await?;

    let all = db.list_pending_picture_requests(None).await?;
    assert_eq!(
        ids(&all),
        ids(&live[..200]),
        "oldest first, at most 200, none ended"
    );
    let of_live = db
        .list_pending_picture_requests(Some(&SessionId::new("ses_live")))
        .await?;
    let expected: Vec<PictureRequest> = (live.iter())
        .filter(|r| r.session_id.as_str() == "ses_live")
        .cloned()
        .collect();
    assert_eq!(ids(&of_live), ids(&expected));
    let ended = db
        .list_pending_picture_requests(Some(&SessionId::new("ses_ended")))
        .await?;
    assert_eq!(ended, Vec::new());
    let session_all = db
        .list_session_picture_requests(&SessionId::new("ses_ended"))
        .await?;
    assert_eq!(session_all.len(), 1, "the session's own list keeps it");
    db.pool().close().await;
    drop(db);

    let db = store(ws.path()).await?;
    assert_eq!(db.list_pending_picture_requests(None).await?, all);
    let readonly = WorkspaceDb::connect_readonly(&WorkspacePaths::of(ws.path()).store_db).await?;
    let readonly = readonly.ok_or("no store to read")?;
    assert_eq!(readonly.list_pending_picture_requests(None).await?, all);
    Ok(())
}

#[tokio::test]
async fn pending_of_run_gives_only_that_runs_and_nodes_requests() -> TestResult {
    let ws = TempDir::new()?;
    let db = store(ws.path()).await?;
    let mut asked = Vec::new();
    for (card, run, node, name) in [
        ("crd_1", "run_1", "worker", "fox"),
        ("crd_1", "run_1", "worker", "owl"),
        ("crd_1", "run_1", "painter", "fox"),
        ("crd_2", "run_2", "worker", "fox"),
        ("crd_1", "run_1", "worker", "cat"),
    ] {
        asked.push(
            db.record_picture_request(ask("ses_1", Some(card), run, node, name))
                .await?,
        );
    }
    db.fulfil_picture_request(
        &asked[4].id,
        png("aa"),
        PictureHandedInBy::Upload,
        "c.png".into(),
    )
    .await?;
    let worker = NodeId::new("worker");
    for (run, node, expected) in [
        ("run_1", &worker, vec![&asked[0], &asked[1]]),
        ("run_1", &NodeId::new("painter"), vec![&asked[2]]),
        ("run_2", &worker, vec![&asked[3]]),
        ("run_3", &worker, Vec::new()),
    ] {
        let got = db.pending_of_run(&RunId::new(run), node).await?;
        let want: Vec<_> = expected.into_iter().cloned().collect();
        assert_eq!(got, want, "{run} {node:?}");
    }
    Ok(())
}

// ---- ASSET-04B: the routes --------------------------------------------------------------

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01";
const EVIL: &str = "http://evil.example";

/// A daemon that finds no CLI, a project folder and one session in it.
struct Http {
    tmp: TempDir,
    daemon: RunningDaemon,
    root: PathBuf,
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
    let project = json!({ "name": "Pictures", "description": "", "root_path": dir });
    let (st, _, raw) = call(&daemon, Method::POST, "/api/projects", None, project).await?;
    assert_eq!(st, StatusCode::CREATED, "{}", String::from_utf8_lossy(&raw));
    let project: Value = serde_json::from_slice(&raw)?;
    let root = PathBuf::from(project["root_path"].as_str().ok_or("no root")?);
    let project_id = project["id"].as_str().ok_or("no project id")?.to_owned();
    let sid = new_session(&daemon, &project_id).await?;
    Ok(Http {
        tmp,
        daemon,
        root,
        project_id,
        sid,
    })
}

async fn new_session(daemon: &RunningDaemon, project_id: &str) -> TestResult<SessionId> {
    let body = json!({ "project_id": project_id, "title": "S", "brief": "B",
        "yolo_enabled": false, "turns": [] });
    let (st, _, raw) = call(daemon, Method::POST, "/api/sessions", None, body).await?;
    assert_eq!(st, StatusCode::CREATED, "{}", String::from_utf8_lossy(&raw));
    let session: Value = serde_json::from_slice(&raw)?;
    Ok(SessionId::new(
        session["id"].as_str().ok_or("no session id")?,
    ))
}

/// One request from the app's own origin (or `origin`), with a JSON body unless `body` is null.
async fn call(
    daemon: &RunningDaemon,
    method: Method,
    uri: &str,
    origin: Option<&str>,
    body: Value,
) -> TestResult<(StatusCode, HeaderMap, Vec<u8>)> {
    let (kind, bytes) = match body {
        Value::Null => ("application/octet-stream", Vec::new()),
        other @ (Value::Bool(_)
        | Value::Number(_)
        | Value::String(_)
        | Value::Array(_)
        | Value::Object(_)) => ("application/json", serde_json::to_vec(&other)?),
    };
    send(daemon, method, uri, origin, kind, bytes).await
}

async fn send(
    daemon: &RunningDaemon,
    method: Method,
    uri: &str,
    origin: Option<&str>,
    kind: &str,
    bytes: Vec<u8>,
) -> TestResult<(StatusCode, HeaderMap, Vec<u8>)> {
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, daemon.addr().to_string())
        .header(
            header::ORIGIN,
            origin.map_or_else(|| daemon.origin(), str::to_owned),
        )
        .header(header::CONTENT_TYPE, kind)
        .body(Body::from(bytes))?;
    let resp = daemon.router().oneshot(req).await?;
    let (status, headers) = (resp.status(), resp.headers().clone());
    Ok((
        status,
        headers,
        to_bytes(resp.into_body(), 32 << 20).await?.to_vec(),
    ))
}

async fn upload(
    h: &Http,
    request: &PictureRequest,
    query: &str,
    bytes: &[u8],
) -> TestResult<(StatusCode, Vec<u8>)> {
    let uri = format!("{}/file{query}", one(h, request));
    let (st, _, raw) = send(
        &h.daemon,
        Method::POST,
        &uri,
        None,
        "image/png",
        bytes.to_vec(),
    )
    .await?;
    Ok((st, raw))
}

async fn pick(
    h: &Http,
    request: &PictureRequest,
    origin: Option<&str>,
    name: &str,
) -> TestResult<StatusCode> {
    let uri = format!("{}/pick", one(h, request));
    Ok(call(
        &h.daemon,
        Method::POST,
        &uri,
        origin,
        json!({ "name": name }),
    )
    .await?
    .0)
}

fn one(h: &Http, request: &PictureRequest) -> String {
    format!("/api/sessions/{}/picture-requests/{}", h.sid, request.id)
}

async fn seed(h: &Http, new: NewPictureRequest) -> TestResult<PictureRequest> {
    let store = h.daemon.state().workspaces.open(&h.root).await?;
    Ok(store.db().record_picture_request(new).await?)
}

fn watching(folder: &str, new: NewPictureRequest) -> TestResult<NewPictureRequest> {
    Ok(NewPictureRequest {
        watch_folder: Some(AssetFolder::new(folder)?),
        ..new
    })
}

/// The file kept for a fulfilled request, how and with which name it came, and its blob.
async fn kept(h: &Http, raw: &[u8]) -> TestResult<(PictureHandedInBy, String, Vec<u8>)> {
    let done: PictureRequest = serde_json::from_slice(raw)?;
    let PictureRequestState::Fulfilled {
        file,
        by,
        original_name,
        ..
    } = done.state
    else {
        return Err("the request is not fulfilled".into());
    };
    let store = h.daemon.state().workspaces.open(&h.root).await?;
    let blob = std::fs::read(store.asset_store().blob_path(&file.hash)?)?;
    Ok((by, original_name, blob))
}

/// `art/` with 62 pictures a minute apart and, newer still, a link, a text named .png, a hidden
/// picture, one over the limit and a folder; `linked` is a link to a folder outside the project.
#[cfg(unix)]
fn watched_fixture(tmp: &Path, root: &Path) -> TestResult {
    let art = root.join("art");
    std::fs::create_dir_all(art.join("sub"))?;
    let base = SystemTime::now() - Duration::from_hours(24);
    let write_at = |name: &str, bytes: &[u8], minutes: u64, len: Option<u64>| -> TestResult {
        let path = art.join(name);
        std::fs::write(&path, bytes)?;
        let file = std::fs::File::options().write(true).open(&path)?;
        if let Some(len) = len {
            file.set_len(len)?;
        }
        file.set_modified(base + Duration::from_secs(60 * minutes))?;
        Ok(())
    };
    for n in 0..62 {
        write_at(&format!("p{n:02}.png"), PNG, n, None)?;
    }
    write_at("fake.png", b"not a picture", 100, None)?;
    write_at(".hidden.png", PNG, 100, None)?;
    write_at("big.png", PNG, 100, Some(HANDED_IN_PICTURE_MAX_BYTES + 1))?;
    write_at("sub/in.png", PNG, 100, None)?;
    std::os::unix::fs::symlink(art.join("p00.png"), art.join("link.png"))?;
    let outside = tmp.join("outside");
    std::fs::create_dir_all(&outside)?;
    std::fs::write(outside.join("o.png"), PNG)?;
    std::os::unix::fs::symlink(&outside, root.join("linked"))?;
    Ok(())
}

#[tokio::test]
async fn the_session_lists_its_requests_and_an_unknown_session_or_request_is_404() -> TestResult {
    let h = boot().await?;
    let fox = seed(&h, ask(h.sid.as_str(), None, "run_1", "worker", "fox")).await?;
    let owl = seed(
        &h,
        ask(h.sid.as_str(), Some("crd_1"), "run_1", "worker", "owl"),
    )
    .await?;
    let other = seed(&h, ask("ses_other", None, "run_1", "worker", "cat")).await?;
    let base = format!("/api/sessions/{}/picture-requests", h.sid);
    let (st, _, raw) = call(&h.daemon, Method::GET, &base, None, Value::Null).await?;
    assert_eq!(st, StatusCode::OK);
    let listed: SessionPictureRequestsResponse = serde_json::from_slice(&raw)?;
    assert_eq!(listed.requests, vec![fox.clone(), owl]);
    let (st, _, raw) = call(&h.daemon, Method::GET, &one(&h, &fox), None, Value::Null).await?;
    assert_eq!(st, StatusCode::OK);
    let detail: PictureRequestDetail = serde_json::from_slice(&raw)?;
    assert_eq!(
        (detail.request, detail.watched_files),
        (fox.clone(), Vec::new())
    );
    for uri in [
        "/api/sessions/ses_unknown/picture-requests".to_owned(),
        format!("/api/sessions/ses_unknown/picture-requests/{}", fox.id),
        format!("{base}/pic_unknown"),
        format!("{base}/{}", other.id),
    ] {
        let (st, _, _) = call(&h.daemon, Method::GET, &uri, None, Value::Null).await?;
        assert_eq!(st, StatusCode::NOT_FOUND, "{uri}");
    }
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn the_detail_lists_only_plain_pictures_newest_first_at_most_60() -> TestResult {
    let h = boot().await?;
    watched_fixture(h.tmp.path(), &h.root)?;
    let art = seed(
        &h,
        watching("art", ask(h.sid.as_str(), None, "run_1", "w", "a"))?,
    )
    .await?;
    let linked = seed(
        &h,
        watching("linked", ask(h.sid.as_str(), None, "run_1", "w", "b"))?,
    )
    .await?;
    let newest: Vec<String> = (2..62).rev().map(|n| format!("p{n:02}.png")).collect();
    for (request, expected) in [(&art, newest), (&linked, Vec::new())] {
        let (st, _, raw) =
            call(&h.daemon, Method::GET, &one(&h, request), None, Value::Null).await?;
        assert_eq!(st, StatusCode::OK);
        let detail: PictureRequestDetail = serde_json::from_slice(&raw)?;
        let names: Vec<String> = detail
            .watched_files
            .iter()
            .map(|f| f.name.clone())
            .collect();
        assert_eq!(names, expected, "{:?}", request.watch_folder);
        let size = u64::try_from(PNG.len())?;
        let plain = |f: &flow_contracts::WatchedFile| f.mime == "image/png" && f.size_bytes == size;
        assert!(detail.watched_files.iter().all(plain));
    }
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn a_watched_picture_is_served_sandboxed_and_a_bad_name_or_a_link_is_refused() -> TestResult {
    let h = boot().await?;
    watched_fixture(h.tmp.path(), &h.root)?;
    let art = seed(
        &h,
        watching("art", ask(h.sid.as_str(), None, "run_1", "w", "a"))?,
    )
    .await?;
    let base = format!("{}/watched", one(&h, &art));
    let (st, headers, raw) = call(
        &h.daemon,
        Method::GET,
        &format!("{base}/p61.png"),
        None,
        Value::Null,
    )
    .await?;
    assert_eq!((st, raw.as_slice()), (StatusCode::OK, PNG));
    for (name, value) in [
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::CONTENT_SECURITY_POLICY, "sandbox"),
        (header::CONTENT_TYPE, "image/png"),
    ] {
        assert_eq!(
            headers.get(&name).and_then(|v| v.to_str().ok()),
            Some(value)
        );
    }
    for (name, expected) in [
        ("sub%2Fin.png", StatusCode::BAD_REQUEST),
        ("%2E%2E", StatusCode::BAD_REQUEST),
        (".hidden.png", StatusCode::BAD_REQUEST),
        ("link.png", StatusCode::NOT_FOUND),
        ("fake.png", StatusCode::NOT_FOUND),
        ("big.png", StatusCode::NOT_FOUND),
    ] {
        let (st, _, _) = call(
            &h.daemon,
            Method::GET,
            &format!("{base}/{name}"),
            None,
            Value::Null,
        )
        .await?;
        assert_eq!(st, expected, "{name}");
    }
    Ok(())
}

#[tokio::test]
async fn an_upload_is_checked_by_size_and_content_and_its_name_is_only_a_label() -> TestResult {
    let h = boot().await?;
    let fox = seed(&h, ask(h.sid.as_str(), None, "run_1", "worker", "fox")).await?;
    let too_big = vec![0_u8; usize::try_from(HANDED_IN_PICTURE_MAX_BYTES)? + 1];
    let svg: &[u8] = b"<svg xmlns=\"http://www.w3.org/2000/svg\"><script/></svg>";
    for (bytes, expected) in [
        (too_big.as_slice(), StatusCode::PAYLOAD_TOO_LARGE),
        (svg, StatusCode::UNPROCESSABLE_ENTITY),
        (b"just text".as_slice(), StatusCode::UNPROCESSABLE_ENTITY),
        (b"".as_slice(), StatusCode::UNPROCESSABLE_ENTITY),
    ] {
        let (st, raw) = upload(&h, &fox, "", bytes).await?;
        assert_eq!(st, expected, "{} bytes", bytes.len());
        if st == StatusCode::UNPROCESSABLE_ENTITY {
            let err: Value = serde_json::from_slice(&raw)?;
            assert_eq!(err["fields"][0]["code"], "unsupported_picture");
        }
    }
    let (st, raw) = upload(&h, &fox, "?name=..%2F..%2Fx.png", PNG).await?;
    assert_eq!(st, StatusCode::OK, "{}", String::from_utf8_lossy(&raw));
    assert_eq!(
        kept(&h, &raw).await?,
        (PictureHandedInBy::Upload, "x.png".to_owned(), PNG.to_vec())
    );
    let mut stack = vec![h.tmp.path().to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            assert_ne!(entry.file_name(), "x.png", "written outside the store");
            if entry.file_type()?.is_dir() {
                stack.push(entry.path());
            }
        }
    }
    Ok(())
}

#[tokio::test]
async fn a_pick_copies_the_watched_picture_and_leaves_it_in_place() -> TestResult {
    let h = boot().await?;
    std::fs::create_dir_all(h.root.join("art"))?;
    let watched = h.root.join("art/fox.png");
    std::fs::write(&watched, PNG)?;
    let before = std::fs::metadata(&watched)?.modified()?;
    let fox = seed(
        &h,
        watching("art", ask(h.sid.as_str(), None, "run_1", "w", "fox"))?,
    )
    .await?;
    for (name, expected) in [
        ("../fox.png", StatusCode::BAD_REQUEST),
        ("owl.png", StatusCode::NOT_FOUND),
    ] {
        assert_eq!(pick(&h, &fox, None, name).await?, expected, "{name}");
    }
    let uri = format!("{}/pick", one(&h, &fox));
    let (st, _, raw) = call(
        &h.daemon,
        Method::POST,
        &uri,
        None,
        json!({ "name": "fox.png" }),
    )
    .await?;
    assert_eq!(st, StatusCode::OK, "{}", String::from_utf8_lossy(&raw));
    let by = PictureHandedInBy::WatchedFolder;
    assert_eq!(
        kept(&h, &raw).await?,
        (by, "fox.png".to_owned(), PNG.to_vec())
    );
    assert_eq!(std::fs::read(&watched)?, PNG);
    assert_eq!(std::fs::metadata(&watched)?.modified()?, before);
    Ok(())
}

#[tokio::test]
async fn a_second_hand_in_and_one_for_an_ended_session_are_409() -> TestResult {
    let h = boot().await?;
    std::fs::create_dir_all(h.root.join("art"))?;
    std::fs::write(h.root.join("art/fox.png"), PNG)?;
    let fox = seed(
        &h,
        watching("art", ask(h.sid.as_str(), None, "run_1", "w", "fox"))?,
    )
    .await?;
    let refusal = |(st, raw): (StatusCode, Vec<u8>)| -> TestResult<(StatusCode, Value)> {
        Ok((
            st,
            serde_json::from_slice::<Value>(&raw)?["fields"][0]["code"].clone(),
        ))
    };
    assert_eq!(upload(&h, &fox, "", PNG).await?.0, StatusCode::OK);
    let again = refusal(upload(&h, &fox, "", PNG).await?)?;
    assert_eq!(again, (StatusCode::CONFLICT, json!("already_fulfilled")));
    assert_eq!(pick(&h, &fox, None, "fox.png").await?, StatusCode::CONFLICT);

    let ended = Http {
        sid: new_session(&h.daemon, &h.project_id).await?,
        ..h
    };
    let owl = seed(
        &ended,
        watching("art", ask(ended.sid.as_str(), None, "run_2", "w", "owl"))?,
    )
    .await?;
    let cancel = format!("/api/sessions/{}/cancel", ended.sid);
    let (st, _, _) = call(&ended.daemon, Method::POST, &cancel, None, Value::Null).await?;
    assert_eq!(st, StatusCode::ACCEPTED);
    let late = refusal(upload(&ended, &owl, "", PNG).await?)?;
    assert_eq!(late, (StatusCode::CONFLICT, json!("session_ended")));
    assert_eq!(
        pick(&ended, &owl, None, "fox.png").await?,
        StatusCode::CONFLICT
    );
    let store = ended.daemon.state().workspaces.open(&ended.root).await?;
    let still = store
        .db()
        .get_picture_request(&owl.id)
        .await?
        .ok_or("gone")?;
    assert_eq!(still.state, PictureRequestState::Pending);
    Ok(())
}

#[tokio::test]
async fn a_hand_in_from_another_origin_is_refused() -> TestResult {
    let h = boot().await?;
    std::fs::create_dir_all(h.root.join("art"))?;
    std::fs::write(h.root.join("art/fox.png"), PNG)?;
    let fox = seed(
        &h,
        watching("art", ask(h.sid.as_str(), None, "run_1", "w", "fox"))?,
    )
    .await?;
    let file = format!("{}/file", one(&h, &fox));
    let (st, _, _) = send(
        &h.daemon,
        Method::POST,
        &file,
        Some(EVIL),
        "image/png",
        PNG.to_vec(),
    )
    .await?;
    assert_eq!(st, StatusCode::FORBIDDEN);
    assert_eq!(
        pick(&h, &fox, Some(EVIL), "fox.png").await?,
        StatusCode::FORBIDDEN
    );
    let store = h.daemon.state().workspaces.open(&h.root).await?;
    let still = store
        .db()
        .get_picture_request(&fox.id)
        .await?
        .ok_or("gone")?;
    assert_eq!(still.state, PictureRequestState::Pending);
    Ok(())
}
