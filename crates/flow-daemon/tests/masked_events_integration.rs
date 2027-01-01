#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! End-to-end event-store, live ephemeral frame, and CodeExecutor masking tests (MASKING-04).

mod support;

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use axum::{
    body::{to_bytes, Body},
    http::{header, Method, Request, StatusCode},
};
use flow_contracts::{
    default_ports_for_kind, ports, AssetStore, Blake3Hash, CodeLanguage, EdgeKind, EphemeralEvent,
    EphemeralPayload, EventFilter, EventPayload, EventStore, FlowEdge, FlowGraph, FlowId, FlowNode,
    FlowValue, InvocationProgressEvent, LiveToolCall, LiveWorkerState, LogStream, NewEvent, NodeId,
    NodeKind, NodePosition, OutputKind, PortId, Project, RunEvent, RunId, Session, SessionEvent,
    SessionId, StartRunResponse, StepId, StoredEvent, TurnId, WorkspacePaths,
};
use flow_daemon::{
    event_store::EventRecvOutcome, live_progress::clean_line, DaemonConfig, RunningDaemon,
    WorkspaceDb, LOCK_FILE_NAME,
};
use flow_engine::{collect_secret_pattern_hits, mask_secrets, SECRET_REMOVED_MARK};
use flow_git_cas::FsAssetStore;
use serde_json::{json, Value};
use tempfile::TempDir;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const ALNUM: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789ABCDEFGHJKLMNPQRSTUVWXYZ";
const B64: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZabcdefghjkmnpqrstuvwxyz23456789+/";

struct Rng(u64);

impl Rng {
    fn text(&mut self, alphabet: &[u8], len: usize, digit_first: bool) -> String {
        let mut out = String::with_capacity(len);
        for idx in 0..len {
            if idx == 0 && digit_first {
                out.push('7');
                continue;
            }
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            out.push(char::from(
                alphabet[((self.0 >> 33) as usize) % alphabet.len()],
            ));
        }
        out
    }
}

struct RuntimeSecrets {
    prefix: String,
    event_key: String,
    var_assign: String,
    pem_block: String,
    ans_key: String,
    rea_key: String,
    log_key: String,
    stderr_key: String,
    stdout_key: String,
    forbidden: Vec<String>,
}

fn build_runtime_secrets() -> TestResult<RuntimeSecrets> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../definitions/secret-patterns.json");
    let doc: Value = serde_json::from_str(&std::fs::read_to_string(path)?)?;
    let shape = doc["key_shapes"]
        .as_array()
        .and_then(|a| a.first())
        .ok_or("missing key_shapes[0]")?;
    let prefix = shape["prefix"].as_str().ok_or("missing prefix")?.to_owned();
    let min_len = usize::try_from(shape["min_length"].as_u64().ok_or("missing min_length")?)?;
    let var_name = doc["key_variables"]
        .as_array()
        .and_then(|a| a.first())
        .and_then(Value::as_str)
        .ok_or("missing key_variables[0]")?;
    let marker = doc["line_markers"]
        .as_array()
        .and_then(|a| a.first())
        .ok_or("missing line_markers[0]")?;
    let starts = marker["starts"].as_str().ok_or("missing starts")?;
    let ends = marker["ends"].as_str().ok_or("missing ends")?;
    let close = starts.replace("BEGIN", "END");

    let mut rng = Rng(0x2026_1222_0404_7788);
    let b_ev = rng.text(ALNUM, min_len + 8, true);
    let b_var = rng.text(ALNUM, 22, true);
    let pem_1 = rng.text(B64, 48, false);
    let pem_2 = rng.text(B64, 48, false);
    let b_ans = rng.text(ALNUM, min_len + 10, true);
    let b_rea = rng.text(ALNUM, min_len + 10, true);
    let b_log = rng.text(ALNUM, min_len + 8, true);
    let b_err = rng.text(ALNUM, min_len + 10, true);
    let b_out = rng.text(ALNUM, min_len + 8, true);

    let event_key = format!("{prefix}{b_ev}");
    let var_assign = format!("{var_name}={b_var}");
    let pem_block = format!("{starts}RSA {ends}\n{pem_1}\n{pem_2}\n{close}RSA {ends}");
    let ans_key = format!("{prefix}{b_ans}");
    let rea_key = format!("{prefix}{b_rea}");
    let log_key = format!("{prefix}{b_log}");
    let stderr_key = format!("{prefix}{b_err}");
    let stdout_key = format!("{prefix}{b_out}");

    let forbidden = vec![
        event_key.clone(),
        b_ev,
        b_var,
        pem_1,
        pem_2,
        ans_key.clone(),
        b_ans,
        rea_key.clone(),
        b_rea,
        log_key.clone(),
        b_log,
        stderr_key.clone(),
        b_err,
        stdout_key.clone(),
        b_out,
    ];
    Ok(RuntimeSecrets {
        prefix,
        event_key,
        var_assign,
        pem_block,
        ans_key,
        rea_key,
        log_key,
        stderr_key,
        stdout_key,
        forbidden,
    })
}

