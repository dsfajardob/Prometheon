#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! End-to-end runner masking tests (MASKING-02): verifies that single-write and paused two-write
//! runtime keys, numbered PEM listings, removed diff lines, search context lines, runner-quoted
//! CLI errors, and session-record telemetry notes are masked before parsing, logging, or returning,
//! while key-free streams (including a final line without a newline) stay byte-for-byte intact.

use std::{
    collections::BTreeMap,
    fmt::Write as _,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};

use flow_contracts::{
    AgentInvocation, CliHarnessBackend, ContractError, EffortId, HarnessAdapter,
    HarnessCapabilities, HarnessCommandLine, HarnessDescriptor, HarnessId, HarnessOutcome,
    HarnessRegistry, HarnessRequest, HarnessStreamEvent, HarnessTelemetryNote, LogStream, NodeId,
    QuotaStatus, RawLogChunk, RunId, ScratchFile, SessionRecordLocator, StreamSource,
    TelemetryReportingState, WorkspacePaths,
};
use flow_engine::{SECRET_REMOVED_MARK, collect_secret_pattern_hits};
use flow_harnesses::{ClaudeCodeHarness, CodexHarness, HeadlessHarnessAdapter};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

type TestResult = Result<(), Box<dyn std::error::Error>>;

const ALNUM: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789ABCDEFGHJKLMNPQRSTUVWXYZ";
const B64: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZabcdefghjkmnpqrstuvwxyz23456789+/";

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

fn daemon_log_buffer() -> &'static Arc<Mutex<String>> {
    static LOGS: OnceLock<Arc<Mutex<String>>> = OnceLock::new();
    LOGS.get_or_init(|| {
        let buf = Arc::new(Mutex::new(String::new()));
        let _ = tracing::dispatcher::set_global_default(tracing::Dispatch::new(CaptureSubscriber(
            Arc::clone(&buf),
        )));
        buf
    })
}

fn snapshot_daemon_logs() -> String {
    match daemon_log_buffer().lock() {
        Ok(guard) => guard.clone(),
        Err(poisoned) => poisoned.into_inner().clone(),
    }
}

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
            let pick = ((self.0 >> 33) as usize) % alphabet.len();
            out.push(char::from(alphabet[pick]));
        }
        out
    }
}

struct RuntimeSecrets {
    prefix: String,
    var_name: String,
    single_key: String,
    split_key: String,
    var_secret: String,
    pem_listing: String,
    forbidden: Vec<String>,
}

