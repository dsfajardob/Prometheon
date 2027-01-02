#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! SEEN-02: a fake CLI's runs store each prompt part's tokens by source (counted by the model's
//! registered tokenizer, else estimated), and the three read routes answer them with demo runs
//! left out of the summary and no key value in any stored row. BUGFIX-01: they are kept when the
//! invocation starts, so a live one answers them, and never 404.

mod support;

use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use async_trait::async_trait;
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    AgentConfigFile, AgentInvocation, CliHarnessBackend, ComposedPromptBundle, ComposedPromptPart,
    ConversationMode, HarnessAdapter, HarnessDescriptor, HarnessId, HarnessModelDef,
    HarnessRegistry, InvocationPromptPartsResponse, NodeId, PromptPartOrigin,
    PromptPartSourceCategory as C, PromptSourceBreakdownResponse, PromptTokenizer, QuotaStatus,
    RawLogChunk, RunId, SessionId, TokenCountMethod, TokenUsage, ToolEndpoint, ToolGrantSet,
    session_runtime::{InvocationKind, InvocationPlan},
    traits::{HarnessOutcome, HarnessRequest},
};
use flow_daemon::{
    AgentToolService, DaemonConfig, InvocationRequest, InvocationRunner, OriginPolicy,
    RunningDaemon, WorkspaceStore, build_router,
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::sync::{Notify, mpsc};
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const KEY: &str = "sk-ant-api03-a1b2c3d4e5f6a7b8c9d0e1f2";

/// Counts words: the tokenizer the `counted-model` names.
struct Words;
impl PromptTokenizer for Words {
    fn id(&self) -> &'static str {
        "words"
    }
    fn count_tokens(&self, text: &str) -> u64 {
        u64::try_from(text.split_whitespace().count()).unwrap_or(0)
    }
}

/// The daemon's registry, with `counted-model` naming the `words` tokenizer in its definition.
struct WithTokenizer(Arc<dyn HarnessRegistry>);
impl HarnessRegistry for WithTokenizer {
    fn get(&self, id: &HarnessId) -> Option<Arc<dyn CliHarnessBackend>> {
        self.0.get(id)
    }
    fn all(&self) -> Vec<Arc<dyn CliHarnessBackend>> {
        self.0.all()
    }
    fn descriptor(&self, id: &HarnessId) -> Option<HarnessDescriptor> {
        let mut d = self.0.descriptor(id)?;
        let model =
            json!({"id": "counted-model", "label": "Counted", "efforts": [], "tokenizer": "words"});
        d.models
            .push(serde_json::from_value::<HarnessModelDef>(model).ok()?);
        Some(d)
    }
    fn prompt_tokenizer(&self, tokenizer: &str) -> Option<Arc<dyn PromptTokenizer>> {
        (tokenizer == "words").then(|| Arc::new(Words) as Arc<dyn PromptTokenizer>)
    }
}

/// A fake CLI that ends at once with a small usage.
struct FakeCli;
#[async_trait]
impl HarnessAdapter for FakeCli {
    async fn execute(
        &self,
        _: HarnessRequest,
        _: mpsc::Sender<RawLogChunk>,
        _: CancellationToken,
    ) -> flow_contracts::ContractResult<HarnessOutcome> {
        Ok(HarnessOutcome {
            exit_code: 0,
            token_usage: TokenUsage {
                input_tokens: 40,
                output_tokens: 4,
            },
            quota_status: QuotaStatus::Healthy,
            stdout_json: None,
            stdout_text: String::new(),
            captured_files: Vec::new(),
        })
    }
}

/// A fake CLI that runs until the test lets it end, so its invocation is live meanwhile.
struct HeldCli(Arc<Notify>);
#[async_trait]
impl HarnessAdapter for HeldCli {
    async fn execute(
        &self,
        req: HarnessRequest,
        log_tx: mpsc::Sender<RawLogChunk>,
        cancel: CancellationToken,
    ) -> flow_contracts::ContractResult<HarnessOutcome> {
        self.0.notified().await;
        FakeCli.execute(req, log_tx, cancel).await
    }
}

