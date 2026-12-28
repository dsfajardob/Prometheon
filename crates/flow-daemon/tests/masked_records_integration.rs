#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! End-to-end store-record, handoff, boundary-cut, Builder/Trial/Prompt-Lab, and read-only GET
//! masking tests (MASKING-05).

mod support;

use std::{
    collections::BTreeMap,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use async_trait::async_trait;
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    AgentConfigFile, AgentId, AgentInvocation, AgentProfile, AgentToolName, AgentToolResult,
    ArtifactRecord, ArtifactType, AssetStore, Blake3Hash, BuilderDraftAgent, BuilderDraftSnapshot,
    BuilderElementRationale, BuilderMessageRole, BuilderToolCallSummary, CliHarnessBackend,
    CliProviderDetector, ComposedPromptBundle, ComposedPromptPart, ConversationMode, EdgeKind,
    EffectivePlugin, EffortId, FlowEdge, FlowGraph, FlowId, FlowNode, FlowValue, HarnessAdapter,
    HarnessCommandLine, HarnessDescriptor, HarnessDetection, HarnessId, HarnessRegistry,
    HarnessStreamEvent, InvocationDetailResponse, JudgeVerdict, LabCell, LabExperiment,
    LibrarySourceId, LogStream, LoginState, NodeId, NodeKind, NodePosition, OutputContract,
    PluginHostModuleId, PluginId, PluginRunKind, PortId, PromptPartOrigin, QuotaStatus,
    RawLogChunk, RunId, RunStatus, Session, SessionId, StepId, StreamSource, TokenUsage,
    ToolCallRecord, ToolEndpoint, ToolGrantSet, TrialRunView, TurnId, WorkspacePaths,
    default_ports_for_kind, ports,
    projects_agents::SubmitOutputPayload,
    session_runtime::{ConcurrencySettings, InvocationKind, InvocationPlan},
    traits::{HarnessOutcome, HarnessRequest},
};
use flow_daemon::{
    AgentToolService, AppState, BuilderTokenStore, ConsultScope, DaemonConfig, DaemonDb,
    InvocationRequest, InvocationRunner, LOCK_FILE_NAME, LOCK_OWNER_FILE_NAME, LockOrigin,
    OriginPolicy, RunManager, ToolContext, WorkspaceDb, WorkspaceLookup, WorkspaceStore,
    WorkspaceStores, acquire_dir_lock, acquire_state_db_lock,
    agent_configs::persist_global_agent_profile_file_first,
    agent_executor::PlannedNode,
    build_router,
    builder_db::{AppendBuilderMessageParams, CreateBuilderChatParams},
    builder_runner, concurrency_pool, definitions, git_identity_cache,
    limit_holds::{LimitHoldScheduler, LimitProbe, ProbeResult},
    plugin_context::SavedPluginLayers,
    plugin_modules::{
        prompt_lab::store::LabStore,
        test_module::{MODULE_ID, TOOL},
    },
    run_manager::RunLaunch,
    session_driver::SessionDrivers,
    triggers_service,
};
use flow_engine::{
    ARTIFACT_DB_MAX_BYTES, SECRET_REMOVED_MARK, collect_secret_pattern_hits,
    consultations::ResolvedTalkLine, library_inject::RunPlugin,
};
use flow_harnesses::HeadlessHarnessAdapter;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use sqlx::{
    ConnectOptions, Connection, Row,
    sqlite::{SqliteConnectOptions, SqliteRow},
};
use tempfile::TempDir;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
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

#[derive(Clone)]
struct RuntimeSecrets {
    prompt_key: String,
    reasoning_key: String,
    answer_key: String,
    error_key: String,
    submit_key: String,
    tool_arg_key: String,
    tool_res_key: String,
    peer_q_key: String,
    peer_a_key: String,
    doc_key: String,
    node_out_key: String,
    cut_patch_key: String,
    saved_art_key: String,
    cut_4k_key: String,
    cut_64k_key: String,
    builder_key: String,
    trial_key: String,
    lab_key: String,
    plugin_arg_key: String,
    module_arg_key: String,
    kpi_key: String,
    var_assign: String,
    pem_block: String,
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

    let mut rng = Rng(0x2026_1222_0505_9911);
    let mut forbidden = Vec::new();
    let mut next_key = |extra: usize| {
        let body = rng.text(ALNUM, min_len + extra, true);
        let full = format!("{prefix}{body}");
        forbidden.push(full.clone());
        forbidden.push(body);
        full
    };

    let prompt_key = next_key(8);
    let reasoning_key = next_key(8);
    let answer_key = next_key(8);
    let error_key = next_key(8);
    let submit_key = next_key(8);
    let tool_arg_key = next_key(8);
    let tool_res_key = next_key(8);
    let peer_q_key = next_key(8);
    let peer_a_key = next_key(8);
    let doc_key = next_key(8);
    let node_out_key = next_key(8);
    let cut_patch_key = next_key(8);
    let saved_art_key = next_key(8);
    let cut_4k_key = next_key(10);
    let cut_64k_key = next_key(10);
    let builder_key = next_key(8);
    let trial_key = next_key(8);
    let lab_key = next_key(8);
    let plugin_arg_key = next_key(8);
    let module_arg_key = next_key(8);
    let kpi_key = next_key(8);

    let var_body = rng.text(ALNUM, 22, true);
    let var_assign = format!("{var_name}={var_body}");
    forbidden.push(var_body);

    let pem_1 = rng.text(B64, 48, false);
    let pem_2 = rng.text(B64, 48, false);
    let pem_block = format!("{starts}RSA {ends}\n{pem_1}\n{pem_2}\n{close}RSA {ends}");
    forbidden.push(pem_1);
    forbidden.push(pem_2);

    Ok(RuntimeSecrets {
        prompt_key,
        reasoning_key,
        answer_key,
        error_key,
        submit_key,
        tool_arg_key,
        tool_res_key,
        peer_q_key,
        peer_a_key,
        doc_key,
        node_out_key,
        cut_patch_key,
        saved_art_key,
        cut_4k_key,
        cut_64k_key,
        builder_key,
        trial_key,
        lab_key,
        plugin_arg_key,
        module_arg_key,
        kpi_key,
        var_assign,
        pem_block,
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
            "{label}: leaked {secret:?} in {text:?}"
        );
        for win in secret.as_bytes().windows(8) {
            assert!(
                !text.as_bytes().windows(8).any(|cand| cand == win),
                "{label}: leaked 8-byte key fragment in {text:?}"
            );
        }
    }
}

struct InprocFakeBackend;

impl CliHarnessBackend for InprocFakeBackend {
    fn harness_id(&self) -> HarnessId {
        HarnessId::new("InprocFake")
    }
    fn class_name(&self) -> &'static str {
        "InprocFakeHarness"
    }
    fn display_name(&self) -> &'static str {
        "Inproc Fake"
    }
    fn binary_name(&self) -> &'static str {
        "inproc-fake"
    }
    fn capabilities(&self) -> Vec<String> {
        Vec::new()
    }
    fn build_agent_invocation_args(
        &self,
        _: &str,
        _: Option<EffortId>,
        _: &str,
        _: &str,
        _: &[String],
    ) -> Vec<String> {
        Vec::new()
    }
    fn build_invocation(&self, inv: &AgentInvocation) -> HarnessCommandLine {
        HarnessCommandLine {
            program: "inproc-fake".into(),
            args: vec![inv.prompt.clone()],
            ..HarnessCommandLine::default()
        }
    }
    fn parse_stream_line(&self, line: &str, _: StreamSource) -> Vec<HarnessStreamEvent> {
        serde_json::from_str(line)
            .map(|e| vec![e])
            .unwrap_or_default()
    }
}

struct HybridRegistry(Arc<dyn HarnessRegistry>);

impl HarnessRegistry for HybridRegistry {
    fn get(&self, id: &HarnessId) -> Option<Arc<dyn CliHarnessBackend>> {
        if id.as_str() == "InprocFake" {
            return Some(Arc::new(InprocFakeBackend));
        }
        self.0.get(id)
    }
    fn all(&self) -> Vec<Arc<dyn CliHarnessBackend>> {
        let mut all = self.0.all();
        all.push(Arc::new(InprocFakeBackend));
        all
    }
    fn descriptor(&self, id: &HarnessId) -> Option<HarnessDescriptor> {
        self.0.descriptor(id)
    }
}

struct FakeCliDetector {
    claude_bin: PathBuf,
}

#[async_trait]
impl CliProviderDetector for FakeCliDetector {
    async fn detect(&self) -> Vec<HarnessDetection> {
        vec![
            HarnessDetection {
                harness_id: HarnessId::new("ClaudeCode"),
                installed: true,
                version: Some("2.1.0-fake".to_owned()),
                resolved_path: Some(self.claude_bin.clone()),
                login: LoginState::SignedIn,
                checked_versions: None,
                checked_version_notice: None,
            },
            HarnessDetection {
                harness_id: HarnessId::new("InprocFake"),
                installed: true,
                version: Some("1.0.0-fake".to_owned()),
                resolved_path: Some(PathBuf::from("/nonexistent/inproc-fake")),
                login: LoginState::SignedIn,
                checked_versions: None,
                checked_version_notice: None,
            },
        ]
    }
}

struct ClearProbe;

#[async_trait]
impl LimitProbe for ClearProbe {
    async fn probe(&self, _: &HarnessId, _: &WorkspacePaths) -> ProbeResult {
        ProbeResult::Clear
    }
}

#[derive(Clone, Default)]
enum InprocMode {
    #[default]
    Idle,
    FullRun(Box<RuntimeSecrets>),
    FailWithError(String),
}

struct HybridAdapter {
    headless: HeadlessHarnessAdapter,
    mode: Mutex<InprocMode>,
    tools: AgentToolService,
    workspaces: Arc<WorkspaceStores>,
    last_peer_answer: Mutex<Option<String>>,
}

async fn emit_line(tx: &mpsc::Sender<RawLogChunk>, node_id: &NodeId, line: Value) {
    let chunk = RawLogChunk {
        node_id: node_id.clone(),
        stream: LogStream::Stdout,
        bytes: format!("{line}\n").into_bytes(),
        timestamp_unix_ms: 1,
    };
    let _ = tx.send(chunk).await;
}