fn build_runtime_secrets() -> Result<RuntimeSecrets, Box<dyn std::error::Error>> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../definitions/secret-patterns.json");
    let doc: Value = serde_json::from_str(&std::fs::read_to_string(path)?)?;
    let shape = doc["key_shapes"]
        .as_array()
        .and_then(|arr| arr.first())
        .ok_or("missing key_shapes[0]")?;
    let prefix = shape["prefix"].as_str().ok_or("missing prefix")?.to_owned();
    let min_len = usize::try_from(shape["min_length"].as_u64().ok_or("missing min_length")?)?;
    let marker = doc["line_markers"]
        .as_array()
        .and_then(|arr| arr.first())
        .ok_or("missing line_markers[0]")?;
    let starts = marker["starts"].as_str().ok_or("missing starts")?;
    let ends = marker["ends"].as_str().ok_or("missing ends")?;
    let var_name = doc["key_variables"]
        .as_array()
        .and_then(|arr| arr.first())
        .and_then(Value::as_str)
        .ok_or("missing key_variables[0]")?
        .to_owned();

    let mut rng = Rng(0x51EC_2E70_2026_1222);
    let body_single = rng.text(ALNUM, min_len + 6, true);
    let body_split = rng.text(ALNUM, min_len + 10, true);
    let var_secret = rng.text(ALNUM, 22, true);
    let pem_a = rng.text(B64, 48, false);
    let pem_b = rng.text(B64, 48, false);
    let single_key = format!("{prefix}{body_single}");
    let split_key = format!("{prefix}{body_split}");
    let pem_listing =
        format!("1\t{starts}RSA {ends}\n2\t{pem_a}\n3\t{pem_b}\n4\t-----END RSA {ends}");
    let forbidden = vec![
        single_key.clone(),
        split_key.clone(),
        body_single,
        body_split,
        var_secret.clone(),
        pem_a,
        pem_b,
    ];
    Ok(RuntimeSecrets {
        prefix,
        var_name,
        single_key,
        split_key,
        var_secret,
        pem_listing,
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
    for item in &secrets.forbidden {
        assert!(!text.contains(item.as_str()), "{label}: leaked in {text:?}");
        for win in item.as_bytes().windows(10) {
            assert!(
                !text.as_bytes().windows(10).any(|cand| cand == win),
                "{label}: leaked 10-byte window in {text:?}"
            );
        }
    }
}

fn act(action: Value) -> String {
    Value::Object(serde_json::Map::from_iter([(
        "fake_cli".to_owned(),
        action,
    )]))
    .to_string()
}

fn make_request(
    workspace: &Path,
    run_tag: &str,
    harness_id: Option<HarnessId>,
    script: &[String],
    scratch_files: Vec<ScratchFile>,
) -> Result<(HarnessRequest, PathBuf), Box<dyn std::error::Error>> {
    let paths = WorkspacePaths::of(workspace);
    let run_id = RunId::from(run_tag);
    let node_id = NodeId::from("scrub_worker");
    let log_file = paths
        .run_logs_dir(&run_id)
        .ok_or("bad run_id")?
        .join(format!("{}.log", node_id.as_str()));
    let scratch_dir = paths
        .run_scratch_dir(&run_id, &node_id)
        .ok_or("bad scratch_dir")?;
    std::fs::create_dir_all(workspace)?;
    let fake = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/fake-cli-provider.mjs")
        .canonicalize()?;
    let mut command_line = HarnessCommandLine {
        program: "node".to_owned(),
        args: vec![
            fake.to_string_lossy().into_owned(),
            "--no-deliverable".to_owned(),
        ],
        scratch_files,
        ..HarnessCommandLine::default()
    };
    command_line
        .env
        .set
        .insert("FAKE_CLI_STREAM_SCRIPT".to_owned(), script.join("\n"));
    let req = HarnessRequest {
        run_id,
        node_id,
        iteration: 1,
        harness_id,
        command_line,
        output_globs: Vec::new(),
        workdir: workspace.to_path_buf(),
        scratch_dir,
        log_file: log_file.clone(),
        inputs: BTreeMap::new(),
        tool_access: None,
    };
    Ok((req, log_file))
}

#[tokio::test]
async fn masks_single_and_split_keys_numbered_pem_diff_and_search_across_logs_events_and_outcome()
-> TestResult {
    let _ = daemon_log_buffer();
    let secrets = build_runtime_secrets()?;
    let tmp = TempDir::new()?;

    let line_listing = json!({
        "type": "user",
        "message": { "content": [{ "type": "tool_result", "tool_name": "Read", "content": secrets.pem_listing }] }
    })
    .to_string();
    let line_diff = json!({
        "type": "user",
        "message": { "content": [{ "type": "tool_result", "tool_name": "Diff", "content": format!("-{}", secrets.single_key) }] }
    })
    .to_string();
    let line_search = json!({
        "type": "assistant",
        "message": { "content": [{
            "type": "tool_use",
            "id": "c1",
            "name": "Bash",
            "input": { "cmd": format!("rg -C1 key . => src/.env-12-{}={} app-4-{}", secrets.var_name, secrets.var_secret, secrets.single_key) }
        }] }
    })
    .to_string();
    let result_line = format!(
        "{}\n",
        json!({
            "type": "result",
            "result": format!("single={} split={}", secrets.single_key, secrets.split_key),
            "listing": secrets.pem_listing,
            "diff": format!("-{}", secrets.single_key),
            "search": format!("cfg/.env-12-{}={}", secrets.var_name, secrets.var_secret),
            "usage": { "input_tokens": 30, "output_tokens": 15 }
        })
    );
    let split_pos = result_line
        .find(&secrets.split_key)
        .ok_or("split_key in result_line")?
        + secrets.prefix.len()
        + 12;
    let (first_half, second_half) = result_line.split_at(split_pos);

    let script = [
        line_listing,
        line_diff,
        line_search,
        act(json!({ "write_stderr": format!("quota warning for {}\n", secrets.single_key) })),
        act(json!({ "write": first_half })),
        act(json!({ "sleep_ms": 75 })),
        act(json!({ "write": second_half })),
    ];
    let (req, log_file) = make_request(
        &tmp.path().join("ws"),
        "run_scrub_01",
        Some(HarnessId::new("ClaudeCode")),
        &script,
        Vec::new(),
    )?;
    assert!(
        log_file
            .to_string_lossy()
            .contains(".prometheon/runs/run_scrub_01/logs")
    );

    let (log_tx, mut log_rx) = mpsc::channel::<RawLogChunk>(64);
    let outcome: HarnessOutcome = HeadlessHarnessAdapter::default()
        .execute(req, log_tx, CancellationToken::new())
        .await?;

    let log_text = std::fs::read_to_string(&log_file)?;
    assert_clean("run log file", &log_text, &secrets, true);

    let mut joined_stdout = String::new();
    let mut joined_stderr = String::new();
    while let Some(chunk) = log_rx.recv().await {
        assert!(!chunk.bytes.is_empty(), "empty RawLogChunk emitted");
        let piece = String::from_utf8_lossy(&chunk.bytes);
        assert_clean("log chunk", &piece, &secrets, false);
        match chunk.stream {
            LogStream::Stdout => joined_stdout.push_str(&piece),
            LogStream::Stderr => joined_stderr.push_str(&piece),
            LogStream::System => {}
        }
    }
    assert_clean("joined stdout chunks", &joined_stdout, &secrets, true);
    assert_clean("joined stderr chunks", &joined_stderr, &secrets, true);

    let mut parsed_count = 0_usize;
    for (source, raw) in [
        (StreamSource::Stdout, &joined_stdout),
        (StreamSource::Stderr, &joined_stderr),
    ] {
        for line in raw.lines() {
            for ev in ClaudeCodeHarness.parse_stream_line(line, source) {
                parsed_count += 1;
                let encoded = serde_json::to_string(&ev)?;
                assert_clean("parsed stream event", &encoded, &secrets, false);
            }
        }
    }
    assert!(
        parsed_count >= 5,
        "expected parsed stream events, got {parsed_count}"
    );

    assert_clean("stdout_text", &outcome.stdout_text, &secrets, true);
    let out_json = serde_json::to_string(&outcome.stdout_json.ok_or("missing stdout_json")?)?;
    assert_clean("stdout_json", &out_json, &secrets, true);
    let quota_json = serde_json::to_string(&outcome.quota_status)?;
    assert_clean("quota_status", &quota_json, &secrets, true);
    assert_clean("daemon logs", &snapshot_daemon_logs(), &secrets, false);
    Ok(())
}

/// Wraps `CodexHarness` so `parse_session_record_line` surfaces a quota message read from the
/// CLI's session record file into the runner's telemetry note (`system_chunk` / `write_system_line`).
struct RecordNoteHarness(PathBuf);

impl CliHarnessBackend for RecordNoteHarness {
    fn harness_id(&self) -> HarnessId {
        CodexHarness.harness_id()
    }
    fn class_name(&self) -> &'static str {
        CodexHarness.class_name()
    }
    fn display_name(&self) -> &'static str {
        CodexHarness.display_name()
    }
    fn binary_name(&self) -> &'static str {
        CodexHarness.binary_name()
    }
    fn capabilities(&self) -> Vec<String> {
        CodexHarness.capabilities()
    }
    fn build_agent_invocation_args(
        &self,
        model: &str,
        effort: Option<EffortId>,
        system_prompt: &str,
        prompt: &str,
        extra: &[String],
    ) -> Vec<String> {
        CodexHarness.build_agent_invocation_args(model, effort, system_prompt, prompt, extra)
    }
    fn live_usage_reporting(&self) -> TelemetryReportingState {
        TelemetryReportingState::NotReportedUntilEnd
    }
    fn build_invocation(&self, task: &AgentInvocation) -> HarnessCommandLine {
        CodexHarness.build_invocation(task)
    }
    fn parse_stream_line(&self, line: &str, source: StreamSource) -> Vec<HarnessStreamEvent> {
        CodexHarness.parse_stream_line(line, source)
    }
    fn session_record_locator(&self, session_id: &str) -> Option<SessionRecordLocator> {
        Some(SessionRecordLocator {
            search_dirs: vec![self.0.to_string_lossy().into_owned()],
            file_name_suffix: format!("-{session_id}.jsonl"),
        })
    }
    fn parse_session_record_line(&self, line: &str) -> Vec<HarnessStreamEvent> {
        let Ok(val) = serde_json::from_str::<Value>(line) else {
            return Vec::new();
        };
        val.get("record_warning")
            .and_then(Value::as_str)
            .map(|msg| HarnessStreamEvent::Quota {
                status: QuotaStatus::Warning {
                    message: msg.to_owned(),
                },
            })
            .into_iter()
            .collect()
    }
}