async fn send(
    router: &Router,
    daemon: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Option<Value>,
) -> TestResult<(StatusCode, Vec<u8>)> {
    let addr = daemon.addr().to_string();
    let builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, &addr)
        .header(header::ORIGIN, format!("http://{addr}"));
    let req = match body {
        Some(v) => builder
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(serde_json::to_vec(&v)?))?,
        None => builder.body(Body::empty())?,
    };
    let resp = router.clone().oneshot(req).await?;
    let status = resp.status();
    Ok((status, to_bytes(resp.into_body(), 8 << 20).await?.to_vec()))
}

async fn read<T: DeserializeOwned>(
    router: &Router,
    daemon: &RunningDaemon,
    uri: &str,
) -> TestResult<T> {
    let (status, raw) = send(router, daemon, Method::GET, uri, None).await?;
    assert_eq!(
        status,
        StatusCode::OK,
        "{uri}: {}",
        String::from_utf8_lossy(&raw)
    );
    Ok(serde_json::from_slice(&raw)?)
}

fn part(origin: PromptPartOrigin, source: Option<&str>, content: &str) -> ComposedPromptPart {
    ComposedPromptPart {
        origin,
        source: source.map(str::to_owned),
        content: content.to_owned(),
    }
}

fn plan(
    ws: &Path,
    (id, node, model): (&str, &str, &str),
    session: Option<&SessionId>,
) -> TestResult<InvocationPlan> {
    let agent: AgentConfigFile = serde_json::from_value(json!({
        "schema_version": 1, "agent_id": "agt_dev", "name": "Dev", "role": "Developer", "category": "Dev",
        "harness_class": "ClaudeCodeHarness", "provider": "ClaudeCode", "model": model, "effort": null,
        "system_prompt": "Build it.", "main_prompt": "Do the task", "output_contract": {"kind": "any"},
        "tools": { "read": true, "edit": true, "shell": false, "web": false, "library_item_ids": [] },
        "fallback_models": [], "fallback_when_judging": false, "capabilities": ["code"],
        "budgets": { "timeout_secs": 60, "max_turns": null, "max_consults": 4 }
    }))?;
    let prompt = ComposedPromptBundle {
        system_parts: vec![
            part(
                PromptPartOrigin::AgentSystem,
                Some("Dev"),
                "You build small careful changes",
            ),
            part(
                PromptPartOrigin::SkillsAndRules,
                Some("Tests first"),
                "Write the test first",
            ),
        ],
        main_parts: vec![
            part(
                PromptPartOrigin::PinnedContext,
                Some(&format!("notes {KEY}.md")),
                &format!("## Project context file\nthe key is {KEY}"),
            ),
            part(
                PromptPartOrigin::PluginContext,
                Some("brain/recall"),
                "Earlier the team chose SQLite",
            ),
            part(
                PromptPartOrigin::MainTemplate,
                None,
                "Do the task now please",
            ),
        ],
        warnings: Vec::new(),
    };
    Ok(InvocationPlan {
        invocation_id: id.to_owned(),
        kind: InvocationKind::Work,
        run_id: RunId::new("run_seen"),
        node_id: NodeId::new(node),
        agent_id: agent.agent_id.clone(),
        iteration: 1,
        session_id: session.cloned(),
        turn_id: None,
        card_id: None,
        parent_invocation_id: None,
        conversation_id: None,
        budgets: agent.budgets.clone(),
        invocation: AgentInvocation {
            read_only_dirs: None,
            model: Some(model.to_owned()),
            effort: None,
            system_prompt: agent.system_prompt.clone(),
            prompt: "Do the task now please".to_owned(),
            conversation: ConversationMode::Fresh,
            permissions: agent.tools.clone(),
            working_dir: ws.to_path_buf(),
            extra_dirs: Vec::new(),
            mcp_servers: Vec::new(),
            scratch_dir: ws.join(".scratch"),
            resume_session_id: None,
            fork_session: None,
            stdin_prompt: None,
            workspace_root: Some(ws.to_path_buf()),
            sub_agents: None,
        },
        agent_snapshot: agent,
        prompt,
        grants: ToolGrantSet::default(),
        expected_output: None,
        start_ref: None,
    })
}

