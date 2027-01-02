#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! Cut runs in the invocation runner over scripted fake adapters and temporary Git repos: never
//! a real CLI. A quota cut moves work to a fallback keeping a patch, resets only managed folders,
//! lets a judge wait, resumes or restarts a held run, retries a consult once, and starts nothing
//! on a held CLI (a flow node gets the quota break), and skips a fallback whose CLI is missing.
//! A run that moved to another CLI is priced attempt by attempt and forgets the first CLI's
//! word on billing.

mod support;

use std::{
    collections::{BTreeMap, VecDeque},
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex},
};

use async_trait::async_trait;
use flow_contracts::{
    harness::AdapterErrorClass as Class,
    session_runtime::{InvocationKind, InvocationPlan, InvocationResult},
    traits::{HarnessOutcome, HarnessRequest},
    *,
};
use flow_daemon::{
    AgentToolService, HarnessDetectionCache, InvocationRequest, InvocationRunner, WorkspaceStore,
    WorkspaceStores,
    agent_executor::{InvocationBridge, PlannedNode},
};
use serde_json::json;
use tempfile::TempDir;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

struct Fake(&'static str, bool);

impl CliHarnessBackend for Fake {
    fn harness_id(&self) -> HarnessId {
        HarnessId::new(self.0)
    }
    fn class_name(&self) -> &'static str {
        "FakeHarness"
    }
    fn display_name(&self) -> &'static str {
        "Fake"
    }
    fn binary_name(&self) -> &'static str {
        "fake"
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
    fn harness_capabilities(&self) -> HarnessCapabilities {
        HarnessCapabilities {
            session_resume: self.1,
            ..HarnessCapabilities::default()
        }
    }
    /// `spend <input tokens> [billed] [cost=<dollars>]`: what a scripted step printed.
    fn parse_stream_line(&self, line: &str, _: StreamSource) -> Vec<HarnessStreamEvent> {
        let mut words = line.split_whitespace();
        let (Some("spend"), Some(input)) = (words.next(), words.next()) else {
            return Vec::new();
        };
        let rest: Vec<&str> = words.collect();
        let billed = rest.contains(&"billed");
        let cost_usd = (rest.iter()).find_map(|w| w.strip_prefix("cost=")?.parse().ok());
        let started = HarnessStreamEvent::SessionStarted {
            session_id: "cli_session".into(),
            model: None,
            billing: billed.then_some(BillingClass::Billed),
        };
        let usage = HarnessStreamEvent::Usage {
            usage: TokenUsage {
                input_tokens: input.parse().unwrap_or(0),
                output_tokens: 0,
            },
            scope: UsageScope::Delta,
            model: None,
            cache_write_tokens: None,
            cached_input_tokens: None,
            reasoning_tokens: None,
            cost_usd,
            not_reported: None,
        };
        vec![started, usage]
    }
    fn build_invocation(&self, inv: &AgentInvocation) -> HarnessCommandLine {
        let resume = inv.resume_session_id.clone().unwrap_or_default();
        HarnessCommandLine {
            program: "fake".into(),
            args: vec![inv.prompt.clone(), resume],
            ..HarnessCommandLine::default()
        }
    }
}

/// Knows `fake`, `alt` and `alt2` (and two shipped ids, for their prices); `fake` resumes CLI
/// sessions when `.0`.
struct Registry(bool);

impl HarnessRegistry for Registry {
    fn get(&self, id: &HarnessId) -> Option<Arc<dyn CliHarnessBackend>> {
        let id = ["fake", "alt", "alt2", "ClaudeCode", "Codex", "OpenCode"]
            .into_iter()
            .find(|h| *h == id.as_str())?;
        Some(Arc::new(Fake(id, self.0 && id == "fake")))
    }
    fn all(&self) -> Vec<Arc<dyn CliHarnessBackend>> {
        Vec::new()
    }
    fn descriptor(&self, _: &HarnessId) -> Option<HarnessDescriptor> {
        None
    }
}