struct SingleHarnessRegistry(Arc<dyn CliHarnessBackend>, HarnessDescriptor);
impl HarnessRegistry for SingleHarnessRegistry {
    fn get(&self, id: &HarnessId) -> Option<Arc<dyn CliHarnessBackend>> {
        (id == &self.0.harness_id()).then(|| Arc::clone(&self.0))
    }
    fn descriptor(&self, id: &HarnessId) -> Option<HarnessDescriptor> {
        (id == &self.0.harness_id()).then(|| self.1.clone())
    }
    fn all(&self) -> Vec<Arc<dyn CliHarnessBackend>> {
        vec![Arc::clone(&self.0)]
    }
    fn descriptors(&self) -> Vec<HarnessDescriptor> {
        vec![self.1.clone()]
    }
}

#[tokio::test]
async fn masks_runner_error_lines_session_file_notes_returned_errors_and_daemon_logs() -> TestResult
{
    let _ = daemon_log_buffer();
    let secrets = build_runtime_secrets()?;
    let tmp = TempDir::new()?;

    // 1. CLI exits 0 after reporting a stream error + unknown event carrying secrets.
    let err_script = [
        json!({ "type": "mystery_trace", "detail": secrets.single_key }).to_string(),
        json!({ "type": "error", "message": format!("auth failed for {}", secrets.split_key) })
            .to_string(),
    ];
    let (req_err, log_err) = make_request(
        &tmp.path().join("ws-err"),
        "run_scrub_err",
        None,
        &err_script,
        Vec::new(),
    )?;
    let (tx_err, mut rx_err) = mpsc::channel(32);
    let out_err = HeadlessHarnessAdapter::default()
        .execute(req_err, tx_err, CancellationToken::new())
        .await?;
    assert_eq!(out_err.exit_code, 1);
    assert_clean(
        "exit-0 error stdout_text",
        &out_err.stdout_text,
        &secrets,
        true,
    );
    let log_err_text = std::fs::read_to_string(&log_err)?;
    assert!(log_err_text.contains("[harness] the CLI reported an error and exited 0:"));
    assert_clean("exit-0 error log file", &log_err_text, &secrets, true);
    let mut sys_err = String::new();
    while let Some(chunk) = rx_err.recv().await {
        let piece = String::from_utf8_lossy(&chunk.bytes);
        assert_clean("exit-0 error chunk", &piece, &secrets, false);
        if chunk.stream == LogStream::System {
            sys_err.push_str(&piece);
        }
    }
    assert_clean("exit-0 system lines", &sys_err, &secrets, true);

    // 2. Returned ContractError when an attached MCP tool server fails quoting a secret.
    let mcp_script = [act(json!({
        "write_stderr": format!("MCP server '{}' failed to connect\n", secrets.single_key)
    }))];
    let mcp_scratch = vec![ScratchFile {
        relative_path: "mcp.json".to_owned(),
        contents: "{}".to_owned(),
    }];
    let (req_mcp, log_mcp) = make_request(
        &tmp.path().join("ws-mcp"),
        "run_scrub_mcp",
        None,
        &mcp_script,
        mcp_scratch,
    )?;
    let (tx_mcp, mut rx_mcp) = mpsc::channel(32);
    let mcp_res = HeadlessHarnessAdapter::default()
        .execute(req_mcp, tx_mcp, CancellationToken::new())
        .await;
    let Err(ContractError::Harness(returned_err)) = mcp_res else {
        return Err(format!("expected ContractError::Harness, got {mcp_res:?}").into());
    };
    assert_clean("returned ContractError", &returned_err, &secrets, true);
    assert_clean(
        "mcp log file",
        &std::fs::read_to_string(&log_mcp)?,
        &secrets,
        true,
    );
    while let Some(chunk) = rx_mcp.recv().await {
        assert_clean(
            "mcp chunk",
            &String::from_utf8_lossy(&chunk.bytes),
            &secrets,
            false,
        );
    }

    // 3. Note read from a CLI's session record file (live channel + cut-run log file).
    let sessions_dir = tmp.path().join("codex-sessions");
    let record_file = sessions_dir.join("2026/12/22/rollout-thr_mask.jsonl");
    let stop_gate = tmp.path().join("stop.gate");
    let record_line = json!({
        "record_warning": format!("session quota note {}", secrets.split_key)
    })
    .to_string();
    let rec_script = [
        json!({ "type": "thread.started", "thread_id": "thr_mask" }).to_string(),
        act(json!({ "append_file": record_file, "line": record_line })),
        act(json!({ "wait_for_file": stop_gate, "timeout_ms": 10000 })),
    ];
    let backend: Arc<dyn CliHarnessBackend> = Arc::new(RecordNoteHarness(sessions_dir));
    let desc = HarnessDescriptor {
        multi_agent: None,
        harness_id: backend.harness_id(),
        harness_class: backend.class_name().to_owned(),
        display_name: backend.display_name().to_owned(),
        binary_name: backend.binary_name().to_owned(),
        capabilities: HarnessCapabilities::default(),
        commands: Vec::new(),
        models: Vec::new(),
        default_model: None,
        install_hint: None,
        checked_versions: None,
        polling_tools: Vec::new(),
    };
    let adapter =
        HeadlessHarnessAdapter::with_registry(Arc::new(SingleHarnessRegistry(backend, desc)));
    let (req_rec, log_rec) = make_request(
        &tmp.path().join("ws-rec"),
        "run_scrub_rec",
        Some(CodexHarness.harness_id()),
        &rec_script,
        Vec::new(),
    )?;
    let cancel = CancellationToken::new();
    let (tx_rec, mut rx_rec) = mpsc::channel(64);
    let run_task = tokio::spawn({
        let cancel = cancel.clone();
        async move { adapter.execute(req_rec, tx_rec, cancel).await }
    });

    let deadline = Instant::now() + Duration::from_secs(8);
    let mut live_note_text = String::new();
    while Instant::now() < deadline {
        if let Ok(Some(chunk)) =
            tokio::time::timeout(Duration::from_millis(250), rx_rec.recv()).await
        {
            let text = String::from_utf8_lossy(&chunk.bytes).into_owned();
            assert_clean("session record chunk", &text, &secrets, false);
            if chunk.stream == LogStream::System
                && text
                    .lines()
                    .any(|l| HarnessTelemetryNote::from_log_line(l).is_some())
            {
                live_note_text.push_str(&text);
                break;
            }
        }
    }
    assert_clean("live session record note", &live_note_text, &secrets, true);

    cancel.cancel();
    let _ = run_task.await?;
    while let Some(chunk) = rx_rec.recv().await {
        assert_clean(
            "cut session chunk",
            &String::from_utf8_lossy(&chunk.bytes),
            &secrets,
            false,
        );
    }
    assert_clean(
        "cut session log file",
        &std::fs::read_to_string(&log_rec)?,
        &secrets,
        true,
    );
    assert_clean("daemon logs", &snapshot_daemon_logs(), &secrets, false);
    Ok(())
}

