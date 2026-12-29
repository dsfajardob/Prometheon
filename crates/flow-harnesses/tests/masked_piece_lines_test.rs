#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! Streamed piece-line masking tests (MASKING-03): verifies that runtime keys split across two and
//! three streamed piece lines in Claude, Pi, and Hermes formats (plus reasoning deltas) collapse
//! into a single masked piece line of the same CLI with zero unmasked fragments in the log file,
//! channel chunks, or sealed log, while key-free streams (including split benign prefixes and
//! interleaved events), the 64 KiB wait cap, raw custom programs, and un-rebuildable fallbacks hold.

use std::{
    collections::BTreeMap,
    fmt::Write as _,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};

use flow_contracts::{
    HarnessAdapter, HarnessCommandLine, HarnessId, HarnessRegistry, HarnessRequest,
    HarnessStreamEvent, LogStream, NodeId, RawLogChunk, RunId, StreamSource, WorkspacePaths,
};
use flow_engine::{SECRET_REMOVED_MARK, collect_secret_pattern_hits, mask_secrets};
use flow_harnesses::{DefaultHarnessRegistry, HeadlessHarnessAdapter};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

type TestResult = Result<(), Box<dyn std::error::Error>>;

const ALNUM: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789ABCDEFGHJKLMNPQRSTUVWXYZ";

struct LogVisitor<'a>(&'a mut String);
impl tracing::field::Visit for LogVisitor<'_> {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        let _ = writeln!(self.0, "{}={value:?}", field.name());
    }
}

struct CaptureSubscriber(Arc<Mutex<String>>);
impl tracing::Subscriber for CaptureSubscriber {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, attrs: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        if let Ok(mut buf) = self.0.lock() {
            attrs.record(&mut LogVisitor(&mut buf));
        }
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, values: &tracing::span::Record<'_>) {
        if let Ok(mut buf) = self.0.lock() {
            values.record(&mut LogVisitor(&mut buf));
        }
    }
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        if let Ok(mut buf) = self.0.lock() {
            event.record(&mut LogVisitor(&mut buf));
        }
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

fn daemon_logs() -> String {
    static LOGS: OnceLock<Arc<Mutex<String>>> = OnceLock::new();
    let buf = LOGS.get_or_init(|| {
        let buf = Arc::new(Mutex::new(String::new()));
        let _ = tracing::dispatcher::set_global_default(tracing::Dispatch::new(CaptureSubscriber(
            Arc::clone(&buf),
        )));
        buf
    });
    match buf.lock() {
        Ok(guard) => guard.clone(),
        Err(poisoned) => poisoned.into_inner().clone(),
    }
}

struct Rng(u64);
impl Rng {
    fn word(&mut self, len: usize) -> String {
        let mut out = String::with_capacity(len);
        out.push('7');
        for _ in 1..len {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            out.push(char::from(ALNUM[((self.0 >> 33) as usize) % ALNUM.len()]));
        }
        out
    }
}

struct PieceSecrets {
    prefix: String,
    key_two: String,
    key_three: String,
    reason_two: String,
    reason_three: String,
    forbidden: Vec<String>,
}

fn make_secrets() -> Result<PieceSecrets, Box<dyn std::error::Error>> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../definitions/secret-patterns.json");
    let doc: Value = serde_json::from_str(&std::fs::read_to_string(path)?)?;
    let shape = doc["key_shapes"]
        .as_array()
        .and_then(|arr| arr.first())
        .ok_or("missing key_shapes[0]")?;
    let prefix = shape["prefix"].as_str().ok_or("missing prefix")?.to_owned();
    let min_len = usize::try_from(shape["min_length"].as_u64().ok_or("missing min_length")?)?;

    let mut rng = Rng(0x2026_1222_0303_9911);
    let b1 = rng.word(min_len + 8);
    let b2 = rng.word(min_len + 12);
    let b3 = rng.word(min_len + 8);
    let b4 = rng.word(min_len + 12);
    let (key_two, key_three) = (format!("{prefix}{b1}"), format!("{prefix}{b2}"));
    let (reason_two, reason_three) = (format!("{prefix}{b3}"), format!("{prefix}{b4}"));
    let forbidden = vec![
        key_two.clone(),
        key_three.clone(),
        reason_two.clone(),
        reason_three.clone(),
        b1,
        b2,
        b3,
        b4,
    ];
    Ok(PieceSecrets {
        prefix,
        key_two,
        key_three,
        reason_two,
        reason_three,
        forbidden,
    })
}