#[derive(Clone, Copy)]
enum Step {
    /// Commits a file, leaves an edit and a new file, then hits its quota.
    ChangeThenQuota,
    Quota,
    Ok,
    /// Prints `spend` (see [`Fake::parse_stream_line`]), then hits its quota when `.1`.
    Spend(&'static str, bool),
}

#[derive(Default)]
struct Scripted {
    steps: Mutex<VecDeque<Step>>,
    /// Per run: the harness and the command line's arguments.
    seen: Mutex<Vec<(String, Vec<String>)>>,
}

fn git(dir: &Path, args: &[&str]) -> TestResult<String> {
    let out = Command::new("git").arg("-C").arg(dir).args(args).output()?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).into_owned().into());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

#[async_trait]
impl HarnessAdapter for Scripted {
    async fn execute(
        &self,
        req: HarnessRequest,
        logs: mpsc::Sender<RawLogChunk>,
        _: CancellationToken,
    ) -> ContractResult<HarnessOutcome> {
        let step = self.steps.lock().map_or(None, |mut s| s.pop_front());
        let harness = req.harness_id.map_or_default(|h| h.as_str().to_owned());
        if let Ok(mut seen) = self.seen.lock() {
            seen.push((harness.clone(), req.command_line.args.clone()));
        }
        if let Some(Step::Spend(line, _)) = step {
            let chunk = RawLogChunk {
                node_id: req.node_id.clone(),
                stream: LogStream::Stdout,
                bytes: format!("{line}\n").into_bytes(),
                timestamp_unix_ms: 0,
            };
            let _ = logs.send(chunk).await;
        }
        let quota = !matches!(step, Some(Step::Ok | Step::Spend(_, false)));
        if matches!(step, Some(Step::ChangeThenQuota)) {
            let dir = &req.workdir;
            let edit = || -> TestResult {
                std::fs::write(dir.join("committed.txt"), "kept\n")?;
                git(dir, &["add", "committed.txt"])?;
                git(dir, &["commit", "-qm", "agent work"])?;
                std::fs::write(dir.join("README.md"), "edited\n")?;
                std::fs::write(dir.join("dirty.txt"), "new\n")?;
                Ok(())
            };
            edit().map_err(|e| ContractError::Other(e.to_string()))?;
        }
        Ok(HarnessOutcome {
            exit_code: i32::from(quota),
            token_usage: TokenUsage::default(),
            quota_status: if quota {
                QuotaStatus::Exhausted {
                    provider: harness,
                    reset_unix_ms: None,
                }
            } else {
                QuotaStatus::Healthy
            },
            stdout_json: None,
            stdout_text: String::new(),
            captured_files: Vec::new(),
        })
    }
}

struct Fx {
    _ws: TempDir,
    ws: PathBuf,
    managed: PathBuf,
    start: String,
    store: Arc<WorkspaceStore>,
    adapter: Arc<Scripted>,
    runner: InvocationRunner,
}

async fn fixture(steps: &[Step], resume: bool) -> TestResult<Fx> {
    let tmp = TempDir::new()?;
    let ws = tmp.path().to_path_buf();
    git(&ws, &["init", "-q"])?;
    git(&ws, &["config", "user.email", "t@example.invalid"])?;
    git(&ws, &["config", "user.name", "T"])?;
    std::fs::write(ws.join("README.md"), "start\n")?;
    git(&ws, &["add", "."])?;
    git(&ws, &["commit", "-qm", "start"])?;
    let store = WorkspaceStores::new().open(&ws).await?;
    let managed = (store
        .paths()
        .run_worktree(&RunId::new("run_1"), &NodeId::new("node_1")))
    .ok_or("no worktree path")?;
    let managed_str = managed.to_string_lossy().into_owned();
    git(
        &ws,
        &["worktree", "add", "-q", "--detach", &managed_str, "HEAD"],
    )?;
    let adapter = Arc::new(Scripted {
        steps: Mutex::new(steps.iter().copied().collect()),
        ..Scripted::default()
    });
    let runner = InvocationRunner {
        environment: Default::default(),
        harnesses: Arc::new(Registry(resume)),
        adapter: Arc::clone(&adapter) as Arc<dyn HarnessAdapter>,
        tools: AgentToolService::default(),
        endpoint: ToolEndpoint {
            base_url: "http://127.0.0.1:9".into(),
        },
        helper: PathBuf::from("/nonexistent/prometheon-tool"),
        data_dir: None,
        holds: None,
        detection: Some(support::nowhere_detection(&["fake", "alt", "alt2"])),
    };
    Ok(Fx {
        start: git(&ws, &["rev-parse", "HEAD"])?,
        _ws: tmp,
        ws,
        managed,
        store,
        adapter,
        runner,
    })
}

