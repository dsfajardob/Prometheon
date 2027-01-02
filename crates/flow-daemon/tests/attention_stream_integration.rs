//! The "Needs you" stream (ATTENTION-02B): one daemon-wide watch reads for every tab, only when
//! something changed, and sends `attention.changed` only to the tabs that asked for it. Every
//! fact is written straight into the stores (no CLI, no flow runs); the watch's reads and pokes
//! are counted through its test hooks, and every wait has a bound.

#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

mod support;

use std::{
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    AttentionChangedFrame, AttentionSnapshot, EventStore, LimitKind, NewEvent, PauseReason,
    Session, SessionEvent, SessionStatus, TriggerConfig, now_utc_ms,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, WorkspaceStore, WorkspaceStores, attention_watch::AttentionTiming,
    start_daemon_with_detector, triggers_service::fire,
};
use flow_engine::TriggerRenderContext;
use flow_harnesses::HostCliProviderDetector;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

/// Quick pacing: a short settle, floor and retry, a workspace bound far below the daemon's own.
fn quick() -> AttentionTiming {
    AttentionTiming {
        settle: ms(50),
        floor: ms(200),
        bound: ms(500),
        retry: ms(200),
    }
}

/// A daemon that finds no CLI, its watch paced by `timing`.
async fn boot(data: &Path, timing: AttentionTiming) -> TestResult<RunningDaemon> {
    let config = DaemonConfig {
        data_dir: data.to_path_buf(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let none = HostCliProviderDetector::with_options(Some(Vec::new()), Duration::from_secs(1));
    let d = start_daemon_with_detector(support::accepted(config), Arc::new(none)).await?;
    d.state().attention.set_timing(timing);
    Ok(d)
}

async fn call(d: &RunningDaemon, method: Method, uri: &str, body: Value) -> TestResult<StatusCode> {
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(serde_json::to_vec(&body)?))?;
    Ok(d.router().oneshot(request).await?.status())
}

async fn send(d: &RunningDaemon, method: Method, uri: &str, body: Value) -> TestResult<Value> {
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(serde_json::to_vec(&body)?))?;
    let response = d.router().oneshot(request).await?;
    let status = response.status();
    let value = serde_json::from_slice(&to_bytes(response.into_body(), 1 << 24).await?)?;
    if !status.is_success() {
        return Err(format!("{uri}: {status} {value}").into());
    }
    Ok(value)
}

/// A project over `root` (made here): its id, and its store opened for writing.
async fn project(
    d: &RunningDaemon,
    name: &str,
    root: &Path,
) -> TestResult<(String, Arc<WorkspaceStore>)> {
    std::fs::create_dir_all(root)?;
    let body = json!({"name": name, "description": "", "root_path": root});
    let created = send(d, Method::POST, "/api/projects", body).await?;
    let id = created["id"].as_str().ok_or("no project id")?.to_owned();
    Ok((id, d.state().workspaces.open(root).await?))
}

/// A session of `project` with no turns, so nothing ever runs in it.
async fn session(d: &RunningDaemon, project: &str, title: &str) -> TestResult<Session> {
    let body = json!({"project_id": project, "title": title, "brief": "B",
        "yolo_enabled": false, "turns": []});
    Ok(serde_json::from_value(
        send(d, Method::POST, "/api/sessions", body).await?,
    )?)
}

/// Writes `change` to the stored session, straight into the store (no event, no poke).
async fn edit(
    store: &WorkspaceStore,
    s: &Session,
    change: impl FnOnce(&mut Session),
) -> TestResult {
    let db = store.db();
    let mut now = db.get_session(&s.id, None).await?.ok_or("no session")?;
    let read = now.updated_at_utc_ms;
    change(&mut now);
    db.update_session(&now, read).await?.ok_or("not written")?;
    Ok(())
}

/// Paused by the person, with no pause time: it waits.
fn paused(s: &mut Session) {
    (s.status, s.pause_reason) = (SessionStatus::Paused, Some(PauseReason::User));
}