fn assert_no_secret_or_piece(
    label: &str,
    text: &str,
    secrets: &PieceSecrets,
    dropped_lines: &[String],
    require_mark: bool,
) {
    if require_mark {
        assert!(
            text.contains(SECRET_REMOVED_MARK),
            "{label}: missing mark in {text:?}"
        );
    }
    let hits = collect_secret_pattern_hits(text);
    assert!(hits.is_empty(), "{label}: scan hits {hits:?} in {text:?}");
    for line in dropped_lines {
        assert!(
            !text.contains(line.as_str()),
            "{label}: raw piece line survived in {text:?}"
        );
    }
    for secret in &secrets.forbidden {
        assert!(!text.contains(secret.as_str()), "{label}: leaked {text:?}");
        for win in secret.as_bytes().windows(8) {
            assert!(
                !text.as_bytes().windows(8).any(|cand| cand == win),
                "{label}: leaked 8-byte slice in {text:?}"
            );
        }
    }
}

fn claude_text_piece(piece: &str) -> String {
    json!({
        "type": "stream_event",
        "event": { "type": "content_block_delta", "delta": { "type": "text_delta", "text": piece } }
    })
    .to_string()
}

fn claude_reasoning_piece(piece: &str) -> String {
    json!({
        "type": "stream_event",
        "event": { "type": "content_block_delta", "delta": { "type": "thinking_delta", "thinking": piece } }
    })
    .to_string()
}

fn pi_text_piece(piece: &str) -> String {
    json!({
        "type": "message_update",
        "assistantMessageEvent": { "type": "text_delta", "delta": piece }
    })
    .to_string()
}

fn hermes_text_piece(piece: &str) -> String {
    json!({ "type": "text_delta", "delta": piece }).to_string()
}

fn act(action: Value) -> String {
    Value::Object(serde_json::Map::from_iter([(
        "fake_cli".to_owned(),
        action,
    )]))
    .to_string()
}

fn build_fixture_request(
    dir: &Path,
    tag: &str,
    harness: Option<&str>,
    fixture_body: &str,
) -> Result<(HarnessRequest, PathBuf), Box<dyn std::error::Error>> {
    let ws = dir.join(format!("ws_{tag}"));
    std::fs::create_dir_all(&ws)?;
    let fixture_file = dir.join(format!("{tag}.jsonl"));
    std::fs::write(&fixture_file, fixture_body)?;
    let paths = WorkspacePaths::of(&ws);
    let run_id = RunId::from(format!("run_{tag}"));
    let node_id = NodeId::from("piece_worker");
    let log_file = paths
        .run_logs_dir(&run_id)
        .ok_or("bad run_id")?
        .join("piece_worker.log");
    let scratch_dir = paths
        .run_scratch_dir(&run_id, &node_id)
        .ok_or("bad scratch")?;
    let fake = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/fake-cli-provider.mjs")
        .canonicalize()?;
    let mut command_line = HarnessCommandLine {
        program: "node".to_owned(),
        args: vec![
            fake.to_string_lossy().into_owned(),
            "--no-deliverable".to_owned(),
        ],
        ..HarnessCommandLine::default()
    };
    command_line.env.set.insert(
        "FAKE_CLI_STREAM_FIXTURE".to_owned(),
        fixture_file.to_string_lossy().into_owned(),
    );
    let req = HarnessRequest {
        run_id,
        node_id,
        iteration: 1,
        harness_id: harness.map(HarnessId::new),
        command_line,
        output_globs: Vec::new(),
        workdir: ws,
        scratch_dir,
        log_file: log_file.clone(),
        inputs: BTreeMap::new(),
        tool_access: None,
    };
    Ok((req, log_file))
}