fn plan(fx: &Fx, kind: InvocationKind, dir: &Path, judge: bool) -> TestResult<InvocationPlan> {
    let agent: AgentConfigFile = serde_json::from_value(json!({
        "schema_version": 1, "agent_id": "agt_test", "name": "Test", "role": "Tester",
        "category": "Cli", "harness_class": "FakeHarness", "provider": "fake", "model": "m1",
        "system_prompt": "", "main_prompt": "", "output_contract": { "kind": "any" },
        "tools": { "read": true, "edit": true, "shell": false, "web": false, "library_item_ids": [] },
        "fallback_models": [], "fallback_when_judging": false, "capabilities": [],
        "fallbacks": [{ "harness_id": "alt", "model": "a1" }, { "harness_id": "alt2", "model": "a2" }],
        "budgets": { "timeout_secs": 60 },
    }))?;
    Ok(InvocationPlan {
        invocation_id: format!("inv_{}", uuid::Uuid::new_v4().simple()),
        kind,
        run_id: RunId::new("run_1"),
        node_id: NodeId::new("node_1"),
        agent_id: agent.agent_id.clone(),
        iteration: 1,
        session_id: Some(SessionId("ses_1".into())),
        turn_id: Some(TurnId("turn_1".into())),
        card_id: None,
        parent_invocation_id: None,
        conversation_id: None,
        budgets: agent.budgets.clone(),
        invocation: AgentInvocation {
            read_only_dirs: None,
            model: None,
            effort: None,
            system_prompt: String::new(),
            prompt: "Work".into(),
            conversation: ConversationMode::Fresh,
            permissions: agent.tools.clone(),
            working_dir: dir.to_path_buf(),
            extra_dirs: Vec::new(),
            mcp_servers: Vec::new(),
            scratch_dir: fx.ws.join(".prometheon"),
            resume_session_id: None,
            fork_session: None,
            stdin_prompt: None,
            workspace_root: None,
            sub_agents: None,
        },
        agent_snapshot: agent,
        prompt: ComposedPromptBundle::default(),
        grants: ToolGrantSet::default(),
        expected_output: judge.then_some(OutputKind::Verdict),
        start_ref: (kind == InvocationKind::Work).then(|| fx.start.clone()),
    })
}

async fn run(fx: &Fx, plan: InvocationPlan, publish: bool) -> InvocationResult {
    let req = InvocationRequest {
        plan,
        owned_paths: None,
        check_command: None,
        publish_node_events: publish,
        cancel: CancellationToken::new(),
        coordinator: None,
    };
    fx.runner.run(&fx.store, req).await
}

fn seen(fx: &Fx) -> Vec<(String, Vec<String>)> {
    fx.adapter.seen.lock().map_or_default(|s| s.clone())
}

fn harnesses(fx: &Fx) -> Vec<String> {
    seen(fx).into_iter().map(|(h, _)| h).collect()
}