/// A stored event of a kind that pokes the watch.
async fn event(store: &WorkspaceStore, s: &Session) -> TestResult {
    let ev = SessionEvent::SessionPaused {
        reason: PauseReason::User,
    };
    let new = NewEvent::session(s.id.clone(), None, ev);
    store.db().event_store().append(new).await?;
    Ok(())
}

/// A socket on `/ws/global?{query}`, upgraded.
async fn global(d: &RunningDaemon, query: &str) -> TestResult<TcpStream> {
    let mut stream = TcpStream::connect(d.addr()).await?;
    let req = format!(
        "GET /ws/global?{query} HTTP/1.1\r\nHost: {}\r\nOrigin: {}\r\nUpgrade: websocket\r\n\
         Connection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
         Sec-WebSocket-Version: 13\r\n\r\n",
        d.addr(),
        d.origin()
    );
    stream.write_all(req.as_bytes()).await?;
    let (mut head, mut byte) = (Vec::new(), [0_u8; 1]);
    while !head.ends_with(b"\r\n\r\n") {
        if stream.read(&mut byte).await? == 0 {
            return Err("closed during the upgrade".into());
        }
        head.push(byte[0]);
    }
    if !head.starts_with(b"HTTP/1.1 101") {
        return Err(String::from_utf8_lossy(&head).into_owned().into());
    }
    Ok(stream)
}

/// The text frames that come within `window`, at most `most`, as JSON (a server's frames are
/// not masked).
async fn frames(stream: &mut TcpStream, window: Duration, most: usize) -> TestResult<Vec<Value>> {
    let (mut out, until) = (Vec::new(), tokio::time::Instant::now() + window);
    while out.len() < most {
        let mut head = [0_u8; 2];
        match tokio::time::timeout_at(until, stream.read_exact(&mut head)).await {
            Err(_) => return Ok(out),
            Ok(read) => read?,
        };
        let len = match head[1] & 0x7f {
            126 => usize::from(stream.read_u16().await?),
            127 => usize::try_from(stream.read_u64().await?)?,
            n => usize::from(n),
        };
        let mut payload = vec![0_u8; len];
        stream.read_exact(&mut payload).await?;
        if head[0] & 0x0f == 0x1 {
            out.push(serde_json::from_slice(&payload)?);
        }
    }
    Ok(out)
}

/// The `attention.changed` frames that come within `window`, read as the contract's frame.
async fn attention(
    stream: &mut TcpStream,
    window: Duration,
) -> TestResult<Vec<AttentionChangedFrame>> {
    let all = frames(stream, window, usize::MAX).await?;
    let ours = all.into_iter().filter(|f| f.get("attention").is_some());
    Ok(ours.map(serde_json::from_value).collect::<Result<_, _>>()?)
}

/// The next `attention.changed` frame, within 20 seconds.
async fn next(stream: &mut TcpStream) -> TestResult<AttentionChangedFrame> {
    let end = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        let left = end.saturating_duration_since(tokio::time::Instant::now());
        let frame = frames(stream, left, 1)
            .await?
            .pop()
            .ok_or("no frame within 20 s")?;
        if frame.get("attention").is_some() {
            return Ok(serde_json::from_value(frame)?);
        }
    }
}

/// A tab that asked, and the frame it is sent with no write: what the route answers then. It
/// comes once the hub listens to the stores present.
async fn asked(d: &RunningDaemon) -> TestResult<(TcpStream, AttentionChangedFrame)> {
    let mut tab = global(d, "attention=1").await?;
    let first = next(&mut tab).await?;
    let route = send(d, Method::GET, "/api/attention", Value::Null).await?;
    let route: AttentionSnapshot = serde_json::from_value(route)?;
    if first.attention != route {
        return Err(format!("first frame {first:#?}, route {route:#?}").into());
    }
    Ok((tab, first))
}