#[tokio::test]
async fn collapses_two_and_three_piece_keys_across_claude_pi_hermes_and_reasoning() -> TestResult {
    let _ = daemon_logs();
    let secrets = make_secrets()?;
    let tmp = TempDir::new()?;
    let reg = DefaultHarnessRegistry::default();

    let (k2_a, k2_b) = secrets.key_two.split_at(secrets.prefix.len() + 9);
    let cut1 = secrets.prefix.len() + 8;
    let cut2 = cut1 + 10;
    let (k3_a, k3_b, k3_c) = (
        &secrets.key_three[..cut1],
        &secrets.key_three[cut1..cut2],
        &secrets.key_three[cut2..],
    );

    let (r2_a, r2_b) = secrets.reason_two.split_at(secrets.prefix.len() + 9);
    let (r3_a, r3_b, r3_c) = (
        &secrets.reason_three[..cut1],
        &secrets.reason_three[cut1..cut2],
        &secrets.reason_three[cut2..],
    );

    type PieceEncoder = fn(&str) -> String;
    let formats: [(&str, PieceEncoder); 3] = [
        ("ClaudeCode", claude_text_piece),
        ("Pi", pi_text_piece),
        ("Hermes", hermes_text_piece),
    ];

    for (harness_name, encode_text) in formats {
        let backend = reg
            .get(&HarnessId::new(harness_name))
            .ok_or("missing harness")?;
        let text_p1 = encode_text(&format!("Answer two={k2_a}"));
        let text_p2 = encode_text(&format!("{k2_b} ok."));
        let text_mid = encode_text(" Clean bridge. ");
        let text_p3 = encode_text(&format!("Three={k3_a}"));
        let text_p4 = encode_text(k3_b);
        let text_p5 = encode_text(&format!("{k3_c} end."));
        let whole_answer = format!(
            "Answer two={} ok. Clean bridge. Three={} end.",
            secrets.key_two, secrets.key_three
        );

        let mut lines = Vec::new();
        let mut dropped = vec![
            text_p1.clone(),
            text_p2.clone(),
            text_p3.clone(),
            text_p4.clone(),
            text_p5.clone(),
        ];
        let mut whole_reasoning = String::new();

        if harness_name == "ClaudeCode" {
            let rp1 = claude_reasoning_piece(&format!("Think two={r2_a}"));
            let rp2 = claude_reasoning_piece(&format!("{r2_b};"));
            let rmid = claude_reasoning_piece(" step ");
            let rp3 = claude_reasoning_piece(&format!("three={r3_a}"));
            let rp4 = claude_reasoning_piece(r3_b);
            let rp5 = claude_reasoning_piece(&format!("{r3_c}."));
            whole_reasoning = format!(
                "Think two={}; step three={}.",
                secrets.reason_two, secrets.reason_three
            );
            dropped.extend([
                rp1.clone(),
                rp2.clone(),
                rp3.clone(),
                rp4.clone(),
                rp5.clone(),
            ]);
            lines.extend([rp1, rp2, rmid, rp3, rp4, rp5]);
        }
        lines.extend([text_p1, text_p2, text_mid, text_p3, text_p4, text_p5]);

        let (req, log_file) = build_fixture_request(
            tmp.path(),
            harness_name,
            Some(harness_name),
            &lines.join("\n"),
        )?;
        let (log_tx, mut log_rx) = mpsc::channel::<RawLogChunk>(64);
        let outcome = HeadlessHarnessAdapter::default()
            .execute(req, log_tx, CancellationToken::new())
            .await?;

        let log_text = std::fs::read_to_string(&log_file)?;
        assert_no_secret_or_piece(harness_name, &log_text, &secrets, &dropped, true);

        let mut sealed = Vec::new();
        while let Some(chunk) = log_rx.recv().await {
            assert!(!chunk.bytes.is_empty(), "empty chunk");
            let chunk_str = String::from_utf8_lossy(&chunk.bytes);
            assert_no_secret_or_piece(harness_name, &chunk_str, &secrets, &dropped, false);
            // Telemetry notes (the run's times) are live state, never part of the sealed log.
            if chunk.stream == LogStream::System
                && flow_contracts::HarnessTelemetryNote::from_log_line(&chunk_str).is_some()
            {
                continue;
            }
            sealed.extend_from_slice(&chunk.bytes);
        }
        let sealed_text = String::from_utf8(sealed)?;
        assert_eq!(sealed_text, log_text);

        let mut joined_text = String::new();
        let mut joined_reasoning = String::new();
        let mut text_piece_lines = 0_usize;
        let mut reasoning_piece_lines = 0_usize;
        for raw_line in sealed_text.lines() {
            let evs = backend.parse_stream_line(raw_line, StreamSource::Stdout);
            for ev in evs {
                if let HarnessStreamEvent::TextDelta { text } = ev {
                    text_piece_lines += 1;
                    joined_text.push_str(&text);
                } else if let HarnessStreamEvent::ReasoningDelta { text } = ev {
                    reasoning_piece_lines += 1;
                    joined_reasoning.push_str(&text);
                }
            }
        }
        // 2-piece key -> 1 line, clean bridge -> 1 line, 3-piece key -> 1 line = 3 lines total.
        assert_eq!(
            text_piece_lines, 3,
            "{harness_name} collapsed text line count"
        );
        assert_eq!(joined_text, mask_secrets(&whole_answer));
        assert_eq!(outcome.stdout_text, mask_secrets(&whole_answer));
        if harness_name == "ClaudeCode" {
            assert_eq!(reasoning_piece_lines, 3);
            assert_eq!(joined_reasoning, mask_secrets(&whole_reasoning));
        }
    }
    assert_no_secret_or_piece("daemon logs", &daemon_logs(), &secrets, &[], false);
    Ok(())
}