async fn run(
    runner: &InvocationRunner,
    store: &WorkspaceStore,
    plan: InvocationPlan,
) -> TestResult {
    let req = InvocationRequest {
        plan,
        owned_paths: None,
        check_command: None,
        publish_node_events: true,
        cancel: CancellationToken::new(),
        coordinator: None,
    };
    let res = runner.run(store, req).await;
    assert_eq!(res.error_class, None, "{:?}", res.error_message);
    Ok(())
}

/// A daemon with the `words` tokenizer, a project on `ws` with one session, and its store.
struct Seen {
    _tmp: TempDir,
    daemon: RunningDaemon,
    router: Router,
    registry: Arc<dyn HarnessRegistry>,
    ws: PathBuf,
    project: Value,
    sid: SessionId,
    store: Arc<WorkspaceStore>,
}

impl Seen {
    async fn start() -> TestResult<Self> {
        let tmp = TempDir::new()?;
        let root = std::fs::canonicalize(tmp.path())?;
        let ws = root.join("ws");
        std::fs::create_dir_all(ws.join(".scratch"))?;
        let cfg = support::accepted(DaemonConfig {
            data_dir: root.join("data"),
            port: 0,
            git_config_global: support::test_git_config(),
            ..DaemonConfig::default()
        });
        let daemon = support::start_daemon_without_clis(cfg).await?;
        let mut state = daemon.state().clone();
        let registry: Arc<dyn HarnessRegistry> =
            Arc::new(WithTokenizer(Arc::clone(&state.harness_registry)));
        state.harness_registry = Arc::clone(&registry);
        let router = build_router(state.clone(), None, OriginPolicy::new(daemon.addr(), &[]));
        let (status, raw) = send(
            &router,
            &daemon,
            Method::POST,
            "/api/projects",
            Some(json!({"name": "Seen", "description": "", "root_path": ws})),
        )
        .await?;
        assert_eq!(
            status,
            StatusCode::CREATED,
            "{}",
            String::from_utf8_lossy(&raw)
        );
        let project: Value = serde_json::from_slice(&raw)?;
        let body = json!({"project_id": project["id"], "title": "Seen", "brief": "", "yolo_enabled": false, "turns": []});
        let (status, raw) =
            send(&router, &daemon, Method::POST, "/api/sessions", Some(body)).await?;
        assert!(status.is_success(), "{}", String::from_utf8_lossy(&raw));
        let session: Value = serde_json::from_slice(&raw)?;
        let sid = SessionId::new(session["id"].as_str().ok_or("no session id")?);
        let store = state.workspaces.open(&ws).await?;
        Ok(Self {
            _tmp: tmp,
            daemon,
            router,
            registry,
            ws,
            project,
            sid,
            store,
        })
    }

    /// The runner of this daemon's registry, its processes from `adapter`.
    fn runner(&self, adapter: Arc<dyn HarnessAdapter>) -> InvocationRunner {
        InvocationRunner {
            environment: Default::default(),
            harnesses: Arc::clone(&self.registry),
            adapter,
            tools: AgentToolService::default(),
            endpoint: ToolEndpoint {
                base_url: "http://127.0.0.1:9".to_owned(),
            },
            helper: PathBuf::from("/nonexistent/prometheon-tool"),
            data_dir: None,
            holds: None,
            detection: Some(support::nowhere_detection(&["ClaudeCode"])),
        }
    }
}