/// Waits until `ok` holds, at most 20 seconds.
async fn until(what: &str, ok: impl Fn() -> bool) -> TestResult {
    let end = Instant::now() + Duration::from_secs(20);
    while !ok() {
        if Instant::now() > end {
            return Err(format!("never: {what}").into());
        }
        tokio::time::sleep(ms(10)).await;
    }
    Ok(())
}

/// The sessions with a row in `frame`.
fn rows(frame: &AttentionChangedFrame) -> Vec<(String, String)> {
    let items = frame.attention.items.iter();
    items
        .map(|i| (i.session_id.0.clone(), i.session_title.clone()))
        .collect()
}

/// Each tab is sent one frame when it comes, with no write: the first read for the first tab,
/// the snapshot kept for the next, each what the route answers then; nothing more comes while
/// nothing changes. Ten quick events then give one read and one frame each (`seq` 0, the whole
/// snapshot).
#[tokio::test]
async fn each_tab_gets_one_frame_on_connect_and_ten_quick_events_give_one_more() -> TestResult {
    let tmp = TempDir::new()?;
    // Ten events inside one settle, however loaded the machine.
    let timing = AttentionTiming {
        settle: Duration::from_secs(1),
        ..quick()
    };
    let d = boot(&tmp.path().join("data"), timing).await?;
    let (id, store) = project(&d, "Alpha", &tmp.path().join("a")).await?;
    let s = session(&d, &id, "Waits").await?;
    let watch = Arc::clone(&d.state().attention);
    let (a, first) = asked(&d).await?;
    let (b, second) = asked(&d).await?;
    let kept = (watch.reads(), &second.attention);
    assert_eq!(
        kept,
        (1, &first.attention),
        "the second tab gets the kept one"
    );
    let mut tabs = [a, b];
    for tab in &mut tabs {
        assert!(attention(tab, ms(300)).await?.is_empty());
    }
    edit(&store, &s, paused).await?;
    for _ in 0..10 {
        event(&store, &s).await?;
    }
    for tab in &mut tabs {
        let got = next(tab).await?;
        assert_eq!(got.seq, 0);
        assert_eq!(rows(&got), [(s.id.0.clone(), "Waits".to_owned())]);
        assert!(attention(tab, ms(300)).await?.is_empty());
    }
    assert_eq!(watch.reads(), 2);
    drop(tabs);
    d.shutdown().await;
    Ok(())
}

/// A tab that did not ask gets no attention frame, and its stored events come as before, with
/// their own sequence numbers after its cursor.
#[tokio::test]
async fn a_tab_that_did_not_ask_gets_no_frame_and_its_events_keep_their_cursors() -> TestResult {
    let tmp = TempDir::new()?;
    let d = boot(&tmp.path().join("data"), quick()).await?;
    let (id, store) = project(&d, "Alpha", &tmp.path().join("a")).await?;
    let s = session(&d, &id, "Waits").await?;
    let base = store.db().event_store().last_seq().await?;
    let (mut tab, _) = asked(&d).await?;
    let mut plain = global(&d, &format!("since_seq={base}")).await?;
    edit(&store, &s, paused).await?;
    event(&store, &s).await?;
    assert_eq!(rows(&next(&mut tab).await?).len(), 1);
    let mut got = frames(&mut plain, Duration::from_secs(20), 1).await?;
    got.extend(frames(&mut plain, ms(300), usize::MAX).await?);
    let seqs: Vec<_> = got.iter().map(|f| f["seq"].as_u64()).collect();
    assert_eq!(seqs, [Some(base + 1)], "{got:#?}");
    assert!(got.iter().all(|f| f.get("attention").is_none()));
    drop((tab, plain));
    d.shutdown().await;
    Ok(())
}