#[tokio::test]
async fn key_free_runs_and_split_benign_prefixes_stay_byte_for_byte_with_order_preserved()
-> TestResult {
    let secrets = make_secrets()?;
    let tmp = TempDir::new()?;
    let half_prefix = &secrets.prefix[..secrets.prefix.len().saturating_sub(1).max(1)];
    let rest_prefix = &secrets.prefix[half_prefix.len()..];

    let lines = [
        json!({ "type": "session_start", "session_id": "s_clean" }).to_string(),
        hermes_text_piece(&format!("Word begins {half_prefix}")),
        json!({ "type": "system", "note": "interleaved-1" }).to_string(),
        hermes_text_piece(&format!(
            "{rest_prefix}7short not a key, and {}",
            secrets.prefix
        )),
        json!({ "type": "usage", "usage": { "input_tokens": 12, "output_tokens": 8 } }).to_string(),
        hermes_text_piece("brief tail."),
    ];
    let expected = format!("{}\n", lines.join("\n"));
    let (req, log_file) =
        build_fixture_request(tmp.path(), "clean_order", Some("Hermes"), &expected)?;
    let (log_tx, mut log_rx) = mpsc::channel::<RawLogChunk>(32);
    let outcome = HeadlessHarnessAdapter::default()
        .execute(req, log_tx, CancellationToken::new())
        .await?;

    assert_eq!(outcome.exit_code, 0);
    assert_eq!(std::fs::read(&log_file)?, expected.as_bytes());
    let mut from_channel = Vec::new();
    while let Some(chunk) = log_rx.recv().await {
        if chunk.stream == LogStream::Stdout {
            from_channel.extend_from_slice(&chunk.bytes);
        }
    }
    assert_eq!(from_channel, expected.as_bytes());
    Ok(())
}

#[tokio::test]
async fn waits_only_while_undecided_caps_at_64k_and_keeps_custom_programs_as_read() -> TestResult {
    let secrets = make_secrets()?;
    let tmp = TempDir::new()?;

    // 1. Decided piece leaves immediately before EOF; undecided waits and caps at 64 KiB (counts as removed).
    let gate_decided = tmp.path().join("gate_decided");
    let gate_end = tmp.path().join("gate_end");
    let undecided_half = &secrets.key_two[..secrets.prefix.len() + 8];
    let filler_line = json!({ "type": "system", "pad": "x".repeat(4096) }).to_string();
    let mut script = vec![
        hermes_text_piece("Immediate decided hello. "),
        act(json!({ "wait_for_file": gate_decided, "timeout_ms": 8000 })),
        hermes_text_piece(&format!("Held {undecided_half}")),
    ];
    for _ in 0..17 {
        script.push(filler_line.clone());
    }
    script.push(act(
        json!({ "wait_for_file": gate_end, "timeout_ms": 8000 }),
    ));

    let (req, log_file) =
        build_fixture_request(tmp.path(), "wait_cap", Some("Hermes"), &script.join("\n"))?;
    let (log_tx, mut log_rx) = mpsc::channel::<RawLogChunk>(128);
    let run = tokio::spawn(async move {
        HeadlessHarnessAdapter::default()
            .execute(req, log_tx, CancellationToken::new())
            .await
    });

    // Clean decided piece arrives while the process is still waiting at `gate_decided`.
    let first = tokio::time::timeout(Duration::from_secs(5), log_rx.recv())
        .await?
        .ok_or("closed before decided line")?;
    assert!(String::from_utf8_lossy(&first.bytes).contains("Immediate decided hello."));

    std::fs::write(&gate_decided, "go")?;
    // Before `gate_end` is touched, >64 KiB forces a flush treating the undecided half as removed.
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut mid_out = String::new();
    while Instant::now() < deadline && !mid_out.contains(SECRET_REMOVED_MARK) {
        if let Ok(Some(chunk)) =
            tokio::time::timeout(Duration::from_millis(200), log_rx.recv()).await
        {
            let text = String::from_utf8_lossy(&chunk.bytes);
            assert_no_secret_or_piece("64k cap chunk", &text, &secrets, &[], false);
            mid_out.push_str(&text);
        }
    }
    assert_no_secret_or_piece("64k cap mid-run flush", &mid_out, &secrets, &[], true);
    std::fs::write(&gate_end, "done")?;
    let _ = run.await??;
    assert_no_secret_or_piece(
        "64k cap log file",
        &std::fs::read_to_string(&log_file)?,
        &secrets,
        &[],
        true,
    );

    // 2. Custom program without a harness class emits partial mid-line bytes immediately as read.
    let custom_gate = tmp.path().join("custom_gate");
    let custom_script = [
        act(json!({ "write": "mid-line-as-read" })),
        act(json!({ "wait_for_file": custom_gate, "timeout_ms": 8000 })),
        act(json!({ "write": " tail\n" })),
    ];
    let (req_custom, _) =
        build_fixture_request(tmp.path(), "custom_raw", None, &custom_script.join("\n"))?;
    let (tx_c, mut rx_c) = mpsc::channel::<RawLogChunk>(16);
    let custom_run = tokio::spawn(async move {
        HeadlessHarnessAdapter::default()
            .execute(req_custom, tx_c, CancellationToken::new())
            .await
    });
    let raw_chunk = tokio::time::timeout(Duration::from_secs(5), rx_c.recv())
        .await?
        .ok_or("missing custom chunk")?;
    assert_eq!(raw_chunk.bytes, b"mid-line-as-read");
    std::fs::write(&custom_gate, "go")?;
    let custom_out = custom_run.await??;
    assert_eq!(custom_out.stdout_text, "mid-line-as-read tail");
    Ok(())
}