#[async_trait]
impl HarnessAdapter for HybridAdapter {
    async fn execute(
        &self,
        req: HarnessRequest,
        log_tx: mpsc::Sender<RawLogChunk>,
        cancel: CancellationToken,
    ) -> flow_contracts::ContractResult<HarnessOutcome> {
        let is_inproc = req.command_line.program.contains("inproc-fake");
        if !is_inproc {
            return self.headless.execute(req, log_tx, cancel).await;
        }

        let mode = self
            .mode
            .lock()
            .map(|g| g.clone())
            .unwrap_or(InprocMode::Idle);
        match mode {
            InprocMode::Idle => Ok(HarnessOutcome {
                exit_code: 0,
                token_usage: TokenUsage::default(),
                quota_status: QuotaStatus::Healthy,
                stdout_json: None,
                stdout_text: String::new(),
                captured_files: Vec::new(),
            }),
            InprocMode::FailWithError(err_msg) => {
                Err(flow_contracts::ContractError::Harness(err_msg))
            }
            InprocMode::FullRun(s) => {
                let is_consult = req
                    .command_line
                    .args
                    .iter()
                    .any(|a| a.contains("consults you while it works"));
                emit_line(
                    &log_tx,
                    &req.node_id,
                    json!({ "type": "session_started", "session_id": "cli-mask05" }),
                )
                .await;
                emit_line(
                    &log_tx,
                    &req.node_id,
                    json!({
                        "type": "usage",
                        "usage": { "input_tokens": 80, "output_tokens": 30 },
                        "scope": "delta",
                        "model": "fake-model-1"
                    }),
                )
                .await;

                if is_consult {
                    emit_line(
                        &log_tx,
                        &req.node_id,
                        json!({
                            "type": "reasoning",
                            "text": format!("peer thinking {}", s.peer_a_key)
                        }),
                    )
                    .await;
                    emit_line(
                        &log_tx,
                        &req.node_id,
                        json!({
                            "type": "text",
                            "text": format!("peer advice {} and {}", s.peer_a_key, s.var_assign)
                        }),
                    )
                    .await;
                } else {
                    emit_line(
                        &log_tx,
                        &req.node_id,
                        json!({
                            "type": "reasoning",
                            "text": format!("worker reasoning {} {}", s.reasoning_key, s.pem_block)
                        }),
                    )
                    .await;

                    if let Some(access) = &req.tool_access {
                        let t = access.ticket.expose();
                        // 1. Question to a peer and its answer.
                        let ask_reply = self
                            .tools
                            .call(
                                &self.workspaces,
                                t,
                                AgentToolName::AskAgent,
                                json!({
                                    "agent_id": "arch",
                                    "question": format!("How should we handle {}?", s.peer_q_key)
                                }),
                            )
                            .await
                            .map_err(|e| flow_contracts::ContractError::Other(format!("{e:?}")))?;
                        assert!(!ask_reply.is_error, "ask_agent: {}", ask_reply.payload);
                        if let Ok(AgentToolResult::Answer { text, .. }) =
                            serde_json::from_value::<AgentToolResult>(ask_reply.payload)
                            && let Ok(mut slot) = self.last_peer_answer.lock()
                        {
                            *slot = Some(text);
                        }

                        // 2. Tool call whose arguments AND result hold runtime keys.
                        let bad_get = self
                            .tools
                            .call(
                                &self.workspaces,
                                t,
                                AgentToolName::GetArtifact,
                                json!({ "path": format!("missing/{}.txt", s.tool_arg_key) }),
                            )
                            .await
                            .map_err(|e| flow_contracts::ContractError::Other(format!("{e:?}")))?;
                        assert!(bad_get.is_error);

                        // 3. Declared document written in the workspace with a runtime key.
                        let doc_dir = req.workdir.join("docs");
                        std::fs::create_dir_all(&doc_dir)?;
                        std::fs::write(
                            doc_dir.join("declared.md"),
                            format!("# Declared\nDoc key: {}\n", s.doc_key),
                        )?;

                        // 4. Submitted output holding a runtime key.
                        let sub_reply = self
                            .tools
                            .call(
                                &self.workspaces,
                                t,
                                AgentToolName::SubmitOutput,
                                json!({
                                    "output": {
                                        "kind": "text",
                                        "text": format!("submitted summary {}", s.submit_key)
                                    },
                                    "decisions": [{
                                        "summary": format!("chose {}", s.submit_key),
                                        "rationale": format!("why {}", s.submit_key)
                                    }]
                                }),
                            )
                            .await
                            .map_err(|e| flow_contracts::ContractError::Other(format!("{e:?}")))?;
                        assert!(!sub_reply.is_error, "submit_output: {}", sub_reply.payload);
                    }

                    emit_line(
                        &log_tx,
                        &req.node_id,
                        json!({
                            "type": "text",
                            "text": format!("final answer {}", s.answer_key)
                        }),
                    )
                    .await;
                }

                Ok(HarnessOutcome {
                    exit_code: 0,
                    token_usage: TokenUsage {
                        input_tokens: 80,
                        output_tokens: 30,
                    },
                    quota_status: QuotaStatus::Healthy,
                    stdout_json: None,
                    stdout_text: String::new(),
                    captured_files: Vec::new(),
                })
            }
        }
    }
}

struct TestEnv {
    _tmp: TempDir,
    root: PathBuf,
    data: PathBuf,
    ws: PathBuf,
    scratch: PathBuf,
    addr: SocketAddr,
    router: Router,
    daemon_db: DaemonDb,
    workspaces: Arc<WorkspaceStores>,
    store: Arc<WorkspaceStore>,
    tools: AgentToolService,
    runner: InvocationRunner,
    run_manager: Arc<RunManager>,
    adapter: Arc<HybridAdapter>,
    streams: builder_runner::BuilderStreamHub,
    project_id: String,
}

fn write_exec(path: &Path, body: &str) -> TestResult {
    std::fs::write(path, body)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))?;
    }
    Ok(())
}

async fn setup_env(claude_script: &str) -> TestResult<TestEnv> {
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (data, ws, scratch, bin) = (
        root.join("data"),
        root.join("ws"),
        root.join("scratch"),
        root.join("bin"),
    );
    for dir in [&data, &ws, &scratch, &bin] {
        std::fs::create_dir_all(dir)?;
    }
    let claude_bin = bin.join("claude");
    write_exec(&claude_bin, claude_script)?;

    let cfg = support::accepted(DaemonConfig {
        data_dir: data.clone(),
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    });
    let dir_lock = Arc::new(acquire_dir_lock(&data)?);
    let db_lock = acquire_state_db_lock(&data, LockOrigin::Daemon)?;
    let db = DaemonDb::connect(&db_lock.data_dir).await?;
    let harnesses: Arc<dyn HarnessRegistry> = Arc::new(HybridRegistry(
        definitions::build_harness_registry(Some(&data)),
    ));
    let git_cfg = cfg.git_config_global.ok_or("missing sandbox git config")?;
    let id_env = flow_git_cas::IdentityEnv::Sandbox {
        global_config: git_cfg,
    };
    let workspaces = Arc::new(
        WorkspaceStores::with_data_dir(db_lock.data_dir.clone()).with_identity_env(id_env),
    );
    let detector = Arc::new(FakeCliDetector { claude_bin });
    let detection = flow_daemon::HarnessDetectionCache::spawn_warmup(
        detector.clone(),
        CancellationToken::new(),
    );
    let _ = detection.get().await;

    let mut tools = AgentToolService::default();
    tools.host_modules = Arc::new(flow_daemon::plugin_modules::HostModuleRegistry::compiled());
    let holds = LimitHoldScheduler::new(db.clone(), Arc::clone(&workspaces), Arc::new(ClearProbe));
    let adapter = Arc::new(HybridAdapter {
        headless: HeadlessHarnessAdapter::new(500),
        mode: Mutex::new(InprocMode::Idle),
        tools: tools.clone(),
        workspaces: Arc::clone(&workspaces),
        last_peer_answer: Mutex::new(None),
    });
    let addr: SocketAddr = "127.0.0.1:18085".parse()?;
    let runner = InvocationRunner {
        environment: Default::default(),
        holds: Some(holds.clone()),
        detection: Some(detection.clone()),
        harnesses: Arc::clone(&harnesses),
        adapter: Arc::clone(&adapter) as Arc<dyn HarnessAdapter>,
        tools: tools.clone(),
        endpoint: ToolEndpoint {
            base_url: format!("http://{addr}"),
        },
        helper: PathBuf::from("/nonexistent/prometheon-tool"),
        data_dir: Some(data.clone()),
    };
    let concurrency = Arc::new(concurrency_pool::GlobalConcurrencyPool::new(
        ConcurrencySettings::default(),
    ));
    let run_manager = Arc::new(RunManager::new(
        Arc::clone(&concurrency),
        db.clone(),
        Arc::clone(&workspaces),
        runner.clone(),
        Arc::clone(&harnesses),
        detection.clone(),
    ));
    let id_probe = git_identity_cache::GitProbe {
        driver: run_manager.delivery_driver(),
    };
    let streams = builder_runner::BuilderStreamHub::default();
    let state = AppState {
        data_dir: data.clone(),
        listen_addr: addr,
        db: db.clone(),
        workspaces: Arc::clone(&workspaces),
        dir_lock,
        run_manager: Arc::clone(&run_manager),
        harness_adapter: Arc::clone(&adapter) as Arc<dyn HarnessAdapter>,
        harness_registry: harnesses,
        provider_detector: detector,
        detection_cache: detection,
        builder_tokens: BuilderTokenStore::new(),
        builder_streams: streams.clone(),
        tool_service: tools.clone(),
        limit_holds: holds,
        session_drivers: SessionDrivers::default(),
        emergency_stop: Arc::default(),
        concurrency,
        settings_writes: Arc::default(),
        triggers: Arc::new(triggers_service::TriggerService::new(Arc::new(
            triggers_service::SystemClock::new(db.clone()),
        ))),
        git_identity: git_identity_cache::GitIdentityCache::boot(Arc::new(id_probe)).await,
        plugin_clone_dir: std::env::temp_dir(),
        environment: Arc::new(flow_daemon::env_policy::StartupEnvironment::load(&data)),
        attention: Arc::default(),
        chat_dispatch: Arc::default(),
        install: Arc::default(),
        plugin_host: Arc::default(),
        previews: Arc::new(flow_daemon::preview_manager::PreviewManager::new(Arc::new(
            flow_daemon::preview_manager::RecordingPreviewOpener::default(),
        ))),
    };
    let router = build_router(state, None, OriginPolicy::new(addr, &[]));

    let (st, proj): (StatusCode, Value) = req_json(
        &router,
        addr,
        Method::POST,
        "/api/projects",
        Some(json!({ "name": "Mask05 Project", "description": "", "root_path": ws })),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED, "{proj}");
    let project_id = proj["id"].as_str().ok_or("missing project id")?.to_owned();
    let store = workspaces.open(&ws).await?;

    Ok(TestEnv {
        _tmp: tmp,
        root,
        data,
        ws,
        scratch,
        addr,
        router,
        daemon_db: db,
        workspaces,
        store,
        tools,
        runner,
        run_manager,
        adapter,
        streams,
        project_id,
    })
}

async fn req_raw(
    router: &Router,
    addr: SocketAddr,
    method: Method,
    uri: &str,
    body: Option<Value>,
) -> TestResult<(StatusCode, Vec<u8>)> {
    let builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, addr.to_string())
        .header(header::ORIGIN, format!("http://{addr}"));
    let req = match body {
        Some(v) => builder
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(serde_json::to_vec(&v)?))?,
        None => builder.body(Body::empty())?,
    };
    let resp = router.clone().oneshot(req).await?;
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 8 * 1024 * 1024).await?.to_vec();
    Ok((status, bytes))
}