fn assert_clean(label: &str, text: &str, secrets: &RuntimeSecrets, require_mark: bool) {
    if require_mark {
        assert!(
            text.contains(SECRET_REMOVED_MARK),
            "{label}: expected {SECRET_REMOVED_MARK} in {text:?}"
        );
    }
    let hits = collect_secret_pattern_hits(text);
    assert!(hits.is_empty(), "{label}: scan hits {hits:?} in {text:?}");
    for secret in &secrets.forbidden {
        assert!(
            !text.contains(secret.as_str()),
            "{label}: leaked in {text:?}"
        );
        for win in secret.as_bytes().windows(10) {
            assert!(
                !text.as_bytes().windows(10).any(|cand| cand == win),
                "{label}: leaked 10-byte window in {text:?}"
            );
        }
    }
}

#[tokio::test]
async fn appended_events_and_previews_mask_runtime_keys_and_match_subscriber_frames() -> TestResult
{
    let secrets = build_runtime_secrets()?;
    let tmp = TempDir::new()?;
    let ws_db = WorkspaceDb::connect(&WorkspacePaths::of(tmp.path()).store_db).await?;
    let store = std::sync::Arc::clone(ws_db.event_store());

    let mut sub = store.subscribe();
    let mut lag_sub = store.subscribe_lag_aware();

    let run_id = RunId::from("run_mask_ev");
    let session_id = SessionId::from("ses_mask_ev");
    let node_id = NodeId::from("node_mask_ev");
    let events_to_append = vec![
        NewEvent::run(
            run_id.clone(),
            Some(session_id.clone()),
            RunEvent::NodeLogChunk {
                run_id: run_id.clone(),
                node_id: node_id.clone(),
                stream: LogStream::Stderr,
                text: format!("trace {} and {}", secrets.event_key, secrets.var_assign),
                timestamp_unix_ms: 1_700_000_000_001,
            },
        ),
        NewEvent::run(
            run_id.clone(),
            Some(session_id.clone()),
            RunEvent::NodeOutputProduced {
                run_id: run_id.clone(),
                node_id: node_id.clone(),
                port_id: PortId::from(ports::HARNESS_OUT_RESULT),
                value: FlowValue::Json(json!({
                    "key": secrets.event_key,
                    "assign": secrets.var_assign,
                    "pem": secrets.pem_block,
                })),
            },
        ),
        NewEvent::session(
            session_id.clone(),
            Some(run_id.clone()),
            SessionEvent::ErrorOccurred {
                scope: "worker".to_owned(),
                message: format!("failed with {}", secrets.pem_block),
                details: Some(format!("detail {}", secrets.event_key)),
            },
        ),
    ];

    let mut appended = Vec::new();
    for ev in events_to_append {
        let stored = store.append(ev).await?;
        let live_a = sub.recv().await?;
        let EventRecvOutcome::Event(live_b) = lag_sub.recv().await else {
            return Err("expected lag-aware event".into());
        };
        assert_eq!(live_a, stored, "broadcast frame must equal stored return");
        assert_eq!(*live_b, stored, "lag-aware frame must equal stored return");
        appended.push(stored);
    }

    let replayed = store.replay(&EventFilter::default(), 0, 10).await?;
    assert_eq!(
        replayed, appended,
        "replayed rows must equal broadcast frames"
    );

    let raw_rows: Vec<(i64, String)> =
        sqlx::query_as("SELECT seq, payload_json FROM events ORDER BY seq ASC")
            .fetch_all(ws_db.pool())
            .await?;
    assert_eq!(raw_rows.len(), appended.len());
    for ((seq, payload_json), stored) in raw_rows.iter().zip(&appended) {
        assert_eq!(u64::try_from(*seq)?, stored.seq);
        assert_clean("events.payload_json", payload_json, &secrets, true);
    }

    // `clean_line` delegates through `event_store::preview_240` (mask first, then cut).
    let preview = clean_line(&format!("check {} ok", secrets.event_key));
    assert_clean("preview_240 via clean_line", &preview, &secrets, true);
    let boundary = clean_line(&format!("{} {}", "a".repeat(235), secrets.event_key));
    assert_clean("preview_240 boundary cut", &boundary, &secrets, false);
    Ok(())
}