#[tokio::test]
async fn cut_run_keeps_its_patch_and_resets_only_managed_folders() -> TestResult {
    for managed in [true, false] {
        let fx = fixture(&[Step::ChangeThenQuota, Step::Ok], false).await?;
        let dir = if managed {
            fx.managed.clone()
        } else {
            fx.ws.clone()
        };
        let result = run(&fx, plan(&fx, InvocationKind::Work, &dir, false)?, true).await;
        assert_eq!(result.error_class, None, "{:?}", result.error_message);
        assert_eq!(harnesses(&fx), ["fake", "alt"]);
        assert_eq!(result.meant_harness_id, Some(HarnessId::new("fake")));
        assert_eq!(result.meant_model.as_deref(), Some("m1"));
        assert_eq!(result.moved_reason, Some(Class::RateLimit));
        let id = result.cut_patch_artifact_id.ok_or("no patch artifact")?;
        let art = fx
            .store
            .db()
            .get_artifact(&id)
            .await?
            .ok_or("artifact missing")?;
        assert_eq!(art.record.artifact_type, ArtifactType::CodeDiff);
        for file in ["committed.txt", "dirty.txt", "README.md"] {
            assert!(art.content_text.contains(file), "{file} not in patch");
        }
        let head = git(&dir, &["rev-parse", "HEAD"])?;
        assert_eq!(head == fx.start, managed, "only a managed folder goes back");
        assert_eq!(dir.join("dirty.txt").exists(), !managed);
        if !managed {
            assert!(git(&dir, &["status", "--porcelain"])?.contains("README.md"));
        }
    }
    Ok(())
}

#[tokio::test]
async fn judge_waits_and_held_runs_resume_or_restart_on_the_same_cli() -> TestResult {
    let fx = fixture(&[Step::ChangeThenQuota], false).await?;
    let result = run(
        &fx,
        plan(&fx, InvocationKind::Work, &fx.managed, true)?,
        true,
    )
    .await;
    assert_eq!(result.error_class, Some(Class::RateLimit));
    assert_eq!(harnesses(&fx), ["fake"]);
    assert_eq!(
        (result.moved_reason, result.cut_patch_artifact_id),
        (None, None)
    );
    assert!(
        fx.managed.join("dirty.txt").exists(),
        "a waiting judge keeps its files"
    );

    for resume in [true, false] {
        let fx = fixture(&[Step::Ok], resume).await?;
        std::fs::write(fx.managed.join("dirty.txt"), "from the cut run\n")?;
        let mut plan = plan(&fx, InvocationKind::Work, &fx.managed, false)?;
        plan.invocation.resume_session_id = Some("cli-1".into());
        plan.invocation.conversation = ConversationMode::Resume {
            conversation_id: "cli-1".into(),
        };
        let result = run(&fx, plan, true).await;
        assert_eq!(result.error_class, None);
        let has_cli_1 = seen(&fx)
            .into_iter()
            .flat_map(|(_, a)| a)
            .any(|arg| arg == "cli-1");
        assert_eq!(has_cli_1, resume);
        assert_eq!(fx.managed.join("dirty.txt").exists(), resume);
        assert_eq!(result.cut_patch_artifact_id.is_some(), !resume);
    }
    Ok(())
}

#[tokio::test]
async fn consult_retries_once_and_a_held_cli_starts_nothing() -> TestResult {
    let cases = [
        (
            InvocationKind::Consult,
            &["fake", "alt"][..],
            Some(Class::RateLimit),
        ),
        (InvocationKind::Work, &["fake", "alt", "alt2"][..], None),
    ];
    for (kind, ran, class) in cases {
        let fx = fixture(&[Step::Quota, Step::Quota, Step::Ok], false).await?;
        let result = run(&fx, plan(&fx, kind, &fx.ws, false)?, true).await;
        assert_eq!(harnesses(&fx), ran);
        assert_eq!(result.error_class, class);
        assert_eq!(result.moved_reason, Some(Class::RateLimit));
    }

    // A trial runs through the flow bridge (no node events): a held CLI is reported, not run.
    let fx = fixture(&[Step::Ok], false).await?;
    sqlx::query(
        "INSERT INTO limit_events (id, harness_id, why, next_try_at_utc_ms, created_at_utc_ms,
         updated_at_utc_ms) VALUES ('lim_1', 'fake', 'quota', 0, 0, 0)",
    )
    .execute(fx.store.db().pool())
    .await?;
    let result = run(
        &fx,
        plan(&fx, InvocationKind::Work, &fx.managed, false)?,
        false,
    )
    .await;
    assert!(seen(&fx).is_empty(), "nothing may start on a held CLI");
    assert_eq!(result.error_class, Some(Class::RateLimit));
    assert!(result.error_message.unwrap_or_default().contains("held"));
    Ok(())
}

/// Detects `alt` as not installed and `alt2` as signed in.
struct AltMissing;

