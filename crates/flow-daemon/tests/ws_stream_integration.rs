#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! End-to-end WebSocket replay and live stream verification for `GET /ws/sessions/{id}`,
//! `GET /ws/global`, and `GET /ws/invocations/{id}` (EVENTS-04).

mod support;

use std::{
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, header},
};
use flow_contracts::{
    AgentId, AgentToolName, CardId, EphemeralEvent, EphemeralPayload, EventPayload, EventStore,
    HarnessId, NewEvent, NodeId, PauseReason, Project, RunId, Session, SessionEvent, StepId,
    StoredEvent, TurnId, TurnStatus, session_runtime::InvocationKind,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon, WorkspaceEventStore, WorkspaceStore,
    event_store::WS_CLOSE_CODE_LAGGED,
};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

#[derive(Debug)]
enum WsInbound {
    Durable(Box<StoredEvent>),
    Ephemeral(Box<EphemeralEvent>),
    Close(u16, String),
}

async fn send_api(d: &RunningDaemon, method: Method, uri: &str, body: Value) -> TestResult<Value> {
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(serde_json::to_vec(&body)?))?;
    let resp = d.router().oneshot(req).await?;
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 4 << 20).await?;
    let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    if !status.is_success() {
        return Err(format!("{uri} answered {status}: {value}").into());
    }
    Ok(value)
}

async fn boot_seeded(
    data: &Path,
    ws: &Path,
) -> TestResult<(
    RunningDaemon,
    Session,
    Arc<WorkspaceStore>,
    Arc<WorkspaceEventStore>,
)> {
    let cfg = DaemonConfig {
        data_dir: data.to_path_buf(),
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    };
    let d = support::start_daemon_without_clis(support::accepted(cfg)).await?;
    let project: Project = serde_json::from_value(
        send_api(
            &d,
            Method::POST,
            "/api/projects",
            json!({"name": "WS", "description": "", "root_path": ws}),
        )
        .await?,
    )?;
    let session: Session = serde_json::from_value(
        send_api(
            &d,
            Method::POST,
            "/api/sessions",
            json!({"project_id": project.id, "title": "WS", "brief": "Goal", "yolo_enabled": false, "turns": []}),
        )
        .await?,
    )?;
    let store = d.state().workspaces.open(&project.root_path).await?;
    let event_store = Arc::clone(store.db().event_store());
    Ok((d, session, store, event_store))
}

async fn ws_open_with_origin(
    d: &RunningDaemon,
    path: &str,
    origin: Option<&str>,
) -> TestResult<Result<TcpStream, String>> {
    let host = d.addr().to_string();
    let mut stream = TcpStream::connect(d.addr()).await?;
    let origin_line = origin.map_or_else(String::new, |o| format!("Origin: {o}\r\n"));
    let req = format!(
        "GET {path} HTTP/1.1\r\nHost: {host}\r\n{origin_line}Upgrade: websocket\r\n\
         Connection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
         Sec-WebSocket-Version: 13\r\n\r\n"
    );
    stream.write_all(req.as_bytes()).await?;
    let mut head = Vec::new();
    let mut byte = [0_u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if stream.read(&mut byte).await? == 0 {
            return Err("EOF during websocket handshake".into());
        }
        head.push(byte[0]);
    }
    let head = String::from_utf8(head)?;
    if head.starts_with("HTTP/1.1 101") {
        return Ok(Ok(stream));
    }
    Ok(Err(head.lines().next().unwrap_or_default().to_owned()))
}

async fn ws_open(d: &RunningDaemon, path: &str) -> TestResult<TcpStream> {
    let origin = d.origin();
    ws_open_with_origin(d, path, Some(&origin))
        .await?
        .map_err(|line| format!("upgrade failed on {path}: {line}").into())
}

async fn ws_send_text(stream: &mut TcpStream, text: &str) -> TestResult {
    const MASK: [u8; 4] = [0x37, 0xfa, 0x21, 0x3d];
    let bytes = text.as_bytes();
    let mut frame = Vec::with_capacity(14 + bytes.len());
    frame.push(0x81);
    if let Ok(len_u8) = u8::try_from(bytes.len())
        && len_u8 <= 125
    {
        frame.push(0x80 | len_u8);
    } else if let Ok(len_u16) = u16::try_from(bytes.len()) {
        frame.push(0x80 | 126);
        frame.extend_from_slice(&len_u16.to_be_bytes());
    } else {
        frame.push(0x80 | 127);
        frame.extend_from_slice(&(bytes.len() as u64).to_be_bytes());
    }
    frame.extend_from_slice(&MASK);
    for (idx, &b) in bytes.iter().enumerate() {
        frame.push(b ^ MASK[idx & 3]);
    }
    stream.write_all(&frame).await?;
    stream.flush().await?;
    Ok(())
}