#[tokio::test]
async fn runs_store_their_prompt_parts_by_source_and_the_routes_sum_them_without_demo_runs()
-> TestResult {
    let seen = Seen::start().await?;
    let runner = seen.runner(Arc::new(FakeCli));
    let Seen {
        daemon,
        router,
        ws,
        project,
        sid,
        store,
        ..
    } = seen;
    run(
        &runner,
        &store,
        plan(&ws, ("inv_counted", "dev", "counted-model"), Some(&sid))?,
    )
    .await?;
    run(
        &runner,
        &store,
        plan(&ws, ("inv_estimated", "review", "plain-model"), None)?,
    )
    .await?;
    run(
        &runner,
        &store,
        plan(&ws, ("inv_demo", "dev", "plain-model"), None)?,
    )
    .await?;
    sqlx::query("UPDATE invocations SET is_demo = 1 WHERE id = 'inv_demo'")
        .execute(store.db().pool())
        .await?;

    // One invocation: every source apart, counted by the model's tokenizer, the plugin named.
    let counted: InvocationPromptPartsResponse = read(
        &router,
        &daemon,
        "/api/invocations/inv_counted/prompt-parts",
    )
    .await?;
    assert!(counted.recorded);
    assert_eq!(counted.tokenizer.as_deref(), Some("words"));
    let got: Vec<_> = counted
        .parts
        .iter()
        .map(|p| (p.category, p.item.clone(), p.tokens, p.method))
        .collect();
    let words = |n| (n, TokenCountMethod::Counted);
    assert_eq!(
        got.iter().map(|g| (g.2, g.3)).collect::<Vec<_>>(),
        [words(5), words(4), words(8), words(5), words(5)]
    );
    assert_eq!(
        got.iter().map(|g| g.0).collect::<Vec<_>>(),
        [
            C::Agent,
            C::LibrarySkill,
            C::PinnedFile,
            C::PluginContext,
            C::Flow
        ]
    );
    assert_eq!(got[3].1.as_deref(), Some("brain"));
    assert_eq!(counted.total_tokens, 27);
    assert_eq!(
        counted.shares.first().map(|s| s.category),
        Some(C::PinnedFile)
    );

    // A run's parts narrowed to a node: the model without a tokenizer is estimated.
    let review: Vec<InvocationPromptPartsResponse> = read(
        &router,
        &daemon,
        "/api/runs/run_seen/prompt-parts?node_id=review",
    )
    .await?;
    assert_eq!(
        review
            .iter()
            .map(|r| r.invocation_id.as_str())
            .collect::<Vec<_>>(),
        ["inv_estimated"]
    );
    assert!(
        review[0]
            .parts
            .iter()
            .all(|p| p.method == TokenCountMethod::Estimated)
            && review[0].tokenizer.is_none()
    );
    let all: Vec<InvocationPromptPartsResponse> =
        read(&router, &daemon, "/api/runs/run_seen/prompt-parts").await?;
    assert_eq!(all.len(), 3);

    // The summary leaves the demo run out; narrowed to the session, only its run.
    let summary: PromptSourceBreakdownResponse =
        read(&router, &daemon, "/api/prompt-parts/summary?days=30").await?;
    assert_eq!(summary.invocations, 2);
    assert_eq!(
        summary.total_tokens,
        counted.total_tokens + review[0].total_tokens
    );
    let pct: f64 = summary.shares.iter().map(|s| s.percent).sum();
    assert!((pct - 100.0).abs() < 1e-9, "{pct}");
    let uri = format!(
        "/api/prompt-parts/summary?session_id={}&project_id={}",
        sid.as_str(),
        project["id"].as_str().unwrap_or_default()
    );
    let one: PromptSourceBreakdownResponse = read(&router, &daemon, &uri).await?;
    assert_eq!(
        (one.invocations, one.total_tokens, one.session_id),
        (1, 27, Some(sid.clone()))
    );
    let other: PromptSourceBreakdownResponse = read(
        &router,
        &daemon,
        "/api/prompt-parts/summary?project_id=prj_other",
    )
    .await?;
    assert_eq!(other.invocations, 0);

    // A key-shaped model is masked on its rows as it is on the usage row (SEEN review 3).
    run(&runner, &store, plan(&ws, ("inv_keyed", "dev", KEY), None)?).await?;
    let model: Option<String> = sqlx::query_scalar(
        "SELECT model FROM prompt_parts WHERE invocation_id = 'inv_keyed' LIMIT 1",
    )
    .fetch_one(store.db().pool())
    .await?;
    assert!(
        model.as_deref().is_some_and(|m| !m.contains(KEY)),
        "{model:?}"
    );

    // The session's project is on its rows; no stored value holds the key.
    let project_of: Option<String> = sqlx::query_scalar(
        "SELECT project_id FROM prompt_parts WHERE invocation_id = 'inv_counted' LIMIT 1",
    )
    .fetch_one(store.db().pool())
    .await?;
    assert_eq!(project_of.as_deref(), project["id"].as_str());
    let rows: Vec<String> = sqlx::query_scalar(
        "SELECT invocation_id || run_id || node_id || COALESCE(session_id, '') || COALESCE(project_id, '') || agent_id
            || COALESCE(model, '') || section || source || origin || COALESCE(origin_item, '') || count_method
            || COALESCE(tokenizer_id, '') FROM prompt_parts",
    )
    .fetch_all(store.db().pool())
    .await?;
    assert_eq!(rows.len(), 20);
    assert!(rows.iter().all(|r| !r.contains(KEY)), "{rows:?}");

    // A run from before the counts reads not recorded; an unknown one is 404.
    sqlx::query("DELETE FROM prompt_parts WHERE invocation_id = 'inv_demo'")
        .execute(store.db().pool())
        .await?;
    let old: InvocationPromptPartsResponse =
        read(&router, &daemon, "/api/invocations/inv_demo/prompt-parts").await?;
    assert!(!old.recorded && old.parts.is_empty());
    let (status, _) = send(
        &router,
        &daemon,
        Method::GET,
        "/api/invocations/inv_nowhere/prompt-parts",
        None,
    )
    .await?;
    assert_eq!(status, StatusCode::NOT_FOUND);
    daemon.shutdown().await;
    Ok(())
}