#[async_trait]
impl CliProviderDetector for AltMissing {
    async fn detect(&self) -> Vec<HarnessDetection> {
        let found = |id: &str, installed| HarnessDetection {
            harness_id: HarnessId::new(id),
            installed,
            version: None,
            // Where an installed CLI was found; the scripted adapter starts nothing.
            resolved_path: installed.then(|| format!("/nonexistent/prometheon-test/{id}").into()),
            login: LoginState::SignedIn,
            checked_versions: None,
            checked_version_notice: None,
        };
        vec![
            found("fake", true),
            found("alt", false),
            found("alt2", true),
        ]
    }
}

#[tokio::test]
async fn a_fallback_whose_cli_is_not_installed_is_skipped() -> TestResult {
    let mut fx = fixture(&[Step::Quota, Step::Ok], false).await?;
    let cache = HarnessDetectionCache::spawn_warmup(Arc::new(AltMissing), CancellationToken::new());
    fx.runner.detection = Some(cache);
    let result = run(&fx, plan(&fx, InvocationKind::Work, &fx.ws, false)?, true).await;
    assert_eq!(result.error_class, None, "{:?}", result.error_message);
    assert_eq!(harnesses(&fx), ["fake", "alt2"]);
    Ok(())
}

#[tokio::test]
async fn a_held_cli_gives_a_flow_node_the_quota_break() -> TestResult {
    let fx = fixture(&[Step::Ok], false).await?;
    sqlx::query(
        "INSERT INTO limit_events (id, harness_id, why, next_try_at_utc_ms, created_at_utc_ms,
         updated_at_utc_ms) VALUES ('lim_1', 'fake', 'quota', 0, 0, 0)",
    )
    .execute(fx.store.db().pool())
    .await?;
    let snapshot = plan(&fx, InvocationKind::Work, &fx.managed, false)?.agent_snapshot;
    let node = PlannedNode {
        snapshot,
        prompt: ComposedPromptBundle::default(),
        consult_system_parts: None,
        grants: ToolGrantSet::default(),
        mcp_servers: Vec::new(),
        sub_agents: None,
        multi_agent: None,
        template: None,
        own_main_prompt: false,
        timeout_secs: None,
    };
    let nodes = BTreeMap::from([(NodeId::new("node_1"), node)]);
    let bridge = InvocationBridge::new(fx.runner.clone(), Arc::clone(&fx.store), nodes);
    let req = HarnessRequest {
        run_id: RunId::new("run_1"),
        node_id: NodeId::new("node_1"),
        iteration: 1,
        harness_id: Some(HarnessId::new("fake")),
        command_line: HarnessCommandLine::default(),
        output_globs: Vec::new(),
        workdir: fx.managed.clone(),
        scratch_dir: fx.ws.join(".prometheon"),
        log_file: fx.ws.join(".prometheon").join("node.log"),
        inputs: BTreeMap::new(),
        tool_access: None,
    };
    let (log_tx, _log_rx) = mpsc::channel(16);
    let outcome = bridge
        .execute(req, log_tx, CancellationToken::new())
        .await?;
    assert!(seen(&fx).is_empty(), "nothing may start on a held CLI");
    assert_ne!(outcome.exit_code, 0);
    assert!(
        matches!(outcome.quota_status, QuotaStatus::Exhausted { .. }),
        "{:?}",
        outcome.quota_status
    );
    Ok(())
}

/// A data folder whose harness files price Opus ($5 a million input tokens) and Codex
/// `gpt-5.3-codex` ($1.75) and mark the OpenCode model local. The shipped harness files list no
/// model (models come live from each CLI), so the prices are the user's, as in the app.
fn priced_data_dir() -> TestResult<TempDir> {
    let data = TempDir::new()?;
    let dir = data.path().join("harnesses");
    std::fs::create_dir_all(&dir)?;
    let price = |input: f64, output: f64| {
        json!({ "input": input, "output": output, "cached_input": input / 10.0,
            "effective_date": "2026-12-25", "source": "provider_list" })
    };
    let opus = json!({ "id": "claude-opus-4-6", "price_per_mtok": price(5.0, 25.0) });
    let codex = json!({ "id": "gpt-5.3-codex", "price_per_mtok": price(1.75, 14.0) });
    let local = json!({ "id": "qwen3.5-4b-agentic-coder-v4-mlx", "local": true });
    for (harness, mut model) in [("ClaudeCode", opus), ("Codex", codex), ("OpenCode", local)] {
        model["label"] = model["id"].clone();
        model["efforts"] = json!([]);
        let file = json!({ "models": [model] });
        std::fs::write(dir.join(format!("{harness}.json")), file.to_string())?;
    }
    Ok(data)
}