#[tokio::test]
async fn preserves_key_free_stream_byte_for_byte_including_unterminated_final_line() -> TestResult {
    let secrets = build_runtime_secrets()?;
    let expected = format!(
        "Commit 3f9a2c1 (+12 -3) passed 48 checks in 1.2s — café 日本語\n\
         Run id run_01jf9a2c10 stays untouched\n\
         last line without break and benign {}short",
        secrets.prefix
    );
    let script = [
        act(json!({ "write": &expected[..42] })),
        act(json!({ "sleep_ms": 25 })),
        act(json!({ "write": &expected[42..] })),
    ];
    let tmp = TempDir::new()?;
    let (req, log_file) = make_request(
        &tmp.path().join("ws-clean"),
        "run-clean-01",
        None,
        &script,
        Vec::new(),
    )?;
    let (log_tx, mut log_rx) = mpsc::channel::<RawLogChunk>(32);
    let outcome = HeadlessHarnessAdapter::default()
        .execute(req, log_tx, CancellationToken::new())
        .await?;

    assert_eq!(outcome.exit_code, 0);
    assert_eq!(std::fs::read(&log_file)?, expected.as_bytes());

    let mut channel_bytes = Vec::new();
    while let Some(chunk) = log_rx.recv().await {
        assert!(!chunk.bytes.is_empty(), "empty chunk emitted");
        if chunk.stream == LogStream::Stdout {
            channel_bytes.extend_from_slice(&chunk.bytes);
        }
    }
    assert_eq!(channel_bytes, expected.as_bytes());
    assert_eq!(outcome.stdout_text, expected);
    Ok(())
}

