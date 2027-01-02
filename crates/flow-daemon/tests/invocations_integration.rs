#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! Integration tests for `INSPECT-03`: per-iteration invocation persistence, immutable
//! `AgentDefinitionSnapshot`, >64 KB BLAKE3 CAS blob offloading, and read-only
//! `GET /api/invocations/{id}` resolution using `router.oneshot(...)` (zero TCP sockets).

mod support;

use std::{
    collections::BTreeMap,
    net::SocketAddr,
    path::PathBuf,
    sync::{Arc, Mutex},
};

use async_trait::async_trait;
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    AgentConfigFile, AgentId, AgentInvocation, AgentMessageKind, AgentProfile, AgentToolName,
    CliHarnessBackend, CliProviderDetector, ComposedPromptBundle, ComposedPromptPart,
    ConversationMode, EffortId, HarnessAdapter, HarnessCommandLine, HarnessDescriptor,
    HarnessDetection, HarnessId, HarnessRegistry, HarnessStreamEvent, InvocationDetailResponse,
    InvocationRecord, LogStream, NodeId, OutputContract, OutputKind, PromptPartOrigin,
    PromptSection, QuotaStatus, RawLogChunk, RunId, Session, SessionId, StepId, StreamSource,
    TokenUsage, ToolEndpoint, ToolGrantSet, TurnId, WorkspacePaths,
    session_runtime::{ConcurrencySettings, InvocationKind, InvocationPlan},
    traits::{HarnessOutcome, HarnessRequest},
};
use flow_daemon::{
    AgentToolService, AppState, BuilderTokenStore, ConsultScope, DaemonConfig, DaemonDb,
    InvocationRequest, InvocationRunner, LockOrigin, OriginPolicy, RunManager, ToolContext,
    WorkspaceStore, WorkspaceStores, acquire_dir_lock, acquire_state_db_lock,
    agent_executor::PlannedNode,
    build_router, builder_runner, concurrency_pool, definitions, git_identity_cache,
    limit_holds::{LimitHoldScheduler, LimitProbe, ProbeResult},
    session_driver::SessionDrivers,
    triggers_service,
};
use flow_engine::{ARTIFACT_DB_MAX_BYTES, consultations::ResolvedTalkLine};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

struct FakeBackend;

impl CliHarnessBackend for FakeBackend {
    fn harness_id(&self) -> HarnessId {
        HarnessId::new("ClaudeCode")
    }
    fn class_name(&self) -> &'static str {
        "ClaudeCodeHarness"
    }
    fn display_name(&self) -> &'static str {
        "Claude Code"
    }
    fn binary_name(&self) -> &'static str {
        "claude"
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
            program: "claude".into(),
            args: vec![inv.prompt.clone()],
            ..HarnessCommandLine::default()
        }
    }
    fn parse_stream_line(&self, line: &str, _: StreamSource) -> Vec<HarnessStreamEvent> {
        serde_json::from_str(line).map_or_default(|e| vec![e])
    }
}

struct FakeRegistry(Arc<dyn HarnessRegistry>);

impl HarnessRegistry for FakeRegistry {
    fn get(&self, id: &HarnessId) -> Option<Arc<dyn CliHarnessBackend>> {
        (id.as_str() == "ClaudeCode").then(|| Arc::new(FakeBackend) as Arc<dyn CliHarnessBackend>)
    }
    fn all(&self) -> Vec<Arc<dyn CliHarnessBackend>> {
        vec![Arc::new(FakeBackend)]
    }
    fn descriptor(&self, id: &HarnessId) -> Option<HarnessDescriptor> {
        self.0.descriptor(id)
    }
}

struct NoClis;

#[async_trait]
impl CliProviderDetector for NoClis {
    async fn detect(&self) -> Vec<HarnessDetection> {
        Vec::new()
    }
}

struct ClearProbe;

#[async_trait]
impl LimitProbe for ClearProbe {
    async fn probe(&self, _: &HarnessId, _: &WorkspacePaths) -> ProbeResult {
        ProbeResult::Clear
    }
}

#[derive(Clone)]
enum ScriptMode {
    Plain,
    Oversized {
        reasoning: String,
        output: String,
        submit_text: String,
    },
    SessionWithConsult,
}

struct ScriptedAdapter {
    mode: Mutex<ScriptMode>,
    tools: AgentToolService,
    workspaces: Arc<WorkspaceStores>,
}

async fn send_line(tx: &mpsc::Sender<RawLogChunk>, node_id: &NodeId, line: Value) {
    let chunk = RawLogChunk {
        node_id: node_id.clone(),
        stream: LogStream::Stdout,
        bytes: format!("{line}\n").into_bytes(),
        timestamp_unix_ms: 1,
    };
    let _ = tx.send(chunk).await;
}