/// Two writes to a session that waits give one frame: a row's time falls back to one that no
/// write moves, and an event that changes nothing gives no frame.
#[tokio::test]
async fn two_writes_to_a_session_that_waits_give_one_frame() -> TestResult {
    let tmp = TempDir::new()?;
    let d = boot(&tmp.path().join("data"), quick()).await?;
    let (id, store) = project(&d, "Alpha", &tmp.path().join("a")).await?;
    let s = session(&d, &id, "Waits").await?;
    let watch = Arc::clone(&d.state().attention);
    let (mut tab, _) = asked(&d).await?;
    edit(&store, &s, paused).await?;
    event(&store, &s).await?;
    assert_eq!(rows(&next(&mut tab).await?).len(), 1);
    // The session's own time moves; nothing that waits changes.
    let before = watch.reads();
    edit(&store, &s, |s| s.brief = "Another brief".to_owned()).await?;
    event(&store, &s).await?;
    until("the read after", || watch.reads() > before).await?;
    assert!(attention(&mut tab, ms(300)).await?.is_empty());
    drop(tab);
    d.shutdown().await;
    Ok(())
}

/// With no tab that asked, pokes read nothing and nothing is kept; the first tab causes one
/// read, and once the last one left nothing is kept again, so the next first tab waits for one
/// read and then gets its frame.
#[tokio::test]
async fn no_tab_no_read_and_nothing_kept_once_the_last_tab_left() -> TestResult {
    let tmp = TempDir::new()?;
    let d = boot(&tmp.path().join("data"), quick()).await?;
    let (id, store) = project(&d, "Alpha", &tmp.path().join("a")).await?;
    let s = session(&d, &id, "Waits").await?;
    let watch = Arc::clone(&d.state().attention);
    edit(&store, &s, paused).await?;
    // A tab that did not ask still relays the events, and they poke: once the event stored
    // before it came is replayed to it, it listens.
    let base = store.db().event_store().last_seq().await?;
    event(&store, &s).await?;
    let mut plain = global(&d, &format!("since_seq={base}")).await?;
    assert_eq!(
        frames(&mut plain, Duration::from_secs(20), 1).await?.len(),
        1
    );
    let before = watch.pokes();
    for _ in 0..3 {
        event(&store, &s).await?;
    }
    until("the relayed pokes", || watch.pokes() >= before + 3).await?;
    // Longer than a settle and a floor: no read comes.
    tokio::time::sleep(ms(600)).await;
    assert_eq!((watch.reads(), watch.keeps_snapshot()), (0, false));
    let (tab, _) = asked(&d).await?;
    assert_eq!((watch.reads(), watch.keeps_snapshot()), (1, true));
    drop(tab);
    until("nothing kept", || !watch.keeps_snapshot()).await?;
    watch.poke();
    tokio::time::sleep(ms(600)).await;
    assert_eq!((watch.reads(), watch.keeps_snapshot()), (1, false));
    let (tab, first) = asked(&d).await?;
    assert_eq!(watch.reads(), 2);
    assert_eq!(rows(&first), [(s.id.0.clone(), "Waits".to_owned())]);
    drop((tab, plain));
    d.shutdown().await;
    Ok(())
}

/// A request that is not a GET and answered 2xx pokes, and so does a recorded trigger firing;
/// a GET, a refused write and a socket's upgrade do not.
#[tokio::test]
async fn writes_answered_2xx_and_trigger_firings_poke_and_nothing_else_does() -> TestResult {
    let tmp = TempDir::new()?;
    let d = boot(&tmp.path().join("data"), quick()).await?;
    let watch = Arc::clone(&d.state().attention);
    let root = tmp.path().join("a");
    let (id, store) = project(&d, "Alpha", &root).await?;
    let before = watch.pokes();
    assert_eq!(
        call(&d, Method::GET, "/api/attention", Value::Null).await?,
        StatusCode::OK
    );
    assert_eq!(
        call(&d, Method::GET, "/api/projects", Value::Null).await?,
        StatusCode::OK
    );
    let refused = call(&d, Method::POST, "/api/projects", json!({})).await?;
    assert!(refused.is_client_error(), "{refused}");
    let tab = global(&d, "attention=1").await?;
    assert_eq!(
        watch.pokes(),
        before,
        "reads, refusals and upgrades never poke"
    );
    let launch = json!({"project_id": null, "project_name": null, "flow_id": null,
        "title": "Run", "brief": "{call}", "yolo_enabled": false, "turns": []});
    let body = json!({"name": "T", "enabled": true, "kind": {"kind": "local_call"},
        "daily_ceiling": 5, "overlap": "queue", "launch": launch});
    let uri = format!("/api/projects/{id}/triggers");
    let trigger: TriggerConfig = serde_json::from_value(send(&d, Method::POST, &uri, body).await?)?;
    assert_eq!(watch.pokes(), before + 1, "a write answered 2xx pokes once");
    let ctx = TriggerRenderContext::default();
    let key = "call:key:a".to_owned();
    let fired = fire(d.state(), &store, &trigger, key, &ctx, now_utc_ms()).await?;
    assert!(fired.is_some(), "the firing is recorded");
    assert!(watch.pokes() > before + 1, "a recorded firing pokes");
    drop(tab);
    d.shutdown().await;
    Ok(())
}