#[tokio::test]
async fn ephemeral_split_answer_reasoning_and_log_keys_never_leak_live_catchup_or_finished(
) -> TestResult {
    let secrets = build_runtime_secrets()?;
    let tmp = TempDir::new()?;
    let paths = WorkspacePaths::of(tmp.path());
    let ws_db = WorkspaceDb::connect(&paths.store_db).await?;
    let assets = FsAssetStore::new(&paths.assets);
    let store = std::sync::Arc::clone(ws_db.event_store());

    let inv_id = "inv_mask_live";
    let sid = SessionId::from("ses_live");
    let rid = RunId::from("run_live");
    let nid = NodeId::from("node_live");
    sqlx::query(
        "INSERT INTO invocations (id, session_id, run_id, node_id, agent_id, started_at_utc_ms) \
         VALUES (?1, ?2, ?3, ?4, 'agt_1', 1000)",
    )
    .bind(inv_id)
    .bind(sid.as_str())
    .bind(rid.as_str())
    .bind(nid.as_str())
    .execute(ws_db.pool())
    .await?;

    let mut live_rx = store.subscribe_ephemeral();

    let (ans_a, ans_b) = secrets.ans_key.split_at(secrets.prefix.len() + 8);
    let (rea_a, rea_b) = secrets.rea_key.split_at(secrets.prefix.len() + 8);
    let whole_answer = format!(
        "Answer start {} end with benign {}",
        secrets.ans_key, secrets.prefix
    );
    let whole_reasoning = format!("Think start {} done.", secrets.rea_key);

    let mk = |ts: i64, payload: EphemeralPayload| {
        let mut ev = EphemeralEvent::new(ts, inv_id, payload);
        ev.session_id = Some(sid.clone());
        ev.run_id = Some(rid.clone());
        ev.node_id = Some(nid.clone());
        ev
    };

    // First half of answer and reasoning keys: undecided key prefix bytes must stay held.
    store.publish_ephemeral(mk(
        10,
        EphemeralPayload::TextDelta {
            text: format!("Answer start {ans_a}"),
        },
    ));
    store.publish_ephemeral(mk(
        11,
        EphemeralPayload::ReasoningDelta {
            text: format!("Think start {rea_a}"),
        },
    ));

    // Mid-stream follow_invocation catch-up must never expose held half-keys.
    let (mid_snap, mut mid_rx) = store.follow_invocation(inv_id);
    let mid_snap = mid_snap.ok_or("missing active mid_snap")?;
    assert_clean("mid_snap debug", &format!("{mid_snap:?}"), &secrets, false);
    let mut mid_text = String::new();
    let mut mid_reasoning = String::new();
    for ev in mid_snap.catchup_events(12) {
        assert_clean("mid catchup", &serde_json::to_string(&ev)?, &secrets, false);
        if let EphemeralPayload::TextSoFar { text } = ev.payload {
            mid_text = text;
        } else if let EphemeralPayload::ReasoningSoFar { text } = ev.payload {
            mid_reasoning = text;
        }
    }

    // Second halves + log line with key + progress frame with key + benign prefix held till finish.
    store.publish_ephemeral(mk(
        20,
        EphemeralPayload::TextDelta {
            text: format!("{ans_b} end with benign {}", secrets.prefix),
        },
    ));
    store.publish_ephemeral(mk(
        21,
        EphemeralPayload::ReasoningDelta {
            text: format!("{rea_b} done."),
        },
    ));
    store.publish_ephemeral(mk(
        22,
        EphemeralPayload::Log {
            stream: LogStream::Stderr,
            line: format!("log line carrying {}", secrets.log_key),
        },
    ));
    store.publish_ephemeral(mk(
        23,
        EphemeralPayload::Progress(InvocationProgressEvent {
            state: Some(LiveWorkerState::ToolCall {
                tool_name: format!("tool {}", secrets.log_key),
            }),
            last_action: Some(format!("ran {}", secrets.log_key)),
            recent_tool_calls: vec![LiveToolCall {
                seq: 1,
                name: "Bash".to_owned(),
                summary: Some(format!("echo {}", secrets.log_key)),
                ok: Some(true),
            }],
            ..InvocationProgressEvent::at(250)
        }),
    ));

    let (post_snap, _) = store.follow_invocation(inv_id);
    for ev in post_snap.ok_or("missing post_snap")?.catchup_events(25) {
        assert_clean("post catchup", &serde_json::to_string(&ev)?, &secrets, true);
    }

    let completed = store
        .finish_invocation_stream(inv_id, Some((&assets, &nid)))
        .await?
        .ok_or("expected CompletedInvocationStream")?;

    let mut live_joined_text = String::new();
    let mut live_joined_reasoning = String::new();
    let mut saw_log = false;
    let mut saw_progress = false;
    while let Ok(ev) = live_rx.try_recv() {
        let encoded = serde_json::to_string(&ev)?;
        assert_clean("live ephemeral frame", &encoded, &secrets, false);
        match ev.payload {
            EphemeralPayload::TextDelta { text } => live_joined_text.push_str(&text),
            EphemeralPayload::ReasoningDelta { text } => live_joined_reasoning.push_str(&text),
            EphemeralPayload::Log { line, .. } => {
                assert_clean("live log frame", &line, &secrets, true);
                saw_log = true;
            }
            EphemeralPayload::Progress(_) => {
                assert_clean("live progress frame", &encoded, &secrets, true);
                saw_progress = true;
            }
            EphemeralPayload::InsideChanged { .. }
            | EphemeralPayload::ReplayDone
            | EphemeralPayload::TextSoFar { .. }
            | EphemeralPayload::ReasoningSoFar { .. } => {}
        }
    }
    assert!(
        saw_log && saw_progress,
        "expected live log and progress frames"
    );

    while let Ok(ev) = mid_rx.try_recv() {
        assert_clean(
            "mid follower frame",
            &serde_json::to_string(&ev)?,
            &secrets,
            false,
        );
        if let EphemeralPayload::TextDelta { text } = ev.payload {
            mid_text.push_str(&text);
        } else if let EphemeralPayload::ReasoningDelta { text } = ev.payload {
            mid_reasoning.push_str(&text);
        }
    }

    let expected_answer = mask_secrets(&whole_answer).into_owned();
    let expected_reasoning = mask_secrets(&whole_reasoning).into_owned();
    assert_eq!(live_joined_text, expected_answer);
    assert_eq!(live_joined_reasoning, expected_reasoning);
    assert_eq!(mid_text, expected_answer);
    assert_eq!(mid_reasoning, expected_reasoning);
    assert_eq!(completed.joined_text, expected_answer);
    assert_eq!(completed.joined_reasoning, expected_reasoning);

    let (db_final, db_reasoning): (Option<String>, Option<String>) =
        sqlx::query_as("SELECT final_text, reasoning_text FROM invocations WHERE id = ?1")
            .bind(inv_id)
            .fetch_one(ws_db.pool())
            .await?;
    assert_eq!(db_final.as_deref(), Some(expected_answer.as_str()));
    assert_eq!(db_reasoning.as_deref(), Some(expected_reasoning.as_str()));

    let blob = completed.log_blob.ok_or("missing sealed log_blob")?;
    let blob_text = std::fs::read_to_string(assets.blob_path(&blob.hash)?)?;
    assert_clean("finished CAS log blob", &blob_text, &secrets, true);
    Ok(())
}