#[async_trait]
impl HarnessAdapter for ScriptedAdapter {
    async fn execute(
        &self,
        req: HarnessRequest,
        log_tx: mpsc::Sender<RawLogChunk>,
        _: CancellationToken,
    ) -> flow_contracts::ContractResult<HarnessOutcome> {
        let mode = self.mode.lock().map_or(ScriptMode::Plain, |g| g.clone());
        let ticket = req.tool_access.as_ref().map(|a| a.ticket.clone());
        let is_consult = req
            .command_line
            .args
            .iter()
            .any(|a| a.contains("consults you while it works"));

        send_line(
            &log_tx,
            &req.node_id,
            json!({ "type": "session_started", "session_id": "cli-inspect" }),
        )
        .await;
        send_line(
            &log_tx,
            &req.node_id,
            json!({
                "type": "usage",
                "usage": { "input_tokens": 120, "output_tokens": 45 },
                "scope": "delta",
                "model": "claude-sonnet-4-6"
            }),
        )
        .await;

        match mode {
            ScriptMode::Plain => {
                send_line(
                    &log_tx,
                    &req.node_id,
                    json!({ "type": "reasoning", "text": format!("iter {} plan", req.iteration) }),
                )
                .await;
                send_line(
                    &log_tx,
                    &req.node_id,
                    json!({ "type": "text", "text": format!("iter {} done", req.iteration) }),
                )
                .await;
            }
            ScriptMode::Oversized {
                reasoning,
                output,
                submit_text,
            } => {
                send_line(
                    &log_tx,
                    &req.node_id,
                    json!({ "type": "reasoning", "text": reasoning }),
                )
                .await;
                send_line(
                    &log_tx,
                    &req.node_id,
                    json!({ "type": "text", "text": output }),
                )
                .await;
                if let Some(t) = &ticket {
                    let args = json!({ "output": { "kind": "text", "text": submit_text } });
                    self.tools
                        .call(
                            &self.workspaces,
                            t.expose(),
                            AgentToolName::SubmitOutput,
                            args,
                        )
                        .await
                        .map_err(|e| flow_contracts::ContractError::Other(format!("{e:?}")))?;
                }
            }
            ScriptMode::SessionWithConsult => {
                if is_consult {
                    send_line(
                        &log_tx,
                        &req.node_id,
                        json!({ "type": "reasoning", "text": "REST is simpler" }),
                    )
                    .await;
                    send_line(
                        &log_tx,
                        &req.node_id,
                        json!({ "type": "text", "text": "Use REST with JSON." }),
                    )
                    .await;
                } else {
                    send_line(
                        &log_tx,
                        &req.node_id,
                        json!({ "type": "reasoning", "text": "Comparing REST vs RPC" }),
                    )
                    .await;
                    if let Some(t) = &ticket {
                        let ask = json!({ "agent_id": "arch", "question": "Use REST or RPC?" });
                        let answer = self
                            .tools
                            .call(&self.workspaces, t.expose(), AgentToolName::AskAgent, ask)
                            .await
                            .map_err(|e| flow_contracts::ContractError::Other(format!("{e:?}")))?;
                        assert!(!answer.is_error, "ask_agent failed: {}", answer.payload);

                        let save = json!({
                            "path": "notes/design.md",
                            "text": "# Design\nUse REST with JSON.\n"
                        });
                        let saved = self
                            .tools
                            .call(
                                &self.workspaces,
                                t.expose(),
                                AgentToolName::SaveArtifact,
                                save,
                            )
                            .await
                            .map_err(|e| flow_contracts::ContractError::Other(format!("{e:?}")))?;
                        assert!(!saved.is_error, "save_artifact failed: {}", saved.payload);

                        let submit = json!({
                            "output": { "kind": "text", "text": "Design note completed." }
                        });
                        let submitted = self
                            .tools
                            .call(
                                &self.workspaces,
                                t.expose(),
                                AgentToolName::SubmitOutput,
                                submit,
                            )
                            .await
                            .map_err(|e| flow_contracts::ContractError::Other(format!("{e:?}")))?;
                        assert!(
                            !submitted.is_error,
                            "submit_output failed: {}",
                            submitted.payload
                        );
                    }
                    send_line(
                        &log_tx,
                        &req.node_id,
                        json!({ "type": "text", "text": "Work complete." }),
                    )
                    .await;
                }
            }
        }

        Ok(HarnessOutcome {
            exit_code: 0,
            token_usage: TokenUsage {
                input_tokens: 120,
                output_tokens: 45,
            },
            quota_status: QuotaStatus::Healthy,
            stdout_json: None,
            stdout_text: String::new(),
            captured_files: Vec::new(),
        })
    }
}

struct TestHarness {
    _tmp: TempDir,
    ws: PathBuf,
    scratch: PathBuf,
    addr: SocketAddr,
    router: Router,
    store: Arc<WorkspaceStore>,
    tools: AgentToolService,
    runner: InvocationRunner,
    project_id: String,
}