/// A project whose read times out keeps its rows (no frame: nothing changed) and is read
/// again by itself once it can be; a project whose folder is gone loses its rows.
#[tokio::test]
async fn a_project_unreadable_for_a_moment_keeps_its_rows_and_a_gone_folder_loses_them()
-> TestResult {
    let tmp = TempDir::new()?;
    let d = boot(&tmp.path().join("data"), quick()).await?;
    let (a_root, b_root) = (tmp.path().join("a"), tmp.path().join("b"));
    let (a_id, a) = project(&d, "Alpha", &a_root).await?;
    let (b_id, b) = project(&d, "Beta", &b_root).await?;
    let (sa, sb) = (
        session(&d, &a_id, "A").await?,
        session(&d, &b_id, "B").await?,
    );
    edit(&a, &sa, paused).await?;
    edit(&b, &sb, paused).await?;
    let watch = Arc::clone(&d.state().attention);
    let (mut tab, first) = asked(&d).await?;
    assert_eq!(rows(&first).len(), 2);
    // Renamed with no poke, then every connection of Beta's store is held: its read times out
    // and its last whole facts stand in.
    edit(&b, &sb, |s| s.title = "B renamed".to_owned()).await?;
    let pool = b.db().pool();
    let mut held = Vec::new();
    for _ in 0..pool.options().get_max_connections() {
        held.push(pool.acquire().await?);
    }
    watch.poke();
    until("the read that left Beta out", || watch.reads() >= 2).await?;
    assert!(attention(&mut tab, ms(300)).await?.is_empty());
    // Free again, and nothing pokes: the watch reads Beta again by itself.
    drop(held);
    let mut shown = rows(&next(&mut tab).await?);
    shown.sort_unstable();
    let want = [
        (sa.id.0.clone(), "A".to_owned()),
        (sb.id.0.clone(), "B renamed".to_owned()),
    ];
    assert_eq!(shown, want);
    std::fs::rename(&a_root, tmp.path().join("a_moved"))?;
    watch.poke();
    assert_eq!(rows(&next(&mut tab).await?), [want[1].clone()]);
    drop(tab);
    d.shutdown().await;
    Ok(())
}

/// The app's own list of workspaces unreadable: no frame and the last snapshot stays; the
/// watch lives on and reads again by itself.
#[tokio::test]
async fn an_unreadable_list_of_workspaces_publishes_nothing_and_the_watch_goes_on() -> TestResult {
    let tmp = TempDir::new()?;
    let d = boot(&tmp.path().join("data"), quick()).await?;
    let (id, store) = project(&d, "Alpha", &tmp.path().join("a")).await?;
    let s = session(&d, &id, "Waits").await?;
    let watch = Arc::clone(&d.state().attention);
    let (mut tab, _) = asked(&d).await?;
    let db = d.state().db.pool();
    sqlx::query("ALTER TABLE workspaces RENAME TO workspaces_away")
        .execute(db)
        .await?;
    edit(&store, &s, paused).await?;
    watch.poke();
    until("the failed read", || watch.reads() >= 2).await?;
    assert!(attention(&mut tab, ms(300)).await?.is_empty());
    assert!(watch.keeps_snapshot(), "the last snapshot stays");
    sqlx::query("ALTER TABLE workspaces_away RENAME TO workspaces")
        .execute(db)
        .await?;
    assert_eq!(rows(&next(&mut tab).await?), [(s.id.0, "Waits".to_owned())]);
    drop(tab);
    d.shutdown().await;
    Ok(())
}