async fn ws_next_frame(stream: &mut TcpStream, idle: Duration) -> TestResult<Option<WsInbound>> {
    loop {
        let mut head = [0_u8; 2];
        match tokio::time::timeout(idle, stream.read_exact(&mut head)).await {
            Err(_) => return Ok(None),
            Ok(Err(err)) if err.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
            Ok(res) => res?,
        };
        let masked = (head[1] & 0x80) != 0;
        let len = match head[1] & 0x7f {
            126 => usize::from(stream.read_u16().await?),
            127 => usize::try_from(stream.read_u64().await?)?,
            n => usize::from(n),
        };
        let mut mask = [0_u8; 4];
        if masked {
            stream.read_exact(&mut mask).await?;
        }
        let mut payload = vec![0_u8; len];
        stream.read_exact(&mut payload).await?;
        if masked {
            for (idx, b) in payload.iter_mut().enumerate() {
                *b ^= mask[idx & 3];
            }
        }
        match head[0] & 0x0f {
            0x1 => {
                let raw: Value = serde_json::from_slice(&payload)?;
                if raw.get("seq").and_then(Value::as_u64) == Some(0) {
                    return Ok(Some(WsInbound::Ephemeral(Box::new(
                        serde_json::from_value(raw)?,
                    ))));
                }
                return Ok(Some(WsInbound::Durable(Box::new(serde_json::from_value(
                    raw,
                )?))));
            }
            0x8 => {
                let (code, reason) = if payload.len() >= 2 {
                    (
                        u16::from_be_bytes([payload[0], payload[1]]),
                        String::from_utf8_lossy(&payload[2..]).into_owned(),
                    )
                } else {
                    (1005, String::new())
                };
                return Ok(Some(WsInbound::Close(code, reason)));
            }
            _ => {}
        }
    }
}

/// The next stored event. The frame that says a session socket's replay is over is passed.
async fn next_durable(stream: &mut TcpStream, idle: Duration) -> TestResult<StoredEvent> {
    loop {
        match ws_next_frame(stream, idle).await? {
            Some(WsInbound::Durable(ev)) => return Ok(*ev),
            Some(WsInbound::Ephemeral(ev)) if ev.payload == EphemeralPayload::ReplayDone => {}
            other @ (Some(WsInbound::Ephemeral(_) | WsInbound::Close(..)) | None) => {
                return Err(format!("expected durable StoredEvent, got {other:?}").into());
            }
        }
    }
}