#[tokio::test]
async fn drops_unrebuildable_piece_lines_and_writes_runner_mark_with_clean_errors_and_logs()
-> TestResult {
    let _ = daemon_logs();
    let secrets = make_secrets()?;
    let tmp = TempDir::new()?;

    let (part_a, part_b) = secrets.key_two.split_at(secrets.prefix.len() + 9);
    let line_a = claude_text_piece(&format!("Cannot rebuild {part_a}"));
    // Two JSON strings equal to `tail_piece` -> not uniquely rebuildable!
    let tail_piece = format!("{part_b} stop");
    let line_b = json!({
        "type": "stream_event",
        "event": {
            "type": "content_block_delta",
            "delta": { "type": "text_delta", "text": tail_piece, "duplicate": tail_piece }
        }
    })
    .to_string();
    let err_line =
        json!({ "type": "error", "message": format!("boom {}", secrets.key_three) }).to_string();

    let (req, log_file) = build_fixture_request(
        tmp.path(),
        "fallback_mark",
        Some("ClaudeCode"),
        &[line_a.clone(), line_b.clone(), err_line].join("\n"),
    )?;
    let (log_tx, mut log_rx) = mpsc::channel::<RawLogChunk>(32);
    let outcome = HeadlessHarnessAdapter::default()
        .execute(req, log_tx, CancellationToken::new())
        .await?;

    assert_eq!(outcome.exit_code, 1);
    let dropped = [line_a, line_b];
    assert_no_secret_or_piece(
        "fallback outcome",
        &outcome.stdout_text,
        &secrets,
        &dropped,
        true,
    );

    let mut saw_runner_mark = false;
    let mut stdout_log = String::new();
    while let Some(chunk) = log_rx.recv().await {
        let text = String::from_utf8_lossy(&chunk.bytes);
        assert_no_secret_or_piece("fallback chunk", &text, &secrets, &dropped, false);
        match chunk.stream {
            LogStream::Stdout => stdout_log.push_str(&text),
            LogStream::System => {
                if text.lines().any(|l| l == SECRET_REMOVED_MARK) {
                    saw_runner_mark = true;
                }
            }
            LogStream::Stderr => {}
        }
    }
    assert!(saw_runner_mark, "expected runner system line with mark");
    assert!(
        !stdout_log.contains("text_delta"),
        "piece lines must be dropped"
    );
    let file_text = std::fs::read_to_string(&log_file)?;
    assert_no_secret_or_piece("fallback log file", &file_text, &secrets, &dropped, true);
    assert!(!file_text.contains("text_delta"));
    assert_no_secret_or_piece("daemon logs", &daemon_logs(), &secrets, &dropped, false);
    Ok(())
}