/// A store the hub attaches after the tab came pokes once it is replayed: what was stored while
/// the daemon had no store open over it reaches the tab with no write.
#[tokio::test]
async fn a_store_attached_late_pokes_once_it_is_replayed() -> TestResult {
    let tmp = TempDir::new()?;
    let d = boot(&tmp.path().join("data"), quick()).await?;
    let root = tmp.path().join("a");
    let (id, store) = project(&d, "Alpha", &root).await?;
    let s = session(&d, &id, "Waits").await?;
    let (mut tab, first) = asked(&d).await?;
    assert!(rows(&first).is_empty());
    drop(store);
    d.state().workspaces.evict(&root).await;
    let others = WorkspaceStores::new();
    let other = others.open(&root).await?;
    edit(&other, &s, paused).await?;
    event(&other, &s).await?;
    drop(other);
    others.evict(&root).await;
    d.state().workspaces.open(&root).await?;
    assert_eq!(
        rows(&next(&mut tab).await?),
        [(s.id.0.clone(), "Waits".to_owned())]
    );
    drop(tab);
    d.shutdown().await;
    Ok(())
}

/// The tab is subscribed only once its socket's first pass listens to every open store: while a
/// long replay blocks on the socket, no read runs yet, and a change made before the pass ends is
/// in the tab's first frame even with no poke.
#[tokio::test]
async fn a_tab_is_not_read_for_until_its_first_pass_listens_to_the_stores() -> TestResult {
    let tmp = TempDir::new()?;
    let d = boot(&tmp.path().join("data"), quick()).await?;
    let (id, store) = project(&d, "Alpha", &tmp.path().join("a")).await?;
    let s = session(&d, &id, "Waits").await?;
    let watch = Arc::clone(&d.state().attention);
    let detail = "x".repeat(64 * 1024);
    for _ in 0..200 {
        let ev = SessionEvent::LimitReached {
            kind: LimitKind::Rounds,
            detail: detail.clone(),
            turn_id: None,
        };
        let new = NewEvent::session(s.id.clone(), None, ev);
        store.db().event_store().append(new).await?;
    }
    let mut tab = global(&d, "attention=1").await?;
    tokio::time::sleep(ms(300)).await;
    assert_eq!(
        watch.reads(),
        0,
        "no read while the first pass still replays"
    );
    edit(&store, &s, paused).await?;
    assert_eq!(rows(&next(&mut tab).await?), [(s.id.0, "Waits".to_owned())]);
    assert_eq!(watch.reads(), 1);
    drop(tab);
    d.shutdown().await;
    Ok(())
}

/// With the daemon's own pacing, pokes every 50 ms for two seconds give at most one read a
/// second.
#[tokio::test]
async fn two_reads_never_start_less_than_a_second_apart() -> TestResult {
    let tmp = TempDir::new()?;
    let d = boot(&tmp.path().join("data"), AttentionTiming::default()).await?;
    project(&d, "Alpha", &tmp.path().join("a")).await?;
    let watch = Arc::clone(&d.state().attention);
    let (tab, _) = asked(&d).await?;
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(2) {
        watch.poke();
        tokio::time::sleep(ms(50)).await;
    }
    let (took, reads) = (started.elapsed(), watch.reads() - 1);
    let most = took.as_millis() / 1000 + 1;
    assert!(
        reads >= 1 && u128::from(reads) <= most,
        "{reads} reads in {took:?}"
    );
    drop(tab);
    d.shutdown().await;
    Ok(())
}