async fn req_json<T: DeserializeOwned>(
    router: &Router,
    addr: SocketAddr,
    method: Method,
    uri: &str,
    body: Option<Value>,
) -> TestResult<(StatusCode, T)> {
    let (status, bytes) = req_raw(router, addr, method, uri, body).await?;
    let parsed = serde_json::from_slice(&bytes).map_err(|err| {
        format!(
            "{uri} ({status}): {err}; body={}",
            String::from_utf8_lossy(&bytes)
        )
    })?;
    Ok((status, parsed))
}

fn make_inproc_agent(
    agent_id: &str,
    name: &str,
    (system_prompt, main_prompt): (&str, &str),
    output_contract: Value,
) -> TestResult<AgentConfigFile> {
    Ok(serde_json::from_value(json!({
        "schema_version": 1,
        "agent_id": agent_id,
        "name": name,
        "role": "Engineer",
        "category": "Dev",
        "harness_class": "InprocFakeHarness",
        "provider": "InprocFake",
        "model": "fake-model-1",
        "effort": "medium",
        "system_prompt": system_prompt,
        "main_prompt": main_prompt,
        "output_contract": output_contract,
        "tools": { "read": true, "edit": true, "shell": false, "web": false, "library_item_ids": [] },
        "fallback_models": [],
        "fallback_when_judging": false,
        "capabilities": ["code"],
        "budgets": { "timeout_secs": 60, "max_turns": null, "max_consults": 4 }
    }))?)
}

fn make_plan(
    env: &TestEnv,
    invocation_id: &str,
    run_id: &str,
    node_id: &str,
    agent: AgentConfigFile,
    prompt_text: &str,
    prompt_bundle: ComposedPromptBundle,
) -> InvocationPlan {
    InvocationPlan {
        invocation_id: invocation_id.to_owned(),
        kind: InvocationKind::Work,
        run_id: RunId::new(run_id),
        node_id: NodeId::new(node_id),
        agent_id: agent.agent_id.clone(),
        iteration: 1,
        session_id: None,
        turn_id: None,
        card_id: None,
        parent_invocation_id: None,
        conversation_id: None,
        budgets: agent.budgets.clone(),
        invocation: AgentInvocation {
            sub_agents: None,
            read_only_dirs: None,
            model: Some(agent.model.clone()),
            effort: agent.effort.clone(),
            system_prompt: agent.system_prompt.clone(),
            prompt: prompt_text.to_owned(),
            conversation: ConversationMode::Fresh,
            permissions: agent.tools.clone(),
            working_dir: env.ws.clone(),
            extra_dirs: Vec::new(),
            mcp_servers: Vec::new(),
            scratch_dir: env.scratch.clone(),
            resume_session_id: None,
            fork_session: None,
            stdin_prompt: None,
            workspace_root: Some(env.ws.clone()),
        },
        agent_snapshot: agent,
        prompt: prompt_bundle,
        grants: ToolGrantSet::default(),
        expected_output: None,
        start_ref: None,
    }
}

fn collect_files(dir: &Path) -> TestResult<BTreeMap<PathBuf, Vec<u8>>> {
    let mut out = BTreeMap::new();
    if !dir.exists() {
        return Ok(out);
    }
    let mut stack = vec![dir.to_path_buf()];
    while let Some(cur) = stack.pop() {
        for entry in std::fs::read_dir(&cur)? {
            let path = entry?.path();
            let meta = std::fs::symlink_metadata(&path)?;
            if meta.is_dir() {
                stack.push(path);
            } else if meta.is_file() {
                let rel = path.strip_prefix(dir)?.to_path_buf();
                out.insert(rel, std::fs::read(&path)?);
            }
        }
    }
    Ok(out)
}

async fn sweep_all_sqlite_text_columns(db: &WorkspaceDb, secrets: &RuntimeSecrets) -> TestResult {
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
    )
    .fetch_all(db.pool())
    .await?;
    assert!(!tables.is_empty(), "expected workspace store tables");

    for table in &tables {
        let pragma = format!("PRAGMA table_info(\"{}\")", table.replace('"', "\"\""));
        let cols: Vec<SqliteRow> = sqlx::query(sqlx::AssertSqlSafe(pragma))
            .fetch_all(db.pool())
            .await?;
        for col_row in cols {
            let col: String = col_row.try_get("name")?;
            let sql = format!(
                "SELECT CAST(\"{c}\" AS TEXT) FROM \"{t}\" WHERE typeof(\"{c}\") = 'text'",
                c = col.replace('"', "\"\""),
                t = table.replace('"', "\"\""),
            );
            let values: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
                .fetch_all(db.pool())
                .await?;
            for val in &values {
                assert_clean(&format!("store.db {table}.{col}"), val, secrets, false);
            }
        }
    }
    Ok(())
}

async fn register_claude_agent(
    env: &TestEnv,
    id: &str,
    system_prompt: &str,
    main_prompt: &str,
) -> TestResult {
    let profile: AgentProfile = serde_json::from_value(json!({
        "id": id,
        "project_id": null,
        "name": id,
        "role": "worker",
        "avatar_cas_hash": null,
        "runtime": {
            "runtime_kind": "cli_harness",
            "provider": "ClaudeCode",
            "model": "claude-sonnet-4-6",
            "effort": null,
            "system_prompt": system_prompt,
            "main_prompt": main_prompt,
            "tools": { "read": true, "edit": false, "shell": false, "web": false, "library_item_ids": [] }
        },
        "output_contract": { "kind": "any" },
        "budgets": { "timeout_secs": 30, "max_turns": null, "max_consults": null },
        "created_at_utc_ms": 1,
        "updated_at_utc_ms": 1
    }))?;
    persist_global_agent_profile_file_first(
        &env.daemon_db,
        &env.data,
        &profile,
        definitions::build_harness_registry(Some(&env.data)).as_ref(),
        false,
        None,
    )
    .await
    .map_err(|e| format!("{e:?}"))?;
    Ok(())
}