#[tokio::test]
async fn localhost_delivery_under_300ms_and_forced_reconnect_cursor_replay() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let (d, session, _store, event_store) = boot_seeded(data.path(), ws.path()).await?;
    let base_seq = event_store.last_seq().await?;

    let mut ses_ws = ws_open(
        &d,
        &format!("/ws/sessions/{}?since_seq={base_seq}", session.id),
    )
    .await?;
    let mut global_ws = ws_open(&d, &format!("/ws/global?since_seq={base_seq}")).await?;

    let t0 = Instant::now();
    let e1 = event_store
        .append(NewEvent::session(
            session.id.clone(),
            None,
            SessionEvent::TurnStarted {
                turn_id: TurnId::new("trn_1"),
                step_id: StepId::new("spec"),
                round: 1,
            },
        ))
        .await?;
    let got_ses = next_durable(&mut ses_ws, Duration::from_secs(2)).await?;
    let ses_latency = t0.elapsed();
    let got_global = next_durable(&mut global_ws, Duration::from_secs(2)).await?;
    let global_latency = t0.elapsed();

    assert!(
        ses_latency < Duration::from_millis(300),
        "session ws latency {ses_latency:?} >= 300ms"
    );
    assert!(
        global_latency < Duration::from_millis(300),
        "global ws latency {global_latency:?} >= 300ms"
    );
    assert_eq!(got_ses.seq, e1.seq);
    assert_eq!(got_global.seq, e1.seq);

    // Non-global card detail reaches /ws/sessions/{id} only; turn progress reaches both.
    let e2 = event_store
        .append(NewEvent::session(
            session.id.clone(),
            None,
            SessionEvent::CardDeleted {
                card_id: CardId::new("crd_1"),
                code: "C-1".to_owned(),
            },
        ))
        .await?;
    let e3 = event_store
        .append(NewEvent::session(
            session.id.clone(),
            None,
            SessionEvent::TurnProgress {
                turn_id: TurnId::new("trn_1"),
                done: 1,
                total: 2,
            },
        ))
        .await?;
    assert_eq!(
        next_durable(&mut ses_ws, Duration::from_secs(2)).await?.seq,
        e2.seq
    );
    assert_eq!(
        next_durable(&mut ses_ws, Duration::from_secs(2)).await?.seq,
        e3.seq
    );
    assert_eq!(
        next_durable(&mut global_ws, Duration::from_secs(2))
            .await?
            .seq,
        e3.seq
    );

    // Forced disconnect, missed events persisted, then cursor reconnect + live continuation.
    let cut_seq = e3.seq;
    drop(ses_ws);
    drop(global_ws);

    let e4 = event_store
        .append(NewEvent::session(
            session.id.clone(),
            None,
            SessionEvent::RoundStarted { round: 2 },
        ))
        .await?;
    let e5 = event_store
        .append(NewEvent::session(
            session.id.clone(),
            None,
            SessionEvent::CardUpdated {
                card_id: CardId::new("crd_2"),
                changed_fields: vec!["title".to_owned()],
                column: None,
            },
        ))
        .await?;
    let e6 = event_store
        .append(NewEvent::session(
            session.id.clone(),
            None,
            SessionEvent::TurnFinished {
                turn_id: TurnId::new("trn_1"),
                status: TurnStatus::Done,
            },
        ))
        .await?;

    let mut ses_re = ws_open(
        &d,
        &format!("/ws/sessions/{}?since_seq={cut_seq}", session.id),
    )
    .await?;
    let mut global_re = ws_open(&d, &format!("/ws/global?since_seq={cut_seq}")).await?;

    let mut ses_seqs = Vec::new();
    for _ in 0..3 {
        ses_seqs.push(next_durable(&mut ses_re, Duration::from_secs(2)).await?.seq);
    }
    // The replay is over before the live event, and said once.
    let done = ws_next_frame(&mut ses_re, Duration::from_secs(2)).await?;
    assert!(
        matches!(&done, Some(WsInbound::Ephemeral(ev)) if ev.payload == EphemeralPayload::ReplayDone),
        "{done:?}"
    );
    let e7 = event_store
        .append(NewEvent::session(
            session.id.clone(),
            None,
            SessionEvent::SessionPaused {
                reason: PauseReason::User,
            },
        ))
        .await?;

    ses_seqs.push(next_durable(&mut ses_re, Duration::from_secs(2)).await?.seq);
    assert_eq!(ses_seqs, vec![e4.seq, e5.seq, e6.seq, e7.seq]);
    assert!(
        ws_next_frame(&mut ses_re, Duration::from_millis(80))
            .await?
            .is_none()
    );

    let mut global_seqs = Vec::new();
    for _ in 0..3 {
        global_seqs.push(
            next_durable(&mut global_re, Duration::from_secs(2))
                .await?
                .seq,
        );
    }
    assert_eq!(global_seqs, vec![e4.seq, e6.seq, e7.seq]);

    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn follow_unfollow_filters_ephemeral_deltas_and_invocation_ws_streams_to_exit() -> TestResult
{
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let (d, session, _store, event_store) = boot_seeded(data.path(), ws.path()).await?;
    let base_seq = event_store.last_seq().await?;

    let mut ses_ws = ws_open(
        &d,
        &format!("/ws/sessions/{}?since_seq={base_seq}", session.id),
    )
    .await?;

    // Buffered deltas published before following inv_1 must stay suppressed until follow.
    for payload in [
        EphemeralPayload::ReasoningDelta {
            text: "think ".to_owned(),
        },
        EphemeralPayload::TextDelta {
            text: "chunk1 ".to_owned(),
        },
    ] {
        let mut ev = EphemeralEvent::new(100, "inv_1", payload);
        ev.session_id = Some(session.id.clone());
        event_store.publish_ephemeral(ev);
    }
    let marker1 = event_store
        .append(NewEvent::session(
            session.id.clone(),
            None,
            SessionEvent::TurnProgress {
                turn_id: TurnId::new("trn_1"),
                done: 1,
                total: 3,
            },
        ))
        .await?;
    assert_eq!(
        next_durable(&mut ses_ws, Duration::from_secs(2)).await?.seq,
        marker1.seq
    );

    // Late follower sends {"follow":"inv_1"} and receives buffered catch-up frames + live frames.
    ws_send_text(&mut ses_ws, r#"{"follow":"inv_1"}"#).await?;
    let Some(WsInbound::Ephemeral(c1)) = ws_next_frame(&mut ses_ws, Duration::from_secs(2)).await?
    else {
        return Err("expected catch-up reasoning delta".into());
    };
    let Some(WsInbound::Ephemeral(c2)) = ws_next_frame(&mut ses_ws, Duration::from_secs(2)).await?
    else {
        return Err("expected catch-up text delta".into());
    };
    assert_eq!((c1.seq, c2.seq), (0, 0));
    // The answer to a follow says it is the whole text so far.
    assert_eq!(
        c1.payload,
        EphemeralPayload::ReasoningSoFar {
            text: "think ".to_owned()
        }
    );
    assert_eq!(
        c2.payload,
        EphemeralPayload::TextSoFar {
            text: "chunk1 ".to_owned()
        }
    );

    let mut unfollowed = EphemeralEvent::new(
        101,
        "inv_other",
        EphemeralPayload::TextDelta {
            text: "noise".to_owned(),
        },
    );
    unfollowed.session_id = Some(session.id.clone());
    event_store.publish_ephemeral(unfollowed);

    let mut live = EphemeralEvent::new(
        102,
        "inv_1",
        EphemeralPayload::TextDelta {
            text: "chunk2".to_owned(),
        },
    );
    live.session_id = Some(session.id.clone());
    event_store.publish_ephemeral(live);

    let Some(WsInbound::Ephemeral(got_live)) =
        ws_next_frame(&mut ses_ws, Duration::from_secs(2)).await?
    else {
        return Err("expected live followed delta".into());
    };
    assert_eq!(got_live.invocation_id, "inv_1");
    assert_eq!(
        got_live.payload,
        EphemeralPayload::TextDelta {
            text: "chunk2".to_owned()
        }
    );

    // Unfollow inv_1 -> subsequent deltas suppressed.
    ws_send_text(&mut ses_ws, r#"{"unfollow":"inv_1"}"#).await?;
    tokio::time::sleep(Duration::from_millis(30)).await;
    let mut post_unfollow = EphemeralEvent::new(
        103,
        "inv_1",
        EphemeralPayload::TextDelta {
            text: "suppressed".to_owned(),
        },
    );
    post_unfollow.session_id = Some(session.id.clone());
    event_store.publish_ephemeral(post_unfollow);
    let marker2 = event_store
        .append(NewEvent::session(
            session.id.clone(),
            None,
            SessionEvent::TurnProgress {
                turn_id: TurnId::new("trn_1"),
                done: 2,
                total: 3,
            },
        ))
        .await?;
    assert_eq!(
        next_durable(&mut ses_ws, Duration::from_secs(2)).await?.seq,
        marker2.seq
    );

    // Standalone /ws/invocations/{id}: 404 when unknown, then full start-to-exit stream + 1000 close.
    let origin = d.origin();
    let missing = ws_open_with_origin(&d, "/ws/invocations/inv_unknown", Some(&origin)).await?;
    assert!(
        missing.as_ref().is_err_and(|line| line.contains(" 404")),
        "{missing:?}"
    );

    let run_id = RunId::new("run_solo");
    let started_ev = event_store
        .append(
            NewEvent::session(
                session.id.clone(),
                Some(run_id.clone()),
                SessionEvent::InvocationStarted {
                    invocation_id: "inv_solo".to_owned(),
                    kind: InvocationKind::Work,
                    run_id: run_id.clone(),
                    node_id: NodeId::new("dev"),
                    agent_id: AgentId::new("agt_dev"),
                    turn_id: None,
                    card_id: None,
                    iteration: 1,
                    harness_id: HarnessId::new("Hermes"),
                    model: None,
                    expected_output: None,
                },
            )
            .with_invocation("inv_solo"),
        )
        .await?;
    event_store.publish_ephemeral(EphemeralEvent::new(
        200,
        "inv_solo",
        EphemeralPayload::TextDelta {
            text: "hello ".to_owned(),
        },
    ));

    let mut inv_ws = ws_open(&d, "/ws/invocations/inv_solo").await?;
    assert_eq!(
        next_durable(&mut inv_ws, Duration::from_secs(2)).await?.seq,
        started_ev.seq
    );
    let Some(WsInbound::Ephemeral(inv_catchup)) =
        ws_next_frame(&mut inv_ws, Duration::from_secs(2)).await?
    else {
        return Err("expected invocation catch-up delta".into());
    };
    assert_eq!(
        inv_catchup.payload,
        EphemeralPayload::TextSoFar {
            text: "hello ".to_owned()
        }
    );

    event_store.publish_ephemeral(EphemeralEvent::new(
        201,
        "inv_solo",
        EphemeralPayload::TextDelta {
            text: "world".to_owned(),
        },
    ));
    let tool_ev = event_store
        .append(
            NewEvent::session(
                session.id.clone(),
                Some(run_id.clone()),
                SessionEvent::ToolCalled {
                    invocation_id: "inv_solo".to_owned(),
                    call_id: "call_1".to_owned(),
                    seq: 1,
                    tool: AgentToolName::AskAgent,
                    args_preview: "q".to_owned(),
                },
            )
            .with_invocation("inv_solo"),
        )
        .await?;
    let fin_ev = event_store
        .append(
            NewEvent::session(
                session.id.clone(),
                Some(run_id.clone()),
                SessionEvent::InvocationFinished {
                    invocation_id: "inv_solo".to_owned(),
                    run_id,
                    node_id: NodeId::new("dev"),
                    succeeded: true,
                    duration_ms: 42,
                    error_class: None,
                    output_summary: Some("done".to_owned()),
                },
            )
            .with_invocation("inv_solo"),
        )
        .await?;

    let Some(WsInbound::Ephemeral(inv_live)) =
        ws_next_frame(&mut inv_ws, Duration::from_secs(2)).await?
    else {
        return Err("expected live invocation delta".into());
    };
    assert_eq!(
        inv_live.payload,
        EphemeralPayload::TextDelta {
            text: "world".to_owned()
        }
    );
    assert_eq!(
        next_durable(&mut inv_ws, Duration::from_secs(2)).await?.seq,
        tool_ev.seq
    );
    let got_fin = next_durable(&mut inv_ws, Duration::from_secs(2)).await?;
    assert_eq!(got_fin.seq, fin_ev.seq);
    assert!(matches!(
        got_fin.payload,
        EventPayload::Session(SessionEvent::InvocationFinished { .. })
    ));

    let Some(WsInbound::Close(code, _)) =
        ws_next_frame(&mut inv_ws, Duration::from_secs(2)).await?
    else {
        return Err("expected clean 1000 close after InvocationFinished".into());
    };
    assert_eq!(code, 1000);

    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn foreign_and_missing_origin_rejected_across_all_ws_endpoints() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let (d, session, _store, _event_store) = boot_seeded(data.path(), ws.path()).await?;

    let endpoints = [
        format!("/ws/sessions/{}", session.id),
        "/ws/global".to_owned(),
        "/ws/invocations/inv_1".to_owned(),
    ];
    for path in &endpoints {
        for bad_origin in [Some("http://evil.example"), None] {
            let res = ws_open_with_origin(&d, path, bad_origin).await?;
            assert!(
                res.as_ref().is_err_and(|line| line.contains(" 403")),
                "expected 403 on {path} with origin={bad_origin:?}, got {:?}",
                res.err()
            );
        }
    }

    d.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn lagging_subscribers_beyond_10000_events_close_with_1013() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let (d, session, store, event_store) = boot_seeded(data.path(), ws.path()).await?;

    let run_id = RunId::new("run_lag");
    let first = event_store
        .append(
            NewEvent::session(
                session.id.clone(),
                Some(run_id.clone()),
                SessionEvent::InvocationStarted {
                    invocation_id: "inv_lag".to_owned(),
                    kind: InvocationKind::Work,
                    run_id,
                    node_id: NodeId::new("dev"),
                    agent_id: AgentId::new("agt_dev"),
                    turn_id: None,
                    card_id: None,
                    iteration: 1,
                    harness_id: HarnessId::new("Hermes"),
                    model: None,
                    expected_output: None,
                },
            )
            .with_invocation("inv_lag"),
        )
        .await?;

    let mut tx = store.db().pool().begin().await?;
    for _ in 0..10_005 {
        sqlx::query(
            "INSERT INTO events (ts_utc_ms, session_id, kind, payload_json) \
             VALUES (1, ?1, 'session.round_started', \
             '{\"stream\":\"session\",\"event\":{\"type\":\"round_started\",\"round\":1}}')",
        )
        .bind(session.id.as_str())
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;

    let paths = [
        format!("/ws/sessions/{}?since_seq={}", session.id, first.seq),
        format!("/ws/global?since_seq={}", first.seq),
        format!("/ws/invocations/inv_lag?since_seq={}", first.seq),
    ];
    for path in &paths {
        let mut sock = ws_open(&d, path).await?;
        let Some(WsInbound::Close(code, reason)) =
            ws_next_frame(&mut sock, Duration::from_secs(2)).await?
        else {
            return Err(format!("expected 1013 close on {path}").into());
        };
        assert_eq!(code, WS_CLOSE_CODE_LAGGED, "{path} closed with {code}");
        assert!(reason.contains("10000"), "{path} reason={reason}");
    }

    d.shutdown().await;
    Ok(())
}