/// EPC-018 epic gate R2: a Data answer with a long number after a key variable's name. The stream
/// masks the CLI's line before it is read, and the answer is JSON inside that line's `result`
/// string: it still reads as a JSON object, passes the Data check, and holds the mark there.
#[tokio::test]
async fn a_data_answer_with_a_number_after_a_key_name_still_reads_as_json() -> TestResult {
    use flow_contracts::projects_agents::{DataFieldDef, DataFieldType};
    let secrets = build_runtime_secrets()?;
    let tmp = TempDir::new()?;
    let (name, number) = (&secrets.var_name, "1234567890".repeat(2));
    let answer = format!(
        "{{\"{name}\": {number}, \"note\": \"use {}\", \"count\": 3}}",
        secrets.single_key
    );
    let line = json!({ "type": "result", "result": answer, "usage": { "input_tokens": 3, "output_tokens": 2 } });
    let (req, log_file) = make_request(
        &tmp.path().join("ws"),
        "run_data_01",
        Some(HarnessId::new("ClaudeCode")),
        &[line.to_string()],
        Vec::new(),
    )?;
    let (log_tx, mut log_rx) = mpsc::channel::<RawLogChunk>(64);
    let outcome = HeadlessHarnessAdapter::default()
        .execute(req, log_tx, CancellationToken::new())
        .await?;
    while log_rx.recv().await.is_some() {}

    let value: Value = serde_json::from_str(&outcome.stdout_text)?;
    let field = |name: &str, field_type| DataFieldDef {
        name: name.to_owned(),
        field_type,
        required: true,
        description: None,
    };
    let fields = [
        field("count", DataFieldType::Number),
        field("note", DataFieldType::Text),
    ];
    let findings = flow_engine::output_checks::data_field_findings(&fields, &value);
    assert!(findings.is_empty(), "{findings:?}");
    let note = format!("use {SECRET_REMOVED_MARK}");
    let want = json!({ name.as_str(): SECRET_REMOVED_MARK, "note": note, "count": 3 });
    assert_eq!(value, want);
    let result = (outcome.stdout_json.as_ref()).and_then(|j| j["result"].as_str());
    assert_eq!(
        serde_json::from_str::<Value>(result.ok_or("no result")?)?,
        want
    );
    let log = std::fs::read_to_string(&log_file)?;
    assert_clean("run log file", &log, &secrets, true);
    assert!(!log.contains(&number) && !outcome.stdout_text.contains(&number));
    Ok(())
}