fn make_code_node(id: &str, script: &str, output_kind: OutputKind) -> FlowNode {
    let kind = NodeKind::Code {
        language: CodeLanguage::Shell,
        script: script.to_owned(),
        output_kind,
        writes_code: false,
        timeout_secs: 15,
        env_names: Vec::new(),
        reviewed: true,
        data_fields: None,
        program: None,
    };
    let (inputs, outputs) = default_ports_for_kind(&kind);
    FlowNode {
        id: NodeId::from(id),
        label: id.to_owned(),
        kind,
        position: NodePosition { x: 0.0, y: 0.0 },
        inputs,
        outputs,
        ui_meta: None,
    }
}

fn make_edge(id: &str, src: &str, src_port: &str, dst: &str, dst_port: &str) -> FlowEdge {
    FlowEdge {
        id: id.to_owned(),
        source_node: NodeId::from(src),
        source_port: PortId::from(src_port),
        target_node: NodeId::from(dst),
        target_port: PortId::from(dst_port),
        kind: EdgeKind::Forward,
        when: None,
        interaction: None,
        is_default: None,
        fan_out: None,
        handoff_mode: None,
    }
}

async fn send_http(
    d: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Option<Value>,
) -> TestResult<(StatusCode, Vec<u8>)> {
    let builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin());
    let req = match body {
        Some(v) => builder
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(serde_json::to_vec(&v)?))?,
        None => builder.body(Body::empty())?,
    };
    let resp = d.router().oneshot(req).await?;
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 4 << 20).await?.to_vec();
    if !status.is_success() {
        return Err(format!("{uri} -> {status}: {}", String::from_utf8_lossy(&bytes)).into());
    }
    Ok((status, bytes))
}

async fn send_json_ok<T: serde::de::DeserializeOwned>(
    d: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Option<Value>,
) -> TestResult<T> {
    let (_, bytes) = send_http(d, method, uri, body).await?;
    Ok(serde_json::from_slice(&bytes)?)
}