fn make_flow_node(id: &str, kind: NodeKind) -> FlowNode {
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

fn make_flow_edge(id: &str, src: &str, src_port: &str, dst: &str, dst_port: &str) -> FlowEdge {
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

async fn wait_for_run(env: &TestEnv, run_id: &RunId) -> TestResult<Value> {
    for _ in 0..250 {
        let (st, view): (StatusCode, Value) = req_json(
            &env.router,
            env.addr,
            Method::GET,
            &format!("/api/runs/{run_id}"),
            None,
        )
        .await?;
        assert_eq!(st, StatusCode::OK);
        if matches!(
            view.pointer("/summary/status").and_then(Value::as_str),
            Some("Succeeded" | "Failed" | "Cancelled" | "Interrupted")
        ) {
            return Ok(view);
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    Err(format!("run {run_id} timed out").into())
}

// AC 1: Full fake run across prompt, reasoning, answer, error text, submitted output, tool args &
// results, peer question & answer, declared document and node output; sweeps every text column of
// every table in sqlite_master and every file under assets/ and runs/.
#[cfg(unix)]
#[tokio::test]
async fn fake_run_masks_every_workspace_table_asset_and_run_file() -> TestResult {
    let secrets = build_runtime_secrets()?;
    let claude_script = format!(
        "#!/bin/sh\nif [ \"$FLOW_NODE_ID\" = \"fail_node\" ]; then\n  printf 'fatal cli error %s\\n' '{}' >&2\n  exit 1\nfi\nprintf '%s\\n' '{{\"type\":\"assistant\",\"message\":{{\"model\":\"claude-sonnet-4-6\",\"content\":[{{\"type\":\"thinking\",\"thinking\":\"flow reasoning {}\"}},{{\"type\":\"text\",\"text\":\"node produced {}\"}}],\"usage\":{{\"input_tokens\":10,\"output_tokens\":5}}}}}}'\nprintf '%s\\n' '{{\"type\":\"result\",\"subtype\":\"success\",\"result\":\"node produced {}\",\"usage\":{{\"input_tokens\":10,\"output_tokens\":5}}}}'\n",
        secrets.error_key, secrets.reasoning_key, secrets.node_out_key, secrets.node_out_key
    );
    let env = setup_env(&claude_script).await?;
    register_claude_agent(&env, "agt_worker", "Clean sys", "{{prompt}}").await?;

    // 1. Run a flow with node output + runtime-key input prompt + log written under runs/ and assets/.
    let ok_flow = FlowGraph {
        id: FlowId::from("flw_mask05_ok"),
        name: "Mask05 Flow".to_owned(),
        description: String::new(),
        nodes: vec![
            make_flow_node("start", NodeKind::Start {}),
            make_flow_node(
                "inp",
                NodeKind::Input {
                    value: FlowValue::Text(format!("input prompt carrying {}", secrets.prompt_key)),
                },
            ),
            make_flow_node(
                "worker",
                NodeKind::Agent {
                    agent_id: Some(AgentId::from("agt_worker")),
                    overrides: None,
                    output_globs: Vec::new(),
                    required_output: None,
                },
            ),
        ],
        edges: vec![
            make_flow_edge(
                "e_s",
                "start",
                ports::START_OUT,
                "worker",
                ports::HARNESS_IN_FEEDBACK,
            ),
            make_flow_edge(
                "e_i",
                "inp",
                ports::INPUT_OUT,
                "worker",
                ports::HARNESS_IN_PROMPT,
            ),
        ],
        ui_meta: None,
    };
    let ok_started = env
        .run_manager
        .start_run(RunLaunch::Graph {
            flow: ok_flow,
            workspace_root: Some(env.ws.clone()),
            session: None,
        })
        .await
        .map_err(|e| format!("{e:?}"))?;
    let ok_view = wait_for_run(&env, &ok_started.run_id).await?;
    assert_eq!(
        ok_view.pointer("/summary/status").and_then(Value::as_str),
        Some("Succeeded"),
        "{ok_view}"
    );

    // 2. Run a failing flow so runs/ logs and error paths are exercised too.
    let fail_flow = FlowGraph {
        id: FlowId::from("flw_mask05_fail"),
        name: "Mask05 Fail".to_owned(),
        description: String::new(),
        nodes: vec![
            make_flow_node("start", NodeKind::Start {}),
            make_flow_node(
                "fail_node",
                NodeKind::Agent {
                    agent_id: Some(AgentId::from("agt_worker")),
                    overrides: None,
                    output_globs: Vec::new(),
                    required_output: None,
                },
            ),
        ],
        edges: vec![make_flow_edge(
            "e_f",
            "start",
            ports::START_OUT,
            "fail_node",
            ports::HARNESS_IN_PROMPT,
        )],
        ui_meta: None,
    };
    let fail_started = env
        .run_manager
        .start_run(RunLaunch::Graph {
            flow: fail_flow,
            workspace_root: Some(env.ws.clone()),
            session: None,
        })
        .await
        .map_err(|e| format!("{e:?}"))?;
    let _ = wait_for_run(&env, &fail_started.run_id).await?;
    env.store
        .db()
        .update_run_status(
            &fail_started.run_id,
            RunStatus::Failed,
            Some(&format!("run error {}", secrets.error_key)),
        )
        .await?;

    // 3. Session + InvocationRunner run covering prompt, reasoning, answer, submitted output,
    //    tool args & results, peer question & answer, declared document, and invocation error text.
    let (st, session): (StatusCode, Session) = req_json(
        &env.router,
        env.addr,
        Method::POST,
        "/api/sessions",
        Some(json!({
            "project_id": env.project_id,
            "title": "Mask05 Session",
            "brief": "Check every stored text",
            "yolo_enabled": false,
            "turns": [{
                "round": 1,
                "title": "Step 1",
                "requires": "",
                "output_spec": {
                    "requirement": "Required",
                    "expected_kind": "Text",
                    "description": "Doc"
                },
                "human_gate": false,
                "agent_names": ["Dev"]
            }]
        })),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);
    let turn_id = session.turns.first().ok_or("missing turn")?.id.clone();

    if let Ok(mut m) = env.adapter.mode.lock() {
        *m = InprocMode::FullRun(Box::new(secrets.clone()));
    }
    let dev_agent = make_inproc_agent(
        "agt_dev",
        "Dev",
        ("Dev sys", "Dev main"),
        json!({ "kind": "text", "expected_files": ["docs/declared.md"] }),
    )?;
    let arch_agent = make_inproc_agent(
        "agt_arch",
        "Arch",
        ("Arch sys", "Arch main"),
        json!({ "kind": "any" }),
    )?;
    let mut peers = BTreeMap::new();
    peers.insert(
        NodeId::new("arch"),
        PlannedNode {
            sub_agents: None,
            template: None,
            snapshot: arch_agent,
            prompt: ComposedPromptBundle {
                system_parts: vec![ComposedPromptPart {
                    origin: PromptPartOrigin::AgentSystem,
                    source: Some("Arch".to_owned()),
                    content: "Peer system".to_owned(),
                }],
                main_parts: Vec::new(),
                warnings: Vec::new(),
            },
            consult_system_parts: None,
            grants: ToolGrantSet::default(),
            mcp_servers: Vec::new(),
        },
    );
    let cancel = CancellationToken::new();
    let _scope = env.tools.consultations.register(
        "inv_full_1",
        ConsultScope {
            chain: vec![NodeId::new("dev")],
            asker_agent_id: AgentId::new("agt_dev"),
            lines: vec![ResolvedTalkLine {
                line_id: "tl_1".to_owned(),
                step_id: Some(StepId::from("s1")),
                peer: NodeId::new("arch"),
                purpose: None,
                max_messages: 4,
            }],
            max_consults: Some(4),
            peers,
            working_dir: env.ws.clone(),
            read_only_dirs: None,
            runner: env.runner.clone(),
            cancel: cancel.clone(),
        },
    );

    let prompt_with_key = format!("solve task with {}", secrets.prompt_key);
    let mut plan = make_plan(
        &env,
        "inv_full_1",
        ok_started.run_id.as_str(),
        "dev",
        dev_agent.clone(),
        &prompt_with_key,
        ComposedPromptBundle {
            system_parts: vec![ComposedPromptPart {
                origin: PromptPartOrigin::AgentSystem,
                source: Some(format!("src {}", secrets.prompt_key)),
                content: format!("system {}", secrets.prompt_key),
            }],
            main_parts: vec![ComposedPromptPart {
                origin: PromptPartOrigin::HandoffBrief,
                source: None,
                content: prompt_with_key.clone(),
            }],
            warnings: vec![format!("warn {}", secrets.prompt_key)],
        },
    );
    plan.session_id = Some(session.id.clone());
    plan.turn_id = Some(turn_id.clone());
    plan.grants = ToolGrantSet {
        tools: vec![
            AgentToolName::AskAgent,
            AgentToolName::GetArtifact,
            AgentToolName::SubmitOutput,
        ],
        ask_agents: vec![AgentId::from("arch")],
        writable_paths: vec![".".to_owned()],
    };

    let res_ok = env
        .runner
        .run(
            &env.store,
            InvocationRequest {
                coordinator: None,
                plan: plan.clone(),
                owned_paths: None,
                check_command: None,
                publish_node_events: true,
                cancel: cancel.clone(),
            },
        )
        .await;
    assert!(res_ok.error_class.is_none(), "{res_ok:?}");

    // Also record a direct tool call whose result carries `tool_res_key`, plus a failing invocation
    // whose error_message carries `error_key`.
    let tool_ctx = ToolContext {
        invocation_id: "inv_full_1".to_owned(),
        run_id: ok_started.run_id.clone(),
        node_id: NodeId::new("dev"),
        kind: InvocationKind::Work,
        session_id: Some(session.id.clone()),
        turn_id: Some(turn_id.clone()),
        card_id: None,
        workspace_root: env.ws.clone(),
        working_dir: env.ws.clone(),
        asset_worker: None,
        grants: ToolGrantSet::default(),
        output_contract: OutputContract::Any,
    };
    env.store
        .db()
        .insert_tool_call(
            &env.store.paths().assets,
            &tool_ctx,
            AgentToolName::GetArtifact,
            &json!({ "path": format!("arg/{}", secrets.tool_arg_key) }).to_string(),
            &json!({ "detail": format!("result/{}", secrets.tool_res_key) }).to_string(),
            false,
            100,
            5,
        )
        .await?;

    if let Ok(mut m) = env.adapter.mode.lock() {
        *m = InprocMode::FailWithError(format!("adapter exploded {}", secrets.error_key));
    }
    let err_plan = make_plan(
        &env,
        "inv_err_1",
        fail_started.run_id.as_str(),
        "dev_err",
        dev_agent,
        "trigger error",
        ComposedPromptBundle::default(),
    );
    let res_err = env
        .runner
        .run(
            &env.store,
            InvocationRequest {
                coordinator: None,
                plan: err_plan,
                owned_paths: None,
                check_command: None,
                publish_node_events: true,
                cancel,
            },
        )
        .await;
    assert!(res_err.error_class.is_some());

    // Sweep EVERY text column of EVERY table in sqlite_master.
    sweep_all_sqlite_text_columns(env.store.db(), &secrets).await?;

    // Sweep EVERY file under assets/ and runs/.
    let paths = WorkspacePaths::of(&env.ws);
    let asset_files = collect_files(&paths.assets)?;
    let run_files = collect_files(&paths.runs)?;
    assert!(!asset_files.is_empty(), "expected CAS files under assets/");
    assert!(!run_files.is_empty(), "expected run log files under runs/");
    let mut marked_assets = 0usize;
    for (rel, bytes) in &asset_files {
        let text = String::from_utf8_lossy(bytes);
        assert_clean(&format!("assets/{}", rel.display()), &text, &secrets, false);
        if text.contains(SECRET_REMOVED_MARK) {
            marked_assets += 1;
        }
    }
    assert!(marked_assets > 0, "expected masked log/blob in assets/");

    let mut marked_runs = 0usize;
    for (rel, bytes) in &run_files {
        let text = String::from_utf8_lossy(bytes);
        assert_clean(&format!("runs/{}", rel.display()), &text, &secrets, false);
        if text.contains(SECRET_REMOVED_MARK) {
            marked_runs += 1;
        }
    }
    assert!(marked_runs > 0, "expected masked log file under runs/");

    // Verify each of the 10 required stored surfaces explicitly holds `[secret removed]`.
    let pool = env.store.db().pool();
    let (prompt_json, reasoning, answer, output_json): (String, String, String, String) =
        sqlx::query_as(
            "SELECT prompt_parts_json, reasoning_text, final_text, output_json
             FROM invocations WHERE id = 'inv_full_1'",
        )
        .fetch_one(pool)
        .await?;
    let inv_err_msg: String =
        sqlx::query_scalar("SELECT error_message FROM invocations WHERE id = 'inv_err_1'")
            .fetch_one(pool)
            .await?;
    let run_err_msg: String = sqlx::query_scalar("SELECT error FROM runs WHERE id = ?1")
        .bind(fail_started.run_id.as_str())
        .fetch_one(pool)
        .await?;
    let tool_rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT args_json, result_preview FROM tool_calls WHERE invocation_id = 'inv_full_1'",
    )
    .fetch_all(pool)
    .await?;
    let peer_q: String =
        sqlx::query_scalar("SELECT content FROM agent_messages WHERE kind = 'question'")
            .fetch_one(pool)
            .await?;
    let peer_a: String =
        sqlx::query_scalar("SELECT content FROM agent_messages WHERE kind = 'answer'")
            .fetch_one(pool)
            .await?;
    let declared_doc: String = sqlx::query_scalar(
        "SELECT content_text FROM artifacts WHERE invocation_id = 'inv_full_1' AND relative_path = 'docs/declared.md'",
    )
    .fetch_one(pool)
    .await?;
    let node_outputs: String = sqlx::query_scalar(
        "SELECT outputs_json FROM node_runs WHERE run_id = ?1 AND node_id = 'worker' AND outputs_json != '{}'",
    )
    .bind(ok_started.run_id.as_str())
    .fetch_one(pool)
    .await?;

    for (label, text) in [
        ("prompt", prompt_json.as_str()),
        ("reasoning", reasoning.as_str()),
        ("answer", answer.as_str()),
        ("invocation error text", inv_err_msg.as_str()),
        ("run error text", run_err_msg.as_str()),
        ("submitted output", output_json.as_str()),
        ("peer question", peer_q.as_str()),
        ("peer answer", peer_a.as_str()),
        ("declared document", declared_doc.as_str()),
        ("node output", node_outputs.as_str()),
    ] {
        assert_clean(label, text, &secrets, true);
    }
    assert!(
        tool_rows
            .iter()
            .any(|(a, r)| a.contains(SECRET_REMOVED_MARK) && r.contains(SECRET_REMOVED_MARK)),
        "expected tool arguments and tool results to hold {SECRET_REMOVED_MARK}: {tool_rows:?}"
    );
    Ok(())
}

// AC 2: Byte-for-byte equality between handed-off answer / ask_agent peer answer / submit_output
// payload and stored texts; plugin_tool and host_module_tool receive arguments as given and record
// them with the mark; report_kpi preserves secret refusal.
#[cfg(unix)]
#[tokio::test]
async fn handoff_ask_agent_submit_output_and_plugin_or_module_forwarding_match_contract()
-> TestResult {
    let secrets = build_runtime_secrets()?;
    let tmp_cap = TempDir::new()?;
    let consumer_capture = tmp_cap.path().join("consumer_prompt.txt");
    let claude_script = format!(
        "#!/bin/sh\nif [ \"$FLOW_NODE_ID\" = \"consumer\" ]; then\n  cat > '{}'\n  printf '%s\\n' '{{\"type\":\"result\",\"subtype\":\"success\",\"result\":\"ack\",\"usage\":{{\"input_tokens\":5,\"output_tokens\":2}}}}'\n  exit 0\nfi\ncat >/dev/null\nprintf '%s\\n' '{{\"type\":\"result\",\"subtype\":\"success\",\"result\":\"handoff answer {}\",\"usage\":{{\"input_tokens\":8,\"output_tokens\":4}}}}'\n",
        consumer_capture.display(),
        secrets.node_out_key
    );
    let env = setup_env(&claude_script).await?;
    register_claude_agent(&env, "agt_prod", "", "Produce").await?;
    register_claude_agent(&env, "agt_cons", "", "{{prompt}}").await?;

    // 1. Answer handed to the next agent == stored text byte for byte.
    let flow = FlowGraph {
        id: FlowId::from("flw_handoff_b2b"),
        name: "Handoff".to_owned(),
        description: String::new(),
        nodes: vec![
            make_flow_node("start", NodeKind::Start {}),
            make_flow_node(
                "producer",
                NodeKind::Agent {
                    agent_id: Some(AgentId::from("agt_prod")),
                    overrides: None,
                    output_globs: Vec::new(),
                    required_output: None,
                },
            ),
            make_flow_node(
                "consumer",
                NodeKind::Agent {
                    agent_id: Some(AgentId::from("agt_cons")),
                    overrides: None,
                    output_globs: Vec::new(),
                    required_output: None,
                },
            ),
        ],
        edges: vec![
            make_flow_edge(
                "e1",
                "start",
                ports::START_OUT,
                "producer",
                ports::HARNESS_IN_PROMPT,
            ),
            make_flow_edge(
                "e2",
                "producer",
                ports::HARNESS_OUT_TEXT,
                "consumer",
                ports::HARNESS_IN_PROMPT,
            ),
        ],
        ui_meta: None,
    };
    let started = env
        .run_manager
        .start_run(RunLaunch::Graph {
            flow,
            workspace_root: Some(env.ws.clone()),
            session: None,
        })
        .await
        .map_err(|e| format!("{e:?}"))?;
    let view = wait_for_run(&env, &started.run_id).await?;
    assert_eq!(
        view.pointer("/summary/status").and_then(Value::as_str),
        Some("Succeeded"),
        "{view}"
    );
    let handed_to_next = std::fs::read_to_string(&consumer_capture)?;
    let raw_outputs: String = sqlx::query_scalar(
        "SELECT outputs_json FROM node_runs WHERE run_id = ?1 AND node_id = 'producer' AND outputs_json != '{}'",
    )
    .bind(started.run_id.as_str())
    .fetch_one(env.store.db().pool())
    .await?;
    let outputs_map: BTreeMap<PortId, FlowValue> = serde_json::from_str(&raw_outputs)?;
    let Some(FlowValue::Text(stored_producer_text)) =
        outputs_map.get(&PortId::from(ports::HARNESS_OUT_TEXT))
    else {
        return Err("missing producer HARNESS_OUT_TEXT".into());
    };
    assert_clean("handed to next agent", &handed_to_next, &secrets, true);
    assert_eq!(
        &handed_to_next, stored_producer_text,
        "answer handed to next agent must match stored node output byte for byte"
    );

    // 2. Peer's answer returned by ask_agent == stored text byte for byte.
    if let Ok(mut m) = env.adapter.mode.lock() {
        *m = InprocMode::FullRun(Box::new(secrets.clone()));
    }
    let dev_agent = make_inproc_agent("agt_dev2", "Dev2", ("", ""), json!({ "kind": "any" }))?;
    let arch_agent = make_inproc_agent("agt_arch2", "Arch2", ("", ""), json!({ "kind": "any" }))?;
    let mut peers = BTreeMap::new();
    peers.insert(
        NodeId::new("arch"),
        PlannedNode {
            sub_agents: None,
            template: None,
            snapshot: arch_agent,
            prompt: ComposedPromptBundle::default(),
            consult_system_parts: None,
            grants: ToolGrantSet::default(),
            mcp_servers: Vec::new(),
        },
    );
    let cancel = CancellationToken::new();
    let _scope = env.tools.consultations.register(
        "inv_b2b_work",
        ConsultScope {
            chain: vec![NodeId::new("dev")],
            asker_agent_id: AgentId::new("agt_dev2"),
            lines: vec![ResolvedTalkLine {
                line_id: "tl_b2b".to_owned(),
                step_id: None,
                peer: NodeId::new("arch"),
                purpose: None,
                max_messages: 2,
            }],
            max_consults: Some(2),
            peers,
            working_dir: env.ws.clone(),
            read_only_dirs: None,
            runner: env.runner.clone(),
            cancel: cancel.clone(),
        },
    );
    let mut plan = make_plan(
        &env,
        "inv_b2b_work",
        started.run_id.as_str(),
        "dev",
        dev_agent,
        "work",
        ComposedPromptBundle::default(),
    );
    plan.grants = ToolGrantSet {
        tools: vec![
            AgentToolName::AskAgent,
            AgentToolName::GetArtifact,
            AgentToolName::SubmitOutput,
        ],
        ask_agents: vec![AgentId::from("arch")],
        writable_paths: vec![".".to_owned()],
    };
    let work_res = env
        .runner
        .run(
            &env.store,
            InvocationRequest {
                coordinator: None,
                plan,
                owned_paths: None,
                check_command: None,
                publish_node_events: false,
                cancel,
            },
        )
        .await;
    assert!(work_res.error_class.is_none(), "{work_res:?}");

    let returned_peer_answer = env
        .adapter
        .last_peer_answer
        .lock()
        .map_err(|_| "poisoned")?
        .clone()
        .ok_or("missing peer answer")?;
    let stored_msg_answer: String =
        sqlx::query_scalar("SELECT content FROM agent_messages WHERE kind = 'answer'")
            .fetch_one(env.store.db().pool())
            .await?;
    let stored_consult_final: String =
        sqlx::query_scalar("SELECT final_text FROM invocations WHERE kind = 'consult'")
            .fetch_one(env.store.db().pool())
            .await?;
    assert_clean("ask_agent answer", &returned_peer_answer, &secrets, true);
    assert_eq!(returned_peer_answer, stored_msg_answer);
    assert_eq!(returned_peer_answer, stored_consult_final);

    // 3. Output taken from submit_output == stored invocations.output_json byte for byte,
    //    and report_kpi secret refusal is preserved while logged masked.
    sqlx::query(
        "INSERT INTO invocations (id, run_id, node_id, agent_id, started_at_utc_ms)
         VALUES ('inv_direct_sub', ?1, 'dev', 'agt_dev2', 100)",
    )
    .bind(started.run_id.as_str())
    .execute(env.store.db().pool())
    .await?;
    let sub_ticket = env.tools.issue(
        ToolContext {
            invocation_id: "inv_direct_sub".to_owned(),
            run_id: started.run_id.clone(),
            node_id: NodeId::new("dev"),
            kind: InvocationKind::Work,
            session_id: None,
            turn_id: None,
            card_id: None,
            workspace_root: env.ws.clone(),
            working_dir: env.ws.clone(),
            asset_worker: None,
            grants: ToolGrantSet {
                tools: vec![AgentToolName::SubmitOutput, AgentToolName::ReportKpi],
                ask_agents: Vec::new(),
                writable_paths: Vec::new(),
            },
            output_contract: OutputContract::Text {
                expected_files: Vec::new(),
            },
        },
        Duration::from_secs(60),
    );
    let kpi_reply = env
        .tools
        .call(
            &env.workspaces,
            sub_ticket.expose(),
            AgentToolName::ReportKpi,
            json!({ "name": "secret_kpi", "value": format!("val {}", secrets.kpi_key) }),
        )
        .await
        .map_err(|e| format!("{e:?}"))?;
    assert!(
        kpi_reply.is_error,
        "report_kpi must still refuse secret values: {:?}",
        kpi_reply.payload
    );

    let sub_reply = env
        .tools
        .call(
            &env.workspaces,
            sub_ticket.expose(),
            AgentToolName::SubmitOutput,
            json!({
                "output": { "kind": "text", "text": format!("direct out {}", secrets.submit_key) },
                "decisions": [{ "summary": format!("decided {}", secrets.submit_key) }]
            }),
        )
        .await
        .map_err(|e| format!("{e:?}"))?;
    assert!(!sub_reply.is_error, "{:?}", sub_reply.payload);
    let taken: SubmitOutputPayload = env
        .tools
        .revoke(&sub_ticket)
        .ok_or("expected submitted payload on revoke")?;
    env.store
        .db()
        .record_invocation_output("inv_direct_sub", &taken)
        .await?;
    let stored_output_json: String =
        sqlx::query_scalar("SELECT output_json FROM invocations WHERE id = 'inv_direct_sub'")
            .fetch_one(env.store.db().pool())
            .await?;
    let taken_json = serde_json::to_string(&taken)?;
    assert_clean("submit_output taken", &taken_json, &secrets, true);
    assert_eq!(taken_json, stored_output_json);

    // 4. Plugin tool and Host module tool receive raw arguments as given and record `[secret removed]`.
    let fixtures =
        std::fs::canonicalize(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures"))?;
    let echo_src = json!({ "kind": "local_folder", "path": fixtures.join("plugins/echo-plugin") });
    let (_, echo_prev): (StatusCode, Value) = req_json(
        &env.router,
        env.addr,
        Method::POST,
        "/api/plugins/preview",
        Some(echo_src.clone()),
    )
    .await?;
    let (_, echo_inst): (StatusCode, Value) = req_json(
        &env.router,
        env.addr,
        Method::POST,
        "/api/plugins/install",
        Some(json!({
            "source": echo_src,
            "approved_review_hash": echo_prev["review_hash"],
            "expected_pin": echo_prev["pin"],
            "confirmed_notice_hash": echo_prev["notice"]["notice_hash"]
        })),
    )
    .await?;
    let echo_source_id = echo_inst["record"]["source_id"]
        .as_str()
        .ok_or("missing echo source_id")?
        .to_owned();
    let (st, _) = req_raw(
        &env.router,
        env.addr,
        Method::PUT,
        "/api/plugins/echo-plugin/enablement",
        Some(json!({
            "scope": { "kind": "project", "workspace": env.ws },
            "enabled": true
        })),
    )
    .await?;
    assert!(st.is_success(), "{st}");

    let mod_pkg = env.root.join("mod-pkg");
    std::fs::create_dir_all(&mod_pkg)?;
    std::fs::write(
        mod_pkg.join("prometheon-plugin.json"),
        json!({
            "schema_version": 2,
            "plugin_id": "records-plugin",
            "name": "Records",
            "version": "1.0.0",
            "description": "Test host module",
            "capabilities": [],
            "env_names": [],
            "settings_schema": [],
            "host_module": MODULE_ID
        })
        .to_string(),
    )?;
    let mod_src = json!({ "kind": "local_folder", "path": mod_pkg });
    let (_, mod_prev): (StatusCode, Value) = req_json(
        &env.router,
        env.addr,
        Method::POST,
        "/api/plugins/preview",
        Some(mod_src.clone()),
    )
    .await?;
    let (_, mod_inst): (StatusCode, Value) = req_json(
        &env.router,
        env.addr,
        Method::POST,
        "/api/plugins/install",
        Some(json!({
            "source": mod_src,
            "approved_review_hash": mod_prev["review_hash"],
            "expected_pin": mod_prev["pin"],
            "confirmed_notice_hash": mod_prev["notice"]["notice_hash"]
        })),
    )
    .await?;
    let mod_source_id = mod_inst["record"]["source_id"]
        .as_str()
        .ok_or("missing mod source_id")?
        .to_owned();
    let (st, _) = req_raw(
        &env.router,
        env.addr,
        Method::PUT,
        "/api/plugins/records-plugin/enablement",
        Some(json!({
            "scope": { "kind": "project", "workspace": env.ws },
            "enabled": true
        })),
    )
    .await?;
    assert!(st.is_success(), "{st}");

    let plug_run = RunId::new("run_plug_mod");
    let plug_node = NodeId::new("plug_node");
    env.tools.plugin_offers.offer(
        (&plug_run, &plug_node, PluginRunKind::Work),
        &[
            RunPlugin {
                plugin: EffectivePlugin {
                    plugin_id: PluginId::new("echo-plugin"),
                    enabled: true,
                    deciding_layer: None,
                    settings: Default::default(),
                    defaulted_keys: Vec::new(),
                    forced_safe_keys: Vec::new(),
                    switches: Default::default(),
                    forced_safe_switches: Vec::new(),
                },
                source_id: LibrarySourceId::new(echo_source_id),
            },
            RunPlugin {
                plugin: EffectivePlugin {
                    plugin_id: PluginId::new("records-plugin"),
                    enabled: true,
                    deciding_layer: None,
                    settings: Default::default(),
                    defaulted_keys: Vec::new(),
                    forced_safe_keys: Vec::new(),
                    switches: Default::default(),
                    forced_safe_switches: Vec::new(),
                },
                source_id: LibrarySourceId::new(mod_source_id),
            },
        ],
        SavedPluginLayers::default(),
    );
    env.tools.host_modules.offer(
        (&plug_run, &plug_node, PluginRunKind::Work),
        &[(
            PluginId::new("records-plugin"),
            Some(PluginHostModuleId::new(MODULE_ID)),
        )],
    );

    let pm_ticket = env.tools.issue(
        ToolContext {
            invocation_id: "inv_plug_mod".to_owned(),
            run_id: plug_run,
            node_id: plug_node,
            kind: InvocationKind::Work,
            session_id: None,
            turn_id: None,
            card_id: None,
            workspace_root: env.ws.clone(),
            working_dir: env.ws.clone(),
            asset_worker: None,
            grants: ToolGrantSet::default(),
            output_contract: OutputContract::Any,
        },
        Duration::from_secs(60),
    );

    let plug_reply = env
        .tools
        .call_plugin(
            &env.workspaces,
            &env.data,
            pm_ticket.expose(),
            json!({
                "plugin_id": "echo-plugin",
                "tool": "echo",
                "arguments": { "forwarded": secrets.plugin_arg_key }
            }),
        )
        .await
        .map_err(|e| format!("{e:?}"))?;
    assert!(!plug_reply.is_error, "{:?}", plug_reply.payload);
    let plug_echo_text = plug_reply.payload[0]["text"]
        .as_str()
        .or_else(|| plug_reply.payload["content"][0]["text"].as_str())
        .ok_or_else(|| format!("unexpected plugin payload: {}", plug_reply.payload))?;
    let plug_echo_json: Value = serde_json::from_str(plug_echo_text)?;
    assert_eq!(
        plug_echo_json["arguments"]["forwarded"].as_str(),
        Some(secrets.plugin_arg_key.as_str()),
        "plugin tool must receive argument as given"
    );

    let mod_reply = env
        .tools
        .call_module(
            &env.workspaces,
            &env.data,
            pm_ticket.expose(),
            TOOL,
            json!({ "forwarded": secrets.module_arg_key }),
        )
        .await
        .ok_or("expected offered module tool")?
        .map_err(|e| format!("{e:?}"))?;
    assert!(!mod_reply.is_error, "{:?}", mod_reply.payload);
    assert_eq!(
        mod_reply.payload["args"]["forwarded"].as_str(),
        Some(secrets.module_arg_key.as_str()),
        "host module tool must receive argument as given"
    );

    let pm_calls = env.store.db().list_tool_calls("inv_plug_mod").await?;
    assert_eq!(pm_calls.len(), 2);
    for c in &pm_calls {
        assert_clean("recorded plugin/module args", &c.args_json, &secrets, true);
        assert_clean(
            "recorded plugin/module result",
            &c.result_preview,
            &secrets,
            true,
        );
    }
    sweep_all_sqlite_text_columns(env.store.db(), &secrets).await?;
    Ok(())
}

// AC 3: Cut patch (`CodeDiff` / `*.cut.patch`) stored unchanged; `save_artifact` workspace file
// stored unchanged while its record holds `[secret removed]`; 4 KiB and 64 KB cuts mask first.
#[tokio::test]
async fn cut_patch_and_save_artifact_file_stay_unchanged_and_4k_64k_cuts_mask_first() -> TestResult
{
    let secrets = build_runtime_secrets()?;
    let env = setup_env("#!/bin/sh\nexit 0\n").await?;

    // 1. Cut patch (`CodeDiff` / `*.cut.patch`) is stored unchanged.
    let patch_body = format!(
        "diff --git a/cfg.toml b/cfg.toml\n--- a/cfg.toml\n+++ b/cfg.toml\n@@ -1 +1 @@\n-old = 1\n+token = \"{}\"\n",
        secrets.cut_patch_key
    );
    let patch_record = ArtifactRecord {
        id: "art_cut_patch_1".to_owned(),
        session_id: SessionId::new("ses_cut"),
        turn_id: TurnId::new("trn_cut"),
        card_id: None,
        chat_id: None,
        invocation_id: Some("inv_cut".to_owned()),
        producer: "dev".to_owned(),
        iteration: 1,
        name: "inv_cut.cut.patch".to_owned(),
        relative_path: "inv_cut.cut.patch".to_owned(),
        artifact_type: ArtifactType::CodeDiff,
        mime: "text/x-diff".to_owned(),
        blake3_hash: Blake3Hash::new(""),
        size_bytes: 0,
        created_at_utc_ms: 10,
    };
    let stored_patch = env
        .store
        .db()
        .store_text_with_64k_offload(&env.store.paths().assets, patch_record, &patch_body)
        .await?;
    assert_eq!(stored_patch.content_text, patch_body);
    let (st, patch_http) = req_raw(
        &env.router,
        env.addr,
        Method::GET,
        "/api/artifacts/art_cut_patch_1/content",
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(String::from_utf8(patch_http)?, patch_body);

    // 2. `save_artifact` writes the workspace file unchanged while its stored record holds the mark.
    let ticket = env.tools.issue(
        ToolContext {
            invocation_id: "inv_save_bounds".to_owned(),
            run_id: RunId::new("run_bounds"),
            node_id: NodeId::new("dev"),
            kind: InvocationKind::Work,
            session_id: Some(SessionId::new("ses_bounds")),
            turn_id: Some(TurnId::new("trn_bounds")),
            card_id: None,
            workspace_root: env.ws.clone(),
            working_dir: env.ws.clone(),
            asset_worker: None,
            grants: ToolGrantSet {
                tools: vec![AgentToolName::SaveArtifact, AgentToolName::SubmitOutput],
                ask_agents: Vec::new(),
                writable_paths: vec![".".to_owned()],
            },
            output_contract: OutputContract::Any,
        },
        Duration::from_secs(60),
    );
    let workspace_file_body = format!(
        "# Notes\nKeep raw key in workspace: {}\n",
        secrets.saved_art_key
    );
    let save_reply = env
        .tools
        .call(
            &env.workspaces,
            ticket.expose(),
            AgentToolName::SaveArtifact,
            json!({
                "path": "notes/kept.md",
                "text": workspace_file_body
            }),
        )
        .await
        .map_err(|e| format!("{e:?}"))?;
    assert!(!save_reply.is_error, "{:?}", save_reply.payload);
    assert_eq!(
        std::fs::read_to_string(env.ws.join("notes/kept.md"))?,
        workspace_file_body,
        "workspace file written by save_artifact must remain unchanged"
    );
    let saved_arts = env
        .store
        .db()
        .list_artifacts(&flow_contracts::ArtifactFilter {
            invocation_id: Some("inv_save_bounds".to_owned()),
            ..Default::default()
        })
        .await?;
    assert_eq!(saved_arts.len(), 1);
    let art_id = &saved_arts[0].id;
    let stored_saved = env
        .store
        .db()
        .get_artifact(art_id)
        .await?
        .ok_or("missing stored save_artifact row")?;
    assert_clean(
        "save_artifact stored content_text",
        &stored_saved.content_text,
        &secrets,
        true,
    );
    let (st, saved_http) = req_raw(
        &env.router,
        env.addr,
        Method::GET,
        &format!("/api/artifacts/{art_id}/content"),
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_clean(
        "save_artifact GET content",
        &String::from_utf8(saved_http)?,
        &secrets,
        true,
    );

    // 3. 4 KiB logged-arguments cut (`LOGGED_ARGS_MAX_BYTES` = 4096): key straddles byte 4096.
    //    JSON prefix `{"output":{"kind":"text","text":"` is 33 bytes; padding 4055 bytes places
    //    the key start at byte 4088 so the key spans 4088..4120+ right across byte 4096.
    let pad_4k = "x".repeat(4055);
    let straddle_4k = format!("{pad_4k} {} tail-padding-after-4k", secrets.cut_4k_key);
    let reply_4k = env
        .tools
        .call(
            &env.workspaces,
            ticket.expose(),
            AgentToolName::SubmitOutput,
            json!({ "output": { "kind": "text", "text": straddle_4k } }),
        )
        .await
        .map_err(|e| format!("{e:?}"))?;
    assert!(!reply_4k.is_error);
    let calls_after_4k = env.store.db().list_tool_calls("inv_save_bounds").await?;
    let logged_4k = &calls_after_4k.last().ok_or("missing 4k call")?.args_json;
    assert_eq!(
        logged_4k.len(),
        flow_daemon::tool_service::LOGGED_ARGS_MAX_BYTES
    );
    assert_clean("4 KiB boundary args_json", logged_4k, &secrets, false);

    // 4. 64 KB row/offload cut (`ARTIFACT_DB_MAX_BYTES` = 65536): key straddles byte 65536 across
    //    tool_calls (args + result), artifacts, and invocations.
    let pad_64k = "y".repeat(ARTIFACT_DB_MAX_BYTES - 18);
    let straddle_64k_json = json!({
        "payload": format!("{pad_64k} {} {}", secrets.cut_64k_key, "z".repeat(2048))
    })
    .to_string();
    env.store
        .db()
        .insert_tool_call(
            &env.store.paths().assets,
            &ToolContext {
                invocation_id: "inv_save_bounds".to_owned(),
                run_id: RunId::new("run_bounds"),
                node_id: NodeId::new("dev"),
                kind: InvocationKind::Work,
                session_id: None,
                turn_id: None,
                card_id: None,
                workspace_root: env.ws.clone(),
                working_dir: env.ws.clone(),
                asset_worker: None,
                grants: ToolGrantSet::default(),
                output_contract: OutputContract::Any,
            },
            AgentToolName::GetArtifact,
            &straddle_64k_json,
            &straddle_64k_json,
            false,
            200,
            3,
        )
        .await?;
    let inspected = env
        .store
        .db()
        .list_inspected_tool_calls("inv_save_bounds")
        .await?;
    let big_call = inspected.last().ok_or("missing 64k call")?;
    assert_eq!(big_call.args_json.len(), ARTIFACT_DB_MAX_BYTES);
    assert_eq!(big_call.result_preview.len(), ARTIFACT_DB_MAX_BYTES);
    assert_clean(
        "64 KB boundary tool args_json",
        &big_call.args_json,
        &secrets,
        false,
    );
    assert_clean(
        "64 KB boundary tool result_preview",
        &big_call.result_preview,
        &secrets,
        false,
    );
    for blob in [&big_call.args_blob, &big_call.result_blob] {
        let blob_ref = blob.as_ref().ok_or("expected offloaded >64 KB tool blob")?;
        let blob_bytes = std::fs::read(env.store.asset_store().blob_path(&blob_ref.blake3_hash)?)?;
        assert_clean(
            "64 KB offloaded tool CAS blob",
            &String::from_utf8(blob_bytes)?,
            &secrets,
            true,
        );
    }

    let straddle_64k_doc = format!(
        "{} {} {}",
        "d".repeat(ARTIFACT_DB_MAX_BYTES - 8),
        secrets.cut_64k_key,
        "e".repeat(2048)
    );
    let stored_64k_doc = env
        .store
        .db()
        .store_text_with_64k_offload(
            &env.store.paths().assets,
            ArtifactRecord {
                id: "art_64k_doc".to_owned(),
                session_id: SessionId::new("ses_bounds"),
                turn_id: TurnId::new("trn_bounds"),
                card_id: None,
                chat_id: None,
                invocation_id: Some("inv_save_bounds".to_owned()),
                producer: "dev".to_owned(),
                iteration: 1,
                name: "big.md".to_owned(),
                relative_path: "docs/big.md".to_owned(),
                artifact_type: ArtifactType::Document,
                mime: "text/markdown".to_owned(),
                blake3_hash: Blake3Hash::new(""),
                size_bytes: 0,
                created_at_utc_ms: 20,
            },
            &straddle_64k_doc,
        )
        .await?;
    assert!(stored_64k_doc.offloaded);
    assert_eq!(stored_64k_doc.content_text.len(), ARTIFACT_DB_MAX_BYTES);
    assert_clean(
        "64 KB boundary artifact content_text",
        &stored_64k_doc.content_text,
        &secrets,
        false,
    );
    let doc_blob = std::fs::read(
        env.store
            .asset_store()
            .blob_path(&stored_64k_doc.record.blake3_hash)?,
    )?;
    assert_clean(
        "64 KB offloaded artifact CAS blob",
        &String::from_utf8(doc_blob)?,
        &secrets,
        true,
    );
    Ok(())
}

// AC 4: Builder chat message, trial run, and Prompt Lab cell/verdict with a key store the mark.
#[cfg(unix)]
#[tokio::test]
async fn builder_chat_trial_run_and_prompt_lab_store_the_mark() -> TestResult {
    let secrets = build_runtime_secrets()?;
    let trial_claude = format!(
        "#!/bin/sh\ncat >/dev/null\nprintf 'trial file %s\\n' '{}' > trial-note.txt\nprintf 'trial stderr %s\\n' '{}' >&2\nprintf '%s\\n' '{{\"type\":\"assistant\",\"message\":{{\"model\":\"claude-sonnet-4-6\",\"content\":[{{\"type\":\"thinking\",\"thinking\":\"trial reasoning {}\"}},{{\"type\":\"text\",\"text\":\"trial answer {}\"}}],\"usage\":{{\"input_tokens\":9,\"output_tokens\":4}}}}}}'\nprintf '%s\\n' '{{\"type\":\"result\",\"subtype\":\"success\",\"result\":\"trial answer {}\",\"usage\":{{\"input_tokens\":9,\"output_tokens\":4}}}}'\n",
        secrets.trial_key,
        secrets.trial_key,
        secrets.trial_key,
        secrets.trial_key,
        secrets.trial_key
    );
    let env = setup_env(&trial_claude).await?;

    // 1. Builder chat + message + draft step + stream hub frame.
    let (chat, draft) = env
        .store
        .db()
        .create_chat(CreateBuilderChatParams {
            title: format!("Chat {}", secrets.builder_key),
            summary: Some(format!("Summary {}", secrets.builder_key)),
            orchestrator_agent_id: None,
            target_flow_id: None,
            target_agent_id: None,
        })
        .await?;
    let mut stream_rx = env.streams.subscribe(&chat.id).await;
    env.streams
        .publish(
            &chat.id,
            &json!({ "type": "delta", "text": format!("stream {}", secrets.builder_key) }),
        )
        .await;
    let stream_frame = stream_rx.recv().await?;
    assert_clean("BuilderStreamHub frame", &stream_frame, &secrets, true);

    let msg = env
        .store
        .db()
        .append_message(AppendBuilderMessageParams {
            chat_id: chat.id.clone(),
            role: BuilderMessageRole::Assistant,
            content: format!("Builder reply {}", secrets.builder_key),
            tool_summaries: vec![BuilderToolCallSummary {
                tool_name: "edit_flow".to_owned(),
                summary: format!("updated {}", secrets.builder_key),
                succeeded: true,
            }],
            changed_items: vec![format!("node {}", secrets.builder_key)],
            step_id_before: None,
            token_usage: None,
        })
        .await?;
    assert_clean("BuilderMessage.content", &msg.content, &secrets, true);

    let agent_cfg = make_inproc_agent("agt_b", "AgentB", ("", ""), json!({ "kind": "any" }))?;
    let (_, step) = env
        .store
        .db()
        .save_draft_snapshot(
            &draft.id,
            BuilderDraftSnapshot {
                agents: vec![BuilderDraftAgent {
                    agent_id: AgentId::from("agt_b"),
                    config: agent_cfg,
                    base_revision: None,
                    is_new: true,
                }],
                flows: Vec::new(),
                rationales: vec![BuilderElementRationale {
                    target_kind: "agent".to_owned(),
                    target_id: "agt_b".to_owned(),
                    rationale: format!("why {}", secrets.builder_key),
                }],
            },
            format!("step {}", secrets.builder_key),
            Some(msg.id),
        )
        .await?;
    assert_clean("BuilderDraftStep.label", &step.label, &secrets, true);

    // 2. Trial run via POST /api/agents/{id}/test (fake CLI writing reasoning, answer, stderr log,
    //    and a workspace text file holding `trial_key`), plus `insert_trial_run` brief masking.
    let trial_profile: AgentProfile = serde_json::from_value(json!({
        "id": "agt_trial_cli",
        "project_id": null,
        "name": "Trial CLI",
        "role": "tester",
        "avatar_cas_hash": null,
        "runtime": {
            "runtime_kind": "cli_harness",
            "provider": "ClaudeCode",
            "model": "claude-sonnet-4-6",
            "effort": null,
            "system_prompt": "",
            "main_prompt": "{{prompt}}",
            "tools": { "read": true, "edit": true, "shell": false, "web": false, "library_item_ids": [] }
        },
        "output_contract": { "kind": "text", "expected_files": ["trial-note.txt"] },
        "budgets": { "timeout_secs": 30, "max_turns": null, "max_consults": null },
        "created_at_utc_ms": 1,
        "updated_at_utc_ms": 1
    }))?;
    persist_global_agent_profile_file_first(
        &env.daemon_db,
        &env.data,
        &trial_profile,
        definitions::build_harness_registry(Some(&env.data)).as_ref(),
        false,
        None,
    )
    .await
    .map_err(|e| format!("{e:?}"))?;

    let (st, started_trial): (StatusCode, Value) = req_json(
        &env.router,
        env.addr,
        Method::POST,
        "/api/agents/agt_trial_cli/test",
        Some(json!({
            "brief": "Run trial check",
            "workspace_root": env.ws
        })),
    )
    .await?;
    assert!(st.is_success(), "{st}: {started_trial}");
    let trial_run_id = RunId::new(
        started_trial["run_id"]
            .as_str()
            .ok_or("missing trial run_id")?,
    );

    let mut trial_view: Option<TrialRunView> = None;
    for _ in 0..200 {
        let (st, view): (StatusCode, TrialRunView) = req_json(
            &env.router,
            env.addr,
            Method::GET,
            &format!("/api/trials/{trial_run_id}"),
            None,
        )
        .await?;
        assert_eq!(st, StatusCode::OK);
        if matches!(
            view.run.summary.status,
            RunStatus::Succeeded | RunStatus::Failed | RunStatus::Cancelled
        ) {
            trial_view = Some(view);
            break;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    let trial_view = trial_view.ok_or("trial run timed out")?;
    assert_clean(
        "TrialRunView JSON",
        &serde_json::to_string(&trial_view)?,
        &secrets,
        true,
    );
    env.store
        .db()
        .insert_trial_run(
            &RunId::new("run_trial_brief_mask"),
            &AgentId::new("agt_trial_cli"),
            &format!("brief with {}", secrets.trial_key),
        )
        .await?;

    // Sweep store.db and assets/ after Builder + Trial run.
    sweep_all_sqlite_text_columns(env.store.db(), &secrets).await?;
    let asset_files = collect_files(&WorkspacePaths::of(&env.ws).assets)?;
    assert!(!asset_files.is_empty(), "expected trial CAS assets");
    let mut trial_marked = 0usize;
    for (rel, bytes) in &asset_files {
        let text = String::from_utf8_lossy(bytes);
        assert_clean(
            &format!("trial assets/{}", rel.display()),
            &text,
            &secrets,
            false,
        );
        if text.contains(SECRET_REMOVED_MARK) {
            trial_marked += 1;
        }
    }
    assert!(
        trial_marked > 0,
        "expected masked trial log/file in assets/"
    );

    // 3. Prompt Lab cell and verdict in `<workspace>/.prometheon/plugins/prompt-lab/lab.db`.
    let lab = LabStore::of(&env.ws, &PluginId::new("prompt-lab")).ok_or("lab store path")?;
    let exp: LabExperiment = serde_json::from_value(json!({
        "experiment_id": "lab_mask_1",
        "name": "Masking Lab",
        "target": { "kind": "agent_main_prompt", "agent_id": "agt_trial_cli" },
        "variants": [],
        "cases": [],
        "scoring": { "kind": "checks_only" },
        "limits": { "max_runs": 4 },
        "created_at_utc_ms": 1
    }))?;
    let cell: LabCell = serde_json::from_value(json!({
        "cell": {
            "experiment_id": "lab_mask_1",
            "case_id": "c1",
            "arm": { "kind": "baseline" }
        },
        "status": { "kind": "failed" },
        "output": {
            "hash": "a".repeat(64),
            "kind": "Text",
            "mime": "text/plain",
            "size_bytes": 10,
            "filename": format!("cell {}.txt", secrets.lab_key),
            "producer_node": "trial"
        }
    }))?;
    let verdict: JudgeVerdict = serde_json::from_value(json!({
        "experiment_id": "lab_mask_1",
        "case_id": "c1",
        "compared": [
            { "kind": "baseline" },
            { "kind": "variant", "variant_id": "v1" }
        ],
        "outcome": {
            "kind": "no_verdict",
            "reason": format!("judge rationale {}", secrets.lab_key)
        },
        "judge_agent_id": "agt_trial_cli",
        "judge_run_id": "run_judge_1",
        "summary": format!("judge summary {}", secrets.lab_key)
    }))?;
    lab.save_experiment(&exp).await?;
    lab.save_cell(&cell).await?;
    lab.save_verdict(&verdict).await?;

    let cells = lab.cells(&exp.experiment_id).await?;
    let verdicts = lab.verdicts(&exp.experiment_id).await?;
    assert_clean(
        "LabStore::cells",
        &serde_json::to_string(&cells)?,
        &secrets,
        true,
    );
    assert_clean(
        "LabStore::verdicts",
        &serde_json::to_string(&verdicts)?,
        &secrets,
        true,
    );

    let lab_db_path = WorkspacePaths::of(&env.ws)
        .plugin_data_dir("prompt-lab")
        .ok_or("plugin_data_dir")?
        .join("lab.db");
    let mut conn = SqliteConnectOptions::new()
        .filename(&lab_db_path)
        .read_only(true)
        .connect()
        .await?;
    for table in ["experiments", "cells", "marks", "verdicts"] {
        let rows: Vec<String> =
            sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT json FROM {table}")))
                .fetch_all(&mut conn)
                .await?;
        for raw in &rows {
            assert_clean(&format!("lab.db {table}.json"), raw, &secrets, false);
        }
    }
    conn.close().await?;
    Ok(())
}

// AC 5: Reading the invocation, its tool calls, its artifacts and its log with GET returns the
// mark and leaves store.db and the assets/ folder unchanged (same bytes and same number of files).
#[tokio::test]
async fn get_invocation_tool_calls_artifacts_and_log_return_mark_and_leave_store_and_assets_unchanged()
-> TestResult {
    let secrets = build_runtime_secrets()?;
    let env = setup_env("#!/bin/sh\nexit 0\n").await?;

    if let Ok(mut m) = env.adapter.mode.lock() {
        *m = InprocMode::FullRun(Box::new(secrets.clone()));
    }
    let dev_agent = make_inproc_agent(
        "agt_ro_dev",
        "RoDev",
        ("Sys", "Main"),
        json!({ "kind": "text", "expected_files": ["docs/declared.md"] }),
    )?;
    let arch_agent =
        make_inproc_agent("agt_ro_arch", "RoArch", ("", ""), json!({ "kind": "any" }))?;
    let mut peers = BTreeMap::new();
    peers.insert(
        NodeId::new("arch"),
        PlannedNode {
            sub_agents: None,
            template: None,
            snapshot: arch_agent,
            prompt: ComposedPromptBundle::default(),
            consult_system_parts: None,
            grants: ToolGrantSet::default(),
            mcp_servers: Vec::new(),
        },
    );
    let cancel = CancellationToken::new();
    let _scope = env.tools.consultations.register(
        "inv_ro_1",
        ConsultScope {
            chain: vec![NodeId::new("dev")],
            asker_agent_id: AgentId::new("agt_ro_dev"),
            lines: vec![ResolvedTalkLine {
                line_id: "tl_ro".to_owned(),
                step_id: None,
                peer: NodeId::new("arch"),
                purpose: None,
                max_messages: 2,
            }],
            max_consults: Some(2),
            peers,
            working_dir: env.ws.clone(),
            read_only_dirs: None,
            runner: env.runner.clone(),
            cancel: cancel.clone(),
        },
    );

    let (st, session): (StatusCode, Session) = req_json(
        &env.router,
        env.addr,
        Method::POST,
        "/api/sessions",
        Some(json!({
            "project_id": env.project_id,
            "title": "Readonly Check",
            "brief": "Check GET leaves store.db and assets unchanged",
            "yolo_enabled": false,
            "turns": [{
                "round": 1,
                "title": "S1",
                "requires": "",
                "output_spec": {
                    "requirement": "Required",
                    "expected_kind": "Text",
                    "description": "Doc"
                },
                "human_gate": false,
                "agent_names": ["RoDev"]
            }]
        })),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);
    let turn_id = session.turns.first().ok_or("missing turn")?.id.clone();

    let mut plan = make_plan(
        &env,
        "inv_ro_1",
        "run_ro_1",
        "dev",
        dev_agent,
        &format!("ro prompt {}", secrets.prompt_key),
        ComposedPromptBundle {
            system_parts: Vec::new(),
            main_parts: vec![ComposedPromptPart {
                origin: PromptPartOrigin::HandoffBrief,
                source: None,
                content: format!("ro prompt {}", secrets.prompt_key),
            }],
            warnings: Vec::new(),
        },
    );
    plan.session_id = Some(session.id.clone());
    plan.turn_id = Some(turn_id.clone());
    plan.grants = ToolGrantSet {
        tools: vec![
            AgentToolName::AskAgent,
            AgentToolName::GetArtifact,
            AgentToolName::SubmitOutput,
        ],
        ask_agents: vec![AgentId::from("arch")],
        writable_paths: vec![".".to_owned()],
    };
    let run_res = env
        .runner
        .run(
            &env.store,
            InvocationRequest {
                coordinator: None,
                plan,
                owned_paths: None,
                check_command: None,
                publish_node_events: true,
                cancel,
            },
        )
        .await;
    assert!(run_res.error_class.is_none(), "{run_res:?}");

    // Also add an offloaded >64 KB artifact so GET /api/artifacts/{id}/content reads CAS too.
    let big_art = env
        .store
        .db()
        .store_text_with_64k_offload(
            &env.store.paths().assets,
            ArtifactRecord {
                id: "art_ro_big".to_owned(),
                session_id: session.id.clone(),
                turn_id,
                card_id: None,
                chat_id: None,
                invocation_id: Some("inv_ro_1".to_owned()),
                producer: "dev".to_owned(),
                iteration: 1,
                name: "big_ro.md".to_owned(),
                relative_path: "docs/big_ro.md".to_owned(),
                artifact_type: ArtifactType::Document,
                mime: "text/markdown".to_owned(),
                blake3_hash: Blake3Hash::new(""),
                size_bytes: 0,
                created_at_utc_ms: 50,
            },
            &format!("{} {}", "m".repeat(70 * 1024), secrets.saved_art_key),
        )
        .await?;
    assert!(big_art.offloaded);

    // Checkpoint WAL, drop our local handle, close writable workspace handles, and clear locks.
    let paths = WorkspacePaths::of(&env.ws);
    sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)")
        .execute(env.store.db().pool())
        .await?;
    let TestEnv {
        _tmp,
        ws,
        addr,
        router,
        workspaces,
        store,
        ..
    } = env;
    drop(store);
    workspaces.close_all().await;
    let _ = std::fs::remove_file(paths.root.join(LOCK_FILE_NAME));
    let _ = std::fs::remove_file(paths.root.join(LOCK_OWNER_FILE_NAME));

    let before_store_bytes = std::fs::read(&paths.store_db)?;
    let before_store_mtime = std::fs::metadata(&paths.store_db)?.modified()?;
    let before_assets = collect_files(&paths.assets)?;
    assert!(
        !before_assets.is_empty(),
        "expected sealed log and offloaded CAS blobs"
    );

    // 1. GET invocation detail.
    let (st, detail): (StatusCode, InvocationDetailResponse) = req_json(
        &router,
        addr,
        Method::GET,
        "/api/invocations/inv_ro_1",
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_clean(
        "GET /api/invocations/inv_ro_1",
        &serde_json::to_string(&detail)?,
        &secrets,
        true,
    );

    // 2. GET invocation tool calls.
    let (st, tcs): (StatusCode, Vec<ToolCallRecord>) = req_json(
        &router,
        addr,
        Method::GET,
        "/api/invocations/inv_ro_1/tool-calls",
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert!(!tcs.is_empty());
    assert_clean(
        "GET /api/invocations/inv_ro_1/tool-calls",
        &serde_json::to_string(&tcs)?,
        &secrets,
        true,
    );

    // 3. GET artifacts list and each artifact's content (inline + CAS-offloaded).
    let (st, arts): (StatusCode, Vec<ArtifactRecord>) = req_json(
        &router,
        addr,
        Method::GET,
        "/api/artifacts?invocation_id=inv_ro_1",
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(arts.len(), 2);
    for art in &arts {
        let (st, body) = req_raw(
            &router,
            addr,
            Method::GET,
            &format!("/api/artifacts/{}/content", art.id),
            None,
        )
        .await?;
        assert_eq!(st, StatusCode::OK);
        assert_clean(
            &format!("GET /api/artifacts/{}/content", art.id),
            &String::from_utf8(body)?,
            &secrets,
            true,
        );
    }

    // 4. GET sealed invocation log from CAS.
    let log_url = detail
        .log_blob
        .as_ref()
        .ok_or("missing detail.log_blob")?
        .download_url
        .clone();
    let (st, log_bytes) = req_raw(&router, addr, Method::GET, &log_url, None).await?;
    assert_eq!(st, StatusCode::OK);
    assert_clean(
        "GET sealed invocation log",
        &String::from_utf8(log_bytes)?,
        &secrets,
        true,
    );

    // Verify store.db and assets/ are completely unchanged (same bytes and same number of files).
    let after_store_bytes = std::fs::read(&paths.store_db)?;
    let after_store_mtime = std::fs::metadata(&paths.store_db)?.modified()?;
    let after_assets = collect_files(&paths.assets)?;
    assert_eq!(
        after_store_bytes, before_store_bytes,
        "GET routes must leave store.db bytes unchanged"
    );
    assert_eq!(
        after_store_mtime, before_store_mtime,
        "GET routes must leave store.db mtime unchanged"
    );
    assert_eq!(
        after_assets.len(),
        before_assets.len(),
        "GET routes must leave assets/ file count unchanged"
    );
    assert_eq!(
        after_assets, before_assets,
        "GET routes must leave assets/ file bytes unchanged"
    );
    assert!(
        !paths.root.join(LOCK_OWNER_FILE_NAME).exists(),
        "GET routes must not acquire workspace writer lock"
    );
    let WorkspaceLookup::Open(opened) = workspaces.lookup(&ws).await? else {
        return Err("expected read-only workspace store handle".into());
    };
    assert!(!opened.is_writable(), "GET must open store.db read-only");
    drop(_tmp);
    Ok(())
}