/// EPC-018 epic gate R1: "Bearer" and a plain word is a sentence and stays whole in the run log
/// and the answer; a token after "Bearer" (built here, with a digit) is masked.
#[tokio::test]
async fn a_bearer_sentence_stays_whole_in_the_run_log_and_a_bearer_token_goes() -> TestResult {
    let tmp = TempDir::new()?;
    let token = format!("{}{}", "abcdefghijklmnop", 7 * 11);
    let sentence = "Add Bearer authentication to the API";
    let said = format!("{sentence}; send Bearer {token}");
    let script = [
        json!({ "type": "assistant", "message": { "content": [{ "type": "text", "text": said }] } })
            .to_string(),
        json!({ "type": "result", "result": sentence }).to_string(),
    ];
    let (req, log_file) = make_request(
        &tmp.path().join("ws"),
        "run_bearer_01",
        Some(HarnessId::new("ClaudeCode")),
        &script,
        Vec::new(),
    )?;
    let (log_tx, mut log_rx) = mpsc::channel::<RawLogChunk>(64);
    let outcome = HeadlessHarnessAdapter::default()
        .execute(req, log_tx, CancellationToken::new())
        .await?;
    while log_rx.recv().await.is_some() {}
    let log = std::fs::read_to_string(&log_file)?;
    let kept = format!("{sentence}; send Bearer {SECRET_REMOVED_MARK}");
    assert!(log.contains(&kept) && !log.contains(&token), "{log}");
    assert!(log.contains(&format!("\"result\":\"{sentence}\"")), "{log}");
    assert_eq!(outcome.stdout_text, sentence);
    Ok(())
}