#[cfg(unix)]
#[tokio::test]
async fn code_node_masks_two_write_stderr_key_sealed_log_and_stdout_handed_to_next_node(
) -> TestResult {
    let secrets = build_runtime_secrets()?;
    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("data");
    let ws_dir = tmp.path().join("ws");
    let fixture_dir = tmp.path().join("fixture");
    std::fs::create_dir_all(&ws_dir)?;
    std::fs::create_dir_all(&fixture_dir)?;

    let (err_half_1, err_half_2) = secrets.stderr_key.split_at(secrets.prefix.len() + 8);
    let p1_file = fixture_dir.join("err_1.txt");
    let p2_file = fixture_dir.join("err_2.txt");
    let out_file = fixture_dir.join("stdout.json");
    let next_received_file = fixture_dir.join("next_stdin.json");

    std::fs::write(&p1_file, format!("stderr split {err_half_1}"))?;
    std::fs::write(&p2_file, format!("{err_half_2} finished\n"))?;
    std::fs::write(
        &out_file,
        json!({
            "text": format!("produced {}", secrets.stdout_key),
            "brief": format!("brief {}", secrets.stdout_key),
        })
        .to_string(),
    )?;

    let producer_script = format!(
        "cat >/dev/null\ncat '{}' >&2\nsleep 0.06\ncat '{}' >&2\ncat '{}'\n",
        p1_file.display(),
        p2_file.display(),
        out_file.display()
    );
    let consumer_script = format!(
        "cat > '{}'\nprintf '{{\"ok\":true}}'\n",
        next_received_file.display()
    );

    let start_kind = NodeKind::Start {};
    let (s_in, s_out) = default_ports_for_kind(&start_kind);
    let start_node = FlowNode {
        id: NodeId::from("start"),
        label: "Start".to_owned(),
        kind: start_kind,
        position: NodePosition { x: 0.0, y: 0.0 },
        inputs: s_in,
        outputs: s_out,
        ui_meta: None,
    };
    let flow = FlowGraph {
        id: FlowId::from("flw-code-mask"),
        name: "Code Mask".to_owned(),
        description: String::new(),
        nodes: vec![
            start_node,
            make_code_node("producer", &producer_script, OutputKind::Text),
            make_code_node("consumer", &consumer_script, OutputKind::Data),
        ],
        edges: vec![
            make_edge(
                "e1",
                "start",
                ports::START_OUT,
                "producer",
                ports::HARNESS_IN_PROMPT,
            ),
            make_edge(
                "e2",
                "producer",
                ports::HARNESS_OUT_TEXT,
                "consumer",
                ports::HARNESS_IN_PROMPT,
            ),
            make_edge(
                "e3",
                "producer",
                ports::HARNESS_OUT_RESULT,
                "consumer",
                ports::HARNESS_IN_FEEDBACK,
            ),
        ],
        ui_meta: None,
    };

    let daemon = support::start_daemon_without_clis(support::accepted(DaemonConfig {
        data_dir,
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    }))
    .await?;

    let _: Value = send_json_ok(
        &daemon,
        Method::POST,
        "/api/flows",
        Some(serde_json::to_value(&flow)?),
    )
    .await?;
    let started: StartRunResponse = send_json_ok(
        &daemon,
        Method::POST,
        &format!("/api/flows/{}/runs", flow.id),
        Some(json!({ "workspace_root": ws_dir })),
    )
    .await?;

    let mut run_view: Option<Value> = None;
    for _ in 0..200 {
        let body: Value = send_json_ok(
            &daemon,
            Method::GET,
            &format!("/api/runs/{}", started.run_id),
            None,
        )
        .await?;
        let status = body.pointer("/summary/status").and_then(Value::as_str);
        if matches!(status, Some("Succeeded" | "Failed" | "Cancelled")) {
            run_view = Some(body);
            break;
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    let view = run_view.ok_or("code run timed out")?;
    assert_eq!(
        view.pointer("/summary/status").and_then(Value::as_str),
        Some("Succeeded"),
        "{view}"
    );
    assert_clean("run details response", &view.to_string(), &secrets, true);

    // 1. Value handed to the next node carries `[secret removed]` on both text and result ports.
    let handed_to_next = std::fs::read_to_string(&next_received_file)?;
    assert_clean("stdin handed to next node", &handed_to_next, &secrets, true);
    let handed_json: Value = serde_json::from_str(&handed_to_next)?;
    assert_eq!(
        handed_json["prompt"].as_str(),
        Some(format!("produced {SECRET_REMOVED_MARK}").as_str())
    );
    assert_eq!(
        handed_json["inputs"]["feedback"]["Json"]["brief"].as_str(),
        Some(format!("brief {SECRET_REMOVED_MARK}").as_str())
    );

    // 2. Stored log events, sealed event, and output events in the workspace store carry the mark.
    let paths = WorkspacePaths::of(&ws_dir);
    let ws_db = WorkspaceDb::connect(&paths.store_db).await?;
    let rows: Vec<(String, String)> =
        sqlx::query_as("SELECT kind, payload_json FROM events ORDER BY seq ASC")
            .fetch_all(ws_db.pool())
            .await?;
    let mut joined_chunks = String::new();
    let mut joined_stdout = String::new();
    let mut sealed_hash: Option<Blake3Hash> = None;
    let mut saw_output = false;
    for (kind, payload_json) in &rows {
        assert_clean(
            &format!("stored event {kind}"),
            payload_json,
            &secrets,
            false,
        );
        let parsed: EventPayload = serde_json::from_str(payload_json)?;
        if let EventPayload::Run(ev) = parsed {
            match ev {
                // The printed lines stream live too (masked, checked by `assert_clean` on the
                // output); this test pins the stderr stream, split across writes.
                RunEvent::NodeLogChunk {
                    node_id,
                    text,
                    stream,
                    ..
                } if node_id.as_str() == "producer" && stream == LogStream::Stderr => {
                    joined_chunks.push_str(&text);
                }
                RunEvent::NodeLogChunk {
                    node_id,
                    text,
                    stream,
                    ..
                } if node_id.as_str() == "producer" && stream == LogStream::Stdout => {
                    joined_stdout.push_str(&text);
                }
                RunEvent::NodeLogSealed {
                    node_id, log_asset, ..
                } if node_id.as_str() == "producer" => {
                    sealed_hash = Some(log_asset.hash);
                }
                RunEvent::NodeOutputProduced { node_id, value, .. }
                    if node_id.as_str() == "producer" =>
                {
                    let val_str = serde_json::to_string(&value)?;
                    if !matches!(value, FlowValue::Workspace(_)) {
                        assert_clean("producer NodeOutputProduced", &val_str, &secrets, true);
                        saw_output = true;
                    }
                }
                RunEvent::RunStateChanged { .. }
                | RunEvent::NodeStateChanged { .. }
                | RunEvent::NodeTelemetry { .. }
                | RunEvent::NodeLogChunk { .. }
                | RunEvent::NodeOutputProduced { .. }
                | RunEvent::LoopBreakTriggered { .. }
                | RunEvent::NodeLogSealed { .. }
                | RunEvent::GuardWarning(_) => {}
            }
        }
    }
    assert!(saw_output, "expected producer NodeOutputProduced");
    assert_eq!(
        joined_chunks,
        format!("stderr split {SECRET_REMOVED_MARK} finished\n")
    );
    assert_clean("joined log chunk events", &joined_chunks, &secrets, true);
    assert!(
        !joined_stdout.is_empty(),
        "expected the printed lines to stream live"
    );
    assert_clean("joined stdout chunk events", &joined_stdout, &secrets, true);

    // 3. The sealed CAS log carries the mark. It keeps both streams in the order they arrived
    // (the printed lines and the stderr split across writes), so only each line is pinned.
    let hash = sealed_hash.ok_or("missing producer NodeLogSealed")?;
    let (_, asset_bytes) =
        send_http(&daemon, Method::GET, &format!("/api/assets/{hash}"), None).await?;
    let sealed_text = String::from_utf8(asset_bytes)?;
    assert!(
        sealed_text.contains(&format!("stderr split {SECRET_REMOVED_MARK} finished\n")),
        "sealed log lacks the masked stderr line: {sealed_text:?}"
    );
    assert!(
        sealed_text.contains(&format!("\"text\":\"produced {SECRET_REMOVED_MARK}\"")),
        "sealed log lacks the masked printed line: {sealed_text:?}"
    );
    assert_clean("sealed CAS log", &sealed_text, &secrets, true);

    ws_db.pool().close().await;
    daemon.shutdown().await;
    Ok(())
}

async fn ws_open(d: &RunningDaemon, path: &str) -> TestResult<TcpStream> {
    let host = d.addr().to_string();
    let mut stream = TcpStream::connect(d.addr()).await?;
    let req = format!(
        "GET {path} HTTP/1.1\r\nHost: {host}\r\nOrigin: http://{host}\r\nUpgrade: websocket\r\n\
         Connection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
         Sec-WebSocket-Version: 13\r\n\r\n"
    );
    stream.write_all(req.as_bytes()).await?;
    let mut head = Vec::new();
    let mut byte = [0_u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if stream.read(&mut byte).await? == 0 {
            return Err("EOF during ws handshake".into());
        }
        head.push(byte[0]);
    }
    if !head.starts_with(b"HTTP/1.1 101") {
        return Err(format!("ws upgrade failed: {}", String::from_utf8_lossy(&head)).into());
    }
    Ok(stream)
}

async fn read_ws_frame(stream: &mut TcpStream) -> TestResult<Value> {
    let mut head = [0_u8; 2];
    tokio::time::timeout(Duration::from_secs(5), stream.read_exact(&mut head)).await??;
    let len = match head[1] & 0x7f {
        126 => usize::from(stream.read_u16().await?),
        127 => usize::try_from(stream.read_u64().await?)?,
        n => usize::from(n),
    };
    let mut payload = vec![0_u8; len];
    stream.read_exact(&mut payload).await?;
    Ok(serde_json::from_slice(&payload)?)
}

#[tokio::test]
async fn key_free_events_stay_byte_for_byte_and_get_session_replay_leaves_store_db_unchanged(
) -> TestResult {
    let secrets = build_runtime_secrets()?;
    let tmp = TempDir::new()?;
    let data_dir = tmp.path().join("data");
    let ws_dir = tmp.path().join("ws");
    std::fs::create_dir_all(&ws_dir)?;

    let daemon = support::start_daemon_without_clis(support::accepted(DaemonConfig {
        data_dir,
        port: 0,
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    }))
    .await?;
    let project: Project = send_json_ok(
        &daemon,
        Method::POST,
        "/api/projects",
        Some(json!({ "name": "CleanProj", "description": "", "root_path": ws_dir })),
    )
    .await?;
    let session: Session = send_json_ok(
        &daemon,
        Method::POST,
        "/api/sessions",
        Some(json!({
            "project_id": project.id,
            "title": "Clean Session",
            "brief": "Verify byte-for-byte storage",
            "yolo_enabled": false,
            "turns": []
        })),
    )
    .await?;
    let sid = session.id.clone();

    // Close writable store handles and remove lock files so the next GET opens store.db cold & read-only.
    daemon.state().workspaces.close_all().await;
    let paths = WorkspacePaths::of(&ws_dir);
    let _ = std::fs::remove_file(paths.root.join(LOCK_FILE_NAME));
    let _ = std::fs::remove_file(paths.root.join(flow_daemon::LOCK_OWNER_FILE_NAME));

    let store_path: PathBuf = paths.store_db.clone();
    let key_free_note = format!(
        "Commit 3f9a2c1 (+12 -3) café 日本語 — benign {}short",
        secrets.prefix
    );
    let appended_payloads = vec![
        EventPayload::Session(SessionEvent::TurnStarted {
            turn_id: TurnId::from("turn_1"),
            step_id: StepId::new("s1"),
            round: 1,
        }),
        EventPayload::Run(RunEvent::NodeLogChunk {
            run_id: RunId::from("run_clean_1"),
            node_id: NodeId::from("node_1"),
            stream: LogStream::Stdout,
            text: key_free_note,
            timestamp_unix_ms: 1_700_000_123_456,
        }),
    ];
    let expected_appended_jsons: Vec<String> = appended_payloads
        .iter()
        .map(|p| serde_json::to_value(p).and_then(|v| serde_json::to_string(&v)))
        .collect::<Result<_, _>>()?;

    let all_expected_payloads = {
        let ws_db = WorkspaceDb::connect(&store_path).await?;
        let pre_count: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM events WHERE session_id = ?1")
                .bind(sid.as_str())
                .fetch_one(ws_db.pool())
                .await?;
        for payload in &appended_payloads {
            let ev = match payload {
                EventPayload::Session(se) => NewEvent::session(sid.clone(), None, se.clone()),
                EventPayload::Run(re) => {
                    NewEvent::run(RunId::from("run_clean_1"), Some(sid.clone()), re.clone())
                }
            };
            ws_db.event_store().append(ev).await?;
        }
        let stored_tail_jsons: Vec<String> = sqlx::query_scalar(
            "SELECT payload_json FROM events WHERE session_id = ?1 AND seq > ?2 ORDER BY seq ASC",
        )
        .bind(sid.as_str())
        .bind(pre_count)
        .fetch_all(ws_db.pool())
        .await?;
        assert_eq!(
            stored_tail_jsons, expected_appended_jsons,
            "key-free events must be stored byte-for-byte as before"
        );
        let all_stored = ws_db
            .event_store()
            .replay(
                &EventFilter {
                    session_id: Some(sid.clone()),
                    run_id: None,
                },
                0,
                100,
            )
            .await?;
        sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)")
            .execute(ws_db.pool())
            .await?;
        ws_db.pool().close().await;
        all_stored
            .into_iter()
            .map(|e| e.payload)
            .collect::<Vec<_>>()
    };

    let before_bytes = std::fs::read(&store_path)?;
    let before_mtime = std::fs::metadata(&store_path)?.modified()?;

    // Replay the session's events via GET on the cold read-only workspace store.
    let _: Session =
        send_json_ok(&daemon, Method::GET, &format!("/api/sessions/{sid}"), None).await?;

    let mut ws = ws_open(&daemon, &format!("/api/sessions/{sid}/ws?since_seq=0")).await?;
    let mut replayed_payloads = Vec::new();
    loop {
        let frame = read_ws_frame(&mut ws).await?;
        if frame["seq"].as_u64() == Some(0) {
            assert_eq!(frame["payload"]["type"].as_str(), Some("replay_done"));
            break;
        }
        let ev: StoredEvent = serde_json::from_value(frame)?;
        replayed_payloads.push(ev.payload);
    }
    drop(ws);
    assert_eq!(replayed_payloads, all_expected_payloads);

    assert_eq!(
        std::fs::read(&store_path)?,
        before_bytes,
        "replaying session events with GET must leave store.db bytes unchanged"
    );
    assert_eq!(
        std::fs::metadata(&store_path)?.modified()?,
        before_mtime,
        "replaying session events with GET must not touch store.db mtime"
    );
    assert!(
        !paths.root.join(flow_daemon::LOCK_OWNER_FILE_NAME).exists(),
        "GET replay must not acquire the workspace writer lock"
    );
    let flow_daemon::WorkspaceLookup::Open(opened_store) =
        daemon.state().workspaces.lookup(&ws_dir).await?
    else {
        return Err("expected read-only workspace store open after GET".into());
    };
    assert!(
        !opened_store.is_writable(),
        "GET replay must open store.db read-only"
    );
    drop(opened_store);

    daemon.shutdown().await;
    Ok(())
}

/// A key-shaped value in a JSON number (after an upper-case key name) and one in a JSON string:
/// the node run and the event are stored as JSON that still reads back, both values masked.
#[tokio::test]
async fn a_key_in_a_json_number_and_a_json_string_round_trips_through_store_and_read() -> TestResult
{
    let secrets = build_runtime_secrets()?;
    let tmp = TempDir::new()?;
    let db = WorkspaceDb::connect(&WorkspacePaths::of(tmp.path()).store_db).await?;
    let (run_id, node_id) = (RunId::from("run_json_mask"), NodeId::from("n_data"));
    let port = PortId::from(ports::HARNESS_OUT_RESULT);
    let data = FlowValue::Json(json!({
        "NEXT_PAGE_TOKEN": 12_345_678_901_234_567_u64,
        "note": format!("use {}", secrets.event_key),
        "count": 3,
    }));
    let want = FlowValue::Json(json!({
        "NEXT_PAGE_TOKEN": SECRET_REMOVED_MARK,
        "note": format!("use {SECRET_REMOVED_MARK}"),
        "count": 3,
    }));
    let flow = FlowGraph {
        id: FlowId::from("flw-json-mask"),
        name: "Json Mask".to_owned(),
        description: String::new(),
        nodes: vec![make_code_node("n_data", "true", OutputKind::Data)],
        edges: Vec::new(),
        ui_meta: None,
    };
    db.insert_run(&run_id, &flow, flow_contracts::RunStatus::Running, 1)
        .await?;
    let snapshot = flow_contracts::NodeExecutionSnapshot {
        node_id: node_id.clone(),
        status: flow_contracts::NodeRunStatus::Succeeded,
        iteration: 0,
        token_usage: flow_contracts::TokenUsage::default(),
        quota_status: flow_contracts::QuotaStatus::Healthy,
        break_reason: None,
        outputs: [(port.clone(), data.clone())].into(),
        log_asset: None,
        error: None,
        composed_prompt: None,
    };
    db.upsert_node_run(&run_id, &snapshot).await?;
    let details = db.get_run_details(&run_id).await?.ok_or("no run details")?;
    let node = (details.nodes.iter())
        .find(|n| n.node_id == node_id)
        .ok_or("no node run")?;
    assert_eq!(node.outputs.get(&port), Some(&want));

    let event = RunEvent::NodeOutputProduced {
        run_id: run_id.clone(),
        node_id,
        port_id: port,
        value: data,
    };
    let stored = (db.event_store())
        .append(NewEvent::run(run_id, None, event))
        .await?;
    let EventPayload::Run(RunEvent::NodeOutputProduced { value, .. }) = &stored.payload else {
        return Err("not the output event".into());
    };
    assert_eq!(value, &want);
    let replayed = (db.event_store())
        .replay(&EventFilter::default(), 0, 10)
        .await?;
    assert_eq!(replayed, vec![stored]);
    Ok(())
}