/// BUGFIX-01: the parts are kept when the invocation starts, so a live one answers them (the
/// agent inspector reads them while it runs); a live one whose parts were not kept answers
/// `recorded: false`, never 404. Its end counts them again.
#[tokio::test]
async fn a_live_invocation_answers_its_prompt_parts_and_never_404() -> TestResult {
    let seen = Seen::start().await?;
    let release = Arc::new(Notify::new());
    let runner = seen.runner(Arc::new(HeldCli(Arc::clone(&release))));
    let req = InvocationRequest {
        plan: plan(
            &seen.ws,
            ("inv_live", "dev", "counted-model"),
            Some(&seen.sid),
        )?,
        owned_paths: None,
        check_command: None,
        publish_node_events: true,
        cancel: CancellationToken::new(),
        coordinator: None,
    };
    let store = Arc::clone(&seen.store);
    let running = tokio::spawn(async move { runner.run(&store, req).await });
    let events = seen.store.db().event_store();
    let mut live = false;
    for _ in 0..500 {
        let now = events.running_invocations(&seen.sid);
        if now.iter().any(|i| i.invocation_id == "inv_live") {
            live = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(live, "the invocation never started");

    let uri = "/api/invocations/inv_live/prompt-parts";
    let parts: InvocationPromptPartsResponse = read(&seen.router, &seen.daemon, uri).await?;
    assert!(parts.recorded);
    assert_eq!(parts.tokenizer.as_deref(), Some("words"));
    assert_eq!((parts.parts.len(), parts.total_tokens), (5, 27));

    // Live, its parts not kept (a failed write): pending, not unknown.
    sqlx::query("DELETE FROM prompt_parts WHERE invocation_id = 'inv_live'")
        .execute(seen.store.db().pool())
        .await?;
    let pending: InvocationPromptPartsResponse = read(&seen.router, &seen.daemon, uri).await?;
    assert!(!pending.recorded && pending.parts.is_empty());

    release.notify_one();
    let res = running.await?;
    assert_eq!(res.error_class, None, "{:?}", res.error_message);
    let done: InvocationPromptPartsResponse = read(&seen.router, &seen.daemon, uri).await?;
    assert!(done.recorded);
    assert_eq!(done.parts, parts.parts);
    seen.daemon.shutdown().await;
    Ok(())
}