async fn setup_harness(mode: ScriptMode) -> TestResult<TestHarness> {
    let tmp = TempDir::new()?;
    let root = std::fs::canonicalize(tmp.path())?;
    let (data, ws, scratch) = (root.join("data"), root.join("ws"), root.join("scratch"));
    std::fs::create_dir_all(&ws)?;
    std::fs::create_dir_all(&scratch)?;

    let cfg = support::accepted(DaemonConfig {
        data_dir: data.clone(),
        git_config_global: support::test_git_config(),
        ..DaemonConfig::default()
    });
    let dir_lock = Arc::new(acquire_dir_lock(&data)?);
    let db_lock = acquire_state_db_lock(&data, LockOrigin::Daemon)?;
    let db = DaemonDb::connect(&db_lock.data_dir).await?;
    let harnesses: Arc<dyn HarnessRegistry> = Arc::new(FakeRegistry(
        definitions::build_harness_registry(Some(&data)),
    ));
    let git_cfg = cfg.git_config_global.ok_or("missing sandbox git config")?;
    let id_env = flow_git_cas::IdentityEnv::Sandbox {
        global_config: git_cfg,
    };
    let workspaces = Arc::new(
        WorkspaceStores::with_data_dir(db_lock.data_dir.clone()).with_identity_env(id_env),
    );
    let detection = support::nowhere_detection(&["ClaudeCode"]);
    let tools = AgentToolService::default();
    let holds = LimitHoldScheduler::new(db.clone(), Arc::clone(&workspaces), Arc::new(ClearProbe));
    let adapter = Arc::new(ScriptedAdapter {
        mode: Mutex::new(mode),
        tools: tools.clone(),
        workspaces: Arc::clone(&workspaces),
    });
    let addr: SocketAddr = "127.0.0.1:18081".parse()?;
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
    let state = AppState {
        data_dir: data,
        listen_addr: addr,
        db: db.clone(),
        workspaces: Arc::clone(&workspaces),
        dir_lock,
        run_manager,
        harness_adapter: Arc::clone(&adapter) as Arc<dyn HarnessAdapter>,
        harness_registry: harnesses,
        provider_detector: Arc::new(NoClis),
        detection_cache: detection,
        builder_tokens: BuilderTokenStore::new(),
        builder_streams: builder_runner::BuilderStreamHub::default(),
        tool_service: tools.clone(),
        limit_holds: holds,
        session_drivers: SessionDrivers::default(),
        emergency_stop: Arc::default(),
        concurrency,
        settings_writes: Arc::default(),
        triggers: Arc::new(triggers_service::TriggerService::new(Arc::new(
            triggers_service::SystemClock::new(db),
        ))),
        git_identity: git_identity_cache::GitIdentityCache::boot(Arc::new(id_probe)).await,
        plugin_clone_dir: std::env::temp_dir(),
        environment: Arc::new(flow_daemon::env_policy::StartupEnvironment::load(
            &root.join("data"),
        )),
        attention: Arc::default(),
        chat_dispatch: Arc::default(),
        install: Arc::default(),
        plugin_host: Arc::default(),
        theme_icon: Arc::default(),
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
        Some(json!({ "name": "Inspect Project", "description": "", "root_path": ws })),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED, "{proj}");
    let project_id = proj["id"].as_str().ok_or("missing project id")?.to_owned();
    let store = workspaces.open(&ws).await?;

    Ok(TestHarness {
        _tmp: tmp,
        ws,
        scratch,
        addr,
        router,
        store,
        tools,
        runner,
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

fn make_agent_config(
    agent_id: &str,
    name: &str,
    role: &str,
    model: &str,
    effort: Option<&str>,
    (system_prompt, main_prompt): (&str, &str),
    output_contract: Value,
) -> TestResult<AgentConfigFile> {
    Ok(serde_json::from_value(json!({
        "schema_version": 1,
        "agent_id": agent_id,
        "name": name,
        "role": role,
        "category": "Dev",
        "harness_class": "ClaudeCodeHarness",
        "provider": "ClaudeCode",
        "model": model,
        "effort": effort,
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

impl TestHarness {
    fn make_plan(
        &self,
        invocation_id: &str,
        run_id: &str,
        node_id: &str,
        iteration: u32,
        agent: AgentConfigFile,
        prompt: ComposedPromptBundle,
    ) -> InvocationPlan {
        let (ws, scratch) = (&self.ws, &self.scratch);
        InvocationPlan {
            invocation_id: invocation_id.to_owned(),
            kind: InvocationKind::Work,
            run_id: RunId::new(run_id),
            node_id: NodeId::new(node_id),
            agent_id: agent.agent_id.clone(),
            iteration,
            session_id: None,
            turn_id: None,
            card_id: None,
            parent_invocation_id: None,
            conversation_id: None,
            budgets: agent.budgets.clone(),
            invocation: AgentInvocation {
                read_only_dirs: None,
                model: Some(agent.model.clone()),
                effort: agent.effort.clone(),
                system_prompt: agent.system_prompt.clone(),
                prompt: "Run task".to_owned(),
                conversation: ConversationMode::Fresh,
                permissions: agent.tools.clone(),
                working_dir: ws.clone(),
                extra_dirs: Vec::new(),
                mcp_servers: Vec::new(),
                scratch_dir: scratch.clone(),
                resume_session_id: None,
                fork_session: None,
                stdin_prompt: None,
                workspace_root: Some(ws.clone()),
                sub_agents: None,
            },
            agent_snapshot: agent,
            prompt,
            grants: ToolGrantSet::default(),
            expected_output: None,
            start_ref: None,
        }
    }
}

#[tokio::test]
async fn loop_iterations_persist_distinct_rows_and_preserve_immutable_agent_snapshot() -> TestResult
{
    let fx = setup_harness(ScriptMode::Plain).await?;

    // Create a mutable agent profile via HTTP API.
    let (st, created): (StatusCode, AgentProfile) = req_json(
        &fx.router,
        fx.addr,
        Method::POST,
        "/api/agents",
        Some(json!({
            "name": "Builder V1",
            "role": "Backend Engineer",
            "runtime": {
                "runtime_kind": "cli_harness",
                "provider": "ClaudeCode",
                "model": "claude-sonnet-4-6",
                "effort": "medium",
                "system_prompt": "Original system prompt.",
                "main_prompt": "Original main prompt.",
                "tools": { "read": true, "edit": true, "shell": false, "web": false, "library_item_ids": [] }
            },
            "output_contract": { "kind": "any" },
            "budgets": { "timeout_secs": 60 }
        })),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);

    // Seed run row so GET /api/runs/{id}/invocations resolves the run.
    sqlx::query(
        "INSERT INTO runs (id, flow_id, flow_snapshot_json, status, started_at_ms)
         VALUES ('run_loop_1', 'flw_1', '{}', 'Running', 1000)",
    )
    .execute(fx.store.db().pool())
    .await?;

    let snapshot_v1 = make_agent_config(
        created.id.as_str(),
        "Builder V1",
        "Backend Engineer",
        "claude-sonnet-4-6",
        Some("medium"),
        ("Original system prompt.", "Original main prompt."),
        json!({ "kind": "any" }),
    )?;
    let prompt = ComposedPromptBundle {
        system_parts: vec![ComposedPromptPart {
            origin: PromptPartOrigin::AgentSystem,
            source: Some("Builder V1".to_owned()),
            content: "Original system prompt.".to_owned(),
        }],
        main_parts: vec![ComposedPromptPart {
            origin: PromptPartOrigin::MainTemplate,
            source: None,
            content: "Implement feature".to_owned(),
        }],
        warnings: Vec::new(),
    };

    // Execute loop iteration 1 and iteration 2 on the exact same (run_id, node_id).
    for (inv_id, iter) in [("inv_loop_iter_1", 1_u32), ("inv_loop_iter_2", 2_u32)] {
        let plan = fx.make_plan(
            inv_id,
            "run_loop_1",
            "dev_node",
            iter,
            snapshot_v1.clone(),
            prompt.clone(),
        );
        let res = fx
            .runner
            .run(
                &fx.store,
                InvocationRequest {
                    plan,
                    owned_paths: None,
                    check_command: None,
                    publish_node_events: true,
                    cancel: CancellationToken::new(),
                    coordinator: None,
                },
            )
            .await;
        assert_eq!(res.error_class, None, "{:?}", res.error_message);
    }

    // Mutate the agent definition after both iterations ran.
    let (st, edited): (StatusCode, AgentProfile) = req_json(
        &fx.router,
        fx.addr,
        Method::PUT,
        &format!("/api/agents/{}", created.id),
        Some(json!({
            "name": "Builder V2 Edited",
            "role": "Principal Architect",
            "runtime": {
                "runtime_kind": "cli_harness",
                "provider": "ClaudeCode",
                "model": "claude-opus-4-6",
                "effort": "high",
                "system_prompt": "Mutated system prompt.",
                "main_prompt": "Mutated main prompt.",
                "tools": { "read": true, "edit": false, "shell": false, "web": false, "library_item_ids": [] }
            },
            "output_contract": { "kind": "verdict" },
            "budgets": { "timeout_secs": 90 }
        })),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(edited.name, "Builder V2 Edited");

    // Both loop attempts must exist without overwriting iteration 1.
    let (st, list): (StatusCode, Vec<InvocationRecord>) = req_json(
        &fx.router,
        fx.addr,
        Method::GET,
        "/api/runs/run_loop_1/invocations",
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(list.len(), 2);
    assert_eq!(
        list.iter()
            .map(|r| (r.id.as_str(), r.iteration))
            .collect::<Vec<_>>(),
        vec![("inv_loop_iter_1", 1), ("inv_loop_iter_2", 2)]
    );

    let (st, compat): (StatusCode, InvocationRecord) = req_json(
        &fx.router,
        fx.addr,
        Method::GET,
        "/api/invocations/inv_loop_iter_1",
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(&compat, &list[0]);

    // Iteration 1's snapshot must remain completely unchanged after editing the agent.
    let (st, detail): (StatusCode, InvocationDetailResponse) = req_json(
        &fx.router,
        fx.addr,
        Method::GET,
        "/api/invocations/inv_loop_iter_1",
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(detail.iteration, 1);
    assert_eq!(detail.model.as_deref(), Some("claude-sonnet-4-6"));
    assert_eq!(detail.effort, Some(EffortId::new("medium")));
    assert_eq!(detail.output_text.as_deref(), Some("iter 1 done"));
    let snap = detail
        .agent_definition_snapshot
        .as_ref()
        .ok_or("missing immutable agent_definition_snapshot")?;
    assert_eq!(
        (
            snap.agent_id.as_str(),
            snap.name.as_str(),
            snap.role.as_str(),
            snap.model.as_str(),
            snap.effort.as_ref().map(EffortId::as_str),
            snap.system_prompt.as_str(),
            snap.main_prompt.as_str(),
        ),
        (
            created.id.as_str(),
            "Builder V1",
            "Backend Engineer",
            "claude-sonnet-4-6",
            Some("medium"),
            "Original system prompt.",
            "Original main prompt.",
        )
    );
    let snap_cfg = snap.config.as_ref().ok_or("missing snapshot config")?;
    assert_eq!(snap_cfg.model, "claude-sonnet-4-6");
    assert_eq!(snap_cfg.system_prompt, "Original system prompt.");

    // Compatibility views must exist in workspace store.
    let views: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM sqlite_master WHERE type = 'view'
         AND name IN ('invocation_tool_calls', 'consultation_messages') ORDER BY name",
    )
    .fetch_all(fx.store.db().pool())
    .await?;
    assert_eq!(
        views,
        vec!["consultation_messages", "invocation_tool_calls"]
    );
    Ok(())
}

#[tokio::test]
async fn oversized_payloads_offload_to_cas_with_truncated_previews_and_asset_downloads()
-> TestResult {
    // Build >64 KB (~80 KB) payloads including multi-byte UTF-8 characters near the boundary.
    let large_prompt_part = format!("PROMPT:{}", "é".repeat(40 * 1024));
    let large_reasoning = format!("REASONING:{}", "€".repeat(28 * 1024));
    let large_output = format!("OUTPUT:{}", "a".repeat(80 * 1024));
    let large_submit_text = format!("SUBMIT:{}", "b".repeat(80 * 1024));
    let expected_submit_args =
        serde_json::to_string(&json!({ "output": { "kind": "text", "text": large_submit_text } }))?;
    let large_direct_args = format!(r#"{{"payload":"{}"}}"#, "c".repeat(80 * 1024));
    let large_direct_result = format!(r#"{{"result":"{}"}}"#, "d".repeat(80 * 1024));
    assert!(large_prompt_part.len() > ARTIFACT_DB_MAX_BYTES);
    assert!(large_reasoning.len() > ARTIFACT_DB_MAX_BYTES);
    assert!(large_output.len() > ARTIFACT_DB_MAX_BYTES);
    assert!(expected_submit_args.len() > ARTIFACT_DB_MAX_BYTES);
    assert!(large_direct_args.len() > ARTIFACT_DB_MAX_BYTES);
    assert!(large_direct_result.len() > ARTIFACT_DB_MAX_BYTES);

    let fx = setup_harness(ScriptMode::Oversized {
        reasoning: large_reasoning.clone(),
        output: large_output.clone(),
        submit_text: large_submit_text.clone(),
    })
    .await?;

    let agent = make_agent_config(
        "agt_big",
        "Big Worker",
        "Writer",
        "claude-sonnet-4-6",
        None,
        ("Short system.", "Write big output."),
        json!({ "kind": "any" }),
    )?;
    let system_text = "Short system.".to_owned();
    let expected_joined_prompt = format!("{system_text}\n\n{large_prompt_part}");
    let prompt = ComposedPromptBundle {
        system_parts: vec![ComposedPromptPart {
            origin: PromptPartOrigin::AgentSystem,
            source: Some("Big Worker".to_owned()),
            content: system_text.clone(),
        }],
        main_parts: vec![ComposedPromptPart {
            origin: PromptPartOrigin::HandoffBrief,
            source: Some("Spec".to_owned()),
            content: large_prompt_part.clone(),
        }],
        warnings: Vec::new(),
    };

    let mut plan = fx.make_plan("inv_big_1", "run_big_1", "writer", 1, agent, prompt);
    plan.grants = ToolGrantSet {
        tools: vec![AgentToolName::SubmitOutput],
        ..ToolGrantSet::default()
    };

    let result = fx
        .runner
        .run(
            &fx.store,
            InvocationRequest {
                plan,
                owned_paths: None,
                check_command: None,
                publish_node_events: true,
                cancel: CancellationToken::new(),
                coordinator: None,
            },
        )
        .await;
    assert_eq!(result.error_class, None, "{:?}", result.error_message);

    // Also record a tool call with >64 KB args AND >64 KB result directly.
    let tool_ctx = ToolContext {
        invocation_id: "inv_big_1".to_owned(),
        run_id: RunId::new("run_big_1"),
        node_id: NodeId::new("writer"),
        kind: InvocationKind::Work,
        session_id: None,
        turn_id: None,
        card_id: None,
        workspace_root: fx.ws.clone(),
        working_dir: fx.ws.clone(),
        asset_worker: None,
        grants: ToolGrantSet::default(),
        output_contract: OutputContract::Any,
    };
    fx.store
        .db()
        .insert_tool_call(
            &fx.store.paths().assets,
            &tool_ctx,
            flow_daemon::ToolCallLogEntry {
                tool: AgentToolName::ReportKpi,
                args_json: &large_direct_args,
                result_text: &large_direct_result,
                is_error: false,
                started_at_utc_ms: 2000,
                duration_ms: 15,
            },
        )
        .await?;

    let (st, detail): (StatusCode, InvocationDetailResponse) = req_json(
        &fx.router,
        fx.addr,
        Method::GET,
        "/api/invocations/inv_big_1",
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::OK);

    // Prompt parts: small system part inline; oversized main part truncated + CAS ref.
    assert_eq!(detail.prompt_parts.len(), 2);
    assert_eq!(detail.prompt_parts[0].section, PromptSection::System);
    assert!(!detail.prompt_parts[0].truncated);
    assert_eq!(detail.prompt_parts[0].blob_hash, None);

    let big_part = &detail.prompt_parts[1];
    assert_eq!(big_part.section, PromptSection::Main);
    assert!(big_part.truncated);
    assert!(big_part.content.len() <= ARTIFACT_DB_MAX_BYTES);
    assert_eq!(
        big_part.size_bytes,
        Some(u64::try_from(large_prompt_part.len())?)
    );
    let part_hash = big_part
        .blob_hash
        .as_ref()
        .ok_or("missing part blob_hash")?;
    let (st, part_bytes) = req_raw(
        &fx.router,
        fx.addr,
        Method::GET,
        &format!("/api/assets/{part_hash}"),
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(part_bytes, large_prompt_part.as_bytes());

    // Joined prompt blob, reasoning blob, output blob, and log blob.
    let prompt_blob = detail.prompt_blob.as_ref().ok_or("missing prompt_blob")?;
    assert!(prompt_blob.truncated);
    assert_eq!(
        prompt_blob.size_bytes,
        u64::try_from(expected_joined_prompt.len())?
    );
    assert_eq!(
        prompt_blob.download_url,
        format!("/api/assets/{}", prompt_blob.blake3_hash)
    );
    let (st, bytes) = req_raw(
        &fx.router,
        fx.addr,
        Method::GET,
        &prompt_blob.download_url,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(bytes, expected_joined_prompt.as_bytes());

    let reasoning_preview = detail
        .reasoning_text
        .as_deref()
        .ok_or("missing reasoning")?;
    assert!(reasoning_preview.len() <= ARTIFACT_DB_MAX_BYTES);
    let reasoning_blob = detail
        .reasoning_blob
        .as_ref()
        .ok_or("missing reasoning_blob")?;
    assert!(reasoning_blob.truncated);
    assert_eq!(
        reasoning_blob.size_bytes,
        u64::try_from(large_reasoning.len())?
    );
    let (st, bytes) = req_raw(
        &fx.router,
        fx.addr,
        Method::GET,
        &reasoning_blob.download_url,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(bytes, large_reasoning.as_bytes());

    let output_preview = detail.output_text.as_deref().ok_or("missing output_text")?;
    assert!(output_preview.len() <= ARTIFACT_DB_MAX_BYTES);
    let output_blob = detail.output_blob.as_ref().ok_or("missing output_blob")?;
    assert!(output_blob.truncated);
    assert_eq!(output_blob.size_bytes, u64::try_from(large_output.len())?);
    let (st, bytes) = req_raw(
        &fx.router,
        fx.addr,
        Method::GET,
        &output_blob.download_url,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(bytes, large_output.as_bytes());

    let log_blob = detail.log_blob.as_ref().ok_or("missing log_blob")?;
    assert!(log_blob.truncated);
    assert!(log_blob.size_bytes > u64::try_from(ARTIFACT_DB_MAX_BYTES)?);
    let (st, log_bytes) = req_raw(
        &fx.router,
        fx.addr,
        Method::GET,
        &log_blob.download_url,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(log_bytes.len(), usize::try_from(log_blob.size_bytes)?);

    // Tool calls: both `submit_output` (>64 KB args) and `report_kpi` (>64 KB args + result).
    assert_eq!(detail.tool_calls.len(), 2);
    let submit_call = &detail.tool_calls[0];
    assert_eq!(submit_call.tool, AgentToolName::SubmitOutput);
    assert!(submit_call.args_json.len() <= ARTIFACT_DB_MAX_BYTES);
    let submit_args_blob = submit_call
        .args_blob
        .as_ref()
        .ok_or("missing submit args_blob")?;
    assert!(submit_args_blob.truncated);
    assert_eq!(
        submit_args_blob.size_bytes,
        u64::try_from(expected_submit_args.len())?
    );
    let (st, bytes) = req_raw(
        &fx.router,
        fx.addr,
        Method::GET,
        &submit_args_blob.download_url,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(bytes, expected_submit_args.as_bytes());

    let direct_call = &detail.tool_calls[1];
    assert_eq!(direct_call.tool, AgentToolName::ReportKpi);
    assert!(direct_call.args_json.len() <= ARTIFACT_DB_MAX_BYTES);
    assert!(direct_call.result_preview.len() <= ARTIFACT_DB_MAX_BYTES);
    let direct_args_blob = direct_call
        .args_blob
        .as_ref()
        .ok_or("missing direct args_blob")?;
    let direct_res_blob = direct_call
        .result_blob
        .as_ref()
        .ok_or("missing direct result_blob")?;
    assert!(direct_args_blob.truncated && direct_res_blob.truncated);
    assert_eq!(
        direct_args_blob.size_bytes,
        u64::try_from(large_direct_args.len())?
    );
    assert_eq!(
        direct_res_blob.size_bytes,
        u64::try_from(large_direct_result.len())?
    );
    let (st, bytes) = req_raw(
        &fx.router,
        fx.addr,
        Method::GET,
        &direct_args_blob.download_url,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(bytes, large_direct_args.as_bytes());
    let (st, bytes) = req_raw(
        &fx.router,
        fx.addr,
        Method::GET,
        &direct_res_blob.download_url,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(bytes, large_direct_result.as_bytes());
    Ok(())
}

#[tokio::test]
async fn session_invocation_resolves_agent_names_card_short_id_consult_links_validation_and_artifacts()
-> TestResult {
    let fx = setup_harness(ScriptMode::SessionWithConsult).await?;

    // Create a session with one turn and card C-1.
    let (st, session): (StatusCode, Session) = req_json(
        &fx.router,
        fx.addr,
        Method::POST,
        "/api/sessions",
        Some(json!({
            "project_id": fx.project_id,
            "title": "Inspection Session",
            "brief": "Design REST API",
            "yolo_enabled": false,
            "turns": [{
                "round": 1,
                "title": "Design",
                "requires": "",
                "output_spec": {
                    "requirement": "Required",
                    "expected_kind": "Text",
                    "description": "Design doc"
                },
                "human_gate": false,
                "agent_names": ["Dev Specialist"]
            }]
        })),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);
    let turn_id: TurnId = session.turns.first().ok_or("missing turn")?.id.clone();

    let (st, with_card): (StatusCode, Session) = req_json(
        &fx.router,
        fx.addr,
        Method::POST,
        &format!("/api/sessions/{}/cards", session.id),
        Some(json!({
            "title": "REST contract",
            "brief": "Document the REST API",
            "column": "Backlog",
            "tags": ["api"],
            "depends_on_codes": []
        })),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED);
    let card = with_card.cards.first().ok_or("missing card")?;
    assert_eq!(card.code, "C-1");

    let dev_agent = make_agent_config(
        "agt_dev",
        "Dev Specialist",
        "Implements",
        "claude-sonnet-4-6",
        Some("high"),
        ("Dev system prompt", "Write design doc"),
        json!({ "kind": "text", "expected_files": [] }),
    )?;
    let arch_agent = make_agent_config(
        "agt_arch",
        "Architect Advisor",
        "Advises",
        "claude-sonnet-4-6",
        Some("medium"),
        ("Architect system prompt", "Answer questions"),
        json!({ "kind": "any" }),
    )?;

    let talk_line = ResolvedTalkLine {
        line_id: "tl_dev_arch".to_owned(),
        step_id: Some(StepId::from("design")),
        peer: NodeId::new("arch"),
        purpose: Some("API guidance".to_owned()),
        max_messages: 4,
    };
    let mut peers = BTreeMap::new();
    peers.insert(
        NodeId::new("arch"),
        PlannedNode {
            snapshot: arch_agent.clone(),
            prompt: ComposedPromptBundle {
                system_parts: vec![ComposedPromptPart {
                    origin: PromptPartOrigin::AgentSystem,
                    source: Some("Architect Advisor".to_owned()),
                    content: "Architect system prompt".to_owned(),
                }],
                main_parts: Vec::new(),
                warnings: Vec::new(),
            },
            consult_system_parts: None,
            grants: ToolGrantSet::default(),
            mcp_servers: Vec::new(),
            sub_agents: None,
            multi_agent: None,
            template: None,
            own_main_prompt: false,
            timeout_secs: None,
        },
    );
    let cancel = CancellationToken::new();
    let _scope = fx.tools.consultations.register(
        "inv_work_1",
        ConsultScope {
            chain: vec![NodeId::new("dev")],
            asker_agent_id: AgentId::new("agt_dev"),
            lines: vec![talk_line],
            max_consults: Some(4),
            peers,
            working_dir: fx.ws.clone(),
            read_only_dirs: None,
            runner: fx.runner.clone(),
            cancel: cancel.clone(),
        },
    );

    let mut plan = fx.make_plan(
        "inv_work_1",
        "run_ses_1",
        "dev",
        1,
        dev_agent,
        ComposedPromptBundle {
            system_parts: vec![ComposedPromptPart {
                origin: PromptPartOrigin::AgentSystem,
                source: Some("Dev Specialist".to_owned()),
                content: "Dev system prompt".to_owned(),
            }],
            main_parts: vec![ComposedPromptPart {
                origin: PromptPartOrigin::CardContext,
                source: Some("C-1".to_owned()),
                content: "Document the REST API".to_owned(),
            }],
            warnings: Vec::new(),
        },
    );
    plan.session_id = Some(SessionId::new(session.id.as_str()));
    plan.turn_id = Some(turn_id.clone());
    plan.card_id = Some(card.id.clone());
    plan.expected_output = Some(OutputKind::Text);
    plan.grants = ToolGrantSet {
        tools: vec![
            AgentToolName::AskAgent,
            AgentToolName::SaveArtifact,
            AgentToolName::SubmitOutput,
        ],
        ask_agents: vec![AgentId::new("arch")],
        writable_paths: vec!["notes".to_owned()],
    };

    let result = fx
        .runner
        .run(
            &fx.store,
            InvocationRequest {
                plan,
                owned_paths: None,
                check_command: None,
                publish_node_events: true,
                cancel,
                coordinator: None,
            },
        )
        .await;
    assert_eq!(result.error_class, None, "{:?}", result.error_message);

    // Fetch work invocation via GET /api/invocations/{id}.
    let (st, work): (StatusCode, InvocationDetailResponse) = req_json(
        &fx.router,
        fx.addr,
        Method::GET,
        "/api/invocations/inv_work_1",
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(work.kind, Some(InvocationKind::Work));
    assert_eq!(work.session_id, Some(session.id.clone()));
    assert_eq!(work.turn_id, Some(turn_id));
    assert_eq!(work.card_id, Some(card.id.clone()));
    assert_eq!(work.card_short_id.as_deref(), Some("C-1"));
    assert_eq!(work.harness_id, Some(HarnessId::new("ClaudeCode")));
    assert_eq!(work.model.as_deref(), Some("claude-sonnet-4-6"));
    assert_eq!(work.effort, Some(EffortId::new("high")));
    assert_eq!(
        work.session_agent_names
            .get(&AgentId::new("agt_dev"))
            .map(String::as_str),
        Some("Dev Specialist")
    );
    assert_eq!(
        work.session_agent_names
            .get(&AgentId::new("agt_arch"))
            .map(String::as_str),
        Some("Architect Advisor")
    );
    assert_eq!(
        work.reasoning_text.as_deref(),
        Some("Comparing REST vs RPC")
    );
    assert_eq!(work.output_text.as_deref(), Some("Work complete."));
    assert_eq!(work.output_validation.len(), 1);
    assert!(work.output_validation[0].passed);
    assert!(
        work.artifacts
            .iter()
            .any(|a| a.relative_path == "notes/design.md"),
        "expected saved artifact in {:?}",
        work.artifacts
    );

    // Verify ask_agent tool call carries consult_invocation_id.
    let ask_call = work
        .tool_calls
        .iter()
        .find(|c| c.tool == AgentToolName::AskAgent)
        .ok_or("missing ask_agent tool call")?;
    let consult_id = ask_call
        .consult_invocation_id
        .as_deref()
        .ok_or("missing consult_invocation_id on ask_agent call")?;
    assert_eq!(work.consultation_messages.len(), 2);
    assert_eq!(
        work.consultation_messages[0].kind,
        AgentMessageKind::Question
    );
    assert_eq!(work.consultation_messages[0].content, "Use REST or RPC?");
    assert_eq!(work.consultation_messages[1].kind, AgentMessageKind::Answer);
    assert_eq!(work.consultation_messages[1].content, "Use REST with JSON.");

    // Verify compatibility views reflect the exact persisted tool calls & consultation messages.
    let view_tool_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM invocation_tool_calls WHERE invocation_id = 'inv_work_1' AND consult_invocation_id = ?1",
    )
    .bind(consult_id)
    .fetch_one(fx.store.db().pool())
    .await?;
    assert_eq!(view_tool_count, 1);
    let view_msg_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM consultation_messages")
        .fetch_one(fx.store.db().pool())
        .await?;
    assert_eq!(view_msg_count, 2);

    // Verify the linked consult invocation is itself fetchable via GET /api/invocations/{consult_id}.
    let (st, consult): (StatusCode, InvocationDetailResponse) = req_json(
        &fx.router,
        fx.addr,
        Method::GET,
        &format!("/api/invocations/{consult_id}"),
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(consult.kind, Some(InvocationKind::Consult));
    assert_eq!(consult.parent_invocation_id.as_deref(), Some("inv_work_1"));
    assert!(consult.conversation_id.is_some());
    assert_eq!(consult.reasoning_text.as_deref(), Some("REST is simpler"));
    assert_eq!(consult.output_text.as_deref(), Some("Use REST with JSON."));
    assert_eq!(
        consult
            .agent_definition_snapshot
            .as_ref()
            .map(|s| s.name.as_str()),
        Some("Architect Advisor")
    );
    assert_eq!(consult.consultation_messages.len(), 2);
    assert!(
        consult
            .prompt_parts
            .iter()
            .any(|p| p.origin == PromptPartOrigin::PeerQuestion
                && p.source.as_deref() == Some("dev")
                && p.content.contains("Use REST or RPC?")),
        "expected PeerQuestion prompt part on consult invocation, got {:?}",
        consult.prompt_parts
    );

    // Verify GET /api/sessions/{id}/invocations lists both the work and consult invocations
    // with their session_id, turn_id, card_id, and kind populated.
    let (list_st, session_invs): (StatusCode, Vec<InvocationRecord>) = req_json(
        &fx.router,
        fx.addr,
        Method::GET,
        &format!("/api/sessions/{}/invocations", session.id),
        None,
    )
    .await?;
    assert_eq!(list_st, StatusCode::OK);
    assert_eq!(session_invs.len(), 2);
    assert!(session_invs.iter().any(|i| i.id == "inv_work_1"
        && i.kind == Some(InvocationKind::Work)
        && i.session_id.as_ref() == Some(&session.id)
        && i.turn_id.is_some()
        && i.card_id.is_some()));
    assert!(
        session_invs
            .iter()
            .any(|i| i.id == consult_id && i.kind == Some(InvocationKind::Consult))
    );

    // Verify GET /api/projects/{id}/invocations lists the project's non-demo invocations
    // newest-first, supports agent_id filtering and limit, and 404s unknown projects.
    let (proj_st, proj_invs): (StatusCode, Vec<InvocationRecord>) = req_json(
        &fx.router,
        fx.addr,
        Method::GET,
        &format!("/api/projects/{}/invocations", fx.project_id),
        None,
    )
    .await?;
    assert_eq!(proj_st, StatusCode::OK);
    assert_eq!(proj_invs.len(), 2);
    let (filt_st, dev_only): (StatusCode, Vec<InvocationRecord>) = req_json(
        &fx.router,
        fx.addr,
        Method::GET,
        &format!(
            "/api/projects/{}/invocations?agent_id=agt_dev",
            fx.project_id
        ),
        None,
    )
    .await?;
    assert_eq!(filt_st, StatusCode::OK);
    assert_eq!(dev_only.len(), 1);
    assert_eq!(dev_only[0].id, "inv_work_1");
    let (lim_st, one): (StatusCode, Vec<InvocationRecord>) = req_json(
        &fx.router,
        fx.addr,
        Method::GET,
        &format!("/api/projects/{}/invocations?limit=1", fx.project_id),
        None,
    )
    .await?;
    assert_eq!(lim_st, StatusCode::OK);
    assert_eq!(one.len(), 1);
    let (miss_st, _): (StatusCode, Vec<u8>) = req_raw(
        &fx.router,
        fx.addr,
        Method::GET,
        "/api/projects/prj_unknown/invocations",
        None,
    )
    .await?;
    assert_eq!(miss_st, StatusCode::NOT_FOUND);
    Ok(())
}