/// One run that starts on Claude Code (Opus) and moves to `to` (CLI, model) after `steps`.
async fn moved_run(steps: &[Step], to: (&str, &str)) -> TestResult<RunCostSnapshot> {
    let mut fx = fixture(steps, false).await?;
    let installed = ["ClaudeCode", "Codex", "OpenCode"];
    fx.runner.detection = Some(support::nowhere_detection(&installed));
    let data = priced_data_dir()?;
    fx.runner.data_dir = Some(data.path().to_path_buf());
    let mut p = plan(&fx, InvocationKind::Work, &fx.managed.clone(), false)?;
    let mut agent = serde_json::to_value(&p.agent_snapshot)?;
    agent["provider"] = json!("ClaudeCode");
    agent["model"] = json!("claude-opus-4-6");
    agent["fallbacks"] = json!([{ "harness_id": to.0, "model": to.1 }]);
    p.agent_snapshot = serde_json::from_value(agent)?;
    let result = run(&fx, p, true).await;
    assert_eq!(harnesses(&fx), ["ClaudeCode", to.0]);
    assert_eq!(result.error_class, None, "{:?}", result.error_message);
    Ok(result.cost.ok_or("no cost")?)
}

/// A run that moved is classed by each attempt's own CLI and priced at each attempt's own
/// model; a billed cost holds only the billed attempts' dollars (Line A's ruling, finding 4).
#[tokio::test]
async fn a_run_that_moved_cli_is_classed_and_priced_by_attempt() -> TestResult {
    let billed4 = Step::Spend("spend 1000 billed cost=4", true);
    // C: Claude billed $4, then Codex gpt-5.4 (no price, says nothing): billed $4, a floor.
    let c = moved_run(
        &[billed4, Step::Spend("spend 1000", false)],
        ("Codex", "gpt-5.4"),
    )
    .await?;
    let read = (c.billing_class, c.cost_usd, c.partial, c.source);
    assert_eq!(
        read,
        (
            BillingClass::Billed,
            Some(4.0),
            Some(true),
            CostSource::CliReported
        ),
        "{c:?}"
    );
    // A: Claude billed $4, then the local OpenCode model: billed $4, not $0 local.
    let local = ("OpenCode", "qwen3.5-4b-agentic-coder-v4-mlx");
    let a = moved_run(&[billed4, Step::Spend("spend 1000", false)], local).await?;
    let read = (a.billing_class, a.cost_usd, a.partial);
    assert_eq!(read, (BillingClass::Billed, Some(4.0), None), "{a:?}");
    // B: no attempt reported usage: not reported, never $0.
    let b = moved_run(&[Step::Quota, Step::Ok], ("Codex", "gpt-5.3-codex")).await?;
    assert_eq!(
        (b.cost_usd, b.source),
        (None, CostSource::NotReported),
        "{b:?}"
    );
    // Each attempt at its own price: a million input tokens on Opus is $5; the Codex attempt
    // said nothing (not known), so its $1.75 API-equivalent stays out of the billed cost, which
    // is then a floor (note 2).
    let steps = [
        Step::Spend("spend 1000000 billed", true),
        Step::Spend("spend 1000000", false),
    ];
    let own = moved_run(&steps, ("Codex", "gpt-5.3-codex")).await?;
    assert_eq!(
        (own.billing_class, own.source, own.partial),
        (BillingClass::Billed, CostSource::Catalog, Some(true))
    );
    assert!(
        own.cost_usd.is_some_and(|usd| (usd - 5.0).abs() < 1e-9),
        "{own:?}"
    );
    Ok(())
}
